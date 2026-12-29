// SPDX-License-Identifier: MPL-2.0
//! Text of the older generation: Shift-JIS with marks for size, colour, pace, readings
//! and places where the reader has to go on, and its places on the page.

use serde::{Deserialize, Serialize};

/// Characters that may stand past the end of a line, but not at the start of one.
const HANGING: &str = "。、，．・…ー：；？！］”　）」』";
/// Characters that a name may have.
pub const NAME: usize = 6;
/// Ticks that a character takes to appear.
pub const FADE: f32 = 16.0;
/// Colours by number.
const COLORS: [[u8; 3]; 18] = [
    [255, 255, 255],
    [192, 192, 192],
    [96, 96, 96],
    [0, 0, 0],
    [64, 64, 255],
    [64, 255, 64],
    [255, 64, 64],
    [64, 255, 255],
    [255, 255, 64],
    [255, 64, 255],
    [255, 255, 192],
    [160, 160, 255],
    [160, 255, 160],
    [255, 160, 160],
    [160, 255, 255],
    [255, 160, 255],
    [255, 192, 96],
    [128, 96, 64],
];

pub fn color(number: i32) -> [u8; 3] {
    let color = usize::try_from(number).ok().and_then(|at| COLORS.get(at));
    color.copied().unwrap_or(COLORS[0])
}

/// The names of the main character, which scripts leave open.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Names {
    pub family: String,
    pub family_reading: String,
    pub given: String,
    pub given_reading: String,
    pub nick: String,
    pub nick_reading: String,
}

/// Puts names where a text leaves them open: `*nl` the family name, `*nf` the given
/// name, `*nn` the nickname, each with `k` for its reading and a digit for one of its
/// characters. `*h2` is how someone else is called, which the story changes.
pub fn fill(text: &str, names: &Names, close: bool) -> String {
    let mut out = String::new();
    let mut rest = text;
    while let Some(at) = rest.find('*') {
        out.push_str(&rest[..at]);
        rest = &rest[at + 1..];
        if let Some(after) = rest.strip_prefix("h2") {
            out.push_str(if close { "愛佳" } else { "小牧" });
            rest = after;
            continue;
        }
        let all = [
            ("nlk", &names.family_reading),
            ("nfk", &names.given_reading),
            ("nnk", &names.nick_reading),
            ("nl", &names.family),
            ("nf", &names.given),
            ("nn", &names.nick),
        ];
        let found = all
            .iter()
            .find_map(|(mark, name)| Some((rest.strip_prefix(mark)?, *name)));
        let Some((after, name)) = found else {
            out.push('*');
            continue;
        };
        rest = after;
        let digit = rest.chars().next().and_then(|sign| sign.to_digit(10));
        match digit {
            Some(digit @ 1..=6) => {
                rest = &rest[1..];
                out.extend(name.chars().nth(digit as usize - 1));
            }
            _ => out.push_str(name),
        }
    }
    out + rest
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Look {
    /// 0 is the usual size.
    pub size: i32,
    pub color: i32,
    /// Hundredths of the usual pace; 0 is all at once.
    pub pace: i32,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Item {
    Glyph(char, Look),
    /// Characters with their reading above, or with dots.
    Ruby(Vec<char>, Vec<char>, Look),
    Line,
    /// The reader has to go on before the rest.
    Stop,
    /// Nothing comes for so many ticks.
    Rest(i32),
}

struct Parser<'a> {
    text: &'a str,
    out: Vec<Item>,
}

impl Parser<'_> {
    fn next(&mut self) -> Option<char> {
        let next = self.text.chars().next()?;
        self.text = &self.text[next.len_utf8()..];
        Some(next)
    }

    fn number(&mut self) -> i32 {
        let end = self.text.find(|sign: char| !sign.is_ascii_digit());
        let (number, rest) = self.text.split_at(end.unwrap_or(self.text.len()));
        self.text = rest.strip_prefix(' ').unwrap_or(rest);
        number.parse().unwrap_or(0)
    }

    /// Up to one of these signs, which is taken too.
    fn until(&mut self, signs: &[char]) -> (Vec<char>, Option<char>) {
        let mut out = Vec::new();
        while let Some(sign) = self.next() {
            match sign {
                sign if signs.contains(&sign) => return (out, Some(sign)),
                '\\' => out.extend(self.next()),
                '^' => out.push(' '),
                '~' => out.push(','),
                sign => out.push(sign),
            }
        }
        (out, None)
    }

    /// A mark in angle brackets. Text inside of it goes on with what the mark says.
    fn mark(&mut self, look: Look, depth: usize) {
        let mut look = look;
        let mark = self.next();
        self.text = self.text.strip_prefix(' ').unwrap_or(self.text);
        match mark {
            Some('f' | 'F') => look.size = self.number(),
            Some('c' | 'C') => look.color = self.number(),
            Some('s' | 'S') => look.pace = 100 - self.number().clamp(0, 10) * 10,
            Some('w' | 'W') => {
                let ticks = self.number() * 2;
                self.out.push(Item::Rest(ticks));
            }
            Some('r' | 'R') => {
                let (base, end) = self.until(&['|', '>']);
                let reading = match end {
                    Some('|') => self.until(&['>']).0,
                    _ => Vec::new(),
                };
                self.out.push(Item::Ruby(base, reading, look));
                return;
            }
            Some('a' | 'A') => {
                let (base, _) = self.until(&['>']);
                for one in base {
                    self.out.push(Item::Ruby(vec![one], vec!['・'], look));
                }
                return;
            }
            Some('d' | 'D') => {
                self.number();
            }
            _ => {}
        }
        self.run(look, depth + 1);
    }

    fn run(&mut self, look: Look, depth: usize) {
        while let Some(sign) = self.next() {
            match sign {
                '<' if depth < 16 => self.mark(look, depth),
                '>' if depth > 0 => return,
                '\\' => match self.next() {
                    Some('n') => self.out.push(Item::Line),
                    Some('k') => self.out.push(Item::Stop),
                    Some(sign) => self.out.push(Item::Glyph(sign, look)),
                    None => {}
                },
                '\n' => self.out.push(Item::Line),
                '\r' => {}
                '^' => self.out.push(Item::Glyph(' ', look)),
                '~' => self.out.push(Item::Glyph(',', look)),
                sign => self.out.push(Item::Glyph(sign, look)),
            }
        }
    }
}

