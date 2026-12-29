// SPDX-License-Identifier: MPL-2.0
//! Harmonia scenario control, Win64 RVA 0x187780. External operations
//! suspend on their original byte PC until the owner completes that event.
pub(crate) mod anime;
mod baseball;
mod battle;
mod expression;
mod numeric;
mod print;
pub(crate) mod random;
mod strings;
mod tables;
pub(crate) mod task;

use crate::{
    CHAPTERS, Harmonia,
    script::{Dialogue, Record, string, word},
};
use anyhow::{Context, Result, bail, ensure};
use crysirror_resource::DecodeContext;
use std::{collections::BTreeMap, sync::Arc};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Location {
    pub chapter: u32,
    pub pc: usize,
}

#[derive(Debug)]
pub enum Operation {
    /// WAIT (48h). An omitted operand defaults to -1 in this build.
    Wait(i16),
    Text(Dialogue),
    /// LOG_END. Preserve zero overrides for the settings-dependent text path.
    LogEnd {
        mode: i16,
        timing_ms: [i16; 3],
    },
    Scene(crate::scene::Scene),
    Media(crate::media::Media),
    /// The owner must provide the operation or report it as unsupported.
    Native {
        opcode: u8,
        operands: Vec<u8>,
    },
}

// Resolve the release-local _TASK name and validate its operands once,
// before handing the event to the resource worker.
#[derive(Debug)]
pub(crate) enum LbTask {
    Scene(Box<task::Call>),
    Anime(anime::Op),
    Densen(u16),
    Moji(anime::Moji),
    Results(u8),
    Popup(Box<battle::Popup>),
    BattleVs(u8),
    Calendar,
    Meigen(u8),
    Mission(u8),
    InfoSelect(u8),
    Mgna(u8),
}

impl LbTask {
    pub(crate) fn resolve(table: Option<&[u8]>, mut data: &[u8], pc: usize) -> Result<Self> {
        let index = word(&mut data)?;
        let table = table.context("missing LUCA _TASK")?;
        let n = usize::from(index.checked_sub(1).context("zero LUCA TASK index")?);
        let name = table
            .split(|b| *b == 0)
            .nth(n)
            .context("LUCA TASK out of range")?;
        ensure!(
            !name.is_empty() && name.len() <= 128 && name.iter().all(u8::is_ascii_graphic),
            "invalid LUCA TASK name"
        );
        let name = std::str::from_utf8(name)?;
        Ok(match (name, data) {
            ("task::Moji", data) => Self::Moji(anime::Moji::parse(data).context("task::Moji")?),
            ("task::Anime", data) => Self::Anime(anime::Op::parse(data).context("task::Anime")?),
            ("task::Densen", &[lo, hi])
                if matches!(u16::from_le_bytes([lo, hi]), 25985 | 25988) =>
            {
                Self::Densen(u16::from_le_bytes([lo, hi]))
            }
            ("task::BattleVS", &[mode @ 0..=1, 0]) => Self::BattleVs(mode),
            ("task::Calender", []) => Self::Calendar,
            ("task::Meigen", &[index @ 0..=6, 0]) => Self::Meigen(index),
            ("task::InfoSelect", &[index @ 0..=4, 0]) => Self::InfoSelect(index),
            ("task::MgNA", &[mode @ 0..=1, 0]) => Self::Mgna(mode),
            ("task::PtParameterUp", &[mode @ 0..=2, 0]) => Self::Results(mode),
            ("task::Popup", data) => {
                Self::Popup(Box::new(battle::Popup::parse(data).context("task::Popup")?))
            }
            ("task::Mission", &[index @ 0..=3, 0]) => Self::Mission(index),
            _ => Self::Scene(Box::new(
                task::Call::parse(name.strip_prefix("task::").unwrap_or(""), data).with_context(
                    || format!("unsupported LUCA lb_en PC {pc} TASK {index} ({name})"),
                )?,
            )),
        })
    }
}

#[derive(Debug)]
pub struct Event {
    pub(crate) task: Option<LbTask>,
    pub location: Location,
    pub line: Option<i16>,
    pub point: Option<u16>,
    pub operation: Operation,
    receipt: Arc<()>,
}

/// One outstanding event per scenario. No worker holds references to a
/// chapter across a JUMP, and a late completion cannot resume the next wait.
pub struct Scenario {
    pub(crate) client: crysirror_core::state::ClientId,
    pub(crate) session: Arc<()>,
    pub(crate) system: Option<crate::save::SystemData>,
    game: Harmonia,
    code: Vec<u8>,
    boundaries: Vec<bool>,
    at: Location,
    returns: Vec<(Location, i16)>,
    // Win32 0x44B740/0x44B960, 0x44BED0. The 20 local values are
    // inherited at each call. Writes affect the current and deeper levels.
    lb_locals: Vec<[Option<i32>; 20]>,
    line: Option<i16>,
    point: Option<u16>,
    numbers: numeric::Numbers,
    baseball: baseball::Baseball,
    battle: battle::Battle,
    task_table: Option<Vec<u8>>,
    pub(crate) lb_choices: BTreeMap<u16, Vec<usize>>,
    strings: strings::Strings,
    pub(crate) tables: tables::Tables,
    pub(crate) last_print: Option<String>,
    pending: Option<(Arc<()>, usize)>,
    ended: bool,
}

