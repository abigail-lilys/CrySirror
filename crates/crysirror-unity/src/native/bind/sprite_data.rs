// SPDX-License-Identifier: MPL-2.0
//! Unity 2018 sprite channels. Slices are non-owning views into the CLR's
//! guest address space. A renderer gets its own writable copy until publish.
use super::{jobs, material, mesh, on, props};
use crate::native::{
    Engine, R, Shared, host,
    math::{boolean, f32_arg, put},
};
use crysirror_dotnet::clr::{Runtime, Value, heap::RootedObject, runtime::NativeBufferBorrow};
use glam::{Vec2, Vec3, Vec4};
use std::collections::HashMap;

mod attachments;
mod clipper;
mod skinning;
#[cfg(all(test, feature = "il2cpp-guest"))]
pub(crate) use skinning::test_sprite;
mod renderer_blend;
mod shader_value;
pub(super) mod blend;
mod raw19;
mod modern_color;
pub(crate) mod modern_flip;
pub(crate) mod modern_sort_point;

const DATA: &str = "UnityEngine.Experimental.U2D.SpriteDataAccessExtensions";
const DATA_2019: &str = "UnityEngine.U2D.SpriteDataAccessExtensions";
const RENDER: &str = "UnityEngine.Experimental.U2D.SpriteRendererDataAccessExtensions";
const RENDER_2019: &str = "UnityEngine.U2D.SpriteRendererDataAccessExtensions";
const SNAP: &str = "UnityEngine.Experimental.U2D.PixelPerfectRendering";
const BONE: &str = "UnityEngine.Experimental.U2D.SpriteBone";
const INDEX: i32 = 12;
const POSE: i32 = 13;
const WEIGHT: i32 = 14;
fn stride(k: i32) -> R<usize> {
    match k {
        0 | 1 => Ok(12),
        2 => Ok(16),
        3 => Ok(4),
        4..=11 => Ok(8),
        INDEX => Ok(2),
        POSE => Ok(64),
        WEIGHT => Ok(32),
        _ => Err(host("invalid sprite channel")),
    }
}
fn attribute(v: &Value) -> R<i32> {
    let k = v.as_i32()?;
    if !(0..12).contains(&k) {
        return Err(host("invalid VertexAttribute"));
    }
    Ok(k)
}
fn count(n: i32) -> R<usize> {
    if !(0..=1_048_576).contains(&n) {
        return Err(host("sprite buffer count out of range"));
    }
    Ok(n as usize)
}
#[derive(Default, Clone, Copy)]
struct Slice {
    addr: usize,
    n: usize,
    step: usize,
    borrowed: bool,
}
impl Slice {
    fn read(self, vm: &mut Runtime, k: i32) -> R<Vec<u8>> {
        if self.n == 0 {
            return Ok(Vec::new());
        }
        let width = stride(k)?;
        if self.step == 0 || self.step == width {
            return Ok(vm.read_native(self.addr, self.n * width)?);
        }
        let interleaved = vm.read_native(self.addr, (self.n - 1) * self.step + width)?;
        let mut packed = Vec::with_capacity(self.n * width);
        for i in 0..self.n {
            let off = i * self.step;
            packed.extend_from_slice(&interleaved[off..off + width]);
        }
        Ok(packed)
    }
    fn release(self, vm: &mut Runtime) -> R<()> {
        if self.addr != 0 && !self.borrowed {
            vm.release_domain_storage(self.addr)?;
        }
        Ok(())
    }
}
#[derive(Default)]
struct Channels {
    authored: bool,
    /// Audited 2019 SpriteRenderData primary stream stride, not all channels.
    authored_primary_stride: Option<usize>,
    views: HashMap<i32, Slice>,
    raw19: Option<raw19::Raw>,
}
impl Channels {
    fn release(self, vm: &mut Runtime) -> R<()> {
        for v in self.views.into_values() {
            v.release(vm)?;
        }
        if let Some(raw) = self.raw19 {
            raw.release(vm)?;
        }
        Ok(())
    }
    fn set(&mut self, vm: &mut Runtime, k: i32, bytes: &[u8]) -> R<()> {
        let step = stride(k)?;
        self.authored = true;
        let n = bytes.len() / step;
        count(n as i32)?;
        if bytes.len() % step != 0 {
            return Err(host("invalid channel byte count"));
        }
        if let Some(old) = self.views.get(&k)
            && old.n == n
        {
            if n > 0 {
                vm.write_native(old.addr, bytes)?;
            }
            return Ok(());
        }
        let addr = if n == 0 {
            0
        } else {
            let a = vm.allocate_domain_storage(bytes.len(), 16)?;
            if let Err(err) = vm.write_native(a, bytes) {
                vm.release_domain_storage(a)?;
                return Err(err);
            }
            a
        };
        if let Some(old) = self.views.insert(k, Slice { addr, n, ..Slice::default() }) {
            old.release(vm)?
        }
        Ok(())
    }
    fn vertices(&self) -> usize {
        self.raw19.as_ref().map_or_else(|| self.views.get(&0).map_or(0, |v| v.n), raw19::Raw::count)
    }
    fn install_aliases(&mut self, vm: &mut Runtime) -> R<()> {
        let Some(raw) = &self.raw19 else { return Ok(()) };
        for k in 0..12 {
            if let Some(view) = raw.alias(k)? {
                if let Some(old) = self.views.insert(k as i32, view) {
                    old.release(vm)?;
                }
            }
        }
        self.authored_primary_stride = Some(raw.primary_stride());
        Ok(())
    }
    fn replace_raw(&mut self, vm: &mut Runtime, next: raw19::Raw) -> R<()> {
        if let Some(old) = self.raw19.replace(next) {
            old.release(vm)?;
        }
        self.install_aliases(vm)
    }
    fn resize(&mut self, vm: &mut Runtime, n: usize) -> R<()> {
        if n == self.vertices() {
            return Ok(());
        }
        if let Some(raw) = &self.raw19 {
            let next = raw.resized(vm, n)?;
            self.authored = true;
            return self.replace_raw(vm, next);
        }
        let mut next = Self {
            authored_primary_stride: self.authored_primary_stride,
            ..Self::default()
        };
        for (&k, &view) in &self.views {
            if k == INDEX || k == POSE {
                continue;
            }
            let mut data = view.read(vm, k)?;
            data.resize(n * stride(k)?, 0);
            if let Err(err) = next.set(vm, k, &data) {
                next.release(vm)?;
                return Err(err);
            }
        }
        for k in [INDEX, POSE] {
            if let Some(s) = self.views.remove(&k) {
                next.views.insert(k, s);
            }
        }
        std::mem::replace(self, next).release(vm)
    }
}
#[derive(Default)]
struct Deform {
    sprite: i32,
    buffers: Channels,
    published: Option<Vec<u8>>,
    borrowed_2019: Option<NativeBufferBorrow>,
    matrices: Vec<glam::Mat4>,
    bounds: Option<(Vec3, Vec3)>,
}
#[derive(Default)]
pub(crate) struct Storage {
    data: HashMap<i32, Channels>,
    pub(super) outlines: HashMap<(i32,usize),(usize,i32)>,
    bones: HashMap<i32, RootedObject>,
    deform: HashMap<i32, Deform>,
    pub snap: f32,
    /// 2019 SpriteRendererGroup: GameObject-less sprite renderers.
    pub group: Vec<GroupSprite>,
}

/// One SpriteIntermediateRendererInfo row (56CD30): drawn every frame by
/// the sprite pass until the group is cleared or replaced.
#[derive(Clone, Debug)]
pub(crate) struct GroupSprite {
    pub sprite: i32,
    pub texture: i32,
    pub material: i32,
    pub color: [f32; 4],
    pub matrix: glam::Mat4,
    pub layer: i32,
    pub sorting_layer: i32,
    pub sorting_order: i32,
}
impl Storage {
    pub(super) fn clear_outlines(&mut self, vm: &mut Runtime, id:i32, index:Option<usize>)->R<()> {
        let keys: Vec<_> = self.outlines.keys().copied()
            .filter(|&(owner,i)| owner==id && index.is_none_or(|target| target==i)).collect();
        for key in keys {
            if let Some((ptr,_))=self.outlines.remove(&key) {
                vm.release_domain_storage(ptr)?;
            }
        }
        Ok(())
    }
    pub(super) fn invalidate(&mut self, vm: &mut Runtime, id: i32) -> R<()> {
        if let Some(data) = self.data.remove(&id) {
            data.release(vm)?;
        }
        let ids = self
            .deform
            .iter()
            .filter_map(|(&rid, d)| (d.sprite == id).then_some(rid))
            .collect::<Vec<_>>();
        for rid in ids {
            self.clear_renderer(vm, rid)?;
        }
        Ok(())
    }
    fn clear_renderer(&mut self, vm: &mut Runtime, rid: i32) -> R<()> {
        if let Some(d) = self.deform.remove(&rid) {
            d.buffers.release(vm)?;
        }
        Ok(())
    }
    pub(crate) fn remove(&mut self, vm: &mut Runtime, id: i32) -> R<()> {
        self.clear_outlines(vm,id,None)?;
        self.bones.remove(&id);
        self.invalidate(vm, id)?;
        self.clear_renderer(vm, id)
    }
    pub(super) fn bounds(&self, id: i32) -> Option<(Vec3, Vec3)> {
        self.deform.get(&id)?.bounds
    }
}
/// The unweighted 2019.4 Sprite layout verified in KKS's retail UI CAB:
/// positions are float3 in stream 0, UV0 is float2 in stream 1, and the
/// second stream begins on a 16-byte boundary. One UInt16 triangle
/// submesh covers the exact index buffer. There is no conversion of
/// authored coordinates or winding. Leave other layouts on their
/// existing path until their packing and skin data are verified.
fn kks_ui_channels(f: &crate::managed::Fields) -> Option<(&[u8], &[u8], &[u8])> {
    use crate::managed::Value;
    // Runtime OverrideGeometry takes precedence over serialized source.
    if f.get("crysirror:geometry").is_some() { return None; }
    let rd = f.fields("m_RD")?;
    let vd = rd.fields("m_VertexData")?;
    let vertices = usize::try_from(vd.int("m_VertexCount")?).ok()?;
    if !(1..=usize::from(u16::MAX)).contains(&vertices) { return None; }
    let descriptors = vd.array("m_Channels")?;
    if descriptors.len() != 14 { return None; }
    for (index, desc) in descriptors.iter().enumerate() {
        let Value::Struct(desc) = desc else { return None };
        match index {
            0 | 4 => {
                let stream = i64::from(index == 4);
                let dim = if index == 4 { 2 } else { 3 };
                if (desc.int("stream"), desc.int("offset"), desc.int("format"), desc.int("dimension"))
                    != (Some(stream), Some(0), Some(0), Some(dim))
                { return None; }
            }
            _ => if desc.int("dimension") != Some(0) { return None; }
        }
    }
    let Value::Bytes(vertices_bytes) = vd.get("m_DataSize")? else { return None };
    let Value::Bytes(indices) = rd.get("m_IndexBuffer")? else { return None };
    let [Value::Struct(sub)] = rd.array("m_SubMeshes")? else { return None };
    let positions_len = vertices.checked_mul(12)?;
    let uv_start = positions_len.checked_add(15)? & !15;
    let uv_end = uv_start.checked_add(vertices.checked_mul(8)?)?;
    let triangles = usize::try_from(sub.int("indexCount")?).ok()?;
    if uv_end != vertices_bytes.len()
        || triangles == 0 || triangles % 3 != 0 || triangles.checked_mul(2)? != indices.len()
        || sub.int("firstByte") != Some(0) || sub.int("topology") != Some(0)
        || sub.int("baseVertex") != Some(0) || sub.int("firstVertex") != Some(0)
        || sub.int("vertexCount") != Some(vertices as i64)
        || indices.chunks_exact(2).any(|a| usize::from(u16::from_le_bytes([a[0], a[1]])) >= vertices)
    { return None; }
    Some((&vertices_bytes[..positions_len], &vertices_bytes[uv_start..uv_end], indices))
}

