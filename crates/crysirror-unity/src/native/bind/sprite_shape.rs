// SPDX-License-Identifier: MPL-2.0
//! 2018.2 SpriteShape mesh and retained renderer share the same tessellation.
use super::{material, on, physics::member};
use crate::native::{
    Engine, R, Shared,
    gfx::{MeshData, SubMesh},
    host,
    math::f32_arg,
};
use crysirror_dotnet::clr::{Runtime, Value};
use glam::{Vec2, Vec3, Vec4};
use std::sync::Arc;
pub(crate) const CLASS: i32 = 1971053207;
pub(crate) struct Shape {
    pub mesh: MeshData,
    pub textures: Vec<Option<i32>>,
    slots: Vec<i32>,
}
#[derive(Clone, Copy)]
struct Point {
    pos: Vec3,
    left: Vec3,
    right: Vec3,
    h: f32,
    sprite: usize,
    corner: bool,
}
struct Range {
    start: f32,
    end: f32,
    order: i32,
    sprites: Vec<usize>,
}
impl Range {
    fn includes(&self, a: f32) -> bool {
        (self.end - self.start).abs() >= 360.
            || (a - self.start).rem_euclid(360.) <= (self.end - self.start).rem_euclid(360.)
    }
}
fn sample(a: Point, b: Point, t: f32) -> Vec3 {
    if a.right == Vec3::ZERO && b.left == Vec3::ZERO {
        return a.pos.lerp(b.pos, t);
    }
    let u = 1. - t;
    a.pos * (u * u * u)
        + (a.pos + a.right) * (3. * u * u * t)
        + (b.pos + b.left) * (3. * u * t * t)
        + b.pos * (t * t * t)
}
fn polygon(points: &[Vec3]) -> R<Vec<u32>> {
    let mut ring = (0..points.len()).collect::<Vec<_>>();
    let point = |i: usize| points[i].truncate();
    let cross = |a, b, c| (point(b) - point(a)).perp_dot(point(c) - point(a));
    let area = (0..points.len())
        .map(|i| point(i).perp_dot(point((i + 1) % points.len())))
        .sum::<f32>();
    if area < 0. {
        ring.reverse()
    }
    let mut result = vec![];
    while ring.len() >= 3 {
        let n = ring.len();
        let mut found = false;
        for i in 0..n {
            let (a, b, c) = (ring[(i + n - 1) % n], ring[i], ring[(i + 1) % n]);
            let orient = cross(a, b, c);
            if orient.abs() <= 1e-8 {
                ring.remove(i);
                found = true;
                break;
            }
            if orient < 0.
                || ring.iter().any(|&p| {
                    p != a
                        && p != b
                        && p != c
                        && cross(a, b, p) >= 0.
                        && cross(b, c, p) >= 0.
                        && cross(c, a, p) >= 0.
                })
            {
                continue;
            }
            result.extend([a as u32, c as u32, b as u32]);
            ring.remove(i);
            found = true;
            break;
        }
        if !found {
            return Err(host("SpriteShape fill requires a simple polygon"));
        }
    }
    Ok(result)
}
impl Shape {
    fn group(&mut self, tex: Option<i32>, slot: i32) {
        if self.slots.last() != Some(&slot) || self.textures.last() != Some(&tex) {
            self.mesh.submeshes.push(SubMesh::default());
            self.slots.push(slot);
            self.textures.push(tex)
        }
    }
    fn quad(&mut self, pos: [Vec3; 4], uv: Vec4) {
        let i = self.mesh.positions.len() as u32;
        self.mesh.positions.extend(pos);
        for p in [[uv.x, uv.y], [uv.z, uv.y], [uv.z, uv.w], [uv.x, uv.w]] {
            self.mesh.uv[0].push(Vec4::new(p[0], p[1], 0., 0.))
        }
        self.mesh
            .submeshes
            .last_mut()
            .unwrap()
            .indices
            .extend([i, i + 2, i + 1, i, i + 3, i + 2]);
    }
}
fn array(vm: &Runtime, v: &Value) -> R<Vec<Value>> {
    if v.is_null() {
        Ok(vec![])
    } else {
        vm.array_values(v)
    }
}
fn generate(e: &Engine, vm: &mut Runtime, a: &[Value]) -> R<Shape> {
    let pts = array(vm, &a[2])?;
    let meta = array(vm, &a[3])?;
    if pts.len() != meta.len() || pts.len() < 2 {
        return Err(host(
            "SpriteShape control-point and metadata counts disagree",
        ));
    }
    let p = &a[1];
    let flag = |key: &str| -> R<bool> { Ok(member(vm, p, key)?.as_i32()? != 0) };
    let closed = flag("carpet")?;
    let adaptive = flag("adaptiveUV")?;
    let border = flag("spriteBorders")?;
    let smart = flag("smartSprite")?;
    let pivot = f32_arg(&member(vm, p, "borderPivot")?)?;
    let threshold = f32_arg(&member(vm, p, "angleThreshold")?)?;
    let detail = member(vm, p, "splineDetail")?.as_i32()?.max(1) as usize;
    if pts.len().saturating_mul(detail) > 65535 {
        return Err(host("SpriteShape exceeds 16-bit tessellation domain"));
    }
    let transform = e.layouts.mat4(vm, &member(vm, p, "transform")?)?;
    let fill = e.world()?.try_id(&member(vm, p, "fillTexture")?);
    let scale = member(vm, p, "fillScale")?.as_i32()?.max(1) as f32;
    let mut points = vec![];
    for (v, m) in pts.iter().zip(&meta) {
        let linear = member(vm, v, "mode")?.as_i32()? == 0;
        let read = |vm: &mut Runtime, k: &str| e.layouts.vec3(vm, &member(vm, v, k)?);
        let point = Point {
            pos: read(vm, "position")?,
            left: if linear {
                Vec3::ZERO
            } else {
                read(vm, "leftTangent")?
            },
            right: if linear {
                Vec3::ZERO
            } else {
                read(vm, "rightTangent")?
            },
            h: f32_arg(&member(vm, m, "height")?)?,
            sprite: member(vm, m, "spriteIndex")?.as_i32()? as usize,
            corner: member(vm, m, "corner")?.as_i32()? != 0,
        };
        if !point.pos.is_finite()
            || !point.left.is_finite()
            || !point.right.is_finite()
            || !point.h.is_finite()
        {
            return Err(host("nonfinite SpriteShape point"));
        }
        points.push(point)
    }
    let mut ranges = vec![];
    for r in array(vm, &a[4])? {
        let ids = array(vm, &member(vm, &r, "sprites")?)?
            .iter()
            .map(|v| Ok(v.as_i32()? as usize))
            .collect::<R<_>>()?;
        ranges.push(Range {
            start: f32_arg(&member(vm, &r, "start")?)?,
            end: f32_arg(&member(vm, &r, "end")?)?,
            order: member(vm, &r, "order")?.as_i32()?,
            sprites: ids,
        })
    }
    ranges.sort_by_key(|r| r.order);
    let sprites = array(vm, &a[5])?;
    let corners = array(vm, &a[6])?;
    let mut s = Shape {
        mesh: MeshData::default(),
        textures: vec![],
        slots: vec![],
    };
    let mut samples = vec![];
    let mut edges = vec![];
    for i in 0..points.len() - usize::from(!closed) {
        let a = points[i];
        let b = points[(i + 1) % points.len()];
        let n = if a.right == Vec3::ZERO && b.left == Vec3::ZERO {
            1
        } else {
            detail
        };
        for j in 0..n {
            let t = j as f32 / n as f32;
            let end = (j + 1) as f32 / n as f32;
            let p = sample(a, b, t);
            let q = sample(a, b, end);
            let d = (q - p).truncate();
            if d.length_squared() < 1e-10 {
                continue;
            }
            samples.push(p);
            let angle = d.y.atan2(d.x).to_degrees();
            if let Some(r) = ranges.iter().find(|r| r.includes(angle))
                && let Some(&index) = r.sprites.get(a.sprite).or_else(|| r.sprites.first())
            {
                edges.push((
                    r.order,
                    index,
                    p,
                    q,
                    a.h + (b.h - a.h) * t,
                    a.h + (b.h - a.h) * end,
                ));
            }
        }
    }
    if let Some(tex) = fill.filter(|_| closed && samples.len() >= 3) {
        s.group(Some(tex), -1);
        let (w, h) = material::texture_size(e, tex)?;
        let uv_scale = Vec2::splat(scale) / Vec2::new(w.max(1) as f32, h.max(1) as f32);
        s.mesh.submeshes[0].indices = polygon(&samples)?;
        for pos in samples {
            let uv = transform.transform_point3(pos).truncate() * uv_scale;
            s.mesh.positions.push(pos);
            s.mesh.uv[0].push(Vec4::new(uv.x, uv.y, 0., 0.))
        }
    }
    edges.sort_by_key(|x| x.0);
    for (_, index, p, q, ph, qh) in edges {
        let obj = sprites
            .get(index)
            .ok_or_else(|| host("SpriteShape sprite index out of range"))?;
        let id = e.world()?.id(obj)?;
        let sprite = material::sprite(e, vm, id)?;
        let uv = material::sprite_uv(e, &sprite, border)?;
        let d = (q - p).truncate();
        let norm = d.normalize().perp().extend(0.);
        let height = sprite.rect[3] / sprite.ppu.max(0.001);
        let length = sprite.rect[2] / sprite.ppu.max(0.001)
            * if adaptive {
                ((ph + qh) * 0.5).abs()
            } else {
                1.
            };
        let n = (d.length() / length.max(1e-5)).round().max(1.) as usize;
        if n > 16383 || s.mesh.positions.len() + 4 * n > 65535 {
            return Err(host("SpriteShape edge vertex limit"));
        }
        s.group(sprite.texture, index as i32);
        for k in 0..n {
            let side = |j: usize| {
                let t = j as f32 / n as f32;
                let center = p.lerp(q, t);
                let v = norm * (height * (ph + (qh - ph) * t));
                (center - v * (0.5 - pivot), center + v * (0.5 + pivot))
            };
            let (a, b) = side(k);
            let (c, d) = side(k + 1);
            s.quad([a, c, d, b], uv);
        }
    }
    if !corners.is_empty() {
        for (i, p) in points.iter().enumerate() {
            if !closed && (i == 0 || i == points.len() - 1) {
                continue;
            }
            let prev = (p.pos - points[(i + points.len() - 1) % points.len()].pos)
                .truncate()
                .normalize_or_zero();
            let next = (points[(i + 1) % points.len()].pos - p.pos)
                .truncate()
                .normalize_or_zero();
            let turn = prev.perp_dot(next);
            if !p.corner
                && (!smart
                    || turn.abs() < 1e-5
                    || prev.dot(next).clamp(-1., 1.).acos().to_degrees() < threshold)
            {
                continue;
            }
            let bisect = (prev - next).normalize_or_zero();
            let ix = (if turn < 0. { 4 } else { 0 })
                + match (bisect.x >= 0., bisect.y >= 0.) {
                    (false, true) => 0,
                    (true, true) => 1,
                    (false, false) => 2,
                    (true, false) => 3,
                };
            let Some(obj) = corners.get(ix).filter(|o| !o.is_null()) else {
                continue;
            };
            let id = e.world()?.id(obj)?;
            let sp = material::sprite(e, vm, id)?;
            let uv = material::sprite_uv(e, &sp, false)?;
            let dim = Vec2::new(sp.rect[2], sp.rect[3]) / sp.ppu.max(0.001) * p.h;
            s.group(sp.texture, (sprites.len() + ix) as i32);
            s.quad(
                [Vec2::ZERO, Vec2::X, Vec2::ONE, Vec2::Y]
                    .map(|v| p.pos + ((v - sp.pivot) * dim).extend(0.)),
                uv,
            )
        }
    }
    s.mesh.normals.resize(s.mesh.positions.len(), -Vec3::Z);
    s.mesh.recalculate_bounds();
    Ok(s)
}
/// 2019.4 renderer job buffers (26F0B0/26F150/271340/271420/271500): one
/// interleaved Float32 vertex stream (position, then normal and tangent when
/// requested, then UV0), u16 indices, 16-byte segments and the 24-byte
/// local bounds, all guest memory written by the shape's job.
#[derive(Default)]
pub(crate) struct Buffers {
    mask: i32,
    vertices: (usize, usize),
    indices: (usize, usize),
    segments: (usize, usize),
    bounds: usize,
    sprites: Vec<i32>,
    fill: Option<i32>,
}