pub(crate) fn index(bytes: &[u8]) -> Result<Vec<bool>> {
    let mut map = vec![false; bytes.len() / 2];
    let mut pc = 0;
    while pc < bytes.len() {
        let op = Record::at(bytes, pc)?;
        map[pc / 2] = true;
        pc = op.next;
    }
    Ok(map)
}

fn variable_id(address: i64) -> Result<u16> {
    ensure!(
        (1..=32767).contains(&address),
        "invalid LUCA variable {address}"
    );
    Ok(address as u16)
}

fn destination(body: &[u8], boundaries: &[bool]) -> Result<usize> {
    let pc = u32::from_le_bytes(body.try_into().context("LUCA branch operand")?) as usize;
    ensure!(
        pc % 2 == 0 && boundaries.get(pc / 2) == Some(&true),
        "invalid LUCA target {pc}"
    );
    Ok(pc)
}

impl Scenario {
    /// Run an explicit script dialect without Harmonia's save and title policy.
    pub fn from_pak(
        reader: Arc<dyn crysirror_core::service::AssetReader>,
        cfg: &crate::profile::ScriptConfig,
        cx: &DecodeContext,
    ) -> Result<Self> {
        Self::start(&Harmonia::direct(reader, cfg, cx)?, cx)
    }

    pub fn start(game: &Harmonia, cx: &DecodeContext) -> Result<Self> {
        Self::at_location(
            game,
            cx,
            Location {
                chapter: game.entry,
                pc: 0,
            },
        )
    }

    // The title runs before the first fetch. Keep the session bound to
    // the stage, audio and profile just as for an ordinary chapter jump.
    pub(crate) fn select_chapter(&mut self, chapter: u32, cx: &DecodeContext) -> Result<()> {
        ensure!(
            cx.client == self.client
                && self.at == (Location { chapter: 1, pc: 0 })
                && self.pending.is_none()
                && !self.ended
                && self.returns.is_empty()
                && CHAPTERS.contains(&chapter),
            "invalid LUCA title entry"
        );
        if chapter != 1 {
            ensure!(
                self.assigned(12002 + chapter as u16) == Some(1),
                "locked LUCA chapter"
            );
            let code = self.game.chapter(chapter, cx)?;
            let boundaries = index(&code)?;
            self.code = code;
            self.boundaries = boundaries;
            self.at.chapter = chapter;
        }
        Ok(())
    }

    fn at_location(game: &Harmonia, cx: &DecodeContext, at: Location) -> Result<Self> {
        let code = game.chapter(at.chapter, cx)?;
        let boundaries = game.boundaries(&code)?;
        ensure!(
            at.pc % 2 == 0 && boundaries.get(at.pc / 2) == Some(&true),
            "LUCA scenario entry PC"
        );
        Ok(Self {
            client: cx.client,
            session: Arc::new(()),
            system: None,
            game: game.clone(),
            boundaries,
            code,
            at,
            returns: Vec::new(),
            lb_locals: Vec::new(),
            line: None,
            point: None,
            numbers: numeric::Numbers::new(game.lb_en()),
            baseball: Default::default(),
            battle: Default::default(),
            task_table: None,
            lb_choices: BTreeMap::new(),
            strings: strings::Strings::load(game, cx)?,
            tables: tables::Tables::load(game, cx)?,
            last_print: None,
            pending: None,
            ended: false,
        })
    }
    pub(crate) fn from_frame(
        game: &Harmonia,
        cx: &DecodeContext,
        frame: &crate::save::StoryFrame,
    ) -> Result<Self> {
        let mut vm = Self::at_location(game, cx, frame.location)?;
        for entry in &frame.stack {
            ensure!(entry.label >= 0, "unsupported LUCA host callback return");
            vm.returns.push((entry.location, entry.label));
        }
        // 0x1823A0 restores both PC fields to the same byte. The next
        // fetch owns a new receipt even if it points at a held MESSAGE.
        vm.point = (frame.point != u16::MAX).then_some(frame.point);
        vm.line = Record::at(&vm.code, vm.at.pc)?.line;
        for id in [1, 8001, 8002, 28001]
            .into_iter()
            .chain(26001..=26041)
            .chain(30001..=30032)
        {
            let value = frame.variable(id).context("LUCA saved numeric bank")?;
            vm.numbers.values.insert(
                id,
                if matches!(id, 8001 | 8002) {
                    i32::from(value as i16)
                } else {
                    i32::from(value)
                },
            );
        }
        for id in 1..=3 {
            vm.strings
                .refs
                .insert(id, frame.string_ids(id).context("LUCA saved string bank")?);
        }
        cx.check_cancelled()?;
        Ok(vm)
    }

