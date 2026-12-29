// SPDX-License-Identifier: MPL-2.0
//! A sized font face for glyph-atlas generation: face and glyph metrics,
//! pair kerning, glyph bitmaps (coverage, monochrome or signed distance)
//! and MaxRects packing of glyph rectangles.
//!
//! Conventions follow FreeType at 72 dpi as used by atlas generators such
//! as Unity's TextCore: one point is one pixel, metrics are unhinted and
//! in pixels with y up from the baseline, glyph bitmaps cover the outline's
//! pixel bounds, and atlas rectangles are measured from the bottom-left of
//! the texture.
use ab_glyph::{Font, FontRef, Glyph, GlyphId as AbGlyphId, PxScale, point};
use anyhow::{Context, Result, ensure};
use rustybuzz::ttf_parser::{self, GlyphId};
use std::sync::Arc;

#[cfg(feature = "dictionary-segmentation")]
pub mod icu;
pub mod layout;
mod runs;
pub use runs::{Utf16Glyph, unicode_word_character, utf16_grapheme_boundaries, utf16_is_letter};
#[cfg(feature = "dictionary-segmentation")]
pub use runs::{utf16_line_boundaries, utf16_word_boundaries};

/// Face-wide metrics in pixels at the face's point size.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct FaceMetrics {
    pub family: String,
    pub style: String,
    pub point_size: u32,
    pub line_height: f32,
    pub ascent: f32,
    pub cap_height: f32,
    pub x_height: f32,
    pub descent: f32,
    pub superscript_offset: f32,
    pub superscript_size: f32,
    pub subscript_offset: f32,
    pub subscript_size: f32,
    pub underline_offset: f32,
    pub underline_thickness: f32,
    pub strikethrough_offset: f32,
    pub strikethrough_thickness: f32,
    pub tab_width: f32,
}

/// A glyph's metrics in pixels: bitmap size, bearings (left edge and top
/// edge above the baseline) and horizontal advance.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct GlyphMetrics {
    pub width: f32,
    pub height: f32,
    pub bearing_x: f32,
    pub bearing_y: f32,
    pub advance: f32,
}

/// Placement and advance adjustments of a glyph pair, in pixels.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct PairAdjustment {
    pub first: [f32; 4],
    pub second: [f32; 4],
}

/// How a glyph bitmap is produced.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GlyphRaster {
    /// Anti-aliased coverage.
    Smooth,
    /// Coverage thresholded at one half.
    Monochrome,
    /// Signed distance with the given spread, `oversample`× resolution
    /// before downsampling (1 = direct).
    Distance { spread: u32, oversample: u32 },
}

/// A font face at a point size.
#[derive(Clone)]
pub struct FontFace {
    bytes: Arc<Vec<u8>>,
    index: u32,
    point_size: u32,
}

impl FontFace {
    /// Parses face `index` of a TrueType/OpenType file or collection.
    pub fn parse(bytes: Arc<Vec<u8>>, index: u32, point_size: u32) -> Result<Self> {
        ttf_parser::Face::parse(&bytes, index).context("font face")?;
        FontRef::try_from_slice_and_index(&bytes, index).context("font outlines")?;
        ensure!(
            (1..=4096).contains(&point_size),
            "point size {point_size} out of range"
        );
        Ok(Self {
            bytes,
            index,
            point_size,
        })
    }

    /// Position of this face in its font collection.
    pub fn face_index(&self) -> u32 {
        self.index
    }

    /// Faces in the file this one came from.
    pub fn face_count(&self) -> u32 {
        layout::face_count(&self.bytes)
    }

    /// Another face of the same file at the same size.
    pub fn sibling(&self, index: u32) -> Result<Self> {
        Self::parse(self.bytes.clone(), index, self.point_size)
    }

    pub fn units_per_em(&self) -> u16 {
        self.face().units_per_em()
    }

    pub fn point_size(&self) -> u32 {
        self.point_size
    }

    pub fn set_point_size(&mut self, size: u32) -> Result<()> {
        ensure!((1..=4096).contains(&size), "point size {size} out of range");
        self.point_size = size;
        Ok(())
    }

