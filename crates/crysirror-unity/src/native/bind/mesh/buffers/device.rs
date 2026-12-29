// SPDX-License-Identifier: MPL-2.0
//! GraphicsBuffer wrappers borrow mesh-owned stream storage. SetData
//! changes the draw image, leaving Mesh.GetVertices/GetIndices alone.
//! CPU replacement is detected by revision, as for native plugin views.
use super::*;
use crate::native::bind::{
    compute,
    props::{self, mono6},
};
use crysirror_dotnet::clr::{metadata::TypeSig, runtime::MethodKey};
use std::sync::Arc;

const MESH: &str = "UnityEngine.Mesh";

pub(crate) fn draw_mesh(e: &Engine, id: i32) -> R<Arc<MeshData>> {
    let gfx = e.gfx()?;
    if let Some(cpu) = gfx.meshes.get(&id) {
        return Ok(gfx
            .device_meshes
            .get(&id)
            .filter(|(revision, _)| *revision == cpu.revision)
            .map_or(cpu, |(_, device)| device)
            .clone());
    }
    drop(gfx);
    mesh(e, id)
}

pub(crate) fn write_view(
    e: &Engine,
    vm: &mut Runtime,
    id: i32,
    stream: Option<i32>,
    revision: u64,
    base: usize,
    len: usize,
) -> R<()> {
    if mesh(e, id)?.revision != revision {
        return Err(host("Mesh buffer was replaced"));
    }
    let mut data = draw_mesh(e, id)?;
    let m = Arc::make_mut(&mut data);
    let bytes = vm.read_native(base, len)?;
    if let Some(s) = stream {
        let n = m.positions.len();
        decode_stream(m, &layout(e, id)?, s, &bytes, 0, n)?;
    } else {
        let width = if m.index_format == 0 { 2 } else { 4 };
        for i in 0..m.submeshes.len() {
            let start = m.index_start(i) as usize * width;
            let indices = &mut m.submeshes[i].indices;
            let source = bytes
                .get(start..start + indices.len() * width)
                .ok_or_else(|| host("mesh device index range"))?;
            for (index, item) in indices.iter_mut().zip(source.chunks_exact(width)) {
                *index = if width == 2 {
                    u16::from_le_bytes(item.try_into().unwrap()) as u32
                } else {
                    u32::from_le_bytes(item.try_into().unwrap())
                };
            }
        }
    }
    m.channel_source.invalidate();
    let mut gfx = e.gfx()?;
    m.revision = gfx.revision();
    gfx.device_meshes.insert(id, (revision, data));
    Ok(())
}

pub(super) fn acquire(e: &Engine, vm: &mut Runtime, object: &Value, stream: Option<i32>) -> R<isize> {
    let id = e.world()?.id(object)?;
    let addr = plugin_view(e, vm, id, stream)?.as_native_int()? as usize;
    if addr == 0 {
        return Ok(0);
    }
    let m = mesh(e, id)?;
    let (size, flag, path) = match stream {
        Some(s) => (
            stride(&layout(e, id)?, s)?,
            1,
            "crysirror.vertexBufferTarget",
        ),
        None => (
            if m.index_format == 0 { 2 } else { 4 },
            2,
            "crysirror.indexBufferTarget",
        ),
    };
    let length = vm
        .domain_storage_length(addr)
        .ok_or_else(|| host("expired mesh buffer"))?;
    if size == 0 || length % size != 0 {
        return Err(host("invalid mesh stream stride"));
    }
    let kind = props::get_num(e, id, path, flag as f64)? as i32 | flag;
    compute::mesh_view(e, addr, length / size, size, kind, (id, stream, m.revision))
}

