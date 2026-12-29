// SPDX-License-Identifier: MPL-2.0
// Behaviour reference: wamsoft/richtext f5264691 GlyphRenderer, TextRenderer,
// Raster and GlyphTransform.
//! Glyph rasterisation into non-premultiplied ARGB8888 buffers. Every
//! transform (size, fake width and italic, glyph scale and rotation, pixel
//! phase) is applied to the outline before coverage is computed; masks are
//! cached by the 2x2 matrix and quarter-pixel phase.
use crate::{
    appearance::{Appearance, DrawStyle, Kind, StrokeCap, StrokeJoin},
    font::{Fonts, TextStyle},
    paragraph::{HAlign, Paragraph, VAlign},
    shape::{Glyph, TextLayout},
    styled::{PlacementKind, StyledLayout},
    vertical::VerticalParagraph,
};
use anyhow::Result;
use crysirror_core::vector_scene::PathCommand;
use std::collections::HashMap;

/// A borrowed ARGB8888 surface (`0xAARRGGBB` words).
pub struct Canvas<'a> {
    pub pixels: &'a mut [u32],
    pub width: i32,
    pub height: i32,
    /// Row stride in pixels.
    pub stride: usize,
}

fn blend(dst: &mut u32, r: u32, g: u32, b: u32, sa: u32) {
    if sa == 0 {
        return;
    }
    if sa == 255 {
        *dst = 0xff00_0000 | (r << 16) | (g << 8) | b;
        return;
    }
    let (da, dr, dg, db) = (*dst >> 24, (*dst >> 16) & 0xff, (*dst >> 8) & 0xff, *dst & 0xff);
    let contrib = da * (255 - sa) / 255;
    let oa = sa + contrib;
    if oa == 0 {
        *dst = 0;
        return;
    }
    let c = |s: u32, d: u32| (s * sa + d * contrib) / oa;
    *dst = (oa << 24) | (c(r, dr) << 16) | (c(g, dg) << 8) | c(b, db);
}

fn split(argb: u32) -> (u32, u32, u32, u32) {
    (argb >> 24, (argb >> 16) & 0xff, (argb >> 8) & 0xff, argb & 0xff)
}

impl Canvas<'_> {
    fn row(&mut self, y: i32) -> &mut [u32] {
        let s = y as usize * self.stride;
        &mut self.pixels[s..s + self.width as usize]
    }

    pub fn fill_rect(&mut self, x: i32, y: i32, w: i32, h: i32, argb: u32) {
        let (sa, r, g, b) = split(argb);
        if w <= 0 || h <= 0 || sa == 0 {
            return;
        }
        let (x0, y0, x1, y1) = (x.max(0), y.max(0), (x + w).min(self.width), (y + h).min(self.height));
        for yy in y0..y1 {
            let row = self.row(yy);
            for p in &mut row[x0 as usize..x1.max(x0) as usize] {
                blend(p, r, g, b, sa);
            }
        }
    }

    /// fillRectF: fractional edges get partial coverage.
    pub fn fill_rect_f(&mut self, x: f32, y: f32, w: f32, h: f32, argb: u32) {
        let (sa, r, g, b) = split(argb);
        if w <= 0. || h <= 0. || sa == 0 {
            return;
        }
        let (fx1, fy1) = (x + w, y + h);
        let (ix0, iy0) = ((x.floor() as i32).max(0), (y.floor() as i32).max(0));
        let (ix1, iy1) = ((fx1.ceil() as i32).min(self.width), (fy1.ceil() as i32).min(self.height));
        for py in iy0..iy1 {
            let cy = fy1.min(py as f32 + 1.) - y.max(py as f32);
            if cy <= 0. {
                continue;
            }
            let row = self.row(py);
            for px in ix0..ix1 {
                let cx = fx1.min(px as f32 + 1.) - x.max(px as f32);
                if cx > 0. {
                    blend(&mut row[px as usize], r, g, b, (sa as f32 * cx * cy + 0.5) as u32);
                }
            }
        }
    }

    pub fn blend_mask(&mut self, m: &Mask, ox: i32, oy: i32, argb: u32) {
        let (a, r, g, b) = split(argb);
        if a == 0 || m.width == 0 || m.rows == 0 {
            return;
        }
        let (w, h) = (m.width as i32, m.rows as i32);
        let (sy0, sy1) = ((-oy).max(0), h.min(self.height - oy));
        let (sx0, sx1) = ((-ox).max(0), w.min(self.width - ox));
        for my in sy0..sy1 {
            let src = &m.coverage[my as usize * m.width..][..m.width];
            let row = self.row(oy + my);
            for mx in sx0..sx1 {
                let cov = u32::from(src[mx as usize]);
                if cov != 0 {
                    blend(&mut row[(ox + mx) as usize], r, g, b, (cov * a + 127) / 255);
                }
            }
        }
    }

    /// drawRect: filled rectangle with an optional centred frame.
    pub fn draw_rect(&mut self, x: f32, y: f32, w: f32, h: f32, fill: u32, stroke: u32, sw: f32) {
        if fill != 0 {
            self.fill_rect_f(x, y, w, h, fill);
        }
        if sw > 0. && stroke != 0 {
            let hw = sw * 0.5;
            let (l, t, ww) = (x - hw, y - hw, w + sw);
            self.fill_rect_f(l, t, ww, sw, stroke);
            self.fill_rect_f(l, y + h - hw, ww, sw, stroke);
            self.fill_rect_f(l, y + hw, sw, h - sw, stroke);
            self.fill_rect_f(x + w - hw, y + hw, sw, h - sw, stroke);
        }
    }
}

