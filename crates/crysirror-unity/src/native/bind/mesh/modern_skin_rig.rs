// SPDX-License-Identifier: MPL-2.0
//! Original recent standalone Mono skin input. These spans contain records,
//! not byte lengths. Only owned contiguous guest storage is admitted.
use super::{CLASS_MESH, skin_channels::mesh_skin, update};
use crate::native::{
    R, Shared,
    bind::{extras::get_field, managed_utf16::typed_referenced_value, props::mono6},
    host,
};
use crysirror_dotnet::clr::{Runtime, TypeHandle, Value, metadata::TypeSig, runtime::MethodKey};
use std::sync::Arc;

const MESH: &str = "UnityEngine.Mesh";
const CORE: &str = "UnityEngine.CoreModule";
const SPAN: &str = "UnityEngine.Bindings.ManagedSpanWrapper";
const COUNT: &str = "get_bindposeCount_Injected";
const HAS_WEIGHTS: &str = "HasBoneWeights_Injected";
const MATRICES: &str = "set_bindposes_Injected";
const WEIGHTS: &str = "SetBoneWeightsImpl_Injected";

fn decode_span<T, const WIDTH: usize>(
    vm: &mut Runtime,
    arg: &Value,
    ty: &TypeHandle,
    accept_count: impl Fn(usize) -> bool,
    decode: impl Fn([u8; WIDTH]) -> R<T>,
) -> R<Vec<T>> {
    let span = typed_referenced_value(vm, arg, ty)?;
    let raw = usize::try_from(get_field(vm, &span, "begin")?.as_native_int()?)
        .map_err(|_| host("negative native skin span address"))?;
    let n = usize::try_from(get_field(vm, &span, "length")?.as_i32()?)
        .map_err(|_| host("negative skin span record count"))?;
    decode_rows(vm, raw, n, accept_count, decode)
}

fn decode_rows<T, const WIDTH: usize>(
    vm: &mut Runtime,
    raw: usize,
    n: usize,
    accept_count: impl Fn(usize) -> bool,
    decode: impl Fn([u8; WIDTH]) -> R<T>,
) -> R<Vec<T>> {
    if n > crate::MAX_OBJECTS || !accept_count(n) {
        return Err(host("unexpected Mesh skin record count"));
    }
    if n == 0 {
        return Ok(Vec::new());
    }
    let bytes = n
        .checked_mul(WIDTH)
        .ok_or_else(|| host("Mesh skin span size overflow"))?;
    vm.check_owned_guest_range(raw, bytes)?;
    let mut out = Vec::with_capacity(n);
    let per = 4096 / WIDTH;
    for start in (0..n).step_by(per) {
        let ptr = raw
            .checked_add(start * WIDTH)
            .ok_or_else(|| host("Mesh skin span offset overflow"))?;
        let buf = vm.read_native(ptr, (n - start).min(per) * WIDTH)?;
        for row in buf.chunks_exact(WIDTH) {
            out.push(decode(
                row.try_into().map_err(|_| host("Mesh skin row size"))?,
            )?);
        }
    }
    Ok(out)
}

fn f32_word(data: &[u8], index: usize) -> f32 {
    let offset = index * 4;
    f32::from_le_bytes([
        data[offset],
        data[offset + 1],
        data[offset + 2],
        data[offset + 3],
    ])
}

fn matrix_row(row: [u8; 64]) -> R<[f32; 16]> {
    let matrix: [f32; 16] = std::array::from_fn(|index| f32_word(&row, index));
    if !matrix.iter().all(|f| f.is_finite()) {
        return Err(host("nonfinite Mesh inverse bind matrix"));
    }
    Ok(matrix)
}

