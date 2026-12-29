// SPDX-License-Identifier: MPL-2.0
//! MPEG-4 Visual in AVI. The decoder reorders pictures, the container owns time.
use anyhow::{Context, Result, ensure};
use oxideav_mpeg4video::{DecodeOptions, DecodedFrame, Mpeg4VideoDecoder, SpriteEnable, VopHeader};
use std::collections::VecDeque;

pub(super) struct Visual {
    decoder: Mpeg4VideoDecoder,
    size: [u32; 2],
    ready: VecDeque<DecodedFrame>,
    slots: VecDeque<u64>,
    next: u64,
    drained: bool,
}

impl Visual {
    pub(super) fn new(extra: &[u8], size: [u32; 2]) -> Result<Self> {
        ensure!(
            u64::from(size[0]) * u64::from(size[1]) <= 8_388_608,
            "AVI MPEG-4 picture budget"
        );
        let mut state = Self {
            decoder: Mpeg4VideoDecoder::with_options(DecodeOptions::ecosystem()),
            size,
            ready: VecDeque::new(),
            slots: VecDeque::new(),
            next: 0,
            drained: false,
        };
        // Some muxers move the sequence and VOL headers to BITMAPINFO.
        if extra.windows(3).any(|w| w == [0, 0, 1]) {
            state.units(extra, None)?;
        }
        Ok(state)
    }

    /// True when the AVI chunk consumes a clock tick, including a dropped frame.
    pub(super) fn push(&mut self, bytes: &[u8], packet: u64) -> Result<bool> {
        if bytes.is_empty() {
            return Ok(true);
        }
        self.units(bytes, Some(packet))
    }

    fn units(&mut self, bytes: &[u8], packet: Option<u64>) -> Result<bool> {
        // Feed each VOL separately so its dimensions are checked before any
        // VOP can allocate reference pictures, even on an in-band VOL change.
        let mut starts = bytes
            .windows(4)
            .enumerate()
            .filter_map(|(i, w)| (w[..3] == [0, 0, 1]).then_some(i))
            .take(129)
            .collect::<Vec<_>>();
        ensure!(
            !starts.is_empty() && starts.len() <= 128,
            "invalid AVI MPEG-4 start codes"
        );
        starts.push(bytes.len());
        let mut vops = 0;
        for pair in starts.windows(2) {
            let unit = &bytes[pair[0]..pair[1]];
            let code = unit[3];
            let layer = self.decoder.current_layer();
            if code == 0xb6 {
                let slot = packet.context("picture in AVI MPEG-4 configuration")?;
                vops += 1;
                ensure!(vops <= 4, "AVI MPEG-4 packed picture budget");
                let vol = self
                    .decoder
                    .vol()
                    .context("AVI MPEG-4 picture before VOL")?;
                // DivX packed bitstream puts an anchor and a B picture in
                // one chunk, then an uncoded VOP in a later reserved slot.
                // Normal uncoded VOPs still go to the decoder as repeats.
                if slot < self.next && vops == 1 && !VopHeader::from_vol(vol, unit)?.coded {
                    continue;
                }
                let display = slot.max(self.next);
                self.slots.push_back(display);
                self.next = display
                    .checked_add(1)
                    .context("AVI MPEG-4 clock overflow")?;
                ensure!(self.slots.len() <= 8, "AVI MPEG-4 reorder budget");
            }
            self.ready
                .extend(self.decoder.decode(unit).context("AVI MPEG-4 Visual")?);
            if (0x20..=0x2f).contains(&code) {
                let vol = self.decoder.vol().context("missing AVI MPEG-4 VOL")?;
                ensure!(
                    layer.is_none() || layer == self.decoder.current_layer(),
                    "multiple AVI MPEG-4 layers"
                );
                ensure!(
                    [u32::from(vol.width), u32::from(vol.height)] == self.size,
                    "AVI MPEG-4 dimensions disagree with track"
                );
                ensure!(
                    vol.bits_per_pixel == 8
                        && !vol.scalability
                        && !vol.newpred_enable
                        && matches!(vol.sprite_enable, SpriteEnable::NotUsed | SpriteEnable::Gmc),
                    "unsupported AVI MPEG-4 layer configuration"
                );
            }
        }
        Ok(vops > 0)
    }

    pub(super) fn finish(&mut self) -> Result<bool> {
        if !self.drained {
            self.ready.extend(self.decoder.flush());
            self.drained = true;
            ensure!(
                self.ready.len() == self.slots.len(),
                "incomplete AVI MPEG-4 display sequence"
            );
        }
        Ok(!self.ready.is_empty())
    }

    pub(super) fn take(&mut self) -> Result<Option<(u64, Vec<u8>)>> {
        let Some(frame) = self.ready.pop_front() else {
            return Ok(None);
        };
        let slot = self
            .slots
            .pop_front()
            .context("unexpected AVI MPEG-4 picture")?;
        let [w, h] = self.size;
        ensure!(
            frame.bits_per_pixel() == 8
                && frame.width() >= w as usize
                && frame.height() >= h as usize,
            "invalid AVI MPEG-4 output format"
        );
        let rgba = crate::i420::rgba(
            w,
            h,
            [frame.luma_samples(), frame.cb_samples(), frame.cr_samples()],
            [frame.width(), frame.width() / 2],
        )?;
        Ok(Some((slot, rgba)))
    }
}

// DivX 3 uses Microsoft's pre-standard syntax. Dimensions come solely
// from BITMAPINFO, with one I/P picture per packet and no B-picture delay.
use oxideav_msmpeg4::picture::{self, MsV1V2Version, Picture, PictureDims};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum MsVersion {
    V1,
    V2,
    V3,
}

pub(super) struct Microsoft {
    version: MsVersion,
    dims: PictureDims,
    reference: Option<Picture>,
}

impl Microsoft {
    pub(super) fn new(version: MsVersion, [w, h]: [u32; 2]) -> Result<Self> {
        ensure!(
            u64::from(w) * u64::from(h) <= 8_388_608,
            "AVI Microsoft MPEG-4 picture budget"
        );
        Ok(Self {
            version,
            dims: PictureDims::new(w, h)?,
            reference: None,
        })
    }
    pub(super) fn decode(&mut self, bytes: &[u8]) -> Result<Vec<u8>> {
        let mut bits = oxideav_core::bits::BitReader::new(bytes);
        let reference = self.reference.as_ref();
        let pic = match self.version {
            MsVersion::V1 => {
                picture::decode_picture_v1v2(&mut bits, self.dims, MsV1V2Version::V1, reference)
            }
            MsVersion::V2 => {
                picture::decode_picture_v1v2(&mut bits, self.dims, MsV1V2Version::V2, reference)
            }
            MsVersion::V3 => picture::decode_picture(&mut bits, self.dims, reference),
        }
        .context("AVI Microsoft MPEG-4 picture")?;
        let rgba = crate::i420::rgba(
            pic.width,
            pic.height,
            [&pic.y, &pic.cb, &pic.cr],
            [pic.y_stride, pic.c_stride],
        )?;
        self.reference = Some(pic);
        Ok(rgba)
    }
}
