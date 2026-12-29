// SPDX-License-Identifier: MPL-2.0
//! CLW text sections. Label destinations and return addresses are byte
//! offsets into the original Shift-JIS stream, not Unicode character indices.
use super::module::{Flags, Module, Script};
use super::save::{History, Transfer};
use anyhow::{Context, Result, bail, ensure};

#[derive(Default, PartialEq)]
enum TitleExit {
    #[default]
    None,
    Requested,
    Running,
}

#[derive(Default)]
pub(super) struct Scene {
    pub id: i32,
    pub pc: usize,
    pub pauses: usize,
    pub steps: usize,
    pub message: String,
    pub talk: bool,
    pub options: Vec<(i32, String)>,
    pub cursor: usize,
    pub voice: i32,
    background: Option<i32>,
    pub(super) history: History,
    pub modal: Option<Modal>,
    pub exit_disabled: bool,
    title_exit: TitleExit,
    pub overlay_hidden: bool,
    pub text_hidden: bool,
    pub english: bool,
    pub gradient: bool,
    pub color: Option<[u8; 3]>,
    buffer_size: Option<usize>,
    pub voice_disabled: bool,
    message_speed: [u32; 2],
    pub pause_cursor: bool,
    actors: [Option<Actor>; 2],
    last_actor: usize,
    pub backlog: std::collections::VecDeque<String>,
    pub page: Option<usize>,
    pub map: bool,
    pub chip: Option<[i32; 2]>,
    inline_voice: std::collections::VecDeque<(usize, u32)>,
    pub ui_wait: bool,
    pub transfer: Option<Transfer>,
    pub queue: std::collections::VecDeque<Action>,
    voice_pc: Option<usize>,
    templates: Vec<String>,
    pub speech: Option<String>,
    pub standalone: bool,
    timer_state: u32,
    pub clock: u32,
    pub brightness: i32,
    frames: Option<FrameSeries>,
    pub offset: [i32; 2],
    pub hidden: bool,
    pub waiting: bool,
    pub(super) dest: Option<u32>,
    pub(super) cancel: bool,
    pub(super) next: Option<i32>,
    stack: Vec<usize>,
}
#[derive(Clone, Copy)]
pub(super) enum Modal {
    Pause,
    Hide,
    Log,
    Standalone,
    Section(usize),
    Slots {
        load: bool,
        result: Option<u32>,
        legacy: bool,
    },
    Confirm {
        load: bool,
        slot: usize,
    },
}
struct FrameSeries {
    series: i32,
    index: i32,
    end: i32,
    delay: u64,
}
pub(super) enum Action {
    Frame(String, u64),
    Notice(String),
    Delay(u64),
    Sections,
    Reset,
    ResetVoice,
    Transfer,
    Shift(usize),
    Alpha(i32, i32, u64, bool),
    Chip(String, u64),
    Voice(String),
    Brightness(i32, i32, u64, bool),
    FadeMusic,
    PauseMidi(bool),
    Continue,
    Wait,
    Menu,
    Image(usize, String),
    Remove(usize),
    RemoveActors,
    Scroll([i32; 2], u64),
    Movie(i32),
    Midi(Option<i32>),
    Wav(Option<i32>, bool),
}
fn sjis(b: &[u8]) -> Result<String> {
    Ok(encoding_rs::SHIFT_JIS
        .decode_without_bom_handling_and_without_replacement(b)
        .context("invalid Shift-JIS text")?
        .into_owned())
}
pub(super) fn line(buf: &[u8], pc: &mut usize) -> Result<String> {
    let rest = &buf[*pc..];
    let end = rest.iter().position(|&b| b == b'\n').unwrap_or(rest.len());
    *pc += end + usize::from(end < rest.len());
    Ok(sjis(&rest[..end])?.trim().to_string())
}
// A Shift-JIS trailing byte may itself be '@'.
fn literal(bytes: &[u8], pc: &mut usize) -> Result<String> {
    let first = *pc;
    while let Some(&b) = bytes.get(*pc) {
        if b == b'@' {
            break;
        }
        *pc += if matches!(b,0x81..=0x9f|0xe0..=0xfc) {
            2
        } else {
            1
        };
        ensure!(
            *pc <= bytes.len() && *pc - first <= 65536,
            "invalid GDS text run"
        );
    }
    let text = sjis(&bytes[first..*pc])?;
    Ok(text
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect::<Vec<_>>()
        .join("\n")
        .replace('\t', "  "))
}
fn command(bytes: &[u8], pc: &mut usize) -> Result<(String, String)> {
    let first = *pc;
    while let Some(&b) = bytes.get(*pc) {
        if !b.is_ascii_alphanumeric() && !matches!(b, b'_' | b':') {
            break;
        }
        *pc += 1;
    }
    ensure!(
        (1..=96).contains(&(*pc - first)),
        "invalid command at {first}"
    );
    let name = std::str::from_utf8(&bytes[first..*pc])?.to_ascii_uppercase();
    let mut i = *pc;
    while matches!(bytes.get(i), Some(b' ' | b'\t')) {
        i += 1;
    }
    if bytes.get(i) != Some(&b'(') {
        return Ok((name, String::new()));
    }
    let mut depth = 0;
    for (j, &b) in bytes[i..].iter().take(4096).enumerate() {
        match b {
            b'(' => depth += 1,
            b')' => {
                depth -= 1;
                if depth == 0 {
                    *pc = i + j + 1;
                    return Ok((
                        name,
                        sjis(&bytes[i + 1..i + j])?
                            .chars()
                            .map(|c| match c {
                                '０'..='９' => (b'0' + (c as u32 - '０' as u32) as u8) as char,
                                _ => c.to_ascii_uppercase(),
                            })
                            .collect(),
                    ));
                }
            }
            _ => {}
        }
    }
    bail!("unterminated {name}")
}
fn params(s: &str) -> Result<Vec<&str>> {
    if s.trim().is_empty() {
        return Ok(vec![]);
    }
    let mut begin = 0;
    let mut out = Vec::new();
    let mut depth = 0;
    for (i, b) in s.bytes().enumerate() {
        match b {
            b'(' => depth += 1,
            b')' => depth -= 1,
            b',' if depth == 0 => {
                out.push(s[begin..i].trim());
                begin = i + 1
            }
            _ => {}
        }
        ensure!(
            (0..=24).contains(&depth) && out.len() < 16,
            "GDS argument nesting"
        );
    }
    ensure!(depth == 0, "unbalanced GDS expression");
    out.push(s[begin..].trim());
    Ok(out)
}
fn reference(s: &str, f: &mut Flags) -> Result<u32> {
    let (name, idx) = s
        .strip_prefix("ADDRESS")
        .unwrap_or(s)
        .trim()
        .split_once('(')
        .context("missing flag name")?;
    let idx = idx
        .strip_suffix(')')
        .context("missing flag subscript")?
        .trim();
    let index = if idx.is_empty() { 0 } else { eval(idx, f)? };
    f.address(name.trim(), index)
}
fn eval(s: &str, f: &mut Flags) -> Result<i32> {
    let s = s.trim();
    if let Ok(x) = s.parse() {
        return Ok(x);
    }
    if let Some(hex) = s
        .strip_suffix('H')
        .filter(|v| !v.is_empty() && v.bytes().all(|x| x.is_ascii_hexdigit()))
    {
        return Ok(u32::from_str_radix(hex, 16)? as i32);
    }
    if s == "VALLUA" {
        return f.get(f.check_data(f.symbol(s)?)?);
    }
    if let Some(key) = s.strip_prefix("ADDRESS ") {
        return if key.contains('(') {
            Ok(reference(s, f)? as i32)
        } else {
            Ok(f.symbol(key.trim())? as i32)
        };
    }
    // These are opaque values, never addresses in the host.
    match s {
        "GETCTRLSTATE" | "GETCTRLSTATE()" => return Ok(i32::from(f.control_down) * 2),
        "THIS" | "THIS()" => return Ok(-2),
        "THIS_RES" | "THIS_RES()" => return Ok(-3),
        _ => {}
    }
    let (op, inner) = s
        .split_once('(')
        .with_context(|| format!("unknown GDS value {s}"))?;
    let inner = inner.strip_suffix(')').context("GDS expression")?;
    // In CLW a closing subscript can directly precede the next
    // numeric argument, e.g. CMP(F(32)0,0).
    let separated;
    let inner = if op.trim() == "CMP" && inner.contains(")0,") {
        separated = inner.replace(")0,", "),0,");
        &separated
    } else {
        inner
    };
    if matches!(op.trim(), "F" | "M" | "S" | "L") && matches!(inner.trim(), "" | "()") {
        return f.get(f.address(op.trim(), 0)?);
    }
    let values = params(inner)?
        .into_iter()
        .map(|s| eval(s, f))
        .collect::<Result<Vec<_>>>()?;
    match (op.trim(), values.as_slice()) {
        (k @ ("F" | "L" | "M" | "S"), [i]) => f.get(f.address(k, *i)?),
        ("LOAD", [a]) => f.get(f.check_data(*a as u32)?),
        ("SUB", [a, b]) => Ok(a.wrapping_sub(*b)),
        ("MUL", [a, b]) => Ok(a.wrapping_mul(*b)),
        ("DIV", [a, b]) => a.checked_div(*b).context("GDS invalid signed division"),
        ("OR", [a, b]) => Ok(a | b),
        ("NEG", [a]) => Ok(a.wrapping_neg()),
        ("NOT", [a]) => Ok(!a),
        ("AND", [x, y]) => Ok(x & y),
        ("ADD", [x, y]) => Ok(x.wrapping_add(*y)),
        ("CMP", [x, y, d]) => Ok(-i32::from((x.cmp(y) as i32) == d.signum())),
        ("BCHK", [_, _]) => f.call("BCHK", &values),
        _ => bail!("unknown GDS expression {s}"),
    }
}
// SetBGName selects a variant using the hundreds digit, with two
// different suffixes. The M suffix on ChangeBG_M controls the transition.
fn background_path(id: i32) -> String {
    let (number, suffix) = match id {
        201..=299 => (id - 200, "_m"),
        101..=199 => (id - 100, "a"),
        _ => (id, ""),
    };
    format!("graphics/bg/bg{number:02}{suffix}.svc")
}
fn voice_formats(b: &[u8]) -> Vec<String> {
    b.split(|&x| x == b'\n')
        .take(128)
        .map_while(|l| {
            let s = std::str::from_utf8(l)
                .ok()?
                .trim()
                .strip_prefix('"')?
                .strip_suffix('"')?
                .to_ascii_lowercase();
            let (prefix, fmt) = s.split_once('%')?;
            (prefix.bytes().all(|x| x.is_ascii_alphanumeric())
                && matches!(fmt, "04d.svc" | "03d.svc"))
            .then_some(s)
        })
        .collect()
}
fn voice_file(b: &[u8], pc: &mut usize, formats: &[String]) -> Option<String> {
    let bytes = b.get(*pc..)?;
    let end = bytes
        .iter()
        .position(|&c| c == b'\n')
        .unwrap_or(bytes.len());
    *pc += end + usize::from(end < bytes.len());
    let mut fields = std::str::from_utf8(&bytes[..end]).ok()?.split_whitespace();
    let fmt = formats.get(fields.next()?.parse::<usize>().ok()?)?;
    let id = fields.next()?.parse::<u32>().ok()?;
    Some(format!(
        "wavs/voice/{}",
        fmt.replace("%04d", &format!("{id:04}"))
            .replace("%03d", &format!("{id:03}"))
    ))
}
const MAMORU: [u64; 59] = [
    2000, 50, 100, 50, 2000, 50, 100, 50, 2000, 300, 300, 300, 300, 300, 300, 300, 300, 300, 300,
    300, 150, 150, 150, 150, 150, 150, 150, 150, 150, 150, 50, 50, 50, 50, 50, 50, 50, 50, 50, 50,
    50, 50, 50, 50, 50, 50, 50, 50, 50, 50, 50, 150, 100, 100, 100, 100, 100, 150, 50,
];
// CLW:Decide stores a cast number and pose separately. The slot index is
// stable when RtoL moves a picture, and GetPosition returns its placement code.
#[derive(Clone, Copy)]
struct Actor {
    cast: i32,
    pose: i32,
    position: i32,
}

