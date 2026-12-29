// SPDX-License-Identifier: MPL-2.0
//! Host-only incremental cache for the x64 guest. Cranelift keys the IR,
//! ISA and compiler settings. Store relocatable stencils, never executable
//! mappings or a snapshot of the guest address space.
use cranelift_jit::CacheKvStore;
use ring::{digest, hmac};
use std::{
    borrow::Cow,
    collections::HashMap,
    fs::{self, DirBuilder, File, OpenOptions},
    io::{self, BufWriter, Write},
    os::unix::fs::{DirBuilderExt, FileExt, MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
    sync::atomic::{AtomicUsize, Ordering::Relaxed},
};

// One append-only pack per GameAssembly image, not a file per guest block.
// Bound both the disk use and the untrusted lengths used to build the index.
const RECORD_MAX: usize = 1 << 20;
const PACK_MAX: u64 = 256 << 20;
const ENTRY_MAX: usize = 512 * 1024;
const HEADER: usize = 4 + 32 + 4; // packed length, tag, key count

fn root() -> Option<PathBuf> {
    let path = match std::env::var_os("CRYSIRROR_GUEST_CACHE") {
        Some(v) if v == "0" => return None,
        Some(v) if v != "1" => PathBuf::from(v),
        _ => {
            #[cfg(target_os = "macos")]
            let base = std::env::home_dir()?.join("Library/Caches");
            #[cfg(target_os = "linux")]
            let base = std::env::var_os("XDG_CACHE_HOME")
                .map(PathBuf::from)
                .or_else(|| Some(std::env::home_dir()?.join(".cache")))?;
            base.join("CrySirror/guest-x64-v4")
        }
    };
    path.is_absolute().then_some(path)
}

fn private(m: &fs::Metadata) -> io::Result<()> {
    // SAFETY: geteuid has no preconditions.
    if m.uid() != unsafe { libc::geteuid() }
        || m.mode() & 0o077 != 0
        || !(m.is_dir() || m.is_file() && m.nlink() == 1)
    {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    Ok(())
}

fn options() -> OpenOptions {
    let mut opts = OpenOptions::new();
    opts.read(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    opts
}

fn secret(root: &Path) -> io::Result<[u8; 32]> {
    let path = root.join("local.key");
    let mut bytes = [0; 32];
    match options().write(true).create_new(true).open(&path) {
        Ok(mut f) => {
            getrandom::fill(&mut bytes).map_err(|_| io::Error::other("guest cache key"))?;
            f.write_all(&bytes)?;
        }
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
            let f = options().open(path)?;
            let m = f.metadata()?;
            private(&m)?;
            if m.len() != 32 {
                return Err(io::ErrorKind::InvalidData.into());
            }
            f.read_exact_at(&mut bytes, 0)?;
        }
        Err(e) => return Err(e),
    }
    Ok(bytes)
}

// v4 packs contain independently authenticated groups. Read the small key
// tables at open, then verify an entire group before decoding any stencils.
// Layout: packed length, HMAC(count || keys || packed), count, keys,
// LZ4(size-prefixed sequence of [length, stencil] pairs).
const BATCH_BYTES: usize = 64 << 10;
const BATCH_COUNT: usize = 128;
const PACKED_MAX: usize = 4 + lz4_flex::block::get_maximum_output_size(RECORD_MAX + 4);
const RECENT: usize = 8;
type Key = [u8; 32];

#[derive(Default)]
struct Batch {
    keys: Vec<Key>,
    raw: Vec<u8>,
}

impl Batch {
    fn push(&mut self, key: Key, value: &[u8]) {
        self.keys.push(key);
        self.raw
            .extend_from_slice(&(value.len() as u32).to_le_bytes());
        self.raw.extend_from_slice(value);
    }

    fn append(&self, f: &mut impl Write, mac: &hmac::Key, size: &mut u64) -> io::Result<bool> {
        let packed = lz4_flex::block::compress_prepend_size(&self.raw);
        let keys = self.keys.as_flattened();
        let end = *size + (HEADER + keys.len() + packed.len()) as u64;
        if end > PACK_MAX {
            return Ok(false);
        }
        let count = (self.keys.len() as u32).to_le_bytes();
        let mut ctx = hmac::Context::with_key(mac);
        ctx.update(&count);
        ctx.update(keys);
        ctx.update(&packed);
        f.write_all(&(packed.len() as u32).to_le_bytes())?;
        f.write_all(ctx.sign().as_ref())?;
        f.write_all(&count)?;
        f.write_all(keys)?;
        f.write_all(&packed)?;
        *size = end;
        Ok(true)
    }
}

// Only the disk worker owns the append cursor. Guest callbacks and code
// publication stay on the VM thread. Bound queued data even on slow disks.
struct Writer {
    tx: std::sync::mpsc::SyncSender<Batch>,
    task: std::thread::JoinHandle<io::Result<(usize, u64)>>,
}

impl Writer {
    fn start(file: &File, mac: hmac::Key, mut size: u64) -> io::Result<Self> {
        let file = file.try_clone()?;
        let (tx, rx) = std::sync::mpsc::sync_channel::<Batch>(4);
        let task = std::thread::Builder::new()
            .name("guest-code-cache".into())
            .spawn(move || {
                let mut out = BufWriter::with_capacity(128 << 10, file);
                let mut written = 0;
                for batch in rx {
                    if !batch.append(&mut out, &mac, &mut size)? {
                        break;
                    }
                    written += batch.keys.len();
                }
                out.flush()?;
                Ok((written, size))
            })?;
        Ok(Self { tx, task })
    }

    fn finish(self) -> Option<(usize, u64)> {
        drop(self.tx);
        self.task.join().ok()?.ok()
    }
}

#[derive(Clone, Copy)]
struct Location {
    pos: u64,
    packed: u32,
    count: u16,
    slot: u16,
}

struct Decoded {
    pos: u64,
    table: Vec<u8>,
    offsets: Vec<std::ops::Range<usize>>,
    raw: Vec<u8>,
}

impl Decoded {
    fn read(file: &File, mac: &hmac::Key, loc: Location) -> Option<Self> {
        let count = usize::from(loc.count);
        let split = HEADER + count * 32;
        let mut block = vec![0; split + loc.packed as usize];
        file.read_exact_at(&mut block, loc.pos).ok()?;
        if block[..4] != loc.packed.to_le_bytes()
            || block[36..40] != (count as u32).to_le_bytes()
            || hmac::verify(mac, &block[36..], &block[4..36]).is_err()
        {
            return None;
        }
        let (length, input) = lz4_flex::block::uncompressed_size(&block[split..]).ok()?;
        let max = if count == 1 {
            RECORD_MAX + 4
        } else {
            BATCH_BYTES
        };
        if !(5..=max).contains(&length) {
            return None;
        }
        let mut raw = vec![0u8; length];
        if lz4_flex::block::decompress_into(input, &mut raw).ok()? != length {
            return None;
        }
        let mut offsets = Vec::with_capacity(count);
        let mut i = 0;
        for _ in 0..count {
            let len = u32::from_le_bytes(raw.get(i..i + 4)?.try_into().ok()?) as usize;
            i += 4;
            if !(1..=RECORD_MAX).contains(&len) || i + len > length {
                return None;
            }
            offsets.push(i..i + len);
            i += len;
        }
        if i != length {
            return None;
        }
        Some(Self {
            pos: loc.pos,
            table: block[HEADER..split].to_vec(),
            offsets,
            raw,
        })
    }

    fn stencil(&self, key: &[u8], loc: Location) -> Option<Vec<u8>> {
        let slot = usize::from(loc.slot);
        if self.table.get(slot * 32..slot * 32 + 32)? != key {
            return None;
        }
        Some(self.raw[self.offsets.get(slot)?.clone()].to_vec())
    }
}

pub(super) struct Store {
    file: File,
    index: HashMap<Key, Location>,
    mac: hmac::Key,
    size: u64,
    hits: AtomicUsize,
    misses: AtomicUsize,
    rejected: AtomicUsize,
    reads: AtomicUsize,
    recent: std::sync::Mutex<std::collections::VecDeque<Decoded>>,
    submitted: usize,
    writable: bool,
    batch: Batch,
    writer: Option<Writer>,
}

impl Store {
    fn open(root: &Path, image: &[u8]) -> io::Result<Self> {
        DirBuilder::new().mode(0o700).recursive(true).create(root)?;
        private(&fs::symlink_metadata(root)?)?;
        let digest = digest::digest(&digest::SHA256, image);
        let name: String = digest.as_ref().iter().map(|b| format!("{b:02x}")).collect();
        let master = hmac::Key::new(hmac::HMAC_SHA256, &secret(root)?);
        let mut context = hmac::Context::with_key(&master);
        context.update(b"CrySirror/guest-x64-v4\0");
        context.update(digest.as_ref());
        let key = context.sign();
        let mac = hmac::Key::new(hmac::HMAC_SHA256, key.as_ref());
        let file = options()
            .append(true)
            .create(true)
            .open(root.join(format!("{name}.v4.pack")))?;
        file.try_lock().map_err(|_| io::ErrorKind::WouldBlock)?;
        let meta = file.metadata()?;
        private(&meta)?;
        let size = meta.len();
        if size > PACK_MAX {
            return Err(io::ErrorKind::InvalidData.into());
        }
        let mut index = HashMap::new();
        let mut pos = 0;
        let mut entries = 0;
        let mut header = [0u8; HEADER];
        let mut keys = [[0; 32]; BATCH_COUNT];
        while pos + HEADER as u64 <= size {
            file.read_exact_at(&mut header, pos)?;
            let packed = u32::from_le_bytes(header[..4].try_into().unwrap());
            let count = u32::from_le_bytes(header[36..].try_into().unwrap()) as usize;
            if !(5..=PACKED_MAX).contains(&(packed as usize))
                || !(1..=BATCH_COUNT).contains(&count)
                || entries + count > ENTRY_MAX
            {
                break;
            }
            let next = pos + (HEADER + count * 32) as u64 + u64::from(packed);
            if next > size {
                break;
            }
            let table = &mut keys[..count];
            file.read_exact_at(table.as_flattened_mut(), pos + HEADER as u64)?;
            for (i, &key) in table.iter().enumerate() {
                index.insert(
                    key,
                    Location {
                        pos,
                        packed,
                        count: count as u16,
                        slot: i as u16,
                    },
                );
            }
            entries += count;
            pos = next;
        }
        // Never truncate a pack or append past an incomplete tail.
        Ok(Self {
            file,
            index,
            mac,
            size,
            hits: 0.into(),
            misses: 0.into(),
            rejected: 0.into(),
            reads: 0.into(),
            recent: Default::default(),
            submitted: entries,
            writable: pos == size && size < PACK_MAX,
            batch: Batch::default(),
            writer: None,
        })
    }

    fn enqueue(&mut self) {
        if self.batch.keys.is_empty() || !self.writable {
            return;
        }
        if self.writer.is_none() {
            self.writer = Writer::start(&self.file, self.mac.clone(), self.size).ok();
        }
        let batch = std::mem::take(&mut self.batch);
        self.writable = self
            .writer
            .as_ref()
            .is_some_and(|w| w.tx.send(batch).is_ok());
    }

    fn read_stencil(&self, key: &[u8], loc: Location) -> Option<Vec<u8>> {
        let mut recent = self.recent.lock().ok()?;
        if let Some(block) = recent.iter().find(|b| b.pos == loc.pos) {
            return block.stencil(key, loc);
        }
        self.reads.fetch_add(1, Relaxed);
        let block = Decoded::read(&self.file, &self.mac, loc)?;
        let result = block.stencil(key, loc)?;
        if recent.len() >= RECENT {
            recent.pop_back();
        }
        recent.push_front(block);
        Some(result)
    }
}

impl CacheKvStore for Store {
    fn get(&self, key: &[u8]) -> Option<Cow<'_, [u8]>> {
        let Some(&loc) = self.index.get(key) else {
            self.misses.fetch_add(1, Relaxed);
            return None;
        };
        let Some(data) = self.read_stencil(key, loc) else {
            self.rejected.fetch_add(1, Relaxed);
            return None;
        };
        self.hits.fetch_add(1, Relaxed);
        Some(Cow::Owned(data))
    }

    fn insert(&mut self, key: &[u8], val: Vec<u8>) {
        let Ok(key) = Key::try_from(key) else {
            return;
        };
        if !self.writable || !(1..=RECORD_MAX).contains(&val.len()) || self.submitted >= ENTRY_MAX {
            return;
        }
        if self.batch.raw.len() + 4 + val.len() > BATCH_BYTES
            || self.batch.keys.len() >= BATCH_COUNT
        {
            self.enqueue();
        }
        if self.writable {
            self.batch.push(key, &val);
            self.submitted += 1;
        }
    }
}

impl Drop for Store {
    fn drop(&mut self) {
        self.enqueue();
        // Keep the file locked until all queued appends are flushed.
        let finish = self
            .writer
            .take()
            .map_or(Some((0, self.size)), Writer::finish);
        if std::env::var_os("CRYSIRROR_GUEST_CACHE_REPORT").is_some() {
            let (written, size) = finish.unwrap_or((0, self.size));
            eprintln!(
                "guest stencils: hits={} misses={} rejected={} written={written} bytes={size} flushed={} group_reads={}",
                self.hits.load(Relaxed),
                self.misses.load(Relaxed),
                self.rejected.load(Relaxed),
                finish.is_some(),
                self.reads.load(Relaxed),
            );
        }
    }
}

pub(super) fn with_image<T>(image: &[u8], build: impl FnOnce() -> T) -> T {
    match root().and_then(|path| Store::open(&path, image).ok()) {
        Some(cache) => cranelift_jit::build_cached_module(Box::new(cache), build),
        None => build(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Files, Machine, Stat};
    use std::os::unix::fs::{PermissionsExt, symlink};
    use std::sync::Arc;

    const KEY: [u8; 32] = [9; 32];

    fn pack(root: &Path) -> PathBuf {
        fs::read_dir(root)
            .unwrap()
            .map(|e| e.unwrap().path())
            .find(|p| p.extension().is_some_and(|e| e == "pack"))
            .unwrap()
    }

    #[test]
    fn grouped_writes_flush_the_tail_and_random_reads_keep_slot_identity() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("store");
        let open = || Store::open(&root, b"example").unwrap();
        let key = |i: u32| {
            let mut key = [0; 32];
            key[..4].copy_from_slice(&i.to_le_bytes());
            key
        };
        let n = (BATCH_COUNT * (RECENT + 5) + 3) as u32;
        let data = |i: u32| vec![(i % 251) as u8; 210 + i as usize % 43];
        {
            let mut cache = open();
            for i in 0..n {
                cache.insert(&key(i), data(i));
            }
            cache.insert(&key(n), vec![19; RECORD_MAX]);
            cache.insert(&key(n + 1), vec![7; RECORD_MAX + 1]);
            cache.insert(&key(n + 2), Vec::new());
            assert!(cache.writer.is_some());
        }
        let cache = open();
        assert!(fs::metadata(pack(&root)).unwrap().len() < n as u64 * 210);
        for i in (0..n).rev() {
            assert_eq!(cache.get(&key(i)).unwrap().as_ref(), data(i));
        }
        assert_eq!(
            cache.reads.load(Relaxed),
            (n as usize).div_ceil(BATCH_COUNT)
        );
        assert_eq!(cache.get(&key(n)).unwrap().as_ref(), vec![19; RECORD_MAX]);
        assert!(cache.get(&key(n + 1)).is_none());
        assert!(cache.get(&key(n + 2)).is_none());
        assert_eq!(cache.get(&key(n - 1)).unwrap().as_ref(), data(n - 1));
        assert_eq!(cache.recent.lock().unwrap().len(), RECENT);
    }

    #[test]
    fn replaced_table_or_tampered_payload_cannot_publish_any_member() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("store");
        let open = || Store::open(&root, b"test").unwrap();
        {
            let mut cache = open();
            cache.insert(&[1; 32], vec![22; 600]);
            cache.insert(&[2; 32], vec![33; 700]);
        }
        let path = pack(&root);
        let mut bytes = fs::read(&path).unwrap();
        bytes[HEADER..HEADER + 32].fill(2);
        bytes[HEADER + 32..HEADER + 64].fill(1);
        fs::write(&path, &bytes).unwrap();
        let cache = open();
        assert!(cache.get(&[1; 32]).is_none() && cache.get(&[2; 32]).is_none());
        assert_eq!(cache.rejected.load(Relaxed), 2);
        drop(cache);
        bytes[HEADER..HEADER + 32].fill(1);
        bytes[HEADER + 32..HEADER + 64].fill(2);
        *bytes.last_mut().unwrap() ^= 1;
        fs::write(path, bytes).unwrap();
        assert!(open().get(&[1; 32]).is_none());
    }

    #[test]
    fn budget_stops_before_writing_a_partial_group() {
        let mut batch = Batch::default();
        batch.push(KEY, &[3; 1024]);
        let mac = hmac::Key::new(hmac::HMAC_SHA256, &[5; 32]);
        let mut bytes = Vec::new();
        let mut size = PACK_MAX - HEADER as u64;
        assert!(!batch.append(&mut bytes, &mac, &mut size).unwrap());
        assert!(bytes.is_empty());
        assert_eq!(size, PACK_MAX - HEADER as u64);
    }

    #[test]
    fn cache_excludes_concurrent_writers_and_other_images() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("private");
        let mut first = Store::open(&root, b"first").unwrap();
        first.insert(&KEY, vec![3; 5]);
        assert!(Store::open(&root, b"first").is_err());
        drop(first);
        let a = pack(&root);
        assert_eq!(
            Store::open(&root, b"first").unwrap().get(&KEY).as_deref(),
            Some(&[3; 5][..])
        );
        let other = tmp.path().join("other");
        fs::rename(&a, &other).unwrap();
        assert!(Store::open(&root, b"other").unwrap().get(&KEY).is_none());
        fs::rename(&other, pack(&root)).unwrap();
        let second = Store::open(&root, b"other").unwrap();
        assert!(second.get(&KEY).is_none());
        assert_eq!(second.rejected.load(Relaxed), 1);
    }

    #[test]
    fn corrupt_records_rebuild_and_interrupted_tails_keep_valid_prefix() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("private");
        let open = || Store::open(&root, b"guest").unwrap();
        open().insert(&KEY, vec![42; 3]);
        let path = pack(&root);
        OpenOptions::new()
            .write(true)
            .open(&path)
            .unwrap()
            .write_all_at(&[0], (HEADER + 32) as u64)
            .unwrap();
        let mut cache = open();
        assert!(cache.get(&KEY).is_none());
        assert_eq!(cache.rejected.load(Relaxed), 1);
        cache.insert(&KEY, vec![8; 7]);
        drop(cache);
        OpenOptions::new()
            .append(true)
            .open(path)
            .unwrap()
            .write_all(&[255; HEADER])
            .unwrap();
        let mut cache = open();
        assert_eq!(cache.get(&KEY).as_deref(), Some(&[8; 7][..]));
        cache.insert(&[8; 32], vec![1; 4]);
        assert!(cache.batch.keys.is_empty() && !cache.writable);
    }

    #[test]
    fn no_shared_directory_links_or_insecure_secret() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("private");
        let open = || Store::open(&root, b"guest");
        drop(open().unwrap());
        let link = tmp.path().join("link");
        symlink(&root, &link).unwrap();
        assert!(Store::open(&link, b"guest").is_err());
        fs::set_permissions(&root, fs::Permissions::from_mode(0o755)).unwrap();
        assert!(open().is_err());
        fs::set_permissions(&root, fs::Permissions::from_mode(0o700)).unwrap();
        let path = root.join("local.key");
        fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
        assert!(open().is_err());
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
        let key = tmp.path().join("moved");
        fs::rename(&path, &key).unwrap();
        symlink(key, path).unwrap();
        assert!(open().is_err());
    }

    struct Empty;
    impl Files for Empty {
        fn read(&self, _: &str) -> Option<Arc<Vec<u8>>> {
            None
        }
        fn stat(&self, _: &str) -> Option<Stat> {
            None
        }
    }

    struct Count(Store, Arc<AtomicUsize>);
    impl CacheKvStore for Count {
        fn get(&self, k: &[u8]) -> Option<Cow<'_, [u8]>> {
            let v = self.0.get(k)?;
            self.1.fetch_add(1, Relaxed);
            Some(v)
        }
        fn insert(&mut self, k: &[u8], v: Vec<u8>) {
            self.0.insert(k, v);
        }
    }

    fn publish_completed_joins(m: &mut Machine) {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(8);
        while m.vm.jit.join_stats().1 != 0 {
            assert!(
                std::time::Instant::now() < deadline,
                "background compiler stalled"
            );
            m.vm.jit.publish_joins().unwrap();
            std::thread::yield_now();
        }
    }

    #[test]
    fn invalidate_during_codegen_never_restores_an_old_entry() {
        let mut m = Machine::new(Box::new(Empty), true).unwrap();
        let at = 0x1_8000_0000;
        m.map(at, 0x1000).unwrap();
        // Two standalone functions returning 1 and 2.
        m.write(at, &[0x31, 0xc0, 0xff, 0xc0, 0xc3, 0xb8, 2, 0, 0, 0, 0xc3])
            .unwrap();
        m.executable(at, 0x1000).unwrap();
        m.start().unwrap();
        assert_eq!(m.call(at, &[]).unwrap(), 1);
        assert_eq!(m.call(at + 5, &[]).unwrap(), 2);
        let blocks = &m.vm.code.blocks;
        let ids: Vec<_> = [at, at + 5]
            .iter()
            .map(|&addr| blocks.iter().position(|b| b.entry == Some(addr)).unwrap())
            .collect();
        let old = m.vm.jit.entry_points[&at] as usize;
        assert!(m.vm.jit.queue_join(blocks, &ids, 2).unwrap());
        assert_eq!(m.vm.jit.join_stats(), (2, 1, 0, 0));
        assert_eq!(m.vm.jit.entry_points[&at] as usize, old);
        m.vm.jit.invalidate(ids[1]);
        publish_completed_joins(&mut m);
        assert_eq!(m.vm.jit.join_stats(), (2, 0, 0, 1));
        assert!(!m.vm.jit.entry_points.contains_key(&(at + 5)));
        assert_eq!(m.vm.jit.entry_points[&at] as usize, old);
        assert_eq!(m.call(at + 5, &[]).unwrap(), 2);
    }

    #[test]
    fn background_code_uses_the_new_machines_memory_and_cache() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("private");
        for value in [17, 88] {
            let hits = Arc::new(AtomicUsize::new(0));
            let cache = Count(Store::open(&root, b"background").unwrap(), hits.clone());
            let mut m = cranelift_jit::build_cached_module(Box::new(cache), || {
                Machine::new(Box::new(Empty), true)
            })
            .unwrap();
            let at = 0x1_8000_0000;
            m.map(at, 0x1000).unwrap();
            // First function reads [rcx], second writes edx there and returns it.
            m.write(at, &[0x8b, 1, 0xc3, 0x89, 0x11, 0x89, 0xd0, 0xc3])
                .unwrap();
            m.executable(at, 0x1000).unwrap();
            m.start().unwrap();
            let cell = m.alloc(16).unwrap();
            assert_eq!(m.call(at + 3, &[cell, value]).unwrap(), value);
            assert_eq!(m.call(at, &[cell]).unwrap(), value);
            let blocks = &m.vm.code.blocks;
            let ids: Vec<_> = [at, at + 3]
                .iter()
                .map(|&addr| blocks.iter().position(|b| b.entry == Some(addr)).unwrap())
                .collect();
            let before = hits.load(Relaxed);
            assert!(m.vm.jit.queue_join(blocks, &ids, 2).unwrap());
            publish_completed_joins(&mut m);
            assert_eq!(m.vm.jit.join_stats(), (2, 0, 1, 0));
            assert_eq!(hits.load(Relaxed) - before, usize::from(value == 88));
            assert_eq!(m.call(at, &[cell]).unwrap(), value);
            assert_eq!(m.call(at + 3, &[cell, value + 1]).unwrap(), value + 1);
            assert_eq!(m.r32(cell).unwrap() as u64, value + 1);
            assert_eq!(m.call(at, &[cell]).unwrap(), value + 1);
        }
    }

    #[test]
    fn long_call_respects_an_external_instruction_limit() {
        let mut m = Machine::new(Box::new(Empty), true).unwrap();
        let at = 0x1_8000_0000;
        m.map(at, 0x1000).unwrap();
        // xor eax,eax / inc eax / jmp back to inc
        m.write(at, &[0x31, 0xc0, 0xff, 0xc0, 0xeb, 0xfc]).unwrap();
        m.executable(at, 0x1000).unwrap();
        m.start().unwrap();
        let frame = m.begin_call(at, &[]).unwrap();
        let limit = (4 << 20) + 37;
        m.vm.icount_limit = limit;
        assert!(matches!(
            m.hot_loops.run(&mut m.vm),
            icicle_vm::VmExit::InstructionLimit
        ));
        assert_eq!(m.vm.cpu.icount(), limit);
        assert_eq!(m.vm.icount_limit, limit);
        assert_eq!(m.reg(0), (limit - 1) / 2);
        m.end_call(frame);
    }

    #[test]
    fn sampled_loop_joins_only_the_cycle_and_invalidates_all_its_entries() {
        let mut m = Machine::new(Box::new(Empty), true).unwrap();
        m.vm.jit.sample_dispatches(true);
        let at = 0x1_8000_0000;
        m.map(at, 0x1000).unwrap();
        // xor eax,eax; jmp A; A: add eax,ecx; jmp B; B: dec ecx; jne A; ret
        m.write(
            at,
            &[
                0x31, 0xc0, 0xeb, 1, 0x90, 0x01, 0xc8, 0xeb, 1, 0x90, 0xff, 0xc9, 0x75, 0xf7, 0xc3,
            ],
        )
        .unwrap();
        m.executable(at, 0x1000).unwrap();
        m.start().unwrap();
        let n = 900_000u64;
        assert_eq!(m.call(at, &[n]).unwrap(), n * (n + 1) / 2 & 0xffff_ffff);
        assert_eq!(m.hot_loops.entries(), 2);
        publish_completed_joins(&mut m);
        let before = m.vm.jit.jit_hit;
        assert_eq!(m.call(at, &[10_000]).unwrap(), 50_005_000);
        assert!(m.vm.jit.jit_hit - before < 10);
        // The alternate entry starts with dec ecx, skipping the first addition.
        assert_eq!(m.call(at + 10, &[3]).unwrap(), 3);
        let id =
            m.vm.code
                .blocks
                .iter()
                .position(|b| b.entry == Some(at + 10))
                .unwrap();
        m.vm.jit.invalidate(id);
        assert!(!m.vm.jit.entry_points.contains_key(&(at + 5)));
        assert!(!m.vm.jit.entry_points.contains_key(&(at + 10)));
        assert!(m.vm.jit.entry_points.contains_key(&at));
        assert!(m.vm.jit.entry_points.contains_key(&(at + 14)));
        assert_eq!(m.call(at, &[3]).unwrap(), 6);
    }

    #[test]
    fn a_new_vm_relocates_prior_code_and_recompiles_changed_instructions() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("private");
        let run = |value: u8| {
            let hits = Arc::new(AtomicUsize::new(0));
            let cache = Count(Store::open(&root, b"image").unwrap(), hits.clone());
            let mut m = cranelift_jit::build_cached_module(Box::new(cache), || {
                Machine::new(Box::new(Empty), true)
            })
            .unwrap();
            let at = 0x1_8000_0000;
            m.map(at, 0x1000).unwrap();
            m.write(at, &[0xb8, value, 0, 0, 0, 0xc3]).unwrap();
            m.executable(at, 0x1000).unwrap();
            m.start().unwrap();
            assert_eq!(m.call(at, &[]).unwrap(), u64::from(value));
            drop(m);
            hits.load(Relaxed)
        };
        assert_eq!(run(42), 0);
        assert!(run(42) > 0);
        let before = fs::metadata(pack(&root)).unwrap().len();
        run(43);
        assert!(fs::metadata(pack(&root)).unwrap().len() > before);
        assert!(run(43) > 0);
    }

    #[test]
    fn cached_fault_exits_to_the_current_block_after_a_different_lift_order() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("private");
        let mut ids = Vec::new();
        for extra in [false, true] {
            let hits = Arc::new(AtomicUsize::new(0));
            let cache = Count(Store::open(&root, b"fault").unwrap(), hits.clone());
            let mut m = cranelift_jit::build_cached_module(Box::new(cache), || {
                Machine::new(Box::new(Empty), true)
            })
            .unwrap();
            let at = 0x1_8000_0000;
            m.map(at, 0x1000).unwrap();
            // mov rax,[rcx] from an unmapped guest address, then ret.
            m.write(at, &[0x48, 0x8b, 0x01, 0xc3]).unwrap();
            m.write(at + 64, &[0x31, 0xc0, 0xc3]).unwrap();
            m.executable(at, 0x1000).unwrap();
            m.start().unwrap();
            if extra {
                m.vm.lift(at + 64).unwrap();
            }
            let mut frame = m.begin_call(at, &[0]).unwrap();
            assert!(m.resume_call(&mut frame).is_err());
            assert_eq!(hits.load(Relaxed) > 0, extra);
            let block = m.vm.cpu.block_id;
            assert_eq!(m.vm.code.blocks[block as usize].entry, Some(at));
            ids.push(block);
        }
        assert_ne!(ids[0], ids[1]);
    }

    #[test]
    fn cached_code_reads_live_registers_and_reenters_the_current_host() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("private");
        for (attempt, bias) in [5u64, 29, 13].into_iter().enumerate() {
            let hits = Arc::new(AtomicUsize::new(0));
            let cache = Count(Store::open(&root, b"callback").unwrap(), hits.clone());
            let mut m = cranelift_jit::build_cached_module(Box::new(cache), || {
                Machine::new(Box::new(Empty), true)
            })
            .unwrap();
            let at = 0x1_8000_0000;
            m.map(at, 0x1000).unwrap();
            // Call through the import slot. The callback invokes the guest again,
            // where AX overrides the low half of EAX before a full RAX read.
            m.write(
                at,
                &[
                    0x48, 0x83, 0xec, 0x28, 0xff, 0x15, 6, 0, 0, 0, 0x48, 0x83, 0xc4, 0x28, 0xc3,
                ],
            )
            .unwrap();
            m.write(at + 24, &[0x89, 0xc8, 0x66, 0x89, 0xd0, 0xc3])
                .unwrap();
            m.executable(at, 0x1000).unwrap();
            m.start().unwrap();
            let slot = m.provide(
                "Test::Import",
                Arc::new(move |m| {
                    let args = [m.arg(0)?, m.arg(1)?];
                    Ok(crate::Out::Ret(m.call(at + 24, &args)? + bias))
                }),
            );
            m.w64(at + 16, slot).unwrap();
            let input = 0x1234_0000 + (bias << 16);
            assert_eq!(
                m.call(at, &[input, 0xcafe_0042]).unwrap(),
                input + 0x42 + bias
            );
            assert_eq!(hits.load(Relaxed) > 0, attempt != 0);
        }
    }
}
