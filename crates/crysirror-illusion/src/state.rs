// SPDX-License-Identifier: MPL-2.0
//! Native state records. Storage capability, filenames and commits are
//! caller-owned. These formats are not a replacement for progression saves.
use super::Reader;
use anyhow::{Result, ensure};
use glam::{Vec2, Vec3};

/// The x86 reader at 0x53943e and writer at 0x5392d1 transfer 12 words.
/// The gap in the runtime structure between offsets 0x20 and 0x44 is NOT
/// present on disk. Unknown option values round-trip without normalization.
#[derive(Debug, PartialEq, Eq)]
pub struct Settings12 {
    pub words: [u32; 12],
}

impl Settings12 {
    pub const BYTES: usize = 48;
    pub fn parse(bytes: &[u8]) -> Result<Self> {
        ensure!(
            bytes.len() == Self::BYTES,
            "unsupported ILLUSION settings size"
        );
        let mut reader = Reader(bytes);
        let mut words = [0; 12];
        for word in &mut words {
            *word = reader.word()?;
        }
        Ok(Self { words })
    }
    pub fn encode(&self) -> [u8; Self::BYTES] {
        let mut bytes = [0; Self::BYTES];
        for (slot, word) in bytes.chunks_exact_mut(4).zip(self.words) {
            slot.copy_from_slice(&word.to_le_bytes());
        }
        bytes
    }
}

/// W00 layout, read at VA 0x42e627 and 0x43190a. The five XYZ blocks
/// start 0x258 bytes apart. The native working copies project to XZ.
/// No inference about the remaining unused coordinates is needed.
#[derive(Debug)]
pub struct PointGroups {
    pub groups: [Vec<Vec3>; 5],
}

impl PointGroups {
    const CAPACITY: usize = 50;
    pub const BYTES: usize = 5 * (Self::CAPACITY * 12 + 4);
    pub fn parse(bytes: &[u8]) -> Result<Self> {
        ensure!(
            bytes.len() == Self::BYTES,
            "unsupported ILLUSION point group size"
        );
        let (points, counts) = bytes.split_at(Self::BYTES - 20);
        let mut counts = Reader(counts);
        let mut groups: [Vec<Vec3>; 5] = Default::default();
        for (group, points) in groups
            .iter_mut()
            .zip(points.chunks_exact(Self::CAPACITY * 12))
        {
            let count = counts.word()? as usize;
            ensure!(
                count <= Self::CAPACITY,
                "ILLUSION point count exceeds group capacity"
            );
            let mut points = Reader(points);
            *group = (0..count).map(|_| points.xyz()).collect::<Result<_>>()?;
        }
        Ok(Self { groups })
    }
    pub fn projected(&self, group: usize) -> Option<impl Iterator<Item = Vec2> + '_> {
        Some(self.groups.get(group)?.iter().map(|v| Vec2::new(v.x, v.z)))
    }
}
