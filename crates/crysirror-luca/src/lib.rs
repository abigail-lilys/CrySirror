// SPDX-License-Identifier: MPL-2.0
//! LUCA System native scenario records.
#![forbid(unsafe_code)]
use anyhow::{Context, Result, ensure};
use crysirror_core::service::AssetReader;
use crysirror_resource::{Archive, ArchiveFormat, DecodeContext, luca_pak::LucaPak, read_all};
use std::sync::Arc;

pub mod adapter;
mod clip;
pub mod gallery;
mod labels;
pub mod media;
pub mod movie;
pub mod profile;
pub mod save;
pub mod scene;
pub mod script;
pub mod stage;
pub mod vm;
pub mod voice;
pub const CHAPTERS: std::ops::RangeInclusive<u32> = 1..=9;

/// Text operand order in the trilingual Windows edition.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Language {
    #[serde(rename = "ja")]
    Japanese,
    #[serde(rename = "en")]
    English,
    #[serde(rename = "zh-CN")]
    SimplifiedChinese,
}

/// Trilingual Harmonia Full HD profile. Other LUCA releases can have different
/// string counts and opcodes even with the same PAK layout.
#[derive(Clone)]
pub struct Harmonia {
    scripts: Arc<dyn Archive>,
    params: Arc<dyn Archive>,
    dialect: Option<Arc<profile::Dialect>>,
    entry: u32,
}

impl Harmonia {
    pub fn open(
        scripts: Arc<dyn AssetReader>,
        params: Arc<dyn AssetReader>,
        cx: &DecodeContext,
    ) -> Result<Self> {
        let scripts = LucaPak.open(scripts, cx)?;
        let params = LucaPak.open(params, cx)?;
        ensure!(
            scripts.entries().len() == 18
                && scripts.resolve("_task") == Some(18)
                && scripts.resolve("_scr_label") == Some(17)
                && scripts.resolve("_varnum") == Some(14)
                && params.entries().len() == 5
                && params.resolve("_cggallery") == Some(990)
                && params.resolve("_movie_adjust") == Some(994),
            "unrecognized LUCA scenario and parameter tables"
        );
        let prefix = scripts.entries()[0]
            .path
            .strip_suffix("_00章")
            .context("LUCA chapter zero")?;
        ensure!(
            !prefix.is_empty()
                && CHAPTERS
                    .clone()
                    .all(|id| scripts.resolve(&format!("{prefix}_{:02}章", id - 1)) == Some(id)),
            "LUCA chapter sequence"
        );
        Ok(Self {
            scripts: scripts.into(),
            params: params.into(),
            dialect: None,
            entry: 1,
        })
    }

    fn lb_en(&self) -> bool {
        self.dialect.as_ref().is_some_and(|d| d.name == "lb_en")
    }

    fn direct(
        reader: Arc<dyn AssetReader>,
        cfg: &profile::ScriptConfig,
        cx: &DecodeContext,
    ) -> Result<Self> {
        let dialect = cfg.compile()?;
        let scripts = dialect.open_archive(reader, cx)?;
        let entry = scripts
            .resolve(&cfg.entry)
            .with_context(|| format!("missing LUCA script {:?}", cfg.entry))?;
        Ok(Self {
            scripts: scripts.into(),
            params: Arc::new(EmptyBank),
            dialect: Some(Arc::new(dialect)),
            entry,
        })
    }

    // Win32 0x491580 indexes the installation's task table from one.
    fn task_table(&self, cx: &DecodeContext) -> Result<Vec<u8>> {
        let id = self
            .scripts
            .resolve("_task")
            .context("missing LUCA _TASK")?;
        let reader = self.scripts.open(id, cx)?;
        read_all(reader.as_ref(), cx.limits.max_entry_size.min(1 << 20))
    }

    fn boundaries(&self, bytes: &[u8]) -> Result<Vec<bool>> {
        let Some(dialect) = &self.dialect else {
            return vm::index(bytes);
        };
        let mut map = vec![false; bytes.len().div_ceil(2)];
        let mut pc = 0;
        while pc < bytes.len() {
            map[pc / 2] = true;
            pc = dialect.record(bytes, pc)?.next;
        }
        Ok(map)
    }

    fn record<'a>(&self, bytes: &'a [u8], pc: usize) -> Result<script::Record<'a>> {
        let Some(d) = &self.dialect else {
            return script::Record::at(bytes, pc);
        };
        let mut r = d.record(bytes, pc)?;
        r.opcode = d.dispatch(&r)?;
        Ok(r)
    }

    fn decode<'a>(
        &self,
        bytes: &'a [u8],
        pc: usize,
        scratch: &'a mut Vec<u8>,
    ) -> Result<script::Record<'a>> {
        let Some(d) = &self.dialect else {
            return script::Record::at(bytes, pc);
        };
        d.decode(bytes, pc, scratch)
    }

    /// Only the requested chapter is materialized. The file's directory also
    /// contains initialization tables which are not chapter bytecode.
    pub fn chapter(&self, id: u32, cx: &DecodeContext) -> Result<Vec<u8>> {
        if self.dialect.is_some() {
            let row = self
                .scripts
                .entries()
                .iter()
                .find(|e| e.id == id)
                .context("missing LUCA chapter")?;
            ensure!(
                !matches!(
                    row.path.to_ascii_lowercase().as_str(),
                    "_task" | "_varstr" | "_scr_label" | "_varnum"
                ),
                "LUCA initialization table is not a scenario"
            );
        } else {
            ensure!(CHAPTERS.contains(&id), "LUCA chapter ID {id}");
        }
        let reader = self.scripts.open(id, cx)?;
        let bytes = read_all(reader.as_ref(), cx.limits.max_entry_size.min(4 << 20))?;
        ensure!(!bytes.is_empty(), "empty LUCA chapter {id}");
        if self.dialect.is_none() {
            ensure!(
                script::Record::at(&bytes, 0)?.opcode == 0x1a,
                "LUCA chapter {id} has no startup"
            );
        }
        Ok(bytes)
    }
}

struct EmptyBank;
impl Archive for EmptyBank {
    fn entries(&self) -> &[crysirror_resource::ArchiveEntry] {
        &[]
    }
    fn open(&self, id: u32, _: &DecodeContext) -> Result<Arc<dyn AssetReader>> {
        anyhow::bail!("missing LUCA resource bank for ID {id}")
    }
}
