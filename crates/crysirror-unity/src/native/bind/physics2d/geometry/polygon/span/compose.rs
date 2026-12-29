// SPDX-License-Identifier: MPL-2.0
//! Linux 6000.7 0x1619fb0: CreatePolygons builds a one-layer composer,
//! applies its rigid transform, then scales the transformed vertices.
//! 0x155dbf0 truncates to a signed 10^7 grid. 0x155e939..155e9a2 selects
//! Delaunay and connected polygons; 0x155ed86 rebuilds each convex hull.
//! Use Clipper's constrained triangulation and convex consolidation here.
//! A valid partition need not have the same diagonals/order as libtess.
use super::*;
use clipper2_rust::{
    ClipType, Clipper64, FillRule, Path64, Paths64, Point64, TriangulateResult, triangulate_64,
};
use std::collections::BTreeMap;

const GRID: f64 = 10_000_000.;
type Key = (i64, i64);
fn edge(path: &Path64, i: usize) -> (Key, Key) {
    let a = path[i];
    let b = path[(i + 1) % path.len()];
    ((a.x, a.y), (b.x, b.y))
}
fn convex(path: &Path64) -> bool {
    (0..path.len()).all(|i| {
        let ((x, y), (u, v)) = edge(path, i);
        let w = path[(i + 2) % path.len()];
        (u - x) as i128 * (w.y - v) as i128 >= (v - y) as i128 * (w.x - u) as i128
    })
}

// Preserve shared edges until merging. A convex hull of the entire input
// would erroneously cover holes and concave corners.
fn merge(mut cells: Paths64, limit: usize) -> Paths64 {
    let mut owner = BTreeMap::new();
    for k in 0..cells.len() {
        let mut p = std::mem::take(&mut cells[k]);
        'join: while p.len() < limit {
            for i in 0..p.len() {
                let (a, b) = edge(&p, i);
                let Some(&j): Option<&usize> = owner.get(&(b, a)) else {
                    continue;
                };
                let q = &cells[j];
                if p.len() + q.len() > limit + 2 {
                    continue;
                }
                let Some(index) = (0..q.len()).find(|&n| edge(q, n) == (b, a)) else {
                    continue;
                };
                let merged: Path64 = (1..=p.len())
                    .map(|t| p[(i + t) % p.len()])
                    .chain((2..q.len()).map(|t| q[(index + t) % q.len()]))
                    .collect();
                if !convex(&merged) {
                    continue;
                }
                for n in 0..q.len() {
                    owner.remove(&edge(q, n));
                }
                cells[j].clear();
                p = merged;
                continue 'join;
            }
            break;
        }
        for n in 0..p.len() {
            owner.insert(edge(&p, n), k);
        }
        cells[k] = p;
    }
    cells.retain(|p| !p.is_empty());
    cells
}

fn partition(path: Path64, delaunay: bool, radius: f32) -> R<Vec<u8>> {
    let mut c = Clipper64::new();
    c.set_preserve_collinear(false);
    c.add_subject(&vec![path]);
    let mut paths = vec![];
    if !c.execute(ClipType::Union, FillRule::EvenOdd, &mut paths, None) || c.error_code() != 0 {
        return Err(host("PhysicsComposer polygon clipping failed"));
    }
    partition_paths(paths, delaunay, radius, N, false).map(|out| out.0)
}

pub(in crate::native::bind::physics2d) fn partition_paths(
    paths: Paths64,
    delaunay: bool,
    radius: f32,
    limit: usize,
    hulls: bool,
) -> R<(Vec<u8>, i32)> {
    let mut rejected = 0;
    let mut tris = vec![];
    if paths.is_empty() {
        return Ok((vec![], 0));
    }
    match triangulate_64(&paths, &mut tris, delaunay) {
        TriangulateResult::Success => {}
        TriangulateResult::NoPolygons => return Ok((vec![], 0)),
        _ => return Err(host("PhysicsComposer triangulation failed")),
    }
    if tris.len() > crate::MAX_OBJECTS {
        return Err(host("PhysicsComposer face count limit"));
    }
    let mut bytes = Vec::new();
    for cell in merge(tris, limit) {
        let points = cell
            .into_iter()
            .map(|q| Vec2::new((q.x as f64 / GRID) as f32, (q.y as f64 / GRID) as f32))
            .collect::<Vec<_>>();
        if hulls {
            // 15638cb: composer convex hull output has no normals or radius.
            let mut row = [0u8; 68];
            for (i, &v) in points.iter().enumerate() {
                store(&mut row, i * 8, v);
            }
            row[64..].copy_from_slice(&(points.len() as i32).to_le_bytes());
            bytes.extend_from_slice(&row);
            continue;
        }
        let poly = Polygon::hull(&points, radius);
        if poly.count < 3 {
            rejected += 1;
            continue;
        }
        let mut row = [0u8; WIDTH];
        for i in 0..poly.count {
            store(&mut row, 8 * i, poly.v[i]);
            store(&mut row, 64 + 8 * i, poly.n[i]);
        }
        store(&mut row, 128, poly.c);
        row[136..140].copy_from_slice(&radius.to_le_bytes());
        row[140..].copy_from_slice(&(poly.count as u32).to_le_bytes());
        bytes.extend_from_slice(&row);
    }
    Ok((bytes, rejected))
}

// None is the native error PhysicsBuffer(null, 0, Allocator.None), distinct
// from a valid composition with no surviving hulls.
pub(in crate::native::bind::physics2d) fn compose(
    e: &Engine,
    vm: &mut Runtime,
    a: &[Value],
) -> R<Option<Vec<u8>>> {
    let count = member(vm, &a[0], "length")?.as_i32()?;
    if count < 3
        || member(vm, &a[0], "begin")?.as_native_int()? == 0
        || !(2..=4).contains(&a[5].as_i32()?)
    {
        return Ok(None);
    }
    let (addr, n) = span(vm, &a[0], 8)?;
    let p = vec_field(e, vm, &a[1], "position")?;
    let r = direction(e, vm, &member(vm, &a[1], "rotation")?)?;
    let scale = e.layouts.vec2(vm, &a[2])?;
    let radius = f32_arg(&a[3])?;
    if !p.is_finite()
        || !normalized(r)
        || !scale.is_finite()
        || scale.length_squared() < 0.0001
        || !radius.is_finite()
        || radius < 0.
    {
        return Ok(None);
    }
    let t = Rigid { p, r };
    let data = vm.read_native(addr, n * 8)?;
    let mut path = Vec::with_capacity(n);
    for point in data.chunks_exact(8) {
        let q = t.apply(vector(point, 0), false) * scale;
        if !q.is_finite() {
            return Ok(None);
        }
        let x = q.x as f64 * GRID;
        let y = q.y as f64 * GRID;
        if x.abs().max(y.abs()) >= (1u64 << 50) as f64 {
            return Err(host("PhysicsComposer exceeds safe clipper precision"));
        }
        path.push(Point64::new(x as i64, y as i64));
    }
    partition(path, a[4].as_i32()? != 0, radius).map(Some)
}
