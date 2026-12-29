// SPDX-License-Identifier: MPL-2.0
//! 6000.7 Linux player Material stores an enable byte and two independent
//! sets. Stopping collection leaves both sets intact until their own drain.
use super::{
    CLASS_MATERIAL, CORE, Engine, MATERIAL, MaterialData, R, Runtime, Shared, TypeSig, Value,
    mono6, register, update_material,
};
use crate::native::bind::mesh::{ArrayCapsule, modern_descriptor_list};
use std::collections::BTreeSet;

#[derive(Default)]
pub(crate) struct Changes {
    pub(in crate::native::bind::material) enabled: bool,
    ids: BTreeSet<i32>,
    keywords: BTreeSet<String>,
}

impl Changes {
    pub(in crate::native::bind::material) fn record_keywords(
        &mut self,
        old: &[String],
        new: &[String],
    ) {
        if old == new {
            return;
        }
        for key in old
            .iter()
            .filter(|k| !new.contains(k))
            .chain(new.iter().filter(|k| !old.contains(k)))
        {
            self.keywords.insert(key.clone());
        }
    }
}

// Property writes (unlike keyword transitions) count even on identical values.
pub(in crate::native::bind::material) fn write(
    e: &Engine,
    vm: &mut Runtime,
    id: i32,
    property: i32,
    f: impl FnOnce(&mut MaterialData),
) -> R<()> {
    update_material(e, vm, id, f)?;
    if let Some(state) = e.gfx()?.material_changes.get_mut(&id).filter(|s| s.enabled) {
        state.ids.insert(property);
    }
    Ok(())
}

pub(in crate::native::bind) fn install(
    vm: &mut Runtime,
    e: &Shared,
    allocator: Option<&ArrayCapsule>,
) {
    if e.unity_version != "6000.7.0f1" {
        return;
    }
    let Some((asm, _)) = vm
        .assemblies()
        .find(|(_, a)| a.name == CORE && mono6::verified_linux_core(e, a.module_version_id))
    else {
        return;
    };
    let Ok(owner) = vm.find_type(asm, MATERIAL) else {
        return;
    };
    let Some((wrapper, publish)) =
        allocator.and_then(|a| modern_descriptor_list::word_output(vm, e, asm, a, "System.Int32"))
    else {
        return;
    };
    if let Some(allocator) = allocator {
        install_global(vm, e, asm, allocator);
    }
    const PROP: &str = "GetTrackedChangedPropertyNameIdsAndClear_Injected";
    const KEYS: &str = "GetTrackedChangedKeywordsAndClear_Injected";
    let output_type = |vm: &Runtime, name: &str| {
        let handle = vm.find_method(asm, MATERIAL, name, 2).ok()?;
        vm.assembly(asm)
            .ok()?
            .method(handle.token)
            .ok()?
            .signature
            .params
            .get(1)
            .cloned()
    };
    let Some(arg @ TypeSig::ByRef(_)) = output_type(vm, PROP) else {
        return;
    };
    let TypeSig::ByRef(inner) = &arg else { return };
    if vm.signature_type(asm, inner, &[], &[]).ok().as_ref() != Some(&wrapper) {
        return;
    }
    let Some(keys) = output_type(vm, KEYS) else {
        return;
    };
    let string = vm.builtin("System.String");
    let mut list = vm.builtin("System.Collections.Generic.List`1");
    list.generic_args = vec![string.clone()].into();
    if vm.signature_type(asm, &keys, &[], &[]).ok().as_ref() != Some(&list) {
        return;
    }
    let Ok(label) = vm.type_name(&list) else {
        return;
    };
    let target = move |e: &Engine, vm: &mut Runtime, raw: &Value| {
        let object = mono6::asset_receiver(e, vm, &owner, CLASS_MATERIAL, raw)?;
        e.world()?.id(&object)
    };
    let receiver = target.clone();
    register(
        vm,
        e,
        asm,
        MATERIAL,
        "get_changeTrackingEnabled_Injected",
        &["System.IntPtr"],
        &[TypeSig::I],
        &TypeSig::Bool,
        move |e, vm, a| {
            let id = receiver(e, vm, &a[0])?;
            let on = e
                .gfx()?
                .material_changes
                .get(&id)
                .is_some_and(|s| s.enabled);
            Ok(Some(Value::I32(i32::from(on))))
        },
    );
    let receiver = target.clone();
    register(
        vm,
        e,
        asm,
        MATERIAL,
        "set_changeTrackingEnabled_Injected",
        &["System.IntPtr", "System.Boolean"],
        &[TypeSig::I, TypeSig::Bool],
        &TypeSig::Void,
        move |e, vm, a| {
            let id = receiver(e, vm, &a[0])?;
            let on = a[1].as_i32()? != 0;
            e.gfx()?.material_changes.entry(id).or_default().enabled = on;
            Ok(None)
        },
    );
    let receiver = target.clone();
    register(
        vm,
        e,
        asm,
        MATERIAL,
        PROP,
        &[
            "System.IntPtr",
            "UnityEngine.Bindings.BlittableListWrapper&",
        ],
        &[TypeSig::I, arg],
        &TypeSig::Void,
        move |e, vm, a| {
            let id = receiver(e, vm, &a[0])?;
            let ids = e
                .gfx()?
                .material_changes
                .get(&id)
                .map(|c| c.ids.iter().copied().collect::<Vec<_>>())
                .unwrap_or_default();
            publish(vm, &a[1], &ids)?;
            if let Some(c) = e.gfx()?.material_changes.get_mut(&id) {
                c.ids.clear();
            }
            Ok(None)
        },
    );
    register(
        vm,
        e,
        asm,
        MATERIAL,
        KEYS,
        &["System.IntPtr", &label],
        &[TypeSig::I, keys],
        &TypeSig::Void,
        move |e, vm, a| {
            let id = target(e, vm, &a[0])?;
            if a[1].is_null() {
                return Err(super::world::null_reference());
            }
            let output = a[1].as_object()?;
            let names = e
                .gfx()?
                .material_changes
                .get(&id)
                .map(|c| c.keywords.clone())
                .unwrap_or_default();
            let mut values = Vec::with_capacity(names.len());
            let mut roots = Vec::with_capacity(names.len());
            for name in &names {
                let s = vm.string(name)?;
                roots.push(vm.root(s)?);
                values.push(Value::Object(s));
            }
            vm.list_replace_reference_output(output, &string, values)?;
            if let Some(c) = e.gfx()?.material_changes.get_mut(&id) {
                c.keywords.clear();
            }
            Ok(None)
        },
    );
}

