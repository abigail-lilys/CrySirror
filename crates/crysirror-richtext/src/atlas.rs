// SPDX-License-Identifier: MPL-2.0
// Behaviour reference: wamsoft/richtext f5264691 TextureAtlas.
//! Glyph-cell atlas: each distinct glyph/style/appearance/decoration cell
//! is rasterised once, shelf-packed, and returned as copy rectangles.
use crate::{
    appearance::Appearance,
    font::{Fonts, TextStyle},
    paragraph::{HAlign, Paragraph, VAlign},
    render::{Canvas, GlyphRenderer, single},
    shape::{Glyph, TextLayout},
    styled::{Placement, PlacementKind, StyledLayout},
    timing::Resolved,
};
use anyhow::Result;
use std::collections::HashMap;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct CopyRect {
    pub src: [i32; 4],
    pub dst: [f32; 2],
    pub display_index: usize,
    pub char_index: usize,
    /// -1 when unset.
    pub delay: f32,
    pub link: Option<usize>,
    /// 0 base, 1 ruby, 2 vertical annotation.
    pub kind: u8,
}

/// A rasterised cell: non-premultiplied ARGB, offset from the glyph origin.
#[derive(Clone, Debug, Default)]
pub struct Cell {
    pub width: usize,
    pub height: usize,
    pub offset: [f32; 2],
    pub pixels: Vec<u32>,
}

#[derive(Clone, PartialEq, Eq, Hash)]
struct Key {
    face: String,
    variations: Vec<u32>,
    glyph: u32,
    size: u32,
    width: u32,
    fakery: u8,
    rot: i32,
    sx: i32,
    sy: i32,
    appearance: Vec<u32>,
    decoration_color: u32,
    decorations: [i32; 8],
}

fn key(g: &Glyph, style: &TextStyle, app: &Appearance, p: Option<&Placement>) -> Key {
    let size = if g.font_size > 0. { g.font_size } else { style.font_size };
    let mut appearance = Vec::new();
    app.key(&mut appearance);
    let mut k = Key {
        face: g.face.alias.clone(),
        variations: g.variations().iter().flat_map(|(t, v)| [u32::from_le_bytes(*t), v.to_bits()]).collect(),
        glyph: g.id,
        size: (size * 64. + 0.5) as u32,
        width: (style.font_width * 64. + 0.5) as u32,
        fakery: u8::from(g.fake_bold) | (u8::from(g.fake_italic) << 1),
        rot: (g.rotation * 4096.).round() as i32,
        sx: (g.scale_x * 4096.).round() as i32,
        sy: (g.scale_y * 4096.).round() as i32,
        appearance,
        decoration_color: 0,
        decorations: [0; 8],
    };
    if let Some(p) = p.filter(|p| !p.decorations.is_empty()) {
        k.decoration_color = p.decoration_color;
        for (i, d) in p.decorations.iter().take(2).enumerate() {
            let q = |v: f32| (v * 64.).round() as i32;
            k.decorations[i * 4..i * 4 + 4].copy_from_slice(&[q(d.x), q(d.y), q(d.width), q(d.height) | (i32::from(d.cap_start) << 29) | (i32::from(d.cap_end) << 30)]);
        }
    }
    k
}

