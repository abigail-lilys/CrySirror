// SPDX-License-Identifier: MPL-2.0
//! Polygons, detail triangles and portals in Unity baked DNAV v16 tiles.
pub mod build;

use crate::managed::{Fields, Value};
use anyhow::{Context, Result, ensure};
use glam::Vec3;
use std::collections::{HashMap, VecDeque};

#[derive(Debug)]
struct Polygon {
    area_mask: u32,
    bounds: (Vec3, Vec3),
    outline: Vec<Vec3>,
    detail: Vec<[Vec3; 3]>,
    /// Neighbor polygon and its traversable edge segment.
    exits: Vec<(usize, Vec3, Vec3)>,
}

#[derive(Debug, Default)]
pub struct Surface {
    polygons: Vec<Polygon>,
}

pub(crate) struct SurfaceHit {
    pub point: Vec3,
    pub mask: u32,
    projected: bool,
}

impl SurfaceHit {
    pub(crate) fn priority(&self, other: &Self, query: Vec3) -> std::cmp::Ordering {
        other.projected.cmp(&self.projected).then_with(|| {
            self.point
                .distance_squared(query)
                .total_cmp(&other.point.distance_squared(query))
        })
    }
}

impl Polygon {
    fn project(&self, at: Vec3) -> Option<SurfaceHit> {
        let mut inside = false;
        let mut edge = None;
        let mut closest = f32::INFINITY;
        let mut a = *self.outline.last()?;
        for &b in &self.outline {
            if (b.z > at.z) != (a.z > at.z) && at.x < (a.x - b.x) * (at.z - b.z) / (a.z - b.z) + b.x
            {
                inside = !inside;
            }
            let delta = b - a;
            let sq = delta.x * delta.x + delta.z * delta.z;
            if sq > 0.0 {
                let t = (((at.x - a.x) * delta.x + (at.z - a.z) * delta.z) / sq).clamp(0.0, 1.0);
                let p = a + t * delta;
                let d = (p.x - at.x).powi(2) + (p.z - at.z).powi(2);
                if d < closest {
                    closest = d;
                    edge = Some(p);
                }
            }
            a = b;
        }
        let mut point = if inside { at } else { edge? };
        // The query first clamps against the coarse polygon in XZ, then
        // samples height from its detail mesh at the resulting XZ point.
        for &[a, b, c] in &self.detail {
            let cross = |u: Vec3, v: Vec3| u.x * v.z - u.z * v.x;
            let ab = b - a;
            let ac = c - a;
            let denom = cross(ab, ac);
            if denom.abs() <= f32::EPSILON {
                continue;
            }
            let u = cross(point - a, ac) / denom;
            let v = cross(ab, point - a) / denom;
            if u >= -0.0001 && v >= -0.0001 && u + v <= 1.0001 {
                point.y = a.y + u * ab.y + v * ac.y;
                return Some(SurfaceHit {
                    point,
                    mask: self.area_mask,
                    projected: inside,
                });
            }
        }
        None
    }
}

struct Border {
    poly: usize,
    side: u16,
    a: Vec3,
    b: Vec3,
}

fn u16_at(data: &[u8], i: usize) -> u16 {
    u16::from_le_bytes([data[i], data[i + 1]])
}

fn u32_at(data: &[u8], i: usize) -> u32 {
    u32::from_le_bytes(data[i..i + 4].try_into().unwrap())
}

fn vertex(data: &[u8], i: usize) -> Result<Vec3> {
    let v = Vec3::from_array([0, 4, 8].map(|n| f32::from_bits(u32_at(data, i + n))));
    ensure!(v.is_finite(), "non-finite DNAV vertex");
    Ok(v)
}

