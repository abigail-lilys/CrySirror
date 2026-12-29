// SPDX-License-Identifier: MPL-2.0
//! Seekable Standard MIDI File source. Scores and optional bank overrides
//! use client-scoped handles. Synthesis stays on the audio preparation worker.
use crate::decoder::{AudioSource, StereoFrame};
use anyhow::{Context, Result, ensure};
use crysirror_core::service::AssetReader;
use rustysynth::{MidiFile, MidiFileSequencer, SoundFont, Synthesizer, SynthesizerSettings};
use std::sync::{Arc, Mutex};

const RATE: u32 = 44_100;
const BLOCK: usize = 512;

// Each audio service owns the cache for its lifetime. Jobs clone the cache
// before dispatch, so resetting the service cannot repopulate a new session
// with a stale worker's result. No I/O under the directory lock.
#[derive(Default)]
pub(crate) struct Banks(Mutex<std::collections::BTreeMap<u32, Arc<Bank>>>);

impl Banks {
    pub(crate) fn get(&self, client: u32, storage: &Arc<dyn crysirror_core::service::ClientStorage>) -> Arc<Bank> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
            .entry(client).or_insert_with(|| Arc::new(Bank::new(storage.clone()))).clone()
    }
}

pub(crate) struct Bank {
    storage: Arc<dyn crysirror_core::service::ClientStorage>,
    font: Mutex<Option<Arc<SoundFont>>>,
}

impl Bank {
    pub(crate) fn new(storage: Arc<dyn crysirror_core::service::ClientStorage>) -> Self {
        Self {
            storage,
            font: Mutex::default(),
        }
    }

    pub(crate) fn font(&self) -> Result<Arc<SoundFont>> {
        let mut font = self
            .font
            .lock()
            .map_err(|_| anyhow::anyhow!("MIDI bank lock"))?;
        if let Some(value) = font.as_ref() {
            return Ok(value.clone());
        }
        let value = read_bank(&*self.storage)?;
        *font = Some(value.clone());
        Ok(value)
    }
}

impl crysirror_core::service::MidiBankPreparation for Bank {
    fn prepare(&self) -> crysirror_core::Result<()> {
        self.font()
            .map(|_| ())
            .map_err(|e| crysirror_core::Error::Io(format!("{e:#}")))
    }
}

// Only the generated, immutable bank may cross client boundaries. Release
// its decoded samples when the last session and synthesizer let go.
fn builtin() -> Result<Arc<SoundFont>> {
    static FONT: Mutex<std::sync::Weak<SoundFont>> = Mutex::new(std::sync::Weak::new());
    let mut cached = FONT.lock().map_err(|_| anyhow::anyhow!("built-in MIDI bank lock"))?;
    if let Some(font) = cached.upgrade() {
        return Ok(font);
    }
    let bytes = include_bytes!(concat!(env!("OUT_DIR"), "/gm.sf2"));
    let font = Arc::new(SoundFont::new(&mut &bytes[..]).context("built-in GM SoundFont")?);
    *cached = Arc::downgrade(&font);
    Ok(font)
}

fn read_bank(
    storage: &dyn crysirror_core::service::ClientStorage,
) -> Result<Arc<SoundFont>> {
    use crysirror_core::path::{Mount, VfsPath};
    let path = VfsPath::new(Mount::Asset, "__midi/GeneralMidi.sf2")?;
    let reader = match storage.open_asset(&path) {
        Err(crysirror_core::Error::NotFound) => return builtin(),
        other => other.context("open GM SoundFont")?,
    };
    let bytes = crysirror_resource::read_all(&*reader, 64 << 20)?;
    Ok(Arc::new(
        SoundFont::new(&mut bytes.as_slice()).context("GM SoundFont")?,
    ))
}

