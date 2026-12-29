// SPDX-License-Identifier: MPL-2.0
//! Animation constraints (Position, Rotation, Scale, Parent, Aim, LookAt):
//! properties and sources as serialized component state, evaluated each
//! frame after animation and before LateUpdate.
//!
//! An active constraint blends its rest pose (local values, used at weight
//! 0) towards the weighted average of its sources: positions plus a world
//! offset, rotations followed by a local offset, scales times an offset,
//! parent transforms through per-source offsets, and aim/look-at rotations
//! facing the weighted source position. Unaffected axes keep the object's
//! own value. Source weights are normalized; all-zero sources leave the
//! object unchanged.
use super::*;
use crate::managed;
use crate::native::math::{bool_arg, boolean, f32_arg};
use glam::{EulerRot, Mat4, Quat, Vec3};
use std::collections::HashMap;

#[derive(Clone, Copy, PartialEq, Debug)]
enum C {
    Position,
    Rotation,
    Scale,
    Parent,
    Aim,
    LookAt,
}

const OWNERS: [(&str, C); 6] = [
    ("UnityEngine.Animations.PositionConstraint", C::Position),
    ("UnityEngine.Animations.RotationConstraint", C::Rotation),
    ("UnityEngine.Animations.ScaleConstraint", C::Scale),
    ("UnityEngine.Animations.ParentConstraint", C::Parent),
    ("UnityEngine.Animations.AimConstraint", C::Aim),
    ("UnityEngine.Animations.LookAtConstraint", C::LookAt),
];

fn kinds() -> R<std::sync::MutexGuard<'static, HashMap<i32, Option<C>>>> {
    static K: std::sync::OnceLock<std::sync::Mutex<HashMap<i32, Option<C>>>> = std::sync::OnceLock::new();
    K.get_or_init(Default::default).lock().map_err(|_| host("constraint registry lock"))
}

fn euler(v: Vec3) -> Quat {
    Quat::from_euler(EulerRot::YXZ, v.y.to_radians(), v.x.to_radians(), v.z.to_radians())
}

/// (transform, weight) of each source with a live transform.
fn sources(e: &Engine, vm: &mut Runtime, id: i32) -> R<Vec<(i32, f32)>> {
    let (list, file) = props::with_fields(e, id, |f, file| (match props::field(f, "m_Sources") { Some(managed::Value::Array(v)) => v.clone(), _ => Vec::new() }, file))?;
    let mut out = Vec::new();
    for s in list {
        let managed::Value::Struct(s) = s else { continue };
        let weight = props::num(props::field(&s, "weight")).unwrap_or(1.0) as f32;
        let tr = match props::field(&s, "sourceTransform") {
            Some(managed::Value::PPtr(p)) if p.file_id == props::INSTANCE_FILE => Some(p.path_id as i32),
            Some(managed::Value::PPtr(p)) if p.path_id != 0 => match file {
                Some(file) => {
                    let source = crate::native::loader::load_pptr(e, vm, file, *p)?;
                    e.world()?.try_id(&source)
                }
                None => None,
            },
            _ => None,
        };
        if let Some(tr) = tr.filter(|t| e.world().is_ok_and(|w| w.tr(*t).is_ok())) {
            out.push((tr, weight));
        }
    }
    Ok(out)
}

fn source_value(e: &Engine, tr: Option<i32>, weight: f32) -> R<managed::Value> {
    let mut f = managed::Fields::default();
    let p = tr.map_or(crate::PPtr::default(), |t| crate::PPtr { file_id: props::INSTANCE_FILE, path_id: i64::from(t) });
    let _ = e;
    props::set_field(&mut f, "sourceTransform", managed::Value::PPtr(p));
    props::set_field(&mut f, "weight", managed::Value::Float(f64::from(weight)));
    Ok(managed::Value::Struct(f))
}

fn read_source(e: &Engine, vm: &mut Runtime, v: &Value) -> R<managed::Value> {
    let v = crate::native::math::deref(vm, v)?;
    let tr = super::super::extras::get_field(vm, &v, "m_SourceTransform")?;
    let weight = f32_arg(&super::super::extras::get_field(vm, &v, "m_Weight")?)?;
    let tr = e.world()?.try_id(&tr);
    source_value(e, tr, weight)
}