#[cfg(test)]
pub(super) fn exercise(
    vm: &mut Runtime,
    e: &Engine,
    asm: usize,
    mat: &Value,
    other: &Value,
) -> anyhow::Result<()> {
    use anyhow::Context;
    let ty = vm.find_type(asm, MATERIAL)?;
    let lookup = |name, n| vm.find_method(asm, MATERIAL, name, n);
    let get = lookup("get_changeTrackingEnabled", 0)?;
    let set = lookup("set_changeTrackingEnabled", 1)?;
    let ids = lookup("GetTrackedChangedPropertyNameIdsAndClear", 1)?;
    let keywords = lookup("GetTrackedChangedKeywordsAndClear", 1)?;
    for m in [&get, &set, &ids, &keywords] {
        assert!(vm.assembly(asm)?.method(m.token)?.body.is_some());
    }
    let string = vm.builtin("System.String");
    let number = vm.builtin("System.Int32");
    let single = vm.builtin("System.Single");
    let setter = vm.find_method_by_signature(&ty, "SetFloat", &[number.clone(), single])?;
    let enable =
        vm.find_method_by_signature(&ty, "EnableKeyword", std::slice::from_ref(&string))?;
    let disable =
        vm.find_method_by_signature(&ty, "DisableKeyword", std::slice::from_ref(&string))?;
    let mut list = vm.builtin("System.Collections.Generic.List`1");
    list.generic_args = vec![number].into();
    let out = vm.new_list(&list, vec![])?;
    let _out = vm.root(out)?;
    list.generic_args = vec![string].into();
    let names = vm.new_list(&list, vec![Value::Null; 3])?;
    let _names = vm.root(names)?;
    let key = Value::Object(vm.string("_EMISSION")?);
    let _key = vm.root(key.as_object()?)?;
    let a = e.gfx()?.property_id("_Intensity");
    let b = e.gfx()?.property_id("_Contrast");
    assert_eq!(
        vm.invoke(get.clone(), std::slice::from_ref(mat))?,
        Some(Value::I32(0))
    );
    vm.invoke(set.clone(), &[mat.clone(), Value::I32(1)])?;
    assert_eq!(
        vm.invoke(get.clone(), std::slice::from_ref(mat))?,
        Some(Value::I32(1))
    );
    assert_eq!(
        vm.invoke(get, std::slice::from_ref(other))?,
        Some(Value::I32(0))
    );
    let write = |vm: &mut Runtime, id| {
        vm.invoke(
            setter.clone(),
            &[mat.clone(), Value::I32(id), Value::F32(0.25)],
        )
    };
    for id in [b, a, b] {
        write(vm, id)?;
    }
    vm.invoke(enable.clone(), &[mat.clone(), key.clone()])?;
    vm.invoke(set.clone(), &[mat.clone(), Value::I32(0)])?;
    let c = e.gfx()?.property_id("_After");
    write(vm, c)?;
    let drain = |vm: &mut Runtime| -> anyhow::Result<Vec<i32>> {
        vm.invoke(ids.clone(), &[mat.clone(), Value::Object(out)])
            .context("original List<int> property drain")?;
        let (buf, n) = vm.list_backing(out)?;
        Ok(vm.array_values(&Value::Object(buf))?[..n]
            .iter()
            .map(Value::as_i32)
            .collect::<R<Vec<_>>>()?)
    };
    let bytes = vm.resource_usage()?.native_buffer_bytes;
    let mut first = drain(vm)?;
    first.sort();
    assert_eq!(first, [a, b]);
    assert_eq!(vm.resource_usage()?.native_buffer_bytes, bytes);
    let backing = vm.list_backing(out)?.0;
    assert!(drain(vm)?.is_empty());
    let check = |vm: &mut Runtime, n| -> anyhow::Result<()> {
        vm.invoke(keywords.clone(), &[mat.clone(), Value::Object(names)])
            .context("original List<string> keyword drain")?;
        let (buf, len) = vm.list_backing(names)?;
        assert_eq!(len, n);
        if len > 0 {
            let contents = vm.array_values(&Value::Object(buf))?;
            assert_eq!(
                String::from_utf16(&vm.string_value(&contents[0])?)?,
                "_EMISSION"
            );
        }
        Ok(())
    };
    check(vm, 1)?;
    check(vm, 0)?;
    vm.invoke(set, &[mat.clone(), Value::I32(1)])?;
    write(vm, a)?;
    assert_eq!(drain(vm)?, [a]);
    assert_eq!(vm.list_backing(out)?.0, backing);
    vm.invoke(enable, &[mat.clone(), key.clone()])?;
    check(vm, 0)?;
    vm.invoke(disable, &[mat.clone(), key])?;
    check(vm, 1)?;
    Ok(())
}

