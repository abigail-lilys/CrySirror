//! Music and sampled sounds.
//!
//! A tune is the chip music of `AMUS.DAT`, or a track of the disc when the
//! script gives the page one and the player has the tracks as files. Sampled
//! sounds come from three archives, depending on the title.

use std::rc::Rc;
use std::sync::Arc;

use crysirror_system35::io::{Play, Side, SoundCommand, SoundSource, Voice, VoiceState};

use crate::engine::Engine;
use crate::music::{self, Score};

pub(crate) struct Audio {
    pub music: String,
    pub page: i32,
    /// Passes of the next tune. Zero for ever.
    pub passes: i32,
    pub tracks: [i32; 100],
    tune: Option<Tune>,
    /// Sounds the script gave numbers.
    pub waves: [i32; 256],
    pub wave: i32,
}

struct Tune {
    score: Rc<Score>,
    since: u64,
    passes: Option<u32>,
}

impl Default for Audio {
    fn default() -> Self {
        Self {
            music: "AMUS.DAT".into(),
            page: 0,
            passes: 0,
            tracks: [0; 100],
            tune: None,
            waves: [0; 256],
            wave: 0,
        }
    }
}

const MUSIC: Voice = Voice::Music;
const WAVE: Voice = Voice::Wave(0);

/// A WAVE file of bytes with one channel.
fn riff(rate: u32, samples: &[u8]) -> Arc<[u8]> {
    let mut out = b"RIFF".to_vec();
    let size = samples.len() as u32;
    out.extend((36 + size + size % 2).to_le_bytes());
    out.extend(b"WAVEfmt \x10\0\0\0\x01\0\x01\0");
    out.extend(rate.to_le_bytes());
    out.extend(rate.to_le_bytes());
    out.extend(b"\x01\0\x08\0data");
    out.extend(size.to_le_bytes());
    out.extend_from_slice(samples);
    out.resize(out.len().next_multiple_of(2), 0x80);
    out.into()
}
/// Two samples of four bits in each byte, the first one high.
fn nibbles(data: &[u8]) -> Vec<u8> {
    data.iter().flat_map(|b| [b & 0xf0, b << 4]).collect()
}

/// Samples of an `AMSE.DAT` page.
fn from_amse(data: &[u8]) -> Option<Arc<[u8]>> {
    let end = u32::from_le_bytes(data.get(8..12)?.try_into().ok()?) as usize;
    let body = data.get(12..end.min(data.len()))?;
    Some(riff(8000, &nibbles(body)))
}
/// Samples among the tunes. They end with a zero.
fn from_amus(data: &[u8]) -> Option<Arc<[u8]>> {
    let (rate, body) = match data {
        [b'M', b'P', 100, 0, low, high, ..] => {
            let rate = u32::from(u16::from_le_bytes([*low, *high])) * 100;
            (rate, data.get(16..)?)
        }
        _ => (8000, data),
    };
    let end = body.iter().position(|&b| b == 0)?;
    (rate > 0).then(|| riff(rate, &nibbles(&body[..end])))
}

impl Engine {
    fn sound(&mut self, command: SoundCommand) {
        self.io.borrow_mut().sound.push_back(command);
    }
    fn begin(&mut self, voice: Voice, source: SoundSource, passes: i32, loop_start: u64) {
        let playing = VoiceState {
            playing: true,
            ..VoiceState::default()
        };
        self.io.borrow_mut().voices.insert(voice, playing);
        self.sound(SoundCommand::Play(Play {
            voice,
            source,
            passes: (passes > 0).then_some(passes as u32),
            loop_start,
            loop_end: None,
            start_ms: 0,
            gain: 1.,
            swap_channels: false,
            side: Side::Both,
            fade_in_ms: 0,
        }));
    }
    fn end(&mut self, voice: Voice) {
        let known = self.io.borrow_mut().voices.remove(&voice);
        if known.is_some() {
            self.sound(SoundCommand::Stop { voice, fade_ms: 0 });
        }
    }
    fn playing(&self, voice: Voice) -> bool {
        let io = self.io.borrow();
        io.voices.get(&voice).is_some_and(|v| v.playing)
    }

