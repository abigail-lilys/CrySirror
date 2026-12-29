// SPDX-License-Identifier: MPL-2.0
// Behaviour reference: wamsoft/richtext f5264691 Appearance.
//! Layered fills and strokes. Styles draw in order, so later entries paint
//! over earlier ones; the "main fill" is the first fill with no offset.

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum StrokeCap {
    Butt,
    Round,
    #[default]
    Square,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum StrokeJoin {
    #[default]
    Miter,
    Round,
    Bevel,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Kind {
    #[default]
    Fill,
    Stroke,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ColorStop {
    pub offset: f32,
    pub rgba: [u8; 4],
}

#[derive(Clone, Debug, PartialEq, Default)]
pub enum Gradient {
    #[default]
    None,
    Linear { from: [f32; 2], to: [f32; 2], stops: Vec<ColorStop> },
    Radial { center: [f32; 2], radius: f32, stops: Vec<ColorStop> },
}

#[derive(Clone, Debug)]
pub struct DrawStyle {
    pub kind: Kind,
    /// Non-premultiplied ARGB.
    pub argb: u32,
    pub offset: [f32; 2],
    pub stroke_width: f32,
    pub cap: StrokeCap,
    pub join: StrokeJoin,
    pub miter_limit: f32,
    pub dash: Vec<f32>,
    pub dash_offset: f32,
    pub gradient: Gradient,
}

impl Default for DrawStyle {
    fn default() -> Self {
        Self {
            kind: Kind::Fill,
            argb: 0xff00_0000,
            offset: [0.; 2],
            stroke_width: 1.,
            cap: StrokeCap::Square,
            join: StrokeJoin::Miter,
            miter_limit: 4.,
            dash: Vec::new(),
            dash_offset: 0.,
            gradient: Gradient::None,
        }
    }
}

impl PartialEq for DrawStyle {
    // Stroke parameters only matter for strokes, as in the original.
    fn eq(&self, o: &Self) -> bool {
        self.kind == o.kind
            && self.argb == o.argb
            && self.offset == o.offset
            && (self.kind == Kind::Fill
                || self.stroke_width == o.stroke_width
                    && self.cap == o.cap
                    && self.join == o.join
                    && self.miter_limit == o.miter_limit
                    && self.dash == o.dash
                    && self.dash_offset == o.dash_offset)
            && self.gradient == o.gradient
    }
}

impl DrawStyle {
    pub fn fill(argb: u32, ox: f32, oy: f32) -> Self {
        Self { argb, offset: [ox, oy], ..Self::default() }
    }

    pub fn stroke(argb: u32, width: f32, ox: f32, oy: f32) -> Self {
        Self { kind: Kind::Stroke, argb, stroke_width: width, offset: [ox, oy], ..Self::default() }
    }

    fn is_main_fill(&self) -> bool {
        self.kind == Kind::Fill && self.offset == [0., 0.]
    }

    /// Hashable key of every field that changes the drawn result.
    pub(crate) fn key(&self, out: &mut Vec<u32>) {
        out.extend([self.kind as u32, self.argb, self.offset[0].to_bits(), self.offset[1].to_bits()]);
        if self.kind == Kind::Stroke {
            out.extend([self.stroke_width.to_bits(), self.cap as u32, self.join as u32, self.miter_limit.to_bits()]);
            out.extend(self.dash.iter().map(|d| d.to_bits()));
            out.push(self.dash_offset.to_bits());
        }
        match &self.gradient {
            Gradient::None => out.push(0),
            Gradient::Linear { from, to, stops } => {
                out.extend([1, from[0].to_bits(), from[1].to_bits(), to[0].to_bits(), to[1].to_bits()]);
                stops.iter().for_each(|s| out.extend([s.offset.to_bits(), u32::from_le_bytes(s.rgba)]));
            }
            Gradient::Radial { center, radius, stops } => {
                out.extend([2, center[0].to_bits(), center[1].to_bits(), radius.to_bits()]);
                stops.iter().for_each(|s| out.extend([s.offset.to_bits(), u32::from_le_bytes(s.rgba)]));
            }
        }
    }
}

#[derive(Clone, Debug, PartialEq, Default)]
pub struct Appearance {
    styles: Vec<DrawStyle>,
}

impl Appearance {
    pub fn styles(&self) -> &[DrawStyle] {
        &self.styles
    }

    pub fn len(&self) -> usize {
        self.styles.len()
    }

    pub fn is_empty(&self) -> bool {
        self.styles.is_empty()
    }

    pub fn clear(&mut self) {
        self.styles.clear();
    }

    pub fn add_fill(&mut self, argb: u32, ox: f32, oy: f32) {
        self.styles.push(DrawStyle::fill(argb, ox, oy));
    }

    pub fn add_style(&mut self, style: DrawStyle) {
        self.styles.push(style);
    }

    pub fn add_stroke(&mut self, argb: u32, width: f32, ox: f32, oy: f32) {
        self.styles.push(DrawStyle::stroke(argb, width, ox, oy));
    }

    fn main_fill(&self) -> Option<usize> {
        self.styles.iter().position(DrawStyle::is_main_fill)
    }

    fn below_main(&self) -> usize {
        self.main_fill().unwrap_or(self.styles.len())
    }

    /// Replaces the main fill and every fill above it.
    pub fn set_color(&mut self, argb: u32) {
        if let Some(main) = self.main_fill() {
            let mut i = 0;
            self.styles.retain(|s| {
                let keep = i < main || s.kind != Kind::Fill;
                i += 1;
                keep
            });
        }
        self.add_color(argb, 0., 0.);
    }

    /// Adds a fill on top.
    pub fn add_color(&mut self, argb: u32, ox: f32, oy: f32) {
        self.add_fill(argb, ox, oy);
    }

    /// Replaces every stroke below the main fill.
    pub fn set_outline(&mut self, argb: u32, width: f32, ox: f32, oy: f32) {
        let limit = self.below_main();
        let mut i = 0;
        self.styles.retain(|s| {
            let keep = i >= limit || s.kind != Kind::Stroke;
            i += 1;
            keep
        });
        self.add_outline(argb, width, ox, oy);
    }

    /// Inserts a round-joined stroke beneath the existing strokes.
    pub fn add_outline(&mut self, argb: u32, width: f32, ox: f32, oy: f32) {
        let style = DrawStyle { join: StrokeJoin::Round, ..DrawStyle::stroke(argb, width, ox, oy) };
        let limit = self.below_main();
        let at = self.styles[..limit].iter().position(|s| s.kind == Kind::Stroke).unwrap_or(limit);
        self.styles.insert(at, style);
    }

    /// Replaces every fill below the main fill.
    pub fn set_shadow(&mut self, argb: u32, ox: f32, oy: f32) {
        let limit = self.below_main();
        let mut i = 0;
        self.styles.retain(|s| {
            let keep = i >= limit || s.kind != Kind::Fill;
            i += 1;
            keep
        });
        self.add_shadow(argb, ox, oy);
    }

    /// Inserts a fill at the very bottom.
    pub fn add_shadow(&mut self, argb: u32, ox: f32, oy: f32) {
        self.styles.insert(0, DrawStyle::fill(argb, ox, oy));
    }

    pub fn default_white() -> Self {
        let mut a = Self::default();
        a.add_fill(0xffff_ffff, 0., 0.);
        a
    }

    pub fn outlined(fill: u32, stroke: u32, width: f32) -> Self {
        let mut a = Self::default();
        a.add_stroke(stroke, width, 0., 0.);
        a.add_fill(fill, 0., 0.);
        a
    }

    pub(crate) fn key(&self, out: &mut Vec<u32>) {
        out.push(self.styles.len() as u32);
        self.styles.iter().for_each(|s| s.key(out));
    }

    /// Largest distance any style paints beyond the glyph outline.
    pub fn extent(&self) -> [f32; 4] {
        let mut e = [0f32; 4];
        for s in &self.styles {
            let w = if s.kind == Kind::Stroke { s.stroke_width / 2. } else { 0. };
            e[0] = e[0].max(w - s.offset[0]);
            e[1] = e[1].max(w - s.offset[1]);
            e[2] = e[2].max(w + s.offset[0]);
            e[3] = e[3].max(w + s.offset[1]);
        }
        e
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tag_operations_keep_the_original_order() {
        let mut a = Appearance::default();
        a.set_color(0xffff_0000);
        a.add_outline(0xff00_0000, 2., 0., 0.);
        a.add_shadow(0x8000_0000, 2., 2.);
        a.add_outline(0xff00_00ff, 4., 0., 0.);
        let kinds: Vec<_> = a.styles().iter().map(|s| (s.kind, s.argb)).collect();
        assert_eq!(
            kinds,
            [
                (Kind::Fill, 0x8000_0000),
                (Kind::Stroke, 0xff00_00ff),
                (Kind::Stroke, 0xff00_0000),
                (Kind::Fill, 0xffff_0000)
            ]
        );
        a.set_shadow(0xff11_1111, 1., 1.);
        a.set_outline(0xff22_2222, 1., 0., 0.);
        a.set_color(0xff33_3333);
        let kinds: Vec<_> = a.styles().iter().map(|s| (s.kind, s.argb)).collect();
        assert_eq!(kinds, [(Kind::Fill, 0xff11_1111), (Kind::Stroke, 0xff22_2222), (Kind::Fill, 0xff33_3333)]);
        assert_eq!(a.styles()[1].join, StrokeJoin::Round);
    }
}
