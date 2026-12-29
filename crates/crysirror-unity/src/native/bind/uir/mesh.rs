// SPDX-License-Identifier: MPL-2.0
//! Native mesh generation of 2022.3: rectangles, borders and vector images
//! (`MeshBuilderNative`), and the vertex conversion jobs (`JobProcessor`).
//! Shapes follow the managed tessellator of 2021.3. A rounded corner is one
//! quad whose vertices carry their position in the corner's unit circles.
use super::{uir, vertex::Entry};
use crate::native::{
    Engine, R, Shared,
    bind::{on, physics::{member, named}},
    host,
    math::{deref, f32_arg, put},
};
use crysirror_dotnet::clr::{Runtime, Value};
use glam::{Mat4, Vec2, Vec3, Vec4};

/// `Vertex` of a release: position, tint and uv at 16, then
/// - 2022.1: pages, ids, flags, opacity/colour pages, circle, texture id;
/// - 2022.2: pages, ids, flags, opacity/colour pages, setting index, circle,
///   texture id;
/// - 6000.3: the same after a layout coordinate;
/// - 6000.7: layout coordinate, eight 16-bit values (see `vertex.rs`), circle.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Shape {
    Short,
    Split,
    Layout,
    Packed,
}

const UV_AT: usize = 16;
/// 6000.7.
const CLIP_AT: usize = 32;

struct Slots {
    pages: usize,
    ids: usize,
    flags: usize,
    opacity: usize,
    setting: usize,
    circle: usize,
    texture: usize,
}

impl Shape {
    fn of(e: &Engine, vm: &mut Runtime) -> R<Self> {
        if let Some(shape) = uir(e)?.shape {
            return Ok(shape);
        }
        let ty = e.managed_type(vm, "UnityEngine.UIElements.Vertex")?;
        let mut shape = Self::Short;
        for f in vm.instance_fields(&ty)? {
            match vm.assembly(f.assembly)?.field(f.token)?.name.as_str() {
                "settingIndex" if shape == Self::Short => shape = Self::Split,
                "layoutUV" => shape = Self::Layout,
                "clipRectId" => {
                    shape = Self::Packed;
                    break;
                }
                _ => {}
            }
        }
        uir(e)?.shape = Some(shape);
        Ok(shape)
    }

    fn stride(self) -> usize {
        match self {
            Self::Short => 60,
            Self::Layout => 72,
            Self::Split | Self::Packed => 64,
        }
    }

    fn slots(self) -> Slots {
        let at = if self == Self::Layout { 32 } else { 24 };
        // Without an index of its own a gradient takes the colour page.
        let (setting, circle) = if self == Self::Short { (at + 14, at + 16) } else { (at + 16, at + 20) };
        Slots { pages: at, ids: at + 4, flags: at + 8, opacity: at + 12, setting, circle, texture: circle + 16 }
    }
}

const UNUSED_ARC: f32 = -9999.9;
const BUILDER: &str = "UnityEngine.UIElements.MeshBuilderNative";
const JOBS: &str = "UnityEngine.UIElements.UIR.JobProcessor";

#[derive(Clone, Copy, Debug)]
pub(super) struct Point {
    pub p: Vec2,
    uv: Vec2,
    pub tint: Vec4,
    /// Outer and inner circle positions.
    arc: Option<Vec4>,
    page: Option<Entry>,
    setting: [u8; 4],
}

impl Point {
    pub fn new(p: Vec2, tint: Vec4) -> Self {
        Self { p, uv: Vec2::ZERO, tint, arc: None, page: None, setting: [0; 4] }
    }

    fn lerp(&self, o: &Self, t: f32) -> Self {
        Self { p: self.p.lerp(o.p, t), uv: self.uv.lerp(o.uv, t), tint: self.tint.lerp(o.tint, t), arc: self.arc.zip(o.arc).map(|(a, b)| a.lerp(b, t)), ..*self }
    }
}

#[derive(Default)]
pub(super) struct Mesh {
    points: Vec<Point>,
    indices: Vec<u32>,
}

pub(super) fn cut(polygon: Vec<Point>, inside: impl Fn(Vec2) -> f32) -> Vec<Point> {
    let mut out = Vec::with_capacity(polygon.len() + 1);
    for (i, a) in polygon.iter().enumerate() {
        let b = &polygon[(i + 1) % polygon.len()];
        let (da, db) = (inside(a.p), inside(b.p));
        if da >= 0. {
            out.push(*a);
        }
        if (da >= 0.) != (db >= 0.) {
            out.push(a.lerp(b, da / (da - db)));
        }
    }
    out
}

fn cut_rect(polygon: Vec<Point>, [x0, y0, x1, y1]: [f32; 4]) -> Vec<Point> {
    let polygon = cut(polygon, |p| p.x - x0);
    let polygon = cut(polygon, |p| x1 - p.x);
    let polygon = cut(polygon, |p| p.y - y0);
    cut(polygon, |p| y1 - p.y)
}

/// Clockwise corners (y down) of a rectangle given by two opposite corners.
fn quad(a: Vec2, b: Vec2, tint: Vec4) -> Vec<Point> {
    let (l, h) = (a.min(b), a.max(b));
    [l, Vec2::new(h.x, l.y), h, Vec2::new(l.x, h.y)].map(|p| Point::new(p, tint)).to_vec()
}

impl Mesh {
    /// Add a convex polygon as clockwise triangles.
    pub(super) fn polygon(&mut self, mut polygon: Vec<Point>) {
        if polygon.len() < 3 {
            return;
        }
        let doubled: f32 = (0..polygon.len()).map(|i| polygon[i].p.perp_dot(polygon[(i + 1) % polygon.len()].p)).sum();
        if doubled.abs() < 1e-9 {
            return;
        }
        if doubled < 0. {
            polygon.reverse();
        }
        let base = self.points.len() as u32;
        // Clipping leaves points on straight edges; their triangles are empty.
        let first = polygon[0].p;
        let solid = |i: &usize| (polygon[*i].p - first).perp_dot(polygon[i + 1].p - first) > 1e-6;
        self.indices.extend((1..polygon.len() - 1).filter(solid).flat_map(|i| [base, base + i as u32, base + i as u32 + 1]));
        self.points.extend(polygon);
    }

