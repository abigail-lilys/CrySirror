// SPDX-License-Identifier: MPL-2.0
//! _scr_label is indexed by script ID, including the initial empty row.
//! The table can refer to initialization scripts outside the story chapters.
use crate::{CHAPTERS, Harmonia, vm::Location};
use anyhow::{Context, Result, ensure};
use crysirror_resource::{DecodeContext, luca_lzw, read_all};
use std::collections::BTreeMap;

impl Harmonia {
    /// Resolve native chapter labels only at verified instruction boundaries.
    pub fn labels(&self, cx: &DecodeContext) -> Result<BTreeMap<(u32, String), Location>> {
        let reader = self.scripts.open(
            self.scripts
                .resolve("_scr_label")
                .context("missing LUCA labels")?,
            cx,
        )?;
        let bound = cx.limits.max_entry_size.min(1 << 20);
        let packed = read_all(reader.as_ref(), bound)?;
        let data = luca_lzw::file(&packed, bound as usize)?;
        let mut rows = std::str::from_utf8(&data)?.lines();
        ensure!(rows.next() == Some(""), "LUCA label row zero");
        let mut labels = BTreeMap::new();
        for chapter in CHAPTERS {
            let row = rows.next().context("missing LUCA chapter label row")?;
            let script = self.chapter(chapter, cx)?;
            let map = crate::vm::index(&script)?;
            for field in row.split_terminator(',') {
                let (name, offset) = field.rsplit_once(':').context("invalid LUCA label")?;
                let pc = offset.parse::<usize>()?;
                ensure!(
                    !name.is_empty() && pc % 2 == 0 && map.get(pc / 2) == Some(&true),
                    "invalid LUCA label target in chapter {chapter}"
                );
                ensure!(
                    labels
                        .insert((chapter, name.to_owned()), Location { chapter, pc })
                        .is_none(),
                    "duplicate LUCA label in chapter {chapter}"
                );
            }
        }
        Ok(labels)
    }
}