    fn face(&self) -> ttf_parser::Face<'_> {
        ttf_parser::Face::parse(&self.bytes, self.index).expect("validated face")
    }

    fn outlines(&self) -> FontRef<'_> {
        FontRef::try_from_slice_and_index(&self.bytes, self.index).expect("validated face")
    }

    /// Pixels per font unit.
    fn scale(&self) -> f32 {
        self.point_size as f32 / f32::from(self.face().units_per_em().max(1))
    }

    /// Test a candidate fallback directly against its character map.
    pub fn source_has_char(bytes: &[u8], index: u32, ch: char) -> bool {
        ttf_parser::Face::parse(bytes, index)
            .ok()
            .and_then(|f| f.glyph_index(ch))
            .is_some_and(|id| id.0 != 0)
    }
    /// Read the same family/style pair used in the sized face's metrics
    /// without copying the font or measuring any glyphs.
    pub fn source_names(bytes: &[u8], index: u32) -> Option<(String, String)> {
        let face = ttf_parser::Face::parse(bytes, index).ok()?;
        Some(Self::names(&face))
    }
    fn names(face: &ttf_parser::Face<'_>) -> (String, String) {
        let name = |id| {
            face.names()
                .into_iter()
                .filter(|n| n.name_id == id && n.is_unicode())
                .find_map(|n| n.to_string())
                .unwrap_or_default()
        };
        (
            name(ttf_parser::name_id::FAMILY),
            name(ttf_parser::name_id::SUBFAMILY),
        )
    }
    pub fn metrics(&self) -> FaceMetrics {
        let face = self.face();
        let s = self.scale();
        let (family, style) = Self::names(&face);
        let ascent = f32::from(face.ascender()) * s;
        let descent = f32::from(face.descender()) * s;
        let line_height = ascent - descent + f32::from(face.line_gap()) * s;
        let underline = face.underline_metrics();
        let strike = face.strikeout_metrics();
        let sup = face.superscript_metrics();
        let sub = face.subscript_metrics();
        let x_height = face.x_height().map_or(ascent * 0.5, |v| f32::from(v) * s);
        let space = face
            .glyph_index(' ')
            .and_then(|g| face.glyph_hor_advance(g))
            .map_or(self.point_size as f32 * 0.25, |a| f32::from(a) * s);
        FaceMetrics {
            family,
            style,
            point_size: self.point_size,
            line_height,
            ascent,
            cap_height: face
                .capital_height()
                .map_or(ascent * 0.75, |v| f32::from(v) * s),
            x_height,
            descent,
            superscript_offset: sup.map_or(ascent * 0.5, |m| f32::from(m.y_offset) * s),
            superscript_size: sup.map_or(0.5, |m| {
                f32::from(m.y_size) / f32::from(face.units_per_em().max(1))
            }),
            subscript_offset: sub.map_or(descent * 0.5, |m| -f32::from(m.y_offset) * s),
            subscript_size: sub.map_or(0.5, |m| {
                f32::from(m.y_size) / f32::from(face.units_per_em().max(1))
            }),
            underline_offset: underline.map_or(descent * 0.5, |m| f32::from(m.position) * s),
            underline_thickness: underline
                .map_or(self.point_size as f32 / 16., |m| f32::from(m.thickness) * s),
            strikethrough_offset: strike.map_or(x_height * 0.5, |m| f32::from(m.position) * s),
            strikethrough_thickness: strike
                .map_or(self.point_size as f32 / 16., |m| f32::from(m.thickness) * s),
            tab_width: space * 10.,
        }
    }

    pub fn glyph_index(&self, unicode: u32) -> Option<u16> {
        let c = char::from_u32(unicode)?;
        self.face().glyph_index(c).map(|g| g.0)
    }

    pub fn is_variable(&self) -> bool {
        self.face().is_variable()
    }

    pub fn is_color(&self) -> bool {
        let face = self.face();
        let t = face.tables();
        t.colr.is_some() || t.cbdt.is_some() || t.sbix.is_some() || t.svg.is_some()
    }

    /// The same Unicode mapping as glyph_index, in ascending scalar order.
    /// Bound the walk by Unicode even for format 12/13 with very large ranges.
    pub fn character_map(&self) -> Vec<(u16, u32)> {
        use ttf_parser::cmap::Format;
        let face = self.face();
        let Some(cmap) = face.tables().cmap else {
            return Vec::new();
        };
        let supplementary = cmap.subtables.into_iter().any(|s| {
            s.is_unicode()
                && matches!(
                    s.format,
                    Format::TrimmedArray(_)
                        | Format::SegmentedCoverage(_)
                        | Format::ManyToOneRangeMappings(_)
                )
        });
        let end = if supplementary { char::MAX } else { '\u{ffff}' };
        ('\0'..=end)
            .filter_map(|ch| {
                let glyph = face.glyph_index(ch)?.0;
                (glyph != 0).then_some((glyph, ch as u32))
            })
            .collect()
    }

    pub fn glyph_count(&self) -> u16 {
        self.face().number_of_glyphs()
    }

    fn positioned(&self, glyph: u16) -> Glyph {
        let font = self.outlines();
        let height = font.height_unscaled();
        let em = f32::from(self.face().units_per_em().max(1));
        AbGlyphId(glyph).with_scale_and_position(
            PxScale::from(self.point_size as f32 * height / em),
            point(0., 0.),
        )
    }

    /// Unhinted shaping extents in 26.6 fixed point, independent of the
    /// integer pixel box used to allocate an atlas cell.
    pub fn shaping_metrics(&self, glyph: u16, size: f32) -> Option<GlyphMetrics> {
        let face = self.face();
        if glyph >= face.number_of_glyphs() || !size.is_finite() || size <= 0. {
            return None;
        }
        let scale = (size * 64.).round() / f32::from(face.units_per_em().max(1));
        let pixel = |v: i32| (v as f32 * scale).round() / 64.;
        let id = GlyphId(glyph);
        let advance = pixel(i32::from(face.glyph_hor_advance(id).unwrap_or(0)));
        let Some(b) = face.glyph_bounding_box(id) else {
            return Some(GlyphMetrics {
                advance,
                ..Default::default()
            });
        };
        Some(GlyphMetrics {
            width: pixel(i32::from(b.x_max) - i32::from(b.x_min)),
            height: pixel(i32::from(b.y_max) - i32::from(b.y_min)),
            bearing_x: pixel(i32::from(b.x_min)),
            bearing_y: pixel(i32::from(b.y_max)),
            advance,
        })
    }

    pub fn glyph_metrics(&self, glyph: u16) -> Option<GlyphMetrics> {
        let face = self.face();
        if glyph >= face.number_of_glyphs() {
            return None;
        }
        let s = self.scale();
        let advance = face
            .glyph_hor_advance(GlyphId(glyph))
            .map_or(0., |a| f32::from(a) * s);
        let font = self.outlines();
        Some(match font.outline_glyph(self.positioned(glyph)) {
            Some(o) => {
                let b = o.px_bounds();
                GlyphMetrics {
                    width: b.width(),
                    height: b.height(),
                    bearing_x: b.min.x,
                    bearing_y: -b.min.y,
                    advance,
                }
            }
            None => GlyphMetrics {
                advance,
                ..GlyphMetrics::default()
            },
        })
    }

    /// Kerning of a pair: GPOS pair positioning when present, else the
    /// `kern` table (as the second glyph's advance on the first).
    pub fn pair_adjustment(&self, first: u16, second: u16) -> Option<PairAdjustment> {
        use ttf_parser::gpos::{PairAdjustment as Pair, PositioningSubtable};
        let face = self.face();
        let s = self.scale();
        let value = |v: &ttf_parser::gpos::ValueRecord| {
            [
                f32::from(v.x_placement) * s,
                f32::from(v.y_placement) * s,
                f32::from(v.x_advance) * s,
                f32::from(v.y_advance) * s,
            ]
        };
        if let Some(gpos) = face.tables().gpos {
            for lookup in gpos.lookups {
                for sub in lookup.subtables.into_iter::<PositioningSubtable>() {
                    let PositioningSubtable::Pair(pair) = sub else {
                        continue;
                    };
                    let found = match pair {
                        Pair::Format1 { coverage, sets } => coverage
                            .get(GlyphId(first))
                            .and_then(|i| sets.get(i))
                            .and_then(|set| set.get(GlyphId(second))),
                        Pair::Format2 {
                            coverage,
                            classes,
                            matrix,
                        } => {
                            if coverage.get(GlyphId(first)).is_none() {
                                None
                            } else {
                                matrix.get((
                                    classes.0.get(GlyphId(first)),
                                    classes.1.get(GlyphId(second)),
                                ))
                            }
                        }
                    };
                    if let Some((a, b)) = found {
                        let adj = PairAdjustment {
                            first: value(&a),
                            second: value(&b),
                        };
                        if adj != PairAdjustment::default() {
                            return Some(adj);
                        }
                    }
                }
            }
        }
        let kern = face.tables().kern?;
        let k = kern
            .subtables
            .into_iter()
            .filter(|t| t.horizontal && !t.variable)
            .find_map(|t| t.glyphs_kerning(GlyphId(first), GlyphId(second)))?;
        (k != 0).then(|| PairAdjustment {
            first: [0., 0., f32::from(k) * s, 0.],
            second: [0.; 4],
        })
    }

    /// Glyphs with a pair adjustment against `first` among `others`.
    pub fn pairs_among(&self, glyphs: &[u16]) -> Vec<(u16, u16, PairAdjustment)> {
        let mut out = Vec::new();
        for &a in glyphs {
            for &b in glyphs {
                if let Some(p) = self.pair_adjustment(a, b) {
                    out.push((a, b, p));
                }
            }
        }
        out
    }

    /// A glyph's bitmap with `padding` empty pixels on each side (the
    /// distance spread for signed-distance output): width, height and
    /// rows top first.
    pub fn render(
        &self,
        glyph: u16,
        padding: u32,
        raster: GlyphRaster,
    ) -> Result<(u32, u32, Vec<u8>)> {
        let m = self
            .glyph_metrics(glyph)
            .context("glyph index out of range")?;
        let (gw, gh) = (m.width.max(0.) as u32, m.height.max(0.) as u32);
        let (w, h) = (gw + 2 * padding, gh + 2 * padding);
        ensure!(
            u64::from(w) * u64::from(h) <= 64 << 20,
            "glyph bitmap too large"
        );
        let factor = match raster {
            GlyphRaster::Distance { oversample, .. } => oversample.clamp(1, 8),
            _ => 1,
        };
        let (cw, ch) = (w * factor, h * factor);
        let mut coverage = vec![0f32; (cw * ch) as usize];
        let font = self.outlines();
        let mut g = self.positioned(glyph);
        if factor > 1 {
            g.scale = PxScale {
                x: g.scale.x * factor as f32,
                y: g.scale.y * factor as f32,
            };
        }
        if let Some(o) = font.outline_glyph(g) {
            let pad = (padding * factor) as i32;
            o.draw(|x, y, c| {
                let (x, y) = (x as i32 + pad, y as i32 + pad);
                if (0..cw as i32).contains(&x) && (0..ch as i32).contains(&y) {
                    coverage[(y as u32 * cw + x as u32) as usize] = c;
                }
            });
        }
        let bytes = match raster {
            GlyphRaster::Smooth => coverage
                .iter()
                .map(|c| (c.clamp(0., 1.) * 255.).round() as u8)
                .collect(),
            GlyphRaster::Monochrome => coverage
                .iter()
                .map(|c| if *c >= 0.5 { 255 } else { 0 })
                .collect(),
            GlyphRaster::Distance { spread, .. } => {
                let alpha: Vec<u8> = coverage
                    .iter()
                    .map(|c| (c.clamp(0., 1.) * 255.).round() as u8)
                    .collect();
                let page = crate::sdf::from_alpha(cw, ch, &alpha, (spread * factor).max(1))?;
                if factor == 1 {
                    page.pixels
                } else {
                    // Box-filter the high-resolution field down.
                    let mut out = vec![0u8; (w * h) as usize];
                    for y in 0..h {
                        for x in 0..w {
                            let mut sum = 0u32;
                            for dy in 0..factor {
                                for dx in 0..factor {
                                    sum += u32::from(
                                        page.pixels
                                            [((y * factor + dy) * cw + x * factor + dx) as usize],
                                    );
                                }
                            }
                            out[(y * w + x) as usize] = (sum / (factor * factor)) as u8;
                        }
                    }
                    out
                }
            }
        };
        Ok((w, h, bytes))
    }
}

