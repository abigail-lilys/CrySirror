// SPDX-License-Identifier: MPL-2.0
//! The rest of Texture2D and ImageConversion: mip streaming state, the
//! built-in solid textures, raw texel data, SetPixelData, atlas packing and
//! JPG/TGA/EXR encoding.
//!
//! Textures are fully resident (no mip streaming), so requested and loaded
//! mip levels are reported as level 0 and requests are kept for read-back.
//! Raw data is the serialized image data of an unmodified texture, or the
//! CPU pixels re-encoded for uncompressed 8-bit formats; compressed formats
//! cannot be re-encoded and fail visibly.
use super::*;
use super::volume::decode_texels;
use std::collections::HashMap;

#[derive(Default)]
pub(crate) struct State {
    requested: HashMap<i32, i32>,
    minimum: HashMap<i32, i32>,
    load_all: HashMap<i32, bool>,
    solids: HashMap<&'static str, i32>,
}

impl State {
    pub(crate) fn remove(&mut self, id: i32) {
        self.requested.remove(&id);
        self.minimum.remove(&id);
        self.load_all.remove(&id);
        self.solids.retain(|_, handle| *handle != id);
    }
}

/// A built-in 4x4 solid texture with Unity's default-texture colour.
fn named_solid(e: &Engine, vm: &mut Runtime, name: &'static str, unity_name: &str, linear: bool) -> R<Value> {
    let cached = e.gfx()?.texture_settings.solids.get(name).copied();
    if let Some(id) = cached {
        return e.world()?.wrapper(id);
    }
    let c = crate::shader::default_texture_value(name);
    let ty = e.managed_type(vm, "UnityEngine.Texture2D")?;
    let obj = vm.new_object(&ty)?;
    let id = create_texture(e, vm, &Value::Object(obj), 4, 4, 4)?;
    {
        let mut g = e.gfx()?;
        if let Some(p) = g.textures.get_mut(&id) {
            let px = c.map(|v| (v * 255.0).round() as u8);
            for chunk in std::sync::Arc::make_mut(&mut p.rgba).chunks_mut(4) {
                chunk.copy_from_slice(&px);
            }
        }
    }
    e.world()?.obj_mut(id)?.name = unity_name.to_owned();
    let _ = linear;
    e.gfx()?.texture_settings.solids.insert(name, id);
    e.world()?.wrapper(id)
}

/// Rows of an RGBA8 surface flipped between top-down and Unity's bottom-up.
pub(crate) fn flip_rows(rgba: &[u8], width: u32, height: u32) -> Vec<u8> {
    let row = width as usize * 4;
    let mut out = Vec::with_capacity(rgba.len());
    for y in (0..height as usize).rev() {
        out.extend_from_slice(&rgba[y * row..(y + 1) * row]);
    }
    out
}

/// Encode bottom-up RGBA8 texels into an uncompressed TextureFormat. Float
/// formats hold what the decoded pixels do: values between zero and one.
pub(crate) fn encode_texels(rgba: &[u8], format: i32) -> R<Vec<u8>> {
    let px = rgba.chunks_exact(4);
    Ok(match format {
        1 => px.map(|p| p[3]).collect(),
        3 => px.flat_map(|p| [p[0], p[1], p[2]]).collect(),
        4 => rgba.to_vec(),
        5 => px.flat_map(|p| [p[3], p[0], p[1], p[2]]).collect(),
        14 => px.flat_map(|p| [p[2], p[1], p[0], p[3]]).collect(),
        62 => px.flat_map(|p| [p[0], p[1]]).collect(),
        63 => px.map(|p| p[0]).collect(),
        15..=17 => px.flat_map(|p| p[..1 << (format - 15)].iter().flat_map(|&c| half::f16::from_f32(f32::from(c) / 255.).to_le_bytes())).collect(),
        18..=20 => px.flat_map(|p| p[..1 << (format - 18)].iter().flat_map(|&c| (f32::from(c) / 255.).to_le_bytes())).collect(),
        _ => return Err(host(format!("raw texture data for TextureFormat {format} cannot be re-encoded from decoded pixels"))),
    })
}

