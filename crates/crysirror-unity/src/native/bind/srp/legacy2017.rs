// SPDX-License-Identifier: MPL-2.0
//! Geometry for Unity 2017's original experimental SRP light/caster queries.
use glam::{Mat4, Vec3, Vec4};
mod commands;

const BOX_EDGES: [(usize, usize); 12] = [
    (0, 1),
    (0, 2),
    (0, 4),
    (1, 3),
    (1, 5),
    (2, 3),
    (2, 6),
    (3, 7),
    (4, 5),
    (4, 6),
    (5, 7),
    (6, 7),
];
const CONE_EDGES: [(usize, usize); 8] = [
    (0, 1),
    (0, 2),
    (0, 3),
    (0, 4),
    (1, 2),
    (2, 3),
    (3, 4),
    (4, 1),
];

#[derive(Clone, Copy, Debug)]
struct Bounds {
    center: Vec3,
    extent: Vec3,
}
impl Bounds {
    fn combine(a: Self, b: Self) -> Self {
        let lo = (a.center - a.extent).min(b.center - b.extent);
        let hi = (a.center + a.extent).max(b.center + b.extent);
        Self {
            center: (lo + hi) * 0.5,
            extent: (hi - lo) * 0.5,
        }
    }
    fn squared_distance(self, p: Vec3) -> f32 {
        ((p - self.center).abs() - self.extent)
            .max(Vec3::ZERO)
            .length_squared()
    }
}

#[derive(Clone, Copy)]
struct Light {
    id: i32,
    kind: i32,
    matrix: Mat4,
    distance: f32,
    angle: f32,
    shadow_near: f32,
    mask: u32,
    shadows: bool,
    color: Vec4,
}

fn vertices_aabb(p: Vec3, e: Vec3) -> [Vec3; 8] {
    std::array::from_fn(|k| {
        p + Vec3::new(
            if k & 1 == 0 { -e.x } else { e.x },
            if k & 2 == 0 { -e.y } else { e.y },
            if k & 4 == 0 { -e.z } else { e.z },
        )
    })
}

fn spot_vertices(l: &Light) -> [Vec3; 5] {
    let p = l.matrix.w_axis.truncate();
    let radius = l.distance * (l.angle.to_radians() * 0.5).tan();
    let base = p + l.matrix.z_axis.truncate().normalize_or_zero() * l.distance;
    let right = l.matrix.x_axis.truncate().normalize_or_zero() * radius;
    let up = l.matrix.y_axis.truncate().normalize_or_zero() * radius;
    [
        p,
        base - right - up,
        base + right - up,
        base + right + up,
        base - right + up,
    ]
}

fn outside(planes: &[Vec4], points: &[Vec3]) -> bool {
    planes
        .iter()
        .any(|plane| points.iter().all(|p| plane.dot(p.extend(1.)) < 0.))
}

fn clipped_rect(
    points: &[Vec3],
    edges: &[(usize, usize)],
    eye_depth: impl Fn(Vec3) -> f32,
    world_to_clip: Mat4,
    near: f32,
    far: f32,
) -> Option<([f32; 4], i32)> {
    let mut lo = glam::Vec2::splat(f32::INFINITY);
    let mut hi = glam::Vec2::splat(f32::NEG_INFINITY);
    let mut sample = |p: Vec3| {
        let v = world_to_clip * p.extend(1.);
        if v.w.abs() > 1e-7 {
            let s = v.truncate().truncate() / v.w;
            lo = lo.min(s);
            hi = hi.max(s);
        }
    };
    let depth = points.iter().copied().map(eye_depth).collect::<Vec<_>>();
    let lo_depth = depth.iter().copied().fold(f32::INFINITY, f32::min);
    let hi_depth = depth.iter().copied().fold(f32::NEG_INFINITY, f32::max);
    for (p, d) in points.iter().zip(&depth) {
        if *d >= near {
            sample(*p);
        }
    }
    for &(a, b) in edges {
        let da = depth[a];
        let db = depth[b];
        if (da < near) != (db < near) {
            sample(points[a].lerp(points[b], (near - da) / (db - da)));
        }
    }
    let lo = (lo * 0.5 + glam::Vec2::splat(0.5)).clamp(glam::Vec2::ZERO, glam::Vec2::ONE);
    let hi = (hi * 0.5 + glam::Vec2::splat(0.5)).clamp(glam::Vec2::ZERO, glam::Vec2::ONE);
    (lo.cmple(hi).all() && hi_depth >= near && lo_depth <= far).then(|| {
        (
            [lo.x, lo.y, hi.x - lo.x, hi.y - lo.y],
            i32::from(lo_depth < near) | 2 * i32::from(hi_depth > far),
        )
    })
}

fn light_rect(
    l: &Light,
    planes: &[Vec4],
    view: Mat4,
    vp: Mat4,
    near: f32,
    far: f32,
) -> Option<([f32; 4], i32)> {
    let z = |p: Vec3| -(view * p.extend(1.)).z;
    if l.kind == 1 {
        return Some(([0., 0., 1., 1.], 0));
    }
    if l.kind == 0 {
        let points = spot_vertices(l);
        if outside(planes, &points) {
            return None;
        }
        clipped_rect(&points, &CONE_EDGES, z, vp, near, far)
    } else {
        let p = l.matrix.w_axis.truncate();
        if planes
            .iter()
            .any(|plane| plane.dot(p.extend(1.)) < -l.distance)
        {
            return None;
        }
        let points = vertices_aabb(p, Vec3::splat(l.distance));
        clipped_rect(&points, &BOX_EDGES, z, vp, near, far)
    }
}

fn lamp_color(mut rgba: Vec4, intensity: f32, convert: bool) -> Vec4 {
    rgba *= intensity;
    if convert {
        // Native final color multiplies RGBA first, then converts RGB only.
        let conv = |x: f32| {
            if x <= 0.04045 {
                x / 12.92
            } else if x <= 1. {
                ((x + 0.055) / 1.055).powf(2.4)
            } else {
                x.powf(2.2)
            }
        };
        rgba = Vec4::new(conv(rgba.x), conv(rgba.y), conv(rgba.z), rgba.w);
    }
    rgba
}

fn reaches(l: &Light, b: Bounds, layer: u32) -> bool {
    if l.mask & layer == 0 {
        return false;
    }
    if l.kind == 1 {
        return true;
    }
    let p = l.matrix.w_axis.truncate();
    if l.kind == 2 {
        return b.squared_distance(p) < l.distance * l.distance;
    }
    // Apex, far disk and its enclosing four side planes. Test the
    // world-space renderer AABB against the authored light volume.
    let f = l.matrix.z_axis.truncate().normalize_or_zero();
    let x = l.matrix.x_axis.truncate().normalize_or_zero();
    let y = l.matrix.y_axis.truncate().normalize_or_zero();
    let tan = (l.angle.to_radians() * 0.5).tan();
    let rel = b.center - p;
    let overlap = |n: Vec3, d: f32| n.dot(rel) + d + n.abs().dot(b.extent) >= 0.;
    overlap(f, 0.)
        && overlap(-f, l.distance)
        && [f * tan + x, f * tan - x, f * tan + y, f * tan - y]
            .into_iter()
            .all(|v| overlap(v, 0.))
}

use super::{
    CTX, CULL, auto, context, matrix, member, named, on, props, put_fields, renderer, static_world,
};
use crate::native::{Engine, R, Shared, anyhow_err, host, math};
use crysirror_dotnet::clr::{Runtime, Value};
use std::collections::BTreeMap;

#[derive(Default)]
pub(super) struct Results {
    cameras: Vec<i32>,
    culls: BTreeMap<isize, Cull>,
    pending: Vec<commands::Pending>,
}
struct Cull {
    renderers: Vec<(i32, u32)>,
    map: Vec<i32>,
    bounds: Vec<Option<Bounds>>,
    lights: Vec<Light>,
    shadows_enabled: bool,
    directional: DirectionalCamera,
    // Retail mutates and compacts the actual native rows on every remap.
    indices: Vec<i32>,
}
impl Cull {
    fn count(&self) -> usize {
        self.indices.len()
    }

