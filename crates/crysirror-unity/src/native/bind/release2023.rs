// SPDX-License-Identifier: MPL-2.0
//! Core engine calls added or widened by 2022.3, 2023 and Unity 6. They take
//! the managed operands of the generated methods; names a release does not
//! have stay unused.
use super::*;
use super::props::{P, get_num, set_field, table, update_fields};
use crate::managed::Value as Stored;
use crate::native::{host, math::{bool_arg, boolean, f32_arg, put}};
use glam::Vec3;

const INSTANCE: bool = false;
const STATIC: bool = true;
/// `RationalTime.TicksPerSecond.DiscreteTimeRate`.
pub(super) const RATIONAL_TICKS: u32 = 141_120_000;

pub(super) fn install(vm: &mut Runtime, e: &Shared) {
    if !e.since(2022, 1) {
        return;
    }
    transforms(vm, e);
    textures(vm, e);
    mesh_lods(vm, e);
    blits(vm, e);
    objects(vm, e);
    settings(vm, e);
    system(vm, e);
}

fn transforms(vm: &mut Runtime, e: &Shared) {
    const T: &str = "UnityEngine.Transform";
    for (name, inverse, kind) in [
        ("TransformPointsInternal", false, 0u8),
        ("TransformVectorsInternal", false, 1),
        ("TransformDirectionsInternal", false, 2),
        ("InverseTransformPointsInternal", true, 0),
        ("InverseTransformVectorsInternal", true, 1),
        ("InverseTransformDirectionsInternal", true, 2),
    ] {
        on(vm, e, T, &[name], 2, INSTANCE, move |e, vm, a| {
            let (matrix, rotation) = {
                let w = e.world()?;
                let tr = w.id(&a[0])?;
                (w.world_matrix(tr)?, w.world_rotation(tr)?)
            };
            let (matrix, rotation) = if inverse { (matrix.inverse(), rotation.inverse()) } else { (matrix, rotation) };
            let mut image = vm.span_image(&a[1])?;
            for row in image.chunks_exact_mut(12) {
                let at = |i: usize| f32::from_le_bytes([row[i], row[i + 1], row[i + 2], row[i + 3]]);
                let p = Vec3::new(at(0), at(4), at(8));
                let p = match kind {
                    0 => matrix.transform_point3(p),
                    1 => matrix.transform_vector3(p),
                    _ => rotation * p,
                };
                row.copy_from_slice(bytemuck::bytes_of(&p.to_array()));
            }
            vm.span_assign_image(&a[2], &image)?;
            Ok(None)
        });
    }
    if let Some(find) = super::generated_wrappers::shared(vm, e, T, "FindRelativeTransformWithPath", 3, STATIC) {
        on(vm, e, T, &["FindRelativeTransformWithPath"], 2, INSTANCE, move |_, vm, a| find(vm, a));
    }
    // The 2D renderer announces that it can draw `RenderAs2D` components.
    on(vm, e, "UnityEngine.RenderAs2DUtil", &["InitializeCanRenderAs2D", "DisposeCanRenderAs2D"], 0, STATIC, |_, _, _| Ok(None));
    // Transforms keep no serialized fields; only the switched-off ones are listed.
    const RT: &str = "UnityEngine.RectTransform";
    let silent = std::sync::Arc::new(std::sync::Mutex::new(std::collections::HashSet::<i32>::new()));
    let set = silent.clone();
    on(vm, e, RT, &["set_sendChildDimensionsChange"], 1, INSTANCE, move |e, _, a| {
        let id = e.world()?.id(&a[0])?;
        let mut silent = crate::native::lock(&set, "silent rect transforms")?;
        if bool_arg(&a[1])? { silent.remove(&id) } else { silent.insert(id) };
        Ok(None)
    });
    on(vm, e, RT, &["get_sendChildDimensionsChange"], 0, INSTANCE, move |e, _, a| {
        let id = e.world()?.id(&a[0])?;
        Ok(boolean(!crate::native::lock(&silent, "silent rect transforms")?.contains(&id)))
    });
}

