// SPDX-License-Identifier: MPL-2.0
//! Renderer materials (shared and per-renderer instances), property blocks,
//! bounds and lightmap state; MeshFilter meshes (instanced on `mesh`
//! access, as the player does); SkinnedMeshRenderer bones, blend-shape
//! weights and local bounds.
use super::{
    on,
    material::{self, CLASS_MATERIAL},
    mesh::{self, CLASS_MESH},
    props,
    values::NativeValue,
};
use crate::managed::{self, Fields};
use crate::native::{
    Engine, R, Shared,
    gfx::{MaterialData, TexEnv},
    host, loader,
    math::{f32_arg, put},
    world::{self, Kind},
};
use crate::PPtr;
use crysirror_dotnet::clr::{Runtime, Value, metadata::TypeSig};
use glam::{Mat4, Vec2, Vec3, Vec4};

mod modern_draw_matrix;
pub(crate) use modern_draw_matrix::{draw_matrix, static_batch_range};
mod modern_lightmap;
pub(crate) use modern_lightmap::baked_atlas_st;
mod modern_mono;
mod modern_bounds;
mod modern_property_blocks;
pub(crate) use modern_property_blocks::PropertyBlockOwnership;
mod modern_sorting;
mod modern_shared_materials;
mod modern_skin_bones;
mod skin_buffers;
mod modern_skin_root;
mod legacy_property_block;
mod legacy_block_arrays55;

fn instance_ref(id: i32) -> managed::Value {
    managed::Value::PPtr(PPtr { file_id: props::INSTANCE_FILE, path_id: i64::from(id) })
}

/// Shared material ids of a renderer (`m_Materials`).
pub(crate) fn shared_materials(e: &Engine, vm: &mut Runtime, renderer: i32) -> R<Vec<Option<i32>>> {
    let (f, file) = props::component_fields(e, renderer)?;
    let mut out = Vec::new();
    for v in f.array("m_Materials").unwrap_or(&[]).to_vec() {
        let managed::Value::PPtr(p) = v else {
            out.push(None);
            continue;
        };
        let id = if p.file_id == props::INSTANCE_FILE {
            Some(p.path_id as i32)
        } else {
            match file {
                Some(file) => {
                    let w = loader::load_pptr(e, vm, file, p)?;
                    e.world()?.try_id(&w)
                }
                None => None,
            }
        };
        out.push(id);
    }
    Ok(out)
}

/// Assign Unity's built-in `Sprites-Default` material to a newly added
/// `SpriteRenderer` so `renderer.material` / `materials` are non-empty.
pub(crate) fn init_sprite_renderer_material(e: &Engine, vm: &mut Runtime, renderer: i32) -> R<()> {
    if !shared_materials(e, vm, renderer)?.is_empty() {
        return Ok(());
    }
    let existing = {
        let w = e.world()?;
        w.order.iter().copied().find(|&i| {
            w.objects
                .get(&i)
                .is_some_and(|o| o.class == CLASS_MATERIAL && o.name == "Sprites-Default")
        })
    };
    let mat_id = match existing {
        Some(id) => id,
        None => {
            let shader = material::find_shader(e, vm, "Sprites/Default")?;
            let ty = e.managed_type(vm, "UnityEngine.Material")?;
            let obj = vm.new_object(&ty)?;
            let id = material::new_asset(e, vm, obj, CLASS_MATERIAL, "Sprites-Default", Fields::default())?;
            let mut data = MaterialData {
                shader,
                ..MaterialData::default()
            };
            data.colors.insert("_Color".to_owned(), Vec4::ONE);
            e.gfx()?.materials.insert(id, data.into());
            id
        }
    };
    set_shared(e, renderer, &[Some(mat_id)])
}

pub(super) fn set_shared(e: &Engine, renderer: i32, ids: &[Option<i32>]) -> R<()> {
    let values = ids.iter().map(|id| id.map_or(managed::Value::PPtr(PPtr::default()), instance_ref)).collect();
    props::update_fields(e, renderer, |f| props::set_field(f, "m_Materials", managed::Value::Array(values)))?;
    // A replaced shared material ends the renderer's instances.
    let mut g = e.gfx()?;
    g.renderer_instances.remove(&renderer);
    Ok(())
}

/// A copy of material `src` named `<name> (Instance)`.
fn instantiate_material(e: &Engine, vm: &mut Runtime, src: i32) -> R<i32> {
    if e.world()?.obj(src)?.class == 185 {
        let src = e.world()?.wrapper(src)?;
        let cloned = super::core::clone_object(e, vm, &src, None)?;
        return e.world()?.id(&cloned);
    }
    let data = material::material(e, vm, src)?;
    let name = format!("{} (Instance)", e.world()?.obj(src)?.name);
    let ty = e.managed_type(vm, "UnityEngine.Material")?;
    let obj = vm.new_object(&ty)?;
    let id = material::new_asset(e, vm, obj, CLASS_MATERIAL, &name, Fields::default())?;
    e.gfx()?.materials.insert(id, data);
    Ok(id)
}

/// Per-renderer material instances, created on first `material(s)` access.
fn instanced(e: &Engine, vm: &mut Runtime, renderer: i32) -> R<Vec<Option<i32>>> {
    if let Some(v) = e.gfx()?.renderer_instances.get(&renderer) {
        return Ok(v.clone());
    }
    let shared = shared_materials(e, vm, renderer)?;
    let mut out = Vec::with_capacity(shared.len());
    for m in shared {
        out.push(match m {
            Some(m) => Some(instantiate_material(e, vm, m)?),
            None => None,
        });
    }
    set_shared(e, renderer, &out)?;
    e.gfx()?.renderer_instances.insert(renderer, out.clone());
    Ok(out)
}

fn material_array(e: &Engine, vm: &mut Runtime, ids: &[Option<i32>]) -> R<Value> {
    let ty = e.managed_type(vm, "UnityEngine.Material")?;
    let values = {
        let w = e.world()?;
        ids.iter().map(|&id| w.wrapper_opt(id)).collect()
    };
    Ok(Value::Object(vm.new_array(ty, values)?))
}

fn ids_of(e: &Engine, vm: &mut Runtime, array: &Value) -> R<Vec<Option<i32>>> {
    if array.is_null() {
        return Ok(Vec::new());
    }
    let values = vm.array_values(array)?;
    let w = e.world()?;
    Ok(values.iter().map(|v| w.try_id(v)).collect())
}

/// The mesh a renderer draws (MeshFilter on the same GameObject, or the
/// SkinnedMeshRenderer's own mesh).
pub(crate) fn renderer_mesh(e: &Engine, vm: &mut Runtime, renderer: i32) -> R<Option<i32>> {
    let (class, go) = {
        let w = e.world()?;
        let o = w.obj(renderer)?;
        (o.class, w.owner(renderer)?)
    };
    if class == 161 {
        let cloth = {
            let w = e.world()?;
            w.go(go)?.components.iter().copied().find(|&id| w.obj(id).is_ok_and(|o| o.class == 160))
        };
        return match cloth {
            Some(id) => props::object_id(e, vm, id, "m_Mesh"),
            None => Ok(None),
        };
    }
    if class == CLASS_SKINNED_MESH_RENDERER {
        return props::object_id(e, vm, renderer, "m_Mesh");
    }
    let filter = {
        let w = e.world()?;
        w.go(go)?.components.iter().copied().find(|&c| w.obj(c).is_ok_and(|o| o.class == CLASS_MESH_FILTER))
    };
    match filter {
        Some(f) => props::object_id(e, vm, f, "m_Mesh"),
        None => Ok(None),
    }
}

