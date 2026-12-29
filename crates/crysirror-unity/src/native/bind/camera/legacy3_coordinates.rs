// SPDX-License-Identifier: MPL-2.0
//! Camera coordinate thunks from Dot's original Win32 implementation,
//! extended to the 3.5.7 and 4.7.2 Win64 player profiles.
use super::{
    C, CLASS_CAMERA, Engine, R, Runtime, Shared, Value, View, host, oblique, on, props, screen_size,
};
use crate::player::legacy3::{UNITY_43, UNITY_45, UNITY_46, UNITY_47, original_main_data_engine, win64_release};
use crysirror_dotnet::clr::{
    metadata::{MethodDef, TypeSig},
    value::StructValue,
};
use glam::{Mat4, Vec3};

const VECTOR: &str = "UnityEngine.Vector3";
const RAY: &str = "UnityEngine.Ray";
const CLIP_W_FLOOR: f32 = 1.0e-7;
const VIEW_DOT_FLOOR: f32 = 1.0e-6;
const VIEWPORT: &str = "m_NormalizedViewPortRect";
const FULL_VIEWPORT: [f32; 4] = [0., 0., 1., 1.];

#[derive(Clone, Copy)]
enum Map {
    WorldScreen,
    WorldViewport,
    ViewportWorld,
    ScreenWorld,
    ScreenViewport,
    ViewportScreen,
    ViewportRay,
    ScreenRay,
}

const MAPS: [(&str, &str, Map); 8] = [
    (
        "WorldToScreenPoint",
        "INTERNAL_CALL_WorldToScreenPoint",
        Map::WorldScreen,
    ),
    (
        "WorldToViewportPoint",
        "INTERNAL_CALL_WorldToViewportPoint",
        Map::WorldViewport,
    ),
    (
        "ViewportToWorldPoint",
        "INTERNAL_CALL_ViewportToWorldPoint",
        Map::ViewportWorld,
    ),
    (
        "ScreenToWorldPoint",
        "INTERNAL_CALL_ScreenToWorldPoint",
        Map::ScreenWorld,
    ),
    (
        "ScreenToViewportPoint",
        "INTERNAL_CALL_ScreenToViewportPoint",
        Map::ScreenViewport,
    ),
    (
        "ViewportToScreenPoint",
        "INTERNAL_CALL_ViewportToScreenPoint",
        Map::ViewportScreen,
    ),
    (
        "ViewportPointToRay",
        "INTERNAL_CALL_ViewportPointToRay",
        Map::ViewportRay,
    ),
    (
        "ScreenPointToRay",
        "INTERNAL_CALL_ScreenPointToRay",
        Map::ScreenRay,
    ),
];

fn icall(def: &MethodDef) -> bool {
    def.body.is_none() && def.impl_flags & 0x1003 == 0x1000 && def.signature.generic_arity == 0
}

fn receiver(e: &Engine, a: &Value) -> R<i32> {
    let world = e.world()?;
    let id = world.id(a)?;
    if world.obj(id)?.class != CLASS_CAMERA {
        return Err(host("Unity 3.x coordinate query expects its exact Camera"));
    }
    Ok(id)
}

fn target_view(e: &Engine, vm: &mut Runtime, id: i32) -> R<View> {
    let mut size = screen_size(e);
    if let Some(rt) = props::object_id(e, vm, id, "m_TargetTexture")?
        && let Ok((Some(w), Some(h))) =
            props::with_fields(e, rt, |f, _| (f.int("m_Width"), f.int("m_Height")))
        && w > 0
        && h > 0
    {
        size = glam::Vec2::new(w as f32, h as f32);
    }
    let r = props::get_floats(e, id, VIEWPORT, &FULL_VIEWPORT)?;
    super::view_in(
        e,
        id,
        [r[0] * size.x, r[1] * size.y, r[2] * size.x, r[3] * size.y],
    )
}