/// `CopyPixels`: (source[, element, mip[, x, y, width, height]][, element],
/// mip[, x, y]) into the receiver. 2D textures have no element operand.
fn textures(vm: &mut Runtime, e: &Shared) {
    for (owner, layered) in [
        ("UnityEngine.Texture2D", false),
        ("UnityEngine.Texture3D", true),
        ("UnityEngine.Cubemap", true),
        ("UnityEngine.CubemapArray", true),
        ("UnityEngine.Texture2DArray", true),
    ] {
        let extra = usize::from(layered);
        for (name, sources, targets) in [("CopyPixels_Full", 1, 0), ("CopyPixels_Slice", 3, 1), ("CopyPixels_Region", 7, 3)] {
            let arity = sources + targets + if targets == 0 { 0 } else { extra };
            on(vm, e, owner, &[name], arity, INSTANCE, move |e, _, a| {
                let mut args = a[1..=sources].to_vec();
                args.push(a[0].clone());
                if targets != 0 {
                    if !layered {
                        args.push(Value::I32(0));
                    }
                    args.extend_from_slice(&a[1 + sources..]);
                }
                super::graphics::copy_texture(e, &args)?;
                Ok(None)
            });
        }
    }
    const T2: &str = "UnityEngine.Texture2D";
    on(vm, e, T2, &["GetImageDataSize"], 0, INSTANCE, |e, _, a| {
        let id = e.world()?.id(&a[0])?;
        Ok(Some(Value::I64(super::material::raw_size(e, id)? as i64)))
    });
    // Mipmap limit groups (Unity 2022.2–6000.7): all mip levels stay resident
    // on the renderer, while group names and per-group settings are tracked so
    // script queries and edits round-trip cleanly.
    const MIP_GROUPS: &str = "UnityEngine.TextureMipmapLimitGroups";
    on(vm, e, MIP_GROUPS, &["CreateGroup"], 1, STATIC, |e, vm, a| {
        let name = crate::native::text(vm, &a[0])?;
        crate::native::lock(&e.mipmap_limit_groups, "mipmap limit groups")?
            .entry(name)
            .or_insert((0, 0));
        Ok(None)
    });
    on(vm, e, MIP_GROUPS, &["RemoveGroup"], 1, STATIC, |e, vm, a| {
        let name = crate::native::text(vm, &a[0])?;
        crate::native::lock(&e.mipmap_limit_groups, "mipmap limit groups")?.remove(&name);
        Ok(None)
    });
    on(vm, e, MIP_GROUPS, &["HasGroup"], 1, STATIC, |e, vm, a| {
        let name = crate::native::text(vm, &a[0])?;
        let exists = crate::native::lock(&e.mipmap_limit_groups, "mipmap limit groups")?
            .contains_key(&name);
        Ok(boolean(exists))
    });
    on(vm, e, MIP_GROUPS, &["GetGroups"], 0, STATIC, |e, vm, _| {
        let names: Vec<String> = crate::native::lock(&e.mipmap_limit_groups, "mipmap limit groups")?
            .keys()
            .cloned()
            .collect();
        let mut out = Vec::with_capacity(names.len());
        for name in names {
            out.push(e.string(vm, &name)?.unwrap_or(Value::Null));
        }
        let ty = vm.builtin("System.String");
        Ok(Some(Value::Object(vm.new_array(ty, out)?)))
    });
    const QUALITY: &str = "UnityEngine.QualitySettings";
    on(vm, e, QUALITY, &["GetTextureMipmapLimitSettings", "GetTextureMipmapLimitSettings_Injected"], 1, STATIC, |e, vm, a| {
        let name = crate::native::text(vm, &a[0])?;
        let (behavior, limit) = crate::native::lock(&e.mipmap_limit_groups, "mipmap limit groups")?
            .get(&name)
            .copied()
            .unwrap_or((0, 0));
        if let Some(ty) = e.managed_type_if_loaded(vm, "UnityEngine.TextureMipmapLimitSettings")? {
            let mut val = vm.default_value(&ty)?;
            if let Value::Struct(mut sv) = val {
                for (fh, slot) in &mut sv.fields {
                    let fname = vm.assembly(fh.assembly)?.field(fh.token)?.name.clone();
                    match fname.as_str() {
                        "limitBiasMode" => *slot = Value::I32(behavior),
                        "limitBias" => *slot = Value::I32(limit),
                        _ => {}
                    }
                }
                val = Value::Struct(sv);
            }
            return Ok(Some(val));
        }
        Ok(Some(Value::I32(limit)))
    });
    on(vm, e, QUALITY, &["GetTextureMipmapLimitSettings_Injected"], 2, STATIC, |e, vm, a| {
        let name = crate::native::text(vm, &a[0])?;
        let (behavior, limit) = crate::native::lock(&e.mipmap_limit_groups, "mipmap limit groups")?
            .get(&name)
            .copied()
            .unwrap_or((0, 0));
        if let Some(ty) = e.managed_type_if_loaded(vm, "UnityEngine.TextureMipmapLimitSettings")? {
            let mut val = vm.default_value(&ty)?;
            if let Value::Struct(mut sv) = val {
                for (fh, slot) in &mut sv.fields {
                    let fname = vm.assembly(fh.assembly)?.field(fh.token)?.name.clone();
                    match fname.as_str() {
                        "limitBiasMode" => *slot = Value::I32(behavior),
                        "limitBias" => *slot = Value::I32(limit),
                        _ => {}
                    }
                }
                val = Value::Struct(sv);
            }
            put(vm, &a[1], val)?;
        }
        Ok(None)
    });
    on(vm, e, QUALITY, &["SetTextureMipmapLimitSettings", "SetTextureMipmapLimitSettings_Injected"], 2, STATIC, |e, vm, a| {
        let name = crate::native::text(vm, &a[0])?;
        let v = crate::native::math::deref(vm, &a[1])?;
        let behavior = super::extras::get_field(vm, &v, "limitBiasMode")
            .and_then(|x| x.as_i32())
            .unwrap_or(0);
        let limit = super::extras::get_field(vm, &v, "limitBias")
            .and_then(|x| x.as_i32())
            .unwrap_or(0);
        crate::native::lock(&e.mipmap_limit_groups, "mipmap limit groups")?
            .insert(name, (behavior, limit));
        Ok(None)
    });
    for owner in [T2, "UnityEngine.Texture2DArray"] {
        on(vm, e, owner, &["SetIgnoreMipmapLimitAndReload"], 1, INSTANCE, |e, _, a| {
            let id = e.world()?.id(&a[0])?;
            let ignore = bool_arg(&a[1])?;
            update_fields(e, id, |f| set_field(f, "m_IgnoreMipmapLimit", Stored::Bool(ignore)))?;
            Ok(None)
        });
        on(vm, e, owner, &["IgnoreMipmapLimit"], 0, INSTANCE, |e, _, a| {
            let id = e.world()?.id(&a[0])?;
            Ok(boolean(get_num(e, id, "m_IgnoreMipmapLimit", 0.)? != 0.))
        });
        on(vm, e, owner, &["get_activeMipmapLimit"], 0, INSTANCE, |_, _, _| Ok(Some(Value::I32(0))));
        on(vm, e, owner, &["get_mipmapLimitGroup"], 0, INSTANCE, |e, vm, a| {
            let id = e.world()?.id(&a[0])?;
            let name = props::with_fields(e, id, |f, _| {
                f.string("m_MipmapLimitGroupName")
                    .unwrap_or("")
                    .to_owned()
            })?;
            e.string(vm, &name)
        });
    }
    on(vm, e, "UnityEngine.RenderTexture", &["ApplyDynamicScale"], 0, INSTANCE, |_, _, _| Ok(None));
}

