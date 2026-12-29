// SPDX-License-Identifier: MPL-2.0
// Behaviour reference: minikin (wamsoft fork 1b608f3) font itemisation and
// run layout, and wamsoft/richtext f5264691 TextLayout.
//! Text is UTF-16 so that character indices match the script API. Shaping
//! itself is the engine font library's OpenType shaper.
use crate::font::{Bidi, Collection, Extent, Face, Faked, Fonts, TextStyle};
use anyhow::Result;
use crysirror_core::service::{ShapeDirection, ShapeRequest};
use std::sync::Arc;
use unicode_script::{Script, UnicodeScript};

/// A positioned glyph (GlyphInfo). `x`/`y` are the pen origin, y down.
#[derive(Clone, Debug)]
pub struct Glyph {
    pub id: u32,
    pub face: Arc<Face>,
    pub x: f32,
    pub y: f32,
    pub advance: f32,
    /// UTF-16 index in the laid-out text.
    pub char_index: usize,
    pub fake_bold: bool,
    pub fake_italic: bool,
    /// Radians, counter-clockwise in y-up terms.
    pub rotation: f32,
    pub scale_x: f32,
    pub scale_y: f32,
    /// Per-glyph size (ruby, annotations); 0 uses the style size.
    pub font_size: f32,
    /// `wdth` coordinate applied while shaping, if any.
    pub width_axis: Option<f32>,
}

impl Glyph {
    pub fn variations(&self) -> Vec<([u8; 4], f32)> {
        let mut v = self.face.variations.clone();
        if let Some(w) = self.width_axis {
            v.push((*b"wdth", w));
        }
        v
    }
}

pub fn utf16(s: &str) -> Vec<u16> {
    s.encode_utf16().collect()
}

pub(crate) fn code_point(text: &[u16], i: usize) -> (u32, usize) {
    let c = u32::from(text[i]);
    if (0xd800..0xdc00).contains(&c) && i + 1 < text.len() && (0xdc00..0xe000).contains(&u32::from(text[i + 1])) {
        return (0x10000 + ((c - 0xd800) << 10) + (u32::from(text[i + 1]) - 0xdc00), 2);
    }
    if (0xd800..0xe000).contains(&c) {
        return (0xfffd, 1);
    }
    (c, 1)
}

fn is_variation_selector(c: u32) -> bool {
    (0xfe00..=0xfe0f).contains(&c) || (0xe0100..=0xe01ef).contains(&c)
}

fn needs_no_support(c: u32) -> bool {
    c == 0xad
        || c == 0x34f
        || c == 0x61c
        || (0x200c..=0x200f).contains(&c)
        || (0x202a..=0x202e).contains(&c)
        || (0x2066..=0x2069).contains(&c)
        || c == 0xfeff
        || is_variation_selector(c)
}

fn sticky(c: u32) -> bool {
    matches!(c, 0x21 | 0x2c | 0x2d | 0x2e | 0x3a | 0x3b | 0x3f | 0xa0 | 0x2010 | 0x2011 | 0x202f | 0x2640 | 0x2642 | 0x2695)
}

pub(crate) fn is_combining(c: u32) -> bool {
    use unicode_properties::{GeneralCategoryGroup, UnicodeGeneralCategory};
    char::from_u32(c).is_some_and(|c| c.general_category_group() == GeneralCategoryGroup::Mark)
}

/// A font run of the itemized text.
pub struct FontRun {
    pub start: usize,
    pub end: usize,
    pub font: Faked,
}

impl Fonts {
    fn family_covers(&self, c: &crate::font::Family, ch: u32) -> bool {
        let Some(ch) = char::from_u32(ch) else { return false };
        c.0.first().is_some_and(|f| self.covers(&f.alias, ch))
    }

    /// getFamilyForChar: the first family wins when it covers the
    /// character, else the first covering family, else family 0. Locale and
    /// emoji-presentation scores of the original are not distinguished.
    fn family_for(&self, c: &Collection, ch: u32) -> usize {
        c.0.iter().position(|f| self.family_covers(f, ch)).unwrap_or(0)
    }

