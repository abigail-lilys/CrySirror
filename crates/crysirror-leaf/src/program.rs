// SPDX-License-Identifier: MPL-2.0
//! `LSCR` programs (`.bnr`): 32-bit words. Statements are postfix expressions with
//! control words between them; jumps name byte offsets in the file.

use crate::bytes;
use anyhow::{Result, bail, ensure};
use std::collections::BTreeMap;

/// Words that end a branch's header, by the word that starts it.
pub mod control {
    pub const BLOCK: i32 = 0;
    pub const RETURN: i32 = 1;
    pub const IF: i32 = 2;
    pub const ELSE_IF: i32 = 3;
    pub const ELSE: i32 = 4;
    pub const FOR: i32 = 5;
    pub const WHEN: i32 = 6;
    pub const SWITCH: i32 = 7;
    pub const CASE: i32 = 8;
    pub const BREAK: i32 = 10;
    pub const GOTO: i32 = 12;
    pub const IF_TEST: i32 = 13;
    pub const FOR_TEST: i32 = 14;
    pub const WHEN_TEST: i32 = 15;
    pub const SWITCH_TEST: i32 = 16;
}

/// One item of the word stream. Jump targets are word indices.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Item {
    Int(i32),
    Float(f32),
    Global(usize),
    Array(usize),
    Text(u32),
    Call(u16),
    Operator(u8),
    End,
    Block,
    Return,
    If {
        other: Option<usize>,
        end: usize,
    },
    ElseIf {
        other: Option<usize>,
    },
    Else,
    For {
        end: usize,
        body: usize,
    },
    When {
        other: usize,
    },
    /// A switch over the [`Program::cases`] of its own position.
    Switch,
    Case,
    Break,
    Goto(usize),
    IfTest,
    ForTest,
    WhenTest,
    SwitchTest,
}

/// The branches of a switch.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Cases {
    /// Value and target.
    pub targets: Vec<(i32, usize)>,
    /// Where the switch ends, which is also where other values go.
    pub end: usize,
}

#[derive(Clone, Debug)]
pub struct Program {
    pub name: String,
    words: Vec<i32>,
    start: usize,
    /// Word indices of the blocks that `call` can name.
    pub labels: BTreeMap<i32, usize>,
    /// Where the whole branch ends, for each `else` and `else if`.
    ends: BTreeMap<usize, usize>,
    /// Test and step of each loop, with its end and body.
    loops: Vec<Loop>,
}

#[derive(Clone, Copy, Debug)]
struct Loop {
    test: usize,
    step: usize,
    body: usize,
    end: usize,
}

impl Program {
    pub fn parse(name: &str, data: &[u8]) -> Result<Self> {
        ensure!(data.starts_with(b"LSCR"), "{name} is no LSCR program");
        let words: Vec<_> = data
            .chunks_exact(4)
            .map(|word| i32::from_le_bytes([word[0], word[1], word[2], word[3]]))
            .collect();
        let count = bytes::u32(data, 8)? as usize;
        let start = count.checked_mul(2).map(|words| words + 3);
        let start = start.filter(|start| *start <= words.len());
        let Some(start) = start else {
            bail!("the labels of {name} are cut off");
        };
        let mut program = Self {
            name: name.to_owned(),
            words,
            start,
            labels: BTreeMap::new(),
            ends: BTreeMap::new(),
            loops: Vec::new(),
        };
        for pair in program.words[3..start].chunks_exact(2) {
            let target = program.target(pair[1])?;
            program.labels.insert(pair[0], target);
        }
        program.scan()?;
        Ok(program)
    }

    /// Checks every item, and finds where branches end.
    fn scan(&mut self) -> Result<()> {
        let mut heads = Vec::new();
        for (at, item) in self.items() {
            match item? {
                Item::If { other, end } => heads.extend(other.map(|other| (other, end))),
                Item::For { end, body } => {
                    let (test, step) = (self.target(self.word(at + 3)?)?, self.word(at + 4)?);
                    self.loops.push(Loop {
                        test,
                        step: self.target(step)?,
                        body,
                        end,
                    });
                }
                _ => {}
            }
        }
        for (mut other, end) in heads {
            // Each `else if` may lead to the next one.
            while self.ends.insert(other, end).is_none() {
                match self.item(other) {
                    Ok((Item::ElseIf { other: Some(next) }, _)) => other = next,
                    _ => break,
                }
            }
        }
        Ok(())
    }

    /// All items with their word index, up to the first unknown one.
    pub fn items(&self) -> Vec<(usize, Result<Item>)> {
        let mut out = Vec::new();
        let mut at = self.start;
        while !self.is_end(at) {
            match self.item(at) {
                Ok((item, next)) => {
                    out.push((at, Ok(item)));
                    at = next;
                }
                Err(error) => {
                    out.push((at, Err(error)));
                    break;
                }
            }
        }
        out
    }

    pub fn entry(&self) -> usize {
        self.labels.get(&0).copied().unwrap_or(self.start)
    }