    // Reissue only this exact MESSAGE. A seek must not execute preceding
    // control flow, assignments or even a second script operation.
    pub(crate) fn restored_message(&mut self) -> Result<Event> {
        let record = self.game.record(&self.code, self.at.pc)?;
        ensure!(
            self.pending.is_none() && record.opcode == 0x24,
            "saved LUCA PC is not a MESSAGE wait"
        );
        let line = record.dialogue()?.context("saved LUCA dialogue")?;
        ensure!(
            matches!(line.control, 3 | 11),
            "unsupported saved LUCA message control"
        );
        self.point = record.point.or(self.point);
        Ok(self.suspend(Operation::Text(line), record.next))
    }

    fn suspend(&mut self, operation: Operation, next: usize) -> Event {
        let receipt = Arc::new(());
        self.pending = Some((receipt.clone(), next));
        Event {
            task: None,
            location: self.at,
            line: self.line,
            point: self.point,
            operation,
            receipt,
        }
    }

    pub(crate) fn return_stack(&self) -> &[(Location, i16)] {
        &self.returns
    }
    pub(crate) fn current_read(&self) -> Result<bool> {
        // Event.point can be inherited. A line without its own marker
        // must never borrow permission to skip from the previous line.
        match (
            &self.system,
            self.game.record(&self.code, self.at.pc)?.point,
        ) {
            (Some(profile), Some(point)) => profile.is_read(self.at.chapter, point),
            _ => Ok(false),
        }
    }

    // 0x1D3DA6 suppresses the read tint under either script override.
    // A saved caption can carry an inherited point or a split finish,
    // so use the original MESSAGE record for the lookup.
    pub(crate) fn tint_read(&self, caption: &crate::save::StoryCaption) -> Result<bool> {
        if self.assigned(30011).unwrap_or(0) != 0 || self.assigned(26014).unwrap_or(0) != 0 {
            return Ok(false);
        }
        let Some(profile) = &self.system else {
            return Ok(false);
        };
        let record = caption.record(&self.code, &self.boundaries)?;
        match record.point {
            Some(point) => profile.is_read(self.at.chapter, point),
            None => Ok(false),
        }
    }

    pub(crate) fn saved_caption(&self, event: &Event) -> Result<crate::save::StoryCaption> {
        ensure!(self.owns(event), "stale LUCA caption");
        let r = self.game.record(&self.code, self.at.pc)?;
        ensure!(r.opcode == 0x24, "LUCA caption outside MESSAGE");
        if self.game.dialect.is_some() {
            // Script-only history keeps a native record PC. Only FHD
            // serializes offsets into the first text operand.
            return Ok(crate::save::StoryCaption {
                offset: r.pc,
                point: event.point.unwrap_or(u16::MAX),
            });
        }
        let prefix = 6 + 2 * (r.flags & 3).count_ones() as usize;
        let offset = self.at.pc
            + prefix
            + if r.operands.get(2..4) == Some(&[0, 0]) {
                0
            } else {
                2
            };
        Ok(crate::save::StoryCaption {
            offset,
            point: event.point.unwrap_or(u16::MAX),
        })
    }
    pub(crate) fn saya_caption(&self, voice: u16, english: bool) -> Result<Option<String>> {
        let Some(pair) = self.strings.saya_voice(voice) else {
            return Ok(None);
        };
        let mut text = pair[usize::from(english)].clone();
        self.strings.caption(&mut text, &mut |id| {
            self.numbers
                .read_number(id, &mut |n| bail!("unavailable LB caption variable {n}"))
        })?;
        Ok(Some(text))
    }

    pub(crate) fn lb_en(&self) -> bool {
        self.game.lb_en()
    }

    fn push_call(&mut self, at: Location, label: i16, args: &[i32]) {
        if self.lb_en() {
            let vars = &mut self.numbers.values;
            self.lb_locals.push(std::array::from_fn(|i| {
                vars.get(&(20001 + i as u16)).copied()
            }));
            for (i, &v) in args.iter().enumerate() {
                vars.insert(20011 + i as u16, v);
            }
        }
        self.returns.push((at, label));
    }

    fn drop_calls(&mut self, count: usize) {
        let depth = self.returns.len().saturating_sub(count);
        if let Some(values) = self.lb_locals.get(depth) {
            for (i, &value) in values.iter().enumerate() {
                let id = 20001 + i as u16;
                if let Some(v) = value {
                    self.numbers.values.insert(id, v);
                } else {
                    self.numbers.values.remove(&id);
                }
            }
        }
        self.lb_locals.truncate(depth);
        self.returns.truncate(depth);
    }

