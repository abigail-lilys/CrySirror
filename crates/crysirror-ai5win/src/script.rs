//! The statements and expressions of AI5WIN scripts.
//!
//! Scripts run right from the memory that they can write to. A place in the
//! code is a base, which is the loaded script or an address that was called,
//! and the distance from it.

use crysirror_system35::Stop;

use crate::engine::{Boxed, Engine, Key, Param, Params, R};
use crate::files::places;
use crate::games;
use crate::memory::{DATA, MENU_PLACES};
use crate::profile::{Code, Game, Store};

/// Procedures that a script can define.
pub const PROCEDURES: usize = 256;
const ARGUMENTS: usize = 4096;
/// Depth of calls that is believed.
const DEEPEST: usize = 128;

/// A place in the code: a base in memory, and the distance from it.
pub(crate) type Place = Option<(usize, usize)>;

pub(crate) struct Script {
    pub base: usize,
    pub ip: usize,
    /// Size of the script that is loaded.
    pub size: usize,
    pub loaded: bool,
    /// Its number, for reports.
    pub no: usize,
    pub depth: usize,
    pub procedures: Vec<Place>,
    pub subroutines: Vec<Place>,
    pub arguments: Vec<u32>,
    /// The script to go on with, in AIWIN.
    pub next: Option<Vec<u8>>,
}

