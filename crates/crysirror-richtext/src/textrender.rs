// SPDX-License-Identifier: MPL-2.0
// Behaviour reference: wamsoft/krkr_richtext fea1dbd6 RichTextRender.
//! TextRender-compatible accumulation: `render()` calls queue escape text
//! with a font preamble; `done()` converts, lays out and resolves timing,
//! then exposes per-character records and link regions.
use crate::{
    appearance::Appearance,
    escape::{self, Converter},
    font::{Fonts, TextStyle},
    paragraph::{HAlign, VAlign},
    styled::{LinkRegion, StyledLayout},
    tags::{self, Callbacks},
};
use anyhow::Result;
use std::collections::BTreeMap;

/// Script callbacks (`onEval`, `onLabel`, `onGetGraphSize`).
pub trait Hooks {
    fn eval(&mut self, name: &[u16]) -> Vec<u16>;
    fn label(&mut self, label: &str) -> f32;
    fn graph_size(&mut self, name: &[u16]) -> Option<(f32, f32)>;
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Ruby {
    pub text: Vec<u16>,
    pub x: f32,
    pub y: f32,
    pub size: f32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Character {
    pub text: Vec<u16>,
    pub graph: Vec<u16>,
    pub x: f32,
    pub y: f32,
    pub cw: f32,
    pub size: f32,
    pub face: Vec<u16>,
    pub color: u32,
    pub bold: bool,
    pub italic: bool,
    pub shadow: bool,
    pub edge: bool,
    pub shadow_color: u32,
    pub edge_color: u32,
    pub delay: f32,
    pub link: i32,
    pub link_name: String,
    pub ruby: Vec<Ruby>,
}

/// Font state set through `setDefault`/`setFont`.
#[derive(Clone, Debug, PartialEq)]
pub struct FontState {
    pub face: Vec<u16>,
    pub size: f32,
    pub bold: bool,
    pub italic: bool,
    pub color: u32,
    pub shadow: bool,
    pub shadow_color: u32,
    pub edge: bool,
    pub edge_color: u32,
}

impl Default for FontState {
    fn default() -> Self {
        Self { face: Vec::new(), size: 24., bold: false, italic: false, color: 0xffffff, shadow: false, shadow_color: 0, edge: false, edge_color: 0 }
    }
}

/// Style state set through `setDefault`/`setStyle`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct StyleState {
    pub line_spacing: f32,
    pub pitch: f32,
    pub line_size: f32,
    pub align: i32,
    pub valign: i32,
}

impl Default for StyleState {
    fn default() -> Self {
        Self { line_spacing: 0., pitch: 0., line_size: 0., align: -1, valign: -1 }
    }
}

struct Entry {
    text: Vec<u16>,
    preamble: Vec<u16>,
    diff: f32,
    all: f32,
}

pub struct TextRender {
    pub width: f32,
    pub height: f32,
    pub default_font: FontState,
    pub big_font_size: f32,
    pub small_font_size: f32,
    pub ruby_size: f32,
    pub default_style: StyleState,
    pub font: FontState,
    pub style: StyleState,
    pub convert: escape::Options,
    pub parser: tags::Options,
    pub width_time_scale: bool,
    pub time_scale: f32,
    pub font_scale: f32,
    pub locale: String,
    entries: Vec<Entry>,
    pub layout: StyledLayout,
    pub characters: Vec<Character>,
    pub links: Vec<LinkRegion>,
    pub line_offsets: Vec<f32>,
    pub over: bool,
    pub bounds: [f32; 4],
    pub text: Vec<u16>,
}

impl Default for TextRender {
    fn default() -> Self {
        Self {
            width: 0.,
            height: 0.,
            default_font: FontState::default(),
            big_font_size: 36.,
            small_font_size: 18.,
            ruby_size: 12.,
            default_style: StyleState::default(),
            font: FontState::default(),
            style: StyleState::default(),
            convert: escape::Options::default(),
            parser: tags::Options::default(),
            width_time_scale: false,
            time_scale: 1.,
            font_scale: 1.,
            locale: String::new(),
            entries: Vec::new(),
            layout: StyledLayout::default(),
            characters: Vec::new(),
            links: Vec::new(),
            line_offsets: Vec::new(),
            over: false,
            bounds: [0.; 4],
            text: Vec::new(),
        }
    }
}

fn hex6(c: u32) -> String {
    format!("{:06x}", c & 0xff_ffff)
}

impl TextRender {
    pub fn reset_font(&mut self) {
        self.font = self.default_font.clone();
    }

    pub fn reset_style(&mut self) {
        self.style = self.default_style;
    }

    pub fn clear(&mut self) {
        self.entries.clear();
        self.characters.clear();
        self.line_offsets.clear();
        self.over = false;
        self.text.clear();
        self.bounds = [0.; 4];
        self.reset_font();
        self.reset_style();
    }

