//! Read-only census of an installed Bishop directory.
//!
//! The directory is never guessed: `BISHOP_CENSUS_GAME` must name the game root,
//! otherwise this exits non-zero with a message that names the variable. Only
//! files are read — no original executable, packer output or game data is
//! copied, and nothing under the game root is written. Output is `key=value`
//! lines, one per fact.
//!
//! What it measures is the crate's own public surface over the retail copy: the
//! boot volume through `bootstrap::probe_archive`, the `define.bsa` index through
//! the shared format registry, every `.layout` document through
//! `layout::Document`, every frame animation through `layout::Animation`
//! (including the family the crate refuses by name), and one adapter boot step
//! through `adapter::BishopVm` so the start-up stop is recorded, not described.

use anyhow::{Context, Result, bail, ensure};
use crysirror_bishop::adapter::{BishopVm, Config};
use crysirror_bishop::archive::{BsaArchive, BsaFormat, NAMES_LIMIT};
use crysirror_bishop::bootstrap::{has_script_signature, probe_archive};
use crysirror_bishop::layout::{Animation, Document};
use crysirror_bishop::vm::{BOOT_ARCHIVE, CANVAS, SCRIPT_PACK};
use crysirror_core::service::{AssetReader, FileSystem, HostServices, InputFrame, MemoryAssetReader};
use crysirror_core::path::VfsPath;
use crysirror_core::state::{ClientId, Command};
use crysirror_core::vm::VmAdapter;
use crysirror_resource::{Archive, DecodeContext};
use crysirror_tasks::Cancellation;
use std::{
    io::Read,
    path::{Path, PathBuf},
    sync::Arc,
};

const CLIENT: ClientId = ClientId(1);

fn main() -> Result<()> {
    let game = std::env::var_os("BISHOP_CENSUS_GAME").with_context(|| {
        "BISHOP_CENSUS_GAME must name the installed game directory (read-only)"
    })?;
    let game = PathBuf::from(game);
    ensure!(game.is_dir(), "{} is not a directory", game.display());

    let boot = game.join(BOOT_ARCHIVE);
    let source: Arc<dyn AssetReader> = Arc::new(MemoryAssetReader(Arc::from(slurp(&boot)?)));
    let probe = probe_archive(CLIENT, source, &Cancellation::default())?
        .with_context(|| format!("{} is not a Bishop boot volume", boot.display()))?;
    println!("boot_volume_entries={}", probe.entries);
    println!("boot_volume_has_boot_lua={}", probe.has_boot_lua);

    let pack = game.join(SCRIPT_PACK);
    let mut prefix = Vec::new();
    std::fs::File::open(&pack)
        .with_context(|| format!("open {}", pack.display()))?
        .take(16)
        .read_to_end(&mut prefix)?;
    println!("script_pack_signature={}", has_script_signature(&prefix));
    println!("canvas={}x{}", CANVAS[0], CANVAS[1]);

    let volumes = volumes(&game.join("data"))?;
    println!("bsa_volumes={}", volumes.len());

    // `define.bsa` is 101,753 B and `embed.bsa` 1,274 B: the census holds them
    // whole, so it needs no file reader of its own.
    let define = game.join("data").join("define.bsa");
    let bytes = slurp(&define)?;
    let source: Arc<dyn AssetReader> = Arc::new(MemoryAssetReader(Arc::from(bytes.clone())));
    let index = BsaFormat::read_index(source.as_ref(), NAMES_LIMIT)
        .with_context(|| format!("read the index of {}", define.display()))?;
    println!("define_index_version={}", index.version);
    println!("define_entries={}", index.entries.len());

    let source: Arc<dyn AssetReader> = Arc::new(MemoryAssetReader(Arc::from(bytes)));
    let archive = BsaArchive::open(source, &DecodeContext::new(CLIENT))
        .with_context(|| format!("open {}", define.display()))?;

    let (mut layouts, mut buttons, mut playlists, mut frames, mut keyframes) = (0, 0, 0, 0, 0);
    let mut refused = 0;
    for entry in archive.entries() {
        let bytes = archive
            .read(&entry.path)
            .with_context(|| format!("read {}", entry.path))?;
        let Some((first, document)) = classify(&bytes) else {
            continue;
        };
        match first {
            b'{' => {
                let document = Document::parse(document)
                    .with_context(|| format!("parse layout {}", entry.path))?;
                layouts += 1;
                buttons += document.buttons().len();
                if document.base().is_none() {
                    println!("layout_without_base={}", entry.path);
                }
            }
            b'<' => match Animation::parse(document) {
                Ok(animation) => {
                    playlists += 1;
                    frames += animation.frames();
                    animation
                        .clock()
                        .with_context(|| format!("clock {}", entry.path))?;
                }
                Err(error) => {
                    // The sparse keyframe family is refused by name; anything
                    // else is a real parse failure.
                    let text = format!("{error:#}");
                    ensure!(
                        text.contains("layout"),
                        "animation {} does not parse: {text}",
                        entry.path
                    );
                    keyframes += 1;
                    refused += 1;
                }
            },
            _ => {}
        }
    }
    println!("layout_documents={layouts}");
    println!("layout_buttons={buttons}");
    println!("frame_playlists={playlists}");
    println!("frame_playlist_frames={frames}");
    println!("keyframe_documents_refused={keyframes}");
    ensure!(
        refused == keyframes,
        "an animation was refused for a reason other than the keyframe family"
    );

    // One adapter boot step over the same copy. The session is created through
    // the factory's own gate and stepped against a host that serves the two
    // files the machine reads; whatever it stops on is recorded with its name.
    let mut host = Assets {
        files: [
            (BOOT_ARCHIVE.to_owned(), slurp(&game.join(BOOT_ARCHIVE))?),
            (SCRIPT_PACK.to_owned(), slurp(&game.join(SCRIPT_PACK))?),
        ]
        .into_iter()
        .collect(),
    };
    let mut session = BishopVm::new(
        CLIENT,
        Config {
            archives: vec![BOOT_ARCHIVE.to_owned(), SCRIPT_PACK.to_owned()],
            canvas: CANVAS,
        },
    )?;
    match session.step(&mut host, InputFrame::default(), 1024) {
        Ok(yielded) => println!("boot_yield={yielded:?}"),
        Err(error) => println!("boot_stop={}", one_line(&format!("{error:?}"))),
    }
    Ok(())
}

