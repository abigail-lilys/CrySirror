// SPDX-License-Identifier: MPL-2.0
//! The game's files by archive and number.

use anyhow::Result;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Mount {
    Script,
    Background,
    Character,
    Mask,
    System,
    Music,
    Sound,
    Voice,
    Movie,
}

pub trait Files: Send {
    fn read(&self, mount: Mount, id: u32) -> Result<Vec<u8>>;
    fn exists(&self, mount: Mount, id: u32) -> bool;
}

/// The player's saved data, by file name.
pub trait Store: Send {
    /// `None` when there is none yet.
    fn load(&self, name: &str) -> Result<Option<Vec<u8>>>;
    fn save(&mut self, name: &str, data: &[u8]) -> Result<()>;
}
