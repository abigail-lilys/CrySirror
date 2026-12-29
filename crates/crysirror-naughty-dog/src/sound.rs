// SPDX-License-Identifier: MPL-2.0
//! Sound effects: `audio.bin` sound records and the Scream banks of
//! `sound1/banks.psarc`.
//!
//! `audio.bin` entries of type 0xEE0BFF2F are `{id, Scream name, flags,
//! class, …, half-float parameters}`: the script id selects the record
//! and its name the bank sound (`sub_138650`).
//!
//! A bank is `{version 3, section count, (offset, size)…}`; section 0 is
//! the `SBlk` sound block (magic stored as `klBS`), section 1 the
//! sample data (PS-ADPCM and UC1 PCM16). `SBlk` +0x14 sound count, +0x18 grain count
//! (high half), +0x1C sounds, +0x20 grains, +0x34 grain data, +0x38 the
//! name table, all relative to the block. A sound (12 bytes) is `{volume,
//! …, grain count (+4), …, first grain byte offset (+8)}`; a grain (8
//! bytes) is `{command << 24 | data offset, delay}`. Command 1 plays a
//! tone: 24 bytes of grain data ending in the sample's offset and size in
//! section 1. The name table is `{bank name[8], buckets, strings offset}`
//! and one 16-byte record per sound (UC2+) `{string offset, hash, bucket head:u16, next:u16, sound index:u16, pad:u16}`.
use crate::dc::{Dc, sid};
use anyhow::{Context, Result, ensure};
use crysirror_core::service::AssetReader;
use std::collections::HashMap;
use std::sync::Arc;

const TYPE_SOUND: u32 = 0xee0b_ff2f;
const MAX_SECTION: usize = 4 << 20;
const MAX_SAMPLE: usize = 16 << 20;
/// Grain command playing a tone.
const GRAIN_TONE: u32 = 1;
const GRAIN_SOUND: u32 = 5;
// Scream command 45 points into the sample section, but the bytes are a
// NUL-terminated filename in streams.psarc, not compressed audio frames.
const GRAIN_STREAM: u32 = 45;
#[derive(Clone, Debug, PartialEq)]
pub struct Stream { pub file:String, pub volume:i8 }
/// Sound references followed before giving up.
const MAX_REF_DEPTH: usize = 4;
/// Codec word of MP3 tones.
const TONE_MP3: u32 = 3;
/// The rate bank samples play at. The tone's centre-note bytes are not
/// decoded, so samples play at the PS3 mixer
/// rate.
pub const SAMPLE_RATE: u32 = 48_000;

/// Installed Dive Boat position source. Do not substitute the game-wide
/// default (100 m) or the sequel host's inverse-distance mixer at 5 m.
#[cfg(any(feature = "runtime", test))]
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Uc1SinkingPrototype {
    pub(crate) near: f32,
    pub(crate) far: f32,
    pub(crate) volume_db: f32,
    pub(crate) duck_group: u8,
}

#[cfg(any(feature = "runtime", test))]
impl Uc1SinkingPrototype {
    pub(crate) const NAME: &'static str = "explo-undr-deck";
    pub(crate) const PATH: &'static str = "sound1/config/prototypes.txt";

    /// Parse the admitted flat named form only. Unsupported widths,
    /// envelopes or unrelated sound-proto forms are not guessed.
    pub(crate) fn read(bytes: &[u8]) -> Result<Self> {
        const HEADER: &str = "\"explo-undr-deck\"";
        ensure!(bytes.len() <= 1 << 20, "UC1 sound prototype exceeds read budget");
        let mut lines = std::str::from_utf8(bytes)?.lines()
            .map(|line| line.split_once(';').map_or(line, |(data, _)| data).trim());
        let mut source = None;
        while let Some(line) = lines.next() {
            let Some(tail) = line.strip_prefix("(sound-proto").map(str::trim_start)
                .and_then(|tail| tail.strip_prefix(HEADER)) else { continue };
            ensure!(source.is_none(), "duplicate UC1 sinking sound prototype");
            let mut expected = [None; 5];
            let mut closed = false;
            for line in std::iter::once(tail).chain(lines.by_ref()) {
                let match_close = line.strip_suffix(')');
                let entry = match_close.unwrap_or(line);
                let mut tokens = entry.split_whitespace();
                while let Some(key) = tokens.next() {
                    let index = match key {
                        ":fo-min" => 0, ":fo-max" => 1, ":fo-exp" => 2,
                        ":volume" => 3, ":duck-group" => 4,
                        _ => anyhow::bail!("unsupported UC1 sinking sound field {key}"),
                    };
                    ensure!(expected[index].is_none(), "repeated UC1 sinking field {key}");
                    expected[index] = Some(tokens.next().context("missing UC1 sound field value")?.parse::<f32>()?);
                }
                if match_close.is_some() { closed = true; break; }
            }
            let [Some(near), Some(far), Some(exp), Some(volume_db), Some(duck_group)] = expected
                else { anyhow::bail!("incomplete UC1 sinking sound prototype") };
            ensure!(closed && near.is_finite() && far.is_finite() && 0. <= near && near < far
                && far <= 10_000. && exp == 1. && (-60. ..=12.).contains(&volume_db)
                && duck_group == 2., "unsupported UC1 sinking sound prototype profile");
            source = Some(Self { near, far, volume_db, duck_group: duck_group as u8 });
        }
        source.context("missing original UC1 sinking sound prototype")
    }

    pub(crate) fn gain_at_distance(self, distance: f32) -> Option<f32> {
        if !distance.is_finite() || distance < 0. { return None; }
        Some(if distance >= self.far { 0. } else if distance <= self.near { 1. }
            else { (self.far - distance) / (self.far - self.near) })
    }
}

/// `audio.bin`: script sound id → Scream sound name.
#[derive(Clone, Debug, Default)]
pub struct SoundTable {
    pub names: HashMap<u32, String>,
}

impl SoundTable {
    pub fn parse(bytes: &[u8]) -> Result<Self> {
        let mut dc = Dc::default();
        dc.load(sid("audio"), bytes)?;
        let mut names = HashMap::new();
        for &(id, at) in &dc.modules[0].entries {
            if dc.mem.type_of(at).ok() != Some(TYPE_SOUND) {
                continue;
            }
            let name = dc.mem.u32(at + 4)?;
            if name != 0 {
                names.insert(id, dc.mem.cstr(name)?);
            }
        }
        Ok(Self { names })
    }
}

/// A tone of a bank sound: the sample's bytes in section 1.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Tone {
    /// Scream volume byte, including signed register references.
    pub volume: i8,
    pub offset: u32,
    pub size: u32,
}

/// SoundGlobals +0x480 is a one-update override; the bank system reads
/// global register 64 after the tick (0x2F0450, 0xA8049C).
#[derive(Default)]
pub(crate) struct RainRegister {
    requested: Option<i32>,
}

impl RainRegister {
    /// BCAS20097 sub_35AF8C selects these four render-settings records
    /// for register 64, independently of the visual precipitation intensity.
    pub(crate) fn area_level(settings: Option<u32>) -> i32 {
        match settings {
            Some(0x4caa_7507 | 0x3915_bf45 | 0x50c4_a313 | 0x919c_9fcd) => 3,
            _ => 0,
        }
    }

