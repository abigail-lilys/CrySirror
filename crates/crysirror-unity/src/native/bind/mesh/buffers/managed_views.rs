// SPDX-License-Identifier: MPL-2.0
//! The 2022.3 instance and 2023.1 injected calls return a managed
//! GraphicsBuffer. Later injected ABIs instead return its native pointer.
use super::*;
use crate::native::{bind::props::mono6, math::put};
use crysirror_dotnet::clr::{metadata::TypeSig, runtime::MethodKey};

const M: &str = "UnityEngine.Mesh";
const GB: &str = "UnityEngine.GraphicsBuffer";

fn instance_profile(e: &Engine, guid: [u8; 16]) -> bool {
    e.build_target == Some(24)
        && e.unity_version == "2022.3.62f3"
        && guid
            == [
                0x22, 0x28, 0xa8, 0xc3, 0xa5, 0x90, 0x81, 0x4e, 0x98, 0xee, 0xe7, 0x53, 0x62, 0x86,
                0x28, 0x10,
            ]
}

pub(super) fn install(vm: &mut Runtime, e: &Shared) {
    let Some((asm, module)) = vm
        .assemblies()
        .find(|(_, a)| a.name == "UnityEngine.CoreModule")
    else {
        return;
    };
    let ptr =
        mono6::verified_linux_core(e, module.module_version_id) && e.unity_version == "2023.1.22f1";
    if !ptr && !instance_profile(e, module.module_version_id) {
        return;
    }
    let (Ok(ty), Ok(buffer), Ok(shape)) = (
        vm.find_type(asm, M),
        vm.find_type(asm, GB),
        vm.find_type(asm, "UnityEngine.BlendShape"),
    ) else {
        return;
    };
    for method in [
        "GetVertexBufferImpl",
        "GetIndexBufferImpl",
        "GetBoneWeightBufferImpl",
        "GetBlendShapeBufferImpl",
        "GetBoneWeightBufferLayoutInternal",
        "GetBlendShapeOffsetInternal",
    ] {
        // 2022 vertex/index and 2023.1 integer-layout access already use
        // the ordinary device and pointer handlers respectively.
        if (!ptr && matches!(method, "GetVertexBufferImpl" | "GetIndexBufferImpl"))
            || (ptr && method == "GetBoneWeightBufferLayoutInternal")
        {
            continue;
        }
        let mut args = Vec::new();
        let mut names = Vec::new();
        if ptr {
            args.push(TypeSig::I);
            names.push("System.IntPtr");
        }
        if !matches!(
            method,
            "GetIndexBufferImpl" | "GetBoneWeightBufferLayoutInternal"
        ) {
            args.push(TypeSig::I4);
            names.push("System.Int32");
        }
        let ret = match method {
            "GetBlendShapeOffsetInternal" => {
                args.push(TypeSig::ByRef(Box::new(TypeSig::ValueType(shape.token))));
                names.push("UnityEngine.BlendShape&");
                TypeSig::Void
            }
            "GetBoneWeightBufferLayoutInternal" => TypeSig::I4,
            _ => TypeSig::Class(buffer.token),
        };
        let name = if ptr || ret == TypeSig::Void {
            format!("{method}_Injected")
        } else {
            method.to_owned()
        };
        if !vm
            .find_method(asm, M, &name, args.len())
            .and_then(|m| vm.assembly(asm)?.method(m.token))
            .is_ok_and(|d| {
                if d.owner != ty.token {
                    return false;
                }
                if ptr {
                    return mono6::matches_call(d, &args, &ret);
                }
                let sig = &d.signature;
                d.flags & 0x2410 == 0
                    && d.impl_flags == 0x1000
                    && d.body.is_none()
                    && sig.has_this
                    && !sig.explicit_this
                    && sig.generic_arity == 0
                    && sig.sentinel.is_none()
                    && sig.calling_convention == 0
                    && sig.params == args
                    && sig.return_type == ret
            })
        {
            continue;
        }
        let (e, ty, buffer, shape) = (e.clone(), ty.clone(), buffer.clone(), shape.clone());
        vm.bind(MethodKey::new(M, &name, &names, ptr), move |vm, a| {
            let receiver = if ptr {
                mono6::asset_receiver(&e, vm, &ty, CLASS_MESH, &a[0])?
            } else {
                a[0].clone()
            };
            let id = e.world()?.id(&receiver)?;
            if method == "GetBoneWeightBufferLayoutInternal" {
                return Ok(Some(Value::I32(weights::dimension(
                    &e,
                    id,
                    mesh(&e, id)?.as_ref(),
                )?)));
            }
            if method == "GetBlendShapeOffsetInternal" {
                let m = mesh(&e, id)?;
                let shapes = m.skin.as_ref().map_or(&[][..], |s| s.shapes.as_slice());
                let value = blend::descriptor(vm, &shape, shapes, a[1].as_i32()?)?;
                put(vm, &a[2], value)?;
                return Ok(None);
            }
            let obj = vm.new_object(&buffer)?;
            let keep = vm.root(obj)?;
            let address = match method {
                "GetVertexBufferImpl" => device::acquire(&e, vm, &receiver, Some(a[1].as_i32()?))?,
                "GetIndexBufferImpl" => device::acquire(&e, vm, &receiver, None)?,
                "GetBoneWeightBufferImpl" => weights::acquire(&e, vm, id, a[1].as_i32()?)?,
                "GetBlendShapeBufferImpl" => {
                    let m = mesh(&e, id)?;
                    let shapes = m.skin.as_ref().map_or(&[][..], |s| s.shapes.as_slice());
                    blend::acquire(&e, vm, id, &m, shapes, a[1].as_i32()?)?
                }
                _ => return Err(host("unexpected managed Mesh buffer request")),
            };
            if address == 0 {
                return Ok(Some(Value::Null));
            }
            vm.set_field(keep.object(), "m_Ptr", Value::NativeInt(address))?;
            Ok(Some(Value::Object(obj)))
        });
    }
}

