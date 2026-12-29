// SPDX-License-Identifier: MPL-2.0
//! `Texture`, `Offscreen`, `ShaderProgram`, `VertexBuffer` and
//! `VertexBinder` (krkrz `common/visual/gpu/GpuTextureIntf.cpp`,
//! `GpuShaderProgramIntf.cpp`, `GpuVertexIntf.cpp`).
use super::*;
use crysirror_core::service::{ProgramSource, SamplerDesc, Wrap};
use std::sync::{Mutex, OnceLock};

pub(super) const GL_NEAREST: i64 = 0x2600;
pub(super) const GL_LINEAR: i64 = 0x2601;
pub(super) const GL_REPEAT: i64 = 0x2901;
pub(super) const GL_CLAMP_TO_EDGE: i64 = 0x812F;
pub(super) const GL_MIRRORED_REPEAT: i64 = 0x8370;
const TCF_ALPHA: i64 = 1;
const TCF_ALPHA_CHANNEL: i64 = 2;

/// A Texture or an Offscreen (`iTVPGpuDrawable`).
pub(super) struct Tex {
    pub id: Id,
    pub offscreen: bool,
    /// Drawing size (`setDrawSize`).
    pub draw: [u32; 2],
    /// Surface size.
    pub mem: [u32; 2],
    pub gray: bool,
    pub stretch: i64,
    pub wrap: [i64; 2],
    pub scale9: [i32; 4],
    pub margin9: [i32; 4],
}
impl Tex {
    /// A Texture surface without a TJS object of its own.
    pub fn temporary(id: Id, size: [u32; 2]) -> Self {
        new_tex(id, size, size, false, false)
    }
    pub fn sampler(&self) -> SamplerDesc {
        if self.offscreen {
            return SamplerDesc::default();
        }
        let wrap = |v| match v {
            GL_REPEAT => Wrap::Repeat,
            GL_MIRRORED_REPEAT => Wrap::Mirror,
            _ => Wrap::Clamp,
        };
        SamplerDesc { linear: self.stretch != GL_NEAREST, wrap: [wrap(self.wrap[0]), wrap(self.wrap[1])] }
    }
}
/// `TVPGetGpuDrawable`: a Texture or Offscreen object, else `None`.
pub(super) fn drawable(rt: &Rt, v: &V) -> Option<H> {
    obj_of(rt, v).filter(|h| rt.host().gpu.textures.contains_key(&h.0))
}
pub(super) fn tex(rt: &Rt, h: H) -> Result<&Tex> {
    rt.host().gpu.textures.get(&h.0).ok_or_else(|| err("Texture or Offscreen instance required"))
}
fn texture_only(rt: &Rt, v: &V) -> Option<H> {
    drawable(rt, v).filter(|h| !rt.host().gpu.textures[&h.0].offscreen)
}

/// Straight RGBA of a Bitmap (or Layer) image.
fn bitmap_pixels(rt: &mut Rt, h: H, what: &str) -> Result<([u32; 2], Arc<[u8]>)> {
    crate::province_ex::pixels(rt, h, what)
}
fn is_bitmap(rt: &Rt, h: H) -> bool {
    rt.object_class_infos(h).iter().any(|c| c == "Bitmap") && rt.host().layer(h).is_ok()
}
/// Loads a storage image through a detached Bitmap; the call is retried
/// while the image is prepared.
fn load_file(rt: &mut Rt, name: &str) -> Result<([u32; 2], Arc<[u8]>)> {
    let key = format!("__gpu_texture_load:{name}");
    let bmp = match rt.global_member(&key).object_handle().filter(|h| rt.object_valid(*h)) {
        Some(h) => h,
        None => {
            let b = rt.construct(rt.global_member("Bitmap"), vec![])?;
            let h = b.object_handle().ok_or_else(|| err("Texture: Bitmap unavailable"))?;
            rt.set_global_member(&key, V::Object(h));
            h
        }
    };
    // The detached bitmap starts as a blank 32x32 image. A nested script
    // expression can suspend before load() replaces it. Propagate pending
    // metadata to the constructor, then retry only the pending phase.
    let pixels = (|| {
        if !rt.object_member(bmp, "__textureLoaded").is_truthy() {
            crate::natives::layer_load_images(rt, Some(bmp), vec![V::String(name.into())])?;
            rt.set_object_member(bmp, "__textureLoaded", V::Integer(1));
        }
        bitmap_pixels(rt, bmp, "Texture")
    })();
    if pixels.as_ref().is_err_and(|e| e.kind == crysirror_tjs2::TjsErrorKind::ResourcePending) {
        return pixels;
    }
    rt.set_global_member(&key, V::Void);
    rt.execute_anonymous_expression("Texture.load", "invalidate this", Some(bmp)).ok();
    pixels
}
fn gray_of(px: &[u8]) -> u8 {
    // DoGrayScale coefficients (R*19 + G*183 + B*54) >> 8.
    ((u32::from(px[0]) * 19 + u32::from(px[1]) * 183 + u32::from(px[2]) * 54) >> 8) as u8
}
/// Alpha textures sample as (0, 0, 0, a).
fn to_alpha(px: &[u8], from_alpha: bool) -> Vec<u8> {
    px.chunks_exact(4).flat_map(|p| [0, 0, 0, if from_alpha { p[3] } else { gray_of(p) }]).collect()
}
fn surface(size: [u32; 2], rgba: Vec<u8>) -> SurfaceLevel {
    SurfaceLevel { width: size[0], height: size[1], rgba }
}
/// `Read9PatchInfo` over straight RGBA.
fn read_9patch(size: [u32; 2], px: &[u8]) -> ([i32; 4], [i32; 4]) {
    let (w, h) = (size[0] as i32, size[1] as i32);
    let a = |x: i32, y: i32| px[((y * w + x) * 4 + 3) as usize];
    let (mut s, mut m) = ([-1i32; 4], [-1i32; 4]);
    for x in 1..w - 1 {
        if s[0] == -1 && a(x, 0) == 255 {
            s[0] = x;
        } else if s[0] != -1 && s[2] == -1 && a(x, 0) == 0 {
            s[2] = x;
        }
        if m[0] == -1 && a(x, h - 1) == 255 {
            m[0] = x - 1;
        } else if m[0] != -1 && m[2] == -1 && a(x, h - 1) == 0 {
            m[2] = w - x - 1;
        }
        if s[2] != -1 && m[2] != -1 {
            break;
        }
    }
    if s[0] != -1 && s[2] == -1 {
        s[2] = w - 1;
    }
    if m[0] != -1 && m[2] == -1 {
        m[2] = 0;
    }
    for y in 1..h - 1 {
        if s[1] == -1 && a(0, y) == 255 {
            s[1] = y;
        } else if s[1] != -1 && s[3] == -1 && a(0, y) == 0 {
            s[3] = y;
        }
        if m[1] == -1 && a(w - 1, y) == 255 {
            m[1] = y - 1;
        } else if m[1] != -1 && m[3] == -1 && a(w - 1, y) == 0 {
            m[3] = h - y - 1;
        }
        if s[3] != -1 && m[3] != -1 {
            break;
        }
    }
    if s[1] != -1 && s[3] == -1 {
        s[3] = h - 1;
    }
    if m[1] != -1 && m[3] == -1 {
        m[3] = 0;
    }
    (s, m)
}
fn crop(size: [u32; 2], px: &[u8], r: [u32; 4]) -> Vec<u8> {
    let mut out = Vec::with_capacity(r[2] as usize * r[3] as usize * 4);
    for y in r[1]..r[1] + r[3] {
        let o = ((y * size[0] + r[0]) * 4) as usize;
        out.extend_from_slice(&px[o..o + r[2] as usize * 4]);
    }
    out
}

