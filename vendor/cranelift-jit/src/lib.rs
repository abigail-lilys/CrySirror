//! Top-level lib.rs for `cranelift_jit`.
//!
//! There is an [example project](https://github.com/bytecodealliance/cranelift-jit-demo/)
//! which shows how to use some of the features of `cranelift_jit`.

#![deny(missing_docs, unreachable_pub)]
#![expect(unsafe_op_in_unsafe_fn, reason = "crate isn't migrated yet")]

mod backend;
mod compiled_blob;
#[cfg(feature = "incremental-cache")]
mod incremental;
#[cfg(feature = "incremental-cache")]
pub use cranelift_codegen::incremental_cache::CacheKvStore;
#[cfg(feature = "incremental-cache")]
pub use incremental::build_cached_module;
mod memory;

pub use crate::backend::{BackgroundCompiler, JITBuilder, JITModule};
pub use crate::memory::{
    ArenaMemoryProvider, BranchProtection, JITMemoryProvider, SystemMemoryProvider, build_exclusive_module,
};

/// Version number of this crate.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");
