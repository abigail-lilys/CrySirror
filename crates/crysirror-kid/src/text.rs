// SPDX-License-Identifier: MPL-2.0
//! Script text. The engine draws characters by their raw code, so releases reuse codes
//! for characters that their encoding lacks.

use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Encoding {
    /// Shift-JIS.
    #[default]
    #[serde(rename = "sjis")]
    Japanese,
    /// Shift-JIS with codes for `ö`, `ü` and a long dash, as in the English *Ever17*.
    #[serde(rename = "western")]
    English,
    /// GBK, as in the Chinese *Ever17*.
    #[serde(rename = "gbk")]
    Simplified,
    /// Big5.
    #[serde(rename = "big5")]
    Traditional,
}

impl Encoding {
    fn table(self) -> &'static encoding_rs::Encoding {
        match self {
            Self::Japanese | Self::English => encoding_rs::SHIFT_JIS,
            Self::Simplified => encoding_rs::GBK,
            Self::Traditional => encoding_rs::BIG5,
        }
    }

    fn starts_wide(self, byte: u8) -> bool {
        match self {
            Self::Japanese | Self::English => matches!(byte, 0x81..=0x9f | 0xe0..=0xfc),
            Self::Simplified | Self::Traditional => matches!(byte, 0x81..=0xfe),
        }
    }

    /// Reused codes. The first of each encoding separates words and names.
    fn special(self, code: [u8; 2]) -> Option<char> {
        Some(match (self, code) {
            (Self::Japanese | Self::English, [0x87, 0x53]) => '\u{3000}',
            (Self::Simplified, [0xa2, 0xd8]) => '\u{3000}',
            (Self::English, [0x87, 0x4a]) => 'ö',
            (Self::English, [0x87, 0x4b]) => 'ü',
            (Self::English, [0x87, 0x4c]) => '―',
            _ => return None,
        })
    }
}

/// Decodes script text for display.
pub fn decode(raw: &[u8], encoding: Encoding) -> String {
    let plain = |raw| encoding.table().decode_without_bom_handling(raw).0;
    let mut out = String::new();
    let (mut start, mut at) = (0, 0);
    while at < raw.len() {
        let code = match raw[at..] {
            [first, second, ..] if encoding.starts_wide(first) => [first, second],
            _ => {
                at += 1;
                continue;
            }
        };
        if let Some(special) = encoding.special(code) {
            out.push_str(&plain(&raw[start..at]));
            out.push(special);
            start = at + 2;
        }
        at += 2;
    }
    out.push_str(&plain(&raw[start..]));
    out
}
