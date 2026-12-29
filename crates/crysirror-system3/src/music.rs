//! Tunes for the FM sound chip, as the pages of `AMUS.DAT` hold them.
//!
//! A tune drives nine voices: six of the FM part and three of the square wave
//! part. The sequencer here only turns it into timed register writes. The chip
//! itself is the shared one of the audio service.

/// Voices 0 to 2 and 6 to 8 are FM, 3 to 5 are square waves.
const VOICES: usize = 9;
const ALL: u16 = (1 << VOICES) - 1;
pub const RATE: u32 = 48_000;
/// Longest tune that is written out, and most writes of it.
const LIMIT_MS: f64 = 600_000.;
const LIMIT_WRITES: usize = 1_000_000;
/// Commands without a note in one tick. No tune comes close.
const LIMIT_IDLE: usize = 4096;

const ALTERNATE_GATE: u16 = 1;
const TIE: u16 = 1 << 1;
const TIED: u16 = 1 << 2;
const PITCH_LFO: u16 = 1 << 4;
const VOLUME_LFO: u16 = 1 << 5;
const CHIP_LFO: u16 = 1 << 6;
const PITCH_TURNED: u16 = 1 << 7;
const VOLUME_TURNED: u16 = 1 << 8;
const CHIP_LFO_ON: u16 = 1 << 9;

const FM_NOTES: [u16; 12] = [
    0x269, 0x28e, 0x2b4, 0x2de, 0x309, 0x338, 0x369, 0x39c, 0x3d3, 0x40e, 0x44b, 0x48d,
];
const SQUARE_NOTES: [u16; 12] = [
    0xeed, 0xe17, 0xd4c, 0xc8d, 0xbd9, 0xb2f, 0xa8e, 0x9f6, 0x967, 0x8e0, 0x860, 0x7e8,
];
const TONE_SIZE: usize = 43;
const FIRST_TONE: [u8; TONE_SIZE] = [
    0x03, 0x0f, 0, 0, 0, 0, 0, 0x02, 0x0f, 0x1f, 0, 0, 0x0f, 0, 0, 0, 0x06, 0x28, 0x1f, 0, 0, 0x0f,
    0, 0, 0, 0x04, 0x28, 0x1f, 0, 0, 0x0f, 0, 0, 0, 0x02, 0, 0x1f, 0, 0, 0x0f, 0, 0, 0,
];

/// A register write before the given frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Write {
    pub frame: u64,
    pub port: u8,
    pub register: u8,
    pub value: u8,
}

#[derive(Clone, Debug, Default)]
pub struct Score {
    pub writes: Vec<Write>,
    pub frames: u64,
    /// Where the tune begins again. None when every voice ends.
    pub loop_start: Option<u64>,
    /// First frame at which every voice has reached its end once.
    pub first_pass: u64,
    /// Marks that scripts wait for.
    pub marks: Vec<(u64, u8)>,
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Part {
    /// No note was played yet.
    #[default]
    New,
    Playing,
    Ended,
    /// It would only repeat commands without a note.
    Empty,
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
struct Lfo {
    delay: u16,
    counter: u16,
    value: u16,
    max: u16,
}

#[derive(Clone, Default, PartialEq, Eq)]
struct Voice {
    part: Part,
    start: usize,
    next_block: usize,
    at: usize,
    gate: u16,
    flags: u16,
    volume: u8,
    tone_volume: u8,
    octave: u8,
    note_octave: Option<u8>,
    note: u8,
    frequency: u16,
    default_length: u16,
    length: u16,
    on: u16,
    off: u16,
    left: u16,
    resting: bool,
    key_on: u8,
    detune: i16,
    algorithm: u8,
    pan: u8,
    pitch: Lfo,
    pitch_left: u16,
    pitch_now: u16,
    swell: Lfo,
    swell_left: u16,
    swell_now: u16,
    swell_step: u16,
    swell_counter: u16,
    swell_phase: u8,
    chip_am: u8,
    chip_pm: u8,
}

struct Player<'a> {
    data: &'a [u8],
    tones: usize,
    version: u16,
    voices: [Voice; VOICES],
    mixer: u8,
    tempo: u8,
    passed: u16,
    /// A voice went back to an earlier block in this tick.
    jumped: bool,
    now: u64,
    shadow: [[Option<u8>; 256]; 2],
    out: Score,
}

fn is_fm(v: usize) -> bool {
    !(3..6).contains(&v)
}

impl Player<'_> {
    fn byte(&self, at: usize) -> u8 {
        // Reading past the end ends the voice.
        self.data.get(at).copied().unwrap_or(0xec)
    }
    fn word(&self, at: usize) -> u16 {
        u16::from_le_bytes([self.byte(at), self.byte(at + 1)])
    }

