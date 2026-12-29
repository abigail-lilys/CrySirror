// SPDX-License-Identifier: MPL-2.0
//! CRI `ADX` sound, standard encoding (type 3), with its loop.
//!
//! Big-endian header: magic 0x8000, `u16` offset of the copyright text (sound starts
//! four bytes behind it), encoding, block size, bits, channels, `u32` rate, `u32`
//! samples per channel, `u16` high-pass frequency, version, flags. Version 4 goes on at
//! 0x18 with the two samples before the first one, for each channel (8 bytes at least),
//! and then, if there is room, the loop: `u32` first sample at 8 and end at 16.

//! Adapted from the CrySirror MAGES. adapter, based on the public CRI ADX
//! description. Channel scheduling and loop activation belong to the caller.

use crate::decoder::{AudioSource, MediaSource, StereoFrame};
use crate::native::{MAX_ENCODED_BYTES, MAX_PCM_SAMPLES, Pcm};
use anyhow::{Context, Result, ensure};
use std::f64::consts::{SQRT_2, TAU};
use std::io::{BufReader, Read, Seek, SeekFrom};

pub struct Sound {
    pub pcm: Pcm,
    /// Start frame and exclusive end frame in the original sample rate.
    pub repeat: Option<(usize, usize)>,
}

fn word<const N: usize>(data: &[u8], at: usize) -> Result<[u8; N]> {
    Ok(data
        .get(at..at + N)
        .context("truncated ADX field")?
        .try_into()?)
}

fn u16_be(data: &[u8], at: usize) -> Result<u16> {
    Ok(u16::from_be_bytes(word(data, at)?))
}

fn u32_be(data: &[u8], at: usize) -> Result<u32> {
    Ok(u32::from_be_bytes(word(data, at)?))
}

pub fn is(data: &[u8]) -> bool {
    data.starts_with(&[0x80, 0x00])
}

type History = [[i16; 2]; 2];

struct Header {
    start: usize,
    block: usize,
    frames: usize,
    channels: usize,
    rate: u32,
    coefficients: [i64; 2],
    history: History,
    repeat: Option<(usize, usize)>,
}

impl Header {
    fn per_block(&self) -> usize {
        (self.block - 2) * 2
    }

    fn group_size(&self) -> usize {
        self.block * self.channels
    }

    // Only the first 56 bytes can carry history or loop fields. Validate
    // the declared frame count against the full provider before decoding.
    fn parse(prefix: &[u8], size: usize) -> Result<Self> {
        ensure!(is(prefix), "not an ADX sound");
        ensure!(size <= MAX_ENCODED_BYTES, "ADX input exceeds budget");
        let start = usize::from(u16_be(prefix, 2)?) + 4;
        ensure!(start <= size, "truncated ADX header");
        let head = &prefix[..start.min(prefix.len())];
        ensure!(head.len() >= 0x14, "ADX blocks overlap header");
        let (encoding, block, bits, channels) =
            (head[4], usize::from(head[5]), head[6], usize::from(head[7]));
        let (rate, frames) = (u32_be(head, 8)?, u32_be(head, 12)? as usize);
        ensure!(
            encoding == 3 && bits == 4,
            "ADX encoding {encoding} with {bits} bits is not implemented"
        );
        ensure!(head[19] & 8 == 0, "encrypted ADX is not implemented");
        ensure!(
            matches!(channels, 1 | 2) && (8000..=192000).contains(&rate) && block > 2,
            "invalid ADX format"
        );
        let groups = frames.div_ceil((block - 2) * 2);
        ensure!(
            groups <= (size - start) / (block * channels),
            "truncated ADX blocks"
        );
        let mut history = [[0; 2]; 2];
        let mut repeat = None;
        if head[18] == 4 {
            ensure!(start >= 0x20, "ADX blocks overlap sample history");
            for (channel, past) in history.iter_mut().enumerate().take(channels) {
                for (index, sample) in past.iter_mut().enumerate() {
                    *sample = u16_be(head, 0x18 + 4 * channel + 2 * index)? as i16;
                }
            }
            if start >= 0x38 && u32_be(head, 0x24)? != 0 {
                let (from, to) = (u32_be(head, 0x28)? as usize, u32_be(head, 0x30)? as usize);
                if from < to && to <= frames {
                    repeat = Some((from, to));
                }
            }
        }
        // Second-order predictor of the high-pass filter, in 1/4096.
        let a = SQRT_2 - (TAU * f64::from(u16_be(head, 0x10)?) / f64::from(rate)).cos();
        let b = SQRT_2 - 1.0;
        let c = (a - ((a + b) * (a - b)).max(0.0).sqrt()) / b;
        let coefficients = [
            (c * 8192.0).floor() as i64,
            (c * c * -4096.0).floor() as i64,
        ];
        Ok(Self {
            start,
            block,
            frames,
            channels,
            rate,
            coefficients,
            history,
            repeat,
        })
    }

