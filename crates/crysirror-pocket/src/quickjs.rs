// SPDX-License-Identifier: MPL-2.0
//! QuickJS does not verify serialized instructions. Even an envelope from a
//! matching engine is untrusted. Interpret the pinned wasm32 guest with no
//! WASI capabilities and bound each call independently. Never link it natively.
use super::{Host, invoke};
use anyhow::{Context, Result, anyhow, ensure};
use pocket_runtime::{OpArg, OpResult};
use std::io::Read;
use wasmi::{Caller, Config, Engine, Instance, Linker, Module, Store};

pub(super) const ABI: [u8; 32] = [
    0x1e, 0x60, 0x24, 0xf0, 0x84, 0xb7, 0x8a, 0x5c, 0x68, 0xbc, 0x0c, 0x43, 0x5f, 0xbd, 0x01, 0x17,
    0x4b, 0xdd, 0x0f, 0x62, 0xe4, 0x52, 0xfe, 0x74, 0xf7, 0xc9, 0xce, 0x89, 0x39, 0x0e, 0xf5, 0x67,
];

#[derive(Clone, Copy)]
pub(super) enum Program<'a> {
    Source(&'a [u8]),
    Code(&'a [u8]),
}
pub(super) fn select<'a>(
    source: Option<&'a [u8]>,
    code: Option<&'a [u8]>,
    role: &str,
) -> Result<Option<Program<'a>>> {
    let source = source
        .map(|s| s.strip_suffix(&[0]).unwrap_or(s))
        .filter(|s| !s.is_empty());
    if let Some(bytes) = code {
        let env = pocket_package::bytecode::parse(bytes)
            .map_err(|e| anyhow!("Pocket bytecode section {role}: {e:?}"))?;
        if env.engine_abi == ABI {
            ensure!(
                env.bytecode.first() == Some(&25),
                "Pocket {role} expects QuickJS-NG 0.14.0 format 25"
            );
            ensure!(
                env.bytecode.len() <= 4 << 20,
                "Pocket {role} bytecode size limit"
            );
            return Ok(Some(Program::Code(bytes)));
        }
        ensure!(
            source.is_some(),
            "Pocket {role} bytecode-only package has no compatible QuickJS ABI or source fallback"
        );
    }
    if let Some(s) = source {
        ensure!(s.len() <= 4 << 20, "Pocket source size limit");
    }
    Ok(source.map(Program::Source))
}

struct State {
    host: Host,
    output: Vec<u8>,
    remaining: usize,
    frame: u64,
}
pub(super) struct Guest {
    store: Store<State>,
    instance: Instance,
    failed: bool,
}

