// SPDX-License-Identifier: MPL-2.0
//! Bulk publication from exact original typed SubMeshDescriptor storage.
use super::{CLASS_MESH, buffers, managed_buffer, mesh};
use crate::native::{
    Engine, R, Shared,
    bind::{collections, extras::get_field, managed_utf16, props::mono6},
    host,
};
use crysirror_dotnet::clr::{Runtime, TypeHandle, Value, metadata::TypeSig, runtime::MethodKey};

const MESH: &str = "UnityEngine.Mesh";
const DESC: &str = "UnityEngine.Rendering.SubMeshDescriptor";
const FLAGS: &str = "UnityEngine.Rendering.MeshUpdateFlags";
const TOTAL: &str = "GetTotalIndexCount_Injected";
const LODS: &str = "GetLodCount_Injected";
const ARRAY: &str = "SetAllSubMeshesAtOnceFromArray_Injected";
const TRACKED: &str = "SetAllSubMeshesAtOnceFromNativeArray_Injected";
const ROW: usize = 48;

pub(super) fn core(vm: &Runtime, e: &Shared) -> Option<usize> {
    vm.assemblies()
        .find(|(_, a)| {
            a.name == "UnityEngine.CoreModule" && mono6::verified_linux_core(e, a.module_version_id)
        })
        .map(|(asm, _)| asm)
}

pub(super) fn original_constructor_has_base_lod(vm: &Runtime, e: &Engine, ty: &TypeHandle) -> bool {
    // Restricted to the verified modern constructor owner with this
    // original LOD native leaf, never a deserialized or copied-in layout.
    vm.assembly(ty.assembly).is_ok_and(|a| {
        a.name == "UnityEngine.CoreModule" && mono6::verified_linux_core(e, a.module_version_id)
    }) && vm.find_type(ty.assembly, MESH).ok().as_ref() == Some(ty)
        && vm
            .find_method(ty.assembly, MESH, LODS, 1)
            .and_then(|m| vm.assembly(ty.assembly)?.method(m.token))
            .is_ok_and(|m| mono6::matches_call(m, &[TypeSig::I], &TypeSig::I4))
}

pub(super) fn install(vm: &mut Runtime, e: &Shared) {
    let Some(asm) = core(vm, e) else {
        return;
    };
    let (Ok(owner), Ok(total)) = (vm.find_type(asm, MESH), vm.find_method(asm, MESH, TOTAL, 1))
    else {
        return;
    };
    if vm
        .assembly(asm)
        .and_then(|a| a.method(total.token))
        .is_ok_and(|m| mono6::matches_call(m, &[TypeSig::I], &TypeSig::U4))
        && !vm.has_any_binding(MESH, TOTAL, 1, true)
    {
        let engine = e.clone();
        let owner = owner.clone();
        vm.bind(
            MethodKey::new(MESH, TOTAL, &["System.IntPtr"], true),
            move |vm, args| {
                let [receiver] = args else {
                    return Err(host("unexpected Mesh count arguments"));
                };
                let object = mono6::asset_receiver(&engine, vm, &owner, CLASS_MESH, receiver)?;
                let id = engine.world()?.id(&object)?;
                // Stock divides the full physical index byte extent by format
                // width, not the total of the exposed submesh index counts.
                let count = buffers::explicit_index_capacity(&engine, id)?
                    .ok_or_else(|| host("not an explicitly staged Mesh index buffer"))?;
                let count =
                    u32::try_from(count).map_err(|_| host("Mesh index capacity overflow"))?;
                Ok(Some(Value::I32(count as i32)))
            },
        );
    }
    if vm
        .find_method(asm, MESH, LODS, 1)
        .and_then(|m| vm.assembly(asm)?.method(m.token))
        .is_ok_and(|m| mono6::matches_call(m, &[TypeSig::I], &TypeSig::I4))
        && !vm.has_any_binding(MESH, LODS, 1, true)
    {
        let engine = e.clone();
        vm.bind(
            MethodKey::new(MESH, LODS, &["System.IntPtr"], true),
            move |vm, args| {
                let [raw] = args else {
                    return Err(host("unexpected Mesh LOD query"));
                };
                let object = mono6::asset_receiver(&engine, vm, &owner, CLASS_MESH, raw)?;
                let id = engine.world()?.id(&object)?;
                if buffers::explicit_index_capacity(&engine, id)?.is_none()
                    && !mesh(&engine, id)?.verified_procedural_lod
                {
                    return Err(host(
                        "Mesh LOD data has no verified constructor or index staging",
                    ));
                }
                Ok(Some(Value::I32(mesh(&engine, id)?.lod_count() as i32)))
            },
        );
    }
    bind_publication(vm, e, asm, ARRAY);
}

pub(super) fn install_tracked(vm: &mut Runtime, e: &Shared) {
    if let Some(asm) = core(vm, e) {
        bind_publication(vm, e, asm, TRACKED);
    }
}