pub(super) fn install(vm: &mut Runtime, e: &Shared) {
    let Some((asm, _)) = vm
        .assemblies()
        .find(|(_, a)| a.name == "UnityEngine.CoreModule")
    else {
        return;
    };
    let Ok(ty) = vm.find_type(asm, MESH) else {
        return;
    };
    let Ok(buffer) = vm.find_type(asm, "UnityEngine.GraphicsBuffer") else {
        return;
    };
    for (name, arity) in [("GetVertexBufferImpl", 1), ("GetIndexBufferImpl", 0)] {
        let native = format!("{name}_Injected");
        if let Ok(m) = vm.find_method(asm, MESH, &native, arity + 1) {
            let mut params = vec![TypeSig::I];
            let mut names = vec!["System.IntPtr"];
            if arity == 1 {
                params.push(TypeSig::I4);
                names.push("System.Int32");
            }
            if !vm.assembly(asm).is_ok_and(|a| {
                mono6::verified_linux_core(e, a.module_version_id)
                    && a.method(m.token).is_ok_and(|d| {
                        d.owner == ty.token && mono6::matches_call(d, &params, &TypeSig::I)
                    })
            }) {
                continue;
            }
            let engine = e.clone();
            let ty = ty.clone();
            vm.bind(
                MethodKey::new(MESH, &native, &names, true),
                move |vm, args| {
                    let object = mono6::asset_receiver(&engine, vm, &ty, CLASS_MESH, &args[0])?;
                    let stream = args.get(1).map(Value::as_i32).transpose()?;
                    Ok(Some(Value::NativeInt(acquire(
                        &engine, vm, &object, stream,
                    )?)))
                },
            );
        } else if vm.find_method(asm, MESH, name, arity).is_ok() {
            let ty = buffer.clone();
            on(vm, e, MESH, &[name], arity, false, move |e, vm, a| {
                let stream = a.get(1).map(Value::as_i32).transpose()?;
                let obj = vm.new_object(&ty)?;
                let keep = vm.root(obj)?;
                let p = acquire(e, vm, &a[0], stream)?;
                if p == 0 {
                    return Ok(Some(Value::Null));
                }
                vm.set_field(keep.object(), "m_Ptr", Value::NativeInt(p))?;
                Ok(Some(Value::Object(obj)))
            });
        }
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
    const GB: &str = "UnityEngine.GraphicsBuffer";
    let vertices = vm.find_method(asm, MESH, "GetVertexBuffer", 1)?;
    let indices = vm.find_method(asm, MESH, "GetIndexBuffer", 0)?;
    let value = |vm: &mut Runtime, name: &str, obj: &Value| -> anyhow::Result<i32> {
        let m = vm.find_method(asm, GB, name, 0)?;
        Ok(vm.invoke(m, &[obj.clone()])?.unwrap().as_i32()?)
    };
    let args = [asset.clone(), Value::I32(0)];
    let v = vm.invoke(vertices.clone(), &args)?.unwrap();
    let _keep = vm.root(v.as_object()?)?;
    let alias = vm.invoke(vertices, &args)?.unwrap();
    let _keep_alias = vm.root(alias.as_object()?)?;
    let i = vm.invoke(indices, &[asset.clone()])?.unwrap();
    let _keep_i = vm.root(i.as_object()?)?;
    assert_eq!(value(vm, "get_count", &v)?, 3);
    assert_eq!(value(vm, "get_stride", &v)?, 12);
    assert_eq!(value(vm, "get_target", &v)? & 1, 1);
    assert_eq!(value(vm, "get_count", &i)?, 3);
    let stride = value(vm, "get_stride", &i)?;
    assert!(matches!(stride, 2 | 4));
    assert_eq!(value(vm, "get_target", &i)? & 2, 2);
    let (start, len) = compute::readback_range(e, vm, &alias, None)?.unwrap();
    assert_eq!(len, 36);
    assert_eq!(vm.read_native(start, 4)?, (-2f32).to_le_bytes());
    let dispose = vm.find_method(asm, GB, "Dispose", 0)?;
    let write = vm.find_method(asm, GB, "InternalSetNativeData", 5)?;
    let ptr = vm.allocate_domain_storage(4, 4)?;
    for (target, bytes, width) in [
        (&v, 4.25f32.to_le_bytes(), 4),
        (&i, 2u32.to_le_bytes(), stride),
    ] {
        vm.write_native(ptr, &bytes)?;
        vm.invoke(
            write.clone(),
            &[
                target.clone(),
                Value::NativeInt(ptr as isize),
                Value::I32(0),
                Value::I32(0),
                Value::I32(1),
                Value::I32(width),
            ],
        )?;
    }
    vm.release_domain_storage(ptr)?;
    let gb = vm.find_type(asm, GB)?;
    let array = vm.builtin("System.Array");
    let int = vm.builtin("System.Int32");
    let sig = [array, int.clone(), int.clone(), int];
    let set = vm.find_method_by_signature(&gb, "SetData", &sig)?;
    let get = vm.find_method_by_signature(&gb, "GetData", &sig)?;
    let float = vm.builtin("System.Single");
    let source = vm.new_array(
        float.clone(),
        vec![Value::F32(-11.), Value::F32(6.), Value::F32(-13.)],
    )?;
    let _hold_src = vm.root(source)?;
    let target = vm.new_array(float, vec![Value::F32(-7.); 4])?;
    let _hold_dst = vm.root(target)?;
    // Reject an overrun even when the device range would be valid.
    let original = vm.read_native(start, len)?.to_vec();
    let invalid = vm
        .invoke(
            set.clone(),
            &[
                v.clone(),
                Value::Object(source),
                Value::I32(2),
                Value::I32(0),
                Value::I32(2),
            ],
        )
        .unwrap_err();
    assert!(
        invalid.to_string().contains("ArgumentOutOfRangeException"),
        "{invalid}"
    );
    assert_eq!(vm.read_native(start, len)?, original);
    vm.invoke(
        set,
        &[
            v.clone(),
            Value::Object(source),
            Value::I32(1),
            Value::I32(2),
            Value::I32(1),
        ],
    )?;
    vm.invoke(
        get,
        &[
            alias.clone(),
            Value::Object(target),
            Value::I32(1),
            Value::I32(1),
            Value::I32(2),
        ],
    )?;
    for (index, expected) in [-7., -1., 6., -7.].into_iter().enumerate() {
        assert_eq!(
            vm.read_byref(&crysirror_dotnet::clr::value::ManagedByRef::ArrayElement {
                array: target,
                index
            })?,
            Value::F32(expected)
        );
    }
    assert_eq!(draw_mesh(e, id)?.positions[0].z, 6.);
    assert_eq!(mesh(e, id)?.positions[0].z, 0.);
    vm.invoke(dispose.clone(), &[v])?;
    assert_eq!(
        compute::readback_range(e, vm, &alias, None)?,
        Some((start, len))
    );
    assert_eq!(vm.read_native(start, 4)?, 4.25f32.to_le_bytes());
    let cpu = mesh(e, id)?;
    let draw = draw_mesh(e, id)?;
    assert_ne!(cpu.revision, draw.revision);
    assert_eq!(draw.positions[0].x, 4.25);
    assert_eq!(cpu.positions[0].x, -2.);
    assert_eq!(draw.submeshes[0].indices, [2, 1, 2]);
    assert_eq!(cpu.submeshes[0].indices, [0, 1, 2]);
    vm.invoke(dispose.clone(), &[alias])?;
    vm.invoke(dispose, &[i])?;
    update(e, id, |_| {})?;
    release_stale_views(e, vm)?;
    assert!(vm.domain_storage_length(start).is_none());
    assert_eq!(draw_mesh(e, id)?.positions[0].x, -2.);
    super::weights::exercise(e, vm, asm, id, asset)?;
    if e.unity_version == "2023.2.22f1" || e.unity_version.starts_with("6000.") {
        super::blend::exercise(e, vm, asm, id, asset)?;
    }
    Ok(())
}
