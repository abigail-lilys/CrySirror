// SPDX-License-Identifier: MPL-2.0
//! Runtime-created volume textures. Coordinates increase first in x, then
//! y, then slice z. Apply makes CPU edits visible as one immutable revision.
use super::pages;
use super::{asset_fields, color_array, is_readable, new_asset, require_readable};
use crate::managed::{Fields, Value as Field};
use crate::native::{
    Engine, R, Shared,
    bind::{graphics_format, on, props},
    host,
    math::{bool_arg, boolean},
};
use crysirror_dotnet::clr::{Runtime, Value};
use std::sync::Arc;

pub(crate) const CLASS: i32 = 117;
const OWNER: &str = "UnityEngine.Texture3D";
type Pixel = [u8; 4];
type Level = Option<Arc<Vec<Pixel>>>;

pub(crate) struct Volume {
    dims: [usize; 3],
    format: i32,
    readable: bool,
    published: Vec<Level>,
    edits: Vec<Level>,
    /// Texture2DArray: z counts slices, which mips keep.
    array: bool,
}
impl Volume {
    pub(crate) fn rendered_cube(side: i32, mips: i32, pixels: Vec<[u8; 4]>, auto: bool) -> R<Self> {
        let mut volume = Self::with_kind([side, side, 6], 4, mips, true)?;
        volume.write(0, pixels)?;
        volume.apply(auto, true)?;
        Ok(volume)
    }
    fn new(dims: [i32; 3], format: i32, mip_count: i32) -> R<Self> {
        Self::with_kind(dims, format, mip_count, false)
    }
    fn with_kind(dims: [i32; 3], format: i32, mip_count: i32, array: bool) -> R<Self> {
        if !matches!(format, 1 | 3 | 4 | 5 | 14 | 63) {
            return Err(host(format!(
                "Texture3D color storage for TextureFormat {format}"
            )));
        }
        if dims.iter().any(|&d| d <= 0 || d > 2048) {
            return Err(host(format!("invalid Texture3D extent {dims:?}")));
        }
        let max = if array { dims[0].max(dims[1]) } else { dims.into_iter().max().unwrap() }.ilog2() as i32 + 1;
        let count = if mip_count == -1 { max } else { mip_count };
        if !(1..=max).contains(&count) {
            return Err(host(format!(
                "invalid Texture3D mip count {count} for {dims:?}"
            )));
        }
        Ok(Self {
            dims: dims.map(|n| n as usize),
            format,
            readable: true,
            published: vec![None; count as usize],
            edits: vec![None; count as usize],
            array,
        })
    }
    fn level(&self, mip: i32) -> R<(usize, [usize; 3])> {
        if !self.readable {
            return Err(host("Texture3D CPU copy was released by Apply"));
        }
        let i = usize::try_from(mip)
            .ok()
            .filter(|&i| i < self.edits.len())
            .ok_or_else(|| host("Texture3D mip index"))?;
        let mut extent = self.dims.map(|n| (n >> i).max(1));
        if self.array {
            extent[2] = self.dims[2];
        }
        Ok((i, extent))
    }
    fn convert(&self, p: Pixel) -> Pixel {
        match self.format {
            1 => [255, 255, 255, p[3]],
            3 => [p[0], p[1], p[2], 255],
            63 => [p[0], 0, 0, 255],
            _ => p,
        }
    }
    fn write(&mut self, mip: i32, mut pixels: Vec<Pixel>) -> R<()> {
        let (i, extent) = self.level(mip)?;
        if extent.iter().product::<usize>() != pixels.len() {
            return Err(host(format!(
                "Texture3D mip {mip} expects {:?} voxels, got {}",
                extent,
                pixels.len()
            )));
        }
        for p in &mut pixels {
            *p = self.convert(*p);
        }
        self.edits[i] = Some(Arc::new(pixels));
        Ok(())
    }
    /// One slice of a Texture2DArray level.
    fn write_slice(&mut self, mip: i32, slice: i32, pixels: Vec<Pixel>) -> R<()> {
        let (_, extent) = self.level(mip)?;
        let area = extent[0] * extent[1];
        let z = usize::try_from(slice).ok().filter(|&z| z < extent[2]).ok_or_else(|| host(format!("Texture2DArray slice {slice} out of range")))?;
        if pixels.len() != area {
            return Err(host(format!("Texture2DArray mip {mip} expects {area} pixels, got {}", pixels.len())));
        }
        let mut level = (*self.read(mip)?).clone();
        level[z * area..(z + 1) * area].copy_from_slice(&pixels);
        self.write(mip, level)
    }
    fn read_slice(&self, mip: i32, slice: i32) -> R<Vec<Pixel>> {
        let (_, extent) = self.level(mip)?;
        let area = extent[0] * extent[1];
        let z = usize::try_from(slice).ok().filter(|&z| z < extent[2]).ok_or_else(|| host(format!("Texture2DArray slice {slice} out of range")))?;
        Ok(self.read(mip)?[z * area..(z + 1) * area].to_vec())
    }
    fn read(&self, mip: i32) -> R<Arc<Vec<Pixel>>> {
        let (i, extent) = self.level(mip)?;
        if let Some(v) = &self.edits[i] {
            return Ok(v.clone());
        }
        let n = extent.iter().product::<usize>();
        let mut v = Vec::new();
        v.try_reserve_exact(n)
            .map_err(|_| host("Texture3D read allocation"))?;
        v.resize(n, self.convert([0; 4]));
        Ok(Arc::new(v))
    }
    /// Levels in memory order: a volume's whole mips, or for arrays and
    /// cubemaps each slice with its own chain.
    fn raw_order(&self) -> Vec<(i32, Option<i32>)> {
        let mips = 0..self.edits.len() as i32;
        if self.array {
            (0..self.dims[2] as i32).flat_map(|z| mips.clone().map(move |m| (m, Some(z)))).collect()
        } else {
            mips.map(|m| (m, None)).collect()
        }
    }
    fn texel_size(&self) -> usize {
        match self.format {
            1 | 63 => 1,
            3 => 3,
            _ => 4,
        }
    }
    /// The byte offset of a level of `element`, or of a volume's slice.
    pub(super) fn raw_offset(&self, element: i32, mip: i32, depth: i32) -> R<usize> {
        let (_, extent) = self.level(mip)?;
        let layers = if self.array { 1 } else { extent[2] as i32 };
        if element < 0 || element >= if self.array { self.dims[2] as i32 } else { 1 } || depth < 0 || depth >= layers {
            return Err(host("pixel data of an element or slice out of range"));
        }
        let mut texels = depth as usize * extent[0] * extent[1];
        for (m, slice) in self.raw_order() {
            if m == mip && slice.is_none_or(|z| z == element) {
                break;
            }
            let (_, extent) = self.level(m)?;
            texels += extent[0] * extent[1] * if self.array { 1 } else { extent[2] };
        }
        Ok(texels * self.texel_size())
    }
    /// The CPU copy in the texture's own format.
    pub(super) fn raw(&self) -> R<Vec<u8>> {
        let mut out = Vec::new();
        for (mip, slice) in self.raw_order() {
            let texels = match slice {
                Some(z) => self.read_slice(mip, z)?,
                None => (*self.read(mip)?).clone(),
            };
            out.extend(super::textures::encode_texels(texels.as_flattened(), self.format)?);
        }
        Ok(out)
    }
    /// Replace every level by bytes laid out as in `raw`.
    pub(super) fn set_raw(&mut self, bytes: &[u8]) -> R<()> {
        let size = self.texel_size();
        let mut levels = vec![Vec::new(); self.edits.len()];
        let mut at = 0;
        for (mip, slice) in self.raw_order() {
            let (i, extent) = self.level(mip)?;
            let count = extent[0] * extent[1] * if slice.is_some() { 1 } else { extent[2] };
            let part = bytes.get(at..at + count * size).ok_or_else(|| host("mapped texture data size changed"))?;
            levels[i].extend(decode_texels(part, self.format, count)?);
            at += count * size;
        }
        for (mip, level) in levels.into_iter().enumerate() {
            self.write(mip as i32, level)?;
        }
        Ok(())
    }
    fn apply(&mut self, mips: bool, release: bool) -> R<()> {
        self.level(0)?;
        // Build a new chain before publishing. An allocation failure leaves both the
        // previous published texture and the caller's pending edits intact.
        let mut chain = self.edits.clone();
        if mips {
            for i in 1..chain.len() {
                let (_, from) = self.level(i as i32 - 1)?;
                let (_, to) = self.level(i as i32)?;
                let Some(src) = &chain[i - 1] else {
                    chain[i] = None;
                    continue;
                };
                let mut dst = Vec::new();
                dst.try_reserve_exact(to.iter().product())
                    .map_err(|_| host("Texture3D mip allocation"))?;
                for z in 0..to[2] {
                    for y in 0..to[1] {
                        for x in 0..to[0] {
                            let mut sum = [0u32; 4];
                            let mut count = 0;
                            // Cover the complete source extent, including odd final slices.
                            let range = |v: usize, axis: usize| {
                                v * from[axis] / to[axis]..(v + 1) * from[axis] / to[axis]
                            };
                            for k in range(z, 2) {
                                for j in range(y, 1) {
                                    for h in range(x, 0) {
                                        let p = src[(k * from[1] + j) * from[0] + h];
                                        for c in 0..4 {
                                            sum[c] += u32::from(p[c]);
                                        }
                                        count += 1;
                                    }
                                }
                            }
                            dst.push(sum.map(|n| ((n + count / 2) / count) as u8));
                        }
                    }
                }
                chain[i] = Some(Arc::new(dst));
            }
        }
        self.edits = if release { Vec::new() } else { chain.clone() };
        self.published = chain;
        self.readable = !release;
        Ok(())
    }
}
fn create(e: &Engine, vm: &mut Runtime, a: &[Value], format: i32, count: i32) -> R<()> {
    let dims = [a[1].as_i32()?, a[2].as_i32()?, a[3].as_i32()?];
    let v = Volume::new(dims, format, count)?;
    if let Some(key) = a.get(7) && key.as_native_int()? != 0 {
        let source = pages::source_for(e, key.as_native_int()?)?;
        let gfx = e.gfx()?;
        let storage = gfx.volumes.get(&source).ok_or_else(|| host("external texture is not a volume"))?;
        if storage.array || storage.dims != v.dims || storage.format != v.format
            || storage.published.len() != v.published.len() {
            return Err(host("incompatible external volume"));
        }
    }
    let mut f = Fields::default();
    for (name, n) in [
        ("m_Width", dims[0]),
        ("m_Height", dims[1]),
        ("m_Depth", dims[2]),
        ("m_MipCount", v.published.len() as i32),
        ("m_TextureFormat", format),
    ] {
        props::set_field(&mut f, name, Field::Int(i64::from(n)));
    }
    props::set_field(&mut f, "m_IsReadable", Field::Bool(true));
    let id = new_asset(e, vm, a[0].as_object()?, CLASS, "", f)?;
    e.gfx()?.volumes.insert(id, v);
    if let Some(key) = a.get(7) {
        pages::attach(e, vm, id, key)?;
    }
    Ok(())
}
/// Borrow the managed array and decode the four public channels directly.
/// A full noise volume can contain hundreds of thousands of value types.
fn pixel_array(e: &Engine, vm: &mut Runtime, value: &Value, packed: bool) -> R<Vec<Pixel>> {
    let ty = if packed {
        "UnityEngine.Color32"
    } else {
        "UnityEngine.Color"
    };
    let layout = e.layouts.get(vm, ty)?;
    let crysirror_dotnet::clr::value::ObjectData::Array {
        element_type,
        elements,
        ..
    } = vm.heap.get(value.as_object()?)?
    else {
        return Err(host("Texture3D requires a color array"));
    };
    if *element_type != layout.ty || layout.fields.len() != 4 {
        return Err(host(format!("invalid {ty} array layout")));
    }
    let mut out = Vec::new();
    out.try_reserve_exact(elements.len())
        .map_err(|_| host("Texture3D color allocation"))?;
    for element in elements.iter() {
        let Value::Struct(s) = element else {
            return Err(host("Texture3D non-struct color"));
        };
        let mut pixel = [0; 4];
        for (i, field) in layout.fields.iter().enumerate() {
            pixel[i] = match s.fields.get(field) {
                Some(Value::F32(v)) if !packed => (v.clamp(0., 1.) * 255.).round() as u8,
                Some(Value::I32(v)) if packed => *v as u8,
                None => 0,
                _ => return Err(host("Texture3D invalid color component")),
            };
        }
        out.push(pixel);
    }
    Ok(out)
}
pub(super) fn install(vm: &mut Runtime, e: &Shared) {
    if super::super::generated_wrappers::release(&e.unity_version) <= 2017 {
        on(vm, e, OWNER, &["Internal_Create"], 6, true, |e, vm, a| {
            create(
                e,
                vm,
                a,
                a[4].as_i32()?,
                if bool_arg(&a[5])? { -1 } else { 1 },
            )?;
            Ok(None)
        });
    }
    on(
        vm,
        e,
        OWNER,
        &["Internal_CreateImpl"],
        6,
        true,
        |e, vm, a| {
            let flags = a[5].as_i32()?;
            create(
                e,
                vm,
                a,
                graphics_format::texture_id(a[4].as_i32()?)?,
                if flags & 1 != 0 { -1 } else { 1 },
            )?;
            Ok(boolean(true))
        },
    );
    for arity in [7, 8] {
        on(vm, e, OWNER, &["Internal_CreateImpl"], arity, true, |e, vm, a| {
            let flags = a[6].as_i32()?;
            create(
                e,
                vm,
                a,
                graphics_format::texture_id(a[5].as_i32()?)?,
                if flags & 1 != 0 { a[4].as_i32()? } else { 1 },
            )?;
            Ok(boolean(true))
        });
    }
    for (name, field) in [("get_depth", "m_Depth"), ("get_format", "m_TextureFormat")] {
        on(vm, e, OWNER, &[name], 0, false, move |e, _, a| {
            let id = pages::resolve(e, e.world()?.id(&a[0])?)?;
            let n = asset_fields(e, id)?
                .0
                .int(field)
                .ok_or_else(|| host(format!("missing Texture3D {field}")))?;
            Ok(Some(Value::I32(n as i32)))
        });
    }
    on(
        vm,
        e,
        OWNER,
        &["IsReadable", "get_isReadable"],
        0,
        false,
        |e, _, a| {
            let id = pages::resolve(e, e.world()?.id(&a[0])?)?;
            Ok(boolean(is_readable(e, id)?))
        },
    );
    for (get, set, packed) in [
        ("GetPixels", "SetPixels", false),
        ("GetPixels32", "SetPixels32", true),
    ] {
        on(vm, e, OWNER, &[set], 2, false, move |e, vm, a| {
            let id = pages::resolve(e, e.world()?.id(&a[0])?)?;
            require_readable(e, id)?;
            pages::sync(e, vm, id)?;
            let mip = a[2].as_i32()?;
            let colors = pixel_array(e, vm, &a[1], packed)?;
            e.gfx()?
                .volumes
                .get_mut(&id)
                .ok_or_else(|| host("unavailable serialized Texture3D pixels"))?
                .write(mip, colors)?;
            pages::refresh(e, vm, id)?;
            Ok(None)
        });
        on(vm, e, OWNER, &[get], 1, false, move |e, vm, a| {
            let id = pages::resolve(e, e.world()?.id(&a[0])?)?;
            require_readable(e, id)?;
            pages::sync(e, vm, id)?;
            let data = e
                .gfx()?
                .volumes
                .get(&id)
                .ok_or_else(|| host("unavailable serialized Texture3D pixels"))?
                .read(a[1].as_i32()?)?;
            color_array(e, vm, &data, packed).map(Some)
        });
    }
    on(
        vm,
        e,
        OWNER,
        &["Apply", "ApplyImpl"],
        2,
        false,
        |e, vm, a| {
            let id = pages::resolve(e, e.world()?.id(&a[0])?)?;
            require_readable(e, id)?;
            pages::sync(e, vm, id)?;
            let release = bool_arg(&a[2])?;
            e.gfx()?
                .volumes
                .get_mut(&id)
                .ok_or_else(|| host("unavailable serialized Texture3D pixels"))?
                .apply(bool_arg(&a[1])?, release)?;
            e.gfx()?.pages.unmap(vm, id)?;
            if release {
                props::update_fields(e, id, |f| {
                    props::set_field(f, "m_IsReadable", Field::Bool(false))
                })?;
            }
            Ok(None)
        },
    );
}
pub(crate) const ARRAY_CLASS: i32 = 187;
const ARRAY: &str = "UnityEngine.Texture2DArray";

