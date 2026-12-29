// SPDX-License-Identifier: MPL-2.0
//! Physics2D. Colliders are flattened to world-space 2D primitives (convex
//! polygons, circles and capsules) for queries. Simulation runs in a separate
//! CrySirror physics world: the shapes are extruded along z, bodies stay on
//! z = 0, and translation along z and rotation about x/y are locked. Results
//! are written back as world x/y and a rotation about z, so the original
//! depth and tilt of each transform are kept. Composite colliders contribute
//! through their source colliders.
//! Contact and trigger messages are not dispatched (the same as 3D physics).
use super::physics::member;
use super::{auto, on, tilemap};
use crate::managed;
use crate::native::math::{bool_arg, boolean, f32_arg};
use crate::native::world::{Kind, World};
use crate::native::{Engine, R, Shared, anyhow_err, host};
use crysirror_dotnet::clr::{Runtime, Value, metadata::TypeSig, value::{ManagedByRef, ObjectData}};
use crysirror_physics::{BodyDesc, BodyHandle, BodyKey, BodyKind, ColliderDesc, CollisionGroups, PhysicsWorld, Pose, Shape, WorldConfig};
use glam::{Quat, Vec2, Vec3};
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, MutexGuard};

const P2: &str = "UnityEngine.Physics2D";
const RB: &str = "UnityEngine.Rigidbody2D";
const HIT: &str = "UnityEngine.RaycastHit2D";
pub(crate) const CLASS_RIGIDBODY_2D: i32 = 50;
const COLLIDERS: [i32; 8] = [58, 60, 61, 66, 68, 70, tilemap::CLASS_COLLIDER, shape_groups::CLASS_CUSTOM];
const DEPTH: f32 = 0.5;

pub(crate) fn tracked_class(class: i32) -> bool {
    class == CLASS_RIGIDBODY_2D || COLLIDERS.contains(&class)
}

// ---------------------------------------------------------------- geometry

#[derive(Clone, Debug)]
enum Prim {
    /// Counter-clockwise convex polygon.
    Poly(Vec<Vec2>),
    /// Segment a-b inflated by r (a == b: circle).
    Capsule(Vec2, Vec2, f32),
}

struct Collider2 {
    id: i32,
    body: Option<i32>,
    layer: u32,
    trigger: bool,
    z: f32,
    prims: Vec<Prim>,
}

fn v2(f: &managed::Fields, name: &str, default: Vec2) -> Vec2 {
    super::props::floats(super::props::field(f, name), 2).map_or(default, |v| Vec2::new(v[0], v[1]))
}

fn points(v: Option<&managed::Value>) -> Vec<Vec2> {
    match v {
        Some(managed::Value::Array(items)) => items.iter().filter_map(|p| super::props::floats(Some(p), 2)).map(|p| Vec2::new(p[0], p[1])).collect(),
        Some(managed::Value::Floats(f)) => f.chunks_exact(2).map(|c| Vec2::new(c[0], c[1])).collect(),
        _ => Vec::new(),
    }
}

fn ccw(mut p: Vec<Vec2>) -> Vec<Vec2> {
    let area: f32 = (0..p.len()).map(|i| p[i].perp_dot(p[(i + 1) % p.len()])).sum();
    if area < 0.0 {
        p.reverse();
    }
    p
}

/// Ear-clipping triangulation of a simple polygon.
pub(super) fn triangulate(path: &[Vec2]) -> Vec<Vec<Vec2>> {
    let p = ccw(path.to_vec());
    if p.len() < 3 {
        return Vec::new();
    }
    let mut idx: Vec<usize> = (0..p.len()).collect();
    let mut out = Vec::new();
    let mut guard = 0;
    while idx.len() > 3 && guard < p.len() * p.len() {
        guard += 1;
        let n = idx.len();
        let mut clipped = false;
        for i in 0..n {
            let (a, b, c) = (p[idx[(i + n - 1) % n]], p[idx[i]], p[idx[(i + 1) % n]]);
            if (b - a).perp_dot(c - b) <= 1e-9 {
                continue;
            }
            let inside = idx.iter().any(|&k| {
                let q = p[k];
                q != a && q != b && q != c && (b - a).perp_dot(q - a) >= 0.0 && (c - b).perp_dot(q - b) >= 0.0 && (a - c).perp_dot(q - c) >= 0.0
            });
            if inside {
                continue;
            }
            out.push(vec![a, b, c]);
            idx.remove(i);
            clipped = true;
            break;
        }
        if !clipped {
            break;
        }
    }
    if idx.len() == 3 {
        out.push(idx.iter().map(|&i| p[i]).collect());
    }
    out
}

fn owning_body(w: &World, mut tr: i32) -> R<Option<i32>> {
    loop {
        let go = w.owner(tr)?;
        if let Some(id) = w.go(go)?.components.iter().copied().find(|id| w.objects.get(id).is_some_and(|o| o.class == CLASS_RIGIDBODY_2D)) {
            return Ok(Some(id));
        }
        match w.tr(tr)?.parent {
            Some(p) => tr = p,
            None => return Ok(None),
        }
    }
}

fn colliders(e: &Engine) -> R<Vec<Collider2>> {
    let tiles = tilemap::present::collision(e)?;
    let w = e.world()?;
    let mut out = Vec::new();
    for &id in &w.physics_2d {
        let o = w.obj(id)?;
        if !COLLIDERS.contains(&o.class) || o.class == 66 {
            continue;
        }
        let Kind::Component(c) = &o.kind else { continue };
        let go = w.go(c.go)?;
        if go.scene == crate::native::loader::ASSET_SCENE || !w.active_in_hierarchy(c.go) || !c.fields.bool("m_Enabled").unwrap_or(c.enabled) {
            continue;
        }
        let tr = w.transform_of(c.go)?;
        let m = w.world_matrix(tr)?;
        let to = |p: Vec2| m.transform_point3(p.extend(0.0)).truncate();
        let scale = Vec2::new(m.x_axis.truncate().length(), m.y_axis.truncate().length());
        let f = &c.fields;
        let offset = v2(f, "m_Offset", Vec2::ZERO);
        let edge = f.float("m_EdgeRadius").unwrap_or(0.0) as f32 * scale.max_element();
        let mut prims = Vec::new();
        match o.class {
            61 => {
                let h = v2(f, "m_Size", Vec2::ONE) * 0.5;
                if h.x > 0.0 && h.y > 0.0 {
                    let corners = [Vec2::new(-h.x, -h.y), Vec2::new(h.x, -h.y), Vec2::new(h.x, h.y), Vec2::new(-h.x, h.y)];
                    let poly = ccw(corners.iter().map(|&c| to(offset + c)).collect());
                    if edge > 0.0 {
                        for i in 0..4 {
                            prims.push(Prim::Capsule(poly[i], poly[(i + 1) % 4], edge));
                        }
                    }
                    prims.push(Prim::Poly(poly));
                }
            }
            58 => {
                let r = f.float("m_Radius").unwrap_or(0.5) as f32 * scale.max_element();
                let c = to(offset);
                prims.push(Prim::Capsule(c, c, r));
            }
            70 => {
                let size = v2(f, "m_Size", Vec2::new(0.5, 1.0)) * scale;
                let vertical = f.int("m_Direction").unwrap_or(0) == 0;
                let (major, minor) = if vertical { (size.y, size.x) } else { (size.x, size.y) };
                let r = minor * 0.5;
                let half = (major * 0.5 - r).max(0.0);
                let axis = if vertical { m.y_axis.truncate().truncate().normalize_or_zero() } else { m.x_axis.truncate().truncate().normalize_or_zero() };
                let c = to(offset);
                prims.push(Prim::Capsule(c - axis * half, c + axis * half, r));
            }
            60 => {
                let paths: Vec<Vec<Vec2>> = match super::props::field(f, "m_Points.m_Paths") {
                    Some(managed::Value::Array(paths)) => paths.iter().map(|p| points(Some(p))).collect(),
                    _ => Vec::new(),
                };
                for path in paths {
                    let world: Vec<Vec2> = path.iter().map(|&p| to(offset + p)).collect();
                    prims.extend(triangulate(&world).into_iter().map(Prim::Poly));
                }
            }
            68 => {
                let pts: Vec<Vec2> = points(super::props::field(f, "m_Points")).into_iter().map(|p| to(offset + p)).collect();
                for s in pts.windows(2) {
                    prims.push(Prim::Capsule(s[0], s[1], edge));
                }
            }
            tilemap::CLASS_COLLIDER => {
                for outline in go.components.iter().filter_map(|c| tiles.get(c)).flat_map(|o| o.iter()) {
                    prims.push(Prim::Poly(ccw(outline.iter().map(|&p| to(offset + p)).collect())));
                }
            }
            shape_groups::CLASS_CUSTOM => prims = shape_groups::custom_prims(f, scale.max_element(), |p| to(offset + p)),
            _ => {}
        }
        out.push(Collider2 {
            id,
            body: owning_body(&w, tr)?,
            layer: u32::try_from(go.layer).unwrap_or(0).min(31),
            trigger: f.bool("m_IsTrigger").unwrap_or(false),
            z: m.w_axis.z,
            prims,
        });
    }
    Ok(out)
}