#[test]
#[ignore = "requires the original 2022.3 or 2023.1 Linux Mono CoreModule"]
fn original_managed_mesh_views() -> anyhow::Result<()> {
    use crate::native::{
        bind::{self, compute},
        session,
    };
    use glam::Vec3;
    use std::sync::Arc;
    let d = std::path::PathBuf::from(std::env::var("UNITY_FRAMEWORK_DIR")?);
    let mut vm = Runtime::with_game_config(Default::default());
    let asm = vm.load_assembly(&std::fs::read(d.join("UnityEngine.CoreModule.dll"))?)?;
    let e = session::empty_engine_for_target(
        &std::env::var("UNITY_FRAMEWORK_VERSION")?,
        [128, 128],
        Some(24),
    );
    bind::install(&mut vm, &e);
    let obj = vm.new_object(&vm.find_type(asm, M)?)?;
    let _root = vm.root(obj)?;
    let asset = Value::Object(obj);
    vm.invoke(
        vm.find_method(asm, M, ".ctor", 0)?,
        std::slice::from_ref(&asset),
    )?;
    let id = e.world()?.id(&asset)?;
    update(&e, id, |m| {
        m.positions = vec![Vec3::X, Vec3::Y, Vec3::Z];
        m.submeshes = vec![SubMesh {
            indices: vec![2, 0, 1],
            ..Default::default()
        }];
    })?;
    let check =
        |vm: &mut Runtime, method: &str, arg: Option<i32>| -> anyhow::Result<Option<Vec<u8>>> {
            let get = vm.find_method(asm, M, method, usize::from(arg.is_some()))?;
            let mut args = vec![asset.clone()];
            args.extend(arg.map(Value::I32));
            let buffer = vm.invoke(get, &args)?.unwrap();
            if buffer.is_null() {
                return Ok(None);
            }
            let _hold = vm.root(buffer.as_object()?)?;
            let (base, n) = compute::readback_range(&e, vm, &buffer, None)?.unwrap();
            let bytes = vm.read_native(base, n)?.to_vec();
            let dispose = vm.find_method(asm, GB, "Dispose", 0)?;
            vm.invoke(dispose, &[buffer])?;
            Ok(Some(bytes))
        };
    let v = check(&mut vm, "GetVertexBuffer", Some(0))?.unwrap();
    assert_eq!(
        &v[..12],
        &[1f32, 0., 0.]
            .into_iter()
            .flat_map(f32::to_le_bytes)
            .collect::<Vec<_>>()
    );
    let i = check(&mut vm, "GetIndexBuffer", None)?.unwrap();
    assert_eq!(&i[..6], &[2u8, 0, 0, 0, 1, 0]);
    assert_eq!(check(&mut vm, "GetBoneWeightBuffer", Some(4))?, None);
    update(&e, id, |m| {
        m.skin = Some(Arc::new(crate::native::gfx::MeshSkin {
            weights: vec![[0.5, 0.25, 0.125, 0.125]; 3],
            joints: vec![[2, 3, 5, 7]; 3],
            ..Default::default()
        }))
    })?;
    let layout = vm.find_method(asm, M, "get_skinWeightBufferLayout", 0)?;
    assert_eq!(vm.invoke(layout, &[asset.clone()])?, Some(Value::I32(4)));
    let weights = check(&mut vm, "GetBoneWeightBuffer", Some(4))?.unwrap();
    assert_eq!(weights.len(), 96);
    assert_eq!(weights[..4], 0.5f32.to_le_bytes());
    assert_eq!(weights[28..32], 7u32.to_le_bytes());
    assert_eq!(
        check(&mut vm, "GetBoneWeightBuffer", Some(1))?.unwrap(),
        2u32.to_le_bytes().repeat(3)
    );
    blend::exercise(&e, &mut vm, asm, id, &asset)?;
    Ok(())
}
