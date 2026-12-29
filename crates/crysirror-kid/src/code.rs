// SPDX-License-Identifier: MPL-2.0
//! Decodes scenario instructions and conversation tokens by a [`Profile`]'s tables.

use crate::{
    bytes::Cursor,
    expr::Expr,
    profile::{Op, Profile, TokenKind},
    scr::Script,
    text::{self, Encoding},
};
use anyhow::{Context, Result, bail, ensure};
use std::{
    collections::{BTreeMap, BTreeSet},
    fmt::{self, Display, Formatter, Write},
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Arg {
    Number(u16),
    Long(i32),
    Expr(Expr),
    Block(u16),
    Data(u16),
    /// Index in the script's file name table and the image attribute word the
    /// program keeps beside it (`dword_45A0A4` in *Ever17*, `0x41e170`).
    File(u16, u32),
    Name(String),
    /// Index in the script's file name table.
    NameRef(u16),
    Raw(Vec<u8>),
}

impl Display for Arg {
    fn fmt(&self, f: &mut Formatter) -> fmt::Result {
        match self {
            Self::Number(value) => write!(f, "{value}"),
            Self::Long(value) => write!(f, "{value}"),
            Self::Expr(expr) => write!(f, "{expr}"),
            Self::Block(block) => write!(f, "block {block}"),
            Self::Data(block) => write!(f, "data {block}"),
            Self::File(file, _) => write!(f, "file {file}"),
            Self::Name(name) => write!(f, "{name:?}"),
            Self::NameRef(index) => write!(f, "name {index}"),
            Self::Raw(raw) => write!(f, "{raw:02x?}"),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Instruction {
    /// Group and operation; `0xfd00` through `0xff00` have no operation byte.
    pub code: u16,
    pub op: Option<Op>,
    pub args: Vec<Arg>,
    /// Never continues with the next instruction.
    pub ends: bool,
}

fn name(input: &mut Cursor) -> Result<String> {
    let raw = input.string()?;
    ensure!(
        raw.iter().all(|b| (0x20..0x7f).contains(b)),
        "invalid KID name {raw:02x?}"
    );
    Ok(String::from_utf8(raw.to_vec())?)
}

/// Decodes one instruction; the cursor moves behind it.
pub fn instruction(profile: &Profile, input: &mut Cursor) -> Result<Instruction> {
    instruction_in(profile, input, false)
}

/// [`instruction`], reading [`Profile::program`] first when the machine runs the
/// program's own first script.
pub fn instruction_in(profile: &Profile, input: &mut Cursor, program: bool) -> Result<Instruction> {
    let group = input.u8()?;
    let code = u16::from(group) << 8
        | if group >= 0xfd {
            0
        } else {
            u16::from(input.u8()?)
        };
    let (layout, op) = profile
        .instruction_in(code, program)
        .with_context(|| format!("KID instruction {code:04x} is unknown for {}", profile.name))?;
    let mut args = Vec::new();
    let mut ends = false;
    for kind in layout.bytes() {
        args.push(match kind {
            b'b' => Arg::Number(input.u8()?.into()),
            b'w' => Arg::Number(input.u16()?),
            b'l' => Arg::Long(input.u32()? as i32),
            b'a' => Arg::Expr(Expr::parse(input)?),
            b'e' => Arg::Block(input.u16()?),
            b'd' => Arg::Data(input.u16()?),
            b'f' => {
                let attributes = input.u32()?;
                Arg::File(input.u16()?, attributes)
            }
            // A selector byte; selectors 0 and 2 carry one expression (`0x423a10`).
            b'c' => {
                let selector = input.u8()?;
                args.push(Arg::Number(selector.into()));
                if matches!(selector, 0 | 2) {
                    args.push(Arg::Expr(Expr::parse(input)?));
                }
                continue;
            }
            b's' => Arg::Name(name(input)?),
            b'n' => Arg::NameRef(input.u16()?),
            b'z' => {
                ensure!(
                    input.u8()? == 0,
                    "KID instruction {code:04x} has a non-zero padding byte"
                );
                continue;
            }
            b'.' => {
                ends = true;
                continue;
            }
            count => Arg::Raw(input.take(usize::from(count - b'0'))?.to_vec()),
        });
    }
    Ok(Instruction {
        code,
        op,
        args,
        ends,
    })
}

/// Conversation bytecode.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Token {
    Text(Vec<u8>),
    NewLine,
    /// Waits for the reader.
    Wait,
    /// Ends the page.
    Page,
    /// Ticks to wait inside a page.
    Pause(Expr),
    /// Starts a new text section.
    Section,
    /// The rest of the page has large letters.
    Large,
    /// Whether the next option is offered.
    Condition(Expr),
    Voice(String),
    /// Starts a choice with an id.
    Choice(u16),
    /// Games that number their options start a choice with the first one.
    Option {
        text: Vec<u8>,
        shown_if: Option<Expr>,
        number: Option<u8>,
    },
    /// A control interpreted by the edition-specific conversation handler.
    Other(u8, Vec<Arg>),
}

fn is_text(byte: u8) -> bool {
    byte >= 0x20
}

fn raw_text(input: &mut Cursor) -> Vec<u8> {
    let mut out = Vec::new();
    while let Some(byte) = input.peek().filter(|byte| is_text(*byte)) {
        out.push(byte);
        input.at += 1;
    }
    out
}

pub fn token(profile: &Profile, input: &mut Cursor) -> Result<Token> {
    let first = input.peek().context("KID conversation ended")?;
    if is_text(first) {
        return Ok(Token::Text(raw_text(input)));
    }
    input.at += 1;
    let kind = profile
        .token(first)
        .with_context(|| format!("KID token {first:#04x} is unknown for {}", profile.name))?;
    Ok(match kind {
        TokenKind::Other(layout) => {
            let mut args = Vec::new();
            for kind in layout.bytes() {
                args.push(match kind {
                    b'a' => Arg::Expr(Expr::parse(input)?),
                    _ => Arg::Number(input.u8()?.into()),
                });
            }
            Token::Other(first, args)
        }
        TokenKind::NewLine => Token::NewLine,
        TokenKind::Wait => Token::Wait,
        TokenKind::Page => Token::Page,
        TokenKind::Pause => Token::Pause(Expr::parse(input)?),
        TokenKind::Section => Token::Section,
        TokenKind::Condition => Token::Condition(Expr::parse(input)?),
        TokenKind::Voice => Token::Voice(name(input)?),
        TokenKind::Choice => {
            let shown_if = match input.u8()? {
                0 => return Ok(Token::Choice(input.u16()?)),
                1 => None,
                2 => Some(Expr::parse(input)?),
                kind => bail!("KID choice entry {kind:#04x} is unknown"),
            };
            let text = raw_text(input);
            ensure!(input.u8()? == 1, "KID choice text has an unexpected end");
            Token::Option {
                text,
                shown_if,
                number: None,
            }
        }
        TokenKind::Option => {
            let number = Some(input.u8()?);
            Token::Option {
                text: raw_text(input),
                shown_if: None,
                number,
            }
        }
        // Ever17 0x413e78, secondary dispatch at 0x414808. Its
        // entries follow the 19 main controls in the executable.
        TokenKind::Format => {
            let selector = input.u8()?;
            let mut args = vec![Arg::Number(selector.into())];
            match selector {
                0 | 1 | 3 | 6 | 7 => {}
                2 => {
                    args.push(Arg::Number(input.u16()?));
                    args.push(Arg::Number(input.u16()?));
                }
                4 => return Ok(Token::Page),
                5 => args.push(Arg::Expr(Expr::parse(input)?)),
                _ => bail!("KID text format {selector}"),
            }
            Token::Other(first, args)
        }
        TokenKind::Size => match input.u8()? {
            3 => Token::Large,
            size => Token::Other(first, vec![Arg::Number(size.into())]),
        },
    })
}

/// What the scripts of a game use that this crate does not know, without any of the
/// game's text.
#[derive(Default)]
pub struct Survey {
    /// By instruction: uses, scripts, and some uses with their neighbours.
    pub unknown: BTreeMap<u16, (usize, BTreeSet<String>, Vec<String>)>,
    /// Arguments of the instructions whose numbers a profile explains.
    pub numbers: BTreeMap<u16, BTreeMap<String, usize>>,
    /// Where decoding failed, with the bytes there.
    pub failed: Vec<String>,
}

const SAMPLES: usize = 12;

// SC3 keeps unused file names and branch vectors alongside executable blocks.
// Only classify complete, padded identifiers or a local vector of event IDs.
// Runtime fetch still decodes every jump target as instructions.
fn detached_data(script: &Script, index: usize) -> bool {
    let Ok(bytes) = script.event(index) else {
        return false;
    };
    if matches!(
        bytes.first(),
        Some(0 | 1 | 0x10 | 0x80 | 0x81 | 0x90 | 0xfd..=0xff)
    ) {
        return false;
    }
    if let Some(end) = bytes.iter().position(|b| *b == 0)
        && end >= 3
        && bytes[..end]
            .iter()
            .all(|b| b.is_ascii_alphanumeric() || *b == b'_')
        && bytes[end..].iter().all(|b| *b == 0)
    {
        return true;
    }
    let mut words = bytes
        .chunks_exact(2)
        .map(|b| usize::from(u16::from_le_bytes([b[0], b[1]])));
    bytes.len() >= 12
        && bytes.len() % 2 == 0
        && words.next() == Some(index + 1)
        && words.all(|target| target > index && target < script.event_count())
}

impl Survey {
    pub fn add(&mut self, name: &str, script: &Script, profile: &Profile) {
        let mut data = BTreeSet::new();
        let mut failed = Vec::new();
        for index in 0..script.event_count() {
            let Ok(block) = script.event(index) else {
                continue;
            };
            if detached_data(script, index) {
                continue;
            }
            let mut input = Cursor::new(block, 0);
            let mut steps = Vec::new();
            while !input.is_empty() {
                let at = input.at;
                match instruction(profile, &mut input) {
                    Ok(step) => {
                        let ends = step.ends;
                        steps.push(step);
                        if ends {
                            break;
                        }
                    }
                    Err(error) => {
                        let bytes = ahead(Ok(block), at);
                        failed.push((index, format!("{name} {index}:{at:#x} {error:#} {bytes}")));
                        break;
                    }
                }
            }
            for (i, step) in steps.iter().enumerate() {
                for arg in &step.args {
                    if let Arg::Data(block) = arg {
                        data.insert(usize::from(*block));
                    }
                }
                self.count(
                    name,
                    script,
                    profile,
                    step,
                    &steps[i.saturating_sub(1)..],
                    i > 0,
                );
            }
        }
        let failed = failed
            .into_iter()
            .filter(|(index, _)| !data.contains(index));
        self.failed.extend(failed.map(|(_, text)| text));
    }

    fn count(
        &mut self,
        name: &str,
        script: &Script,
        profile: &Profile,
        step: &Instruction,
        around: &[Instruction],
        has_before: bool,
    ) {
        let args = || {
            let args = step.args.iter().map(|arg| match arg {
                Arg::Data(block) => {
                    let data = script.event((*block).into()).unwrap_or_default();
                    format!(
                        "data {:?}",
                        data[..data.len().min(16)].escape_ascii().to_string()
                    )
                }
                arg => arg.to_string(),
            });
            args.collect::<Vec<_>>().join(" ")
        };
        let explained = matches!(
            step.op,
            Some(
                Op::Image { .. }
                    | Op::Fill { .. }
                    | Op::Characters { .. }
                    | Op::RemoveCharacter { .. }
                    | Op::RemoveCharacters { .. }
                    | Op::Order(_)
                    | Op::TransitionTime(_)
                    | Op::Effect(_)
                    | Op::EffectStop(_)
                    | Op::Music { .. }
                    | Op::Sound { .. }
                    | Op::Delay(_)
            )
        );
        if explained {
            // File numbers and names would make every use different.
            let args = step
                .args
                .iter()
                .filter(|arg| !matches!(arg, Arg::File(..) | Arg::Name(_)));
            let args: Vec<_> = args.map(Arg::to_string).collect();
            let counts = self.numbers.entry(step.code).or_default();
            *counts.entry(args.join(" ")).or_default() += 1;
        }
        if step.op.is_none() || profile.is_unconfirmed(step.code) {
            let (uses, scripts, samples) = self.unknown.entry(step.code).or_default();
            *uses += 1;
            // One use of each script, so that the samples differ.
            if scripts.insert(name.into()) && samples.len() < SAMPLES {
                let before = has_before.then(|| around[0].code);
                let after = around
                    .get(1 + usize::from(has_before))
                    .map(|step| step.code);
                let code =
                    |code: Option<u16>| code.map_or("-".into(), |code| format!("{code:04x}"));
                samples.push(format!(
                    "{name}: {} ({}) {}",
                    code(before),
                    args(),
                    code(after)
                ));
            }
        }
    }
}

impl Display for Survey {
    fn fmt(&self, f: &mut Formatter) -> fmt::Result {
        writeln!(f, "# unknown or unconfirmed instructions")?;
        for (code, (uses, scripts, samples)) in &self.unknown {
            writeln!(f, "{code:04x}: {uses} uses in {} scripts", scripts.len())?;
            samples
                .iter()
                .try_for_each(|sample| writeln!(f, "  {sample}"))?;
        }
        writeln!(f, "# operands")?;
        for (code, counts) in &self.numbers {
            let mut counts: Vec<_> = counts.iter().collect();
            counts.sort_by(|a, b| b.1.cmp(a.1));
            writeln!(f, "{code:04x}: {} kinds", counts.len())?;
            for (args, count) in counts.iter().take(40) {
                writeln!(f, "  {count} x {args}")?;
            }
        }
        writeln!(f, "# not decoded: {}", self.failed.len())?;
        self.failed
            .iter()
            .try_for_each(|line| writeln!(f, "  {line}"))
    }
}

/// The bytes where decoding stopped, to work out what is there.
fn ahead(block: Result<&[u8]>, at: usize) -> String {
    let rest = block
        .ok()
        .and_then(|block| block.get(at..))
        .unwrap_or_default();
    format!("{:02x?}", &rest[..rest.len().min(32)])
}

/// A readable listing and the number of blocks that did not decode.
pub fn listing(script: &Script, profile: &Profile, encoding: Encoding) -> (String, usize) {
    let mut out = String::new();
    let mut data = BTreeSet::new();
    let mut failed = 0;
    let mut blocks = Vec::new();
    for index in 0..script.event_count() {
        let mut text = String::new();
        let mut run = || -> Result<()> {
            let mut input = Cursor::new(script.event(index)?, 0);
            while !input.is_empty() {
                let at = input.at;
                let op = instruction(profile, &mut input)
                    .with_context(|| format!("at {at:#x}: {}", ahead(script.event(index), at)))?;
                write!(text, "  {at:04x} {:04x}", op.code)?;
                for arg in &op.args {
                    if let Arg::Data(block) = arg {
                        data.insert(usize::from(*block));
                    }
                    match arg {
                        Arg::File(file, _) | Arg::NameRef(file) => {
                            write!(text, " {:?}", script.file((*file).into())?)?
                        }
                        arg => write!(text, " {arg}")?,
                    }
                }
                text.push('\n');
                if op.ends {
                    break;
                }
            }
            Ok(())
        };
        let result = run();
        blocks.push((index, text, result));
    }
    for (index, text, result) in blocks {
        if data.contains(&index) || detached_data(script, index) {
            continue;
        }
        let _ = write!(out, "block {index}\n{text}");
        if let Err(error) = result {
            failed += 1;
            let _ = writeln!(out, "  FAILED {error:#}");
        }
    }
    for index in 0..script.talk_count() {
        let _ = writeln!(out, "conversation {index}");
        let mut run = || -> Result<()> {
            let mut input = Cursor::new(script.talk(index)?, 0);
            while !input.is_empty() && input.peek() != Some(0) {
                let at = input.at;
                let token = token(profile, &mut input)
                    .with_context(|| format!("at {at:#x}: {}", ahead(script.talk(index), at)))?;
                match token {
                    Token::Text(raw) => writeln!(out, "  {:?}", text::decode(&raw, encoding))?,
                    Token::Option {
                        text: raw,
                        shown_if,
                        ..
                    } => writeln!(
                        out,
                        "  option {:?} {shown_if:?}",
                        text::decode(&raw, encoding)
                    )?,
                    token => writeln!(out, "  {token:?}")?,
                }
            }
            Ok(())
        };
        if let Err(error) = run() {
            failed += 1;
            let _ = writeln!(out, "  FAILED {error:#}");
        }
    }
    (out, failed)
}