/// Ray (origin + t*dir, |dir| = 1) against a primitive: (t, normal).
fn ray_prim(o: Vec2, d: Vec2, prim: &Prim, inflate: f32) -> Option<(f32, Vec2)> {
    match prim {
        Prim::Capsule(a, b, r) => ray_capsule(o, d, *a, *b, r + inflate),
        Prim::Poly(p) => {
            let mut best = ray_poly(o, d, p);
            if inflate > 0.0 {
                for i in 0..p.len() {
                    if let Some(h) = ray_capsule(o, d, p[i], p[(i + 1) % p.len()], inflate)
                        && best.is_none_or(|b| h.0 < b.0)
                    {
                        best = Some(h);
                    }
                }
            }
            best
        }
    }
}

fn ray_poly(o: Vec2, d: Vec2, p: &[Vec2]) -> Option<(f32, Vec2)> {
    // Cyrus-Beck clipping against the outward edge normals.
    let (mut t0, mut t1) = (0.0f32, f32::INFINITY);
    let mut normal = Vec2::ZERO;
    for i in 0..p.len() {
        let (a, b) = (p[i], p[(i + 1) % p.len()]);
        let n = Vec2::new((b - a).y, -(b - a).x).normalize_or_zero();
        let num = n.dot(a - o);
        let den = n.dot(d);
        if den.abs() < 1e-12 {
            if num < 0.0 {
                return None;
            }
            continue;
        }
        let t = num / den;
        if den < 0.0 {
            if t > t0 {
                t0 = t;
                normal = n;
            }
        } else if t < t1 {
            t1 = t;
        }
        if t0 > t1 {
            return None;
        }
    }
    // Origin inside: Unity reports a zero-distance hit opposite the ray.
    Some((t0, if normal == Vec2::ZERO { -d } else { normal }))
}

fn ray_circle(o: Vec2, d: Vec2, c: Vec2, r: f32) -> Option<(f32, Vec2)> {
    let m = o - c;
    let b = m.dot(d);
    let cc = m.length_squared() - r * r;
    if cc <= 0.0 {
        return Some((0.0, -d));
    }
    if b > 0.0 {
        return None;
    }
    let disc = b * b - cc;
    if disc < 0.0 {
        return None;
    }
    let t = -b - disc.sqrt();
    Some((t, (o + d * t - c).normalize_or(-d)))
}

fn ray_capsule(o: Vec2, d: Vec2, a: Vec2, b: Vec2, r: f32) -> Option<(f32, Vec2)> {
    let mut best = ray_circle(o, d, a, r);
    if a.distance_squared(b) > 1e-12 {
        if let Some(h) = ray_circle(o, d, b, r) && best.is_none_or(|x| h.0 < x.0) {
            best = Some(h);
        }
        if r > 0.0 {
            let axis = (b - a).normalize();
            let n = axis.perp();
            let corners = ccw(vec![a + n * r, a - n * r, b - n * r, b + n * r]);
            if let Some(h) = ray_poly(o, d, &corners) && best.is_none_or(|x| h.0 < x.0) {
                best = Some(h);
            }
        } else {
            // Zero-thickness edge: segment intersection.
            let e = b - a;
            let den = d.perp_dot(e);
            if den.abs() > 1e-12 {
                let t = (a - o).perp_dot(e) / den;
                let s = (a - o).perp_dot(d) / den;
                if t >= 0.0 && (0.0..=1.0).contains(&s) && best.is_none_or(|x| t < x.0) {
                    let n = e.perp().normalize();
                    best = Some((t, if n.dot(d) > 0.0 { -n } else { n }));
                }
            }
        }
    }
    best
}

fn point_segment(p: Vec2, a: Vec2, b: Vec2) -> Vec2 {
    let e = b - a;
    let t = if e.length_squared() > 1e-12 { ((p - a).dot(e) / e.length_squared()).clamp(0.0, 1.0) } else { 0.0 };
    a + e * t
}

fn distance(p: Vec2, prim: &Prim) -> f32 {
    match prim {
        Prim::Capsule(a, b, r) => p.distance(point_segment(p, *a, *b)) - r,
        Prim::Poly(poly) => {
            if poly.len() <= 2 {
                return f32::INFINITY;
            }
            let area: f32 = (0..poly.len()).map(|i| poly[i].perp_dot(poly[(i + 1) % poly.len()])).sum();
            if area <= 1e-12 {
                return f32::INFINITY;
            }
            let edges = (0..poly.len()).map(|i| p.distance(point_segment(p, poly[i], poly[(i + 1) % poly.len()]))).fold(f32::INFINITY, f32::min);
            let inside = (0..poly.len()).all(|i| (poly[(i + 1) % poly.len()] - poly[i]).perp_dot(p - poly[i]) >= 0.0);
            if inside { -edges } else { edges }
        }
    }
}

fn closest_point(p: Vec2, prim: &Prim) -> Vec2 {
    match prim {
        Prim::Capsule(a, b, r) => {
            let s = point_segment(p, *a, *b);
            s + (p - s).normalize_or_zero() * *r
        }
        Prim::Poly(poly) => (0..poly.len())
            .map(|i| point_segment(p, poly[i], poly[(i + 1) % poly.len()]))
            .min_by(|x, y| p.distance_squared(*x).total_cmp(&p.distance_squared(*y)))
            .unwrap_or(p),
    }
}

fn centroid(prim: &Prim) -> Vec2 {
    match prim {
        Prim::Capsule(a, b, _) => (*a + *b) * 0.5,
        Prim::Poly(p) => p.iter().copied().sum::<Vec2>() / p.len().max(1) as f32,
    }
}

fn flag2d(e: &Engine, name: &str, default: bool) -> R<bool> {
    Ok(auto::static_fields(e, P2)?.0.bool(name).unwrap_or(default))
}

// ----------------------------------------------------------------- queries

struct Filter {
    triggers: bool,
    mask: Option<u32>,
    depth: Option<(f32, f32, bool)>,
}

