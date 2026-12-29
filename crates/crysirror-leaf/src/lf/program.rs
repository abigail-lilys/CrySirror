// SPDX-License-Identifier: MPL-2.0
//! Scripts of the older generation (`.sdt`, tagged `LF`): bytecode of a machine with
//! registers, with a table of the blocks that can be called.

use super::functions::{self, Kind};
use crate::bytes::{self, slice};
use anyhow::{Context, Result, bail, ensure};

const BLOCKS: usize = 256;
/// Tag, size and the table of blocks. Places in the code count from here.
const HEAD: usize = 8 + BLOCKS * 4;
pub const REGISTERS: usize = 50;
/// Numbers of functions start here; those below belong to the machine.
pub const FIRST_FUNCTION: u16 = 64;

pub struct Program {
    pub name: String,
    code: Vec<u8>,
    blocks: Vec<Option<usize>>,
}

/// Where a number comes from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    Register(u8),
    Value(i32),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Compare {
    Less,
    LessOrEqual,
    Greater,
    GreaterOrEqual,
    Equal,
    Different,
}

impl Compare {
    fn from_number(number: u8) -> Result<Self> {
        Ok(match number {
            0 => Self::Less,
            1 => Self::LessOrEqual,
            2 => Self::Greater,
            3 => Self::GreaterOrEqual,
            4 => Self::Equal,
            5 => Self::Different,
            _ => bail!("comparison {number}"),
        })
    }

    pub fn holds(self, left: i32, right: i32) -> bool {
        match self {
            Self::Less => left < right,
            Self::LessOrEqual => left <= right,
            Self::Greater => left > right,
            Self::GreaterOrEqual => left >= right,
            Self::Equal => left == right,
            Self::Different => left != right,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Operator {
    Add,
    Subtract,
    Multiply,
    Divide,
    Rest,
    And,
    Or,
    Xor,
}

impl Operator {
    /// Dividing by nothing gives nothing.
    pub fn apply(self, left: i32, right: i32) -> i32 {
        match self {
            Self::Add => left.wrapping_add(right),
            Self::Subtract => left.wrapping_sub(right),
            Self::Multiply => left.wrapping_mul(right),
            Self::Divide if right == 0 => 0,
            Self::Divide => left.wrapping_div(right),
            Self::Rest if right == 0 => 0,
            Self::Rest => left.wrapping_rem(right),
            Self::And => left & right,
            Self::Or => left | right,
            Self::Xor => left ^ right,
        }
    }
}

/// A step of a calculation: numbers go on a pile, and operators take two from it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Term {
    Number(Source),
    Operator(Operator),
}

/// What a function gets.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Argument {
    Number(Source),
    /// A calculation that is written out, with registers as `reg12`.
    Formula(String),
    Text(Vec<u8>),
    /// Takes a result.
    Result(u8),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Step {
    Start,
    End,
    Set(u8, Source),
    Swap(u8, u8),
    Random(u8),
    If {
        left: u8,
        compare: Compare,
        right: Source,
        then: usize,
        /// The next step if there is no place for it.
        otherwise: Option<usize>,
    },
    /// Counts a register down and jumps while something is left.
    Loop(u8, usize),
    Go(usize),
    Add(u8, i32),
    Not(u8),
    Negate(u8),
    Change(u8, Operator, Source),
    Calculate(u8, Vec<Term>),
    SaveAll,
    RestoreAll,
    Call(u8),
    Return,
    /// Frames, of which there are sixty in a second.
    Frames(u16),
    Milliseconds(u16),
    /// Lets the screen catch up.
    Yield,
    Load(Vec<u8>),
    Function(u16, Vec<Argument>),
}

/// Reads one step after the other.
struct Reader<'a> {
    code: &'a [u8],
    at: usize,
}

impl Reader<'_> {
    fn take(&mut self, length: usize) -> Result<&[u8]> {
        let part = slice(self.code, self.at, length)?;
        self.at += length;
        Ok(part)
    }

    fn byte(&mut self) -> Result<u8> {
        Ok(self.take(1)?[0])
    }

    fn short(&mut self) -> Result<u16> {
        bytes::u16(self.take(2)?, 0)
    }

    fn word(&mut self) -> Result<i32> {
        Ok(bytes::u32(self.take(4)?, 0)? as i32)
    }

    fn register(&mut self) -> Result<u8> {
        let register = self.byte()?;
        ensure!(usize::from(register) < REGISTERS, "register {register}");
        Ok(register)
    }

    /// Half of the steps with two forms take a register, the other half a value.
    fn source(&mut self, value: bool) -> Result<Source> {
        Ok(match value {
            true => Source::Value(self.word()?),
            false => Source::Register(self.register()?),
        })
    }

    fn place(&mut self) -> Result<usize> {
        let place = self.word()? as usize;
        ensure!(place < self.code.len(), "a jump to {place:#x}");
        Ok(place)
    }

    fn text(&mut self, length: usize) -> Result<Vec<u8>> {
        let text = self.take(length)?;
        let end = text.iter().position(|byte| *byte == 0);
        Ok(text[..end.unwrap_or(length)].to_vec())
    }

