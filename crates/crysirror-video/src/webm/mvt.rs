// SPDX-License-Identifier: MPL-2.0
//! LUCA System MVT with one embedded WebM stream. Harmonia FHD x64
//! reads the fields at RVA 0x28C470 and passes the flags to 0x0580A0.
use anyhow::{Result, ensure};
use std::io::{Read, Seek, SeekFrom};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Mvt {
    /// Visible pixels per decoded frame, excluding the optional matte.
    pub size: [u32; 2],
    /// Destination in game pixels. Scaling belongs to the compositor.
    pub display: [u32; 2],
    pub flags: [u8; 4],
    pub parameter: u16,
}

impl Mvt {
    pub(super) fn read(r: &mut (impl Read + Seek), len: u64) -> Result<Option<Self>> {
        let mut raw = [0; 34];
        r.read_exact(&mut raw[..4])?;
        if &raw[..4] != b"MVT\0" {
            r.seek(SeekFrom::Start(0))?;
            return Ok(None);
        }
        r.read_exact(&mut raw[4..])?;
        let word = |i: usize| u16::from_le_bytes([raw[i], raw[i + 1]]);
        let dims = |i| [u32::from(word(i)), u32::from(word(i + 2))];
        let size = dims(4);
        let display = dims(8);
        let flags: [u8; 4] = raw[22..26].try_into()?;
        ensure!(
            size.into_iter()
                .chain(display)
                .all(|v| (1..=8192).contains(&v)),
            "invalid MVT dimensions"
        );
        ensure!(
            raw[12..20] == [0; 8] && matches!(flags, [0..=1, 0..=1, 0, 0]),
            "unsupported MVT layout"
        );
        ensure!(raw[26..30] == [0; 4], "MVT auxiliary stream unsupported");
        let bytes = u32::from_le_bytes(raw[30..34].try_into()?);
        ensure!(
            bytes > 0 && 34 + u64::from(bytes) == len,
            "MVT payload length"
        );
        Ok(Some(Self {
            size,
            display,
            flags,
            parameter: word(20),
        }))
    }

    pub fn side_by_side_alpha(self) -> bool {
        self.flags[1] == 1
    }

    pub(super) fn coded_size(self) -> [u32; 2] {
        let [w, h] = self.size;
        [if self.side_by_side_alpha() { w * 2 } else { w }, h]
    }

    /// The two native YUV shaders (RVAs 0x89ACEC, 0x8A0790) use
    /// normalized studio-range BT.709. The left image's red output
    /// supplies alpha, including the chroma contribution.
    pub(super) fn rgba(self, frame: &rusty_vp9::DecodedFrame) -> Result<Vec<u8>> {
        let [w, h] = self.size;
        let mut out = Vec::with_capacity(crysirror_image::rgba_len(w, h)?);
        let offset = if self.side_by_side_alpha() {
            w as usize
        } else {
            0
        };
        let channel = |v: f32| v.round().clamp(0., 255.) as u8;
        for row in 0..h as usize {
            let y = &frame.planes[0][row * frame.strides[0]..];
            let u = &frame.planes[1][(row / 2) * frame.strides[1]..];
            let v = &frame.planes[2][(row / 2) * frame.strides[2]..];
            let luma = |x: usize| (f32::from(y[x]) - 255. / 16.) * 1.1644;
            let cr = |x: usize| f32::from(v[x / 2]) - 127.5;
            for x in 0..w as usize {
                let i = x + offset;
                let a = if offset == 0 {
                    255
                } else {
                    channel(luma(x) + 1.7927 * cr(x))
                };
                let (l, cb, cr) = (luma(i), f32::from(u[i / 2]) - 127.5, cr(i));
                out.extend_from_slice(&[
                    channel(l + 1.7927 * cr),
                    channel(l - 0.2133 * cb - 0.5329 * cr),
                    channel(l + 2.1124 * cb),
                    a,
                ]);
            }
        }
        Ok(out)
    }
}
