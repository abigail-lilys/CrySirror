// SPDX-License-Identifier: MPL-2.0
//! RectTransform layout operations introduced in the 6000.6 player API.
//! 6000.7 Linux x64 CoreModule wrappers and UnityPlayer.so entry points:
//! pivot 02d4e800, plane 02d4ed40, fit 02d4f170, checked fit 02d4f1b0.
use super::*;
use crate::native::bind::props::mono6::{matches_call, pointer_abi_profile, valid_reference};
use crysirror_dotnet::clr::{metadata::TypeSig, runtime::MethodKey};

const RECT: &str = "UnityEngine.RectTransform";

#[repr(i32)]
#[derive(Debug, PartialEq)]
enum Fit {
    Success = 0,
    AlreadyInside = 1,
    LargerThanTarget = 2,
    NotCoplanar = 3,
    ZRotationMismatch = 4,
    InvalidSizeTarget = 5,
}

fn pivot(e: &Engine, vm: &mut Runtime, id: i32, new: Vec2, adjust_children: bool) -> R<()> {
    let mut w = e.world()?;
    let tr = w.tr(id)?;
    let Some(r) = &tr.rect else {
        return Err(world::destroyed());
    };
    if !new.is_finite() || r.pivot == new {
        return Ok(());
    }
    let old = w.rect(id);
    // Shifting the pivot by d in rectangle space must move the origin by
    // R*S*d in parent space. set_local_position recomputes the anchor reference
    // after the pivot changes (it also depends on pivot for stretched anchors).
    let d = ((new - r.pivot) * w.rect_size(id)).extend(0.);
    let pos = w.local_position(id)? + tr.rotation * (tr.scale * d);
    if !pos.is_finite() {
        return Err(host("invalid pivot displacement"));
    }
    let mut children = Vec::new();
    if adjust_children {
        for &child in &tr.children {
            // Rect children follow the changed anchor reference automatically.
            if w.tr(child)?.rect.is_none() {
                children.push((child, w.local_position(child)? - d));
            }
        }
    }
    w.tr_mut(id)?
        .rect
        .as_mut()
        .ok_or_else(world::destroyed)?
        .pivot = new;
    w.set_local_position(id, pos)?;
    for (child, at) in children {
        w.set_local_position(child, at)?;
    }
    drop(w);
    super::super::ui::rect_changed(e, vm, id, old)
}

fn coplanar(a: Mat4, b: Mat4) -> bool {
    // The player tests both plane normals (including opposite directions)
    // and point-to-plane distance, not just the world Z coordinates.
    let normal = |m: Mat4| {
        m.x_axis
            .truncate()
            .cross(m.y_axis.truncate())
            .normalize_or_zero()
    };
    let (u, v) = (normal(a), normal(b));
    u.dot(v).powi(2) > 0.999999 && (a.w_axis - b.w_axis).truncate().dot(u).abs() < 0.001
}

fn fit(e: &Engine, vm: &mut Runtime, id: i32, target: i32, checked: bool, shrink: bool) -> R<Fit> {
    let mut w = e.world()?;
    let a = w.world_matrix(id)?;
    let b = w.world_matrix(target)?;
    let container = w.rect_size(target);
    let bx = b.x_axis.truncate();
    let by = b.y_axis.truncate();
    if checked {
        if container.min_element() <= 0.
            || bx.length_squared() < 1e-10
            || by.length_squared() < 1e-10
        {
            return Ok(Fit::InvalidSizeTarget);
        }
        if !coplanar(a, b) {
            return Ok(Fit::NotCoplanar);
        }
        let alignment = a
            .x_axis
            .truncate()
            .normalize_or_zero()
            .dot(bx.normalize_or_zero())
            .abs();
        if (alignment - 1.).abs() > 1e-5 {
            return Ok(Fit::ZRotationMismatch);
        }
    }
    let inv = b.inverse();
    if !inv.is_finite() {
        return Err(host("singular target RectTransform"));
    }
    let local = inv * a;
    let pivot = local.w_axis.truncate().truncate();
    let [x, y, width, height] = w.rect(id);
    let [left, bottom, _, _] = w.rect(target);
    let lo = Vec2::new(left, bottom);
    let hi = lo + container;
    // Bounds relative to the moving pivot in the target's coordinate
    // system. Preserve mirrored axes and non-centred pivots.
    let (mut min, mut max) = (Vec2::splat(f32::INFINITY), Vec2::splat(f32::NEG_INFINITY));
    for (u, v) in [
        (x, y),
        (x + width, y),
        (x, y + height),
        (x + width, y + height),
    ] {
        let p = local.transform_vector3(Vec3::new(u, v, 0.)).truncate();
        min = min.min(p);
        max = max.max(p);
    }
    let size = max - min;
    let mut ratio = 1f32;
    if size.cmpgt(container).any() {
        if !shrink {
            return Ok(Fit::LargerThanTarget);
        }
        for i in 0..2 {
            if size[i] > container[i] && size[i] > 0. {
                ratio = ratio.min(container[i] / size[i]);
            }
        }
    }
    let at = pivot.max(lo - min * ratio).min(hi - max * ratio);
    if ratio == 1. && at == pivot {
        return Ok(Fit::AlreadyInside);
    }
    let new_pos = w.local_position(id)?
        + w.parent_matrix(id)?
            .inverse()
            .transform_vector3(b.transform_vector3((at - pivot).extend(0.)));
    if !new_pos.is_finite() || !ratio.is_finite() {
        return Err(host("invalid RectTransform fit"));
    }
    if ratio < 1. {
        // The player adjusts sizeDelta by the change in actual rect size,
        // leaving localScale and the stretch component alone.
        w.tr_mut(id)?
            .rect
            .as_mut()
            .ok_or_else(world::destroyed)?
            .size_delta += Vec2::new(width, height) * (ratio - 1.);
    }
    w.set_local_position(id, new_pos)?;
    drop(w);
    if ratio < 1. {
        super::super::ui::rect_changed(e, vm, id, [x, y, width, height])?;
    }
    Ok(Fit::Success)
}