/// 8-bit coverage; `left`/`top` place it relative to the integer pen.
#[derive(Clone, Debug, Default)]
pub struct Mask {
    pub left: i32,
    pub top: i32,
    pub width: usize,
    pub rows: usize,
    pub coverage: Vec<u8>,
}

/// Row-major 2x2 matrix [e11 e12; e21 e22], y down.
pub type M2 = [f32; 4];

fn mul(a: M2, b: M2) -> M2 {
    [a[0] * b[0] + a[1] * b[2], a[0] * b[1] + a[1] * b[3], a[2] * b[0] + a[3] * b[2], a[2] * b[1] + a[3] * b[3]]
}

/// makeGlyphMatrix: fake width/italic, then glyph scale, then rotation.
pub fn glyph_matrix(g: &Glyph, fake_scale_x: f32) -> M2 {
    let mut m = [fake_scale_x, if g.fake_italic { -0.25 } else { 0. }, 0., 1.];
    if g.scale_x != 1. || g.scale_y != 1. {
        m = mul([g.scale_x, 0., 0., g.scale_y], m);
    }
    if g.rotation != 0. {
        let (s, c) = g.rotation.sin_cos();
        m = mul([c, s, -s, c], m);
    }
    m
}

#[derive(Clone, PartialEq, Eq, Hash)]
struct Key {
    alias: String,
    glyph: u32,
    size: u32,
    width: u32,
    stroke: u32,
    mat: [i32; 4],
    phase: (u8, u8),
    join_cap: u8,
    variations: Vec<u32>,
}

fn phase(v: f32) -> (u8, f32) {
    let f = v.floor();
    (((v - f) * 4. + 0.5).clamp(0., 3.) as u8, f)
}

pub struct StrokeParams {
    pub width: f32,
    pub join: StrokeJoin,
    pub cap: StrokeCap,
    pub miter: f32,
}