pub fn parse(text: &str) -> Vec<Item> {
    let mut parser = Parser {
        text,
        out: Vec::new(),
    };
    let look = Look {
        size: 0,
        color: 0,
        pace: 100,
    };
    parser.run(look, 0);
    parser.out
}

/// Where text goes and how large it is.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Format {
    pub size: f32,
    /// Added to the width of characters, and to the height of lines.
    pub pitch: [f32; 2],
    pub width: f32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Placed {
    pub character: char,
    /// Left and top, from the start of the text.
    pub at: [f32; 2],
    pub size: f32,
    pub color: i32,
    /// Units of the usual pace before it comes, from the last stop on.
    pub time: f32,
    /// Stops before it.
    pub part: usize,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Block {
    pub placed: Vec<Placed>,
    /// Units that each part takes. There is one part more than stops.
    pub parts: Vec<f32>,
    /// Where the next character would be after each part.
    pub ends: Vec<[f32; 2]>,
    pub height: f32,
}

/// Half as wide are the characters that Shift-JIS writes in one byte.
pub fn width(character: char, size: f32) -> f32 {
    let half = character.is_ascii() || matches!(character, '\u{ff61}'..='\u{ff9f}');
    if half { size / 2.0 } else { size }
}

/// Gives each character its place. Ticks of rests count `pace` units each.
pub fn block(items: &[Item], format: &Format, pace: f32) -> Block {
    let size = |look: &Look| match look.size {
        0 => format.size,
        size => size as f32,
    };
    let line = format.size + format.pitch[1];
    let mut out = Block::default();
    let ([mut x, mut y], mut time) = ([0.0f32; 2], 0.0f32);
    for (index, item) in items.iter().enumerate() {
        let (base, reading, look) = match item {
            Item::Line => {
                (x, y) = (0.0, y + line);
                continue;
            }
            // A stop where everything ends is told by the script anyway.
            Item::Stop => {
                if items[index + 1..]
                    .iter()
                    .any(|item| !matches!(item, Item::Stop))
                {
                    out.parts.push(time);
                    out.ends.push([x, y]);
                    time = 0.0;
                }
                continue;
            }
            Item::Rest(ticks) => {
                time += *ticks as f32 * pace;
                continue;
            }
            Item::Glyph(character, look) => (std::slice::from_ref(character), &[][..], look),
            Item::Ruby(base, reading, look) => (&base[..], &reading[..], look),
        };
        let size = size(look);
        let step = |character: char| width(character, size) + format.pitch[0];
        let wide: f32 = base.iter().map(|character| step(*character)).sum();
        let hangs = matches!(base, [one] if HANGING.contains(*one));
        // Half a pixel, so that adding up widths cannot break a line that just fits.
        if x > 0.0 && x + wide > format.width + 0.5 && !hangs {
            (x, y) = (0.0, y + line);
        }
        let (start, part, first) = (x, out.parts.len(), time);
        for character in base {
            out.placed.push(Placed {
                character: *character,
                at: [x, y + format.size - size],
                size,
                color: look.color,
                time,
                part,
            });
            x += step(*character);
            time += look.pace as f32 / 100.0;
        }
        let small = format.size * 16.0 / 34.0;
        let length: f32 = reading.iter().map(|one| width(*one, small)).sum();
        let mut at = start + (x - start - length) / 2.0;
        for character in reading {
            out.placed.push(Placed {
                character: *character,
                at: [at, y - small],
                size: small,
                color: look.color,
                time: first,
                part,
            });
            at += width(*character, small);
        }
        out.height = y + line;
    }
    out.parts.push(time);
    out.ends.push([x, y]);
    out
}

/// Whether a text ends where the reader has to go on.
pub fn ends_with_stop(items: &[Item]) -> bool {
    matches!(items.last(), Some(Item::Stop))
}

/// Text without its marks, for lists.
pub fn plain(items: &[Item]) -> String {
    let mut out = String::new();
    for item in items {
        match item {
            Item::Glyph(character, _) => out.push(*character),
            Item::Ruby(base, ..) => out.extend(base),
            _ => {}
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names() -> Names {
        Names {
            family: "山田".into(),
            family_reading: "やまだ".into(),
            given: "太郎".into(),
            given_reading: "たろう".into(),
            nick: "たろ".into(),
            nick_reading: "タロ".into(),
        }
    }

    #[test]
    fn names_are_filled_in() {
        let fill = |text| fill(text, &names(), false);
        assert_eq!(fill("*nl*nf！"), "山田太郎！");
        assert_eq!(fill("*nlk、*nfk1"), "やまだ、た");
        assert_eq!(fill("2*3 *h2 *nn9"), "2*3 小牧 たろ9");
    }

    #[test]
    fn marks_are_read() {
        let items = parse("あ<c 6 い<f 20 う>え>お\\k<r 漢字|かんじ>\\n\\<<w 15>~^");
        let look = |color, size| Look {
            size,
            color,
            pace: 100,
        };
        let expected = [
            Item::Glyph('あ', look(0, 0)),
            Item::Glyph('い', look(6, 0)),
            Item::Glyph('う', look(6, 20)),
            Item::Glyph('え', look(6, 0)),
            Item::Glyph('お', look(0, 0)),
            Item::Stop,
            Item::Ruby(vec!['漢', '字'], "かんじ".chars().collect(), look(0, 0)),
            Item::Line,
            Item::Glyph('<', look(0, 0)),
            Item::Rest(30),
            Item::Glyph(',', look(0, 0)),
            Item::Glyph(' ', look(0, 0)),
        ];
        assert_eq!(items, expected);
        assert_eq!(plain(&items), "あいうえお漢字<, ");
        // Marks that do not end, and a lone backslash.
        assert_eq!(plain(&parse("<c 3 あ<r い\\")), "あい");
    }

    #[test]
    fn lines_break_and_parts_are_counted() {
        let format = Format {
            size: 10.0,
            pitch: [0.0, 5.0],
            width: 30.0,
        };
        let out = block(&parse("あいう。え\\kおab<w 2>c\\k"), &format, 1.0);
        let at: Vec<_> = out
            .placed
            .iter()
            .map(|one| (one.character, one.at))
            .collect();
        assert_eq!(at[3], ('。', [30.0, 0.0]), "it hangs");
        assert_eq!(at[4], ('え', [0.0, 15.0]));
        assert_eq!(at[5], ('お', [10.0, 15.0]));
        assert_eq!(at[7], ('b', [25.0, 15.0]));
        assert_eq!(at[8], ('c', [0.0, 30.0]));
        // The stop at the very end does not count.
        assert_eq!(out.parts, [5.0, 3.0 + 4.0 + 1.0]);
        assert_eq!(out.ends[0], [10.0, 15.0]);
        assert_eq!((out.placed[8].time, out.placed[8].part), (7.0, 1));
        assert_eq!(out.height, 45.0);
    }
}