fn new_tex(id: Id, draw: [u32; 2], mem: [u32; 2], gray: bool, offscreen: bool) -> Tex {
    Tex {
        id,
        offscreen,
        draw,
        mem,
        gray,
        stretch: GL_LINEAR,
        wrap: [GL_CLAMP_TO_EDGE; 2],
        scale9: [-1; 4],
        margin9: [-1; 4],
    }
}
fn store(rt: &mut Rt, h: H, t: Tex) {
    if let Some(old) = st(rt).textures.insert(h.0, t) {
        st(rt).free(old.id);
    }
}

/// `tTJSNI_GpuTexture::Construct` from Bitmap pixels.
fn from_pixels(rt: &mut Rt, h: H, size: [u32; 2], px: &[u8], a: &[V]) -> Result<()> {
    let fmt = given(a, 1).map(V::to_integer).transpose()?.unwrap_or(0);
    let from_alpha = fmt == TCF_ALPHA_CHANNEL;
    let gray = from_alpha || fmt == TCF_ALPHA;
    let nine = given(a, 2).map(V::to_integer).transpose()?.unwrap_or(0) != 0;
    let pow2 = given(a, 3).map(V::to_integer).transpose()?.unwrap_or(0) != 0;
    let (mut size, mut px) = (size, px.to_vec());
    let (mut scale9, mut margin9) = ([-1; 4], [-1; 4]);
    let mut margin_rect = None;
    if nine {
        let (s, m) = read_9patch(size, &px);
        scale9 = s.map(|v| v - 1);
        margin9 = m.map(|v| v - 1);
        if margin9[1] >= 0 {
            margin9[3] = margin9[3].max(0);
            margin9[2] = margin9[2].max(0);
        }
        if size[0] > 2 && size[1] > 2 {
            px = crop(size, &px, [1, 1, size[0] - 2, size[1] - 2]);
            size = [size[0] - 2, size[1] - 2];
        }
        if margin9.iter().all(|v| *v >= 0) {
            margin_rect = Some(crate::native_rect::from_bounds(rt, margin9)?);
        }
    }
    let draw = size;
    if pow2 && !from_alpha && !(size[0].is_power_of_two() && size[1].is_power_of_two()) {
        // SetSizeWithFill(pow2, pow2, 0): the image stays at the top-left.
        let big = [size[0].next_power_of_two(), size[1].next_power_of_two()];
        let mut out = vec![0; crysirror_image::rgba_len(big[0], big[1]).map_err(err)?];
        for y in 0..size[1] as usize {
            let (s, d) = (y * size[0] as usize * 4, y * big[0] as usize * 4);
            out[d..d + size[0] as usize * 4].copy_from_slice(&px[s..s + size[0] as usize * 4]);
        }
        (size, px) = (big, out);
    }
    if gray {
        px = to_alpha(&px, from_alpha);
    }
    let id = create(rt, vec![surface(size, px)])?;
    let mut t = new_tex(id, draw, size, gray, false);
    t.scale9 = scale9;
    t.margin9 = margin9;
    store(rt, h, t);
    rt.set_object_member(h, "__margin9Patch", margin_rect.unwrap_or(V::Void));
    Ok(())
}