/// Coverage of a transformed outline. Outline points are pixels at the
/// glyph size relative to the pen; `m` is applied, then (dx, dy).
pub fn rasterize(outline: &[PathCommand], m: M2, d: (f32, f32), stroke: Option<&StrokeParams>) -> Option<Mask> {
    let t = |p: [f32; 2]| (m[0] * p[0] + m[1] * p[1] + d.0, m[2] * p[0] + m[3] * p[1] + d.1);
    let mut pb = tiny_skia::PathBuilder::new();
    for c in outline {
        match *c {
            PathCommand::Move { to } => {
                let (x, y) = t(to);
                pb.move_to(x, y);
            }
            PathCommand::Line { to } => {
                let (x, y) = t(to);
                pb.line_to(x, y);
            }
            PathCommand::Quad { control, to } => {
                let ((a, b), (x, y)) = (t(control), t(to));
                pb.quad_to(a, b, x, y);
            }
            PathCommand::Cubic { control1, control2, to } => {
                let ((a, b), (e, f), (x, y)) = (t(control1), t(control2), t(to));
                pb.cubic_to(a, b, e, f, x, y);
            }
            PathCommand::Close => pb.close(),
        }
    }
    let mut path = pb.finish()?;
    if let Some(s) = stroke {
        let st = tiny_skia::Stroke {
            width: s.width,
            miter_limit: s.miter,
            line_cap: match s.cap {
                StrokeCap::Butt => tiny_skia::LineCap::Butt,
                StrokeCap::Square => tiny_skia::LineCap::Square,
                StrokeCap::Round => tiny_skia::LineCap::Round,
            },
            line_join: match s.join {
                StrokeJoin::Miter => tiny_skia::LineJoin::Miter,
                StrokeJoin::Bevel => tiny_skia::LineJoin::Bevel,
                StrokeJoin::Round => tiny_skia::LineJoin::Round,
            },
            dash: None,
        };
        path = path.stroke(&st, 1.)?;
    }
    let b = path.bounds();
    let (left, top) = (b.left().floor() as i32, b.top().floor() as i32);
    let (w, h) = ((b.right().ceil() as i32 - left).max(0) as u32, (b.bottom().ceil() as i32 - top).max(0) as u32);
    if w == 0 || h == 0 || w > 8192 || h > 8192 {
        return None;
    }
    let mut mask = tiny_skia::Mask::new(w, h)?;
    mask.fill_path(&path, tiny_skia::FillRule::Winding, true, tiny_skia::Transform::from_translate(-left as f32, -top as f32));
    Some(Mask { left, top, width: w as usize, rows: h as usize, coverage: mask.data().to_vec() })
}

/// GlyphRenderer with its mask cache.
pub struct GlyphRenderer {
    pub use_cache: bool,
    pub cache_max_bytes: usize,
    cache: HashMap<Key, Option<Mask>>,
    used: usize,
}

impl Default for GlyphRenderer {
    fn default() -> Self {
        Self { use_cache: true, cache_max_bytes: 64 << 20, cache: HashMap::new(), used: 0 }
    }
}

impl GlyphRenderer {
    pub fn clear_cache(&mut self) {
        self.cache.clear();
        self.used = 0;
    }

    pub fn set_cache_max_size(&mut self, bytes: usize) {
        self.cache_max_bytes = bytes;
    }

