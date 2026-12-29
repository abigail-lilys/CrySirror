// SPDX-License-Identifier: MPL-2.0
//! What the original program of *ToHeart2* writes next to itself, for the PC: its saves
//! `save_00.sav` to `save_99.sav`, and `Sys.sav` with what all stories share. Both are
//! plain memory of a 32-bit program, so that numbers lie on multiples of their size.
//! The player can export compatible story waits and native system progress.

use super::{
    days::Date,
    text::{NAME, Names},
};
use crate::{bytes, image::Image};
use anyhow::{Context, Result, ensure};
use std::collections::BTreeSet;

pub(super) const STORY_SIZE: usize = 30_952;
pub(super) const VERSION: i32 = 1;
pub(super) const SMALL: [usize; 2] = [80, 60];
pub(super) const BLOCKS: usize = 256;
pub(super) const STACK: usize = 512;
pub(super) const REGISTERS: usize = 50;
pub(super) const FLAGS: usize = 1024;
pub(super) const CHARACTERS: usize = 8;
pub(super) const CHOICES: usize = 8;
pub(super) const STREAMS: usize = 4;
pub(super) const SOUNDS: usize = 12;
pub(super) const VOICES: usize = 100;
pub(super) const MEETINGS: usize = 16;
pub(super) const SLOTS: usize = 32;

/// Reads numbers from their places.
struct Memory<'a> {
    data: &'a [u8],
    at: usize,
}

impl<'a> Memory<'a> {
    fn raw(&mut self, length: usize) -> Result<&'a [u8]> {
        let out = bytes::slice(self.data, self.at, length)?;
        self.at += length;
        Ok(out)
    }

    fn byte(&mut self) -> Result<u8> {
        Ok(self.raw(1)?[0])
    }

    fn short(&mut self) -> Result<i32> {
        self.at = self.at.next_multiple_of(2);
        let raw = self.raw(2)?;
        Ok(i16::from_le_bytes([raw[0], raw[1]]).into())
    }

    fn int(&mut self) -> Result<i32> {
        self.at = self.at.next_multiple_of(4);
        let raw = self.raw(4)?;
        Ok(i32::from_le_bytes([raw[0], raw[1], raw[2], raw[3]]))
    }

    fn ints<const COUNT: usize>(&mut self) -> Result<[i32; COUNT]> {
        let mut out = [0; COUNT];
        for value in &mut out {
            *value = self.int()?;
        }
        Ok(out)
    }

    fn shorts<const COUNT: usize>(&mut self) -> Result<[i32; COUNT]> {
        let mut out = [0; COUNT];
        for value in &mut out {
            *value = self.short()?;
        }
        Ok(out)
    }

    /// Text up to its end, in a field of this length.
    fn text(&mut self, length: usize) -> Result<String> {
        let raw = self.raw(length)?;
        let end = raw.iter().position(|byte| *byte == 0).unwrap_or(length);
        Ok(encoding_rs::SHIFT_JIS.decode(&raw[..end]).0.into_owned())
    }

    fn date(&mut self) -> Result<Date> {
        let [month, day] = self.ints()?;
        Ok(Date { month, day })
    }
}

/// What a list of saves shows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Head {
    pub date: Date,
    /// Year, month, day, hour, minute and second.
    pub time: [u16; 6],
    pub line: String,
    pub picture: Image,
}

impl Head {
    fn read(memory: &mut Memory) -> Result<Self> {
        let version = memory.int()?;
        ensure!(version == VERSION, "an original save of version {version}");
        let when = memory.int()?;
        let date = Date {
            month: when >> 16,
            day: when >> 8 & 0xff,
        };
        let raw = memory.raw(16)?;
        let part = |index: usize| u16::from_le_bytes([raw[index * 2], raw[index * 2 + 1]]);
        // The third is the day of the week, and the last one counts milliseconds.
        let time = [0, 1, 3, 4, 5, 6].map(part);
        let line = memory.text(32)?;
        let [width, height] = SMALL;
        let pixels = memory.raw(width * height * 3)?.chunks_exact(3);
        let rgba = pixels.flat_map(|pixel| [pixel[2], pixel[1], pixel[0], 255]);
        let picture = Image {
            width: width as u32,
            height: height as u32,
            rgba: rgba.collect(),
        };
        Ok(Self {
            date,
            time,
            line,
            picture,
        })
    }

    /// Only the first part of a file is needed.
    pub fn parse(data: &[u8]) -> Result<Self> {
        Self::read(&mut Memory { data, at: 0 })
    }
}

