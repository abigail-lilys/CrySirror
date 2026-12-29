//! Checks an owned copy: which files decode, and how far the script runs when
//! keys are pressed by chance. The report holds numbers and names of commands,
//! never text of the game.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::fmt::Write;
use std::fs::{self, File};
use std::io::{Read, Seek, SeekFrom};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::{Arc, Mutex};

use anyhow::Result;
use crysirror_core::path::{Mount, VfsPath};
use crysirror_core::service::{AssetReader, ClientStorage, StorageMetadata};
use crysirror_core::{Error, Result as CoreResult};

use crate::io::{
    Civil, Codecs, Encoding, GameFiles, Kind, SaveStore, SharedIo, SoundCommand, VoiceState, vk,
};
use crate::services::{Assets, Shared};
use crate::{Engine, Quirk, Running, Stop};

const KINDS: [(Kind, &str); 7] = [
    (Kind::Scenario, "scenario"),
    (Kind::Graphics, "graphics"),
    (Kind::Wave, "wave"),
    (Kind::Midi, "midi"),
    (Kind::Data, "data"),
    (Kind::Resource, "resource"),
    (Kind::Music, "music"),
];
/// Failing entries that are listed by number.
const LISTED: usize = 20;
const STEP_MS: u64 = 16;

/// The game folder, only for reading.
pub struct GameFolder(pub PathBuf);

struct DiskFile(Mutex<File>, u64);

fn failed(error: std::io::Error) -> Error {
    Error::Io(error.to_string())
}

impl AssetReader for DiskFile {
    fn len(&self) -> CoreResult<u64> {
        Ok(self.1)
    }
    fn read_at(&self, offset: u64, output: &mut [u8]) -> CoreResult<usize> {
        let mut file = self.0.lock().unwrap_or_else(|e| e.into_inner());
        file.seek(SeekFrom::Start(offset)).map_err(failed)?;
        file.read(output).map_err(failed)
    }
}

impl ClientStorage for GameFolder {
    fn read(&self, path: &VfsPath) -> CoreResult<Vec<u8>> {
        fs::read(self.0.join(path.relative())).map_err(failed)
    }
    fn open_read(&self, path: &VfsPath) -> CoreResult<Arc<dyn AssetReader>> {
        let file = File::open(self.0.join(path.relative())).map_err(failed)?;
        let size = file.metadata().map_err(failed)?.len();
        Ok(Arc::new(DiskFile(Mutex::new(file), size)))
    }
    fn write_atomic(&self, _: &VfsPath, _: &[u8]) -> CoreResult<()> {
        Err(Error::Unsupported("the game folder is only read"))
    }
    fn remove(&self, _: &VfsPath) -> CoreResult<()> {
        Err(Error::Unsupported("the game folder is only read"))
    }
    fn list(&self, _: Mount, dir: &str) -> CoreResult<Vec<String>> {
        let entries = fs::read_dir(self.0.join(dir)).map_err(failed)?;
        entries
            .map(|e| {
                Ok(e.map_err(failed)?
                    .file_name()
                    .to_string_lossy()
                    .into_owned())
            })
            .collect()
    }
    fn metadata(&self, _: Mount, _: &str) -> CoreResult<Option<StorageMetadata>> {
        Ok(None)
    }
}