impl Surface {
    pub fn decode(fields: &Fields) -> Result<Self> {
        let mut surface = Self::default();
        let mut borders: HashMap<(i32, i32), Vec<Border>> = HashMap::new();
        for tile in fields.array("m_NavMeshTiles").context("m_NavMeshTiles")? {
            let Value::Struct(fields) = tile else {
                anyhow::bail!("invalid NavMesh tile")
            };
            let Some(Value::Bytes(b)) = fields.get("m_MeshData") else {
                anyhow::bail!("missing m_MeshData")
            };
            ensure!(
                b.len() >= 72 && &b[..4] == b"VAND" && u32_at(b, 4) == 16,
                "unsupported DNAV tile"
            );
            let coord = (u32_at(b, 8) as i32, u32_at(b, 12) as i32);
            let [pc, vc, mc, dv, dt, bv] = [20, 24, 28, 32, 36, 40].map(|i| u32_at(b, i) as u64);
            ensure!(
                mc == pc
                    && 72 + vc * 12 + pc * 32 + mc * 12 + dv * 12 + dt * 8 + bv * 16
                        == b.len() as u64,
                "invalid DNAV table sizes"
            );
            let (pc, vc, dv, dt) = (pc as usize, vc as usize, dv as usize, dt as usize);
            let polys = 72 + vc * 12;
            let meshes = polys + pc * 32;
            let extras = meshes + pc * 12;
            let tris = extras + dv * 12;
            let base = surface.polygons.len();
            for j in 0..pc {
                let o = polys + j * 32;
                let count = usize::from(b[o + 28]);
                ensure!(
                    (3..=6).contains(&count),
                    "invalid DNAV polygon vertex count"
                );
                let mut vertices = Vec::with_capacity(count);
                for k in 0..count {
                    let i = usize::from(u16_at(b, o + 2 * k));
                    ensure!(i < vc, "invalid DNAV vertex index");
                    vertices.push(vertex(b, 72 + i * 12)?);
                }
                let m = meshes + j * 12;
                let (first_v, first_t) = (u32_at(b, m) as usize, u32_at(b, m + 4) as usize);
                let (num_v, num_t) = (
                    usize::from(u16_at(b, m + 8)),
                    usize::from(u16_at(b, m + 10)),
                );
                ensure!(
                    first_v <= dv
                        && num_v <= dv - first_v
                        && first_t <= dt
                        && num_t <= dt - first_t,
                    "invalid DNAV detail ranges"
                );
                let mut detail = Vec::with_capacity(num_t);
                for t in first_t..first_t + num_t {
                    let mut triangle = [Vec3::ZERO; 3];
                    for (k, v) in triangle.iter_mut().enumerate() {
                        let i = usize::from(u16_at(b, tris + t * 8 + k * 2));
                        ensure!(i < count + num_v, "invalid DNAV detail vertex");
                        *v = if i < count {
                            vertices[i]
                        } else {
                            vertex(b, extras + (first_v + i - count) * 12)?
                        };
                    }
                    detail.push(triangle);
                }
                let mut exits = Vec::new();
                for k in 0..count {
                    let link = u16_at(b, o + 12 + 2 * k);
                    let (a, b) = (vertices[k], vertices[(k + 1) % count]);
                    if link & 0x8000 != 0 {
                        let side = link & 0x7fff;
                        ensure!(
                            matches!(side, 0 | 2 | 4 | 6),
                            "unsupported DNAV portal side {side}"
                        );
                        borders.entry(coord).or_default().push(Border {
                            poly: base + j,
                            side,
                            a,
                            b,
                        });
                    } else if link > 0 {
                        ensure!(usize::from(link) <= pc, "invalid DNAV neighbor");
                        exits.push((base + usize::from(link) - 1, a, b));
                    }
                }
                surface.polygons.push(Polygon {
                    area_mask: u32_at(b, o + 24),
                    bounds: detail.iter().flatten().fold(
                        (Vec3::splat(f32::INFINITY), Vec3::splat(f32::NEG_INFINITY)),
                        |(min, max), &v| (min.min(v), max.max(v)),
                    ),
                    outline: vertices,
                    detail,
                    exits,
                });
            }
        }
        let climb = fields
            .fields("m_NavMeshBuildSettings")
            .and_then(|s| s.float("agentClimb"))
            .context("NavMesh agentClimb")? as f32;
        for (&(x, z), edges) in &borders {
            for e in edges {
                // Link each tile pair once. Horizontal/vertical boundaries may
                // be split into different numbers of edges on opposite tiles.
                let (axis, neighbor) = match e.side {
                    0 => (2, (x + 1, z)),
                    2 => (0, (x, z + 1)),
                    _ => continue,
                };
                for f in borders
                    .get(&neighbor)
                    .into_iter()
                    .flatten()
                    .filter(|f| f.side == e.side + 4)
                {
                    let l = e.a[axis].min(e.b[axis]).max(f.a[axis].min(f.b[axis]));
                    let r = e.a[axis].max(e.b[axis]).min(f.a[axis].max(f.b[axis]));
                    if r - l < 0.001 {
                        continue;
                    }
                    let interp = |v: &Border, s: f32| {
                        v.a.lerp(v.b, (s - v.a[axis]) / (v.b[axis] - v.a[axis]))
                    };
                    let (a, b, c, d) = (interp(e, l), interp(e, r), interp(f, l), interp(f, r));
                    let dy0 = a.y - c.y;
                    let dy1 = b.y - d.y;
                    if dy0 * dy1 > 0. && dy0.abs().min(dy1.abs()) > 2. * climb {
                        continue;
                    }
                    surface.polygons[e.poly].exits.push((f.poly, a, b));
                    surface.polygons[f.poly].exits.push((e.poly, c, d));
                }
            }
        }
        Ok(surface)
    }

