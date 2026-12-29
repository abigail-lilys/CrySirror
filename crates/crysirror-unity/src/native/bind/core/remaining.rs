// SPDX-License-Identifier: MPL-2.0
//! The remaining core UnityEngine internal calls of the 2017.4–2019.4 Mono
//! players: legacy and version-specific forms of Application, Object,
//! GameObject, Component, Transform, Matrix4x4, Quaternion, Random, Screen,
//! Time and QualitySettings.
//!
//! Web-player, licence and mobile-only queries report the Windows standalone
//! player's values (no web player, no orientation sensor, no notch). State
//! that only the editor or a device would consume (build tags, rotation
//! orders, orientation flags) is kept so scripts read back what they set.
use super::*;
use crate::native::math::{bool_arg, boolean, f32_arg, put};
use glam::{EulerRot, Mat4, Quat, Vec3, Vec4};
use std::collections::HashMap;
use std::sync::Mutex;

#[derive(Default)]
struct State {
    build_tags: Vec<String>,
    /// StackTraceLogType by LogType (Error, Assert, Warning, Log, Exception).
    stack_trace: HashMap<i32, i32>,
    orientations: HashMap<i32, bool>,
    brightness: Option<f32>,
    rotation_orders: HashMap<i32, i32>,
    hierarchy_capacity: HashMap<i32, i32>,
}

fn state() -> R<std::sync::MutexGuard<'static, State>> {
    static STATE: std::sync::OnceLock<Mutex<State>> = std::sync::OnceLock::new();
    STATE.get_or_init(Default::default).lock().map_err(|_| host("core state lock"))
}

/// `StackTraceLogType.ScriptOnly`, the player default for every log type.
const SCRIPT_ONLY: i32 = 1;

/// Unity's RotationOrder (OrderXYZ … OrderZYX) names the axis applied first;
/// glam's EulerRot names the outermost factor first.
fn euler_order(order: i32) -> EulerRot {
    match order {
        0 => EulerRot::ZYX,
        1 => EulerRot::YZX,
        2 => EulerRot::XZY,
        3 => EulerRot::ZXY,
        5 => EulerRot::XYZ,
        // OrderZXY, Unity's default (z, then x, then y).
        _ => EulerRot::YXZ,
    }
}

/// Euler degrees (x, y, z) of `q` in `order`, each in [0, 360).
fn to_euler(q: Quat, order: i32) -> Vec3 {
    let rot = euler_order(order);
    let (a, b, c) = q.to_euler(rot);
    // glam returns angles for its outer-to-inner axes; map them to x/y/z.
    let axes = rot_axes(rot);
    let mut out = [0f32; 3];
    for (axis, angle) in axes.into_iter().zip([a, b, c]) {
        out[axis] = angle.to_degrees().rem_euclid(360.0);
    }
    Vec3::from(out)
}

fn from_euler(e: Vec3, order: i32) -> Quat {
    let rot = euler_order(order);
    let [x, y, z] = e.to_array().map(f32::to_radians);
    let v = [x, y, z];
    let [a, b, c] = rot_axes(rot).map(|axis| v[axis]);
    Quat::from_euler(rot, a, b, c)
}

/// Axis indices (0 = x, 1 = y, 2 = z) of an EulerRot, outermost first.
fn rot_axes(rot: EulerRot) -> [usize; 3] {
    match rot {
        EulerRot::XYZ => [0, 1, 2],
        EulerRot::XZY => [0, 2, 1],
        EulerRot::YXZ => [1, 0, 2],
        EulerRot::YZX => [1, 2, 0],
        EulerRot::ZXY => [2, 0, 1],
        EulerRot::ZYX => [2, 1, 0],
    }
}

