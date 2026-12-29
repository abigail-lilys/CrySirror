//! Scenario pages: commands with their operands, and the call stack.
//!
//! A page begins with the address that an unanswered menu goes to. Commands
//! are single bytes. The versions share the byte code, but the operands of a
//! letter changed from version to version and sometimes from game to game.

use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;

use crate::title::{Game, Title};
use crysirror_system35::io::Encoding;

/// First address of the code of a page.
pub const START: usize = 2;

/// Operands of a command, one letter for each: `c` an expression, `d` a byte,
/// `w` an address, `s` a string that ends in a colon or stands in quotes, `t`
/// the target of an assignment, `o` a bit command's variable or expression.
pub fn operands(title: &Title, command: u8) -> Option<&'static str> {
    let game = title.game;
    let common = match command {
        b'!' => "tc",
        b'{' if title.version == 3 => "cw",
        b'{' | b'&' | b'%' => "c",
        b'}' | b']' | b'A' | b'F' | b'R' => "",
        b'@' | b'\\' => "w",
        // The closing one of a pair has no operand.
        b'$' => "w",
        b'[' => "ddw",
        b':' => "cddw",
        b'S' | b'X' => "d",
        _ => "?",
    };
    if common != "?" {
        return Some(common);
    }
    let own = match (game, command) {
        (Game::Rance4 | Game::Rance4Opt, _) => match command {
            b'B' | b'V' => "dc",
            b'D' | b'W' | b'Z' => "ccc",
            b'E' => "cccccc",
            b'I' => "cc",
            _ => "?",
        },
        (Game::Rance3, b'I') => "ccd",
        (Game::Toushin2, _) => match command {
            b'B' | b'N' => "cc",
            b'I' | b'T' | b'Z' => "ccc",
            b'P' => "c",
            _ => "?",
        },
        (Game::NiseNaguri | Game::GakuenKing, _) => match command {
            b'B' | b'N' | b'J' => "cc",
            b'T' | b'I' | b'W' | b'Z' => "ccc",
            b'P' => "c",
            _ => "?",
        },
        _ => "?",
    };
    if own != "?" {
        return Some(own);
    }
    Some(match (title.version, command) {
        (1, b'G' | b'L' | b'P' | b'Q') => "d",
        (1, b'U') => "dd",
        (1, b'Y' | b'Z') => "cc",
        (1, _) => return None,
        (2, b'B') => "ccccccc",
        (2, b'D') => "cccccccc",
        (2, b'E' | b'I' | b'O' | b'T') => "ccc",
        (2, b'L' | b'P' | b'Q') => "d",
        (2, b'V') => "dccccccccccccccccccccccccccccc",
        (2, b'W') => "cccc",
        (2, b'K') => "",
        (3, b'B') => "dcccccc",
        (3, b'E' | b'I') => "cccccc",
        (3, b'K') => "d",
        (3, b'L' | b'Q') => "c",
        (3, b'N') => "dcc",
        (3, b'O') => "o",
        (3, b'P') => "cccc",
        (3, b'T' | b'V') => "cc",
        (3, b'W') => "ccc",
        (_, b'G') => "c",
        (_, b'H') => "dc",
        (_, b'M') => "s",
        (2.., b'J' | b'N' | b'U' | b'Y' | b'Z') => "cc",
        _ => return None,
    })
}

/// Length of a character by its first byte.
pub fn width(encoding: Encoding, first: u8) -> usize {
    match (encoding, first) {
        (_, 0..=0x7f) => 1,
        (Encoding::Sjis, 0x80 | 0xa0..=0xdf) => 1,
        (Encoding::Sjis | Encoding::Gbk, _) => 2,
        (Encoding::Utf8, ..=0xbf) => 1,
        (Encoding::Utf8, ..=0xdf) => 2,
        (Encoding::Utf8, ..=0xef) => 3,
        (Encoding::Utf8, _) => 4,
    }
}