    /// FontCollection::itemize over UTF-16 text.
    pub fn itemize(&self, c: &Collection, text: &[u16], weight: u16, italic: bool) -> Vec<FontRun> {
        let mut out: Vec<FontRun> = Vec::new();
        let mut last: Option<usize> = None;
        let mut prev = 0u32;
        let mut i = 0;
        while i < text.len() {
            let (ch, n) = code_point(text, i);
            let keep = needs_no_support(ch)
                || last.is_some_and(|f| (sticky(ch) || is_combining(ch)) && self.family_covers(&c.0[f], ch));
            if !keep {
                let fam = self.family_for(c, ch);
                if i == 0 || Some(fam) != last {
                    let mut start = i;
                    if i != 0 && is_combining(ch) && self.family_covers(&c.0[fam], prev) {
                        let len = if prev >= 0x10000 { 2 } else { 1 };
                        if let Some(run) = out.last_mut() {
                            run.end -= len;
                            if run.start == run.end {
                                out.pop();
                            }
                        }
                        start -= len;
                    }
                    if last.is_none() {
                        start = 0;
                    }
                    if let Some(font) = c.0[fam].closest(weight, italic) {
                        out.push(FontRun { start, end: start, font });
                    }
                    last = Some(fam);
                }
            }
            prev = ch;
            i += n;
            if let Some(run) = out.last_mut() {
                run.end = i;
            }
        }
        out
    }
}

/// Shaped run output; `advances` has one entry per UTF-16 unit, held by
/// the first unit of each cluster.
pub struct Shaped {
    pub glyphs: Vec<Glyph>,
    pub advances: Vec<f32>,
    pub advance: f32,
    pub extent: Extent,
}

fn letter_spacing_ok(s: Script) -> bool {
    !matches!(
        s,
        Script::Arabic | Script::Nko | Script::Psalter_Pahlavi | Script::Mandaic | Script::Mongolian | Script::Phags_Pa | Script::Devanagari | Script::Bengali | Script::Gurmukhi | Script::Modi | Script::Sharada | Script::Syloti_Nagri | Script::Tirhuta | Script::Ogham
    )
}

fn script_runs(text: &[u16], start: usize, end: usize) -> Vec<(usize, usize, Script)> {
    let mut out: Vec<(usize, usize, Script)> = Vec::new();
    let mut i = start;
    while i < end {
        let (c, n) = code_point(text, i);
        let s = char::from_u32(c).map_or(Script::Unknown, |c| c.script());
        match out.last_mut() {
            Some(r) if matches!(s, Script::Common | Script::Inherited) || r.2 == s => r.1 = i + n,
            Some(r) if matches!(r.2, Script::Common | Script::Inherited) => {
                r.1 = i + n;
                r.2 = s;
            }
            _ => out.push((i, i + n, s)),
        }
        i += n;
    }
    out
}

fn is_word_space(c: u16) -> bool {
    c == 0x20 || c == 0xa0
}

fn line_space_excluded(c: u16) -> bool {
    matches!(c, 0x0a | 0x0d | 0x2028 | 0x2029)
}

impl Fonts {
    /// Synthetic width scale and `wdth` coordinate of FontFace::GetHorizontalAdvance.
    pub fn width_of(face: &Face, font_width: f32) -> (f32, Option<f32>) {
        if font_width == 100. {
            return (1., None);
        }
        match face.width_axis {
            Some((lo, hi)) => {
                let w = font_width.clamp(lo, hi);
                (font_width / w, Some(w))
            }
            None => (font_width / 100., None),
        }
    }

