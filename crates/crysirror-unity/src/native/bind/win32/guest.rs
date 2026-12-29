// SPDX-License-Identifier: MPL-2.0
//! Win64 P/Invoke marshalling for the same virtual view used by Mono.
//! No host window handles, OS input injection or desktop access.
use super::{CLASS, Engine, Shared, WINDOW, cursor, mouse_buttons, screen, set_cursor};
use crysirror_guest_x64::{Machine, Out, Res, Stop};
use std::sync::Arc;

fn failure(error: impl std::fmt::Display) -> Stop {
    Stop::Error(format!("user32: {error}"))
}

fn put(m: &mut Machine, addr: u64, values: &[i32]) -> Res<u64> {
    if addr == 0 {
        return Ok(0);
    }
    let bytes: Vec<_> = values.iter().flat_map(|v| v.to_le_bytes()).collect();
    m.write(addr, &bytes)?;
    Ok(1)
}

fn window(m: &mut Machine) -> Res<bool> {
    Ok(m.arg(0)? == WINDOW as u64)
}

fn find(m: &mut Machine, e: &Engine, wide: bool) -> Res<u64> {
    for (i, expected) in [CLASS, e.identity.product.as_str()].into_iter().enumerate() {
        let ptr = m.arg(i)?;
        if ptr == 0 {
            continue;
        }
        if ptr <= 0xffff {
            return Ok(0);
        }
        let text = if wide { m.wstr(ptr)? } else { m.cstr(ptr)? };
        if !text.eq_ignore_ascii_case(expected) {
            return Ok(0);
        }
    }
    Ok(WINDOW as u64)
}

pub(crate) fn install(machine: &mut Machine, engine: &Shared) {
    let mut bind = |name: &'static str, call: fn(&mut Machine, &Engine) -> Res<u64>| {
        let weak = Arc::downgrade(engine);
        machine.provide_user32(
            name,
            Arc::new(move |m| {
                let engine = weak
                    .upgrade()
                    .ok_or_else(|| failure("player was destroyed"))?;
                log::trace!("guest user32!{name}");
                call(m, &engine).map(Out::Ret)
            }),
        );
    };
    bind("GetForegroundWindow", |_, _| Ok(WINDOW as u64));
    bind("FindWindowW", |m, e| find(m, e, true));
    bind("FindWindowA", |m, e| find(m, e, false));
    for name in ["GetWindowRect", "GetClientRect"] {
        bind(name, |m, e| {
            if !window(m)? {
                return Ok(0);
            }
            let dst = m.arg(1)?;
            let (w, h) = screen(e);
            put(m, dst, &[0, 0, w as i32, h as i32])
        });
    }
    for name in ["ScreenToClient", "ClientToScreen"] {
        bind(name, |m, _| {
            // A borderless, origin-aligned view has identical client and screen points.
            let point = m.arg(1)?;
            if !window(m)? || point == 0 {
                return Ok(0);
            }
            let bytes = m.read(point, 8)?;
            m.write(point, &bytes)?;
            Ok(1)
        });
    }
    bind("GetCursorPos", |m, e| {
        let dst = m.arg(0)?;
        put(m, dst, &cursor(e).map_err(failure)?)
    });
    bind("SetCursorPos", |m, e| {
        set_cursor(e, m.arg(0)? as i32, m.arg(1)? as i32).map_err(failure)?;
        Ok(1)
    });
    bind("mouse_event", |m, e| {
        let flags = m.arg(0)? as i32;
        if flags & !0x7e != 0 {
            return Err(failure(format!("unsupported mouse_event flags {flags:#x}")));
        }
        mouse_buttons(e, flags).map_err(failure)?;
        Ok(0)
    });
}
