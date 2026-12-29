// SPDX-License-Identifier: MPL-2.0
//! ExHibit loose RLD scenarios. The host owns rendering, time and file access.
#![forbid(unsafe_code)]
mod billboard;
mod cg_mode;
mod config_screen;
mod screen_actions;
mod scene_effects;
#[cfg(test)]
mod settings_census;
mod midori_chart;
mod branch;
mod character;
mod character_body;
mod clip;
mod environment;
mod message_area;
mod local_controls;
mod later_skip;
mod later_dispatch;
mod later_flow;
mod later_string_db;
mod later_screen;
mod late_numeric;
mod midori_state;
mod midori_transfer;
mod midori_music;
mod midori_sound_capture;
mod midori_status_capture;
mod midori_checkpoint;
mod midori_ambient;
mod midori_actor;
mod midori_actor_image;
mod midori_color_filter;
mod midori_background;
mod midori_clip;
mod clipper;
mod midori_message;
mod midori_positions;
mod midori_prelude;
mod midori_control_parts;
mod midori_volume;
mod midori_control_sound;
mod midori_shortcuts;
mod movie;
mod opening_dlt;
mod midori_animation;
mod face_up;
mod panel_animation;
mod printer;
mod profile;
mod registers;
mod rnf;
mod scene_fade;
mod select_items;
mod slot_index;
mod sound;
mod surfaces;
mod voice;
mod v1_dialog;
mod v1_precache;
mod favorite_voice;
mod later_text;
mod v1_printer_page;
mod v1_portrait;
mod v1_handycam;
mod v1_load;
mod v1_parax;
mod question;
mod v1_raster;
mod v1_gallery;
mod move_seq;
mod v1_image_billboard;
mod v1_save;
mod v1_scaled_draw;
mod v1_services;
mod v3_control;
mod native_numbers;
mod native_save;
mod view_definitions;
mod script_view;
mod system_screens;
// voice fork
mod print_markup;
mod say_explain;
mod env_voice;
mod mosaic;
mod glitch;
mod transform;
mod time_keeper;
#[cfg(test)]
mod v1_census;
#[cfg(test)]
mod v3_census;
#[cfg(test)]
mod corpus_census;
#[cfg(test)]
mod scenario_load_tests;
#[cfg(test)]
mod late_profile_tests;
#[cfg(test)]
mod v1_media_tests;
use anyhow::{Context, Result, bail, ensure};
use branch::{Condition, Position};
use crysirror_core::{
    Error,
    path::{Mount, VfsPath},
    service::{HostServices, InputFrame},
    state::ClientId,
    vm::{VmAdapter, VmYield},
};
use crysirror_tasks::{Task, TaskPool};
use registers::{Change, Registers, Value};
use serde::Deserialize;
use serde_json::json;
use std::collections::BTreeMap;
use std::sync::Arc;

pub fn script_path(name: &str) -> Result<VfsPath> {
    ensure!(
        !name.is_empty()
            && name.len() <= 128
            && name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-')),
        "invalid ExHibit script name"
    );
    Ok(VfsPath::new(Mount::Asset, &format!("rld/{name}.rld"))?)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Config {
    entry: String,
    #[serde(default)]
    native_bootstrap: bool,
    abi: u32,
    #[serde(default)]
    sources: Option<profile::Sources>,
    #[serde(default)]
    limits: Option<registers::Limits>,
    #[serde(default = "slot_index::default_counts")]
    slots: [usize; 3],
    #[serde(default)]
    save_class: Option<String>,
    #[serde(default)]
    native_windows_version: Option<[u8; 3]>,
    /// The installation's TrueType EUDC face for private-use characters.
    #[serde(default)]
    eudc: Option<String>,
    canvas: [u32; 2],
}

struct Script {
    bytes: Vec<u8>,
    pc: usize,
    remaining: u32,
    abi: u32,
    resident: Option<profile::Resident>,
    start: Position,
    labels: Option<BTreeMap<i32, Position>>,
    returns: Vec<(u32, i32)>,
    record_offsets: Vec<u32>,
    block: i32,
}

fn word(bytes: &[u8], offset: usize) -> Result<u32> {
    Ok(u32::from_le_bytes(
        bytes
            .get(offset..offset + 4)
            .context("truncated RLD word")?
            .try_into()?,
    ))
}
/// The v3 header names included scenarios after the code offset: a count
/// at 0x10, then 256-byte names. The resident loads them into the same
/// record array behind the scenario's own records, so blockId2Index and
/// calls reach their blocks (`library` in the late residents). `read`
/// returns an included scenario's decoded bytes.
fn attach_includes(mut bytes: Vec<u8>, read: &mut dyn FnMut(&str) -> Result<Vec<u8>>) -> Result<Vec<u8>> {
    if !bytes.starts_with(b"\0DLR") || word(&bytes, 4)? != 3 {
        return Ok(bytes);
    }
    // The name area lies between 0x14 and the code (word 8 + 4).
    let area = (word(&bytes, 8)? as usize).saturating_sub(0x10) / 256;
    if area == 0 {
        return Ok(bytes);
    }
    let count = word(&bytes, 16)? as usize;
    ensure!(count <= area && 0x14 + 256 * count <= bytes.len(), "invalid ExHibit RLD include list");
    let mut total = word(&bytes, 12)?;
    for i in 0..count {
        let field = &bytes[0x14 + 256 * i..0x14 + 256 * (i + 1)];
        let name = std::str::from_utf8(&field[..field.iter().position(|b| *b == 0).unwrap_or(256)])
            .context("ExHibit RLD include name")?.to_owned();
        if name.is_empty() {
            continue;
        }
        let included = read(&name).with_context(|| format!("ExHibit RLD include {name}"))?;
        let inner = Script::new(included, 3)?;
        ensure!(word(&inner.bytes, 16)? == 0, "unsupported nested ExHibit RLD include in {name}");
        bytes.extend_from_slice(&inner.bytes[inner.pc..]);
        total = total.checked_add(inner.remaining).context("ExHibit RLD include record count")?;
    }
    bytes[12..16].copy_from_slice(&total.to_le_bytes());
    Ok(bytes)
}

impl Script {
    fn new(bytes: Vec<u8>, expected: u32) -> Result<Self> {
        ensure!(bytes.starts_with(b"\0DLR"), "invalid RLD signature");
        let version = word(&bytes, 4)?;
        ensure!(
            version == expected && matches!(version, 1 | 3),
            "unsupported ExHibit RLD version {version}"
        );
        let pc = (word(&bytes, 8)? as usize)
            .checked_add(if version == 3 { 4 } else { 0 })
            .context("RLD code offset overflow")?;
        let remaining = word(&bytes, 12)?;
        ensure!(
            pc >= 16 && pc <= bytes.len() && remaining as usize <= (bytes.len() - pc) / 4,
            "invalid RLD code bounds"
        );
        Ok(Self {
            bytes,
            pc,
            remaining,
            abi: expected,
            resident: (expected == 3).then_some(profile::Resident::Midori2011),
            start: Position { pc, remaining },
            labels: None,
            returns: vec![],
            record_offsets: vec![u32::try_from(pc)?],
            block: 0,
        })
    }
    fn seek_record(&mut self, index: u32) -> Result<()> {
        // liteExec keeps indices, even when cmdExHIBIT replaces the CMD_DATA array.
        // Native indices at or beyond the end leave the interpreter loop.
        let index = index.min(self.start.remaining);
        while self.record_offsets.len() <= index as usize {
            let last = *self.record_offsets.last().context("missing RLD start")? as usize;
            let (_, _, next) = branch::envelope(&self.bytes, last)?;
            self.record_offsets.push(u32::try_from(next)?);
        }
        self.pc = self.record_offsets[index as usize] as usize;
        self.remaining = self.start.remaining - index;
        Ok(())
    }

    fn branch(&mut self, op: u16, target: i32) -> Result<()> {
        if op == 0x17 {
            let Some((frame, block)) = self.returns.pop() else {
                // v1 liteRuntimeError (0x615d0) only beeps and logs.
                ensure!(self.abi == 1, "RLD return without call");
                return Ok(());
            };
            self.seek_record(frame)?;
            self.block = block;
            return Ok(());
        }
        if self.labels.is_none() {
            self.labels = Some(if self.resident.is_some_and(profile::Resident::late) {
                later_flow::labels(&self.bytes, self.start)?
            } else {
                branch::labels(&self.bytes, self.start, self.abi)?
            });
        }
        let Some(to) = self.labels.as_ref().and_then(|l| l.get(&target)).copied() else {
            ensure!(self.abi == 1, "unknown RLD block {target}");
            // v1 liteExec pushes a call's return record before blockId2Index
            // fails, logs through liteRuntimeError and continues in order.
            if op == 0x16 {
                ensure!(self.returns.len() < 65536, "RLD call stack limit");
                self.returns.push((self.start.remaining - self.remaining, self.block));
            }
            return Ok(());
        };
        if op == 0x16 {
            ensure!(self.returns.len() < 65536, "RLD call stack limit");
            self.returns.push((self.start.remaining - self.remaining, self.block));
        }
        (self.pc, self.remaining) = (to.pc, to.remaining);
        Ok(())
    }
    fn visit_block(
        &mut self,
        block: branch::Block,
        registers: &mut Registers,
        checkpoint_flag: &mut bool,
        draw: &[i32; 19],
        audio: &[i32; 12],
        views: [bool; 2],
    ) -> Result<()> {
        if block.condition.matches(registers)? {
            if !block.marker {
                ensure!(
                    self.abi == 1,
                    "unsupported ExHibit v{} block {} camera, layer and printer checkpoint (opcode 0x05)",
                    self.abi,
                    block.id
                );
                let id = if block.id == -1 {
                    self.block.wrapping_add(1)
                } else {
                    block.id
                };
                registers.checkpoint_v1(id, &block.title, draw, audio, views)?;
                self.block = id;
            }
        } else {
            let next_block = if block.id == -1 {
                self.block.wrapping_add(1)
            } else {
                block.id
            };
            let implicit = block.false_target == -1;
            let target = if implicit {
                (if block.marker { self.block } else { next_block }).wrapping_add(1)
            } else {
                block.false_target
            };
            self.branch(0x14, target)?;
            if implicit && !block.marker {
                self.block = next_block;
            }
        }
        if let Some(value) = block.checkpoint_flag {
            *checkpoint_flag = value;
        }
        Ok(())
    }
    fn next(&mut self) -> Result<Action> {
        ensure!(
            self.remaining > 0,
            "RLD reached end without a control transfer"
        );
        let mut at = self.pc;
        let header = word(&self.bytes, at)?;
        at += 4;
        let count = ((header >> 16) & 255) as usize;
        let mut values = Vec::with_capacity(count);
        for _ in 0..count {
            values.push(word(&self.bytes, at)? as i32);
            at += 4;
        }
        let op = header as u16;
        let flags = (header >> 24) as u8;
        if let Some(late) = self.resident.filter(|profile| profile.late()) {
            if let Some((action, end)) = later_dispatch::check(late, &self.bytes, self.pc, at, header)? {
                self.pc = end;
                self.remaining -= 1;
                return Ok(action);
            }
        } else if self.abi == 3 && later_dispatch::empty_native_method(profile::Resident::Midori2011, op) {
            let (_, _, end) = branch::envelope(&self.bytes, self.pc)?;
            self.pc = end;
            self.remaining -= 1;
            return Ok(Action::NativeMethodReturn);
        }
        ensure!(
            self.abi == 1
                || matches!(
                    op,
                    0x05..=0x08
                        | 0x1c
                        | 0x1e
                        | 0x20 | 0x21 | 0x23..=0x27
                        | 0x5e | 0x5f
                        | 0x4e | 0xfff0
                        | 0x36 | 0x37
                        | 0x64 | 0x65 | 0x69 | 0x6a
                        | 0x0a
                        | 0x0b
                        | 0x0d
                        | 0x11
                        | 0x12 | 0x13 | 0xf3 | 0xfff1 | 0x0c
                        | 0x73..=0x75
                        | 0x14 | 0x15 | 0x57 | 0x58 | 0x5b..=0x5d
                        | 0x16
                        | 0x17
                        | 0x18
                        | 0x29..=0x2f
                        | 0x30..=0x35 | 0xf9..=0xfd
                        | 0x38..=0x3c
                        | 0x3d..=0x3f
                        | 0x40 | 0x42 | 0x46 | 0x47
                        | 0x48
                        | 0x49
                        | 0x4a
                        | 0x50
                        | 0x51 | 0x52 | 0xa0 | 0xa2
                        | 0x6c | 0x6d
                        | 0x8c
                        | 0xa7
                        | 0xbd | 0xbe | 0xd0..=0xd2 | 0xea
                        | 0xbf
                        | 0xcb..=0xcf | 0x5a | 0x70..=0x72 | 0x41
                        | 0x84 | 0xf8 | 0x4b
                        | 0x88 | 0x93..=0x96 | 0x61 | 0x62
                        | 0x4c | 0x66 | 0xef | 0xff | 0xf2
                ),
            "unsupported ExHibit v{} execution opcode {op:#06x}",
            self.abi
        );
        let action = match (op, flags, values.as_slice()) {
            // ui fork: script views, select item control and movies.
            (0xcb..=0xcf | 0x5a, _, _) | (0x41, 0, [_, _, _, _, _, _, _]) if self.abi == 3 => {
                let text = if flags & 15 != 0 {
                    let (raw, end) = cstring(&self.bytes, at)?;
                    at = end;
                    Some(raw)
                } else {
                    None
                };
                Action::ScriptView(script_view::Command::decode(op, flags, &values, text)?)
            }
            (0x66, f, []) if self.abi == 3 && f & 15 == 1 => {
                let (raw, end) = cstring(&self.bytes, at)?;
                at = end;
                Action::Blink(scene_effects::Blink::parse(raw, f >> 4)?)
            }
            (0xef, 0x01, []) if self.abi == 3 => {
                let (raw, end) = cstring(&self.bytes, at)?;
                at = end;
                Action::LayerFilter(scene_effects::LayerFilter::parse(raw)?)
            }
            (0xff, 0x01, []) if self.abi == 3 => {
                let (raw, end) = cstring(&self.bytes, at)?;
                at = end;
                Action::ZoomSnap(scene_effects::ZoomSnap::parse(raw)?)
            }
            (0xf2, 0x31, []) if self.resident == Some(profile::Resident::Midori2011) => {
                let (raw, end) = cstring(&self.bytes, at)?;
                at = end;
                Action::ExpandFlags(face_up::expand_2011(raw)?)
            }
            (0xf8, 0x01, []) if self.abi == 3 => {
                let (raw, end) = cstring(&self.bytes, at)?;
                at = end;
                system_screens::copy_layer(raw)?
            }
            (0x4b, 0x00 | 0x10, words) if self.abi == 3 => system_screens::draw_layer(words)?,
            (0x84, 0x01 | 0x11, []) if self.abi == 3 => {
                let (raw, end) = cstring(&self.bytes, at)?;
                at = end;
                Action::CgMode(cg_mode::Command::parse(raw, self.resident.is_some_and(|r| r.late()))?)
            }
            (0x70..=0x72, 0x11 | 0x21, []) if self.abi == 3 => {
                let (raw, end) = cstring(&self.bytes, at)?;
                at = end;
                system_screens::movie(op, raw)?
            }
            (0xf9 | 0xfa, _, _) if self.abi == 3 => {
                for _ in 0..flags & 15 {
                    at = cstring(&self.bytes, at)?.1;
                }
                Action::SkipBlock(op == 0xf9)
            }
            // liteExec case 12 (2011/late): block message and autosave. Format
            // 1 splits "slot,thumbnail,text"; format 0 is the text alone.
            (0x0c, f @ (0x01 | 0x11), []) if self.abi == 3 => {
                let (raw, end) = cstring(&self.bytes, at)?;
                at = end;
                let text = if f == 0x11 {
                    let parts: Vec<&[u8]> = raw.splitn(3, |b| *b == b',').collect();
                    ensure!(parts.len() == 3, "short ExHibit block message record");
                    parts[2]
                } else {
                    raw
                };
                Action::V3BlockMessage(if text == b"*" { Vec::new() } else { text.to_vec() })
            }
            (0x0c, 1, []) if self.abi == 1 => {
                let (memo, end) = cstring(&self.bytes, at)?;
                at = end;
                Action::V1AutoSave(memo.to_vec())
            }
            (0x05, 1, [id, marker]) => {
                let (title, end) = cstring(&self.bytes, at)?;
                at = end;
                Action::Block(branch::Block::binary(*id, *marker, title)?)
            }
            (0x05, 0x11 | 0x21, []) if flags == 0x11 || self.abi == 3 => {
                let (raw, end) = cstring(&self.bytes, at)?;
                at = end;
                Action::Block(branch::Block::csv(raw, self.abi, flags == 0x21)?)
            }
            (0x16, 0x11, []) if self.abi == 3 => {
                let (raw, end) = cstring(&self.bytes, at)?;
                let fields: Vec<_> = raw.splitn(3, |b| *b == b',').collect();
                ensure!(
                    fields.len() == 3 && fields[2] == b"*",
                    "unsupported ExHibit call with register assignments"
                );
                at = end;
                Action::Branch(
                    op,
                    branch::number(fields[0])?,
                    Condition::for_abi(fields[1], 3)?,
                )
            }
            (0x17, 0x11, []) if self.abi == 3 => {
                let (raw, end) = cstring(&self.bytes, at)?;
                let split = raw
                    .iter()
                    .position(|&b| b == b',')
                    .context("missing return condition")?;
                let when = if branch::number(&raw[..split])? & 1 == 0 {
                    Condition::text(b"*")?
                } else {
                    // cmdReturn calls the engine predicate directly in the conditional form.
                    Condition::for_abi(&raw[split + 1..], 3)?
                };
                at = end;
                Action::Branch(op, 0, when)
            }
            // cmdPlayLoop (2011 0xc94c0) CSV: id, fade, left, right and the
            // file-name variant; variant 0 is the WAV under res/s/e.
            // The late cmdPlayLoop (0x184ef0) reads the same five fields.
            (0x36, 0x11, []) if self.abi == 3 => {
                let (raw, end) = cstring(&self.bytes, at)?;
                at = end;
                let f = raw.split(|b| *b == b',').map(branch::number).collect::<Result<Vec<_>>>()?;
                let [id, fade, l, r, 0] = f[..] else { bail!("unsupported ExHibit 2011 loop effect form") };
                Action::Sound(sound::Sound::Loop { id, fade, levels: [l, r] })
            }
            (0x37, 0, [fade]) if self.abi == 3 && self.resident.is_none_or(|r| !r.late()) => {
                Action::Sound(sound::Sound::StopLoop(*fade))
            }
            // cmdSetVolume (2011 0xcb050): lane, left, right (negative takes
            // left), time, wait (zero ramps asynchronously), voice channel.
            // Lane 3 (voice) is not admitted.
            (0x3b, 0, [lane @ 0..=2, l, r, ms, wait, _]) if self.abi == 3 && *ms >= 0
                && (0..=256).contains(l) && (*r < 0 || (0..=256).contains(r)) =>
            {
                Action::SetVolume { lane: *lane as u8, levels: [*l, if *r < 0 { *l } else { *r }], ms: *ms as u32, wait: *wait != 0 }
            }
            // cmdWaitFadeVolume (0xcb120).
            (0x3c, 0, [lane @ 0..=2, _]) if self.abi == 3 => Action::WaitVolumeFade(*lane as u8),
            // cmdClearMessage (2011 0xcc610): clear flag and fade time.
            (0x1e, 0x10, [_, ms]) if self.abi == 3 && *ms >= 0 => {
                Action::MidoriClearMessage(*ms as u32)
            }
            // The late cmdBillboard (0x15f4a0) splits the same 31 fields; its
            // format 6 evaluates the position fields as expressions.
            (0x5e, 0x41 | 0x61, []) if self.abi == 3 && (flags == 0x41 || self.resident.is_some_and(|r| r.late())) => {
                let (raw, end) = cstring(&self.bytes, at)?;
                at = end;
                let late = self.resident.is_some_and(|r| r.late());
                // removeBillboardEx accepts native layers up to 0xe9.
                let slots = if late { 234 } else { 208 };
                let (source, csv, name, crop, property) = billboard_2011(raw, late)?;
                ensure!(property.tint.is_none() || source == 0, "unsupported ExHibit tinted billboard source {source}");
                ensure!(!property.transparent || matches!(source, 1 | 3), "unsupported ExHibit transparent billboard source {source}");
                match source {
                    0 => Action::V1CgBillboard(v1_image_billboard::Draw::parse_slots(&csv, true, slots)?.with_crop(crop)?.with_tint(property.tint)),
                    1 => Action::V1SolidBillboard(surfaces::Solid::parse_slots(&csv, true, slots)?.with_transparency(property.transparent)),
                    2 => {
                        let (surface, fade) = surfaces::Surface::image_csv_2011(&csv, slots)?;
                        Action::FadedSurface(surface, fade)
                    }
                    // A single alias without '.' or "-1" copies that layer
                    // (sub_1024F4A0); one beyond the native layers does nothing.
                    3 if !name.contains(&b'.') && !name.contains(&b';') && name != b"-1"
                        && std::str::from_utf8(&name).is_ok_and(|s| s.trim().parse::<i32>().is_ok()) =>
                    {
                        let alias: i32 = std::str::from_utf8(&name)?.trim().parse()?;
                        let f: Vec<&[u8]> = csv.splitn(27, |b| *b == b',').collect();
                        let n = |i: usize| branch::number(f.get(i).copied().unwrap_or_default());
                        let slot = u8::try_from(n(1)?)?;
                        let level = n(10)?;
                        let (fade, ms) = match n(9)? {
                            9 => (true, u32::try_from(n(8)?.max(0))?),
                            _ => (false, 0),
                        };
                        Action::CopyLayer { slot, alias, level: (0..=16).contains(&level).then_some(level as u8), fade: fade.then_some(ms) }
                    }
                    3 => Action::SnapshotBillboard(surfaces::Snapshot::parse_profile(&csv, &name, late)?),
                    other => bail!("unsupported ExHibit 2011 billboard source {other}"),
                }
            }
            // cmdFadeOutEvent 2011 (0xe6370): two settle-flag words, time,
            // audio extra time, colour and cover layer.
            (0xfff0, 0, [w0, w1]) if self.abi == 3 => Action::MidoriSettle { flags: [*w0 as u32, *w1 as u32] },
            // RetouchCharacterManager::clearAll(255, 0, ..) inside a composite expansion.
            (0xfff1, 0, []) if self.abi == 3 => Action::ClearCharacters,
            (0xf3, 0x21, []) if self.abi == 3 && self.resident.is_none_or(|r| !r.late()) => {
                let (raw, end) = cstring(&self.bytes, at)?;
                at = end;
                Action::ExpandFlags(exit_face_up_2011(raw)?)
            }
            // The late cmdFadeOutEvent (0x17c500) reads the same six fields
            // (the first five through the hex-capable number parser).
            (0x4e, 0x11 | 0x21, []) if self.abi == 3 && (flags == 0x11 || self.resident.is_some_and(|r| r.late())) => {
                let (raw, end) = cstring(&self.bytes, at)?;
                at = end;
                let f = raw.split(|b| *b == b',').map(|v| Ok(native_numbers::integer2011(v.trim_ascii()))).collect::<Result<Vec<_>>>()?;
                let [w0, w1, ms, extra, color, layer] = f[..] else { bail!("unsupported ExHibit 2011 fade-out record") };
                ensure!(ms >= 0 && extra >= 0 && (0..=0xff_ffff).contains(&color), "unsupported ExHibit 2011 fade-out operands");
                Action::MidoriSceneFade { flags: [w0 as u32, w1 as u32], ms, extra, color, layer }
            }
            // cmdRemoveBillboard 2011 (0xff430): layer, time, flags, name.
            (0x5f, 0x21 | 0x31, []) if self.abi == 3 && self.resident.is_none_or(|r| !r.late()) => {
                let (raw, end) = cstring(&self.bytes, at)?;
                at = end;
                let f: Vec<&[u8]> = raw.splitn(4, |b| *b == b',').collect();
                ensure!(f.len() == 4, "unsupported ExHibit 2011 billboard removal flags");
                let slot = u8::try_from(view_definitions::layer2011(branch::number(f[0])?)?)?;
                // removeBillboardEx (0x6bf10): -1 removes the layer at once.
                let ms = branch::number(f[1])?;
                ensure!(ms >= -1, "negative ExHibit billboard removal time");
                // Bit 0 wipes by the rule image in field 3; bits 1..3 and the
                // sign become TmAsyncAlphaTransition 0x10/0x20/0x40/0x80:
                // stretch, horizontal and vertical mirror, invert.
                let rule_flags = branch::number(f[2])?;
                if rule_flags == 0 {
                    Action::RemoveSurface(slot, ms.max(0) as u32)
                } else {
                    ensure!(rule_flags & 1 != 0 && rule_flags & 0x7fff_fff0 == 0,
                        "unsupported ExHibit 2011 billboard removal flags");
                    let rule = std::str::from_utf8(f[3])?.replace('\\', "/");
                    ensure!(rule.starts_with("res/g/gn/m/"), "unsupported ExHibit 2011 billboard rule image");
                    Action::RuleRemoveSurface {
                        slot, ms: u32::try_from(ms.max(0))?, rule,
                        flip: (rule_flags >> 2 & 3) as u8, stretch: rule_flags & 2 != 0, invert: rule_flags < 0,
                    }
                }
            }
            (0x46, 1, []) if self.abi == 3 => {
                let (raw, end) = cstring(&self.bytes, at)?;
                at = end;
                Action::DefineMidoriAmbient(midori_ambient::Definition::parse(raw)?)
            }
            (0x32, 0x31, []) if self.abi == 3 => {
                let (raw, end) = cstring(&self.bytes, at)?;
                at = end;
                Action::MidoriMusic(midori_music::Track::parse_profile(raw, self.resident.is_some_and(|r| r.late()))?)
            }
            (0x33, 0, [ms, wait]) if self.abi == 3 => {
                Action::StopMidoriMusic(midori_music::stop_duration(*ms, *wait)?)
            }
            (0x34 | 0x35, _, args) if self.abi == 3 => {
                Action::MidoriAmbient(midori_ambient::Command::parse(op, flags, args)?)
            }
            (0xa7, 1, []) if self.abi == 3 => {
                let (raw, end) = cstring(&self.bytes, at)?;
                at = end;
                Action::MidoriColorFilter(midori_color_filter::ColorFilter::deferred(raw)?)
            }
            // anim fork: cmdViewAnimation is cmdEnterAnimation followed by a
            // waiting exitAnimation; skipping zeroes a non-negative exit time.
            (0x73, f, []) if self.abi == 3 && f & 0x0f == 1 => {
                let (raw, end) = cstring(&self.bytes, at)?;
                at = end;
                let count = 13 + usize::from((f >> 4).min(4));
                let mut fields: Vec<&[u8]> = raw.splitn(count, |b| *b == b',').collect();
                ensure!(fields.len() == count, "short ExHibit view-animation record");
                let exit = branch::number(fields.remove(12))?;
                let channel = branch::number(fields[0])?;
                Action::ExpandFlags(vec![
                    (0x74, f, vec![], vec![fields.join(&b","[..])]),
                    (0x75, 0, vec![channel, exit, 1], vec![]),
                ])
            }
            (0x74, f, []) if self.abi == 3 && f & 0x0f == 1 => {
                let (raw, end) = cstring(&self.bytes, at)?;
                at = end;
                let late = self.resident.is_some_and(|r| r.late());
                Action::Animation(midori_animation::Enter::parse(raw, f >> 4, false, late)?)
            }
            // cmdLeaveAnimation is exitAnimation, as in v1 (a skip zeroes
            // every time except -1 when the stop is applied).
            (0x75, 0, words) if self.abi == 3 => {
                let (channel, ms, wait) = midori_animation::parse_leave(words)?;
                Action::StopOpeningDlt(channel, ms, wait)
            }
            (0xfc | 0xfd, 1, []) if self.abi == 3 => {
                let (raw, end) = cstring(&self.bytes, at)?;
                at = end;
                if op == 0xfc {
                    Action::DrawMidoriActor(midori_actor::Draw::parse_profile(raw, self.resident.is_some_and(|r| r.late()))?)
                } else {
                    Action::ClearMidoriActor(midori_actor::clear_slot(raw)?)
                }
            }
            (0xfb, 1, []) if self.abi == 3 => {
                let (raw, end) = cstring(&self.bytes, at)?;
                at = end;
                let resident = self.resident.unwrap_or(profile::Resident::Midori2011);
                Action::DefineMidoriActorSlot(midori_actor::Definition::parse_profile(raw, resident)?)
            }
            (0x46, 1, []) => {
                let (raw, end) = cstring(&self.bytes, at)?;
                at = end;
                Action::Environment(environment::Definition::parse(raw)?)
            }
            (0xbe | 0xea, _, _) if self.resident == Some(profile::Resident::Midori2011) => {
                let (_, first, end) = branch::envelope(&self.bytes, self.pc)?;
                at = end;
                let raw = first.unwrap_or_default();
                let command = if op == 0xbe {
                    midori_control_sound::Command::basic(raw)
                } else {
                    midori_control_sound::Command::extended(raw)
                };
                Action::BindMidoriControlSound(command)
            }
            (0xbf, 1, []) if self.abi == 3 => {
                let (raw, end) = cstring(&self.bytes, at)?;
                at = end;
                let id = native_numbers::integer2011(raw.split(|b| *b == b',').next().unwrap_or_default());
                if let Some(action) = screen_actions::decode(id, raw, false)? {
                    action
                } else if raw.starts_with(b"338,") {
                    Action::MidoriControlSounds(midori_control_parts::SoundUpdate::parse(raw)?)
                } else if raw.starts_with(b"250,") {
                    Action::LoadSettings(settings_call(raw)?)
                } else if self.resident == Some(profile::Resident::Midori2011)
                    && let Some(command) = midori_volume::Command::parse(raw)?
                {
                    Action::MidoriChannelVolume(command)
                } else {
                    Action::Change(registers::action2011(raw)?)
                }
            }
            (0x32..=0x3a, _, args) if self.abi == 1 => {
                Action::Sound(sound::decode(op, flags, args)?)
            }
            // cmdPlaySEEngine (2011 0x1002b0): the last word's low byte picks
            // the bank (0 effect WAV, 1 voice, 2 effect Ogg) and its high
            // byte the character whose voice volume applies; the string form
            // evaluates the id (with @randomSet) and reads that word as hex.
            (0x38 | 0x3a, 0x10, [id, l, r, slot, kind]) if self.abi == 3 && *kind != 0 => {
                Action::MidoriSePick(sound::SePick::new(vec![*id], [*l, *r], *slot, *kind as u32, op == 0x3a)?)
            }
            (0x38 | 0x3a, 0x21, []) if self.abi == 3 => {
                let (raw, end) = cstring(&self.bytes, at)?;
                at = end;
                Action::MidoriSePick(sound::SePick::parse(raw, op == 0x3a)?)
            }
            // cmdStopSE with word 2 = 1 stops the voice-bank effect: zero
            // waits for its end, a positive time fades it.
            (0x39, 0x10, [fade, _, 1]) if self.abi == 3 && *fade >= 0 => Action::MidoriSeVoiceStop(*fade as u32),
            (0x38..=0x3a, _, args) if self.abi == 3 => {
                Action::MidoriEffect(sound::effect2011(op, flags, args)?)
            }
            (0x49, 0x91, []) if self.abi == 3 => {
                let (raw, end) = cstring(&self.bytes, at)?;
                at = end;
                let late = self.resident.is_some_and(|r| r.late());
                Action::DefineMidoriArea(midori_message::AreaDefinition::parse_profile(raw, late)?)
            }
            (op @ (0x28 | 0x47), 0x01 | 0x21, []) if self.abi == 1 => {
                // cmdDefConfig (0x680c0) replaces the configuration view;
                // cmdDefDebug keeps its overlay inactive without the debug flag.
                let (raw, end) = cstring(&self.bytes, at)?;
                at = end;
                Action::DefineV1View(op, raw.to_vec())
            }
            (0x47, 0x21, []) if self.abi == 3 => {
                let (raw, end) = cstring(&self.bytes, at)?;
                at = end;
                Action::DefineDebug(midori_prelude::DebugDefinition::parse(raw)?)
            }
            // cmdSetMessageFrame string form (late 0x106f50 -> 0x18ca00):
            // frame expression, leave time, enter time (-1: S21). The old
            // frame is replaced at once rather than faded over the leave time.
            (0x48, 0x31, []) if self.abi == 3 => {
                let (raw, end) = cstring(&self.bytes, at)?;
                at = end;
                let f: Vec<&[u8]> = raw.splitn(3, |b| *b == b',').map(<[u8]>::trim_ascii).collect();
                ensure!(f.len() == 3, "unsupported ExHibit printer frame record");
                let frame = registers::Expression::parse(f[0])?;
                let enter = native_numbers::integer2011(f[2]);
                Action::SelectMidoriFrame(frame, (enter >= 0).then_some(enter))
            }
            (0x12, 0, [open, duration]) if self.abi == 3 => {
                Action::ChangeMidoriVisibility(midori_message::Visibility::parse(*open, *duration)?)
            }
            (0x06 | 0x08 | 0x0a, 0x11, []) => {
                let (raw, end) = cstring(&self.bytes, at)?;
                at = end;
                // liteSetReg (2011 0x122550): for a system register the mode
                // byte is the operation and bit 0x100 calls flushSysreg.
                let mode = raw.splitn(4, |b| *b == b',').nth(2).map(native_numbers::integer2011).unwrap_or(0);
                if self.abi == 3 && op == 0x08 && mode & 0x100 != 0 {
                    ensure!(mode & !0x1ff == 0, "unsupported native assignment flags {mode:#x}");
                    let mut fields: Vec<&[u8]> = raw.splitn(6, |b| *b == b',').collect();
                    let stripped = (mode & 0xff).to_string();
                    if fields.len() > 2 {
                        fields[2] = stripped.as_bytes();
                    }
                    Action::ChangeAndFlush(registers::assignment_for_abi(op, &fields.join(&b","[..]), self.abi)?)
                } else {
                    Action::Change(registers::assignment_for_abi(op, raw, self.abi)?)
                }
            }
            (0x2e, format, []) if self.abi == 3 && format & 15 == 1 => {
                let (raw, end) = cstring(&self.bytes, at)?;
                at = end;
                Action::DefineSelect2011(format >> 4, raw.to_vec())
            }
            (0x29 | 0x2a | 0x2b | 0x2e, format, []) if format & 15 == 1 => {
                let (raw, end) = cstring(&self.bytes, at)?;
                at = end;
                let kind = match op {
                    0x29 => view_definitions::Definition::Save,
                    0x2a => view_definitions::Definition::Load,
                    0x2b => view_definitions::Definition::Log,
                    _ => view_definitions::Definition::Selection,
                };
                Action::DefineViews(
                    kind,
                    if self.abi == 1 {
                        format & 0x70 != 0
                    } else {
                        format >> 4 != 0
                    },
                    raw.to_vec(),
                )
            }
            (0x15, 0x61, []) if self.resident.is_some_and(|r| r.late()) => {
                let (raw, end) = cstring(&self.bytes, at)?;
                at = end;
                Action::Question(question::Ask::parse_late(raw)?)
            }
            (0x15, 0x31, []) if self.abi == 3 && self.resident.is_none_or(|r| !r.late()) => {
                let (raw, end) = cstring(&self.bytes, at)?;
                at = end;
                Action::Question(question::Ask::parse_2011(raw)?)
            }
            (0x15, 0x0a, words) if self.abi == 1 => {
                let mut strings = Vec::with_capacity(10);
                for _ in 0..10 {
                    let (raw, end) = cstring(&self.bytes, at)?;
                    at = end;
                    strings.push(raw);
                }
                Action::Question(question::Ask::parse(words, &strings)?)
            }
            (0x2f, 0x10, [_, _]) if self.abi == 3 => Action::Label,
            (0x2f, 0, [_]) => Action::Label,
            (0x14, 0x11, [id]) => {
                let (raw, end) = cstring(&self.bytes, at)?;
                at = end;
                Action::Branch(op, *id, Condition::for_abi(raw, self.abi)?)
            }
            (0x14 | 0x16 | 0x17, 5, values) if values.len() == 16 => {
                let mut strings = Vec::with_capacity(5);
                for _ in 0..5 {
                    let (raw, end) = cstring(&self.bytes, at)?;
                    at = end;
                    strings.push(raw);
                }
                Action::Branch(op, values[0], Condition::binary(values, &strings)?)
            }
            (0x07, 0, [dk, d, op, ak, a, bk, b]) => Action::Change(Change::Arithmetic {
                to: Value::from_pair(*dk, *d),
                op: *op,
                left: Value::from_pair(*ak, *a),
                right: Value::from_pair(*bk, *b),
            }),
            (0x0b, 1, []) if self.abi == 3 => {
                let (raw, end) = cstring(&self.bytes, at)?;
                at = end;
                let mut fields = raw.splitn(4, |&b| b == b',');
                let code = native_numbers::integer2011(fields.next().unwrap_or_default());
                let _result = fields.next();
                let count = native_numbers::integer2011(fields.next().unwrap_or_default());
                let tail = fields.next().unwrap_or_default();
                if matches!(code, 23 | 44) {
                    Action::Change(registers::service_flag2011(i32::from(code == 44), native_numbers::integer2011(tail) != 0))
                } else if code == 30 {
                    Action::MidoriEntryName(midori_state::EntryAssignment::parse(count, tail)?)
                } else if code == 33 {
                    let args = v1_services::args(tail, count, false)?;
                    Action::Change(Change::Experience(registers::Bank::Cg, vec![native_numbers::integer2011(args[0])]))
                } else if code == 39 {
                    Action::Change(Change::MidoriDone(registers::DoneFlags::service(count, tail)?))
                } else if code == 47 {
                    let args = v1_services::args(tail, count, false)?;
                    let source = if native_numbers::integer2011(args[0]) == 0 {
                        registers::TextValue::Literal(args[1].to_vec())
                    } else {
                        registers::TextValue::MidoriText(native_numbers::integer2011(args[1]))
                    };
                    Action::Change(Change::TextAssign {
                        dest: 1, mode: 0, source, replacement: Vec::new(),
                        when: Condition::text(b"*")?,
                    })
                } else if code == 48 {
                    let value = native_numbers::integer2011(tail.split(|&b| b == b',').next().unwrap_or_default());
                    Action::Change(Change::Assign(Value::RelativeSystem(1_000_005), 0, Value::Immediate(value).into(), Condition::text(b"*")?))
                } else if code == 36 {
                    let mut args = tail.split(|&b| b == b',');
                    Action::PlaceLoadPage(std::array::from_fn(|_| {
                        native_numbers::integer2011(args.next().unwrap_or_default())
                    }))
                } else if code == 51 {
                    system_screens::paste(tail)?
                } else if matches!(code, 25 | 27 | 28) {
                    system_screens::service(code)
                } else if raw.starts_with(b"60,") {
                    Action::DefineMidoriMarker(midori_prelude::MarkerDefinition::parse(raw)?)
                } else if raw.starts_with(b"57,") {
                    Action::DefineMidoriControlPart(midori_control_parts::Part::parse(raw)?)
                } else {
                    bail!("unsupported ExHibit 2011 service {code} ({count} arguments)")
                }
            }
            (0x40, flags, []) if self.abi == 3 && flags & 15 == 1 => {
                let (raw, end) = cstring(&self.bytes, at)?;
                at = end;
                let resident = self.resident.unwrap_or(profile::Resident::Midori2011);
                v3_control::Definition::parse(resident, flags, raw)?
                    .map_or(Action::NativeMethodReturn, |definition| Action::DefineV3Control(Box::new(definition)))
            }
            (0x42, 1, []) if self.abi == 3 => {
                let (raw, end) = cstring(&self.bytes, at)?;
                at = end;
                let resident = self.resident.context("missing ExHibit v3 dialog profile")?;
                Action::DefineV3Dialog(v1_dialog::DialogV3::parse(raw, resident)?)
            }
            (0x42, _, _) if self.abi == 1 => {
                let (_, first, end) = branch::envelope(&self.bytes, self.pc)?;
                at = end;
                Action::DefineV1Dialog(v1_dialog::Dialog::parse(first.unwrap_or_default())?)
            }
            (0x2d, _, _) if self.abi == 1 || (flags == 1 && count == 1) => {
                let (_, first, end) = branch::envelope(&self.bytes, self.pc)?;
                at = end;
                Action::PreCache(v1_precache::path(first.unwrap_or_default()), values.first().copied().unwrap_or(0) as u32)
            }
            (0x0b, _, _) if self.abi == 1 => {
                let (_, first, end) = branch::envelope(&self.bytes, self.pc)?;
                at = end;
                registers::syscall(first.unwrap_or_default())?
            }
            (0x3d, 1, [table]) if self.abi == 3 => {
                let (raw, end) = cstring(&self.bytes, at)?;
                at = end;
                Action::Change(Change::MidoriDefineDb(midori_state::DbDefinition::parse(
                    *table, raw,
                )?))
            }
            (0xd0, 1, [table]) if self.resident == Some(profile::Resident::Midori2011) => {
                let (raw, end) = cstring(&self.bytes, at)?;
                at = end;
                Action::Change(Change::MidoriStringDb(registers::MidoriStringDb::create(*table, raw)?))
            }
            (0xd1 | 0xd2, 1, []) if self.resident == Some(profile::Resident::Midori2011) => {
                let (raw, end) = cstring(&self.bytes, at)?;
                at = end;
                Action::Change(Change::MidoriStringDb(registers::MidoriStringDb::access(raw, op == 0xd2)?))
            }
            (0x3e | 0x3f | 0xbd, 1, []) if self.abi == 3 => {
                let (raw, end) = cstring(&self.bytes, at)?;
                at = end;
                Action::Change(match op {
                    0x3e => Change::MidoriGetDb(midori_state::DbLookup::parse(raw)?),
                    0x3f => Change::MidoriSetDb(midori_state::DbWrite::parse(raw)?),
                    _ => Change::MidoriDone(registers::DoneFlags::parse(raw)),
                })
            }
            (0x2c, 1, []) if self.abi == 3 => {
                let (raw, end) = cstring(&self.bytes, at)?;
                at = end;
                Action::DefineMidoriControlParts(midori_control_parts::Parts::parse(raw)?)
            }
            (0x6d, flags, []) if self.abi == 3 => {
                let (raw, end) = cstring(&self.bytes, at)?;
                at = end;
                Action::DefineMidoriShortcut(midori_shortcuts::Define::parse(flags, raw)?)
            }
            (0x6c, flags, args) if self.abi == 3 => {
                Action::MidoriPosition(midori_positions::PositionCommand::read(flags,args)?)
            }
            (0x50, flags, args) if self.abi == 3 && midori_background::MoveCrop::read(flags, args).is_ok() => {
                Action::PanMidoriBackground(midori_background::MoveCrop::read(flags,args)?)
            }
            // fx fork: clip, magnification and screen effects (2011/late).
            (op @ (0x50 | 0x51), 0, args) if self.abi == 3 => {
                Action::MidoriClip(midori_clip::Enter::parse(op, args, self.resident.is_some_and(|r| r.late()))?)
            }
            (0x52, f, [1, 1, x, y, w, h, ms, blur, mode, _])
                if self.abi == 3 && f & 15 == 0 && *ms >= 0 && (0..=16).contains(blur) && (0..=5).contains(mode) =>
            {
                Action::SettleV1Clip((*w > 0 && *h > 0).then_some([*x, *y, *w, *h]), *ms as u32, *mode)
            }
            (0x52, f, [settle @ (0 | 1), 0, _, _, _, _, _, _, _, _]) if self.abi == 3 && f & 15 == 0 => {
                Action::RetireV1Clip(*settle == 0)
            }
            (0xa0, f, []) if self.abi == 3 && f & 15 == 1 => {
                let (raw, end) = cstring(&self.bytes, at)?;
                at = end;
                Action::CreateClipper(clipper::Create::parse(raw, self.resident.is_some_and(|r| r.late()))?)
            }
            (0xa2, 0, args) if self.abi == 3 => Action::DestroyClipper(clipper::destroy(args)?),
            // fx fork end.
            (0x4a, flags, args) if self.abi == 3 => {
                let late = self.resident.is_some_and(|r| r.late());
                // Both late installations declare W_VIEW/H_VIEW 1920x1080; the
                // executor checks the parsed view against the canvas.
                let view = if late { [1920, 1080] } else { midori_background::VIEW };
                // The sixteenth word (UxAdvSystem::draw a13): bits 0..2 fade
                // music, environment and loop effect over time + 400 and stop
                // them after the draw; bit 14 clears the text around it.
                match args.get(15).copied() {
                    _ if args.len() == 16 && matches!(args[1], -2 | -3) => Action::ExpandFlags(flashback_records_2011(args)?),
                    Some(extra) if extra != 0 && args.len() == 16 => {
                        ensure!(extra & !0x4007 == 0, "unsupported Midori draw extra flags {extra:#x}");
                        let ms = args[3].max(0);
                        let mut records = Vec::new();
                        for (bit, op, words) in [(1, 0x33, vec![ms + 400, 0]), (2, 0x35, vec![ms + 400]), (4, 0x37, vec![ms + 400])] {
                            if extra & bit != 0 {
                                records.push((op, 0u8, words, Vec::new()));
                            }
                        }
                        if extra & 0x4000 != 0 {
                            records.push((0x1e, 0x10, vec![1, ms], Vec::new()));
                        }
                        let mut draw = args.to_vec();
                        draw[15] = 0;
                        midori_background::Draw::full_canvas_view(flags, &draw, view, late)?;
                        records.push((0x4a, flags, draw, Vec::new()));
                        Action::ExpandFlags(records)
                    }
                    _ => Action::DrawMidoriBackground(midori_background::Draw::full_canvas_view(flags, args, view, late)?),
                }
            }
            // cmdDraw with effect -1 is maskDraw: the mask number is the
            // fifteenth word; zero mask offsets keep it aligned with the view.
            (0x4a, 0, [id, -1, 0, ms, 0, 0, 0, x, y, w, h, 0, 0, flags, mask, 0])
                if self.abi == 1
                    && *id != -1
                    && (*id >= 0 || [*x, *y, *w, *h] == [0; 4])
                    && (0..=600_000).contains(ms)
                    && flags & !0x1_0cfc == 0
                    && (0..=9999).contains(mask)
                    && [*x, *y, *w, *h].into_iter().all(|v| v >= 0) =>
            {
                Action::Draw(*id, *ms as u64, [*x, *y, *w, *h], flags & 0x10000 != 0, clip::Transition::Rule { mask: *mask }, false, (*flags & 0xcfc) as u32)
            }
            // flashback (-2, white) and flashback2 (-3, COLORREF word 2)
            // (0x3bff0, 0x3c160): selector 529 flashes through a cover on
            // layer 50, 10–23 and 26–37 draw with that effect and a sound.
            (0x4a, 0, words @ [_, -2 | -3, ..]) if self.abi == 1 && matches!(words.len(), 15 | 16) => {
                Action::Expand(flashback_records(words)?)
            }
            (
                0x4a,
                0,
                [id, effect, param, ms, 0, 0, 0, x, y, w, h, -1, -1, flags, 0]
                | [id, effect, param, ms, 0, 0, 0, x, y, w, h, -1, -1, flags, 0, 0],
            ) if self.abi == 1
                && *effect >= 0
                && (0..=600_000).contains(ms)
                && flags & !0x5_0cfc == 0
                && *id != -1
                && (*id >= 0 || [*x, *y, *w, *h] == [0; 4])
                && [*x, *y, *w, *h].into_iter().all(|v| v >= 0) =>
            {
                // Flag 0x40000 draws through the current clip rectangle
                // (UxAdvSystem::draw 0x37780, this[362..365]); 0xcfc filters the CG.
                let transition = clip::Transition::v1(*effect, *param)?;
                Action::Draw(*id, transition.duration(*ms as u64), [*x, *y, *w, *h], flags & 0x10000 != 0, transition,
                    flags & 0x40000 != 0, (*flags & 0xcfc) as u32)
            }
            (0x8b, 0, [first, last, enable, complement])
                if self.abi == 1 && first == last && (0..127).contains(first) =>
            {
                Action::ControlInput(*first, *enable != 0, *complement != 0)
            }
            // still (0x36de0) bakes up to six layers into the viewport and
            // frees them; enterStill (0x36f80) bakes and hides them.
            // 2011 cmdStill/cmdEnterStill (0xddb90) alias the same six lids.
            (op @ (0x61 | 0x62), 0, [a, b, c, d, e, f]) => {
                Action::V1Still([*a, *b, *c, *d, *e, *f], op == 0x62)
            }
            (0x8b, 0, [first, last, enable, complement]) if self.abi == 1 => {
                Action::ControlInputRange(*first, *last, *enable != 0, *complement != 0)
            }
            (0x2c, 1, []) if self.abi == 1 => {
                let (raw, end) = cstring(&self.bytes, at)?;
                at = end;
                Action::DefineLocalControls(local_controls::Definition::parse(raw)?)
            }
            (0x13, 0, [open]) if self.abi == 1 && matches!(open, 0 | 1) => Action::LocalControlScope(*open != 0),
            // cmdCtrlView: UxLocalCtrl::enter(-1) for any nonzero word, else leave(-1).
            (0x13, 0, [open]) if self.abi == 3 => Action::LocalControlScope(*open != 0),
            (0x12, _, _) if self.abi == 1 => {
                let (_, _, end) = branch::envelope(&self.bytes, self.pc)?;
                at = end;
                if values.first().copied().unwrap_or(0) != 0 {
                    Action::OpenMessageBackdrop
                } else {
                    Action::CloseV1MessageBackdrop(if count == 2 { values[1] as u32 } else { 0 })
                }
            }
            (0x48, 0, [id]) if self.abi == 1 && (0..=6).contains(id) => {
                Action::MessageFrame(*id as u8)
            }
            (0x49, 1, []) if self.abi == 1 => {
                let (raw, end) = cstring(&self.bytes, at)?;
                at = end;
                Action::DefineMessageArea(message_area::Area::parse(raw)?)
            }
            (0x4e, 0, words) if self.abi == 1 => Action::V1SceneFade(scene_fade::Kind::parse(words)?),
            (0x52, 0, [1, 1, _, _, 0, _]) if self.abi == 1 => Action::LeaveCompletedClip,
            (0x52, 0, [1, 1, x, y, w, h, ms, blur, mode, hq @ (0 | 1)])
                if self.abi == 1 && *ms >= 0 && (0..=16).contains(blur) && (0..=3).contains(mode) =>
            {
                let _ = hq;
                Action::SettleV1Clip((*w > 0 && *h > 0).then_some([*x, *y, *w, *h]), *ms as u32, *mode)
            }
            (0x52, 0, [mode @ (0 | 1), 0, _, _, _, _]) if self.abi == 1 => {
                Action::RetireV1Clip(*mode == 0)
            }
            // With settle clear the trailing word only asks tmExitMagnify for
            // an HQ resample of the frozen frame (leaveClip 0x39cf0).
            (0x52, 0, [0, 0, _, _, _, _, _, _, _, _] | [1, 0, _, _, _, _, _, _, _, _])
                if self.abi == 1 =>
            {
                Action::RetireV1Clip(values[0] == 0)
            }
            // The 2011 forms 0x11/0x21 carry the same lanes (the latter with a
            // trailing per-lane extension field, empty in every record).
            (0x64 | 0x69, 1, []) | (0x64, 0x11 | 0x21, [])
                if matches!(self.abi, 1 | 3) => {
                let (raw, end) = cstring(&self.bytes, at)?;
                at = end;
                let kind = if op == 0x64 {
                    panel_animation::Kind::Move
                } else {
                    panel_animation::Kind::Fade
                };
                let late = self.resident.is_some_and(|r| r.late());
                // The late cmdEnterMove/cmdEnterFade evaluate each lane's layer
                // and values with calcExpression when it runs.
                let numeric = |f: &[u8]| f.trim_ascii().is_empty() || branch::number(f).is_ok();
                if late && !raw.split(|b| *b == b',').all(numeric) {
                    for f in raw.split(|b| *b == b',').filter(|f| !numeric(f)) {
                        registers::Expression::parse(f.trim_ascii())?;
                    }
                    Action::PanelAnimationExpr(kind, raw.to_vec())
                } else {
                    Action::PanelAnimation(panel_animation::Spec::parse_profile(kind, raw, late)?)
                }
            }
            (op @ (0x97 | 0x98 | 0x9b), 1, []) if self.abi == 1 => {
                let (raw, end) = cstring(&self.bytes, at)?;
                at = end;
                Action::V1Parax(match op {
                    0x97 => v1_parax::Command::init(raw)?,
                    0x98 => v1_parax::Command::prepare(raw)?,
                    _ => v1_parax::Command::control(raw)?,
                })
            }
            (0x99, 0, words) if self.abi == 1 => Action::V1Parax(v1_parax::Command::exec(words)?),
            // The 2011/late tmInitRaster keeps the words; the layer is a lid
            // the panels resolve.
            (0x93..=0x96, 0, words) => Action::V1Raster(v1_raster::Command::parse(op, words)?),
            (0x9a, 0, words) if self.abi == 1 => Action::V1Parax(v1_parax::Command::exit(words)?),
            // cmdQuake (0x6d980) acts only when the second word is clear.
            // cmdQuake (2011 0xe5500; late alike): flag 1 shakes the host
            // window (MoveWindow), which the CrySirror host owns.
            (0x88, 0, [channel, flag, ms, count, dx, dy, mode, layers @ ..]) if layers.len() == 8 => {
                if *flag != 0 {
                    Action::Label
                } else {
                    ensure!(*ms >= 0, "negative ExHibit quake duration");
                    let late = self.resident.is_some_and(|r| r.late());
                    let mut list = layers
                        .iter()
                        .map(|l| match *l {
                            l if l < 0 || self.abi == 1 => Ok(l),
                            l if late => view_definitions::layer_late(l),
                            l => view_definitions::layer2011(l),
                        })
                        .collect::<Result<Vec<_>>>()?;
                    list.push(-2);
                    Action::PanelAnimation(panel_animation::Spec::quake(*channel, &list, *ms as u32, *count, [*dx, *dy], *mode)?)
                }
            }
            // The 2011 cmdLeaveFade adds a third word: render the final
            // levels at once when not waiting (tmExitFade 0x74280).
            (0x6a, 0x10, [channel, wait, snap @ (0 | 1)]) if self.abi == 3 => {
                if *snap != 0 && *wait == 0 {
                    Action::SnapPanelAnimation(panel_animation::Kind::Fade, *channel)
                } else {
                    Action::LeavePanelAnimation(panel_animation::Kind::Fade, *channel, *wait != 0)
                }
            }
            (0x65 | 0x6a, 0, [channel, wait]) if matches!(self.abi, 1 | 3) => {
                let kind = if op == 0x65 {
                    panel_animation::Kind::Move
                } else {
                    panel_animation::Kind::Fade
                };
                Action::LeavePanelAnimation(kind, *channel, *wait != 0)
            }
            (0x5b, 0x21, []) if self.abi == 1 => {
                let (raw, end) = cstring(&self.bytes, at)?;
                at = end;
                Action::SelectItem(select_items::Button::parse(raw)?)
            }
            (0x5c, 0x20, [group, -1, dest, -1, -1, -1, -1, first, last, 23])
                if self.abi == 1
                    && (0..8).contains(group)
                    && *dest >= 0
                    && (0..127).contains(first)
                    && (*first..127).contains(last) =>
            {
                Action::WaitForSelection(*group as u8, *dest)
            }
            (0x5b, 0x31, []) if self.abi == 3 && self.resident.is_none_or(|r| !r.late()) => {
                let (raw, end) = cstring(&self.bytes, at)?;
                at = end;
                let (when, button) = select_items::Button::parse_2011(raw)?;
                Action::SelectItemIf(when, button)
            }
            // cmdExecSelectItem 2011: group, timeout (<0 none), result,
            // layer, state, x and y registers, the layer range faded out on
            // a title/exit result, and the flags.
            // The late loop takes flag 0x10000 (no closing 500 ms pause)
            // and 0x2000 (system flag 6 keeps the wheel/key classes off).
            (0x5c, 0x20, [group, timeout, dest, layer, state, x, y, _, _, flags])
                if self.resident.is_some_and(|r| r.late()) && (0..8).contains(group)
                    && *flags as u32 & !(0xf9f | 0x1_2000) == 0 =>
            {
                Action::ScriptView(script_view::Command::Select(script_view::Select {
                    dialog: false,
                    view: script_view::group_view(*group as u8),
                    flags: *flags as u32 & 0xf9f,
                    timeout: *timeout,
                    results: [*dest, *layer, *state, *x, *y],
                }))
            }
            (0x5d, 0, [group]) if self.resident.is_some_and(|r| r.late()) && (0..8).contains(group) => {
                Action::ScriptView(script_view::Command::Remove(script_view::group_view(*group as u8)))
            }
            (0x5c, 0x20, [group, timeout, dest, layer, state, x, y, _, _, flags])
                if self.abi == 3 && (0..8).contains(group) && *flags as u32 & !0xf9f == 0 =>
            {
                Action::WaitForSelection2011 {
                    group: *group as u8,
                    regs: [*dest, *layer, *state, *x, *y],
                    flags: *flags as u32,
                    timeout: (*timeout >= 0).then(|| *timeout as u64),
                }
            }
            (0x5d, 0, [group]) if self.abi == 3 && (0..8).contains(group) => Action::ExitSelection(*group as u8),
            // The v1 nine-word cmdExecSelectItem has no flags word; the loop
            // takes 7 (item, right button, keys), plus 0x80 with a timeout.
            (0x5c, 0x10, [group, timeout, dest, layer, state, x, y, _, _]) if self.abi == 1 && (0..8).contains(group) => {
                Action::WaitForSelection2011 {
                    group: *group as u8,
                    regs: [*dest, *layer, *state, *x, *y],
                    flags: if *timeout < 0 { 7 } else { 0x87 },
                    timeout: (*timeout >= 0).then(|| *timeout as u64),
                }
            }
            // v1 cmdCtrlSelectItem: item, layer, mode 2 (disable) and a condition.
            (0x5a, 0x01, []) if self.abi == 1 => {
                let (raw, end) = cstring(&self.bytes, at)?;
                at = end;
                let f: Vec<&[u8]> = raw.splitn(4, |b| *b == b',').collect();
                ensure!(f.len() == 4 && branch::number(f[2])? == 2, "unsupported ExHibit v1 select item control");
                Action::DisableButtonIf(Condition::for_abi(f[3], 1)?, branch::number(f[1])?, branch::number(f[0])?)
            }
            (0x5d, 0, [group]) if self.abi == 1 && (0..8).contains(group) => {
                Action::ExitSelection(*group as u8)
            }
            (0x5f, 0, [slot, duration]) if self.abi == 1 && (0..127).contains(slot) => {
                Action::RemoveSurface(*slot as u8, *duration as u32)
            }
            (0x5e, 0x11 | 0x21, []) if self.abi == 1 => {
                let (raw, end) = cstring(&self.bytes, at)?;
                at = end;
                if raw.split(|&b| b == b',').next() == Some(&b"1"[..]) {
                    Action::V1SolidBillboard(surfaces::Solid::parse(raw, flags == 0x21)?)
                } else if raw.split(|&b| b == b',').next() == Some(&b"0"[..]) {
                    Action::V1CgBillboard(v1_image_billboard::Draw::parse(raw, flags == 0x21)?)
                } else {
                    Action::Surface(surfaces::Surface::image_csv(raw, flags == 0x21)?)
                }
            }
            (0x25, 0, words) if self.abi == 1 => Action::V1Character(v1_portrait::Command::enter(words)?),
            // The late cmdLeaveCharacter (0x16fab0) reads the same 7 fields.
            (0x26, 0x21, []) if self.abi == 3 => {
                let (raw, end) = cstring(&self.bytes, at)?;
                at = end;
                let mut leave = v1_portrait::Command::leave_2011(raw)?;
                if let v1_portrait::Command::Leave { mode, .. } = &mut leave
                    && self.resident.is_some_and(|r| r.late())
                {
                    *mode += 100;
                }
                Action::V1Character(leave)
            }
            (0x20, 0x31, []) if self.abi == 3 && self.resident.is_none_or(|r| !r.late()) => {
                let (raw, end) = cstring(&self.bytes, at)?;
                at = end;
                match covered_enter_2011(raw)? {
                    Some(records) => Action::ExpandFlags(records),
                    None => Action::V1Character(v1_portrait::Command::enter_many_2011(raw)?),
                }
            }
            // The late cmdLeaveCharacters (0x16fe70) keeps the flag bits.
            (0x21, 0x10, [flags, a, b, c, d, e]) if self.abi == 3 => {
                Action::V1Character(v1_portrait::Command::LeaveMany { ids: [*a, *b, *c, *d, *e], flags: *flags })
            }
            (0x27, 0, words) if self.abi == 3 && self.resident.is_none_or(|r| !r.late()) => {
                Action::V1Character(v1_portrait::Command::moving(words)?)
            }
            (0x23, 0x10, words) if self.abi == 3 => {
                Action::V1Character(v1_portrait::Command::exec_group(words, true, self.resident.is_some_and(|r| r.late()))?)
            }
            (0x24, 0, [wait]) if self.abi == 3 => {
                Action::V1Character(v1_portrait::Command::ExitGroup(*wait != 0))
            }
            // The late cmdEnterCharacter (0x16f5b0) adds cgchCorrectChara
            // (inactive without action291) and effect 251; effect 9 with a
            // non-positive time takes the sreg 17 default in both.
            (0x25, 0x20, words) if self.abi == 3 && words.len() == 11
                && (self.resident.is_none_or(|r| !r.late()) || words[4] as u16 != 251) => {
                Action::V1Character(v1_portrait::Command::enter(words)?)
            }
            (0x26, 0, [cid, effect]) if self.abi == 1 => {
                Action::V1Character(v1_portrait::Command::Leave { cid: *cid, effect: *effect, flags: 0, times: [-1; 2], mode: 0 })
            }
            (0x27, 0, words) if self.abi == 1 => Action::V1Character(v1_portrait::Command::moving(words)?),
            (0x20, 1, []) if self.abi == 1 => {
                let (raw, end) = cstring(&self.bytes, at)?;
                at = end;
                Action::V1Character(v1_portrait::Command::enter_many(raw)?)
            }
            (0x21, 0, [a, b, c, d, flags]) if self.abi == 1 => {
                Action::V1Character(v1_portrait::Command::LeaveMany { ids: [*a, *b, *c, *d, -1], flags: *flags })
            }
            (0x22, 0, [ms, cid, pos, mode]) if self.abi == 1 && *ms >= 0 => {
                Action::V1Character(v1_portrait::Command::PrepareGroup { ms: *ms as u32, cid: *cid, pos: *pos, mode: *mode })
            }
            (0x23, f, words) if self.abi == 1 && f & 0xf == 0 => {
                Action::V1Character(v1_portrait::Command::exec_group(words, f & 0x70 == 0x10, false)?)
            }
            (0x24, 0, [wait]) if self.abi == 1 => Action::V1Character(v1_portrait::Command::ExitGroup(*wait != 0)),
            // cmdDrawZoom 2011 (0xe5cc0): the v1 thirty fields over 2011
            // records; the zoom rectangles are clips of the live background.
            (0x4c, 0x11, []) if self.abi == 3 => {
                let (raw, end) = cstring(&self.bytes, at)?;
                at = end;
                let f: Vec<&[u8]> = raw.split(|b| *b == b',').collect();
                ensure!(f.len() == 30, "unsupported ExHibit cmdDrawZoom layout");
                let mut words = [0; 30];
                for (w, field) in words.iter_mut().zip(f) {
                    *w = native_numbers::integer2011(field.trim_ascii());
                }
                Action::ExpandFlags(draw_zoom_2011(words, midori_background::VIEW)?)
            }
            (0x4c, 0x11, []) if self.abi == 1 => {
                let (raw, end) = cstring(&self.bytes, at)?;
                at = end;
                let f: Vec<&[u8]> = raw.split(|b| *b == b',').collect();
                ensure!(f.len() == 30, "unsupported ExHibit cmdDrawZoom layout");
                let mut words = [0; 30];
                for (w, field) in words.iter_mut().zip(f) {
                    *w = branch::number(field)?;
                }
                Action::V1DrawZoom(words)
            }
            (0x53, 0, []) if self.abi == 1 => Action::ReleaseClip,
            (0x4f, 0, []) if self.abi == 1 => Action::EnterBackup,
            (0x57, 0x01, []) if self.abi == 1 => {
                // cmdEnterBlur (0x70840): channel, layer, ms, snapshot, kernel.
                // Kernels 1 and 2 are the centred 3x3 and the full 5x5 boxes
                // of execBlur (0x3fab0, repeated edges, one division).
                let (raw, end) = cstring(&self.bytes, at)?;
                at = end;
                let f: Vec<&[u8]> = raw.splitn(6, |b| *b == b',').collect();
                ensure!(f.len() >= 5, "short ExHibit cmdEnterBlur");
                let n = |i: usize| branch::number(f[i]);
                let radius = match n(4)? {
                    0 => 0,
                    1 => 1,
                    2 => 2,
                    k => bail!("unsupported ExHibit blur kernel {k}"),
                };
                ensure!(n(1)? == -1 && n(2)? >= 0, "unsupported ExHibit blur layer or time");
                Action::V1EnterBlur(n(2)? as u32, n(3)? != 0, radius)
            }
            (0x58, 0, [_, _]) if self.abi == 1 => Action::V1LeaveBlur,
            // cmdEnterBlur 2011 format 1 (0xe7860 -> enterBlur 0x5f010):
            // channel, layer, time, hex flags, kernel (1..4 = 3x3..9x9 box).
            // Flag 1 blurs the scene surface; the blurred surface crossfades
            // in over the time (mode 9, 16 steps). The CG-surface (2), clip
            // (0x20) and copy-back (0x10) forms are not admitted.
            (0x57, 0x11, []) if self.abi == 3 && self.resident.is_none_or(|r| !r.late()) => {
                let (raw, end) = cstring(&self.bytes, at)?;
                at = end;
                let f: Vec<&[u8]> = raw.splitn(5, |b| *b == b',').map(<[u8]>::trim_ascii).collect();
                ensure!(f.len() == 5, "short ExHibit 2011 cmdEnterBlur");
                let n = |i: usize| native_numbers::integer2011(f[i]);
                let flags = u32::from_str_radix(std::str::from_utf8(f[3])?, 16).context("ExHibit 2011 blur flags")?;
                // Flags 2/4 take the CG surface, 0x20 its clip and 0x10 write
                // the result back; all are the CG blur here.
                ensure!(n(1) == -1 && n(2) >= 0 && flags != 0 && flags & !0x37 == 0 && (0..=4).contains(&n(4)),
                    "unsupported ExHibit 2011 blur layer, time, flags {flags:#x} or kernel");
                Action::MidoriBlur { ms: n(2) as u32, radius: n(4) as u32 }
            }
            // cmdLeaveBlur: channel, release.
            (0x58, 0, [_, release]) if self.abi == 3 && self.resident.is_none_or(|r| !r.late()) => {
                Action::MidoriLeaveBlur(*release != 0)
            }
            (0x54, 1, []) if self.abi == 1 => {
                let (raw, end) = cstring(&self.bytes, at)?;
                at = end;
                Action::V1Handycam(v1_handycam::Command::enter(raw)?)
            }
            (0x55, 1, []) if self.abi == 1 => {
                at = cstring(&self.bytes, at)?.1;
                Action::V1Handycam(v1_handycam::Command::Leave)
            }
            (0x56, f, []) if self.abi == 1 && f & 0xf == 1 => {
                let (raw, end) = cstring(&self.bytes, at)?;
                at = end;
                Action::V1Handycam(v1_handycam::Command::control(raw, f & 0x70 >= 0x10)?)
            }
            // enterClip: x, y, w, h, ms, blur, mode, flags. Flag bit 0 only
            // selects the HQ resample of the settled frame (0x8cab0). A
            // positive blur (0..=16) blends each animated frame with the
            // previous output (TmAsyncMagnify 0x11f00, 0x8bb80); the host has
            // no frame feedback, so the motion itself plays without that trail.
            // Flags 0x400/0x800 mirror the rectangle inside the CG, as for a
            // flipped draw (enterClip 0x397c0).
            (op @ (0x50 | 0x51), 0, [x, y, w, h, ms, blur, mode, flags])
                if self.abi == 1 && *ms >= 0 && (0..=16).contains(blur) && (0..=3).contains(mode)
                    && flags & !0xc01 == 0 =>
            {
                Action::Clip([*x, *y, *w, *h], *ms as u32, *mode, op == 0x50, (*flags & 0xc00) as u16)
            }
            (0x0d, 0, [ms] | [ms, 0] | [ms, 1]) if *ms >= 0 => Action::Wait(*ms as u64),
            (0x71, 1, [id, sound, -1, 0, x, y, w, h]) if *w >= 0 && *h >= 0 => {
                let (raw, end) = cstring(&self.bytes, at)?;
                at = end;
                let path = if *id < 0 {
                    let name = std::str::from_utf8(raw)?.replace('\\', "/");
                    VfsPath::new(Mount::Asset, &name)?.relative().to_owned()
                } else {
                    movie::Movie::path(*id)
                };
                Action::Movie(movie::Movie {
                    cg: (*id >= 0).then_some(*id),
                    path,
                    sound: *sound,
                    rect: [*x, *y, *w, *h],
                })
            }
            (0x72, 0, [wait, fade]) => Action::LeaveMovie(*wait != 0, *fade),
            // cmdPlayVideo (0x689e0): CG id or the string path, colour, minimum
            // ms, volume and an optional rectangle; playVideo blocks until the
            // clip ends.
            (0x70, 1, [id, _color, ms, _volume, x, y, w, h]) if self.abi == 1 && *ms >= 0 => {
                let (raw, end) = cstring(&self.bytes, at)?;
                at = end;
                let path = if *id >= 0 {
                    movie::Movie::path(*id)
                } else {
                    let name = std::str::from_utf8(raw).context("ExHibit video path")?;
                    ensure!(!name.is_empty() && !name.contains(".."), "unsupported ExHibit video path");
                    name.replace('\\', "/")
                };
                let rect = if *w > 0 { [*x, *y, *w, *h] } else { [0; 4] };
                Action::PlayVideo(movie::Movie { cg: (*id >= 0).then_some(*id), path, sound: -1, rect })
            }
            (0x76, 0, [channel, id, slot, x, y, -1, -1, -2, -1])
                if self.abi == 1 && (0..=2).contains(channel) && *id >= 0 && (0..127).contains(slot) => {
                Action::PrepareOpeningDlt(opening_dlt::Placement { id: *id, slot: *slot as u8, origin: [*x, *y] })
            }
            // prepareAnimations (0x3cad0): (id, duration) pairs up to the first
            // negative id, each queued through prepareAnimation with the
            // clip's own interval and an unlimited (-1) duration only.
            (0x79, 0, [channel @ 0..=2, rest @ ..]) if self.abi == 1 && rest.len() == 12 => {
                let mut ids = Vec::new();
                for pair in rest.chunks(2) {
                    if pair[0] < 0 {
                        break;
                    }
                    ensure!(pair[1] == -1, "unsupported ExHibit timed animation clip");
                    ids.push(pair[0]);
                }
                Action::QueueOpeningDlt(*channel as u8, ids)
            }
            // cmdEnterAnimation (0x67400) is initAnimation + execAnimation;
            // cmdViewAnimation (0x67200) also waits in exitAnimation.
            (op @ (0x73 | 0x74), 0x01, []) if self.abi == 1 => {
                let (raw, end) = cstring(&self.bytes, at)?;
                at = end;
                let f = raw.split(|b| *b == b',').map(branch::number).collect::<Result<Vec<_>>>()?;
                ensure!(f.len() == if op == 0x73 { 13 } else { 12 } && f[1] == 0,
                    "unsupported ExHibit animation record layout or path source");
                let (level, ms, rest) = if op == 0x73 { (f[4], f[5], &f[6..12]) } else { (f[4], f[5], &f[6..12]) };
                let mut records = vec![
                    (0x76, vec![f[0], f[2], f[3], rest[0], rest[1], rest[2], rest[3], rest[4], rest[5]], vec![]),
                    (0x77, vec![f[0], level, ms, -1], vec![]),
                ];
                if op == 0x73 {
                    records.push((0x75, vec![f[0], f[12], 1], vec![]));
                }
                Action::Expand(records)
            }
            (0x77, 0, [_channel @ 0..=2, level, duration, -1])
                if self.abi == 1 && (0..=16).contains(level) && *duration >= 0 => {
                Action::StartOpeningDlt(*level as u8, *duration as u32)
            }
            (0x1e, _, _) if self.abi == 1 => {
                let (_, _, end) = branch::envelope(&self.bytes, self.pc)?;
                at = end;
                Action::V1ClearPage(values.first().copied().unwrap_or(0) != 0, values.get(1).copied().unwrap_or(0) as u32)
            }
            (0x1c, 2, [character, ordinal, wait @ (0 | 1), 1, 0, 0, 0]) if self.abi == 1 => {
                let (speaker, end) = cstring(&self.bytes, at)?;
                let (body, end) = cstring(&self.bytes, end)?;
                let say = printer::OrdinarySay::decode(speaker, body)?;
                at = end;
                Action::V1Say(printer::Line {
                    character: u8::try_from(*character)?,
                    ordinal: *ordinal,
                    wait: *wait != 0,
                    say,
                })
            }
            // cmdMessage (2011 0xd76a0): character, ordinal, wait, say flags,
            // three voice words, then the print socket parameters. Socket
            // flag 0x40000000 keeps the area's own placement.
            // The late cmdMessage (0x1837a0) reads the same words; its
            // format 6 adds the two socket words and a third string, the
            // message explain group (say_explain).
            // Wait: 2011 tests the word against zero; the late form reads
            // bit 0 and bit 1 (sub_10238840, not admitted) only.
            // Say flags: bit 3 is replaced by the block flag before say
            // (voice suppression follows the block, not the record); bit 2
            // reaches messageEngine's record word +4, which neither
            // generation reads; bit 28 selects the voice channel. The high
            // nibble 4 (late only) reaches no tested path either.
            (0x1c, 0x22 | 0x42 | 0x62 | 0x63, [character, ordinal, wait, say, 0, 0, 0, 0x4000_0000, -1, -1, 0, 0, tail @ ..])
                if self.abi == 3 && (!matches!(flags, 0x62 | 0x63) || self.resident.is_some_and(|r| r.late()))
                    && matches!((*say >> 28, *say & 0x0fff_ffff & !0xd), (2, 0) | (4, 0))
                    && (*say >> 28 == 2 || self.resident.is_some_and(|r| r.late()))
                    && matches!(tail, [] | [0, -1])
                    && if self.resident.is_some_and(|r| r.late()) { *wait & !5 == 0 } else { *wait >= 0 } =>
            {
                let (speaker, end) = cstring(&self.bytes, at)?;
                let (body, end) = cstring(&self.bytes, end)?;
                at = end;
                let explain = if flags == 0x63 {
                    let (raw, end) = cstring(&self.bytes, at)?;
                    at = end;
                    say_explain::parse(raw, 6)?
                } else {
                    Vec::new()
                };
                let late = self.resident.is_some_and(|r| r.late());
                Action::MidoriSay(u8::try_from(*character)?, speaker.to_vec(), printer::Line {
                    character: u8::try_from(*character)?,
                    ordinal: *ordinal,
                    wait: if late { *wait & 1 != 0 } else { *wait != 0 },
                    say: printer::OrdinarySay::with_markup(None, body)?,
                }, explain)
            }
            (0x30, 1, []) if matches!(self.abi, 1 | 3) => {
                let (raw, end) = cstring(&self.bytes, at)?;
                at = end;
                Action::DefineCharacter(if self.resident.is_some_and(|r| r.late()) {
                    character::Definition::parse_late(raw)?
                } else if self.abi == 3 {
                    character::Definition::parse_2011(raw)?
                } else {
                    character::Definition::parse(raw)?
                })
            }
            (0x31, 1, []) if self.abi == 1 => {
                let (raw, end) = cstring(&self.bytes, at)?;
                at = end;
                Action::DefineBody(character_body::Definition::parse(raw)?)
            }
            (0x31, 0x11, []) if self.abi == 3 => {
                let (raw, end) = cstring(&self.bytes, at)?;
                at = end;
                let late = self.resident.is_some_and(|r| r.late());
                Action::DefineBody2011(character_body::Definition2011::parse_profile(raw, late)?)
            }
            (0x75 | 0x78, 0, [channel, duration, wait])
                if self.abi == 1 && (0..=2).contains(channel) && *duration >= -1 => {
                Action::StopOpeningDlt(*channel as u8, *duration, *wait != 0)
            }
            (0x18 | 0x8c, 0, []) => Action::End,
            (0x11, flags @ (0x01 | 0x12 | 0x21 | 0x31), []) if self.abi == 3 && (flags != 0x31 || self.resident.is_some_and(|r| r.late())) => {
                let (target, end) = cstring(&self.bytes, at)?;
                at = end;
                let condition = if flags == 0x12 {
                    let (when, end) = cstring(&self.bytes, at)?;
                    at = end;
                    Some(when)
                } else {
                    None
                };
                Action::Transfer2011(midori_transfer::Command::parse(target, condition, matches!(flags, 0x21 | 0x31))?)
            }
            (0x11, 0x01, []) if self.abi == 1 => {
                // Without the condition nibble liteExec transfers unconditionally.
                let (name, end) = cstring(&self.bytes, at)?;
                let name = std::str::from_utf8(name)?;
                script_path(name)?;
                at = end;
                Action::Transfer(name.to_owned(), Condition::text(b"*")?)
            }
            (0x11, 0x12, []) => {
                let (name, end) = cstring(&self.bytes, at)?;
                let (condition, end) = cstring(&self.bytes, end)?;
                let when = if condition.is_empty() {
                    Condition::text(b"*")?
                } else {
                    Condition::text(condition)?
                };
                let name = std::str::from_utf8(name)?;
                script_path(name)?;
                at = end;
                Action::Transfer(name.to_owned(), when)
            }
            _ => bail!(
                "unsupported ExHibit opcode {op:#06x} (flags {flags:#04x}, operands {values:?})"
            ),
        };
        self.pc = at;
        self.remaining -= 1;
        Ok(action)
    }
}
/// The image a scene CG id shows: a filtered draw's processed copy, or the
/// CG file.
fn scene_image(
    over: &Option<(i32, String, [u32; 2])>,
    client: ClientId,
    h: &mut dyn HostServices,
    id: i32,
) -> Result<(String, [u32; 2])> {
    if let Some((scene, path, size)) = over
        && *scene == id
    {
        return Ok((path.clone(), *size));
    }
    let asset = format!("res/g/ev/{:02}/{id:04}.gyu", id / 100);
    let size = h.image_size(client, &asset)?;
    Ok((asset, size))
}

/// cmdEnterCharacters 2011 with a reference layer (flag 2, fields 49–51):
/// the view below the listed layers is captured into that layer, every
/// character enters at once (255) behind it, then the layer fades out over
/// the given time — as billboard, enter and removal records.
/// action250's operands: flags (bit 0 adds action51, bit 7 changes only the
/// result code), a precondition dialog id and the settings path.
fn settings_call(raw: &[u8]) -> Result<VfsPath> {
    let f: Vec<&[u8]> = raw.splitn(7, |b| *b == b',').collect();
    ensure!(f.len() == 7, "short ExHibit action250 record");
    let n = |i: usize| native_numbers::integer2011(f[i]);
    ensure!(n(2) & 1 == 0 && n(3) <= 0 && n(4) == 0 && n(5) == 0,
        "unsupported ExHibit action250 flags or precondition dialog");
    rnf::path(f[6])
}

/// cmdExitFaceUp 2011 (0x101c10), format 2: 52 fields. Covers the view
/// with a snapshot (or a solid colour when flag 0x80 is set) on the field-1
/// layer, rebuilds the scene below it (optional removal 0x10000000, CG draw
/// 0x20000000, clearAll 0x800000, six actor entries 0x40000000) and removes
/// the cover over the field-3 time. Audio fades follow flags 0x400/0x800/0x1000.
fn exit_face_up_2011(raw: &[u8]) -> Result<Vec<(u16, u8, Vec<i32>, Vec<Vec<u8>>)>> {
    let f: Vec<&[u8]> = raw.split(|b| *b == b',').collect();
    ensure!(f.len() == 52, "unsupported ExHibit 2011 exit-face-up field count {}", f.len());
    let n = |i: usize| branch::number(f[i]);
    let flags = n(0)? as u32;
    // Flag 0x2000 fades environment voices, which the 2011 resident never
    // starts (the late 0xf0/0xf1 lanes); nothing is playing to fade.
    // Flag 0x200 brackets the cover with RetouchPrintManager::enterClear/
    // leaveClear; the text clear is applied when the cover completes.
    let clear = |r: &mut Vec<(u16, u8, Vec<i32>, Vec<Vec<u8>>)>, ms: i32| {
        if flags & 0x200 != 0 {
            r.push((0x1e, 0x10, vec![1, ms], vec![]));
        }
    };
    let layer = n(1)?;
    let time = n(3)?;
    ensure!(time >= -1, "invalid ExHibit 2011 exit-face-up time");
    let audio = |r: &mut Vec<(u16, u8, Vec<i32>, Vec<Vec<u8>>)>, ms: i32| {
        if flags & 0x400 != 0 {
            r.push((0x33, 0, vec![ms, 0], vec![]));
        }
        if flags & 0x800 != 0 {
            r.push((0x35, 0, vec![ms], vec![]));
        }
        if flags & 0x1000 != 0 {
            r.push((0x37, 0, vec![ms], vec![]));
        }
    };
    let mut r = Vec::new();
    let solid = flags & 0x80 != 0;
    if solid {
        // Field 2 is "rrggbb.time"; the cover fades in over that time.
        // The time follows the last '.'; a snapshot list left in the colour
        // ("-1.0-699.400") parses as colour 0.
        let mut parts = f[2].rsplitn(2, |b| *b == b'.');
        let time_field = parts.next().unwrap_or_default();
        let colour_field = parts.next();
        let mut parts = colour_field.into_iter().chain(std::iter::once(time_field));
        // rrggbb2colorref parses "0x" + field: leading hex digits only
        // (atoi of "0x…" yields 0 otherwise), then swaps to COLORREF.
        let rgb = parts.next().unwrap_or_default().iter()
            .map_while(|b| (*b as char).to_digit(16))
            .fold(0u32, |v, d| v.wrapping_mul(16).wrapping_add(d));
        let color = (rgb & 0xff) << 16 | rgb & 0xff00 | rgb >> 16 & 0xff;
        let ms = branch::number(parts.next().context("missing ExHibit exit-face-up cover time")?)?;
        ensure!((0..=600_000).contains(&ms), "unsupported ExHibit 2011 exit-face-up cover time");
        audio(&mut r, if ms == 0 { 0 } else { ms + 200 });
        let effect = if ms == 0 { 1 } else { 9 };
        r.push((0x5e, 0x41, vec![], vec![format!(
            "1,{layer},0,{color},0,0,-1,-1,{ms},{effect},16,0,-2,0,0,0,0,-1,0,0,*,0,0,-1,-1,-1,0,0,0,0,font").into_bytes()]));
        clear(&mut r, ms);
    } else {
        let list = match f[2] {
            b"" | b"*" => {
                let top = view_definitions::layer2011(layer)?;
                if top <= 0 { b"-1".to_vec() } else { format!("-1.0-{}", top - 1).into_bytes() }
            }
            list => list.to_vec(),
        };
        let mut record = format!("3,{layer},0,0,0,0,-1,-1,0,255,16,0,-2,0,0,0,0,-1,536870912,0,").into_bytes();
        record.extend(&list);
        record.extend(b",0,0,-1,-1,-1,0,0,0,0,font");
        r.push((0x5e, 0x41, vec![], vec![record]));
    }
    if flags & 0x1000_0000 != 0 {
        r.push((0x5f, 0x21, vec![], vec![format!("{},0,0,*", n(4)?).into_bytes()]));
    }
    if flags & 0x2000_0000 != 0 {
        let [x, y, w, h] = if flags & 1 != 0 { [n(6)?, n(7)?, n(8)?, n(9)?] } else { [0; 4] };
        let rect = if w > 0 && h > 0 { [x, y, w, h] } else { [0; 4] };
        let fw = if flags & 2 != 0 { 0x10000 } else { 0 };
        r.push((0x4a, 0, vec![n(5)?, 255, 0, 0, 0, 0, 0, rect[0], rect[1], rect[2], rect[3], -1, -1, fw, 0, 0], vec![]));
    }
    if flags & 0x80_0000 != 0 {
        r.push((0xfff1, 0, vec![], vec![]));
    }
    if flags & 0x4000_0000 != 0 {
        for i in 0..6 {
            let at = 10 + 7 * i;
            let cid = n(at)?;
            if cid == -1 {
                continue;
            }
            let pose = n(at + 1)?;
            if pose == -1 {
                // RetouchAdvCharacter::leave(255, ..): immediate.
                r.push((0x26, 0x21, vec![], vec![format!("{cid},255,0,-1,-1,0,*").into_bytes()]));
                continue;
            }
            let pos = n(at + 3)?;
            let high = (pos as u32) >> 16;
            // cmdEnterCharacter's "position of another character" form is not part of this path.
            let other = i32::from(pos as i16);
            ensure!(high == 0 || high == 0xffff || pos & 0x20000 == 0 || !(1..=255).contains(&other),
                "unsupported ExHibit 2011 exit-face-up relative actor position");
            r.push((0x25, 0x20, vec![cid, pose, n(at + 2)?, pos, 255, n(at + 4)?, 0, -1, -12345, n(at + 5)?, n(at + 6)?], vec![]));
        }
    }
    if time != -1 {
        if !solid {
            audio(&mut r, if time == 0 { 0 } else { time + 200 });
        }
        r.push((0x5f, 0x21, vec![], vec![format!("{layer},{time},0,*").into_bytes()]));
        if !solid {
            clear(&mut r, time);
        }
    }
    Ok(r)
}

fn covered_enter_2011(raw: &[u8]) -> Result<Option<Vec<(u16, u8, Vec<i32>, Vec<Vec<u8>>)>>> {
    let f: Vec<&[u8]> = raw.splitn(52, |b| *b == b',').collect();
    let n = |i: usize| -> Result<i32> {
        match f.get(i) {
            Some(v) if !v.is_empty() => branch::number(v),
            _ => Ok(0),
        }
    };
    let flags = n(0)?;
    if flags & 2 == 0 || n(49)? < 0 {
        return Ok(None);
    }
    ensure!(flags & !2 == 0, "unsupported ExHibit 2011 covered enter flags {flags:#x}");
    let layer = n(49)?;
    let list = f.get(50).copied().unwrap_or_default();
    let ms = n(51)?;
    let mut csv = format!("3,{layer},0,0,0,0,0,0,0,1,16,0,-2,0,0,0,0,-1,0,0,").into_bytes();
    csv.extend_from_slice(list);
    csv.extend_from_slice(b",0,0,-1,-1,-1,0,0,0,0,font");
    let mut records = vec![(0x5e, 0x41, vec![], vec![csv])];
    for g in 0..6 {
        let b = 1 + g * 8;
        let cid = n(b)?;
        if cid == -1 {
            continue;
        }
        records.push((0x25, 0x20, vec![cid, n(b + 1)?, n(b + 2)?, n(b + 3)?, 255, -1, 0, n(b + 4)?, n(b + 5)?, n(b + 6)?, n(b + 7)?], vec![]));
    }
    records.push((0x5f, 0x21, vec![], vec![format!("{layer},{ms},0,*").into_bytes()]));
    Ok(Some(records))
}

/// cmdBillboard 2011 format 4 (0xff5b0): 31 split fields; the four extra
/// fields after the name (21–24) must hold their defaults 0,0,-1,-1. The
/// record becomes the v1 extended layout with the layer mapped through the
/// 2011 table. Surface flags 16 (palette key flag) and 0x20000000 (a layer
/// attribute without visible effect) are accepted.
fn billboard_2011(raw: &[u8], late: bool) -> Result<(i32, Vec<u8>, Vec<u8>, Option<([i32; 4], [i32; 2])>, Property)> {
    let f: Vec<&[u8]> = raw.splitn(31, |b| *b == b',').collect();
    ensure!(f.len() == 31, "short ExHibit 2011 billboard record");
    let n = |i: usize| branch::number(f[i]);
    let flags = n(18)?;
    // The late CG source (UxAdvSystem::billboard 0xbeb30) crops fields
    // 21–24 (x, y, w, h; -1 is the image size) and, with flag 0x800 (which
    // cmdBillboard strips before the surface properties), stretches the
    // crop to fields 6/7. Surface bits 0x8 (an alpha work surface) and
    // 0x200 change no pixels.
    let crop = if [n(21)?, n(22)?, n(23)?, n(24)?] == [0, 0, -1, -1] {
        None
    } else {
        ensure!(n(0)? == 0, "unsupported ExHibit 2011 billboard extension fields");
        let size = if flags & 0x800 != 0 { [n(6)?, n(7)?] } else { [n(23)?, n(24)?] };
        Some(([n(21)?, n(22)?, n(23)?, n(24)?], size))
    };
    let flags = flags & !(0x800 | 0x200 | 0x8);
    // setSurfaceProperty (late 0xd8e10, 2011 alike): bits 0..1 give a 24-bit
    // surface an alpha plane filled with 0 (createAlpha); 0x1000000 tints
    // the surface by field 19 (0xRRGGBB) over the (30R + 59G + 11B) / 100
    // luminance, channel = (c + 1) * L >> 8.
    ensure!(flags & !(16 | 3 | 0x100_0000 | 0x2000_0000) == 0 && (flags & 0x100_0000 != 0 || n(19)? == 0),
        "unsupported ExHibit 2011 billboard surface property {flags:#x}");
    let property = Property {
        transparent: flags & 3 != 0,
        tint: (flags & 0x100_0000 != 0).then(|| n(19)).transpose()?.map(|c| c as u32 & 0xff_ffff),
    };
    let slot = if late { view_definitions::layer_late(n(1)?)? } else { view_definitions::layer2011(n(1)?)? };
    let mut out = Vec::new();
    for (i, field) in f.iter().enumerate() {
        if (21..=24).contains(&i) {
            continue;
        }
        if !out.is_empty() {
            out.push(b',');
        }
        match i {
            1 => out.extend(slot.to_string().as_bytes()),
            18 | 19 => out.push(b'0'),
            _ => out.extend_from_slice(field),
        }
    }
    Ok((n(0)?, out, f[20].to_vec(), crop, property))
}

/// The cmdBillboard surface properties beyond the v1 layout.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Property {
    pub transparent: bool,
    pub tint: Option<u32>,
}

/// cmdDrawZoom as 2011 records: a sound, a zoom of the live background
/// into the first rectangle while the plane layer fades in with its colour,
/// the colour fill, then the new CG zoomed from the second rectangle to the
/// third as the plane is removed, and the second sound.
fn draw_zoom_2011(f: [i32; 30], [vw, vh]: [u32; 2]) -> Result<Vec<(u16, u8, Vec<i32>, Vec<Vec<u8>>)>> {
    let [id, ms, x, y, w, hh, blur, mode, plane, color, ms2, x2, y2, w2, h2, x3, y3, w3, h3, blur2, mode2, flags,
        sound, sl, sr, sound_fade, sound2, sl2, sr2, sound2_fade] = f;
    ensure!(ms >= 0 && ms2 >= 0 && flags & !0x10000 == 0, "unsupported ExHibit drawZoom operands");
    let mut r: Vec<(u16, u8, Vec<i32>, Vec<Vec<u8>>)> = Vec::new();
    let leave_clip = (0x52, 0u8, vec![0; 10], Vec::new());
    if sound >= 0 {
        r.push((0x38, 0x10, vec![sound, sl, sr, 1, 0], Vec::new()));
    }
    r.push((0x51, 0, vec![x, y, w, hh, ms, blur, mode, 0], Vec::new()));
    if plane >= 0 {
        if ms > 300 {
            r.push((0x0d, 0, vec![ms - 300], Vec::new()));
        }
        let solid = format!("1,{plane},0,{color},0,0,{vw},{vh},300,9,16,0,-2,0,0,0,0,-1,0,0,*,0,0,-1,-1,-1,0,0,0,0,font,0,400,20,18,128,2,0,16777215");
        r.push((0x5e, 0x41, Vec::new(), vec![solid.into_bytes()]));
    }
    r.push(leave_clip.clone());
    if sound >= 0 {
        r.push((0x39, 0x10, vec![sound_fade.max(0), 1, 0], Vec::new()));
    }
    if plane >= 0 {
        r.push((0x4a, 0, vec![color | i32::MIN, 255, 0, 0, 0, 0, 0, 0, 0, 0, 0, -1, -1, 0, 0, 0], Vec::new()));
    }
    if sound2 >= 0 {
        r.push((0x38, 0x10, vec![sound2, sl2, sr2, 1, 0], Vec::new()));
    }
    if id >= 256 {
        r.push((0x4a, 0, vec![id, 255, 0, 0, 0, 0, 0, 0, 0, 0, 0, -1, -1, 0, 0, 0], Vec::new()));
        r.push((0x51, 0, vec![x2, y2, w2, h2, 0, 0, 0, 0], Vec::new()));
        r.push((0x51, 0, vec![x3, y3, w3, h3, ms2, blur2, mode2, 0], Vec::new()));
        if plane >= 0 {
            r.push((0x5f, 0x21, Vec::new(), vec![format!("{plane},0,0,*").into_bytes()]));
        }
        if flags & 0x10000 == 0 {
            r.push(leave_clip);
        }
    } else if plane >= 0 {
        r.push((0x5f, 0x21, Vec::new(), vec![format!("{plane},0,0,*").into_bytes()]));
    }
    if sound2 >= 0 {
        r.push((0x39, 0x10, vec![sound2_fade.max(0), 1, 0], Vec::new()));
    }
    Ok(r)
}

/// The 2011/late cmdDraw flashback forms (effect -2 white, -3 with the
/// COLORREF in word 2; 2011 flashback2 0x66ee0) as 2011 records: selector
/// 529 plays the effect sound (default 216) on slot 1, fades the slot-125
/// cover (lid 50) in over word 3 (default 100), draws at once and fades the
/// cover out over word 12 (default 1200); selectors 10..23 and 26..37 draw
/// with that effect (sound default 26, time default 500); selector 1 draws
/// immediately. The sound is left (waited) after the draw.
fn flashback_records_2011(w: &[i32]) -> Result<Vec<(u16, u8, Vec<i32>, Vec<Vec<u8>>)>> {
    let [id, kind, colour, out, _, _, _, x, y, rw, rh, sound, back, flags, selector, extra] = w[..] else {
        bail!("unsupported ExHibit 2011 flashback record")
    };
    let rect = if rw > 0 { [x, y, rw, rh] } else { [0; 4] };
    let rgb = if kind == -2 { 0xff_ffff } else { (colour & 0xff) << 16 | colour & 0xff00 | colour >> 16 & 0xff };
    let draw = |mode: i32, param: i32, ms: i32| (0x4a, 0u8,
        vec![id, mode, param, ms, 0, 0, 0, rect[0], rect[1], rect[2], rect[3], -1, -1, flags, 0, extra], Vec::new());
    let play = |r: &mut Vec<(u16, u8, Vec<i32>, Vec<Vec<u8>>)>, sound: i32| if sound != 0 {
        r.push((0x38, 0x10, vec![sound, 256, 256, 1, 0], Vec::new()));
    };
    let mut r = Vec::new();
    match selector {
        529 => {
            let sound = if sound < 0 { 216 } else { sound };
            let out = if out == -1 { 100 } else { out };
            let back = if back == -1 { 1200 } else { back };
            ensure!(out >= 0 && back >= 0, "invalid ExHibit 2011 flashback time");
            play(&mut r, sound);
            let effect = if out == 0 { 255 } else { 9 };
            r.push((0x5e, 0x41, Vec::new(), vec![format!(
                "1,50,0,{rgb},0,0,-1,-1,{out},{effect},16,0,-2,1,0,0,0,-1,0,0,*,0,0,-1,-1,-1,0,0,0,0,font").into_bytes()]));
            r.push(draw(255, 0, 0));
            r.push((0x5f, 0x21, Vec::new(), vec![format!("50,{back},0,*").into_bytes()]));
            if sound != 0 {
                r.push((0x39, 0x10, vec![0, 1, 0], Vec::new()));
            }
        }
        10..=23 | 26..=37 => {
            let sound = if sound < 0 { 26 } else { sound };
            play(&mut r, sound);
            r.push(draw(selector, colour, if out == -1 { 500 } else { out }));
            if sound != 0 {
                r.push((0x39, 0x10, vec![0, 1, 0], Vec::new()));
            }
        }
        1 => r.push(draw(1, colour, 0)),
        _ => bail!("unsupported ExHibit 2011 flashback selector {selector}"),
    }
    Ok(r)
}

/// cmdDraw's flashback forms (effect -2/-3, 0x6da70) as ordinary records.
fn flashback_records(w: &[i32]) -> Result<Vec<(u16, Vec<i32>, Vec<Vec<u8>>)>> {
    let selector = w[14];
    let a13 = if w.len() == 16 { w[15] } else { 0 };
    let id = w[0];
    let flags = w[13];
    let rect = if w[9] != 0 { [w[7], w[8], w[9], w[10]] } else { [0; 4] };
    // flashback2 swaps the COLORREF word to 0xRRGGBB; flashback is white.
    let rgb = if w[1] == -2 { 0xff_ffff } else { w[2] & 0xff_ffff };
    let sound = w[11];
    let mut r: Vec<(u16, Vec<i32>, Vec<Vec<u8>>)> = Vec::new();
    ensure!(a13 == 0, "unsupported ExHibit flashback audio flags");
    if selector == 529 {
        let sound = if sound < 0 { 216 } else { sound };
        let out = if w[3] == -1 { 100 } else { w[3] };
        let back = if w[12] == -1 { 1200 } else { w[12] };
        ensure!(out >= 0 && back >= 0, "invalid ExHibit flashback time");
        if sound != 0 {
            r.push((0x38, vec![sound, 256, 256, 1], vec![]));
        }
        // fadeOut(ms, colour, layer 50, 16) covers the view (negative size).
        let solid = format!("1,50,0,{rgb},0,0,-1,-1,{out},9,16,0,-2,0,0,0,0,-1,0,0,*,-1,0,0,0,0,font");
        r.push((0x5e, vec![], vec![solid.into_bytes()]));
        r.push((0x4a, vec![id, 255, 0, 0, 0, 0, 0, rect[0], rect[1], rect[2], rect[3], -1, -1, flags, 0], vec![]));
        // fadeIn(ms, 50) then removes the cover.
        r.push((0x5f, vec![50, back], vec![]));
        if sound != 0 {
            r.push((0x39, vec![0, 1], vec![]));
        }
        return Ok(r);
    }
    ensure!((10..=23).contains(&selector) || (26..=37).contains(&selector), "unsupported ExHibit flashback selector {selector}");
    let sound = if sound < 0 { 26 } else { sound };
    let ms = if w[3] == -1 { 500 } else { w[3] };
    if sound != 0 {
        r.push((0x38, vec![sound, 256, 256, 1], vec![]));
    }
    r.push((0x4a, vec![id, selector, w[2], ms, 0, 0, 0, rect[0], rect[1], rect[2], rect[3], -1, -1, flags, 0], vec![]));
    if sound != 0 {
        r.push((0x39, vec![0, 1], vec![]));
    }
    Ok(r)
}

/// Map a rectangle in view pixels of an enterBackup snapshot to the CG
/// pixels of the rectangle `backup` that snapshot showed.
fn backup_rect(backup: [i32; 4], [x, y, w, h]: [i32; 4], [vw, vh]: [u32; 2]) -> [i32; 4] {
    let [bx, by, bw, bh] = backup;
    let s = |v: i32, extent: i32, view: u32| (i64::from(v) * i64::from(extent) / i64::from(view.max(1))) as i32;
    [bx + s(x, bw, vw), by + s(y, bh, vh), s(w, bw, vw), s(h, bh, vh)]
}

/// Engine id of a glitched scene surface (above the background).
const GLITCH_LAYER: u32 = 0x4558_4700;

/// Engine id of the 2011 blurred scene surface (above the background).
const MIDORI_BLUR_LAYER: u32 = 0x4558_4200;
/// The native slot manpu deltas play on (the top of the late table).
const MANPU_SLOT: u8 = 0xe8;

/// Encode ordinary records as a stand-alone RLD for a composite record's
/// expansion. Each record is (opcode, words, strings).
fn inline_script(abi: u32, resident: Option<profile::Resident>, records: &[(u16, Vec<i32>, Vec<Vec<u8>>)]) -> Result<Script> {
    // The high nibble of the flags byte selects a string layout variant;
    // composite expansions use the extended variant for string records.
    let flagged: Vec<_> = records.iter()
        .map(|(op, w, s)| (*op, if s.is_empty() { 0 } else { 0x20 | s.len() as u8 }, w.clone(), s.clone()))
        .collect();
    inline_script_flags(abi, resident, &flagged)
}

/// Inline records with explicit header flags (format nibble and string count).
fn inline_script_flags(abi: u32, resident: Option<profile::Resident>, records: &[(u16, u8, Vec<i32>, Vec<Vec<u8>>)]) -> Result<Script> {
    let mut bytes = b"\0DLR".to_vec();
    bytes.extend(abi.to_le_bytes());
    let origin: u32 = if abi == 3 { 12 } else { 16 };
    bytes.extend(origin.to_le_bytes());
    bytes.extend((records.len() as u32).to_le_bytes());
    for (op, flags, words, strings) in records {
        ensure!(words.len() < 256 && strings.len() < 16 && usize::from(flags & 15) == strings.len(),
            "oversized or inconsistent ExHibit inline record");
        let header = u32::from(*op) | (words.len() as u32) << 16 | u32::from(*flags) << 24;
        bytes.extend(header.to_le_bytes());
        for w in words {
            bytes.extend(w.to_le_bytes());
        }
        for text in strings {
            bytes.extend(text);
            bytes.push(0);
        }
    }
    let mut script = Script::new(bytes, abi)?;
    script.resident = resident;
    Ok(script)
}

fn cstring(bytes: &[u8], at: usize) -> Result<(&[u8], usize)> {
    let tail = bytes.get(at..).context("missing RLD string")?;
    let n = tail
        .iter()
        .position(|b| *b == 0)
        .context("unterminated RLD string")?;
    Ok((&tail[..n], at + n + 1))
}
/// RLD v1 load paths in progress (v1_load).
enum V1Load {
    /// The slot indices for the load screen (result register and
    /// position) or for restart (None).
    Indices(Task<v1_load::Indices>, Option<(i32, [i32; 2])>),
    Screen(Box<v1_load::Screen>, v1_load::Indices, i32),
    /// loadEngine's slot read, with the screen's result register.
    Body(Task<v1_load::Body>, Option<i32>),
    /// system_dialog(4) is open; the URL and the IDYES button id.
    Confirm(String, i32),
    Url(Box<dyn crysirror_core::service::DesktopRequestJob>),
}

enum ConfigPhase {
    Proxy(Task<Option<Vec<u8>>>),
    Layout(Task<Vec<u8>>),
    Open(Box<config_screen::Screen>),
    Reload(Box<config_screen::Screen>, Task<Vec<rnf::Directive>>),
}

#[derive(Debug, PartialEq)]
enum Action {
    LateFlow(later_flow::Flow),
    V1Say(printer::Line),
    /// The 2011 say: character, authored speaker bytes, line.
    /// The say and its timed message explain records (late format 6).
    MidoriSay(u8, Vec<u8>, printer::Line, Vec<say_explain::Item>),
    EnvVoice(env_voice::Command),
    Mosaic(mosaic::Mosaic),
    Glitch(glitch::Glitch),
    SelectItemIf(branch::Condition, select_items::Button),
    WaitForSelection2011 { group: u8, regs: [i32; 5], flags: u32, timeout: Option<u64> },
    /// cmdBillboard source 3 with one layer: the destination slot takes a
    /// copy of the aliased layer at its place, then shows or fades in.
    CopyLayer { slot: u8, alias: i32, level: Option<u8>, fade: Option<u32> },
    EnterTransform(transform::Enter),
    LeaveTransform(u8, bool),
    /// cmdCorrectCharacter: character, body, offset (None clears), whether
    /// to store it for later entries and whether to set the entered pair.
    CorrectCharacter { cid: i32, body: i32, offset: Option<[i32; 2]>, store: bool, entered: bool },
    ClearCharacterCorrections,
    LeaveGlitch(u8),
    /// cmdSetDoneFlag: kind, set/clear and (first, last, range) items.
    SetDoneFlag { kind: u8, set: bool, items: Vec<(i32, i32, bool)> },
    TimeKeeperStart(time_keeper::Start),
    MidoriSePick(sound::SePick),
    MidoriSeVoiceStop(u32),
    /// A system-register assignment followed by flushSysreg: S0 is cleared
    /// and the system bank is written to the native system file.
    ChangeAndFlush(Change),
    /// 2011 blur of the scene surface: crossfade time and box radius.
    MidoriBlur { ms: u32, radius: u32 },
    MidoriLeaveBlur(bool),
    /// cmdSetVolume: lane (0 music, 1 environment, 2 loop effect), levels,
    /// time and whether the command waits for the ramp.
    SetVolume { lane: u8, levels: [i32; 2], ms: u32, wait: bool },
    WaitVolumeFade(u8),
    TimeKeeperCheck(time_keeper::Check),
    MidoriClearMessage(u32),
    V1ClearPage(bool, u32),
    V1AutoSave(Vec<u8>),
    LateAssign(late_numeric::Assignment),
    LateRangeFill(late_numeric::RangeFill),
    LateScreenUpdate(later_screen::Command),
    FavoriteVoice(favorite_voice::Call),
    LateText(later_text::Command),
    NativeMethodReturn,
    SkipBlock(bool),
    /// CG or colour, ms, crop, keep clip, transition, through the current
    /// clip, surface filter bits.
    Draw(i32, u64, [i32; 4], bool, clip::Transition, bool, u32),
    V1SceneFade(scene_fade::Kind),
    DefineLocalControls(local_controls::Definition),
    DefineCharacter(character::Definition),
    DefineBody(character_body::Definition),
    V1Character(v1_portrait::Command),
    V1Handycam(v1_handycam::Command),
    V1Parax(v1_parax::Command),
    V1Raster(v1_raster::Command),
    V1SolidBillboard(surfaces::Solid),
    SnapshotBillboard(surfaces::Snapshot),
    MidoriSceneFade { flags: [u32; 2], ms: i32, extra: i32, color: i32, layer: i32 },
    /// sceneFadeOut 2011 cleanup between the cover and the solid draw.
    MidoriSettle { flags: [u32; 2] },
    /// removeBillboardEx mode 3: the layer leaves through a numbered rule.
    /// removeBillboardEx with a rule image (TmAsyncAlphaTransition): the
    /// asset path under res/g/gn/m, mirrors (bit 0 horizontal, bit 1
    /// vertical), whether a differently sized image is stretched, inversion.
    RuleRemoveSurface { slot: u8, ms: u32, rule: String, flip: u8, stretch: bool, invert: bool },
    /// cmdBillboard source 2 with an optional (milliseconds, level) fade-in.
    FadedSurface(surfaces::Surface, Option<(u32, u8)>),
    /// liteExec case 12: setBlockMessage then UxAdvSystem::autoSave.
    V3BlockMessage(Vec<u8>),
    /// action242: character, body, face, channel and animation program.
    FaceSequence(u8, i32, i32, i32, Vec<u8>),
    /// action280: UxLocalCtrl::notify(code, slot or -1).
    NotifyControls(i32, i32),
    /// action250: read an RNF settings file and apply its directives.
    LoadSettings(VfsPath),
    /// action269 modes 0/1: the user shortcut file, else the given one.
    LoadShortcuts { user_first: bool, path: VfsPath },
    ClearCharacters,
    SettleV1Clip(Option<[i32; 4]>, u32, i32),
    V1WorkSurface(i32, [i32; 4]),
    V1DrawZoom([i32; 30]),
    ReleaseClip,
    DefineV1View(u16, Vec<u8>),
    EnterBackup,
    /// enterBlur(channel, ms, snapshot, box radius) and leaveBlur(channel, wait).
    V1EnterBlur(u32, bool, u16),
    V1LeaveBlur,
    /// A composite record expanded into ordinary records.
    Expand(Vec<(u16, Vec<i32>, Vec<Vec<u8>>)>),
    /// Records with explicit header flags (v3 format nibbles).
    ExpandFlags(Vec<(u16, u8, Vec<i32>, Vec<Vec<u8>>)>),
    DefineBody2011(character_body::Definition2011),
    DefineMidoriActorSlot(midori_actor::Definition),
    MidoriColorFilter(midori_color_filter::ColorFilter),
    DrawMidoriBackground(midori_background::Draw),
    PanMidoriBackground(midori_background::MoveCrop),
    MidoriPosition(midori_positions::PositionCommand),
    DrawMidoriActor(midori_actor::Draw),
    ClearMidoriActor((usize, Option<i32>)),
    DefineMidoriAmbient(midori_ambient::Definition),
    MidoriAmbient(midori_ambient::Command),
    MidoriChannelVolume(midori_volume::Command),
    MidoriMusic(midori_music::Track),
    StopMidoriMusic(u32),
    MidoriEntryName(midori_state::EntryAssignment),
    DefineDebug(midori_prelude::DebugDefinition),
    DefineMidoriMarker(midori_prelude::MarkerDefinition),
    DefineMidoriControlPart(midori_control_parts::Part),
    DefineNotification(midori_control_parts::Notification),
    DefineNotifications(Vec<midori_control_parts::Notification>),
    DefineV3Control(Box<v3_control::Definition>),
    DefineMidoriControlParts(midori_control_parts::Parts),
    DefineMidoriShortcut(midori_shortcuts::Define),
    MidoriControlSounds(midori_control_parts::SoundUpdate),
    BindMidoriControlSound(midori_control_sound::Command),
    LocalControlScope(bool),
    MessageFrame(u8),
    OpenMessageBackdrop,
    CloseV1MessageBackdrop(u32),
    DefineMessageArea(message_area::Area),
    DefineMidoriArea(midori_message::AreaDefinition),
    SelectMidoriFrame(registers::Expression, Option<i32>),
    ChangeMidoriVisibility(midori_message::Visibility),
    Billboard(billboard::Billboard),
    Surface(surfaces::Surface),
    SelectItem(select_items::Button),
    WaitForSelection(u8, i32),
    ExitSelection(u8),
    RemoveItems(i32, i32, i32, i32),
    RemoveSurface(u8, u32),
    V1CgBillboard(v1_image_billboard::Draw),
    DisableButton(i32, i32),
    ExperienceGate(v1_services::ExperienceGate),
    IgnoredExperienceBank,
    LoadV1Entry(usize),
    /// cmdExHIBIT 2: the native load screen; R`result` = 1 after a load.
    V1LoadScreen { result: i32, at: [i32; 2] },
    /// cmdExHIBIT 3: restart from the newest slot.
    V1Restart,
    /// cmdExHIBIT 24: execLoad raises the pending LoadException.
    V1ExecLoad,
    /// cmdExHIBIT 25: confirm with dialog 4, then open the URL.
    V1OpenUrl(Vec<u8>),
    DefineV1Dialog(v1_dialog::Dialog),
    DefineV3Dialog(v1_dialog::DialogV3),
    V1GalleryMovies(movie::Gallery),
    /// liteDrawCharacters (true) or liteDrawEvents (false).
    V1GalleryEvents(bool, Vec<v1_gallery::Item>),
    /// cmdCgMode (0x84).
    CgMode(cg_mode::Command),
    /// cmdExHIBIT 51: an image copied onto a layer surface.
    PasteImage(system_screens::Paste),
    /// A v1 select item disabled when the condition holds.
    DisableButtonIf(Condition, i32, i32),
    /// Midori action350 screens: mode and the register or layer.
    MidoriChart(i32, i32),
    /// cmdEnterBlink: looping level changes on layers.
    Blink(Vec<scene_effects::Blink>),
    /// cmdLayerFilter: tints over layers.
    LayerFilter(Vec<scene_effects::LayerFilter>),
    /// cmdZoomSnap: a radially blurred snapshot on a layer.
    ZoomSnap(scene_effects::ZoomSnap),
    /// cmdRetMessage (late 0x18aea0): a line break in the open message
    /// (flag 1 also marks the history).
    RetMessage(bool),
    /// cmdManpu: a delta image drawn over a character.
    Manpu(scene_effects::Manpu),
    /// cmdFocus: depth-of-field blur over characters and the background.
    Focus(scene_effects::Focus),
    /// cmdFrame 0x11: open the message window with the controls.
    OpenFrame { frame: i32, ms: i32 },
    /// System-screen action-table entries (replay, library, layer stack).
    ScreenAction(screen_actions::Command),
    /// cmdCopyLayer / cmdDrawLayer onto a layer surface.
    DrawLayer(system_screens::LayerDraw),
    PrepareV1Effect(i32, i32),
    PreCache(Option<VfsPath>, u32),
    EntryNameV1(v1_services::Entry),
    DefineSelect2011(u8, Vec<u8>),
    DefineViews(view_definitions::Definition, bool, Vec<u8>),
    PlaceLoadPage([i32; 3]),
    ControlInput(i32, bool, bool),
    ControlInputRange(i32, i32, bool, bool),
    Question(question::Ask),
    V1Still([i32; 6], bool),
    LeaveCompletedClip,
    RetireV1Clip(bool),
    PanelAnimation(panel_animation::Spec),
    /// A late move/fade record whose fields hold expressions.
    PanelAnimationExpr(panel_animation::Kind, Vec<u8>),
    LeavePanelAnimation(panel_animation::Kind, i32, bool),
    SnapPanelAnimation(panel_animation::Kind, i32),
    /// The final flag is native `clip`: enterClip then a waiting leaveClip.
    Clip([i32; 4], u32, i32, bool, u16),
    Change(Change),
    CancelSkip,
    CancelAuto,
    QuerySlots(i32),
    Sound(sound::Sound),
    MidoriEffect(sound::Effect2011),
    Environment(environment::Definition),
    Wait(u64),
    Transfer(String, Condition),
    Transfer2011(midori_transfer::Command),
    Block(branch::Block),
    Branch(u16, i32, Condition),
    Label,
    Movie(movie::Movie),
    LeaveMovie(bool, i32),
    PlayVideo(movie::Movie),
    PrepareOpeningDlt(opening_dlt::Placement),
    QueueOpeningDlt(u8, Vec<i32>),
    StartOpeningDlt(u8, u32),
    StopOpeningDlt(u8, i32, bool),
    // ui fork
    /// Script views and their select items (0xcb..0xcf, 0x5a).
    ScriptView(script_view::Command),
    /// action268: the native system option byte +67 (mode, flags).
    SystemOption67(i32, i32),
    // fx fork
    /// 2011/late cmdClip (wait) or cmdEnterClip on the retained CG.
    MidoriClip(midori_clip::Enter),
    CreateClipper(clipper::Create),
    /// A clipper id, or every clipper.
    DestroyClipper(Option<u8>),
    // anim fork
    Animation(midori_animation::Enter),
    /// enterInvisibleWindow(flags, time) / leaveInvisibleWindow(time).
    TempHideFrame { flags: u32, ms: i32 },
    TempShowFrame(i32),
    FaceUp(face_up::FaceUp),
    // save fork: built by the save/load screens and action151.
    /// save()/quickSave: saveEngine(kind, slot, treg 1) unless saving is
    /// disabled (action151). Kind is the native 0 user, 2 quick, 3 scene.
    #[allow(dead_code)]
    NativeSave { kind: i32, index: i32 },
    /// quickLoad/load: loadEngine(kind, slot) unless loading is disabled.
    #[allow(dead_code)]
    NativeLoad { kind: i32, index: i32 },
    /// action151(mode, value): save/load permission bits.
    #[allow(dead_code)]
    NativeSaveGuard(i32, i32),
    End,
}

#[derive(Default)]
struct Controls {
    block: later_skip::SkipBlock,
    skip: bool,
    auto: bool,
}
impl Controls {
    fn delay(&self, ms: u64) -> u64 {
        if self.skipping() { 0 } else { ms }
    }
    fn skipping(&self) -> bool {
        self.skip || self.block.active()
    }
}
// Keep the capability path that actually produced the accepted script. A
// queued transfer name is not yet the resident's current scenario (T2).
struct ScenarioLoad {
    system: Option<Vec<i32>>,
    script: Script,
    seeds: Option<profile::Seeds>,
    path: VfsPath,
    midori_system_path: Option<VfsPath>,
}

enum Autosave {
    Clock(v1_save::Slot, Box<dyn crysirror_core::service::CivilTimeQuery>),
    Write(Task<i32>),
    /// RLD v3 saveEngine; an autosave also returns the next sreg 7.
    NativeClock(native_save::Pending, Box<dyn crysirror_core::service::CivilTimeQuery>),
    NativeWrite(Task<Option<i32>>),
}

enum V1Dialogue {
    Definitions(printer::Line, Task<character::Catalog>),
    Voice(printer::Line, serde_json::Value, [i32; 2], Option<voice::Voice>),
    Wait(printer::Wait),
}

struct Vm {
    native_definition: bool,
    client: ClientId,
    name: String,
    canvas: [u32; 2],
    script: Option<Script>,
    worker: TaskPool,
    load: Option<Task<ScenarioLoad>>,
    abi: u32,
    sources: Option<profile::Sources>,
    seeds: Option<profile::Seeds>,
    late_screen: later_screen::Updates,
    late_screen_resume: Option<usize>,
    deadline: u64,
    movie: Option<movie::Playing>,
    opening_dlt: Option<opening_dlt::OpeningDlt>,
    animation: midori_animation::State,
    temp_hide_resume: (bool, bool),
    leaving: Option<(bool, i32)>,
    halted: bool,
    checkpoint_flag: bool,
    slots: [usize; 3],
    save_class: Option<String>,
    system_opened: bool,
    midori_system_path: Option<VfsPath>,
    midori_transfer: Option<midori_transfer::Pending>,
    autosave: Option<(usize, Autosave)>,
    slot_query: Option<(i32, Task<bool>)>,
    controls: Controls,
    clip: Option<clip::Clip>,
    /// Record offset of a native `clip` whose leaveClip half is pending.
    clip_leave: Option<usize>,
    magnify_target: Option<[i32; 4]>,
    panels: select_items::Panels,
    selection: Option<select_items::Selection>,
    last_selected_item: Option<u8>,
    animations: panel_animation::Animations,
    billboard_shown: bool,
    billboard_fade: Option<billboard::Fade>,
    draw_scene: [i32; 19],
    v1_scaled_draw: Option<v1_scaled_draw::Pending>,
    v1_scaled_image: Option<String>,
    scene_fade: Option<scene_fade::SceneFade>,
    message_areas: message_area::Catalog,
    selected_message_area: Option<u8>,
    message_backdrop: message_area::Backdrop,
    local_controls: local_controls::Toolbar,
    characters: character::Catalog,
    v1_entries: v1_services::Entries,
    v1_resume: Option<v1_services::Resume>,
    v1_voice_defs: Option<character::Catalog>,
    v1_catalog_task: Option<Task<character::Catalog>>,
    portraits: v1_portrait::Portraits,
    handycam: Option<v1_handycam::Handycam>,
    parax: v1_parax::Parax,
    rasters: [Option<v1_raster::Raster>; 2],
    v1_still_job: Option<crysirror_core::image_processing::ImageJob>,
    v1_still: Option<String>,
    snapshot_job: Option<(usize, crysirror_core::image_processing::ImageJob)>,
    question_def: Option<question::Definition>,
    question: Option<question::Question>,
    /// A draw with surface filters shows a processed copy of its CG.
    scene_override: Option<(i32, String, [u32; 2])>,
    scene_filter_job: Option<(usize, crysirror_core::image_processing::ImageJob)>,
    /// EUDC face path until requested, then its load ticket.
    eudc: Option<std::result::Result<String, crysirror_core::service::FontJob>>,
    /// Published identity-palette rule images by mask number.
    v1_masks: BTreeMap<i32, String>,
    /// The suspended scenario while a composite record's expansion runs.
    inline_parent: Option<Script>,
    /// The v1 entry scenario while def.rld and defChara.rld run.
    v1_entry: Option<String>,
    /// Native cmdDefConfig and cmdDefDebug definitions (v1).
    v1_config_view: Option<Vec<u8>>,
    v1_debug: Option<Vec<u8>>,
    /// enterBackup (0x39530): the displayed CG rectangle that view-space
    /// clip and handycam rectangles refer to until leaveBackup.
    backup: Option<[i32; 4]>,
    v1_blur: Option<String>,
    v1_blur_job: Option<crysirror_core::image_processing::ImageJob>,
    v1_blur_until: u64,
    dlt_leave: Option<usize>,
    /// Rule images by (asset path, mirror bits) and the one being prepared.
    rule_images: BTreeMap<(String, u8), String>,
    rule_job: Option<((String, u8), Option<Task<crysirror_core::image_processing::ImageInput>>, Option<crysirror_core::image_processing::ImageJob>)>,
    v1_mask_job: Option<(i32, Option<Task<crysirror_core::image_processing::ImageInput>>, Option<crysirror_core::image_processing::ImageJob>)>,
    v1_dialogue: Option<V1Dialogue>,
    v1_page_fade: Option<v1_printer_page::ClearFade>,
    v1_image_billboard: Option<v1_image_billboard::Pending>,
    v1_history: std::collections::VecDeque<printer::Line>,
    v1_gallery_movies: Option<movie::Gallery>,
    v1_gallery: Option<v1_gallery::Viewer>,
    /// CG mode galleries (the late residents keep two banks).
    cg_galleries: [cg_mode::Gallery; 2],
    cg_view: Option<cg_mode::Viewer>,
    pending_cg_config: Option<(usize, Task<cg_mode::Config>)>,
    /// The glitched scene surface layer exists, with its published frame.
    glitch_scene_live: bool,
    glitch_scene_image: Option<String>,
    /// Block entries whose scene checkpoint could not be serialized.
    skipped_checkpoints: u32,
    chart: Option<midori_chart::Chart>,
    chart_paused: bool,
    /// The configuration screen (action104) while it loads or runs.
    config: Option<ConfigPhase>,
    config_state: config_screen::State,
    /// The item result of the last extended selection.
    last_pick: Option<i32>,
    /// cmdEnterBlink lanes: slot, start time and the entry.
    blinks: Vec<(u8, u64, scene_effects::Blink)>,
    replay: screen_actions::Replay,
    pending_replay: Option<Task<Option<screen_actions::Replay>>>,
    /// pushLayers entries: slot, origin and level.
    layer_stack: Vec<(u8, [i32; 2], i32)>,
    /// Actions a command expands to, run before the next record.
    queued_actions: std::collections::VecDeque<Action>,
    /// Buttons pressed since a blocking native viewer last read them.
    pending_input: InputFrame,
    v1_precache: Option<Task<()>>,
    favorite_voice: Option<favorite_voice::Settings>,
    late_text: later_text::TextState,
    pending_favorite_voice: Option<Task<favorite_voice::Settings>>,
    pending_settings: Option<Task<Vec<rnf::Directive>>>,
    midori_actor_fade_ms: u64,
    block_message: Option<Vec<u8>>,
    /// Late autosaves whose system-bank flush was skipped because the late
    /// system bank is not read at startup.
    deferred_native_system_flushes: u32,
    native_guard: native_save::Guard,
    native_load: Option<Task<native_save::Loaded>>,
    pending_shortcuts: Option<Task<Option<(i32, Vec<midori_shortcuts::Define>)>>>,
    shortcut_flags: i32,
    native_settings: rnf::NativeSettings,
    v1_dialogs: Vec<v1_dialog::Dialog>,
    v3_dialogs: Vec<v1_dialog::DialogV3>,
    v1_load: Option<V1Load>,
    /// UxAdvSystem's load request (+1516): set by loadEngine, taken by execLoad.
    v1_load_request: bool,
    /// The block and scenario the LoadException handler resumes after.
    v1_restore: Option<(i32, VfsPath)>,
    view_definitions: view_definitions::Views,
    select_view_2011: view_definitions::SelectView2011,
    midori_entries: midori_state::EntryNames,
    midori_ambient: midori_ambient::Ambient,
    midori_music: midori_music::Music,
    midori_actor_slots: midori_actor::Slots,
    midori_background: midori_background::Background,
    midori_areas: midori_message::Catalog,
    midori_positions: Option<midori_positions::Work>,
    debug_definition: Option<midori_prelude::DebugDefinition>,
    midori_marker: midori_prelude::Marker,
    midori_control_defs: midori_control_parts::Definitions,
    midori_shortcuts: midori_shortcuts::Catalog,
    pending_message_area: Option<(u8, Task<message_area::Catalog>)>,
    registers: Registers,
    limits: Option<registers::Limits>,
    audio: sound::Audio,
    // ui fork
    script_views: script_view::Views,
    /// The current say's message explain group and whether its due
    /// records are running as the inline script.
    say_explain: Option<say_explain::Group>,
    explain_inline: bool,
    env_voices: env_voice::EnvVoices,
    time_keeper: time_keeper::Keeper,
    system_flush: Option<Task<()>>,
    /// xorshift state for @randomSet (native rand()); seeded lazily.
    rng: u64,
    /// The voice-bank effect of cmdPlaySE and its stop deadline.
    se_voice: Option<voice::Voice>,
    /// The end of the last cmdSetVolume ramp per lane.
    volume_fades: [u64; 3],
    /// Running cmdMosic effects by id; the bool marks the first frame.
    mosaics: std::collections::BTreeMap<i32, (mosaic::Running, bool)>,
    /// cmdGlitch channels and the channel cmdGlitch waits for.
    glitches: [Option<glitch::Run>; 4],
    glitch_wait: Option<u8>,
    /// cmdEnterTransform channels and the one a command waits for.
    transforms: [Option<transform::Run>; 3],
    transform_wait: Option<u8>,
    /// The CG a waited scene glitch draws as the background afterwards.
    glitch_after: Option<i32>,
    // fx fork
    clippers: clipper::Clippers,
}
impl Vm {
    // liteExec 0x72127: a live frame is closed, rebound, and reopened. Re-selecting
    // the active area returns before touching LocalHolder's R77 result.
    fn bind_v1_message_frame(&mut self, id: u8, h: &mut dyn HostServices) -> Result<()> {
        let opened = self.message_backdrop.opened;
        // sreg 14 persists in the system bank, so a restored session can name
        // a frame this session has not attached yet.
        let same = self.registers.read(Value::System(14))? as u8 == id && self.selected_message_area.is_some();
        if same {
            if !opened {
                self.registers.set_local(77, i32::from(id))?;
            }
            return Ok(());
        }
        if opened {
            let previous = self.selected_message_area.context("no selected ExHibit message area")?;
            self.message_areas.close(previous, &mut self.message_backdrop, h, self.client, 0)?;
        }
        self.message_backdrop.page = Some(self.message_areas.attach_inactive(id, h, self.client, &mut self.registers)?);
        self.selected_message_area = Some(id);
        if opened {
            self.message_areas.open(id, &mut self.message_backdrop, h, self.client, &self.registers, self.controls.skip)?;
        }
        Ok(())
    }

    fn prepare_say(&mut self, host: &mut dyn HostServices, line: printer::Line) -> Result<V1Dialogue> {
        let fonts = host.font_library(self.client)?;
        let style = if self.abi == 3 {
            self.midori_areas.page_style()?
        } else {
            let area = self.selected_message_area.context("no selected ExHibit message area")?;
            self.message_areas.plain_style(area)?
        };
        let (commands, cursor) = style.layout(&line.say, fonts.as_ref())?;
        if line.wait {
            ensure!(host.image_size(self.client, printer::MARKER)? == [140, 28],
                "unsupported ExHibit hit-wait atlas");
        }
        let voice = if self.abi == 3 {
            // RetouchAdvCharacter::say plays a playable voice whether or not
            // the line waits (2011 0x3a0c0, late 0x9e0a0).
            let late = self.seeds.is_some_and(|s| s.resident.late());
            match self.characters.voice_levels_2011(line.character, &mut self.registers, late)? {
                Some(levels) if line.ordinal >= 0 => Some(voice::Voice::begin_archive(
                    host, &self.worker, self.client, line.ordinal, false, sound::device_levels(levels),
                )?),
                _ => None,
            }
        } else if line.wait {
            let characters = if line.character < 3 || self.characters.has_definition(line.character) {
                &self.characters
            } else {
                self.v1_voice_defs.as_ref().context("missing ExHibit voice definitions")?
            };
            voice::Voice::begin_character(
                host, &self.worker, self.client, characters, &self.registers, line.character, line.ordinal,
            )?
        } else {
            None
        };
        Ok(V1Dialogue::Voice(line, commands, cursor, voice))
    }

    /// action250's per-line dispatch. Register directives go through the
    /// literal settings path, `A` lines through the action table.
    fn apply_settings(&mut self, directives: Vec<rnf::Directive>) -> Result<()> {
        use midori_state::RnfWrite;
        use rnf::Directive;
        let late = self.script.as_ref().and_then(|s| s.resident).is_some_and(|r| r.late());
        let action = |regs: &mut registers::Registers, code: i32, args: [i32; 4], text: &[u8]| -> Result<()> {
            // Late residents share these handlers with 2011 (sreg 17..22,
            // auto waits, system/local flags, sreg 24 movie bits, ruby line).
            // Checked against the late handlers (0x135760 167, 0x135bd0 199,
            // 0x13dc90 303, 0x13dcd0 304, 0x13eaa0 327, 0x13ef00 335,
            // 0x13f4a0 341): the same writes as 2011.
            ensure!(!late || matches!(code, 167 | 186 | 187 | 199 | 303 | 304 | 306..=313 | 327..=330 | 335 | 336 | 340..=342),
                "unsupported ExHibit late settings action {code}");
            let mut raw = format!("{code},-1,{},{},{},{},", args[0], args[1], args[2], args[3]).into_bytes();
            raw.extend_from_slice(if text.is_empty() { b"*" } else { text });
            regs.change(registers::action2011(&raw)?)
        };
        for directive in directives {
            match directive {
                Directive::Action { code: 314, args, .. } => {
                    let v = args[0] as u32;
                    let colorref = (v & 0xff) << 16 | v & 0xff00 | v >> 16 & 0xff;
                    self.native_settings.log_colors[usize::from(args[1] != 0)] = Some(colorref);
                }
                Directive::Action { code: 158, args: [1, 0, ..], text } => {
                    self.native_settings.snapshot = Some(text);
                }
                Directive::Action { code: 264, args, text } => {
                    self.native_settings.kinsoku.push((args[0], args[1], text));
                }
                // action252 mode 2 (0x12bf90) clears the user font overrides;
                // none are installed here.
                Directive::Action { code: 252, args: [2, ..], .. } if !late => {}
                // action305 (0x125470): the message frame default; without a
                // defined area it stores the frame in S[S15+9] and selects it
                // when the current frame lies in [p1, p2].
                Directive::Action { code: 305, args: [frame, low, high, _], .. } if !late => {
                    let base = self.registers.read(Value::System(15))?;
                    self.registers.set_system(base + 9, frame)?;
                    let style = self.registers.read(Value::System(14))?;
                    if (low..=high).contains(&(style & 0xff)) {
                        self.registers.set_system(14, (style & !0xff) | (frame & 0xff))?;
                    }
                }
                // Late action073 (0x131500) with no layer: the voice master
                // volume read by the say path (sreg 9, bit 15 set).
                Directive::Action { code: 73, args: [0, 0, master, _], .. } if late => {
                    self.registers.set_system(9, 0x8000 | master.clamp(0, 256))?;
                }
                // Late action254 (0x138350) on the message layer (-2): window
                // transparency of the slider/explicit modes; the printer draws
                // its frames opaque here.
                Directive::Action { code: 254, args: [_, _, -2, _], .. } if late => {}
                Directive::Action { code: 338, text, .. } => {
                    let mut raw = b"338,-1,0,0,0,0,".to_vec();
                    raw.extend_from_slice(&text);
                    let update = midori_control_parts::SoundUpdate::parse_profile(&raw, late)?;
                    self.midori_control_defs.update_sound(update, &self.registers)?;
                }
                Directive::Action { code: 333, args, .. } => {
                    // Only ids 0..=99 address a system-sound slot.
                    ensure!(args[0] as u32 > 99, "unsupported ExHibit system-sound permission {}", args[0]);
                }
                Directive::Action { code, args, text } => {
                    action(&mut self.registers, code, args, &text)?;
                    if late && code == 328 {
                        // The late action328 (0x13a2e0) also sets system flag 24 from p1.
                        self.registers.change(registers::service_flag2011(24, args[1] == 1))?;
                    }
                }
                Directive::Converted { code: 336, fields, .. } => {
                    let [mode, value, target] = [0, 1, 2].map(|i| fields.get(i).copied().unwrap_or(0));
                    action(&mut self.registers, 336, [rnf::convert(mode, value, 256), 0, 0, target], b"")?;
                }
                // action315/316/317 (2011 0xb9c70.., late 0x13df50..):
                // set_volume packs left << 16 | right into sreg 31 (music),
                // 32 (environment), 33 (effects) or, late with target 1, 37
                // (system effects); nothing plays while settings load.
                Directive::Converted { code: code @ 315..=317, fields, .. } => {
                    let [mode, value, target] = [0, 1, 2].map(|i| fields.get(i).copied().unwrap_or(0));
                    let v = rnf::convert(mode, value, 256).clamp(0, 256);
                    let slot = match code {
                        315 => 31,
                        316 => 32,
                        _ if late && target == 1 => 37,
                        _ => 33,
                    };
                    self.registers.set_system(slot, (v << 16) | v)?;
                }
                // action318 (0xb9d30): set_voice_volume for the character and
                // each listed id: sreg 44 + 2·id with per-character voice
                // levels (sreg 30 bit 0), else the packed sreg 34.
                Directive::Converted { code: 318, fields, text } => {
                    let [mode, value] = [0, 1].map(|i| fields.get(i).copied().unwrap_or(0));
                    let v = rnf::convert(mode, value, 256).clamp(0, 256);
                    if self.registers.read(Value::System(30))? & 1 == 0 {
                        self.registers.set_system(34, (v << 16) | v)?;
                    } else {
                        let capacity = self.characters.len() as i32;
                        let ids = fields.get(2).copied().into_iter().chain(
                            text.split(|b| *b == b'.').map(|t| native_numbers::integer2011(t.trim_ascii())));
                        for id in ids.filter(|id| (0..capacity).contains(id)) {
                            self.registers.set_system(44 + 2 * id, v)?;
                        }
                    }
                }
                Directive::Converted { code: code @ (304 | 313), fields, .. } => {
                    let [mode, value, maximum] = [0, 1, 2].map(|i| fields.get(i).copied().unwrap_or(0));
                    action(&mut self.registers, code, [rnf::convert(mode, value, maximum), 0, 0, 0], b"")?;
                }
                Directive::Converted { code, .. } => bail!("unsupported ExHibit settings conversion @{code}"),
                Directive::Experience(bank, index, _) => {
                    bail!("unsupported ExHibit settings experience bank {bank} entry {index}")
                }
                Directive::LocalFlag(index, value) => {
                    let index = u8::try_from(index).context("ExHibit settings flag index")?;
                    self.registers.apply_midori_rnf_literals(&[RnfWrite::LocalFlag(index, value)])?;
                }
                Directive::NormalAndSystem(i, v) => self.registers.apply_midori_rnf_literals(&[RnfWrite::NormalAndSystem(i, v)])?,
                Directive::System(i, v) => self.registers.apply_midori_rnf_literals(&[RnfWrite::System(i, v)])?,
                Directive::Relative(i, v) => self.registers.apply_midori_rnf_literals(&[RnfWrite::Relative(i, v)])?,
            }
        }
        Ok(())
    }

    /// RetouchAdvCharacter::draw/clear effect-9 time: -1 takes sreg 17;
    /// skipping makes the change immediate.
    fn actor_fade_ms(&self, fade: Option<i32>) -> Result<u64> {
        let Some(ms) = fade else { return Ok(0) };
        if self.controls.skipping() {
            return Ok(0);
        }
        let ms = if ms < 0 { self.registers.read(Value::System(17))? } else { ms };
        ensure!((0..=600_000).contains(&ms), "invalid ExHibit character fade time");
        Ok(ms as u64)
    }

    /// action104: read the proxy, then the layout it names (late 0x194ac0).
    fn begin_v1_indices(&mut self, h: &mut dyn HostServices, screen: Option<(i32, [i32; 2])>) -> Result<()> {
        ensure!(self.v1_load.is_none(), "ExHibit v1 load already in progress");
        let counts = self.slots;
        let storage = h.storage(self.client)?;
        self.v1_load = Some(V1Load::Indices(self.worker.spawn(move |cancel| {
            cancel.check()?;
            v1_load::read_indices(storage.as_ref(), counts)
        })?, screen));
        Ok(())
    }

    fn begin_v1_body(&mut self, h: &mut dyn HostServices, (kind, slot): (usize, usize), result: Option<i32>) -> Result<()> {
        let limits = self.limits.context("missing ExHibit save register dimensions")?;
        let storage = h.storage(self.client)?;
        self.v1_load = Some(V1Load::Body(self.worker.spawn(move |cancel| {
            cancel.check()?;
            v1_load::read_body(storage.as_ref(), kind, slot, limits)
        })?, result));
        Ok(())
    }

    /// The LoadException handler after liteLoad: continue after the saved
    /// block (through block 999999 when the scenario has one) and return
    /// the restore records to run first when the block is positive.
    fn resume_v1_load(&mut self, h: &mut dyn HostServices, script: &mut Script, block: i32) -> Result<Option<Script>> {
        let labels = branch::labels(&script.bytes, script.start, 1)?;
        let index = |p: &Position| script.start.remaining - p.remaining;
        match labels.get(&block) {
            Some(at) => {
                let next = index(at) + 1;
                if let Some(hook) = labels.get(&999_999) {
                    script.returns.push((next, block));
                    script.seek_record(index(hook))?;
                } else {
                    script.seek_record(next)?;
                }
                script.block = block;
            }
            // blockId2Index failed: liteRuntimeError, then the first record.
            None => script.block = 0,
        }
        if block <= 0 {
            return Ok(None);
        }
        let regs = &self.registers;
        let (client, scene_override) = (self.client, &self.scene_override);
        let h = std::cell::RefCell::new(h);
        let records = v1_load::restore_records(|i| regs.read_normal(i).unwrap_or(0),
            |id| scene_image(scene_override, client, &mut **h.borrow_mut(), id).ok().map(|(_, size)| size));
        Ok(Some(inline_script(1, None, &records)?))
    }

    fn tick_v1_load(&mut self, h: &mut dyn HostServices, input: InputFrame, clock: u64) -> Result<Option<VmYield>> {
        let Some(phase) = self.v1_load.take() else { return Ok(None) };
        match phase {
            V1Load::Indices(mut task, screen) => {
                let Some(indices) = task.try_take()? else {
                    self.v1_load = Some(V1Load::Indices(task, screen));
                    return Ok(Some(VmYield::BudgetExhausted));
                };
                match screen {
                    Some((result, at)) => {
                        let view = self.view_definitions.load.as_ref().context("missing ExHibit v1 load definition")?;
                        let sys = |i: i32| self.registers.read(Value::System(i));
                        let target = sys(5)?;
                        let mode = sys(sys(15)?.wrapping_add(1))?;
                        let fades = [sys(21)?.max(0) as u64, sys(22)?.max(0) as u64];
                        let screen = v1_load::Screen::open(h, self.client, view, at, target, mode, fades, &indices)?;
                        self.v1_load = Some(V1Load::Screen(Box::new(screen), indices, result));
                    }
                    // restart without any save loads nothing; execLoad then continues.
                    None => match indices.latest() {
                        Some(slot) => self.begin_v1_body(h, slot, None)?,
                        None => return Ok(None),
                    },
                }
                Ok(Some(VmYield::BudgetExhausted))
            }
            V1Load::Screen(mut screen, indices, result) => {
                let pointer = if h.ui_input_owned(self.client).unwrap_or(false) {
                    None
                } else {
                    match h.input_observation(self.client) {
                        Ok(observed) if observed.focused == Some(false)
                            || observed.pointer_inside == Some(false) => None,
                        Ok(observed) => observed.pointer.or(Some([input.pointer_x, input.pointer_y])),
                        Err(_) => Some([input.pointer_x, input.pointer_y]),
                    }
                };
                if !screen.poll(h, self.client, &indices, input, pointer)? {
                    self.v1_load = Some(V1Load::Screen(screen, indices, result));
                    return Ok(Some(VmYield::WaitUntil(clock.saturating_add(16))));
                }
                self.registers.set_system(5, screen.target())?;
                match screen.chosen {
                    Some(slot) => {
                        self.begin_v1_body(h, slot, Some(result))?;
                        Ok(Some(VmYield::BudgetExhausted))
                    }
                    None => {
                        self.registers.set_normal(result, 0)?;
                        Ok(None)
                    }
                }
            }
            V1Load::Body(mut task, result) => {
                let Some(body) = task.try_take()? else {
                    self.v1_load = Some(V1Load::Body(task, result));
                    return Ok(Some(VmYield::BudgetExhausted));
                };
                self.registers.load_v1_body(body.normal, body.strings)?;
                self.v1_load_request = true;
                if let Some(register) = result {
                    self.registers.set_normal(register, 1)?;
                }
                Ok(None)
            }
            V1Load::Confirm(url, yes) => {
                if self.script_views.selecting() || self.script_views.wait_fade {
                    self.v1_load = Some(V1Load::Confirm(url, yes));
                    return Ok(Some(VmYield::WaitUntil(clock.saturating_add(16))));
                }
                if self.script_views.last.take().is_some_and(|v| v[0] == yes) {
                    use crysirror_core::service::DesktopRequest;
                    let request = DesktopRequest::OpenUrl { url };
                    // ShellExecute's failure (an unusable URL or no viewer) is ignored.
                    if request.validate().is_ok() && let Ok(job) = h.begin_desktop_request(self.client, request) {
                        self.v1_load = Some(V1Load::Url(job));
                        return Ok(Some(VmYield::BudgetExhausted));
                    }
                }
                Ok(None)
            }
            V1Load::Url(mut job) => {
                use crysirror_core::service::DesktopRequestState;
                match job.poll() {
                    Ok(DesktopRequestState::Pending) => {
                        self.v1_load = Some(V1Load::Url(job));
                        Ok(Some(VmYield::WaitUntil(clock.saturating_add(16))))
                    }
                    _ => Ok(None),
                }
            }
        }
    }

    fn open_config(&mut self, h: &mut dyn HostServices) -> Result<()> {
        ensure!(self.config.is_none(), "ExHibit configuration screen already open");
        let storage = h.storage(self.client)?;
        self.config = Some(ConfigPhase::Proxy(self.worker.spawn(move |cancel| {
            cancel.check()?;
            let path = VfsPath::new(Mount::Asset, config_screen::PROXY)?;
            if !storage.exists(&path) {
                return Ok(None);
            }
            Ok(Some(crysirror_resource::read_all(storage.open_read(&path)?.as_ref(), 0x10000)?))
        })?));
        Ok(())
    }

    fn tick_config(&mut self, h: &mut dyn HostServices, input: InputFrame, clock: u64) -> Result<VmYield> {
        let late = self.script.as_ref().and_then(|s| s.resident).is_some_and(|r| r.late());
        match self.config.take().expect("configuration phase") {
            ConfigPhase::Proxy(mut task) => {
                let Some(proxy) = task.try_take()? else {
                    self.config = Some(ConfigPhase::Proxy(task));
                    return Ok(VmYield::BudgetExhausted);
                };
                let chosen = match proxy {
                    Some(raw) => config_screen::proxy_layout(&raw, &self.registers)?,
                    None => None,
                };
                let name = chosen.unwrap_or_else(|| config_screen::LAYOUT.to_owned());
                let path = VfsPath::new(Mount::Asset, &name)?;
                let storage = h.storage(self.client)?;
                self.config = Some(ConfigPhase::Layout(self.worker.spawn(move |cancel| {
                    cancel.check()?;
                    crysirror_resource::read_all(storage.open_read(&path)?.as_ref(), 0x40000)
                })?));
                Ok(VmYield::BudgetExhausted)
            }
            ConfigPhase::Layout(mut task) => {
                let Some(raw) = task.try_take()? else {
                    self.config = Some(ConfigPhase::Layout(task));
                    return Ok(VmYield::BudgetExhausted);
                };
                let layout = config_screen::Layout::parse(&raw).context("ExHibit settings layout")?;
                self.config_state.option_67 = self.script_views.system_option_67;
                let screen = config_screen::Screen::open(layout, late, h, self.client, &mut self.panels,
                    &self.registers, &self.config_state)?;
                self.config = Some(ConfigPhase::Open(Box::new(screen)));
                Ok(VmYield::BudgetExhausted)
            }
            ConfigPhase::Reload(mut screen, mut task) => {
                let Some(directives) = task.try_take()? else {
                    self.config = Some(ConfigPhase::Reload(screen, task));
                    return Ok(VmYield::BudgetExhausted);
                };
                self.apply_settings(directives).context("ExHibit settings reload")?;
                screen.refresh(h, self.client, &self.registers, &self.config_state)?;
                self.config = Some(ConfigPhase::Open(screen));
                Ok(VmYield::BudgetExhausted)
            }
            ConfigPhase::Open(mut screen) => {
                let pointer = if h.ui_input_owned(self.client).unwrap_or(false) {
                    None
                } else {
                    match h.input_observation(self.client) {
                        Ok(observed) if observed.focused == Some(false)
                            || observed.pointer_inside == Some(false) => None,
                        Ok(observed) => observed.pointer.or(Some([input.pointer_x, input.pointer_y])),
                        Err(_) => Some([input.pointer_x, input.pointer_y]),
                    }
                };
                match screen.poll(h, self.client, &mut self.panels, &mut self.registers, &mut self.config_state, input, pointer)? {
                    config_screen::Outcome::Waiting => {
                        self.config = Some(ConfigPhase::Open(screen));
                        Ok(VmYield::WaitUntil(clock.saturating_add(16)))
                    }
                    config_screen::Outcome::LoadSettings(name) => {
                        let path = VfsPath::new(Mount::Asset, &name)?;
                        let storage = h.storage(self.client)?;
                        let task = self.worker.spawn(move |cancel| {
                            cancel.check()?;
                            if !storage.exists(&path) {
                                return Ok(Vec::new());
                            }
                            rnf::parse(&crysirror_resource::read_all(storage.open_read(&path)?.as_ref(), 0x10000)?)
                        })?;
                        self.config = Some(ConfigPhase::Reload(screen, task));
                        Ok(VmYield::BudgetExhausted)
                    }
                    config_screen::Outcome::Closed => {
                        self.script_views.system_option_67 = self.config_state.option_67;
                        Ok(VmYield::BudgetExhausted)
                    }
                }
            }
        }
    }

    fn tick_say(&mut self, host: &mut dyn HostServices, input: InputFrame) -> Result<Option<VmYield>> {
        let Some(dialogue) = self.v1_dialogue.take() else { return Ok(None) };
        let client = self.client;
        match dialogue {
            V1Dialogue::Definitions(line, mut task) => {
                if let Some(catalog) = task.try_take()? {
                    self.v1_voice_defs = Some(catalog);
                    self.v1_dialogue = Some(self.prepare_say(host, line)?);
                } else {
                    self.v1_dialogue = Some(V1Dialogue::Definitions(line, task));
                }
                Ok(Some(VmYield::BudgetExhausted))
            }
            V1Dialogue::Voice(line, mut commands, cursor, mut job) => {
                if let Some(voice) = &mut job {
                    if !voice.poll(host, client)? {
                        self.v1_dialogue = Some(V1Dialogue::Voice(line, commands, cursor, job));
                        return Ok(Some(VmYield::BudgetExhausted));
                    }
                }
                if line.wait {
                    commands["layers"].as_array_mut().context("missing ExHibit glyph batch")?
                        .push(printer::marker(cursor, 0));
                }
                host.submit_engine(client, 1, &serde_json::to_vec(&commands)?)?;
                self.registers.mark_message(line.ordinal)?;
                if line.wait {
                    self.v1_dialogue = Some(V1Dialogue::Wait(printer::Wait {
                        origin: cursor,
                        since: host.now_ms(),
                        frame: 0,
                    }));
                }
                if self.v1_history.len() == 256 {
                    self.v1_history.pop_front();
                }
                self.v1_history.push_back(line);
                Ok(Some(VmYield::BudgetExhausted))
            }
            V1Dialogue::Wait(mut wait) => {
                let owned = host.ui_input_owned(client).unwrap_or(false);
                let focus = host.input_observation(client).ok();
                let pointer = focus.as_ref().and_then(|v| {
                    (v.focused != Some(false) && v.pointer_inside != Some(false)).then_some(
                        v.pointer.unwrap_or([input.pointer_x, input.pointer_y])
                    )
                }).or_else(|| focus.is_none().then_some([input.pointer_x, input.pointer_y]));
                let toolbar_consumed = if owned { true } else {
                    let (consumed, action) = self.local_controls.pointer(host, client, input, pointer,
                        |slot| self.panels.input_blocked(slot))?;
                    if let Some(action) = action {
                        use local_controls::ToolbarAction;
                        ensure!(matches!(action, ToolbarAction::Configure | ToolbarAction::Native(104)),
                            "unsupported ExHibit dialogue control {}", action.native_id());
                        self.v1_dialogue = Some(V1Dialogue::Wait(wait));
                        self.open_config(host)?;
                        return Ok(Some(VmYield::BudgetExhausted));
                    }
                    consumed
                };
                let mut advance = input;
                if let Some([x, y]) = pointer {
                    advance.pointer_x = x;
                    advance.pointer_y = y;
                } else {
                    advance.buttons_pressed &= !crysirror_core::service::buttons::MOUSE_LEFT;
                }
                if !toolbar_consumed
                    && focus.as_ref().is_none_or(|v| v.focused != Some(false))
                    && printer::advances(advance, self.canvas)
                {
                    host.submit_audio(client, crysirror_core::service::AudioRequest::Stop {
                        channel: voice::CHANNEL,
                        fade_ms: 0.,
                    })?;
                    host.submit_engine(client, 1, &serde_json::to_vec(&json!({
                        "layers":[{"op":"remove","id":printer::MARKER_LAYER}]
                    }))?)?;
                    return Ok(None);
                }
                wait.update(host, client)?;
                self.v1_dialogue = Some(V1Dialogue::Wait(wait));
                Ok(Some(VmYield::BudgetExhausted))
            }
        }
    }

    /// One glitch channel pass; false once it has ended.
    fn tick_glitch(&mut self, h: &mut dyn HostServices, run: &mut glitch::Run) -> Result<bool> {
        use crysirror_core::image_processing::{ImageInput, ImageProcessState};
        let now = h.now_ms();
        if let Some(job) = run.job.as_mut() {
            let image = match job.poll()? {
                ImageProcessState::Pending => return Ok(true),
                ImageProcessState::Failed(e) => bail!("ExHibit glitch frame: {e}"),
                ImageProcessState::Ready(image) => image,
            };
            run.job = None;
            match run.glitch.destination {
                glitch::Endpoint::Layer(slot) => {
                    self.panels.define_image(h, self.client, slot, run.origin, run.level, run.size, image.clone())?;
                }
                _ => {
                    let upload = h.publish_image_resource(self.client, GLITCH_LAYER, image.clone())?;
                    self.glitch_scene_live = true;
                    let path = upload.path.relative().to_owned();
                    h.submit_engine(self.client, 1, &serde_json::to_vec(&json!({"layers":[{"op":"put","layer":{
                        "id":GLITCH_LAYER,"order":[0,1],"rect":[0,0,run.size[0],run.size[1]],
                        "paint":{"kind":"image","asset":path}}}]}))?)?;
                    // Each frame replaces the last; keep one published image.
                    if let Some(old) = self.glitch_scene_image.replace(path) {
                        h.release_image_resource(self.client, &old)?;
                    }
                }
            }
            run.base = ImageInput::Resource(image);
            if run.ending {
                return Ok(false);
            }
        }
        if !run.ending && !run.glitch.continuous && now.saturating_sub(run.started) >= run.glitch.duration {
            run.ending = true;
        }
        if run.ending {
            // drawLast copies the source back only with flag 0x1000000.
            if !run.glitch.restore {
                return Ok(false);
            }
            if run.glitch.destination == glitch::Endpoint::Scene {
                if std::mem::take(&mut self.glitch_scene_live) {
                        h.submit_engine(self.client, 1, &serde_json::to_vec(&json!({"layers":[{"op":"remove","id":GLITCH_LAYER}]}))?)?;
                        if let Some(old) = self.glitch_scene_image.take() {
                            h.release_image_resource(self.client, &old)?;
                        }
                    }
                return Ok(false);
            }
            run.job = Some(h.image_metadata(self.client)?.begin_process(run.source.clone(), std::sync::Arc::from(&b"[]"[..]))?);
            return Ok(true);
        }
        if run.last.is_some_and(|last| now.saturating_sub(last) < run.glitch.interval) {
            return Ok(true);
        }
        run.last = Some(now);
        let spec = run.glitch.frame_spec(run.size, run.frame)?;
        run.frame += 1;
        let effects = serde_json::to_vec(&json!([{"kind":"channel_shift_blocks","spec":spec}]))?;
        let input = ImageInput::Raster { destination: Box::new(run.base.clone()), source: Box::new(run.source.clone()) };
        run.job = Some(h.image_metadata(self.client)?.begin_process(input, std::sync::Arc::from(effects))?);
        Ok(true)
    }

    fn next_gallery_movie(&mut self, h: &mut dyn HostServices) -> Result<bool> {
        let Some(movie) = self.v1_gallery_movies.as_mut().and_then(movie::Gallery::next) else {
            self.v1_gallery_movies = None;
            return Ok(false);
        };
        self.movie = Some(movie::Playing::start(self.client, h, self.canvas, movie,
            &mut self.registers, &mut self.audio, &self.worker)?);
        self.leaving = Some((true, -1));
        Ok(true)
    }
    fn request_transferred_script(&mut self, name: String) {
        self.registers.enter_transferred_script();
        self.name = name;
        self.script = None;
    }

    /// Whether the 2011 scene checkpoint can serialize the live scene.
    fn transfer_scene_capturable(&self) -> bool {
        let position = midori_positions::Work::begin_script();
        let Some(sound) = midori_sound_capture::SoundCapture::from_owners(&self.midori_music, &self.midori_ambient) else {
            return false;
        };
        let Some(resident) = self.seeds.map(|s| s.resident) else { return false };
        let scene = midori_checkpoint::Scene {
            resident,
            canvas: self.canvas,
            actors: &self.midori_actor_slots,
            background: &self.midori_background,
            printer: &self.midori_areas,
            marker: &self.midori_marker,
            positions: &position,
            entries: &self.midori_entries,
            sound,
        };
        scene.capture(&self.registers.for_transfer(), self.checkpoint_flag, false).is_ok()
    }

    fn begin_midori_transfer(
        &mut self,
        h: &mut dyn HostServices,
        command: midori_transfer::Command,
    ) -> Result<()> {
        let script = self.script.as_ref().context("missing ExHibit transfer source")?;
        // The 2011 transfer checkpoint needs every live owner serialized;
        // when one cannot be the transfer itself
        // still happens, without the checkpoint the save path would read.
        let capturable = self.seeds.is_some_and(|s| s.resident == profile::Resident::Midori2011 && s.checkpoint_layout)
            && midori_sound_capture::SoundCapture::from_owners(&self.midori_music, &self.midori_ambient).is_some()
            && self.transfer_scene_capturable();
        if !capturable {
            // cmdChangeScenario of the late residents (0x167e80): the same
            // destination forms; the scene checkpoint written on the way is
            // not reproduced.
            let mut registers = self.registers.for_transfer();
            let destination = command.destination(&self.registers, &registers)?;
            if command.reset_scene_flags {
                registers.set_normal(3, -1)?;
                registers.set_normal(6, 0)?;
            }
            let Some(destination) = destination else {
                ensure!(!self.native_definition, "unsupported ExHibit bootstrap completion");
                self.halted = true;
                return Ok(());
            };
            registers.scenario_loaded_native(destination.native_path)?;
            self.registers.commit_transfer(registers);
            self.request_transferred_script(destination.name);
            return Ok(());
        }
        let seeds = self.seeds
            .filter(|s| s.resident == profile::Resident::Midori2011 && s.checkpoint_layout)
            .context("unsupported ExHibit transfer checkpoint layout")?;
        let system = self.midori_system_path.clone().context("missing ExHibit system path")?;
        let limits = self.limits.context("missing ExHibit register dimensions")?;
        let position = midori_positions::Work::begin_script();
        let scene = || -> Result<midori_checkpoint::Scene<'_>> {
            Ok(midori_checkpoint::Scene {
                resident: seeds.resident,
                canvas: self.canvas,
                actors: &self.midori_actor_slots,
                background: &self.midori_background,
                printer: &self.midori_areas,
                marker: &self.midori_marker,
                positions: &position,
                entries: &self.midori_entries,
                sound: midori_sound_capture::SoundCapture::from_owners(
                    &self.midori_music, &self.midori_ambient,
                ).context("ExHibit sound scene is changing")?,
            })
        };
        let mut registers = self.registers.for_transfer();
        registers.clear_transfer_memo();
        let mut destination = command.destination(&self.registers, &registers)?;
        if command.reset_scene_flags {
            registers.set_normal(3, -1)?;
            registers.set_normal(6, 0)?;
        }
        let outgoing = scene()?.capture(&registers, self.checkpoint_flag, false)?;
        let outgoing_title = registers.text(1)?.to_vec();
        let outgoing_block = registers.read(Value::Local(2))?;
        registers.checkpoint_v3(outgoing_block, outgoing_title, None, outgoing)?;
        registers.set_system(0, 0)?;
        let bytes = v1_save::write_integer_bank(limits.sys, |i| registers.read(Value::System(i)))?;
        if let Some(destination) = &mut destination {
            registers.scenario_loaded_native(std::mem::take(&mut destination.native_path))?;
            let incoming = scene()?.capture(&registers, self.checkpoint_flag, false)?;
            registers.checkpoint_v3(0, Vec::new(), None, incoming)?;
        } else {
            ensure!(!self.native_definition, "unsupported ExHibit bootstrap completion");
        }
        let storage = h.storage(self.client)?;
        let task = self.worker.spawn(move |cancel| {
            cancel.check()?;
            let decoded = destination.map(|midori_transfer::Destination { path, name, .. }| -> Result<_> {
                let reader = storage.open_read(&path)?;
                let mut data = crysirror_resource::read_all(reader.as_ref(), 8 << 20)?;
                seeds.decode(&name, &mut data)?;
                let data = attach_includes(data, &mut |include| {
                    let path = script_path(include)?;
                    let mut bytes = crysirror_resource::read_all(storage.open_read(&path)?.as_ref(), 8 << 20)?;
                    seeds.decode(include, &mut bytes)?;
                    Ok(bytes)
                })?;
                let mut next = Script::new(data, 3)?;
                next.labels = Some(branch::labels(&next.bytes, next.start, 3)?);
                Ok((name, next))
            }).transpose()?;
            cancel.check()?;
            storage.write_atomic(&system, &bytes)?;
            Ok(decoded)
        })?;
        // The caller retains the original instruction until the worker has
        // validated the successor and committed the detached system bank.
        debug_assert!(script.resident == Some(profile::Resident::Midori2011));
        self.midori_transfer = Some(midori_transfer::Pending { task, registers });
        Ok(())
    }

    fn tick(
        &mut self,
        h: &mut dyn HostServices,
        input: InputFrame,
        budget: u32,
    ) -> Result<VmYield> {
        if self.halted {
            return Ok(VmYield::Halted);
        }
        if self.v1_gallery.is_some() || self.cg_view.is_some() || self.chart_paused {
            self.pending_input.buttons_pressed |= input.buttons_pressed;
            self.pending_input.buttons_down = input.buttons_down;
            [self.pending_input.pointer_x, self.pending_input.pointer_y] = [input.pointer_x, input.pointer_y];
        }
        if let Some(eudc) = self.eudc.take() {
            use crysirror_core::service::{FontLoadSource, FontLoadSpec, FontLoadState};
            let fonts = h.font_library(self.client)?;
            let job = match eudc {
                Ok(path) => fonts.begin(FontLoadSpec {
                    name: printer::EUDC_ALIAS.into(),
                    source: FontLoadSource::Storage(VfsPath::new(Mount::Asset, &path)?),
                    face_index: 0,
                })?,
                Err(job) => job,
            };
            match fonts.status(job)? {
                FontLoadState::Pending => {
                    self.eudc = Some(Err(job));
                    return Ok(VmYield::BudgetExhausted);
                }
                FontLoadState::Ready(_) => {}
                FontLoadState::Failed(e) => bail!("ExHibit EUDC face: {e}"),
            }
        }
        if let Some(mut pending) = self.midori_transfer.take() {
            let Some(next) = pending.task.try_take()? else {
                self.midori_transfer = Some(pending);
                return Ok(VmYield::BudgetExhausted);
            };
            self.registers.commit_transfer(pending.registers);
            if let Some((name, script)) = next {
                self.name = name;
                self.script = Some(script);
                self.midori_positions = Some(midori_positions::Work::begin_script());
                return Ok(VmYield::BudgetExhausted);
            }
            if let Some(script) = self.script.as_mut() {
                script.pc = script.bytes.len();
                script.remaining = 0;
                script.returns.clear();
            }
            self.halted = true;
            return Ok(VmYield::Halted);
        }
        if let Some(after) = self.late_screen_resume {
            if self.late_screen.finish(h, self.client, &mut self.registers)? {
                let script = self.script.as_mut().context("missing screen-update continuation")?;
                script.pc = after;
                script.remaining -= 1;
                self.late_screen_resume = None;
            }
            return Ok(VmYield::BudgetExhausted);
        }
        self.controls.block.poll(input, self.canvas);
        let clock = h.now_ms();
        for (slot, id) in self.animations.tick(&mut self.panels, h, self.client, clock)? {
            // A move program's sound token plays its prepared effect bank.
            self.audio.issue(h, self.client, &self.registers, &self.worker,
                sound::Sound::Effect { id, levels: [256, 256], slot, wait: false })?;
        }
        if let Some(fade) = &mut self.billboard_fade {
            if fade.present(h, self.client)? {
                self.billboard_fade = None;
            }
        }
        if let Some(clip) = &mut self.clip {
            if clip.present(h, self.client, self.canvas)? {
                let crop = clip.crop();
                self.clip = None;
                self.clip_settled(crop);
            }
        }
        if let Some(camera) = &mut self.handycam {
            let commands = camera.tick(clock, self.controls.skip)?;
            h.submit_engine(self.client, 1, &serde_json::to_vec(&commands)?)?;
        }
        for channel in 0..4 {
            let Some(mut run) = self.glitches[channel].take() else { continue };
            if self.tick_glitch(h, &mut run)? {
                self.glitches[channel] = Some(run);
            }
        }
        // @isValidItem reads the select items present now.
        self.registers.valid_items = self.script_views.live_items().chain(self.panels.item_ids()).collect();
        self.registers.late_layers = self.seeds.is_some_and(|s| s.resident.late());
        let now_ms = h.now_ms();
        for channel in 0..3 {
            let Some(run) = &self.transforms[channel] else { continue };
            let (rect, done) = run.at(now_ms);
            let op = json!({"op":"set_rect","id":256 + u32::from(run.slot),"rect":rect});
            h.submit_engine(self.client, 1, &serde_json::to_vec(&json!({"layers":[op]}))?)?;
            if done {
                self.transforms[channel] = None;
            }
        }
        if let Some(channel) = self.transform_wait {
            if self.transforms[usize::from(channel)].is_some() {
                return Ok(VmYield::WaitUntil(now_ms.saturating_add(8)));
            }
            self.transform_wait = None;
        }
        if let Some(channel) = self.glitch_wait {
            if self.glitches[usize::from(channel)].is_some() {
                return Ok(VmYield::WaitUntil(h.now_ms().saturating_add(8)));
            }
            self.glitch_wait = None;
            if let Some(cg) = self.glitch_after.take() {
                let late = self.seeds.is_some_and(|s| s.resident.late());
                let draw = midori_background::Draw::full_canvas_view(0,
                    &[cg, 255, 0, 0, 0, 0, 0, 0, 0, 0, 0, -1, -1, 0, 0, 0], self.canvas, late)?;
                if self.midori_background.issue(draw, h, self.client, &self.worker, &mut self.registers)? {
                    return Ok(VmYield::BudgetExhausted);
                }
            }
        }
        if !self.mosaics.is_empty() {
            let skipping = self.controls.skipping();
            let mut ops = Vec::new();
            let mut ended = Vec::new();
            for (id, (run, first)) in self.mosaics.iter_mut() {
                let size = match run.mosaic.target {
                    mosaic::Target::Layer(slot) => self.panels.rect(slot).map(|(_, s)| s),
                    mosaic::Target::Scene => Some(self.canvas),
                };
                let Some(size) = size else {
                    ended.push(*id);
                    continue;
                };
                match run.tick(clock, size, skipping, std::mem::take(first)) {
                    Some(step) => ops.extend(step),
                    None => ended.push(*id),
                }
            }
            for id in ended {
                self.mosaics.remove(&id);
            }
            if !ops.is_empty() {
                h.submit_engine(self.client, 1, &serde_json::to_vec(&json!({"layers":ops}))?)?;
            }
        }
        let mut blinks = std::mem::take(&mut self.blinks);
        blinks.retain(|(slot, _, _)| self.panels.is_bound(*slot));
        for (slot, since, blink) in &blinks {
            if let Some(level) = blink.level(clock.saturating_sub(*since)) {
                self.panels.set_values(h, self.client, *slot, panel_animation::Kind::Fade, [level, 0])?;
            }
        }
        blinks.retain(|(_, since, blink)| blink.level(clock.saturating_sub(*since)).is_some());
        self.blinks = blinks;
        for raster in self.rasters.iter_mut().flatten().filter(|r| r.running) {
            if let Some((_, size)) = self.panels.rect(raster.slot)
                && let Some(filter) = raster.tick(clock, size)
            {
                let op = json!({"op":"set_filter","id":256 + u32::from(raster.slot),"filter":filter});
                h.submit_engine(self.client, 1, &serde_json::to_vec(&json!({"layers":[op]}))?)?;
            }
        }
        if let Some((id, rect)) = self.parax.tick(clock) {
            let (asset, size) = scene_image(&self.scene_override, self.client, h, id)?;
            let put = clip::scene_put(&asset, size, rect, self.canvas);
            h.submit_engine(self.client, 1, &serde_json::to_vec(&json!({"layers":[put]}))?)?;
            self.draw_scene[0] = id;
            self.draw_scene[2..6].copy_from_slice(&rect);
        }
        let mut delta_ready = true;
        if let Some(delta) = &mut self.opening_dlt {
            let preparing = delta.preparing_cg();
            delta_ready = delta.present(h, self.client)?;
            if let Some(id) = preparing && delta.preparing_cg().is_none() && self.registers.configured() {
                self.registers.change(Change::Experience(registers::Bank::Cg, vec![id]))?;
            }
            if delta.retired() {
                self.opening_dlt = None;
            }
        }
        let audio_ready = self
            .audio
            .poll(h, self.client, &mut self.registers, input)?;
        self.env_voices.poll(h, self.client)?;
        if let Some(voice) = self.se_voice.as_mut() && voice.poll(h, self.client)? {
            self.se_voice = None;
        }
        let ambience_ready = self.midori_ambient.poll(h, self.client)?;
        let actor_ready = self.midori_actor_slots.present_timed(h, self.client, self.midori_actor_fade_ms)?;
        // Effect-9 portrait crossfades run asynchronously on fade channel 2.
        self.midori_actor_slots.tick(h, self.client)?;
        let music_ready = self.midori_music.poll(h, self.client, &mut self.registers)?;
        let background_ready = self.midori_background.poll(h, self.client, &mut self.registers)?;
        if !delta_ready || !audio_ready || !ambience_ready || !actor_ready || !music_ready {
            return Ok(VmYield::BudgetExhausted);
        }
        if !background_ready {
            return Ok(self.midori_background.wait_until(clock).map_or(VmYield::BudgetExhausted, VmYield::WaitUntil));
        }
        let draw_pc = self.script.as_ref().map_or(0, |script| script.pc);
        if let Some(reason) = self.poll_v1_scaled_draw(h, clock)
            .with_context(|| format!("ExHibit {}.rld+{draw_pc:#x}", self.name))? {
            return Ok(reason);
        }
        if let Some(fade) = &mut self.scene_fade {
            if fade.closes_printer(clock) {
                if self.message_backdrop.opened {
                    let area = self.selected_message_area.context("no selected ExHibit message area")?;
                    self.message_areas.close(area, &mut self.message_backdrop, h, self.client, 0)?;
                } else if let Some(page) = self.message_backdrop.page {
                    page.clear(h, self.client, false)?;
                }
                if self.local_controls.open() {
                    let skip_on = self.registers.read(Value::System(10))? & 15 != 0;
                    self.local_controls.change_scope(false, self.controls.skip, self.controls.auto, skip_on,
                        None, h, self.client, &self.worker)?;
                }
            }
            if !fade.present(h, self.client, self.canvas, &mut self.audio, &mut self.draw_scene)? {
                return Ok(VmYield::WaitUntil(clock.saturating_add(1)));
            }
            let kind = fade.kind;
            self.scene_fade = None;
            self.release_v1_scaled_image(h)?;
            if !kind.fades_text() {
                if let Some(page) = self.message_backdrop.page {
                    page.clear(h, self.client, false)?;
                }
            }
            // clearAll(9, 0): every character leaves at once.
            self.portraits.clear_all(h, self.client, &mut self.panels)?;
        }
        if let Some(fade) = &mut self.v1_page_fade {
            if !fade.present(h, self.client)? {
                return Ok(VmYield::WaitUntil(clock.saturating_add(1)));
            }
            self.v1_page_fade = None;
        }
        if !self.message_backdrop.present(h, self.client)? {
            return Ok(VmYield::WaitUntil(clock.saturating_add(1)));
        }
        if !self.local_controls.present(h, self.client)? {
            return Ok(VmYield::BudgetExhausted);
        }
        if !self.midori_marker.poll(self.client)? {
            return Ok(VmYield::BudgetExhausted);
        }
        if !self.midori_areas.poll()? {
            return Ok(VmYield::BudgetExhausted);
        }
        if !self.midori_areas.present(h, self.client, self.controls.skip)? {
            return Ok(VmYield::WaitUntil(clock.saturating_add(1)));
        }
        if let Some((bank, task)) = &mut self.pending_cg_config {
            let Some(config) = task.try_take()? else {
                return Ok(VmYield::BudgetExhausted);
            };
            self.cg_galleries[*bank].config = config;
            self.pending_cg_config = None;
        }
        if let Some(task) = &mut self.pending_replay {
            let Some(replay) = task.try_take()? else {
                return Ok(VmYield::BudgetExhausted);
            };
            self.pending_replay = None;
            // A missing file keeps the previous definition.
            if let Some(replay) = replay {
                self.replay = replay;
            }
        }
        if let Some(task) = &mut self.pending_settings {
            let Some(directives) = task.try_take()? else {
                return Ok(VmYield::BudgetExhausted);
            };
            self.pending_settings = None;
            self.apply_settings(directives).with_context(|| format!("ExHibit {} settings file", self.name))?;
        }
        if let Some(task) = &mut self.pending_shortcuts {
            let Some(loaded) = task.try_take()? else {
                return Ok(VmYield::BudgetExhausted);
            };
            self.pending_shortcuts = None;
            if let Some((flags, definitions)) = loaded {
                self.shortcut_flags = flags;
                self.midori_shortcuts.replace(definitions);
            }
        }
        if let Some(task) = &mut self.pending_favorite_voice {
            let Some(settings) = task.try_take()? else {
                return Ok(VmYield::BudgetExhausted);
            };
            self.favorite_voice = Some(settings);
            self.pending_favorite_voice = None;
        }
        if let Some(task) = &mut self.v1_precache {
            if task.try_take()?.is_none() {
                return Ok(VmYield::BudgetExhausted);
            }
            self.v1_precache = None;
        }
        if let Some((id, task)) = &mut self.pending_message_area {
            let Some(catalog) = task.try_take()? else {
                return Ok(VmYield::BudgetExhausted);
            };
            let id = *id;
            self.message_areas.merge_missing(catalog);
            self.bind_v1_message_frame(id, h)?;
            self.pending_message_area = None;
            if self.message_backdrop.waiting() {
                return Ok(VmYield::WaitUntil(clock.saturating_add(1)));
            }
        }
        if let Some(reason) = self.poll_cg_billboard(h)? {
            return Ok(reason);
        }
        if self.animations.waiting() {
            return Ok(VmYield::WaitUntil(clock.saturating_add(1)));
        }
        if !self.panels.poll(h, self.client)? {
            return Ok(VmYield::BudgetExhausted);
        }
        if self.config.is_some() {
            return self.tick_config(h, input, clock);
        }
        // ui fork: script-view fades and the view select loop.
        let fading = self.script_views.tick(h, self.client, &mut self.panels)?;
        if fading && self.script_views.wait_fade {
            return Ok(VmYield::WaitUntil(clock.saturating_add(1)));
        }
        self.script_views.wait_fade &= fading;
        if self.script_views.selecting() {
            let pointer = if h.ui_input_owned(self.client).unwrap_or(false) {
                None
            } else {
                match h.input_observation(self.client) {
                    Ok(observed) if observed.focused == Some(false)
                        || observed.pointer_inside == Some(false) => None,
                    Ok(observed) => observed.pointer.or(Some([input.pointer_x, input.pointer_y])),
                    Err(_) => Some([input.pointer_x, input.pointer_y]),
                }
            };
            let panels = &self.panels;
            match self.script_views.poll(h, self.client, &mut self.registers, input, pointer, |slot| panels.input_blocked(slot))? {
                script_view::Outcome::Done => {}
                script_view::Outcome::Waiting => return Ok(VmYield::WaitUntil(clock.saturating_add(16))),
                script_view::Outcome::Action(104, ..) => {
                    self.open_config(h)?;
                    return Ok(VmYield::BudgetExhausted);
                }
                script_view::Outcome::Action(id, args, text) => {
                    bail!("unsupported ExHibit view item action {id} {args:?} {:?} (native load, configuration or restart screen)",
                        text.map(|t| String::from_utf8_lossy(&t).into_owned()))
                }
            }
        }
        if self.v1_load.is_some() && let Some(reason) = self.tick_v1_load(h, input, clock)? {
            return Ok(reason);
        }
        if let Some(question) = &mut self.question {
            let pointer = if h.ui_input_owned(self.client).unwrap_or(false) {
                None
            } else {
                match h.input_observation(self.client) {
                    Ok(observed) if observed.focused == Some(false)
                        || observed.pointer_inside == Some(false) => None,
                    Ok(observed) => observed.pointer.or(Some([input.pointer_x, input.pointer_y])),
                    Err(_) => Some([input.pointer_x, input.pointer_y]),
                }
            };
            match question.poll(h, self.client, &self.registers, input, pointer, clock, self.controls.skip)? {
                Some((register, id)) => {
                    self.registers.set_normal(register, id)?;
                    self.question = None;
                }
                None => return Ok(VmYield::WaitUntil(clock.saturating_add(16))),
            }
        }
        if let Some(selection) = &mut self.selection {
            let pointer = if h.ui_input_owned(self.client).unwrap_or(false) {
                None
            } else {
                match h.input_observation(self.client) {
                    Ok(observed) if observed.focused == Some(false)
                        || observed.pointer_inside == Some(false) => None,
                    Ok(observed) => observed.pointer.or(Some([input.pointer_x, input.pointer_y])),
                    Err(_) => Some([input.pointer_x, input.pointer_y]),
                }
            };
            let (owned, action) = self.local_controls.pointer(h, self.client, input, pointer,
                |slot| self.panels.input_blocked(slot))?;
            if owned {
                selection.poll(&self.panels, input, None);
                if let Some(action) = action {
                    use local_controls::ToolbarAction;
                    match action {
                        ToolbarAction::Auto => {
                            let active = !self.controls.auto;
                            self.controls.auto = active;
                            self.registers.set_system(11, i32::from(active))?;
                            self.local_controls.set_bank(h, self.client, local_controls::ToolbarAction::Auto, active)?;
                            if active {
                                self.controls.skip = false;
                                let value = self.registers.read(Value::System(10))? & !15;
                                self.registers.set_system(10, value)?;
                                self.local_controls.set_bank(h, self.client, local_controls::ToolbarAction::Skip, false)?;
                            }
                        }
                        ToolbarAction::Skip => {
                            let value = self.registers.read(Value::System(10))?;
                            let active = value & 15 == 0;
                            self.registers.set_system(10, (value & !15) | i32::from(active))?;
                            self.local_controls.set_bank(h, self.client, local_controls::ToolbarAction::Skip, active)?;
                            if active {
                                self.controls.auto = false;
                                self.registers.set_system(11, 0)?;
                                self.local_controls.set_bank(h, self.client, local_controls::ToolbarAction::Auto, false)?;
                            } else {
                                self.controls.skip = false;
                            }
                        }
                        other => bail!("unsupported ExHibit toolbar action {} ({other:?})", other.native_id()),
                    }
                }
                return Ok(VmYield::WaitForInput);
            }
            if let Some((regs, ..)) = selection.extended {
                let Some(values) = selection.poll_2011(&self.panels, input, pointer, h.now_ms()) else {
                    return Ok(VmYield::WaitUntil(h.now_ms().saturating_add(16)));
                };
                for (reg, value) in regs.iter().zip(values) {
                    if *reg >= 0 {
                        self.registers.set_normal(*reg, value)?;
                    }
                }
                self.last_pick = Some(values[0]);
                self.selection = None;
                return Ok(VmYield::BudgetExhausted);
            }
            let Some(id) = selection.poll(&self.panels, input, pointer) else {
                return Ok(VmYield::WaitForInput);
            };
            self.registers.set_normal(selection.destination, i32::from(id))?;
            self.last_selected_item = Some(id);
            self.selection = None;
        }
        if let Some((dest, task)) = &mut self.slot_query {
            let Some(occupied) = task.try_take()? else {
                return Ok(VmYield::BudgetExhausted);
            };
            self.registers.set_normal(*dest, i32::from(occupied))?;
            self.slot_query = None;
        }
        if let Some(task) = self.native_load.as_mut() {
            let Some(loaded) = task.try_take()? else {
                return Ok(VmYield::BudgetExhausted);
            };
            self.native_load = None;
            // The slot is validated and detached; the live state is intact.
            // Native loadRequest restarts treg 2 in liteExec load mode and
            // replays it to R5 under a cover, which needs RLD v3 skip-mode
            // execution of every record.
            bail!(
                "ExHibit native load of {} to record {} (data version {}) needs the RLD v3 load-mode replay, which is not implemented",
                String::from_utf8_lossy(loaded.scenario()), loaded.record(), loaded.version,
            );
        }
        if let Some(task) = self.system_flush.as_mut() {
            if task.try_take()?.is_none() {
                return Ok(VmYield::BudgetExhausted);
            }
            self.system_flush = None;
        }
        if let Some((after, pending)) = self.autosave.take() {
            use crysirror_core::service::CivilTimeState;
            match pending {
                Autosave::Clock(slot, mut clock) => {
                    self.autosave = Some((after, match clock.poll()? {
                        CivilTimeState::Pending => Autosave::Clock(slot, clock),
                        CivilTimeState::Failed(error) => bail!("ExHibit autosave clock: {error}"),
                        CivilTimeState::Ready(time) => {
                            ensure!(time.client == self.client, "foreign ExHibit autosave clock");
                            let class = self.save_class.clone().context("missing ExHibit save class")?;
                            let storage = h.storage(self.client)?;
                            Autosave::Write(self.worker.spawn(move |cancel| {
                                cancel.check()?;
                                let next = slot.next;
                                slot.write(storage.as_ref(), &class, time)?;
                                Ok(next)
                            })?)
                        }
                    }));
                    return Ok(VmYield::BudgetExhausted);
                }
                Autosave::NativeClock(pending, mut clock) => {
                    self.autosave = Some((after, match clock.poll()? {
                        CivilTimeState::Pending => Autosave::NativeClock(pending, clock),
                        CivilTimeState::Failed(error) => bail!("ExHibit save clock: {error}"),
                        CivilTimeState::Ready(time) => {
                            ensure!(time.client == self.client, "foreign ExHibit save clock");
                            let storage = h.storage(self.client)?;
                            let sources = self.sources.clone().context("missing ExHibit save sources")?;
                            let resident = self.seeds.map(|s| s.resident).context("missing ExHibit save resident")?;
                            Autosave::NativeWrite(self.worker.spawn(move |cancel| {
                                cancel.check()?;
                                let layout = native_save::Layout::read(storage.as_ref(), &sources, resident)?;
                                pending.write(storage.as_ref(), &layout, time)
                            })?)
                        }
                    }));
                    return Ok(VmYield::BudgetExhausted);
                }
                Autosave::NativeWrite(mut write) => {
                    let Some(next) = write.try_take()? else {
                        self.autosave = Some((after, Autosave::NativeWrite(write)));
                        return Ok(VmYield::BudgetExhausted);
                    };
                    if let Some(next) = next {
                        // autoSave advances sreg 7 and flushSysreg sets S0.
                        self.registers.set_system(7, next)?;
                        if self.midori_system_path.is_some() {
                            self.registers.set_system(0, 0)?;
                        }
                        self.registers.set_normal(3, -1)?;
                    }
                    let script = self.script.as_mut().context("missing save continuation")?;
                    script.pc = after;
                    script.remaining -= 1;
                }
                Autosave::Write(mut write) => {
                    let Some(next) = write.try_take()? else {
                        self.autosave = Some((after, Autosave::Write(write)));
                        return Ok(VmYield::BudgetExhausted);
                    };
                    self.registers.set_system(0, 0)?;
                    self.registers.set_system(7, next)?;
                    self.registers.set_normal(3, -1)?;
                    let script = self.script.as_mut().context("missing autosave continuation")?;
                    script.pc = after;
                    script.remaining -= 1;
                }
            }
        }
        if let Some((wait, fade)) = self.leaving {
            // Inside a skip block (0xf9) a new press cuts the movie wait.
            let wait = wait && !self.controls.block.active();
            if let Some(movie) = self.movie.as_mut() {
                if let Some(until) = movie.leave(self.client, h, wait, fade)? {
                    return Ok(VmYield::WaitUntil(until));
                }
            }
            self.movie = None;
            self.leaving = None;
        }
        if self.v1_gallery_movies.is_some() && self.next_gallery_movie(h)? {
            return Ok(VmYield::BudgetExhausted);
        }
        // svdProc runs a say's message explain records once their time has
        // passed; they execute as an inline expansion between say polls.
        if !self.explain_inline && self.v1_dialogue.is_some() && let Some(group) = self.say_explain.as_mut() {
            let due = group.due(h.now_ms(), false);
            if !due.is_empty() {
                let resident = self.script.as_ref().and_then(|s| s.resident);
                let inline = inline_script_flags(self.abi, resident, &due)?;
                ensure!(self.inline_parent.is_none(), "unsupported ExHibit message explain inside an expansion");
                let parent = self.script.replace(inline).context("missing ExHibit script")?;
                self.inline_parent = Some(parent);
                self.explain_inline = true;
            }
        }
        if !self.explain_inline {
            if let Some(reason) = self.tick_say(h, input)? {
                return Ok(reason);
            }
            // Records not yet run when the say returns are dropped.
            self.say_explain = None;
        }
        if self.script.is_none() {
            if self.load.is_none() {
                let storage = h.storage(self.client)?;
                let path = if let Some(resume) = &self.v1_resume {
                    resume.asset_path.clone()
                } else if let Some((_, path)) = &self.v1_restore {
                    path.clone()
                } else {
                    script_path(&self.name)?
                };
                let (abi, sources, mut seeds, name) = (
                    self.abi,
                    self.sources.clone(),
                    self.seeds,
                    self.name.clone(),
                );
                let open_system = !self.system_opened;
                let system_limits = self.limits;
                let initial_system = if !open_system {
                    None
                } else {
                    self.save_class.clone().zip(self.limits)
                };
                self.load = Some(self.worker.spawn(move |cancel| {
                    cancel.check()?;
                    let reader = storage.open_read(&path)?;
                    let mut bytes = crysirror_resource::read_all(reader.as_ref(), 8 << 20)?;
                    if abi == 3 {
                        if seeds.is_none() {
                            seeds = Some(profile::Seeds::read(
                                storage.as_ref(),
                                sources
                                    .as_ref()
                                    .context("missing v3 initialization sources")?,
                            )?)
                        }
                        seeds
                            .context("missing v3 initialization")?
                            .decode(&name, &mut bytes)?;
                    }
                    cancel.check()?;
                    let bytes = match seeds.filter(|_| abi == 3) {
                        Some(seeds) => attach_includes(bytes, &mut |include| {
                            let path = script_path(include)?;
                            let mut data = crysirror_resource::read_all(storage.open_read(&path)?.as_ref(), 8 << 20)?;
                            seeds.decode(include, &mut data)?;
                            Ok(data)
                        })?,
                        None => bytes,
                    };
                    let mut script = Script::new(bytes, abi)?;
                    script.resident = seeds.map(|s| s.resident);
                    let midori_system_path = if open_system
                        && seeds.is_some_and(|s| s.resident == profile::Resident::Midori2011)
                    {
                        sources.as_ref().map(|sources| profile::Seeds::midori_system_path(storage.as_ref(), sources)).transpose()?
                    } else {
                        None
                    };
                    let mut system = initial_system
                        .map(|(class, limits)| v1_save::read_system(storage.as_ref(), &class, limits))
                        .transpose()?.flatten();
                    if let Some((path, limits)) = midori_system_path.as_ref().zip(system_limits) {
                        system = v1_save::read_system_path(storage.as_ref(), path, limits)?;
                    }
                    Ok(ScenarioLoad { script, seeds, path, system, midori_system_path })
                })?);
            }
            if let Some(ScenarioLoad { mut script, seeds, path, system, midori_system_path }) = self
                .load
                .as_mut()
                .context("missing scenario task")?
                .try_take()?
            {
                if let Some(system) = system {
                    self.registers.load_system_bank(system)?;
                }
                if let Some(path) = midori_system_path {
                    self.midori_system_path = Some(path);
                }
                self.system_opened = true;
                let mut restore = None;
                if let Some(resume) = self.v1_resume.take() {
                    script.seek_record(resume.next)?;
                    script.returns = resume.returns;
                    script.block = resume.block;
                    self.registers.scenario_loaded_native(resume.native_path)?;
                } else if let Some((block, _)) = self.v1_restore.take() {
                    self.registers.scenario_loaded(&path)?;
                    restore = Some(self.resume_v1_load(h, &mut script, block)?);
                } else {
                    self.registers.scenario_loaded(&path)?;
                }
                if script.resident.is_some() {
                    self.midori_positions = Some(midori_positions::Work::begin_script());
                }
                self.panels.set_late_layers(script.resident.is_some_and(|r| r.late()));
                self.script = Some(script);
                if let Some(Some(inline)) = restore {
                    self.inline_parent = self.script.replace(inline);
                }
                self.seeds = seeds;
                self.load = None;
            }
            return Ok(VmYield::BudgetExhausted);
        }
        let now = h.now_ms();
        if now < self.deadline {
            return Ok(VmYield::WaitUntil(
                if self.clip.is_some() || self.billboard_fade.is_some() || self.animations.live() {
                    now.saturating_add(1).min(self.deadline)
                } else {
                    self.deadline
                },
            ));
        }
        for _ in 0..budget {
            if self.script.as_ref().is_some_and(|s| s.remaining == 0) {
                if let Some(parent) = self.inline_parent.take() {
                    // A composite record's expansion ran out; resume after it.
                    self.script = Some(parent);
                    if std::mem::take(&mut self.explain_inline) {
                        // The say resumes; its record has already run.
                        return Ok(VmYield::BudgetExhausted);
                    }
                }
            }
            let script = self.script.as_mut().context("missing ExHibit script")?;
            let pc = script.pc;
            if script.remaining == 0 && self.queued_actions.is_empty() {
                if self.native_definition && let Some(entry) = self.v1_entry.take() {
                    // The definition scripts ran out: hand over to the INI entry.
                    self.native_definition = false;
                    self.request_transferred_script(entry);
                    return Ok(VmYield::BudgetExhausted);
                }
                ensure!(!self.native_definition, "unsupported ExHibit original startup after def.rld (camera baseline, local controls and release handoff)");
                self.halted = true;
                return Ok(VmYield::Halted);
            }
            if script.abi == 3 && script.returns.is_empty() {
                self.registers
                    .set_normal(5, (script.start.remaining - script.remaining) as i32)?;
            }
            let action = match self.queued_actions.pop_front() {
                Some(action) => action,
                None => script
                    .next()
                    .with_context(|| format!("ExHibit {}.rld+{pc:#x}", self.name))?,
            };
            // CRYSIRROR_EXHIBIT_TRACE=1: every executed record (diagnostics).
            if std::env::var_os("CRYSIRROR_EXHIBIT_TRACE").is_some() {
                let text: String = format!("{action:?}").chars().take(160).collect();
                eprintln!("EXHIBIT_TRACE {} {}.rld+{pc:#x} {text}", now, self.name);
            }
            let action = match action {
                // leaveClip(1, 1, rect, ms, blur, mode, hq) (0x39cf0): stop
                // the magnification where it is and run the native clip to
                // the remembered or authored target, waiting for it.
                Action::SettleV1Clip(rect, ms, mode) => {
                    let current = midori_clip::current(self.abi, self.clip.as_ref(), &self.midori_background, &self.draw_scene);
                    match rect.or(self.magnify_target).zip(current) {
                        Some((target, _)) if self.abi == 3 => Action::MidoriClip(midori_clip::Enter {
                            rect: target, ms, blur: 0, mode, flags: 0, leave: true,
                        }),
                        Some((target, current)) if target != current || self.clip.is_some() => {
                            Action::Clip(target, ms, mode, true, 0)
                        }
                        _ => Action::RetireV1Clip(false),
                    }
                }
                action => action,
            };
            let ms = match action {
                Action::V1ClearPage(with_name, duration) => {
                    if let Some(page) = self.message_backdrop.page {
                        if duration == 0 {
                            page.clear(h, self.client, with_name)?;
                        } else {
                            self.animations.leave(panel_animation::Kind::Fade, 5, false);
                            if self.controls.skip {
                                page.clear(h, self.client, true)?;
                            } else {
                                self.v1_page_fade = Some(v1_printer_page::ClearFade::new(page, now, duration));
                                return Ok(VmYield::WaitUntil(now.saturating_add(1)));
                            }
                        }
                    }
                    0
                }
                Action::MidoriSay(character, speaker, mut line, explain) => {
                    ensure!(self.midori_areas.installed().is_some() && self.midori_areas.depth() > 0
                        && !self.controls.skipping() && !self.controls.auto,
                        "unsupported ExHibit 2011 say without an open printer or in an advance mode");
                    // cmdMessage keeps an authored name except "*" and for
                    // characters 1 and 2, which print their own name.
                    let authored = (character != 1 && character != 2 && speaker != b"*").then_some(speaker);
                    let name = match authored {
                        Some(bytes) => Some(crysirror_resource::text_stream::decode_shift_jis(&bytes, 128)?),
                        None => self.characters.name(character)
                            .map(|n| crysirror_resource::text_stream::decode_shift_jis(n, 128)).transpose()?,
                    };
                    line.say = line.say.speaker_replaced(name);
                    // System flag 4 turns ruby annotations off.
                    if self.registers.read(Value::System(23))? & 0x10 != 0 {
                        line.say = line.say.without_ruby();
                    }
                    self.v1_dialogue = Some(self.prepare_say(h, line)?);
                    self.say_explain = (!explain.is_empty()).then(|| say_explain::Group::new(explain, h.now_ms()));
                    return Ok(VmYield::BudgetExhausted);
                }
                Action::Glitch(g) => {
                    let late = script.resident.is_some_and(|r| r.late());
                    let channel = usize::from(g.channel);
                    let scene_cg = match (g.destination, g.source) {
                        (glitch::Endpoint::Scene, glitch::Endpoint::Cg(id)) => Some(id),
                        _ => None,
                    };
                    let input = |vm: &Self, h: &mut dyn HostServices, e: glitch::Endpoint| -> Result<(crysirror_core::image_processing::ImageInput, [i32; 2], [u32; 2], u8)> {
                        use crysirror_core::image_processing::ImageInput;
                        Ok(match e {
                            glitch::Endpoint::Layer(slot) => vm.panels.slot_input(slot)?
                                .with_context(|| format!("ExHibit glitch over unbound layer slot {slot}"))?,
                            glitch::Endpoint::Scene => {
                                let path = vm.midori_background.live_asset().context("ExHibit glitch of a scene without a CG background")?;
                                let image = h.published_image_resource(vm.client, &path)?
                                    .with_context(|| format!("missing ExHibit background image {path}"))?;
                                (ImageInput::Resource(image), [0, 0], vm.canvas, 16)
                            }
                            glitch::Endpoint::Cg(id) => {
                                let path = mosaic::cg_asset(id);
                                let size = h.image_size(vm.client, &path)?;
                                (ImageInput::Asset { path, size, fingerprint: None }, [0, 0], size, 16)
                            }
                        })
                    };
                    let (base, origin, size, level) = input(self, h, g.destination)?;
                    let (source, _, source_size, _) = input(self, h, g.source)?;
                    ensure!(source_size == size, "unsupported ExHibit glitch source size {source_size:?} for {size:?}");
                    // tmInitGlitch replaces the channel without drawLast.
                    self.glitches[channel] = None;
                    if !self.controls.skipping() {
                        self.glitches[channel] = Some(glitch::Run {
                            glitch: g.clone(), source, base, size, origin, level,
                            started: h.now_ms(), last: None, frame: 0, job: None, ending: false,
                        });
                    }
                    let continuous = g.continuous;
                    if !continuous && self.glitches[channel].is_some() {
                        self.glitch_wait = Some(g.channel);
                        self.glitch_after = scene_cg;
                        return Ok(VmYield::BudgetExhausted);
                    }
                    if let Some(cg) = scene_cg {
                        let draw = midori_background::Draw::full_canvas_view(0,
                            &[cg, 255, 0, 0, 0, 0, 0, 0, 0, 0, 0, -1, -1, 0, 0, 0], self.canvas, late)?;
                        if self.midori_background.issue(draw, h, self.client, &self.worker, &mut self.registers)? {
                            return Ok(VmYield::BudgetExhausted);
                        }
                    }
                    0
                }
                Action::CorrectCharacter { cid, body, offset, store, entered } => {
                    self.portraits.correct(cid, body, offset, store, entered);
                    0
                }
                Action::ClearCharacterCorrections => {
                    self.portraits.clear_corrections();
                    0
                }
                Action::EnterTransform(e) => {
                    let from = match e.from {
                        Some(r) => r,
                        None => {
                            let (origin, size) = self.panels.rect(e.slot).context("ExHibit transform of an unbound layer")?;
                            [origin[0], origin[1], size[0] as i32, size[1] as i32]
                        }
                    };
                    let ms = if self.controls.skipping() { 0 } else { e.ms };
                    self.transforms[usize::from(e.channel)] = Some(transform::Run {
                        slot: e.slot, from, to: e.to, start: h.now_ms(), ms, curve: e.curve,
                    });
                    if !e.asynchronous {
                        self.transform_wait = Some(e.channel);
                        return Ok(VmYield::BudgetExhausted);
                    }
                    0
                }
                Action::LeaveTransform(channel, wait) => {
                    if wait && self.transforms[usize::from(channel)].is_some() {
                        self.transform_wait = Some(channel);
                        return Ok(VmYield::BudgetExhausted);
                    }
                    // endResampling: the layer keeps the reached rectangle.
                    self.transforms[usize::from(channel)] = None;
                    0
                }
                Action::LeaveGlitch(channel) => {
                    // tmExitGlitch(channel, false): drawLast without waiting.
                    if let Some(run) = self.glitches[usize::from(channel)].as_mut() {
                        run.ending = true;
                        run.job = None;
                    }
                    0
                }
                Action::Mosaic(m) => {
                    let scene_cg = m.scene_cg();
                    let before = self.midori_background.live_asset();
                    ensure!(m.target != mosaic::Target::Scene || !m.sources.contains(&mosaic::Source::Target) || before.is_some(),
                        "unsupported ExHibit scene mosaic without a CG background");
                    self.mosaics.insert(m.id, (mosaic::Running::new(m, before, h.now_ms()), true));
                    if let Some(cg) = scene_cg {
                        // cmdMosic draws the new CG as the background at once
                        // (sub_100C0710); the overlay covers it until it ends.
                        let late = script.resident.is_some_and(|r| r.late());
                        let draw = midori_background::Draw::full_canvas_view(0,
                            &[cg, 255, 0, 0, 0, 0, 0, 0, 0, 0, 0, -1, -1, 0, 0, 0], self.canvas, late)?;
                        if self.midori_background.issue(draw, h, self.client, &self.worker, &mut self.registers)? {
                            return Ok(VmYield::BudgetExhausted);
                        }
                    }
                    0
                }
                Action::SetVolume { lane, levels, ms, wait } => {
                    // volumeMusic/volumeEnv/volumeLoopEffect: the scene levels
                    // follow, the live buffer ramps through correctVolume of
                    // S31/S32/S38. The ramp is the shared stereo post gain
                    // relative to the gain the buffer started with.
                    let ms = if self.controls.skipping() { 0 } else { ms };
                    let (live, slot) = match lane {
                        0 => (self.midori_music.live_start(), 31),
                        1 => (self.midori_ambient.live_start(), 32),
                        _ => (self.audio.loop_start(), 38),
                    };
                    match lane {
                        0 => if let Some((_, scene)) = self.midori_music.live_volume() { scene.set_levels(levels) },
                        1 => if let Some((_, scene)) = self.midori_ambient.live_volume() { scene.set_levels(levels) },
                        _ => {}
                    }
                    if let Some((channel, start)) = live {
                        let from = sound::packed_stereo(&self.registers, slot, start)?;
                        let to = sound::packed_stereo(&self.registers, slot, levels)?;
                        let gains = std::array::from_fn(|i| if from[i] == 0 { 0. } else { (to[i] as f32 / from[i] as f32).min(4.) });
                        h.submit_audio(self.client, crysirror_core::service::AudioRequest::SetStereoGain {
                            channel, gains, fade_ms: ms as f32,
                        })?;
                        self.volume_fades[usize::from(lane)] = h.now_ms() + u64::from(ms);
                    }
                    if wait { u64::from(ms) } else { 0 }
                }
                Action::WaitVolumeFade(lane) => {
                    self.volume_fades[usize::from(lane)].saturating_sub(h.now_ms())
                }
                Action::ChangeAndFlush(change) => {
                    self.registers.change(change)?;
                    // flushSysreg writes S0 = 0 with the bank; the late
                    // residents' system file is not modelled yet (counted).
                    self.registers.set_system(0, 0)?;
                    let Some(system) = self.midori_system_path.clone() else {
                        self.deferred_native_system_flushes += 1;
                        continue;
                    };
                    let limits = self.limits.context("missing ExHibit register dimensions")?;
                    let bytes = v1_save::write_integer_bank(limits.sys, |i| self.registers.read(Value::System(i)))?;
                    let storage = h.storage(self.client)?;
                    self.system_flush = Some(self.worker.spawn(move |cancel| {
                        cancel.check()?;
                        storage.write_atomic(&system, &bytes)?;
                        Ok(())
                    })?);
                    return Ok(VmYield::BudgetExhausted);
                }
                Action::MidoriSePick(pick) => {
                    if self.rng == 0 {
                        self.rng = h.now_ms() | 1;
                    }
                    let index = if pick.ids.len() > 1 {
                        self.rng ^= self.rng << 13;
                        self.rng ^= self.rng >> 7;
                        self.rng ^= self.rng << 17;
                        (self.rng % pick.ids.len() as u64) as usize
                    } else {
                        0
                    };
                    let id = pick.ids[index];
                    match pick.kind & 0xff {
                        0 => {
                            let effect = sound::Effect2011::Play { id, levels: pick.levels, slot: pick.slot, sync: pick.sync };
                            if self.audio.issue_2011_effect(h, self.client, &self.registers, effect, self.controls.skip)? {
                                return Ok(VmYield::BudgetExhausted);
                            }
                        }
                        1 if !self.controls.skipping() => {
                            // playVoice (async); the character byte selects
                            // correctVoiceVolume, otherwise S33 and S30 bit 17.
                            let character = (pick.kind >> 8 & 0xff) as i32;
                            let s30 = self.registers.read(Value::System(30))?;
                            let levels = if character > 0 {
                                let muted = if s30 & 1 != 0 {
                                    self.registers.read(Value::System(43 + 2 * character))? != 0
                                } else {
                                    s30 & 0x8_0000 != 0
                                };
                                (!muted).then(|| -> Result<[u32; 2]> {
                                    Ok(if s30 & 1 != 0 {
                                        let v = self.registers.read(Value::System(44 + 2 * character))?;
                                        sound::device_levels(pick.levels.map(|l| v * l / 256))
                                    } else {
                                        sound::packed_stereo(&self.registers, 34, pick.levels)?
                                    })
                                }).transpose()?
                            } else {
                                (s30 & 0x2_0000 == 0).then(|| sound::packed_stereo(&self.registers, 33, pick.levels)).transpose()?
                            };
                            if let Some(stereo) = levels {
                                self.se_voice = Some(voice::Voice::begin_archive(h, &self.worker, self.client, id, false, stereo)?);
                            }
                            if id >= 0 {
                                self.registers.mark_message(id)?;
                            }
                        }
                        1 => {}
                        kind => bail!("unsupported ExHibit 2011 effect bank {kind}"),
                    }
                    0
                }
                Action::MidoriSeVoiceStop(fade) => {
                    if let Some(voice) = self.se_voice.as_mut() {
                        if !voice.poll(h, self.client)? {
                            script.pc = pc;
                            script.remaining += 1;
                            return Ok(VmYield::BudgetExhausted);
                        }
                    }
                    self.se_voice = None;
                    let playing = h.audio_info(self.client, voice::CHANNEL)?.is_some_and(|a| !a.stopping);
                    if fade == 0 && playing && !self.controls.skipping() {
                        // waitVoice: the stop follows the voice's end.
                        script.pc = pc;
                        script.remaining += 1;
                        return Ok(VmYield::WaitUntil(h.now_ms() + 16));
                    }
                    h.submit_audio(self.client, crysirror_core::service::AudioRequest::Stop {
                        channel: voice::CHANNEL, fade_ms: if self.controls.skipping() { 0. } else { fade as f32 },
                    })?;
                    0
                }
                Action::TimeKeeperStart(start) => {
                    self.time_keeper.start(start, h.now_ms());
                    0
                }
                Action::TimeKeeperCheck(check) => {
                    use crysirror_core::service::buttons;
                    let keys = buttons::MOUSE_LEFT | buttons::MOUSE_RIGHT | buttons::ESCAPE | buttons::ENTER | buttons::SPACE;
                    let held = (input.buttons_down | input.buttons_pressed) & keys != 0;
                    match self.time_keeper.check(check, h.now_ms(), held) {
                        time_keeper::Outcome::Done(value) => {
                            if check.register >= 0 {
                                self.registers.set_local(check.register, value)?;
                            }
                            0
                        }
                        time_keeper::Outcome::Wait(until) => {
                            script.pc = pc;
                            script.remaining += 1;
                            return Ok(VmYield::WaitUntil(until));
                        }
                        time_keeper::Outcome::Leave(target) => {
                            let command = midori_transfer::Command::parse(&target, None, false)?;
                            script.pc = pc;
                            script.remaining += 1;
                            self.begin_midori_transfer(h, command)
                                .with_context(|| format!("ExHibit {}.rld+{pc:#x}", self.name))?;
                            return Ok(VmYield::BudgetExhausted);
                        }
                    }
                }
                Action::SetDoneFlag { kind, set, items } => {
                    use registers::Bank;
                    for (first, last, range) in items {
                        for id in first..=last {
                            match (kind, set) {
                                (0, true) => self.registers.experience(Bank::Cg, id)?,
                                (0, false) => self.registers.clear_experience(Bank::Cg, id)?,
                                (1, true) => self.registers.experience(Bank::Sound, id)?,
                                (1, false) => self.registers.clear_experience(Bank::Sound, id)?,
                                // A single scene id also marks (or clears) the
                                // message of that number; ranges do not.
                                (2, true) => {
                                    self.registers.experience(Bank::Scene, id)?;
                                    if !range {
                                        self.registers.mark_message(id)?;
                                    }
                                }
                                (2, false) => {
                                    self.registers.clear_experience(Bank::Scene, id)?;
                                    if !range {
                                        self.registers.clear_message(id)?;
                                    }
                                }
                                (_, true) => self.registers.mark_message(id)?,
                                (_, false) => self.registers.clear_message(id)?,
                            }
                        }
                    }
                    0
                }
                Action::EnvVoice(command) => {
                    // stopEnvVoice also drops the fade under the skip states.
                    let skipping = self.controls.skipping();
                    self.env_voices.apply(h, self.client, &self.registers, command, skipping)?;
                    0
                }
                Action::MidoriClearMessage(_ms) => {
                    // The planes clear at once; the native fade time of the
                    // clearing printer is not reproduced.
                    self.midori_areas.clear_text(h, self.client)?;
                    0
                }
                Action::V1Say(line) => {
                    ensure!(self.message_backdrop.opened
                        && !self.controls.skipping() && !self.controls.auto,
                        "unsupported ExHibit dialogue area or advance mode");
                    self.v1_dialogue = Some(if line.wait && line.character >= 3
                        && !self.characters.has_definition(line.character) && self.v1_voice_defs.is_none()
                    {
                        let storage = h.storage(self.client)?;
                        let capacity = self.limits.context("missing ExHibit character limits")?.characters + 3;
                        V1Dialogue::Definitions(line, self.worker.spawn(move |cancel| {
                            cancel.check()?;
                            character::Catalog::read_v1_voice_definitions(storage.as_ref(), capacity)
                        })?)
                    } else {
                        self.prepare_say(h, line)?
                    });
                    return Ok(VmYield::BudgetExhausted);
                }
                Action::V1Character(command) => {
                    if self.abi == 1 && self.v1_voice_defs.is_none() {
                        // defChara is read statically, as for voices.
                        if self.v1_catalog_task.is_none() {
                            let storage = h.storage(self.client)?;
                            let capacity = self.limits.context("missing ExHibit character limits")?.characters + 3;
                            self.v1_catalog_task = Some(self.worker.spawn(move |cancel| {
                                cancel.check()?;
                                character::Catalog::read_v1_voice_definitions(storage.as_ref(), capacity)
                            })?);
                        }
                        match self.v1_catalog_task.as_mut().expect("catalog task").try_take()? {
                            Some(catalog) => {
                                self.v1_voice_defs = Some(catalog);
                                self.v1_catalog_task = None;
                            }
                            None => {
                                script.pc = pc;
                                script.remaining += 1;
                                return Ok(VmYield::BudgetExhausted);
                            }
                        }
                    }
                    let enter_ms = self.registers.read(Value::System(17))?.max(0) as u32;
                    let leave_ms = self.registers.read(Value::System(18))?.max(0) as u32;
                    let mut cx = v1_portrait::Cx {
                        h: &mut *h,
                        c: self.client,
                        panels: &mut self.panels,
                        animations: &mut self.animations,
                        catalog: if self.abi == 3 { &self.characters } else { self.v1_voice_defs.as_ref().expect("catalog") },
                        pool: &self.worker,
                        now,
                        skip: self.controls.skip,
                        view: self.canvas,
                        enter_ms,
                        leave_ms,
                    };
                    let done = if self.portraits.active(pc) {
                        self.portraits.poll(&mut cx)
                    } else {
                        // cmdLeaveCharacters 0x2000000 (late 0x181150): the
                        // draw slots' characters join the list, and every draw
                        // slot showing a listed character is cleared, at once
                        // with bit 0 or over the leave fade.
                        if let v1_portrait::Command::LeaveMany { ids, flags } = &command
                            && flags & 0x200_0000 != 0
                        {
                            let draws = self.midori_actor_slots.characters();
                            let mut listed = self.portraits.leave_list(*ids, *flags);
                            if flags & 0x100_0000 != 0 {
                                listed.extend(draws.iter().map(|(_, cid)| *cid));
                            }
                            let fade = if flags & 1 != 0 || cx.skip {
                                0
                            } else if flags & 0x80 != 0 {
                                ((flags >> 8) & 0xffff) as u64
                            } else {
                                u64::from(leave_ms)
                            };
                            for (slot, cid) in draws {
                                if listed.contains(&cid) {
                                    self.midori_actor_slots.clear_timed(slot, fade, cx.h, cx.c)?;
                                }
                            }
                        }
                        self.portraits.begin(pc, command, &mut cx)
                    }
                    .with_context(|| format!("ExHibit {}.rld+{pc:#x}", self.name))?;
                    if !done {
                        script.pc = pc;
                        script.remaining += 1;
                        return Ok(VmYield::WaitUntil(now.saturating_add(1)));
                    }
                    0
                }
                Action::V1Handycam(command) => {
                    use v1_handycam::Command as C;
                    match command {
                        C::Enter(params) => {
                            let params = match self.backup {
                                Some(b) => params.mapped(|r| backup_rect(b, r, self.canvas)),
                                None => params,
                            };
                            let id = self.draw_scene[0];
                            ensure!(id >= 0 && self.clip.is_none() && self.movie.is_none(),
                                "unsupported ExHibit handycam without a CG background");
                            let (asset, size) = scene_image(&self.scene_override, self.client, h, id)?;
                            let clip: [i32; 4] = self.draw_scene[2..6].try_into()?;
                            let camera = v1_handycam::Handycam::enter(params, asset, size, clip, self.canvas, now)?;
                            self.draw_scene[2..6].copy_from_slice(&camera.entry_clip());
                            self.handycam = Some(camera);
                        }
                        C::Control(params, ms, mode) => {
                            if let Some(camera) = &mut self.handycam {
                                camera.control(params, ms, mode)?;
                            }
                        }
                        C::Draw(id, rect) => {
                            if let Some(camera) = &mut self.handycam {
                                ensure!(id >= 0, "unsupported ExHibit handycam solid draw");
                                let (asset, size) = scene_image(&self.scene_override, self.client, h, id)?;
                                camera.draw(asset, size, rect, now);
                            }
                        }
                        C::Leave => {
                            if let Some(camera) = &mut self.handycam {
                                camera.leave();
                                if !camera.finished() {
                                    // tmExitHandycam waits for the effect to end.
                                    script.pc = pc;
                                    script.remaining += 1;
                                    return Ok(VmYield::WaitUntil(now.saturating_add(1)));
                                }
                                self.draw_scene[2..6].copy_from_slice(&camera.final_clip());
                                self.handycam = None;
                            }
                        }
                    }
                    0
                }
                Action::V3BlockMessage(text) => {
                    // liteExec case 12 skips only for invalidSave and the
                    // load-mode replay (isValidLoadIndex), not for skipping.
                    if !self.native_guard.invalid_save && self.registers.read_normal(3)? != script.block {
                        let resident = script.resident.context("missing ExHibit v3 resident")?;
                        let limits = self.limits.context("missing ExHibit save register dimensions")?;
                        let memo = native_save::block_memo(&self.registers, resident, &text, script.block)?;
                        self.block_message = Some(text);
                        let after = script.pc;
                        script.pc = pc;
                        script.remaining += 1;
                        if self.midori_system_path.is_none() {
                            self.deferred_native_system_flushes += 1;
                        }
                        let pending = native_save::Pending::auto(
                            &mut self.registers, limits, resident, memo, self.midori_system_path.clone(),
                        )?;
                        let clock = h.begin_civil_time(self.client)?;
                        self.autosave = Some((after, Autosave::NativeClock(pending, clock)));
                        return Ok(VmYield::BudgetExhausted);
                    }
                    self.registers.set_normal(3, -1)?;
                    0
                }
                Action::NativeSave { kind, index } => {
                    if !self.native_guard.invalid_save {
                        let resident = script.resident.context("missing ExHibit v3 resident")?;
                        let limits = self.limits.context("missing ExHibit save register dimensions")?;
                        let kind = native_save::Kind::from_native(kind, resident)?;
                        let memo = self.registers.text(1)?.to_vec();
                        let pending = native_save::Pending::slot(&mut self.registers, limits, resident, kind, index, memo)?;
                        let after = script.pc;
                        script.pc = pc;
                        script.remaining += 1;
                        let clock = h.begin_civil_time(self.client)?;
                        self.autosave = Some((after, Autosave::NativeClock(pending, clock)));
                        return Ok(VmYield::BudgetExhausted);
                    }
                    0
                }
                Action::NativeLoad { kind, index } => {
                    if !self.native_guard.invalid_load {
                        let resident = script.resident.context("missing ExHibit v3 resident")?;
                        let limits = self.limits.context("missing ExHibit save register dimensions")?;
                        let kind = native_save::Kind::from_native(kind, resident)?;
                        let sources = self.sources.clone().context("missing ExHibit save sources")?;
                        let storage = h.storage(self.client)?;
                        script.pc = pc;
                        script.remaining += 1;
                        self.native_load = Some(self.worker.spawn(move |cancel| {
                            cancel.check()?;
                            let layout = native_save::Layout::read(storage.as_ref(), &sources, resident)?;
                            native_save::read_slot(storage.as_ref(), &layout, kind, index, limits)?
                                .with_context(|| format!("ExHibit {kind:?} save slot {index} is empty"))
                        })?);
                        return Ok(VmYield::BudgetExhausted);
                    }
                    0
                }
                Action::NativeSaveGuard(mode, value) => {
                    // Toolbar enabling (bit 0x8000) belongs to the control owner.
                    self.native_guard.action151(mode, value);
                    0
                }
                Action::V1AutoSave(memo) => {
                    // liteExec reads the global R3 even if LocalHolder has an
                    // override. Re-entering that block after a load consumes R3
                    // without overwriting the saved slot.
                    if self.registers.read_normal(3)? != script.block {
                        let after = script.pc;
                        script.pc = pc;
                        script.remaining += 1;
                        ensure!(self.save_class.is_some(), "missing ExHibit save class for opcode 0x0c");
                        let limits = self.limits.context("missing ExHibit save register dimensions")?;
                        let slot = v1_save::Slot::capture(&self.registers, limits, self.slots[1], memo)?;
                        let clock = h.begin_civil_time(self.client)?;
                        self.autosave = Some((after, Autosave::Clock(slot, clock)));
                        return Ok(VmYield::BudgetExhausted);
                    }
                    self.registers.set_normal(3, -1)?;
                    0
                }
                Action::SkipBlock(enter) => {
                    self.controls.block.set(enter);
                    0
                }
                Action::DefineMidoriAmbient(def) => {
                    self.midori_ambient.define(def);
                    0
                }
                Action::MidoriChannelVolume(command) => {
                    command.apply(h, self.client, &mut self.registers, &mut self.midori_music, &mut self.midori_ambient)?;
                    0
                }
                Action::MidoriMusic(track) => {
                    let track = track.resolve(&self.registers)?;
                    if self.midori_music.play(h, self.client, &self.registers, track, self.controls.skipping())
                        .with_context(|| format!("ExHibit {}.rld+{pc:#x}", self.name))? {
                        return Ok(VmYield::BudgetExhausted);
                    }
                    0
                }
                Action::StopMidoriMusic(fade) => {
                    if self.midori_music.stop(h, self.client, fade, self.controls.skipping())? {
                        return Ok(VmYield::BudgetExhausted);
                    }
                    0
                }
                Action::MidoriAmbient(command) => {
                    if self.midori_ambient.issue(h, self.client, &self.registers, command, self.controls.skip)
                        .with_context(|| format!("ExHibit {}.rld+{pc:#x}", self.name))? {
                        return Ok(VmYield::BudgetExhausted);
                    }
                    0
                }
                Action::MidoriPosition(cmd) => {
                    self.midori_positions.as_mut().context("missing Midori local position work")?.apply(cmd)?;
                    0
                }
                // fx fork: a pan from a magnified rectangle, while skipping or
                // with HQ set runs as the magnification it is.
                Action::PanMidoriBackground(pan)
                    if self.clip.is_some() || self.midori_background.magnified() || self.controls.skip
                        || self.registers.read(Value::Flag(3))? != 0 =>
                {
                    match self.midori_clip(h, pan.clip(), pc, now)? {
                        midori_clip::Step::Next(ms) => ms,
                        midori_clip::Step::Again(y) => {
                            let script = self.script.as_mut().context("missing ExHibit clip script")?;
                            script.pc = pc;
                            script.remaining += 1;
                            return Ok(y);
                        }
                    }
                }
                Action::PanMidoriBackground(pan) => {
                    ensure!(!self.controls.skip && self.registers.read(Value::Flag(3))? == 0, "unsupported Midori pan HQ or skip state");
                    self.midori_background.pan(pan, now)?;
                    return Ok(VmYield::BudgetExhausted);
                }
                Action::DrawMidoriBackground(draw) => {
                    if let Some(mask) = draw.mask {
                        if !self.v1_masks.contains_key(&mask) && !self.prepare_v1_mask(h, mask)? {
                            let script = self.script.as_mut().context("missing ExHibit mask script")?;
                            script.pc = pc;
                            script.remaining += 1;
                            return Ok(VmYield::BudgetExhausted);
                        }
                        self.midori_background.set_rule(self.v1_masks[&mask].clone());
                    }
                    ensure!(self.canvas == draw.view && self.clip.is_none() && self.magnify_target.is_none()
                        && !self.controls.skip, "unsupported Midori background canvas, clip or skip state");
                    // A new scene draw replaces a glitched scene surface.
                    if std::mem::take(&mut self.glitch_scene_live) {
                        h.submit_engine(self.client, 1, &serde_json::to_vec(&json!({"layers":[{"op":"remove","id":GLITCH_LAYER}]}))?)?;
                        if let Some(old) = self.glitch_scene_image.take() {
                            h.release_image_resource(self.client, &old)?;
                        }
                    }
                    if self.midori_background.issue(draw, h, self.client, &self.worker, &mut self.registers)
                        .with_context(|| format!("ExHibit {}.rld+{pc:#x}", self.name))? {
                        return Ok(VmYield::BudgetExhausted);
                    }
                    0
                }
                Action::MidoriColorFilter(filter) => {
                    self.midori_actor_slots.set_filter(filter)?;
                    0
                }
                Action::DefineMidoriActorSlot(def) => {
                    if let Err(error) = self.midori_actor_slots.define(def) {
                        script.pc = pc;
                        script.remaining += 1;
                        return Err(error).with_context(|| format!("ExHibit {}.rld+{pc:#x}", self.name));
                    }
                    0
                }
                Action::DrawMidoriActor(draw) => {
                    self.midori_actor_fade_ms = self.actor_fade_ms(draw.fade)?;
                    self.midori_actor_slots.draw(draw, &self.characters, h, self.client, &self.worker)
                        .with_context(|| format!("ExHibit {}.rld+{pc:#x}", self.name))?;
                    return Ok(VmYield::BudgetExhausted);
                }
                Action::ClearMidoriActor((slot, fade)) => {
                    let ms = self.actor_fade_ms(fade)?;
                    self.midori_actor_slots.clear_timed(slot, ms, h, self.client)
                        .with_context(|| format!("ExHibit {}.rld+{pc:#x}", self.name))?;
                    0
                }
                Action::Environment(def) => {
                    self.audio.environment.define(def)?;
                    0
                }
                Action::Sound(sound) => {
                    self.audio
                        .issue(h, self.client, &self.registers, &self.worker, sound)
                        .with_context(|| format!("ExHibit {}.rld+{pc:#x}", self.name))?;
                    return Ok(VmYield::BudgetExhausted);
                }
                Action::MidoriEffect(effect) => {
                    if self.audio
                        .issue_2011_effect(h, self.client, &self.registers, effect, self.controls.skip)
                        .with_context(|| format!("ExHibit {}.rld+{pc:#x}", self.name))? {
                        return Ok(VmYield::BudgetExhausted);
                    }
                    0
                }
                Action::CancelSkip => {
                    self.controls.skip = false;
                    let value = self.registers.read(Value::System(10))? & !15;
                    self.registers.set_system(10, value)?;
                    self.local_controls.set_bank(h, self.client, local_controls::ToolbarAction::Skip, false)?;
                    0
                }
                Action::CancelAuto => {
                    self.controls.auto = false;
                    self.registers.set_system(11, 0)?;
                    self.local_controls.set_bank(h, self.client, local_controls::ToolbarAction::Auto, false)?;
                    0
                }
                Action::QuerySlots(dest) => {
                    let counts = self.slots;
                    let storage = h.storage(self.client)?;
                    let query = self.worker.spawn(move |cancel| {
                        cancel.check()?;
                        slot_index::any(storage.as_ref(), counts)
                    })?;
                    self.slot_query = Some((dest, query));
                    return Ok(VmYield::BudgetExhausted);
                }
                Action::LateScreenUpdate(command) => {
                    let result = command.invoke(h, self.client, self.canvas, &mut self.registers, &mut self.late_screen);
                    let pending = self.late_screen.preparing();
                    if pending {
                        self.late_screen_resume = Some(script.pc);
                    }
                    if pending || result.is_err() {
                        script.pc = pc;
                        script.remaining += 1;
                    }
                    let refreshed = result.with_context(|| format!("ExHibit {}.rld+{pc:#x} action 271", self.name))?;
                    if pending || refreshed {
                        // Let the presenter observe the refresh before subsequent records.
                        return Ok(VmYield::BudgetExhausted);
                    }
                    0
                }
                Action::LateText(command) => {
                    self.late_text.apply(&command, &mut self.registers)
                        .with_context(|| format!("ExHibit {}.rld+{pc:#x} action {}", self.name, command.selector))?;
                    0
                }
                Action::FavoriteVoice(call) => {
                    let load = favorite_voice::needs_load(&call, self.favorite_voice.as_ref())
                        .with_context(|| format!("ExHibit {}.rld+{pc:#x}", self.name))?;
                    if load {
                        let storage = h.storage(self.client)?;
                        self.pending_favorite_voice = Some(self.worker.spawn(move |cancel| {
                            cancel.check()?;
                            let read = |path: &VfsPath| -> Result<Option<Vec<u8>>> {
                                if !storage.exists(path) {
                                    return Ok(None);
                                }
                                Ok(Some(storage.read(path)?))
                            };
                            let settings_path = VfsPath::new(Mount::Asset, favorite_voice::SETTINGS)?;
                            let mut settings = favorite_voice::Settings::parse(read(&settings_path)?.as_deref());
                            if !settings.entries.is_empty() {
                                if let Some(bytes) = read(&settings.catalog_path()?)? {
                                    settings.load_catalog(&bytes);
                                }
                            }
                            Ok(settings)
                        })?);
                        return Ok(VmYield::BudgetExhausted);
                    }
                    0
                }
                Action::LateRangeFill(fill) => {
                    fill.apply(&mut self.registers)
                        .with_context(|| format!("ExHibit {}.rld+{pc:#x}", self.name))?;
                    0
                }
                Action::LateAssign(assignment) => {
                    assignment.apply(&mut self.registers)
                        .with_context(|| format!("ExHibit {}.rld+{pc:#x}", self.name))?;
                    0
                }
                Action::Change(change) => {
                    self.registers
                        .change(change)
                        .with_context(|| format!("ExHibit {}.rld+{pc:#x}", self.name))?;
                    0
                }
                Action::Billboard(billboard) => {
                    if !self.billboard_shown {
                        self.billboard_fade = billboard.begin(h, self.client)?;
                        self.billboard_shown = true;
                    }
                    0
                }
                Action::MidoriSceneFade { flags, ms, extra, color, layer } => {
                    // sceneFadeOut 2011 (0x6cd40): audio lanes fade over the
                    // time plus the extra time while a colour cover rises
                    // over 16 levels; settle-flag cleanup follows, then the
                    // background becomes the solid colour, the cover goes
                    // and (without word-0 bit 0x80) the printer clears.
                    let [w0, _] = flags;
                    ensure!(w0 & 0x8000_0000 == 0, "unsupported ExHibit 2011 fade-out callback");
                    let audio = ms + extra;
                    let mut r: Vec<(u16, u8, Vec<i32>, Vec<Vec<u8>>)> = Vec::new();
                    if w0 & 1 != 0 {
                        r.push((0x33, 0, vec![audio, 0], vec![]));
                    }
                    if w0 & 2 != 0 {
                        r.push((0x35, 0, vec![audio], vec![]));
                    }
                    if w0 & 4 != 0 {
                        r.push((0x37, 0, vec![audio], vec![]));
                    }
                    let effect = if ms == 0 || self.controls.skip { 255 } else { 9 };
                    r.push((0x5e, 0x41, vec![], vec![format!(
                        "1,{layer},0,{color},0,0,-1,-1,{ms},{effect},16,0,-2,1,0,0,0,-1,0,0,*,0,0,-1,-1,-1,0,0,0,0,font").into_bytes()]));
                    r.push((0xfff0, 0, vec![w0 as i32, flags[1] as i32], vec![]));
                    r.push((0x4a, 0, vec![color | i32::MIN, 255, 0, 0, 0, 0, 0, 0, 0, 0, 0, -1, -1, 0, 0, 0], vec![]));
                    r.push((0x5f, 0x21, vec![], vec![format!("{layer},-1,0,*").into_bytes()]));
                    if w0 & 0x80 == 0 {
                        r.push((0x1e, 0x10, vec![1, 0], vec![]));
                    }
                    let inline = inline_script_flags(self.abi, script.resident, &r)?;
                    let parent = self.script.replace(inline).context("missing ExHibit script")?;
                    self.inline_parent = Some(parent);
                    return Ok(VmYield::BudgetExhausted);
                }
                Action::LoadSettings(path) => {
                    let storage = h.storage(self.client)?;
                    self.pending_settings = Some(self.worker.spawn(move |cancel| {
                        cancel.check()?;
                        // A missing file returns 4102 without changing state.
                        if !storage.exists(&path) {
                            return Ok(Vec::new());
                        }
                        let reader = storage.open_read(&path)?;
                        rnf::parse(&crysirror_resource::read_all(reader.as_ref(), 0x10000)?)
                    })?);
                    return Ok(VmYield::BudgetExhausted);
                }
                Action::LoadShortcuts { user_first, path } => {
                    let storage = h.storage(self.client)?;
                    self.pending_shortcuts = Some(self.worker.spawn(move |cancel| {
                        cancel.check()?;
                        let user = VfsPath::new(Mount::Save, "shortcut.user.rnf")?;
                        let chosen = if user_first && storage.exists(&user) { user } else { path };
                        if !storage.exists(&chosen) {
                            return Ok(None);
                        }
                        let reader = storage.open_read(&chosen)?;
                        let bytes = crysirror_resource::read_all(reader.as_ref(), 0x10000)?;
                        Ok(Some(midori_shortcuts::parse_file(&bytes)?))
                    })?);
                    return Ok(VmYield::BudgetExhausted);
                }
                Action::FaceSequence(actor, body, face, channel, program) => {
                    self.characters.set_face_sequence(actor, body, face, channel, &program)
                        .with_context(|| format!("ExHibit {}.rld+{pc:#x}", self.name))?;
                    0
                }
                Action::NotifyControls(code, slot) => {
                    // Codes 1 and 0x100 reset toggles bound to action 268.
                    if matches!(code, 1 | 0x100) {
                        self.local_controls.reset_toggles(h, self.client, 268, slot)?;
                    }
                    0
                }
                Action::ClearCharacters => {
                    self.portraits.clear_all(h, self.client, &mut self.panels)?;
                    0
                }
                Action::MidoriSettle { flags: [w0, w1] } => {
                    if w1 & (8 | 0x40) != 0 {
                        if let Some(camera) = self.handycam.take() {
                            self.draw_scene[2..6].copy_from_slice(&camera.final_clip());
                        }
                        if let Some(clip) = self.clip.take() {
                            self.draw_scene[2..6].copy_from_slice(&clip.crop());
                        }
                        self.magnify_target = None;
                    }
                    if w1 & 0x800 != 0 {
                        self.rasters = [None, None];
                    }
                    if w1 & 1 != 0 {
                        self.animations = Default::default();
                    }
                    if w0 & 0x10 != 0 {
                        for slot in 0..8 {
                            self.midori_actor_slots.clear(slot, h, self.client)?;
                        }
                    }
                    if w0 & 0x40 != 0 {
                        self.portraits.clear_all(h, self.client, &mut self.panels)?;
                    }
                    // Word-0 bits 8–15 empty the layer groups 300, 330/400,
                    // 360, 340/500, 350/550, 600, 650 and 800 (0x50380/0x50800).
                    const GROUPS: [&[(i32, i32)]; 8] = [
                        &[(300, 326)], &[(330, 337), (400, 499)], &[(360, 399)], &[(340, 347), (500, 549)],
                        &[(350, 357), (550, 599)], &[(600, 648)], &[(650, 698)], &[(800, 899)],
                    ];
                    for (bit, ranges) in GROUPS.iter().enumerate() {
                        if w0 & (0x100 << bit) == 0 {
                            continue;
                        }
                        for &(a, b) in *ranges {
                            for id in a..=b {
                                if let Ok(slot) = view_definitions::layer2011(id).and_then(|s| Ok(u8::try_from(s)?))
                                    && self.panels.is_bound(slot)
                                {
                                    self.retire_billboard(h, slot, 0)?;
                                }
                            }
                        }
                    }
                    0
                }
                Action::CopyLayer { slot, alias, level, fade } => {
                    use crysirror_core::image_processing::{ImageInput, ImageProcessState};
                    let Some(source) = self.panels.resolve_slot(alias) else { continue };
                    let Some((input, origin, size, source_level)) = self.panels.slot_input(source)? else { continue };
                    let image = match input {
                        ImageInput::Resource(image) => image,
                        input => {
                            if self.snapshot_job.as_ref().is_none_or(|(at, _)| *at != pc) {
                                let job = h.image_metadata(self.client)?.begin_process(input, std::sync::Arc::from(&b"[]"[..]))?;
                                self.snapshot_job = Some((pc, job));
                            }
                            match self.snapshot_job.as_mut().expect("copy job").1.poll()? {
                                ImageProcessState::Pending => {
                                    script.pc = pc;
                                    script.remaining += 1;
                                    return Ok(VmYield::BudgetExhausted);
                                }
                                ImageProcessState::Failed(e) => bail!("ExHibit layer copy: {e}"),
                                ImageProcessState::Ready(image) => image,
                            }
                        }
                    };
                    self.snapshot_job = None;
                    let level = level.unwrap_or(source_level);
                    let initial = if fade.is_some() { 0 } else { level };
                    self.panels.define_image(h, self.client, slot, origin, initial, size, image)?;
                    if let Some(ms) = fade {
                        self.animations.replace_billboard_fade(&self.panels, now, slot, level, ms, self.controls.skip)?;
                        if self.animations.waiting() {
                            return Ok(VmYield::WaitUntil(now.saturating_add(1)));
                        }
                    }
                    0
                }
                Action::SnapshotBillboard(snap) => {
                    use crysirror_core::image_processing::ImageProcessState;
                    if self.snapshot_job.as_ref().is_none_or(|(at, _)| *at != pc) && !snap.layers.is_empty() {
                        // createSnapList without -1: the listed layers alone.
                        let mut base = crysirror_core::image_processing::ImageInput::Solid { size: self.canvas, color: [0; 4] };
                        for slot in &snap.layers {
                            if let Some(layer) = self.panels.still_layer(*slot)? {
                                base = base.with_composite_layer(layer);
                            }
                        }
                        let job = h.image_metadata(self.client)?.begin_process(base, std::sync::Arc::from(&b"[]"[..]))?;
                        self.snapshot_job = Some((pc, job));
                    }
                    if self.snapshot_job.as_ref().is_none_or(|(at, _)| *at != pc) {
                        let job = h.begin_layer_prefix_image(self.client, self.canvas, [2, snap.below])?;
                        self.snapshot_job = Some((pc, job));
                    }
                    let image = match self.snapshot_job.as_mut().expect("snapshot job").1.poll()? {
                        ImageProcessState::Pending => {
                            script.pc = pc;
                            script.remaining += 1;
                            return Ok(VmYield::BudgetExhausted);
                        }
                        ImageProcessState::Failed(e) => bail!("ExHibit snapshot billboard: {e}"),
                        ImageProcessState::Ready(image) => image,
                    };
                    self.snapshot_job = None;
                    let size = image.size();
                    let initial = if snap.fade.is_some() { 0 } else { snap.level };
                    self.panels.define_image(h, self.client, snap.slot, snap.origin, initial, size, image)?;
                    if let Some(ms) = snap.fade {
                        self.animations.replace_billboard_fade(&self.panels, now, snap.slot, snap.level, ms, self.controls.skip)?;
                        if self.animations.waiting() {
                            return Ok(VmYield::WaitUntil(now.saturating_add(1)));
                        }
                    }
                    0
                }
                Action::V1SolidBillboard(solid) => {
                    let size = [
                        if solid.size[0] < 0 { self.canvas[0] } else { solid.size[0] as u32 },
                        if solid.size[1] < 0 { self.canvas[1] } else { solid.size[1] as u32 },
                    ];
                    let initial = if solid.fade.is_some() { 0 } else { solid.level };
                    if solid.transparent {
                        // A zero alpha plane: only children (items, text) show.
                        self.panels.define_group(h, self.client, solid.slot, solid.origin, size, initial)?;
                    } else {
                        self.panels.define_solid(h, self.client, solid.slot, solid.origin, size, solid.rgb, initial)?;
                    }
                    if let Some(ms) = solid.fade {
                        self.animations.replace_billboard_fade(&self.panels, now, solid.slot, solid.level, ms, self.controls.skip)?;
                        if self.animations.waiting() {
                            return Ok(VmYield::WaitUntil(now.saturating_add(1)));
                        }
                    }
                    0
                }
                Action::V1CgBillboard(draw) => {
                    self.begin_cg_billboard(h, draw)?;
                    return Ok(VmYield::BudgetExhausted);
                }
                Action::FadedSurface(surface, fade) => {
                    let slot = surface.slot;
                    ensure!(self.opening_dlt.as_ref().is_none_or(|delta| delta.slot() != slot),
                        "ExHibit billboard conflicts with opening delta layer");
                    self.panels
                        .define(h, self.client, surface)
                        .with_context(|| format!("ExHibit {}.rld+{pc:#x}", self.name))?;
                    if let Some((ms, level)) = fade {
                        self.animations.replace_billboard_fade(&self.panels, now, slot, level, ms, self.controls.skip)?;
                        if self.animations.waiting() {
                            return Ok(VmYield::WaitUntil(now.saturating_add(1)));
                        }
                    }
                    0
                }
                Action::Surface(surface) => {
                    ensure!(self.opening_dlt.as_ref().is_none_or(|delta| delta.slot() != surface.slot),
                        "ExHibit billboard conflicts with opening delta layer");
                    self.panels
                        .define(h, self.client, surface)
                        .with_context(|| format!("ExHibit {}.rld+{pc:#x}", self.name))?;
                    0
                }
                Action::PanelAnimationExpr(kind, raw) => {
                    let mut fields = Vec::new();
                    for f in raw.split(|b| *b == b',') {
                        let f = f.trim_ascii();
                        // Move programs ("2.-12345.…"), "*" and ";" lists are
                        // not expressions; only register forms are evaluated.
                        let verbatim = f.contains(&b'.') || f.contains(&b';') || f == b"*";
                        fields.push(if f.is_empty() || verbatim || branch::number(f).is_ok() {
                            f.to_vec()
                        } else {
                            registers::Expression::parse(f)?.eval(&self.registers)?.to_string().into_bytes()
                        });
                    }
                    let spec = panel_animation::Spec::parse_profile(kind, &fields.join(&b","[..]), true)?;
                    self.animations
                        .begin(spec, &self.panels, now, self.controls.skip)
                        .with_context(|| format!("ExHibit {}.rld+{pc:#x}", self.name))?;
                    if self.animations.waiting() {
                        return Ok(VmYield::WaitUntil(now.saturating_add(1)));
                    }
                    0
                }
                Action::PanelAnimation(spec) => {
                    self.animations
                        .begin(spec, &self.panels, now, self.controls.skip)
                        .with_context(|| format!("ExHibit {}.rld+{pc:#x}", self.name))?;
                    if self.animations.waiting() {
                        return Ok(VmYield::WaitUntil(now.saturating_add(1)));
                    }
                    0
                }
                Action::SnapPanelAnimation(kind, channel) => {
                    self.animations.snap(kind, channel, &mut self.panels, h, self.client)?;
                    0
                }
                Action::LeavePanelAnimation(kind, channel, wait) => {
                    self.animations.leave(kind, channel, wait);
                    if self.animations.waiting() {
                        return Ok(VmYield::WaitUntil(now.saturating_add(1)));
                    }
                    0
                }
                Action::ControlInput(layer, enable, complement) => {
                    self.panels.control_input(layer, enable, complement);
                    0
                }
                Action::V1Still(layers, keep) => {
                    use crysirror_core::image_processing::{ImageCompositeLayer, ImageCompositeMath, ImageInput, ImageProcessState};
                    let mut slots: Vec<u8> = layers.iter().filter_map(|&l| self.panels.resolve_slot(l)).collect();
                    slots.sort_unstable();
                    slots.dedup();
                    if self.v1_still_job.is_none() {
                        let (background, crop) = if self.abi == 3 {
                            // The 2011 background: the published view-sized frame
                            // of the live CG (already cropped), or black.
                            let view = [0, 0, self.canvas[0] as i32, self.canvas[1] as i32];
                            let input = match self.midori_background.live_asset() {
                                Some(path) => ImageInput::Resource(h.published_image_resource(self.client, &path)?
                                    .with_context(|| format!("missing ExHibit background image {path}"))?),
                                None => ImageInput::Solid { size: self.canvas, color: [0, 0, 0, 255] },
                            };
                            (input, view)
                        } else {
                            let id = self.draw_scene[0];
                            ensure!(id >= 0 && self.clip.is_none() && self.handycam.is_none(),
                                "unsupported ExHibit still over a solid or moving background");
                            let (asset, size) = scene_image(&self.scene_override, self.client, h, id)?;
                            let crop: [i32; 4] = if self.draw_scene[4] > 0 {
                                self.draw_scene[2..6].try_into()?
                            } else {
                                [0, 0, size[0] as i32, size[1] as i32]
                            };
                            (ImageInput::Asset { path: asset, size, fingerprint: None }, crop)
                        };
                        ensure!(crop[2..] == [self.canvas[0] as i32, self.canvas[1] as i32],
                            "unsupported ExHibit still over a scaled background");
                        let mut composite = vec![ImageCompositeLayer {
                            input: Box::new(background),
                            source: crop,
                            destination: [0, 0],
                            clip: None,
                            opacity: 255,
                            math: ImageCompositeMath::Copy,
                        }];
                        for &slot in &slots {
                            composite.extend(self.panels.still_layer(slot)?);
                        }
                        let input = ImageInput::Composite {
                            base: Box::new(ImageInput::Solid { size: self.canvas, color: [0, 0, 0, 255] }),
                            layers: composite,
                        };
                        self.v1_still_job = Some(h.image_metadata(self.client)?.begin_process(input, b"[]".to_vec().into())?);
                    }
                    let image = match self.v1_still_job.as_mut().expect("still job").poll()? {
                        ImageProcessState::Pending => {
                            script.pc = pc;
                            script.remaining += 1;
                            return Ok(VmYield::BudgetExhausted);
                        }
                        ImageProcessState::Failed(e) => bail!("ExHibit still: {e}"),
                        ImageProcessState::Ready(image) => image,
                    };
                    self.v1_still_job = None;
                    let upload = h.publish_image_resource(self.client, 0x4300_0000, image)?;
                    let path = upload.path.relative().to_owned();
                    let [w, height] = self.canvas;
                    h.submit_engine(self.client, 1, &serde_json::to_vec(&json!({"layers":[{"op":"put","layer":{
                        "id":1,"order":[0,0],"rect":[0,0,w,height],"paint":{"kind":"image","asset":path}}}]}))?)?;
                    if let Some(old) = self.v1_still.replace(path) {
                        h.release_image_resource(self.client, &old)?;
                    }
                    for slot in slots {
                        if keep {
                            self.panels.hide(h, self.client, slot)?;
                        } else {
                            // Every baked layer is freed now (one deferred
                            // removal would replace the previous one).
                            self.panels.remove(h, self.client, slot)?;
                        }
                    }
                    0
                }
                Action::Question(ask) => {
                    let def = if self.abi == 3 {
                        self.select_view_2011.question()?
                    } else {
                        self.question_def.clone().context("ExHibit question without a selection definition")?
                    };
                    self.question = Some(question::Question::begin(h, self.client, &def, ask, now)?);
                    return Ok(VmYield::BudgetExhausted);
                }
                Action::ControlInputRange(first, last, enable, complement) => {
                    self.panels.control_input_range(first, last, enable, complement);
                    0
                }
                Action::SettleV1Clip(..) => unreachable!("settle resolved before dispatch"),
                Action::V1EnterBlur(ms, snapshot, radius) => {
                    ensure!(snapshot || self.v1_blur.is_some(), "unsupported ExHibit re-blur without a blurred surface");
                    if self.v1_blur_job.is_none() {
                        let id = self.draw_scene[0];
                        ensure!(id >= 0 && self.clip.is_none() && self.handycam.is_none(),
                            "unsupported ExHibit blur of a solid or animated background");
                        let (asset, size) = scene_image(&self.scene_override, self.client, h, id)?;
                        let crop: [i32; 4] = if self.draw_scene[4] > 0 {
                            self.draw_scene[2..6].try_into()?
                        } else {
                            [0, 0, size[0] as i32, size[1] as i32]
                        };
                        ensure!(crop[2..] == [self.canvas[0] as i32, self.canvas[1] as i32],
                            "unsupported ExHibit blur of a scaled background");
                        let input = crysirror_core::image_processing::ImageInput::Composite {
                            base: Box::new(crysirror_core::image_processing::ImageInput::Solid { size: self.canvas, color: [0, 0, 0, 255] }),
                            layers: vec![crysirror_core::image_processing::ImageCompositeLayer {
                                input: Box::new(crysirror_core::image_processing::ImageInput::Asset { path: asset, size, fingerprint: None }),
                                source: crop,
                                destination: [0, 0],
                                clip: None,
                                opacity: 255,
                                math: crysirror_core::image_processing::ImageCompositeMath::Copy,
                            }],
                        };
                        let effects = if radius == 0 {
                            serde_json::json!([])
                        } else {
                            serde_json::json!([{"kind":"box_blur_clamped","spec":{"radii":[radius, radius],"passes":1}}])
                        };
                        self.v1_blur_job = Some(h.image_metadata(self.client)?.begin_process(input, serde_json::to_vec(&effects)?.into())?);
                    }
                    let image = match self.v1_blur_job.as_mut().expect("blur job").poll()? {
                        crysirror_core::image_processing::ImageProcessState::Pending => {
                            let script = self.script.as_mut().context("missing ExHibit blur script")?;
                            script.pc = pc;
                            script.remaining += 1;
                            return Ok(VmYield::BudgetExhausted);
                        }
                        crysirror_core::image_processing::ImageProcessState::Failed(e) => bail!("ExHibit blur: {e}"),
                        crysirror_core::image_processing::ImageProcessState::Ready(image) => image,
                    };
                    self.v1_blur_job = None;
                    let upload = h.publish_image_resource(self.client, 0x4200_0000, image)?;
                    let path = upload.path.relative().to_owned();
                    // tmInitDraw(channel, surface, 9, 16 steps, ms) runs
                    // asynchronously until leaveBlur waits for it.
                    let duration = self.controls.delay(u64::from(ms));
                    h.submit_engine(self.client, 1, &serde_json::to_vec(&clip::draw_commands(
                        serde_json::json!({"kind":"image","asset":path}), self.canvas, None, duration))?)?;
                    if let Some(old) = self.v1_blur.replace(path) {
                        h.release_image_resource(self.client, &old)?;
                    }
                    self.v1_blur_until = now.saturating_add(duration);
                    0
                }
                Action::MidoriBlur { ms, radius } => {
                    if self.v1_blur_job.is_none() {
                        let asset = self.midori_background.live_asset()
                            .context("unsupported ExHibit 2011 blur without a CG background")?;
                        let input = crysirror_core::image_processing::ImageInput::Resource(h.published_image_resource(self.client, &asset)?
                            .with_context(|| format!("missing ExHibit background image {asset}"))?);
                        let effects = if radius == 0 {
                            serde_json::json!([])
                        } else {
                            serde_json::json!([{"kind":"box_blur_clamped","spec":{"radii":[radius, radius],"passes":1}}])
                        };
                        self.v1_blur_job = Some(h.image_metadata(self.client)?.begin_process(input, serde_json::to_vec(&effects)?.into())?);
                    }
                    let image = match self.v1_blur_job.as_mut().expect("blur job").poll()? {
                        crysirror_core::image_processing::ImageProcessState::Pending => {
                            let script = self.script.as_mut().context("missing ExHibit blur script")?;
                            script.pc = pc;
                            script.remaining += 1;
                            return Ok(VmYield::BudgetExhausted);
                        }
                        crysirror_core::image_processing::ImageProcessState::Failed(e) => bail!("ExHibit blur: {e}"),
                        crysirror_core::image_processing::ImageProcessState::Ready(image) => image,
                    };
                    self.v1_blur_job = None;
                    let upload = h.publish_image_resource(self.client, 0x4200_0000, image)?;
                    let path = upload.path.relative().to_owned();
                    let duration = if self.controls.skipping() { 0 } else { u64::from(ms) };
                    let mut ops = Vec::new();
                    if duration > 0 {
                        ops.push(json!({"op":"transition","transition":{"effect":{"kind":"crossfade"},"duration_ms":duration,
                            "easing":{"progress":{"shape":{"kind":"steps","segments":16}}}}}));
                    }
                    ops.push(json!({"op":"put","layer":{"id":MIDORI_BLUR_LAYER,"order":[0,1],
                        "rect":[0,0,self.canvas[0],self.canvas[1]],"paint":{"kind":"image","asset":path}}}));
                    h.submit_engine(self.client, 1, &serde_json::to_vec(&json!({"layers":ops}))?)?;
                    if let Some(old) = self.v1_blur.replace(path) {
                        h.release_image_resource(self.client, &old)?;
                    }
                    self.v1_blur_until = now.saturating_add(duration);
                    0
                }
                Action::MidoriLeaveBlur(release) => {
                    // leaveBlur waits for the draw, then releases the surface.
                    if now < self.v1_blur_until {
                        let script = self.script.as_mut().context("missing ExHibit blur script")?;
                        script.pc = pc;
                        script.remaining += 1;
                        return Ok(VmYield::WaitUntil(self.v1_blur_until));
                    }
                    if release && self.v1_blur.is_some() {
                        h.submit_engine(self.client, 1, &serde_json::to_vec(&json!({"layers":[{"op":"remove","id":MIDORI_BLUR_LAYER}]}))?)?;
                        if let Some(old) = self.v1_blur.take() {
                            h.release_image_resource(self.client, &old)?;
                        }
                    }
                    0
                }
                Action::V1LeaveBlur => {
                    if now < self.v1_blur_until {
                        let script = self.script.as_mut().context("missing ExHibit blur script")?;
                        script.pc = pc;
                        script.remaining += 1;
                        return Ok(VmYield::WaitUntil(self.v1_blur_until));
                    }
                    0
                }
                Action::EnterBackup => {
                    let id = self.draw_scene[0];
                    self.backup = Some(if id >= 0 && self.draw_scene[4] > 0 {
                        self.draw_scene[2..6].try_into()?
                    } else if id >= 0 {
                        let size = scene_image(&self.scene_override, self.client, h, id)?.1;
                        [0, 0, size[0] as i32, size[1] as i32]
                    } else {
                        [0, 0, self.canvas[0] as i32, self.canvas[1] as i32]
                    });
                    0
                }
                Action::DefineV1View(op, raw) => {
                    if op == 0x28 {
                        self.v1_config_view = Some(raw);
                    } else {
                        self.v1_debug = Some(raw);
                    }
                    0
                }
                Action::ReleaseClip => {
                    // releaseClip (0x3a2d0): settle any magnification at its
                    // target at once, then drop the work-surface backup.
                    if let Some(clip) = self.clip.take() {
                        let target = clip.target();
                        let id = self.draw_scene[0];
                        let (asset, source) = scene_image(&self.scene_override, self.client, h, id)?;
                        let mut jump = clip::Clip::new(asset, source, clip.crop(), target, 0, 0)?;
                        jump.present(h, self.client, self.canvas)?;
                        self.draw_scene[2..6].copy_from_slice(&target);
                    }
                    self.magnify_target = None;
                    self.backup = None;
                    0
                }
                Action::ExpandFlags(records) => {
                    ensure!(self.inline_parent.is_none(), "unsupported nested ExHibit record expansion");
                    let inline = inline_script_flags(self.abi, script.resident, &records)?;
                    let parent = self.script.replace(inline).context("missing ExHibit script")?;
                    self.inline_parent = Some(parent);
                    return Ok(VmYield::BudgetExhausted);
                }
                Action::Expand(records) => {
                    ensure!(self.inline_parent.is_none(), "unsupported nested ExHibit record expansion");
                    let inline = inline_script(self.abi, script.resident, &records)?;
                    let parent = self.script.replace(inline).context("missing ExHibit script")?;
                    self.inline_parent = Some(parent);
                    return Ok(VmYield::BudgetExhausted);
                }
                Action::V1DrawZoom(f) => {
                    // drawZoom's own enterBackup supersedes an earlier one;
                    // the expansion maps its rectangle explicitly.
                    self.backup = None;
                    let records = self.draw_zoom_records(h, f)?;
                    let inline = inline_script(1, None, &records)?;
                    let parent = self.script.replace(inline).context("missing ExHibit script")?;
                    self.inline_parent = Some(parent);
                    return Ok(VmYield::BudgetExhausted);
                }
                Action::QueueOpeningDlt(_channel, ids) => {
                    // Only the channel the opening delta occupies is mapped.
                    let delta = self.opening_dlt.as_mut().context("unsupported ExHibit animation queue without a prepared delta")?;
                    for &id in &ids {
                        delta.append(id);
                    }
                    // prepareAnimation marks each clip seen, as 0x76 does.
                    if self.registers.configured() {
                        self.registers.change(Change::Experience(registers::Bank::Cg, ids))?;
                    }
                    0
                }
                Action::V1Raster(command) => {
                    match command {
                        v1_raster::Command::Init { channel, layer, period, band, amplitude } => {
                            // tmInitRaster replaces the channel; an unbound layer has no surface.
                            self.rasters[channel as usize] = self.panels.resolve_slot(layer)
                                .filter(|slot| self.panels.is_bound(*slot))
                                .map(|slot| v1_raster::Raster::new(slot, period, band, amplitude));
                        }
                        v1_raster::Command::Exec(channel) => {
                            if let Some(r) = &mut self.rasters[channel as usize] {
                                r.running = true;
                            }
                        }
                        v1_raster::Command::Change { channel, period, amplitude } => {
                            if let Some(r) = &mut self.rasters[channel as usize] {
                                r.change(period, amplitude);
                            }
                        }
                        v1_raster::Command::Exit { channel, destroy } => {
                            if let Some(r) = self.rasters[channel as usize].take() {
                                if destroy {
                                    self.retire_billboard(h, r.slot, 0)?;
                                }
                            }
                        }
                    }
                    0
                }
                Action::V1Parax(command) => {
                    ensure!(self.clip.is_none() && self.handycam.is_none(),
                        "unsupported ExHibit animation over a background effect");
                    match self.parax.command(command, self.draw_scene[0], self.canvas, pc, self.controls.skip)
                        .with_context(|| format!("ExHibit {}.rld+{pc:#x}", self.name))? {
                        v1_parax::Outcome::Done => 0,
                        v1_parax::Outcome::Wait => {
                            script.pc = pc;
                            script.remaining += 1;
                            return Ok(VmYield::WaitUntil(now.saturating_add(1)));
                        }
                    }
                }
                Action::V1WorkSurface(id, rect) => {
                    ensure!(self.clip.is_none() && self.handycam.is_none(),
                        "unsupported ExHibit work surface during a background effect");
                    self.draw_scene[0] = id;
                    self.draw_scene[2..6].copy_from_slice(&rect);
                    0
                }
                Action::LeaveCompletedClip => {
                    if let Some(target) = self.magnify_target {
                        ensure!(
                            self.clip.is_none() && self.draw_scene[2..6] == target,
                            "ExHibit {}.rld+{pc:#x}: unsupported replacement of active magnification",
                            self.name
                        );
                        self.magnify_target = None;
                        1
                    } else {
                        0
                    }
                }
                Action::RetireV1Clip(wait_for_end) => {
                    if wait_for_end && self.clip.is_some() {
                        // tmExitMagnify waits in mode 0 while the render clock
                        // continues to advance. Keep the native record pending.
                        script.pc = pc;
                        script.remaining += 1;
                        return Ok(VmYield::WaitUntil(now.saturating_add(1)));
                    }
                    if let Some(clip) = self.clip.take() {
                        self.clip_settled(clip.crop());
                    }
                    u64::from(self.magnify_target.take().is_some())
                }
                Action::DefineSelect2011(mode, bytes) => {
                    self.select_view_2011.install(mode, &bytes);
                    continue;
                }
                Action::DefineViews(view_definitions::Definition::Selection, _, bytes) if self.abi == 1 => {
                    // defSelect configures the question window (0x639c0).
                    self.question_def = Some(question::Definition::parse(&bytes)?);
                    self.view_definitions.install(view_definitions::Definition::Selection, false, &bytes, self.abi)?;
                    0
                }
                Action::DefineViews(kind, extended, bytes) => {
                    self.view_definitions
                        .install(kind, extended, &bytes, self.abi)?;
                    0
                }
                Action::PlaceLoadPage(position) => {
                    self.view_definitions.place_load_page(position);
                    0
                }
                Action::V1LoadScreen { result, at } => {
                    if self.view_definitions.load.is_none() {
                        // load() returns -1 without a load definition.
                        self.registers.set_normal(result, 0)?;
                        0
                    } else {
                        self.begin_v1_indices(h, Some((result, at)))?;
                        return Ok(VmYield::BudgetExhausted);
                    }
                }
                Action::V1Restart => {
                    self.begin_v1_indices(h, None)?;
                    return Ok(VmYield::BudgetExhausted);
                }
                Action::V1ExecLoad => {
                    if std::mem::take(&mut self.v1_load_request) {
                        // The LoadException unwinds liteExec: the call stack and
                        // any expansion are dropped and sreg 2 is reloaded.
                        let block = self.registers.read_normal(2)?;
                        self.registers.set_normal(3, block)?;
                        let native = self.registers.text(2)?.to_vec();
                        let stem = native.strip_prefix(br"rld\").and_then(|n| n.strip_suffix(b".rld"))
                            .context("ExHibit save names no RLD scenario")?;
                        let (name, path, _) = v1_services::entry_path(stem)?;
                        self.name = name;
                        self.v1_restore = Some((block, path));
                        self.inline_parent = None;
                        self.explain_inline = false;
                        self.v1_dialogue = None;
                        self.script = None;
                        return Ok(VmYield::BudgetExhausted);
                    }
                    0
                }
                Action::V1OpenUrl(url) => {
                    // system_dialog returns IDNO when dialog 4 is undefined.
                    let url = crysirror_resource::text_stream::decode_shift_jis(&url, 8192)?;
                    match self.v1_dialogs.iter().find(|d| d.id == 4) {
                        Some(dialog) => {
                            let dialogs = [v1_dialog::DialogV3::from_v1(dialog)];
                            let yes = dialogs[0].first_button().unwrap_or(-1);
                            self.script_views.last = None;
                            self.script_views.apply(h, self.client, &mut self.panels, &self.registers, false, &dialogs,
                                script_view::Command::UserDialog { id: 4, result: -1, at: [-12345, -12345] })?;
                            self.v1_load = Some(V1Load::Confirm(url, yes));
                            return Ok(VmYield::BudgetExhausted);
                        }
                        None => 0,
                    }
                }
                Action::LoadV1Entry(slot) => {
                    let bytes = &self.v1_entries.names()[slot];
                    let (name, asset_path, native_path) = v1_services::entry_path(bytes)?;
                    self.v1_resume = Some(v1_services::Resume {
                        next: script.start.remaining - script.remaining,
                        returns: std::mem::take(&mut script.returns),
                        block: script.block,
                        asset_path, native_path,
                    });
                    self.name = name;
                    self.script = None;
                    return Ok(VmYield::BudgetExhausted);
                }
                Action::DefineV1Dialog(dialog) => {
                    ensure!(self.v1_dialogs.len() < 65_536, "ExHibit dialog definition limit");
                    self.v1_dialogs.push(dialog);
                    0
                }
                Action::DefineV3Dialog(dialog) => {
                    ensure!(self.v3_dialogs.len() < 65_536, "ExHibit dialog definition limit");
                    self.v3_dialogs.push(dialog);
                    0
                }
                Action::PreCache(path, mib) => {
                    if let Some(path) = path {
                        let storage = h.storage(self.client)?;
                        self.v1_precache = Some(self.worker.spawn(move |cancel| {
                            cancel.check()?;
                            if let Ok(reader) = storage.open_read(&path) {
                                v1_precache::read(reader.as_ref(), mib, &cancel)?;
                            }
                            Ok(())
                        })?);
                        return Ok(VmYield::BudgetExhausted);
                    }
                    0
                }
                Action::EntryNameV1(entry) => {
                    self.v1_entries.set(entry);
                    0
                }
                Action::ExperienceGate(gate) => {
                    if let Some((slot, item)) = gate.disabled_item(&self.registers)? {
                        self.panels.disable(
                            h,
                            self.client,
                            &self.worker,
                            i32::from(slot),
                            i32::from(item),
                        )?;
                        if self.panels.pending() {
                            return Ok(VmYield::BudgetExhausted);
                        }
                    }
                    0
                }
                Action::DisableButtonIf(when, layer, item) => {
                    if !when.matches(&self.registers)? {
                        continue;
                    }
                    self.panels.disable(h, self.client, &self.worker, layer, item)?;
                    if self.panels.pending() {
                        return Ok(VmYield::BudgetExhausted);
                    }
                    0
                }
                Action::DisableButton(layer, item) => {
                    self.panels
                        .disable(h, self.client, &self.worker, layer, item)?;
                    if self.panels.pending() {
                        return Ok(VmYield::BudgetExhausted);
                    }
                    0
                }
                Action::SelectItem(button) if self.panels.pending() => {
                    // Each bind composes over the last published parent.
                    self.queued_actions.push_front(Action::SelectItem(button));
                    return Ok(VmYield::BudgetExhausted);
                }
                Action::SelectItem(button) => {
                    self.panels
                        .bind(h, self.client, &self.worker, button)
                        .with_context(|| format!("ExHibit {}.rld+{pc:#x}", self.name))?;
                    return Ok(VmYield::BudgetExhausted);
                }
                Action::SelectItemIf(when, button) => {
                    // Format 3 checks its condition before preparing the item.
                    if !when.matches(&self.registers)? {
                        continue;
                    }
                    self.panels
                        .bind(h, self.client, &self.worker, button)
                        .with_context(|| format!("ExHibit {}.rld+{pc:#x}", self.name))?;
                    return Ok(VmYield::BudgetExhausted);
                }
                Action::WaitForSelection2011 { group, regs, flags, timeout } => {
                    let mut selection = select_items::Selection::new(group, regs[0]);
                    selection.extended = Some((regs, flags, timeout, now));
                    self.selection = Some(selection);
                    return Ok(VmYield::WaitForInput);
                }
                Action::WaitForSelection(group, dest) => {
                    self.selection = Some(select_items::Selection::new(group, dest));
                    return Ok(VmYield::WaitForInput);
                }
                Action::RemoveItems(group, layer, first, last) => {
                    self.panels
                        .erase_items(h, self.client, group, Some(layer), first, last)?;
                    if self.panels.pending() {
                        return Ok(VmYield::BudgetExhausted);
                    }
                    0
                }
                Action::ExitSelection(group) => {
                    self.panels
                        .erase_items(h, self.client, i32::from(group), None, 0, 255)?;
                    if self.panels.pending() {
                        return Ok(VmYield::BudgetExhausted);
                    }
                    0
                }
                Action::RuleRemoveSurface { slot, ms, rule, flip, stretch, invert } => {
                    let Some(asset) = self.prepare_rule_image(h, &rule, flip, stretch)? else {
                        let script = self.script.as_mut().context("missing ExHibit mask script")?;
                        script.pc = pc;
                        script.remaining += 1;
                        return Ok(VmYield::BudgetExhausted);
                    };
                    let ms = if self.controls.skip { 0 } else { ms };
                    if ms > 0 {
                        // The wipe reveals what is beneath as the rule index
                        // passes 255·t/T, as the maskDraw byte rule.
                        h.submit_engine(self.client, 1, &serde_json::to_vec(&json!({"layers":[{"op":"transition","transition":{
                            "effect":{"kind":"byte_rule","asset":asset,"invert":invert,"soft":false,
                                "numerator":255,"denominator":ms,"step_ms":1},
                            "duration_ms":ms,"easing":"linear"}}]}))?)?;
                    }
                    self.retire_billboard(h, slot, 0)
                        .with_context(|| format!("ExHibit {}.rld+{pc:#x}", self.name))?;
                    u64::from(ms)
                }
                Action::RemoveSurface(slot, duration) => {
                    ensure!(self.opening_dlt.as_ref().is_none_or(|delta| delta.slot() != slot),
                        "ExHibit removal conflicts with opening delta layer");
                    self.retire_billboard(h, slot, duration)
                        .with_context(|| format!("ExHibit {}.rld+{pc:#x}", self.name))?;
                    if let Some(reason) = self.poll_cg_billboard(h)? {
                        return Ok(reason);
                    }
                    0
                }
                // fx fork
                Action::MidoriClip(enter) => match self.midori_clip(h, enter, pc, now)? {
                    midori_clip::Step::Next(ms) => ms,
                    midori_clip::Step::Again(y) => {
                        let script = self.script.as_mut().context("missing ExHibit clip script")?;
                        script.pc = pc;
                        script.remaining += 1;
                        return Ok(y);
                    }
                },
                Action::CreateClipper(create) => {
                    if !self.clippers.create(create, h, self.client, &self.worker, self.canvas)? {
                        let script = self.script.as_mut().context("missing ExHibit clipper script")?;
                        script.pc = pc;
                        script.remaining += 1;
                        return Ok(VmYield::BudgetExhausted);
                    }
                    0
                }
                Action::DestroyClipper(id) => {
                    self.clippers.destroy(id, h, self.client, self.canvas)?;
                    0
                }
                // fx fork end
                Action::Clip(_, _, _, true, _) if self.clip_leave == Some(pc) => {
                    if self.clip.is_some() {
                        script.pc = pc;
                        script.remaining += 1;
                        return Ok(VmYield::WaitUntil(now.saturating_add(1)));
                    }
                    self.clip_leave = None;
                    u64::from(self.magnify_target.take().is_some())
                }
                Action::Clip(target, duration, mode, leave, mirror) => {
                    let target = self.backup.map_or(target, |b| backup_rect(b, target, self.canvas));
                    let target = if mirror != 0 && self.draw_scene[0] >= 0 {
                        let (_, [cw, ch]) = scene_image(&self.scene_override, self.client, h, self.draw_scene[0])?;
                        let [x, y, w, height] = target;
                        [if mirror & 0x800 != 0 { cw as i32 - x - w } else { x },
                         if mirror & 0x400 != 0 { ch as i32 - y - height } else { y }, w, height]
                    } else {
                        target
                    };
                    if self.draw_scene[0] < 0 {
                        // A clip over the backup of a solid colour leaves the
                        // picture unchanged; only the native wait remains.
                        let duration = if leave { u64::from(duration) } else { 0 };
                        self.deadline = now.saturating_add(self.controls.delay(duration));
                        continue;
                    }
                    let id = self.draw_scene[0];
                    ensure!(
                        id >= 0 && self.movie.is_none(),
                        "unsupported ExHibit clip without a CG surface"
                    );
                    let (asset, source) = scene_image(&self.scene_override, self.client, h, id)?;
                    let from = if let Some(previous) = &self.clip {
                        previous.crop()
                    } else if self.draw_scene[4] > 0 {
                        self.draw_scene[2..6].try_into()?
                    } else {
                        [0, 0, source[0] as i32, source[1] as i32]
                    };
                    self.magnify_target = (duration != 0).then_some(target);
                    let mut clip = clip::Clip::new(asset, source, from, target, duration, mode)?;
                    if clip.present(h, self.client, self.canvas)? {
                        self.draw_scene[2..6].copy_from_slice(&clip.crop());
                        self.clip = None;
                    } else {
                        self.clip = Some(clip);
                    }
                    if leave {
                        // UxAdvSystem::clip (0x39760) waits for the magnify
                        // in leaveClip(0, 0, null) before the next record.
                        self.clip_leave = Some(pc);
                        script.pc = pc;
                        script.remaining += 1;
                        return Ok(VmYield::WaitUntil(now.saturating_add(1)));
                    }
                    0
                }
                Action::DefineMessageArea(area) => {
                    self.message_areas.define(area);
                    0
                }
                Action::DefineMidoriArea(definition) => {
                    self.midori_areas.begin(definition, h, self.client, &self.worker)?;
                    return Ok(VmYield::BudgetExhausted);
                }
                Action::SelectMidoriFrame(frame, enter) => {
                    let requested = frame.eval(&self.registers)?;
                    if self.midori_areas
                        .select_frame_with(h, self.client, &mut self.registers, self.controls.skip, requested, enter)
                        .with_context(|| format!("ExHibit {}.rld+{pc:#x}", self.name))? {
                        return Ok(VmYield::WaitUntil(now.saturating_add(1)));
                    }
                    0
                }
                Action::ChangeMidoriVisibility(visibility) => {
                    if self.midori_areas.change_visibility(
                        visibility, h, self.client, &self.registers, self.controls.skip
                    ).with_context(|| format!("ExHibit {}.rld+{pc:#x}", self.name))? {
                        return Ok(VmYield::WaitUntil(now.saturating_add(1)));
                    }
                    0
                }
                Action::DefineCharacter(definition) => {
                    ensure!(
                        self.name.eq_ignore_ascii_case("defChara"),
                        "unsupported ExHibit character redefinition outside defChara"
                    );
                    self.characters.define(definition)
                        .with_context(|| format!("ExHibit {}.rld+{pc:#x}", self.name))?;
                    0
                }
                Action::DefineBody(definition) => {
                    ensure!(
                        self.name.eq_ignore_ascii_case("defChara"),
                        "unsupported ExHibit body definition outside defChara"
                    );
                    self.characters.define_body(definition)
                        .with_context(|| format!("ExHibit {}.rld+{pc:#x}", self.name))?;
                    0
                }
                Action::DefineBody2011(definition) => {
                    ensure!(
                        self.name.eq_ignore_ascii_case("defChara"),
                        "unsupported ExHibit 2011 body definition outside defChara"
                    );
                    self.characters.define_body_2011(definition)
                        .with_context(|| format!("ExHibit {}.rld+{pc:#x}", self.name))?;
                    0
                }
                Action::DefineDebug(definition) => {
                    self.debug_definition = Some(definition);
                    0
                }
                Action::DefineMidoriControlParts(parts) => {
                    self.midori_control_defs.set_parts(parts);
                    0
                }
                Action::DefineMidoriShortcut(definition) => {
                    self.midori_shortcuts.define(definition);
                    0
                }
                Action::DefineMidoriControlPart(part) => {
                    self.midori_control_defs.set_part(part);
                    0
                }
                Action::DefineNotification(notification) => {
                    self.midori_control_defs.set_notification(notification);
                    0
                }
                Action::DefineNotifications(notifications) => {
                    for notification in notifications {
                        self.midori_control_defs.set_notification(notification);
                    }
                    0
                }
                Action::DefineV3Control(definition) => {
                    if let Some(part) = definition.toolbar_part()? {
                        self.local_controls.define_native(part)?;
                    }
                    self.midori_control_defs.set_control(*definition);
                    0
                }
                Action::BindMidoriControlSound(command) => {
                    self.midori_control_defs.sounds.apply(command);
                    0
                }
                Action::MidoriControlSounds(update) => {
                    self.midori_control_defs.update_sound(update, &self.registers)?;
                    0
                }
                Action::DefineMidoriMarker(definition) => {
                    self.midori_marker.begin(definition, h, self.client)?;
                    return Ok(VmYield::BudgetExhausted);
                }
                Action::MidoriEntryName(assignment) => {
                    self.midori_entries.set(assignment);
                    0
                }
                Action::DefineLocalControls(definition) => {
                    self.local_controls.define(definition)?;
                    0
                }
                Action::LocalControlScope(open) => {
                    let skip_on = self.registers.read(Value::System(10))? & 15 != 0;
                    // UxLocalCtrl::enter/leave(-1): sreg 19/20 in the 2011 and late residents.
                    let fade_ms = if self.local_controls.has_native() {
                        let ms = self.registers.read(Value::System(if open { 19 } else { 20 }))?;
                        ensure!((0..=600_000).contains(&ms), "invalid ExHibit local-control fade time");
                        Some(if self.controls.skip { 0 } else { ms as u64 })
                    } else {
                        None
                    };
                    self.local_controls.change_scope(open, self.controls.skip, self.controls.auto, skip_on,
                        fade_ms, h, self.client, &self.worker)
                        .with_context(|| format!("ExHibit {}.rld+{pc:#x}", self.name))?;
                    if self.local_controls.busy() { return Ok(VmYield::BudgetExhausted); }
                    0
                }
                Action::CloseV1MessageBackdrop(duration) => {
                    if self.message_backdrop.opened {
                        let id = self.selected_message_area.context("no selected ExHibit message area")?;
                        if duration != 0 {
                            self.animations.leave(panel_animation::Kind::Fade, 6, false);
                        }
                        self.message_areas.close(id, &mut self.message_backdrop, h, self.client,
                            if self.controls.skip { 0 } else { duration })?;
                        if self.message_backdrop.waiting() {
                            return Ok(VmYield::WaitUntil(now.saturating_add(1)));
                        }
                    }
                    0
                }
                Action::OpenMessageBackdrop => {
                    let id = self.selected_message_area.context("no selected ExHibit message area")?;
                    self.message_areas.open(
                        id, &mut self.message_backdrop, h, self.client, &self.registers,
                        self.controls.skip,
                    ).with_context(|| format!("ExHibit {}.rld+{pc:#x}", self.name))?;
                    if self.message_backdrop.waiting() {
                        return Ok(VmYield::WaitUntil(now.saturating_add(1)));
                    }
                    0
                }
                Action::MessageFrame(id) => {
                    if self.message_areas.has(id) || self.selected_message_area == Some(id) {
                        self.bind_v1_message_frame(id, h)?;
                        if self.message_backdrop.waiting() {
                            return Ok(VmYield::WaitUntil(now.saturating_add(1)));
                        }
                    } else {
                        let storage = h.storage(self.client)?;
                        let task = self.worker.spawn(move |cancel| {
                            cancel.check()?;
                            let path = script_path("def")?;
                            let reader = storage.open_read(&path)?;
                            let bytes = crysirror_resource::read_all(reader.as_ref(), 8 << 20)?;
                            cancel.check()?;
                            message_area::Catalog::from_v1_definition(bytes)
                        })?;
                        self.pending_message_area = Some((id, task));
                        return Ok(VmYield::BudgetExhausted);
                    }
                    0
                }
                Action::V1SceneFade(kind) => {
                    ensure!(
                        !self.controls.skip && !self.animations.live()
                            && (self.movie.is_none() || kind.flags & 0x400 != 0)
                            && self.billboard_fade.is_none() && self.opening_dlt.is_none(),
                        "unsupported ExHibit fade scene state at {}.rld+{pc:#x}",
                        self.name
                    );
                    ensure!(self.movie.is_none(), "unsupported ExHibit scene fade over a live movie");
                    if kind.resets_viewport() {
                        // Animation, handycam and clip exits (0x3e1d0 bit 9,
                        // tmAllExitHandycam, leaveClip(1, 0)).
                        if let Some(camera) = self.handycam.take() {
                            self.draw_scene[2..6].copy_from_slice(&camera.final_clip());
                        }
                        if let Some(clip) = self.clip.take() {
                            self.draw_scene[2..6].copy_from_slice(&clip.crop());
                        }
                        self.magnify_target = None;
                    }
                    if kind.environment() {
                        self.audio.issue(h, self.client, &self.registers, &self.worker, sound::Sound::StopEnvironment(kind.audio_ms() as i32))?;
                    }
                    if kind.loops() {
                        self.audio.issue(h, self.client, &self.registers, &self.worker, sound::Sound::StopLoop(kind.audio_ms() as i32))?;
                    }
                    if kind.fades_text() && !self.controls.skip {
                        if let Some(page) = self.message_backdrop.page {
                            self.animations.leave(panel_animation::Kind::Fade, 5, false);
                            self.v1_page_fade = Some(v1_printer_page::ClearFade::new(page, now, kind.duration as u32));
                        }
                    }
                    self.scene_fade = Some(scene_fade::SceneFade::begin(
                        h, self.client, self.canvas, &self.audio, kind,
                    )?);
                    return Ok(VmYield::WaitUntil(now.saturating_add(1)));
                }
                Action::Draw(id, ms, crop, retain_clip, transition, current_clip, filter) => {
                    // A filtered CG shows a processed copy (surfaceFilter on
                    // the loaded CG surface before cropping).
                    let filtered = if filter != 0 && id >= 0 {
                        if self.scene_filter_job.as_ref().is_none_or(|(at, _)| *at != pc) {
                            let asset = format!("res/g/ev/{:02}/{id:04}.gyu", id / 100);
                            let size = h.image_size(self.client, &asset)?;
                            let (effects, _) = clip::surface_filter(filter, size)?;
                            let input = crysirror_core::image_processing::ImageInput::Asset { path: asset, size, fingerprint: None };
                            let job = h.image_metadata(self.client)?.begin_process(input, serde_json::to_vec(&effects)?.into())?;
                            self.scene_filter_job = Some((pc, job));
                        }
                        let (_, job) = self.scene_filter_job.as_mut().expect("filter job");
                        match job.poll()? {
                            crysirror_core::image_processing::ImageProcessState::Pending => {
                                script.pc = pc;
                                script.remaining += 1;
                                return Ok(VmYield::BudgetExhausted);
                            }
                            crysirror_core::image_processing::ImageProcessState::Failed(e) => bail!("ExHibit draw filter: {e}"),
                            crysirror_core::image_processing::ImageProcessState::Ready(image) => {
                                self.scene_filter_job = None;
                                let size = image.size();
                                let upload = h.publish_image_resource(self.client, 0x4400_0000, image)?;
                                Some((upload.path.relative().to_owned(), size))
                            }
                        }
                    } else {
                        None
                    };
                    if let Some((_, old, _)) = self.scene_override.take()
                        && filtered.as_ref().is_none_or(|(path, _)| *path != old)
                    {
                        h.release_image_resource(self.client, &old)?;
                    }
                    let crop = match &filtered {
                        Some((path, size)) => {
                            self.scene_override = Some((id, path.clone(), *size));
                            let original = [size[1], size[0]];
                            clip::turned_crop(filter, crop, if filter & 0x30 != 0 { original } else { *size })
                        }
                        None => crop,
                    };
                    if !retain_clip {
                        self.backup = None;
                    }
                    if let Some(mask) = transition.rule_mask().filter(|m| !self.v1_masks.contains_key(m)) {
                        if !self.prepare_v1_mask(h, mask)? {
                            let script = self.script.as_mut().context("missing ExHibit mask script")?;
                            script.pc = pc;
                            script.remaining += 1;
                            return Ok(VmYield::BudgetExhausted);
                        }
                    }
                    let crop = if current_clip && self.draw_scene[4] > 0 {
                        self.draw_scene[2..6].try_into()?
                    } else {
                        crop
                    };
                    let opening = clip::is_opening_draw(
                        self.abi, &self.name, pc, id, ms, crop, retain_clip,
                    );
                    if opening {
                        ensure!(
                            self.clip.is_none() && self.magnify_target.is_none()
                                && self.opening_dlt.is_none() && self.movie.is_none()
                                && !self.controls.skip,
                            "unsupported ExHibit opening CG state"
                        );
                    }
                    let mut clip_flag = self.draw_scene[1] & 0x10000;
                    let duration = self.controls.delay(ms);
                    let (paint, uv) = if id < 0 {
                        ensure!(self.clip.is_none() && self.magnify_target.is_none(),
                            "unsupported ExHibit solid draw while magnification owns the background");
                        (clip::solid_paint(id), None)
                    } else {
                        let asset = match &filtered {
                            Some((path, _)) => path.clone(),
                            None => format!("res/g/ev/{:02}/{id:04}.gyu", id / 100),
                        };
                        if v1_scaled_draw::supports(crop, self.canvas) {
                            ensure!(filtered.is_none(), "unsupported ExHibit filtered scaled draw");
                            let work = self.begin_v1_scaled_draw(h, id, &asset, crop, retain_clip, duration, transition);
                            let script = self.script.as_mut().context("missing ExHibit scaled draw script")?;
                            script.pc = pc;
                            script.remaining += 1;
                            work.with_context(|| format!("ExHibit {}.rld+{pc:#x}", self.name))?;
                            return Ok(VmYield::BudgetExhausted);
                        }
                        let uv = if crop[2] > 0 {
                            let source = match &filtered {
                                Some((_, size)) => *size,
                                None => h.image_size(self.client, &asset)?,
                            };
                            clip_flag = if retain_clip && source != [16, 16] { 0x10000 } else { 0 };
                            Some(clip::draw_uv(crop, source, self.canvas, opening)?)
                        } else {
                            None
                        };
                        (json!({"kind":"image","asset":asset}), uv)
                    };
                    h.submit_engine(
                        self.client,
                        1,
                        &serde_json::to_vec(&clip::draw_commands_with(paint, self.canvas, uv, duration, transition,
                            transition.rule_mask().and_then(|m| self.v1_masks.get(&m)).map(String::as_str)))?,
                    )?;
                    self.release_v1_scaled_image(h)?;
                    self.store_v1_draw(id, crop, clip_flag)?;
                    duration
                }
                Action::Wait(ms) => self.controls.delay(ms),
                Action::PrepareOpeningDlt(placement) => {
                    ensure!(self.opening_dlt.is_none() && !self.panels.is_bound(placement.slot),
                        "unsupported ExHibit replacement of a live delta or bound layer");
                    self.opening_dlt = Some(opening_dlt::OpeningDlt::prepare(h, self.client, placement)?);
                    return Ok(VmYield::BudgetExhausted);
                }
                Action::StartOpeningDlt(level, duration) => {
                    ensure!(!self.controls.skip, "unsupported ExHibit skip during delta fade");
                    self.opening_dlt.as_mut().context("missing ExHibit delta")?
                        .start(h, self.client, level, duration)?;
                    return Ok(VmYield::BudgetExhausted);
                }
                // anim fork: initAnimation + execAnimation (2011 0x67140/0x519a0).
                Action::Animation(enter) => {
                    if self.animation.enter != Some(pc) {
                        // tmInitDelta deletes the channel's previous delta; its
                        // last image stays on the layer.
                        if let Some(old) = self.opening_dlt.take()
                            && let Some((slot, origin, size, level, path)) = old.into_layer()
                        {
                            self.panels.adopt_published(slot, origin, size, level, path);
                        }
                        // An existing layer keeps its position and receives the frames.
                        let origin = match self.panels.rect(enter.slot) {
                            Some((origin, _)) => {
                                // Release the binding now: a deferred removal
                                // would delete the layer the delta takes over.
                                self.panels.remove(h, self.client, enter.slot)?;
                                origin
                            }
                            None => enter.origin,
                        };
                        let placement = opening_dlt::Placement { id: enter.cg(), slot: enter.slot, origin };
                        self.opening_dlt = Some(opening_dlt::OpeningDlt::prepare_asset(h, self.client, placement, enter.asset())?);
                        self.animation = midori_animation::State { enter: Some(pc), proxy: Some(enter.proxy.clone()) };
                    }
                    let delta = self.opening_dlt.as_mut().context("missing ExHibit animation delta")?;
                    if delta.preparing() {
                        let script = self.script.as_mut().context("missing ExHibit script")?;
                        script.pc = pc;
                        script.remaining += 1;
                        return Ok(VmYield::WaitUntil(now.saturating_add(1)));
                    }
                    self.animation.enter = None;
                    delta.start(h, self.client, enter.level, self.controls.delay(u64::from(enter.ms)) as u32)?;
                    0
                }
                Action::TempHideFrame { flags, ms } => {
                    // Bit 0: skipCancel/autoCancel, resumed on leave.
                    if flags & 1 != 0 {
                        self.temp_hide_resume = (self.controls.skip, self.controls.auto);
                        self.controls.skip = false;
                        self.controls.auto = false;
                    }
                    // Bit 1: clearEx(1, 0) after hiding.
                    let waiting = self.midori_areas.temp_hide(h, self.client, ms, self.controls.skip)?;
                    if flags & 2 != 0 {
                        self.midori_areas.clear_text(h, self.client)?;
                    }
                    if waiting {
                        return Ok(VmYield::WaitUntil(now.saturating_add(1)));
                    }
                    0
                }
                Action::FaceUp(face) => {
                    if let Some(mask) = face.rule
                        && !self.v1_masks.contains_key(&mask)
                        && !self.prepare_v1_mask(h, mask)?
                    {
                        let script = self.script.as_mut().context("missing ExHibit mask script")?;
                        script.pc = pc;
                        script.remaining += 1;
                        return Ok(VmYield::BudgetExhausted);
                    }
                    let ms = if self.controls.skip { 0 } else { face.ms };
                    let rule = face.rule.filter(|_| ms > 0);
                    if let Some(mask) = rule {
                        // tmInitAlphaTransition reveals the new layer through the rule.
                        h.submit_engine(self.client, 1, &serde_json::to_vec(&json!({"layers":[{"op":"transition","transition":{
                            "effect":{"kind":"byte_rule","asset":self.v1_masks[&mask],"invert":false,"soft":false,
                                "numerator":255,"denominator":ms,"step_ms":1},
                            "duration_ms":ms,"easing":"linear"}}]}))?)?;
                    }
                    let start = if rule.is_none() && ms > 0 { 0 } else { face.level };
                    let size = [0, 1].map(|i| u32::try_from(face.size[i]).ok().filter(|v| *v > 0).unwrap_or(self.canvas[i]));
                    match face.paint {
                        face_up::Paint::Image(asset) => self.panels.define(h, self.client,
                            surfaces::Surface { slot: face.slot, asset, origin: face.origin, level: start })?,
                        face_up::Paint::Solid(rgb) => self.panels.define_solid(h, self.client, face.slot, face.origin, size, rgb, start)?,
                    }
                    if face.clear_characters {
                        self.portraits.clear_all(h, self.client, &mut self.panels)?;
                    }
                    if rule.is_none() && ms > 0 {
                        self.animations.replace_billboard_fade(&self.panels, now, face.slot, face.level, ms, self.controls.skip)?;
                        if self.animations.waiting() {
                            return Ok(VmYield::WaitUntil(now.saturating_add(1)));
                        }
                    }
                    rule.map_or(0, |_| u64::from(ms))
                }
                Action::TempShowFrame(ms) => {
                    let waiting = self.midori_areas.temp_show(h, self.client, ms, self.controls.skip)?;
                    let (skip, auto) = std::mem::take(&mut self.temp_hide_resume);
                    self.controls.skip |= skip;
                    self.controls.auto |= auto;
                    if waiting {
                        return Ok(VmYield::WaitUntil(now.saturating_add(1)));
                    }
                    0
                }
                Action::StopOpeningDlt(_channel, duration, wait) => {
                    // exitAnimation (0x3c900): with `wait` the current pass
                    // ends first; -1 keeps the last image on its layer, 0
                    // hides it and a positive time fades channel 8, waiting.
                    if let Some(delta) = &mut self.opening_dlt {
                        let first = self.dlt_leave != Some(pc);
                        if first && wait {
                            delta.end_loop();
                        }
                        if wait && !delta.pass_finished() {
                            self.dlt_leave = Some(pc);
                            script.pc = pc;
                            script.remaining += 1;
                            return Ok(VmYield::WaitUntil(now.saturating_add(1)));
                        }
                        if duration == -1 {
                            let delta = self.opening_dlt.take().expect("delta");
                            if let Some((slot, origin, size, level, path)) = delta.into_layer() {
                                self.panels.adopt_published(slot, origin, size, level, path);
                                // TmAsyncDelta::drawProxy after a waited exit.
                                match self.animation.proxy.take().filter(|_| wait) {
                                    Some(midori_animation::Proxy::Solid(rgb)) => {
                                        self.panels.define_solid(h, self.client, slot, origin, size, rgb, level)?;
                                    }
                                    Some(midori_animation::Proxy::Image(asset)) => {
                                        self.panels.define(h, self.client, surfaces::Surface { slot, asset, origin, level })?;
                                    }
                                    _ => {}
                                }
                            }
                            self.dlt_leave = None;
                            continue;
                        }
                        ensure!(duration >= 0, "invalid ExHibit delta exit time");
                        if self.dlt_leave != Some(-(pc as isize) as usize) {
                            delta.stop(now, if self.controls.skip { 0 } else { duration as u32 })?;
                        }
                        self.dlt_leave = Some(-(pc as isize) as usize);
                        script.pc = pc;
                        script.remaining += 1;
                        return Ok(VmYield::WaitUntil(now.saturating_add(1)));
                    }
                    if self.dlt_leave.is_some() {
                        self.dlt_leave = None;
                        continue;
                    }
                    // exitAnimation returns immediately when the native channel has no object.
                    0
                }
                Action::Movie(movie) => {
                    self.movie = Some(movie::Playing::start(self.client, h, self.canvas, movie, &mut self.registers, &mut self.audio, &self.worker)?);
                    if self.audio.preparation_pending() {
                        return Ok(VmYield::BudgetExhausted);
                    }
                    0
                }
                Action::PlayVideo(video) => {
                    self.movie = Some(movie::Playing::start(self.client, h, self.canvas, video, &mut self.registers, &mut self.audio, &self.worker)?);
                    self.leaving = Some((true, -1));
                    return Ok(VmYield::BudgetExhausted);
                }
                Action::V1GalleryEvents(characters, items) => {
                    if self.v1_gallery.as_ref().is_none_or(|v| v.pc != pc) {
                        self.v1_gallery = Some(if characters {
                            v1_gallery::Viewer::characters(pc, items)
                        } else {
                            v1_gallery::Viewer::new(pc, items)
                        });
                        self.pending_input = InputFrame::default();
                    }
                    let image = if self.v1_gallery.as_ref().is_some_and(|v| v.phase == v1_gallery::Phase::Drawn) {
                        let id = self.draw_scene[0];
                        ensure!(id >= 0, "unsupported ExHibit gallery solid background");
                        Some(scene_image(&self.scene_override, self.client, h, id)?.1)
                    } else {
                        None
                    };
                    let input = std::mem::take(&mut self.pending_input);
                    loop {
                        let viewer = self.v1_gallery.as_mut().expect("gallery viewer");
                        let step = viewer.step(now, input, self.canvas, image, self.clip.is_none());
                        match step {
                            v1_gallery::Step::Finished => {
                                self.v1_gallery = None;
                                break;
                            }
                            v1_gallery::Step::Settle => {
                                if let Some(clip) = self.clip.take() {
                                    self.draw_scene[2..6].copy_from_slice(&clip.crop());
                                }
                                let crop: [i32; 4] = self.draw_scene[2..6].try_into()?;
                                self.v1_gallery.as_mut().expect("gallery viewer").settled_at(crop);
                                continue;
                            }
                            _ => {}
                        }
                        let script = self.script.as_mut().context("missing ExHibit gallery script")?;
                        script.pc = pc;
                        script.remaining += 1;
                        match step {
                            v1_gallery::Step::Run(records) => {
                                let inline = inline_script(1, None, &records)?;
                                let parent = self.script.replace(inline).context("missing ExHibit script")?;
                                self.inline_parent = Some(parent);
                                return Ok(VmYield::BudgetExhausted);
                            }
                            v1_gallery::Step::Dim(level) => {
                                if let Some(clip) = self.clip.take() {
                                    self.draw_scene[2..6].copy_from_slice(&clip.crop());
                                }
                                if level == 0 {
                                    // releaseClip ends each CG's view.
                                    self.magnify_target = None;
                                }
                                // tmFade(400, 4, level): an unbound layer 4 has
                                // nothing to show.
                                if self.panels.is_bound(4) {
                                    let ms = if self.controls.skip { 0 } else { 400 };
                                    self.animations.leave(panel_animation::Kind::Fade, 0, false);
                                    self.animations.begin(panel_animation::Spec::single(
                                        panel_animation::Kind::Fade, 0, 4, [i32::from(level), 0], ms, 0),
                                        &self.panels, now, self.controls.skip)?;
                                }
                                return Ok(VmYield::WaitUntil(now.saturating_add(1)));
                            }
                            v1_gallery::Step::Clip(target, ms) => {
                                let id = self.draw_scene[0];
                                let (asset, source) = scene_image(&self.scene_override, self.client, h, id)?;
                                let from: [i32; 4] = self.draw_scene[2..6].try_into()?;
                                let mut clip = clip::Clip::new(asset, source, from, target, ms, 0)?;
                                if clip.present(h, self.client, self.canvas)? {
                                    self.draw_scene[2..6].copy_from_slice(&clip.crop());
                                } else {
                                    self.clip = Some(clip);
                                }
                                return Ok(VmYield::WaitUntil(now.saturating_add(1)));
                            }
                            _ => return Ok(VmYield::WaitUntil(now.saturating_add(16))),
                        }
                    }
                    0
                }
                Action::PasteImage(paste) => {
                    if !paste.when.matches(&self.registers)? {
                        continue;
                    }
                    if self.panels.pending() {
                        script.pc = pc;
                        script.remaining += 1;
                        return Ok(VmYield::BudgetExhausted);
                    }
                    let layer = paste.layer.eval(&self.registers)?;
                    let late = script.resident.is_some_and(|r| r.late());
                    let slot = u8::try_from(if late { view_definitions::layer_late(layer)? } else { view_definitions::layer2011(layer)? })?;
                    let pos = [paste.x.eval(&self.registers)?, paste.y.eval(&self.registers)?];
                    let size = [paste.w.eval(&self.registers)?, paste.h.eval(&self.registers)?];
                    self.panels.paste(h, self.client, slot, &paste.path, pos, size, paste.alpha)?;
                    return Ok(VmYield::BudgetExhausted);
                }
                Action::DrawLayer(draw) => {
                    if self.panels.pending() {
                        script.pc = pc;
                        script.remaining += 1;
                        return Ok(VmYield::BudgetExhausted);
                    }
                    let late = script.resident.is_some_and(|r| r.late());
                    let alias = |lid: i32| -> Result<u8> {
                        Ok(u8::try_from(if late { view_definitions::layer_late(lid)? } else { view_definitions::layer2011(lid)? })?)
                    };
                    let dst = alias(draw.layer)?;
                    let Some((_, dst_size)) = self.panels.surface_input(h, self.client, dst)? else { continue };
                    let (input, size) = match draw.source {
                        system_screens::LayerSource::Layer(lid) => {
                            let Some(source) = self.panels.surface_input(h, self.client, alias(lid)?)? else { continue };
                            source
                        }
                        system_screens::LayerSource::Cg(id) => {
                            let path = format!("res/g/ev/{:02}/{id:04}.gyu", id / 100);
                            let size = h.image_size(self.client, &path)?;
                            (crysirror_core::image_processing::ImageInput::Asset { path, size, fingerprint: None }, size)
                        }
                        system_screens::LayerSource::Fill(value) => {
                            let size = [
                                if draw.to[2] > 0 { draw.to[2] as u32 } else { dst_size[0] },
                                if draw.to[3] > 0 { draw.to[3] as u32 } else { dst_size[1] },
                            ];
                            let [b, g, r, _] = value.to_le_bytes();
                            let color = if draw.planes == 2 { [0, 0, 0, value as u8] } else { [r, g, b, 255] };
                            (crysirror_core::image_processing::ImageInput::Solid { size, color }, size)
                        }
                    };
                    let [sx, sy, sw, sh] = draw.from;
                    let from = [sx, sy, if sw > 0 { sw } else { size[0] as i32 - sx }, if sh > 0 { sh } else { size[1] as i32 - sy }];
                    let [dx, dy, dw, dh] = draw.to;
                    let to = [if dw > 0 { dw } else { from[2] }, if dh > 0 { dh } else { from[3] }];
                    ensure!(to == [from[2], from[3]], "unsupported ExHibit stretched layer draw");
                    use crysirror_core::image_processing::ImageCompositeMath as M;
                    let math = match draw.planes {
                        1 => M::CopyRgb,
                        2 => M::CopyAlpha,
                        _ => M::Copy,
                    };
                    self.panels.compose(h, self.client, dst, input, from, [dx, dy], math)?;
                    return Ok(VmYield::BudgetExhausted);
                }
                // Each say draws its own page here, so the break that would
                // join the next say on this page has no pixels.
                Action::RetMessage(_) => 0,
                Action::MidoriChart(mode, arg) => {
                    if self.chart.as_ref().is_none_or(|c| c.pc != pc) {
                        self.chart = Some(midori_chart::Chart::new(pc, mode, arg)?);
                        self.chart_paused = false;
                        self.last_pick = None;
                    }
                    let after = script.pc;
                    script.pc = pc;
                    script.remaining += 1;
                    let mut records = Vec::new();
                    if self.chart_paused {
                        let input = std::mem::take(&mut self.pending_input);
                        if input.buttons_pressed == 0 {
                            return Ok(VmYield::WaitUntil(now.saturating_add(16)));
                        }
                        self.chart_paused = false;
                        records.extend(self.chart.as_ref().and_then(midori_chart::Chart::leave_preview));
                    }
                    if records.is_empty() {
                        let picked = self.last_pick.take().unwrap_or(-1);
                        let chart = self.chart.as_mut().expect("Midori chart");
                        match chart.step(&self.registers, picked)? {
                            midori_chart::Step::Finished => {
                                self.chart = None;
                                script.remaining -= 1;
                                script.pc = after;
                                continue;
                            }
                            midori_chart::Step::Run(r) => records = r,
                            midori_chart::Step::Store(reg, value) => {
                                self.registers.set_normal(reg, value)?;
                                return Ok(VmYield::BudgetExhausted);
                            }
                            midori_chart::Step::Disable(list) => {
                                for (lid, id) in list {
                                    self.queued_actions.push_back(Action::DisableButton(view_definitions::layer2011(lid)?, id));
                                }
                                return Ok(VmYield::BudgetExhausted);
                            }
                            midori_chart::Step::Select { flags } => {
                                let mut selection = select_items::Selection::new(0, -1);
                                selection.extended = Some(([-1; 5], flags, None, now));
                                self.selection = Some(selection);
                                return Ok(VmYield::WaitForInput);
                            }
                            midori_chart::Step::Pause => {
                                self.chart_paused = true;
                                self.pending_input = InputFrame::default();
                                return Ok(VmYield::WaitUntil(now.saturating_add(16)));
                            }
                        }
                    }
                    let inline = inline_script_flags(3, script.resident, &records)?;
                    let parent = self.script.replace(inline).context("missing ExHibit script")?;
                    self.inline_parent = Some(parent);
                    return Ok(VmYield::BudgetExhausted);
                }
                Action::Blink(entries) => {
                    for b in entries {
                        if let Some(slot) = self.panels.resolve_slot(b.lid).filter(|s| self.panels.is_bound(*s)) {
                            self.blinks.retain(|(s, ..)| *s != slot);
                            self.blinks.push((slot, now, b));
                        }
                    }
                    0
                }
                Action::LayerFilter(filters) => {
                    let mut ops = Vec::new();
                    for f in filters {
                        let ids: Vec<u32> = match f.lid {
                            -1 => vec![1],
                            lid @ 2000..=2007 => self.midori_actor_slots.engine_layers((lid - 2000) as usize),
                            lid => self.panels.resolve_slot(lid).map(|s| 256 + u32::from(s)).into_iter().collect(),
                        };
                        for id in ids {
                            ops.push(json!({"op":"set_filter","id":id,"filter":f.filter()}));
                        }
                    }
                    if !ops.is_empty() {
                        h.submit_engine(self.client, 1, &serde_json::to_vec(&json!({"layers":ops}))?)?;
                    }
                    0
                }
                Action::ZoomSnap(z) => {
                    use crysirror_core::image_processing::ImageProcessState;
                    let slot = self.panels.resolve_slot(z.lid).context("unsupported ExHibit zoom snap layer")?;
                    if self.snapshot_job.as_ref().is_none_or(|(at, _)| *at != pc) {
                        let job = h.begin_layer_prefix_image(self.client, self.canvas, [2, i32::from(slot)])?;
                        self.snapshot_job = Some((pc, job));
                    }
                    let image = match self.snapshot_job.as_mut().expect("snapshot job").1.poll()? {
                        ImageProcessState::Pending => {
                            script.pc = pc;
                            script.remaining += 1;
                            return Ok(VmYield::BudgetExhausted);
                        }
                        ImageProcessState::Failed(e) => bail!("ExHibit zoom snap: {e}"),
                        ImageProcessState::Ready(image) => image,
                    };
                    self.snapshot_job = None;
                    let size = image.size();
                    let fade = z.fade >= 0 && !self.panels.is_bound(slot);
                    self.panels.define_image(h, self.client, slot, [0, 0], if fade { 0 } else { 16 }, size, image)?;
                    let [w, height] = self.canvas.map(|v| v as f32);
                    let filter = json!({"distortion":{"kind":"radial_blur",
                        "center":[z.center[0] as f32 / w, z.center[1] as f32 / height],
                        "power":z.spread as f32,"coeff":1.0}});
                    h.submit_engine(self.client, 1, &serde_json::to_vec(&json!({"layers":[
                        {"op":"set_filter","id":256 + u32::from(slot),"filter":filter}]}))?)?;
                    if fade {
                        self.animations.replace_billboard_fade(&self.panels, now, slot, 16, z.fade as u32, self.controls.skip)?;
                    }
                    0
                }
                Action::Manpu(manpu) => {
                    // The character layer must exist (cmdLid2lid <= 0xe9).
                    let Some(slot) = self.panels.resolve_slot(manpu.layer).filter(|s| self.panels.is_bound(*s)) else { continue };
                    let [x, y] = self.panels.values(slot, panel_animation::Kind::Move)?;
                    let enter = midori_animation::Enter {
                        channel: 0,
                        source: midori_animation::Source::Path(manpu.path),
                        slot: MANPU_SLOT,
                        level: manpu.level,
                        ms: 0,
                        origin: [x + manpu.offset[0], y + manpu.offset[1]],
                        proxy: midori_animation::Proxy::None,
                        exit: None,
                    };
                    self.queued_actions.push_front(Action::Animation(enter));
                    0
                }
                Action::Focus(focus) => {
                    let entered = self.portraits.entered();
                    let block = |cid: i32, body: i32| -> Option<i32> {
                        let def = self.characters.body_2011(u8::try_from(cid).ok()?, u8::try_from(body).ok()?)?;
                        Some(def.block())
                    };
                    let focus_block = match &focus {
                        scene_effects::Focus::Character { cid, .. } => {
                            entered.iter().find(|(c, ..)| c == cid).and_then(|(c, b, _)| block(*c, *b))
                        }
                        scene_effects::Focus::Blocks { .. } => None,
                    };
                    let (blocks, background) = focus.strengths(focus_block);
                    let mut ops = Vec::new();
                    for (cid, body, slot) in entered {
                        let Some(k) = block(cid, body).and_then(|b| usize::try_from(b).ok()).and_then(|b| blocks.get(b).copied().flatten()) else { continue };
                        let Some((_, [w, height])) = self.panels.rect(slot) else { continue };
                        // The layer blur (sub_102464E0) as the shared nine-tap filter.
                        let filter = (k > 0).then(|| json!({"distortion":{"kind":"nine_tap",
                            "offset":[k as f32 / w.max(1) as f32, k as f32 / height.max(1) as f32],
                            "center_weight":1.0 / 9.0,"neighbor_weight":1.0 / 9.0}}));
                        ops.push(json!({"op":"set_filter","id":256 + u32::from(slot),"filter":filter}));
                    }
                    if !ops.is_empty() {
                        h.submit_engine(self.client, 1, &serde_json::to_vec(&json!({"layers":ops}))?)?;
                    }
                    if let Some(k) = background
                        && self.midori_background.live_asset().is_some()
                    {
                        self.queued_actions.push_front(Action::MidoriBlur { ms: 0, radius: k.clamp(0, 8) as u32 });
                    }
                    0
                }
                Action::OpenFrame { frame, ms } => {
                    if self.midori_areas.depth() == 0 {
                        script.pc = pc;
                        script.remaining += 1;
                        if frame >= 0 {
                            let style = self.registers.read(Value::System(14))?;
                            self.registers.set_system(14, (style & !0xff) | (frame & 0xff))?;
                        }
                        let visibility = midori_message::Visibility::parse(1, ms.max(0))?;
                        if self.midori_areas.change_visibility(visibility, h, self.client, &self.registers, self.controls.skip)? {
                            return Ok(VmYield::WaitUntil(now.saturating_add(1)));
                        }
                        return Ok(VmYield::BudgetExhausted);
                    }
                    if self.local_controls.has_native() && self.local_controls.hidden() {
                        script.pc = pc;
                        script.remaining += 1;
                        let skip_on = self.registers.read(Value::System(10))? & 15 != 0;
                        let fade = if self.controls.skip { 0 } else { ms.max(0) as u64 };
                        self.local_controls.change_scope(true, self.controls.skip, self.controls.auto, skip_on,
                            Some(fade), h, self.client, &self.worker)?;
                        return Ok(VmYield::BudgetExhausted);
                    }
                    0
                }
                Action::ScreenAction(command) => {
                    if let Some(y) = self.screen_action(h, pc, command)? {
                        return Ok(y);
                    }
                    0
                }
                Action::CgMode(command) => {
                    if let Some(y) = self.cg_mode(h, pc, now, command)? {
                        return Ok(y);
                    }
                    0
                }
                Action::V1GalleryMovies(movies) => {
                    self.v1_gallery_movies = Some(movies);
                    if self.next_gallery_movie(h)? {
                        return Ok(VmYield::BudgetExhausted);
                    }
                    0
                }
                Action::PrepareV1Effect(slot, id) => {
                    self.audio.prepare_v1_effect(h, self.client, slot, id)?;
                    return Ok(VmYield::BudgetExhausted);
                }
                Action::LeaveMovie(wait, fade) => {
                    self.leaving = Some((wait, fade));
                    return Ok(VmYield::BudgetExhausted);
                }
                Action::End => {
                    if self.native_definition && self.v1_entry.is_some() {
                        // The resident runs def.rld and defChara.rld; their end
                        // hands over to the INI [release] entry scenario.
                        self.native_definition = false;
                        let entry = self.v1_entry.take().context("missing ExHibit entry scenario")?;
                        self.request_transferred_script(entry);
                        return Ok(VmYield::BudgetExhausted);
                    }
                    ensure!(!self.native_definition, "unsupported ExHibit original startup after def.rld (camera baseline, local controls and release handoff)");
                    ensure!(self.opening_dlt.is_none(), "unsupported ExHibit end with live delta");
                    if script.abi == 3 {
                        self.registers.set_normal(6, 0)?;
                    }
                    self.halted = true;
                    return Ok(VmYield::Halted);
                }
                // ui fork
                Action::ScriptView(command) => {
                    let late = script.resident.is_some_and(|r| r.late());
                    if self.script_views.apply(h, self.client, &mut self.panels, &self.registers, late, &self.v3_dialogs, command)? {
                        return Ok(VmYield::BudgetExhausted);
                    }
                    0
                }
                Action::SystemOption67(mode, flags) => {
                    let old = self.script_views.system_option_67;
                    self.script_views.system_option_67 = match mode {
                        0 => !old,
                        1 => true,
                        2 => false,
                        _ => old,
                    };
                    // Flag 1 redraws a toolbar part through its vtable +84.
                    ensure!(flags & 1 == 0 || old == self.script_views.system_option_67,
                        "unsupported ExHibit action268 control redraw");
                    0
                }
                Action::Label | Action::IgnoredExperienceBank | Action::NativeMethodReturn => 0,
                Action::Block(block) if block.open_message.is_some() && self.midori_areas.depth() == 0
                    || block.show_controls && self.local_controls.has_native() && self.local_controls.hidden() => {
                    // liteExec case 5 opens the printer and controls before
                    // the block; the record runs again once they are open.
                    script.pc = pc;
                    script.remaining += 1;
                    if let Some((frame, ms)) = block.open_message.filter(|_| self.midori_areas.depth() == 0) {
                        if frame >= 0 {
                            // The late resident's frame selection is the
                            // printer style its enterMessage resolves.
                            ensure!(script.resident.is_some_and(|r| r.late()),
                                "unsupported ExHibit 2011 block frame selection {frame}");
                            let style = self.registers.read(Value::System(14))?;
                            self.registers.set_system(14, (style & !0xff) | frame)?;
                        }
                        let visibility = midori_message::Visibility::parse(1, ms)?;
                        if self.midori_areas.change_visibility(visibility, h, self.client, &self.registers, self.controls.skip)
                            .with_context(|| format!("ExHibit {}.rld+{pc:#x}", self.name))? {
                            return Ok(VmYield::WaitUntil(now.saturating_add(1)));
                        }
                        return Ok(VmYield::BudgetExhausted);
                    }
                    let skip_on = self.registers.read(Value::System(10))? & 15 != 0;
                    let ms = self.registers.read(Value::System(19))?;
                    ensure!((0..=600_000).contains(&ms), "invalid ExHibit local-control fade time");
                    let fade = if self.controls.skip { 0 } else { ms as u64 };
                    self.local_controls.change_scope(true, self.controls.skip, self.controls.auto, skip_on,
                        Some(fade), h, self.client, &self.worker)?;
                    return Ok(VmYield::BudgetExhausted);
                }
                Action::Block(block) => {
                    if let Some(resident) = script.resident.filter(|_| self.seeds.is_some_and(|seeds| seeds.checkpoint_layout))
                        && !block.marker && block.condition.matches(&self.registers)? {
                        let result = (|| -> Result<()> {
                            let id = if block.id == -1 { script.block.wrapping_add(1) } else { block.id };
                            let flag = block.checkpoint_flag.unwrap_or(self.checkpoint_flag);
                            let title = if block.checkpoint_skip.is_some() {
                                midori_checkpoint::title(&self.registers, &block.title, id)?
                            } else { block.title };
                            let scene = midori_checkpoint::Scene {
                                resident,
                                canvas: self.canvas,
                                actors: &self.midori_actor_slots,
                                background: &self.midori_background,
                                printer: &self.midori_areas,
                                marker: &self.midori_marker,
                                positions: self.midori_positions.as_ref().context("missing local position state")?,
                                entries: &self.midori_entries,
                                sound: if resident.late() {
                                    midori_sound_capture::SoundCapture::late_initial()
                                } else {
                                    midori_sound_capture::SoundCapture::from_owners(
                                        &self.midori_music, &self.midori_ambient,
                                    ).context("ExHibit sound scene is changing")?
                                },
                            };
                            // saveLayer of live printer/actor layers is not serialized:
                            // such a block is entered
                            // without the checkpoint; the count is in diagnostics.
                            match scene.capture(&self.registers, flag, block.checkpoint_skip.is_some()) {
                                Ok(capture) => self.registers.checkpoint_v3(id, title, block.checkpoint_skip, capture)?,
                                Err(_) => self.skipped_checkpoints += 1,
                            }
                            self.checkpoint_flag = flag;
                            script.block = id;
                            Ok(())
                        })();
                        if result.is_err() {
                            script.pc = pc;
                            script.remaining += 1;
                        }
                        result.with_context(|| format!("ExHibit {}.rld+{pc:#x}", self.name))?;
                        continue;
                    }
                    script
                        .visit_block(
                            block,
                            &mut self.registers,
                            &mut self.checkpoint_flag,
                            &self.draw_scene,
                            &self.audio.scene,
                            [self.message_backdrop.opened, self.local_controls.open()],
                        )
                        .with_context(|| format!("ExHibit {}.rld+{pc:#x}", self.name))?;
                    0
                }

                Action::LateFlow(flow) => {
                    flow.apply(script, &mut self.registers)?;
                    0
                }
                Action::Branch(op, id, when) => {
                    if when.matches(&self.registers)? {
                        script.branch(op, id)?;
                    }
                    0
                }
                Action::Transfer(name, when) => {
                    if !when.matches(&self.registers)? {
                        continue;
                    }
                    ensure!(self.opening_dlt.is_none(), "unsupported ExHibit transfer with live delta");
                    self.request_transferred_script(name);
                    return Ok(VmYield::BudgetExhausted);
                }
                Action::Transfer2011(command) => {
                    if !command.when.matches(&self.registers)? {
                        continue;
                    }
                    script.pc = pc;
                    script.remaining += 1;
                    self.begin_midori_transfer(h, command)
                        .with_context(|| format!("ExHibit {}.rld+{pc:#x}", self.name))?;
                    return Ok(VmYield::BudgetExhausted);
                }
            };
            if ms != 0 {
                self.deadline = now.saturating_add(ms);
                return Ok(VmYield::WaitUntil(
                    if self.clip.is_some()
                        || self.billboard_fade.is_some()
                        || self.animations.live()
                    {
                        now.saturating_add(1).min(self.deadline)
                    } else {
                        self.deadline
                    },
                ));
            }
        }
        Ok(VmYield::BudgetExhausted)
    }
}
impl Vm {
    /// Publish `res/g/gn/m/NNNN.gyu` with an identity palette: the native
    /// rule compares stored indices (0x8b920), the host decoded bytes.
    /// A palette rule image by asset path, mirrored as asked; Some(published
    /// path) once ready. Without `stretch` it must match the canvas.
    fn prepare_rule_image(&mut self, h: &mut dyn HostServices, path: &str, flip: u8, stretch: bool) -> Result<Option<String>> {
        let key = (path.to_owned(), flip);
        if let Some(asset) = self.rule_images.get(&key) {
            return Ok(Some(asset.clone()));
        }
        if self.rule_job.as_ref().is_none_or(|(k, _, _)| *k != key) {
            let storage = h.storage(self.client)?;
            let vfs = VfsPath::new(Mount::Asset, path)?;
            let task = self.worker.spawn(move |cancel| {
                cancel.check()?;
                let reader = storage.open_read(&vfs)?;
                let mut bytes = crysirror_resource::read_all(reader.as_ref(), 16 << 20)?;
                ensure!(bytes.len() >= 36 && bytes.starts_with(b"GYU\x1a"), "unsupported ExHibit rule image");
                let word = |at: usize| u32::from_le_bytes(bytes[at..at + 4].try_into().expect("GYU header"));
                let size = [word(16), word(20)];
                if word(12) == 24 {
                    // A direct-colour grey mask (late residents): its colour
                    // is the rule; an alpha plane is not read.
                    use crysirror_core::image_processing::{ImageCompositeLayer, ImageCompositeMath, ImageInput};
                    let encoded = ImageInput::Encoded { name: vfs.relative().to_owned(), bytes: bytes.into(), size };
                    return Ok(ImageInput::Solid { size, color: [0, 0, 0, 255] }.with_composite_layer(ImageCompositeLayer {
                        input: Box::new(encoded), source: [0, 0, size[0] as i32, size[1] as i32],
                        destination: [0, 0], clip: None, opacity: 255, math: ImageCompositeMath::CopyRgb,
                    }));
                }
                ensure!(bytes.len() >= 36 + 1024 && word(12) == 8 && word(32) == 256,
                    "unsupported ExHibit rule image");
                for (i, entry) in bytes[36..36 + 1024].chunks_exact_mut(4).enumerate() {
                    entry.copy_from_slice(&[i as u8, i as u8, i as u8, 0]);
                }
                Ok(crysirror_core::image_processing::ImageInput::Encoded { name: vfs.relative().to_owned(), bytes: bytes.into(), size })
            })?;
            self.rule_job = Some((key.clone(), Some(task), None));
        }
        let (_, task, job) = self.rule_job.as_mut().expect("rule job");
        if let Some(t) = task {
            let Some(input) = t.try_take()? else { return Ok(None) };
            if let crysirror_core::image_processing::ImageInput::Encoded { size, .. } = &input {
                ensure!(stretch || *size == self.canvas, "unsupported ExHibit rule image size");
            }
            let effects = if flip == 0 {
                b"[]".to_vec()
            } else {
                serde_json::to_vec(&json!([{"kind":"flip","horizontal":flip & 1 != 0,"vertical":flip & 2 != 0}]))?
            };
            *job = Some(h.image_metadata(self.client)?.begin_process(input, std::sync::Arc::from(effects))?);
            *task = None;
        }
        let image = match job.as_mut().expect("rule process").poll()? {
            crysirror_core::image_processing::ImageProcessState::Pending => return Ok(None),
            crysirror_core::image_processing::ImageProcessState::Failed(e) => bail!("ExHibit rule image: {e}"),
            crysirror_core::image_processing::ImageProcessState::Ready(image) => image,
        };
        let upload = h.publish_image_resource(self.client, 0x4d80_0000 | self.rule_images.len() as u32, image)?;
        let asset = upload.path.relative().to_owned();
        self.rule_images.insert(key, asset.clone());
        self.rule_job = None;
        Ok(Some(asset))
    }

    fn prepare_v1_mask(&mut self, h: &mut dyn HostServices, mask: i32) -> Result<bool> {
        if self.v1_mask_job.as_ref().is_none_or(|(m, _, _)| *m != mask) {
            let storage = h.storage(self.client)?;
            let path = VfsPath::new(Mount::Asset, &format!("res/g/gn/m/{}.gyu", v1_services::decimal(mask, 4)))?;
            let task = self.worker.spawn(move |cancel| {
                cancel.check()?;
                let reader = storage.open_read(&path)?;
                let mut bytes = crysirror_resource::read_all(reader.as_ref(), 16 << 20)?;
                let word = |at: usize| u32::from_le_bytes(bytes[at..at + 4].try_into().expect("GYU header"));
                ensure!(bytes.len() >= 36 + 1024 && bytes.starts_with(b"GYU\x1a") && word(12) == 8 && word(32) == 256,
                    "unsupported ExHibit rule image");
                let size = [word(16), word(20)];
                for (i, entry) in bytes[36..36 + 1024].chunks_exact_mut(4).enumerate() {
                    entry.copy_from_slice(&[i as u8, i as u8, i as u8, 0]);
                }
                Ok(crysirror_core::image_processing::ImageInput::Encoded { name: path.relative().to_owned(), bytes: bytes.into(), size })
            })?;
            self.v1_mask_job = Some((mask, Some(task), None));
        }
        let (_, task, job) = self.v1_mask_job.as_mut().expect("mask job");
        if let Some(t) = task {
            let Some(input) = t.try_take()? else { return Ok(false) };
            if let crysirror_core::image_processing::ImageInput::Encoded { size, .. } = &input {
                ensure!(*size == self.canvas, "unsupported ExHibit rule image size");
            }
            *job = Some(h.image_metadata(self.client)?.begin_process(input, std::sync::Arc::from(&b"[]"[..]))?);
            *task = None;
        }
        let image = match job.as_mut().expect("mask process").poll()? {
            crysirror_core::image_processing::ImageProcessState::Pending => return Ok(false),
            crysirror_core::image_processing::ImageProcessState::Failed(e) => bail!("ExHibit rule image: {e}"),
            crysirror_core::image_processing::ImageProcessState::Ready(image) => image,
        };
        let upload = h.publish_image_resource(self.client, 0x4d00_0000 | mask as u32, image)?;
        self.v1_masks.insert(mask, upload.path.relative().to_owned());
        self.v1_mask_job = None;
        Ok(true)
    }
}

impl Vm {
    /// The image a scene CG id shows: a filtered draw's processed copy, or
    /// the CG file.

    /// UxAdvSystem::drawZoom (0x3b730) as ordinary records. enterBackup
    /// makes the displayed background the clip source, so the zoom-in
    /// rectangle is in view pixels of the current CG crop.
    fn draw_zoom_records(&mut self, h: &mut dyn HostServices, f: [i32; 30]) -> Result<Vec<(u16, Vec<i32>, Vec<Vec<u8>>)>> {
        let [id, ms, x, y, w, hh, blur, mode, plane, color, ms2, x2, y2, w2, h2, x3, y3, w3, h3, blur2, mode2, flags,
            sound, sl, sr, sound_fade, sound2, sl2, sr2, sound2_fade] = f;
        ensure!(ms >= 0 && ms2 >= 0 && (-1..127).contains(&plane), "unsupported ExHibit drawZoom operands");
        let [vw, vh] = self.canvas.map(|v| v as i32);
        let mut r: Vec<(u16, Vec<i32>, Vec<Vec<u8>>)> = Vec::new();
        if sound >= 0 {
            r.push((0x38, vec![sound, sl, sr, 1], vec![]));
        }
        let bg = self.draw_scene[0];
        if bg >= 0 {
            let (_, source) = scene_image(&self.scene_override, self.client, h, bg)?;
            let [cx, cy, cw, ch] = if self.draw_scene[4] > 0 {
                self.draw_scene[2..6].try_into()?
            } else {
                [0, 0, source[0] as i32, source[1] as i32]
            };
            let map = |v: i32, extent: i32, view: i32| (i64::from(v) * i64::from(extent) / i64::from(view)) as i32;
            r.push((0x51, vec![cx + map(x, cw, vw), cy + map(y, ch, vh), map(w, cw, vw), map(hh, ch, vh), ms, blur, mode, 0], vec![]));
        }
        if plane >= 0 {
            if ms > 300 {
                r.push((0x0d, vec![ms - 300], vec![]));
            }
            let solid = format!("1,{plane},0,{color},0,0,{vw},{vh},300,9,16,0,-2,0,0,0,0,-1,0,0,*,-1,0,0,0,0,font");
            r.push((0x5e, vec![], vec![solid.into_bytes()]));
        }
        if bg >= 0 {
            r.push((0x52, vec![0; 10], vec![]));
        } else if plane < 0 {
            r.push((0x0d, vec![ms], vec![]));
        }
        if sound >= 0 {
            r.push((0x39, vec![sound_fade, 1], vec![]));
        }
        r.push((0x53, vec![], vec![]));
        if plane >= 0 {
            r.push((0x4a, vec![color | i32::MIN, 255, 0, 0, 0, 0, 0, 0, 0, 0, 0, -1, -1, 0, 0], vec![]));
        }
        if sound2 >= 0 {
            r.push((0x38, vec![sound2, sl2, sr2, 1], vec![]));
        }
        if id >= 256 {
            r.push((0x4a, vec![id, 255, 0, 0, 0, 0, 0, x2, y2, w2, h2, -1, -1, 0x10000, 0], vec![]));
            r.push((0x51, vec![x3, y3, w3, h3, ms2, blur2, mode2, 1], vec![]));
            if plane >= 0 {
                r.push((0x5f, vec![plane, 0], vec![]));
            }
            r.push((0x52, vec![0; 10], vec![]));
            if flags & 0x10000 == 0 {
                r.push((0x53, vec![], vec![]));
            }
        } else if plane >= 0 {
            r.push((0x5f, vec![plane, 0], vec![]));
        }
        if sound2 >= 0 {
            r.push((0x39, vec![sound2_fade, 1], vec![]));
        }
        Ok(r)
    }
}

impl VmAdapter for Vm {
    fn engine_id(&self) -> &'static str {
        "exhibit"
    }
    fn snapshot_schema(&self) -> u32 {
        1
    }
    fn preparation_pending(&self) -> bool {
        self.script.is_none()
            || self.late_screen.preparing()
            || self.midori_transfer.is_some()
            || self.autosave.is_some() || self.system_flush.is_some()
            || self.native_load.is_some()
            || self.v1_dialogue.as_ref().is_some_and(|dialogue| !matches!(dialogue, V1Dialogue::Wait(_)))
            || matches!(self.v1_image_billboard, Some(v1_image_billboard::Pending::Loading(_)))
            || self.v1_scaled_draw.as_ref().is_some_and(v1_scaled_draw::Pending::preparing)
            || self.v1_precache.is_some()
            || self.slot_query.is_some()
            || self.panels.pending()
            || self.midori_marker.preparing()
            || self.midori_areas.pending()
            || self.midori_actor_slots.pending()
            || self.midori_background.preparing()
            || self.midori_music.preparing()
            || self.audio.preparation_pending()
    }
    fn step(
        &mut self,
        h: &mut dyn HostServices,
        input: InputFrame,
        budget: u32,
    ) -> crysirror_core::Result<VmYield> {
        let step = self.tick(h, input, budget);
        // fx fork: layer clippers follow layers created by any producer.
        let step = step.and_then(|y| self.clippers.reconcile(h, self.client, self.canvas).map(|()| y));
        step.map_err(|e| Error::Io(format!("{e:#}")))
    }
    fn snapshot(&self) -> crysirror_core::Result<Vec<u8>> {
        Err(Error::Unsupported("ExHibit snapshot"))
    }
    fn restore(&mut self, _: &[u8]) -> crysirror_core::Result<()> {
        Err(Error::Unsupported("ExHibit restore"))
    }
    fn diagnostics(&self) -> Vec<u8> {
        // A prepared native register image only, independent of script T204.
        // In particular this does not unguard the 2011 block or write R61.
        let midori_audio_candidate = if self.script.as_ref().is_some_and(|s| s.resident == Some(profile::Resident::Midori2011)) {
            midori_sound_capture::SoundCapture::from_owners(&self.midori_music, &self.midori_ambient)
                .map(|capture| json!({"normal":capture.normal, "text":capture.text}))
        } else {
            None
        };
        let midori_status_candidate = if self.script.as_ref().is_some_and(|s| s.resident == Some(profile::Resident::Midori2011)) {
            midori_status_capture::StatusCapture::from_owners(&self.registers, &self.midori_areas, &self.midori_entries)
                .ok()
                .map(|capture| json!({
                    "printer_open": capture.printer_open.map(|write| [write.register as i32, write.mask, write.bits]),
                    "block_flag_0x40": ({
                        let w = midori_status_capture::MaskedNormal::authored_block_flag(self.checkpoint_flag);
                        [w.register as i32,w.mask,w.bits]
                    }),
                    "printer_socket": capture.printer_socket.map(|socket| json!({"normal":socket.index, "text":socket.packet})),
                    "entry_names": [json!(capture.entry_names.0), json!(String::from_utf8_lossy(&capture.entry_names.1))],
                    "experience": {
                        "base": capture.experience.base, "counts": capture.experience.counts,
                        "words": capture.experience.words, "nonzero": capture.experience.nonzero_words()
                    }
                }))
        } else {
            None
        };
        let midori_filter_candidate = if self.script.as_ref().is_some_and(|s| s.resident == Some(profile::Resident::Midori2011)) {
            self.registers.text(4).ok().and_then(|text| self.midori_actor_slots.capture_filter(text))
        } else {
            None
        };
        let mut snapshot = json!({
            "abi": self.abi,
            "late_screen_update_counter": self.late_screen.counter(),
            "scenario": self.name,
            "record_offset": self.script.as_ref().map(|script| script.pc),
            "committed_block": self.registers.read_normal(2).ok(),
            "waiting_for_selection": self.selection.is_some(),
            "last_selected_item": self.last_selected_item,
            "scene_fade_in_progress": self.scene_fade.is_some(),
            "message_area": self.selected_message_area,
            "message_backdrop_open": self.message_backdrop.opened,
            "local_controls_open": self.local_controls.open(),
            "deferred_native_system_flushes": self.deferred_native_system_flushes,
            "dialogue_waiting": matches!(self.v1_dialogue, Some(V1Dialogue::Wait(_))),
            "dialogue_history_rows": self.v1_history.len(),
            "last_dialogue_ordinal": self.v1_history.back().map(|line| line.ordinal),
            "opening_dlt_live": self.opening_dlt.is_some(),
            "authored_characters": self.characters.len(),
            "authored_body_variants": self.characters.body_count(),
            "selection_definition_2011": (self.abi == 3).then_some(&self.select_view_2011),
            "view_definitions": &self.view_definitions,
            "v1_dialogs": (self.abi == 1).then_some(&self.v1_dialogs),
            "v3_dialog_count": self.v3_dialogs.len(),
            "v1_entry_name_bytes": (self.abi == 1).then(|| self.v1_entries.names()),
            "skipped_checkpoints": self.skipped_checkpoints,
        });
        let serde_json::Value::Object(midori) = json!({
            "midori_entry_names": self.midori_entries.count(),
            "midori_area_geometry": self.midori_areas.geometries(),
            "midori_installed_frame": self.midori_areas.installed(),
            "midori_bgm_requested_and_audible": self.midori_music.ids(),
            "midori_audio_checkpoint_candidate": midori_audio_candidate,
            "midori_status_checkpoint_candidate": midori_status_candidate,
            "midori_filter_checkpoint_candidate": midori_filter_candidate,
            "midori_background_checkpoint_candidate": self.midori_background.capture(),
            "midori_background_crop": self.midori_background.current_crop(),
            "midori_debug_definition": self.debug_definition.as_ref().map(|state| json!({"mode":state.mode,"pairs":state.pairs})),
            "midori_control_parts": self.midori_control_defs.part_status().ok(),
            "midori_shortcuts": self.midori_shortcuts,
            "midori_control_sounds": self.midori_control_defs.sound_slots(),
            "midori_marker_geometry": self.midori_marker.geometry(),
            "midori_marker_checkpoint_candidate": self.midori_marker.capture(),
            "midori_local_position_checkpoint_candidate": self.midori_positions.as_ref().map(midori_positions::Work::capture),
            "midori_printer_depth": self.midori_areas.depth(),
            "midori_portrait_poses": self.midori_actor_slots.poses(),
            "midori_portrait_checkpoint_rows": self.midori_actor_slots.checkpoint_rows()
                .filter(|_| self.abi == 3 && self.script.is_some()),
        }) else {
            unreachable!("Midori diagnostics are a JSON object")
        };
        snapshot.as_object_mut().expect("ExHibit diagnostics are a JSON object").extend(midori);
        if !self.midori_control_defs.sounds.details.is_empty() {
            snapshot["midori_control_sound_bindings"] = json!(self.midori_control_defs.sounds.details);
        }
        if self.script.as_ref().and_then(|script| script.resident).is_some_and(profile::Resident::late) {
            snapshot["notification_slots"] = json!(self.midori_control_defs.notification_slots());
        }
        if self.abi == 3 {
            snapshot["local_control_definition_count"] = json!(self.midori_control_defs.control_slots().len());
        }
        serde_json::to_vec(&snapshot).unwrap_or_default()
    }
}
struct Factory;
impl Factory {
    fn scenario(
        client: ClientId,
        spec: &crysirror_runtime::model::ClientSpec,
    ) -> Result<Vm> {
        let config: Config = serde_json::from_value(spec.config.clone())?;
        ensure!(
            matches!(config.abi, 1 | 3),
            "unsupported ExHibit RLD version {} (scenario payload)",
            config.abi
        );
        ensure!(
            spec.program.is_empty() && config.canvas.iter().all(|v| (1..=16384).contains(v)),
            "invalid ExHibit project"
        );
        ensure!(
            config.slots.iter().all(|n| *n <= 100000),
            "invalid ExHibit slot count"
        );
        script_path(&config.entry)?;
        if let Some(class) = &config.save_class {
            ensure!(config.abi == 1, "invalid autosave profile for ExHibit v3");
            v1_save::system_path(class, Mount::Save)?;
        }
        let mut registers = Registers::for_scenario(config.limits, config.abi, config.canvas)?;
        registers.set_windows_version(config.native_windows_version);
        Ok(Vm {
            client,
            name: if config.native_bootstrap { "def".into() } else { config.entry.clone() },
            native_definition: config.native_bootstrap,
            canvas: config.canvas,
            script: None,
            worker: TaskPool::new("exhibit-rld", 1, 1)?,
            load: None,
            deadline: 0,
            abi: config.abi,
            sources: config.sources,
            seeds: None,
            late_screen: later_screen::Updates::default(),
            late_screen_resume: None,
            movie: None,
            opening_dlt: None,
            animation: Default::default(),
            temp_hide_resume: (false, false),
            leaving: None,
            halted: false,
            checkpoint_flag: false,
            slots: config.slots,
            save_class: config.save_class,
            system_opened: false,
            midori_system_path: None,
            midori_transfer: None,
            autosave: None,
            slot_query: None,
            controls: Controls::default(),
            clip: None,
            clip_leave: None,
            magnify_target: None,
            animations: Default::default(),
            panels: {
                let mut panels = select_items::Panels::for_characters(
                    config.limits.map_or(0, |l| l.characters.saturating_add(3)),
                )?;
                panels.set_view_size(config.canvas);
                panels.set_v3_layers(config.abi == 3);
                panels
            },
            selection: None,
            last_selected_item: None,
            billboard_shown: false,
            billboard_fade: None,
            scene_fade: None,
            v1_scaled_draw: None,
            v1_scaled_image: None,
            message_areas: Default::default(),
            selected_message_area: None,
            message_backdrop: Default::default(),
            local_controls: Default::default(),
            v1_entries: Default::default(),
            v1_resume: None,
            v1_voice_defs: None,
            v1_catalog_task: None,
            portraits: if config.abi == 3 { v1_portrait::Portraits::for_2011() } else { Default::default() },
            handycam: None,
            parax: Default::default(),
            rasters: [None, None],
            v1_still_job: None,
            v1_still: None,
            snapshot_job: None,
            question_def: None,
            question: None,
            scene_override: None,
            scene_filter_job: None,
            eudc: config.eudc.map(Ok),
            v1_masks: BTreeMap::new(),
            v1_mask_job: None,
            inline_parent: None,
            v1_entry: config.native_bootstrap.then(|| config.entry.clone()),
            v1_config_view: None,
            v1_debug: None,
            backup: None,
            v1_blur: None,
            v1_blur_job: None,
            v1_blur_until: 0,
            dlt_leave: None,
            v1_dialogue: None,
            v1_page_fade: None,
            v1_image_billboard: None,
            v1_history: Default::default(),
            v1_gallery_movies: None,
            v1_gallery: None,
            cg_galleries: Default::default(),
            cg_view: None,
            pending_cg_config: None,
            glitch_scene_live: false,
            glitch_scene_image: None,
            skipped_checkpoints: 0,
            chart: None,
            chart_paused: false,
            config: None,
            config_state: Default::default(),
            last_pick: None,
            blinks: Vec::new(),
            replay: Default::default(),
            pending_replay: None,
            layer_stack: Vec::new(),
            queued_actions: Default::default(),
            pending_input: InputFrame::default(),
            v1_precache: None,
            favorite_voice: None,
            late_text: Default::default(),
            pending_favorite_voice: None,
            pending_settings: None,
            midori_actor_fade_ms: 0,
            block_message: None,
            deferred_native_system_flushes: 0,
            native_guard: Default::default(),
            native_load: None,
            pending_shortcuts: None,
            shortcut_flags: 0,
            native_settings: rnf::NativeSettings::default(),
            v1_dialogs: Vec::new(),
            v3_dialogs: Vec::new(),
            v1_load: None,
            v1_load_request: false,
            v1_restore: None,
            view_definitions: Default::default(),
            select_view_2011: Default::default(),
            midori_entries: Default::default(),
            midori_ambient: Default::default(),
            midori_music: Default::default(),
            midori_actor_slots: midori_actor::Slots::for_view(config.canvas),
            midori_background: Default::default(),
            midori_areas: Default::default(),
            midori_positions: None,
            debug_definition: None,
            midori_marker: Default::default(),
            midori_control_defs: Default::default(),
            midori_shortcuts: Default::default(),
            characters: character::Catalog::new(
                config.limits.map_or(0, |l| l.characters.saturating_add(3)),
            ),
            pending_message_area: None,
            draw_scene: [
                -1,
                0,
                0,
                0,
                0,
                0,
                0,
                0,
                -1,
                -1,
                0,
                800 + (600 << 16),
                0,
                0,
                0,
                0,
                0,
                0,
                0,
            ],
            registers,
            limits: config.limits,
            audio: sound::Audio::default(),
            script_views: Default::default(),
            rule_images: Default::default(),
            rule_job: None,
            say_explain: None,
            explain_inline: false,
            env_voices: Default::default(),
            time_keeper: Default::default(),
            system_flush: None,
            rng: 0,
            se_voice: None,
            volume_fades: [0; 3],
            mosaics: Default::default(),
            glitches: Default::default(),
            glitch_wait: None,
            transforms: Default::default(),
            transform_wait: None,
            glitch_after: None,
            clippers: Default::default(),
        })
    }
}
impl crysirror_runtime::runtime::VmFactory for Factory {
    fn create(
        &self,
        client: ClientId,
        spec: &crysirror_runtime::model::ClientSpec,
    ) -> Result<Box<dyn VmAdapter>> {
        Ok(Box::new(Self::scenario(client, spec)?))
    }
}
pub fn register(registry: &mut crysirror_runtime::AdapterRegistry) -> Result<()> {
    registry.register("exhibit", Arc::new(Factory))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture(records: &[u8], count: u32) -> Result<Script> {
        let mut bytes = b"\0DLR".to_vec();
        for value in [1, 16, count] {
            bytes.extend(value.to_le_bytes());
        }
        bytes.extend(records);
        Script::new(bytes, 1)
    }

    #[test]
    fn opening_say_retains_actor_ordinal_and_wait_at_dispatch() -> Result<()> {
        let mut record = vec![0x1c, 0, 7, 2];
        for value in printer::FIRST_WORDS {
            record.extend(value.to_le_bytes());
        }
        record.extend([0x8b, 0x4c, 0x8f, 0x71, 0, 0x96, 0x7b, 0]);
        let mut script = fixture(&record, 1)?;
        let Action::V1Say(line) = script.next()? else { bail!("expected opening dialogue") };
        assert_eq!((line.character, line.ordinal, line.wait), (5, 1, true));
        assert_eq!((script.pc, script.remaining), (16 + record.len(), 0));
        Ok(())
    }

    #[test]
    fn draw_wait_and_transfer_consume_exact_operands() -> Result<()> {
        let mut body = vec![0x4a, 0, 16, 0];
        for v in [321i32, 9, 0, 750, 0, 0, 0, 0, 0, 0, 0, -1, -1, 0, 0, 0] {
            body.extend(v.to_le_bytes());
        }
        body.extend([13, 0, 2, 0, 25, 0, 0, 0, 0, 0, 0, 0]);
        body.extend(b"\x11\0\0\x12next\0*\0");
        let mut script = fixture(&body, 3)?;
        assert_eq!(script.next()?, Action::Draw(321, 750, [0; 4], false, clip::Transition::Crossfade { steps: 16 }, false, 0));
        assert_eq!(script.next()?, Action::Wait(25));
        assert_eq!(
            script.next()?,
            Action::Transfer("next".into(), Condition::text(b"*")?)
        );
        assert_eq!(script.remaining, 0);
        assert_eq!(script.pc, script.bytes.len());
        Ok(())
    }

    #[test]
    fn label_call_and_return_resume_after_the_call() -> Result<()> {
        let mut body = vec![0x16, 0, 16, 5];
        for arg in std::iter::once(7i32).chain(std::iter::repeat_n(-1, 15)) {
            body.extend(arg.to_le_bytes());
        }
        body.extend([0; 5]);
        body.extend([0x18, 0, 0, 0, 0x2f, 0, 1, 0, 7, 0, 0, 0]);
        body.extend([0x17, 0, 16, 5]);
        for arg in std::iter::once(0i32).chain(std::iter::repeat_n(-1, 15)) {
            body.extend(arg.to_le_bytes());
        }
        body.extend([0; 5]);
        // A duplicate marker must not move the call target to the end.
        body.extend([0x2f, 0, 1, 0, 7, 0, 0, 0]);
        let mut script = fixture(&body, 5)?;
        let Action::Branch(op, id, cond) = script.next()? else {
            anyhow::bail!("expected call")
        };
        assert!(cond.matches(&Registers::default())?);
        script.branch(op, id)?;
        assert_eq!(script.next()?, Action::Label);
        let Action::Branch(op, id, _) = script.next()? else {
            anyhow::bail!("expected return")
        };
        script.branch(op, id)?;
        assert_eq!(script.next()?, Action::End);
        // v1 logs a missing label or return and continues in order; a call
        // still pushes its return record (liteExec, liteRuntimeError).
        let pc = script.pc;
        script.branch(0x14, 88)?;
        assert_eq!(script.pc, pc);
        script.branch(0x16, 88)?;
        assert_eq!((script.pc, script.returns.len()), (pc, 1));
        script.branch(0x17, 0)?;
        script.branch(0x17, 0)?;
        script.abi = 3;
        assert!(script.branch(0x14, 88).is_err());
        Ok(())
    }

    #[test]
    fn composite_expansion_parses_as_ordinary_records() -> Result<()> {
        let solid = b"1,4,0,16777215,0,0,800,600,300,9,16,0,-2,0,0,0,0,-1,0,0,*,-1,0,0,0,0,font".to_vec();
        let mut script = inline_script(1, None, &[
            (0x51, vec![10, 20, 400, 300, 500, 0, 3, 0], vec![]),
            (0x5e, vec![], vec![solid]),
            (0x52, vec![0; 10], vec![]),
            (0x53, vec![], vec![]),
            (0x4a, vec![0xffffff | i32::MIN, 255, 0, 0, 0, 0, 0, 0, 0, 0, 0, -1, -1, 0, 0], vec![]),
        ])?;
        assert!(matches!(script.next()?, Action::Clip([10, 20, 400, 300], 500, 3, false, 0)));
        assert!(matches!(script.next()?, Action::V1SolidBillboard(_)));
        assert!(matches!(script.next()?, Action::RetireV1Clip(true)));
        assert!(matches!(script.next()?, Action::ReleaseClip));
        assert!(matches!(script.next()?, Action::Draw(_, 0, [0, 0, 0, 0], false, clip::Transition::Immediate, false, 0)));
        assert_eq!(script.remaining, 0);
        Ok(())
    }

    #[test]
    fn v3_record_origin_differs_and_execution_is_profile_scoped() -> Result<()> {
        let mut bytes = b"\0DLR".to_vec();
        for n in [3u32, 12, 1] {
            bytes.extend(n.to_le_bytes());
        }
        bytes.extend([0x4a, 0, 0, 0]);
        let mut script = Script::new(bytes, 3)?;
        assert_eq!(script.pc, 16);
        assert!(script.next().is_err());
        assert_eq!(script.remaining, 1);
        Ok(())
    }

    #[test]
    fn malformed_and_unimplemented_records_preserve_the_pc() -> Result<()> {
        for data in [
            b"\x11\0\0\x12../next\0*\0".as_slice(),
            b"\x11\0\0\x12next\0abc",
            b"\x0d\0\x02\0\x01\0",
            b"\x71\0\0\0",
        ] {
            let mut script = fixture(data, 1)?;
            assert!(script.next().is_err());
            assert_eq!((script.pc, script.remaining), (16, 1));
        }
        Ok(())
    }
}

#[cfg(test)]
mod native_state_tests {
    use super::*;
    use registers::{Bank, Limits};
    pub(super) const LIMITS: Limits = Limits {
        regs: 2048,
        sys: 4096,
        cg: 32,
        scene: 8,
        sound: 16,
        strings: 256,
        characters: 34,
        locals: 100,
        messages: 65,
    };

    pub(super) fn fresh(abi: u32) -> Result<Registers> {
        Registers::for_scenario(Some(LIMITS), abi, [1024, 576])
    }
    #[test]
    fn first_run_uses_the_configured_native_register_bases() -> Result<()> {
        for (abi, history, volume) in [(1, 137, 96), (3, 217, 0xc000c0)] {
            let r = fresh(abi)?;
            assert_eq!(r.read(Value::System(1))?, 1);
            assert_eq!(r.read(Value::System(15))?, 117);
            assert_eq!(r.read(Value::System(16))?, history);
            assert_eq!(r.read(Value::System(32))?, volume);
            assert_eq!(r.read(Value::Flag(2))?, 1);
            assert_eq!(r.read(Value::System(116))?, 128);
        }
        assert_eq!(fresh(3)?.read(Value::System(8))?, (412 << 16) + 348);
        Ok(())
    }
    #[test]
    fn entering_a_v1_block_captures_scene_sound_and_native_read_bits() -> Result<()> {
        let mut r = fresh(1)?;
        let mut draw = [0; 19];
        draw[0] = 13;
        let mut audio = sound::Audio::default();
        audio.scene[1..4].copy_from_slice(&[2, 200, 160]);
        r.change(Change::Experience(Bank::Scene, vec![4, 4]))?;
        r.mark_message(0)?;
        r.mark_message(31)?;
        r.mark_message(32)?;
        r.change(registers::assignment(6, b"0,77,0,22,*,")?)?;
        r.checkpoint_v1(9, b"gallery", &draw, &audio.scene, [true, true])?;
        assert_eq!(r.read(Value::Local(2))?, 9);
        assert_eq!(r.text(1)?, b"gallery");
        assert_eq!(r.read(Value::Local(10))?, 13);
        assert_eq!(r.read(Value::Local(29))?, -1);
        assert_eq!(r.read(Value::Local(62))?, 2);
        assert_eq!(r.read(Value::Local(77))?, 22);
        let base = r.read(Value::System(16))?;
        for (i, n) in [32, 8, 16, 3].into_iter().enumerate() {
            assert_eq!(r.read(Value::System(base + i as i32))?, n);
        }
        assert_eq!(r.read(Value::System(base + 4 + 32 + 4))?, 2);
        assert_eq!(r.read(Value::System(base + 4 + 32 + 8 + 16))?, 0x01000080);
        assert_eq!(r.read(Value::System(base + 5 + 32 + 8 + 16))?, 128);
        Ok(())
    }
    #[test]
    fn checkpoint_replaces_only_the_two_native_view_bits() -> Result<()> {
        let mut r = fresh(1)?;
        r.set_normal(4, 0x97)?;
        for bits in 0..4 {
            r.checkpoint_v1(1, b"", &[0; 19], &[0; 12], [bits & 1 != 0, bits & 2 != 0])?;
            assert_eq!(r.read(Value::Local(4))?, 0x94 | bits);
        }
        Ok(())
    }
    #[test]
    fn false_auto_numbered_block_lands_on_marker_without_entering_it() -> Result<()> {
        let mut bytes = b"\0DLR".to_vec();
        for n in [3u32, 12, 3] {
            bytes.extend(n.to_le_bytes());
        }
        bytes.extend(b"\x05\0\0\x21-1,64,-1,false,0,0,title\0");
        bytes.extend(b"\x18\0\0\0\x05\0\0\x212,1,-1,*,0,0,marker\0");
        let mut script = Script::new(bytes, 3)?;
        let mut regs = fresh(3)?;
        let mut flag = false;
        for _ in 0..2 {
            let Action::Block(b) = script.next()? else {
                bail!("expected block")
            };
            script.visit_block(b, &mut regs, &mut flag, &[0; 19], &[0; 12], [false; 2])?;
        }
        assert_eq!(script.remaining, 0);
        assert!(flag);
        assert_eq!(script.block, 1);
        let page = midori_status_capture::MaskedNormal::authored_block_flag(flag);
        assert_eq!((page.register, page.mask, page.bits), (4, 0x80, 0x80));
        assert_eq!(regs.read(Value::Local(4))?, 0);
        assert!(regs.text(1)?.is_empty());
        Ok(())
    }
    #[test]
    fn text_assignment_order_and_cp932_trail_bytes_are_preserved() -> Result<()> {
        let mut r = fresh(1)?;
        for s in [
            b"2,8,0,\x81\\,*,",
            b"2,8,1,A,*,".as_slice(),
            b"2,8,2,B,*,",
            b"2,8,3,\\,*,!",
        ] {
            r.change(registers::assignment_for_abi(10, s, 1)?)?;
        }
        assert_eq!(r.text(8)?, b"B\x81\\A");
        Ok(())
    }
}
