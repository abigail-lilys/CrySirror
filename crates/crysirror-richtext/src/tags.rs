// SPDX-License-Identifier: MPL-2.0
// Behaviour reference: wamsoft/richtext f5264691 TagParser; the tag set is
// the one in タグ仕様.md of that revision.
//! HTML-like tagged text → plain UTF-16 text, styled spans and metadata
//! (reveal timing, links, inline graphics, ruby and tate-chu-yoko ranges).
use crate::{
    appearance::Appearance,
    font::{Fonts, TextStyle},
    timing::Entry,
};
use std::collections::BTreeMap;

#[derive(Clone, Debug, PartialEq)]
pub struct Span {
    pub start: usize,
    pub end: usize,
    pub style: TextStyle,
    pub appearance: Appearance,
    pub has_ruby: bool,
    pub ruby: Vec<u16>,
    pub underline: bool,
    pub strike: bool,
    pub superscript: bool,
    pub subscript: bool,
    /// Pixels, positive downwards.
    pub y_offset: f32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Link {
    pub name: String,
    pub start: usize,
    pub end: usize,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Graph {
    pub name: Vec<u16>,
    pub index: i32,
    pub width: f32,
    pub height: f32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Ruby {
    pub start: usize,
    pub end: usize,
    pub text: Vec<u16>,
}

#[derive(Clone, Debug, Default)]
pub struct Parsed {
    pub plain: Vec<u16>,
    pub spans: Vec<Span>,
    pub errors: Vec<String>,
    pub timings: Vec<Entry>,
    pub links: Vec<Link>,
    pub graphics: Vec<Graph>,
    pub rubies: Vec<Ruby>,
    pub tate_chu_yoko: Vec<(usize, usize)>,
}

impl Parsed {
    /// Spans as style runs, sorted by start.
    pub fn style_runs(&self) -> Vec<(usize, usize, TextStyle)> {
        let mut v: Vec<_> = self.spans.iter().map(|s| (s.start, s.end, s.style.clone())).collect();
        v.sort_by_key(|r| r.0);
        v
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Options {
    pub allow_nested: bool,
    pub ignore_unknown: bool,
    pub strict: bool,
    pub ruby_scale: f32,
    pub sup_scale: f32,
    pub sub_scale: f32,
    pub sup_offset: f32,
    pub sub_offset: f32,
    pub ignore_color: bool,
    pub ignore_size: bool,
    pub ignore_type: bool,
    pub ignore_face: bool,
    pub ignore_ruby: bool,
    pub ignore_delay: bool,
    pub ignore_link: bool,
    pub ignore_graph: bool,
    pub ignore_spacing: bool,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            allow_nested: true,
            ignore_unknown: true,
            strict: false,
            ruby_scale: 0.5,
            sup_scale: 0.7,
            sub_scale: 0.7,
            sup_offset: -0.4,
            sub_offset: 0.2,
            ignore_color: false,
            ignore_size: false,
            ignore_type: false,
            ignore_face: false,
            ignore_ruby: false,
            ignore_delay: false,
            ignore_link: false,
            ignore_graph: false,
            ignore_spacing: false,
        }
    }
}

/// `<eval name>` text and `<sync value=label>` time providers.
pub struct Callbacks<'a> {
    pub eval: Option<&'a mut dyn FnMut(&[u16]) -> Vec<u16>>,
    pub label: Option<&'a mut dyn FnMut(&str) -> f32>,
}

impl Default for Callbacks<'_> {
    fn default() -> Self {
        Self { eval: None, label: None }
    }
}

struct Context {
    tag: String,
    style: TextStyle,
    appearance: Appearance,
    start: usize,
    has_ruby: bool,
    ruby: Vec<u16>,
    underline: bool,
    strike: bool,
    superscript: bool,
    subscript: bool,
    y_offset: f32,
}

impl Context {
    fn span(&self, end: usize) -> Span {
        Span {
            start: self.start,
            end,
            style: self.style.clone(),
            appearance: self.appearance.clone(),
            has_ruby: self.has_ruby,
            ruby: self.ruby.clone(),
            underline: self.underline,
            strike: self.strike,
            superscript: self.superscript,
            subscript: self.subscript,
            y_offset: self.y_offset,
        }
    }
}

struct State<'o> {
    opts: &'o Options,
    out: Parsed,
    stack: Vec<Context>,
    style: TextStyle,
    appearance: Appearance,
    delay_percent: f32,
    delay_ms: f32,
    link: Option<usize>,
}

