//! Statements and expressions of AIWIN, the engine of 臭作, 鬼作, 禿作 and
//! 河原崎家の一族. Its scripts hold two flags in a byte, and drawing and sound
//! are statements of their own.

use crate::engine::{Boxed, Engine, Param, Params, R};
use crate::games::{self, aiwin};
use crate::memory::DATA;
use crate::profile::Game;
use crate::script::calculate;

/// Longest menu, and how many there are.
const ENTRIES: usize = 100;
const MENUS: usize = 5;

/// An entry of a menu: its condition or zero, and its text.
pub(crate) type Entry = (u32, u32);

impl Engine {
    /// The later titles count addresses from the free part of the variables,
    /// and swap the operators for bytes and words.
    fn is_late(&self) -> bool {
        matches!(self.p.family, Game::Kisaku | Game::Kawarazakike)
    }
    fn heap_place(&self, var: u8, by: i64) -> Option<usize> {
        let base = if var < 26 {
            self.m.long(var.into()) as usize
        } else {
            0
        };
        let first = if self.is_late() {
            self.p.layout.heap
        } else {
            0
        };
        self.m.place(first + base, by, 1)
    }
    /// A byte that ends a list of values.
    fn ends(&self, b: u8) -> bool {
        b == 0xff || b == 0xfe && self.p.family == Game::Kawarazakike
    }

    pub(crate) fn value_aiwin(&mut self) -> R<u32> {
        let mut stack: Vec<u32> = Vec::new();
        loop {
            let op = self.byte()?;
            let mut pop = || stack.pop().unwrap_or(0);
            let v = match op {
                0xff => break,
                0..=0x7f => op.into(),
                0x80..=0x9f => {
                    if op < 0x80 + 26 {
                        self.m.long(usize::from(op - 0x80))
                    } else {
                        0
                    }
                }
                0xa0..=0xdf => {
                    let i = i64::from(pop() as i32);
                    let words = (op >= 0xc0) != self.is_late();
                    let place = self.heap_place(op & 31, if words { i * 2 } else { i });
                    match place {
                        Some(at) if words => self.m.u16(at).into(),
                        Some(at) => self.m.u8(at).into(),
                        None => {
                            self.note("a script reads outside its memory");
                            0
                        }
                    }
                }
                0xe1 => {
                    let b = pop();
                    pop().saturating_sub(b)
                }
                0xe5 => {
                    let range = self.short()?;
                    self.random(range.into())
                }
                0xe0..=0xf0 => {
                    let b = pop();
                    calculate(op, pop(), b)
                }
                0xf1 => self.short()?.into(),
                0xf2 => self.wide()?,
                0xf3 => {
                    let i = self.short()?;
                    self.m.half(i.into()).into()
                }
                0xf4 => self.m.half(pop() as usize).into(),
                0xf6 => {
                    let i = self.short()?;
                    self.m.word(i.into()).into()
                }
                0xf7 => self.m.word(pop() as usize).into(),
                0xf8 => {
                    let i = self.short()?;
                    self.m.system_word(i.into()).into()
                }
                0xf9 => self.m.system_word(pop() as usize).into(),
                _ => return self.fault(format!("the operator {op:02x} is not known")),
            };
            stack.push(v);
        }
        if stack.len() != 1 {
            self.note("an expression has no single value");
        }
        Ok(stack.pop().unwrap_or(0))
    }
    pub(crate) fn params_aiwin(&mut self) -> R<Params> {
        let mut p = Params::default();
        loop {
            let b = self.byte_ahead()?;
            if self.ends(b) {
                self.byte()?;
                return Ok(p);
            }
            p.list.push(if b == 0xf5 {
                self.byte()?;
                let mut text = Vec::new();
                loop {
                    match self.byte()? {
                        0xff => break,
                        b => text.push(b),
                    }
                }
                text.retain(|&b| b != 0);
                Param::Text(text)
            } else {
                Param::Number(self.value_aiwin()?)
            });
        }
    }
    fn list_aiwin(&mut self, first: usize, mut f: impl FnMut(&mut Self, usize, u32) -> bool) -> R {
        let mut i = first;
        loop {
            let v = self.value_aiwin()?;
            if !f(self, i, v) {
                self.note(format!("there is no variable {i}"));
            }
            i = i.wrapping_add(1);
            let b = self.byte_ahead()?;
            if self.ends(b) {
                self.byte()?;
                return Ok(());
            }
        }
    }

