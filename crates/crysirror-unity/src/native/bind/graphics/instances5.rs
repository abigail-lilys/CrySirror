// SPDX-License-Identifier: MPL-2.0
//! Unity 5.5 has both a List<Matrix4x4> and counted array call.
//! Keep the property snapshot with the queue until all cameras finish.
use super::*;
use crate::native::{
    gfx::{LegacyBlockArrayKind, MaterialData},
    host,
};
use std::sync::Arc;

#[derive(Clone, Debug)]
pub(crate) struct Instance {
    pub receive: bool,
    pub casting: i32,
    pub block: Option<Arc<MaterialData>>,
}

pub(super) fn per_instance(block: &Option<Arc<MaterialData>>, i: usize) -> Option<Arc<MaterialData>> {
    let base = block.as_ref()?;
    if base.legacy_block_arrays.is_empty() {
        return Some(base.clone());
    }
    let mut m = MaterialData {
        colors: base.colors.clone(),
        floats: base.floats.clone(),
        matrices: base.matrices.clone(),
        textures: base.textures.clone(),
        ..Default::default()
    };
    for (name, array) in &base.legacy_block_arrays {
        let Some(kind) = array.projected else {
            continue;
        };
        let Some(data) = array.values.get(&kind) else {
            continue;
        };
        match kind {
            LegacyBlockArrayKind::Float => {
                if let Some(&f) = data.get(i) {
                    m.floats.insert(name.clone(), f);
                }
            }
            LegacyBlockArrayKind::Vector => {
                if let Some(v) = data.get(4 * i..4 * i + 4) {
                    m.colors.insert(name.clone(), Vec4::from_slice(v));
                }
            }
            LegacyBlockArrayKind::Matrix => {
                if let Some(v) = data.get(16 * i..16 * i + 16) {
                    m.matrices.insert(name.clone(), Mat4::from_cols_slice(v));
                }
            }
        }
    }
    Some(Arc::new(m))
}

pub(super) fn install(vm: &mut Runtime, e: &Shared) {
    for (name, n, list) in [
        ("Internal_DrawMeshInstancedList", 9, true),
        ("Internal_DrawMeshInstanced", 10, false),
        ("Internal_DrawMeshInstanced", 12, false),
    ] {
        on(
            vm,
            e,
            "UnityEngine.Graphics",
            &[name],
            n,
            true,
            move |e, vm, a| {
                let mesh = e.world()?.id(&a[0])?;
                let submesh = a[1].as_i32()?;
                if submesh < 0
                    || submesh as usize >= super::super::mesh::mesh(e, mesh)?.submeshes.len()
                {
                    return Err(host("invalid instanced submesh"));
                }
                let material = Some(e.world()?.id(&a[2])?);
                let matrices = if list {
                    vm.list_values(a[3].as_object()?)?
                } else {
                    vm.array_values(&a[3])?
                };
                let count = if list {
                    matrices.len()
                } else {
                    a[4].as_i32()? as usize
                };
                if count > 1023 || count > matrices.len() {
                    return Err(host("invalid instanced matrix count"));
                }
                let j = if list { 4 } else { 5 };
                let block = if a[j].is_null() {
                    None
                } else {
                    Some(Arc::new(super::super::renderer::block(e, vm, &a[j])?.1))
                };
                let casting = a[j + 1].as_i32()?;
                let receive = bool_arg(&a[j + 2])?;
                let layer = a[j + 3].as_i32()?;
                let camera = id_of(e, &a[j + 4])?;
                let mut draws = Vec::with_capacity(count);
                for (i, v) in matrices.iter().take(count).enumerate() {
                    let matrix = e.layouts.mat4(vm, v)?;
                    let instance = Some(Instance {
                        receive,
                        casting,
                        block: per_instance(&block, i),
                    });
                    draws.push(DrawCall {
                        shadow_prototype: None,
                        instance,
                        mesh,
                        submesh,
                        matrix,
                        material,
                        layer,
                        camera,
                    });
                }
                e.gfx()?.draw_queue.extend(draws);
                Ok(None)
            },
        );
    }
}

#[test]
fn vector_stream_selects_each_row() {
    let mut m = MaterialData::default();
    let kind = LegacyBlockArrayKind::Vector;
    let v = m.legacy_block_arrays.entry("_Color".into()).or_default();
    v.projected = Some(kind);
    v.values.insert(kind, vec![1., 0., 0., 1., 0., 1., 0., 1.]);
    let base = Some(Arc::new(m));
    assert_eq!(
        per_instance(&base, 0).unwrap().colors["_Color"],
        Vec4::new(1., 0., 0., 1.)
    );
    assert_eq!(
        per_instance(&base, 1).unwrap().colors["_Color"],
        Vec4::new(0., 1., 0., 1.)
    );
}
