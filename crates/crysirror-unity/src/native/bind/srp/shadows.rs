// SPDX-License-Identifier: MPL-2.0
use super::*;
impl Light {
    pub(super) fn affects(&self, c: Vec3, ext: Vec3, layer: i32) -> bool {
        if self.mask & 1u32.wrapping_shl(layer as u32) == 0 {
            return false;
        }
        if self.kind == 1 {
            return true;
        }
        let v = c - self.matrix.w_axis.truncate();
        if (v.abs() - ext).max(Vec3::ZERO).length_squared() > self.range * self.range {
            return false;
        }
        if self.kind != 0 {
            return true;
        }
        let dir = self.matrix.z_axis.truncate().normalize_or_zero();
        let along = dir.dot(v);
        let r = ext.length();
        along >= -r
            && (v - dir * along).length()
                <= along.max(0.) * (self.angle.to_radians() * 0.5).tan() + r
    }
}
impl Cull {
    pub(super) fn caster_bounds(&self, i: usize) -> Option<(Vec3, Vec3)> {
        let mut lo = Vec3::splat(f32::INFINITY);
        let mut hi = -lo;
        for o in self
            .objects
            .iter()
            .filter(|o| o.casts && o.lights.contains(&i))
        {
            lo = lo.min(o.center - o.extents);
            hi = hi.max(o.center + o.extents)
        }
        lo.is_finite().then_some(((lo + hi) * 0.5, (hi - lo) * 0.5))
    }
}
fn face(i: i32) -> R<(Vec3, Vec3)> {
    Ok(match i {
        0 => (Vec3::X, -Vec3::Y),
        1 => (-Vec3::X, -Vec3::Y),
        2 => (Vec3::Y, Vec3::Z),
        3 => (-Vec3::Y, -Vec3::Z),
        4 => (Vec3::Z, -Vec3::Y),
        5 => (-Vec3::Z, -Vec3::Y),
        _ => return Err(host("invalid cubemap face")),
    })
}
fn cascade(c: &Cull, dir: Vec3, lo: f32, hi: f32, res: i32, pad: f32) -> R<(Mat4, Mat4, Vec4)> {
    if res <= 0 || !(0. <= lo && lo < hi && hi <= 1.) || !pad.is_finite() {
        return Err(host("invalid shadow cascade"));
    }
    let inv = c.vp.inverse();
    let mut corners = [Vec3::ZERO; 8];
    for (i, p) in corners.iter_mut().enumerate() {
        let x = if i & 1 == 0 { -1. } else { 1. };
        let y = if i & 2 == 0 { -1. } else { 1. };
        let near = inv.project_point3(Vec3::new(x, y, -1.));
        let far = inv.project_point3(Vec3::new(x, y, 1.));
        let depth =
            (far - c.origin).dot((inv.project_point3(Vec3::Z) - c.origin).normalize_or_zero());
        let far = if depth > c.far {
            c.origin + (far - c.origin) * (c.far / depth)
        } else {
            far
        };
        *p = near.lerp(far, if i < 4 { lo } else { hi });
    }
    let center = corners.iter().copied().sum::<Vec3>() / 8.;
    let radius = corners
        .iter()
        .map(|&p| p.distance(center))
        .fold(0., f32::max);
    if !radius.is_finite() || radius <= 0. {
        return Err(host("singular shadow frustum"));
    }
    let up = if dir.y.abs() > 0.99 { Vec3::Z } else { Vec3::Y };
    let half = radius * (1. + 1. / res as f32);
    let mut view = Mat4::look_to_rh(center - dir * (half + pad.max(0.)), dir, up);
    let step = 2. * half / res as f32;
    view.w_axis.x = (view.w_axis.x / step).round() * step;
    view.w_axis.y = (view.w_axis.y / step).round() * step;
    Ok((
        view,
        Mat4::orthographic_rh_gl(-half, half, -half, half, 0., 2. * half + pad.max(0.)),
        center.extend(radius),
    ))
}
/// Shadow view, projection and culling sphere for light `a[1]` of cull
/// `a[0]` (`None` when the light has another type, casts onto nothing, or
/// the split is out of range). Selects the light for the next DrawShadows.
pub(super) fn matrices(e: &Engine, vm: &mut Runtime, a: &[Value], kind: i32) -> R<Option<(Mat4, Mat4, Vec4)>> {
    let id = a[0].as_native_int()?;
    let i = a[1].as_i32()? as usize;
    let g = e.gfx()?;
    let c = g.srp.get(id)?;
    let Some(l) = c.lights.get(i).filter(|l| l.kind == kind) else {
        return Ok(None);
    };
    if c.caster_bounds(i).is_none() {
        return Ok(None);
    }
    let origin = l.matrix.w_axis.truncate();
    let fwd = l.matrix.z_axis.truncate().normalize_or_zero();
    let (view, proj, sphere) = if kind == 1 {
        let split = a[2].as_i32()?;
        let count = a[3].as_i32()?;
        if !(1..=4).contains(&count) || !(0..count).contains(&split) {
            return Ok(None);
        }
        let ratios = e.layouts.vec3(vm, &a[4])?;
        let lo = if split == 0 {
            0.
        } else {
            ratios[split as usize - 1]
        };
        let hi = if split == count - 1 {
            1.
        } else {
            ratios[split as usize]
        };
        cascade(c, fwd, lo, hi, a[5].as_i32()?, f32_arg(&a[6])?)?
    } else {
        let (d, up, fov) = if kind == 2 {
            let (d, up) = face(a[2].as_i32()?)?;
            (d, up, 90. + f32_arg(&a[3])?)
        } else {
            (fwd, l.matrix.y_axis.truncate().normalize_or_zero(), l.angle)
        };
        let near = l.near.max(0.001);
        if !(0.01..180.).contains(&fov) || l.range <= near {
            return Ok(None);
        }
        (
            Mat4::look_to_rh(origin, d, up),
            Mat4::perspective_rh_gl(fov.to_radians(), 1., near, l.range),
            origin.extend(l.range),
        )
    };
    drop(g);
    e.gfx()?.srp.shadow = Some((id, i, proj * view, sphere));
    Ok(Some((view, proj, sphere)))
}
fn compute(e: &Engine, vm: &mut Runtime, a: &[Value], kind: i32) -> R<Option<Value>> {
    let Some((view, proj, sphere)) = matrices(e, vm, a, kind)? else {
        return Ok(boolean(false));
    };
    let offset = a.len() - 3;
    e.layouts.put_mat4(vm, &a[offset], view)?;
    e.layouts.put_mat4(vm, &a[offset + 1], proj)?;
    let v = vector(e, vm, sphere)?;
    put_fields(
        vm,
        &a[offset + 2],
        &[("cullingSphere", v), ("cullingPlaneCount", Value::I32(6))],
    )?;
    Ok(boolean(true))
}
pub(super) fn install(vm: &mut Runtime, e: &Shared) {
    on(
        vm,
        e,
        CULL,
        &["GetShadowCasterBounds"],
        3,
        true,
        |e, vm, a| {
            let bounds = e
                .gfx()?
                .srp
                .get(a[0].as_native_int()?)?
                .caster_bounds(a[1].as_i32()? as usize);
            let (c, b) = bounds.unwrap_or_default();
            let value = mesh::bounds_value(e, vm, c, b)?;
            put(vm, &a[2], value)?;
            Ok(boolean(bounds.is_some()))
        },
    );
    for (name, arity, kind) in [
        ("ComputePointShadowMatricesAndCullingPrimitives", 7, 2),
        ("ComputeSpotShadowMatricesAndCullingPrimitives", 5, 0),
        (
            "INTERNAL_CALL_ComputeDirectionalShadowMatricesAndCullingPrimitives",
            10,
            1,
        ),
        ("ComputeDirectionalShadowMatricesAndCullingPrimitives_Injected", 10, 1),
    ] {
        on(vm, e, CULL, &[name], arity, true, move |e, vm, a| {
            compute(e, vm, a, kind)
        });
    }
}
#[test]
fn visibility_remap_and_shadow_splits() -> anyhow::Result<()> {
    let l = Light {
        kind: 1,
        matrix: Mat4::IDENTITY,
        mask: 1,
        near: 0.1,
        range: 4.,
        angle: 45.,
    };
    let mut c = Cull {
        camera: 2,
        vp: Mat4::perspective_rh_gl(1., 1., 0.1, 100.),
        origin: Vec3::ZERO,
        far: 20.,
        lights: vec![l, l],
        map: vec![0, 1],
        probes: vec![],
        probe_map: vec![],
        objects: vec![Item {
            id: 1,
            center: -Vec3::Z * 3.,
            extents: Vec3::ONE,
            layer: 0,
            render_mask: 1,
            queue: 2000,
            casts: true,
            lights: vec![0, 1],
            probes: vec![],
        }].into(),
    };
    let planes = frustum_planes(c.vp);
    assert!(test(&planes, -Vec3::Z * 3., Vec3::ONE));
    assert!(!test(&planes, Vec3::Z * 3., Vec3::ONE));
    assert_eq!(c.indices(), [0, 1]);
    c.remap(vec![-1, 4])?;
    assert_eq!(c.indices(), [4]);
    assert!(c.remap(vec![4]).is_err());
    assert_eq!(c.caster_bounds(1), Some((-Vec3::Z * 3., Vec3::ONE)));
    let (v, p, s) = cascade(&c, -Vec3::Y, 0., 0.5, 1024, 0.1)?;
    assert!(s.w > 5. && s.w < 12.);
    assert!((p * v).project_point3(s.truncate()).abs().max_element() < 0.02);
    for i in 0..6 {
        let (f, u) = face(i)?;
        assert_eq!(f.dot(u), 0.)
    }
    Ok(())
}
