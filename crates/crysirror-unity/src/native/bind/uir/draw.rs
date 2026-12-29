// SPDX-License-Identifier: MPL-2.0
//! UIR draw ranges as screen triangles in submission order.
//!
//! Up to 2022.3 transforms and clip rectangles come from the `_Transforms`/
//! `_ClipRects` arrays (the material reports no vertex texturing); opacity,
//! colours and text settings from `_ShaderInfoTex`, which holds everything
//! from 2023.1 on. 6000.7 finds its pages through one table per record type. Mask geometry (z = 1) opens a mask
//! with the winding of the first one ever drawn and closes it with the
//! opposite winding; a mask limits content to its bounding rectangle.
use super::{Uir, read_i32, uir, vertex::{Declaration, Decoded, Entry, Kind}};
use crate::native::{
    Engine, R,
    bind::material,
    gfx::{MaterialData, Pixels},
    host,
    render::DrawPart,
};
use crysirror_dotnet::clr::{Runtime, Value};
use crysirror_scene::projected_mesh::{self, Part, Ramp, RampAddress, Vertex};
use glam::{Mat4, Vec2, Vec3, Vec4};
use std::{collections::HashMap, sync::Arc};

/// Left, bottom, right, top in pixels from the bottom left.
type Rect = [f32; 4];

#[derive(Clone, Copy, Debug)]
struct Corner {
    p: Vec3,
    uv: Vec2,
    color: Vec4,
    arc: Vec4,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Shade {
    Plain,
    Arc,
    Ramp(Ramp),
    /// Distance-field text: edge, half stroke, face and stroke colours.
    Distance { edge: f32, stroke: f32, face: Vec4, outline: Vec4 },
}

struct Run {
    texture: Option<i32>,
    shade: Shade,
    corners: Vec<Corner>,
}

#[derive(Default)]
pub(super) struct Draws {
    runs: Vec<Run>,
    masks: Vec<Rect>,
    /// The previous triangle belonged to an opening mask at this depth.
    opening: Option<usize>,
    closing: bool,
    open_winding: Option<bool>,
}

pub(super) struct Range {
    first: usize,
    count: usize,
}

pub(super) fn ranges(e: &Engine, vm: &mut Runtime, pointer: &Value, count: &Value) -> R<Vec<Range>> {
    let count = super::count(count)?;
    if count == 0 {
        return Ok(Vec::new());
    }
    let raw = super::read_records(e, vm, pointer.as_native_int()? as usize, count, 16)?;
    raw.chunks_exact(16)
        .map(|r| {
            let field = |at| usize::try_from(read_i32(r, at)).map_err(|_| host("negative UIR draw range"));
            Ok(Range { first: field(0)?, count: field(4)? })
        })
        .collect()
}

/// Clip a convex polygon to the points where `inside` is not negative.
fn cut(polygon: &mut Vec<Corner>, scratch: &mut Vec<Corner>, inside: impl Fn(&Corner) -> f32) {
    scratch.clear();
    for i in 0..polygon.len() {
        let (a, b) = (polygon[i], polygon[(i + 1) % polygon.len()]);
        let (da, db) = (inside(&a), inside(&b));
        if da >= 0. {
            scratch.push(a);
        }
        if (da >= 0.) != (db >= 0.) {
            let t = da / (da - db);
            scratch.push(Corner { p: a.p.lerp(b.p, t), uv: a.uv.lerp(b.uv, t), color: a.color.lerp(b.color, t), arc: a.arc.lerp(b.arc, t) });
        }
    }
    std::mem::swap(polygon, scratch);
}

fn cut_rect(polygon: &mut Vec<Corner>, scratch: &mut Vec<Corner>, [l, b, r, t]: Rect) {
    if polygon.iter().all(|c| l <= c.p.x && c.p.x <= r && b <= c.p.y && c.p.y <= t) {
        return;
    }
    cut(polygon, scratch, |c| c.p.x - l);
    cut(polygon, scratch, |c| r - c.p.x);
    cut(polygon, scratch, |c| c.p.y - b);
    cut(polygon, scratch, |c| t - c.p.y);
}

fn meet(a: Rect, b: Rect) -> Rect {
    [a[0].max(b[0]), a[1].max(b[1]), a[2].min(b[2]), a[3].min(b[3])]
}

/// The rectangle whose points `p * scale + offset` maps into [-1, 1]; a zero
/// scale does not clip.
fn unit_clip([sx, sy, ox, oy]: [f32; 4]) -> Option<Rect> {
    (sx > 0. && sy > 0.).then(|| [(-1. - ox) / sx, (-1. - oy) / sy, (1. - ox) / sx, (1. - oy) / sy])
}

/// Record types of the shader-info texture, in page table order.
#[derive(Clone, Copy)]
enum Table {
    Transform,
    Clip,
    Opacity,
    Color,
    Text,
    Element,
}

/// Texels of the shader-info texture: colours or, from 2021 on where the
/// device filters nothing, plain floats.
pub(super) struct Info {
    id: i32,
    revision: u64,
    width: usize,
    texels: Vec<Vec4>,
}

impl Info {
    const FLOATS: i64 = 20;