    /// renderGlyph: every appearance layer, bottom first.
    pub fn render_glyph(&mut self, fonts: &Fonts, c: &mut Canvas, g: &Glyph, x: f32, y: f32, style: &TextStyle, app: &Appearance) -> Result<()> {
        let size = if g.font_size > 0. { g.font_size } else { style.font_size };
        let (fake_x, _) = Fonts::width_of(&g.face, style.font_width);
        let fake_bold = if g.fake_bold { size / 24. } else { 0. };
        let gm = glyph_matrix(g, fake_x);
        let (gx, gy) = (x + g.x, y + g.y);
        for ds in app.styles() {
            let (ox, oy) = (gx + ds.offset[0], gy + ds.offset[1]);
            match ds.kind {
                Kind::Fill => {
                    self.blend_glyph(fonts, c, g, (ox, oy), gm, size, style.font_width, None, ds.argb)?;
                    if fake_bold > 0. {
                        let sp = StrokeParams { width: fake_bold, join: StrokeJoin::Round, cap: StrokeCap::Round, miter: 4. };
                        self.blend_glyph(fonts, c, g, (ox, oy), gm, size, style.font_width, Some(&sp), ds.argb)?;
                    }
                }
                Kind::Stroke => {
                    let sp = StrokeParams { width: ds.stroke_width + fake_bold, join: ds.join, cap: ds.cap, miter: ds.miter_limit };
                    self.blend_glyph(fonts, c, g, (ox, oy), gm, size, style.font_width, Some(&sp), ds.argb)?;
                }
            }
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn blend_glyph(&mut self, fonts: &Fonts, c: &mut Canvas, g: &Glyph, pen: (f32, f32), m: M2, size: f32, font_width: f32, stroke: Option<&StrokeParams>, argb: u32) -> Result<()> {
        if argb >> 24 == 0 {
            return Ok(());
        }
        let variations = g.variations();
        let outline = fonts.outline(&g.face, size, g.id, &variations)?;
        if !self.use_cache {
            if let Some(mask) = rasterize(&outline, m, pen, stroke) {
                c.blend_mask(&mask, mask.left, mask.top, argb);
            }
            return Ok(());
        }
        let ((px, bx), (py, by)) = (phase(pen.0), phase(pen.1));
        let key = Key {
            alias: g.face.alias.clone(),
            glyph: g.id,
            size: (size * 64. + 0.5) as u32,
            width: (font_width * 64. + 0.5) as u32,
            stroke: stroke.map_or(0, |s| (s.width * 64. + 0.5) as u32),
            mat: m.map(|v| (v * 4096.).round() as i32),
            phase: (px, py),
            join_cap: stroke.map_or(0, |s| 1 + s.join as u8 * 4 + s.cap as u8),
            variations: variations.iter().flat_map(|(t, v)| [u32::from_le_bytes(*t), v.to_bits()]).collect(),
        };
        if !self.cache.contains_key(&key) {
            let mask = rasterize(&outline, m, (f32::from(px) * 0.25, f32::from(py) * 0.25), stroke);
            self.used += mask.as_ref().map_or(0, |m| m.coverage.len());
            self.cache.insert(key.clone(), mask);
            if self.cache_max_bytes != 0 && self.used > self.cache_max_bytes {
                // evictCacheIfNeeded drops everything, then the new mask is
                // rebuilt on the next request.
                let keep = self.cache.remove(&key).flatten();
                self.clear_cache();
                if let Some(mask) = keep {
                    c.blend_mask(&mask, bx as i32 + mask.left, by as i32 + mask.top, argb);
                }
                return Ok(());
            }
        }
        if let Some(Some(mask)) = self.cache.get(&key) {
            c.blend_mask(mask, bx as i32 + mask.left, by as i32 + mask.top, argb);
        }
        Ok(())
    }

}

/// A drawing sink: the CPU canvas or a shared vector scene.
pub trait Target {
    fn glyph(&mut self, fonts: &Fonts, g: &Glyph, x: f32, y: f32, style: &TextStyle, app: &Appearance) -> Result<()>;
    fn rect(&mut self, x: f32, y: f32, w: f32, h: f32, argb: u32);
}

/// GlyphRenderer drawing into a Canvas.
pub struct CanvasTarget<'r, 'c, 'p> {
    pub renderer: &'r mut GlyphRenderer,
    pub canvas: &'c mut Canvas<'p>,
}

impl Target for CanvasTarget<'_, '_, '_> {
    fn glyph(&mut self, fonts: &Fonts, g: &Glyph, x: f32, y: f32, style: &TextStyle, app: &Appearance) -> Result<()> {
        self.renderer.render_glyph(fonts, self.canvas, g, x, y, style, app)
    }

    fn rect(&mut self, x: f32, y: f32, w: f32, h: f32, argb: u32) {
        self.canvas.fill_rect_f(x, y, w, h, argb);
    }
}

fn glyphs_until(glyphs: &[Glyph], max: Option<usize>) -> usize {
    match max {
        None => usize::MAX,
        Some(n) => {
            let mut v: Vec<usize> = glyphs.iter().map(|g| g.char_index).collect();
            v.sort_unstable();
            v.dedup();
            v.get(n).copied().unwrap_or(usize::MAX)
        }
    }
}

/// drawLayout: returns [x, y, w, h] of the layout bounds.
pub fn draw_layout(t: &mut impl Target, fonts: &Fonts, l: &TextLayout, x: f32, y: f32, app: &Appearance, max: Option<usize>) -> Result<[f32; 4]> {
    let limit = glyphs_until(&l.glyphs, max);
    for g in l.glyphs.iter().filter(|g| g.char_index < limit) {
        t.glyph(fonts, g, x, y, &l.style, app)?;
    }
    let b = l.bounds;
    let (top, bottom) = (y - b[1], y - b[3]);
    Ok([x + b[0], top, b[2] - b[0], bottom - top])
}

