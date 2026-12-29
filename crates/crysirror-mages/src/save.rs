// SPDX-License-Identifier: MPL-2.0
//! `SYSTEM.DAT`: what the game remembers, 48 quick saves and 48 saves.
//!
//! The layout is the game's own as far as it is known; the rest is kept as it was read.
//! Little-endian: `0x3B06` bytes of system data ([`System`]), the quick saves from the
//! newest on, `0x3028` bytes, and the saves, `0x1814` bytes each ([`Entry`]).

use crate::{
    bytes::{i32, slice, u16},
    draw::Draw,
    mo6tw::{ALBUM_FLAGS, LINES, STORY},
    pictures::{self, Picture},
    vars::{Vars, *},
    vm::{BUFFERS, CALL_DEPTH, Machine, Thread, field},
};
use anyhow::{Context, Result, ensure};
use std::{ops::Range, sync::Arc};

pub const FILE: &str = "SYSTEM.DAT";
pub const SLOTS: usize = 48;

const SYSTEM: usize = 0x3B06;
const ENTRY: usize = 0x1814;
const GAP: usize = 0x3028;
const SIZE: usize = SYSTEM + 2 * SLOTS * ENTRY + GAP;

const VARS: usize = 0x14;
const PICTURES: Range<usize> = 0x7DA..0x7DA + 150;
const TRACKS: Range<usize> = 0xBC2..0xBC2 + 100;
const READ: Range<usize> = 0xC26..0xC26 + 10000;
const TIPS: Range<usize> = 0x3336..0x3336 + 1024;

/// Shared words and flag bytes that belong to the system data.
const SYSTEM_FLAGS: [Range<usize>; 2] = [100..150, 460..500];
const SYSTEM_WORDS: [Range<usize>; 1] = [600..1000];
/// And those of a save.
const ENTRY_FLAGS: [Range<usize>; 2] = [50..100, 300..400];
const ENTRY_WORDS: [Range<usize>; 2] = [300..600, 2300..3400];

const VARIABLES: usize = 16;
/// Groups of the threads that tell the story.
const STORY_GROUPS: Range<usize> = 4..7;

/// Year, month, day, hour, minute, second and weekday (from Sunday).
pub type Time = [i32; 7];

fn write_vars(out: &mut Vec<u8>, vars: &Vars, flags: &[Range<usize>], words: &[Range<usize>]) {
    for range in flags {
        out.extend(&vars.flags[range.clone()]);
    }
    for word in words.iter().flat_map(|range| &vars.work[range.clone()]) {
        out.extend(word.to_le_bytes());
    }
}

fn read_vars(
    data: &[u8],
    mut at: usize,
    vars: &mut Vars,
    flags: &[Range<usize>],
    words: &[Range<usize>],
) -> Result<()> {
    for range in flags {
        vars.flags[range.clone()].copy_from_slice(slice(data, at, range.len())?);
        at += range.len();
    }
    for word in words.iter().flat_map(|range| range.clone()) {
        vars.work[word] = i32(data, at)?;
        at += 4;
    }
    Ok(())
}

/// One save.
#[derive(Clone)]
pub struct Entry {
    /// As in the file.
    data: Vec<u8>,
    /// What the screen showed, from [`pictures`].
    pub picture: Option<Arc<Vec<Draw>>>,
}

/// Offsets into it.
mod entry {
    pub const DATE: usize = 4;
    pub const PLAY_TIME: usize = 12;
    pub const TITLE: usize = 16;
    pub const VARS: usize = 50;
    pub const THREAD: usize = 5800;
    pub const RETURNS: usize = THREAD + 32;
    pub const VARIABLES: usize = RETURNS + 64;
}

/// Fields of the thread in the order of the file, without its group and buffer.
const THREAD: [(usize, usize); 7] = [
    (0, field::PRIORITY),
    (2, field::WAIT),
    (3, field::PARAMETER),
    (4, field::ADDRESS),
    (5, field::LOOP_COUNT),
    (6, field::LOOP_LABEL),
    (7, field::DEPTH),
];

