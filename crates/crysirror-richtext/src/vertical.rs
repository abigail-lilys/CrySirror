// SPDX-License-Identifier: MPL-2.0
// Behaviour reference: wamsoft/richtext f5264691 vertical writing (WritingMode,
// CharClass, SpacingTable, InlineAnnotation, VerticalShaper, LineItemBuilder,
// LineBreaker, VerticalParagraphLayout).
//! Vertical writing: UAX #50 orientation, JLReq character classes and
//! spacing, Box/Glue/Penalty line items with ruby, tate-chu-yoko, warichu,
//! emphasis marks and jidori, a greedy/Knuth-Plass breaker and column layout.
//!
//! Coordinates: glyph x is the offset from the vertical baseline (column
//! centre, right positive), y is the advance from the line head (down).
use crate::{
    font::{Fonts, TextStyle},
    shape::{Glyph, code_point},
};
use anyhow::Result;
use crysirror_core::service::{ShapeDirection, ShapeRequest};

pub const SIDEWAYS_ROTATION: f32 = -std::f32::consts::FRAC_PI_2;

const UPRIGHT: &[(u32, u32)] = &[
    (0x1100, 0x11ff),
    (0x2e80, 0x2eff),
    (0x2f00, 0x2fdf),
    (0x2ff0, 0x2fff),
    (0x3000, 0x303f),
    (0x3040, 0x309f),
    (0x30a0, 0x30ff),
    (0x3100, 0x312f),
    (0x3130, 0x318f),
    (0x3190, 0x319f),
    (0x31a0, 0x31bf),
    (0x31c0, 0x31ef),
    (0x31f0, 0x31ff),
    (0x3200, 0x32ff),
    (0x3300, 0x33ff),
    (0x3400, 0x4dbf),
    (0x4e00, 0x9fff),
    (0xa000, 0xa4cf),
    (0xa960, 0xa97f),
    (0xac00, 0xd7ff),
    (0xf900, 0xfaff),
    (0xfe10, 0xfe1f),
    (0xfe30, 0xfe4f),
    (0xfe50, 0xfe6f),
    (0xff01, 0xff60),
    (0xffe0, 0xffe6),
    (0x1b000, 0x1b16f),
    (0x1f200, 0x1f2ff),
    (0x1f300, 0x1f5ff),
    (0x1f600, 0x1f64f),
    (0x1f680, 0x1f6ff),
    (0x1f900, 0x1f9ff),
    (0x1fa70, 0x1faff),
    (0x20000, 0x2fffd),
    (0x30000, 0x3fffd),
];