impl State<'_> {
    fn push_char(&mut self, c: u16) {
        let index = self.out.plain.len() as i32;
        self.out.plain.push(c);
        if !self.opts.ignore_delay {
            self.out.timings.push(Entry::Char { index, percent: self.delay_percent, ms: self.delay_ms });
        }
        if let Some(l) = self.link {
            self.out.links[l].end = self.out.plain.len();
        }
    }

    fn close_range(&mut self, ctx: &Context) {
        let end = self.out.plain.len();
        if end <= ctx.start {
            return;
        }
        if ctx.tag == "ruby" && ctx.has_ruby && !ctx.ruby.is_empty() {
            self.out.rubies.push(Ruby { start: ctx.start, end, text: ctx.ruby.clone() });
        } else if ctx.tag == "tcy" {
            self.out.tate_chu_yoko.push((ctx.start, end));
        }
    }
}

fn skip_ws(t: &[u16], pos: &mut usize) {
    while *pos < t.len() && matches!(t[*pos], 0x20 | 0x09 | 0x0a | 0x0d) {
        *pos += 1;
    }
}

fn identifier(t: &[u16], pos: &mut usize) -> String {
    let mut s = String::new();
    while *pos < t.len() {
        let c = t[*pos];
        if c < 128 && (c as u8).is_ascii_alphanumeric() || c == u16::from(b'_') || c == u16::from(b'-') {
            s.push(c as u8 as char);
            *pos += 1;
        } else {
            break;
        }
    }
    s
}

/// std::stof: the longest leading decimal number, else 0.
pub(crate) fn parse_float(v: &str) -> f32 {
    let v = v.trim_start();
    let mut end = 0;
    let b = v.as_bytes();
    let mut seen_digit = false;
    let mut seen_dot = false;
    let mut seen_exp = false;
    while end < b.len() {
        let c = b[end];
        match c {
            b'+' | b'-' if end == 0 || (seen_exp && matches!(b[end - 1], b'e' | b'E')) => {}
            b'0'..=b'9' => seen_digit = true,
            b'.' if !seen_dot && !seen_exp => seen_dot = true,
            b'e' | b'E' if seen_digit && !seen_exp => seen_exp = true,
            _ => break,
        }
        end += 1;
    }
    let mut s = &v[..end];
    while !s.is_empty() && s.parse::<f32>().is_err() {
        s = &s[..s.len() - 1];
    }
    s.parse().unwrap_or(0.)
}

/// std::stoi, or std::stoul base 16 for a 0x prefix.
pub(crate) fn parse_int(v: &str) -> i32 {
    if let Some(h) = v.strip_prefix("0x").or_else(|| v.strip_prefix("0X")) {
        let d: String = h.chars().take_while(char::is_ascii_hexdigit).collect();
        return u32::from_str_radix(&d, 16).map_or(0, |x| x as i32);
    }
    let v = v.trim_start();
    let (sign, rest) = match v.strip_prefix('-') {
        Some(r) => (-1, r),
        None => (1, v.strip_prefix('+').unwrap_or(v)),
    };
    let d: String = rest.chars().take_while(char::is_ascii_digit).collect();
    d.parse::<i64>().map_or(0, |x| (sign * x) as i32)
}

/// `#RRGGBB`, `0xAARRGGBB` and bare forms; anything else is opaque white.
pub fn parse_color(v: &str) -> u32 {
    let v = v.strip_prefix('#').unwrap_or(v);
    let v = v.strip_prefix("0x").or_else(|| v.strip_prefix("0X")).unwrap_or(v);
    let hex = |s: &str| {
        let d: String = s.chars().take_while(char::is_ascii_hexdigit).collect();
        if d.is_empty() { None } else { u32::from_str_radix(&d, 16).ok() }
    };
    match v.len() {
        6 => hex(v).map_or(0xffff_ffff, |c| 0xff00_0000 | c),
        8 => hex(v).unwrap_or(0xffff_ffff),
        _ => 0xffff_ffff,
    }
}

