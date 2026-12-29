// SPDX-License-Identifier: MPL-2.0
//! Repack data in an existing non-executable .rsrc directory. No header,
//! section layout, import, relocation or overlay changes.
use super::{PeData, PeRawResource, PeResourceName};
use anyhow::{Context, Result, ensure};
use std::collections::BTreeMap;

#[derive(PartialOrd, Ord, PartialEq, Eq)]
enum Key {
    Text(Vec<u16>),
    Id(u32),
}
fn key(v: &PeResourceName) -> Result<Key> {
    match v {
        PeResourceName::Name(s) => {
            ensure!(
                !s.is_empty() && !s.contains('\0') && s.len() <= 1024,
                "resource name"
            );
            Ok(Key::Text(s.encode_utf16().collect()))
        }
        PeResourceName::Id(n) => {
            ensure!(*n < 0x8000_0000, "resource id");
            Ok(Key::Id(*n))
        }
    }
}
struct Directory {
    bytes: Vec<u8>,
    cap: usize,
}
impl Directory {
    fn reserve(&mut self, n: usize) -> Result<usize> {
        let at = self.bytes.len();
        let end = at.checked_add(n).context("resource directory overflow")?;
        ensure!(end <= self.cap, super::ResourceDirectoryFull);
        self.bytes.resize(end, 0);
        Ok(at)
    }
    fn word(&mut self, at: usize, n: u16) {
        self.bytes[at..at + 2].copy_from_slice(&n.to_le_bytes());
    }
    fn dword(&mut self, at: usize, n: u32) {
        self.bytes[at..at + 4].copy_from_slice(&n.to_le_bytes());
    }
    fn table<T>(&mut self, entries: &BTreeMap<Key, T>) -> Result<usize> {
        self.reserve((4 - self.bytes.len() % 4) % 4)?;
        let at = self.reserve(16 + 8 * entries.len())?;
        let names = entries
            .keys()
            .take_while(|k| matches!(k, Key::Text(_)))
            .count();
        self.word(at + 12, names as u16);
        self.word(at + 14, (entries.len() - names) as u16);
        for (i, k) in entries.keys().enumerate() {
            let id = match k {
                Key::Id(n) => *n,
                Key::Text(s) => {
                    let p = self.reserve(2 + s.len() * 2)?;
                    self.word(p, s.len() as u16);
                    for (j, &u) in s.iter().enumerate() {
                        self.word(p + 2 + j * 2, u);
                    }
                    p as u32 | 0x8000_0000
                }
            };
            self.dword(at + 16 + i * 8, id);
        }
        Ok(at)
    }
}
impl PeData<'_> {
    /// Return a new data image. Only the original resource directory span
    /// may change. Signed files and non-dedicated sections are unsupported.
    pub fn with_resources(&self, rows: &[(PeResourceName, PeRawResource)]) -> Result<Vec<u8>> {
        ensure!(
            rows.len() <= 1024 && self.bytes.len() <= super::MAX_PE_BYTES,
            "PE resource budget"
        );
        let u32_at = |i: usize| -> Result<u32> {
            Ok(u32::from_le_bytes(
                self.bytes
                    .get(i..i + 4)
                    .context("PE header extent")?
                    .try_into()?,
            ))
        };
        let opt = (u32_at(60)? as usize)
            .checked_add(24)
            .context("PE header offset")?;
        let dirs = opt
            + match u32_at(opt)? & 65535 {
                0x10b => 96,
                0x20b => 112,
                _ => anyhow::bail!("PE header magic"),
            };
        let count = u32_at(dirs - 4)?;
        ensure!(
            count >= 3 && (count < 5 || (u32_at(dirs + 32)? == 0 && u32_at(dirs + 36)? == 0)),
            "missing resources or signed PE"
        );
        let rva = u32_at(dirs + 16)?;
        let cap = u32_at(dirs + 20)? as usize;
        ensure!(cap <= 32 * 1024 * 1024 && cap >= 16, "PE resource capacity");
        self.rva_slice(rva, cap)?;
        let section = self
            .sections
            .iter()
            .find(|s| s.rva == rva && s.name == *b".rsrc\0\0\0")
            .context("dedicated .rsrc required")?;
        let start = section.file_offset as usize;
        ensure!(
            section.characteristics & 0x2000_0020 == 0
                && start >= self.header_size as usize
                && cap <= section.file_size as usize
                && cap <= section.virtual_size as usize
                && start + cap <= self.bytes.len(),
            "resource section extent"
        );
        for other in &self.sections {
            if !std::ptr::eq(other, section) {
                let p = other.file_offset as usize;
                ensure!(
                    p >= start + cap || p + other.file_size as usize <= start,
                    "overlapping file sections"
                );
            }
        }
        let mut tree = BTreeMap::<Key, BTreeMap<Key, BTreeMap<Key, &[u8]>>>::new();
        for (kind, row) in rows {
            let old = tree
                .entry(key(kind)?)
                .or_default()
                .entry(key(&row.name)?)
                .or_default()
                .insert(Key::Id(row.language.into()), &row.bytes);
            ensure!(old.is_none(), "duplicate resource");
        }
        ensure!(tree.len() <= 256, "resource type limit");
        let mut d = Directory { bytes: vec![], cap };
        let root = d.table(&tree)?;
        for (i, names) in tree.values().enumerate() {
            let np = d.table(names)?;
            d.dword(root + 20 + i * 8, np as u32 | 0x8000_0000);
            for (j, langs) in names.values().enumerate() {
                let lp = d.table(langs)?;
                d.dword(np + 20 + j * 8, lp as u32 | 0x8000_0000);
                for (k, data) in langs.values().enumerate() {
                    d.reserve((4 - d.bytes.len() % 4) % 4)?;
                    let p = d.reserve(16)?;
                    d.dword(lp + 20 + k * 8, p as u32);
                    let at = d.reserve(data.len())?;
                    d.dword(
                        p,
                        rva.checked_add(at as u32)
                            .context("resource RVA overflow")?,
                    );
                    d.dword(p + 4, data.len() as u32);
                    d.bytes[at..at + data.len()].copy_from_slice(data);
                }
            }
        }
        let mut out = self.bytes.to_vec();
        out[start..start + cap].fill(0);
        out[start..start + d.bytes.len()].copy_from_slice(&d.bytes);
        Ok(out)
    }
}
