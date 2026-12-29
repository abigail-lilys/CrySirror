//! Opaque QR Model 2 symbols with the four-module quiet zone.
use qrcodegen::{BitBuffer, Mask, QrCode, QrCodeEcc, QrSegment, QrSegmentMode, Version};

/// Rasterize Shift-JIS bytes. Levels are L/M/Q/H in order, version 0 and
/// mask -1 select automatically. Returns the square side and RGBA pixels.
pub fn qr_shift_jis(
    bytes: &[u8],
    level: i64,
    version: i64,
    extend: bool,
    mask: i64,
) -> Option<(u32, Vec<u8>)> {
    if bytes.is_empty()
        || bytes.len() > 7089
        || !(0..=40).contains(&version)
        || !(-1..=7).contains(&mask)
    {
        return None;
    }
    use QrCodeEcc::*;
    let ecc = *[Low, Medium, Quartile, High].get(level as usize)?;
    let segments = if bytes.is_ascii() {
        QrSegment::make_segments(std::str::from_utf8(bytes).ok()?)
    } else if let Some(segment) = kanji(bytes) {
        vec![segment]
    } else {
        vec![QrSegment::make_bytes(bytes)]
    };
    let symbol = QrCode::encode_segments_advanced(
        &segments,
        ecc,
        Version::new(version.max(1) as u8),
        Version::new(if version == 0 || extend {
            40
        } else {
            version as u8
        }),
        (mask >= 0).then(|| Mask::new(mask as u8)),
        false,
    )
    .ok()?;
    let side = symbol.size() as usize + 8;
    let mut pixels = vec![255; side * side * 4];
    for y in 0..symbol.size() {
        for x in 0..symbol.size() {
            if symbol.get_module(x, y) {
                let pos = ((y as usize + 4) * side + x as usize + 4) * 4;
                pixels[pos..pos + 3].fill(0);
            }
        }
    }
    Some((side as u32, pixels))
}

fn kanji(bytes: &[u8]) -> Option<QrSegment> {
    if bytes.len() % 2 != 0 {
        return None;
    }
    let mut data = BitBuffer(Vec::new());
    for pair in bytes.chunks_exact(2) {
        let code = u16::from_be_bytes([pair[0], pair[1]]);
        let v = match code {
            0x8140..=0x9ffc => code - 0x8140,
            0xe040..=0xebbf => code - 0xc140,
            _ => return None,
        };
        data.append_bits(u32::from((v >> 8) * 192 + (v & 255)), 13);
    }
    Some(QrSegment::new(
        QrSegmentMode::Kanji,
        bytes.len() / 2,
        data.0,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn versions_and_capacity() {
        let s = [0x93, 0xfa].repeat(10);
        let (size, p) = qr_shift_jis(&s, 0, 1, false, 0).unwrap();
        assert_eq!(size, 29);
        assert_eq!(&p[480..484], &[0, 0, 0, 255]);
        assert!(qr_shift_jis(&s, 3, 1, false, 0).is_none());
        assert!(qr_shift_jis(&s, 3, 1, true, -1).unwrap().0 > size);
    }
}