    /// buildFontPreamble: escape codes for the differences from the defaults.
    fn preamble(&self) -> Vec<u16> {
        let (f, d) = (&self.font, &self.default_font);
        let mut p = String::new();
        let mut out: Vec<u16> = Vec::new();
        if !f.face.is_empty() && f.face != d.face {
            out.extend("%f".encode_utf16());
            out.extend_from_slice(&f.face);
            out.push(u16::from(b';'));
        }
        if f.size != d.size && d.size > 0. {
            p += &format!("%{};", ((f.size / d.size) * 100.) as i32);
        }
        if f.bold != d.bold {
            p += if f.bold { "%b1" } else { "%b0" };
        }
        if f.italic != d.italic {
            p += if f.italic { "%i1" } else { "%i0" };
        }
        if f.color != d.color {
            p += &format!("#{};", hex6(f.color));
        }
        if f.shadow != d.shadow {
            p += if f.shadow { "%s1" } else { "%s0" };
        }
        if f.edge != d.edge {
            p += if f.edge { "%e1" } else { "%e0" };
        }
        if self.style.pitch != self.default_style.pitch {
            p += &format!("%p{};", self.style.pitch as i32);
        }
        out.extend(p.encode_utf16());
        out
    }

    /// render(text, autoIndent, diff, all, noResetDelay).
    pub fn render(&mut self, text: &[u16], diff: f32, all: f32, no_reset_delay: bool) {
        if !no_reset_delay {
            for e in &mut self.entries {
                (e.diff, e.all) = (0., 0.);
            }
        }
        let diff = if all > 0. && diff == 0. { 0.001 } else { diff };
        let preamble = self.preamble();
        self.entries.push(Entry { text: text.to_vec(), preamble, diff, all });
    }

    pub fn newline(&mut self) {
        self.entries.push(Entry { text: vec![0x0a], preamble: Vec::new(), diff: 0., all: 0. });
    }

    fn default_text_style(&self, fonts: &mut Fonts) -> TextStyle {
        let mut s = TextStyle::default();
        let face: String = self.default_font.face.iter().filter(|&&c| c < 128).map(|&c| c as u8 as char).collect();
        if !face.is_empty()
            && let Some(c) = fonts.face_collection(&face)
        {
            s.collection = Some(c);
        }
        s.font_size = self.default_font.size * if self.font_scale != 1. { self.font_scale } else { 1. };
        s.weight = if self.default_font.bold { 700 } else { 400 };
        s.italic = self.default_font.italic;
        s.letter_spacing = self.default_style.pitch;
        if !self.locale.is_empty() {
            s.locale = fonts.register_locale(&self.locale);
        }
        s
    }

    fn default_appearance(&self) -> Appearance {
        let d = &self.default_font;
        let mut a = Appearance::default();
        a.set_color(0xff00_0000 | (d.color & 0xff_ffff));
        if d.shadow {
            a.set_shadow(0xff00_0000 | (d.shadow_color & 0xff_ffff), 2., 2.);
        }
        if d.edge {
            a.set_outline(0xff00_0000 | (d.edge_color & 0xff_ffff), 1., 0., 0.);
        }
        a
    }

    /// done(): convert, lay out, resolve timings, build records and links.
    pub fn done(&mut self, fonts: &mut Fonts, hooks: &mut dyn Hooks) -> Result<()> {
        let conv = Converter { options: self.convert };
        let mut combined = Vec::new();
        let sizes = (self.default_font.size, self.big_font_size, self.small_font_size);
        for e in &self.entries {
            let mut full = e.preamble.clone();
            full.extend_from_slice(&e.text);
            let mut graph = |n: &[u16]| hooks.graph_size(n).unwrap_or((0., 0.));
            let r = conv.convert(&full, sizes, (e.diff, e.all), &mut graph);
            combined.extend(r.tagged);
            if r.align != -2 {
                self.style.align = r.align;
            }
        }
        let style = self.default_text_style(fonts);
        let styles = BTreeMap::from([("default".to_owned(), style)]);
        let apps = BTreeMap::from([("default".to_owned(), self.default_appearance())]);
        let h = match self.style.align {
            0 => HAlign::Center,
            1 => HAlign::Right,
            _ => HAlign::Left,
        };
        let v = match self.style.valign {
            0 => VAlign::Middle,
            1 => VAlign::Bottom,
            _ => VAlign::Top,
        };
        let size = (if self.width > 0. { self.width } else { 100_000. }, if self.height > 0. { self.height } else { 100_000. });
        self.layout.options = self.parser.clone();
        {
            let hooks_cell = std::cell::RefCell::new(&mut *hooks);
            let mut eval = |n: &[u16]| hooks_cell.borrow_mut().eval(n);
            let mut label = |l: &str| hooks_cell.borrow_mut().label(l);
            let mut cb = Callbacks { eval: Some(&mut eval), label: Some(&mut label) };
            self.layout.layout(fonts, &combined, size, (h, v), &styles, &apps, self.style.line_spacing, &mut cb)?;
        }
        let total = self.layout.para.total_height;
        let max_w = self.layout.para.max_width;
        self.bounds = [0., 0., max_w, total];
        self.over = (self.width > 0. && max_w > self.width) || (self.height > 0. && total > self.height);
        self.layout.resolve_timings(self.time_scale, self.width_time_scale);
        self.build_characters();
        self.links = self.layout.link_regions();
        Ok(())
    }