    /// Detail triangles as (vertices, indices, area index per triangle),
    /// the content of NavMesh.CalculateTriangulation.
    pub fn triangulation(&self) -> (Vec<Vec3>, Vec<u32>, Vec<i32>) {
        let (mut vertices, mut indices, mut areas) = (Vec::new(), Vec::new(), Vec::new());
        let mut index: HashMap<[u32; 3], u32> = HashMap::new();
        for p in &self.polygons {
            for tri in &p.detail {
                for v in tri {
                    let key = v.to_array().map(f32::to_bits);
                    let i = *index.entry(key).or_insert_with(|| {
                        vertices.push(*v);
                        (vertices.len() - 1) as u32
                    });
                    indices.push(i);
                }
                areas.push(p.area_mask.trailing_zeros().min(31) as i32);
            }
        }
        (vertices, indices, areas)
    }

    /// Closest boundary edge (outline portions not shared with a neighbor)
    /// of polygons in `areas` to the surface point nearest `at`: (sampled
    /// point, edge point, inward XZ normal, area mask).
    pub fn closest_edge(&self, at: Vec3, areas: u32) -> Option<(Vec3, Vec3, Vec3, u32)> {
        let origin = self.sample(at, f32::MAX, areas)?.point;
        let mut best: Option<(f32, Vec3, Vec3, u32)> = None;
        for p in self.polygons.iter().filter(|p| p.area_mask & areas != 0) {
            let n = p.outline.len();
            for i in 0..n {
                let (a, b) = (p.outline[i], p.outline[(i + 1) % n]);
                let d = b - a;
                let len2 = d.x * d.x + d.z * d.z;
                if len2 <= f32::EPSILON {
                    continue;
                }
                // Parameter intervals of this edge covered by portals.
                let mut covered: Vec<(f32, f32)> = p
                    .exits
                    .iter()
                    .filter_map(|&(_, u, v)| {
                        let t = |q: Vec3| ((q.x - a.x) * d.x + (q.z - a.z) * d.z) / len2;
                        let off = |q: Vec3| ((q.x - a.x) * d.z - (q.z - a.z) * d.x).abs() / len2.sqrt();
                        (off(u) < 0.01 && off(v) < 0.01).then(|| {
                            let (x, y) = (t(u), t(v));
                            (x.min(y).max(0.0), x.max(y).min(1.0))
                        })
                    })
                    .collect();
                covered.sort_by(|x, y| x.0.total_cmp(&y.0));
                let mut free = Vec::new();
                let mut cursor = 0.0f32;
                for (s, e) in covered {
                    if s > cursor + 1e-4 {
                        free.push((cursor, s));
                    }
                    cursor = cursor.max(e);
                }
                if cursor < 1.0 - 1e-4 {
                    free.push((cursor, 1.0));
                }
                for (s, e) in free {
                    let t = (((origin.x - a.x) * d.x + (origin.z - a.z) * d.z) / len2).clamp(s, e);
                    let q = a + d * t;
                    let dist = (q.x - origin.x).hypot(q.z - origin.z);
                    if best.is_none_or(|b| dist < b.0) {
                        let mut normal = Vec3::new(-d.z, 0.0, d.x).normalize_or_zero();
                        let centre = p.outline.iter().copied().sum::<Vec3>() / n as f32;
                        if normal.dot(centre - q) < 0.0 {
                            normal = -normal;
                        }
                        best = Some((dist, q, normal, p.area_mask));
                    }
                }
            }
        }
        best.map(|(_, q, n, m)| (origin, q, n, m))
    }

    pub fn polygon_count(&self) -> usize {
        self.polygons.len()
    }