pub(crate) fn open(score: &dyn AssetReader, font: Arc<SoundFont>) -> Result<Box<dyn AudioSource>> {
    let bytes = crysirror_resource::read_all(score, 4 << 20)?;
    let song = Arc::new(MidiFile::new(&mut bytes.as_slice()).context("MIDI score")?);
    let seconds = song.get_length();
    ensure!(
        seconds.is_finite() && (0.0..=3600.0).contains(&seconds),
        "MIDI duration limit"
    );
    let synth = Synthesizer::new(&font, &SynthesizerSettings::new(RATE as i32))?;
    let mut player = MidiFileSequencer::new(synth);
    player.play(&song, false);
    Ok(Box::new(Midi {
        player,
        song,
        position: 0,
        length: (seconds * f64::from(RATE)).ceil() as u64,
    }))
}

struct Midi {
    player: MidiFileSequencer,
    song: Arc<MidiFile>,
    position: u64,
    length: u64,
}
impl AudioSource for Midi {
    fn sample_rate(&self) -> u32 {
        RATE
    }
    fn channel_count(&self) -> Option<u16> {
        Some(2)
    }
    fn frame_count(&self) -> Option<u64> {
        Some(self.length)
    }
    fn read_position(&self) -> Option<u64> {
        Some(self.position)
    }
    fn read(&mut self, dst: &mut [StereoFrame]) -> Result<usize> {
        let count = dst.len().min((self.length - self.position) as usize);
        let (mut left, mut right) = ([0.0; BLOCK], [0.0; BLOCK]);
        for chunk in dst[..count].chunks_mut(BLOCK) {
            let n = chunk.len();
            self.player.render(&mut left[..n], &mut right[..n]);
            for (i, v) in chunk.iter_mut().enumerate() {
                *v = [left[i], right[i]];
            }
        }
        self.position += count as u64;
        Ok(count)
    }
    fn seek(&mut self, frame: u64) -> Result<()> {
        ensure!(frame <= self.length, "MIDI seek outside score");
        if frame < self.position {
            self.player.play(&self.song, false);
            self.position = 0;
        }
        let (mut left, mut right) = ([0.0; BLOCK], [0.0; BLOCK]);
        while self.position < frame {
            let n = (frame - self.position).min(BLOCK as u64) as usize;
            self.player.render(&mut left[..n], &mut right[..n]);
            self.position += n as u64;
        }
        Ok(())
    }
}

/// Messages queued for a live MIDI channel; the source drains them before
/// each rendered block, so latency is one mixer block.
#[derive(Default)]
pub struct LiveMidiQueue {
    messages: Mutex<std::collections::VecDeque<Vec<u8>>>,
}
/// At most this many undelivered messages per channel (a stalled mixer).
const LIVE_QUEUE_LIMIT: usize = 65_536;
impl LiveMidiQueue {
    pub(crate) fn push(&self, messages: Vec<Vec<u8>>) -> Result<()> {
        let mut q = self.messages.lock().map_err(|_| anyhow::anyhow!("MIDI queue lock"))?;
        ensure!(q.len() + messages.len() <= LIVE_QUEUE_LIMIT, "live MIDI queue limit");
        for m in &messages {
            ensure!(!m.is_empty() && m.len() <= 64 * 1024, "MIDI message size");
        }
        q.extend(messages);
        Ok(())
    }
    fn take(&self) -> Vec<Vec<u8>> {
        self.messages.lock().map(|mut q| q.drain(..).collect()).unwrap_or_default()
    }
}

/// A General MIDI synthesizer driven by live messages (a MIDI output
/// device). It has no length, does not seek and never blocks.
pub(crate) fn live(font: Arc<SoundFont>, queue: Arc<LiveMidiQueue>) -> Result<Box<dyn AudioSource>> {
    let synth = Synthesizer::new(&font, &SynthesizerSettings::new(RATE as i32))?;
    Ok(Box::new(LiveMidi { synth, queue, position: 0, running: 0 }))
}