    pub(crate) fn request(&mut self, level: i32) {
        self.requested = (level >= 0).then_some(level);
    }

    pub(crate) fn next(&mut self, area_level: i32) -> u8 {
        self.requested.take().unwrap_or(area_level).clamp(0, 3) as u8
    }
}

impl Tone {
    #[cfg(test)]
    pub(crate) fn gain(self, rain:u8)->f32 { self.weather_gain(rain,None,None) }
    pub(crate) fn weather_gain(self, rain: u8, strength:Option<u8>, wind:Option<u8>) -> f32 {
        match self.volume {
            0..=127 => self.volume as f32 / 127.,
            // sub_A84EC4 indexes the global table by (-operand)-6.
            -69 => f32::from(rain) / 127.,
            -65 => wind.map_or(1.,|v| f32::from(v)/127.),
            -66 => strength.map_or(1.,|v| f32::from(v)/127.),
            // Other selectors depend on the playing voice's local registers.
            _ => 1.,
        }
    }
}

/// A sound a grain plays (command 5): `{volume, 0, flags, bank, …}`;
/// bank −1 names a sound of any bank (`+0x14`), otherwise byte 8 is a
/// sound index of the same bank.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SoundRef {
    Index(u16),
    Name(String),
}

#[derive(Clone, Debug, PartialEq)]
pub struct BankSound {
    /// Volume 0–127 (sound byte 0).
    pub volume: u8,
    pub tones: Vec<Tone>,
    pub streams: Vec<Stream>,
    pub refs: Vec<SoundRef>,
}

/// One bank's sounds by name and where its sample data lies.
#[derive(Clone)]
pub struct Bank {
    pub name: String,
    pub sounds: HashMap<String, BankSound>,
    by_index: Vec<String>,
    /// Until the early Scream grain interpreter exists, admit only an
    /// authored single immediate tone rather than flattening a program.
    uc1_simple: Option<std::collections::HashSet<String>>,
    /// Parsed source delay words for exact all-tone programs. Preserving
    /// this data does not make an unsupported program playable.
    uc1_tone_grains: HashMap<String, Vec<Uc1ToneGrain>>,
    samples: (u64, u64),
    reader: Arc<dyn AssetReader>,
}

#[derive(Clone, Copy)]
struct Uc1ToneGrain {
    delay: u32,
    center: i8,
    fine: i8,
    pitch_bend: i8,
    pan_degrees: i16,
    adsr: [u16; 2],
    flags: u16,
}

/// One independently scheduled Scream voice. A source shared by two
/// grains still has two playback states. This is a validated source
/// packet, not a submission to the mixer or an approximation of ADSR.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Uc1ToneVoice {
    pub(crate) start_frame: u32,
    pub(crate) pitch_q12: u16,
    pub(crate) pan_degrees: i16,
    pub(crate) adsr: [u16; 2],
    pub(crate) flags: u16,
    pub(crate) tone: Tone,
}

#[cfg(any(feature = "runtime", test))]
/// ADSR parameter packets for the original maximum-sustain envelope
/// used by the five installed under-deck voices. Fields are native
/// envelope inputs before SPU execution, not sample-level parity.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Uc1HeldEnvelope {
    pub(crate) attack_seconds: f32,
    pub(crate) attack_shape: f32,
    pub(crate) hold_level: f32,
    pub(crate) release_seconds: f32,
    pub(crate) release_shape: f32,
}

impl Uc1ToneVoice {
    /// 719c90's direct tone uses both Scream volume-law bits (r9=3)
    /// on creation at 71a0ac. In the admitted nonnegative branch the
    /// signed division sequence is truncating /127 for both stages.
    /// The native game has already derived the handler input; this
    /// does not turn a script's dB into an unverified integer command.
    #[cfg(any(feature = "runtime", test))]
    pub(crate) fn initial_q15_gain(self, handler_gain: u8, square_handler: bool) -> Option<u16> {
        let tone = u32::try_from(self.tone.volume).ok()?;
        let base = u32::from(handler_gain);
        if base > 127 { return None; }
        let handler = if square_handler { base * base / 127 } else { base };
        let tone = tone * tone / 127;
        Some((handler * (tone * 258) / 127).min(32766) as u16)
    }

    /// BCUS98103 710958 -> 71e350 -> 722648. Max sustain level
    /// bypasses decay (722658/72269c), and sustain rate 127 sets unit
    /// hold (722740..722764). Rate-zero exponential attack takes its
    /// first word from 1007a370, times 0.001. Both release rates are 31;
    /// the exponential bit selects different tables at 722790/7227b4,
    /// whose index is measured in 16-byte steps, not four-byte steps.
    #[cfg(any(feature = "runtime", test))]
    pub(crate) fn held_envelope(self) -> Option<Uc1HeldEnvelope> {
        let [0x80ff, release] = self.adsr else { return None };
        let (time, shape) = match release {
            0xdfdf => (0x4ab9_8c00, 0.),
            0xdfff => (0x4b2a_e600, -5.),
            _ => return None,
        };
        let m = f32::from_bits(0x3a83_126f);
        Some(Uc1HeldEnvelope {
            attack_seconds: f32::from_bits(0x3db8_51ec) * m, attack_shape: -5.,
            hold_level: 1., release_seconds: f32::from_bits(time) * m,
            release_shape: shape,
        })
    }
}

impl Uc1ToneGrain {
    /// BCUS98103 allocates a default voice note 60/fine 0 at
    /// 717bbc. 70e520/70e57c consume the authored center and fine.
    /// This narrow branch decodes a neutral request and no tone
    /// finetuning or bend, preserving the original 12-bit
    /// voice pitch (1× = 4096), not a guessed linear conversion.
    fn neutral_pitch(self) -> Option<u16> {
        if self.fine != 0 || self.pitch_bend != 0 { return None; }
        let center = i32::from(self.center).abs();
        let step = 60 - center;
        let octave = step.div_euclid(12);
        // Q15 table at 101609ac; fine 0 selects unity (101609dc).
        const SEMITONE: [u32; 12] = [32768, 34716, 36780, 38967, 41285,
            43740, 46340, 49096, 52015, 55108, 58385, 61857];
        let base = if octave >= 0 { 4096u32 << octave } else { 4096u32 >> -octave };
        let mut pitch = base.checked_mul(SEMITONE[step.rem_euclid(12) as usize])? >> 15;
        // 70ea8c converts a negative center to its magnitude;
        // 70e690..70e69c then applies the separate fixed scale.
        if self.center < 0 { pitch = pitch.checked_mul(0x1_0f4a)? >> 16; }
        u16::try_from(pitch).ok().filter(|&p| (1..=0x3fff).contains(&p))
    }
}

fn be(b: &[u8], o: usize) -> Result<u32> {
    Ok(u32::from_be_bytes(b.get(o..o + 4).context("Scream bank truncated")?.try_into()?))
}

