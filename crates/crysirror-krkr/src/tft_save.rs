// SPDX-License-Identifier: MPL-2.0
//! wamsoft/tftSave 124c0c0862e1a0936532b701acd4851c74182a31.
//! Font selection uses the authorized face, not Windows charset fallback.
use crate::natives::{Rt, object_arg, this_of};
use crysirror_text::precomputed_font::{PrecomputedFont, writer::Writer};
use crysirror_tjs2::{
    Result, TjsError,
    runtime::{ObjectHandle as H, Variant as V},
};

const FIELDS: [&str; 5] = ["origin_x", "origin_y", "inc_x", "inc_y", "inc"];
fn err(e: impl std::fmt::Display) -> TjsError {
    TjsError::runtime(format!("tftSave: {e}"))
}
fn code(v: &V) -> Result<u16> {
    let n = u16::try_from(v.to_integer()?).map_err(err)?;
    char::from_u32(n.into()).ok_or_else(|| err("invalid character"))?;
    Ok(n)
}
fn get(rt: &mut Rt, h: H, key: &str) -> Result<i64> {
    let v = rt.resolve_object_member(h, key)?;
    if matches!(v, V::Void) {
        return Err(err(format!("missing {key}")));
    }
    v.to_integer()
}
fn metrics(rt: &mut Rt, h: H) -> Result<[i16; 5]> {
    let mut result = [0; 5];
    for (v, key) in result.iter_mut().zip(FIELDS) {
        *v = i16::try_from(get(rt, h, key)?).map_err(err)?;
    }
    Ok(result)
}
fn set(rt: &mut Rt, h: H, size: [u16; 2], values: [i16; 5]) {
    for (k, n) in ["blackbox_x", "blackbox_y"].into_iter().zip(size) {
        rt.set_object_member(h, k, V::Integer(n.into()));
    }
    for (k, n) in FIELDS.into_iter().zip(values) {
        rt.set_object_member(h, k, V::Integer(n.into()));
    }
}
fn array(rt: &Rt, a: &[V]) -> Result<H> {
    a.get(1)
        .and_then(object_arg)
        .filter(|&h| rt.array_elements(h).is_some())
        .ok_or_else(|| err("characters must be an array"))
}
fn save(rt: &mut Rt, _: Option<H>, a: Vec<V>) -> Result<V> {
    let h = array(rt, &a)?;
    let path = a[0].to_tjs_string()?;
    let cb = a.get(2).ok_or_else(TjsError::bad_param_count)?;
    let items = rt.array_elements(h).unwrap();
    if items.is_empty() || items.len() > 65536 {
        return Err(err("character count"));
    }
    let mut codes = items.iter().map(code).collect::<Result<Vec<_>>>()?;
    codes.sort_unstable();
    if codes.windows(2).any(|p| p[0] == p[1]) {
        return Err(err("duplicate character"));
    }
    rt.array_clear(h);
    for &c in &codes {
        rt.array_push(h, V::Integer(c.into()));
    }
    let mut writer = Writer::default();
    for c in codes {
        let info = object_arg(&rt.call_function(cb.clone(), vec![V::Integer(c.into())])?)
            .ok_or_else(|| err("callback must return glyph data"))?;
        let size = [
            u16::try_from(get(rt, info, "blackbox_x")?).map_err(err)?,
            u16::try_from(get(rt, info, "blackbox_y")?).map_err(err)?,
        ];
        let [w, h] = size.map(usize::from);
        if w * h > 4 * 1024 * 1024 {
            return Err(err("glyph dimensions"));
        }
        let values = metrics(rt, info)?;
        let coverage = if w * h == 0 {
            vec![]
        } else if rt.host().layer(info).is_ok() {
            // Do not replay script callbacks for an unresolved image.
            let prev = std::mem::replace(&mut rt.host_mut().can_suspend, false);
            let image = crate::province_ex::pixels(rt, info, "tftSave");
            rt.host_mut().can_suspend = prev;
            let ([sw, sh], rgba) = image?;
            let mut alpha = vec![0; w * h];
            for y in 0..h.min(sh as usize) {
                for x in 0..w.min(sw as usize) {
                    alpha[y * w + x] =
                        (u16::from(rgba[(y * sw as usize + x) * 4 + 3]) * 64 / 255) as u8;
                }
            }
            alpha
        } else if let V::Octet(bytes) = rt.resolve_object_member(info, "image")? {
            bytes
        } else {
            return Err(err("expected a resident Layer or image octet"));
        };
        writer.push(c, size, values, &coverage).map_err(err)?;
    }
    crate::binary_stream::commit(rt, &path, &writer.finish().map_err(err)?)?;
    Ok(V::Void)
}
fn read(rt: &mut Rt, a: Vec<V>, modify: bool) -> Result<V> {
    let path = a
        .first()
        .ok_or_else(TjsError::bad_param_count)?
        .to_tjs_string()?;
    let target = if modify { None } else { Some(array(rt, &a)?) };
    let callback = a
        .get(if modify { 1 } else { 2 })
        .filter(|v| !matches!(v, V::Void | V::Null));
    if modify && callback.is_none() {
        return Err(TjsError::bad_param_count());
    }
    let mut bytes = rt.read_storage_binary(&path, "")?;
    let font = PrecomputedFont::from_tft(&bytes, 16, &|| Ok(())).map_err(err)?;
    let records = u32::from_le_bytes(bytes[32..36].try_into().unwrap()) as usize;
    if let Some(h) = target {
        rt.array_clear(h);
        for id in 1..=font.glyph_count() as u32 {
            rt.array_push(h, V::Integer(font.glyph(id).map_err(err)?.character as i64));
        }
    }
    let mut changed = false;
    if let Some(cb) = callback {
        for id in 1..=font.glyph_count() as u32 {
            let g = font.glyph(id).map_err(err)?;
            let info = rt.alloc_dictionary_object();
            set(
                rt,
                info,
                g.size,
                [
                    g.bearing[0] as i16,
                    (-g.bearing[1]) as i16,
                    g.advance[0],
                    g.advance[1],
                    g.logical_advance,
                ],
            );
            if !modify {
                rt.set_object_member(
                    info,
                    "image",
                    V::Octet(font.coverage(id).map_err(err)?.to_vec()),
                );
            }
            let edit = rt.call_function(
                cb.clone(),
                vec![V::Integer(g.character as i64), V::Object(info)],
            )?;
            if modify && edit.is_truthy() {
                let at = records + (id as usize - 1) * 20 + 8;
                for (pair, n) in bytes[at..at + 10]
                    .chunks_exact_mut(2)
                    .zip(metrics(rt, info)?)
                {
                    pair.copy_from_slice(&n.to_le_bytes());
                }
                changed = true;
            }
        }
    }
    if changed {
        crate::binary_stream::commit(rt, &path, &bytes)?;
    }
    Ok(V::Void)
}
pub(crate) fn glyph(rt: &mut Rt, t: Option<H>, a: Vec<V>, name: &str) -> Result<V> {
    let h = this_of(rt, t, name)?;
    let c = char::from_u32(code(a.first().ok_or_else(TjsError::bad_param_count)?)?.into()).unwrap();
    let font = crate::natives::layer_font(rt, h)?;
    let alias = crate::font_resources::alias(rt, font)?;
    let em = crate::natives::font_size(rt, font)?;
    let size = crate::font_resources::raster_size(rt, font, &alias, em)?.measure;
    let lib = rt
        .host()
        .fonts
        .library
        .as_ref()
        .ok_or_else(|| err("font library unavailable"))?;
    let id = lib.glyph_id(&alias, c).map_err(err)?;
    let advance = lib.metrics(&alias, size, c).map_err(err)?.advance.round() as i16;
    let cell = lib.glyph_cell(&alias, size, id).map_err(err)?;
    let [x, y] = cell.origin;
    set(
        rt,
        h,
        [
            u16::try_from(cell.width).map_err(err)?,
            u16::try_from(cell.height).map_err(err)?,
        ],
        [
            i16::try_from(x).map_err(err)?,
            i16::try_from(-y).map_err(err)?,
            advance,
            0,
            advance,
        ],
    );
    if name != "setGlyphInfo" && !cell.coverage.is_empty() {
        let rgba = cell
            .coverage
            .into_iter()
            .flat_map(|v| [255, 255, 255, (v * 255.).round() as u8])
            .collect();
        crate::psbfile_plugin::defer_rgba(rt, h, [cell.width, cell.height], rgba)?;
    }
    Ok(if name == "renderGlyph" {
        V::Integer(1)
    } else {
        V::Void
    })
}
pub(crate) fn install(rt: &mut Rt) -> Result<()> {
    let sys = rt
        .global_member("System")
        .object_handle()
        .ok_or_else(|| err("System missing"))?;
    let layer = rt
        .global_member("Layer")
        .object_handle()
        .ok_or_else(|| err("Layer missing"))?;
    rt.register_object_native(sys, "savePreRenderedFont", save);
    rt.register_object_native(sys, "loadPreRenderedFont", |rt: &mut Rt, _, a| {
        read(rt, a, false)
    });
    rt.register_object_native(sys, "modifyPreRenderedFont", |rt: &mut Rt, _, a| {
        read(rt, a, true)
    });
    for name in ["renderGlyph", "setGlyphInfo"] {
        rt.register_object_native(layer, name, move |rt: &mut Rt, t, a| glyph(rt, t, a, name));
    }
    rt.register_object_native_property(
        layer,
        "glyphCharset",
        |rt, t| {
            let h = this_of(rt, t, "glyphCharset")?;
            Ok(match rt.object_member(h, "__glyphCharset") {
                V::Void => V::Integer(1),
                v => v,
            })
        },
        |rt, t, v| {
            let h = this_of(rt, t, "glyphCharset")?;
            rt.set_object_member(h, "__glyphCharset", V::Integer(v.to_integer()? & 255));
            Ok(())
        },
    );
    Ok(())
}