fn make_source(e: &Engine, vm: &mut Runtime, s: &managed::Value, file: Option<usize>) -> R<Value> {
    let managed::Value::Struct(s) = s else { return Err(host("constraint source")) };
    let tr = match props::field(s, "sourceTransform") {
        Some(managed::Value::PPtr(p)) if p.file_id == props::INSTANCE_FILE => e.world()?.wrapper_opt(Some(p.path_id as i32)),
        Some(managed::Value::PPtr(p)) if p.path_id != 0 => match file { Some(file) => crate::native::loader::load_pptr(e, vm, file, *p)?, None => Value::Null },
        _ => Value::Null,
    };
    let weight = props::num(props::field(s, "weight")).unwrap_or(1.0) as f32;
    let ty = e.managed_type(vm, "UnityEngine.Animations.ConstraintSource")?;
    let Value::Struct(mut rec) = vm.default_value(&ty)? else { return Err(host("ConstraintSource layout")) };
    let names: Vec<(crysirror_dotnet::clr::value::FieldHandle, String)> = rec.fields.iter().map(|(f, _)| (f.clone(), vm.assembly(f.assembly).and_then(|a| a.field(f.token)).map(|d| d.name.clone()).unwrap_or_default())).collect();
    for (f, n) in names {
        match n.as_str() {
            "m_SourceTransform" => { rec.fields.insert(f, tr.clone()); }
            "m_Weight" => { rec.fields.insert(f, Value::F32(weight)); }
            _ => {}
        }
    }
    Ok(Value::Struct(rec))
}

fn source_list(e: &Engine, id: i32) -> R<(Vec<managed::Value>, Option<usize>)> {
    props::with_fields(e, id, |f, file| (match props::field(f, "m_Sources") { Some(managed::Value::Array(v)) => v.clone(), _ => Vec::new() }, file))
}

fn store_sources(e: &Engine, id: i32, list: Vec<managed::Value>) -> R<()> {
    props::update_fields(e, id, |f| props::set_field(f, "m_Sources", managed::Value::Array(list)))
}

/// Per-axis flags (x, y, z) of `prefix` (m_AffectTranslation…).
fn axes(e: &Engine, id: i32, prefix: &str) -> R<[bool; 3]> {
    let mut out = [true; 3];
    for (i, a) in ["X", "Y", "Z"].iter().enumerate() {
        out[i] = props::get_num(e, id, &format!("{prefix}{a}"), 1.0)? != 0.0;
    }
    Ok(out)
}

fn pick(axes: [bool; 3], new: Vec3, old: Vec3) -> Vec3 {
    Vec3::new(if axes[0] { new.x } else { old.x }, if axes[1] { new.y } else { old.y }, if axes[2] { new.z } else { old.z })
}

/// Rotation mapping `aim` to `dir` with `up` towards `world_up`.
fn aim_rotation(aim: Vec3, up: Vec3, dir: Vec3, world_up: Option<Vec3>) -> Quat {
    let (aim, dir) = (aim.normalize_or(Vec3::Z), dir.normalize_or(Vec3::Z));
    let base = Quat::from_rotation_arc(aim, dir);
    let Some(world_up) = world_up else { return base };
    // Twist about `dir` so the rotated `up` is closest to `world_up`.
    let cur = (base * up).reject_from(dir).normalize_or_zero();
    let want = world_up.reject_from(dir).normalize_or_zero();
    if cur == Vec3::ZERO || want == Vec3::ZERO {
        return base;
    }
    let angle = cur.cross(want).dot(dir).atan2(cur.dot(want));
    Quat::from_axis_angle(dir, angle) * base
}