/// The exact original layout has a Vector3-pair Bounds followed by the
/// topology and five Int32 fields. This 48-byte wire encoding is separate
/// from the native engine-internal submesh records, which may be wider.
fn descriptor_shape(vm: &Runtime, asm: usize) -> bool {
    let (Ok(desc), Ok(bounds), Ok(topology), Ok(vec3)) = (
        vm.find_type(asm, DESC),
        vm.find_type(asm, "UnityEngine.Bounds"),
        vm.find_type(asm, "UnityEngine.MeshTopology"),
        vm.find_type(asm, "UnityEngine.Vector3"),
    ) else {
        return false;
    };
    let Ok(module) = vm.assembly(asm) else {
        return false;
    };
    let Ok(def) = module.type_def(desc.token) else {
        return false;
    };
    let fields = |ty: &TypeHandle| -> Vec<_> {
        module
            .type_def(ty.token)
            .into_iter()
            .flat_map(|d| d.fields.iter())
            .filter_map(|t| module.field(*t).ok())
            .filter(|f| f.flags & 0x10 == 0)
            .collect()
    };
    let fs = fields(&desc);
    let names = [
        "bounds",
        "topology",
        "indexStart",
        "indexCount",
        "baseVertex",
        "firstVertex",
        "vertexCount",
    ];
    let tys = [
        TypeSig::ValueType(bounds.token),
        TypeSig::ValueType(topology.token),
        TypeSig::I4,
        TypeSig::I4,
        TypeSig::I4,
        TypeSig::I4,
        TypeSig::I4,
    ];
    let xyz = TypeSig::ValueType(vec3.token);
    let b = fields(&bounds);
    let v = fields(&vec3);
    def.flags & 0x18 == 8
        && b.len() == 2
        && b.iter().all(|f| f.ty == xyz)
        && v.len() == 3
        && v.iter().all(|f| f.ty == TypeSig::R4)
        && fs.len() == names.len()
        && fs
            .iter()
            .zip(names.into_iter().zip(tys))
            .all(|(field, (name, t))| {
                field.ty == t
                    && (field.name == name || field.name == format!("<{name}>k__BackingField"))
            })
}

enum Source {
    Span(TypeHandle),
    Tracked,
}

fn bind_publication(vm: &mut Runtime, e: &Shared, asm: usize, name: &'static str) {
    if !descriptor_shape(vm, asm) {
        return;
    }
    let (Ok(owner), Ok(flags), Ok(handle)) = (
        vm.find_type(asm, MESH),
        vm.find_type(asm, FLAGS),
        vm.find_method(asm, MESH, name, 5),
    ) else {
        return;
    };
    let Ok(def) = vm
        .assembly(asm)
        .and_then(|a| a.method(handle.token))
        .cloned()
    else {
        return;
    };
    let input = def.signature.params[1].clone();
    let (route, name_of_source) = match &input {
        TypeSig::I if name == TRACKED => (Source::Tracked, "System.IntPtr"),
        TypeSig::ByRef(_) if name == ARRAY => {
            let Some((_, span)) = managed_utf16::parameter(vm, asm, &input) else {
                return;
            };
            if !managed_buffer::declared_vertex_span_module(vm, e, asm, &span) {
                return;
            }
            (
                Source::Span(span),
                "UnityEngine.Bindings.ManagedSpanWrapper&",
            )
        }
        _ => return,
    };
    let params = [
        TypeSig::I,
        input,
        TypeSig::I4,
        TypeSig::I4,
        TypeSig::ValueType(flags.token),
    ];
    if !mono6::matches_call(&def, &params, &TypeSig::Void)
        || vm.has_any_binding(MESH, name, 5, true)
    {
        return;
    }
    let e = e.clone();
    vm.bind(
        MethodKey::new(
            MESH,
            name,
            &[
                "System.IntPtr",
                name_of_source,
                "System.Int32",
                "System.Int32",
                FLAGS,
            ],
            true,
        ),
        move |vm, args| -> R<Option<Value>> {
            let [
                receiver,
                input,
                Value::I32(start),
                Value::I32(count),
                Value::I32(0),
            ] = args
            else {
                return Err(host("unverified Mesh bulk submesh arguments or flags"));
            };
            let convert =
                |n: i32| usize::try_from(n).map_err(|_| host("negative submesh descriptor extent"));
            let (start, count) = (convert(*start)?, convert(*count)?);
            if start.checked_add(count).is_none_or(|end| end > 65_536)
                || vm
                    .resource_limits()
                    .max_native_allocation_bytes
                    .is_some_and(|limit| count * ROW > limit)
            {
                return Err(host("invalid Mesh bulk submesh descriptor range"));
            }
            let object = mono6::asset_receiver(&e, vm, &owner, CLASS_MESH, receiver)?;
            let id = e.world()?.id(&object)?;
            let rows = match &route {
                Source::Span(ty) => {
                    let view = managed_utf16::typed_referenced_value(vm, input, ty)?;
                    // Real CIL uses Span<SubMeshDescriptor>.Length, unlike
                    // SetIndexBufferData's Span<byte>.Length.
                    let length = convert(get_field(vm, &view, "length")?.as_i32()?)?;
                    if length > 65_536 || start.checked_add(count).is_none_or(|end| end > length) {
                        return Err(host("bulk descriptors exceed the caller span"));
                    }
                    if count == 0 {
                        Vec::new()
                    } else {
                        let base = get_field(vm, &view, "begin")?.as_native_int()? as usize;
                        vm.check_owned_guest_range(base, length * ROW)?;
                        let at = base
                            .checked_add(start * ROW)
                            .ok_or_else(|| host("bulk descriptor offset overflow"))?;
                        vm.read_native(at, count * ROW)?
                            .chunks_exact(ROW)
                            .map(|row| row.try_into().expect("typed submesh row"))
                            .collect()
                    }
                }
                Source::Tracked if count == 0 => {
                    // Zero descriptors construct an empty table; no pointer
                    // is dereferenced in this branch.
                    Vec::<[u8; ROW]>::new()
                }
                Source::Tracked => {
                    collections::read_mesh_source(&e, vm, input, start * ROW, count * ROW)?
                        .chunks_exact(ROW)
                        .map(|row| row.try_into().expect("typed submesh row"))
                        .collect()
                }
            };
            buffers::replace_staged_submeshes(&e, id, &rows)?;
            Ok(None)
        },
    );
}

#[cfg(test)]
#[path = "modern_submesh_buffer_tests.rs"]
mod tests;