fn span(offset: u32, len: usize) -> Option<std::ops::Range<usize>> {
    let start = offset as usize;
    Some(start..start.checked_add(len)?)
}
// guest/bridge.c Arg[8]. Validate every guest-provided offset before use,
// including offsets supplied directly by a malformed guest.
fn dispatch(mut ctx: Caller<'_, State>, op: u32, count: u32, ptr: u32, out: u32) -> Option<i32> {
    if count > 8 || !(1..=61).contains(&op) {
        return None;
    }
    let memory = ctx.get_export("memory")?.into_memory()?;
    let (mem, state) = memory.data_and_store_mut(&mut ctx);
    let output = span(out, 8)?;
    if output.end > mem.len() {
        return None;
    }
    let mut values = Vec::with_capacity(count as usize);
    for arg in mem.get(span(ptr, count as usize * 16)?)?.chunks_exact(16) {
        let value = f64::from_le_bytes(arg[..8].try_into().ok()?);
        let kind = u32::from_le_bytes(arg[8..12].try_into().ok()?);
        let len = u32::from_le_bytes(arg[12..].try_into().ok()?) as usize;
        values.push(match kind {
            0 => OpArg::Integer(value as i64),
            1 => OpArg::Real(value),
            2 if len <= 16 << 20 && value == f64::from(value as u32) => {
                OpArg::Bytes(mem.get(span(value as u32, len)?)?)
            }
            _ => return None,
        });
    }
    state.remaining = state.remaining.checked_sub(1)?;
    state.output.clear();
    let (kind, num) = match invoke(&state.host, op as u16, &values).ok()? {
        OpResult::None => return Some(0),
        OpResult::Integer(n) => (1, n as f64),
        OpResult::Real(n) => (1, n),
        OpResult::Bytes(v) => {
            state.output = v;
            (2, state.output.len() as f64)
        }
    };
    mem[output].copy_from_slice(&num.to_le_bytes());
    Some(kind)
}
fn bytes(mut ctx: Caller<'_, State>, ptr: u32, len: u32) -> Option<i32> {
    let memory = ctx.get_export("memory")?.into_memory()?;
    let (mem, state) = memory.data_and_store_mut(&mut ctx);
    if state.output.len() != len as usize {
        return None;
    }
    mem.get_mut(span(ptr, len as usize)?)?
        .copy_from_slice(&state.output);
    state.output.clear();
    Some(1)
}
impl Guest {
    pub(super) fn new(
        host: Host,
        init: &str,
        assets: Option<&[u8]>,
        ui: Program<'_>,
        worker: Option<Program<'_>>,
    ) -> Result<Self> {
        let mut config = Config::default();
        config.consume_fuel(true);
        let engine = Engine::new(&config);
        let mut wasm = Vec::new();
        flate2::read::GzDecoder::new(&include_bytes!("../guest/quickjs.wasm.gz")[..])
            .read_to_end(&mut wasm)?;
        let module = Module::new(&engine, &wasm[..])?;
        let mut linker = Linker::<State>::new(&engine);
        linker.func_wrap(
            "overlay",
            "dispatch",
            |c: Caller<'_, State>, op: u32, n: u32, p: u32, r: u32| {
                dispatch(c, op, n, p, r).unwrap_or(-1)
            },
        )?;
        linker.func_wrap(
            "overlay",
            "bytes",
            |c: Caller<'_, State>, p: u32, n: u32| bytes(c, p, n).unwrap_or(0),
        )?;
        // No host descriptors, filesystem, network, entropy or wall clock.
        let wasi = "wasi_snapshot_preview1";
        linker.func_wrap(wasi, "fd_close", |_: i32| 8i32)?;
        linker.func_wrap(wasi, "fd_fdstat_get", |_: i32, _: i32| 8i32)?;
        linker.func_wrap(wasi, "fd_seek", |_: i32, _: i64, _: i32, _: i32| 8i32)?;
        linker.func_wrap(wasi, "fd_write", |_: i32, _: i32, _: i32, _: i32| 8i32)?;
        linker.func_wrap(
            wasi,
            "clock_time_get",
            |mut c: Caller<'_, State>, _: i32, _: i64, p: u32| {
                let nanos = c.data().frame.saturating_mul(1_000_000_000) / 60;
                let Some(m) = c.get_export("memory").and_then(|e| e.into_memory()) else {
                    return 21i32;
                };
                if m.write(&mut c, p as usize, &nanos.to_le_bytes()).is_ok() {
                    0
                } else {
                    21
                }
            },
        )?;
        let mut store = Store::new(
            &engine,
            State {
                host,
                output: vec![],
                remaining: 65536,
                frame: 0,
            },
        );
        store.set_fuel(150_000_000)?;
        let instance = linker.instantiate(&mut store, &module)?.start(&mut store)?;
        instance
            .get_typed_func::<(), ()>(&store, "_initialize")?
            .call(&mut store, ())?;
        ensure!(
            instance
                .get_typed_func::<(), i32>(&store, "boot")?
                .call(&mut store, ())?
                == 1,
            "QuickJS initialization failed"
        );
        let mut guest = Self {
            store,
            instance,
            failed: false,
        };
        if let Some(data) = assets {
            guest.run(1, data).context("Pocket assets")?;
        }
        if let Some(w) = worker {
            match w {
                Program::Code(data) => guest.run(2, data),
                Program::Source(data) => guest.run(3, data),
            }
            .context("Pocket worker load")?;
        }
        guest
            .run(0, init.as_bytes())
            .context("Pocket UI bindings")?;
        match ui {
            Program::Code(data) => guest.run(4, &data[pocket_package::bytecode::HEADER_SIZE..]),
            Program::Source(data) => guest.run(0, data),
        }
        .context("Pocket UI load")?;
        Ok(guest)
    }
    fn run(&mut self, kind: i32, data: &[u8]) -> Result<()> {
        let store = &mut self.store;
        let len = u32::try_from(data.len())?;
        let ptr = self
            .instance
            .get_typed_func::<u32, u32>(&*store, "reserve")?
            .call(&mut *store, len)?;
        ensure!(ptr != 0, "Pocket guest allocation failed");
        self.instance
            .get_memory(&*store, "memory")
            .context("missing guest memory")?
            .write(&mut *store, ptr as usize, data)?;
        let ok = self
            .instance
            .get_typed_func::<(i32, u32, u32), i32>(&*store, "run")?
            .call(store, (kind, ptr, len))?;
        ensure!(ok == 1, "Pocket QuickJS execution failed");
        Ok(())
    }
    pub(super) fn tick(&mut self, frame: &str) -> Result<()> {
        ensure!(!self.failed, "Pocket guest stopped after previous fault");
        self.failed = true;
        self.store.set_fuel(50_000_000)?;
        self.store.data_mut().remaining = 65536;
        self.store.data_mut().frame += 1;
        self.run(5, frame.as_bytes())?;
        self.failed = false;
        Ok(())
    }
    pub(super) fn host(&self) -> &Host {
        &self.store.data().host
    }
}
