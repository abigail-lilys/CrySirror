// SPDX-License-Identifier: MPL-2.0
// Behaviour reference: wamsoft/krkr_richtext fea1dbd6 EscapeConverter.
//! TextRender escape notation (`%` codes, `#color;`, `$var;`, `&graph;`,
//! `[ruby]`, `\` escapes) converted to the tag syntax of [`crate::tags`].

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Options {
    pub ignore_color: bool,
    pub ignore_size: bool,
    pub ignore_type: bool,
    pub ignore_face: bool,
    pub ignore_ruby: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Converted {
    pub tagged: Vec<u16>,
    /// -2 unset, -1 left, 0 centre, 1 right.
    pub align: i32,
}

/// `std::ostringstream << float` (6 significant digits, `%g`), with whole
/// values printed as integers.
pub fn number(v: f32) -> String {
    if v == (v as i32) as f32 {
        return (v as i32).to_string();
    }
    let v = f64::from(v);
    let exp = v.abs().log10().floor() as i32;
    if !(-5..6).contains(&exp) {
        let s = format!("{:.5e}", v);
        let (m, e) = s.split_once('e').unwrap_or((&s, "0"));
        let m = m.trim_end_matches('0').trim_end_matches('.');
        let e: i32 = e.parse().unwrap_or(0);
        return format!("{m}e{}{:02}", if e < 0 { '-' } else { '+' }, e.abs());
    }
    let decimals = (5 - exp).max(0) as usize;
    let s = format!("{v:.decimals$}");
    if s.contains('.') { s.trim_end_matches('0').trim_end_matches('.').to_owned() } else { s }
}

struct State<'a> {
    t: &'a [u16],
    pos: usize,
    out: Vec<u16>,
    align: i32,
    bold: bool,
    italic: bool,
    shadow: bool,
    edge: bool,
    fonts: usize,
    colors: usize,
    shadows: usize,
    outlines: usize,
    bolds: usize,
    italics: usize,
}

impl State<'_> {
    fn peek(&self) -> Option<u16> {
        self.t.get(self.pos).copied()
    }

    fn next(&mut self) -> Option<u16> {
        let c = self.peek();
        self.pos += usize::from(c.is_some());
        c
    }

    fn until_semicolon(&mut self) -> Vec<u16> {
        let mut r = Vec::new();
        while let Some(c) = self.next() {
            if c == u16::from(b';') {
                break;
            }
            r.push(c);
        }
        r
    }

    fn number(&mut self) -> f32 {
        let s: String = self.until_semicolon().iter().filter(|&&c| c < 128).map(|&c| c as u8 as char).collect();
        crate::tags::parse_float(&s)
    }

    fn ch(&mut self, c: u16) {
        match c {
            0x3c => self.out.extend("&lt;".encode_utf16()),
            0x3e => self.out.extend("&gt;".encode_utf16()),
            0x26 => self.out.extend("&amp;".encode_utf16()),
            _ => self.out.push(c),
        }
    }

    fn tag(&mut self, s: &str) {
        self.out.extend(s.encode_utf16());
    }

    fn tag16(&mut self, parts: &[&[u16]]) {
        parts.iter().for_each(|p| self.out.extend_from_slice(p));
    }

    fn close_all(&mut self) {
        for (n, close) in [(self.italics, "</i>"), (self.bolds, "</b>"), (self.shadows, "</shadow>"), (self.outlines, "</outline>"), (self.colors, "</color>"), (self.fonts, "</font>")] {
            (0..n).for_each(|_| self.tag(close));
        }
        (self.italics, self.bolds, self.shadows, self.outlines, self.colors, self.fonts) = (0, 0, 0, 0, 0, 0);
        (self.italic, self.bold, self.shadow, self.edge) = (false, false, false, false);
    }
}

fn u(s: &str) -> Vec<u16> {
    s.encode_utf16().collect()
}

/// The `%b`/`%i`/`%s`/`%e` toggles: '1' opens, '0' closes, anything else
/// closes an open one.
fn toggle(s: &mut State, val: u16, on: &mut bool, count: &mut usize, open: &[u16], close: &str) {
    if val == u16::from(b'1') && !*on {
        s.tag16(&[open]);
        *count += 1;
        *on = true;
    } else if *on && val != u16::from(b'1') {
        s.tag(close);
        *count = count.saturating_sub(1);
        *on = false;
    }
}

pub struct Converter {
    pub options: Options,
}