/// What an entry is by its first bytes.
fn format(kind: Kind, data: &[u8]) -> Result<String, String> {
    let printable = |b: &[u8]| {
        b.iter()
            .map(|&c| if c.is_ascii_graphic() { c as char } else { '.' })
            .collect::<String>()
    };
    match kind {
        Kind::Scenario => {
            let tag = data.get(..4).unwrap_or(data);
            if tag.first() == Some(&b'S') {
                Ok(printable(tag))
            } else {
                Err(format!("unknown tag {}", printable(tag)))
            }
        }
        Kind::Graphics => {
            let tag = match data {
                [b'Q', b'N', b'T', ..] => "QNT",
                [b'P', b'M', ..] if data.get(6) == Some(&8) => "PMS 8",
                [b'P', b'M', ..] => "PMS 16",
                [b'B', b'M', ..] => "BMP",
                [0xff, 0xd8, ..] => "JPEG",
                _ => "VSP or other",
            };
            Shared.picture(data).map(|_| tag.into())
        }
        Kind::Wave | Kind::Midi | Kind::Music => match data {
            [b'R', b'I', b'F', b'F', ..] => Ok("RIFF".into()),
            [b'O', b'g', b'g', b'S', ..] => Ok("Ogg".into()),
            [b'M', b'T', b'h', b'd', ..] => Ok("MIDI".into()),
            [b'I', b'D', b'3', ..] | [0xff, 0xe0..=0xff, ..] => Ok("MP3".into()),
            _ => Err(format!(
                "unknown tag {}",
                printable(data.get(..4).unwrap_or(data))
            )),
        },
        Kind::Data | Kind::Resource => Ok("data".into()),
    }
}

/// Archives, formats and modules of a game.
pub fn files(assets: &Assets, out: &mut String) -> Result<()> {
    for (kind, name) in KINDS {
        let volumes: String = assets
            .layout
            .volumes
            .iter()
            .filter(|v| v.kind == kind)
            .map(|v| char::from(b'A' + v.number))
            .collect();
        if volumes.is_empty() {
            continue;
        }
        let mut formats: BTreeMap<String, usize> = BTreeMap::new();
        let mut failures = Vec::new();
        let mut total = 0;
        for (no, _) in assets.entries(kind) {
            total += 1;
            match assets
                .read(kind, no)
                .ok_or_else(|| "cannot be read".to_owned())
                .and_then(|d| format(kind, &d))
            {
                Ok(f) => *formats.entry(f).or_default() += 1,
                Err(e) => failures.push((no + 1, e)),
            }
        }
        writeln!(
            out,
            "{name}: volumes {volumes}, {total} entries, {} failed",
            failures.len()
        )?;
        for (f, n) in formats {
            writeln!(out, "  {f}: {n}")?;
        }
        for (no, e) in failures.iter().take(LISTED) {
            writeln!(out, "  entry {no}: {e}")?;
        }
    }
    let l = &assets.layout;
    let present = |b: bool| if b { "present" } else { "absent" };
    writeln!(out, "text encoding, guessed: {:?}", assets.guess_encoding())?;
    writeln!(
        out,
        "track list: {}, loop table: {}",
        present(l.playlist.is_some()),
        present(l.loop_table.is_some())
    )?;
    match assets.symbols().map(|d| crate::declared_modules(&d)) {
        None => writeln!(out, "symbol file: absent")?,
        Some(Err(e)) => writeln!(out, "symbol file: {e}")?,
        Some(Ok(modules)) => {
            writeln!(out, "symbol file: {} modules", modules.len())?;
            for (name, functions, known) in modules {
                let state = if known {
                    "supported"
                } else {
                    "not implemented, calls are skipped"
                };
                writeln!(out, "  {name} ({functions} functions): {state}")?;
            }
        }
    }
    Ok(())
}

/// Saves that are gone when the run ends.
#[derive(Default)]
pub struct Memory(RefCell<BTreeMap<String, Vec<u8>>>);

impl SaveStore for Memory {
    fn load(&self, name: &str) -> Option<Vec<u8>> {
        self.0.borrow().get(name).cloned()
    }
    fn save(&self, name: &str, data: &[u8]) -> bool {
        self.0.borrow_mut().insert(name.into(), data.to_vec());
        true
    }
    fn remove(&self, name: &str) -> bool {
        self.0.borrow_mut().remove(name).is_some()
    }
    fn modified(&self, name: &str) -> Option<Civil> {
        self.0.borrow().contains_key(name).then(noon)
    }
}

fn noon() -> Civil {
    Civil {
        year: 2000,
        month: 1,
        day: 1,
        hour: 12,
        ..Civil::default()
    }
}

struct Chance(u32);

