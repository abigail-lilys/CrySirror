// SPDX-License-Identifier: MPL-2.0
//! Bake the renderer's current polyline into an ordinary mutable mesh.
//! Width and gradient sample distance, independent of texture repetition.
use super::*;
use crate::native::{
    bind::{camera, values},
    gfx::{MeshData, SubMesh},
    math::bool_arg,
};
use glam::{Mat4, Vec4};

/// Width endpoint access and mesh sampling must share the serialized multiplier.
pub(super) fn width_multiplier(f: &Fields) -> f32 {
    props::num(f.get("m_WidthMultiplier"))
        .or_else(|| props::num(props::field(f, "m_Parameters.widthMultiplier")))
        .unwrap_or(1.) as f32
}

pub(super) fn width_line(start: f32, end: f32) -> values::Curve {
    let slope = end - start;
    let key = |time, value| values::Key { time, value, in_tangent: slope, out_tangent: slope, mode: 0, in_weight: 0., out_weight: 0. };
    values::Curve { keys: vec![key(0., start), key(1., end)], ..Default::default() }
}

pub(super) fn color_line(start: &[f32], end: &[f32]) -> GradientData {
    let rgb = |c: &[f32]| [c[0], c[1], c[2]];
    GradientData { colors: vec![(rgb(start), 0.), (rgb(end), 1.)], alphas: vec![(start[3], 0.), (end[3], 1.)], mode: 0 }
}

struct Ribbon {
    width: f32,
    curve: values::Curve,
    color: GradientData,
    mode: i32,
    tile_basis: Option<Mat4>,
    closed: bool,
    light: bool,
    caps: usize,
    round: usize,
}
impl Ribbon {
    fn read(f: &Fields, trail: bool) -> Self {
        let parameters = f.fields("m_Parameters");
        let n = |name: &str, d: f64| {
            let mut pascal = name.to_owned();
            pascal[..1].make_ascii_uppercase();
            props::num(f.get(&format!("m_{pascal}")))
                .or_else(|| props::num(parameters.and_then(|p| p.get(name))))
                .unwrap_or(d)
        };
        let curve = parameters
            .and_then(|p| p.fields("widthCurve"))
            .map(values::curve_from_fields)
            .or_else(|| {
                // Through 5.4 a line had two widths, not a curve.
                let width = |name| props::num(parameters.and_then(|p| p.get(name))).map(|w| w as f32);
                Some(width_line(width("startWidth")?, width("endWidth")?))
            })
            .unwrap_or_default();
        let color = parameters
            .and_then(|p| p.fields("colorGradient"))
            .map(values::gradient_from_fields)
            .or_else(|| {
                let color = |name| parameters.and_then(|p| props::floats(p.get(name), 4)).filter(|c| c.len() == 4);
                Some(color_line(&color("m_StartColor")?, &color("m_EndColor")?))
            })
            .unwrap_or_default();
        Self {
            width: width_multiplier(f),
            curve,
            color,
            mode: n("textureMode", 0.) as i32,
            tile_basis: None,
            closed: !trail && f.bool("m_Loop").unwrap_or(false),
            light: n("generateLightingData", 0.) != 0.,
            caps: n("numCapVertices", 0.).clamp(0., 256.) as usize,
            round: n("numCornerVertices", 0.).clamp(0., 256.) as usize,
        }
    }
    fn mesh(&self, pts: Vec<Vec3>, facing: Vec3, transform: Mat4) -> R<MeshData> {
        self.mesh_with(pts, facing, transform, |t| {
            let factor = if self.curve.keys.is_empty() {
                1.
            } else {
                self.curve.evaluate(t)
            };
            (self.width * factor, self.color.evaluate(t))
        })
    }

