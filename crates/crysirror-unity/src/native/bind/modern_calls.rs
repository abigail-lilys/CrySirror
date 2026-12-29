// SPDX-License-Identifier: MPL-2.0
//! InternalCalls renamed or given extra operands since 2020.1. Each entry
//! rearranges operands for the shared handler of the same operation; an
//! operand that would change the result is honoured or refused, never dropped.
use super::{Engine, R, Runtime, Shared, Value, generated_wrappers::release, material, on, props};
use crate::native::{
    host,
    math::{bool_arg, boolean},
    text,
};
use glam::Vec3;

type Call = (&'static str, &'static str, usize, bool);
const STATIC: bool = true;
const INSTANCE: bool = false;

const T: &str = "UnityEngine.Transform";
const T2: &str = "UnityEngine.Texture2D";
const MA: &str = "UnityEngine.Material";
const PB: &str = "UnityEngine.MaterialPropertyBlock";

/// Serve `new` with the handler registered as `known`.
fn alias(vm: &mut Runtime, e: &Shared, new: Call, known: Call, arrange: impl Fn(&[Value]) -> R<Vec<Value>> + Send + Sync + Clone + 'static) {
    if vm.has_any_binding(new.0, new.1, new.2, new.3) {
        return;
    }
    let Some(shared) = super::generated_wrappers::shared(vm, e, known.0, known.1, known.2, known.3) else { return };
    on(vm, e, new.0, &[new.1], new.2, new.3, move |_, vm, a| shared(vm, &arrange(a)?));
}

fn same(a: &[Value]) -> R<Vec<Value>> {
    Ok(a.to_vec())
}

pub(super) fn install(vm: &mut Runtime, e: &Shared) {
    // Late 2019.4 patches already carry the marker calls.
    if e.since(2019, 4) {
        profiler(vm, e);
    }
    if release(&e.unity_version) < 2020 {
        return;
    }
    scenes(vm, e);
    memory(vm, e);
    transforms(vm, e);
    textures(vm, e);
    materials(vm, e);
    keywords(vm, e);
    components(vm, e);
    device(vm, e);
    renamed(vm, e);
}

/// The marker catalogue without a recorder: samples have no consumer, as in
/// a player whose profiler is not connected.
fn profiler(vm: &mut Runtime, e: &Shared) {
    use super::instrument::{find_marker, marker, marker_handle, marker_name, marker_pointer};
    const U: &str = "Unity.Profiling.LowLevel.Unsafe.ProfilerUnsafeUtility";
    on(vm, e, U, &["CreateMarker"], 4, STATIC, |e, vm, a| {
        let handle = marker(&text(vm, &a[0])?);
        Ok(Some(Value::NativeInt(marker_pointer(e, vm, handle)?)))
    });
    on(vm, e, U, &["GetMarker"], 1, STATIC, |e, vm, a| {
        let handle = find_marker(&text(vm, &a[0])?).unwrap_or(0);
        Ok(Some(Value::NativeInt(marker_pointer(e, vm, handle)?)))
    });
    // (char* or UTF-8 name, length, ...).
    for (name, wide) in [("CreateMarker_Unsafe", true), ("CreateMarker__Unmanaged", false)] {
        on(vm, e, U, &[name], 5, STATIC, move |e, vm, a| {
            let name = native_name(vm, &a[0], &a[1], wide)?;
            Ok(Some(Value::NativeInt(marker_pointer(e, vm, marker(&name))?)))
        });
    }
    for (name, arity) in [
        ("BeginSample", 1), ("EndSample", 1), ("BeginSampleWithMetadata", 3), ("SingleSampleWithMetadata", 3), ("Internal_BeginWithObject", 2),
        ("SetMarkerMetadata", 5), ("SetMarkerMetadata_Unsafe", 6), ("SetMarkerMetadata__Unmanaged", 6), ("FlushCounterValue", 1),
    ] {
        on(vm, e, U, &[name], arity, STATIC, |_, _, _| Ok(None));
    }
    on(vm, e, U, &["Internal_GetName"], 1, STATIC, |e, vm, a| e.string(vm, &marker_name(marker_handle(e, a[0].as_native_int()?))));
    // A counter is storage the managed side writes through the result.
    let counter = |e: &Engine, vm: &mut Runtime, out: &Value, name: &str, size: &Value| -> R<Option<Value>> {
        let size = usize::try_from(size.as_i32()?).ok().filter(|n| (1..=4096).contains(n)).ok_or_else(|| host("profiler counter size"))?;
        let at = vm.allocate_domain_storage(size, 16)?;
        vm.write_native(at, &vec![0; size])?;
        let pointer = marker_pointer(e, vm, marker(name))?;
        crate::native::math::put(vm, out, Value::NativeInt(pointer))?;
        Ok(Some(Value::NativeInt(at as isize)))
    };
    on(vm, e, U, &["CreateCounterValue"], 8, STATIC, move |e, vm, a| {
        let name = text(vm, &a[1])?;
        counter(e, vm, &a[0], &name, &a[6])
    });
    for (name, wide) in [("CreateCounterValue_Unsafe", true), ("CreateCounterValue__Unmanaged", false)] {
        on(vm, e, U, &[name], 9, STATIC, move |e, vm, a| {
            let name = native_name(vm, &a[1], &a[2], wide)?;
            counter(e, vm, &a[0], &name, &a[7])
        });
    }
}

