// SPDX-License-Identifier: MPL-2.0
//! Expressions in scenario bytecode.
//!
//! A list of items ends with a zero byte. An item with bit 7 set is a constant whose
//! bits 5-6 give the number of further bytes (3 means a 32-bit value) and whose bit
//! 4 is the sign. Anything else is an operator. Both are followed by a precedence
//! byte; higher operators bind first. One item may store to a cell instead.
//!
//! *Ever17*'s program confirms every operator (`0x4018a0` reads the items, `0x401d60`
//! applies them): `28` variables, `29` flags, `2d` variables of the running thread,
//! `2a(a, b)` the 32 bits at address `a + b`, `2e(a, b)` those at `a + 4 * b` (a thread
//! handle and its variable, or a table and its index), `2b`/`2c` script blocks, `0b`
//! bitwise not and `33` a random number. Division by zero gives `0x7fffffff`. `2f` is the
//! buttons pressed in this tick, `30` the buttons held, `31` the pointer as
//! `x + (y << 16)` and `32` zero. Every store also leaves its value in thread variable 7.

use crate::bytes::Cursor;
use anyhow::{Context, Result, bail, ensure};
use std::fmt::{self, Display, Formatter};

const MAX_ITEMS: usize = 256;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Node {
    Const(i32),
    Op(u8, Vec<Node>),
}