pub(crate) const CLASS_MESH_FILTER: i32 = 33;
pub(crate) const CLASS_SKINNED_MESH_RENDERER: i32 = 137;

// Older players and IL2CPP allocate directly in Engine::natives. The
// managed renderer keeps its own snapshot after the source is released.
// Modern Mono has a separate heap-checked destroy binding.
pub(crate) fn release_block(e: &Engine, ptr: isize) -> R<()> {
    if ptr == 0 {
        return Ok(());
    }
    let mut values = e.natives.lock().map_err(|_| host("native value lock"))?;
    match values.0.get(&ptr) {
        Some(NativeValue::Block(_)) => { values.0.remove(&ptr); }
        None => {}
        Some(_) => return Err(host("MaterialPropertyBlock native type mismatch")),
    }
    Ok(())
}

pub(crate) fn block_ptr(vm: &mut Runtime, this: &Value) -> R<isize> {
    match vm.get_field(this.as_object()?, "m_Ptr")? {
        Value::NativeInt(p) => Ok(p),
        _ => Err(host("MaterialPropertyBlock without native pointer")),
    }
}

pub(crate) fn block(e: &Engine, vm: &mut Runtime, this: &Value) -> R<(isize, MaterialData)> {
    let p = block_ptr(vm, this)?;
    match e.native_get(p)? {
        NativeValue::Block(b) => Ok((p, b)),
        _ => Err(host("MaterialPropertyBlock native value")),
    }
}

pub(super) fn prop_name(e: &Engine, v: &Value) -> R<String> {
    Ok(e.gfx()?.property_name(v.as_i32()?))
}

fn is_visible(e: &Engine, id: i32) -> R<bool> {
    let gfx = e.gfx()?;
    Ok(gfx.visible_world.contains(&id) || gfx.visible_sprites.contains(&id))
}

fn material_methods<'a>(
    vm: &Runtime,
    e: &Engine,
    current: &'a [&'a str],
    historical: &'a [&'a str],
) -> Vec<&'a str> {
    use crate::player::legacy3::{UNITY_35, original_main_data_engine, rigid_mesh_release};

    let mut names = current.to_vec();
    let module = if e.unity_version == UNITY_35 || rigid_mesh_release(&e.unity_version) {
        original_main_data_engine(vm, &e.unity_version)
    } else {
        crate::player::legacy5::original_stock_mesh_engine(vm, &e.unity_version).map(|profile| profile.module)
    };
    let Some(module) = module else {
        return names;
    };
    let Ok(assembly) = vm.assembly(module) else {
        return names;
    };
    let Some(material) = assembly.type_def_by_name("UnityEngine.Material") else {
        return names;
    };
    for &name in historical {
        let setter = name.starts_with("set_");
        let class = TypeSig::Class(material);
        let value = if name.ends_with('s') {
            TypeSig::SzArray(Box::new(class))
        } else {
            class
        };
        let Ok(reference) = vm.find_method(module, "UnityEngine.Renderer", name, usize::from(setter)) else {
            continue;
        };
        let Ok(method) = assembly.method(reference.token) else {
            continue;
        };
        let sig = &method.signature;
        let params = if setter { std::slice::from_ref(&value) } else { &[] };
        let result = if setter { &TypeSig::Void } else { &value };
        const NONPUBLIC_OR_STATIC_OR_ABSTRACT_OR_PINVOKE: u16 = 0x2417;
        if method.body.is_none()
            && method.flags & NONPUBLIC_OR_STATIC_OR_ABSTRACT_OR_PINVOKE == 6
            && method.impl_flags == 0x1000
            && sig.has_this
            && !sig.explicit_this
            && sig.generic_arity == 0
            && sig.sentinel.is_none()
            && sig.calling_convention == 0
            && sig.params == params
            && &sig.return_type == result
        {
            names.push(name);
        }
    }
    names
}

