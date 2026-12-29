// SPDX-License-Identifier: MPL-2.0
//! Source pixel density. A missing physical unit is an aspect ratio only.
pub fn dpi(bytes: &[u8]) -> Option<[f32; 2]> {
    let density = |x: f64, y: f64, scale: f64| {
        (x > 0. && y > 0.).then_some([(x * scale) as f32, (y * scale) as f32])
    };
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        let mut rest = &bytes[8..];
        while rest.len() >= 12 {
            let len = u32::from_be_bytes(rest[..4].try_into().ok()?) as usize;
            let kind = &rest[4..8];
            let chunk = rest.get(..len.checked_add(12)?)?;
            if kind == b"IDAT" || kind == b"IEND" {
                break;
            }
            if kind == b"pHYs" && len == 9 && chunk[16] == 1 {
                if crc32fast::hash(&chunk[4..17])
                    != u32::from_be_bytes(chunk[17..21].try_into().ok()?)
                {
                    return None;
                }
                let x = u32::from_be_bytes(chunk[8..12].try_into().ok()?);
                let y = u32::from_be_bytes(chunk[12..16].try_into().ok()?);
                return density(x.into(), y.into(), 0.0254);
            }
            rest = &rest[chunk.len()..];
        }
    } else if bytes.starts_with(b"BM")
        && u32::from_le_bytes(bytes.get(14..18)?.try_into().ok()?) >= 40
    {
        let x = i32::from_le_bytes(bytes.get(38..42)?.try_into().ok()?);
        let y = i32::from_le_bytes(bytes.get(42..46)?.try_into().ok()?);
        return density(x.into(), y.into(), 0.0254);
    } else if bytes.starts_with(&[0xff, 0xd8]) {
        let mut rest = &bytes[2..];
        while rest.starts_with(&[0xff]) {
            rest = &rest[1..];
            while rest.starts_with(&[0xff]) {
                rest = &rest[1..];
            }
            let marker = *rest.first()?;
            if matches!(marker, 0xda | 0xd9) {
                break;
            }
            let len = u16::from_be_bytes(rest.get(1..3)?.try_into().ok()?) as usize;
            let chunk = rest.get(3..1 + len)?;
            if marker == 0xe0 && chunk.starts_with(b"JFIF\0") && chunk.len() >= 12 {
                let scale = match chunk[7] {
                    1 => 1.,
                    2 => 2.54,
                    _ => return None,
                };
                let x = u16::from_be_bytes([chunk[8], chunk[9]]);
                let y = u16::from_be_bytes([chunk[10], chunk[11]]);
                return density(x.into(), y.into(), scale);
            }
            rest = &rest[1 + len..];
        }
    }
    None
}

#[test]
fn physical_units_and_truncated_headers() {
    let mut file = b"\xff\xd8\xff\xe0\x00\x10JFIF\0\x01\x02\x01\x00\x48\x00\x90\x00\x00".to_vec();
    assert_eq!(dpi(&file), Some([72., 144.]));
    file[13] = 0;
    assert_eq!(dpi(&file), None);
    file[13] = 2;
    assert_eq!(dpi(&file), Some([182.88, 365.76]));
    for i in 0..file.len() {
        assert!(dpi(&file[..i]).is_none());
    }
}