/// UC1 Scream 0x70964c/0x709664 selects the name table at bank+0x38
/// and its resolved array at table+8. 0x7096bc..0x709724 walks 20-byte
/// entries in one of 32 buckets, ending at a zero word. It compares all
/// 16 inline name bytes and returns the big-endian sound index (+16,
/// 0x70973c). No UC2 string offsets, hash entries or next links are present.
fn uc1_bank_names(b: &[u8], table: usize, n: usize) -> Result<Vec<(usize, String)>> {
    if n == 0 { return Ok(Vec::new()); }
    ensure!(be(b, 8)? & 0x100 != 0, "UC1 SBlk does not publish a named sound table");
    let relative = be(b, table + 8)? as usize;
    ensure!(relative >= 0x58 && relative % 4 == 0, "UC1 SBlk name array offset");
    let names = table + relative;
    let rows = b.get(names..names + (n + 32) * 20).context("UC1 SBlk name array extent")?;
    let mut out = Vec::with_capacity(n);
    let mut covered = vec![false; n + 32];
    for bucket in 0..32 {
        let at = table + 0x18 + 2 * bucket;
        let first = u16::from_be_bytes(b.get(at..at + 2).context("UC1 SBlk name bucket")?.try_into()?) as usize;
        ensure!(first < covered.len(), "UC1 SBlk name bucket index");
        let mut terminated = false;
        for (slot, row) in rows.chunks_exact(20).enumerate().skip(first) {
            if row[..4] == [0; 4] { terminated = true; break; }
            ensure!(!covered[slot], "UC1 SBlk name bucket overlaps");
            covered[slot] = true;
            let end = row[..16].iter().position(|&x| x == 0).unwrap_or(16);
            let name = std::str::from_utf8(&row[..end])?;
            // Authored surface sounds may contain ordinary spaces.
            ensure!(!name.is_empty() && name.bytes().all(|b| (b' '..=b'~').contains(&b)), "invalid UC1 SBlk sound name");
            let index = u16::from_be_bytes([row[16], row[17]]) as usize;
            out.push((index, name.to_owned()));
        }
        ensure!(terminated, "unterminated UC1 SBlk name bucket");
    }
    ensure!(out.len() == n, "UC1 SBlk named sound count");
    Ok(out)
}

impl Bank {
    /// Read a bank's header and sound block (the samples stay on disc).
    pub fn read(name: &str, reader: Arc<dyn AssetReader>) -> Result<Self> {
        Self::read_family(name, reader, false)
    }

    pub(crate) fn read_uc1(name: &str, reader: Arc<dyn AssetReader>) -> Result<Self> {
        Self::read_family(name, reader, true)
    }

    fn read_family(name: &str, reader: Arc<dyn AssetReader>, uc1: bool) -> Result<Self> {
        let mut head = [0u8; 32];
        reader.read_at(0, &mut head)?;
        ensure!(be(&head, 0)? == 3 && be(&head, 4)? >= 2, "Scream bank header");
        let (o0, s0, o1, s1) = (be(&head, 8)? as usize, be(&head, 12)? as usize, be(&head, 16)?, be(&head, 20)?);
        ensure!(s0 <= MAX_SECTION && s0 >= 0x40, "SBlk size");
        let mut b = vec![0u8; s0];
        reader.read_at(o0 as u64, &mut b)?;
        ensure!(&b[..4] == b"klBS", "not an SBlk block");
        let count = be(&b, 0x14)? as usize;
        let grains = (be(&b, 0x18)? >> 16) as usize;
        let (sounds, grain_base, data, table) = (be(&b, 0x1c)? as usize, be(&b, 0x20)? as usize, be(&b, 0x34)? as usize, be(&b, 0x38)? as usize);
        ensure!(count <= 65536 && grains <= 1 << 20, "SBlk counts");
        let mut by_index = vec![String::new(); count];
        let mut out = HashMap::with_capacity(count);
        let mut uc1_simple = uc1.then(std::collections::HashSet::new);
        let mut uc1_tone_grains = HashMap::new();
        for (index, sound_name) in if uc1 {
            uc1_bank_names(&b, table, count)?
        } else {
            let strings = table + be(&b, table + 12)? as usize;
            (0..count).map(|i| {
                let r = table + 0x10 + 16 * i;
                let at = strings + be(&b, r)? as usize;
                let text = b.get(at..).context("SBlk name")?;
                let end = text.iter().position(|c| *c == 0).unwrap_or(text.len());
                let name = String::from_utf8_lossy(&text[..end]).into_owned();
                let index = u16::from_be_bytes(b.get(r + 12..r + 14).context("SBlk name record")?.try_into()?) as usize;
                Ok((index, name))
            }).collect::<Result<Vec<_>>>()?
        } {
            ensure!(index < count && by_index[index].is_empty(), "invalid or repeated SBlk sound index");
            let s = sounds + 12 * index;
            let volume = *b.get(s).context("SBlk sound")?;
            let n = *b.get(s + 4).context("SBlk sound")? as usize;
            let first = grain_base + be(&b, s + 8)? as usize;
            let (mut tones, mut refs) = (Vec::new(), Vec::new());
            let mut streams = Vec::new();
            let mut tone_grains = Vec::new();
            for g in 0..n {
                let w = be(&b, first + 8 * g)?;
                let t = data + (w & 0x00ff_ffff) as usize;
                match w >> 24 {
                    GRAIN_STREAM => {
                        let off=be(&b,t+16)?;
                        if off<s1 {
                            let mut name=vec![0; ((s1-off) as usize).min(256)];
                            reader.read_at(u64::from(o1)+u64::from(off),&mut name)?;
                            if let Some(n)=name.iter().position(|&v|v==0)
                                && let Ok(file)=std::str::from_utf8(&name[..n])
                                && file.to_ascii_lowercase().ends_with(".xvag")
                                && !file.contains(['/', '\\', ':']) && !file.starts_with('.') {
                                streams.push(Stream{file:file.to_owned(),volume:b[t+1] as i8});
                            }
                        }
                    }
                    GRAIN_TONE => {
                        let (offset, size) = (be(&b, t + 16)?, be(&b, t + 20)?);
                        ensure!(u64::from(offset) + u64::from(size) <= u64::from(s1), "tone outside the sample data");
                        tones.push(Tone { offset, size, volume: b[t + 1] as i8 });
                        if uc1 {
                            tone_grains.push(Uc1ToneGrain {
                                delay: be(&b, first + 8 * g + 4)?,
                                center: b[t + 2] as i8, fine: b[t + 3] as i8, pitch_bend: b[t + 9] as i8,
                                // 719ef0/719ef4 loads the signed pan; 70e6d4
                                // reads the flags while the tone is admitted.
                                pan_degrees: i16::from_be_bytes([b[t+4], b[t+5]]),
                                adsr: [u16::from_be_bytes([b[t+10], b[t+11]]),
                                    u16::from_be_bytes([b[t+12], b[t+13]])],
                                flags: u16::from_be_bytes([b[t+14], b[t+15]]),
                            });
                        }
                    }
                    GRAIN_SOUND if be(&b, t + 12)? == u32::MAX => {
                        let text = b.get(t + 20..t + 52).context("sound reference")?;
                        let end = text.iter().position(|c| *c == 0).unwrap_or(text.len());
                        refs.push(SoundRef::Name(String::from_utf8_lossy(&text[..end]).into_owned()));
                    }
                    GRAIN_SOUND if be(&b, t + 12)? == 0 => refs.push(SoundRef::Index(u16::from(*b.get(t + 8).context("sound reference")?))),
                    _ => {}
                }
            }
            if n == 1 && tones.len() == 1 && be(&b, first + 4)? == 0
                && let Some(simple) = &mut uc1_simple
            {
                simple.insert(sound_name.clone());
            }
            if uc1 && n > 0 && tone_grains.len() == n {
                uc1_tone_grains.insert(sound_name.clone(), tone_grains);
            }
            by_index[index] = sound_name.clone();
            out.insert(sound_name, BankSound { volume, tones, streams, refs });
        }
        Ok(Self { name: name.to_owned(), sounds: out, by_index, uc1_simple, uc1_tone_grains, samples: (u64::from(o1), u64::from(s1)), reader })
    }