    fn nearest(&self, at: Vec3, radius: f32, areas: u32) -> Option<(usize, Vec3)> {
        let mut best = None;
        let mut distance = radius * radius;
        for (i, p) in self.polygons.iter().enumerate() {
            if p.area_mask & areas == 0 || p.detail.is_empty() { continue; }
            // Bounds enclose every detail triangle. Preserve the original
            // order at shared edges: an equal-distance later hit wins.
            if at.clamp(p.bounds.0, p.bounds.1).distance_squared(at) > distance {
                continue;
            }
            for &[a, b, c] in &p.detail {
                let cross = |u: Vec3, v: Vec3| u.x * v.z - u.z * v.x;
                let denom = cross(b - a, c - a);
                if denom.abs() < 0.000001 {
                    continue;
                }
                let u = cross(at - a, c - a) / denom;
                let v = cross(b - a, at - a) / denom;
                let point = if u >= 0. && v >= 0. && u + v <= 1. {
                    a + u * (b - a) + v * (c - a)
                } else {
                    let edge = |a: Vec3, b: Vec3| {
                        let delta = b - a;
                        a + delta
                            * ((at - a).dot(delta) / delta.length_squared().max(f32::EPSILON))
                                .clamp(0., 1.)
                    };
                    [edge(a, b), edge(b, c), edge(c, a)]
                        .into_iter()
                        .min_by(|u, v| u.distance_squared(at).total_cmp(&v.distance_squared(at)))
                        .unwrap()
                };
                let d = point.distance_squared(at);
                if d <= distance {
                    distance = d;
                    best = Some((i, point));
                }
            }
        }
        best
    }

    /// Inside projections take precedence over lateral edge candidates.
    /// UnityPlayer 2019.4 FindNearestPoly (RVA 0xa22e70) keeps both.
    pub(crate) fn sample(&self, position: Vec3, distance: f32, areas: u32) -> Option<SurfaceHit> {
        if !position.is_finite() || distance < 0.0 || distance.is_nan() {
            return None;
        }
        self.polygons
            .iter()
            .filter(|p| {
                p.area_mask & areas != 0
                    && !p.detail.is_empty()
                    && position
                        .clamp(p.bounds.0, p.bounds.1)
                        .distance_squared(position)
                        <= distance * distance
            })
            .filter_map(|p| p.project(position))
            .filter(|h| position.distance_squared(h.point) <= distance * distance)
            .min_by(|a, b| a.priority(b, position))
    }

    /// A connected polygon corridor. Crossing points lie on the shared
    /// traversable portals. Positions are in the NavMeshSurface's local space.
    /// Path corners from `from` to `to` over polygons in `areas`: A* on the
    /// polygon graph (portal-midpoint distances), then string pulling through
    /// the portal sequence (simple funnel in XZ). The second value is false
    /// when the goal was unreachable and the path ends at the closest
    /// reachable polygon (Unity's PathPartial).
    pub fn corners(&self, from: Vec3, to: Vec3, snap: f32, areas: u32) -> Option<(Vec<Vec3>, bool)> {
        self.weighted_corners(from, to, snap, areas, &[1.; 32]).map(|(corners, complete, _)| (corners, complete))
    }

