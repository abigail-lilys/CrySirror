// SPDX-License-Identifier: MPL-2.0
//! Script expressions: a token list that is climbed by the precedence each token
//! carries.

use crate::script::Script;
use anyhow::{Context, Result, bail, ensure};

/// Nesting that no compiled expression comes near.
const DEPTH: u32 = 64;

#[derive(Clone, Copy, Debug, PartialEq)]
struct Token {
    /// `None` for a number.
    kind: Option<u8>,
    value: i32,
    precedence: u8,
}

/// Places an expression reads and writes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Place {
    /// `0x28`
    Work,
    /// `0x29`
    Flag,
    /// `0x2D`: a field of the running thread.
    Thread,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Expression {
    Number(i32),
    Place(Place, Box<Self>),
    /// `0x2A`: a word of the data block at a label's address.
    Data(Box<Self>, Box<Self>),
    /// `0x2B`: the address of a label.
    Label(Box<Self>),
    /// `0x2C`: the address of a label of another buffer.
    FarLabel(Box<Self>, Box<Self>),
    /// `0x33`: a random number below its operand.
    Random(Box<Self>),
    Not(Box<Self>),
    Binary(u8, Box<Self>, Box<Self>),
    /// `0x14..=0x1E`: writes to its left side.
    Assign(u8, Box<Self>, Box<Self>),
    /// `0x20` and `0x21`
    Step(i32, Box<Self>),
}

/// Reads an expression and returns it with the offset behind it.
pub fn parse(script: &Script, mut at: usize) -> Result<(Option<Expression>, usize)> {
    let start = at;
    let mut tokens = Vec::new();
    loop {
        let byte = script.u8(at)?;
        if byte == 0 {
            at += 1;
            break;
        }
        if byte & 0x80 == 0 {
            tokens.push(Token {
                kind: Some(byte),
                value: 0,
                precedence: script.u8(at + 1)?,
            });
            at += 2;
            continue;
        }
        let high = i32::from(byte & 0x1F);
        let next = |index: usize| script.u8(at + index).map(i32::from);
        let (value, bits, length) = match byte & 0x60 {
            0x00 => (high, 5, 1),
            0x20 => (high << 8 | next(1)?, 13, 2),
            0x40 => (high << 16 | next(2)? << 8 | next(1)?, 21, 3),
            _ => (script.i32(at + 1)?, 32, 5),
        };
        // Bit 4 of the first byte is the sign, except of a full word.
        let value = if bits < 32 {
            value << (32 - bits) >> (32 - bits)
        } else {
            value
        };
        at += length;
        tokens.push(Token {
            kind: None,
            value,
            precedence: script.u8(at)?,
        });
        at += 1;
    }
    let mut parser = Parser {
        tokens: &tokens,
        next: 0,
    };
    let expression = if tokens.is_empty() {
        None
    } else {
        Some(
            parser
                .sub(0, 0)
                .with_context(|| format!("expression at {start:#x} of script {}", script.id))?,
        )
    };
    Ok((expression, at))
}

struct Parser<'a> {
    tokens: &'a [Token],
    next: usize,
}

impl Parser<'_> {
    fn sub(&mut self, least: u32, depth: u32) -> Result<Expression> {
        ensure!(depth < DEPTH, "nested too deep");
        let mut left = self.term(depth)?;
        while let Some(token) = self.tokens.get(self.next) {
            let precedence = u32::from(token.precedence);
            let Some(kind) = token.kind.filter(|_| precedence >= least) else {
                break;
            };
            match kind {
                0x20 | 0x21 => {
                    self.next += 1;
                    let by = if kind == 0x20 { 1 } else { -1 };
                    left = Expression::Step(by, left.into());
                }
                0x01..=0x0A | 0x0C..=0x11 | 0x14..=0x1E => {
                    self.next += 1;
                    let right = self.sub(precedence + 1, depth + 1)?.into();
                    left = if kind < 0x14 {
                        Expression::Binary(kind, left.into(), right)
                    } else {
                        Expression::Assign(kind, left.into(), right)
                    };
                }
                _ => break,
            }
        }
        Ok(left)
    }

    fn term(&mut self, depth: u32) -> Result<Expression> {
        let token = *self.tokens.get(self.next).context("operand is missing")?;
        self.next += 1;
        let Some(kind) = token.kind else {
            return Ok(Expression::Number(token.value));
        };
        let mut operand = || {
            self.sub(u32::from(token.precedence) + 1, depth + 1)
                .map(Box::new)
        };
        Ok(match kind {
            0x0B => Expression::Not(operand()?),
            0x28 => Expression::Place(Place::Work, operand()?),
            0x29 => Expression::Place(Place::Flag, operand()?),
            0x2A => Expression::Data(operand()?, operand()?),
            0x2B => Expression::Label(operand()?),
            0x2C => Expression::FarLabel(operand()?, operand()?),
            0x2D => Expression::Place(Place::Thread, operand()?),
            0x33 => Expression::Random(operand()?),
            // Some compiled operands start with a stray `=`.
            0x14 => self.term(depth + 1)?,
            _ => bail!("operator {kind:#04x} is not known"),
        })
    }
}

/// The value of a binary operator, also of the one within an assignment.
pub fn binary(kind: u8, left: i32, right: i32) -> i32 {
    match kind {
        0x01 => left.wrapping_mul(right),
        0x02 => left.checked_div(right).unwrap_or(i32::MAX),
        0x03 => left.wrapping_add(right),
        0x04 => left.wrapping_sub(right),
        0x05 => left.checked_rem(right).unwrap_or(i32::MAX),
        0x06 => left.wrapping_shl(right as u32),
        0x07 => left.wrapping_shr(right as u32),
        0x08 => left & right,
        0x09 => left ^ right,
        0x0A => left | right,
        0x0C => i32::from(left == right),
        0x0D => i32::from(left != right),
        0x0E => i32::from(left <= right),
        0x0F => i32::from(left >= right),
        0x10 => i32::from(left < right),
        _ => i32::from(left > right),
    }
}

/// The operator within an assignment; `None` for a plain one.
pub fn compound(kind: u8) -> Option<u8> {
    match kind {
        0x15..=0x1C => Some(kind - 0x14),
        0x1D => Some(0x0A),
        0x1E => Some(0x09),
        _ => None,
    }
}