pub fn is_upright(cp: u32) -> bool {
    let i = UPRIGHT.partition_point(|r| r.0 <= cp);
    i > 0 && cp <= UPRIGHT[i - 1].1
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Orientation {
    #[default]
    Mixed,
    Upright,
    Sideways,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CharClass {
    OpenBracket,
    CloseBracket,
    Hyphen,
    Dividing,
    MiddleDot,
    FullStop,
    Comma,
    Inseparable,
    Iteration,
    Prolonged,
    SmallKana,
    PrefixAbbr,
    PostfixAbbr,
    Ideographic,
    Hiragana,
    Katakana,
    IdeographicSpace,
    Space,
    Western,
    Digit,
    Unknown,
}

use CharClass as C;

const SINGLES: &[(u32, CharClass)] = &[
    (0x20, C::Space),
    (0x21, C::Dividing),
    (0x23, C::PrefixAbbr),
    (0x24, C::PrefixAbbr),
    (0x25, C::PostfixAbbr),
    (0x28, C::OpenBracket),
    (0x29, C::CloseBracket),
    (0x2c, C::Comma),
    (0x2e, C::FullStop),
    (0x3a, C::MiddleDot),
    (0x3b, C::MiddleDot),
    (0x3f, C::Dividing),
    (0x5b, C::OpenBracket),
    (0x5d, C::CloseBracket),
    (0x7b, C::OpenBracket),
    (0x7d, C::CloseBracket),
    (0xa0, C::Space),
    (0xa3, C::PrefixAbbr),
    (0xb0, C::PostfixAbbr),
    (0x2010, C::Hyphen),
    (0x2013, C::Hyphen),
    (0x2014, C::Inseparable),
    (0x2015, C::Inseparable),
    (0x2018, C::OpenBracket),
    (0x2019, C::CloseBracket),
    (0x201c, C::OpenBracket),
    (0x201d, C::CloseBracket),
    (0x2025, C::Inseparable),
    (0x2026, C::Inseparable),
    (0x2030, C::PostfixAbbr),
    (0x2032, C::PostfixAbbr),
    (0x2033, C::PostfixAbbr),
    (0x203c, C::Dividing),
    (0x2047, C::Dividing),
    (0x2048, C::Dividing),
    (0x2049, C::Dividing),
    (0x20ac, C::PrefixAbbr),
    (0x2103, C::PostfixAbbr),
    (0x2116, C::PrefixAbbr),
    (0x3001, C::Comma),
    (0x3002, C::FullStop),
    (0x3005, C::Iteration),
    (0x3008, C::OpenBracket),
    (0x3009, C::CloseBracket),
    (0x300a, C::OpenBracket),
    (0x300b, C::CloseBracket),
    (0x300c, C::OpenBracket),
    (0x300d, C::CloseBracket),
    (0x300e, C::OpenBracket),
    (0x300f, C::CloseBracket),
    (0x3010, C::OpenBracket),
    (0x3011, C::CloseBracket),
    (0x3014, C::OpenBracket),
    (0x3015, C::CloseBracket),
    (0x3016, C::OpenBracket),
    (0x3017, C::CloseBracket),
    (0x3018, C::OpenBracket),
    (0x3019, C::CloseBracket),
    (0x301a, C::OpenBracket),
    (0x301b, C::CloseBracket),
    (0x301c, C::Hyphen),
    (0x301d, C::OpenBracket),
    (0x301f, C::CloseBracket),
    (0x3030, C::Hyphen),
    (0x303b, C::Iteration),
    (0x309d, C::Iteration),
    (0x309e, C::Iteration),
    (0x30a0, C::Hyphen),
    (0x30fb, C::MiddleDot),
    (0x30fc, C::Prolonged),
    (0x30fd, C::Iteration),
    (0x30fe, C::Iteration),
    (0xff01, C::Dividing),
    (0xff03, C::PrefixAbbr),
    (0xff04, C::PrefixAbbr),
    (0xff05, C::PostfixAbbr),
    (0xff08, C::OpenBracket),
    (0xff09, C::CloseBracket),
    (0xff0c, C::Comma),
    (0xff0e, C::FullStop),
    (0xff1a, C::MiddleDot),
    (0xff1b, C::MiddleDot),
    (0xff1f, C::Dividing),
    (0xff3b, C::OpenBracket),
    (0xff3d, C::CloseBracket),
    (0xff5b, C::OpenBracket),
    (0xff5d, C::CloseBracket),
    (0xff5f, C::OpenBracket),
    (0xff60, C::CloseBracket),
    (0xffe1, C::PrefixAbbr),
    (0xffe5, C::PrefixAbbr),
];

const SMALL_KANA: &[u32] = &[
    0x3041, 0x3043, 0x3045, 0x3047, 0x3049, 0x3063, 0x3083, 0x3085, 0x3087, 0x308e, 0x3095, 0x3096, 0x30a1, 0x30a3, 0x30a5, 0x30a7, 0x30a9, 0x30c3, 0x30e3, 0x30e5, 0x30e7, 0x30ee, 0x30f5, 0x30f6,
    0x31f0, 0x31f1, 0x31f2, 0x31f3, 0x31f4, 0x31f5, 0x31f6, 0x31f7, 0x31f8, 0x31f9, 0x31fa, 0x31fb, 0x31fc, 0x31fd, 0x31fe, 0x31ff,
];

pub fn char_class(cp: u32) -> CharClass {
    if let Ok(i) = SINGLES.binary_search_by_key(&cp, |e| e.0) {
        return SINGLES[i].1;
    }
    if SMALL_KANA.contains(&cp) {
        return C::SmallKana;
    }
    let r = |a: u32, b: u32| (a..=b).contains(&cp);
    if r(0x30, 0x39) || r(0xff10, 0xff19) {
        return C::Digit;
    }
    if r(0x21, 0x7e) || r(0xc0, 0x24f) || r(0x370, 0x58f) || r(0xff21, 0xff3a) || r(0xff41, 0xff5a) {
        return C::Western;
    }
    if cp == 0x3000 {
        return C::IdeographicSpace;
    }
    if r(0x3041, 0x309f) {
        return C::Hiragana;
    }
    if r(0x30a0, 0x30ff) || r(0x31f0, 0x31ff) || r(0xff66, 0xff9f) {
        return C::Katakana;
    }
    if r(0x2e80, 0x2fdf) || r(0x3005, 0x3007) || r(0x3400, 0x4dbf) || r(0x4e00, 0x9fff) || r(0xf900, 0xfaff) || r(0x20000, 0x3fffd) || r(0xac00, 0xd7af) || r(0x3130, 0x318f) {
        return C::Ideographic;
    }
    C::Unknown
}

fn half_width_punct(c: CharClass) -> bool {
    matches!(c, C::OpenBracket | C::CloseBracket | C::FullStop | C::Comma | C::MiddleDot)
}

fn line_start_prohibited(c: CharClass) -> bool {
    matches!(c, C::CloseBracket | C::FullStop | C::Comma | C::MiddleDot | C::Dividing | C::SmallKana | C::Prolonged | C::Iteration | C::Hyphen | C::PostfixAbbr)
}

fn line_end_prohibited(c: CharClass) -> bool {
    matches!(c, C::OpenBracket | C::PrefixAbbr)
}

fn japanese(c: CharClass) -> bool {
    !matches!(c, C::Western | C::Digit | C::Space)
}

fn western(c: CharClass) -> bool {
    matches!(c, C::Western | C::Digit)
}

fn hangable(c: CharClass) -> bool {
    matches!(c, C::FullStop | C::Comma)
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct GlueSpec {
    pub natural: f32,
    pub stretch: f32,
    pub shrink: f32,
}

const HALF: GlueSpec = GlueSpec { natural: 0.5, stretch: 0., shrink: 0.5 };
const QUARTER: GlueSpec = GlueSpec { natural: 0.25, stretch: 0., shrink: 0.25 };
const FULL: GlueSpec = GlueSpec { natural: 1., stretch: 0., shrink: 0.5 };
const LATIN_GAP: GlueSpec = GlueSpec { natural: 0.25, stretch: 0.083_333_3, shrink: 0.125 };
const NONE: GlueSpec = GlueSpec { natural: 0., stretch: 0., shrink: 0. };

fn absorbs_preceding(c: CharClass) -> bool {
    matches!(c, C::CloseBracket | C::FullStop | C::Comma | C::MiddleDot | C::Dividing)
}

/// JLReq table 3 spacing between adjacent classes (em).
pub fn spacing(before: CharClass, after: CharClass) -> GlueSpec {
    if after == C::OpenBracket {
        return if before == C::OpenBracket || absorbs_preceding(before) { NONE } else { HALF };
    }
    if matches!(before, C::CloseBracket | C::FullStop | C::Comma) {
        return if absorbs_preceding(after) { NONE } else { HALF };
    }
    if after == C::MiddleDot {
        return if before == C::OpenBracket { NONE } else { QUARTER };
    }
    if before == C::MiddleDot {
        return if absorbs_preceding(after) { NONE } else { QUARTER };
    }
    if before == C::Dividing {
        return if absorbs_preceding(after) { NONE } else { FULL };
    }
    if before == C::PrefixAbbr || after == C::PostfixAbbr {
        return NONE;
    }
    if (japanese(before) && western(after)) || (western(before) && japanese(after)) {
        return LATIN_GAP;
    }
    NONE
}

fn body_width(c: CharClass) -> f32 {
    if half_width_punct(c) {
        0.5
    } else if matches!(c, C::Western | C::Digit | C::Space) {
        0.
    } else {
        1.
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AnnotationKind {
    Ruby,
    TateChuYoko,
    Emphasis,
    Warichu,
    Jidori,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum RubyMode {
    #[default]
    Group,
    Mono,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum EmphasisMark {
    #[default]
    Sesame,
    OpenSesame,
    Dot,
    FilledCircle,
    OpenCircle,
}

impl EmphasisMark {
    pub fn code_point(self) -> char {
        match self {
            Self::Sesame => '\u{fe45}',
            Self::OpenSesame => '\u{fe46}',
            Self::Dot => '\u{30fb}',
            Self::FilledCircle => '\u{25cf}',
            Self::OpenCircle => '\u{25cb}',
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Annotation {
    pub kind: AnnotationKind,
    pub start: usize,
    pub end: usize,
    pub text: Vec<u16>,
    pub ruby_mode: RubyMode,
    pub scale: f32,
    pub mark: EmphasisMark,
    pub jidori_em: f32,
}

impl Annotation {
    fn new(kind: AnnotationKind, start: usize, end: usize) -> Self {
        Self { kind, start, end, text: Vec::new(), ruby_mode: RubyMode::Group, scale: 0.5, mark: EmphasisMark::Sesame, jidori_em: 0. }
    }

    pub fn ruby(start: usize, end: usize, text: Vec<u16>, scale: f32) -> Self {
        Self { text, scale, ..Self::new(AnnotationKind::Ruby, start, end) }
    }

    pub fn tate_chu_yoko(start: usize, end: usize) -> Self {
        Self::new(AnnotationKind::TateChuYoko, start, end)
    }

    pub fn emphasis(start: usize, end: usize, mark: EmphasisMark, scale: f32) -> Self {
        Self { mark, scale, ..Self::new(AnnotationKind::Emphasis, start, end) }
    }

    pub fn warichu(start: usize, end: usize, text: Vec<u16>, scale: f32) -> Self {
        Self { text, scale, ..Self::new(AnnotationKind::Warichu, start, end) }
    }

    pub fn jidori(start: usize, end: usize, em: f32) -> Self {
        Self { jidori_em: em, ..Self::new(AnnotationKind::Jidori, start, end) }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Cluster {
    pub glyph_start: usize,
    pub glyph_count: usize,
    pub char_start: usize,
    pub char_end: usize,
    pub origin: f32,
    pub advance: f32,
    pub class: CharClass,
    pub upright: bool,
}

#[derive(Clone, Debug, Default)]
pub struct Shaped {
    pub source: Vec<u16>,
    pub glyphs: Vec<Glyph>,
    pub clusters: Vec<Cluster>,
    pub advance: f32,
    pub extent_left: f32,
    pub extent_right: f32,
}

/// VerticalShaper::shape: upright runs TTB, sideways runs LTR rotated.
pub fn shape(fonts: &Fonts, text: &[u16], style: &TextStyle, orientation: Orientation) -> Result<Shaped> {
    let mut out = Shaped::default();
    let Some(collection) = &style.collection else { return Ok(out) };
    if text.is_empty() {
        return Ok(out);
    }
    out.source = text.to_vec();
    let size = style.font_size;
    let letter = style.letter_spacing * size;
    let mut orient = vec![true; text.len()];
    match orientation {
        Orientation::Upright => {}
        Orientation::Sideways => orient.fill(false),
        Orientation::Mixed => {
            let mut i = 0;
            while i < text.len() {
                let (cp, n) = code_point(text, i);
                orient[i..i + n].fill(is_upright(cp));
                i += n;
            }
        }
    }
    let (mut pen, mut min_u, mut max_u, mut have) = (0f32, 0f32, 0f32, false);
    for run in fonts.itemize(collection, text, style.weight, style.italic) {
        let mut seg = run.start;
        while seg < run.end {
            let upright = orient[seg];
            let mut end = seg + 1;
            while end < run.end && orient[end] == upright {
                end += 1;
            }
            let face = run.font.face.clone();
            let mut s = String::new();
            let mut map = Vec::new();
            let mut i = seg;
            while i < end {
                let (cp, n) = code_point(text, i);
                let ch = char::from_u32(cp).unwrap_or('\u{fffd}');
                (0..ch.len_utf8()).for_each(|_| map.push(i));
                s.push(ch);
                i += n;
            }
            map.push(end);
            let glyphs = fonts.lib.shape(&ShapeRequest {
                font: face.alias.clone(),
                size,
                text: s,
                direction: if upright { ShapeDirection::TopToBottom } else { ShapeDirection::LeftToRight },
                variations: face.variations.clone(),
                features: Vec::new(),
            })?;
            let (mut baseline_u, mut ascent, mut descent) = (0., 0., 0.);
            if !upright {
                let e = fonts.extent(&face.alias, size)?;
                ascent = -e.ascent;
                descent = e.descent;
                baseline_u = (descent - ascent) * 0.5;
            }
            let ci = |c: u32| map[(c as usize).min(map.len() - 1)];
            let mut k = 0;
            while k < glyphs.len() {
                let mut j = k;
                while j + 1 < glyphs.len() && glyphs[j + 1].cluster == glyphs[k].cluster {
                    j += 1;
                }
                let char_start = ci(glyphs[k].cluster);
                let char_end = if j + 1 < glyphs.len() { ci(glyphs[j + 1].cluster) } else { end };
                let mut cl = Cluster { glyph_start: out.glyphs.len(), glyph_count: 0, char_start, char_end, origin: pen, advance: 0., class: char_class(code_point(text, char_start).0), upright };
                for g in &glyphs[k..=j] {
                    let (x, y, adv, rot) = if upright {
                        (g.x_offset, pen - g.y_offset, -g.y_advance, 0.)
                    } else {
                        (g.y_offset + baseline_u, pen + g.x_offset, g.x_advance, SIDEWAYS_ROTATION)
                    };
                    cl.advance += adv;
                    out.glyphs.push(Glyph {
                        id: g.glyph_id,
                        face: face.clone(),
                        x,
                        y,
                        advance: adv,
                        char_index: ci(g.cluster),
                        fake_bold: run.font.fake_bold,
                        fake_italic: run.font.fake_italic,
                        rotation: rot,
                        scale_x: 1.,
                        scale_y: 1.,
                        font_size: 0.,
                        width_axis: None,
                    });
                    pen += adv;
                }
                if letter != 0. {
                    if let Some(g) = out.glyphs.last_mut() {
                        g.advance += letter;
                    }
                    pen += letter;
                }
                cl.glyph_count = out.glyphs.len() - cl.glyph_start;
                out.clusters.push(cl);
                k = j + 1;
            }
            if upright {
                min_u = min_u.min(-size * 0.5);
                max_u = max_u.max(size * 0.5);
            } else {
                min_u = min_u.min(baseline_u - descent);
                max_u = max_u.max(baseline_u + ascent);
            }
            have = true;
            seg = end;
        }
    }
    out.advance = pen;
    if have {
        (out.extent_left, out.extent_right) = (min_u, max_u);
    }
    Ok(out)
}

pub const INFINITE_PENALTY: f32 = 10000.;
pub const FORCED_BREAK: f32 = -10000.;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ItemKind {
    Box,
    Glue,
    Penalty,
}

#[derive(Clone, Debug)]
pub struct Item {
    pub kind: ItemKind,
    pub width: f32,
    pub natural: f32,
    pub stretch: f32,
    pub shrink: f32,
    pub penalty: f32,
    pub glyph_offset: f32,
    pub cluster: Option<usize>,
    pub char_index: usize,
    pub glyphs: Vec<Glyph>,
    pub own_glyphs: bool,
    pub extent_left: f32,
    pub extent_right: f32,
}

impl Item {
    fn blank(kind: ItemKind, ci: usize) -> Self {
        Self { kind, width: 0., natural: 0., stretch: 0., shrink: 0., penalty: 0., glyph_offset: 0., cluster: None, char_index: ci, glyphs: Vec::new(), own_glyphs: false, extent_left: 0., extent_right: 0. }
    }

    fn glue(natural: f32, stretch: f32, shrink: f32, ci: usize) -> Self {
        Self { natural, stretch, shrink, ..Self::blank(ItemKind::Glue, ci) }
    }

    fn penalty(cost: f32, width: f32, ci: usize) -> Self {
        Self { penalty: cost, width, ..Self::blank(ItemKind::Penalty, ci) }
    }

    fn forced(&self) -> bool {
        self.kind == ItemKind::Penalty && self.penalty <= FORCED_BREAK
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SpacingOptions {
    pub punctuation_spacing: bool,
    pub hanging_punctuation: bool,
    pub latin_gap: bool,
    pub letter_spacing: f32,
}

impl Default for SpacingOptions {
    fn default() -> Self {
        Self { punctuation_spacing: true, hanging_punctuation: false, latin_gap: true, letter_spacing: 0. }
    }
}

fn can_break_between(b: CharClass, a: CharClass) -> bool {
    !(line_end_prohibited(b)
        || line_start_prohibited(a)
        || (b == C::Inseparable && a == C::Inseparable)
        || (western(b) && western(a))
        || (b == C::PrefixAbbr && western(a))
        || (western(b) && a == C::PostfixAbbr))
}

fn body_offset(cls: CharClass, advance: f32, body: f32) -> f32 {
    let slack = advance - body;
    if slack <= 0. {
        return 0.;
    }
    match cls {
        C::OpenBracket => -slack,
        C::MiddleDot => -slack * 0.5,
        _ => 0.,
    }
}

fn ruby_can_overhang(c: CharClass) -> bool {
    japanese(c) && !half_width_punct(c) && !matches!(c, C::Dividing | C::IdeographicSpace | C::Inseparable)
}

#[derive(Default)]
struct RubyResult {
    glyphs: Vec<Glyph>,
    end_gap: f32,
    inner_gap: f32,
    extent_right: f32,
}

#[allow(clippy::too_many_arguments)]
fn layout_ruby(fonts: &Fonts, text: &[u16], style: &TextStyle, size: f32, parent_width: f32, parents: usize, hang: (bool, bool)) -> Result<Option<RubyResult>> {
    if text.is_empty() || parents == 0 {
        return Ok(None);
    }
    let rs = TextStyle { font_size: size, letter_spacing: 0., ..style.clone() };
    let shaped = shape(fonts, text, &rs, Orientation::Mixed)?;
    if shaped.clusters.is_empty() {
        return Ok(None);
    }
    let n = shaped.clusters.len();
    let u_shift = style.font_size * 0.5 + size * 0.5;
    let mut out = RubyResult { extent_right: style.font_size * 0.5 + size, ..Default::default() };
    let len = shaped.advance;
    let vs: Vec<f32> = if len <= parent_width {
        let gap = (parent_width - len) / n as f32;
        shaped.clusters.iter().enumerate().map(|(i, c)| gap * 0.5 + c.origin + gap * i as f32).collect()
    } else {
        let over = len - parent_width;
        let before = if hang.0 { (over * 0.5).min(size) } else { 0. };
        let after = if hang.1 { (over * 0.5).min(size) } else { 0. };
        let rest = (over - before - after).max(0.);
        if rest > 0. {
            let unit = rest / (2. * parents as f32);
            out.end_gap = unit;
            out.inner_gap = unit * 2.;
        }
        shaped.clusters.iter().map(|c| -before + c.origin).collect()
    };
    for (c, v) in shaped.clusters.iter().zip(vs) {
        let delta = v - c.origin;
        for g in &shaped.glyphs[c.glyph_start..c.glyph_start + c.glyph_count] {
            let mut g = g.clone();
            g.x += u_shift;
            g.y += delta;
            g.font_size = size;
            out.glyphs.push(g);
        }
    }
    Ok(Some(out))
}

struct Composite {
    glyphs: Vec<Glyph>,
    width: f32,
}

fn layout_tcy(fonts: &Fonts, sub: &[u16], style: &TextStyle) -> Result<Option<Composite>> {
    if sub.is_empty() {
        return Ok(None);
    }
    let l = fonts.layout(sub, style)?;
    if l.glyphs.is_empty() {
        return Ok(None);
    }
    let em = style.font_size;
    let scale = if l.width > em && l.width > 0. { em / l.width } else { 1. };
    let base_v = em * 0.5 - (l.ascent + l.descent) * 0.5 * scale;
    let glyphs = l
        .glyphs
        .iter()
        .map(|s| {
            let mut g = s.clone();
            g.x = (s.x - l.width * 0.5) * scale;
            g.y = base_v + s.y * scale;
            g.advance = s.advance * scale;
            g.scale_x = scale;
            g.font_size = em;
            g
        })
        .collect();
    Ok(Some(Composite { glyphs, width: em }))
}

fn layout_warichu(fonts: &Fonts, content: &[u16], style: &TextStyle, scale: f32, opts: &SpacingOptions) -> Result<Option<Composite>> {
    if content.is_empty() {
        return Ok(None);
    }
    let cs = TextStyle { font_size: style.font_size * scale, ..style.clone() };
    let shaped = shape(fonts, content, &cs, Orientation::Mixed)?;
    if shaped.clusters.is_empty() {
        return Ok(None);
    }
    let co = SpacingOptions { hanging_punctuation: false, letter_spacing: 0., ..*opts };
    let items = build_items(fonts, &shaped, &cs, &[], &co)?;
    let total: f32 = items.iter().map(|i| match i.kind {
        ItemKind::Box => i.width,
        ItemKind::Glue => i.natural,
        ItemKind::Penalty => 0.,
    }).sum();
    let bo = BreakOptions { strategy: BreakStrategy::Greedy, justify: false, ..BreakOptions::default() };
    let mut target = cs.font_size.max(total * 0.5);
    let mut breaks = Vec::new();
    for _ in 0..32 {
        breaks = break_lines(&items, target, &bo);
        if breaks.len() <= 2 {
            break;
        }
        target *= 1.08;
    }
    if breaks.is_empty() {
        return Ok(None);
    }
    let quarter = cs.font_size * 0.5;
    let mut out = Composite { glyphs: Vec::new(), width: 0. };
    for (li, br) in breaks.iter().take(2).enumerate() {
        let u = if li == 0 { quarter } else { -quarter };
        let mut v = 0.;
        for item in &items[br.start..br.end] {
            match item.kind {
                ItemKind::Glue => {
                    v += item.natural;
                    continue;
                }
                ItemKind::Penalty => continue,
                ItemKind::Box => {}
            }
            if item.own_glyphs {
                for g in &item.glyphs {
                    let mut g = g.clone();
                    g.x += u;
                    g.y += v;
                    out.glyphs.push(g);
                }
            } else if let Some(ci) = item.cluster {
                let c = shaped.clusters[ci];
                let delta = v + item.glyph_offset - c.origin;
                for g in &shaped.glyphs[c.glyph_start..c.glyph_start + c.glyph_count] {
                    let mut g = g.clone();
                    g.x += u;
                    g.y += delta;
                    g.font_size = cs.font_size;
                    out.glyphs.push(g);
                }
            }
            v += item.width;
        }
        out.width = out.width.max(br.natural);
    }
    Ok((!out.glyphs.is_empty()).then_some(out))
}

fn layout_emphasis(fonts: &Fonts, mark: EmphasisMark, style: &TextStyle, size: f32, parent: f32, out: &mut Vec<Glyph>) -> Result<bool> {
    let text: Vec<u16> = mark.code_point().to_string().encode_utf16().collect();
    let ms = TextStyle { font_size: size, letter_spacing: 0., ..style.clone() };
    let shaped = shape(fonts, &text, &ms, Orientation::Upright)?;
    if shaped.glyphs.is_empty() {
        return Ok(false);
    }
    let u = style.font_size * 0.5 + size * 0.5;
    let v = (parent - shaped.advance) * 0.5;
    for g in shaped.glyphs {
        let mut g = g;
        g.x += u;
        g.y += v;
        g.font_size = size;
        out.push(g);
    }
    Ok(true)
}

/// buildLineItems.
pub fn build_items(fonts: &Fonts, shaped: &Shaped, style: &TextStyle, annotations: &[Annotation], opts: &SpacingOptions) -> Result<Vec<Item>> {
    let mut items = Vec::new();
    let n = shaped.clusters.len();
    if n == 0 {
        return Ok(items);
    }
    let em = style.font_size;
    let letter = opts.letter_spacing * em;
    let resolved: Vec<(&Annotation, usize, usize)> = annotations
        .iter()
        .filter(|a| a.end > a.start)
        .filter_map(|a| {
            let hits: Vec<usize> = (0..n).filter(|&ci| (a.start..a.end).contains(&shaped.clusters[ci].char_start)).collect();
            Some((a, *hits.first()?, hits.last()? + 1))
        })
        .collect();
    let mut composite: Vec<Option<usize>> = vec![None; n];
    let mut skipped = vec![false; n];
    let mut no_break = vec![false; n];
    let mut bodies = vec![0f32; n];
    let mut gap_before = vec![0f32; n + 1];
    let mut attached: Vec<Vec<Glyph>> = vec![Vec::new(); n];
    let mut extent_right = vec![0f32; n];
    let mut composites: Vec<Option<Composite>> = (0..resolved.len()).map(|_| None).collect();
    for (ri, &(a, cs, ce)) in resolved.iter().enumerate() {
        if !matches!(a.kind, AnnotationKind::TateChuYoko | AnnotationKind::Warichu) {
            continue;
        }
        let (s, e) = (shaped.clusters[cs].char_start, shaped.clusters[ce - 1].char_end);
        let sub = &shaped.source[s..e];
        composites[ri] = if a.kind == AnnotationKind::TateChuYoko {
            layout_tcy(fonts, sub, style)?
        } else {
            layout_warichu(fonts, if a.text.is_empty() { sub } else { &a.text }, style, a.scale, opts)?
        };
        if composites[ri].is_none() {
            continue;
        }
        composite[cs] = Some(ri);
        skipped[cs + 1..ce].fill(true);
    }
    for ci in 0..n {
        if skipped[ci] {
            continue;
        }
        if let Some(ri) = composite[ci] {
            bodies[ci] = composites[ri].as_ref().map_or(0., |c| c.width);
            continue;
        }
        let c = &shaped.clusters[ci];
        let mut body_em = if opts.punctuation_spacing { body_width(c.class) } else { 0. };
        if !opts.punctuation_spacing && japanese(c.class) {
            body_em = 1.;
        }
        let mut w = if body_em > 0. { body_em * em } else { c.advance };
        if body_em > 0. && c.advance > 0. {
            w = w.min(c.advance);
        }
        bodies[ci] = w;
    }
    for &(a, cs, ce) in &resolved {
        let parents: Vec<usize> = (cs..ce).filter(|&k| !skipped[k]).collect();
        if parents.is_empty() {
            continue;
        }
        let pw: f32 = parents.iter().map(|&k| bodies[k]).sum();
        let pc = parents.len();
        match a.kind {
            AnnotationKind::Ruby => {
                let size = em * a.scale;
                let parts: Vec<&[u16]> = a.text.split(|&c| c == u16::from(b'|')).collect();
                if a.ruby_mode == RubyMode::Mono && parts.len() == pc {
                    for (pi, &k) in parents.iter().enumerate() {
                        let Some(rr) = layout_ruby(fonts, parts[pi], style, size, bodies[k], 1, (false, false))? else { continue };
                        attached[k].extend(rr.glyphs);
                        extent_right[k] = extent_right[k].max(rr.extent_right);
                        if rr.end_gap > 0. {
                            gap_before[k] += rr.end_gap;
                            gap_before[k + 1] += rr.end_gap;
                        }
                    }
                } else {
                    let hb = cs > 0 && ruby_can_overhang(shaped.clusters[cs - 1].class);
                    let ha = ce < n && ruby_can_overhang(shaped.clusters[ce].class);
                    let Some(rr) = layout_ruby(fonts, &a.text, style, size, pw, pc, (hb, ha))? else { continue };
                    let head = parents[0];
                    attached[head].extend(rr.glyphs);
                    extent_right[head] = extent_right[head].max(rr.extent_right);
                    if rr.end_gap > 0. {
                        gap_before[cs] += rr.end_gap;
                        gap_before[ce] += rr.end_gap;
                    }
                    if rr.inner_gap > 0. {
                        parents[1..].iter().for_each(|&p| gap_before[p] += rr.inner_gap);
                    }
                    no_break[cs + 1..ce].fill(true);
                }
            }
            AnnotationKind::Emphasis => {
                let size = em * a.scale;
                for &k in &parents {
                    if layout_emphasis(fonts, a.mark, style, size, bodies[k], &mut attached[k])? {
                        extent_right[k] = extent_right[k].max(em * 0.5 + size);
                    }
                }
            }
            AnnotationKind::Jidori => {
                let extra = a.jidori_em * em - pw;
                if extra <= 0. {
                    continue;
                }
                if pc == 1 {
                    gap_before[cs] += extra * 0.5;
                    gap_before[ce] += extra * 0.5;
                } else {
                    let gap = extra / (pc - 1) as f32;
                    parents[1..].iter().for_each(|&p| gap_before[p] += gap);
                }
                no_break[cs + 1..ce].fill(true);
            }
            AnnotationKind::TateChuYoko | AnnotationKind::Warichu => {}
        }
    }
    let (mut prev_box, mut prev_class, mut prev_width) = (false, C::Unknown, 0f32);
    for ci in 0..n {
        if skipped[ci] {
            continue;
        }
        let c = shaped.clusters[ci];
        let comp = composite[ci];
        if c.class == C::Space && comp.is_none() {
            let w = c.advance;
            items.push(Item::glue(w, w * 0.5, w / 3., c.char_start));
            prev_box = false;
            prev_class = c.class;
            continue;
        }
        let sc = if comp.is_some() { C::Ideographic } else { c.class };
        let bw = bodies[ci];
        if prev_box {
            let latin = (japanese(prev_class) && western(sc)) || (western(prev_class) && japanese(sc));
            let mut spec = spacing(prev_class, sc);
            if if latin { !opts.latin_gap } else { !opts.punctuation_spacing } {
                spec = NONE;
            }
            let natural = spec.natural * em + letter + gap_before[ci];
            let (stretch, shrink) = (spec.stretch * em, spec.shrink * em);
            let breakable = can_break_between(prev_class, sc) && !no_break[ci];
            if breakable && opts.hanging_punctuation && hangable(prev_class) {
                items.push(Item::penalty(0., -prev_width, c.char_start));
            } else if !breakable {
                items.push(Item::penalty(INFINITE_PENALTY, 0., c.char_start));
            }
            if breakable || natural != 0. || stretch != 0. || shrink != 0. {
                items.push(Item::glue(natural, stretch, shrink, c.char_start));
            }
        }
        let mut b = Item { width: bw, cluster: Some(ci), ..Item::blank(ItemKind::Box, c.char_start) };
        match comp {
            Some(ri) => {
                b.glyphs = composites[ri].take().map(|c| c.glyphs).unwrap_or_default();
                b.own_glyphs = true;
            }
            None => b.glyph_offset = body_offset(c.class, c.advance, bw),
        }
        if !attached[ci].is_empty() {
            b.glyphs.append(&mut attached[ci]);
            b.extent_right = extent_right[ci];
        }
        b.glyphs.iter_mut().for_each(|g| g.char_index = c.char_start);
        items.push(b);
        prev_box = true;
        prev_class = sc;
        prev_width = bw;
    }
    let tail = shaped.clusters[n - 1].char_end;
    items.push(Item::penalty(INFINITE_PENALTY, 0., tail));
    items.push(Item::glue(0., 1e6, 0., tail));
    items.push(Item::penalty(FORCED_BREAK, 0., tail));
    Ok(items)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum BreakStrategy {
    #[default]
    Greedy,
    KnuthPlass,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BreakOptions {
    pub strategy: BreakStrategy,
    pub justify: bool,
    pub tolerance: f32,
    pub line_penalty: f32,
}

impl Default for BreakOptions {
    fn default() -> Self {
        Self { strategy: BreakStrategy::Greedy, justify: true, tolerance: 3., line_penalty: 10. }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct BreakLine {
    pub start: usize,
    pub end: usize,
    pub ratio: f32,
    pub natural: f32,
    pub width: f32,
}

fn legal(items: &[Item], i: usize) -> bool {
    match items[i].kind {
        ItemKind::Penalty => items[i].penalty < INFINITE_PENALTY,
        ItemKind::Glue => i > 0 && items[i - 1].kind == ItemKind::Box,
        ItemKind::Box => false,
    }
}

fn next_start(items: &[Item], b: usize) -> usize {
    let mut i = if items[b].kind == ItemKind::Penalty { b + 1 } else { b };
    while i < items.len() && items[i].kind != ItemKind::Box {
        i += 1;
    }
    i
}

struct Prefix {
    w: Vec<f32>,
    st: Vec<f32>,
    sh: Vec<f32>,
}

impl Prefix {
    fn new(items: &[Item]) -> Self {
        let mut p = Prefix { w: vec![0.], st: vec![0.], sh: vec![0.] };
        for it in items {
            let (w, st, sh) = match it.kind {
                ItemKind::Box => (it.width, 0., 0.),
                ItemKind::Glue => (it.natural, it.stretch, it.shrink),
                ItemKind::Penalty => (0., 0., 0.),
            };
            p.w.push(p.w.last().copied().unwrap_or(0.) + w);
            p.st.push(p.st.last().copied().unwrap_or(0.) + st);
            p.sh.push(p.sh.last().copied().unwrap_or(0.) + sh);
        }
        p
    }

    fn line(&self, items: &[Item], s: usize, b: usize) -> f32 {
        let mut w = self.w[b] - self.w[s];
        if items[b].kind == ItemKind::Penalty {
            w += items[b].width;
        }
        w
    }
}

fn ratio(natural: f32, stretch: f32, shrink: f32, target: f32) -> f32 {
    let d = target - natural;
    if d.abs() < 1e-4 {
        0.
    } else if d > 0. {
        if stretch > 0. { d / stretch } else { f32::INFINITY }
    } else if shrink > 0. {
        d / shrink
    } else {
        f32::NEG_INFINITY
    }
}

fn badness(r: f32) -> f32 {
    if r.is_finite() { 100. * r.abs().powi(3) } else { 10000. }
}

fn finish(items: &[Item], p: &Prefix, s: usize, b: usize, r: f32) -> BreakLine {
    let natural = p.line(items, s, b);
    let (st, sh) = (p.st[b] - p.st[s], p.sh[b] - p.sh[s]);
    BreakLine { start: s, end: b, ratio: r, natural, width: natural + if r >= 0. { r * st } else { r * sh } }
}

fn greedy(items: &[Item], p: &Prefix, len: f32, o: &BreakOptions) -> Vec<BreakLine> {
    let n = items.len();
    let mut lines = Vec::new();
    let mut start = (0..n).find(|&i| items[i].kind == ItemKind::Box).unwrap_or(n);
    while start < n {
        let (mut chosen, mut forced) = (n, false);
        for i in start + 1..n {
            if !legal(items, i) {
                continue;
            }
            let w = p.line(items, start, i);
            let sh = p.sh[i] - p.sh[start];
            if w - sh <= len {
                chosen = i;
                if items[i].forced() {
                    forced = true;
                    break;
                }
            } else {
                if chosen == n {
                    chosen = i;
                    forced = items[i].forced();
                }
                break;
            }
        }
        if chosen == n {
            chosen = n - 1;
            forced = true;
        }
        let mut r = 0.;
        if o.justify {
            let natural = p.line(items, start, chosen);
            r = ratio(natural, p.st[chosen] - p.st[start], p.sh[chosen] - p.sh[start], len);
            r = if r.is_finite() { r.clamp(-1., 1.) } else { 0. };
        }
        lines.push(finish(items, p, start, chosen, r));
        if forced && chosen >= n - 1 {
            break;
        }
        let next = next_start(items, chosen);
        if next <= start {
            break;
        }
        start = next;
    }
    lines
}

struct Node {
    position: usize,
    break_at: usize,
    demerits: f32,
    previous: Option<usize>,
    ratio: f32,
}

fn knuth_plass(items: &[Item], p: &Prefix, len: f32, o: &BreakOptions) -> Vec<BreakLine> {
    let n = items.len();
    let start = (0..n).find(|&i| items[i].kind == ItemKind::Box).unwrap_or(n);
    let mut nodes = vec![Node { position: start, break_at: start, demerits: 0., previous: None, ratio: 0. }];
    let mut active = vec![0usize];
    let mut last = None;
    for b in start..n {
        if !legal(items, b) {
            continue;
        }
        let (mut best, mut best_d, mut best_r) = (None, f32::INFINITY, 0.);
        let mut still = Vec::with_capacity(active.len());
        for &ai in &active {
            let a = &nodes[ai];
            if b <= a.position {
                still.push(ai);
                continue;
            }
            let w = p.line(items, a.position, b);
            let r = ratio(w, p.st[b] - p.st[a.position], p.sh[b] - p.sh[a.position], len);
            let too_long = r < -1.;
            let forced = items[b].forced();
            if !too_long && (forced || (r.is_finite() && r <= o.tolerance)) {
                let mut d = (o.line_penalty + badness(r)).powi(2);
                if items[b].kind == ItemKind::Penalty && !forced {
                    let pe = items[b].penalty;
                    d += if pe >= 0. { pe * pe } else { -(pe * pe) };
                }
                let total = a.demerits + d;
                if total < best_d {
                    best_d = total;
                    best = Some(ai);
                    best_r = r.clamp(-1., 1.);
                }
            }
            if !too_long {
                still.push(ai);
            }
        }
        if let Some(bn) = best {
            nodes.push(Node { position: next_start(items, b), break_at: b, demerits: best_d, previous: Some(bn), ratio: best_r });
            if items[b].forced() {
                last = Some(nodes.len() - 1);
            }
            still.push(nodes.len() - 1);
        }
        active = still;
        if active.is_empty() {
            return greedy(items, p, len, o);
        }
    }
    let Some(mut i) = last else { return greedy(items, p, len, o) };
    let mut lines = Vec::new();
    while let Some(prev) = nodes[i].previous {
        let node = &nodes[i];
        lines.push(finish(items, p, nodes[prev].position, node.break_at, if o.justify { node.ratio } else { 0. }));
        if prev == 0 {
            break;
        }
        i = prev;
    }
    lines.reverse();
    lines
}

pub fn break_lines(items: &[Item], len: f32, o: &BreakOptions) -> Vec<BreakLine> {
    if items.is_empty() || len <= 0. {
        return Vec::new();
    }
    let p = Prefix::new(items);
    match o.strategy {
        BreakStrategy::KnuthPlass => knuth_plass(items, &p, len, o),
        BreakStrategy::Greedy => greedy(items, &p, len, o),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum VerticalMode {
    #[default]
    Rl,
    Lr,
}

#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub struct Options {
    pub mode: VerticalMode,
    pub orientation: Orientation,
    pub spacing: SpacingOptions,
    pub strategy: BreakStrategy,
    pub justify_off: bool,
    pub line_gap: f32,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct BoxSpan {
    pub char_start: usize,
    pub v: f32,
    pub length: f32,
}

#[derive(Clone, Debug, Default)]
pub struct Line {
    pub glyphs: Vec<Glyph>,
    pub length: f32,
    pub natural_length: f32,
    pub extent_left: f32,
    pub extent_right: f32,
    pub char_start: usize,
    pub char_end: usize,
    pub hanging: bool,
    pub hang_width: f32,
    pub boxes: Vec<BoxSpan>,
}

/// VerticalParagraphLayout.
#[derive(Clone, Debug, Default)]
pub struct VerticalParagraph {
    pub text: Vec<u16>,
    pub style: TextStyle,
    pub options: Options,
    pub lines: Vec<Line>,
    pub line_length: f32,
    advance: f32,
    pub max_line_length: f32,
}

impl VerticalParagraph {
    pub fn line_advance(&self) -> f32 {
        self.advance
    }

    pub fn layout(&mut self, fonts: &Fonts, text: &[u16], annotations: &[Annotation], style: &TextStyle, line_length: f32, opts: &Options) -> Result<()> {
        self.text = text.to_vec();
        self.style = style.clone();
        self.options = *opts;
        self.line_length = line_length;
        self.advance = style.font_size + opts.line_gap;
        self.lines.clear();
        self.max_line_length = 0.;
        if text.is_empty() || style.collection.is_none() || line_length <= 0. {
            return Ok(());
        }
        let mut pos = 0;
        loop {
            let nl = text[pos..].iter().position(|&c| c == 0x0a).map(|i| pos + i);
            let end = nl.unwrap_or(text.len());
            let trimmed = if end > pos && text[end - 1] == 0x0d { end - 1 } else { end };
            self.paragraph(fonts, pos, trimmed, annotations)?;
            match nl {
                Some(n) => pos = n + 1,
                None => break,
            }
        }
        self.max_line_length = self.lines.iter().map(|l| l.length).fold(0., f32::max);
        Ok(())
    }

    fn paragraph(&mut self, fonts: &Fonts, off: usize, end: usize, annotations: &[Annotation]) -> Result<()> {
        let half = self.style.font_size * 0.5;
        if off == end {
            self.lines.push(Line { char_start: off, char_end: off, extent_left: -half, extent_right: half, ..Default::default() });
            return Ok(());
        }
        let para = self.text[off..end].to_vec();
        let shaped = shape(fonts, &para, &self.style, self.options.orientation)?;
        if shaped.clusters.is_empty() {
            return Ok(());
        }
        let mut spacing = self.options.spacing;
        if spacing.letter_spacing == 0. {
            spacing.letter_spacing = self.style.letter_spacing;
        }
        let local: Vec<Annotation> = annotations
            .iter()
            .filter(|a| a.end > off && a.start < end)
            .map(|a| Annotation { start: a.start.max(off) - off, end: a.end.min(end) - off, ..a.clone() })
            .collect();
        let items = build_items(fonts, &shaped, &self.style, &local, &spacing)?;
        let bo = BreakOptions { strategy: self.options.strategy, justify: !self.options.justify_off, ..BreakOptions::default() };
        for br in break_lines(&items, self.line_length, &bo) {
            let mut line = Line { length: br.width, natural_length: br.natural, extent_left: -half, extent_right: half, ..Default::default() };
            line.char_start = off + items[br.start].char_index;
            line.char_end = line.char_start;
            if let Some(it) = items.get(br.end).filter(|i| i.kind == ItemKind::Penalty && i.width < 0.) {
                line.hanging = true;
                line.hang_width = -it.width;
            }
            let mut v = 0.;
            for item in &items[br.start..br.end] {
                match item.kind {
                    ItemKind::Glue => {
                        v += item.natural + if br.ratio >= 0. { br.ratio * item.stretch } else { br.ratio * item.shrink };
                        continue;
                    }
                    ItemKind::Penalty => continue,
                    ItemKind::Box => {}
                }
                let Some(ci) = item.cluster else { continue };
                let c = shaped.clusters[ci];
                line.boxes.push(BoxSpan { char_start: off + item.char_index, v, length: item.width });
                if !item.own_glyphs {
                    let delta = v + item.glyph_offset - c.origin;
                    for g in &shaped.glyphs[c.glyph_start..c.glyph_start + c.glyph_count] {
                        let mut g = g.clone();
                        g.y += delta;
                        g.char_index += off;
                        line.glyphs.push(g);
                    }
                    if !c.upright {
                        line.extent_left = line.extent_left.min(shaped.extent_left);
                        line.extent_right = line.extent_right.max(shaped.extent_right);
                    }
                }
                for g in &item.glyphs {
                    let mut g = g.clone();
                    g.y += v;
                    g.char_index += off;
                    line.glyphs.push(g);
                }
                if item.extent_left != 0. {
                    line.extent_left = line.extent_left.min(item.extent_left);
                }
                if item.extent_right != 0. {
                    line.extent_right = line.extent_right.max(item.extent_right);
                }
                line.char_end = off + c.char_end;
                v += item.width;
            }
            self.lines.push(line);
        }
        Ok(())
    }

    /// Column baseline x and line head y.
    pub fn line_position(&self, i: usize, origin_x: f32, origin_y: f32) -> [f32; 2] {
        let o = self.advance * i as f32;
        match self.options.mode {
            VerticalMode::Lr => [origin_x + o, origin_y],
            VerticalMode::Rl => [origin_x - o, origin_y],
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::shape::utf16;

    #[test]
    fn classes_spacing_and_orientation() {
        assert_eq!(char_class(0x3002), C::FullStop);
        assert_eq!(char_class(u32::from('ぁ')), C::SmallKana);
        assert_eq!(char_class(u32::from('漢')), C::Ideographic);
        assert_eq!(spacing(C::FullStop, C::Ideographic), HALF);
        assert_eq!(spacing(C::Ideographic, C::Western), LATIN_GAP);
        assert!(is_upright(u32::from('あ')) && !is_upright(u32::from('A')));
        assert!(!can_break_between(C::Ideographic, C::FullStop));
    }

    #[test]
    fn columns_break_with_kinsoku_and_place_ruby() {
        let f = crate::tests::fonts();
        let style = TextStyle { collection: f.collection("default"), font_size: 20., ..TextStyle::default() };
        let mut vp = VerticalParagraph::default();
        // Four ideographs per 80px column; 。 may not start a column.
        let t = utf16("漢字漢字。漢");
        vp.layout(&f, &t, &[Annotation::ruby(0, 2, utf16("かん"), 0.5)], &style, 80., &Options::default()).unwrap();
        let cols: Vec<_> = vp.lines.iter().map(|l| (l.char_start, l.char_end)).collect();
        assert_eq!(cols, [(0, 3), (3, 6)]);
        let ruby: Vec<_> = vp.lines[0].glyphs.iter().filter(|g| g.font_size == 10.).map(|g| (g.x, g.char_index)).collect();
        assert_eq!(ruby, [(15., 0), (15., 0)]);
        assert_eq!(vp.line_position(1, 100., 0.), [80., 0.]);
    }
}
