// SPDX-License-Identifier: MPL-2.0
//! Terrain through 4.7 was a managed MonoBehaviour. From 4.3 its private
//! calls take the pointer returned by `Construct`; the managed side writes
//! every serialized setting through it on first use.
use super::*;
use crate::native::bind::generated_wrappers::release;
use crate::native::math::{bool_arg, deref, f32_arg};

const INSTANCE: bool = false;
const STATIC: bool = true;

/// Properties kept per native instance, in the managed type they arrive in.
const SETTINGS: &[(&str, &str)] = &[
    ("TreeDistance", "f"), ("TreeBillboardDistance", "f"), ("TreeCrossFadeLength", "f"),
    ("TreeMaximumFullLODCount", "i"), ("DetailObjectDistance", "f"), ("DetailObjectDensity", "f"),
    ("HeightmapPixelError", "f"), ("HeightmapMaximumLOD", "i"), ("BasemapDistance", "f"),
    ("LightmapIndex", "i"), ("LightmapSize", "i"), ("CastShadows", "b"),
    ("DrawTreesAndFoliage", "b"), ("CollectDetailPatches", "b"),
];

#[derive(Clone, Default)]
struct Instance {
    component: i32,
    data: Option<i32>,
    material: Option<i32>,
    editor_flags: i32,
    settings: HashMap<&'static str, Value>,
}

#[derive(Default)]
struct Store {
    next: isize,
    instances: HashMap<isize, Instance>,
}

fn store() -> R<std::sync::MutexGuard<'static, Store>> {
    static S: std::sync::OnceLock<Mutex<Store>> = std::sync::OnceLock::new();
    S.get_or_init(Default::default).lock().map_err(|_| host("terrain instance lock"))
}

fn read(pointer: &Value) -> R<Instance> {
    store()?.instances.get(&pointer.as_native_int()?).cloned().ok_or_else(|| host("Terrain call without a live native instance"))
}

fn edit(pointer: &Value, f: impl FnOnce(&mut Instance)) -> R<Option<Value>> {
    let key = pointer.as_native_int()?;
    f(store()?.instances.get_mut(&key).ok_or_else(|| host("Terrain call without a live native instance"))?);
    Ok(None)
}

fn origin(e: &Engine, component: i32) -> R<Vec3> {
    let w = e.world()?;
    let tr = w.transform_of(w.owner(component)?)?;
    w.world_position(tr)
}