fn texture_ctor(rt: &mut Rt, t: Option<H>, a: Vec<V>) -> Result<V> {
    let h = this_of(rt, t, "Texture")?;
    let first = arg(&a, 0)?.clone();
    if let V::String(name) = &first {
        let (size, px) = load_file(rt, name)?;
        from_pixels(rt, h, size, &px, &a)?;
        return Ok(V::Void);
    }
    if let Some(o) = obj_of(rt, &first) {
        if let Some(src) = texture_only(rt, &first) {
            copy_texture(rt, h, src)?;
            return Ok(V::Void);
        }
        if is_bitmap(rt, o) {
            let (size, px) = bitmap_pixels(rt, o, "Texture")?;
            from_pixels(rt, h, size, &px, &a)?;
            return Ok(V::Void);
        }
        if rt.array_elements(o).is_some()
            && let Some(V::String(name)) = a.get(1)
        {
            let sizes = rt.array_elements(o).unwrap().to_vec();
            let (size, px) = load_file(rt, name)?;
            load_mipmap(rt, h, size, &px, &sizes, &a)?;
            return Ok(V::Void);
        }
        return Err(err("Texture: Bitmap instance required"));
    }
    if let (V::Integer(w), Some(V::Integer(hh))) = (&first, a.get(1)) {
        let fmt = given(&a, 2).map(V::to_integer).transpose()?.unwrap_or(0);
        let (w, hh) = (u32::try_from(*w).map_err(err)?, u32::try_from(*hh).map_err(err)?);
        if w == 0 || hh == 0 {
            return Err(err("Texture: invalid size"));
        }
        let id = create(rt, vec![blank(w, hh)?])?;
        store(rt, h, new_tex(id, [w, hh], [w, hh], fmt == TCF_ALPHA || fmt == TCF_ALPHA_CHANNEL, false));
        return Ok(V::Void);
    }
    Err(err("Texture: invalid parameter"))
}
/// `LoadMipmap`: level 0 is the image and each listed `[w, h]` a level
/// shrunk from it with the StretchBlt type (default stFastAreaAvg). The
/// GPU upload repacks irregular levels. CPU sampling uses authored sizes.
fn load_mipmap(rt: &mut Rt, h: H, size: [u32; 2], px: &[u8], list: &[V], a: &[V]) -> Result<()> {
    use crysirror_image::{ImageSurface, effects::ImageEffect};
    let count = list.len() / 2;
    if count < 1 || count > 32 {
        return Err(err("Texture: invalid mipmap size list"));
    }
    let kind = given(a, 2).map(V::to_integer).transpose()?.unwrap_or(15) & 0xffff;
    let typeopt = match given(a, 3) {
        Some(v) => v.to_real()?,
        None if kind == 3 || kind == 5 => -1.,
        None => 0.,
    };
    let source = ImageSurface { width: size[0], height: size[1], rgba: px.to_vec() };
    let mut levels = vec![surface(size, px.to_vec())];
    let mut prev = size.map(|v| v as i64);
    let mut bytes=px.len();
    for i in 0..count {
        let (w, hh) = (list[i * 2].to_integer()?, list[i * 2 + 1].to_integer()?);
        if w <= 0 || hh <= 0 || w > prev[0] || hh > prev[1] {
            return Err(err("Texture: invalid mipmap size list"));
        }
        let (w, hh) = (w as u32, hh as u32);
        bytes=bytes.saturating_add(crysirror_image::rgba_len(w,hh).map_err(err)?);
        if bytes>SURFACE_BUDGET {return Err(err("Texture: mipmap budget exceeded"))}
        let filter = match kind {
            0 => Some("nearest"),
            1 | 2 | 4 => Some("bilinear"),
            3 | 5 if typeopt == -1. => Some("bicubic"),
            6 | 7 => Some("lanczos2"),
            14 | 15 => None,
            _ => return Err(crate::natives::unsupported(&format!("Texture mipmap stretch type {kind}"), "the shared resampling filters")),
        };
        let level = match filter {
            Some(f) => source
                .apply_effect(&ImageEffect::ResizeRegion {
                    source: [0., 0., f64::from(size[0]), f64::from(size[1])],
                    width: w,
                    height: hh,
                    bilinear: false,
                    filter: Some(f.into()),
                })
                .map_err(err)?,
            None => crysirror_image::area_resample::reduce(&source, w, hh).map_err(err)?,
        };
        levels.push(surface([level.width, level.height], level.rgba));
        prev = [i64::from(w), i64::from(hh)];
    }
    let id = create(rt, levels)?;
    store(rt, h, new_tex(id, size, size, false, false));
    rt.set_object_member(h, "__margin9Patch", V::Void);
    Ok(())
}
fn copy_texture(rt: &mut Rt, h: H, src: H) -> Result<()> {
    if src == h {
        return Ok(());
    }
    let s = tex(rt, src)?;
    let (sid, mem, gray) = (s.id, s.mem, s.gray);
    let id = create(rt, vec![blank(mem[0], mem[1])?])?;
    push(rt, Op::Copy { src: sid, from: [0, 0], dst: id, to: [0, 0], size: mem })?;
    store(rt, h, new_tex(id, mem, mem, gray, false));
    rt.set_object_member(h, "__margin9Patch", V::Void);
    Ok(())
}
/// `CopyBitmap` (Texture) or `CopyFromBitmap` (Offscreen), clipped to both.
fn copy_rect(rt: &mut Rt, t: Option<H>, a: Vec<V>) -> Result<V> {
    let h = this_of(rt, t, "copyRect")?;
    let (bmp, mut left, mut top, src) = if a.len() == 1 {
        let b = obj_of(rt, &a[0]).filter(|o| is_bitmap(rt, *o)).ok_or_else(|| err("copyRect: Bitmap required"))?;
        let l = rt.host().layer(b)?;
        (b, 0i64, 0i64, [0, 0, l.image_width, l.image_height])
    } else {
        if a.len() < 4 {
            return Err(TjsError::bad_param_count());
        }
        let b = obj_of(rt, &a[2]).filter(|o| is_bitmap(rt, *o)).ok_or_else(|| err("copyRect: Bitmap required"))?;
        let r = match obj_of(rt, &a[3]).map(|o| crate::native_rect::edges_of(rt, o)) {
            Some(Ok(e)) => e.map(i64::from),
            _ => {
                if a.len() < 7 {
                    return Err(err("copyRect: invalid parameter"));
                }
                let (l, tp) = (int(&a, 3)?, int(&a, 4)?);
                [l, tp, l + int(&a, 5)?, tp + int(&a, 6)?]
            }
        };
        (b, int(&a, 0)?, int(&a, 1)?, r)
    };
    let tx = tex(rt, h)?;
    let (id, mem, gray, offscreen) = (tx.id, tx.mem, tx.gray, tx.offscreen);
    let (size, px) = bitmap_pixels(rt, bmp, "copyRect")?;
    let [mut cl, mut ct, mut cr, mut cb] = src;
    cr = cr.min(i64::from(size[0]));
    cb = cb.min(i64::from(size[1]));
    if cl < 0 {
        if !offscreen {
            left -= cl;
        }
        cl = 0;
    }
    if ct < 0 {
        if !offscreen {
            top -= ct;
        }
        ct = 0;
    }
    if left < 0 {
        cl -= left;
        left = 0;
    }
    if top < 0 {
        ct -= top;
        top = 0;
    }
    if i64::from(mem[0]) < left + (cr - cl) {
        cr = cl + i64::from(mem[0]) - left;
    }
    if i64::from(mem[1]) < top + (cb - ct) {
        cb = ct + i64::from(mem[1]) - top;
    }
    let (w, hh) = (cr - cl, cb - ct);
    if w <= 0 || hh <= 0 || cl < 0 || ct < 0 {
        return Ok(V::Void);
    }
    let mut rgba = crop(size, &px, [cl as u32, ct as u32, w as u32, hh as u32]);
    if gray {
        rgba = to_alpha(&rgba, true);
    }
    push(rt, Op::Upload { id, at: [left as u32, top as u32], size: [w as u32, hh as u32], rgba })?;
    Ok(V::Void)
}

