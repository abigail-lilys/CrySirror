// SPDX-License-Identifier: MPL-2.0
//! Native ILLUSION resource semantics. Callers own the source capability,
//! perform bounded reads on a worker and publish only fully validated data.
#![forbid(unsafe_code)]

use anyhow::{Context, Result, ensure};
use glam::Vec3;

mod state;
pub use state::{PointGroups, Settings12};
mod model;
mod objm;
pub use model::{Model, ModelInstance};
mod gmap;
pub use gmap::{GroundMap, Mesh, Node, Plane};

struct Reader<'a>(&'a [u8]);
impl<'a> Reader<'a> {
    fn take(&mut self, size: usize) -> Result<&'a [u8]> {
        let (chunk, rest) = self
            .0
            .split_at_checked(size)
            .context("short ILLUSION record")?;
        self.0 = rest;
        Ok(chunk)
    }
    fn word(&mut self) -> Result<u32> {
        Ok(u32::from_le_bytes(self.take(4)?.try_into()?))
    }
    fn scalar(&mut self) -> Result<f32> {
        let f = f32::from_bits(self.word()?);
        ensure!(f.is_finite(), "non-finite ILLUSION value");
        Ok(f)
    }
    fn xyz(&mut self) -> Result<Vec3> {
        Ok(Vec3::new(self.scalar()?, self.scalar()?, self.scalar()?))
    }
}

/// Layout identities describe the data, independently of any title or release.
#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub enum Layout {
    Gmap10,
    Camera7,
    Index128,
    Settings12,
    PointGroups,
}

impl Layout {
    pub fn name(self) -> &'static str {
        match self {
            Self::Gmap10 => "gmap-10",
            Self::Camera7 => "camera-7",
            Self::Index128 => "index-128",
            Self::Settings12 => "settings-12",
            Self::PointGroups => "points-5x50",
        }
    }
}

mod camera;
pub use camera::{CameraBank, CameraRecord, cameras};

/// The legacy sound player opens loose RIFF effects. The host owns the
/// resulting source and routes it through the regular audio bus.
pub fn wave(bytes: std::sync::Arc<[u8]>) -> Result<Box<dyn crysirror_audio::decoder::AudioSource>> {
    ensure!(
        bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"WAVE"),
        "invalid ILLUSION WAVE"
    );
    crysirror_audio::decoder::open_memory(bytes, Some("wav"))
}

/// Positions are offsets associated with a paired pack. The 512-byte
/// payload of each occupied slot is opaque, not an archive directory.
pub struct Index128<'a> {
    pub positions: Vec<u32>,
    blocks: &'a [u8],
}
impl<'a> Index128<'a> {
    const SLOTS: usize = 128;
    const BLOCK: usize = 512;
    pub const BYTES: usize = Self::SLOTS * (4 + Self::BLOCK);

    pub fn parse(bytes: &'a [u8], pack_size: u64) -> Result<Self> {
        ensure!(
            bytes.len() == Self::BYTES,
            "unsupported ILLUSION index size"
        );
        let (header, blocks) = bytes.split_at(Self::SLOTS * 4);
        let mut positions = Vec::new();
        for (slot, (word, block)) in header
            .chunks_exact(4)
            .zip(blocks.chunks_exact(Self::BLOCK))
            .enumerate()
        {
            let pos = u32::from_le_bytes(word.try_into()?);
            ensure!(
                block.iter().any(|&b| b != 0) == (pos != 0),
                "ILLUSION .ix position and data disagree at slot {slot}"
            );
            if pos == 0 {
                continue;
            }
            ensure!(
                slot == positions.len()
                    && positions.last().is_none_or(|&last| pos > last)
                    && u64::from(pos) < pack_size,
                "invalid ILLUSION .ix position at slot {slot}"
            );
            positions.push(pos);
        }
        ensure!(
            positions.first() == Some(&20),
            "unrecognized ILLUSION .ix header"
        );
        Ok(Self { positions, blocks })
    }

    pub fn slot(&self, id: usize) -> Option<(u32, &'a [u8])> {
        let pos = *self.positions.get(id)?;
        Some((pos, self.blocks.chunks_exact(Self::BLOCK).nth(id)?))
    }
}

#[cfg(test)]
mod tests;

pub mod tracks;

pub mod stage;

/// Jinkou Shoujo 2 (October 2004) native scene and behavior scheduling.
pub mod ai2;
