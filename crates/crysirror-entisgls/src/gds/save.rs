// SPDX-License-Identifier: MPL-2.0
//! CSAVE serializes four banks, then the first and last words of each
//! history ring followed by the rings themselves. No host pointers or PC.
use super::module::{Flags, Module};
use anyhow::{Result, ensure};
use crysirror_core::path::{Mount, VfsPath};

pub(super) const LEN: usize = 14464;
const BANKS: [(&str, i32); 4] = [("L", 100), ("F", 1000), ("M", 1000), ("S", 1000)];
pub(super) fn path(slot: usize) -> Result<VfsPath> {
    ensure!(slot <= 16, "invalid CLW save slot");
    Ok(VfsPath::new(
        Mount::Save,
        &format!("csware/luvwave/lw{slot:04}.sav"),
    )?)
}

pub(super) struct History(pub [i32; 512]);
impl Default for History {
    fn default() -> Self {
        let mut h = Self([0; 512]);
        h.0[0] = 9999;
        h
    }
}
impl History {
    pub fn previous(&self, n: usize) -> i32 {
        self.0[(self.0[255] as usize).wrapping_sub(n + 1) & 255]
    }
    pub fn enter(&mut self, id: i32) {
        let i = self.0[255] as usize;
        if self.0[i] != -1 {
            self.0[255] = ((i + 1) % 255) as i32;
        }
        let i = self.0[255] as usize;
        self.0[i] = id;
        self.0[255] = ((i + 1) % 255) as i32;
        self.0[self.0[255] as usize] = -1;
    }
    pub fn encode(&self, flags: &Flags, next: Option<i32>) -> Result<Vec<u8>> {
        let mut b = Vec::with_capacity(LEN);
        for (bank, n) in BANKS {
            for i in 0..n {
                b.extend(flags.get(flags.address(bank, i)?)?.to_le_bytes());
            }
        }
        let mut ring = self.0;
        if let Some(id) = next {
            ring[ring[255] as usize] = id;
        }
        for i in [0, 256, 255, 511].into_iter().chain(0..512) {
            b.extend(ring[i].to_le_bytes());
        }
        Ok(b)
    }
    pub fn decode(m: &mut Module, b: &[u8]) -> Result<(Self, i32)> {
        ensure!(b.len() == LEN, "invalid CLW save length");
        let mut h = Self::default();
        for (val, bytes) in h.0.iter_mut().zip(b[12416..].chunks_exact(4)) {
            *val = i32::from_le_bytes(bytes.try_into()?);
        }
        ensure!(
            (0..=255).contains(&h.0[255]) && (0..=255).contains(&h.0[511]),
            "bad CLW history index"
        );
        let cursor = h.0[255] as usize;
        let mut id = h.0[cursor];
        if id == -1 {
            id = h.previous(0);
        }
        ensure!(m.scripts.contains_key(&id), "unknown saved scenario {id}");
        // Validate the destination before changing any live flag.
        for (bank, n) in BANKS {
            m.flags.address(bank, 0)?;
            m.flags.address(bank, n - 1)?;
        }
        for ((bank, i), bytes) in BANKS
            .into_iter()
            .flat_map(|(k, n)| (0..n).map(move |i| (k, i)))
            .zip(b.chunks_exact(4))
        {
            m.flags.set(
                m.flags.address(bank, i)?,
                if bank == "L" {
                    0
                } else {
                    i32::from_le_bytes(bytes.try_into()?)
                },
            )?;
        }
        if h.0[cursor] != -1 {
            h.0[255] = ((cursor + 1) % 255) as i32;
            h.0[h.0[255] as usize] = -1;
        }
        Ok((h, id))
    }
}
pub(super) struct Transfer {
    pub slot: usize,
    pub data: Option<Vec<u8>>,
    pub result: Option<u32>,
}
impl Transfer {
    pub fn complete(self, f: &mut Flags, ok: bool) -> Result<()> {
        if let Some(a) = self.result {
            f.set(a, if ok { 0 } else { -1 })?;
        }
        Ok(())
    }
}
