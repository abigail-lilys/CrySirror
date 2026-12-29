//! Bishop/BSXX install layout: `bsxx.ini`, the `data/*.bsa` volumes and a
//! `BSXScript` scenario pack.
//!
//! The gates are the ones `docs/native-api/bishop.md` records, and none of them
//! is the executable: the engine image is packed (`bishop-packed`), so a name or
//! a digest would be a guess. `bsxx.ini` is the title file every install keeps
//! beside the engine, `data/embed.bsa` is the one-entry boot volume that must
//! open as `bishop/bsa` and carry `boot.lua` when it is present, and `data/bsxx.dat` must begin
//! with the container header. Nothing is executed: the boot volume's index is
//! read through the shared format registry, and the pack is read for its 16-byte
//! prefix only.
//!
//! No archive mount is published. The boot volume and the scenario pack are read
//! as files from the asset root, and the engine's own resource registry has no
//! `bishop/bsa` entry, so an unindexable mount would abort the launch instead of
//! helping it.
use super::*;
use crysirror_core::{service::AssetReader, state::ClientId};
use crysirror_tasks::Cancellation;
use std::{
    io::{Read, Seek, SeekFrom},
    sync::{Arc, Mutex},
};

/// Archive budget: the sample ships 15 volumes.
const ARCHIVE_BUDGET: usize = 64;

/// Positioned reader over one file for the shared index probe. `SourceFile`
/// already handles a local or network path; this only adds the seek the
/// `AssetReader` contract needs.
struct Reader(Mutex<crate::source_path::SourceFile>);

impl AssetReader for Reader {
    fn len(&self) -> crysirror_core::Result<u64> {
        self.0
            .lock()
            .map_err(|_| crysirror_core::Error::Invalid("Bishop reader lock"))?
            .metadata()
            .map(|meta| meta.len())
            .map_err(|error| crysirror_core::Error::Io(error.to_string()))
    }

    fn read_at(&self, at: u64, out: &mut [u8]) -> crysirror_core::Result<usize> {
        let mut file = self
            .0
            .lock()
            .map_err(|_| crysirror_core::Error::Invalid("Bishop reader lock"))?;
        file.seek(SeekFrom::Start(at))
            .and_then(|_| file.read(out))
            .map_err(|error| crysirror_core::Error::Io(error.to_string()))
    }
}

pub(super) fn detect(dir: &SourcePath, names: &[String], name: &str) -> Result<Option<Plan>> {
    if let Some(plan) = detect_nested(dir, names, name)? {
        return Ok(Some(plan));
    }
    detect_flat(dir, names, name)
}

fn detect_nested(dir: &SourcePath, names: &[String], name: &str) -> Result<Option<Plan>> {
    if find(names, crysirror_bishop::bootstrap::BISHOP_SIGNATURES[0]).is_none() {
        return Ok(None);
    }
    let data = dir.join("data");
    if !data.is_dir() {
        return Ok(None);
    }
    let data_names = listing(&data)?;
    let mut archives: Vec<&String> = with_ext(&data_names, "bsa").collect();
    if archives.is_empty() {
        return Ok(None);
    }
    archives.sort_by_key(|file| file.to_ascii_lowercase());
    ensure!(
        archives.len() <= ARCHIVE_BUDGET,
        "Bishop archive probe budget"
    );

    let root = dir.canonicalize()?;
    // The boot volume, when there is one, has to be a real `BSArc` index with
    // the boot script in it. Programs from 2014 to 2020 have no Lua and ship
    // none; the scenario container below identifies those installs.
    if let Some(boot) = find(&data_names, "embed.bsa") {
        let boot_path = data.join(boot).canonicalize()?;
        ensure!(
            boot_path.starts_with(&root),
            "Bishop boot volume escapes the game root"
        );
        let cancel = Cancellation::default();
        let source: Arc<dyn AssetReader> = Arc::new(Reader(Mutex::new(
            crate::source_path::SourceFile::open(boot_path)?,
        )));
        let Some(probe) = crysirror_bishop::bootstrap::probe_archive(ClientId(1), source, &cancel)?
        else {
            return Ok(None);
        };
        ensure!(
            probe.has_boot_lua,
            "Bishop boot volume `data/{boot}` carries {} entries and no boot.lua",
            probe.entries
        );
    }

    // `data/bsxx.dat` is the scenario container; its header is the container
    // profile, and any other version is a different engine build.
    let Some(pack) = find(&data_names, "bsxx.dat") else {
        return Ok(None);
    };
    let pack_path = data.join(pack).canonicalize()?;
    ensure!(
        pack_path.starts_with(&root),
        "Bishop script pack escapes the game root"
    );
    let mut prefix = Vec::new();
    crate::source_path::SourceFile::open(pack_path)?
        .take(crysirror_bishop::bootstrap::SCRIPT_SIGNATURE.len() as u64)
        .read_to_end(&mut prefix)?;
    ensure!(
        crysirror_bishop::bootstrap::has_script_signature(&prefix),
        "Bishop scenario container `data/{pack}` is not BSXScript 3.1 to 3.3"
    );

    // The machine reads the boot volume and the scenario pack; the remaining
    // volumes are declared in native mount order for the graphics and voice
    // mount that is still `Open`.
    let declared: Vec<String> = archives
        .iter()
        .map(|file| format!("data/{file}"))
        .collect();
    let canvas = crysirror_bishop::vm::CANVAS;
    Ok(Some(Plan {
        engine: "Bishop",
        project: project(
            name,
            canvas,
            crysirror_bishop::adapter::ENGINE_ID,
            json!({"archives": declared, "canvas": canvas}),
        ),
        profiles: Default::default(),
        mounts: Vec::new(),
        evidence: Vec::new(),
    }))
}

