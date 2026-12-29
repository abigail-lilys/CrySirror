// SPDX-License-Identifier: MPL-2.0
// Behaviour reference: wamsoft/richtext f5264691 StyledLayout.
//! Tagged text laid out as placed glyphs: tag parsing, line breaking,
//! per-span segments, decorations, ruby, links and reveal timing.
use crate::{
    appearance::{Appearance, DrawStyle, Kind as DrawKind},
    font::{Fonts, TextStyle},
    paragraph::{BreakStrategy, HAlign, Paragraph, VAlign},
    shape::{Glyph, TextLayout},
    tags::{Callbacks, Options, Parsed, Parser},
    timing::{self, KeyWait, Resolved},
};
use anyhow::Result;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum WritingMode {
    #[default]
    Horizontal = 0,
    VerticalRl = 1,
    VerticalLr = 2,
}

impl WritingMode {
    pub fn from_i64(v: i64) -> Self {
        match v {
            1 => Self::VerticalRl,
            2 => Self::VerticalLr,
            _ => Self::Horizontal,
        }
    }
}

#[derive(Clone, Debug)]
pub struct Segment {
    pub span: usize,
    pub start: usize,
    pub end: usize,
    pub y_offset: f32,
    pub measured_width: f32,
    pub layout: TextLayout,
}

#[derive(Clone, Debug)]
pub struct LineSegments {
    pub line: usize,
    pub total_width: f32,
    pub segments: Vec<Segment>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PlacementKind {
    Base,
    Ruby,
    Annotation,
}

/// Underline or strike line owned by one glyph, relative to its origin.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Decoration {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
    pub vertical: bool,
    pub cap_start: bool,
    pub cap_end: bool,
}

impl Decoration {
    /// decorationRect: the rectangle drawn for one appearance layer.
    pub fn rect(&self, ds: &DrawStyle) -> Option<[f32; 4]> {
        let (mut x, mut y, mut w, mut h) = (self.x + ds.offset[0], self.y + ds.offset[1], self.width, self.height);
        if ds.kind == DrawKind::Stroke {
            let e = ds.stroke_width / 2.;
            if e <= 0. {
                return None;
            }
            if !self.vertical {
                y -= e;
                h += e * 2.;
                if self.cap_start {
                    x -= e;
                    w += e;
                }
                if self.cap_end {
                    w += e;
                }
            } else {
                x -= e;
                w += e * 2.;
                if self.cap_start {
                    y -= e;
                    h += e;
                }
                if self.cap_end {
                    h += e;
                }
            }
        }
        (w > 0. && h > 0.).then_some([x, y, w, h])
    }
}

#[derive(Clone, Debug)]
pub struct Placement {
    pub glyph: Glyph,
    pub style: usize,
    /// Span whose appearance applies; None uses the default appearance.
    pub span: Option<usize>,
    pub char_index: usize,
    pub kind: PlacementKind,
    pub decorations: Vec<Decoration>,
    pub decoration_color: u32,
}

/// One rectangle per line of a link (left, top, right, bottom).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct LinkRegion {
    pub name: String,
    pub rects: Vec<[f32; 4]>,
    pub chars: Vec<usize>,
}

#[derive(Default)]
struct Acc(Option<[f32; 4]>);

impl Acc {
    fn add(&mut self, mut l: f32, mut t: f32, mut r: f32, mut b: f32) {
        if r < l {
            std::mem::swap(&mut l, &mut r);
        }
        if b < t {
            std::mem::swap(&mut t, &mut b);
        }
        let a = self.0.get_or_insert([l, t, r, b]);
        *a = [a[0].min(l), a[1].min(t), a[2].max(r), a[3].max(b)];
    }

    fn bounds(&self) -> [f32; 4] {
        self.0.map_or([0.; 4], |a| [a[0], a[1], a[2] - a[0], a[3] - a[1]])
    }
}

const DECORATION_OVERLAP: f32 = 1.;

