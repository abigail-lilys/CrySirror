// SPDX-License-Identifier: MPL-2.0
//! Standalone Linux, no ray-tracing device. Keep managed validation and
//! overload dispatch. Do not manufacture handles, CPU instances or GPU memory.
//! 2023.2.22f1: 0x78bad0..0x78baf0, 0x78bbe0..0x78bc96.
//! 6000.7.0f1: registration names at 0x30eb678, callbacks +0x7f80.
//! 0x2d7b340 reports zero instances. All eight Add variants read the
//! invalid handle at 0x3219f08, initialized to 0 at 0xdb8945.
use super::*;
use crate::native::bind::{extras::get_field, managed_utf16};
use crysirror_dotnet::clr::TypeHandle;

fn live(e: &Engine, v: &Value) -> R<()> {
    let ptr = v.as_native_int()?;
    if ptr == 0 {
        return Err(argument_null("_unity_self"));
    }
    if !e.device_settings()?.acceleration_structures.contains(&ptr) {
        return Err(host("destroyed RayTracingAccelerationStructure"));
    }
    Ok(())
}

fn span(vm: &Runtime, arg: &Value, ty: &TypeHandle) -> R<()> {
    let value = managed_utf16::typed_referenced_value(vm, arg, ty)?;
    let ptr = get_field(vm, &value, "begin")?.as_native_int()? as usize;
    let n = usize::try_from(get_field(vm, &value, "length")?.as_i32()?)
        .map_err(|_| host("negative ray instance array length"))?;
    let bytes = n
        .checked_mul(4)
        .ok_or_else(|| host("ray instance array overflow"))?;
    vm.check_owned_guest_range(ptr, bytes)
}

