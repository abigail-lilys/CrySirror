// SPDX-License-Identifier: MPL-2.0
//! Physics2D shape queries of every ABI generation over the collider
//! primitives: point/circle/box/capsule/area overlaps, ray/line/shape casts,
//! 3D-ray intersections, distances, closest points and contacts.
//!
//! The 2017 `INTERNAL_CALL_*`, 2018 `*_Internal_Injected` and 2019
//! `PhysicsScene2D` forms differ only in a leading scene argument and in how
//! results are returned (out struct, returned array, caller array, List),
//! so each query is one shape plus an output mode.
//!
//! Overlaps use exact convex distances (separating axes, closest features).
//! Shape casts advance conservatively along the direction (each step is the
//! current separation), exact up to `EPSILON`; a shape that starts inside a
//! collider hits it at distance 0. Contacts are one point per touching pair
//! (within the default contact offset), as `Collision2D` reports them here.
use super::*;

const CONTACT: &str = "UnityEngine.ContactPoint2D";
const EPSILON: f32 = 1e-4;
/// Physics2D.defaultContactOffset: shapes this close count as touching.
const CONTACT_OFFSET: f32 = 0.01;

/// A convex core (point, segment or polygon) inflated by a radius.
#[derive(Clone, Debug)]
struct Core {
    points: Vec<Vec2>,
    radius: f32,
}

fn core(p: &Prim) -> Core {
    match p {
        Prim::Poly(points) => Core { points: points.clone(), radius: 0.0 },
        Prim::Capsule(a, b, r) => Core { points: if a == b { vec![*a] } else { vec![*a, *b] }, radius: *r },
    }
}

fn edges(points: &[Vec2]) -> impl Iterator<Item = (Vec2, Vec2)> + '_ {
    let n = points.len();
    (0..if n > 2 { n } else { n.saturating_sub(1) }).map(move |i| (points[i], points[(i + 1) % n]))
}

fn inside(p: Vec2, poly: &[Vec2]) -> bool {
    if poly.len() <= 2 {
        return false;
    }
    let area: f32 = (0..poly.len()).map(|i| poly[i].perp_dot(poly[(i + 1) % poly.len()])).sum();
    area > 1e-12
        && (0..poly.len()).all(|i| (poly[(i + 1) % poly.len()] - poly[i]).perp_dot(p - poly[i]) >= 0.0)
}

fn segments_cross(a: Vec2, b: Vec2, c: Vec2, d: Vec2) -> bool {
    let (d1, d2) = ((b - a).perp_dot(c - a), (b - a).perp_dot(d - a));
    let (d3, d4) = ((d - c).perp_dot(a - c), (d - c).perp_dot(b - c));
    d1 * d2 <= 0.0 && d3 * d4 <= 0.0 && (d1 != 0.0 || d2 != 0.0)
}

/// Closest points between two convex cores, or `None` when they intersect.
fn core_closest(a: &[Vec2], b: &[Vec2]) -> Option<(Vec2, Vec2)> {
    if a.iter().any(|p| inside(*p, b)) || b.iter().any(|p| inside(*p, a)) {
        return None;
    }
    for (p, q) in edges(a) {
        for (r, s) in edges(b) {
            if segments_cross(p, q, r, s) {
                return None;
            }
        }
    }
    let mut best: Option<(f32, Vec2, Vec2)> = None;
    let mut consider = |pa: Vec2, pb: Vec2| {
        let d = pa.distance_squared(pb);
        if best.is_none_or(|(bd, ..)| d < bd) {
            best = Some((d, pa, pb));
        }
    };
    let segs = |pts: &[Vec2]| -> Vec<(Vec2, Vec2)> { if pts.len() == 1 { vec![(pts[0], pts[0])] } else { edges(pts).collect() } };
    for &p in a {
        for (r, s) in segs(b) {
            consider(p, point_segment(p, r, s));
        }
    }
    for &p in b {
        for (r, s) in segs(a) {
            consider(point_segment(p, r, s), p);
        }
    }
    best.map(|(_, pa, pb)| (pa, pb))
}

/// Signed separation of two primitives with their closest points and the
/// normal from `a` towards `b` (overlap gives a separation <= 0).
fn separation(a: &Prim, b: &Prim) -> (f32, Vec2, Vec2, Vec2) {
    let (ca, cb) = (core(a), core(b));
    match core_closest(&ca.points, &cb.points) {
        Some((pa, pb)) => {
            let n = (pb - pa).normalize_or(Vec2::Y);
            let gap = pa.distance(pb) - ca.radius - cb.radius;
            (gap, pa + n * ca.radius, pb - n * cb.radius, n)
        }
        None => {
            // Overlapping cores: depth from the nearest boundary of `b`.
            let c = centroid(a);
            let depth = -distance(c, b).abs() - ca.radius;
            let pb = closest_point(c, b);
            let n = (pb - c).normalize_or(Vec2::Y);
            (depth.min(0.0), c, pb, n)
        }
    }
}

fn prims_separation(a: &[Prim], b: &[Prim]) -> Option<(f32, Vec2, Vec2, Vec2)> {
    let mut best: Option<(f32, Vec2, Vec2, Vec2)> = None;
    for p in a {
        for q in b {
            let s = separation(p, q);
            if best.is_none_or(|b| s.0 < b.0) {
                best = Some(s);
            }
        }
    }
    best
}

/// A query shape as primitives at the origin.
pub(super) fn rotated_box(centre: Vec2, size: Vec2, angle: f32) -> Prim {
    let (s, c) = angle.to_radians().sin_cos();
    let h = size * 0.5;
    let corners = [Vec2::new(-h.x, -h.y), Vec2::new(h.x, -h.y), Vec2::new(h.x, h.y), Vec2::new(-h.x, h.y)];
    Prim::Poly(corners.iter().map(|p| centre + Vec2::new(p.x * c - p.y * s, p.x * s + p.y * c)).collect())
}

/// CapsuleDirection2D: Vertical 0 (radius from the width), Horizontal 1.
pub(super) fn capsule(centre: Vec2, size: Vec2, direction: i32, angle: f32) -> Prim {
    let (r, half, axis) = if direction == 1 { (size.y * 0.5, (size.x * 0.5 - size.y * 0.5).max(0.0), Vec2::X) } else { (size.x * 0.5, (size.y * 0.5 - size.x * 0.5).max(0.0), Vec2::Y) };
    let (s, c) = angle.to_radians().sin_cos();
    let a = Vec2::new(axis.x * c - axis.y * s, axis.x * s + axis.y * c) * half;
    Prim::Capsule(centre - a, centre + a, r)
}

fn translated(p: &Prim, by: Vec2) -> Prim {
    match p {
        Prim::Poly(points) => Prim::Poly(points.iter().map(|q| *q + by).collect()),
        Prim::Capsule(a, b, r) => Prim::Capsule(*a + by, *b + by, *r),
    }
}

/// Overlapping colliders of a shape, in collider order.
pub(super) fn overlap(cols: &[Collider2], f: &Filter, shape: &Prim, skip: Option<i32>) -> Vec<i32> {
    cols.iter()
        .filter(|c| f.accepts(c) && Some(c.id) != skip)
        .filter(|c| prims_separation(std::slice::from_ref(shape), &c.prims).is_some_and(|s| s.0 <= 0.0))
        .map(|c| c.id)
        .collect()
}

/// Conservative-advancement sweep of `shape` along `dir` up to `max`.
pub(super) fn sweep(cols: &[Collider2], f: &Filter, shape: &Prim, dir: Vec2, max: f32) -> Vec<Hit2> {
    let len = dir.length();
    if len < 1e-12 {
        let mut hits: Vec<(f32, Hit2)> = cols
            .iter()
            .filter(|c| f.accepts(c))
            .filter_map(|c| {
                let (sep, _, pb, n) = prims_separation(std::slice::from_ref(shape), &c.prims)?;
                (sep <= EPSILON).then(|| {
                    (
                        c.z,
                        Hit2 {
                            collider: c.id,
                            point: pb,
                            normal: -n,
                            centroid: centroid(shape),
                            distance: 0.0,
                            fraction: 0.0,
                        },
                    )
                })
            })
            .collect();
        hits.sort_by(|a, b| a.0.total_cmp(&b.0));
        return hits.into_iter().map(|(_, h)| h).collect();
    }
    let d = dir / len;
    let max = if max.is_finite() { max } else { 1e6 };
    let mut hits = Vec::new();
    for c in cols.iter().filter(|c| f.accepts(c)) {
        let mut t = 0.0f32;
        for _ in 0..128 {
            let moved = translated(shape, d * t);
            let Some((sep, pa, pb, n)) = prims_separation(std::slice::from_ref(&moved), &c.prims) else { break };
            if sep <= EPSILON {
                let centre = centroid(&moved);
                let _ = pa;
                hits.push(Hit2 { collider: c.id, point: pb, normal: -n, centroid: centre, distance: t, fraction: t / max.max(1e-12) });
                break;
            }
            t += sep;
            if t > max {
                break;
            }
        }
    }
    hits.sort_by(|a, b| a.distance.total_cmp(&b.distance));
    hits
}

/// A 3D ray against 2D colliders at their transform depth, nearest first.
pub(super) fn ray_intersection(e: &Engine, cols: &[Collider2], origin: Vec3, dir: Vec3, max: f32, mask: i32) -> R<Vec<Hit2>> {
    let triggers = flag2d(e, "m_QueriesHitTriggers", true)?;
    let mut hits = Vec::new();
    let d = dir.normalize_or_zero();
    for c in cols.iter().filter(|c| (triggers || !c.trigger) && mask & (1 << c.layer) != 0) {
        if d.z.abs() < 1e-9 {
            continue;
        }
        let t = (c.z - origin.z) / d.z;
        if !(0.0..=max).contains(&t) {
            continue;
        }
        let p = (origin + d * t).truncate();
        if c.prims.iter().any(|q| distance(p, q) <= 0.0) {
            hits.push(Hit2 { collider: c.id, point: p, normal: -d.truncate().normalize_or_zero(), centroid: p, distance: t, fraction: t / max.max(1e-12) });
        }
    }
    hits.sort_by(|a, b| a.distance.total_cmp(&b.distance));
    Ok(hits)
}

#[derive(Clone, Copy)]
enum Shape {
    Ray,
    Line,
    Circle,
    Box,
    Capsule,
    Point,
    Area,
    Collider,
    RayIntersection,
}

#[derive(Clone, Copy, PartialEq)]
enum Out {
    /// `out` struct or returned Collider2D.
    First,
    /// Returned array.
    All,
    /// Caller array (count returned).
    Buffer,
    /// Caller List (count returned).
    List,
    /// A `PhysicsBuffer2D` taken from the allocator operand (6000.5+).
    Native,
}

enum Query {
    Cast(Prim, Vec2, f32, Filter),
    Overlap(Prim, Filter, Option<i32>),
    Ray3(Vec3, Vec3, f32, i32),
}

