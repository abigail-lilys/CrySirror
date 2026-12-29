// SPDX-License-Identifier: MPL-2.0
//! `user32.dll` window and cursor imports of Mono and IL2CPP players
//! (`GameCursor` in EC, AI, AI's studio and KKS). The game window is the
//! CrySirror view: one handle, its client area at the screen origin, no
//! frame. Screen coordinates are top-left pixels of that view; Unity's
//! pointer is bottom-left, so y is flipped against the screen height.
//! Window placement and the title stay owned by the host.
use super::super::{Engine, R, Shared};
use crysirror_dotnet::clr::value::{FieldHandle, ManagedByRef};
use crysirror_dotnet::clr::{Error, Runtime, Value};
use glam::Vec2;

#[cfg(feature = "il2cpp-guest")]
pub(crate) mod guest;

fn mouse_buttons(e: &Engine, flags: i32) -> R<()> {
    let mut input = e.input()?;
    for (bit, button, down) in [
        (MOUSEEVENTF_LEFTDOWN, 0, true), (MOUSEEVENTF_LEFTUP, 0, false),
        (MOUSEEVENTF_RIGHTDOWN, 1, true), (MOUSEEVENTF_RIGHTUP, 1, false),
        (MOUSEEVENTF_MIDDLEDOWN, 2, true), (MOUSEEVENTF_MIDDLEUP, 2, false),
    ] {
        if flags & bit != 0 {
            input.inject_button(button, down);
        }
    }
    Ok(())
}

fn cursor(e: &Engine) -> R<[i32; 2]> {
    let mouse = e.input()?.mouse;
    Ok([mouse.x.round() as i32, (screen(e).1 - mouse.y).round() as i32])
}

fn set_cursor(e: &Engine, x: i32, y: i32) -> R<()> {
    let (_, h) = screen(e);
    e.input()?.warp(Vec2::new(x as f32, h - y as f32));
    Ok(())
}

/// The handle GetForegroundWindow and FindWindow return for the game window.
const WINDOW: isize = 0x0001_0010;
/// The window class of a Windows standalone player.
const CLASS: &str = "UnityWndClass";
const MOUSEEVENTF_LEFTDOWN: i32 = 0x2;
const MOUSEEVENTF_LEFTUP: i32 = 0x4;
const MOUSEEVENTF_RIGHTDOWN: i32 = 0x8;
const MOUSEEVENTF_RIGHTUP: i32 = 0x10;
const MOUSEEVENTF_MIDDLEDOWN: i32 = 0x20;
const MOUSEEVENTF_MIDDLEUP: i32 = 0x40;

fn host(m: impl Into<String>) -> Error {
    Error::Host(m.into())
}

fn bool32(b: bool) -> Option<Value> {
    Some(Value::I32(i32::from(b)))
}

fn is_window(v: &Value) -> bool {
    matches!(v, Value::NativeInt(h) if *h == WINDOW)
}

fn screen(e: &Engine) -> (f32, f32) {
    let s = e.screen.lock().map(|s| *s).unwrap_or([1280, 720]);
    (s[0] as f32, s[1] as f32)
}

/// Write named 32-bit fields of the struct an out/ref argument designates.
fn put_fields(vm: &mut Runtime, out: &Value, values: &[(&str, i32)]) -> R<()> {
    for &(name, value) in values {
        let (r, field) = field_ref(vm, out, name)?;
        vm.write_byref(&ManagedByRef::StructField { parent: Box::new(r), field: field.into() }, Value::I32(value))?;
    }
    Ok(())
}

fn field_ref(vm: &mut Runtime, out: &Value, name: &str) -> R<(ManagedByRef, FieldHandle)> {
    let Value::ByRef(r) = out else { return Err(host("user32 struct argument is not a reference")) };
    let Value::Struct(record) = vm.read_byref(r)? else { return Err(host("user32 argument is not a struct")) };
    let ty = record.ty.clone();
    let asm = vm.assembly(ty.assembly)?;
    let token = asm
        .type_def(ty.token)?
        .fields
        .iter()
        .copied()
        .find(|&t| asm.field(t).is_ok_and(|f| f.name == name && f.flags & 0x10 == 0))
        .ok_or_else(|| host(format!("user32 struct has no field {name}")))?;
    Ok((r.clone(), FieldHandle::new(ty.assembly, token, ty)))
}

fn optional_text(vm: &Runtime, v: &Value) -> R<Option<String>> {
    if v.is_null() { Ok(None) } else { super::super::text(vm, v).map(Some) }
}

pub(crate) fn install(vm: &mut Runtime, engine: &Shared) {
    let mut bind = |symbol: &str, f: fn(&Engine, &mut Runtime, &[Value]) -> R<Option<Value>>| {
        let e = engine.clone();
        // A second registration only happens for a reused domain.
        let _ = vm.bind_native_export("user32", symbol, move |vm, a| f(&e, vm, a));
    };
    bind("GetForegroundWindow", |_, _, _| Ok(Some(Value::NativeInt(WINDOW))));
    bind("FindWindow", |e, vm, a| {
        let class = optional_text(vm, &a[0])?;
        let title = optional_text(vm, &a[1])?;
        let product = e.identity.product.clone();
        let found = class.as_deref().is_none_or(|c| c == CLASS) && title.as_deref().is_none_or(|t| t == product);
        Ok(Some(Value::NativeInt(if found { WINDOW } else { 0 })))
    });
    bind("SetWindowText", |_, _, a| Ok(bool32(is_window(&a[0]))));
    bind("MoveWindow", |_, _, a| Ok(Some(Value::I32(i32::from(is_window(&a[0]))))));
    bind("GetWindowRect", |e, vm, a| {
        if !is_window(&a[0]) {
            return Ok(Some(Value::I32(0)));
        }
        let (w, h) = screen(e);
        put_fields(vm, &a[1], &[("left", 0), ("top", 0), ("right", w as i32), ("bottom", h as i32)])?;
        Ok(Some(Value::I32(1)))
    });
    // The client area starts at the screen origin.
    bind("ClientToScreen", |_, _, a| Ok(bool32(is_window(&a[0]))));
    bind("ScreenToClient", |_, _, a| Ok(bool32(is_window(&a[0]))));
    bind("GetCursorPos", |e, vm, a| {
        let [x, y] = cursor(e)?;
        put_fields(vm, &a[0], &[("X", x), ("Y", y)])?;
        Ok(bool32(true))
    });
    bind("SetCursorPos", |e, _, a| {
        let (x, y) = (a[0].as_i32()?, a[1].as_i32()?);
        set_cursor(e, x, y)?;
        Ok(None)
    });
    bind("mouse_event", |e, _, a| {
        let flags = a[0].as_i32()?;
        mouse_buttons(e, flags)?;
        Ok(None)
    });
}