impl Converter {
    fn percent(&self, s: &mut State, sizes: (f32, f32, f32)) {
        let Some(ch) = s.peek() else { return };
        let o = self.options;
        let c = |b: u8| u16::from(b);
        if ch == c(b'f') {
            s.pos += 1;
            let face = s.until_semicolon();
            if !o.ignore_face && !face.is_empty() {
                s.tag16(&[&u("<font face='"), &face, &u("'>")]);
                s.fonts += 1;
            }
            return;
        }
        if ch == c(b'b') && s.t.get(s.pos + 1).is_some_and(|&n| n != c(b'#')) {
            s.pos += 1;
            let val = s.next().unwrap_or(c(b'd'));
            if !o.ignore_type {
                let (mut on, mut n) = (s.bold, s.bolds);
                toggle(s, val, &mut on, &mut n, &u("<b>"), "</b>");
                (s.bold, s.bolds) = (on, n);
            }
            return;
        }
        if ch == c(b'i') && s.pos + 1 < s.t.len() {
            s.pos += 1;
            let val = s.next().unwrap_or(c(b'd'));
            if !o.ignore_type {
                let (mut on, mut n) = (s.italic, s.italics);
                toggle(s, val, &mut on, &mut n, &u("<i>"), "</i>");
                (s.italic, s.italics) = (on, n);
            }
            return;
        }
        if ch == c(b's') || ch == c(b'e') {
            let shadow = ch == c(b's');
            let (open, close, with) = if shadow { ("<shadow>", "</shadow>", "<shadow color='#") } else { ("<outline>", "</outline>", "<outline color='#") };
            s.pos += 1;
            let (mut on, mut n) = if shadow { (s.shadow, s.shadows) } else { (s.edge, s.outlines) };
            if s.peek() == Some(c(b'#')) {
                s.pos += 1;
                let color = s.until_semicolon();
                if !o.ignore_type {
                    if on {
                        s.tag(close);
                        n = n.saturating_sub(1);
                    }
                    s.tag16(&[&u(with), &color, &u("'>")]);
                    n += 1;
                    on = true;
                }
            } else {
                let val = s.next().unwrap_or(c(b'd'));
                if !o.ignore_type {
                    toggle(s, val, &mut on, &mut n, &u(open), close);
                }
            }
            if shadow {
                (s.shadow, s.shadows) = (on, n);
            } else {
                (s.edge, s.outlines) = (on, n);
            }
            return;
        }
        if (c(b'0')..=c(b'9')).contains(&ch) {
            let percent = s.number();
            if !o.ignore_size {
                s.tag(&format!("<font size='{}'>", number(sizes.0 * (percent / 100.))));
                s.fonts += 1;
            }
            return;
        }
        let sized = |s: &mut State, size: f32| {
            s.pos += 1;
            if !o.ignore_size {
                s.tag(&format!("<font size='{}'>", number(size)));
                s.fonts += 1;
            }
        };
        match ch as u8 {
            b'B' if ch < 128 => sized(s, sizes.1),
            b'S' if ch < 128 => sized(s, sizes.2),
            b'r' if ch < 128 => {
                s.pos += 1;
                s.close_all();
            }
            b'C' | b'R' | b'L' if ch < 128 => {
                s.pos += 1;
                s.align = match ch as u8 {
                    b'C' => 0,
                    b'R' => 1,
                    _ => -1,
                };
            }
            b'p' if ch < 128 => {
                s.pos += 1;
                let v = s.number();
                s.tag(&format!("<font spacing='{}'>", number(v)));
                s.fonts += 1;
            }
            b'd' | b'a' | b'w' | b't' if ch < 128 => {
                s.pos += 1;
                let v = number(s.number());
                let tag = match ch as u8 {
                    b'd' => format!("<delay value='{v}%'/>"),
                    b'a' => format!("<delay value='{v}'/>"),
                    b'w' => format!("<wait value='{v}%'/>"),
                    _ => format!("<wait value='{v}'/>"),
                };
                s.tag(&tag);
            }
            b'D' if ch < 128 => {
                s.pos += 1;
                if s.peek() == Some(c(b'$')) {
                    s.pos += 1;
                    let label = s.until_semicolon();
                    s.tag16(&[&u("<sync value='"), &label, &u("'/>")]);
                } else {
                    let v = number(s.number());
                    s.tag(&format!("<sync value='{v}'/>"));
                }
            }
            b'l' if ch < 128 => {
                s.pos += 1;
                if s.peek() == Some(c(b';')) {
                    s.pos += 1;
                    s.tag("</link>");
                } else {
                    let name = s.until_semicolon();
                    s.tag16(&[&u("<link name='"), &name, &u("'>")]);
                }
            }
            b'n' if ch < 128 => {
                s.pos += 1;
                let n = (s.number() as i32).max(1);
                (0..n).for_each(|_| s.tag("<br/>"));
            }
            b'k' if ch < 128 => {
                s.pos += 1;
                s.next();
            }
            _ => s.ch(c(b'%')),
        }
    }