pub(super) fn raw_data(e: &Engine, id: i32) -> R<Vec<u8>> {
    require_readable(e, id)?;
    let (format, authored, file) = props::with_fields(e, id, |f, file| {
        (
            f.int("m_TextureFormat").unwrap_or(4) as i32,
            f.get("image data").is_some() || f.fields("m_StreamData").is_some(),
            file,
        )
    })?;
    let mut out = Vec::new();
    for mip in 0..mips::count(e, id)? {
        let (raw, pristine) = {
            let gfx = e.gfx()?;
            let chain = gfx.mip_chains.get(&id);
            if let Some(bytes) = chain.and_then(|c| c.encoded_levels.get(&(mip as u32))) {
                out.try_reserve(bytes.len())
                    .map_err(|_| host("raw texture allocation failed"))?;
                out.extend_from_slice(bytes);
                continue;
            }
            let changed = if mip == 0 {
                gfx.texture_edits.contains_key(&id)
            } else {
                chain.is_some_and(|c| c.pending.contains_key(&(mip as u32)))
            };
            let staged = chain.and_then(|c| c.staged_raw.clone());
            let replaced = if mip == 0 {
                chain.is_some_and(|c| c.edited_base)
            } else {
                chain.is_some_and(|c| c.base.is_some() || c.published.contains_key(&(mip as u32)))
            };
            let raw = if changed {
                None
            } else {
                staged.or_else(|| {
                    chain
                        .filter(|_| !replaced)
                        .and_then(|c| c.uploaded_raw.clone())
                })
            };
            (raw, !changed && !replaced)
        };
        let bytes = if let Some(raw) = raw {
            out.extend_from_slice(raw.bytes(mip as u32));
            continue;
        } else if authored && pristine {
            let level = props::with_fields(e, id, |f, _| {
                crate::unity6::TextureLevel::select(f, mip as u32)
            })?
            .map_err(anyhow_err)?;
            let files = e.files()?;
            level
                .bytes(&|p| texture_stream(&files, file, p))
                .map_err(anyhow_err)?
        } else {
            let p = mips::cpu(e, id, mip)?;
            encode_texels(&flip_rows(&p.rgba, p.width, p.height), format)?
        };
        out.try_reserve(bytes.len())
            .map_err(|_| host("raw texture allocation failed"))?;
        out.extend(bytes);
    }
    Ok(out)
}

fn surface(e: &Engine, id: i32) -> R<crysirror_image::ImageSurface> {
    let p = cpu_pixels(e, id)?;
    Ok(crysirror_image::ImageSurface { width: p.width, height: p.height, rgba: p.rgba.to_vec() })
}

fn bytes_out(vm: &mut Runtime, bytes: Vec<u8>) -> R<Option<Value>> {
    Ok(Some(Value::Object(vm.new_byte_array(bytes)?)))
}

fn exr(s: &crysirror_image::ImageSurface, flags: i32) -> R<Vec<u8>> {
    let px: Vec<[f32; 4]> = s.rgba.chunks_exact(4).map(|p| std::array::from_fn(|i| f32::from(p[i]) / 255.0)).collect();
    // Texture2D.EXRFlags.OutputAsFloat = 1; compression flags select an
    // encoding only, and the file is written uncompressed.
    crysirror_image::encode_exr(s.width, s.height, &px, flags & 1 != 0).map_err(anyhow_err)
}

pub(super) fn encode_png_surface(surface: &crysirror_image::ImageSurface, format: i32) -> R<Vec<u8>> {
    use crysirror_image::PngChannels;
    let channels = match format {
        3 => PngChannels::Rgb,
        63 => PngChannels::RedAsGray,
        _ => PngChannels::Rgba,
    };
    crysirror_image::encode_png_channels(surface, channels).map_err(anyhow_err)
}

fn array_surface(vm: &Runtime, args: &[Value]) -> R<(crysirror_image::ImageSurface, i32)> {
    let format = super::super::graphics_format::texture_id(args[1].as_i32()?)?;
    let width = args[2].as_i32()? as u32;
    let height = args[3].as_i32()? as u32;
    let stride = args[4].as_i32()? as u32 as usize;
    let crysirror_dotnet::clr::value::ObjectData::Array { elements, .. } = vm.heap.get(args[0].as_object()?)? else {
        return Err(host("image conversion requires an array"));
    };
    let raw = elements.packed().ok_or_else(|| host("image conversion requires a blittable array"))?;
    let rgba = unpack_rows(raw.bytes(), format, width, height, stride)?;
    Ok((crysirror_image::ImageSurface { width, height, rgba }, format))
}

