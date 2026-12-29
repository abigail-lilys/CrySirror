//! The engines re-export distinct copies of game-network. Implement the
//! nominal traits in the consuming crate, keeping all I/O on the same lease.
#[macro_export]
macro_rules! embedded_directory {
    ($storage:path, $directory:expr) => {{
        use std::sync::Arc;
        use $storage as api;
        struct Assets($crate::Directory);
        struct Reader($crate::File);
        fn error(e: std::io::Error) -> api::Error {
            match e.kind() {
                std::io::ErrorKind::NotFound => api::Error::NotFound,
                _ => api::Error::Io(e.to_string()),
            }
        }
        impl api::service::AssetReader for Reader {
            fn len(&self) -> api::Result<u64> {
                Ok(self.0.len())
            }
            fn read_at(&self, offset: u64, out: &mut [u8]) -> api::Result<usize> {
                self.0.read_at(offset, out).map_err(error)
            }
        }
        impl api::vfs::VfsProvider for Assets {
            fn kind(&self) -> &'static str {
                "client-assets"
            }
            fn read(&self, p: &str) -> api::Result<Vec<u8>> {
                self.0.read(p).map_err(error)
            }
            fn open(&self, p: &str) -> api::Result<Arc<dyn api::service::AssetReader>> {
                Ok(Arc::new(Reader(self.0.open(p).map_err(error)?)))
            }
            fn exists(&self, p: &str) -> bool {
                self.0.metadata(p).is_ok()
            }
            fn list_dir(&self, p: &str) -> api::Result<Vec<String>> {
                self.0.list(p).map_err(error)
            }
        }
        impl api::RemoteStorage for Assets {
            fn origin(&self) -> &str {
                "client-asset://"
            }
            fn metadata(&self, p: &str) -> api::Result<api::Metadata> {
                let m = self.0.metadata(p).map_err(error)?;
                Ok(api::Metadata {
                    directory: m.directory,
                    len: m.len,
                })
            }
        }
        api::Directory::from_provider(Arc::new(Assets($directory)))
    }};
}