    fn mesh_with(
        &self,
        mut pts: Vec<Vec3>,
        facing: Vec3,
        transform: Mat4,
        profile: impl Fn(f32) -> (f32, [f32; 4]),
    ) -> R<MeshData> {
        let mut data = MeshData::default();
        if pts.iter().any(|p| !p.is_finite()) || !transform.is_finite() {
            return Err(host("invalid line geometry"));
        }
        pts.dedup_by(|a, b| a.distance_squared(*b) <= 1e-12);
        if pts.len() < 2 {
            return Ok(data);
        }
        if self.closed && pts.last() != pts.first() {
            pts.push(pts[0]);
        }
        let segments = pts.len() - 1;
        let mut length = vec![0.];
        for pair in pts.windows(2) {
            length.push(length.last().unwrap() + pair[0].distance(pair[1]));
        }
        let span = length[segments];
        if !span.is_finite() || span <= 0. {
            return Err(host("invalid ribbon span"));
        }
        let mut indices = vec![];
        let mut previous: Option<u32> = None;
        if pts.len().saturating_mul(1 + self.round) > 1_048_576 {
            return Err(host("line tessellation too large"));
        }
        let mut tiled_length = 0.0;
        for i in 0..=segments {
            let point = pts[i];
            if let (Some(m), 1..) = (self.tile_basis, i) {
                tiled_length += m.transform_vector3(point - pts[i - 1]).length();
                if !tiled_length.is_finite() {
                    return Err(host("invalid ribbon world length"));
                }
            }
            let t = length[i] / span;
            let u = match self.mode {
                1 if self.tile_basis.is_some() => tiled_length,
                1 => length[i],
                2 => i as f32 / segments as f32,
                3 => i as f32,
                _ => t,
            };
            let dir = |j: usize| (pts[j + 1] - pts[j]).normalize_or_zero();
            let before = if i > 0 {
                dir(i - 1)
            } else if self.closed {
                dir(segments - 1)
            } else {
                dir(0)
            };
            let after = if i < segments {
                dir(i)
            } else if self.closed {
                dir(0)
            } else {
                before
            };
            let (width, color) = profile(t);
            let width = width * 0.5;
            let start = i == 0 && !self.closed;
            let end = i == segments && !self.closed;
            let caps = (start || end) && self.caps > 0;
            let steps = if caps {
                self.caps + 1
            } else if !start && !end && self.round > 0 {
                self.round + 1
            } else {
                0
            };
            for j in 0..=steps {
                let s = if steps == 0 {
                    0.5
                } else {
                    j as f32 / steps as f32
                };
                let tangent = before.lerp(after, s).try_normalize().unwrap_or(after);
                let side = facing
                    .cross(tangent)
                    .try_normalize()
                    .unwrap_or_else(|| tangent.any_orthonormal_vector());
                let angle = if caps {
                    (if start { s - 1. } else { s }) * std::f32::consts::FRAC_PI_2
                } else {
                    0.
                };
                let center = point + tangent * (angle.sin() * width);
                let half = side * (angle.cos() * width);
                let base = data.positions.len() as u32;
                for (pos, v) in [(center - half, 0.), (center + half, 1.)] {
                    data.positions.push(transform.transform_point3(pos));
                    data.colors.push(color);
                    data.uv[0].push(Vec4::new(u, v, 0., 0.));
                    if self.light {
                        let d = transform.transform_vector3(tangent).normalize_or_zero();
                        let normal = d
                            .cross(transform.transform_vector3(side))
                            .normalize_or_zero();
                        data.normals.push(normal);
                        data.tangents.push(d.extend(1.));
                    }
                }
                if let Some(l) = previous {
                    indices.extend([l, base, l + 1, l + 1, base, base + 1]);
                }
                previous = Some(base);
            }
        }
        data.index_format = i32::from(data.positions.len() > 65535);
        data.submeshes.push(SubMesh {
            indices,
            ..Default::default()
        });
        data.recalculate_bounds();
        Ok(data)
    }
}
/// Particle trails share topology with TrailRenderer but use the system's
/// MinMax curves for width and colour, evaluated along each individual strip.
pub(in crate::native::bind) fn particle_strip(
    points: Vec<Vec3>,
    facing: Vec3,
    transform: Mat4,
    texture_mode: i32,
    light: bool,
    profile: impl Fn(f32) -> (f32, [f32; 4]),
) -> R<MeshData> {
    let mut strip = Ribbon::read(&Fields::default(), true);
    strip.mode = texture_mode;
    strip.light = light;
    strip.mesh_with(points, facing, transform, profile)
}