/// Planes (left, right, bottom, top, zNear, zFar) of an OpenGL-style
/// perspective or orthographic projection.
fn decompose_projection(m: Mat4) -> [f32; 6] {
    let c = m.to_cols_array_2d();
    let at = |row: usize, col: usize| c[col][row];
    if at(3, 3) == 1.0 {
        // Orthographic.
        let near = (at(2, 3) + 1.0) / at(2, 2);
        let far = (at(2, 3) - 1.0) / at(2, 2);
        let left = -(1.0 + at(0, 3)) / at(0, 0);
        let right = (1.0 - at(0, 3)) / at(0, 0);
        let bottom = -(1.0 + at(1, 3)) / at(1, 1);
        let top = (1.0 - at(1, 3)) / at(1, 1);
        return [left, right, bottom, top, near, far];
    }
    let near = at(2, 3) / (at(2, 2) - 1.0);
    let far = at(2, 3) / (at(2, 2) + 1.0);
    let left = near * (at(0, 2) - 1.0) / at(0, 0);
    let right = near * (at(0, 2) + 1.0) / at(0, 0);
    let bottom = near * (at(1, 2) - 1.0) / at(1, 1);
    let top = near * (at(1, 2) + 1.0) / at(1, 1);
    [left, right, bottom, top, near, far]
}

/// glFrustum.
fn frustum(l: f32, r: f32, b: f32, t: f32, n: f32, f: f32) -> Mat4 {
    Mat4::from_cols(
        Vec4::new(2.0 * n / (r - l), 0.0, 0.0, 0.0),
        Vec4::new(0.0, 2.0 * n / (t - b), 0.0, 0.0),
        Vec4::new((r + l) / (r - l), (t + b) / (t - b), -(f + n) / (f - n), -1.0),
        Vec4::new(0.0, 0.0, -2.0 * f * n / (f - n), 0.0),
    )
}

/// A matrix Unity accepts as TRS: affine bottom row and a non-degenerate,
/// shear-free 3x3 part.
fn valid_trs(m: Mat4) -> bool {
    if m.row(3) != Vec4::W {
        return false;
    }
    let cols = [m.x_axis.truncate(), m.y_axis.truncate(), m.z_axis.truncate()];
    let lengths = cols.map(Vec3::length);
    if lengths.iter().any(|l| *l < 1e-6) {
        return false;
    }
    let n = [cols[0] / lengths[0], cols[1] / lengths[1], cols[2] / lengths[2]];
    n[0].dot(n[1]).abs() < 1e-3 && n[0].dot(n[2]).abs() < 1e-3 && n[1].dot(n[2]).abs() < 1e-3
}

fn put_planes(vm: &mut Runtime, out: &Value, p: [f32; 6]) -> R<()> {
    let names = ["left", "right", "bottom", "top", "zNear", "zFar"];
    let fields: Vec<(&str, Value)> = names.iter().zip(p).map(|(n, v)| (*n, Value::F32(v))).collect();
    super::super::extras::put_fields(vm, out, &fields)
}

fn transform_id(e: &Engine, v: &Value) -> R<i32> {
    id(e, v)
}

fn set_local_euler(e: &Engine, vm: &mut Runtime, this: &Value, euler: &Value, order: &Value) -> R<Option<Value>> {
    let tr = transform_id(e, this)?;
    let v = e.layouts.vec3(vm, euler)?;
    let q = from_euler(v, order.as_i32()?);
    let mut w = e.world()?;
    w.tr_mut(tr)?.rotation = q.normalize();
    w.mark_changed(tr);
    Ok(None)
}

fn local_euler(e: &Engine, vm: &mut Runtime, this: &Value, order: &Value, out: &Value) -> R<Option<Value>> {
    let tr = transform_id(e, this)?;
    let q = e.world()?.tr(tr)?.rotation;
    e.layouts.put_vec3(vm, out, to_euler(q, order.as_i32()?))?;
    Ok(None)
}

fn rotate_local(e: &Engine, vm: &mut Runtime, this: &Value, axis: &Value, angle: &Value, local: bool) -> R<Option<Value>> {
    let tr = transform_id(e, this)?;
    let axis = e.layouts.vec3(vm, axis)?.normalize_or_zero();
    let q = Quat::from_axis_angle(axis, f32_arg(angle)?);
    let mut w = e.world()?;
    if local {
        let r = w.tr(tr)?.rotation;
        w.tr_mut(tr)?.rotation = (r * q).normalize();
        w.mark_changed(tr);
    } else {
        let r = w.world_rotation(tr)?;
        w.set_world_rotation(tr, q * r)?;
    }
    Ok(None)
}