fn collider_shape(cols: &[Collider2], id: i32) -> Option<&Collider2> {
    cols.iter().find(|c| c.id == id)
}

/// Parse a query's shape arguments; returns the query and the index of the
/// first argument after them (the output, if any).
fn parse(e: &Engine, vm: &mut Runtime, shape: Shape, overlap_query: bool, a: &[Value]) -> R<(Query, usize)> {
    let v2 = |vm: &mut Runtime, v: &Value| e.layouts.vec2(vm, v);
    Ok(match shape {
        Shape::Ray => (Query::Cast(Prim::Capsule(v2(vm, &a[0])?, v2(vm, &a[0])?, 0.0), v2(vm, &a[1])?, f32_arg(&a[2])?, filter(e, vm, &a[3])?), 4),
        Shape::Line => {
            let (s, t) = (v2(vm, &a[0])?, v2(vm, &a[1])?);
            (Query::Cast(Prim::Capsule(s, s, 0.0), t - s, (t - s).length(), filter(e, vm, &a[2])?), 3)
        }
        Shape::Circle if !overlap_query => {
            let o = v2(vm, &a[0])?;
            (Query::Cast(Prim::Capsule(o, o, f32_arg(&a[1])?), v2(vm, &a[2])?, f32_arg(&a[3])?, filter(e, vm, &a[4])?), 5)
        }
        Shape::Circle => {
            let o = v2(vm, &a[0])?;
            (Query::Overlap(Prim::Capsule(o, o, f32_arg(&a[1])?), filter(e, vm, &a[2])?, None), 3)
        }
        Shape::Box if !overlap_query => {
            let b = rotated_box(v2(vm, &a[0])?, v2(vm, &a[1])?, f32_arg(&a[2])?);
            (Query::Cast(b, v2(vm, &a[3])?, f32_arg(&a[4])?, filter(e, vm, &a[5])?), 6)
        }
        Shape::Box => (Query::Overlap(rotated_box(v2(vm, &a[0])?, v2(vm, &a[1])?, f32_arg(&a[2])?), filter(e, vm, &a[3])?, None), 4),
        Shape::Capsule if !overlap_query => {
            let c = capsule(v2(vm, &a[0])?, v2(vm, &a[1])?, a[2].as_i32()?, f32_arg(&a[3])?);
            (Query::Cast(c, v2(vm, &a[4])?, f32_arg(&a[5])?, filter(e, vm, &a[6])?), 7)
        }
        Shape::Capsule => (Query::Overlap(capsule(v2(vm, &a[0])?, v2(vm, &a[1])?, a[2].as_i32()?, f32_arg(&a[3])?), filter(e, vm, &a[4])?, None), 5),
        Shape::Point => {
            let p = v2(vm, &a[0])?;
            (Query::Overlap(Prim::Capsule(p, p, 0.0), filter(e, vm, &a[1])?, None), 2)
        }
        Shape::Area => {
            let (p, q) = (v2(vm, &a[0])?, v2(vm, &a[1])?);
            let (lo, hi) = (p.min(q), p.max(q));
            let poly = Prim::Poly(vec![lo, Vec2::new(hi.x, lo.y), hi, Vec2::new(lo.x, hi.y)]);
            (Query::Overlap(poly, filter(e, vm, &a[2])?, None), 3)
        }
        Shape::Collider => {
            let id = e.world()?.id(&a[0])?;
            let cols = colliders(e)?;
            let prims = collider_shape(&cols, id).map(|c| c.prims.clone()).unwrap_or_default();
            // The collider's primitives as one query: overlap any of them.
            let f = filter(e, vm, &a[1])?;
            let shape = prims.into_iter().next().unwrap_or(Prim::Poly(Vec::new()));
            (Query::Overlap(shape, f, Some(id)), 2)
        }
        Shape::RayIntersection => {
            let (o, d) = (e.layouts.vec3(vm, &a[0])?, e.layouts.vec3(vm, &a[1])?);
            (Query::Ray3(o, d, f32_arg(&a[2])?, a[3].as_i32()?), 4)
        }
    })
}

fn run_query(e: &Engine, vm: &mut Runtime, shape: Shape, out: Out, a: &[Value]) -> R<Option<Value>> {
    let overlap_query = matches!(shape, Shape::Point | Shape::Area | Shape::Collider) || OVERLAP.with(|o| o.get());
    let (query, next) = parse(e, vm, shape, overlap_query, a)?;
    let cols = colliders(e)?;
    match query {
        Query::Overlap(prim, f, skip) => {
            // OverlapCollider tests every primitive of the collider.
            let ids = if let (Shape::Collider, Some(me)) = (shape, skip) {
                let prims = collider_shape(&cols, me).map(|c| c.prims.clone()).unwrap_or_default();
                let mut ids: Vec<i32> = Vec::new();
                for p in &prims {
                    for id in overlap(&cols, &f, p, skip) {
                        if !ids.contains(&id) {
                            ids.push(id);
                        }
                    }
                }
                ids
            } else {
                overlap(&cols, &f, &prim, skip)
            };
            let values: Vec<Value> = { let w = e.world()?; ids.iter().map(|&id| w.wrapper(id)).collect::<R<Vec<_>>>()? };
            match out {
                Out::First => Ok(Some(values.into_iter().next().unwrap_or(Value::Null))),
                Out::All => array(e, vm, "UnityEngine.Collider2D", values),
                Out::Buffer => fill_buffer(vm, &crate::native::math::deref(vm, &a[next])?, values),
                Out::List => list(vm, &a[next], values),
                Out::Native => collider_buffer(e, vm, &a[next], &ids),
            }
        }
        Query::Cast(prim, dir, max, f) => {
            let hits = sweep(&cols, &f, &prim, dir, max);
            hits_out(e, vm, out, hits, a.get(next))
        }
        Query::Ray3(o, d, max, mask) => {
            let hits = ray_intersection(e, &cols, o, d, max, mask)?;
            hits_out(e, vm, out, hits, a.get(next))
        }
    }
}

fn hits_out(e: &Engine, vm: &mut Runtime, out: Out, hits: Vec<Hit2>, target: Option<&Value>) -> R<Option<Value>> {
    match out {
        Out::First => {
            let v = hit_value(e, vm, hits.first())?;
            write_out(vm, target.ok_or_else(|| host("Physics2D query output"))?, v)?;
            Ok(None)
        }
        Out::All => {
            let values = hits.iter().map(|h| hit_value(e, vm, Some(h))).collect::<R<Vec<_>>>()?;
            array(e, vm, HIT, values)
        }
        Out::Buffer => {
            let values = hits.iter().map(|h| hit_value(e, vm, Some(h))).collect::<R<Vec<_>>>()?;
            let t = crate::native::math::deref(vm, target.ok_or_else(|| host("Physics2D result buffer"))?)?;
            fill_buffer(vm, &t, values)
        }
        Out::List => {
            let values = hits.iter().map(|h| hit_value(e, vm, Some(h))).collect::<R<Vec<_>>>()?;
            list(vm, target.ok_or_else(|| host("Physics2D result list"))?, values)
        }
        Out::Native => {
            let values = hits.iter().map(|h| hit_value(e, vm, Some(h))).collect::<R<Vec<_>>>()?;
            buffer(e, vm, target.ok_or_else(|| host("Physics2D allocator"))?, HIT, values)
        }
    }
}

/// The values in memory of `allocator`, which the caller disposes.
fn buffer(e: &Engine, vm: &mut Runtime, allocator: &Value, element: &str, values: Vec<Value>) -> R<Option<Value>> {
    let ty = e.managed_type(vm, element)?;
    // The 6000.4 ABI used the low-level nested type before the buffer
    // moved to PhysicsScripting2D. Both have pointer, size and allocator.
    let output = if e.managed_type_if_loaded(vm, "UnityEngine.PhysicsScripting2D+PhysicsBuffer2D")?.is_some() {
        "UnityEngine.PhysicsScripting2D+PhysicsBuffer2D"
    } else {
        "UnityEngine.LowLevelPhysics2D.PhysicsLowLevelScripting2D+PhysicsBuffer"
    };
    let size = vm.unmanaged_size(&ty)?.ok_or_else(|| host("Physics2D buffer element"))?;
    let mut address = Value::NativeInt(0);
    if !values.is_empty() {
        let mut bytes = Vec::with_capacity(size * values.len());
        for v in &values {
            bytes.extend(vm.native_value_image(&ty, v)?);
        }
        address = crate::native::bind::collections::malloc(e, vm, &[Value::I64(bytes.len() as i64), Value::I32(16), allocator.clone()])?
            .filter(|p| p.as_native_int().is_ok_and(|p| p != 0))
            .ok_or_else(|| host("Physics2D results need a valid allocator"))?;
        vm.write_native(address.as_native_int()? as usize, &bytes)?;
    }
    crate::native::bind::physics::named(e, vm, output, &[
        ("m_Buffer", address),
        ("m_Size", Value::I32(values.len() as i32)),
        ("m_Allocator", allocator.clone()),
    ])
    .map(Some)
}

/// Colliders travel as entity ids in native results.
fn collider_buffer(e: &Engine, vm: &mut Runtime, allocator: &Value, ids: &[i32]) -> R<Option<Value>> {
    const ID: &str = "UnityEngine.EntityId";
    let ty = e.managed_type(vm, ID)?;
    let values = ids.iter().map(|&id| crate::native::bind::entity_ids::encode(vm, &ty, id)).collect::<R<Vec<_>>>()?;
    buffer(e, vm, allocator, ID, values)
}

fn list(vm: &mut Runtime, target: &Value, values: Vec<Value>) -> R<Option<Value>> {
    let n = values.len() as i32;
    if let Value::Object(l) = target {
        vm.list_assign(*l, values)?;
    }
    Ok(Some(Value::I32(n)))
}

