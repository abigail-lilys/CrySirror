// SPDX-License-Identifier: MPL-2.0
//! Per-connection SQLite image overlay. The SQL engine only sees in-memory
//! side files and the main file backed by the caller's asset capability.
use crate::AssetReader;
use std::{
    collections::BTreeMap,
    panic::{AssertUnwindSafe, catch_unwind},
    sync::{Arc, Mutex},
};
use turso_core::{
    self as sql, Buffer, Clock, Completion, IO, MemoryIO, MonotonicInstant, OpenFlags,
    WallClockInstant,
    io::{FileId, FileSyncType},
};
type VfsResult<T> = sql::Result<T>;
fn fail() -> sql::LimboError {
    sql::LimboError::InternalError("database image IO".into())
}
const MAIN: &str = ":memory:";
const PAGE: usize = 4096;
struct File {
    reader: Arc<dyn AssetReader>,
    source_len: u64,
    len: u64,

    max_bytes: u64,
    pages: BTreeMap<u64, Box<[u8; PAGE]>>,
}
impl File {
    fn source(&self, mut offset: u64, mut dst: &mut [u8]) -> VfsResult<()> {
        dst.fill(0);
        while offset < self.source_len && !dst.is_empty() {
            let count = (self.source_len - offset).min(dst.len() as u64) as usize;
            let n = catch_unwind(AssertUnwindSafe(|| {
                self.reader.read_at(offset, &mut dst[..count])
            }))
            .ok()
            .and_then(Result::ok)
            .filter(|n| (1..=count).contains(n))
            .ok_or_else(|| fail())?;
            dst = &mut dst[n..];
            offset += n as u64;
        }
        Ok(())
    }
    fn check(&self, end: u64) -> VfsResult<()> {
        if end > self.max_bytes {
            return Err(sql::LimboError::DatabaseFull("private page limit".into()));
        }
        Ok(())
    }
}
impl File {
    fn read(&mut self, buf: &mut [u8], offset: u64) -> VfsResult<usize> {
        let count = self.len.saturating_sub(offset).min(buf.len() as u64) as usize;
        let mut done = 0;
        while done < count {
            let pos = offset + done as u64;
            let at = (pos % PAGE as u64) as usize;
            let n = (PAGE - at).min(count - done);
            let dst = &mut buf[done..done + n];
            match self.pages.get(&(pos - at as u64)) {
                Some(page) => dst.copy_from_slice(&page[at..at + n]),
                None => self.source(pos, dst)?,
            }
            done += n;
        }
        Ok(count)
    }
    fn write(&mut self, buf: &[u8], offset: u64) -> VfsResult<()> {
        let end = offset.checked_add(buf.len() as u64).ok_or_else(|| fail())?;
        self.check(end)?;
        let mut done = 0;
        while done < buf.len() {
            let pos = offset + done as u64;
            let at = (pos % PAGE as u64) as usize;
            let start = pos - at as u64;
            let n = (PAGE - at).min(buf.len() - done);
            if !self.pages.contains_key(&start) {
                let mut page = Box::new([0; PAGE]);
                if n != PAGE {
                    self.source(start, &mut page[..])?;
                }
                self.pages.insert(start, page);
            }
            let page = self.pages.get_mut(&start).ok_or_else(|| fail())?;
            page[at..at + n].copy_from_slice(&buf[done..done + n]);
            done += n;
        }
        self.len = self.len.max(end);
        Ok(())
    }
    fn truncate(&mut self, size: u64) -> VfsResult<()> {
        self.check(size)?;
        self.source_len = self.source_len.min(size);
        drop(self.pages.split_off(&size));
        let tail = (size % PAGE as u64) as usize;
        if tail != 0
            && let Some(p) = self.pages.get_mut(&(size - tail as u64))
        {
            p[tail..].fill(0);
        }
        self.len = size;
        Ok(())
    }
}
struct Image(Mutex<File>);
impl sql::File for Image {
    // Every handle has one private database owner. All other users see
    // only the immutable input until the caller publishes a snapshot.
    fn lock_file(&self, _exclusive: bool) -> VfsResult<()> {
        Ok(())
    }
    fn unlock_file(&self) -> VfsResult<()> {
        Ok(())
    }
    fn pread(&self, pos: u64, c: Completion) -> VfsResult<Completion> {
        let buf = c.as_read().buf().as_mut_slice();
        buf.fill(0);
        let n = self.0.lock().map_err(|_| fail())?.read(buf, pos)?;
        c.complete(n as i32);
        Ok(c)
    }
    fn pwrite(&self, pos: u64, buf: Arc<Buffer>, c: Completion) -> VfsResult<Completion> {
        self.0
            .lock()
            .map_err(|_| fail())?
            .write(buf.as_slice(), pos)?;
        c.complete(buf.len() as i32);
        Ok(c)
    }
    fn sync(&self, c: Completion, _: FileSyncType) -> VfsResult<Completion> {
        c.complete(0);
        Ok(c)
    }
    fn size(&self) -> VfsResult<u64> {
        Ok(self.0.lock().map_err(|_| fail())?.len)
    }
    fn truncate(&self, n: u64, c: Completion) -> VfsResult<Completion> {
        self.0.lock().map_err(|_| fail())?.truncate(n)?;
        c.complete(0);
        Ok(c)
    }
}
struct Storage {
    main: Arc<Image>,
    clock: MemoryIO,
    side: Mutex<BTreeMap<String, Arc<Image>>>,
    journal_limit: u64,
}
impl Clock for Storage {
    fn current_time_monotonic(&self) -> MonotonicInstant {
        self.clock.current_time_monotonic()
    }
    fn current_time_wall_clock(&self) -> WallClockInstant {
        self.clock.current_time_wall_clock()
    }
}
impl IO for Storage {
    fn open_file(
        &self,
        path: &str,
        flags: OpenFlags,
        _direct: bool,
    ) -> VfsResult<Arc<dyn sql::File>> {
        if path == MAIN {
            Ok(self.main.clone())
        } else {
            let mut files = self.side.lock().map_err(|_| fail())?;
            if let Some(file) = files.get(path) {
                return Ok(file.clone());
            }
            if !flags.contains(OpenFlags::Create) {
                return Err(sql::CompletionError::IOError(
                    std::io::ErrorKind::NotFound,
                    "open",
                )
                .into());
            }
            if files.len() >= 8 {
                return Err(fail());
            }
            let image = Arc::new(Image(Mutex::new(File {
                reader: Arc::new(crate::MemoryAssetReader(Arc::from([]))),
                len: 0,
                source_len: 0,
                max_bytes: self.journal_limit,
                pages: BTreeMap::new(),
            })));
            files.insert(path.to_owned(), image.clone());
            Ok(image)
        }
    }
    fn remove_file(&self, path: &str) -> VfsResult<()> {
        if path == MAIN {
            Err(fail())
        } else {
            self.side.lock().map_err(|_| fail())?.remove(path);
            Ok(())
        }
    }
    fn file_id(&self, path: &str) -> VfsResult<FileId> {
        self.clock.file_id(path)
    }
    fn supports_shared_wal_coordination(&self) -> bool {
        false
    }
}
pub(super) struct Handle {
    pub(super) db: Arc<sql::Connection>,
    pub(super) page_cap: u32,
    image: Arc<Image>,
}
impl Handle {
    pub fn snapshot(&self) -> VfsResult<Vec<u8>> {
        self.db.checkpoint(sql::CheckpointMode::Truncate {
            upper_bound_inclusive: None,
        })?;
        let mut file = self.image.0.lock().map_err(|_| fail())?;
        if file.len > file.max_bytes {
            return Err(fail());
        }
        let mut buf = vec![0; file.len as usize];
        file.read(&mut buf, 0)?;
        Ok(buf)
    }
}
pub(super) fn open(
    reader: Arc<dyn AssetReader>,
    readonly: bool,
    max_bytes: u64,
) -> VfsResult<Handle> {
    let len = reader.len().map_err(|_| fail())?;
    if !readonly && len > max_bytes {
        return Err(fail());
    }
    let file = File {
        reader,
        source_len: len,
        len,

        max_bytes: if readonly { len.max(65536) } else { max_bytes },
        pages: BTreeMap::new(),
    };
    let image = Arc::new(Image(Mutex::new(file)));
    let io = Arc::new(Storage {
        main: image.clone(),
        clock: MemoryIO::new(),
        side: Mutex::new(BTreeMap::new()),
        // Allow WAL frames and headers in addition to the image. Read-only
        // assets need room for a private database header even for huge inputs.
        journal_limit: max_bytes.saturating_add(max_bytes / 8).max(8 << 20),
    });
    let db = sql::Database::open_file(io, MAIN)?.connect()?;
    db.execute("PRAGMA temp_store=MEMORY")?;
    let mut page_cap = u32::MAX - 1;
    if readonly {
        db.execute("PRAGMA query_only=1")?
    } else {
        let pages = (max_bytes / u64::from(db.get_page_size().get())).min(u32::MAX as u64 - 1);
        if pages == 0 {
            return Err(fail());
        }
        page_cap = pages as u32;
        db.execute(&format!("PRAGMA max_page_count={pages}"))?;
    }
    Ok(Handle {
        db,
        image,
        page_cap,
    })
}