    /// Direct tone schedule in source mix frames, not game/cue frames.
    /// BCUS98103 installs 710f80 as the audio-buffer callback (71108c →
    /// 71d6c8, invoked at 71eb60). It runs the grain tick at 70d390 and
    /// returns 200 frames in the original 48 kHz output mode. 7175ec
    /// seeds the first signed countdown; 715054 adds each following
    /// grain's delay to the previous native return. The direct tone at
    /// 719c90 returns 0 (71a0d8), so zero delay shares the same tick.
    /// This reconstructs only start-now, nonnegative schedules.
    pub(crate) fn uc1_direct_tone_starts(&self, name: &str) -> Option<Vec<u32>> {
        let grains = self.uc1_tone_grains.get(name)?;
        if grains.first()?.delay != 0 { return None; }
        let mut frames = 0u32;
        grains.iter().map(|g| {
            let countdown = u32::try_from(i16::try_from(g.delay).ok()?).ok()?;
            frames = frames.checked_add(u32::checked_mul(countdown, 200)?)?;
            Some(frames)
        }).collect()
    }

    /// All-or-nothing original direct voice records. Unsupported branch
    /// grains and non-neutral pitch producers are not flattened into one
    /// sample. Pan and envelope stay attached to the scheduled voice.
    pub(crate) fn uc1_direct_voices(&self, name: &str) -> Option<Vec<Uc1ToneVoice>> {
        let grains = self.uc1_tone_grains.get(name)?;
        let sound = self.sounds.get(name)?;
        if grains.len() != sound.tones.len() { return None; }
        self.uc1_direct_tone_starts(name)?.into_iter().zip(grains).zip(&sound.tones)
            .map(|((start_frame, grain), &tone)| Some(Uc1ToneVoice {
                start_frame, pitch_q12: grain.neutral_pitch()?, pan_degrees: grain.pan_degrees,
                adsr: grain.adsr, flags: grain.flags, tone,
            })).collect()
    }

    pub(crate) fn uc1_neutral_tone_pitch(&self, name: &str, grain: usize) -> Option<u16> {
        self.uc1_tone_grains.get(name)?.get(grain)?.neutral_pitch()
    }

    /// Resolve the source format from the UC1 grain, not from sample bytes.
    /// 70e6d4..70e6e8 supplies bits 6 (loop) and 7 (PCM) from tone +0xe to
    /// 710be0. The unlooped PCM branch 710dd8 skips a 16-byte header, uses
    /// half the remaining byte count as the length and passes codec 1.
    /// Leave the unrelated MP3 and VAG paths unchanged.
    #[cfg(any(feature = "runtime", test))]
    pub(crate) fn wave_for_named_tone(&self, name: &str, grain: usize, tone: Tone)
        -> Result<(Vec<u8>, Option<u64>)>
    {
        let flags = self.uc1_tone_grains.get(name).and_then(|g| g.get(grain)).map_or(0, |g|g.flags);
        if flags & 0x80 == 0 { return self.wave(tone); }
        ensure!(flags & 0x40 == 0, "unverified UC1 PCM loop");
        ensure!(self.sounds.get(name).and_then(|s|s.tones.get(grain))==Some(&tone), "UC1 tone identity");
        let bytes = self.tone_data(tone)?;
        Ok((decode_uc1_pcm_one_shot(&bytes)?,None))
    }

    /// A tone as an encoded stream the host decodes, and its loop start
    /// frame. Tones are raw PS-ADPCM (VAG loop flags: 0x04 start, 0x02
    /// repeat), converted to WAVE, or MP3 behind a 0x80-byte header
    /// `{1, codec 3, …, +0x0C rate, …, +0x34 data size}`, passed through.
    pub fn wave(&self, tone: Tone) -> Result<(Vec<u8>, Option<u64>)> {
        let adpcm = self.tone_data(tone)?;
        let size = adpcm.len();
        if size >= 0x80 && be(&adpcm, 0)? == 1 && be(&adpcm, 4)? == TONE_MP3 {
            let len = be(&adpcm, 0x34)? as usize;
            let data = adpcm.get(0x80..0x80 + len).context("MP3 tone size")?;
            ensure!(data.len() >= 2 && data[0] == 0xff && data[1] & 0xe0 == 0xe0, "MP3 tone sync");
            return Ok((data.to_vec(), None));
        }
        let (pcm, looping) = decode_bank_adpcm(&adpcm)?;
        Ok((wave(&pcm, SAMPLE_RATE), looping))
    }

    fn tone_data(&self, tone: Tone) -> Result<Vec<u8>> {
        let size = tone.size as usize;
        ensure!(size <= MAX_SAMPLE, "tone size");
        ensure!(u64::from(tone.offset) + tone.size as u64 <= self.samples.1, "tone range");
        let mut data = vec![0u8; size];
        self.reader.read_at(self.samples.0 + u64::from(tone.offset), &mut data)?;
        Ok(data)
    }
}

#[cfg(any(feature = "runtime", test))]
fn decode_uc1_pcm_one_shot(bytes: &[u8]) -> Result<Vec<u8>> {
    let pcm = bytes.get(16..).context("UC1 PCM tone header")?;
    ensure!(!pcm.is_empty() && pcm.len() % 2 == 0, "UC1 PCM16 sample size");
    let pcm = pcm.chunks_exact(2).map(|p|i16::from_be_bytes([p[0],p[1]])).collect::<Vec<_>>();
    Ok(wave(&pcm,SAMPLE_RATE))
}

/// Raw source data before rate conversion, envelope and spatial mixing.
/// Sound programs can share these immutable source samples, never their
/// scheduled cursor or processing state.
fn decode_bank_adpcm(bytes: &[u8]) -> Result<(Vec<i16>, Option<u64>)> {
    ensure!(bytes.len() % 16 == 0, "PS-ADPCM tone size");
    let mut pcm = Vec::with_capacity(bytes.len() / 16 * 28);
    let mut hist = (0, 0);
    let (mut start, mut repeats) = (None, false);
    for (k, frame) in bytes.chunks_exact(16).enumerate() {
        let flags = frame[1];
        if flags & 0x04 != 0 && start.is_none() {
            start = Some(k as u64 * 28);
        }
        crysirror_audio::xvag::ps_adpcm_frame(frame.try_into()?, &mut hist, &mut pcm)?;
        if flags & 0x01 != 0 {
            repeats = flags & 0x02 != 0;
            break;
        }
    }
    ensure!(!pcm.is_empty(), "empty tone");
    Ok((pcm, if repeats { Some(start.unwrap_or(0)) } else { None }))
}