/// SpriteChannelInfo, SpriteBone and the raw extensions moved out of
/// Experimental together in 2019.3 and use VertexAttribute since.
pub(super) fn u2d_2019(version: &str) -> bool {
    let mut parts = version.split('.').map_while(|p| p.parse::<u32>().ok());
    (parts.next().unwrap_or(0), parts.next().unwrap_or(0)) >= (2019, 3)
}

/// Channels of a serialized sprite whose vertex and index streams are
/// self-consistent: its raw vertex buffer, triangle list and bind poses.
fn cooked(vm: &mut Runtime, f: &crate::managed::Fields) -> R<Option<Channels>> {
    use crate::managed::Value;
    // Runtime OverrideGeometry takes precedence over serialized source.
    if f.get("crysirror:geometry").is_some() {
        return Ok(None);
    }
    let Some(rd) = f.fields("m_RD") else { return Ok(None) };
    let Some(Value::Bytes(indices)) = rd.get("m_IndexBuffer") else { return Ok(None) };
    let Ok(Some(raw)) = raw19::Raw::serialized(vm, f) else { return Ok(None) };
    let vertices = raw.count();
    if indices.is_empty()
        || indices.len() % 6 != 0
        || indices.chunks_exact(2).any(|i| usize::from(u16::from_le_bytes([i[0], i[1]])) >= vertices)
    {
        raw.release(vm)?;
        return Ok(None);
    }
    let mut poses = Vec::new();
    for pose in rd.array("m_Bindpose").unwrap_or_default() {
        let Value::Struct(m) = pose else { continue };
        // Matrix4x4 is column-major in memory and named row, column on disk.
        for (column, row) in (0..4).flat_map(|c| (0..4).map(move |r| (c, r))) {
            let v = m.float(&format!("e{row}{column}")).unwrap_or(if row == column { 1.0 } else { 0.0 });
            poses.extend((v as f32).to_le_bytes());
        }
    }
    let indices = indices.clone();
    let mut channels = Channels::default();
    let filled = channels.replace_raw(vm, raw).and_then(|()| channels.set(vm, INDEX, &indices)).and_then(|()| {
        if poses.is_empty() { Ok(()) } else { channels.set(vm, POSE, &poses) }
    });
    if let Err(err) = filled {
        channels.release(vm)?;
        return Err(err);
    }
    Ok(Some(channels))
}
fn experimental_positions(version: &str) -> bool {
    version.starts_with("2019.1.") || version.starts_with("2019.2.")
}

fn initial(e: &Engine, vm: &mut Runtime, id: i32) -> R<()> {
    if e.gfx()?.sprites.data.contains_key(&id) {
        return Ok(());
    }
    if u2d_2019(&e.unity_version) {
        let cooked = props::with_fields(e, id, |f, _| {
            let Some((_, _, idx)) = kks_ui_channels(f) else { return Ok(None) };
            let raw = raw19::Raw::serialized(vm, f)?
                .ok_or_else(|| host("cannot recover verified 2019 sprite stream"))?;
            Ok::<_, crysirror_dotnet::clr::Error>(Some((raw, idx.to_vec())))
        })??;
        if let Some((raw, indices)) = cooked {
            let mut channels = Channels::default();
            channels.replace_raw(vm, raw)?;
            if let Err(err) = channels.set(vm, INDEX, &indices) {
                channels.release(vm)?;
                return Err(err);
            }
            // Data APIs get real bytes. Presentation still needs independent
            // atlas-transform and SpriteRenderer comparison before changing
            // the default submission path.
            channels.authored = false;
            e.gfx()?.sprites.data.insert(id, channels);
            return Ok(());
        }
    }
    if u2d_2019(&e.unity_version) || experimental_positions(&e.unity_version) {
        if let Some(mut channels) = props::with_fields(e, id, |f, _| self::cooked(vm, f))?? {
            channels.authored = false;
            e.gfx()?.sprites.data.insert(id, channels);
            return Ok(());
        }
    }
    let obj = e.world()?.wrapper_opt(Some(id));
    let mut c = Channels::default();
    let result = (|| -> R<()> {
        for (what, k) in [(0, 0), (1, 4), (2, INDEX)] {
            let raw = material::raw_quad(e, vm, &obj, what)?
                .ok_or_else(|| host("missing sprite geometry"))?;
            let values = vm.array_values(&raw)?;
            let mut bytes = Vec::new();
            for v in values {
                if k == INDEX {
                    bytes.extend((v.as_i32()? as u16).to_le_bytes())
                } else {
                    let pos = e.layouts.vec2(vm, &v)?;
                    bytes.extend(pos.x.to_le_bytes());
                    bytes.extend(pos.y.to_le_bytes());
                    if k == 0 {
                        bytes.extend([0; 4]);
                    }
                }
            }
            c.set(vm, k, &bytes)?;
        }
        Ok(())
    })();
    if let Err(err) = result {
        c.release(vm)?;
        return Err(err);
    }
    if u2d_2019(&e.unity_version) {
        // Preserve existing legacy presenter fallback for unsupported
        // serialized layouts: do not publish a fabricated raw vertex buffer.
        let has_serialized_data = props::with_fields(e, id, |f, _| {
            f.get("crysirror:geometry").is_none()
                && f.fields("m_RD").and_then(|rd| rd.fields("m_VertexData")).is_some()
        })?;
        if !has_serialized_data {
            let raw = raw19::Raw::synthetic(vm, &c)?;
            c.replace_raw(vm, raw)?;
        }
    }
    c.authored = false;
    e.gfx()?.sprites.data.insert(id, c);
    Ok(())
}
/// The `SpriteBone` hierarchy authored in the sprite editor.
fn serialized_bones(e: &Engine, vm: &mut Runtime, id: i32, owner: &str) -> R<Vec<Value>> {
    let bones = props::with_fields(e, id, |f, _| f.array("m_Bones").unwrap_or_default().to_vec())?;
    let mut out = Vec::with_capacity(bones.len());
    for bone in &bones {
        let crate::managed::Value::Struct(bone) = bone else { continue };
        let empty = super::text::make_struct(e, vm, owner, &[])?;
        let position = props::floats(bone.get("position"), 3).unwrap_or_else(|| vec![0.0; 3]);
        let rotation = props::floats(bone.get("rotation"), 4).unwrap_or_else(|| vec![0.0, 0.0, 0.0, 1.0]);
        let mut values = vec![
            ("m_Name", e.string(vm, bone.string("name").unwrap_or_default())?.unwrap_or(Value::Null)),
            ("m_Position", e.layouts.make(vm, "UnityEngine.Vector3", &position)?),
            ("m_Rotation", e.layouts.make(vm, "UnityEngine.Quaternion", &rotation)?),
            ("m_Length", Value::F32(bone.float("length").unwrap_or(0.0) as f32)),
            ("m_ParentId", Value::I32(bone.int("parentId").unwrap_or(-1) as i32)),
        ];
        // The editor's identity and tint arrived in 2021.1.
        if super::extras::get_field(vm, &empty, "m_Guid").is_ok() {
            values.push(("m_Guid", e.string(vm, bone.string("guid").unwrap_or_default())?.unwrap_or(Value::Null)));
            let rgba = bone.fields("color").and_then(|c| c.int("rgba")).unwrap_or(-1) as u32;
            let [r, g, b, a] = rgba.to_le_bytes().map(|c| Value::I32(c.into()));
            let color = super::text::make_struct(e, vm, "UnityEngine.Color32", &[("r", r), ("g", g), ("b", b), ("a", a)])?;
            values.push(("m_Color", color));
        }
        out.push(super::text::make_struct(e, vm, owner, &values)?);
    }
    Ok(out)
}
fn info(e: &Engine, vm: &mut Runtime, out: &Value, k: i32, s: Slice) -> R<()> {
    write_info(e, vm, out, s.addr, s.n, 0, stride(k)?)
}
fn write_info(e: &Engine, vm: &mut Runtime, out: &Value, ptr: usize, count: usize, offset: usize, step: usize) -> R<()> {
    let owner = if u2d_2019(&e.unity_version) {
        "UnityEngine.U2D.SpriteChannelInfo"
    } else {
        "UnityEngine.Experimental.U2D.SpriteChannelInfo"
    };
    let ty = e.managed_type(vm, owner)?;
    let Value::Struct(mut v) = vm.default_value(&ty)? else {
        return Err(host("SpriteChannelInfo layout"));
    };
    for f in vm.instance_fields(&ty)? {
        let value = match vm.assembly(f.assembly)?.field(f.token)?.name.as_str() {
            "m_Buffer" => Value::NativeInt(ptr as isize),
            "m_Count" => Value::I32(count as i32),
            "m_Stride" => Value::I32(step as i32),
            "m_Offset" => Value::I32(offset as i32),
            _ => return Err(host("unknown SpriteChannelInfo field")),
        };
        v.fields.insert(f, value);
    }
    put(vm, out, Value::Struct(v))
}
fn scalar(bytes: &[u8]) -> f32 {
    f32::from_le_bytes(bytes[..4].try_into().unwrap())
}
fn pair(bytes: &[u8]) -> Vec2 {
    Vec2::new(scalar(bytes), scalar(&bytes[4..]))
}
fn indices(bytes: &[u8]) -> impl Iterator<Item = usize> + '_ {
    bytes
        .chunks_exact(2)
        .map(|v| u16::from_le_bytes([v[0], v[1]]) as usize)
}
pub(super) fn managed(e: &Engine, vm: &mut Runtime, this: &Value, what: u8) -> R<Option<Value>> {
    let id = e.world()?.id(this)?;
    let k = [0, 4, INDEX][what as usize];
    let Some(view) = e
        .gfx()?
        .sprites
        .data
        .get(&id)
        .and_then(|d| d.views.get(&k))
        .copied()
    else {
        return Ok(None);
    };
    let bytes = view.read(vm, k)?;
    let (ty, items) = if k == INDEX {
        (
            vm.builtin("System.UInt16"),
            indices(&bytes).map(|i| Value::I32(i as i32)).collect(),
        )
    } else {
        (
            e.layouts.get(vm, "UnityEngine.Vector2")?.ty,
            bytes
                .chunks_exact(stride(k)?)
                .map(|s| e.layouts.new_vec2(vm, pair(s)))
                .collect::<R<Vec<_>>>()?,
        )
    };
    Ok(Some(Value::Object(vm.new_array(ty, items)?)))
}
/// Retail 56B2A0 snaps the submission matrix translation (all three
/// coordinates), not each vertex. CVTPS2DQ uses nearest-even integer rounding.
pub(crate) fn snap_translation_2019(matrix: &mut glam::Mat4, spacing: f32) {
    if spacing == 0. || !spacing.is_finite() {
        return;
    }
    let round = |v: f32| {
        let x = (v / spacing).round_ties_even();
        let n = if (-2147483648. ..2147483648.).contains(&x) { x as i32 } else { i32::MIN };
        n as f32 * spacing
    };
    let w = matrix.w_axis;
    matrix.w_axis = Vec4::new(round(w.x), round(w.y), round(w.z), w.w);
}

