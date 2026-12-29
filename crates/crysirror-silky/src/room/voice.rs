//! Schedule dialogue events on the message clock. Resources belong to the
//! scoped loader; only the semantic cursor and in-flight fade enter SK02.
mod format;
#[cfg(test)]
mod tests;

use super::{MessageFace, Room, Value};
use crate::profile::{check_asset, cut_in_bounds, read, resource_name};
use anyhow::{Context, Result, ensure};
use crysirror_core::service::ClientStorage;
use format::{Effect, Event, PortraitCue};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;

const EXIT_STEPS: u8 = 12;
const STANDING_KEYS: [u16; 9] = [32, 35, 34, 36, 38, 39, 40, 37, 41];

fn clear_standing_records(room: &mut Room, plane: u16) -> Result<()> {
    for group in STANDING_KEYS {
        room.vm.vars.replace_record(group, plane, None)?;
    }
    Ok(())
}

#[derive(Serialize, Deserialize)]
pub(crate) struct VoiceTrack {
    member: String,
    digest: [u8; 32],
    elapsed_ms: u64,
    applied: Vec<bool>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    fades: BTreeMap<usize, u8>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    message_fade: Option<VoiceFaceFade>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    standing_step: Option<u8>,
    #[serde(skip)]
    events: Vec<Event>,
    #[serde(skip)]
    last_tick: Option<u64>,
    #[serde(skip)]
    handoff_clock: crate::motion::EffectClock,
}

#[derive(Serialize, Deserialize)]
struct VoiceFaceFade {
    event: usize,
    step: u8,
    steps: u8,
}

impl VoiceTrack {
    // The exit moves the player, not the authored camera or its saved offset.
    // The native task interpolates signed deltas towards zero (0x43f7d0).
    pub(crate) fn standing_exit(&self) -> Option<(i32, u8)> {
        let step = self.standing_step?;
        let (_, event) = format::standing_exit(&self.events)?;
        let Effect::StandingExit { plane, .. } = event.effect else {
            return None;
        };
        let dx = match plane {
            1 => -48,
            2 => 48,
            _ => 0,
        };
        Some((
            dx * i32::from(step) / i32::from(EXIT_STEPS),
            255 - (255 * u16::from(step) / u16::from(EXIT_STEPS)) as u8,
        ))
    }

    pub(crate) fn transfers_speech(&self) -> bool {
        format::standing_exit(&self.events).is_some()
    }

    // The CSV worker can finish after the VO member has been attached. The
    // voice and its transferred cursor share their first presentation tick.
    pub(crate) fn waiting_for_speech(&self) -> bool {
        self.last_tick.is_none() && self.transfers_speech()
    }

