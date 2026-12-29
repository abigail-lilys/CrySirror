// SPDX-License-Identifier: MPL-2.0
//! 2020.1–2022.3 calls built on accessors other modules bind, and platform
//! modules that do nothing in a desktop player. Installed last.
use super::{Engine, R, Shared, on, props, values::{NativeValue, ptr}};
use crate::native::{host, math::boolean, text};
use crysirror_dotnet::clr::{Runtime, Value, metadata::TypeSig};
use std::{collections::HashMap, sync::{Arc, Mutex}};

fn me(e: &Engine, a: &[Value]) -> R<i32> {
    e.world()?.id(&a[0])
}

fn constant(vm: &mut Runtime, e: &Shared, ty: &str, name: &str, arity: usize, is_static: bool, value: Option<Value>) {
    if !vm.has_any_binding(ty, name, arity, is_static) {
        #[cfg(test)]
        if let Ok(handle) = e.managed_type(vm, ty) {
            super::inventory::accessor(vm, handle.assembly, ty, name, arity, is_static, "constant");
        }
        on(vm, e, ty, &[name], arity, is_static, move |_, _, _| Ok(value.clone()));
    }
}

pub(super) fn install(vm: &mut Runtime, e: &Shared) {
    if !e.since(2020, 1) {
        return;
    }
    shared(vm, e);
    values(vm, e);
    draws(vm, e);
    services(vm, e);
    inert(vm, e);
}

/// Calls that repeat or combine existing ones.
fn shared(vm: &mut Runtime, e: &Shared) {
    const QUALITY: &str = "UnityEngine.QualitySettings";
    let bias = super::generated_wrappers::shared(vm, e, QUALITY, "set_lodBias", 1, true);
    let level = super::generated_wrappers::shared(vm, e, QUALITY, "set_maximumLODLevel", 1, true);
    if let (Some(bias), Some(level)) = (bias, level) {
        on(vm, e, QUALITY, &["SetLODSettings"], 3, true, move |_, vm, a| {
            bias(vm, &a[..1])?;
            level(vm, &a[1..2])
        });
    }
    const TARGET: &str = "UnityEngine.RenderTexture";
    on(vm, e, TARGET, &["GetColorFormat"], 1, false, |e, _, a| {
        let id = e.world()?.id(&a[0])?;
        Ok(Some(Value::I32(super::props::get_num(e, id, "m_GraphicsFormat", 0.)? as i32)))
    });
    on(vm, e, TARGET, &["SetColorFormat"], 1, false, |e, _, a| {
        let id = e.world()?.id(&a[0])?;
        let format = i64::from(a[1].as_i32()?);
        super::props::update_fields(e, id, |f| super::props::set_field(f, "m_GraphicsFormat", crate::managed::Value::Int(format)))?;
        Ok(None)
    });
    const TRAIL: &str = "UnityEngine.TrailRenderer";
    if let Some(get) = super::generated_wrappers::shared(vm, e, TRAIL, "GetPositionsWithNativeContainer", 2, false) {
        on(vm, e, TRAIL, &["GetVisiblePositionsWithNativeContainer"], 2, false, move |_, vm, a| get(vm, a));
    }
    const DIRECTOR: &str = "UnityEngine.Playables.PlayableDirector";
    if let Some(play) = super::generated_wrappers::shared(vm, e, DIRECTOR, "Play", 0, false) {
        on(vm, e, DIRECTOR, &["PlayOnFrame_Injected"], 1, false, move |_, vm, a| play(vm, &a[..1]));
    }
    // Static batching only changes how the same meshes are submitted.
    constant(vm, e, "UnityEngine.StaticBatchingHelper", "CombineMeshes", 2, true, None);
}