const STREAM: [(i32, usize); 4] = [(1, 12), (2, 12), (4, 16), (16, 8)];

fn stride(mask: i32) -> usize {
    STREAM.iter().filter(|(bit, _)| mask & bit != 0).map(|(_, n)| n).sum()
}

fn reformat(e: &Engine, vm: &mut Runtime, id: i32, vertices: usize, indices: usize, mask: i32) -> R<()> {
    let mut map = e.gfx()?.shape_buffers.remove(&id).unwrap_or_default();
    for ptr in [map.vertices.0, map.indices.0] {
        if ptr != 0 {
            vm.release_domain_storage(ptr)?;
        }
    }
    map.mask = mask | 0x11;
    let bytes = (vertices * stride(map.mask)).max(1);
    map.vertices = (vm.allocate_domain_storage(bytes, 16)?, vertices);
    map.indices = (vm.allocate_domain_storage((indices * 2).max(1), 16)?, indices);
    if map.bounds == 0 {
        map.bounds = vm.allocate_domain_storage(24, 16)?;
    }
    e.gfx()?.shape_buffers.insert(id, map);
    Ok(())
}

fn channel_info(vm: &mut Runtime, out: &Value, buffer: usize, count: usize, offset: usize, stride: usize) -> R<()> {
    super::extras::put_fields(vm, out, &[
        ("m_Buffer", Value::NativeInt(buffer as isize)),
        ("m_Count", Value::I32(count as i32)),
        ("m_Offset", Value::I32(offset as i32)),
        ("m_Stride", Value::I32(stride as i32)),
    ])
}

