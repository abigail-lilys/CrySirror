mod slots;
use super::dungeon::Dungeon;
use crate::engine::{Engine, Param as Value, R};
use Value::{Number as N, Text as T};
use crysirror_system35::Stop;
use std::{collections::HashMap, rc::Rc};

#[derive(Clone)]
struct Code {
    name: Vec<u8>,
    data: Rc<[u8]>,
    pc: usize,
    page: usize,
}

fn fault(s: impl Into<String>) -> Stop {
    Stop::Fault(format!("AI6WIN: {}", s.into()))
}

impl Code {
    fn load(e: &Engine, name: Vec<u8>) -> R<Self> {
        if name.len() > 127
            || !name.to_ascii_lowercase().ends_with(b".mes")
                && !name.to_ascii_lowercase().ends_with(b".lib")
            || name.contains(&b'/')
            || name.contains(&b'\\')
        {
            return Err(fault("invalid page name"));
        }
        let bytes = e
            .files
            .script(&name)
            .ok_or_else(|| fault(format!("missing script {}", e.files.decode(&name))))?;
        // Only the message index is little endian. Branch destinations
        // are byte offsets relative to the end of this table.
        let base = crate::formats::u32_at(&bytes, 0)
            .and_then(|n| (n as usize).checked_mul(4)?.checked_add(4))
            .ok_or_else(|| fault("invalid message count"))?;
        let data = bytes
            .get(base..)
            .filter(|b| !b.is_empty())
            .ok_or_else(|| fault("short message index"))?;
        Ok(Self {
            page: e.files.script_no(&name),
            name,
            data: Rc::from(data),
            pc: 0,
        })
    }
    fn byte(&mut self) -> R<u8> {
        let byte = *self
            .data
            .get(self.pc)
            .ok_or_else(|| fault("missing instruction"))?;
        self.pc += 1;
        Ok(byte)
    }
    fn word(&mut self) -> R<u32> {
        let bytes = self
            .data
            .get(self.pc..)
            .and_then(|s| s.first_chunk())
            .ok_or_else(|| fault("short immediate"))?;
        self.pc += 4;
        Ok(u32::from_be_bytes(*bytes))
    }
    fn string(&mut self) -> R<Vec<u8>> {
        let data = &self.data[self.pc..];
        let len = data
            .iter()
            .take(65536)
            .position(|&b| b == 0)
            .ok_or_else(|| fault("unterminated text"))?;
        self.pc += len + 1;
        Ok(data[..len].to_vec())
    }
    fn jump(&mut self, to: u32) -> R {
        if to as usize >= self.data.len() {
            return Err(fault(format!("invalid jump {to:x}")));
        }
        self.pc = to as usize;
        Ok(())
    }
}
struct Frame {
    code: Code,
    args: Vec<Value>,
    base: usize,
}

