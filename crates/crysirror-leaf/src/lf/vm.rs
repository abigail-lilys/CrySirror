// SPDX-License-Identifier: MPL-2.0
//! The machine that runs scripts of the older generation.

use super::program::{Argument, Operator, Program, REGISTERS, Source, Step, Term};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};

/// Entries of the original's stack.
const STACK: usize = 512;
/// Steps in a frame, so that a loop that waits for something cannot hang the player.
const MOST: usize = 200_000;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Machine {
    pub script: String,
    pub at: usize,
    pub registers: Vec<i32>,
    pub(super) stack: Vec<i32>,
    // The PC at a native wait points to the call, while our interpreter
    // has already advanced to its successor.
    #[serde(default)]
    pub(super) call_at: Option<usize>,
    #[serde(default)]
    pub(super) blocks: Option<[i32; 2]>,
    pub random: u64,
}

/// What a script asks for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Event {
    /// A function with its number, and where it is.
    Call(u16, Vec<Argument>, usize),
    /// So many frames.
    Frames(u64),
    /// Goes on in another script.
    Load(Vec<u8>),
    End,
}

impl Machine {
    /// At the start of a script, with the registers as they were.
    pub fn new(program: &Program, random: u64) -> Result<Self> {
        let at = program.block(0);
        Ok(Self {
            script: program.name.clone(),
            at: at.with_context(|| format!("{} has no first block", program.name))?,
            registers: vec![0; REGISTERS],
            stack: Vec::new(),
            blocks: Some([0, -1]),
            call_at: None,
            random,
        })
    }

    /// Where another program left it.
    pub fn at(
        program: &Program,
        at: usize,
        registers: Vec<i32>,
        stack: Vec<i32>,
        random: u64,
    ) -> Result<Self> {
        let machine = Self {
            script: program.name.clone(),
            at,
            registers,
            stack,
            blocks: None,
            call_at: None,
            random,
        };
        ensure!(machine.sound(), "a machine of another kind");
        program.step(at).context("the place in the script")?;
        Ok(machine)
    }

    pub fn position(&self) -> String {
        format!("{} at {:#x}", self.script, self.at)
    }

    /// Whether a restored machine fits its script.
    pub fn sound(&self) -> bool {
        self.registers.len() == REGISTERS && self.stack.len() <= STACK
    }

    pub fn number(&self, source: Source) -> i32 {
        match source {
            Source::Register(register) => self.registers[usize::from(register)],
            Source::Value(value) => value,
        }
    }

    pub fn set(&mut self, register: u8, value: i32) {
        self.registers[usize::from(register)] = value;
    }

    pub fn next_random(&mut self) -> u64 {
        self.random = (self.random)
            .wrapping_mul(0x5851_f42d_4c95_7f2d)
            .wrapping_add(0x1405_7b7e_f767_814f);
        self.random >> 33
    }

    fn push(&mut self, value: i32) -> Result<()> {
        ensure!(self.stack.len() < STACK, "the stack is full");
        self.stack.push(value);
        Ok(())
    }

    fn pop(&mut self) -> Result<i32> {
        self.stack.pop().context("the stack is empty")
    }

    /// Runs until something is asked for.
    pub fn run(&mut self, program: &Program) -> Result<Event> {
        for _ in 0..MOST {
            self.call_at = None;
            let place = self.at;
            let (step, next) = program.step(place)?;
            self.at = next;
            let event = self.step(program, step, next, place);
            if let Some(event) = event.with_context(|| format!("{} at {place:#x}", self.script))? {
                return Ok(event);
            }
        }
        Ok(Event::Frames(1))
    }