pub(super) fn bake(
    e: &Engine,
    id: i32,
    mesh: i32,
    camera: Option<i32>,
    use_transform: bool,
    trail: bool,
    checked_modes: bool,
) -> R<()> {
    let matrix = {
        let w = e.world()?;
        w.world_matrix(w.transform_of(w.owner(id)?)?)?
    };
    let (f, _) = props::component_fields(e, id)?;
    let absolute = trail || f.bool("m_UseWorldSpace").unwrap_or(true);
    let mut rs = matrix;
    rs.w_axis = Vec4::W;
    let mut data = Ribbon::read(&f, trail);
    if checked_modes && !absolute && data.mode == 1 {
        data.tile_basis = Some(rs);
    }
    let align = f
        .int("m_Alignment")
        .or_else(|| f.fields("m_Parameters")?.int("alignment"))
        .unwrap_or(0);
    // Static trail UVs depend on per-emission distance. The explicit point
    // buffer does not model that history; never silently bake Stretch instead.
    if checked_modes && (!(0..=3).contains(&data.mode) || !(0..=1).contains(&align)) {
        return Err(host("unsupported ribbon texture mode or alignment"));
    }
    let face = if align == 1 {
        rs.transform_vector3(Vec3::Z)
    } else {
        let camera = camera.ok_or_else(|| host("camera required to bake a view-aligned line"))?;
        camera::view(e, camera)?
            .world_to_camera
            .inverse()
            .transform_vector3(Vec3::Z)
    };
    let normal = if absolute {
        face
    } else {
        rs.inverse().transform_vector3(face)
    }
    .normalize_or_zero();
    let transform = match (absolute, use_transform) {
        (true, false) => matrix.inverse(),
        (true, true) => Mat4::from_translation(-matrix.w_axis.truncate()),
        (false, false) => Mat4::IDENTITY,
        (false, true) => rs,
    };
    let output = data.mesh(positions(e, id)?, normal, transform)?;
    e.gfx()?.store_mesh(mesh, output);
    Ok(())
}

pub(super) fn install(vm: &mut Runtime, e: &Shared) {
    for ty in [LR, TR] {
        on(vm, e, ty, &["BakeMesh"], 3, false, move |e, _, a| {
            let (id, mesh, cam) = {
                let w = e.world()?;
                let id = w.id(&a[0])?;
                let mesh = w.id(&a[1])?;
                if w.obj(mesh)?.class != 43 {
                    return Err(host("BakeMesh requires a Mesh"));
                }
                (id, mesh, w.try_id(&a[2]))
            };
            bake(e, id, mesh, cam, bool_arg(&a[3])?, ty == TR, false)?;
            Ok(None)
        });
    }
}
#[test]
fn geometry_width_gradient_and_seams() -> anyhow::Result<()> {
    let mut r = Ribbon::read(&Fields::default(), false);
    r.width = 2.;
    r.light = true;
    r.color.colors = vec![([1., 0., 0.], 0.), ([0., 1., 0.], 1.)];
    let pts = vec![Vec3::ZERO, Vec3::X, Vec3::X * 4.];
    let d = r.mesh(pts.clone(), Vec3::Z, Mat4::IDENTITY)?;
    assert_eq!(d.positions[0], -Vec3::Y);
    assert_eq!(d.positions[5], Vec3::new(4., 1., 0.));
    assert_eq!(d.colors[2], [0.75, 0.25, 0., 1.]);
    assert_eq!(d.normals[0], Vec3::Z);
    assert_eq!(d.uv[0][2].x, 0.25);
    assert_eq!(d.submeshes[0].indices.len(), 12);
    r.mode = 1;
    r.caps = 2;
    let rounded = r.mesh(pts, Vec3::Z, Mat4::IDENTITY)?;
    assert_eq!(rounded.bounds.0.x - rounded.bounds.1.x, -1.);
    assert_eq!(rounded.bounds.0.x + rounded.bounds.1.x, 5.);
    assert_eq!(rounded.uv[0].last().unwrap().x, 4.);
    Ok(())
}

