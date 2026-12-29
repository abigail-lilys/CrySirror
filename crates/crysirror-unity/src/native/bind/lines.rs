// SPDX-License-Identifier: MPL-2.0
//! LineRenderer, TrailRenderer and SpriteRenderer serialized state:
//! line positions (`m_Positions`), the colour gradient and width curve of
//! the line parameters (`m_Parameters.colorGradient` / `.widthCurve`) and
//! the sprite reference; LineUtility simplification.
//!
//! Simplification is Ramer–Douglas–Peucker (the algorithm Unity documents):
//! keep both end points, recursively keep the point farthest from the
//! chord while that distance exceeds the tolerance.
use super::values::{GradientData, NativeValue};
use super::{on, props};
use crate::managed::{self, Fields};
use crate::native::{Engine, R, Shared, host};
use crysirror_dotnet::clr::{Runtime, Value};
use glam::Vec3;

pub(super) mod bake;
mod modern_mono;
mod ribbon_mono;
pub(super) const CLASS_LINE_RENDERER: i32 = 120;
const LR: &str = "UnityEngine.LineRenderer";
const TR: &str = "UnityEngine.TrailRenderer";
const SR: &str = "UnityEngine.SpriteRenderer";

pub(super) fn positions(e: &Engine, id: i32) -> R<Vec<Vec3>> {
    let (f, _) = props::component_fields(e, id)?;
    Ok(match props::field(&f, "m_Positions") {
        Some(managed::Value::Array(items)) => items.iter().filter_map(|p| props::floats(Some(p), 3)).filter(|p| p.len() >= 3).map(|p| Vec3::new(p[0], p[1], p[2])).collect(),
        _ => Vec::new(),
    })
}

pub(super) fn store_positions(e: &Engine, id: i32, p: &[Vec3]) -> R<()> {
    let items = p.iter().map(|v| managed::Value::Floats(v.to_array().to_vec())).collect();
    props::update_fields(e, id, |f| props::set_field(f, "m_Positions", managed::Value::Array(items)))
}

/// Serialized `Gradient` (key0..7, ctime/atime in 1/65535, key counts).
pub(crate) fn gradient_fields(g: &GradientData) -> Fields {
    let mut out = Vec::new();
    for i in 0..8 {
        let rgb = g.colors.get(i).map_or([1.0; 3], |c| c.0);
        let a = g.alphas.get(i).map_or(1.0, |a| a.0);
        out.push((format!("key{i}"), managed::Value::Floats(vec![rgb[0], rgb[1], rgb[2], a])));
    }
    for i in 0..8 {
        out.push((format!("ctime{i}"), managed::Value::Int(g.colors.get(i).map_or(0, |c| (c.1.clamp(0.0, 1.0) * 65535.0).round() as i64))));
    }
    for i in 0..8 {
        out.push((format!("atime{i}"), managed::Value::Int(g.alphas.get(i).map_or(0, |a| (a.1.clamp(0.0, 1.0) * 65535.0).round() as i64))));
    }
    out.push(("m_Mode".into(), managed::Value::Int(i64::from(g.mode))));
    out.push(("m_NumColorKeys".into(), managed::Value::Int(g.colors.len() as i64)));
    out.push(("m_NumAlphaKeys".into(), managed::Value::Int(g.alphas.len() as i64)));
    Fields(out)
}

/// Indices kept by Ramer–Douglas–Peucker with `tolerance`.
pub(crate) fn rdp_keep(points: &[Vec3], tolerance: f32) -> Vec<usize> {
    fn segment_distance(p: Vec3, a: Vec3, b: Vec3) -> f32 {
        let ab = b - a;
        let len = ab.length_squared();
        if len <= f32::EPSILON {
            return p.distance(a);
        }
        let t = ((p - a).dot(ab) / len).clamp(0.0, 1.0);
        p.distance(a + ab * t)
    }
    if points.len() < 3 {
        return (0..points.len()).collect();
    }
    let mut keep = vec![false; points.len()];
    keep[0] = true;
    keep[points.len() - 1] = true;
    let mut stack = vec![(0usize, points.len() - 1)];
    while let Some((first, last)) = stack.pop() {
        if last <= first + 1 {
            continue;
        }
        let (mut index, mut far) = (first, 0.0f32);
        for i in first + 1..last {
            let d = segment_distance(points[i], points[first], points[last]);
            if d > far {
                far = d;
                index = i;
            }
        }
        if far > tolerance {
            keep[index] = true;
            stack.push((first, index));
            stack.push((index, last));
        }
    }
    keep.iter().enumerate().filter(|(_, k)| **k).map(|(i, _)| i).collect()
}

pub(crate) fn curve_object(e: &Engine, vm: &mut Runtime, id: i32, path: &str) -> R<Value> {
    let (f, _) = props::component_fields(e, id)?;
    let fields = match props::field(&f, path) { Some(managed::Value::Struct(s)) => s.clone(), _ => Fields::default() };
    super::values::native_object(e, vm, "UnityEngine.AnimationCurve", &fields)
}

