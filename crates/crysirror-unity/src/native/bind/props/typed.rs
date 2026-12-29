// SPDX-License-Identifier: MPL-2.0
//! Typed scalar and structure properties backed by the existing Unity world.
use super::{
    P,
    mono6::{component_receiver, matches_call, valid_reference},
};
use crate::class_id::LIGHT as LIGHT_CLASS;
use crate::native::bind::{
    audio::CLASS_AUDIO_SOURCE, camera::CLASS_CAMERA, lines::CLASS_LINE_RENDERER,
};
use crate::native::{Engine, R, Shared, host, world};
use crysirror_dotnet::clr::{Runtime, TypeHandle, Value, metadata::TypeSig, runtime::MethodKey};

const REFLECTION_PROBE_CLASS: i32 = 215;

const ORIGINAL_2023_AUDIO: [(&str, [u8; 16]); 2] = [
    (
        "2023.1.22f1",
        [
            0x0d, 0x52, 0xa3, 0x80, 0x28, 0x96, 0xc3, 0x48, 0xb7, 0xe6, 0xe9, 0xfd, 0x23, 0x63,
            0x55, 0x69,
        ],
    ),
    (
        "2023.2.22f1",
        [
            0x9d, 0xf2, 0x66, 0x46, 0x5b, 0x93, 0xe0, 0x41, 0x93, 0xa9, 0x7b, 0x78, 0xa8, 0x28,
            0xc4, 0xfc,
        ],
    ),
];

/// Apply the shared marshaller to the exact surveyed desktop Mono identities.
/// Earlier releases require the matching module identifiers.
pub(in crate::native::bind) fn typed_property_profile(
    vm: &Runtime,
    e: &Engine,
    owner: &str,
) -> bool {
    let version = e.unity_version.as_str();
    if version.starts_with("6000.") {
        return true;
    }
    if !matches!(version, "2023.1.22f1" | "2023.2.22f1") {
        return false;
    }
    let Some((_, core)) = vm
        .assemblies()
        .find(|(_, a)| a.name == "UnityEngine.CoreModule")
    else {
        return false;
    };
    if !super::mono6::pointer_abi_profile(version, core.module_version_id) {
        return false;
    }
    match owner {
        "UnityEngine.Camera"
        | "UnityEngine.Light"
        | "UnityEngine.ReflectionProbe"
        | "UnityEngine.LineRenderer" => true,
        "UnityEngine.AudioSource" => vm
            .assemblies()
            .find(|(_, a)| a.name == "UnityEngine.AudioModule")
            .is_some_and(|(_, a)| ORIGINAL_2023_AUDIO.contains(&(version, a.module_version_id))),
        _ => false,
    }
}

#[test]
fn verified_2023_audio_guards_mismatched_audio_module() {
    let [a, b] = ORIGINAL_2023_AUDIO;
    assert_ne!(a.1, b.1);
    assert!(!ORIGINAL_2023_AUDIO.contains(&(a.0, b.1)));
    assert!(!ORIGINAL_2023_AUDIO.contains(&("2022.3.62f3", a.1)));
}