    fn remap(&mut self, map: Vec<i32>) -> R<()> {
        if map.len() != self.map.len() || map.iter().any(|&x| x < -1) {
            return Err(host("invalid Unity 2017 light index map"));
        }
        let mut mapped = Vec::with_capacity(self.indices.len());
        for &index in &self.indices {
            let n = map.get(index as usize).ok_or_else(|| {
                host("Unity 2017 light index cannot be used for another remap")
            })?;
            if *n >= 0 {
                mapped.push(*n);
            }
        }
        self.indices = mapped;
        self.map = map;
        Ok(())
    }
}

// 5.6 DoRenderLoop_Internal receives the entire sorted camera array.
// Culling data and queued commands cannot escape that invocation.
pub(super) fn run_automatic(e: &Engine, vm: &mut Runtime, pipe: Value) -> R<()> {
    let mut cameras = Vec::new();
    for id in super::camera::cameras(e)? {
        if super::camera::culling_2017::can_render(e, vm, id)? {
            cameras.push(id);
        }
    }
    {
        let mut g = e.gfx()?;
        if g.srp.running {
            return Err(host("recursive Unity 5.6 render loop"));
        }
        g.srp.legacy2017.cameras.clone_from(&cameras);
    }
    let result = super::invoke_pipeline(e, vm, pipe, cameras, false);
    let mut g = e.gfx()?;
    g.srp.legacy2017 = Results::default();
    if result.is_err() {
        g.srp.active = false;
    }
    result
}

pub(crate) fn run_manual(e: &Engine, vm: &mut Runtime, id: i32) -> R<bool> {
    if !super::camera::sorting_2017::active(e) {
        return Ok(false);
    }
    let (f, file) = auto::static_fields(e, "UnityEngine.Rendering.GraphicsSettings")?;
    let Some(p) = f.pptr("m_CustomRenderPipeline").filter(|p| !p.is_null()) else {
        return Ok(false);
    };
    if !super::camera::culling_2017::can_render(e, vm, id)? {
        return Ok(true);
    }
    let pipe = props::resolve_pointer(e, vm, file, Some(p))?;
    if pipe.is_null() {
        return Err(host("unresolved Unity 2017 custom render pipeline"));
    }
    {
        let mut g = e.gfx()?;
        if g.srp.running {
            return Err(host("recursive Unity 2017 camera render"));
        }
        g.srp.legacy2017.cameras = vec![id];
    }
    let result = super::invoke_pipeline(e, vm, pipe, vec![id], false);
    {
        let mut g = e.gfx()?;
        // Explicit Camera.Render does not install the automatic 2017
        // pipeline into the renderer when command playback is unsupported.
        g.srp.active = false;
        g.srp.legacy2017 = Results::default();
    }
    result.map(|_| true)
}

/// Exact 64-bit original mono input value, including user-edited fixed planes.
fn inputs(e:&Engine, vm: &mut Runtime, a: &Value) -> R<Vec<u8>> {
    let v = math::deref(vm, a)?;
    let Value::Struct(s) = &v else {
        return Err(host("Unity 2017 ScriptableCullingParameters value"));
    };
    let ty = s.ty.clone();
    let size = vm
        .unmanaged_size(&ty)?
        .ok_or_else(|| host("managed culling layout"))?;
    let five=e.unity_version.starts_with("5.");
    if size != if five {super::camera::culling_2017::SIZE56} else {1552} {
        return Err(host("incorrect Unity 2017 culling ABI"));
    }
    let buf = vm.allocate_domain_storage(size, 16)?;
    let bytes = vm
        .native_typed_write(buf, &ty, &v)
        .and_then(|_| vm.read_native(buf, size));
    vm.release_domain_storage(buf)?;
    if five { super::camera::culling_2017::expand56(e,vm,&bytes?) } else { Ok(bytes?) }
}
struct DirectionalCamera {
    camera_to_world: Mat4,
    projection: Mat4,
    standard: bool,
    near: f32,
    far: f32,
    distance: f32,
    fov: f32,
    ortho: bool,
}

struct Params {
    planes: Vec<Vec4>,
    view: Mat4,
    vp: Mat4,
    near: f32,
    far: f32,
    shadow_cap: f32,
    layers: u32,
    flags: i32,
    id: i32,
    directional: DirectionalCamera,
}
impl Params {
    fn parse(bytes: &[u8]) -> R<Self> {
        let u = |at| u32::from_le_bytes(bytes[at..at + 4].try_into().unwrap());
        let f = |at| f32::from_bits(u(at));
        let n = u(192) as usize;
        if !(1..=10).contains(&n) {
            return Err(host("invalid Unity 2017 culling plane count"));
        }
        let planes = (0..n)
            .map(|i| Vec4::from_array(std::array::from_fn(|k| f(32 + 16 * i + 4 * k))))
            .collect::<Vec<_>>();
        if planes.iter().any(|p| !p.is_finite()) {
            return Err(host("non-finite culling planes"));
        }
        let mat = |at| Mat4::from_cols_array(&std::array::from_fn(|i| f(at + 4 * i)));
        let view = mat(428 + 496);
        let vp = mat(428 + 112);
        if !view.is_finite() || !vp.is_finite() {
            return Err(host("non-finite camera matrices"));
        }
        let camera_far = f(428 + 40);
        let shadow_cap = f(1056 + 5 * 16 + 12) - f(428 + 820);
        let projection = mat(428 + 304);
        let standard = (vp - projection * view)
            .to_cols_array()
            .iter()
            .all(|x| x.abs() < 1e-4)
            && (mat(428 + 240) - vp)
                .to_cols_array()
                .iter()
                .all(|x| x.abs() < 1e-4);
        let directional = DirectionalCamera {
            camera_to_world: mat(428 + 48),
            projection,
            standard,
            near: f(428 + 28),
            far: f(428 + 32),
            distance: f(416),
            fov: f(20),
            ortho: u(4) != 0,
        };
        Ok(Self {
            planes,
            view,
            vp,
            near: f(428 + 36),
            far: camera_far,
            shadow_cap: shadow_cap.min(f(416)),
            layers: u(196),
            flags: u(420) as i32,
            id: u(1404) as i32,
            directional,
        })
    }
}