fn install_texture(rt: &mut Rt) {
    let c = class(rt, "Texture", texture_ctor);
    method(rt, c, "copyRect", copy_rect);
    method(rt, c, "copyTexture", |rt, t, a| {
        let h = this_of(rt, t, "Texture.copyTexture")?;
        if let Some(v) = a.first() {
            let src = texture_only(rt, v).ok_or_else(|| err("Texture instance required"))?;
            copy_texture(rt, h, src)?;
        }
        Ok(V::Void)
    });
    method(rt, c, "setDrawSize", |rt, t, a| {
        let h = this_of(rt, t, "Texture.setDrawSize")?;
        let (w, hh) = (int(&a, 0)? as u32, int(&a, 1)? as u32);
        let tx = st(rt).textures.get_mut(&h.0).ok_or_else(|| err("Texture instance required"))?;
        tx.draw = [w, hh];
        Ok(V::Void)
    });
    read_only(rt, c, "width", |rt, h| Ok(V::Integer(tex(rt, h)?.draw[0].into())));
    read_only(rt, c, "height", |rt, h| Ok(V::Integer(tex(rt, h)?.draw[1].into())));
    read_only(rt, c, "memoryWidth", |rt, h| Ok(V::Integer(tex(rt, h)?.mem[0].into())));
    read_only(rt, c, "memoryHeight", |rt, h| Ok(V::Integer(tex(rt, h)?.mem[1].into())));
    read_only(rt, c, "isGray", |rt, h| Ok(V::Integer(tex(rt, h)?.gray.into())));
    read_only(rt, c, "isPowerOfTwo", |rt, h| {
        let m = tex(rt, h)?.mem;
        Ok(V::Integer((m[0].is_power_of_two() && m[1].is_power_of_two()).into()))
    });
    read_only(rt, c, "nativeHandle", native_handle);
    read_only(rt, c, "margin9Patch", |rt, h| {
        tex(rt, h)?;
        Ok(rt.object_member(h, "__margin9Patch"))
    });
    for (name, k) in [("stretchType", 0usize), ("wrapModeHorizontal", 1), ("wrapModeVertical", 2)] {
        rt.register_object_native_property(
            c,
            name,
            move |rt, t| {
                let x = tex(rt, this_of(rt, t, name)?)?;
                Ok(V::Integer([x.stretch, x.wrap[0], x.wrap[1]][k]))
            },
            move |rt, t, v| {
                let h = this_of(rt, t, name)?;
                let n = v.to_integer()?;
                let x = st(rt).textures.get_mut(&h.0).ok_or_else(|| err("Texture instance required"))?;
                match k {
                    0 => x.stretch = n,
                    1 => x.wrap[0] = n,
                    _ => x.wrap[1] = n,
                }
                Ok(())
            },
        );
    }
    for (name, v) in [
        ("stNearest", GL_NEAREST),
        ("stLinear", GL_LINEAR),
        ("wmRepeat", GL_REPEAT),
        ("wmClampToEdge", GL_CLAMP_TO_EDGE),
        ("wmMirror", GL_MIRRORED_REPEAT),
    ] {
        constant(rt, c, name, v);
    }
}
/// Backend handles are host pointers in the original; CrySirror objects
/// expose none.
fn native_handle(_: &mut Rt, _: H) -> Result<V> {
    Err(crate::natives::unsupported("nativeHandle", "device object pointers"))
}

fn install_offscreen(rt: &mut Rt) {
    let c = class(rt, "Offscreen", |rt, t, a| {
        let h = this_of(rt, t, "Offscreen")?;
        if a.len() < 2 {
            return Err(TjsError::bad_param_count());
        }
        let (w, hh) = (int(&a, 0)?, int(&a, 1)?);
        let (w, hh) = (u32::try_from(w).unwrap_or(0), u32::try_from(hh).unwrap_or(0));
        if w == 0 || hh == 0 {
            return Err(err("Offscreen: invalid size"));
        }
        let id = create(rt, vec![blank(w, hh)?])?;
        store(rt, h, new_tex(id, [w, hh], [w, hh], false, true));
        Ok(V::Void)
    });
    method(rt, c, "copyRect", copy_rect);
    method(rt, c, "exchangeTexture", |rt, t, a| {
        let h = this_of(rt, t, "Offscreen.exchangeTexture")?;
        let other = texture_only(rt, arg(&a, 0)?).ok_or_else(|| err("Texture instance required"))?;
        let (o, x) = (tex(rt, h)?, tex(rt, other)?);
        let (oid, omem, xid, xmem, xgray) = (o.id, o.mem, x.id, x.mem, x.gray);
        // GPU textures made from Bitmaps are never render targets, so the
        // contents are copied (the original's fallback).
        if xgray {
            return Err(err("cannot exchange texture"));
        }
        let size = [omem[0].min(xmem[0]), omem[1].min(xmem[1])];
        push(rt, Op::Copy { src: oid, from: [0, 0], dst: xid, to: [0, 0], size })?;
        Ok(V::Void)
    });
    read_only(rt, c, "width", |rt, h| Ok(V::Integer(tex(rt, h)?.mem[0].into())));
    read_only(rt, c, "height", |rt, h| Ok(V::Integer(tex(rt, h)?.mem[1].into())));
    read_only(rt, c, "nativeHandle", native_handle);
}

