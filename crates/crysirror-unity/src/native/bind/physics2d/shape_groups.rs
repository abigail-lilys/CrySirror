// SPDX-License-Identifier: MPL-2.0
//! `PhysicsShapeGroup2D`: the primitive shapes behind colliders, and
//! `CustomCollider2D`, whose shapes are supplied by script.
use super::super::extras::{get_field, put_fields};
use super::*;
use crate::managed::{Fields, Value as M};
use crate::native::bind::{props, text::make_struct};

pub(super) const CLASS_CUSTOM: i32 = 893571522;
const CUSTOM: &str = "UnityEngine.CustomCollider2D";
const SHAPE: &str = "UnityEngine.PhysicsShape2D";
/// Native `PhysicsShape2D`: type, radius, vertex range, two adjacency flags
/// and the two adjacent vertices.
const RECORD: usize = 40;
const MAX_SHAPES: usize = 1 << 16;

const CIRCLE: i32 = 0;
const CAPSULE: i32 = 1;
const POLYGON: i32 = 2;
const EDGES: i32 = 3;

#[derive(Clone, Debug, PartialEq)]
struct GroupShape {
    kind: i32,
    radius: f32,
    vertices: Vec<Vec2>,
    before: Option<Vec2>,
    after: Option<Vec2>,
}

impl GroupShape {
    fn new(kind: i32, radius: f32, vertices: Vec<Vec2>) -> Self {
        Self { kind, radius, vertices, before: None, after: None }
    }

    fn valid(&self) -> bool {
        self.radius.is_finite()
            && self.radius >= 0.0
            && self.vertices.iter().all(|v| v.is_finite())
            && match self.kind {
                CIRCLE => self.vertices.len() == 1,
                CAPSULE => self.vertices.len() == 2,
                POLYGON => (3..=8).contains(&self.vertices.len()),
                EDGES => self.vertices.len() >= 2,
                _ => false,
            }
    }
}

fn load(f: &Fields) -> Vec<GroupShape> {
    let vertices = points(props::field(f, "m_CustomShapes.m_Vertices"));
    let Some(M::Array(shapes)) = props::field(f, "m_CustomShapes.m_Shapes") else { return Vec::new() };
    shapes
        .iter()
        .filter_map(|s| {
            let M::Struct(s) = s else { return None };
            let start = usize::try_from(s.int("m_VertexStartIndex")?).ok()?;
            let count = usize::try_from(s.int("m_VertexCount")?).ok()?;
            let flag = |name: &str| s.int(name).unwrap_or(0) != 0 || s.bool(name).unwrap_or(false);
            Some(GroupShape {
                kind: i32::try_from(s.int("m_ShapeType")?).ok()?,
                radius: s.float("m_Radius").unwrap_or(0.0) as f32,
                vertices: vertices.get(start..start.checked_add(count)?)?.to_vec(),
                before: flag("m_UseAdjacentStart").then(|| v2(s, "m_AdjacentStart", Vec2::ZERO)),
                after: flag("m_UseAdjacentEnd").then(|| v2(s, "m_AdjacentEnd", Vec2::ZERO)),
            })
        })
        .collect()
}

fn store(e: &Engine, id: i32, shapes: &[GroupShape]) -> R<()> {
    if shapes.len() > MAX_SHAPES || shapes.iter().any(|s| !s.valid()) {
        return Err(host("invalid CustomCollider2D shape"));
    }
    let pair = |v: Vec2| M::Floats(v.to_array().to_vec());
    let mut start = 0;
    let mut records = Vec::with_capacity(shapes.len());
    let mut vertices = Vec::new();
    for s in shapes {
        records.push(M::Struct(Fields(vec![
            ("m_ShapeType".into(), M::Int(i64::from(s.kind))),
            ("m_Radius".into(), M::Float(f64::from(s.radius))),
            ("m_VertexStartIndex".into(), M::Int(start)),
            ("m_VertexCount".into(), M::Int(s.vertices.len() as i64)),
            ("m_UseAdjacentStart".into(), M::Int(i64::from(s.before.is_some()))),
            ("m_UseAdjacentEnd".into(), M::Int(i64::from(s.after.is_some()))),
            ("m_AdjacentStart".into(), pair(s.before.unwrap_or_default())),
            ("m_AdjacentEnd".into(), pair(s.after.unwrap_or_default())),
        ])));
        start += s.vertices.len() as i64;
        vertices.extend(s.vertices.iter().map(|&v| pair(v)));
    }
    props::update_fields(e, id, |f| {
        props::set_field(f, "m_CustomShapes.m_Shapes", M::Array(records));
        props::set_field(f, "m_CustomShapes.m_Vertices", M::Array(vertices));
    })
}