fn values(vm: &mut Runtime, e: &Shared) {
    on(vm, e, "UnityEngine.AnimationCurve", &["GetHashCode"], 0, false, |e, vm, a| {
        let NativeValue::Curve(curve) = e.native_get(ptr(vm, &a[0])?)? else { return Err(host("m_Ptr is not an AnimationCurve")) };
        // Equal curves hash alike; the value itself is unspecified.
        let hash = curve.keys.iter().flat_map(|k| [k.time, k.value, k.in_tangent, k.out_tangent, k.in_weight, k.out_weight]).fold(17i32, |h, f| {
            h.wrapping_mul(31).wrapping_add((f + 0.).to_bits() as i32)
        });
        Ok(Some(Value::I32(hash.wrapping_mul(31).wrapping_add(curve.pre * 7 + curve.post))))
    });
    // Per native object: Gradient.colorSpace (−1 is "uninitialized") and the
    // pen fields of an Event.
    for (ty, name, default) in [
        ("UnityEngine.Gradient", "colorSpace", Value::I32(-1)),
        ("UnityEngine.Event", "penStatus", Value::I32(0)),
        ("UnityEngine.Event", "twist", Value::F32(0.)),
    ] {
        let kept: Arc<Mutex<HashMap<isize, Value>>> = Default::default();
        let read = kept.clone();
        on(vm, e, ty, &[&format!("get_{name}")], 0, false, move |_, vm, a| {
            let p = ptr(vm, &a[0])?;
            Ok(Some(read.lock().map_err(|_| host("native fields"))?.get(&p).cloned().unwrap_or_else(|| default.clone())))
        });
        on(vm, e, ty, &[&format!("set_{name}")], 1, false, move |_, vm, a| {
            let p = ptr(vm, &a[0])?;
            kept.lock().map_err(|_| host("native fields"))?.insert(p, a[1].clone());
            Ok(None)
        });
    }
    let tilt: Arc<Mutex<HashMap<isize, glam::Vec2>>> = Default::default();
    let read = tilt.clone();
    on(vm, e, "UnityEngine.Event", &["get_tilt_Injected"], 1, false, move |e, vm, a| {
        let p = ptr(vm, &a[0])?;
        let v = read.lock().map_err(|_| host("native fields"))?.get(&p).copied().unwrap_or_default();
        e.layouts.put_vec2(vm, &a[1], v)?;
        Ok(None)
    });
    on(vm, e, "UnityEngine.Event", &["set_tilt_Injected"], 1, false, move |e, vm, a| {
        let p = ptr(vm, &a[0])?;
        let v = e.layouts.vec2(vm, &a[1])?;
        tilt.lock().map_err(|_| host("native fields"))?.insert(p, v);
        Ok(None)
    });
    props::table(vm, e, "UnityEngine.LightProbeProxyVolume", &[("dataFormat", "m_DataFormat", props::P::Int(0))]);
    // The text's bytes, stored once for as long as the domain lives.
    let stored: Arc<Mutex<HashMap<i32, (usize, usize)>>> = Default::default();
    on(vm, e, "UnityEngine.TextAsset", &["GetDataPtr"], 0, false, move |e, vm, a| {
        let id = me(e, a)?;
        let bytes = super::material::script_bytes(&*e.world()?, &a[0])?.to_vec();
        if bytes.is_empty() {
            return Ok(Some(Value::NativeInt(0)));
        }
        let kept = stored.lock().map_err(|_| host("text storage"))?.get(&id).copied();
        let address = match kept {
            Some((address, len)) if len == bytes.len() => address,
            other => {
                if let Some((old, _)) = other {
                    vm.release_domain_storage(old)?;
                }
                let address = vm.allocate_domain_storage(bytes.len(), 16)?;
                stored.lock().map_err(|_| host("text storage"))?.insert(id, (address, bytes.len()));
                address
            }
        };
        vm.write_native(address, &bytes)?;
        Ok(Some(Value::NativeInt(address as isize)))
    });
}

fn draws(vm: &mut Runtime, e: &Shared) {
    // Vector3* positions, Vector3* coordinates, Vector4* colours.
    on(vm, e, "UnityEngine.GL", &["Vertices"], 4, true, |e, vm, a| {
        let count = usize::try_from(a[3].as_i32()?).map_err(|_| host("negative GL vertex count"))?;
        if count == 0 {
            return Ok(None);
        }
        let mut read = |v: &Value, width: usize| -> R<Vec<f32>> {
            let address = v.as_native_int()? as usize;
            let bytes = vm.read_native(address, count * width * 4)?;
            Ok(bytes.chunks_exact(4).map(|c| f32::from_le_bytes(c.try_into().unwrap())).collect())
        };
        let (positions, coords, colors) = (read(&a[0], 3)?, read(&a[1], 3)?, read(&a[2], 4)?);
        let mut g = e.gfx()?;
        for i in 0..count {
            let vertex = (
                glam::Vec3::from_slice(&positions[3 * i..]),
                glam::Vec4::from_slice(&colors[4 * i..]),
                glam::Vec3::from_slice(&coords[3 * i..]),
            );
            g.gl.vertices.push(vertex);
        }
        Ok(None)
    });
    // SceneCullingMasks.DefaultSceneCullingMask.
    constant(vm, e, "UnityEngine.Camera", "GetFilterMode", 0, false, Some(Value::I32(0)));
    for (name, block) in [("GetBufferImpl_Injected", false), ("GetConstantBufferImpl_Injected", true)] {
        on(vm, e, "UnityEngine.Material", &[name], 2, false, move |e, vm, a| {
            let id = me(e, a)?;
            let key = (id, super::renderer::prop_name(e, &a[1])?);
            let buffer = {
                let g = e.gfx()?;
                if block { g.material_constants.get(&key).map_or(0, |r| r.buffer) } else { g.material_buffers.get(&key).copied().unwrap_or(0) }
            };
            let v = super::compute::modern::handle(e, vm, buffer)?;
            crate::native::math::put(vm, &a[2], v)?;
            Ok(None)
        });
    }
}