impl Default for Script {
    fn default() -> Self {
        Self {
            base: DATA,
            ip: 0,
            size: 0,
            loaded: false,
            no: 0,
            depth: 0,
            procedures: vec![None; PROCEDURES],
            subroutines: vec![None; PROCEDURES],
            arguments: vec![0; ARGUMENTS],
            next: None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Statement {
    End,
    /// Text of full width characters, then of half width ones.
    Wide,
    Narrow,
    /// Text without a statement in front.
    Bare,
    FlagAt,
    FlagBy,
    Word,
    Long,
    BytesBy16,
    WordsBy16,
    BytesBy32,
    WordsBy32,
    LongsBy32,
    ArgumentAt,
    ArgumentBy,
    Unless,
    Jump,
    System,
    Go,
    Call,
    Choice,
    Choose,
    Procedure,
    Define,
    Util,
    Line,
    Subroutine,
    CallSubroutine,
    /// Statements that are read and change nothing.
    SkipParams,
    SkipLong,
    SkipValue,
    Nothing,
    /// Keep an address in a system long.
    KeepPlace,
    KeepProcedures,
    BringProcedures,
    /// The next entries belong to another choice.
    ChoiceGroup,
}

use Statement::*;

const CLASSIC: [Statement; 0x17] = [
    End, Wide, Narrow, FlagAt, Word, FlagBy, BytesBy16, WordsBy16, LongsBy32, WordsBy32, BytesBy32,
    Unless, Jump, System, Go, Call, Choice, Procedure, Util, Line, Define, Choose, Long,
];
const USUAL: [Statement; 0x17] = [
    End, Wide, Narrow, FlagAt, Word, FlagBy, BytesBy16, WordsBy16, LongsBy32, Unless, Jump, System,
    Go, Call, Choice, Procedure, Util, Line, Define, Choose, Long, SkipParams, SkipParams,
];
const STACKED: [Statement; 0x19] = [
    End,
    Wide,
    Narrow,
    FlagAt,
    Word,
    FlagBy,
    BytesBy16,
    WordsBy16,
    LongsBy32,
    Unless,
    Jump,
    System,
    Go,
    Call,
    Choice,
    Procedure,
    Util,
    Line,
    Define,
    Choose,
    Long,
    KeepPlace,
    SkipValue,
    KeepProcedures,
    BringProcedures,
];
const SUBROUTINES: [Statement; 0x20] = [
    End,
    Wide,
    Narrow,
    FlagAt,
    Word,
    FlagBy,
    BytesBy16,
    WordsBy16,
    LongsBy32,
    ArgumentAt,
    ArgumentBy,
    Unless,
    Jump,
    System,
    Go,
    Call,
    Choice,
    Procedure,
    Util,
    Line,
    Define,
    Choose,
    Long,
    SkipLong,
    SkipValue,
    Nothing,
    Nothing,
    SkipParams,
    Subroutine,
    CallSubroutine,
    Bare,
    SkipLong,
];
const REMAKE: [Statement; 0x20] = [
    End,
    Wide,
    Narrow,
    FlagAt,
    Word,
    FlagBy,
    BytesBy16,
    WordsBy16,
    LongsBy32,
    ArgumentAt,
    ArgumentBy,
    Unless,
    Jump,
    System,
    Go,
    Call,
    Choice,
    Procedure,
    Util,
    Line,
    Define,
    Choose,
    Long,
    KeepPlace,
    SkipValue,
    KeepProcedures,
    BringProcedures,
    ChoiceGroup,
    Subroutine,
    CallSubroutine,
    SkipLong,
    SkipLong,
];

/// The statement that a byte begins.
pub fn statement(code: Code, byte: u8) -> Statement {
    let table: &[Statement] = match code {
        Code::Classic => &CLASSIC,
        Code::Usual | Code::Aiwin => &USUAL[..0x15],
        Code::Marked => &USUAL,
        Code::Stacked => &STACKED,
        Code::Subroutines => &SUBROUTINES,
        Code::Remake => &REMAKE,
    };
    table.get(usize::from(byte)).copied().unwrap_or(Bare)
}

/// What an operator does. Smaller bytes are the numbers themselves.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Value {
    Itself,
    Word,
    WordBy16,
    ByteBy16,
    LongBy32,
    WordBy32,
    ByteBy32,
    Long,
    Two(u8),
    Random,
    Short,
    Wide,
    FlagAt,
    FlagBy,
    ArgumentAt,
    ArgumentBy,
    End,
}

fn operator(code: Code, byte: u8) -> Value {
    match (byte, code) {
        (0x80, _) => Value::Word,
        (0xa0, _) => Value::WordBy16,
        (0xc0, _) => Value::ByteBy16,
        (0xe5, _) => Value::Random,
        (0xe0..=0xf0, _) => Value::Two(byte),
        (0xf1, _) => Value::Short,
        (0xf2, _) => Value::Wide,
        (0xf3, _) => Value::FlagAt,
        (0xf4, Code::Subroutines | Code::Remake) => Value::Itself,
        (0xf5, Code::Subroutines | Code::Remake) | (0xf4, _) => Value::FlagBy,
        (0xf6, Code::Subroutines | Code::Remake) => Value::ArgumentAt,
        (0xf7, Code::Subroutines | Code::Remake) => Value::ArgumentBy,
        (0xf5, _) | (0xf9, Code::Subroutines | Code::Remake) => Value::LongBy32,
        (0xf6, Code::Classic) => Value::WordBy32,
        (0xf7, Code::Classic) => Value::ByteBy32,
        (0xf8, Code::Classic | Code::Subroutines | Code::Remake) | (0xf6, _) => Value::Long,
        (0xff, _) => Value::End,
        _ => Value::Itself,
    }
}

/// Numbers are unsigned. A division by zero gives zero.
pub(crate) fn calculate(op: u8, a: u32, b: u32) -> u32 {
    match op {
        0xe0 => a.wrapping_add(b),
        0xe1 => a.wrapping_sub(b),
        0xe2 => a.wrapping_mul(b),
        0xe3 => a.checked_div(b).unwrap_or(0),
        0xe4 => a.checked_rem(b).unwrap_or(0),
        0xe6 => u32::from(a != 0 && b != 0),
        0xe7 => u32::from(a != 0 || b != 0),
        0xe8 => a & b,
        0xe9 => a | b,
        0xea => a ^ b,
        0xeb => u32::from(a < b),
        0xec => u32::from(a > b),
        0xed => u32::from(a <= b),
        0xee => u32::from(a >= b),
        0xef => u32::from(a == b),
        _ => u32::from(a != b),
    }
}

impl Engine {
    // Bytes of the code.

    pub(crate) fn byte_ahead(&self) -> R<u8> {
        self.ahead(1).map(|b| b[0])
    }
    fn ahead(&self, size: usize) -> R<&[u8]> {
        let sc = &self.sc;
        let inside = sc.base != DATA || !sc.loaded || sc.ip + size <= sc.size;
        match self.m.get(sc.base + sc.ip, size).filter(|_| inside) {
            Some(b) => Ok(b),
            None => self.fault("the script ended in a statement"),
        }
    }
    fn take<const N: usize>(&mut self) -> R<[u8; N]> {
        let mut out = [0; N];
        out.copy_from_slice(self.ahead(N)?);
        self.sc.ip += N;
        if self.is(self.p.flags.log_on) && self.is(self.p.flags.log) {
            out.iter().for_each(|&b| self.push_log(b));
        }
        Ok(out)
    }
    pub(crate) fn byte(&mut self) -> R<u8> {
        self.take::<1>().map(|b| b[0])
    }
    pub(crate) fn short(&mut self) -> R<u16> {
        self.take().map(u16::from_le_bytes)
    }
    pub(crate) fn wide(&mut self) -> R<u32> {
        self.take().map(u32::from_le_bytes)
    }

    // Values.

    pub(crate) fn value(&mut self) -> R<u32> {
        if self.p.code == Code::Aiwin {
            return self.value_aiwin();
        }
        let code = self.p.code;
        let mut stack: Vec<u32> = Vec::new();
        loop {
            let byte = self.byte()?;
            let op = operator(code, byte);
            if op == Value::End {
                return match stack[..] {
                    [v] => Ok(v),
                    [] => {
                        self.note("an expression is empty");
                        Ok(0)
                    }
                    _ => self.fault("an expression has values left"),
                };
            }
            let Some(v) = self.operate(op, byte, &mut stack)? else {
                return self.fault("an operator has too few values");
            };
            stack.push(v);
        }
    }
    fn operate(&mut self, op: Value, byte: u8, stack: &mut Vec<u32>) -> R<Option<u32>> {
        macro_rules! pop {
            () => {
                match stack.pop() {
                    Some(v) => v,
                    None => return Ok(None),
                }
            };
        }
        Ok(Some(match op {
            Value::Itself | Value::End => byte.into(),
            Value::Word => {
                let i = self.byte()?;
                self.m.word(i.into()).into()
            }
            Value::Long => {
                let i = self.byte()?;
                self.m.long(i.into())
            }
            Value::Short => self.short()?.into(),
            Value::Wide => self.wide()?,
            Value::Two(op) => {
                let b = pop!();
                calculate(op, pop!(), b)
            }
            Value::Random => {
                let range = if self.p.fixed_random {
                    self.short()?.into()
                } else {
                    pop!()
                };
                self.random(range)
            }
            Value::FlagAt => {
                let i = self.short()?;
                self.flag_value(i.into())
            }
            Value::FlagBy => {
                let i = pop!();
                self.flag_value(i as usize)
            }
            Value::ArgumentAt => {
                let i = self.short()?;
                self.argument(i.into())
            }
            Value::ArgumentBy => {
                let i = pop!();
                self.argument(i as usize)
            }
            Value::WordBy16
            | Value::ByteBy16
            | Value::LongBy32
            | Value::WordBy32
            | Value::ByteBy32 => {
                let i = pop!();
                let var = self.byte()?;
                let (short, size) = match op {
                    Value::WordBy16 => (true, 2),
                    Value::ByteBy16 => (true, 1),
                    Value::LongBy32 => (false, 4),
                    Value::WordBy32 => (false, 2),
                    _ => (false, 1),
                };
                let base = if op == Value::ByteBy16 {
                    self.m.word(var.into()).into()
                } else {
                    self.base(short, var)
                };
                self.read_by(base, i, size)
            }
        }))
    }
    fn flag_value(&self, i: usize) -> u32 {
        if i >= self.p.layout.flag_count {
            self.note(format!("there is no flag {i}"));
        }
        self.m.flag(i).into()
    }
    fn argument(&self, i: usize) -> u32 {
        self.sc.arguments.get(i).copied().unwrap_or(0)
    }
    /// Variables count from one here. Zero means the system variables.
    fn base(&self, short: bool, var: u8) -> usize {
        let at = &self.p.layout;
        match (var, short) {
            (0, true) => at.system_words,
            (0, false) => at.system_longs,
            (v, true) => self.m.word(usize::from(v) - 1).into(),
            (v, false) => self.m.long(usize::from(v) - 1) as usize,
        }
    }
    pub(crate) fn read_by(&self, base: usize, i: u32, size: usize) -> u32 {
        let by = i64::from(i as i32) * size as i64;
        match self.m.place(base, by, size) {
            Some(at) => match size {
                1 => self.m.u8(at).into(),
                2 => self.m.u16(at).into(),
                _ => self.m.u32(at),
            },
            None => {
                self.note("a script reads outside its memory");
                0
            }
        }
    }
    fn write_by(&mut self, base: usize, i: u32, size: usize, v: u32) -> R {
        let by = i64::from(i as i32) * size as i64;
        match self.m.place(base, by, size) {
            Some(at) => {
                self.m.put(at, &v.to_le_bytes()[..size]);
                Ok(())
            }
            None => self.fault("a script writes outside its memory"),
        }
    }

    pub(crate) fn params(&mut self) -> R<Params> {
        let mut p = Params::default();
        loop {
            match self.byte()? {
                0 => return Ok(p),
                2 => p.list.push(Param::Number(self.value()?)),
                _ => {
                    let mut text = Vec::new();
                    loop {
                        match self.byte()? {
                            0 => break,
                            b => text.push(b),
                        }
                    }
                    p.list.push(Param::Text(text));
                }
            }
        }
    }

    // Loading.

    pub(crate) fn load_script(&mut self, name: &[u8]) -> R {
        let mut name = name.to_ascii_uppercase();
        name.truncate(self.p.layout.name - 1);
        let Some(data) = self.read_script(&name) else {
            let name = self.files.decode(&name);
            return Err(Stop::Fault(format!("the script {name} is missing")));
        };
        self.m.put_text(0, &name);
        if !self.m.load(0, &data) {
            return self.fault("a script is too large");
        }
        (self.sc.size, self.sc.loaded) = (data.len(), true);
        self.sc.no = self.files.script_no(&name);
        self.io.borrow_mut().report.pages.insert(self.sc.no);
        Ok(())
    }
    fn read_script(&self, name: &[u8]) -> Option<Vec<u8>> {
        let mut data = self.files.script(name)?;
        if self.p.tables {
            // The table must lead to a statement.
            if let Some(n) =
                places(&data).filter(|&n| n == data.len() || data[n] <= 0x1f || data[n] >= 0x80)
            {
                data.drain(..n);
            }
        }
        Some(data)
    }
    /// Run a script that stays in memory at another place.
    pub(crate) fn run_resident<'a>(&'a mut self, name: &'a [u8], at: usize) -> Boxed<'a> {
        Box::pin(async move {
            let Some(data) = self.read_script(name) else {
                self.note(format!("{} is missing", self.files.decode(name)));
                return Ok(());
            };
            if !self.m.load(at, &data) {
                self.note(format!("{} does not fit", self.files.decode(name)));
                return Ok(());
            }
            self.exec_at(DATA + at).await
        })
    }

    // Running.

    /// Run until the end of the code or until the script is left.
    pub(crate) fn exec(&mut self) -> Boxed<'_> {
        if self.p.code == Code::Aiwin {
            return self.exec_aiwin();
        }
        Box::pin(async move {
            if self.sc.depth >= DEEPEST {
                return self.fault("calls are too deep");
            }
            self.sc.depth += 1;
            let leave = self.p.flags.leave;
            loop {
                if self.restart {
                    break;
                }
                if self.is(leave) {
                    if self.sc.depth != 1 {
                        break;
                    }
                    self.turn(leave, false);
                    (self.sc.base, self.sc.ip) = (DATA, 0);
                }
                if !self.step().await? {
                    break;
                }
            }
            self.sc.depth -= 1;
            Ok(())
        })
    }
    /// Call code at an address.
    pub(crate) fn exec_at(&mut self, base: usize) -> Boxed<'_> {
        Box::pin(async move {
            let kept = (self.sc.base, self.sc.ip);
            (self.sc.base, self.sc.ip) = (base, 0);
            self.exec().await?;
            if !self.restart {
                (self.sc.base, self.sc.ip) = kept;
            }
            Ok(())
        })
    }
    pub(crate) fn call_place(&mut self, place: Place) -> Boxed<'_> {
        Box::pin(async move {
            let Some((base, ip)) = place else {
                return self.fault("a procedure that is not defined was called");
            };
            let kept = (self.sc.base, self.sc.ip);
            (self.sc.base, self.sc.ip) = (base, ip);
            self.exec().await?;
            if !self.restart {
                (self.sc.base, self.sc.ip) = kept;
            }
            Ok(())
        })
    }
    pub(crate) fn call(&mut self, no: usize) -> Boxed<'_> {
        self.call_place(self.sc.procedures.get(no).copied().flatten())
    }
    /// Begin the script again from its first statement.
    pub(crate) fn leave(&mut self) {
        self.turn(self.p.flags.leave, true);
    }

    /// One statement. False at the end of the code.
    async fn step(&mut self) -> R<bool> {
        let sc = &self.sc;
        if sc.base == DATA && sc.loaded && sc.ip >= sc.size {
            return Ok(false);
        }
        self.count().await?;
        let byte = self.byte_ahead()?;
        let what = statement(self.p.code, byte);
        match what {
            End => return Ok(false),
            Bare => {
                let at = self.sc.ip;
                self.bare_text(byte).await?;
                if self.sc.ip == at {
                    self.byte()?;
                }
                return Ok(true);
            }
            _ => self.byte()?,
        };
        match what {
            Wide | Narrow => self.text(what == Wide, byte).await?,
            FlagAt | FlagBy => {
                let first = if what == FlagAt {
                    self.short()?.into()
                } else {
                    self.value()?
                };
                let store = self.p.store;
                self.list(first, |e, i, v| {
                    let v = match store {
                        Store::Whole => v,
                        Store::Cut => v & 15,
                        Store::MostAt if what == FlagBy => v,
                        Store::Most | Store::MostAt => v.min(15),
                    };
                    if e.m.set_flag(i as usize, v as u8) {
                        Ok(())
                    } else {
                        e.fault(format!("there is no flag {i}"))
                    }
                })?;
            }
            Word | Long => {
                let first = self.byte()?;
                self.list(first.into(), |e, i, v| {
                    if what == Word {
                        e.m.set_word(i as usize, v)
                    } else {
                        e.m.set_long(i as usize, v)
                    }
                    Ok(())
                })?;
            }
            BytesBy16 | WordsBy16 | BytesBy32 | WordsBy32 | LongsBy32 => {
                let first = self.value()?;
                let var = self.byte()?;
                let base = match what {
                    BytesBy16 => self.m.word(var.into()).into(),
                    WordsBy16 => self.base(true, var),
                    _ => self.base(false, var),
                };
                let size = match what {
                    BytesBy16 | BytesBy32 => 1,
                    LongsBy32 => 4,
                    _ => 2,
                };
                self.list(first, |e, i, v| e.write_by(base, i, size, v))?;
            }
            ArgumentAt | ArgumentBy => {
                let first = if what == ArgumentAt {
                    self.short()?.into()
                } else {
                    self.value()?
                };
                let short = self.p.code == Code::Subroutines;
                self.list(first, |e, i, v| {
                    match e.sc.arguments.get_mut(i as usize) {
                        Some(t) => *t = if short { v & 0xffff } else { v },
                        None => e.note(format!("there is no argument {i}")),
                    }
                    Ok(())
                })?;
            }
            Unless => {
                let v = self.value()?;
                let to = self.wide()?;
                if v != 1 {
                    self.sc.ip = to as usize;
                }
            }
            Jump => self.sc.ip = self.wide()? as usize,
            System => self.system(byte).await?,
            Util => self.util().await?,
            Go => {
                let p = self.params()?;
                self.load_script(p.s(0))?;
                self.leave();
            }
            Call => {
                let p = self.params()?;
                self.call_script(p.s(0)).await?;
            }
            Choice => {
                let p = self.params()?;
                let end = self.wide()? as usize;
                if self.p.code == Code::Remake {
                    games::remakes::define_choice(self, &p);
                } else {
                    self.define_choice(p.n(0), end == self.sc.ip + 1);
                }
                self.sc.ip = end;
            }
            Choose => match self.p.code {
                Code::Remake => {
                    let p = self.params()?;
                    Box::pin(games::remakes::choose(self, &p)).await?;
                }
                Code::Subroutines => {
                    self.params()?;
                    self.choose().await?;
                }
                _ => self.choose().await?,
            },
            Procedure => self.call_statement(byte).await?,
            Line => self.line(byte)?,
            Define => {
                let no = self.value()? as usize;
                let end = self.wide()? as usize;
                let place = Some((self.sc.base, self.sc.ip));
                match self.sc.procedures.get_mut(no) {
                    Some(t) => *t = place,
                    None => return self.fault(format!("procedure {no} is out of range")),
                }
                self.sc.ip = end;
            }
            Subroutine => {
                let no = self.value()? as usize;
                let end = self.wide()? as usize;
                let place = Some((self.sc.base, self.sc.ip));
                if let Some(t) = self.sc.subroutines.get_mut(no) {
                    *t = place;
                }
                self.sc.ip = end;
            }
            CallSubroutine => {
                let p = self.params()?;
                let place = self.sc.subroutines.get(p.or(0, u32::MAX) as usize);
                match place.copied().flatten() {
                    Some(place) => self.call_place(Some(place)).await?,
                    None => self.note("a subroutine that is not defined was called"),
                }
            }
            SkipParams => {
                self.params()?;
                if self.p.code == Code::Subroutines {
                    self.missing(format!("statement {byte:02x}"));
                }
            }
            SkipLong => {
                self.wide()?;
                // DK4 0x43d920 only advances four bytes past the line marker.
                if byte != 0x1f || self.game() != Game::DragonKnight4 {
                    self.missing(format!("statement {byte:02x}"));
                }
            }
            SkipValue => {
                self.value()?;
                self.missing(format!("statement {byte:02x}"));
            }
            KeepPlace => {
                let to = self.wide()?;
                self.set_sl(8, to);
            }
            KeepProcedures => games::keep_procedures(self),
            BringProcedures => games::bring_procedures(self),
            ChoiceGroup => {
                let p = self.params()?;
                games::remakes::choice_group(self, &p);
            }
            Nothing | Bare | End => {}
        }
        Ok(true)
    }
    /// Values for one place after the other, until a zero byte.
    fn list(&mut self, first: u32, mut f: impl FnMut(&mut Self, u32, u32) -> R) -> R {
        let mut i = first;
        loop {
            let v = self.value()?;
            f(self, i, v)?;
            i = i.wrapping_add(1);
            if self.byte()? == 0 {
                return Ok(());
            }
        }
    }

    /// Note the statement in the lines that can be read again while a text is
    /// taken down. Gives whether it is.
    fn log_old(&mut self, byte: u8) -> bool {
        let f = self.p.flags;
        if !self.p.old_log {
            return false;
        }
        if self.is(f.log_text) {
            self.turn(f.log, true);
            if self.is(f.log_on) {
                self.push_log(byte);
            }
        }
        true
    }
    async fn system(&mut self, byte: u8) -> R {
        let f = self.p.flags;
        let old = self.log_old(byte);
        let new = !old && self.is(f.log_on) && self.is(f.log_calls);
        if new {
            self.turn(f.log, true);
            self.push_log(byte);
        }
        let no = self.value()?;
        let p = self.params()?;
        self.run_system(no, &p).await?;
        if old || new {
            self.turn(f.log, false);
        }
        Ok(())
    }
    pub(crate) async fn run_system(&mut self, no: u32, p: &Params) -> R {
        let known = Box::pin(games::system(self, no, p)).await?;
        self.finish_call(known, format!("System {no}"), p);
        Ok(())
    }
    async fn util(&mut self) -> R {
        let p = self.params()?;
        self.run_util(&p).await
    }
    pub(crate) async fn run_util(&mut self, p: &Params) -> R {
        let no = p.or(0, u32::MAX);
        let known = Box::pin(games::util(self, no, p)).await?;
        self.finish_call(known, format!("Util {no}"), p);
        Ok(())
    }
    /// A call that is not known answers with zero, so that the game goes on.
    fn finish_call(&mut self, known: bool, what: String, p: &Params) {
        if !known {
            let selector = usize::from(what.starts_with("Util "));
            if self.game() == Game::DragonKnight4
                && p.len() > selector
                && p.text(selector).is_none()
            {
                self.missing(format!("{what}/{}", p.n(selector)));
            } else {
                self.missing(what);
            }
            if self.p.code != Code::Aiwin {
                self.answer_word(0);
            }
            self.answer(0);
        } else if p.lack.get() {
            self.note(format!("{what} was called with other values than expected"));
        }
    }

    pub(crate) async fn call_script(&mut self, name: &[u8]) -> R {
        let kept = (self.sc.base, self.sc.ip, self.m.script());
        let own = matches!(self.game(), Game::Yuno | Game::YunoEnglish);
        let procedures = own.then(|| self.sc.procedures.clone());
        (self.sc.base, self.sc.ip) = (DATA, 0);
        self.load_script(name)?;
        self.exec().await?;
        if self.restart {
            return Ok(());
        }
        self.sc.base = kept.0;
        if !self.is(self.p.flags.leave) {
            self.sc.ip = kept.1;
            if let Some(p) = procedures {
                self.sc.procedures = p;
            }
            self.load_script(&kept.2)?;
        }
        Ok(())
    }
    async fn call_statement(&mut self, byte: u8) -> R {
        let f = self.p.flags;
        let old = self.log_old(byte);
        let clear = !old && f.procedure != 0 && self.is(f.procedure);
        if clear {
            self.turn(f.procedure, false);
        }
        let p = self.params()?;
        if old {
            self.turn(f.log, false);
        }
        self.call(p.u(0)).await?;
        if clear {
            self.turn(f.procedure, true);
        }
        Ok(())
    }
    fn line(&mut self, byte: u8) -> R {
        if games::has_own_text(self) {
            return games::line(self);
        }
        let old = self.log_old(byte);
        if self.byte()? == 0 {
            self.next_line();
        }
        if old {
            self.turn(self.p.flags.log, false);
        }
        Ok(())
    }

    // Text statements.

    async fn text(&mut self, wide: bool, byte: u8) -> R {
        let f = self.p.flags;
        if games::has_own_text(self) {
            return Box::pin(games::text(self, byte, wide)).await;
        }
        if self.p.old_log {
            if wide && !self.is(f.log_text) && !self.is(f.log) {
                self.begin_old_line();
            }
            if self.is(f.log_text) {
                self.turn(f.log, true);
            }
            if self.is(f.log_on) && self.is(f.log) {
                self.push_log(byte);
            }
        } else if self.is(f.log_on) && self.is(f.log_text) {
            self.turn(f.log, true);
            self.push_log(byte);
        }
        self.show_text(wide).await?;
        if self.p.old_log || self.is(f.log_on) && self.is(f.log_text) {
            self.turn(f.log, false);
        }
        Ok(())
    }
    async fn bare_text(&mut self, byte: u8) -> R {
        if games::has_own_text(self) {
            return Box::pin(games::bare(self, byte)).await;
        }
        let f = self.p.flags;
        let keep = self.p.family != Game::Kakyuusei && self.is(f.log_on) && self.is(f.log_text);
        if keep {
            self.turn(f.log, true);
        }
        self.show_text(self.is_wide(byte)).await?;
        if keep {
            self.turn(f.log, false);
        }
        Ok(())
    }
    async fn show_text(&mut self, wide: bool) -> R {
        let mut text = Vec::new();
        loop {
            let b = self.byte_ahead()?;
            if b == 0 {
                self.byte()?;
                break;
            }
            let ends = self.p.code == Code::Remake && b < 0x20;
            if ends || self.is_wide(b) != wide {
                break;
            }
            let size = if wide { self.char_size(b) } else { 1 };
            for i in 0..size {
                if i > 0 && self.byte_ahead()? == 0 {
                    break;
                }
                text.push(self.byte()?);
            }
        }
        if self.p.words.weight != crate::profile::NONE {
            self.text.bold = self.sw(self.p.words.weight) != 0;
        }
        Box::pin(games::draw(self, &text, wide)).await
    }

    // Choices.

    /// Where the entries of a choice begin.
    pub(crate) fn choice_places(&self) -> impl Iterator<Item = u32> {
        (0..crate::memory::MENU_MOST).map(|i| self.m.u32(MENU_PLACES + i * 4))
    }
    /// Let the player choose. The script draws the entries itself.
    async fn choose(&mut self) -> R {
        if games::has_own_choice(self) {
            return games::choose(self).await;
        }
        let f = self.p.flags;
        let second = self.p.family == Game::Doukyuusei2;
        for no in 32..40 {
            if self.sc.procedures[no].is_none() {
                return self.fault(format!("procedure {no} of the choice is not defined"));
            }
        }
        let count = self.choice_places().take_while(|&p| p != 0).count();
        self.set_sw(self.p.words.menu_count, count as u32);
        games::choice(self, true);
        self.call(38).await?;
        while !self.is(f.menu_return) && !self.is(f.leave) && !self.restart {
            self.call(39).await?;
            const KEYS: [(Key, usize); 6] = [
                (Key::Enter, 32),
                (Key::Cancel, 33),
                (Key::Up, 34),
                (Key::Down, 35),
                (Key::Left, 36),
                (Key::Right, 37),
            ];
            let Some((key, no)) = KEYS.into_iter().find(|&(k, _)| self.held(k)) else {
                self.peek().await?;
                continue;
            };
            if second && key == Key::Cancel {
                self.release(key).await?;
            }
            self.call(no).await?;
            if !(second && key == Key::Enter && self.m.flag(2035) != 0) {
                self.release(key).await?;
            }
        }
        games::choice(self, false);
        self.menu.ready = false;
        Ok(())
    }
}