pub(super) fn install_array(vm: &mut Runtime, e: &Shared) {
    fn create_array(e: &Engine, vm: &mut Runtime, a: &[Value], format: i32, count: i32) -> R<()> {
        let dims = [a[1].as_i32()?, a[2].as_i32()?, a[3].as_i32()?];
        let v = Volume::with_kind(dims, format, count, true)?;
        let mut f = Fields::default();
        for (name, n) in [("m_Width", dims[0]), ("m_Height", dims[1]), ("m_Depth", dims[2]), ("m_MipCount", v.published.len() as i32), ("m_Format", format), ("m_TextureFormat", format)] {
            props::set_field(&mut f, name, Field::Int(i64::from(n)));
        }
        props::set_field(&mut f, "m_IsReadable", Field::Bool(true));
        let id = new_asset(e, vm, a[0].as_object()?, ARRAY_CLASS, "", f)?;
        e.gfx()?.volumes.insert(id, v);
        Ok(())
    }
    if e.unity_version.starts_with("2017.") {
        on(vm, e, ARRAY, &["Internal_Create"], 6, true, |e, vm, a| {
            create_array(e, vm, a, a[4].as_i32()?, if bool_arg(&a[5])? { -1 } else { 1 })?;
            Ok(None)
        });
    }
    // 2018: Internal_Create(mono, width, height, depth, format, mipmap, linear).
    on(vm, e, ARRAY, &["Internal_Create"], 7, true, |e, vm, a| {
        create_array(e, vm, a, a[4].as_i32()?, if bool_arg(&a[5])? { -1 } else { 1 })?;
        Ok(None)
    });
    on(vm, e, ARRAY, &["Internal_CreateImpl"], 6, true, |e, vm, a| {
        let flags = a[5].as_i32()?;
        create_array(e, vm, a, graphics_format::texture_id(a[4].as_i32()?)?, if flags & 1 != 0 { -1 } else { 1 })?;
        Ok(boolean(true))
    });
    on(vm, e, ARRAY, &["Internal_CreateImpl"], 7, true, |e, vm, a| {
        let flags = a[6].as_i32()?;
        create_array(e, vm, a, graphics_format::texture_id(a[5].as_i32()?)?, if flags & 1 != 0 { a[4].as_i32()? } else { 1 })?;
        Ok(boolean(true))
    });
    // Texture.AllSlices (-1) selects every slice in render target binding.
    on(vm, e, ARRAY, &["get_allSlices"], 0, true, |_, _, _| Ok(Some(Value::I32(-1))));
    for (name, field) in [("get_depth", "m_Depth"), ("get_format", "m_TextureFormat")] {
        on(vm, e, ARRAY, &[name], 0, false, move |e, _, a| {
            let id = pages::resolve(e, e.world()?.id(&a[0])?)?;
            let n = asset_fields(e, id)?.0.int(field).or_else(|| (field == "m_TextureFormat").then(|| asset_fields(e, id).ok()?.0.int("m_Format")).flatten()).ok_or_else(|| host(format!("missing Texture2DArray {field}")))?;
            Ok(Some(Value::I32(n as i32)))
        });
    }
    on(vm, e, ARRAY, &["IsReadable", "get_isReadable"], 0, false, |e, _, a| {
        let id = pages::resolve(e, e.world()?.id(&a[0])?)?;
        Ok(boolean(is_readable(e, id)?))
    });
    for (get, set, packed) in [("GetPixels", "SetPixels", false), ("GetPixels32", "SetPixels32", true)] {
        on(vm, e, ARRAY, &[set], 3, false, move |e, vm, a| {
            let id = pages::resolve(e, e.world()?.id(&a[0])?)?;
            require_readable(e, id)?;
            pages::sync(e, vm, id)?;
            let colors = pixel_array(e, vm, &a[1], packed)?;
            e.gfx()?.volumes.get_mut(&id).ok_or_else(|| host("unavailable serialized Texture2DArray pixels"))?.write_slice(a[3].as_i32()?, a[2].as_i32()?, colors)?;
            pages::refresh(e, vm, id)?;
            Ok(None)
        });
        on(vm, e, ARRAY, &[get], 2, false, move |e, vm, a| {
            let id = pages::resolve(e, e.world()?.id(&a[0])?)?;
            require_readable(e, id)?;
            pages::sync(e, vm, id)?;
            let data = e.gfx()?.volumes.get(&id).ok_or_else(|| host("unavailable serialized Texture2DArray pixels"))?.read_slice(a[2].as_i32()?, a[1].as_i32()?)?;
            color_array(e, vm, &data, packed).map(Some)
        });
    }
    on(vm, e, ARRAY, &["Apply", "ApplyImpl"], 2, false, |e, vm, a| {
        let id = pages::resolve(e, e.world()?.id(&a[0])?)?;
        require_readable(e, id)?;
        pages::sync(e, vm, id)?;
        let release = bool_arg(&a[2])?;
        e.gfx()?.volumes.get_mut(&id).ok_or_else(|| host("unavailable serialized Texture2DArray pixels"))?.apply(bool_arg(&a[1])?, release)?;
        if release {
            props::update_fields(e, id, |f| props::set_field(f, "m_IsReadable", Field::Bool(false)))?;
        }
        Ok(None)
    });
}