pub(crate) struct Geometry {
    pub vertices: Vec<(Vec3, Vec2, Vec4)>,
    pub triangles: Vec<[usize; 3]>,
}
pub(crate) fn geometry(e: &Engine, vm: &mut Runtime, id: i32, rid: i32) -> R<Option<Geometry>> {
    let pose = renderer_blend::pose(e, id, rid)?;
    if pose.is_some() && !e.gfx()?.sprites.data.contains_key(&id) {
        if let Some(mut channels) = props::with_fields(e, id, |f, _| cooked(vm, f))?? {
            channels.authored = false;
            e.gfx()?.sprites.data.insert(id, channels);
        } else {
            initial(e, vm, id)?;
        }
    }
    let g = e.gfx()?;
    let Some(c) = g.sprites.data.get(&id) else {
        return Ok(None);
    };
    let deform = g.sprites.deform.get(&rid).filter(|d| d.sprite == id);
    if pose.is_none() && !c.authored && !deform.is_some_and(|d| d.published.is_some() || d.borrowed_2019.is_some() || !d.matrices.is_empty()) {
        // Inspecting the original buffers must not replace atlas packing,
        // draw-mode geometry or pivots with the editable fallback quad.
        return Ok(None);
    }
    let read = |vm: &mut Runtime, k| c.views.get(&k).copied().unwrap_or_default().read(vm, k);
    let pos = if let Some(view) = deform.and_then(|d| d.borrowed_2019) {
        vm.read_native_buffer_borrow(view)?
    } else if let Some(p) = deform.and_then(|d| d.published.as_ref()) {
        p.clone()
    } else {
        read(vm, 0)?
    };
    let uv = read(vm, 4)?;
    let colors = read(vm, 3)?;
    let idx = read(vm, INDEX)?;
    let mut vertices = pos
        .chunks_exact(12)
        .enumerate()
        .map(|(i, p)| {
            let col = colors.get(i * 4..i * 4 + 4).map_or(Vec4::ONE, |b| {
                Vec4::new(b[0] as f32, b[1] as f32, b[2] as f32, b[3] as f32) / 255.
            });
            (
                pair(p).extend(scalar(&p[8..])),
                uv.get(i * 8..i * 8 + 8).map_or(Vec2::ZERO, pair),
                col,
            )
        })
        .collect::<Vec<_>>();
    // A published deformation stream already contains final positions.
    if let Some(pose) = pose
        && !deform.is_some_and(|d| d.published.is_some() || d.borrowed_2019.is_some())
    {
        pose.apply(&mut vertices)?;
    }
    if let Some(d) = deform
        && !d.matrices.is_empty() && d.published.is_none() && d.borrowed_2019.is_none()
        && let Some(raw) = &c.raw19
    {
        raw.skin(vm, &d.matrices, &mut vertices)?;
    }
    let triangles = idx
        .chunks_exact(6)
        .map(|s| {
            let mut i = indices(s);
            [i.next().unwrap(), i.next().unwrap(), i.next().unwrap()]
        })
        .collect::<Vec<_>>();
    if idx.len() % 6 != 0 || triangles.iter().flatten().any(|&i| i >= vertices.len()) {
        return Err(host("invalid sprite triangle data"));
    }
    Ok(Some(Geometry {
        vertices,
        triangles,
    }))
}

