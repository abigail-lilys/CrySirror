// SPDX-License-Identifier: MPL-2.0
//! GeometryUtility uses the script-facing Unity projection (-w <= z <= w).
use super::*;
use glam::{Mat4, Vec4};

// AI 2018.2 UnityPlayer RVA 0x2fa440 normalizes each row combination even
// when the normal length is zero; the managed caller sees the IEEE result.
fn extract(matrix: Mat4) -> [Vec4; 6] {
    let w = matrix.row(3);
    let [x, y, z] = [matrix.row(0), matrix.row(1), matrix.row(2)];
    [w + x, w - x, w + y, w - y, w + z, w - z].map(|plane| plane * plane.truncate().length_recip())
}

fn length(vm: &Runtime, array: &Value) -> R<usize> {
    match vm.heap.get(array.as_object()?)? {
        ObjectData::Array { elements, .. } => Ok(elements.len()),
        _ => Err(host("GeometryUtility expects an array")),
    }
}

fn at(vm: &Runtime, array: &Value, index: usize) -> R<Value> {
    vm.read_byref(&ManagedByRef::ArrayElement {
        array: array.as_object()?,
        index,
    })
}

pub(super) fn install(vm: &mut Runtime, e: &Shared) {
    const TY: &str = "UnityEngine.GeometryUtility";
    on(
        vm,
        e,
        TY,
        &["Internal_ExtractPlanes_Injected"],
        2,
        true,
        |e, vm, a| {
            if length(vm, &a[0])? != 6 {
                return Err(host("six frustum planes required"));
            }
            let matrix = e.layouts.mat4(vm, &a[1])?;
            let array = a[0].as_object()?;
            for (index, plane) in extract(matrix).into_iter().enumerate() {
                let normal = e.layouts.new_vec3(vm, plane.truncate())?;
                let p = named(
                    e,
                    vm,
                    "UnityEngine.Plane",
                    &[("m_Normal", normal), ("m_Distance", Value::F32(plane.w))],
                )?;
                vm.write_byref(&ManagedByRef::ArrayElement { array, index }, p)?;
            }
            Ok(None)
        },
    );
    on(
        vm,
        e,
        TY,
        &["TestPlanesAABB_Injected"],
        2,
        true,
        |e, vm, a| {
            let c = member(vm, &a[1], "m_Center")?;
            let h = member(vm, &a[1], "m_Extents")?;
            let center = e.layouts.vec3(vm, &c)?;
            let extents = e.layouts.vec3(vm, &h)?;
            for index in 0..length(vm, &a[0])? {
                let plane = at(vm, &a[0], index)?;
                let normal = member(vm, &plane, "m_Normal")?;
                let n = e.layouts.vec3(vm, &normal)?;
                let d = f32_arg(&member(vm, &plane, "m_Distance")?)?;
                if (n.dot(center) + d) + n.abs().dot(extents) < 0.0 {
                    return Ok(boolean(false));
                }
            }
            Ok(boolean(true))
        },
    );
    on(
        vm,
        e,
        TY,
        &["Internal_CalculateBounds_Injected", "INTERNAL_CALL_CalculateBounds"],
        3,
        true,
        |e, vm, a| {
            let matrix = e.layouts.mat4(vm, &a[1])?;
            let count = length(vm, &a[0])?;
            let mut min = Vec3::splat(f32::INFINITY);
            let mut max = Vec3::splat(f32::NEG_INFINITY);
            for index in 0..count {
                let p = at(vm, &a[0], index)?;
                let world = matrix.transform_point3(e.layouts.vec3(vm, &p)?);
                min = min.min(world);
                max = max.max(world);
            }
            // Empty input takes the native sentinel at RVA 0x3a83a5.
            let (center, extent) = if count == 0 {
                (Vec3::ZERO, Vec3::splat(f32::INFINITY))
            } else {
                ((max + min) * 0.5, (max - min) * 0.5)
            };
            let center = e.layouts.new_vec3(vm, center)?;
            let extent = e.layouts.new_vec3(vm, extent)?;
            let bounds = named(
                e,
                vm,
                "UnityEngine.Bounds",
                &[("m_Center", center), ("m_Extents", extent)],
            )?;
            put(vm, &a[2], bounds)?;
            Ok(None)
        },
    );
}