/// Rebuild every job-written renderer shape for drawing.
pub(crate) fn refresh(e: &Engine, vm: &mut Runtime) -> R<()> {
    let ids: Vec<i32> = e.gfx()?.shape_buffers.keys().copied().collect();
    if ids.is_empty() {
        return Ok(());
    }
    super::jobs::complete_all(e, vm)?;
    for id in ids {
        let (mask, (vptr, vcount), (iptr, icount), (sptr, scount), sprites, fill) = {
            let g = e.gfx()?;
            let b = &g.shape_buffers[&id];
            (b.mask, b.vertices, b.indices, b.segments, b.sprites.clone(), b.fill)
        };
        if vptr == 0 || sptr == 0 {
            continue;
        }
        let st = stride(mask);
        let verts = vm.read_native(vptr, vcount * st)?;
        let idx = vm.read_native(iptr, icount * 2)?;
        let segs = vm.read_native(sptr, scount * 16)?;
        let f = |b: &[u8], at: usize| f32::from_le_bytes(b[at..at + 4].try_into().unwrap());
        let mut mesh = MeshData::default();
        let uv_at = STREAM.iter().take_while(|(bit, _)| *bit != 16).filter(|(bit, _)| mask & bit != 0).map(|(_, n)| n).sum::<usize>();
        for v in 0..vcount {
            let at = v * st;
            mesh.positions.push(Vec3::new(f(&verts, at), f(&verts, at + 4), f(&verts, at + 8)));
            mesh.uv[0].push(Vec4::new(f(&verts, at + uv_at), f(&verts, at + uv_at + 4), 0., 0.));
        }
        let mut textures = Vec::new();
        let mut slots = Vec::new();
        let mut start = 0usize;
        for seg in segs.chunks_exact(16) {
            let word = |at: usize| i32::from_le_bytes(seg[at..at + 4].try_into().unwrap());
            let (count, sprite) = (word(4).max(0) as usize, word(12));
            let end = (start + count).min(icount);
            let indices = idx[start * 2..end * 2].chunks_exact(2).map(|c| u32::from(u16::from_le_bytes([c[0], c[1]]))).filter(|&i| (i as usize) < vcount).collect();
            start = end;
            if count == 0 {
                continue;
            }
            let texture = match usize::try_from(sprite).ok().and_then(|i| sprites.get(i)) {
                Some(&sid) if sid != 0 => material::sprite(e, vm, sid)?.texture,
                _ => fill,
            };
            mesh.submeshes.push(SubMesh { indices, ..SubMesh::default() });
            textures.push(texture);
            slots.push(sprite);
        }
        e.gfx()?.shapes.insert(id, Arc::new(Shape { mesh, textures, slots }));
    }
    Ok(())
}

