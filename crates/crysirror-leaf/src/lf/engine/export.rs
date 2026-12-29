// SPDX-License-Identifier: MPL-2.0
//! ToHeart2 PC, GM_Save.cpp SAVE_STRUCT and GM_Avg.cpp AVG_SetSaveData.
//! Build an owned Win32 record before publishing anything to the save mount.

use super::{
    Arc, Call, Engine, Game, Live, Machine, Names, Program, Wait, days, functions, original, text,
};
use crate::{image::Image, lf::program::Step};
use anyhow::{Context, Result, bail, ensure};
use crysirror_core::service::{CivilTime, civil_weekday};
use encoding_rs::SHIFT_JIS;

#[derive(Default)]
struct Record(Vec<u8>);

impl Record {
    fn zero(&mut self, bytes: usize) {
        self.0.resize(self.0.len() + bytes, 0);
    }

    fn align(&mut self, size: usize) {
        self.0.resize(self.0.len().next_multiple_of(size), 0);
    }

    fn words(&mut self, values: &[i32]) {
        self.align(4);
        self.0.extend(values.iter().flat_map(|v| v.to_le_bytes()));
    }

    fn short(&mut self, value: i32) -> Result<()> {
        self.align(2);
        self.0.extend(i16::try_from(value)?.to_le_bytes());
        Ok(())
    }

    fn string(&mut self, value: &str, size: usize) -> Result<()> {
        let (bytes, _, bad) = SHIFT_JIS.encode(value);
        ensure!(
            !bad && !bytes.contains(&0) && bytes.len() < size,
            "invalid or oversized Shift-JIS field ({size} bytes)"
        );
        self.0.extend_from_slice(&bytes);
        self.zero(size - bytes.len());
        Ok(())
    }

    fn header(&mut self, state: &Live, time: CivilTime, thumb: &Image) -> Result<()> {
        let [w, h] = original::SMALL;
        ensure!(
            thumb.width == w as u32 && thumb.height == h as u32 && thumb.rgba.len() == w * h * 4,
            "expected an 80x60 RGBA thumbnail"
        );
        let weekday =
            civil_weekday(time.year, time.month, time.day).context("invalid local date")?;
        ensure!(
            time.hour < 24 && time.minute < 60 && time.second < 60 && time.millisecond < 1000,
            "invalid local time"
        );
        let date = state.date();
        let part = u8::try_from(state.flags[days::PART])?;
        self.words(&[
            original::VERSION,
            date.month << 16 | date.day << 8 | i32::from(part),
        ]);
        for word in [
            u16::try_from(time.year)?,
            time.month.into(),
            weekday.into(),
            time.day.into(),
            time.hour.into(),
            time.minute.into(),
            time.second.into(),
            time.millisecond,
        ] {
            self.0.extend(word.to_le_bytes());
        }
        let line = if state.wait == Some(Wait::Map) {
            "　ＭＡＰ選択".to_owned()
        } else {
            let raw = state.page.as_ref().map_or("", |p| p.text.as_str());
            text::plain(&text::parse(raw))
        };
        // The PC copies 18 bytes. Stop at a complete character.
        let mut prefix = String::new();
        for ch in line.lines().next().unwrap_or_default().chars() {
            prefix.push(ch);
            if SHIFT_JIS.encode(&prefix).0.len() > 18 {
                prefix.pop();
                break;
            }
        }
        self.string(&prefix, 32)?;
        for pixel in thumb.rgba.chunks_exact(4) {
            self.0.extend([pixel[2], pixel[1], pixel[0]]);
        }
        Ok(())
    }