    #[cfg(test)]
    pub(super) fn triangles(&self) -> impl Iterator<Item = [Point; 3]> + '_ {
        self.indices.chunks_exact(3).map(|t| [0, 1, 2].map(|i| self.points[t[i] as usize]))
    }

    pub(super) fn from_path(mesh: crysirror_image::path_mesh::PathMesh, tint: Vec4) -> Self {
        Self { points: mesh.points.into_iter().map(|p| Point::new(p.into(), tint)).collect(), indices: mesh.indices }
    }

    pub(super) fn map_uv(&mut self, uv: impl Fn(Vec2) -> Vec2) {
        for point in &mut self.points {
            point.uv = uv(point.p);
        }
    }

    /// Store the mesh for the managed caller, which copies it this frame.
    pub(super) fn publish(&self, e: &Engine, vm: &mut Runtime, z: f32, out: &Value) -> R<()> {
        const INTERFACE: &str = "UnityEngine.UIElements.MeshWriteDataInterface";
        if self.points.len() > 0xffff {
            e.warn("a UI Toolkit shape exceeds 65535 vertices and is not drawn");
        }
        let empty = self.indices.is_empty() || self.points.len() > 0xffff;
        let mut pointers = [0isize; 2];
        let mut counts = [0i32; 2];
        if !empty {
            let shape = Shape::of(e, vm)?;
            let mut vertices = vec![0; self.points.len() * shape.stride()];
            for (v, out) in self.points.iter().zip(vertices.chunks_exact_mut(shape.stride())) {
                encode(v, z, shape, out);
            }
            let indices: Vec<u8> = self.indices.iter().flat_map(|&i| (i as u16).to_le_bytes()).collect();
            for (slot, bytes) in [&vertices, &indices].into_iter().enumerate() {
                let address = vm.allocate_domain_storage(bytes.len(), 16)?;
                uir(e)?.scratch.push(address);
                vm.write_native(address, bytes)?;
                pointers[slot] = address as isize;
            }
            counts = [self.points.len() as i32, self.indices.len() as i32];
        }
        let value = named(e, vm, INTERFACE, &[
            ("vertices", Value::NativeInt(pointers[0])),
            ("indices", Value::NativeInt(pointers[1])),
            ("vertexCount", Value::I32(counts[0])),
            ("indexCount", Value::I32(counts[1])),
        ])?;
        put(vm, out, value)
    }
}

fn encode(v: &Point, z: f32, shape: Shape, out: &mut [u8]) {
    put_floats(out, 0, &[v.p.x, v.p.y, z]);
    let tint = (v.tint.clamp(Vec4::ZERO, Vec4::ONE) * 255.).round().to_array().map(|c| c as u8);
    out[12..16].copy_from_slice(&tint);
    put_floats(out, UV_AT, &[v.uv.x, v.uv.y]);
    if shape == Shape::Packed {
        let mut put = |slot: usize, value: u16| out[CLIP_AT + 2 * slot..CLIP_AT + 2 * slot + 2].copy_from_slice(&value.to_le_bytes());
        if let Some(entry) = v.page {
            put(2, entry.index() as u16);
        }
        put(4, u16::from(v.arc.is_some()) << 3 | u16::from(v.page.is_some()) << 4);
        put(6, u16::from_be_bytes([v.setting[0], v.setting[1]]));
        put_floats(out, 48, &v.arc.unwrap_or_default().to_array());
        return;
    }
    let at = shape.slots();
    put_floats(out, at.circle, &v.arc.unwrap_or_default().to_array());
    out[at.flags + 2] = v.arc.is_some().into();
    if let Some(Entry::At(page, id)) = v.page {
        out[at.flags + 3] = 1;
        out[at.ids + 3] = id;
        out[at.opacity + 2..at.opacity + 4].copy_from_slice(&page);
    }
    if shape != Shape::Short {
        out[at.setting..at.setting + 4].copy_from_slice(&v.setting);
    } else if v.page.is_none() {
        out[at.setting..at.setting + 2].copy_from_slice(&v.setting[..2]);
    }
}

pub(super) struct Params<'a> {
    e: &'a Engine,
    value: Value,
}

impl Params<'_> {
    fn field(&self, vm: &Runtime, name: &str) -> R<Value> {
        member(vm, &self.value, name)
    }
    /// x, y, width, height.
    pub(super) fn rect(&self, vm: &mut Runtime, name: &str) -> R<[f32; 4]> {
        let v = self.field(vm, name)?;
        self.e.layouts.rect(vm, &v)
    }
    pub(super) fn vec2(&self, vm: &mut Runtime, name: &str) -> R<Vec2> {
        let v = self.field(vm, name)?;
        self.e.layouts.vec2(vm, &v)
    }
    fn has(&self, vm: &Runtime, name: &str) -> R<bool> {
        let Value::Struct(s) = &self.value else { return Ok(false) };
        for (field, _) in &s.fields {
            if vm.assembly(field.assembly)?.field(field.token)?.name == name {
                return Ok(true);
            }
        }
        Ok(false)
    }
    fn vec4(&self, vm: &mut Runtime, name: &str) -> R<Vec4> {
        let v = self.field(vm, name)?;
        self.e.layouts.vec4(vm, &v)
    }
    pub(super) fn color(&self, vm: &mut Runtime, name: &str) -> R<Vec4> {
        let v = self.field(vm, name)?;
        Ok(self.e.layouts.color(vm, &v)?.into())
    }
    /// `<name>Page`, or `<name>Id` from 6000.7 on.
    fn page(&self, vm: &mut Runtime, name: &str) -> R<Option<Entry>> {
        let page = format!("{name}Page");
        let v = if self.has(vm, &page)? { self.field(vm, &page)? } else { self.field(vm, &format!("{name}Id"))? };
        color_page(self.e, vm, &v)
    }
    pub(super) fn float(&self, vm: &Runtime, name: &str) -> R<f32> {
        f32_arg(&self.field(vm, name)?)
    }
    pub(super) fn int(&self, vm: &Runtime, name: &str) -> R<f32> {
        Ok(self.field(vm, name)?.as_i32()? as f32)
    }
    /// Top left, top right, bottom right, bottom left.
    pub(super) fn radii(&self, vm: &mut Runtime, half: Vec2) -> R<[Vec2; 4]> {
        let mut out = [Vec2::ZERO; 4];
        for (r, name) in out.iter_mut().zip(["topLeftRadius", "topRightRadius", "bottomRightRadius", "bottomLeftRadius"]) {
            *r = self.vec2(vm, name)?.clamp(Vec2::ZERO, half);
        }
        Ok(out)
    }
}