thread_local! {
    /// Whether the query being parsed is an overlap (circle/box/capsule
    /// shapes have both overlap and cast forms).
    static OVERLAP: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// One point at the closest features of two touching colliders.
fn contact(e: &Engine, vm: &mut Runtime, x: &Collider2, y: &Collider2) -> R<Option<Value>> {
    let Some((sep, pa, _, n)) = prims_separation(&x.prims, &y.prims) else { return Ok(None) };
    if sep > CONTACT_OFFSET {
        return Ok(None);
    }
    Ok(Some(fill(e, vm, "UnityEngine.ContactPoint2D", vec![
        ("m_Point", Field::Vec2(pa)),
        ("m_Normal", Field::Vec2(-n)),
        ("m_RelativeVelocity", Field::Vec2(Vec2::ZERO)),
        ("m_Separation", Field::F32(sep)),
        ("m_NormalImpulse", Field::F32(0.0)),
        ("m_TangentImpulse", Field::F32(0.0)),
        ("m_Collider", Field::Object(Some(x.id))),
        ("m_OtherCollider", Field::Object(Some(y.id))),
        ("m_Rigidbody", Field::Object(x.body)),
        ("m_OtherRigidbody", Field::Object(y.body)),
        ("m_Enabled", Field::Bool(true)),
    ])?))
}

pub(super) fn touching(x: &Collider2, y: &Collider2) -> bool {
    x.id != y.id && prims_separation(&x.prims, &y.prims).is_some_and(|s| s.0 <= CONTACT_OFFSET)
}

pub(super) fn ignored(_e: &Engine, a: i32, b: i32) -> R<bool> {
    let key = (a.min(b), a.max(b));
    Ok(state()?.ignored.contains(&key))
}

#[derive(Default)]
struct State {
    ignored: std::collections::HashSet<(i32, i32)>,
}

fn state() -> R<MutexGuard<'static, State>> {
    static STATE: std::sync::OnceLock<Mutex<State>> = std::sync::OnceLock::new();
    STATE.get_or_init(Default::default).lock().map_err(|_| host("Physics2D query state lock"))
}

/// Contacts (or touching colliders) of the colliders `mine` against all
/// others accepted by `f`.
fn contacts(e: &Engine, vm: &mut Runtime, mine: &[i32], f: Option<&Filter>, colliders_only: bool) -> R<Vec<Value>> {
    let cols = colliders(e)?;
    let mut out = Vec::new();
    for x in cols.iter().filter(|c| mine.contains(&c.id)) {
        for y in cols.iter().filter(|y| !mine.contains(&y.id) && f.is_none_or(|f| f.accepts(y))) {
            if !touching(x, y) || ignored(e, x.id, y.id)? {
                continue;
            }
            if colliders_only {
                out.push(e.world()?.wrapper(y.id)?);
            } else if let Some(c) = contact(e, vm, x, y)? {
                out.push(c);
            }
        }
    }
    Ok(out)
}

fn body_colliders(e: &Engine, body: i32) -> R<Vec<i32>> {
    Ok(colliders(e)?.iter().filter(|c| c.body == Some(body)).map(|c| c.id).collect())
}

#[path = "modern_space.rs"]
mod modern_space;
#[path = "composited.rs"]
mod composited;
#[path = "release2023.rs"]
mod release2023;

