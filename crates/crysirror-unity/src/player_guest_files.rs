// SPDX-License-Identifier: MPL-2.0
//! The native runtime and managed System.IO see the same installed UserData
//! seeds and the same private overrides. Other installation files stay read-only.
use crate::player_paths::host_fs::StorageFs;
use crysirror_core::{
    path::{Mount, VfsPath},
    service::ClientStorage,
};
use crysirror_dotnet::clr::runtime::io::host_fs::HostFileSystem;
use crysirror_guest_x64::{Files, Stat};
use std::{io, sync::Arc};

pub(crate) struct Assets(StorageFs);

impl Assets {
    pub(crate) fn new(storage: Arc<dyn ClientStorage>, data: &str) -> Self {
        Self(StorageFs(
            storage,
            format!("{}.exe", data.strip_suffix("_Data").unwrap_or(data)),
            Default::default(),
        ))
    }
}

fn full(path: &str) -> String {
    format!("C:/game/{path}")
}

impl Files for Assets {
    fn read(&self, path: &str) -> Option<Arc<Vec<u8>>> {
        let (mount, rel) = crate::player_paths::scope_read(&self.0, &full(path)).ok()?;
        let p = VfsPath::new(mount, &rel).ok()?;
        let source = if mount == Mount::Asset {
            self.0.0.open_asset(&p)
        } else {
            self.0.0.open_read(&p)
        }
        .ok()?;
        crysirror_resource::io::read_all_checked(source.as_ref(), 512 << 20, &|| Ok(()))
            .ok()
            .map(Arc::new)
    }
    fn stat(&self, path: &str) -> Option<Stat> {
        let meta = self.0.metadata(&full(path))?;
        Some(if meta.is_dir {
            Stat::Directory
        } else {
            Stat::File(meta.len)
        })
    }
    fn list(&self, path: &str) -> Vec<String> {
        if path.is_empty() {
            return self.0.0.list(Mount::Asset, "").unwrap_or_default();
        }
        self.0
            .list(&full(path))
            .unwrap_or_default()
            .into_iter()
            .map(|(name, _)| name)
            .collect()
    }
    fn modified(&self, path: &str) -> Option<std::time::SystemTime> {
        self.0.metadata(&full(path))?.modified
    }
    fn writable(&self, path: &str) -> bool {
        crate::player_paths::scope(&full(path)).is_ok_and(|(m, _)| m == Mount::Save)
    }
    fn create_dir(&self, path: &str) -> io::Result<()> {
        if !self.writable(path) {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        self.0.create_dir_all(&full(path))
    }
    fn write(&self, path: &str, data: &[u8]) -> io::Result<()> {
        if !self.writable(path) {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        self.0.write(&full(path), data)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crysirror_core::state::ClientId;
    use crysirror_guest_x64::Machine;

    #[test]
    fn guest_file_calls_share_only_the_scoped_overlay() -> anyhow::Result<()> {
        use std::fs;
        let scratch = std::env::temp_dir().join(format!(
            "unity-guest-vfs-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)?
                .as_nanos()
        ));
        let root = scratch.join("game");
        fs::create_dir_all(root.join("UserData"))?;
        fs::write(root.join("UserData/card"), b"original")?;
        fs::write(root.join("level0"), b"level")?;
        let mut vfs = crysirror_runtime::vfs::DiskVfs::new(&root, &scratch.join("state"))?;
        let client = ClientId(1);
        vfs.register(client, "unity", "guest-vfs")?;
        let storage = vfs.storage(client)?;
        let mut m =
            Machine::new(Box::new(Assets::new(storage.clone(), "Test_Data")), true).unwrap();
        m.start().unwrap();
        let buf = m.alloc(64).unwrap();
        let dir = m.new_wstr(r"C:\game\UserData\logs").unwrap();
        let card = m.new_wstr(r"C:\game\UserData\card").unwrap();
        let folder = m.new_wstr("C:/game/UserData").unwrap();
        let create = m.stub("CreateDirectoryW");
        let open = m.stub("CreateFileW");
        let error = m.stub("GetLastError");
        let read = m.stub("ReadFile");
        let write = m.stub("WriteFile");
        let close = m.stub("CloseHandle");
        let seek = m.stub("SetFilePointerEx");
        let eof = m.stub("SetEndOfFile");
        let flush = m.stub("FlushFileBuffers");
        let call = |m: &mut Machine, f, args: &[u64]| m.call(f, args).unwrap();
        let info = m.stub("GetFileInformationByHandleEx");
        assert_eq!(call(&mut m, open, &[folder, 0, 7, 0, 3, 0, 0]), u64::MAX);
        let dir_handle = call(&mut m, open, &[folder, 0, 7, 0, 3, 0x02000000, 0]);
        assert_ne!(dir_handle, u64::MAX);
        m.write(buf, &[0xcd; 64]).unwrap();
        assert_eq!(call(&mut m, info, &[dir_handle, 1, buf, 23]), 0);
        assert_eq!(m.read(buf, 64).unwrap(), [0xcd; 64]);
        assert_eq!(call(&mut m, info, &[dir_handle, 1, buf, 24]), 1);
        assert_eq!(m.read(buf + 21, 1).unwrap(), [1]);
        assert_eq!(m.read(buf + 24, 1).unwrap(), [0xcd]);
        assert_eq!(call(&mut m, info, &[dir_handle, 0, buf, 40]), 1);
        assert_eq!(m.r32(buf + 32).unwrap(), 0x10);
        assert_eq!(m.read(buf + 40, 1).unwrap(), [0xcd]);
        assert_eq!(call(&mut m, close, &[dir_handle]), 1);
        assert_eq!(call(&mut m, create, &[dir, 0]), 1);
        assert_eq!(call(&mut m, create, &[dir, 0]), 0);
        assert_eq!(call(&mut m, error, &[]), 183);
        // System.IO opens children relative to an existing directory handle.
        let query = m.stub("NtQueryDirectoryFile");
        let nt_open = m.stub("NtCreateFile");
        let records = m.alloc(512).unwrap();
        let iosb = records + 448;
        let filter = records + 416;
        let name = m.new_wstr("ca*").unwrap();
        m.w64(filter, (8 << 16) | 6).unwrap();
        m.w64(filter + 8, name).unwrap();
        let h = call(&mut m, open, &[folder, 1, 7, 0, 3, 0x02000000, 0]);
        let args = |len, restart, mask| [h, 0, 0, 0, iosb, records, len, 2, 0, mask, restart];
        assert_eq!(call(&mut m, query, &args(67, 0, filter)), 0xc0000004);
        m.write(records, &[0xcc; 96]).unwrap();
        assert_eq!(call(&mut m, query, &args(72, 0, filter)), 0x80000005);
        assert_eq!(m.r64(iosb + 8).unwrap(), 72);
        assert_eq!(m.read(records + 68, 5).unwrap(), b"c\0a\0\xcc");
        assert_eq!(call(&mut m, query, &args(96, 0, 0)), 0);
        assert_eq!(m.r64(iosb + 8).unwrap(), 76);
        assert_eq!(m.r32(records).unwrap(), 0);
        assert_eq!(m.r64(records + 40).unwrap(), 8);
        assert_eq!(m.r32(records + 60).unwrap(), 8);
        assert_eq!(m.read(records + 68, 8).unwrap(), b"c\0a\0r\0d\0");
        assert_eq!(call(&mut m, query, &args(96, 0, 0)), 0x80000006);
        assert_eq!(call(&mut m, query, &args(96, 1, 0)), 0);
        assert_eq!(m.r64(iosb + 8).unwrap(), 76);
        let log_name = m.new_wstr("logs").unwrap();
        m.w64(filter, (10 << 16) | 8).unwrap();
        m.w64(filter + 8, log_name).unwrap();
        m.write(buf, &[0; 64]).unwrap();
        m.w64(buf, 48).unwrap();
        m.w64(buf + 8, h).unwrap();
        m.w64(buf + 16, filter).unwrap();
        let open_args = [records, 0x100001, buf, iosb, 0, 0, 7, 1, 0x21, 0, 0];
        assert_eq!(call(&mut m, nt_open, &open_args), 0);
        let child = m.r64(records).unwrap();
        let mut unfiltered = args(256, 0, 0);
        unfiltered[0] = child;
        assert_eq!(call(&mut m, query, &unfiltered), 0);
        assert_eq!(m.r64(iosb + 8).unwrap(), 144);
        assert_eq!(m.r32(records).unwrap(), 72);
        assert_eq!(m.r32(records + 56).unwrap(), 0x10);
        assert_eq!(m.r16(records + 68).unwrap(), b'.' as u16);
        assert_eq!(m.r32(records + 72).unwrap(), 0);
        assert_eq!(m.r32(records + 72 + 56).unwrap(), 0x10);
        assert_eq!(m.read(records + 72 + 68, 4).unwrap(), b".\0.\0");
        assert_eq!(call(&mut m, query, &unfiltered), 0x80000006);
        assert_eq!(call(&mut m, close, &[child]), 1);
        let escape = m.new_wstr(r"..\..").unwrap();
        m.w64(filter, (12 << 16) | 10).unwrap();
        m.w64(filter + 8, escape).unwrap();
        assert_eq!(call(&mut m, nt_open, &open_args), 0xc000003a);
        assert_eq!(call(&mut m, close, &[h]), 1);
        assert_eq!(call(&mut m, query, &args(96, 0, 0)), 0xc0000008);
        for (name, code) in [
            (r"C:\game\UserData\missing\d", 3),
            (r"C:\game\..\outside", 3),
            (r"level0", 5),
        ] {
            let p = m.new_wstr(name).unwrap();
            assert_eq!(
                call(&mut m, open, &[p, 0x40000000, 0, 0, 2, 0, 0]),
                u64::MAX
            );
            assert_eq!(call(&mut m, error, &[]), code);
        }
        let h = call(&mut m, open, &[card, 0xc0000000, 1, 0, 3, 0, 0]);
        assert_ne!(h, u64::MAX);
        assert_eq!(
            call(&mut m, open, &[card, 0x40000000, 3, 0, 3, 0, 0]),
            u64::MAX
        );
        assert_eq!(call(&mut m, error, &[]), 32);
        let reader = call(&mut m, open, &[card, 0x80000000, 3, 0, 3, 0, 0]);
        assert_ne!(reader, u64::MAX);
        assert_eq!(call(&mut m, read, &[h, buf, 3, buf + 40, 0]), 1);
        assert_eq!(m.read(buf, 3).unwrap(), b"ori");
        m.write(buf, b"OK").unwrap();
        assert_eq!(call(&mut m, write, &[reader, buf, 2, buf + 40, 0]), 0);
        assert_eq!(m.r32(buf + 40).unwrap(), 0);
        assert_eq!(call(&mut m, write, &[h, buf, 2, buf + 40, 0]), 1);
        assert_eq!(m.r32(buf + 40).unwrap(), 2);
        assert_eq!(call(&mut m, eof, &[h]), 1);
        assert_eq!(call(&mut m, seek, &[h, 7, 0, 0]), 1);
        assert_eq!(call(&mut m, write, &[h, buf, 1, buf + 40, 0]), 1);
        assert_eq!(call(&mut m, flush, &[h]), 1);
        assert_eq!(call(&mut m, read, &[reader, buf, 20, buf + 40, 0]), 1);
        assert_eq!(m.r32(buf + 40).unwrap(), 8);
        assert_eq!(m.read(buf, 8).unwrap(), b"oriOK\0\0O");
        for handle in [h, reader] {
            assert_eq!(call(&mut m, close, &[handle]), 1)
        }
        let log = m.new_wstr(r"UserData\logs\out").unwrap();
        let new = call(&mut m, open, &[log, 0x40000000, 0, 0, 1, 0, 0]);
        assert_ne!(new, u64::MAX);
        assert_eq!(call(&mut m, close, &[new]), 1);
        assert_eq!(
            call(&mut m, open, &[log, 0x40000000, 0, 0, 1, 0, 0]),
            u64::MAX
        );
        assert_eq!(call(&mut m, error, &[]), 80);
        drop(m);
        let reopened = Assets::new(storage, "Test_Data");
        assert_eq!(
            reopened.read("UserData/card").unwrap().as_slice(),
            b"oriOK\0\0O"
        );
        assert_eq!(reopened.list("UserData/logs"), vec!["out"]);
        assert_eq!(fs::read(root.join("UserData/card"))?, b"original");
        assert!(!root.join("UserData/logs").exists());
        assert_eq!(fs::read(root.join("level0"))?, b"level");
        fs::remove_dir_all(scratch)?;
        Ok(())
    }
}