/// drawParagraphLayout.
#[allow(clippy::too_many_arguments)]
pub fn draw_paragraph(t: &mut impl Target, fonts: &Fonts, p: &Paragraph, rect: [f32; 4], align: (HAlign, VAlign), style: &TextStyle, app: &Appearance, max: Option<usize>) -> Result<[f32; 4]> {
    let mut total: Option<[f32; 4]> = None;
    let mut remaining = max;
    for i in 0..p.lines.len() {
        if remaining == Some(0) {
            break;
        }
        let pos = p.line_position(i, rect, align.0, align.1);
        let l = p.line_layout(fonts, i, style)?;
        let b = draw_layout(t, fonts, &l, pos.x, pos.y, app, remaining)?;
        if let Some(r) = remaining.as_mut() {
            *r -= (*r).min(l.char_count());
        }
        total = Some(match total {
            None => b,
            Some(o) => {
                let (l0, t0) = (o[0].min(b[0]), o[1].min(b[1]));
                let (r0, b0) = ((o[0] + o[2]).max(b[0] + b[2]), (o[1] + o[3]).max(b[1] + b[3]));
                [l0, t0, r0 - l0, b0 - t0]
            }
        });
    }
    Ok(total.unwrap_or_default())
}

/// drawVerticalParagraphLayout.
pub fn draw_vertical(t: &mut impl Target, fonts: &Fonts, p: &VerticalParagraph, origin: (f32, f32), app: &Appearance, max: Option<usize>) -> Result<[f32; 4]> {
    let mut remaining = max;
    let mut ext: Option<(f32, f32, f32)> = None;
    for (i, line) in p.lines.iter().enumerate() {
        if remaining == Some(0) {
            break;
        }
        let [px, py] = p.line_position(i, origin.0, origin.1);
        let limit = glyphs_until(&line.glyphs, remaining);
        for g in line.glyphs.iter().filter(|g| g.char_index < limit) {
            t.glyph(fonts, g, px, py, &p.style, app)?;
        }
        if let Some(r) = remaining.as_mut() {
            let mut v: Vec<usize> = line.glyphs.iter().map(|g| g.char_index).collect();
            v.sort_unstable();
            v.dedup();
            *r -= (*r).min(v.len());
        }
        let (l, r) = (px + line.extent_left, px + line.extent_right);
        ext = Some(ext.map_or((l, r, line.length), |e| (e.0.min(l), e.1.max(r), e.2.max(line.length))));
    }
    Ok(ext.map_or([0.; 4], |(l, r, len)| [l, origin.1, r - l, len]))
}

/// drawStyledLayout: per placement, per appearance layer, with the glyph's
/// decorations drawn in the same layer.
pub fn draw_styled(t: &mut impl Target, fonts: &Fonts, sl: &StyledLayout, x: f32, y: f32, max: Option<usize>) -> Result<[f32; 4]> {
    if !sl.valid {
        return Ok([0.; 4]);
    }
    let mut limit = usize::MAX;
    if let Some(n) = max {
        let mut v: Vec<usize> = sl.placements.iter().filter(|p| p.kind == PlacementKind::Base).map(|p| p.char_index).collect();
        v.sort_unstable();
        v.dedup();
        limit = v.get(n).copied().unwrap_or(usize::MAX);
    }
    for p in sl.placements.iter().filter(|p| p.char_index < limit) {
        let style = &sl.placement_styles[p.style];
        let app = sl.appearance(p);
        let (px, py) = (x + p.glyph.x, y + p.glyph.y);
        if p.decorations.is_empty() {
            t.glyph(fonts, &p.glyph, x, y, style, app)?;
            continue;
        }
        if app.is_empty() {
            t.glyph(fonts, &p.glyph, x, y, style, app)?;
            for d in &p.decorations {
                t.rect(px + d.x, py + d.y, d.width, d.height, p.decoration_color);
            }
            continue;
        }
        for ds in app.styles() {
            t.glyph(fonts, &p.glyph, x, y, style, &single(ds))?;
            for d in &p.decorations {
                if let Some([rx, ry, rw, rh]) = d.rect(ds) {
                    t.rect(px + rx, py + ry, rw, rh, ds.argb);
                }
            }
        }
    }
    let b = sl.bounds;
    Ok([x + b[0], y + b[1], b[2], b[3]])
}

/// Collects shared vector-scene nodes with the same layering as the CPU
/// renderer. Outlines are pre-transformed so stroke widths stay in device
/// pixels (the original strokes the transformed outline).
#[derive(Default)]
pub struct SceneTarget {
    pub nodes: Vec<crysirror_core::vector_scene::VectorNode>,
    /// Union of painted node bounds (x0, y0, x1, y1), approximate.
    pub bounds: Option<[f32; 4]>,
}