/// Mesh buffers which package code fills (2019.1+).
fn install_2019(vm: &mut Runtime, e: &Shared, renderer: &'static str) {
    fn me(e: &Engine, a: &[Value]) -> R<i32> {
        e.world()?.id(&a[0])
    }
    on(vm, e, renderer, &["Prepare_Injected"], 3, false, |e, vm, a| {
        let id = me(e, a)?;
        let params = crate::native::math::deref(vm, &a[2])?;
        let fill = member(vm, &params, "fillTexture")?;
        let fill = e.world()?.try_id(&fill);
        let sprites = if a[3].is_null() { Vec::new() } else { array(vm, &a[3])?.iter().map(|v| e.world().map(|w| w.try_id(v).unwrap_or(0))).collect::<R<Vec<_>>>()? };
        let mut g = e.gfx()?;
        let b = g.shape_buffers.entry(id).or_default();
        b.sprites = sprites;
        b.fill = fill;
        Ok(None)
    });
    on(vm, e, renderer, &["SetMeshDataCount"], 2, false, |e, vm, a| {
        let id = me(e, a)?;
        reformat(e, vm, id, a[1].as_i32()?.max(0) as usize, a[2].as_i32()?.max(0) as usize, 0)?;
        Ok(None)
    });
    on(vm, e, renderer, &["SetMeshChannelInfo"], 3, false, |e, vm, a| {
        let id = me(e, a)?;
        reformat(e, vm, id, a[1].as_i32()?.max(0) as usize, a[2].as_i32()?.max(0) as usize, a[3].as_i32()?)?;
        Ok(None)
    });
    on(vm, e, renderer, &["SetSegmentCount"], 1, false, |e, vm, a| {
        let id = me(e, a)?;
        let n = a[1].as_i32()?.max(0) as usize;
        let old = e.gfx()?.shape_buffers.get(&id).map(|b| b.segments).unwrap_or_default();
        if n > old.1 || old.0 == 0 {
            let ptr = vm.allocate_domain_storage((n * 16).max(1), 16)?;
            if old.0 != 0 {
                let keep = vm.read_native(old.0, old.1 * 16)?;
                vm.write_native(ptr, &keep)?;
                vm.release_domain_storage(old.0)?;
            }
            e.gfx()?.shape_buffers.entry(id).or_default().segments = (ptr, n);
        } else {
            e.gfx()?.shape_buffers.entry(id).or_default().segments.1 = n;
        }
        Ok(None)
    });
    on(vm, e, renderer, &["GetDataInfo_Injected"], 2, false, |e, vm, a| {
        let id = me(e, a)?;
        if e.gfx()?.shape_buffers.get(&id).is_none_or(|b| b.bounds == 0) {
            reformat(e, vm, id, 0, 0, 0)?;
        }
        let (indices, segments, bounds) = {
            let g = e.gfx()?;
            let b = &g.shape_buffers[&id];
            (b.indices, b.segments, b.bounds)
        };
        match a[1].as_i32()? {
            0 => channel_info(vm, &a[2], indices.0, indices.1, 0, 2)?,
            1 => channel_info(vm, &a[2], segments.0, segments.1, 0, 16)?,
            2 => channel_info(vm, &a[2], bounds, 1, 0, 24)?,
            _ => {
                e.warn("Debug.Error: GetDataInfo is called with an invalid arrayType");
                channel_info(vm, &a[2], 0, 0, 0, 0)?;
            }
        }
        Ok(None)
    });
    on(vm, e, renderer, &["GetChannelInfo_Injected"], 2, false, |e, vm, a| {
        let id = me(e, a)?;
        let (mask, vertices) = e.gfx()?.shape_buffers.get(&id).map(|b| (b.mask, b.vertices)).unwrap_or((0x11, (0, 0)));
        let bit = match a[1].as_i32()? {
            0 => 1,
            1 => 2,
            2 => 4,
            4 => 16,
            _ => 0,
        };
        let offset = STREAM.iter().take_while(|(b, _)| *b != bit).filter(|(b, _)| mask & b != 0).map(|(_, n)| n).sum();
        channel_info(vm, &a[2], vertices.0, vertices.1, offset, stride(mask))?;
        Ok(None)
    });
}