// Restrict this ABI to the verified Linux CoreModule family. Later releases
// added overloads; discover their presence rather than registering synthetic
// signatures for all releases.
pub(super) fn install(vm: &mut Runtime, e: &Shared) -> bool {
    let Some(asm) = vm.assemblies().find_map(|(id, m)| {
        (m.name == "UnityEngine.CoreModule"
            && props::mono6::verified_linux_core(e, m.module_version_id))
        .then_some(id)
    }) else {
        return false;
    };
    let Ok(span_ty) = e.managed_type(vm, managed_utf16::SPAN) else {
        return false;
    };
    // 2023.1 has the same name and arity but receives a managed object.
    // Its instance ICalls still need the older receiver path.
    if !vm
        .find_method(asm, AS_STD, "AddInstanceSubMeshFlagsArray_Injected", 7)
        .is_ok_and(|method| {
            vm.assembly(asm)
                .and_then(|module| module.method(method.token))
                .is_ok_and(|m| {
                    matches!(
                        m.signature.params.first(),
                        Some(crysirror_dotnet::clr::metadata::TypeSig::I)
                    )
                })
        })
    {
        return false;
    }
    let bind = |vm: &mut Runtime, name: &str, n: usize, f: crate::native::bind::BindFn| {
        if vm.find_method(asm, AS_STD, name, n).is_err() {
            return;
        }
        let engine = e.clone();
        vm.bind_named(AS_STD, name, n, true, move |vm, a| {
            live(&engine, &a[0])?;
            f(&engine, vm, a)
        });
    };
    use std::sync::Arc;
    // Linux 6000.7 0x2d7b700..0x2d7b8df. The managed renderer wrappers
    // check for null/disposed objects *before* these native no-device exits.
    for (name, kinds) in [
        ("RemoveInstance_Renderer_Injected", "p"),
        ("RemoveInstance_InstanceID_Injected", "i"),
        ("RemoveInstances_Injected", "ii"),
        ("UpdateInstanceGeometry_Renderer_Injected", "p"),
        ("UpdateInstanceGeometry_Handle_Injected", "i"),
        ("UpdateInstanceTransform_Renderer_Injected", "p"),
        ("UpdateInstanceMask_Renderer_Injected", "pi"),
        ("UpdateInstanceID_Renderer_Injected", "pi"),
        ("UpdateInstanceID_Handle_Injected", "ii"),
        ("UpdateInstanceMask_Handle_Injected", "ii"),
        ("RemoveVFXInstances_Injected", "p"),
        ("UpdateInstancePropertyBlock_Injected", "ip"),
    ] {
        bind(
            vm,
            name,
            kinds.len() + 1,
            Arc::new(move |_, _, a| {
                for (arg, kind) in a[1..].iter().zip(kinds.bytes()) {
                    if kind == b'p' {
                        arg.as_native_int()?;
                    } else {
                        arg.as_i32()?;
                    }
                }
                Ok(None)
            }),
        );
    }
    bind(
        vm,
        "GetNativeBufferPtr_Injected",
        1,
        Arc::new(|_, _, _| {
            // 6000.7 0x2d7b20d xor eax,eax: no native buffer on this device.
            Ok(Some(Value::NativeInt(0)))
        }),
    );
    bind(
        vm,
        "UpdateInstanceTransform_Handle_Injected",
        3,
        Arc::new(|e, vm, a| {
            a[1].as_i32()?;
            e.layouts.mat4(vm, &a[2])?;
            Ok(None)
        }),
    );
    let flags = span_ty.clone();
    bind(
        vm,
        "AddInstanceSubMeshFlagsArray_Injected",
        7,
        Arc::new(move |_, vm, a| {
            a[1].as_native_int()?;
            span(vm, &a[2], &flags)?;
            for arg in &a[3..] {
                arg.as_i32()?;
            }
            Ok(Some(Value::I32(0)))
        }),
    );
    bind(
        vm,
        "AddVFXInstances_Injected",
        3,
        Arc::new(move |_, vm, a| {
            a[1].as_native_int()?;
            span(vm, &a[2], &span_ty)?;
            Ok(None)
        }),
    );
    for (name, kind, count) in [
        (
            "AddAABBsInstance_Injected",
            "RayTracingAABBsInstanceConfig",
            4,
        ),
        (
            "AddMeshInstance_Injected",
            "RayTracingMeshInstanceConfig",
            5,
        ),
        (
            "AddGeometryInstance_Injected",
            "RayTracingGeometryInstanceConfig",
            5,
        ),
        (
            "AddMeshInstances_Injected",
            "RayTracingMeshInstanceConfig",
            6,
        ),
        (
            "AddMeshInstancesIndirect_Injected",
            "RayTracingMeshInstanceConfig",
            7,
        ),
        (
            "AddGeometryInstancesIndirect_Injected",
            "RayTracingGeometryInstanceConfig",
            7,
        ),
        (
            "AddMultiGeometryInstancesIndirect_Injected",
            "RayTracingMultiGeometryInstanceConfig",
            12,
        ),
    ] {
        let Ok(ty) = vm.find_type(asm, &format!("UnityEngine.Rendering.{kind}")) else {
            continue;
        };
        bind(
            vm,
            name,
            count,
            Arc::new(move |e, vm, a| {
                let config = managed_utf16::typed_referenced_value(vm, &a[1], &ty)?;
                // Preserve all managed null/submesh/stride/count checks. Only
                // inspect owned references; do not chase graphics buffer handles.
                if kind == "RayTracingMeshInstanceConfig" {
                    let mesh = get_field(vm, &config, "mesh")?;
                    if !mesh.is_null() {
                        e.world()?.id(&mesh)?;
                    }
                }
                match count {
                    4 | 5 => {
                        e.layouts.mat4(vm, &a[2])?;
                        if count == 5 {
                            a[3].as_native_int()?;
                        }
                    }
                    6 => {
                        let addr = a[2].as_native_int()? as usize;
                        let stride = usize::try_from(
                            get_field(vm, &a[3], "<size>k__BackingField")?.as_i32()?,
                        )
                        .map_err(|_| host("negative ray instance stride"))?;
                        let n = a[4].as_i32()? as u32 as usize;
                        vm.check_owned_guest_range(
                            addr,
                            n.checked_mul(stride)
                                .ok_or_else(|| host("ray instance range overflow"))?,
                        )?;
                    }
                    7 => {
                        a[2].as_native_int()?;
                        a[3].as_i32()?;
                        a[4].as_native_int()?;
                        a[5].as_i32()?;
                    }
                    12 => {
                        a[2].as_native_int()?;
                        a[3].as_native_int()?;
                        for arg in &a[4..9] {
                            arg.as_i32()?;
                        }
                        a[9].as_native_int()?;
                        a[10].as_i32()?;
                    }
                    _ => unreachable!(),
                }
                a[count - 1].as_i32()?;
                Ok(Some(Value::I32(0)))
            }),
        );
    }
    true
}

