// SPDX-License-Identifier: MPL-2.0
//! Outline and shaping consumers borrow the same immutable font bytes.
use ab_glyph::{Font, FontArc, FontRef, GlyphId, InvalidFont, Outline, OutlineCurve, Rect, point};
use skrifa::{
    MetadataProvider,
    instance::{LocationRef, Size},
    outline::{DrawSettings, pen::PathElement},
    raw::TableProvider,
};
use std::{
    collections::HashMap,
    ops::Deref,
    sync::{Arc, Mutex, OnceLock, Weak},
};

pub(crate) struct FontBacking {
    bytes: Arc<EncodedFont>,
    reservation: Mutex<Option<Arc<dyn Send + Sync>>>,
}

// Weak catalog entries retain this small allocation. The actual font buffer
// drops when its last strong owner leaves, even while the catalog entry exists.
struct EncodedFont(Arc<[u8]>);

impl FontBacking {
    pub(crate) fn new(bytes: Arc<[u8]>) -> Arc<Self> {
        static FONTS: OnceLock<Mutex<HashMap<[u8; 32], Weak<EncodedFont>>>> = OnceLock::new();
        let digest = *blake3::hash(&bytes).as_bytes();
        let mut fonts = FONTS
            .get_or_init(Default::default)
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let bytes = fonts
            .get(&digest)
            .and_then(Weak::upgrade)
            .unwrap_or_else(|| {
                if fonts.len() >= 256 {
                    fonts.retain(|_, entry| entry.strong_count() > 0);
                }
                let bytes = Arc::new(EncodedFont(bytes));
                fonts.insert(digest, Arc::downgrade(&bytes));
                bytes
            });
        Arc::new(Self {
            bytes,
            reservation: Mutex::new(None),
        })
    }

    pub(crate) fn retain_storage(&self, lease: Arc<dyn Send + Sync>) {
        let mut reservation = self.reservation.lock().unwrap_or_else(|e| e.into_inner());
        *reservation = Some(lease);
    }
}

impl Deref for FontBacking {
    type Target = [u8];

    fn deref(&self) -> &[u8] {
        &self.bytes.0
    }
}

self_cell::self_cell! {
    struct OutlineFont {
        owner: Arc<FontBacking>,

        #[covariant]
        dependent: OutlineFace,
    }
}

struct OutlineFace<'a> {
    font: FontRef<'a>,
    full_glyph_table: Option<skrifa::FontRef<'a>>,
}

pub(crate) fn font_arc(backing: Arc<FontBacking>, index: u32) -> Result<FontArc, InvalidFont> {
    OutlineFont::try_new(backing, |bytes| {
        let font = FontRef::try_from_slice_and_index(bytes, index)?;
        // ttf-parser 0.25.1 rejects the entire TrueType loca table when its
        // 65,536 offsets do not fit in a u16. Keep shaping and metrics on the
        // original font, and read the affected outlines from the same bytes.
        let full_glyph_table = if font.glyph_count() == usize::from(u16::MAX) {
            skrifa::FontRef::from_index(bytes, index)
                .ok()
                .filter(|face| face.glyf().is_ok())
        } else {
            None
        };
        Ok(OutlineFace { font, full_glyph_table })
    })
    .map(FontArc::new)
}

impl OutlineFont {
    fn font(&self) -> &FontRef<'_> {
        &self.borrow_dependent().font
    }
}

fn full_table_outline(font: &skrifa::FontRef<'_>, id: GlyphId) -> Option<Outline> {
    let id = skrifa::GlyphId::new(u32::from(id.0));
    let size = Size::unscaled();
    let location = LocationRef::default();
    let bbox = font.glyph_metrics(size, location).bounds(id)?;
    if bbox.x_min >= bbox.x_max || bbox.y_min >= bbox.y_max {
        return None;
    }
    let mut path = Vec::new();
    font.outline_glyphs().get(id)?.draw(DrawSettings::unhinted(size, location), &mut path).ok()?;
    let mut curves = Vec::with_capacity(path.len());
    let mut start = point(0.0, 0.0);
    let mut cursor = start;
    for element in path {
        match element {
            PathElement::MoveTo { x, y } => {
                start = point(x, y);
                cursor = start;
            }
            PathElement::LineTo { x, y } => {
                let end = point(x, y);
                curves.push(OutlineCurve::Line(cursor, end));
                cursor = end;
            }
            PathElement::QuadTo { cx0, cy0, x, y } => {
                let end = point(x, y);
                curves.push(OutlineCurve::Quad(cursor, point(cx0, cy0), end));
                cursor = end;
            }
            PathElement::CurveTo { cx0, cy0, cx1, cy1, x, y } => {
                let end = point(x, y);
                curves.push(OutlineCurve::Cubic(cursor, point(cx0, cy0), point(cx1, cy1), end));
                cursor = end;
            }
            PathElement::Close if cursor != start => curves.push(OutlineCurve::Line(cursor, start)),
            PathElement::Close => {}
        }
    }
    Some(Outline {
        bounds: Rect {
            min: point(bbox.x_min, bbox.y_max),
            max: point(bbox.x_max, bbox.y_min),
        },
        curves,
    })
}