fn attribute_value(t: &[u16], pos: &mut usize) -> String {
    let mut v = Vec::new();
    let quote = t.get(*pos).copied().filter(|&c| c == u16::from(b'"') || c == u16::from(b'\''));
    if quote.is_some() {
        *pos += 1;
    }
    while *pos < t.len() {
        let c = t[*pos];
        match quote {
            Some(q) if c == q => {
                *pos += 1;
                break;
            }
            None if matches!(c, 0x20 | 0x09 | 0x3e | 0x2f) => break,
            _ => {}
        }
        v.push(c);
        *pos += 1;
    }
    String::from_utf16_lossy(&v)
}

fn attributes(t: &[u16], pos: &mut usize) -> BTreeMap<String, String> {
    let mut a = BTreeMap::new();
    while *pos < t.len() {
        skip_ws(t, pos);
        if *pos >= t.len() || t[*pos] == u16::from(b'>') || t[*pos] == u16::from(b'/') {
            break;
        }
        let name = identifier(t, pos).to_ascii_lowercase();
        if name.is_empty() {
            break;
        }
        skip_ws(t, pos);
        let mut value = String::new();
        if *pos < t.len() && t[*pos] == u16::from(b'=') {
            *pos += 1;
            skip_ws(t, pos);
            value = attribute_value(t, pos);
        }
        a.insert(name, value);
    }
    a
}

pub struct Parser<'a> {
    pub options: Options,
    pub fonts: &'a Fonts,
}