    fn read(e: &Engine, id: i32) -> R<Option<Arc<Self>>> {
        let Some(pixels) = material::pixels(e, id)? else { return Ok(None) };
        if let Some(info) = uir(e)?.info.as_ref().filter(|i| i.id == id && i.revision == pixels.revision) {
            return Ok(Some(info.clone()));
        }
        let width = pixels.width as usize;
        let format = crate::native::bind::props::get_num(e, id, "m_TextureFormat", 4.)? as i64;
        let texels = if format == Self::FLOATS {
            let raw = material::raw_texels(e, id)?;
            raw.chunks_exact(16).map(|t| Vec4::from_array(std::array::from_fn(|i| f32::from_le_bytes(t[4 * i..4 * i + 4].try_into().unwrap())))).collect()
        } else {
            // Pixels are top-down, texel rows bottom-up.
            pixels.rgba.chunks_exact((width * 4).max(4)).rev().flat_map(|row| row.chunks_exact(4)).map(|c| Vec4::new(c[0].into(), c[1].into(), c[2].into(), c[3].into()) / 255.).collect()
        };
        let info = Arc::new(Self { id, revision: pixels.revision, width, texels });
        uir(e)?.info = Some(info.clone());
        Ok(Some(info))
    }
}

/// The properties a draw reads: the applied blocks over the pass material.
struct Bindings {
    transforms: Vec<f32>,
    clips: Vec<f32>,
    // 2019.1 uses a structured buffer of world, view and local boxes.
    early_clips: Vec<f32>,
    // 2019.2 stores the current view's projected clip on the pass.
    pixel_clip: Option<Rect>,
    /// Clip entries hold the scale and offset to [-1, 1], from 2021.2.
    unit_clips: bool,
    info: Option<Arc<Info>>,
    /// Page origins in the info texture, by record type.
    pages: [Vec<f32>; 6],
    font: Option<i32>,
    font_scale: f32,
    main: Option<i32>,
    custom: Option<i32>,
    /// Texture slots: id, texel size, distance-field scale, texture.
    slots: Vec<([f32; 4], Option<i32>)>,
    /// Three texels per gradient: kind and focus, atlas position, atlas size.
    gradients: Option<Pixels>,
}

impl Bindings {
    fn read(e: &Engine, vm: &mut Runtime, block: &MaterialData) -> R<Self> {
        let (pass, main) = {
            let g = e.gfx()?;
            (g.gl.pass_material, g.gl.pass_texture)
        };
        let pass_id = pass;
        let pass = match pass {
            Some(id) => Some(material::material(e, vm, id)?),
            None => None,
        };
        let pass = pass.as_deref();
        let texture = |name: &str| block.textures.get(name).or_else(|| pass?.textures.get(name)).and_then(|t| t.texture);
        let array = |name: &str| block.arrays.get(name).or_else(|| pass?.arrays.get(name)).cloned().unwrap_or_default();
        let info = match texture("_ShaderInfoTex") {
            Some(id) => Info::read(e, id)?,
            None => None,
        };
        // {id, texel size, distance-field scale}, then from 2022.1 a row of
        // {size, sharpness, premultiplied}.
        let row = if e.since(2022, 1) { 8 } else { 4 };
        let slots = array("_TextureInfo")
            .chunks_exact(row)
            .enumerate()
            .map(|(i, row)| ([row[0], row[1], row[2], row[3]], texture(&format!("_Texture{i}"))))
            .collect();
        let gradients = match texture("_GradientSettingsTex") {
            Some(id) => material::pixels(e, id)?,
            None => None,
        };
        let mut transforms = array("_Transforms");
        let mut early_clips = Vec::new();
        let mut pixel_clip = None;
        if !e.since(2019, 3) {
            if let Some(id) = pass_id {
                let read = |vm: &mut Runtime, name: &str| -> R<Option<Vec<f32>>> {
                    let Some(buffer) = e.gfx()?.material_buffers.get(&(id, name.into())).copied() else {
                        return Ok(None);
                    };
                    let binding = crate::native::gfx::BufferRange { buffer, offset: 0, size: 0 };
                    let words = crate::native::bind::compute::words(e, vm, binding)?;
                    Ok(words.map(|v| v.into_iter().map(f32::from_bits).collect()))
                };
                if let Some(rows) = read(vm, "_TransformsBuffer")? {
                    transforms = rows;
                }
                if e.since(2019, 2) {
                    pixel_clip = pass.and_then(|m| m.colors.get("_PixelClipRect")).map(|r| r.to_array());
                } else {
                    early_clips = read(vm, "_ClippingBuffer")?.unwrap_or_default();
                }
            }
        }
        Ok(Self {
            gradients,
            transforms,
            early_clips,
            pixel_clip,
            clips: array("_ClipRects"),
            unit_clips: e.since(2021, 2),
            info,
            pages: ["_XformPagePos", "_ClipPagePos", "_OpacityPagePos", "_ColorPagePos", "_TextCorePagePos", "_ElementInfoPagePos"].map(array),
            font: texture("_FontTex"),
            font_scale: block.floats.get("_FontTexSDFScale").copied().unwrap_or(0.),
            main: texture("_MainTex").or(main),
            custom: texture("_CustomTex"),
            slots,
        })
    }

