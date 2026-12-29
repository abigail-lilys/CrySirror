// SPDX-License-Identifier: MPL-2.0
//! `CustomPropertyList` of 6000.5 and later: the custom style properties of a
//! computed style, shared by reference count behind a pointer.
use super::{Uir, uir};
use crate::native::{
    Engine, R, Shared,
    bind::{extras::put_fields, on, physics::member},
    host,
    math::boolean,
};
use crysirror_dotnet::clr::{Runtime, Value};

const LIST: &str = "UnityEngine.UIElements.CustomPropertyList";
const ENUMERATOR: &str = "UnityEngine.UIElements.CustomPropertyListEnumerator";
const VALUE: &str = "UnityEngine.UIElements.StyleSheets.UnmanagedStylePropertyValue";
/// Words of an enumerator: the list, the next index and the current one plus
/// one. The two end words stay zero.
const WORDS: usize = 5;

pub(super) struct List {
    references: usize,
    /// In insertion order.
    values: Vec<(i32, Vec<u8>)>,
}

fn id(vm: &Runtime, this: &Value) -> R<isize> {
    member(vm, this, "m_Data")?.as_native_int()
}

fn list<'a>(uir: &'a mut Uir, id: isize) -> R<&'a mut List> {
    uir.properties.get_mut(&id).ok_or_else(|| host("custom style properties are not created"))
}

fn value_size(e: &Engine, vm: &mut Runtime) -> R<usize> {
    let ty = e.managed_type(vm, VALUE)?;
    vm.unmanaged_size(&ty)?.ok_or_else(|| host("custom style property layout"))
}

fn release(e: &Engine, vm: &mut Runtime, a: &[Value]) -> R<Option<Value>> {
    let id = id(vm, &a[0])?;
    if id == 0 {
        return Ok(None);
    }
    {
        let mut uir = uir(e)?;
        let entry = list(&mut uir, id)?;
        entry.references -= 1;
        if entry.references == 0 {
            uir.properties.remove(&id);
        }
    }
    put_fields(vm, &a[0], &[("m_Data", Value::NativeInt(0))])?;
    Ok(None)
}

pub(super) fn install(vm: &mut Runtime, e: &Shared) {
    on(vm, e, LIST, &["_Create"], 0, false, |e, vm, a| {
        let id = {
            let mut uir = uir(e)?;
            let id = uir.handle();
            uir.properties.insert(id, List { references: 1, values: Vec::new() });
            id
        };
        put_fields(vm, &a[0], &[("m_Data", Value::NativeInt(id))])?;
        Ok(None)
    });
    on(vm, e, LIST, &["_Acquire"], 0, false, |e, vm, a| {
        let id = id(vm, &a[0])?;
        if id != 0 {
            list(&mut *uir(e)?, id)?.references += 1;
        }
        Ok(None)
    });
    on(vm, e, LIST, &["Release", "Dispose"], 0, false, release);
    on(vm, e, LIST, &["IsCreated"], 0, false, |_, vm, a| Ok(boolean(id(vm, &a[0])? != 0)));
    on(vm, e, LIST, &["get_Count"], 0, false, |e, vm, a| {
        let id = id(vm, &a[0])?;
        let count = if id == 0 { 0 } else { list(&mut *uir(e)?, id)?.values.len() };
        Ok(Some(Value::I32(count as i32)))
    });
    on(vm, e, LIST, &["ReferenceEquals_Injected"], 2, true, |_, vm, a| Ok(boolean(id(vm, &a[0])? == id(vm, &a[1])?)));
    on(vm, e, LIST, &["ContainsKey"], 1, false, |e, vm, a| {
        let (id, key) = (id(vm, &a[0])?, a[1].as_i32()?);
        Ok(boolean(id != 0 && list(&mut *uir(e)?, id)?.values.iter().any(|v| v.0 == key)))
    });
    on(vm, e, LIST, &["TryGetValue"], 2, false, |e, vm, a| {
        let (id, key) = (id(vm, &a[0])?, a[1].as_i32()?);
        if id == 0 {
            return Ok(boolean(false));
        }
        let value = list(&mut *uir(e)?, id)?.values.iter().find(|v| v.0 == key).map(|v| v.1.clone());
        if let Some(value) = &value {
            vm.write_native(a[2].as_native_int()? as usize, value)?;
        }
        Ok(boolean(value.is_some()))
    });
    on(vm, e, LIST, &["SetValue"], 2, false, |e, vm, a| {
        let (id, key) = (id(vm, &a[0])?, a[1].as_i32()?);
        let size = value_size(e, vm)?;
        let value = vm.read_native(a[2].as_native_int()? as usize, size)?;
        let mut uir = uir(e)?;
        let values = &mut list(&mut uir, id)?.values;
        match values.iter_mut().find(|v| v.0 == key) {
            Some(slot) => slot.1 = value,
            None => values.push((key, value)),
        }
        Ok(None)
    });
    on(vm, e, LIST, &["Remove"], 1, false, |e, vm, a| {
        let (id, key) = (id(vm, &a[0])?, a[1].as_i32()?);
        if id != 0 {
            list(&mut *uir(e)?, id)?.values.retain(|v| v.0 != key);
        }
        Ok(None)
    });
    on(vm, e, LIST, &["GetEnumerator"], 1, false, |_, vm, a| {
        let mut words = [0u64; WORDS];
        words[0] = id(vm, &a[0])? as u64;
        let bytes: Vec<u8> = words.iter().flat_map(|w| w.to_le_bytes()).collect();
        vm.write_native(a[1].as_native_int()? as usize, &bytes)?;
        Ok(None)
    });
    on(vm, e, ENUMERATOR, &["MoveNext"], 0, false, |e, vm, a| {
        let id = member(vm, &a[0], "m_ItNode")?.as_native_int()?;
        let next = member(vm, &a[0], "m_ItEnd")?.as_native_int()?;
        let more = id != 0 && (next as usize) < list(&mut *uir(e)?, id)?.values.len();
        if more {
            put_fields(vm, &a[0], &[("m_ItEnd", Value::NativeInt(next + 1)), ("m_Current", Value::NativeInt(next + 1))])?;
        }
        Ok(boolean(more))
    });
    on(vm, e, ENUMERATOR, &["GetCurrent"], 1, false, |e, vm, a| {
        let id = member(vm, &a[0], "m_ItNode")?.as_native_int()?;
        let current = member(vm, &a[0], "m_Current")?.as_native_int()?;
        let (key, value) = {
            let mut uir = uir(e)?;
            let index = usize::try_from(current - 1).map_err(|_| host("custom style property enumerator is before its first item"))?;
            list(&mut uir, id)?.values.get(index).cloned().ok_or_else(|| host("custom style properties changed while enumerated"))?
        };
        vm.write_native(a[1].as_native_int()? as usize, &value)?;
        Ok(Some(Value::I32(key)))
    });
}