    pub(crate) fn weighted_corners(&self, from: Vec3, to: Vec3, snap: f32, areas: u32, costs: &[f32; 32]) -> Option<(Vec<Vec3>, bool, f32)> {
        let usable = |i: usize| self.polygons[i].area_mask & areas != 0;
        let weight = |i: usize| costs[self.polygons[i].area_mask.trailing_zeros() as usize];
        let (start, a) = self.nearest(from, snap, areas)?;
        let goal = self.nearest(to, snap, areas);
        let target = goal.map_or(to, |(_, p)| p);
        // The regular traversal stops on the first pop in this case.
        // Avoid three surface-sized scratch arrays for a local move.
        if goal.is_some_and(|(i, _)| i == start) {
            return Some((funnel(a, target, &[]), true, a.distance(target) * weight(start)));
        }
        let n = self.polygons.len();
        let mut cost = vec![f32::INFINITY; n];
        let mut via: Vec<Option<(usize, Vec3, Vec3)>> = vec![None; n];
        let mut point = vec![a; n];
        let mut open = std::collections::BinaryHeap::new();
        cost[start] = 0.0;
        open.push((std::cmp::Reverse(ordered(a.distance(target))), start));
        let mut best = (a.distance(target), start);
        while let Some((_, i)) = open.pop() {
            if goal.is_some_and(|(g, _)| g == i) {
                best = (0.0, i);
                break;
            }
            let h = point[i].distance(target);
            if h < best.0 {
                best = (h, i);
            }
            for &(next, l, r) in &self.polygons[i].exits {
                if !usable(next) {
                    continue;
                }
                let mid = (l + r) * 0.5;
                let last = goal.is_some_and(|(g, _)| g == next);
                let mut c = cost[i] + point[i].distance(mid) * weight(i);
                if last {
                    c += mid.distance(target) * weight(next);
                }
                if c < cost[next] {
                    cost[next] = c;
                    via[next] = Some((i, l, r));
                    point[next] = mid;
                    open.push((std::cmp::Reverse(ordered(c + if last { 0.0 } else { mid.distance(target) })), next));
                }
            }
        }
        let end = best.1;
        let complete = goal.is_some_and(|(g, _)| g == end);
        let finish = if complete { target } else { point[end] };
        // Portal endpoints as (left, right) of the step between the two
        // polygons' centres: robust where consecutive portals are nearly
        // collinear (corridors crossed by many narrow polygons).
        let center = |i: usize| {
            let o = &self.polygons[i].outline;
            o.iter().copied().sum::<Vec3>() / o.len().max(1) as f32
        };
        let mut portals = Vec::new();
        let mut i = end;
        while i != start {
            let (prev, l, r) = via[i]?;
            let (from, to) = (center(prev), center(i));
            let side = (to.x - from.x) * (l.z - from.z) - (l.x - from.x) * (to.z - from.z);
            let side_r = (to.x - from.x) * (r.z - from.z) - (r.x - from.x) * (to.z - from.z);
            // `funnel` takes the clockwise endpoint first.
            portals.push(if side >= side_r { (r, l) } else { (l, r) });
            i = prev;
        }
        portals.reverse();
        let travel_cost = if end == start { a.distance(finish) * weight(start) } else { cost[end] };
        Some((funnel(a, finish, &portals), complete, travel_cost))
    }

    pub fn path(&self, from: Vec3, to: Vec3, snap: f32) -> Option<Vec<Vec3>> {
        let (start, a) = self.nearest(from, snap, u32::MAX)?;
        let (end, b) = self.nearest(to, snap, u32::MAX)?;
        let mut parent = vec![None; self.polygons.len()];
        let mut todo = VecDeque::from([start]);
        parent[start] = Some((start, a));
        while let Some(i) = todo.pop_front() {
            if i == end {
                break;
            }
            for &(next, l, r) in &self.polygons[i].exits {
                if parent[next].is_none() {
                    parent[next] = Some((i, (l + r) * 0.5));
                    todo.push_back(next);
                }
            }
        }
        let mut out = vec![b];
        let mut i = end;
        while i != start {
            let (prev, portal) = parent[i]?;
            out.push(portal);
            i = prev;
        }
        out.push(a);
        out.reverse();
        Some(out)
    }

    // ---------------------------------------------- polygon-level queries

    pub(crate) fn poly_outline(&self, i: usize) -> Option<&[Vec3]> {
        self.polygons.get(i).map(|p| p.outline.as_slice())
    }

    pub(crate) fn poly_area(&self, i: usize) -> Option<u32> {
        self.polygons.get(i).map(|p| p.area_mask)
    }

    /// Neighbor polygons with their shared portal segments.
    pub(crate) fn poly_exits(&self, i: usize) -> Option<&[(usize, Vec3, Vec3)]> {
        self.polygons.get(i).map(|p| p.exits.as_slice())
    }

    /// Whether `at` lies inside polygon `i` in XZ.
    pub(crate) fn inside_poly(&self, i: usize, at: Vec3) -> bool {
        let Some(p) = self.polygons.get(i) else { return false };
        let mut inside = false;
        let Some(mut a) = p.outline.last().copied() else { return false };
        for &b in &p.outline {
            if (b.z > at.z) != (a.z > at.z) && at.x < (a.x - b.x) * (at.z - b.z) / (a.z - b.z) + b.x {
                inside = !inside;
            }
            a = b;
        }
        inside
    }

