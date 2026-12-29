//! One-shot cache injection for VM builders which own their JITModule.
use crate::CacheKvStore;
use std::cell::Cell;

type Store = Box<dyn CacheKvStore + Send + Sync>;
thread_local! {
    static NEXT: Cell<Option<Store>> = const { Cell::new(None) };
}

// Serialize the cache calls only. Workers never hold this lock while
// compiling IR, resolving relocations or publishing executable pages.
#[derive(Clone)]
pub(super) struct SharedStore(std::sync::Arc<std::sync::Mutex<Store>>);

impl CacheKvStore for SharedStore {
    fn get(&self, key: &[u8]) -> Option<std::borrow::Cow<'_, [u8]>> {
        let store = self.0.lock().ok()?;
        Some(std::borrow::Cow::Owned(store.get(key)?.into_owned()))
    }

    fn insert(&mut self, key: &[u8], val: Vec<u8>) {
        if let Ok(mut store) = self.0.lock() {
            store.insert(key, val);
        }
    }
}

pub(super) fn take() -> Option<SharedStore> {
    NEXT.take().map(|s| SharedStore(std::sync::Arc::new(std::sync::Mutex::new(s))))
}

/// Supply trusted Cranelift stencils to just the next module built by this
/// closure on the calling thread. Relocation and publication are unchanged.
/// The caller must authenticate persisted code before returning it on a hit.
pub fn build_cached_module<T>(
    store: Box<dyn CacheKvStore + Send + Sync>,
    build: impl FnOnce() -> T,
) -> T {
    struct Restore(Option<Store>);
    impl Drop for Restore {
        fn drop(&mut self) {
            NEXT.set(self.0.take());
        }
    }
    let _restore = Restore(NEXT.replace(Some(store)));
    build()
}