fn evaluate_one(e: &Engine, vm: &mut Runtime, id: i32, kind: C) -> R<()> {
    if props::get_num(e, id, "m_IsContraintActive", 1.0)? == 0.0 || props::get_num(e, id, "m_Enabled", 1.0)? == 0.0 {
        return Ok(());
    }
    let weight = props::get_num(e, id, "m_Weight", 1.0)?.clamp(0.0, 1.0) as f32;
    let sources = sources(e, vm, id)?;
    let total: f32 = sources.iter().map(|s| s.1.max(0.0)).sum();
    if total <= 0.0 {
        return Ok(());
    }
    let (tr, parent) = {
        let w = e.world()?;
        let tr = w.transform_of(w.owner(id)?)?;
        (tr, w.parent_matrix(tr)?)
    };
    let pose = |t: i32| -> R<(Vec3, Quat, Vec3)> {
        let w = e.world()?;
        Ok((w.world_position(t)?, w.world_rotation(t)?, w.lossy_scale(t)?))
    };
    let mut position = Vec3::ZERO;
    let mut scale = Vec3::ZERO;
    let mut rotation = glam::Vec4::ZERO;
    for &(t, wgt) in &sources {
        let k = wgt.max(0.0) / total;
        let (p, q, s) = pose(t)?;
        position += p * k;
        scale += s * k;
        let q4 = glam::Vec4::from(q);
        rotation += if rotation.dot(q4) < 0.0 { -q4 } else { q4 } * k;
    }
    let average_rotation = Quat::from_vec4(rotation).normalize();
    let (own_p, own_q, _) = pose(tr)?;
    let parent_rot = parent.to_scale_rotation_translation().1;
    let v3 = |path: &str, d: [f32; 3]| -> R<Vec3> { let f = props::get_floats(e, id, path, &d)?; Ok(Vec3::new(f[0], f[1], f[2])) };
    let w = e.world()?;
    match kind {
        C::Position => {
            let rest = parent.transform_point3(v3("m_TranslationAtRest", [0.0; 3])?);
            let target = position + v3("m_TranslationOffset", [0.0; 3])?;
            drop(w);
            let a = axes(e, id, "m_AffectTranslation")?;
            e.world()?.set_world_position(tr, pick(a, rest.lerp(target, weight), own_p))?;
        }
        C::Rotation | C::Aim | C::LookAt => {
            let rest = parent_rot * euler(v3("m_RotationAtRest", [0.0; 3])?);
            drop(w);
            let target = match kind {
                C::Rotation => average_rotation * euler(v3("m_RotationOffset", [0.0; 3])?),
                C::Aim => {
                    let up_type = props::get_num(e, id, "m_UpType", 0.0)? as i32;
                    let up_object = props::object_id(e, vm, id, "m_WorldUpObject")?;
                    let world_up_vector = v3("m_WorldUpVector", [0.0, 1.0, 0.0])?;
                    let world_up = match (up_type, up_object) {
                        (0, _) => Some(Vec3::Y),
                        (1, Some(o)) => Some(pose(o)?.0 - own_p),
                        (2, Some(o)) => Some(pose(o)?.1 * world_up_vector),
                        (3, _) => Some(world_up_vector),
                        _ => None,
                    };
                    aim_rotation(v3("m_AimVector", [0.0, 0.0, 1.0])?, v3("m_UpVector", [0.0, 1.0, 0.0])?, position - own_p, world_up)
                        * euler(v3("m_RotationOffset", [0.0; 3])?)
                }
                _ => {
                    let use_up = props::get_num(e, id, "m_UseUpObject", 0.0)? != 0.0;
                    let up_object = props::object_id(e, vm, id, "m_WorldUpObject")?;
                    let world_up = match (use_up, up_object) { (true, Some(o)) => pose(o)?.1 * Vec3::Y, _ => Vec3::Y };
                    let roll = props::get_num(e, id, "m_Roll", 0.0)? as f32;
                    let dir = (position - own_p).normalize_or(Vec3::Z);
                    Quat::from_axis_angle(dir, roll.to_radians()) * aim_rotation(Vec3::Z, Vec3::Y, dir, Some(world_up)) * euler(v3("m_RotationOffset", [0.0; 3])?)
                }
            };
            let q = rest.slerp(target, weight);
            let a = axes(e, id, "m_AffectRotation")?;
            let q = if a == [true; 3] {
                q
            } else {
                let (ny, nx, nz) = q.to_euler(EulerRot::YXZ);
                let (oy, ox, oz) = own_q.to_euler(EulerRot::YXZ);
                Quat::from_euler(EulerRot::YXZ, if a[1] { ny } else { oy }, if a[0] { nx } else { ox }, if a[2] { nz } else { oz })
            };
            e.world()?.set_world_rotation(tr, q)?;
        }
        C::Scale => {
            let rest = v3("m_ScaleAtRest", [1.0; 3])?;
            let target = scale * v3("m_ScaleOffset", [1.0; 3])?;
            // World scale back to local through the parent's scale.
            let parent_scale = parent.to_scale_rotation_translation().0;
            let local = rest.lerp(target / parent_scale.max(Vec3::splat(1e-6)), weight);
            drop(w);
            let a = axes(e, id, "m_AffectScaling")?;
            let own = e.world()?.tr(tr)?.scale;
            let mut w = e.world()?;
            w.tr_mut(tr)?.scale = pick(a, local, own);
            w.mark_scale_changed(tr);
        }
        C::Parent => {
            drop(w);
            let translations = props::with_fields(e, id, |f, _| match props::field(f, "m_TranslationOffsets") { Some(managed::Value::Array(v)) => v.iter().map(|x| props::floats(Some(x), 3).map_or(Vec3::ZERO, |c| Vec3::new(c[0], c[1], c[2]))).collect(), _ => Vec::new() })?;
            let rotations = props::with_fields(e, id, |f, _| match props::field(f, "m_RotationOffsets") { Some(managed::Value::Array(v)) => v.iter().map(|x| props::floats(Some(x), 3).map_or(Vec3::ZERO, |c| Vec3::new(c[0], c[1], c[2]))).collect::<Vec<_>>(), _ => Vec::new() })?;
            let mut p = Vec3::ZERO;
            let mut r = glam::Vec4::ZERO;
            for (i, &(t, wgt)) in sources.iter().enumerate() {
                let k = wgt.max(0.0) / total;
                let m = e.world()?.world_matrix(t)?;
                let offset = Mat4::from_rotation_translation(euler(rotations.get(i).copied().unwrap_or(Vec3::ZERO)), translations.get(i).copied().unwrap_or(Vec3::ZERO));
                let (_, q, pos) = (m * offset).to_scale_rotation_translation();
                p += pos * k;
                let q4 = glam::Vec4::from(q);
                r += if r.dot(q4) < 0.0 { -q4 } else { q4 } * k;
            }
            let rest_p = parent.transform_point3(v3("m_TranslationAtRest", [0.0; 3])?);
            let rest_q = parent_rot * euler(v3("m_RotationAtRest", [0.0; 3])?);
            let at = axes(e, id, "m_AffectTranslation")?;
            let new_p = pick(at, rest_p.lerp(p, weight), own_p);
            let new_q = rest_q.slerp(Quat::from_vec4(r).normalize(), weight);
            let mut w = e.world()?;
            w.set_world_position(tr, new_p)?;
            w.set_world_rotation(tr, new_q)?;
        }
    }
    Ok(())
}

