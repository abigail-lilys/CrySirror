// SPDX-License-Identifier: MPL-2.0
//! Preserve scalar and two-channel float data separately from the 8-bit
//! preview. In particular a packed vertex word can contain a NaN payload.
use super::*;

pub(super) fn components(format: i32) -> Option<usize> {
    match format {
        18 => Some(1),
        19 => Some(2),
        _ => None,
    }
}

pub(super) fn texel(bytes: &[u8], channels: usize, pixel: usize) -> [f32; 4] {
    let mut color = [0., 0., 0., 1.];
    for (i, v) in color.iter_mut().enumerate().take(channels) {
        let pos = (pixel * channels + i) * 4;
        *v = f32::from_le_bytes(bytes[pos..pos + 4].try_into().unwrap());
    }
    color
}

/// Inputs have been range-checked by read_block. Float reads use Unity's
/// bottom-up row order, unlike the CPU preview used by the renderer.
pub(super) fn block(
    e: &Engine,
    vm: &mut Runtime,
    id: i32,
    mip: i32,
    rect: [i32; 4],
) -> R<Option<Value>> {
    let Some(channels) = components(props::get_num(e, id, "m_TextureFormat", 4.)? as i32) else {
        return Ok(None);
    };
    let (w, h) = mips::size(e, id, mip)?;
    if w <= 0 || h <= 0 {
        return Ok(None);
    }
    let [x, y, bw, bh] = rect;
    let mut values = Vec::new();
    {
        let gfx = e.gfx()?;
        let Some(bytes) = gfx
            .mip_chains
            .get(&id)
            .and_then(|m| m.encoded_levels.get(&(mip as u32)))
        else {
            return Ok(None);
        };
        if bytes.len() != w as usize * h as usize * channels * 4 {
            return Err(host("invalid float texture size"));
        }
        for j in 0..bh {
            for i in 0..bw {
                let col = x.saturating_add(i).clamp(0, w - 1);
                let row = y.saturating_add(j).clamp(0, h - 1);
                let c = texel(bytes, channels, (row * w + col) as usize);
                values.push(e.layouts.make(vm, "UnityEngine.Color", &c)?);
            }
        }
    }
    let ty = e.layouts.get(vm, "UnityEngine.Color")?.ty;
    Ok(Some(Value::Object(vm.new_array(ty, values)?)))
}

pub(in crate::native::bind) fn publish(
    e: &Engine,
    vm: &mut Runtime,
    previous: &Value,
    size: [usize; 2],
    format: i32,
    raw: Vec<u8>,
) -> R<Value> {
    let channels = components(format).ok_or_else(|| host("expected RFloat or RGFloat"))?;
    let [w, h] = size;
    if !(1..=16384).contains(&w) || !(1..=16384).contains(&h) || w * h * 4 * channels != raw.len() {
        return Err(host("invalid float texture extent"));
    }
    let mut preview = vec![0u8; w * h * 4];
    for (n, chunk) in raw.chunks_exact(channels * 4).enumerate() {
        let index = ((h - 1 - n / w) * w + n % w) * 4;
        let color = texel(chunk, channels, 0);
        preview[index..index + 4].copy_from_slice(&color.map(|v| (v * 255.).round() as u8));
    }
    let (id, wrapper) = if previous.is_null() {
        let ty = e.managed_type(vm, "UnityEngine.Texture2D")?;
        let obj = vm.new_object(&ty)?;
        (
            new_asset(e, vm, obj, CLASS_TEXTURE_2D, "", Fields::default())?,
            Value::Object(obj),
        )
    } else {
        let w = e.world()?;
        let id = w.id(previous)?;
        if w.obj(id)?.class != CLASS_TEXTURE_2D {
            return Err(host("expected Texture2D output"));
        }
        (id, previous.clone())
    };
    e.gfx()?.pages.unmap(vm, id)?;
    props::update_fields(e, id, |fields| {
        fields
            .0
            .retain(|(k, _)| k != "image data" && k != "m_StreamData");
        for (k, v) in [
            ("m_Width", w as i64),
            ("m_Height", h as i64),
            ("m_TextureFormat", i64::from(format)),
            ("m_MipCount", 1),
            ("m_ColorSpace", 0),
        ] {
            props::set_field(fields, k, managed::Value::Int(v));
        }
        props::set_field(fields, "m_IsReadable", managed::Value::Bool(true));
        for key in ["m_FilterMode", "m_WrapU", "m_WrapV", "m_WrapW"] {
            props::set_field(
                fields,
                &format!("m_TextureSettings.{key}"),
                managed::Value::Int(i64::from(key != "m_FilterMode")),
            );
        }
    })?;
    let mut gfx = e.gfx()?;
    let revision = gfx.revision();
    gfx.texture_edits.remove(&id);
    gfx.mip_chains.remove(&id);
    gfx.mip_chains
        .entry(id)
        .or_default()
        .encoded_levels
        .insert(0, raw);
    if gfx
        .offscreen_mips
        .as_ref()
        .is_some_and(|(key, _)| *key == id)
    {
        gfx.offscreen_mips = None;
    }
    gfx.textures.insert(
        id,
        Pixels {
            width: w as u32,
            height: h as u32,
            rgba: preview.into(),
            revision,
        },
    );
    gfx.texture_updated(id);
    Ok(wrapper)
}