/// Rectangle heuristics of MaxRects packing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PackHeuristic {
    BestShortSideFit,
    BestLongSideFit,
    BestAreaFit,
    BottomLeft,
    ContactPoint,
}

/// `[x, y, width, height]`.
pub type Rect = [i32; 4];

/// Places a `width`×`height` rectangle into the free rectangles of a
/// `bin`-sized atlas, updating the free and used lists (MaxRects, Jylänki
/// 2010). Returns the placement, or `None` when it does not fit.
pub fn pack_rect(
    free: &mut Vec<Rect>,
    used: &mut Vec<Rect>,
    bin: [i32; 2],
    width: i32,
    height: i32,
    heuristic: PackHeuristic,
) -> Option<Rect> {
    if width <= 0 || height <= 0 {
        return None;
    }
    let mut best: Option<(Rect, i64, i64)> = None;
    for f in free.iter() {
        if f[2] < width || f[3] < height {
            continue;
        }
        let r = [f[0], f[1], width, height];
        let (leftover_h, leftover_v) = (
            i64::from(f[2] - width).abs(),
            i64::from(f[3] - height).abs(),
        );
        let (short, long) = (leftover_h.min(leftover_v), leftover_h.max(leftover_v));
        let area = i64::from(f[2]) * i64::from(f[3]) - i64::from(width) * i64::from(height);
        let score = match heuristic {
            PackHeuristic::BestShortSideFit => (short, long),
            PackHeuristic::BestLongSideFit => (long, short),
            PackHeuristic::BestAreaFit => (area, short),
            PackHeuristic::BottomLeft => (i64::from(f[1] + height), i64::from(f[0])),
            PackHeuristic::ContactPoint => (-contact(used, bin, r), 0),
        };
        if best.is_none_or(|(_, a, b)| (score.0, score.1) < (a, b)) {
            best = Some((r, score.0, score.1));
        }
    }
    let (placed, _, _) = best?;
    let mut i = 0;
    while i < free.len() {
        if split(free, i, placed) {
            free.swap_remove(i);
        } else {
            i += 1;
        }
    }
    prune(free);
    used.push(placed);
    Some(placed)
}