fn filter(e: &Engine, vm: &mut Runtime, v: &Value) -> R<Filter> {
    let flag = |vm: &mut Runtime, name: &str| -> R<bool> { Ok(member(vm, v, name).map(|x| x.as_i32().unwrap_or(0) != 0).unwrap_or(false)) };
    let use_triggers = flag(vm, "useTriggers")?;
    let triggers = if use_triggers { true } else { flag2d(e, "m_QueriesHitTriggers", true)? };
    let mask = if flag(vm, "useLayerMask")? {
        let lm = member(vm, v, "layerMask")?;
        Some(member(vm, &lm, "m_Mask")?.as_i32()? as u32)
    } else {
        None
    };
    let depth = if flag(vm, "useDepth")? {
        let min = f32_arg(&member(vm, v, "minDepth")?)?;
        let max = f32_arg(&member(vm, v, "maxDepth")?)?;
        Some((min, max, flag(vm, "useOutsideDepth")?))
    } else {
        None
    };
    Ok(Filter { triggers, mask, depth })
}

impl Filter {
    fn accepts(&self, c: &Collider2) -> bool {
        (self.triggers || !c.trigger)
            && self.mask.is_none_or(|m| m & (1 << c.layer) != 0)
            && self.depth.is_none_or(|(min, max, outside)| ((min..=max).contains(&c.z)) != outside)
    }
}

struct Hit2 {
    collider: i32,
    point: Vec2,
    normal: Vec2,
    centroid: Vec2,
    distance: f32,
    fraction: f32,
}

fn cast(cols: &[Collider2], f: &Filter, o: Vec2, dir: Vec2, max: f32, radius: f32) -> Vec<Hit2> {
    let len = dir.length();
    if len < 1e-12 {
        // Unity Physics2D.Raycast(origin, Vector2.zero) tests overlap at origin.
        let mut hits: Vec<(f32, Hit2)> = cols
            .iter()
            .filter(|c| f.accepts(c) && c.prims.iter().any(|p| distance(o, p) <= radius))
            .map(|c| {
                (
                    c.z,
                    Hit2 {
                        collider: c.id,
                        point: o,
                        normal: Vec2::ZERO,
                        centroid: o,
                        distance: 0.0,
                        fraction: 0.0,
                    },
                )
            })
            .collect();
        hits.sort_by(|a, b| a.0.total_cmp(&b.0));
        return hits.into_iter().map(|(_, h)| h).collect();
    }
    let d = dir / len;
    let max = if max.is_finite() { max } else { f32::MAX };
    let mut hits: Vec<Hit2> = cols
        .iter()
        .filter(|c| f.accepts(c))
        .filter_map(|c| {
            let (t, n) = c.prims.iter().filter_map(|p| ray_prim(o, d, p, radius)).min_by(|a, b| a.0.total_cmp(&b.0))?;
            (t <= max).then(|| {
                let centre = o + d * t;
                Hit2 { collider: c.id, point: centre - n * radius, normal: n, centroid: centre, distance: t, fraction: if max < f32::MAX { t / max.max(1e-12) } else { t } }
            })
        })
        .collect();
    hits.sort_by(|a, b| a.distance.total_cmp(&b.distance));
    hits
}

fn reference(e: &Engine, ty: &TypeSig, id: Option<i32>) -> R<Value> {
    Ok(match ty {
        TypeSig::I4 | TypeSig::ValueType(_) => Value::I32(id.unwrap_or(0)),
        _ => e.world()?.wrapper_opt(id),
    })
}

/// A struct with the named fields that exist in this Unity version.
fn fill(e: &Engine, vm: &mut Runtime, ty: &str, values: Vec<(&str, Field)>) -> R<Value> {
    let layout = e.layouts.get(vm, ty)?;
    let Value::Struct(mut s) = vm.default_value(&layout.ty)? else { return Err(host(format!("invalid {ty} layout"))) };
    for f in &layout.fields {
        let def = vm.assembly(f.assembly)?.field(f.token)?.clone();
        let Some((_, v)) = values.iter().find(|(n, _)| *n == def.name) else { continue };
        let value = match v {
            Field::Vec2(p) => e.layouts.new_vec2(vm, *p)?,
            Field::F32(x) => Value::F32(*x),
            Field::Bool(b) => Value::I32(i32::from(*b)),
            Field::Object(id) => reference(e, &def.ty, *id)?,
        };
        s.fields.insert(f.clone(), value);
    }
    super::entity_ids::fit(vm, &mut s)?;
    Ok(Value::Struct(s))
}

enum Field {
    Vec2(Vec2),
    F32(f32),
    Bool(bool),
    Object(Option<i32>),
}

fn hit_value(e: &Engine, vm: &mut Runtime, h: Option<&Hit2>) -> R<Value> {
    let Some(h) = h else {
        let layout = e.layouts.get(vm, HIT)?;
        return Ok(vm.default_value(&layout.ty)?);
    };
    fill(e, vm, HIT, vec![
        ("m_Centroid", Field::Vec2(h.centroid)),
        ("m_Point", Field::Vec2(h.point)),
        ("m_Normal", Field::Vec2(h.normal)),
        ("m_Distance", Field::F32(h.distance)),
        ("m_Fraction", Field::F32(h.fraction)),
        ("m_Collider", Field::Object(Some(h.collider))),
    ])
}

fn write_out(vm: &mut Runtime, out: &Value, v: Value) -> R<()> {
    match out {
        Value::ByRef(r) => vm.write_byref(r, v),
        _ => Err(host("Physics2D output requires a byref")),
    }
}

fn array(e: &Engine, vm: &mut Runtime, ty: &str, items: Vec<Value>) -> R<Option<Value>> {
    let ty = e.managed_type(vm, ty)?;
    Ok(Some(Value::Object(vm.new_array(ty, items)?)))
}

pub(super) fn fill_buffer(vm: &mut Runtime, out: &Value, items: Vec<Value>) -> R<Option<Value>> {
    if out.is_null() {
        return Ok(Some(Value::I32(0)));
    }
    let array = out.as_object()?;
    let ObjectData::Array { elements, .. } = vm.heap.get(array)? else { return Err(host("Physics2D result buffer must be an array")) };
    let n = items.len().min(elements.len());
    for (index, v) in items.into_iter().take(n).enumerate() {
        vm.write_byref(&ManagedByRef::ArrayElement { array, index }, v)?;
    }
    Ok(Some(Value::I32(n as i32)))
}

// -------------------------------------------------------------- simulation

struct Body2 {
    handle: BodyHandle,
    // Runtime-created Transform IDs can be negative.
    transform: Option<i32>,
    desc: BodyDesc,
    shapes: Vec<ColliderDesc>,
    published: (Vec2, f32),
    angle: f32,
}

#[derive(Default)]
struct Pending {
    impulse: Vec2,
    at: Vec<(Vec2, Vec2)>,
    torque: f32,
    position: Option<Vec2>,
    rotation: Option<f32>,
    velocity: Option<Vec2>,
    angular: Option<f32>,
    sleep: Option<bool>,
}

pub(crate) struct Sim {
    world: PhysicsWorld,
    bodies: BTreeMap<i32, Body2>,
    pending: BTreeMap<i32, Pending>,
    contacts: crysirror_physics::ContactTracker,
}

fn sim(e: &Engine) -> R<MutexGuard<'_, Option<Sim>>> {
    e.physics_2d.try_lock().map_err(|_| host("reentrant Physics2D world"))
}

fn key(id: i32) -> BodyKey {
    BodyKey { id: id as u32, generation: 1 }
}

fn angle_of(q: Quat) -> f32 {
    let x = q * Vec3::X;
    x.y.atan2(x.x)
}

fn extrude(points: &[Vec2]) -> Shape {
    Shape::ConvexHull { points: Arc::new(points.iter().flat_map(|p| [p.extend(-DEPTH), p.extend(DEPTH)]).collect()) }
}

