// Copyright (c) 2026 CrySirror contributors.
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. A copy is available at https://mozilla.org/MPL/2.0/.
//! SQLite databases whose file comes from a storage service.
//!
//! Engines open game databases through their own storage layer (archives,
//! patches, search paths) instead of the host filesystem; the Kirikiri
//! `sqlite3_xp3_vfs` registers a read-only `xp3` VFS for this purpose. Here the
//! storage service supplies an image or a random-access capability. Journals
//! remain private to the connection. No host path is exposed to SQLite.
//! A missing storage file gives [`Unopened`], the result an original open
//! reports (`SQLITE_CANTOPEN`, "unable to open database file").
use crysirror_core::service::AssetReader;
use crysirror_sqlite_vfs::{self as sqlite, Connection};

/// `SQLITE_CANTOPEN`.
pub const CANTOPEN: i64 = 14;
/// `SQLITE_MISUSE`: what a statement on an unopened connection returns.
pub const MISUSE: i64 = 21;

/// Bounds of one database connection.
#[derive(Clone, Copy, Debug)]
pub struct Limits {
    /// Largest database image and largest string or blob value, in bytes.
    pub max_bytes: usize,
    /// Largest page count a writable image may grow to.
    pub max_pages: u32,
}
impl Default for Limits {
    fn default() -> Self {
        Self {
            max_bytes: 16 << 20,
            max_pages: 4096,
        }
    }
}

/// An open that found no storage file; scripts observe the SQLite result.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Unopened {
    pub code: i64,
    pub message: String,
}
impl Default for Unopened {
    fn default() -> Self {
        Self {
            code: CANTOPEN,
            message: "unable to open database file".into(),
        }
    }
}

/// Read a whole database image through a capability reader.
pub fn read_image(reader: &dyn AssetReader, limits: Limits) -> anyhow::Result<Vec<u8>> {
    let len = reader.len().map_err(|e| anyhow::anyhow!("{e}"))?;
    anyhow::ensure!(len <= limits.max_bytes as u64, "SQLite database size limit");
    let mut data = vec![0; len as usize];
    let mut at = 0;
    while at < data.len() {
        let n = reader
            .read_at(at as u64, &mut data[at..])
            .map_err(|e| anyhow::anyhow!("{e}"))?;
        anyhow::ensure!(n > 0 && n <= data.len() - at, "short SQLite database read");
        at += n;
    }
    Ok(data)
}

/// Open a database image without a host path. Each connection owns its
/// page cache and journals. Writes are only visible through a snapshot.
pub fn connection(
    image: Option<&[u8]>,
    readonly: bool,
    limits: Limits,
) -> sqlite::Result<Connection> {
    let c = Connection::image(image.unwrap_or_default(), readonly, limits.max_bytes)?;
    c.limit_pages(limits.max_pages)?;
    Ok(c)
}

/// Open an asset without materializing it. Only writable overlays must fit
/// the contiguous snapshot limit.
pub fn paged(
    reader: std::sync::Arc<dyn AssetReader>,
    readonly: bool,
    limits: Limits,
) -> sqlite::Result<Connection> {
    let c = Connection::new(reader, readonly, limits.max_bytes)?;
    c.limit_pages(limits.max_pages)?;
    Ok(c)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crysirror_core::service::MemoryAssetReader;
    use std::sync::Arc;

    fn image() -> Vec<u8> {
        let c = Connection::open_in_memory().unwrap();
        c.execute_batch("create table t(k text, v integer); insert into t values('a', 7);")
            .unwrap();
        c.snapshot().unwrap().to_vec()
    }

    #[test]
    fn paged_database_defers_reads_and_keeps_rollback_private() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        struct Sparse(Vec<u8>, Arc<AtomicUsize>);
        impl AssetReader for Sparse {
            fn len(&self) -> crysirror_core::Result<u64> {
                Ok(32 << 20)
            }
            fn read_at(&self, offset: u64, out: &mut [u8]) -> crysirror_core::Result<usize> {
                self.1.fetch_add(out.len(), Ordering::Relaxed);
                out.fill(0);
                if let Some(src) = self.0.get(offset as usize..) {
                    let n = out.len().min(src.len());
                    out[..n].copy_from_slice(&src[..n]);
                }
                Ok(out.len())
            }
        }
        let count = Arc::new(AtomicUsize::new(0));
        let reader = Arc::new(Sparse(image(), count.clone()));
        let c = paged(reader, true, Limits::default()).unwrap();
        assert_eq!(
            c.query_row("SELECT v FROM t", [], |r| r.get::<_, i64>(0))
                .unwrap(),
            7
        );
        assert!(count.load(Ordering::Relaxed) < 1 << 20);
        assert!(c.execute("DELETE FROM t", []).is_err());
        let reader = Arc::new(MemoryAssetReader(image().into()));
        let c = paged(reader.clone(), false, Limits::default()).unwrap();
        c.execute_batch("BEGIN; DELETE FROM t; ROLLBACK; UPDATE t SET v=8")
            .unwrap();
        assert_eq!(
            c.query_row("SELECT v FROM t", [], |r| r.get::<_, i64>(0))
                .unwrap(),
            8
        );
        assert!(c.execute_batch("ATTACH 'other' AS x").is_err());
        let other = paged(reader, true, Limits::default()).unwrap();
        assert_eq!(
            other
                .query_row("SELECT v FROM t", [], |r| r.get::<_, i64>(0))
                .unwrap(),
            7
        );
    }

    #[test]
    fn storage_image_reads_and_refuses_writes_and_files() {
        let bytes = image();
        let read =
            read_image(&MemoryAssetReader(Arc::from(&bytes[..])), Limits::default()).unwrap();
        let c = connection(Some(&read), true, Limits::default()).unwrap();
        let v: i64 = c
            .query_row("select v from t where k='a'", [], |r| r.get(0))
            .unwrap();
        assert_eq!(v, 7);
        let e = c.execute("delete from t", []).unwrap_err();
        assert_eq!(e.code(), 8);
        assert!(c.execute_batch("attach database 'x.db' as x").is_err());
        let small = Limits {
            max_bytes: bytes.len() - 1,
            ..Limits::default()
        };
        assert!(read_image(&MemoryAssetReader(Arc::from(&bytes[..])), small).is_err());
    }

    #[test]
    fn paging_limits_and_read_only_sorting(){
        let c=connection(None,false,Limits{max_pages:3,max_bytes:1<<20}).unwrap();
        c.execute_batch("CREATE TABLE t(x); INSERT INTO t VALUES (2),(1)").unwrap();
        let bytes=c.snapshot().unwrap();
        let e=c.execute("INSERT INTO t VALUES(zeroblob(65536))",[]).unwrap_err();
        assert_eq!(e.code(),13);
        let ro=connection(Some(&bytes),true,Limits::default()).unwrap();
        assert_eq!(ro.query_row("SELECT x FROM t UNION SELECT 3 ORDER BY 1",[],|r|r.get::<_,i64>(0)).unwrap(),1);
        assert_eq!(ro.execute("DELETE FROM t",[]).unwrap_err().code(),8);
    }

    #[test]
    fn non_database_bytes_report_notadb_at_the_first_statement() {
        let c = connection(Some(&[7u8; 1024]), true, Limits::default()).unwrap();
        let e = c.prepare("select * from sqlite_master").unwrap_err();
        assert_eq!(e.code(), 26);
    }
}