    fn push(&mut self, port: u8, register: u8, value: u8) {
        self.shadow[usize::from(port)][usize::from(register)] = Some(value);
        self.out.writes.push(Write {
            frame: self.now,
            port,
            register,
            value,
        });
    }
    /// Write a register whose value stays as it is.
    fn hold(&mut self, port: u8, register: u8, value: u8) {
        if self.shadow[usize::from(port)][usize::from(register)] != Some(value) {
            self.push(port, register, value);
        }
    }
    fn port(v: usize) -> (u8, u8) {
        (u8::from(v >= 6), (v % 6) as u8)
    }
    fn fm(&mut self, v: usize, register: u8, value: u8) {
        let (port, slot) = Self::port(v);
        self.hold(port, register + slot, value);
    }
    fn fm_frequency(&mut self, v: usize, f: u16) {
        let (port, slot) = Self::port(v);
        let old = &self.shadow[usize::from(port)];
        let [low, high] = f.to_le_bytes();
        let (a, b) = (usize::from(0xa0 + slot), usize::from(0xa4 + slot));
        // The high half only counts once the low one follows.
        if (old[a], old[b]) != (Some(low), Some(high)) {
            self.push(port, 0xa4 + slot, high);
            self.push(port, 0xa0 + slot, low);
        }
    }
    fn square_frequency(&mut self, v: usize, f: u16) {
        let at = (v - 3) as u8 * 2;
        self.hold(0, at + 1, (f >> 8) as u8 & 15);
        self.hold(0, at, f as u8);
    }
    /// Bit of a voice for the key register.
    fn key(v: usize) -> u8 {
        (if v < 3 { v } else { v - 2 }) as u8
    }

    fn begin(&mut self) {
        self.hold(0, 7, 0xbf);
        self.hold(0, 0x29, 0x83);
        for v in (0..VOICES).rev() {
            let start = usize::from(self.word(4 + v * 4));
            let block = self.word(start);
            if start == 0 || block >= 0xff00 {
                self.end(v);
            } else {
                let w = &mut self.voices[v];
                (w.start, w.next_block, w.at) = (start, start + 2, block.into());
            }
            self.pan(v);
            self.tone(v, &FIRST_TONE);
            if self.voices[v].part != Part::Ended {
                self.advance(v, true);
            }
        }
    }
    fn tick(&mut self) {
        for v in (0..VOICES).rev() {
            self.advance(v, false);
            self.move_pitch(v);
            self.move_volume(v);
        }
    }

    fn end(&mut self, v: usize) {
        self.voices[v].part = Part::Ended;
        self.passed |= 1 << v;
    }

    fn advance(&mut self, v: usize, begin: bool) {
        let mut commands = begin;
        if !begin {
            let w = &mut self.voices[v];
            if w.part != Part::Playing {
                return;
            }
            if w.left > 1 {
                w.left -= 1;
                return;
            }
            commands = w.resting;
        }
        for _ in 0..LIMIT_IDLE {
            if commands {
                if self.commands(v) {
                    let w = &self.voices[v];
                    let mut next = w.next_block;
                    let mut block = self.word(next);
                    if block >> 8 == 0xff {
                        self.passed |= 1 << v;
                        self.jumped = true;
                        if self.voices[v].part == Part::New {
                            self.voices[v].part = Part::Empty;
                            return;
                        }
                        next = self.voices[v].start + usize::from(block & 0xff) * 2;
                        block = self.word(next);
                    }
                    let w = &mut self.voices[v];
                    (w.next_block, w.at) = (next + 2, block.into());
                    continue;
                }
                let w = &mut self.voices[v];
                if w.part == Part::Ended {
                    self.key_off(v);
                    return;
                }
                if w.resting {
                    if w.off != 0 {
                        w.left = w.off;
                        return;
                    }
                    self.key_off(v);
                    continue;
                }
                if w.on != 0 {
                    w.left = w.on;
                    return self.key_on(v);
                }
            }
            // The sounding part of the note is over.
            let w = &mut self.voices[v];
            w.resting = true;
            (w.left, commands) = (w.off, true);
            let wait = w.off != 0;
            self.key_off(v);
            if wait {
                return;
            }
        }
        self.end(v);
    }

