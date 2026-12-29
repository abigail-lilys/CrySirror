// SPDX-License-Identifier: MPL-2.0
//! Leaf's engine with `LSCR` bytecode, as in the PC release of *White Album 2*: formats,
//! scripts and playback.
//!
//! [`resources`] finds and decodes files, [`vm`] runs the bytecode, [`engine`] does what
//! its functions ask for, [`player`] is the game around it. [`host`] runs that on a host,
//! and [`adapter`] is that host for CrySirror. The crate README says what is missing and
//! what is unconfirmed.

pub mod adapter;
pub mod animation;
pub mod archive;
pub mod bend;
pub mod bytes;
pub mod engine;
pub mod files;
pub mod font;
pub mod functions;
pub mod host;
pub mod image;
pub mod layers;
pub mod layout;
pub mod lf;
pub mod lzss;
pub mod player;
pub mod profile;
pub mod program;
pub mod reel;
pub mod resources;
pub mod scene;
pub mod stage;
pub mod survey;
pub mod text;
pub mod vm;
pub mod weather;