    /// A texel of a record; records are one texel wide.
    fn texel(&self, table: Table, entry: Entry, row: usize) -> Option<Vec4> {
        let info = self.info.as_ref()?;
        let (x, y, id) = match entry {
            Entry::At(page, id) => (usize::from(page[0]) * 32, usize::from(page[1]) * 8, usize::from(id)),
            Entry::Id(id) => {
                let pages = &self.pages[table as usize];
                let page = pages.get(usize::from(id >> 8) * 4..)?;
                (*page.first()? as usize, *page.get(1)? as usize, usize::from(id & 0xff))
            }
        };
        let height = match table {
            Table::Transform => 3,
            Table::Text => 4,
            _ => 1,
        };
        let (x, y) = (x + id % 32, y + id / 32 * height + row);
        (x < info.width).then(|| info.texels.get(y * info.width + x).copied()).flatten()
    }

    fn transform(&self, entry: Entry, p: Vec3) -> Vec3 {
        let slot = entry.index() * 12;
        let rows = match self.transforms.get(slot..slot + 12) {
            Some(m) => Some([0, 4, 8].map(|r| Vec4::from_slice(&m[r..r + 4]))),
            None if self.transforms.is_empty() => match [0, 1, 2].map(|row| self.texel(Table::Transform, entry, row)) {
                [Some(a), Some(b), Some(c)] => Some([a, b, c]),
                _ => None,
            },
            None => None,
        };
        rows.map_or(p, |rows| rows.map(|row| row.dot(p.extend(1.))).into())
    }

    /// The position in the panel and the opacity record of a vertex.
    fn place(&self, v: &Decoded) -> (Vec3, Option<Entry>) {
        let Some(element) = v.element.and_then(|id| self.texel(Table::Element, id, 0)) else {
            return (self.transform(v.transform, v.position), v.opacity);
        };
        let p = v.position + Vec3::new(element.z, element.w, 0.);
        (self.transform(Entry::Id(element.x as u16), p), Some(Entry::Id(element.y as u16)))
    }

    fn clip(&self, v: &Decoded) -> Option<Rect> {
        let entry = v.clip?;
        let slot = entry.index() * 4;
        let clip = if self.clips.is_empty() {
            self.texel(Table::Clip, entry, 0)?.to_array()
        } else {
            self.clips.get(slot..slot + 4)?.try_into().ok()?
        };
        if self.unit_clips { unit_clip(clip) } else { Some(clip) }
    }

