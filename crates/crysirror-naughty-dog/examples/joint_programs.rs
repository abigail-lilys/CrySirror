// SPDX-License-Identifier: MPL-2.0
//! Read-only survey of the ICE joint command programs of `JOINT_HIERARCHY`
//! items in an installed Uncharted disc's actor archive:
//!   cargo run --release -p crysirror-naughty-dog --example joint_programs -- GAME_DIR FILTER [--dump]
//! For each actor package whose name contains FILTER, prints the joint
//! count, the animated (clip-driven) count, the program count and a
//! histogram of the command words (`argc << 8 | op` on JH 1.10). `--dump`
//! also prints each command with its 16-bit arguments.
use anyhow::{Context, Result};
use crysirror_core::{service::AssetReader, state::ClientId};
use crysirror_naughty_dog::{mesh::Loaded, package::Directory, title::TITLES};
use crysirror_resource::{DecodeContext, FormatRegistry, read_all};
use std::collections::BTreeMap;
use std::path::Path;

struct File(std::fs::File, u64);
impl AssetReader for File {
    fn len(&self) -> crysirror_core::Result<u64> {
        Ok(self.1)
    }
    fn read_at(&self, offset: u64, out: &mut [u8]) -> crysirror_core::Result<usize> {
        std::os::unix::fs::FileExt::read_at(&self.0, out, offset).map_err(|e| crysirror_core::Error::Io(e.to_string()))
    }
}

fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let root = Path::new(args.first().context("GAME_DIR")?);
    let filter = args.get(1).context("FILTER")?;
    let dump = args.iter().any(|a| a == "--dump");
    let main = root.join("PS3_GAME/USRDIR/build/main");
    let title = TITLES
        .into_iter()
        .find(|t| main.join(t.package_archive()).is_file() && main.join(t.manifest()).is_file())
        .context("no Uncharted level manifest")?;
    let mut registry = FormatRegistry::default();
    crysirror_formats_arc::register(&mut registry)?;
    let mut context = DecodeContext::new(ClientId(1));
    context.limits.max_entry_size = 512 << 20;
    let f = std::fs::File::open(main.join(title.actors))?;
    let len = f.metadata()?.len();
    let file: std::sync::Arc<dyn AssetReader> = std::sync::Arc::new(File(f, len));
    let (_, archive) = registry.open(file, Some("sony/psarc"), &context)?;
    let mut totals: BTreeMap<u16, usize> = BTreeMap::new();
    for entry in archive.entries().iter().filter(|e| e.path.contains(filter.as_str())) {
        let bytes = read_all(archive.open(entry.id, &context)?.as_ref(), 512 << 20)?;
        let reader = crysirror_core::service::MemoryAssetReader(bytes.into());
        if let Some(dir) = std::env::var_os("PAK_OUT") {
            let name = entry.path.rsplit('/').next().unwrap_or("actor.pak");
            std::fs::write(std::path::Path::new(&dir).join(name), read_all(archive.open(entry.id, &context)?.as_ref(), 512 << 20)?)?;
        }
        let Ok(directory) = Directory::read(&reader) else { continue };
        let Some(item) = directory.items.iter().find(|i| i.kind == "JOINT_HIERARCHY") else { continue };
        let p = Loaded::read(&reader, 512 << 20)?;
        let jh = p.ptr(item.payload_offset as usize + 8)?;
        let magic = p.u32(jh)?;
        let count = p.u16(jh + 0xc)?;
        let animated = p.u16(jh + 0x10)?;
        let programs = usize::from(p.u16(jh + 0x16)? >> 8);
        let table = jh + p.u32(jh + 0x4c)? as usize;
        let mut hist: BTreeMap<u16, usize> = BTreeMap::new();
        let mut lines = Vec::new();
        for i in 0..programs {
            let size = p.u32(table + i * 8)? as usize;
            let program = jh + p.u32(table + i * 8 + 4)? as usize;
            let bytes = p.data.get(program..program + size).context("program bytes")?;
            let word = |at: usize| u16::from_be_bytes([bytes[at], bytes[at + 1]]);
            let mut pos = 0;
            while pos + 2 <= size {
                let command = word(pos);
                if command == 0 {
                    break;
                }
                let argc = usize::from(command >> 8);
                if magic != 0x4a48_010a || pos + 2 * (argc + 1) > size {
                    lines.push(format!("  program {i} @{pos}: stop at {command:#06x} (magic {magic:#x})"));
                    break;
                }
                *hist.entry(command).or_default() += 1;
                *totals.entry(command).or_default() += 1;
                if dump {
                    let a: Vec<String> = (0..argc).map(|k| format!("{}", word(pos + 2 + 2 * k))).collect();
                    lines.push(format!("  p{i} @{pos:#x} op {:#04x} argc {argc}: {}", command & 0xff, a.join(" ")));
                }
                pos += 2 * (argc + 1);
            }
        }
        // `JH_OUT=DIR`: the self-relative hierarchy block (big-endian), for the
        // SPU oracle in tools/replay_nd_joint_program.py.
        if let Some(dir) = std::env::var_os("JH_OUT") {
            let size = p.u32(jh + 8)? as usize;
            let block = p.data.get(jh..jh + size).context("hierarchy block")?;
            let name = entry.path.rsplit('/').next().unwrap_or(&entry.path).replace(".pak", ".jh");
            std::fs::write(Path::new(&dir).join(name), block)?;
        }
        if std::env::var_os("JH_HEADER").is_some() {
            let words: Vec<String> = (0..0x60).step_by(4).map(|o| format!("{o:02x}:{:08x}", p.u32(jh + o).unwrap_or(0))).collect();
            println!("  header {}", words.join(" "));
        }
        let h: Vec<String> = hist.iter().map(|(c, n)| format!("{:#06x}×{n}", c)).collect();
        println!("{} magic {magic:#x} joints {count} animated {animated} programs {programs}: {}", entry.path, h.join(" "));
        for l in lines {
            println!("{l}");
        }
    }
    let h: Vec<String> = totals.iter().map(|(c, n)| format!("{:#06x}×{n}", c)).collect();
    println!("TOTAL {}", h.join(" "));
    Ok(())
}