    // Validate both ends before changing the scene, consuming a link or
    // admitting a detached SK02. A nameless cue never supplies a new model.
    pub(super) fn validate_handoff(&self, room: &Room) -> Result<()> {
        let Some((i, exit)) = format::standing_exit(&self.events) else {
            return Ok(());
        };
        let Effect::StandingExit { plane, scale } = exit.effect else {
            anyhow::bail!("missing VO exit state");
        };
        let link = exit.next.context("missing VO message target")?;
        let Effect::Portrait(target) = &self.events[link].effect else {
            anyhow::bail!("missing VO message portrait");
        };
        let banks = target.model_banks()?;
        let gone = self.applied[i];
        let shown = self.message_fade.is_some() || self.applied[link];
        let vars = &room.vm.vars;
        let slot = plane as u16;
        ensure!(
            room.retained_lip_banks.as_ref() == Some(&banks)
                && room
                    .retained_lip_curve
                    .as_deref()
                    .and_then(|s| s.strip_suffix(".CSV"))
                    == self.member.strip_suffix(".VO"),
            "VO speech source does not belong to the standing pair"
        );
        ensure!(
            room.standing_change.is_none()
                && room.scene.cg_load_pc.is_none()
                && room.scene.standing_plane == plane as u8
                && room.scene.scale == scale
                && room.outgoing_face.is_none(),
            "incompatible VO standing plane {plane}"
        );
        if gone {
            ensure!(
                room.model.is_none()
                    && room.scene.portrait.is_none()
                    && STANDING_KEYS
                        .iter()
                        .all(|&g| vars.record(g, slot).is_none()),
                "retired VO plane still present"
            );
        } else {
            let (_, model) = room
                .model
                .as_ref()
                .filter(|(p, _)| *p == plane)
                .context("missing VO standing plane")?;
            model.validate()?;
            let mut derived = room.scene.clone();
            model.publish(&mut derived);
            ensure!(
                model.uses(&banks)
                    && derived == room.scene
                    && !shown
                    && matches!(vars.record(32, slot),
                        Some([Value::Bytes(a), Value::Bytes(b), Value::Int(p), Value::Int(s)])
                        if *p == plane && *s == i32::from(scale)
                            && a.eq_ignore_ascii_case(&target.banks[0])
                            && b.eq_ignore_ascii_case(&target.banks[1])),
                "VO standing banks do not match the source plane"
            );
        }
        if shown {
            let face = room
                .message_face
                .as_ref()
                .context("missing VO destination")?;
            let mut expected = MessageFace::new(banks, room.face_generation);
            target.show_message(&mut expected, room.vm.pc)?;
            ensure!(
                face.visible
                    && face.generation == room.face_generation
                    && face.scene == expected.scene
                    && (0..2).all(|b| face.bank_scene(b) == expected.bank_scene(b)),
                "invalid VO destination"
            );
        } else {
            ensure!(
                room.message_face.is_none() && room.face_generation < u64::MAX,
                "VO standing exit requires an available message player"
            );
        }
        // Early acknowledgement may collapse both links into a single call.
        // Reserve space for all terminal records before clearing the old keys.
        let freed = STANDING_KEYS
            .iter()
            .filter(|&&g| vars.record(g, slot).is_some())
            .count()
            + (90..=96).filter(|&g| vars.record(g, 0).is_some()).count();
        let needed = 1 + [
            target.face,
            target.arm,
            target.blush,
            target.pose,
            target.idle,
        ]
        .iter()
        .filter(|&&v| v != -1)
        .count();
        ensure!(
            vars.record_space() + freed >= needed,
            "VO record capacity exceeded"
        );
        Ok(())
    }

    pub(super) fn has_message_crossfade(&self) -> bool {
        self.message_fade
            .as_ref()
            .is_some_and(|fade| fade.steps == 8 && (1..8).contains(&fade.step))
    }

    pub(crate) fn message_alpha(&self) -> Option<u8> {
        let fade = self.message_fade.as_ref()?;
        (255 * u16::from(fade.step))
            .checked_div(u16::from(fade.steps))
            .map(|alpha| alpha as u8)
    }
    pub(super) fn member(&self) -> &str {
        &self.member
    }

    pub(super) fn from_bytes(member: String, bytes: &[u8]) -> Result<Self> {
        let events = format::parse(bytes).with_context(|| format!("dialogue track {member}"))?;
        Ok(Self {
            member,
            digest: Sha256::digest(bytes).into(),
            elapsed_ms: 0,
            applied: vec![false; events.len()],
            fades: BTreeMap::new(),
            message_fade: None,
            standing_step: None,
            events,
            last_tick: None,
            handoff_clock: Default::default(),
        })
    }

    pub(crate) fn load(storage: &dyn ClientStorage, member: String) -> Result<Self> {
        check_asset(&member, "data", ".VO")?;
        let bytes = read(storage, &member, format::BYTE_LIMIT as u64)?;
        let track = Self::from_bytes(member, &bytes)?;
        for event in &track.events {
            if let Effect::Background { asset, .. } = &event.effect {
                let bounds = cut_in_bounds(storage, asset)
                    .with_context(|| format!("VO background {asset}"))?;
                ensure!(
                    bounds == [0, 0, 1280, 720],
                    "unsupported partial VO background {asset}"
                );
            }
        }
        Ok(track)
    }

    pub(super) fn rebind(&mut self, storage: &dyn ClientStorage) -> Result<()> {
        self.bind_source(Self::load(storage, self.member.clone())?)
    }