impl Entry {
    /// The state of the story now; `None` when no story runs.
    pub fn capture(vars: &Vars, machine: &Machine) -> Option<Self> {
        let thread = story_thread(vars, machine)?;
        let thread = machine.threads[thread].as_ref()?;
        let mut data = vec![0; entry::VARS];
        data[0] = 1;
        data[entry::PLAY_TIME..][..4].copy_from_slice(&vars[SW_PLAYTIME].to_le_bytes());
        data[entry::TITLE..][..2].copy_from_slice(&(vars[SW_TITLE] as u16).to_le_bytes());
        write_vars(&mut data, vars, &ENTRY_FLAGS, &ENTRY_WORDS);
        let mut words = [0; 8];
        for (index, field) in THREAD {
            words[index] = thread[field];
        }
        words[1] = (thread.group as i32) << 16 | thread[field::BUFFER];
        let returns = (0..CALL_DEPTH).flat_map(|level| {
            [field::RETURN_ADDRESS, field::RETURN_BUFFER].map(|field| thread[field + level])
        });
        let variables = &thread.fields[field::VARIABLES..][..VARIABLES];
        for word in words
            .into_iter()
            .chain(returns)
            .chain(variables.iter().copied())
        {
            data.extend(word.to_le_bytes());
        }
        data.resize(ENTRY, 0);
        Some(Self {
            data,
            picture: None,
        })
    }

    pub fn stamp(&mut self, [year, month, day, hour, minute, second, _]: Time) {
        let date = [month, day, hour, minute, year - 2000, second].map(|part| part as u8);
        self.data[entry::DATE..][..6].copy_from_slice(&date);
    }

    /// Year, month, day, hour, minute, second.
    pub fn date(&self) -> [i32; 6] {
        let part = |index: usize| i32::from(self.data[entry::DATE + index]);
        [2000 + part(4), part(0), part(1), part(2), part(3), part(5)]
    }

    pub fn play_time(&self) -> i32 {
        i32(&self.data, entry::PLAY_TIME).unwrap_or(0)
    }

    pub fn title(&self) -> usize {
        u16(&self.data, entry::TITLE).unwrap_or(0).into()
    }

    /// Puts the story back to where it was.
    pub fn restore(&self, vars: &mut Vars, machine: &mut Machine) -> Result<()> {
        // Script buffers are reloaded by the game's load script. Validate the
        // saved thread before publishing any shared word or flag.
        let id = story_thread(vars, machine).context("no active SC3 story thread")?;
        let mut thread = machine.threads[id].clone().context("missing SC3 thread")?;
        let word = |at: usize| i32(&self.data, at);
        for (index, field) in THREAD {
            thread[field] = word(entry::THREAD + 4 * index)?;
        }
        let depth = thread[field::DEPTH] as usize;
        ensure!(depth <= CALL_DEPTH, "invalid SC3 save call depth");
        let place = word(entry::THREAD + 4)?;
        let group = (place >> 16) as usize;
        ensure!(STORY_GROUPS.contains(&group), "invalid SC3 story group");
        thread.group = group;
        thread[field::BUFFER] = place & 0xFFFF;
        let valid_location =
            |buffer: i32, address: i32| (buffer as usize) < BUFFERS && address >= 0;
        ensure!(
            valid_location(thread[field::BUFFER], thread[field::ADDRESS]),
            "invalid SC3 resume location"
        );
        for level in 0..CALL_DEPTH {
            let at = entry::RETURNS + 8 * level;
            thread[field::RETURN_ADDRESS + level] = word(at)?;
            thread[field::RETURN_BUFFER + level] = word(at + 4)?;
            if level < depth {
                ensure!(
                    valid_location(
                        thread[field::RETURN_BUFFER + level],
                        thread[field::RETURN_ADDRESS + level]
                    ),
                    "invalid SC3 return location at depth {level}"
                );
            }
        }
        for index in 0..VARIABLES {
            thread[field::VARIABLES + index] = word(entry::VARIABLES + 4 * index)?;
        }
        read_vars(&self.data, entry::VARS, vars, &ENTRY_FLAGS, &ENTRY_WORDS)?;
        vars[SW_PLAYTIME] = self.play_time();
        vars[SW_TITLE] = self.title() as i32;
        // The scripts load everything again from these copies.
        for index in 0..3 {
            vars[SW_SVSENO + index] = vars[SW_SEREQNO + index];
        }
        vars[SW_SVBGMNO] = vars[SW_BGMREQNO];
        for (copy, script) in [
            (SW_SVSCRNO1, SW_SCRIPTNO2),
            (SW_SVSCRNO2, SW_SCRIPTNO3),
            (SW_SVSCRNO3, SW_SCRIPTNO4),
            (SW_SVSCRNO4, SW_SCRIPTNO5),
        ] {
            vars[copy] = vars[script];
        }
        for index in 0..crate::scene::BACKGROUNDS {
            vars[SW_SVBGNO1 + index] = vars[SW_BG1NO + crate::scene::STRIDE * index];
        }
        for index in 0..crate::scene::CHARACTERS {
            vars[SW_SVCHANO1 + index] = vars[SW_CHA1NO + crate::scene::STRIDE * index];
        }
        vars.work.copy_within(3200..3217, 2034);
        vars.work.copy_within(3220..3237, 2051);

        machine.threads[id] = Some(thread);
        Ok(())
    }
}