fn renderer_sprite(e: &Engine, vm: &mut Runtime, rid: i32) -> R<i32> {
    let sid = props::object_id(e, vm, rid, "m_Sprite")?
        .ok_or_else(|| host("SpriteRenderer missing sprite"))?;
    initial(e, vm, sid)?;
    let mut g = e.gfx()?;
    if g.sprites.deform.get(&rid).is_some_and(|d| d.sprite != sid) {
        g.sprites.clear_renderer(vm, rid)?;
    }
    g.sprites.deform.entry(rid).or_default().sprite = sid;
    Ok(sid)
}
fn install_renderer_2019(vm: &mut Runtime, e: &Shared) {
    fn renderer(e: &Engine, value: &Value) -> R<i32> {
        let world = e.world()?;
        let id = world.try_id(value).ok_or_else(crate::native::world::null_reference)?;
        if world.obj(id)?.class != 212 {
            return Err(host("expected SpriteRenderer"));
        }
        Ok(id)
    }
    fn deform(e: &Engine, vm: &mut Runtime, rid: i32, address: usize, n: usize) -> R<()> {
        // RVA 7004a0 leaves any existing pointer unchanged if there is no
        // Sprite, or a secondary-only attribute has entered stream 0.
        if props::object_id(e, vm, rid, "m_Sprite")?.is_none() {
            return Ok(());
        }
        let sid = renderer_sprite(e, vm, rid)?;
        let experimental = experimental_positions(&e.unity_version);
        let (length, vertices) = {
            let g = e.gfx()?;
            let channels = &g.sprites.data[&sid];
            let vertices = channels.vertices();
            let length = if experimental {
                if channels.raw19.as_ref().is_some_and(|raw| !raw.position_only()) {
                    return Ok(());
                }
                vertices.checked_mul(12).ok_or_else(|| host("Sprite vertex size overflow"))?
            } else {
                let raw = channels.raw19.as_ref().ok_or_else(|| host("unsupported Sprite deformation layout"))?;
                let Some(len) = raw.deformable_positions_size()? else {
                    return Ok(());
                };
                len
            };
            (length, vertices)
        };
        // Only the 2019.3+ API has a byte overload alongside Vector3.
        if n != vertices && (experimental || n != length) {
            return Err(host("Sprite deformable stream length does not match"));
        }
        let borrow = if address == 0 || length == 0 {
            None
        } else {
            Some(vm.borrow_native_buffer(address, length)?)
        };
        e.gfx()?.sprites.deform.get_mut(&rid).unwrap().borrowed_2019 = borrow;
        Ok(())
    }
    fn bound(e: &Engine, vm: &mut Runtime, rid: i32, bounds: (Vec3, Vec3)) -> R<()> {
        let sprite = props::object_id(e, vm, rid, "m_Sprite")?.unwrap_or_default();
        let mut g = e.gfx()?;
        if g.sprites.deform.get(&rid).is_some_and(|d| d.sprite != sprite) {
            g.sprites.clear_renderer(vm, rid)?;
        }
        let d = g.sprites.deform.entry(rid).or_default();
        d.sprite = sprite;
        d.bounds = Some(bounds);
        Ok(())
    }
    let experimental = experimental_positions(&e.unity_version);
    let owner = if experimental { RENDER } else { RENDER_2019 };
    on(vm, e, owner, &["SetDeformableBuffer"], 3, true, |e, vm, a| {
        let rid = renderer(e, &a[0])?;
        let n = usize::try_from(a[2].as_i32()?).map_err(|_| host("negative deformation count"))?;
        let address = usize::try_from(a[1].as_native_int()?).map_err(|_| host("negative Sprite deformation buffer"))?;
        deform(e, vm, rid, address, n)?;
        Ok(None)
    });
    if experimental {
        // AABB and deactivation already use the Experimental owner below.
        return;
    }
    // These two original operations change independent state. Setting an
    // override does not require a Sprite, and deactivation clears both.
    on(vm, e, RENDER_2019, &["SetLocalAABB_Injected"], 2, true, |e, vm, a| {
        let rid = renderer(e, &a[0])?;
        let bounds = mesh::read_bounds(e, vm, &a[1])?;
        bound(e, vm, rid, bounds)?;
        Ok(None)
    });
    // Parallel arrays of renderers, buffer addresses, byte sizes and Bounds.
    on(vm, e, RENDER_2019, &["SetBatchDeformableBufferAndLocalAABBArray"], 5, true, |e, vm, a| {
        let renderers = vm.array_values(&a[0])?;
        let count = usize::try_from(a[4].as_i32()?).map_err(|_| host("negative sprite renderer count"))?;
        if count > renderers.len() {
            return Err(host("sprite deformation batch exceeds its renderers"));
        }
        let [buffers, sizes, bounds] = [1, 2, 3].map(|i| a[i].as_native_int().map(|p| p as usize));
        let (buffers, sizes, bounds) = if count == 0 {
            Default::default()
        } else {
            (vm.read_native(buffers?, count * 8)?, vm.read_native(sizes?, count * 4)?, vm.read_native(bounds?, count * 24)?)
        };
        for (i, value) in renderers.iter().take(count).enumerate() {
            let rid = renderer(e, value)?;
            let address = u64::from_le_bytes(buffers[i * 8..][..8].try_into().unwrap()) as usize;
            let size = i32::from_le_bytes(sizes[i * 4..][..4].try_into().unwrap());
            let f = |at: usize| scalar(&bounds[i * 24 + at * 4..]);
            deform(e, vm, rid, address, usize::try_from(size).map_err(|_| host("negative deformation size"))?)?;
            bound(e, vm, rid, (Vec3::new(f(0), f(1), f(2)), Vec3::new(f(3), f(4), f(5))))?;
        }
        Ok(None)
    });
    on(vm, e, RENDER_2019, &["IsUsingDeformableBuffer"], 2, true, |e, vm, a| {
        let rid = renderer(e, &a[0])?;
        let address = a[1].as_native_int()? as usize;
        let current = e.gfx()?.sprites.deform.get(&rid).and_then(|d| d.borrowed_2019);
        Ok(boolean(match current {
            Some(current) => vm.borrow_native_buffer(address, current.len()).is_ok_and(|b| b == current),
            None => address == 0,
        }))
    });
    on(vm, e, RENDER_2019, &["DeactivateDeformableBuffer"], 1, true, |e, vm, a| {
        let rid = renderer(e, &a[0])?;
        let mut g = e.gfx()?;
        // 2023.2 Linux 0xa8d2c0 resets the CPU pointer and AABB, not
        // the separately owned palette at +0x240.
        if let Some(d) = g.sprites.deform.get_mut(&rid) && !d.matrices.is_empty() {
            d.bounds = None;
            d.borrowed_2019 = None;
            d.published = None;
        } else {
            g.sprites.clear_renderer(vm, rid)?;
        }
        Ok(None)
    });
}

fn install_group_2019(vm: &mut Runtime, e: &Shared) {
    const GROUP: &str = "UnityEngine.Experimental.U2D.SpriteRendererGroup";
    // 56CD30 replaces the group with `count` renderers; 56D110 clears it.
    on(vm, e, GROUP, &["AddRenderers"], 2, true, |e, vm, a| {
        let count = usize::try_from(a[1].as_i32()?).map_err(|_| host("negative sprite renderer count"))?;
        let ty = e.managed_type(vm, "UnityEngine.Experimental.U2D.SpriteIntermediateRendererInfo")?;
        let blank = vm.default_value(&ty)?;
        let size = vm.native_value_image(&ty, &blank)?.len();
        let base = a[0].as_native_int()? as usize;
        let mut rows = Vec::with_capacity(count);
        for i in 0..count {
            let bytes = vm.read_native(base + i * size, size)?;
            let v = vm.native_value_from_image(&ty, &bytes)?;
            let m = |vm: &Runtime, name: &str| super::physics::member(vm, &v, name);
            let (color, transform) = (m(vm, "Color")?, m(vm, "Transform")?);
            rows.push(GroupSprite {
                sprite: m(vm, "SpriteID")?.as_i32()?,
                texture: m(vm, "TextureID")?.as_i32()?,
                material: m(vm, "MaterialID")?.as_i32()?,
                color: e.layouts.color(vm, &color)?,
                matrix: e.layouts.mat4(vm, &transform)?,
                layer: m(vm, "Layer")?.as_i32()?,
                sorting_layer: m(vm, "SortingLayer")?.as_i32()?,
                // SceneCullingMask selects editor scenes; player cameras pass all.
                sorting_order: m(vm, "SortingOrder")?.as_i32()?,
            });
        }
        e.gfx()?.sprites.group = rows;
        Ok(None)
    });
    on(vm, e, GROUP, &["Clear"], 0, true, |e, _, _| {
        e.gfx()?.sprites.group.clear();
        Ok(None)
    });
}