    pub(super) fn bind_source(&mut self, source: Self) -> Result<()> {
        ensure!(
            self.member == source.member
                && self.digest == source.digest
                && self.applied.len() == source.events.len(),
            "VO checkpoint source mismatch"
        );
        let enabled = crate::voice_events::enabled(&source.events, &self.applied);
        // An applied forward link activates its target within the same scan.
        // A target earlier in the table may still be waiting for the next tick.
        let mut scanned: Vec<_> = source.events.iter().map(|event| event.enabled).collect();
        for (i, &done) in self.applied.iter().enumerate() {
            let event = &source.events[i];
            let due = self.elapsed_ms >= u64::from(event.time);
            if done && let Some(next) = event.next {
                scanned[next] = true;
            }
            // History can capture an unstarted track before its first tick.
            if !done && scanned[i] && due && self.elapsed_ms != 0 {
                ensure!(
                    self.fades.contains_key(&i)
                        || matches!(event.effect, Effect::StandingExit { .. })
                            && self.standing_step.is_some()
                        || self
                            .message_fade
                            .as_ref()
                            .is_some_and(|fade| fade.event == i),
                    "missing VO progress at record {i}"
                );
            }
            ensure!(!done || enabled[i] && due, "invalid consumed VO record {i}");
            if done && matches!(event.effect, Effect::Background { .. }) {
                // Twelve distinct ticks are required, even at 1 ms intervals.
                ensure!(
                    self.elapsed_ms - u64::from(event.time) >= 11,
                    "premature VO background completion at record {i}"
                );
            }
        }
        for (&i, &alpha) in &self.fades {
            let event = source
                .events
                .get(i)
                .context("saved VO fade index out of range")?;
            ensure!(
                matches!(event.effect, Effect::Background { .. })
                    && enabled[i]
                    && !self.applied[i]
                    && u64::from(event.time) <= self.elapsed_ms
                    && alpha > 0
                    && alpha < 255
                    && alpha % 22 == 0
                    && u64::from(alpha / 22 - 1) <= self.elapsed_ms - u64::from(event.time),
                "invalid saved VO fade at record {i}"
            );
        }
        if let Some(fade) = &self.message_fade {
            let i = fade.event;
            let event = source
                .events
                .get(i)
                .context("saved VO portrait fade index out of range")?;
            ensure!(
                matches!(&event.effect, Effect::Portrait(cue) if cue.message_window)
                    && enabled[i]
                    && !self.applied[i]
                    && u64::from(event.time) <= self.elapsed_ms
                    && matches!(fade.steps, 8 | 16)
                    && fade.step > 0
                    && fade.step < fade.steps
                    && u64::from(fade.step - 1) <= self.elapsed_ms - u64::from(event.time),
                "invalid saved VO portrait fade"
            );
        }
        if let Some((i, exit)) = format::standing_exit(&source.events) {
            let at = u64::from(exit.time);
            let end = at + u64::from(EXIT_STEPS - 1);
            let link = exit.next.context("missing message link")?;
            let start = end.max(u64::from(source.events[link].time));
            ensure!(
                self.standing_step
                    .is_none_or(|n| (1..EXIT_STEPS).contains(&n)
                        && !self.applied[i]
                        && self.elapsed_ms >= at + u64::from(n - 1))
                    && (!self.applied[i] || self.elapsed_ms >= end)
                    && self.message_fade.as_ref().is_none_or(|f| f.event == link
                        && f.steps == 16
                        && self.elapsed_ms >= start + u64::from(f.step - 1))
                    && (!self.applied[link] || self.elapsed_ms >= start + 15),
                "invalid saved VO standing handoff progress"
            );
        } else {
            ensure!(self.standing_step.is_none(), "unexpected VO standing exit");
        }
        self.events = source.events;
        Ok(())
    }

    pub(crate) fn background_layer(&self) -> Option<(&str, u8)> {
        // Surface 6 can already bind its incoming image while still invisible.
        let enabled = crate::voice_events::enabled(&self.events, &self.applied);
        self.events
            .iter()
            .enumerate()
            .rev()
            .find_map(|(i, event)| match &event.effect {
                Effect::Background { asset, .. } if enabled[i] && !self.applied[i] => {
                    Some((asset.as_str(), self.fades.get(&i).copied().unwrap_or(0)))
                }
                _ => None,
            })
    }