fn color_page(e: &Engine, vm: &mut Runtime, value: &Value) -> R<Option<Entry>> {
    if member(vm, value, "isValid")?.as_i32()? == 0 {
        return Ok(None);
    }
    if (Params { e, value: value.clone() }).has(vm, "id")? {
        return Ok(Some(Entry::Id(member(vm, value, "id")?.as_i32()? as u16)));
    }
    let page = member(vm, value, "pageAndID")?;
    let c = e.layouts.read(vm, "UnityEngine.Color32", &page)?;
    Ok(Some(Entry::At([c[0] as u8, c[1] as u8], c[2] as u8)))
}

/// Corner origins and the inward direction of each corner, in radius order.
fn corners([x, y, w, h]: [f32; 4]) -> [(Vec2, Vec2); 4] {
    [
        (Vec2::new(x, y), Vec2::new(1., 1.)),
        (Vec2::new(x + w, y), Vec2::new(-1., 1.)),
        (Vec2::new(x + w, y + h), Vec2::new(-1., -1.)),
        (Vec2::new(x, y + h), Vec2::new(1., -1.)),
    ]
}

/// A filled rectangle with elliptical corners.
fn rounded(rect: [f32; 4], radii: [Vec2; 4], tint: Vec4) -> Vec<Vec<Point>> {
    let [x, y, w, h] = rect;
    let (lo, hi) = (Vec2::new(x, y), Vec2::new(x + w, y + h));
    if radii.iter().all(|r| r.x < 1e-3 || r.y < 1e-3) {
        return vec![quad(lo, hi, tint)];
    }
    let mut out = Vec::new();
    for ((origin, inward), radius) in corners(rect).into_iter().zip(radii) {
        if radius.x < 1e-3 || radius.y < 1e-3 {
            continue;
        }
        let center = origin + inward * radius;
        let mut corner = quad(origin, center, tint);
        for v in &mut corner {
            let c = (v.p - center) / radius;
            v.arc = Some(Vec4::new(c.x, c.y, UNUSED_ARC, UNUSED_ARC));
        }
        out.push(corner);
    }
    // Rows between the corner heights; each spans what the corners leave.
    let mut heights = vec![lo.y, lo.y + radii[0].y, lo.y + radii[1].y, hi.y - radii[2].y, hi.y - radii[3].y, hi.y];
    heights.sort_by(f32::total_cmp);
    for row in heights.windows(2).filter(|r| r[1] - r[0] > 1e-6) {
        let middle = (row[0] + row[1]) * 0.5;
        let cut = |top: Vec2, bottom: Vec2| {
            let from_top = if middle < lo.y + top.y { top.x } else { 0. };
            let from_bottom = if middle > hi.y - bottom.y { bottom.x } else { 0. };
            from_top.max(from_bottom)
        };
        let (left, right) = (cut(radii[0], radii[3]), cut(radii[1], radii[2]));
        out.push(quad(Vec2::new(lo.x + left, row[0]), Vec2::new(hi.x - right, row[1]), tint));
    }
    out
}

fn area_of(p: &Params, vm: &mut Runtime) -> R<[f32; 4]> {
    let [x, y, w, h] = p.rect(vm, "rect")?;
    // Left, top, right, bottom: pulls a background under opaque borders.
    // The first 2022.2 releases have none.
    let inset = if p.has(vm, "rectInset")? { p.vec4(vm, "rectInset")? } else { Vec4::ZERO };
    Ok([x + inset.x, y + inset.y, (w - inset.x - inset.z).max(0.), (h - inset.y - inset.w).max(0.)])
}

fn solid_rect(p: &Params, vm: &mut Runtime) -> R<Mesh> {
    let rect = area_of(p, vm)?;
    let tint = p.color(vm, "color")?;
    let page = p.page(vm, "color")?;
    let radii = p.radii(vm, Vec2::new(rect[2], rect[3]) * 0.5)?;
    let mut mesh = Mesh::default();
    for mut polygon in rounded(rect, radii, tint) {
        for v in &mut polygon {
            v.page = page;
        }
        mesh.polygon(polygon);
    }
    Ok(mesh)
}

fn textured_rect(p: &Params, vm: &mut Runtime) -> R<Mesh> {
    let slices = [p.int(vm, "leftSlice")?, p.int(vm, "topSlice")?, p.int(vm, "rightSlice")?, p.int(vm, "bottomSlice")?].map(|s| s.max(0.));
    let rect = area_of(p, vm)?;
    let [x, y, w, h] = rect;
    let uv = p.rect(vm, "uv")?;
    // The part of an atlas that holds the image; later releases remap when
    // the mesh is converted.
    let region = if p.has(vm, "uvRegion")? { p.rect(vm, "uvRegion")? } else { [0., 0., 1., 1.] };
    // 6000.7: a packed sprite gives the coordinate of each corner.
    let corners = if p.has(vm, "uvCornersValid")? && p.int(vm, "uvCornersValid")? != 0. {
        Some([p.vec2(vm, "uvTopLeft")?, p.vec2(vm, "uvTopRight")?, p.vec2(vm, "uvBottomRight")?, p.vec2(vm, "uvBottomLeft")?])
    } else {
        None
    };
    let tint = p.color(vm, "color")?;
    let page = p.page(vm, "color")?;
    let place = |uv: Vec2| Vec2::new(region[0] + uv.x * region[2], region[1] + uv.y * region[3]);
    let mut mesh = Mesh::default();
    if slices.iter().any(|&s| s > 0.) {
        let texture = p.vec2(vm, "textureSize")?;
        if texture.x <= 0. || texture.y <= 0. {
            return Ok(mesh);
        }
        let scale = p.float(vm, "sliceScale")?.max(0.01);
        let density = p.float(vm, "texturePixelsPerPoint")?;
        let density = if density > 0. { density } else { 1. };
        let columns = axis(x, w, slices[0], slices[2], scale, density / texture.x, uv[0], uv[2]);
        // Texture rows run upwards.
        let rows = axis(y, h, slices[1], slices[3], scale, density / texture.y, uv[1] + uv[3], -uv[3]);
        for r in 0..3 {
            for c in 0..3 {
                let mut cell = quad(Vec2::new(columns[c].0, rows[r].0), Vec2::new(columns[c + 1].0, rows[r + 1].0), tint);
                for (v, (i, j)) in cell.iter_mut().zip([(0, 0), (1, 0), (1, 1), (0, 1)]) {
                    v.uv = place(Vec2::new(columns[c + i].1, rows[r + j].1));
                    v.page = page;
                }
                mesh.polygon(cell);
            }
        }
        return Ok(mesh);
    }
    // A repeated background draws one tile of the rounded outline.
    let whole = if p.has(vm, "backgroundRepeatRect")? { p.rect(vm, "backgroundRepeatRect")? } else { [0.; 4] };
    let outline = if whole[2] > 0. && whole[3] > 0. { whole } else { rect };
    let radii = p.radii(vm, Vec2::new(outline[2], outline[3]) * 0.5)?;
    if w <= 0. || h <= 0. {
        return Ok(mesh);
    }
    for polygon in rounded(outline, radii, tint) {
        let mut polygon = if outline == rect { polygon } else { cut_rect(polygon, [x, y, x + w, y + h]) };
        for v in &mut polygon {
            let at = Vec2::new((v.p.x - x) / w, 1. - (v.p.y - y) / h);
            v.uv = match corners {
                Some([tl, tr, br, bl]) => bl.lerp(br, at.x).lerp(tl.lerp(tr, at.x), at.y),
                None => place(Vec2::new(uv[0] + at.x * uv[2], uv[1] + at.y * uv[3])),
            };
            v.page = page;
        }
        mesh.polygon(polygon);
    }
    Ok(mesh)
}

