//! Operand stack and control flow of a single Silky scenario, with registered LIB code.
use super::{Instruction, Module};
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

const MAX_STACK: usize = 256;
const MAX_DEPTH: usize = 32;
const MAX_SLOT: usize = 16_384;
const MAX_RECORDS: usize = 512;
// The separate byte bank used by 0x11 includes computed slots above 24,900.
const EXTENDED_LIMIT: usize = 65_536;
const MAX_STRING: usize = 1024;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) enum Value {
    Int(i32),
    Bytes(Vec<u8>),
}

impl Value {
    pub(crate) fn number(&self) -> Result<i32> {
        match self {
            Self::Int(n) => Ok(*n),
            Self::Bytes(_) => bail!("integer operand required"),
        }
    }

    fn binary(left: Self, right: Self, op: u8) -> Result<Self> {
        if op == 0x34
            && let Self::Bytes(mut a) = left
        {
            let Self::Bytes(b) = right else {
                bail!("mixed addition operands")
            };
            ensure!(
                a.len() + b.len() < MAX_STRING,
                "concatenated string exceeds limit"
            );
            a.extend_from_slice(&b);
            return Ok(Self::Bytes(a));
        }
        if matches!(op, 0x42 | 0x43) {
            ensure!(
                std::mem::discriminant(&left) == std::mem::discriminant(&right),
                "mixed comparison operands"
            );
            return Ok(Self::Int(i32::from((left == right) == (op == 0x42))));
        }
        let (a, b) = (left.number()?, right.number()?);
        Ok(Self::Int(match op {
            0x34 => a.wrapping_add(b),
            0x35 => a.wrapping_sub(b),
            0x36 => a.wrapping_mul(b),
            0x37 => a.checked_div(b).context("invalid signed division")?,
            0x38 => a.checked_rem(b).context("invalid signed remainder")?,
            // Native 0x4a8276 / 0x4a8366 compare each integer to exactly one.
            0x3a => i32::from(a == 1 && b == 1),
            0x3b => i32::from(a == 1 || b == 1),
            0x3c => a & b,
            0x3d => a | b,
            0x3e => i32::from(a < b),
            0x3f => i32::from(a > b),
            0x40 => i32::from(a <= b),
            0x41 => i32::from(a >= b),
            _ => bail!("unknown arithmetic opcode {op:#04x}"),
        }))
    }
}

#[derive(Copy, Clone, Debug)]
struct Function {
    start: usize,
    end: usize,
    args: usize,
}

pub(crate) struct Library {
    module: Module,
    functions: BTreeMap<i32, Function>,
}

impl Library {
    #[cfg(test)]
    pub(super) fn registration_count(&self) -> usize {
        self.functions.len()
    }

    pub(crate) fn unregistered() -> Self {
        Self {
            module: Module::parse("<unregistered>", vec![0; 9]).expect("empty module"),
            functions: BTreeMap::new(),
        }
    }

    pub(crate) fn load(module: Module) -> Result<Self> {
        let mut functions = BTreeMap::new();
        let mut pc = 0;
        loop {
            let (arity, next) = module.fetch(pc)?;
            if arity.op == 0 {
                ensure!(
                    next == module.code().len(),
                    "{}:{pc:#x}: trailing library code",
                    module.name
                );
                break;
            }
            let (id, next) = module.fetch(next)?;
            let (skip, start) = module.fetch(next)?;
            ensure!(
                arity.op == 0x32
                    && (0..=32).contains(&arity.integer)
                    && id.op == 0x32
                    && (0..1024).contains(&id.integer)
                    && skip.op == 0x16
                    && skip.integer > start as i32,
                "{}:{pc:#x}: invalid library registration",
                module.name
            );
            let end = skip.integer as usize;
            let def = Function {
                start,
                end,
                args: arity.integer as usize,
            };
            ensure!(
                functions.insert(id.integer, def).is_none(),
                "{}:{pc:#x}: duplicate function {}",
                module.name,
                id.integer
            );
            pc = end;
        }
        Ok(Self { module, functions })
    }
}