fn receiver(e: &Engine, vm: &mut Runtime, ty: &TypeHandle, arg: &Value) -> R<i32> {
    let Value::NativeInt(raw) = arg else {
        return Err(host("RectTransform expects an IntPtr"));
    };
    if *raw == 0 {
        return Err(world::null_reference());
    }
    let id = i32::try_from(*raw).map_err(|_| world::destroyed())?;
    let w = e.world()?;
    let obj = w.obj(id)?;
    let value = w.wrapper(id)?;
    if &obj.ty != ty
        || obj.class != world::CLASS_RECT_TRANSFORM
        || w.tr(id)?.rect.is_none()
        || w.try_id(&value) != Some(id)
        || vm.runtime_type(&value)? != *ty
        || vm.get_field(value.as_object()?, "m_CachedPtr")? != *arg
    {
        return Err(world::destroyed());
    }
    Ok(id)
}

pub(super) fn install(vm: &mut Runtime, e: &Shared) {
    let Some(asm) = vm
        .assemblies()
        .find(|(_, a)| {
            a.name == "UnityEngine.CoreModule"
                && pointer_abi_profile(&e.unity_version, a.module_version_id)
        })
        .map(|(id, _)| id)
    else {
        return;
    };
    let (Ok(rect), Ok(vec), Ok(result)) = (
        vm.find_type(asm, RECT),
        vm.find_type(asm, "UnityEngine.Vector2"),
        vm.find_type(asm, "UnityEngine.RectTransform+FitResult"),
    ) else {
        return;
    };
    #[derive(Clone, Copy)]
    enum Op {
        Pivot,
        Plane,
        Fit(bool),
    }
    for (name, op) in [
        ("Internal_SetPivotWithCounterAdjust_Injected", Op::Pivot),
        ("Internal_IsCoplanarWith_Injected", Op::Plane),
        (
            "Internal_FitInsideCoplanarRectTransform_Injected",
            Op::Fit(false),
        ),
        (
            "Internal_TryFitInsideCoplanarRectTransform_Injected",
            Op::Fit(true),
        ),
    ] {
        let (params, ret, types) = match op {
            Op::Pivot => (
                vec![
                    TypeSig::I,
                    TypeSig::ByRef(Box::new(TypeSig::ValueType(vec.token))),
                    TypeSig::Bool,
                ],
                TypeSig::Void,
                vec!["System.IntPtr", "UnityEngine.Vector2&", "System.Boolean"],
            ),
            Op::Plane => (
                vec![TypeSig::I, TypeSig::I],
                TypeSig::Bool,
                vec!["System.IntPtr", "System.IntPtr"],
            ),
            Op::Fit(_) => (
                vec![TypeSig::I, TypeSig::I, TypeSig::Bool],
                TypeSig::ValueType(result.token),
                vec!["System.IntPtr", "System.IntPtr", "System.Boolean"],
            ),
        };
        let Ok(m) = vm.find_method(asm, RECT, name, params.len()) else {
            continue;
        };
        if !vm
            .assembly(asm)
            .and_then(|a| a.method(m.token))
            .is_ok_and(|m| m.owner == rect.token && matches_call(m, &params, &ret))
        {
            continue;
        }
        let (e, ty, vec) = (e.clone(), rect.clone(), vec.clone());
        vm.bind(MethodKey::new(RECT, name, &types, true), move |vm, args| {
            if args.len() != params.len() {
                return Err(host("wrong RectTransform argument count"));
            }
            let id = receiver(&e, vm, &ty, &args[0])?;
            if matches!(op, Op::Pivot) {
                if !valid_reference(vm, &args[1], Some(&vec))? {
                    return Err(host("pivot requires a Vector2 reference"));
                }
                let p = e.layouts.vec2(vm, &args[1])?;
                pivot(&e, vm, id, p, bool_arg(&args[2])?)?;
                return Ok(None);
            }
            let target = receiver(&e, vm, &ty, &args[1])?;
            if let Op::Fit(checked) = op {
                let result = fit(&e, vm, id, target, checked, bool_arg(&args[2])?)?;
                Ok(Some(Value::I32(result as i32)))
            } else {
                let w = e.world()?;
                Ok(boolean(coplanar(
                    w.world_matrix(id)?,
                    w.world_matrix(target)?,
                )))
            }
        });
    }
}