fn services(vm: &mut Runtime, e: &Shared) {
    on(vm, e, "UnityEngine.MonoBehaviour", &["OnCancellationTokenCreated"], 0, false, |e, _, a| {
        let id = me(e, a)?;
        e.cancellation.lock().map_err(|_| host("cancellation lock"))?.insert(id);
        Ok(None)
    });
    const UTILS: &str = "UnityEngine.Diagnostics.Utils";
    for (name, level) in [("NativeAssert", "assertion"), ("NativeError", "error"), ("NativeWarning", "warning")] {
        on(vm, e, UTILS, &[name], 1, true, move |e, vm, a| {
            let message = if a[0].is_null() { String::new() } else { text(vm, &a[0])? };
            e.warn(format!("native {level}: {message}"));
            Ok(None)
        });
    }
    on(vm, e, UTILS, &["ForceCrash"], 1, true, |_, _, _| Err(host("the game asked for a crash (Diagnostics.Utils.ForceCrash)")));
    constant(vm, e, UTILS, "ValidateHeap", 0, true, None);
    // Prototypes come from loaded terrain data, which was validated on build.
    for ty in ["UnityEngine.DetailPrototype", "UnityEngine.TreePrototype"] {
        let name = format!("Validate{}", ty.trim_start_matches("UnityEngine."));
        on(vm, e, ty, &[&name], 2, true, |e, vm, a| {
            let empty = e.string(vm, "")?.unwrap_or(Value::Null);
            crate::native::math::put(vm, &a[1], empty)?;
            Ok(boolean(!a[0].is_null()))
        });
    }
    // The solver makes no virtual particles.
    const CLOTH: &str = "UnityEngine.Cloth";
    for name in ["GetSelfAndInterCollisionIndices", "GetVirtualParticleIndices", "GetVirtualParticleWeights"] {
        on(vm, e, CLOTH, &[name], 1, false, |_, vm, a| {
            vm.list_assign(a[1].as_object()?, Vec::new())?;
            Ok(None)
        });
    }
    const PARTICLES: &str = "UnityEngine.ParticleSystem";
    // Every attribute of a particle is always stored.
    for (name, arity) in [("AllocateAxisOfRotationAttribute", 0), ("AllocateMeshIndexAttribute", 0), ("AllocateCustomDataAttribute", 1)] {
        constant(vm, e, PARTICLES, name, arity, false, None);
    }
    constant(vm, e, PARTICLES, "UserJobCanBeScheduled", 0, true, boolean(true));
    constant(vm, e, "UnityEngine.WheelCollider", "ResetSprungMasses", 0, false, None);
    on(vm, e, "UnityEngine.Playables.PlayableGraph", &["SynchronizeEvaluation_Injected"], 2, true, |e, _, _| {
        e.warn("PlayableGraph.SynchronizeEvaluation: graphs are evaluated independently");
        Ok(None)
    });
    let identifier: Arc<Mutex<Value>> = Arc::new(Mutex::new(Value::Null));
    let read = identifier.clone();
    const CRASHES: &str = "UnityEngine.CrashReportHandler.CrashReportHandler";
    on(vm, e, CRASHES, &["get_installationIdentifier"], 0, true, move |e, vm, _| {
        let value = read.lock().map_err(|_| host("crash report settings"))?.clone();
        if value.is_null() { e.string(vm, "") } else { let s = text(vm, &value)?; e.string(vm, &s) }
    });
    on(vm, e, CRASHES, &["set_installationIdentifier"], 1, true, move |_, vm, a| {
        // Root the text for the life of the domain.
        if !a[0].is_null() {
            vm.root(a[0].as_object()?)?;
        }
        *identifier.lock().map_err(|_| host("crash report settings"))? = a[0].clone();
        Ok(None)
    });
}

