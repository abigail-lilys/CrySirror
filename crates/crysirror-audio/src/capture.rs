// SPDX-License-Identifier: MPL-2.0
//! Audio input sources a host owner can grant (`AudioCaptureSource`):
//! a replay of decoded PCM delivered in real time (any platform; tests and
//! hosts without a microphone path), and the default input device through
//! cpal (feature `cpal-output`, desktop). Streams resample linearly to the
//! rate the client asks for.
use anyhow::Result;
use crysirror_core::service::{AudioCaptureSource, AudioCaptureStream};
use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

type Frame = [f32; 2];

/// Linear resampling of a continuous input, carried across reads.
struct Resampler {
    from: u32,
    to: u32,
    /// Position in input frames of the next output frame.
    at: f64,
    previous: Frame,
    pending: VecDeque<Frame>,
}

impl Resampler {
    fn new(from: u32, to: u32) -> Self {
        Self { from, to, at: 0., previous: [0.; 2], pending: VecDeque::new() }
    }
    fn push(&mut self, input: impl IntoIterator<Item = Frame>, out: &mut Vec<Frame>) {
        self.pending.extend(input);
        let step = f64::from(self.from) / f64::from(self.to);
        // `at` is relative to `previous` (index -1 is previous, 0.. pending)
        while self.at + 1. < self.pending.len() as f64 + 1. {
            let i = self.at.floor();
            let t = (self.at - i) as f32;
            let idx = i as isize;
            let a = if idx < 0 { self.previous } else { self.pending[idx as usize] };
            let Some(&b) = self.pending.get((idx + 1) as usize) else { break };
            out.push([a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t]);
            self.at += step;
        }
        // drop consumed input, keeping the last frame as `previous`
        let used = (self.at.floor() as isize).max(0) as usize;
        let used = used.min(self.pending.len());
        if used > 0 {
            self.previous = self.pending[used - 1];
            self.pending.drain(..used);
            self.at -= used as f64;
        }
    }
}

/// Decoded PCM played into the capture stream at the host clock's pace,
/// once; after its end the input is silent.
pub struct ReplayCapture {
    frames: Arc<[Frame]>,
    rate: u32,
}

impl ReplayCapture {
    pub fn new(frames: Vec<Frame>, rate: u32) -> Result<Self> {
        anyhow::ensure!((8000..=192_000).contains(&rate) && !frames.is_empty(), "replay capture PCM");
        Ok(Self { frames: frames.into(), rate })
    }
    /// Decode an encoded audio file (WAV, Ogg and the other shared codecs).
    pub fn from_encoded(bytes: Arc<[u8]>, extension: Option<&str>) -> Result<Self> {
        let mut source = crate::decoder::open_memory(bytes, extension)?;
        let rate = source.sample_rate();
        let mut frames = Vec::new();
        let mut block = vec![[0.; 2]; 4096];
        loop {
            let n = source.read(&mut block)?;
            if n == 0 {
                break;
            }
            frames.extend_from_slice(&block[..n]);
            anyhow::ensure!(frames.len() <= crysirror_core::service::MAX_PCM_FRAMES, "replay capture length");
        }
        Self::new(frames, rate)
    }
}

struct ReplayStream {
    frames: Arc<[Frame]>,
    rate: u32,
    /// Host time of the first read (the stream starts there).
    started: Option<u64>,
    /// Input frames delivered so far (silence past the end counts too).
    delivered: u64,
    resampler: Resampler,
    out_rate: u32,
}

impl AudioCaptureSource for ReplayCapture {
    fn open(&self, rate: u32) -> crysirror_core::Result<Box<dyn AudioCaptureStream>> {
        Ok(Box::new(ReplayStream {
            frames: self.frames.clone(),
            rate: self.rate,
            started: None,
            delivered: 0,
            resampler: Resampler::new(self.rate, rate),
            out_rate: rate,
        }))
    }
}

impl AudioCaptureStream for ReplayStream {
    fn sample_rate(&self) -> u32 {
        self.out_rate
    }
    fn read(&mut self, now_ms: u64, out: &mut Vec<Frame>) -> crysirror_core::Result<()> {
        let started = *self.started.get_or_insert(now_ms);
        let due = now_ms.saturating_sub(started) * u64::from(self.rate) / 1000;
        let (from, to) = (self.delivered, due.max(self.delivered));
        self.delivered = to;
        let frames = self.frames.clone();
        let input = (from..to).map(move |i| frames.get(i as usize).copied().unwrap_or([0.; 2]));
        self.resampler.push(input, out);
        Ok(())
    }
}