/// Constraint components by world membership revision: the list is
/// rebuilt only when objects were added or removed.
fn live(e: &Engine, vm: &mut Runtime) -> R<Vec<(i32, C)>> {
    static CACHE: std::sync::OnceLock<std::sync::Mutex<(u64, Vec<(i32, C)>)>> = std::sync::OnceLock::new();
    let cache = CACHE.get_or_init(Default::default);
    let membership = e.world()?.membership;
    if let Ok(c) = cache.lock()
        && c.0 == membership
    {
        return Ok(c.1.clone());
    }
    let candidates: Vec<(i32, crysirror_dotnet::clr::TypeHandle)> = {
        let w = e.world()?;
        let known = kinds()?;
        w.order.iter().filter_map(|&i| {
            let o = w.objects.get(&i)?;
            if known.get(&i).is_some_and(Option::is_none) || !matches!(o.kind, Kind::Component(_) | Kind::Script(_)) {
                return None;
            }
            Some((i, o.ty.clone()))
        }).collect()
    };
    let mut out = Vec::new();
    for (id, ty) in candidates {
        let known = kinds()?.get(&id).copied();
        let kind = match known {
            Some(k) => k,
            None => {
                let name = vm.type_name(&ty)?;
                let k = OWNERS.iter().find(|(n, _)| *n == name).map(|(_, k)| *k);
                kinds()?.insert(id, k);
                k
            }
        };
        if let Some(kind) = kind {
            out.push((id, kind));
        }
    }
    if let Ok(mut c) = cache.lock() {
        *c = (membership, out.clone());
    }
    Ok(out)
}

