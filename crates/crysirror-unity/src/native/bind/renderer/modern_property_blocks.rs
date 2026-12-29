// SPDX-License-Identifier: MPL-2.0
//! Snapshots of explicitly identified Linux Mono MaterialPropertyBlocks.
use super::{Engine, R, Shared, host, modern_mono, props, world};
use crate::native::{
    bind::{props::mono6, values::NativeValue},
    gfx::MaterialData,
    math::f32_arg,
};
use crysirror_dotnet::clr::{Runtime, Value, metadata::TypeSig, runtime::MethodKey};
use std::{
    collections::{BTreeSet, HashMap},
    sync::Arc,
};

const RENDERER: &str = "UnityEngine.Renderer";
const BLOCK: &str = "UnityEngine.MaterialPropertyBlock";
type Snapshots = crysirror_dotnet::clr::fast_hash::HashMap<(i32, i32), Arc<MaterialData>>;

#[derive(Default)]
pub(crate) struct PropertyBlockOwnership {
    heaps: HashMap<isize, u64>,
    slots: HashMap<i32, BTreeSet<i32>>,
}

impl PropertyBlockOwnership {
    pub(crate) fn forget_renderer(&mut self, snapshots: &mut Snapshots, renderer: i32) {
        if let Some(slots) = self.slots.remove(&renderer) {
            for index in slots {
                snapshots.remove(&(renderer, index));
            }
        }
    }

    fn remember(
        &mut self,
        snapshots: &mut Snapshots,
        id: i32,
        index: i32,
        block: Option<MaterialData>,
    ) {
        if let Some(block) = block {
            self.slots.entry(id).or_default().insert(index);
            snapshots.insert((id, index), Arc::new(block));
        } else {
            snapshots.remove(&(id, index));
            if let Some(indices) = self.slots.get_mut(&id) {
                indices.remove(&index);
                if indices.is_empty() {
                    self.slots.remove(&id);
                }
            }
        }
    }
}

pub(super) fn truncate_slots(e: &Engine, id: i32, n: usize) -> R<()> {
    let g = &mut *e.gfx()?;
    if let Some(indices) = g.property_block_owners.slots.get_mut(&id) {
        let n = i32::try_from(n).map_err(|_| host("too many Renderer material slots"))?;
        for stale in indices.split_off(&n) {
            g.property_blocks.remove(&(id, stale));
        }
        if indices.is_empty() {
            g.property_block_owners.slots.remove(&id);
        }
    }
    Ok(())
}

#[derive(Clone, Copy)]
enum Op {
    Create,
    Destroy,
    SetFloat,
    GetFloat,
    Set(bool),
    Get(bool),
    Has,
}
type Decl = (
    &'static str,
    &'static str,
    Vec<TypeSig>,
    &'static [&'static str],
    TypeSig,
);

impl Op {
    fn declaration(self) -> Decl {
        use Op::*;
        match self {
            Create => (BLOCK, "CreateImpl", vec![], &[], TypeSig::I),
            Destroy => (
                BLOCK,
                "DestroyImpl",
                vec![TypeSig::I],
                &["System.IntPtr"],
                TypeSig::Void,
            ),
            SetFloat => (
                BLOCK,
                "SetFloatImpl_Injected",
                vec![TypeSig::I, TypeSig::I4, TypeSig::R4],
                &["System.IntPtr", "System.Int32", "System.Single"],
                TypeSig::Void,
            ),
            GetFloat => (
                BLOCK,
                "GetFloatImpl_Injected",
                vec![TypeSig::I, TypeSig::I4],
                &["System.IntPtr", "System.Int32"],
                TypeSig::R4,
            ),
            Set(index) | Get(index) => {
                let name = match self {
                    Set(false) => "Internal_SetPropertyBlock_Injected",
                    Set(true) => "Internal_SetPropertyBlockMaterialIndex_Injected",
                    Get(false) => "Internal_GetPropertyBlock_Injected",
                    Get(true) => "Internal_GetPropertyBlockMaterialIndex_Injected",
                    _ => unreachable!(),
                };
                let (params, types): (_, &[&str]) = if index {
                    (
                        vec![TypeSig::I, TypeSig::I, TypeSig::I4],
                        &["System.IntPtr", "System.IntPtr", "System.Int32"],
                    )
                } else {
                    (
                        vec![TypeSig::I, TypeSig::I],
                        &["System.IntPtr", "System.IntPtr"],
                    )
                };
                (RENDERER, name, params, types, TypeSig::Void)
            }
            Has => (
                RENDERER,
                "HasPropertyBlock_Injected",
                vec![TypeSig::I],
                &["System.IntPtr"],
                TypeSig::Bool,
            ),
        }
    }
}

fn read(e: &Engine, vm: &Runtime, raw: &Value) -> R<(isize, MaterialData)> {
    let Value::NativeInt(id) = raw else {
        return Err(host("expected original MaterialPropertyBlock handle"));
    };
    if e.gfx()?.property_block_owners.heaps.get(id) != Some(&vm.heap.id()) {
        return Err(host("released or foreign MaterialPropertyBlock handle"));
    }
    let NativeValue::Block(data) = e.native_get(*id)? else {
        return Err(host("unexpected MaterialPropertyBlock backing"));
    };
    Ok((*id, data))
}

fn item_count(e: &Engine, id: i32) -> R<usize> {
    props::with_fields(e, id, |f, _| f.array("m_Materials").map_or(0, |m| m.len()))
}

