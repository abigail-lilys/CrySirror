// SPDX-License-Identifier: MPL-2.0
//! SQLite images backed by client-scoped readers and private page overlays.
#![cfg(not(target_arch = "wasm32"))]
#![forbid(unsafe_code)]
use crysirror_core::service::{AssetReader, MemoryAssetReader};
mod pager;
mod sql;
pub use sql::*;