fn build(e: &Engine, vm: &mut Runtime, a: &[Value]) -> R<Option<Value>> {
    context::validate(e, member(vm, &a[1], "m_Ptr")?.as_native_int()?)?;
    let p = Params::parse(&inputs(e,vm, &a[0])?)?;
    if p.flags & !(2 | 4) != 0 {
        return Err(host(
            "Unity 2017 culling flags require an unsupported renderer path",
        ));
    }
    if !e.gfx()?.srp.legacy2017.cameras.contains(&p.id) {
        return Err(host(
            "Unity 2017 cull camera is not owned by the active render context",
        ));
    }
    let (convert, shadows_enabled) = {
        let settings = e.settings()?;
        (
            settings.quality.color_space == 1,
            settings
                .quality
                .active
                .int("m_Shadows")
                .unwrap_or_else(|| settings.quality.shadows())
                != 0,
        )
    };
    let (mut lights, mut vl) = (Vec::new(), Vec::new());
    if p.flags & 4 != 0 {
        let w = e.world()?;
        let mut prepared = Vec::new();
        for &id in w.component_ids(108) {
            let x = w.obj(id)?;
            let crate::native::world::Kind::Component(c) = &x.kind else {
                continue;
            };
            if !c.enabled || !w.active_in_hierarchy(c.go) {
                continue;
            }
            let m = super::mask(&c.fields, "m_CullingMask");
            if m & p.layers == 0 {
                continue;
            }
            let t = w.transform_of(c.go)?;
            let matrix =
                Mat4::from_rotation_translation(w.world_rotation(t)?, w.world_position(t)?);
            let f = &c.fields;
            let kind = f.int("m_Type").unwrap_or(2) as i32;
            if !(0..=2).contains(&kind)
                || f.int("m_RenderMode") == Some(2)
                || f.pptr("m_Cookie").is_some_and(|p| !p.is_null())
            {
                return Err(host(
                    "Unity 2017 light type, vertex mode or cookie is unsupported by this cull path",
                ));
            }
            let color = f
                .components("m_Color")
                .filter(|v| v.len() == 4)
                .map_or(Vec4::ONE, |v| Vec4::from_slice(&v));
            let intensity = f.float("m_Intensity").unwrap_or(1.) as f32;
            let l = Light {
                id,
                kind,
                matrix,
                mask: m,
                distance: f.float("m_Range").unwrap_or(10.) as f32,
                angle: f.float("m_SpotAngle").unwrap_or(30.) as f32,
                shadow_near: f
                    .float("m_Shadows.m_NearPlane")
                    .or_else(|| f.fields("m_Shadows").and_then(|s| s.float("m_NearPlane")))
                    .unwrap_or(0.2) as f32,
                shadows: f
                    .int("m_Shadows.m_Type")
                    .or_else(|| f.fields("m_Shadows").and_then(|s| s.int("m_Type")))
                    .unwrap_or(0)
                    != 0,
                color: lamp_color(color, intensity, convert),
            };
            if let Some((rect, flags)) = light_rect(&l, &p.planes, p.view, p.vp, p.near, p.far) {
                prepared.push((l, rect, flags));
            }
        }
        drop(w);
        prepared.sort_by_key(|(l, _, _)| {
            if l.kind == 1 {
                0
            } else if l.kind == 0 {
                1
            } else {
                2
            }
        });
        for (l, r, flags) in prepared {
            let fields = [
                ("instanceId", Value::I32(l.id)),
                ("lightType", Value::I32(l.kind)),
                ("flags", Value::I32(flags)),
                ("range", Value::F32(l.distance)),
                ("spotAngle", Value::F32(l.angle)),
                ("screenRect", e.layouts.new_rect(vm, r)?),
                ("finalColor", e.layouts.new_color(vm, l.color.to_array())?),
                ("localToWorld", matrix(e, vm, l.matrix)?),
            ];
            vl.push(named(
                e,
                vm,
                "UnityEngine.Experimental.Rendering.VisibleLight",
                &fields,
            )?);
            lights.push(l);
        }
    }
    // Reflection/occlusion data paths require actual renderer resources; do
    // not substitute the 2018 approximation or silently invent probes.
    for (class, reason) in [
        (215, "reflection probes"),
        (205, "LOD groups"),
        (120, "line renderers"),
        (96, "trail renderers"),
        (199, "particle renderers"),
        (212, "sprite renderers"),
        (154, "terrain"),
    ] {
        if !super::visible(e, class, p.layers)?.is_empty() {
            return Err(host(format!(
                "Unity 2017 SRP culling does not yet support {reason}"
            )));
        }
    }
    if p.flags & 2 != 0 {
        let source = {
            let w = e.world()?;
            let g = w.go(w.owner(p.id)?)?;
            w.scenes
                .iter()
                .find(|s| s.handle == g.scene)
                .and_then(|s| s.source_file)
        };
        if let Some(source) = source {
            let files = e.files()?;
            if files
                .files
                .get(source)
                .is_some_and(|f| f.file.objects.iter().any(|o| o.class_id == 363))
            {
                return Err(host("Unity 2017 SRP baked occlusion data is unsupported"));
            }
        }
    }
    let mut bounds = vec![None; lights.len()];
    let mut indices = Vec::new();
    let mut renderers = Vec::new();
    for (id, layer) in static_world::candidates(e).map_err(anyhow_err)? {
        let layer = 1u32.wrapping_shl(layer as u32);
        if layer & p.layers == 0 {
            continue;
        }
        let (center, extent) = renderer::world_bounds(e, vm, id)?;
        let b = Bounds { center, extent };
        let (f, _) = props::component_fields(e, id)?;
        let z = -(p.view * center.extend(1.)).z;
        let z_radius = p.view.row(2).truncate().abs().dot(extent);
        let in_view = super::test(&p.planes, b.center, b.extent);
        if in_view && f.int("m_CastShadows") != Some(3) {
            renderers.push((id, layer));
        }
        let eligible = lights
            .iter()
            .enumerate()
            .filter(|(_, l)| reaches(l, b, layer));
        for (i, l) in eligible {
            if in_view && f.int("m_CastShadows") != Some(3) {
                indices.push(i as i32);
            }
            if l.shadows && f.int("m_CastShadows") != Some(0) && z - z_radius <= p.shadow_cap {
                bounds[i] = Some(bounds[i].map_or(b, |x| Bounds::combine(x, b)));
            }
        }
    }
    if e.unity_version.starts_with("5.") {
        // 5.6 returns fresh arrays. 2017 populates caller-owned List<T>s.
        let l=e.managed_type(vm,"UnityEngine.Experimental.Rendering.VisibleLight")?;
        let p=e.managed_type(vm,"UnityEngine.Experimental.Rendering.VisibleReflectionProbe")?;
        let lights=Value::Object(vm.new_array(l,vl)?);
        let probes=Value::Object(vm.new_array(p,Vec::new())?);
        put_fields(vm,&a[2],&[("visibleLights",lights),("visibleReflectionProbes",probes)])?;
    } else {
    for (n, v) in [
        ("visibleLights", vl),
        ("visibleReflectionProbes", vec![]),
        ("visibleOffscreenVertexLights", vec![]),
    ] {
        let list = member(vm, &a[2], n)?.as_object()?;
        vm.list_assign(list, v)?;
    }
    }
    let id = {
        let mut g = e.gfx()?;
        let srp = &mut g.srp;
        srp.serial = srp
            .serial
            .checked_add(1)
            .ok_or_else(|| host("Unity 2017 cull result handle overflow"))?;
        srp.legacy2017.culls.insert(
            srp.serial,
            Cull {
                renderers,
                map: (0..lights.len() as i32).collect(),
                bounds,
                lights,
                shadows_enabled,
                directional: p.directional,
                indices,
            },
        );
        srp.serial
    };
    if e.unity_version.starts_with("5.") {
        put_fields(vm,&a[2],&[("cullResults",Value::NativeInt(id))])?;
        return Ok(None);
    }
    let filter = named(
        e,
        vm,
        "UnityEngine.Experimental.Rendering.FilterResults",
        &[("m_CullResults", Value::NativeInt(id))],
    )?;
    put_fields(
        vm,
        &a[2],
        &[
            ("visibleRenderers", filter),
            ("cullResults", Value::NativeInt(id)),
        ],
    )?;
    Ok(None)
}

impl Results {
    fn cull(&self, ptr: isize) -> R<&Cull> {
        self.culls
            .get(&ptr)
            .ok_or_else(|| host("expired Unity 2017 CullResults"))
    }
}

/// Unity 2017.4.24f1 0x6597c0 -> 0x4785f0, not the later SRP contract:
/// absent geometry does not disable the light, and spots write no split
/// planes in this path, with cullingSphere.w explicitly negative infinity.
fn spot_shadow(e: &Engine, vm: &mut Runtime, a: &[Value]) -> R<Option<Value>> {
    let (valid, view, proj) = {
        let g = e.gfx()?;
        let c = g.srp.legacy2017.cull(a[0].as_native_int()?)?;
        match c.lights.get(a[1].as_i32()? as usize) {
            Some(l) if c.shadows_enabled && l.kind == 0 && l.shadows => {
                // 4B71E0 even preserves inverted/degenerate near/far.
                // The second clip clamp is intentionally applied last.
                let far = l.distance;
                let near = (far * 0.01).min(0.1).max(l.shadow_near);
                let d = near - far;
                let cot = 1. / (0.5 * l.angle.to_radians()).tan();
                let proj = Mat4::from_cols(
                    Vec4::new(cot, 0., 0., 0.),
                    Vec4::new(0., cot, 0., 0.),
                    Vec4::new(0., 0., (near + far) / d, -1.),
                    Vec4::new(0., 0., (near * 2. * far) / d, 0.),
                );
                let view = Mat4::from_scale(Vec3::new(1., 1., -1.)) * l.matrix.inverse();
                (true, view, proj)
            }
            _ => (false, Mat4::IDENTITY, Mat4::IDENTITY),
        }
    };
    e.layouts.put_mat4(vm, &a[2], view)?;
    e.layouts.put_mat4(vm, &a[3], proj)?;
    let layout = e
        .layouts
        .get(vm, "UnityEngine.Experimental.Rendering.ShadowSplitData")?;
    let split = vm.default_value(&layout.ty)?;
    math::put(vm, &a[4], split)?;
    let sphere = super::vector(e, vm, Vec3::ZERO.extend(f32::NEG_INFINITY))?;
    put_fields(vm, &a[4], &[("cullingSphere", sphere)])?;
    Ok(math::boolean(valid))
}