pub(super) fn install(vm: &mut Runtime, e: &Shared) {
    modern_space::install(vm, e);
    const S2: &str = "UnityEngine.PhysicsScene2D";
    // (owner, name, arity, shape, overlap form, output, leading scene argument)
    let table: &[(&str, &str, usize, Shape, bool, Out, bool)] = &[
        (P2, "RaycastAll_Internal_Injected", 4, Shape::Ray, false, Out::All, false),
        (P2, "RaycastAll_Internal_Injected", 5, Shape::Ray, false, Out::All, true),
        (P2, "RaycastNonAlloc_Internal_Injected", 5, Shape::Ray, false, Out::Buffer, false),
        (P2, "INTERNAL_CALL_Internal_RaycastAll", 4, Shape::Ray, false, Out::All, false),
        (P2, "INTERNAL_CALL_Internal_RaycastNonAlloc", 5, Shape::Ray, false, Out::Buffer, false),
        (S2, "RaycastArray_Internal_Injected", 6, Shape::Ray, false, Out::Buffer, true),
        (S2, "RaycastList_Internal_Injected", 6, Shape::Ray, false, Out::List, true),
        (P2, "LinecastNonAlloc_Internal_Injected", 4, Shape::Line, false, Out::Buffer, false),
        (P2, "INTERNAL_CALL_Internal_LinecastNonAlloc", 4, Shape::Line, false, Out::Buffer, false),
        (S2, "LinecastArray_Internal_Injected", 5, Shape::Line, false, Out::Buffer, true),
        (S2, "LinecastNonAllocList_Internal_Injected", 5, Shape::Line, false, Out::List, true),
        (P2, "CircleCastAll_Internal_Injected", 5, Shape::Circle, false, Out::All, false),
        (P2, "CircleCastAll_Internal_Injected", 6, Shape::Circle, false, Out::All, true),
        (P2, "CircleCastNonAlloc_Internal_Injected", 6, Shape::Circle, false, Out::Buffer, false),
        (P2, "INTERNAL_CALL_Internal_CircleCast", 6, Shape::Circle, false, Out::First, false),
        (P2, "INTERNAL_CALL_Internal_CircleCastAll", 5, Shape::Circle, false, Out::All, false),
        (P2, "INTERNAL_CALL_Internal_CircleCastNonAlloc", 6, Shape::Circle, false, Out::Buffer, false),
        (S2, "CircleCast_Internal_Injected", 7, Shape::Circle, false, Out::First, true),
        (S2, "CircleCastArray_Internal_Injected", 7, Shape::Circle, false, Out::Buffer, true),
        (S2, "CircleCastList_Internal_Injected", 7, Shape::Circle, false, Out::List, true),
        (P2, "BoxCast_Internal_Injected", 7, Shape::Box, false, Out::First, false),
        (P2, "BoxCastAll_Internal_Injected", 6, Shape::Box, false, Out::All, false),
        (P2, "BoxCastAll_Internal_Injected", 7, Shape::Box, false, Out::All, true),
        (P2, "BoxCastNonAlloc_Internal_Injected", 7, Shape::Box, false, Out::Buffer, false),
        (P2, "INTERNAL_CALL_Internal_BoxCast", 7, Shape::Box, false, Out::First, false),
        (P2, "INTERNAL_CALL_Internal_BoxCastAll", 6, Shape::Box, false, Out::All, false),
        (P2, "INTERNAL_CALL_Internal_BoxCastNonAlloc", 7, Shape::Box, false, Out::Buffer, false),
        (S2, "BoxCast_Internal_Injected", 8, Shape::Box, false, Out::First, true),
        (S2, "BoxCastArray_Internal_Injected", 8, Shape::Box, false, Out::Buffer, true),
        (S2, "BoxCastList_Internal_Injected", 8, Shape::Box, false, Out::List, true),
        (P2, "CapsuleCast_Internal_Injected", 8, Shape::Capsule, false, Out::First, false),
        (P2, "CapsuleCastAll_Internal_Injected", 7, Shape::Capsule, false, Out::All, false),
        (P2, "CapsuleCastAll_Internal_Injected", 8, Shape::Capsule, false, Out::All, true),
        (P2, "CapsuleCastNonAlloc_Internal_Injected", 8, Shape::Capsule, false, Out::Buffer, false),
        (P2, "INTERNAL_CALL_Internal_CapsuleCast", 8, Shape::Capsule, false, Out::First, false),
        (P2, "INTERNAL_CALL_Internal_CapsuleCastAll", 7, Shape::Capsule, false, Out::All, false),
        (P2, "INTERNAL_CALL_Internal_CapsuleCastNonAlloc", 8, Shape::Capsule, false, Out::Buffer, false),
        (S2, "CapsuleCast_Internal_Injected", 9, Shape::Capsule, false, Out::First, true),
        (S2, "CapsuleCastArray_Internal_Injected", 9, Shape::Capsule, false, Out::Buffer, true),
        (S2, "CapsuleCastList_Internal_Injected", 9, Shape::Capsule, false, Out::List, true),
        (P2, "OverlapPoint_Internal_Injected", 2, Shape::Point, true, Out::First, false),
        (P2, "OverlapPointAll_Internal_Injected", 2, Shape::Point, true, Out::All, false),
        (P2, "OverlapPointAll_Internal_Injected", 3, Shape::Point, true, Out::All, true),
        (P2, "OverlapPointNonAlloc_Internal_Injected", 3, Shape::Point, true, Out::Buffer, false),
        (P2, "INTERNAL_CALL_Internal_OverlapPoint", 2, Shape::Point, true, Out::First, false),
        (P2, "INTERNAL_CALL_Internal_OverlapPointAll", 2, Shape::Point, true, Out::All, false),
        (P2, "INTERNAL_CALL_Internal_OverlapPointNonAlloc", 3, Shape::Point, true, Out::Buffer, false),
        (S2, "OverlapPoint_Internal_Injected", 3, Shape::Point, true, Out::First, true),
        (S2, "OverlapPointArray_Internal_Injected", 4, Shape::Point, true, Out::Buffer, true),
        (S2, "OverlapPointList_Internal_Injected", 4, Shape::Point, true, Out::List, true),
        (P2, "OverlapCircle_Internal_Injected", 3, Shape::Circle, true, Out::First, false),
        (P2, "OverlapCircleAll_Internal_Injected", 4, Shape::Circle, true, Out::All, true),
        (P2, "OverlapCircleNonAlloc_Internal_Injected", 4, Shape::Circle, true, Out::Buffer, false),
        (P2, "INTERNAL_CALL_Internal_OverlapCircle", 3, Shape::Circle, true, Out::First, false),
        (P2, "INTERNAL_CALL_Internal_OverlapCircleAll", 3, Shape::Circle, true, Out::All, false),
        (P2, "INTERNAL_CALL_Internal_OverlapCircleNonAlloc", 4, Shape::Circle, true, Out::Buffer, false),
        (S2, "OverlapCircle_Internal_Injected", 4, Shape::Circle, true, Out::First, true),
        (S2, "OverlapCircleArray_Internal_Injected", 5, Shape::Circle, true, Out::Buffer, true),
        (S2, "OverlapCircleList_Internal_Injected", 5, Shape::Circle, true, Out::List, true),
        (P2, "OverlapBox_Internal_Injected", 4, Shape::Box, true, Out::First, false),
        (P2, "OverlapBoxAll_Internal_Injected", 4, Shape::Box, true, Out::All, false),
        (P2, "OverlapBoxAll_Internal_Injected", 5, Shape::Box, true, Out::All, true),
        (P2, "OverlapBoxNonAlloc_Internal_Injected", 5, Shape::Box, true, Out::Buffer, false),
        (P2, "INTERNAL_CALL_Internal_OverlapBox", 4, Shape::Box, true, Out::First, false),
        (P2, "INTERNAL_CALL_Internal_OverlapBoxAll", 4, Shape::Box, true, Out::All, false),
        (P2, "INTERNAL_CALL_Internal_OverlapBoxNonAlloc", 5, Shape::Box, true, Out::Buffer, false),
        (S2, "OverlapBox_Internal_Injected", 5, Shape::Box, true, Out::First, true),
        (S2, "OverlapBoxArray_Internal_Injected", 6, Shape::Box, true, Out::Buffer, true),
        (S2, "OverlapBoxList_Internal_Injected", 6, Shape::Box, true, Out::List, true),
        (P2, "OverlapCapsule_Internal_Injected", 5, Shape::Capsule, true, Out::First, false),
        (P2, "OverlapCapsuleAll_Internal_Injected", 5, Shape::Capsule, true, Out::All, false),
        (P2, "OverlapCapsuleAll_Internal_Injected", 6, Shape::Capsule, true, Out::All, true),
        (P2, "OverlapCapsuleNonAlloc_Internal_Injected", 6, Shape::Capsule, true, Out::Buffer, false),
        (P2, "INTERNAL_CALL_Internal_OverlapCapsule", 5, Shape::Capsule, true, Out::First, false),
        (P2, "INTERNAL_CALL_Internal_OverlapCapsuleAll", 5, Shape::Capsule, true, Out::All, false),
        (P2, "INTERNAL_CALL_Internal_OverlapCapsuleNonAlloc", 6, Shape::Capsule, true, Out::Buffer, false),
        (S2, "OverlapCapsule_Internal_Injected", 6, Shape::Capsule, true, Out::First, true),
        (S2, "OverlapCapsuleArray_Internal_Injected", 7, Shape::Capsule, true, Out::Buffer, true),
        (S2, "OverlapCapsuleList_Internal_Injected", 7, Shape::Capsule, true, Out::List, true),
        (P2, "INTERNAL_CALL_Internal_OverlapArea", 3, Shape::Area, true, Out::First, false),
        (P2, "INTERNAL_CALL_Internal_OverlapAreaAll", 3, Shape::Area, true, Out::All, false),
        (P2, "INTERNAL_CALL_Internal_OverlapAreaNonAlloc", 4, Shape::Area, true, Out::Buffer, false),
        (P2, "OverlapCollider_Injected", 3, Shape::Collider, true, Out::Buffer, false),
        (P2, "INTERNAL_CALL_OverlapCollider", 3, Shape::Collider, true, Out::Buffer, false),
        (S2, "OverlapColliderArray_Internal_Injected", 3, Shape::Collider, true, Out::Buffer, false),
        (S2, "OverlapColliderList_Internal_Injected", 3, Shape::Collider, true, Out::List, false),
        (P2, "GetRayIntersection_Internal_Injected", 5, Shape::RayIntersection, false, Out::First, false),
        (P2, "GetRayIntersectionAll_Internal_Injected", 4, Shape::RayIntersection, false, Out::All, false),
        (P2, "GetRayIntersectionAll_Internal_Injected", 5, Shape::RayIntersection, false, Out::All, true),
        (P2, "GetRayIntersectionNonAlloc_Internal_Injected", 5, Shape::RayIntersection, false, Out::Buffer, false),
        (S2, "GetRayIntersection_Internal_Injected", 6, Shape::RayIntersection, false, Out::First, true),
        (S2, "GetRayIntersectionArray_Internal_Injected", 6, Shape::RayIntersection, false, Out::Buffer, true),
        (S2, "GetRayIntersectionList_Internal_Injected", 6, Shape::RayIntersection, false, Out::List, true),
        // 2018.3 forms.
        (S2, "RaycastNonAlloc_Internal_Injected", 6, Shape::Ray, false, Out::Buffer, true),
        (S2, "LinecastNonAlloc_Internal_Injected", 5, Shape::Line, false, Out::Buffer, true),
        (S2, "CircleCastNonAlloc_Internal_Injected", 7, Shape::Circle, false, Out::Buffer, true),
        (S2, "BoxCastNonAlloc_Internal_Injected", 8, Shape::Box, false, Out::Buffer, true),
        (S2, "CapsuleCastNonAlloc_Internal_Injected", 9, Shape::Capsule, false, Out::Buffer, true),
        (S2, "OverlapPointNonAlloc_Internal_Injected", 4, Shape::Point, true, Out::Buffer, true),
        (S2, "OverlapCircleNonAlloc_Internal_Injected", 5, Shape::Circle, true, Out::Buffer, true),
        (S2, "OverlapBoxNonAlloc_Internal_Injected", 6, Shape::Box, true, Out::Buffer, true),
        (S2, "OverlapCapsuleNonAlloc_Internal_Injected", 7, Shape::Capsule, true, Out::Buffer, true),
        (S2, "GetRayIntersectionNonAlloc_Internal_Injected", 6, Shape::RayIntersection, false, Out::Buffer, true),
        (S2, "OverlapCollider_Internal_Injected", 3, Shape::Collider, true, Out::Buffer, false),
        // 6000.5 forms returning native memory.
        (S2, "RaycastNativeArray_Internal", 6, Shape::Ray, false, Out::Native, true),
        (S2, "LinecastNativeArray_Internal", 5, Shape::Line, false, Out::Native, true),
        (S2, "CircleCastNativeArray_Internal", 7, Shape::Circle, false, Out::Native, true),
        (S2, "BoxCastNativeArray_Internal", 8, Shape::Box, false, Out::Native, true),
        (S2, "CapsuleCastNativeArray_Internal", 9, Shape::Capsule, false, Out::Native, true),
        (S2, "GetRayIntersectionNativeArray_Internal", 6, Shape::RayIntersection, false, Out::Native, true),
        (S2, "OverlapPointPhysicsBuffer_Internal", 4, Shape::Point, true, Out::Native, true),
        (S2, "OverlapCirclePhysicsBuffer_Internal", 5, Shape::Circle, true, Out::Native, true),
        (S2, "OverlapBoxPhysicsBuffer_Internal", 6, Shape::Box, true, Out::Native, true),
        (S2, "OverlapCapsulePhysicsBuffer_Internal", 7, Shape::Capsule, true, Out::Native, true),
        (S2, "OverlapColliderPhysicsBuffer_Internal", 3, Shape::Collider, true, Out::Native, false),
    ];
    for &(owner, name, arity, shape, overlap_form, out, scene) in table {
        on(vm, e, owner, &[name], arity, true, move |e, vm, a| {
            let a = &a[usize::from(scene)..];
            OVERLAP.with(|o| o.set(overlap_form));
            let r = run_query(e, vm, shape, out, a);
            OVERLAP.with(|o| o.set(false));
            r
        });
    }
    // 2017 3D-ray forms take a Ray struct: (ray, distance, mask, out hit) and
    // (ray, results, distance, mask).
    let ray3 = crate::native::bind::physics::ray;
    on(vm, e, P2, &["INTERNAL_CALL_Internal_GetRayIntersection"], 4, true, move |e, vm, a| {
        let (o, d) = ray3(e, vm, &a[0])?;
        let hits = ray_intersection(e, &colliders(e)?, o, d, f32_arg(&a[1])?, a[2].as_i32()?)?;
        hits_out(e, vm, Out::First, hits, Some(&a[3]))
    });
    on(vm, e, P2, &["INTERNAL_CALL_GetRayIntersectionAll"], 3, true, move |e, vm, a| {
        let (o, d) = ray3(e, vm, &a[0])?;
        let hits = ray_intersection(e, &colliders(e)?, o, d, f32_arg(&a[1])?, a[2].as_i32()?)?;
        hits_out(e, vm, Out::All, hits, None)
    });
    on(vm, e, P2, &["INTERNAL_CALL_GetRayIntersectionNonAlloc"], 4, true, move |e, vm, a| {
        let (o, d) = ray3(e, vm, &a[0])?;
        let hits = ray_intersection(e, &colliders(e)?, o, d, f32_arg(&a[2])?, a[3].as_i32()?)?;
        hits_out(e, vm, Out::Buffer, hits, Some(&a[1]))
    });

    // ---- Distances and closest points ----
    on(vm, e, P2, &["Distance_Internal_Injected"], 3, true, |e, vm, a| {
        let (ia, ib) = { let w = e.world()?; (w.try_id(&a[0]), w.try_id(&a[1])) };
        let cols = colliders(e)?;
        let pair = ia.zip(ib).and_then(|(x, y)| Some((collider_shape(&cols, x)?, collider_shape(&cols, y)?)));
        let v = match pair.and_then(|(x, y)| prims_separation(&x.prims, &y.prims)) {
            Some((d, pa, pb, n)) => fill(e, vm, "UnityEngine.ColliderDistance2D", vec![
                ("m_PointA", Field::Vec2(pa)), ("m_PointB", Field::Vec2(pb)), ("m_Normal", Field::Vec2(n)),
                ("m_Distance", Field::F32(d)), ("m_IsValid", Field::Bool(true)),
            ])?,
            None => fill(e, vm, "UnityEngine.ColliderDistance2D", vec![("m_IsValid", Field::Bool(false))])?,
        };
        write_out(vm, &a[2], v)?;
        Ok(None)
    });
    let closest = |e: &Engine, vm: &mut Runtime, p: &Value, ids: Vec<i32>, out: &Value| -> R<Option<Value>> {
        let p = e.layouts.vec2(vm, p)?;
        let cols = colliders(e)?;
        let mut best: Option<(f32, Vec2)> = None;
        for c in cols.iter().filter(|c| ids.contains(&c.id)) {
            for q in &c.prims {
                let (d, point) = if distance(p, q) <= 0.0 { (0.0, p) } else { let x = closest_point(p, q); (p.distance(x), x) };
                if best.is_none_or(|b| d < b.0) {
                    best = Some((d, point));
                }
            }
        }
        e.layouts.put_vec2(vm, out, best.map_or(p, |b| b.1))?;
        Ok(None)
    };
    on(vm, e, P2, &["ClosestPoint_Collider_Injected"], 3, true, move |e, vm, a| {
        let id = e.world()?.id(&a[1])?;
        closest(e, vm, &a[0], vec![id], &a[2])
    });
    on(vm, e, P2, &["ClosestPoint_Rigidbody_Injected"], 3, true, move |e, vm, a| {
        let id = e.world()?.id(&a[1])?;
        let ids = body_colliders(e, id)?;
        closest(e, vm, &a[0], ids, &a[2])
    });

    // ---- Touching and contacts ----
    let touch = |e: &Engine, x: i32, y: Option<i32>, f: Option<&Filter>, mask: Option<i32>| -> R<bool> {
        let cols = colliders(e)?;
        let Some(cx) = collider_shape(&cols, x) else { return Ok(false) };
        for cy in cols.iter().filter(|c| y.is_none_or(|y| c.id == y)) {
            if f.is_some_and(|f| !f.accepts(cy)) || mask.is_some_and(|m| m & (1 << cy.layer) == 0) {
                continue;
            }
            if touching(cx, cy) && !ignored(e, cx.id, cy.id)? {
                return Ok(true);
            }
        }
        Ok(false)
    };
    on(vm, e, P2, &["IsTouching"], 2, true, move |e, _, a| {
        let (x, y) = { let w = e.world()?; (w.id(&a[0])?, w.id(&a[1])?) };
        Ok(boolean(touch(e, x, Some(y), None, None)?))
    });
    on(vm, e, P2, &["IsTouching_TwoCollidersWithFilter_Injected"], 3, true, move |e, vm, a| {
        let (x, y) = { let w = e.world()?; (w.id(&a[0])?, w.id(&a[1])?) };
        let f = filter(e, vm, &a[2])?;
        Ok(boolean(touch(e, x, Some(y), Some(&f), None)?))
    });
    on(vm, e, P2, &["IsTouching_SingleColliderWithFilter_Injected"], 2, true, move |e, vm, a| {
        let x = e.world()?.id(&a[0])?;
        let f = filter(e, vm, &a[1])?;
        Ok(boolean(touch(e, x, None, Some(&f), None)?))
    });
    on(vm, e, P2, &["IsTouchingLayers"], 2, true, move |e, _, a| {
        let x = e.world()?.id(&a[0])?;
        Ok(boolean(touch(e, x, None, None, Some(a[1].as_i32()?))?))
    });
    // Contact queries: (owner, filter, results) for colliders and bodies;
    // `Collider` variants pair two colliders.
    for (names, body, colliders_only, list_out) in [
        (&["GetColliderContacts_Injected", "GetColliderContactsArray_Injected", "INTERNAL_CALL_GetColliderContacts"][..], false, false, false),
        (&["GetColliderContactsList_Injected"], false, false, true),
        (&["GetColliderContactsCollidersOnly_Injected", "GetColliderContactsCollidersOnlyArray_Injected", "INTERNAL_CALL_GetColliderContactsCollidersOnly"], false, true, false),
        (&["GetColliderContactsCollidersOnlyList_Injected"], false, true, true),
        (&["GetRigidbodyContacts_Injected", "GetRigidbodyContactsArray_Injected", "INTERNAL_CALL_GetRigidbodyContacts"], true, false, false),
        (&["GetRigidbodyContactsList_Injected"], true, false, true),
        (&["GetRigidbodyContactsCollidersOnly_Injected", "GetRigidbodyContactsCollidersOnlyArray_Injected", "INTERNAL_CALL_GetRigidbodyContactsCollidersOnly"], true, true, false),
        (&["GetRigidbodyContactsCollidersOnlyList_Injected"], true, true, true),
    ] {
        on(vm, e, P2, names, 3, true, move |e, vm, a| {
            let id = e.world()?.id(&a[0])?;
            let mine = if body { body_colliders(e, id)? } else { vec![id] };
            let f = filter(e, vm, &a[1])?;
            let values = contacts(e, vm, &mine, Some(&f), colliders_only)?;
            if list_out { list(vm, &a[2], values) } else { fill_buffer(vm, &crate::native::math::deref(vm, &a[2])?, values) }
        });
    }
    for (names, list_out) in [(&["GetColliderColliderContacts_Injected", "GetColliderColliderContactsArray_Injected", "INTERNAL_CALL_GetColliderColliderContacts"][..], false), (&["GetColliderColliderContactsList_Injected"], true)] {
        on(vm, e, P2, names, 4, true, move |e, vm, a| {
            let (x, y) = { let w = e.world()?; (w.id(&a[0])?, w.id(&a[1])?) };
            let f = filter(e, vm, &a[2])?;
            let cols = colliders(e)?;
            let mut values = Vec::new();
            if let (Some(cx), Some(cy)) = (collider_shape(&cols, x), collider_shape(&cols, y))
                && f.accepts(cy)
                && touching(cx, cy)
                && !ignored(e, x, y)?
                && let Some(c) = contact(e, vm, cx, cy)?
            {
                values.push(c);
            }
            if list_out { list(vm, &a[3], values) } else { fill_buffer(vm, &crate::native::math::deref(vm, &a[3])?, values) }
        });
    }

    for (name, body, colliders_only) in [
        ("GetColliderContactsPhysicsBuffer", false, false),
        ("GetColliderContactsCollidersOnlyPhysicsBuffer", false, true),
        ("GetRigidbodyContactsPhysicsBuffer", true, false),
        ("GetRigidbodyContactsCollidersOnlyPhysicsBuffer", true, true),
    ] {
        on(vm, e, P2, &[name], 3, true, move |e, vm, a| {
            let id = e.world()?.id(&a[0])?;
            let mine = if body { body_colliders(e, id)? } else { vec![id] };
            let f = filter(e, vm, &a[1])?;
            let values = contacts(e, vm, &mine, Some(&f), colliders_only)?;
            if !colliders_only {
                return buffer(e, vm, &a[2], CONTACT, values);
            }
            let ids = { let w = e.world()?; values.iter().map(|v| w.id(v)).collect::<R<Vec<_>>>()? };
            collider_buffer(e, vm, &a[2], &ids)
        });
    }
    on(vm, e, P2, &["GetColliderColliderContactsPhysicsBuffer"], 4, true, |e, vm, a| {
        let (x, y) = { let w = e.world()?; (w.id(&a[0])?, w.id(&a[1])?) };
        let f = filter(e, vm, &a[2])?;
        let cols = colliders(e)?;
        let mut values = Vec::new();
        if let (Some(cx), Some(cy)) = (collider_shape(&cols, x), collider_shape(&cols, y))
            && f.accepts(cy)
            && touching(cx, cy)
            && !ignored(e, x, y)?
        {
            values.extend(contact(e, vm, cx, cy)?);
        }
        buffer(e, vm, &a[3], CONTACT, values)
    });

    // ---- Collision pairs and layers ----
    on(vm, e, P2, &["IgnoreCollision"], 3, true, |e, _, a| {
        let (x, y) = { let w = e.world()?; (w.id(&a[0])?, w.id(&a[1])?) };
        let key = (x.min(y), x.max(y));
        let mut s = state()?;
        if bool_arg(&a[2])? { s.ignored.insert(key); } else { s.ignored.remove(&key); }
        Ok(None)
    });
    on(vm, e, P2, &["GetIgnoreCollision"], 2, true, |e, _, a| {
        let (x, y) = { let w = e.world()?; (w.id(&a[0])?, w.id(&a[1])?) };
        Ok(boolean(ignored(e, x, y)?))
    });
    on(vm, e, P2, &["GetLayerCollisionMask_Internal"], 1, true, |e, _, a| {
        let (f, _) = auto::static_fields(e, P2)?;
        Ok(Some(Value::I32(layer_filter(&f, a[0].as_i32()?.clamp(0, 31) as u32) as i32)))
    });
    on(vm, e, P2, &["GetIgnoreLayerCollision_Internal"], 2, true, |e, _, a| {
        let (f, _) = auto::static_fields(e, P2)?;
        let mask = layer_filter(&f, a[0].as_i32()?.clamp(0, 31) as u32);
        Ok(boolean(mask & (1 << a[1].as_i32()?.clamp(0, 31)) == 0))
    });
    let set_mask = |e: &Engine, layer: u32, mask: u32| -> R<()> {
        let (f, _) = auto::static_fields(e, P2)?;
        let mut matrix: Vec<managed::Value> = (0..32).map(|l| managed::Value::Int(i64::from(layer_filter(&f, l)))).collect();
        matrix[layer as usize] = managed::Value::Int(i64::from(mask));
        // The matrix is symmetric.
        for other in 0..32u32 {
            let bit = mask & (1 << other) != 0;
            if let managed::Value::Int(m) = &mut matrix[other as usize] {
                let mut v = *m as u32;
                if bit { v |= 1 << layer } else { v &= !(1 << layer) }
                *m = i64::from(v);
            }
        }
        auto::store(e, P2, None, "m_LayerCollisionMatrix", managed::Value::Array(matrix))
    };
    on(vm, e, P2, &["SetLayerCollisionMask_Internal"], 2, true, move |e, _, a| {
        set_mask(e, a[0].as_i32()?.clamp(0, 31) as u32, a[1].as_i32()? as u32)?;
        Ok(None)
    });
    on(vm, e, P2, &["IgnoreLayerCollision_Internal"], 3, true, move |e, _, a| {
        let (l1, l2) = (a[0].as_i32()?.clamp(0, 31) as u32, a[1].as_i32()?.clamp(0, 31) as u32);
        let (f, _) = auto::static_fields(e, P2)?;
        let mut mask = layer_filter(&f, l1);
        if bool_arg(&a[2])? { mask &= !(1 << l2) } else { mask |= 1 << l2 }
        set_mask(e, l1, mask)?;
        Ok(None)
    });

    // ---- Simulation ----
    on(vm, e, P2, &["Simulate"], 1, true, |e, vm, a| {
        simulate(e, vm, f32_arg(&a[0])?)?;
        Ok(boolean(true))
    });
    on(vm, e, P2, &["Simulate_Internal_Injected"], 2, true, |e, vm, a| {
        simulate(e, vm, f32_arg(&a[1])?)?;
        Ok(boolean(true))
    });
    // Queries read collider transforms directly and simulation syncs on
    // each step, so there is no pending transform state to flush.
    on(vm, e, P2, &["SyncTransforms"], 0, true, |_, _, _| Ok(None));
    // The 2019 module implements defaultPhysicsScene with initobj
    // PhysicsScene2D. Ordinary additive scenes share that world. The
    // managed extension validates the Scene first and checks IsValid on
    // the returned physics scene. No independent local worlds here.
    on(vm, e, "UnityEngine.PhysicsSceneExtensions2D", &["GetPhysicsScene_Internal_Injected"], 2, true, |e, vm, a| {
        let handle = member(vm, &a[0], "m_Handle")?;
        let handle = crate::native::bind::entity_ids::decode(vm, &handle)?;
        if e.world()?.scene(handle).is_none() {
            return Err(host("PhysicsScene2D lookup requires a live scene"));
        }
        let scene = crate::native::bind::physics::named(e, vm, S2, &[("m_Handle", Value::I32(0))])?;
        write_out(vm, &a[1], scene)?;
        Ok(None)
    });
    on(vm, e, S2, &["IsValid_Internal_Injected"], 1, true, |_, vm, a| {
        Ok(boolean(member(vm, &a[0], "m_Handle")?.as_i32()? == 0))
    });
    on(vm, e, S2, &["IsEmpty_Internal_Injected"], 1, true, |e, _, _| {
        let w = e.world()?;
        for &id in &w.physics_2d {
            let o = w.obj(id)?;
            let Kind::Component(c) = &o.kind else { continue };
            if o.class == CLASS_RIGIDBODY_2D
                && w.active_in_hierarchy(c.go)
                && w.go(c.go)?.scene != crate::native::loader::ASSET_SCENE
                && c.fields.bool("m_Simulated").unwrap_or(true)
            {
                return Ok(boolean(false));
            }
        }
        drop(w);
        Ok(boolean(colliders(e)?.is_empty()))
    });
    install_components(vm, e);
    release2023::install(vm, e);
    composited::install(vm, e);
}