fn local_shapes(prims: &[Prim], origin: Vec2, angle: f32, c: &Collider2, groups: CollisionGroups) -> Vec<ColliderDesc> {
    let inv = Quat::from_rotation_z(-angle);
    let local = |p: Vec2| (inv * (p - origin).extend(0.0)).truncate();
    prims
        .iter()
        .map(|p| {
            let (shape, pose) = match p {
                Prim::Poly(pts) => (extrude(&pts.iter().map(|&q| local(q)).collect::<Vec<_>>()), Pose::default()),
                Prim::Capsule(a, b, r) => {
                    let (a, b) = (local(*a), local(*b));
                    let r = r.max(0.005);
                    let half = a.distance(b) * 0.5;
                    let mid = (a + b) * 0.5;
                    let shape = if half < 1e-6 { Shape::Ball { radius: r } } else { Shape::Capsule { radius: r, half_height: half } };
                    let dir = (b - a).normalize_or(Vec2::Y);
                    let rot = Quat::from_rotation_arc(Vec3::Y, dir.extend(0.0));
                    (shape, Pose { translation: mid.extend(0.0), rotation: rot })
                }
            };
            ColliderDesc { shape, local_pose: pose, sensor: c.trigger, groups, tag: c.id as u32, ..Default::default() }
        })
        .collect()
}

fn layer_filter(settings: &managed::Fields, layer: u32) -> u32 {
    match settings.get("m_LayerCollisionMatrix") {
        Some(managed::Value::Array(rows)) => rows.get(layer as usize).and_then(|v| super::props::num(Some(v))).map_or(u32::MAX, |v| v as i64 as u32),
        _ => u32::MAX,
    }
}

fn sync(e: &Engine, s: &mut Sim, settings: &managed::Fields) -> R<Vec<Collider2>> {
    let cols = colliders(e)?;
    let w = e.world()?;
    let mut actors: BTreeMap<i32, (Option<i32>, BodyDesc, Vec<ColliderDesc>, f32)> = BTreeMap::new();
    let mut full_contacts = std::collections::BTreeSet::new();
    for &id in &w.physics_2d {
        let o = w.obj(id)?;
        if o.class != CLASS_RIGIDBODY_2D {
            continue;
        }
        let Kind::Component(c) = &o.kind else { continue };
        if w.go(c.go)?.scene == crate::native::loader::ASSET_SCENE {
            continue;
        }
        let f = &c.fields;
        let tr = w.transform_of(c.go)?;
        let pos = w.world_position(tr)?.truncate();
        let angle = angle_of(w.world_rotation(tr)?);
        let body_type = f.int("m_BodyType").unwrap_or(if f.bool("m_IsKinematic").unwrap_or(false) { 1 } else { 0 });
        let bits = f.int("m_Constraints").unwrap_or(0);
        let desc = BodyDesc {
            kind: match body_type { 0 => BodyKind::Dynamic, 1 => BodyKind::KinematicPosition, _ => BodyKind::Fixed },
            pose: Pose { translation: pos.extend(0.0), rotation: Quat::from_rotation_z(angle) },
            mass: (!f.bool("m_UseAutoMass").unwrap_or(false)).then(|| f.float("m_Mass").unwrap_or(1.0) as f32),
            gravity_scale: f.float("m_GravityScale").unwrap_or(1.0) as f32,
            linear_damping: f.float("m_LinearDamping").or_else(|| f.float("m_LinearDrag")).unwrap_or(0.0) as f32,
            angular_damping: f.float("m_AngularDamping").or_else(|| f.float("m_AngularDrag")).unwrap_or(0.05) as f32,
            enabled: w.active_in_hierarchy(c.go) && f.bool("m_Simulated").unwrap_or(true),
            ccd: f.int("m_CollisionDetection").unwrap_or(0) != 0,
            locked_translation: [bits & 1 != 0, bits & 2 != 0, true],
            locked_rotation: [true, true, bits & 4 != 0],
            ..Default::default()
        };
        if body_type == 1 && f.bool("m_UseFullKinematicContacts").unwrap_or(false) {
            full_contacts.insert(id);
        }
        actors.insert(id, (Some(tr), desc, Vec::new(), angle));
    }
    for c in &cols {
        let groups = CollisionGroups { memberships: 1 << c.layer, filter: layer_filter(settings, c.layer) };
        let owner = c.body.filter(|b| actors.contains_key(b)).unwrap_or(c.id);
        if owner == c.id && !actors.contains_key(&c.id) {
            actors.insert(c.id, (None, BodyDesc::default(), Vec::new(), 0.0));
        }
        let (_, desc, shapes, angle) = actors.get_mut(&owner).expect("actor");
        let origin = desc.pose.translation.truncate();
        let first = shapes.len();
        shapes.extend(local_shapes(&c.prims, origin, *angle, c, groups));
        if full_contacts.contains(&owner) {
            shapes[first..].iter_mut().for_each(|s| s.all_contacts = true);
        }
    }
    drop(w);
    let removed: Vec<i32> = s.bodies.keys().copied().filter(|id| !actors.contains_key(id)).collect();
    for id in removed {
        s.world.remove(key(id)).map_err(anyhow_err)?;
        s.bodies.remove(&id);
    }
    for (id, (tr, mut desc, shapes, angle)) in actors {
        let observed = (desc.pose.translation.truncate(), angle);
        match s.bodies.get_mut(&id) {
            Some(b) => {
                let moved = observed.0.distance_squared(b.published.0) > 1e-12 || (observed.1 - b.published.1).abs() > 1e-6;
                if moved && tr.is_some() {
                    s.world.set_pose(b.handle, desc.pose, true).map_err(anyhow_err)?;
                    b.published = observed;
                }
                desc.pose = s.world.state(b.handle).map_err(anyhow_err)?.pose;
                let same_desc = BodyDesc { pose: b.desc.pose, linear_velocity: b.desc.linear_velocity, angular_velocity: b.desc.angular_velocity, ..desc.clone() } == b.desc;
                if !same_desc || b.shapes != shapes || tr.is_none() && moved {
                    if tr.is_none() {
                        desc.pose = Pose::default();
                    }
                    s.world.upsert(key(id), &desc, &shapes).map_err(anyhow_err)?;
                    b.desc = desc;
                    b.shapes = shapes;
                }
            }
            None => {
                // Static colliders are baked in world space on a fixed body at the origin.
                if tr.is_none() {
                    desc.pose = Pose::default();
                }
                let handle = s.world.upsert(key(id), &desc, &shapes).map_err(anyhow_err)?;
                s.bodies.insert(id, Body2 { handle, transform: tr, desc, shapes, published: observed, angle });
            }
        }
    }
    Ok(cols)
}

fn prepare<'a>(slot: &'a mut Option<Sim>, e: &Engine, dt: f32, stepping: bool) -> R<&'a mut Sim> {
    let (settings, _) = auto::static_fields(e, P2)?;
    let g = super::props::floats(settings.get("m_Gravity"), 2).map_or(Vec2::new(0.0, -9.81), |v| Vec2::new(v[0], v[1]));
    if slot.is_none() {
        let world = PhysicsWorld::new(2, WorldConfig { gravity: g.extend(0.0), fixed_dt: dt, ..Default::default() }).map_err(anyhow_err)?;
        *slot = Some(Sim { world, bodies: BTreeMap::new(), pending: BTreeMap::new(), contacts: Default::default() });
    }
    let s = slot.as_mut().expect("Physics2D world");
    s.world.configure(g.extend(0.0), dt).map_err(anyhow_err)?;
    let cols = sync(e, s, &settings)?;
    if stepping {
        let w = e.world()?;
        forces::accumulate(e, &w, s, &settings, &cols, dt)?;
    }
    Ok(s)
}

pub(crate) fn fixed(e: &Engine, vm: &mut Runtime) -> R<()> {
    if e.world()?.physics_2d.is_empty() {
        return Ok(());
    }
    if !flag2d(e, "m_AutoSimulation", true)? {
        return Ok(());
    }
    let dt = e.clock()?.fixed_delta;
    simulate(e, vm, dt)
}

