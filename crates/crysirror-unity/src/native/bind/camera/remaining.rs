// SPDX-License-Identifier: MPL-2.0
//! The remaining Camera internal calls: physical-camera lens math, stereo
//! matrices without an XR device, motion state, OnMouse picking raycasts,
//! legacy (2017) forms and plain settings.
//!
//! Without XR the stereo eyes are the mono camera (see GetStereoViewMatrix);
//! explicitly set stereo matrices are kept and returned until reset. The
//! previous view-projection matrix and camera velocity are those observed
//! when the property was last read in an earlier frame.
use super::*;
use crate::native::math::{bool_arg, boolean, f32_arg, put};
use glam::Vec2;
use std::collections::HashMap;
use std::sync::Mutex;

#[derive(Default)]
struct Motion {
    frame: i32,
    view_projection: Mat4,
    previous: Mat4,
    position: Vec3,
    velocity: Vec3,
}

#[derive(Default)]
struct State {
    stereo_view: HashMap<i32, [Mat4; 2]>,
    stereo_projection: HashMap<i32, [Mat4; 2]>,
    motion: HashMap<i32, Motion>,
    layer_cull: HashMap<i32, Vec<f32>>,
}

fn state() -> R<std::sync::MutexGuard<'static, State>> {
    static STATE: std::sync::OnceLock<Mutex<State>> = std::sync::OnceLock::new();
    STATE.get_or_init(Default::default).lock().map_err(|_| host("camera state lock"))
}

/// Vertical field of view (degrees) of a focal length over a sensor size (mm).
fn focal_to_fov(focal: f32, sensor: f32) -> f32 {
    (2.0 * (sensor / (2.0 * focal)).atan()).to_degrees()
}

fn fov_to_focal(fov: f32, sensor: f32) -> f32 {
    sensor * 0.5 / (fov.to_radians() * 0.5).tan()
}

fn horizontal_to_vertical(h: f32, aspect: f32) -> f32 {
    (2.0 * ((h.to_radians() * 0.5).tan() / aspect).atan()).to_degrees()
}

fn vertical_to_horizontal(v: f32, aspect: f32) -> f32 {
    (2.0 * ((v.to_radians() * 0.5).tan() * aspect).atan()).to_degrees()
}

/// Off-axis projection of a physical lens: the sensor rectangle fitted to
/// `aspect` by `gate` (None 0, Vertical 1, Horizontal 2, Fill 3, Overscan 4),
/// shifted by `shift` (in sensor fractions).
fn physical_projection(focal: f32, sensor: Vec2, shift: Vec2, near: f32, far: f32, aspect: f32, gate: i32) -> Mat4 {
    let sensor_aspect = sensor.x / sensor.y;
    let (w, h) = match gate {
        1 => (sensor.y * aspect, sensor.y),
        2 => (sensor.x, sensor.x / aspect),
        3 => if aspect > sensor_aspect { (sensor.x, sensor.x / aspect) } else { (sensor.y * aspect, sensor.y) },
        4 => if aspect > sensor_aspect { (sensor.y * aspect, sensor.y) } else { (sensor.x, sensor.x / aspect) },
        _ => (sensor.x, sensor.y),
    };
    let scale = near / focal;
    let (half_w, half_h) = (w * 0.5 * scale, h * 0.5 * scale);
    let (ox, oy) = (shift.x * w * scale, shift.y * h * scale);
    let (l, r, b, t) = (-half_w + ox, half_w + ox, -half_h + oy, half_h + oy);
    Mat4::from_cols(
        Vec4::new(2.0 * near / (r - l), 0.0, 0.0, 0.0),
        Vec4::new(0.0, 2.0 * near / (t - b), 0.0, 0.0),
        Vec4::new((r + l) / (r - l), (t + b) / (t - b), -(far + near) / (far - near), -1.0),
        Vec4::new(0.0, 0.0, -2.0 * far * near / (far - near), 0.0),
    )
}

fn camera_id(e: &Engine, v: &Value) -> R<i32> {
    e.world()?.id(v)
}