#[derive(Default, Debug, Serialize, Deserialize)]
pub(crate) struct Variables {
    bytes: BTreeMap<usize, u8>,
    words: BTreeMap<usize, u16>,
    values: [BTreeMap<usize, Value>; 2],
    extended_bytes: BTreeMap<usize, u8>,
    records: BTreeMap<u32, Vec<Value>>,
}

impl Variables {
    pub(crate) fn clear_bytes(&mut self, start: usize, count: usize) -> Result<()> {
        let end = start.checked_add(count).filter(|end| *end <= MAX_SLOT)
            .context("invalid byte clear range")?;
        self.bytes.retain(|i, _| !(start..end).contains(i));
        Ok(())
    }

    pub(crate) fn clear_secondary(&mut self) {
        self.values[1].clear();
    }
    pub(crate) fn clear_record_group(&mut self, group: u16) {
        self.records.retain(|key, _| key >> 16 != u32::from(group));
    }

    pub(crate) fn record(&self, group: u16, slot: u16) -> Option<&[Value]> {
        self.records
            .get(&(u32::from(group) << 16 | u32::from(slot)))
            .map(Vec::as_slice)
    }

    pub(crate) fn record_space(&self) -> usize {
        MAX_RECORDS.saturating_sub(self.records.len())
    }

    pub(crate) fn replace_record(
        &mut self,
        group: u16,
        slot: u16,
        values: Option<Vec<Value>>,
    ) -> Result<()> {
        let key = u32::from(group) << 16 | u32::from(slot);
        if let Some(values) = values {
            ensure!(
                values.len() <= 128
                    && (self.record_space() > 0 || self.records.contains_key(&key)),
                "record capacity exceeded"
            );
            self.records.insert(key, values);
        } else {
            self.records.remove(&key);
        }
        Ok(())
    }
    pub(crate) fn byte(&self, index: usize) -> u8 {
        self.bytes.get(&index).copied().unwrap_or_default()
    }

    pub(crate) fn global_int(&self, index: usize) -> Result<i32> {
        self.values[0].get(&index).unwrap_or(&Value::Int(0)).number()
    }

    pub(crate) fn set_global_int(&mut self, index: usize, value: i32) {
        self.values[0].insert(index, Value::Int(value));
    }

    pub(crate) fn set_byte(&mut self, index: usize, value: u8) {
        self.bytes.insert(index, value);
    }
}

#[derive(Debug, Serialize, Deserialize)]
struct Frame {
    id: i32,
    return_to: usize,
    base: usize,
    locals: Vec<Value>,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Event<'a> {
    System(i32),
    Text { compact: bool, bytes: &'a [u8] },
    Newline(i32),
    End,
}

#[derive(Debug, Serialize, Deserialize)]
pub(crate) struct Machine {
    pub(crate) pc: usize,
    pub(crate) label: Option<i32>,
    pub(crate) vars: Variables,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) random_seed: Option<u32>,
    stack: Vec<Value>,
    frames: Vec<Frame>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    callers: Vec<Caller>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    choice_set: Option<ChoiceSet>,
    // Keep the system call at its original PC until its host result is ready.
    pending: Option<(i32, usize)>,
    fault: Option<String>,
}

mod choices;
use choices::ChoiceSet;
mod scenarios;
use scenarios::Caller;

enum Suspension<'a> {
    Wait(Option<(i32, usize)>, &'a Variables),
    Caller(usize),
}