    fn key_on(&mut self, v: usize) {
        let w = &self.voices[v];
        let (frequency, detune, key) = (w.frequency, w.detune, w.key_on);
        if is_fm(v) {
            self.fm_frequency(v, frequency.wrapping_add_signed(detune));
        } else {
            self.square_frequency(v, frequency.wrapping_add_signed(-(detune / 4)));
        }
        let w = &mut self.voices[v];
        if w.flags & TIED != 0 {
            w.flags &= !TIED;
            return;
        }
        self.reset_pitch(v);
        self.reset_volume(v);
        if is_fm(v) {
            if self.voices[v].flags & CHIP_LFO != 0 {
                self.voices[v].flags |= CHIP_LFO_ON;
                self.pan(v);
            }
            self.push(0, 0x28, key.wrapping_add(Self::key(v)));
        } else {
            self.mixer = self.mixer & !(1 << (v - 3)) | 0xb8;
            self.hold(0, 7, self.mixer);
        }
    }
    fn key_off(&mut self, v: usize) {
        let w = &mut self.voices[v];
        if w.flags & TIE != 0 {
            w.flags = w.flags & !TIE | TIED;
            return;
        }
        if is_fm(v) {
            if w.flags & CHIP_LFO != 0 {
                w.flags &= !CHIP_LFO_ON;
                self.pan(v);
            }
            self.push(0, 0x28, Self::key(v));
        } else if w.flags & VOLUME_LFO != 0 && matches!(w.swell_phase, 1 | 2 | 4) {
            // Fade out in the last phase of the envelope.
            (w.swell_step, w.swell_phase) = (w.swell.max, 8);
        } else {
            self.mixer |= 1 << (v - 3) | 0xb8;
            self.hold(0, 7, self.mixer);
        }
    }

    /// Run commands up to the next note. True at the end of a block.
    fn commands(&mut self, v: usize) -> bool {
        for _ in 0..LIMIT_IDLE {
            let at = self.voices[v].at;
            let code = self.byte(at);
            let b = |i: usize| self.byte(at + 1 + i);
            let lfo = Lfo {
                delay: self.word(at + 1),
                counter: self.word(at + 3),
                value: self.word(at + 5),
                max: self.word(at + 7),
            };
            let (first, second, third) = (b(0), b(1), b(2));
            let last = self.word(at + 9);
            let size = match code {
                ..0xe0 => return self.note(v, code).is_none(),
                0xe6 | 0xe7 => 8,
                0xe8 => 10,
                0xe4 | 0xfe => 3,
                0xf6 | 0xfb => 2,
                0xf3 if first >= 0x80 => 2,
                0xe9 | 0xec | 0xee | 0xef | 0xf7 | 0xf8 | 0xff => 0,
                0xe2 | 0xe3 | 0xed => 0,
                _ => 1,
            };
            let w = &mut self.voices[v];
            w.at = at + 1 + size;
            match code {
                0xff => return true,
                0xe0 => self.out.marks.push((self.now, first)),
                0xe1 | 0xf9 => {
                    let to = if code == 0xf9 {
                        first
                    } else {
                        w.volume.wrapping_add(first)
                    };
                    w.tone_volume = to.min(127);
                    self.volume(v);
                }
                0xe4 => {
                    (w.chip_pm, w.chip_am) = (second & 7, third & 3);
                    w.flags |= CHIP_LFO;
                    self.hold(0, 0x22, first & 7 | 8);
                }
                0xe5 => w.flags = w.flags & !0x70 | u16::from(first & 7) << 4,
                0xe6 => {
                    (w.swell, w.swell_left, w.swell_now) = (lfo, lfo.delay, 0);
                    w.flags = (w.flags | VOLUME_LFO) & !VOLUME_TURNED;
                    self.reset_volume(v);
                }
                0xe7 => {
                    w.pitch = lfo;
                    w.flags = (w.flags | PITCH_LFO) & !PITCH_TURNED;
                    self.reset_pitch(v);
                }
                0xe8 => {
                    (w.swell, w.swell_left) = (lfo, last);
                    w.flags |= VOLUME_LFO;
                }
                0xe9 => w.flags |= TIE,
                0xea => (w.flags, w.gate) = (w.flags | ALTERNATE_GATE, first.into()),
                0xeb => {
                    w.pan = first;
                    self.pan(v);
                }
                0xee => w.octave = w.octave.wrapping_add(1),
                0xef => w.octave = w.octave.wrapping_sub(1),
                0xf0 => w.octave = first,
                0xf1 | 0xf6 | 0xfa..=0xfb | 0xfd | 0xfe => {}
                0xf2 => {
                    let gate = u16::from(first) + 1;
                    (w.flags, w.gate) = (w.flags & !ALTERNATE_GATE, gate.min(8));
                }
                0xf3 => {
                    w.default_length = if first < 0x80 {
                        first.into()
                    } else {
                        u16::from(first - 0x80) << 8 | u16::from(second)
                    }
                }
                0xf4 => self.tempo = first.max(1),
                0xf5 => {
                    let from = self.tones + TONE_SIZE * usize::from(first);
                    if let Some(tone) = self.data.get(from..from + TONE_SIZE) {
                        self.tone(v, tone);
                    }
                }
                0xf7 => w.note_octave = Some(w.octave.wrapping_sub(1)),
                0xf8 => w.note_octave = Some(w.octave.wrapping_add(1)),
                0xfc => w.detune = i16::from(first as i8),
                _ => {
                    self.end(v);
                    return false;
                }
            }
        }
        self.end(v);
        false
    }