    fn apply(&mut self, room: &mut Room, i: usize, finish: bool, events: &[Event]) -> Result<()> {
        let record = finish || events[i].next.is_some();
        match &events[i].effect {
            Effect::StandingExit { plane, .. } => {
                let step = self.standing_step.unwrap_or(0) + 1;
                if !finish && step < EXIT_STEPS {
                    self.standing_step = Some(step);
                    return Ok(());
                }
                // 0x468960 clears only the departing plane. Do not generate
                // new bank records, reset the voice or detach the page's CSV.
                clear_standing_records(room, *plane as u16)?;
                room.retire_standing();
                self.standing_step = None;
            }
            Effect::Background { asset, .. } => {
                let alpha = self.fades.get(&i).copied().unwrap_or(0).saturating_add(22);
                if !finish && alpha < 255 {
                    self.fades.insert(i, alpha);
                    return Ok(());
                }
                // Commit fallible LIB writes before publishing a one-shot effect.
                if record {
                    Self::record(room, i, events)?;
                }
                room.gallery_requests.push(asset.clone());
                room.scene.background = asset.clone();
                room.revealed_strips.clear();
                self.fades.remove(&i);
            }
            Effect::Portrait(cue) => {
                if cue.message_window && room.bind_message_face(cue.model_banks()?)? {
                    self.message_fade = Some(VoiceFaceFade {
                        event: i,
                        step: 0,
                        steps: if room.outgoing_face.is_some() { 8 } else { 16 },
                    });
                }
                cue.show(room)?;
                if let Some(fade) = self.message_fade.as_mut()
                    && fade.event == i
                    && !finish
                    && fade.step + 1 < fade.steps
                {
                    fade.step += 1;
                    return Ok(());
                }
                if record {
                    Self::record(room, i, events)?;
                }
                if self
                    .message_fade
                    .as_ref()
                    .is_some_and(|fade| fade.event == i)
                {
                    room.outgoing_face = None;
                    self.message_fade = None;
                }
            }
        }
        self.applied[i] = true;
        Ok(())
    }

    fn record(room: &mut Room, i: usize, events: &[Event]) -> Result<()> {
        match &events[i].effect {
            Effect::Background { member, .. } => {
                room.vm.vars.clear_record_group(3);
                room.vm.vars.clear_record_group(4);
                room.vm
                    .vars
                    .replace_record(3, 0, Some(vec![Value::Bytes(member.clone())]))
            }
            Effect::Portrait(cue) => cue.record(room),
            Effect::StandingExit { plane, .. } => clear_standing_records(room, *plane as u16),
        }
    }

    // Each of the two linked players starts a fresh timer task. Poll the
    // original rate only during a fade, never while waiting for an absolute
    // speech deadline. A late scan still visits each record at most once.
    fn handoff_step(&self) -> Option<u8> {
        self.standing_step.or_else(|| {
            self.message_fade
                .as_ref()
                .filter(|_| self.transfers_speech())
                .map(|fade| fade.step)
        })
    }

    fn anchor_fade(&mut self, step: u8) {
        self.handoff_clock = Default::default();
        self.handoff_clock
            .advance(self.elapsed_ms, u32::from(step), u32::MAX, false);
    }

    fn fade_due(&mut self) -> bool {
        let Some(step) = self.handoff_step() else {
            return true;
        };
        let step = u32::from(step);
        let due = self
            .handoff_clock
            .advance(self.elapsed_ms, step, u32::MAX, false);
        if due > step + 2 {
            // Integer timestamps can straddle two timer boundaries. Keep
            // one pending update for that jitter, but rebase longer stalls.
            self.anchor_fade((step + 1) as u8);
        }
        due > step
    }

    fn advance(&mut self, room: &mut Room, finish: bool) -> Result<bool> {
        if finish {
            self.validate_handoff(room)?;
        }
        let events = std::mem::take(&mut self.events);
        let changed = crate::voice_events::schedule(
            &events,
            &self.applied.clone(),
            self.elapsed_ms,
            finish,
            |i, done, exit| {
                if !done {
                    self.apply(room, i, exit, &events)?;
                } else if exit && events[i].next.is_none() {
                    Self::record(room, i, &events)?;
                }
                Ok(self.applied[i])
            },
        );
        self.events = events;
        let changed = changed?;
        if changed && let Some(page) = &mut room.page {
            page.scene = room.scene.clone();
        }
        Ok(changed)
    }
}

impl PortraitCue {
    fn model_banks(&self) -> Result<[String; 2]> {
        Ok([
            resource_name(&self.banks[0], "data", ".PSB")?,
            resource_name(&self.banks[1], "data", ".PSB")?,
        ])
    }