    fn argument(&mut self, kind: Kind) -> Result<Argument> {
        Ok(match kind {
            Kind::Number => match self.byte()? {
                0 => {
                    let register = self.word()?;
                    let known = (0..REGISTERS as i32).contains(&register);
                    ensure!(known, "register {register}");
                    Argument::Number(Source::Register(register as u8))
                }
                1 => Argument::Number(Source::Value(self.word()?)),
                2 => {
                    let length = self.byte()?.into();
                    let text = self.text(length)?;
                    Argument::Formula(String::from_utf8_lossy(&text).into_owned())
                }
                other => bail!("an argument of kind {other}"),
            },
            Kind::Text => {
                let length = self.byte()?.into();
                Argument::Text(self.text(length)?)
            }
            Kind::LongText => {
                let length = self.short()?.into();
                Argument::Text(self.text(length)?)
            }
            Kind::Result => Argument::Result(self.register()?),
            Kind::Flag => Argument::Number(Source::Value(self.byte()?.into())),
            Kind::Count => Argument::Number(Source::Value(self.short()?.into())),
        })
    }

    fn step(&mut self) -> Result<Step> {
        use Operator::*;
        let number = self.short()?;
        if number >= FIRST_FUNCTION {
            let function = functions::by_number(number);
            let function = function.with_context(|| format!("function {number}"))?;
            let arguments = function.kinds.iter().map(|kind| self.argument(*kind));
            let arguments: Result<Vec<_>> = arguments.collect();
            let arguments = arguments.with_context(|| function.name)?;
            return Ok(Step::Function(number, arguments));
        }
        // Every second one of these takes a value.
        let value = |first: u16| (number - first) % 2 == 1;
        Ok(match number {
            0 => Step::Start,
            1 => Step::End,
            2 | 3 => Step::Set(self.register()?, self.source(value(2))?),
            4 => Step::Swap(self.register()?, self.register()?),
            5 => Step::Random(self.register()?),
            6..=9 => Step::If {
                left: self.register()?,
                compare: Compare::from_number(self.byte()?)?,
                right: self.source(value(6))?,
                then: self.place()?,
                otherwise: match number {
                    8.. => Some(self.place()?),
                    _ => None,
                },
            },
            10 => Step::Loop(self.register()?, self.place()?),
            11 => Step::Go(self.place()?),
            12 => Step::Add(self.register()?, 1),
            13 => Step::Add(self.register()?, -1),
            14 => Step::Not(self.register()?),
            15 => Step::Negate(self.register()?),
            16..=31 => {
                let all = [Add, Subtract, Multiply, Divide, Rest, And, Or, Xor];
                let operator = all[usize::from(number - 16) / 2];
                Step::Change(self.register()?, operator, self.source(value(16))?)
            }
            32 => {
                let register = self.register()?;
                let end = usize::from(self.short()?) + self.at;
                let mut terms = Vec::new();
                while self.at < end {
                    terms.push(match self.byte()? {
                        0 => Term::Number(self.source(true)?),
                        1 => Term::Number(self.source(false)?),
                        2 => {
                            let all = [Add, Subtract, Multiply, Divide, Rest];
                            let number = self.byte()?;
                            let operator = number.checked_sub(6).map(usize::from);
                            let operator = operator.and_then(|number| all.get(number));
                            Term::Operator(*operator.with_context(|| format!("operator {number}"))?)
                        }
                        other => bail!("a calculation with {other}"),
                    });
                }
                ensure!(self.at == end, "a calculation is cut off");
                Step::Calculate(register, terms)
            }
            33 => Step::SaveAll,
            34 => Step::RestoreAll,
            35 => Step::Call(self.byte()?),
            36 => Step::Return,
            37 => Step::Frames(self.short()?),
            38 => Step::Milliseconds(self.short()?),
            39 => Step::Yield,
            40 => {
                let length = self.byte()?.into();
                Step::Load(self.text(length)?)
            }
            _ => bail!("instruction {number}"),
        })
    }
}

impl Program {
    /// Whether this is such a script at all.
    pub fn known(data: &[u8]) -> bool {
        data.starts_with(b"L\0F\0") && data.len() > HEAD
    }

    pub fn parse(name: &str, data: &[u8]) -> Result<Self> {
        ensure!(Self::known(data), "{name} is no script of this engine");
        let code = data[HEAD..].to_vec();
        let mut blocks = Vec::with_capacity(BLOCKS);
        for index in 0..BLOCKS {
            // Places count from 1, since 0 is for a block that is not there.
            let place = (bytes::u32(data, 8 + index * 4)? as usize).checked_sub(1);
            let sound = place.is_none_or(|place| place < code.len());
            ensure!(sound, "block {index} of {name} lies outside of it");
            blocks.push(place);
        }
        Ok(Self {
            name: name.to_owned(),
            code,
            blocks,
        })
    }

    pub fn block(&self, index: u8) -> Option<usize> {
        self.blocks[usize::from(index)]
    }

    /// All steps in the order of the file. The first broken one is the last.
    pub fn steps(&self) -> impl Iterator<Item = Result<Step>> {
        let mut at = Some(0);
        std::iter::from_fn(move || {
            // Files may be filled up with zeros.
            let rest = &self.code[at?..];
            if rest.iter().all(|byte| *byte == 0) {
                return None;
            }
            let step = self.step(at?);
            at = step.as_ref().ok().map(|(_, next)| *next);
            Some(step.map(|(step, _)| step))
        })
    }

    /// The step at a place, and where the next one is.
    pub fn step(&self, at: usize) -> Result<(Step, usize)> {
        let mut reader = Reader {
            code: &self.code,
            at,
        };
        let step = reader.step();
        let step = step.with_context(|| format!("{} at {at:#x}", self.name))?;
        Ok((step, reader.at))
    }
}
