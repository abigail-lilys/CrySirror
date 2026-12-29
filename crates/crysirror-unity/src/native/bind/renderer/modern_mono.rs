// SPDX-License-Identifier: MPL-2.0
//! Exact Renderer base-class calls for the surveyed standalone Linux Mono
//! modules. Reuse state consumed by the existing renderer; do not publish
//! properties that only store a value without affecting a supported path.
use super::super::{matches_static_icall, props};
use crate::managed::Value as FieldValue;
use crate::native::{
    Engine, R, Shared, host,
    math::{bool_arg, boolean},
    world::{self, Kind},
};
use crysirror_dotnet::clr::{Runtime, TypeHandle, Value, metadata::TypeSig, runtime::MethodKey};

const OWNER: &str = "UnityEngine.Renderer";
const CORE: &str = "UnityEngine.CoreModule";
const SHADOW_MODE: &str = "UnityEngine.Rendering.ShadowCastingMode";
const STANDALONE_LINUX64: i32 = 24;

// Official Mono module MVIDs as little-endian metadata #GUID bytes.
const PROFILE_MVIDS: &[(&str, [u8; 16])] = &[
    (
        "2023.1.22f1",
        [
            0x02, 0x39, 0x15, 0x1b, 0x95, 0x96, 0xc0, 0x4f, 0xa1, 0xda, 0x65, 0x94, 0x0b, 0x8a,
            0x08, 0xc2,
        ],
    ),
    (
        "2023.2.22f1",
        [
            0x2c, 0xd7, 0xcd, 0xbc, 0xd4, 0x5d, 0x55, 0x4c, 0x9f, 0xdf, 0x1b, 0x1d, 0x0e, 0x9f,
            0xc0, 0xc5,
        ],
    ),
    (
        "6000.0.85f2",
        [
            0x49, 0xc4, 0xc2, 0xaf, 0x44, 0xae, 0x1b, 0x43, 0x8f, 0x61, 0x50, 0x88, 0x47, 0xc6,
            0xc5, 0x87,
        ],
    ),
    (
        "6000.1.17f1",
        [
            0x18, 0x4d, 0xb7, 0xc3, 0x40, 0x1c, 0xdf, 0x43, 0x91, 0xbf, 0xb5, 0xb9, 0xe2, 0xf6,
            0x29, 0xb1,
        ],
    ),
    (
        "6000.2.15f1",
        [
            0x7a, 0x02, 0xa1, 0x49, 0x07, 0x58, 0x31, 0x41, 0xb6, 0xb3, 0xab, 0x5a, 0x7f, 0xa4,
            0x79, 0x9b,
        ],
    ),
    (
        "6000.3.30f1",
        [
            0xb0, 0xa5, 0xea, 0xee, 0x46, 0xe1, 0x05, 0x47, 0xb4, 0xbb, 0x9c, 0x29, 0x32, 0xf8,
            0x7b, 0xb2,
        ],
    ),
    (
        "6000.4.12f1",
        [
            0xc2, 0x0a, 0x9d, 0xb7, 0x88, 0xe4, 0x7c, 0x4d, 0xbf, 0x03, 0xbb, 0xd7, 0x14, 0x44,
            0xaa, 0x06,
        ],
    ),
    (
        "6000.5.11f1",
        [
            0xee, 0xb8, 0xcf, 0x15, 0xfa, 0xd4, 0xc6, 0x4c, 0xa1, 0x38, 0x8a, 0xe9, 0xd7, 0xb0,
            0xca, 0xd7,
        ],
    ),
    (
        "6000.6.12f1",
        [
            0xf1, 0x1c, 0x7d, 0xee, 0x44, 0xb0, 0x12, 0x47, 0xa1, 0x40, 0x68, 0x7c, 0x0e, 0x23,
            0xdf, 0xb8,
        ],
    ),
    (
        "6000.7.0f1",
        [
            0xa7, 0x12, 0xcf, 0x13, 0x31, 0xaa, 0x84, 0x44, 0x88, 0xae, 0x69, 0xc8, 0x5f, 0xb3,
            0xe8, 0x11,
        ],
    ),
];