    fn show_message(&self, face: &mut MessageFace, pc: usize) -> Result<()> {
        face.visible = true;
        if self.face >= 0 {
            face.models.cue_expression(self.face, self.blush)?;
        }
        if self.arm >= 0 {
            face.models.arm(self.arm)?;
        }
        face.publish_expression();
        if let Ok(action) = usize::try_from(self.pose)
            && face.scene.pose != Some(action)
        {
            face.scene.pose = Some(action);
            face.scene.pose_pc = Some(pc);
            face.scene.idle = None;
            face.scene.idle_pc = None;
        }
        if let Ok(idle) = usize::try_from(self.idle) {
            face.scene.idle = Some(idle);
            face.scene.idle_pc = Some(pc);
        }
        Ok(())
    }

    fn show(&self, room: &mut Room) -> Result<()> {
        if self.message_window {
            let face = room
                .message_face
                .as_mut()
                .context("message VO without a loaded portrait")?;
            return self.show_message(face, room.vm.pc);
        }
        let banks = self.model_banks()?;
        if !room
            .model
            .as_ref()
            .is_some_and(|(p, m)| *p == self.plane && m.uses(&banks))
        {
            room.model = Some((self.plane, crate::story::StandingModels::new(banks)));
            room.scene.standing_offset = [0, 0];
            room.scene.pose = None;
            room.scene.idle = None;
            room.scene.pose_pc = None;
            room.scene.idle_pc = None;
        }
        let model = &mut room.model.as_mut().unwrap().1;
        room.scene.standing_plane = self.plane as u8;
        room.scene.scale = self.scale;
        if self.face >= 0 {
            model.cue_expression(self.face, self.blush)?;
        }
        if self.arm >= 0 {
            model.arm(self.arm)?;
        }
        model.publish(&mut room.scene);
        if let Ok(pose) = usize::try_from(self.pose)
            && room.scene.pose != Some(pose)
        {
            room.scene.pose = Some(pose);
            room.scene.pose_pc = Some(room.vm.pc);
            room.scene.idle = None;
            room.scene.idle_pc = None;
        }
        if let Ok(idle) = usize::try_from(self.idle)
            && room.scene.idle != Some(idle)
        {
            room.scene.idle = Some(idle);
            room.scene.idle_pc = Some(room.vm.pc);
        }
        Ok(())
    }

    // Native 0x468960 replaces the per-plane LIB records as each link is
    // retired. The argument order is specific to each service 27 key.
    fn record(&self, room: &mut Room) -> Result<()> {
        use Value::Int;
        if self.message_window {
            let vars = &mut room.vm.vars;
            // The native type-4 writer rebuilds keys 90..96 at slot zero.
            for group in 90..=96 {
                vars.replace_record(group, 0, None)?;
            }
            vars.replace_record(
                90,
                0,
                Some(self.banks.iter().cloned().map(Value::Bytes).collect()),
            )?;
            for (group, value) in [
                (91, self.face),
                (93, self.arm),
                (92, self.blush),
                (94, self.pose),
                (95, self.idle),
            ] {
                if value != -1 {
                    vars.replace_record(group, 0, Some(vec![Int(value)]))?;
                }
            }
            return Ok(());
        }
        let plane = self.plane as u16;
        clear_standing_records(room, plane)?;
        let vars = &mut room.vm.vars;
        vars.replace_record(
            32,
            plane,
            Some(vec![
                Value::Bytes(self.banks[0].clone()),
                Value::Bytes(self.banks[1].clone()),
                Int(self.plane),
                Int(i32::from(self.scale)),
            ]),
        )?;
        for (group, value, args) in [
            (36, self.face, [self.face, self.plane]),
            (38, self.arm, [self.plane, self.arm]),
            (40, self.blush, [self.blush, self.arm]),
            (37, self.pose, [self.plane, self.pose]),
            (39, self.idle, [self.plane, self.idle]),
        ] {
            if value >= 0 {
                vars.replace_record(group, plane, Some(args.into_iter().map(Int).collect()))?;
            }
        }
        Ok(())
    }
}

// Match the argument suffix of 29/1007/0, including the compiled group sum.
fn is_voice_load(script: &super::Module, pc: usize, end: usize) -> Result<bool> {
    let (mode, at) = script.fetch(pc)?;
    if !mode.int(0) || at >= end {
        return Ok(false);
    }
    let (group, at) = script.fetch(at)?;
    let at = if group.int(1007) {
        at
    } else {
        let (delta, at) = script.fetch(at)?;
        let (add, at) = script.fetch(at)?;
        if group.op != 0x32
            || delta.op != 0x32
            || add.op != 0x34
            || group.integer.wrapping_add(delta.integer) != 1007
        {
            return Ok(false);
        }
        at
    };
    let (id, at) = script.fetch(at)?;
    Ok(id.int(29) && at < end && script.fetch(at)?.0.op == 0x18)
}