fn simulate(e: &Engine, vm: &mut Runtime, dt: f32) -> R<()> {
    let mut slot = sim(e)?;
    let has_bodies = { let w = e.world()?; w.physics_2d.iter().any(|id| w.obj(*id).is_ok_and(|o| o.class == CLASS_RIGIDBODY_2D)) };
    if !has_bodies && slot.is_none() {
        return Ok(());
    }
    let s = prepare(&mut slot, e, dt, true)?;
    for (id, p) in std::mem::take(&mut s.pending) {
        let Some(b) = s.bodies.get(&id) else { continue };
        let h = b.handle;
        let state = s.world.state(h).map_err(anyhow_err)?;
        if let Some(v) = p.velocity {
            s.world.set_velocity(h, v.extend(0.0), state.angular_velocity, true).map_err(anyhow_err)?;
        }
        if let Some(w) = p.angular {
            let lin = s.world.state(h).map_err(anyhow_err)?.linear_velocity;
            s.world.set_velocity(h, lin, Vec3::Z * w.to_radians(), true).map_err(anyhow_err)?;
        }
        if b.desc.kind == BodyKind::KinematicPosition {
            let cur = s.world.state(h).map_err(anyhow_err)?.pose;
            let target = Pose {
                translation: p.position.map_or(cur.translation, |q| q.extend(0.0)),
                rotation: p.rotation.map_or(cur.rotation, |a| Quat::from_rotation_z(a.to_radians())),
            };
            if p.position.is_some() || p.rotation.is_some() {
                s.world.set_kinematic_target(h, target).map_err(anyhow_err)?;
            }
        } else if b.desc.kind == BodyKind::Dynamic {
            let cur = s.world.state(h).map_err(anyhow_err)?;
            if p.position.is_some() || p.rotation.is_some() {
                let lin = p.position.map_or(cur.linear_velocity, |q| ((q - cur.pose.translation.truncate()) / dt).extend(0.0));
                let ang = p.rotation.map_or(cur.angular_velocity, |a| Vec3::Z * ((a.to_radians() - angle_of(cur.pose.rotation)) / dt));
                s.world.set_velocity(h, lin, ang, true).map_err(anyhow_err)?;
            }
            if p.impulse != Vec2::ZERO {
                s.world.impulse(h, p.impulse.extend(0.0), None).map_err(anyhow_err)?;
            }
            for (j, at) in p.at {
                s.world.impulse(h, j.extend(0.0), Some(at.extend(0.0))).map_err(anyhow_err)?;
            }
            if p.torque != 0.0 {
                s.world.torque(h, Vec3::Z * p.torque, true).map_err(anyhow_err)?;
            }
        }
        match p.sleep {
            Some(true) => s.world.sleep(h).map_err(anyhow_err)?,
            Some(false) => s.world.wake(h).map_err(anyhow_err)?,
            None => {}
        }
    }
    let motion = events::motion(s)?;
    s.world.step_fixed(dt).map_err(anyhow_err)?;
    s.world.drain_events();
    let mut w = e.world()?;
    for b in s.bodies.values_mut().filter(|b| b.desc.kind != BodyKind::Fixed) {
        let Some(transform) = b.transform else { continue };
        let pose = s.world.state(b.handle).map_err(anyhow_err)?.pose;
        let now = (pose.translation.truncate(), angle_of(pose.rotation));
        if now.0.distance_squared(b.published.0) <= 1e-14 && (now.1 - b.published.1).abs() <= 1e-7 {
            continue;
        }
        let old = w.world_position(transform)?;
        let rot = w.world_rotation(transform)?;
        w.set_world_position(transform, now.0.extend(old.z))?;
        w.set_world_rotation(transform, Quat::from_rotation_z(now.1 - angle_of(rot)) * rot)?;
        b.published = now;
        b.angle = now.1;
    }
    drop(w);
    let events = events::collect(e, vm, s, &motion)?;
    drop(slot);
    events::dispatch(e, vm, events)
}

fn with_body<T>(e: &Engine, id: i32, f: impl FnOnce(&mut Sim, Option<BodyHandle>) -> R<T>) -> R<T> {
    let mut slot = sim(e)?;
    let dt = e.clock()?.fixed_delta;
    let s = prepare(&mut slot, e, dt, false)?;
    let h = s.bodies.get(&id).map(|b| b.handle);
    f(s, h)
}

fn pend(e: &Engine, id: i32, f: impl FnOnce(&mut Pending)) -> R<()> {
    let mut slot = sim(e)?;
    if slot.is_none() {
        prepare(&mut slot, e, e.clock()?.fixed_delta, false)?;
    }
    f(slot.as_mut().expect("Physics2D world").pending.entry(id).or_default());
    Ok(())
}

// ----------------------------------------------------------------- install

#[path = "physics2d/queries.rs"]
mod queries;
mod legacy_overlaps;
mod legacy_rays;
mod legacy_collider_ray55;
mod legacy_shape_casts;
#[path = "physics2d/joints.rs"]
mod joints;
mod events;
mod shape_groups;
mod forces;
#[path = "physics2d/contact_normal.rs"]
mod contact_normal;
mod mesh;
mod geometry;
pub(crate) mod low_level;

