//! Read-only census of one retail copy: container and script counts.
//!
//! The census never writes under the game directory and never stores game data;
//! it reports `key=value` lines so a report can quote them verbatim.
//! The record key travels with the game (`system.dat`), so the census also
//! decrypts one record to prove the recovered transform against real bytes.
//! The runtime pool (`runtime.rts`) belongs to the leaf that owns it.

use std::ffi::OsString;
use std::fs::{self, File};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};

use crate::archive::sdts::{
    Store, read_data_section, read_group, read_header, read_record, read_store_run,
};
use crate::archive::srts;
use crate::crypto::{derive_data_schedule, derive_record_schedule, record_material};
use crate::event::DataSection;
use crate::media::MediaKind;
use crate::script_js::{ScriptInventory, engine_hooks, inventory};

/// Environment variable naming the game directory for [`census`].
pub const GAME_DIR_ENV: &str = "SRPG_CENSUS_GAME";

/// Container counts of one copy.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Census {
    /// Records in the trailing name-indexed store run (scripts plus images).
    pub sdts_store_records: usize,
    /// Records of that run whose name ends in `.js`.
    pub sdts_js_units: usize,
    /// Records of that run whose name ends in `.png`.
    pub sdts_png_records: usize,
    /// State of the offset-indexed bulk: `decryptable` once the key is recovered.
    pub sdts_bulk: &'static str,
    /// Media form of the first decrypted bulk record (`png`, `jpeg`, `mpeg`, ...).
    pub sdts_bulk_probe: &'static str,
    /// Absolute end of the store run, as declared by the header.
    pub sdts_store_end: u64,
    /// Plaintext length of the data section that follows the store run.
    pub sdts_data_bytes: usize,
    /// Leading word of that section (`0xFF` there selects one more skipped word).
    pub sdts_data_lead: u32,
    /// PNG divisions of the `runtime.rts` media pool.
    pub rts_png: usize,
    /// Ogg audio streams of that pool. This is the division count, not the
    /// number of `OggS` page signatures inside the pooled bytes.
    pub rts_ogg: usize,
    /// Distinct `<root>.<name>` strings in the decoded units, comments included.
    pub js_root_members: usize,
    /// Distinct `<root>.<name>` accesses outside comments and string literals.
    pub js_root_members_code: usize,
    /// Members reached outside function bodies: the load-time minimal set.
    pub js_root_members_load: usize,
    /// Distinct `ScriptCall_*` names the units mention.
    pub js_hooks_in_store: usize,
    /// Distinct `ScriptCall_*` names in `game.exe`; `None` when it is absent.
    pub js_hooks: Option<usize>,
}

impl Census {
    /// `key=value` lines, in report order.
    pub fn lines(&self) -> Vec<String> {
        vec![
            format!("sdts_store_records={}", self.sdts_store_records),
            format!("sdts_js_units={}", self.sdts_js_units),
            format!("sdts_png_records={}", self.sdts_png_records),
            format!("sdts_bulk={}", self.sdts_bulk),
            format!("sdts_bulk_probe={}", self.sdts_bulk_probe),
            format!("sdts_store_end={:#x}", self.sdts_store_end),
            format!("sdts_data_bytes={}", self.sdts_data_bytes),
            format!("sdts_data_lead={}", self.sdts_data_lead),
            format!("rts_png={}", self.rts_png),
            format!("rts_ogg={}", self.rts_ogg),
            format!("js_root_members={}", self.js_root_members),
            format!("js_root_members_code={}", self.js_root_members_code),
            format!("js_root_members_load={}", self.js_root_members_load),
            format!("js_hooks_in_store={}", self.js_hooks_in_store),
            match self.js_hooks {
                Some(hooks) => format!("js_hooks={hooks}"),
                None => "js_hooks=unknown".to_string(),
            },
        ]
    }
}

/// Resolve the game directory from [`GAME_DIR_ENV`].
///
/// A missing or empty value is a named error: a census without a directory would
/// silently report zeroes.
pub fn require_game_dir(value: Option<OsString>) -> Result<PathBuf> {
    match value {
        Some(value) if !value.is_empty() => Ok(PathBuf::from(value)),
        _ => bail!("census: {GAME_DIR_ENV} is not set and must name the game directory"),
    }
}

/// Name the media form of a decrypted payload by its leading bytes.
fn media_form(bytes: &[u8]) -> &'static str {
    match bytes {
        [0x89, b'P', b'N', b'G', ..] => "png",
        [0xFF, 0xD8, ..] => "jpeg",
        [0xFF, 0xFB, ..] | [0xFF, 0xF3, ..] | [0xFF, 0xFA, ..] | [0xFF, 0xF2, ..] => "mpeg",
        [0x00, 0x01, 0x00, 0x00, ..]
        | [b'O', b'T', b'T', b'O', ..]
        | [b't', b'r', b'u', b'e', ..] => "font",
        _ => "unknown",
    }
}