    fn scene(&mut self, state: &Live, game: &Game) -> Result<()> {
        let stage = &state.stage;
        let scene = &stage.scene;
        ensure!(
            scene.bitmaps.is_empty() && stage.chips.is_none(),
            "native export of animated backgrounds and chip scenes is unavailable"
        );
        ensure!(
            stage.shake.is_none()
                && stage.acts.is_empty()
                && stage.change.is_none()
                && stage.curtain.is_none()
                && stage.flash.is_none()
                && stage.flare.is_none()
                && stage.warp.is_none()
                && stage.drowning.is_none()
                && stage.stains.is_none()
                && stage.noises.is_empty(),
            "active scene effect cannot be exported"
        );
        ensure!(
            state.coming.is_empty()
                && state.going.is_empty()
                && state.notes.values().all(|n| n.text.is_empty()),
            "pending characters or text overlays cannot be exported"
        );
        self.words(&[0; 4]); // no persistent shake
        let (back, event) = state.back.unwrap_or((-1, 0));
        let [x, y, w, h] = scene.view.to.map(|v| v as i32);
        let noise = stage.grain.to[0] as i32;
        let then = state
            .background_tone
            .context("missing original background tone")?;
        self.words(&[
            back,
            x,
            y,
            w,
            h,
            event,
            0,
            i32::from(noise != 0),
            noise,
            0,
            i32::from([w, h] != [800, 600]),
            0,
            state.tone,
            then,
            state.tone_characters.unwrap_or(-1),
            state.tone_back.unwrap_or(-1),
            state.rainy.into(),
        ]);
        ensure!(
            scene.characters.len() <= original::CHARACTERS,
            "too many characters"
        );
        let mut columns = [[0; original::CHARACTERS]; 7];
        for (index, ch) in scene.characters.iter().enumerate() {
            let pose = ch
                .picture
                .name
                .strip_prefix(&format!("c{:03}", ch.who))
                .and_then(|s| s.strip_suffix(".tga"))
                .context("unknown character picture")?
                .parse::<i32>()?;
            let place = game
                .profile()
                .places
                .iter()
                .position(|&offset| ch.x == 400.0 + offset as f32)
                .context("character outside a native position")?;
            ensure!(ch.scale == 1.0, "scaled character");
            for (column, value) in columns.iter_mut().zip([
                1,
                ch.who,
                pose,
                place as i32,
                ch.layer,
                ch.light,
                ch.alpha,
            ]) {
                column[index] = value;
            }
        }
        for column in columns {
            self.words(&column);
        }
        Ok(())
    }

    fn message(&mut self, state: &Live, previous: &str, add: u8) -> Result<()> {
        let choice = matches!(state.wait, Some(Wait::Choice(_)));
        let leads = state.wait == Some(Wait::Choice(None));
        let choices = &state.choices;
        ensure!(
            choice != choices.is_empty() && choices.len() <= original::CHOICES,
            "invalid or unfinished native choice list"
        );
        // AVG_SetLoadDataNovelMessage recomputes the counters. It needs
        // the history before the pending AddMessage2, without key stops.
        self.0.extend([u8::from(state.page.is_some()), 0, 0]);
        self.zero(5);
        self.0.extend([add, 1, if choice { 5 } else { 3 }]);
        self.zero(7);
        self.string(&previous.replace("\\k", ""), 1024)?;
        self.words(&[choice.into(), leads.into(), choices.len() as i32]);
        for item in choices {
            ensure!(
                item.script.is_some() == leads,
                "choice target type mismatch"
            );
            let text = item.native.as_ref().map_or(&item.text, |(raw, _)| raw);
            self.string(text, 256)?;
        }
        self.zero((original::CHOICES - choices.len()) * 256);
        for item in choices {
            // Escript.cpp LoadScript appends the extension itself.
            let target = item.script.as_deref().unwrap_or_default();
            let stem = target
                .strip_suffix(".sdt")
                .or_else(|| target.strip_suffix(".SDT"))
                .unwrap_or(target);
            ensure!(!leads || !stem.is_empty(), "empty choice target");
            self.string(stem, 8)?;
        }
        self.zero((original::CHOICES - choices.len()) * 8);
        for column in 0..2 {
            for choice in choices {
                let bytes = choice.native.as_ref().map_or([0xff, 0], |(_, pair)| *pair);
                self.0.push(bytes[column]);
            }
            self.zero(original::CHOICES - choices.len());
        }
        Ok(())
    }