fn rgba(argb: u32) -> [u8; 4] {
    [(argb >> 16) as u8, (argb >> 8) as u8, argb as u8, (argb >> 24) as u8]
}

impl SceneTarget {
    fn push(&mut self, commands: Vec<PathCommand>, fill: Option<u32>, stroke: Option<(&StrokeParams, u32)>) {
        use crysirror_core::vector_scene::{VectorBrush, VectorLineCap, VectorLineJoin, VectorNode, VectorStroke};
        if commands.is_empty() {
            return;
        }
        let grow = stroke.map_or(0., |s| s.0.width / 2. * s.0.miter.max(1.));
        for c in &commands {
            let pts: &[[f32; 2]] = match c {
                PathCommand::Move { to } | PathCommand::Line { to } => std::slice::from_ref(to),
                PathCommand::Quad { control, to } => &[*control, *to][..],
                PathCommand::Cubic { control1, control2, to } => &[*control1, *control2, *to][..],
                PathCommand::Close => &[],
            };
            for p in pts.to_vec() {
                let b = self.bounds.get_or_insert([p[0] - grow, p[1] - grow, p[0] + grow, p[1] + grow]);
                *b = [b[0].min(p[0] - grow), b[1].min(p[1] - grow), b[2].max(p[0] + grow), b[3].max(p[1] + grow)];
            }
        }
        let stroke = stroke.map(|(s, argb)| VectorStroke {
            brush: VectorBrush::Solid { color: rgba(argb) },
            width: s.width,
            cap: match s.cap {
                StrokeCap::Butt => VectorLineCap::Butt,
                StrokeCap::Round => VectorLineCap::Round,
                StrokeCap::Square => VectorLineCap::Square,
            },
            join: match s.join {
                StrokeJoin::Miter => VectorLineJoin::Miter,
                StrokeJoin::Round => VectorLineJoin::Round,
                StrokeJoin::Bevel => VectorLineJoin::Bevel,
            },
            miter_limit: s.miter,
            dash: Vec::new(),
            dash_offset: 0.,
            start_cap: None,
            end_cap: None,
            inset: false,
            outset: false, side: 0,
            compound: Vec::new(),
            min_device_width: 0.,
        });
        self.nodes.push(VectorNode::Path {
            commands,
            transform: [1., 0., 0., 1., 0., 0.],
            fill: fill.map(|c| VectorBrush::Solid { color: rgba(c) }),
            stroke,
            even_odd: false,
            anti_alias: true,
        });
    }
}

/// Outline commands mapped by `m` then translated.
pub fn transform_outline(outline: &[PathCommand], m: M2, d: (f32, f32)) -> Vec<PathCommand> {
    let t = |p: [f32; 2]| [m[0] * p[0] + m[1] * p[1] + d.0, m[2] * p[0] + m[3] * p[1] + d.1];
    outline
        .iter()
        .map(|c| match *c {
            PathCommand::Move { to } => PathCommand::Move { to: t(to) },
            PathCommand::Line { to } => PathCommand::Line { to: t(to) },
            PathCommand::Quad { control, to } => PathCommand::Quad { control: t(control), to: t(to) },
            PathCommand::Cubic { control1, control2, to } => PathCommand::Cubic { control1: t(control1), control2: t(control2), to: t(to) },
            PathCommand::Close => PathCommand::Close,
        })
        .collect()
}

impl Target for SceneTarget {
    fn glyph(&mut self, fonts: &Fonts, g: &Glyph, x: f32, y: f32, style: &TextStyle, app: &Appearance) -> Result<()> {
        let size = if g.font_size > 0. { g.font_size } else { style.font_size };
        let (fake_x, _) = Fonts::width_of(&g.face, style.font_width);
        let fake_bold = if g.fake_bold { size / 24. } else { 0. };
        let m = glyph_matrix(g, fake_x);
        let outline = fonts.outline(&g.face, size, g.id, &g.variations())?;
        for ds in app.styles() {
            if ds.argb >> 24 == 0 {
                continue;
            }
            let path = transform_outline(&outline, m, (x + g.x + ds.offset[0], y + g.y + ds.offset[1]));
            match ds.kind {
                Kind::Fill => {
                    self.push(path.clone(), Some(ds.argb), None);
                    if fake_bold > 0. {
                        let sp = StrokeParams { width: fake_bold, join: StrokeJoin::Round, cap: StrokeCap::Round, miter: 4. };
                        self.push(path, None, Some((&sp, ds.argb)));
                    }
                }
                Kind::Stroke => {
                    let sp = StrokeParams { width: ds.stroke_width + fake_bold, join: ds.join, cap: ds.cap, miter: ds.miter_limit };
                    self.push(path, None, Some((&sp, ds.argb)));
                }
            }
        }
        Ok(())
    }

