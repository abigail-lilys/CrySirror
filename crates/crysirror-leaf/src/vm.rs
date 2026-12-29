// SPDX-License-Identifier: MPL-2.0
//! Runs `LSCR` programs. The machine knows expressions, branches, blocks and variables;
//! every function goes out as a [`Step::Call`], and its result comes back through
//! [`Machine::give`], at once or many frames later. All of its state can be saved in
//! between.

use crate::program::{Item, Program};
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, sync::Arc};

const MAX_GLOBALS: usize = 1024;
const MAX_DEPTH: usize = 256;
/// Fractions this close are equal.
const NEAR: f64 = 1e-6;

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub enum Value {
    Int(i32),
    Float(f32),
    /// Number of a text of the running script.
    Text(u32),
}

impl Value {
    pub const ZERO: Self = Self::Int(0);

    pub fn int(self) -> i32 {
        match self {
            Self::Int(value) => value,
            Self::Float(value) => value as i32,
            Self::Text(_) => 0,
        }
    }

    pub fn number(self) -> f64 {
        match self {
            Self::Int(value) => value.into(),
            Self::Float(value) => value.into(),
            Self::Text(_) => 0.0,
        }
    }

    fn holds(self) -> bool {
        match self {
            Self::Int(value) => value != 0,
            Self::Float(value) => value != 0.0,
            Self::Text(_) => true,
        }
    }

    fn equals(self, other: Self) -> bool {
        match (self, other) {
            (Self::Int(a), Self::Int(b)) => a == b,
            (Self::Text(a), Self::Text(b)) => a == b,
            _ => (self.number() - other.number()).abs() < NEAR,
        }
    }

    /// Operators 16 to 22.
    fn combine(self, operator: u8, other: Self) -> Self {
        if let (Self::Int(a), Self::Int(b)) = (self, other) {
            return Self::Int(match operator {
                16 => a.wrapping_add(b),
                17 => a.wrapping_sub(b),
                18 => a.wrapping_mul(b),
                19 | 20 if b == 0 => 0,
                19 => a.wrapping_div(b),
                20 => a.wrapping_rem(b),
                21 => a & b,
                _ => a | b,
            });
        }
        let (a, b) = (self.number(), other.number());
        Self::Float(match operator {
            16 => a + b,
            17 => a - b,
            18 => a * b,
            19 | 20 if b == 0.0 => 0.0,
            19 => a / b,
            20 => a % b,
            21 => return Self::Int(self.int() & other.int()),
            _ => return Self::Int(self.int() | other.int()),
        } as f32)
    }
}

impl From<bool> for Value {
    fn from(value: bool) -> Self {
        Self::Int(value.into())
    }
}

/// A value, or a variable that has one.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
enum Slot {
    Value(Value),
    Global(usize),
    Array(usize),
    Element(usize, i32),
}