fn aspect(e: &Engine, id: i32) -> R<f32> {
    let v = view(e, id)?;
    Ok(props::get_num(e, id, "crysirror.aspect", f64::from(v.pixel[2] / v.pixel[3].max(1.0)))? as f32)
}

/// Update and read the per-frame motion record of a camera.
fn motion(e: &Engine, id: i32) -> R<(Mat4, Vec3)> {
    let frame = e.clock()?.frame;
    let v = view(e, id)?;
    let vp = v.projection * v.world_to_camera;
    let position = { let w = e.world()?; let tr = w.transform_of(w.owner(id)?)?; w.world_position(tr)? };
    let dt = e.clock()?.delta.max(1e-6) as f32;
    let mut s = state()?;
    let m = s.motion.entry(id).or_insert_with(|| Motion { frame, view_projection: vp, previous: vp, position, velocity: Vec3::ZERO });
    if m.frame != frame {
        m.previous = m.view_projection;
        m.velocity = (position - m.position) / dt;
        m.frame = frame;
    }
    m.view_projection = vp;
    m.position = position;
    Ok((m.previous, m.velocity))
}

fn raycast_try(e: &Engine, vm: &mut Runtime, r: &Value, distance: &Value, mask: &Value, two_d: bool) -> R<Option<Value>> {
    // Ray contains two nested Vector3 values, not six scalar fields.
    let (origin, direction) = crate::native::bind::physics::ray(e, vm, r)?;
    if direction.length_squared() == 0. || !direction.is_finite() {
        return Ok(Some(Value::Null));
    }
    let distance = f32_arg(distance)?;
    let mask = mask.as_i32()?;
    let hit = if two_d {
        crate::native::bind::physics2d::first_hit(e, origin, direction, distance, mask)?
    } else {
        crate::native::bind::physics::first_hit(e, vm, origin, direction.normalize_or_zero(), distance, mask)?
    };
    let w = e.world()?;
    Ok(Some(w.wrapper_opt(hit.and_then(|c| w.owner(c).ok()))))
}

pub(super) fn stereo_get(e: &Engine, vm: &mut Runtime, id: i32, projection: bool) -> R<[Mat4; 2]> {
    let stored = { let s = state()?; if projection { s.stereo_projection.get(&id).copied() } else { s.stereo_view.get(&id).copied() } };
    if let Some(m) = stored {
        return Ok(m);
    }
    let v = view(e, id)?;
    if projection {
        return Ok([v.projection; 2]);
    }
    let sep = props::get_num(e, id, "m_StereoSeparation", 0.022)? as f32;
    let _ = vm;
    let eye = |sign: f32| Mat4::from_translation(Vec3::new(-sign * sep * 0.5, 0.0, 0.0)) * v.world_to_camera;
    Ok([eye(-1.0), eye(1.0)])
}

fn matrix_array(e: &Engine, vm: &mut Runtime, m: [Mat4; 2]) -> R<Option<Value>> {
    let ty = e.managed_type(vm, "UnityEngine.Matrix4x4")?;
    let values = m.iter().map(|m| e.layouts.make(vm, "UnityEngine.Matrix4x4", &m.to_cols_array())).collect::<R<Vec<_>>>()?;
    Ok(Some(Value::Object(vm.new_array(ty, values)?)))
}