#[derive(Clone, Copy)]
enum Property {
    Enabled,
    Visible,
    ForceRenderingOff,
    ReceiveShadows,
    ShadowCastingMode,
    ForceMeshLod,
}

impl Property {
    fn getter(self) -> &'static str {
        match self {
            Self::Enabled => "get_enabled_Injected",
            Self::Visible => "get_isVisible_Injected",
            Self::ForceRenderingOff => "get_forceRenderingOff_Injected",
            Self::ReceiveShadows => "get_receiveShadows_Injected",
            Self::ShadowCastingMode => "get_shadowCastingMode_Injected",
            Self::ForceMeshLod => "get_forceMeshLod_Injected",
        }
    }

    fn setter(self) -> Option<&'static str> {
        Some(match self {
            Self::Enabled => "set_enabled_Injected",
            Self::Visible => return None,
            Self::ForceRenderingOff => "set_forceRenderingOff_Injected",
            Self::ReceiveShadows => "set_receiveShadows_Injected",
            Self::ShadowCastingMode => "set_shadowCastingMode_Injected",
            Self::ForceMeshLod => "set_forceMeshLod_Injected",
        })
    }

    fn get(self, e: &Engine, id: i32) -> R<Option<Value>> {
        match self {
            Self::Visible => Ok(boolean(super::is_visible(e, id)?)),
            Self::ForceMeshLod => Ok(Some(Value::I32(props::with_fields(e, id, |f, _| {
                i32::from(f.int("m_ForceMeshLod").unwrap_or(-1) as i16)
            })?))),
            Self::Enabled => {
                let w = e.world()?;
                let Kind::Component(c) = &w.obj(id)?.kind else {
                    return Err(world::destroyed());
                };
                Ok(boolean(c.fields.bool("m_Enabled").unwrap_or(c.enabled)))
            }
            Self::ForceRenderingOff => Ok(boolean(props::with_fields(e, id, |f, _| {
                f.bool("m_ForceRenderingOff").unwrap_or(false)
            })?)),
            Self::ReceiveShadows => Ok(boolean(props::with_fields(e, id, |f, _| {
                f.bool("m_ReceiveShadows").unwrap_or(true)
            })?)),
            Self::ShadowCastingMode => {
                let mode =
                    props::with_fields(e, id, |f, _| f.int("m_CastShadows").unwrap_or(1) as i32)?;
                Ok(Some(Value::I32(mode)))
            }
        }
    }

    fn set(self, e: &Engine, id: i32, value: &Value) -> R<Option<Value>> {
        match self {
            Self::Enabled => {
                let enabled = bool_arg(value)?;
                let mut w = e.world()?;
                let Kind::Component(c) = &mut w.obj_mut(id)?.kind else {
                    return Err(world::destroyed());
                };
                c.enabled = enabled;
                props::set_field(&mut c.fields, "m_Enabled", FieldValue::Bool(enabled));
            }
            Self::ForceRenderingOff | Self::ReceiveShadows => {
                let key = match self {
                    Self::ForceRenderingOff => "m_ForceRenderingOff",
                    _ => "m_ReceiveShadows",
                };
                let set = bool_arg(value)?;
                props::update_fields(e, id, |f| props::set_field(f, key, FieldValue::Bool(set)))?;
            }
            Self::ShadowCastingMode => {
                let mode = value.as_i32()?;
                // Unity's present pipeline can represent exactly these four enums.
                if !(0..=3).contains(&mode) {
                    return Err(host("Renderer shadow mode outside verified enums"));
                }
                props::update_fields(e, id, |f| {
                    props::set_field(f, "m_CastShadows", FieldValue::Int(i64::from(mode)));
                })?;
            }
            Self::ForceMeshLod => {
                let level = value.as_i32()? as i16;
                props::update_fields(e, id, |f| {
                    props::set_field(f, "m_ForceMeshLod", FieldValue::Int(i64::from(level)));
                })?;
            }
            Self::Visible => return Err(host("Renderer.isVisible is read-only")),
        }
        Ok(None)
    }
}