pub(super) fn install(vm: &mut Runtime, e: &Shared) {
    attachments::install(vm, e);
    clipper::install(vm, e);
    skinning::install(vm, e);
    modern_sort_point::install(vm, e);
    modern_color::install(vm, e);
    modern_flip::install(vm, e);
    shader_value::install(vm, e);
    if u2d_2019(&e.unity_version) {
        install_group_2019(vm, e);
    }
    let profile_2019 = u2d_2019(&e.unity_version);
    if profile_2019 || experimental_positions(&e.unity_version) {
        install_renderer_2019(vm, e);
    }
    let data_owner = if profile_2019 { DATA_2019 } else { DATA };
    let snap_owner = if profile_2019 { "UnityEngine.U2D.PixelPerfectRendering" } else { SNAP };
    let bone_owner = if profile_2019 { "UnityEngine.U2D.SpriteBone" } else { BONE };
    on(
        vm,
        e,
        snap_owner,
        &["get_pixelSnapSpacing"],
        0,
        true,
        |e, _, _| Ok(Some(Value::F32(e.gfx()?.sprites.snap))),
    );
    on(
        vm,
        e,
        snap_owner,
        &["set_pixelSnapSpacing"],
        1,
        true,
        |e, _, a| {
            e.gfx()?.sprites.snap = f32_arg(&a[0])?;
            Ok(None)
        },
    );
    for (name, arity, k) in [
        ("GetChannelInfo_Injected", 3, -1),
        ("GetIndicesInfo_Injected", 2, INDEX),
        ("GetBindPoseInfo_Injected", 2, POSE),
        ("GetBoneWeightsInfo_Injected", 2, WEIGHT),
    ] {
        // 2019's new VertexAttribute enumerates separate blend channels
        // absent from the 2018 enum. Migrate indices and poses, not generic
        // channel methods until the raw 2019 blend-stream ABI is verified.
        if profile_2019 && !matches!(k, INDEX | POSE) { continue; }
        on(vm, e, data_owner, &[name], arity, true, move |e, vm, a| {
            let id = e.world()?.id(&a[0])?;
            initial(e, vm, id)?;
            let k = if k < 0 { attribute(&a[1])? } else { k };
            let s = e.gfx()?.sprites.data[&id]
                .views
                .get(&k)
                .copied()
                .unwrap_or_default();
            info(e, vm, &a[arity - 1], k, s)?;
            Ok(None)
        });
    }
    for (name, k) in [
        ("SetChannelData", -1),
        ("SetIndicesData", INDEX),
        ("SetBindPoseData", POSE),
        ("SetBoneWeightsData", WEIGHT),
    ] {
        if profile_2019 && !matches!(k, INDEX | POSE) { continue; }
        on(vm, e, data_owner, &[name], 3, true, move |e, vm, a| {
            let id = e.world()?.id(&a[0])?;
            initial(e, vm, id)?;
            let vertices = e.gfx()?.sprites.data[&id].vertices();
            let (k, n, src) = if k < 0 {
                (attribute(&a[1])?, vertices, &a[2])
            } else {
                (k, count(a[2].as_i32()?)?, &a[1])
            };
            if k == WEIGHT && n != vertices {
                return Err(host("bone weights must match sprite vertex count"));
            }
            let bytes = if n == 0 {
                vec![]
            } else {
                vm.read_native(src.as_native_int()? as usize, n * stride(k)?)?
            };
            e.gfx()?
                .sprites
                .data
                .get_mut(&id)
                .unwrap()
                .set(vm, k, &bytes)?;
            Ok(None)
        });
    }
    if profile_2019 {
        let key = |val: &Value| -> R<usize> {
            let k = val.as_i32()?;
            if !(0..14).contains(&k) { return Err(host("invalid 2019 sprite vertex attribute")); }
            Ok(k as usize)
        };
        on(vm, e, DATA_2019, &["HasVertexAttribute"], 2, true, move |e, vm, a| {
            let id = e.world()?.id(&a[0])?;
            initial(e, vm, id)?;
            if a[1].as_i32()? == -1 { return Ok(boolean(false)); }
            let k = key(&a[1])?;
            let g = e.gfx()?;
            let raw = g.sprites.data[&id].raw19.as_ref().ok_or_else(|| host("missing 2019 sprite vertex buffer"))?;
            Ok(boolean(raw.has(k)))
        });
        on(vm, e, DATA_2019, &["GetChannelInfo_Injected"], 3, true, move |e, vm, a| {
            let id = e.world()?.id(&a[0])?;
            initial(e, vm, id)?;
            let k = key(&a[1])?;
            let g = e.gfx()?;
            let raw = g.sprites.data[&id].raw19.as_ref().ok_or_else(|| host("missing 2019 sprite vertex buffer"))?;
            raw.info(e, vm, &a[2], k)?;
            Ok(None)
        });
        on(vm, e, DATA_2019, &["SetChannelData"], 3, true, move |e, vm, a| {
            let id = e.world()?.id(&a[0])?;
            initial(e, vm, id)?;
            let k = key(&a[1])?;
            let mut g = e.gfx()?;
            let channels = g.sprites.data.get_mut(&id).ok_or_else(|| host("missing 2019 sprite vertex channels"))?;
            let raw = channels.raw19.as_mut().ok_or_else(|| host("missing 2019 sprite vertex buffer"))?;
            raw.set(vm, k, a[2].as_native_int()? as usize)?;
            channels.install_aliases(vm)?;
            channels.authored = true;
            Ok(None)
        });
        on(vm, e, data_owner, &["GetPrimaryVertexStreamSize"], 1, true, |e, vm, a| {
            let id = e.world()?.id(&a[0])?;
            initial(e, vm, id)?;
            let g = e.gfx()?;
            let c = &g.sprites.data[&id];
            // Native KKS RVA 0x5699c0 multiplies primary stride by count.
            let stride = c.authored_primary_stride
                .ok_or_else(|| host("Sprite primary stream layout not supported"))?;
            let bytes = c.vertices().checked_mul(stride)
                .and_then(|n| i32::try_from(n).ok())
                .ok_or_else(|| host("Sprite primary stream exceeds Int32"))?;
            Ok(Some(Value::I32(bytes)))
        });
    }
    on(vm, e, data_owner, &["GetVertexCount"], 1, true, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        initial(e, vm, id)?;
        Ok(Some(Value::I32(
            e.gfx()?.sprites.data[&id].vertices() as i32
        )))
    });
    on(vm, e, data_owner, &["SetVertexCount"], 2, true, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        let n = count(a[1].as_i32()?)?;
        initial(e, vm, id)?;
        let mut g = e.gfx()?;
        let s = &mut g.sprites;
        if s.data[&id].vertices() != n {
            s.data.get_mut(&id).unwrap().resize(vm, n)?;
            let ids = s
                .deform
                .iter()
                .filter_map(|(&i, d)| (d.sprite == id).then_some(i))
                .collect::<Vec<_>>();
            for i in ids {
                s.clear_renderer(vm, i)?;
            }
        }
        Ok(None)
    });
    on(vm, e, DATA, &["HasVertexAttribute"], 2, true, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        initial(e, vm, id)?;
        Ok(boolean(
            e.gfx()?.sprites.data[&id]
                .views
                .contains_key(&attribute(&a[1])?),
        ))
    });
    for set in [false, true] {
        on(
            vm,
            e,
            data_owner,
            &[if set { "SetBoneData" } else { "GetBoneInfo" }],
            if set { 2 } else { 1 },
            true,
            move |e, vm, a| {
                let id = e.world()?.id(&a[0])?;
                let ty = e.managed_type(vm, bone_owner)?;
                let values = if set {
                    vm.array_values(&a[1])?
                } else if let Some(v) = e.gfx()?.sprites.bones.get(&id) {
                    vm.array_values(&Value::Object(v.object()))?
                } else {
                    serialized_bones(e, vm, id, bone_owner)?
                };
                let arr = vm.new_array(ty, values)?;
                if set {
                    e.gfx()?.sprites.bones.insert(id, vm.root(arr)?);
                    Ok(None)
                } else {
                    Ok(Some(Value::Object(arr)))
                }
            },
        );
    }
    on(
        vm,
        e,
        RENDER,
        &["GetDeformableChannelInfo_Injected"],
        3,
        true,
        |e, vm, a| {
            let rid = e.world()?.id(&a[0])?;
            let sid = renderer_sprite(e, vm, rid)?;
            let k = attribute(&a[1])?;
            let s = {
                let mut g = e.gfx()?;
                let state = &mut g.sprites;
                let source = state.data[&sid].views.get(&k).copied().unwrap_or_default();
                let c = &mut state.deform.get_mut(&rid).unwrap().buffers;
                if !c.views.contains_key(&k) {
                    let bytes = source.read(vm, k)?;
                    c.set(vm, k, &bytes)?;
                }
                c.views[&k]
            };
            info(e, vm, &a[2], k, s)?;
            Ok(None)
        },
    );
    on(
        vm,
        e,
        RENDER,
        &["UpdateDeformableBuffer_Injected"],
        2,
        true,
        |e, vm, a| {
            let rid = e.world()?.id(&a[0])?;
            jobs::complete_all(e, vm)?;
            renderer_sprite(e, vm, rid)?;
            let mut g = e.gfx()?;
            let d = g.sprites.deform.get_mut(&rid).unwrap();
            let pos = d
                .buffers
                .views
                .get(&0)
                .ok_or_else(|| host("missing deformable positions"))?;
            d.published = Some(pos.read(vm, 0)?);
            Ok(None)
        },
    );
    on(
        vm,
        e,
        RENDER,
        &["SetLocalAABB_Injected"],
        2,
        true,
        |e, vm, a| {
            let rid = e.world()?.id(&a[0])?;
            renderer_sprite(e, vm, rid)?;
            let bounds = mesh::read_bounds(e, vm, &a[1])?;
            e.gfx()?.sprites.deform.get_mut(&rid).unwrap().bounds = Some(bounds);
            Ok(None)
        },
    );
    on(
        vm,
        e,
        RENDER,
        &["DeactivateDeformableBuffer"],
        1,
        true,
        |e, vm, a| {
            let rid = e.world()?.id(&a[0])?;
            e.gfx()?.sprites.clear_renderer(vm, rid)?;
            Ok(None)
        },
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn channel_ownership_and_renderer_isolation() -> anyhow::Result<()> {
        let e = crate::native::session::empty_engine("2018.2.21f1", [640, 480]);
        let mut vm = Runtime::with_game_config(Default::default());
        let mut c = Channels::default();
        c.set(&mut vm, 0, &[0; 36])?;
        c.set(&mut vm, INDEX, &[0, 0, 1, 0, 2, 0])?;
        c.set(&mut vm, 3, &[127; 12])?;
        let old = c.views[&0].addr;
        vm.write_native(old, &1.5f32.to_le_bytes())?;
        let mut d = Deform {
            sprite: 1,
            ..Default::default()
        };
        d.buffers.set(&mut vm, 0, &[0; 36])?;
        let deform = d.buffers.views[&0];
        vm.write_native(deform.addr, &2.5f32.to_le_bytes())?;
        d.published = Some(deform.read(&mut vm, 0)?);
        e.gfx()?.sprites.data.insert(1, c);
        e.gfx()?.sprites.deform.insert(2, d);
        let drawn = geometry(&e, &mut vm, 1, 2)?.unwrap();
        assert_eq!(drawn.triangles, vec![[0, 1, 2]]);
        assert_eq!(drawn.vertices[0].0.x, 2.5);
        assert_eq!(drawn.vertices[0].2.x, 127. / 255.);
        assert_eq!(geometry(&e, &mut vm, 1, 3)?.unwrap().vertices[0].0.x, 1.5);
        e.gfx()?.sprites.clear_renderer(&mut vm, 2)?;
        assert!(vm.read_native(deform.addr, 1).is_err());
        assert_eq!(geometry(&e, &mut vm, 1, 2)?.unwrap().vertices[0].0.x, 1.5);
        e.gfx()?
            .sprites
            .data
            .get_mut(&1)
            .unwrap()
            .resize(&mut vm, 4)?;
        assert!(vm.read_native(old, 1).is_err());
        assert_eq!(
            geometry(&e, &mut vm, 1, 2)?.unwrap().vertices[3].0,
            Vec3::ZERO
        );
        e.gfx()?.sprites.remove(&mut vm, 1)?;
        assert!(geometry(&e, &mut vm, 1, 2)?.is_none());
        Ok(())
    }
    #[test]
    #[ignore = "Unity 2018 CoreModule only"]
    fn channels_with_managed_sprite() -> anyhow::Result<()> {
        let mut vm = Runtime::with_game_config(Default::default());
        let dir = std::path::PathBuf::from(std::env::var_os("UNITY_MODULES_2018").unwrap());
        let core = vm.load_assembly(&std::fs::read(dir.join("UnityEngine.CoreModule.dll"))?)?;
        let e = crate::native::session::empty_engine("2018.2.21f1", [640, 480]);
        crate::native::bind::install(&mut vm, &e);
        let ty = e.managed_type(&vm, "UnityEngine.Sprite")?;
        let obj = vm.new_object(&ty)?;
        let id = material::new_asset(&e, &mut vm, obj, 213, "", Default::default())?;
        let invoke = |vm: &mut Runtime, name: &str, args: &[Value]| -> R<Value> {
            let h = vm.find_method(core, DATA, name, args.len() + 1)?;
            let mut a = vec![Value::Object(obj)];
            a.extend_from_slice(args);
            Ok(vm.invoke(h, &a)?.unwrap_or(Value::Null))
        };
        assert_eq!(invoke(&mut vm, "GetVertexCount", &[])?.as_i32()?, 4);
        invoke(&mut vm, "SetVertexCount", &[Value::I32(3)])?;
        let buf = vm.allocate_domain_storage(64, 16)?;
        vm.write_native(buf, &[0; 64])?;
        vm.write_native(buf, &4.25f32.to_le_bytes())?;
        invoke(
            &mut vm,
            "SetChannelData",
            &[Value::I32(0), Value::NativeInt(buf as isize)],
        )?;
        vm.write_native(buf, &[0, 0, 1, 0, 2, 0])?;
        invoke(
            &mut vm,
            "SetIndicesData",
            &[Value::NativeInt(buf as isize), Value::I32(3)],
        )?;
        let geo = geometry(&e, &mut vm, id, 0)?.unwrap();
        assert_eq!(geo.vertices[0].0.x, 4.25);
        assert_eq!(geo.triangles, vec![[0, 1, 2]]);
        let v = invoke(&mut vm, "GetChannelInfo", &[Value::I32(0)])?;
        let Value::Struct(s) = v else { panic!() };
        for (k, val) in s.fields {
            match vm.assembly(k.assembly)?.field(k.token)?.name.as_str() {
                "m_Count" => assert_eq!(val.as_i32()?, 3),
                "m_Stride" => assert_eq!(val.as_i32()?, 12),
                "m_Buffer" => assert_eq!(
                    vm.read_native(val.as_native_int()? as usize, 4)?,
                    4.25f32.to_le_bytes()
                ),
                _ => {}
            }
        }
        Ok(())
    }
    #[test]
    #[ignore = "requires original KKS 2019.4.9f1 modules in UNITY_MODULES_2019"]
    fn installed_kks_sprite_data_tables_preserve_bytes_and_copies() -> anyhow::Result<()> {
        let dir = std::path::PathBuf::from(std::env::var("UNITY_MODULES_2019")?);
        let mut vm = Runtime::with_game_config(Default::default());
        vm.load_assembly(&std::fs::read(dir.join("mscorlib.dll"))?)?;
        let core = vm.load_assembly(&std::fs::read(dir.join("UnityEngine.CoreModule.dll"))?)?;
        let e = crate::native::session::empty_engine(&std::env::var("UNITY_TEST_VERSION").unwrap_or_else(|_| "2019.4.9f1".into()), [640, 480]);
        crate::native::bind::install(&mut vm, &e);
        let ty = e.managed_type(&vm, "UnityEngine.Sprite")?;
        let obj = vm.new_object(&ty)?;
        material::new_asset(&e, &mut vm, obj, 213, "", Default::default())?;
        let invoke = |vm: &mut Runtime, method, args: &[Value]| -> anyhow::Result<Value> {
            let call = vm.find_method(core, DATA_2019, method, args.len() + 1)?;
            let mut all = vec![Value::Object(obj)];
            all.extend_from_slice(args);
            Ok(vm.invoke(call, &all)?.unwrap_or(Value::Null))
        };
        assert_eq!(invoke(&mut vm, "GetVertexCount", &[])?.as_i32()?, 4);
        invoke(&mut vm, "SetVertexCount", &[Value::I32(3)])?;
        assert_eq!(invoke(&mut vm, "GetVertexCount", &[])?.as_i32()?, 3);
        let src = vm.allocate_domain_storage(64, 16)?;
        let pointer = Value::NativeInt(src as isize);
        for (get, set, stride, count, bytes) in [
            ("GetIndicesInfo_Injected", "SetIndicesData", 2, 3, vec![2, 0, 1, 0, 0, 0]),
            ("GetBindPoseInfo_Injected", "SetBindPoseData", 64, 1, (0..64).collect()),
        ] {
            vm.write_native(src, &bytes)?;
            invoke(&mut vm, set, &[pointer.clone(), Value::I32(count)])?;
            vm.write_native(src, &vec![0; bytes.len()])?;
            let ty = vm.find_type(core, "UnityEngine.U2D.SpriteChannelInfo")?;
            let empty = vm.default_value(&ty)?;
            let slot = vm.box_value(empty, &ty)?.as_object()?;
            let _root = vm.root(slot)?;
            let address = crysirror_dotnet::clr::value::ManagedByRef::Boxed(slot);
            invoke(&mut vm, get, &[Value::ByRef(address.clone())])?;
            let Value::Struct(info) = vm.read_byref(&address)? else { anyhow::bail!("SpriteChannelInfo") };
            for (key, value) in info.fields {
                match vm.assembly(key.assembly)?.field(key.token)?.name.as_str() {
                    "m_Count" => assert_eq!(value.as_i32()?, count),
                    "m_Stride" => assert_eq!(value.as_i32()?, stride),
                    "m_Offset" => assert_eq!(value.as_i32()?, 0),
                    "m_Buffer" => assert_eq!(vm.read_native(value.as_native_int()? as usize, bytes.len())?, bytes),
                    other => anyhow::bail!("Unexpected field {other}"),
                }
            }
        }
        let ty = vm.find_type(core, "UnityEngine.U2D.SpriteBone")?;
        let Value::Struct(mut bone) = vm.default_value(&ty)? else { anyhow::bail!("SpriteBone") };
        let tk = vm.instance_fields(&ty)?.into_iter().find(|k| {
            vm.assembly(k.assembly).and_then(|a| a.field(k.token)).is_ok_and(|f| f.name == "m_Length")
        }).expect("m_Length");
        bone.fields.insert(tk, Value::F32(5.25));
        let expected = Value::Struct(bone);
        let table = Value::Object(vm.new_array(ty, vec![expected.clone()])?);
        invoke(&mut vm, "SetBoneData", std::slice::from_ref(&table))?;
        let result = invoke(&mut vm, "GetBoneInfo", &[])?;
        assert_ne!(result, table);
        assert_eq!(vm.array_values(&result)?, [expected]);
        vm.release_domain_storage(src)?;
        Ok(())
    }

}

