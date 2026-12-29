// SPDX-License-Identifier: MPL-2.0
//! Polygon spans are in-place arrays of 144-byte values (Linux 161f212).
//! Only active vertices and normals move. 161f1e0 clears a bad entry,
//! independently of the rest of the span.
use super::*;
mod compose;
pub(in crate::native::bind::physics2d) use compose::{compose, partition_paths};

const WIDTH: usize = 144;
fn span(vm: &Runtime, arg: &Value, stride: usize) -> R<(usize, usize)> {
    let addr = member(vm, arg, "begin")?.as_native_int()? as usize;
    let n = member(vm, arg, "length")?.as_i32()? as usize;
    if n > crate::MAX_OBJECTS {
        return Err(host("polygon span length"));
    }
    if n != 0 {
        vm.check_guest_range(addr, n * stride)?;
    }
    Ok((addr, n))
}
fn scalar(data: &[u8], at: usize) -> f32 {
    f32::from_le_bytes(data[at..at + 4].try_into().unwrap())
}
fn vector(data: &[u8], at: usize) -> Vec2 {
    Vec2::new(scalar(data, at), scalar(data, at + 4))
}
fn store(data: &mut [u8], at: usize, v: Vec2) {
    data[at..at + 4].copy_from_slice(&v.x.to_le_bytes());
    data[at + 4..at + 8].copy_from_slice(&v.y.to_le_bytes());
}
// A matrix transform can invert winding or change the extreme points.
// 161e23d rebuilds the hull; it never multiplies the old normals by
// the input matrix. Radius uses the largest absolute lossy scale,
// including the Z column (161e26b-161e2a8).
#[derive(Clone, Copy)]
enum Map {
    Rigid(Rigid, bool),
    Matrix(glam::Mat4, f32),
}
impl Map {
    fn read(
        e: &Engine,
        vm: &mut Runtime,
        v: &Value,
        matrix: bool,
        inv: bool,
        scale: bool,
    ) -> R<Self> {
        if !matrix {
            return Ok(Self::Rigid(Rigid::read(e, vm, v)?, inv));
        }
        let mut m = e.layouts.mat4(vm, v)?;
        if !m.is_finite()
            || m.x_axis.w != 0.
            || m.y_axis.w != 0.
            || m.z_axis.w != 0.
            || m.w_axis.w.abs() != 1.
        {
            return Err(host("non-affine polygon matrix"));
        }
        if inv {
            if m.determinant() == 0. {
                return Err(host("singular polygon matrix"));
            }
            m = m.inverse();
        }
        let factor = if scale {
            [m.x_axis, m.y_axis, m.z_axis]
                .into_iter()
                .map(|v| v.truncate().length())
                .fold(0f32, f32::max)
        } else {
            1.
        };
        Ok(Self::Matrix(m, factor))
    }
    fn point(self, v: Vec2) -> Vec2 {
        match self {
            Self::Rigid(t, inv) => t.apply(v, inv),
            Self::Matrix(m, _) => (m * v.extend(0.).extend(1.)).truncate().truncate(),
        }
    }
    fn polygon(self, p: Polygon) -> Polygon {
        match self {
            Self::Rigid(t, inv) => p.transform(t, inv),
            Self::Matrix(_, factor) => {
                let mut vertices = p.v;
                for v in &mut vertices[..p.count] {
                    *v = self.point(*v);
                }
                Polygon::hull(&vertices[..p.count], p.radius * factor)
            }
        }
    }
}
fn transform(data: &mut [u8], map: Map) {
    let count = u32::from_le_bytes(data[140..144].try_into().unwrap()) as usize;
    if !(3..=N).contains(&count) {
        data.fill(0);
        return;
    }
    let mut p = Polygon {
        count,
        c: vector(data, 128),
        radius: scalar(data, 136),
        ..Default::default()
    };
    for i in 0..count {
        p.v[i] = vector(data, i * 8);
        p.n[i] = vector(data, 64 + i * 8);
    }
    if !p.valid() {
        data.fill(0);
        return;
    }
    let p = map.polygon(p);
    if matches!(map, Map::Matrix(..)) {
        data.fill(0);
        data[136..140].copy_from_slice(&p.radius.to_le_bytes());
        data[140..144].copy_from_slice(&(p.count as u32).to_le_bytes());
    }
    for i in 0..p.count {
        store(data, i * 8, p.v[i]);
        store(data, 64 + i * 8, p.n[i]);
    }
    store(data, 128, p.c);
}

pub(super) fn install(vm: &mut Runtime, e: &Shared, ty: &str, api: Api) {
    for (kind, matrix) in [("PhysicsTransform", false), ("Matrix", true)] {
        bind_static(
            vm,
            e,
            ty,
            &[&format!("PolygonGeometry_Create_With{kind}_Injected")],
            4,
            move |e, vm, a| {
                let (addr, n) = span(vm, &a[0], 8)?;
                let radius = f32_arg(&a[1])?;
                let t = Map::read(e, vm, &a[2], matrix, false, false)?;
                let hull = if (3..=N).contains(&n) {
                    let bytes = vm.read_native(addr, n * 8)?;
                    let mut points = [Vec2::ZERO; N];
                    for (i, p) in points[..n].iter_mut().enumerate() {
                        *p = t.point(vector(&bytes, i * 8));
                    }
                    Polygon::hull(&points[..n], radius)
                } else {
                    Polygon::default()
                };
                hull.write(api, e, vm, &a[3])?;
                Ok(None)
            },
        );
        if matrix {
            for (op, inv) in [("Transform", false), ("InverseTransform", true)] {
                bind_static(
                    vm,
                    e,
                    ty,
                    &[&format!("PolygonGeometry_{op}_WithMatrix_Injected")],
                    4,
                    move |e, vm, a| {
                        let p = Polygon::read(e, vm, &a[0])?;
                        let map = Map::read(e, vm, &a[1], true, inv, a[2].as_i32()? != 0)?;
                        map.polygon(p).write(api, e, vm, &a[3])?;
                        Ok(None)
                    },
                );
            }
        }
        if !e.since(6000, 5) {
            continue;
        }
        for (op, inv) in [("TransformSpan", false), ("InverseTransformSpan", true)] {
            bind_static(
                vm,
                e,
                ty,
                &[&format!("PolygonGeometry_{op}_With{kind}_Injected")],
                if matrix { 3 } else { 2 },
                move |e, vm, a| {
                    let (addr, count) = span(vm, &a[0], WIDTH)?;
                    let map = Map::read(e, vm, &a[1], matrix, inv, matrix && a[2].as_i32()? != 0)?;
                    // Bound host scratch even for a very large guest span.
                    for base in (0..count).step_by(128) {
                        let at = addr + base * WIDTH;
                        let mut data = vm.read_native(at, (count - base).min(128) * WIDTH)?;
                        for row in data.chunks_exact_mut(WIDTH) {
                            transform(row, map);
                        }
                        vm.write_native(at, &data)?;
                    }
                    Ok(None)
                },
            );
        }
    }
}
