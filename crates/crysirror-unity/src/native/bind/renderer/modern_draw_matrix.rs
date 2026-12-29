// SPDX-License-Identifier: MPL-2.0
//! Renderer presentation matrices for the verified modern Linux Mono builds.
//! Static batch geometry is in its live batch root's coordinate system.
use super::{Engine, Fields, R, Shared, host, modern_mono, props};
use crate::native::bind::props::mono6::{matches_call, valid_reference, verified_linux_core};
use crysirror_dotnet::clr::{Runtime, Value, metadata::TypeSig, runtime::MethodKey};
use glam::Mat4;

const OWNER: &str = "UnityEngine.Renderer";
const MAT: &str = "UnityEngine.Matrix4x4";
const GET_BATCH: &str = "get_isPartOfStaticBatch_Injected";
const GET_INVERSE: &str = "get_worldToLocalMatrix_Injected";
const GET_WORLD: &str = "get_localToWorldMatrix_Injected";

fn first_token(e: &Engine) -> Option<u32> {
    match e.unity_version.as_str() {
        "2023.2.22f1" => Some(0x0600_0ff8),
        "6000.0.85f2" => Some(0x0600_10d6),
        "6000.7.0f1" => Some(0x0600_1174),
        _ => None,
    }
}

fn matches_profile(e: &Engine, vm: &Runtime) -> bool {
    first_token(e).is_some()
        && vm.assemblies().any(|(_, a)| {
            a.name == "UnityEngine.CoreModule" && verified_linux_core(e, a.module_version_id)
        })
}

/// The range already used by the static presentation path. The native
/// Renderer selects its batch transform only when subMeshCount is nonzero.
/// Through 5.4 the renderer lists one combined submesh per material
/// instead; the batcher numbers those consecutively.
pub(crate) fn static_batch_range(f: &Fields) -> Option<(usize, usize)> {
    let Some(info) = f.fields("m_StaticBatchInfo") else {
        let subsets = f.array("m_SubsetIndices")?;
        let index = |v: &crate::managed::Value| match v {
            crate::managed::Value::Int(v) => usize::try_from(*v).ok(),
            _ => None,
        };
        let first = index(subsets.first()?)?;
        return subsets.iter().enumerate().all(|(i, v)| index(v) == Some(first + i)).then_some((first, subsets.len()));
    };
    let count = usize::try_from(info.int("subMeshCount")?).ok()?;
    (count > 0).then_some((usize::try_from(info.int("firstSubMesh")?).ok()?, count))
}

/// Object matrix before optional skin deformation. Both the real statically
/// batched draw/culling path and the exact Renderer CIL readout use this.
pub(crate) fn draw_matrix(
    e: &Engine,
    vm: &mut Runtime,
    renderer: i32,
    fields: &Fields,
    file: Option<usize>,
    batched: bool,
) -> R<Mat4> {
    if !batched {
        let w = e.world()?;
        return w.world_matrix(w.transform_of(w.owner(renderer)?)?);
    }
    let Some(ptr) = fields.pptr("m_StaticBatchRoot").filter(|p| !p.is_null()) else {
        return Ok(Mat4::IDENTITY);
    };
    if ptr.file_id == props::INSTANCE_FILE {
        // This is an incarnation-local guest ID, never a machine pointer.
        let id = i32::try_from(ptr.path_id).map_err(|_| host("invalid static batch Transform"))?;
        let w = e.world()?;
        if !w.objects.contains_key(&id) {
            return Ok(Mat4::IDENTITY);
        }
        return w.world_matrix(id);
    }
    let root = props::resolve_pointer(e, vm, file, Some(ptr))?;
    let w = e.world()?;
    match w.try_id(&root) {
        Some(id) => w.world_matrix(id),
        None => Ok(Mat4::IDENTITY),
    }
}

pub(super) fn install(vm: &mut Runtime, e: &Shared) {
    let Some(first) = first_token(e) else { return };
    let Some((asm, _)) = vm.assemblies().find(|(_, a)| {
        a.name == "UnityEngine.CoreModule" && verified_linux_core(e, a.module_version_id)
    }) else {
        return;
    };
    let (Ok(renderer), Ok(matrix)) = (vm.find_type(asm, OWNER), vm.find_type(asm, MAT)) else {
        return;
    };
    if vm
        .find_method(asm, OWNER, GET_BATCH, 1)
        .and_then(|h| vm.assembly(asm)?.method(h.token))
        .is_ok_and(|d| {
            d.owner == renderer.token
                && d.token == first - 1
                && matches_call(d, &[TypeSig::I], &TypeSig::Bool)
        })
        && !vm.has_any_binding(OWNER, GET_BATCH, 1, true)
    {
        let (engine, renderer) = (e.clone(), renderer.clone());
        vm.bind(
            MethodKey::new(OWNER, GET_BATCH, &["System.IntPtr"], true),
            move |vm, values| {
                let [raw] = values else {
                    return Err(host("unexpected Renderer static batch ABI"));
                };
                let id = modern_mono::receiver(&engine, vm, &renderer, raw)?;
                let has_batch =
                    props::with_fields(&engine, id, |f, _| static_batch_range(f).is_some())?;
                Ok(crate::native::math::boolean(has_batch))
            },
        );
    }
    let sig = [
        TypeSig::I,
        TypeSig::ByRef(Box::new(TypeSig::ValueType(matrix.token))),
    ];
    for (index, name) in [GET_INVERSE, GET_WORLD].into_iter().enumerate() {
        if !vm
            .find_method(asm, OWNER, name, 2)
            .and_then(|h| vm.assembly(asm)?.method(h.token))
            .is_ok_and(|d| {
                d.owner == renderer.token
                    && d.token == first + index as u32
                    && matches_call(d, &sig, &TypeSig::Void)
            })
            || vm.has_any_binding(OWNER, name, 2, true)
        {
            continue;
        }
        let (engine, renderer, matrix) = (e.clone(), renderer.clone(), matrix.clone());
        vm.bind(
            MethodKey::new(
                OWNER,
                name,
                &["System.IntPtr", "UnityEngine.Matrix4x4&"],
                true,
            ),
            move |vm, values| {
                let [raw, out] = values else {
                    return Err(host("unexpected Renderer matrix ABI"));
                };
                let id = modern_mono::receiver(&engine, vm, &renderer, raw)?;
                if !valid_reference(vm, out, Some(&matrix))? {
                    return Err(host("Renderer matrix requires a typed output"));
                }
                let (fields, file) = props::component_fields(&engine, id)?;
                let batched = static_batch_range(&fields).is_some();
                let m = draw_matrix(&engine, vm, id, &fields, file, batched)?;
                let projected = if index == 0 { m.inverse() } else { m };
                if !projected.is_finite() {
                    return Err(host("Renderer matrix is not finite or invertible"));
                }
                engine.layouts.put_mat4(vm, out, projected)?;
                Ok(None)
            },
        );
    }
}

#[cfg(test)]
#[path = "modern_draw_matrix_tests.rs"]
mod tests;