impl Room {
    // A suspended VO read is not a hide command. Keep just the plane still
    // owned by the scenario. Once decoded, the handoff also waits for its CSV.
    pub(crate) fn holds_voice_standing(&self, shown: Option<&str>, loading: bool) -> bool {
        shown.is_some()
            && self.model.is_some()
            && self.scene.portrait.as_deref() == shown
            && self.standing_change.is_none()
            && self.scene.cg_load_pc.is_none()
            && (matches!(self.wait, super::Wait::LoadVoice(_))
                || loading
                    && self
                        .voice_track
                        .as_ref()
                        .is_some_and(VoiceTrack::waiting_for_speech))
    }

    // Both players consume one recording. Check the detached page's samples
    // against the mounted curve before installing the saved cursor.
    pub(super) fn check_transferred_curve(&self, storage: &dyn ClientStorage) -> Result<()> {
        if self
            .voice_track
            .as_ref()
            .is_some_and(VoiceTrack::transfers_speech)
        {
            let page = self.page.as_ref().context("missing VO speech page")?;
            let path = self
                .retained_lip_curve
                .as_deref()
                .context("missing VO curve")?;
            check_asset(path, "data", ".CSV")?;
            ensure!(
                page.lip_curve.is_none()
                    && page.mouth
                        == crate::story::parse_mouth_curve(&read(storage, path, 128 << 10)?)?,
                "saved VO speech curve mismatch"
            );
        }
        Ok(())
    }

    // A standing exit hands the current speech to a known destination. Only
    // prepare those banks; do not activate the link or allocate a generation.
    pub(crate) fn voice_message_banks(&self) -> Result<Option<[String; 2]>> {
        let Some(track) = &self.voice_track else {
            return Ok(None);
        };
        if track.message_fade.is_some() {
            return Ok(None);
        }
        if let Some((_, exit)) = format::standing_exit(&track.events)
            && let Some(link) = exit.next
            && !track.applied[link]
            && let Effect::Portrait(cue) = &track.events[link].effect
        {
            return Ok(Some(cue.model_banks()?));
        }
        let enabled = crate::voice_events::enabled(&track.events, &track.applied);
        track
            .events
            .iter()
            .enumerate()
            .filter_map(|(i, event)| {
                let Effect::Portrait(cue) = &event.effect else {
                    return None;
                };
                (enabled[i] && !track.applied[i] && cue.message_window).then_some((event.time, cue))
            })
            .min_by_key(|(time, _)| *time)
            .map(|(_, cue)| cue.model_banks())
            .transpose()
    }

    // A type-3 expression can change the PSB on the same plane. Warm only
    // the other bank of this pair. The event still owns the actual switch.
    pub(crate) fn voice_standing_bank(&self, shown: Option<&str>) -> Option<&str> {
        let track = self.voice_track.as_ref()?;
        let (plane, model) = self.model.as_ref()?;
        let banks = model.banks();
        let active = model.active_bank();
        if self.scene.cg_load_pc.is_some() || self.scene.portrait.as_ref()? != &banks[active] {
            return None;
        }
        // Do not evict a just-loaded model before its first publication.
        let shown = shown?;
        let switching = shown == banks[1 - active];
        if !switching && shown != banks[active] {
            return None;
        }
        let target = if switching { active } else { 1 - active };
        let enabled = crate::voice_events::enabled(&track.events, &track.applied);
        track.events.iter().enumerate().find_map(|(i, event)| {
            let Effect::Portrait(cue) = &event.effect else {
                return None;
            };
            (enabled[i]
                && track.applied[i] == switching
                && !cue.message_window
                && cue.plane == *plane
                && cue.face >= 0
                && usize::from(cue.face >= 8) == target
                && cue.model_banks().as_ref().is_ok_and(|pair| pair == banks))
            .then_some(banks[target].as_str())
        })
    }