/// The four (position, coordinate) lines of a sliced axis. Slices that do
/// not fit shrink together.
fn axis(start: f32, size: f32, near: f32, far: f32, scale: f32, texel: f32, uv: f32, uv_size: f32) -> [(f32, f32); 4] {
    let (mut a, mut b) = (near * scale, far * scale);
    if a + b > size && a + b > 0. {
        let fit = size / (a + b);
        (a, b) = (a * fit, b * fit);
    }
    let sign = uv_size.signum();
    let (ua, ub) = ((near * texel).clamp(0., 1.) * sign, (far * texel).clamp(0., 1.) * sign);
    [(start, uv), (start + a, uv + ua), (start + size - b, uv + uv_size - ub), (start + size, uv + uv_size)]
}

struct Side {
    width: f32,
    tint: Vec4,
    page: Option<Entry>,
}

fn border(rect: [f32; 4], radii: [Vec2; 4], sides: [Side; 4]) -> Mesh {
    let [x, y, w, h] = rect;
    let mut mesh = Mesh::default();
    let mut add = |mut polygon: Vec<Point>, side: &Side| {
        for v in &mut polygon {
            v.tint = side.tint;
            v.page = side.page;
        }
        mesh.polygon(polygon);
    };
    let [left, top, right, bottom] = &sides;
    // The (vertical, horizontal) sides that meet at each corner.
    let meeting = [(left, top), (right, top), (right, bottom), (left, bottom)];
    let boxes: [Vec2; 4] = std::array::from_fn(|i| radii[i].max(Vec2::new(meeting[i].0.width, meeting[i].1.width)));
    let (lo, hi) = (Vec2::new(x, y), Vec2::new(x + w, y + h));
    let straight = [
        (Vec2::new(lo.x, lo.y + boxes[0].y), Vec2::new(lo.x + left.width, hi.y - boxes[3].y), left),
        (Vec2::new(lo.x + boxes[0].x, lo.y), Vec2::new(hi.x - boxes[1].x, lo.y + top.width), top),
        (Vec2::new(hi.x - right.width, lo.y + boxes[1].y), Vec2::new(hi.x, hi.y - boxes[2].y), right),
        (Vec2::new(lo.x + boxes[3].x, hi.y - bottom.width), Vec2::new(hi.x - boxes[2].x, hi.y), bottom),
    ];
    for (a, b, side) in straight {
        if side.width > 0. && b.x - a.x > 1e-6 && b.y - a.y > 1e-6 {
            add(quad(a, b, side.tint), side);
        }
    }
    for (i, (origin, inward)) in corners(rect).into_iter().enumerate() {
        let (vertical, horizontal) = meeting[i];
        let width = Vec2::new(vertical.width, horizontal.width);
        if width.x <= 0. && width.y <= 0. {
            continue;
        }
        let radius = if radii[i].min_element() < 1e-3 { Vec2::ZERO } else { radii[i] };
        let inner = radius - width;
        let far = radius.max(width);
        // Corner-local pieces: x and y grow into the rectangle.
        let mut pieces = Vec::new();
        if inner.min_element() > 1e-3 {
            pieces.push((quad(Vec2::ZERO, radius, Vec4::ZERO), true));
        } else {
            let across = quad(Vec2::ZERO, Vec2::new(far.x, width.y), Vec4::ZERO);
            let down = quad(Vec2::new(0., width.y), Vec2::new(width.x, far.y), Vec4::ZERO);
            pieces.extend([(across, false), (down, false)]);
        }
        for (piece, ring) in pieces {
            // The rounded part, then what lies beyond it on either axis.
            let parts = if radius == Vec2::ZERO {
                vec![(piece, false)]
            } else {
                let beyond = cut(piece.clone(), |p| p.x - radius.x);
                let within = cut(piece, |p| radius.x - p.x);
                vec![(beyond, false), (cut(within.clone(), |p| p.y - radius.y), false), (cut(within, |p| radius.y - p.y), true)]
            };
            for (part, arc) in parts {
                for (side, sign) in [(horizontal, 1.), (vertical, -1.)] {
                    // The sides meet on the line to the inner corner.
                    let mut polygon = cut(part.clone(), |p| sign * (p.x * width.y - p.y * width.x));
                    if side.width <= 0. {
                        continue;
                    }
                    for v in &mut polygon {
                        if arc {
                            let c = (v.p - radius) / radius;
                            let n = if ring { (v.p - radius) / inner } else { Vec2::splat(UNUSED_ARC) };
                            v.arc = Some(Vec4::new(c.x, c.y, n.x, n.y));
                        }
                        v.p = origin + inward * v.p;
                    }
                    add(polygon, side);
                }
            }
        }
    }
    mesh
}