    /// LayoutCore::doLayoutRun over `range` of `text` in one direction.
    pub fn shape_run(&self, text: &[u16], range: (usize, usize), style: &TextStyle, rtl: bool) -> Result<Shaped> {
        let (start, end) = range;
        let mut out = Shaped { glyphs: Vec::new(), advances: vec![0.; end - start], advance: 0., extent: Extent::default() };
        let Some(collection) = &style.collection else { return Ok(out) };
        let mut items = self.itemize(collection, &text[start..end], style.weight, style.italic);
        if rtl {
            items.reverse();
        }
        let size = style.font_size;
        let mut x = 0f32;
        let mut features = Vec::new();
        if style.letter_spacing.abs() > 0.03 {
            features.extend([(*b"liga", 0), (*b"clig", 0)]);
        }
        for run in items {
            let (rs, re) = (start + run.start, start + run.end);
            if text[rs..re].iter().any(|&c| !line_space_excluded(c)) {
                out.extent.extend(self.extent(&run.font.face.alias, size)?);
            }
            let (fake_width, wdth) = Self::width_of(&run.font.face, style.font_width);
            let sx = style.scale_x * fake_width;
            let mut variations = run.font.face.variations.clone();
            if let Some(w) = wdth {
                variations.push((*b"wdth", w));
            }
            let mut scripts = script_runs(text, rs, re);
            if rtl {
                scripts.reverse();
            }
            for (ss, se, script) in scripts {
                let spacing = if style.letter_spacing != 0. && letter_spacing_ok(script) { style.letter_spacing * size * style.scale_x } else { 0. };
                let half = spacing / 2.;
                // UTF-8 run with byte offset → UTF-16 index map.
                let mut s = String::new();
                let mut map = Vec::new();
                let mut i = ss;
                while i < se {
                    let (c, n) = code_point(text, i);
                    let ch = char::from_u32(c).unwrap_or('\u{fffd}');
                    for _ in 0..ch.len_utf8() {
                        map.push(i);
                    }
                    s.push(ch);
                    i += n;
                }
                map.push(se);
                let shaped = self.lib.shape(&ShapeRequest {
                    font: run.font.face.alias.clone(),
                    size,
                    text: s,
                    direction: if rtl { ShapeDirection::RightToLeft } else { ShapeDirection::LeftToRight },
                    variations: variations.clone(),
                    features: features.clone(),
                })?;
                let idx = |g: &crysirror_core::service::ShapedGlyph| map[(g.cluster as usize).min(map.len() - 1)] - start;
                if let Some(first) = shaped.first() {
                    out.advances[idx(first)] += half;
                    x += half;
                }
                for (k, g) in shaped.iter().enumerate() {
                    let ci = idx(g);
                    if k > 0 && shaped[k - 1].cluster != g.cluster {
                        out.advances[idx(&shaped[k - 1])] += half;
                        out.advances[ci] += half;
                        x += spacing;
                    }
                    let yoff = -g.y_offset;
                    let xoff = g.x_offset * sx + yoff * style.skew_x;
                    let mut adv = g.x_advance * sx;
                    // Layout.cpp: a single word space gains the word spacing.
                    if style.word_spacing != 0. && is_word_space(text[start + ci]) {
                        adv += style.word_spacing;
                    }
                    out.advances[ci] += adv;
                    out.glyphs.push(Glyph {
                        id: g.glyph_id,
                        face: run.font.face.clone(),
                        x: x + xoff,
                        y: yoff,
                        advance: 0.,
                        char_index: ci,
                        fake_bold: run.font.fake_bold,
                        fake_italic: run.font.fake_italic,
                        rotation: 0.,
                        scale_x: 1.,
                        scale_y: 1.,
                        font_size: 0.,
                        width_axis: wdth,
                    });
                    x += adv;
                }
                if let Some(last) = shaped.last() {
                    out.advances[idx(last)] += half;
                    x += half;
                }
            }
        }
        out.advance = x;
        Ok(out)
    }
}

/// Single-line layout result (TextLayout).
#[derive(Clone, Debug, Default)]
pub struct TextLayout {
    pub text: Vec<u16>,
    pub style: TextStyle,
    pub glyphs: Vec<Glyph>,
    pub width: f32,
    pub ascent: f32,
    pub descent: f32,
    /// left, top, right, bottom with y up (top is positive above the baseline).
    pub bounds: [f32; 4],
}

impl TextLayout {
    pub fn height(&self) -> f32 {
        -self.ascent + self.descent
    }

    /// Number of distinct character indices that produced glyphs.
    pub fn char_count(&self) -> usize {
        let mut v: Vec<usize> = self.glyphs.iter().map(|g| g.char_index).collect();
        v.sort_unstable();
        v.dedup();
        v.len()
    }
}