pub(super) fn install(vm: &mut Runtime, e: &Shared) {
    // The namespace lost its `Experimental` part in 2019.3.
    if e.since(2019, 1) {
        for renderer in ["UnityEngine.U2D.SpriteShapeRenderer", "UnityEngine.Experimental.U2D.SpriteShapeRenderer"] {
            install_2019(vm, e, renderer);
        }
    }
    for (name, renderer) in [
        ("Generate_Injected", false),
        ("GenerateSpriteShape_Injected", true),
    ] {
      for owner in ["UnityEngine.Experimental.U2D.SpriteShapeUtility", "UnityEngine.U2D.SpriteShapeUtility"] {
        on(
            vm,
            e,
            owner,
            &[name],
            7,
            true,
            move |e, vm, a| {
                let id = e.world()?.id(&a[0])?;
                let shape = generate(e, vm, a)?;
                if renderer {
                    e.gfx()?.shapes.insert(id, Arc::new(shape));
                    Ok(None)
                } else {
                    let ty = vm.builtin("System.Int32");
                    let result =
                        vm.new_array(ty, shape.slots.into_iter().map(Value::I32).collect())?;
                    e.gfx()?.store_mesh(id, shape.mesh);
                    Ok(Some(Value::Object(result)))
                }
            },
        )
      }
    }
}
#[test]
fn concave_fill_curve_and_angle_wrap() -> anyhow::Result<()> {
    let poly = [
        Vec3::ZERO,
        Vec3::X * 2.,
        Vec3::new(2., 2., 0.),
        Vec3::new(1., 1., 0.),
        Vec3::Y * 2.,
    ];
    let indices = polygon(&poly)?;
    assert_eq!(indices.len(), 9);
    let area = indices
        .chunks_exact(3)
        .map(|t| {
            let [a, b, c] = [0, 1, 2].map(|i| poly[t[i] as usize]);
            (b - a).cross(c - a).z.abs() * 0.5
        })
        .sum::<f32>();
    assert_eq!(area, 3.);
    let p = Point {
        pos: Vec3::ZERO,
        left: Vec3::ZERO,
        right: Vec3::Y,
        h: 1.,
        sprite: 0,
        corner: false,
    };
    assert_eq!(
        sample(
            p,
            Point {
                pos: Vec3::X,
                left: Vec3::Y,
                ..p
            },
            0.5
        ),
        Vec3::new(0.5, 0.75, 0.)
    );
    let r = Range {
        start: 160.,
        end: -160.,
        order: 0,
        sprites: vec![],
    };
    assert!(r.includes(-175.));
    assert!(!r.includes(90.));
    Ok(())
}
