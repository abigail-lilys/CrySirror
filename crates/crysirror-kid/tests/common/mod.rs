// SPDX-License-Identifier: MPL-2.0
//! Builds the engine's files; no commercial game data is involved.
#![allow(dead_code)]

/// Stores `data` as literal runs.
pub fn lnd_literals(data: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    for part in data.chunks(1024 + 32) {
        let extra = part.len() - 1;
        if extra < 32 {
            out.push(extra as u8);
        } else {
            out.extend([0x20 | (extra & 31) as u8, (extra >> 5) as u8]);
        }
        out.extend(part);
    }
    out
}

pub fn lnd_file(data: &[u8]) -> Vec<u8> {
    let mut out = b"lnd\0\0\0\0\0".to_vec();
    out.extend((data.len() as u32).to_le_bytes());
    out.extend([0; 4]);
    out.extend(lnd_literals(data));
    out
}

pub fn prt(version: u16, bits: u16, size: [u16; 2], body: &[u8], alpha: bool) -> Vec<u8> {
    let header: u16 = if version == 0x66 { 0x24 } else { 0x14 };
    let mut out = b"PRT\0".to_vec();
    for value in [
        version,
        bits,
        header,
        header + if bits == 8 { 0x400 } else { 0 },
        size[0],
        size[1],
    ] {
        out.extend(value.to_le_bytes());
    }
    out.extend(u32::from(alpha).to_le_bytes());
    if version == 0x66 {
        for value in [-3i32, 7, 0, 0] {
            out.extend(value.to_le_bytes());
        }
    }
    out.extend(body);
    out
}

/// Encrypts like the format describes, with the key dword at `key_at`.
pub fn cps(image: &[u8], method: u8, key_at: usize) -> Vec<u8> {
    let mut stream = if method == 0 {
        image.to_vec()
    } else {
        lnd_literals(image)
    };
    stream.resize(stream.len().next_multiple_of(4), 0);
    let mut out = b"CPS\0\0\0\0\0\x66\0".to_vec();
    out.extend([method, 1]);
    out.extend((image.len() as u32).to_le_bytes());
    out.extend(b"bmp\0");
    out.extend(stream);
    out.extend((0x0753_4682 + key_at as u32).to_le_bytes());
    let len = out.len();
    out[4..8].copy_from_slice(&(len as u32).to_le_bytes());
    if key_at == 0 {
        return out;
    }
    let word = |data: &[u8], at: usize| u32::from_le_bytes(data[at..at + 4].try_into().unwrap());
    let mut key = word(&out, key_at)
        .wrapping_add(key_at as u32)
        .wrapping_add(0x0378_6425);
    for at in (0x10..len - 4).step_by(4) {
        if at != key_at {
            let value = word(&out, at).wrapping_add(key).wrapping_add(len as u32);
            out[at..at + 4].copy_from_slice(&value.to_le_bytes());
        }
        key = key.wrapping_mul(0x41c6_4e6d).wrapping_add(0x9b06);
    }
    out
}

/// An archive; entries marked true are stored as `lnd` data.
pub fn lnk(files: &[(&str, &[u8], bool)]) -> Vec<u8> {
    let mut out = b"LNK\0".to_vec();
    out.extend((files.len() as u32).to_le_bytes());
    out.extend([0; 8]);
    let mut body = Vec::new();
    for (name, data, packed) in files {
        let data = if *packed {
            lnd_file(data)
        } else {
            data.to_vec()
        };
        out.extend((body.len() as u32).to_le_bytes());
        out.extend(((data.len() as u32) << 1 | u32::from(*packed)).to_le_bytes());
        let mut field = [0; 24];
        field[..name.len()].copy_from_slice(name.as_bytes());
        out.extend(field);
        body.extend(data);
    }
    out.extend(body);
    out
}

/// A small constant as an expression.
pub fn n(value: u8) -> Vec<u8> {
    assert!(value < 16);
    vec![0x80 | value, 0, 0]
}

/// `value` as an expression, for values below 0x1000.
pub fn m(value: u16) -> Vec<u8> {
    vec![0xa0 | (value >> 8) as u8, value as u8, 0, 0]
}

pub fn cat(parts: &[&[u8]]) -> Vec<u8> {
    parts.concat()
}

pub fn file(index: u16) -> Vec<u8> {
    [&[0; 4][..], &index.to_le_bytes()].concat()
}

pub fn script(events: &[Vec<u8>], talks: &[Vec<u8>], files: &[&str]) -> Vec<u8> {
    let mut out = b"SC3\0".to_vec();
    out.resize(12 + events.len() * 4, 0);
    let put = |out: &mut Vec<u8>, at: usize, value: usize| {
        out[at..at + 4].copy_from_slice(&(value as u32).to_le_bytes());
    };
    for (i, event) in events.iter().enumerate() {
        let start = out.len();
        put(&mut out, 12 + i * 4, start);
        out.extend(event);
    }
    let talks_at = out.len();
    let files_at = talks_at + talks.len() * 4;
    put(&mut out, 4, talks_at);
    put(&mut out, 8, files_at);
    out.resize(files_at + files.len() * 4, 0);
    let names = files.iter().map(|name| [name.as_bytes(), b"\0"].concat());
    for (i, part) in talks.iter().cloned().chain(names).enumerate() {
        let start = out.len();
        put(&mut out, talks_at + i * 4, start);
        out.extend(part);
    }
    out
}

/// A sound of six samples.
pub fn waf() -> Vec<u8> {
    let mut data = b"WAF\0\0\0\x01\0".to_vec();
    data.extend(22050u32.to_le_bytes());
    data.extend(0u32.to_le_bytes());
    data.extend(9u16.to_le_bytes());
    data.extend(4u16.to_le_bytes());
    data.extend(6u16.to_le_bytes());
    data.extend(7u16.to_le_bytes());
    for pair in [
        [256i16, 0],
        [512, -256],
        [0, 0],
        [192, 64],
        [240, 0],
        [460, -208],
        [392, -232],
    ] {
        pair.iter().for_each(|v| data.extend(v.to_le_bytes()));
    }
    data.extend(9u32.to_le_bytes());
    assert_eq!(data.len(), 0x38);
    // Predictor 0, delta 16, newest 100, older 50, nibbles 1, 15, 0, 0.
    data.extend([0, 16, 0, 100, 0, 50, 0, 0x1f, 0x00]);
    data
}
