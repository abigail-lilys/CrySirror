// SPDX-License-Identifier: MPL-2.0
//! The MAGES. engine with `SC3` scripts, which descends from KID's.
//!
//! [`engine`] runs the scripts and the game's own menus and gives, for each frame, a list
//! of things to draw and play. [`host`] turns that into layers, sounds and movies of a
//! host, and [`adapter`] is that host for CrySirror. What belongs to one game is in
//! [`mo6tw`] and, for its menus, in [`ui`]. The crate README lists the instructions and
//! says what is missing and what is unconfirmed.

pub mod adapter;
pub use crysirror_audio::adx;
pub mod animation;
pub mod archive;
pub mod bend;
pub mod bytes;
pub mod config;
pub mod draw;
pub mod engine;
pub mod expression;
pub mod files;
pub mod geometry;
pub mod host;
pub mod input;
mod inst;
pub mod layers;
pub mod mo6tw;
pub mod movie;
pub mod page;
pub mod picture;
pub mod pictures;
pub mod save;
pub mod scene;
pub mod script;
pub mod sound;
pub mod survey;
pub mod text;
pub mod tips;
pub mod ui;
pub mod vars;
pub mod vm;
