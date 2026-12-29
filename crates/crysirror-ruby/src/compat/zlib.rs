// SPDX-License-Identifier: MPL-2.0
//! zlib, raw deflate and gzip streams for Ruby's `Zlib` module.

use alloc::{format, string::String, vec::Vec};

pub enum Out {
    Bytes(Vec<u8>),
    Int(i64),
    Err(String),
}

fn level(n: i64) -> u8 {
    if n < 0 { 6 } else { n.min(10) as u8 }
}

fn gzip(data: &[u8], n: i64) -> Vec<u8> {
    let mut out = vec_with_header();
    out.extend(miniz_oxide::deflate::compress_to_vec(data, level(n)));
    out.extend_from_slice(&crc32(data, 0).to_le_bytes());
    out.extend_from_slice(&(data.len() as u32).to_le_bytes());
    out
}

fn vec_with_header() -> Vec<u8> {
    alloc::vec![0x1f, 0x8b, 8, 0, 0, 0, 0, 0, 0, 0xff]
}

fn gunzip(data: &[u8]) -> Result<Vec<u8>, String> {
    if data.len() < 18 || data[0] != 0x1f || data[1] != 0x8b || data[2] != 8 {
        return Err("not in gzip format".into());
    }
    let flags = data[3];
    let mut p = 10;
    if flags & 4 != 0 {
        let xlen = *data.get(p).ok_or("truncated gzip")? as usize | (*data.get(p + 1).ok_or("truncated gzip")? as usize) << 8;
        p += 2 + xlen;
    }
    for bit in [8u8, 16] {
        if flags & bit != 0 {
            while *data.get(p).ok_or("truncated gzip")? != 0 {
                p += 1;
            }
            p += 1;
        }
    }
    if flags & 2 != 0 {
        p += 2;
    }
    let body = data.get(p..data.len() - 8).ok_or("truncated gzip")?;
    miniz_oxide::inflate::decompress_to_vec(body).map_err(|e| format!("invalid compressed data -- {e:?}"))
}

pub fn crc32(data: &[u8], init: u32) -> u32 {
    let mut c = !init;
    for &b in data {
        c ^= b as u32;
        for _ in 0..8 {
            c = if c & 1 != 0 { 0xedb8_8320 ^ (c >> 1) } else { c >> 1 };
        }
    }
    !c
}

fn adler32(data: &[u8], init: u32) -> u32 {
    let (mut a, mut b) = (init & 0xffff, init >> 16);
    for &x in data {
        a = (a + x as u32) % 65521;
        b = (b + a) % 65521;
    }
    (b << 16) | a
}

pub fn run(op: &str, data: &[u8], n: i64) -> Out {
    match op {
        "deflate" => Out::Bytes(miniz_oxide::deflate::compress_to_vec_zlib(data, level(n))),
        "deflate_raw" => Out::Bytes(miniz_oxide::deflate::compress_to_vec(data, level(n))),
        "gzip" => Out::Bytes(gzip(data, n)),
        "inflate" => {
            // window bits: negative is raw deflate, 16+ is gzip, 32+ detects
            let r = if n < 0 {
                miniz_oxide::inflate::decompress_to_vec(data).map_err(|e| format!("invalid compressed data -- {e:?}"))
            } else if n >= 32 && data.starts_with(&[0x1f, 0x8b]) || (16..32).contains(&n) {
                gunzip(data)
            } else {
                miniz_oxide::inflate::decompress_to_vec_zlib(data).map_err(|e| format!("invalid compressed data -- {e:?}"))
            };
            match r {
                Ok(b) => Out::Bytes(b),
                Err(e) => Out::Err(e),
            }
        }
        "gunzip" => match gunzip(data) {
            Ok(b) => Out::Bytes(b),
            Err(e) => Out::Err(e),
        },
        "crc32" => Out::Int(crc32(data, n as u32) as i64),
        "adler32" => Out::Int(adler32(data, n as u32) as i64),
        other => Out::Err(format!("unknown zlib operation {other}")),
    }
}