#[test]
#[ignore = "requires the original UnityEngine.CoreModule Linux Mono profile"]
fn original_ray_unavailable() -> anyhow::Result<()> {
    use crate::native::{bind, session};
    use Value::I32 as I;
    use crysirror_dotnet::clr::{Error, MethodHandle, metadata::TypeSig};
    use std::{env, fs, path::PathBuf};
    let version = env::var("UNITY_FRAMEWORK_VERSION")?;
    let dir = PathBuf::from(env::var("UNITY_FRAMEWORK_DIR")?);
    let mut vm = Runtime::with_game_config(Default::default());
    for module in [
        "mscorlib",
        "netstandard",
        "Unity.Scripting",
        "UnityEngine.SharedInternalsModule",
        "UnityEngine.ManagedKernelModule",
        "UnityEngine.ScriptingModule",
        "UnityEngine.CoreModule",
    ] {
        let file = dir.join(format!("{module}.dll"));
        if file.is_file() {
            vm.load_assembly(&fs::read(file)?)?;
        }
    }
    let e = session::empty_engine_for_target(&version, [32, 32], Some(24));
    bind::install(&mut vm, &e);
    let rt = e.managed_type(&vm, AS_STD)?;
    let asm = rt.assembly;
    let settings = e.managed_type(&vm, &format!("{AS_STD}/Settings"))?;
    let desc = vm.default_value(&settings)?;
    let raw = vm.invoke_static(asm, AS_STD, "Create", &[desc])?.unwrap();
    let h = vm.new_object(&rt)?;
    let _guard = vm.root(h)?;
    vm.set_field(h, "m_Ptr", raw.clone())?;
    let this = Value::Object(h);
    let call = |vm: &mut Runtime, name: &str, params: &[Value]| -> R<Option<Value>> {
        let m = vm.find_method(asm, AS_STD, name, params.len())?;
        let mut values = vec![this.clone()];
        values.extend_from_slice(params);
        vm.invoke(m, &values)
    };
    if version == "2023.1.22f1" {
        for (name, args) in [
            ("RemoveInstance_InstanceID", vec![I(1)]),
            ("UpdateInstancePropertyBlock", vec![I(1), Value::Null]),
        ] {
            assert_eq!(call(&mut vm, name, &args)?, None);
        }
        vm.invoke_static(asm, AS_STD, "Destroy", std::slice::from_ref(&this))?;
        assert!(call(&mut vm, "RemoveInstance_InstanceID", &[I(1)]).is_err());
        return Ok(());
    }
    let scene = e.world()?.new_scene("RT", "RT.unity", 0);
    e.world()?.active_scene = scene;
    let go = bind::core::create_game_object(&e, &mut vm, None, "RT Renderer", false)?;
    let ty = vm.find_type(asm, "UnityEngine.MeshRenderer")?;
    let id = bind::core::add_component(&e, &mut vm, go, &ty)?;
    let renderer = e.world()?.wrapper(id)?;
    let flags = vm.find_type(asm, "UnityEngine.Rendering.RayTracingSubMeshFlags")?;
    let bitset = Value::Object(vm.new_array(flags.clone(), vec![I(1), I(0), I(3)])?);
    // Select the enum-array overload, not the deprecated bool[] overload.
    let module = vm.assembly(asm)?;
    let add = module
        .type_def(rt.token)?
        .methods
        .iter()
        .filter_map(|&k| module.method(k).ok())
        .find(|m| {
            m.name == "AddInstance"
                && m.signature.params.len() == 6
                && m.signature.params[1]
                    == TypeSig::SzArray(Box::new(TypeSig::ValueType(flags.token)))
        })
        .map(|m| MethodHandle::new(asm, m.token))
        .ok_or_else(|| host("renderer AddInstance not found"))?;
    let mut params = [
        this.clone(),
        Value::Null,
        bitset.clone(),
        I(1),
        I(0),
        I(0xff),
        I(-1),
    ];
    let err = vm.invoke(add.clone(), &params).unwrap_err();
    assert!(
        matches!(&err,Error::Managed{type_name,..} if type_name=="System.ArgumentNullException"),
        "{err}"
    );
    params[1] = renderer.clone();
    assert_eq!(vm.invoke(add, &params)?, Some(I(0)));
    assert_eq!(vm.array_values(&bitset)?, vec![I(1), I(0), I(3)]);
    let matrix = e
        .layouts
        .new_mat4(&mut vm, glam::Mat4::from_translation(glam::Vec3::X))?;
    let aabbs = vm.find_type(asm, "UnityEngine.Rendering.RayTracingAABBsInstanceConfig")?;
    let config = vm.default_value(&aabbs)?;
    // A disabled GPU must not bypass the IL argument check for a null buffer.
    let err = call(&mut vm, "AddInstance", &[config, matrix.clone(), I(-1)]).unwrap_err();
    assert!(
        matches!(&err,Error::Managed{type_name,..} if type_name=="System.ArgumentNullException"),
        "{err}"
    );
    for suffix in ["Renderer", "Handle"] {
        let first = if suffix == "Renderer" {
            renderer.clone()
        } else {
            I(-1)
        };
        for name in ["UpdateInstanceID", "UpdateInstanceMask"] {
            call(
                &mut vm,
                &format!("{name}_{suffix}"),
                &[first.clone(), I(-1)],
            )?;
        }
        let geom = format!("UpdateInstanceGeometry_{suffix}");
        if vm.find_method(asm, AS_STD, &geom, 1).is_ok() {
            call(&mut vm, &geom, std::slice::from_ref(&first))?;
        }
    }
    call(
        &mut vm,
        "UpdateInstanceTransform_Renderer",
        std::slice::from_ref(&renderer),
    )?;
    call(&mut vm, "UpdateInstanceTransform_Handle", &[I(0), matrix])?;
    call(&mut vm, "RemoveInstance_Renderer", &[renderer])?;
    call(&mut vm, "RemoveInstance_InstanceID", &[I(0)])?;
    if vm.find_method(asm, AS_STD, "RemoveInstances", 2).is_ok() {
        call(&mut vm, "RemoveInstances", &[I(-1), I(-1)])?;
    }
    if vm.find_method(asm, AS_STD, "GetNativeBufferPtr", 0).is_ok() {
        assert_eq!(
            call(&mut vm, "GetNativeBufferPtr", &[])?,
            Some(Value::NativeInt(0))
        );
    }
    assert_eq!(call(&mut vm, "GetInstanceCount", &[])?, Some(I(0)));
    assert_eq!(call(&mut vm, "GetSize", &[])?, Some(Value::I64(0)));
    vm.invoke_static(asm, AS_STD, "Destroy", &[this.clone()])?;
    assert!(
        !e.device_settings()?
            .acceleration_structures
            .contains(&raw.as_native_int()?)
    );
    assert!(
        vm.invoke_static(
            asm,
            AS_STD,
            "UpdateInstanceMask_Handle_Injected",
            &[raw, I(0), I(1)]
        )
        .is_err()
    );
    Ok(())
}
