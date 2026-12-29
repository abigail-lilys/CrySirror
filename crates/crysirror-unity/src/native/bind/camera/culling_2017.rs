// SPDX-License-Identifier: MPL-2.0
//! Original Unity 2017.4.24f1 experimental SRP culling parameter producer.
//! This prepares geometry only; it does not perform scene visibility/culling.
use super::{CLASS_CAMERA, Engine, R, Runtime, Shared, Value, on, props, screen_size};
use crate::native::{bind::auto, host, math};
use crysirror_dotnet::clr::Error;
use glam::{EulerRot, Mat4, Quat, Vec3, Vec4};

const SIZE: usize = 1552;
const CAMERA: usize = 428;

struct Input {
    // Native camera settings and authored overrides (unmodified viewport).
    rect: [f32; 4],
    target: [f32; 2],
    aspect: Option<f32>,
    orthographic: bool,
    ortho_size: f32,
    near: f32,
    far: f32,
    fov: f32,
    custom_view: Option<Mat4>,
    custom_projection: Option<Mat4>,
    custom_culling: Option<Mat4>,
    rotation: Quat,
    position: Vec3,
    velocity: Vec3,
    shadow_cap: f32,
    layer_distances: [f32; 32],
    spherical: bool,
    mask: i32,
    occlusion: bool,
    instance: i32,
    camera_type: i32,
}

#[cfg(test)]
impl Default for Input {
    fn default() -> Self {
        Self {
            rect: [0., 0., 1., 1.],
            target: [1290., 683.],
            aspect: None,
            orthographic: false,
            ortho_size: 5.,
            near: 0.3,
            far: 1000.,
            fov: 60.,
            custom_view: None,
            custom_projection: None,
            custom_culling: None,
            rotation: Quat::IDENTITY,
            position: Vec3::ZERO,
            velocity: Vec3::ZERO,
            shadow_cap: 50.,
            layer_distances: [0.; 32],
            spherical: false,
            mask: -1,
            occlusion: true,
            instance: -70,
            camera_type: 1,
        }
    }
}

struct Payload([u8; SIZE]);
impl Payload {
    fn i(&mut self, o: usize, n: i32) {
        self.0[o..o + 4].copy_from_slice(&n.to_le_bytes());
    }
    fn f(&mut self, o: usize, n: f32) {
        self.i(o, n.to_bits() as i32);
    }
    fn seq(&mut self, o: usize, n: &[f32]) {
        for (k, n) in n.iter().enumerate() {
            self.f(o + k * 4, *n);
        }
    }
    fn v3(&mut self, o: usize, v: Vec3) {
        self.seq(o, &v.to_array());
    }
    fn mat(&mut self, o: usize, m: Mat4) {
        self.seq(o, &m.to_cols_array());
    }
    fn planes(&mut self, o: usize, planes: &[Vec4; 6]) {
        for (k, p) in planes.iter().enumerate() {
            self.seq(o + 16 * k, &p.to_array());
        }
    }
}

// Original 30C8A0: normalized rect must overlap the unit display and
// its extents exceed 1e-5; camera clips, then the active lens size, gate
// culling. Neither component activation nor custom matrix invertibility gates it.
fn can_cull(i: &Input) -> bool {
    let [x, y, w, h] = i.rect;
    w > 1e-5
        && h > 1e-5
        && x < 1.
        && y < 1.
        && x + w > 0.
        && y + h > 0.
        && i.near < i.far
        && if i.orthographic {
            i.ortho_size.abs() >= 1e-6
        } else {
            i.near > 0. && i.fov.abs() >= 1e-6
        }
}

fn projection(ortho: bool, size: f32, fov: f32, aspect: f32, near: f32, far: f32) -> Mat4 {
    // 30AB60. Construct without finite assumptions: the original's
    // implicit projection stores NaN depths for a singular custom lens.
    if ortho {
        Mat4::from_diagonal(Vec4::new(
            1. / (size * aspect),
            1. / size,
            -2. / (far - near),
            1.,
        )) + Mat4::from_cols(
            Vec4::ZERO,
            Vec4::ZERO,
            Vec4::ZERO,
            Vec4::new(0., 0., -(far + near) / (far - near), 0.),
        )
    } else {
        let f = 1. / (fov.to_radians() * 0.5).tan();
        Mat4::from_cols(
            Vec4::new(f / aspect, 0., 0., 0.),
            Vec4::new(0., f, 0., 0.),
            Vec4::new(0., 0., -(far + near) / (far - near), -1.),
            Vec4::new(0., 0., -(2. * far * near) / (far - near), 0.),
        )
    }
}

fn rect_pixels(i: &Input) -> [f32; 4] {
    let [x, y, w, h] = i.rect;
    let [sw, sh] = i.target;
    let x0 = x.clamp(0., 1.) * sw;
    let y0 = y.clamp(0., 1.) * sh;
    [
        x0,
        y0,
        (x + w).clamp(0., 1.) * sw - x0,
        (y + h).clamp(0., 1.) * sh - y0,
    ]
}