/// Evaluate every live constraint (after animation, before LateUpdate).
pub(super) fn evaluate(e: &Engine, vm: &mut Runtime) -> R<()> {
    for (id, kind) in live(e, vm)? {
        let active = { let w = e.world()?; w.objects.contains_key(&id) && w.owner(id).is_ok_and(|g| w.active_in_hierarchy(g)) };
        if active {
            evaluate_one(e, vm, id, kind)?;
        }
    }
    Ok(())
}

pub(super) fn install(vm: &mut Runtime, e: &Shared) {
    for (owner, kind) in OWNERS {
        // Components are created by AddComponent; the constructor's create
        // call finds them registered.
        on(vm, e, owner, &["Internal_Create"], 1, true, move |e, _, a| {
            if e.world()?.try_id(&a[0]).is_none() {
                return Err(host(format!("{owner} must be added with AddComponent")));
            }
            kinds()?.insert(e.world()?.id(&a[0])?, Some(kind));
            Ok(None)
        });
        props::table(vm, e, owner, &[
            ("weight", "m_Weight", props::P::Float(1.0)),
            ("constraintActive", "m_IsContraintActive", props::P::Bool(true)),
            ("locked", "m_IsLocked", props::P::Bool(false)),
        ]);
        on(vm, e, owner, &["GetSourceCountInternal"], 1, true, |e, _, a| {
            let id = e.world()?.id(&a[0])?;
            Ok(Some(Value::I32(source_list(e, id)?.0.len() as i32)))
        });
        on(vm, e, owner, &["GetSourceInternal_Injected"], 2, false, |e, vm, a| {
            let id = e.world()?.id(&a[0])?;
            let (list, file) = source_list(e, id)?;
            let s = list.get(a[1].as_i32()? as usize).ok_or_else(|| host("constraint source index out of range"))?.clone();
            let v = make_source(e, vm, &s, file)?;
            crate::native::math::put(vm, &a[2], v)?;
            Ok(None)
        });
        on(vm, e, owner, &["GetSources"], 1, false, |e, vm, a| {
            let id = e.world()?.id(&a[0])?;
            let (list, file) = source_list(e, id)?;
            let values = list.iter().map(|s| make_source(e, vm, s, file)).collect::<R<Vec<_>>>()?;
            if let Value::Object(l) = &a[1] {
                vm.list_assign(*l, values)?;
            }
            Ok(None)
        });
        on(vm, e, owner, &["SetSourcesInternal"], 2, true, |e, vm, a| {
            let id = e.world()?.id(&a[0])?;
            let items = if a[1].is_null() { Vec::new() } else { vm.list_values(a[1].as_object()?)? };
            let list = items.iter().map(|v| read_source(e, vm, v)).collect::<R<Vec<_>>>()?;
            store_sources(e, id, list)?;
            Ok(None)
        });
        on(vm, e, owner, &["AddSource_Injected"], 1, false, |e, vm, a| {
            let id = e.world()?.id(&a[0])?;
            let s = read_source(e, vm, &a[1])?;
            let (mut list, _) = source_list(e, id)?;
            list.push(s);
            let n = list.len() as i32 - 1;
            store_sources(e, id, list)?;
            Ok(Some(Value::I32(n)))
        });
        on(vm, e, owner, &["SetSourceInternal_Injected"], 2, false, |e, vm, a| {
            let id = e.world()?.id(&a[0])?;
            let s = read_source(e, vm, &a[2])?;
            let (mut list, _) = source_list(e, id)?;
            *list.get_mut(a[1].as_i32()? as usize).ok_or_else(|| host("constraint source index out of range"))? = s;
            store_sources(e, id, list)?;
            Ok(None)
        });
        on(vm, e, owner, &["RemoveSourceInternal"], 1, false, |e, _, a| {
            let id = e.world()?.id(&a[0])?;
            let (mut list, _) = source_list(e, id)?;
            let i = a[1].as_i32()? as usize;
            if i >= list.len() {
                return Err(host("constraint source index out of range"));
            }
            list.remove(i);
            store_sources(e, id, list)?;
            Ok(None)
        });
    }
    use props::P;
    const PC: &str = "UnityEngine.Animations.PositionConstraint";
    const RC: &str = "UnityEngine.Animations.RotationConstraint";
    const SC: &str = "UnityEngine.Animations.ScaleConstraint";
    const PAC: &str = "UnityEngine.Animations.ParentConstraint";
    const AC: &str = "UnityEngine.Animations.AimConstraint";
    const LC: &str = "UnityEngine.Animations.LookAtConstraint";
    props::table(vm, e, PC, &[("translationAtRest", "m_TranslationAtRest", P::Vec3([0.0; 3])), ("translationOffset", "m_TranslationOffset", P::Vec3([0.0; 3]))]);
    props::table(vm, e, RC, &[("rotationAtRest", "m_RotationAtRest", P::Vec3([0.0; 3])), ("rotationOffset", "m_RotationOffset", P::Vec3([0.0; 3]))]);
    props::table(vm, e, SC, &[("scaleAtRest", "m_ScaleAtRest", P::Vec3([1.0; 3])), ("scaleOffset", "m_ScaleOffset", P::Vec3([1.0; 3]))]);
    props::table(vm, e, PAC, &[("translationAtRest", "m_TranslationAtRest", P::Vec3([0.0; 3])), ("rotationAtRest", "m_RotationAtRest", P::Vec3([0.0; 3]))]);
    props::table(vm, e, AC, &[
        ("rotationAtRest", "m_RotationAtRest", P::Vec3([0.0; 3])), ("rotationOffset", "m_RotationOffset", P::Vec3([0.0; 3])),
        ("aimVector", "m_AimVector", P::Vec3([0.0, 0.0, 1.0])), ("upVector", "m_UpVector", P::Vec3([0.0, 1.0, 0.0])),
        ("worldUpVector", "m_WorldUpVector", P::Vec3([0.0, 1.0, 0.0])), ("worldUpObject", "m_WorldUpObject", P::Object),
        ("worldUpType", "m_UpType", P::Int(0)),
    ]);
    props::table(vm, e, LC, &[
        ("rotationAtRest", "m_RotationAtRest", P::Vec3([0.0; 3])), ("rotationOffset", "m_RotationOffset", P::Vec3([0.0; 3])),
        ("roll", "m_Roll", P::Float(0.0)), ("useUpObject", "m_UseUpObject", P::Bool(false)), ("worldUpObject", "m_WorldUpObject", P::Object),
    ]);
    // Axis flags (Axis.X 1, Y 2, Z 4) over the per-axis serialized booleans.
    for (owner, prop, prefix) in [
        (PC, "translationAxis", "m_AffectTranslation"), (RC, "rotationAxis", "m_AffectRotation"), (SC, "scalingAxis", "m_AffectScaling"),
        (PAC, "translationAxis", "m_AffectTranslation"), (PAC, "rotationAxis", "m_AffectRotation"), (AC, "rotationAxis", "m_AffectRotation"),
    ] {
        let get: &'static str = Box::leak(format!("get_{prop}").into_boxed_str());
        let set: &'static str = Box::leak(format!("set_{prop}").into_boxed_str());
        on(vm, e, owner, &[get], 0, false, move |e, _, a| {
            let id = e.world()?.id(&a[0])?;
            let f = axes(e, id, prefix)?;
            Ok(Some(Value::I32(f.iter().enumerate().map(|(i, b)| i32::from(*b) << i).sum())))
        });
        on(vm, e, owner, &[set], 1, false, move |e, _, a| {
            let id = e.world()?.id(&a[0])?;
            let v = a[1].as_i32()?;
            props::update_fields(e, id, |f| {
                for (i, x) in ["X", "Y", "Z"].iter().enumerate() {
                    props::set_field(f, &format!("{prefix}{x}"), managed::Value::Bool(v & (1 << i) != 0));
                }
            })?;
            Ok(None)
        });
    }
    // ParentConstraint per-source offsets.
    for (prop, field) in [("translationOffsets", "m_TranslationOffsets"), ("rotationOffsets", "m_RotationOffsets")] {
        let get: &'static str = Box::leak(format!("get_{prop}").into_boxed_str());
        let set: &'static str = Box::leak(format!("set_{prop}").into_boxed_str());
        on(vm, e, PAC, &[get], 0, false, move |e, vm, a| {
            let id = e.world()?.id(&a[0])?;
            let values: Vec<Vec3> = props::with_fields(e, id, |f, _| match props::field(f, field) { Some(managed::Value::Array(v)) => v.iter().map(|x| props::floats(Some(x), 3).map_or(Vec3::ZERO, |c| Vec3::new(c[0], c[1], c[2]))).collect(), _ => Vec::new() })?;
            let items = values.into_iter().map(|v| e.layouts.new_vec3(vm, v)).collect::<R<Vec<_>>>()?;
            let ty = e.managed_type(vm, "UnityEngine.Vector3")?;
            Ok(Some(Value::Object(vm.new_array(ty, items)?)))
        });
        on(vm, e, PAC, &[set], 1, false, move |e, vm, a| {
            let id = e.world()?.id(&a[0])?;
            let items = if a[1].is_null() { Vec::new() } else { vm.array_values(&a[1])? };
            let values = items.iter().map(|v| e.layouts.vec3(vm, v).map(|v| managed::Value::Floats(v.to_array().to_vec()))).collect::<R<Vec<_>>>()?;
            props::update_fields(e, id, |f| props::set_field(f, field, managed::Value::Array(values)))?;
            Ok(None)
        });
        let get_one: &'static str = if prop.starts_with("translation") { "GetTranslationOffsetInternal_Injected" } else { "GetRotationOffsetInternal_Injected" };
        let set_one: &'static str = if prop.starts_with("translation") { "SetTranslationOffsetInternal_Injected" } else { "SetRotationOffsetInternal_Injected" };
        on(vm, e, PAC, &[get_one], 2, false, move |e, vm, a| {
            let id = e.world()?.id(&a[0])?;
            let i = a[1].as_i32()? as usize;
            let v = props::with_fields(e, id, |f, _| match props::field(f, field) { Some(managed::Value::Array(v)) => v.get(i).and_then(|x| props::floats(Some(x), 3)), _ => None })?;
            let v = v.map_or(Vec3::ZERO, |c| Vec3::new(c[0], c[1], c[2]));
            e.layouts.put_vec3(vm, &a[2], v)?;
            Ok(None)
        });
        on(vm, e, PAC, &[set_one], 2, false, move |e, vm, a| {
            let id = e.world()?.id(&a[0])?;
            let i = a[1].as_i32()? as usize;
            let v = e.layouts.vec3(vm, &a[2])?;
            props::update_fields(e, id, |f| {
                let mut list = match props::field(f, field) { Some(managed::Value::Array(v)) => v.clone(), _ => Vec::new() };
                if list.len() <= i {
                    list.resize(i + 1, managed::Value::Floats(vec![0.0; 3]));
                }
                list[i] = managed::Value::Floats(v.to_array().to_vec());
                props::set_field(f, field, managed::Value::Array(list));
            })?;
            Ok(None)
        });
    }
    let _ = (bool_arg, boolean);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn aim_rotation_points_the_aim_axis_and_keeps_up() {
        let q = aim_rotation(Vec3::Z, Vec3::Y, Vec3::X, Some(Vec3::Y));
        assert!((q * Vec3::Z).abs_diff_eq(Vec3::X, 1e-5));
        assert!((q * Vec3::Y).abs_diff_eq(Vec3::Y, 1e-5));
        let q = aim_rotation(Vec3::X, Vec3::Y, Vec3::new(0.0, 0.0, -1.0), Some(Vec3::Y));
        assert!((q * Vec3::X).abs_diff_eq(Vec3::NEG_Z, 1e-5));
        assert!((q * Vec3::Y).abs_diff_eq(Vec3::Y, 1e-5));
    }
}
