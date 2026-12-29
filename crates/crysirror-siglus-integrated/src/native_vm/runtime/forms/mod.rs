//! Form (numeric command) dispatchers.
//!
//! In the original Siglus engine, a large set of operations are routed through a
//! single global switch ("forms"), and each form may further dispatch on a
//! sub-op ID.
//!
//! This module provides explicit form dispatch aligned to the original engine structure.

// Host budget for dynamic collections that must round-trip through saves.
// Initial Gameexe counts and EXCALL allocation rules are independent.
fn checked_index(index: i64) -> anyhow::Result<usize> {
    anyhow::ensure!(
        (0..crate::native_vm::original_save::MAX_SNAPSHOT_COUNT as i64).contains(&index),
        "invalid Siglus collection index {index}"
    );
    Ok(index as usize)
}

pub mod bgm;
pub mod bgm_table;
pub mod codes;
pub mod counter;
pub mod excall;
pub mod global;
pub mod input;
pub mod int_event;
pub mod int_list;
pub mod joypad;
pub mod key;
pub mod keylist;
pub mod koe_st;
pub mod mouse;
pub mod mov;
pub mod msgbk;
pub mod object_event;
pub mod pcm;
pub mod pcmch;
pub mod pcmevent;
pub mod prop_access;
pub mod screen;
pub mod se;
pub mod stage;
pub mod str_list;
pub mod timewait;

// Runtime forms implemented from the original the original implementation source (IDs are configured externally).
pub mod cgtable;
pub mod database;
pub mod editbox;
pub mod file;
pub mod g00buf;
pub mod mask;
pub mod math;
pub mod steam;

pub mod frame_action;
pub mod frame_action_ch;
pub mod script;
pub mod syscom;
pub mod system;

use anyhow::Result;

use crate::native_vm::runtime::{CommandContext, Value};

pub fn dispatch_form(ctx: &mut CommandContext, form_id: u32, args: &[Value]) -> Result<bool> {
    global::dispatch_global_form(ctx, form_id, args)
}

#[cfg(test)]
mod upstream_properties_tests;