pub(super) fn install(vm: &mut Runtime, e: &Shared) {
    if release(&e.unity_version) != 4 {
        return;
    }
    on(vm, e, T, &["MakeSureObjectIsAlive"], 0, INSTANCE, |e, _, a| {
        e.world()?.id(&a[0])?;
        Ok(None)
    });
    on(vm, e, T, &["Construct"], 0, INSTANCE, |e, _, a| {
        let component = e.world()?.id(&a[0])?;
        let mut s = store()?;
        if s.instances.len() >= crate::MAX_OBJECTS {
            return Err(host("too many Terrain instances"));
        }
        s.next += 1;
        let key = s.next;
        s.instances.insert(key, Instance { component, ..Default::default() });
        Ok(Some(Value::NativeInt(key)))
    });
    on(vm, e, T, &["Cleanup"], 1, INSTANCE, |_, _, a| {
        store()?.instances.remove(&a[1].as_native_int()?);
        Ok(None)
    });
    for &(name, kind) in SETTINGS {
        on(vm, e, T, &[&format!("Internal_Get{name}")], 1, INSTANCE, move |_, _, a| {
            let value = read(&a[1])?.settings.get(name).cloned();
            value.map(Some).ok_or_else(|| host(format!("Terrain.{name} was read before the managed side set it")))
        });
        on(vm, e, T, &[&format!("Internal_Set{name}")], 2, INSTANCE, move |_, _, a| {
            let value = match kind {
                "f" => Value::F32(f32_arg(&a[2])?),
                "b" => Value::I32(i32::from(bool_arg(&a[2])?)),
                _ => Value::I32(a[2].as_i32()?),
            };
            edit(&a[1], |i| { i.settings.insert(name, value); })
        });
    }
    for (name, material) in [("TerrainData", false), ("MaterialTemplate", true)] {
        on(vm, e, T, &[&format!("Internal_Get{name}")], 1, INSTANCE, move |e, _, a| {
            let i = read(&a[1])?;
            Ok(Some(e.world()?.wrapper_opt(if material { i.material } else { i.data })))
        });
        on(vm, e, T, &[&format!("Internal_Set{name}")], 2, INSTANCE, move |e, _, a| {
            let id = e.world()?.try_id(&a[2]);
            edit(&a[1], |i| if material { i.material = id } else { i.data = id })
        });
    }
    on(vm, e, T, &["GetEditorRenderFlags"], 1, INSTANCE, |_, _, a| Ok(Some(Value::I32(read(&a[1])?.editor_flags))));
    on(vm, e, T, &["SetEditorRenderFlags"], 2, INSTANCE, |_, _, a| {
        let flags = a[2].as_i32()?;
        edit(&a[1], |i| i.editor_flags = flags)
    });
    on(vm, e, T, &["Internal_SetNeighbors"], 5, INSTANCE, |_, _, a| {
        let mut n = [None; 4];
        let this = {
            let s = store()?;
            for (slot, pointer) in n.iter_mut().zip(&a[2..6]) {
                *slot = s.instances.get(&pointer.as_native_int()?).map(|i| i.component);
            }
            s.instances.get(&a[1].as_native_int()?).map(|i| i.component)
        };
        neighbors()?.insert(this.ok_or_else(|| host("Terrain call without a live native instance"))?, n);
        Ok(None)
    });
    on(vm, e, T, &["INTERNAL_CALL_Internal_SampleHeight"], 3, STATIC, |e, vm, a| {
        let i = read(&a[1])?;
        let at = e.layouts.vec3(vm, &a[2])?;
        let Some(td) = i.data else { return Ok(Some(Value::F32(0.0))) };
        let local = at - origin(e, i.component)?;
        let d = load(e, td)?;
        let s = size(&d);
        Ok(Some(Value::F32(sample(&d, local.x / s.x.max(1e-6), local.z / s.z.max(1e-6)))))
    });
    on(vm, e, T, &["Internal_GetPosition"], 1, INSTANCE, |e, vm, a| {
        let p = origin(e, read(&a[1])?.component)?;
        e.layouts.new_vec3(vm, p).map(Some)
    });
    on(vm, e, T, &["INTERNAL_CALL_Internal_AddTreeInstance"], 3, STATIC, |e, vm, a| {
        let id = read(&a[1])?.data.ok_or_else(|| host("Terrain has no TerrainData"))?;
        let mut all = trees(e, vm, id)?;
        all.push(deref(vm, &a[2])?);
        store_trees(e, vm, id, all)?;
        Ok(None)
    });
    on(vm, e, T, &["INTERNAL_CALL_Internal_RemoveTrees"], 5, STATIC, |e, vm, a| {
        let Some(id) = read(&a[1])?.data else { return Ok(None) };
        let p = e.layouts.vec2(vm, &a[2])?;
        remove_trees(e, vm, id, p, f32_arg(&a[3])?, a[4].as_i32()?)?;
        Ok(None)
    });
    // Queries read the current heightmap, so nothing is pending.
    on(vm, e, T, &["Internal_ApplyDelayedHeightmapModification", "Internal_Flush"], 1, INSTANCE, |_, _, a| read(&a[1]).map(|_| None));
    on(vm, e, T, &["Internal_OnTerrainChanged"], 2, INSTANCE, |_, _, a| read(&a[1]).map(|_| None));
    on(vm, e, T, &["Internal_OnEnable"], 1, INSTANCE, |e, _, a| {
        read(&a[1])?;
        e.warn("Terrain: heightmap, tree and detail surfaces are not drawn");
        Ok(None)
    });
    on(vm, e, T, &["Internal_OnDisable"], 1, INSTANCE, |_, _, a| read(&a[1]).map(|_| None));
}