pub(crate) fn install(vm: &mut Runtime, e: &Shared) {
    const RE: &str = "UnityEngine.Renderer";
    modern_mono::install(vm, e);
    modern_bounds::install(vm, e);
    modern_draw_matrix::install(vm, e);
    modern_lightmap::install(vm, e);
    modern_sorting::install(vm, e);
    modern_shared_materials::install(vm, e);
    modern_skin_bones::install(vm, e);
    skin_buffers::install(vm, e);
    modern_skin_root::install(vm, e);
    on(vm, e, RE, &["get_isVisible"], 0, false, |e, _, a| {
        let id = e.world()?.id(&a[0])?;
        Ok(Some(Value::I32(i32::from(is_visible(e, id)?))))
    });
    let shared = material_methods(vm, e, &["GetSharedMaterial"], &["get_sharedMaterial"]);
    on(vm, e, RE, &shared, 0, false, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        let m = shared_materials(e, vm, id)?.first().copied().flatten();
        Ok(Some(e.world()?.wrapper_opt(m)))
    });
    on(vm, e, RE, &["GetMaterial"], 0, false, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        let m = instanced(e, vm, id)?.first().copied().flatten();
        Ok(Some(e.world()?.wrapper_opt(m)))
    });
    let shared = material_methods(vm, e, &["GetSharedMaterialArray"], &["get_sharedMaterials"]);
    on(vm, e, RE, &shared, 0, false, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        let ids = shared_materials(e, vm, id)?;
        material_array(e, vm, &ids).map(Some)
    });
    on(vm, e, RE, &["GetMaterialArray"], 0, false, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        let ids = instanced(e, vm, id)?;
        material_array(e, vm, &ids).map(Some)
    });
    for (name, instance) in [("CopySharedMaterialArray", false), ("CopyMaterialArray", true)] {
        on(vm, e, RE, &[name], 1, false, move |e, vm, a| {
            let id = e.world()?.id(&a[0])?;
            let ids = if instance { instanced(e, vm, id)? } else { shared_materials(e, vm, id)? };
            let values = {
                let w = e.world()?;
                ids.iter().map(|&m| w.wrapper_opt(m)).collect::<Vec<_>>()
            };
            let output = a[1].as_object()?;
            if matches!(vm.heap.get(output)?, crysirror_dotnet::clr::value::ObjectData::Array { .. }) {
                let material = e.managed_type(vm, "UnityEngine.Material")?;
                if vm.runtime_type(&a[1])? != vm.sz_array_type(&material)? {
                    return Err(host("expected Material[] output"));
                }
                let crysirror_dotnet::clr::value::ObjectData::Array { elements, .. } =
                    vm.heap.get_mut(output)? else { unreachable!() };
                if ids.len() > elements.len() {
                    return Err(host("Renderer material output has insufficient capacity"));
                }
                elements.write_range(0, &values)?;
            } else {
                vm.list_assign(output, values)?;
            }
            Ok(None)
        });
    }
    on(vm, e, RE, &["GetMaterialCount"], 0, false, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        Ok(Some(Value::I32(shared_materials(e, vm, id)?.len() as i32)))
    });
    let assign = material_methods(vm, e, &["SetMaterial"], &["set_material", "set_sharedMaterial"]);
    on(vm, e, RE, &assign, 1, false, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        let m = e.world()?.try_id(&a[1]);
        let mut ids = shared_materials(e, vm, id)?;
        if ids.is_empty() {
            ids.push(m);
        } else {
            ids[0] = m;
        }
        set_shared(e, id, &ids)?;
        Ok(None)
    });
    on(vm, e, RE, &["SetMaterialArray", "SetMaterialArrayImpl"], 1, false, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        let ids = ids_of(e, vm, &a[1])?;
        set_shared(e, id, &ids)?;
        Ok(None)
    });
    let assign = material_methods(vm, e, &[], &["set_materials", "set_sharedMaterials"]);
    on(vm, e, RE, &assign, 1, false, |e, vm, a| {
        if a[1].is_null() {
            e.warn("Material array is null");
            return Ok(None);
        }
        let id = e.world()?.id(&a[0])?;
        let ids = ids_of(e, vm, &a[1])?;
        set_shared(e, id, &ids)?;
        Ok(None)
    });
    // Property blocks: per renderer and optionally per material index.
    for (names, arity) in [(&["SetPropertyBlock", "Internal_SetPropertyBlock"][..], 1usize), (&["Internal_SetPropertyBlockMaterialIndex"], 2)] {
        on(vm, e, RE, names, arity, false, move |e, vm, a| {
            let id = e.world()?.id(&a[0])?;
            let index = if arity == 2 { a[2].as_i32()? } else { -1 };
            let data = if a[1].is_null() { None } else { Some(block(e, vm, &a[1])?.1) };
            let mut g = e.gfx()?;
            match data {
                Some(d) => {
                    g.property_blocks.insert((id, index), std::sync::Arc::new(d));
                }
                None => {
                    g.property_blocks.remove(&(id, index));
                }
            }
            Ok(None)
        });
    }
    for (names, arity) in [(&["GetPropertyBlock", "Internal_GetPropertyBlock"][..], 1usize), (&["Internal_GetPropertyBlockMaterialIndex"], 2)] {
        on(vm, e, RE, names, arity, false, move |e, vm, a| {
            let id = e.world()?.id(&a[0])?;
            let index = if arity == 2 { a[2].as_i32()? } else { -1 };
            let data = e.gfx()?.property_blocks.get(&(id, index)).map(|b| (**b).clone()).unwrap_or_default();
            let p = block_ptr(vm, &a[1])?;
            e.native_set(p, NativeValue::Block(data))?;
            Ok(None)
        });
    }
    on(vm, e, "UnityEngine.SpriteRenderer", &["GetSecondaryTextureProperties"], 1, false, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        let Some(sprite) = props::object_id(e, vm, id, "m_Sprite")? else { return Ok(None) };
        let textures = material::secondary(e, vm, sprite)?;
        let (p, mut data) = block(e, vm, &a[1])?;
        for (name, texture) in textures {
            let texture = e.world()?.try_id(&texture);
            data.textures.insert(name, TexEnv { texture, scale: Vec2::ONE, offset: Vec2::ZERO });
        }
        e.native_set(p, NativeValue::Block(data))?;
        Ok(None)
    });
    on(vm, e, RE, &["HasPropertyBlock"], 0, false, |e, _, a| {
        let id = e.world()?.id(&a[0])?;
        Ok(Some(Value::I32(i32::from(e.gfx()?.property_blocks.keys().any(|(r, _)| *r == id)))))
    });
    on(vm, e, RE, &["get_bounds_Injected", "INTERNAL_get_bounds"], 1, false, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        let (center, extent) = world_bounds(e, vm, id)?;
        let b = e.layouts.get(vm, "UnityEngine.Bounds")?;
        let mut s = match vm.default_value(&b.ty)? {
            Value::Struct(s) => *s,
            _ => return Err(host("Bounds layout")),
        };
        let c = e.layouts.new_vec3(vm, center)?;
        let x = e.layouts.new_vec3(vm, extent)?;
        let fields = vm.instance_fields(&b.ty)?;
        for (f, v) in fields.into_iter().zip([c, x]) {
            s.fields.insert(f, v);
        }
        put(vm, &a[1], Value::Struct(Box::new(s)))?;
        Ok(None)
    });
    on(vm, e, RE, &["GetLightmapIndex"], 1, false, |e, _, a| {
        let id = e.world()?.id(&a[0])?;
        let path = if a[1].as_i32()? == 0 { "m_LightmapIndex" } else { "m_LightmapIndexDynamic" };
        let index = props::get_num(e, id, path, 65535.0)? as i64;
        let index = if path == "m_LightmapIndexDynamic" && e.unity_version == "2017.4.24f1" {
            crate::native::realtime_gi_2017::managed_index(index)
        } else { index as i32 };
        Ok(Some(Value::I32(index)))
    });
    on(vm, e, RE, &["SetLightmapIndex"], 2, false, |e, _, a| {
        let id = e.world()?.id(&a[0])?;
        let path = if a[2].as_i32()? == 0 { "m_LightmapIndex" } else { "m_LightmapIndexDynamic" };
        let mut v = a[1].as_i32()?;
        if path == "m_LightmapIndexDynamic" && e.unity_version == "2017.4.24f1"
            && crate::native::realtime_gi_2017::managed_index(i64::from(v)) == -1 {
            v = 65535;
        }
        props::update_fields(e, id, |f| props::set_field(f, path, managed::Value::Int(i64::from(v))))?;
        Ok(None)
    });
    on(vm, e, RE, &["GetLightmapST_Injected"], 2, false, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        let path = if a[1].as_i32()? == 0 { "m_LightmapTilingOffset" } else { "m_LightmapTilingOffsetDynamic" };
        let v = props::get_floats(e, id, path, &[1.0, 1.0, 0.0, 0.0])?;
        e.layouts.put_vec4(vm, &a[2], Vec4::new(v[0], v[1], v[2], v[3]))?;
        Ok(None)
    });
    on(vm, e, RE, &["SetLightmapST_Injected"], 2, false, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        let v = e.layouts.vec4(vm, &a[1])?;
        let path = if a[2].as_i32()? == 0 { "m_LightmapTilingOffset" } else { "m_LightmapTilingOffsetDynamic" };
        props::update_fields(e, id, |f| props::set_field(f, path, managed::Value::Floats(v.to_array().to_vec())))?;
        Ok(None)
    });
    on(vm, e, RE, &["SetStaticLightmapST_Injected"], 1, false, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        let v = e.layouts.vec4(vm, &a[1])?;
        props::update_fields(e, id, |f| props::set_field(f, "m_LightmapTilingOffset", managed::Value::Floats(v.to_array().to_vec())))?;
        Ok(None)
    });
    let packed_batch = matches!(e.unity_version.as_str(), "6000.6.12f1" | "6000.7.0f1")
        && vm.assemblies().any(|(_, module)| module.name == "UnityEngine.CoreModule"
            && props::mono6::verified_linux_core(e, module.module_version_id));
    on(vm, e, RE, &["SetStaticBatchInfo"], 2, false, move |e, _, a| {
        let id = e.world()?.id(&a[0])?;
        // The native setter stores two UInt16 fields even though CIL passes Int32.
        let field = |v: i32| managed::Value::Int(if packed_batch { i64::from(v as u16) } else { v.into() });
        let mut info = managed::Fields::default();
        props::set_field(&mut info, "firstSubMesh", field(a[1].as_i32()?));
        props::set_field(&mut info, "subMeshCount", field(a[2].as_i32()?));
        props::update_fields(e, id, |f| props::set_field(f, "m_StaticBatchInfo", managed::Value::Struct(info)))?;
        Ok(None)
    });
    // Through 5.4: the combined submesh drawn for one material index.
    on(vm, e, RE, &["SetSubsetIndex"], 2, false, |e, _, a| {
        let id = e.world()?.id(&a[0])?;
        let (index, subset) = (a[1].as_i32()?.max(0) as usize, a[2].as_i32()?);
        props::update_fields(e, id, |f| {
            let mut all = f.array("m_SubsetIndices").map(<[_]>::to_vec).unwrap_or_default();
            // Materials not yet assigned keep their own submesh.
            while all.len() <= index {
                all.push(managed::Value::Int(all.len() as i64));
            }
            all[index] = managed::Value::Int(subset.into());
            props::set_field(f, "m_SubsetIndices", managed::Value::Array(all));
        })?;
        Ok(None)
    });
    super::misc_core::bind_sorting(vm, e, RE);
    props::table(vm,e,RE,&[("reflectionProbeUsage","m_ReflectionProbeUsage",props::P::Int(1))]);
    on(vm, e, RE, &["GetClosestReflectionProbesInternal"], 1, false, |e, vm, a| {
        let id=e.world()?.id(&a[0])?;
        let bounds=world_bounds(e,vm,id)?;
        closest_probes(e,vm,id,bounds,&a[1])?;
        Ok(None)
    });

    const MF: &str = "UnityEngine.MeshFilter";
    on(vm, e, MF, &["get_sharedMesh"], 0, false, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        props::get_object(e, vm, id, "m_Mesh").map(Some)
    });
    on(vm, e, MF, &["set_sharedMesh", "set_mesh"], 1, false, |e, _, a| {
        let id = e.world()?.id(&a[0])?;
        props::set_object(e, id, "m_Mesh", &a[1])?;
        Ok(None)
    });
    on(vm, e, MF, &["get_mesh"], 0, false, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        let Some(src) = props::object_id(e, vm, id, "m_Mesh")? else { return Ok(Some(Value::Null)) };
        if e.gfx()?.mesh_instances.contains(&src) {
            return Ok(Some(e.world()?.wrapper(src)?));
        }
        let data = mesh::mesh(e, src)?;
        let name = format!("{} Instance", e.world()?.obj(src)?.name);
        let ty = e.managed_type(vm, "UnityEngine.Mesh")?;
        let obj = vm.new_object(&ty)?;
        let copy = {
            let mut w = e.world()?;
            let copy = w.allocate_id(false);
            w.insert(vm, copy, obj, CLASS_MESH, ty, name, Kind::Asset(world::Asset { source: None, fields: None }))?;
            copy
        };
        {
            let mut g = e.gfx()?;
            g.store_mesh(copy, data);
            g.mesh_instances.insert(copy);
        }
        let v = e.world()?.wrapper(copy)?;
        props::set_object(e, id, "m_Mesh", &v)?;
        Ok(Some(v))
    });

    const SM: &str = "UnityEngine.SkinnedMeshRenderer";
    on(vm, e, SM, &["get_bones"], 0, false, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        let (f, file) = props::component_fields(e, id)?;
        let mut values = Vec::new();
        for v in f.array("m_Bones").unwrap_or(&[]).to_vec() {
            values.push(match (v, file) {
                (managed::Value::PPtr(p), _) if p.file_id == props::INSTANCE_FILE => e.world()?.wrapper_opt(Some(p.path_id as i32)),
                (managed::Value::PPtr(p), Some(file)) => loader::load_pptr(e, vm, file, p)?,
                _ => Value::Null,
            });
        }
        let ty = e.managed_type(vm, "UnityEngine.Transform")?;
        Ok(Some(Value::Object(vm.new_array(ty, values)?)))
    });
    on(vm, e, SM, &["set_bones"], 1, false, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        let ids = ids_of(e, vm, &a[1])?;
        let values = ids.iter().map(|b| b.map_or(managed::Value::PPtr(PPtr::default()), instance_ref)).collect();
        props::update_fields(e, id, |f| props::set_field(f, "m_Bones", managed::Value::Array(values)))?;
        Ok(None)
    });
    on(vm, e, SM, &["GetBlendShapeWeight"], 1, false, |e, _, a| {
        let id = e.world()?.id(&a[0])?;
        let i = a[1].as_i32()?.max(0) as usize;
        let (f, _) = props::component_fields(e, id)?;
        let w = props::floats(f.get("m_BlendShapeWeights"), 0).and_then(|v| v.get(i).copied()).unwrap_or(0.0);
        Ok(Some(Value::F32(w)))
    });
    on(vm, e, SM, &["SetBlendShapeWeight"], 2, false, |e, _, a| {
        let id = e.world()?.id(&a[0])?;
        let i = a[1].as_i32()?.max(0) as usize;
        let w = f32_arg(&a[2])?;
        let (f, _) = props::component_fields(e, id)?;
        let mut weights = props::floats(f.get("m_BlendShapeWeights"), 0).unwrap_or_default();
        if weights.len() <= i {
            weights.resize(i + 1, 0.0);
        }
        weights[i] = w;
        props::update_fields(e, id, |f| props::set_field(f, "m_BlendShapeWeights", managed::Value::Floats(weights)))?;
        Ok(None)
    });
    on(vm, e, SM, &["GetLocalAABB_Injected"], 1, false, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        let (f, _) = props::component_fields(e, id)?;
        let aabb = f.fields("m_AABB").cloned().unwrap_or_default();
        let c = aabb.components("m_Center").unwrap_or_else(|| vec![0.0; 3]);
        let x = aabb.components("m_Extent").unwrap_or_else(|| vec![0.0; 3]);
        let b = e.layouts.get(vm, "UnityEngine.Bounds")?;
        let mut s = match vm.default_value(&b.ty)? {
            Value::Struct(s) => *s,
            _ => return Err(host("Bounds layout")),
        };
        let cv = e.layouts.new_vec3(vm, Vec3::new(c[0], c[1], c[2]))?;
        let xv = e.layouts.new_vec3(vm, Vec3::new(x[0], x[1], x[2]))?;
        for (fh, v) in vm.instance_fields(&b.ty)?.into_iter().zip([cv, xv]) {
            s.fields.insert(fh, v);
        }
        put(vm, &a[1], Value::Struct(Box::new(s)))?;
        Ok(None)
    });
    on(vm, e, SM, &["SetLocalAABB_Injected"], 1, false, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        let v = crate::native::math::deref(vm, &a[1])?;
        let Value::Struct(s) = v else { return Ok(None) };
        let parts: Vec<Value> = s.fields.into_iter().map(|(_, v)| v).collect();
        if parts.len() == 2 {
            let c = e.layouts.vec3(vm, &parts[0])?;
            let x = e.layouts.vec3(vm, &parts[1])?;
            let aabb = Fields(vec![
                ("m_Center".into(), managed::Value::Floats(c.to_array().to_vec())),
                ("m_Extent".into(), managed::Value::Floats(x.to_array().to_vec())),
            ]);
            props::update_fields(e, id, |f| props::set_field(f, "m_AABB", managed::Value::Struct(aabb)))?;
        }
        Ok(None)
    });
    on(vm, e, SM, &["BakeMesh"], 1, false, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        let Some(src) = props::object_id(e, vm, id, "m_Mesh")? else { return Ok(None) };
        let target = e.world()?.id(&a[1])?;
        let source = mesh::mesh(e, src)?;
        let baked = crate::native::render::static_world::bake_mesh(e, vm, id, std::sync::Arc::unwrap_or_clone(source))
            .map_err(crate::native::anyhow_err)?;
        e.gfx()?.store_mesh(target, baked);
        Ok(None)
    });

    const PB: &str = "UnityEngine.MaterialPropertyBlock";
    let legacy_block = legacy_property_block::verified(vm, e);
    let typed_old_arrays = legacy_block_arrays55::verified(vm, e);
    let legacy_value_return = legacy_block && matches!(e.unity_version.as_str(),
        "5.0.4f1" | "5.1.5f1" | "5.2.5f1");
    let new_block = |e: &Engine| e.native_new(NativeValue::Block(MaterialData::default()));
    let owned_block = modern_property_blocks::install(vm, e);
    if !owned_block {
        on(vm, e, PB, &["CreateImpl"], 0, true, move |e, _, _| {
            Ok(Some(Value::NativeInt(new_block(e)?)))
        });
    }
    on(vm, e, PB, &["InitBlock"], 0, false, move |e, vm, a| {
        let p = new_block(e)?;
        vm.set_field(a[0].as_object()?, "m_Ptr", Value::NativeInt(p))?;
        Ok(None)
    });
    if !owned_block {
        on(vm, e, PB, &["DestroyImpl"], 1, true, |e, _, a| {
            let Value::NativeInt(ptr) = a[0] else {
                return Err(host("MaterialPropertyBlock.DestroyImpl expects IntPtr"));
            };
            release_block(e, ptr)?;
            Ok(None)
        });
    }
    on(vm, e, PB, &["DestroyBlock"], 0, false, move |e, vm, a| {
        if legacy_block {
            let p = block_ptr(vm, &a[0])?;
            if p != 0 {
                let _ = block(e, vm, &a[0])?;
                e.native_drop(p);
                vm.set_field(a[0].as_object()?, "m_Ptr", Value::NativeInt(0))?;
            }
        }
        Ok(None)
    });
    for arity in [0, 1] {
        on(vm, e, PB, &["Clear"], arity, false, move |e, vm, a| {
            let p = if legacy_block { block(e, vm, &a[0])?.0 } else { block_ptr(vm, &a[0])? };
            e.native_set(p, NativeValue::Block(MaterialData::default()))?;
            Ok(None)
        });
    }
    on(vm, e, PB, &["get_isEmpty"], 0, false, move |e, vm, a| {
        let (_, b) = block(e, vm, &a[0])?;
        Ok(Some(Value::I32(i32::from(b.compute_buffers.is_empty() && b.constant_buffers.is_empty() && b.floats.is_empty() && b.colors.is_empty() && b.textures.is_empty() && b.matrices.is_empty()
            && (!typed_old_arrays || b.legacy_block_arrays.is_empty())))))
    });
    let float_set: &[&str] = if legacy_block { &["SetFloat"] } else { &["SetFloatImpl"] };
    on(vm, e, PB, float_set, 2, false, move |e, vm, a| {
        let (p, mut b) = block(e, vm, &a[0])?;
        let name = prop_name(e, &a[1])?;
        let value = f32_arg(&a[2])?;
        if typed_old_arrays { legacy_block_arrays55::set_first_float(&mut b, &name, value); }
        b.floats.insert(name, value);
        e.native_set(p, NativeValue::Block(b))
            .map(|_| None)
    });
    let float_get: &[&str] = if legacy_block { &["GetFloat"] } else { &["GetFloatImpl"] };
    on(vm, e, PB, float_get, 1, false, move |e, vm, a| {
        let (_, b) = block(e, vm, &a[0])?;
        let name = prop_name(e, &a[1])?;
        let value = (if typed_old_arrays { legacy_block_arrays55::first_float(&b, &name) } else { None })
            .or_else(|| b.floats.get(&name).copied()).unwrap_or(0.0);
        Ok(Some(Value::F32(value)))
    });
    let set_vec = move |e: &Engine, vm: &mut Runtime, this: &Value, name: &Value, v: &Value, color: bool| -> R<Option<Value>> {
        let (p, mut b) = block(e, vm, this)?;
        let name = prop_name(e, name)?;
        let value = if color { Vec4::from_array(e.layouts.color(vm, v)?) } else { e.layouts.vec4(vm, v)? };
        if typed_old_arrays { legacy_block_arrays55::set_first_vector(&mut b, &name, value); }
        b.colors.insert(name, value);
        e.native_set(p, NativeValue::Block(b))?;
        Ok(None)
    };
    let get_vec = move |e: &Engine, vm: &mut Runtime, this: &Value, name: &Value, out: &Value, color: bool| -> R<Option<Value>> {
        let (_, b) = block(e, vm, this)?;
        let name = prop_name(e, name)?;
        let v = (if typed_old_arrays { legacy_block_arrays55::first_vector(&b, &name) } else { None })
            .or_else(|| b.colors.get(&name).copied()).unwrap_or(Vec4::ZERO);
        if color { e.layouts.put_color(vm, out, v.to_array())? } else { e.layouts.put_vec4(vm, out, v)? }
        Ok(None)
    };
    for (names, color) in [(&["SetVectorImpl_Injected"][..], false), (&["SetColorImpl_Injected"], true)] {
        on(vm, e, PB, names, 2, false, move |e, vm, a| set_vec(e, vm, &a[0], &a[1], &a[2], color));
    }
    let legacy_vec_set = if legacy_block {
        [(&["INTERNAL_CALL_SetVector"][..], false), (&["INTERNAL_CALL_SetColor"][..], true)]
    } else {
        [(&["INTERNAL_CALL_SetVectorImpl"][..], false), (&["INTERNAL_CALL_SetColorImpl"][..], true)]
    };
    for (names, color) in legacy_vec_set {
        on(vm, e, PB, names, 3, true, move |e, vm, a| set_vec(e, vm, &a[0], &a[1], &a[2], color));
    }
    for (names, color) in [(&["GetVectorImpl_Injected"][..], false), (&["GetColorImpl_Injected"], true)] {
        on(vm, e, PB, names, 2, false, move |e, vm, a| get_vec(e, vm, &a[0], &a[1], &a[2], color));
    }
    for (names, color) in [(&["INTERNAL_CALL_GetVectorImpl"][..], false), (&["INTERNAL_CALL_GetColorImpl"], true)] {
        on(vm, e, PB, names, 3, true, move |e, vm, a| get_vec(e, vm, &a[0], &a[1], &a[2], color));
    }
    if legacy_value_return {
        on(vm, e, PB, &["GetVector"], 1, false, |e, vm, a| {
            let (_, b) = block(e, vm, &a[0])?;
            let v = b.colors.get(&prop_name(e, &a[1])?).copied().unwrap_or(Vec4::ZERO);
            Ok(Some(e.layouts.make(vm, "UnityEngine.Vector4", &v.to_array())?))
        });
    } else if legacy_block {
        on(vm, e, PB, &["INTERNAL_CALL_GetVector"], 3, true, move |e, vm, a| get_vec(e, vm, &a[0], &a[1], &a[2], false));
    }
    let set_mat = move |e: &Engine, vm: &mut Runtime, this: &Value, name: &Value, v: &Value| -> R<Option<Value>> {
        let (p, mut b) = block(e, vm, this)?;
        let name = prop_name(e, name)?;
        let m = e.layouts.mat4(vm, v)?;
        if typed_old_arrays { legacy_block_arrays55::set_first_matrix(&mut b, &name, m); }
        b.matrices.insert(name, m);
        e.native_set(p, NativeValue::Block(b))?;
        Ok(None)
    };
    on(vm, e, PB, &["SetMatrixImpl_Injected"], 2, false, move |e, vm, a| set_mat(e, vm, &a[0], &a[1], &a[2]));
    let matrix_set: &[&str] = if legacy_block { &["INTERNAL_CALL_SetMatrix"] } else { &["INTERNAL_CALL_SetMatrixImpl"] };
    on(vm, e, PB, matrix_set, 3, true, move |e, vm, a| set_mat(e, vm, &a[0], &a[1], &a[2]));
    let get_mat = move |e: &Engine, vm: &mut Runtime, this: &Value, name: &Value, out: &Value| -> R<Option<Value>> {
        let (_, b) = block(e, vm, this)?;
        let name = prop_name(e, name)?;
        let m = (if typed_old_arrays { legacy_block_arrays55::first_matrix(&b, &name) } else { None })
            .or_else(|| b.matrices.get(&name).copied()).unwrap_or(Mat4::IDENTITY);
        e.layouts.put_mat4(vm, out, m)?;
        Ok(None)
    };
    on(vm, e, PB, &["GetMatrixImpl_Injected"], 2, false, move |e, vm, a| get_mat(e, vm, &a[0], &a[1], &a[2]));
    if legacy_value_return {
        on(vm, e, PB, &["GetMatrix"], 1, false, |e, vm, a| {
            let (_, b) = block(e, vm, &a[0])?;
            let m = b.matrices.get(&prop_name(e, &a[1])?).copied().unwrap_or(Mat4::IDENTITY);
            Ok(Some(e.layouts.make(vm, "UnityEngine.Matrix4x4", &m.to_cols_array())?))
        });
    } else {
        let names: &[&str] = if legacy_block { &["INTERNAL_CALL_GetMatrix"] } else { &["INTERNAL_CALL_GetMatrixImpl"] };
        on(vm, e, PB, names, 3, true, move |e, vm, a| get_mat(e, vm, &a[0], &a[1], &a[2]));
    }
    let tex_set: &[&str] = if legacy_block { &["SetTexture"] } else { &["SetTextureImpl"] };
    on(vm, e, PB, tex_set, 2, false, |e, vm, a| {
        let (p, mut b) = block(e, vm, &a[0])?;
        let t = e.world()?.try_id(&a[2]);
        b.textures.insert(prop_name(e, &a[1])?, TexEnv { texture: t, scale: Vec2::ONE, offset: Vec2::ZERO });
        e.native_set(p, NativeValue::Block(b))?;
        Ok(None)
    });
    on(vm, e, PB, &["SetRenderTextureImpl"], 3, false, |e, vm, a| {
        material::color_element(a[3].as_i32()?)?;
        let (p, mut b) = block(e, vm, &a[0])?;
        let t = e.world()?.try_id(&a[2]);
        b.textures.insert(prop_name(e, &a[1])?, TexEnv { texture: t, scale: Vec2::ONE, offset: Vec2::ZERO });
        e.native_set(p, NativeValue::Block(b))?;
        Ok(None)
    });
    let tex_get: &[&str] = if legacy_block { &["GetTexture"] } else { &["GetTextureImpl"] };
    on(vm, e, PB, tex_get, 1, false, |e, vm, a| {
        let (_, b) = block(e, vm, &a[0])?;
        let t = b.textures.get(&prop_name(e, &a[1])?).and_then(|t| t.texture);
        Ok(Some(e.world()?.wrapper_opt(t)))
    });
    if typed_old_arrays {
        legacy_block_arrays55::install(vm, e);
    } else {
        install_arrays(vm, e, PB, ArrayOwner::Block);
    }
    install_arrays(vm, e, "UnityEngine.Material", ArrayOwner::Material);
    // In 5.4.6f3 (37bca0) a null/disposed buffer writes an explicit
    // zero buffer ID to the property sheet, overriding inherited values.
    let buffer_set: &[&str] = if legacy_block { &["SetBuffer"] } else { &["SetBufferImpl"] };
    on(vm, e, PB, buffer_set, 2, false, |e, vm, a| {
        let (p, mut data) = block(e, vm, &a[0])?;
        data.compute_buffers.insert(a[1].as_i32()?, super::compute::binding_id(e, vm, &a[2])?);
        e.native_set(p, NativeValue::Block(data))?;
        Ok(None)
    });
    on(vm, e, PB, &["SetConstantBufferImpl"], 4, false, |e, vm, a| {
        let (p, mut data) = block(e, vm, &a[0])?;
        data.constant_buffers.insert(prop_name(e, &a[1])?, super::compute::constant_range(e, vm, &a[2], &a[3], &a[4])?);
        e.native_set(p, NativeValue::Block(data))?;
        Ok(None)
    });
    // (block, source array, source start, destination start, count): the
    // per-instance probe arrays instanced shaders read.
    fn copy_rows(e: &Engine, vm: &mut Runtime, block_v: &Value, name: &str, dest: usize, rows: &[[f32; 4]]) -> R<()> {
        let mut flat = array_get(e, vm, ArrayOwner::Block, block_v, name)?;
        let need = (dest + rows.len()) * 4;
        if flat.len() < need {
            flat.resize(need, 0.0);
        }
        for (k, r) in rows.iter().enumerate() {
            flat[(dest + k) * 4..(dest + k) * 4 + 4].copy_from_slice(r);
        }
        array_set(e, vm, ArrayOwner::Block, block_v, name.to_owned(), flat)
    }
    fn range(vm: &Runtime, a: &[Value]) -> R<(Vec<Value>, usize)> {
        let items = if a[1].is_null() { Vec::new() } else { vm.array_values(&a[1])? };
        let (from, dest, count) = (a[2].as_i32()?.max(0) as usize, a[3].as_i32()?.max(0) as usize, a[4].as_i32()?.max(0) as usize);
        let picked = items.get(from..from.saturating_add(count)).ok_or_else(|| host("probe array range out of bounds"))?.to_vec();
        Ok((picked, dest))
    }
    on(vm, e, PB, &["Internal_CopySHCoefficientArraysFrom"], 5, true, |e, vm, a| {
        let (items, dest) = range(vm, a)?;
        let consts: Vec<[[f32; 4]; 7]> = items.iter().map(|v| super::sh::read(vm, v).map(|s| super::sh::shader_constants(&s))).collect::<R<_>>()?;
        for (k, name) in ["unity_SHArArray", "unity_SHAgArray", "unity_SHAbArray", "unity_SHBrArray", "unity_SHBgArray", "unity_SHBbArray", "unity_SHCArray"].iter().enumerate() {
            let rows: Vec<[f32; 4]> = consts.iter().map(|c| c[k]).collect();
            copy_rows(e, vm, &a[0], name, dest, &rows)?;
        }
        Ok(None)
    });
    on(vm, e, PB, &["Internal_CopyProbeOcclusionArrayFrom"], 5, true, |e, vm, a| {
        let (items, dest) = range(vm, a)?;
        let rows: Vec<[f32; 4]> = items.iter().map(|v| e.layouts.read(vm, "UnityEngine.Vector4", v).map(|f| [f[0], f[1], f[2], f[3]])).collect::<R<_>>()?;
        copy_rows(e, vm, &a[0], "unity_ProbesOcclusionArray", dest, &rows)
            .map(|_| None)
    });
}

