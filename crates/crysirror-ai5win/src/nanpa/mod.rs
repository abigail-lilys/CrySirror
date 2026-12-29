//! Earlier AI5 bytecode in the Traditional Chinese Windows edition.
//! Segment zero holds both the script and the FLAG save area. All addresses
//! below are offsets in the script VM, never pointers into the original EXE.
use crate::{
    Engine,
    engine::{Boxed, Key, R},
    files::Folder,
    formats::nanpa as codec,
    gfx::{Rect, rect},
};
use crysirror_system35::Stop;
mod animation;
mod calls;
mod field;
use animation::Track;

const SAVE: usize = 0xf000;
const FLAGS: usize = SAVE + 32;
const VAR: usize = 0xf420;
const SYS: usize = 0xf456;
const PROC: usize = 0xff44;
const RESULT: usize = VAR + 38;
const BANK: usize = 0x10000;
const DATA: usize = 0x20446;
// 0x4662be in the original process. Shared by GP4 and ANI sheet draws.
const SHEET: usize = 0x30446;
const BASES: [usize; 4] = [0, 0x10446, DATA, DATA];

pub(crate) fn matches(folder: &dyn Folder) -> bool {
    let mut head = [0; 4];
    folder
        .open("DATA/START.MES")
        .is_some_and(|a| a.read_at(0, &mut head) && head == [2, 0, 0x0d, 0x40])
        && folder.open("DATA/ELF.GP4").is_some()
        && folder.open("DATA/MOUSE.DAT").is_some()
}

fn bad(why: &str) -> Stop {
    Stop::Fault(format!("AI5: {why}"))
}
#[derive(Default)]
struct Args {
    v: [u16; 16],
    n: usize,
    string: Option<Vec<u8>>,
    block: Option<usize>,
}
struct Vm<'a> {
    e: &'a mut Engine,
    m: Vec<u8>,
    pc: usize,
    limit: usize,
    name: String,
    seed: u16,
    field: field::Field,
    tracks: [Track; 10],
    ani: Vec<u8>,
    last_tick: u64,
    clock: u64,
    hot: [usize; 2],
    in_hot: bool,
}
pub(crate) async fn run(e: &mut Engine) -> R {
    let mut vm = Vm {
        e,
        m: vec![0; 0x80446],
        pc: 0,
        limit: 0,
        name: String::new(),
        seed: 0x8801,
        field: Default::default(),
        tracks: Default::default(),
        ani: vec![],
        last_tick: 0,
        clock: 0,
        hot: [0; 2],
        in_hot: false,
    };
    vm.init();
    vm.load("START.MES")?;
    let result = loop {
        match vm.exec(0).await {
            Ok(3) => continue,
            r => break r,
        }
    };
    vm.e.sc.ip = vm.pc;
    match result {
        Err(Stop::Fault(s)) => Err(Stop::Fault(format!("{s} at {}:{:x}", vm.name, vm.pc))),
        other => other.map(|_| ()),
    }
}

