// SPDX-License-Identifier: MPL-2.0
use super::*;
use clipper2_rust::{PointInPolygonResult, area, point_in_polygon};

// Linux 6000.7 155ed2e and 15638dd traverse adjacent faces of each island
// before beginning the next RangeInt. A hole belongs to the smallest outer
// containing it. Don't triangulate negative contours as separate solids.
fn groups(paths: Paths64) -> R<Vec<Paths64>> {
    let (outer, holes): (Paths64, Paths64) = paths.into_iter().partition(|p| area(p) > 0.);
    let mut parts = outer.into_iter().map(|p| vec![p]).collect::<Vec<_>>();
    for hole in holes {
        let Some(&pt) = hole.first() else { continue };
        let group = parts
            .iter_mut()
            .filter(|g| point_in_polygon(pt, &g[0]) != PointInPolygonResult::IsOutside)
            .min_by(|a, b| area(&a[0]).total_cmp(&area(&b[0])))
            .ok_or_else(|| host("PhysicsComposer uncontained hole"))?;
        group.push(hole);
    }
    Ok(parts)
}
impl Composer {
    fn cells(&mut self, scale: Vec2, radius: f32, hulls: bool) -> R<Vec<u8>> {
        self.rejected = 0;
        self.islands.clear();
        let mut out = vec![];
        let size = if hulls { 68 } else { 144 };
        for part in groups(self.paths(scale)?)? {
            let (data, n) = partition_paths(part, self.delaunay, radius, self.max, hulls)?;
            self.rejected += n;
            if !data.is_empty() {
                self.islands
                    .push(((out.len() / size) as i32, (data.len() / size) as i32));
                out.extend_from_slice(&data);
            }
        }
        Ok(out)
    }
}
fn chains(api: Api, e: &Engine, vm: &mut Runtime, a: &[Value]) -> R<Option<Value>> {
    let id = body_id(vm, &a[0])?;
    let scale = e.layouts.vec2(vm, &a[1])?;
    let label = a[2].as_i32()?;
    let mut bytes = vec![];
    let mut spans = vec![];
    {
        let mut g = store(e)?;
        if let Some(c) = g.dynamics.composers.get(id)
            && (2..=4).contains(&label)
            && scale.is_finite()
            && scale.length_squared() >= 0.0001
        {
            c.islands.clear();
            c.rejected = 0;
            for path in c.paths(scale)? {
                if path.len() < 3 {
                    c.rejected += 1;
                    continue;
                }
                spans.push((bytes.len(), path.len()));
                for point in path {
                    for n in [point.x, point.y] {
                        bytes.extend_from_slice(&((n as f64 / 10_000_000.) as f32).to_le_bytes());
                    }
                }
            }
        }
    }
    // 1565a52 writes borrowed PhysicsBuffer slices (Allocator.None).
    // The two outer buffers own their respective storage. Nested allocation
    // unwinds both tracked addresses if projecting the out value fails.
    let allocator = Value::I32(if bytes.is_empty() { 1 } else { label });
    api.buffer_with(e, vm, &allocator, &bytes, 8, |vm, vertices| {
        let base = member(vm, &vertices, "m_Buffer")?.as_native_int()? as usize;
        let mut rows = vec![];
        for (offset, count) in spans {
            rows.extend_from_slice(&((base + offset) as u64).to_le_bytes());
            rows.extend_from_slice(&(count as i32).to_le_bytes());
            rows.extend_from_slice(&1i32.to_le_bytes());
        }
        api.buffer_with(e, vm, &allocator, &rows, 16, |vm, ranges| {
            let pair = named(
                e,
                vm,
                &format!("{}+PhysicsBufferPair", api.ty),
                &[("buffer1", vertices), ("buffer2", ranges)],
            )?;
            put(vm, &a[3], pair)
        })?;
        Ok(())
    })
}
pub(super) fn install(vm: &mut Runtime, e: &Shared, api: Api, calls: Api) {
    calls.bind(
        vm,
        e,
        "PhysicsComposer_CreateChainGeometry_Injected",
        4,
        move |e, vm, a| chains(api, e, vm, a),
    );
    calls.bind(
        vm,
        e,
        "PhysicsComposer_GetGeometryIslands_Injected",
        3,
        move |e, vm, a| {
            let id = body_id(vm, &a[0])?;
            let label = a[1].as_i32()?;
            let mut bytes = vec![];
            if let Some(c) = store(e)?.dynamics.composers.get(id)
                && (2..=4).contains(&label)
            {
                for &(start, len) in &c.islands {
                    bytes.extend_from_slice(&start.to_le_bytes());
                    bytes.extend_from_slice(&len.to_le_bytes());
                }
            }
            api.buffer(
                e,
                vm,
                &Value::I32(if bytes.is_empty() { 1 } else { label }),
                &a[2],
                &bytes,
                8,
            )
        },
    );
    for (op, hull) in [
        ("CreateConvexHulls", true),
        ("CreatePolygonGeometry", false),
    ] {
        calls.bind(
            vm,
            e,
            &format!("PhysicsComposer_{op}_Injected"),
            if hull { 4 } else { 5 },
            move |e, vm, a| {
                let id = body_id(vm, &a[0])?;
                let scale = e.layouts.vec2(vm, &a[1])?;
                let radius = if hull { 0. } else { f32_arg(&a[2])? };
                let label = a[a.len() - 2].as_i32()?;
                let output = {
                    let mut g = store(e)?;
                    if let Some(c) = g.dynamics.composers.get(id)
                        && scale.is_finite()
                        && scale.length_squared() >= 0.0001
                        && radius.is_finite()
                        && radius >= 0.
                        && (2..=4).contains(&label)
                    {
                        c.cells(scale, radius, hull)?
                    } else {
                        vec![]
                    }
                };
                api.buffer(
                    e,
                    vm,
                    &Value::I32(if output.is_empty() { 1 } else { label }),
                    &a[a.len() - 1],
                    &output,
                    if hull { 68 } else { 144 },
                )
            },
        );
    }
}