/// Local-space bounds (center, extents) of a `SpriteRenderer` (class 212).
pub(crate) fn sprite_renderer_local_bounds(
    e: &Engine,
    vm: &mut Runtime,
    renderer: i32,
) -> R<Option<(Vec3, Vec3)>> {
    if let Some(bounds) = e.gfx()?.sprites.bounds(renderer) { return Ok(Some(bounds)); }
    let Some(sid) = props::object_id(e, vm, renderer, "m_Sprite")? else {
        return Ok(None);
    };
    let s = material::sprite(e, vm, sid)?;
    if s.ppu <= 0.0 {
        return Ok(None);
    }
    let mode = props::get_num(e, renderer, "m_DrawMode", 0.0)? as i32;
    let (w, h) = if mode == 0 {
        (s.rect[2] / s.ppu, s.rect[3] / s.ppu)
    } else {
        let sz = props::get_floats(e, renderer, "m_Size", &[s.rect[2] / s.ppu, s.rect[3] / s.ppu])?;
        (sz[0], sz[1])
    };
    let size = Vec3::new(w, h, 0.2);
    let mut center = Vec3::new((0.5 - s.pivot.x) * size.x, (0.5 - s.pivot.y) * size.y, 0.0);
    if mode == 0 && super::sprite_data::modern_flip::supported(e, vm) {
        let (flip_x, flip_y) = props::with_fields(e, renderer, |f, _| {
            super::sprite_data::modern_flip::axes(f)
        })?;
        if flip_x { center.x = -center.x; }
        if flip_y { center.y = -center.y; }
    }
    Ok(Some((center, size * 0.5)))
}