impl Parser<'_> {
    fn font_tag(&self, cur: &TextStyle, a: &BTreeMap<String, String>) -> TextStyle {
        let mut s = cur.clone();
        let o = &self.options;
        if let Some(v) = a.get("size").filter(|_| !o.ignore_size) {
            s.font_size = parse_float(v);
        }
        if let Some(v) = a.get("weight").filter(|_| !o.ignore_type) {
            s.weight = parse_int(v) as u16;
        }
        if let Some(v) = a.get("spacing").filter(|_| !o.ignore_spacing) {
            s.letter_spacing = parse_float(v);
        }
        if let Some(v) = a.get("width").filter(|_| !o.ignore_type) {
            s.font_width = parse_float(v);
        }
        if let Some(v) = a.get("face").filter(|v| !v.is_empty() && !o.ignore_face)
            && let Some(c) = self.fonts.face_collection(v)
        {
            s.collection = Some(c);
        }
        s
    }

    fn color_tag(cur: &Appearance, a: &BTreeMap<String, String>) -> Appearance {
        let color = match a.get("value") {
            Some(v) => parse_color(v),
            None => {
                let ch = |k: &str| a.get(k).map_or(255, |v| parse_int(v) as u8 as u32);
                (ch("a") << 24) | (ch("r") << 16) | (ch("g") << 8) | ch("b")
            }
        };
        let (ox, oy) = (a.get("x").map_or(0., |v| parse_float(v)), a.get("y").map_or(0., |v| parse_float(v)));
        let mut app = cur.clone();
        if a.contains_key("add") {
            app.add_color(color, ox, oy);
        } else {
            app.set_color(color);
        }
        app
    }

    fn outline_tag(cur: &Appearance, a: &BTreeMap<String, String>) -> Appearance {
        let color = a.get("color").map_or(0xff00_0000, |v| parse_color(v));
        let width = a.get("width").map_or(2., |v| parse_float(v));
        let (ox, oy) = (a.get("x").map_or(0., |v| parse_float(v)), a.get("y").map_or(0., |v| parse_float(v)));
        let mut app = cur.clone();
        if a.contains_key("add") {
            app.add_outline(color, width, ox, oy);
        } else {
            app.set_outline(color, width, ox, oy);
        }
        app
    }

    fn shadow_tag(cur: &Appearance, a: &BTreeMap<String, String>) -> Appearance {
        let color = a.get("color").map_or(0x8000_0000, |v| parse_color(v));
        let (ox, oy) = (a.get("x").map_or(2., |v| parse_float(v)), a.get("y").map_or(2., |v| parse_float(v)));
        let mut app = cur.clone();
        if a.contains_key("add") {
            app.add_shadow(color, ox, oy);
        } else {
            app.set_shadow(color, ox, oy);
        }
        app
    }

    #[allow(clippy::too_many_arguments)]
    fn open_tag(
        &self,
        t: &[u16],
        pos: &mut usize,
        st: &mut State,
        named_styles: &BTreeMap<String, TextStyle>,
        named_apps: &BTreeMap<String, Appearance>,
        cb: &mut Callbacks,
    ) -> bool {
        let start = *pos;
        *pos += 1;
        let tag = identifier(t, pos).to_ascii_lowercase();
        if tag.is_empty() {
            *pos = start;
            return false;
        }
        skip_ws(t, pos);
        let a = attributes(t, pos);
        skip_ws(t, pos);
        let mut self_closing = false;
        if *pos < t.len() && t[*pos] == u16::from(b'/') {
            self_closing = true;
            *pos += 1;
        }
        if *pos >= t.len() || t[*pos] != u16::from(b'>') {
            *pos = start;
            return false;
        }
        *pos += 1;
        let o = &self.options;
        let mut style = st.style.clone();
        let mut app = st.appearance.clone();
        let (mut has_ruby, mut ruby) = (false, Vec::new());
        let mut underline = st.stack.last().is_some_and(|c| c.underline);
        let mut strike = st.stack.last().is_some_and(|c| c.strike);
        let (mut sup, mut sub, mut y_offset, mut void) = (false, false, 0., false);
        match tag.as_str() {
            "font" => style = self.font_tag(&st.style, &a),
            "b" | "strong" => {
                if o.ignore_type {
                    return true;
                }
                style.weight = 700;
            }
            "i" | "em" => {
                if o.ignore_type {
                    return true;
                }
                style.italic = true;
            }
            "u" => underline = true,
            "s" | "strike" | "del" => strike = true,
            "sup" => {
                style.font_size = st.style.font_size * o.sup_scale;
                sup = true;
                y_offset = o.sup_offset * st.style.font_size;
            }
            "sub" => {
                style.font_size = st.style.font_size * o.sub_scale;
                sub = true;
                y_offset = o.sub_offset * st.style.font_size;
            }
            "color" => {
                if o.ignore_color {
                    return true;
                }
                app = Self::color_tag(&st.appearance, &a);
            }
            "outline" => {
                if o.ignore_type {
                    return true;
                }
                app = Self::outline_tag(&st.appearance, &a);
            }
            "shadow" => {
                if o.ignore_type {
                    return true;
                }
                app = Self::shadow_tag(&st.appearance, &a);
            }
            "ruby" => {
                if o.ignore_ruby {
                    return true;
                }
                has_ruby = true;
                if let Some(v) = a.get("text") {
                    ruby = v.encode_utf16().collect();
                }
            }
            "tcy" => {}
            "style" => {
                if let Some(name) = a.get("name") {
                    if let Some(s) = named_styles.get(name) {
                        style = s.clone();
                    }
                    if let Some(s) = named_apps.get(name) {
                        app = s.clone();
                    }
                }
            }
            "br" => {
                st.push_char(0x0a);
                void = true;
            }
            "sp" => {
                let w = a.get("width").map_or(1, |v| parse_int(v)).max(1);
                for _ in 0..w {
                    st.push_char(0x20);
                }
                void = true;
            }
            "start" => {
                void = true;
                if !o.ignore_delay {
                    st.out.timings.push(Entry::Start {
                        index: st.out.plain.len() as i32,
                        diff: a.get("diff").map_or(0., |v| parse_float(v)),
                        all: a.get("all").map_or(0., |v| parse_float(v)),
                    });
                }
            }
            "delay" => {
                void = true;
                if !o.ignore_delay
                    && let Some(v) = a.get("value")
                {
                    if let Some(p) = v.strip_suffix('%') {
                        st.delay_percent = parse_float(p);
                        st.delay_ms = -1.;
                    } else {
                        st.delay_ms = parse_float(v);
                    }
                }
            }
            "wait" => {
                void = true;
                if !o.ignore_delay {
                    let (mut percent, mut ms) = (-1., -1.);
                    if let Some(v) = a.get("value") {
                        match v.strip_suffix('%') {
                            Some(p) => percent = parse_float(p),
                            None => ms = parse_float(v),
                        }
                    }
                    st.out.timings.push(Entry::Wait { index: st.out.plain.len() as i32, percent, ms });
                }
            }
            "sync" => {
                void = true;
                if !o.ignore_delay {
                    let mut ms = -1.;
                    if let Some(v) = a.get("value") {
                        if !v.is_empty() && v.chars().all(|c| c.is_ascii_digit() || c == '.' || c == '-') {
                            ms = parse_float(v);
                        } else if let Some(f) = cb.label.as_mut() {
                            ms = f(v);
                        }
                    }
                    st.out.timings.push(Entry::Sync { index: st.out.plain.len() as i32, ms });
                }
            }
            "keywait" => {
                void = true;
                if !o.ignore_delay {
                    st.out.timings.push(Entry::KeyWait { index: st.out.plain.len() as i32 });
                }
            }
            "eval" => {
                void = true;
                if let Some(name) = a.get("name") {
                    let name16: Vec<u16> = name.encode_utf16().collect();
                    let mut shown = cb.eval.as_mut().map(|f| f(&name16)).unwrap_or_default();
                    if shown.is_empty()
                        && let Some(alt) = a.get("alt")
                    {
                        shown = alt.encode_utf16().collect();
                    }
                    if shown.is_empty() {
                        shown = name16;
                    }
                    shown.into_iter().for_each(|c| st.push_char(c));
                }
            }
            "link" => {
                if !o.ignore_link {
                    let at = st.out.plain.len();
                    st.out.links.push(Link { name: a.get("name").cloned().unwrap_or_default(), start: at, end: at });
                    st.link = Some(st.out.links.len() - 1);
                }
            }
            "graph" => {
                void = true;
                if !o.ignore_graph {
                    st.out.graphics.push(Graph {
                        name: a.get("name").map(|v| v.encode_utf16().collect()).unwrap_or_default(),
                        index: st.out.plain.len() as i32,
                        width: a.get("width").map_or(0., |v| parse_float(v)),
                        height: a.get("height").map_or(0., |v| parse_float(v)),
                    });
                    st.push_char(0xfffc);
                }
            }
            _ => {
                if !o.ignore_unknown {
                    st.out.errors.push(format!("Unknown tag: <{tag}>"));
                }
                return true;
            }
        }
        if self_closing || void {
            return true;
        }
        st.stack.push(Context {
            tag,
            style: style.clone(),
            appearance: app.clone(),
            start: st.out.plain.len(),
            has_ruby,
            ruby,
            underline,
            strike,
            superscript: sup,
            subscript: sub,
            y_offset,
        });
        st.style = style;
        st.appearance = app;
        true
    }

    fn close_tag(&self, t: &[u16], pos: &mut usize, st: &mut State, default: (&TextStyle, &Appearance)) -> bool {
        let start = *pos;
        *pos += 2;
        let tag = identifier(t, pos).to_ascii_lowercase();
        if tag.is_empty() {
            *pos = start;
            return false;
        }
        skip_ws(t, pos);
        if *pos >= t.len() || t[*pos] != u16::from(b'>') {
            *pos = start;
            return false;
        }
        *pos += 1;
        let Some(top) = st.stack.pop() else {
            st.out.errors.push(format!("Unexpected closing tag: </{tag}>"));
            return true;
        };
        if top.tag != tag && self.options.strict {
            st.out.errors.push(format!("Mismatched closing tag: expected </{}>, got </{tag}>", top.tag));
        }
        if top.tag == "link" {
            st.link = None;
        }
        st.close_range(&top);
        if top.tag != "link" && top.tag != "tcy" {
            let span = top.span(st.out.plain.len());
            if span.end > span.start {
                st.out.spans.push(span);
            }
        }
        match st.stack.last() {
            Some(c) => (st.style, st.appearance) = (c.style.clone(), c.appearance.clone()),
            None => (st.style, st.appearance) = (default.0.clone(), default.1.clone()),
        }
        true
    }

    /// TagParser::parse.
    pub fn parse(
        &self,
        text: &[u16],
        style: &TextStyle,
        appearance: &Appearance,
        named_styles: &BTreeMap<String, TextStyle>,
        named_apps: &BTreeMap<String, Appearance>,
        cb: &mut Callbacks,
    ) -> Parsed {
        let mut st = State {
            opts: &self.options,
            out: Parsed::default(),
            stack: Vec::new(),
            style: style.clone(),
            appearance: appearance.clone(),
            delay_percent: 100.,
            delay_ms: -1.,
            link: None,
        };
        let mut pos = 0;
        let (lt, amp) = (u16::from(b'<'), u16::from(b'&'));
        while pos < text.len() {
            let c = text[pos];
            if c == lt {
                let next = text.get(pos + 1).copied();
                let handled = match next {
                    Some(0x2f) => self.close_tag(text, &mut pos, &mut st, (style, appearance)),
                    Some(n) if n < 128 && (n as u8).is_ascii_alphabetic() => {
                        self.open_tag(text, &mut pos, &mut st, named_styles, named_apps, cb)
                    }
                    _ => false,
                };
                if !handled {
                    st.push_char(c);
                    pos += 1;
                }
            } else if c == amp {
                let start = pos;
                pos += 1;
                let mut name = String::new();
                while pos < text.len() && !matches!(text[pos], 0x3b | 0x20 | 0x3c) {
                    name.push(text[pos] as u8 as char);
                    pos += 1;
                }
                if pos < text.len() && text[pos] == 0x3b {
                    pos += 1;
                    let ch = match name.as_str() {
                        "lt" => Some(0x3c),
                        "gt" => Some(0x3e),
                        "amp" => Some(0x26),
                        "quot" => Some(0x22),
                        "apos" => Some(0x27),
                        "nbsp" => Some(0xa0),
                        n if n.len() > 1 && n.starts_with('#') => {
                            let cp = if n[1..].starts_with(['x', 'X']) {
                                i64::from(parse_int(&format!("0x{}", &n[2..])))
                            } else {
                                i64::from(parse_int(&n[1..]))
                            };
                            if cp > 0 && cp <= 0xffff {
                                st.push_char(cp as u16);
                            }
                            None
                        }
                        _ => {
                            st.push_char(amp);
                            text[start + 1..pos - 1].iter().for_each(|&c| st.push_char(c));
                            st.push_char(0x3b);
                            None
                        }
                    };
                    if let Some(ch) = ch {
                        st.push_char(ch);
                    }
                } else {
                    text[start..pos].iter().for_each(|&c| st.push_char(c));
                }
            } else {
                st.push_char(c);
                pos += 1;
            }
        }
        while let Some(ctx) = st.stack.pop() {
            let span = ctx.span(st.out.plain.len());
            if span.end > span.start {
                st.out.spans.push(span);
            }
            st.close_range(&ctx);
            if self.options.strict {
                st.out.errors.push(format!("Unclosed tag: <{}>", ctx.tag));
            }
            if ctx.tag == "link" {
                st.link = None;
            }
        }
        let mut out = st.out;
        // Innermost span per character, filling gaps with the defaults.
        let n = out.plain.len();
        if n > 0 {
            let mut owner = vec![usize::MAX; n];
            for (si, sp) in out.spans.iter().enumerate().rev() {
                owner[sp.start..sp.end.min(n)].iter_mut().for_each(|o| *o = si);
            }
            let mut filled = Vec::new();
            let mut run = 0;
            for i in 1..=n {
                if i == n || owner[i] != owner[run] {
                    let mut piece = match out.spans.get(owner[run]) {
                        Some(src) => src.clone(),
                        None => Span {
                            start: 0,
                            end: 0,
                            style: style.clone(),
                            appearance: appearance.clone(),
                            has_ruby: false,
                            ruby: Vec::new(),
                            underline: false,
                            strike: false,
                            superscript: false,
                            subscript: false,
                            y_offset: 0.,
                        },
                    };
                    (piece.start, piece.end) = (run, i);
                    filled.push(piece);
                    run = i;
                }
            }
            out.spans = filled;
            // A grapheme reveals once, with its first unit.
            let s = String::from_utf16_lossy(&out.plain);
            let mut starts = vec![false; n + 1];
            let mut u = 0;
            let mut graphemes = unicode_segmentation::UnicodeSegmentation::grapheme_indices(s.as_str(), true).map(|(b, _)| b).peekable();
            for (b, c) in s.char_indices() {
                if graphemes.peek() == Some(&b) {
                    starts[u] = true;
                    graphemes.next();
                }
                u += c.len_utf16();
            }
            out.timings.retain(|t| match *t {
                Entry::Char { index, .. } if index > 0 => (index as usize) >= n || starts[index as usize],
                _ => true,
            });
        }
        out
    }
}