fn viewport_to_screen(r: [f32; 4], v: Vec3) -> Vec3 {
    let position = |x: f32, width: f32, start: f32| {
        (f64::from(x) * f64::from(width) + f64::from(start)) as f32
    };
    Vec3::new(position(v.x, r[2], r[0]), position(v.y, r[3], r[1]), v.z)
}

fn screen_to_viewport(r: [f32; 4], v: Vec3) -> Vec3 {
    let position = |x: f32, start: f32, width: f32| {
        ((f64::from(x) - f64::from(start)) / f64::from(width)) as f32
    };
    Vec3::new(position(v.x, r[0], r[2]), position(v.y, r[1], r[3]), v.z)
}

fn whole_pixel(r: [f32; 4], version: &str) -> [f32; 4] {
    // The stock x87 route adds half and narrows through the CRT. Offsets
    // subtract the next-below-one constant for a negative adjusted value;
    // width and height always use direct truncation after the positive half.
    let start = |x: f32| -> i32 {
        let a = x + 0.5;
        let adjustment = if a < 0. {
            f32::from_bits(0x3f7fffff)
        } else {
            0.
        };
        if win64_release(version) {
            (a - adjustment) as i32
        } else {
            (f64::from(a) - f64::from(adjustment)) as i32
        }
    };
    let x = start(r[0]);
    let y = start(r[1]);
    let (w, h) = if matches!(version, UNITY_43 | UNITY_45 | UNITY_46 | UNITY_47) {
        // These Win64 readers convert both edges and subtracts the origin.
        (
            ((r[0] + r[2] + 0.5) as i32).saturating_sub(x),
            ((r[1] + r[3] + 0.5) as i32).saturating_sub(y),
        )
    } else {
        ((r[2] + 0.5) as i32, (r[3] + 0.5) as i32)
    };
    [x as f32, y as f32, w as f32, h as f32]
}

fn inverse(m: Mat4) -> Option<Mat4> {
    let d = m.determinant();
    (d.is_finite() && d != 0.).then(|| m.inverse())
}

fn project(m: Mat4, xyz: Vec3) -> Option<Vec3> {
    let p = m * xyz.extend(1.);
    if !p.is_finite() || p.w.abs() <= CLIP_W_FLOOR {
        return None;
    }
    Some(p.truncate() * p.w.recip())
}

fn camera_axes(view: &View) -> Option<(Vec3, Vec3)> {
    let camera = inverse(view.world_to_camera)?;
    Some((camera.w_axis.truncate(), -camera.z_axis.truncate()))
}

fn world_to_screen(view: &View, pixel: [f32; 4], v: Vec3) -> Vec3 {
    let Some((eye, forward)) = camera_axes(view) else {
        return Vec3::ZERO;
    };
    let Some(ndc) = project(view.projection * view.world_to_camera, v) else {
        return Vec3::ZERO;
    };
    let screen = |ndc: f32, origin: f32, width: f32| {
        ((f64::from(ndc) + 1.) * 0.5 * f64::from(width) + f64::from(origin)) as f32
    };
    Vec3::new(
        screen(ndc.x, pixel[0], pixel[2]),
        screen(ndc.y, pixel[1], pixel[3]),
        (v - eye).dot(forward),
    )
}

fn screen_to_world(view: &View, pixel: [f32; 4], v: Vec3) -> Option<Vec3> {
    let s = screen_to_viewport(pixel, v);
    let m = inverse(view.projection * view.world_to_camera)?;
    let (eye, forward) = camera_axes(view)?;
    // Both stock kernels sample clip z=0.95 before solving the requested
    // world-depth plane. The homogeneous projection's last row determines
    // whether the result travels parallel to the camera or through its eye.
    let position = project(m, Vec3::new(s.x * 2. - 1., s.y * 2. - 1., 0.95))?;
    let delta = position - eye;
    let depth = delta.dot(forward);
    if !depth.is_finite() || depth.abs() <= VIEW_DOT_FLOOR {
        return None;
    }
    let projective = view.projection.row(3) != glam::Vec4::W;
    Some(if projective {
        eye + delta * (v.z / depth)
    } else {
        position + forward * (v.z - depth)
    })
}

