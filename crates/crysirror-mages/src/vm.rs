// SPDX-License-Identifier: MPL-2.0
//! Script threads: their memory, groups, scheduling and expressions.

use crate::{
    engine::Engine,
    expression::{self, Expression, Place},
    files::Mount,
    script::Script,
    vars::*,
};
use anyhow::{Context, Result, bail, ensure};
use std::{
    collections::BTreeSet,
    ops::{Index, IndexMut},
};

pub const THREADS: usize = 100;
pub const GROUPS: usize = 12;
pub const BUFFERS: usize = 16;
pub const TEXT_TABLES: usize = 16;
/// Instructions a thread may run without waiting before it counts as hung.
const BUDGET: u32 = 1_000_000;
/// Threads that start threads that start threads.
const NESTING: u32 = 16;

pub mod state {
    pub const DESTROY: i32 = 0x0800_0000;
    pub const DISPLAY: i32 = 0x2000_0000;
    pub const PAUSE: i32 = 0x4000_0000;
}

/// Offsets into a thread's memory, which scripts also read and write.
pub mod field {
    pub const FLAGS: usize = 0;
    pub const PRIORITY: usize = 4;
    pub const BUFFER: usize = 5;
    pub const WAIT: usize = 6;
    pub const PARAMETER: usize = 7;
    pub const ADDRESS: usize = 8;
    pub const LOOP_COUNT: usize = 9;
    pub const LOOP_LABEL: usize = 10;
    pub const DEPTH: usize = 11;
    pub const RETURN_ADDRESS: usize = 12;
    pub const RETURN_BUFFER: usize = 20;
    pub const DRAW_PRIORITY: usize = 32;
    pub const DRAW_TYPE: usize = 33;
    pub const ALPHA: usize = 34;
    pub const VARIABLES: usize = 47;
    pub const COUNT: usize = VARIABLES + 32;
}

pub const CALL_DEPTH: usize = 8;
const NO_LABEL: i32 = 0xFFFF;

#[derive(Clone, Debug)]
pub struct Thread {
    pub group: usize,
    /// The message page its text goes to.
    pub page: usize,
    pub fields: [i32; field::COUNT],
}

impl Index<usize> for Thread {
    type Output = i32;
    fn index(&self, index: usize) -> &i32 {
        &self.fields[index]
    }
}

impl IndexMut<usize> for Thread {
    fn index_mut(&mut self, index: usize) -> &mut i32 {
        &mut self.fields[index]
    }
}

/// Where a string or a data block is.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Location {
    pub buffer: usize,
    pub address: usize,
}

/// What the running thread does after an instruction.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Flow {
    Next,
    /// Goes on behind the instruction in the next frame.
    Block,
    /// Runs the instruction again in the next frame.
    Retry,
}

impl Flow {
    pub fn retry_if(again: bool) -> Self {
        if again { Self::Retry } else { Self::Next }
    }
}

pub struct Machine {
    pub buffers: [Option<Script>; BUFFERS],
    pub threads: [Option<Thread>; THREADS],
    pub groups: [i32; GROUPS],
    /// Threads of all groups in the order they were created.
    order: Vec<usize>,
    pub text_tables: [Location; TEXT_TABLES],
    pub switch: i32,
    /// The thread whose instruction runs.
    pub current: usize,
    /// Where that instruction starts.
    pub start: usize,
    /// Group and number of every instruction that ran, for reports.
    pub seen: BTreeSet<[u8; 2]>,
    nesting: u32,
    random: u32,
}

impl Machine {
    pub fn new(seed: u32) -> Self {
        Self {
            buffers: Default::default(),
            threads: [const { None }; THREADS],
            groups: [state::DISPLAY; GROUPS],
            order: Vec::new(),
            text_tables: Default::default(),
            switch: 0,
            current: 0,
            start: 0,
            seen: BTreeSet::new(),
            nesting: 0,
            random: seed | 1,
        }
    }

    pub fn script(&self, buffer: i32) -> Result<&Script> {
        usize::try_from(buffer)
            .ok()
            .and_then(|buffer| self.buffers.get(buffer)?.as_ref())
            .with_context(|| format!("no script in buffer {buffer}"))
    }