// Unlike a sealed Component, the declaring type is Renderer while the
// object in the world is one of its derived concrete components.
pub(super) fn receiver(e: &Engine, vm: &mut Runtime, renderer: &TypeHandle, arg: &Value) -> R<i32> {
    let Value::NativeInt(raw) = arg else {
        return Err(host("Renderer expected an IntPtr receiver"));
    };
    if *raw == 0 {
        return Err(world::null_reference());
    }
    let id = i32::try_from(*raw).map_err(|_| world::destroyed())?;
    let (value, expected) = {
        let w = e.world()?;
        let obj = w.obj(id)?;
        if !matches!(obj.kind, Kind::Component(_)) {
            return Err(world::destroyed());
        }
        let value = Value::Object(obj.wrapper.object());
        if w.try_id(&value) != Some(id) {
            return Err(world::destroyed());
        }
        (value, obj.ty.clone())
    };
    if vm.runtime_type(&value)? != expected
        || vm.get_field(value.as_object()?, "m_CachedPtr")? != *arg
        || !crate::player_resources::derives(vm, &expected, renderer)
            .map_err(crate::native::anyhow_err)?
    {
        return Err(world::destroyed());
    }
    Ok(id)
}

fn profile(e: &Engine, mvid: [u8; 16]) -> bool {
    e.build_target == Some(STANDALONE_LINUX64)
        && PROFILE_MVIDS.contains(&(e.unity_version.as_str(), mvid))
}

// Linux 6000.7 Renderer +0x30, virtual slot +0x40. Only the MeshRenderer
// implementation reads the live MeshFilter mesh (+0x1d8) when the static
// submesh count (+0xf2) is nonzero. The batch root is a transform, not the id.
fn install_batch_id(vm: &mut Runtime, e: &Shared, renderer: &TypeHandle) {
    const KEY: &str = "get_staticBatchIndex_Injected";
    if !matches!(e.unity_version.as_str(), "6000.6.12f1" | "6000.7.0f1") {
        return;
    }
    let asm = renderer.assembly;
    let Ok(entity) = vm.find_type(asm, "UnityEngine.EntityId") else {
        return;
    };
    let out = TypeSig::ByRef(Box::new(TypeSig::ValueType(entity.token)));
    if !vm
        .find_method(asm, OWNER, KEY, 2)
        .and_then(|h| vm.assembly(asm)?.method(h.token))
        .is_ok_and(|m| {
            m.owner == renderer.token && matches_static_icall(m, &[TypeSig::I, out], &TypeSig::Void)
        })
        || vm.has_any_binding(OWNER, KEY, 2, true)
    {
        return;
    }
    let e = e.clone();
    let renderer = renderer.clone();
    vm.bind(
        MethodKey::new(
            OWNER,
            KEY,
            &["System.IntPtr", "UnityEngine.EntityId&"],
            true,
        ),
        move |vm, a| {
            let [raw, dest @ Value::ByRef(slot)] = a else {
                return Err(host("Renderer.staticBatchIndex expects an EntityId output"));
            };
            let id = receiver(&e, vm, &renderer, raw)?;
            if !props::mono6::valid_reference(vm, dest, Some(&entity))? {
                return Err(host("Renderer.staticBatchIndex invalid EntityId output"));
            }
            let mesh_renderer = e.world()?.obj(id)?.class == 23;
            let batch = if mesh_renderer
                && props::with_fields(&e, id, |fields, _| {
                    super::static_batch_range(fields).is_some()
                })?
                && let Some(mesh) = super::renderer_mesh(&e, vm, id)?
            {
                e.world()?.instance_id(mesh)?
            } else {
                0
            };
            let value = super::super::entity_ids::encode(vm, &entity, batch)?;
            vm.write_byref(slot, value)?;
            Ok(None)
        },
    );
}

