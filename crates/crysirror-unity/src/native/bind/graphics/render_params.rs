// SPDX-License-Identifier: MPL-2.0
//! `Graphics.RenderMesh` and its relatives (2021.2+): operands travel in a
//! `RenderParams` struct. Geometry which only a vertex shader produces —
//! procedural and indirect draws — is reported, not drawn.
use super::instances5::{Instance, per_instance};
use super::*;
use crate::native::{bind::extras::get_field, host};
use std::sync::Arc;

const G: &str = "UnityEngine.Graphics";

struct Params {
    material: Option<i32>,
    layer: i32,
    camera: Option<i32>,
    casting: i32,
    receive: bool,
    block: Option<Arc<crate::native::gfx::MaterialData>>,
}

fn params(e: &Engine, vm: &mut Runtime, v: &Value) -> R<Params> {
    let v = crate::native::math::deref(vm, v)?;
    let field = |name: &str| get_field(vm, &v, &format!("<{name}>k__BackingField"));
    let (material, camera, props) = (field("material")?, field("camera")?, field("matProps")?);
    let (layer, casting) = (field("layer")?.as_i32()?, field("shadowCastingMode")?.as_i32()?);
    let receive = bool_arg(&field("receiveShadows")?)?;
    let block = if props.is_null() { None } else { Some(Arc::new(super::super::renderer::block(e, vm, &props)?.1)) };
    Ok(Params { material: id_of(e, &material)?, layer, camera: id_of(e, &camera)?, casting, receive, block })
}

fn draw(e: &Engine, p: &Params, mesh: &Value, submesh: i32, matrices: &[Mat4]) -> R<()> {
    let mesh = id_of(e, mesh)?.ok_or_else(|| host("Graphics.RenderMesh without a mesh"))?;
    let count = super::super::mesh::mesh(e, mesh)?.submeshes.len();
    // The player clamps the index to the last submesh.
    let submesh = submesh.clamp(0, count.max(1) as i32 - 1);
    let draws = matrices.iter().enumerate().map(|(i, &matrix)| DrawCall {
        shadow_prototype: None,
        instance: Some(Instance { receive: p.receive, casting: p.casting, block: per_instance(&p.block, i) }),
        mesh,
        submesh,
        matrix,
        material: p.material,
        layer: p.layer,
        camera: p.camera,
    });
    e.gfx()?.draw_queue.extend(draws);
    Ok(())
}

/// Matrices from `count` instance records in guest memory.
fn instance_matrices(vm: &mut Runtime, data: usize, layout: &Value, count: usize) -> R<Vec<Mat4>> {
    let layout = crate::native::math::deref(vm, layout)?;
    let field = |name: &str| -> R<usize> {
        usize::try_from(get_field(vm, &layout, &format!("<{name}>k__BackingField"))?.as_i32()?)
            .map_err(|_| host("instance data layout"))
    };
    let (size, offset) = (field("size")?, field("offsetObjectToWorld")?);
    if count > 1023 || offset + 64 > size {
        return Err(host("invalid instance data layout"));
    }
    let bytes = vm.read_native(data, size * count)?;
    Ok(bytes
        .chunks_exact(size)
        .map(|record| {
            let mut m = [0f32; 16];
            for (slot, word) in m.iter_mut().zip(record[offset..offset + 64].chunks_exact(4)) {
                *slot = f32::from_le_bytes(word.try_into().unwrap());
            }
            Mat4::from_cols_array(&m)
        })
        .collect())
}

/// Bind draws whose vertices or placement come from a shader.
pub(super) fn shader_geometry(vm: &mut Runtime, e: &Shared, names: &[&'static str], arity: usize) {
    for &name in names {
        on(vm, e, G, &[name], arity, true, move |e, _, _| {
            e.warn(format!("Graphics {name}: shader-generated geometry is not drawn by this player"));
            Ok(None)
        });
    }
}

pub(super) fn install(vm: &mut Runtime, e: &Shared) {
    on(vm, e, G, &["Internal_RenderMesh_Injected"], 5, true, |e, vm, a| {
        let p = params(e, vm, &a[0])?;
        let matrix = e.layouts.mat4(vm, &a[3])?;
        draw(e, &p, &a[1], a[2].as_i32()?, &[matrix])?;
        Ok(None)
    });
    on(vm, e, G, &["Internal_RenderMeshInstanced_Injected"], 6, true, |e, vm, a| {
        let p = params(e, vm, &a[0])?;
        let matrices = instance_matrices(vm, a[3].as_native_int()? as usize, &a[4], a[5].as_i32()? as u32 as usize)?;
        draw(e, &p, &a[1], a[2].as_i32()?, &matrices)?;
        Ok(None)
    });
    for (names, arity) in [
        (&["Internal_RenderMeshPrimitives_Injected", "Internal_RenderPrimitives_Injected"][..], 4usize),
        (&["Internal_RenderMeshIndirect_Injected", "Internal_RenderPrimitivesIndirect_Injected"], 5),
        (&["Internal_RenderPrimitivesIndexed_Injected", "Internal_RenderPrimitivesIndexedIndirect_Injected"], 6),
        (&["Internal_DrawProceduralIndirectNowGraphicsBuffer"], 3),
        (&["Internal_DrawProceduralIndexedIndirectNowGraphicsBuffer"], 4),
        (&["Internal_DrawProceduralIndirectGraphicsBuffer_Injected"], 10),
        (&["Internal_DrawProceduralIndexedIndirectGraphicsBuffer_Injected"], 11),
        (&["Internal_DrawMeshInstancedIndirectGraphicsBuffer_Injected"], 13),
    ] {
        shader_geometry(vm, e, names, arity);
    }
    on(vm, e, G, &["Internal_SetRandomWriteTargetGraphicsBuffer"], 3, true, |_, _, _| Ok(None));
    // OpenGLESVersion.None: no OpenGL ES device.
    on(vm, e, G, &["GetMinOpenGLESVersion"], 0, true, |_, _, _| Ok(Some(Value::I32(0))));
}