fn unpack_rows(bytes: &[u8], format: i32, width: u32, height: u32, stride: usize) -> R<Vec<u8>> {
    let output_len = crysirror_image::rgba_len(width, height).map_err(anyhow_err)?;
    let row_len = crate::unity6::encoded_size(format, width, 1).map_err(anyhow_err)?;
    let stride = if stride == 0 { row_len } else { stride };
    let last = (height as usize - 1).checked_mul(stride).and_then(|n| n.checked_add(row_len));
    if stride < row_len || last.is_none_or(|end| end > bytes.len()) {
        return Err(host("incomplete or overlapping image rows"));
    }
    let mut rgba = Vec::new();
    rgba.try_reserve_exact(output_len).map_err(|_| host("image array allocation failed"))?;
    for y in (0..height as usize).rev() {
        let start = y * stride;
        for pixel in decode_texels(&bytes[start..start + row_len], format, width as usize)? {
            rgba.extend_from_slice(&pixel);
        }
    }
    Ok(rgba)
}

/// Shelf packing of `sizes` (width, height) with `padding` into a square of
/// side `atlas`; `None` for entries that do not fit.
fn shelf_pack(sizes: &[(i32, i32)], padding: i32, atlas: i32) -> Vec<Option<[i32; 4]>> {
    let mut order: Vec<usize> = (0..sizes.len()).collect();
    order.sort_by_key(|&i| std::cmp::Reverse(sizes[i].1));
    let mut out = vec![None; sizes.len()];
    let (mut x, mut y, mut shelf) = (0, 0, 0);
    for i in order {
        let (w, h) = sizes[i];
        if x + w > atlas {
            x = 0;
            y += shelf + padding;
            shelf = 0;
        }
        if x + w <= atlas && y + h <= atlas {
            out[i] = Some([x, y, w, h]);
            x += w + padding;
            shelf = shelf.max(h);
        }
    }
    out
}