/// A host that serves the two files the machine reads and nothing else.
struct Assets {
    files: std::collections::BTreeMap<String, Vec<u8>>,
}

impl FileSystem for Assets {
    fn read(&mut self, _: ClientId, path: &VfsPath) -> crysirror_core::Result<Vec<u8>> {
        self.files
            .get(path.relative())
            .cloned()
            .ok_or(crysirror_core::Error::NotFound)
    }

    fn write_atomic(&mut self, _: ClientId, _: &VfsPath, _: &[u8]) -> crysirror_core::Result<()> {
        Err(crysirror_core::Error::ReadOnly)
    }
}

impl HostServices for Assets {
    fn submit(&mut self, _: ClientId, _: &[Command]) -> crysirror_core::Result<()> {
        Ok(())
    }

    fn now_ms(&self) -> u64 {
        0
    }
}

/// A one-line form of a failure, so one `key=value` line stays one line.
fn one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The first non-space byte and the document body, for the two text families.
fn classify(bytes: &[u8]) -> Option<(u8, &[u8])> {
    let at = bytes.iter().position(|byte| !byte.is_ascii_whitespace())?;
    let first = bytes[at];
    matches!(first, b'{' | b'<').then(|| (first, &bytes[at..]))
}

/// Reads one whole file under the game root. The census holds at most a few
/// hundred kilobytes, so a full read is the honest shape.
fn slurp(path: &Path) -> Result<Vec<u8>> {
    std::fs::read(path).with_context(|| format!("read {}", path.display()))
}

fn volumes(data: &Path) -> Result<Vec<String>> {
    if !data.is_dir() {
        bail!("{} is not a directory", data.display());
    }
    let mut found = Vec::new();
    for entry in std::fs::read_dir(data).with_context(|| format!("list {}", data.display()))? {
        let entry = entry?;
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.to_ascii_lowercase().ends_with(".bsa") {
            found.push(name);
        }
    }
    found.sort_by_key(|name| name.to_ascii_lowercase());
    Ok(found)
}