    fn build_characters(&mut self) {
        self.characters.clear();
        self.text.clear();
        self.line_offsets.clear();
        let resolved = self.layout.resolved().to_vec();
        let sl = &self.layout;
        let d = &self.default_font;
        let n = sl.lines.len();
        let mut global = 0usize;
        for (li, line) in sl.lines.iter().enumerate() {
            if let Some(info) = sl.para.lines.get(li) {
                self.line_offsets.push(info.height());
            }
            for seg in &line.segments {
                let span = sl.parsed.spans.get(seg.span).or(sl.parsed.spans.first());
                let Some(span) = span else { continue };
                for g in &seg.layout.glyphs {
                    let ci = seg.start + g.char_index;
                    let mut text = Vec::new();
                    if let Some(&c) = sl.parsed.plain.get(ci) {
                        text.push(c);
                        self.text.push(c);
                    }
                    let link = sl.parsed.links.iter().position(|l| (l.start..l.end).contains(&ci));
                    let mut ch = Character {
                        text,
                        graph: sl.parsed.graphics.iter().find(|gr| gr.index == ci as i32).map(|gr| gr.name.clone()).unwrap_or_default(),
                        x: g.x,
                        y: g.y + seg.y_offset,
                        cw: g.advance,
                        size: span.style.font_size,
                        face: d.face.clone(),
                        color: d.color,
                        bold: span.style.weight >= 700,
                        italic: span.style.italic,
                        shadow: d.shadow,
                        edge: d.edge,
                        shadow_color: d.shadow_color,
                        edge_color: d.edge_color,
                        delay: resolved.get(global).map_or(0., |r| r.delay),
                        link: link.map_or(-1, |l| l as i32),
                        link_name: link.map(|l| sl.parsed.links[l].name.clone()).unwrap_or_default(),
                        ruby: Vec::new(),
                    };
                    if span.has_ruby && !span.ruby.is_empty() {
                        ch.ruby.push(Ruby { text: span.ruby.clone(), x: g.x, y: g.y - span.style.font_size * 0.6, size: span.style.font_size * 0.5 });
                    }
                    self.characters.push(ch);
                    global += 1;
                }
            }
            if li + 1 < n {
                self.text.push(0x0a);
            }
        }
    }

    pub fn line_offset(&self, line: i64) -> f32 {
        usize::try_from(line).ok().and_then(|l| self.line_offsets.get(l)).copied().unwrap_or(0.)
    }

    pub fn link_contains(&self, link: i64, x: f32, y: f32) -> bool {
        usize::try_from(link).ok().and_then(|l| self.links.get(l)).is_some_and(|r| r.rects.iter().any(|q| x >= q[0] && x < q[2] && y >= q[1] && y < q[3]))
    }

    pub fn link_at(&self, x: f32, y: f32) -> i64 {
        (0..self.links.len()).find(|&i| self.link_contains(i as i64, x, y)).map_or(-1, |i| i as i64)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::shape::utf16;

    struct H;
    impl Hooks for H {
        fn eval(&mut self, name: &[u16]) -> Vec<u16> {
            if name == utf16("who") { utf16("XY") } else { Vec::new() }
        }
        fn label(&mut self, _: &str) -> f32 {
            500.
        }
        fn graph_size(&mut self, _: &[u16]) -> Option<(f32, f32)> {
            Some((20., 20.))
        }
    }

    #[test]
    fn render_done_builds_characters_timing_and_links() {
        let mut f = crate::tests::fonts();
        let mut r = TextRender { width: 400., height: 200., ..TextRender::default() };
        r.default_font.face = utf16("default");
        r.default_font.size = 20.;
        r.clear();
        r.render(&utf16("a$who;%lL;b%l;[る]c"), 10., 0., false);
        r.done(&mut f, &mut H).unwrap();
        let text: String = r.characters.iter().map(|c| String::from_utf16_lossy(&c.text)).collect();
        assert_eq!(text, "aXYbc");
        let delays: Vec<_> = r.characters.iter().map(|c| c.delay).collect();
        assert_eq!(delays, [0., 10., 20., 30., 40.]);
        assert_eq!(r.characters[3].link, 0);
        assert_eq!(r.characters[4].ruby.len(), 1);
        assert_eq!(r.links[0].rects, [[30., 0., 40., 20.]]);
        assert!(r.link_contains(0, 35., 0.));
        assert_eq!(r.layout.show_count(25.), 3);
    }
}