pub(super) const RIGHT: i32 = 0x200;
const LEFT: i32 = 0x100;

pub(super) fn actor_left(position: i32, width: i32) -> i32 {
    if position == RIGHT {
        (512 - width / 2).min(640 - width)
    } else {
        (128 - width / 2).max(0)
    }
}

#[derive(Clone, Copy)]
pub(super) struct RightToLeft {
    pub slot: usize,
    pub start_x: i32,
    pub started: u64,
}

impl RightToLeft {
    pub const DURATION: u64 = 500;

    pub fn left(&self, elapsed_ms: u64) -> i32 {
        self.start_x - (384 * elapsed_ms.min(Self::DURATION) / Self::DURATION) as i32
    }
}

impl Scene {
    pub fn position(&self, n: i32) -> Result<i32> {
        ensure!((0..=1).contains(&n), "invalid bustshot");
        Ok(self.actors[n as usize].map_or(-1, |a| a.position))
    }

    fn shift(&mut self, slot: usize) -> Option<Action> {
        let actor = self.actors[slot].as_mut()?;
        if actor.position != RIGHT {
            return None;
        }
        actor.position = LEFT;
        Some(Action::Shift(slot))
    }

    fn decide(&mut self, id: i32, mode: i32) {
        let (cast, pose) = if id < 100 {
            (id, 0)
        } else {
            (id / 100, id % 100)
        };
        let at = |pos| {
            self.actors
                .iter()
                .position(|a| a.is_some_and(|a| a.position == pos))
        };
        let (slot, position) = if mode != -1 {
            let Some(slot) = at(mode).or_else(|| self.actors.iter().position(Option::is_none))
            else {
                return;
            };
            (slot, mode)
        } else if let [Some(a), Some(b)] = self.actors {
            // SetOPBS reserves one side. Otherwise change an existing cast
            // member in place, or replace the less recently loaded picture.
            if let Some(fixed) = at(2) {
                (1 - fixed, RIGHT)
            } else {
                let slot = if a.cast == cast {
                    0
                } else if b.cast == cast {
                    1
                } else {
                    1 - self.last_actor
                };
                (slot, [a, b][slot].position)
            }
        } else if let Some(i) = self.actors.iter().position(Option::is_some) {
            let a = self.actors[i].unwrap();
            if a.cast == cast {
                (i, a.position)
            } else {
                if let Some(move_left) = self.shift(i) {
                    self.queue.push_back(move_left);
                }
                (1 - i, RIGHT)
            }
        } else {
            (0, RIGHT)
        };
        if self.actors[slot]
            .is_some_and(|a| a.cast == cast && a.pose == pose && a.position == position)
        {
            return;
        }
        self.actors[slot] = Some(Actor {
            cast,
            pose,
            position,
        });
        self.last_actor = slot;
        let digits = if id < 100 { 2 } else { 4 };
        self.queue.push_back(Action::Image(
            slot + 1,
            format!("graphics/bustshot/b_{id:0digits$}.svc"),
        ));
    }