pub(crate) fn store_curve(e: &Engine, vm: &mut Runtime, id: i32, path: &str, curve: &Value) -> R<()> {
    if curve.is_null() {
        return Ok(());
    }
    let Value::NativeInt(p) = vm.get_field(curve.as_object()?, "m_Ptr")? else { return Err(host("AnimationCurve without native pointer")) };
    let NativeValue::Curve(c) = e.native_get(p)? else { return Err(host("AnimationCurve native value")) };
    let fields = super::particles::curve_fields(&c);
    props::update_fields(e, id, |f| props::set_field(f, path, managed::Value::Struct(fields)))
}

pub(crate) fn install(vm: &mut Runtime, e: &Shared) {
    bake::install(vm,e);
    modern_mono::install(vm, e);
    ribbon_mono::install(vm, e);
    if e.since(5, 5) {
        for owner in [LR, TR] {
            ribbon_mono::fields::install_calls(vm, e, owner);
        }
    }
    fn me(e: &Engine, a: &[Value]) -> R<i32> { e.world()?.id(&a[0]) }
    // ---- LineUtility ----
    const LU: &str = "UnityEngine.LineUtility";
    for (name, two_d, indices) in [
        ("GeneratePointsToKeep3D", false, true), ("GeneratePointsToKeep2D", true, true),
        ("GenerateSimplifiedPoints3D", false, false), ("GenerateSimplifiedPoints2D", true, false),
    ] {
        on(vm, e, LU, &[name], 3, true, move |e, vm, a| {
            let items = vm.list_values(a[0].as_object()?)?;
            let points = items.iter().map(|v| if two_d { e.layouts.vec2(vm, v).map(|p| p.extend(0.0)) } else { e.layouts.vec3(vm, v) }).collect::<R<Vec<_>>>()?;
            let keep = rdp_keep(&points, crate::native::math::f32_arg(&a[1])?);
            let out = if indices {
                keep.iter().map(|&i| Value::I32(i as i32)).collect()
            } else {
                keep.iter().map(|&i| items[i].clone()).collect()
            };
            vm.list_assign(a[2].as_object()?, out)?;
            Ok(None)
        });
    }
    on(vm, e, LR, &["Simplify"], 1, false, |e, _, a| {
        let id = me(e, a)?;
        let all = positions(e, id)?;
        let keep = rdp_keep(&all, crate::native::math::f32_arg(&a[1])?);
        let kept: Vec<Vec3> = keep.iter().map(|&i| all[i]).collect();
        store_positions(e, id, &kept)?;
        Ok(None)
    });
    // Trail points: append and clear.
    on(vm, e, TR, &["AddPosition_Injected"], 1, false, |e, vm, a| {
        let id = me(e, a)?;
        let p = e.layouts.vec3(vm, &a[1])?;
        let mut all = positions(e, id)?;
        all.push(p);
        store_positions(e, id, &all)?;
        Ok(None)
    });
    on(vm, e, TR, &["AddPositions"], 1, false, |e, vm, a| {
        let id = me(e, a)?;
        let items = if a[1].is_null() { Vec::new() } else { vm.array_values(&a[1])? };
        let mut all = positions(e, id)?;
        for v in &items {
            all.push(e.layouts.vec3(vm, v)?);
        }
        store_positions(e, id, &all)?;
        Ok(None)
    });
    on(vm, e, TR, &["Clear"], 0, false, |e, _, a| { let id = me(e, a)?; store_positions(e, id, &[])?; Ok(None) });
    for ty in [LR, TR] {
        on(vm, e, ty, &["get_widthCurve", "GetWidthCurveCopy"], 0, false, |e, vm, a| curve_object(e, vm, me(e, a)?, "m_Parameters.widthCurve").map(Some));
        on(vm, e, ty, &["set_widthCurve", "SetWidthCurve"], 1, false, |e, vm, a| { let id = me(e, a)?; store_curve(e, vm, id, "m_Parameters.widthCurve", &a[1])?; Ok(None) });
    }
    // Through 5.4: two widths and two colors.
    on(vm, e, LR, &["INTERNAL_CALL_SetWidth"], 3, true, |e, _, a| {
        let id = me(e, a)?;
        let curve = bake::width_line(crate::native::math::f32_arg(&a[1])?, crate::native::math::f32_arg(&a[2])?);
        let fields = super::particles::curve_fields(&curve);
        props::update_fields(e, id, |f| props::set_field(f, "m_Parameters.widthCurve", managed::Value::Struct(fields)))?;
        Ok(None)
    });
    on(vm, e, LR, &["INTERNAL_CALL_SetColors"], 3, true, |e, vm, a| {
        let id = me(e, a)?;
        let (start, end) = (e.layouts.color(vm, &a[1])?, e.layouts.color(vm, &a[2])?);
        let fields = gradient_fields(&bake::color_line(&start, &end));
        props::update_fields(e, id, |f| props::set_field(f, "m_Parameters.colorGradient", managed::Value::Struct(fields)))?;
        Ok(None)
    });
    for ty in [LR, TR] {
        on(vm, e, ty, &["SetPosition_Injected"], 2, false, |e, vm, a| {
            let id = me(e, a)?;
            let index = a[1].as_i32()?;
            let p = e.layouts.vec3(vm, &a[2])?;
            let mut all = positions(e, id)?;
            let slot = usize::try_from(index).ok().filter(|&i| i < all.len()).ok_or_else(|| host(format!("LineRenderer.SetPosition index {index} out of bounds")))?;
            all[slot] = p;
            store_positions(e, id, &all)?;
            Ok(None)
        });
        on(vm, e, ty, &["GetPosition_Injected"], 2, false, |e, vm, a| {
            let id = me(e, a)?;
            let index = a[1].as_i32()?;
            let p = usize::try_from(index).ok().and_then(|i| positions(e, id).ok()?.get(i).copied()).unwrap_or(Vec3::ZERO);
            e.layouts.put_vec3(vm, &a[2], p)?;
            Ok(None)
        });
        on(vm, e, ty, &["SetPositions"], 1, false, |e, vm, a| {
            let id = me(e, a)?;
            let items = if a[1].is_null() { Vec::new() } else { vm.array_values(&a[1])? };
            let mut all = positions(e, id)?;
            for (i, v) in items.iter().enumerate().take(all.len()) {
                all[i] = e.layouts.vec3(vm, v)?;
            }
            store_positions(e, id, &all)?;
            Ok(None)
        });
        on(vm, e, ty, &["GetPositions"], 1, false, |e, vm, a| {
            let id = me(e, a)?;
            let all = positions(e, id)?;
            if a[1].is_null() {
                return Ok(Some(Value::I32(0)));
            }
            let mut values = Vec::with_capacity(all.len());
            for p in &all {
                values.push(e.layouts.new_vec3(vm, *p)?);
            }
            let target = a[1].as_object()?;
            let n = vm.array_values(&a[1])?.len().min(values.len());
            for (index, v) in values.into_iter().take(n).enumerate() {
                vm.write_byref(&crysirror_dotnet::clr::value::ManagedByRef::ArrayElement { array: target, index }, v)?;
            }
            Ok(Some(Value::I32(n as i32)))
        });
        on(vm, e, ty, &["get_positionCount", "get_numPositions"], 0, false, |e, _, a| Ok(Some(Value::I32(positions(e, me(e, a)?)?.len() as i32))));
        on(vm, e, ty, &["set_positionCount", "set_numPositions", "SetVertexCount"], 1, false, |e, _, a| {
            let id = me(e, a)?;
            let mut all = positions(e, id)?;
            all.resize(a[1].as_i32()?.max(0) as usize, Vec3::ZERO);
            store_positions(e, id, &all)?;
            Ok(None)
        });
        on(vm, e, ty, &["get_colorGradient", "GetColorGradientCopy"], 0, false, |e, vm, a| {
            let (f, _) = props::component_fields(e, me(e, a)?)?;
            let fields = match props::field(&f, "m_Parameters.colorGradient") { Some(managed::Value::Struct(s)) => s.clone(), _ => Fields::default() };
            super::values::native_object(e, vm, "UnityEngine.Gradient", &fields).map(Some)
        });
        on(vm, e, ty, &["set_colorGradient", "SetColorGradient"], 1, false, |e, vm, a| {
            let id = me(e, a)?;
            if a[1].is_null() {
                return Ok(None);
            }
            let Value::NativeInt(p) = vm.get_field(a[1].as_object()?, "m_Ptr")? else { return Err(host("Gradient without native pointer")) };
            let NativeValue::Gradient(g) = e.native_get(p)? else { return Err(host("Gradient native value")) };
            let fields = gradient_fields(&g);
            props::update_fields(e, id, |f| props::set_field(f, "m_Parameters.colorGradient", managed::Value::Struct(fields)))?;
            Ok(None)
        });
    }
    on(vm, e, SR, &["GetSprite_INTERNAL", "get_sprite"], 0, false, |e, vm, a| {
        let id = me(e, a)?;
        props::get_object(e, vm, id, "m_Sprite").map(Some)
    });
    on(vm, e, SR, &["SetSprite_INTERNAL", "set_sprite"], 1, false, |e, _, a| {
        let id = me(e, a)?;
        props::set_object(e, id, "m_Sprite", &a[1])?;
        Ok(None)
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rdp_keeps_corners_only() {
        let pts = [Vec3::ZERO, Vec3::new(1.0, 0.01, 0.0), Vec3::new(2.0, 0.0, 0.0), Vec3::new(2.0, 2.0, 0.0)];
        assert_eq!(rdp_keep(&pts, 0.1), vec![0, 2, 3]);
        assert_eq!(rdp_keep(&pts, 0.0), vec![0, 1, 2, 3]);
    }
}
