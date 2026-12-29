// SPDX-License-Identifier: MPL-2.0
//! TCWF0 block audio. Format and predictor order from krkr2-mp 7149e207,
//! cpp/plugins/wutcwf.cpp. Each source keeps just one group of channel blocks.
use crate::decoder::{AudioSource, StereoFrame};
use anyhow::{Context, Result, ensure};
use std::io::{Read, Seek, SeekFrom};
use symphonia::core::io::MediaSource;

struct Source {
    input: Box<dyn MediaSource>,
    offset: u64,
    rate: u32,
    channels: usize,
    block: Vec<u8>,
    pcm: Vec<StereoFrame>,
    count: u64,
    position: u64,
    loaded: Option<u64>,
}
pub(crate) fn open(mut input: Box<dyn MediaSource>) -> Result<Box<dyn AudioSource>> {
    let mut head = [0; 24];
    input.read_exact(&mut head)?;
    ensure!(&head[..6] == b"TCWF0\x1a", "invalid TCWF signature");
    let field = |n: usize| u32::from_le_bytes(head[n..n + 4].try_into().unwrap());
    let channels = head[6] as usize;
    let (rate, blocks, bytes, samples) = (
        field(8),
        u64::from(field(12)),
        field(16) as usize,
        field(20) as usize,
    );
    ensure!(
        (1..=2).contains(&channels) && (1..=384000).contains(&rate),
        "invalid TCWF channel count or sample rate"
    );
    ensure!(
        (32..=1024 * 1024).contains(&bytes) && (2..=bytes - 30).contains(&samples),
        "invalid TCWF block dimensions"
    );
    let offset = input.stream_position()?;
    let group = (bytes * channels) as u64;
    let size = input.byte_len().and_then(|n| n.checked_sub(offset));
    // Older encoders leave the block count unset or count individual channel blocks.
    let groups = match size {
        Some(n) if blocks == 0 || (channels == 2 && blocks * group / 2 == n) => n / group,
        _ => blocks,
    };
    ensure!(
        groups > 0 && size.is_none_or(|n| n >= groups * group),
        "short TCWF stream"
    );
    Ok(Box::new(Source {
        input,
        offset,
        rate,
        channels,
        block: vec![0; bytes],
        pcm: vec![[0.; 2]; samples],
        count: groups * samples as u64,
        position: 0,
        loaded: None,
    }))
}
impl AudioSource for Source {
    fn channel_count(&self) -> Option<u16> {
        Some(self.channels as u16)
    }
    fn sample_rate(&self) -> u32 {
        self.rate
    }
    fn frame_count(&self) -> Option<u64> {
        Some(self.count)
    }
    fn seek(&mut self, frame: u64) -> Result<()> {
        ensure!(frame <= self.count, "TCWF seek beyond end");
        self.position = frame;
        Ok(())
    }
    fn read(&mut self, out: &mut [StereoFrame]) -> Result<usize> {
        let mut done = 0;
        let n = self.pcm.len() as u64;
        while done < out.len() && self.position < self.count {
            let group = self.position / n;
            if self.loaded != Some(group) {
                self.loaded = None;
                let offset = self
                    .offset
                    .checked_add(group * (self.block.len() * self.channels) as u64)
                    .context("TCWF offset overflow")?;
                self.input.seek(SeekFrom::Start(offset))?;
                for ch in 0..self.channels {
                    self.input.read_exact(&mut self.block)?;
                    decode(&self.block, &mut self.pcm, ch)?;
                }
                if self.channels == 1 {
                    for f in &mut self.pcm {
                        f[1] = f[0];
                    }
                }
                self.loaded = Some(group);
            }
            let start = (self.position % n) as usize;
            let take = (self.pcm.len() - start).min(out.len() - done);
            out[done..done + take].copy_from_slice(&self.pcm[start..start + take]);
            self.position += take as u64;
            done += take;
        }
        Ok(done)
    }
}

