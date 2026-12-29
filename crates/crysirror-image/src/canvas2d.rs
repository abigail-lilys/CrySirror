// SPDX-License-Identifier: MPL-2.0
//! An HTML canvas 2D context raster over pinned tiny-skia: premultiplied
//! RGBA8 storage, a current transform applied to path points as they are
//! added, fill/stroke styles (colour, linear/radial gradient, pattern),
//! line caps/joins/dashes, nonzero/even-odd fills and clipping, the
//! canvas composite operations (with `copy`, `source-in`, `source-out`,
//! `destination-in` and `destination-atop` applied unbounded over the whole
//! surface, as browsers do), global alpha, shadows, image drawing with or
//! without smoothing, and image data access. Text arrives as glyph coverage
//! from the caller's font service; this module paints it with the current
//! style and transform. No DOM, script or device.
use crate::ImageSurface;
use anyhow::{Context, Result, ensure};
use std::sync::Arc;
use tiny_skia::{
    BlendMode, FillRule, FilterQuality, GradientStop, IntSize, LineCap, LineJoin, LinearGradient, Mask, MaskType, Paint, Path, PathBuilder, Pattern, Pixmap,
    PixmapPaint, Point, RadialGradient, Rect, Shader, SpreadMode, Stroke, StrokeDash, Transform,
};

/// Largest side of a canvas or image source.
pub const MAX_SIDE: u32 = 16384;

/// A premultiplied image usable as a draw or pattern source.
#[derive(Clone, Debug)]
pub struct Source(Arc<Pixmap>);
impl Source {
    /// From straight (unassociated) RGBA8.
    pub fn from_rgba(width: u32, height: u32, rgba: &[u8]) -> Result<Self> {
        ensure!(width > 0 && height > 0 && width <= MAX_SIDE && height <= MAX_SIDE, "canvas source size");
        ensure!(rgba.len() == width as usize * height as usize * 4, "canvas source length");
        let mut data = rgba.to_vec();
        premultiply(&mut data);
        Ok(Self(Arc::new(Pixmap::from_vec(data, IntSize::from_wh(width, height).context("source size")?).context("source allocation")?)))
    }
    pub fn from_surface(s: &ImageSurface) -> Result<Self> {
        Self::from_rgba(s.width, s.height, &s.rgba)
    }
    pub fn width(&self) -> u32 {
        self.0.width()
    }
    pub fn height(&self) -> u32 {
        self.0.height()
    }
}

fn premultiply(data: &mut [u8]) {
    for p in data.chunks_exact_mut(4) {
        let a = u16::from(p[3]);
        if a != 255 {
            for c in &mut p[..3] {
                *c = ((u16::from(*c) * a + 127) / 255) as u8;
            }
        }
    }
}
fn demultiply(data: &mut [u8]) {
    for p in data.chunks_exact_mut(4) {
        let a = u32::from(p[3]);
        if a != 255 {
            for c in &mut p[..3] {
                *c = if a == 0 { 0 } else { ((u32::from(*c) * 255 + a / 2) / a).min(255) as u8 };
            }
        }
    }
}