#[test]
#[ignore = "requires original KKS 2019.4.9f1 Managed modules and UI bundle"]
fn installed_kks_tight_ui_sprite_keeps_original_primary_stream() -> anyhow::Result<()> {
    use crysirror_core::{path::{Mount, VfsPath}, state::ClientId};
    use crysirror_dotnet::clr::value::ManagedByRef;
    use std::path::PathBuf;
    let dir = PathBuf::from(std::env::var("UNITY_MODULES_2019")?);
    let root = dir.parent().and_then(std::path::Path::parent).unwrap();
    let mut vm = Runtime::with_game_config(Default::default());
    vm.load_assembly(&std::fs::read(dir.join("mscorlib.dll"))?)?;
    let core = vm.load_assembly(&std::fs::read(dir.join("UnityEngine.CoreModule.dll"))?)?;
    let e = crate::native::session::empty_engine("2019.4.9f1", [640, 480]);
    crate::native::bind::install(&mut vm, &e);
    let qa = std::env::temp_dir().join(format!("kks-ui-sprite-audit-{}", std::process::id()));
    std::fs::create_dir(&qa)?;
    let mut vfs = crysirror_runtime::vfs::DiskVfs::new(root, &qa)?;
    let client = ClientId(1);
    vfs.register(client, "unity", "kks-ui-sprite")?;
    let path = VfsPath::new(Mount::Asset, "abdata/ui/00.unity3d")?;
    let bundle = crate::bundle::Bundle::open(vfs.storage(client)?.open_asset(&path)?)?;
    let mut found = None;
    for node in bundle.nodes.iter().filter(|n| n.flags & 4 != 0) {
        let file = crate::SerializedFile::open(bundle.reader(node))?;
        if let Some(tight) = file.objects.iter().find(|o| o.path_id == -3091149200412793119) {
            assert_eq!(tight.class_id, 213);
            found = Some(file.decode(tight)?);
            break;
        }
    }
    let fields = found.expect("original KKS 24-vertex UI sprite");
    assert_eq!(fields.string("m_Name"), Some("sp_commu_08_02"));
    let rd = fields.fields("m_RD").unwrap();
    let vd = rd.fields("m_VertexData").unwrap();
    let crate::managed::Value::Bytes(bytes) = vd.get("m_DataSize").unwrap() else { anyhow::bail!("vertex stream") };
    let expected_pos = bytes[..288].to_vec();
    let expected_uv = bytes[288..480].to_vec();
    let crate::managed::Value::Bytes(idx) = rd.get("m_IndexBuffer").unwrap() else { anyhow::bail!("index stream") };
    let expected_idx = idx.clone();
    // Run the same production object load used by AssetBundle calls, not
    // just a synthetic Sprite with the serialized fields injected.
    let file = {
        let mut files = e.files()?;
        let bundle = files.open_bundle(&path, bundle)?;
        files.bundles[bundle].files.iter().copied()
            .find(|&file| files.files[file].file.objects.iter().any(|o| o.path_id == -3091149200412793119))
            .expect("resident CAB containing the original Sprite")
    };
    let id = crate::native::loader::load(&e, &mut vm, crate::native::assets::Source {
        file, path_id: -3091149200412793119,
    })?.expect("production Sprite wrapper");
    let obj = e.world()?.wrapper_opt(Some(id)).as_object()?;
    let invoke = |vm: &mut Runtime, method, args: &[Value]| -> anyhow::Result<Value> {
        let call = vm.find_method(core, DATA_2019, method, args.len() + 1)?;
        let mut all = vec![Value::Object(obj)];
        all.extend_from_slice(args);
        Ok(vm.invoke(call, &all)?.unwrap_or(Value::Null))
    };
    assert_eq!(invoke(&mut vm, "GetVertexCount", &[])?.as_i32()?, 24);
    assert_eq!(invoke(&mut vm, "GetPrimaryVertexStreamSize", &[])?.as_i32()?, 288);
    let (pos, uv) = {
        let g = e.gfx()?;
        let data = &g.sprites.data[&id];
        (data.views[&0], data.views[&4])
    };
    assert_eq!(pos.read(&mut vm, 0)?, expected_pos);
    assert_eq!(uv.read(&mut vm, 4)?, expected_uv);
    let ty = vm.find_type(core, "UnityEngine.U2D.SpriteChannelInfo")?;
    let empty = vm.default_value(&ty)?;
    let slot = vm.box_value(empty, &ty)?.as_object()?;
    let _root = vm.root(slot)?;
    let address = ManagedByRef::Boxed(slot);
    invoke(&mut vm, "GetIndicesInfo_Injected", &[Value::ByRef(address.clone())])?;
    let Value::Struct(out) = vm.read_byref(&address)? else { anyhow::bail!("index result") };
    for (key, val) in out.fields {
        match vm.assembly(key.assembly)?.field(key.token)?.name.as_str() {
            "m_Count" => assert_eq!(val.as_i32()?, 84),
            "m_Buffer" => assert_eq!(vm.read_native(val.as_native_int()? as usize, 168)?, expected_idx),
            _ => {}
        }
    }
    let vec2_ty = e.layouts.get(&mut vm, "UnityEngine.Vector2")?.ty;
    let points = [Vec2::new(1., 1.), Vec2::new(2., 1.), Vec2::new(1., 2.)]
        .into_iter().map(|p| e.layouts.new_vec2(&mut vm, p)).collect::<R<Vec<_>>>()?;
    let points = Value::Object(vm.new_array(vec2_ty, points)?);
    let index_ty = vm.builtin("System.UInt16");
    let order = Value::Object(vm.new_array(index_ty, vec![Value::I32(0), Value::I32(1), Value::I32(2)])?);
    let method = vm.find_method(core, "UnityEngine.Sprite", "OverrideGeometry", 2)?;
    vm.invoke(method, &[Value::Object(obj), points, order])?;
    assert!(vm.read_native(pos.addr, 1).is_err(), "superseded view must be released");
    assert_eq!(invoke(&mut vm, "GetVertexCount", &[])?.as_i32()?, 3);
    let new_indices = e.gfx()?.sprites.data[&id].views[&INDEX].read(&mut vm, INDEX)?;
    assert_eq!(new_indices, [0, 0, 1, 0, 2, 0]);
    Ok(())
}

