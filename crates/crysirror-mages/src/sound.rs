// SPDX-License-Identifier: MPL-2.0
//! What plays on which channel, and what the scripts ask the host to play.

use crate::{bytes::u16_be, files::Mount};
use anyhow::Result;

/// Channels in the order of their numbers for the host.
pub mod channel {
    pub const SOUND: usize = 0;
    pub const VOICE: usize = 3;
    /// Voices played again from the backlog.
    pub const BACKLOG: usize = 6;
    pub const MUSIC: usize = 7;
    pub const COUNT: usize = 8;
}

#[derive(Clone, Debug, PartialEq)]
pub enum Request {
    Play {
        channel: usize,
        mount: Mount,
        id: u32,
        looping: bool,
    },
    Stop {
        channel: usize,
        fade_ms: f32,
    },
    Pause {
        channel: usize,
        paused: bool,
    },
}

/// A sound that plays, as far as the host has told.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Playing {
    pub id: u32,
    pub paused: bool,
    /// Set from the play request until the host publishes playback.
    pub pending: bool,
    /// A music stop has been sent, but the host still owns its fade.
    pub stopping: bool,
    /// Seconds, once the file is decoded.
    pub position: f32,
    pub duration: Option<f32>,
}

#[derive(Default)]
pub struct Sounds {
    pub playing: [Option<Playing>; channel::COUNT],
    pub requests: Vec<Request>,
    pub lips: Lips,
}

impl Sounds {
    pub fn play(&mut self, channel: usize, mount: Mount, id: i32, looping: bool) {
        let Ok(id) = u32::try_from(id) else {
            return;
        };
        self.playing[channel] = Some(Playing {
            id,
            pending: true,
            ..Default::default()
        });
        self.requests.push(Request::Play {
            channel,
            mount,
            id,
            looping,
        });
    }

    pub fn stop(&mut self, channel: usize, fade_ms: f32) {
        let Some(playing) = &mut self.playing[channel] else {
            return;
        };
        if channel == channel::MUSIC && fade_ms > 0. {
            if playing.stopping {
                return;
            }
            playing.stopping = true;
        } else {
            self.playing[channel] = None;
        }
        self.requests.push(Request::Stop { channel, fade_ms });
    }

    pub fn pause(&mut self, channel: usize, paused: bool) {
        if let Some(playing) = &mut self.playing[channel] {
            playing.paused = paused;
            self.requests.push(Request::Pause { channel, paused });
        }
    }

    pub fn is_playing(&self, channel: usize) -> bool {
        self.playing[channel].is_some_and(|playing| !playing.paused)
    }

    /// Seconds that a voice goes on for.
    pub fn voice_left(&self) -> Option<f32> {
        let playing = self.playing[channel::VOICE]?;
        Some((playing.duration? - playing.position).max(0.0))
    }

    /// How far a voice's mouth is open now, 0 to 3.
    pub fn mouth(&self, voice: usize) -> Option<u8> {
        let playing = self.playing[channel::VOICE..channel::BACKLOG]
            .get(voice)?
            .as_ref()?;
        if playing.pending
            || playing.paused
            || !playing.position.is_finite()
            || playing.position < 0.0
            || playing
                .duration
                .is_some_and(|end| !end.is_finite() || end - playing.position < f32::EPSILON)
        {
            return None;
        }
        Some(self.lips.at(playing.id, playing.position))
    }
}

/// Mouth movements by voice file: two bits for every sixth of a second.
///
/// The count and four-byte offsets are big-endian. Tick counts are
/// little-endian and may end in the middle of the final packed byte.
#[derive(Default)]
pub struct Lips {
    data: Vec<u8>,
    entries: Vec<(usize, usize)>,
}

impl Lips {
    pub fn new(data: Vec<u8>) -> Self {
        Self::parse(data).unwrap_or_default()
    }