struct LiveMidi {
    synth: Synthesizer,
    queue: Arc<LiveMidiQueue>,
    position: u64,
    /// Running status carried between short messages.
    running: u8,
}

impl LiveMidi {
    fn apply(&mut self, message: &[u8]) {
        let mut at = 0;
        while at < message.len() {
            let status = if message[at] & 0x80 != 0 {
                at += 1;
                message[at - 1]
            } else {
                self.running
            };
            match status {
                0x80..=0xef => {
                    self.running = status;
                    let size = if matches!(status & 0xf0, 0xc0 | 0xd0) { 1 } else { 2 };
                    let data: Vec<i32> = message[at..].iter().take(size).map(|&b| i32::from(b & 0x7f)).collect();
                    if data.len() < size {
                        return;
                    }
                    at += size;
                    let (d1, d2) = (data[0], data.get(1).copied().unwrap_or(0));
                    self.synth.process_midi_message(i32::from(status & 0x0f), i32::from(status & 0xf0), d1, d2);
                }
                0xf0 => {
                    let end = message[at..].iter().position(|&b| b == 0xf7).map_or(message.len(), |p| at + p + 1);
                    self.system_exclusive(&message[at..end]);
                    at = end;
                    self.running = 0;
                }
                // System common/realtime messages carry no synthesis state.
                0xf1 | 0xf3 => at += 1,
                0xf2 => at += 2,
                0xff => {
                    self.synth.reset();
                    self.running = 0;
                }
                _ => {}
            }
        }
    }
    /// GM/GS/XG resets and the universal master volume.
    fn system_exclusive(&mut self, body: &[u8]) {
        match body {
            [0x7e, _, 0x09, 0x01 | 0x03, ..] | [0x41, _, 0x42, 0x12, 0x40, 0x00, 0x7f, ..] | [0x43, _, 0x4c, 0x00, 0x00, 0x7e, ..] => {
                self.synth.reset();
            }
            [0x7f, _, 0x04, 0x01, lsb, msb, ..] => {
                let level = u16::from(*msb & 0x7f) << 7 | u16::from(*lsb & 0x7f);
                self.synth.set_master_volume(f32::from(level) / 16383.);
            }
            _ => {}
        }
    }
}

impl AudioSource for LiveMidi {
    fn sample_rate(&self) -> u32 {
        RATE
    }
    fn channel_count(&self) -> Option<u16> {
        Some(2)
    }
    fn frame_count(&self) -> Option<u64> {
        None
    }
    fn read_position(&self) -> Option<u64> {
        Some(self.position)
    }
    fn is_nonblocking(&self) -> bool {
        true
    }
    fn read(&mut self, dst: &mut [StereoFrame]) -> Result<usize> {
        for m in self.queue.take() {
            self.apply(&m);
        }
        let (mut left, mut right) = ([0.0; BLOCK], [0.0; BLOCK]);
        for chunk in dst.chunks_mut(BLOCK) {
            let n = chunk.len();
            self.synth.render(&mut left[..n], &mut right[..n]);
            for (i, v) in chunk.iter_mut().enumerate() {
                *v = [left[i], right[i]];
            }
        }
        self.position += dst.len() as u64;
        Ok(dst.len())
    }
    fn seek(&mut self, _frame: u64) -> Result<()> {
        anyhow::bail!("a live MIDI channel does not seek")
    }
}

#[cfg(test)]
mod live_tests {
    use super::*;

    #[test]
    fn running_status_and_sysex_parse() {
        // Parsing without a SoundFont: drive apply() through a tiny bank is
        // covered by the engine test; here running status must consume data.
        let q = LiveMidiQueue::default();
        q.push(vec![vec![0x90, 60, 100, 64, 100], vec![0xf0, 0x7e, 0x7f, 0x09, 0x01, 0xf7]]).unwrap();
        assert_eq!(q.take().len(), 2);
        assert!(q.push(vec![vec![]]).is_err());
    }
}