fn bidi_runs(text: &[u16], bidi: Bidi) -> Vec<(usize, usize, bool)> {
    use unicode_bidi::{BidiClass as B, BidiInfo, Level, bidi_class};
    match bidi {
        Bidi::ForceLtr => return vec![(0, text.len(), false)],
        Bidi::ForceRtl => return vec![(0, text.len(), true)],
        _ => {}
    }
    let s = String::from_utf16_lossy(text);
    let strong = s.chars().any(|c| matches!(bidi_class(c), B::L | B::R | B::AL));
    let level = match bidi {
        Bidi::Ltr => Some(Level::ltr()),
        Bidi::Rtl => Some(Level::rtl()),
        // DEFAULT_*: the first strong character decides, else the default.
        Bidi::DefaultRtl if !strong => Some(Level::rtl()),
        _ => None,
    };
    let rtl_chars = s.chars().any(|c| matches!(bidi_class(c), B::R | B::AL | B::AN | B::RLE | B::RLO | B::RLI));
    if !rtl_chars && level.is_none_or(|l| l.is_ltr()) {
        return vec![(0, text.len(), false)];
    }
    let info = BidiInfo::new(&s, level);
    let mut map = Vec::with_capacity(s.len() + 1);
    let mut u = 0;
    for c in s.chars() {
        for _ in 0..c.len_utf8() {
            map.push(u);
        }
        u += c.len_utf16();
    }
    map.push(u);
    let mut out = Vec::new();
    for para in &info.paragraphs {
        let (levels, runs) = info.visual_runs(para, para.range.clone());
        for r in runs {
            out.push((map[r.start], map[r.end], levels[r.start].is_rtl()));
        }
    }
    out
}

impl Fonts {
    /// TextLayout::layout: bidi visual runs, shaped and placed on one line.
    pub fn layout(&self, text: &[u16], style: &TextStyle) -> Result<TextLayout> {
        let mut out = TextLayout { text: text.to_vec(), style: style.clone(), ..Default::default() };
        if text.is_empty() || style.collection.is_none() {
            return Ok(out);
        }
        let mut x = 0.;
        let mut first_face = None;
        for (s, e, rtl) in bidi_runs(text, style.bidi) {
            let run = self.shape_run(text, (s, e), style, rtl)?;
            for mut g in run.glyphs {
                g.x += x;
                g.char_index += s;
                first_face.get_or_insert_with(|| g.face.clone());
                out.glyphs.push(g);
            }
            x += run.advance;
        }
        out.width = x;
        for i in 0..out.glyphs.len() {
            let next = out.glyphs.get(i + 1).map_or(out.width, |g| g.x);
            out.glyphs[i].advance = next - out.glyphs[i].x;
        }
        if let Some(face) = first_face {
            let e = self.extent(&face.alias, style.font_size)?;
            (out.ascent, out.descent) = (e.ascent, e.descent);
        }
        out.bounds = self.bounds(&out.glyphs, style)?;
        Ok(out)
    }

    /// Union of glyph control boxes, y up (minikin Layout::getBounds).
    pub fn bounds(&self, glyphs: &[Glyph], style: &TextStyle) -> Result<[f32; 4]> {
        let mut b: Option<[f32; 4]> = None;
        for g in glyphs {
            let size = if g.font_size > 0. { g.font_size } else { style.font_size };
            let outline = self.outline(&g.face, size, g.id, &g.variations())?;
            for c in outline.iter() {
                use crysirror_core::vector_scene::PathCommand as C;
                let pts: &[[f32; 2]] = match c {
                    C::Move { to } | C::Line { to } => std::slice::from_ref(to),
                    C::Quad { control, to } => &[*control, *to][..],
                    C::Cubic { control1, control2, to } => &[*control1, *control2, *to][..],
                    C::Close => &[],
                };
                for p in pts.to_vec() {
                    let (x, y) = (g.x + p[0], -(g.y + p[1]));
                    let r = b.get_or_insert([x, y, x, y]);
                    r[0] = r[0].min(x);
                    r[1] = r[1].max(y);
                    r[2] = r[2].max(x);
                    r[3] = r[3].min(y);
                }
            }
        }
        Ok(b.unwrap_or_default())
    }
}