    /// The ramp of a gradient's settings row in a texture of `size`.
    fn ramp(&self, row: u16, size: [u32; 2]) -> Option<Ramp> {
        let p = self.gradients.as_ref()?;
        // Rows are bottom-up.
        let at = (p.height.checked_sub(u32::from(row) + 1)? * p.width * 4) as usize;
        let t = p.rgba.get(at..at + 12)?;
        let pair = |i: usize| f32::from(t[i]) * 255. + f32::from(t[i + 1]);
        let unit = |v: u8| f32::from(v) / 255. * 2. - 1.;
        let [w, h] = size.map(|n| n.max(1) as f32);
        Some(Ramp {
            address: match t[1] {
                0 => RampAddress::Wrap,
                1 => RampAddress::Clamp,
                _ => RampAddress::Mirror,
            },
            focus: (t[0] != 0).then(|| [unit(t[2]), unit(t[3])]),
            origin: [(pair(4) + 0.5) / w, 1. - (pair(6) + 0.5) / h],
            extent: [pair(8) / w, -pair(10) / h],
        })
    }

    /// The texture, coordinate scale and shading of a triangle.
    fn surface(&self, e: &Engine, v: &Decoded, info: &mut HashMap<Entry, Option<[Vec4; 4]>>) -> R<(Option<i32>, Vec2, Shade)> {
        let slot = self.slots.iter().find(|s| s.0[0] == v.texture && s.1.is_some());
        let arc = if v.arc.is_some() { Shade::Arc } else { Shade::Plain };
        Ok(match v.kind {
            Kind::Solid => (None, Vec2::ONE, arc),
            Kind::Gradient => {
                let texture = slot.and_then(|s| s.1).or(self.main);
                let size = match texture {
                    Some(id) => material::pixels(e, id)?.map(|p| [p.width, p.height]),
                    None => None,
                };
                match size.and_then(|size| self.ramp(v.gradient, size)) {
                    Some(ramp) => (texture, Vec2::ONE, Shade::Ramp(ramp)),
                    None => (None, Vec2::ONE, arc),
                }
            }
            Kind::Textured { custom: false } => (self.main, Vec2::ONE, arc),
            Kind::Textured { custom: true } => (slot.and_then(|s| s.1).or(self.custom), Vec2::ONE, arc),
            Kind::Dynamic => match slot {
                Some((row, texture)) => (*texture, Vec2::new(row[1], row[2]), arc),
                None => (self.main, Vec2::ONE, arc),
            },
            Kind::Text => {
                let (texture, scale) = match (self.font, slot) {
                    (Some(font), _) => (Some(font), self.font_scale),
                    (None, Some((row, texture))) => (*texture, row[3]),
                    (None, None) => (None, 0.),
                };
                if scale <= 0. {
                    return Ok((texture, Vec2::ONE, Shade::Plain));
                }
                let mut shade = (0., Vec4::ONE, Vec4::ZERO);
                if let Some(entry) = v.color
                    && let Some([_, outline, _, extra]) = *info.entry(entry).or_insert_with(|| {
                        let rows = [0, 1, 2, 3].map(|row| self.texel(Table::Text, entry, row));
                        Some([rows[0]?, rows[1]?, rows[2]?, rows[3]?])
                    })
                {
                    // The width is relative to the field's spread, which
                    // covers both sides of the edge.
                    shade = (extra.w * 0.25, Vec4::ONE, outline);
                }
                // A bold face without its own atlas thickens by the same
                // amount as TextMeshPro's default weight.
                let edge = if v.bold { 0.5 - 0.75 / 8. } else { 0.5 };
                (texture, Vec2::ONE, Shade::Distance { edge, stroke: shade.0, face: shade.1, outline: shade.2 })
            }
        })
    }