/// rasterizeGlyphCell: the glyph drawn at the centre of a square large
/// enough for every layer, then cropped to the painted pixels plus one.
pub fn rasterize_cell(fonts: &Fonts, g: &Glyph, style: &TextStyle, app: &Appearance, p: Option<&Placement>) -> Result<Cell> {
    let (mut max_stroke, mut max_off) = (0f32, 0f32);
    for ds in app.styles() {
        if ds.kind == crate::appearance::Kind::Stroke {
            max_stroke = max_stroke.max(ds.stroke_width);
        }
        max_off = max_off.max(ds.offset[0].abs().max(ds.offset[1].abs()));
    }
    let size = if g.font_size > 0. { g.font_size } else { style.font_size };
    let scale = g.scale_x.abs().max(g.scale_y.abs()).max(1.);
    let mut extent = g.advance.abs().max(size) * scale * 1.6;
    for d in p.map_or(&[][..], |p| &p.decorations[..]) {
        extent = extent.max(d.x.abs().max((d.x + d.width).abs())).max(d.y.abs().max((d.y + d.height).abs()));
    }
    let half = (extent + max_stroke + max_off).ceil() as i32 + 4;
    let dim = (half * 2) as usize;
    let mut temp = vec![0u32; dim * dim];
    {
        let mut c = Canvas { pixels: &mut temp, width: dim as i32, height: dim as i32, stride: dim };
        let mut r = GlyphRenderer::default();
        r.use_cache = false;
        let pen = half as f32;
        let (x, y) = (pen - g.x, pen - g.y);
        match p.filter(|p| !p.decorations.is_empty()) {
            Some(p) if !app.is_empty() => {
                for ds in app.styles() {
                    r.render_glyph(fonts, &mut c, g, x, y, style, &single(ds))?;
                    for d in &p.decorations {
                        if let Some([rx, ry, rw, rh]) = d.rect(ds) {
                            c.fill_rect_f(pen + rx, pen + ry, rw, rh, ds.argb);
                        }
                    }
                }
            }
            p => {
                r.render_glyph(fonts, &mut c, g, x, y, style, app)?;
                for d in p.map_or(&[][..], |p| &p.decorations[..]) {
                    c.fill_rect_f(pen + d.x, pen + d.y, d.width, d.height, p.map_or(0, |p| p.decoration_color));
                }
            }
        }
    }
    let (mut x0, mut y0, mut x1, mut y1) = (dim, dim, 0usize, 0usize);
    let mut any = false;
    for yy in 0..dim {
        for xx in 0..dim {
            if temp[yy * dim + xx] >> 24 != 0 {
                any = true;
                (x0, y0, x1, y1) = (x0.min(xx), y0.min(yy), x1.max(xx), y1.max(yy));
            }
        }
    }
    if !any {
        return Ok(Cell { width: 1, height: 1, offset: [0., 0.], pixels: vec![0] });
    }
    let (x0, y0, x1, y1) = (x0.saturating_sub(1), y0.saturating_sub(1), (x1 + 1).min(dim - 1), (y1 + 1).min(dim - 1));
    let (w, h) = (x1 - x0 + 1, y1 - y0 + 1);
    let mut pixels = Vec::with_capacity(w * h);
    for yy in y0..=y1 {
        pixels.extend_from_slice(&temp[yy * dim + x0..yy * dim + x0 + w]);
    }
    Ok(Cell { width: w, height: h, offset: [x0 as f32 - half as f32, y0 as f32 - half as f32], pixels })
}

#[derive(Clone, Copy)]
struct Entry {
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    offset: [f32; 2],
}

/// TextureAtlas over an owned ARGB buffer the size of the target texture.
#[derive(Default)]
pub struct Atlas {
    pub width: usize,
    pub height: usize,
    pub buffer: Vec<u32>,
    map: HashMap<Key, Entry>,
    cur: (usize, usize),
    shelf: usize,
    padding: usize,
}

impl Atlas {
    pub fn new(width: usize, height: usize) -> Self {
        Self { width, height, buffer: vec![0; width * height], map: HashMap::new(), cur: (0, 0), shelf: 0, padding: 1 }
    }

    pub fn clear(&mut self) {
        self.map.clear();
        self.cur = (0, 0);
        self.shelf = 0;
        self.buffer.fill(0);
    }

    fn allocate(&mut self, w: usize, h: usize) -> Option<(usize, usize)> {
        if self.width == 0 || self.height == 0 {
            return None;
        }
        let (w, h) = (w + self.padding, h + self.padding);
        if self.cur.0 + w <= self.width {
            let at = self.cur;
            self.cur.0 += w;
            self.shelf = self.shelf.max(h);
            return Some(at);
        }
        self.cur = (0, self.cur.1 + self.shelf);
        self.shelf = 0;
        if self.cur.1 + h > self.height || w > self.width {
            return None;
        }
        let at = self.cur;
        self.cur.0 += w;
        self.shelf = h;
        Some(at)
    }

    fn store(&mut self, k: Key, c: &Cell) -> bool {
        let Some((ax, ay)) = self.allocate(c.width, c.height) else { return false };
        let cw = c.width.min(self.width - ax);
        for row in 0..c.height {
            let dy = ay + row;
            if dy >= self.height {
                break;
            }
            self.buffer[dy * self.width + ax..][..cw].copy_from_slice(&c.pixels[row * c.width..][..cw]);
        }
        self.map.insert(k, Entry { x: ax as i32, y: ay as i32, w: c.width as i32, h: c.height as i32, offset: c.offset });
        true
    }

    fn add_glyph(&mut self, fonts: &Fonts, g: &Glyph, style: &TextStyle, app: &Appearance, p: Option<&Placement>) -> Result<bool> {
        let k = key(g, style, app, p);
        if self.map.contains_key(&k) {
            return Ok(true);
        }
        let cell = rasterize_cell(fonts, g, style, app, p)?;
        Ok(self.store(k, &cell))
    }

    /// addLayout: false when the atlas overflowed.
    pub fn add_layout(&mut self, fonts: &Fonts, l: &TextLayout, app: &Appearance) -> Result<bool> {
        for g in &l.glyphs {
            if !self.add_glyph(fonts, g, &l.style, app, None)? {
                return Ok(false);
            }
        }
        Ok(true)
    }

    pub fn add_paragraph(&mut self, fonts: &Fonts, p: &Paragraph, style: &TextStyle, app: &Appearance) -> Result<bool> {
        for i in 0..p.lines.len() {
            if !self.add_layout(fonts, &p.line_layout(fonts, i, style)?, app)? {
                return Ok(false);
            }
        }
        Ok(true)
    }

