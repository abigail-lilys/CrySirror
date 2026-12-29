// SPDX-License-Identifier: MPL-2.0
//! 2.1–4.7 kept AnimationEvent's data in a native object behind `m_Data`
//! (later `m_Ptr`); 5.0 moved it into managed fields. A clip copies the
//! event it is given, and an event passed to a callback is only valid
//! during that callback.
use super::*;
use crate::native::math::f32_arg;
use crysirror_dotnet::clr::heap::RootedObject;
use std::sync::{Mutex, MutexGuard, OnceLock};

const EVENT: &str = "UnityEngine.AnimationEvent";

#[derive(Clone, Default)]
pub(super) struct Data {
    pub time: f32,
    pub function: String,
    pub string: String,
    pub float: f32,
    pub int: i32,
    /// Instance ID, or 0.
    pub object: i32,
    pub options: i32,
    pub state: Option<RootedObject>,
}

#[derive(Default)]
struct Store {
    next: isize,
    events: HashMap<isize, Data>,
}

fn store() -> R<MutexGuard<'static, Store>> {
    static STORE: OnceLock<Mutex<Store>> = OnceLock::new();
    STORE.get_or_init(Mutex::default).lock().map_err(|_| host("AnimationEvent store"))
}

pub(super) fn active(e: &crate::native::Engine) -> bool {
    (2..=4).contains(&crate::native::bind::generated_wrappers::release(&e.unity_version))
}

fn pointer(vm: &mut Runtime, this: &Value) -> R<(&'static str, isize)> {
    let object = this.as_object()?;
    for field in ["m_Ptr", "m_Data"] {
        if let Ok(Value::NativeInt(p)) = vm.get_field(object, field) {
            return Ok((field, p));
        }
    }
    Err(host("AnimationEvent without a native pointer"))
}

fn assign(vm: &mut Runtime, this: &Value, data: Data, owned: bool) -> R<isize> {
    let (field, _) = pointer(vm, this)?;
    let id = {
        let mut s = store()?;
        if s.events.len() >= crate::MAX_OBJECTS {
            return Err(host("too many AnimationEvents"));
        }
        s.next += 1;
        let id = s.next;
        s.events.insert(id, data);
        id
    };
    vm.set_field(this.as_object()?, field, Value::NativeInt(id))?;
    vm.set_field(this.as_object()?, "m_OwnsData", Value::I32(i32::from(owned)))?;
    Ok(id)
}

/// Give a new wrapper borrowed data; `release` it after the callback.
pub(super) fn lend(vm: &mut Runtime, this: &Value, data: Data) -> R<isize> {
    assign(vm, this, data, false)
}

pub(super) fn release(id: isize) -> R<()> {
    store()?.events.remove(&id);
    Ok(())
}

pub(super) fn read(vm: &mut Runtime, this: &Value) -> R<Data> {
    let (_, id) = pointer(vm, this)?;
    store()?.events.get(&id).cloned().ok_or_else(crate::native::world::null_reference)
}

fn edit(vm: &mut Runtime, this: &Value, f: impl FnOnce(&mut Data)) -> R<()> {
    let (_, id) = pointer(vm, this)?;
    store()?.events.get_mut(&id).map(f).ok_or_else(crate::native::world::null_reference)
}

pub(super) fn install(vm: &mut Runtime, e: &Shared) {
    if !active(e) {
        return;
    }
    on(vm, e, EVENT, &[".ctor", "Create"], 0, false, |_, vm, a| {
        assign(vm, &a[0], Data::default(), true)?;
        Ok(None)
    });
    on(vm, e, EVENT, &["Destroy"], 0, false, |_, vm, a| {
        let (field, id) = pointer(vm, &a[0])?;
        release(id)?;
        vm.set_field(a[0].as_object()?, field, Value::NativeInt(0))?;
        Ok(None)
    });
    // `data` is the older name of `stringParameter`.
    for name in ["functionName", "stringParameter", "data"] {
        let function = name == "functionName";
        on(vm, e, EVENT, &[&format!("get_{name}")], 0, false, move |e, vm, a| {
            let d = read(vm, &a[0])?;
            e.string(vm, if function { &d.function } else { &d.string })
        });
        on(vm, e, EVENT, &[&format!("set_{name}")], 1, false, move |_, vm, a| {
            let value = if a[1].is_null() { String::new() } else { crate::native::text(vm, &a[1])? };
            edit(vm, &a[0], |d| if function { d.function = value } else { d.string = value })?;
            Ok(None)
        });
    }
    for name in ["time", "floatParameter"] {
        let time = name == "time";
        on(vm, e, EVENT, &[&format!("get_{name}")], 0, false, move |_, vm, a| {
            let d = read(vm, &a[0])?;
            Ok(Some(Value::F32(if time { d.time } else { d.float })))
        });
        on(vm, e, EVENT, &[&format!("set_{name}")], 1, false, move |_, vm, a| {
            let value = f32_arg(&a[1])?;
            edit(vm, &a[0], |d| if time { d.time = value } else { d.float = value })?;
            Ok(None)
        });
    }
    for name in ["intParameter", "messageOptions"] {
        let int = name == "intParameter";
        on(vm, e, EVENT, &[&format!("get_{name}")], 0, false, move |_, vm, a| {
            let d = read(vm, &a[0])?;
            Ok(Some(Value::I32(if int { d.int } else { d.options })))
        });
        on(vm, e, EVENT, &[&format!("set_{name}")], 1, false, move |_, vm, a| {
            let value = a[1].as_i32()?;
            edit(vm, &a[0], |d| if int { d.int = value } else { d.options = value })?;
            Ok(None)
        });
    }
    on(vm, e, EVENT, &["get_objectReferenceParameter"], 0, false, |e, vm, a| {
        let object = read(vm, &a[0])?.object;
        Ok(Some(e.world()?.wrapper_opt((object != 0).then_some(object))))
    });
    on(vm, e, EVENT, &["set_objectReferenceParameter"], 1, false, |e, vm, a| {
        let object = e.world()?.try_id(&a[1]).unwrap_or(0);
        edit(vm, &a[0], |d| d.object = object)?;
        Ok(None)
    });
    on(vm, e, EVENT, &["get_animationState"], 0, false, |_, vm, a| {
        Ok(Some(read(vm, &a[0])?.state.map_or(Value::Null, |s| Value::Object(s.object()))))
    });
}