    pub fn location(&self) -> Location {
        self.at
    }
    pub(crate) fn choice_condition(&self, test: &str) -> Result<bool> {
        Ok(expression::evaluate(test, &self.strings, &mut |id| {
            self.numbers.read_number(id, &mut |id| match id {
                1..=23999 | 26001..=29999 => Ok(0),
                _ => bail!("invalid LB choice variable {id}"),
            })
        })? != 0)
    }

    pub fn assigned(&self, id: u16) -> Option<i16> {
        self.numbers.values.get(&id).map(|&v| v as i16)
    }
    pub fn string_ids(&self, id: u16) -> Option<[u16; 3]> {
        self.strings.refs.get(&id).copied()
    }
    pub(crate) fn titles(
        game: &Harmonia,
        cx: &DecodeContext,
        ids: [u16; 3],
    ) -> Result<[String; 3]> {
        let mut labels = std::array::from_fn(|_| String::new());
        if ids != [0; 3] {
            ensure!(
                game.scripts.resolve("_varstr") == Some(13),
                "LUCA title table"
            );
            let bank = strings::Strings::load(game, cx)?;
            for (label, id) in labels.iter_mut().zip(ids) {
                if id != 0 {
                    *label = bank
                        .table
                        .get(&id)
                        .filter(|s| !s.is_empty())
                        .context("missing LUCA title")?
                        .clone();
                }
            }
        }
        Ok(labels)
    }
    pub(crate) fn strings_saveable(&self) -> bool {
        self.strings.can_save()
    }

    pub(crate) fn mgna_result(&mut self, event: &Event, score: i32) -> Result<()> {
        ensure!(
            self.owns(event)
                && matches!(event.task, Some(LbTask::Mgna(0)))
                && (0..=4).contains(&score),
            "invalid MgNA result"
        );
        self.numbers.assign(&mut self.system, 6005, score)
    }
    pub(crate) fn info_selection(&mut self, event: &Event, index: usize) -> Result<()> {
        let Some(LbTask::InfoSelect(mode)) = event.task else {
            bail!("expected InfoSelect")
        };
        ensure!(
            self.owns(event) && index < if mode == 3 { 3 } else { 2 },
            "invalid InfoSelect response"
        );
        self.numbers.assign(&mut self.system, 6001, index as i32)
    }
    pub(crate) fn answer_dialog(&mut self, event: &Event, id: u16, answer: i32) -> Result<()> {
        ensure!(
            self.owns(event)
                && matches!(
                    event.operation,
                    Operation::Native {
                        opcode: 0x28 | 0x7e | crate::profile::LB_ACCESSORY,
                        ..
                    }
                ),
            "stale LUCA dialog response"
        );
        if self.game.dialect.is_none()
            && matches!(event.operation, Operation::Native { opcode: 0x28, .. })
            && let Some(flag) = self.numbers.values.get_mut(&26041)
        {
            *flag = 0;
        }
        if id != 0 {
            self.numbers.assign(&mut self.system, id, answer)?;
        }
        Ok(())
    }

    pub(crate) fn owns(&self, event: &Event) -> bool {
        self.pending.as_ref().is_some_and(|(receipt, _)| {
            Arc::ptr_eq(&event.receipt, receipt) && event.location == self.at
        })
    }

    pub(crate) fn import_system(&mut self, system: crate::save::SystemData) -> Result<()> {
        for id in 12001..=12013 {
            self.numbers
                .values
                .insert(id, i32::from(system.variable(id)?));
        }
        self.system = Some(system);
        Ok(())
    }

    pub(crate) fn finish_roll(&mut self, event: Event) -> Result<()> {
        self.complete(event)?;
        if let Some(system) = &mut self.system {
            system.completed(self.at.chapter, None, Some(100024))?;
        }
        self.numbers.assign(&mut self.system, 12001, 1)
    }