pub(super) fn install(vm: &mut Runtime, e: &Shared) {
    install_misc(vm, e);
    // ---- Physical camera ----
    for names in [&["FocalLengthToFieldOfView", "FocalLengthToFOV"][..]] {
        on(vm, e, C, names, 2, true, |_, _, a| Ok(Some(Value::F32(focal_to_fov(f32_arg(&a[0])?, f32_arg(&a[1])?)))));
    }
    on(vm, e, C, &["FieldOfViewToFocalLength", "FOVToFocalLength"], 2, true, |_, _, a| Ok(Some(Value::F32(fov_to_focal(f32_arg(&a[0])?, f32_arg(&a[1])?)))));
    on(vm, e, C, &["HorizontalToVerticalFieldOfView"], 2, true, |_, _, a| Ok(Some(Value::F32(horizontal_to_vertical(f32_arg(&a[0])?, f32_arg(&a[1])?)))));
    on(vm, e, C, &["VerticalToHorizontalFieldOfView"], 2, true, |_, _, a| Ok(Some(Value::F32(vertical_to_horizontal(f32_arg(&a[0])?, f32_arg(&a[1])?)))));
    table(vm, e, C, &[
        ("gateFit", "m_GateFitMode", P::Int(2)),
        ("hdr", "m_HDR", P::Bool(false)),
        ("allowDynamicResolution", "m_AllowDynamicResolution", P::Bool(false)),
        ("clearStencilAfterLightingPass", "crysirror.clearStencilAfterLightingPass", P::Bool(false)),
        ("stereoSeparation", "m_StereoSeparation", P::Float(0.022)),
        ("stereoConvergence", "m_StereoConvergence", P::Float(10.0)),
        ("stereoMirrorMode", "crysirror.stereoMirrorMode", P::Bool(false)),
        ("transparencySortAxis", "crysirror.transparencySortAxis", P::Vec3([0.0, 0.0, 1.0])),
    ]);
    on(vm, e, C, &["get_focalLength"], 0, false, |e, _, a| {
        let id = camera_id(e, &a[0])?;
        let fov = props::get_num(e, id, "field of view", 60.0)? as f32;
        let sensor = props::get_floats(e, id, "m_SensorSize", &[36.0, 24.0])?;
        Ok(Some(Value::F32(props::get_num(e, id, "m_FocalLength", f64::from(fov_to_focal(fov, sensor[1])))? as f32)))
    });
    // Setting the focal length sets the vertical field of view it implies.
    on(vm, e, C, &["set_focalLength"], 1, false, |e, _, a| {
        let id = camera_id(e, &a[0])?;
        let focal = f32_arg(&a[1])?.max(1e-4);
        let sensor = props::get_floats(e, id, "m_SensorSize", &[36.0, 24.0])?;
        let fov = focal_to_fov(focal, sensor[1]);
        props::update_fields(e, id, |f| {
            props::set_field(f, "m_FocalLength", crate::managed::Value::Float(f64::from(focal)));
            props::set_field(f, "field of view", crate::managed::Value::Float(f64::from(fov)));
        })?;
        Ok(None)
    });
    on(vm, e, C, &["GetGateFittedFieldOfView"], 0, false, |e, _, a| {
        let id = camera_id(e, &a[0])?;
        let sensor = props::get_floats(e, id, "m_SensorSize", &[36.0, 24.0])?;
        let fov = props::get_num(e, id, "field of view", 60.0)? as f32;
        let focal = props::get_num(e, id, "m_FocalLength", f64::from(fov_to_focal(fov, sensor[1])))? as f32;
        let aspect = aspect(e, id)?;
        let gate = props::get_num(e, id, "m_GateFitMode", 2.0)? as i32;
        let m = physical_projection(focal, Vec2::new(sensor[0], sensor[1]), Vec2::ZERO, 1.0, 2.0, aspect, gate);
        Ok(Some(Value::F32((2.0 * (1.0 / m.y_axis.y).atan()).to_degrees())))
    });
    on(vm, e, C, &["GetGateFittedLensShift_Injected"], 1, false, |e, vm, a| {
        let id = camera_id(e, &a[0])?;
        let s = props::get_floats(e, id, "m_LensShift", &[0.0, 0.0])?;
        e.layouts.put_vec2(vm, &a[1], Vec2::new(s[0], s[1]))?;
        Ok(None)
    });
    on(vm, e, C, &["CalculateProjectionMatrixFromPhysicalPropertiesInternal_Injected"], 8, true, |e, vm, a| {
        let focal = f32_arg(&a[1])?.max(1e-4);
        let sensor = e.layouts.vec2(vm, &a[2])?;
        let shift = e.layouts.vec2(vm, &a[3])?;
        let (near, far, aspect, gate) = (f32_arg(&a[4])?, f32_arg(&a[5])?, f32_arg(&a[6])?, a[7].as_i32()?);
        e.layouts.put_mat4(vm, &a[0], physical_projection(focal, sensor, shift, near, far, aspect, gate))?;
        Ok(None)
    });
    // ProjectionMatrixMode: Explicit 0, Implicit 1, PhysicalPropertiesBased 2.
    on(vm, e, C, &["get_projectionMatrixMode"], 0, false, |e, _, a| {
        let id = camera_id(e, &a[0])?;
        let (f, _) = props::component_fields(e, id)?;
        let mode = if props::field(&f, "crysirror.projection").is_some() { 0 } else if f.int("m_projectionMatrixMode").unwrap_or(1) == 2 { 2 } else { 1 };
        Ok(Some(Value::I32(mode)))
    });
    on(vm, e, C, &["GetFrustumPlaneSizeAt_Injected"], 2, false, |e, vm, a| {
        let id = camera_id(e, &a[0])?;
        let d = f32_arg(&a[1])?;
        let v = view(e, id)?;
        // Half extents from the projection's scale terms (perspective or ortho).
        let p = v.projection;
        let size = if p.w_axis.w == 1.0 { Vec2::new(2.0 / p.x_axis.x, 2.0 / p.y_axis.y) } else { Vec2::new(2.0 * d / p.x_axis.x, 2.0 * d / p.y_axis.y) };
        e.layouts.put_vec2(vm, &a[2], size)?;
        Ok(None)
    });

    // ---- Stereo without an XR device ----
    on(vm, e, C, &["GetStereoViewMatrices"], 0, false, |e, vm, a| { let id = camera_id(e, &a[0])?; let m = stereo_get(e, vm, id, false)?; matrix_array(e, vm, m) });
    on(vm, e, C, &["GetStereoProjectionMatrices"], 0, false, |e, vm, a| { let id = camera_id(e, &a[0])?; let m = stereo_get(e, vm, id, true)?; matrix_array(e, vm, m) });
    for (name, projection) in [("INTERNAL_CALL_GetStereoViewMatrix", false), ("INTERNAL_CALL_GetStereoProjectionMatrix", true)] {
        on(vm, e, C, &[name], 3, true, move |e, vm, a| {
            let id = camera_id(e, &a[0])?;
            let eye = (a[1].as_i32()? == 1) as usize;
            let m = stereo_get(e, vm, id, projection)?[eye];
            e.layouts.put_mat4(vm, &a[2], m)?;
            Ok(None)
        });
    }
    on(vm, e, C, &["GetStereoNonJitteredProjectionMatrix_Injected"], 2, false, |e, vm, a| {
        let id = camera_id(e, &a[0])?;
        let eye = (a[1].as_i32()? == 1) as usize;
        let m = stereo_get(e, vm, id, true)?[eye];
        e.layouts.put_mat4(vm, &a[2], m)?;
        Ok(None)
    });
    let set_one = |e: &Engine, vm: &mut Runtime, this: &Value, eye: &Value, m: &Value, projection: bool| -> R<Option<Value>> {
        let id = camera_id(e, this)?;
        let eye = (eye.as_i32()? == 1) as usize;
        let m = e.layouts.mat4(vm, m)?;
        let mut current = stereo_get(e, vm, id, projection)?;
        current[eye] = m;
        let mut s = state()?;
        if projection { s.stereo_projection.insert(id, current); } else { s.stereo_view.insert(id, current); }
        Ok(None)
    };
    on(vm, e, C, &["SetStereoViewMatrix_Injected"], 2, false, move |e, vm, a| set_one(e, vm, &a[0], &a[1], &a[2], false));
    on(vm, e, C, &["INTERNAL_CALL_SetStereoViewMatrix"], 3, true, move |e, vm, a| set_one(e, vm, &a[0], &a[1], &a[2], false));
    on(vm, e, C, &["SetStereoProjectionMatrix_Injected"], 2, false, move |e, vm, a| set_one(e, vm, &a[0], &a[1], &a[2], true));
    on(vm, e, C, &["INTERNAL_CALL_SetStereoProjectionMatrix"], 3, true, move |e, vm, a| set_one(e, vm, &a[0], &a[1], &a[2], true));
    let set_both = |e: &Engine, vm: &mut Runtime, this: &Value, l: &Value, r: &Value, projection: bool| -> R<Option<Value>> {
        let id = camera_id(e, this)?;
        let pair = [e.layouts.mat4(vm, l)?, e.layouts.mat4(vm, r)?];
        let mut s = state()?;
        if projection { s.stereo_projection.insert(id, pair); } else { s.stereo_view.insert(id, pair); }
        Ok(None)
    };
    on(vm, e, C, &["INTERNAL_CALL_SetStereoViewMatrices"], 3, true, move |e, vm, a| set_both(e, vm, &a[0], &a[1], &a[2], false));
    on(vm, e, C, &["INTERNAL_CALL_SetStereoProjectionMatrices"], 3, true, move |e, vm, a| set_both(e, vm, &a[0], &a[1], &a[2], true));
    on(vm, e, C, &["ResetStereoViewMatrices"], 0, false, |e, _, a| { let id = camera_id(e, &a[0])?; state()?.stereo_view.remove(&id); Ok(None) });
    on(vm, e, C, &["ResetStereoProjectionMatrices"], 0, false, |e, _, a| { let id = camera_id(e, &a[0])?; state()?.stereo_projection.remove(&id); Ok(None) });
    on(vm, e, C, &["CopyStereoDeviceProjectionMatrixToNonJittered"], 1, false, |_, _, _| Ok(None));
    on(vm, e, C, &["get_areVRStereoViewMatricesWithinSingleCullTolerance"], 0, false, |_, _, _| Ok(boolean(false)));

    // ---- Motion ----
    on(vm, e, C, &["get_previousViewProjectionMatrix_Injected", "INTERNAL_get_previousViewProjectionMatrix"], 1, false, |e, vm, a| {
        let id = camera_id(e, &a[0])?;
        let (previous, _) = motion(e, id)?;
        e.layouts.put_mat4(vm, &a[1], previous)?;
        Ok(None)
    });
    on(vm, e, C, &["get_velocity_Injected", "INTERNAL_get_velocity"], 1, false, |e, vm, a| {
        let id = camera_id(e, &a[0])?;
        let velocity = if sorting_2017::active(e) {
            super::culling_2017::camera_velocity(e, id)?
        } else {
            motion(e, id)?.1
        };
        e.layouts.put_vec3(vm, &a[1], velocity)?;
        Ok(None)
    });

    // ---- OnMouse picking ----
    // 2017 static Camera internal call, 2018 Camera instance call,
    // 2019 static InputLegacyModule helper. In each case a[0] is the camera.
    for (injected, legacy, two_d) in [
        ("RaycastTry_Injected", "INTERNAL_CALL_RaycastTry", false),
        ("RaycastTry2D_Injected", "INTERNAL_CALL_RaycastTry2D", true),
    ] {
        for (ty, name, arity, is_static) in [
            (C, legacy, 4, true),
            (C, injected, 3, false),
            ("UnityEngine.CameraRaycastHelper", injected, 4, true),
        ] {
            on(vm, e, ty, &[name], arity, is_static, move |e, vm, a| {
                camera_id(e, &a[0])?;
                raycast_try(e, vm, &a[1], &a[2], &a[3], two_d)
            });
        }
    }

    // ---- Legacy (2017) forms ----
    on(vm, e, C, &["INTERNAL_CALL_ResetAspect"], 1, true, |e, _, a| {
        let id = camera_id(e, &a[0])?;
        props::update_fields(e, id, |f| reset_override(f,"crysirror.aspect"))?;
        Ok(None)
    });
    on(vm, e, C, &["INTERNAL_CALL_ResetCullingMatrix"], 1, true, |e, _, a| {
        let id = camera_id(e, &a[0])?;
        props::update_fields(e, id, |f| reset_override(f,"crysirror.culling"))?;
        Ok(None)
    });
    on(vm, e, C, &["INTERNAL_set_cullingMatrix"], 1, false, |e, vm, a| {
        let id = camera_id(e, &a[0])?;
        let m = e.layouts.mat4(vm, &a[1])?;
        props::update_fields(e, id, |f| props::set_field(f, "crysirror.culling", crate::managed::Value::Floats(m.to_cols_array().to_vec())))?;
        Ok(None)
    });
    on(vm, e, C, &["INTERNAL_get_cullingMatrix"], 1, false, |e, vm, a| {
        let id = camera_id(e, &a[0])?;
        let (f, _) = props::component_fields(e, id)?;
        let v = view(e, id)?;
        let m = props::floats(props::field(&f, "crysirror.culling"), 16).map_or(v.projection * v.world_to_camera, |c| Mat4::from_cols_slice(&c[..16]));
        e.layouts.put_mat4(vm, &a[1], m)?;
        Ok(None)
    });
    on(vm, e, C, &["INTERNAL_CALL_ResetReplacementShader"], 1, true, |_, _, _| Ok(None));
    on(vm, e, C, &["INTERNAL_CALL_CalculateFrustumCornersInternal"], 5, true, |e, vm, a| {
        let id = camera_id(e, &a[0])?;
        let r = e.layouts.rect(vm, &a[1])?;
        let z = f32_arg(&a[2])?;
        let inv = view(e, id)?.projection.inverse();
        let corner = |x: f32, y: f32| {
            let (nx, ny) = (x * 2.0 - 1.0, y * 2.0 - 1.0);
            let near = inv * Vec4::new(nx, ny, -1.0, 1.0);
            let far = inv * Vec4::new(nx, ny, 1.0, 1.0);
            let (near, far) = (near.truncate() / near.w, far.truncate() / far.w);
            let dir = far - near;
            let t = if dir.z.abs() < 1e-12 { 0.0 } else { (-z - near.z) / dir.z };
            let p = near + dir * t;
            Vec3::new(p.x, p.y, -p.z)
        };
        let corners = [corner(r[0], r[1]), corner(r[0], r[1] + r[3]), corner(r[0] + r[2], r[1] + r[3]), corner(r[0] + r[2], r[1])];
        if a[4].is_null() {
            return Err(host("CalculateFrustumCorners requires a Vector3[4] buffer"));
        }
        let array = a[4].as_object()?;
        for (index, c) in corners.into_iter().enumerate() {
            let v = e.layouts.new_vec3(vm, c)?;
            vm.write_byref(&crysirror_dotnet::clr::value::ManagedByRef::ArrayElement { array, index }, v)?;
        }
        Ok(None)
    });

    // ---- Settings and state ----
    let get_cull = |e: &Engine, vm: &mut Runtime, this: &Value| -> R<Option<Value>> {
        let id = camera_id(e, this)?;
        let values = if sorting_2017::active(e) {
            super::culling_2017::layer_values(e, id)?.to_vec()
        } else {
            state()?.layer_cull.get(&id).cloned().unwrap_or_else(|| vec![0.0; 32])
        };
        let ty = vm.builtin("System.Single");
        Ok(Some(Value::Object(vm.new_array(ty, values.into_iter().map(Value::F32).collect())?)))
    };
    on(vm, e, C, &["get_layerCullDistances", "GetLayerCullDistances"], 0, false, move |e, vm, a| get_cull(e, vm, &a[0]));
    on(vm, e, C, &["set_layerCullDistances", "SetLayerCullDistances"], 1, false, |e, vm, a| {
        let id = camera_id(e, &a[0])?;
        if sorting_2017::active(e) {
            return super::culling_2017::set_layer_values(e, vm, id, &a[1]).map(|_| None);
        }
        let mut values = if a[1].is_null() { Vec::new() } else { vm.array_values(&a[1])?.iter().map(f32_arg).collect::<R<Vec<_>>>()? };
        values.resize(32, 0.0);
        state()?.layer_cull.insert(id, values);
        Ok(None)
    });
    on(vm, e, C, &["get_overrideSceneCullingMask"], 0, false, |e, _, a| {
        let id = camera_id(e, &a[0])?;
        let value = props::with_fields(e, id, |f, _| override_scene_mask(f))?;
        Ok(Some(Value::I64(value)))
    });
    on(vm, e, C, &["set_overrideSceneCullingMask"], 1, false, |e, _, a| {
        let id = camera_id(e, &a[0])?;
        let v = match &a[1] { Value::I64(v) => *v as u64, v => v.as_i32()? as u32 as u64 };
        props::update_fields(e, id, |f| props::set_field(f, "crysirror.overrideSceneCullingMask", crate::managed::Value::Int(v as i64)))?;
        Ok(None)
    });
    if e.since(2020, 1) {
        on(vm, e, C, &["get_sceneCullingMask"], 0, false, |e, _, a| {
            let id = camera_id(e, &a[0])?;
            let mask = props::with_fields(e, id, |f, _| scene_mask(e, f))?;
            Ok(Some(Value::I64(mask as i64)))
        });
    }
    // TransparencySortMode.Default with the default axis.
    on(vm, e, C, &["ResetTransparencySortSettings"], 0, false, |e, _, a| {
        let id = camera_id(e, &a[0])?;
        props::update_fields(e, id, |f| {reset_override(f,"crysirror.transparencySortMode");reset_override(f,"crysirror.transparencySortAxis");})?;
        Ok(None)
    });
    // Camera.current is set only while a camera renders.
    on(vm, e, C, &["SetupCurrent"], 1, true, |e, _, a| {
        let id=e.world()?.try_id(&a[0]);
        e.gfx()?.cameras.current=id;
        Ok(None)
    });
    on(vm, e, C, &["get_activeTexture"], 0, false, |e, vm, a| {
        let id = camera_id(e, &a[0])?;
        Ok(Some(props::get_object(e, vm, id, "m_TargetTexture")?))
    });
    on(vm, e, C, &["RenderDontRestore"], 0, false, |e, vm, a| {
        let id = camera_id(e, &a[0])?;
        crate::native::bind::srp::render_camera(e, vm, id)?;
        Ok(None)
    });
    let _ = (bool_arg, put);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lens_conversions_match_the_pinhole_model() {
        // A 50 mm lens on a 24 mm-high sensor sees about 26.99 degrees.
        assert!((focal_to_fov(50.0, 24.0) - 26.991).abs() < 1e-2);
        assert!((fov_to_focal(focal_to_fov(35.0, 24.0), 24.0) - 35.0).abs() < 1e-3);
        let h = vertical_to_horizontal(60.0, 16.0 / 9.0);
        assert!((horizontal_to_vertical(h, 16.0 / 9.0) - 60.0).abs() < 1e-3);
    }

    #[test]
    fn unshifted_physical_projection_is_the_symmetric_frustum() {
        let m = physical_projection(50.0, Vec2::new(36.0, 24.0), Vec2::ZERO, 0.3, 100.0, 1.5, 0);
        let fov = focal_to_fov(50.0, 24.0).to_radians();
        let reference = Mat4::perspective_rh_gl(fov, 1.5, 0.3, 100.0);
        assert!(m.abs_diff_eq(reference, 1e-4), "{m:?} vs {reference:?}");
    }
}

