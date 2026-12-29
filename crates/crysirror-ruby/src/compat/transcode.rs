// SPDX-License-Identifier: MPL-2.0
//! String transcoding between the encodings Japanese-era Ruby programs use.

use alloc::{format, string::String, vec::Vec};

use encoding_rs::Encoding;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Enc {
    Utf8,
    Binary,
    Ascii,
    Utf16Le,
    Utf16Be,
    Utf32Le,
    Other(&'static Encoding),
}

fn lookup(name: &str) -> Option<Enc> {
    let n = name.to_ascii_uppercase().replace('_', "-");
    Some(match n.as_str() {
        "UTF-8" | "UTF8" | "CP65001" => Enc::Utf8,
        "ASCII-8BIT" | "BINARY" => Enc::Binary,
        "US-ASCII" | "ASCII" | "ANSI-X3.4-1968" | "646" => Enc::Ascii,
        "UTF-16LE" | "UTF-16" => Enc::Utf16Le,
        "UTF-16BE" | "UCS-2BE" => Enc::Utf16Be,
        "UTF-32LE" | "UCS-4LE" => Enc::Utf32Le,
        "SHIFT-JIS" | "SJIS" | "WINDOWS-31J" | "CP932" | "CSWINDOWS31J" | "MS932" => Enc::Other(encoding_rs::SHIFT_JIS),
        "EUC-JP" | "EUCJP" | "EUCJP-MS" | "CP51932" => Enc::Other(encoding_rs::EUC_JP),
        "ISO-2022-JP" => Enc::Other(encoding_rs::ISO_2022_JP),
        "GBK" | "CP936" | "GB2312" | "EUC-CN" => Enc::Other(encoding_rs::GBK),
        "GB18030" => Enc::Other(encoding_rs::GB18030),
        "BIG5" | "CP950" => Enc::Other(encoding_rs::BIG5),
        "EUC-KR" | "CP949" => Enc::Other(encoding_rs::EUC_KR),
        "ISO-8859-1" | "WINDOWS-1252" | "CP1252" => Enc::Other(encoding_rs::WINDOWS_1252),
        _ => Enc::Other(Encoding::for_label(n.as_bytes())?),
    })
}

pub fn valid(data: &[u8], enc: &str) -> bool {
    match lookup(enc) {
        Some(Enc::Utf8) => core::str::from_utf8(data).is_ok(),
        Some(Enc::Ascii) => data.is_ascii(),
        Some(Enc::Binary) | None => true,
        Some(Enc::Utf16Le) | Some(Enc::Utf16Be) => data.len() % 2 == 0,
        Some(Enc::Utf32Le) => data.len() % 4 == 0,
        Some(Enc::Other(e)) => e.decode_without_bom_handling_and_without_replacement(data).is_some(),
    }
}

/// Decodes to Unicode scalar values; `None` marks an invalid byte sequence (one per error).
fn decode(data: &[u8], enc: Enc) -> Vec<Result<char, u8>> {
    let mut out = Vec::new();
    match enc {
        Enc::Utf8 => {
            let mut rest = data;
            while !rest.is_empty() {
                match core::str::from_utf8(rest) {
                    Ok(s) => {
                        out.extend(s.chars().map(Ok));
                        break;
                    }
                    Err(e) => {
                        let (ok, bad) = rest.split_at(e.valid_up_to());
                        out.extend(core::str::from_utf8(ok).unwrap_or("").chars().map(Ok));
                        let n = e.error_len().unwrap_or(bad.len()).max(1);
                        out.push(Err(bad[0]));
                        rest = &bad[n..];
                    }
                }
            }
        }
        Enc::Binary | Enc::Ascii => {
            for &b in data {
                out.push(if b < 0x80 { Ok(b as char) } else { Err(b) });
            }
        }
        Enc::Utf16Le | Enc::Utf16Be => {
            let units: Vec<u16> = data
                .chunks(2)
                .map(|c| if c.len() < 2 { 0xfffd } else if enc == Enc::Utf16Le { u16::from_le_bytes([c[0], c[1]]) } else { u16::from_be_bytes([c[0], c[1]]) })
                .collect();
            for r in char::decode_utf16(units) {
                out.push(r.map_err(|_| 0));
            }
        }
        Enc::Utf32Le => {
            for c in data.chunks(4) {
                let v = if c.len() == 4 { u32::from_le_bytes([c[0], c[1], c[2], c[3]]) } else { 0xd800 };
                out.push(char::from_u32(v).ok_or(0));
            }
        }
        Enc::Other(e) => {
            let mut dec = e.new_decoder_without_bom_handling();
            let mut buf = String::with_capacity(data.len() * 3 + 16);
            let mut src = data;
            loop {
                let (r, read) = dec.decode_to_string_without_replacement(src, &mut buf, true);
                out.extend(buf.chars().map(Ok));
                buf.clear();
                src = &src[read..];
                match r {
                    encoding_rs::DecoderResult::InputEmpty => break,
                    encoding_rs::DecoderResult::Malformed(len, _) => out.push(Err(src.first().copied().unwrap_or(len))),
                    encoding_rs::DecoderResult::OutputFull => buf.reserve(64),
                }
            }
        }
    }
    out
}

/// Encodes one character, or `None` when the target has no mapping for it.
fn encode_char(c: char, enc: Enc, out: &mut Vec<u8>) -> bool {
    match enc {
        Enc::Utf8 => {
            let mut b = [0; 4];
            out.extend_from_slice(c.encode_utf8(&mut b).as_bytes());
        }
        Enc::Binary | Enc::Ascii => {
            if !c.is_ascii() {
                return false;
            }
            out.push(c as u8);
        }
        Enc::Utf16Le | Enc::Utf16Be => {
            let mut b = [0u16; 2];
            for u in c.encode_utf16(&mut b) {
                out.extend_from_slice(&if enc == Enc::Utf16Le { u.to_le_bytes() } else { u.to_be_bytes() });
            }
        }
        Enc::Utf32Le => out.extend_from_slice(&(c as u32).to_le_bytes()),
        Enc::Other(e) => {
            let mut enc = e.new_encoder();
            let mut s = [0u8; 4];
            let mut buf = Vec::with_capacity(8);
            let (r, _) = enc.encode_from_utf8_to_vec_without_replacement(c.encode_utf8(&mut s), &mut buf, true);
            if !matches!(r, encoding_rs::EncoderResult::InputEmpty) {
                return false;
            }
            out.extend(buf);
        }
    }
    true
}

/// Error codes: 1 invalid byte sequence, 2 undefined conversion, 3 converter not found.
pub fn transcode(data: &[u8], from: &str, to: &str, invalid: bool, undef: bool, replace: Option<&[u8]>) -> Result<Vec<u8>, (i64, String)> {
    let (Some(f), Some(t)) = (lookup(from), lookup(to)) else {
        return Err((3, format!("code converter not found ({from} to {to})")));
    };
    if f == t || (f == Enc::Binary && t == Enc::Binary) {
        return Ok(data.to_vec());
    }
    let unicode_target = matches!(t, Enc::Utf8 | Enc::Utf16Le | Enc::Utf16Be | Enc::Utf32Le);
    let default_rep: &[u8] = if unicode_target { "\u{fffd}".as_bytes() } else { b"?" };
    let mut rep_bytes = Vec::new();
    let rep = match replace {
        Some(r) => r,
        None => {
            for c in core::str::from_utf8(default_rep).unwrap_or("?").chars() {
                encode_char(c, t, &mut rep_bytes);
            }
            &rep_bytes
        }
    };
    let mut out = Vec::with_capacity(data.len());
    for item in decode(data, f) {
        match item {
            Ok(c) => {
                if !encode_char(c, t, &mut out) {
                    if !undef {
                        return Err((2, format!("U+{:04X} from UTF-8 to {to}", c as u32)));
                    }
                    out.extend_from_slice(rep);
                }
            }
            Err(b) => {
                if f == Enc::Binary {
                    if !undef {
                        return Err((2, format!("\"\\x{b:02X}\" from ASCII-8BIT to {to}")));
                    }
                } else if !invalid {
                    return Err((1, format!("\"\\x{b:02X}\" on {from}")));
                }
                out.extend_from_slice(rep);
            }
        }
    }
    Ok(out)
}
