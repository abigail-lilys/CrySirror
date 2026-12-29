// SPDX-License-Identifier: MPL-2.0
// Behaviour reference: minikin (wamsoft fork 1b608f3) greedy and optimal
// line breaking without hyphenation, and wamsoft/richtext f5264691
// ParagraphLayout.
//! Multi-line layout: paragraphs split at '\n', measured per style run and
//! broken at UAX #14 opportunities.
use crate::{
    font::{Extent, Fonts, TextStyle},
    shape::TextLayout,
};
use anyhow::Result;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum HAlign {
    #[default]
    Left = 0,
    Center = 1,
    Right = 2,
    Justify = 3,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum VAlign {
    #[default]
    Top = 0,
    Middle = 1,
    Bottom = 2,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum BreakStrategy {
    Greedy = 0,
    #[default]
    HighQuality = 1,
    Balanced = 2,
}

impl HAlign {
    pub fn from_i64(v: i64) -> Self {
        match v {
            1 => Self::Center,
            2 => Self::Right,
            3 => Self::Justify,
            _ => Self::Left,
        }
    }
}

impl VAlign {
    pub fn from_i64(v: i64) -> Self {
        match v {
            1 => Self::Middle,
            2 => Self::Bottom,
            _ => Self::Top,
        }
    }
}

impl BreakStrategy {
    pub fn from_i64(v: i64) -> Self {
        match v {
            0 => Self::Greedy,
            2 => Self::Balanced,
            _ => Self::HighQuality,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub struct Line {
    pub start: usize,
    pub end: usize,
    pub width: f32,
    pub ascent: f32,
    pub descent: f32,
}

impl Line {
    pub fn height(&self) -> f32 {
        -self.ascent + self.descent
    }
}

fn is_line_end_space(c: u16) -> bool {
    c == 0x0a || c == 0x20 || c == 0x1680 || ((0x2000..=0x200a).contains(&c) && c != 0x2007) || c == 0x205f || c == 0x3000
}

fn is_word_space(c: u16) -> bool {
    c == 0x20 || c == 0xa0
}

/// Measured paragraph (minikin MeasuredText): per-unit widths and the
/// extent of every font run.
pub(crate) struct Measured {
    pub widths: Vec<f32>,
    runs: Vec<(usize, usize, Extent)>,
    /// (start, end, size * scale_x) per style run, for penalties.
    styles: Vec<(usize, usize, f32)>,
}

impl Measured {
    pub fn build(fonts: &Fonts, text: &[u16], runs: &[(usize, usize, &TextStyle)]) -> Result<Self> {
        let mut m = Measured { widths: vec![0.; text.len()], runs: Vec::new(), styles: Vec::new() };
        for &(s, e, style) in runs {
            let Some(c) = &style.collection else { continue };
            let shaped = fonts.shape_run(text, (s, e), style, style.bidi.is_rtl())?;
            m.widths[s..e].copy_from_slice(&shaped.advances);
            for item in fonts.itemize(c, &text[s..e], style.weight, style.italic) {
                let ext = fonts.extent(&item.font.face.alias, style.font_size)?;
                m.runs.push((s + item.start, s + item.end, ext));
            }
            m.styles.push((s, e, style.font_size * style.scale_x));
        }
        Ok(m)
    }

    fn extent(&self, text: &[u16], start: usize, end: usize) -> Extent {
        let mut e = Extent::default();
        for &(s, t, ext) in &self.runs {
            let (a, b) = (s.max(start), t.min(end));
            if a < b && text[a..b].iter().any(|&c| !matches!(c, 0x0a | 0x0d | 0x2028 | 0x2029)) {
                e.extend(ext);
            }
        }
        e
    }
}

/// UAX #14 break opportunities as UTF-16 offsets (always ends at len).
fn word_breaks(text: &[u16]) -> Vec<usize> {
    let s = String::from_utf16_lossy(text);
    let mut map = Vec::with_capacity(s.len() + 1);
    let mut u = 0;
    for c in s.chars() {
        for _ in 0..c.len_utf8() {
            map.push(u);
        }
        u += c.len_utf16();
    }
    map.push(u);
    let mut v: Vec<usize> = unicode_linebreak::linebreaks(&s).map(|(b, _)| map[b]).filter(|&b| b > 0).collect();
    if v.last() != Some(&text.len()) {
        v.push(text.len());
    }
    v
}

struct Breaks {
    points: Vec<(usize, f32)>,
}

fn greedy(text: &[u16], m: &Measured, limit: f32) -> Breaks {
    let breaks = word_breaks(text);
    let mut out = Breaks { points: Vec::new() };
    let (mut line_width, mut sum) = (0f64, 0f64);
    let mut prev: Option<(usize, f64, f64)> = None;
    let limit = f64::from(limit);
    let prev_offset = |o: &Breaks| o.points.last().map_or(0, |p| p.0);
    let mut next = breaks.iter().copied().peekable();
    for i in 0..text.len() {
        let c = text[i];
        sum += f64::from(m.widths[i]);
        if !is_line_end_space(c) {
            line_width = sum;
        }
        if next.peek() != Some(&(i + 1)) {
            continue;
        }
        next.next();
        let offset = i + 1;
        let mut returned = false;
        while line_width > limit {
            if let Some((o, w, s)) = prev.take() {
                out.points.push((o, w as f32));
                line_width -= s;
                sum -= s;
                continue;
            }
            // Break at grapheme bounds (non-zero widths).
            let start = prev_offset(&out);
            let mut width = f64::from(m.widths[start]);
            let mut fitted = true;
            for j in start + 1..offset {
                let w = f64::from(m.widths[j]);
                if w == 0. {
                    continue;
                }
                if width + w > limit {
                    out.points.push((j, width as f32));
                    line_width -= width;
                    sum -= width;
                    fitted = false;
                    break;
                }
                width += w;
            }
            if fitted {
                out.points.push((offset, line_width as f32));
                line_width = 0.;
                sum = 0.;
                prev = None;
                returned = true;
                break;
            }
        }
        if returned {
            continue;
        }
        prev = Some((offset, line_width, sum));
    }
    if prev_offset(&out) != text.len()
        && let Some((o, _, _)) = prev
    {
        out.points.push((o, line_width as f32));
    }
    out
}

struct Candidate {
    offset: usize,
    pre: f64,
    post: f64,
    penalty: f32,
    pre_spaces: u32,
    post_spaces: u32,
}

const SCORE_INFTY: f32 = f32::MAX;
const SCORE_OVERFULL: f32 = 1e12;
const SCORE_DESPERATE: f32 = 1e10;
const LAST_LINE_PENALTY: f32 = 4.;
const LINE_PENALTY: f32 = 2.;
const SHRINK_PENALTY: f32 = 4.;
const SHRINKABILITY: f32 = 1. / 3.;

fn optimal(text: &[u16], m: &Measured, limit: f32, strategy: BreakStrategy) -> Breaks {
    let justified = strategy == BreakStrategy::Balanced;
    let breaks = word_breaks(text);
    let mut cands = vec![Candidate { offset: 0, pre: 0., post: 0., penalty: 0., pre_spaces: 0, post_spaces: 0 }];
    let mut line_penalty = 0f32;
    for &(_, _, size) in &m.styles {
        let hyphen = 0.5 * size * limit;
        if !justified {
            line_penalty = line_penalty.max(hyphen * LINE_PENALTY);
        }
    }
    let (mut raw_spaces, mut eff_spaces) = (0u32, 0u32);
    let (mut sum, mut eff, mut at_prev) = (0f64, 0f64, 0f64);
    let (mut prev_break, mut space_width) = (0usize, 0f32);
    let mut next_idx = 0;
    let mut next_break = breaks[0];
    for i in 0..text.len() {
        let c = text[i];
        if i == next_break {
            prev_break = next_break;
            at_prev = sum;
            next_idx += 1;
            next_break = breaks.get(next_idx).copied().unwrap_or(usize::MAX);
        }
        let w = m.widths[i];
        if is_word_space(c) {
            raw_spaces += 1;
            space_width = w;
        }
        sum += f64::from(w);
        if !is_line_end_space(c) {
            eff_spaces = raw_spaces;
            eff = sum;
        }
        let next = i + 1;
        if next != next_break {
            continue;
        }
        if eff - at_prev > f64::from(limit) {
            let mut width = f64::from(m.widths[prev_break]);
            for j in prev_break + 1..next {
                let w = m.widths[j];
                if w == 0. {
                    continue;
                }
                let at = at_prev + width;
                cands.push(Candidate { offset: j, pre: at, post: at, penalty: SCORE_DESPERATE, pre_spaces: eff_spaces, post_spaces: eff_spaces });
                width += f64::from(w);
            }
        }
        cands.push(Candidate { offset: next, pre: sum, post: eff, penalty: 0., pre_spaces: raw_spaces, post_spaces: eff_spaces });
    }
    let max_shrink = if justified { SHRINKABILITY * space_width } else { 0. };
    let n = cands.len();
    let mut data: Vec<(f32, usize)> = vec![(0., 0)];
    let mut active = 0;
    for i in 1..n {
        let at_end = i == n - 1;
        let (mut best, mut best_prev) = (SCORE_INFTY, 0);
        let left = cands[i].post - f64::from(limit);
        let mut hope = 0f32;
        for j in active..i {
            let js = data[j].0;
            if js + hope >= best {
                continue;
            }
            let delta = (cands[j].pre - left) as f32;
            let (mut width_score, mut extra) = (0f32, 0f32);
            if (at_end || !justified) && delta < 0. {
                width_score = SCORE_OVERFULL;
            } else if at_end && strategy != BreakStrategy::Balanced {
                extra = LAST_LINE_PENALTY * cands[j].penalty;
            } else {
                width_score = delta * delta;
                if delta < 0. {
                    if -delta < max_shrink * (cands[i].post_spaces as f32 - cands[j].pre_spaces as f32) {
                        width_score *= SHRINK_PENALTY;
                    } else {
                        width_score = SCORE_OVERFULL;
                    }
                }
            }
            if delta < 0. {
                active = j + 1;
            } else {
                hope = width_score;
            }
            let score = js + width_score + extra;
            if score <= best {
                best = score;
                best_prev = j;
            }
        }
        data.push((best + cands[i].penalty + line_penalty, best_prev));
    }
    let mut points = Vec::new();
    let mut i = n - 1;
    while i > 0 {
        let p = data[i].1;
        points.push((cands[i].offset, (cands[i].post - cands[p].pre) as f32));
        i = p;
    }
    points.reverse();
    Breaks { points }
}

/// ParagraphLayout.
#[derive(Clone, Debug, Default)]
pub struct Paragraph {
    pub text: Vec<u16>,
    pub lines: Vec<Line>,
    pub runs: Vec<(usize, usize, TextStyle)>,
    pub total_height: f32,
    pub max_width: f32,
    pub line_spacing: f32,
    pub strategy: BreakStrategy,
    widths: Vec<f32>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Position {
    pub x: f32,
    pub y: f32,
}

impl Paragraph {
    pub fn layout(&mut self, fonts: &Fonts, text: &[u16], max_width: f32, runs: &[(usize, usize, TextStyle)]) -> Result<()> {
        self.text = text.to_vec();
        self.runs = runs.to_vec();
        self.max_width = max_width;
        self.lines.clear();
        self.total_height = 0.;
        self.widths = vec![0.; text.len()];
        if text.is_empty() || runs.is_empty() {
            return Ok(());
        }
        let refs: Vec<_> = runs.iter().filter(|r| r.2.collection.is_some()).map(|r| (r.0, r.1, &r.2)).collect();
        self.widths = Measured::build(fonts, text, &refs)?.widths;
        let mut start = 0;
        for i in 0..=text.len() {
            if i < text.len() && text[i] != 0x0a {
                continue;
            }
            let (ps, pe) = (start, i);
            start = i + 1;
            if ps >= pe {
                let size = self.runs[0].2.font_size;
                self.push(Line { start: ps, end: ps, width: 0., ascent: -size * 0.8, descent: size * 0.2 });
                continue;
            }
            let para = &text[ps..pe];
            let local: Vec<_> = refs
                .iter()
                .filter_map(|&(s, e, st)| {
                    let (a, b) = (s.max(ps), e.min(pe));
                    (a < b).then_some((a - ps, b - ps, st))
                })
                .collect();
            let m = Measured::build(fonts, para, &local)?;
            let breaks = match self.strategy {
                BreakStrategy::Greedy => greedy(para, &m, max_width),
                s => optimal(para, &m, max_width, s),
            };
            let mut last = 0;
            for (offset, width) in breaks.points {
                let e = m.extent(para, last, offset);
                self.push(Line { start: ps + last, end: ps + offset, width, ascent: e.ascent, descent: e.descent });
                last = offset;
            }
        }
        Ok(())
    }

    fn push(&mut self, line: Line) {
        if !self.lines.is_empty() {
            self.total_height += self.line_spacing;
        }
        self.total_height += line.height();
        self.lines.push(line);
    }

    /// Measured width of [start, end) of the whole text.
    pub fn run_width(&self, start: usize, end: usize) -> f32 {
        self.widths.get(start..end.min(self.widths.len())).map_or(0., |w| w.iter().sum())
    }

    pub fn line_layout(&self, fonts: &Fonts, i: usize, style: &TextStyle) -> Result<TextLayout> {
        match self.lines.get(i) {
            Some(l) => fonts.layout(&self.text[l.start..l.end], style),
            None => Ok(TextLayout::default()),
        }
    }

    /// getTotalCharCount: every line laid out in the first run's style.
    pub fn total_char_count(&self, fonts: &Fonts) -> Result<usize> {
        let style = self.runs.first().map(|r| r.2.clone()).unwrap_or_default();
        let mut n = 0;
        for i in 0..self.lines.len() {
            n += self.line_layout(fonts, i, &style)?.char_count();
        }
        Ok(n)
    }

    /// Baseline origin of a line inside a rectangle.
    pub fn line_position(&self, i: usize, rect: [f32; 4], h: HAlign, v: VAlign) -> Position {
        let [rx, ry, rw, rh] = rect;
        let Some(line) = self.lines.get(i) else { return Position { x: rx, y: ry } };
        let x = match h {
            HAlign::Center => rx + (rw - line.width) / 2.,
            HAlign::Right => rx + rw - line.width,
            HAlign::Left | HAlign::Justify => rx,
        };
        let mut y = 0.;
        for (k, l) in self.lines[..=i].iter().enumerate() {
            if k > 0 {
                y += self.line_spacing;
            }
            y -= l.ascent;
            if k < i {
                y += l.descent;
            }
        }
        let y = match v {
            VAlign::Top => ry + y,
            VAlign::Middle => ry + (rh - self.total_height) / 2. + y,
            VAlign::Bottom => ry + rh - self.total_height + y,
        };
        Position { x, y }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::shape::utf16;

    fn style(f: &Fonts) -> TextStyle {
        TextStyle { collection: f.collection("default"), font_size: 20., ..TextStyle::default() }
    }

    fn lines(text: &str, width: f32, s: BreakStrategy) -> Vec<(String, f32)> {
        let f = crate::tests::fonts();
        let st = style(&f);
        let t = utf16(text);
        let mut p = Paragraph { strategy: s, ..Default::default() };
        p.layout(&f, &t, width, &[(0, t.len(), st)]).unwrap();
        p.lines.iter().map(|l| (String::from_utf16_lossy(&t[l.start..l.end]), l.width)).collect()
    }

    #[test]
    fn greedy_and_optimal_break_at_words_and_graphemes() {
        // Latin glyphs are 10px wide at size 20.
        assert_eq!(lines("aa bb cc", 50., BreakStrategy::Greedy), [("aa bb ".into(), 50.), ("cc".into(), 20.)]);
        assert_eq!(lines("aaaaaaa", 30., BreakStrategy::Greedy), [("aaa".into(), 30.), ("aaa".into(), 30.), ("a".into(), 10.)]);
        // CJK breaks between ideographs (20px each).
        assert_eq!(lines("日本語です", 60., BreakStrategy::Greedy).len(), 2);
        // High quality balances "aaaa bb cc dd" better than greedy.
        let g = lines("aaaa b cc dd", 70., BreakStrategy::Greedy);
        let o = lines("aaaa b cc dd", 70., BreakStrategy::HighQuality);
        assert_eq!(g, [("aaaa b ".into(), 60.), ("cc dd".into(), 50.)]);
        assert_eq!(o.len(), 2);
        assert_eq!(lines("aaaaaaa", 30., BreakStrategy::HighQuality).len(), 3);
        assert_eq!(lines("a\n\nb", 100., BreakStrategy::Greedy).len(), 3);
    }

    #[test]
    fn positions_follow_alignment_and_spacing() {
        let f = crate::tests::fonts();
        let t = utf16("ab\ncd");
        let mut p = Paragraph { line_spacing: 4., ..Default::default() };
        p.layout(&f, &t, 100., &[(0, t.len(), style(&f))]).unwrap();
        assert_eq!(p.total_height, 44.);
        let pos = p.line_position(1, [0., 0., 100., 100.], HAlign::Right, VAlign::Bottom);
        assert_eq!((pos.x, pos.y), (80., 100. - 44. + 16. + 4. + 4. + 16.));
    }
}