/// Transforms in the hierarchy rooted at `tr`'s root.
fn hierarchy_count(e: &Engine, tr: i32) -> R<i32> {
    let w = e.world()?;
    let mut root = tr;
    while let Some(p) = w.tr(root)?.parent {
        root = p;
    }
    let go = w.tr(root)?.go;
    Ok(w.hierarchy(go).len() as i32)
}

pub(super) fn install(vm: &mut Runtime, e: &Shared) {
    // ---- Application ----
    const A: &str = "UnityEngine.Application";
    on(vm, e, A, &["GetBuildTags"], 0, true, |e, vm, _| {
        let tags = state()?.build_tags.clone();
        let _ = e;
        Ok(Some(crate::player_bindings::string_array(vm, tags.into_iter())?))
    });
    on(vm, e, A, &["SetBuildTags"], 1, true, |_, vm, a| {
        let tags = if a[0].is_null() { Vec::new() } else { vm.array_values(&a[0])? };
        let tags = tags.iter().filter(|v| !v.is_null()).map(|v| text(vm, v)).collect::<R<Vec<_>>>()?;
        state()?.build_tags = tags;
        Ok(None)
    });
    on(vm, e, A, &["GetStackTraceLogType"], 1, true, |_, _, a| {
        Ok(Some(Value::I32(*state()?.stack_trace.get(&a[0].as_i32()?).unwrap_or(&SCRIPT_ONLY))))
    });
    on(vm, e, A, &["SetStackTraceLogType"], 2, true, |_, _, a| {
        state()?.stack_trace.insert(a[0].as_i32()?, a[1].as_i32()?);
        Ok(None)
    });
    // The pre-5.x global form applies to every log type.
    on(vm, e, A, &["get_stackTraceLogType"], 0, true, |_, _, _| {
        Ok(Some(Value::I32(*state()?.stack_trace.get(&3).unwrap_or(&SCRIPT_ONLY))))
    });
    on(vm, e, A, &["set_stackTraceLogType"], 1, true, |_, _, a| {
        let v = a[0].as_i32()?;
        let mut s = state()?;
        for t in 0..5 {
            s.stack_trace.insert(t, v);
        }
        Ok(None)
    });
    // Standalone players contain every level: streaming is complete.
    on(vm, e, A, &["GetStreamProgressForLevel", "GetStreamProgressForLevelByName"], 1, true, |_, _, _| Ok(Some(Value::F32(1.0))));
    // The player command line is the executable alone (no -arguments).
    on(vm, e, A, &["HasARGV"], 1, true, |_, _, _| Ok(boolean(false)));
    on(vm, e, A, &["GetValueForARGV"], 1, true, |e, vm, _| e.string(vm, ""));
    // Webcam/microphone authorization is a web/iOS concept; desktop grants it.
    on(vm, e, A, &["HasUserAuthorization"], 1, true, |e, _, a| {
        if matches!(e.unity_version.split('.').next(), Some("3" | "4" | "5")) {
            let mask = a[0].as_i32()?;
            return Ok(boolean(crate::native::bind::devices::state(e)?.granted & mask == mask));
        }
        Ok(boolean(true))
    });
    on(vm, e, A, &["Internal_ExternalCall"], 1, true, |_, _, _| Ok(None));
    on(vm, e, A, &["IsPlaying"], 1, true, |_, _, _| Ok(boolean(true)));
    on(vm, e, A, &["DontDestroyOnLoad"], 1, true, |e, _, a| dont_destroy(e, &a[0]));
    for name in ["get_isWebPlayer", "get_isBatchmode", "get_isTestRun", "get_submitAnalytics", "get_webSecurityEnabled"] {
        on(vm, e, A, &[name], 0, true, |_, _, _| Ok(boolean(false)));
    }
    // A level load requested but not yet performed.
    on(vm, e, A, &["get_isLoadingLevel"], 0, true, |e, _, _| {
        Ok(boolean(!e.scene_requests.lock().map_err(|_| host("scene requests"))?.is_empty()))
    });
    on(vm, e, A, &["get_streamedBytes"], 0, true, |_, _, _| Ok(Some(Value::I32(0))));
    for name in ["get_srcValue", "get_webSecurityHostUrl", "get_installerName"] {
        on(vm, e, A, &[name], 0, true, |e, vm, _| e.string(vm, ""));
    }

    // ---- Object ----
    const O: &str = "UnityEngine.Object";
    // Scripts run on the one VM thread.
    on(vm, e, O, &["CurrentThreadIsMainThread"], 0, true, |_, _, _| Ok(boolean(true)));
    on(vm, e, O, &["IsPersistent"], 1, true, |e, _, a| {
        let w = e.world()?;
        Ok(boolean(w.try_id(&a[0]).and_then(|i| w.obj(i).ok()).is_some_and(|o| matches!(o.kind, Kind::Asset(_)))))
    });
    on(vm, e, O, &["ForceLoadFromInstanceID"], 1, true, |e, _, a| Ok(Some(e.world()?.wrapper_opt(Some(a[0].as_i32()?)))));
    on(vm, e, O, &["ToString"], 1, true, |e, vm, a| {
        if a[0].is_null() {
            return e.string(vm, "null");
        }
        let (n, ty) = {
            let w = e.world()?;
            let o = w.obj(w.id(&a[0])?)?;
            (o.name.clone(), o.ty.clone())
        };
        let t = vm.type_name(&ty)?;
        e.string(vm, &format!("{n} ({t})"))
    });

    // ---- GameObject ----
    const GO: &str = "UnityEngine.GameObject";
    // The obsolete `active` property is activeInHierarchy on read, SetActive on write.
    on(vm, e, GO, &["get_active"], 0, false, |e, _, a| {
        let w = e.world()?;
        Ok(boolean(w.active_in_hierarchy(w.id(&a[0])?)))
    });
    on(vm, e, GO, &["set_active"], 1, false, |e, vm, a| {
        let go = id(e, &a[0])?;
        set_active(e, vm, go, bool_arg(&a[1])?)?;
        Ok(None)
    });
    on(vm, e, GO, &["SetActiveRecursively"], 1, false, |e, vm, a| {
        let go = id(e, &a[0])?;
        let all = e.world()?.hierarchy(go);
        let v = bool_arg(&a[1])?;
        for g in all {
            set_active(e, vm, g, v)?;
        }
        Ok(None)
    });
    on(vm, e, GO, &["INTERNAL_get_scene"], 1, false, |e, vm, a| {
        let scene = e.at(&a[0])?.go()?.scene;
        let v = scene_value(e, vm, scene)?;
        put(vm, &a[1], v)?;
        Ok(None)
    });
    on(vm, e, GO, &["TryGetComponentInternal"], 1, false, |e, vm, a| {
        let go = id(e, &a[0])?;
        let ty = type_arg(vm, &a[1])?;
        let found = components_matching(e, vm, go, &ty, false, false)?;
        Ok(Some(e.world()?.wrapper_opt(found.first().copied())))
    });

    // ---- Component ----
    on(vm, e, "UnityEngine.Component", &["SendMessageUpwards"], 3, false, |e, vm, a| {
        let mut go = { let w = e.world()?; Some(w.owner(w.id(&a[0])?)?) };
        let m = text(vm, &a[1])?;
        while let Some(g) = go {
            send_message(e, vm, g, &m, &a[2], false, false)?;
            let w = e.world()?;
            go = w.tr(w.transform_of(g)?)?.parent.and_then(|p| w.tr(p).ok().map(|t| t.go));
        }
        Ok(None)
    });

    // ---- Transform ----
    const T: &str = "UnityEngine.Transform";
    on(vm, e, T, &["SetLocalEulerAngles_Injected"], 2, false, |e, vm, a| set_local_euler(e, vm, &a[0], &a[1], &a[2]));
    on(vm, e, T, &["INTERNAL_CALL_SetLocalEulerAngles"], 3, true, |e, vm, a| set_local_euler(e, vm, &a[0], &a[1], &a[2]));
    on(vm, e, T, &["GetLocalEulerAngles_Injected"], 2, false, |e, vm, a| local_euler(e, vm, &a[0], &a[1], &a[2]));
    on(vm, e, T, &["INTERNAL_CALL_GetLocalEulerAngles"], 3, true, |e, vm, a| local_euler(e, vm, &a[0], &a[1], &a[2]));
    // RotateAround(axis, radians) in world space; RotateAroundLocal in local space.
    on(vm, e, T, &["RotateAround_Injected"], 2, false, |e, vm, a| rotate_local(e, vm, &a[0], &a[1], &a[2], false));
    on(vm, e, T, &["INTERNAL_CALL_RotateAround"], 3, true, |e, vm, a| rotate_local(e, vm, &a[0], &a[1], &a[2], false));
    on(vm, e, T, &["RotateAroundLocal_Injected"], 2, false, |e, vm, a| rotate_local(e, vm, &a[0], &a[1], &a[2], true));
    on(vm, e, T, &["INTERNAL_CALL_RotateAroundLocal"], 3, true, |e, vm, a| rotate_local(e, vm, &a[0], &a[1], &a[2], true));
    // Editor inspector hint only.
    on(vm, e, T, &["SetLocalEulerHint_Injected"], 1, false, |_, _, _| Ok(None));
    on(vm, e, T, &["GetRotationOrderInternal"], 0, false, |e, _, a| {
        let tr = id(e, &a[0])?;
        Ok(Some(Value::I32(*state()?.rotation_orders.get(&tr).unwrap_or(&4))))
    });
    on(vm, e, T, &["SetRotationOrderInternal"], 1, false, |e, _, a| {
        let tr = id(e, &a[0])?;
        state()?.rotation_orders.insert(tr, a[1].as_i32()?);
        Ok(None)
    });
    on(vm, e, T, &["IsNonUniformScaleTransform"], 0, false, |e, _, a| {
        let tr = id(e, &a[0])?;
        let s = e.world()?.lossy_scale(tr)?.abs();
        let (lo, hi) = (s.min_element(), s.max_element());
        Ok(boolean(hi - lo > 1e-5 * hi.max(1.0)))
    });
    on(vm, e, T, &["SendTransformChangedScale"], 0, false, |e, _, a| {
        let tr = id(e, &a[0])?;
        e.world()?.mark_changed(tr);
        Ok(None)
    });
    on(vm, e, T, &["get_hierarchyCount", "internal_getHierarchyCount"], 0, false, |e, _, a| {
        let tr = id(e, &a[0])?;
        Ok(Some(Value::I32(hierarchy_count(e, tr)?)))
    });
    on(vm, e, T, &["get_hierarchyCapacity", "internal_getHierarchyCapacity"], 0, false, |e, _, a| {
        let tr = id(e, &a[0])?;
        let count = hierarchy_count(e, tr)?;
        Ok(Some(Value::I32(state()?.hierarchy_capacity.get(&tr).copied().unwrap_or(count).max(count))))
    });
    on(vm, e, T, &["set_hierarchyCapacity", "internal_setHierarchyCapacity"], 1, false, |e, _, a| {
        let tr = id(e, &a[0])?;
        state()?.hierarchy_capacity.insert(tr, a[1].as_i32()?);
        Ok(None)
    });

    // ---- Matrix4x4 ----
    const MX: &str = "UnityEngine.Matrix4x4";
    on(vm, e, MX, &["Frustum_Injected", "INTERNAL_CALL_FrustumInternal"], 7, true, |e, vm, a| {
        let f: Vec<f32> = a[..6].iter().map(f32_arg).collect::<R<_>>()?;
        e.layouts.put_mat4(vm, &a[6], frustum(f[0], f[1], f[2], f[3], f[4], f[5]))?;
        Ok(None)
    });
    // LookAt: the transform of an object at `from` facing `to`.
    on(vm, e, MX, &["LookAt_Injected", "INTERNAL_CALL_LookAt"], 4, true, |e, vm, a| {
        let from = e.layouts.vec3(vm, &a[0])?;
        let to = e.layouts.vec3(vm, &a[1])?;
        let up = e.layouts.vec3(vm, &a[2])?;
        let dir = to - from;
        let q = if dir.length_squared() > 1e-12 { look_rotation(dir, up) } else { Quat::IDENTITY };
        e.layouts.put_mat4(vm, &a[3], Mat4::from_rotation_translation(q, from))?;
        Ok(None)
    });
    on(vm, e, MX, &["INTERNAL_CALL_Invert"], 2, true, |e, vm, a| {
        let m = e.layouts.mat4(vm, &a[0])?;
        let det = m.determinant();
        let ok = det.abs() > f32::EPSILON && det.is_finite();
        e.layouts.put_mat4(vm, &a[1], if ok { m.inverse() } else { Mat4::ZERO })?;
        Ok(boolean(ok))
    });
    on(vm, e, MX, &["Inverse3DAffine_Injected"], 2, true, |e, vm, a| {
        let m = e.layouts.mat4(vm, &a[0])?;
        let affine = glam::Affine3A::from_mat4(m);
        let det = affine.matrix3.determinant();
        let ok = det.abs() > f32::EPSILON && det.is_finite();
        e.layouts.put_mat4(vm, &a[1], if ok { Mat4::from(affine.inverse()) } else { Mat4::ZERO })?;
        Ok(boolean(ok))
    });
    on(vm, e, MX, &["IsIdentity_Injected"], 1, true, |e, vm, a| Ok(boolean(e.layouts.mat4(vm, &a[0])? == Mat4::IDENTITY)));
    on(vm, e, MX, &["get_isIdentity"], 0, false, |e, vm, a| Ok(boolean(e.layouts.mat4(vm, &a[0])? == Mat4::IDENTITY)));
    on(vm, e, MX, &["ValidTRS_Injected"], 1, true, |e, vm, a| Ok(boolean(valid_trs(e.layouts.mat4(vm, &a[0])?))));
    on(vm, e, MX, &["ValidTRS"], 0, false, |e, vm, a| Ok(boolean(valid_trs(e.layouts.mat4(vm, &a[0])?))));
    on(vm, e, MX, &["DecomposeProjection_Injected"], 2, true, |e, vm, a| {
        let m = e.layouts.mat4(vm, &a[0])?;
        put_planes(vm, &a[1], decompose_projection(m))?;
        Ok(None)
    });
    on(vm, e, MX, &["INTERNAL_get_decomposeProjection"], 1, false, |e, vm, a| {
        let m = e.layouts.mat4(vm, &a[0])?;
        put_planes(vm, &a[1], decompose_projection(m))?;
        Ok(None)
    });

    // ---- Quaternion (2017: radians) ----
    on(vm, e, "UnityEngine.Quaternion", &["INTERNAL_CALL_AxisAngle"], 3, true, |e, vm, a| {
        let axis = e.layouts.vec3(vm, &a[0])?.normalize_or_zero();
        e.layouts.put_quat(vm, &a[2], Quat::from_axis_angle(axis, f32_arg(&a[1])?))?;
        Ok(None)
    });

    // ---- Random (2017 out-parameter forms) ----
    const RA: &str = "UnityEngine.Random";
    on(vm, e, RA, &["INTERNAL_get_state"], 1, true, |e, vm, a| {
        let st = e.settings()?.random;
        let v = e.layouts.make(vm, "UnityEngine.Random+State", &st.map(|x| x as i32 as f32))?;
        put(vm, &a[0], v)?;
        Ok(None)
    });
    on(vm, e, RA, &["INTERNAL_set_state"], 1, true, |e, vm, a| {
        let c = e.layouts.read(vm, "UnityEngine.Random+State", &a[0])?;
        e.settings()?.random = [c[0] as i32 as u32, c[1] as i32 as u32, c[2] as i32 as u32, c[3] as i32 as u32];
        Ok(None)
    });

    // ---- Screen: no orientation sensor, cut-out or brightness control ----
    const S: &str = "UnityEngine.Screen";
    on(vm, e, S, &["IsOrientationEnabled"], 1, true, |_, _, a| Ok(boolean(*state()?.orientations.get(&a[0].as_i32()?).unwrap_or(&true))));
    on(vm, e, S, &["SetOrientationEnabled"], 2, true, |_, _, a| {
        state()?.orientations.insert(a[0].as_i32()?, bool_arg(&a[1])?);
        Ok(None)
    });
    on(vm, e, S, &["get_brightness"], 0, true, |_, _, _| Ok(Some(Value::F32(state()?.brightness.unwrap_or(1.0)))));
    on(vm, e, S, &["set_brightness"], 1, true, |_, _, a| {
        state()?.brightness = Some(f32_arg(&a[0])?.clamp(0.0, 1.0));
        Ok(None)
    });
    on(vm, e, S, &["get_cutouts"], 0, true, |e, vm, _| {
        let ty = e.managed_type(vm, "UnityEngine.Rect")?;
        Ok(Some(Value::Object(vm.new_array(ty, Vec::new())?)))
    });
    on(vm, e, S, &["get_safeArea_Injected"], 1, true, |e, vm, a| {
        let [w, h] = e.screen.lock().map(|s| *s).unwrap_or([1280, 720]);
        e.layouts.put_rect(vm, &a[0], [0.0, 0.0, w as f32, h as f32])?;
        Ok(None)
    });

    // ---- Time ----
    const TI: &str = "UnityEngine.Time";
    on(vm, e, TI, &["get_maximumParticleDeltaTime"], 0, true, |e, _, _| Ok(Some(Value::F32(e.clock()?.particle_delta()))));
    on(vm, e, TI, &["set_maximumParticleDeltaTime"], 1, true, |e, _, a| {
        e.clock.lock().map_err(|_| crate::native::host("clock"))?.set_particle_delta(f32_arg(&a[0])?)?;
        Ok(None)
    });

    // ---- QualitySettings ----
    const Q: &str = "UnityEngine.QualitySettings";
    // The built-in render pipeline: no per-level pipeline asset.
    on(vm, e, Q, &["InternalGetRenderPipelineAssetAt"], 1, true, |_, _, _| Ok(Some(Value::Null)));
}

