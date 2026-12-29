// SPDX-License-Identifier: MPL-2.0
//! The runtime produces 48 kHz stereo per video tick. Switch pulls 960
//! frames at a time, Vita pulls 512 on a separate thread. Neither callback
//! may wait for the renderer or touch the VM.
use std::{
    collections::VecDeque,
    sync::{Arc, Mutex, Weak},
    time::{Duration, Instant},
};

const CAPACITY: usize = 48 * 160;
const PREROLL: usize = 48 * 40;

struct Queue {
    samples: VecDeque<[i16; 2]>,
    started: bool,
    epoch: Option<u64>,
}

impl Queue {
    fn submit(&mut self, epoch: u64, frames: &[[f32; 2]]) {
        if self.epoch != Some(epoch) {
            self.samples.clear();
            self.started = false;
            self.epoch = Some(epoch);
        }
        // Bound latency if the device was interrupted. Never split a frame.
        let frames = &frames[frames.len().saturating_sub(CAPACITY)..];
        let discard = (self.samples.len() + frames.len()).saturating_sub(CAPACITY);
        self.samples.drain(..discard);
        self.samples.extend(
            frames
                .iter()
                .map(|frame| frame.map(|v| (v.clamp(-1., 1.) * i16::MAX as f32).round() as i16)),
        );
    }

    fn pull(&mut self, dst: &mut [i16]) {
        dst.fill(0);
        if !self.started && self.samples.len() < PREROLL {
            return;
        }
        self.started = true;
        for pair in dst.chunks_exact_mut(2) {
            let Some(sample) = self.samples.pop_front() else {
                self.started = false;
                break;
            };
            pair.copy_from_slice(&sample);
        }
    }
}

// The shell's callback ABI has no user data. Bind only the active session,
// without keeping the previous game's audio alive across launcher handoff.
static ACTIVE: Mutex<Weak<Mutex<Queue>>> = Mutex::new(Weak::new());

pub(crate) struct Output {
    queue: Arc<Mutex<Queue>>,
    last: Option<Instant>,
    fraction: Duration,
}

impl Default for Output {
    fn default() -> Self {
        Self {
            queue: Arc::new(Mutex::new(Queue {
                samples: VecDeque::with_capacity(CAPACITY),
                started: false,
                epoch: None,
            })),
            last: None,
            fraction: Duration::ZERO,
        }
    }
}

impl Output {
    // Both shells supply a nominal 16 ms. At 60 Hz that would starve the
    // device by 1,920 frames per second. Keep the sub-ms part between ticks.
    pub(crate) fn elapsed(&mut self, now: Instant, initial_ms: u32) -> u32 {
        let Some(last) = self.last.replace(now) else {
            return initial_ms;
        };
        let dt = now.saturating_duration_since(last) + self.fraction;
        let millis = dt.as_millis();
        self.fraction = Duration::from_nanos(u64::from(dt.subsec_nanos() % 1_000_000));
        millis.min(100) as u32
    }

    pub(crate) fn submit(&self, epoch: u64, frames: &[[f32; 2]]) {
        self.queue
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .submit(epoch, frames);
    }

    pub(crate) fn pull(&self, dst: &mut [i16]) {
        pull(&self.queue, dst)
    }

    pub(crate) fn bind(&self) -> fn(&mut [i16]) {
        *ACTIVE.lock().unwrap_or_else(|e| e.into_inner()) = Arc::downgrade(&self.queue);
        |dst| {
            if let Some(q) = ACTIVE.try_lock().ok().and_then(|current| current.upgrade()) {
                pull(&q, dst);
            } else {
                dst.fill(0);
            }
        }
    }
}

fn pull(queue: &Mutex<Queue>, dst: &mut [i16]) {
    match queue.try_lock() {
        Ok(mut q) => q.pull(dst),
        Err(_) => dst.fill(0),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stereo_survives_callback_sizes_and_restore() {
        let output = Output::default();
        let callback = output.bind();
        let mut dst = [1; 1024];
        output.submit(0, &[[1.2, -1.5]; 768]);
        callback(&mut dst);
        assert_eq!(dst, [0; 1024]);
        output.submit(0, &[[0., 0.5]; 1536]);
        callback(&mut dst);
        assert!(dst.chunks_exact(2).all(|p| p == [32767, -32767]));
        let mut switch = [0; 1920];
        output.pull(&mut switch);
        assert_eq!(switch[510..514], [32767, -32767, 0, 16384]);
        output.submit(1, &[[1., 0.]; 100]);
        callback(&mut dst);
        assert_eq!(dst, [0; 1024]);
        output.submit(1, &vec![[-1., 1.]; CAPACITY + 1]);
        assert_eq!(output.queue.lock().unwrap().samples.len(), CAPACITY);
        callback(&mut dst);
        assert_eq!(dst[0..2], [-32767, 32767]);
        let guard = output.queue.lock().unwrap();
        callback(&mut dst);
        assert_eq!(dst, [0; 1024]);
        drop(guard);
        drop(output);
        dst.fill(1);
        callback(&mut dst);
        assert_eq!(dst, [0; 1024]);
    }

    #[test]
    fn clock_preserves_fractional_milliseconds_and_bounds_stalls() {
        let mut output = Output::default();
        let start = Instant::now();
        assert_eq!(output.elapsed(start, 16), 16);
        let ms: u32 = (1..=60)
            .map(|i| output.elapsed(start + Duration::from_nanos(i * 1_000_000_000 / 60), 16))
            .sum();
        assert_eq!(ms, 1000);
        assert_eq!(output.elapsed(start + Duration::from_secs(6), 16), 100);
    }
}