pub(super) fn install(vm: &mut Runtime, e: &Shared) {
    const T2: &str = "UnityEngine.Texture2D";
    // ---- Mip streaming: every level is resident ----
    for name in ["get_calculatedMipmapLevel", "get_desiredMipmapLevel", "get_loadedMipmapLevel", "get_loadingMipmapLevel"] {
        for owner in [T2, "UnityEngine.Cubemap"] {
            on(vm, e, owner, &[name], 0, false, |_, _, _| Ok(Some(Value::I32(0))));
        }
    }
    for owner in [T2, "UnityEngine.Cubemap"] {
        on(vm, e, owner, &["get_requestedMipmapLevel"], 0, false, |e, _, a| { let id = e.world()?.id(&a[0])?; Ok(Some(Value::I32(*e.gfx()?.texture_settings.requested.get(&id).unwrap_or(&0)))) });
        on(vm, e, owner, &["set_requestedMipmapLevel"], 1, false, |e, _, a| { let id = e.world()?.id(&a[0])?; e.gfx()?.texture_settings.requested.insert(id, a[1].as_i32()?); Ok(None) });
        on(vm, e, owner, &["ClearRequestedMipmapLevel"], 0, false, |e, _, a| { let id = e.world()?.id(&a[0])?; e.gfx()?.texture_settings.requested.remove(&id); Ok(None) });
        on(vm, e, owner, &["IsRequestedMipmapLevelLoaded"], 0, false, |_, _, _| Ok(boolean(true)));
        on(vm, e, owner, &["get_loadAllMips"], 0, false, |e, _, a| { let id = e.world()?.id(&a[0])?; Ok(boolean(*e.gfx()?.texture_settings.load_all.get(&id).unwrap_or(&false))) });
        on(vm, e, owner, &["set_loadAllMips"], 1, false, |e, _, a| { let id = e.world()?.id(&a[0])?; e.gfx()?.texture_settings.load_all.insert(id, bool_arg(&a[1])?); Ok(None) });
        table(vm, e, owner, &[
            ("streamingMipmaps", "m_StreamingMipmaps", P::Bool(false)),
            ("streamingMipmapsPriority", "m_StreamingMipmapsPriority", P::Int(0)),
        ]);
    }
    on(vm, e, T2, &["get_minimumMipmapLevel"], 0, false, |e, _, a| { let id = e.world()?.id(&a[0])?; Ok(Some(Value::I32(*e.gfx()?.texture_settings.minimum.get(&id).unwrap_or(&0)))) });
    on(vm, e, T2, &["set_minimumMipmapLevel"], 1, false, |e, _, a| { let id = e.world()?.id(&a[0])?; e.gfx()?.texture_settings.minimum.insert(id, a[1].as_i32()?); Ok(None) });
    on(vm, e, T2, &["ClearMinimumMipmapLevel"], 0, false, |e, _, a| { let id = e.world()?.id(&a[0])?; e.gfx()?.texture_settings.minimum.remove(&id); Ok(None) });
    on(vm, e, T2, &["get_isPreProcessed"], 0, false, |_, _, _| Ok(boolean(false)));

    // ---- Built-in solid textures ----
    on(vm, e, T2, &["get_grayTexture"], 0, true, |e, vm, _| named_solid(e, vm, "gray", "UnityGrey", false).map(Some));
    on(vm, e, T2, &["get_linearGrayTexture"], 0, true, |e, vm, _| named_solid(e, vm, "lineargray", "UnityLinearGrey", true).map(Some));
    on(vm, e, T2, &["get_normalTexture"], 0, true, |e, vm, _| named_solid(e, vm, "bump", "UnityNormalMap", true).map(Some));
    on(vm, e, T2, &["get_redTexture"], 0, true, |e, vm, _| named_solid(e, vm, "red", "UnityRed", false).map(Some));

    // ---- Raw data ----
    on(vm, e, T2, &["GetRawTextureData"], 0, false, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        let bytes = match pages::mapped(e,vm,id)? { Some(b) => b, None => raw_data(e,id)? };
        bytes_out(vm, bytes)
    });
    on(vm, e, T2, &["GetRawImageDataSize", "GetDataSize"], 0, false, |e, _, a| {
        let id = e.world()?.id(&a[0])?;
        require_readable(e, id)?;
        let format = props::get_num(e, id, "m_TextureFormat", 4.)? as i32;
        let mut bytes = 0i64;
        for mip in 0..mips::count(e, id)? {
            let (w, h) = mips::size(e, id, mip)?;
            let size = crate::unity6::encoded_size(format, w as u32, h as u32).map_err(anyhow_err)?;
            let size = i64::try_from(size).map_err(|_| host("raw texture size overflow"))?;
            bytes = bytes.checked_add(size).ok_or_else(|| host("raw texture size overflow"))?;
        }
        Ok(Some(Value::I64(bytes)))
    });
    for (name, pointer) in [("SetPixelDataImpl", true), ("SetPixelDataImplArray", false)] {
        on(vm, e, T2, &[name], 5, false, move |e, vm, a| super::pixel_data::set(e, vm, a, pointer));
    }
    // 6000.4: the source is a span of bytes.
    on(vm, e, T2, &["SetPixelDataImplSpan"], 5, false, |e, vm, a| {
        let image = vm.span_image(&a[1])?;
        super::pixel_data::set_image(e, a, image)
    });
    // A compressed copy decodes to the same pixels here.
    on(vm, e, T2, &["INTERNAL_CALL_Compress"], 2, true, |_, _, _| Ok(None));

    // ---- Atlases ----
    let atlas_rects = |e: &Engine, vm: &mut Runtime, sizes: &Value, padding: i32, atlas: i32| -> R<Vec<[f32; 4]>> {
        let items = if sizes.is_null() { Vec::new() } else { vm.array_values(sizes)? };
        let sizes = items.iter().map(|v| e.layouts.vec2(vm, v).map(|s| (s.x.round() as i32, s.y.round() as i32))).collect::<R<Vec<_>>>()?;
        Ok(shelf_pack(&sizes, padding, atlas).into_iter().map(|r| r.map_or([0.0; 4], |r| r.map(|v| v as f32))).collect())
    };
    on(vm, e, T2, &["GenerateAtlasImpl"], 4, true, move |e, vm, a| {
        let rects = atlas_rects(e, vm, &a[0], a[1].as_i32()?, a[2].as_i32()?)?;
        let values = rects.into_iter().map(|r| e.layouts.new_rect(vm, r)).collect::<R<Vec<_>>>()?;
        let ty = e.managed_type(vm, "UnityEngine.Rect")?;
        let array = Value::Object(vm.new_array(ty, values)?);
        crate::native::math::put(vm, &a[3], array)?;
        Ok(None)
    });
    on(vm, e, T2, &["GenerateAtlasInternal"], 4, true, move |e, vm, a| {
        let rects = atlas_rects(e, vm, &a[0], a[1].as_i32()?, a[2].as_i32()?)?;
        let values = rects.into_iter().map(|r| e.layouts.new_rect(vm, r)).collect::<R<Vec<_>>>()?;
        if let Value::Object(l) = &a[3] {
            vm.list_assign(*l, values)?;
        }
        Ok(None)
    });
    // PackTextures: shelf-pack into the smallest power-of-two square up to
    // the maximum, halving every source when they do not fit.
    on(vm, e, T2, &["PackTextures"], 4, false, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        let padding = a[2].as_i32()?.max(0);
        let max = a[3].as_i32()?.clamp(1, 16384);
        let sources = if a[1].is_null() { Vec::new() } else { vm.array_values(&a[1])? };
        let mut surfaces = Vec::with_capacity(sources.len());
        for s in &sources {
            let sid = e.world()?.id(s)?;
            surfaces.push(surface(e, sid)?);
        }
        let mut scale = 1u32;
        let (side, rects) = loop {
            let sizes: Vec<(i32, i32)> = surfaces.iter().map(|s| ((s.width / scale).max(1) as i32, (s.height / scale).max(1) as i32)).collect();
            let mut side = 1;
            let fit = loop {
                let r = shelf_pack(&sizes, padding, side);
                if r.iter().all(Option::is_some) || side >= max {
                    break r;
                }
                side = (side * 2).min(max);
            };
            if fit.iter().all(Option::is_some) || scale >= 1 << 14 {
                break (side, fit);
            }
            scale *= 2;
        };
        let mut atlas = vec![0u8; (side * side * 4) as usize];
        for (s, r) in surfaces.iter().zip(&rects) {
            let Some([x, y, w, h]) = *r else { continue };
            // Nearest sampling of the (possibly halved) source, bottom-up.
            for j in 0..h {
                for i in 0..w {
                    let sx = (i as u32 * s.width / w as u32).min(s.width - 1);
                    let sy = (j as u32 * s.height / h as u32).min(s.height - 1);
                    let src = (((s.height - 1 - sy) * s.width + sx) * 4) as usize;
                    let (tx, ty) = (x + i, y + j);
                    let dst = (((side - 1 - ty) * side + tx) * 4) as usize;
                    atlas[dst..dst + 4].copy_from_slice(&s.rgba[src..src + 4]);
                }
            }
        }
        {
            let mut g = e.gfx()?;
            let revision = g.revision();
            g.texture_edits.remove(&id);
            g.textures.insert(id, Pixels { width: side as u32, height: side as u32, rgba: atlas.into(), revision });
        }
        props::update_fields(e, id, |f| {
            props::set_field(f, "m_Width", managed::Value::Int(i64::from(side)));
            props::set_field(f, "m_Height", managed::Value::Int(i64::from(side)));
            if bool_arg(&a[4]).unwrap_or(false) {
                props::set_field(f, "m_IsReadable", managed::Value::Bool(false));
            }
        })?;
        let n = side as f32;
        let values = rects.iter().map(|r| e.layouts.new_rect(vm, r.map_or([0.0; 4], |[x, y, w, h]| [x as f32 / n, y as f32 / n, w as f32 / n, h as f32 / n]))).collect::<R<Vec<_>>>()?;
        let ty = e.managed_type(vm, "UnityEngine.Rect")?;
        Ok(Some(Value::Object(vm.new_array(ty, values)?)))
    });

    // ---- Encoding ----
    const IC: &str = "UnityEngine.ImageConversion";
    on(vm, e, IC, &["EncodeToJPG"], 2, true, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        let s = surface(e, id)?;
        let jpg = crysirror_image::encode_jpeg(&s, a[1].as_i32()?.clamp(1, 100) as u8).map_err(anyhow_err)?;
        bytes_out(vm, jpg)
    });
    on(vm, e, IC, &["EncodeToTGA"], 1, true, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        let tga = crysirror_image::encode_tga(&surface(e, id)?).map_err(anyhow_err)?;
        bytes_out(vm, tga)
    });
    on(vm, e, IC, &["EncodeToEXR"], 2, true, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        let out = exr(&surface(e, id)?, a[1].as_i32()?)?;
        bytes_out(vm, out)
    });
    // EncodeArrayTo*(data, GraphicsFormat, width, height, rowBytes, …):
    // uncompressed 8-bit texel rows, bottom row first.
    // UnsafeEncodeNativeArrayTo*(void* data, ref int size, GraphicsFormat,
    // width, height, rowBytes, …): the encoded file in a Persistent
    // allocation the NativeArray result owns.
    fn native_surface(vm: &mut Runtime, a: &[Value]) -> R<(crysirror_image::ImageSurface, i32)> {
        let format = super::super::graphics_format::texture_id(a[2].as_i32()?)?;
        let (width, height) = (a[3].as_i32()? as u32, a[4].as_i32()? as u32);
        let row_len = crate::unity6::encoded_size(format, width, 1).map_err(anyhow_err)?;
        let stride = match a[5].as_i32()? as u32 as usize { 0 => row_len, s => s };
        let len = (height as usize).saturating_sub(1).checked_mul(stride).and_then(|n| n.checked_add(row_len)).ok_or_else(|| host("image size overflow"))?;
        let bytes = vm.read_native(a[0].as_native_int()? as usize, len)?;
        let rgba = unpack_rows(&bytes, format, width, height, stride)?;
        Ok((crysirror_image::ImageSurface { width, height, rgba }, format))
    }
    fn native_out(e: &Engine, vm: &mut Runtime, size: &Value, file: Vec<u8>) -> R<Option<Value>> {
        let address = crate::native::bind::collections::persistent_bytes(e, vm, &file)?;
        crate::native::math::put(vm, size, Value::I32(i32::try_from(file.len()).map_err(|_| host("encoded image too large"))?))?;
        Ok(Some(Value::NativeInt(address as isize)))
    }
    on(vm, e, IC, &["UnsafeEncodeNativeArrayToPNG"], 6, true, |e, vm, a| {
        let (s, format) = native_surface(vm, a)?;
        native_out(e, vm, &a[1], encode_png_surface(&s, format)?)
    });
    on(vm, e, IC, &["UnsafeEncodeNativeArrayToTGA"], 6, true, |e, vm, a| {
        let (s, _) = native_surface(vm, a)?;
        native_out(e, vm, &a[1], crysirror_image::encode_tga(&s).map_err(anyhow_err)?)
    });
    on(vm, e, IC, &["UnsafeEncodeNativeArrayToJPG"], 7, true, |e, vm, a| {
        let (s, _) = native_surface(vm, a)?;
        native_out(e, vm, &a[1], crysirror_image::encode_jpeg(&s, a[6].as_i32()?.clamp(1, 100) as u8).map_err(anyhow_err)?)
    });
    on(vm, e, IC, &["UnsafeEncodeNativeArrayToEXR"], 7, true, |e, vm, a| {
        let (s, _) = native_surface(vm, a)?;
        native_out(e, vm, &a[1], exr(&s, a[6].as_i32()?)?)
    });
    on(vm, e, IC, &["EncodeArrayToPNG"], 5, true, |_, vm, a| {
        let (s, format) = array_surface(vm, a)?;
        bytes_out(vm, encode_png_surface(&s, format)?)
    });
    on(vm, e, IC, &["EncodeArrayToTGA"], 5, true, |_, vm, a| {
        let (s, _) = array_surface(vm, a)?;
        bytes_out(vm, crysirror_image::encode_tga(&s).map_err(anyhow_err)?)
    });
    on(vm, e, IC, &["EncodeArrayToJPG"], 6, true, |_, vm, a| {
        let (s, _) = array_surface(vm, a)?;
        bytes_out(vm, crysirror_image::encode_jpeg(&s, a[5].as_i32()?.clamp(1, 100) as u8).map_err(anyhow_err)?)
    });
    on(vm, e, IC, &["EncodeArrayToEXR"], 6, true, |_, vm, a| {
        let (s, _) = array_surface(vm, a)?;
        bytes_out(vm, exr(&s, a[5].as_i32()?)?)
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn image_array_rejects_invalid_layout_before_reserving_output() {
        let bytes = [0; 8];
        for (width, height, stride) in [(0, 2, 0), (1, 2, 3), (1, 2, 5), (u32::MAX, 2, 0), (1, 3, usize::MAX)] {
            assert!(unpack_rows(&bytes, 4, width, height, stride).is_err());
        }
    }

    #[test]
    fn shelf_packing_places_tallest_first_without_overlap() {
        let r = shelf_pack(&[(4, 2), (4, 4), (2, 2)], 0, 8);
        assert_eq!(r[1], Some([0, 0, 4, 4]));
        assert_eq!(r[0], Some([4, 0, 4, 2]));
        assert_eq!(r[2], Some([0, 4, 2, 2]));
        assert_eq!(shelf_pack(&[(9, 1)], 0, 8), vec![None]);
    }

    #[test]
    fn raw_texels_round_trip_through_their_formats() {
        let rgba = [10, 20, 30, 40, 50, 60, 70, 80];
        for format in [4, 5, 14] {
            let raw = encode_texels(&rgba, format).unwrap();
            let back: Vec<u8> = decode_texels(&raw, format, 2).unwrap().concat();
            assert_eq!(back, rgba, "format {format}");
        }
        assert!(encode_texels(&rgba, 12).is_err());
    }
}