pub(super) fn install(
    vm: &mut Runtime,
    e: &Shared,
    strings: Option<&crate::native::bind::binding_spans::Allocator>,
) {
    geometry::install(vm, e);
    low_level::install(vm, e, strings);
    contact_normal::install(vm, e);
    fn me(e: &Engine, a: &[Value]) -> R<i32> { e.world()?.id(&a[0]) }
    // Static queries; the first argument of *_Injected scene variants is the scene.
    for (name, arity, skip) in [("Raycast_Internal_Injected", 5usize, 0usize), ("INTERNAL_CALL_Internal_Raycast", 5, 0)] {
        on(vm, e, P2, &[name], arity, true, move |e, vm, a| {
            let a = &a[skip..];
            let (o, d) = (e.layouts.vec2(vm, &a[0])?, e.layouts.vec2(vm, &a[1])?);
            let max = f32_arg(&a[2])?;
            let f = filter(e, vm, &a[3])?;
            let hits = cast(&colliders(e)?, &f, o, d, max, 0.0);
            let v = hit_value(e, vm, hits.first())?;
            write_out(vm, &a[4], v)?;
            Ok(None)
        });
    }
    on(vm, e, "UnityEngine.PhysicsScene2D", &["Raycast_Internal_Injected"], 6, true, |e, vm, a| {
        let (o, d) = (e.layouts.vec2(vm, &a[1])?, e.layouts.vec2(vm, &a[2])?);
        let max = f32_arg(&a[3])?;
        let f = filter(e, vm, &a[4])?;
        let hits = cast(&colliders(e)?, &f, o, d, max, 0.0);
        let v = hit_value(e, vm, hits.first())?;
        write_out(vm, &a[5], v)?;
        Ok(None)
    });
    fn line(e: &Engine, vm: &mut Runtime, start: &Value, end: &Value, f: &Value) -> R<Vec<Hit2>> {
        let (s, t) = (e.layouts.vec2(vm, start)?, e.layouts.vec2(vm, end)?);
        let f = filter(e, vm, f)?;
        let d = t - s;
        let mut hits = cast(&colliders(e)?, &f, s, d, d.length(), 0.0);
        for h in &mut hits {
            h.fraction = h.distance / d.length().max(1e-12);
        }
        Ok(hits)
    }
    for name in ["Linecast_Internal_Injected", "INTERNAL_CALL_Internal_Linecast"] {
        on(vm, e, P2, &[name], 4, true, |e, vm, a| {
            let hits = line(e, vm, &a[0], &a[1], &a[2])?;
            let v = hit_value(e, vm, hits.first())?;
            write_out(vm, &a[3], v)?;
            Ok(None)
        });
    }
    on(vm, e, "UnityEngine.PhysicsScene2D", &["Linecast_Internal_Injected"], 5, true, |e, vm, a| {
        let hits = line(e, vm, &a[1], &a[2], &a[3])?;
        let v = hit_value(e, vm, hits.first())?;
        write_out(vm, &a[4], v)?;
        Ok(None)
    });
    for (name, arity, skip) in [("INTERNAL_CALL_Internal_LinecastAll", 3usize, 0usize), ("LinecastAll_Internal_Injected", 3, 0), ("LinecastAll_Internal_Injected", 4, 1)] {
        on(vm, e, P2, &[name], arity, true, move |e, vm, a| {
            let a = &a[skip..];
            let hits = line(e, vm, &a[0], &a[1], &a[2])?;
            let values = hits.iter().map(|h| hit_value(e, vm, Some(h))).collect::<R<Vec<_>>>()?;
            array(e, vm, HIT, values)
        });
    }
    on(vm, e, P2, &["CircleCast_Internal_Injected"], 6, true, |e, vm, a| {
        let o = e.layouts.vec2(vm, &a[0])?;
        let r = f32_arg(&a[1])?;
        let d = e.layouts.vec2(vm, &a[2])?;
        let max = f32_arg(&a[3])?;
        let f = filter(e, vm, &a[4])?;
        let hits = cast(&colliders(e)?, &f, o, d, max, r);
        let v = hit_value(e, vm, hits.first())?;
        write_out(vm, &a[5], v)?;
        Ok(None)
    });
    on(vm, e, P2, &["OverlapCircleAll_Internal_Injected"], 3, true, |e, vm, a| {
        let p = e.layouts.vec2(vm, &a[0])?;
        let r = f32_arg(&a[1])?;
        let f = filter(e, vm, &a[2])?;
        let ids: Vec<i32> = colliders(e)?.iter().filter(|c| f.accepts(c) && c.prims.iter().any(|q| distance(p, q) <= r)).map(|c| c.id).collect();
        let values = { let w = e.world()?; ids.iter().map(|&id| w.wrapper(id)).collect::<R<Vec<_>>>()? };
        array(e, vm, "UnityEngine.Collider2D", values)
    });
    on(vm, e, P2, &["GetColliderFromInstanceID"], 1, true, |e, _, a| {
        let id = a[0].as_i32()?;
        let w = e.world()?;
        Ok(Some(w.wrapper_opt(w.objects.get(&id).filter(|o| COLLIDERS.contains(&o.class) || o.class == 53).map(|_| id))))
    });
    on(vm, e, P2, &["GetRigidbodyFromInstanceID"], 1, true, |e, _, a| {
        let id = a[0].as_i32()?;
        let w = e.world()?;
        Ok(Some(w.wrapper_opt(w.objects.get(&id).filter(|o| o.class == CLASS_RIGIDBODY_2D).map(|_| id))))
    });
    on(vm, e, "UnityEngine.ContactFilter2D", &["CheckConsistency_Injected"], 1, true, |_, vm, a| {
        // Unity clamps the depth and normal-angle ranges into order.
        let Value::ByRef(r) = &a[0] else { return Ok(None) };
        let Value::Struct(mut s) = vm.read_byref(r)? else { return Ok(None) };
        let get = |s: &crysirror_dotnet::clr::value::StructValue, name: &str| s.fields.iter().find(|(f, _)| vm.assembly(f.assembly).and_then(|asm| asm.field(f.token)).is_ok_and(|d| d.name == name)).map(|(f, v)| (f.clone(), v.clone()));
        for (lo, hi) in [("minDepth", "maxDepth"), ("minNormalAngle", "maxNormalAngle")] {
            let pair = (get(&s, lo), get(&s, hi));
            if let (Some((fl, Value::F32(a))), Some((fh, Value::F32(b)))) = pair {
                let (a2, b2) = if a.is_nan() || b.is_nan() { (f32::NEG_INFINITY, f32::INFINITY) } else { (a.min(b), a.max(b)) };
                s.fields.insert(fl, Value::F32(a2));
                s.fields.insert(fh, Value::F32(b2));
            }
        }
        vm.write_byref(r, Value::Struct(s))?;
        Ok(None)
    });
    on(vm, e, "UnityEngine.Collision2D", &["CreateCollisionContacts"], 5, true, |e, vm, a| {
        let (ca, cb) = { let w = e.world()?; (w.try_id(&a[0]), w.try_id(&a[1])) };
        let cols = colliders(e)?;
        let (Some(x), Some(y)) = (ca.and_then(|i| cols.iter().find(|c| c.id == i)), cb.and_then(|i| cols.iter().find(|c| c.id == i))) else {
            return array(e, vm, "UnityEngine.ContactPoint2D", Vec::new());
        };
        // One contact at the closest pair of points between the two shapes.
        let mut best: Option<(f32, Vec2, Vec2)> = None;
        for p in &x.prims {
            for q in &y.prims {
                let from = closest_point(centroid(q), p);
                let to = closest_point(from, q);
                let sep = distance(from, q);
                if best.is_none_or(|b| sep < b.0) {
                    best = Some((sep, from, (to - from).normalize_or(Vec2::Y)));
                }
            }
        }
        let (rb_a, rb_b) = { let w = e.world()?; (w.try_id(&a[2]), w.try_id(&a[3])) };
        let enabled = bool_arg(&a[4])?;
        let items = match best {
            Some((sep, point, normal)) => vec![fill(e, vm, "UnityEngine.ContactPoint2D", vec![
                ("m_Point", Field::Vec2(point)),
                ("m_Normal", Field::Vec2(-normal)),
                ("m_RelativeVelocity", Field::Vec2(Vec2::ZERO)),
                ("m_Separation", Field::F32(sep)),
                ("m_NormalImpulse", Field::F32(0.0)),
                ("m_TangentImpulse", Field::F32(0.0)),
                ("m_Collider", Field::Object(ca)),
                ("m_OtherCollider", Field::Object(cb)),
                ("m_Rigidbody", Field::Object(rb_a)),
                ("m_OtherRigidbody", Field::Object(rb_b)),
                ("m_Enabled", Field::Bool(enabled)),
            ])?],
            None => Vec::new(),
        };
        array(e, vm, "UnityEngine.ContactPoint2D", items)
    });
    // Collider geometry edits.
    const POLYGON: &str = "UnityEngine.PolygonCollider2D";
    let create = |e: &Engine, vm: &mut Runtime, a: &[Value]| {
        let legacy = e.unity_version == "2017.4.24f1";
        let current_id = if legacy { None } else { Some(me(e, a)?) };
        let n = a[1].as_i32()?;
        if !legacy && !(3..=65535).contains(&n) { return Err(host("invalid PolygonCollider2D side count")); }
        let scale = e.layouts.vec2(vm, &a[2])?;
        let offset = e.layouts.vec2(vm, &a[3])?;
        if legacy {
            // EC Windows RVA 0x9ac120: reject without changing the old
            // path, then invoke the generator with refresh=true.
            if n < 3 {
                e.warn("Cannot create a 2D polygon primitive collider with less than two sides.");
                return Ok(None);
            }
            if scale.x <= 0. || scale.y <= 0. {
                e.warn("Cannot create a 2D polygon primitive collider with an axis scale less than or equal to zero.");
                return Ok(None);
            }
        }
        if !(3..=65535).contains(&n) { return Err(host("invalid PolygonCollider2D side count")); }
        if !scale.is_finite() || !offset.is_finite() { return Err(host("invalid polygon coordinates")); }
        let id = match current_id { Some(id) => id, None => me(e, a)? };
        let refresh = legacy || a[4].as_i32()? != 0;
        let step = std::f32::consts::TAU / n as f32;
        let mut old_angle = 0.0f32;
        let points = (0..n).map(|i| {
            let p = if legacy {
                // In EC RVA 0x3a22c0, x subtracts sine, y adds cosine,
                // and every vertex advances one float angle accumulator.
                let xy = Vec2::new(-old_angle.sin(), old_angle.cos());
                old_angle += step;
                offset + xy * scale
            } else {
                let angle = std::f32::consts::TAU * i as f32 / n as f32;
                offset + Vec2::new(angle.sin(), angle.cos()) * scale
            };
            managed::Value::Floats(p.to_array().to_vec())
        }).collect();
        super::props::update_fields(e, id, |f| {
            super::props::set_field(f, "m_Points.m_Paths", managed::Value::Array(vec![managed::Value::Array(points)]));
            super::props::set_field(f, "m_AutoRefresh", managed::Value::Bool(refresh));
        })?;
        Ok(None)
    };
    on(vm, e, POLYGON, &["CreatePrimitive_Internal_Injected"], 4, false, create);
    if e.unity_version == "2017.4.24f1" || e.unity_version.starts_with("4.") || e.unity_version.starts_with("5.") {
        on(vm, e, POLYGON, &["INTERNAL_CALL_CreatePrimitive"], 4, true, create);
    }
    for arity in [2, 3] {
        on(vm, e, "UnityEngine.Collider2D", &["CreateMesh"], arity, false, |e, vm, a| {
            let id = e.world()?.id(&a[0])?;
            let (use_position, use_rotation) = (bool_arg(&a[1])?, bool_arg(&a[2])?);
            let Some(c) = colliders(e)?.into_iter().find(|c| c.id == id) else { return Ok(None) };
            // Body pose: shapes live in the body frame (static colliders: world).
            let (pos, angle) = match c.body {
                Some(b) => {
                    let w = e.world()?;
                    let m = w.world_matrix(w.transform_of(w.owner(b)?)?)?;
                    (m.w_axis.truncate().truncate(), m.x_axis.y.atan2(m.x_axis.x))
                }
                None => (Vec2::ZERO, 0.),
            };
            let (inv, rot) = (Vec2::from_angle(-angle), Vec2::from_angle(angle));
            let to = |p: Vec2| {
                let local = inv.rotate(p - pos);
                (if use_rotation { rot.rotate(local) } else { local }) + if use_position { pos } else { Vec2::ZERO }
            };
            let Some((name, data)) = mesh::build(&c, to).map_err(anyhow_err)? else { return Ok(None) };
            let mo = vm.new_object(&e.managed_type(vm, "UnityEngine.Mesh")?)?;
            let mid = super::material::new_asset(e, vm, mo, 43, &name, Default::default())?;
            e.gfx()?.store_mesh(mid, data);
            Ok(Some(Value::Object(mo)))
        });
    }
    on(vm, e, "UnityEngine.EdgeCollider2D", &["set_points"], 1, false, |e, vm, a| {
        let id = me(e, a)?;
        let pts = vec2_array(e, vm, &a[1])?;
        super::props::update_fields(e, id, |f| super::props::set_field(f, "m_Points", pts))?;
        Ok(None)
    });
    on(vm, e, "UnityEngine.PolygonCollider2D", &["SetPath", "SetPath_Internal"], 2, false, |e, vm, a| {
        let id = me(e, a)?;
        let index = a[1].as_i32()?.max(0) as usize;
        let pts = vec2_array(e, vm, &a[2])?;
        super::props::update_fields(e, id, |f| {
            let mut paths = match super::props::field(f, "m_Points.m_Paths") { Some(managed::Value::Array(p)) => p.clone(), _ => Vec::new() };
            if paths.len() <= index {
                paths.resize(index + 1, managed::Value::Array(Vec::new()));
            }
            paths[index] = pts;
            super::props::set_field(f, "m_Points.m_Paths", managed::Value::Array(paths));
        })?;
        Ok(None)
    });
    // Rigidbody2D.
    on(vm, e, RB, &["AddForce_Injected"], 2, false, |e, vm, a| {
        let id = me(e, a)?;
        let v = e.layouts.vec2(vm, &a[1])?;
        let dt = e.clock()?.fixed_delta;
        let scale = if a[2].as_i32()? == 0 { dt } else { 1.0 };
        pend(e, id, |p| p.impulse += v * scale)?;
        Ok(None)
    });
    on(vm, e, RB, &["AddForceAtPosition_Injected"], 3, false, |e, vm, a| {
        let id = me(e, a)?;
        let (v, at) = (e.layouts.vec2(vm, &a[1])?, e.layouts.vec2(vm, &a[2])?);
        let dt = e.clock()?.fixed_delta;
        let scale = if a[3].as_i32()? == 0 { dt } else { 1.0 };
        pend(e, id, |p| p.at.push((v * scale, at)))?;
        Ok(None)
    });
    on(vm, e, RB, &["AddTorque"], 2, false, |e, _, a| {
        let id = me(e, a)?;
        let t = f32_arg(&a[1])?;
        let dt = e.clock()?.fixed_delta;
        let scale = if a[2].as_i32()? == 0 { dt } else { 1.0 };
        pend(e, id, |p| p.torque += t * scale)?;
        Ok(None)
    });
    on(vm, e, RB, &["MovePosition_Injected"], 1, false, |e, vm, a| {
        let id = me(e, a)?;
        let v = e.layouts.vec2(vm, &a[1])?;
        pend(e, id, |p| p.position = Some(v))?;
        Ok(None)
    });
    on(vm, e, RB, &["MoveRotation", "MoveRotation_Angle"], 1, false, |e, _, a| {
        let id = me(e, a)?;
        let v = f32_arg(&a[1])?;
        pend(e, id, |p| p.rotation = Some(v))?;
        Ok(None)
    });
    on(vm, e, RB, &["Sleep"], 0, false, |e, _, a| { let id = me(e, a)?; pend(e, id, |p| p.sleep = Some(true))?; Ok(None) });
    on(vm, e, RB, &["WakeUp"], 0, false, |e, _, a| { let id = me(e, a)?; pend(e, id, |p| p.sleep = Some(false))?; Ok(None) });
    for (name, awake) in [("IsSleeping", false), ("IsAwake", true)] {
        on(vm, e, RB, &[name], 0, false, move |e, _, a| {
            let id = me(e, a)?;
            let sleeping = with_body(e, id, |s, h| Ok(h.map(|h| s.world.state(h).map(|st| st.sleeping)).transpose().map_err(anyhow_err)?.unwrap_or(false)))?;
            Ok(boolean(sleeping != awake))
        });
    }
    on(vm, e, RB, &["get_velocity_Injected"], 1, false, |e, vm, a| {
        let id = me(e, a)?;
        let v = with_body(e, id, |s, h| Ok(h.map(|h| s.world.state(h).map(|st| st.linear_velocity.truncate())).transpose().map_err(anyhow_err)?.unwrap_or(Vec2::ZERO)))?;
        e.layouts.put_vec2(vm, &a[1], v)?;
        Ok(None)
    });
    on(vm, e, RB, &["set_velocity_Injected"], 1, false, |e, vm, a| {
        let id = me(e, a)?;
        let v = e.layouts.vec2(vm, &a[1])?;
        pend(e, id, |p| p.velocity = Some(v))?;
        Ok(None)
    });
    on(vm, e, RB, &["get_angularVelocity"], 0, false, |e, _, a| {
        let id = me(e, a)?;
        let w = with_body(e, id, |s, h| Ok(h.map(|h| s.world.state(h).map(|st| st.angular_velocity.z.to_degrees())).transpose().map_err(anyhow_err)?.unwrap_or(0.0)))?;
        Ok(Some(Value::F32(w)))
    });
    on(vm, e, RB, &["set_angularVelocity"], 1, false, |e, _, a| {
        let id = me(e, a)?;
        let v = f32_arg(&a[1])?;
        pend(e, id, |p| p.angular = Some(v))?;
        Ok(None)
    });
    on(vm, e, RB, &["get_position_Injected"], 1, false, |e, vm, a| {
        let id = me(e, a)?;
        let p = with_body(e, id, |s, h| Ok(h.map(|h| s.world.state(h).map(|st| st.pose.translation.truncate())).transpose().map_err(anyhow_err)?))?;
        let p = match p { Some(p) => p, None => { let w = e.world()?; let tr = w.transform_of(w.owner(id)?)?; w.world_position(tr)?.truncate() } };
        e.layouts.put_vec2(vm, &a[1], p)?;
        Ok(None)
    });
    on(vm, e, RB, &["get_rotation"], 0, false, |e, _, a| {
        let id = me(e, a)?;
        let r = with_body(e, id, |s, h| Ok(h.map(|h| s.world.state(h).map(|st| angle_of(st.pose.rotation).to_degrees())).transpose().map_err(anyhow_err)?))?;
        let r = match r { Some(r) => r, None => { let w = e.world()?; let tr = w.transform_of(w.owner(id)?)?; angle_of(w.world_rotation(tr)?).to_degrees() } };
        Ok(Some(Value::F32(r)))
    });
    queries::install(vm, e);
    shape_groups::install(vm, e);
    legacy_rays::install(vm, e);
    legacy_collider_ray55::install(vm, e);
    legacy_overlaps::install(vm, e);
    legacy_shape_casts::install(vm, e);
    joints::install(vm, e);
}