/// Defaults, scene override, cubemap rendering and editor-side queries.
fn install_misc(vm: &mut Runtime, e: &Shared) {
    fn me(e: &Engine, a: &[Value]) -> R<i32> {
        e.world()?.id(&a[0])
    }
    on(vm, e, C, &["GetCameraBufferWarnings"], 0, false, |_, vm, _| {
        let ty = vm.builtin("System.String");
        Ok(Some(Value::Object(vm.new_array(ty, Vec::new())?)))
    });
    on(vm, e, C, &["INTERNAL_CALL_ResetFieldOfView"], 1, true, |e, _, a| {
        let id = me(e, a)?;
        props::update_fields(e, id, |f| props::set_field(f, "field of view", crate::managed::Value::Float(60.0)))?;
        Ok(None)
    });
    // Camera.Reset: the component's default settings.
    on(vm, e, C, &["Reset"], 0, false, |e, _, a| {
        use crate::managed::Value as F;
        let id = me(e, a)?;
        props::update_fields(e, id, |f| {
            for (k, v) in [
                ("field of view", F::Float(60.0)),
                ("near clip plane", F::Float(0.3)),
                ("far clip plane", F::Float(1000.0)),
                ("orthographic", F::Bool(false)),
                ("orthographic size", F::Float(5.0)),
                ("m_Depth", F::Float(0.0)),
                ("m_ClearFlags", F::Int(1)),
                ("m_BackGroundColor", F::Floats(vec![0.192_156_9, 0.301_960_8, 0.474_509_8, 0.0])),
                ("m_NormalizedViewPortRect", F::Floats(vec![0.0, 0.0, 1.0, 1.0])),
                ("m_CullingMask", F::Int(-1)),
            ] {
                props::set_field(f, k, v);
            }
            f.0.retain(|(k, _)| k != "crysirror" && !k.starts_with("crysirror."));
        })?;
        Ok(None)
    });
    // The scene a camera renders (editor preview scenes): kept for scripts.
    for (names, arity) in [(&["get_scene_Injected", "INTERNAL_get_scene"][..], 1usize)] {
        on(vm, e, C, names, arity, false, |e, vm, a| {
            let id = me(e, a)?;
            let h = props::get_num(e, id, "crysirror.scene", 0.0)? as i32;
            let ty = e.managed_type(vm, "UnityEngine.SceneManagement.Scene")?;
            let v = crate::native::bind::scenes::handle::scene_value(vm, ty, h)?;
            put(vm, &a[1], v)?;
            Ok(None)
        });
    }
    on(vm, e, C, &["set_scene_Injected", "INTERNAL_set_scene"], 1, false, |e, vm, a| {
        let id = me(e, a)?;
        let v = crate::native::math::deref(vm, &a[1])?;
        let h = crate::native::bind::extras::get_field(vm, &v, "m_Handle")?;
        let h = crate::native::bind::entity_ids::decode(vm, &h)?;
        props::update_fields(e, id, |f| props::set_field(f, "crysirror.scene", crate::managed::Value::Int(i64::from(h))))?;
        Ok(None)
    });
    on(vm, e, C, &["IsFiltered"], 1, false, |_, _, _| Ok(boolean(true)));
    // The local-space aim direction of a camera is its forward axis.
    on(vm, e, C, &["GetLocalSpaceAim_Injected"], 1, false, |e, vm, a| {
        let v = e.layouts.new_vec3(vm, glam::Vec3::Z)?;
        put(vm, &a[1], v)?;
        Ok(None)
    });
    cubemap::install(vm, e);
    // Older CPU Cubemap targets use a different ABI.
    for (name, arity) in [("Internal_RenderToCubemapRT", 2usize), ("Internal_RenderToCubemapTexture", 2), ("RenderToCubemapImpl", 2), ("RenderToCubemapEyeImpl", 3)] {
        on(vm, e, C, &[name], arity, false, |e, _, _| {
            static WARNED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
            if !WARNED.swap(true, std::sync::atomic::Ordering::Relaxed) {
                e.warn("Camera.RenderToCubemap is not supported: scene rendering is not read back into textures");
            }
            Ok(boolean(false))
        });
    }
    // 2017.4 target-buffer forms; device buffers are not separate here.
    on(vm, e, C, &["SetTargetBuffersImpl", "SetTargetBuffersMRTImpl"], 2, false, |_, _, _| Ok(None));
}