impl Machine {
    pub(crate) fn bootstrap(seed: u32) -> Self {
        let mut vm = Self::new(0);
        vm.random_seed = Some(seed);
        vm
    }
    /// Bound diagnostics even for an untrusted script that fills every stack slot.
    pub(crate) fn context(&self) -> serde_json::Value {
        use serde_json::json;
        let brief = |v: &Value| match v {
            Value::Int(n) => json!(n),
            Value::Bytes(b) => json!({"bytes": b.len(), "prefix": &b[..b.len().min(32)]}),
        };
        let tail = self.stack.len().saturating_sub(12);
        json!({
            "label": self.label, "pc": self.pc, "pending": self.pending,
            "scenarios": self.callers.iter().map(|c| (&c.name, c.return_pc)).collect::<Vec<_>>(),
            "stack_depth": self.stack.len(), "stack_tail": self.stack[tail..].iter().map(brief).collect::<Vec<_>>(),
            "calls": self.frames.iter().map(|f| json!({"function": f.id, "return_pc": f.return_to,
                "base": f.base, "local_count": f.locals.len(),
                "locals": f.locals.iter().take(8).map(brief).collect::<Vec<_>>() })).collect::<Vec<_>>(),
            "byte_variables": self.vars.bytes.iter().take(32).collect::<Vec<_>>(),
            "word_variables": self.vars.words.iter().take(16).collect::<Vec<_>>(),
            "value_variables": self.vars.values.each_ref().map(|bank| bank.iter().take(8)
                .map(|(k,v)| (*k,brief(v))).collect::<Vec<_>>()),
            "extended_bytes": self.vars.extended_bytes.iter().take(16).collect::<Vec<_>>(),
            "record_keys": self.vars.records.keys().take(32).collect::<Vec<_>>(),
        })
    }

    pub(crate) fn new(pc: usize) -> Self {
        Self {
            pc,
            label: None,
            vars: Variables::default(),
            random_seed: None,
            stack: Vec::new(),
            frames: Vec::new(),
            pending: None,
            callers: Vec::new(),
            choice_set: None,
            fault: None,
        }
    }

    fn base(&self) -> usize {
        self.frames.last().map_or(0, |f| f.base)
    }

    pub(crate) fn module_name<'a>(&self, scenario: &'a Module, lib: &'a Library) -> &'a str {
        if self.frames.is_empty() {
            &scenario.name
        } else {
            &lib.module.name
        }
    }

    pub(crate) fn arguments(&self) -> &[Value] {
        &self.stack[self.base()..]
    }

    // A jump may skip several label instructions (e.g. a returning scenario
    // in 04_03). The last executed label must reach the outer call without
    // executing another label. Follow both branch edges, each PC at most once.
    fn check_label(scenario: &Module, label: Option<i32>, origin: usize) -> Result<()> {
        let entry = match label {
            Some(id) => scenario.fetch(scenario.label(usize::try_from(id)?)?)?.1,
            None => 0, // A parent can call a child before its first label.
        };
        let mut pending = vec![entry];
        let mut seen = std::collections::HashSet::new();
        while let Some(pc) = pending.pop() {
            if pc == origin {
                return Ok(());
            }
            if pc >= scenario.code().len() || !seen.insert(pc) {
                continue;
            }
            let (ins, next) = scenario.fetch(pc)?;
            match ins.op {
                0x00 | 0x01 | 0x16 | 0x19 => continue,
                0x14 => pending.push(ins.integer as usize),
                0x15 | 0x1b => {
                    pending.push(ins.integer as usize);
                    continue;
                }
                _ => {}
            }
            pending.push(next);
        }
        bail!("saved label does not contain the suspended call")
    }