    pub(crate) fn parse(data: Vec<u8>) -> Result<Self> {
        let count = usize::from(u16_be(&data, 0)?);
        let base = 4 + 4 * count;
        crate::bytes::slice(&data, 0, base)?;
        let mut entries = Vec::with_capacity(count);
        for index in 0..count {
            let at = 4 + 4 * index;
            let offset = base + 4 * usize::from(u16_be(&data, at)?);
            let ticks = usize::from(crate::bytes::u16(&data, at + 2)?);
            entries.push((offset, ticks));
        }
        // A corrupt length must not sample another voice. Entries may
        // share an offset or appear out of physical order.
        let mut starts: Vec<_> = entries
            .iter()
            .filter(|(_, ticks)| *ticks != 0)
            .map(|&(start, _)| start)
            .collect();
        starts.sort_unstable();
        for (start, ticks) in &mut entries {
            let start = *start;
            let next = starts.partition_point(|&at| at <= start);
            let end = starts
                .get(next)
                .copied()
                .unwrap_or(data.len())
                .min(data.len());
            *ticks = (*ticks).min(end.saturating_sub(start).saturating_mul(4));
        }
        Ok(Self { data, entries })
    }

    pub fn is_loaded(&self) -> bool {
        !self.data.is_empty()
    }

    fn at(&self, voice: u32, seconds: f32) -> u8 {
        let Some(&(start, ticks)) = self.entries.get(voice as usize) else {
            return 0;
        };
        if !seconds.is_finite() || seconds < 0.0 {
            return 0;
        }
        let step = (seconds * 6.0) as usize;
        if step >= ticks {
            return 0;
        }
        self.data[start + step / 4] >> (2 * (step % 4)) & 3
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn voices() -> Lips {
        Lips::new(vec![
            0,
            2,
            0,
            0, // two entries
            0,
            0,
            5,
            0, // five ticks from byte zero
            0,
            1,
            2,
            0, // two ticks from byte four
            0b11_10_01_00,
            0b11_11_11_01,
            255,
            255,
            0b11_11_01_10,
        ])
    }

    #[test]
    fn voice_ticks_stop_before_padding_and_the_next_entry() {
        let lips = voices();
        let ticks = |voice, tick: usize| lips.at(voice, tick as f32 / 6.0);
        assert_eq!(
            [0, 1, 2, 3, 4, 5, 16].map(|t| ticks(0, t)),
            [0, 1, 2, 3, 1, 0, 0]
        );
        assert_eq!([0, 1, 2].map(|t| ticks(1, t)), [2, 1, 0]);
        assert_eq!(ticks(2, 0), 0);
        for position in [-1.0, f32::NAN, f32::INFINITY] {
            assert_eq!(lips.at(1, position), 0);
        }
    }

    #[test]
    fn truncated_or_overlapping_entries_do_not_read_past_their_payload() {
        let mut data = voices().data;
        data[6..8].copy_from_slice(&u16::MAX.to_le_bytes());
        for len in 0..12 {
            assert!(!Lips::new(data[..len].to_vec()).is_loaded());
        }
        assert_eq!(Lips::new(data[..16].to_vec()).at(1, 0.0), 0);
        let lips = Lips::new(data);
        assert_eq!(lips.at(0, 16.0 / 6.0), 0);
        assert_eq!(lips.at(1, 0.0), 2);
    }

    #[test]
    fn only_active_voice_channels_drive_mouths() {
        let mut sounds = Sounds {
            lips: voices(),
            ..Default::default()
        };
        sounds.play(channel::VOICE, Mount::Voice, 1, false);
        assert_eq!(sounds.mouth(0), None);
        sounds.playing[channel::VOICE] = Some(Playing {
            id: 1,
            duration: Some(0.25),
            ..Default::default()
        });
        assert_eq!(sounds.mouth(0), Some(2));
        sounds.pause(channel::VOICE, true);
        assert_eq!(sounds.mouth(0), None);
        sounds.pause(channel::VOICE, false);
        sounds.playing[channel::VOICE].as_mut().unwrap().position = 0.25;
        assert_eq!(sounds.mouth(0), None);
        sounds.play(channel::BACKLOG, Mount::Voice, 1, false);
        assert_eq!(sounds.mouth(3), None);
        assert_eq!(sounds.mouth(usize::MAX), None);
    }
}