/// The thread that tells the story, which the scripts name.
fn story_thread(vars: &Vars, machine: &Machine) -> Option<usize> {
    let id = (vars[SW_MAINTHDP] & i32::MAX) as usize;
    let thread: &Thread = machine.threads.get(id)?.as_ref()?;
    STORY_GROUPS.contains(&thread.group).then_some(id)
}

/// What the game remembers across saves.
pub struct Save {
    system: Vec<u8>,
    gap: Vec<u8>,
    /// From the newest on.
    pub quick: [Option<Entry>; SLOTS],
    // Empty records can contain data outside the known layout. Preserve
    // those bytes at their physical offsets until a slot is actually used.
    inactive: Vec<(usize, Vec<u8>)>,
    suffix: Vec<u8>,
    pub full: [Option<Entry>; SLOTS],
    /// The story as of the last line, for the next save.
    pub working: Option<Entry>,
    /// The screen at the last line.
    pub picture: Option<Arc<Vec<Draw>>>,
}

impl Default for Save {
    fn default() -> Self {
        Self {
            system: vec![0; SYSTEM],
            gap: vec![0; GAP],
            quick: [const { None }; SLOTS],
            inactive: Vec::new(),
            suffix: Vec::new(),
            full: [const { None }; SLOTS],
            working: None,
            picture: None,
        }
    }
}

fn bit(data: &[u8], index: usize) -> bool {
    data.get(index / 8)
        .is_some_and(|byte| byte >> (index % 8) & 1 != 0)
}

fn set_bit(data: &mut [u8], index: usize, value: bool) {
    if let Some(byte) = data.get_mut(index / 8) {
        *byte = *byte & !(1 << (index % 8)) | u8::from(value) << (index % 8);
    }
}

/// The flag of a line, counted over all scripts.
fn line(script: usize, line: usize) -> Option<usize> {
    let count = usize::from(*LINES.get(script)?);
    let before: usize = LINES[..script]
        .iter()
        .map(|count| usize::from(*count))
        .sum();
    (line < count).then_some(before + line)
}

/// How much of a whole was seen.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Progress {
    pub seen: usize,
    pub all: usize,
}

/// What the player knows of a tip.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TipState {
    pub unlocked: bool,
    pub new: bool,
    pub unread: bool,
}

impl Save {
    pub fn read(data: &[u8]) -> Result<Self> {
        ensure!(data.len() >= SIZE, "{FILE} is cut off");
        let mut inactive = Vec::new();
        let mut slots = |base: usize| {
            std::array::from_fn(|slot| {
                let at = base + slot * ENTRY;
                let record = &data[at..at + ENTRY];
                if record[0] == 0 {
                    if record.iter().any(|&b| b != 0) {
                        inactive.push((at, record.to_vec()));
                    }
                    None
                } else {
                    Some(Entry {
                        data: record.to_vec(),
                        picture: None,
                    })
                }
            })
        };
        let gap = SYSTEM + SLOTS * ENTRY;
        let full = gap + GAP;
        Ok(Self {
            system: data[..SYSTEM].to_vec(),
            gap: data[gap..full].to_vec(),
            quick: slots(SYSTEM),
            full: slots(full),
            inactive,
            suffix: data[SIZE..].to_vec(),
            ..Default::default()
        })
    }