    // Compare the serialized operands to the original instruction suffix.
    // Parent calls use only literals. Their child can change the global banks.
    fn check_call(
        module: &Module,
        start: usize,
        pc: usize,
        id: i32,
        args: &[Value],
        vars: Option<&Variables>,
    ) -> Result<()> {
        let index = module
            .starts
            .binary_search(&u32::try_from(pc)?)
            .ok()
            .context("invalid saved call site")?;
        let mut offsets = module.starts[..index].iter().rev();
        let mut previous = || -> Result<Instruction<'_>> {
            let offset = *offsets.next().context("missing saved call operand")? as usize;
            ensure!(offset >= start, "saved call crosses function boundary");
            Ok(module.fetch(offset)?.0)
        };
        ensure!(previous()?.int(id), "saved call identifier mismatch");
        for arg in args.iter().rev() {
            let ins = previous()?;
            let matches = match (arg, ins.op) {
                (Value::Int(n), 0x32) => *n == ins.integer,
                (Value::Bytes(bytes), 0x33) => *bytes == ins.string,
                (Value::Int(n), 0x34) => {
                    let (b, a) = (previous()?, previous()?);
                    a.op == 0x32 && b.op == 0x32 && a.integer.wrapping_add(b.integer) == *n
                }
                // 02_02 navigation computes the return mode as 1 - byte[614].
                (Value::Int(n @ (0 | 1)), 0x35)
                    if id == 29 && matches!(args, [Value::Int(_), Value::Int(43)]) =>
                {
                    previous()?.op == 0x02
                        && previous()?.int(614)
                        && previous()?.int(1)
                        && vars.is_some_and(|v| *n == 1 - i32::from(v.byte(614)))
                }
                _ => false,
            };
            ensure!(matches, "saved call operand mismatch");
        }
        Ok(())
    }

    /// Validate detached state before using any saved frame as a stack or library index.
    pub(crate) fn validate_wait(&self, scenario: &Module, library: &Library) -> Result<i32> {
        ensure!(
            self.fault.is_none() && self.frames.len() <= MAX_DEPTH && self.stack.len() <= MAX_STACK,
            "invalid saved MES stack"
        );
        let valid_value = |v: &Value| !matches!(v, Value::Bytes(s) if s.len() >= MAX_STRING);
        ensure!(
            self.stack.iter().all(valid_value)
                && self
                    .vars
                    .bytes
                    .keys()
                    .chain(self.vars.words.keys())
                    .all(|&i| i < MAX_SLOT)
                && self.vars.extended_bytes.keys().all(|&i| i < EXTENDED_LIMIT)
                && self
                    .vars
                    .values
                    .iter()
                    .all(|bank| bank.iter().all(|(&i, v)| i < MAX_SLOT && valid_value(v)))
                && self.vars.records.len() <= MAX_RECORDS
                && self
                    .vars
                    .records
                    .values()
                    .all(|v| v.len() <= 128 && v.iter().all(valid_value)),
            "invalid saved MES variables"
        );
        ensure!(self.label.is_some(), "missing saved scenario label");
        let id = Self::validate_position(
            scenario,
            library,
            self.pc,
            self.label,
            Suspension::Wait(self.pending, &self.vars),
            &self.stack,
            &self.frames,
        )?;
        self.validate_choices(scenario, library, id)?;
        Ok(id)
    }

    fn validate_position(
        scenario: &Module,
        library: &Library,
        pc: usize,
        label: Option<i32>,
        suspension: Suspension<'_>,
        stack: &[Value],
        frames: &[Frame],
    ) -> Result<i32> {
        ensure!(
            frames.len() <= MAX_DEPTH && stack.len() <= MAX_STACK,
            "invalid saved MES execution context"
        );
        let valid_value = |v: &Value| !matches!(v, Value::Bytes(s) if s.len() >= MAX_STRING);
        ensure!(stack.iter().all(valid_value), "invalid saved MES operand");
        let mut module = scenario;
        let mut bounds = 0..scenario.code().len();
        let mut base = 0;
        for frame in frames {
            let call = frame
                .return_to
                .checked_sub(1)
                .context("invalid saved return address")?;
            ensure!(
                bounds.contains(&call)
                    && bounds.contains(&frame.return_to)
                    && module.fetch(call)?.0.op == 0x17,
                "invalid saved library caller"
            );
            Self::check_call(module, bounds.start, call, frame.id, &[], None)?;
            let function = library
                .functions
                .get(&frame.id)
                .context("unknown saved library function")?;
            ensure!(
                (base..=stack.len()).contains(&frame.base)
                    && frame.locals.len() == function.args
                    && frame.locals.iter().all(valid_value),
                "invalid saved library frame"
            );
            base = frame.base;
            module = &library.module;
            bounds = function.start..function.end;
        }
        let (ins, next) = module.fetch(pc)?;
        let args = &stack[base..];
        let ((id, resume), args, vars) = match suspension {
            Suspension::Wait(pending, vars) => (
                pending.context("saved MES machine has no pending host call")?,
                args,
                Some(vars),
            ),
            Suspension::Caller(next) => {
                // 21/1 consumes only the last two operands. Preserve the parent's
                // other operands across consecutive calls, even inside LIB.
                let start = args.len().checked_sub(2).context("short scenario call")?;
                ((21, next), &args[start..], None)
            }
        };
        ensure!(
            bounds.contains(&pc) && bounds.contains(&next) && ins.op == 0x18 && resume == next,
            "invalid saved MES instruction or resume address"
        );
        // Only the first LIB call belongs to the scenario. Its return address
        // was checked in the frame walk above.
        let origin = frames.first().map_or(pc, |f| f.return_to - 1);
        Self::check_label(scenario, label, origin)?;
        Self::check_call(module, bounds.start, pc, id, args, vars)?;
        Ok(id)
    }

    fn pop(&mut self) -> Result<Value> {
        ensure!(self.stack.len() > self.base(), "operand stack underflow");
        Ok(self.stack.pop().unwrap())
    }

    fn push(&mut self, v: Value) -> Result<()> {
        ensure!(self.stack.len() < MAX_STACK, "operand stack limit");
        self.stack.push(v);
        Ok(())
    }

    fn index(&mut self) -> Result<usize> {
        self.index_below(MAX_SLOT)
    }

    fn index_below(&mut self, limit: usize) -> Result<usize> {
        let n = usize::try_from(self.pop()?.number()?).context("negative variable slot")?;
        ensure!(n < limit, "variable slot {n} exceeds limit");
        Ok(n)
    }

    // Syscall 27 stores snapshots of the secondary tagged bank (native offset 0x48).
    // The record key is two low words, with the group in the high word.
    fn record_key(&mut self) -> Result<u32> {
        let group = self.pop()?.number()? as u16;
        let key = self.pop()?.number()? as u16;
        Ok((u32::from(group) << 16) | u32::from(key))
    }

    fn record_command(&mut self, command: i32) -> Result<()> {
        self.pop()?;
        match command {
            2 => {
                let base = self.index()?;
                let key = self.record_key()?;
                let found = self.vars.records.get(&key);
                if let Some(record) = found {
                    ensure!(
                        base + record.len() <= MAX_SLOT,
                        "record restore exceeds variable bank"
                    );
                    for (i, v) in record.iter().enumerate() {
                        self.vars.values[1].insert(base + i, v.clone());
                    }
                }
                self.push(Value::Int(i32::from(found.is_some())))?;
            }
            4 => {
                let base = self.index()?;
                let count = self.index()?;
                let key = self.record_key()?;
                ensure!(
                    count <= 128 && base + count <= MAX_SLOT,
                    "record exceeds variable bank"
                );
                ensure!(
                    self.vars.records.contains_key(&key) || self.vars.record_space() > 0,
                    "record count exceeds limit"
                );
                let values = (base..base + count)
                    .map(|i| {
                        self.vars.values[1]
                            .get(&i)
                            .cloned()
                            .unwrap_or(Value::Int(0))
                    })
                    .collect();
                self.vars.records.insert(key, values);
            }
            5 => {
                let key = self.record_key()?;
                self.vars.records.remove(&key);
            }
            6 => {
                let group = self.pop()?.number()? as u16;
                self.vars
                    .records
                    .retain(|&k, _| (k >> 16) != u32::from(group));
            }
            _ => bail!("unsupported record command {command}"),
        }
        Ok(())
    }

    pub(crate) fn complete(&mut self, consumed: usize, result: Option<Value>) -> Result<()> {
        let (_, next) = self.pending.context("no suspended MES system call")?;
        ensure!(
            consumed <= self.arguments().len(),
            "insufficient system call arguments"
        );
        let kept = self.stack.len() - consumed;
        ensure!(
            result.is_none() || kept < MAX_STACK,
            "result exceeds operand stack limit"
        );
        self.stack.truncate(kept);
        if let Some(value) = result {
            self.stack.push(value);
        }
        self.pc = next;
        self.pending = None;
        Ok(())
    }

    /// System 21/0 enters the new scenario at byte zero. No return address
    /// from the outgoing module is valid in the new code image.
    pub(crate) fn transfer(&mut self, next: &Module) -> Result<()> {
        let Some((21, _)) = self.pending else {
            bail!("no pending scenario transfer")
        };
        let [Value::Bytes(name), Value::Int(0)] = self.stack.as_slice() else {
            bail!("invalid scenario transfer operands")
        };
        ensure!(
            self.frames.is_empty() && name.eq_ignore_ascii_case(next.name().as_bytes()),
            "invalid scenario transfer target or stack"
        );
        next.fetch(0)?;
        self.stack.clear();
        self.callers.clear();
        self.choice_set = None;
        self.pc = 0;
        self.label = None;
        self.pending = None;
        Ok(())
    }

    pub(crate) fn run<'a>(
        &mut self,
        scenario: &'a Module,
        library: &'a Library,
        budget: &mut usize,
    ) -> Result<Event<'a>> {
        if let Some(error) = &self.fault {
            bail!("{error}");
        }
        let result = self.run_until_event(scenario, library, budget).map_err(|error| {
            let detail = format!("{error} ({} MES execution state {})",
                                 self.module_name(scenario, library), self.context());
            error.context(detail)
        });
        if let Err(error) = &result {
            self.fault = Some(format!("{error:#}"));
        }
        result
    }

    fn run_until_event<'a>(
        &mut self,
        scenario: &'a Module,
        library: &'a Library,
        budget: &mut usize,
    ) -> Result<Event<'a>> {
        if let Some((id, _)) = self.pending {
            return Ok(Event::System(id));
        }
        loop {
            let module = if self.frames.is_empty() {
                scenario
            } else {
                &library.module
            };
            let pc = self.pc;
            let (ins, next) = module.fetch(pc)?;
            ensure!(
                *budget > 0,
                "{}:{pc:#x}: execution budget exhausted",
                module.name
            );
            *budget -= 1;
            if let Some(frame) = self.frames.last() {
                let f = &library.functions[&frame.id];
                ensure!(
                    (f.start..f.end).contains(&pc),
                    "{}:{pc:#x}: left function {}",
                    module.name,
                    frame.id
                );
            }
            let frame = self.frames.last().map(|f| f.id);
            let step = self.execute(ins, next, library).with_context(|| format!(
                "{}:{pc:#x}: opcode {:#04x}, immediate {}, label {:?}, function {frame:?}",
                module.name, ins.op, ins.integer, self.label
            ))?;
            if let Some(event) = step {
                return Ok(event);
            }
        }
    }

    fn execute<'a>(
        &mut self,
        ins: Instruction<'a>,
        next: usize,
        library: &Library,
    ) -> Result<Option<Event<'a>>> {
        let mut target = next;
        match ins.op {
            0x00 => return Ok(Some(Event::End)),
            0x01 => {
                ensure!(ins.integer == 0, "unsupported return operand");
                let frame = self
                    .frames
                    .last()
                    .context("return outside library function")?;
                ensure!(
                    self.stack.len() == frame.base,
                    "unbalanced function operand stack"
                );
                target = self.frames.pop().unwrap().return_to;
            }
            0x02..=0x06 => {
                let i = self.index()?;
                let val = match ins.op {
                    0x02 => Value::Int(self.vars.byte(i).into()),
                    0x03 => Value::Int(self.vars.words.get(&i).copied().unwrap_or_default().into()),
                    0x04 | 0x05 => self.vars.values[usize::from(ins.op - 4)]
                        .get(&i)
                        .cloned()
                        .unwrap_or(Value::Int(0)),
                    _ => self
                        .frames
                        .last()
                        .and_then(|f| f.locals.get(i))
                        .context("local read outside call arguments")?
                        .clone(),
                };
                self.push(val)?;
            }
            0x0a | 0x0b => {
                self.pc = next;
                return Ok(Some(Event::Text {
                    compact: ins.op == 0x0a,
                    bytes: ins.string,
                }));
            }
            0x0c..=0x11 => {
                let i = if ins.op == 0x11 {
                    self.index_below(EXTENDED_LIMIT)?
                } else {
                    self.index()?
                };
                let val = self.pop()?;
                match ins.op {
                    0x0c => {
                        self.vars.set_byte(i, val.number()? as u8);
                    }
                    0x0d => {
                        self.vars.words.insert(i, val.number()? as u16);
                    }
                    0x0e | 0x0f => {
                        self.vars.values[usize::from(ins.op - 0x0e)].insert(i, val);
                    }
                    0x10 => {
                        *self
                            .frames
                            .last_mut()
                            .and_then(|f| f.locals.get_mut(i))
                            .context("local write outside call arguments")? = val;
                    }
                    _ => {
                        self.vars.extended_bytes.insert(i, val.number()? as u8);
                    }
                }
            }
            0x14 => {
                if self.pop()?.number()? == 0 {
                    target = ins.integer as usize;
                }
            }
            0x15 => target = ins.integer as usize,
            0x17 => {
                let id = self.pop()?.number()?;
                let f = library
                    .functions
                    .get(&id)
                    .with_context(|| format!("unregistered function {id}"))?;
                ensure!(self.frames.len() < MAX_DEPTH, "call depth limit");
                ensure!(
                    self.arguments().len() >= f.args,
                    "missing arguments for function {id}"
                );
                let mut locals = self.stack.split_off(self.stack.len() - f.args);
                locals.reverse();
                self.frames.push(Frame {
                    id,
                    locals,
                    base: self.stack.len(),
                    return_to: next,
                });
                target = f.start;
            }
            0x18 => {
                let id = self.pop()?.number()?;
                if id == 27
                    && let Some(Value::Int(command @ (2 | 4 | 5 | 6))) = self.arguments().last()
                {
                    self.record_command(*command)?;
                } else {
                    self.pending = Some((id, next));
                    return Ok(Some(Event::System(id)));
                }
            }
            0x19 => self.label = Some(ins.integer),
            0x1a => self.choice_set = Some(ChoiceSet::start(ins.pc)),
            0x1b => {
                self.register_choice(ins.pc)?;
                target = usize::try_from(ins.integer)?;
            }
            0x1c => {
                self.pc = next;
                return Ok(Some(Event::Newline(ins.integer)));
            }
            0x32 => self.push(Value::Int(ins.integer))?,
            0x33 => self.push(Value::Bytes(ins.string.to_vec()))?,
            0x39 => {
                // The reviewed 0x39 handler constructs MT from the environment on
                // each call and uses unsigned DIV on its first tempered word.
                // Keep the seed optional until the host supplies a session value.
                let bound = self.pop()?.number()? as u32;
                ensure!(bound != 0, "zero MES random bound");
                let seed = self.random_seed.context("missing MES session seed")?;
                let word = crysirror_core::random::Mt19937::new(seed).next_u32();
                self.push(Value::Int((word % bound) as i32))?;
            }
            0x34..=0x38 | 0x3a..=0x43 => {
                let right = self.pop()?;
                let left = self.pop()?;
                self.push(Value::binary(left, right, ins.op)?)?;
            }
            _ => bail!("unsupported executable operation"),
        }
        self.pc = target;
        Ok(None)
    }
}

#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_scenarios;