#[test]
#[ignore = "requires original KKS 2019.4.9f1 modules and 00.unity3d UI CAB"]
fn installed_kks_raw_sprite_channel_alias_and_repack_2019() -> anyhow::Result<()> {
    use crysirror_core::{path::{Mount, VfsPath}, state::ClientId};
    use crysirror_dotnet::clr::value::ManagedByRef;
    use std::{collections::BTreeMap, path::PathBuf};
    let dir = PathBuf::from(std::env::var("UNITY_MODULES_2019")?);
    let root = dir.parent().and_then(std::path::Path::parent).unwrap();
    let mut vm = Runtime::with_game_config(Default::default());
    vm.load_assembly(&std::fs::read(dir.join("mscorlib.dll"))?)?;
    let core = vm.load_assembly(&std::fs::read(dir.join("UnityEngine.CoreModule.dll"))?)?;
    let e = crate::native::session::empty_engine("2019.4.9f1", [640, 480]);
    crate::native::bind::install(&mut vm, &e);
    let qa = std::env::temp_dir().join(format!("kks-sprite-channel-19-{}", std::process::id()));
    std::fs::create_dir_all(&qa)?;
    let mut vfs = crysirror_runtime::vfs::DiskVfs::new(root, &qa)?;
    let client = ClientId(1);
    vfs.register(client, "unity", "kks-sprite-channel-19")?;
    let path = VfsPath::new(Mount::Asset, "abdata/ui/00.unity3d")?;
    let bundle = crate::bundle::Bundle::open(vfs.storage(client)?.open_asset(&path)?)?;
    let source = {
        let mut files = e.files()?;
        let bundle = files.open_bundle(&path, bundle)?;
        let path_id = -3091149200412793119;
        let file = files.bundles[bundle].files.iter().copied()
            .find(|&file| files.files[file].file.objects.iter().any(|o| o.path_id == path_id))
            .expect("resident CAB containing the original Sprite");
        crate::native::assets::Source { file, path_id }
    };
    let id = crate::native::loader::load(&e, &mut vm, source)?.expect("wrapped original Sprite");
    let obj = e.world()?.wrapper_opt(Some(id));
    let expected = props::with_fields(&e, id, |f, _| kks_ui_channels(f).map(|(p, uv, _)| [p.to_vec(), uv.to_vec()]))?
        .expect("original positions and UVs");
    let invoke = |vm: &mut Runtime, method, args: &[Value]| -> anyhow::Result<Value> {
        let call = vm.find_method(core, DATA_2019, method, args.len() + 1)?;
        let mut all = vec![obj.clone()];
        all.extend_from_slice(args);
        Ok(vm.invoke(call, &all)?.unwrap_or(Value::Null))
    };
    let ty = vm.find_type(core, "UnityEngine.U2D.SpriteChannelInfo")?;
    let empty = vm.default_value(&ty)?;
    let slot = vm.box_value(empty, &ty)?.as_object()?;
    let _root = vm.root(slot)?;
    let byref = ManagedByRef::Boxed(slot);
    let info = |vm: &mut Runtime, k| -> anyhow::Result<(usize, usize, usize, usize)> {
        invoke(vm, "GetChannelInfo_Injected", &[Value::I32(k), Value::ByRef(byref.clone())])?;
        let Value::Struct(info) = vm.read_byref(&byref)? else { anyhow::bail!("SpriteChannelInfo") };
        let mut members = BTreeMap::new();
        for (key, value) in info.fields {
            let name = vm.assembly(key.assembly)?.field(key.token)?.name.clone();
            members.insert(name, value);
        }
        Ok((members["m_Buffer"].as_native_int()? as usize, members["m_Count"].as_i32()? as usize,
            members["m_Offset"].as_i32()? as usize, members["m_Stride"].as_i32()? as usize))
    };
    for (k, has) in [(-1, 0), (0, 1), (1, 0), (3, 0), (4, 1), (12, 0), (13, 0)] {
        assert_eq!(invoke(&mut vm, "HasVertexAttribute", &[Value::I32(k)])?.as_i32()?, has);
    }
    let initial = info(&mut vm, 0)?;
    assert_eq!(initial, (initial.0, 24, 0, 12));
    assert_eq!(info(&mut vm, 4)?, (initial.0, 24, 288, 8));
    assert_eq!(info(&mut vm, 1)?, initial, "retail builds a view with default stream when descriptor is absent");
    assert_eq!(vm.read_native(initial.0, 288)?, expected[0]);
    assert_eq!(vm.read_native(initial.0 + 288, 192)?, expected[1]);
    let colors = vm.allocate_domain_storage(96, 4)?;
    vm.write_native(colors, &[93; 96])?;
    invoke(&mut vm, "SetChannelData", &[Value::I32(3), Value::NativeInt(colors as isize)])?;
    let next = info(&mut vm, 0)?;
    assert_ne!(next.0, initial.0);
    assert!(vm.read_native(initial.0, 1).is_err());
    assert_eq!(info(&mut vm, 3)?, (next.0, 24, 288, 12));
    assert_eq!(info(&mut vm, 4)?, (next.0, 24, 292, 12));
    assert_eq!(invoke(&mut vm, "HasVertexAttribute", &[Value::I32(3)])?.as_i32()?, 1);
    assert_eq!(vm.read_native(next.0, 288)?, expected[0]);
    let interleaved = vm.read_native(next.0 + 288, 288)?;
    for (i, vertex) in interleaved.chunks_exact(12).enumerate() {
        assert_eq!(vertex[..4], [93;4]);
        assert_eq!(vertex[4..], expected[1][i*8..i*8+8]);
    }
    let slice = e.gfx()?.sprites.data[&id].views[&4];
    assert_eq!(slice.read(&mut vm, 4)?, expected[1]);
    assert!(invoke(&mut vm, "SetChannelData", &[Value::I32(4), Value::NativeInt(colors as isize)]).is_err(), "undersized guest source");
    assert_eq!(info(&mut vm, 0)?, next);
    // Real native property names bind to the same sprite projection state,
    // not a parallel compatibility-only value.
    let snap = "UnityEngine.U2D.PixelPerfectRendering";
    vm.invoke_static(core, snap, "set_pixelSnapSpacing", &[Value::F32(0.125)])?;
    assert_eq!(vm.invoke_static(core, snap, "get_pixelSnapSpacing", &[])?, Some(Value::F32(0.125)));
    assert_eq!(e.gfx()?.sprites.snap, 0.125);
    let mut model = glam::Mat4::from_translation(Vec3::new(0.0625, 0.1875, -0.1875));
    snap_translation_2019(&mut model, e.gfx()?.sprites.snap);
    assert_eq!(model.w_axis.truncate(), Vec3::new(0., 0.25, -0.25));
    assert_eq!(model.transform_point3(Vec3::new(0.1, 0., 0.)), Vec3::new(0.1, 0.25, -0.25));
    vm.release_domain_storage(colors)?;
    e.gfx()?.sprites.remove(&mut vm, id)?;
    assert!(vm.read_native(next.0, 1).is_err());
    Ok(())
}