// ------------------------------------------------------------ ShaderProgram

#[derive(Clone)]
pub(super) struct Uniform {
    pub name: String,
    /// Components per element (`UniformComponentCount`).
    pub comps: usize,
    pub count: usize,
    /// Matrix columns, 0 for scalars and vectors.
    pub columns: usize,
    /// Integer or boolean storage.
    pub int: bool,
}
#[derive(Clone)]
pub(super) struct Reflect {
    pub uniforms: Vec<Uniform>,
    pub samplers: Vec<String>,
    /// Attribute names with integer storage flags.
    pub attributes: Vec<(String, bool)>,
}
pub(super) struct Shader {
    pub source: Arc<ProgramSource>,
    pub reflect: Arc<Reflect>,
    /// Each uniform's element words (the std140 shadow block of
    /// `ShaderProgram`, packed).
    pub values: BTreeMap<String, Vec<u32>>,
}
impl Shader {
    fn slot(&mut self, name: &str) -> Option<&mut Vec<u32>> {
        let u = self.reflect.uniforms.iter().find(|u| u.name == name)?;
        let n = u.comps * u.count;
        Some(self.values.entry(name.into()).or_insert_with(|| vec![0; n]))
    }
    /// `SetUniformFloats`: only names the program declares are written; the
    /// words are float bits whatever the declared type, like the original.
    pub fn set(&mut self, name: &str, v: &[f32]) -> bool {
        let Some(slot) = self.slot(name) else { return false };
        let n = v.len().min(slot.len());
        for (d, s) in slot[..n].iter_mut().zip(v) {
            *d = s.to_bits();
        }
        true
    }
    pub fn has_attribute(&self, name: &str) -> bool {
        self.reflect.attributes.iter().any(|a| a.0 == name)
    }
    pub fn uniform_words(&self) -> Vec<(String, Vec<u32>)> {
        self.values.iter().map(|(k, v)| (k.clone(), v.clone())).collect()
    }
}
/// `ShaderProgram::FromSource`: the program reflection, cached by source.
fn reflect(vs: &str, fs: &str) -> Result<Arc<Reflect>> {
    static CACHE: OnceLock<Mutex<BTreeMap<(String, String), Arc<Reflect>>>> = OnceLock::new();
    let cache = CACHE.get_or_init(Default::default);
    let key = (vs.to_owned(), fs.to_owned());
    if let Some(r) = cache.lock().ok().and_then(|c| c.get(&key).cloned()) {
        return Ok(r);
    }
    let p = crysirror_shaders::glsl_program::translate_top_left(vs, fs).map_err(|e| err(format!("ShaderProgram: {e:#}")))?;
    let int = |s: &crysirror_shaders::glsl_filter::Scalar| matches!(s, crysirror_shaders::glsl_filter::Scalar::Int);
    let r = Arc::new(Reflect {
        uniforms: p
            .uniforms
            .iter()
            .map(|u| Uniform {
                name: u.name.clone(),
                comps: u.components as usize,
                count: u.count.max(1) as usize,
                columns: u.columns as usize,
                int: int(&u.ty),
            })
            .collect(),
        samplers: p.textures.iter().map(|t| t.name.clone()).collect(),
        attributes: p.attributes.iter().zip(&p.attribute_types).map(|(a, t)| (a.0.clone(), int(&t.0))).collect(),
    });
    if let Ok(mut c) = cache.lock()
        && c.len() < 256
    {
        c.insert(key, r.clone());
    }
    Ok(r)
}
fn source(rt: &Rt, v: &V, file: bool) -> Result<String> {
    let s = v.to_tjs_string()?;
    if !file {
        return Ok(s);
    }
    let storage = rt.host().storage()?;
    let path = storage.resolve(&s).ok_or_else(|| err(format!("cannot open:{s}")))?;
    let bytes = storage.read_limited(&path, 1 << 20).map_err(err)?;
    String::from_utf8(bytes).map_err(|_| err(format!("ShaderProgram: {s} is not UTF-8")))
}
/// `WriteUniform` / `WriteElement`: a scalar, or an array holding at least
/// one element; integer types take integers, matrices columns in order.
fn write_uniform(rt: &Rt, u: &Uniform, v: &V, slot: &mut [u32]) -> Result<()> {
    let values: Vec<V> = if u.comps == 1 && u.count == 1 && obj_of(rt, v).is_none() {
        vec![v.clone()]
    } else {
        let list = obj_of(rt, v).and_then(|o| rt.array_elements(o)).ok_or_else(|| err("specify an array"))?;
        if list.len() < u.comps {
            return Err(err("insufficient number of array elements"));
        }
        list.to_vec()
    };
    let n = (values.len() / u.comps).min(u.count) * u.comps;
    for (d, x) in slot[..n].iter_mut().zip(&values) {
        *d = if u.int && u.columns == 0 { x.to_integer()? as i32 as u32 } else { (x.to_real()? as f32).to_bits() };
    }
    Ok(())
}
pub(super) fn param_key(name: &str) -> String {
    format!("__shader_param_{name}")
}
fn shader_ctor(rt: &mut Rt, t: Option<H>, a: Vec<V>) -> Result<V> {
    let h = this_of(rt, t, "ShaderProgram")?;
    if a.len() < 2 {
        return Err(TjsError::bad_param_count());
    }
    let vs_file = given(&a, 2).map(V::to_integer).transpose()?.unwrap_or(1) != 0;
    let fs_file = given(&a, 3).map(V::to_integer).transpose()?.unwrap_or(1) != 0;
    let vs = source(rt, &a[0], vs_file)?;
    let fs = source(rt, &a[1], fs_file)?;
    let reflect = reflect(&vs, &fs)?;
    let source = Arc::new(ProgramSource { vertex: vs, fragment: fs });
    st(rt).shaders.insert(h.0, Shader { source, reflect: reflect.clone(), values: BTreeMap::new() });
    // Property writes reach the program (tTJSGpuShaderProgramObject) and
    // stay readable as properties.
    let mut names: Vec<String> = reflect.uniforms.iter().map(|u| u.name.clone()).collect();
    names.extend(reflect.samplers.iter().cloned());
    names.extend(reflect.attributes.iter().map(|a| a.0.clone()));
    names.sort();
    names.dedup();
    for name in names {
        let key = param_key(&name);
        let k2 = key.clone();
        let n2 = name.clone();
        rt.register_object_native_property(
            h,
            &name,
            move |rt, t| {
                let h = this_of(rt, t, "ShaderProgram")?;
                Ok(rt.object_member(h, &key))
            },
            move |rt, t, v| {
                let h = this_of(rt, t, "ShaderProgram")?;
                set_param(rt, h, &n2, &v)?;
                rt.set_object_member(h, &k2, v);
                Ok(())
            },
        );
    }
    Ok(V::Void)
}
pub(super) fn set_param(rt: &mut Rt, h: H, name: &str, v: &V) -> Result<()> {
    let Some(sh) = rt.host().gpu.shaders.get(&h.0) else { return Ok(()) };
    let Some(u) = sh.reflect.uniforms.iter().find(|u| u.name == name).cloned() else { return Ok(()) };
    let mut slot = sh.values.get(name).cloned().unwrap_or_else(|| vec![0; u.comps * u.count]);
    write_uniform(rt, &u, v, &mut slot)?;
    st(rt).shaders.get_mut(&h.0).unwrap().values.insert(name.into(), slot);
    Ok(())
}
pub(super) fn shader_of(rt: &Rt, v: &V) -> Option<H> {
    obj_of(rt, v).filter(|h| rt.host().gpu.shaders.contains_key(&h.0))
}