/// The raw bytes of a managed array of blittable texels (byte[], Color32[],
/// ushort[] …) in their native layout.
pub(crate) fn array_bytes(vm: &Runtime, value: &Value) -> R<Vec<u8>> {
    let crysirror_dotnet::clr::value::ObjectData::Array { elements, .. } = vm.heap.get(value.as_object()?)? else {
        return Err(host("SetPixelData requires an array"));
    };
    match elements.packed() {
        Some(p) => Ok(p.bytes().to_vec()),
        None => Err(host("SetPixelData requires an array of blittable texels")),
    }
}

/// Decode `count` texels of an uncompressed TextureFormat into RGBA8.
pub(super) fn decode_texels(bytes: &[u8], format: i32, count: usize) -> R<Vec<Pixel>> {
    let (size, f): (usize, fn(&[u8]) -> Pixel) = match format {
        1 => (1, |b| [255, 255, 255, b[0]]),
        3 => (3, |b| [b[0], b[1], b[2], 255]),
        4 => (4, |b| [b[0], b[1], b[2], b[3]]),
        5 => (4, |b| [b[1], b[2], b[3], b[0]]),
        14 => (4, |b| [b[2], b[1], b[0], b[3]]),
        63 => (1, |b| [b[0], 0, 0, 255]),
        _ => return Err(host(format!("SetPixelData for TextureFormat {format} is not supported (uncompressed 8-bit formats only)"))),
    };
    if bytes.len() < count * size {
        return Err(host(format!("SetPixelData has {} bytes, the level needs {}", bytes.len(), count * size)));
    }
    Ok(bytes.chunks_exact(size).take(count).map(f).collect())
}