    /// Nothing at the end of the notes.
    fn note(&mut self, v: usize, code: u8) -> Option<()> {
        let at = self.voices[v].at;
        let (note, length, size) = match code {
            0..=12 => (code, self.byte(at + 1).into(), 2),
            13..=25 => (code - 13, self.word(at + 1), 3),
            0x80..=0x8c => (code - 0x80, self.voices[v].default_length, 1),
            _ => {
                self.end(v);
                return Some(());
            }
        };
        let w = &mut self.voices[v];
        w.at += size;
        (w.note, w.length) = (note, length);
        let octave = w.note_octave.take().unwrap_or(w.octave);
        w.frequency = match note {
            0 => 0,
            n if is_fm(v) => FM_NOTES[usize::from(n) - 1] | u16::from(octave & 7) << 11,
            n => SQUARE_NOTES[usize::from(n) - 1] >> octave.min(15),
        };
        w.part = Part::Playing;
        w.resting = note == 0;
        (w.on, w.off) = match (note, length) {
            (0, n) => (0, n),
            (_, n @ ..=1) => (n, 0),
            (_, n) if w.flags & ALTERNATE_GATE != 0 => {
                if n >= w.gate {
                    (n - w.gate, w.gate)
                } else {
                    (1, n - 1)
                }
            }
            (_, n) if w.gate == 8 => (n - 1, 1),
            (_, n) => {
                let on = (n / 8 * w.gate).max(1);
                (on, n - on)
            }
        };
        Some(())
    }