// Native 0x659830 -> 0x478230. Cube-space rows and split-plane
// selection are independent of the light's Transform rotation and FOV bias.
const POINT_ROWS: [[Vec3; 3]; 6] = [
    [Vec3::NEG_Z, Vec3::NEG_Y, Vec3::NEG_X],
    [Vec3::Z, Vec3::NEG_Y, Vec3::X],
    [Vec3::X, Vec3::Z, Vec3::NEG_Y],
    [Vec3::X, Vec3::NEG_Z, Vec3::Y],
    [Vec3::X, Vec3::NEG_Y, Vec3::NEG_Z],
    [Vec3::NEG_X, Vec3::NEG_Y, Vec3::Z],
];
const POINT_SPLIT: [[usize; 4]; 6] = [
    [0, 1, 2, 3],
    [4, 5, 6, 7],
    [0, 4, 8, 9],
    [1, 5, 10, 11],
    [2, 6, 8, 10],
    [3, 7, 9, 11],
];
const POINT_DIAGONAL: [Vec3; 12] = [
    Vec3::new(1., 1., 0.),
    Vec3::new(1., -1., 0.),
    Vec3::new(1., 0., 1.),
    Vec3::new(1., 0., -1.),
    Vec3::new(-1., 1., 0.),
    Vec3::new(-1., -1., 0.),
    Vec3::new(-1., 0., 1.),
    Vec3::new(-1., 0., -1.),
    Vec3::new(0., 1., 1.),
    Vec3::new(0., 1., -1.),
    Vec3::new(0., -1., 1.),
    Vec3::new(0., -1., -1.),
];

fn point_shadow(e: &Engine, vm: &mut Runtime, a: &[Value]) -> R<Option<Value>> {
    let (light, face) = {
        let g = e.gfx()?;
        let c = g.srp.legacy2017.cull(a[0].as_native_int()?)?;
        let i = a[1].as_i32()? as usize;
        let face = a[2].as_i32()? as usize;
        (
            c.lights
                .get(i)
                .copied()
                .filter(|l| c.shadows_enabled && l.kind == 2 && l.shadows),
            face,
        )
    };
    // Count (4), ten fixed planes (160), culling sphere (16).
    let mut bytes = [0u8; 180];
    bytes[176..].copy_from_slice(&f32::NEG_INFINITY.to_le_bytes());
    let (valid, view, proj) = if let Some((l, &[x, y, z])) = light.zip(POINT_ROWS.get(face)) {
        let origin = l.matrix.w_axis.truncate();
        let view = Mat4::from_cols(
            Vec4::new(x.x, y.x, z.x, 0.),
            Vec4::new(x.y, y.y, z.y, 0.),
            Vec4::new(x.z, y.z, z.z, 0.),
            Vec4::new(-x.dot(origin), -y.dot(origin), -z.dot(origin), 1.),
        );
        // The original 90-degree plane set does not widen when FOV bias
        // changes the projection (used for cubemap PCF edge padding).
        bytes[..4].copy_from_slice(&4i32.to_le_bytes());
        for (slot, i) in POINT_SPLIT[face].into_iter().enumerate() {
            let n = POINT_DIAGONAL[i] * std::f32::consts::FRAC_1_SQRT_2;
            for (j, f) in n.extend(-n.dot(origin)).to_array().into_iter().enumerate() {
                let offset = 4 + slot * 16 + j * 4;
                bytes[offset..offset + 4].copy_from_slice(&f.to_le_bytes());
            }
        }
        let near = (l.distance * 0.01).min(0.1).max(l.shadow_near);
        let far = l.distance * 1.01;
        let d = near - far;
        let angle = (90. + math::f32_arg(&a[3])?) * 0.5 / 360. * 2. * std::f32::consts::PI;
        let (sin, cos) = angle.sin_cos();
        let cot = cos / sin;
        let proj = Mat4::from_cols(
            Vec4::new(cot, 0., 0., 0.),
            Vec4::new(0., cot, 0., 0.),
            Vec4::new(0., 0., (near + far) / d, -1.),
            Vec4::new(0., 0., (near * 2. * far) / d, 0.),
        );
        (true, view, proj)
    } else {
        (false, Mat4::IDENTITY, Mat4::IDENTITY)
    };
    let ty = e
        .layouts
        .get(vm, "UnityEngine.Experimental.Rendering.ShadowSplitData")?
        .ty;
    if vm.unmanaged_size(&ty)? != Some(bytes.len()) {
        return Err(host("incorrect Unity 2017 ShadowSplitData layout"));
    }
    let mem = vm.allocate_domain_storage(bytes.len(), 16)?;
    let split = vm
        .write_native(mem, &bytes)
        .and_then(|_| vm.native_typed_read(mem, &ty));
    vm.release_domain_storage(mem)?;
    e.layouts.put_mat4(vm, &a[4], view)?;
    e.layouts.put_mat4(vm, &a[5], proj)?;
    math::put(vm, &a[6], split?)?;
    Ok(math::boolean(valid))
}

// Standard mono, symmetric projection branch of 2017.4's 0x478a30.
// The published shadow distance is not QualitySettings.shadowDistance,
// which instead filters casters before this computation.
impl DirectionalCamera {
    fn sphere(&self, start: f32, end: f32) -> R<Option<Vec4>> {
        if !self.standard {
            return Err(host(
                "Unity 2017 directional shadows require a standard mono projection",
            ));
        }
        let inv = self.projection.inverse();
        let (near_corner, far_corner) = (
            inv.project_point3(Vec3::new(1., 1., -1.)),
            inv.project_point3(Vec3::new(1., 1., 1.)),
        );
        let r = far_corner.length() / self.far;
        let r2 = r * r;
        let fade = 0.4
            * if self.ortho {
                1.
            } else {
                (1. - self.fov / 180.).clamp(0., 1.)
            };
        let cap =
            ((r2 * (1. - fade) * (1. - fade) - r2 * fade * fade + fade * fade).sqrt() + fade) / r2;
        let blend = (cap * self.distance - self.near) / (self.far - self.near);
        if blend <= 1e-5 || !blend.is_finite() {
            return Ok(None);
        }
        let a = near_corner.lerp(far_corner, blend * start);
        let b = near_corner.lerp(far_corner, blend * end);
        let delta = a.z - b.z;
        if !(delta > 0.) || !a.is_finite() || !b.is_finite() {
            return Err(host("unsupported Unity 2017 directional cascade ratios"));
        }
        let r0 = a.truncate().length_squared();
        let r1 = b.truncate().length_squared();
        // 39E360 chooses a diagonal pair when it encloses the other
        // corners, otherwise the symmetric eight-corner circumsphere.
        let center = (0.5 * (delta + (r1 - r0) / delta)).clamp(0., delta);
        let radius = (r0 + center * center)
            .max(r1 + (delta - center) * (delta - center))
            .sqrt();
        let position = self
            .camera_to_world
            .transform_point3(Vec3::new(0., 0., a.z - center));
        Ok(Some(position.extend(radius)))
    }
}