    pub fn at(&self, location: Location) -> Result<&Script> {
        self.script(location.buffer as i32)
    }

    pub fn thread(&mut self) -> &mut Thread {
        self.threads[self.current]
            .as_mut()
            .expect("the running thread exists")
    }

    /// Fifteen random bits.
    pub fn random(&mut self) -> i32 {
        self.random ^= self.random << 13;
        self.random ^= self.random >> 17;
        self.random ^= self.random << 5;
        (self.random >> 8 & 0x7FFF) as i32
    }

    pub fn create(&mut self, group: i32, buffer: i32, address: usize) -> Result<usize> {
        let group = usize::try_from(group)
            .ok()
            .filter(|group| *group < GROUPS)
            .with_context(|| format!("thread group {group} is out of range"))?;
        let id = self
            .threads
            .iter()
            .position(Option::is_none)
            .context("all script threads are in use")?;
        let mut thread = Thread {
            group,
            page: 0,
            fields: [0; field::COUNT],
        };
        thread[field::BUFFER] = buffer;
        thread[field::ADDRESS] = address as i32;
        thread[field::LOOP_LABEL] = NO_LABEL;
        self.threads[id] = Some(thread);
        self.order.push(id);
        Ok(id)
    }

    fn alive(&self, id: usize) -> bool {
        self.threads[id].is_some()
    }

    fn value(&self, id: usize, field: usize) -> i32 {
        self.threads[id].as_ref().map_or(0, |thread| thread[field])
    }

    /// Threads by group and then by the given priority.
    fn sorted(&self, priority: usize, wanted: impl Fn(&Thread) -> bool) -> Vec<usize> {
        let mut list: Vec<usize> = self
            .order
            .iter()
            .copied()
            .filter(|id| self.threads[*id].as_ref().is_some_and(&wanted))
            .collect();
        list.sort_by_key(|id| {
            let thread = self.threads[*id].as_ref().expect("listed threads exist");
            (thread[priority], thread.group)
        });
        list
    }

    pub fn jump(&mut self, buffer: i32, address: usize) {
        let thread = self.thread();
        thread[field::BUFFER] = buffer;
        thread[field::ADDRESS] = address as i32;
    }

    pub fn call(&mut self, buffer: i32, address: usize) -> Result<()> {
        let thread = self.thread();
        let depth = thread[field::DEPTH] as usize;
        ensure!(depth < CALL_DEPTH, "calls nest deeper than {CALL_DEPTH}");
        thread[field::RETURN_ADDRESS + depth] = thread[field::ADDRESS];
        thread[field::RETURN_BUFFER + depth] = thread[field::BUFFER];
        thread[field::DEPTH] += 1;
        self.jump(buffer, address);
        Ok(())
    }

    /// Whether there was a call to return from.
    pub fn leave(&mut self) -> bool {
        let thread = self.thread();
        let depth = thread[field::DEPTH] as usize;
        if !(1..=CALL_DEPTH).contains(&depth) {
            return false;
        }
        thread[field::DEPTH] -= 1;
        let address = thread[field::RETURN_ADDRESS + depth - 1];
        let buffer = thread[field::RETURN_BUFFER + depth - 1];
        self.jump(buffer, address as usize);
        true
    }

    /// The string a text table names.
    pub fn table_string(&self, table: usize, index: usize) -> Result<Location> {
        let table = *self
            .text_tables
            .get(table)
            .with_context(|| format!("text table {table}"))?;
        let script = self.at(table)?;
        let string = script.u16(table.address + 2 * index)?;
        Ok(Location {
            buffer: table.buffer,
            address: script.string(string.into())?,
        })
    }
}

/// Reading the operands of the running instruction.
impl Engine {
    fn advance(&mut self, by: usize) -> Result<(i32, usize)> {
        let thread = self.vm.thread();
        let at = thread[field::ADDRESS];
        thread[field::ADDRESS] = at + by as i32;
        Ok((
            thread[field::BUFFER],
            usize::try_from(at).context("negative script address")?,
        ))
    }