// ------------------------------------------------------- VertexBuffer/Binder

pub(super) const GL_BYTE: i64 = 0x1400;
pub(super) const GL_UNSIGNED_BYTE: i64 = 0x1401;
pub(super) const GL_SHORT: i64 = 0x1402;
pub(super) const GL_UNSIGNED_SHORT: i64 = 0x1403;
pub(super) const GL_INT: i64 = 0x1404;
pub(super) const GL_UNSIGNED_INT: i64 = 0x1405;
pub(super) const GL_FLOAT: i64 = 0x1406;
pub(super) const GL_FIXED: i64 = 0x140C;
const GL_STREAM_DRAW: i64 = 0x88E0;
const GL_STATIC_DRAW: i64 = 0x88E4;
const GL_DYNAMIC_DRAW: i64 = 0x88E8;

pub(super) struct VBuf {
    pub data_type: i64,
    pub update_type: i64,
    pub index: bool,
    /// Elements in the stored format (`StoredElementSize`).
    pub shadow: Vec<u8>,
    // Writes from native adapters publish on unlock. Draws read the last
    // published shadow. Dropping the buffer also drops any outstanding lease.
    mapped: Option<(i64, Vec<u8>)>,
}
pub(super) fn stored_size(t: i64, index: bool) -> usize {
    match t {
        GL_BYTE | GL_UNSIGNED_BYTE => if index { 2 } else { 1 },
        GL_SHORT | GL_UNSIGNED_SHORT => 2,
        GL_INT | GL_UNSIGNED_INT | GL_FLOAT | GL_FIXED => 4,
        _ => 0,
    }
}
fn store_element(dst: &mut [u8], t: i64, index: bool, v: &V) -> Result<()> {
    match t {
        GL_BYTE | GL_UNSIGNED_BYTE if index => dst[..2].copy_from_slice(&u16::from(v.to_integer()? as u8).to_le_bytes()),
        GL_BYTE => dst[0] = v.to_integer()? as i8 as u8,
        GL_UNSIGNED_BYTE => dst[0] = v.to_integer()? as u8,
        GL_SHORT => dst[..2].copy_from_slice(&(v.to_integer()? as i16).to_le_bytes()),
        GL_UNSIGNED_SHORT => dst[..2].copy_from_slice(&(v.to_integer()? as u16).to_le_bytes()),
        GL_INT => dst[..4].copy_from_slice(&(v.to_integer()? as i32).to_le_bytes()),
        GL_UNSIGNED_INT => dst[..4].copy_from_slice(&(v.to_integer()? as u32).to_le_bytes()),
        GL_FLOAT => dst[..4].copy_from_slice(&(v.to_real()? as f32).to_le_bytes()),
        GL_FIXED => dst[..4].copy_from_slice(&((v.to_integer()? as i32) as f32 / 65536.).to_le_bytes()),
        _ => return Err(err("unknown data type")),
    }
    Ok(())
}
pub(super) fn vbuf(rt: &Rt, h: H) -> Result<&VBuf> {
    rt.host().gpu.buffers.get(&h.0).ok_or_else(|| err("VertexBuffer instance required"))
}
impl State {
    fn lock_vertex_buffer(&mut self, h: H) -> Result<i64> {
        let buffer = self.buffers.get_mut(&h.0).ok_or_else(|| err("VertexBuffer instance required"))?;
        if let Some((token, _)) = &buffer.mapped { return Ok(*token); }
        self.next_mapping = self.next_mapping.checked_add(1).ok_or_else(|| err("vertex mapping limit"))?;
        let mut bytes = Vec::new();
        bytes.try_reserve_exact(buffer.shadow.len()).map_err(err)?;
        bytes.extend_from_slice(&buffer.shadow);
        buffer.mapped = Some((self.next_mapping, bytes));
        Ok(self.next_mapping)
    }

    /// Native writers resolve a token only inside the owning client. The
    /// borrow cannot survive unlock and the VM never sees a memory address.
    pub(crate) fn mapped_vertex_bytes(&mut self, token: i64) -> Result<&mut [u8]> {
        self.buffers.values_mut().filter_map(|b| b.mapped.as_mut())
            .find(|(id, _)| *id == token)
            .map(|(_, bytes)| bytes.as_mut_slice())
            .ok_or_else(|| err("expired vertex mapping"))
    }