fn detect_flat(dir: &SourcePath, names: &[String], name: &str) -> Result<Option<Plan>> {
    if find(names, crysirror_bishop::bootstrap::ROOT_CONFIG_FILE).is_none() {
        return Ok(None);
    }
    let Some(pack) = find(names, crysirror_bishop::bootstrap::ROOT_SCRIPT_PACK) else {
        return Ok(None);
    };
    let mut archives: Vec<&String> = with_ext(names, "bsa").collect();
    if archives.is_empty() {
        return Ok(None);
    }
    archives.sort_by_key(|file| file.to_ascii_lowercase());
    ensure!(
        archives.len() <= ARCHIVE_BUDGET,
        "Bishop archive probe budget"
    );

    let root = dir.canonicalize()?;
    let cancel = Cancellation::default();
    if let Some(boot) = find(names, "embed.bsa") {
        let boot_path = dir.join(boot).canonicalize()?;
        ensure!(
            boot_path.starts_with(&root),
            "Bishop boot volume escapes the game root"
        );
        let source: Arc<dyn AssetReader> = Arc::new(Reader(Mutex::new(
            crate::source_path::SourceFile::open(boot_path)?,
        )));
        let Some(probe) = crysirror_bishop::bootstrap::probe_archive(ClientId(1), source, &cancel)?
        else {
            return Ok(None);
        };
        ensure!(
            probe.has_boot_lua,
            "Bishop boot volume `{boot}` carries {} entries and no boot.lua",
            probe.entries
        );
    } else {
        let probe_name = find(names, "define.bsa").unwrap_or(archives[0]);
        let probe_path = dir.join(probe_name).canonicalize()?;
        ensure!(
            probe_path.starts_with(&root),
            "Bishop archive volume escapes the game root"
        );
        let source: Arc<dyn AssetReader> = Arc::new(Reader(Mutex::new(
            crate::source_path::SourceFile::open(probe_path)?,
        )));
        if crysirror_bishop::bootstrap::probe_archive(ClientId(1), source, &cancel)?.is_none() {
            return Ok(None);
        }
    }

    let pack_path = dir.join(pack).canonicalize()?;
    ensure!(
        pack_path.starts_with(&root),
        "Bishop script pack escapes the game root"
    );
    let mut prefix = Vec::new();
    crate::source_path::SourceFile::open(pack_path)?
        .take(crysirror_bishop::bootstrap::SCRIPT_SIGNATURE.len() as u64)
        .read_to_end(&mut prefix)?;
    ensure!(
        crysirror_bishop::bootstrap::has_script_signature(&prefix),
        "Bishop scenario container `{pack}` is not BSXScript 3.1 to 3.3"
    );

    let declared: Vec<String> = archives.iter().map(|file| (*file).clone()).collect();
    let canvas = crysirror_bishop::vm::CANVAS;
    Ok(Some(Plan {
        engine: "Bishop",
        project: project(
            name,
            canvas,
            crysirror_bishop::adapter::ENGINE_ID,
            json!({"archives": declared, "canvas": canvas}),
        ),
        profiles: Default::default(),
        mounts: Vec::new(),
        evidence: Vec::new(),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn minimal_bsa_v2(entry_name: &str, payload: &[u8]) -> Vec<u8> {
        let index_offset = 0x10u32 + payload.len() as u32;
        let mut out = Vec::new();
        out.extend_from_slice(b"BSArc\0\0\0");
        out.extend_from_slice(&2i16.to_le_bytes());
        out.extend_from_slice(&1i16.to_le_bytes());
        out.extend_from_slice(&index_offset.to_le_bytes());
        out.extend_from_slice(payload);
        let mut entry = [0u8; 0x28];
        let name = entry_name.as_bytes();
        entry[..name.len()].copy_from_slice(name);
        entry[0x20..0x24].copy_from_slice(&0x10u32.to_le_bytes());
        entry[0x24..0x28].copy_from_slice(&(payload.len() as u32).to_le_bytes());
        out.extend_from_slice(&entry);
        out
    }

    #[test]
    fn detects_flat_root_bsx31_install() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        std::fs::write(root.join("bsxx.cfg"), "[screen]\nwidth=1024\n").unwrap();
        std::fs::write(root.join("bsxx.dat"), b"BSXScript 3.1\0\0\0").unwrap();
        std::fs::write(root.join("Graphics.bsa"), minimal_bsa_v2("a.bsg", b"bsg")).unwrap();
        std::fs::write(root.join("define.bsa"), minimal_bsa_v2("cfg", b"xml")).unwrap();

        let source = SourcePath::local(root);
        let names = listing(&source).unwrap();
        let plan = detect(&source, &names, "flat31")
            .unwrap()
            .expect("flat BSXScript 3.1 layout detected");
        assert_eq!(plan.engine, "Bishop");
        assert_eq!(
            plan.project["clients"][0]["config"]["archives"],
            json!(["define.bsa", "Graphics.bsa"])
        );
    }

    #[test]
    fn ignores_flat_root_when_archive_is_not_bsa() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        std::fs::write(root.join("bsxx.cfg"), "[screen]\n").unwrap();
        std::fs::write(root.join("bsxx.dat"), b"BSXScript 3.1\0\0\0").unwrap();
        std::fs::write(root.join("define.bsa"), b"NOT_A_BSA_ARCHIVE").unwrap();

        let source = SourcePath::local(root);
        let names = listing(&source).unwrap();
        assert!(detect(&source, &names, "notbsa").unwrap().is_none());
    }
}
