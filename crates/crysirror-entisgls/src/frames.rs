// SPDX-License-Identifier: MPL-2.0
//! Cotopha EAnimationSprite playback over the shared decoder's vertical ERI strip.
use super::value::Value;
use anyhow::{Result, ensure};
use std::sync::Arc;

#[derive(Clone, Default)]
pub(crate) struct Frames {
    count: u32,
    duration: u32,
    sequence: Arc<[u32]>,
    index: u32,
    fixed: Option<u32>,
    playback: Option<Playback>,
}

#[derive(Clone)]
struct Playback {
    start: u64,
    offset: u64,
    duration: u64,
    steps: u32,
    loops: u32,
    rewind: u64,
}

impl Frames {
    pub fn new(count: u32, duration: u32, sequence: Vec<u32>) -> Self {
        Self {
            count,
            duration,
            sequence: sequence.into(),
            ..Self::default()
        }
    }
    pub fn count(&self) -> u32 {
        self.count.max(1)
    }
    fn steps(&self) -> u32 {
        if self.sequence.is_empty() {
            self.count()
        } else {
            self.sequence.len() as u32
        }
    }
    pub fn attach(&mut self, frame: i32) -> Result<()> {
        ensure!(
            frame == -1 || (frame as u32) < self.count(),
            "image frame out of range"
        );
        self.fixed = (frame >= 0).then_some(frame as u32);
        self.index = 0;
        self.stop();
        Ok(())
    }
    pub fn band(&self) -> Option<[u32; 2]> {
        let frame = self.fixed.unwrap_or_else(|| {
            self.sequence
                .get(self.index as usize)
                .copied()
                .unwrap_or(self.index)
        });
        (self.count() > 1).then_some([frame, self.count()])
    }
    pub fn stop(&mut self) {
        self.playback = None;
    }
    pub fn start(&mut self, args: &[Value], now: u64) -> Result<()> {
        let mut values = [1, 0, -1, 0, -1];
        for (dst, src) in values.iter_mut().zip(args) {
            *dst = i32::try_from(src.integer()?)?;
        }
        let [loops, begin, duration, rewind, turn] = values;
        let steps = if turn == -1 {
            self.steps()
        } else {
            (turn as u32).wrapping_add(1)
        };
        let index = if begin == -1 {
            self.index
        } else {
            begin as u32
        };
        ensure!(
            loops >= -1
                && duration >= -1
                && steps <= self.steps()
                && index < steps
                && (rewind as u32) < steps,
            "invalid image animation range"
        );
        if self.fixed.is_some() {
            return Ok(());
        }
        let duration = if duration == -1 {
            self.duration as u64 * steps as u64 / self.steps() as u64
        } else {
            duration as u64
        };
        self.index = index;
        self.playback = (loops != 0 && duration > 0).then_some(Playback {
            start: now,
            offset: duration * index as u64 / steps as u64,
            duration,
            steps,
            loops: loops as u32,
            rewind: duration * rewind as u64 / steps as u64,
        });
        Ok(())
    }
    pub fn tick(&mut self, now: u64) -> bool {
        let Some(p) = self.playback.as_ref() else {
            return false;
        };
        let elapsed = now.saturating_sub(p.start).saturating_add(p.offset);
        let at = if elapsed < p.duration {
            elapsed
        } else {
            let tail = elapsed - p.duration;
            let cycle = p.duration - p.rewind;
            if p.loops != u32::MAX && tail / cycle >= u64::from(p.loops - 1) {
                self.index = p.steps - 1;
                self.stop();
                return false;
            }
            p.rewind + tail % cycle
        };
        self.index = (at * p.steps as u64 / p.duration) as u32;
        true
    }
}
