// SPDX-License-Identifier: MPL-2.0
//! Harmonia FHD builds image attribute 2 from PARAM.PAK, not the physical
//! image PAK descriptors (Win64 0x1E5D0). Its value is the saved bit plus one.
use crate::{Harmonia, script::word};
use anyhow::{Context, Result, ensure};
use crysirror_resource::{DecodeContext, read_all};
use std::{collections::BTreeMap, sync::Arc};

/// The native order of gallery pages, thumbnails and their variations.
#[derive(Clone)]
pub struct Gallery {
    pages: Vec<Vec<Arc<[u16]>>>,
    bits: BTreeMap<u16, u16>,
}

impl Harmonia {
    pub fn gallery(&self, cx: &DecodeContext) -> Result<Gallery> {
        cx.check_cancelled()?;
        let source = self.params.open(990, cx)?;
        let bytes = read_all(source.as_ref(), cx.limits.max_entry_size.min(128 << 10))?;
        Gallery::parse(&bytes)
    }
}

fn ids(data: &mut &[u8]) -> Result<Vec<u16>> {
    let n = usize::from(word(data)?);
    ensure!(n > 0 && n <= 2000, "LUCA gallery list size");
    (0..n).map(|_| word(data)).collect()
}

impl Gallery {
    fn parse(mut data: &[u8]) -> Result<Self> {
        ensure!(
            data.split_off(..6) == Some(&[0u8; 6][..]),
            "LUCA gallery header"
        );
        let count = word(&mut data)?;
        ensure!(
            (1..=128).contains(&count) && word(&mut data)? == 1,
            "LUCA gallery layout"
        );
        let mut selectors = Vec::new();
        for _ in 0..count {
            let page = ids(&mut data)?;
            for _ in &page {
                // UTF-16 thumbnail labels, empty in this release.
                while word(&mut data)? != 0 {}
            }
            selectors.push(page);
        }
        let n = word(&mut data)?;
        ensure!(n <= 2000, "LUCA gallery group count");
        let mut groups: Vec<Arc<[u16]>> = Vec::new();
        for _ in 0..n {
            groups.push(ids(&mut data)?.into());
        }
        let mut bits = BTreeMap::new();
        let mut seen = vec![false; 65536];
        while !data.is_empty() {
            let first = usize::from(word(&mut data)?);
            ensure!(
                first != 0 && word(&mut data)? == 0,
                "LUCA gallery image range"
            );
            let len = usize::from(word(&mut data)?);
            ensure!(
                len > 0 && first + len <= seen.len(),
                "LUCA gallery range size"
            );
            for id in first..first + len {
                ensure!(
                    !std::mem::replace(&mut seen[id], true),
                    "overlapping LUCA gallery image ranges"
                );
                let bit = word(&mut data)?;
                if bit != u16::MAX {
                    ensure!(bit < 2000, "LUCA gallery flag outside system data");
                    bits.insert(id as u16, bit);
                }
            }
        }
        // Validate each group once even if many selectors reuse it.
        for group in &groups {
            ensure!(
                group.iter().all(|image| bits.contains_key(image)),
                "LUCA gallery variation without flag"
            );
        }
        let mut pages = Vec::new();
        for page in selectors {
            let mut entries = Vec::new();
            for id in page {
                // 0x1EB60 interprets a negative selector as ~group_index.
                let images: Arc<[u16]> = if (id as i16) < 0 {
                    groups
                        .get(usize::from(!id))
                        .context("LUCA gallery group reference")?
                        .clone()
                } else {
                    ensure!(bits.contains_key(&id), "LUCA gallery image without flag");
                    Arc::from([id])
                };
                entries.push(images);
            }
            pages.push(entries);
        }
        Ok(Self { pages, bits })
    }

    /// Each entry holds the image IDs in native variation order.
    pub fn pages(&self) -> &[Vec<Arc<[u16]>>] {
        &self.pages
    }

    /// Unlisted images and -1 in the bank table do not set a system bit.
    pub fn flag(&self, id: u16) -> Option<u16> {
        self.bits.get(&id).copied()
    }

    pub fn mapped_images(&self) -> impl Iterator<Item = u16> + '_ {
        self.bits.keys().copied()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn gallery_resolves_signed_groups_and_rejects_invalid_tables() -> Result<()> {
        let words = [
            0u16, 0, 0, 1, 1, 2, 65535, 101, 0, 0, 1, 2, 102, 101, 100, 0, 3, 65535, 10, 7,
        ];
        let data: Vec<_> = words.into_iter().flat_map(u16::to_le_bytes).collect();
        let g = Gallery::parse(&data)?;
        assert_eq!(g.flag(100), None);
        assert_eq!(g.flag(101), Some(10));
        assert_eq!(g.flag(102), Some(7));
        assert_eq!(&*g.pages()[0][0], &[102, 101]);
        assert_eq!(&*g.pages()[0][1], &[101]);
        for n in 0..data.len() {
            assert!(Gallery::parse(&data[..n]).is_err());
        }
        for (index, value) in [(6, 65534u16), (12, 100), (14, 65535), (19, 2000)] {
            let mut bad = data.clone();
            bad[2 * index..2 * index + 2].copy_from_slice(&value.to_le_bytes());
            assert!(Gallery::parse(&bad).is_err());
        }
        let mut dup = data.clone();
        dup.extend(&data[28..]);
        assert!(Gallery::parse(&dup).is_err());
        Ok(())
    }
}