impl Vm<'_> {
    fn init(&mut self) {
        self.put(VAR, SYS as u16);
        self.set(0, 0xf51e);
        self.set(22, 0xff18);
    }
    fn word(&self, p: usize) -> u16 {
        u16::from_le_bytes([self.m[p], self.m[p + 1]])
    }
    fn put(&mut self, p: usize, v: u16) {
        self.m[p..p + 2].copy_from_slice(&v.to_le_bytes());
    }
    fn sys(&self, i: usize) -> u16 {
        self.word(SYS + i * 2)
    }
    fn set(&mut self, i: usize, v: u16) {
        self.put(SYS + i * 2, v)
    }
    fn bank(&self) -> R<usize> {
        BASES
            .get(self.sys(7) as usize)
            .copied()
            .ok_or_else(|| bad("invalid data bank"))
    }
    fn addr(&self, base: u16, ix: u16, wide: bool) -> R<usize> {
        let seg = if wide && base == self.word(VAR) {
            0
        } else {
            self.bank()?
        };
        Ok(seg + base as usize + ix as usize * if wide { 2 } else { 1 })
    }
    fn load(&mut self, name: &str) -> R {
        let d = self.resource(name)?;
        let start = crate::formats::u16_at(&d, 0).ok_or_else(|| bad("short MES"))? as usize;
        if !(2..d.len()).contains(&start) || d.len() > SAVE || name.len() > 31 {
            return Err(bad("invalid MES header"));
        }
        self.m[..d.len()].copy_from_slice(&d);
        self.limit = d.len();
        self.pc = start;
        self.name = name.to_owned();
        self.m[SAVE..SAVE + 32].fill(0);
        self.m[SAVE..SAVE + name.len()].copy_from_slice(name.as_bytes());
        let path = format!("DATA/{name}");
        self.e.sc.no = self
            .e
            .files
            .names()
            .iter()
            .filter(|s| s.to_ascii_uppercase().ends_with(".MES"))
            .position(|s| s.eq_ignore_ascii_case(&path))
            .unwrap_or(0);
        self.e.io.borrow_mut().report.pages.insert(self.e.sc.no);
        self.hot = [0; 2];
        self.tracks = Default::default();
        Ok(())
    }
    fn resource(&self, name: &str) -> R<Vec<u8>> {
        if name.contains(['/', '\\', ':']) || name.contains("..") {
            return Err(bad("invalid filename"));
        }
        let d = self
            .e
            .files
            .loose(&format!("DATA/{name}"))
            .ok_or_else(|| bad(&format!("missing {name}")))?;
        if name.to_ascii_lowercase().ends_with(".gp4")
            || name.to_ascii_lowercase().ends_with(".ani")
        {
            codec::unpack(&d).ok_or_else(|| bad(&format!("invalid stream {name}")))
        } else {
            Ok(d.to_vec())
        }
    }
    fn next(&self) -> R<u8> {
        if self.pc >= self.limit && !(SAVE..BANK).contains(&self.pc) {
            return Err(bad("read past script"));
        }
        Ok(self.m[self.pc])
    }
    fn byte(&mut self) -> R<u8> {
        let b = self.next()?;
        self.pc += 1;
        Ok(b)
    }
    fn take(&mut self, b: u8) -> bool {
        if self.next().ok() == Some(b) {
            self.pc += 1;
            true
        } else {
            false
        }
    }
    fn number(&mut self, b: u8) -> R<u16> {
        match b {
            0x30..=0x3f => Ok((b - 0x30).into()),
            7..=9 => {
                let mut v = 0u16;
                for _ in 0..b - 6 {
                    v = (v << 6) | u16::from(self.byte()? >> 2)
                }
                Ok(v)
            }
            _ => Err(bad("invalid number")),
        }
    }
    fn flag(&self, n: u16) -> u16 {
        u16::from((self.m[FLAGS + n as usize / 2] >> ((n % 2) * 4)) & 15)
    }
    fn expr(&mut self) -> R<u16> {
        let mut stack = Vec::with_capacity(6);
        let pop = |s: &mut Vec<u16>| s.pop().ok_or_else(|| bad("empty expression stack"));
        loop {
            let b = self.byte()?;
            let v = match b {
                3 => return pop(&mut stack),
                7..=9 | 0x30..=0x3f => self.number(b)?,
                0x40..=0x5a => self.word(VAR + usize::from(b - 64) * 2),
                0x2d | 0x2f => {
                    let code = self.byte()?;
                    let n = self.number(code)?;
                    if b == 0x2d {
                        self.flag(n)
                    } else {
                        self.seed = self.seed.wrapping_mul(5).wrapping_add(1);
                        self.seed
                            .checked_rem(n)
                            .ok_or_else(|| bad("random range"))?
                    }
                }
                0x2e => self.flag(pop(&mut stack)?),
                0x20..=0x2c => {
                    let y = pop(&mut stack)?;
                    let x = pop(&mut stack)?;
                    match b {
                        0x20 => x.wrapping_add(y),
                        0x21 => x.saturating_sub(y),
                        0x22 => x.wrapping_mul(y),
                        0x23 => x.checked_div(y).ok_or_else(|| bad("division by zero"))?,
                        0x24 => x.checked_rem(y).ok_or_else(|| bad("modulo zero"))?,
                        0x25 => x | y,
                        0x26 => x & y,
                        0x27 => (x == y) as u16,
                        0x28 => (x != y) as u16,
                        0x29 => (x > y) as u16,
                        0x2a => (x < y) as u16,
                        0x2b => self.word(self.addr(x, y, true)?),
                        _ => self.m[self.addr(x, y, false)?] as u16,
                    }
                }
                _ => return Err(bad(&format!("expression {b:02x}"))),
            };
            if stack.len() >= 256 {
                return Err(bad("expression too deep"));
            }
            stack.push(v);
        }
    }
    fn assign(&mut self, b: u8) -> R {
        let mut n = match b {
            10 => {
                let prefix = self.byte()?;
                self.number(prefix)? as usize
            }
            11 => self.expr()? as usize,
            _ => {
                let v = self.byte()?;
                if !(64..=90).contains(&v) {
                    return Err(bad("invalid variable"));
                }
                let at = VAR + (v as usize - 64) * 2;
                if b == 12 {
                    let z = self.expr()?;
                    self.put(at, z);
                    return Ok(());
                }
                let ix = self.expr()?;
                self.addr(self.word(at), ix, b == 13)?
            }
        };
        loop {
            let v = self.expr()?;
            if b < 12 {
                if n >= 2048 {
                    return Err(bad("invalid flag"));
                }
                let p = FLAGS + n / 2;
                let shift = (n % 2) * 4;
                self.m[p] = (self.m[p] & !(15 << shift)) | ((v.min(15) as u8) << shift);
            } else if b == 13 {
                self.put(n, v);
                n += 1
            } else {
                self.m[n] = v as u8
            }
            n += 1;
            if !self.take(2) {
                return Ok(());
            }
        }
    }
    fn skip(&mut self) -> R {
        while self.byte()? != 1 {}
        let mut depth = 1;
        while depth > 0 {
            match self.byte()? {
                0 => depth -= 1,
                1 => depth += 1,
                _ => {}
            }
        }
        Ok(())
    }
    fn string(&mut self) -> R<Vec<u8>> {
        let start = self.pc;
        while self.byte()? != 6 {}
        Ok(self.m[start..self.pc - 1].to_vec())
    }
    fn args(&mut self) -> R<Args> {
        let mut a = Args::default();
        while a.n < 16 {
            let start = self.pc;
            let v = match self.next()? {
                1 => {
                    a.block = Some(start);
                    self.skip()?;
                    start as u16
                }
                6 => {
                    self.pc += 1;
                    a.string = Some(self.string()?);
                    start as u16
                }
                7..=9 | 0x20..=0x5a => self.expr()?,
                _ => break,
            };
            a.v[a.n] = v;
            a.n += 1;
            if !self.take(2) {
                break;
            }
        }
        Ok(a)
    }
}

