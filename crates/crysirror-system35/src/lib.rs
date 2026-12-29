//! AliceSoft System 3.5 to 3.9: a resumable scenario interpreter that uses
//! CrySirror's shared archive, image, text, audio and save services.

#[cfg(feature = "runtime")]
pub mod adapter;
mod ain;
mod cg;
mod commands;
mod cursor;
mod dialog;
mod draw;
mod effects;
mod engine;
mod input;
pub mod io;
pub mod layout;
mod map;
mod message;
mod midi;
mod misc;
mod modules;
mod raster;
mod save;
mod script;
#[cfg(feature = "runtime")]
pub mod services;
mod sound;
#[cfg(feature = "runtime")]
pub mod survey;
pub mod text;
mod vars;
mod width;

#[cfg(feature = "runtime")]
pub use adapter::{Config, System35Vm, register};
pub use engine::{Engine, Options, Quirk, R, Running, Step, Stop};
pub use modules::declared as declared_modules;
pub use save::SaveFormat;

/// Name of this engine in project files.
pub const ENGINE_ID: &str = "system35";