/// Primitives of a custom collider under `to` (`scale` applies to radii).
pub(super) fn custom_prims(f: &Fields, scale: f32, to: impl Fn(Vec2) -> Vec2) -> Vec<Prim> {
    let mut out = Vec::new();
    for s in load(f).into_iter().filter(GroupShape::valid) {
        let r = s.radius * scale;
        let v: Vec<Vec2> = s.vertices.iter().map(|&p| to(p)).collect();
        match s.kind {
            CIRCLE => out.push(Prim::Capsule(v[0], v[0], r)),
            CAPSULE => out.push(Prim::Capsule(v[0], v[1], r)),
            EDGES => out.extend(v.windows(2).map(|w| Prim::Capsule(w[0], w[1], r))),
            _ => {
                let poly = ccw(v);
                if r > 0.0 {
                    out.extend((0..poly.len()).map(|i| Prim::Capsule(poly[i], poly[(i + 1) % poly.len()], r)));
                }
                out.push(Prim::Poly(poly));
            }
        }
    }
    out
}

/// Position and angle of the frame collider shapes live in: the rigidbody's,
/// or the world for a static collider.
fn frame(e: &Engine, body: Option<i32>) -> R<(Vec2, f32)> {
    let Some(b) = body else { return Ok((Vec2::ZERO, 0.0)) };
    let w = e.world()?;
    let m = w.world_matrix(w.transform_of(w.owner(b)?)?)?;
    Ok((m.w_axis.truncate().truncate(), m.x_axis.y.atan2(m.x_axis.x)))
}

/// The collider's primitive shapes in its body frame.
fn shapes_of(e: &Engine, c: &Collider2) -> R<Vec<GroupShape>> {
    let (position, angle) = frame(e, c.body)?;
    let inverse = Vec2::from_angle(-angle);
    let local = |p: Vec2| inverse.rotate(p - position);
    let class = e.world()?.obj(c.id)?.class;
    let segment = |p: &Prim| match p {
        Prim::Capsule(a, b, r) => Some((*a, *b, *r)),
        Prim::Poly(_) => None,
    };
    if class == 68 {
        // One chain, stored as its consecutive segments.
        let segments: Vec<_> = c.prims.iter().filter_map(segment).collect();
        let Some(&(first, _, radius)) = segments.first() else { return Ok(Vec::new()) };
        let vertices = std::iter::once(first).chain(segments.iter().map(|s| s.1)).map(local).collect();
        return Ok(vec![GroupShape::new(EDGES, radius, vertices)]);
    }
    let rounded = if class == 61 { c.prims.iter().find_map(segment).map_or(0.0, |s| s.2) } else { 0.0 };
    Ok(c.prims
        .iter()
        .filter_map(|p| match p {
            Prim::Poly(v) => Some(GroupShape::new(POLYGON, rounded, v.iter().map(|&p| local(p)).collect())),
            // A rounded box is one polygon with a radius.
            Prim::Capsule(..) if class == 61 => None,
            Prim::Capsule(a, b, r) if a == b => Some(GroupShape::new(CIRCLE, *r, vec![local(*a)])),
            Prim::Capsule(a, b, r) => Some(GroupShape::new(CAPSULE, *r, vec![local(*a), local(*b)])),
        })
        .collect())
}

/// Elements `start..start + count` of `len`, rejecting ranges outside it.
fn range(a: &[Value], len: usize) -> R<std::ops::Range<usize>> {
    let (start, count) = (a[0].as_i32()?, a[1].as_i32()?);
    usize::try_from(start)
        .ok()
        .zip(usize::try_from(count).ok())
        .and_then(|(s, c)| Some(s..s.checked_add(c)?))
        .filter(|r| r.end <= len)
        .ok_or_else(|| host("physics shape range"))
}

fn write_group(e: &Engine, vm: &mut Runtime, state: &Value, shapes: &[GroupShape], frame: Option<(Vec2, f32)>) -> R<i32> {
    let lists = [get_field(vm, state, "m_Shapes")?, get_field(vm, state, "m_Vertices")?];
    write_lists(e, vm, &lists, shapes)?;
    let matrix = frame_matrix(e, vm, frame)?;
    put_fields(vm, state, &[("m_LocalToWorld", matrix)])?;
    Ok(shapes.len() as i32)
}