/// Positioned sound geometry passed from the native camera listener to
/// Scream (BCUS98103 4dd20 → 693418 → 69b38c). The basis fields here retain
/// the stock camera packet order +400, +416, +432; this does not guess how
/// a host view should populate those fields.
#[cfg(any(feature = "runtime", test))]
#[derive(Clone, Copy, Debug)]
pub(crate) struct Uc1ListenerFrame {
    pub(crate) origin: [f32; 3],
    pub(crate) axis_400: [f32; 3],
    pub(crate) axis_416: [f32; 3],
    pub(crate) axis_432: [f32; 3],
}

#[cfg(any(feature = "runtime", test))]
impl Uc1ListenerFrame {
    /// Main positioned branch, without secondary-listener/distance
    /// blending. Returns distance, original signed elevation in degrees
    /// (listener minus source), and optionally the native azimuth.
    /// An undefined planar direction is not promoted to a facing angle.
    pub(crate) fn project(self, source: [f32; 3], write_azimuth: bool)
        -> Option<(f32, f32, Option<f32>)>
    {
        if !self.origin.iter().chain(&source).chain(&self.axis_400)
            .chain(&self.axis_416).chain(&self.axis_432).all(|v| v.is_finite()) {
            return None;
        }
        let [x, y, z] = std::array::from_fn(|i| self.origin[i] - source[i]);
        let dot = |axis: [f32; 3]| z.mul_add(axis[2], x.mul_add(axis[0], y * axis[1]));
        let distance = z.mul_add(z, x.mul_add(x, y * y)).sqrt();
        if !distance.is_finite() { return None; }
        const DEGREES: f32 = f32::from_bits(0x4265_2ee1);
        let elevation = if distance > 0. {
            crate::uc1_player_graph::original_aim_asin(dot(self.axis_416) / distance)? * DEGREES
        } else {
            0.
        };
        let azimuth = if write_azimuth {
            let side = dot(self.axis_400);
            let longitudinal = dot(self.axis_432);
            if !side.is_finite() || !longitudinal.is_finite() { return None; }
            if side == 0. && longitudinal == 0. {
                None
            } else {
                let native = crate::uc1_player_graph::original_atan2(side, longitudinal)?;
                let mut angle = (f32::from_bits(0x4049_0fdb) - native) * DEGREES;
                if angle < 0. { angle += 360.; }
                if angle >= 360. { angle -= 360.; }
                Some(angle)
            }
        } else {
            None
        };
        elevation.is_finite().then_some((distance, elevation, azimuth))
    }
}

/// Scream cache-miss positioning defaults from stock 68c1b0/68cb7c.
/// Only the vertically ungated, linear, zero-width profile is admitted.
/// This is not a claim that every named cue uses the fallback source.
#[cfg(test)]
pub(crate) struct Uc1DefaultSource {
    near: f32,
    far: f32,
    near_gain: f32,
    far_gain: f32,
}

#[cfg(test)]
impl Uc1DefaultSource {
    pub(crate) fn read_stock(elf: &[u8]) -> Result<Self> {
        // Game TOC slot −30044 selects local TOC 0x7b6230. Its
        // −32748 selects the 13 float defaults that 68c1b0 copies.
        let word = |off: usize| -> Result<u32> { be(elf, off) };
        ensure!(word(0x7d_3190 - 30_044 - 0x1_0000)? == 0x7b_6230
            && word(0x7b_6230 - 32_748 - 0x1_0000)? == 0x1007_2988
            && word(0x69_ba60 - 0x1_0000)? == 0xef8d_f83a,
            "UC1 Scream source factory revision");
        let offset = 0x7c_0000 + 0x7_2988;
        let mut values = [0.; 13];
        for (i, value) in values.iter_mut().enumerate() {
            *value = f32::from_bits(word(offset + i * 4)?);
        }
        ensure!(values == [5., 5., 1., 100., 0., 0., 1., 0., 5., 0., 10., 0., 1.],
            "unverified Scream default source");
        Ok(Self { near: values[0], far: values[3], near_gain: values[2], far_gain: values[5] })
    }

    pub(crate) fn gain_at_distance(&self, distance: f32) -> Option<f32> {
        if !distance.is_finite() || distance < 0. { return None; }
        Some(if distance >= self.far { self.far_gain }
        else if distance <= self.near { self.near_gain }
        else {
            // 69ba3c..69ba60: uses the right endpoint as addend.
            ((self.far - distance) / (self.far - self.near))
                .mul_add(self.near_gain - self.far_gain, self.far_gain)
        })
    }
}

/// Original two-word Polar Panner coefficient per 16-byte row. This
/// has 16 equal-power interpolation intervals, not an equal-power
/// formula evaluated with platform sin/cos. 922338/932c78 address
/// identical tables in the two installed BCUS98103 sound SPU images.
/// No speaker positions or output channel topology are invented here.
#[cfg(any(feature = "runtime", test))]
pub(crate) const UC1_POLPAN_COS: [[u32; 2]; 17] = [
    [0x3f80_0000, 0x3b9d_c97f], [0x3f7e_c46d, 0x3c6b_ebc1],
    [0x3f7b_14bd, 0x3cc3_5661], [0x3f74_fa0a, 0x3d07_6ad0],
    [0x3f6c_835d, 0x3d2b_dc6f], [0x3f61_c596, 0x3d4e_a660],
    [0x3f54_db31, 0x3d6f_72df], [0x3f45_e402, 0x3d86_f87f],
    [0x3f35_04f3, 0x3d94_eacf], [0x3f22_6798, 0x3da1_6e00],
    [0x3f0e_39d9, 0x3dac_6323], [0x3ef1_5ae8, 0x3db5_af54],
    [0x3ec3_ef14, 0x3dbd_3b8f], [0x3e94_a02f, 0x3dc2_f541],
    [0x3e47_c5bf, 0x3dc6_ce4d], [0x3dc8_bd30, 0x3dc8_bd30],
    [0, 0],
];

/// 922320..922394/9223ec. Takes the already normalized, nonnegative
/// speaker interval coordinate. The actual panner derives that number
/// from the voice angular span and native speaker geometry upstream.
#[cfg(any(feature = "runtime", test))]
pub(crate) fn uc1_polpan_equal_power(interval: f32) -> Option<f32> {
    if !interval.is_finite() || interval < 0. { return None; }
    let position = interval.min(16.);
    let whole = position as usize;
    let [base, decrement] = UC1_POLPAN_COS[whole].map(f32::from_bits);
    let fraction = position - whole as f32;
    // These are finite positive numbers within the original FLT range.
    // SPU single precision rounds toward zero; no subnormal or
    // extended-exponent behavior is needed for these table entries.
    let projected = f64::from(base) - f64::from(decrement) * f64::from(fraction);
    Some(uc1_spu_rounded(projected))
}

#[cfg(any(feature = "runtime", test))]
fn uc1_spu_rounded(value: f64) -> f32 {
    let rounded = value as f32;
    if f64::from(rounded).abs() > value.abs() {
        f32::from_bits(rounded.to_bits() - 1)
    } else { rounded }
}