/// Sweep every primitive of `mine` along `dir`, skipping `mine` (and, with
/// `siblings`, every collider on the same body); hits nearest first.
fn self_cast(cols: &[Collider2], mine: &[i32], f: &Filter, dir: Vec2, max: f32, siblings: bool) -> Vec<Hit2> {
    let bodies: Vec<Option<i32>> = cols.iter().filter(|c| mine.contains(&c.id)).map(|c| c.body).collect();
    let others: Vec<Collider2> = cols
        .iter()
        .filter(|c| !mine.contains(&c.id) && !(siblings && c.body.is_some() && bodies.contains(&c.body)))
        .map(|c| Collider2 { id: c.id, body: c.body, layer: c.layer, trigger: c.trigger, z: c.z, prims: c.prims.clone() })
        .collect();
    let mut best: Vec<Hit2> = Vec::new();
    for c in cols.iter().filter(|c| mine.contains(&c.id)) {
        for p in &c.prims {
            for h in sweep(&others, f, p, dir, max) {
                match best.iter_mut().find(|b| b.collider == h.collider) {
                    Some(b) if h.distance < b.distance => *b = h,
                    Some(_) => {}
                    None => best.push(h),
                }
            }
        }
    }
    best.sort_by(|a, b| a.distance.total_cmp(&b.distance));
    best
}