    fn unlock_vertex_buffer(&mut self, h: H) -> Result<()> {
        let buffer = self.buffers.get_mut(&h.0).ok_or_else(|| err("VertexBuffer instance required"))?;
        if let Some((_, bytes)) = buffer.mapped.take() { buffer.shadow = bytes; }
        Ok(())
    }
}
fn install_vertex_buffer(rt: &mut Rt) {
    let c = class(rt, "VertexBuffer", |rt, t, a| {
        let h = this_of(rt, t, "VertexBuffer")?;
        if a.len() < 3 {
            return Err(TjsError::bad_param_count());
        }
        let (data_type, update_type) = (int(&a, 1)?, int(&a, 2)?);
        let index = given(&a, 3).map(V::to_integer).transpose()?.unwrap_or(0) != 0;
        let es = stored_size(data_type, index);
        if es == 0 {
            return Err(err("unknown data type"));
        }
        let shadow = if let Some(o) = obj_of(rt, &a[0]) {
            let list = rt.array_elements(o).ok_or_else(|| err("VertexBuffer: invalid parameter"))?.to_vec();
            if list.is_empty() {
                return Err(err("array is zero"));
            }
            if list.len() > 1 << 22 {
                return Err(err("VertexBuffer: too many elements"));
            }
            let mut s = vec![0u8; list.len() * es];
            for (i, v) in list.iter().enumerate() {
                store_element(&mut s[i * es..], data_type, index, v)?;
            }
            s
        } else {
            let bytes = usize::try_from(int(&a, 0)?).map_err(err)?;
            let gl = match data_type {
                GL_BYTE | GL_UNSIGNED_BYTE => 1,
                GL_SHORT | GL_UNSIGNED_SHORT => 2,
                _ => 4,
            };
            if bytes > 64 << 20 {
                return Err(err("VertexBuffer: too large"));
            }
            vec![0u8; bytes / gl * es]
        };
        st(rt).buffers.insert(h.0, VBuf { data_type, update_type, index, shadow, mapped: None });
        Ok(V::Void)
    });
    method(rt, c, "setVertex", |rt, t, a| {
        let h = this_of(rt, t, "VertexBuffer.setVertex")?;
        let offset = given(&a, 1).map(V::to_integer).transpose()?.unwrap_or(0);
        let b = vbuf(rt, h)?;
        if b.update_type == GL_STATIC_DRAW {
            return Err(err("this vertex buffer is constant"));
        }
        let (t, index, len) = (b.data_type, b.index, b.shadow.len());
        let Some(list) = obj_of(rt, arg(&a, 0)?).and_then(|o| rt.array_elements(o)).map(<[V]>::to_vec) else {
            return Ok(V::Void);
        };
        if list.is_empty() {
            return Ok(V::Void);
        }
        let es = stored_size(t, index);
        let start = usize::try_from(offset).ok().and_then(|n| n.checked_mul(es)).ok_or_else(|| err("range error"))?;
        let end = list.len().checked_mul(es).and_then(|n| n.checked_add(start))
            .filter(|&n| n <= len).ok_or_else(|| err("range error"))?;
        let mut update = vec![0; end - start];
        for (dst, value) in update.chunks_exact_mut(es).zip(&list) {
            store_element(dst, t, index, value)?;
        }
        let gpu = st(rt);
        let b = gpu.buffers.get_mut(&h.0).unwrap();
        b.shadow[start..end].copy_from_slice(&update);
        if let Some((token, _)) = &b.mapped {
            let token = *token;
            gpu.mapped_vertex_bytes(token)?[start..end].copy_from_slice(&update);
        }
        Ok(V::Void)
    });
    method(rt, c, "lock", |rt, t, _| {
        let h = this_of(rt, t, "VertexBuffer.lock")?;
        Ok(V::Integer(st(rt).lock_vertex_buffer(h)?))
    });
    method(rt, c, "unlock", |rt, t, _| {
        let h = this_of(rt, t, "VertexBuffer.unlock")?;
        st(rt).unlock_vertex_buffer(h)?;
        Ok(V::Void)
    });
    read_only(rt, c, "size", |rt, h| Ok(V::Integer(vbuf(rt, h)?.shadow.len() as i64)));
    read_only(rt, c, "dataType", |rt, h| Ok(V::Integer(vbuf(rt, h)?.data_type)));
    read_only(rt, c, "updateType", |rt, h| Ok(V::Integer(vbuf(rt, h)?.update_type)));
    read_only(rt, c, "isIndex", |rt, h| Ok(V::Integer(vbuf(rt, h)?.index.into())));
    read_only(rt, c, "nativeHandle", native_handle);
    for (name, v) in [
        ("dtByte", GL_BYTE),
        ("dtUByte", GL_UNSIGNED_BYTE),
        ("dtShort", GL_SHORT),
        ("dtUShort", GL_UNSIGNED_SHORT),
        ("dtInt", GL_INT),
        ("dtUInt", GL_UNSIGNED_INT),
        ("dtFixed", GL_FIXED),
        ("dtFloat", GL_FLOAT),
        ("utStream", GL_STREAM_DRAW),
        ("utStatic", GL_STATIC_DRAW),
        ("utDynamic", GL_DYNAMIC_DRAW),
        ("ptPoints", 0),
        ("ptLineStrip", 3),
        ("ptLineLoop", 2),
        ("ptLines", 1),
        ("ptTriangleStrip", 5),
        ("ptTriangleFan", 6),
        ("ptTriangles", 4),
    ] {
        constant(rt, c, name, v);
    }
}