    fn volume(&mut self, v: usize) {
        let w = &mut self.voices[v];
        w.volume = w.tone_volume.min(127);
        let volume = w.volume;
        if is_fm(v) {
            self.output_level(v, 127 - volume);
        } else if w.flags & VOLUME_LFO == 0 {
            self.hold(0, v as u8 + 5, volume >> 3);
        }
    }
    /// Set the level of the operators that are heard directly.
    fn output_level(&mut self, v: usize, level: u8) {
        let heard: &[u8] = match self.voices[v].algorithm {
            7 => &[0, 4, 8, 12],
            5 | 6 => &[4, 8, 12],
            4 => &[8, 12],
            _ => &[12],
        };
        for o in heard {
            self.fm(v, 0x40 + o, level);
        }
    }
    fn pan(&mut self, v: usize) {
        if !is_fm(v) {
            return;
        }
        let w = &self.voices[v];
        let side = match w.pan {
            0 | 0x40 => 0xc0,
            1..=0x3f => 0x80,
            _ => 0x40,
        };
        let both = CHIP_LFO | CHIP_LFO_ON;
        let lfo = if w.flags & both == both {
            w.chip_am << 4 | w.chip_pm
        } else {
            0
        };
        self.fm(v, 0xb4, side | lfo);
    }
    fn tone(&mut self, v: usize, tone: &[u8]) {
        if !is_fm(v) {
            return;
        }
        let w = &mut self.voices[v];
        w.algorithm = tone[0] & 7;
        w.key_on = tone[1] << 4;
        w.tone_volume = tone[7 + 27 + 1];
        let algorithm = w.algorithm;
        self.fm(v, 0xb0, tone[0]);
        for (op, (first, values)) in [0x30, 0x38, 0x34, 0x3c]
            .into_iter()
            .zip(tone[7..].chunks_exact(9))
            .enumerate()
        {
            for (i, &value) in values[..6].iter().enumerate() {
                // Later drivers leave the heard levels to the volume.
                let own = match algorithm {
                    0..=3 => op < 3,
                    4 => op == 0 || op == 2,
                    5 | 6 => op == 0,
                    _ => false,
                };
                if i != 1 || self.version < 0x300 || own {
                    self.fm(v, first + 0x10 * i as u8, value);
                }
            }
        }
    }

    fn turn(l: &mut Lfo) {
        (l.value, l.max) = (l.value.wrapping_neg(), l.max.wrapping_neg());
    }
    fn reset_pitch(&mut self, v: usize) {
        let w = &mut self.voices[v];
        if w.flags & PITCH_LFO == 0 {
            return;
        }
        (w.pitch_left, w.pitch_now) = (w.pitch.delay, 0);
        if w.flags & PITCH_TURNED != 0 {
            w.flags &= !PITCH_TURNED;
            Self::turn(&mut w.pitch);
        }
    }
    fn move_pitch(&mut self, v: usize) {
        let w = &mut self.voices[v];
        let held = w.flags & (TIE | TIED) != 0;
        if w.flags & PITCH_LFO == 0 || !held && (w.part == Part::Ended || w.resting || w.note == 0)
        {
            return;
        }
        if w.pitch_left > 0 {
            w.pitch_left -= 1;
            return;
        }
        w.pitch_left = w.pitch.counter;
        w.pitch_now = w.pitch_now.wrapping_add(w.pitch.value);
        let (now, max) = (w.pitch_now as i16, w.pitch.max as i16);
        let down = w.pitch.value & 0x8000 != 0;
        if if down { max >= now } else { now >= max } {
            w.pitch_now = w.pitch.max;
            Self::turn(&mut w.pitch);
            w.flags = if down {
                w.flags & !PITCH_TURNED
            } else {
                w.flags | PITCH_TURNED
            };
        }
        let by = (w.pitch_now as i16).wrapping_add(w.detune);
        let base = w.frequency;
        if is_fm(v) {
            self.fm_frequency(v, base.wrapping_add_signed(by));
        } else {
            self.square_frequency(v, base.wrapping_add_signed(by.wrapping_neg() >> 2));
        }
    }

    fn reset_volume(&mut self, v: usize) {
        let w = &mut self.voices[v];
        if w.flags & VOLUME_LFO == 0 {
            return;
        }
        if is_fm(v) {
            (w.swell_left, w.swell_now) = (w.swell.delay, 0);
            if w.flags & VOLUME_TURNED != 0 {
                w.flags &= !VOLUME_TURNED;
                Self::turn(&mut w.swell);
            }
        } else {
            w.swell_phase = 1;
            (w.swell_step, w.swell_now) = (w.swell.delay, w.swell.delay);
        }
    }
    fn move_volume(&mut self, v: usize) {
        let w = &mut self.voices[v];
        if w.flags & VOLUME_LFO == 0 || w.part == Part::Ended {
            return;
        }
        w.volume = w.tone_volume.min(127);
        if !is_fm(v) {
            return self.move_envelope(v);
        }
        if w.swell_left > 0 {
            w.swell_left -= 1;
            return;
        }
        w.swell_left = w.swell.counter;
        w.swell_now = w.swell.value;
        if w.swell.max >= w.swell_now {
            w.swell_now = w.swell.max;
            Self::turn(&mut w.swell);
            w.flags |= VOLUME_TURNED;
        }
        let level = (127 - w.volume).wrapping_sub(w.swell_now as u8) & 127;
        self.output_level(v, level);
    }
    /// Attack, decay, sustain and release of a square wave.
    fn move_envelope(&mut self, v: usize) {
        let w = &mut self.voices[v];
        match w.swell_phase {
            1 if w.swell_now < 0x3fff => w.swell_now = w.swell_now.wrapping_add(w.swell_step),
            1 => {
                (w.swell_now, w.swell_counter) = (0x4000, w.swell.counter);
                // The length of the release doubles as the decay.
                (w.swell_step, w.swell_phase) = (w.swell_left, 2);
            }
            2 | 4 | 8 => {
                if w.swell_now < w.swell_step {
                    (w.swell_phase, w.swell_now) = (0, 0);
                    self.key_off(v);
                    return;
                }
                w.swell_now -= w.swell_step;
                if w.swell_phase == 2 {
                    let more = w.swell_counter != 0;
                    w.swell_counter = w.swell_counter.wrapping_sub(1);
                    if more {
                        (w.swell_step, w.swell_phase) = (w.swell.value, 4);
                    }
                }
            }
            _ => return,
        }
        let level = u32::from(w.swell_now >> 6) * u32::from(w.volume) >> 8;
        self.hold(0, v as u8 + 5, (level >> 3) as u8 & 15);
    }
}