fn overlap_of(cols: &[Collider2], mine: &[i32], f: &Filter) -> Vec<i32> {
    let mut ids: Vec<i32> = Vec::new();
    for c in cols.iter().filter(|c| mine.contains(&c.id)) {
        for p in &c.prims {
            for id in overlap(cols, f, p, None) {
                if !mine.contains(&id) && !ids.contains(&id) {
                    ids.push(id);
                }
            }
        }
    }
    ids
}

fn default_filter(e: &Engine) -> R<Filter> {
    Ok(Filter { triggers: flag2d(e, "m_QueriesHitTriggers", true)?, mask: None, depth: None })
}

/// The body's position and rotation (radians).
fn body_pose(e: &Engine, id: i32) -> R<(Vec2, f32)> {
    let state = with_body(e, id, |s, h| Ok(h.map(|h| s.world.state(h).map(|st| (st.pose.translation.truncate(), angle_of(st.pose.rotation)))).transpose().map_err(anyhow_err)?))?;
    Ok(match state {
        Some(p) => p,
        None => {
            let w = e.world()?;
            let tr = w.transform_of(w.owner(id)?)?;
            (w.world_position(tr)?.truncate(), angle_of(w.world_rotation(tr)?))
        }
    })
}

fn rotate(v: Vec2, angle: f32) -> Vec2 {
    let (s, c) = angle.sin_cos();
    Vec2::new(v.x * c - v.y * s, v.x * s + v.y * c)
}

fn local_point(p: Vec2, at: Vec2, angle: f32) -> Vec2 {
    rotate(p - at, -angle)
}
fn world_point(p: Vec2, at: Vec2, angle: f32) -> Vec2 {
    at + rotate(p, angle)
}
fn local_vector(v: Vec2, _: Vec2, angle: f32) -> Vec2 {
    rotate(v, -angle)
}
fn world_vector(v: Vec2, _: Vec2, angle: f32) -> Vec2 {
    rotate(v, angle)
}

fn point_velocity(e: &Engine, id: i32, point: Vec2, relative: bool) -> R<Vec2> {
    with_body(e, id, |s, h| {
        let Some(h) = h else { return Ok(Vec2::ZERO) };
        let sample = if relative {
            let pose = s.world.state(h).map_err(anyhow_err)?.pose;
            world_point(point, pose.translation.truncate(), angle_of(pose.rotation))
        } else {
            point
        };
        s.world.point_velocity(h, sample.extend(0.0)).map(Vec3::truncate).map_err(anyhow_err)
    })
}

fn collider_values(e: &Engine, ids: &[i32]) -> R<Vec<Value>> {
    let w = e.world()?;
    ids.iter().map(|&id| w.wrapper(id)).collect()
}

fn vec2_values(e: &Engine, vm: &mut Runtime, points: &[Vec2]) -> R<Vec<Value>> {
    points.iter().map(|p| e.layouts.new_vec2(vm, *p)).collect()
}

fn path(e: &Engine, id: i32, field: &str, index: i32) -> R<Vec<Vec2>> {
    super::super::props::with_fields(e, id, |f, _| match super::super::props::field(f, field) {
        Some(managed::Value::Array(paths)) => usize::try_from(index).ok().and_then(|i| paths.get(i)).map(|p| points(Some(p))).unwrap_or_default(),
        _ => Vec::new(),
    })
}

fn path_count(e: &Engine, id: i32, field: &str) -> R<Vec<usize>> {
    super::super::props::with_fields(e, id, |f, _| match super::super::props::field(f, field) {
        Some(managed::Value::Array(paths)) => paths.iter().map(|p| points(Some(p)).len()).collect(),
        _ => Vec::new(),
    })
}