fn block_slot(e: &Engine, id: i32, indexed: bool, arg: &[Value]) -> R<Option<i32>> {
    if !indexed {
        return Ok(Some(-1));
    }
    let [Value::I32(index)] = arg else {
        return Err(host("missing MaterialPropertyBlock material index"));
    };
    let count = item_count(e, id)?;
    if usize::try_from(*index).is_ok_and(|i| i < count) {
        return Ok(Some(*index));
    }
    // Stock logs, without changing existing values or a destination.
    e.warn(format!(
        "MaterialPropertyBlock index {index} is out of range"
    ));
    Ok(None)
}

pub(super) fn install(vm: &mut Runtime, e: &Shared) -> bool {
    if !matches!(
        e.unity_version.as_str(),
        "2023.2.22f1" | "6000.0.85f2" | "6000.7.0f1"
    ) {
        return false;
    }
    let Some((asm, _)) = vm.assemblies().find(|(_, a)| {
        a.name == "UnityEngine.CoreModule" && mono6::verified_linux_core(e, a.module_version_id)
    }) else {
        return false;
    };
    let Ok(renderer) = vm.find_type(asm, RENDERER) else {
        return false;
    };
    use Op::*;
    let spec = [
        Create,
        Destroy,
        SetFloat,
        GetFloat,
        Set(false),
        Set(true),
        Get(false),
        Get(true),
        Has,
    ];
    let mut keys = Vec::with_capacity(spec.len());
    for op in spec {
        let (owner, name, params, sig, output) = op.declaration();
        if !vm
            .find_method(asm, owner, name, params.len())
            .and_then(|m| vm.assembly(asm)?.method(m.token))
            .is_ok_and(|def| mono6::matches_call(def, &params, &output))
            || (!matches!(op, Create | Destroy)
                && vm.has_any_binding(owner, name, params.len(), true))
        {
            return false;
        }
        // The two already recognized generic lifetime leaves may have
        // been installed during a bare/earlier bind pass. Promote just
        // those exact declarations to the same-domain implementation.
        keys.push((op, MethodKey::new(owner, name, sig, true)));
    }

    for (op, key) in keys {
        let (engine, renderer) = (e.clone(), renderer.clone());
        vm.bind(key, move |vm, a| {
            let e = &engine;
            match (op, a) {
                (Create, []) => {
                    let mut g = e.gfx()?;
                    g.property_block_owners
                        .heaps
                        .try_reserve(1)
                        .map_err(|_| host("MaterialPropertyBlock owner table"))?;
                    let ptr = e.native_new(NativeValue::Block(MaterialData::default()))?;
                    g.property_block_owners.heaps.insert(ptr, vm.heap.id());
                    Ok(Some(Value::NativeInt(ptr)))
                }
                (Destroy, [raw]) => {
                    if *raw != Value::NativeInt(0) {
                        let (ptr, _) = read(e, vm, raw)?;
                        e.gfx()?.property_block_owners.heaps.remove(&ptr);
                        e.native_drop(ptr);
                    }
                    Ok(None)
                }
                (SetFloat, [raw, prop, value]) => {
                    let (ptr, mut data) = read(e, vm, raw)?;
                    let key = e.gfx()?.property_name(prop.as_i32()?);
                    data.floats.insert(key, f32_arg(value)?);
                    e.native_set(ptr, NativeValue::Block(data))?;
                    Ok(None)
                }
                (GetFloat, [raw, prop]) => {
                    let (_, data) = read(e, vm, raw)?;
                    let key = e.gfx()?.property_name(prop.as_i32()?);
                    Ok(Some(Value::F32(
                        data.floats.get(&key).copied().unwrap_or(0.0),
                    )))
                }
                (Set(_) | Get(_) | Has, [r, tail @ ..]) => {
                    let id = modern_mono::receiver(e, vm, &renderer, r)?;
                    if !matches!(
                        e.world()?.obj(id)?.class,
                        23 | super::CLASS_SKINNED_MESH_RENDERER
                    ) {
                        return Err(world::destroyed());
                    }
                    match (op, tail) {
                        (Set(index), [input, slot @ ..]) => {
                            let data = if *input == Value::NativeInt(0) {
                                None
                            } else {
                                Some(read(e, vm, input)?.1)
                            };
                            let Some(n) = block_slot(e, id, index, slot)? else {
                                return Ok(None);
                            };
                            let g = &mut *e.gfx()?;
                            g.property_block_owners
                                .remember(&mut g.property_blocks, id, n, data);
                            Ok(None)
                        }
                        (Get(index), [output, slot @ ..]) => {
                            let (ptr, _) = read(e, vm, output)?;
                            let Some(n) = block_slot(e, id, index, slot)? else {
                                return Ok(None);
                            };
                            let data = e
                                .gfx()?
                                .property_blocks
                                .get(&(id, n))
                                .map(|v| (**v).clone())
                                .unwrap_or_default();
                            e.native_set(ptr, NativeValue::Block(data))?;
                            Ok(None)
                        }
                        (Has, []) => {
                            let count = item_count(e, id)?;
                            let g = e.gfx()?;
                            let found =
                                g.property_block_owners.slots.get(&id).is_some_and(|slots| {
                                    slots.contains(&-1)
                                        || slots.iter().any(|i| *i >= 0 && (*i as usize) < count)
                                });
                            Ok(Some(Value::I32(i32::from(found))))
                        }
                        _ => Err(host("unexpected Renderer PropertyBlock ABI")),
                    }
                }
                _ => Err(host("unexpected MaterialPropertyBlock ABI")),
            }
        });
    }
    true
}