/// `VectorImage` geometry: position, tint, uv and gradient setting.
fn vector_mesh(e: &Engine, vm: &mut Runtime, vertices: &Value, indices: &Value, tint: Vec4) -> R<(Vec<Point>, Vec<u32>)> {
    let shape = Shape::of(e, vm)?;
    let mut points = Vec::new();
    for v in vm.array_values(vertices)? {
        let position = member(vm, &v, "position")?;
        let position = e.layouts.vec3(vm, &position)?;
        let color = member(vm, &v, "tint")?;
        let color = Vec4::from_slice(&e.layouts.read(vm, "UnityEngine.Color32", &color)?) / 255.;
        let uv = member(vm, &v, "uv")?;
        let mut point = Point::new(position.truncate(), color * tint);
        point.uv = e.layouts.vec2(vm, &uv)?;
        let flags = member(vm, &v, "flags")?;
        let arc = if shape == Shape::Packed {
            let setting = member(vm, &v, "svgGradientIndex")?.as_i32()? as u16;
            point.setting[..2].copy_from_slice(&setting.to_be_bytes());
            flags.as_i32()? & 8 != 0
        } else {
            let setting = member(vm, &v, "settingIndex")?;
            let setting = e.layouts.read(vm, "UnityEngine.Color32", &setting)?;
            point.setting = std::array::from_fn(|i| setting[i] as u8);
            e.layouts.read(vm, "UnityEngine.Color32", &flags)?[2] != 0.
        };
        if arc {
            let circle = member(vm, &v, "circle")?;
            point.arc = Some(e.layouts.vec4(vm, &circle)?);
        }
        points.push(point);
    }
    let mut list = Vec::new();
    for i in vm.array_values(indices)? {
        let i = i.as_i32()? as u32 & 0xffff;
        if i as usize >= points.len() {
            return Err(host("vector image index outside its vertices"));
        }
        list.push(i);
    }
    Ok((points, list))
}

/// ScaleMode: StretchToFill, ScaleAndCrop, ScaleToFit.
fn stretch(points: &mut [Point], size: Vec2, target: [f32; 4], uv: [f32; 4], mode: i32) -> bool {
    let part = Vec2::new(uv[2], uv[3]) * size;
    let (origin, extent) = (Vec2::new(target[0], target[1]), Vec2::new(target[2], target[3]));
    if part.min_element() <= 0. {
        return false;
    }
    let mut scale = extent / part;
    match mode {
        0 => {}
        1 => scale = Vec2::splat(scale.max_element()),
        _ => scale = Vec2::splat(scale.min_element()),
    }
    let centered = origin + (extent - part * scale) * 0.5;
    for v in points {
        v.p = centered + (v.p - Vec2::new(uv[0], uv[1]) * size) * scale;
    }
    // Cropped images and image parts reach outside the target.
    mode == 1 || uv != [0., 0., 1., 1.]
}

fn depth(a: &[Value]) -> R<f32> {
    if a.len() == 3 { f32_arg(&a[1]) } else { Ok(0.) }
}

pub(super) fn install(vm: &mut Runtime, e: &Shared) {
    if !e.since(2022, 1) {
        return;
    }
    // The depth is an operand before 6000.2.
    for arity in [2, 3] {
    on(vm, e, BUILDER, &["MakeSolidRect_Injected"], arity, true, |e, vm, a| {
        let p = Params { e, value: deref(vm, &a[0])? };
        solid_rect(&p, vm)?.publish(e, vm, depth(a)?, &a[a.len() - 1])?;
        Ok(None)
    });
    on(vm, e, BUILDER, &["MakeTexturedRect_Injected"], arity, true, |e, vm, a| {
        let p = Params { e, value: deref(vm, &a[0])? };
        textured_rect(&p, vm)?.publish(e, vm, depth(a)?, &a[a.len() - 1])?;
        Ok(None)
    });
    on(vm, e, BUILDER, &["MakeBorder_Injected"], arity, true, |e, vm, a| {
        let p = Params { e, value: deref(vm, &a[0])? };
        let rect = p.rect(vm, "rect")?;
        let mut sides = Vec::new();
        for (name, extent, opposite) in [("left", rect[2], "right"), ("top", rect[3], "bottom"), ("right", rect[2], "left"), ("bottom", rect[3], "top")] {
            let width = p.float(vm, &format!("{name}Width"))?.max(0.);
            let both = width + p.float(vm, &format!("{opposite}Width"))?.max(0.);
            sides.push(Side {
                width: if both > extent { width * extent.max(0.) / both } else { width },
                tint: p.color(vm, &format!("{name}Color"))?,
                page: p.page(vm, &format!("{name}Color"))?,
            });
        }
        let radii = p.radii(vm, Vec2::new(rect[2], rect[3]) * 0.5)?;
        let sides = sides.try_into().map_err(|_| host("border sides"))?;
        border(rect, radii, sides).publish(e, vm, depth(a)?, &a[a.len() - 1])?;
        Ok(None)
    });
    }
    on(vm, e, BUILDER, &["MakeBoxShadow_Injected"], 2, true, |e, vm, a| {
        let p = Params { e, value: deref(vm, &a[0])? };
        super::shadow::read(&p, vm)?.publish(e, vm, 0., &a[1])?;
        Ok(None)
    });
    // 2023.1 adds the colour page before the result.
    for arity in [9, 10] {
    on(vm, e, BUILDER, &["MakeVectorGraphicsStretchBackground_Injected"], arity, true, |e, vm, a| {
        let tint = e.layouts.color(vm, &a[7])?.into();
        let (mut points, indices) = vector_mesh(e, vm, &a[0], &a[1], tint)?;
        let target = e.layouts.rect(vm, &a[4])?;
        let uv = e.layouts.rect(vm, &a[5])?;
        if a.len() == 10 {
            let page = deref(vm, &a[8])?;
            let page = color_page(e, vm, &page)?;
            points.iter_mut().for_each(|v| v.page = page);
        }
        let clipped = stretch(&mut points, Vec2::new(f32_arg(&a[2])?, f32_arg(&a[3])?), target, uv, a[6].as_i32()?);
        let mut mesh = Mesh::default();
        if clipped {
            let bounds = [target[0], target[1], target[0] + target[2], target[1] + target[3]];
            for t in indices.chunks_exact(3) {
                mesh.polygon(cut_rect(t.iter().map(|&i| points[i as usize]).collect(), bounds));
            }
        } else {
            mesh = Mesh { points, indices };
        }
        mesh.publish(e, vm, 0., &a[a.len() - 1])?;
        Ok(None)
    });
    }
    on(vm, e, BUILDER, &["MakeVectorGraphics9SliceBackground_Injected"], 9, true, |e, vm, a| {
        let tint = e.layouts.color(vm, &a[6])?.into();
        let page = deref(vm, &a[7])?;
        let page = color_page(e, vm, &page)?;
        let (mut points, indices) = vector_mesh(e, vm, &a[0], &a[1], tint)?;
        let size = [f32_arg(&a[2])?, f32_arg(&a[3])?];
        let target = e.layouts.rect(vm, &a[4])?;
        let slice = e.layouts.vec4(vm, &a[5])?;
        let along = |v: f32, size: f32, near: f32, far: f32, start: f32, extent: f32| {
            let (inner, stretched) = (size - near - far, (extent - near - far).max(0.));
            start + if v <= near || inner <= 0. {
                v
            } else if v >= size - far {
                extent - (size - v)
            } else {
                near + (v - near) / inner * stretched
            }
        };
        for v in &mut points {
            v.p = Vec2::new(along(v.p.x, size[0], slice.x, slice.z, target[0], target[2]), along(v.p.y, size[1], slice.y, slice.w, target[1], target[3]));
            v.page = page;
        }
        Mesh { points, indices }.publish(e, vm, 0., &a[8])?;
        Ok(None)
    });
    type Job = fn(&mut Runtime, &[u8], Shape) -> R<()>;
    let jobs: [(&str, usize, Job); 3] = if e.since(2023, 2) {
        [("ScheduleNudgeJobs_Injected", 112, nudge_2023), ("ScheduleConvertMeshJobs_Injected", 176, |vm, job, shape| convert_2023(vm, job, true, shape)), ("ScheduleCopyMeshJobs_Injected", 48, copy)]
    } else if e.since(2023, 1) {
        [("ScheduleNudgeJobs_Injected", 112, nudge_2023), ("ScheduleConvertMeshJobs_Injected", 176, |vm, job, shape| convert_2023(vm, job, false, shape)), ("ScheduleCopyMeshJobs_Injected", 48, copy)]
    } else {
        [("ScheduleNudgeJobs_Injected", 120, nudge), ("ScheduleConvertMeshJobs_Injected", 152, convert), ("ScheduleCopyClosingMeshJobs_Injected", 48, copy_closing)]
    };
    for (name, size, job) in jobs {
        on(vm, e, JOBS, &[name], 3, true, move |e, vm, a| {
            let count = super::count(&a[1])?;
            let shape = Shape::of(e, vm)?;
            let (size, job): (usize, Job) = match (name, shape) {
                ("ScheduleConvertMeshJobs_Injected", Shape::Packed) => (104, convert_packed),
                // The layout size follows.
                ("ScheduleConvertMeshJobs_Injected", Shape::Layout) => (184, job),
                _ => (size, job),
            };
            let records = if count == 0 { Vec::new() } else { vm.read_native(a[0].as_native_int()? as usize, count * size)? };
            for record in records.chunks_exact(size) {
                job(vm, record, shape)?;
            }
            let done = crate::native::bind::jobs::schedule::handle(e, vm, 0)?;
            put(vm, &a[2], done)?;
            Ok(None)
        });
    }
}