fn inv(m: Mat4) -> Mat4 {
    if m.determinant() == 0. {
        Mat4::ZERO
    } else {
        m.inverse()
    }
}

fn clip_depths(p: Mat4, i: &Input) -> (f32, f32) {
    // 30B170/30AFA0: near/far are derived for a diagonal custom lens,
    // while an arbitrary skew/oblique lens retains camera clip distances.
    if i.custom_projection.is_none() || (0..3).any(|r| (0..3).any(|c| r != c && p.col(c)[r] != 0.))
    {
        return (i.near, i.far);
    }
    let p = p.transpose();
    let n = p.w_axis + p.z_axis;
    let f = p.w_axis - p.z_axis;
    (-n.w / n.truncate().length(), f.w / f.truncate().length())
}

fn extracted(m: Mat4) -> [Vec4; 6] {
    let m = m.transpose();
    [
        m.w_axis + m.x_axis,
        m.w_axis - m.x_axis,
        m.w_axis + m.y_axis,
        m.w_axis - m.y_axis,
        m.w_axis + m.z_axis,
        m.w_axis - m.z_axis,
    ]
    .map(|p| p * p.truncate().length().recip())
}

fn bounded_planes(mut p: [Vec4; 6], forward: Vec3, n: f32, f: f32, base: f32) -> [Vec4; 6] {
    p[4] = forward.extend(-base - n);
    p[5] = (-forward).extend(base + f);
    p
}

fn unproject(inverse: Mat4, v: Vec3) -> Option<Vec3> {
    let h = inverse * v.extend(1.);
    (h.w.abs() > 1e-7).then(|| h.truncate() / h.w)
}

/// Original 46E4B0: four corresponding clip near/far corners must
/// agree with the camera-position scale test, to a squared relative
/// error of 1%. Failing it rebuilds the non-oblique world-to-clip.
fn coaxial(inverse: Mat4, eye: Vec3, near: f32, far: f32) -> bool {
    let ratio = far / near;
    [(-1., -1.), (1., -1.), (1., 1.), (-1., 1.)]
        .into_iter()
        .all(|(x, y)| {
            let n = unproject(inverse, Vec3::new(x, y, -1.)).unwrap_or_default();
            let f = unproject(inverse, Vec3::new(x, y, 1.)).unwrap_or_default();
            let error = (eye + (n - eye) * ratio - f).length_squared();
            error <= (f - n).length_squared() * 0.01
        })
}

fn far_plane_length(p: [f32; 4], inv_actual: Mat4, camera_to_world: Mat4, far: f32) -> f32 {
    // Native 3056E0 -> 310830 -> 306160 uses integer viewport bounds for
    // the normalization, but evaluates the fractional edges of pixelRect.
    let [x, y, w, h] = p;
    let min = [x.round_ties_even(), y.round_ties_even()];
    let width = (x + w).round_ties_even() - min[0];
    let height = (y + h).round_ties_even() - min[1];
    if width == 0. || height == 0. {
        return 0.;
    }
    let loc = camera_to_world.w_axis.truncate();
    let fwd = -camera_to_world.z_axis.truncate();
    let affine = inv_actual.row(3) == Vec4::W;
    let corner = |px: f32| {
        let v = Vec3::new(
            (px - min[0]) / width * 2. - 1.,
            (y - min[1]) / height * 2. - 1.,
            0.95,
        );
        let Some(world) = unproject(inv_actual, v) else {
            return Vec3::ZERO;
        };
        let delta = world - loc;
        let d = delta.dot(fwd);
        if affine {
            world - fwd * (d - far)
        } else if d.abs() > 1e-6 {
            loc + delta * (far / d)
        } else {
            Vec3::ZERO
        }
    };
    corner(x).distance(corner(x + w))
}