fn frame_matrix(e: &Engine, vm: &mut Runtime, frame: Option<(Vec2, f32)>) -> R<Value> {
    let (position, angle) = frame.unwrap_or_default();
    e.layouts.new_mat4(vm, glam::Mat4::from_rotation_translation(Quat::from_rotation_z(angle), position.extend(0.0)))
}

/// Fill a list of shapes and the list of their vertices.
fn write_lists(e: &Engine, vm: &mut Runtime, lists: &[Value], shapes: &[GroupShape]) -> R<()> {
    let mut records = Vec::with_capacity(shapes.len());
    let mut vertices = Vec::new();
    for s in shapes {
        let before = e.layouts.new_vec2(vm, s.before.unwrap_or_default())?;
        let after = e.layouts.new_vec2(vm, s.after.unwrap_or_default())?;
        records.push(make_struct(e, vm, SHAPE, &[
            ("m_ShapeType", Value::I32(s.kind)),
            ("m_Radius", Value::F32(s.radius)),
            ("m_VertexStartIndex", Value::I32(vertices.len() as i32)),
            ("m_VertexCount", Value::I32(s.vertices.len() as i32)),
            ("m_UseAdjacentStart", Value::I32(i32::from(s.before.is_some()))),
            ("m_UseAdjacentEnd", Value::I32(i32::from(s.after.is_some()))),
            ("m_AdjacentStart", before),
            ("m_AdjacentEnd", after),
        ])?);
        for &v in &s.vertices {
            vertices.push(e.layouts.new_vec2(vm, v)?);
        }
    }
    vm.list_assign(lists[0].as_object()?, records)?;
    vm.list_assign(lists[1].as_object()?, vertices)
}

fn read_group(e: &Engine, vm: &mut Runtime, state: &Value) -> R<Vec<GroupShape>> {
    let lists = [get_field(vm, state, "m_Shapes")?, get_field(vm, state, "m_Vertices")?];
    read_lists(e, vm, &lists)
}

/// Shapes and their vertices from two lists or spans.
fn read_lists(e: &Engine, vm: &mut Runtime, lists: &[Value]) -> R<Vec<GroupShape>> {
    use crate::native::bind::renamed6000::elements;
    let mut vertices = Vec::new();
    for v in elements(vm, &lists[1])? {
        vertices.push(e.layouts.vec2(vm, &v)?);
    }
    let mut out = Vec::new();
    for s in elements(vm, &lists[0])? {
        let int = |vm: &Runtime, name: &str| get_field(vm, &s, name)?.as_i32();
        let start = int(vm, "m_VertexStartIndex")?;
        let count = int(vm, "m_VertexCount")?;
        let adjacent = |vm: &mut Runtime, flag: &str, name: &str| -> R<Option<Vec2>> {
            if get_field(vm, &s, flag)?.as_i32()? == 0 {
                return Ok(None);
            }
            let v = get_field(vm, &s, name)?;
            Ok(Some(e.layouts.vec2(vm, &v)?))
        };
        out.push(GroupShape {
            kind: int(vm, "m_ShapeType")?,
            radius: f32_arg(&get_field(vm, &s, "m_Radius")?)?,
            vertices: vertices[range(&[Value::I32(start), Value::I32(count)], vertices.len())?].to_vec(),
            before: adjacent(vm, "m_UseAdjacentStart", "m_AdjacentStart")?,
            after: adjacent(vm, "m_UseAdjacentEnd", "m_AdjacentEnd")?,
        });
    }
    Ok(out)
}

/// `(shapes pointer, shape count, vertices pointer, vertex count)`.
fn read_native(vm: &mut Runtime, a: &[Value]) -> R<Vec<GroupShape>> {
    let count = |v: &Value| -> R<usize> {
        usize::try_from(v.as_i32()?).ok().filter(|&n| n <= MAX_SHAPES * 8).ok_or_else(|| host("physics shape count"))
    };
    let (shapes, vertices) = (count(&a[1])?, count(&a[3])?);
    let word = |b: &[u8], at: usize| <[u8; 4]>::try_from(&b[at..at + 4]).unwrap_or_default();
    let pair = |b: &[u8], at: usize| Vec2::new(f32::from_le_bytes(word(b, at)), f32::from_le_bytes(word(b, at + 4)));
    let bytes = if vertices == 0 { Vec::new() } else { vm.read_native(a[2].as_native_int()? as usize, vertices * 8)? };
    let points: Vec<Vec2> = bytes.chunks_exact(8).map(|b| pair(b, 0)).collect();
    let bytes = if shapes == 0 { Vec::new() } else { vm.read_native(a[0].as_native_int()? as usize, shapes * RECORD)? };
    bytes
        .chunks_exact(RECORD)
        .map(|b| {
            let int = |at| i32::from_le_bytes(word(b, at));
            let own = range(&[Value::I32(int(8)), Value::I32(int(12))], points.len())?;
            Ok(GroupShape {
                kind: int(0),
                radius: f32::from_le_bytes(word(b, 4)),
                vertices: points[own].to_vec(),
                before: (int(16) != 0).then(|| pair(b, 24)),
                after: (int(20) != 0).then(|| pair(b, 32)),
            })
        })
        .collect()
}

