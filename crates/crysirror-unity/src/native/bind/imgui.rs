// SPDX-License-Identifier: MPL-2.0
//! IMGUI style objects (`GUIStyle`, `GUIStyleState`): engine-side property
//! bags behind `m_Ptr`. Accessors are enumerated from the shipped
//! IMGUIModule's internal calls, so every getter returns the stored value or
//! the property type's default.
pub(crate) mod draw;
mod event;
mod font;
pub(crate) mod legacy;
mod style;
#[cfg(feature = "il2cpp-guest")]
pub(crate) use style::destroy as destroy_style;
pub(crate) use event::destroy_event;
mod support;
pub(crate) mod state;

pub(crate) use draw::{on_gui, presented};
#[cfg(test)]
pub(crate) use draw::test_hooks;
pub(crate) use style::{restore_style, style_references};

use super::on;
use crate::native::{Engine, R, Shared, host, math::put};
use crysirror_dotnet::clr::{Runtime, TypeHandle, Value, heap::RootedObject};
use std::collections::HashMap;

#[derive(Default)]
pub(crate) struct Bags {
    painters: HashMap<isize, &'static str>,
    values: HashMap<(isize, String), (Value, Option<RootedObject>)>,
    offsets: HashMap<(isize, i32), isize>,
    states: HashMap<(isize, i32), isize>,
    events: HashMap<isize, event::EventData>,
    queued_events: std::collections::VecDeque<event::EventData>,
    next: isize,
    default_font: Option<RootedObject>,
    /// The native current event (Event.Internal_SetNativeEvent).
    current_event: isize,
    /// GUIUtility.BeginGUI, EndGUI and Event.Internal_MakeMasterEventCurrent.
    passes: Option<[crysirror_dotnet::clr::MethodHandle; 3]>,
    default_skin: Option<RootedObject>,
    /// Command-name strings of the 2.x/3.x managed events.
    commands: HashMap<isize, String>,
}

impl Bags {
    fn allocate(&mut self) -> isize {
        self.next += 1;
        0x4000_0000 + self.next
    }
}

impl Engine {
    fn bags(&self) -> R<std::sync::MutexGuard<'_, Bags>> {
        self.bags.try_lock().map_err(|_| host("reentrant IMGUI style lock"))
    }
}

#[cfg(all(test, feature = "il2cpp-guest"))]
pub(crate) fn event_status(e: &Engine, ptr: isize) -> R<(bool, bool)> {
    let b = e.bags()?;
    Ok((b.events.contains_key(&ptr), b.current_event == ptr))
}

fn new_ptr(e: &Engine) -> R<isize> {
    Ok(e.bags()?.allocate())
}

fn ptr(vm: &mut Runtime, this: &Value) -> R<isize> {
    match vm.get_field(this.as_object()?, "m_Ptr")? {
        Value::NativeInt(p) => Ok(p),
        other => Err(host(format!("m_Ptr is {}", other.kind()))),
    }
}

