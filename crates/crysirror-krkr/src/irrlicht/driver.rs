// SPDX-License-Identifier: MPL-2.0
//! IVideoDriver state belongs to the device. Texture targets and screenshots
//! use the same client-owned image slots as the primitive scene renderer.
use super::*;
use V::{Integer as I, Object as O};
use crysirror_image::{
    canvas2d::{Canvas2d, Style},
    surface::Rect,
};

pub(super) fn target(rt: &Rt, d: H) -> H {
    rt.object_member(d, "__target").object_handle().unwrap_or(d)
}
fn rect(rt: &Rt, r: H) -> Result<Rect> {
    let [x, y, right, bottom] =
        accessors::rectangle(rt, r)?.map(|n| n.clamp(-1000000, 1000000) as i32);
    Ok(Rect::new(x, y, (right - x).max(0), (bottom - y).max(0)))
}
pub(super) fn color(rt: &Rt, v: &V) -> Result<[u8; 4]> {
    let raw = if let Some(h) = v.object_handle() {
        integer(rt, h, "color")?
    } else {
        v.to_integer()?
    };
    let [a, r, g, b] = (raw as u32).to_be_bytes();
    Ok([r, g, b, a])
}
fn point(rt: &Rt, h: H) -> Result<[i32; 2]> {
    let n = |k| integer(rt, h, k).map(|x| x.clamp(-1000000, 1000000) as i32);
    Ok([n("x")?, n("y")?])
}
pub(super) fn viewport(rt: &Rt, d: H) -> Result<Rect> {
    let s = image(rt, target(rt, d))?;
    let bounds = Rect::new(0, 0, s.width as i32, s.height as i32);
    Ok(match rt.object_member(d, "viewport").object_handle() {
        Some(r) => bounds.intersect(&rect(rt, r)?),
        None => bounds,
    })
}
fn reset(rt: &mut Rt, d: H, to: H) -> Result<()> {
    let s = image(rt, to)?;
    let r = value(
        rt,
        "recti",
        &[I(0), I(0), I(s.width.into()), I(s.height.into())],
    )?;
    rt.set_object_member(d, "viewport", O(r));
    Ok(())
}
pub(super) fn bitmap(s: Surface) -> Bitmap {
    Bitmap {
        width: s.width as i32,
        height: s.height as i32,
        rgba: s.rgba,
    }
}
pub(super) fn output(rt: &mut Rt, d: H, pixels: Surface) -> Result<()> {
    let dest = target(rt, d);
    publish(rt, dest, pixels)?;
    if dest == d {
        display(rt, d)?
    }
    Ok(())
}
pub(super) fn scene(rt: &mut Rt, d: H, r: Rect, s: Surface) -> Result<()> {
    let old = image(rt, target(rt, d))?;
    if r == Rect::new(0, 0, old.width as i32, old.height as i32) {
        return output(rt, d, s);
    }
    let mut dest = bitmap(old.clone());
    let src = bitmap(s);
    dest.blit(&src, src.rect(), r.x, r.y, 255, Blend::Copy, None);
    output(
        rt,
        d,
        Surface {
            width: dest.width as u32,
            height: dest.height as u32,
            rgba: dest.rgba,
        },
    )
}
fn sprite(rt: &mut Rt, d: H, a: &[V], extended: bool) -> Result<()> {
    let mut src = image(rt, obj(a, 0)?)?.clone();
    let [x, y] = point(rt, obj(a, 1)?)?;
    let mut r = viewport(rt, d)?;
    let source = if extended {
        if let Some(clip) = a.get(3).and_then(object_arg) {
            r = r.intersect(&rect(rt, clip)?)
        }
        let tint = a
            .get(4)
            .map(|v| color(rt, v))
            .transpose()?
            .unwrap_or([255; 4]);
        pixel_edit::modulate(&mut src, tint, a.get(5).is_some_and(V::is_truthy));
        rect(rt, obj(a, 2)?)?
    } else {
        Rect::new(0, 0, src.width as i32, src.height as i32)
    };
    let at = Rect::new(x, y, source.w, source.h).intersect(&r);
    if at.is_empty() {
        return Ok(());
    }
    let s = Rect::new(source.x + (at.x - x), source.y + (at.y - y), at.w, at.h);
    let mut dst = bitmap(image(rt, target(rt, d))?.clone());
    dst.blit(&bitmap(src), s, at.x, at.y, 255, Blend::Mask, None);
    output(
        rt,
        d,
        Surface {
            width: dst.width as u32,
            height: dst.height as u32,
            rgba: dst.rgba,
        },
    )
}
fn lines(rt: &mut Rt, d: H, a: &[V], polygon: bool) -> Result<()> {
    let s = image(rt, target(rt, d))?;
    let r = viewport(rt, d)?;
    if r.is_empty() {
        return Ok(());
    }
    let mut c = Canvas2d::new(s.width, s.height).map_err(err)?;
    c.replace_rgba(&s.rgba).map_err(err)?;
    c.rect(r.x as f32, r.y as f32, r.w as f32, r.h as f32);
    c.clip(false);
    c.begin_path();
    c.state.stroke = Style::Color(
        a.get(2)
            .map(|v| color(rt, v))
            .transpose()?
            .unwrap_or([255; 4]),
    );
    let [x, y] = point(rt, obj(a, 0)?)?.map(|x| x as f32 + 0.5);
    if polygon {
        let radius = need_int(a, 1, "draw2DPolygon")?.clamp(0, 1000000) as f32;
        let count = int(a, 3, 10)?;
        if !(3..=4096).contains(&count) {
            return Err(err("polygon vertex count"));
        }
        c.move_to(x + radius, y);
        for i in 1..count {
            let (s, k) = (i as f32 * std::f32::consts::TAU / count as f32).sin_cos();
            c.line_to(x + radius * k, y + radius * s);
        }
        c.close_path()
    } else {
        let [x1, y1] = point(rt, obj(a, 1)?)?.map(|x| x as f32 + 0.5);
        c.move_to(x, y);
        c.line_to(x1, y1)
    }
    c.stroke();
    output(
        rt,
        d,
        Surface {
            width: s.width,
            height: s.height,
            rgba: c.to_rgba(),
        },
    )
}