    fn ruby(&self, s: &mut State) {
        let close = u16::from(b']');
        if self.options.ignore_ruby {
            while s.peek().is_some_and(|c| c != close) {
                s.pos += 1;
            }
            s.next();
            return;
        }
        let (mut text, mut count) = (Vec::new(), 1usize);
        while let Some(c) = s.peek() {
            if c == close {
                s.pos += 1;
                break;
            }
            if c == u16::from(b',') {
                s.pos += 1;
                let mut n = String::new();
                while let Some(d) = s.peek().filter(|&d| d != close) {
                    if d < 128 {
                        n.push(d as u8 as char);
                    }
                    s.pos += 1;
                }
                s.next();
                count = (crate::tags::parse_int(&n)).max(1) as usize;
                break;
            }
            text.push(c);
            s.pos += 1;
        }
        if text.is_empty() {
            return;
        }
        s.tag16(&[&u("<ruby text='"), &text, &u("'>")]);
        let mut added = 0;
        while added < count && s.pos < s.t.len() {
            let c = s.t[s.pos];
            if c == u16::from(b'\\') && s.pos + 1 < s.t.len() {
                s.pos += 1;
            }
            let c = s.t[s.pos];
            s.ch(c);
            s.pos += 1;
            added += 1;
        }
        s.tag("</ruby>");
    }

    /// EscapeConverter::convert; `graph` answers `&name;` sizes.
    pub fn convert(&self, text: &[u16], sizes: (f32, f32, f32), timing: (f32, f32), graph: &mut dyn FnMut(&[u16]) -> (f32, f32)) -> Converted {
        let mut s = State { t: text, pos: 0, out: Vec::with_capacity(text.len() * 2), align: -2, bold: false, italic: false, shadow: false, edge: false, fonts: 0, colors: 0, shadows: 0, outlines: 0, bolds: 0, italics: 0 };
        s.tag(&format!("<start diff='{}' all='{}'/>", number(timing.0), number(timing.1)));
        while let Some(ch) = s.next() {
            match ch {
                0x5c => match s.next() {
                    Some(0x6e) => s.tag("<br/>"),
                    Some(0x74) => s.ch(0x09),
                    Some(0x69 | 0x72 | 0x78) | None => {}
                    Some(0x77) => s.ch(0x20),
                    Some(0x6b) => s.tag("<keywait/>"),
                    Some(c) => s.ch(c),
                },
                0x25 => self.percent(&mut s, sizes),
                0x23 => {
                    let color = s.until_semicolon();
                    if !self.options.ignore_color && !color.is_empty() {
                        s.tag16(&[&u("<color value='#"), &color, &u("'>")]);
                        s.colors += 1;
                    }
                }
                0x24 => {
                    let name = s.until_semicolon();
                    if !name.is_empty() {
                        s.tag16(&[&u("<eval name='"), &name, &u("'/>")]);
                    }
                }
                0x26 => {
                    let name = s.until_semicolon();
                    if !name.is_empty() {
                        let (w, h) = graph(&name);
                        s.tag16(&[&u("<graph name='"), &name, &u(&format!("' width='{}' height='{}'/>", number(w), number(h)))]);
                    }
                }
                0x5b => self.ruby(&mut s),
                c => s.ch(c),
            }
        }
        s.close_all();
        Converted { tagged: s.out, align: s.align }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::shape::utf16;

    #[test]
    fn escape_codes_become_tags() {
        let c = Converter { options: Options::default() };
        let mut graph = |n: &[u16]| if n == utf16("g") { (24., 12.) } else { (0., 0.) };
        let r = c.convert(&utf16("%b1a%150;b#ff0000;c%r[かん]漢\\n%d50;$v;&g;<%C"), (24., 36., 18.), (30., 0.), &mut graph);
        assert_eq!(
            String::from_utf16_lossy(&r.tagged),
            "<start diff='30' all='0'/><b>a<font size='36'>b<color value='#ff0000'>c</b></color></font><ruby text='かん'>漢</ruby><br/><delay value='50%'/><eval name='v'/><graph name='g' width='24' height='12'/>&lt;"
        );
        assert_eq!(r.align, 0);
        assert_eq!(number(0.001), "0.001");
        assert_eq!(number(1.5), "1.5");
        assert_eq!(number(1. / 3.), "0.333333");
    }
}