fn install_components(vm: &mut Runtime, e: &Shared) {
    const C2: &str = "UnityEngine.Collider2D";
    fn me(e: &Engine, a: &[Value]) -> R<i32> { e.world()?.id(&a[0]) }
    // ---- Collider2D casts and raycasts ----
    on(vm, e, C2, &["INTERNAL_CALL_Cast"], 5, true, |e, vm, a| {
        let id = me(e, a)?;
        let dir = e.layouts.vec2(vm, &a[1])?;
        let max = f32_arg(&a[3])?;
        let cols = colliders(e)?;
        let mut filter = default_filter(e)?;
        if let Some(c) = cols.iter().find(|c| c.id == id) {
            filter.mask = Some(layer_filter(&auto::static_fields(e, P2)?.0, c.layer));
        }
        let hits = self_cast(&cols, &[id], &filter, dir, max, bool_arg(&a[4])?);
        hits_out(e, vm, Out::Buffer, hits, Some(&a[2]))
    });
    on(vm, e, C2, &["INTERNAL_CALL_Raycast"], 7, true, |e, vm, a| {
        let id = me(e, a)?;
        let origin = {let w=e.world()?;w.world_position(w.transform_of(w.owner(id)?)?)?.truncate()};
        let cols: Vec<_> = colliders(e)?.into_iter().filter(|c|c.id != id).collect();
        let mut f = default_filter(e)?;
        f.mask = Some(a[4].as_i32()? as u32);
        let (a0, a1) = (f32_arg(&a[5])?, f32_arg(&a[6])?);
        f.depth = Some((a0.min(a1),a0.max(a1),false));
        let hits = cast(&cols, &f, origin, e.layouts.vec2(vm, &a[1])?, f32_arg(&a[3])?, 0.);
        hits_out(e, vm, Out::Buffer, hits, Some(&a[2]))
    });
    for (name, out) in [("Cast_Internal_Injected", Out::Buffer), ("CastArray_Internal_Injected", Out::Buffer), ("CastList_Internal_Injected", Out::List)] {
        on(vm, e, C2, &[name], 5, false, move |e, vm, a| {
            let id = me(e, a)?;
            let (dir, max, f, siblings) = (e.layouts.vec2(vm, &a[1])?, f32_arg(&a[2])?, filter(e, vm, &a[3])?, bool_arg(&a[4])?);
            let hits = self_cast(&colliders(e)?, &[id], &f, dir, max, siblings);
            hits_out(e, vm, out, hits, Some(&a[5]))
        });
    }
    on(vm, e, C2, &["INTERNAL_CALL_Internal_Cast"], 6, true, |e, vm, a| {
        let id = me(e, a)?;
        let (dir, f, max, siblings) = (e.layouts.vec2(vm, &a[1])?, filter(e, vm, &a[2])?, f32_arg(&a[3])?, bool_arg(&a[4])?);
        let hits = self_cast(&colliders(e)?, &[id], &f, dir, max, siblings);
        hits_out(e, vm, Out::Buffer, hits, Some(&a[5]))
    });
    // Raycast from the collider's position, ignoring the collider itself.
    let collider_ray = |e: &Engine, vm: &mut Runtime, id: i32, dir: &Value, max: &Value, f: &Value| -> R<Vec<Hit2>> {
        let origin = { let w = e.world()?; let tr = w.transform_of(w.owner(id)?)?; w.world_position(tr)?.truncate() };
        let (dir, max, f) = (e.layouts.vec2(vm, dir)?, f32_arg(max)?, filter(e, vm, f)?);
        let cols: Vec<Collider2> = colliders(e)?.into_iter().filter(|c| c.id != id).collect();
        Ok(cast(&cols, &f, origin, dir, max, 0.0))
    };
    for (name, out) in [("Raycast_Internal_Injected", Out::Buffer), ("RaycastArray_Internal_Injected", Out::Buffer), ("RaycastList_Internal_Injected", Out::List), ("RaycastNativeArray_Internal", Out::Native)] {
        on(vm, e, C2, &[name], 4, false, move |e, vm, a| {
            let id = me(e, a)?;
            let hits = collider_ray(e, vm, id, &a[1], &a[2], &a[3])?;
            hits_out(e, vm, out, hits, Some(&a[4]))
        });
    }
    on(vm, e, C2, &["INTERNAL_CALL_Internal_Raycast"], 5, true, move |e, vm, a| {
        let id = me(e, a)?;
        let hits = collider_ray(e, vm, id, &a[1], &a[2], &a[3])?;
        hits_out(e, vm, Out::Buffer, hits, Some(&a[4]))
    });
    // ---- Touching, overlap and bounds ----
    let touch_any = |e: &Engine, mine: &[i32], other: Option<i32>, f: Option<&Filter>, mask: Option<i32>| -> R<bool> {
        let cols = colliders(e)?;
        for x in cols.iter().filter(|c| mine.contains(&c.id)) {
            for y in cols.iter().filter(|y| !mine.contains(&y.id) && other.is_none_or(|o| y.id == o)) {
                if f.is_some_and(|f| !f.accepts(y)) || mask.is_some_and(|m| m & (1 << y.layer) == 0) {
                    continue;
                }
                if touching(x, y) && !ignored(e, x.id, y.id)? {
                    return Ok(true);
                }
            }
        }
        Ok(false)
    };
    for (owner, body) in [(C2, false), (RB, true)] {
        let mine = move |e: &Engine, a: &[Value]| -> R<Vec<i32>> {
            let id = me(e, a)?;
            if body { body_colliders(e, id) } else { Ok(vec![id]) }
        };
        on(vm, e, owner, &["IsTouching"], 1, false, move |e, _, a| {
            let other = e.world()?.id(&a[1])?;
            Ok(boolean(touch_any(e, &mine(e, a)?, Some(other), None, None)?))
        });
        on(vm, e, owner, &["IsTouchingLayers"], 1, false, move |e, _, a| Ok(boolean(touch_any(e, &mine(e, a)?, None, None, Some(a[1].as_i32()?))?)));
        on(vm, e, owner, &["IsTouching_AnyColliderWithFilter_Injected", "IsTouching_AnyColliderWithFilter_Internal_Injected"], 1, false, move |e, vm, a| {
            let f = filter(e, vm, &a[1])?;
            Ok(boolean(touch_any(e, &mine(e, a)?, None, Some(&f), None)?))
        });
        on(vm, e, owner, &["IsTouching_OtherColliderWithFilter_Injected", "IsTouching_OtherColliderWithFilter_Internal_Injected"], 2, false, move |e, vm, a| {
            let other = e.world()?.id(&a[1])?;
            let f = filter(e, vm, &a[2])?;
            Ok(boolean(touch_any(e, &mine(e, a)?, Some(other), Some(&f), None)?))
        });
        on(vm, e, owner, &["OverlapPoint_Injected"], 1, false, move |e, vm, a| {
            let ids = mine(e, a)?;
            let p = e.layouts.vec2(vm, &a[1])?;
            let cols = colliders(e)?;
            Ok(boolean(cols.iter().filter(|c| ids.contains(&c.id)).any(|c| c.prims.iter().any(|q| distance(p, q) <= 0.0))))
        });
    }
    on(vm, e, C2, &["get_bounds_Injected"], 1, false, |e, vm, a| {
        let id = me(e, a)?;
        let cols = colliders(e)?;
        let (mut lo, mut hi) = (Vec2::splat(f32::INFINITY), Vec2::splat(f32::NEG_INFINITY));
        let mut z = 0.0;
        if let Some(c) = collider_shape(&cols, id) {
            z = c.z;
            for p in &c.prims {
                let (points, r) = { let k = core(p); (k.points, k.radius) };
                for q in points {
                    lo = lo.min(q - Vec2::splat(r));
                    hi = hi.max(q + Vec2::splat(r));
                }
            }
        }
        let (centre, extent) = if lo.x > hi.x { (Vec2::ZERO, Vec2::ZERO) } else { ((lo + hi) * 0.5, (hi - lo) * 0.5) };
        let v = e.layouts.make(vm, "UnityEngine.Bounds", &[centre.x, centre.y, z, extent.x, extent.y, 0.0])?;
        crate::native::math::put(vm, &a[1], v)?;
        Ok(None)
    });
    // A hash of the collider's world-space shape (changes when it moves or
    // its geometry changes).
    on(vm, e, C2, &["GetShapeHash"], 0, false, |e, _, a| {
        use std::hash::{Hash, Hasher};
        let id = me(e, a)?;
        let cols = colliders(e)?;
        let mut h = std::collections::hash_map::DefaultHasher::new();
        if let Some(c) = collider_shape(&cols, id) {
            for p in &c.prims {
                let k = core(p);
                k.radius.to_bits().hash(&mut h);
                for q in k.points {
                    (q.x.to_bits(), q.y.to_bits()).hash(&mut h);
                }
            }
        }
        Ok(Some(Value::I32(h.finish() as u32 as i32)))
    });

    // ---- Rigidbody2D ----
    on(vm, e, RB, &["AddRelativeForce_Injected"], 2, false, |e, vm, a| {
        let id = me(e, a)?;
        let (_, angle) = body_pose(e, id)?;
        let v = rotate(e.layouts.vec2(vm, &a[1])?, angle);
        let dt = e.clock()?.fixed_delta;
        let scale = if a[2].as_i32()? == 0 { dt } else { 1.0 };
        pend(e, id, |p| p.impulse += v * scale)?;
        Ok(None)
    });
    let legacy_pose = legacy_rays::verified(vm, e)
        && !matches!(e.unity_version.as_str(), "4.3.4" | "4.3.4f1");
    for (name, legacy, f) in [
        ("GetPoint_Injected", "INTERNAL_CALL_Rigidbody2D_CUSTOM_INTERNAL_GetPoint",
            local_point as fn(Vec2, Vec2, f32) -> Vec2),
        ("GetRelativePoint_Injected", "INTERNAL_CALL_Rigidbody2D_CUSTOM_INTERNAL_GetRelativePoint",
            world_point),
        ("GetVector_Injected", "INTERNAL_CALL_Rigidbody2D_CUSTOM_INTERNAL_GetVector",
            local_vector),
        ("GetRelativeVector_Injected", "INTERNAL_CALL_Rigidbody2D_CUSTOM_INTERNAL_GetRelativeVector",
            world_vector),
    ] {
        let apply = move |e: &Engine, vm: &mut Runtime, a: &[Value]| {
            let id = me(e, a)?;
            let (at, angle) = body_pose(e, id)?;
            let v = f(e.layouts.vec2(vm, &a[1])?, at, angle);
            e.layouts.put_vec2(vm, &a[2], v)?;
            Ok(None)
        };
        on(vm, e, RB, &[name], 2, false, apply);
        if legacy_pose {
            on(vm, e, RB, &[legacy], 3, true, apply);
        }
    }
    // The body position is only a coordinate basis. Angular velocity
    // produces motion about the physics body's mass center, not that basis.
    for (name, legacy, relative) in [
        ("GetPointVelocity_Injected", "INTERNAL_CALL_Rigidbody2D_CUSTOM_INTERNAL_GetPointVelocity", false),
        ("GetRelativePointVelocity_Injected", "INTERNAL_CALL_Rigidbody2D_CUSTOM_INTERNAL_GetRelativePointVelocity", true),
    ] {
        let apply = move |e: &Engine, vm: &mut Runtime, a: &[Value]| {
            let id = me(e, a)?;
            let point = e.layouts.vec2(vm, &a[1])?;
            let velocity = point_velocity(e, id, point, relative)?;
            e.layouts.put_vec2(vm, &a[2], velocity)?;
            Ok(None)
        };
        on(vm, e, RB, &[name], 2, false, apply);
        if legacy_pose {
            on(vm, e, RB, &[legacy], 3, true, apply);
        }
    }
    for (names, out) in [(&["GetAttachedColliders", "GetAttachedCollidersArray_Internal"][..], Out::Buffer), (&["GetAttachedCollidersList_Internal"], Out::List)] {
        on(vm, e, RB, names, 1, false, move |e, vm, a| {
            let id = me(e, a)?;
            let values = collider_values(e, &body_colliders(e, id)?)?;
            if out == Out::List { list(vm, &a[1], values) } else { fill_buffer(vm, &crate::native::math::deref(vm, &a[1])?, values) }
        });
    }
    on(vm, e, RB, &["Distance_Internal_Injected"], 2, false, |e, vm, a| {
        let id = me(e, a)?;
        let other = e.world()?.id(&a[1])?;
        let cols = colliders(e)?;
        let mine: Vec<Prim> = cols.iter().filter(|c| c.body == Some(id)).flat_map(|c| c.prims.clone()).collect();
        let theirs = collider_shape(&cols, other).map(|c| c.prims.clone()).unwrap_or_default();
        let v = match prims_separation(&mine, &theirs) {
            Some((d, pa, pb, n)) => fill(e, vm, "UnityEngine.ColliderDistance2D", vec![
                ("m_PointA", Field::Vec2(pa)), ("m_PointB", Field::Vec2(pb)), ("m_Normal", Field::Vec2(n)),
                ("m_Distance", Field::F32(d)), ("m_IsValid", Field::Bool(true)),
            ])?,
            None => fill(e, vm, "UnityEngine.ColliderDistance2D", vec![("m_IsValid", Field::Bool(false))])?,
        };
        write_out(vm, &a[2], v)?;
        Ok(None)
    });
    // Body casts: every attached collider, siblings excluded.
    let body_cast = |e: &Engine, id: i32, f: &Filter, dir: Vec2, max: f32| -> R<Vec<Hit2>> {
        let mine = body_colliders(e, id)?;
        Ok(self_cast(&colliders(e)?, &mine, f, dir, max, true))
    };
    for (name, out) in [("Cast_Internal_Injected", Out::Buffer), ("CastArray_Internal_Injected", Out::Buffer), ("CastList_Internal_Injected", Out::List)] {
        on(vm, e, RB, &[name], 3, false, move |e, vm, a| {
            let id = me(e, a)?;
            let f = default_filter(e)?;
            let hits = body_cast(e, id, &f, e.layouts.vec2(vm, &a[1])?, f32_arg(&a[2])?)?;
            hits_out(e, vm, out, hits, Some(&a[3]))
        });
    }
    for (name, out) in [("CastFiltered_Internal_Injected", Out::Buffer), ("CastFilteredArray_Internal_Injected", Out::Buffer), ("CastFilteredList_Internal_Injected", Out::List)] {
        on(vm, e, RB, &[name], 4, false, move |e, vm, a| {
            let id = me(e, a)?;
            let f = filter(e, vm, &a[3])?;
            let hits = body_cast(e, id, &f, e.layouts.vec2(vm, &a[1])?, f32_arg(&a[2])?)?;
            hits_out(e, vm, out, hits, Some(&a[4]))
        });
    }
    on(vm, e, RB, &["INTERNAL_CALL_Cast"], 4, true, move |e, vm, a| {
        let id = me(e, a)?;
        let f = default_filter(e)?;
        let hits = body_cast(e, id, &f, e.layouts.vec2(vm, &a[1])?, f32_arg(&a[3])?)?;
        hits_out(e, vm, Out::Buffer, hits, Some(&a[2]))
    });
    on(vm, e, RB, &["INTERNAL_CALL_Internal_Cast"], 5, true, move |e, vm, a| {
        let id = me(e, a)?;
        let f = filter(e, vm, &a[3])?;
        let hits = body_cast(e, id, &f, e.layouts.vec2(vm, &a[1])?, f32_arg(&a[2])?)?;
        hits_out(e, vm, Out::Buffer, hits, Some(&a[4]))
    });
    for (name, out) in [("OverlapCollider_Injected", Out::Buffer), ("OverlapColliderArray_Internal_Injected", Out::Buffer), ("OverlapColliderList_Internal_Injected", Out::List)] {
        on(vm, e, RB, &[name], 2, false, move |e, vm, a| {
            let id = me(e, a)?;
            let f = filter(e, vm, &a[1])?;
            let ids = overlap_of(&colliders(e)?, &body_colliders(e, id)?, &f);
            let values = collider_values(e, &ids)?;
            if out == Out::List { list(vm, &a[2], values) } else { fill_buffer(vm, &crate::native::math::deref(vm, &a[2])?, values) }
        });
    }
    on(vm, e, RB, &["INTERNAL_CALL_OverlapCollider"], 3, true, |e, vm, a| {
        let id = me(e, a)?;
        let f = filter(e, vm, &a[1])?;
        let ids = overlap_of(&colliders(e)?, &body_colliders(e, id)?, &f);
        let values = collider_values(e, &ids)?;
        fill_buffer(vm, &a[2], values)
    });
    let set_rotation = |e: &Engine, id: i32, degrees: f32| -> R<()> {
        pend(e, id, |p| p.rotation = Some(degrees))?;
        let mut w = e.world()?;
        let tr = w.transform_of(w.owner(id)?)?;
        let q = w.world_rotation(tr)?;
        let (x, y, _) = q.to_euler(glam::EulerRot::XYZ);
        w.set_world_rotation(tr, Quat::from_euler(glam::EulerRot::XYZ, x, y, degrees.to_radians()))?;
        Ok(())
    };
    on(vm, e, RB, &["SetRotation_Angle"], 1, false, move |e, _, a| { let id = me(e, a)?; set_rotation(e, id, f32_arg(&a[1])?)?; Ok(None) });
    on(vm, e, RB, &["SetRotation_Quaternion_Injected"], 1, false, move |e, vm, a| {
        let id = me(e, a)?;
        let q = e.layouts.quat(vm, &a[1])?;
        set_rotation(e, id, angle_of(q).to_degrees())?;
        Ok(None)
    });
    on(vm, e, RB, &["MoveRotation_Quaternion_Injected"], 1, false, |e, vm, a| {
        let id = me(e, a)?;
        let q = e.layouts.quat(vm, &a[1])?;
        pend(e, id, |p| p.rotation = Some(angle_of(q).to_degrees()))?;
        Ok(None)
    });
    // Editor drag notification.
    on(vm, e, RB, &["SetDragBehaviour"], 1, false, |_, _, _| Ok(None));

    // ---- Materials and collider geometry ----
    const PM: &str = "UnityEngine.PhysicsMaterial2D";
    on(vm, e, PM, &["Create_Internal", "Internal_Create"], 2, true, |e, vm, a| {
        let name = if a[1].is_null() { String::new() } else { crate::native::text(vm, &a[1])? };
        let mut f = managed::Fields::default();
        super::super::props::set_field(&mut f, "friction", managed::Value::Float(0.4));
        super::super::props::set_field(&mut f, "bounciness", managed::Value::Float(0.0));
        super::super::material::new_asset(e, vm, a[0].as_object()?, 62, &name, f)?;
        Ok(None)
    });
    super::super::props::table(vm, e, PM, &[
        ("friction", "friction", super::super::props::P::Float(0.4)),
        ("frictionCombine", "m_FrictionCombine", super::super::props::P::Int(1)),
        ("bounceCombine", "m_BounceCombine", super::super::props::P::Int(4)),
        ("bounciness", "bounciness", super::super::props::P::Float(0.0)),
    ]);
    const EC: &str = "UnityEngine.EdgeCollider2D";
    on(vm, e, EC, &["get_points"], 0, false, |e, vm, a| {
        let id = me(e, a)?;
        let pts = super::super::props::with_fields(e, id, |f, _| points(super::super::props::field(f, "m_Points")))?;
        let values = vec2_values(e, vm, &pts)?;
        array(e, vm, "UnityEngine.Vector2", values)
    });
    // EdgeCollider2D.Reset: the default two-point edge.
    on(vm, e, EC, &["Reset"], 0, false, |e, _, a| {
        let id = me(e, a)?;
        let pts = managed::Value::Array(vec![managed::Value::Floats(vec![-0.5, 0.0]), managed::Value::Floats(vec![0.5, 0.0])]);
        super::super::props::update_fields(e, id, |f| super::super::props::set_field(f, "m_Points", pts))?;
        Ok(None)
    });
    const PC: &str = "UnityEngine.PolygonCollider2D";
    on(vm, e, PC, &["GetPath", "GetPath_Internal"], 1, false, |e, vm, a| {
        let id = me(e, a)?;
        let pts = path(e, id, "m_Points.m_Paths", a[1].as_i32()?)?;
        let values = vec2_values(e, vm, &pts)?;
        array(e, vm, "UnityEngine.Vector2", values)
    });
    on(vm, e, PC, &["get_points"], 0, false, |e, vm, a| {
        let id = me(e, a)?;
        let pts = path(e, id, "m_Points.m_Paths", 0)?;
        let values = vec2_values(e, vm, &pts)?;
        array(e, vm, "UnityEngine.Vector2", values)
    });
    on(vm, e, PC, &["set_points"], 1, false, |e, vm, a| {
        let id = me(e, a)?;
        let pts = vec2_array(e, vm, &a[1])?;
        super::super::props::update_fields(e, id, |f| super::super::props::set_field(f, "m_Points.m_Paths", managed::Value::Array(vec![pts])))?;
        Ok(None)
    });
    on(vm, e, PC, &["GetTotalPointCount"], 0, false, |e, _, a| {
        let id = me(e, a)?;
        Ok(Some(Value::I32(path_count(e, id, "m_Points.m_Paths")?.iter().sum::<usize>() as i32)))
    });
    on(vm, e, PC, &["GetPathList_Internal"], 2, false, |e, vm, a| {
        let id = me(e, a)?;
        let pts = path(e, id, "m_Points.m_Paths", a[1].as_i32()?)?;
        let values = vec2_values(e, vm, &pts)?;
        list(vm, &a[2], values)
    });
    on(vm, e, PC, &["SetPathList_Internal"], 2, false, |e, vm, a| {
        let id = me(e, a)?;
        let index = a[1].as_i32()?.max(0) as usize;
        let items = if a[2].is_null() { Vec::new() } else { vm.list_values(a[2].as_object()?)? };
        let mut pts = Vec::with_capacity(items.len());
        for v in items {
            let p = e.layouts.vec2(vm, &v)?;
            pts.push(managed::Value::Floats(vec![p.x, p.y]));
        }
        super::super::props::update_fields(e, id, |f| {
            let mut paths = match super::super::props::field(f, "m_Points.m_Paths") { Some(managed::Value::Array(p)) => p.clone(), _ => Vec::new() };
            if paths.len() <= index {
                paths.resize(index + 1, managed::Value::Array(Vec::new()));
            }
            paths[index] = managed::Value::Array(pts);
            super::super::props::set_field(f, "m_Points.m_Paths", managed::Value::Array(paths));
        })?;
        Ok(None)
    });
    const CC: &str = "UnityEngine.CompositeCollider2D";
    for (owner, field) in [(PC, "m_Points.m_Paths"), (CC, "m_CompositePaths.m_Paths")] {
        on(vm, e, owner, &["GetPathPhysicsBuffer_Internal"], 2, false, move |e, vm, a| {
            let id = me(e, a)?;
            let points = path(e, id, field, a[1].as_i32()?)?;
            let values = vec2_values(e, vm, &points)?;
            buffer(e, vm, &a[2], "UnityEngine.Vector2", values)
        });
    }
    on(vm, e, PC, &["SetPathSpan_Internal"], 2, false, |e, vm, a| {
        let id = me(e, a)?;
        let index = usize::try_from(a[1].as_i32()?).map_err(|_| host("polygon path index"))?;
        let mut points = Vec::new();
        for v in crate::native::bind::renamed6000::elements(vm, &a[2])? {
            points.push(managed::Value::Floats(e.layouts.vec2(vm, &v)?.to_array().to_vec()));
        }
        super::super::props::update_fields(e, id, |f| {
            let mut paths = match super::super::props::field(f, "m_Points.m_Paths") { Some(managed::Value::Array(p)) => p.clone(), _ => Vec::new() };
            if paths.len() <= index {
                paths.resize(index + 1, managed::Value::Array(Vec::new()));
            }
            paths[index] = managed::Value::Array(points);
            super::super::props::set_field(f, "m_Points.m_Paths", managed::Value::Array(paths));
        })?;
        Ok(None)
    });
    // Composite geometry is the serialized m_CompositePaths; regeneration
    // from child colliders is not performed.
    on(vm, e, CC, &["GenerateGeometry"], 0, false, |e, _, _| {
        e.warn("CompositeCollider2D.GenerateGeometry: composite paths are not regenerated");
        Ok(None)
    });
    on(vm, e, CC, &["GetPathPointCount_Internal","Internal_GetPathPointCount"], 1, false, |e, _, a| {
        let id = me(e, a)?;
        let counts = path_count(e, id, "m_CompositePaths.m_Paths")?;
        Ok(Some(Value::I32(usize::try_from(a[1].as_i32()?).ok().and_then(|i| counts.get(i)).copied().unwrap_or(0) as i32)))
    });
    for (names, out) in [(&["GetPath_Internal", "GetPathArray_Internal", "Internal_GetPath"][..], Out::Buffer), (&["GetPathList_Internal"], Out::List)] {
        on(vm, e, CC, names, 2, false, move |e, vm, a| {
            let id = me(e, a)?;
            let pts = path(e, id, "m_CompositePaths.m_Paths", a[1].as_i32()?)?;
            let values = vec2_values(e, vm, &pts)?;
            if out == Out::List { list(vm, &a[2], values) } else { fill_buffer(vm, &crate::native::math::deref(vm, &a[2])?, values) }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn separations_are_exact_for_boxes_circles_and_capsules() {
        let a = rotated_box(Vec2::ZERO, Vec2::new(2.0, 2.0), 0.0);
        let b = rotated_box(Vec2::new(3.0, 0.0), Vec2::new(2.0, 2.0), 0.0);
        assert!((separation(&a, &b).0 - 1.0).abs() < 1e-5);
        let c = Prim::Capsule(Vec2::new(0.0, 3.5), Vec2::new(0.0, 3.5), 0.5);
        assert!((separation(&a, &c).0 - 2.0).abs() < 1e-5);
        let rotated = rotated_box(Vec2::new(2.0, 0.0), Vec2::new(2.0, 2.0), 45.0);
        assert!(separation(&a, &rotated).0 < 0.0);
        let v = capsule(Vec2::ZERO, Vec2::new(1.0, 3.0), 0, 0.0);
        let Prim::Capsule(p, q, r) = v else { unreachable!() };
        assert!((r - 0.5).abs() < 1e-6 && (p.y + 1.0).abs() < 1e-6 && (q.y - 1.0).abs() < 1e-6);
    }

    #[test]
    fn box_sweep_stops_at_first_contact() {
        let target = Collider2 { id: 7, body: None, layer: 0, trigger: false, z: 0.0, prims: vec![rotated_box(Vec2::new(5.0, 0.0), Vec2::new(2.0, 2.0), 0.0)] };
        let f = Filter { triggers: true, mask: None, depth: None };
        let hits = sweep(std::slice::from_ref(&target), &f, &rotated_box(Vec2::ZERO, Vec2::new(1.0, 1.0), 0.0), Vec2::X, 10.0);
        assert_eq!(hits.len(), 1);
        assert!((hits[0].distance - 3.5).abs() < 1e-3, "{}", hits[0].distance);
        assert!((hits[0].normal + Vec2::X).length() < 1e-3);
        assert!(sweep(std::slice::from_ref(&target), &f, &rotated_box(Vec2::ZERO, Vec2::new(1.0, 1.0), 0.0), Vec2::Y, 10.0).is_empty());
    }
}

#[cfg(test)]
#[path = "legacy_pose_tests.rs"]
mod legacy_pose_tests;

#[cfg(test)]
#[path = "point_velocity_tests.rs"]
mod point_velocity_tests;