fn dont_destroy(e: &Engine, target: &Value) -> R<Option<Value>> {
    let mut w = e.world()?;
    let oid = w.id(target)?;
    let Ok(go) = w.owner(oid) else { return Ok(None) };
    let mut root = go;
    while let Some(p) = w.tr(w.transform_of(root)?)?.parent {
        root = w.tr(p)?.go;
    }
    let scene = w.go(root)?.scene;
    if scene == world::PERSISTENT_SCENE {
        return Ok(None);
    }
    if let Some(r) = w.roots_mut(scene) {
        r.retain(|&g| g != root);
    }
    w.persistent_roots.push(root);
    w.set_scene_recursive(root, world::PERSISTENT_SCENE)?;
    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rotation_orders_round_trip_and_default_matches_unity_euler() {
        let e = Vec3::new(30.0, 40.0, 50.0);
        for order in 0..6 {
            let back = to_euler(from_euler(e, order), order);
            assert!((back - e).abs().max_element() < 1e-3, "order {order}: {back:?}");
        }
        // Unity's default order (ZXY) is Ry * Rx * Rz.
        let q = Quat::from_rotation_y(40f32.to_radians()) * Quat::from_rotation_x(30f32.to_radians()) * Quat::from_rotation_z(50f32.to_radians());
        assert!(from_euler(e, 4).abs_diff_eq(q, 1e-5));
    }

    #[test]
    fn projection_decomposes_into_its_frustum_planes() {
        let p = decompose_projection(frustum(-1.0, 2.0, -0.5, 1.5, 0.3, 50.0));
        for (got, want) in p.iter().zip([-1.0, 2.0, -0.5, 1.5, 0.3, 50.0]) {
            assert!((got - want).abs() < 1e-3, "{p:?}");
        }
        let o = decompose_projection(Mat4::orthographic_rh_gl(-4.0, 4.0, -3.0, 3.0, 0.1, 20.0));
        for (got, want) in o.iter().zip([-4.0, 4.0, -3.0, 3.0, 0.1, 20.0]) {
            assert!((got - want).abs() < 1e-3, "{o:?}");
        }
        assert!(valid_trs(Mat4::from_scale_rotation_translation(Vec3::new(1.0, 2.0, 3.0), Quat::from_rotation_y(0.7), Vec3::X)));
        assert!(!valid_trs(Mat4::from_cols(Vec4::X, Vec4::new(1.0, 1.0, 0.0, 0.0), Vec4::Z, Vec4::W)));
    }
}
