// SPDX-License-Identifier: MPL-2.0
use super::*;

/// SetPixelData copies exactly one level from the caller's array. Unity's
/// source offset and length are in elements, even for packed or BC formats.
struct Upload {
    id: i32,
    mip: i32,
    size: [u32; 2],
    format: i32,
    /// The bytes of the source the level takes.
    range: std::ops::Range<usize>,
}

impl Upload {
    /// (this, data, mip level, element size, element count, first element)
    fn read(e: &Engine, a: &[Value]) -> R<Self> {
        let id = e.world()?.id(&a[0])?;
        require_readable(e, id)?;
        let mip = a[2].as_i32()?;
        let (w, h) = mips::size(e, id, mip)?;
        let format = props::get_num(e, id, "m_TextureFormat", 4.)? as i32;
        let bytes = crate::unity6::encoded_size(format, w as u32, h as u32).map_err(anyhow_err)?;
        let convert = |v: &Value| usize::try_from(v.as_i32()?).map_err(|_| host("negative pixel data range"));
        let stride = convert(&a[3])?;
        let src_len = convert(&a[4])?.checked_mul(stride).ok_or_else(|| host("pixel array size overflow"))?;
        let start = convert(&a[5])?.checked_mul(stride).ok_or_else(|| host("pixel offset overflow"))?;
        let end = start
            .checked_add(bytes)
            .filter(|&end| end <= src_len && stride != 0)
            .ok_or_else(|| host("SetPixelData source does not contain the complete mip"))?;
        Ok(Self { id, mip, size: [w as u32, h as u32], format, range: start..end })
    }

    fn store(self, e: &Engine, raw: Vec<u8>) -> R<Option<Value>> {
        let [w, h] = self.size;
        let surface = crate::unity6::decode_texture_level(w, h, self.format, raw.clone()).map_err(anyhow_err)?;
        let pixels = Pixels { width: surface.width, height: surface.height, rgba: surface.rgba.into(), revision: 0 };
        let mut gfx = e.gfx()?;
        let chain = gfx.mip_chains.entry(self.id).or_default();
        chain.encoded_levels.insert(self.mip as u32, raw);
        if self.mip == 0 {
            gfx.texture_edits.insert(self.id, pixels);
        } else {
            chain.pending.insert(self.mip as u32, pixels);
        }
        Ok(boolean(true))
    }
}

pub(super) fn set(e: &Engine, vm: &mut Runtime, a: &[Value], pointer: bool) -> R<Option<Value>> {
    let upload = Upload::read(e, a)?;
    let raw = if pointer {
        let address = (a[1].as_native_int()? as usize)
            .checked_add(upload.range.start)
            .ok_or_else(|| host("pixel source address overflow"))?;
        vm.read_native(address, upload.range.len())?
    } else {
        let crysirror_dotnet::clr::value::ObjectData::Array { elements, .. } = vm.heap.get(a[1].as_object()?)? else {
            return Err(host("SetPixelData requires an array"));
        };
        elements
            .packed()
            .and_then(|p| p.bytes().get(upload.range.clone()))
            .ok_or_else(|| host("SetPixelData requires a packed array containing the complete mip"))?
            .to_vec()
    };
    upload.store(e, raw)
}

/// The source is the bytes of a span.
pub(super) fn set_image(e: &Engine, a: &[Value], image: Vec<u8>) -> R<Option<Value>> {
    let upload = Upload::read(e, a)?;
    let raw = image.get(upload.range.clone()).ok_or_else(|| host("SetPixelData span is shorter than its element count"))?.to_vec();
    upload.store(e, raw)
}

enum Sample {
    Texel([i32; 2]),
    Bilinear([f32; 2]),
}

fn sample(
    e: &Engine,
    vm: &mut Runtime,
    this: &Value,
    mip: i32,
    point: Sample,
    out: &Value,
) -> R<Option<Value>> {
    use crysirror_image::mip_sampler::{Wrap, bilinear_at, wrapped_index};
    let id = e.world()?.id(this)?;
    let p = mips::cpu(e, id, mip)?;
    if p.width == 0 || p.height == 0 {
        return Err(host("cannot sample empty texture"));
    }
    let wrap = props::with_fields(e, id, |f, _| {
        let settings = f.fields("m_TextureSettings");
        ["m_WrapU", "m_WrapV"].map(|k| {
            match settings
                .and_then(|s| s.int(k).or_else(|| s.int("m_WrapMode")))
                .unwrap_or(0)
            {
                1 => Wrap::Clamp,
                2 => Wrap::Mirror,
                3 => Wrap::MirrorOnce,
                _ => Wrap::Repeat,
            }
        })
    })?;
    let channels = float_plane::components(props::get_num(e,id,"m_TextureFormat",4.)? as i32);
    let gfx = e.gfx()?;
    let exact = channels.and_then(|n| {
        let raw = gfx.mip_chains.get(&id)?.encoded_levels.get(&(mip as u32))?;
        (raw.len() == p.width as usize * p.height as usize * n * 4).then_some((raw,n))
    });
    let texel = |x, y| {
        let col = wrapped_index(x, p.width, wrap[0]);
        let y = wrapped_index(y, p.height, wrap[1]);
        if let Some((raw,n)) = exact {
            return float_plane::texel(raw, n, y * p.width as usize + col);
        }
        let row = p.height as usize - 1 - y;
        let index = (row * p.width as usize + col) * 4;
        std::array::from_fn(|c| f32::from(p.rgba[index + c]) / 255.)
    };
    let color = match point {
        Sample::Bilinear([u, v]) => bilinear_at(u * p.width as f32, v * p.height as f32, texel),
        Sample::Texel([x, y]) => texel(x, y),
    };
    drop(gfx);
    e.layouts.put_color(vm, out, color)?;
    Ok(None)
}

/// The image-index ABI inserts the image number before the mip index.
pub(in crate::native::bind) fn sample_image(e: &Engine, vm: &mut Runtime, a: &[Value], filtered: bool) -> R<Option<Value>> {
    let point = if filtered {
        Sample::Bilinear([f32_arg(&a[3])?, f32_arg(&a[4])?])
    } else {
        Sample::Texel([a[3].as_i32()?, a[4].as_i32()?])
    };
    sample(e, vm, &a[0], a[2].as_i32()?, point, &a[5])
}

pub(super) fn install_sampling(vm: &mut Runtime, e: &Shared) {
    let owner = "UnityEngine.Texture2D";
    for (get, bilinear, injected) in [
        (
            "GetPixelImpl_Injected",
            "GetPixelBilinearImpl_Injected",
            true,
        ),
        (
            "INTERNAL_CALL_GetPixel",
            "INTERNAL_CALL_GetPixelBilinear",
            false,
        ),
    ] {
        // Older static calls supply (texture,x,y,out); newer instance calls
        // additionally supply the requested mip after the receiver.
        for (name, filtered) in [(get, false), (bilinear, true)] {
            on(vm, e, owner, &[name], 4, !injected, move |e, vm, a| {
                let (mip, i) = if injected {
                    (a[1].as_i32()?, 2)
                } else {
                    (0, 1)
                };
                let point = if filtered {
                    Sample::Bilinear([f32_arg(&a[i])?, f32_arg(&a[i + 1])?])
                } else {
                    Sample::Texel([a[i].as_i32()?, a[i + 1].as_i32()?])
                };
                sample(e, vm, &a[0], mip, point, &a[i + 2])
            });
        }
    }
}