/// Two stock hardware speaker slots, in native bus order (IDs 1 and 6),
/// before any downmix/device interleave. 71d808..71d820 posts mask 0x42
/// and the two angles to SPU 921cc8. PolPan then evaluates both ends of
/// the source's angular span at 922260..922400. Keeping the greatest
/// result is intentional; ignoring the width produces a different mix.
/// This does not select a platform output mode or a voice's live angles.
#[cfg(any(feature = "runtime", test))]
pub(crate) fn uc1_stereo_sector_gains(azimuth: f32, span: f32) -> Option<[f32; 2]> {
    let tau = f32::from_bits(0x40c9_0fda);
    if !azimuth.is_finite() || !span.is_finite() || !(0. ..=tau).contains(&azimuth)
        || !(0. ..=tau).contains(&span) { return None; }
    let round = uc1_spu_rounded;
    let begin = round(f64::from(azimuth) - 0.5 * f64::from(span));
    let end = round(f64::from(azimuth) + 0.5 * f64::from(span));
    let add = |a, b| round(f64::from(a) + f64::from(b));
    let sub = |a, b| round(f64::from(a) - f64::from(b));
    let mul = |a, b| round(f64::from(a) * f64::from(b));
    let wrap = |a| {
        let a = if a < 0. { add(a, tau) } else { a };
        if a > tau { sub(a, tau) } else { a }
    };
    let normalization = f32::from_bits(0x40a2_f983);
    let gains = [0x3fc9_0fdb, 0x4096_cbe4].map(|bits| {
        let speaker = f32::from_bits(bits);
        let end_from_speaker = wrap(sub(end, speaker));
        let speaker_from_begin = wrap(sub(speaker, begin));
        if sub(add(end_from_speaker, speaker_from_begin), f32::from_bits(0x3586_37bd)) <= span {
            return Some(1.);
        }
        let before = uc1_polpan_equal_power(mul(sub(tau, speaker_from_begin), normalization))?;
        let after = uc1_polpan_equal_power(mul(sub(tau, end_from_speaker), normalization))?;
        Some(before.max(after))
    });
    Some([gains[0]?, gains[1]?])
}

/// The installed mono Scream SPU resampler (BCUS98103 0x93cac0).
/// The current host mixer’s linear interpolation is not equivalent:
/// the PS3 uses 256 phases and four history taps, with the two
/// alternating lanes added before the final sum. Read the original
/// coefficient data from the user's image instead of baking the table
/// into the compatibility engine.
#[cfg(any(feature = "runtime", test))]
pub(crate) struct Uc1MonoResampler([[f32; 4]; 256]);

#[cfg(any(feature = "runtime", test))]
impl Uc1MonoResampler {
    pub(crate) fn from_asset(elf: &dyn AssetReader) -> Result<Self> {
        use crysirror_resource::read_exact_at;
        let mut header = [0; 20];
        read_exact_at(elf, 0, &mut header)?;
        ensure!(&header[..6] == b"\x7fELF\x02\x02" && header[18..20] == [0, 21],
            "not UC1 PPC64 ELF");
        let mut signature = [0; 8];
        read_exact_at(elf, 0x93_cac0, &mut signature)?;
        let mut instruction = [0; 4];
        read_exact_at(elf, 0x93_cb48, &mut instruction)?;
        Self::check_signature(&signature, &instruction)?;
        let mut table = [0; 4096];
        read_exact_at(elf, 0x94_0780, &mut table)?;
        Self::read_table(&table)
    }

    #[cfg(test)]
    pub(crate) fn read_stock(elf: &[u8]) -> Result<Self> {
        let range = |a: usize, b: usize| elf.get(a..b).context("UC1 EBOOT sampler range");
        ensure!(range(0, 6)? == b"\x7fELF\x02\x02", "not UC1 PPC64 ELF");
        Self::check_signature(range(0x93_cac0, 0x93_cac8)?, range(0x93_cb48, 0x93_cb4c)?)?;
        Self::read_table(range(0x94_0780, 0x94_1780)?)
    }

    fn check_signature(signature: &[u8], instruction: &[u8]) -> Result<()> {
        ensure!(signature == [0x41, 0x00, 0x00, 0x82, 0x34, 0x00, 0x01, 0x87]
            && instruction == [0x42, 0x95, 0x60, 0x16],
            "UC1 Scream mono resampler revision");
        Ok(())
    }

    fn read_table(bytes: &[u8]) -> Result<Self> {
        ensure!(bytes.len() == 4096, "UC1 Scream resampler table length");
        let mut coefficients = [[0.; 4]; 256];
        for (out, encoded) in coefficients.iter_mut().flatten()
            .zip(bytes.chunks_exact(4)) {
            *out = f32::from_be_bytes(encoded.try_into()?);
            ensure!(out.is_finite() && (-0.001..=1.).contains(out),
                "UC1 Scream resampler coefficient");
        }
        ensure!(coefficients[0].map(f32::to_bits) ==
                [0x3e16_3800, 0x3f33_6600, 0x3e18_3800, 0xb7ff_fffc]
            && coefficients.iter().zip(coefficients.iter().rev()).all(|(l, r)|
                l.iter().zip(r.iter().rev()).all(|(x, y)| x.to_bits() == y.to_bits())),
            "UC1 Scream resampler table shape");
        Ok(Self(coefficients))
    }

    /// Sample prepared floating-point inputs at an already computed Q12
    /// phase. The source cursor is the newest tap; older taps at −3,
    /// −2 and −1 are supplied from the voice's cache, not guessed.
    pub(crate) fn sample(&self, fraction: u16, oldest_to_newest: [f32; 4]) -> Option<f32> {
        if fraction >= 4096 || !oldest_to_newest.into_iter().all(f32::is_finite) { return None; }
        let coefficients = self.0[usize::from(fraction >> 4)];
        let [a, b, c, d] = std::array::from_fn(|i| uc1_spu_rounded(
            f64::from(coefficients[i]) * f64::from(oldest_to_newest[i])));
        let even = uc1_spu_rounded(f64::from(a) + f64::from(c));
        let odd = uc1_spu_rounded(f64::from(b) + f64::from(d));
        Some(uc1_spu_rounded(f64::from(even) + f64::from(odd)))
    }
}

/// Unit-source attack traced through the original 48 kHz Scream SPU
/// (`9368b8` envelope init and `93d040` mixing). This is a small fixed
/// profile, not a general ADSR approximation. The reciprocal seed used
/// in the reference model is idealized before stock Newton refinement.
#[cfg(any(feature = "runtime", test))]
const UC1_UNDERDECK_ATTACK: [u32; 16] = [
    0x3455_3852, 0x3e8a_584e, 0x3eef_8f69, 0x3f1c_ce31,
    0x3f37_e4ce, 0x3f4b_b646, 0x3f5a_361a, 0x3f64_d1bc,
    0x3f6c_9489, 0x3f72_421c, 0x3f76_6991, 0x3f79_739b,
    0x3f7b_acd6, 0x3f7d_4d4a, 0x3f7e_7dfa, 0x3f7f_5ce3,
];

#[cfg(any(feature = "runtime", test))]
#[derive(Debug)]
pub(crate) struct Uc1PreparedDryVoice {
    pub(crate) packet: Uc1ToneVoice,
    pub(crate) pcm: Arc<[i16]>,
}

#[cfg(any(feature = "runtime", test))]
impl Uc1PreparedDryVoice {
    /// Q12 integer tap before interpolation. Use the output clock, not
    /// game ticks; at the exact EOF the source cannot be sampled.
    #[cfg(test)]
    pub(crate) fn source_tap_at(&self, output_frame: u32) -> Option<(i16, u16)> {
        let elapsed = u64::from(output_frame.checked_sub(self.packet.start_frame)?);
        let phase = elapsed * u64::from(self.packet.pitch_q12);
        Some((*self.pcm.get(usize::try_from(phase >> 12).ok()?)?, (phase & 4095) as u16))
    }