pub(super) fn closest_probes(
    e: &Engine,
    vm: &mut Runtime,
    id: i32,
    (center, extent): (Vec3, Vec3),
    list: &Value,
) -> R<()> {
    use crate::native::render::static_world::programs::reflections::Reflections;
    let usage = props::get_num(e, id, "m_ReflectionProbeUsage", 1.)? as i64;
    let set = Reflections::read(e, vm).map_err(crate::native::anyhow_err)?;
    let b = set.select(usage, center, extent);
    let mut result = Vec::new();
    for (sample, weight) in [(b.first, b.weight), (b.second, 1. - b.weight)] {
        let Some(probe) = sample.probe.filter(|_| weight > 0.) else {
            continue;
        };
        let component = e.world()?.wrapper(probe)?;
        result.push(super::text::make_struct(
            e,
            vm,
            "UnityEngine.Rendering.ReflectionProbeBlendInfo",
            &[("probe", component), ("weight", Value::F32(weight))],
        )?);
    }
    vm.list_assign(list.as_object()?, result)?;
    Ok(())
}

type BoundsPair = (Vec3, Vec3);

#[derive(Clone, Copy, Default)]
pub(crate) struct BoundsOverrides {
    pub(super) local: Option<BoundsPair>,
    pub(super) world: Option<BoundsPair>,
}