fn directional_shadow(e: &Engine, vm: &mut Runtime, a: &[Value]) -> R<Option<Value>> {
    let i = a[1].as_i32()? as usize;
    let split = a[2].as_i32()? as usize;
    let count = a[3].as_i32()? as usize;
    let ratios = e.layouts.vec3(vm, &a[4])?;
    let resolution = a[5].as_i32()? as f32;
    let pad = math::f32_arg(&a[6])?;
    let mut view = Mat4::IDENTITY;
    let mut proj = Mat4::IDENTITY;
    let mut sphere = Vec3::ZERO.extend(f32::NEG_INFINITY);
    let mut valid = false;
    {
        let g = e.gfx()?;
        let c = g.srp.legacy2017.cull(a[0].as_native_int()?)?;
        if let Some(l) = c.lights.get(i).filter(|l| l.kind == 1 && l.shadows)
            && (1..=4).contains(&count)
            && split < count
        {
            if !c.shadows_enabled || c.bounds[i].is_none() {
                proj = Mat4::orthographic_rh_gl(-1., 1., -1., 1., 0.1, 10.);
            } else {
                if !ratios.is_finite() || !pad.is_finite() || resolution <= 0. {
                    return Err(host("unsupported Unity 2017 directional shadow settings"));
                }
                let start = if split == 0 { 0. } else { ratios[split - 1] };
                let end = if split == count - 1 {
                    1.
                } else {
                    ratios[split]
                };
                if let Some(s) = c.directional.sphere(start, end)? {
                    sphere = s;
                    let r = sphere.w;
                    let half = r * if count > 1 { 1. + 10. / resolution } else { 1. };
                    let x = l.matrix.x_axis.truncate();
                    let y = l.matrix.y_axis.truncate();
                    let z = l.matrix.z_axis.truncate();
                    let center = sphere.truncate();
                    let step = 2. * half / resolution;
                    let snap = |v: f64| (v - v % step as f64) as f32;
                    let eye_x = snap(x.as_dvec3().dot(center.as_dvec3()));
                    let eye_y = snap(y.as_dvec3().dot(center.as_dvec3()));
                    let eye_z = z.dot(center) - 1.2 * r;
                    view = Mat4::from_cols(
                        Vec4::new(x.x, y.x, -z.x, 0.),
                        Vec4::new(x.y, y.y, -z.y, 0.),
                        Vec4::new(x.z, y.z, -z.z, 0.),
                        Vec4::new(-eye_x, -eye_y, eye_z, 1.),
                    );
                    proj = Mat4::orthographic_rh_gl(
                        -half,
                        half,
                        -half,
                        half,
                        0.1 * r - 10. * pad.max(0.),
                        2.3 * r,
                    );
                    valid = true;
                }
            }
        }
    }
    e.layouts.put_mat4(vm, &a[7], view)?;
    e.layouts.put_mat4(vm, &a[8], proj)?;
    let layout = e
        .layouts
        .get(vm, "UnityEngine.Experimental.Rendering.ShadowSplitData")?;
    let split = vm.default_value(&layout.ty)?;
    math::put(vm, &a[9], split)?;
    let sphere = super::vector(e, vm, sphere)?;
    put_fields(vm, &a[9], &[("cullingSphere", sphere)])?;
    Ok(math::boolean(valid))
}