/// The length of the first part of a save.
pub const HEAD: usize = 8 + 16 + 32 + SMALL[0] * SMALL[1] * 3;

/// Numbers mean here what they mean in the functions of scripts that set them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Character {
    pub who: i32,
    pub pose: i32,
    pub place: i32,
    pub layer: i32,
    pub light: i32,
    pub alpha: i32,
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Slot {
    pub number: i32,
    pub name: String,
    pub folder: String,
    /// Whether it is a film of the engine's own format.
    pub film: bool,
    /// 0 has the colours of the background, 1 those of characters, others these curves.
    pub tone: i32,
    pub curves: String,
    pub chroma: i32,
    pub brightness: u8,
    pub depth: u8,
    pub shown: bool,
    pub blend: [i32; 2],
    pub mirror: i32,
    pub light: [i32; 3],
    pub rounds: i32,
    pub layer: i32,
    pub key: i32,
    /// Place, size on the screen, and the part.
    pub at: [i32; 2],
    pub size: [i32; 2],
    pub part: [i32; 4],
    /// A point and how much more than all of it.
    pub zoom: [i32; 3],
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Meeting {
    pub who: i32,
    pub place: i32,
    pub clothes: i32,
    pub script: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Save {
    pub head: Head,
    /// The machine: its script, place, registers and stack.
    pub script: String,
    pub at: usize,
    pub registers: Vec<i32>,
    pub stack: Vec<i32>,
    /// Current and previous script block numbers.
    pub blocks: [i32; 2],
    pub flags: Vec<i32>,
    /// Direction, size and kind of shaking without end.
    pub shake: Option<[i32; 3]>,
    pub back: i32,
    pub event: i32,
    pub view: [i32; 4],
    pub zoomed: bool,
    pub noise: Option<i32>,
    /// Now, and when the background came.
    pub tone: [i32; 2],
    pub tone_characters: i32,
    pub tone_back: i32,
    pub rainy: bool,
    pub characters: Vec<Character>,
    /// Text that was there before the current instruction.
    pub text: String,
    /// Choices with the scripts that they lead to, if they do.
    pub choices: Vec<(String, Option<String>)>,
    /// Legacy flag number and value for each choice, as stored.
    pub choice_flags: Vec<[u8; 2]>,
    /// Kind, wind, speed and amount.
    pub weather: Option<[i32; 4]>,
    /// Kind and strength.
    pub waves: Option<[i32; 2]>,
    /// Stream, piece, whether it repeats, and volume.
    pub music: Vec<[i32; 4]>,
    /// Channel, sound and volume of those that repeat.
    pub sounds: Vec<[i32; 3]>,
    pub voices: Vec<i32>,
    pub voice: i32,
    pub fade: [i32; 3],
    pub voice_scene: [i32; 2],
    pub map: Option<Vec<Meeting>>,
    /// Events already scheduled before the map opens.
    pub scheduled: Vec<Meeting>,
    pub slots: Vec<Slot>,
    pub skip_to: Option<Date>,
    pub names: Names,
}

impl Save {
    pub fn parse(data: &[u8]) -> Result<Self> {
        ensure!(
            data.len() == STORY_SIZE,
            "unexpected ToHeart2 slot length {}",
            data.len()
        );
        let memory = &mut Memory { data, at: 0 };
        let head = Head::read(memory)?;
        memory.at += BLOCKS * 4;
        let stack: [i32; STACK] = memory.ints()?;
        let registers: [i32; REGISTERS] = memory.ints()?;
        let [at, depth] = memory.ints()?;
        // Three clocks, a pointer, and what the machine was doing.
        memory.ints::<4>()?;
        let busy = memory.byte()?;
        memory.raw(3)?;
        let stack = usize::try_from(depth)
            .ok()
            .and_then(|depth| stack.get(..depth));
        let stack = stack.context("a stack that is too deep")?.to_vec();
        let script = memory.text(64)?;
        // The current block and the one before.
        let blocks = memory.ints()?;
        let flags = memory.ints::<FLAGS>()?.to_vec();
        let [shakes, direction, size, kind] = memory.ints()?;
        let [back, x, y, w, h, event, _effect, noisy, noise] = memory.ints()?;
        let [
            _fade,
            zoom,
            _scope,
            tone,
            tone_then,
            tone_characters,
            tone_back,
            wet,
        ] = memory.ints()?;
        let mut columns = [[0; CHARACTERS]; 7];
        for column in &mut columns {
            *column = memory.ints()?;
        }
        let characters = (0..CHARACTERS).filter(|index| columns[0][*index] != 0);
        let characters = characters.map(|index| Character {
            who: columns[1][index],
            pose: columns[2][index],
            place: columns[3][index],
            layer: columns[4][index],
            light: columns[5][index],
            alpha: columns[6][index],
        });
        let characters = characters.collect();
        // How far the text was does not matter: it is there as a whole.
        memory.raw(3)?;
        memory.shorts::<2>()?;
        memory.raw(3)?;
        memory.shorts::<3>()?;
        let text = memory.text(1024)?;
        let [chooses, leads, count] = memory.ints()?;
        let mut texts = Vec::new();
        for _ in 0..CHOICES {
            texts.push(memory.text(256)?);
        }
        let mut choices = Vec::new();
        for text in texts {
            let script = memory.text(8)?;
            choices.push((text, (leads != 0).then_some(script)));
        }
        let flag_numbers = memory.raw(CHOICES)?;
        let flag_values = memory.raw(CHOICES)?;
        choices.truncate(if chooses != 0 {
            ensure!(
                (1..=CHOICES as i32).contains(&count),
                "invalid active choice count {count}"
            );
            count as usize
        } else {
            0
        });
        let choice_flags = (0..choices.len())
            .map(|i| [flag_numbers[i], flag_values[i]])
            .collect();
        let [falls, weather @ ..] = memory.ints::<5>()?;
        let [waves, kind_of_waves, strength] = memory.ints()?;
        let [pieces, modes, loops, volumes]: [[i32; STREAMS]; 4] = [
            memory.ints()?,
            memory.ints()?,
            memory.ints()?,
            memory.ints()?,
        ];
        // 0 is silence, and 4 is on its way to that.
        let plays = |index: &usize| pieces[*index] >= 0 && !matches!(modes[*index], 0 | 4);
        let music = (0..STREAMS).filter(plays);
        let music = music.map(|index| [index as i32, pieces[index], loops[index], volumes[index]]);
        let music = music.collect();
        let [there, numbers, repeats, levels]: [[i32; SOUNDS]; 4] = [
            memory.ints()?,
            memory.ints()?,
            memory.ints()?,
            memory.ints()?,
        ];
        let sounds = (0..SOUNDS).filter(|index| there[*index] != 0 && repeats[*index] != 0);
        let sounds = sounds.map(|index| [index as i32, numbers[index], levels[index]]);
        let sounds = sounds.collect();
        let voices = memory.shorts::<VOICES>()?.to_vec();
        let voice = memory.short()?;
        let fade = memory.ints()?;
        let voice_scene = memory.ints()?;
        let mut meetings = Vec::new();
        for _ in 0..MEETINGS {
            let [who, place, clothes] = memory.ints()?;
            let script = memory.text(32)?;
            meetings.push(Meeting {
                who,
                place,
                clothes,
                script,
            });
        }
        let [count, picks] = memory.ints()?;
        ensure!(
            (0..=MEETINGS as i32).contains(&count),
            "invalid map count {count}"
        );
        ensure!(
            busy == 1 || (busy == 0 && picks != 0),
            "unsupported LF execution state {busy}"
        );
        meetings.truncate(count as usize);
        let map = (picks != 0).then(|| std::mem::take(&mut meetings));
        let mut slots = Vec::new();
        for number in 0..SLOTS {
            slots.extend(slot(memory, number as i32)?);
        }
        let skip_to = memory.date()?;
        let mut name = || memory.text(NAME * 2 + 1);
        let names = Names {
            family: name()?,
            family_reading: name()?,
            given: name()?,
            given_reading: name()?,
            nick: name()?,
            nick_reading: name()?,
        };
        Ok(Self {
            head,
            script: script.rsplit(['\\', '/']).next().unwrap_or_default().into(),
            at: usize::try_from(at)?,
            registers: registers.to_vec(),
            stack,
            blocks,
            flags,
            shake: (shakes != 0).then_some([direction, size, kind]),
            back,
            event,
            view: [x, y, w, h],
            zoomed: zoom != 0,
            noise: (noisy != 0).then_some(noise),
            tone: [tone, tone_then],
            tone_characters,
            tone_back,
            rainy: wet != 0,
            characters,
            text,
            choices,
            choice_flags,
            weather: (falls != 0).then_some(weather),
            waves: (waves != 0).then_some([kind_of_waves, strength]),
            music,
            sounds,
            voices,
            voice,
            fade,
            voice_scene,
            map,
            scheduled: meetings,
            slots,
            skip_to: (skip_to.month != 0).then_some(skip_to),
            names,
        })
    }
}

fn slot(memory: &mut Memory, number: i32) -> Result<Option<Slot>> {
    memory.at = memory.at.next_multiple_of(4);
    let name = memory.text(32)?;
    let tone = memory.int()?;
    let curves = memory.text(32)?;
    let folder = memory.text(8)?;
    let [there, shown, kind] = [memory.byte()?, memory.byte()?, memory.byte()?];
    let blend = memory.int()?;
    let mirror = memory.int()?;
    let chroma = memory.short()?;
    let brightness = memory.byte()?;
    let light = [memory.byte()?, memory.byte()?, memory.byte()?].map(i32::from);
    let depth = memory.byte()?;
    let rounds = memory.byte()?.into();
    let layer = memory.byte()?.into();
    let key = memory.int()?;
    let [x, y, w, h, left, top, across, down, zoom, _roll, cx, cy] = memory.shorts()?;
    let _movie = memory.int()?;
    Ok((there != 0).then_some(Slot {
        number,
        name,
        folder,
        film: kind != 0,
        tone,
        curves,
        chroma,
        brightness,
        depth,
        shown: shown != 0,
        blend: [blend & 0xffff, blend >> 16 & 0xffff],
        mirror,
        light,
        rounds,
        layer,
        key,
        at: [x, y],
        size: [w, h],
        part: [left, top, across, down],
        zoom: [cx, cy, zoom],
    }))
}

const PICTURES: usize = 100_000;
const REPLAYS: usize = 16;
const SCRIPTS: usize = 1000;
const TEXTS: usize = 512;

/// `Sys.sav`: what all stories share.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Shared {
    /// Event pictures, by the names of their files without an ending.
    pub seen: BTreeSet<String>,
    pub replays: BTreeSet<i32>,
    pub flags: Vec<i32>,
    /// Numbers of the texts that were read, for each script in the program's own order.
    pub read: Vec<BTreeSet<i32>>,
}

/// The numbers of the bits that are set; the highest bit of a byte comes first.
fn bits(data: &[u8]) -> impl Iterator<Item = usize> {
    let set = |(index, byte): (usize, &u8)| {
        let byte = *byte;
        (0..8).filter_map(move |bit| (byte & 0x80 >> bit != 0).then_some(index * 8 + bit))
    };
    data.iter().enumerate().flat_map(set)
}

impl Shared {
    pub fn parse(data: &[u8]) -> Result<Self> {
        let memory = &mut Memory { data, at: 0 };
        ensure!(data.len() <= 1 << 20, "oversized LF Sys.sav");
        ensure!(
            data.len() >= SIZE
                || (data.len() >= READ_OFFSET && (data.len() - READ_OFFSET).is_multiple_of(ROW)),
            "incomplete LF Sys.sav bank"
        );
        let mut seen = BTreeSet::new();
        for letter in ['v', 'h'] {
            let raw = memory.raw(PICTURES / 8)?;
            seen.extend(bits(raw).map(|number| format!("{letter}{number:06}")));
        }
        let replays = memory.raw(REPLAYS)?.iter().enumerate();
        let replays = replays.filter(|(_, there)| **there == 1);
        let replays = replays.map(|(index, _)| index as i32).collect();
        let flags = memory.ints::<FLAGS>()?.to_vec();
        let mut read = Vec::new();
        for _ in 0..SCRIPTS {
            // It grows with the story.
            let Ok(raw) = memory.raw(TEXTS / 8) else {
                break;
            };
            read.push(bits(raw).map(|number| number as i32).collect());
        }
        Ok(Self {
            seen,
            replays,
            flags,
            read,
        })
    }
}

// GM_Avg.cpp uses separate offsets for each bank. The original writes
// all 1000 rows when it first records a script block.
const REPLAY_OFFSET: usize = 2 * (PICTURES / 8);
const FLAG_OFFSET: usize = REPLAY_OFFSET + REPLAYS;
const READ_OFFSET: usize = FLAG_OFFSET + FLAGS * 4;
const ROW: usize = TEXTS / 8;
const SIZE: usize = READ_OFFSET + SCRIPTS * ROW;
pub(super) const MUSIC: std::ops::Range<usize> = 128..168;

/// Coalesce marks by native byte while the preceding batch is pending.
/// The VM never hands a worker its live progress maps.
#[derive(Default)]
pub(super) struct Marks {
    bits: std::collections::BTreeMap<usize, u8>,
    pub(super) flags: bool,
}
impl Marks {
    pub(super) fn empty(&self) -> bool {
        !self.flags && self.bits.is_empty()
    }

    fn bit(&mut self, start: usize, count: usize, bit: i32) {
        if let Ok(bit) = usize::try_from(bit)
            && bit < count
        {
            *self.bits.entry(start + bit / 8).or_default() |= 0x80 >> (bit % 8);
        }
    }

    pub(super) fn picture(&mut self, name: &str) {
        let bank = match name.as_bytes().first() {
            Some(b'v') => 0,
            Some(b'h') => PICTURES / 8,
            _ => return,
        };
        if name.len() == 7
            && name[1..].bytes().all(|c| c.is_ascii_digit())
            && let Ok(n) = name[1..].parse()
        {
            self.bit(bank, PICTURES, n);
        }
    }

    pub(super) fn replay(&mut self, replay: i32) {
        if let Ok(i) = usize::try_from(replay)
            && i < REPLAYS
        {
            self.bits.insert(REPLAY_OFFSET + i, 1);
        }
    }

    pub(super) fn read(
        &mut self,
        tables: &super::tables::Tables,
        name: &str,
        blocks: impl IntoIterator<Item = i32>,
    ) {
        let number = super::engine::scenario(name);
        if let Some(index) = tables
            .scripts
            .iter()
            .take(SCRIPTS)
            .position(|&id| id == number)
        {
            for block in blocks {
                self.bit(READ_OFFSET + index * ROW, TEXTS, block);
            }
        }
    }

    pub(super) fn encode(self, base: &[u8], flags: &[i32]) -> Result<Vec<u8>> {
        ensure!(flags.len() == FLAGS, "invalid LF game flag count");
        let mut out = base.to_vec();
        out.resize(SIZE.max(out.len()), 0);
        for (offset, mask) in self.bits {
            if (REPLAY_OFFSET..FLAG_OFFSET).contains(&offset) {
                out[offset] = 1;
            } else {
                out[offset] |= mask;
            }
        }
        if self.flags {
            for (i, (bytes, &value)) in out[FLAG_OFFSET..READ_OFFSET]
                .chunks_exact_mut(4)
                .zip(flags)
                .enumerate()
            {
                let before = i32::from_le_bytes(bytes[..].try_into()?);
                if loaded_flag(i, before) != value {
                    bytes.copy_from_slice(&value.to_le_bytes());
                }
            }
        }
        Ok(out)
    }
}

// AVG_LoadGameFlag resets only these entries, not every non-boolean
// flag. Unrelated game counters remain signed words.
fn loaded_flag(index: usize, word: i32) -> i32 {
    match index {
        20..=22 | 81..=87 | 95 | 98 | 99 | 128..=168 => i32::from(word == 1),
        80 if word >= 10 => 0,
        _ => word,
    }
}

impl Shared {
    pub(super) fn apply(
        self,
        progress: &mut super::engine::Progress,
        scripts: &[String],
        tables: &super::tables::Tables,
    ) {
        progress.flags = self
            .flags
            .into_iter()
            .enumerate()
            .map(|(i, v)| loaded_flag(i, v))
            .collect();
        progress.seen.extend(self.seen);
        progress.replays.extend(self.replays);
        for (index, &piece) in MUSIC.zip(&tables.music) {
            if progress.flag(index) == 1 {
                progress.heard.insert(piece);
            } else {
                progress.heard.remove(&piece);
            }
        }
        // Morning, afternoon and other scripts can share a scenario ID.
        // The first matching table entry is authoritative in AVG_SetScenarioNo.
        for name in scripts {
            let number = super::engine::scenario(name);
            if let Some(row) = tables.scripts.iter().position(|&id| id == number)
                && let Some(read) = self.read.get(row).filter(|read| !read.is_empty())
            {
                progress.read.entry(name.clone()).or_default().extend(read);
            }
        }
    }

    // Only the client save mount can receive the result. Retain unknown
    // rows, unused replay bytes and any suffix supplied by this edition.
    pub(super) fn encode(
        base: &[u8],
        progress: &super::engine::Progress,
        tables: &super::tables::Tables,
    ) -> Result<Vec<u8>> {
        let mut marks = Marks {
            flags: true,
            ..Default::default()
        };
        for name in &progress.seen {
            marks.picture(name);
        }
        for &replay in &progress.replays {
            marks.replay(replay);
        }
        for (name, read) in &progress.read {
            marks.read(tables, name, read.iter().copied());
        }
        marks.encode(base, &progress.flags)
    }
}