pub(super) fn install(vm: &mut Runtime, e: &Shared) {
    let Some((asm, _)) = vm
        .assemblies()
        .find(|(_, a)| a.name == CORE && mono6::verified_linux_core(e, a.module_version_id))
    else {
        return;
    };
    let Ok(owner) = vm.find_type(asm, MESH) else {
        return;
    };
    // SetBindposes(NativeArray<Matrix4x4>) checks IsCreated and Length
    // in CIL and passes a borrowed buffer, not a ManagedSpanWrapper.
    const NATIVE: &str = "SetBindposesFromScript_NativeArray_Injected";
    if vm
        .find_method(asm, MESH, NATIVE, 3)
        .and_then(|h| vm.assembly(asm)?.method(h.token))
        .is_ok_and(|m| {
            mono6::matches_call(m, &[TypeSig::I, TypeSig::I, TypeSig::I4], &TypeSig::Void)
        })
        && !vm.has_any_binding(MESH, NATIVE, 3, true)
    {
        let (e, owner) = (e.clone(), owner.clone());
        vm.bind(
            MethodKey::new(
                MESH,
                NATIVE,
                &["System.IntPtr", "System.IntPtr", "System.Int32"],
                true,
            ),
            move |vm, a| {
                let [receiver, ptr, len] = a else {
                    return Err(host("unexpected native pose arity"));
                };
                let mesh = mono6::asset_receiver(&e, vm, &owner, CLASS_MESH, receiver)?;
                let id = e.world()?.id(&mesh)?;
                let layout = e.layouts.get(vm, "UnityEngine.Matrix4x4")?;
                if vm.unmanaged_size(&layout.ty)? != Some(64) {
                    return Err(host("Matrix4x4 skin input layout"));
                }
                let raw = usize::try_from(ptr.as_native_int()?)
                    .map_err(|_| host("negative native pose address"))?;
                let n = usize::try_from(len.as_i32()?)
                    .map_err(|_| host("negative native pose count"))?;
                let poses = decode_rows(vm, raw, n, |n| n > 0, matrix_row)?;
                update(&e, id, |m| {
                    Arc::make_mut(m.skin.get_or_insert_with(Arc::default)).bind_poses = poses
                })?;
                Ok(None)
            },
        );
    }
    for (query, count) in [(COUNT, true), (HAS_WEIGHTS, false)] {
        let ret = if count { TypeSig::I4 } else { TypeSig::Bool };
        if !vm
            .find_method(asm, MESH, query, 1)
            .and_then(|h| vm.assembly(asm)?.method(h.token))
            .is_ok_and(|def| mono6::matches_call(def, &[TypeSig::I], &ret))
            || vm.has_any_binding(MESH, query, 1, true)
        {
            continue;
        }
        let (e, owner) = (e.clone(), owner.clone());
        vm.bind(
            MethodKey::new(MESH, query, &["System.IntPtr"], true),
            move |vm, args| {
                let [raw] = args else {
                    return Err(host("unexpected skin query arity"));
                };
                let mesh = mono6::asset_receiver(&e, vm, &owner, CLASS_MESH, raw)?;
                let id = e.world()?.id(&mesh)?;
                let (_, skin) = mesh_skin(&e, id)?;
                let value = skin.as_ref().map_or(0, |s| {
                    if count {
                        s.bind_poses.len() as i32
                    } else {
                        i32::from(!s.weights.is_empty())
                    }
                });
                Ok(Some(Value::I32(value)))
            },
        );
    }
    for (setter, is_pose) in [(MATRICES, true), (WEIGHTS, false)] {
        let Ok(method) = vm
            .find_method(asm, MESH, setter, 2)
            .and_then(|h| vm.assembly(asm)?.method(h.token))
        else {
            continue;
        };
        let [TypeSig::I, span_sig @ TypeSig::ByRef(span)] = method.signature.params.as_slice()
        else {
            continue;
        };
        if !mono6::matches_call(method, &[TypeSig::I, span_sig.clone()], &TypeSig::Void)
            || vm.has_any_binding(MESH, setter, 2, true)
        {
            continue;
        }
        let span = span.as_ref().clone();
        let Ok(span_ty) = vm.signature_type(asm, &span, &[], &[]) else {
            continue;
        };
        if vm.type_name(&span_ty).ok().as_deref() != Some(SPAN) {
            continue;
        }
        let (e, owner) = (e.clone(), owner.clone());
        vm.bind(
            MethodKey::new(
                MESH,
                setter,
                &["System.IntPtr", "UnityEngine.Bindings.ManagedSpanWrapper&"],
                true,
            ),
            move |vm, a| {
                let [raw, span] = a else {
                    return Err(host("unexpected skin setter arity"));
                };
                let mesh = mono6::asset_receiver(&e, vm, &owner, CLASS_MESH, raw)?;
                let id = e.world()?.id(&mesh)?;
                let (vertices, _) = mesh_skin(&e, id)?;
                if is_pose {
                    let layout = e.layouts.get(vm, "UnityEngine.Matrix4x4")?;
                    if vm.unmanaged_size(&layout.ty)? != Some(64) {
                        return Err(host("Matrix4x4 skin input layout"));
                    }
                    let poses = decode_span(vm, span, &span_ty, |_| true, matrix_row)?;
                    update(&e, id, |m| {
                        Arc::make_mut(m.skin.get_or_insert_with(Arc::default)).bind_poses = poses
                    })?;
                } else {
                    let layout = e.layouts.get(vm, "UnityEngine.BoneWeight")?;
                    if vm.unmanaged_size(&layout.ty)? != Some(32) {
                        return Err(host("BoneWeight skin input layout"));
                    }
                    let rows = decode_span(
                        vm,
                        span,
                        &span_ty,
                        |n| n == 0 || n == vertices,
                        |row: [u8; 32]| {
                            let weights: [f32; 4] =
                                std::array::from_fn(|index| f32_word(&row, index));
                            if !weights.iter().all(|w| (0.0..=1.0).contains(w)) {
                                return Err(host("nonfinite or out-of-range four-bone weight"));
                            }
                            let mut bones = [0u16; 4];
                            for (i, v) in bones.iter_mut().enumerate() {
                                let a = (i + 4) * 4;
                                let ix = i32::from_le_bytes([
                                    row[a],
                                    row[a + 1],
                                    row[a + 2],
                                    row[a + 3],
                                ]);
                                *v = u16::try_from(ix)
                                    .map_err(|_| host("skin bone index out of host range"))?;
                            }
                            Ok((weights, bones))
                        },
                    )?;
                    let (weights, joints) = rows.into_iter().unzip();
                    update(&e, id, |m| {
                        let skin = Arc::make_mut(m.skin.get_or_insert_with(Arc::default));
                        skin.weight_layout = None;
                        skin.packed_weights = Default::default();
                        skin.weights = weights;
                        skin.joints = joints;
                    })?;
                }
                Ok(None)
            },
        );
    }
}