pub(super) fn native_name(vm: &mut Runtime, at: &Value, len: &Value, wide: bool) -> R<String> {
    let len = usize::try_from(len.as_i32()?).ok().filter(|n| *n <= 4096).ok_or_else(|| host("profiler name length"))?;
    let bytes = vm.read_native(at.as_native_int()? as usize, if wide { len * 2 } else { len })?;
    if wide {
        let units: Vec<u16> = bytes.chunks_exact(2).map(|b| u16::from_le_bytes([b[0], b[1]])).collect();
        String::from_utf16(&units).map_err(|_| host("invalid UTF-16 profiler name"))
    } else {
        String::from_utf8(bytes).map_err(|_| host("invalid UTF-8 profiler name"))
    }
}

/// Externs which became private halves of a managed property or overload.
fn renamed(vm: &mut Runtime, e: &Shared) {
    const CAM: &str = "UnityEngine.Camera";
    const LIGHT: &str = "UnityEngine.Light";
    const INPUT: &str = "UnityEngine.Input";
    const RB2: &str = "UnityEngine.Rigidbody2D";
    let calls: [(Call, &'static str); 22] = [
        ((CAM, "get_currentInternal", 0, STATIC), "get_current"),
        ((CAM, "get_layerCullSphericalInternal", 0, INSTANCE), "get_layerCullSpherical"),
        ((CAM, "set_layerCullSphericalInternal", 1, INSTANCE), "set_layerCullSpherical"),
        ((CAM, "get_stereoTargetEyeInternal", 0, INSTANCE), "get_stereoTargetEye"),
        ((CAM, "set_stereoTargetEyeInternal", 1, INSTANCE), "set_stereoTargetEye"),
        ((CAM, "GetCommandBuffersImpl", 1, INSTANCE), "GetCommandBuffers"),
        ((CAM, "RemoveCommandBuffersImpl", 1, INSTANCE), "RemoveCommandBuffers"),
        ((CAM, "RemoveAllCommandBuffersImpl", 0, INSTANCE), "RemoveAllCommandBuffers"),
        ((LIGHT, "GetCommandBuffersInternal", 1, INSTANCE), "GetCommandBuffers"),
        ((LIGHT, "AddCommandBufferInternal", 3, INSTANCE), "AddCommandBuffer"),
        ((LIGHT, "AddCommandBufferAsyncInternal", 4, INSTANCE), "AddCommandBufferAsync"),
        ((LIGHT, "RemoveCommandBufferInternal", 2, INSTANCE), "RemoveCommandBuffer"),
        ((LIGHT, "RemoveCommandBuffersInternal", 1, INSTANCE), "RemoveCommandBuffers"),
        ((LIGHT, "RemoveAllCommandBuffersInternal", 0, INSTANCE), "RemoveAllCommandBuffers"),
        ((INPUT, "GetMousePresentInternal", 0, STATIC), "get_mousePresent"),
        ((INPUT, "GetTouchSupportedInternal", 0, STATIC), "get_touchSupported"),
        ((RB2, "AddForce_Internal_Injected", 2, INSTANCE), "AddForce_Injected"),
        ((RB2, "AddRelativeForce_Internal_Injected", 2, INSTANCE), "AddRelativeForce_Injected"),
        (("UnityEngine.GameObject", "CompareTag_Internal", 1, INSTANCE), "CompareTag"),
        (("UnityEngine.Animation", "RemoveClipNamed", 1, INSTANCE), "RemoveClip2"),
        ((T2, "IgnoreMipmapLimit", 0, INSTANCE), "get_ignoreMipmapLimit"),
        (("UnityEngine.Resources", "IsInstanceLoaded", 1, STATIC), "InstanceIDIsValid"),
    ];
    for (new, known) in calls {
        alias(vm, e, new, (new.0, known, new.2, new.3), same);
    }
}

fn scenes(vm: &mut Runtime, e: &Shared) {
    const OLD: &str = "UnityEngine.SceneManagement.SceneManager";
    const API: &str = "UnityEngine.SceneManagement.SceneManagerAPIInternal";
    for (name, old, arity) in [
        ("GetNumScenesInBuildSettings", "get_sceneCountInBuildSettings", 0),
        ("GetSceneByBuildIndex_Injected", "GetSceneByBuildIndex_Injected", 2),
        ("LoadSceneAsyncNameIndexInternal_Injected", "LoadSceneAsyncNameIndexInternal_Injected", 4),
        ("UnloadSceneNameIndexInternal", "UnloadSceneNameIndexInternal", 5),
    ] {
        alias(vm, e, (API, name, arity, STATIC), (OLD, old, arity, STATIC), same);
    }
    alias(vm, e, ("UnityEngine.ResourcesAPIInternal", "FindShaderByName", 1, STATIC), ("UnityEngine.Shader", "Find", 1, STATIC), same);
    alias(vm, e, ("UnityEngine.Resources", "InstanceIDToObject", 1, STATIC), ("UnityEngine.Object", "FindObjectFromInstanceID", 1, STATIC), same);
    alias(vm, e, ("UnityEngine.Resources", "InstanceIDIsValid", 1, STATIC), ("UnityEngine.Object", "DoesObjectWithInstanceIDExist", 1, STATIC), same);
    const TIME: &str = "UnityEngine.Time";
    on(vm, e, TIME, &["get_realtimeSinceStartupAsDouble"], 0, STATIC, |e, _, _| Ok(Some(Value::F64(e.clock()?.realtime))));
    on(vm, e, TIME, &["get_timeSinceLevelLoadAsDouble"], 0, STATIC, |e, _, _| {
        let c = e.clock()?;
        Ok(Some(Value::F64(c.current_time() - c.level_load_time)))
    });
}

fn memory(vm: &mut Runtime, e: &Shared) {
    // Do not preempt the typed allocator (including its ownership and
    // label checks) with an untracked alias on a mismatched player.
    if props::mono6::conflicting_core_target(vm, e) {
        return;
    }
    // The tracked forms add the caller's stack depth for leak reports.
    const U: &str = "Unity.Collections.LowLevel.Unsafe.UnsafeUtility";
    alias(vm, e, (U, "MallocTracked", 4, STATIC), (U, "Malloc", 3, STATIC), |a| Ok(a[..3].to_vec()));
    alias(vm, e, (U, "FreeTracked", 2, STATIC), (U, "Free", 2, STATIC), same);
}

fn transforms(vm: &mut Runtime, e: &Shared) {
    for (name, position, rotation) in [
        ("GetPositionAndRotation", "get_position_Injected", "get_rotation_Injected"),
        ("GetLocalPositionAndRotation", "get_localPosition_Injected", "get_localRotation_Injected"),
        ("SetLocalPositionAndRotation_Injected", "set_localPosition_Injected", "set_localRotation_Injected"),
    ] {
        let (Some(p), Some(q)) = (super::generated_wrappers::shared(vm, e, T, position, 1, INSTANCE), super::generated_wrappers::shared(vm, e, T, rotation, 1, INSTANCE)) else { continue };
        on(vm, e, T, &[name], 2, INSTANCE, move |_, vm, a| {
            p(vm, &[a[0].clone(), a[1].clone()])?;
            q(vm, &[a[0].clone(), a[2].clone()])
        });
    }
    on(vm, e, T, &["MoveAfterSibling"], 2, INSTANCE, |e, _, a| {
        let mut w = e.world()?;
        let (tr, after) = (w.id(&a[0])?, w.id(&a[1])?);
        let (parent, other) = (w.tr(tr)?.parent, w.tr(after)?.parent);
        if parent != other {
            return Err(host("Transform.MoveAfterSibling needs a sibling"));
        }
        if tr == after {
            return Ok(None);
        }
        let place = |list: &mut Vec<i32>, item: i32, after: i32| {
            list.retain(|&i| i != item);
            let at = list.iter().position(|&i| i == after).map_or(list.len(), |i| i + 1);
            list.insert(at, item);
        };
        match parent {
            Some(p) => place(&mut w.tr_mut(p)?.children, tr, after),
            None => {
                let (go, sibling) = (w.tr(tr)?.go, w.tr(after)?.go);
                let scene = w.go(go)?.scene;
                if w.go(sibling)?.scene != scene {
                    return Err(host("Transform.MoveAfterSibling needs a root of the same scene"));
                }
                if let Some(roots) = w.roots_mut(scene) {
                    place(roots, go, sibling);
                }
            }
        }
        Ok(None)
    });
    // Only (count, source, count, destination) is accepted; another operand
    // order fails below. Source and destination may be one buffer.
    for (name, inverse, kind) in [
        ("TransformPoints", false, 0u8),
        ("TransformVectors", false, 1),
        ("TransformDirections", false, 2),
        ("InverseTransformPoints", true, 0),
        ("InverseTransformVectors", true, 1),
        ("InverseTransformDirections", true, 2),
    ] {
        on(vm, e, T, &[name], 4, INSTANCE, move |e, vm, a| {
            let (Value::I32(count), Value::I32(capacity)) = (&a[1], &a[3]) else {
                return Err(host(format!("Transform.{name}: unknown operand order")));
            };
            let count = usize::try_from(*count).map_err(|_| host("negative vector count"))?;
            if usize::try_from(*capacity).ok() != Some(count) {
                return Err(host(format!("Transform.{name}: buffers differ in length")));
            }
            let (matrix, rotation) = {
                let w = e.world()?;
                let tr = w.id(&a[0])?;
                (w.world_matrix(tr)?, w.world_rotation(tr)?)
            };
            let (matrix, rotation) = if inverse { (matrix.inverse(), rotation.inverse()) } else { (matrix, rotation) };
            let points = read_vec3s(vm, &a[2], count)?;
            let out: Vec<Vec3> = points
                .into_iter()
                .map(|p| match kind {
                    0 => matrix.transform_point3(p),
                    1 => matrix.transform_vector3(p),
                    _ => rotation * p,
                })
                .collect();
            write_vec3s(vm, &a[4], &out)?;
            Ok(None)
        });
    }
}

/// `count` consecutive Vector3 at a native address.
pub(super) fn read_vec3s(vm: &mut Runtime, at: &Value, count: usize) -> R<Vec<Vec3>> {
    if count == 0 {
        return Ok(Vec::new());
    }
    let bytes = count.checked_mul(12).ok_or_else(|| host("vector buffer length"))?;
    let bytes = vm.read_native(at.as_native_int()? as usize, bytes)?;
    let f = |b: &[u8]| f32::from_le_bytes([b[0], b[1], b[2], b[3]]);
    Ok(bytes.chunks_exact(12).map(|b| Vec3::new(f(b), f(&b[4..]), f(&b[8..]))).collect())
}

pub(super) fn write_vec3s(vm: &mut Runtime, at: &Value, values: &[Vec3]) -> R<()> {
    if values.is_empty() {
        return Ok(());
    }
    let bytes: Vec<u8> = values.iter().flat_map(|v| v.to_array()).flat_map(f32::to_le_bytes).collect();
    Ok(vm.write_native(at.as_native_int()? as usize, &bytes)?)
}

fn textures(vm: &mut Runtime, e: &Shared) {
    // Texture2D has the single image 0.
    fn only_image(v: &Value) -> R<()> {
        if v.as_i32()? == 0 { Ok(()) } else { Err(host("Texture2D has a single image")) }
    }
    on(vm, e, T2, &["GetPixelImpl_Injected"], 5, INSTANCE, |e, vm, a| {
        only_image(&a[1])?;
        material::sample_image(e, vm, a, false)
    });
    alias(vm, e, (T2, "SetPixelImpl_Injected", 5, INSTANCE), (T2, "SetPixelImpl_Injected", 4, INSTANCE), |a| {
        only_image(&a[1])?;
        Ok(vec![a[0].clone(), a[2].clone(), a[3].clone(), a[4].clone(), a[5].clone()])
    });
    on(vm, e, T2, &["GetPixelBilinearImpl_Injected"], 5, INSTANCE, |e, vm, a| {
        only_image(&a[1])?;
        material::sample_image(e, vm, a, true)
    });
    const CUBE: &str = "UnityEngine.Cubemap";
    alias(vm, e, (CUBE, "GetPixelImpl_Injected", 5, INSTANCE), (CUBE, "GetPixelImpl_Injected", 4, INSTANCE), |a| {
        base_level(&a[2])?;
        Ok(vec![a[0].clone(), a[1].clone(), a[3].clone(), a[4].clone(), a[5].clone()])
    });
    alias(vm, e, (CUBE, "SetPixelImpl_Injected", 5, INSTANCE), (CUBE, "SetPixelImpl_Injected", 4, INSTANCE), |a| {
        base_level(&a[2])?;
        Ok(vec![a[0].clone(), a[1].clone(), a[3].clone(), a[4].clone(), a[5].clone()])
    });
    fn base_level(v: &Value) -> R<()> {
        if v.as_i32()? == 0 { Ok(()) } else { Err(host("single cubemap texels below mip 0 are not implemented")) }
    }

    alias(vm, e, (T2, "ReinitializeImpl", 2, INSTANCE), (T2, "ResizeImpl", 2, INSTANCE), same);
    alias(vm, e, (T2, "ReinitializeWithTextureFormatImpl", 4, INSTANCE), (T2, "ResizeWithFormatImpl", 4, INSTANCE), same);
    alias(vm, e, (T2, "ReinitializeWithFormatImpl", 4, INSTANCE), (T2, "ResizeWithFormatImpl", 4, INSTANCE), |a| {
        let mut a = a.to_vec();
        a[3] = Value::I32(super::graphics_format::texture_id(a[3].as_i32()?)?);
        Ok(a)
    });

    // 2021.3 passes the colour space beside the format. The format already
    // names its transfer function, so the two must agree where it has one.
    let Some(create) = super::generated_wrappers::shared(vm, e, T2, "Internal_CreateImpl", 7, STATIC) else { return };
    // 2022.3 appends the mipmap limit group; Unity 6 puts the flag which
    // ignores that limit before it.
    for arity in 8usize..=10 {
        let create = create.clone();
        on(vm, e, T2, &["Internal_CreateImpl"], arity, STATIC, move |e, vm, a| {
            // 2022.2 has the group but not the colour space.
            if arity == 8 && !matches!(a[7], Value::NativeInt(_)) {
                if !a[7].is_null() && !text(vm, &a[7])?.is_empty() {
                    e.warn("Texture2D mipmap limit groups are not applied");
                }
                return create(vm, &a[..7]);
            }
            let limited = match arity {
                9 => Some(&a[8]),
                10 if !bool_arg(&a[8])? => Some(&a[9]),
                _ => None,
            };
            if let Some(group) = limited
                && !group.is_null()
                && !text(vm, group)?.is_empty()
            {
                e.warn("Texture2D mipmap limit groups are not applied");
            }
            color_space(&a[4], &a[5])?;
            create(vm, &[&a[..5], &a[6..8]].concat())
        });
    }
    // The other shapes take (…, mipCount, format, colour space, flags, …).
    const T3: &str = "UnityEngine.Texture3D";
    const CREATE: &str = "Internal_CreateImpl";
    for (ty, new, space, known) in [
        ("UnityEngine.Cubemap", 7usize, 4usize, 6usize),
        ("UnityEngine.CubemapArray", 7, 5, 6),
        (T3, 9, 6, 8),
        ("UnityEngine.Texture2DArray", 8, 6, 7),
    ] {
        alias(vm, e, (ty, CREATE, new, STATIC), (ty, CREATE, known, STATIC), move |a| {
            color_space(&a[space - 1], &a[space])?;
            let mut a = a.to_vec();
            a.remove(space);
            Ok(a)
        });
    }
    // Unity 6 appends (ignoreMipmapLimit, mipmapLimitGroupName).
    const ARRAY: &str = "UnityEngine.Texture2DArray";
    if let Some(create) = super::generated_wrappers::shared(vm, e, ARRAY, CREATE, 8, STATIC) {
        on(vm, e, ARRAY, &[CREATE], 10, STATIC, move |e, vm, a| {
            if !bool_arg(&a[8])? && !a[9].is_null() && !text(vm, &a[9])?.is_empty() {
                e.warn("Texture2DArray mipmap limit groups are not applied");
            }
            create(vm, &a[..8])
        });
    }
}

/// `TextureColorSpace`: Linear 0, sRGB 1. Formats without an sRGB variant
/// report sRGB for non-linear textures too; sampling is unaffected.
fn color_space(format: &Value, space: &Value) -> R<()> {
    let srgb = super::format_utility::traits(format.as_i32()?).ok_or_else(|| host("unknown graphics transfer format"))?.srgb;
    match (space.as_i32()?, srgb) {
        (0, false) | (1, _) => Ok(()),
        (0, true) => Err(host("linear colour space with an sRGB graphics format")),
        (other, _) => Err(host(format!("unknown TextureColorSpace {other}"))),
    }
}

fn property(e: &Engine, v: &Value) -> R<String> {
    Ok(e.gfx()?.property_name(v.as_i32()?))
}

fn materials(vm: &mut Runtime, e: &Shared) {
    // Shader property types: Color 0, Vector 1, Float 2, Range 3, Texture 4,
    // Int 5. A colour is a vector to HasVector.
    for (name, types) in [("HasFloatImpl", &[2i64, 3][..]), ("HasVectorImpl", &[0, 1]), ("HasTextureImpl", &[4]), ("HasIntImpl", &[5])] {
        on(vm, e, MA, &[name], 1, INSTANCE, move |e, vm, a| {
            let id = e.world()?.id(&a[0])?;
            let n = property(e, &a[1])?;
            let m = material::material(e, vm, id)?;
            Ok(boolean(material::declared_property(e, &m, &n)?.is_some_and(|(ty, _)| types.contains(&ty))))
        });
    }
    // Property blocks hold what was set, independent of any shader.
    for (name, kind) in [("HasFloatImpl", 0u8), ("HasVectorImpl", 1), ("HasTextureImpl", 2), ("HasMatrixImpl", 3), ("HasPropertyImpl", 4)] {
        on(vm, e, PB, &[name], 1, INSTANCE, move |e, vm, a| {
            let n = property(e, &a[1])?;
            let (_, b) = super::renderer::block(e, vm, &a[0])?;
            let has = [b.floats.contains_key(&n), b.colors.contains_key(&n), b.textures.contains_key(&n), b.matrices.contains_key(&n)];
            Ok(boolean(has.get(usize::from(kind)).copied().unwrap_or_else(|| has.contains(&true))))
        });
    }
}

/// The name of a `LocalKeyword` or `GlobalKeyword`, by value or by
/// reference. From 6000.2 a global keyword holds only its index.
pub(super) fn keyword_name(e: &Engine, vm: &mut Runtime, keyword: &Value) -> R<String> {
    let v = crate::native::math::deref(vm, keyword)?;
    let Value::Struct(s) = &v else { return Err(host("a shader keyword is a struct")) };
    for (field, value) in &s.fields {
        if vm.assembly(field.assembly)?.field(field.token)?.name == "m_Name" {
            return text(vm, value);
        }
    }
    let index = usize::try_from(super::physics::member(vm, &v, "m_Index")?.as_i32()?).map_err(|_| host("shader keyword index"))?;
    e.gfx()?.keyword_names.name(index).map(Into::into).ok_or_else(|| host("shader keyword without a name"))
}

pub(super) fn set_material_keyword(e: &Engine, vm: &mut Runtime, this: &Value, name: String, enable: bool) -> R<()> {
    let id = e.world()?.id(this)?;
    material::update_material(e, vm, id, |m| {
        m.keywords.retain(|k| *k != name);
        if enable {
            m.keywords.push(name);
        }
    })
}

fn set_global_keyword(e: &Engine, name: String, enable: bool) -> R<()> {
    let mut g = e.gfx()?;
    g.record_global_keyword(&name);
    g.global_keywords.retain(|k| *k != name);
    if enable {
        g.global_keywords.push(name);
    }
    Ok(())
}

fn keywords(vm: &mut Runtime, e: &Shared) {
    for (name, enable) in [("EnableLocalKeyword_Injected", true), ("DisableLocalKeyword_Injected", false)] {
        on(vm, e, MA, &[name], 1, INSTANCE, move |e, vm, a| {
            let k = keyword_name(e, vm, &a[1])?;
            set_material_keyword(e, vm, &a[0], k, enable)?;
            Ok(None)
        });
    }
    on(vm, e, MA, &["SetLocalKeyword_Injected"], 2, INSTANCE, |e, vm, a| {
        let k = keyword_name(e, vm, &a[1])?;
        set_material_keyword(e, vm, &a[0], k, bool_arg(&a[2])?)?;
        Ok(None)
    });
    on(vm, e, MA, &["IsLocalKeywordEnabled_Injected"], 1, INSTANCE, |e, vm, a| {
        let k = keyword_name(e, vm, &a[1])?;
        let id = e.world()?.id(&a[0])?;
        Ok(boolean(material::material(e, vm, id)?.keywords.contains(&k)))
    });
    on(vm, e, MA, &["SetEnabledKeywords"], 1, INSTANCE, |e, vm, a| {
        let mut names = Vec::new();
        for k in crate::native::serial::array_items(vm, &a[1])? {
            names.push(keyword_name(e, vm, &k)?);
        }
        let id = e.world()?.id(&a[0])?;
        material::update_material(e, vm, id, |m| m.keywords = names)?;
        Ok(None)
    });
    const SH: &str = "UnityEngine.Shader";
    for (name, enable) in [("EnableKeywordFast_Injected", true), ("DisableKeywordFast_Injected", false)] {
        on(vm, e, SH, &[name], 1, STATIC, move |e, vm, a| {
            let k = keyword_name(e, vm, &a[0])?;
            set_global_keyword(e, k, enable)?;
            Ok(None)
        });
    }
    on(vm, e, SH, &["SetKeywordFast_Injected"], 2, STATIC, |e, vm, a| {
        let k = keyword_name(e, vm, &a[0])?;
        set_global_keyword(e, k, bool_arg(&a[1])?)?;
        Ok(None)
    });
    on(vm, e, SH, &["IsKeywordEnabledFast_Injected"], 1, STATIC, |e, vm, a| {
        let k = keyword_name(e, vm, &a[0])?;
        Ok(boolean(e.gfx()?.global_keywords.contains(&k)))
    });
}

fn components(vm: &mut Runtime, e: &Shared) {
    // 2022.2 physical camera. The defaults are those of `Camera.Reset`.
    use props::P;
    props::table(vm, e, "UnityEngine.Camera", &[
        ("iso", "m_Iso", P::Int(200)),
        ("shutterSpeed", "m_ShutterSpeed", P::Float(0.005)),
        ("aperture", "m_Aperture", P::Float(16.0)),
        ("focusDistance", "m_FocusDistance", P::Float(10.0)),
        ("bladeCount", "m_BladeCount", P::Int(5)),
        ("curvature", "m_Curvature", P::Vec2([2.0, 11.0])),
        ("barrelClipping", "m_BarrelClipping", P::Float(0.25)),
        ("anamorphism", "m_Anamorphism", P::Float(0.0)),
    ]);
    const RB: &str = "UnityEngine.Rigidbody";
    if let (Some(p), Some(q)) = (super::generated_wrappers::shared(vm, e, RB, "MovePosition_Injected", 1, INSTANCE), super::generated_wrappers::shared(vm, e, RB, "MoveRotation_Injected", 1, INSTANCE)) {
        on(vm, e, RB, &["Move_Injected"], 2, INSTANCE, move |_, vm, a| {
            p(vm, &[a[0].clone(), a[1].clone()])?;
            q(vm, &[a[0].clone(), a[2].clone()])
        });
    }
    // Unscaled is the older single-operand bake.
    const SM: &str = "UnityEngine.SkinnedMeshRenderer";
    alias(vm, e, (SM, "BakeMesh", 2, INSTANCE), (SM, "BakeMesh", 1, INSTANCE), |a| {
        if bool_arg(&a[2])? {
            return Err(host("SkinnedMeshRenderer.BakeMesh with useScale is not implemented"));
        }
        Ok(a[..2].to_vec())
    });
    alias(vm, e, ("UnityEngine.Mesh", "get_bindposeCount", 0, INSTANCE), ("UnityEngine.Mesh", "GetBindposeCount", 0, INSTANCE), same);
    const TA: &str = "UnityEngine.TextAsset";
    alias(vm, e, (TA, "GetDataSize", 0, INSTANCE), (TA, "get_dataSize", 0, INSTANCE), same);
    const GUI: &str = "UnityEngine.GUIUtility";
    for (name, arity) in [("get_imeCompositionMode", 0), ("set_imeCompositionMode", 1)] {
        alias(vm, e, (GUI, name, arity, STATIC), ("UnityEngine.Input", name, arity, STATIC), same);
    }
    alias(vm, e, (GUI, "Internal_GetControlID_Injected", 3, STATIC), (GUI, "GetControlID_Injected", 3, STATIC), same);
    const EC: &str = "UnityEngine.EdgeCollider2D";
    if let Some(get) = super::generated_wrappers::shared(vm, e, EC, "get_points", 0, INSTANCE) {
        on(vm, e, EC, &["GetPoints"], 1, INSTANCE, move |_, vm, a| {
            let points = get(vm, &a[..1])?.unwrap_or(Value::Null);
            let points = crate::native::serial::array_items(vm, &points)?;
            let n = points.len() as i32;
            vm.list_assign(a[1].as_object()?, points)?;
            Ok(Some(Value::I32(n)))
        });
    }
    for ty in ["UnityEngine.LineRenderer", "UnityEngine.TrailRenderer"] {
        let count = super::generated_wrappers::shared(vm, e, ty, "get_positionCount", 0, INSTANCE);
        let get = super::generated_wrappers::shared(vm, e, ty, "GetPosition_Injected", 2, INSTANCE);
        if count.is_none() || get.is_none() {
            continue;
        }
        on(vm, e, ty, &["GetPositionsWithNativeContainer"], 2, INSTANCE, |e, vm, a| {
            let id = e.world()?.id(&a[0])?;
            let all = super::lines::positions(e, id)?;
            let n = all.len().min(usize::try_from(a[2].as_i32()?).map_err(|_| host("negative position count"))?);
            write_vec3s(vm, &a[1], &all[..n])?;
            Ok(Some(Value::I32(n as i32)))
        });
        on(vm, e, ty, &["SetPositionsWithNativeContainer"], 2, INSTANCE, |e, vm, a| {
            let id = e.world()?.id(&a[0])?;
            let mut all = super::lines::positions(e, id)?;
            let n = all.len().min(usize::try_from(a[2].as_i32()?).map_err(|_| host("negative position count"))?);
            let input = read_vec3s(vm, &a[1], n)?;
            all[..n].copy_from_slice(&input);
            super::lines::store_positions(e, id, &all)?;
            Ok(None)
        });
    }
}

fn device(vm: &mut Runtime, e: &Shared) {
    // What the wgpu host does not offer to Unity shaders.
    for name in [
        "SupportsConservativeRaster", "SupportsMultiview", "SupportsGpuRecorder", "SupportsRenderTargetArrayIndexFromVertexShader",
        "SupportsMultisampleResolveDepth", "SupportsMultisampleResolveStencil",
    ] {
        on(vm, e, "UnityEngine.SystemInfo", &[name], 0, STATIC, |_, _, _| Ok(boolean(false)));
    }
    // FoveatedRenderingCaps.None and HDRDisplaySupportFlags.None.
    for name in ["GetFoveatedRenderingCaps", "GetHDRDisplaySupportFlags"] {
        on(vm, e, "UnityEngine.SystemInfo", &[name], 0, STATIC, |_, _, _| Ok(Some(Value::I32(0))));
    }
    // Raycast padding shrinks the rectangle from each side.
    const RU: &str = "UnityEngine.RectTransformUtility";
    on(vm, e, RU, &["PointInRectangle_Injected"], 4, STATIC, |e, vm, a| {
        let pad = e.layouts.vec4(vm, &a[3])?;
        Ok(boolean(super::ui::contains(e, vm, &a[1], &a[0], &a[2], pad.to_array())?))
    });
}
