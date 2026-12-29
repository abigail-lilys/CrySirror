// SPDX-License-Identifier: MPL-2.0
//! Serialized-state components and assets: SpriteMask,
//! LightProbeProxyVolume, ParticleSystemForceField, ConstantForce (applied
//! by the physics step) and BillboardAsset.
//!
//! Field names are the serialized names in the 2019.4 player. These
//! objects hold their values here; none of them affects rendering or
//! simulation yet: sprite masks do not mask, proxy volumes are reported as
//! unsupported (`isFeatureSupported` is false, so renderers fall back to
//! ordinary probes), force fields do not act on particles and billboard
//! assets are not drawn.
use super::{on, props};
use crate::managed;
use crate::native::{Engine, R, Shared, host};
use crysirror_dotnet::clr::{Runtime, Value};
use glam::{Vec3, Vec4};

mod billboard5;
mod probe_group55;

fn me(e: &Engine, a: &[Value]) -> R<i32> {
    e.world()?.id(&a[0])
}

fn force_curve(e: &Engine, vm: &mut Runtime, a: &[Value], path: &'static str) -> R<Value> {
    let id = me(e, a)?;
    let stored = props::with_fields(e, id, |f, _| props::field(f, path).cloned())?;
    // An absent curve is the constant 0.
    let stored = stored.unwrap_or_else(|| {
        managed::Value::Struct(managed::Fields(vec![
            ("minMaxState".into(), managed::Value::Int(0)),
            ("scalar".into(), managed::Value::Float(0.0)),
            ("minScalar".into(), managed::Value::Float(0.0)),
        ]))
    });
    let ty = e.managed_type(vm, "UnityEngine.ParticleSystem/MinMaxCurve")?;
    super::particles::from_serialized(e, vm, &ty, &stored, false)?.ok_or_else(|| host("MinMaxCurve value"))
}

fn set_force_curve(e: &Engine, vm: &mut Runtime, a: &[Value], path: &'static str) -> R<Option<Value>> {
    let id = me(e, a)?;
    let v = crate::native::math::deref(vm, &a[1])?;
    let stored = super::particles::to_serialized(e, vm, &v, path)?.ok_or_else(|| host("MinMaxCurve value"))?;
    props::update_fields(e, id, |f| props::set_field(f, path, stored))?;
    Ok(None)
}