/// A `GraphicsTexture` names the same texels as the texture it came from;
/// its native pointer is that texture's instance id.
/// Meshes hold the full-detail level only.
fn mesh_lods(vm: &mut Runtime, e: &Shared) {
    const MESH: &str = "UnityEngine.Mesh";
    // Keep the stock CIL topology checks and native multi-level adapter.
    if vm.has_any_binding(MESH, "SetLodImpl_Injected", 5, true) {
        return;
    }
    on(vm, e, MESH, &["GetLodCount"], 0, INSTANCE, |_, _, _| Ok(Some(Value::I32(1))));
    on(vm, e, MESH, &["SetLodCount"], 1, INSTANCE, |_, _, a| match a[1].as_i32()? {
        1 => Ok(None),
        n => Err(host(format!("a Mesh with {n} LOD levels"))),
    });
}

mod graphics_texture;

fn blits(vm: &mut Runtime, e: &Shared) {
    const G: &str = "UnityEngine.Graphics";
    const GT: &str = "UnityEngine.Rendering.GraphicsTexture";
    fn texture(e: &Engine, vm: &mut Runtime, v: &Value) -> R<Value> {
        if v.is_null() {
            return Ok(Value::Null);
        }
        let id = vm.get_field(v.as_object()?, "m_Ptr")?.as_native_int()?;
        let id = i32::try_from(id).map_err(|_| crate::native::host("released GraphicsTexture"))?;
        e.world()?.wrapper(id)
    }
    let owners = graphics_texture::install(vm, e);
    let views = owners.clone();
    on(vm, e, "UnityEngine.Texture", &["get_graphicsTexture"], 0, INSTANCE, move |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        let ty = e.managed_type(vm, GT)?;
        let object = vm.new_object(&ty)?;
        vm.set_field(object, "m_Ptr", Value::NativeInt(id as isize))?;
        views.retain(id)?;
        Ok(Some(Value::Object(object)))
    });
    // (new name, the texture form it repeats, arity, GraphicsTexture operands)
    for (name, base, arity, operands) in [
        ("BlitGfx2", "Blit2", 2usize, &[1usize][..]),
        ("BlitGfx3", "Blit3", 4, &[1]),
        ("BlitGfx4", "Blit4_Injected", 4, &[1]),
        ("BlitGfx5", "Blit5_Injected", 6, &[1]),
        ("Internal_BlitMaterialGfx5", "Internal_BlitMaterial5", 5, &[1]),
        ("Internal_BlitMaterialGfx6", "Internal_BlitMaterial6", 6, &[1]),
        ("Internal_BlitMultiTapGfx4", "Internal_BlitMultiTap4", 4, &[1]),
        ("Internal_BlitMultiTapGfx5", "Internal_BlitMultiTap5", 5, &[1]),
        ("CopyTexture_Full_Gfx", "CopyTexture_Full", 2, &[0, 1]),
        ("CopyTexture_Slice_AllMips_Gfx", "CopyTexture_Slice_AllMips", 4, &[0, 2]),
        ("CopyTexture_Slice_Gfx", "CopyTexture_Slice", 6, &[0, 3]),
        ("CopyTexture_Region_Gfx", "CopyTexture_Region", 12, &[0, 7]),
        ("ConvertTexture_Full_Gfx", "ConvertTexture_Full", 2, &[0, 1]),
        ("ConvertTexture_Slice_Gfx", "ConvertTexture_Slice", 4, &[0, 2]),
    ] {
        let Some(f) = super::generated_wrappers::shared(vm, e, G, base, arity, STATIC) else { continue };
        on(vm, e, G, &[name], arity, STATIC, move |e, vm, a| {
            let mut args = a.to_vec();
            for &i in operands {
                args[i] = texture(e, vm, &a[i])?;
            }
            f(vm, &args)
        });
    }
    on(vm, e, G, &["Internal_SetGfxRT"], 4, STATIC, |e, vm, a| {
        let target = texture(e, vm, &a[0])?;
        let target = if target.is_null() { None } else { Some(e.world()?.id(&target)?) };
        super::rendertexture::bind_target(e, target)?;
        Ok(None)
    });
    on(vm, e, GT, &["GetActive"], 0, STATIC, move |e, vm, _| {
        let Some(id) = e.gfx()?.active_render_texture else { return Ok(Some(Value::Null)) };
        let ty = e.managed_type(vm, GT)?;
        let object = vm.new_object(&ty)?;
        vm.set_field(object, "m_Ptr", Value::NativeInt(id as isize))?;
        owners.retain(id)?;
        Ok(Some(Value::Object(object)))
    });
    on(vm, e, GT, &["SetActive"], 1, STATIC, |e, vm, a| {
        let target = texture(e, vm, &a[0])?;
        let target = if target.is_null() { None } else { Some(e.world()?.id(&target)?) };
        super::rendertexture::bind_target(e, target)?;
        Ok(None)
    });
    on(vm, e, G, &["HasBackBufferDepthStencil"], 0, STATIC, |_, _, _| Ok(boolean(true)));
}