fn i32_at(b: &[u8], at: usize) -> i32 {
    super::read_i32(b, at)
}

fn len_at(b: &[u8], at: usize) -> R<usize> {
    usize::try_from(i32_at(b, at)).map_err(|_| host("negative UIR job count"))
}

fn pointer_at(b: &[u8], at: usize) -> usize {
    u64::from_le_bytes(b[at..at + 8].try_into().unwrap()) as usize
}

fn matrix_at(b: &[u8], at: usize) -> Mat4 {
    Mat4::from_cols_array(&std::array::from_fn(|i| f32::from_bits(i32_at(b, at + 4 * i) as u32)))
}

fn read(vm: &mut Runtime, at: usize, len: usize) -> R<Vec<u8>> {
    if len == 0 { Ok(Vec::new()) } else { vm.read_native(at, len) }
}

fn write(vm: &mut Runtime, at: usize, bytes: &[u8]) -> R<()> {
    if bytes.is_empty() { Ok(()) } else { vm.write_native(at, bytes) }
}

fn get_vec(v: &[u8], at: usize) -> Vec3 {
    Vec3::from_array(std::array::from_fn(|i| f32::from_bits(i32_at(v, at + 4 * i) as u32)))
}

fn put_floats(v: &mut [u8], at: usize, values: &[f32]) {
    for (i, f) in values.iter().enumerate() {
        v[at + 4 * i..at + 4 * i + 4].copy_from_slice(&f.to_le_bytes());
    }
}

/// {src, dst, count, closingSrc, closingDst, closingCount, transform,
/// vertsBeforeUVDisplacement, vertsAfterUVDisplacement}.
fn nudge(vm: &mut Runtime, job: &[u8], shape: Shape) -> R<()> {
    let transform = matrix_at(job, 44);
    let displaced = len_at(job, 108)?..len_at(job, 112)?;
    for (src, dst, count) in [(0, 8, 16), (24, 32, 40)] {
        let mut vertices = read(vm, pointer_at(job, src), len_at(job, count)? * shape.stride())?;
        for (i, v) in vertices.chunks_exact_mut(shape.stride()).enumerate() {
            let p = transform.transform_point3(get_vec(v, 0));
            put_floats(v, 0, &p.to_array());
            if src == 0 && displaced.contains(&i) {
                move_displacement(v, transform);
            }
        }
        write(vm, pointer_at(job, dst), &vertices)?;
    }
    Ok(())
}

fn move_displacement(v: &mut [u8], transform: Mat4) {
    let uv = get_vec(v, UV_AT).truncate();
    let moved = transform.transform_vector3(uv.extend(0.));
    put_floats(v, UV_AT, &[moved.x, moved.y]);
}

