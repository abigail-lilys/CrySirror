// SPDX-License-Identifier: MPL-2.0
//! Entis GDS 1 and EntisGLS 3 Cotopha adapters.
#![forbid(unsafe_code)]
#[cfg(feature = "runtime")]
mod adapter;
#[cfg(any(feature = "runtime", test))]
mod classes;
#[cfg(any(feature = "runtime", test))]
mod filter;
#[cfg(any(feature = "runtime", test))]
mod form;
#[cfg(any(feature = "runtime", test))]
mod frames;
#[cfg(feature = "runtime")]
mod gds;
#[cfg(any(feature = "runtime", test))]
mod image;
#[cfg(any(feature = "runtime", test))]
mod message;
#[cfg(any(feature = "runtime", test))]
mod sakura;
#[cfg(any(feature = "runtime", test))]
mod sprite;
#[cfg(any(feature = "runtime", test))]
mod value;
#[cfg(any(feature = "runtime", test))]
mod vm;
#[cfg(feature = "runtime")]
pub use adapter::register;

/// Recognize a Cotopha execution image, excluding other Entis media and archives.
pub fn is_cotopha(bytes: &[u8]) -> bool {
    bytes.len() >= 64
        && bytes.starts_with(b"Entis\x1a\0\0")
        && bytes[16..64].split(|&c| c == 0).next() == Some(b"Cotopha Image file".as_slice())
}

#[cfg(test)]
mod tests;

/// Match the original GDS 1 directory format independently of Cotopha.
pub fn is_gds1(bytes: &[u8]) -> bool {
    bytes.len() >= 64
        && bytes
            .starts_with(b"Entis\x1a\0\0\0\x01\0\xff\0\0\0\0Game Development System Execute-File\0")
}