pub(super) fn install(rt: &mut Rt, d: H) -> Result<()> {
    reset(rt, d, d)?;
    for key in [
        "draw2DImage",
        "draw2DImage2",
        "draw2DLine",
        "draw2DPolygon",
        "renameTexture",
        "setRenderTarget",
        "getName",
        "getDriverType",
        "queryFeature",
        "makeColorKeyTexture",
        "makeColorKeyTexture2",
        "makeNormalMapTexture",
        "writeImageToFile",
        "getMaximalPrimitiveCount",
    ] {
        rt.register_object_native(d, key, move |rt: &mut Rt, t, a: Vec<V>| {
            let d = this_of(rt, t, key)?;
            match key {
                "getName" => return Ok(V::String("CrySirror".into())),
                "getDriverType" => return Ok(I(1)),
                "getMaximalPrimitiveCount" => return Ok(I(65536)),
                "queryFeature" => return Ok(I(matches!(need_int(&a, 0, key)?, 0 | 3).into())),
                "draw2DImage" | "draw2DImage2" => sprite(rt, d, &a, key.ends_with('2'))?,
                "draw2DLine" | "draw2DPolygon" => lines(rt, d, &a, key.ends_with("Polygon"))?,
                "setRenderTarget" => {
                    let to = a.first().and_then(object_arg).unwrap_or(d);
                    if to != d && !rt.object_class_infos(to).iter().any(|c| c == "ITexture") {
                        return Ok(I(0));
                    }
                    if a.get(1).is_none_or(V::is_truthy) {
                        let tint = a
                            .get(3)
                            .map(|v| color(rt, v))
                            .transpose()?
                            .unwrap_or([0; 4]);
                        let mut s = image(rt, to)?.clone();
                        for p in s.rgba.chunks_exact_mut(4) {
                            p.copy_from_slice(&tint)
                        }
                        publish(rt, to, s)?;
                    }
                    reset(rt, d, to)?;
                    rt.set_object_member(d, "__target", if d == to { V::Null } else { O(to) });
                    return Ok(I(1));
                }
                "renameTexture" => {
                    let tex = obj(&a, 0)?;
                    let name = string(&a, 1, key)?;
                    let old = rt
                        .object_members(d)
                        .into_iter()
                        .find(|(k, v)| k.starts_with("__tex:") && v.object_handle() == Some(tex))
                        .ok_or_else(|| err("texture not in cache"))?;
                    rt.delete_object_member(d, &old.0);
                    rt.set_object_member(d, format!("__tex:{name}"), O(tex));
                }
                "makeNormalMapTexture" => {
                    let h = obj(&a, 0)?;
                    let amp = a.get(1).map(V::to_real).transpose()?.unwrap_or(1.) as f32;
                    let converted =
                        pixel_edit::height_normals(image(rt, h)?.clone(), amp).map_err(err)?;
                    publish(rt, h, converted)?;
                }
                "makeColorKeyTexture" | "makeColorKeyTexture2" => {
                    let h = obj(&a, 0)?;
                    let mut s = image(rt, h)?.clone();
                    let rgb = if key.ends_with('2') {
                        let [x, y] = point(rt, obj(&a, 1)?)?.map(|n| n as u32);
                        if x >= s.width || y >= s.height {
                            return Err(err("texture key position"));
                        }
                        let i = ((y * s.width + x) * 4) as usize;
                        [s.rgba[i], s.rgba[i + 1], s.rgba[i + 2]]
                    } else {
                        let [r, g, b, _] =
                            color(rt, a.get(1).ok_or_else(TjsError::bad_param_count)?)?;
                        [r, g, b]
                    };
                    pixel_edit::color_key(&mut s, rgb);
                    publish(rt, h, s)?
                }
                "writeImageToFile" => {
                    let name = files::output(rt, d, &string(&a, 1, key)?)?;
                    crate::plugin_images::write(rt, obj(&a, 0)?, &name, int(&a, 2, 90)?)?;
                    return Ok(I(1));
                }
                _ => return Err(TjsError::invalid_param()),
            }
            Ok(V::Void)
        });
    }
    Ok(())
}