/// Both declarations must be unbound, unique methods with the original
/// shape. MethodKey alone does not encode return type or InternalCall flags.
pub(in crate::native::bind) fn bind_property(
    vm: &mut Runtime,
    e: &Shared,
    owner: &str,
    prop: &str,
    kind: P,
    getter: impl Fn(&Engine, &mut Runtime, &[Value]) -> R<Option<Value>> + Send + Sync + 'static,
    setter: impl Fn(&Engine, &mut Runtime, &[Value]) -> R<Option<Value>> + Send + Sync + 'static,
) {
    let (module, class) = match owner {
        "UnityEngine.Camera" => ("UnityEngine.CoreModule", CLASS_CAMERA),
        "UnityEngine.Light" => ("UnityEngine.CoreModule", LIGHT_CLASS),
        "UnityEngine.LineRenderer" => ("UnityEngine.CoreModule", CLASS_LINE_RENDERER),
        "UnityEngine.ReflectionProbe" => ("UnityEngine.CoreModule", REFLECTION_PROBE_CLASS),
        "UnityEngine.AudioSource" => ("UnityEngine.AudioModule", CLASS_AUDIO_SOURCE),
        _ => return,
    };
    let Some(asm) = vm
        .assemblies()
        .find(|(_, a)| a.name == module)
        .map(|(i, _)| i)
    else {
        return;
    };
    let Ok(expected_ty) = vm.find_type(asm, owner) else {
        return;
    };
    // Closed allowlist: object references, enum and span arguments require
    // separate marshallers. Only typed scalar or explicit struct-ref pairs.
    let (name, sig) = match class {
        CLASS_AUDIO_SOURCE => match (prop, kind) {
            ("volume" | "panStereo" | "minDistance" | "maxDistance", P::Float(_)) => {
                ("System.Single", TypeSig::R4)
            }
            (
                "mute" | "playOnAwake" | "loop" | "ignoreListenerVolume" | "ignoreListenerPause",
                P::Bool(_),
            ) => ("System.Boolean", TypeSig::Bool),
            _ => return,
        },
        CLASS_LINE_RENDERER => match (prop, kind) {
            ("positionCount" | "numCornerVertices" | "numCapVertices", P::Int(_)) => {
                ("System.Int32", TypeSig::I4)
            }
            ("widthMultiplier", P::Float(_)) => ("System.Single", TypeSig::R4),
            ("loop", P::Bool(_)) => ("System.Boolean", TypeSig::Bool),
            _ => return,
        },
        REFLECTION_PROBE_CLASS => match (prop, kind) {
            ("size" | "center", P::Vec3(_)) => {
                let Ok(ty) = vm.find_type(asm, "UnityEngine.Vector3") else {
                    return;
                };
                (
                    "UnityEngine.Vector3",
                    TypeSig::ByRef(Box::new(TypeSig::ValueType(ty.token))),
                )
            }
            ("intensity", P::Float(_)) => ("System.Single", TypeSig::R4),
            ("importance", P::Int(_)) => ("System.Int32", TypeSig::I4),
            ("boxProjection", P::Bool(_)) => ("System.Boolean", TypeSig::Bool),
            _ => return,
        },
        LIGHT_CLASS => match (prop, kind) {
            ("intensity" | "range", P::Float(_)) => ("System.Single", TypeSig::R4),
            ("cullingMask", P::Mask(_)) => ("System.Int32", TypeSig::I4),
            ("color", P::Color(_)) => {
                let Ok(ty) = vm.find_type(asm, "UnityEngine.Color") else {
                    return;
                };
                (
                    "UnityEngine.Color",
                    TypeSig::ByRef(Box::new(TypeSig::ValueType(ty.token))),
                )
            }
            _ => return,
        },
        CLASS_CAMERA => match (prop, kind) {
            (
                "fieldOfView" | "nearClipPlane" | "farClipPlane" | "depth" | "orthographicSize"
                | "stereoSeparation" | "stereoConvergence",
                P::Float(_),
            ) => ("System.Single", TypeSig::R4),
            (
                "orthographic"
                | "allowHDR"
                | "allowMSAA"
                | "allowDynamicResolution"
                | "clearStencilAfterLightingPass"
                | "useOcclusionCulling"
                | "forceIntoRenderTexture"
                | "useJitteredProjectionMatrixForTransparentRendering",
                P::Bool(_),
            ) => ("System.Boolean", TypeSig::Bool),
            ("targetDisplay", P::Int(_)) | ("cullingMask" | "eventMask", P::Mask(_)) => {
                ("System.Int32", TypeSig::I4)
            }
            _ => {
                let ty = match (prop, kind) {
                    ("backgroundColor", P::Color(_)) => "UnityEngine.Color",
                    ("rect", P::Rect(_)) => "UnityEngine.Rect",
                    ("sensorSize" | "lensShift", P::Vec2(_)) => "UnityEngine.Vector2",
                    ("transparencySortAxis", P::Vec3(_)) => "UnityEngine.Vector3",
                    _ => return,
                };
                let Ok(t) = vm.find_type(asm, ty) else { return };
                (ty, TypeSig::ByRef(Box::new(TypeSig::ValueType(t.token))))
            }
        },
        _ => return,
    };
    let byref = matches!(sig, TypeSig::ByRef(_));
    let key = |op: &str| -> Option<MethodKey> {
        let method = format!("{op}_{prop}_Injected");
        let mut params = vec![TypeSig::I];
        let mut names = vec!["System.IntPtr".to_owned()];
        let ret = if byref || op == "set" {
            params.push(sig.clone());
            names.push(if byref {
                format!("{name}&")
            } else {
                name.to_owned()
            });
            TypeSig::Void
        } else {
            sig.clone()
        };
        let m = vm.find_method(asm, owner, &method, params.len()).ok()?;
        let def = vm.assembly(asm).ok()?.method(m.token).ok()?;
        if !matches_call(def, &params, &ret)
            || vm.has_any_binding(owner, &method, params.len(), true)
        {
            return None;
        }
        Some(MethodKey {
            type_name: owner.to_owned(),
            name: method,
            parameter_types: names,
            is_static: true,
        })
    };
    let (Some(get), Some(set)) = (key("get"), key("set")) else {
        return;
    };

    let value_type = match &sig {
        TypeSig::ByRef(inner) => match inner.as_ref() {
            TypeSig::ValueType(token) => Some(TypeHandle::new(asm, *token)),
            _ => return,
        },
        _ => None,
    };
    let get_type = value_type.clone();
    let getter_ty = expected_ty.clone();
    let engine = e.clone();
    vm.bind(get, move |vm, args| {
        let Some((arg, rest)) = args.split_first() else {
            return Err(world::null_reference());
        };
        let obj = component_receiver(&engine, vm, &getter_ty, class, arg)?;
        match rest {
            [] if !byref => getter(&engine, vm, &[obj]),
            [v] if valid_reference(vm, v, get_type.as_ref())? => {
                getter(&engine, vm, &[obj, v.clone()])
            }
            _ => Err(host("Unity property: mismatched injected getter")),
        }
    });
    let engine = e.clone();
    let label = format!("{owner}.{prop}");
    vm.bind(set, move |vm, args| {
        let [arg, v] = args else {
            return Err(host("Unity property: mismatched injected setter"));
        };
        let obj = component_receiver(&engine, vm, &expected_ty, class, arg)?;
        let valid = match (&sig, v) {
            (TypeSig::R4, Value::F32(_) | Value::F64(_)) | (TypeSig::I4 | TypeSig::Bool, Value::I32(_)) => true,
            (TypeSig::ByRef(_), _) => valid_reference(vm, v, value_type.as_ref())?,
            _ => false,
        };
        if !valid {
            return Err(host(format!("Unity property: wrong injected property type for {label}: {v:?}")));
        }
        let v = match v {
            Value::F64(wide) => Value::F32(*wide as f32),
            other => other.clone(),
        };
        setter(&engine, vm, &[obj, v])
    });
}

#[test]
fn unity6_camera_rejects_abi_drift() {
    use crysirror_dotnet::clr::metadata::{MethodDef, MethodSig};
    let mut m = MethodDef {
        token: 0x0600_0001,
        owner: 0x0200_0001,
        flags: 0x91,
        impl_flags: 0x1000,
        name: "get_fieldOfView_Injected".into(),
        body: None,
        signature: MethodSig {
            has_this: false,
            explicit_this: false,
            generic_arity: 0,
            params: vec![TypeSig::I],
            return_type: TypeSig::R4,
            calling_convention: 0,
            sentinel: None,
        },
    };
    let accepts = |m: &MethodDef| matches_call(m, &[TypeSig::I], &TypeSig::R4);
    assert!(accepts(&m));
    assert!(!matches_call(&m, &[TypeSig::I], &TypeSig::I4));
    assert!(!matches_call(&m, &[TypeSig::I8], &TypeSig::R4));
    m.signature.has_this = true;
    assert!(!accepts(&m));
    m.signature.has_this = false;
    m.impl_flags = 0;
    assert!(!accepts(&m));
    m.impl_flags = 0x1000;
    m.flags |= 0x2000;
    assert!(!accepts(&m));
}