fn objects(vm: &mut Runtime, e: &Shared) {
    const GO: &str = "UnityEngine.GameObject";
    const TAG: &str = "UnityEngine.TagHandle";
    // A tag handle is the tag's own number in the tag manager.
    fn tag_name(e: &Engine, index: u32) -> R<String> {
        e.tag_by_index(index).ok_or_else(|| crate::native::host("invalid TagHandle"))
    }
    on(vm, e, TAG, &["ExtractTagThrowing"], 1, STATIC, |e, vm, a| {
        let name = crate::native::text(vm, &a[0])?;
        match e.tag_index(&name) {
            Some(index) => Ok(Some(Value::I32(index as i32))),
            None => Err(crysirror_dotnet::clr::Error::Managed {
                type_name: "UnityEngine.UnityException".into(),
                message: format!("Tag: {name} is not defined."),
                stack_trace: Vec::new(),
            }),
        }
    });
    on(vm, e, TAG, &["TagToString"], 1, STATIC, |e, vm, a| {
        let name = tag_name(e, a[0].as_i32()? as u32)?;
        e.string(vm, &name)
    });
    for owner in [GO, "UnityEngine.Component"] {
        let Some(compare) = super::generated_wrappers::shared(vm, e, owner, "CompareTag", 1, INSTANCE) else { continue };
        on(vm, e, owner, &["CompareTagHandle_Internal"], 1, INSTANCE, move |e, vm, a| {
            let index = super::extras::get_field(vm, &a[1], "_tagIndex")?.as_i32()? as u32;
            let name = tag_name(e, index)?;
            let name = e.string(vm, &name)?.unwrap_or(Value::Null);
            compare(vm, &[a[0].clone(), name])
        });
    }
    if let Some(find) = super::generated_wrappers::shared(vm, e, GO, "FindGameObjectsWithTag", 1, STATIC) {
        on(vm, e, GO, &["FindGameObjectsWithTagForListInternal"], 2, STATIC, move |_, vm, a| {
            let found = find(vm, &a[..1])?.unwrap_or(Value::Null);
            let values = vm.array_values(&found)?.to_vec();
            vm.list_assign(a[1].as_object()?, values)?;
            Ok(None)
        });
    }
    const MB: &str = "UnityEngine.MonoBehaviour";
    for (name, start) in [("get_didAwake", false), ("get_didStart", true)] {
        on(vm, e, MB, &[name], 0, INSTANCE, move |e, _, a| {
            let w = e.world()?;
            let id = w.id(&a[0])?;
            let crate::native::world::Kind::Script(s) = &w.obj(id)?.kind else { return Ok(boolean(false)) };
            Ok(boolean(if start { s.started } else { s.awoken }))
        });
    }
    // AudioSource.resource / AudioRandomContainer bindings live in `audio::random_container`.
    super::audio::random_container::install(vm, e);
    const PROBES: &str = "UnityEngine.LightProbes";
    for (name, base) in [("get_countSelf", "get_count"), ("get_cellCountSelf", "get_cellCount"), ("GetPositionsSelf", "get_positions")] {
        if let Some(f) = super::generated_wrappers::shared(vm, e, PROBES, base, 0, INSTANCE) {
            on(vm, e, PROBES, &[name], 0, INSTANCE, move |_, vm, a| f(vm, a));
        }
    }
    table(vm, e, "UnityEngine.TerrainLayer", &[("smoothnessSource", "m_SmoothnessSource", P::Int(0))]);
}