/// Removes every `<...>` tag.
pub fn strip_tags(t: &[u16]) -> Vec<u16> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < t.len() {
        if t[i] == u16::from(b'<') {
            while i < t.len() && t[i] != u16::from(b'>') {
                i += 1;
            }
            i += 1;
        } else {
            out.push(t[i]);
            i += 1;
        }
    }
    out
}

/// Escapes markup characters as entities.
pub fn escape(t: &[u16]) -> Vec<u16> {
    let mut out = Vec::new();
    for &c in t {
        match c {
            0x3c => out.extend("&lt;".encode_utf16()),
            0x3e => out.extend("&gt;".encode_utf16()),
            0x26 => out.extend("&amp;".encode_utf16()),
            0x22 => out.extend("&quot;".encode_utf16()),
            0x27 => out.extend("&apos;".encode_utf16()),
            _ => out.push(c),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::shape::utf16;

    fn parse(text: &str) -> Parsed {
        let fonts = crate::tests::fonts();
        let p = Parser { options: Options::default(), fonts: &fonts };
        let style = TextStyle { font_size: 20., ..TextStyle::default() };
        let mut cb = Callbacks::default();
        p.parse(&utf16(text), &style, &Appearance::default_white(), &BTreeMap::new(), &BTreeMap::new(), &mut cb)
    }

    #[test]
    fn spans_metadata_and_entities() {
        let r = parse("<start diff='10'/>a<b>b<sup>c</sup></b><ruby text='x'>d<i>e</i></ruby>&lt;&#65;&bad;<link name='L'>f</link><graph name='g' width='4'/><br/><tcy>12</tcy>");
        assert_eq!(String::from_utf16_lossy(&r.plain), "abcde<A&bad;f\u{fffc}\n12");
        let spans: Vec<_> = r.spans.iter().map(|s| (s.start, s.end, s.style.weight, s.has_ruby)).collect();
        assert_eq!(spans[..5], [(0, 1, 400, false), (1, 2, 700, false), (2, 3, 700, false), (3, 4, 400, true), (4, 5, 400, false)]);
        assert_eq!(r.spans[2].style.font_size, 14.);
        assert_eq!(r.spans[2].y_offset, -8.);
        assert!(r.spans[4].style.italic);
        assert_eq!(r.rubies, [Ruby { start: 3, end: 5, text: utf16("x") }]);
        assert_eq!(r.links, [Link { name: "L".into(), start: 12, end: 13 }]);
        assert_eq!(r.graphics[0].index, 13);
        assert_eq!(r.graphics[0].width, 4.);
        assert_eq!(r.tate_chu_yoko, [(15, 17)]);
        assert!(matches!(r.timings[0], Entry::Start { diff: 10., .. }));
        assert_eq!(parse_color("#123456"), 0xff12_3456);
        assert_eq!(parse_color("0x80123456"), 0x8012_3456);
        assert_eq!(parse_color("red"), 0xffff_ffff);
    }

    #[test]
    fn graphemes_reveal_once_and_delay_tags_apply() {
        let r = parse("<delay value='50%'/>e\u{301}<delay value='30'/>x<wait value='20'/><keywait/>");
        let chars: Vec<_> = r
            .timings
            .iter()
            .filter_map(|t| match *t {
                Entry::Char { index, percent, ms } => Some((index, percent, ms)),
                _ => None,
            })
            .collect();
        assert_eq!(chars, [(0, 50., -1.), (2, 50., 30.)]);
        assert!(matches!(r.timings[2], Entry::Wait { ms: 20., .. }));
        assert!(matches!(r.timings[3], Entry::KeyWait { index: 3 }));
    }
}