/// Write a tune out. Nothing when the page is none.
pub fn score(data: &[u8]) -> Option<Score> {
    let word = |i: usize| {
        let b = data.get(i..i + 2)?;
        Some(u16::from_le_bytes([b[0], b[1]]))
    };
    let start = |v: usize| word(4 + v * 4).map(usize::from);
    if (0..VOICES).any(|v| start(v).is_none_or(|s| s != 0 && s + 2 > data.len()))
        || (0..VOICES).all(|v| start(v) == Some(0))
    {
        return None;
    }
    let voice = Voice {
        gate: 7,
        default_length: 64,
        octave: 4,
        volume: 120,
        pan: 0x40,
        ..Voice::default()
    };
    let mut p = Player {
        data,
        tones: word(0)?.into(),
        version: word(2)?,
        voices: std::array::from_fn(|_| voice.clone()),
        mixer: 0xbf,
        tempo: 120,
        passed: 0,
        jumped: false,
        now: 0,
        shadow: [[None; 256]; 2],
        out: Score::default(),
    };
    p.begin();
    let mut time = 0.;
    let mut seen: Vec<(u64, u8, [Voice; VOICES])> = Vec::new();
    loop {
        time += 545_455. / (480. * f64::from(p.tempo));
        p.now = (time * f64::from(RATE) / 1000.) as u64;
        let silent = p
            .voices
            .iter()
            .all(|w| matches!(w.part, Part::Ended | Part::Empty));
        if p.passed == ALL && p.out.first_pass == 0 {
            p.out.first_pass = p.now;
        }
        if silent || time > LIMIT_MS || p.out.writes.len() > LIMIT_WRITES {
            break;
        }
        // The same state again after a jump is where the tune repeats.
        if std::mem::take(&mut p.jumped) {
            let state = (p.tempo, &p.voices);
            if let Some(s) = seen.iter().find(|s| (s.1, &s.2) == state) {
                p.out.loop_start = Some(s.0);
                break;
            }
            if seen.len() < 256 {
                seen.push((p.now, p.tempo, p.voices.clone()));
            }
        }
        p.tick();
    }
    let mut out = p.out;
    out.frames = p.now.max(1);
    out.writes.retain(|w| w.frame < out.frames);
    if out.first_pass == 0 {
        out.first_pass = out.frames;
    }
    Some(out)
}

impl Score {
    /// Seconds a seek may replay. A later repeat goes back to the start.
    const SEEK: u64 = 100;