    /// The closest point of polygon `i` to `at` (on its detail surface).
    pub(crate) fn closest_on_poly(&self, i: usize, at: Vec3) -> Option<Vec3> {
        self.polygons.get(i)?.project(at).map(|h| h.point)
    }

    /// The polygon closest to `at` among those whose bounds meet the box
    /// `at ± extents`, with the closest point on it.
    pub(crate) fn locate(&self, at: Vec3, extents: Vec3, areas: u32) -> Option<(usize, Vec3)> {
        let (lo, hi) = (at - extents, at + extents);
        self.polygons
            .iter()
            .enumerate()
            .filter(|(_, p)| p.area_mask & areas != 0 && p.bounds.0.cmple(hi).all() && p.bounds.1.cmpge(lo).all())
            .filter_map(|(i, p)| {
                let h = p.project(at)?;
                let d = h.point - at;
                (d.x.abs() <= extents.x && d.y.abs() <= extents.y && d.z.abs() <= extents.z).then_some((i, h))
            })
            .min_by(|(_, a), (_, b)| a.priority(b, at))
            .map(|(i, h)| (i, h.point))
    }

    /// A* over the polygon graph from `start` (at `from`) towards `goal`
    /// (at `to`) with per-area costs: the polygon corridor and whether it
    /// reaches the goal (else it ends at the polygon closest to `to`).
    pub(crate) fn corridor(&self, start: usize, from: Vec3, goal: usize, to: Vec3, areas: u32, costs: &[f32; 32]) -> (Vec<usize>, bool) {
        let n = self.polygons.len();
        if start >= n {
            return (Vec::new(), false);
        }
        let weight = |i: usize| costs[self.polygons[i].area_mask.trailing_zeros().min(31) as usize];
        let mut cost = vec![f32::INFINITY; n];
        let mut via = vec![usize::MAX; n];
        let mut point = vec![from; n];
        let mut open = std::collections::BinaryHeap::new();
        cost[start] = 0.0;
        open.push((std::cmp::Reverse(ordered(from.distance(to))), start));
        let mut best = (from.distance(to), start);
        while let Some((_, i)) = open.pop() {
            if i == goal {
                best = (0.0, i);
                break;
            }
            let h = point[i].distance(to);
            if h < best.0 {
                best = (h, i);
            }
            for &(next, l, r) in &self.polygons[i].exits {
                if self.polygons[next].area_mask & areas == 0 {
                    continue;
                }
                let mid = (l + r) * 0.5;
                let c = cost[i] + point[i].distance(mid) * weight(i);
                if c < cost[next] {
                    cost[next] = c;
                    via[next] = i;
                    point[next] = mid;
                    open.push((std::cmp::Reverse(ordered(c + mid.distance(to))), next));
                }
            }
        }
        let end = best.1;
        let mut path = vec![end];
        let mut i = end;
        while i != start && via[i] != usize::MAX {
            i = via[i];
            path.push(i);
        }
        path.reverse();
        (path, end == goal)
    }