// On Shader, writing an already enabled global keyword also records its index.
// Material's local keyword path records only transitions.
#[derive(Default)]
pub(crate) struct GlobalChanges {
    pub(crate) enabled: bool,
    ids: BTreeSet<i32>,
    pub(crate) keywords: BTreeSet<i32>,
}

impl GlobalChanges {
    pub(crate) fn property(&mut self, id: i32) {
        if self.enabled {
            self.ids.insert(id);
        }
    }
}

fn install_global(vm: &mut Runtime, e: &Shared, asm: usize, allocator: &ArrayCapsule) {
    use super::SHADER;
    register(
        vm,
        e,
        asm,
        SHADER,
        "get_globalChangeTrackingEnabled",
        &[],
        &[],
        &TypeSig::Bool,
        |e, _, _| Ok(Some(Value::I32(i32::from(e.gfx()?.shader_changes.enabled)))),
    );
    register(
        vm,
        e,
        asm,
        SHADER,
        "set_globalChangeTrackingEnabled",
        &["System.Boolean"],
        &[TypeSig::Bool],
        &TypeSig::Void,
        |e, _, a| {
            e.gfx()?.shader_changes.enabled = a[0].as_i32()? != 0;
            Ok(None)
        },
    );
    for (method, element, keywords) in [
        (
            "GetTrackedChangedGlobalKeywordsAndClear_Injected",
            "UnityEngine.Rendering.GlobalKeyword",
            true,
        ),
        (
            "GetTrackedChangedGlobalNameIdsAndClear_Injected",
            "System.Int32",
            false,
        ),
    ] {
        let Some((wrapper, publish)) =
            modern_descriptor_list::word_output(vm, e, asm, allocator, element)
        else {
            continue;
        };
        let Ok(handle) = vm.find_method(asm, SHADER, method, 1) else {
            continue;
        };
        let Some(TypeSig::ByRef(inner)) = vm
            .assembly(asm)
            .ok()
            .and_then(|a| a.method(handle.token).ok())
            .and_then(|d| d.signature.params.first().cloned())
        else {
            continue;
        };
        if vm.signature_type(asm, &inner, &[], &[]).ok().as_ref() != Some(&wrapper) {
            continue;
        }
        register(
            vm,
            e,
            asm,
            SHADER,
            method,
            &["UnityEngine.Bindings.BlittableListWrapper&"],
            &[TypeSig::ByRef(inner)],
            &TypeSig::Void,
            move |e, vm, a| {
                let mut gfx = e.gfx()?;
                let state = &mut gfx.shader_changes;
                let changed = if keywords {
                    &mut state.keywords
                } else {
                    &mut state.ids
                };
                let words = changed.iter().copied().collect::<Vec<_>>();
                publish(vm, &a[0], &words)?;
                changed.clear();
                Ok(None)
            },
        );
    }
}