/// Modules of other platforms, development tools and disabled features:
/// every internal call answers with the zero of its type.
fn inert(vm: &mut Runtime, e: &Shared) {
    const TYPES: [&str; 24] = [
        "UnityEngine.AndroidJNI",
        "UnityEngine.AndroidJNIHelper",
        "UnityEngine.Android.AndroidApp",
        "UnityEngine.Apple.FrameCapture",
        "UnityEngine.TouchScreenKeyboard",
        "UnityEngine.TouchScreenKeyboard+Android",
        "UnityEngine.HDROutputSettings",
        "UnityEngine.Internal.InternalHDROutputFaking",
        "UnityEngine.ClusterSerialization",
        "UnityEngine.MeshGraphicsTestHelper",
        "UnityEngine.Audio.AudioManagerTestProxy",
        "UnityEngine.ResourcesAPIInternal+EntitiesAssetGC",
        "UnityEngine.SubsystemBindings",
        "UnityEngine.SubsystemDescriptorBindings",
        "UnityEngine.IntegratedSubsystem",
        "UnityEngine.Windows.Input",
        "UnityEngine.Rendering.CommandBufferExtensions",
        "UnityEngine.Rendering.ShaderKeywordSet",
        "UnityEngine.Rendering.VirtualTexturing.System",
        "UnityEngine.Rendering.VirtualTexturing.Debugging",
        "UnityEngine.Rendering.VirtualTexturing.EditorHelpers",
        "UnityEngine.Rendering.VirtualTexturing.Streaming",
        "Unity.Rendering.HybridV2.HybridV2ShaderReflection",
        "Unity.Audio.AudioOutputHookManager",
    ];
    #[derive(Clone, Copy)]
    enum Zero {
        Void,
        Text,
        Null,
        Int,
        Long,
        Pointer,
        Float,
        Double,
    }
    let mut calls = Vec::new();
    for (_, assembly) in vm.assemblies().filter(|(_, a)| a.name.starts_with("UnityEngine")) {
        for (index, ty) in assembly.types.iter().enumerate() {
            let Ok(name) = assembly.type_name(0x0200_0001 + index as u32) else { continue };
            let owner = name.replace('/', "+");
            if !TYPES.contains(&owner.as_str()) {
                continue;
            }
            for &token in &ty.methods {
                let Ok(method) = assembly.method(token) else { continue };
                if method.body.is_some() || method.impl_flags & 0x1000 == 0 {
                    continue;
                }
                let (arity, is_static) = (method.signature.params.len(), !method.signature.has_this);
                let zero = match &method.signature.return_type {
                    t if t.is_void() => Zero::Void,
                    TypeSig::String if owner.starts_with("UnityEngine.AndroidJNI") => Zero::Text,
                    TypeSig::String | TypeSig::Object | TypeSig::Class(_) | TypeSig::SzArray(_) | TypeSig::Array(..) => Zero::Null,
                    TypeSig::I8 | TypeSig::U8 => Zero::Long,
                    TypeSig::I | TypeSig::U | TypeSig::Ptr(_) => Zero::Pointer,
                    TypeSig::R4 => Zero::Float,
                    TypeSig::R8 => Zero::Double,
                    _ => Zero::Int,
                };
                if !vm.has_any_binding(&owner, &method.name, arity, is_static) {
                    #[cfg(test)]
                    super::inventory::record(assembly, method, "typed-zero");
                    calls.push((owner.clone(), method.name.clone(), arity, is_static, zero));
                }
            }
        }
    }
    for (owner, name, arity, is_static, zero) in calls {
        on(vm, e, &owner, &[&name], arity, is_static, move |e, vm, _| {
            Ok(match zero {
                Zero::Void => None,
                Zero::Text => return e.string(vm, ""),
                Zero::Null => Some(Value::Null),
                Zero::Int => Some(Value::I32(0)),
                Zero::Long => Some(Value::I64(0)),
                Zero::Pointer => Some(Value::NativeInt(0)),
                Zero::Float => Some(Value::F32(0.)),
                Zero::Double => Some(Value::F64(0.)),
            })
        });
    }
}