fn contact(used: &[Rect], bin: [i32; 2], r: Rect) -> i64 {
    let overlap = |a0: i32, a1: i32, b0: i32, b1: i32| i64::from((a1.min(b1) - a0.max(b0)).max(0));
    let mut score = 0;
    if r[0] == 0 || r[0] + r[2] == bin[0] {
        score += i64::from(r[3]);
    }
    if r[1] == 0 || r[1] + r[3] == bin[1] {
        score += i64::from(r[2]);
    }
    for u in used {
        if u[0] == r[0] + r[2] || u[0] + u[2] == r[0] {
            score += overlap(u[1], u[1] + u[3], r[1], r[1] + r[3]);
        }
        if u[1] == r[1] + r[3] || u[1] + u[3] == r[1] {
            score += overlap(u[0], u[0] + u[2], r[0], r[0] + r[2]);
        }
    }
    score
}

/// Splits free rectangle `i` around `used`; true when they intersected.
fn split(free: &mut Vec<Rect>, i: usize, u: Rect) -> bool {
    let f = free[i];
    if u[0] >= f[0] + f[2] || u[0] + u[2] <= f[0] || u[1] >= f[1] + f[3] || u[1] + u[3] <= f[1] {
        return false;
    }
    if u[0] < f[0] + f[2] && u[0] + u[2] > f[0] {
        if u[1] > f[1] && u[1] < f[1] + f[3] {
            free.push([f[0], f[1], f[2], u[1] - f[1]]);
        }
        if u[1] + u[3] < f[1] + f[3] {
            free.push([f[0], u[1] + u[3], f[2], f[1] + f[3] - (u[1] + u[3])]);
        }
    }
    if u[1] < f[1] + f[3] && u[1] + u[3] > f[1] {
        if u[0] > f[0] && u[0] < f[0] + f[2] {
            free.push([f[0], f[1], u[0] - f[0], f[3]]);
        }
        if u[0] + u[2] < f[0] + f[2] {
            free.push([u[0] + u[2], f[1], f[0] + f[2] - (u[0] + u[2]), f[3]]);
        }
    }
    true
}