fn make(i: &Input) -> Option<Payload> {
    if !can_cull(i) {
        return None;
    }
    let pixel = rect_pixels(i);
    let aspect = i.aspect.unwrap_or(pixel[2] / pixel[3]);
    let imp = projection(i.orthographic, i.ortho_size, i.fov, aspect, i.near, i.far);
    let view = i.custom_view.unwrap_or_else(|| {
        Mat4::from_scale(Vec3::new(1., 1., -1.))
            * Mat4::from_rotation_translation(i.rotation, i.position).inverse()
    });
    let lens = i.custom_projection.unwrap_or(imp);
    let (near, far) = clip_depths(lens, i);
    let world_to_clip = lens * view;
    let inv_actual = inv(world_to_clip);
    let camera_to_world = inv(view);
    let actual_forward = (-camera_to_world.z_axis.truncate()).normalize_or_zero();
    let base = actual_forward.dot(camera_to_world.w_axis.truncate());
    let object_forward = i.rotation * Vec3::Z;
    let right = Vec3::Y.cross(object_forward).normalize_or_zero();
    let up = object_forward.cross(right).normalize_or_zero();
    let (ry, rx, rz) = i.rotation.to_euler(EulerRot::YXZ);
    let culling = i.custom_culling.unwrap_or(world_to_clip);

    let use_actual = coaxial(inv_actual, i.position, near, far);
    let stable = if use_actual {
        world_to_clip
    } else {
        imp * view
    };
    let top = if i.custom_view.is_some() {
        extracted(culling)
    } else {
        bounded_planes(extracted(culling), actual_forward, i.near, i.far, base)
    };
    let top_base = if i.custom_view.is_some() {
        top[5].w - i.far
    } else {
        base
    };
    let hidden = bounded_planes(
        extracted(stable),
        actual_forward,
        i.near,
        i.far.min(i.shadow_cap),
        base,
    );

    let mut o = Payload([0; SIZE]);
    o.i(4, i.orthographic.into());
    o.v3(8, i.position);
    o.f(20, i.fov);
    o.f(24, i.ortho_size);
    o.i(28, pixel[3] as i32);
    o.planes(32, &top);
    o.i(192, 6);
    o.i(196, i.mask);
    // 4727A8: the original 2017 implementation writes this exact scene
    // mask in the non-XR (and post-stereo common) branch.
    o.0[200..208].copy_from_slice(&i64::MIN.to_le_bytes());
    let layers = i.layer_distances.map(|d| {
        if i.spherical {
            d
        } else {
            top_base + if d == 0. { i.far } else { d }
        }
    });
    o.seq(208, &layers);
    o.i(336, if i.spherical { 2 } else { 1 });
    o.mat(340, culling);
    o.v3(404, i.position);
    o.f(416, i.far);
    o.i(420, 4 | if i.occlusion { 2 } else { 0 });
    o.seq(CAMERA, &pixel);
    o.v3(CAMERA + 16, actual_forward);
    o.seq(CAMERA + 28, &[near, far, i.near, i.far, aspect]);
    o.mat(CAMERA + 48, camera_to_world);
    o.mat(CAMERA + 112, world_to_clip);
    o.mat(CAMERA + 176, inv(stable));
    o.mat(CAMERA + 240, stable);
    o.mat(
        CAMERA + 304,
        projection(i.orthographic, i.ortho_size, i.fov, aspect, near, far),
    );
    o.mat(CAMERA + 368, Mat4::IDENTITY);
    o.mat(CAMERA + 432, Mat4::IDENTITY);
    o.mat(CAMERA + 496, view);
    o.v3(CAMERA + 560, up);
    o.v3(CAMERA + 572, right);
    o.v3(CAMERA + 584, object_forward);
    o.v3(CAMERA + 596, Vec3::new(rx, ry, rz));
    o.v3(CAMERA + 608, i.velocity);
    o.f(
        CAMERA + 620,
        far_plane_length(pixel, inv_actual, camera_to_world, i.far),
    );
    o.planes(CAMERA + 628, &hidden);
    o.planes(CAMERA + 724, &hidden);
    o.f(CAMERA + 820, base);
    o.seq(CAMERA + 836, &i.layer_distances);
    o.i(CAMERA + 964, i.spherical.into());
    o.i(CAMERA + 972, i.mask);
    o.i(CAMERA + 976, i.instance);
    o.i(CAMERA + 984, i.camera_type);
    Some(o)
}

const PARAMS_OWNER: &str = "UnityEngine.Experimental.Rendering.CullResults";

fn managed_error(ty: &str, message: &str) -> Error {
    Error::Managed {
        type_name: ty.into(),
        message: message.into(),
        stack_trace: Vec::new(),
    }
}

pub(super) fn layer_values(e: &Engine, id: i32) -> R<[f32; 32]> {
    props::with_fields(e, id, |f, _| {
        props::floats(props::field(f, "crysirror.layerCullDistances"), 32)
            .or_else(|| props::floats(props::field(f, "m_LayerCullDistances"), 32))
            .and_then(|v| v.try_into().ok())
            .unwrap_or([0.; 32])
    })
}

pub(super) fn set_layer_values(e: &Engine, vm: &Runtime, id: i32, source: &Value) -> R<()> {
    if source.is_null() {
        return Err(managed_error("System.NullReferenceException", "(null)"));
    }
    let v = vm.array_values(source)?;
    if v.len() != 32 {
        return Err(managed_error(
            "UnityEngine.UnityException",
            " Array needs to contain exactly 32 floats for layerCullDistances.",
        ));
    }
    let values = v.iter().map(math::f32_arg).collect::<R<Vec<_>>>()?;
    props::update_fields(e, id, |f| {
        props::set_field(
            f,
            "crysirror.layerCullDistances",
            crate::managed::Value::Floats(values),
        )
    })
}