    pub fn complete(&mut self, event: Event) -> Result<()> {
        let (_, next) = self.pending.as_ref().context("no pending LUCA operation")?;
        ensure!(self.owns(&event), "stale LUCA completion");
        let record = self.game.record(&self.code, self.at.pc)?;
        // IMAGELOAD (0x192790), IMAGEUPDATE (0x1E9FF0) and SETCGFLAG
        // (0x156B20) consume a one-shot inhibit. Attribute 0 is absent
        // from this edition's image banks, so updates use the original ID.
        if self.lb_en() && record.opcode == crate::profile::LB_BG {
            self.numbers.assign(&mut self.system, 8001, 225)?;
        }
        let cg = match record.opcode {
            0x37 | 0x38 if record.operands.first().is_some_and(|v| (*v as i8) >= 0) => {
                let mut operands = record.operands.get(2..).context("LUCA CG operands")?;
                Some((word(&mut operands)?, true))
            }
            0x78 => {
                let mut operands = record.operands;
                let id = word(&mut operands)?;
                ensure!(operands.len() <= 1, "invalid LUCA SETCGFLAG operands");
                Some((id, operands != [0]))
            }
            _ => None,
        };
        let music_flag = if record.opcode == 0x7b {
            let mut operands = record.operands;
            let id = u32::from_le_bytes(
                operands
                    .split_off(..4)
                    .context("short LUCA SETBGMFLAG")?
                    .try_into()?,
            );
            ensure!(operands.len() <= 1, "invalid LUCA SETBGMFLAG operands");
            Some((id, operands != [0]))
        } else {
            None
        };
        if let Some(system) = &mut self.system {
            // Event.point is inherited. Only the record actually carrying the
            // point may mark it, after ownership and wait completion checks.
            let music = if record.opcode == 0x6b {
                match record.media()? {
                    crate::media::Media::Music { id, .. } if id != 0 => Some(id),
                    _ => None,
                }
            } else {
                None
            };
            system.completed(self.at.chapter, record.point, music)?;
            if let Some((id, enabled)) = music_flag {
                system.set_music(id, enabled);
            }
        }
        if let Some((id, enabled)) = cg
            && self.numbers.values.get(&30022).copied().unwrap_or(0) == 0
            && let Some(system) = &mut self.system
        {
            system.set_cg(id, enabled);
        }
        if cg.is_some()
            && let Some(inhibit) = self.numbers.values.get_mut(&30022)
        {
            *inhibit = 0;
        }
        // 0x1FBDE0 consumes these flags after capturing a complete page.
        if matches!(&event.operation, Operation::Text(line) if line.control == 11) {
            for id in [26001, 26008] {
                if let Some(flag) = self.numbers.values.get_mut(&id) {
                    *flag = 0;
                }
            }
        }
        let next = *next;
        match event.task {
            Some(LbTask::Scene(call)) if call.kind == task::Kind::Gm => {
                self.match_checkpoint(call.mode, next)
            }
            Some(LbTask::Results(_)) => self.commit_training()?,
            Some(LbTask::Popup(popup)) => {
                if let Some(actor) = popup.reset {
                    self.numbers.assign(&mut self.system, 8017 + actor, 721)?;
                    self.numbers.assign(&mut self.system, 8032 + actor, -1)?;
                }
            }
            _ => {}
        }
        self.at.pc = next;
        self.pending = None;
        Ok(())
    }

