//! File formats of AI5WIN and AIWIN, as plain functions over bytes.

pub mod archive;
mod boxes;
pub mod film;
pub mod lzss;
pub(crate) mod nanpa;
pub mod picture;

pub(crate) fn u16_at(data: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes(*data.get(at..)?.first_chunk()?))
}
pub(crate) fn u32_at(data: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(*data.get(at..)?.first_chunk()?))
}