fn custom(e: &Engine, a: &[Value]) -> R<(i32, Vec<GroupShape>)> {
    let id = e.world()?.id(&a[0])?;
    let (f, _) = props::component_fields(e, id)?;
    Ok((id, load(&f)))
}

fn replace(e: &Engine, a: &[Value], source: Vec<GroupShape>, from: &Value, to: &Value) -> R<Option<Value>> {
    let (id, mut shapes) = custom(e, a)?;
    let source = &source[range(&[from.clone(), Value::I32(1)], source.len())?][0];
    let slot = range(&[to.clone(), Value::I32(1)], shapes.len())?;
    shapes[slot][0] = source.clone();
    store(e, id, &shapes)?;
    Ok(None)
}

pub(super) fn install(vm: &mut Runtime, e: &Shared) {
    const COLLIDER: &str = "UnityEngine.Collider2D";
    on(vm, e, COLLIDER, &["GetShapes_Internal"], 3, false, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        let cols = colliders(e)?;
        let Some(c) = cols.iter().find(|c| c.id == id) else {
            return Ok(Some(Value::I32(write_group(e, vm, &a[1], &[], None)?)));
        };
        let shapes = shapes_of(e, c)?;
        let picked = &shapes[range(&a[2..], shapes.len())?];
        let frame = frame(e, c.body)?;
        Ok(Some(Value::I32(write_group(e, vm, &a[1], picked, Some(frame))?)))
    });
    on(vm, e, RB, &["GetShapes_Internal"], 1, false, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        let mut shapes = Vec::new();
        for c in colliders(e)?.iter().filter(|c| c.body == Some(id)) {
            shapes.extend(shapes_of(e, c)?);
        }
        let frame = frame(e, Some(id))?;
        Ok(Some(Value::I32(write_group(e, vm, &a[1], &shapes, Some(frame))?)))
    });
    // 6000.5 passes the two lists and the matrix of the group separately.
    on(vm, e, COLLIDER, &["GetShapes_Internal"], 5, false, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        let cols = colliders(e)?;
        let (shapes, frame) = match cols.iter().find(|c| c.id == id) {
            Some(c) => {
                let shapes = shapes_of(e, c)?;
                (shapes[range(&a[4..], shapes.len())?].to_vec(), Some(frame(e, c.body)?))
            }
            None => (Vec::new(), None),
        };
        write_lists(e, vm, &a[1..3], &shapes)?;
        let matrix = frame_matrix(e, vm, frame)?;
        crate::native::math::put(vm, &a[3], matrix)?;
        Ok(Some(Value::I32(shapes.len() as i32)))
    });
    on(vm, e, RB, &["GetShapes_Internal"], 3, false, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        let mut shapes = Vec::new();
        for c in colliders(e)?.iter().filter(|c| c.body == Some(id)) {
            shapes.extend(shapes_of(e, c)?);
        }
        write_lists(e, vm, &a[1..3], &shapes)?;
        let frame = frame(e, Some(id))?;
        let matrix = frame_matrix(e, vm, Some(frame))?;
        crate::native::math::put(vm, &a[3], matrix)?;
        Ok(Some(Value::I32(shapes.len() as i32)))
    });
    on(vm, e, CUSTOM, &["GetCustomShapes_Internal"], 5, false, |e, vm, a| {
        let (id, shapes) = custom(e, a)?;
        let picked = &shapes[range(&a[4..], shapes.len())?];
        write_lists(e, vm, &a[1..3], picked)?;
        let m = { let w = e.world()?; w.world_matrix(w.transform_of(w.owner(id)?)?)? };
        let m = e.layouts.new_mat4(vm, m)?;
        crate::native::math::put(vm, &a[3], m)?;
        Ok(Some(Value::I32(picked.len() as i32)))
    });
    on(vm, e, CUSTOM, &["SetCustomShapesAll_Internal"], 2, false, |e, vm, a| {
        let shapes = read_lists(e, vm, &a[1..3])?;
        store(e, custom(e, a)?.0, &shapes)?;
        Ok(None)
    });
    on(vm, e, CUSTOM, &["SetCustomShape_Internal"], 4, false, |e, vm, a| {
        let source = read_lists(e, vm, &a[1..3])?;
        replace(e, a, source, &a[3], &a[4])
    });
    on(vm, e, COLLIDER, &["get_shapeCount"], 0, false, |e, _, a| {
        let id = e.world()?.id(&a[0])?;
        let cols = colliders(e)?;
        let n = cols.iter().find(|c| c.id == id).map(|c| shapes_of(e, c)).transpose()?.map_or(0, |s| s.len());
        Ok(Some(Value::I32(n as i32)))
    });
    on(vm, e, CUSTOM, &["get_customShapeCount"], 0, false, |e, _, a| Ok(Some(Value::I32(custom(e, a)?.1.len() as i32))));
    on(vm, e, CUSTOM, &["get_customVertexCount"], 0, false, |e, _, a| {
        Ok(Some(Value::I32(custom(e, a)?.1.iter().map(|s| s.vertices.len()).sum::<usize>() as i32)))
    });
    on(vm, e, CUSTOM, &["GetCustomShapes_Internal"], 3, false, |e, vm, a| {
        let (id, shapes) = custom(e, a)?;
        let picked = &shapes[range(&a[2..], shapes.len())?];
        let m = { let w = e.world()?; w.world_matrix(w.transform_of(w.owner(id)?)?)? };
        let n = write_group(e, vm, &a[1], picked, None)?;
        let m = e.layouts.new_mat4(vm, m)?;
        put_fields(vm, &a[1], &[("m_LocalToWorld", m)])?;
        Ok(Some(Value::I32(n)))
    });
    on(vm, e, CUSTOM, &["GetCustomShapesNative_Internal"], 4, false, |e, vm, a| {
        let (_, shapes) = custom(e, a)?;
        let limit = |v: &Value| Ok::<_, crysirror_dotnet::clr::Error>(v.as_i32()?.max(0) as usize);
        let (max_shapes, max_vertices) = (limit(&a[2])?, limit(&a[4])?);
        let (mut records, mut vertices, mut start, mut written) = (Vec::new(), Vec::new(), 0usize, 0);
        for s in shapes.iter().take(max_shapes) {
            if start + s.vertices.len() > max_vertices {
                break;
            }
            for v in [s.kind, s.radius.to_bits() as i32, start as i32, s.vertices.len() as i32, i32::from(s.before.is_some()), i32::from(s.after.is_some())] {
                records.extend(v.to_le_bytes());
            }
            for v in [s.before, s.after].into_iter().flat_map(|v| v.unwrap_or_default().to_array()) {
                records.extend(v.to_le_bytes());
            }
            vertices.extend(s.vertices.iter().flat_map(|v| v.to_array()).flat_map(f32::to_le_bytes));
            start += s.vertices.len();
            written += 1;
        }
        if written > 0 {
            vm.write_native(a[1].as_native_int()? as usize, &records)?;
            vm.write_native(a[3].as_native_int()? as usize, &vertices)?;
        }
        Ok(Some(Value::I32(written)))
    });
    on(vm, e, CUSTOM, &["SetCustomShapesAll_Internal"], 1, false, |e, vm, a| {
        let shapes = read_group(e, vm, &a[1])?;
        store(e, custom(e, a)?.0, &shapes)?;
        Ok(None)
    });
    on(vm, e, CUSTOM, &["SetCustomShapesNative_Internal"], 4, false, |e, vm, a| {
        let shapes = read_native(vm, &a[1..])?;
        store(e, custom(e, a)?.0, &shapes)?;
        Ok(None)
    });
    on(vm, e, CUSTOM, &["SetCustomShape_Internal"], 3, false, |e, vm, a| {
        let source = read_group(e, vm, &a[1])?;
        replace(e, a, source, &a[2], &a[3])
    });
    on(vm, e, CUSTOM, &["SetCustomShapeNative_Internal"], 6, false, |e, vm, a| {
        let source = read_native(vm, &a[1..])?;
        replace(e, a, source, &a[5], &a[6])
    });
    on(vm, e, CUSTOM, &["ClearCustomShapes_Internal"], 2, false, |e, _, a| {
        let (id, mut shapes) = custom(e, a)?;
        let gone = range(&a[1..], shapes.len())?;
        shapes.drain(gone);
        store(e, id, &shapes)?;
        Ok(None)
    });
    on(vm, e, CUSTOM, &["ClearCustomShapes"], 0, false, |e, _, a| {
        store(e, custom(e, a)?.0, &[])?;
        Ok(None)
    });
}