/// The bytes of `data` starting at element `start` (element size `size`).
fn element_range(vm: &Runtime, data: &Value, start: i32, size: i32) -> R<Vec<u8>> {
    let bytes = array_bytes(vm, data)?;
    let from = usize::try_from(start).ok().and_then(|s| s.checked_mul(size.max(1) as usize)).filter(|&s| s <= bytes.len()).ok_or_else(|| host("SetPixelData start index out of range"))?;
    Ok(bytes[from..].to_vec())
}

pub(crate) const CUBE_CLASS: i32 = 89;
pub(crate) const CUBE_ARRAY_CLASS: i32 = 188;
mod seams;
impl Volume {
    pub(crate) fn published_level(&self,mip:i32)->Option<([usize;3],Arc<Vec<[u8;4]>>)>{
        let m=usize::try_from(mip).ok()?;
        let data=self.published.get(m)?.as_ref()?;
        let mut size=self.dims.map(|n|(n>>m).max(1));
        if self.array{size[2]=self.dims[2];}
        Some((size,data.clone()))
    }
}
const CUBE: &str = "UnityEngine.Cubemap";
const CUBE_ARRAY: &str = "UnityEngine.CubemapArray";

/// Cubemaps and cubemap arrays as slice arrays of 6 x count faces (face
/// order +X, -X, +Y, -Y, +Z, -Z, as CubemapFace).
pub(super) fn install_cube(vm: &mut Runtime, e: &Shared) {
    seams::install(vm,e);
    fn create(e: &Engine, vm: &mut Runtime, wrapper: &Value, size: i32, count: i32, format: i32, mips: i32, array: bool) -> R<()> {
        let v = Volume::with_kind([size, size, 6 * count], format, mips, true)?;
        let mut f = Fields::default();
        for (name, n) in [("m_Width", size), ("m_Height", size), ("m_CubemapCount", count), ("m_MipCount", v.published.len() as i32), ("m_TextureFormat", format)] {
            props::set_field(&mut f, name, Field::Int(i64::from(n)));
        }
        props::set_field(&mut f, "m_IsReadable", Field::Bool(true));
        let id = new_asset(e, vm, wrapper.as_object()?, if array { CUBE_ARRAY_CLASS } else { CUBE_CLASS }, "", f)?;
        e.gfx()?.volumes.insert(id, v);
        Ok(())
    }
    fn mips(flags: i32, count: i32) -> i32 {
        if flags & 1 != 0 { count } else { 1 }
    }
    on(vm, e, CUBE, &["Internal_Create"], 4, true, |e, vm, a| {
        let size = a[1].as_i32()?;
        let format = a[2].as_i32()?;
        let mips = if bool_arg(&a[3])? { -1 } else { 1 };
        create(e, vm, &a[0], size, 1, format, mips, false)?;
        Ok(None)
    });
    on(vm, e, CUBE, &["Internal_Create"], 5, true, |e, vm, a| {
        create(e, vm, &a[0], a[1].as_i32()?, 1, a[2].as_i32()?, if bool_arg(&a[3])? { -1 } else { 1 }, false)?;
        Ok(None)
    });
    on(vm, e, CUBE, &["Internal_CreateImpl"], 5, true, |e, vm, a| {
        create(e, vm, &a[0], a[1].as_i32()?, 1, graphics_format::texture_id(a[2].as_i32()?)?, mips(a[3].as_i32()?, -1), false)?;
        Ok(boolean(true))
    });
    on(vm, e, CUBE, &["Internal_CreateImpl"], 6, true, |e, vm, a| {
        create(e, vm, &a[0], a[1].as_i32()?, 1, graphics_format::texture_id(a[3].as_i32()?)?, mips(a[4].as_i32()?, a[2].as_i32()?), false)?;
        Ok(boolean(true))
    });
    on(vm, e, CUBE_ARRAY, &["Internal_Create"], 6, true, |e, vm, a| {
        create(e, vm, &a[0], a[1].as_i32()?, a[2].as_i32()?, a[3].as_i32()?, if bool_arg(&a[4])? { -1 } else { 1 }, true)?;
        Ok(None)
    });
    on(vm, e, CUBE_ARRAY, &["Internal_CreateImpl"], 5, true, |e, vm, a| {
        create(e, vm, &a[0], a[1].as_i32()?, a[2].as_i32()?, graphics_format::texture_id(a[3].as_i32()?)?, mips(a[4].as_i32()?, -1), true)?;
        Ok(boolean(true))
    });
    on(vm, e, CUBE_ARRAY, &["Internal_CreateImpl"], 6, true, |e, vm, a| {
        create(e, vm, &a[0], a[1].as_i32()?, a[2].as_i32()?, graphics_format::texture_id(a[4].as_i32()?)?, mips(a[5].as_i32()?, a[3].as_i32()?), true)?;
        Ok(boolean(true))
    });
    for owner in [CUBE, CUBE_ARRAY] {
        on(vm, e, owner, &["IsReadable", "get_isReadable"], 0, false, |e, _, a| {
            let id = pages::resolve(e, e.world()?.id(&a[0])?)?;
            Ok(boolean(is_readable(e, id)?))
        });
        on(vm, e, owner, &["Apply", "ApplyImpl"], 2, false, |e, vm, a| {
            let id = pages::resolve(e, e.world()?.id(&a[0])?)?;
            require_readable(e, id)?;
            pages::sync(e, vm, id)?;
            let release = bool_arg(&a[2])?;
            if let Some(v) = e.gfx()?.volumes.get_mut(&id) {
                v.apply(bool_arg(&a[1])?, release)?;
            }
            e.gfx()?.texture_updated(id);
            if release {
                props::update_fields(e, id, |f| props::set_field(f, "m_IsReadable", Field::Bool(false)))?;
            }
            Ok(None)
        });
    }
    on(vm, e, CUBE, &["get_mipmapCount"], 0, false, |e, _, a| {
        let id = pages::resolve(e, e.world()?.id(&a[0])?)?;
        let n = e.gfx()?.volumes.get(&id).map(|v| v.published.len() as i64);
        Ok(Some(Value::I32(n.unwrap_or_else(|| asset_fields(e, id).ok().and_then(|f| f.0.int("m_MipCount")).unwrap_or(1)) as i32)))
    });
    for (name, field) in [("get_cubemapCount", "m_CubemapCount"), ("get_format", "m_TextureFormat")] {
        on(vm, e, CUBE_ARRAY, &[name], 0, false, move |e, _, a| {
            let id = pages::resolve(e, e.world()?.id(&a[0])?)?;
            Ok(Some(Value::I32(asset_fields(e, id)?.0.int(field).unwrap_or(0) as i32)))
        });
    }
    let slice = |face: &Value, element: i32| -> R<i32> {
        let f = face.as_i32()?;
        if !(0..6).contains(&f) {
            return Err(host(format!("invalid CubemapFace {f}")));
        }
        Ok(element * 6 + f)
    };
    let volume = |e: &Engine, vm: &mut Runtime, this: &Value| -> R<i32> {
        let id = pages::resolve(e, e.world()?.id(this)?)?;
        require_readable(e, id)?;
        pages::sync(e, vm, id)?;
        if !e.gfx()?.volumes.contains_key(&id) {
            return Err(host("cubemap has no CPU pixel copy (only script-created cubemaps are readable here)"));
        }
        Ok(id)
    };
    on(vm, e, CUBE, &["SetPixels"], 3, false, move |e, vm, a| {
        let id = volume(e, vm, &a[0])?;
        let colors = pixel_array(e, vm, &a[1], false)?;
        e.gfx()?.volumes.get_mut(&id).ok_or_else(|| host("cubemap"))?.write_slice(a[3].as_i32()?, slice(&a[2], 0)?, colors)?;
        pages::refresh(e, vm, id)?;
        Ok(None)
    });
    on(vm, e, CUBE, &["GetPixels"], 2, false, move |e, vm, a| {
        let id = volume(e, vm, &a[0])?;
        let data = e.gfx()?.volumes.get(&id).ok_or_else(|| host("cubemap"))?.read_slice(a[2].as_i32()?, slice(&a[1], 0)?)?;
        color_array(e, vm, &data, false).map(Some)
    });
    for (get, set, packed) in [("GetPixels", "SetPixels", false), ("GetPixels32", "SetPixels32", true)] {
        on(vm, e, CUBE_ARRAY, &[set], 4, false, move |e, vm, a| {
            let id = volume(e, vm, &a[0])?;
            let colors = pixel_array(e, vm, &a[1], packed)?;
            e.gfx()?.volumes.get_mut(&id).ok_or_else(|| host("cubemap array"))?.write_slice(a[4].as_i32()?, slice(&a[2], a[3].as_i32()?)?, colors)?;
            pages::refresh(e, vm, id)?;
            Ok(None)
        });
        on(vm, e, CUBE_ARRAY, &[get], 3, false, move |e, vm, a| {
            let id = volume(e, vm, &a[0])?;
            let data = e.gfx()?.volumes.get(&id).ok_or_else(|| host("cubemap array"))?.read_slice(a[3].as_i32()?, slice(&a[1], a[2].as_i32()?)?)?;
            color_array(e, vm, &data, packed).map(Some)
        });
    }
    // Single texels: (face, x, y) in mip 0, y from the bottom.
    let texel = |e: &Engine, id: i32, face: i32, x: i32, y: i32| -> R<(usize, usize)> {
        let g = e.gfx()?;
        let v = g.volumes.get(&id).ok_or_else(|| host("cubemap"))?;
        let n = v.dims[0] as i32;
        let (x, y) = (x.clamp(0, n - 1), y.clamp(0, n - 1));
        Ok((face as usize, (y * n + x) as usize))
    };
    on(vm, e, CUBE, &["GetPixelImpl_Injected"], 4, false, move |e, vm, a| {
        let id = volume(e, vm, &a[0])?;
        let (face, at) = texel(e, id, slice(&a[1], 0)?, a[2].as_i32()?, a[3].as_i32()?)?;
        let p = e.gfx()?.volumes.get(&id).ok_or_else(|| host("cubemap"))?.read_slice(0, face as i32)?[at];
        e.layouts.put_color(vm, &a[4], p.map(|c| f32::from(c) / 255.0))?;
        Ok(None)
    });
    on(vm, e, CUBE, &["INTERNAL_CALL_GetPixel"], 5, true, move |e, vm, a| {
        let id = volume(e, vm, &a[0])?;
        let (face, at) = texel(e, id, slice(&a[1], 0)?, a[2].as_i32()?, a[3].as_i32()?)?;
        let p = e.gfx()?.volumes.get(&id).ok_or_else(|| host("cubemap"))?.read_slice(0, face as i32)?[at];
        e.layouts.put_color(vm, &a[4], p.map(|c| f32::from(c) / 255.0))?;
        Ok(None)
    });
    let set_texel = move |e: &Engine, vm: &mut Runtime, this: &Value, face: &Value, x: &Value, y: &Value, color: &Value| -> R<Option<Value>> {
        let id = volume(e, vm, this)?;
        let (face, at) = texel(e, id, slice(face, 0)?, x.as_i32()?, y.as_i32()?)?;
        let c = e.layouts.color(vm, color)?.map(|v| (v.clamp(0.0, 1.0) * 255.0).round() as u8);
        let mut g = e.gfx()?;
        let v = g.volumes.get_mut(&id).ok_or_else(|| host("cubemap"))?;
        let mut face_pixels = v.read_slice(0, face as i32)?;
        face_pixels[at] = c;
        v.write_slice(0, face as i32, face_pixels)?;
        drop(g);
        pages::refresh(e, vm, id)?;
        Ok(None)
    };
    on(vm, e, CUBE, &["SetPixelImpl_Injected"], 4, false, move |e, vm, a| set_texel(e, vm, &a[0], &a[1], &a[2], &a[3], &a[4]));
    on(vm, e, CUBE, &["INTERNAL_CALL_SetPixel"], 5, true, move |e, vm, a| set_texel(e, vm, &a[0], &a[1], &a[2], &a[3], &a[4]));
    // SetPixelData from managed arrays of uncompressed texels.
    // `data` is a managed array, or (pointer forms, NativeArray sources) an
    // address with `count` elements of `element_size` bytes.
    let set_data_from = |e: &Engine, vm: &mut Runtime, this: &Value, data: &Value, count: Option<i32>, mip: i32, slice_index: i32, element_size: i32, start: i32| -> R<Option<Value>> {
        let id = pages::resolve(e, e.world()?.id(this)?)?;
        require_readable(e, id)?;
        pages::sync(e, vm, id)?;
        let bytes = match count {
            None => element_range(vm, data, start, element_size)?,
            Some(count) => {
                let size = usize::try_from(element_size.max(1)).map_err(|_| host("element size"))?;
                let (start, count) = (usize::try_from(start).map_err(|_| host("negative start"))?, usize::try_from(count).map_err(|_| host("negative count"))?);
                let len = count.checked_sub(start).and_then(|n| n.checked_mul(size)).ok_or_else(|| host("SetPixelData start index out of range"))?;
                let address = (data.as_native_int()? as usize).checked_add(start * size).ok_or_else(|| host("pixel source address overflow"))?;
                vm.read_native(address, len)?
            }
        };
        let format = asset_fields(e, id)?.0.int("m_TextureFormat").unwrap_or(4) as i32;
        let mut g = e.gfx()?;
        let v = g.volumes.get_mut(&id).ok_or_else(|| host("texture has no CPU pixel copy"))?;
        let (_, extent) = v.level(mip)?;
        if slice_index < 0 {
            let texels = decode_texels(&bytes, format, extent.iter().product())?;
            v.write(mip, texels)?;
        } else {
            let texels = decode_texels(&bytes, format, extent[0] * extent[1])?;
            v.write_slice(mip, slice_index, texels)?;
        }
        drop(g);
        pages::refresh(e, vm, id)?;
        Ok(boolean(true))
    };
    let set_data = move |e: &Engine, vm: &mut Runtime, this: &Value, data: &Value, mip: i32, slice_index: i32, element_size: i32, start: i32| set_data_from(e, vm, this, data, None, mip, slice_index, element_size, start);
    // Pointer forms (2019.4 NativeArray): data, mip, [face/slice…],
    // element size, element count, start element.
    on(vm, e, OWNER, &["SetPixelDataImpl"], 5, false, move |e, vm, a| set_data_from(e, vm, &a[0], &a[1], Some(a[4].as_i32()?), a[2].as_i32()?, -1, a[3].as_i32()?, a[5].as_i32()?));
    on(vm, e, ARRAY, &["SetPixelDataImpl"], 6, false, move |e, vm, a| set_data_from(e, vm, &a[0], &a[1], Some(a[5].as_i32()?), a[2].as_i32()?, a[3].as_i32()?, a[4].as_i32()?, a[6].as_i32()?));
    on(vm, e, CUBE, &["SetPixelDataImpl"], 6, false, move |e, vm, a| set_data_from(e, vm, &a[0], &a[1], Some(a[5].as_i32()?), a[2].as_i32()?, slice(&a[3], 0)?, a[4].as_i32()?, a[6].as_i32()?));
    on(vm, e, CUBE_ARRAY, &["SetPixelDataImpl"], 7, false, move |e, vm, a| {
        let s = slice(&a[3], a[4].as_i32()?)?;
        set_data_from(e, vm, &a[0], &a[1], Some(a[6].as_i32()?), a[2].as_i32()?, s, a[5].as_i32()?, a[7].as_i32()?)
    });
    on(vm, e, OWNER, &["SetPixelDataImplArray"], 5, false, move |e, vm, a| set_data(e, vm, &a[0], &a[1], a[2].as_i32()?, -1, a[3].as_i32()?, a[5].as_i32()?));
    on(vm, e, ARRAY, &["SetPixelDataImplArray"], 6, false, move |e, vm, a| set_data(e, vm, &a[0], &a[1], a[2].as_i32()?, a[3].as_i32()?, a[4].as_i32()?, a[6].as_i32()?));
    on(vm, e, CUBE, &["SetPixelDataImplArray"], 6, false, move |e, vm, a| set_data(e, vm, &a[0], &a[1], a[2].as_i32()?, slice(&a[3], 0)?, a[4].as_i32()?, a[6].as_i32()?));
    on(vm, e, CUBE_ARRAY, &["SetPixelDataImplArray"], 7, false, move |e, vm, a| {
        let s = slice(&a[3], a[4].as_i32()?)?;
        set_data(e, vm, &a[0], &a[1], a[2].as_i32()?, s, a[5].as_i32()?, a[7].as_i32()?)
    });
    // Texture3D single voxels (mip 0) and trilinear reads.
    let voxel = |e: &Engine, id: i32, mip: i32, x: i32, y: i32, z: i32| -> R<usize> {
        let g = e.gfx()?;
        let v = g.volumes.get(&id).ok_or_else(|| host("Texture3D has no CPU pixel copy"))?;
        let d = v.level(mip)?.1.map(|n| n as i32);
        let (x, y, z) = (x.clamp(0, d[0] - 1), y.clamp(0, d[1] - 1), z.clamp(0, d[2] - 1));
        Ok(((z * d[1] + y) * d[0] + x) as usize)
    };
    on(vm, e, OWNER, &["GetPixelImpl_Injected"], 5, false, move |e, vm, a| {
        let id = pages::resolve(e, e.world()?.id(&a[0])?)?;
        require_readable(e, id)?;
        pages::sync(e, vm, id)?;
        let at = voxel(e, id, a[1].as_i32()?, a[2].as_i32()?, a[3].as_i32()?, a[4].as_i32()?)?;
        let p = e.gfx()?.volumes.get(&id).ok_or_else(|| host("Texture3D"))?.read(a[1].as_i32()?)?[at];
        e.layouts.put_color(vm, &a[5], p.map(|c| f32::from(c) / 255.0))?;
        Ok(None)
    });
    on(vm, e, OWNER, &["SetPixelImpl_Injected"], 5, false, move |e, vm, a| {
        let id = pages::resolve(e, e.world()?.id(&a[0])?)?;
        require_readable(e, id)?;
        pages::sync(e, vm, id)?;
        let at = voxel(e, id, a[1].as_i32()?, a[2].as_i32()?, a[3].as_i32()?, a[4].as_i32()?)?;
        let c = e.layouts.color(vm, &a[5])?.map(|v| (v.clamp(0.0, 1.0) * 255.0).round() as u8);
        let mip = a[1].as_i32()?.max(0);
        let mut g = e.gfx()?;
        let v = g.volumes.get_mut(&id).ok_or_else(|| host("Texture3D"))?;
        let mut level = (*v.read(mip)?).clone();
        level[at] = c;
        v.write(mip, level)?;
        drop(g);
        pages::refresh(e, vm, id)?;
        Ok(None)
    });
    on(vm, e, OWNER, &["GetPixelBilinearImpl_Injected"], 5, false, |e, vm, a| {
        let id = pages::resolve(e, e.world()?.id(&a[0])?)?;
        require_readable(e, id)?;
        pages::sync(e, vm, id)?;
        let uvw = [crate::native::math::f32_arg(&a[2])?, crate::native::math::f32_arg(&a[3])?, crate::native::math::f32_arg(&a[4])?];
        let g = e.gfx()?;
        let v = g.volumes.get(&id).ok_or_else(|| host("Texture3D"))?;
        let mip = a[1].as_i32()?.max(0);
        let (_, d) = v.level(mip)?;
        let data = v.read(mip)?;
        // Repeat addressing at texel centres.
        let at = |x: i64, y: i64, z: i64| {
            let (x, y, z) = (x.rem_euclid(d[0] as i64) as usize, y.rem_euclid(d[1] as i64) as usize, z.rem_euclid(d[2] as i64) as usize);
            data[(z * d[1] + y) * d[0] + x].map(|c| f32::from(c) / 255.0)
        };
        let p: [f32; 3] = std::array::from_fn(|i| uvw[i] * d[i] as f32 - 0.5);
        let base: [i64; 3] = std::array::from_fn(|i| p[i].floor() as i64);
        let t: [f32; 3] = std::array::from_fn(|i| p[i] - base[i] as f32);
        let mut out = [0f32; 4];
        for corner in 0..8 {
            let o = [corner & 1, (corner >> 1) & 1, (corner >> 2) & 1];
            let w: f32 = (0..3).map(|i| if o[i] == 1 { t[i] } else { 1.0 - t[i] }).product();
            let c = at(base[0] + o[0] as i64, base[1] + o[1] as i64, base[2] + o[2] as i64);
            for k in 0..4 {
                out[k] += c[k] * w;
            }
        }
        drop(g);
        e.layouts.put_color(vm, &a[5], out)?;
        Ok(None)
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn volume_apply_preserves_slice_order_mips_and_published_data() {
        let mut v = Volume::new([3, 2, 2], 4, -1).unwrap();
        let pixels = (0..12).map(|p| [p * 2; 4]).collect::<Vec<_>>();
        v.write(0, pixels.clone()).unwrap();
        assert_eq!(v.read(0).unwrap()[6], [12; 4]);
        assert!(v.published[0].is_none());
        assert!(v.write(0, vec![[0; 4]; 2]).is_err());
        v.apply(true, false).unwrap();
        assert_eq!(&**v.published[0].as_ref().unwrap(), &pixels);
        assert_eq!(v.read(1).unwrap()[0], [11; 4]);
        v.write(0, vec![[255; 4]; 12]).unwrap();
        assert_eq!(v.published[0].as_ref().unwrap()[0], [0; 4]);
        v.apply(false, true).unwrap();
        assert!(v.read(0).is_err());
        assert_eq!(v.published[0].as_ref().unwrap()[0], [255; 4]);
        assert_eq!(v.published[1].as_ref().unwrap()[0], [11; 4]);
    }
}
