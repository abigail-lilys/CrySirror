// SPDX-License-Identifier: MPL-2.0
//! Shader and Material introspection over the serialized ShaderLab form:
//! declared properties, passes, tags, dependencies and pass enables, plus
//! the global shader state scripts read back (matrices, arrays, buffers,
//! LOD and render-pipeline name) and the built-in default materials.
//!
//! Shader tag ids come from a process-wide name registry (id 0 is the empty
//! tag, `ShaderTagId.none`). Material CRCs are a hash of the material's
//! shader, values and keywords: equal materials have equal CRCs; the value
//! itself is this implementation's, not Unity's.
use super::*;
use crate::native::bind::compute;
use crate::shader::ShaderInfo;
use glam::Mat4;
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};

#[derive(Default)]
struct State {
    tags: Vec<String>,
    tag_ids: HashMap<String, i32>,
    override_tags: HashMap<i32, HashMap<String, String>>,
    disabled_passes: HashMap<i32, HashSet<String>>,
    global_lod: Option<i32>,
    render_pipeline: String,
    defaults: HashMap<&'static str, Option<i32>>,
}

fn state() -> R<std::sync::MutexGuard<'static, State>> {
    static STATE: std::sync::OnceLock<Mutex<State>> = std::sync::OnceLock::new();
    STATE.get_or_init(Default::default).lock().map_err(|_| host("shader state lock"))
}

/// `Shader.globalRenderPipeline`: the names sub-shaders of the running
/// pipeline carry, comma-separated.
pub(crate) fn render_pipeline_tag() -> R<String> {
    Ok(state()?.render_pipeline.clone())
}

pub(crate) fn tag_id(name: &str) -> R<i32> {
    let mut s = state()?;
    if s.tags.is_empty() {
        s.tags.push(String::new());
        s.tag_ids.insert(String::new(), 0);
    }
    if let Some(&id) = s.tag_ids.get(name) {
        return Ok(id);
    }
    let id = s.tags.len() as i32;
    s.tags.push(name.to_owned());
    s.tag_ids.insert(name.to_owned(), id);
    Ok(id)
}

pub(crate) fn render_type_tag(id: i32) -> R<String> {
    if id == 0 { return Ok(String::new()); }
    state()?.tags.get(id as usize).cloned().ok_or_else(|| host("invalid shader render-type tag"))
}

/// A material's value for an upper-case tag of its first sub-shader, or
/// with `pass` of the first pass that has it.
pub(crate) fn shader_tag(e: &Engine, vm: &mut Runtime, material: i32, tag: &str, pass: bool) -> R<Option<String>> {
    if !pass && let Some(v) = state()?.override_tags.get(&material).and_then(|t| t.get(tag)) {
        return Ok(Some(v.clone()));
    }
    let Some(shader) = super::material(e, vm, material)?.shader else { return Ok(None) };
    let s = info(e, shader)?;
    let Some(sub) = s.sub_shaders.first() else { return Ok(None) };
    if pass {
        return Ok(sub.passes.iter().find_map(|p| p.tags.get(tag).or_else(|| p.state.tags.get(tag))).cloned());
    }
    Ok(sub.tags.get(tag).cloned())
}

/// The parsed form of a Shader object (cached per object).
pub(crate) fn info(e: &Engine, shader: i32) -> R<Arc<ShaderInfo>> {
    if let Some(i) = e.gfx()?.parsed_shaders.get(&shader) {
        return Ok(i.clone());
    }
    let (parsed, original) = {
        let w = e.world()?;
        let Kind::Asset(asset) = &w.obj(shader)?.kind else { return Err(host("not a shader asset")); };
        let parsed = asset.fields.as_ref().filter(|f| f.fields("m_ParsedForm").is_some()).map(ShaderInfo::decode);
        (parsed, asset.source)
    };
    let parsed = match (parsed, original) {
        (Some(info), _) => info.map_err(anyhow_err)?,
        (None, Some(source)) => {
            let fields = e.files()?.decode(source).map_err(anyhow_err)?;
            ShaderInfo::decode(&fields).map_err(anyhow_err)?
        }
        _ => return Err(host("Shader.m_ParsedForm")),
    };
    let parsed = Arc::new(parsed);
    e.gfx()?.parsed_shaders.insert(shader, parsed.clone());
    Ok(parsed)
}