fn ray(
    e: &Engine,
    vm: &mut Runtime,
    id: i32,
    view: &View,
    pixel: [f32; 4],
    point: Vec3,
) -> R<Value> {
    let near = props::get_num(e, id, "near clip plane", 0.3)? as f32;
    let near_point = screen_to_world(view, pixel, Vec3::new(point.x, point.y, near));
    let far_point = screen_to_world(view, pixel, Vec3::new(point.x, point.y, near + 1.));
    let (a, b) = match (near_point, far_point) {
        (Some(a), Some(b)) => (a, (b - a).normalize_or_zero()),
        _ => {
            let w = e.world()?;
            let tr = w.transform_of(w.owner(id)?)?;
            (w.world_position(tr)?, Vec3::Z)
        }
    };
    let origin = e.layouts.new_vec3(vm, a)?;
    let direction = e.layouts.new_vec3(vm, b)?;
    let r = e.layouts.get(vm, RAY)?;
    let mut value = StructValue::new(r.ty);
    for (field, value_field) in r.fields.into_iter().zip([origin, direction]) {
        value.fields.insert(field, value_field);
    }
    Ok(Value::Struct(Box::new(value)))
}

fn conversion(e: &Engine, vm: &mut Runtime, a: &[Value], map: Map) -> R<Option<Value>> {
    let id = receiver(e, &a[0])?;
    let view = target_view(e, vm, id)?;
    let input = e.layouts.vec3(vm, &a[1])?;
    let float = view.pixel;
    let pixel = whole_pixel(float, &e.unity_version);
    let value = match map {
        Map::WorldScreen => world_to_screen(&view, pixel, input),
        Map::WorldViewport => screen_to_viewport(float, world_to_screen(&view, pixel, input)),
        Map::ViewportWorld => {
            screen_to_world(&view, pixel, viewport_to_screen(float, input)).unwrap_or_default()
        }
        Map::ScreenWorld => screen_to_world(&view, pixel, input).unwrap_or_default(),
        Map::ScreenViewport => screen_to_viewport(float, input),
        Map::ViewportScreen => viewport_to_screen(float, input),
        Map::ViewportRay => {
            return ray(e, vm, id, &view, pixel, viewport_to_screen(float, input)).map(Some);
        }
        Map::ScreenRay => return ray(e, vm, id, &view, pixel, input).map(Some),
    };
    e.layouts.new_vec3(vm, value).map(Some)
}

fn bound_thunk(
    vm: &Runtime,
    module: usize,
    public: &str,
    private: &str,
    vector: u32,
    result: u32,
) -> Option<()> {
    let assembly = vm.assembly(module).ok()?;
    let caller = vm.find_method(module, C, public, 1).ok()?;
    let callee = vm.find_method(module, C, private, 2).ok()?;
    let p = assembly.method(caller.token).ok()?;
    let native = assembly.method(callee.token).ok()?;
    if !p.signature.has_this
        || p.signature.params != [TypeSig::ValueType(vector)]
        || p.signature.return_type != TypeSig::ValueType(result)
        || p.flags & 7 != 6
        || p.signature.generic_arity != 0
        || !icall(native)
        || native.signature.has_this
        || native.owner != p.owner
        || native.flags & 7 != 1
        || native.signature.return_type != p.signature.return_type
        || native.signature.params
            != [
                TypeSig::Class(p.owner),
                TypeSig::ByRef(Box::new(TypeSig::ValueType(vector))),
            ]
    {
        return None;
    }
    let body = p.body.as_ref()?;
    let &[0x02, 0x0f, 0x01, 0x28, a, b, c, 0x06, 0x2a] = &body.code[..] else {
        return None;
    };
    (body.exception_clauses.is_empty() && callee.token == u32::from_le_bytes([a, b, c, 6]))
        .then_some(())
}