    pub fn add_styled(&mut self, fonts: &Fonts, sl: &StyledLayout) -> Result<bool> {
        if !sl.valid {
            return Ok(false);
        }
        for p in &sl.placements {
            if !self.add_glyph(fonts, &p.glyph, &sl.placement_styles[p.style], sl.appearance(p), Some(p))? {
                return Ok(false);
            }
        }
        Ok(true)
    }

    fn threshold(chars: impl Iterator<Item = usize>, max: Option<usize>) -> usize {
        let Some(n) = max else { return usize::MAX };
        let mut v: Vec<usize> = chars.collect();
        v.sort_unstable();
        v.dedup();
        v.get(n).copied().unwrap_or(usize::MAX)
    }

    pub fn copy_rects_layout(&self, l: &TextLayout, x: f32, y: f32, app: &Appearance, max: Option<usize>) -> Vec<CopyRect> {
        let limit = Self::threshold(l.glyphs.iter().map(|g| g.char_index), max);
        let mut out = Vec::new();
        for g in l.glyphs.iter().filter(|g| g.char_index < limit) {
            let Some(e) = self.map.get(&key(g, &l.style, app, None)) else { continue };
            out.push(CopyRect { src: [e.x, e.y, e.w, e.h], dst: [x + g.x + e.offset[0], y + g.y + e.offset[1]], display_index: out.len(), char_index: g.char_index, delay: -1., link: None, kind: 0 });
        }
        out
    }

    #[allow(clippy::too_many_arguments)]
    pub fn copy_rects_paragraph(&self, fonts: &Fonts, p: &Paragraph, rect: [f32; 4], align: (HAlign, VAlign), style: &TextStyle, app: &Appearance, max: Option<usize>) -> Result<Vec<CopyRect>> {
        let mut out = Vec::new();
        let mut remaining = max;
        for i in 0..p.lines.len() {
            if remaining == Some(0) {
                break;
            }
            let pos = p.line_position(i, rect, align.0, align.1);
            let l = p.line_layout(fonts, i, style)?;
            for mut cr in self.copy_rects_layout(&l, pos.x, pos.y, app, remaining) {
                cr.display_index = out.len();
                out.push(cr);
            }
            if let Some(r) = remaining.as_mut() {
                *r -= (*r).min(l.char_count());
            }
        }
        Ok(out)
    }

    pub fn copy_rects_styled(&self, sl: &StyledLayout, x: f32, y: f32, max: Option<usize>, timings: Option<&[Resolved]>) -> Vec<CopyRect> {
        let mut out = Vec::new();
        if !sl.valid {
            return out;
        }
        let delays: HashMap<i32, f32> = timings.unwrap_or(&[]).iter().map(|t| (t.index, t.delay)).collect();
        let limit = Self::threshold(sl.placements.iter().filter(|p| p.kind == PlacementKind::Base).map(|p| p.char_index), max);
        for p in sl.placements.iter().filter(|p| p.char_index < limit) {
            let Some(e) = self.map.get(&key(&p.glyph, &sl.placement_styles[p.style], sl.appearance(p), Some(p))) else { continue };
            out.push(CopyRect {
                src: [e.x, e.y, e.w, e.h],
                dst: [x + p.glyph.x + e.offset[0], y + p.glyph.y + e.offset[1]],
                display_index: out.len(),
                char_index: p.char_index,
                delay: delays.get(&(p.char_index as i32)).copied().unwrap_or(-1.),
                link: sl.parsed.links.iter().position(|l| (l.start..l.end).contains(&p.char_index)),
                kind: match p.kind {
                    PlacementKind::Base => 0,
                    PlacementKind::Ruby => 1,
                    PlacementKind::Annotation => 2,
                },
            });
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::shape::utf16;

    #[test]
    fn cells_deduplicate_and_map_back_to_positions() {
        let f = crate::tests::fonts();
        let style = TextStyle { collection: f.collection("default"), font_size: 20., ..TextStyle::default() };
        let l = f.layout(&utf16("aba"), &style).unwrap();
        let app = Appearance::default_white();
        let mut a = Atlas::new(64, 64);
        assert!(a.add_layout(&f, &l, &app).unwrap());
        assert_eq!(a.map.len(), 2);
        let r = a.copy_rects_layout(&l, 0., 20., &app, None);
        assert_eq!(r.len(), 3);
        assert_eq!(r[0].src, r[2].src);
        // Cell crops one pixel around the box x 2..10, y 6..20.
        assert_eq!((r[0].dst, r[0].src[2], r[0].src[3]), ([1., 5.], 10, 16));
        assert_eq!(r[2].dst[0], 21.);
        assert_eq!(a.copy_rects_layout(&l, 0., 20., &app, Some(1)).len(), 1);
    }
}