    /// Generate an independent 48 kHz dry PCM tape, including authored
    /// delayed start. Pass the decoder's initial filter history explicitly;
    /// this does not prove the native voice cache is cleared on allocation.
    /// A dry tape ends with source EOF, before any bus or release effects.
    pub(crate) fn render_tape(&self, resampler: &Uc1MonoResampler, initial: [i16; 3])
        -> Result<crysirror_core::service::PcmAudio>
    {
        ensure!(self.packet.held_envelope().is_some(), "unverified Scream envelope");
        self.render_max_sustain_attack_tape(resampler, initial)
    }

    // Only callers which have established the original rate-0
    // exponential attack, full sustain and one-shot transport may
    // use this dry tape.
    fn render_max_sustain_attack_tape(&self, resampler: &Uc1MonoResampler, initial: [i16; 3])
        -> Result<crysirror_core::service::PcmAudio>
    {
        let pitch = u64::from(self.packet.pitch_q12);
        ensure!(pitch > 0, "invalid Scream dry tape pitch");
        let duration = (self.pcm.len() as u64 * 4096).div_ceil(pitch) as usize;
        let start = self.packet.start_frame as usize;
        let end = start.checked_add(duration).context("Scream dry tape end")?;
        ensure!((1..=192_000).contains(&end), "Scream dry tape budget");
        let mut frames = vec![[0.; 2]; start];
        frames.reserve_exact(duration);
        for frame in 0..duration {
            let phase = frame as u64 * pitch;
            let newest = (phase >> 12) as isize;
            let taps = std::array::from_fn(|i| {
                let index = newest + i as isize - 3;
                let pcm = if index < 0 { initial[(index + 3) as usize] }
                    else { self.pcm[index as usize] };
                f32::from(pcm) / 32768.
            });
            let filtered = resampler.sample((phase & 4095) as u16, taps)
                .context("invalid Scream resampler phase or sample")?;
            let gain = UC1_UNDERDECK_ATTACK.get(frame).copied().map(f32::from_bits).unwrap_or(1.);
            frames.push([uc1_spu_rounded(f64::from(filtered) * f64::from(gain)); 2]);
        }
        Ok(crysirror_core::service::PcmAudio::new(48_000, frames)?)
    }
}

/// Exact installed UC1 title-only single-tone programs.
#[cfg(any(feature = "runtime", test))]
#[derive(Clone, Copy)]
pub(crate) enum Uc1TitleCue {
    Cycle,
    Change,
    Select,
}

#[cfg(any(feature = "runtime", test))]
impl Uc1TitleCue {
    pub(crate) fn label(self) -> &'static str {
        match self { Self::Cycle => "cycle", Self::Change => "change", Self::Select => "select" }
    }
}

#[cfg(any(feature = "runtime", test))]
impl Bank {
    /// Independently validate the requested original common-bank title
    /// grain. Produce a dry one-shot tape, not a general Scream mapping.
    pub(crate) fn uc1_title_cue_tape(&self, cue: Uc1TitleCue, resampler: &Uc1MonoResampler)
        -> Result<(crysirror_core::service::PcmAudio, u16)>
    {
        let name = cue.label();
        let (index, center, adsr, volume, offset, size, semitone, extent) = match cue {
            Uc1TitleCue::Cycle => (2, -63, [0x80ff, 0x9fcf], (100,100), 90432, 52432, 52_015, 91_728),
            Uc1TitleCue::Change => (4, -68, [0x80ff, 0x9fce], (110,127), 559024, 24064, 38_967, 42_084),
            Uc1TitleCue::Select => (0, -65, [0x80ff, 0x9fc0], (127,127), 695936, 33136, 46_340, 57_960),
        };
        ensure!(self.name == "common.bnk" && self.by_index.get(index).is_some_and(|n| n == name)
            && self.uc1_simple.as_ref().is_some_and(|set| set.contains(name)),
            "unverified UC1 title cue bank");
        let sound = self.sounds.get(name).context("stock title cue sound")?;
        let [tone] = sound.tones.as_slice() else { anyhow::bail!("stock title cue tone count"); };
        let grains = self.uc1_tone_grains.get(name).context("stock title cue grain")?;
        let [g] = grains.as_slice() else { anyhow::bail!("stock title cue grain count"); };
        ensure!((g.delay, g.center, g.fine, g.pitch_bend, g.pan_degrees, g.adsr, g.flags)
            == (0, center, 124, 0, 0, adsr, 0)
            && (sound.volume, tone.volume) == volume
            && (tone.offset, tone.size) == (offset, size),
            "unverified UC1 title cue asset");
        // 717BBC seeds note 60/fine 0. For these admitted authored
        // tones, 70E5AC..70E610 moves to note 59, fine table slot 124.
        // Semitone word at 101609AC differs with the authored centers
        // (index 8, 3 or 6). All are one octave below the base, and the
        // negative center enables 70E690's 0x10f4a compensation.
        let pitch_q12 = ((((2048u32 * semitone) >> 15) * 34653 >> 15) * 0x10f4a >> 16) as u16;
        let packet = Uc1ToneVoice { start_frame: 0, pitch_q12, pan_degrees: g.pan_degrees,
            adsr: g.adsr, flags: g.flags, tone: *tone };
        // 697798/6977AC -> 706834 clears the handler square flag;
        // the positive tone volume is still squared at 71A0A8.
        let q15 = packet.initial_q15_gain(sound.volume, false).context("stock title cue gain")?;
        let data = self.tone_data(*tone)?;
        let (samples, looping) = decode_bank_adpcm(&data)?;
        ensure!(looping.is_none() && samples.len() == extent, "stock title cue ADPCM extent");
        // 710958 -> 71E350 -> 722648: identical max-sustain attack
        // and hold; the differing release words are not baked into
        // these separate unlooped source tapes through source EOF.
        let prepared = Uc1PreparedDryVoice { packet, pcm: samples.into() };
        Ok((prepared.render_max_sustain_attack_tape(resampler, [0; 3])?, q15))
    }

    /// Limited dry-source preflight for this exact cue. Decode each distinct
    /// original ADPCM sample once. Reject looping, codecs and oversized
    /// records instead of assigning partial source state or fake silence.
    pub(crate) fn uc1_prepare_underdeck_sources(&self, name: &str) -> Result<Vec<Uc1PreparedDryVoice>> {
        ensure!(name == "explo-undr-deck", "unverified Scream source program");
        let packets = self.uc1_direct_voices(name).context("stock all-tone program")?;
        ensure!(packets.len() == 5, "Scream under-deck grain count");
        let mut sources: HashMap<(u32, u32), Arc<[i16]>> = HashMap::new();
        let mut output = Vec::with_capacity(packets.len());
        for packet in packets {
            let key = (packet.tone.offset, packet.tone.size);
            let pcm = match sources.get(&key) {
                Some(pcm) => Arc::clone(pcm),
                None => {
                    ensure!((packet.tone.size as usize) <= 512 * 1024, "Scream under-deck source budget");
                    let data = self.tone_data(packet.tone)?;
                    ensure!(data.len() < 0x80 || be(&data, 0)? != 1 || be(&data, 4)? != TONE_MP3,
                        "unverified Scream codec");
                    let (pcm, looping) = decode_bank_adpcm(&data)?;
                    ensure!(looping.is_none(), "unverified Scream loop");
                    let pcm: Arc<[i16]> = pcm.into();
                    sources.insert(key, Arc::clone(&pcm));
                    pcm
                }
            };
            output.push(Uc1PreparedDryVoice { packet, pcm });
        }
        Ok(output)
    }
}