impl Font for OutlineFont {
    fn units_per_em(&self) -> Option<f32> {
        self.font().units_per_em()
    }
    fn ascent_unscaled(&self) -> f32 {
        self.font().ascent_unscaled()
    }
    fn descent_unscaled(&self) -> f32 {
        self.font().descent_unscaled()
    }
    fn line_gap_unscaled(&self) -> f32 {
        self.font().line_gap_unscaled()
    }
    fn italic_angle(&self) -> f32 {
        self.font().italic_angle()
    }
    fn glyph_id(&self, c: char) -> GlyphId {
        self.font().glyph_id(c)
    }
    fn h_advance_unscaled(&self, id: GlyphId) -> f32 {
        self.font().h_advance_unscaled(id)
    }
    fn h_side_bearing_unscaled(&self, id: GlyphId) -> f32 {
        self.font().h_side_bearing_unscaled(id)
    }
    fn v_advance_unscaled(&self, id: GlyphId) -> f32 {
        self.font().v_advance_unscaled(id)
    }
    fn v_side_bearing_unscaled(&self, id: GlyphId) -> f32 {
        self.font().v_side_bearing_unscaled(id)
    }
    fn kern_unscaled(&self, first: GlyphId, second: GlyphId) -> f32 {
        self.font().kern_unscaled(first, second)
    }
    fn outline(&self, id: GlyphId) -> Option<Outline> {
        self.font()
            .outline(id)
            .or_else(|| full_table_outline(self.borrow_dependent().full_glyph_table.as_ref()?, id))
    }
    fn glyph_count(&self) -> usize {
        self.font().glyph_count()
    }
    fn codepoint_ids(&self) -> ab_glyph::CodepointIdIter<'_> {
        self.font().codepoint_ids()
    }
    fn glyph_raster_image2(
        &self,
        id: GlyphId,
        pixel_size: u16,
    ) -> Option<ab_glyph::v2::GlyphImage<'_>> {
        self.font().glyph_raster_image2(id, pixel_size)
    }
    fn glyph_svg_image(&self, id: GlyphId) -> Option<ab_glyph::GlyphSvg<'_>> {
        self.font().glyph_svg_image(id)
    }
    fn font_data(&self) -> &[u8] {
        self.borrow_owner()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "requires a local TrueType face with 65,535 glyphs in CRYSIRROR_TEST_FONT"]
    fn maximum_glyph_count_keeps_outline_coverage() {
        let path = std::env::var_os("CRYSIRROR_TEST_FONT").expect("local full-size TrueType face");
        let backing = FontBacking::new(std::fs::read(path).unwrap().into());
        let font = font_arc(backing, 0).unwrap();
        assert_eq!(font.glyph_count(), usize::from(u16::MAX));
        for ch in ['A', '中', '无'] {
            let id = font.glyph_id(ch);
            assert_ne!(id.0, 0, "{ch}");
            let glyph = id.with_scale_and_position(53.0, point(0.0, 41.5));
            let outline = font.outline_glyph(glyph).unwrap_or_else(|| panic!("no outline for {ch}"));
            let mut covered = false;
            outline.draw(|_, _, coverage| covered |= coverage > 0.5);
            assert!(covered, "{ch}");
        }
    }

    #[test]
    fn interning_shares_live_bytes_without_retaining_released_fonts() {
        let bytes: Arc<[u8]> = Arc::from(&b"unique test font bytes"[..]);
        let source = Arc::downgrade(&bytes);
        let face = FontBacking::new(bytes);
        let alias = FontBacking::new(Arc::from(&b"unique test font bytes"[..]));
        assert!(Arc::ptr_eq(&face.bytes, &alias.bytes));

        let reservation = Arc::new(());
        let lease = Arc::downgrade(&reservation);
        face.retain_storage(reservation);
        let reader = face.clone();
        drop(face);
        assert!(lease.upgrade().is_some());
        assert!(source.upgrade().is_some());
        drop(reader);
        assert!(lease.upgrade().is_none());
        assert!(source.upgrade().is_some());
        drop(alias);
        assert!(source.upgrade().is_none());
    }
}