// The two tagged banks and the fixed-width banks have separate indices.
#[derive(Clone)]
pub(super) struct Banks {
    pub flags: Vec<u8>,
    pub words: Vec<u16>,
    pub vars: Vec<Value>,
    pub params: Vec<Value>,
    pub bytes: Vec<u8>,
    pub global_words: Vec<u16>,
    pub dwords: Vec<u32>,
}
impl Default for Banks {
    fn default() -> Self {
        Self {
            flags: vec![0; 4096],
            words: vec![0; 4096],
            vars: vec![N(0); 256],
            params: vec![N(0); 1024],
            bytes: vec![0; 16384],
            global_words: vec![0; 4096],
            dwords: vec![0; 4096],
        }
    }
}
pub(super) struct Vm {
    code: Code,
    functions: HashMap<u32, (usize, Code)>,
    frames: Vec<Frame>,
    args: Vec<Value>,
    base: usize,
    pub(super) stack: Vec<Value>,
    pub banks: Banks,
    rng: u32,
    pub dungeon: Dungeon,
    pub actors: [Option<Vec<u8>>; 4],
    pub choices: Vec<(u32, Vec<u8>)>,
    pub text: Vec<u8>,
    pub marker: u32,
    pub read: Vec<bool>,
    pub settings: crate::ini::Ini,
}
pub(crate) async fn run(e: &mut Engine) -> R {
    crate::games::prepare(e);
    let mut vm = Vm {
        code: Code::load(e, e.options.start.clone())?,
        functions: HashMap::new(),
        frames: Vec::new(),
        args: vec![],
        base: 0,
        stack: Vec::new(),
        banks: Banks::default(),
        rng: e.options.seed,
        dungeon: Dungeon::default(),
        actors: Default::default(),
        choices: vec![],
        text: vec![],
        marker: 0,
        read: vec![],
        settings: e
            .store
            .load("WWUSER.INI")
            .map(|v| crate::ini::Ini::read(&v))
            .unwrap_or_default(),
    };
    match vm.execute(e).await {
        Err(Stop::Fault(message)) if message.starts_with("AI6WIN:") => e.fault(message),
        other => other,
    }
}
impl Vm {
    pub(super) fn pop(&mut self) -> R<Value> {
        if self.stack.len() <= self.base {
            return Err(fault("empty operand stack"));
        }
        Ok(self.stack.pop().unwrap())
    }
    pub fn num(&mut self) -> R<u32> {
        match self.pop()? {
            N(n) => Ok(n),
            _ => Err(fault("expected integer")),
        }
    }
    pub fn string(&mut self) -> R<Vec<u8>> {
        match self.pop()? {
            T(s) => Ok(s),
            _ => Err(fault("expected string")),
        }
    }
    pub fn args<const C: usize>(&mut self) -> R<[u32; C]> {
        let mut values = [0; C];
        for n in &mut values {
            *n = self.num()?;
        }
        Ok(values)
    }
    pub fn push(&mut self, n: u32) {
        self.stack.push(N(n))
    }
    fn enter(&mut self, code: Code, args: Vec<Value>) -> R {
        if self.frames.len() >= 64 {
            return Err(fault("call depth"));
        }
        let code = std::mem::replace(&mut self.code, code);
        let args = std::mem::replace(&mut self.args, args);
        self.frames.push(Frame {
            code,
            args,
            base: self.base,
        });
        self.base = self.stack.len();
        Ok(())
    }
    fn leave(&mut self) -> R {
        let frame = self.frames.pop().ok_or(Stop::Quit)?;
        // Results are left on the operand stack by the callee. RETURN
        // has no immediate operand. The caller recovers its stack floor.
        self.base = frame.base;
        self.code = frame.code;
        self.args = frame.args;
        Ok(())
    }
    pub fn page(&mut self, e: &Engine, mode: u32) -> R {
        let name = self.string()?;
        let code = Code::load(e, name)?;
        match mode {
            0 => {
                self.frames.clear();
                self.stack.clear();
                self.args.clear();
                self.base = 0;
                self.code = code;
                Ok(())
            }
            1 | 2 => self.enter(code, vec![]),
            _ => Err(fault(format!("page mode {mode}"))),
        }
    }
    pub(super) fn gallery_code(e: &Engine, group: u32, scenes: bool) -> R<Rc<[u8]>> {
        let stem = if scenes { "omake" } else { "cg_" };
        Ok(Code::load(e, format!("{stem}{group:02}.mes").into_bytes())?.data)
    }
    pub(super) fn append(&mut self, text: &[u8]) -> R {
        if self.text.len() + text.len() > 65536 {
            return Err(fault("message size"));
        }
        self.text.extend(text);
        Ok(())
    }
    fn escape(&mut self, sub: u8) -> R {
        let number = |i: usize| match self.banks.vars.get(i) {
            Some(N(n)) => *n,
            _ => 0,
        };
        let x = number(42);
        let y = match sub {
            0 => number(47).wrapping_add(number(31)),
            1 => number(43),
            _ => return Err(fault(format!("unknown text escape {sub}"))),
        };
        self.banks.vars[46] = N(x);
        self.banks.vars[47] = N(y);
        if sub == 0 {
            self.append(b"\n")?
        } else {
            self.text.clear()
        }
        Ok(())
    }
    fn binary(&mut self, op: u8) -> R {
        let b = self.pop()?;
        let a = self.pop()?;
        match (a, b) {
            (a, b) if op == 0x34 && (matches!(a, T(_)) || matches!(b, T(_))) => {
                let text = |v| match v {
                    T(s) => s,
                    N(n) => (n as i32).to_string().into_bytes(),
                };
                let mut left = text(a);
                let right = text(b);
                if left.len() + right.len() > 65535 {
                    return Err(fault("string overflow"));
                }
                left.extend(right);
                self.stack.push(T(left))
            }
            (a, b) if op == 0x42 || op == 0x43 => self.push(u32::from((a == b) == (op == 0x42))),
            (N(a), N(b)) => {
                let (x, y) = (a as i32, b as i32);
                let n = match op {
                    0x34 => a.wrapping_add(b),
                    0x35 => a.wrapping_sub(b),
                    0x36 => a.wrapping_mul(b),
                    0x37 | 0x38 if b == 0 => 0,
                    0x37 => x.wrapping_div(y) as u32,
                    0x38 => x.wrapping_rem(y) as u32,
                    0x3a => u32::from(a != 0 && b != 0),
                    0x3b => u32::from(a != 0 || b != 0),
                    0x3c => a & b,
                    0x3d => a | b,
                    0x3e => u32::from(x < y),
                    0x3f => u32::from(x > y),
                    0x40 => u32::from(x <= y),
                    0x41 => u32::from(x >= y),
                    _ => return Err(fault(format!("invalid operator {op:02x}"))),
                };
                self.push(n)
            }
            _ => return Err(fault("invalid operand types")),
        }
        Ok(())
    }
    async fn execute(&mut self, e: &mut Engine) -> R {
        let mut last = None;
        loop {
            if last != Some(self.code.page) {
                e.m.put_text(0, &self.code.name);
                e.sc.no = self.code.page;
                last = Some(self.code.page);
            }
            e.sc.ip = self.code.pc;
            e.count().await?;
            if self.stack.len() > 1024 {
                return Err(fault("operand stack limit"));
            }
            let op = self.code.byte()?;
            match op {
                0 | 1 => self.leave()?,
                2..=9 => {
                    let i = self.num()? as usize;
                    let b = &self.banks;
                    let v = match op {
                        2 => b.flags.get(i).map(|&n| N(n.into())),
                        3 => b.words.get(i).map(|&n| N(n.into())),
                        4 => b.vars.get(i).cloned(),
                        5 => b.params.get(i).cloned(),
                        6 => self.args.get(i).cloned(),
                        7 => b.bytes.get(i).map(|&n| N(n.into())),
                        8 => b.global_words.get(i).map(|&n| N(n.into())),
                        _ => b.dwords.get(i).copied().map(N),
                    }
                    .ok_or_else(|| fault(format!("invalid read {op:02x}/{i}")))?;
                    self.stack.push(v);
                }
                0x0a | 0x0b => {
                    let text = self.code.string()?;
                    self.append(&text)?;
                }
                0x0c..=0x13 => {
                    let i = self.num()? as usize;
                    let value = self.pop()?;
                    let number = || match value {
                        N(n) => Ok(n),
                        _ => Err(fault("expected numeric store")),
                    };
                    let bad = || fault(format!("invalid write {op:02x}/{i}"));
                    let b = &mut self.banks;
                    match op {
                        0x0c => *b.flags.get_mut(i).ok_or_else(bad)? = number()? as u8,
                        0x0d => *b.words.get_mut(i).ok_or_else(bad)? = number()? as u16,
                        0x0e => *b.vars.get_mut(i).ok_or_else(bad)? = value,
                        0x0f => *b.params.get_mut(i).ok_or_else(bad)? = value,
                        0x10 => *self.args.get_mut(i).ok_or_else(bad)? = value,
                        0x11 => *b.bytes.get_mut(i).ok_or_else(bad)? = number()? as u8,
                        0x12 => *b.global_words.get_mut(i).ok_or_else(bad)? = number()? as u16,
                        _ => *b.dwords.get_mut(i).ok_or_else(bad)? = number()?,
                    }
                }
                0x14 | 0x15 => {
                    let to = self.code.word()?;
                    if op == 0x15 || self.num()? == 0 {
                        self.code.jump(to)?;
                    }
                }
                0x16 => {
                    let [id, count] = self.args()?;
                    let end = self.code.word()?;
                    if count > 64 || id >= 4096 {
                        return Err(fault("procedure declaration"));
                    }
                    self.functions
                        .insert(id, (count as usize, self.code.clone()));
                    self.code.jump(end)?;
                }
                0x17 => {
                    let id = self.num()?;
                    let (count, code) = self
                        .functions
                        .get(&id)
                        .cloned()
                        .ok_or_else(|| fault(format!("unknown procedure {id}")))?;
                    let args = (0..count).map(|_| self.pop()).collect::<R<Vec<_>>>()?;
                    self.enter(code, args)?;
                }
                0x18 => {
                    let call = self.num()?;
                    self.system(e, call).await?;
                }
                0x19 => {
                    self.marker = self.code.word()?;
                    self.banks.vars[48] = N(self.marker);
                }
                0x1a => {
                    let index = self.num()?;
                    let end = self.code.word()?;
                    if self.choices.len() >= 16 {
                        return Err(fault("choice count"));
                    }
                    let mut label = Vec::new();
                    loop {
                        match self.code.byte()? {
                            0 => break,
                            10 | 11 => {
                                let part = self.code.string()?;
                                if label.len() + part.len() > 65535 {
                                    return Err(fault("choice size"));
                                }
                                label.extend(part);
                            }
                            _ => return Err(fault("invalid choice")),
                        }
                    }
                    if self.code.pc != end as usize {
                        return Err(fault("invalid choice terminator"));
                    }
                    self.choices.push((index, label));
                }
                0x1b => {
                    let sub = self.code.byte()?;
                    self.escape(sub)?;
                }
                // Reserved markers and debug operand discards in this dialect.
                0x1c | 0x1d | 0xfa..=0xfd => {}
                0xfe | 0xff => {
                    let count = if op == 0xfe { 3 } else { 1 };
                    self.stack
                        .truncate(self.stack.len().saturating_sub(count).max(self.base));
                }
                0x39 => {
                    let bound = self.num()? as i32;
                    let n = if bound > 0 {
                        self.rng = self.rng.wrapping_mul(214013).wrapping_add(2531011);
                        ((self.rng >> 16) & 0x7fff) % bound as u32
                    } else {
                        0
                    };
                    self.push(n);
                }
                0x32 => {
                    let n = self.code.word()?;
                    self.push(n);
                }
                0x33 => {
                    let s = self.code.string()?;
                    self.stack.push(T(s));
                }
                0x34..=0x43 => self.binary(op)?,
                _ => return Err(fault(format!("unsupported opcode {op:02x}"))),
            }
        }
    }
}