/// Mono PCM16 as a WAVE stream.
fn wave(pcm: &[i16], rate: u32) -> Vec<u8> {
    let bytes = (pcm.len() * 2) as u32;
    let mut w = Vec::with_capacity(44 + pcm.len() * 2);
    w.extend_from_slice(b"RIFF");
    w.extend_from_slice(&(36 + bytes).to_le_bytes());
    w.extend_from_slice(b"WAVEfmt ");
    w.extend_from_slice(&16u32.to_le_bytes());
    w.extend_from_slice(&1u16.to_le_bytes());
    w.extend_from_slice(&1u16.to_le_bytes());
    w.extend_from_slice(&rate.to_le_bytes());
    w.extend_from_slice(&(rate * 2).to_le_bytes());
    w.extend_from_slice(&2u16.to_le_bytes());
    w.extend_from_slice(&16u16.to_le_bytes());
    w.extend_from_slice(b"data");
    w.extend_from_slice(&bytes.to_le_bytes());
    for s in pcm {
        w.extend_from_slice(&s.to_le_bytes());
    }
    w
}

/// Every bank's sounds by name.
#[derive(Clone, Default)]
pub struct Banks {
    pub banks: Vec<Bank>,
    index: HashMap<String, usize>,
}

impl Banks {
    pub fn add(&mut self, bank: Bank) {
        let k = self.banks.len();
        for name in bank.sounds.keys() {
            self.index.entry(name.clone()).or_insert(k);
        }
        self.banks.push(bank);
    }
    pub fn sound(&self, name: &str) -> Option<(&Bank, &BankSound)> {
        let bank = &self.banks[*self.index.get(name)?];
        Some((bank, bank.sounds.get(name)?))
    }

    /// The sound with tones that `name` plays: itself, or the first sound
    /// its references lead to.
    pub fn playable(&self, name: &str) -> Option<(&Bank, &BankSound)> {
        let mut at = self.sound(name)?;
        if let Some(simple) = &at.0.uc1_simple {
            return simple.contains(name).then_some(at);
        }
        for _ in 0..MAX_REF_DEPTH {
            if !at.1.tones.is_empty() || !at.1.streams.is_empty() {
                return Some(at);
            }
            at = at.1.refs.iter().find_map(|r| match r {
                SoundRef::Name(n) => self.sound(n),
                SoundRef::Index(i) => at.0.by_index.get(usize::from(*i)).and_then(|n| at.0.sounds.get(n)).map(|s| (at.0, s)),
            })?;
        }
        (!at.1.tones.is_empty() || !at.1.streams.is_empty()).then_some(at)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crysirror_core::service::MemoryAssetReader;

    /// A bank with one sound `boom` of one tone (two ADPCM frames, the
    /// second ending the sample).
    fn bank() -> Vec<u8> {
        let mut s = vec![0u8; 0x100];
        let w = |b: &mut Vec<u8>, at: usize, v: u32| b[at..at + 4].copy_from_slice(&v.to_be_bytes());
        s[..4].copy_from_slice(b"klBS");
        w(&mut s, 0x14, 1);
        w(&mut s, 0x18, 1 << 16);
        w(&mut s, 0x1c, 0x40);
        w(&mut s, 0x20, 0x4c);
        w(&mut s, 0x34, 0x54);
        w(&mut s, 0x38, 0x80);
        s[0x40] = 100;
        s[0x44] = 1;
        w(&mut s, 0x48, 0);
        w(&mut s, 0x4c, (1 << 24) | 0);
        w(&mut s, 0x54 + 16, 0);
        w(&mut s, 0x54 + 20, 32);
        w(&mut s, 0x80 + 12, 0x20);
        w(&mut s, 0x90, 0);
        // Empty hash bucket at +8; this is not the sound number at +12.
        w(&mut s, 0x98, u32::MAX);
        s[0xa0..0xa4].copy_from_slice(b"boom");
        let mut b = vec![0u8; 32];
        w(&mut b, 0, 3);
        w(&mut b, 4, 2);
        w(&mut b, 8, 32);
        w(&mut b, 12, s.len() as u32);
        w(&mut b, 16, 32 + s.len() as u32);
        w(&mut b, 20, 32);
        b.extend(s);
        let mut frames = [0u8; 32];
        frames[17] = 0x01;
        b.extend(frames);
        b
    }

    #[test]
    fn uc1_authored_neutral_pitch_bounds_and_keeps_nonzero_fine_unsupported() {
        let sample = |center| Uc1ToneGrain { delay: 0, center, fine: 0, pitch_bend: 0, pan_degrees: 0, adsr: [0; 2], flags: 0 };
        assert_eq!(sample(60).neutral_pitch(), Some(4096));
        assert_eq!(sample(-60).neutral_pitch(), Some(4340));
        assert_eq!(sample(-61).neutral_pitch(), Some(4096));
        assert_eq!(sample(-95).neutral_pitch(), Some(574));
        assert_eq!(sample(0).neutral_pitch(), None);
        assert_eq!(Uc1ToneGrain { fine: 1, ..sample(-60) }.neutral_pitch(), None);
        assert_eq!(Uc1ToneGrain { pitch_bend: -1, ..sample(-60) }.neutral_pitch(), None);
    }

    #[test]
    fn uc1_pcm_grain_uses_authored_source_type_and_skips_16_byte_header() -> Result<()> {
        let mut bytes=vec![0xa5;16];
        bytes.extend_from_slice(&[0x00,0x0e,0xff,0xd8,0x7f,0xff,0x80,0x00]);
        let wav=decode_uc1_pcm_one_shot(&bytes)?;
        assert_eq!(&wav[..4],b"RIFF");
        assert_eq!(&wav[44..], &[0x0e,0x00,0xd8,0xff,0xff,0x7f,0x00,0x80]);
        assert!(decode_uc1_pcm_one_shot(&bytes[..16]).is_err());
        assert!(decode_uc1_pcm_one_shot(&bytes[..17]).is_err());

        let b=Bank::read("legacy",Arc::new(MemoryAssetReader(bank().into())))?;
        let tone=b.sounds["boom"].tones[0];
        assert_eq!(b.wave_for_named_tone("boom",0,tone)?,b.wave(tone)?);
        Ok(())
    }

    #[test]
    fn bank_sound_tones_and_wave() {
        let bank = Bank::read("test", Arc::new(MemoryAssetReader(bank().into()))).unwrap();
        let s = &bank.sounds["boom"];
        assert_eq!(s.volume, 100);
        assert_eq!(s.tones, vec![Tone { offset: 0, size: 32, volume: 0 }]);
        let (w, looped) = bank.wave(s.tones[0]).unwrap();
        assert_eq!(&w[..4], b"RIFF");
        assert_eq!(w.len(), 44 + 2 * 56);
        assert_eq!(looped, None);
    }
}