fn vec2_array(e: &Engine, vm: &mut Runtime, v: &Value) -> R<managed::Value> {
    if v.is_null() {
        return Ok(managed::Value::Array(Vec::new()));
    }
    let items = vm.array_values(v)?;
    let mut out = Vec::with_capacity(items.len());
    for item in items {
        let p = e.layouts.vec2(vm, &item)?;
        out.push(managed::Value::Floats(vec![p.x, p.y]));
    }
    Ok(managed::Value::Array(out))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ray_hits_box_circle_and_edge_at_expected_distances() {
        let square = Prim::Poly(ccw(vec![Vec2::new(1.0, -1.0), Vec2::new(3.0, -1.0), Vec2::new(3.0, 1.0), Vec2::new(1.0, 1.0)]));
        let (t, n) = ray_prim(Vec2::ZERO, Vec2::X, &square, 0.0).unwrap();
        assert!((t - 1.0).abs() < 1e-5 && n.abs_diff_eq(Vec2::NEG_X, 1e-5));
        // A circle cast of radius 0.5 stops half a unit earlier.
        let (t, _) = ray_prim(Vec2::ZERO, Vec2::X, &square, 0.5).unwrap();
        assert!((t - 0.5).abs() < 1e-4);
        let circle = Prim::Capsule(Vec2::new(0.0, 5.0), Vec2::new(0.0, 5.0), 1.0);
        let (t, n) = ray_prim(Vec2::ZERO, Vec2::Y, &circle, 0.0).unwrap();
        assert!((t - 4.0).abs() < 1e-5 && n.abs_diff_eq(Vec2::NEG_Y, 1e-5));
        let edge = Prim::Capsule(Vec2::new(-1.0, 2.0), Vec2::new(1.0, 2.0), 0.0);
        assert!((ray_prim(Vec2::ZERO, Vec2::Y, &edge, 0.0).unwrap().0 - 2.0).abs() < 1e-5);
        assert!(ray_prim(Vec2::ZERO, Vec2::NEG_Y, &edge, 0.0).is_none());
    }

    #[test]
    fn concave_polygon_triangulates_to_its_area() {
        let l = [Vec2::new(0.0, 0.0), Vec2::new(2.0, 0.0), Vec2::new(2.0, 1.0), Vec2::new(1.0, 1.0), Vec2::new(1.0, 2.0), Vec2::new(0.0, 2.0)];
        let tris = triangulate(&l);
        assert_eq!(tris.len(), 4);
        let area: f32 = tris.iter().map(|t| (t[1] - t[0]).perp_dot(t[2] - t[0]) * 0.5).sum();
        assert!((area - 3.0).abs() < 1e-5);
        assert!(distance(Vec2::new(1.5, 1.5), &Prim::Poly(ccw(l.to_vec()))) > 0.0);
    }
}