/// {headSrc, headDst, headCount, tailSrc, tailDst, tailCount, transform} and
/// in Unity 6 whether z stays; zero before, where the slot is padding.
fn nudge_2023(vm: &mut Runtime, job: &[u8], shape: Shape) -> R<()> {
    let transform = matrix_at(job, 44);
    let keep_z = i32_at(job, 108) != 0;
    for (src, dst, count) in [(0, 8, 16), (24, 32, 40)] {
        let mut vertices = read(vm, pointer_at(job, src), len_at(job, count)? * shape.stride())?;
        for v in vertices.chunks_exact_mut(shape.stride()) {
            let from = get_vec(v, 0);
            let mut p = transform.transform_point3(from);
            if keep_z {
                p.z = from.z;
            }
            put_floats(v, 0, &p.to_array());
        }
        write(vm, pointer_at(job, dst), &vertices)?;
    }
    Ok(())
}

/// {vertSrc, vertDst, vertCount, transform, xformClipPages, ids, addFlags,
/// opacityPage, textCoreSettingsPage, usesTextCoreSettings, textureId,
/// gradientSettingsIndexOffset, indexSrc, indexDst, indexCount, indexOffset,
/// flipIndices, [forceZ,] positionZ, remapUVs, atlasRect}.
fn convert_2023(vm: &mut Runtime, job: &[u8], optional_z: bool, shape: Shape) -> R<()> {
    let at = shape.slots();
    let transform = matrix_at(job, 20);
    let (pages, ids, flags, opacity, settings) = (&job[84..88], &job[88..92], &job[92..96], &job[96..100], &job[100..104]);
    let text = i32_at(job, 104) != 0;
    let gradient = i32_at(job, 112);
    let force_z = !optional_z || i32_at(job, 148) != 0;
    let rest = if optional_z { 152 } else { 148 };
    let z = f32::from_bits(i32_at(job, rest) as u32);
    let atlas = (i32_at(job, rest + 4) != 0).then(|| {
        let r = |i: usize| f32::from_bits(i32_at(job, rest + 8 + 4 * i) as u32);
        (Vec2::new(r(0), r(1)), Vec2::new(r(2), r(3)))
    });
    let mut vertices = read(vm, pointer_at(job, 0), len_at(job, 16)? * shape.stride())?;
    for v in vertices.chunks_exact_mut(shape.stride()) {
        let mut p = transform.transform_point3(get_vec(v, 0));
        if force_z {
            p.z = z;
        }
        put_floats(v, 0, &p.to_array());
        if let Some((origin, size)) = atlas {
            let uv = origin + get_vec(v, UV_AT).truncate() * size;
            put_floats(v, UV_AT, &uv.to_array());
        }
        v[at.pages..at.pages + 4].copy_from_slice(pages);
        v[at.ids..at.ids + 3].copy_from_slice(&ids[..3]);
        v[at.flags] = v[at.flags].wrapping_add(flags[0]);
        v[at.opacity..at.opacity + 2].copy_from_slice(&opacity[..2]);
        if text {
            v[at.opacity + 2..at.opacity + 4].copy_from_slice(&settings[..2]);
            v[at.ids + 3] = ids[3];
        }
        if gradient != 0 {
            // The setting row is stored high byte first.
            let row = i32::from(u16::from_be_bytes([v[at.setting], v[at.setting + 1]])) + gradient;
            v[at.setting..at.setting + 2].copy_from_slice(&(row as u16).to_be_bytes());
        }
        v[at.texture..at.texture + 4].copy_from_slice(&job[108..112]);
    }
    write(vm, pointer_at(job, 8), &vertices)?;
    copy_indices(vm, pointer_at(job, 120), pointer_at(job, 128), len_at(job, 136)?, i32_at(job, 140), i32_at(job, 144) != 0)
}

/// 6000.7: {vertSrc, vertDst, vertCount, vertStride, clipRectId, elementId,
/// dynamicColorOrTextCoreId, flags, textureId, gradientSettingsIndexOffset,
/// usesTextCoreSettings, indexSrc, indexDst, indexCount, indexOffset,
/// flipIndices, remapUVs, atlasRect, layoutSize, extras}. Positions stay in
/// the element; its record places them.
fn convert_packed(vm: &mut Runtime, job: &[u8], shape: Shape) -> R<()> {
    let word = |b: &[u8], at: usize| u16::from_le_bytes([b[at], b[at + 1]]);
    let stride = len_at(job, 20)?;
    if stride < shape.stride() {
        return Err(host("UIR vertex stride"));
    }
    let [clip, element, color, flags, texture, gradient] = [24, 26, 28, 30, 32, 34].map(|at| word(job, at));
    // None, per element, per glyph.
    let element_text = i32_at(job, 36) == 1;
    let float = |at: usize| f32::from_bits(i32_at(job, at) as u32);
    let atlas = (i32_at(job, 68) != 0).then(|| (Vec2::new(float(72), float(76)), Vec2::new(float(80), float(84))));
    let from = read(vm, pointer_at(job, 0), len_at(job, 16)? * shape.stride())?;
    let mut vertices = vec![0; from.len() / shape.stride() * stride];
    for (v, from) in vertices.chunks_exact_mut(stride).zip(from.chunks_exact(shape.stride())) {
        v[..from.len()].copy_from_slice(from);
        if let Some((origin, size)) = atlas {
            let uv = origin + get_vec(v, UV_AT).truncate() * size;
            put_floats(v, UV_AT, &uv.to_array());
        }
        let own = |slot: usize| word(from, CLIP_AT + 2 * slot);
        let color = if element_text { color } else { own(2) };
        for (slot, value) in [(0, clip), (1, element), (2, color), (4, own(4) | flags), (5, texture), (6, own(6).wrapping_add(gradient))] {
            v[CLIP_AT + 2 * slot..CLIP_AT + 2 * slot + 2].copy_from_slice(&value.to_le_bytes());
        }
    }
    write(vm, pointer_at(job, 8), &vertices)?;
    copy_indices(vm, pointer_at(job, 40), pointer_at(job, 48), len_at(job, 56)?, i32_at(job, 60), i32_at(job, 64) != 0)
}