/// What an address belongs to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Space {
    Variable,
    /// One bit each.
    Flag,
    Thread,
    /// What an address stands for: below zero a thread, whose variables the second
    /// operand counts, else data of a script.
    Remote(i32),
    /// Like Remote, with the second operand counting bytes (0x2a).
    ByteOffset(i32),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Store {
    pub space: Space,
    /// The base of a remote or byte-offset store.
    pub remote: Option<Node>,
    pub address: Node,
    pub op: u8,
    /// Absent for increment and decrement.
    pub value: Option<Node>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Expr {
    Values(Vec<Node>),
    Store(Box<Store>),
}

/// Operators show as their code, since not all have a known meaning.
impl Display for Node {
    fn fmt(&self, f: &mut Formatter) -> fmt::Result {
        match self {
            Self::Const(value) => write!(f, "{value}"),
            Self::Op(op, args) => {
                write!(f, "{op:02x}(")?;
                list(f, args)?;
                write!(f, ")")
            }
        }
    }
}

impl Display for Expr {
    fn fmt(&self, f: &mut Formatter) -> fmt::Result {
        match self {
            Self::Values(nodes) => {
                write!(f, "[")?;
                list(f, nodes)?;
                write!(f, "]")
            }
            Self::Store(store) => {
                let op = store.op;
                match &store.remote {
                    Some(remote) => {
                        let mode = if matches!(store.space, Space::ByteOffset(_)) {
                            "2a"
                        } else {
                            "2e"
                        };
                        write!(f, "[{mode}({remote}, {}) {op:02x}", store.address)?
                    }
                    None => write!(f, "[{:?} {} {op:02x}", store.space, store.address)?,
                }
                if let Some(value) = &store.value {
                    write!(f, " {value}")?;
                }
                write!(f, "]")
            }
        }
    }
}

fn list(f: &mut Formatter, nodes: &[Node]) -> fmt::Result {
    for (i, node) in nodes.iter().enumerate() {
        write!(f, "{}{node}", if i > 0 { ", " } else { "" })?;
    }
    Ok(())
}

/// What expressions read and write.
pub trait Memory {
    fn load(&mut self, space: Space, address: i32) -> Result<i32>;
    fn store(&mut self, space: Space, address: i32, value: i32) -> Result<()>;
    /// The address of a block in the script of a slot, or in the running one.
    fn block(&mut self, slot: Option<i32>, index: i32) -> Result<i32>;
    /// The number at an address made from [`Memory::block`].
    fn number(&mut self, address: i32) -> Result<i32>;
    /// A number below `limit`.
    fn random(&mut self, limit: i32) -> Result<i32>;
    /// Operators `2f` to `32`: buttons pressed, buttons held, the pointer, zero.
    fn input(&mut self, op: u8) -> Result<i32>;
    /// The value of the last store, which the original keeps in thread variable 7.
    fn stored(&mut self, value: i32) -> Result<()>;
}

fn space(op: u8) -> Option<Space> {
    match op {
        0x28 => Some(Space::Variable),
        0x29 => Some(Space::Flag),
        0x2d => Some(Space::Thread),
        0x2a => Some(Space::ByteOffset(0)),
        0x2e => Some(Space::Remote(0)),
        _ => None,
    }
}

struct Item {
    node: Node,
    precedence: u8,
    /// Operands before and after an operator that is not applied yet.
    open: Option<(usize, usize)>,
}

fn operands(op: u8) -> (usize, usize) {
    match op {
        0x01..=0x0a | 0x0c..=0x11 => (1, 1),
        0x0b | 0x28 | 0x29 | 0x2b | 0x2d | 0x33 => (0, 1),
        0x2a | 0x2c | 0x2e => (0, 2),
        _ => (0, 0),
    }
}

fn is_store(op: u8) -> bool {
    matches!(op, 0x14..=0x21)
}

fn constant(first: u8, input: &mut Cursor) -> Result<i32> {
    let high = u32::from(first & 0x1f);
    let (value, bits) = match (first >> 5) & 3 {
        0 => (high, 5),
        1 => (high << 8 | u32::from(input.u8()?), 13),
        2 => (high << 16 | u32::from(input.u16()?), 21),
        _ => return Ok(input.u32()? as i32),
    };
    // Sign-extend.
    Ok(((value << (32 - bits)) as i32) >> (32 - bits))
}

fn fold(mut items: Vec<Item>) -> Result<Vec<Node>> {
    loop {
        let open = items
            .iter()
            .enumerate()
            .filter(|(_, item)| item.open.is_some());
        let Some(highest) = open.map(|(_, item)| item.precedence).max() else {
            break;
        };
        let first = items
            .iter()
            .position(|item| item.open.is_some() && item.precedence == highest);
        let mut at = first.context("KID expression operator")?;
        // An operand that is itself a prefix operator comes first.
        while items
            .get(at + 1)
            .is_some_and(|item| item.open.is_some_and(|(before, _)| before == 0))
        {
            at += 1;
        }
        let (before, after) = items[at].open.take().context("KID expression operator")?;
        ensure!(
            at >= before && at + after < items.len(),
            "KID expression lacks an operand"
        );
        let mut args: Vec<Node> = items
            .drain(at + 1..=at + after)
            .map(|item| item.node)
            .collect();
        args.splice(0..0, items.drain(at - before..at).map(|item| item.node));
        let Node::Op(_, slot) = &mut items[at - before].node else {
            bail!("KID expression operator")
        };
        *slot = args;
    }
    Ok(items.into_iter().map(|item| item.node).collect())
}

impl Expr {
    pub fn parse(input: &mut Cursor) -> Result<Self> {
        let mut items = Vec::new();
        loop {
            let code = input.u8()?;
            if code == 0 {
                break;
            }
            ensure!(items.len() < MAX_ITEMS, "KID expression is too long");
            let (node, open) = if code & 0x80 != 0 {
                (Node::Const(constant(code, input)?), None)
            } else {
                let operands = operands(code);
                (
                    Node::Op(code, Vec::new()),
                    (operands != (0, 0)).then_some(operands),
                )
            };
            items.push(Item {
                node,
                precedence: input.u8()?,
                open,
            });
        }
        let is_store = |item: &Item| matches!(item.node, Node::Op(op, _) if is_store(op));
        let Some(at) = items.iter().position(is_store) else {
            return Ok(Self::Values(fold(items)?));
        };
        let value = items.split_off(at + 1);
        let Some(Item {
            node: Node::Op(op, _),
            ..
        }) = items.pop()
        else {
            bail!("KID store")
        };
        ensure!(!value.iter().any(is_store), "KID expression stores twice");
        let target = match items.first() {
            Some(Item {
                node: Node::Op(op, _),
                ..
            }) => space(*op),
            _ => None,
        };
        let space = target.context("KID store has no target")?;
        items.remove(0);
        let mut target = fold(items)?;
        let remote = match space {
            Space::ByteOffset(_) | Space::Remote(_) if target.len() == 2 => Some(target.remove(0)),
            Space::ByteOffset(_) | Space::Remote(_) => {
                bail!("KID store has {} operands", target.len())
            }
            _ => None,
        };
        let single = |mut nodes: Vec<Node>| -> Result<Node> {
            ensure!(nodes.len() == 1, "KID store has {} operands", nodes.len());
            nodes.pop().context("KID store operand")
        };
        let address = single(target)?;
        let value = if matches!(op, 0x20 | 0x21) {
            None
        } else {
            Some(single(fold(value)?)?)
        };
        Ok(Self::Store(Box::new(Store {
            space,
            remote,
            address,
            op,
            value,
        })))
    }

    /// Computes the values; a store yields none.
    pub fn run(&self, memory: &mut dyn Memory) -> Result<Vec<i32>> {
        match self {
            Self::Values(nodes) => nodes.iter().map(|node| node.value(memory)).collect(),
            Self::Store(store) => {
                let space = match &store.remote {
                    Some(remote) if matches!(store.space, Space::ByteOffset(_)) => {
                        Space::ByteOffset(remote.value(memory)?)
                    }
                    Some(remote) => Space::Remote(remote.value(memory)?),
                    None => store.space,
                };
                let address = store.address.value(memory)?;
                // A plain assignment may be the first use of a cell.
                let old = match store.op {
                    0x14 => 0,
                    _ => memory.load(space, address)?,
                };
                let value = store
                    .value
                    .as_ref()
                    .map_or(Ok(1), |node| node.value(memory))?;
                let new = match store.op {
                    0x14 => value,
                    0x15..=0x1c => binary(store.op - 0x14, old, value)?,
                    0x1d => old | value,
                    0x1e => old ^ value,
                    // `0x401d60` has no case for it and stores the old value.
                    0x1f => old,
                    0x20 => old.wrapping_add(1),
                    0x21 => old.wrapping_sub(1),
                    op => bail!("KID store operator {op:#04x} is unknown"),
                };
                memory.store(space, address, new)?;
                memory.stored(new)?;
                Ok(Vec::new())
            }
        }
    }

    /// The only value.
    pub fn one(&self, memory: &mut dyn Memory) -> Result<i32> {
        let values = self.run(memory)?;
        ensure!(
            values.len() == 1,
            "KID expression has {} values, expected one",
            values.len()
        );
        Ok(values[0])
    }
}

fn binary(op: u8, a: i32, b: i32) -> Result<i32> {
    Ok(match op {
        0x01 => a.wrapping_mul(b),
        0x02 if b == 0 => i32::MAX,
        0x02 => a.wrapping_div(b),
        0x03 => a.wrapping_add(b),
        0x04 => a.wrapping_sub(b),
        0x05 if b == 0 => i32::MAX,
        0x05 => a.wrapping_rem(b),
        0x06 => a.wrapping_shl(b as u32),
        0x07 => a.wrapping_shr(b as u32),
        0x08 => a & b,
        0x09 => a ^ b,
        0x0a => a | b,
        0x0c => i32::from(a == b),
        0x0d => i32::from(a != b),
        0x0e => i32::from(a <= b),
        0x0f => i32::from(a >= b),
        0x10 => i32::from(a < b),
        0x11 => i32::from(a > b),
        _ => bail!("KID operator {op:#04x} is unknown"),
    })
}

impl Node {
    fn value(&self, memory: &mut dyn Memory) -> Result<i32> {
        let (op, args) = match self {
            Self::Const(value) => return Ok(*value),
            Self::Op(op, args) => (*op, args),
        };
        let args = args
            .iter()
            .map(|node| node.value(memory))
            .collect::<Result<Vec<_>>>()?;
        match (op, args.as_slice()) {
            (0x33, [limit]) => memory.random(*limit),
            (0x0b, [value]) => Ok(!value),
            (0x2b, [index]) => memory.block(None, *index),
            (0x2c, [slot, index]) => memory.block(Some(*slot), *index),
            (0x2a, [base, offset]) => memory.load(Space::ByteOffset(*base), *offset),
            (0x2e, [remote, index]) => memory.load(Space::Remote(*remote), *index),
            (0x2f..=0x32, []) => memory.input(op),
            (_, [a, b]) => binary(op, *a, *b),
            (_, [address]) => {
                let space =
                    space(op).with_context(|| format!("KID operator {op:#04x} is unknown"))?;
                memory.load(space, *address)
            }
            _ => bail!("KID operator {op:#04x} is unknown"),
        }
    }
}