pub(crate) fn local_bounds(e: &Engine, vm: &mut Runtime, renderer: i32) -> R<BoundsPair> {
    let own = e.gfx()?.renderer_bounds.get(&renderer).and_then(|b| b.local);
    own.map_or_else(|| default_local_bounds(e, vm, renderer), Ok)
}

/// Set or, with `None`, reset one override.
pub(crate) fn override_bounds(e: &Engine, renderer: i32, world: bool, bounds: Option<BoundsPair>) -> R<()> {
    let mut gfx = e.gfx()?;
    let state = gfx.renderer_bounds.entry(renderer).or_default();
    *(if world { &mut state.world } else { &mut state.local }) = bounds;
    if state.world.is_none() && state.local.is_none() {
        gfx.renderer_bounds.remove(&renderer);
    }
    Ok(())
}

pub(crate) fn store_block(e: &Engine, handle: isize, data: MaterialData) -> R<()> {
    e.native_set(handle, NativeValue::Block(data))
}

/// World override wins; local override still follows the transform.
pub(crate) fn world_bounds_override(e: &Engine, renderer: i32) -> R<Option<BoundsPair>> {
    let f = e.gfx()?.renderer_bounds.get(&renderer).copied().unwrap_or_default();
    if let Some(bounds) = f.world {
        return Ok(Some(bounds));
    }
    f.local.map(|bounds| transform_bounds(e, renderer, bounds)).transpose()
}