/// The host's default audio input device.
#[cfg(all(feature = "cpal-output", not(target_arch = "wasm32")))]
pub struct DeviceCapture;

#[cfg(all(feature = "cpal-output", not(target_arch = "wasm32")))]
struct DeviceStream {
    queue: Arc<Mutex<VecDeque<Frame>>>,
    /// A stream error reported by the device callback.
    failed: Arc<Mutex<Option<String>>>,
    resampler: Resampler,
    out_rate: u32,
    /// Dropping the sender ends the thread that owns the cpal stream.
    _stop: std::sync::mpsc::Sender<()>,
}

#[cfg(all(feature = "cpal-output", not(target_arch = "wasm32")))]
impl AudioCaptureSource for DeviceCapture {
    fn open(&self, rate: u32) -> crysirror_core::Result<Box<dyn AudioCaptureStream>> {
        use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
        let queue = Arc::new(Mutex::new(VecDeque::new()));
        let failed = Arc::new(Mutex::new(None));
        let f = failed.clone();
        let (stop, stopped) = std::sync::mpsc::channel::<()>();
        let (ready, started) = std::sync::mpsc::channel::<std::result::Result<u32, String>>();
        let q = queue.clone();
        // cpal streams are not Send everywhere: one thread owns the stream.
        std::thread::Builder::new()
            .name("audio-capture".into())
            .spawn(move || {
                let open = || -> std::result::Result<(cpal::Stream, u32), String> {
                    let device = cpal::default_host().default_input_device().ok_or("no input device")?;
                    let config = device.default_input_config().map_err(|e| e.to_string())?;
                    let channels = usize::from(config.channels().max(1));
                    let device_rate = config.sample_rate().0;
                    let push = move |data: &[f32]| {
                        if let Ok(mut q) = q.lock() {
                            for f in data.chunks(channels) {
                                let l = f[0];
                                q.push_back([l, *f.get(1).unwrap_or(&l)]);
                            }
                            // at most ten seconds of unread input
                            let limit = device_rate as usize * 10;
                            while q.len() > limit {
                                q.pop_front();
                            }
                        }
                    };
                    let err = move |e: cpal::StreamError| {
                        if let Ok(mut slot) = f.lock() {
                            slot.get_or_insert(e.to_string());
                        }
                    };
                    let stream = match config.sample_format() {
                        cpal::SampleFormat::F32 => device.build_input_stream(&config.into(), move |d: &[f32], _| push(d), err, None),
                        cpal::SampleFormat::I16 => device.build_input_stream(
                            &config.into(),
                            move |d: &[i16], _| push(&d.iter().map(|&s| f32::from(s) / 32768.).collect::<Vec<_>>()),
                            err,
                            None,
                        ),
                        other => return Err(format!("unsupported input sample format {other:?}")),
                    }
                    .map_err(|e| e.to_string())?;
                    stream.play().map_err(|e| e.to_string())?;
                    Ok((stream, device_rate))
                };
                match open() {
                    Ok((stream, device_rate)) => {
                        let _ = ready.send(Ok(device_rate));
                        let _ = stopped.recv();
                        drop(stream);
                    }
                    Err(e) => {
                        let _ = ready.send(Err(e));
                    }
                }
            })
            .map_err(|e| crysirror_core::Error::Io(e.to_string()))?;
        let device_rate = started
            .recv()
            .map_err(|_| crysirror_core::Error::Unsupported("audio capture device"))?
            .map_err(crysirror_core::Error::Io)?;
        Ok(Box::new(DeviceStream { queue, failed, resampler: Resampler::new(device_rate, rate), out_rate: rate, _stop: stop }))
    }
}