    fn color(&self, v: &Decoded, opacity: Option<Entry>) -> Vec4 {
        let mut color = v.tint;
        if let Some(entry) = v.color {
            // Dynamic colours replace the tint; plain text keeps its own.
            let table = if v.kind == Kind::Text { Table::Text } else { Table::Color };
            if (v.kind != Kind::Text || v.tint == Vec4::ONE)
                && let Some(c) = self.texel(table, entry, 0)
            {
                color = c;
            }
        }
        if let Some(entry) = opacity
            && let Some(o) = self.texel(Table::Opacity, entry, 0)
        {
            color.w *= o.w;
        }
        color
    }
}

pub(super) fn submit(e: &Engine, vm: &mut Runtime, indices: isize, vertices: isize, declaration: &Declaration, ranges: &[Range]) -> R<()> {
    if e.gfx()?.active_render_texture.is_some() {
        e.warn("UI Toolkit panels that render into a texture are not drawn");
        return Ok(());
    }
    let (ib, vb, block, scissor, reference) = {
        let u = uir(e)?;
        let buffer = |id: isize| u.buffers.get(&id).cloned().ok_or_else(|| host("released UIR buffer"));
        (buffer(indices)?, buffer(vertices)?, u.block.clone(), u.scissor, u.stencil_ref)
    };
    let bindings = Bindings::read(e, vm, &block)?;
    let screen = crate::native::bind::core::screen_size(e);
    let (view, projection, viewport) = {
        let g = e.gfx()?;
        let v = g.gl.viewport;
        (g.gl.model_view, g.gl.projection, if v[2] > 0. && v[3] > 0. { v } else { [0., 0., screen.x, screen.y] })
    };
    let mvp = projection * view;
    let mut area = [viewport[0], viewport[1], viewport[0] + viewport[2], viewport[1] + viewport[3]];
    if let Some([l, b, r, t]) = bindings.pixel_clip {
        area = meet(area, [viewport[0] + l, viewport[1] + b, viewport[0] + r, viewport[1] + t]);
    }
    if let Some([x, y, w, h]) = scissor {
        // 2019.1 ScissorClipRenderer.Draw already adds GetViewport().x/y.
        let (x, y) = if e.since(2019, 2) {
            (viewport[0] + x as f32, viewport[1] + y as f32)
        } else {
            (x as f32, y as f32)
        };
        area = meet(area, [x, y, x + w as f32, y + h as f32]);
    }
    let mut settings = HashMap::new();
    let mut u = uir(e)?;
    let draws = &mut u.draws;
    let (mut polygon, mut scratch) = (Vec::new(), Vec::new());
    for range in ranges {
        let bytes = ib.get(range.first * 2..(range.first + range.count) * 2).ok_or_else(|| host("UIR draw range outside the index buffer"))?;
        for triangle in bytes.chunks_exact(6) {
            let vertex = |i: usize| {
                let index = usize::from(u16::from_le_bytes([triangle[2 * i], triangle[2 * i + 1]]));
                let at = index * declaration.stride;
                let bytes = vb.get(at..at + declaration.stride)
                    .ok_or_else(|| host("UIR index outside the vertex buffer"))?;
                declaration.decode(bytes).ok_or_else(|| host("unsupported UIR vertex attributes or shader flags"))
            };
            let corners = [vertex(0)?, vertex(1)?, vertex(2)?];
            let first = &corners[0];
            let mask = corners.iter().all(|c| c.mask);
            let (texture, uv_scale, shade) = bindings.surface(e, first, &mut settings)?;
            let early = first.clip.and_then(|clip| {
                let start = clip.index() * 12;
                bindings.early_clips.get(start..start + 12)
            });
            polygon.clear();
            polygon.extend(corners.iter().map(|v| {
                let (mut p, opacity) = if early.is_some() { (v.position, None) } else { bindings.place(v) };
                p.z = 0.;
                Corner { p, uv: v.uv * uv_scale, color: bindings.color(v, opacity), arc: v.arc.unwrap_or([0., 0., 2., 0.]).into() }
            }));
            if let Some(boxes) = early {
                let rect = |at: usize| boxes[at..at + 4].try_into().unwrap();
                cut_rect(&mut polygon, &mut scratch, rect(8));
                for c in &mut polygon {
                    c.p = bindings.transform(first.transform, c.p);
                }
                cut_rect(&mut polygon, &mut scratch, rect(4));
                for c in &mut polygon {
                    c.p = view.transform_point3(c.p);
                }
                cut_rect(&mut polygon, &mut scratch, rect(0));
                project(&mut polygon, projection, viewport);
            } else {
                if let Some(clip) = bindings.clip(first) {
                    cut_rect(&mut polygon, &mut scratch, clip);
                }
                project(&mut polygon, mvp, viewport);
            }
            if mask {
                draws.mask(&polygon, reference);
                continue;
            }
            let bounds = draws.content(reference).fold(area, meet);
            cut_rect(&mut polygon, &mut scratch, bounds);
            if polygon.len() < 3 {
                continue;
            }
            if draws.runs.last().is_none_or(|r| r.texture != texture || r.shade != shade) {
                draws.runs.push(Run { texture, shade, corners: Vec::new() });
            }
            let run = draws.runs.last_mut().unwrap();
            for i in 1..polygon.len() - 1 {
                run.corners.extend([polygon[0], polygon[i], polygon[i + 1]]);
            }
        }
    }
    Ok(())
}

fn project(polygon: &mut [Corner], mvp: Mat4, viewport: [f32; 4]) {
    for c in polygon {
        let clip = mvp * c.p.extend(1.);
        let ndc = clip.truncate() / if clip.w.abs() < 1e-12 { 1e-12 } else { clip.w };
        c.p = Vec3::new(viewport[0] + (ndc.x + 1.) * 0.5 * viewport[2], viewport[1] + (ndc.y + 1.) * 0.5 * viewport[3], 0.);
    }
}

impl Draws {
    fn mask(&mut self, polygon: &[Corner], reference: Option<i32>) {
        if polygon.len() < 3 {
            // A fully clipped mask still opens (empty) or closes a level.
            if self.opening.is_none() && !self.closing && reference.is_none_or(|r| r as usize >= self.masks.len()) {
                self.opening = Some(self.masks.len());
                self.masks.push([f32::MAX, f32::MAX, f32::MIN, f32::MIN]);
            }
            return;
        }
        let (a, b, c) = (polygon[0].p, polygon[1].p, polygon[2].p);
        let area = (b - a).cross(c - a).z;
        if area == 0. {
            return;
        }
        let winding = area > 0.;
        if winding == *self.open_winding.get_or_insert(winding) {
            let depth = match (reference, self.opening) {
                (Some(r), _) => (r.max(0) as usize).min(self.masks.len()),
                (None, Some(depth)) => depth,
                (None, None) => self.masks.len(),
            };
            if self.opening != Some(depth) {
                self.masks.truncate(depth);
                self.masks.push([f32::MAX, f32::MAX, f32::MIN, f32::MIN]);
                self.opening = Some(depth);
            }
            let rect = &mut self.masks[depth];
            for c in polygon {
                *rect = [rect[0].min(c.p.x), rect[1].min(c.p.y), rect[2].max(c.p.x), rect[3].max(c.p.y)];
            }
            self.closing = false;
        } else {
            match reference {
                Some(r) => self.masks.truncate((r.max(1) - 1) as usize),
                None if !self.closing => {
                    self.masks.pop();
                }
                None => {}
            }
            self.closing = true;
            self.opening = None;
        }
    }

