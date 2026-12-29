// SPDX-License-Identifier: MPL-2.0
//! The generation of the engine before `LSCR`: scripts tagged `LF`, as in *ToHeart2* for
//! the PC. Archives, images, animations, layers and the host's side are the same as in the
//! rest of the crate.
//!
//! [`program`] and [`vm`] are the bytecode, [`functions`] is what scripts can call,
//! [`engine`] does it, [`days`] leads from script to script, and [`player`] is the game
//! around it with its own screens.

pub mod bar;
pub mod bends;
pub mod chips;
pub mod days;
pub mod engine;
pub mod functions;
pub mod game;
pub mod map;
pub mod original;
pub mod player;
pub mod program;
pub mod stage;
pub mod stains;
pub mod survey;
pub mod tables;
pub mod text;
pub mod vm;

pub use game::Game;
pub use player::Player;

pub const WIDTH: f32 = 800.0;
pub const HEIGHT: f32 = 600.0;
