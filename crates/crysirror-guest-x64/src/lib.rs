// SPDX-License-Identifier: MPL-2.0
//! Runs an x86-64 Windows DLL inside an emulated process. The guest sees
//! its own memory, scheduled threads, the Win32 functions of `win32` and
//! whatever the embedder provides by import name; it never reaches the host.
pub mod il2cpp;
mod machine;
mod spec;
#[cfg(test)]
mod tests;
mod unwind;
mod win32;

pub use machine::{
    CallFrame, Files, Import, Machine, Object, Out, Pause, Res, Stat, Stop, Thread, Wait, bad,
};
