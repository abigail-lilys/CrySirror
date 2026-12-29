// SPDX-License-Identifier: MPL-2.0
//! The player's options. The original keeps them in its save file at a place nobody has
//! described, so they have a file of their own.

use serde::{Deserialize, Serialize};

pub const FILE: &str = "options.json";
/// Voices with a switch of their own.
pub const VOICES: usize = 33;

/// Letters a second, from slowest to at once.
pub const TEXT_SPEEDS: [f32; 4] = [256.0 / 60.0, 768.0 / 60.0, 2048.0 / 60.0, 4096.0 / 60.0];
/// Letters a second that the text waits for on its own, from short to long.
pub const AUTO_SPEEDS: [f32; 3] = [2048.0 / 60.0, 768.0 / 60.0, 256.0 / 60.0];

/// When the game makes quick saves by itself.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum QuickSave {
    Triggers,
    Scenes,
    Both,
    Never,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    /// Indices into [`TEXT_SPEEDS`] and [`AUTO_SPEEDS`].
    pub text_speed: usize,
    pub auto_speed: usize,
    /// Skips only what was read before.
    pub skip_read: bool,
    /// Voiced lines appear at the speed of the voice.
    pub sync_voice: bool,
    /// The next line ends the voice.
    pub skip_voice: bool,
    pub quick_save: QuickSave,
    pub announce_tips: bool,
    /// Volumes in 0..=1.
    pub voice: f32,
    pub music: f32,
    pub sound: f32,
    pub movie: f32,
    /// Characters whose voice is off.
    pub muted: Vec<bool>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            text_speed: 1,
            auto_speed: 1,
            skip_read: true,
            sync_voice: true,
            skip_voice: false,
            quick_save: QuickSave::Both,
            announce_tips: true,
            voice: 0.5,
            music: 0.25,
            sound: 0.5,
            movie: 0.5,
            muted: vec![false; VOICES],
        }
    }
}

impl Config {
    /// Puts values that a damaged or foreign file may hold back into range.
    pub fn checked(mut self) -> Self {
        self.text_speed = self.text_speed.min(TEXT_SPEEDS.len() - 1);
        self.auto_speed = self.auto_speed.min(AUTO_SPEEDS.len() - 1);
        for volume in [
            &mut self.voice,
            &mut self.music,
            &mut self.sound,
            &mut self.movie,
        ] {
            *volume = if volume.is_finite() {
                volume.clamp(0.0, 1.0)
            } else {
                0.5
            };
        }
        self.muted.resize(VOICES, false);
        self
    }

    /// Letters a second; `None` for all at once.
    pub fn letters(&self) -> Option<f32> {
        (self.text_speed + 1 < TEXT_SPEEDS.len()).then(|| TEXT_SPEEDS[self.text_speed])
    }
}