    fn rect(&mut self, x: f32, y: f32, w: f32, h: f32, argb: u32) {
        if w <= 0. || h <= 0. || argb >> 24 == 0 {
            return;
        }
        let r = vec![
            PathCommand::Move { to: [x, y] },
            PathCommand::Line { to: [x + w, y] },
            PathCommand::Line { to: [x + w, y + h] },
            PathCommand::Line { to: [x, y + h] },
            PathCommand::Close,
        ];
        self.push(r, Some(argb), None);
    }
}

/// A single layer (used by the atlas to rasterise one style at a time).
pub fn single(ds: &DrawStyle) -> Appearance {
    let mut a = Appearance::default();
    a.add_style(ds.clone());
    a
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::shape::utf16;

    #[test]
    fn scene_nodes_follow_appearance_layers() {
        let f = crate::tests::fonts();
        let style = TextStyle { collection: f.collection("default"), font_size: 20., ..TextStyle::default() };
        let l = f.layout(&utf16("a"), &style).unwrap();
        let mut app = Appearance::default();
        app.add_fill(0xff10_2030, 0., 0.);
        app.add_outline(0x8000_0000, 2., 0., 0.);
        let mut t = SceneTarget::default();
        draw_layout(&mut t, &f, &l, 2., 20., &app, None).unwrap();
        assert_eq!(t.nodes.len(), 2);
        let crysirror_core::vector_scene::VectorNode::Path { commands, fill, stroke, .. } = &t.nodes[0] else { panic!() };
        assert!(fill.is_none() && stroke.as_ref().is_some_and(|s| s.width == 2.));
        assert!(matches!(t.nodes[1], crysirror_core::vector_scene::VectorNode::Path { fill: Some(crysirror_core::vector_scene::VectorBrush::Solid { color: [0x10, 0x20, 0x30, 0xff] }), .. }));
        assert!(matches!(commands[0], PathCommand::Move { to: [4., 20.] }));
    }

    #[test]
    fn glyph_boxes_fill_outline_and_shadow() {
        let f = crate::tests::fonts();
        let style = TextStyle { collection: f.collection("default"), font_size: 20., ..TextStyle::default() };
        let l = f.layout(&utf16("ab"), &style).unwrap();
        let mut px = vec![0u32; 40 * 30];
        let mut c = Canvas { pixels: &mut px, width: 40, height: 30, stride: 40 };
        let mut app = Appearance::default();
        app.add_shadow(0xff00_00ff, 2., 2.);
        app.add_fill(0xffff_0000, 0., 0.);
        let mut r = GlyphRenderer::default();
        let b = draw_layout(&mut CanvasTarget { renderer: &mut r, canvas: &mut c }, &f, &l, 2., 20., &app, None).unwrap();
        // Mock glyph 'a': box x 2..10, y 6..20 at size 20.
        assert_eq!(px[10 * 40 + 6], 0xffff_0000);
        assert_eq!(px[21 * 40 + 6], 0xff00_00ff);
        assert_eq!(px[10 * 40 + 1], 0);
        assert_eq!(b, [4., 6., 18., 14.]);
        // Only the first character with max = 1.
        let mut px2 = vec![0u32; 40 * 30];
        let mut c2 = Canvas { pixels: &mut px2, width: 40, height: 30, stride: 40 };
        draw_layout(&mut CanvasTarget { renderer: &mut r, canvas: &mut c2 }, &f, &l, 2., 20., &app, Some(1)).unwrap();
        assert_eq!(px2[10 * 40 + 16], 0);
        assert_eq!(px2[10 * 40 + 6], 0xffff_0000);
    }
}