    pub(crate) fn play_music(&mut self, page: i32) {
        if self.audio.page == page {
            return;
        }
        self.stop_music();
        if page <= 0 {
            return;
        }
        let passes = std::mem::take(&mut self.audio.passes);
        let track = self.audio.tracks.get(page as usize).map_or(0, |&t| t);
        if track > 0 && self.has_disc() {
            // Scripts do not count the data track in front.
            let file = self.options.playlist.get(track as usize + 1);
            match file.filter(|f| !f.is_empty()).cloned() {
                Some(f) => self.begin(MUSIC, SoundSource::File(f), passes, 0),
                None => return self.note(format!("disc track {track} is not in the list")),
            }
        } else {
            let Some(data) = self.files.page(&self.audio.music, page as usize) else {
                return self.note(format!("tune {page} is missing"));
            };
            let Some(score) = music::score(&data) else {
                return self.note(format!("tune {page} cannot be read"));
            };
            let ends = score.loop_start.is_none();
            let source = SoundSource::Encoded(score.pack().into());
            self.begin(MUSIC, source, if ends { 1 } else { passes }, score.repeat());
            self.audio.tune = Some(Tune {
                score: Rc::new(score),
                since: self.now(),
                passes: (passes > 0).then_some(passes as u32),
            });
        }
        self.audio.page = page;
    }
    pub(crate) fn stop_music(&mut self) {
        self.end(MUSIC);
        (self.audio.tune, self.audio.page) = (None, 0);
    }
    pub(crate) fn has_disc(&self) -> bool {
        !self.options.playlist.is_empty()
    }
    /// The last mark of the tune, and how often it has come round.
    pub(crate) fn music_mark(&self) -> (i32, i32) {
        self.audio.tune.as_ref().map_or((0, 0), |t| {
            let (mark, round) = t.score.at(self.now().saturating_sub(t.since));
            (mark.into(), round.into())
        })
    }
    /// Chip music counts as over once every voice has come round.
    pub(crate) fn music_plays(&self) -> bool {
        match &self.audio.tune {
            Some(t) if t.passes.is_none_or(|n| n == 1) => self.music_mark().1 == 0,
            _ => self.playing(MUSIC),
        }
    }

    pub(crate) fn play_wave(&mut self, page: i32, passes: i32) {
        self.stop_wave();
        let no = page.max(0) as usize;
        let source = self
            .files
            .page("AWAV.DAT", no)
            .filter(|d| d.starts_with(b"RIFF"))
            .or_else(|| from_amse(&self.files.page("AMSE.DAT", no)?))
            .or_else(|| from_amus(&self.files.page(&self.audio.music, no)?));
        match source {
            Some(d) => self.begin(WAVE, SoundSource::Encoded(d), passes, 0),
            None => self.note(format!("sound {page} is missing")),
        }
    }
    pub(crate) fn stop_wave(&mut self) {
        self.end(WAVE);
    }
    pub(crate) fn wave_plays(&self) -> bool {
        self.playing(WAVE)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn samples_become_wave_files() {
        let d = from_amus(b"MP\x64\0\x78\0\0\0\0\0\0\0\0\0\0\0\x8f\x7a\0rest").unwrap();
        assert_eq!(d[24..28], 12000u32.to_le_bytes());
        assert_eq!(d[40..], [4, 0, 0, 0, 0x80, 0xf0, 0x70, 0xa0]);
        assert_eq!(from_amus(b"\x8f\x7a"), None);
        let d = from_amse(b"\0\0\0\0\0\0\0\0\x0d\0\0\0\x12\x34").unwrap();
        assert_eq!(d[44..], [0x10, 0x20]);
    }
}