    pub fn write(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(SIZE + self.suffix.len());
        out.extend(&self.system);
        for (bank, slots) in [&self.quick, &self.full].into_iter().enumerate() {
            if bank == 1 {
                out.extend(&self.gap);
            }
            for entry in slots {
                match entry {
                    Some(entry) => out.extend(&entry.data),
                    None => out.resize(out.len() + ENTRY, 0),
                }
            }
        }
        for (at, record) in &self.inactive {
            if out[*at] == 0 {
                out[*at..*at + ENTRY].copy_from_slice(record);
            }
        }
        out.extend(&self.suffix);
        out
    }

    /// Picture IDs use the physical slot even when quick saves have gaps.
    fn entries(&mut self) -> impl Iterator<Item = (u32, &mut Entry)> {
        self.quick
            .iter_mut()
            .chain(&mut self.full)
            .enumerate()
            .filter_map(|(slot, entry)| Some((slot as u32, entry.as_mut()?)))
    }

    pub fn write_pictures(&mut self) -> Vec<u8> {
        let shown = self.entries();
        pictures::write(shown.filter_map(|(slot, entry)| {
            let date = entry.date();
            Some((slot, date, entry.picture.as_ref()?))
        }))
    }

    /// Gives the saves their pictures. One of another date belongs to a save that is gone.
    pub fn read_pictures(&mut self, data: &[u8]) -> Result<()> {
        let pictures = pictures::read(data)?;
        for (slot, entry) in self.entries() {
            let date = entry.date();
            let own = |picture: &&Picture| (picture.slot, picture.date) == (slot, date);
            entry.picture = pictures.iter().find(own).map(|own| own.draws.clone());
        }
        Ok(())
    }

    /// Copies the shared words and flags that outlive a game into the system data.
    pub fn store_system(&mut self, vars: &Vars) {
        let mut part = Vec::new();
        write_vars(&mut part, vars, &SYSTEM_FLAGS, &SYSTEM_WORDS);
        self.system[VARS..VARS + part.len()].copy_from_slice(&part);
    }

    pub fn load_system(&self, vars: &mut Vars) -> Result<()> {
        read_vars(&self.system, VARS, vars, &SYSTEM_FLAGS, &SYSTEM_WORDS)
    }

    /// Saves the last line into a slot.
    pub fn store(&mut self, slot: usize, time: Time) -> bool {
        let (Some(entry), Some(slot)) = (&self.working, self.full.get_mut(slot)) else {
            return false;
        };
        let mut entry = entry.clone();
        entry.stamp(time);
        entry.picture = self.picture.clone();
        *slot = Some(entry);
        true
    }

    /// Adds a quick save, for which the oldest one makes room.
    pub fn store_quick(&mut self, time: Time) -> bool {
        let Some(entry) = &self.working else {
            return false;
        };
        let mut entry = entry.clone();
        entry.stamp(time);
        entry.picture = self.picture.clone();
        let end = self
            .quick
            .iter()
            .position(Option::is_none)
            .unwrap_or(SLOTS - 1);
        self.quick[..=end].rotate_right(1);
        self.quick[0] = Some(entry);
        true
    }

    pub fn line_read(&self, script: usize, number: usize) -> bool {
        line(script, number).is_some_and(|line| bit(&self.system[READ], line))
    }

    pub fn set_line_read(&mut self, script: i32, number: i32) {
        if let Some(line) = line(script as usize, number as usize) {
            set_bit(&mut self.system[READ], line, true);
        }
    }

    pub fn lines(&self) -> Progress {
        let lines = STORY
            .flat_map(|script| (0..usize::from(LINES[script])).map(move |line| (script, line)));
        lines.fold(Progress::default(), |progress, (script, line)| Progress {
            seen: progress.seen + usize::from(self.line_read(script, line)),
            all: progress.all + 1,
        })
    }

    pub fn picture(&self, flag: usize) -> bool {
        bit(&self.system[PICTURES], flag)
    }

    pub fn unlock_picture(&mut self, flag: i32) {
        set_bit(&mut self.system[PICTURES], flag as usize, true);
    }