/// A canvas `globalCompositeOperation`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Composite(BlendMode);
impl Composite {
    pub const SOURCE_OVER: Composite = Composite(BlendMode::SourceOver);
    /// Parses a composite operation name; unknown names return None (the
    /// assignment is ignored, as in browsers).
    pub fn parse(name: &str) -> Option<Self> {
        Some(Composite(match name {
            "source-over" => BlendMode::SourceOver,
            "source-in" => BlendMode::SourceIn,
            "source-out" => BlendMode::SourceOut,
            "source-atop" => BlendMode::SourceAtop,
            "destination-over" => BlendMode::DestinationOver,
            "destination-in" => BlendMode::DestinationIn,
            "destination-out" => BlendMode::DestinationOut,
            "destination-atop" => BlendMode::DestinationAtop,
            "lighter" | "plus-lighter" => BlendMode::Plus,
            "copy" => BlendMode::Source,
            "xor" => BlendMode::Xor,
            "multiply" => BlendMode::Multiply,
            "screen" => BlendMode::Screen,
            "overlay" => BlendMode::Overlay,
            "darken" => BlendMode::Darken,
            "lighten" => BlendMode::Lighten,
            "color-dodge" => BlendMode::ColorDodge,
            "color-burn" => BlendMode::ColorBurn,
            "hard-light" => BlendMode::HardLight,
            "soft-light" => BlendMode::SoftLight,
            "difference" => BlendMode::Difference,
            "exclusion" => BlendMode::Exclusion,
            "hue" => BlendMode::Hue,
            "saturation" => BlendMode::Saturation,
            "color" => BlendMode::Color,
            "luminosity" => BlendMode::Luminosity,
            _ => return None,
        }))
    }
    /// Operations that also change the destination outside the drawn shape.
    fn unbounded(self) -> bool {
        matches!(self.0, BlendMode::Source | BlendMode::SourceIn | BlendMode::SourceOut | BlendMode::DestinationIn | BlendMode::DestinationAtop)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Style {
    /// Straight RGBA8.
    Color([u8; 4]),
    Linear { from: [f32; 2], to: [f32; 2], stops: Vec<(f32, [u8; 4])> },
    Radial { c0: [f32; 2], r0: f32, c1: [f32; 2], r1: f32, stops: Vec<(f32, [u8; 4])> },
    Pattern { source: PatternSource, repeat_x: bool, repeat_y: bool, transform: [f32; 6] },
}
#[derive(Clone, Debug)]
pub struct PatternSource(pub Source);
impl PartialEq for PatternSource {
    fn eq(&self, o: &Self) -> bool {
        Arc::ptr_eq(&self.0.0, &o.0.0)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cap {
    Butt,
    Round,
    Square,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Join {
    Miter,
    Round,
    Bevel,
}

/// The drawing state saved and restored by `save`/`restore`.
#[derive(Clone, Debug)]
pub struct State {
    pub transform: [f32; 6],
    pub alpha: f32,
    pub composite: Composite,
    pub fill: Style,
    pub stroke: Style,
    pub line_width: f32,
    pub cap: Cap,
    pub join: Join,
    pub miter_limit: f32,
    pub dash: Vec<f32>,
    pub dash_offset: f32,
    /// Antialias path edges independently of image resampling.
    pub anti_alias: bool,
    pub smoothing: bool,
    pub shadow_color: [u8; 4],
    pub shadow_blur: f32,
    pub shadow_offset: [f32; 2],
    clip: Option<Arc<Mask>>,
}
impl Default for State {
    fn default() -> Self {
        Self {
            transform: [1., 0., 0., 1., 0., 0.],
            alpha: 1.,
            composite: Composite::SOURCE_OVER,
            fill: Style::Color([0, 0, 0, 255]),
            stroke: Style::Color([0, 0, 0, 255]),
            line_width: 1.,
            cap: Cap::Butt,
            join: Join::Miter,
            miter_limit: 10.,
            dash: Vec::new(),
            dash_offset: 0.,
            anti_alias: true,
            smoothing: true,
            shadow_color: [0; 4],
            shadow_blur: 0.,
            shadow_offset: [0.; 2],
            clip: None,
        }
    }
}
impl State {
    fn ctm(&self) -> Transform {
        let m = self.transform;
        Transform::from_row(m[0], m[1], m[2], m[3], m[4], m[5])
    }
    fn shadowed(&self) -> bool {
        self.shadow_color[3] > 0 && (self.shadow_blur > 0. || self.shadow_offset != [0., 0.])
    }
}

/// One canvas and its 2D context.
pub struct Canvas2d {
    width: u32,
    height: u32,
    /// None while either side is zero.
    pixmap: Option<Pixmap>,
    pub state: State,
    stack: Vec<State>,
    /// The current default path in device space.
    path: PathBuilder,
    /// Start of the current subpath in device space.
    start: Option<[f32; 2]>,
    /// Bumped by every pixel change.
    pub version: u64,
}

fn finite(v: &[f32]) -> bool {
    v.iter().all(|x| x.is_finite())
}
fn stops(list: &[(f32, [u8; 4])]) -> Vec<GradientStop> {
    list.iter().map(|(t, c)| GradientStop::new(t.clamp(0., 1.), tiny_skia::Color::from_rgba8(c[0], c[1], c[2], c[3]))).collect()
}

impl Canvas2d {
    pub fn new(width: u32, height: u32) -> Result<Self> {
        let mut c = Self { width: 0, height: 0, pixmap: None, state: State::default(), stack: Vec::new(), path: PathBuilder::new(), start: None, version: 0 };
        c.resize(width, height)?;
        Ok(c)
    }
    pub fn width(&self) -> u32 {
        self.width
    }
    pub fn height(&self) -> u32 {
        self.height
    }
    /// Setting a canvas dimension clears it and resets the context.
    pub fn resize(&mut self, width: u32, height: u32) -> Result<()> {
        ensure!(width <= MAX_SIDE && height <= MAX_SIDE, "canvas size {width}x{height}");
        self.width = width;
        self.height = height;
        self.pixmap = if width > 0 && height > 0 { Some(Pixmap::new(width, height).context("canvas allocation")?) } else { None };
        self.state = State::default();
        self.stack.clear();
        self.begin_path();
        self.version += 1;
        Ok(())
    }

    pub fn save(&mut self) {
        if self.stack.len() < 1024 {
            self.stack.push(self.state.clone());
        }
    }
    pub fn restore(&mut self) {
        if let Some(s) = self.stack.pop() {
            self.state = s;
        }
    }

    // ---- paths (points are transformed when added) ----
    fn pt(&self, x: f32, y: f32) -> [f32; 2] {
        let m = self.state.transform;
        [m[0] * x + m[2] * y + m[4], m[1] * x + m[3] * y + m[5]]
    }
    pub fn begin_path(&mut self) {
        self.path = PathBuilder::new();
        self.start = None;
    }
    pub fn move_to(&mut self, x: f32, y: f32) {
        if !finite(&[x, y]) {
            return;
        }
        let p = self.pt(x, y);
        self.path.move_to(p[0], p[1]);
        self.start = Some(p);
    }
    /// Starts a subpath at the point when none is open (canvas rule).
    fn ensure_subpath(&mut self, x: f32, y: f32) -> bool {
        if self.path.last_point().is_none() {
            self.move_to(x, y);
            return false;
        }
        true
    }
    pub fn line_to(&mut self, x: f32, y: f32) {
        if !finite(&[x, y]) || !self.ensure_subpath(x, y) {
            return;
        }
        let p = self.pt(x, y);
        self.path.line_to(p[0], p[1]);
    }
    pub fn quad_to(&mut self, cx: f32, cy: f32, x: f32, y: f32) {
        if !finite(&[cx, cy, x, y]) {
            return;
        }
        self.ensure_subpath(cx, cy);
        let (c, p) = (self.pt(cx, cy), self.pt(x, y));
        self.path.quad_to(c[0], c[1], p[0], p[1]);
    }
    pub fn cubic_to(&mut self, c1x: f32, c1y: f32, c2x: f32, c2y: f32, x: f32, y: f32) {
        if !finite(&[c1x, c1y, c2x, c2y, x, y]) {
            return;
        }
        self.ensure_subpath(c1x, c1y);
        let (a, b, p) = (self.pt(c1x, c1y), self.pt(c2x, c2y), self.pt(x, y));
        self.path.cubic_to(a[0], a[1], b[0], b[1], p[0], p[1]);
    }
    pub fn close_path(&mut self) {
        if self.path.last_point().is_some() {
            self.path.close();
            if let Some(s) = self.start {
                self.path.move_to(s[0], s[1]);
            }
        }
    }
    pub fn rect(&mut self, x: f32, y: f32, w: f32, h: f32) {
        if !finite(&[x, y, w, h]) {
            return;
        }
        self.move_to(x, y);
        self.line_to(x + w, y);
        self.line_to(x + w, y + h);
        self.line_to(x, y + h);
        self.close_path();
    }
    /// `roundRect` with per-corner radii [top-left, top-right, bottom-right, bottom-left].
    pub fn round_rect(&mut self, x: f32, y: f32, w: f32, h: f32, radii: [f32; 4]) {
        if !finite(&[x, y, w, h]) || !finite(&radii) {
            return;
        }
        let (x, w) = if w < 0. { (x + w, -w) } else { (x, w) };
        let (y, h) = if h < 0. { (y + h, -h) } else { (y, h) };
        let mut r = radii.map(|v| v.max(0.));
        let scale = [w / (r[0] + r[1]), h / (r[1] + r[2]), w / (r[2] + r[3]), h / (r[3] + r[0])].into_iter().filter(|s| s.is_finite()).fold(1f32, f32::min);
        if scale < 1. {
            r = r.map(|v| v * scale);
        }
        const K: f32 = 0.552_284_8;
        self.move_to(x + r[0], y);
        self.line_to(x + w - r[1], y);
        self.cubic_to(x + w - r[1] + r[1] * K, y, x + w, y + r[1] - r[1] * K, x + w, y + r[1]);
        self.line_to(x + w, y + h - r[2]);
        self.cubic_to(x + w, y + h - r[2] + r[2] * K, x + w - r[2] + r[2] * K, y + h, x + w - r[2], y + h);
        self.line_to(x + r[3], y + h);
        self.cubic_to(x + r[3] - r[3] * K, y + h, x, y + h - r[3] + r[3] * K, x, y + h - r[3]);
        self.line_to(x, y + r[0]);
        self.cubic_to(x, y + r[0] - r[0] * K, x + r[0] - r[0] * K, y, x + r[0], y);
        self.close_path();
    }
    pub fn arc(&mut self, x: f32, y: f32, r: f32, a0: f32, a1: f32, ccw: bool) {
        self.ellipse(x, y, r, r, 0., a0, a1, ccw);
    }
    /// Canvas `ellipse`: the arc joins the current point with a line.
    #[allow(clippy::too_many_arguments)]
    pub fn ellipse(&mut self, x: f32, y: f32, rx: f32, ry: f32, rotation: f32, a0: f32, a1: f32, ccw: bool) {
        if !finite(&[x, y, rx, ry, rotation, a0, a1]) || rx < 0. || ry < 0. {
            return;
        }
        use std::f32::consts::TAU;
        let mut sweep = a1 - a0;
        if !ccw {
            if sweep >= TAU {
                sweep = TAU;
            } else {
                sweep = sweep.rem_euclid(TAU);
                if sweep == 0. && a1 != a0 {
                    sweep = TAU;
                }
            }
        } else if -sweep >= TAU {
            sweep = -TAU;
        } else {
            sweep = -((-sweep).rem_euclid(TAU));
            if sweep == 0. && a1 != a0 {
                sweep = -TAU;
            }
        }
        let (sr, cr) = rotation.sin_cos();
        let at = |a: f32| {
            let (s, c) = a.sin_cos();
            let (ex, ey) = (rx * c, ry * s);
            [x + ex * cr - ey * sr, y + ex * sr + ey * cr]
        };
        let p0 = at(a0);
        if self.path.last_point().is_some() {
            self.line_to(p0[0], p0[1]);
        } else {
            self.move_to(p0[0], p0[1]);
        }
        let n = ((sweep.abs() / (std::f32::consts::FRAC_PI_2)).ceil() as usize).clamp(1, 8);
        let step = sweep / n as f32;
        let k = 4. / 3. * (step / 4.).tan();
        let d = |a: f32| {
            let (s, c) = a.sin_cos();
            let (ex, ey) = (-rx * s, ry * c);
            [ex * cr - ey * sr, ex * sr + ey * cr]
        };
        for i in 0..n {
            let (t0, t1) = (a0 + step * i as f32, a0 + step * (i + 1) as f32);
            let (s, e, ds, de) = (at(t0), at(t1), d(t0), d(t1));
            self.cubic_to(s[0] + k * ds[0], s[1] + k * ds[1], e[0] - k * de[0], e[1] - k * de[1], e[0], e[1]);
        }
    }
    /// Canvas `arcTo` in user space.
    pub fn arc_to(&mut self, x1: f32, y1: f32, x2: f32, y2: f32, r: f32) {
        if !finite(&[x1, y1, x2, y2, r]) || r < 0. {
            return;
        }
        if !self.ensure_subpath(x1, y1) {
            return;
        }
        // The current point back in user space.
        let Some(last) = self.path.last_point() else { return };
        let Some(inv) = self.state.ctm().invert() else { return };
        let mut p0 = Point::from_xy(last.x, last.y);
        inv.map_point(&mut p0);
        let (x0, y0) = (p0.x, p0.y);
        let (v0, v1) = ([x0 - x1, y0 - y1], [x2 - x1, y2 - y1]);
        let cross = v0[0] * v1[1] - v0[1] * v1[0];
        if (x0 == x1 && y0 == y1) || (x1 == x2 && y1 == y2) || r == 0. || cross.abs() < 1e-6 {
            self.line_to(x1, y1);
            return;
        }
        let (l0, l1) = ((v0[0] * v0[0] + v0[1] * v0[1]).sqrt(), (v1[0] * v1[0] + v1[1] * v1[1]).sqrt());
        let cos = (v0[0] * v1[0] + v0[1] * v1[1]) / (l0 * l1);
        let half = cos.clamp(-1., 1.).acos() / 2.;
        let dist = r / half.tan();
        let t0 = [x1 + v0[0] / l0 * dist, y1 + v0[1] / l0 * dist];
        let t1 = [x1 + v1[0] / l1 * dist, y1 + v1[1] / l1 * dist];
        // Centre along the bisector.
        let bis = [v0[0] / l0 + v1[0] / l1, v0[1] / l0 + v1[1] / l1];
        let bl = (bis[0] * bis[0] + bis[1] * bis[1]).sqrt();
        let cd = r / half.sin();
        let c = [x1 + bis[0] / bl * cd, y1 + bis[1] / bl * cd];
        let a0 = (t0[1] - c[1]).atan2(t0[0] - c[0]);
        let a1 = (t1[1] - c[1]).atan2(t1[0] - c[0]);
        self.line_to(t0[0], t0[1]);
        self.ellipse(c[0], c[1], r, r, 0., a0, a1, cross > 0.);
    }

    fn device_path(&self) -> Option<Path> {
        self.path.clone().finish()
    }
    fn user_path(&self) -> Option<Path> {
        let inv = self.state.ctm().invert()?;
        self.device_path()?.transform(inv)
    }

    // ---- painting ----
    /// Paint for a style in user space; `device` moves the shader to device
    /// space for shapes given in device coordinates.
    fn paint(&self, style: &Style, device: bool) -> Option<Paint<'static>> {
        let a = self.state.alpha.clamp(0., 1.);
        let mut shader = match style {
            Style::Color(c) => Shader::SolidColor(tiny_skia::Color::from_rgba8(c[0], c[1], c[2], ((f32::from(c[3]) * a).round()) as u8)),
            Style::Linear { from, to, stops: s } => {
                if s.is_empty() {
                    return None;
                }
                let s = stops(s);
                LinearGradient::new(Point::from_xy(from[0], from[1]), Point::from_xy(to[0], to[1]), s.clone(), SpreadMode::Pad, Transform::identity())
                    .unwrap_or_else(|| Shader::SolidColor(s.last().map_or(tiny_skia::Color::TRANSPARENT, |_| tiny_skia::Color::TRANSPARENT)))
            }
            Style::Radial { c0, r0, c1, r1, stops: s } => {
                if s.is_empty() {
                    return None;
                }
                RadialGradient::new(Point::from_xy(c0[0], c0[1]), r0.max(0.), Point::from_xy(c1[0], c1[1]), r1.max(0.), stops(s), SpreadMode::Pad, Transform::identity())?
            }
            Style::Pattern { .. } => return None,
        };
        if !matches!(style, Style::Color(_)) && a < 1. {
            shader.apply_opacity(a);
        }
        if device {
            shader.transform(self.state.ctm());
        }
        Some(Paint { shader, blend_mode: BlendMode::SourceOver, anti_alias: self.state.anti_alias, ..Default::default() })
    }

    /// Runs `draw` against the surface with the current composite, clip and
    /// shadow. `draw(target, blend, mask)` paints the shape once.
    fn composite(&mut self, draw: &dyn Fn(&mut Pixmap, BlendMode, Option<&Mask>, &State)) {
        let Some(px) = self.pixmap.as_mut() else { return };
        let st = &self.state;
        let clip = st.clip.as_deref();
        let comp = st.composite;
        if !st.shadowed() && !comp.unbounded() {
            draw(px, comp.0, clip, st);
            self.version += 1;
            return;
        }
        let Some(mut layer) = Pixmap::new(px.width(), px.height()) else { return };
        draw(&mut layer, BlendMode::SourceOver, None, st);
        let paint = PixmapPaint { opacity: 1., blend_mode: comp.0, quality: FilterQuality::Nearest };
        // Composite the whole surface, then keep the old pixels outside the
        // clip (tiny-skia's replacing blends do not honour a mask).
        let before = clip.map(|_| px.clone());
        if st.shadowed() {
            let shadow = shadow_of(&layer, st.shadow_color, st.shadow_blur);
            let [ox, oy] = st.shadow_offset;
            px.draw_pixmap(0, 0, shadow.as_ref(), &paint, Transform::from_translate(ox, oy), None);
        }
        px.draw_pixmap(0, 0, layer.as_ref(), &paint, Transform::identity(), None);
        if let (Some(old), Some(m)) = (before, clip) {
            for ((d, o), &k) in px.data_mut().chunks_exact_mut(4).zip(old.data().chunks_exact(4)).zip(m.data()) {
                if k == 255 {
                    continue;
                }
                let k = u16::from(k);
                for c in 0..4 {
                    d[c] = ((u16::from(d[c]) * k + u16::from(o[c]) * (255 - k) + 127) / 255) as u8;
                }
            }
        }
        self.version += 1;
    }

    fn style_paint(&self, style: &Style, device: bool) -> Option<(Paint<'static>, Option<Source>)> {
        match style {
            Style::Pattern { source, .. } => Some((Paint { anti_alias: self.state.anti_alias, ..Default::default() }, Some(source.0.clone()))),
            s => Some((self.paint(s, device)?, None)),
        }
    }
    /// A pattern shader borrowing `src`.
    fn pattern<'a>(&self, style: &Style, src: &'a Source, device: bool) -> Option<Shader<'a>> {
        let Style::Pattern { repeat_x, repeat_y, transform: m, .. } = style else { return None };
        // tiny-skia repeats on both axes or none; one-axis repetition is
        // clipped to the source band below.
        let spread = if *repeat_x || *repeat_y { SpreadMode::Repeat } else { SpreadMode::Pad };
        let quality = if self.state.smoothing { FilterQuality::Bilinear } else { FilterQuality::Nearest };
        let mut shader = Pattern::new(src.0.as_ref().as_ref(), spread, quality, self.state.alpha.clamp(0., 1.), Transform::from_row(m[0], m[1], m[2], m[3], m[4], m[5]));
        if device {
            shader.transform(self.state.ctm());
        }
        Some(shader)
    }
    /// User-space clip band of a pattern repeating along one axis or none.
    fn pattern_band(style: &Style) -> Option<Rect> {
        let Style::Pattern { source, repeat_x, repeat_y, transform: m } = style else { return None };
        if *repeat_x && *repeat_y {
            return None;
        }
        if m[1] != 0. || m[2] != 0. {
            return None;
        }
        let big = 1.0e7;
        let (w, h) = (source.0.width() as f32 * m[0], source.0.height() as f32 * m[3]);
        let (x0, x1) = if *repeat_x { (-big, big) } else { (m[4].min(m[4] + w), m[4].max(m[4] + w)) };
        let (y0, y1) = if *repeat_y { (-big, big) } else { (m[5].min(m[5] + h), m[5].max(m[5] + h)) };
        Rect::from_ltrb(x0, y0, x1, y1)
    }

    fn fill_device(&mut self, path: Path, style: Style, rule: FillRule) {
        let Some((base, src)) = self.style_paint(&style, true) else { return };
        let band = Self::pattern_band(&style).and_then(|r| PathBuilder::from_rect(r).transform(self.state.ctm()));
        let shader = src.as_ref().and_then(|s| self.pattern(&style, s, true));
        let draw = |t: &mut Pixmap, blend: BlendMode, mask: Option<&Mask>, _: &State| {
            let mut p = base.clone();
            if let Some(s) = &shader {
                p.shader = s.clone();
            }
            p.blend_mode = blend;
            match &band {
                Some(b) => {
                    let mut m = Mask::new(t.width(), t.height()).unwrap();
                    m.fill_path(b, FillRule::Winding, true, Transform::identity());
                    if let Some(c) = mask {
                        multiply_mask(&mut m, c);
                    }
                    t.fill_path(&path, &p, rule, Transform::identity(), Some(&m));
                }
                None => t.fill_path(&path, &p, rule, Transform::identity(), mask),
            }
        };
        self.composite(&draw);
    }
    pub fn fill(&mut self, even_odd: bool) {
        let Some(path) = self.device_path() else { return };
        let style = self.state.fill.clone();
        self.fill_device(path, style, if even_odd { FillRule::EvenOdd } else { FillRule::Winding });
    }
    fn stroke_spec(&self) -> Option<Stroke> {
        let s = &self.state;
        if !(s.line_width.is_finite() && s.line_width > 0.) {
            return None;
        }
        Some(Stroke {
            width: s.line_width,
            miter_limit: s.miter_limit.max(1.),
            line_cap: match s.cap {
                Cap::Butt => LineCap::Butt,
                Cap::Round => LineCap::Round,
                Cap::Square => LineCap::Square,
            },
            line_join: match s.join {
                Join::Miter => LineJoin::Miter,
                Join::Round => LineJoin::Round,
                Join::Bevel => LineJoin::Bevel,
            },
            dash: if s.dash.is_empty() { None } else { StrokeDash::new(s.dash.clone(), s.dash_offset) },
        })
    }
    fn stroke_user(&mut self, path: Path) {
        let Some(stroke) = self.stroke_spec() else { return };
        let style = self.state.stroke.clone();
        // Outline in user space, then fill the outline like a fill.
        let ctm = self.state.ctm();
        let Some(outline) = path.stroke(&stroke, { let (sx, sy) = ctm.get_scale(); sx.max(sy).max(0.01) }).and_then(|o| o.transform(ctm)) else { return };
        self.fill_device(outline, style, FillRule::Winding);
    }
    pub fn stroke(&mut self) {
        if let Some(p) = self.user_path() {
            self.stroke_user(p);
        }
    }
    pub fn clip(&mut self, even_odd: bool) {
        let (w, h) = (self.width, self.height);
        let Some(mut mask) = Mask::new(w.max(1), h.max(1)) else { return };
        if let Some(path) = self.device_path() {
            mask.fill_path(&path, if even_odd { FillRule::EvenOdd } else { FillRule::Winding }, true, Transform::identity());
        }
        if let Some(old) = &self.state.clip {
            multiply_mask(&mut mask, old);
        }
        self.state.clip = Some(Arc::new(mask));
    }
    /// `isPointInPath` for the current path in device coordinates.
    pub fn is_point_in_path(&self, x: f32, y: f32, even_odd: bool) -> bool {
        let Some(path) = self.device_path() else { return false };
        let Some(mut m) = Mask::new(self.width.max(1), self.height.max(1)) else { return false };
        m.fill_path(&path, if even_odd { FillRule::EvenOdd } else { FillRule::Winding }, false, Transform::identity());
        let (px, py) = (x.floor() as i64, y.floor() as i64);
        px >= 0 && py >= 0 && (px as u32) < m.width() && (py as u32) < m.height() && m.data()[(py as u32 * m.width() + px as u32) as usize] > 0
    }
    fn rect_path(&self, x: f32, y: f32, w: f32, h: f32) -> Option<Path> {
        if !finite(&[x, y, w, h]) || w == 0. || h == 0. {
            return None;
        }
        let r = Rect::from_xywh(x.min(x + w), y.min(y + h), w.abs(), h.abs())?;
        PathBuilder::from_rect(r).transform(self.state.ctm())
    }
    pub fn fill_rect(&mut self, x: f32, y: f32, w: f32, h: f32) {
        if let Some(p) = self.rect_path(x, y, w, h) {
            let style = self.state.fill.clone();
            self.fill_device(p, style, FillRule::Winding);
        }
    }
    pub fn stroke_rect(&mut self, x: f32, y: f32, w: f32, h: f32) {
        if !finite(&[x, y, w, h]) {
            return;
        }
        let mut b = PathBuilder::new();
        b.move_to(x, y);
        b.line_to(x + w, y);
        b.line_to(x + w, y + h);
        b.line_to(x, y + h);
        b.close();
        if let Some(p) = b.finish() {
            self.stroke_user(p);
        }
    }
    /// Clears to transparent black inside the clip, ignoring composite,
    /// alpha and shadow.
    pub fn clear_rect(&mut self, x: f32, y: f32, w: f32, h: f32) {
        let Some(path) = self.rect_path(x, y, w, h) else { return };
        let clip = self.state.clip.clone();
        let Some(px) = self.pixmap.as_mut() else { return };
        let p = Paint { shader: Shader::SolidColor(tiny_skia::Color::TRANSPARENT), blend_mode: BlendMode::Clear, anti_alias: self.state.anti_alias, ..Default::default() };
        px.fill_path(&path, &p, FillRule::Winding, Transform::identity(), clip.as_deref());
        self.version += 1;
    }

    /// `drawImage(src, sx, sy, sw, sh, dx, dy, dw, dh)`.
    pub fn draw_image(&mut self, src: &Source, s: [f32; 4], d: [f32; 4]) {
        if !finite(&s) || !finite(&d) {
            return;
        }
        let (iw, ih) = (src.width() as f32, src.height() as f32);
        // Normalize negative sizes, then clip the source rectangle to the
        // image and shrink the destination in proportion.
        let norm = |v: [f32; 4]| {
            let (x, w) = if v[2] < 0. { (v[0] + v[2], -v[2]) } else { (v[0], v[2]) };
            let (y, h) = if v[3] < 0. { (v[1] + v[3], -v[3]) } else { (v[1], v[3]) };
            [x, y, w, h]
        };
        let (mut s, mut d) = (norm(s), norm(d));
        if s[2] == 0. || s[3] == 0. || d[2] == 0. || d[3] == 0. {
            return;
        }
        let (kx, ky) = (d[2] / s[2], d[3] / s[3]);
        let x0 = s[0].max(0.);
        let y0 = s[1].max(0.);
        let x1 = (s[0] + s[2]).min(iw);
        let y1 = (s[1] + s[3]).min(ih);
        if x1 <= x0 || y1 <= y0 {
            return;
        }
        d = [d[0] + (x0 - s[0]) * kx, d[1] + (y0 - s[1]) * ky, (x1 - x0) * kx, (y1 - y0) * ky];
        s = [x0, y0, x1 - x0, y1 - y0];
        // A strict source constraint: sample only inside the source rectangle.
        let whole = s == [0., 0., iw, ih];
        let integral = s.iter().all(|v| v.fract() == 0.);
        let sub;
        let (img, ox, oy) = if whole {
            (src, s[0], s[1])
        } else if integral {
            let r = tiny_skia::IntRect::from_xywh(s[0] as i32, s[1] as i32, s[2] as u32, s[3] as u32);
            match r.and_then(|r| src.0.clone_rect(r)) {
                Some(p) => {
                    sub = Source(Arc::new(p));
                    (&sub, 0., 0.)
                }
                None => return,
            }
        } else {
            (src, s[0], s[1])
        };
        let to_dest = Transform::from_row(kx, 0., 0., ky, d[0] - ox * kx, d[1] - oy * ky);
        let quality = if self.state.smoothing && !(kx == 1. && ky == 1. && self.state.transform[..4] == [1., 0., 0., 1.]) { FilterQuality::Bilinear } else { FilterQuality::Nearest };
        let ctm = self.state.ctm();
        let alpha = self.state.alpha.clamp(0., 1.);
        let Some(path) = Rect::from_xywh(d[0], d[1], d[2], d[3]).and_then(|r| PathBuilder::from_rect(r).transform(ctm)) else { return };
        let pm = img.0.clone();
        let draw = |t: &mut Pixmap, blend: BlendMode, mask: Option<&Mask>, _: &State| {
            let shader = Pattern::new(pm.as_ref().as_ref(), SpreadMode::Pad, quality, alpha, to_dest.post_concat(ctm));
            let p = Paint { shader, blend_mode: blend, anti_alias: !(ctm.is_translate() || ctm.is_identity()), ..Default::default() };
            t.fill_path(&path, &p, FillRule::Winding, Transform::identity(), mask);
        };
        self.composite(&draw);
    }

    /// Paints glyph coverage (`w`×`h` bytes, 0..255) whose top-left is at
    /// user-space (`x`, `y`), scaled horizontally by `scale_x` (maxWidth),
    /// with the fill or stroke style.
    #[allow(clippy::too_many_arguments)]
    pub fn draw_coverage(&mut self, coverage: &[u8], w: u32, h: u32, x: f32, y: f32, scale_x: f32, stroke: bool) -> Result<()> {
        ensure!(coverage.len() == w as usize * h as usize, "coverage length");
        if w == 0 || h == 0 || !finite(&[x, y, scale_x]) || self.pixmap.is_none() {
            return Ok(());
        }
        let style = if stroke { self.state.stroke.clone() } else { self.state.fill.clone() };
        let mut alpha = Pixmap::new(w, h).context("coverage")?;
        for (d, &c) in alpha.data_mut().chunks_exact_mut(4).zip(coverage) {
            d[3] = c;
        }
        let place = Transform::from_row(scale_x, 0., 0., 1., x, y).post_concat(self.state.ctm());
        let Some(bounds) = Rect::from_xywh(0., 0., w as f32, h as f32).and_then(|r| r.transform(place)) else { return Ok(()) };
        let (cw, ch) = (self.width, self.height);
        let mut device = Pixmap::new(cw, ch).context("coverage")?;
        let quality = if place.is_translate() && place.tx.fract() == 0. && place.ty.fract() == 0. { FilterQuality::Nearest } else { FilterQuality::Bilinear };
        device.draw_pixmap(0, 0, alpha.as_ref(), &PixmapPaint { quality, ..Default::default() }, place, None);
        let cov = Mask::from_pixmap(device.as_ref(), MaskType::Alpha);
        let Some(area) = Rect::from_ltrb(bounds.left().floor(), bounds.top().floor(), bounds.right().ceil(), bounds.bottom().ceil()).map(PathBuilder::from_rect) else { return Ok(()) };
        let Some((base, src)) = self.style_paint(&style, true) else { return Ok(()) };
        let shader = src.as_ref().and_then(|s| self.pattern(&style, s, true));
        let draw = |t: &mut Pixmap, blend: BlendMode, mask: Option<&Mask>, _: &State| {
            let mut p = base.clone();
            if let Some(s) = &shader {
                p.shader = s.clone();
            }
            p.blend_mode = blend;
            p.anti_alias = false;
            let mut m = cov.clone();
            if let Some(c) = mask {
                multiply_mask(&mut m, c);
            }
            t.fill_path(&area, &p, FillRule::Winding, Transform::identity(), Some(&m));
        };
        self.composite(&draw);
        Ok(())
    }

    /// Straight RGBA of a rectangle; pixels outside the canvas are transparent.
    pub fn get_image_data(&self, x: i32, y: i32, w: u32, h: u32) -> Result<Vec<u8>> {
        ensure!(w <= MAX_SIDE && h <= MAX_SIDE, "image data size");
        let mut out = vec![0u8; w as usize * h as usize * 4];
        let Some(px) = &self.pixmap else { return Ok(out) };
        let (cw, ch) = (self.width as i64, self.height as i64);
        for row in 0..h as i64 {
            let sy = y as i64 + row;
            if sy < 0 || sy >= ch {
                continue;
            }
            let x0 = (x as i64).max(0);
            let x1 = (x as i64 + w as i64).min(cw);
            if x1 <= x0 {
                continue;
            }
            let src = &px.data()[((sy * cw + x0) * 4) as usize..((sy * cw + x1) * 4) as usize];
            let d0 = ((row * w as i64 + (x0 - x as i64)) * 4) as usize;
            out[d0..d0 + src.len()].copy_from_slice(src);
        }
        demultiply(&mut out);
        Ok(out)
    }
    /// `putImageData`: replaces pixels (no composite, alpha, clip or
    /// transform) inside the dirty rectangle of the data.
    pub fn put_image_data(&mut self, data: &[u8], w: u32, h: u32, x: i32, y: i32, dirty: Option<[i32; 4]>) -> Result<()> {
        ensure!(data.len() == w as usize * h as usize * 4, "image data length");
        let (cw, ch) = (self.width as i64, self.height as i64);
        let Some(px) = self.pixmap.as_mut() else { return Ok(()) };
        let [mut dx, mut dy, mut dw, mut dh] = dirty.unwrap_or([0, 0, w as i32, h as i32]).map(i64::from);
        if dw < 0 {
            dx += dw;
            dw = -dw;
        }
        if dh < 0 {
            dy += dh;
            dh = -dh;
        }
        let (sx0, sy0) = (dx.max(0), dy.max(0));
        let (sx1, sy1) = ((dx + dw).min(w as i64), (dy + dh).min(h as i64));
        for sy in sy0..sy1 {
            let ty = y as i64 + sy;
            if ty < 0 || ty >= ch {
                continue;
            }
            for sx in sx0..sx1 {
                let tx = x as i64 + sx;
                if tx < 0 || tx >= cw {
                    continue;
                }
                let s = ((sy * w as i64 + sx) * 4) as usize;
                let mut p = [data[s], data[s + 1], data[s + 2], data[s + 3]];
                premultiply(&mut p);
                let t = ((ty * cw + tx) * 4) as usize;
                px.data_mut()[t..t + 4].copy_from_slice(&p);
            }
        }
        self.version += 1;
        Ok(())
    }
    /// The whole canvas as straight RGBA.
    pub fn to_rgba(&self) -> Vec<u8> {
        match &self.pixmap {
            Some(p) => {
                let mut d = p.data().to_vec();
                demultiply(&mut d);
                d
            }
            None => Vec::new(),
        }
    }
    /// The canvas as a draw source (a snapshot of its current pixels).
    pub fn source(&self) -> Option<Source> {
        self.pixmap.clone().map(|p| Source(Arc::new(p)))
    }
    /// Replaces the pixels with straight RGBA of the same size (whole-surface
    /// filters applied outside the context, such as hue rotation).
    pub fn replace_rgba(&mut self, rgba: &[u8]) -> Result<()> {
        let Some(px) = self.pixmap.as_mut() else { return Ok(()) };
        ensure!(rgba.len() == px.data().len(), "canvas pixel length");
        px.data_mut().copy_from_slice(rgba);
        premultiply(px.data_mut());
        self.version += 1;
        Ok(())
    }
}

fn multiply_mask(m: &mut Mask, by: &Mask) {
    if m.width() != by.width() || m.height() != by.height() {
        return;
    }
    for (a, &b) in m.data_mut().iter_mut().zip(by.data()) {
        *a = ((u16::from(*a) * u16::from(b) + 127) / 255) as u8;
    }
}

/// The shadow of a layer: its alpha blurred with a Gaussian of
/// σ = blur / 2 (three box passes), coloured with `color`.
fn shadow_of(layer: &Pixmap, color: [u8; 4], blur: f32) -> Pixmap {
    let (w, h) = (layer.width() as usize, layer.height() as usize);
    let mut a: Vec<f32> = layer.data().chunks_exact(4).map(|p| f32::from(p[3])).collect();
    let sigma = (blur / 2.).max(0.);
    if sigma > 0.01 {
        // Box sizes for three passes approximating the Gaussian.
        let ideal = (12. * sigma * sigma / 3. + 1.).sqrt();
        let mut wl = ideal.floor() as i32;
        if wl % 2 == 0 {
            wl -= 1;
        }
        let wu = wl + 2;
        let m = ((12. * sigma * sigma - 3. * (wl * wl) as f32 - 12. * wl as f32 - 9.) / (-4. * wl as f32 - 4.)).round() as i32;
        for pass in 0..3 {
            let r = (if pass < m { wl } else { wu } - 1) / 2;
            box_pass(&mut a, w, h, r.max(0) as usize, true);
            box_pass(&mut a, w, h, r.max(0) as usize, false);
        }
    }
    let mut out = Pixmap::new(w as u32, h as u32).unwrap();
    let ca = f32::from(color[3]) / 255.;
    for (d, v) in out.data_mut().chunks_exact_mut(4).zip(a) {
        let alpha = (v / 255. * ca).clamp(0., 1.);
        for c in 0..3 {
            d[c] = (f32::from(color[c]) * alpha).round() as u8;
        }
        d[3] = (alpha * 255.).round() as u8;
    }
    out
}
fn box_pass(a: &mut [f32], w: usize, h: usize, r: usize, horizontal: bool) {
    if r == 0 {
        return;
    }
    let (n, lines) = if horizontal { (w, h) } else { (h, w) };
    let idx = |line: usize, i: usize| if horizontal { line * w + i } else { i * w + line };
    let mut buf = vec![0f32; n];
    let norm = 1. / (2 * r + 1) as f32;
    for line in 0..lines {
        let mut acc = 0f32;
        for i in 0..=r.min(n - 1) {
            acc += a[idx(line, i)];
        }
        for (i, b) in buf.iter_mut().enumerate() {
            *b = acc * norm;
            if i + r + 1 < n {
                acc += a[idx(line, i + r + 1)];
            }
            if i >= r {
                acc -= a[idx(line, i - r)];
            }
        }
        for (i, b) in buf.iter().enumerate() {
            a[idx(line, i)] = *b;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn px(c: &Canvas2d, x: i32, y: i32) -> [u8; 4] {
        c.get_image_data(x, y, 1, 1).unwrap().try_into().unwrap()
    }
    #[test]
    fn fill_rect_transform_alpha_and_clear() {
        let mut c = Canvas2d::new(20, 20).unwrap();
        c.state.fill = Style::Color([255, 0, 0, 255]);
        c.state.transform = [2., 0., 0., 2., 2., 2.];
        c.fill_rect(0., 0., 4., 4.);
        assert_eq!(px(&c, 5, 5), [255, 0, 0, 255]);
        assert_eq!(px(&c, 11, 11), [0; 4]);
        c.state.transform = [1., 0., 0., 1., 0., 0.];
        c.state.alpha = 0.5;
        c.state.fill = Style::Color([0, 0, 255, 255]);
        c.fill_rect(0., 0., 20., 20.);
        let p = px(&c, 5, 5);
        assert!(p[0].abs_diff(128) <= 1 && p[2].abs_diff(128) <= 1 && p[3] == 255, "{p:?}");
        c.clear_rect(0., 0., 20., 1.);
        assert_eq!(px(&c, 3, 0), [0; 4]);
    }
    #[test]
    fn copy_is_unbounded_and_clip_limits_it() {
        let mut c = Canvas2d::new(10, 10).unwrap();
        c.state.fill = Style::Color([0, 255, 0, 255]);
        c.fill_rect(0., 0., 10., 10.);
        c.save();
        c.begin_path();
        c.rect(0., 0., 5., 10.);
        c.clip(false);
        c.state.composite = Composite::parse("copy").unwrap();
        c.state.fill = Style::Color([255, 0, 0, 255]);
        c.fill_rect(0., 0., 2., 2.);
        c.restore();
        assert_eq!(px(&c, 1, 1), [255, 0, 0, 255]);
        assert_eq!(px(&c, 3, 3), [0; 4], "copy clears outside the shape inside the clip");
        assert_eq!(px(&c, 7, 7), [0, 255, 0, 255], "outside the clip is kept");
        assert_eq!(c.state.composite, Composite::SOURCE_OVER);
    }
    #[test]
    fn arcs_strokes_and_image_data() {
        let mut c = Canvas2d::new(40, 40).unwrap();
        c.state.fill = Style::Color([255, 255, 255, 255]);
        c.begin_path();
        c.arc(20., 20., 10., 0., std::f32::consts::TAU, false);
        c.fill(false);
        assert_eq!(px(&c, 20, 20)[3], 255);
        assert_eq!(px(&c, 20, 8)[3], 0);
        c.state.stroke = Style::Color([255, 0, 0, 255]);
        c.state.line_width = 2.;
        c.begin_path();
        c.move_to(0., 35.);
        c.line_to(40., 35.);
        c.stroke();
        assert_eq!(px(&c, 10, 35), [255, 0, 0, 255]);
        assert_eq!(px(&c, 10, 37)[3], 0);
        let data = vec![10, 20, 30, 128];
        c.put_image_data(&data, 1, 1, 0, 0, None).unwrap();
        let p = px(&c, 0, 0);
        assert!(p[0].abs_diff(10) <= 1 && p[1].abs_diff(20) <= 1 && p[2].abs_diff(30) <= 1 && p[3] == 128, "{p:?}");
    }
    #[test]
    fn draw_image_sub_rect_and_smoothing_off() {
        let mut rgba = vec![0u8; 4 * 4 * 4];
        for (i, p) in rgba.chunks_exact_mut(4).enumerate() {
            p.copy_from_slice(if i % 4 < 2 { &[255, 0, 0, 255] } else { &[0, 0, 255, 255] });
        }
        let src = Source::from_rgba(4, 4, &rgba).unwrap();
        let mut c = Canvas2d::new(8, 8).unwrap();
        c.state.smoothing = false;
        c.draw_image(&src, [2., 0., 2., 2.], [0., 0., 8., 8.]);
        assert_eq!(px(&c, 0, 0), [0, 0, 255, 255]);
        assert_eq!(px(&c, 7, 7), [0, 0, 255, 255]);
        c.state.smoothing = true;
        c.draw_image(&src, [0., 0., 2., 2.], [0., 0., 8., 8.]);
        assert_eq!(px(&c, 7, 7), [255, 0, 0, 255], "strict source rectangle");
    }
    #[test]
    fn gradient_and_coverage_text() {
        let mut c = Canvas2d::new(11, 4).unwrap();
        c.state.fill = Style::Linear { from: [0., 0.], to: [10., 0.], stops: vec![(0., [0, 0, 0, 255]), (1., [255, 255, 255, 255])] };
        c.fill_rect(0., 0., 11., 2.);
        let mid = px(&c, 5, 0);
        assert!(mid[0].abs_diff(128) <= 16, "{mid:?}");
        c.state.fill = Style::Color([0, 255, 0, 255]);
        c.draw_coverage(&[255, 0, 0, 255], 2, 2, 3., 2., 1., false).unwrap();
        assert_eq!(px(&c, 3, 2), [0, 255, 0, 255]);
        assert_eq!(px(&c, 4, 2)[3], 0);
        assert_eq!(px(&c, 4, 3), [0, 255, 0, 255]);
    }
    #[test]
    fn shadow_is_offset_and_blurred() {
        let mut c = Canvas2d::new(20, 20).unwrap();
        c.state.shadow_color = [0, 0, 0, 255];
        c.state.shadow_offset = [5., 0.];
        c.state.fill = Style::Color([255, 255, 255, 255]);
        c.fill_rect(2., 2., 4., 4.);
        assert_eq!(px(&c, 3, 3), [255, 255, 255, 255]);
        assert_eq!(px(&c, 9, 3), [0, 0, 0, 255]);
        c.state.shadow_blur = 4.;
        c.state.shadow_offset = [0., 10.];
        c.fill_rect(2., 2., 4., 4.);
        let soft = px(&c, 2, 12)[3];
        assert!(soft > 0 && soft < 255, "{soft}");
    }
}