    fn decode_group(&self, input: &[u8], history: &mut History, samples: &mut [i16]) {
        for (channel, raw) in input.chunks_exact(self.block).enumerate() {
            let scale = i64::from(u16::from_be_bytes([raw[0], raw[1]])) + 1;
            let past = &mut history[channel];
            let nibbles = raw[2..].iter().flat_map(|byte| [byte >> 4, byte & 15]);
            for (slot, nibble) in samples
                .iter_mut()
                .skip(channel)
                .step_by(self.channels)
                .zip(nibbles)
            {
                let residual = i64::from((nibble << 4) as i8 >> 4) * scale;
                let predicted = (self.coefficients[0] * i64::from(past[0])
                    + self.coefficients[1] * i64::from(past[1]))
                    >> 12;
                *slot = (residual + predicted).clamp(-32768, 32767) as i16;
                *past = [*slot, past[0]];
            }
        }
    }
}

/// Validate an encoded file and return its start and exclusive end frame,
/// without expanding its sample data. Playback policy belongs to the caller.
pub fn loop_points(data: &[u8]) -> Result<Option<(u64, u64)>> {
    Ok(Header::parse(data, data.len())?
        .repeat
        .map(|(a, b)| (a as u64, b as u64)))
}

pub fn decode(data: &[u8]) -> Result<Sound> {
    let h = Header::parse(data, data.len())?;
    ensure!(
        h.frames <= MAX_PCM_SAMPLES / h.channels,
        "ADX sample budget"
    );
    let mut history = h.history;
    let mut samples = vec![0i16; h.frames * h.channels];
    for (raw, dst) in data[h.start..]
        .chunks_exact(h.group_size())
        .zip(samples.chunks_mut(h.per_block() * h.channels))
    {
        h.decode_group(raw, &mut history, dst);
    }
    Ok(Sound {
        pcm: Pcm {
            channels: h.channels as u16,
            rate: h.rate,
            samples,
        },
        repeat: h.repeat,
    })
}

struct Source {
    input: BufReader<Box<dyn MediaSource>>,
    body: u64,
    header: Header,
    raw: Vec<u8>,
    samples: Vec<i16>,
    position: usize,
    history: History,
    // Each checkpoint records the predictor immediately before a whole
    // group. A repeated seek only needs to replay the local prefix.
    stride: usize,
    checkpoints: Vec<History>,
}

pub(crate) fn open(mut input: Box<dyn MediaSource>) -> Result<Box<dyn AudioSource>> {
    let base = input.stream_position()?;
    let size = usize::try_from(
        input
            .seek(SeekFrom::End(0))?
            .checked_sub(base)
            .context("invalid ADX start")?,
    )?;
    input.seek(SeekFrom::Start(base))?;
    let mut prefix = [0; 0x38];
    input.read_exact(&mut prefix[..size.min(0x38)])?;
    let h = Header::parse(&prefix[..size.min(0x38)], size)?;
    let body = base + h.start as u64;
    input.seek(SeekFrom::Start(body))?;
    let stride = 4096usize.div_ceil(h.per_block()) * h.per_block();
    Ok(Box::new(Source {
        input: BufReader::new(input),
        body,
        raw: vec![0; h.group_size()],
        samples: vec![0; h.per_block() * h.channels],
        history: h.history,
        checkpoints: vec![h.history],
        stride,
        position: 0,
        header: h,
    }))
}