fn settings(vm: &mut Runtime, e: &Shared) {
    const MASK: &str = "UnityEngine.RenderingLayerMask";
    const DEFAULT_LAYER: &str = "Default";
    // Players keep the names in the tag manager; without them only the
    // default layer exists.
    fn layers(e: &Engine) -> Vec<String> {
        if e.rendering_layers.is_empty() { vec![DEFAULT_LAYER.into()] } else { e.rendering_layers.clone() }
    }
    fn defined(e: &Engine) -> Vec<(u32, String)> {
        layers(e).into_iter().enumerate().take(32).filter(|(_, n)| !n.is_empty()).map(|(i, n)| (i as u32, n)).collect()
    }
    on(vm, e, MASK, &["GetDefinedRenderingLayerCount"], 0, STATIC, |e, _, _| Ok(Some(Value::I32(defined(e).len() as i32))));
    on(vm, e, MASK, &["GetRenderingLayerCount"], 0, STATIC, |e, _, _| Ok(Some(Value::I32(layers(e).len() as i32))));
    on(vm, e, MASK, &["GetLastDefinedRenderingLayerIndex"], 0, STATIC, |e, _, _| Ok(Some(Value::I32(defined(e).last().map_or(-1, |l| l.0 as i32)))));
    on(vm, e, MASK, &["GetDefinedRenderingLayersCombinedMaskValue"], 0, STATIC, |e, _, _| {
        Ok(Some(Value::I32(defined(e).iter().fold(0u32, |m, l| m | 1 << l.0) as i32)))
    });
    on(vm, e, MASK, &["Internal_GetDefaultRenderingLayerValue"], 0, STATIC, |_, _, _| Ok(Some(Value::I32(1))));
    on(vm, e, MASK, &["GetDefinedRenderingLayerNames"], 0, STATIC, |e, vm, _| {
        let mut names = Vec::new();
        for (_, name) in defined(e) {
            names.push(e.string(vm, &name)?.unwrap_or(Value::Null));
        }
        let ty = vm.builtin("System.String");
        Ok(Some(Value::Object(vm.new_array(ty, names)?)))
    });
    on(vm, e, MASK, &["GetDefinedRenderingLayerValues"], 0, STATIC, |e, vm, _| {
        let values = defined(e).iter().map(|l| Value::I32((1u32 << l.0) as i32)).collect();
        let ty = vm.builtin("System.Int32");
        Ok(Some(Value::Object(vm.new_array(ty, values)?)))
    });
    on(vm, e, MASK, &["NameToRenderingLayer"], 1, STATIC, |e, vm, a| {
        let name = crate::native::text(vm, &a[0])?;
        Ok(Some(Value::I32(defined(e).iter().find(|l| l.1 == name).map_or(-1, |l| l.0 as i32))))
    });
    on(vm, e, MASK, &["RenderingLayerToName"], 1, STATIC, |e, vm, a| {
        let index = a[0].as_i32()? as u32;
        let name = defined(e).into_iter().find(|l| l.0 == index).map(|l| l.1).unwrap_or_default();
        e.string(vm, &name)
    });
    const Q: &str = "UnityEngine.QualitySettings";
    if let (Some(get), Some(set)) = (super::generated_wrappers::shared(vm, e, Q, "get_antiAliasing", 0, STATIC), super::generated_wrappers::shared(vm, e, Q, "set_antiAliasing", 1, STATIC)) {
        on(vm, e, "UnityEngine.Screen", &["GetMSAASamples"], 0, STATIC, move |_, vm, a| {
            let samples = get(vm, a)?.map_or(Ok(1), |v| v.as_i32())?;
            Ok(Some(Value::I32(samples.max(1))))
        });
        on(vm, e, "UnityEngine.Screen", &["SetMSAASamples"], 1, STATIC, move |_, vm, a| set(vm, a));
    }
    on(vm, e, Q, &["GetStrippedMaximumLODLevel"], 0, STATIC, |_, _, _| Ok(Some(Value::I32(0))));
    on(vm, e, Q, &["SetStrippedMaximumLODLevel"], 1, STATIC, |_, _, _| Ok(None));
    // A player reads each pipeline's global settings from its registry.
    const GS: &str = "UnityEngine.Rendering.GraphicsSettings";
    on(vm, e, GS, &["Internal_RegisterRenderPipeline"], 2, STATIC, |e, vm, a| {
        let name = crate::native::text(vm, &a[0])?;
        let id = e.world()?.try_id(&a[1]);
        let mut settings = crate::native::lock(&e.pipeline_settings, "pipeline settings")?;
        match id {
            Some(id) => settings.insert(name, id),
            None => settings.remove(&name),
        };
        Ok(None)
    });
    on(vm, e, GS, &["Internal_UnregisterRenderPipeline"], 1, STATIC, |e, vm, a| {
        let name = crate::native::text(vm, &a[0])?;
        crate::native::lock(&e.pipeline_settings, "pipeline settings")?.remove(&name);
        Ok(None)
    });
    on(vm, e, GS, &["Internal_GetSettingsForRenderPipeline"], 1, STATIC, |e, vm, a| {
        let name = crate::native::text(vm, &a[0])?;
        let known = crate::native::lock(&e.pipeline_settings, "pipeline settings")?.get(&name).copied();
        let id = match known {
            Some(id) => Some(id),
            None => super::release2022::serialized_pipeline_settings(e, vm, &name)?,
        };
        Ok(Some(e.world()?.wrapper_opt(id)))
    });
}