fn input(e: &Engine, vm: &mut Runtime, id: i32) -> R<Input> {
    let (f, _) = props::component_fields(e, id)?;
    let num = |k, d| props::num(props::field(&f, k)).unwrap_or(d);
    let matrix = |k| {
        props::floats(props::field(&f, k), 16).and_then(|v| {
            <[f32; 16]>::try_from(v)
                .ok()
                .map(|a| Mat4::from_cols_array(&a))
        })
    };
    let (position, rotation) = {
        let w = e.world()?;
        let tr = w.transform_of(w.owner(id)?)?;
        (w.world_position(tr)?, w.world_rotation(tr)?)
    };
    let target = if let Some(rt) = props::object_id(e, vm, id, "m_TargetTexture")? {
        props::with_fields(e, rt, |f, _| {
            Some([f.int("m_Width")? as f32, f.int("m_Height")? as f32])
        })?
        .filter(|t| t[0] > 0. && t[1] > 0.)
    } else {
        None
    }
    .unwrap_or_else(|| screen_size(e).to_array());
    let mask = crate::native::render::static_world::mask_value(&f, "m_CullingMask");
    Ok(Input {
        rect: props::floats(props::field(&f, "m_NormalizedViewPortRect"), 4)
            .and_then(|v| v.try_into().ok())
            .unwrap_or([0., 0., 1., 1.]),
        target,
        aspect: props::num(props::field(&f, "crysirror.aspect")).map(|v| v as f32),
        orthographic: num("orthographic", 0.) != 0.,
        ortho_size: num("orthographic size", 5.) as f32,
        near: num("near clip plane", 0.3) as f32,
        far: num("far clip plane", 1000.) as f32,
        fov: num("field of view", 60.) as f32,
        custom_view: matrix("crysirror.worldToCamera"),
        custom_projection: matrix("crysirror.projection"),
        custom_culling: matrix("crysirror.culling"),
        rotation,
        position,
        velocity: camera_velocity(e, id)?,
        shadow_cap: {
            let (q, _) = auto::static_fields(e, "UnityEngine.QualitySettings")?;
            q.float("shadowDistance")
                .or_else(|| q.float("m_ShadowDistance"))
                .unwrap_or(50.) as f32
        },
        layer_distances: layer_values(e, id)?,
        spherical: num(
            "crysirror.layerCullSpherical",
            num("m_LayerCullSpherical", 0.),
        ) != 0.,
        mask: mask as i32,
        occlusion: num("m_OcclusionCulling", 1.) != 0.,
        instance: id,
        camera_type: num("crysirror.cameraType", 1.) as i32,
    })
}

pub(super) fn camera_velocity(e: &Engine, id: i32) -> R<Vec3> {
    let gfx = e.gfx()?;
    Ok(gfx
        .cameras
        .culling_2017
        .velocity
        .get(&id)
        .copied()
        .map_or(Vec3::ZERO, |(_, v)| v))
}

#[derive(Default)]
pub(crate) struct CullingState {
    velocity: std::collections::BTreeMap<i32, (Vec3, Vec3)>,
}
impl CullingState {
    pub(crate) fn remove(&mut self, id: i32) {
        self.velocity.remove(&id);
    }
}
pub(super) fn update_velocity(e: &Engine, id: i32) -> R<()> {
    let p = {
        let w = e.world()?;
        w.world_position(w.transform_of(w.owner(id)?)?)?
    };
    let dt = e.clock()?.delta;
    let mut gfx = e.gfx()?;
    let history = gfx.cameras.culling_2017.velocity.entry(id).or_default();
    let vel = if dt > 0. {
        (p - history.0) * dt.recip()
    } else {
        Vec3::ZERO
    };
    *history = (p, vel);
    Ok(())
}

pub(crate) fn can_render(e: &Engine, vm: &mut Runtime, id: i32) -> R<bool> {
    Ok(can_cull(&input(e, vm, id)?))
}

// Win64 5.6.7f1 4396d0: shadowDistance / flags / camera ID / probe sort
// at 198 / 19c / 1a0 / 1a4. The earlier record has no 64-bit scene
// mask or duplicated camera-properties tail. Reconstruct that private
// geometry from the owning camera, retaining edits to the public fields.
pub(crate) const SIZE56: usize = 424;
pub(crate) fn expand56(e:&Engine, vm:&mut Runtime, bytes:&[u8]) -> R<Vec<u8>> {
    if bytes.len()!=SIZE56 {return Err(host("incorrect 5.6 culling layout"));}
    let id = i32::from_le_bytes(bytes[416..420].try_into().unwrap());
    let mut full=make(&input(e,vm,id)?).ok_or_else(||host("invalid culling camera"))?.0;
    full[..200].copy_from_slice(&bytes[..200]);
    full[208..424].copy_from_slice(&bytes[200..416]);
    Ok(full.to_vec())
}