    /// The repeat point the audio service is given.
    pub fn repeat(&self) -> u64 {
        self.loop_start
            .filter(|&s| s <= Self::SEEK * u64::from(RATE))
            .unwrap_or(0)
    }
    /// The packed register score of the audio service.
    pub fn pack(&self) -> Vec<u8> {
        let mut out = b"OPNAREG\x01".to_vec();
        out.extend(RATE.to_le_bytes());
        out.extend(self.frames.to_le_bytes());
        let mut at = 0;
        for w in &self.writes {
            out.extend(((w.frame - at) as u32).to_le_bytes());
            out.extend([w.port, w.register, w.value]);
            at = w.frame;
        }
        out
    }
    /// The last mark before a time of a tune that plays on, and whether every
    /// voice has come round.
    pub fn at(&self, ms: u64) -> (u8, bool) {
        let mut frame = ms * u64::from(RATE) / 1000;
        let round = frame >= self.first_pass;
        if frame >= self.frames {
            let from = self.repeat();
            frame = from + (frame - from) % (self.frames - from).max(1);
        }
        let mark = self.marks.iter().take_while(|m| m.0 <= frame).last();
        (mark.map_or(0, |m| m.1), round)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A tune whose voice 0 and voice 3 play blocks of commands.
    fn tune(blocks: &[(usize, &[&[u8]], u8)]) -> Vec<u8> {
        let mut d = vec![0; 40];
        d[2..4].copy_from_slice(&0x300u16.to_le_bytes());
        for &(v, parts, back) in blocks {
            let list = d.len();
            d[4 + v * 4..][..2].copy_from_slice(&(list as u16).to_le_bytes());
            let mut at = list + parts.len() * 2 + 2;
            for p in parts {
                d.extend((at as u16).to_le_bytes());
                at += p.len();
            }
            d.extend([back, 0xff]);
            parts.iter().for_each(|p| d.extend_from_slice(p));
        }
        let tones = d.len() as u16;
        d[..2].copy_from_slice(&tones.to_le_bytes());
        d.extend(FIRST_TONE);
        d
    }

    #[test]
    fn a_tune_repeats_from_its_second_block() {
        // An intro of 48 ticks, then two notes of 24.
        let d = tune(&[(
            0,
            &[
                &[0xf4, 120, 0xf5, 0, 0xf9, 100, 1, 48, 0xff],
                &[0xe0, 7, 3, 24, 5, 24, 0xff],
            ],
            1,
        )]);
        let s = score(&d).unwrap();
        let tick = 545_455. / (480. * 120.) * 48.;
        let frames = |ticks: f64| (ticks * tick) as i64;
        let near = |a: u64, b: i64| (a as i64 - b).abs() < 1000;
        assert!(near(s.frames - s.loop_start.unwrap(), frames(48.)), "{s:?}");
        assert!(near(s.first_pass, frames(96.)), "{}", s.first_pass);
        assert_eq!(s.marks[0].1, 7);
        let ms = |ticks: f64| (ticks * tick / 48.) as u64;
        assert_eq!(s.at(ms(20.)), (0, false));
        assert_eq!(s.at(ms(60.)), (7, false));
        assert_eq!(s.at(ms(1000.)), (7, true));
        // Middle C sharp of octave 4, then the key.
        let has = |r, v| {
            s.writes
                .iter()
                .any(|w| (w.port, w.register, w.value) == (0, r, v))
        };
        assert!(has(0xa4, 0x22) && has(0xa0, 0x69) && has(0x28, 0xf0) && has(0x28, 0));
        assert!(has(0x4c, 27));
        assert!(s.pack().starts_with(b"OPNAREG\x01"));
        assert!(s.writes.is_sorted_by_key(|w| w.frame));
    }

    #[test]
    fn a_tune_can_end() {
        let d = tune(&[(3, &[&[0xf9, 127, 1, 16, 0xec]], 0)]);
        let s = score(&d).unwrap();
        assert_eq!(s.loop_start, None);
        let has = |r, v| s.writes.iter().any(|w| (w.register, w.value) == (r, v));
        assert!(has(8, 15) && has(1, 0) && has(0, 0xee) && has(7, 0xbe) && has(7, 0xbf));
        assert_eq!(score(&[0; 64]).map(|_| ()), None);
        assert!(score(b"short").is_none());
    }

    #[test]
    fn broken_tunes_come_to_an_end() {
        let mut seed = 1u32;
        for _ in 0..60 {
            let mut d = tune(&[(0, &[&[0xff]], 0), (4, &[&[1, 4, 0xff]], 0)]);
            for _ in 0..40 {
                seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                let at = (seed >> 8) as usize % d.len();
                d[at] = (seed >> 24) as u8;
            }
            if let Some(s) = score(&d) {
                assert!(s.writes.iter().all(|w| w.frame < s.frames && w.port < 2));
            }
        }
    }
}