    /// The byte offset of a word, as the file and its tools count.
    pub fn offset(at: usize) -> usize {
        at * 4
    }

    pub fn is_end(&self, at: usize) -> bool {
        at >= self.words.len()
    }

    fn word(&self, at: usize) -> Result<i32> {
        match self.words.get(at) {
            Some(word) => Ok(*word),
            None => bail!("{} is cut off", self.name),
        }
    }

    fn target(&self, offset: i32) -> Result<usize> {
        let at = usize::try_from(offset).unwrap_or(1);
        ensure!(
            at.is_multiple_of(4) && (self.start..=self.words.len()).contains(&(at / 4)),
            "{} jumps to {offset:#x}, outside of its code",
            self.name
        );
        Ok(at / 4)
    }

    /// The item at a word index, and where the next one starts.
    pub fn item(&self, at: usize) -> Result<(Item, usize)> {
        let word = |offset: usize| self.word(at + offset);
        let target = |offset: usize| self.target(self.word(at + offset)?);
        let optional = |offset: usize| match self.word(at + offset)? {
            0 => Ok(None),
            offset => self.target(offset).map(Some),
        };
        let unknown = |what: &str| {
            let place = Self::offset(at);
            bail!("{} has an unknown {what} at {place:#x}", self.name)
        };
        let number = |value: i32| usize::try_from(value).unwrap_or(usize::MAX);
        let tag = word(0)?;
        let value = word(1)?;
        Ok(match (tag, value) {
            (1, index) => (Item::Global(number(index)), at + 2),
            (2, index) => (Item::Array(number(index)), at + 2),
            (3, index) => (Item::Text(index as u32), at + 2),
            (4, function @ 0..=0xffff) => (Item::Call(function as u16), at + 2),
            (5, 3) => (Item::Int(word(2)?), at + 3),
            (5, 4) => (Item::Float(f32::from_bits(word(2)? as u32)), at + 3),
            (6, 30) => (Item::End, at + 2),
            (6, operator @ 0..=27) => (Item::Operator(operator as u8), at + 2),
            (0, sub) => match sub {
                control::BLOCK => (Item::Block, at + 2),
                control::RETURN => (Item::Return, at + 2),
                control::IF => {
                    let (other, end) = (optional(2)?, target(3)?);
                    (Item::If { other, end }, at + 4)
                }
                control::ELSE_IF => (
                    Item::ElseIf {
                        other: optional(2)?,
                    },
                    at + 3,
                ),
                control::ELSE => (Item::Else, at + 2),
                control::FOR => {
                    let (end, body) = (target(2)?, target(5)?);
                    (Item::For { end, body }, at + 6)
                }
                control::WHEN => (Item::When { other: target(2)? }, at + 3),
                control::SWITCH => {
                    let count = number(word(2)?);
                    let next = count
                        .checked_mul(2)
                        .and_then(|words| words.checked_add(at + 4));
                    let next = next.filter(|next| *next <= self.words.len());
                    match next {
                        Some(next) => (Item::Switch, next),
                        None => return unknown("switch"),
                    }
                }
                control::CASE => (Item::Case, at + 2),
                control::BREAK => (Item::Break, at + 2),
                control::GOTO => (Item::Goto(target(2)?), at + 3),
                control::IF_TEST => (Item::IfTest, at + 2),
                control::FOR_TEST => (Item::ForTest, at + 2),
                control::WHEN_TEST => (Item::WhenTest, at + 2),
                control::SWITCH_TEST => (Item::SwitchTest, at + 2),
                _ => return unknown(&format!("control word {sub}")),
            },
            (6, _) => return unknown(&format!("operator {value}")),
            _ => return unknown(&format!("word {tag}")),
        })
    }

    /// The branches of the switch at a word index.
    pub fn cases(&self, at: usize) -> Result<Cases> {
        let count = usize::try_from(self.word(at + 2)?)?;
        let targets = (0..count).map(|i| {
            let case = at + 3 + i * 2;
            Ok((self.word(case + 1)?, self.target(self.word(case)?)?))
        });
        Ok(Cases {
            targets: targets.collect::<Result<_>>()?,
            end: self.target(self.word(at + 3 + count * 2)?)?,
        })
    }

    /// Where the branch ends that has this `else` or `else if`.
    pub fn branch_end(&self, at: usize) -> Option<usize> {
        self.ends.get(&at).copied()
    }

    /// Body and end of the loop whose test is at a word index.
    pub fn loop_at(&self, at: usize) -> Option<(usize, usize)> {
        let inside = |l: &&Loop| (l.test..l.step).contains(&at);
        let inner = self.loops.iter().filter(inside).max_by_key(|l| l.test)?;
        Some((inner.body, inner.end))
    }

    /// Whether the statement from here on ends by assigning.
    pub fn assigns(&self, mut at: usize) -> bool {
        let mut last = None;
        while let Ok((item, next)) = self.item(at) {
            if item == Item::End {
                break;
            }
            (last, at) = (Some(item), next);
        }
        matches!(last, Some(Item::Operator(0..=7)))
    }
}
