// SPDX-License-Identifier: MPL-2.0
//! Rich text layout and drawing: tagged text, styled runs, line breaking,
//! ruby, vertical writing, reveal timing, links and glyph atlases.
//! A CrySirror rewrite; wamsoft/richtext f5264691 is the behaviour reference.
pub mod appearance;
pub mod atlas;
pub mod escape;
pub mod timing;
pub mod font;
pub mod shape;
pub mod paragraph;
pub mod render;
pub mod styled;
pub mod vertical;
pub mod tags;
pub mod textrender;

#[cfg(test)]
pub(crate) mod tests {
    //! Synthetic font library: every character is one glyph (its code point)
    //! whose advance is half the size (a full em for CJK) and whose outline
    //! is a box from the baseline to 0.7 em.
    use crate::font::{Face, Fonts};
    use crysirror_core::{
        Result,
        service::{FontHandle, FontInfo, FontJob, FontLibrary, FontLoadSpec, FontLoadState, OutlineText, ShapeRequest, ShapedGlyph},
        vector_scene::PathCommand as C,
    };
    use std::sync::Arc;

    pub struct Mock;

    fn width(c: char) -> f32 {
        if (c as u32) >= 0x3000 { 1. } else { 0.5 }
    }

    impl FontLibrary for Mock {
        fn begin(&self, _: FontLoadSpec) -> Result<FontJob> {
            Err(crysirror_core::Error::Unsupported("mock"))
        }
        fn status(&self, _: FontJob) -> Result<FontLoadState> {
            Err(crysirror_core::Error::Unsupported("mock"))
        }
        fn resolve(&self, _: &str) -> Result<Option<FontInfo>> {
            Ok(None)
        }
        fn is_loaded(&self, _: &str) -> Result<bool> {
            Ok(true)
        }
        fn release_job(&self, _: FontJob) -> Result<()> {
            Ok(())
        }
        fn release_font(&self, _: FontHandle) -> Result<()> {
            Ok(())
        }
        fn glyph_id(&self, alias: &str, c: char) -> Result<u32> {
            // "latin" lacks CJK so fallback can be tested.
            Ok(if alias == "latin" && (c as u32) >= 0x3000 { 0 } else { c as u32 })
        }
        fn shape(&self, r: &ShapeRequest) -> Result<Vec<ShapedGlyph>> {
            if r.direction == crysirror_core::service::ShapeDirection::TopToBottom {
                return Ok(r.text
                    .char_indices()
                    .map(|(b, c)| ShapedGlyph { glyph_id: c as u32, cluster: b as u32, x_advance: 0., y_advance: -r.size, x_offset: 0., y_offset: 0. })
                    .collect());
            }
            Ok(r.text
                .char_indices()
                .map(|(b, c)| ShapedGlyph {
                    glyph_id: c as u32,
                    cluster: b as u32,
                    x_advance: width(c) * r.size,
                    y_advance: 0.,
                    x_offset: 0.,
                    y_offset: 0.,
                })
                .collect())
        }
        fn outline_text(&self, r: &ShapeRequest) -> Result<OutlineText> {
            Ok(OutlineText { ascent: 0.8 * r.size, descent: 0.2 * r.size, ..Default::default() })
        }
        fn glyph_outline(&self, _: &str, size: f32, glyph: u32, _: &[([u8; 4], f32)]) -> Result<Vec<C>> {
            let c = char::from_u32(glyph).unwrap_or(' ');
            if c.is_whitespace() {
                return Ok(Vec::new());
            }
            let w = width(c) * size * 0.8;
            let (l, t) = (0.1 * size, -0.7 * size);
            Ok(vec![
                C::Move { to: [l, 0.] },
                C::Line { to: [l + w, 0.] },
                C::Line { to: [l + w, t] },
                C::Line { to: [l, t] },
                C::Close,
            ])
        }
    }

    pub fn face(alias: &str) -> Face {
        Face { alias: alias.into(), names: vec![alias.into()], weight: 400, italic: false, variations: Vec::new(), width_axis: None }
    }

    pub fn fonts() -> Fonts {
        let mut f = Fonts::new(Arc::new(Mock));
        f.register("latin", face("latin"));
        f.register("cjk", face("cjk"));
        f.register_collection("default", &["latin".into(), "cjk".into()]);
        f
    }
}