/// Walk the readable part of `data.dts` under `dir`.
pub fn census(dir: &Path) -> Result<Census> {
    let system_path = dir.join("system.dat");
    let system_dat = fs::read(&system_path)
        .with_context(|| format!("census: cannot read {} (read only)", system_path.display()))?;
    let material = record_material(&system_dat)?;
    let schedule = derive_record_schedule(&material);

    let path = dir.join("data.dts");
    let mut file = File::open(&path)
        .with_context(|| format!("census: cannot open {} (read only)", path.display()))?;
    let header = read_header(&mut file)
        .with_context(|| format!("census: {} is not an SDTS container", path.display()))?;
    let run_start = *header
        .groups
        .last()
        .context("census: header declares no group table")?;
    let stores = read_store_run(&mut file, run_start, header.payload_end).with_context(|| {
        format!(
            "census: store run {run_start:#x}..{:#x} does not align",
            header.payload_end
        )
    })?;

    let mut sdts_store_records = 0;
    let mut sdts_js_units = 0;
    let mut sdts_png_records = 0;
    for store in &stores {
        for record in &store.records {
            sdts_store_records += 1;
            if record.name.to_ascii_lowercase().ends_with(".js") {
                sdts_js_units += 1;
            } else if record.name.to_ascii_lowercase().ends_with(".png") {
                sdts_png_records += 1;
            }
        }
    }

    // Probe one bulk record so the report states whether the key works, not only
    // that it exists.
    let first_group_end = header.groups.get(1).copied().unwrap_or(header.payload_end);
    let group = read_group(&mut file, header.groups[0], first_group_end)
        .context("census: first offset-indexed group does not parse")?;
    let first = group
        .records
        .first()
        .context("census: first group is empty")?;
    let plain = read_record(&mut file, &first.as_record(), Some(&schedule))
        .with_context(|| format!("census: first bulk record {} does not decrypt", first.name))?;

    // The data section past the store run: one `_dynamic` keystream whose first
    // 16 bytes are the material above, so this also re-proves the record key.
    let section = read_data_section(&mut file, &header, Some(&derive_data_schedule()))
        .context("census: the data section after the store run does not decrypt")?;
    let section = DataSection::open(section, &material)
        .context("census: the data section's key copy does not match system.dat")?;

    let scripts = script_store(&stores);
    let ScriptInventory {
        units: _,
        root_members_literal,
        root_members_code,
        root_members_load,
        hooks_in_store,
    } = match scripts {
        Some(store) => inventory(store, &mut file).context("census: script inventory")?,
        None => ScriptInventory::default(),
    };
    let js_hooks = match fs::read(dir.join("game.exe")) {
        Ok(image) => Some(engine_hooks(&image).len()),
        Err(_) => None,
    };

    // The media pool is counted by addressed division, so an Ogg record counts
    // once however many `OggS` pages it carries.
    let pool_path = dir.join("runtime.rts");
    let pool = fs::read(&pool_path)
        .with_context(|| format!("census: cannot read {} (read only)", pool_path.display()))?;
    let pool = srts::parse(&pool).with_context(|| {
        format!(
            "census: {} is not an SRTS v10 media pool",
            pool_path.display()
        )
    })?;
    let mut rts_png = 0;
    let mut rts_ogg = 0;
    for record in pool.records() {
        for division in &record.parts {
            match division.kind {
                MediaKind::Png => rts_png += 1,
                MediaKind::Ogg => rts_ogg += 1,
                MediaKind::Jpeg | MediaKind::Mp3 | MediaKind::Wav => {}
            }
        }
    }

    Ok(Census {
        sdts_store_records,
        sdts_js_units,
        sdts_png_records,
        sdts_bulk: "decryptable",
        sdts_bulk_probe: media_form(&plain),
        sdts_store_end: header.payload_end,
        sdts_data_bytes: section.bytes().len(),
        sdts_data_lead: section.lead(),
        rts_png,
        rts_ogg,
        js_root_members: root_members_literal,
        js_root_members_code: root_members_code,
        js_root_members_load: root_members_load,
        js_hooks_in_store: hooks_in_store,
        js_hooks,
    })
}

/// The store that carries the JavaScript units, if the run has one.
fn script_store(stores: &[Store]) -> Option<&Store> {
    stores.iter().find(|store| {
        store
            .records
            .iter()
            .any(|record| record.name.to_ascii_lowercase().ends_with(".js"))
    })
}