    /// Interpret until the next operation or END. IFN can query system
    /// variables, so an unavailable query must be an error, never a zero.
    pub fn run(
        &mut self,
        cx: &DecodeContext,
        mut query: impl FnMut(u16) -> Result<i32>,
    ) -> Result<Option<Event>> {
        ensure!(self.pending.is_none(), "LUCA operation still pending");
        ensure!(cx.client == self.client, "LUCA scenario client mismatch");
        if self.ended {
            return Ok(None);
        }
        // A single range command can touch thousands of cells. Charge
        // the whole write before applying it, even in a backward loop.
        let mut bulk_budget = 1usize << 20;
        for _ in 0..4096 {
            cx.check_cancelled()?;
            let mut scratch = Vec::new();
            let record = self
                .game
                .decode(&self.code, self.at.pc, &mut scratch)
                .with_context(|| format!("LUCA script {} PC {}", self.at.chapter, self.at.pc))?;
            let (line, point) = (record.line, record.point);
            let mut data = record.operands;
            let mut next = record.next;
            let mut chapter = None;
            let mut task = None;
            let operation = match record.opcode {
                crate::profile::LB_EMPTY | crate::profile::LB_EX if self.lb_en() => None,
                crate::profile::LB_NAME | crate::profile::LB_SAYA if self.lb_en() => {
                    self.strings.execute(record.opcode, data)?;
                    None
                }
                crate::profile::LB_KOEP if self.lb_en() => {
                    let slot = word(&mut data)? as i16;
                    let slot = if slot < 0 {
                        self.numbers.read_number(slot.unsigned_abs(), &mut query)?
                    } else {
                        i32::from(slot)
                    };
                    let mut operands = (slot as i16).to_le_bytes().to_vec();
                    operands.extend(data);
                    Some(Operation::Native {
                        opcode: record.opcode,
                        operands,
                    })
                }
                crate::profile::LB_ACCESSORY if self.lb_en() => {
                    let dest = word(&mut data)?;
                    let mode = word(&mut data)?;
                    let extra = if mode == 0 {
                        Some(expression::read(&mut data, &self.strings, &mut |id| {
                            self.numbers.read_number(id, &mut query)
                        })? as u8)
                    } else {
                        None
                    };
                    let cancel = if mode == 1 {
                        Some(string(&mut data)?)
                    } else {
                        None
                    };
                    let mut slots = [0u8; 3];
                    for (slot, id) in slots.iter_mut().zip([6411, 6426, 6441]) {
                        *slot = self.numbers.read_number(id, &mut query)? as u8;
                    }
                    let operands = self
                        .battle
                        .accessory_options(&self.game, dest, slots, extra, cancel, cx)?;
                    Some(Operation::Native {
                        opcode: record.opcode,
                        operands,
                    })
                }
                crate::profile::LB_BATTLE if self.lb_en() => {
                    let selector = word(&mut data)?;
                    let mut operands = selector.to_le_bytes().to_vec();
                    if matches!(selector, 101..=103) {
                        if selector == 101 {
                            operands.extend(word(&mut data)?.to_le_bytes());
                        }
                        let mut lines = [string(&mut data)?, string(&mut data)?];
                        while !data.is_empty() {
                            let actor = expression::read(&mut data, &self.strings, &mut |id| {
                                self.numbers.read_number(id, &mut query)
                            })?;
                            // 0x56C1A0 case 103 expands decimal digits in the two
                            // languages, while 101/102 substitute an actor name.
                            let names = if selector == 103 {
                                let en = actor.to_string();
                                let ja = en
                                    .chars()
                                    .map(|c| {
                                        if c.is_ascii_digit() {
                                            char::from_u32(c as u32 + 0xfee0).unwrap_or(c)
                                        } else {
                                            c
                                        }
                                    })
                                    .collect();
                                [ja, en]
                            } else {
                                self.battle.names(actor, cx)?
                            };
                            for (line, name) in lines.iter_mut().zip(names) {
                                line.push_str(&name);
                                line.push_str(&string(&mut data)?);
                            }
                        }
                        for line in lines {
                            crate::profile::put_string(&mut operands, &line)?;
                        }
                    } else if matches!(selector, 113 | 114 | 300..=302 | 400 | 410 | 420) {
                        while !data.is_empty() {
                            let v = expression::read(&mut data, &self.strings, &mut |id| {
                                self.numbers.read_number(id, &mut query)
                            })?;
                            operands.extend(v.to_le_bytes());
                        }
                    } else {
                        operands.extend(data);
                    }
                    Some(Operation::Native {
                        opcode: record.opcode,
                        operands,
                    })
                }
                opcode @ (crate::profile::LB_PT
                | crate::profile::LB_PTFUNC
                | crate::profile::LB_GMFUNC
                | crate::profile::LB_LBFUNC)
                    if self.lb_en() =>
                {
                    // Resolve expressions on the VM owner before handing off.
                    // Keep the selector a word and each expression a signed dword.
                    let mut operands = Vec::new();
                    if opcode != crate::profile::LB_PT {
                        operands.extend(word(&mut data)?.to_le_bytes());
                    }
                    while !data.is_empty() {
                        let value = expression::read(&mut data, &self.strings, &mut |id| {
                            self.numbers.read_number(id, &mut query)
                        })
                        .with_context(|| {
                            format!(
                                "LUCA lb_en game expression script {} PC {}",
                                self.at.chapter, self.at.pc
                            )
                        })?;
                        operands.extend(value.to_le_bytes());
                    }
                    if self.game_call(opcode, &operands, cx).with_context(|| {
                        format!("LUCA lb_en script {} PC {}", self.at.chapter, self.at.pc)
                    })? {
                        None
                    } else {
                        Some(Operation::Native { opcode, operands })
                    }
                }
                crate::profile::LB_BTFUNC if self.lb_en() => {
                    self.battle
                        .function(&self.game, &mut self.numbers, data, &mut query, cx)
                        .with_context(|| {
                            format!(
                                "LUCA lb_en BTFUNC script {} PC {}",
                                self.at.chapter, self.at.pc
                            )
                        })?;
                    None
                }
                crate::profile::LB_TASK if self.lb_en() => {
                    if self.task_table.is_none() {
                        self.task_table = Some(self.game.task_table(cx).with_context(|| {
                            format!(
                                "LUCA lb_en script {} PC {} TASK",
                                self.at.chapter, self.at.pc
                            )
                        })?);
                    }
                    task = Some(
                        LbTask::resolve(self.task_table.as_deref(), data, self.at.pc)
                            .with_context(|| format!("LUCA lb_en script {}", self.at.chapter))?,
                    );
                    if let Some(LbTask::Scene(call)) = &mut task {
                        call.evaluate(self, &mut query)?;
                    }
                    Some(Operation::Native {
                        opcode: record.opcode,
                        operands: record.operands.to_vec(),
                    })
                }
                // 0x516FA6/0x516FEA reset the first background record
                // and install a 16-bit image. 8001 stores the signed word.
                crate::profile::LB_BG | crate::profile::LB_RESTORE_BG if self.lb_en() => {
                    let id = if record.opcode == crate::profile::LB_BG {
                        225
                    } else {
                        self.numbers.read_number(8001, &mut query)? as u16
                    };
                    Some(Operation::Media(crate::media::Media::Image(
                        crate::media::ImageLoad {
                            slot: 0,
                            mode: 0,
                            id,
                            options: vec![],
                        },
                    )))
                }
                crate::profile::CLEAR_CALLS if self.game.dialect.is_some() => {
                    // 0x515190 case 64 pops a signed count, default zero.
                    let n = if self.lb_en() {
                        if data.is_empty() {
                            0
                        } else {
                            (word(&mut data)? as i16).max(0) as usize
                        }
                    } else {
                        self.returns.len()
                    };
                    self.drop_calls(n);
                    None
                }
                0x00 | 0x01 | 0x03..=0x0a | 0x0d | 0x0e => {
                    self.numbers.execute(
                        &mut self.system,
                        record.opcode,
                        data,
                        &self.strings,
                        &mut bulk_budget,
                        &mut query,
                    )?;
                    None
                }
                0x0b | 0x0c | 0x1d | 0x1e => {
                    self.strings.execute(record.opcode, data)?;
                    None
                }
                0x0f => {
                    next = destination(data, &self.boundaries)?;
                    None
                }
                0x10 => {
                    // 0x1880F8: zero-based (chapter name, PC) pairs.
                    // Negative selectors receive a single +256 adjustment.
                    let mut selector = expression::read(&mut data, &self.strings, &mut |id| {
                        self.numbers.read_number(id, &mut query)
                    })?;
                    if selector < 0 {
                        selector += 256;
                    }
                    while selector >= 0 && !data.is_empty() {
                        let name = string(&mut data)?;
                        let raw = data
                            .split_off(..4)
                            .context("truncated LUCA ONGOTO target")?;
                        if selector == 0 {
                            // LB_EN 0x4894A0 case 15 also falls through on PC zero.
                            let target = i32::from_le_bytes(raw.try_into()?);
                            if target > 0 || (target == 0 && !self.lb_en()) {
                                if name.is_empty() {
                                    next = destination(raw, &self.boundaries)?;
                                } else {
                                    let id = self
                                        .game
                                        .scripts
                                        .resolve(&name)
                                        .filter(|id| {
                                            self.game.dialect.is_some() || CHAPTERS.contains(id)
                                        })
                                        .context("LUCA ONGOTO chapter")?;
                                    let code = self.game.chapter(id, cx)?;
                                    let map = self.game.boundaries(&code)?;
                                    next = destination(raw, &map)?;
                                    chapter = Some((id, code, map));
                                }
                            }
                            break;
                        }
                        selector -= 1;
                    }
                    None
                }
                // Win64 0x187780 cases 17 and 22 save the next byte
                // PC. 0x1A9D60 reads the signed label before the target.
                0x11 => {
                    let label = word(&mut data)? as i16;
                    ensure!(label >= 0, "unsupported LUCA host callback return");
                    ensure!(self.returns.len() < 8, "LUCA return stack overflow");
                    ensure!(
                        record.next < self.code.len(),
                        "LUCA GOSUB without fallthrough"
                    );
                    next = destination(data, &self.boundaries)?;
                    self.push_call(
                        Location {
                            chapter: self.at.chapter,
                            pc: record.next,
                        },
                        label,
                        &[],
                    );
                    None
                }
                0x12 | 0x13 => {
                    let value = expression::read(&mut data, &self.strings, &mut |id| {
                        self.numbers.read_number(id, &mut query)
                    })?;
                    let target = destination(data, &self.boundaries)?;
                    if (value == 0) == (record.opcode == 0x13) {
                        next = target;
                    }
                    None
                }
                // A negative RETURN selector discards the stack and
                // falls through instead of taking the saved branch.
                0x14 | 0x17
                    if self.lb_en()
                        && data.len() == 2
                        && (i16::from_le_bytes([data[0], data[1]]) < 0) =>
                {
                    self.drop_calls(self.returns.len());
                    None
                }
                0x14 | 0x17 if !self.returns.is_empty() => {
                    if self.lb_en() && data.len() == 2 {
                        word(&mut data)?;
                    }
                    ensure!(data.is_empty(), "LUCA RETURN operands");
                    let (at, _) = *self.returns.last().context("missing LUCA return")?;
                    if at.chapter != self.at.chapter {
                        let code = self.game.chapter(at.chapter, cx)?;
                        let map = self.game.boundaries(&code)?;
                        ensure!(map.get(at.pc / 2) == Some(&true), "invalid LUCA return");
                        chapter = Some((at.chapter, code, map));
                    }
                    next = at.pc;
                    self.drop_calls(1);
                    None
                }
                0x15 | 0x16 => {
                    let call = if record.opcode == 0x16 {
                        ensure!(
                            self.returns.len() < (if self.lb_en() { 7 } else { 8 })
                                && record.next < self.code.len(),
                            "invalid LUCA FARCALL stack"
                        );
                        let label = word(&mut data)? as i16;
                        ensure!(label >= 0, "unsupported LUCA host callback return");
                        Some(label)
                    } else {
                        None
                    };
                    let name = string(&mut data)?;
                    let id = self
                        .game
                        .scripts
                        .resolve(&name)
                        .filter(|id| self.game.dialect.is_some() || CHAPTERS.contains(id))
                        .context("LUCA chapter name")?;
                    let code = self.game.chapter(id, cx)?;
                    let map = self.game.boundaries(&code)?;
                    let mut args = Vec::new();
                    next = if self.lb_en() && call.is_some() {
                        let pc = destination(
                            data.split_off(..4).context("missing LB_EN FARCALL PC")?,
                            &map,
                        )?;
                        // 0x515190 uses the table at 0x79B260. Evaluate all
                        // expressions before replacing any argument slot.
                        while !data.is_empty() {
                            ensure!(args.len() < 10, "too many LB_EN arguments");
                            args.push(expression::read(&mut data, &self.strings, &mut |id| {
                                self.numbers.read_number(id, &mut query)
                            })?);
                        }
                        pc
                    } else if data.is_empty() {
                        0
                    } else {
                        destination(data, &map)?
                    };
                    if let Some(label) = call {
                        self.push_call(
                            Location {
                                chapter: self.at.chapter,
                                pc: record.next,
                            },
                            label,
                            &args,
                        );
                    }
                    chapter = Some((id, code, map));
                    None
                }
                // Both return opcodes stop the top-level scenario on
                // an empty stack (0x187780, shared exit with END).
                0x14 | 0x17 | 0x19 => {
                    if self.lb_en() && record.opcode != 0x19 && data.len() == 2 {
                        word(&mut data)?;
                    }
                    ensure!(data.is_empty(), "LUCA termination operands");
                    if let Some(system) = &mut self.system {
                        system.completed(self.at.chapter, record.point, None)?;
                    }
                    self.ended = true;
                    return Ok(None);
                }
                0x1f if self.system.is_some() => {
                    self.system.as_mut().unwrap().arflag(data)?;
                    None
                }
                0x21..=0x23 => {
                    self.tables.register(record.opcode, data)?;
                    None
                }
                0x7d => {
                    self.last_print = Some(print::format(data, &self.strings, |id| {
                        self.numbers.read_number(id, &mut query)
                    })?);
                    None
                }
                // 0x1D7320 marks the displayed records. Completed rows
                // already own their individual read bits in this VM.
                0x27 if data.is_empty() => None,
                // Cases 68/69 consume two selectors and RGB with zero
                // defaults. This executable never commits a colour change.
                0x5e | 0x5f if data.len() <= 5 => None,
                // Win64 0x189E40 cases 84/85/102/105/106 return success
                // without reading operands or dispatching any device work.
                0x6e | 0x6f | 0x80 | 0x83 | 0x84 => None,
                0x24 | 0x2b => {
                    let mut line = record.dialogue()?.context("LUCA message")?;
                    if self.lb_en() {
                        for text in &mut line.text[..2] {
                            self.strings.caption(text, &mut |id| {
                                self.numbers.read_number(id, &mut query)
                            })?;
                        }
                        line.text[2] = line.text[0].clone();
                    }
                    Some(Operation::Text(line))
                }
                0x2d => {
                    ensure!(
                        matches!(data.len(), 2 | 8),
                        "unsupported LUCA LOG_END layout"
                    );
                    let mode = word(&mut data)? as i16;
                    let mut timing_ms = [0; 3];
                    if !data.is_empty() {
                        for value in &mut timing_ms {
                            *value = word(&mut data)? as i16;
                        }
                    }
                    Some(Operation::LogEnd { mode, timing_ms })
                }
                0x48 => {
                    let ticks = if data.is_empty() {
                        -1
                    } else {
                        word(&mut data)? as i16
                    };
                    ensure!(data.is_empty(), "unsupported LUCA WAIT options");
                    Some(Operation::Wait(ticks))
                }
                0x3f if matches!(data.len(), 2 | 4 | 12 | 14 | 21) => {
                    Some(Operation::Scene(record.scene()?))
                }
                0x35 | 0x3a | 0x3e | 0x4a => Some(Operation::Scene(record.scene()?)),
                0x37 | 0x38 | 0x6b | 0x71 | 0x87 => Some(Operation::Media(record.media()?)),
                opcode => Some(Operation::Native {
                    opcode,
                    operands: data.to_vec(),
                }),
            };
            self.line = line.or(self.line);
            self.point = point.or(self.point);
            if let Some(operation) = operation {
                if let Some(LbTask::Popup(popup)) = &mut task {
                    popup.resolve(
                        &mut self.battle,
                        &self.game,
                        &self.numbers,
                        &self.strings,
                        cx,
                    )?;
                }
                let mut event = self.suspend(operation, next);
                event.task = task;
                return Ok(Some(event));
            }
            if let Some(system) = &mut self.system {
                system.completed(self.at.chapter, point, None)?;
            }
            if let Some((id, code, map)) = chapter {
                self.at.chapter = id;
                self.code = code;
                self.boundaries = map;
                self.point = None;
                self.line = None;
            }
            self.at.pc = next;
        }
        bail!("LUCA instruction budget exhausted at {:?}", self.at)
    }
}
