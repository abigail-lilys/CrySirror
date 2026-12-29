// SPDX-License-Identifier: MPL-2.0
//! Linux Mono Mesh.GetBlendShapeBufferRange and the PerShape buffer.
//! Unity 6000.0 ScriptReference/Rendering.BlendShapeBufferLayout.PerShape:
//! ten contiguous 32-bit words, index first (serialized Mesh has it last).
use super::*;
use crate::{
    native::{
        bind::{compute, props::mono6},
        math::put,
    },
    unity6::{BlendDelta, BlendShape},
};
use crysirror_dotnet::clr::{metadata::TypeSig, runtime::MethodKey};
const M: &str = "UnityEngine.Mesh";
const OFFSET: &str = "GetBlendShapeOffsetInternal_Injected";
const BUFFER: &str = "GetBlendShapeBufferImpl_Injected";

// Nonnegative skin-view keys belong to BoneWeight layouts. The mesh revision
// and disposal path are shared with those borrowed device views.
const PER_SHAPE: i32 = -1;

fn single(s: &BlendShape) -> R<&[BlendDelta]> {
    let [(_, deltas)] = s.frames.as_slice() else {
        return Err(host(
            "multi-frame Mesh blend shape buffer layout not verified",
        ));
    };
    Ok(deltas)
}

pub(super) fn descriptor(vm: &mut Runtime, ty: &TypeHandle, shapes: &[BlendShape], index: i32) -> R<Value> {
    let i = index as usize;
    let rows = single(
        shapes
            .get(i)
            .ok_or_else(|| host("Mesh blend shape index"))?,
    )?;
    let first = shapes[..i].iter().try_fold(0usize, |n, s| {
        n.checked_add(single(s)?.len())
            .ok_or_else(|| host("Mesh blend shape offset overflow"))
    })?;
    let Value::Struct(mut s) = vm.default_value(ty)? else {
        return Err(host("Mesh BlendShape layout"));
    };
    for f in vm.instance_fields(ty)? {
        let v = match vm.assembly(f.assembly)?.field(f.token)?.name.as_str() {
            "m_FirstVertex" => i32::try_from(first).map_err(|_| host("Mesh blend shape offset"))?,
            "m_VertexCount" => {
                i32::try_from(rows.len()).map_err(|_| host("Mesh blend shape count"))?
            }
            "m_HasNormals" => i32::from(rows.iter().any(|r| r.normal != [0.; 3])),
            "m_HasTangents" => i32::from(rows.iter().any(|r| r.tangent != [0.; 3])),
            _ => return Err(host("unexpected Mesh BlendShape field")),
        };
        s.fields.insert(f, Value::I32(v));
    }
    Ok(Value::Struct(s))
}

fn image(shapes: &[BlendShape], vertex_count: usize) -> R<Vec<u8>> {
    let mut bytes = Vec::new();
    for shape in shapes {
        let rows = single(shape)?;
        bytes
            .try_reserve(
                rows.len()
                    .checked_mul(40)
                    .ok_or_else(|| host("Mesh blend shape size"))?,
            )
            .map_err(|_| host("Mesh blend shape allocation"))?;
        for row in rows {
            if row.index as usize >= vertex_count {
                return Err(host("Mesh blend shape vertex index"));
            }
            bytes.extend_from_slice(&row.index.to_le_bytes());
            for xyz in [row.position, row.normal, row.tangent] {
                for v in xyz {
                    bytes.extend_from_slice(&v.to_le_bytes());
                }
            }
        }
    }
    Ok(bytes)
}

pub(super) fn acquire(
    e: &Engine,
    vm: &mut Runtime,
    id: i32,
    m: &MeshData,
    shapes: &[BlendShape],
    layout: i32,
) -> R<isize> {
    if layout != 0 {
        return Err(host(
            "Mesh blend shape buffer: only PerShape layout is verified",
        ));
    }
    release_stale_views(e, vm)?;
    let key = (id, PER_SHAPE);
    let old = e.gfx()?.weight_views.get(&key).copied();
    let addr = if let Some((_, addr)) = old {
        addr
    } else {
        let bytes = image(shapes, m.positions.len())?;
        if bytes.is_empty() {
            return Ok(0);
        }
        let addr = vm.allocate_domain_storage(bytes.len(), 16)?;
        if let Err(err) = vm.write_native(addr, &bytes) {
            vm.release_domain_storage(addr)?;
            return Err(err);
        }
        e.gfx()?.weight_views.insert(key, (m.revision, addr));
        addr
    };
    let len = vm
        .domain_storage_length(addr)
        .ok_or_else(|| host("expired Mesh blend shape view"))?;
    // The software device exposes the documented array of words as Structured<uint>.
    compute::skin_view(e, addr, len / 4, 4, 16)
}