impl Vm<'_> {
    fn proc(&self, i: usize) -> R<usize> {
        if i >= 60 {
            return Err(bad("procedure index"));
        }
        Ok(self.word(PROC + i * 2) as usize)
    }
    async fn block(&mut self, at: usize, depth: usize) -> R<u8> {
        let back = self.pc;
        self.pc = at;
        if !self.take(1) {
            return Err(bad(&format!("missing block at {at:x}")));
        }
        let result = self.exec(depth + 1).await?;
        if result != 3 {
            self.pc = back;
        }
        Ok(result)
    }
    async fn branch(&mut self, depth: usize) -> R<u8> {
        let mut used = false;
        loop {
            let condition = if self.take(0x0f) {
                self.expr()? != 0
            } else {
                true
            };
            let pos = self.pc;
            self.skip()?;
            if condition && !used {
                let result = self.block(pos, depth).await?;
                if result != 0 {
                    return Ok(result);
                }
                used = true;
            }
            if !self.take(2) {
                return Ok(0);
            }
        }
    }
    fn exec(&mut self, depth: usize) -> Boxed<'_, u8> {
        Box::pin(async move {
            if depth > 64 {
                return Err(bad("nested blocks"));
            }
            loop {
                let (x, y) = self.e.pointer();
                self.set(10, x as u16);
                self.set(11, y as u16);
                self.e.sc.ip = self.pc;
                self.e.count().await?;
                self.animate()?;
                if self.sys(9) & 4 == 0 && !self.in_hot {
                    for (i, key) in [Key::Enter, Key::Cancel].into_iter().enumerate() {
                        if self.hot[i] != 0 && self.e.held(key) {
                            self.e.wait_up(key).await?;
                            self.in_hot = true;
                            let control = self.block(self.hot[i], depth).await?;
                            self.in_hot = false;
                            if control == 3 {
                                return Ok(3);
                            }
                        }
                    }
                }
                let op = self.byte()?;
                match op {
                    0 | 2 => return Ok(0),
                    1 | 15 => {
                        self.pc -= 1;
                        let ctrl = self.branch(depth).await?;
                        if ctrl != 0 {
                            return Ok(ctrl);
                        }
                    }
                    4 => {
                        let id = self.byte()?;
                        match id {
                            0x10 => {
                                let test = self.pc;
                                if !self.take(15) {
                                    return Err(bad("loop condition"));
                                }
                                let yes = self.expr()? != 0;
                                let pos = self.pc;
                                self.skip()?;
                                if yes {
                                    match self.block(pos, depth).await? {
                                        3 => return Ok(3),
                                        2 => {}
                                        _ => self.pc = test - 2,
                                    }
                                }
                            }
                            0x11 | 0x12 => return Ok(id - 16),
                            0x1e => {
                                let a = self.args()?;
                                let name = self.filename(&a)?;
                                self.load(&name)?;
                                if depth > 0 {
                                    return Ok(3);
                                }
                            }
                            0x1f => {
                                let a = self.args()?;
                                let name = self.filename(&a)?;
                                let back = (
                                    self.name.clone(),
                                    self.pc,
                                    self.hot,
                                    self.m[PROC..PROC + 120].to_vec(),
                                );
                                self.load(&name)?;
                                if self.exec(depth + 1).await? == 3 {
                                    return Ok(3);
                                }
                                self.load(&back.0)?;
                                self.pc = back.1;
                                self.hot = back.2;
                                self.m[PROC..PROC + 120].copy_from_slice(&back.3);
                            }
                            _ => {
                                let a = self.args()?;
                                if self.system(id, a, depth).await? {
                                    return Ok(3);
                                }
                            }
                        }
                    }
                    6 => {
                        let s = self.string()?;
                        self.text(&s).await?
                    }
                    0x0a..=0x0e => self.assign(op)?,
                    0x10 => {} // Native dispatch 0x406204 case 6 falls through to the next instruction.
                    0x11 => {
                        self.wait().await?;
                        self.clear(None);
                    }
                    0x12 => {
                        let a = self.args()?;
                        if a.v[0] >= 60 {
                            return Err(bad("procedure definition"));
                        }
                        self.put(PROC + a.v[0] as usize * 2, a.v[1]);
                    }
                    0x13 => {
                        let a = self.args()?;
                        let at = self.proc(a.v[0] as usize)?;
                        if self.block(at, depth).await? == 3 {
                            return Ok(3);
                        }
                    }
                    0x14 => {
                        let a = self.args()?;
                        let back = self.pc;
                        self.pc = a.v[0] as usize;
                        if self.exec(depth + 1).await? == 3 {
                            return Ok(3);
                        }
                        self.pc = back;
                    }
                    0x15 => {
                        let a = self.args()?;
                        self.number_text(a.v[0]).await?;
                    }
                    0x16 => {
                        let a = self.args()?;
                        if a.n == 0 {
                            self.wait().await?
                        } else {
                            self.delay((u64::from(a.v[0]) / 4 + 1) * 16).await?
                        }
                    }
                    0x17 => {
                        let a = self.args()?;
                        self.clear((a.n != 0).then_some(a.v[0]));
                    }
                    0x18 => {
                        let a = self.args()?;
                        self.set(19, a.v[0]);
                    }
                    0x19 => {
                        let a = self.args()?;
                        self.utility(&a).await?
                    }
                    0x1a => {
                        let a = self.args()?;
                        self.animation(&a).await?
                    }
                    0x80..=0xff => {
                        let b = self.byte()?;
                        if [op, b] == [0xa1, 0xbe] {
                            self.newline()
                        } else {
                            self.text(&[op, b]).await?
                        }
                    }
                    _ => return Err(bad(&format!("opcode {op:02x}"))),
                }
            }
        })
    }
}