fn system(vm: &mut Runtime, e: &Shared) {
    const SI: &str = "UnityEngine.SystemInfo";
    for name in ["GetProcessorManufacturer", "GetProcessorModel"] {
        on(vm, e, SI, &[name], 0, STATIC, |e, vm, _| e.string(vm, "Unknown"));
    }
    for name in [
        "SupportsDepthFetchInRenderPass", "SupportsDynamicResolution", "SupportsIndirectDispatchRays", "SupportsInlineRayTracing",
        "SupportsMultisampledBackBuffer", "SupportsParallelPSOCreation", "SupportsRayTracingShaders",
    ] {
        on(vm, e, SI, &[name], 0, STATIC, |_, _, _| Ok(boolean(false)));
    }
    on(vm, e, SI, &["SupportsTypedUAVShaderLoadStoreOnGraphicsFormatNative"], 2, STATIC, |_, _, _| Ok(boolean(false)));
    on(vm, e, SI, &["MaxTiledPixelStorageSize"], 0, STATIC, |_, _, _| Ok(Some(Value::I32(0))));
    on(vm, e, SI, &["GetTiledRenderTargetStorageSize"], 2, STATIC, |_, _, _| Ok(Some(Value::I32(0))));
    const TIME: &str = "UnityEngine.Time";
    fn rational(e: &Engine, vm: &mut Runtime, seconds: f64) -> R<Value> {
        let rate = super::physics::named(e, vm, "Unity.IntegerTime.RationalTime+TicksPerSecond", &[
            ("m_Numerator", Value::I32(RATIONAL_TICKS as i32)), ("m_Denominator", Value::I32(1)),
        ])?;
        let count = (seconds * f64::from(RATIONAL_TICKS)).round() as i64;
        super::physics::named(e, vm, "Unity.IntegerTime.RationalTime", &[("m_Count", Value::I64(count)), ("m_TicksPerSecond", rate)])
    }
    on(vm, e, TIME, &["get_timeAsRational"], 0, STATIC, |e, vm, _| {
        let time = e.clock()?.current_time();
        rational(e, vm, time).map(Some)
    });
    if let (Some(get), Some(set)) = (super::generated_wrappers::shared(vm, e, TIME, "get_captureDeltaTime", 0, STATIC), super::generated_wrappers::shared(vm, e, TIME, "set_captureDeltaTime", 1, STATIC)) {
        on(vm, e, TIME, &["get_captureDeltaTimeRational"], 0, STATIC, move |e, vm, a| {
            let seconds = get(vm, a)?.map_or(Ok(0.), |v| f32_arg(&v))?;
            rational(e, vm, f64::from(seconds)).map(Some)
        });
        on(vm, e, TIME, &["set_captureDeltaTimeRational"], 1, STATIC, move |_, vm, a| {
            let part = |vm: &Runtime, v: &Value, name: &str| super::extras::get_field(vm, v, name);
            let rate = part(vm, &a[0], "m_TicksPerSecond")?;
            let (n, d) = (part(vm, &rate, "m_Numerator")?.as_i32()? as u32, part(vm, &rate, "m_Denominator")?.as_i32()? as u32);
            let Value::I64(count) = part(vm, &a[0], "m_Count")? else { return Err(crate::native::host("RationalTime count")) };
            let seconds = if n == 0 { 0. } else { count as f64 * f64::from(d) / f64::from(n) };
            set(vm, &[Value::F32(seconds as f32)])
        });
    }
    on(vm, e, "UnityEngine.Input", &["get_mousePositionDelta"], 0, STATIC, |e, vm, _| {
        let [x, y] = e.input()?.mouse_motion();
        e.layouts.new_vec3(vm, Vec3::new(x, y, 0.)).map(Some)
    });
    // The single integration, kept for the life of the domain. It is neither
    // the invalid id 0 nor Unity's fallback without dynamics.
    let current = std::sync::Mutex::new(None::<usize>);
    let integration = std::sync::Arc::new(move |e: &Engine, vm: &mut Runtime| -> R<isize> {
        let mut current = crate::native::lock(&current, "physics integration")?;
        if let Some(address) = *current {
            return Ok(address as isize);
        }
        let ty = e.managed_type(vm, "UnityEngine.IntegrationInfo")?;
        let size = vm.unmanaged_size(&ty)?.filter(|n| *n >= 256).ok_or_else(|| crate::native::host("IntegrationInfo layout"))?;
        let mut image = vec![0; size];
        image[..4].copy_from_slice(&1u32.to_le_bytes());
        image[4..6].copy_from_slice(&1u16.to_le_bytes());
        // Dynamics and character controllers.
        image[16..20].copy_from_slice(&0x42u32.to_le_bytes());
        image[20..29].copy_from_slice(b"CrySirror");
        let address = vm.allocate_domain_storage(size, 16)?;
        vm.write_native(address, &image)?;
        *current = Some(address);
        Ok(address as isize)
    });
    let all = integration.clone();
    on(vm, e, "UnityEngine.Physics", &["GetCurrentIntegrationInfo"], 1, STATIC, move |e, vm, a| {
        let address = integration(e, vm)?;
        put(vm, &a[0], Value::NativeInt(address as _))?;
        Ok(None)
    });
    on(vm, e, "UnityEngine.Physics", &["GetIntegrationInfos"], 2, STATIC, move |e, vm, a| {
        let address = all(e, vm)?;
        put(vm, &a[0], Value::NativeInt(address as _))?;
        put(vm, &a[1], Value::I64(1))?;
        Ok(None)
    });
    on(vm, e, "UnityEngine.Physics", &["ConnectPhysicsSDKVisualDebugger"], 0, STATIC, |_, _, _| Ok(boolean(false)));
    on(vm, e, "UnityEngine.Physics", &["DisconnectPhysicsSDKVisualDebugger"], 0, STATIC, |_, _, _| Ok(None));
    // Poses are written back at the end of every step.
    on(vm, e, "UnityEngine.Rigidbody", &["PublishTransform"], 0, INSTANCE, |_, _, _| Ok(None));
    for (name, value) in [("GetFontScale", Value::F32(1.)), ("IsBoldTextEnabled", Value::I32(0)), ("IsClosedCaptioningEnabled", Value::I32(0))] {
        on(vm, e, "UnityEngine.Accessibility.AccessibilitySettings", &[name], 0, STATIC, move |_, _, _| Ok(Some(value.clone())));
    }
}