    pub fn byte(&mut self) -> Result<u8> {
        let (buffer, at) = self.advance(1)?;
        self.vm.script(buffer)?.u8(at)
    }

    pub fn short(&mut self) -> Result<u16> {
        let (buffer, at) = self.advance(2)?;
        self.vm.script(buffer)?.u16(at)
    }

    pub fn long(&mut self) -> Result<i32> {
        let (buffer, at) = self.advance(4)?;
        self.vm.script(buffer)?.i32(at)
    }

    /// The address of a label of the running script.
    pub fn label(&mut self) -> Result<usize> {
        let index = self.short()?;
        self.here()?.label(index.into())
    }

    pub fn far_label(&mut self, buffer: i32) -> Result<usize> {
        let index = self.short()?;
        self.vm.script(buffer)?.label(index.into())
    }

    pub fn here(&mut self) -> Result<&Script> {
        let buffer = self.vm.thread()[field::BUFFER];
        self.vm.script(buffer)
    }

    /// A string of the running script, by number.
    pub fn string(&mut self) -> Result<Location> {
        let index = self.short()?;
        self.string_at(index)
    }

    pub fn string_at(&mut self, index: u16) -> Result<Location> {
        let buffer = self.vm.thread()[field::BUFFER];
        Ok(Location {
            buffer: buffer as usize,
            address: self.vm.script(buffer)?.string(index.into())?,
        })
    }

    pub fn arg(&mut self) -> Result<i32> {
        let (buffer, at) = self.advance(0)?;
        let (expression, end) = expression::parse(self.vm.script(buffer)?, at)?;
        self.vm.thread()[field::ADDRESS] = end as i32;
        expression.map_or(Ok(0), |expression| self.evaluate(&expression))
    }

    pub fn args<const N: usize>(&mut self) -> Result<[i32; N]> {
        let mut values = [0; N];
        for value in &mut values {
            *value = self.arg()?;
        }
        Ok(values)
    }

    fn evaluate(&mut self, expression: &Expression) -> Result<i32> {
        Ok(match expression {
            Expression::Number(value) => *value,
            Expression::Place(place, index) => {
                let index = self.evaluate(index)?;
                self.load(*place, index)?
            }
            Expression::Data(base, index) => {
                let base = self.evaluate(base)?;
                let index = self.evaluate(index)?;
                let at = i64::from(base) + 4 * i64::from(index);
                self.here()?.i32(usize::try_from(at)?)?
            }
            Expression::Label(index) => {
                let index = self.evaluate(index)?;
                self.here()?.label(usize::try_from(index)?)? as i32
            }
            Expression::FarLabel(buffer, index) => {
                let buffer = self.evaluate(buffer)?;
                let index = self.evaluate(index)?;
                self.vm.script(buffer)?.label(usize::try_from(index)?)? as i32
            }
            Expression::Random(limit) => {
                let limit = self.evaluate(limit)?;
                limit.wrapping_mul(self.vm.random()) >> 15
            }
            Expression::Not(value) => !self.evaluate(value)?,
            Expression::Binary(kind, left, right) => {
                let left = self.evaluate(left)?;
                expression::binary(*kind, left, self.evaluate(right)?)
            }
            Expression::Assign(kind, place, value) => {
                let old = self.evaluate(place)?;
                let value = self.evaluate(value)?;
                let value = match expression::compound(*kind) {
                    Some(kind) => expression::binary(kind, old, value),
                    None => value,
                };
                self.assign(place, value)?
            }
            Expression::Step(by, place) => {
                let old = self.evaluate(place)?;
                self.assign(place, old.wrapping_add(*by))?
            }
        })
    }

    fn load(&mut self, place: Place, index: i32) -> Result<i32> {
        Ok(match place {
            Place::Work => *self.vars.word(index)?,
            Place::Flag => self.vars.script_flag(index).into(),
            Place::Thread => *self.member(index)?,
        })
    }

    /// An assignment has no value of its own.
    fn assign(&mut self, target: &Expression, value: i32) -> Result<i32> {
        let Expression::Place(place, index) = target else {
            bail!("assignment to something that is no variable");
        };
        let index = self.evaluate(index)?;
        match place {
            Place::Work => *self.vars.word(index)? = value,
            Place::Flag => self.vars.set_script_flag(index, value != 0),
            Place::Thread => *self.member(index)? = value,
        }
        Ok(0)
    }

