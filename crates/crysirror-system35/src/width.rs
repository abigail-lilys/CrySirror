//! Half-width and full-width forms of script text.

use crate::io::Encoding;
use crate::vars::is_lead;

/// Narrow forms of the double-byte symbols from 0x8140.
const NARROW_SIGNS: [u8; 88] = [
    0x20, 0xa4, 0xa1, 0x2c, 0x2e, 0xa5, 0x3a, 0x3b, 0x3f, 0x21, 0xde, 0xdf, 0, 0x60, 0, 0x5e, 0x7e,
    0x5f, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0xb0, 0, 0, 0x2f, 0, 0, 0, 0x7c, 0, 0, 0, 0x27, 0, 0x22, 0x28,
    0x29, 0, 0, 0x5b, 0x5d, 0x7b, 0x7d, 0, 0, 0, 0, 0xa2, 0xa3, 0, 0, 0, 0, 0x2b, 0x2d, 0, 0, 0, 0,
    0x3d, 0, 0x3c, 0x3e, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0x5c, 0x24, 0, 0, 0x25, 0x23, 0x26, 0x2a,
    0x40,
];

/// Narrow forms of the double-byte katakana from 0x8340.
const NARROW_KANA: [u8; 84] = [
    0xa7, 0xb1, 0xa8, 0xb2, 0xa9, 0xb3, 0xaa, 0xb4, 0xab, 0xb5, 0xb6, 0, 0xb7, 0, 0xb8, 0, 0xb9, 0,
    0xba, 0, 0xbb, 0, 0xbc, 0, 0xbd, 0, 0xbe, 0, 0xbf, 0, 0xc0, 0, 0xc1, 0, 0xaf, 0xc2, 0, 0xc3, 0,
    0xc4, 0, 0xc5, 0xc6, 0xc7, 0xc8, 0xc9, 0xca, 0, 0, 0xcb, 0, 0, 0xcc, 0, 0, 0xcd, 0, 0, 0xce, 0,
    0, 0xcf, 0xd0, 0, 0xd1, 0xd2, 0xd3, 0xac, 0xd4, 0xad, 0xd5, 0xae, 0xd6, 0xd7, 0xd8, 0xd9, 0xda,
    0xdb, 0, 0xdc, 0, 0, 0xa6, 0xdd,
];

/// Wide forms of the bytes from 0xa0.
const WIDE_KANA: [u16; 64] = [
    0x8140, 0x8142, 0x8175, 0x8176, 0x8141, 0x8145, 0x82f0, 0x829f, 0x82a1, 0x82a3, 0x82a5, 0x82a7,
    0x82e1, 0x82e3, 0x82e5, 0x82c1, 0x815b, 0x82a0, 0x82a2, 0x82a4, 0x82a6, 0x82a8, 0x82a9, 0x82ab,
    0x82ad, 0x82af, 0x82b1, 0x82b3, 0x82b5, 0x82b7, 0x82b9, 0x82bb, 0x82bd, 0x82bf, 0x82c2, 0x82c4,
    0x82c6, 0x82c8, 0x82c9, 0x82ca, 0x82cb, 0x82cc, 0x82cd, 0x82d0, 0x82d3, 0x82d6, 0x82d9, 0x82dc,
    0x82dd, 0x82de, 0x82df, 0x82e0, 0x82e2, 0x82e4, 0x82e6, 0x82e7, 0x82e8, 0x82e9, 0x82ea, 0x82eb,
    0x82ed, 0x82f1, 0x814a, 0x814b,
];

fn narrow_pair(a: u8, b: u8) -> Option<u8> {
    let at = usize::from(b).checked_sub(0x40)?;
    let c = match (a, b) {
        (0x81, _) => *NARROW_SIGNS.get(at)?,
        (0x82, 0x4f..=0x58) => b - 0x4f + b'0',
        (0x82, 0x60..=0x79) => b - 0x60 + b'A',
        (0x82, 0x81..=0x9a) => b - 0x81 + b'a',
        (0x83, _) => *NARROW_KANA.get(at)?,
        _ => 0,
    };
    (c != 0).then_some(c)
}