#[derive(Clone, Copy)]
pub(super) struct Binder {
    pub buffer: Option<H>,
    pub stride: i64,
    pub comps: u32,
    pub offset: u32,
    pub normalize: bool,
}
pub(super) fn binder(rt: &Rt, v: &V) -> Option<Binder> {
    obj_of(rt, v).and_then(|h| rt.host().gpu.binders.get(&h.0).copied())
}
impl Binder {
    /// Component `c` of vertex `i` as the attribute reads it.
    pub fn fetch(&self, b: &VBuf, i: usize) -> Option<[f32; 4]> {
        let es = match b.data_type {
            GL_BYTE | GL_UNSIGNED_BYTE => 1,
            GL_SHORT | GL_UNSIGNED_SHORT => 2,
            _ => 4,
        };
        let n = self.comps as usize;
        let stride = if self.stride > 0 { self.stride as usize } else { es * n };
        let base = self.offset as usize + i * stride;
        let mut out = [0., 0., 0., 1.];
        for (c, o) in out.iter_mut().enumerate().take(n.min(4)) {
            let at = base + c * es;
            let bytes = b.shadow.get(at..at + es)?;
            *o = match b.data_type {
                GL_BYTE => {
                    let v = bytes[0] as i8 as f32;
                    if self.normalize { (v / 127.).max(-1.) } else { v }
                }
                GL_UNSIGNED_BYTE => {
                    let v = f32::from(bytes[0]);
                    if self.normalize { v / 255. } else { v }
                }
                GL_SHORT => {
                    let v = f32::from(i16::from_le_bytes([bytes[0], bytes[1]]));
                    if self.normalize { (v / 32767.).max(-1.) } else { v }
                }
                GL_UNSIGNED_SHORT => {
                    let v = f32::from(u16::from_le_bytes([bytes[0], bytes[1]]));
                    if self.normalize { v / 65535. } else { v }
                }
                GL_INT => i32::from_le_bytes(bytes.try_into().ok()?) as f32,
                GL_UNSIGNED_INT => u32::from_le_bytes(bytes.try_into().ok()?) as f32,
                _ => f32::from_le_bytes(bytes.try_into().ok()?),
            };
        }
        Some(out)
    }
    /// `GetVertexFormat`: false for combinations the device has no format for.
    pub fn valid(&self, b: &VBuf) -> bool {
        match b.data_type {
            GL_FLOAT | GL_FIXED | GL_INT | GL_UNSIGNED_INT => (1..=4).contains(&self.comps),
            GL_BYTE | GL_UNSIGNED_BYTE | GL_SHORT | GL_UNSIGNED_SHORT => self.comps == 2 || self.comps == 4,
            _ => false,
        }
    }
}
fn install_vertex_binder(rt: &mut Rt) {
    let c = class(rt, "VertexBinder", |rt, t, a| {
        let h = this_of(rt, t, "VertexBinder")?;
        let mut b = Binder { buffer: None, stride: 0, comps: 4, offset: 0, normalize: false };
        if let Some(v) = given(&a, 0) {
            let o = obj_of(rt, v).filter(|o| rt.host().gpu.buffers.contains_key(&o.0));
            let o = o.ok_or_else(|| err("cannot retrieve instance: VertexBuffer"))?;
            b.buffer = Some(o);
            rt.set_object_member(h, "__vertexBuffer", V::Object(o));
        }
        if a.len() >= 2 {
            b.stride = int(&a, 1)?;
        }
        if a.len() >= 3 {
            b.comps = int(&a, 2)? as u32;
        }
        if a.len() >= 4 {
            b.offset = int(&a, 3)? as u32;
        }
        if a.len() >= 5 {
            b.normalize = int(&a, 4)? != 0;
        }
        st(rt).binders.insert(h.0, b);
        Ok(V::Void)
    });
    read_only(rt, c, "vertexBuffer", |rt, h| {
        if !rt.host().gpu.binders.contains_key(&h.0) {
            return Err(err("VertexBinder instance required"));
        }
        Ok(rt.object_member(h, "__vertexBuffer"))
    });
    for (name, k) in [("stride", 0u8), ("componentCount", 1), ("offset", 2), ("normalize", 3)] {
        rt.register_object_native_property(
            c,
            name,
            move |rt, t| {
                let h = this_of(rt, t, name)?;
                let b = rt.host().gpu.binders.get(&h.0).ok_or_else(|| err("VertexBinder instance required"))?;
                Ok(V::Integer(match k {
                    0 => b.stride,
                    1 => b.comps.into(),
                    2 => b.offset.into(),
                    _ => b.normalize.into(),
                }))
            },
            move |rt, t, v| {
                let h = this_of(rt, t, name)?;
                let n = v.to_integer()?;
                let b = st(rt).binders.get_mut(&h.0).ok_or_else(|| err("VertexBinder instance required"))?;
                match k {
                    0 => b.stride = n,
                    1 => b.comps = n as u32,
                    2 => b.offset = n as u32,
                    _ => b.normalize = n != 0,
                }
                Ok(())
            },
        );
    }
}

pub(super) fn install(rt: &mut Rt) {
    install_texture(rt);
    install_offscreen(rt);
    class(rt, "ShaderProgram", shader_ctor);
    install_vertex_buffer(rt);
    install_vertex_binder(rt);
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn nine_patch_markers() {
        // 5x5 with the top and left markers on the centre pixel.
        let mut px = vec![0u8; 5 * 5 * 4];
        for (x, y) in [(2, 0), (0, 2), (2, 4), (4, 2)] {
            px[(y * 5 + x) * 4 + 3] = 255;
        }
        let (s, m) = read_9patch([5, 5], &px);
        assert_eq!(s, [2, 2, 3, 3]);
        assert_eq!(m, [1, 1, 1, 1]);
    }
}

#[cfg(test)]
mod vertex_mapping_tests {
    use super::*;

    #[test]
    fn native_writes_publish_on_unlock_and_expire_on_invalidation() {
        let mut gpu = State::default();
        let h = H(7);
        gpu.buffers.insert(h.0, VBuf {
            data_type: GL_UNSIGNED_BYTE, update_type: GL_DYNAMIC_DRAW,
            index: false, shadow: vec![0; 4], mapped: None,
        });
        let first = gpu.lock_vertex_buffer(h).unwrap();
        assert_eq!(gpu.lock_vertex_buffer(h).unwrap(), first);
        gpu.mapped_vertex_bytes(first).unwrap()[1] = 42;
        assert_eq!(gpu.buffers[&h.0].shadow[1], 0);
        gpu.unlock_vertex_buffer(h).unwrap();
        assert_eq!(gpu.buffers[&h.0].shadow[1], 42);
        assert!(gpu.mapped_vertex_bytes(first).is_err());
        let next = gpu.lock_vertex_buffer(h).unwrap();
        assert_ne!(first, next);
        gpu.invalidate(h);
        assert!(gpu.mapped_vertex_bytes(next).is_err());
    }
}