    /// The masks that limit content at this stencil reference.
    fn content(&mut self, reference: Option<i32>) -> impl Iterator<Item = Rect> + '_ {
        self.opening = None;
        self.closing = false;
        let depth = reference.map_or(usize::MAX, |r| r.max(0) as usize);
        self.masks.iter().take(depth).copied()
    }
}

/// The frame's draws as overlay parts, consumed.
pub(crate) fn parts(e: &Engine, screen: Vec2) -> R<Vec<DrawPart>> {
    let runs = {
        let u: &mut Uir = &mut *uir(e)?;
        u.draws.masks.clear();
        u.draws.opening = None;
        u.draws.closing = false;
        u.stencil_ref = None;
        std::mem::take(&mut u.draws.runs)
    };
    let mut out = Vec::with_capacity(runs.len());
    for run in runs {
        // Ramps place their strip themselves.
        let ramp = matches!(run.shade, Shade::Ramp(_));
        let mut part = Part {
            program: None,
            depth_test: false,
            depth_write: false,
            vertices: run
                .corners
                .iter()
                .map(|c| Vertex { position: [c.p.x, screen.y - c.p.y, 0.5, 1.], uv: if ramp { c.uv.to_array() } else { [c.uv.x, 1. - c.uv.y] }, color: c.color.to_array(), varyings: Vec::new() })
                .collect(),
            indices: (0..run.corners.len() as u32).collect(),
            texture: None,
            blend: None,
            add: [0.; 3],
            linear: true,
        };
        let arcs = || run.corners.iter().map(|c| c.arc.to_array()).collect::<Vec<_>>();
        match run.shade {
            Shade::Plain => {}
            Shade::Arc => projected_mesh::shade_unit_arcs(&mut part, &arcs()).map_err(|err| host(format!("{err:#}")))?,
            Shade::Ramp(ramp) => projected_mesh::shade_ramp(&mut part, &ramp, &arcs()).map_err(|err| host(format!("{err:#}")))?,
            Shade::Distance { edge, stroke, face, outline } => {
                projected_mesh::shade_distance_glyphs(&mut part, edge, stroke, 0., 1., face.to_array(), outline.to_array());
            }
        }
        let label = crate::native::render::draw_report().is_some().then(|| format!("UI Toolkit {:?}", run.shade));
        out.push(DrawPart { texture: run.texture, part, label });
    }
    Ok(out)
}