    pub(crate) fn exec_aiwin(&mut self) -> Boxed<'_> {
        Box::pin(async move {
            if self.sc.depth >= 128 {
                return self.fault("calls are too deep");
            }
            self.sc.depth += 1;
            while !self.restart && self.step_aiwin().await? {
                if let Some(name) = self.sc.next.take() {
                    self.load_script(&name)?;
                    self.sc.ip = 0;
                }
            }
            self.sc.depth -= 1;
            Ok(())
        })
    }
    async fn step_aiwin(&mut self) -> R<bool> {
        let sc = &self.sc;
        if sc.base == DATA && sc.loaded && sc.ip >= sc.size {
            return Ok(false);
        }
        self.count().await?;
        let op = self.byte()?;
        match op {
            0xff => return Ok(false),
            0 => {
                let text = self.text_aiwin()?;
                Box::pin(aiwin::draw(self, &text)).await?;
            }
            1 => self.sc.ip = self.wide()? as usize,
            2 => {
                let p = self.params_aiwin()?;
                self.run_util(&p).await?;
            }
            3 => {
                let p = self.params_aiwin()?;
                self.sc.next = Some(p.s(0).to_vec());
            }
            4 => {
                let p = self.params_aiwin()?;
                match p.or(1, 0) {
                    0 => self.call_aiwin(p.s(0)).await?,
                    // Procedures of this script stay where they are.
                    at => self.run_resident(p.s(0), at as usize).await?,
                }
            }
            5 | 6 => {
                let i = if op == 5 {
                    self.short()?.into()
                } else {
                    self.value_aiwin()?
                };
                self.list_aiwin(i as usize, |e, i, v| e.m.set_half(i, v.min(15) as u8))?;
            }
            7 => {
                let i = self.byte()?;
                let v = self.value_aiwin()?;
                if i >= 26 {
                    return self.fault(format!("there is no variable {i}"));
                }
                self.m.set_long(i.into(), v);
            }
            8 | 9 => {
                let var = self.byte()?;
                let first = self.value_aiwin()? as i32;
                let size = if op == 8 { 1 } else { 2 };
                // Counted from here on, so that it can also go back.
                self.list_aiwin(0, |e, i, v| {
                    let by = i64::from(first.wrapping_add(i as i32)) * size;
                    let place = e.heap_place(var, by);
                    if let Some(at) = place {
                        let most = if size == 1 { 0xff } else { 0xffff };
                        let v = if e.is_late() { v.min(most) } else { v };
                        e.m.put(at, &v.to_le_bytes()[..size as usize]);
                    }
                    place.is_some()
                })?;
            }
            0x0a..=0x0d => {
                let i = if op & 1 == 0 {
                    self.short()?.into()
                } else {
                    self.value_aiwin()?
                };
                let system = op >= 0x0c;
                self.list_aiwin(i as usize, |e, i, v| {
                    let v = v.min(0xffff);
                    if system {
                        e.m.set_system_word(i, v)
                    } else {
                        e.m.set_word(i, v)
                    }
                    true
                })?;
            }
            0x10 => {
                let v = self.value_aiwin()?;
                let to = self.wide()?;
                if v != 1 {
                    self.sc.ip = to as usize;
                }
            }
            0x11 => {
                let no = self.value_aiwin()? as usize;
                let end = self.wide()? as usize;
                let place = Some((self.sc.base, self.sc.ip));
                match self.sc.procedures.get_mut(no) {
                    Some(t) => *t = place,
                    None => return self.fault(format!("procedure {no} is out of range")),
                }
                self.sc.ip = end;
            }
            0x12 => {
                let p = self.params_aiwin()?;
                self.call(p.u(0)).await?;
            }
            0x13 => self.define_menu()?,
            0x14 => {
                let p = self.params_aiwin()?;
                self.choose_aiwin(&p).await?;
            }
            0x0e | 0x0f | 0x15 | 0x16 | 0x20..=0x34 => {
                let p = match (op, self.p.family) {
                    // Only one title has values here.
                    (0x22, g) if g != Game::Kawarazakike => Params::default(),
                    (0x21, _) => Params::default(),
                    _ => self.params_aiwin()?,
                };
                let known = Box::pin(aiwin::statement(self, op, &p)).await?;
                if !known {
                    self.missing(format!("statement {op:02x}({})", p.or(0, 0)));
                } else if p.lack.get() {
                    self.note(format!("statement {op:02x} has other values than expected"));
                }
            }
            0x35 | 0x37 => {
                self.wide()?;
                self.missing(format!("statement {op:02x}"));
            }
            0xfe => {}
            _ => self.note(format!("the statement {op:02x} is not known")),
        }
        Ok(true)
    }
    /// Text of whole characters, up to a byte that no character begins with.
    fn text_aiwin(&mut self) -> R<Vec<u8>> {
        let end = if self.is_late() { 0 } else { 0xff };
        let mut text = Vec::new();
        loop {
            let b = self.byte()?;
            if b == end {
                return Ok(text);
            }
            text.push(b);
            // Letters of half width stand in pairs, too.
            let more = if self.options.encoding == crysirror_system35::io::Encoding::Utf8 {
                self.char_size(b) - 1
            } else {
                1
            };
            for _ in 0..more {
                let b = self.byte()?;
                if b == end {
                    return Ok(text);
                }
                text.push(b);
            }
        }
    }
    async fn call_aiwin(&mut self, name: &[u8]) -> R {
        let kept = (self.sc.base, self.sc.ip, self.m.script());
        (self.sc.base, self.sc.ip) = (DATA, 0);
        self.load_script(name)?;
        self.exec_aiwin().await?;
        if !self.restart {
            (self.sc.base, self.sc.ip) = (kept.0, kept.1);
            self.load_script(&kept.2)?;
        }
        Ok(())
    }

    fn define_menu(&mut self) -> R {
        let no = self.value_aiwin()? as usize;
        self.sc.ip = self.wide()? as usize;
        let count = usize::from(self.byte()?);
        if no >= MENUS || count > ENTRIES {
            return self.fault(format!("menu {no} with {count} entries is out of range"));
        }
        let mut entries = Vec::new();
        for _ in 0..count {
            entries.push((self.wide()?, self.wide()?));
        }
        let menus = &mut self.own.aiwin.menus;
        menus.resize(MENUS, Vec::new());
        menus[no] = entries;
        Ok(())
    }
    /// The number of the entry goes to a variable, counted from one.
    async fn choose_aiwin(&mut self, p: &Params) -> R {
        let menu = self
            .own
            .aiwin
            .menus
            .get(p.u(0))
            .cloned()
            .unwrap_or_default();
        let kept = self.sc.ip;
        let mut shown = Vec::new();
        for (i, (condition, text)) in menu.into_iter().enumerate() {
            let there = condition == 0 || {
                self.sc.ip = condition as usize;
                self.value_aiwin()? != 0
            };
            if there {
                shown.push((i as u32 + 1, text as usize));
            }
        }
        let taken = Box::pin(games::aiwin::choose(self, &shown, p.or(1, 0))).await?;
        self.m.set_long(21, taken);
        self.sc.ip = kept;
        Ok(())
    }
    /// Run the text of an entry, which is code in the script.
    pub(crate) fn run_entry(&mut self, at: usize) -> Boxed<'_> {
        let base = self.sc.base;
        self.call_place(Some((base, at)))
    }
}
