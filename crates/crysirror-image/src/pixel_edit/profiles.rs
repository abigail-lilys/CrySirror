// SPDX-License-Identifier: MPL-2.0
//! Container metadata kept separately from an editable RGBA surface.
use super::*;
use std::io::Cursor;
const MAX: usize = 8 << 20;
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Profiles {
    pub icc: Vec<u8>,
    pub exif: Vec<u8>,
    /// JPEG APP13 payload, including its Photoshop resource header when present.
    pub iptc: Vec<u8>,
}
impl Profiles {
    fn check(&self) -> Result<()> {
        ensure!(
            self.icc
                .len()
                .saturating_add(self.exif.len())
                .saturating_add(self.iptc.len())
                <= MAX,
            "image metadata limit"
        );
        Ok(())
    }
    pub fn read(data: &[u8]) -> Result<Self> {
        ensure!(
            data.len() <= crate::MAX_DECODED_BYTES,
            "encoded image limit"
        );
        let mut out = Self::default();
        if data.starts_with(b"\x89PNG\r\n\x1a\n") {
            let decoder =
                png::Decoder::new_with_limits(Cursor::new(data), png::Limits { bytes: MAX * 2 });
            let reader = decoder.read_info()?;
            let info = reader.info();
            out.icc = info.icc_profile.as_deref().unwrap_or_default().to_vec();
            out.exif = info.exif_metadata.as_deref().unwrap_or_default().to_vec();
        } else if let Some(mut rest) = data.strip_prefix(&[255, 216]) {
            let mut pieces = std::collections::BTreeMap::new();
            let mut count = 0;
            let mut bytes = 0;
            while rest.first() == Some(&255) {
                while rest.first() == Some(&255) {
                    rest = &rest[1..]
                }
                let Some((&kind, r)) = rest.split_first() else {
                    break;
                };
                if matches!(kind, 0xd9 | 0xda) {
                    break;
                }
                if matches!(kind, 0x01 | 0xd0..=0xd8) {
                    rest = r;
                    continue;
                }
                let [a, b, ..] = r else { break };
                let n = u16::from_be_bytes([*a, *b]) as usize;
                let Some(block) = r.get(2..n) else { break };
                rest = &r[n..];
                match kind {
                    0xe1 if block.starts_with(b"Exif\0\0") => out.exif = block[6..].to_vec(),
                    0xed => {
                        ensure!(out.iptc.len() + block.len() <= MAX, "APP13 limit");
                        out.iptc.extend(block)
                    }
                    0xe2 if block.starts_with(b"ICC_PROFILE\0") && block.len() >= 14 => {
                        let (id, total) = (block[12], block[13]);
                        ensure!(
                            total > 0 && id > 0 && id <= total && (count == 0 || total == count),
                            "ICC sequence"
                        );
                        count = total;
                        bytes += block.len() - 14;
                        ensure!(
                            bytes <= MAX && pieces.insert(id, &block[14..]).is_none(),
                            "ICC chunk"
                        );
                    }
                    _ => {}
                }
            }
            if pieces.len() == usize::from(count) {
                for v in pieces.values() {
                    out.icc.extend_from_slice(v)
                }
            }
        }
        out.check()?;
        Ok(out)
    }
    pub fn png(&self, s: &ImageSurface) -> Result<Vec<u8>> {
        self.check()?;
        s.validate()?;
        let mut info = png::Info::with_size(s.width, s.height);
        info.color_type = png::ColorType::Rgba;
        info.bit_depth = png::BitDepth::Eight;
        if !self.icc.is_empty() {
            info.icc_profile = Some(self.icc.as_slice().into());
        }
        if !self.exif.is_empty() {
            info.exif_metadata = Some(self.exif.as_slice().into());
        }
        let mut data = Vec::new();
        let mut w = png::Encoder::with_info(&mut data, info)?.write_header()?;
        w.write_image_data(&s.rgba)?;
        w.finish()?;
        Ok(data)
    }
    pub fn jpeg(&self, s: &ImageSurface, quality: u8) -> Result<Vec<u8>> {
        self.check()?;
        s.validate()?;
        let mut data = Vec::new();
        let mut enc = jpeg_encoder::Encoder::new(&mut data, quality.clamp(1, 100));
        if !self.icc.is_empty() {
            enc.add_icc_profile(&self.icc)?;
        }
        if !self.exif.is_empty() {
            enc.add_app_segment(1, &[b"Exif\0\0".as_slice(), &self.exif].concat())?;
        }
        for payload in self.iptc.chunks(65533) {
            enc.add_app_segment(13, payload)?;
        }
        enc.encode(
            &s.rgba,
            s.width.try_into()?,
            s.height.try_into()?,
            jpeg_encoder::ColorType::Rgba,
        )?;
        Ok(data)
    }
}