    pub fn restore(&mut self, m: &mut Module, b: &[u8]) -> Result<()> {
        let (history, id) = History::decode(m, b)?;
        *self = Self {
            history,
            id,
            gradient: true,
            pause_cursor: true,
            templates: m
                .scripts
                .get(&0)
                .map(|s| voice_formats(&s.bytes))
                .unwrap_or_default(),
            ..Default::default()
        };
        Ok(())
    }
    fn random(&mut self, b: u32) -> i32 {
        self.timer_state = self
            .timer_state
            .wrapping_mul(self.clock)
            .wrapping_add(self.timer_state.wrapping_add(b).wrapping_mul(b));
        (((self.timer_state & 65535) * b) >> 16) as i32
    }
    fn pause(&mut self, m: &Module) -> Action {
        self.waiting = true;
        self.pauses += 1;
        if !self.message.is_empty() {
            self.backlog.push_front(self.message.clone());
            self.backlog.truncate(self.buffer_size.unwrap_or(32));
        }
        self.speech = self
            .voice_pc
            .as_mut()
            .and_then(|pc| voice_file(&m.voices.get(&self.id)?.bytes, pc, &self.templates));
        if let Some((who, id)) = self.inline_voice.pop_front() {
            self.speech = voice_file(format!("{who} {id}").as_bytes(), &mut 0, &self.templates);
        }
        if self.voice_disabled {
            self.speech = None;
        }
        if let Some(file) = &self.speech {
            return Action::Voice(file.clone());
        }
        Action::Wait
    }

