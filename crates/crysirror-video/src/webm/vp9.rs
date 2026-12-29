// SPDX-License-Identifier: MPL-2.0
//! Profile 0 VP9. Validate the size of every reference picture before
//! handing a packet to the codec, including non-displayed superframe parts.
use super::Mvt;
use anyhow::{Context, Result, ensure};
use rusty_vp9::{BitReader, Vp9Decoder, parse_uncompressed_header};

pub(super) struct Decoder {
    codec: Vp9Decoder,
    refs: [(u32, u32); 8],
    size: [u32; 2],
    mvt: Option<Mvt>,
}

impl Decoder {
    pub(super) fn new(size: [u32; 2], mvt: Option<Mvt>) -> Self {
        Self {
            codec: Vp9Decoder::new(),
            refs: [(0, 0); 8],
            size: mvt.map_or(size, Mvt::coded_size),
            mvt,
        }
    }

    pub(super) fn decode(&mut self, data: &[u8], pts: i64) -> Result<Option<Vec<u8>>> {
        let parts = parts(data)?;
        let mut refs = self.refs;
        for part in &parts {
            let header = parse_uncompressed_header(&mut BitReader::new(part), &refs)?;
            ensure!(
                header.profile == 0,
                "unsupported WebM VP9 profile {}",
                header.profile
            );
            if header.show_existing_frame {
                ensure!(
                    refs[header.frame_to_show as usize] != (0, 0),
                    "missing VP9 reference"
                );
                continue;
            }
            ensure!(
                [header.width, header.height] == self.size,
                "VP9 picture disagrees with track size"
            );
            let mask = if header.key_frame {
                255
            } else {
                header.refresh_frame_flags
            };
            for (i, slot) in refs.iter_mut().enumerate() {
                if mask & (1 << i) != 0 {
                    *slot = (header.width, header.height);
                }
            }
        }
        self.codec.push(data, Some(pts))?;
        self.refs = refs;
        // Each pull consumes one coded frame. Again can occur before a
        // displayed frame in the very same packet.
        let mut output = None;
        for _ in parts {
            let f = match self.codec.next_frame() {
                Ok(frame) => frame,
                Err(rusty_vp9::Error::Again) => continue,
                Err(e) => return Err(e.into()),
            };
            ensure!(f.pts == Some(pts) && output.is_none(), "VP9 display order");
            ensure!(
                [f.width, f.height] == self.size
                    && (f.bit_depth, f.subsampling_x, f.subsampling_y) == (8, 1, 1),
                "VP9 frame format"
            );
            ensure!(
                f.strides.len() == 3 && f.planes.len() == 3 && f.strides[1] == f.strides[2],
                "VP9 plane layout"
            );
            for i in 0..3 {
                let div = if i == 0 { 1 } else { 2 };
                ensure!(
                    f.strides[i] >= f.width.div_ceil(div) as usize
                        && f.planes[i].len() / f.strides[i] >= f.height.div_ceil(div) as usize,
                    "short VP9 plane"
                );
            }
            output = Some(match self.mvt {
                Some(layout) => layout.rgba(&f)?,
                None => crate::i420::rgba(
                    f.width,
                    f.height,
                    [&f.planes[0], &f.planes[1], &f.planes[2]],
                    [f.strides[0], f.strides[1]],
                )?,
            });
        }
        Ok(output)
    }
}

fn parts(data: &[u8]) -> Result<Vec<&[u8]>> {
    let marker = *data.last().context("empty VP9 packet")?;
    let count = usize::from(marker & 7) + 1;
    let width = usize::from((marker >> 3) & 3) + 1;
    let size = 2 + width * count;
    if marker >> 5 != 6 || data.len() < size || data[data.len() - size] != marker {
        return Ok(vec![data]);
    }
    let (mut payload, index) = data.split_at(data.len() - size);
    let mut parts = Vec::with_capacity(count);
    for raw in index[1..size - 1].chunks_exact(width) {
        let mut bytes = [0; 4];
        bytes[..width].copy_from_slice(raw);
        let len = u32::from_le_bytes(bytes) as usize;
        ensure!(len != 0, "empty VP9 superframe component");
        parts.push(payload.split_off(..len).context("VP9 superframe length")?);
    }
    ensure!(payload.is_empty(), "VP9 superframe trailing data");
    Ok(parts)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn superframe_validates_hidden_dimensions_and_index_before_decoding() {
        let mut demux = crate::webm::Demuxer::new(std::io::Cursor::new(include_bytes!(
            "../../tests/fixtures/matte_vp9.webm"
        )))
        .unwrap();
        let (_, packet) = demux.next_packet().unwrap().unwrap();
        let mut two = packet.clone();
        two.extend_from_slice(&packet);
        two.push(0xc9);
        two.extend((packet.len() as u16).to_le_bytes());
        two.extend((packet.len() as u16).to_le_bytes());
        two.push(0xc9);
        let mut decoder = Decoder::new([64, 32], None);
        assert!(decoder.decode(&two, 0).unwrap().is_some());
        let mut wrong = Decoder::new([63, 32], None);
        assert!(
            wrong
                .decode(&two, 0)
                .unwrap_err()
                .to_string()
                .contains("size")
        );
        let index = two.len() - 5;
        two[index] = 0xff;
        assert!(parts(&two).is_err());
        assert!(parts(&[0xc0, 0, 0xc0]).is_err());
    }
}