pub(crate) fn narrow(s: &[u8], encoding: Encoding) -> Vec<u8> {
    let mut out = Vec::with_capacity(s.len());
    match encoding {
        Encoding::Sjis => {
            let mut i = 0;
            while i < s.len() {
                if is_lead(s[i]) && i + 1 < s.len() {
                    match narrow_pair(s[i], s[i + 1]) {
                        Some(c) => out.push(c),
                        None => out.extend_from_slice(&s[i..i + 2]),
                    }
                    i += 2;
                } else {
                    out.push(s[i]);
                    i += 1;
                }
            }
        }
        Encoding::Gbk => {
            let mut i = 0;
            while i < s.len() {
                match s[i..] {
                    [0xa1, 0xa1, ..] => out.push(b' '),
                    [0xa3, b @ 0xa1..=0xfd, ..] => out.push(b - 0x80),
                    [a @ 0x81..=0xff, b, ..] => out.extend([a, b]),
                    _ => {
                        out.push(s[i]);
                        i += 1;
                        continue;
                    }
                }
                i += 2;
            }
        }
        Encoding::Utf8 => {
            const FROM: &str = "’”　、。「」゛゜ァアィイゥウェエォオカキクケコサシスセソタチッツテトナニヌネノハヒフヘホマミムメモャヤュユョヨラリルレロワヲン・ー￣￥";
            const TO: &str = "'\" ､｡｢｣ﾞﾟｧｱｨｲｩｳｪｴｫｵｶｷｸｹｺｻｼｽｾｿﾀﾁｯﾂﾃﾄﾅﾆﾇﾈﾉﾊﾋﾌﾍﾎﾏﾐﾑﾒﾓｬﾔｭﾕｮﾖﾗﾘﾙﾚﾛﾜｦﾝ･ｰ~\\";
            let text = String::from_utf8_lossy(s);
            let mapped: String = text
                .chars()
                .map(|c| match c {
                    '！'..='～' => char::from_u32(c as u32 - 0xfee0).unwrap_or(c),
                    _ => FROM
                        .chars()
                        .zip(TO.chars())
                        .find(|p| p.0 == c)
                        .map_or(c, |p| p.1),
                })
                .collect();
            out = mapped.into_bytes();
        }
    }
    out
}

/// Only Shift_JIS text has a wide form in the original.
pub(crate) fn widen(s: &[u8], encoding: Encoding) -> Vec<u8> {
    if encoding != Encoding::Sjis {
        return s.to_vec();
    }
    let mut out = Vec::with_capacity(s.len() * 2);
    let mut i = 0;
    while i < s.len() {
        match s[i] {
            0x20 => out.extend([0x81, 0x40]),
            c @ 0xa0..=0xdf => out.extend(WIDE_KANA[usize::from(c - 0xa0)].to_be_bytes()),
            c if c >= 0x80 && i + 1 < s.len() => {
                out.extend([c, s[i + 1]]);
                i += 1;
            }
            c => out.push(c),
        }
        i += 1;
    }
    out
}

/// A decimal number cut to its last `width` digits, or padded with blanks.
pub(crate) fn number(n: i32, width: u8) -> String {
    let width = usize::from(width);
    let s = format!("{n:width$}");
    if width == 0 {
        s
    } else {
        s[s.len() - width..].to_owned()
    }
}

/// The same with full-width digits.
pub(crate) fn wide_number(n: i32, width: u8) -> String {
    number(n, width)
        .chars()
        .map(|c| {
            if c == ' ' {
                '\u{3000}'
            } else {
                char::from_u32(c as u32 + 0xfee0).unwrap_or(c)
            }
        })
        .collect()
}

pub(crate) fn has_half(s: &[u8]) -> bool {
    let mut i = 0;
    while i < s.len() {
        if !is_lead(s[i]) {
            return true;
        }
        i += 2;
    }
    false
}

pub(crate) fn has_full(s: &[u8]) -> bool {
    s.iter().any(|&c| is_lead(c))
}