    pub fn start(&mut self, module: &mut Module, id: i32) -> Result<()> {
        ensure!(
            module.scripts.contains_key(&id),
            "missing GDS text section {id}"
        );
        module
            .flags
            .clear(if self.id == 0 { "FLMS" } else { "L" })?;
        let mut history = std::mem::take(&mut self.history);
        history.enter(id);
        *self = Self {
            history,
            timer_state: self.timer_state,
            id,
            steps: self.steps,
            backlog: std::mem::take(&mut self.backlog),
            gradient: true,
            pause_cursor: true,
            standalone: self.standalone,
            exit_disabled: self.exit_disabled,
            templates: module
                .scripts
                .get(&0)
                .map(|s| voice_formats(&s.bytes))
                .unwrap_or_default(),
            ..Default::default()
        };
        Ok(())
    }
    pub fn plate(&self) -> Action {
        Action::Image(
            6,
            format!(
                "graphics/chips/plate{:02}.svc",
                self.options[self.cursor].0 - 1
            ),
        )
    }
    pub fn stop_series(&mut self) {
        self.frames = None;
    }
    pub fn choose(&mut self, flags: &mut Flags, cancel: bool) -> Result<()> {
        if cancel && !self.cancel {
            return Ok(());
        }
        let n = if cancel {
            -1
        } else {
            self.options.get(self.cursor).context("bad choice index")?.0
        };
        if self.modal.is_some() {
            return self.choose_modal(flags, n);
        }
        self.map = false;
        flags.set(self.dest.take().context("choice without target")?, n)?;
        self.options.clear();
        self.waiting = false;
        self.cursor = 0;
        self.message.clear();
        Ok(())
    }
    fn choices(&mut self, script: &Script, dest: u32, cancel: bool, mask: i32) -> Result<()> {
        self.dest = Some(dest);
        self.cancel = cancel;
        let mut n = 0;
        loop {
            ensure!(self.pc < script.bytes.len() && n < 64, "missing choice End");
            let s = line(&script.bytes, &mut self.pc)?;
            if s.eq_ignore_ascii_case("END") {
                break;
            }
            if s.is_empty() {
                continue;
            }
            n += 1;
            if (1i32.checked_shl(n - 1).unwrap_or(0) & mask) == 0 {
                self.options.push((n as i32, s));
            }
        }
        self.waiting = !self.options.is_empty();
        self.cursor = 0;
        Ok(())
    }
    pub fn request_title(&mut self, flags: &mut Flags) -> Result<()> {
        flags.set(flags.address("F", 999)?, 0)?;
        self.waiting = false;
        self.title_exit = TitleExit::Requested;
        Ok(())
    }