/// One line per colour of each part: shading, bounds, RGBA.
#[cfg(test)]
pub(crate) fn report(e: &Engine, screen: Vec2) -> R<String> {
    use std::fmt::Write;
    let runs = std::mem::take(&mut uir(e)?.draws.runs);
    let mut out = String::new();
    for run in runs {
        let mut colors: Vec<([u8; 4], Rect)> = Vec::new();
        for c in &run.corners {
            let rgba = (c.color * 255.).round().to_array().map(|v| v as u8);
            let (x, y) = (c.p.x, screen.y - c.p.y);
            let rect = match colors.iter_mut().find(|k| k.0 == rgba) {
                Some(k) => &mut k.1,
                None => {
                    colors.push((rgba, [x, y, x, y]));
                    &mut colors.last_mut().unwrap().1
                }
            };
            *rect = [rect[0].min(x), rect[1].min(y), rect[2].max(x), rect[3].max(y)];
        }
        let shade = match run.shade {
            Shade::Plain | Shade::Arc if run.texture.is_some() => "Textured",
            Shade::Plain => "Solid",
            Shade::Arc => "Arc",
            Shade::Ramp(_) => "Ramp",
            Shade::Distance { .. } => "Text",
        };
        for ([r, g, b, a], rect) in colors {
            let [l, t, rr, bb] = rect.map(|v| (v * 100.).round() / 100.);
            let _ = writeln!(out, "{shade} {l} {t} {rr} {bb} {r:02x}{g:02x}{b:02x}{a:02x}");
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn square(l: f32, b: f32, r: f32, t: f32, open: bool) -> Vec<Corner> {
        let mut points = vec![(l, b), (r, b), (r, t), (l, t)];
        if !open {
            points.reverse();
        }
        points.into_iter().map(|(x, y)| Corner { p: Vec3::new(x, y, 0.), uv: Vec2::ZERO, color: Vec4::ONE, arc: Vec4::ZERO }).collect()
    }

    #[test]
    fn unit_clips_restore_their_rectangle() {
        // A 50 pixel square at (300, 100).
        let r = unit_clip([0.04, 0.04, -13., -5.]).unwrap();
        assert!(r.iter().zip([300., 100., 350., 150.]).all(|(a, b)| (a - b).abs() < 1e-3), "{r:?}");
        assert_eq!(unit_clip([0.; 4]), None);
    }

    #[test]
    fn nested_masks_open_and_close_with_their_winding() {
        for references in [[Some(0), Some(1), Some(2), Some(2), Some(1), Some(1), Some(0)], [None; 7]] {
            let mut d = Draws::default();
            let area = |d: &mut Draws, r| d.content(r).fold([0., 0., 100., 100.], meet);
            d.mask(&square(10., 10., 50., 50., true), references[0]);
            assert_eq!(area(&mut d, references[1]), [10., 10., 50., 50.]);
            d.mask(&square(30., 0., 80., 40., true), references[1]);
            assert_eq!(area(&mut d, references[2]), [30., 10., 50., 40.]);
            d.mask(&square(30., 0., 80., 40., false), references[3]);
            assert_eq!(area(&mut d, references[4]), [10., 10., 50., 50.]);
            d.mask(&square(10., 10., 50., 50., false), references[5]);
            assert_eq!(area(&mut d, references[6]), [0., 0., 100., 100.]);
        }
    }

    #[test]
    fn clipping_interpolates_every_attribute() {
        let mut polygon = square(0., 0., 4., 4., true);
        for c in &mut polygon {
            c.uv = c.p.truncate() / 4.;
            c.arc = Vec4::new(c.p.x, c.p.y, 2., 0.);
        }
        cut_rect(&mut polygon, &mut Vec::new(), [1., 1., 3., 2.]);
        assert_eq!(polygon.len(), 4);
        for c in &polygon {
            assert!((c.uv * 4. - c.p.truncate()).length() < 1e-5 && (c.arc.x - c.p.x).abs() < 1e-5);
            assert!((1.0..=3.0).contains(&c.p.x) && (1.0..=2.0).contains(&c.p.y));
        }
    }
}