#[cfg(test)]
pub(super) fn exercise_global(vm: &mut Runtime, e: &Engine, asm: usize) -> anyhow::Result<()> {
    use super::SHADER;
    let ty = vm.find_type(asm, SHADER)?;
    let int = vm.builtin("System.Int32");
    let float = vm.builtin("System.Single");
    let text = vm.builtin("System.String");
    let keyword = vm.find_type(asm, "UnityEngine.Rendering.GlobalKeyword")?;
    let get = vm.find_method(asm, SHADER, "get_globalChangeTrackingEnabled", 0)?;
    let set = vm.find_method(asm, SHADER, "set_globalChangeTrackingEnabled", 1)?;
    let drain_ids = vm.find_method(asm, SHADER, "GetTrackedChangedGlobalNameIdsAndClear", 1)?;
    let drain_keys = vm.find_method(asm, SHADER, "GetTrackedChangedGlobalKeywordsAndClear", 1)?;
    let write = vm.find_method_by_signature(&ty, "SetGlobalFloat", &[int.clone(), float])?;
    let enable = vm.find_method_by_signature(&ty, "EnableKeyword", &[text])?;
    let id = e.gfx()?.property_id("_WorldValue");
    let name = Value::Object(vm.string("GLOBAL_TRACKING_TEST")?);
    let _name = vm.root(name.as_object()?)?;
    let mut list = vm.builtin("System.Collections.Generic.List`1");
    list.generic_args = vec![int].into();
    let ids = vm.new_list(&list, vec![Value::I32(-1); 2])?;
    let _ids = vm.root(ids)?;
    list.generic_args = vec![keyword].into();
    let keys = vm.new_list(&list, vec![])?;
    let _keys = vm.root(keys)?;
    assert_eq!(vm.invoke(get.clone(), &[])?, Some(Value::I32(0)));
    vm.invoke(set.clone(), &[Value::I32(1)])?;
    assert_eq!(vm.invoke(get, &[])?, Some(Value::I32(1)));
    for _ in 0..2 {
        vm.invoke(write.clone(), &[Value::I32(id), Value::F32(12.0)])?;
        vm.invoke(enable.clone(), std::slice::from_ref(&name))?;
    }
    let bytes = vm.resource_usage()?.native_buffer_bytes;
    for _ in 0..2 {
        vm.invoke(drain_keys.clone(), &[Value::Object(keys)])?;
        let (buf, n) = vm.list_backing(keys)?;
        assert_eq!(n, 1);
        let item = vm.array_values(&Value::Object(buf))?[0].clone();
        let index =
            crate::native::bind::extras::get_field(vm, &item, "m_Index")?.as_i32()? as usize;
        assert_eq!(
            e.gfx()?.keyword_names.name(index),
            Some("GLOBAL_TRACKING_TEST")
        );
        vm.invoke(drain_keys.clone(), &[Value::Object(keys)])?;
        assert_eq!(vm.list_backing(keys)?.1, 0);
        vm.invoke(enable.clone(), std::slice::from_ref(&name))?;
    }
    assert_eq!(bytes, vm.resource_usage()?.native_buffer_bytes);
    vm.invoke(set, &[Value::I32(0)])?;
    vm.invoke(drain_ids.clone(), &[Value::Object(ids)])?;
    let (buf, n) = vm.list_backing(ids)?;
    assert_eq!(n, 1);
    assert_eq!(vm.array_values(&Value::Object(buf))?[0], Value::I32(id));
    vm.invoke(drain_ids, &[Value::Object(ids)])?;
    assert_eq!(vm.list_backing(ids)?.1, 0);
    Ok(())
}