/// Getter/setter bindings for every body-less `get_X`/`set_X` of `ty`.
fn bag(vm: &mut Runtime, e: &Shared, type_name: &'static str) {
    let Ok(ty) = e.managed_type(vm, type_name) else { return };
    let Ok(asm) = vm.assembly(ty.assembly) else { return };
    let Ok(def) = asm.type_def(ty.token) else { return };
    let mut accessors = Vec::new();
    for &t in &def.methods {
        let Ok(m) = asm.method(t) else { continue };
        // 2023.1 and later generate a body around the InternalCall.
        let generated = super::generated_wrappers::applies(&e.unity_version)
            && super::generated_wrappers::injected(asm, &def.methods, m).is_some();
        if (m.body.is_some() && !generated) || !m.signature.has_this {
            continue;
        }
        let name = m.name.clone();
        // 2017 accessors are INTERNAL_get_X / INTERNAL_set_X with a byref.
        let bare = name.strip_prefix("INTERNAL_").unwrap_or(&name);
        let (getter, prop) = if let Some(p) = bare.strip_prefix("get_") {
            (true, p.trim_end_matches("_Injected").to_owned())
        } else if let Some(p) = bare.strip_prefix("set_") {
            (false, p.trim_end_matches("_Injected").to_owned())
        } else {
            continue;
        };
        let ret = if getter && m.signature.params.is_empty() { Some(m.signature.return_type.clone()) } else { m.signature.params.first().cloned() };
        accessors.push((name, prop, getter, m.signature.params.len(), ret));
    }
    let asm_id = ty.assembly;
    for (name, prop, getter, arity, sig) in accessors {
        let label: &'static str = Box::leak(name.into_boxed_str());
        let prop2 = prop.clone();
        let value_type: Option<TypeHandle> = sig.and_then(|s| vm.signature_type(asm_id, &match s {
            crysirror_dotnet::clr::metadata::TypeSig::ByRef(inner) => *inner,
            other => other,
        }, &[], &[]).ok());
        if getter {
            on(vm, e, type_name, &[label], arity, false, move |e, vm, a| {
                let p = ptr(vm, &a[0])?;
                let stored = e.bags()?.values.get(&(p, prop2.clone())).map(|(v, _)| v.clone());
                let v = match (stored, &value_type) {
                    (Some(v), _) => v,
                    // GUIStyle::Internal_Create initializes contentSpacing to one pixel.
                    (None, _) if type_name == "UnityEngine.GUIStyle" && prop2 == "contentSpacing" => Value::F32(1.0),
                    (None, Some(t)) => vm.default_value(t)?,
                    (None, None) => Value::Null,
                };
                if arity == 1 {
                    put(vm, &a[1], v)?;
                    return Ok(None);
                }
                Ok(Some(v))
            });
        } else {
            on(vm, e, type_name, &[label], arity, false, move |e, vm, a| {
                let p = ptr(vm, &a[0])?;
                let v = crate::native::math::deref(vm, &a[1])?;
                let root = match &v {
                    Value::Object(o) => Some(vm.root(*o)?),
                    _ => None,
                };
                e.bags()?.values.insert((p, prop.clone()), (v, root));
                Ok(None)
            });
        }
    }
}

pub(crate) fn install(vm: &mut Runtime, e: &Shared) {
    event::install(vm, e);
    state::install(vm, e);
    const GS: &str = "UnityEngine.GUIStyle";
    bag(vm, e, GS);
    bag(vm, e, "UnityEngine.GUIStyleState");
    on(vm, e, GS, &["Internal_Create"], 1, true, |e, _, _| Ok(Some(Value::NativeInt(new_ptr(e)?))));
    on(vm, e, GS, &["Init"], 0, false, |e, vm, a| {
        let p = new_ptr(e)?;
        vm.set_field(a[0].as_object()?, "m_Ptr", Value::NativeInt(p))?;
        Ok(None)
    });
    style::install(vm, e);
    font::install(vm, e);
    on(vm, e, GS, &["Internal_GetCursorFlashOffset"], 0, true, |_, _, _| Ok(Some(Value::F32(0.0))));
    draw::install(vm, e);
    support::install(vm, e);
    legacy::install(vm, e);
    on(vm, e, "UnityEngine.GUIStyleState", &["Init"], 0, true, |e, _, _| Ok(Some(Value::NativeInt(new_ptr(e)?))));
    on(vm, e, "UnityEngine.GUIStyleState", &["Init"], 0, false, |e, vm, a| {
        let p = new_ptr(e)?;
        vm.set_field(a[0].as_object()?, "m_Ptr", Value::NativeInt(p))?;
        Ok(None)
    });
    on(vm, e, "UnityEngine.GUIStyleState", &["Cleanup"], 0, false, |e, vm, a| {
        let p = ptr(vm, &a[0])?;
        e.bags()?.values.retain(|(owner, _), _| *owner != p);
        Ok(None)
    });
}