const STEP: [i32; 89] = [
    7, 8, 9, 10, 11, 12, 13, 14, 16, 17, 19, 21, 23, 25, 28, 31, 34, 37, 41, 45, 50, 55, 60, 66,
    73, 80, 88, 97, 107, 118, 130, 143, 157, 173, 190, 209, 230, 253, 279, 307, 337, 371, 408, 449,
    494, 544, 598, 658, 724, 796, 876, 963, 1060, 1166, 1282, 1411, 1552, 1707, 1878, 2066, 2272,
    2499, 2749, 3024, 3327, 3660, 4026, 4428, 4871, 5358, 5894, 6484, 7132, 7845, 8630, 9493,
    10442, 11487, 12635, 13899, 15289, 16818, 18500, 20350, 22385, 24623, 27086, 29794, 32767,
];
fn decode(data: &[u8], out: &mut [StereoFrame], ch: usize) -> Result<()> {
    let word = |at| i16::from_le_bytes([data[at], data[at + 1]]) as i32;
    let mut older = word(0);
    let mut newer = word(2);
    let mut delta = word(4) as i64;
    let &(a, b) = [
        (256, 0),
        (512, -256),
        (0, 0),
        (192, 64),
        (240, 0),
        (460, -208),
        (392, -232),
    ]
    .get(data[6] as usize)
    .context("invalid TCWF predictor")?;
    let mut idx = data[7] as i32;
    ensure!(idx < 89, "invalid TCWF IMA index");
    let mut correction = 0;
    out[0][ch] = older as f32 / 32768.;
    out[1][ch] = newer as f32 / 32768.;
    for (&code, f) in data[32..].iter().zip(&mut out[2..]) {
        // The IMA correction must not enter the MS predictor history.
        let low = (code as i8) << 4 >> 4;
        let pred = (a * newer + b * older) >> 8;
        older = newer;
        newer = (pred as i64 + i64::from(low) * delta).clamp(-32768, 32767) as i32;
        let factor = [
            230, 230, 230, 230, 307, 409, 512, 614, 768, 614, 512, 409, 307, 230, 230, 230,
        ][(code & 15) as usize];
        delta = ((delta * factor) >> 8).clamp(16, i32::MAX as i64);
        let high = code >> 4;
        let step = STEP[idx as usize];
        let mut change = step >> 3;
        for bit in 0..3 {
            if high & (1 << bit) != 0 {
                change += step >> (2 - bit);
            }
        }
        correction =
            (correction + if high & 8 == 0 { change } else { -change }).clamp(-32768, 32767);
        idx = (idx + [-1, -1, -1, -1, 2, 4, 6, 8][(high & 7) as usize]).clamp(0, 88);
        f[ch] = (newer + correction).clamp(-32768, 32767) as f32 / 32768.;
    }
    for at in (8..32).step_by(4) {
        let adjust = word(at + 2);
        if adjust != 0 {
            let frame = out
                .get_mut(word(at) as u16 as usize)
                .context("invalid TCWF peak position")?;
            frame[ch] = (frame[ch] * 32768. - adjust as f32).clamp(-32768., 32767.) / 32768.;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    fn fixture() -> Vec<u8> {
        let mut bytes = b"TCWF0\x1a\x02\x00".to_vec();
        for v in [22050u32, 2, 34, 4] {
            bytes.extend(v.to_le_bytes());
        }
        for start in [10i16, 20, 30, 40] {
            let mut b = [0; 34];
            b[..2].copy_from_slice(&start.to_le_bytes());
            b[2..4].copy_from_slice(&(start + 1).to_le_bytes());
            b[4] = 16;
            b[8] = 2;
            b[10] = 1;
            b[32] = 0x41;
            b[33] = 0x0f;
            bytes.extend(b);
        }
        bytes
    }
    #[test]
    fn tcwf_two_predictors_peaks_and_exact_seek() -> Result<()> {
        let mut src = crate::decoder::open_memory(fixture().into(), None)?;
        let mut pcm = [[0.; 2]; 8];
        assert_eq!(src.read(&mut pcm)?, 8);
        assert_eq!(pcm[2], [33. / 32768., 43. / 32768.]);
        assert_eq!(pcm[3], [19. / 32768., 29. / 32768.]);
        let mut reader = crate::decoder::open_reader(
            Box::new(std::io::Cursor::new(Arc::<[u8]>::from(fixture()))),
            None,
        )?;
        reader.seek(3)?;
        let mut chunk = [[0.; 2]; 3];
        assert_eq!(reader.read(&mut chunk)?, 3);
        assert_eq!(chunk, pcm[3..6]);
        src.seek(8)?;
        assert_eq!(src.read(&mut chunk)?, 0);
        Ok(())
    }
    #[test]
    fn tcwf_rejects_bad_indices_and_truncation() {
        for i in [6, 7, 8] {
            let mut data = fixture();
            data[24 + i] = 255;
            let mut s = crate::decoder::open_memory(data.into(), None).unwrap();
            assert!(s.read(&mut [[0.; 2]]).is_err());
        }
        assert!(crate::decoder::open_memory(fixture()[..45].into(), None).is_err());
    }
}