pub(super) fn install(vm: &mut Runtime, e: &Shared) {
    if e.unity_version != "2023.2.22f1" && !e.unity_version.starts_with("6000.") {
        return;
    }
    let Some((asm, _)) = vm.assemblies().find(|(_, a)| {
        a.name == "UnityEngine.CoreModule" && mono6::verified_linux_core(e, a.module_version_id)
    }) else {
        return;
    };
    let (Ok(ty), Ok(shape)) = (
        vm.find_type(asm, M),
        vm.find_type(asm, "UnityEngine.BlendShape"),
    ) else {
        return;
    };
    for name in [OFFSET, BUFFER] {
        let mut params = vec![TypeSig::I, TypeSig::I4];
        let mut keys = vec!["System.IntPtr", "System.Int32"];
        let ret = if name == OFFSET {
            params.push(TypeSig::ByRef(Box::new(TypeSig::ValueType(shape.token))));
            keys.push("UnityEngine.BlendShape&");
            TypeSig::Void
        } else {
            TypeSig::I
        };
        if !vm
            .find_method(asm, M, name, params.len())
            .and_then(|m| vm.assembly(asm)?.method(m.token))
            .is_ok_and(|d| d.owner == ty.token && mono6::matches_call(d, &params, &ret))
        {
            continue;
        }
        let (engine, ty, shape) = (e.clone(), ty.clone(), shape.clone());
        vm.bind(MethodKey::new(M, name, &keys, true), move |vm, a| {
            let obj = mono6::asset_receiver(&engine, vm, &ty, CLASS_MESH, &a[0])?;
            let id = engine.world()?.id(&obj)?;
            let m = mesh(&engine, id)?;
            let shapes = m.skin.as_ref().map_or(&[][..], |s| s.shapes.as_slice());
            let arg = a[1].as_i32()?;
            if name == OFFSET {
                let out = descriptor(vm, &shape, shapes, arg)?;
                put(vm, &a[2], out)?;
                Ok(None)
            } else {
                Ok(Some(Value::NativeInt(acquire(
                    &engine, vm, id, &m, shapes, arg,
                )?)))
            }
        });
    }
}

#[cfg(test)]
pub(crate) fn exercise(
    e: &Engine,
    vm: &mut Runtime,
    asm: usize,
    id: i32,
    asset: &Value,
) -> anyhow::Result<()> {
    use crate::native::bind::extras::get_field;
    use std::sync::Arc;
    let original = mesh(e, id)?;
    let delta = BlendDelta {
        index: 2,
        position: [-1., 2., 3.],
        normal: [4., -5., 6.],
        tangent: [7., 8., -9.],
    };
    let mut second = delta.clone();
    second.index = 0;
    let shapes = vec![
        BlendShape {
            name: "a".into(),
            frames: vec![(100., vec![second, delta.clone()])],
        },
        BlendShape {
            name: "b".into(),
            frames: vec![(100., vec![delta])],
        },
    ];
    assert!(image(&shapes, 2).is_err());
    update(e, id, |m| {
        m.skin = Some(Arc::new(MeshSkin {
            shapes,
            ..Default::default()
        }))
    })?;
    let range = vm.find_method(asm, M, "GetBlendShapeBufferRange", 1)?;
    for (idx, first, last) in [(0, 0, 1), (1, 2, 2)] {
        let got = vm
            .invoke(range.clone(), &[asset.clone(), Value::I32(idx)])?
            .unwrap();
        assert_eq!(get_field(vm, &got, "m_StartIndex")?.as_i32()?, first);
        assert_eq!(get_field(vm, &got, "m_EndIndex")?.as_i32()?, last);
    }
    // The public overload checks supportsComputeShaders. Invoke the real
    // managed bridge independently to test readback even on the CPU device.
    let get = vm.find_method(asm, M, "GetBlendShapeBufferImpl", 1)?;
    let read = |vm: &mut Runtime| -> anyhow::Result<usize> {
        let obj = vm
            .invoke(get.clone(), &[asset.clone(), Value::I32(0)])?
            .unwrap();
        let _hold = vm.root(obj.as_object()?)?;
        let (p, n) = compute::readback_range(e, vm, &obj, None)?.unwrap();
        assert_eq!(n, 120);
        let expected: Vec<u8> = [2u32]
            .into_iter()
            .chain([-1f32, 2., 3., 4., -5., 6., 7., 8., -9.].map(f32::to_bits))
            .flat_map(u32::to_le_bytes)
            .collect();
        assert_eq!(vm.read_native(p, 4)?, 0u32.to_le_bytes());
        assert_eq!(vm.read_native(p + 40, 40)?, expected);
        assert_eq!(vm.read_native(p + 80, 40)?, expected);
        let dispose = vm.find_method(asm, "UnityEngine.GraphicsBuffer", "Dispose", 0)?;
        vm.invoke(dispose, &[obj])?;
        Ok(p)
    };
    let addr = read(vm)?;
    assert_eq!(read(vm)?, addr);
    e.gfx()?.store_mesh(id, original);
    release_stale_views(e, vm)?;
    assert!(vm.domain_storage_length(addr).is_none());
    Ok(())
}
