//! elf AI5WIN and AIWIN: a resumable scenario interpreter that shares its host
//! side and glyph lines with the System 3.5 engine.

#[cfg(feature = "runtime")]
mod adapter;
mod ai6;
mod aiwin;
mod anim;
mod audio;
mod backlog;
mod calls;
mod cursor;
mod effects;
pub mod engine;
pub mod files;
pub mod formats;
pub mod games;
pub mod gfx;
pub mod ini;
mod map;
pub mod memory;
mod menu;
mod movie;
mod nanpa;
pub mod profile;
mod save;
pub mod script;
#[cfg(feature = "runtime")]
pub mod services;
#[cfg(feature = "runtime")]
pub mod survey;
mod text;
pub mod title;

#[cfg(feature = "runtime")]
pub use adapter::{Ai5Vm, Config, register};
pub use engine::{Engine, Options};

/// Name of this engine in project files.
pub const ENGINE_ID: &str = "ai5win";