pub(crate) fn world_bounds(e: &Engine, vm: &mut Runtime, renderer: i32) -> R<BoundsPair> {
    if let Some(bounds) = world_bounds_override(e, renderer)? {
        return Ok(bounds);
    }
    let local = default_local_bounds(e, vm, renderer)?;
    transform_bounds(e, renderer, local)
}

/// Default local-space geometry bounds used by the existing render paths.
fn default_local_bounds(e: &Engine, vm: &mut Runtime, renderer: i32) -> R<BoundsPair> {
    let (class, text_mesh) = {
        let w = e.world()?;
        let class = w.obj(renderer)?.class;
        let tm = if class == 23 {
            w.owner(renderer)
                .ok()
                .and_then(|go| w.go(go).ok())
                .and_then(|go| {
                    go.components
                        .iter()
                        .copied()
                        .find(|&cid| w.objects.get(&cid).is_some_and(|o| o.class == 102))
                })
        } else {
            None
        };
        (class, tm)
    };
    Ok(if class == 212 {
        sprite_renderer_local_bounds(e, vm, renderer)?.unwrap_or((Vec3::ZERO, Vec3::ZERO))
    } else if class == super::tilemap::CLASS_RENDERER {
        super::tilemap::present::local_bounds(e, vm, renderer)?.unwrap_or((Vec3::ZERO, Vec3::ZERO))
    } else if let Some(m) = renderer_mesh(e, vm, renderer)? {
        mesh::mesh(e, m)?.bounds
    } else if let Some(tm) = text_mesh {
        super::text::text_mesh_local_bounds(e, vm, tm)?.unwrap_or((Vec3::ZERO, Vec3::ZERO))
    } else {
        (Vec3::ZERO, Vec3::ZERO)
    })
}

fn transform_bounds(e: &Engine, renderer: i32, local: BoundsPair) -> R<BoundsPair> {
    let matrix = {
        let w = e.world()?;
        let go = w.owner(renderer)?;
        w.world_matrix(w.transform_of(go)?)?
    };
    let (c, x) = local;
    let center = matrix.transform_point3(c);
    let axes = [matrix.x_axis.truncate().abs(), matrix.y_axis.truncate().abs(), matrix.z_axis.truncate().abs()];
    let extent = axes[0] * x.x + axes[1] * x.y + axes[2] * x.z;
    Ok((center, extent))
}

#[derive(Clone, Copy)]
enum ArrayOwner {
    Material,
    Block,
}

fn array_get(e: &Engine, vm: &mut Runtime, owner: ArrayOwner, this: &Value, name: &str) -> R<Vec<f32>> {
    let data = match owner {
        ArrayOwner::Material => { let id=e.world()?.id(this)?; super::material::material(e,vm,id)? },
        ArrayOwner::Block => std::sync::Arc::new(block(e, vm, this)?.1),
    };
    Ok(data.arrays.get(name).cloned().unwrap_or_default())
}