fn prune(free: &mut Vec<Rect>) {
    let contains = |a: Rect, b: Rect| {
        b[0] >= a[0] && b[1] >= a[1] && b[0] + b[2] <= a[0] + a[2] && b[1] + b[3] <= a[1] + a[3]
    };
    let mut i = 0;
    while i < free.len() {
        let mut removed = false;
        let mut j = i + 1;
        while j < free.len() {
            if contains(free[j], free[i]) {
                free.remove(i);
                removed = true;
                break;
            }
            if contains(free[i], free[j]) {
                free.remove(j);
            } else {
                j += 1;
            }
        }
        if !removed {
            i += 1;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maxrects_fills_without_overlap() {
        let bin = [64, 64];
        let mut free = vec![[0, 0, 64, 64]];
        let mut used = Vec::new();
        let mut placed = Vec::new();
        for (i, h) in [
            PackHeuristic::BestShortSideFit,
            PackHeuristic::BestAreaFit,
            PackHeuristic::BottomLeft,
            PackHeuristic::ContactPoint,
        ]
        .iter()
        .cycle()
        .take(16)
        .enumerate()
        {
            let r =
                pack_rect(&mut free, &mut used, bin, 16, 16 - (i as i32 % 3), *h).expect("fits");
            placed.push(r);
        }
        for (i, a) in placed.iter().enumerate() {
            assert!(a[0] >= 0 && a[1] >= 0 && a[0] + a[2] <= 64 && a[1] + a[3] <= 64);
            for b in &placed[i + 1..] {
                assert!(
                    a[0] + a[2] <= b[0]
                        || b[0] + b[2] <= a[0]
                        || a[1] + a[3] <= b[1]
                        || b[1] + b[3] <= a[1],
                    "{a:?} {b:?}"
                );
            }
        }
        assert!(
            pack_rect(
                &mut free,
                &mut used,
                bin,
                17,
                17,
                PackHeuristic::BestShortSideFit
            )
            .is_none()
        );
    }
}