pub(super) fn install(vm: &mut Runtime, e: &Shared) {
    let Some((asm, mvid)) = vm
        .assemblies()
        .find_map(|(i, a)| (a.name == CORE).then_some((i, a.module_version_id)))
    else {
        return;
    };
    if !profile(e, mvid) {
        return;
    }
    let Ok(renderer) = vm.find_type(asm, OWNER) else {
        return;
    };
    install_batch_id(vm, e, &renderer);
    let Ok(enum_ty) = vm.find_type(asm, SHADOW_MODE) else {
        return;
    };

    for property in [
        Property::Enabled,
        Property::Visible,
        Property::ForceRenderingOff,
        Property::ReceiveShadows,
        Property::ShadowCastingMode,
        Property::ForceMeshLod,
    ] {
        let (ty, name) = match property {
            Property::ShadowCastingMode => (TypeSig::ValueType(enum_ty.token), SHADOW_MODE),
            Property::ForceMeshLod => (TypeSig::I2, "System.Int16"),
            _ => (TypeSig::Bool, "System.Boolean"),
        };
        let key = |name: &str, parameters: &[TypeSig], ret: &TypeSig, names: &[&str]| {
            let method = vm.find_method(asm, OWNER, name, parameters.len()).ok()?;
            let def = vm.assembly(asm).ok()?.method(method.token).ok()?;
            if !matches_static_icall(def, parameters, ret) {
                return None;
            }
            Some(MethodKey::new(OWNER, name, names, true))
        };
        let Some(getter) = key(property.getter(), &[TypeSig::I], &ty, &["System.IntPtr"]) else {
            continue;
        };
        let setter = match property.setter() {
            Some(method) => {
                let Some(key) = key(
                    method,
                    &[TypeSig::I, ty],
                    &TypeSig::Void,
                    &["System.IntPtr", name],
                ) else {
                    continue;
                };
                Some(key)
            }
            None => None,
        };
        let (engine, owner) = (e.clone(), renderer.clone());
        vm.bind(getter, move |vm, args| {
            let [arg] = args else {
                return Err(host("bad Renderer getter arguments"));
            };
            property.get(&engine, receiver(&engine, vm, &owner, arg)?)
        });
        if let Some(setter) = setter {
            let (engine, owner) = (e.clone(), renderer.clone());
            vm.bind(setter, move |vm, args| {
                let [arg, value] = args else {
                    return Err(host("bad Renderer setter arguments"));
                };
                property.set(&engine, receiver(&engine, vm, &owner, arg)?, value)
            });
        }
    }
}

#[cfg(test)]
mod reference_tests {
    use super::*;
    use crate::native::{
        bind::{self, core},
        lifecycle,
        render::static_world,
        session,
    };
    use anyhow::Context;
    use std::{env, fs, path::PathBuf};

    #[test]
    fn renderer_profile_never_accepts_wrong_build_or_module() {
        let &(version, id) = PROFILE_MVIDS.last().unwrap();
        let e = session::empty_engine_for_target(version, [320, 180], Some(STANDALONE_LINUX64));
        assert!(profile(&e, id));
        let mut other = id;
        other[0] ^= 1;
        assert!(!profile(&e, other));
        assert!(!profile(
            &session::empty_engine_for_target(version, [320, 180], Some(19)),
            id
        ));
        assert!(!profile(
            &session::empty_engine_for_target("6000.7.0b1", [320, 180], Some(24)),
            id
        ));
    }