pub(super) fn install(vm: &mut Runtime, e: &Shared) {
    if e.unity_version.starts_with("1.") {
        for (name, dim) in [("GetScreenWidth", 0), ("GetScreenHeight", 1)] {
            on(vm, e, C, &[name], 0, false, move |e, _, _| {
                Ok(Some(Value::F32(screen_size(e)[dim])))
            });
        }
        return;
    }
    let Some(module) = original_main_data_engine(vm, &e.unity_version) else {
        return;
    };
    let Ok(assembly) = vm.assembly(module) else {
        return;
    };
    let (Some(vector), Some(ray)) = (
        assembly.type_def_by_name(VECTOR),
        assembly.type_def_by_name(RAY),
    ) else {
        return;
    };
    let shape = |type_token, names: &[&str], ty: TypeSig| {
        (|| {
            let def = assembly.type_def(type_token).ok()?;
            let fields = def
                .fields
                .iter()
                .filter_map(|f| assembly.field(*f).ok())
                .filter(|f| f.flags & 0x10 == 0)
                .collect::<Vec<_>>();
            Some(
                def.flags & 0x18 == 0x08
                    && fields.len() == names.len()
                    && fields
                        .iter()
                        .zip(names)
                        .all(|(f, n)| f.name == *n && f.ty == ty),
            )
        })() == Some(true)
    };
    let vector_ok = shape(vector, &["x", "y", "z"], TypeSig::R4);
    let ray_ok = shape(
        ray,
        &["m_Origin", "m_Direction"],
        TypeSig::ValueType(vector),
    );
    let oblique_types = assembly
        .type_def_by_name("UnityEngine.Vector4")
        .zip(assembly.type_def_by_name("UnityEngine.Matrix4x4"));
    for (public, private, method) in MAPS {
        let is_ray = matches!(method, Map::ViewportRay | Map::ScreenRay);
        if vector_ok
            && (!is_ray || ray_ok)
            && bound_thunk(
                vm,
                module,
                public,
                private,
                vector,
                if is_ray { ray } else { vector },
            )
            .is_some()
        {
            on(vm, e, C, &[private], 2, true, move |e, vm, a| {
                conversion(e, vm, a, method)
            });
        }
    }
    for (name, dim) in [("GetScreenWidth", 0), ("GetScreenHeight", 1)] {
        let matches = vm
            .find_method(module, C, name, 0)
            .ok()
            .and_then(|h| vm.assembly(module).ok()?.method(h.token).ok())
            .is_some_and(|m| {
                icall(m)
                    && m.flags & 7 == 6
                    && m.signature.has_this
                    && m.signature.return_type == TypeSig::R4
                    && m.signature.params.is_empty()
            });
        if matches {
            on(vm, e, C, &[name], 0, false, move |e, _, _| {
                Ok(Some(Value::F32(screen_size(e)[dim])))
            });
        }
    }
    if matches!(e.unity_version.as_str(), UNITY_45 | UNITY_46 | UNITY_47)
        && let Some((vector, matrix)) = oblique_types
        && bound_thunk(
            vm,
            module,
            "CalculateObliqueMatrix",
            "INTERNAL_CALL_CalculateObliqueMatrix",
            vector,
            matrix,
        )
        .is_some()
    {
        on(
            vm,
            e,
            C,
            &["INTERNAL_CALL_CalculateObliqueMatrix"],
            2,
            true,
            |e, vm, args| {
                let id = receiver(e, &args[0])?;
                let plane = e.layouts.vec4(vm, &args[1])?;
                let matrix = oblique(target_view(e, vm, id)?.projection, plane)?;
                e.layouts
                    .make(vm, "UnityEngine.Matrix4x4", &matrix.to_cols_array())
                    .map(Some)
            },
        );
    }
}