fn shader_of(e: &Engine, v: &Value) -> R<Arc<ShaderInfo>> {
    let id = e.world()?.id(v)?;
    info(e, id)
}

fn material_shader(e: &Engine, vm: &mut Runtime, v: &Value) -> R<Option<Arc<ShaderInfo>>> {
    let id = e.world()?.id(v)?;
    match material(e, vm, id)?.shader {
        Some(s) => info(e, s).map(Some),
        None => Ok(None),
    }
}

fn property<'a>(s: &'a ShaderInfo, index: &Value) -> R<&'a crate::shader::Property> {
    let i = index.as_i32()?;
    usize::try_from(i).ok().and_then(|i| s.properties.get(i)).ok_or_else(|| host(format!("shader property index {i} out of range")))
}

/// Passes of the first sub-shader (the one a desktop D3D11 player runs).
fn passes(s: &ShaderInfo) -> &[crate::shader::Pass] {
    s.sub_shaders.first().map_or(&[], |ss| &ss.passes)
}

fn global_name(e: &Engine, v: &Value) -> R<String> {
    Ok(e.gfx()?.property_name(v.as_i32()?))
}

/// A built-in material by name, from the player's built-in resources.
fn default_material(e: &Engine, vm: &mut Runtime, name: &'static str) -> R<Option<Value>> {
    if let Some(found) = state()?.defaults.get(name).copied() {
        return Ok(Some(e.world()?.wrapper_opt(found)));
    }
    let mut found = None;
    'files: for file in ["resources/unity_builtin_extra", "library/unity default resources"] {
        let Ok(index) = e.files()?.player_file(file) else { continue };
        let ids: Vec<i64> = e.files()?.files[index].file.objects.iter().filter(|o| o.class_id == 21).map(|o| o.path_id).collect();
        for pid in ids {
            let n = e.files()?.decode(crate::native::assets::Source { file: index, path_id: pid }).ok().and_then(|f| f.string("m_Name").map(str::to_owned));
            if n.as_deref() == Some(name) {
                let v = loader::load_pptr(e, vm, index, crate::PPtr { file_id: 0, path_id: pid })?;
                found = e.world()?.try_id(&v);
                break 'files;
            }
        }
    }
    if found.is_none() {
        e.warn(format!("built-in material {name} is not in this player's resources"));
    }
    state()?.defaults.insert(name, found);
    Ok(Some(e.world()?.wrapper_opt(found)))
}

/// Flat components of a global array (floats, vectors or matrices).
const ARRAY_KINDS: [(&str, &str, usize); 3] = [("Float", "System.Single", 1), ("Vector", "UnityEngine.Vector4", 4), ("Matrix", "UnityEngine.Matrix4x4", 16)];

fn array_values(e: &Engine, vm: &mut Runtime, element: &str, width: usize, flat: &[f32]) -> R<Vec<Value>> {
    flat.chunks_exact(width).map(|c| if width == 1 { Ok(Value::F32(c[0])) } else { e.layouts.make(vm, element, c) }).collect()
}

fn array_type(e: &Engine, vm: &mut Runtime, element: &str) -> R<crysirror_dotnet::clr::TypeHandle> {
    if element == "System.Single" { Ok(vm.builtin(element)) } else { e.managed_type(vm, element) }
}

fn crc(m: &MaterialData) -> i32 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    m.shader.hash(&mut h);
    let mut floats: Vec<_> = m.floats.iter().map(|(k, v)| (k.clone(), v.to_bits())).collect();
    floats.sort();
    floats.hash(&mut h);
    let mut colors: Vec<_> = m.colors.iter().map(|(k, v)| (k.clone(), v.to_array().map(f32::to_bits))).collect();
    colors.sort();
    colors.hash(&mut h);
    let mut textures: Vec<_> = m.textures.iter().map(|(k, t)| (k.clone(), t.texture, t.scale.to_array().map(f32::to_bits), t.offset.to_array().map(f32::to_bits))).collect();
    textures.sort();
    textures.hash(&mut h);
    let mut keywords = m.keywords.clone();
    keywords.sort();
    keywords.hash(&mut h);
    m.render_queue.hash(&mut h);
    let v = h.finish();
    (v ^ (v >> 32)) as i32
}