/// A camera ray hits each collider at its own world Z. Flattening the
/// direction first loses the distance ordering and all head-on rays.
pub(crate) fn first_hit(e: &Engine, origin: Vec3, direction: Vec3, distance: f32, mask: i32) -> R<Option<i32>> {
    let hits = queries::ray_intersection(e, &colliders(e)?, origin, direction, distance, mask)?;
    Ok(hits.first().map(|h| h.collider))
}

#[test]
#[ignore = "requires original EC 2017.4.24f1 modules in UNITY_MODULES_2017"]
fn installed_ec_polygon_create_primitive_preserves_original_path_winding() -> anyhow::Result<()> {
    let dir = std::path::PathBuf::from(std::env::var("UNITY_MODULES_2017")?);
    let mut vm = Runtime::with_game_config(Default::default());
    for name in ["mscorlib", "UnityEngine.CoreModule"] {
        vm.load_assembly(&std::fs::read(dir.join(format!("{name}.dll")))?)?;
    }
    let physics = vm.load_assembly(&std::fs::read(dir.join("UnityEngine.Physics2DModule.dll"))?)?;
    let e = crate::native::session::empty_engine("2017.4.24f1", [640, 480]);
    super::install(&mut vm, &e);
    let scene = e.world()?.new_scene("Polygon", "Polygon.unity", 0);
    e.world()?.active_scene = scene;
    let go = super::core::create_game_object(&e, &mut vm, None, "legacy polygon", false)?;
    let ty = e.managed_type(&vm, "UnityEngine.PolygonCollider2D")?;
    let id = super::core::add_component(&e, &mut vm, go, &ty)?;
    let collider = e.world()?.wrapper(id)?;
    let call = vm.find_method(physics, "UnityEngine.PolygonCollider2D", "CreatePrimitive", 3)?;
    let scale = e.layouts.new_vec2(&mut vm, Vec2::new(2., 3.))?;
    let offset = e.layouts.new_vec2(&mut vm, Vec2::new(10., 20.))?;
    vm.invoke(call.clone(), &[collider.clone(), Value::I32(4), scale.clone(), offset.clone()])?;
    let paths = || -> anyhow::Result<_> {
        let (fields, _) = super::props::component_fields(&e, id)?;
        let value = super::props::field(&fields, "m_Points.m_Paths").expect("new path");
        let managed::Value::Array(list) = value else { anyhow::bail!("expected list of paths") };
        let [managed::Value::Array(points)] = list.as_slice() else { anyhow::bail!("expected one path") };
        Ok(points.iter().map(|p| {
            let managed::Value::Floats(pair) = p else { panic!("expected point") };
            Vec2::from_slice(pair)
        }).collect::<Vec<_>>())
    };
    let points = paths()?;
    let expected = [Vec2::new(10., 23.), Vec2::new(8., 20.), Vec2::new(10., 17.), Vec2::new(12., 20.)];
    assert!(points.iter().zip(expected).all(|(a,b)| a.abs_diff_eq(b, 1e-4)));
    assert_eq!(points.len(), 4);
    vm.invoke(call.clone(), &[collider.clone(), Value::I32(2), scale, offset.clone()])?;
    let bad = e.layouts.new_vec2(&mut vm, Vec2::new(0., 3.))?;
    vm.invoke(call, &[collider, Value::I32(4), bad, offset])?;
    assert_eq!(paths()?, points);
    Ok(())
}
