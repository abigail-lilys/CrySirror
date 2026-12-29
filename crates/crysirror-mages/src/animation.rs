// SPDX-License-Identifier: MPL-2.0
//! A value that runs between 0 (out) and 1 (in).

use crate::geometry::smoothstep;

/// The scripts' clock.
pub const FRAME: f32 = 1.0 / 60.0;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Repeat {
    #[default]
    Stop,
    Loop,
    /// Back and forth.
    Swing,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Animation {
    /// Seconds in and out.
    pub duration: [f32; 2],
    pub progress: f32,
    pub outward: bool,
    pub playing: bool,
    pub repeat: Repeat,
}

impl Animation {
    pub const fn new(inward: f32, outward: f32) -> Self {
        Self {
            duration: [inward, outward],
            progress: 0.0,
            outward: false,
            playing: false,
            repeat: Repeat::Stop,
        }
    }

    /// One that starts over without end.
    pub const fn endless(duration: f32) -> Self {
        Self {
            playing: true,
            repeat: Repeat::Loop,
            ..Self::new(duration, duration)
        }
    }

    pub const fn swinging(duration: f32) -> Self {
        Self {
            repeat: Repeat::Swing,
            ..Self::endless(duration)
        }
    }

    pub fn start(&mut self) {
        (self.outward, self.playing) = (false, true);
    }

    pub fn restart(&mut self) {
        self.progress = 0.0;
        self.start();
    }

    pub fn end(&mut self) {
        (self.outward, self.playing) = (true, true);
    }

    pub fn finish_in(&mut self) {
        (self.outward, self.playing, self.progress) = (false, false, 1.0);
    }

    pub fn finish_out(&mut self) {
        (self.outward, self.playing, self.progress) = (true, false, 0.0);
    }

    pub fn update(&mut self) {
        self.advance(FRAME);
    }

    pub fn advance(&mut self, seconds: f32) {
        if !self.playing {
            return;
        }
        let duration = self.duration[usize::from(self.outward)];
        let step = if duration > 0.0 {
            seconds / duration
        } else {
            1.0
        };
        self.progress += if self.outward { -step } else { step };
        match self.repeat {
            Repeat::Loop => self.progress -= self.progress.floor(),
            Repeat::Stop | Repeat::Swing => {
                self.progress = self.progress.clamp(0.0, 1.0);
                let end = if self.outward { 0.0 } else { 1.0 };
                if self.progress == end {
                    self.playing = self.repeat == Repeat::Swing;
                    self.outward ^= self.playing;
                }
            }
        }
    }

    pub fn is_in(&self) -> bool {
        self.progress == 1.0 && !self.playing
    }

    pub fn is_out(&self) -> bool {
        self.progress == 0.0 && !self.playing
    }

    pub fn smooth(&self) -> f32 {
        smoothstep(self.progress)
    }

    /// Which of `count` pictures shows.
    pub fn frame(&self, count: usize) -> usize {
        ((self.progress * count as f32) as usize).min(count.saturating_sub(1))
    }
}