#[test]
#[ignore = "requires original KKS 2019 modules, UI CAB and NativeArray view fixture"]
fn installed_kks_2019_sprite_renderer_borrows_deformable_stream() -> anyhow::Result<()> {
    use crate::native::{bind, session};
    use crysirror_core::{path::{Mount, VfsPath}, state::ClientId};
    use std::{fs, path::PathBuf};
    let dir = PathBuf::from(std::env::var("UNITY_MODULES_2019")?);
    let game = dir.parent().and_then(std::path::Path::parent).unwrap();
    let mut vm = Runtime::with_game_config(Default::default());
    vm.load_assembly(&fs::read(dir.join("mscorlib.dll"))?)?;
    let core = vm.load_assembly(&fs::read(dir.join("UnityEngine.CoreModule.dll"))?)?;
    let fixture = vm.load_assembly(&fs::read(std::env::var("UNITY_SPRITE_DEFORM_PROBE")?)?)?;
    let e = session::empty_engine("2019.4.9f1", [640, 480]);
    bind::install(&mut vm, &e);
    session::mount_test_assets(&e, &dir, "kks-renderer-deform-19")?;
    let qa = std::env::temp_dir().join(format!("kks-renderer-deform-19-{}", std::process::id()));
    fs::create_dir_all(&qa)?;
    let mut vfs = crysirror_runtime::vfs::DiskVfs::new(game, &qa)?;
    let client = ClientId(1);
    vfs.register(client, "unity", "kks-renderer-deform19")?;
    let path = VfsPath::new(Mount::Asset, "abdata/ui/00.unity3d")?;
    let bundle = crate::bundle::Bundle::open(vfs.storage(client)?.open_asset(&path)?)?;
    let source = {
        let mut files = e.files()?;
        let bundle = files.open_bundle(&path, bundle)?;
        let path_id = -3091149200412793119;
        let file = files.bundles[bundle].files.iter().copied()
            .find(|&file| files.files[file].file.objects.iter().any(|o| o.path_id == path_id))
            .expect("loaded original Sprite CAB");
        crate::native::assets::Source { file, path_id }
    };
    let sid = crate::native::loader::load(&e, &mut vm, source)?.expect("original Sprite");
    let sprite = e.world()?.wrapper(sid)?;
    initial(&e, &mut vm, sid)?;
    let scene = e.world()?.new_scene("SpriteProbe", "SpriteProbe.unity", 0);
    e.world()?.active_scene = scene;
    let renderer_ty = e.managed_type(&vm, "UnityEngine.SpriteRenderer")?;
    let go = bind::core::create_game_object(&e, &mut vm, None, "slide", false)?;
    let rid = bind::core::add_component(&e, &mut vm, go, &renderer_ty)?;
    let renderer = e.world()?.wrapper(rid)?;
    let set_sprite = vm.find_method(core, "UnityEngine.SpriteRenderer", "set_sprite", 1)?;
    vm.invoke(set_sprite, &[renderer.clone(), sprite])?;
    let source = e.gfx()?.sprites.data[&sid].views[&0].read(&mut vm, 0)?;
    let p = vm.allocate_domain_storage(source.len(), 16)?;
    vm.write_native(p, &source)?;
    let class = vm.find_type(core, RENDER_2019)?;
    let draw = |vm: &mut Runtime, style: &str, p, n| -> anyhow::Result<_> {
        let v = vm.invoke_static(fixture, "SpriteDeformProbe", style, &[Value::NativeInt(p as isize), Value::I32(n)])?.unwrap();
        let Value::Struct(slot) = &v else { anyhow::bail!("native array"); };
        let method = vm.find_method_by_signature(&class, "SetDeformableBuffer", &[renderer_ty.clone(), slot.ty.clone()])?;
        Ok(vm.invoke(method, &[renderer.clone(), v])?)
    };
    // Drive the exact installed managed NativeArray overload, not only its
    // ABI leaf, and confirm shared live bytes are read on each draw.
    let err = draw(&mut vm, "PositionView", p, 23).expect_err("wrong position count");
    assert!(format!("{err:?}").contains("InvalidOperationException")
        && format!("{err:?}").contains("must match the vertex count of source Sprite"),
        "installed managed length validation did not run: {err:?}");
    assert_eq!(draw(&mut vm, "PositionView", p, 24)?, None);
    let original = scalar(&source[..4]);
    let first = geometry(&e, &mut vm, sid, rid)?.unwrap();
    assert_eq!(first.vertices.len(), 24);
    assert_eq!(first.triangles.len(), 28);
    assert_eq!(first.vertices[0].0.x, original);
    vm.write_native(p, &(original + 1.5).to_le_bytes())?;
    assert_eq!(geometry(&e, &mut vm, sid, rid)?.unwrap().vertices[0].0.x, original + 1.5);
    let override_box = mesh::bounds_value(&e, &mut vm, Vec3::new(1., 2., 3.), Vec3::new(4., 5., 6.))?;
    vm.invoke_static(core, RENDER_2019, "SetLocalAABB", &[renderer.clone(), override_box])?;
    assert_eq!(e.gfx()?.sprites.bounds(rid), Some((Vec3::new(1., 2., 3.), Vec3::new(4., 5., 6.))));
    assert_eq!(draw(&mut vm, "ByteView", p, 288)?, None);
    vm.release_domain_storage(p)?;
    assert!(geometry(&e, &mut vm, sid, rid).is_err(), "renderer consumed expired borrow");
    vm.invoke_static(core, RENDER_2019, "DeactivateDeformableBuffer", &[renderer])?;
    assert!(geometry(&e, &mut vm, sid, rid)?.is_none());
    assert!(e.gfx()?.sprites.bounds(rid).is_none());
    Ok(())
}

#[test]
#[ignore = "requires Windows 2019.1/2 CoreModule and SpritePositions2019 harness"]
fn experimental_2019_renderer_positions() -> anyhow::Result<()> {
    use crate::native::{bind, session};
    use std::{fs, path::PathBuf};

    let dir = PathBuf::from(std::env::var("UNITY_MODULES_2019")?);
    let version = std::env::var("UNITY_TEST_VERSION")?;
    assert!(experimental_positions(&version));
    let mut vm = Runtime::with_game_config(Default::default());
    let corlib = dir.join("mscorlib.dll");
    if corlib.exists() {
        vm.load_assembly(&fs::read(corlib)?)?;
    }
    let core = vm.load_assembly(&fs::read(dir.join("UnityEngine.CoreModule.dll"))?)?;
    let harness = vm.load_assembly(&fs::read(std::env::var("UNITY_SPRITE_DEFORM_PROBE")?)?)?;
    let e = session::empty_engine_for_target(&version, [64, 64], Some(5));
    bind::install(&mut vm, &e);
    // This module-only harness has no globalgamemanagers or shader archive.
    // Supply the default material asset before adding the real component.
    let mat_ty = e.managed_type(&vm, "UnityEngine.Material")?;
    let mat = vm.new_object(&mat_ty)?;
    material::new_asset(&e, &mut vm, mat, material::CLASS_MATERIAL, "Sprites-Default", Default::default())?;
    let scene = e.world()?.new_scene("Positions", "Positions.unity", 0);
    e.world()?.active_scene = scene;
    let sprite_ty = e.managed_type(&vm, "UnityEngine.Sprite")?;
    let sprite = vm.new_object(&sprite_ty)?;
    let sid = material::new_asset(&e, &mut vm, sprite, 213, "", Default::default())?;
    let renderer_ty = e.managed_type(&vm, "UnityEngine.SpriteRenderer")?;
    let go = bind::core::create_game_object(&e, &mut vm, None, "Quad", false)?;
    let rid = bind::core::add_component(&e, &mut vm, go, &renderer_ty)
        .map_err(|err| anyhow::anyhow!("create SpriteRenderer: {err}"))?;
    let renderer = e.world()?.wrapper(rid)?;
    let setter = vm.find_method(core, "UnityEngine.SpriteRenderer", "set_sprite", 1)?;
    let class = vm.find_type(core, RENDER)?;
    let bind_positions = |vm: &mut Runtime, address: usize, n: i32| -> anyhow::Result<()> {
        let view = vm.invoke_static(harness, "SpritePositions2019", "View", &[
            Value::NativeInt(address as isize), Value::I32(n),
        ])?.unwrap();
        let Value::Struct(slot) = &view else { anyhow::bail!("expected NativeArray<Vector3>") };
        let method = vm.find_method_by_signature(&class, "SetDeformableBuffer", &[
            renderer_ty.clone(), slot.ty.clone(),
        ])?;
        vm.invoke(method, &[renderer.clone(), view])?;
        Ok(())
    };
    let p = vm.allocate_domain_storage(48, 16)?;
    vm.write_native(p, &[0; 48])?;
    let err = bind_positions(&mut vm, p, 4).expect_err("missing sprite");
    assert!(format!("{err:?}").contains("InvalidOperationException"), "{err:?}");
    vm.invoke(setter, &[renderer.clone(), Value::Object(sprite)])?;
    assert_eq!(vm.invoke_static(core, DATA, "GetVertexCount", &[Value::Object(sprite)])?,
        Some(Value::I32(4)));
    let err = bind_positions(&mut vm, p, 3).expect_err("wrong count");
    assert!(format!("{err:?}").contains("InvalidOperationException"), "{err:?}");
    bind_positions(&mut vm, p, 4)?;
    let first = geometry(&e, &mut vm, sid, rid)?.unwrap();
    assert_eq!(first.vertices.len(), 4);
    assert_eq!(first.triangles.len(), 2);
    assert_eq!(first.vertices[1].0, Vec3::ZERO);
    vm.write_native(p + 20, &1.25f32.to_le_bytes())?;
    let moved = geometry(&e, &mut vm, sid, rid)?.unwrap();
    assert_eq!(moved.vertices[1].0, Vec3::new(0., 0., 1.25));
    assert_eq!(moved.vertices[1].1, first.vertices[1].1);
    assert_eq!(moved.triangles, first.triangles);
    vm.release_domain_storage(p)?;
    assert!(geometry(&e, &mut vm, sid, rid).is_err());
    vm.invoke_static(core, RENDER, "DeactivateDeformableBuffer", &[renderer])?;
    assert!(geometry(&e, &mut vm, sid, rid)?.is_none());
    Ok(())
}