impl Source {
    fn load(&mut self) -> Result<()> {
        if self.position % self.header.per_block() != 0 {
            return Ok(());
        }
        if self.position / self.stride == self.checkpoints.len() {
            self.checkpoints.push(self.history);
        }
        self.input.read_exact(&mut self.raw)?;
        self.header
            .decode_group(&self.raw, &mut self.history, &mut self.samples);
        Ok(())
    }
}

impl AudioSource for Source {
    fn channel_count(&self) -> Option<u16> {
        Some(self.header.channels as u16)
    }
    fn sample_rate(&self) -> u32 {
        self.header.rate
    }
    fn frame_count(&self) -> Option<u64> {
        Some(self.header.frames as u64)
    }
    fn read_position(&self) -> Option<u64> {
        Some(self.position as u64)
    }
    fn read(&mut self, out: &mut [StereoFrame]) -> Result<usize> {
        let frames = out.len().min(self.header.frames - self.position);
        let n = self.header.channels;
        let block = self.header.per_block();
        let mut written = 0;
        while written < frames {
            self.load()?;
            let offset = self.position % block;
            let count = (frames - written).min(block - offset);
            for (dst, src) in out[written..written + count]
                .iter_mut()
                .zip(self.samples[offset * n..].chunks_exact(n))
            {
                *dst = [f32::from(src[0]) / 32768., f32::from(src[n - 1]) / 32768.];
            }
            self.position += count;
            written += count;
        }
        Ok(frames)
    }
    fn seek(&mut self, frame: u64) -> Result<()> {
        let target = usize::try_from(frame)?;
        ensure!(target <= self.header.frames, "ADX seek beyond end");
        let index = (target / self.stride).min(self.checkpoints.len() - 1);
        let saved = index * self.stride;
        let block = self.header.per_block();
        if target < self.position || saved > self.position {
            let offset = (saved / block) * self.header.group_size();
            self.input
                .seek(SeekFrom::Start(self.body + offset as u64))?;
            self.history = self.checkpoints[index];
            self.position = saved;
        }
        while self.position < target {
            self.load()?;
            self.position += (target - self.position).min(block - self.position % block);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn clip() -> Vec<u8> {
        let mut data = vec![0x80, 0, 0, 60, 3, 3, 4, 2];
        data.extend(44100u32.to_be_bytes());
        data.extend(3u32.to_be_bytes());
        data.extend([1, 244, 4, 0]);
        data.resize(64, 0);
        data.extend([0, 9, 0x10, 0, 19, 0xf0, 0, 9, 0, 0, 19, 0]);
        data
    }

    #[test]
    fn stereo_history_is_independent_and_padding_is_dropped() -> Result<()> {
        let mut data = clip();
        data[43] = 1;
        data[51] = 3;
        let sound = decode(&data)?;
        assert_eq!(sound.repeat, None);
        assert_eq!(sound.pcm.frames(), 3);
        assert_eq!(&sound.pcm.samples[..2], &[10, -20]);
        assert!(sound.pcm.samples[2] > 0 && sound.pcm.samples[3] < 0);
        data[39] = 1;
        assert_eq!(decode(&data)?.repeat, Some((1, 3)));
        Ok(())
    }

    #[test]
    fn truncated_or_oversized_input_fails_before_pcm_allocation() {
        let data = clip();
        for end in 0..data.len() {
            assert!(decode(&data[..end]).is_err());
        }
        for (at, value) in [(3, 8), (3, 24), (7, 3), (12, 255), (19, 8)] {
            let mut bad = data.clone();
            bad[at] = value;
            assert!(decode(&bad).is_err());
        }
    }

    fn long_clip(channels: u8) -> Vec<u8> {
        let mut data = clip();
        data.truncate(64);
        data[5] = 18;
        data[7] = channels;
        data[12..16].copy_from_slice(&20003u32.to_be_bytes());
        data[24..32].copy_from_slice(&[0, 47, 0, 21, 255, 200, 255, 232]);
        data[36..40].copy_from_slice(&1u32.to_be_bytes());
        data[40..44].copy_from_slice(&4103u32.to_be_bytes());
        data[48..52].copy_from_slice(&19999u32.to_be_bytes());
        for group in 0..626 {
            for ch in 0..channels {
                data.extend([0, 1 + ch]);
                data.extend(
                    (0..16).map(|i| ((i * 13 + group * 37 + usize::from(ch) * 19) % 256) as u8),
                );
            }
        }
        data
    }

    #[test]
    fn adx_reader_starts_at_the_entry_and_only_reads_blocks_on_demand() -> Result<()> {
        use std::io::Cursor;
        use std::sync::{
            Arc,
            atomic::{AtomicUsize, Ordering},
        };

        struct Entry(Cursor<Vec<u8>>, Arc<AtomicUsize>);
        impl Read for Entry {
            fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
                let n = self.0.read(buf)?;
                self.1.fetch_add(n, Ordering::Relaxed);
                Ok(n)
            }
        }
        impl Seek for Entry {
            fn seek(&mut self, pos: SeekFrom) -> std::io::Result<u64> {
                self.0.seek(pos)
            }
        }
        impl MediaSource for Entry {
            fn is_seekable(&self) -> bool {
                true
            }
            fn byte_len(&self) -> Option<u64> {
                Some(self.0.get_ref().len() as u64)
            }
        }

        let mut bytes = vec![0xff; 123];
        bytes.extend(long_clip(2));
        let total = bytes.len() - 123;
        let read = Arc::new(AtomicUsize::new(0));
        let mut entry = Entry(Cursor::new(bytes), read.clone());
        entry.0.set_position(123);
        let mut stream = crate::decoder::open_reader(Box::new(entry), None)?;
        assert!(read.load(Ordering::Relaxed) <= 64);
        let mut first = [[0.; 2]; 32];
        assert_eq!(stream.read(&mut first)?, 32);
        assert!(read.load(Ordering::Relaxed) < total);
        stream.seek(19999)?;
        stream.seek(0)?;
        let mut again = [[0.; 2]; 32];
        assert_eq!(stream.read(&mut again)?, 32);
        assert_eq!(first, again);
        Ok(())
    }

    #[test]
    fn adx_memory_and_asset_seek_preserve_predictor_and_partial_blocks() -> Result<()> {
        use crate::decoder;
        use std::sync::Arc;
        for channels in [1, 2] {
            let data = long_clip(channels);
            let expected = decode(&data)?;
            assert_eq!(expected.repeat, Some((4103, 19999)));
            let actual: Vec<_> = expected
                .pcm
                .samples
                .chunks_exact(channels.into())
                .map(|s| [f32::from(s[0]) / 32768., f32::from(s[s.len() - 1]) / 32768.])
                .collect();
            let bytes: Arc<[u8]> = data.into();
            let reader = Arc::new(crysirror_core::service::MemoryAssetReader(bytes.clone()));
            for mut stream in [
                decoder::open_memory(bytes, None)?,
                decoder::open_asset(reader, None)?,
            ] {
                assert_eq!(stream.channel_count(), Some(channels.into()));
                assert_eq!(stream.sample_rate(), 44100);
                assert_eq!(stream.frame_count(), Some(20003));
                let mut out = [[0.; 2]; 137];
                for at in [
                    0, 1, 31, 32, 33, 8191, 17002, 4103, 4103, 4095, 20002, 20003, 0,
                ] {
                    stream.seek(at as u64)?;
                    let n = stream.read(&mut out)?;
                    assert_eq!(n, out.len().min(actual.len() - at));
                    assert_eq!(&out[..n], &actual[at..at + n]);
                }
                assert!(stream.seek(20004).is_err());
                stream.seek(0)?;
                let mut offset = 0;
                loop {
                    let n = stream.read(&mut out)?;
                    if n == 0 {
                        break;
                    }
                    assert_eq!(&out[..n], &actual[offset..offset + n]);
                    offset += n;
                }
                assert_eq!(offset, actual.len());
            }
        }
        Ok(())
    }
}
