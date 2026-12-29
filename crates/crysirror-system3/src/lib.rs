//! AliceSoft System 1 to 3.0: a resumable scenario interpreter that shares its
//! host side, glyph lines and save store with the System 3.5 engine.

#[cfg(feature = "runtime")]
mod adapter;
mod audio;
mod commands;
mod engine;
mod field;
pub mod music;
pub use crysirror_indexed::alice as pictures;
mod save;
pub mod screen;
pub mod script;
#[cfg(feature = "runtime")]
pub mod services;
#[cfg(feature = "runtime")]
pub mod survey;
pub mod title;
mod titles;
mod window;

#[cfg(feature = "runtime")]
pub use adapter::{Config, System3Vm, register};
pub use engine::{Engine, Files, Options, Words};
pub use titles::is_incomplete;

/// Name of this engine in project files.
pub const ENGINE_ID: &str = "system3";