    fn exit_section(&mut self, module: &mut Module) -> Result<Action> {
        if let Some(pc) = self.stack.pop() {
            self.pc = pc;
            return Ok(Action::Continue);
        }
        if self.title_exit == TitleExit::Running {
            return Ok(Action::Menu);
        }
        // TextSection runs the save interlude without entering another
        // history record. The pending destination belongs to the caller.
        if (1000..2000).contains(&self.id) && module.scripts.contains_key(&3009) {
            self.id = 3009;
            self.pc = 0;
            self.message.clear();
            self.voice_pc = None;
            self.actors = [None; 2];
            module.flags.clear("L")?;
            return Ok(Action::Reset);
        }
        if let Some(id) = self.next.take() {
            self.start(module, id)?;
            return Ok(Action::Reset);
        }
        Ok(Action::Menu)
    }
    pub fn step(&mut self, module: &mut Module) -> Result<Action> {
        use Action::*;
        if self.transfer.is_some() {
            return Ok(Transfer);
        }
        if self.title_exit == TitleExit::Requested {
            // PauseMenu's third choice enters the section's own cleanup
            // handler. Neither a pending Call nor a save interlude resumes it.
            self.pc = module
                .scripts
                .get(&self.id)
                .context("missing exit section")?
                .jump(0)?;
            self.next = None;
            self.stack.clear();
            self.title_exit = TitleExit::Running;
        }
        if let Some(action) = self.queue.pop_front() {
            return Ok(action);
        }
        if self.waiting {
            return Ok(Wait);
        }
        if let Some(seq) = &mut self.frames {
            if seq.index < seq.end {
                let path = format!("streams/para/p_{:02}{:02}.svc", seq.series, seq.index);
                seq.index += 1;
                return Ok(Frame(path, seq.delay));
            }
            self.frames = None;
        }
        let script = module
            .scripts
            .get(&self.id)
            .context("invalid current scenario")?;
        let bytes = &script.bytes;
        self.steps += 1;
        if self.pc == bytes.len() {
            return self.exit_section(module);
        }
        ensure!(self.pc < bytes.len(), "script offset past end");
        if bytes[self.pc] != b'@' {
            let text = literal(bytes, &mut self.pc)?;
            ensure!(self.message.len() + text.len() <= 65536, "GDS message size");
            self.message.push_str(&text);
            let ms = self.message_speed[usize::from(self.talk)];
            if ms != 0 && !text.is_empty() && !module.flags.control_down {
                return Ok(Delay((ms as u64 * text.chars().count() as u64).min(120000)));
            }
            return Ok(Continue);
        }
        self.pc += 1;
        while bytes.get(self.pc).is_some_and(u8::is_ascii_whitespace) {
            self.pc += 1;
        }
        if self.pc >= bytes.len() {
            return Ok(Menu);
        }
        if !bytes[self.pc].is_ascii() {
            return Ok(Continue);
        }
        if bytes.get(self.pc) == Some(&b'@') {
            self.message.push('@');
            self.pc += 1;
            return Ok(Continue);
        }
        if bytes.get(self.pc) == Some(&b';') {
            line(bytes, &mut self.pc)?;
            return Ok(Continue);
        }
        let origin = self.pc - 1;
        let (name, raw) = match command(bytes, &mut self.pc) {
            Ok(cmd) => cmd,
            Err(err)
                if bytes.get(self.pc) == Some(&b'(')
                    && (bytes[origin..].starts_with(b"@IF(")
                        || bytes[origin..].starts_with(b"@SET(")) =>
            {
                // A few incomplete instructions are followed by a new line.
                // A statement with no closing delimiter cannot write a flag.
                line(bytes, &mut self.pc)?;
                return Ok(Notice(format!("SC{} byte {origin}: {err}", self.id)));
            }
            Err(e) => return Err(e),
        };
        let mut args = params(&raw)?;
        let name = if name == "THIS_CALL" {
            ensure!(
                args.len() >= 2 && eval(args[0], &mut module.flags)? == -2,
                "invalid GDS this_call receiver"
            );
            let procedure = eval(args[1], &mut module.flags)?;
            args.drain(..2);
            module.flags.method(procedure)?.to_owned()
        } else {
            name
        };
        let arg = |i: usize| {
            args.get(i)
                .copied()
                .with_context(|| format!("missing {name} argument {i}"))
        };
        let flags = &mut module.flags;
        let op = name
            .strip_prefix("CLW:")
            .or_else(|| name.strip_prefix("CMESSAGEDISPLAY:"))
            .unwrap_or(&name);
        match op {
            "PAUSE" | "PAUISE" => return Ok(self.pause(module)),
            "SETVOICETEMPLATE" | "SETVOICETEMLATE" => {
                ensure!(arg(0)? == "THIS_RES", "external GDS template");
                self.inline_voice.clear();
                self.voice_pc = None;
                let mut formats = Vec::new();
                for _ in 0..=130 {
                    let row = line(bytes, &mut self.pc)?;
                    if row.eq_ignore_ascii_case("END") {
                        break;
                    }
                    if row.is_empty() {
                        continue;
                    }
                    if row.starts_with('"') {
                        formats.extend(voice_formats(row.as_bytes()));
                    } else {
                        let mut pair = row.split_whitespace();
                        let who = pair.next().context("voice name")?.parse::<i32>()?;
                        let id = pair.next().context("voice number")?.parse::<i32>()?;
                        self.inline_voice.push_back((who as usize, id as u32));
                    }
                }
                if !formats.is_empty() {
                    self.templates = formats;
                }
            }
            "THIS" | "THIS_RES" | "LOAD" | "ADD" | "SUB" | "MUL" | "DIV" | "AND" | "OR" | "CMP"
            | "NEG" | "NOT" => {
                eval(&format!("{op}({raw})"), flags)?;
            }
            "ADDRESS" => {
                reference(&raw, flags)?;
            }
            "TALKMODE" => self.talk = eval(arg(0)?, flags)? != 0,
            "SVT" => {
                self.inline_voice.clear();
                self.voice_disabled = false;
                self.voice = eval(arg(0)?, flags)?;
                self.voice_pc = module
                    .voices
                    .get(&self.id)
                    .and_then(|s| s.jump(self.voice).ok());
                return Ok(ResetVoice);
            }
            "MESSAGEREFLESH" => {
                let scroll = args
                    .first()
                    .map(|a| eval(a, flags))
                    .transpose()?
                    .unwrap_or(0)
                    == 0;
                self.message.clear();
                if scroll {
                    return Ok(Delay(7 * 16));
                }
            }
            "WAIT" => {
                let ms = eval(arg(0)?, flags)?;
                ensure!(ms >= 0, "negative GDS delay");
                return Ok(Delay(ms as u64));
            }
            "LOCALFLAGCLEAR" => flags.clear("L")?,
            "GLOBALFLAGCLEAR" => flags.clear("F")?,
            // Both exports in this build pass the S bank to memset.
            "MASKFLAGCLEAR" | "SELECTFLAGCLEAR" => flags.clear("S")?,
            "CLEARMESSAGEBUFFER" => {
                self.message.clear();
                self.backlog.clear();
            }
            "SETMESSAGEBUFFERSIZE" => {
                let n = eval(arg(0)?, flags)?;
                ensure!((0..=1024).contains(&n), "invalid GDS message buffer size");
                self.buffer_size = Some(n as usize);
                self.backlog.truncate(n as usize);
            }
            "SETMESSAGECOLOR" => {
                self.color = Some([
                    eval(arg(0)?, flags)? as u8,
                    eval(arg(1)?, flags)? as u8,
                    eval(arg(2)?, flags)? as u8,
                ])
            }
            "SETMESSAGESPEED" => {
                self.message_speed = [
                    eval(arg(0)?, flags)?.max(0) as u32,
                    eval(arg(1)?, flags)?.max(0) as u32,
                ]
            }
            "DELETEVOICETEMPLATE" => {
                self.templates.clear();
                self.inline_voice.clear();
                self.voice_pc = None;
                return Ok(ResetVoice);
            }
            "ENABLEVOICESTREAM" => {
                self.voice_disabled = eval(arg(0)?, flags)? == 0;
                if self.voice_disabled {
                    return Ok(ResetVoice);
                }
            }
            "JZ" | "JNZ" | "IF" => {
                if (eval(arg(0)?, flags)? != 0) != (op == "JZ") {
                    self.pc = script.jump(eval(arg(1)?, flags)?)?;
                }
            }
            "CALL" | "GOTO" => {
                let label = eval(arg(0)?, flags)?;
                let Ok(target) = script.jump(label) else {
                    return Ok(Notice(format!(
                        "SC{} byte {origin}: missing label {label}",
                        self.id
                    )));
                };
                if op == "CALL" {
                    ensure!(self.stack.len() < 64, "GDS call depth");
                    self.stack.push(self.pc);
                }
                self.pc = target;
            }
            "SETNEXTTEXTRESOURCE" => {
                self.next = args
                    .first()
                    .map(|a| eval(a, flags))
                    .transpose()?
                    .filter(|&v| v != -1)
            }
            "EXIT" => return self.exit_section(module),
            "SET" => {
                let a = reference(arg(0)?, flags)?;
                let value = arg(1)?;
                let v = if let Some(q) = value
                    .strip_prefix("CLW:GETPOSITION(")
                    .and_then(|x| x.strip_suffix(')'))
                {
                    self.position(eval(q, flags)?)?
                } else {
                    eval(value, flags)?
                };
                flags.set(a, v)?;
            }
            "BSET" | "BRESET" | "INC" | "DEC" | "CLR" | "COUNTBIT" => {
                let mut v = vec![reference(arg(0)?, flags)? as i32];
                for s in &args[1..] {
                    v.push(eval(s, flags)?)
                }
                flags.call(op, &v)?;
            }
            "SELECTCASE" | "SELECTCMD" | "SELECTCMD_" => {
                ensure!(arg(1)? == "THIS_RES", "external choice list");
                let mask = if args.len() > 3 {
                    eval(arg(3)?, flags)?
                } else {
                    0
                };
                self.choices(
                    script,
                    reference(arg(0)?, flags)?,
                    eval(arg(2)?, flags)? != 0,
                    mask,
                )?;
                if self.waiting {
                    return Ok(Wait);
                }
                flags.set(self.dest.take().unwrap(), 0)?;
            }
            "PLAYPARA" => {
                let series = eval(arg(0)?, flags)?;
                let delay = eval(arg(1)?, flags)?;
                let index = eval(arg(2)?, flags)?;
                let count = eval(arg(3)?, flags)?;
                ensure!(
                    (0..100).contains(&series)
                        && (0..100).contains(&index)
                        && (0..=100).contains(&count)
                        && (0..=120000).contains(&delay),
                    "invalid CLW frame series"
                );
                self.frames = Some(FrameSeries {
                    series,
                    index,
                    end: (index + count.max(1)).min(100),
                    delay: delay as u64,
                });
            }
            "GETHISTORY" => {
                let dest = reference(arg(0)?, flags)?;
                let previous = eval(arg(1)?, flags)?;
                ensure!((0..=254).contains(&previous), "invalid CLW history index");
                let value = self.history.previous(previous as usize);
                flags.set(dest, value)?;
            }
            "GETRANDOM" | "RND" => {
                let dest = reference(arg(0)?, flags)?;
                let bound = eval(arg(1)?, flags)?;
                ensure!((1..65536).contains(&bound), "invalid CLW random bound");
                // CLTimer:RND uses the low word of the new timer accumulator.
                flags.set(dest, self.random(bound as u32))?;
            }
            "FADEPALETTE" | "FADEPALETTE_M" | "FADEPALETTEBRIGHTNESS" => {
                let from = eval(arg(0)?, flags)?;
                let to = eval(arg(1)?, flags)?;
                let ms = eval(arg(2)?, flags)?;
                ensure!((0..=120000).contains(&ms), "invalid palette duration");
                // CLW:FadePalette_M supplies true as argument four. The
                // plain FadePalette goes directly to the layer display.
                let fade_music = match op {
                    "FADEPALETTE_M" => true,
                    "FADEPALETTEBRIGHTNESS" => eval(arg(3)?, flags)? != 0,
                    _ => false,
                };
                return Ok(Brightness(
                    from.clamp(-256, 256),
                    to.clamp(-256, 256),
                    ms as u64,
                    fade_music,
                ));
            }
            "SETITEM" => {
                return Ok(Image(
                    4,
                    format!("graphics/chips/i_{:02}.svc", eval(arg(0)?, flags)?),
                ));
            }
            "REMOVEITEM" => return Ok(Remove(4)),
            "DISABLEEXIT" | "ENABLEEXIT" => self.exit_disabled = op == "DISABLEEXIT",
            "PAUSEMENU" | "ONPAUSEMSGCTL" | "MESSAGECTRL" => {
                self.pause_menu(false);
                return Ok(Wait);
            }
            "PAUSETEXT" => {
                self.hide_text();
                return Ok(Wait);
            }
            "BACKSCROLL" => {
                self.log();
                return Ok(Wait);
            }
            "MAPVIEW" => {
                self.map_view(script, flags)?;
                return Ok(self.plate());
            }
            "SELECTINFO" => {
                self.dest = Some(reference(arg(0)?, flags)?);
                self.cancel = true;
                let mask = eval(arg(1)?, flags)?;
                self.options = flags
                    .captions()?
                    .into_iter()
                    .enumerate()
                    .filter(|(i, _)| mask & (1 << i) == 0)
                    .map(|(i, s)| (i as i32 + 1, s))
                    .collect();
                if self.options.is_empty() {
                    flags.set(self.dest.take().unwrap(), 0)?;
                } else {
                    self.cursor = 0;
                    self.waiting = true;
                    return Ok(Wait);
                }
            }
            "PRODUCT" | "PRODUCTMENU" | "MAPTOPRODUCT" => {
                let mode = args
                    .first()
                    .map(|x| eval(x, flags))
                    .transpose()?
                    .unwrap_or(0);
                let result = if op == "MAPTOPRODUCT" {
                    Some(reference(arg(1)?, flags)?)
                } else {
                    None
                };
                self.slots(
                    if op == "PRODUCT" {
                        mode != 1
                    } else {
                        mode != 0
                    },
                    result,
                    op == "PRODUCT",
                );
                return Ok(Wait);
            }
            "SETGAMECLEAR" => {
                let value = flags.get(flags.symbol("VALLUA")?)?;
                flags.set(flags.address("F", 298)?, value)?;
                flags.set(flags.address("F", 299)?, 1)?;
                self.request(flags, 16, false, None)?;
                return Ok(Transfer);
            }
            "STANDALONE" => {
                self.standalone_menu();
                return Ok(Wait);
            }
            "DEFCURSOR" => self.pause_cursor = true,
            "INITDISPLAY" => {
                self.text_hidden = false;
                self.pause_cursor = true;
                self.gradient = true;
                self.color = None;
                self.buffer_size = None;
                self.message_speed = [0, 0];
                self.english = false;
                self.backlog.clear();
                self.message.clear();
                self.brightness = 0;
                self.templates = module
                    .scripts
                    .get(&0)
                    .map(|s| voice_formats(&s.bytes))
                    .unwrap_or_default();
            }
            "INITSTREAM" => {
                self.voice_pc = None;
                self.speech = None;
                return Ok(ResetVoice);
            }
            "SETTEXTGRADATION" => self.gradient = true,
            "TEXTSWITCH" => self.text_hidden = eval(arg(0)?, flags)? == 0,
            "SETENGLISHMODE" => self.english = eval(arg(0)?, flags)? != 0,
            // CLW exports these three as literal return-zero procedures.
            "MENUOFF" | "RECOVERY" | "LOGON" => {}
            "LOG" | "BUZER" | "ENTER" | "TEXTOFF" => {
                return Ok(Wav(
                    Some(match op {
                        "LOG" => 4,
                        "BUZER" => 5,
                        "ENTER" => 33,
                        _ => 9,
                    }),
                    false,
                ));
            }
            "PLAYWAVE" => {
                let n = eval(arg(0)?, flags)?;
                let looping = eval(arg(1)?, flags)? != 0;
                let _stream = eval(arg(2)?, flags)?;
                return Ok(Wav(Some(n), looping));
            }
            "FINDROBOT" => {
                let n = if self.random(100) > 20 {
                    1 + self.random(150) / 50
                } else {
                    0
                };
                flags.set(flags.address("F", 912)?, n)?;
                if n > 0 {
                    return Ok(Image(
                        4,
                        format!("graphics/chips/i_{:02}.svc", [0, 16, 17, 15][n as usize]),
                    ));
                }
            }
            "ANMCHIP" | "CALLALICE" | "CALLMAMORU" => {
                let (id, x, y) = if op == "ANMCHIP" {
                    (
                        eval(arg(0)?, flags)?,
                        eval(arg(1)?, flags)?,
                        eval(arg(2)?, flags)?,
                    )
                } else {
                    (i32::from(op == "CALLMAMORU"), 288, 176)
                };
                self.chip = Some([x, y]);
                let delays: &[u64] = if id == 0 {
                    &[1000, 50, 200, 50, 50, 100, 50, 50]
                } else {
                    &MAMORU
                };
                for (i, ms) in delays.iter().enumerate() {
                    self.queue
                        .push_back(Chip(format!("graphics/chips/a_{id:02}{i:02}.bmp"), *ms));
                }
                self.queue.push_back(Remove(5));
            }
            "LOTUS" => {
                self.actors = [None; 2];
                self.queue.push_back(Image(0, background_path(98)));
                self.hidden = false;
                return Ok(RemoveActors);
            }
            "BG_ON" | "RESTOREBG" => {
                self.hidden = false;
                self.brightness = 0;
                let Some(id) = self.background else {
                    return Ok(Notice(format!(
                        "SC{} byte {origin}: no background to restore",
                        self.id
                    )));
                };
                return Ok(Image(0, background_path(id)));
            }
            "BGSWITCH" | "SETBGTRANSPARENCY" => {
                let a = eval(arg(0)?, flags)?;
                let (b, ms, music) = if op == "BGSWITCH" {
                    (160, 1000, false)
                } else {
                    (
                        eval(arg(1)?, flags)?,
                        eval(arg(2)?, flags)?,
                        eval(arg(3)?, flags)? != 0,
                    )
                };
                ensure!((0..=120000).contains(&ms), "invalid transparency duration");
                return Ok(Alpha(
                    if op == "BGSWITCH" {
                        ((a ^ 1) & 1) * 256
                    } else {
                        a
                    },
                    b,
                    ms as u64,
                    music,
                ));
            }
            "BG_OFF" | "BG_OFF_M" => return Ok(Alpha(0, 256, 1000, op == "BG_OFF_M")),
            "CREATEADDGRAPHIC" | "ADDGRAPHIC" => {
                let id = eval(arg(0)?, flags)?;
                self.overlay_hidden = op == "CREATEADDGRAPHIC";
                self.offset = if self.overlay_hidden {
                    [eval(arg(1)?, flags)?, eval(arg(2)?, flags)?]
                } else {
                    [0, 0]
                };
                return Ok(Image(3, format!("graphics/events/c_{id:03}.svc")));
            }
            "ATTACHADDGRAPHIC" => self.overlay_hidden = false,
            "DELETEGRAPHIC" | "DELETEADDGRAPHIC" => return Ok(Remove(3)),
            "MOVEADDGRAPHIC" | "SCROLLADDGRAPHIC" | "FADESCROLLLAYER" => {
                let idx = usize::from(op == "FADESCROLLLAYER");
                let mut xy = [eval(arg(idx)?, flags)?, eval(arg(idx + 1)?, flags)?];
                let ms = if op == "MOVEADDGRAPHIC" {
                    for (v, delta) in xy.iter_mut().zip(self.offset) {
                        *v = v.saturating_add(delta);
                    }
                    if xy.iter().any(|v| !(0..=100).contains(v)) {
                        return Ok(Continue);
                    }
                    0
                } else {
                    eval(arg(idx + 2)?, flags)?
                };
                ensure!((0..=120000).contains(&ms), "invalid scroll duration");
                return Ok(Scroll(xy, ms as u64));
            }
            "SETEVENT" | "GETEVENTGRAPHIC" => {
                let id = eval(arg(0)?, flags)?;
                self.hidden = false;
                return Ok(Image(0, format!("graphics/events/c_{id:03}.svc")));
            }
            "SETBG" | "CHANGEBG" | "CHANGEBG_M" => {
                let mut id = eval(arg(0)?, flags)?;
                if id == -1 {
                    id = self
                        .background
                        .context("ChangeBG without previous background")?;
                }
                let ms = if op == "SETBG" {
                    eval(arg(1)?, flags)?
                } else {
                    1000
                };
                let music = if op == "SETBG" {
                    eval(arg(2)?, flags)? != 0
                } else {
                    op == "CHANGEBG_M"
                };
                ensure!((0..=120000).contains(&ms) && id >= 0, "invalid SetBG");
                if self.background != Some(id) {
                    self.queue.push_back(Alpha(0, 256, ms as u64, music));
                }
                self.background = Some(id);
                self.hidden = false;
                if self.brightness != 0 && op != "SETBG" {
                    self.queue
                        .push_back(Brightness(self.brightness, 0, 1000, false));
                }
                self.queue.push_back(Image(0, background_path(id)));
            }
            "SETBS" | "SETOPBS" | "DECIDE" | "READBUSTSHOT" => {
                let id = eval(arg(usize::from(op == "READBUSTSHOT"))?, flags)?;
                ensure!(id >= 0, "negative bustshot");
                let mode = match op {
                    "SETBS" => -1,
                    "SETOPBS" => 2,
                    "DECIDE" => eval(arg(1)?, flags)?,
                    _ => eval(arg(2)?, flags)?,
                };
                self.decide(id, mode);
            }
            "GETPOSITION" => {
                self.position(eval(arg(0)?, flags)?)?;
            }
            "RTOL" => {
                let n = eval(arg(0)?, flags)?;
                ensure!((0..=1).contains(&n), "invalid actor index");
                return Ok(self.shift(n as usize).unwrap_or(Continue));
            }
            "RMVALL" | "REMOVEALLBUSTSHOT" => {
                self.actors = [None; 2];
                return Ok(RemoveActors);
            }
            "RMVL" | "REMOVEBUSTSHOTL" | "RMVR" | "REMOVEBUSTSHOTR" => {
                let right = op.ends_with('R');
                for (i, slot) in self.actors.iter_mut().enumerate() {
                    if slot.is_some_and(|a| (a.position == RIGHT) == right) {
                        *slot = None;
                        self.queue.push_back(Remove(i + 1));
                    }
                }
                return Ok(self.queue.pop_front().unwrap_or(Continue));
            }
            "FADE" => {
                let mode = eval(arg(0)?, flags)?;
                let (a, b) = match mode {
                    0 | 6 => (-256, 0),
                    1 | 7 => (0, -256),
                    2 => (256, 0),
                    3 => (0, 256),
                    4 => (-256, 256),
                    5 => (256, -256),
                    _ => bail!("unknown CLW fade {mode}"),
                };
                self.hidden = false;
                return Ok(Brightness(a, b, if mode >= 6 { 100 } else { 1000 }, false));
            }
            "FADE_M" => {
                self.message.clear();
                return Ok(FadeMusic);
            }
            "SCRMSG" | "SCROLLUPMESSAGE" => {
                let n = eval(arg(0)?, flags)?;
                ensure!(n >= 0, "negative scroll lines");
                self.message = self
                    .message
                    .lines()
                    .skip(n as usize)
                    .collect::<Vec<_>>()
                    .join("\n");
            }
            "MOVIE" => return Ok(Movie(eval(arg(0)?, flags)?)),
            "PLAYMIDI" => {
                let track = eval(arg(0)?, flags)?;
                if track != -1 {
                    return Ok(Midi(Some(track)));
                }
            }
            "PAUSEMIDI" | "RESTARTMIDI" => return Ok(PauseMidi(op == "PAUSEMIDI")),
            "STOPMIDI" => return Ok(Midi(None)),
            "PLAYWAV" | "PLAYWAVLOOP" => {
                return Ok(Wav(Some(eval(arg(0)?, flags)?), op.ends_with("LOOP")));
            }
            "STOPWAV" => return Ok(Wav(None, false)),
            _ => bail!("unsupported GDS command @{name}"),
        }
        Ok(Continue)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn background_variants() {
        assert_eq!(background_path(5), "graphics/bg/bg05.svc");
        assert_eq!(background_path(105), "graphics/bg/bg05a.svc");
        assert_eq!(background_path(208), "graphics/bg/bg08_m.svc");
    }
    #[test]
    fn trail_at_is_text() {
        let mut p = 0;
        assert_eq!(literal(b"\x83\x40@Pause", &mut p).unwrap(), "ァ");
        assert_eq!(p, 2);
    }
    #[test]
    fn argument_boundaries() {
        let mut p = 0;
        assert_eq!(command(b"If(cmp(F(1),1,0),2)@", &mut p).unwrap().0, "IF");
        assert_eq!(params("CMP(F(1),1,0),2").unwrap(), ["CMP(F(1),1,0)", "2"]);
        assert!(params("A(1").is_err());
    }
    #[test]
    fn jump_counts_source_bytes() {
        let mut data = vec![
            1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 2, 0, 0, 0, 0x83, 0x40, b'@',
        ];
        let s = Script::parse(&data).unwrap();
        assert_eq!(s.jump(1).unwrap(), 2);
        assert_eq!(s.jump(0).unwrap(), 0);
        data[12] = 4;
        assert!(Script::parse(&data).is_err());
    }
}