    #[test]
    #[ignore = "set UNITY_FRAMEWORK_DIR and UNITY_FRAMEWORK_VERSION to an original supported Linux Mono player"]
    fn original_renderer_properties_drive_shared_visibility_and_pipeline_state()
    -> anyhow::Result<()> {
        let dir = PathBuf::from(env::var("UNITY_FRAMEWORK_DIR")?);
        let version = env::var("UNITY_FRAMEWORK_VERSION")?;
        let mut vm = Runtime::with_game_config(Default::default());
        let asm = vm.load_assembly(&fs::read(dir.join("UnityEngine.CoreModule.dll"))?)?;
        let e = session::empty_engine_for_target(&version, [320, 180], Some(STANDALONE_LINUX64));
        assert!(profile(&e, vm.assembly(asm)?.module_version_id));
        bind::install(&mut vm, &e);
        let scene = e.world()?.new_scene("Renderer", "Renderer.unity", 0);
        {
            let mut world = e.world()?;
            world.active_scene = scene;
            world.scene_mut(scene).context("scene")?.loaded = true;
        }
        let mesh_go = core::create_game_object(&e, &mut vm, None, "native mesh", false)?;
        let skin_go = core::create_game_object(&e, &mut vm, None, "native skinned mesh", false)?;
        let mesh_ty = vm.find_type(asm, "UnityEngine.MeshRenderer")?;
        let skin_ty = vm.find_type(asm, "UnityEngine.SkinnedMeshRenderer")?;
        let mesh = core::add_component(&e, &mut vm, mesh_go, &mesh_ty)?;
        let skin = core::add_component(&e, &mut vm, skin_go, &skin_ty)?;
        let wrapper = e.world()?.wrapper(mesh)?;
        let skinned = e.world()?.wrapper(skin)?;
        let get = |vm: &mut Runtime, x: &Value, p: &str| -> anyhow::Result<i32> {
            let public = vm.find_method(asm, OWNER, &format!("get_{p}"), 0)?;
            assert!(vm.assembly(asm)?.method(public.token)?.body.is_some());
            Ok(vm
                .invoke(public, std::slice::from_ref(x))?
                .context("getter result")?
                .as_i32()?)
        };
        let set = |vm: &mut Runtime, x: &Value, p: &str, v: i32| -> anyhow::Result<()> {
            let public = vm.find_method(asm, OWNER, &format!("set_{p}"), 1)?;
            assert!(vm.assembly(asm)?.method(public.token)?.body.is_some());
            assert_eq!(vm.invoke(public, &[x.clone(), Value::I32(v)])?, None);
            Ok(())
        };
        let admitted = |id| -> anyhow::Result<bool> {
            Ok(static_world::candidates(&e)?.iter().any(|(i, _)| *i == id))
        };

        assert!(admitted(mesh)? && admitted(skin)?);
        assert_eq!(get(&mut vm, &wrapper, "enabled")?, 1);
        assert_eq!(get(&mut vm, &wrapper, "forceRenderingOff")?, 0);
        assert_eq!(get(&mut vm, &wrapper, "isVisible")?, 0);
        set(&mut vm, &wrapper, "forceRenderingOff", 1)?;
        assert_eq!(get(&mut vm, &wrapper, "forceRenderingOff")?, 1);
        assert!(!admitted(mesh)? && admitted(skin)?);
        set(&mut vm, &wrapper, "forceRenderingOff", 0)?;
        set(&mut vm, &wrapper, "enabled", 0)?;
        assert_eq!(get(&mut vm, &wrapper, "enabled")?, 0);
        assert!(!admitted(mesh)? && admitted(skin)?);
        set(&mut vm, &wrapper, "enabled", 1)?;
        assert!(admitted(mesh)? && admitted(skin)?);
        // This set is the published result of renderer submissions, not a
        // guessed visibility answer from the enabled bit alone.
        e.gfx()?.visible_world.insert(mesh);
        assert_eq!(get(&mut vm, &wrapper, "isVisible")?, 1);
        assert_eq!(get(&mut vm, &skinned, "isVisible")?, 0);
        e.gfx()?.visible_world.remove(&mesh);
        assert_eq!(get(&mut vm, &wrapper, "isVisible")?, 0);

        if vm.find_method(asm, OWNER, "get_forceMeshLod", 0).is_ok() {
            assert_eq!(get(&mut vm, &wrapper, "forceMeshLod")?, -1);
            set(&mut vm, &wrapper, "forceMeshLod", 2)?;
            assert_eq!(get(&mut vm, &wrapper, "forceMeshLod")?, 2);
            assert_eq!(get(&mut vm, &skinned, "forceMeshLod")?, -1);
            let (f, _) = props::component_fields(&e, mesh)?;
            assert_eq!(static_world::mesh_level(&f, 3), 2);
            set(&mut vm, &wrapper, "forceMeshLod", -1)?;
            let (f, _) = props::component_fields(&e, mesh)?;
            assert_eq!(static_world::mesh_level(&f, 3), 0);
        }
        if matches!(version.as_str(), "6000.6.12f1" | "6000.7.0f1") {
            let info = vm.find_method(asm, OWNER, "SetStaticBatchInfo", 2)?;
            let index = vm.find_method(asm, OWNER, "get_staticBatchIndex", 0)?;
            let filter_ty = vm.find_type(asm, "UnityEngine.MeshFilter")?;
            let filter = core::add_component(&e, &mut vm, mesh_go, &filter_ty)?;
            let filter = e.world()?.wrapper(filter)?;
            let setter = vm.find_method(asm, "UnityEngine.MeshFilter", "set_sharedMesh", 1)?;
            let read = |vm: &mut Runtime, renderer: &Value| -> anyhow::Result<i32> {
                let result = vm
                    .invoke(index.clone(), std::slice::from_ref(renderer))?
                    .context("staticBatchIndex")?;
                assert!(matches!(&result, Value::Struct(_)));
                Ok(bind::entity_ids::decode(vm, &result)?)
            };
            let set_range = |vm: &mut Runtime, renderer: &Value, n: i32| {
                vm.invoke(
                    info.clone(),
                    &[renderer.clone(), Value::I32(7), Value::I32(n)],
                )
            };
            set_range(&mut vm, &wrapper, 1)?;
            assert_eq!(read(&mut vm, &wrapper)?, 0);
            let mt = vm.find_type(asm, "UnityEngine.Mesh")?;
            let ctor = vm.find_method(asm, "UnityEngine.Mesh", ".ctor", 0)?;
            let mut last = 0;
            for _ in 0..2 {
                let m = Value::Object(vm.new_object(&mt)?);
                vm.invoke(ctor.clone(), std::slice::from_ref(&m))?;
                let id = e.world()?.id(&m)?;
                let entity = e.world()?.instance_id(id)?;
                assert_ne!(entity, last);
                last = entity;
                vm.invoke(setter.clone(), &[filter.clone(), m])?;
                assert_eq!(read(&mut vm, &wrapper)?, entity);
                for count in [0, 65536] {
                    set_range(&mut vm, &wrapper, count)?;
                    assert_eq!(read(&mut vm, &wrapper)?, 0);
                }
                set_range(&mut vm, &wrapper, 65537)?;
                assert_eq!(read(&mut vm, &wrapper)?, entity);
                let (fields, _) = props::component_fields(&e, mesh)?;
                assert_eq!(super::super::static_batch_range(&fields), Some((7, 1)));
            }
            set_range(&mut vm, &skinned, 1)?;
            assert_eq!(read(&mut vm, &skinned)?, 0);
            vm.invoke(setter, &[filter, Value::Null])?;
            assert_eq!(read(&mut vm, &wrapper)?, 0);
            set_range(&mut vm, &wrapper, 0)?;
            set_range(&mut vm, &skinned, 0)?;
        }
        for mode in [2, 3, 0, 1] {
            set(&mut vm, &wrapper, "shadowCastingMode", mode)?;
            assert_eq!(get(&mut vm, &wrapper, "shadowCastingMode")?, mode);
            let (f, _) = props::component_fields(&e, mesh)?;
            assert_eq!(f.int("m_CastShadows"), Some(i64::from(mode)));
            assert_eq!(
                get(&mut vm, &skinned, "shadowCastingMode")?,
                1,
                "separate mutable state"
            );
        }
        for receive in [0, 1] {
            set(&mut vm, &skinned, "receiveShadows", receive)?;
            assert_eq!(get(&mut vm, &skinned, "receiveShadows")?, receive);
            assert_eq!(
                props::component_fields(&e, skin)?
                    .0
                    .bool("m_ReceiveShadows"),
                Some(receive != 0)
            );
        }
        let ready = vm.find_method(asm, OWNER, "get_enabled_Injected", 1)?;
        for bad in [
            Value::NativeInt(0),
            Value::NativeInt(mesh_go as isize),
            Value::I32(skin),
        ] {
            assert!(vm.invoke(ready.clone(), &[bad]).is_err());
        }
        if let Ok(wide) = isize::try_from(i64::from(i32::MAX) + 1) {
            assert!(vm.invoke(ready.clone(), &[Value::NativeInt(wide)]).is_err());
        }
        lifecycle::destroy_now(&e, &mut vm, mesh_go)?;
        assert!(
            vm.invoke(ready, &[Value::NativeInt(mesh as isize)])
                .is_err()
        );
        eprintln!(
            "{version}: original Renderer wrappers drive real Mesh/SkinnedMesh admission, flags, and published visibility; invalid receivers refused"
        );
        Ok(())
    }
}