pub(super) fn install(vm: &mut Runtime, e: &Shared) {
    if !super::sorting_2017::active(e) {
        return;
    }
    let five=e.unity_version.starts_with("5.");
    on(
        vm,
        e,
        PARAMS_OWNER,
        &["GetCullingParameters_Internal"],
        if five {3} else {4},
        true,
        move |e, vm, a| {
            let id = {
                let w = e.world()?;
                let err = || managed_error("System.NullReferenceException", "");
                let id = w.id(&a[0]).map_err(|_| err())?;
                if w.obj(id).map_err(|_| err())?.class != CLASS_CAMERA {
                    return Err(err());
                }
                id
            };
            let Some(payload) = make(&input(e, vm, id)?) else {
                return Ok(Some(Value::I32(0)));
            };
            let out=if five {1} else {2};
            let Value::ByRef(reference) = &a[out] else {
                return Err(host(
                    "culling output must be an out ScriptableCullingParameters",
                ));
            };
            let Value::Struct(s) = vm.read_byref(reference)? else {
                return Err(host("missing culling value type"));
            };
            let ty = s.ty;
            let size=if five {SIZE56} else {SIZE};
            if vm.unmanaged_size(&ty)? != Some(size) || a[out+1].as_i32()? as usize != size {
                return Err(host("unexpected legacy culling parameter layout"));
            }
            let mut compact=[0;SIZE56];
            let bytes = if five {
                compact[..200].copy_from_slice(&payload.0[..200]);
                compact[200..416].copy_from_slice(&payload.0[208..424]);
                compact[416..420].copy_from_slice(&id.to_le_bytes());
                &compact[..]
            } else { &payload.0[..] };
            let mem = vm.allocate_domain_storage(size, 16)?;
            let result = vm
                .write_native(mem, bytes)
                .and_then(|_| vm.native_typed_read(mem, &ty));
            vm.release_domain_storage(mem)?;
            math::put(vm, &a[out], result?)?;
            Ok(Some(Value::I32(1)))
        },
    );
}

#[cfg(test)]
mod differential {
    use super::*;
    use std::collections::HashMap;

    fn cases(s: &str) -> HashMap<&str, Option<Vec<u8>>> {
        let mut out = HashMap::new();
        let mut case = None;
        for line in s.lines() {
            let fields = line.split_whitespace().collect::<Vec<_>>();
            if fields.first() == Some(&"case") {
                case = Some(fields[1]);
                out.insert(fields[1], None);
            }
            if fields.first() == Some(&"raw")
                && let Some(name) = case
            {
                let bytes = (0..fields[1].len())
                    .step_by(2)
                    .map(|n| u8::from_str_radix(&fields[1][n..n + 2], 16).unwrap())
                    .collect();
                out.insert(name, Some(bytes));
            }
        }
        out
    }
    fn diff(name: &str, cases: &HashMap<&str, Option<Vec<u8>>>, i: &Input) -> anyhow::Result<()> {
        diff_bytes(name, cases, make(i))
    }
    fn diff_bytes(
        name: &str,
        cases: &HashMap<&str, Option<Vec<u8>>>,
        got: Option<Payload>,
    ) -> anyhow::Result<()> {
        let expected = cases[name].as_ref().filter(|v| v.iter().any(|b| *b != 0));
        assert_eq!(got.is_some(), expected.is_some(), "{name}");
        let (Some(got), Some(expected)) = (got, expected) else {
            return Ok(());
        };
        let mut all = Vec::new();
        for at in (0..SIZE).step_by(4) {
            let bits = |value: &[u8]| u32::from_le_bytes(value[at..at + 4].try_into().unwrap());
            let a = bits(&got.0);
            let b = bits(expected);
            if a == b {
                continue;
            }
            // The integral fields are never compared as floats. Exact
            // finite equality is expected for counts, masks and all IDs.
            let integral = matches!(
                at,
                0 | 4
                    | 28
                    | 192
                    | 196
                    | 200
                    | 204
                    | 336
                    | 420
                    | 424
                    | 1052
                    | 1392
                    | 1396
                    | 1400
                    | 1404
                    | 1408
                    | 1412
                    | 1548
            );
            let (x, y) = (f32::from_bits(a), f32::from_bits(b));
            if !integral
                && (x.is_nan() && y.is_nan()
                    || (x - y).abs()
                        <= (if at == CAMERA + 620 { 1e-2f32 } else { 3e-4f32 }).max(y.abs() * 1e-5))
            {
                continue;
            }
            all.push(format!("@{at}: {x} vs {y} ({a:08x} vs {b:08x})"));
        }
        if !all.is_empty() {
            eprintln!("DIFF {name} {} mismatches: {}", all.len(), all.join(", "));
        }
        anyhow::ensure!(all.is_empty(), "{name}: {} mismatch(es)", all.len());
        Ok(())
    }
    fn euler(x: f32, y: f32, z: f32) -> Quat {
        Quat::from_euler(
            EulerRot::YXZ,
            y.to_radians(),
            x.to_radians(),
            z.to_radians(),
        )
    }

