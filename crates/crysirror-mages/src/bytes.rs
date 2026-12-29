// SPDX-License-Identifier: MPL-2.0
//! Bounds-checked reads.

use anyhow::{Context, Result};

pub fn slice(data: &[u8], at: usize, len: usize) -> Result<&[u8]> {
    at.checked_add(len)
        .and_then(|end| data.get(at..end))
        .with_context(|| format!("data ends before {at:#x}+{len:#x}"))
}

macro_rules! read {
    ($($name:ident: $type:ident, $from:ident;)*) => {$(
        pub fn $name(data: &[u8], at: usize) -> Result<$type> {
            let bytes = slice(data, at, size_of::<$type>())?;
            Ok($type::$from(bytes.try_into()?))
        }
    )*};
}

read! {
    u16: u16, from_le_bytes;
    u32: u32, from_le_bytes;
    i32: i32, from_le_bytes;
    u16_be: u16, from_be_bytes;
    u32_be: u32, from_be_bytes;
    f32_be: f32, from_be_bytes;
}

pub fn u8(data: &[u8], at: usize) -> Result<u8> {
    Ok(slice(data, at, 1)?[0])
}