    // The reviewed Kimaten messages bind a literal VO and matching OGG in
    // the same straight-line label before SYS 22. Neither name in SK02 is
    // authoritative. Do not infer a track across branches or library calls.
    pub(super) fn validate_message_track(
        &self,
        script: &super::Module,
        library: &super::Library,
    ) -> Result<()> {
        let mut expected = None;
        if self.vm.module_name(script, library) == script.name()
            && let Some(label) = self.vm.label
        {
            let mut pc = script.label(usize::try_from(label)?)?;
            while pc < self.vm.pc {
                let (ins, next) = script.fetch(pc)?;
                if matches!(ins.op, 0x00 | 0x01 | 0x14..=0x16 | 0x1b) {
                    expected = None;
                    break;
                }
                if ins.op == 0x33
                    && ins
                        .string
                        .last_chunk::<3>()
                        .is_some_and(|s| s.eq_ignore_ascii_case(b".VO"))
                    && is_voice_load(script, next, self.vm.pc)?
                {
                    expected = Some(resource_name(ins.string, "data", ".VO")?);
                }
                pc = next;
            }
        }
        ensure!(
            self.voice_track.as_ref().map(VoiceTrack::member) == expected.as_deref(),
            "VO does not match the saved message"
        );
        if let Some(member) = expected {
            let stem = member
                .strip_prefix("silky/data/")
                .and_then(|m| m.strip_suffix(".VO"))
                .context("invalid VO member")?;
            let voice = self.page.as_ref().and_then(|page| page.voice.as_deref());
            let recording = format!("silky/voice/{stem}.OGG");
            ensure!(
                voice == Some(recording.as_str()),
                "VO does not match the saved recording"
            );
        }
        // bind_message_face starts a fade only when the pair changes. Each
        // pair can pass asset validation even when the two were exchanged.
        if let Some(track) = &self.voice_track {
            track.validate_handoff(self)?;
        }
        if let Some(track) = &self.voice_track
            && let Some(fade) = &track.message_fade
        {
            let event = track
                .events
                .get(fade.event)
                .context("missing VO fade source")?;
            let Effect::Portrait(cue) = &event.effect else {
                anyhow::bail!("expected a VO portrait fade");
            };
            let banks = cue.model_banks()?;
            ensure!(
                cue.message_window
                    && self
                        .message_face
                        .as_ref()
                        .is_some_and(|f| f.models.uses(&banks))
                    && self
                        .outgoing_face
                        .as_ref()
                        .is_none_or(|f| !f.models.uses(&banks)),
                "saved message banks do not match the VO transition"
            );
        }
        Ok(())
    }

    pub(crate) fn suspend_voice_clock(&mut self) {
        if let Some(track) = &mut self.voice_track {
            track.last_tick = None;
        }
    }
    #[cfg(test)]
    pub(crate) fn tick_voice_track(&mut self, now: u64) -> Result<bool> {
        self.poll_voice_track(now, false)
    }

    pub(crate) fn poll_voice_track(&mut self, now: u64, live: bool) -> Result<bool> {
        let Some(mut track) = self.voice_track.take() else {
            return Ok(false);
        };
        let previous = track.last_tick.replace(now);
        // Host input and publication can visit the same frame twice. A restored
        // partial fade also needs its first host timestamp purely as an anchor.
        if previous.is_some_and(|t| now <= t)
            || previous.is_none()
                && (track.elapsed_ms > 0
                    || !track.fades.is_empty()
                    || track.standing_step.is_some()
                    || track.message_fade.is_some()
                    || track.applied.contains(&true))
        {
            track.last_tick = Some(previous.unwrap_or(now));
            if live
                && previous.is_none()
                && let Some(step) = track.handoff_step()
            {
                track.anchor_fade(step);
            }
            self.voice_track = Some(track);
            return Ok(false);
        }
        if let Some(previous) = previous {
            track.elapsed_ms = track
                .elapsed_ms
                .saturating_add(now.saturating_sub(previous));
        }
        if live && !track.fade_due() {
            self.voice_track = Some(track);
            return Ok(false);
        }
        let changed = track.advance(self, false);
        if live && track.handoff_step() == Some(1) {
            track.anchor_fade(1);
        }
        self.voice_track = Some(track);
        changed
    }
    pub(super) fn finish_voice_track(&mut self) -> Result<()> {
        if let Some(mut track) = self.voice_track.take()
            && let Err(error) = track.advance(self, true)
        {
            self.voice_track = Some(track);
            return Err(error);
        }
        Ok(())
    }
}