    fn effects(&mut self, state: &Live) -> Result<()> {
        let stage = &state.stage;
        if let Some(weather) = &stage.weather {
            ensure!(!weather.ending(), "weather is ending");
            let target = weather.target();
            self.words(&[1, 1, target.wind, target.speed, target.amount]);
        } else {
            self.words(&[0; 5]);
        }
        if let Some(waves) = stage.waves {
            self.words(&[1, waves.water.into(), waves.strength.to[0] as i32]);
        } else {
            self.words(&[0; 3]);
        }
        let mut music = [[0; original::STREAMS]; 4];
        if let Some((piece, volume, looping)) = state.music {
            for (column, value) in music.iter_mut().zip([piece, 1, looping.into(), volume]) {
                column[0] = value;
            }
        }
        for column in music {
            self.words(&column);
        }
        let mut sounds = [[0; original::SOUNDS]; 4];
        for (&channel, &(sound, volume)) in &state.loops {
            ensure!(
                (0..original::SOUNDS as i32).contains(&channel),
                "unsupported sound channel {channel}"
            );
            for (column, value) in sounds.iter_mut().zip([1, sound, 1, volume]) {
                column[channel as usize] = value;
            }
        }
        for column in sounds {
            self.words(&column);
        }
        ensure!(
            state
                .voice_volumes
                .keys()
                .all(|v| (0..original::VOICES as i32).contains(v)),
            "unsupported voice channel"
        );
        for index in 0..original::VOICES as i32 {
            self.short(*state.voice_volumes.get(&index).unwrap_or(&256))?;
        }
        self.short(state.script_volume)?;
        let [r, g, b, _] = stage.light.to.map(|v| v as i32);
        self.words(&[r, g, b, -1, state.voice_scene.unwrap_or(-1)]);
        Ok(())
    }

    fn map(&mut self, state: &Live) -> Result<()> {
        let events = &state.map;
        ensure!(
            events.len() <= original::MEETINGS,
            "too many native map events"
        );
        for event in events {
            self.words(&[event.who, event.place, event.clothes]);
            let mut script = event.script.clone();
            if !script.is_empty() && !script.to_ascii_lowercase().ends_with(".sdt") {
                script.push_str(".sdt");
            }
            self.string(&script, 32)?;
        }
        self.zero((original::MEETINGS - events.len()) * 44);
        self.words(&[
            events.len() as i32,
            if state.wait == Some(Wait::Map) { 3 } else { 0 },
        ]);
        Ok(())
    }

    fn bitmaps(&mut self, state: &Live, game: &Game) -> Result<()> {
        let slots = &state.stage.slots;
        ensure!(
            slots
                .keys()
                .all(|i| (0..original::SLOTS as i32).contains(i)),
            "invalid native bitmap index"
        );
        for number in 0..original::SLOTS as i32 {
            let Some(bitmap) = slots.get(&number) else {
                self.zero(132);
                continue;
            };
            ensure!(
                bitmap.reel.is_none() && bitmap.movie.is_none() && bitmap.playing.is_none(),
                "animated slot {number} cannot be exported"
            );
            let slot = state
                .native_slots
                .get(&number)
                .context("missing native bitmap parameters")?;
            ensure!(
                !slot.film && slot.depth <= 3,
                "unsupported native bitmap format"
            );
            let mut part = slot.part;
            let mut size = slot.size;
            if bitmap.part.is_none() {
                let [w, h] = game
                    .dimensions(&bitmap.picture)
                    .context("bitmap dimensions are not ready")?;
                part = [0, 0, w, h];
                if bitmap.size.is_none() {
                    size = [w, h];
                }
            }
            self.string(&slot.name, 32)?;
            self.words(&[slot.tone]);
            self.string(&slot.curves, 32)?;
            self.string(&slot.folder, 8)?;
            self.0.extend([1, slot.shown.into(), 0]);
            let [mode, strength] = slot.blend;
            self.words(&[mode | (strength << 16), slot.mirror]);
            self.short(slot.chroma)?;
            self.0.push(slot.brightness);
            for light in slot.light {
                self.0.push(light.try_into()?);
            }
            self.0.extend([slot.depth, 0, slot.layer.try_into()?]);
            self.words(&[slot.key]);
            let [cx, cy, zoom] = slot.zoom;
            for value in slot
                .at
                .into_iter()
                .chain(size)
                .chain(part)
                .chain([zoom, 0, cx, cy])
            {
                self.short(value)?;
            }
            self.words(&[0]); // no movie handle
        }
        self.words(&state.skip_to.map_or([0, 0], |d| [d.month, d.day]));
        Ok(())
    }
}