/// Text starts with a space or with a byte above ASCII.
pub fn is_text(byte: u8) -> bool {
    byte == b' ' || byte & 0x80 != 0
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Call {
    /// A page call, or a label call inside a page.
    pub page_call: bool,
    pub page: usize,
    pub at: usize,
}

type Read = dyn Fn(&str, usize) -> Option<Arc<[u8]>>;

pub struct Script {
    /// Name of volume A.
    volume: String,
    read: Rc<Read>,
    pages: HashMap<usize, Arc<[u8]>>,
    data: Arc<[u8]>,
    pub page: usize,
    pub at: usize,
    /// Where the current command begins.
    pub command_at: usize,
    pub calls: Vec<Call>,
}

/// Evaluate an expression: numbers and variables, then operators, then 7F.
pub fn expression(
    version: u8,
    vars: &[u16],
    mut next: impl FnMut() -> Result<u8, String>,
) -> Result<u16, String> {
    let mut stack: Vec<u32> = Vec::with_capacity(8);
    let wide = |d: u8, low: u8| usize::from(d & 0x3f) << 8 | usize::from(low);
    let var = |i: usize| u32::from(vars.get(i).copied().unwrap_or(0));
    loop {
        let d = next()?;
        let value = match d {
            0x80..=0xbf => var(usize::from(d & 0x3f)),
            0xc0..=0xff => var(wide(d, next()?)),
            0..=0x3f => wide(d, next()?) as u32,
            0x7f => break,
            0x40..=0x76 => u32::from(d & 0x3f),
            0x77 if version == 1 => 0x37,
            _ => {
                let (Some(b), Some(a)) = (stack.pop(), stack.pop()) else {
                    return Err("an operator without operands".into());
                };
                match d {
                    0x77 => (a * b).min(65535),
                    // Division came with System 2 and moved the product.
                    0x78 if version == 1 => (a * b).min(65535),
                    0x78 => a.checked_div(b).unwrap_or(65535),
                    0x79 => (a + b).min(65535),
                    0x7a => a.saturating_sub(b),
                    0x7b => u32::from(a == b),
                    0x7c => u32::from(a < b),
                    0x7d => u32::from(a > b),
                    _ => u32::from(a != b),
                }
            }
        };
        if stack.len() == 256 {
            return Err("an endless expression".into());
        }
        stack.push(value);
    }
    match stack[..] {
        [v] => Ok(v as u16),
        _ => Err("an incomplete expression".into()),
    }
}

impl Script {
    pub fn new(volume: &str, read: Rc<Read>) -> Self {
        Self {
            volume: volume.into(),
            read,
            pages: HashMap::new(),
            data: Arc::new([]),
            page: 0,
            at: START,
            command_at: START,
            calls: Vec::new(),
        }
    }
    /// Go on with the pages of another volume. The current page stays.
    pub fn switch(&mut self, volume: &str) {
        self.volume = volume.into();
        self.pages.clear();
    }
    fn fault(&self, what: &str) -> String {
        format!("page {} at {:#06x}: {what}", self.page, self.command_at)
    }
    fn read_page(&mut self, page: usize) -> Result<Arc<[u8]>, String> {
        let data = match self.pages.get(&page) {
            Some(d) => d.clone(),
            None => {
                let d = (self.read)(&self.volume, page + 1)
                    .ok_or_else(|| self.fault(&format!("page {page} is missing")))?;
                self.pages.insert(page, d.clone());
                d
            }
        };
        Ok(data)
    }
    pub(crate) fn saved_place(&mut self, page: usize, at: usize) -> bool {
        self.read_page(page).is_ok_and(|data| (START..data.len()).contains(&at))
    }
    pub fn go(&mut self, page: usize, at: usize) -> Result<(), String> {
        self.data = self.read_page(page)?;
        self.page = page;
        self.jump(at);
        Ok(())
    }
    pub fn jump(&mut self, at: usize) {
        self.at = at;
        self.command_at = at;
    }
    /// The address for a menu that was left without a choice.
    pub fn default_address(&self) -> usize {
        match self.data[..] {
            [a, b, ..] => usize::from(u16::from_le_bytes([a, b])),
            _ => START,
        }
    }
    pub fn byte(&mut self) -> Result<u8, String> {
        let b = self.data.get(self.at).copied();
        self.at += 1;
        b.ok_or_else(|| self.fault("the page ends inside a command"))
    }
    pub fn word(&mut self) -> Result<usize, String> {
        Ok(usize::from(self.byte()?) | usize::from(self.byte()?) << 8)
    }
    pub fn command(&mut self) -> Result<u8, String> {
        if self.page == 0 && self.at == START && self.data.get(2..5) == Some(b"REV") {
            self.at = 5;
        }
        self.command_at = self.at;
        if self.at < START {
            return Err(self.fault("a jump into the head of the page"));
        }
        self.byte()
    }
    pub fn unknown(&self, command: u8) -> String {
        let name = if command.is_ascii_graphic() {
            format!("{:?}", command as char)
        } else {
            format!("{command:#04x}")
        };
        self.fault(&format!("unknown command {name}"))
    }
    pub fn value(&mut self, title: &Title, vars: &[u16]) -> Result<u16, String> {
        let v = expression(title.version, vars, || self.byte());
        v.map_err(|e| {
            if e.starts_with("page") {
                e
            } else {
                self.fault(&e)
            }
        })
    }
    /// The variable of an assignment.
    pub fn target(&mut self) -> Result<usize, String> {
        let d = self.byte()?;
        Ok(if (0x80..=0xbf).contains(&d) {
            usize::from(d & 0x3f)
        } else {
            usize::from(d & 0x3f) << 8 | usize::from(self.byte()?)
        })
    }
    /// The variable an expression names.
    pub fn reference(&mut self) -> Result<usize, String> {
        let d = self.byte()?;
        let v = match d {
            0x80..=0xbf => usize::from(d & 0x3f),
            0xc0.. => usize::from(d & 0x3f) << 8 | usize::from(self.byte()?),
            _ => return Err(self.fault("a variable is expected")),
        };
        if self.byte()? != 0x7f {
            return Err(self.fault("a lone variable is expected"));
        }
        Ok(v)
    }
    /// A string in quotes, whose first one was read. A backslash guards the
    /// next character.
    pub fn quoted(&mut self, encoding: Encoding, quote: u8) -> Result<Vec<u8>, String> {
        let mut out = Vec::new();
        loop {
            let mut c = self.byte()?;
            if c == quote {
                return Ok(out);
            }
            if c == b'\\' {
                c = self.byte()?;
            }
            out.push(c);
            for _ in 1..width(encoding, c) {
                out.push(self.byte()?);
            }
        }
    }
    /// The string of `M`.
    pub fn string(&mut self, encoding: Encoding) -> Result<Vec<u8>, String> {
        let mut d = self.byte()?;
        if matches!(d, b'\'' | b'"') {
            return self.quoted(encoding, d);
        }
        let mut out = Vec::new();
        while d != b':' {
            out.push(d);
            d = self.byte()?;
        }
        Ok(out)
    }
    /// A run of text whose first byte was read.
    pub fn text(&mut self, encoding: Encoding, first: u8) -> Result<Vec<u8>, String> {
        let mut out = Vec::new();
        let mut c = first;
        while is_text(c) {
            out.push(c);
            for _ in 1..width(encoding, c) {
                out.push(self.byte()?);
            }
            match self.data.get(self.at) {
                Some(&next) => c = next,
                None => return Ok(out),
            }
            self.at += 1;
        }
        self.at -= 1;
        Ok(out)
    }

    /// Read past the operands of a command. `open` is whether a menu line is
    /// open, which `$` toggles.
    pub fn skip(
        &mut self,
        title: &Title,
        encoding: Encoding,
        command: u8,
        open: &mut bool,
    ) -> Result<(), String> {
        if matches!(command, b'\'' | b'"') {
            return self.quoted(encoding, command).map(drop);
        }
        if is_text(command) {
            self.at += width(encoding, command) - 1;
            return Ok(());
        }
        if command == b'$' {
            *open = !*open;
            if !*open {
                return Ok(());
            }
        }
        let list = operands(title, command).ok_or_else(|| self.unknown(command))?;
        for o in list.bytes() {
            match o {
                b'c' => drop(self.value(title, &[])?),
                b'd' => drop(self.byte()?),
                b'w' => drop(self.word()?),
                b't' => drop(self.target()?),
                b's' => drop(self.string(encoding)?),
                _ => {
                    if self.value(title, &[])? == 0 {
                        self.value(title, &[])?;
                    } else {
                        self.reference()?;
                    }
                }
            }
        }
        Ok(())
    }
    /// Go behind the end of a block whose condition is false. Only System 3
    /// keeps the address of the end.
    pub fn leave_block(&mut self, title: &Title, encoding: Encoding) -> Result<(), String> {
        let (mut depth, mut open) = (0, false);
        loop {
            let command = self.command()?;
            match command {
                b'{' => depth += 1,
                b'}' if depth == 0 => return Ok(()),
                b'}' => depth -= 1,
                _ => {}
            }
            self.skip(title, encoding, command, &mut open)?;
        }
    }

    pub fn call(&mut self, page_call: bool) {
        self.calls.push(Call {
            page_call,
            page: self.page,
            at: self.at,
        });
    }
    /// Take the newest call of a kind, also from below others.
    pub fn take_call(&mut self, page_call: bool) -> Option<Call> {
        let i = self.calls.iter().rposition(|c| c.page_call == page_call)?;
        Some(self.calls.remove(i))
    }
    pub fn depth(&self, page_call: bool) -> u16 {
        let n = self.calls.iter().filter(|c| c.page_call == page_call);
        n.count().min(65535) as u16
    }
    pub fn forget_calls(&mut self, page_call: bool) {
        self.calls.retain(|c| c.page_call != page_call);
    }
}

/// How a page reads as the byte code of a title: commands that were read, and
/// whether they reach its end.
pub fn read_through(title: &Title, encoding: Encoding, data: &Arc<[u8]>) -> (usize, bool) {
    let mut s = Script::new("", Rc::new(|_: &str, _: usize| None));
    s.data = data.clone();
    let end = data
        .iter()
        .rposition(|b| !matches!(b, 0 | 0x1a))
        .map_or(0, |i| i + 1);
    let (mut count, mut open) = (0, false);
    s.page = usize::MAX;
    if data.get(2..5) == Some(b"REV") {
        s.at = 5;
    }
    while s.at < end {
        let done = s
            .command()
            .and_then(|c| s.skip(title, encoding, c, &mut open));
        if done.is_err() {
            return (count, false);
        }
        count += 1;
    }
    (count, true)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn value(version: u8, bytes: &[u8]) -> Result<u16, String> {
        let mut vars = vec![0; 300];
        (vars[3], vars[260]) = (7, 9);
        let mut it = bytes.iter();
        expression(version, &vars, || it.next().copied().ok_or("end".into()))
    }

    #[test]
    fn expressions() {
        assert_eq!(value(3, &[0x45, 0x7f]), Ok(5));
        assert_eq!(value(3, &[0x01, 0x02, 0x7f]), Ok(258));
        assert_eq!(value(3, &[0x83, 0xc1, 0x04, 0x79, 0x7f]), Ok(16));
        assert_eq!(value(3, &[0x3f, 0xff, 0x3f, 0xff, 0x77, 0x7f]), Ok(65535));
        assert_eq!(value(3, &[0x49, 0x42, 0x78, 0x7f]), Ok(4));
        assert_eq!(value(3, &[0x49, 0x40, 0x78, 0x7f]), Ok(65535));
        // System 1 has no division and one more short number.
        assert_eq!(value(1, &[0x49, 0x42, 0x78, 0x7f]), Ok(18));
        assert_eq!(value(1, &[0x77, 0x7f]), Ok(55));
        assert_eq!(value(2, &[0x42, 0x43, 0x7a, 0x7f]), Ok(0));
        assert!(value(2, &[0x42, 0x43, 0x7f]).is_err());
        assert!(value(2, &[0x42, 0x79, 0x7f]).is_err());
    }

    #[test]
    fn a_false_block_is_read_past() {
        let t = Title::unknown(2);
        // ! 5 = 1, a menu line, a nested block, text with a brace in it.
        let code = b"\0\0!\x85\x41\x7f$\x10\x10\x81\x7d$\x7b\x41\x7fA\x7d \x81\x7d\x7dR";
        let page: Arc<[u8]> = Arc::from(&code[..]);
        let mut s = Script::new("A", Rc::new(move |_: &str, _: usize| Some(page.clone())));
        s.go(0, START).unwrap();
        s.leave_block(t, Encoding::Sjis).unwrap();
        assert_eq!(s.command().unwrap(), b'R');
    }

    #[test]
    fn versions_are_told_by_their_operands() {
        // G with a byte in System 1, with an expression later.
        let page: Arc<[u8]> = Arc::from(&b"\x02\0G\x05A\0\0"[..]);
        let reads = |v| read_through(Title::unknown(v), Encoding::Sjis, &page);
        assert_eq!(reads(1), (2, true));
        assert!(!reads(3).1);
    }
}