pub(super) fn install(vm: &mut Runtime, e: &Shared) {
    on(
        vm,
        e,
        CULL,
        &["INTERNAL_CALL_Internal_Cull"],
        3,
        true,
        build,
    );
    on(
        vm,
        e,
        CULL,
        &["ComputeSpotShadowMatricesAndCullingPrimitives"],
        5,
        true,
        spot_shadow,
    );
    on(
        vm,
        e,
        CULL,
        &["ComputePointShadowMatricesAndCullingPrimitives"],
        7,
        true,
        point_shadow,
    );
    on(
        vm,
        e,
        CULL,
        &["INTERNAL_CALL_ComputeDirectionalShadowMatricesAndCullingPrimitives"],
        10,
        true,
        directional_shadow,
    );
    commands::install(vm, e);
    on(vm, e, CULL, &["FillLightIndices"], 2, true, |e, vm, a| {
        let indices = e.gfx()?.srp.legacy2017
            .cull(a[0].as_native_int()?)?.indices.clone();
        super::compute::fill_indices_2017(e, vm, &a[1], &indices)?;
        Ok(None)
    });
    on(
        vm,
        e,
        CULL,
        &["GetLightIndicesCount"],
        1,
        true,
        |e, _, a| {
            let n = e.gfx()?.srp.legacy2017.cull(a[0].as_native_int()?)?.count();
            Ok(Some(Value::I32(
                i32::try_from(n).map_err(|_| host("too many light indices"))?,
            )))
        },
    );
    on(vm, e, CULL, &["GetLightIndexMap"], 1, true, |e, vm, a| {
        let map = e
            .gfx()?
            .srp
            .legacy2017
            .cull(a[0].as_native_int()?)?
            .map
            .clone();
        let ty = vm.builtin("System.Int32");
        Ok(Some(Value::Object(vm.new_array(
            ty,
            map.into_iter().map(Value::I32).collect(),
        )?)))
    });
    on(vm, e, CULL, &["SetLightIndexMap"], 2, true, |e, vm, a| {
        let map = vm
            .array_values(&a[1])?
            .iter()
            .map(Value::as_i32)
            .collect::<R<Vec<_>>>()?;
        let mut g = e.gfx()?;
        let c = g
            .srp
            .legacy2017
            .culls
            .get_mut(&a[0].as_native_int()?)
            .ok_or_else(|| host("expired Unity 2017 CullResults"))?;
        c.remap(map)?;
        Ok(None)
    });
    on(
        vm,
        e,
        CULL,
        &["GetShadowCasterBounds"],
        3,
        true,
        |e, vm, a| {
            let b = e
                .gfx()?
                .srp
                .legacy2017
                .cull(a[0].as_native_int()?)?
                .bounds
                .get(a[1].as_i32()? as usize)
                .copied()
                .flatten();
            let (c, v) = b.map_or((Vec3::ZERO, Vec3::ZERO), |b| (b.center, b.extent));
            let v = super::mesh::bounds_value(e, vm, c, v)?;
            math::put(vm, &a[2], v)?;
            Ok(math::boolean(b.is_some()))
        },
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        managed::{Fields, Value as F},
        native::{
            bind,
            gfx::{MeshData, SubMesh},
            session,
        },
    };
    use std::{collections::HashMap, fs, path::PathBuf};

    struct Case {
        rows: Vec<(String, [f32; 12])>,
        bounds: Vec<(f32, [f32; 6])>,
        count: f32,
        remapped: Option<f32>,
    }
    fn oracle(source: &str) -> HashMap<String, Case> {
        let mut out = HashMap::new();
        let mut current = String::new();
        for line in source.lines() {
            let fields = line.split_whitespace().collect::<Vec<_>>();
            match fields[0] {
                "case" => {
                    current = fields[1].into();
                    out.insert(
                        current.clone(),
                        Case {
                            rows: vec![],
                            bounds: vec![],
                            count: 0.,
                            remapped: None,
                        },
                    );
                }
                "count" if fields[1] == "remap" => {
                    out.get_mut(&current).unwrap().remapped = Some(fields[2].parse().unwrap())
                }
                "count" => out.get_mut(&current).unwrap().count = fields[1].parse().unwrap(),
                "light" => {
                    let kind = match fields[2] {
                        "Directional" => 1.,
                        "Spot" => 0.,
                        "Point" => 2.,
                        _ => panic!(),
                    };
                    let mut v = [kind; 12];
                    for (i, t) in fields[3..].iter().enumerate() {
                        v[i + 1] = t.parse().unwrap();
                    }
                    out.get_mut(&current)
                        .unwrap()
                        .rows
                        .push((fields[1].into(), v));
                }
                "bound" => {
                    let values = fields[3..]
                        .iter()
                        .filter_map(|v| {
                            v.trim_matches(|c| matches!(c, '(' | ')' | ','))
                                .parse::<f32>()
                                .ok()
                        })
                        .collect::<Vec<_>>();
                    out.get_mut(&current)
                        .unwrap()
                        .bounds
                        .push((f32::from(fields[2] == "True"), values.try_into().unwrap()));
                }
                _ => {}
            }
        }
        out
    }

    fn position(e: &Engine, vm: &mut Runtime, core: usize, id: i32, p: Vec3) -> anyhow::Result<()> {
        let tr = {
            let w = e.world()?;
            w.wrapper(w.transform_of(id)?)?
        };
        let v = e.layouts.new_vec3(vm, p)?;
        vm.invoke(
            vm.find_method(core, "UnityEngine.Transform", "set_position", 1)?,
            &[tr, v],
        )?;
        Ok(())
    }
    fn set(e: &Engine, id: i32, k: &str, v: F) -> R<()> {
        props::update_fields(e, id, |f| props::set_field(f, k, v))
    }

    #[test]
    #[ignore = "requires installed EC Unity 2017 Mono and the original Wine SRP result fixture"]
    fn installed_ec_2017_srp_lights_use_real_camera_render_callback() -> anyhow::Result<()> {
        let native = oracle(include_str!(
            "../../../../tests/fixtures/legacy-cull-2017-retail.txt"
        ));
        let dir = PathBuf::from(std::env::var("UNITY_MODULES_2017")?);
        let source =
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/LegacyCull2017.cs");
        let output =
            std::env::temp_dir().join(format!("crysirror-legacy-cull-{}.dll", std::process::id()));
        let compiled = std::process::Command::new("mcs")
            .args([
                "-sdk:4.5",
                "-target:library",
                &format!("-out:{}", output.display()),
                &format!("-r:{}", dir.join("UnityEngine.CoreModule.dll").display()),
                &format!("-r:{}", dir.join("UnityEngine.dll").display()),
            ])
            .arg(source)
            .status()?;
        anyhow::ensure!(
            compiled.success(),
            "could not compile managed Unity 2017 SRP fixture"
        );
        let bytes = fs::read(&output);
        fs::remove_file(output)?;
        let bytes = bytes?;
        let mut vm = Runtime::with_game_config(Default::default());
        vm.load_assembly(&fs::read(dir.join("mscorlib.dll"))?)?;
        let core = vm.load_assembly(&fs::read(dir.join("UnityEngine.CoreModule.dll"))?)?;
        let fixture = vm.load_assembly(&bytes)?;
        let e = session::empty_engine("2017.4.24f1", [1290, 683]);
        bind::install(&mut vm, &e);
        let scene = e.world()?.new_scene("Fixture", "Fixture.unity", 0);
        e.world()?.active_scene = scene;
        e.settings()?.quality.color_space = 1;
        let cg = bind::core::create_game_object(&e, &mut vm, None, "CullingFixtureCamera", false)?;
        let ct = vm.find_type(core, "UnityEngine.Camera")?;
        let cam = bind::core::add_component(&e, &mut vm, cg, &ct)?;
        let arg = e.world()?.wrapper(cam)?;
        let bit = 1i64 << 28;
        set(&e, cam, "m_CullingMask", F::Int(bit))?;
        let mut ids = HashMap::new();
        let mut gos = HashMap::new();
        for (n, kind, p, r, angle, m, layer, intensity) in [
            ("dirA", 1, Vec3::ZERO, 2., 30., bit, 28, 2.),
            ("pointA", 2, Vec3::new(2., 0., 8.), 1., 30., bit, 28, 2.),
            ("spotA", 0, Vec3::new(0., 0., 1.), 9., 30., bit, 28, 2.),
            ("pointB", 2, Vec3::new(-3., 1., 13.), 2., 30., bit, 28, 2.),
            ("dirB", 1, Vec3::ZERO, 2., 30., bit, 28, 1.),
            ("spotB", 0, Vec3::new(-1., 1., 4.), 3., 45., bit, 28, 2.),
            ("wrongLayer", 2, Vec3::new(0., 0., 3.), 1., 30., bit, 27, 2.),
            (
                "wrongMask",
                2,
                Vec3::new(0., 0., 9.),
                1.,
                30.,
                1 << 19,
                28,
                2.,
            ),
        ] {
            let go = bind::core::create_game_object(&e, &mut vm, None, n, false)?;
            e.world()?.go_mut(go)?.layer = layer;
            position(&e, &mut vm, core, go, p)?;
            let lt = vm.find_type(core, "UnityEngine.Light")?;
            let l = bind::core::add_component(&e, &mut vm, go, &lt)?;
            props::update_fields(&e, l, |f| {
                f.0.extend([
                    ("m_Type".into(), F::Int(kind)),
                    ("m_Range".into(), F::Float(r)),
                    ("m_SpotAngle".into(), F::Float(angle)),
                    ("m_Intensity".into(), F::Float(intensity)),
                    ("m_Color".into(), F::Floats(vec![0.2, 0.4, 1., 0.7])),
                    ("m_CullingMask".into(), F::Int(m)),
                    (
                        "m_Shadows".into(),
                        F::Struct(Fields(vec![("m_Type".into(), F::Int(1))])),
                    ),
                ]);
            })?;
            ids.insert(n, l);
            gos.insert(n, go);
        }
        let cube = bind::core::create_game_object(&e, &mut vm, None, "Cube", false)?;
        e.world()?.go_mut(cube)?.layer = 28;
        position(&e, &mut vm, core, cube, Vec3::new(0., 0., 5.))?;
        let ty = vm.find_type(core, "UnityEngine.MeshFilter")?;
        let filter = bind::core::add_component(&e, &mut vm, cube, &ty)?;
        let ty = vm.find_type(core, "UnityEngine.MeshRenderer")?;
        let rend = bind::core::add_component(&e, &mut vm, cube, &ty)?;
        set(&e, rend, "m_CastShadows", F::Int(1))?;
        let mo = vm.new_object(&vm.find_type(core, "UnityEngine.Mesh")?)?;
        let mid = bind::material::new_asset(&e, &mut vm, mo, 43, "FixtureCube", Fields::default())?;
        props::set_object(&e, filter, "m_Mesh", &Value::Object(mo))?;
        let mut mesh = MeshData::default();
        mesh.positions = vertices_aabb(Vec3::ZERO, Vec3::splat(0.5)).to_vec();
        mesh.bounds = (Vec3::ZERO, Vec3::splat(0.5));
        mesh.submeshes.push(SubMesh {
            indices: vec![0, 1, 2, 4, 6, 7],
            ..Default::default()
        });
        e.gfx()?.store_mesh(mid, mesh);

        vm.invoke_static(fixture, "CryLegacyCullFixture", "Configure", &[])?;
        let capture = |vm: &mut Runtime, remap: bool| -> anyhow::Result<Vec<f32>> {
            let v = vm
                .invoke_static(
                    fixture,
                    "CryLegacyCullFixture",
                    "Run",
                    &[arg.clone(), Value::I32(i32::from(remap))],
                )?
                .unwrap();
            Ok(vm
                .array_values(&v)?
                .iter()
                .map(math::f32_arg)
                .collect::<R<Vec<_>>>()?)
        };
        let compare = |vm: &mut Runtime, n: &str| -> anyhow::Result<()> {
            let case = &native[n];
            let mut expected = vec![1., case.rows.len() as f32, 0., 0.];
            for (name, line) in &case.rows {
                expected.push(ids[name.as_str()] as f32);
                expected.extend(line);
            }
            expected.push(case.count);
            expected.extend([0.; 7]);
            for (ok, b) in &case.bounds {
                expected.push(*ok);
                expected.extend(b);
            }
            expected.extend([0.; 7]);
            expected.extend((0..case.rows.len()).map(|i| i as f32));
            if let Some(c) = case.remapped {
                expected.extend([c, -1., 4., -1., -1., 4., -1., 0., 1., 2.]);
            }
            let got = capture(vm, case.remapped.is_some())?;
            assert_eq!(got.len(), expected.len(), "{n}: {got:?}");
            let bad = (0..got.len())
                .filter(|&i| (got[i] - expected[i]).abs() > 2e-4)
                .map(|i| (i, got[i], expected[i]))
                .collect::<Vec<_>>();
            anyhow::ensure!(bad.is_empty(), "{n}: {bad:?}");
            Ok(())
        };
        let spot_native = include_str!("../../../../tests/fixtures/legacy-spot-2017-retail.txt");
        let check_spot = |vm: &mut Runtime, name: &str| -> anyhow::Result<()> {
            let line = spot_native
                .split("\ncase ")
                .find(|x| x.starts_with(&format!("{name} ")))
                .ok_or_else(|| anyhow::anyhow!("missing original spot-shadow fixture {name}"))?;
            let mut expected = Vec::new();
            for row in line.lines().skip(1) {
                let mut parts = row.split_whitespace();
                match parts.next() {
                    Some("spot") => {
                        expected.push(parts.next().unwrap().parse::<f32>()?);
                        expected.push(if parts.next() == Some("True") { 1. } else { 0. });
                        expected.push(parts.next().unwrap().parse::<f32>()?);
                    }
                    Some("sphere" | "view" | "proj") => {
                        for p in parts {
                            expected.push(if p == "-Infinity" {
                                f32::NEG_INFINITY
                            } else {
                                p.parse()?
                            });
                        }
                    }
                    a => anyhow::bail!("invalid original spot data {a:?}"),
                }
            }
            let got = vm
                .invoke_static(
                    fixture,
                    "CryLegacyCullFixture",
                    "RunSpot",
                    &[arg.clone(), Value::I32(i32::from(name == "wrongKind"))],
                )?
                .unwrap();
            let got = vm
                .array_values(&got)?
                .iter()
                .map(math::f32_arg)
                .collect::<R<Vec<_>>>()?;
            assert_eq!(got.len(), expected.len(), "{name}: {got:?}");
            for (i, (actual, orig)) in got.into_iter().zip(expected).enumerate() {
                assert!(
                    actual == orig || (actual - orig).abs() < 2e-4,
                    "spot {name} value {i}: got {actual}, original {orig}"
                );
            }
            Ok(())
        };
        let point_native = include_str!("../../../../tests/fixtures/legacy-point-2017-retail.txt");
        let check_point = |vm: &mut Runtime, name: &str| -> anyhow::Result<()> {
            let prefix = format!("{name}\n");
            let line = point_native
                .split("case ")
                .find(|x| x.starts_with(&prefix))
                .ok_or_else(|| anyhow::anyhow!("missing original point-shadow fixture {name}"))?;
            let expected = line[prefix.len()..]
                .split_whitespace()
                .map(|x| match x {
                    "-Infinity" => Ok(f32::NEG_INFINITY),
                    "Infinity" => Ok(f32::INFINITY),
                    _ => x.parse::<f32>(),
                })
                .collect::<Result<Vec<_>, _>>()?;
            let got = vm
                .invoke_static(
                    fixture,
                    "CryLegacyCullFixture",
                    "RunPoint",
                    &[
                        arg.clone(),
                        Value::I32(i32::from(name == "wrongKind")),
                        Value::I32(i32::from(name == "edges")),
                    ],
                )?
                .unwrap();
            let got = vm
                .array_values(&got)?
                .iter()
                .map(math::f32_arg)
                .collect::<R<Vec<_>>>()?;
            assert_eq!(got.len(), expected.len(), "point {name}");
            for (n, (actual, orig)) in got.into_iter().zip(expected).enumerate() {
                assert!(
                    actual == orig || (actual - orig).abs() < 2e-4,
                    "point {name} word {n}: got {actual}, original {orig}"
                );
            }
            Ok(())
        };
        let dir_native =
            include_str!("../../../../tests/fixtures/legacy-directional-2017-retail.txt");
        let check_dir = |vm: &mut Runtime, name: &str| -> anyhow::Result<()> {
            let prefix = format!("{name}\n");
            let line = dir_native
                .split("case ")
                .find(|x| x.starts_with(&prefix))
                .ok_or_else(|| {
                    anyhow::anyhow!("missing original directional-shadow fixture {name}")
                })?;
            let expected = line[prefix.len()..]
                .split_whitespace()
                .map(|x| match x {
                    "-Infinity" => Ok(f32::NEG_INFINITY),
                    "Infinity" => Ok(f32::INFINITY),
                    _ => x.parse::<f32>(),
                })
                .collect::<Result<Vec<_>, _>>()?;
            let got = vm
                .invoke_static(
                    fixture,
                    "CryLegacyCullFixture",
                    "RunDirectional",
                    &[arg.clone(), Value::I32(i32::from(name == "wrongKind"))],
                )?
                .unwrap();
            let got = vm
                .array_values(&got)?
                .iter()
                .map(math::f32_arg)
                .collect::<R<Vec<_>>>()?;
            assert_eq!(got.len(), expected.len(), "directional {name}");
            let mut bad = Vec::new();
            for (n, (actual, orig)) in got.into_iter().zip(expected).enumerate() {
                if !(actual == orig || (actual - orig).abs() < (2e-5_f32).max(orig.abs() * 7e-5))
                    && bad.len() < 12
                {
                    bad.push((n / 42, n % 42, actual, orig));
                }
            }
            anyhow::ensure!(bad.is_empty(), "directional {name}: {bad:?}");
            Ok(())
        };
        compare(&mut vm, "baseline")?;
        let native_fill = include_str!("../../../../tests/fixtures/legacy-fill-2017-retail.txt");
        let check_fill = |vm: &mut Runtime, label: &str, mode, cap: usize| -> anyhow::Result<()> {
            let line = native_fill.lines().find(|s| s.starts_with(label))
                .ok_or_else(|| anyhow::anyhow!("missing retail fill row {label}"))?;
            let mut parts = line.split_whitespace().skip(2);
            let native_count: usize = parts.next().unwrap().parse()?;
            let values = parts.next().unwrap();
            let expected = if cap < native_count || values == "-" { Vec::new() }
                else { values.split(',').map(str::parse).collect::<Result<Vec<i32>, _>>()? };
            let mut padded = expected;
            padded.resize(cap, 10101);
            let value = vm.invoke_static(
                fixture, "CryLegacyCullFixture", "RunFill",
                &[arg.clone(), Value::I32(mode), Value::I32(cap as i32)],
            )?.unwrap();
            let got = vm.array_values(&value)?.iter().map(Value::as_i32).collect::<R<Vec<_>>>()?;
            anyhow::ensure!(got == padded, "{label}, capacity {cap}: {got:?} != {padded:?}");
            Ok(())
        };
        check_fill(&mut vm, "baseline initial ", 0, 7)?;
        check_fill(&mut vm, "baseline initial ", 0, 3)?;

        check_spot(&mut vm, "baseline")?;
        check_point(&mut vm, "baseline")?;
        check_dir(&mut vm, "baseline")?;
        let rot = |vm: &mut Runtime, deg: f32| -> anyhow::Result<()> {
            let v = e.layouts.make(
                vm,
                "UnityEngine.Quaternion",
                &glam::Quat::from_rotation_y(deg.to_radians()).to_array(),
            )?;
            let tr = {
                let w = e.world()?;
                w.wrapper(w.transform_of(gos["spotA"])?)?
            };
            vm.invoke(
                vm.find_method(core, "UnityEngine.Transform", "set_rotation", 1)?,
                &[tr, v],
            )?;
            Ok(())
        };
        rot(&mut vm, 179.)?;
        compare(&mut vm, "spotBackward")?;
        check_spot(&mut vm, "spotBackward")?;
        position(&e, &mut vm, core, gos["pointA"], Vec3::new(0.4, 0.2, 0.4))?;
        compare(&mut vm, "nearSphere")?;
        check_point(&mut vm, "nearSphere")?;
        set(&e, cam, "far clip plane", F::Float(10.))?;
        compare(&mut vm, "farSphere")?;
        check_dir(&mut vm, "farSphere")?;
        set(&e, cam, "orthographic", F::Bool(true))?;
        set(&e, cam, "orthographic size", F::Float(5.))?;
        compare(&mut vm, "orthographic")?;
        check_dir(&mut vm, "orthographic")?;
        set(&e, cam, "orthographic", F::Bool(false))?;
        set(&e, cam, "far clip plane", F::Float(1000.))?;
        for n in ["dirB", "pointB", "spotB", "wrongMask", "wrongLayer"] {
            let wrapper = e.world()?.wrapper(ids[n])?;
            vm.invoke(
                vm.find_method(core, "UnityEngine.Behaviour", "set_enabled", 1)?,
                &[wrapper, Value::I32(0)],
            )?;
        }
        rot(&mut vm, 0.)?;
        position(&e, &mut vm, core, gos["pointA"], Vec3::new(2., 0., 8.))?;
        set(&e, ids["pointA"], "m_Range", F::Float(6.))?;
        compare(&mut vm, "map")?;
        for (label, mode) in [
            ("map initial ", 0), ("keep map ", 1), ("permute map ", 2),
            ("permute twice ", 3), ("empty map ", 4),
        ] {
            check_fill(&mut vm, label, mode, 8)?;
        }
        let other_cube = bind::core::create_game_object(&e, &mut vm, None, "CubeTwo", false)?;
        e.world()?.go_mut(other_cube)?.layer = 28;
        position(&e, &mut vm, core, other_cube, Vec3::new(3., 0., 9.))?;
        let ty = vm.find_type(core, "UnityEngine.MeshFilter")?;
        let f2 = bind::core::add_component(&e, &mut vm, other_cube, &ty)?;
        props::set_object(&e, f2, "m_Mesh", &Value::Object(mo))?;
        let ty = vm.find_type(core, "UnityEngine.MeshRenderer")?;
        let r2 = bind::core::add_component(&e, &mut vm, other_cube, &ty)?;
        set(&e, r2, "m_CastShadows", F::Int(1))?;
        check_fill(&mut vm, "two initial ", 0, 8)?;
        {
            let obj = e.world()?.wrapper(other_cube)?;
            let hide = vm.find_method(core, "UnityEngine.GameObject", "SetActive", 1)?;
            vm.invoke(hide, &[obj, Value::I32(0)])?;
        }

        let turn = |vm: &mut Runtime, go, angles: [f32; 3]| -> anyhow::Result<()> {
            let [x, y, z] = angles.map(f32::to_radians);
            let q = glam::Quat::from_rotation_y(y)
                * glam::Quat::from_rotation_x(x)
                * glam::Quat::from_rotation_z(z);
            let q = e.layouts.new_quat(vm, q)?;
            let tr = {
                let w = e.world()?;
                w.wrapper(w.transform_of(go)?)?
            };
            vm.invoke(
                vm.find_method(core, "UnityEngine.Transform", "set_rotation", 1)?,
                &[tr, q],
            )?;
            Ok(())
        };
        turn(&mut vm, gos["dirA"], [24., 18., 30.])?;
        position(&e, &mut vm, core, gos["dirA"], Vec3::new(4., 1., 30.))?;
        check_dir(&mut vm, "dirRot")?;
        turn(&mut vm, cg, [8., 23., 6.])?;
        position(&e, &mut vm, core, cg, Vec3::new(1., -3., -1.))?;
        check_dir(&mut vm, "bothRot")?;
        turn(&mut vm, cg, [0.; 3])?;
        position(&e, &mut vm, core, cg, Vec3::ZERO)?;
        turn(&mut vm, gos["dirA"], [0.; 3])?;
        position(&e, &mut vm, core, gos["dirA"], Vec3::ZERO)?;
        set(&e, ids["dirA"], "m_Shadows.m_Type", F::Int(0))?;
        check_dir(&mut vm, "noShadows")?;
        set(&e, ids["dirA"], "m_Shadows.m_Type", F::Int(1))?;
        let point_go = gos["pointA"];
        let point = ids["pointA"];
        set(&e, point, "m_Shadows.m_NearPlane", F::Float(0.6))?;
        check_point(&mut vm, "near")?;
        let tr = {
            let w = e.world()?;
            w.wrapper(w.transform_of(point_go)?)?
        };
        let q = |vm: &mut Runtime, angles: [f32; 3]| -> anyhow::Result<()> {
            let [x, y, z] = angles.map(f32::to_radians);
            let q = glam::Quat::from_rotation_y(y)
                * glam::Quat::from_rotation_x(x)
                * glam::Quat::from_rotation_z(z);
            let q = e.layouts.new_quat(vm, q)?;
            vm.invoke(
                vm.find_method(core, "UnityEngine.Transform", "set_rotation", 1)?,
                &[tr.clone(), q],
            )?;
            Ok(())
        };
        let scale = |vm: &mut Runtime, val: Vec3| -> anyhow::Result<()> {
            let v = e.layouts.new_vec3(vm, val)?;
            vm.invoke(
                vm.find_method(core, "UnityEngine.Transform", "set_localScale", 1)?,
                &[tr.clone(), v],
            )?;
            Ok(())
        };
        q(&mut vm, [17., 31., 49.])?;
        scale(&mut vm, Vec3::new(2., 3., 9.))?;
        check_point(&mut vm, "pointRotated")?;
        set(&e, point, "m_Range", F::Float(1.))?;
        set(&e, point, "m_Shadows.m_NearPlane", F::Float(0.001))?;
        check_point(&mut vm, "nearClampSmall")?;
        set(&e, point, "m_Range", F::Float(30.))?;
        check_point(&mut vm, "nearClampLarge")?;
        set(&e, point, "m_Range", F::Float(2.))?;
        set(&e, point, "m_Shadows.m_NearPlane", F::Float(5.))?;
        check_point(&mut vm, "invertedClips")?;
        check_point(&mut vm, "edges")?;
        set(&e, point, "m_Range", F::Float(6.))?;
        set(&e, point, "m_Shadows.m_NearPlane", F::Float(0.6))?;
        q(&mut vm, [0.; 3])?;
        scale(&mut vm, Vec3::ONE)?;
        set(&e, point, "m_Shadows.m_Type", F::Int(0))?;
        check_point(&mut vm, "noShadows")?;
        set(&e, point, "m_Shadows.m_Type", F::Int(1))?;
        set(&e, rend, "m_CastShadows", F::Int(0))?;
        compare(&mut vm, "noCaster")?;
        set(&e, ids["spotA"], "m_Shadows.m_NearPlane", F::Float(0.6))?;
        check_spot(&mut vm, "noCaster")?;
        check_spot(&mut vm, "wrongKind")?;
        check_point(&mut vm, "noCaster")?;
        check_point(&mut vm, "wrongKind")?;
        check_dir(&mut vm, "noCaster")?;
        check_dir(&mut vm, "wrongKind")?;
        set(&e, ids["spotA"], "m_Shadows.m_Type", F::Int(0))?;
        check_spot(&mut vm, "noShadows")?;
        set(&e, ids["spotA"], "m_Shadows.m_Type", F::Int(1))?;
        set(&e, ids["spotA"], "m_Shadows.m_NearPlane", F::Float(0.001))?;
        check_spot(&mut vm, "nearMin")?;
        set(&e, ids["spotA"], "m_Shadows.m_NearPlane", F::Float(5.))?;
        set(&e, ids["spotA"], "m_Range", F::Float(2.))?;
        position(&e, &mut vm, core, gos["spotA"], Vec3::new(0., 0., 3.))?;
        check_spot(&mut vm, "nearLong")?;
        set(&e, ids["spotA"], "m_Shadows.m_NearPlane", F::Float(0.6))?;
        set(&e, ids["spotA"], "m_Range", F::Float(9.))?;
        position(&e, &mut vm, core, gos["spotA"], Vec3::new(0., 0., 1.))?;
        vm.invoke_static(
            core,
            "UnityEngine.QualitySettings",
            "set_shadows",
            &[Value::I32(0)],
        )?;
        check_spot(&mut vm, "qualityOff")?;
        check_point(&mut vm, "qualityOff")?;
        check_dir(&mut vm, "qualityOff")?;
        vm.invoke_static(
            core,
            "UnityEngine.QualitySettings",
            "set_shadows",
            &[Value::I32(2)],
        )?;
        set(&e, rend, "m_CastShadows", F::Int(1))?;
        position(&e, &mut vm, core, cube, Vec3::new(10., 0., 5.))?;
        compare(&mut vm, "outsideCaster")?;
        check_dir(&mut vm, "outsideCaster")?;
        // Native expired pointers are not dereferenced; host ownership must
        // be rejected after the original managed callback has returned.
        let err = vm
            .invoke_static(fixture, "CryLegacyCullFixture", "ExpiredCount", &[])
            .unwrap_err();
        assert!(
            err.to_string().contains("expired Unity 2017 CullResults"),
            "{err}"
        );
        let err = vm
            .invoke_static(fixture, "CryLegacyCullFixture", "ExpiredSubmit", &[])
            .unwrap_err();
        assert!(
            err.to_string().contains("expired ScriptableRenderContext"),
            "{err}"
        );
        let err = vm
            .invoke_static(fixture, "CryLegacyCullFixture", "ExpiredPoint", &[])
            .unwrap_err();
        assert!(
            err.to_string().contains("expired Unity 2017 CullResults"),
            "{err}"
        );
        assert!(!e.gfx()?.srp.running);
        assert!(e.gfx()?.srp.legacy2017.culls.is_empty());
        set(&e, cam, "m_NormalizedViewPortRect", F::Floats(vec![0.; 4]))?;
        let skipped = vm.invoke_static(
            fixture,
            "CryLegacyCullFixture",
            "Run",
            &[arg, Value::I32(0)],
        )?;
        assert_eq!(skipped, Some(Value::Null));
        Ok(())
    }
}