    /// Walk the straight segment `from` → `to` across polygons from
    /// `start` in XZ (Detour raycast): the polygons visited, the end point
    /// and, when a wall stops the walk, the wall's outward XZ normal.
    pub(crate) fn walk(&self, start: usize, from: Vec3, to: Vec3, areas: u32, max_polys: usize) -> (Vec<usize>, Vec3, Option<Vec3>) {
        let mut visited = vec![start];
        let mut cur = start;
        let mut entry = 0.0f32;
        let d = to - from;
        loop {
            if self.inside_poly(cur, to) || visited.len() >= max_polys.max(1) {
                let end = self.closest_on_poly(cur, to).unwrap_or(to);
                return (visited, end, None);
            }
            let Some(p) = self.polygons.get(cur) else { return (visited, from, None) };
            // The edge the segment leaves through: the largest exit parameter.
            let mut exit: Option<(f32, Vec3, Vec3)> = None;
            let n = p.outline.len();
            for k in 0..n {
                let (a, b) = (p.outline[k], p.outline[(k + 1) % n]);
                let e = b - a;
                let denom = d.x * e.z - d.z * e.x;
                if denom.abs() < 1e-12 {
                    continue;
                }
                let t = ((a.x - from.x) * e.z - (a.z - from.z) * e.x) / denom;
                let u = ((a.x - from.x) * d.z - (a.z - from.z) * d.x) / denom;
                if (-1e-4..=1.0 + 1e-4).contains(&u) && t >= entry - 1e-4 && exit.is_none_or(|(bt, _, _)| t > bt) {
                    exit = Some((t, a, b));
                }
            }
            let Some((t, a, b)) = exit else {
                let end = self.closest_on_poly(cur, to).unwrap_or(to);
                return (visited, end, None);
            };
            let t = t.clamp(0.0, 1.0);
            let crossing = from + d * t;
            // A neighbor sharing the crossed edge at the crossing point.
            let next = p.exits.iter().find(|&&(next, l, r)| {
                let seg = r - l;
                let len2 = seg.x * seg.x + seg.z * seg.z;
                let s = if len2 > 0.0 { ((crossing.x - l.x) * seg.x + (crossing.z - l.z) * seg.z) / len2 } else { 0.0 };
                let q = l + seg * s.clamp(0.0, 1.0);
                (-1e-3..=1.0 + 1e-3).contains(&s) && (q.x - crossing.x).powi(2) + (q.z - crossing.z).powi(2) < 1e-4 && self.polygons[next].area_mask & areas != 0 && !visited.contains(&next)
            });
            match next {
                Some(&(next, _, _)) => {
                    visited.push(next);
                    cur = next;
                    entry = t;
                }
                None => {
                    let e = b - a;
                    let normal = Vec3::new(e.z, 0.0, -e.x).normalize_or_zero();
                    let normal = if normal.dot(d) > 0.0 { -normal } else { normal };
                    let end = self.closest_on_poly(cur, crossing).unwrap_or(crossing);
                    return (visited, end, Some(normal));
                }
            }
        }
    }
}

fn ordered(v: f32) -> u32 {
    // Non-negative floats order like their bit patterns.
    v.max(0.0).to_bits()
}

