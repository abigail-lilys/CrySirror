//! AliceSoft pictures as stored: palette indices, RGB565 words, the origin,
//! the default palette bank and a separate alpha plane. System 3.x scripts
//! remap and mask these planes, so finished RGBA is not enough for them.
//! Layouts follow xsystem35-sdl2 0656592803a474417142222df895ee4c093d9685
//! (src/vsp.c, src/pms.c, src/bmp.c).
use super::alice::{pms8, pms16, qnt, qnt_encoding_info, vsp_indices};
use super::common::C;
use anyhow::{Context, Result, ensure};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PlaneFormat {
    Vsp,
    Pms8,
    Pms16,
    Bmp8,
    Qnt,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Samples {
    /// Indices into the palette.
    Indexed(Vec<u8>),
    /// RGB565 words.
    High(Vec<u16>),
    /// Packed R, G, B bytes.
    True(Vec<u8>),
}
#[derive(Clone, Debug)]
pub struct AlicePlanes {
    pub format: PlaneFormat,
    pub origin: [i32; 2],
    pub size: [u32; 2],
    pub samples: Samples,
    pub palette: Option<Vec<[u8; 3]>>,
    /// Palette bank of a VSP, or the mask of the banks a PMS writes.
    pub bank: u16,
    pub alpha: Option<Vec<u8>>,
}

/// Whether the header can only be that of a VSP, which has no signature.
fn is_vsp(bytes: &[u8]) -> bool {
    if bytes.len() < 0x3a {
        return false;
    }
    let [x, y, right, bottom] =
        [0, 2, 4, 6].map(|i| i32::from(u16::from_le_bytes([bytes[i], bytes[i + 1]])));
    let wide = if bytes[8] != 0 { 8 } else { 1 };
    // One title stores pictures of 401 rows.
    x <= 80 * wide
        && y <= 400
        && (1..=80 * wide).contains(&(right - x))
        && (1..=401).contains(&(bottom - y))
}
fn padded(mut palette: Vec<[u8; 3]>) -> Option<Vec<[u8; 3]>> {
    palette.resize(256, [0; 3]);
    Some(palette)
}

/// Decode one picture without applying its palette. `None` means that the
/// bytes are no AliceSoft or indexed bitmap format.
pub fn decode(bytes: &[u8]) -> Result<Option<AlicePlanes>> {
    if bytes.starts_with(b"QNT\0") {
        let origin = qnt_encoding_info(bytes)?.source_origin.unwrap_or_default();
        return qnt_planes(bytes, origin).map(Some);
    }
    if bytes.starts_with(b"PM") && matches!(bytes.get(6), Some(8 | 16)) {
        return pms(bytes).map(Some);
    }
    if bytes.starts_with(b"BM") {
        return bmp8(bytes);
    }
    if is_vsp(bytes) {
        let v = vsp_indices(bytes)?;
        return Ok(Some(AlicePlanes {
            format: PlaneFormat::Vsp,
            origin: v.origin.map(|n| n as i32),
            size: v.size,
            samples: Samples::Indexed(v.indices),
            palette: padded(v.palette.iter().map(|c| [c[0], c[1], c[2]]).collect()),
            bank: v.bank.into(),
            alpha: None,
        }));
    }
    Ok(None)
}

fn qnt_planes(bytes: &[u8], origin: [i32; 2]) -> Result<AlicePlanes> {
    let has_alpha = qnt_encoding_info(bytes)?.has_alpha_plane == Some(true);
    let image = qnt(bytes)?;
    let mut color = Vec::with_capacity(image.rgba.len() / 4 * 3);
    let mut alpha = Vec::with_capacity(if has_alpha { image.rgba.len() / 4 } else { 0 });
    for p in image.rgba.chunks_exact(4) {
        color.extend_from_slice(&p[..3]);
        if has_alpha {
            alpha.push(p[3]);
        }
    }
    Ok(AlicePlanes {
        format: PlaneFormat::Qnt,
        origin,
        size: [image.width, image.height],
        samples: Samples::True(color),
        palette: None,
        bank: 0,
        alpha: has_alpha.then_some(alpha),
    })
}

fn pms(bytes: &[u8]) -> Result<AlicePlanes> {
    let mut c = C::at(bytes, 2)?;
    let version = c.u16()?;
    ensure!(matches!(version, 1 | 2), "PMS version");
    let mut c = C::at(bytes, 6)?;
    let deep = c.u8()? == 16;
    let bank = C::at(bytes, 10)?.u16()?;
    let mut c = C::at(bytes, 16)?;
    let origin = [c.u32()? as i32, c.u32()? as i32];
    let size = [c.u32()?, c.u32()?];
    crysirror_image::rgba_len(size[0], size[1])?;
    let (data, extra) = (c.u32()? as usize, c.u32()? as usize);
    let (w, h) = (size[0] as usize, size[1] as usize);
    let mut d = C::at(bytes, data)?;
    let base = AlicePlanes {
        format: PlaneFormat::Pms16,
        origin,
        size,
        samples: Samples::High(Vec::new()),
        palette: None,
        bank,
        alpha: None,
    };
    if deep {
        let samples = Samples::High(pms16(&mut d, w, h)?);
        let alpha = if extra != 0 {
            Some(pms8(&mut C::at(bytes, extra)?, w, h)?)
        } else {
            None
        };
        return Ok(AlicePlanes {
            samples,
            alpha,
            ..base
        });
    }
    let samples = Samples::Indexed(pms8(&mut d, w, h)?);
    let mut p = C::at(bytes, extra)?;
    let mut palette = Vec::with_capacity(256);
    for _ in 0..256 {
        let c = p.take(3)?;
        palette.push(if version == 1 {
            [c[0], c[1], c[2]]
        } else {
            [c[2], c[1], c[0]]
        });
    }
    Ok(AlicePlanes {
        format: PlaneFormat::Pms8,
        samples,
        palette: Some(palette),
        ..base
    })
}

/// An uncompressed bitmap with palette. Deeper ones are left to the ordinary
/// image decoders.
fn bmp8(bytes: &[u8]) -> Result<Option<AlicePlanes>> {
    let mut c = C::at(bytes, 10)?;
    let (data, header) = (c.u32()? as usize, c.u32()? as usize);
    let (w, h) = (c.u32()?, c.u32()? as i32);
    let planes = c.u16()?;
    let (depth, packed) = (c.u16()?, c.u32()?);
    if depth != 8 || packed != 0 || header < 40 {
        return Ok(None);
    }
    crysirror_image::rgba_len(w, h.unsigned_abs())?;
    let used = C::at(bytes, 46)?.u32()?;
    ensure!(
        planes == 1 && used <= 256,
        "invalid indexed BMP colour table"
    );
    let count = if used == 0 { 256 } else { used as usize };
    let start = header.checked_add(14).context("BMP header size")?;
    ensure!(
        start.checked_add(count * 4).is_some_and(|end| end <= data),
        "indexed BMP pixels overlap header or palette"
    );
    let mut p = C::at(bytes, start)?;
    let mut palette = Vec::with_capacity(256);
    for _ in 0..count {
        let c = p.take(4)?;
        palette.push([c[2], c[1], c[0]]);
    }
    let (row, rows) = (w as usize, h.unsigned_abs() as usize);
    let mut lines = Vec::with_capacity(rows);
    let mut d = C::at(bytes, data)?;
    for _ in 0..rows {
        lines.push(d.take(row)?);
        // The last line may lack its padding.
        d.skip((row.next_multiple_of(4) - row).min(d.left()))?;
    }
    if h > 0 {
        lines.reverse();
    }
    Ok(Some(AlicePlanes {
        format: PlaneFormat::Bmp8,
        origin: [0, 0],
        size: [w, rows as u32],
        samples: Samples::Indexed(lines.concat()),
        palette: padded(palette),
        bank: 0xffff,
        alpha: None,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pms_header(depth: u8, size: [u32; 2], data: u32, extra: u32) -> Vec<u8> {
        let mut b = b"PM\x01\0\x40\0".to_vec();
        b.extend([depth, depth, 0, 0, 0xfe, 0xff, 0, 0, 0, 0]);
        for v in [3, 5, size[0], size[1], data, extra] {
            b.extend(v.to_le_bytes());
        }
        b.resize(64, 0);
        b
    }

    #[test]
    fn pms_keeps_indices_origin_and_bank_mask() {
        let mut b = pms_header(8, [4, 2], 64, 71);
        // One pixel, a run of four that crosses nothing, then the row above.
        b.extend([7, 0xfd, 0, 9, 1, 2, 3]);
        b.extend((0..=255u8).flat_map(|i| [i, 0, 255 - i]));
        let p = decode(&b).unwrap().unwrap();
        assert_eq!(
            (p.format, p.origin, p.size, p.bank),
            (PlaneFormat::Pms8, [3, 5], [4, 2], 0xfffe)
        );
        assert_eq!(p.samples, Samples::Indexed(vec![7, 9, 9, 9, 9, 1, 2, 3]));
        assert_eq!(p.palette.unwrap()[9], [9, 0, 246]);

        let mut b = pms_header(16, [2, 1], 64, 68);
        b.extend([0x1f, 0, 0xe0, 7, 40, 200]);
        let p = decode(&b).unwrap().unwrap();
        assert_eq!(p.samples, Samples::High(vec![0x1f, 0x7e0]));
        assert_eq!(p.alpha, Some(vec![40, 200]));
    }

    #[test]
    fn vsp_keeps_indices_and_bank() {
        // Eight dots by two rows at column 16, bank 3.
        let mut b = [2u16, 1, 3, 3]
            .iter()
            .flat_map(|v| v.to_le_bytes())
            .collect::<Vec<u8>>();
        b.extend([0, 3]);
        b.extend((0..16u8).flat_map(|i| [i, 15, 0]));
        assert_eq!(b.len(), 0x3a);
        b.extend([7, 0xff, 7, 0, 1, 1, 0xf0, 3, 1, 7, 0, 7, 1]);
        let p = decode(&b).unwrap().unwrap();
        assert_eq!(
            (p.format, p.origin, p.size, p.bank),
            (PlaneFormat::Vsp, [16, 1], [8, 2], 3)
        );
        let Samples::Indexed(v) = p.samples else {
            panic!()
        };
        assert_eq!(v[..8], [7, 7, 7, 7, 5, 5, 5, 5]);
        assert_eq!(v[8..], [2, 2, 2, 2, 0, 0, 0, 8]);
        assert_eq!(p.palette.unwrap()[2], [255, 0, 34]);
        // The finished picture comes from the same planes.
        let done = super::super::alice::vsp(&b).unwrap();
        assert_eq!(done.rgba[8 * 4..][..4], [255, 0, 34, 255]);
    }

    #[test]
    fn indexed_bitmaps_come_out_top_down() {
        let mut b = b"BM\0\0\0\0\0\0\0\0".to_vec();
        for v in [54 + 8, 40, 3, 2] {
            b.extend(u32::to_le_bytes(v));
        }
        b.extend([1, 0, 8, 0]);
        for v in [0u32, 0, 0, 0, 2, 0] {
            b.extend(v.to_le_bytes());
        }
        b.extend([1, 2, 3, 0, 4, 5, 6, 0]);
        b.extend([1, 1, 1, 0, 0, 1, 0]);
        let p = decode(&b).unwrap().unwrap();
        assert_eq!(p.samples, Samples::Indexed(vec![0, 1, 0, 1, 1, 1]));
        assert_eq!(p.palette.unwrap()[1], [6, 5, 4]);
        assert!(decode(b"BM\0\0\0\0\0\0\0\0\0\0\0\0").is_err());
        assert!(decode(b"neither of them").unwrap().is_none());
        for (offset, bad) in [(10, 61u32), (26, 0x80002), (46, 257)] {
            let mut invalid = b.clone();
            invalid[offset..offset + 4].copy_from_slice(&bad.to_le_bytes());
            assert!(decode(&invalid).is_err());
        }
    }
}