pub(crate) fn install(vm: &mut Runtime, e: &Shared) {
    use props::P;
    // ---- SpriteMask ----
    const SM: &str = "UnityEngine.SpriteMask";
    props::table(vm, e, SM, &[
        ("sprite", "m_Sprite", P::Object),
        ("alphaCutoff", "m_MaskAlphaCutoff", P::Float(0.5)),
        ("frontSortingLayerID", "m_FrontSortingLayerID", P::Int(0)),
        ("backSortingLayerID", "m_BackSortingLayerID", P::Int(0)),
        ("frontSortingOrder", "m_FrontSortingOrder", P::Int(0)),
        ("backSortingOrder", "m_BackSortingOrder", P::Int(0)),
        ("isCustomRangeActive", "m_IsCustomRangeActive", P::Bool(false)),
        ("spriteSortPoint", "m_SpriteSortPoint", P::Int(0)),
        ("maskSource", "m_MaskSource", P::Int(0)),
    ]);
    // Masks shaped by another renderer do not mask, like sprite masks.
    on(vm, e, SM, &["get_cachedSupportedRenderer"], 0, false, |_, _, _| Ok(Some(Value::Null)));
    // Bounds of the mask sprite in local space (its rect around the pivot).
    for (name, arity, is_static) in [("GetSpriteBounds_Injected", 1, false), ("INTERNAL_CALL_GetSpriteBounds", 2, true)] {
        on(vm, e, SM, &[name], arity, is_static, |e, vm, a| {
            let id = me(e, a)?;
            let sprite = props::object_id(e, vm, id, "m_Sprite")?;
            let (center, extents) = match sprite {
                Some(s) => {
                    let f = props::get_floats(e, s, "m_Rect", &[0.0; 4])?;
                    let pivot = props::get_floats(e, s, "m_Pivot", &[0.5, 0.5])?;
                    let ppu = props::get_num(e, s, "m_PixelsToUnits", 100.0)? as f32;
                    let (w, h) = (f[2] / ppu.max(1e-6), f[3] / ppu.max(1e-6));
                    (Vec3::new((0.5 - pivot[0]) * w, (0.5 - pivot[1]) * h, 0.0), Vec3::new(w * 0.5, h * 0.5, 0.0))
                }
                None => (Vec3::ZERO, Vec3::ZERO),
            };
            let out = a.last().ok_or_else(|| host("bounds output"))?;
            e.layouts.write(vm, "UnityEngine.Bounds", out, &[center.x, center.y, center.z, extents.x, extents.y, extents.z])?;
            Ok(None)
        });
    }

    // ---- LightProbeProxyVolume ----
    const LP: &str = "UnityEngine.LightProbeProxyVolume";
    props::table(vm, e, LP, &[
        ("boundingBoxMode", "m_BoundingBoxMode", P::Int(0)),
        ("resolutionMode", "m_ResolutionMode", P::Int(0)),
        ("probePositionMode", "m_ProbePositionMode", P::Int(0)),
        ("refreshMode", "m_RefreshMode", P::Int(0)),
        ("qualityMode", "m_QualityMode", P::Int(0)),
        ("probeDensity", "m_ResolutionProbesPerUnit", P::Float(1.0)),
        ("gridResolutionX", "m_ResolutionX", P::Int(1)),
        ("gridResolutionY", "m_ResolutionY", P::Int(1)),
        ("gridResolutionZ", "m_ResolutionZ", P::Int(1)),
    ]);
    for (get, set, field, default) in [
        (["get_originCustom_Injected", "INTERNAL_get_originCustom"], ["set_originCustom_Injected", "INTERNAL_set_originCustom"], "m_BoundingBoxOrigin", Vec3::ZERO),
        (["get_sizeCustom_Injected", "INTERNAL_get_sizeCustom"], ["set_sizeCustom_Injected", "INTERNAL_set_sizeCustom"], "m_BoundingBoxSize", Vec3::ONE),
    ] {
        on(vm, e, LP, &get, 1, false, move |e, vm, a| {
            let f = props::get_floats(e, me(e, a)?, field, &default.to_array())?;
            e.layouts.put_vec3(vm, &a[1], Vec3::new(f[0], f[1], f[2]))?;
            Ok(None)
        });
        on(vm, e, LP, &set, 1, false, move |e, vm, a| {
            let id = me(e, a)?;
            let v = e.layouts.vec3(vm, &a[1])?;
            props::update_fields(e, id, |f| props::set_field(f, field, managed::Value::Floats(v.to_array().to_vec())))?;
            Ok(None)
        });
    }
    // Custom boxes are local to the transform; automatic modes derive the
    // box from renderer bounds, which is not implemented.
    on(vm, e, LP, &["get_boundsGlobal_Injected", "INTERNAL_get_boundsGlobal"], 1, false, |e, vm, a| {
        let id = me(e, a)?;
        if props::get_num(e, id, "m_BoundingBoxMode", 0.0)? as i32 != 2 {
            return Err(host("LightProbeProxyVolume.boundsGlobal: automatic bounding box modes are not implemented"));
        }
        let o = props::get_floats(e, id, "m_BoundingBoxOrigin", &[0.0; 3])?;
        let s = props::get_floats(e, id, "m_BoundingBoxSize", &[1.0; 3])?;
        let m = { let w = e.world()?; let tr = w.transform_of(w.owner(id)?)?; w.world_matrix(tr)? };
        let (c, h) = (Vec3::new(o[0], o[1], o[2]), Vec3::new(s[0], s[1], s[2]) * 0.5);
        let (mut lo, mut hi) = (Vec3::splat(f32::INFINITY), Vec3::splat(f32::NEG_INFINITY));
        for i in 0..8 {
            let corner = c + h * Vec3::new(if i & 1 == 0 { -1.0 } else { 1.0 }, if i & 2 == 0 { -1.0 } else { 1.0 }, if i & 4 == 0 { -1.0 } else { 1.0 });
            let p = m.transform_point3(corner);
            lo = lo.min(p);
            hi = hi.max(p);
        }
        let (center, ext) = ((lo + hi) * 0.5, (hi - lo) * 0.5);
        e.layouts.write(vm, "UnityEngine.Bounds", &a[1], &[center.x, center.y, center.z, ext.x, ext.y, ext.z])?;
        Ok(None)
    });
    on(vm, e, LP, &["get_isFeatureSupported"], 0, true, |_, _, _| Ok(Some(Value::I32(0))));
    on(vm, e, LP, &["Update"], 0, false, |_, _, _| Ok(None));
    on(vm, e, LP, &["SetDirtyFlag"], 1, false, |_, _, _| Ok(None));

    // ---- ParticleSystemForceField ----
    const FF: &str = "UnityEngine.ParticleSystemForceField";
    props::table(vm, e, FF, &[
        ("shape", "m_Parameters.m_Shape", P::Int(0)),
        ("startRange", "m_Parameters.m_StartRange", P::Float(0.0)),
        ("endRange", "m_Parameters.m_EndRange", P::Float(1.0)),
        ("length", "m_Parameters.m_Length", P::Float(1.0)),
        ("gravityFocus", "m_Parameters.m_GravityFocus", P::Float(0.0)),
        ("rotationRandomness", "m_Parameters.m_RotationRandomness", P::Vec2([0.0, 0.0])),
        ("multiplyDragByParticleSize", "m_Parameters.m_MultiplyDragByParticleSize", P::Bool(true)),
        ("multiplyDragByParticleVelocity", "m_Parameters.m_MultiplyDragByParticleVelocity", P::Bool(true)),
        ("vectorField", "m_Parameters.m_VectorField", P::Object),
    ]);
    for (prop, path) in super::particles::force_field::CURVES {
        if super::particles::force_field::install_pair(vm, e, prop, path) {
            continue;
        }
        let get: &'static str = Box::leak(format!("get_{prop}_Injected").into_boxed_str());
        let set: &'static str = Box::leak(format!("set_{prop}_Injected").into_boxed_str());
        on(vm, e, FF, &[get], 1, false, move |e, vm, a| {
            let v = force_curve(e, vm, a, path)?;
            crate::native::math::put(vm, &a[1], v)?;
            Ok(None)
        });
        on(vm, e, FF, &[set], 1, false, move |e, vm, a| set_force_curve(e, vm, a, path));
        // Older instance ABI without the two static pointer calls.
        if e.since(2023, 1) {
            use crysirror_dotnet::clr::runtime::MethodKey;
            let engine = e.clone();
            vm.bind(MethodKey::new(FF, &format!("get_{prop}"), &[], false), move |vm, a| force_curve(&engine, vm, a, path).map(Some));
            let engine = e.clone();
            vm.bind(MethodKey::new(FF, &format!("set_{prop}"), &["UnityEngine.ParticleSystem/MinMaxCurve"], false), move |vm, a| set_force_curve(&engine, vm, a, path));
        }
    }

    // ---- LODGroup: levels (m_LODs) as LOD structs ----
    const LG: &str = "UnityEngine.LODGroup";
    on(vm, e, LG, &["GetLODs"], 0, false, |e, vm, a| {
        let id = me(e, a)?;
        let (levels, file) = props::with_fields(e, id, |f, file| (match props::field(f, "m_LODs") { Some(managed::Value::Array(v)) => v.clone(), _ => Vec::new() }, file))?;
        let lod_ty = e.managed_type(vm, "UnityEngine.LOD")?;
        let renderer_ty = e.managed_type(vm, "UnityEngine.Renderer")?;
        let mut out = Vec::with_capacity(levels.len());
        for level in levels {
            let managed::Value::Struct(l) = level else { continue };
            let mut renderers = Vec::new();
            if let Some(managed::Value::Array(rs)) = props::field(&l, "renderers") {
                for r in rs {
                    let managed::Value::Struct(r) = r else { continue };
                    let v = match props::field(r, "renderer") {
                        Some(managed::Value::PPtr(p)) if p.file_id == props::INSTANCE_FILE => e.world()?.wrapper_opt(Some(p.path_id as i32)),
                        Some(managed::Value::PPtr(p)) if p.path_id != 0 => match file { Some(f) => crate::native::loader::load_pptr(e, vm, f, *p)?, None => Value::Null },
                        _ => Value::Null,
                    };
                    renderers.push(v);
                }
            }
            let array = Value::Object(vm.new_array(renderer_ty.clone(), renderers)?);
            let Value::Struct(mut rec) = vm.default_value(&lod_ty)? else { return Err(host("LOD layout")) };
            let fields: Vec<_> = rec.fields.iter().map(|(f, _)| f.clone()).collect();
            for f in fields {
                let v = match vm.assembly(f.assembly)?.field(f.token)?.name.as_str() {
                    "screenRelativeTransitionHeight" => Value::F32(props::num(props::field(&l, "screenRelativeHeight")).unwrap_or(0.0) as f32),
                    "fadeTransitionWidth" => Value::F32(props::num(props::field(&l, "fadeTransitionWidth")).unwrap_or(0.0) as f32),
                    "renderers" => array.clone(),
                    _ => continue,
                };
                rec.fields.insert(f, v);
            }
            out.push(Value::Struct(rec));
        }
        Ok(Some(Value::Object(vm.new_array(lod_ty, out)?)))
    });
    on(vm, e, LG, &["SetLODs"], 1, false, |e, vm, a| {
        let id = me(e, a)?;
        let items = if a[1].is_null() { Vec::new() } else { vm.array_values(&a[1])? };
        let mut levels = Vec::with_capacity(items.len());
        for item in &items {
            let height = crate::native::math::f32_arg(&super::extras::get_field(vm, item, "screenRelativeTransitionHeight")?)?;
            let fade = crate::native::math::f32_arg(&super::extras::get_field(vm, item, "fadeTransitionWidth")?)?;
            let rs = super::extras::get_field(vm, item, "renderers")?;
            let rs = if rs.is_null() { Vec::new() } else { vm.array_values(&rs)? };
            let renderers = {
                let w = e.world()?;
                rs.iter().map(|r| {
                    let p = w.try_id(r).map_or(crate::PPtr::default(), |t| crate::PPtr { file_id: props::INSTANCE_FILE, path_id: i64::from(t) });
                    managed::Value::Struct(managed::Fields(vec![("renderer".into(), managed::Value::PPtr(p))]))
                }).collect()
            };
            levels.push(managed::Value::Struct(managed::Fields(vec![
                ("screenRelativeHeight".into(), managed::Value::Float(f64::from(height))),
                ("fadeTransitionWidth".into(), managed::Value::Float(f64::from(fade))),
                ("renderers".into(), managed::Value::Array(renderers)),
            ])));
        }
        props::update_fields(e, id, |f| props::set_field(f, "m_LODs", managed::Value::Array(levels)))?;
        Ok(None)
    });
    // RecalculateBounds: the level renderers' world bounds, as the group's
    // local reference point and its largest world dimension over the
    // largest lossy scale axis.
    on(vm, e, LG, &["RecalculateBounds"], 0, false, |e, vm, a| {
        let id = me(e, a)?;
        let (levels, file) = props::with_fields(e, id, |f, file| (match props::field(f, "m_LODs") { Some(managed::Value::Array(v)) => v.clone(), _ => Vec::new() }, file))?;
        let mut renderers = Vec::new();
        for level in &levels {
            let managed::Value::Struct(l) = level else { continue };
            let Some(managed::Value::Array(rs)) = props::field(l, "renderers") else { continue };
            for r in rs {
                let managed::Value::Struct(r) = r else { continue };
                let rid = match props::field(r, "renderer") {
                    Some(managed::Value::PPtr(p)) if p.file_id == props::INSTANCE_FILE => Some(p.path_id as i32),
                    Some(managed::Value::PPtr(p)) if p.path_id != 0 => match file {
                        Some(f) => { let v = crate::native::loader::load_pptr(e, vm, f, *p)?; e.world()?.try_id(&v) }
                        None => None,
                    },
                    _ => None,
                };
                renderers.extend(rid);
            }
        }
        let mut bounds: Option<(glam::Vec3, glam::Vec3)> = None;
        for r in renderers {
            let Ok((c, x)) = super::renderer::world_bounds(e, vm, r) else { continue };
            let (lo, hi) = (c - x, c + x);
            bounds = Some(bounds.map_or((lo, hi), |(a, b)| (a.min(lo), b.max(hi))));
        }
        let Some((lo, hi)) = bounds else { return Ok(None) };
        let (local, size) = {
            let w = e.world()?;
            let tr = w.transform_of(w.owner(id)?)?;
            let m = w.world_matrix(tr)?;
            let scale = w.lossy_scale(tr)?.abs().max_element().max(1e-6);
            (m.inverse().transform_point3((lo + hi) * 0.5), (hi - lo).max_element() / scale)
        };
        props::update_fields(e, id, |f| {
            props::set_field(f, "m_LocalReferencePoint", managed::Value::Floats(local.to_array().to_vec()));
            props::set_field(f, "m_Size", managed::Value::Float(f64::from(size)));
        })?;
        Ok(None)
    });
    // ReflectionProbe.bounds: the box around the transformed offset (the
    // box is not scaled, as the probe the renderer publishes).
    on(vm, e, "UnityEngine.ReflectionProbe", &["get_bounds_Injected", "INTERNAL_get_bounds"], 1, false, |e, vm, a| {
        let id = me(e, a)?;
        let (offset, size) = props::with_fields(e, id, |f, _| {
            let v = |k: &str, d: [f32; 3]| props::floats(props::field(f, k), 3).map_or(glam::Vec3::from(d), |v| glam::Vec3::new(v[0], v[1], v[2]));
            (v("m_BoxOffset", [0.; 3]), v("m_BoxSize", [10.; 3]))
        })?;
        let center = { let w = e.world()?; w.world_matrix(w.transform_of(w.owner(id)?)?)?.transform_point3(offset) };
        let b = super::mesh::bounds_value(e, vm, center, size.abs() * 0.5)?;
        crate::native::math::put(vm, &a[1], b)?;
        Ok(None)
    });
    // Reflection cubes hold linear radiance: (scale, exponent, 0, 0).
    on(vm, e, "UnityEngine.ReflectionProbe", &["get_defaultTextureHDRDecodeValues_Injected", "INTERNAL_get_defaultTextureHDRDecodeValues"], 1, true, |e, vm, a| {
        let intensity = super::auto::static_fields(e, "UnityEngine.RenderSettings")?.0.float("m_ReflectionIntensity").unwrap_or(1.);
        let v = e.layouts.make(vm, "UnityEngine.Vector4", &[intensity.max(0.) as f32, 1., 0., 0.])?;
        crate::native::math::put(vm, &a[0], v)?;
        Ok(None)
    });
    on(vm, e, "UnityEngine.ReflectionProbe", &["get_textureHDRDecodeValues_Injected", "INTERNAL_get_textureHDRDecodeValues"], 1, false, |e, vm, a| {
        let id = me(e, a)?;
        let intensity = props::with_fields(e, id, |f, _| f.float("m_IntensityMultiplier").unwrap_or(1.))?;
        let v = e.layouts.make(vm, "UnityEngine.Vector4", &[intensity.max(0.) as f32, 1., 0., 0.])?;
        crate::native::math::put(vm, &a[1], v)?;
        Ok(None)
    });
    // Original Win64 5.5.6f1 Player ignores the editor-only positions;
    // its getter publishes a newly allocated empty Vector3 array.
    if !probe_group55::install(vm, e) {
        on(vm, e, "UnityEngine.LightProbeGroup", &["get_probePositions"], 0, false, |e, vm, a| {
            let id = me(e, a)?;
            let points = props::with_fields(e, id, |f, _| match props::field(f, "m_SourcePositions") {
                Some(managed::Value::Array(v)) => v.iter().filter_map(|p| props::floats(Some(p), 3)).collect::<Vec<_>>(),
                _ => Vec::new(),
            })?;
            let values = points.into_iter().map(|p| e.layouts.new_vec3(vm, glam::Vec3::new(p[0], p[1], p[2]))).collect::<R<Vec<_>>>()?;
            let ty = e.managed_type(vm, "UnityEngine.Vector3")?;
            Ok(Some(Value::Object(vm.new_array(ty, values)?)))
        });
    }
    // The world renderer reads the forced level before preparing geometry.
    // -1 restores camera-relative selection.
    on(vm, e, LG, &["ForceLOD"], 1, false, |e, _, a| {
        let id = me(e, a)?;
        let level = a[1].as_i32()?;
        props::update_fields(e, id, |f| props::set_field(f, "crysirror:forcedLOD", managed::Value::Int(i64::from(level))))?;
        Ok(None)
    });

    // ---- GraphicsSettings built-in shader overrides ----
    const GS: &str = "UnityEngine.Rendering.GraphicsSettings";
    const SHADER_SLOTS: [&str; 8] = ["m_Deferred", "m_DeferredReflections", "m_LegacyDeferred", "m_ScreenSpaceShadows", "m_DepthNormals", "m_MotionVectors", "m_LightHalo", "m_LensFlare"];
    fn slot(a: &Value) -> R<&'static str> {
        let t = a.as_i32()?;
        usize::try_from(t).ok().and_then(|i| SHADER_SLOTS.get(i).copied()).ok_or_else(|| host(format!("unknown BuiltinShaderType {t}")))
    }
    on(vm, e, GS, &["GetCustomShader"], 1, true, |e, vm, a| {
        let field = slot(&a[0])?;
        let (f, file) = super::auto::static_fields(e, GS)?;
        Ok(Some(match props::field(&f, &format!("{field}.m_Shader")) {
            Some(managed::Value::PPtr(p)) if p.file_id == props::INSTANCE_FILE => e.world()?.wrapper_opt(Some(p.path_id as i32)),
            Some(managed::Value::PPtr(p)) if p.path_id != 0 => match file { Some(file) => crate::native::loader::load_pptr(e, vm, file, *p)?, None => Value::Null },
            _ => Value::Null,
        }))
    });
    on(vm, e, GS, &["SetCustomShader"], 2, true, |e, _, a| {
        let field = slot(&a[0])?;
        let p = e.world()?.try_id(&a[1]).map_or(crate::PPtr::default(), |t| crate::PPtr { file_id: props::INSTANCE_FILE, path_id: i64::from(t) });
        super::auto::store(e, GS, None, &format!("{field}.m_Shader"), managed::Value::PPtr(p))?;
        Ok(None)
    });
    on(vm, e, GS, &["SetShaderMode"], 2, true, |e, _, a| {
        let field = slot(&a[0])?;
        super::auto::store(e, GS, None, &format!("{field}.m_Mode"), managed::Value::Int(i64::from(a[1].as_i32()?)))?;
        Ok(None)
    });

    // ---- Dynamic resolution and texture streaming ----
    // Buffers are not resizable here (no dynamic resolution support), so
    // the scale factors stay 1.
    const SB: &str = "UnityEngine.ScalableBufferManager";
    on(vm, e, SB, &["get_widthScaleFactor", "get_heightScaleFactor", "GetWidthScaleFactor", "GetHeightScaleFactor"], 0, true, |_, _, _| Ok(Some(Value::F32(1.0))));
    on(vm, e, SB, &["ResizeBuffers"], 2, true, |_, _, _| Ok(None));
    // Textures load completely, so camera preloading finishes at once.
    const SC: &str = "UnityEngine.StreamingController";
    props::table(vm, e, SC, &[("streamingMipmapBias", "m_StreamingMipmapBias", P::Float(0.0))]);
    on(vm, e, SC, &["SetPreloading"], 3, false, |_, _, _| Ok(None));
    on(vm, e, SC, &["CancelPreloading"], 0, false, |_, _, _| Ok(None));
    on(vm, e, SC, &["IsPreloading"], 0, false, |_, _, _| Ok(Some(Value::I32(0))));

    // ---- SortingGroup settings ----
    const SG: &str = "UnityEngine.Rendering.SortingGroup";
    super::misc_core::bind_sorting(vm, e, SG);
    props::table(vm, e, SG, &[("sortAtRoot", "m_SortAtRoot", props::P::Bool(false))]);
    on(vm, e, SG, &["GetSortingGroupByIndex"], 1, true, |e, _, a| {
        let w = e.world()?;
        let found = super::sorting::group_at(&w, a[0].as_i32()?);
        Ok(Some(w.wrapper_opt(found)))
    });
    on(vm, e, SG, &["UpdateAllSortingGroups"], 0, true, |e, _, _| { super::sorting::refresh(e)?; Ok(None) });

    // ---- AvatarMask: body parts (m_Mask) and transform paths (m_Elements) ----
    const AM: &str = "UnityEngine.AvatarMask";
    for name in ["Internal_Create", "Internal_CreateAvatarMask"] {
        on(vm, e, AM, &[name], 1, true, |e, vm, a| {
            let mut f = managed::Fields::default();
            props::set_field(&mut f, "m_Mask", managed::Value::Array(vec![managed::Value::Int(1); 13]));
            props::set_field(&mut f, "m_Elements", managed::Value::Array(Vec::new()));
            super::material::new_asset(e, vm, a[0].as_object()?, 319, "", f)?;
            Ok(None)
        });
    }
    fn elements(e: &Engine, id: i32) -> R<Vec<(String, f32)>> {
        props::with_fields(e, id, |f, _| match props::field(f, "m_Elements") {
            Some(managed::Value::Array(v)) => v.iter().map(|x| match x {
                managed::Value::Struct(s) => (s.string("m_Path").unwrap_or_default().to_owned(), props::num(props::field(s, "m_Weight")).unwrap_or(0.0) as f32),
                _ => (String::new(), 0.0),
            }).collect(),
            _ => Vec::new(),
        })
    }
    fn store_elements(e: &Engine, id: i32, list: &[(String, f32)]) -> R<()> {
        let items = list.iter().map(|(p, w)| managed::Value::Struct(managed::Fields(vec![
            ("m_Path".into(), managed::Value::String(p.clone())),
            ("m_Weight".into(), managed::Value::Float(f64::from(*w))),
        ]))).collect();
        props::update_fields(e, id, |f| props::set_field(f, "m_Elements", managed::Value::Array(items)))
    }
    fn element_index(list: &[(String, f32)], a: &Value) -> R<usize> {
        let i = a.as_i32()?;
        usize::try_from(i).ok().filter(|&i| i < list.len()).ok_or_else(|| host(format!("AvatarMask transform index {i} out of range")))
    }
    on(vm, e, AM, &["GetHumanoidBodyPartActive"], 1, false, |e, _, a| {
        let id = me(e, a)?;
        let part = a[1].as_i32()?;
        let v = props::with_fields(e, id, |f, _| match props::field(f, "m_Mask") { Some(managed::Value::Array(v)) => usize::try_from(part).ok().and_then(|i| v.get(i)).and_then(|x| props::num(Some(x))), _ => None })?;
        Ok(Some(Value::I32(i32::from(v.unwrap_or(0.0) != 0.0))))
    });
    on(vm, e, AM, &["SetHumanoidBodyPartActive"], 2, false, |e, _, a| {
        let id = me(e, a)?;
        let part = usize::try_from(a[1].as_i32()?).map_err(|_| host("AvatarMask body part"))?;
        let on_ = crate::native::math::bool_arg(&a[2])?;
        props::update_fields(e, id, |f| {
            let mut v = match props::field(f, "m_Mask") { Some(managed::Value::Array(v)) => v.clone(), _ => vec![managed::Value::Int(1); 13] };
            if v.len() <= part {
                v.resize(part + 1, managed::Value::Int(0));
            }
            v[part] = managed::Value::Int(i64::from(on_));
            props::set_field(f, "m_Mask", managed::Value::Array(v));
        })?;
        Ok(None)
    });
    // Transform paths relative to the hierarchy root; recursive adds or
    // removes the transform's descendants too.
    fn mask_paths(e: &Engine, t: i32, recursive: bool) -> R<Vec<String>> {
        let w = e.world()?;
        let go = w.owner(t)?;
        let mut root = w.transform_of(go)?;
        while let Some(p) = w.tr(root)?.parent {
            root = p;
        }
        let root_go = w.tr(root)?.go;
        let path_of = |g: i32| -> R<String> {
            let mut parts = Vec::new();
            let mut cur = w.transform_of(g)?;
            while cur != root {
                parts.push(w.obj(w.tr(cur)?.go)?.name.clone());
                cur = w.tr(cur)?.parent.ok_or_else(|| host("AvatarMask transform outside its root"))?;
            }
            parts.reverse();
            Ok(parts.join("/"))
        };
        let gos = if recursive { w.hierarchy(go) } else { vec![go] };
        let _ = root_go;
        gos.into_iter().map(path_of).collect()
    }
    for (names, add) in [(&["AddTransformPath", "Internal_AddTransformPath"][..], true), (&["RemoveTransformPath", "Internal_RemoveTransformPath"][..], false)] {
        on(vm, e, AM, names, 2, false, move |e, _, a| {
            let id = me(e, a)?;
            let t = e.world()?.id(&a[1])?;
            let paths = mask_paths(e, t, crate::native::math::bool_arg(&a[2])?)?;
            let mut list = elements(e, id)?;
            if add {
                for p in paths {
                    if !list.iter().any(|(q, _)| *q == p) {
                        list.push((p, 1.0));
                    }
                }
            } else {
                list.retain(|(q, _)| !paths.contains(q));
            }
            store_elements(e, id, &list)
                .map(|_| None)
        });
    }
    // Feet IK needs both foot IK parts (mask entries 9 and 10).
    on(vm, e, AM, &["get_hasFeetIK"], 0, false, |e, _, a| {
        let id = me(e, a)?;
        let both = props::with_fields(e, id, |f, _| match props::field(f, "m_Mask") {
            Some(managed::Value::Array(v)) => [9, 10].iter().all(|&i| v.get(i).and_then(|x| props::num(Some(x))).is_some_and(|n| n != 0.0)),
            _ => false,
        })?;
        Ok(Some(Value::I32(i32::from(both))))
    });
    on(vm, e, AM, &["get_transformCount"], 0, false, |e, _, a| Ok(Some(Value::I32(elements(e, me(e, a)?)?.len() as i32))));
    on(vm, e, AM, &["set_transformCount"], 1, false, |e, _, a| {
        let id = me(e, a)?;
        let mut list = elements(e, id)?;
        list.resize(a[1].as_i32()?.max(0) as usize, (String::new(), 0.0));
        store_elements(e, id, &list)?;
        Ok(None)
    });
    on(vm, e, AM, &["GetTransformPath"], 1, false, |e, vm, a| {
        let list = elements(e, me(e, a)?)?;
        let i = element_index(&list, &a[1])?;
        e.string(vm, &list[i].0)
    });
    on(vm, e, AM, &["SetTransformPath"], 2, false, |e, vm, a| {
        let id = me(e, a)?;
        let mut list = elements(e, id)?;
        let i = element_index(&list, &a[1])?;
        list[i].0 = if a[2].is_null() { String::new() } else { crate::native::text(vm, &a[2])? };
        store_elements(e, id, &list)?;
        Ok(None)
    });
    on(vm, e, AM, &["GetTransformWeight"], 1, false, |e, _, a| {
        let list = elements(e, me(e, a)?)?;
        let i = element_index(&list, &a[1])?;
        Ok(Some(Value::F32(list[i].1)))
    });
    on(vm, e, AM, &["SetTransformWeight"], 2, false, |e, _, a| {
        let id = me(e, a)?;
        let mut list = elements(e, id)?;
        let i = element_index(&list, &a[1])?;
        list[i].1 = crate::native::math::f32_arg(&a[2])?;
        store_elements(e, id, &list)?;
        Ok(None)
    });
    // 2017.4/2018.2 bind these directly; 2019.4 derives them from weights.
    on(vm, e, AM, &["GetTransformActive"], 1, false, |e, _, a| {
        let list = elements(e, me(e, a)?)?;
        let i = element_index(&list, &a[1])?;
        Ok(Some(Value::I32(i32::from(list[i].1 > 0.5))))
    });
    on(vm, e, AM, &["SetTransformActive"], 2, false, |e, _, a| {
        let id = me(e, a)?;
        let mut list = elements(e, id)?;
        let i = element_index(&list, &a[1])?;
        list[i].1 = if crate::native::math::bool_arg(&a[2])? { 1.0 } else { 0.0 };
        store_elements(e, id, &list)?;
        Ok(None)
    });

    // ---- SpriteAtlas: packed sprites are returned as clones ----
    const SA: &str = "UnityEngine.U2D.SpriteAtlas";
    fn packed(e: &Engine, vm: &mut Runtime, id: i32) -> R<Vec<(String, Value)>> {
        let (list, names, file) = props::with_fields(e, id, |f, file| (
            match props::field(f, "m_PackedSprites") { Some(managed::Value::Array(v)) => v.clone(), _ => Vec::new() },
            match props::field(f, "m_PackedSpriteNamesToIndex") { Some(managed::Value::Array(v)) => v.clone(), _ => Vec::new() },
            file,
        ))?;
        let mut out = Vec::with_capacity(list.len());
        for (i, p) in list.iter().enumerate() {
            let name = match names.get(i) { Some(managed::Value::String(s)) => s.clone(), _ => String::new() };
            let v = match p {
                managed::Value::PPtr(p) if p.file_id == props::INSTANCE_FILE => e.world()?.wrapper_opt(Some(p.path_id as i32)),
                managed::Value::PPtr(p) if p.path_id != 0 => match file { Some(f) => crate::native::loader::load_pptr(e, vm, f, *p)?, None => Value::Null },
                _ => Value::Null,
            };
            out.push((name, v));
        }
        Ok(out)
    }
    fn fill(e: &Engine, vm: &mut Runtime, target: &Value, sprites: Vec<Value>) -> R<i32> {
        if target.is_null() {
            return Ok(0);
        }
        let array = target.as_object()?;
        let n = vm.array_values(target)?.len().min(sprites.len());
        for (index, s) in sprites.into_iter().take(n).enumerate() {
            let clone = if s.is_null() { s } else { super::core::clone_object(e, vm, &s, None)? };
            vm.write_byref(&crysirror_dotnet::clr::value::ManagedByRef::ArrayElement { array, index }, clone)?;
        }
        Ok(n as i32)
    }
    props::table(vm, e, SA, &[("isVariant", "m_IsVariant", P::Bool(false))]);
    on(vm, e, SA, &["get_tag"], 0, false, |e, vm, a| {
        let id = me(e, a)?;
        let tag = props::with_fields(e, id, |f, _| match props::field(f, "m_Tag") { Some(managed::Value::String(t)) => t.clone(), _ => String::new() })?;
        e.string(vm, &tag)
    });
    on(vm, e, SA, &["get_spriteCount"], 0, false, |e, vm, a| Ok(Some(Value::I32(packed(e, vm, me(e, a)?)?.len() as i32))));
    on(vm, e, SA, &["GetSprite"], 1, false, |e, vm, a| {
        let id = me(e, a)?;
        let name = if a[1].is_null() { String::new() } else { crate::native::text(vm, &a[1])? };
        let found = packed(e, vm, id)?.into_iter().find(|(n, _)| *n == name).map(|(_, v)| v);
        match found {
            Some(s) if !s.is_null() => super::core::clone_object(e, vm, &s, None).map(Some),
            _ => Ok(Some(Value::Null)),
        }
    });
    on(vm, e, SA, &["GetSprites", "GetSpritesScripting"], 1, false, |e, vm, a| {
        let id = me(e, a)?;
        let all: Vec<Value> = packed(e, vm, id)?.into_iter().map(|(_, v)| v).collect();
        Ok(Some(Value::I32(fill(e, vm, &a[1], all)?)))
    });
    on(vm, e, SA, &["GetSpritesByName", "GetSpritesWithNameScripting"], 2, false, |e, vm, a| {
        let id = me(e, a)?;
        let name = if a[2].is_null() { String::new() } else { crate::native::text(vm, &a[2])? };
        let all: Vec<Value> = packed(e, vm, id)?.into_iter().filter(|(n, _)| *n == name).map(|(_, v)| v).collect();
        Ok(Some(Value::I32(fill(e, vm, &a[1], all)?)))
    });

    // ---- ConstantForce (applied by the physics step) ----
    props::table(vm, e, "UnityEngine.ConstantForce", &[
        ("force", "m_Force", P::Vec3([0.0; 3])),
        ("relativeForce", "m_RelativeForce", P::Vec3([0.0; 3])),
        ("torque", "m_Torque", P::Vec3([0.0; 3])),
        ("relativeTorque", "m_RelativeTorque", P::Vec3([0.0; 3])),
    ]);

    // ---- BillboardAsset ----
    const BA: &str = "UnityEngine.BillboardAsset";
    on(vm, e, BA, &["Internal_Create"], 1, true, |e, vm, a| {
        super::material::new_asset(e, vm, a[0].as_object()?, 226, "", managed::Fields::default())?;
        Ok(None)
    });
    props::table(vm, e, BA, &[
        ("width", "width", P::Float(0.0)),
        ("height", "height", P::Float(0.0)),
        ("bottom", "bottom", P::Float(0.0)),
        ("material", "material", P::Object),
    ]);
    // Arrays: imageTexCoords (Vector4), vertices (Vector2), indices (UInt16).
    fn read_list(e: &Engine, id: i32, field: &str, n: usize) -> R<Vec<Vec<f32>>> {
        props::with_fields(e, id, |f, _| match props::field(f, field) {
            Some(managed::Value::Array(items)) => items.iter().map(|x| props::floats(Some(x), n).unwrap_or_else(|| vec![props::num(Some(x)).unwrap_or(0.0) as f32; n])).collect(),
            _ => Vec::new(),
        })
    }
    fn values(e: &Engine, vm: &mut Runtime, field: &str, items: Vec<Vec<f32>>) -> R<Vec<Value>> {
        items.into_iter().map(|c| match field {
            "imageTexCoords" => e.layouts.make(vm, "UnityEngine.Vector4", &c),
            "vertices" => e.layouts.make(vm, "UnityEngine.Vector2", &c),
            _ => Ok(Value::I32(c[0] as i32)),
        }).collect()
    }
    fn store(e: &Engine, vm: &mut Runtime, id: i32, field: &str, items: &[Value]) -> R<()> {
        let list = items.iter().map(|v| Ok(match field {
            "imageTexCoords" => managed::Value::Floats(e.layouts.read(vm, "UnityEngine.Vector4", v)?),
            "vertices" => managed::Value::Floats(e.layouts.read(vm, "UnityEngine.Vector2", v)?),
            _ => managed::Value::Int(i64::from(v.as_i32()? as u16)),
        })).collect::<R<Vec<_>>>()?;
        props::update_fields(e, id, |f| props::set_field(f, field, managed::Value::Array(list)))
    }
    for (field, n, element, count) in [("imageTexCoords", 4usize, "UnityEngine.Vector4", "get_imageCount"), ("vertices", 2, "UnityEngine.Vector2", "get_vertexCount"), ("indices", 1, "System.UInt16", "get_indexCount")] {
        let cap = |s: &str| format!("{}{}", s[..1].to_uppercase(), &s[1..]);
        let get: &'static str = Box::leak(format!("Get{}", cap(field)).into_boxed_str());
        let get_list: &'static str = Box::leak(format!("Get{}Internal", cap(field)).into_boxed_str());
        let set: &'static str = Box::leak(format!("Set{}", cap(field)).into_boxed_str());
        let set_list: &'static str = Box::leak(format!("Set{}InternalList", cap(field)).into_boxed_str());
        on(vm, e, BA, &[count], 0, false, move |e, _, a| Ok(Some(Value::I32(read_list(e, me(e, a)?, field, n)?.len() as i32))));
        on(vm, e, BA, &[get], 0, false, move |e, vm, a| {
            let items = read_list(e, me(e, a)?, field, n)?;
            let vals = values(e, vm, field, items)?;
            let ty = if element.starts_with("System.") { vm.builtin(element) } else { e.managed_type(vm, element)? };
            Ok(Some(Value::Object(vm.new_array(ty, vals)?)))
        });
        on(vm, e, BA, &[get_list], 1, false, move |e, vm, a| {
            let items = read_list(e, me(e, a)?, field, n)?;
            let vals = values(e, vm, field, items)?;
            vm.list_assign(a[1].as_object()?, vals)?;
            Ok(None)
        });
        on(vm, e, BA, &[set], 1, false, move |e, vm, a| {
            let id = me(e, a)?;
            let items = if a[1].is_null() { Vec::new() } else { vm.array_values(&a[1])? };
            store(e, vm, id, field, &items)?;
            Ok(None)
        });
        on(vm, e, BA, &[set_list], 1, false, move |e, vm, a| {
            let id = me(e, a)?;
            let items = vm.list_values(a[1].as_object()?)?;
            store(e, vm, id, field, &items)?;
            Ok(None)
        });
    }
    if e.unity_version.starts_with("5.") {
        for (method,n) in [("MakePreviewMesh",1),("MakeRenderMesh",1),("MakeRenderMesh",4)] {
            on(vm,e,BA,&[method],n,false,move |e,_,a|{
                let id=me(e,a)?;
                let mesh=e.world()?.id(&a[1])?;
                let vertices=read_list(e,id,"vertices",2)?;
                let indices=read_list(e,id,"indices",1)?;
                let dimensions=props::with_fields(e,id,|f,_| ["width","height","bottom"].map(|k|props::num(props::field(f,k)).unwrap_or(0.) as f32))?;
                let params = if n==4 {
                    Some(Vec4::new(a[2].as_f32()?,a[3].as_f32()?,a[4].as_f32()?,0.))
                }else{None};
                let geometry=billboard5::make(&vertices,&indices,dimensions,method=="MakePreviewMesh",params)?;
                e.gfx()?.store_mesh(mesh,geometry);
                Ok(None)
            });
        }
    }
    if e.unity_version.starts_with("5.") {
        let instance = e.unity_version.starts_with("5.0.") || e.unity_version.starts_with("5.1.");
        let legacy = instance || e.unity_version.starts_with("5.2.");
        on(vm, e, BA, &["MakeMaterialProperties"], if instance { 5 } else { 2 }, false, move |e, vm, a| {
            let id = me(e, a)?;
            let ptr = super::renderer::block(e, vm, &a[1])?.0;
            let camera = e.world()?.id(&a[2])?;
            let camera_to_world = super::camera::view(e, camera)?.world_to_camera.inverse();
            let images = read_list(e, id, "imageTexCoords", 4)?;
            let (dimensions, rotated) = props::with_fields(e, id, |f, _| {
                let rotated = match f.get("rotated") {
                    Some(managed::Value::Array(items)) => items.iter().map(|v| props::num(Some(v)).unwrap_or(0.) != 0.).collect(),
                    Some(managed::Value::Bytes(items)) => items.iter().map(|&v| v != 0).collect(),
                    _ => Vec::new(),
                };
                (["width", "height", "bottom"].map(|k| props::num(f.get(k)).unwrap_or(0.) as f32), rotated)
            })?;
            let scale = if instance {
                Some(Vec4::new(a[3].as_f32()?, a[4].as_f32()?, a[5].as_f32()?, 0.))
            } else { None };
            let block = billboard5::properties(camera_to_world, dimensions, &images, &rotated, legacy, scale)?;
            e.native_set(ptr, super::values::NativeValue::Block(block))?;
            Ok(None)
        });
    } else {
        on(vm, e, BA, &["MakeMaterialProperties"], 2, false, |_, _, _| {
            Err(host("BillboardAsset.MakeMaterialProperties: unsupported shader property layout"))
        });
    }
    super::substance::install(vm, e);
    let _ = Vec4::ZERO;
}