    #[test]
    #[ignore = "requires the installed EC Unity 2017 Wine culling byte oracles"]
    fn installed_ec_2017_culling_geometry_matches_original() -> anyhow::Result<()> {
        let d = std::path::PathBuf::from(std::env::var("UNITY_2017_SRP_SORT_ORACLE_DIR")?);
        let first = std::fs::read_to_string(d.join("culling-layout-retail.txt"))?;
        let edge = std::fs::read_to_string(d.join("culling-edge-retail.txt"))?;
        let extra = std::fs::read_to_string(d.join("culling-extra-retail.txt"))?;
        let first = cases(&first);
        let edge = cases(&edge);
        let extra = cases(&extra);
        let mut count = 0;
        let mut errors = Vec::new();
        let mut check = |oracle: &_, name: &str, i: &Input| {
            count += 1;
            if let Err(err) = diff(name, oracle, i) {
                errors.push(err.to_string());
            }
        };
        let mut i = Input::default();
        check(&first, "default", &i);
        check(&first, "defaultStereoRequested", &i);
        i.shadow_cap = 1.;
        check(&first, "shadowOne", &i);
        i.shadow_cap = 10000.;
        for name in ["shadowLarge", "withCube", "withSphere"] {
            check(&first, name, &i);
        }
        for n in 0..32 {
            i.layer_distances[n] = n as f32 + 1.;
        }
        check(&first, "customLayerFar", &i);
        i.spherical = true;
        check(&first, "customLayerSphere", &i);
        i.rect = [0.15, 0.2, 0.33, 0.6];
        i.aspect = Some(1.3);
        i.near = 0.66;
        i.far = 133.3;
        i.fov = 49.;
        i.mask = 0x4545_4343;
        i.occlusion = false;
        i.position = Vec3::new(1., 2., 3.);
        i.rotation = euler(9., 17., 21.);
        i.shadow_cap = 42.;
        i.layer_distances = [0.; 32];
        i.layer_distances[0] = 3.5;
        i.layer_distances[5] = 6.7;
        i.layer_distances[31] = 18.4;
        check(&first, "perspective", &i);
        i.orthographic = true;
        i.ortho_size = 6.1;
        check(&first, "ortho", &i);
        i.orthographic = false;
        i.custom_view = Some(Mat4::from_scale_rotation_translation(
            Vec3::new(1., 2., 3.),
            euler(27., 16., 5.),
            Vec3::new(-10., 2., 3.),
        ));
        check(&first, "customView", &i);
        let mut lens = projection(false, i.ortho_size, i.fov, 1.3, i.near, i.far);
        lens.z_axis.x = 0.13;
        lens.y_axis.y = 1.85;
        lens.y_axis.z = 0.33;
        i.custom_projection = Some(lens);
        check(&first, "customProj", &i);
        i.custom_culling = Some(Mat4::from_rotation_translation(
            euler(1., 2., 3.),
            Vec3::splat(2.),
        ));
        check(&first, "customCull", &i);
        i.custom_culling = Some(Mat4::ZERO);
        check(&first, "singularWithViewport", &i);
        i.rect = [0.; 4];
        for name in ["zeroViewport", "singularCull", "disabled", "inactive"] {
            check(&first, name, &i);
        }
        let mut i = Input::default();
        for name in ["enabled", "disabledFull", "inactiveFull"] {
            check(&edge, name, &i);
        }
        for (name, rect) in [
            ("rect--1-1", [-1., 0., 1., 1.]),
            ("rect--0.5-1", [-0.5, -0.5, 1., 1.]),
            ("rect-1-1", [1., 0., 1., 1.]),
            ("rect-0.99-1", [0.99, 0., 1., 1.]),
            ("rect-0-1E-05", [0., 0., 0.00001, 1.]),
            ("rect-0-1.01E-05", [0., 0., 0.0000101, 1.]),
            ("rect-0--0.1", [0., 0., -0.1, 1.]),
        ] {
            i.rect = rect;
            check(&edge, name, &i);
        }
        i.rect = [0., 0., 1., 1.];
        for (name, near) in [
            ("near--1", -1.),
            ("near-0", 0.),
            ("near-0.001", 0.001),
            ("near-100", 100.),
            ("near-1000", 1000.),
            ("near-1200", 1200.),
        ] {
            i.near = near;
            check(&edge, name, &i);
        }
        i.near = 0.3;
        for (name, far) in [("far-0.1", 0.1), ("far-0.3", 0.3), ("far-0.31", 0.31)] {
            i.far = far;
            check(&edge, name, &i);
        }
        i.far = 1000.;
        i.custom_projection = Some(Mat4::ZERO);
        check(&edge, "projectionZero", &i);
        i.custom_projection = None;
        i.custom_view = Some(Mat4::ZERO);
        check(&edge, "viewZero", &i);
        i.custom_view = None;
        check(&edge, "zeroExplicit", &i);
        i.layer_distances[1] = -8.;
        i.layer_distances[5] = 100000.;
        check(&edge, "signedLayer", &i);
        i.spherical = true;
        check(&edge, "signedLayerSpherical", &i);
        i.camera_type = 4;
        check(&edge, "preview", &i);
        i.camera_type = 16;
        check(&edge, "reflection", &i);
        i.rotation = euler(-25., 217., -90.);
        check(&edge, "negativeEuler", &i);
        let mut i = Input::default();
        i.target = [512., 256.];
        i.rect = [0.25, 0.5, 0.5, 0.5];
        check(&extra, "targetTexturePartial", &i);
        let mut i = Input::default();
        let mut lens = projection(false, 5., 35., 1.1, 2.3, 24.);
        i.custom_projection = Some(lens);
        check(&extra, "diagonalCustomProjection", &i);
        lens.z_axis.x = 0.17;
        lens.y_axis.z = 0.33;
        i.custom_projection = Some(lens);
        check(&extra, "obliqueDefaultView", &i);
        i.custom_projection = None;
        i.custom_culling = Some(Mat4::from_rotation_translation(
            euler(1., 2., 3.),
            Vec3::splat(2.),
        ));
        check(&extra, "authoredCullDefaultView", &i);
        i.custom_culling = None;
        i.shadow_cap = 0.;
        check(&extra, "zeroShadow", &i);
        i.shadow_cap = 50.;
        i.instance = -78;
        check(&extra, "cloneLayer", &i);
        i.instance = -70;
        i.spherical = true;
        i.layer_distances[0] = 11.;
        i.layer_distances[31] = 31.;
        check(&extra, "afterClone", &i);
        i.position = Vec3::new(2., 4., 6.);
        check(&extra, "beforeNativeVelocity", &i);
        i.velocity = i.position * 50.;
        check(&extra, "afterNativeVelocity", &i);
        i.position = Vec3::new(5., 8., 11.);
        check(&extra, "movedBeforeNativeVelocity", &i);
        i.velocity = Vec3::new(3., 4., 5.) * 50.;
        check(&extra, "movedAfterNativeVelocity", &i);
        anyhow::ensure!(
            errors.is_empty(),
            "{} of {count} culling records diverged: {:?}",
            errors.len(),
            errors
        );
        eprintln!("{count} culling records matched original");
        Ok(())
    }
    #[test]
    #[ignore = "requires installed EC 2017 modules and original Wine culling outputs"]
    fn installed_ec_2017_culling_public_wrapper_round_trip() -> anyhow::Result<()> {
        use crate::native::{bind, session};
        use crysirror_dotnet::clr::value::ManagedByRef;
        const NAME: &str = "UnityEngine.Experimental.Rendering.ScriptableCullingParameters";
        const C: &str = "UnityEngine.Camera";
        let dir = std::path::PathBuf::from(std::env::var("UNITY_MODULES_2017")?);
        let d = std::path::PathBuf::from(std::env::var("UNITY_2017_SRP_SORT_ORACLE_DIR")?);
        let oracle = std::fs::read_to_string(d.join("culling-layout-retail.txt"))?;
        let extra = std::fs::read_to_string(d.join("culling-extra-retail.txt"))?;
        let extra = cases(&extra);
        let oracle = cases(&oracle);
        let mut vm = Runtime::with_game_config(Default::default());
        vm.load_assembly(&std::fs::read(dir.join("mscorlib.dll"))?)?;
        let core = vm.load_assembly(&std::fs::read(dir.join("UnityEngine.CoreModule.dll"))?)?;
        let e = session::empty_engine("2017.4.24f1", [1290, 683]);
        bind::install(&mut vm, &e);
        let scene = e.world()?.new_scene("Fixture", "Fixture.unity", 0);
        e.world()?.active_scene = scene;
        let go = bind::core::create_game_object(&e, &mut vm, None, "camera", false)?;
        let camera_type = vm.find_type(core, C)?;
        let id = bind::core::add_component(&e, &mut vm, go, &camera_type)?;
        let cam = e.world()?.wrapper(id)?;
        let ty = vm.find_type(core, NAME)?;
        assert_eq!(vm.unmanaged_size(&ty)?, Some(SIZE));
        let bytes = vm.allocate_domain_storage(SIZE, 16)?;
        let zero = vm.native_typed_read(bytes, &ty)?;
        let bx = vm.box_value(zero.clone(), &ty)?.as_object()?;
        let _root = vm.root(bx)?;
        let reference = ManagedByRef::Boxed(bx);
        let out = Value::ByRef(reference.clone());
        let two = vm.find_method(core, PARAMS_OWNER, "GetCullingParameters", 2)?;
        let three = vm.find_method(core, PARAMS_OWNER, "GetCullingParameters", 3)?;
        let get_plane = vm.find_method(core, NAME, "GetCullingPlane", 1)?;
        let get_distance = vm.find_method(core, NAME, "GetLayerCullDistance", 1)?;
        let ccall = |vm: &mut Runtime, name: &str, value: Value| -> anyhow::Result<()> {
            let f = vm.find_method(core, C, name, 1)?;
            vm.invoke(f, &[cam.clone(), value])?;
            Ok(())
        };
        let dump = |vm: &mut Runtime,
                    oracle: &HashMap<&str, Option<Vec<u8>>>,
                    name: &str,
                    stereo: bool|
         -> anyhow::Result<bool> {
            vm.write_byref(&reference, zero.clone())?;
            let result = if stereo {
                vm.invoke(three.clone(), &[cam.clone(), Value::I32(1), out.clone()])?
            } else {
                vm.invoke(two.clone(), &[cam.clone(), out.clone()])?
            };
            let p = vm.read_byref(&reference)?;
            let ok = result == Some(Value::I32(1));
            vm.native_typed_write(bytes, &ty, &p)?;
            let mut raw: [u8; SIZE] = vm.read_native(bytes, SIZE)?.try_into().unwrap();
            if ok {
                assert_eq!(i32::from_le_bytes(raw[1404..1408].try_into().unwrap()), id);
                raw[1404..1408].copy_from_slice(&(-70i32).to_le_bytes());
            } else {
                assert!(
                    raw.iter().all(|b| *b == 0),
                    "negative call must leave wrapper default out"
                );
            }
            diff_bytes(name, oracle, ok.then_some(Payload(raw)))?;
            Ok(ok)
        };
        assert!(dump(&mut vm, &oracle, "default", false)?);
        assert!(dump(&mut vm, &oracle, "defaultStereoRequested", true)?);
        let plane = vm
            .invoke(get_plane, &[out.clone(), Value::I32(5)])?
            .unwrap();
        assert_eq!(
            bind::physics::member(&vm, &plane, "m_Distance")?,
            Value::F32(1000.)
        );
        assert_eq!(
            vm.invoke(get_distance.clone(), &[out.clone(), Value::I32(31)])?,
            Some(Value::F32(1000.))
        );
        let float = vm.builtin("System.Single");
        let arr = Value::Object(vm.new_array(
            float.clone(),
            (1..=32).map(|n| Value::F32(n as f32)).collect(),
        )?);
        ccall(&mut vm, "set_layerCullDistances", arr)?;
        let q = vm.find_method(core, "UnityEngine.QualitySettings", "set_shadowDistance", 1)?;
        vm.invoke(q, &[Value::F32(10000.)])?;
        assert!(dump(&mut vm, &oracle, "customLayerFar", false)?);
        ccall(&mut vm, "set_layerCullSpherical", Value::I32(1))?;
        assert!(dump(&mut vm, &oracle, "customLayerSphere", false)?);
        assert_eq!(
            vm.invoke(get_distance.clone(), &[out.clone(), Value::I32(31)])?,
            Some(Value::F32(32.))
        );
        let small = Value::Object(vm.new_array(float, vec![Value::F32(10.)])?);
        let err = ccall(&mut vm, "set_layerCullDistances", small).unwrap_err();
        assert!(
            err.to_string().contains("contains exactly 32 floats")
                || err.to_string().contains("contain exactly 32 floats"),
            "{err}"
        );
        assert!(
            ccall(&mut vm, "set_layerCullDistances", Value::Null)
                .unwrap_err()
                .to_string()
                .contains("NullReferenceException")
        );
        let float = vm.builtin("System.Single");
        let arr = Value::Object(
            vm.new_array(
                float,
                (0..32)
                    .map(|n| {
                        Value::F32(match n {
                            0 => 11.,
                            31 => 31.,
                            _ => 0.,
                        })
                    })
                    .collect(),
            )?,
        );
        ccall(&mut vm, "set_layerCullDistances", arr)?;
        vm.invoke(
            vm.find_method(core, "UnityEngine.QualitySettings", "set_shadowDistance", 1)?,
            &[Value::F32(50.)],
        )?;
        assert!(dump(&mut vm, &extra, "afterClone", false)?);
        let tr = e.world()?.transform_of(go)?;
        let tr_wrap = e.world()?.wrapper(tr)?;
        let move_to = vm.find_method(core, "UnityEngine.Transform", "set_position", 1)?;
        e.clock.lock().unwrap().delta = 0.02;
        let v = e.layouts.new_vec3(&mut vm, Vec3::new(2., 4., 6.))?;
        vm.invoke(move_to.clone(), &[tr_wrap.clone(), v])?;
        assert!(dump(&mut vm, &extra, "beforeNativeVelocity", false)?);
        super::super::pass::Pass::begin(&e, &mut vm, id, None)?.finish(&mut vm)?;
        assert!(dump(&mut vm, &extra, "afterNativeVelocity", false)?);
        let v = e.layouts.new_vec3(&mut vm, Vec3::new(5., 8., 11.))?;
        vm.invoke(move_to, &[tr_wrap, v])?;
        assert!(dump(&mut vm, &extra, "movedBeforeNativeVelocity", false)?);
        super::super::pass::Pass::begin(&e, &mut vm, id, None)?.finish(&mut vm)?;
        assert!(dump(&mut vm, &extra, "movedAfterNativeVelocity", false)?);
        props::update_fields(&e, id, |f| {
            props::set_field(
                f,
                "m_NormalizedViewPortRect",
                crate::managed::Value::Floats(vec![0.; 4]),
            )
        })?;
        assert!(!dump(&mut vm, &oracle, "zeroViewport", false)?);
        for dead in [false, true] {
            if dead {
                let destroy = vm.find_method(core, "UnityEngine.Object", "DestroyImmediate", 1)?;
                vm.invoke(destroy, &[cam.clone()])?;
            }
            let arg = if dead { cam.clone() } else { Value::Null };
            let err = vm.invoke(two.clone(), &[arg, out.clone()]).unwrap_err();
            assert!(
                err.to_string().contains("System.NullReferenceException"),
                "{err}"
            );
        }
        vm.release_domain_storage(bytes)?;
        Ok(())
    }
}