#[cfg(all(feature = "cpal-output", not(target_arch = "wasm32")))]
impl AudioCaptureStream for DeviceStream {
    fn sample_rate(&self) -> u32 {
        self.out_rate
    }
    fn read(&mut self, _now_ms: u64, out: &mut Vec<Frame>) -> crysirror_core::Result<()> {
        if let Some(e) = self.failed.lock().ok().and_then(|f| f.clone()) {
            return Err(crysirror_core::Error::Io(e));
        }
        let input: Vec<Frame> = self.queue.lock().map(|mut q| q.drain(..).collect()).unwrap_or_default();
        self.resampler.push(input, out);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resampler_keeps_rate_and_continuity() {
        let mut r = Resampler::new(48_000, 24_000);
        let mut out = Vec::new();
        for chunk in 0..10 {
            r.push((0..480).map(|i| [((chunk * 480 + i) as f32), 0.]), &mut out);
        }
        // half the frames, each the input at twice its index
        assert!((out.len() as i64 - 2400).abs() <= 1, "{}", out.len());
        for (k, f) in out.iter().enumerate() {
            assert!((f[0] - (2 * k) as f32).abs() < 1e-3, "{k}: {}", f[0]);
        }
    }

    #[test]
    fn replay_follows_the_host_clock_then_silence() {
        let src = ReplayCapture::new(vec![[0.5; 2]; 800], 8000).unwrap();
        let mut s = src.open(8000).unwrap();
        let mut out = Vec::new();
        s.read(1000, &mut out).unwrap();
        assert!(out.is_empty());
        s.read(1150, &mut out).unwrap();
        assert!((out.len() as i64 - 1200).abs() <= 2, "{}", out.len());
        assert_eq!(out[0], [0.5; 2]);
        assert_eq!(*out.last().unwrap(), [0.; 2]);
    }
}

/// A bounded, one-shot PCM capture. The caller supplies a host-granted stream
/// and drains it on the owner clock. Short buffers are padded with silence.
pub struct PcmCaptureBuffer {
    data: Vec<u8>,
    written: usize,
    channels: u8,
    bits: u8,
}
impl PcmCaptureBuffer {
    pub fn new(channels: u8, bits: u8, frames: usize) -> Result<Self> {
        anyhow::ensure!(matches!(channels, 1 | 2) && matches!(bits, 8 | 16 | 24 | 32), "PCM capture format");
        anyhow::ensure!((1..=crysirror_core::service::MAX_PCM_FRAMES).contains(&frames), "PCM capture frames");
        Ok(Self {
            data: vec![if bits == 8 { 128 } else { 0 }; frames * channels as usize * (bits / 8) as usize],
            written: 0,
            channels,
            bits,
        })
    }
    /// Returns true once the buffer is full. Input after that point is discarded.
    pub fn append(&mut self, input: &[Frame]) -> bool {
        let width = usize::from(self.bits / 8);
        for &[left, right] in input {
            if self.written == self.data.len() { break; }
            let channels = if self.channels == 1 { [(left + right) * 0.5, 0.] } else { [left, right] };
            for sample in &channels[..self.channels as usize] {
                let scale = 1i64 << (self.bits - 1);
                let value = (f64::from(*sample) * scale as f64).round() as i64;
                let signed = value.clamp(-scale, scale - 1);
                let bytes = if self.bits == 8 { signed + 128 } else { signed }.to_le_bytes();
                self.data[self.written..self.written + width].copy_from_slice(&bytes[..width]);
                self.written += width;
            }
        }
        self.written == self.data.len()
    }
    /// Complete captured frames, excluding the unused tail of the interval.
    pub fn captured(&self) -> &[u8] { &self.data[..self.written] }
    pub fn bytes(&self) -> &[u8] { &self.data }
}

#[test]
fn converts_pcm_capture_frames_without_crossing_the_interval() {
    let mut mono = PcmCaptureBuffer::new(1, 8, 2).unwrap();
    assert!(!mono.append(&[[-1., -1.]]));
    assert_eq!(mono.bytes(), &[0, 128]);
    assert_eq!(mono.captured(), &[0]);
    assert!(mono.append(&[[1., 1.], [0., 0.]]));
    assert_eq!(mono.bytes(), &[0, 255]);
    for bits in [16, 24, 32] {
        let mut stereo = PcmCaptureBuffer::new(2, bits, 1).unwrap();
        assert!(stereo.append(&[[-1., 1.]]));
        assert_eq!(stereo.bytes()[usize::from(bits / 8) - 1], 0x80);
        assert_eq!(*stereo.bytes().last().unwrap(), 0x7f);
    }
}