pub(super) fn install(vm: &mut Runtime, e: &Shared) {
    const SH: &str = "UnityEngine.Shader";
    on(vm, e, SH, &["GetPropertyCount"], 0, false, |e, _, a| Ok(Some(Value::I32(shader_of(e, &a[0])?.properties.len() as i32))));
    on(vm, e, SH, &["FindPropertyIndex"], 1, false, |e, vm, a| {
        let name = text(vm, &a[1])?;
        let s = shader_of(e, &a[0])?;
        Ok(Some(Value::I32(s.properties.iter().position(|p| p.name == name).map_or(-1, |i| i as i32))))
    });
    on(vm, e, SH, &["GetPropertyName"], 2, true, |e, vm, a| {
        let s = shader_of(e, &a[0])?;
        e.string(vm, &property(&s, &a[1])?.name)
    });
    on(vm, e, SH, &["GetPropertyNameId"], 2, true, |e, _, a| {
        let s = shader_of(e, &a[0])?;
        let name = property(&s, &a[1])?.name.clone();
        Ok(Some(Value::I32(e.gfx()?.property_id(&name))))
    });
    on(vm, e, SH, &["GetPropertyDescription"], 2, true, |e, vm, a| {
        let s = shader_of(e, &a[0])?;
        e.string(vm, &property(&s, &a[1])?.description)
    });
    on(vm, e, SH, &["GetPropertyAttributes"], 2, true, |e, vm, a| {
        let s = shader_of(e, &a[0])?;
        let attrs = property(&s, &a[1])?.attributes.clone();
        Ok(Some(crate::player_bindings::string_array(vm, attrs.into_iter())?))
    });
    on(vm, e, SH, &["GetPropertyType"], 2, true, |e, _, a| {
        let s = shader_of(e, &a[0])?;
        Ok(Some(Value::I32(property(&s, &a[1])?.ty as i32)))
    });
    on(vm, e, SH, &["GetPropertyFlags"], 2, true, |e, _, a| {
        let s = shader_of(e, &a[0])?;
        Ok(Some(Value::I32(property(&s, &a[1])?.flags as i32)))
    });
    on(vm, e, SH, &["GetPropertyDefaultValue_Injected"], 3, true, |e, vm, a| {
        let s = shader_of(e, &a[0])?;
        let d = property(&s, &a[1])?.default;
        e.layouts.put_vec4(vm, &a[2], Vec4::from(d))?;
        Ok(None)
    });
    on(vm, e, SH, &["GetPropertyTextureDefaultName"], 2, true, |e, vm, a| {
        let s = shader_of(e, &a[0])?;
        e.string(vm, &property(&s, &a[1])?.texture_default)
    });
    on(vm, e, SH, &["GetPropertyTextureDimension"], 2, true, |e, _, a| {
        let s = shader_of(e, &a[0])?;
        Ok(Some(Value::I32(property(&s, &a[1])?.texture_dim as i32)))
    });
    on(vm, e, SH, &["get_passCount"], 0, false, |e, _, a| Ok(Some(Value::I32({ let s = shader_of(e, &a[0])?; passes(&s).len() } as i32))));
    on(vm, e, SH, &["Internal_FindPassTagValue"], 2, false, |e, _, a| {
        let s = shader_of(e, &a[0])?;
        let pass = a[1].as_i32()?;
        let tag = state()?.tags.get(a[2].as_i32()? as usize).cloned().unwrap_or_default();
        let value = usize::try_from(pass).ok().and_then(|p| passes(&s).get(p)).and_then(|p| p.tags.get(&tag).or_else(|| p.state.tags.get(&tag)).cloned());
        Ok(Some(Value::I32(match value { Some(v) => tag_id(&v)?, None => 0 })))
    });
    on(vm, e, SH, &["GetDependency"], 1, false, |e, vm, a| {
        let s = shader_of(e, &a[0])?;
        let name = text(vm, &a[1])?;
        let Some((_, target)) = s.dependencies.iter().find(|(n, _)| *n == name) else { return Ok(Some(Value::Null)) };
        let target = target.clone();
        let found = find_shader(e, vm, &target)?;
        Ok(Some(e.world()?.wrapper_opt(found)))
    });
    // DisableBatching tag of the sub-shader: False 0, True 1, LODFading 2.
    on(vm, e, SH, &["get_disableBatching"], 0, false, |e, _, a| {
        let s = shader_of(e, &a[0])?;
        let tag = s.sub_shaders.first().and_then(|ss| ss.tags.get("DisableBatching")).map(|t| t.to_ascii_lowercase());
        Ok(Some(Value::I32(match tag.as_deref() { Some("true") => 1, Some("lodfading") => 2, _ => 0 })))
    });
    on(vm, e, SH, &["FindBuiltin"], 1, true, |e, vm, a| {
        let name = text(vm, &a[0])?;
        let found = find_shader(e, vm, &name)?;
        Ok(Some(e.world()?.wrapper_opt(found)))
    });
    on(vm, e, SH, &["TagToID"], 1, true, |_, vm, a| {
        let name = if a[0].is_null() { String::new() } else { text(vm, &a[0])? };
        Ok(Some(Value::I32(tag_id(&name)?)))
    });
    on(vm, e, SH, &["IDToTag"], 1, true, |e, vm, a| {
        let name = state()?.tags.get(a[0].as_i32()? as usize).cloned().unwrap_or_default();
        e.string(vm, &name)
    });
    // ---- Global state ----
    on(vm, e, SH, &["get_globalMaximumLOD"], 0, true, |_, _, _| Ok(Some(Value::I32(state()?.global_lod.unwrap_or(i32::MAX)))));
    on(vm, e, SH, &["set_globalMaximumLOD"], 1, true, |_, _, a| {
        state()?.global_lod = Some(a[0].as_i32()?);
        Ok(None)
    });
    on(vm, e, SH, &["get_globalRenderPipeline"], 0, true, |e, vm, _| {
        let name = state()?.render_pipeline.clone();
        e.string(vm, &name)
    });
    on(vm, e, SH, &["set_globalRenderPipeline"], 1, true, |_, vm, a| {
        state()?.render_pipeline = if a[0].is_null() { String::new() } else { text(vm, &a[0])? };
        Ok(None)
    });
    on(vm, e, SH, &["GetGlobalVectorImpl_Injected", "INTERNAL_CALL_GetGlobalVectorImpl", "INTERNAL_CALL_GetGlobalColorImpl", "GetGlobalColorImpl_Injected"], 2, true, |e, vm, a| {
        let name = global_name(e, &a[0])?;
        let v = e.gfx()?.global_vectors.get(&name).copied()
            .unwrap_or_else(|| super::super::graphics::vertex_lights_56::default_vector(e, &name));
        e.layouts.put_vec4(vm, &a[1], v)?;
        Ok(None)
    });
    on(vm, e, SH, &["SetGlobalMatrixImpl_Injected", "INTERNAL_CALL_SetGlobalMatrixImpl"], 2, true, |e, vm, a| {
        let m = e.layouts.mat4(vm, &a[1])?;
        let mut g = e.gfx()?;
        let name = g.property_name(a[0].as_i32()?);
        g.shader_changes.property(a[0].as_i32()?);
        g.global_matrices.insert(name, m);
        Ok(None)
    });
    on(vm, e, SH, &["GetGlobalMatrixImpl_Injected", "INTERNAL_CALL_GetGlobalMatrixImpl"], 2, true, |e, vm, a| {
        let name = global_name(e, &a[0])?;
        let default = if e.unity_version == "2017.4.24f1" && matches!(name.as_str(),
            "unity_MatrixInvV" | "unity_CameraProjection" | "unity_CameraInvProjection"
            | "unity_WorldToCamera" | "unity_CameraToWorld") { Mat4::ZERO } else { Mat4::IDENTITY };
        let m = e.gfx()?.global_matrices.get(&name).copied().unwrap_or(default);
        e.layouts.put_mat4(vm, &a[1], m)?;
        Ok(None)
    });
    on(vm, e, SH, &["GetGlobalTextureImpl"], 1, true, |e, _, a| {
        let name = global_name(e, &a[0])?;
        let t = e.gfx()?.global_textures.get(&name).copied();
        Ok(Some(e.world()?.wrapper_opt(t)))
    });
    on(vm, e, SH, &["SetGlobalBuffer", "SetGlobalBufferImpl"], 2, true, |e, vm, a| {
        let name = global_name(e, &a[0])?;
        let buffer = compute::binding_id(e, vm, &a[1])?;
        e.gfx()?.global_buffers.insert(name, buffer);
        Ok(None)
    });
    on(vm, e, SH, &["SetGlobalConstantBufferImpl"], 4, true, |e, vm, a| {
        let name = global_name(e, &a[0])?;
        let range = compute::constant_range(e, vm, &a[1], &a[2], &a[3])?;
        e.gfx()?.global_constants.insert(name, range);
        Ok(None)
    });
    for (kind, element, width) in ARRAY_KINDS {
        let set: &'static str = Box::leak(format!("SetGlobal{kind}ArrayImpl").into_boxed_str());
        on(vm, e, SH, &[set], 3, true, move |e, vm, a| {
            let name = global_name(e, &a[0])?;
            let count = a[2].as_i32()?.max(0) as usize;
            let items = if a[1].is_null() { Vec::new() } else { vm.array_values(&a[1])? };
            let mut flat = Vec::with_capacity(count.min(items.len()) * width);
            for v in items.iter().take(count) {
                if width == 1 { flat.push(f32_arg(v)?) } else { flat.extend(e.layouts.read(vm, element, v)?) }
            }
            let mut g = e.gfx()?;
            // Unity fixes an array's size on first assignment.
            if let Some(old) = g.global_arrays.get(&name)
                && !old.is_empty()
            {
                super::fix_array_length(&mut flat,old);
            }
            g.shader_changes.property(a[0].as_i32()?);
            g.global_arrays.insert(name, flat);
            Ok(None)
        });
        let count: &'static str = Box::leak(format!("GetGlobal{kind}ArrayCountImpl").into_boxed_str());
        on(vm, e, SH, &[count], 1, true, move |e, _, a| {
            let name = global_name(e, &a[0])?;
            Ok(Some(Value::I32((e.gfx()?.global_arrays.get(&name).map_or(0, Vec::len) / width) as i32)))
        });
        let get: &'static str = Box::leak(format!("GetGlobal{kind}ArrayImpl").into_boxed_str());
        on(vm, e, SH, &[get], 1, true, move |e, vm, a| {
            let name = global_name(e, &a[0])?;
            let flat = e.gfx()?.global_arrays.get(&name).cloned().unwrap_or_default();
            if flat.is_empty() {
                return Ok(Some(Value::Null));
            }
            let values = array_values(e, vm, element, width, &flat)?;
            let ty = array_type(e, vm, element)?;
            Ok(Some(Value::Object(vm.new_array(ty, values)?)))
        });
        let lists: [&'static str; 2] = [Box::leak(format!("GetGlobal{kind}ArrayImplList").into_boxed_str()), Box::leak(format!("ExtractGlobal{kind}ArrayImpl").into_boxed_str())];
        on(vm, e, SH, &lists, 2, true, move |e, vm, a| {
            let name = global_name(e, &a[0])?;
            let flat = e.gfx()?.global_arrays.get(&name).cloned().unwrap_or_default();
            let values = array_values(e, vm, element, width, &flat)?;
            match &a[1] {
                Value::Object(l) => vm.list_assign(*l, values)?,
                // 2017: `out T[]`, null when unset.
                out @ Value::ByRef(_) => {
                    let v = if values.is_empty() {
                        Value::Null
                    } else {
                        let ty = array_type(e, vm, element)?;
                        Value::Object(vm.new_array(ty, values)?)
                    };
                    crate::native::math::put(vm, out, v)?;
                }
                _ => {}
            }
            Ok(None)
        });
    }

    // ---- Material ----
    const MA: &str = "UnityEngine.Material";
    on(vm, e, MA, &["get_passCount"], 0, false, |e, vm, a| Ok(Some(Value::I32(material_shader(e, vm, &a[0])?.map_or(0, |s| passes(&s).len()) as i32))));
    on(vm, e, MA, &["FindPass"], 1, false, |e, vm, a| {
        let name = text(vm, &a[1])?;
        let found = material_shader(e, vm, &a[0])?.and_then(|s| passes(&s).iter().position(|p| p.name.eq_ignore_ascii_case(&name)));
        Ok(Some(Value::I32(found.map_or(-1, |i| i as i32))))
    });
    on(vm, e, MA, &["GetPassName"], 1, false, |e, vm, a| {
        let pass = a[1].as_i32()?;
        let name = material_shader(e, vm, &a[0])?.and_then(|s| usize::try_from(pass).ok().and_then(|p| passes(&s).get(p)).map(|p| p.name.clone()));
        e.string(vm, &name.unwrap_or_default())
    });
    on(vm, e, MA, &["GetShaderPassEnabled"], 1, false, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        let name = text(vm, &a[1])?.to_ascii_uppercase();
        Ok(boolean(!state()?.disabled_passes.get(&id).is_some_and(|d| d.contains(&name))))
    });
    on(vm, e, MA, &["SetShaderPassEnabled"], 2, false, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        let name = text(vm, &a[1])?.to_ascii_uppercase();
        let mut s = state()?;
        let set = s.disabled_passes.entry(id).or_default();
        if bool_arg(&a[2])? { set.remove(&name); } else { set.insert(name); }
        Ok(None)
    });
    on(vm, e, MA, &["SetOverrideTag"], 2, false, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        let tag = text(vm, &a[1])?.to_ascii_uppercase();
        let val = if a[2].is_null() { String::new() } else { text(vm, &a[2])? };
        let mut s = state()?;
        let tags = s.override_tags.entry(id).or_default();
        if val.is_empty() { tags.remove(&tag); } else { tags.insert(tag, val); }
        Ok(None)
    });
    // GetTag: an override tag, the sub-shader's tag, then the fallback's.
    on(vm, e, MA, &["GetTagImpl", "GetTag"], 3, false, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        let tag = text(vm, &a[1])?.to_ascii_uppercase();
        if let Some(v) = state()?.override_tags.get(&id).and_then(|t| t.get(&tag)).cloned() {
            return e.string(vm, &v);
        }
        let search_fallbacks = bool_arg(&a[2])?;
        let mut shader = material_shader(e, vm, &a[0])?;
        let mut depth = 0;
        while let Some(s) = shader {
            if let Some(v) = s.sub_shaders.first().and_then(|ss| ss.tags.get(&tag)).cloned() {
                return e.string(vm, &v);
            }
            if !search_fallbacks || s.fallback.is_empty() || depth > 8 {
                break;
            }
            depth += 1;
            shader = match find_shader(e, vm, &s.fallback.clone())? {
                Some(f) => Some(info(e, f)?),
                None => None,
            };
        }
        Ok(Some(a[3].clone()))
    });
    on(vm, e, MA, &["ComputeCRC"], 0, false, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        Ok(Some(Value::I32(crc(material(e, vm, id)?.as_ref()))))
    });
    let texture_names = |e: &Engine, vm: &mut Runtime, this: &Value| -> R<Vec<String>> {
        let id = e.world()?.id(this)?;
        let m = material(e, vm, id)?;
        let mut names: Vec<String> = match m.shader {
            Some(s) => info(e, s)?.properties.iter().filter(|p| p.ty == 4).map(|p| p.name.clone()).collect(),
            None => Vec::new(),
        };
        let mut own: Vec<&String> = m.textures.keys().filter(|k| !names.contains(k)).collect();
        own.sort();
        names.extend(own.into_iter().cloned());
        Ok(names)
    };
    on(vm, e, MA, &["GetTexturePropertyNames"], 0, false, move |e, vm, a| {
        let names = texture_names(e, vm, &a[0])?;
        Ok(Some(crate::player_bindings::string_array(vm, names.into_iter())?))
    });
    on(vm, e, MA, &["GetTexturePropertyNamesInternal"], 1, false, move |e, vm, a| {
        let names = texture_names(e, vm, &a[0])?;
        let values = names.iter().map(|n| e.string(vm, n).map(|v| v.unwrap_or(Value::Null))).collect::<R<Vec<_>>>()?;
        if let Value::Object(l) = &a[1] {
            vm.list_assign(*l, values)?;
        }
        Ok(None)
    });
    let texture_ids = move |e: &Engine, vm: &mut Runtime, this: &Value| -> R<Vec<Value>> {
        let names = texture_names(e, vm, this)?;
        let mut g = e.gfx()?;
        Ok(names.iter().map(|n| Value::I32(g.property_id(n))).collect())
    };
    on(vm, e, MA, &["GetTexturePropertyNameIDs"], 0, false, move |e, vm, a| {
        let ids = texture_ids(e, vm, &a[0])?;
        let ty = vm.builtin("System.Int32");
        Ok(Some(Value::Object(vm.new_array(ty, ids)?)))
    });
    on(vm, e, MA, &["GetTexturePropertyNameIDsInternal"], 1, false, move |e, vm, a| {
        let ids = texture_ids(e, vm, &a[0])?;
        if let Value::Object(l) = &a[1] {
            vm.list_assign(*l, ids)?;
        }
        Ok(None)
    });
    // Lerp interpolates every float and colour present in both materials.
    on(vm, e, MA, &["Lerp"], 3, false, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        let start = { let s = e.world()?.id(&a[1])?; material(e, vm, s)? };
        let end = { let s = e.world()?.id(&a[2])?; material(e, vm, s)? };
        let t = f32_arg(&a[3])?;
        update_material(e, vm, id, |m| {
            for (k, s) in &start.floats {
                if let Some(d) = end.floats.get(k) {
                    m.floats.insert(k.clone(), s + (d - s) * t);
                }
            }
            for (k, s) in &start.colors {
                if let Some(d) = end.colors.get(k) {
                    m.colors.insert(k.clone(), s.lerp(*d, t));
                }
            }
        })?;
        Ok(None)
    });
    on(vm, e, MA, &["get_globalIlluminationFlags"], 0, false, |e, _, a| {
        let id = e.world()?.id(&a[0])?;
        // MaterialGlobalIlluminationFlags.EmissiveIsBlack for an unset value.
        Ok(Some(Value::I32(props::with_fields(e, id, |f, _| f.int("m_LightmapFlags").unwrap_or(4))? as i32)))
    });
    on(vm, e, MA, &["get_rawRenderQueue"], 0, false, |e, _, a| {
        let id = e.world()?.id(&a[0])?;
        Ok(Some(Value::I32(props::with_fields(e, id, |f, _| f.int("m_CustomRenderQueue").unwrap_or(-1))? as i32)))
    });
    let get_matrix = |e: &Engine, vm: &mut Runtime, this: &Value, name: &Value, out: &Value| -> R<Option<Value>> {
        let id = e.world()?.id(this)?;
        let name = global_name(e, name)?;
        let m = material(e, vm, id)?.matrices.get(&name).copied().unwrap_or(Mat4::IDENTITY);
        e.layouts.put_mat4(vm, out, m)?;
        Ok(None)
    };
    on(vm, e, MA, &["GetMatrixImpl_Injected"], 2, false, move |e, vm, a| get_matrix(e, vm, &a[0], &a[1], &a[2]));
    on(vm, e, MA, &["INTERNAL_CALL_GetMatrixImpl"], 3, true, move |e, vm, a| get_matrix(e, vm, &a[0], &a[1], &a[2]));
    on(vm, e, MA, &["SetConstantBufferImpl"], 4, false, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        let name = global_name(e, &a[1])?;
        let range = compute::constant_range(e, vm, &a[2], &a[3], &a[4])?;
        let mut g = e.gfx()?;
        if range.buffer == 0 { g.material_constants.remove(&(id, name)); } else { g.material_constants.insert((id, name), range); }
        Ok(None)
    });
    on(vm, e, MA, &["GetDefaultMaterial"], 0, true, |e, vm, _| default_material(e, vm, "Default-Material"));
    on(vm, e, MA, &["GetDefaultLineMaterial"], 0, true, |e, vm, _| default_material(e, vm, "Default-Line"));
    on(vm, e, MA, &["GetDefaultParticleMaterial"], 0, true, |e, vm, _| default_material(e, vm, "Default-Particle"));
}