    pub fn pictures(&self) -> Progress {
        let mut flags = ALBUM_FLAGS.iter().copied().flatten();
        flags
            .by_ref()
            .fold(Progress::default(), |progress, flag| Progress {
                seen: progress.seen + usize::from(self.picture((*flag).into())),
                all: progress.all + 1,
            })
    }

    pub fn track(&self, track: usize) -> bool {
        self.system[TRACKS]
            .get(track)
            .is_some_and(|flag| *flag != 0)
    }

    pub fn unlock_track(&mut self, track: i32) {
        if let Some(flag) = self.system[TRACKS].get_mut(track as usize) {
            *flag = 1;
        }
    }

    pub fn tip(&self, tip: usize) -> TipState {
        let flag = |index: usize| bit(&self.system[TIPS], 3 * tip + index);
        TipState {
            unlocked: flag(0),
            new: !flag(1),
            unread: !flag(2),
        }
    }

    pub fn set_tip(&mut self, tip: usize, state: TipState) {
        let flags = [state.unlocked, !state.new, !state.unread];
        for (index, flag) in flags.into_iter().enumerate() {
            set_bit(&mut self.system[TIPS], 3 * tip + index, flag);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The offsets above only fit if the parts have the sizes of the original.
    #[test]
    fn parts_fill_an_entry() {
        assert_eq!(entry::VARIABLES + 4 * VARIABLES + 204, ENTRY);
    }

    #[test]
    fn sparse_slots_preserve_picture_ids_empty_record_bytes_and_suffix() -> Result<()> {
        let mut bytes = vec![0u8; SIZE];
        let full = SYSTEM + SLOTS * ENTRY + GAP;
        bytes[SYSTEM + 10] = 0xBC;
        bytes[SYSTEM + 4 * ENTRY] = 1;
        bytes[full - 1] = 0x55;
        bytes[full + 1] = 0xAA;
        bytes[SIZE - ENTRY] = 1;
        bytes.extend([1, 2, 3, 4]);
        let mut save = Save::read(&bytes)?;
        assert_eq!(save.write(), bytes);
        assert!(save.quick[0].is_none());
        let slot = save.quick[4].as_mut().unwrap();
        slot.picture = Some(Arc::new(Vec::new()));
        let data = save.write_pictures();
        assert_eq!(pictures::read(&data)?[0].slot, 4);
        let mut save = Save::read(&bytes)?;
        save.read_pictures(&data)?;
        assert!(save.quick[4].as_ref().unwrap().picture.is_some());
        save.working = save.full[SLOTS - 1].clone();
        assert!(save.store_quick([2026, 1, 1, 0, 0, 0, 4]));
        assert!(save.quick[0].is_some());
        assert!(save.quick[4].as_ref().unwrap().picture.is_some());
        assert_eq!(&save.write()[SYSTEM + ENTRY..], &bytes[SYSTEM + ENTRY..]);
        Ok(())
    }

    #[test]
    fn malformed_thread_does_not_change_the_running_story() -> Result<()> {
        let mut machine = Machine::new(1);
        let id = machine.create(4, 0, 18)?;
        let mut vars = Vars::default();
        vars[SW_MAINTHDP] = id as i32;
        let saved = Entry::capture(&vars, &machine).unwrap();
        vars[SW_TITLE] = 53;
        vars.flags[50] = 1;
        let original = vars.clone();
        let fields = machine.threads[id].as_ref().unwrap().fields;
        for (offset, value) in [
            (entry::THREAD + 4, 3 << 16),
            (entry::THREAD + 4, (4 << 16) + BUFFERS as i32),
            (entry::THREAD + 16, -1),
            (entry::THREAD + 28, CALL_DEPTH as i32 + 1),
            (entry::RETURNS + 4, -1),
        ] {
            let mut damaged = saved.clone();
            damaged.data[entry::THREAD + 28] = 1;
            damaged.data[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
            assert!(damaged.restore(&mut vars, &mut machine).is_err());
            assert_eq!(vars.work, original.work);
            assert_eq!(vars.flags, original.flags);
            assert_eq!(machine.threads[id].as_ref().unwrap().fields, fields);
        }
        Ok(())
    }
}