/// A position in a script and the unfinished statement there.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
struct Place {
    script: String,
    at: usize,
    stack: Vec<Slot>,
    /// Where a condition leads that does not hold.
    other: Option<usize>,
    /// The switch whose value is being worked out.
    switch: Option<usize>,
    /// Ends of the switches that are being run.
    switches: Vec<usize>,
    /// The `else if` that a failed condition led to.
    tried: Option<usize>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Step {
    /// Run this function and [`Machine::give`] its result.
    Call { id: u16, arguments: Vec<Value> },
    /// The last script ended.
    Ended,
    /// The budget is used up.
    Busy,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct State {
    place: Place,
    callers: Vec<Place>,
    pub globals: Vec<Value>,
    arrays: BTreeMap<usize, BTreeMap<i32, Value>>,
}

pub trait Scripts {
    /// Nothing when there is no such script.
    fn program(&self, name: &str) -> Result<Option<Arc<Program>>>;
}

#[derive(Clone, Debug)]
pub struct Machine {
    pub state: State,
    program: Arc<Program>,
}

impl Machine {
    pub fn new(program: Arc<Program>, globals: Vec<Value>) -> Self {
        let mut machine = Self {
            state: State {
                place: Place::default(),
                callers: Vec::new(),
                globals,
                arrays: BTreeMap::new(),
            },
            program: program.clone(),
        };
        machine.goto(program);
        machine
    }

    /// Goes on from a saved state.
    pub fn restore(state: State, scripts: &dyn Scripts) -> Result<Self> {
        let name = &state.place.script;
        let program = scripts.program(name)?;
        let program = program.with_context(|| format!("there is no script {name}"))?;
        Ok(Self { state, program })
    }

    pub fn script(&self) -> &str {
        &self.program.name
    }

    /// Script and byte offset of the next item, for messages.
    pub fn position(&self) -> String {
        let offset = Program::offset(self.state.place.at);
        format!("{} at {offset:#x}", self.program.name)
    }

    /// The scripts and blocks that wait for this one.
    pub fn depth(&self) -> usize {
        self.state.callers.len()
    }

    /// Hands in the result of the last call.
    pub fn give(&mut self, value: Value) {
        self.state.place.stack.push(Slot::Value(value));
    }

    /// Leaves everything for another script.
    pub fn goto(&mut self, program: Arc<Program>) {
        self.state.callers.clear();
        self.start(program);
    }

    fn start(&mut self, program: Arc<Program>) {
        self.state.place = Place {
            script: program.name.clone(),
            at: program.entry(),
            ..Place::default()
        };
        self.program = program;
    }

    /// Runs another script; it gives 0 when it is done.
    pub fn enter(&mut self, program: Arc<Program>) -> Result<()> {
        self.keep()?;
        self.start(program);
        Ok(())
    }

    /// Runs a labelled block; it gives 0 when it is done.
    pub fn block(&mut self, label: i32) -> Result<()> {
        let labels = &self.program.labels;
        let at = labels.get(&label).copied();
        let at = at.with_context(|| format!("there is no block {label}"))?;
        self.keep()?;
        self.start(self.program.clone());
        self.state.place.at = at;
        Ok(())
    }

    fn keep(&mut self) -> Result<()> {
        ensure!(
            self.state.callers.len() < MAX_DEPTH,
            "scripts call each other too deeply"
        );
        let place = std::mem::take(&mut self.state.place);
        self.state.callers.push(place);
        Ok(())
    }

    /// Goes back to the caller; false when there is none.
    pub fn leave(&mut self, scripts: &dyn Scripts) -> Result<bool> {
        let Some(place) = self.state.callers.pop() else {
            return Ok(false);
        };
        if place.script != self.program.name {
            let program = scripts.program(&place.script)?;
            self.program = program.with_context(|| format!("no script {}", place.script))?;
        }
        self.state.place = place;
        self.give(Value::ZERO);
        Ok(true)
    }

    /// Runs up to the next function call.
    ///
    /// `count` tells how many arguments a function takes; without one it gets all there
    /// are.
    pub fn run(
        &mut self,
        scripts: &dyn Scripts,
        count: &dyn Fn(u16) -> Option<usize>,
        budget: &mut usize,
    ) -> Result<Step> {
        while *budget > 0 {
            *budget -= 1;
            let position = self.state.place.at;
            let step = self.step(scripts, count);
            let step = step.with_context(|| {
                let offset = Program::offset(position);
                format!("script {} at {offset:#x}", self.program.name)
            })?;
            if let Some(step) = step {
                return Ok(step);
            }
        }
        Ok(Step::Busy)
    }

    fn step(
        &mut self,
        scripts: &dyn Scripts,
        count: &dyn Fn(u16) -> Option<usize>,
    ) -> Result<Option<Step>> {
        let program = self.program.clone();
        let at = self.state.place.at;
        if program.is_end(at) {
            return Ok((!self.leave(scripts)?).then_some(Step::Ended));
        }
        let (item, next) = program.item(at)?;
        self.state.place.at = next;
        match item {
            Item::Int(value) => self.give(Value::Int(value)),
            Item::Float(value) => self.give(Value::Float(value)),
            Item::Text(index) => self.give(Value::Text(index)),
            Item::Global(index) => self.push(Slot::Global(index)),
            Item::Array(index) => self.push(Slot::Array(index)),
            Item::Operator(operator) => self.operate(operator)?,
            Item::End => self.jump(next),
            Item::Call(id) => {
                let arguments = self.arguments(count(id), next)?;
                return Ok(Some(Step::Call { id, arguments }));
            }
            Item::Block | Item::Case | Item::For { .. } => {}
            Item::Return => return Ok((!self.leave(scripts)?).then_some(Step::Ended)),
            Item::If { other, end } => self.state.place.other = Some(other.unwrap_or(end)),
            Item::When { other } => self.state.place.other = Some(other),
            Item::ElseIf { other } => {
                let end = program.branch_end(at);
                let end = end.context("an else-if without its if")?;
                if self.state.place.tried.take() == Some(at) {
                    self.state.place.other = Some(other.unwrap_or(end));
                } else {
                    // The branch before it ran, and this is behind its end.
                    self.jump(end);
                }
            }
            Item::Else => {
                let end = program.branch_end(at);
                self.jump(end.context("an else without its if")?);
            }
            Item::IfTest | Item::WhenTest => {
                let holds = self.value()?.holds();
                let other = self.state.place.other.take();
                let other = other.context("a test without its if")?;
                if holds {
                    self.jump(next);
                } else {
                    let at = match program.item(other) {
                        Ok((Item::Else, body)) => body,
                        _ => other,
                    };
                    self.jump(at);
                    self.state.place.tried = Some(at);
                }
            }
            Item::ForTest => {
                let holds = self.value()?.holds();
                let place = program.loop_at(at);
                let (body, end) = place.context("a loop's test outside of a loop")?;
                self.jump(if holds { body } else { end });
            }
            Item::Switch => self.state.place.switch = Some(at),
            Item::SwitchTest => {
                let value = self.value()?.int();
                let switch = self.state.place.switch.take();
                let cases = program.cases(switch.context("a value without its switch")?)?;
                let target = cases.targets.iter().find(|(case, _)| *case == value);
                let switches = &mut self.state.place.switches;
                // A switch may be left without a break, and come again.
                switches.retain(|end| *end != cases.end);
                switches.push(cases.end);
                self.jump(target.map_or(cases.end, |(_, target)| *target));
            }
            Item::Break => {
                let end = self.state.place.switches.pop();
                self.jump(end.context("a break outside of a switch")?);
            }
            Item::Goto(target) => self.jump(target),
        }
        Ok(None)
    }

    /// Starts a statement.
    fn jump(&mut self, at: usize) {
        let place = &mut self.state.place;
        place.at = at;
        place.stack.clear();
        (place.other, place.switch, place.tried) = (None, None, None);
    }

    fn push(&mut self, slot: Slot) {
        self.state.place.stack.push(slot);
    }

    fn pop(&mut self) -> Result<Slot> {
        let slot = self.state.place.stack.pop();
        slot.context("an operator without its operand")
    }

    fn value(&mut self) -> Result<Value> {
        let slot = self.pop()?;
        Ok(self.read(slot))
    }

    fn read(&self, slot: Slot) -> Value {
        let element = |array: usize, index: i32| self.state.arrays.get(&array)?.get(&index);
        match slot {
            Slot::Value(value) => value,
            Slot::Global(index) => self
                .state
                .globals
                .get(index)
                .copied()
                .unwrap_or(Value::ZERO),
            Slot::Array(array) => element(array, 0).copied().unwrap_or(Value::ZERO),
            Slot::Element(array, index) => element(array, index).copied().unwrap_or(Value::ZERO),
        }
    }

    fn write(&mut self, slot: Slot, value: Value) -> Result<()> {
        let state = &mut self.state;
        let (array, index) = match slot {
            Slot::Value(_) => bail!("a value is assigned to"),
            Slot::Global(index) => {
                ensure!(index < MAX_GLOBALS, "there is no variable {index}");
                if index >= state.globals.len() {
                    state.globals.resize(index + 1, Value::ZERO);
                }
                state.globals[index] = value;
                return Ok(());
            }
            Slot::Array(array) => (array, 0),
            Slot::Element(array, index) => (array, index),
        };
        state.arrays.entry(array).or_default().insert(index, value);
        Ok(())
    }

    /// Takes a function's arguments. `next` is behind the call.
    fn arguments(&mut self, count: Option<usize>, next: usize) -> Result<Vec<Value>> {
        let stack = &self.state.place.stack;
        // `x = f()` has the variable at the bottom, and `f` may take fewer arguments than
        // it has.
        let kept = matches!(stack.first(), Some(slot) if !matches!(slot, Slot::Value(_)))
            && self.program.assigns(next);
        let there = stack.len() - usize::from(kept);
        let count = count.unwrap_or(there).min(there);
        let first = stack.len() - count;
        let slots = self.state.place.stack.split_off(first);
        Ok(slots.into_iter().map(|slot| self.read(slot)).collect())
    }

    fn operate(&mut self, operator: u8) -> Result<()> {
        let result = match operator {
            0..=7 => {
                let value = self.value()?;
                let slot = self.pop()?;
                let value = match operator {
                    0 => value,
                    _ => self.read(slot).combine(operator + 15, value),
                };
                self.write(slot, value)?;
                value
            }
            8..=15 => {
                let (b, a) = (self.value()?, self.value()?);
                let (x, y) = (a.number(), b.number());
                Value::from(match operator {
                    8 => a.equals(b),
                    9 => x < y,
                    10 => x > y,
                    11 => x <= y,
                    12 => x >= y,
                    13 => a.holds() && b.holds(),
                    14 => a.holds() || b.holds(),
                    _ => !a.equals(b),
                })
            }
            16..=22 => {
                let (b, a) = (self.value()?, self.value()?);
                a.combine(operator, b)
            }
            23 => match self.value()? {
                Value::Float(value) => Value::Float(-value),
                value => Value::Int(value.int().wrapping_neg()),
            },
            24 => Value::from(!self.value()?.holds()),
            25 | 26 => {
                let slot = self.pop()?;
                let old = self.read(slot);
                self.write(slot, old.combine(operator - 9, Value::Int(1)))?;
                old
            }
            27 => {
                let index = self.value()?.int();
                let slot = match self.pop()? {
                    Slot::Array(array) => Slot::Element(array, index),
                    _ => bail!("an index on something that is no array"),
                };
                self.push(slot);
                return Ok(());
            }
            _ => bail!("operator {operator}"),
        };
        self.give(result);
        Ok(())
    }
}