impl Chance {
    fn below(&mut self, n: u32) -> u32 {
        // Marsaglia's xorshift.
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 17;
        self.0 ^= self.0 << 5;
        self.0 % n
    }
}

/// Run a game for `steps` of 16 ms with keys pressed by chance. Sounds end at
/// once and letters are not drawn. Gives how it ended, and the number of
/// pictures that were shown.
pub fn drive(io: &SharedIo, running: &mut Running, seed: u32, steps: usize) -> (Option<Stop>, u64) {
    let mut chance = Chance(seed.max(1));
    let mut held: Option<(usize, u32)> = None;
    let mut frames = 0;
    for _ in 0..steps {
        {
            let mut io = io.borrow_mut();
            io.now_ms += STEP_MS;
            io.civil = Some(noon());
            held = match held {
                Some((key, 0)) => {
                    io.keys.0[key] = false;
                    io.input_changed = true;
                    None
                }
                Some((key, n)) => Some((key, n - 1)),
                None if chance.below(4) == 0 => {
                    let key = match chance.below(20) {
                        0 => vk::MOUSE_RIGHT,
                        1 => vk::UP,
                        2..=4 => vk::DOWN,
                        5..=11 => vk::RETURN,
                        _ => vk::MOUSE_LEFT,
                    };
                    io.pointer = (chance.below(640) as i32, chance.below(480) as i32);
                    io.keys.0[key] = true;
                    io.input_changed = true;
                    Some((key, 3))
                }
                None => None,
            };
            for want in std::mem::take(&mut io.glyph_wants) {
                io.glyphs.insert(want, None);
            }
            for sound in std::mem::take(&mut io.sound) {
                if let SoundCommand::Play(p) = sound {
                    io.voices.insert(p.voice, VoiceState::default());
                }
            }
        }
        let end = running.step();
        let mut io = io.borrow_mut();
        frames += u64::from(io.frame.take().is_some());
        io.log.clear();
        if end.is_some() {
            return (end, frames);
        }
    }
    (None, frames)
}

/// What a run came to.
pub fn summary(
    io: &SharedIo,
    seed: u32,
    pages: usize,
    (end, frames): (Option<Stop>, u64),
    out: &mut String,
) -> Result<()> {
    let io = io.borrow();
    let r = &io.report;
    writeln!(
        out,
        "run {seed}: {} commands, {} of {pages} pages, {frames} pictures shown",
        r.commands,
        r.pages.len()
    )?;
    let place = format!("page {} at {:#x}", io.place.0 + 1, io.place.1);
    match end {
        None => writeln!(out, "  still running, {place}")?,
        Some(Stop::Quit | Stop::Restart) => writeln!(out, "  the script ended the game, {place}")?,
        Some(Stop::Fault(e)) => writeln!(out, "  stopped: {e}, {place}")?,
    }
    for (title, notes) in [
        ("missing command", &r.missing_commands),
        ("missing function", &r.missing_functions),
        ("note", &r.warnings),
    ] {
        for (what, n) in notes {
            writeln!(out, "  {title}: {what} ({n} times)")?;
        }
    }
    Ok(())
}

/// Run the script for `steps` of 16 ms without a window.
pub fn play(
    assets: Rc<Assets>,
    encoding: Option<Encoding>,
    quirk: Quirk,
    seed: u32,
    steps: usize,
    out: &mut String,
) -> Result<()> {
    let io = SharedIo::default();
    io.borrow_mut().desktop = (1920, 1080);
    let options = assets.options(encoding, quirk, seed);
    let symbols: Option<Arc<[u8]>> = assets.symbols();
    let pages = assets.count(Kind::Scenario);
    let engine = Engine::new(
        io.clone(),
        assets,
        Rc::new(Memory::default()),
        Rc::new(Shared),
        symbols.as_deref(),
        options,
    );
    let end = match engine {
        Err(stop) => (Some(stop), 0),
        Ok(engine) => drive(&io, &mut engine.start(), seed, steps),
    };
    summary(&io, seed, pages, end, out)
}