#[test]
#[ignore = "requires exact official Unity 6 Linux x64 Mono framework module"]
fn unity6_line_controls_reach_ribbon_geometry() -> anyhow::Result<()> {
    use crate::native::{bind, session};
    let dir = std::path::PathBuf::from(std::env::var("UNITY_FRAMEWORK_DIR")?);
    let ver = std::env::var("UNITY_FRAMEWORK_VERSION")?;
    let mut vm = Runtime::with_game_config(Default::default());
    let a = vm.load_assembly(&std::fs::read(dir.join("UnityEngine.CoreModule.dll"))?)?;
    let e = session::empty_engine(&ver, [1024, 768]);
    bind::install(&mut vm, &e);
    let scene = e.world()?.new_scene("Line", "Line.unity", 0);
    e.world()?.active_scene = scene;
    let go = bind::core::create_game_object(&e, &mut vm, None, "Line", false)?;
    let ty = vm.find_type(a, LR)?;
    let id = bind::core::add_component(&e, &mut vm, go, &ty)?;
    assert_eq!(e.world()?.obj(id)?.class, 120);
    let line = e.world()?.wrapper(id)?;
    store_positions(&e, id, &[Vec3::ZERO, Vec3::X])?;
    props::update_fields(&e, id, |f| {
        props::set_field(f, "m_Parameters.widthMultiplier", managed::Value::Float(1.));
        props::set_field(f, "m_WidthMultiplier", managed::Value::Float(2.));
        props::set_field(f, "m_Parameters.numCapVertices", managed::Value::Int(0));
        props::set_field(f, "m_Parameters.numCornerVertices", managed::Value::Int(0));
        props::set_field(f, "m_Loop", managed::Value::Bool(false));
    })?;
    let pair = |vm: &mut Runtime, name: &str, old: Value, new: Value| -> anyhow::Result<()> {
        let get = vm.find_method(a, LR, &format!("get_{name}"), 0)?;
        let set = vm.find_method(a, LR, &format!("set_{name}"), 1)?;
        assert!(vm.assembly(a)?.method(get.token)?.body.is_some());
        assert!(vm.assembly(a)?.method(set.token)?.body.is_some());
        assert_eq!(
            vm.invoke(get.clone(), std::slice::from_ref(&line))?,
            Some(old)
        );
        assert_eq!(vm.invoke(set, &[line.clone(), new.clone()])?, None);
        assert_eq!(vm.invoke(get, std::slice::from_ref(&line))?, Some(new));
        Ok(())
    };
    pair(&mut vm, "positionCount", Value::I32(2), Value::I32(3))?;
    assert_eq!(positions(&e, id)?, [Vec3::ZERO, Vec3::X, Vec3::ZERO]);
    let public_set = vm.find_method(a, LR, "SetPosition", 2)?;
    let public_get = vm.find_method(a, LR, "GetPosition", 1)?;
    assert!(vm.assembly(a)?.method(public_set.token)?.body.is_some());
    assert!(vm.assembly(a)?.method(public_get.token)?.body.is_some());
    for (i, p) in [Vec3::ZERO, Vec3::X * 2., Vec3::new(2., 2., 0.)]
        .into_iter()
        .enumerate()
    {
        let v = e.layouts.new_vec3(&mut vm, p)?;
        assert_eq!(
            vm.invoke(
                public_set.clone(),
                &[line.clone(), Value::I32(i as i32), v.clone()]
            )?,
            None
        );
        assert_eq!(
            vm.invoke(public_get.clone(), &[line.clone(), Value::I32(i as i32)])?,
            Some(v)
        );
    }
    pair(&mut vm, "widthMultiplier", Value::F32(2.), Value::F32(3.))?;
    pair(&mut vm, "numCapVertices", Value::I32(0), Value::I32(2))?;
    pair(&mut vm, "numCornerVertices", Value::I32(0), Value::I32(2))?;
    let fields = props::component_fields(&e, id)?.0;
    assert_eq!(
        props::num(props::field(&fields, "m_Parameters.widthMultiplier")),
        Some(1.)
    );
    assert_eq!(
        props::num(props::field(&fields, "m_WidthMultiplier")),
        Some(3.)
    );
    assert_eq!(
        props::num(props::field(&fields, "m_Parameters.numCapVertices")),
        Some(2.)
    );
    assert_eq!(
        props::num(props::field(&fields, "m_Parameters.numCornerVertices")),
        Some(2.)
    );
    let m = Ribbon::read(&fields, false).mesh(positions(&e, id)?, Vec3::Z, Mat4::IDENTITY)?;
    assert_eq!((m.positions.len(), m.submeshes[0].indices.len()), (24, 66));
    assert!((m.positions[6].distance(m.positions[7]) - 3.).abs() < 1e-6);

    pair(&mut vm, "loop", Value::I32(0), Value::I32(1))?;
    let m = Ribbon::read(&props::component_fields(&e, id)?.0, false).mesh(
        positions(&e, id)?,
        Vec3::Z,
        Mat4::IDENTITY,
    )?;
    assert_eq!((m.positions.len(), m.submeshes[0].indices.len()), (32, 90));

    let width = vm.find_method(a, LR, "get_widthMultiplier_Injected", 1)?;
    let set_count = vm.find_method(a, LR, "set_positionCount_Injected", 2)?;
    let set_p = vm.find_method(a, LR, "SetPosition_Injected", 3)?;
    let get_p = vm.find_method(a, LR, "GetPosition_Injected", 3)?;
    let trail_ty = vm.find_type(a, TR)?;
    let trail = bind::core::add_component(&e, &mut vm, go, &trail_ty)?;
    for n in [0, go as isize, trail as isize, isize::MAX] {
        assert!(vm.invoke(width.clone(), &[Value::NativeInt(n)]).is_err());
        assert!(
            vm.invoke(set_count.clone(), &[Value::NativeInt(n), Value::I32(0)])
                .is_err()
        );
    }
    let own = Value::NativeInt(id as isize);
    assert!(
        vm.invoke(set_count, &[own.clone(), Value::I32(i32::MAX)])
            .is_err()
    );
    assert!(
        vm.invoke(set_p, &[own.clone(), Value::I32(0), Value::NativeInt(0)])
            .is_err()
    );
    assert!(
        vm.invoke(get_p, &[own.clone(), Value::I32(0), Value::I32(9)])
            .is_err()
    );
    vm.set_field(
        line.as_object()?,
        "m_CachedPtr",
        Value::NativeInt(trail as isize),
    )?;
    assert!(
        vm.invoke(width.clone(), std::slice::from_ref(&own))
            .is_err()
    );
    vm.set_field(line.as_object()?, "m_CachedPtr", own.clone())?;
    assert_eq!(vm.invoke(width, &[own])?, Some(Value::F32(3.)));
    assert_eq!(
        positions(&e, id)?,
        [Vec3::ZERO, Vec3::X * 2., Vec3::new(2., 2., 0.)]
    );
    println!("line\t{ver}\t12 real icalls; open/closed ribbon widths and counts consumed, no GPU");
    Ok(())
}