/// Simple stupid funnel over portals given in travel order, each with its
/// clockwise endpoint (of the travel direction, in x-z) first.
fn funnel(start: Vec3, end: Vec3, portals: &[(Vec3, Vec3)]) -> Vec<Vec3> {
    let area = |a: Vec3, b: Vec3, c: Vec3| (b.x - a.x) * (c.z - a.z) - (c.x - a.x) * (b.z - a.z);
    let mut list: Vec<(Vec3, Vec3)> = Vec::with_capacity(portals.len() + 2);
    list.push((start, start));
    list.extend_from_slice(portals);
    list.push((end, end));
    let mut out = vec![start];
    let (mut apex, mut left, mut right) = (start, start, start);
    let (mut apex_i, mut left_i, mut right_i) = (0usize, 0usize, 0usize);
    let mut i = 1;
    while i < list.len() {
        let (pl, pr) = list[i];
        if area(apex, right, pr) <= 0.0 {
            if apex == right || area(apex, left, pr) > 0.0 {
                right = pr;
                right_i = i;
            } else {
                apex = left;
                apex_i = left_i;
                if out.last() != Some(&apex) {
                    out.push(apex);
                }
                left = apex;
                right = apex;
                right_i = apex_i;
                i = apex_i + 1;
                continue;
            }
        }
        if area(apex, left, pl) >= 0.0 {
            if apex == left || area(apex, right, pl) < 0.0 {
                left = pl;
                left_i = i;
            } else {
                apex = right;
                apex_i = right_i;
                if out.last() != Some(&apex) {
                    out.push(apex);
                }
                left = apex;
                right = apex;
                left_i = apex_i;
                i = apex_i + 1;
                continue;
            }
        }
        i += 1;
    }
    if out.last() != Some(&end) {
        out.push(end);
    }
    out
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub(crate) fn rectangle(x: i32, side: u16, edge: usize) -> Value {
        let mut data = vec![0u8; 72 + 4 * 12 + 32 + 12 + 2 * 8];
        data[..4].copy_from_slice(b"VAND");
        for (off, n) in [(4, 16), (8, x), (20, 1), (24, 4), (28, 1), (36, 2)] {
            data[off..off + 4].copy_from_slice(&n.to_le_bytes());
        }
        let left = x as f32;
        for (i, v) in [
            [left, 0., 0.],
            [left + 1., 0., 0.],
            [left + 1., 0., 1.],
            [left, 0., 1.],
        ]
        .into_iter()
        .enumerate()
        {
            for (j, c) in v.into_iter().enumerate() {
                let off = 72 + i * 12 + j * 4;
                data[off..off + 4].copy_from_slice(&c.to_le_bytes());
            }
        }
        let p = 120;
        for i in 0..4u16 {
            let off = p + usize::from(i) * 2;
            data[off..off + 2].copy_from_slice(&i.to_le_bytes());
        }
        let e = p + 12 + 2 * edge;
        data[e..e + 2].copy_from_slice(&side.to_le_bytes());
        data[p + 24] = 1;
        data[p + 28] = 4;
        data[162..164].copy_from_slice(&2u16.to_le_bytes());
        for (i, v) in [0u16, 1, 2, 0, 0, 2, 3, 0].iter().enumerate() {
            data[164 + 2 * i..166 + 2 * i].copy_from_slice(&v.to_le_bytes());
        }
        Value::Struct(Fields(vec![("m_MeshData".into(), Value::Bytes(data))]))
    }

    #[test]
    fn nearest_keeps_radius_ties_area_filters_and_local_travel_cost() {
        let mut surface = Surface::decode(&Fields(vec![
            ("m_NavMeshTiles".into(), Value::Array(vec![
                rectangle(0, 0, 1), rectangle(1, 0, 3), rectangle(30, 0, 1),
            ])),
            ("m_NavMeshBuildSettings".into(),
                Value::Struct(Fields(vec![("agentClimb".into(), Value::Float(0.3))]))),
        ])).unwrap();
        surface.polygons[1].area_mask = 2;
        let edge = Vec3::new(1., 0., 0.5);
        let above = edge + Vec3::Y;
        assert_eq!(surface.nearest(above, 1., 3), Some((1, edge)));
        assert_eq!(surface.nearest(above, 1., 1), Some((0, edge)));
        assert!(surface.nearest(above, 0.99, 3).is_none());
        let a = Vec3::new(0.25, 0., 0.5);
        let b = Vec3::new(0.75, 0., 0.5);
        let (path, complete, cost) = surface.weighted_corners(a, b, 0.1, 1, &[3.; 32]).unwrap();
        assert_eq!(path, vec![a, b]);
        assert!(complete);
        assert_eq!(cost, 1.5);
    }

    #[test]
    fn sample_prefers_vertical_projection_and_clamps_to_the_edge_in_xz() {
        let polygon = |left: f32, height: f32, area_mask: u32| {
            let a = Vec3::new(left, height, 0.0);
            let b = a + Vec3::X;
            let c = b + Vec3::new(0.0, 1.0, 1.0);
            let d = a + Vec3::new(0.0, 1.0, 1.0);
            Polygon {
                area_mask,
                bounds: (a.min(b).min(c).min(d), a.max(b).max(c).max(d)),
                outline: vec![a, b, c, d],
                detail: vec![[a, b, c], [a, c, d]],
                exits: Vec::new(),
            }
        };
        let surface = Surface {
            polygons: vec![polygon(0.0, 0.5, 4), polygon(0.5, -0.3, 8)],
        };
        let from = Vec3::new(0.4, 0.0, 0.3);
        let direct = surface.sample(from, 1.0, 12).unwrap();
        assert_eq!(direct.mask, 4);
        assert!(direct.point.distance(Vec3::new(0.4, 0.8, 0.3)) < 1e-5);
        let edge = surface.sample(from, 1.0, 8).unwrap();
        assert!(edge.point.distance(Vec3::new(0.5, 0.0, 0.3)) < 1e-5);
        assert!(surface.sample(from, 0.01, 12).is_none());
        assert!(surface.sample(from, 1.0, 2).is_none());
    }

    #[test]
    fn dnav_connects_only_reciprocal_tile_portals() {
        let a = Vec3::new(0.25, 0., 0.5);
        let b = Vec3::new(1.75, 0., 0.5);
        let decode = |other| {
            Surface::decode(&Fields(vec![
                (
                    "m_NavMeshTiles".into(),
                    Value::Array(vec![rectangle(0, 0x8000, 1), rectangle(1, other, 3)]),
                ),
                (
                    "m_NavMeshBuildSettings".into(),
                    Value::Struct(Fields(vec![("agentClimb".into(), Value::Float(0.3))])),
                ),
            ]))
            .unwrap()
        };
        assert_eq!(
            decode(0x8004).path(a, b, 0.1).unwrap(),
            vec![a, Vec3::new(1., 0., 0.5), b]
        );
        assert!(decode(0).path(a, b, 0.1).is_none());
    }
}
