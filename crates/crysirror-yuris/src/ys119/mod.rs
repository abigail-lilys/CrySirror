// SPDX-License-Identifier: MPL-2.0
//! The 2003 YU-RIS generation: YPF version 118 packages of `ysbin/*.dat`
//! with YSTB version 119 scripts, run by a native `sydxmm.exe` engine.
//!
//! The adapter is an original interpreter over CrySirror services: script
//! semantics, waits, text layout and the engine's layer/blend rules are
//! ported from the engine; images, glyph rendering, audio, input and
//! windows are CrySirror's.
mod backlog;
mod expr;
mod extras;
mod gallery;
mod gfx;
mod native;
mod omake;
mod options;
mod program;
mod save;
mod slots;
mod system;
mod tables;
mod text;
mod vm;

use anyhow::{Result, ensure};
use crysirror_core::{
    Error,
    service::{HostServices, InputFrame},
    state::ClientId,
    vm::{VmAdapter, VmYield},
};
use crysirror_runtime::{model::ClientSpec, runtime::VmFactory};
use serde::{Deserialize, Serialize};
use serde_json::json;

pub const YS119_ENGINE_ID: &str = "yuris-ys119";

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Ys119Config {
    pub canvas: [u32; 2],
    pub title: String,
}
impl Ys119Config {
    pub fn validate(&self) -> Result<()> {
        ensure!(self.canvas.iter().all(|v| (64..=2048).contains(v)), "YSTB 119 canvas bounds");
        ensure!(self.title.len() <= 256, "YSTB 119 title length");
        Ok(())
    }
}

/// Project settings from `ysbin/yst.dat` and `ysbin/yscfg.dat`, or None when
/// the index is not of this generation.
pub fn ys119_project(yst: &[u8], yscfg: &[u8]) -> Result<Option<Ys119Config>> {
    if program::project(yst).is_err() {
        return Ok(None);
    }
    let c = program::project_config(yscfg)?;
    let config = Ys119Config { canvas: c.canvas, title: c.title };
    config.validate()?;
    Ok(Some(config))
}

pub(crate) struct Factory;
impl VmFactory for Factory {
    fn create(&self, client: ClientId, spec: &ClientSpec) -> Result<Box<dyn VmAdapter>> {
        ensure!(spec.program.is_empty(), "YSTB 119 scripts are read from the game packages");
        let config: Ys119Config = serde_json::from_value(spec.config.clone())?;
        config.validate()?;
        Ok(Box::new(Runtime { vm: vm::Machine::new(client, config), booted: false }))
    }
}

struct Runtime {
    vm: vm::Machine,
    booted: bool,
}
fn error(e: anyhow::Error) -> Error {
    Error::Io(format!("{e:#}"))
}
impl Runtime {
    fn run(&mut self, host: &mut dyn HostServices, input: InputFrame) -> Result<VmYield> {
        if self.vm.halted {
            return Ok(VmYield::Halted);
        }
        let now = host.now_ms();
        self.vm.observe(input);
        for _ in 0..self.vm.due_ticks(now) {
            if self.vm.native != 0 {
                self.vm.native_tick(host)?;
            }
            self.vm.tick(host, now)?;
            if self.vm.halted {
                break;
            }
        }
        self.vm.publish(host)?;
        Ok(if self.vm.halted { VmYield::Halted } else { VmYield::BudgetExhausted })
    }
}
impl VmAdapter for Runtime {
    fn engine_id(&self) -> &'static str {
        YS119_ENGINE_ID
    }
    fn snapshot_schema(&self) -> u32 {
        1
    }
    fn step(&mut self, host: &mut dyn HostServices, input: InputFrame, _: u32) -> crysirror_core::Result<VmYield> {
        if !self.booted {
            self.vm.boot(host).map_err(error)?;
            self.booted = true;
            return Ok(VmYield::BudgetExhausted);
        }
        let at = self.vm.location();
        self.run(host, input).map_err(|e| error(e.context(format!("at {at}"))))
    }
    fn snapshot(&self) -> crysirror_core::Result<Vec<u8>> {
        Err(Error::Unsupported("YSTB 119 snapshot"))
    }
    fn restore(&mut self, _: &[u8]) -> crysirror_core::Result<()> {
        Err(Error::Unsupported("YSTB 119 restore"))
    }
    fn diagnostics(&self) -> Vec<u8> {
        serde_json::to_vec(&json!({
            "scope":"ys119","at":self.vm.location(),"native":self.vm.native,
            "native_state":self.vm.native_state,"text_layer":self.vm.text_layer,
            "layers":self.vm.grid.layers.len(),"halted":self.vm.halted,"movie":self.vm.movie_status,
        }))
        .unwrap_or_default()
    }
}