    pub fn member(&mut self, index: i32) -> Result<&mut i32> {
        usize::try_from(index)
            .ok()
            .and_then(|index| self.vm.thread().fields.get_mut(index))
            .with_context(|| format!("thread field {index} is out of range"))
    }

    pub fn load_script(&mut self, buffer: i32, id: i32) -> Result<()> {
        let slot = usize::try_from(buffer)
            .ok()
            .filter(|slot| *slot < BUFFERS)
            .with_context(|| format!("script buffer {buffer} is out of range"))?;
        let id = u32::try_from(id)?;
        let data = self.files.read(Mount::Script, id)?;
        self.vm.buffers[slot] = Some(Script::new(id, data)?);
        self.vars[SW_SCRIPTNO0 + slot] = id as i32;
        Ok(())
    }

    pub fn destroy_thread(&mut self, id: usize) {
        self.vm.threads[id] = None;
        self.vm.order.retain(|other| *other != id);
        self.ui.boxes.remove(&id);
    }

    /// Runs a thread until it waits.
    pub fn run_thread(&mut self, id: usize) -> Result<()> {
        ensure!(self.vm.nesting < NESTING, "script threads nest too deep");
        let outer = std::mem::replace(&mut self.vm.current, id);
        self.vm.nesting += 1;
        let result = self.run_current();
        self.vm.nesting -= 1;
        self.vm.current = outer;
        result
    }

    fn run_current(&mut self) -> Result<()> {
        for _ in 0..BUDGET {
            let (buffer, start) = self.advance(0)?;
            self.vm.start = start;
            let flow = self.instruction().with_context(|| {
                let script = self.vm.script(buffer).map_or(0, |script| script.id);
                format!("script {script} at {start:#x}")
            })?;
            if !self.vm.alive(self.vm.current) {
                return Ok(());
            }
            match flow {
                Flow::Next => {}
                Flow::Block => return Ok(()),
                Flow::Retry => {
                    self.vm.jump(buffer, start);
                    return Ok(());
                }
            }
        }
        let thread = self.vm.thread().clone();
        bail!(
            "a script thread never waits (buffer {}, at {:#x})",
            thread[field::BUFFER],
            thread[field::ADDRESS]
        )
    }

    fn remove_flagged(&mut self) {
        for id in 0..THREADS {
            if self.vm.value(id, field::FLAGS) & state::DESTROY != 0 {
                self.destroy_thread(id);
            }
        }
    }

    /// One frame of all scripts. Afterwards `self.components` lists what to draw.
    pub fn run_scripts(&mut self) -> Result<()> {
        for group in 0..GROUPS {
            if self.vm.groups[group] & state::DESTROY != 0 {
                self.vm.groups[group] &= !state::DESTROY;
                for id in 0..THREADS {
                    let thread = self.vm.threads[id].as_ref();
                    if thread.is_some_and(|thread| thread.group == group) {
                        self.destroy_thread(id);
                    }
                }
            }
        }
        self.remove_flagged();
        let groups = self.vm.groups;
        let running = self.vm.sorted(field::PRIORITY, |thread| {
            (groups[thread.group] | thread[field::FLAGS]) & state::PAUSE == 0
        });
        for id in running {
            // An earlier thread may have ended it, or loaded a save over it.
            if self.vm.alive(id) {
                self.run_thread(id)?;
            }
        }
        self.remove_flagged();

        let groups = self.vm.groups;
        let shown = self.vm.sorted(field::DRAW_PRIORITY, |thread| {
            groups[thread.group] & thread[field::FLAGS] & state::DISPLAY != 0
        });
        self.components.clear();
        for id in shown {
            let kind = self.vm.value(id, field::DRAW_TYPE) & 0xFF;
            if kind == crate::engine::component::MASK {
                self.vars[SW_RESTARTMASK] = self.vm.value(id, field::ALPHA);
            }
            self.components.push(kind);
        }
        Ok(())
    }
}