/// {vertSrc, vertDst, vertCount, transform, transformUVs, xformClipPages,
/// ids, addFlags, opacityPage, textCoreSettingsPage, isText, textureId,
/// indexSrc, indexDst, indexCount, indexOffset, flipIndices}.
fn convert(vm: &mut Runtime, job: &[u8], shape: Shape) -> R<()> {
    let at = shape.slots();
    let transform = matrix_at(job, 20);
    let transform_uvs = i32_at(job, 84) != 0;
    let (pages, ids, flags, opacity, settings) = (&job[88..92], &job[92..96], &job[96..100], &job[100..104], &job[104..108]);
    let text = i32_at(job, 108) != 0;
    let mut vertices = read(vm, pointer_at(job, 0), len_at(job, 16)? * shape.stride())?;
    for v in vertices.chunks_exact_mut(shape.stride()) {
        let p = transform.transform_point3(get_vec(v, 0));
        put_floats(v, 0, &p.to_array());
        if transform_uvs {
            move_displacement(v, transform);
        }
        v[at.pages..at.pages + 4].copy_from_slice(pages);
        v[at.ids..at.ids + 3].copy_from_slice(&ids[..3]);
        v[at.flags] = v[at.flags].wrapping_add(flags[0]);
        v[at.opacity..at.opacity + 2].copy_from_slice(&opacity[..2]);
        if text {
            v[at.opacity + 2..at.opacity + 4].copy_from_slice(&settings[..2]);
            v[at.ids + 3] = ids[3];
        }
        v[at.texture..at.texture + 4].copy_from_slice(&job[112..116]);
    }
    write(vm, pointer_at(job, 8), &vertices)?;
    copy_indices(vm, pointer_at(job, 120), pointer_at(job, 128), len_at(job, 136)?, i32_at(job, 140), i32_at(job, 144) != 0)
}

/// {vertSrc, vertDst, vertCount, indexSrc, indexDst, indexCount,
/// indexOffset}: the mask geometry again, with the opposite winding.
fn copy_closing(vm: &mut Runtime, job: &[u8], shape: Shape) -> R<()> {
    copy_mesh(vm, job, true, shape)
}

fn copy(vm: &mut Runtime, job: &[u8], shape: Shape) -> R<()> {
    copy_mesh(vm, job, false, shape)
}

fn copy_mesh(vm: &mut Runtime, job: &[u8], flip: bool, shape: Shape) -> R<()> {
    let stride = if shape == Shape::Packed { len_at(job, 20)? } else { shape.stride() };
    let vertices = read(vm, pointer_at(job, 0), len_at(job, 16)? * stride)?;
    write(vm, pointer_at(job, 8), &vertices)?;
    copy_indices(vm, pointer_at(job, 24), pointer_at(job, 32), len_at(job, 40)?, i32_at(job, 44), flip)
}

fn copy_indices(vm: &mut Runtime, src: usize, dst: usize, count: usize, offset: i32, flip: bool) -> R<()> {
    let mut indices = read(vm, src, count * 2)?;
    for i in indices.chunks_exact_mut(2) {
        let moved = (i32::from(u16::from_le_bytes([i[0], i[1]])) + offset) as u16;
        i.copy_from_slice(&moved.to_le_bytes());
    }
    if flip {
        for t in indices.chunks_exact_mut(6) {
            t.swap(0, 4);
            t.swap(1, 5);
        }
    }
    write(vm, dst, &indices)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Area kept by the circles, sampled on a grid.
    fn covered(mesh: &Mesh, step: f32, size: Vec2) -> f32 {
        let mut area = 0.;
        let mut y = step * 0.5;
        while y < size.y {
            let mut x = step * 0.5;
            while x < size.x {
                let p = Vec2::new(x, y);
                let hits = mesh.indices.chunks_exact(3).filter(|t| {
                    let t: Vec<_> = t.iter().map(|&i| mesh.points[i as usize]).collect();
                    let [a, b, c] = [t[0].p, t[1].p, t[2].p];
                    let whole = (b - a).perp_dot(c - a);
                    assert!(whole > 0.);
                    let (u, v) = ((p - a).perp_dot(c - a) / whole, (b - a).perp_dot(p - a) / whole);
                    let w = [1. - u - v, u, v];
                    w.iter().all(|&w| w > 0.) && t[0].arc.is_none_or(|_| {
                        let arc: Vec4 = (0..3).map(|i| t[i].arc.unwrap() * w[i]).sum();
                        let outer = arc.x < -9000. || arc.truncate().truncate().length() <= 1.;
                        let inner = arc.z < -9000. || Vec2::new(arc.z, arc.w).length() >= 1.;
                        outer && inner
                    })
                });
                let hits = hits.count();
                assert!(hits <= 1, "overlap at {p}");
                area += hits as f32 * step * step;
                x += step;
            }
            y += step;
        }
        area
    }

    const PI: f32 = std::f32::consts::PI;

    #[test]
    fn rounded_rectangles_lose_only_their_corners() {
        let mut mesh = Mesh::default();
        for p in rounded([0., 0., 20., 10.], [Vec2::splat(4.), Vec2::new(2., 5.), Vec2::ZERO, Vec2::splat(3.)], Vec4::ONE) {
            mesh.polygon(p);
        }
        let expected = 200. - (1. - PI / 4.) * (16. + 10. + 9.);
        let got = covered(&mesh, 0.0503, Vec2::new(20., 10.));
        assert!((got - expected).abs() < 0.5, "{got} {expected}");
    }

    #[test]
    fn borders_follow_both_circles_and_split_by_side() {
        let side = |width, red| Side { width, tint: Vec4::new(red, 0., 0., 1.), page: None };
        // Top left: a ring. Bottom right: the inner corner is square.
        let radii = [Vec2::splat(5.), Vec2::ZERO, Vec2::splat(1.), Vec2::ZERO];
        let mesh = border([0., 0., 20., 20.], radii, [side(2., 0.1), side(3., 0.2), side(2., 0.3), side(3., 0.4)]);
        let expected = 400. - 16. * 14. - (1. - PI / 4.) * (25. + 1.) + (1. - PI / 4.) * 3. * 2.;
        let got = covered(&mesh, 0.05, Vec2::splat(20.));
        assert!((got - expected).abs() < 0.8, "{got} {expected}");
        // A point near the top belongs to the top side.
        assert!(mesh.points.iter().any(|v| v.tint.x == 0.2 && v.p.y == 0. && v.p.x > 10.));
    }

    #[test]
    fn sliced_axes_keep_their_borders() {
        assert_eq!(axis(10., 100., 4., 6., 2., 0.1, 0., 1.), [(10., 0.), (18., 0.4), (98., 1. - 0.6), (110., 1.)]);
        let small = axis(0., 10., 10., 30., 1., 0.01, 1., -1.);
        assert_eq!((small[1].0, small[2].0), (2.5, 2.5));
        assert_eq!((small[0].1, small[3].1), (1., 0.));
    }
}