    fn step(
        &mut self,
        program: &Program,
        step: Step,
        next: usize,
        place: usize,
    ) -> Result<Option<Event>> {
        let change = |machine: &mut Self, register: u8, by: &dyn Fn(i32) -> i32| {
            let value = &mut machine.registers[usize::from(register)];
            *value = by(*value);
        };
        match step {
            Step::Start => {}
            Step::End => {
                self.at = place;
                return Ok(Some(Event::End));
            }
            Step::Set(register, source) => self.set(register, self.number(source)),
            Step::Swap(one, other) => self.registers.swap(one.into(), other.into()),
            Step::Random(register) => {
                let value = self.next_random() % 0x7fff;
                self.set(register, value as i32);
            }
            Step::If {
                left,
                compare,
                right,
                then,
                otherwise,
            } => {
                let left = self.registers[usize::from(left)];
                self.at = match compare.holds(left, self.number(right)) {
                    true => then,
                    false => otherwise.unwrap_or(next),
                };
            }
            Step::Loop(register, start) => {
                let left = self.registers[usize::from(register)];
                if left > 0 {
                    self.set(register, left - 1);
                    self.at = start;
                }
            }
            Step::Go(to) => self.at = to,
            Step::Add(register, value) => change(self, register, &|old| old.wrapping_add(value)),
            Step::Not(register) => change(self, register, &|old| !old),
            Step::Negate(register) => change(self, register, &i32::wrapping_neg),
            Step::Change(register, operator, source) => {
                let right = self.number(source);
                change(self, register, &|old| operator.apply(old, right));
            }
            Step::Calculate(register, terms) => {
                let value = self.calculate(&terms)?;
                self.set(register, value);
            }
            Step::SaveAll => {
                for index in 0..REGISTERS {
                    self.push(self.registers[index])?;
                }
            }
            Step::RestoreAll => {
                for index in (0..REGISTERS).rev() {
                    self.registers[index] = self.pop()?;
                }
            }
            Step::Call(block) => {
                self.push(next as i32)?;
                if let Some([current, _]) = self.blocks {
                    self.blocks = Some([block.into(), current]);
                }
                let to = program.block(block);
                self.at = to.with_context(|| format!("there is no block {block}"))?;
            }
            Step::Return => {
                self.at = self.pop()? as usize;
                if let Some([_, previous]) = self.blocks {
                    self.blocks = Some([previous, previous]);
                }
            }
            Step::Frames(frames) => return Ok(Some(Event::Frames(frames.into()))),
            Step::Milliseconds(time) => {
                let frames = (u64::from(time) * 60).div_ceil(1000);
                return Ok(Some(Event::Frames(frames)));
            }
            Step::Yield => return Ok(Some(Event::Frames(1))),
            Step::Load(name) => return Ok(Some(Event::Load(name))),
            Step::Function(number, arguments) => {
                self.call_at = Some(place);
                return Ok(Some(Event::Call(number, arguments, place)));
            }
        }
        Ok(None)
    }

    fn calculate(&self, terms: &[Term]) -> Result<i32> {
        let mut pile = Vec::new();
        for term in terms {
            let value = match term {
                Term::Number(source) => self.number(*source),
                Term::Operator(operator) => {
                    let (right, left) = (pile.pop(), pile.pop());
                    let both = left.zip(right).context("a calculation without numbers")?;
                    operator.apply(both.0, both.1)
                }
            };
            pile.push(value);
        }
        pile.pop().context("a calculation without a result")
    }

    /// Works out a calculation that is written as text.
    pub fn formula(&self, text: &str) -> Result<i32> {
        let mut formula = Formula {
            rest: text.trim(),
            machine: self,
        };
        let value = formula.sum(0);
        let value = value.with_context(|| format!("the calculation {text:?}"))?;
        ensure!(formula.rest.is_empty(), "the calculation {text:?}");
        Ok(value)
    }
}

struct Formula<'a> {
    rest: &'a str,
    machine: &'a Machine,
}

impl Formula<'_> {
    fn eat(&mut self, sign: char) -> bool {
        let rest = self.rest.strip_prefix(sign);
        self.rest = rest.unwrap_or(self.rest).trim_start();
        rest.is_some()
    }

    fn sum(&mut self, depth: usize) -> Result<i32> {
        ensure!(depth < 64, "too many brackets");
        let mut value = self.product(depth)?;
        loop {
            let operator = match self.rest.chars().next() {
                Some('+') => Operator::Add,
                Some('-') => Operator::Subtract,
                _ => return Ok(value),
            };
            self.rest = self.rest[1..].trim_start();
            value = operator.apply(value, self.product(depth)?);
        }
    }

    fn product(&mut self, depth: usize) -> Result<i32> {
        let mut value = self.single(depth)?;
        loop {
            let operator = match self.rest.chars().next() {
                Some('*') => Operator::Multiply,
                Some('/') => Operator::Divide,
                Some('%') => Operator::Rest,
                _ => return Ok(value),
            };
            self.rest = self.rest[1..].trim_start();
            value = operator.apply(value, self.single(depth)?);
        }
    }

    fn single(&mut self, depth: usize) -> Result<i32> {
        if self.eat('(') {
            let value = self.sum(depth + 1)?;
            ensure!(self.eat(')'), "a bracket is missing");
            return Ok(value);
        }
        let negative = self.eat('-');
        let register = self
            .rest
            .get(..3)
            .is_some_and(|word| word.eq_ignore_ascii_case("reg"));
        let digits = &self.rest[if register { 3 } else { 0 }..];
        let end = digits.find(|sign: char| !sign.is_ascii_digit());
        let (number, rest) = digits.split_at(end.unwrap_or(digits.len()));
        let mut value: i32 = number.parse().context("a number is missing")?;
        if register {
            let registers = &self.machine.registers;
            let place = registers.get(value as usize);
            value = *place.with_context(|| format!("register {value}"))?;
        }
        self.rest = rest.trim_start();
        Ok(if negative {
            value.wrapping_neg()
        } else {
            value
        })
    }
}