impl Engine {
    // The PC re-enters the waiting call with its per-opcode latch cleared.
    fn native_wait(&self) -> Result<(usize, &str, u8)> {
        if self.state.wait == Some(Wait::Map) {
            return Ok((0, "", 0));
        }
        let pc = self
            .machine
            .call_at
            .context("story has no native wait address")?;
        let (step, next) = self.program.step(pc)?;
        ensure!(next == self.machine.at, "changed native wait address");
        let Step::Function(number, arguments) = step else {
            bail!("missing native call")
        };
        let call = functions::by_number(number)
            .context("unknown native call")?
            .call;
        let args = self.arguments(&arguments)?;
        let page = self.state.page.as_ref().map_or("", |p| p.text.as_str());
        let (previous, add) = match (&self.state.wait, call) {
            (Some(Wait::Page), Call::SetMessage2 | Call::AddMessage2) => {
                let current = self.fill(args.text(0));
                let previous = if page == current {
                    ""
                } else {
                    ensure!(call == Call::AddMessage2, "changed native message");
                    page.strip_suffix(&current)
                        .and_then(|s| s.strip_suffix("\\k"))
                        .context("missing native message prefix")?
                };
                (previous, args.int(1) as u8)
            }
            (Some(Wait::Choice(Some(reg))), Call::SetSelect) if *reg == args.result(0) => (page, 0),
            (Some(Wait::Choice(None)), Call::SetSelectEx) => (page, 0),
            _ => bail!("unsupported native wait at {}", self.machine.position()),
        };
        Ok((pc, previous, add))
    }

    pub(in crate::lf) fn original_snapshot(&self) -> Result<Snapshot> {
        ensure!(
            self.can_save() && self.machine.sound() && self.state.flags.len() == original::FLAGS,
            "no exportable story"
        );
        let (pc, previous, add) = self.native_wait()?;
        Ok(Snapshot {
            machine: self.machine.clone(),
            program: self.program.clone(),
            names: self.names.clone(),
            state: self.state.clone(),
            pc,
            previous: previous.to_owned(),
            add,
        })
    }
}

/// No live VM, storage capability or output device goes to the encoder.
pub(in crate::lf) struct Snapshot {
    machine: Machine,
    program: Arc<Program>,
    names: Names,
    state: Live,
    pc: usize,
    previous: String,
    add: u8,
}

impl Snapshot {
    pub(in crate::lf) fn encode(
        &self,
        game: &Game,
        time: CivilTime,
        thumb: &Image,
    ) -> Result<Vec<u8>> {
        let mut out = Record::default();
        let machine = &self.machine;
        out.header(&self.state, time, thumb)?;
        for index in 0..original::BLOCKS {
            let address = self.program.block(index as u8).map_or(0, |place| place + 1);
            out.words(&[address.try_into()?]);
        }
        out.words(&machine.stack);
        out.zero((original::STACK - machine.stack.len()) * 4);
        out.words(&machine.registers);
        // No live clocks or process pointer crosses the storage boundary.
        out.words(&[
            self.pc.try_into()?,
            machine.stack.len() as i32,
            0,
            0,
            0,
            0,
            i32::from(self.state.wait != Some(Wait::Map)),
        ]);
        out.string(&format!("{}.sdt", machine.script), 64)?;
        let mut blocks = machine.blocks.context("missing original script blocks")?;
        if self.state.wait == Some(Wait::Map) {
            blocks[0] = -1;
        }
        out.words(&blocks);
        out.words(&self.state.flags);
        out.scene(&self.state, game)?;
        out.message(&self.state, &self.previous, self.add)?;
        out.effects(&self.state)?;
        out.map(&self.state)?;
        out.bitmaps(&self.state, game)?;
        let names = &self.names;
        for name in [
            &names.family,
            &names.family_reading,
            &names.given,
            &names.given_reading,
            &names.nick,
            &names.nick_reading,
        ] {
            out.string(name, text::NAME * 2 + 1)?;
        }
        out.align(4);
        ensure!(
            out.0.len() == original::STORY_SIZE,
            "wrong native story record size {}",
            out.0.len()
        );
        Ok(out.0)
    }
}