fn array_set(e: &Engine, vm: &mut Runtime, owner: ArrayOwner, this: &Value, name: String, values: Vec<f32>) -> R<()> {
    match owner {
        ArrayOwner::Material => {
            let id = e.world()?.id(this)?;
            super::material::update_material(e, vm, id, |m| {
                m.arrays.insert(name, values);
            })
        }
        ArrayOwner::Block => {
            let (p, mut b) = block(e, vm, this)?;
            b.arrays.insert(name, values);
            e.native_set(p, NativeValue::Block(b))
        }
    }
}

/// Float, vector and matrix array properties of materials and blocks.
/// Unity fixes an array's size on first assignment; later sets are clamped.
fn install_arrays(vm: &mut Runtime, e: &Shared, ty: &'static str, owner: ArrayOwner) {
    const KINDS: [(&str, &str, usize); 4] = [("Float", "System.Single", 1), ("Vector", "UnityEngine.Vector4", 4), ("Color", "UnityEngine.Color", 4), ("Matrix", "UnityEngine.Matrix4x4", 16)];
    fn element_values(e: &Engine, vm: &mut Runtime, element: &str, width: usize, flat: &[f32]) -> R<Vec<Value>> {
        flat.chunks_exact(width).map(|c| if width == 1 { Ok(Value::F32(c[0])) } else { e.layouts.make(vm, element, c) }).collect()
    }
    fn element_type(e: &Engine, vm: &mut Runtime, element: &str) -> R<crysirror_dotnet::clr::TypeHandle> {
        if element == "System.Single" { Ok(vm.builtin(element)) } else { e.managed_type(vm, element) }
    }
    for (kind, element, width) in KINDS {
        let set: &'static str = Box::leak(format!("Set{kind}ArrayImpl").into_boxed_str());
        on(vm, e, ty, &[set], 3, false, move |e, vm, a| {
            let name = prop_name(e, &a[1])?;
            let count = a[3].as_i32()?.max(0) as usize;
            let items = if a[2].is_null() { Vec::new() } else { vm.array_values(&a[2])? };
            let mut flat = Vec::with_capacity(count.min(items.len()) * width);
            for v in items.iter().take(count) {
                if width == 1 { flat.push(f32_arg(v)?) } else { flat.extend(e.layouts.read(vm, element, v)?) }
            }
            let old = array_get(e, vm, owner, &a[0], &name)?;
            if !old.is_empty() {
                material::fix_array_length(&mut flat,&old);
            }
            array_set(e, vm, owner, &a[0], name, flat)?;
            Ok(None)
        });
        let count: &'static str = Box::leak(format!("Get{kind}ArrayCountImpl").into_boxed_str());
        on(vm, e, ty, &[count], 1, false, move |e, vm, a| {
            let name = prop_name(e, &a[1])?;
            Ok(Some(Value::I32((array_get(e, vm, owner, &a[0], &name)?.len() / width) as i32)))
        });
        let get: &'static str = Box::leak(format!("Get{kind}ArrayImpl").into_boxed_str());
        on(vm, e, ty, &[get], 1, false, move |e, vm, a| {
            let name = prop_name(e, &a[1])?;
            let flat = array_get(e, vm, owner, &a[0], &name)?;
            if flat.is_empty() {
                return Ok(Some(Value::Null));
            }
            let values = element_values(e, vm, element, width, &flat)?;
            let ty = element_type(e, vm, element)?;
            Ok(Some(Value::Object(vm.new_array(ty, values)?)))
        });
        let lists: [&'static str; 2] = [Box::leak(format!("Get{kind}ArrayImplList").into_boxed_str()), Box::leak(format!("Extract{kind}ArrayImpl").into_boxed_str())];
        on(vm, e, ty, &lists, 2, false, move |e, vm, a| {
            let name = prop_name(e, &a[1])?;
            let flat = array_get(e, vm, owner, &a[0], &name)?;
            let values = element_values(e, vm, element, width, &flat)?;
            match &a[2] {
                Value::Object(l) => vm.list_assign(*l, values)?,
                // 2017: `out T[]`, null when unset.
                out @ Value::ByRef(_) => {
                    let v = if values.is_empty() {
                        Value::Null
                    } else {
                        let ty = element_type(e, vm, element)?;
                        Value::Object(vm.new_array(ty, values)?)
                    };
                    crate::native::math::put(vm, out, v)?;
                }
                _ => {}
            }
            Ok(None)
        });
    }
}

#[test]
#[ignore = "UNITY_FRAMEWORK_DIR and UNITY_FRAMEWORK_VERSION for Linux Mono 2020 to 2022"]
fn original_renderer_copy_material_destinations() -> anyhow::Result<()> {
    const RE: &str = "UnityEngine.Renderer";
    let dir = std::path::PathBuf::from(std::env::var("UNITY_FRAMEWORK_DIR")?);
    let version = std::env::var("UNITY_FRAMEWORK_VERSION")?;
    let mut vm = Runtime::with_game_config(Default::default());
    let core = vm.load_assembly(&std::fs::read(dir.join("UnityEngine.CoreModule.dll"))?)?;
    let e = crate::native::session::empty_engine_for_target(&version, [64, 64], Some(24));
    crate::native::bind::install(&mut vm, &e);
    let scene = e.world()?.new_scene("Materials", "Materials.unity", 0);
    e.world()?.active_scene = scene;
    let go = super::core::create_game_object(&e, &mut vm, None, "Mesh", false)?;
    let ty = vm.find_type(core, "UnityEngine.MeshRenderer")?;
    let id = super::core::add_component(&e, &mut vm, go, &ty)?;
    let renderer = e.world()?.wrapper(id)?;
    let material = vm.find_type(core, "UnityEngine.Material")?;
    let mut make = |name| -> anyhow::Result<_> {
        let obj = vm.new_object(&material)?;
        let key = material::new_asset(&e, &mut vm, obj, CLASS_MATERIAL, name, Fields::default())?;
        e.gfx()?.materials.insert(key, MaterialData::default().into());
        Ok((key, Value::Object(obj)))
    };
    let (a, left) = make("first")?;
    let (b, right) = make("last")?;
    set_shared(&e, id, &[Some(a), None, Some(b)])?;
    let shared = vm.find_method(core, RE, "CopySharedMaterialArray", 1)?;
    let copy = vm.find_method(core, RE, "CopyMaterialArray", 1)?;
    let short = Value::Object(vm.new_array(material.clone(), vec![right.clone()])?);
    assert!(vm.invoke(shared.clone(), &[renderer.clone(), short.clone()]).is_err());
    assert_eq!(vm.array_values(&short)?, [right.clone()]);
    let out = Value::Object(vm.new_array(material, vec![left.clone(); 4])?);
    let args = [renderer, out.clone()];
    vm.invoke(shared, &args)?;
    assert_eq!(vm.array_values(&out)?, [left.clone(), Value::Null, right.clone(), left.clone()]);
    vm.invoke(copy.clone(), &args)?;
    let cloned = vm.array_values(&out)?;
    assert_ne!(cloned[0], left);
    assert!(!cloned[0].is_null());
    assert_eq!(cloned[1], Value::Null);
    assert_ne!(cloned[2], right);
    assert!(!cloned[2].is_null());
    assert_eq!(cloned[3], left);
    vm.invoke(copy, &args)?;
    assert_eq!(vm.array_values(&out)?, cloned);
    Ok(())
}
