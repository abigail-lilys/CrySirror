// SPDX-License-Identifier: MPL-2.0
//! KID's own engine (not MAGES./SC3): formats, scenario bytecode and playback.
//!
//! The PC releases of *Ever17* and *Never7* are covered from archives to a list of
//! things to draw and play; the PS2/PSP releases down to archives, images, sound and
//! script listings. [`host`] runs a game on a host, and [`adapter`] is that host for
//! CrySirror. The crate README says what is missing and what is unconfirmed.

pub mod adapter;
pub mod adx;
pub mod afs;
mod append;
pub mod bip;
pub mod bytes;
pub mod code;
pub mod compose;
pub mod cps;
pub mod effects;
pub mod expr;
pub mod host;
pub mod layers;
pub mod lnd;
pub mod lnk;
pub mod lzss;
pub mod machine;
mod map;
pub mod player;
pub mod profile;
pub mod program;
pub mod prt;
pub mod r11;
pub mod resources;
pub mod scr;
pub mod surface;
pub mod t2p;
pub mod text;
pub mod tiles;
pub mod waf;
