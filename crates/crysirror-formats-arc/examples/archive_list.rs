// SPDX-License-Identifier: MPL-2.0
//! List (and optionally extract) a local archive through the registered
//! format plugins: `archive_list FILE [FORMAT_ID] [--out DIR] [--filter TEXT]`.
//! Without FORMAT_ID the registry probes the file. Prints path, size,
//! stored size and metadata; `--out` writes decoded entries under DIR.
use anyhow::{Context, Result};
use crysirror_core::{service::AssetReader, state::ClientId};
use crysirror_resource::{DecodeContext, FormatRegistry, read_all};
use std::sync::Arc;

struct File(std::fs::File, u64);
impl AssetReader for File {
    fn len(&self) -> crysirror_core::Result<u64> {
        Ok(self.1)
    }
    fn read_at(&self, offset: u64, out: &mut [u8]) -> crysirror_core::Result<usize> {
        #[cfg(unix)]
        return std::os::unix::fs::FileExt::read_at(&self.0, out, offset).map_err(|e| crysirror_core::Error::Io(e.to_string()));
        #[cfg(windows)]
        return std::os::windows::fs::FileExt::seek_read(&self.0, out, offset).map_err(|e| crysirror_core::Error::Io(e.to_string()));
    }
}

fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let path = args.first().context("usage: archive_list FILE [FORMAT_ID] [--out DIR] [--filter TEXT]")?;
    let value = |flag: &str| args.iter().position(|a| a == flag).and_then(|i| args.get(i + 1)).cloned();
    let format = args.get(1).filter(|a| !a.starts_with("--")).cloned();
    let (out, filter) = (value("--out"), value("--filter"));
    let mut registry = FormatRegistry::default();
    crysirror_formats_arc::register(&mut registry)?;
    let mut context = DecodeContext::new(ClientId(1));
    context.limits.max_entry_size = 1 << 30;
    let f = std::fs::File::open(path)?;
    let len = f.metadata()?.len();
    let file: Arc<dyn AssetReader> = Arc::new(File(f, len));
    let (id, archive) = registry.open(file, format.as_deref(), &context)?;
    println!("format {id}: {} entries", archive.entries().len());
    for entry in archive.entries().iter().filter(|e| filter.as_ref().is_none_or(|f| e.path.contains(f.as_str()))) {
        println!("{}\t{}\t{}\t{}", entry.path, entry.size, entry.stored_size, entry.metadata);
        if let Some(dir) = &out {
            let bytes = read_all(archive.open(entry.id, &context)?.as_ref(), 1 << 30).with_context(|| entry.path.clone())?;
            let target = std::path::Path::new(dir).join(&entry.path);
            std::fs::create_dir_all(target.parent().context("entry path")?)?;
            std::fs::write(target, bytes)?;
        }
    }
    Ok(())
}