fn add_decoration(p: &mut Placement, rect: [f32; 4], vertical: bool, caps: (bool, bool)) {
    let [x, y, w, h] = rect;
    if w <= 0. || h <= 0. || p.decorations.len() >= 2 {
        return;
    }
    p.decorations.push(Decoration { x: x - p.glyph.x, y: y - p.glyph.y, width: w, height: h, vertical, cap_start: caps.0, cap_end: caps.1 });
}

#[derive(Clone, Default)]
pub struct StyledLayout {
    pub parsed: Parsed,
    pub para: Paragraph,
    pub lines: Vec<LineSegments>,
    pub options: Options,
    pub h_align: HAlign,
    pub v_align: VAlign,
    pub max_width: f32,
    pub max_height: f32,
    pub total_char_count: usize,
    pub valid: bool,
    pub writing_mode: WritingMode,
    pub vertical: crate::vertical::VerticalParagraph,
    pub default_appearance: Appearance,
    pub placements: Vec<Placement>,
    pub placement_styles: Vec<TextStyle>,
    pub bounds: [f32; 4],
    resolved: Option<(Vec<Resolved>, Vec<KeyWait>, f32)>,
}

impl StyledLayout {
    pub fn is_vertical(&self) -> bool {
        self.writing_mode != WritingMode::Horizontal
    }

    pub fn line_count(&self) -> usize {
        if self.is_vertical() { self.vertical.lines.len() } else { self.lines.len() }
    }

    pub fn set_break_strategy(&mut self, s: BreakStrategy) {
        self.para.strategy = s;
    }

    pub fn appearance(&self, p: &Placement) -> &Appearance {
        p.span.and_then(|s| self.parsed.spans.get(s)).map_or(&self.default_appearance, |s| &s.appearance)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn layout(
        &mut self,
        fonts: &Fonts,
        text: &[u16],
        size: (f32, f32),
        align: (HAlign, VAlign),
        styles: &BTreeMap<String, TextStyle>,
        appearances: &BTreeMap<String, Appearance>,
        line_spacing: f32,
        cb: &mut Callbacks,
    ) -> Result<()> {
        self.valid = false;
        self.lines.clear();
        self.total_char_count = 0;
        self.resolved = None;
        self.placements.clear();
        self.placement_styles.clear();
        self.bounds = [0.; 4];
        (self.h_align, self.v_align) = align;
        (self.max_width, self.max_height) = size;
        if text.is_empty() {
            return Ok(());
        }
        let default_style = styles.get("default").cloned().unwrap_or_default();
        let mut default_app = appearances.get("default").cloned().unwrap_or_default();
        if default_app.is_empty() {
            default_app = Appearance::default_white();
        }
        self.default_appearance = default_app.clone();
        let parser = Parser { options: self.options.clone(), fonts };
        self.parsed = parser.parse(text, &default_style, &default_app, styles, appearances, cb);
        if self.parsed.plain.is_empty() {
            return Ok(());
        }
        if self.is_vertical() {
            self.layout_vertical(fonts, &default_style, line_spacing)?;
            self.valid = true;
            return Ok(());
        }
        self.para.line_spacing = line_spacing;
        let mut runs = self.parsed.style_runs();
        if runs.is_empty() {
            runs.push((0, self.parsed.plain.len(), default_style.clone()));
        }
        let plain = self.parsed.plain.clone();
        self.para.layout(fonts, &plain, self.max_width, &runs)?;
        let mut all = BTreeSet::new();
        for (li, line) in self.para.lines.clone().iter().enumerate() {
            let mut ls = LineSegments { line: li, total_width: 0., segments: Vec::new() };
            for (si, span) in self.parsed.spans.iter().enumerate() {
                let (s, e) = (span.start.max(line.start), span.end.min(line.end));
                if s >= e {
                    continue;
                }
                let layout = fonts.layout(&plain[s..e], &span.style)?;
                let measured_width = self.para.run_width(s, e);
                ls.total_width += measured_width;
                all.extend(layout.glyphs.iter().map(|g| s + g.char_index));
                ls.segments.push(Segment { span: si, start: s, end: e, y_offset: span.y_offset, measured_width, layout });
            }
            self.lines.push(ls);
        }
        self.total_char_count = all.len();
        self.build_horizontal(fonts)?;
        self.valid = true;
        Ok(())
    }

    fn find_span(&self, ci: usize) -> Option<usize> {
        self.parsed.spans.binary_search_by(|s| if ci < s.start { std::cmp::Ordering::Greater } else if ci >= s.end { std::cmp::Ordering::Less } else { std::cmp::Ordering::Equal }).ok()
    }

    fn decoration_color(&self, span: Option<usize>) -> u32 {
        let mut color = 0xff00_0000;
        if let Some(s) = span.and_then(|s| self.parsed.spans.get(s)) {
            for ds in s.appearance.styles() {
                if ds.kind == DrawKind::Fill && ds.offset == [0., 0.] {
                    color = ds.argb;
                }
            }
        }
        color
    }

    fn build_horizontal(&mut self, fonts: &Fonts) -> Result<()> {
        #[derive(Clone, Copy, Default)]
        struct CharPos {
            valid: bool,
            left: f32,
            right: f32,
            base_y: f32,
            ascent: f32,
            line: usize,
            span: usize,
        }
        let mut acc = Acc::default();
        let mut cps = vec![CharPos::default(); self.parsed.plain.len()];
        let rect = [0., 0., self.max_width, self.max_height];
        for ll in &self.lines {
            let pos = self.para.line_position(ll.line, rect, HAlign::Left, self.v_align);
            let start_x = match self.h_align {
                HAlign::Center => (self.max_width - ll.total_width) / 2.,
                HAlign::Right => self.max_width - ll.total_width,
                _ => 0.,
            };
            let info = self.para.lines[ll.line];
            let mut cur = start_x;
            for sl in &ll.segments {
                let draw_y = pos.y + sl.y_offset;
                let style = self.placement_styles.len();
                self.placement_styles.push(sl.layout.style.clone());
                let first = self.placements.len();
                for g in &sl.layout.glyphs {
                    let ci = sl.start + g.char_index;
                    let mut glyph = g.clone();
                    glyph.x = cur + g.x;
                    glyph.y = draw_y + g.y;
                    glyph.char_index = ci;
                    self.placements.push(Placement { glyph, style, span: Some(sl.span), char_index: ci, kind: PlacementKind::Base, decorations: Vec::new(), decoration_color: 0 });
                    if let Some(cp) = cps.get_mut(ci) {
                        let (l, r) = (cur + g.x, cur + g.x + g.advance);
                        if !cp.valid {
                            *cp = CharPos { valid: true, left: l, right: r, base_y: draw_y, ascent: sl.layout.ascent, line: ll.line, span: sl.span };
                        } else {
                            cp.left = cp.left.min(l);
                            cp.right = cp.right.max(r);
                        }
                    }
                }
                let b = sl.layout.bounds;
                acc.add(cur + b[0], draw_y - b[1], cur + b[2], draw_y - b[3]);
                let span = &self.parsed.spans[sl.span];
                if (span.underline || span.strike) && self.placements.len() > first {
                    let mut order: Vec<usize> = (first..self.placements.len()).collect();
                    order.sort_by(|&a, &b| self.placements[a].glyph.x.total_cmp(&self.placements[b].glyph.x));
                    let thick = (span.style.font_size / 18.).max(1.);
                    let under_y = draw_y + info.descent * 0.3;
                    let strike_y = draw_y + info.ascent * 0.35;
                    let seg_end = cur + sl.measured_width;
                    let (under, strike) = (span.underline, span.strike);
                    let color = self.decoration_color(Some(sl.span));
                    for k in 0..order.len() {
                        let last = k + 1 == order.len();
                        let x0 = if k == 0 { cur } else { self.placements[order[k]].glyph.x };
                        let x1 = if last { seg_end } else { self.placements[order[k + 1]].glyph.x };
                        if x1 <= x0 {
                            continue;
                        }
                        let w = x1 - x0 + if last { 0. } else { DECORATION_OVERLAP };
                        let p = &mut self.placements[order[k]];
                        if under {
                            add_decoration(p, [x0, under_y, w, thick], false, (k == 0, last));
                        }
                        if strike {
                            add_decoration(p, [x0, strike_y, w, thick], false, (k == 0, last));
                        }
                        p.decoration_color = color;
                    }
                    if under {
                        acc.add(cur, under_y, seg_end, under_y + thick);
                    }
                }
                cur += sl.measured_width;
            }
        }
        for rb in self.parsed.rubies.clone() {
            let Some(first) = (rb.start..rb.end.min(cps.len())).find(|&i| cps[i].valid) else { continue };
            if rb.text.is_empty() {
                continue;
            }
            let fp = cps[first];
            let (mut left, mut right, mut ascent) = (fp.left, fp.right, fp.ascent);
            for cp in &cps[first + 1..rb.end.min(cps.len())] {
                if cp.valid && cp.line == fp.line {
                    left = left.min(cp.left);
                    right = right.max(cp.right);
                    ascent = ascent.min(cp.ascent);
                }
            }
            let mut style = self.parsed.spans.get(fp.span).map_or_else(|| self.placement_styles[0].clone(), |s| s.style.clone());
            style.font_size *= self.options.ruby_scale;
            let layout = fonts.layout(&rb.text, &style)?;
            let rx = left + (right - left - layout.width) / 2.;
            let ry = fp.base_y + ascent + layout.descent;
            let si = self.placement_styles.len();
            self.placement_styles.push(style);
            for g in &layout.glyphs {
                let mut glyph = g.clone();
                glyph.x = rx + g.x;
                glyph.y = ry + g.y;
                glyph.char_index = first;
                self.placements.push(Placement { glyph, style: si, span: Some(fp.span), char_index: first, kind: PlacementKind::Ruby, decorations: Vec::new(), decoration_color: 0 });
            }
            let b = layout.bounds;
            acc.add(rx + b[0], ry - b[1], rx + b[2], ry - b[3]);
        }
        self.bounds = acc.bounds();
        Ok(())
    }

    fn layout_vertical(&mut self, fonts: &Fonts, default_style: &TextStyle, line_spacing: f32) -> Result<()> {
        use crate::vertical::{Annotation, BreakStrategy as VB, Options as VOpts, VerticalMode};
        let mut ann: Vec<Annotation> = Vec::new();
        for rb in &self.parsed.rubies {
            if !rb.text.is_empty() && rb.end > rb.start {
                ann.push(Annotation::ruby(rb.start, rb.end, rb.text.clone(), self.options.ruby_scale));
            }
        }
        for &(s, e) in &self.parsed.tate_chu_yoko {
            if e > s {
                ann.push(Annotation::tate_chu_yoko(s, e));
            }
        }
        ann.sort_by_key(|a| a.start);
        let opts = VOpts {
            mode: if self.writing_mode == WritingMode::VerticalLr { VerticalMode::Lr } else { VerticalMode::Rl },
            line_gap: line_spacing,
            strategy: if self.para.strategy == BreakStrategy::Greedy { VB::Greedy } else { VB::KnuthPlass },
            ..VOpts::default()
        };
        let length = if self.max_height > 0. { self.max_height } else { 100_000. };
        let plain = self.parsed.plain.clone();
        self.vertical.layout(fonts, &plain, &ann, default_style, length, &opts)?;
        self.placement_styles.push(self.vertical.style.clone());
        let em = default_style.font_size;
        let n = self.vertical.lines.len();
        let block = if self.max_width > 0. {
            self.max_width
        } else if n > 0 {
            self.vertical.line_advance() * n as f32 - line_spacing
        } else {
            em
        };
        let origin_x = if opts.mode == VerticalMode::Rl { block - em / 2. } else { em / 2. };
        let mut acc = Acc::default();
        let mut chars = BTreeSet::new();
        let thick = (default_style.font_size / 18.).max(1.);
        let half = default_style.font_size * 0.5;
        for i in 0..n {
            let line = self.vertical.lines[i].clone();
            let pos = self.vertical.line_position(i, origin_x, 0.);
            let off = if self.max_height > 0. {
                match self.h_align {
                    HAlign::Center => (length - line.length) / 2.,
                    HAlign::Right => length - line.length,
                    _ => 0.,
                }
            } else {
                0.
            };
            let col_first = self.placements.len();
            for g in &line.glyphs {
                let mut glyph = g.clone();
                glyph.x = pos[0] + g.x;
                glyph.y = pos[1] + off + g.y;
                let kind = if g.font_size > 0. { PlacementKind::Annotation } else { PlacementKind::Base };
                if kind == PlacementKind::Base {
                    chars.insert(g.char_index);
                }
                let span = self.find_span(g.char_index);
                self.placements.push(Placement { glyph, style: 0, span, char_index: g.char_index, kind, decorations: Vec::new(), decoration_color: 0 });
            }
            acc.add(pos[0] + line.extent_left, pos[1] + off, pos[0] + line.extent_right, pos[1] + off + line.length);
            for bi in 0..line.boxes.len() {
                let bx = line.boxes[bi];
                let Some(si) = self.find_span(bx.char_start) else { continue };
                let (under, strike) = (self.parsed.spans[si].underline, self.parsed.spans[si].strike);
                if !under && !strike {
                    continue;
                }
                let end = line.boxes.get(bi + 1).map_or(usize::MAX, |b| b.char_start);
                let Some(owner) = (col_first..self.placements.len()).find(|&k| (bx.char_start..end).contains(&self.placements[k].char_index)) else { continue };
                let same = |o: usize| {
                    self.find_span(line.boxes[o].char_start)
                        .is_some_and(|s| self.parsed.spans[s].underline == under && self.parsed.spans[s].strike == strike)
                };
                let cap_start = !(bi > 0 && same(bi - 1));
                let cap_end = !(bi + 1 < line.boxes.len() && same(bi + 1));
                let y0 = pos[1] + off + bx.v;
                let y1 = if cap_end { y0 + bx.length } else { pos[1] + off + line.boxes[bi + 1].v + DECORATION_OVERLAP };
                let color = self.decoration_color(Some(si));
                let p = &mut self.placements[owner];
                if under {
                    add_decoration(p, [pos[0] + half, y0, thick, y1 - y0], true, (cap_start, cap_end));
                    acc.add(pos[0] + half, y0, pos[0] + half + thick, y1);
                }
                if strike {
                    add_decoration(p, [pos[0] - thick / 2., y0, thick, y1 - y0], true, (cap_start, cap_end));
                }
                p.decoration_color = color;
            }
        }
        self.total_char_count = chars.len();
        self.bounds = acc.bounds();
        Ok(())
    }

    /// buildLinkRegions. Positions are segment-relative glyph origins, as
    /// in the original (it does not add the line position).
    pub fn link_regions(&self) -> Vec<LinkRegion> {
        if !self.valid || self.parsed.links.is_empty() {
            return Vec::new();
        }
        let mut pos: BTreeMap<usize, ([f32; 4], usize)> = BTreeMap::new();
        for (li, line) in self.lines.iter().enumerate() {
            let lh = self.para.lines.get(li).map_or(0., |l| l.height());
            for seg in &line.segments {
                for g in &seg.layout.glyphs {
                    let h = if lh > 0. { lh } else { self.parsed.spans.first().map_or(16., |s| s.style.font_size) };
                    pos.insert(seg.start + g.char_index, ([g.x, g.y + seg.y_offset, g.advance, h], li));
                }
            }
        }
        self.parsed
            .links
            .iter()
            .map(|link| {
                let mut r = LinkRegion { name: link.name.clone(), ..Default::default() };
                let mut last = usize::MAX;
                for ci in link.start..link.end {
                    let Some(&([x, y, w, h], li)) = pos.get(&ci) else { continue };
                    r.chars.push(ci);
                    let (l, t, rr, b) = (x, y, x + w, y + h);
                    match r.rects.last_mut() {
                        Some(rect) if li == last => *rect = [rect[0].min(l), rect[1].min(t), rect[2].max(rr), rect[3].max(b)],
                        _ => {
                            r.rects.push([l, t, rr, b]);
                            last = li;
                        }
                    }
                }
                r
            })
            .collect()
    }

    pub fn resolve_timings(&mut self, scale: f32, width_scale: bool) {
        if !self.valid {
            self.resolved = Some((Vec::new(), Vec::new(), 0.));
            return;
        }
        let widths: Vec<f32> = self.lines.iter().flat_map(|l| l.segments.iter().flat_map(|s| s.layout.glyphs.iter().map(|g| g.advance))).collect();
        let (r, k) = timing::resolve(&self.parsed.timings, scale, width_scale.then_some(&widths[..]));
        let total = r.iter().map(|t| t.delay).chain(k.iter().map(|k| k.delay)).fold(0f32, f32::max);
        self.resolved = Some((r, k, total));
    }

    fn ensure(&mut self) -> &(Vec<Resolved>, Vec<KeyWait>, f32) {
        if self.resolved.is_none() {
            self.resolve_timings(1., false);
        }
        self.resolved.as_ref().expect("resolved above")
    }

    pub fn resolved(&mut self) -> &[Resolved] {
        &self.ensure().0
    }

    pub fn key_waits(&mut self) -> &[KeyWait] {
        &self.ensure().1
    }

    pub fn total_delay(&mut self) -> f32 {
        self.ensure().2
    }

    pub fn show_count(&mut self, t: f32) -> usize {
        self.ensure().0.iter().filter(|r| r.delay <= t).count()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::shape::utf16;

    fn styles(f: &Fonts) -> BTreeMap<String, TextStyle> {
        BTreeMap::from([("default".into(), TextStyle { collection: f.collection("default"), font_size: 20., ..TextStyle::default() })])
    }

    #[test]
    fn horizontal_placements_ruby_decorations_and_timing() {
        let f = crate::tests::fonts();
        let mut sl = StyledLayout::default();
        let t = utf16("<ruby text='かな'>漢字</ruby><u>ab</u>");
        sl.layout(&f, &t, (200., 100.), (HAlign::Center, VAlign::Top), &styles(&f), &BTreeMap::new(), 0., &mut Callbacks::default()).unwrap();
        assert!(sl.valid);
        assert_eq!(sl.total_char_count, 4);
        // 20 + 20 + 10 + 10 = 60 wide, centred in 200.
        let base: Vec<_> = sl.placements.iter().filter(|p| p.kind == PlacementKind::Base).map(|p| p.glyph.x).collect();
        assert_eq!(base, [70., 90., 110., 120.]);
        let ruby: Vec<_> = sl.placements.iter().filter(|p| p.kind == PlacementKind::Ruby).map(|p| (p.glyph.x, p.glyph.y, p.char_index)).collect();
        // Ruby size 10, two 10px glyphs centred over 70..110; baseline 16 - 16 + 2.
        assert_eq!(ruby, [(80., 2., 0), (90., 2., 0)]);
        let u = &sl.placements[2];
        assert_eq!(u.decorations.len(), 1);
        assert_eq!(u.decorations[0].width, 11.);
        assert!((u.decorations[0].y - 1.2).abs() < 1e-4);
        // Without <start> every character shows at once.
        assert_eq!(sl.show_count(0.), 4);
        assert_eq!(sl.total_delay(), 0.);
    }
}
