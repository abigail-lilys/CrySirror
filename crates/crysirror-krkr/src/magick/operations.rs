// SPDX-License-Identifier: MPL-2.0
//! Script-side conversions for magickpp/image.cpp. Pixel operators live in
//! crysirror-image and publish only after validation succeeds.
use super::*;
use V::{Integer as I, Object as O, Real as R, String as S};
use crysirror_image::{
    pixel_edit::filters::{self as fx, Distort, Local},
    vector_geometry as affine,
};

pub(super) fn read_images(rt: &mut Rt, _: Option<H>, a: Vec<V>) -> Result<V> {
    let path = string(&a, 0, "readImages")?;
    let data = rt.read_storage_binary(&path, "")?;
    let mut out = vec![];
    if data.starts_with(b"GIF87a") || data.starts_with(b"GIF89a") {
        let anim =
            crysirror_image::gif_animation::decode_gif_animation(&data, 32 << 20).map_err(error)?;
        if anim.frames.len() > 1024 {
            return Err(error("image sequence limit"));
        }
        for (s, delay) in anim.frames.into_iter().zip(anim.delays_ms) {
            let v = new_image(rt, Some(s))?;
            let h = v.object_handle().unwrap();
            rt.set_object_member(h, "animationDelay", I(i64::from(delay) / 10));
            rt.set_object_member(
                h,
                "animationIterations",
                I(anim.loop_count.unwrap_or(1).into()),
            );
            out.push(v);
        }
    } else {
        let v = new_image(
            rt,
            Some(crysirror_image::decode_standard(&data).map_err(error)?),
        )?;
        profiles::load(rt, v.object_handle().unwrap(), &data);
        out.push(v);
    }
    Ok(O(rt.alloc_array_object(out)))
}
fn number(a: &[V], i: usize, default: f64) -> Result<f64> {
    let n = a.get(i).map(V::to_real).transpose()?.unwrap_or(default);
    if !(n as f32).is_finite() {
        return Err(error("invalid number"));
    }
    Ok(n)
}
fn channel(id: i64) -> Result<u8> {
    Ok(match id {
        1 | 2 | 4 | 8 => id as u8,
        0 | 7 | 15 | 0x7ffffff => 7,
        _ => return Err(error("invalid channel")),
    })
}
fn pixel(rt: &Rt, h: H, key: &str) -> Result<[u8; 4]> {
    rgba(
        rt,
        rt.object_member(h, key)
            .object_handle()
            .ok_or_else(TjsError::invalid_param)?,
    )
}
fn offset(rt: &Rt, g: H) -> Result<[i32; 2]> {
    let n = |axis: &str| -> Result<i32> {
        let v = rt
            .object_member(g, &format!("{axis}Off"))
            .to_integer()?
            .clamp(0, 65535) as i32;
        Ok(
            if rt.object_member(g, &format!("{axis}Negative")).is_truthy() {
                -v
            } else {
                v
            },
        )
    };
    Ok([n("x")?, n("y")?])
}
const ID: affine::Affine2 = [1., 0., 0., 1., 0., 0.];
fn transform(rt: &mut Rt, h: H, m: affine::Affine2) {
    for (i, x) in m.into_iter().enumerate() {
        rt.set_object_member(h, format!("__affine{i}"), R(x.into()));
    }
}
pub(super) fn matrix(rt: &Rt, h: H) -> Result<affine::Affine2> {
    let mut m = ID;
    for (i, x) in m.iter_mut().enumerate() {
        *x = rt.object_member(h, &format!("__affine{i}")).to_real()? as f32;
    }
    Ok(m)
}
pub(super) fn attach(rt: &mut Rt, h: H) {
    transform(rt, h, ID);
    for (k, p) in [
        ("backgroundColor", [255; 4]),
        ("borderColor", [223, 223, 223, 255]),
    ] {
        let v = colors::pixel(rt, p);
        rt.set_object_member(h, k, v);
    }
    for (k, v) in [
        ("colorFuzz", 0),
        ("quantizeColors", 256),
        ("animationDelay", 0),
        ("animationIterations", 1),
    ] {
        rt.set_object_member(h, k, I(v));
    }
    for (k, i) in [
        ("transformRotation", 0),
        ("transformSkewX", 1),
        ("transformSkewY", 2),
    ] {
        rt.register_object_native_property(
            h,
            k,
            |_, _| Err(error("write only transform")),
            move |rt, _, v| {
                let n = v.to_real()? as f32;
                let op = match i {
                    0 => affine::rotation(n).map_err(error)?,
                    1 => affine::shearing(n.to_radians().tan(), 0.),
                    _ => affine::shearing(0., n.to_radians().tan()),
                };
                let m = affine::combine(matrix(rt, h)?, op, false);
                if !m.iter().all(|x| x.is_finite()) {
                    return Err(error("invalid affine transform"));
                }
                transform(rt, h, m);
                Ok(())
            },
        );
    }
    for name in [
        "getPixelColor",
        "setPixelColor",
        "signature",
        "compare",
        "getGamma",
        "setGamma1",
        "setGamma3",
        "transformOrigin",
        "transformScale",
        "transformReset",
        "setAttribute",
        "getAttribute",
        "getDefineValue",
        "setDefineValue",
        "getDefineSet",
        "setDefineSet",
        "fontTypeMetrics",
        "getChromaBluePrimary",
        "getChromaGreenPrimary",
        "getChromaRedPrimary",
        "getChromaWhitePoint",
        "setChromaBluePrimary",
        "setChromaGreenPrimary",
        "setChromaRedPrimary",
        "setChromaWhitePoint",
        "magnify",
        "minify",
        "border",
        "chop",
        "shave",
        "extent",
        "erase",
        "channel",
        "gaussianBlur",
        "unsharpmask",
        "despeckle",
        "medianFilter",
        "oilPaint",
        "enhance",
        "adaptiveThreshold",
        "emboss",
        "edge",
        "charcoal",
        "shade",
        "implode",
        "swirl",
        "wave",
        "shear",
        "spread",
        "addNoise",
        "stegano",
        "stereo",
        "texture",
        "transparent",
        "opaque",
        "level",
        "levelChannel",
        "modulate",
        "sigmoidalContrast",
        "quantize",
        "map",
        "segment",
        "floodFillOpacity",
        "matteFloodfill",
        "getColorMap",
        "setColorMap",
        "cycleColormap",
        "raise",
    ] {
        rt.register_object_native(h, name, move |rt: &mut Rt, t, a: Vec<V>| {
            let h = this_of(rt, t, name)?;
            operation(rt, h, name, &a)
        });
    }
}
fn operation(rt: &mut Rt, h: H, name: &str, a: &[V]) -> Result<V> {
    let n = |i, d| number(a, i, d);
    let g = |i| arg(a, i);
    let coord = |i| u32::try_from(need_int(a, i, name)?).map_err(error);
    match name {
        "transformOrigin" | "transformScale" | "transformReset" => {
            let m = if name == "transformReset" {
                ID
            } else {
                if a.len() < 2 {
                    return Err(TjsError::bad_param_count());
                }
                let (x, y) = (n(0, 0.)? as f32, n(1, 0.)? as f32);
                affine::combine(
                    matrix(rt, h)?,
                    if name == "transformScale" {
                        [x, 0., 0., y, 0., 0.]
                    } else {
                        [1., 0., 0., 1., x, y]
                    },
                    false,
                )
            };
            transform(rt, h, m);
            return Ok(V::Void);
        }
        "getPixelColor" | "setPixelColor" => {
            let (x, y) = (coord(0)?, coord(1)?);
            let s = image(rt, h)?;
            if x >= s.width || y >= s.height {
                return Err(error("pixel out of bounds"));
            }
            let i = ((y * s.width + x) * 4) as usize;
            if name == "getPixelColor" {
                let p = s.rgba[i..i + 4].try_into().unwrap();
                return Ok(colors::pixel(rt, p));
            }
            let p = rgba(rt, g(2)?)?;
            rt.host_mut().plugin_images.get_mut(&h.0).unwrap().rgba[i..i + 4].copy_from_slice(&p);
            return Ok(V::Void);
        }
        "signature" => {
            let digest = crysirror_resource::checksum::sha256(&image(rt, h)?.rgba);
            return Ok(S(digest.iter().map(|n| format!("{n:02x}")).collect()));
        }
        "compare" => {
            let s = image(rt, h)?;
            let t = image(rt, g(0)?)?;
            let same = s.width == t.width && s.height == t.height && s.rgba == t.rgba;
            return Ok(I(same.into()));
        }
        "getGamma" => {
            return Ok(match rt.object_member(h, "__gamma") {
                V::Void => R(1.),
                v => v,
            });
        }
        "setAttribute" | "getAttribute" | "getDefineValue" | "setDefineValue" | "getDefineSet"
        | "setDefineSet" => {
            let (key, index) = if name.ends_with("Attribute") {
                (format!("__attr:{}", string(a, 0, name)?), 1)
            } else {
                (
                    format!("__def:{}:{}", string(a, 0, name)?, string(a, 1, name)?),
                    2,
                )
            };
            if name.starts_with("get") {
                let v = rt.object_member(h, &key);
                return Ok(if name.ends_with("Set") {
                    I((!matches!(v, V::Void)).into())
                } else if matches!(v, V::Void) {
                    S(String::new())
                } else {
                    v
                });
            }
            if name.ends_with("Set") && need_int(a, index, name)? == 0 {
                rt.delete_object_member(h, &key);
            } else {
                rt.set_object_member(
                    h,
                    key,
                    S(if name.ends_with("Set") {
                        String::new()
                    } else {
                        string(a, index, name)?
                    }),
                );
            }
            return Ok(V::Void);
        }
        "fontTypeMetrics" => {
            let text = string(a, 0, name)?;
            let size = rt.object_member(h, "fontPointsize").to_real()? as f32;
            let host = rt.host();
            let layout = host
                .text_measurement
                .as_ref()
                .ok_or_else(|| error("font unavailable"))?;
            let m = layout
                .measure_simple(&host.font, size, &text)
                .map_err(error)?;
            let mut max = 0f32;
            for c in text.chars() {
                max = max.max(
                    layout
                        .measure_simple(&host.font, size, c.encode_utf8(&mut [0; 4]))
                        .map_err(error)?
                        .advance,
                );
            }
            let o = rt.alloc_ordinary_object();
            rt.add_object_class_info(o, "TypeMetric");
            for (k, v) in [
                ("textWidth", m.advance),
                ("textHeight", m.line_height),
                ("ascent", m.ascent),
                ("descent", m.descent),
                ("maxHorizontalAdvance", max),
            ] {
                rt.set_object_member(o, k, R(v.into()));
            }
            return Ok(O(o));
        }
        k if k.contains("Chroma") => {
            let suffix = &k[9..];
            let (x, y) = match suffix {
                "RedPrimary" => (0.64, 0.33),
                "GreenPrimary" => (0.3, 0.6),
                "BluePrimary" => (0.15, 0.06),
                _ => (0.3127, 0.329),
            };
            if k.starts_with("set") {
                if a.len() < 2 {
                    return Err(TjsError::bad_param_count());
                }
                for (i, c) in ["x", "y"].iter().enumerate() {
                    rt.set_object_member(h, format!("__{suffix}{c}"), R(n(i, 0.)?));
                }
                return Ok(V::Void);
            }
            let o = rt.alloc_dictionary_object();
            for (c, def) in [("x", x), ("y", y)] {
                let val = rt.object_member(h, &format!("__{suffix}{c}"));
                rt.set_object_member(o, c, if matches!(val, V::Void) { R(def) } else { val });
            }
            return Ok(O(o));
        }
        _ => {}
    }
    let mut s = image(rt, h)?.clone();
    let (w, height) = (s.width, s.height);
    let bg = || pixel(rt, h, "backgroundColor");
    let fuzz = rt.object_member(h, "colorFuzz").to_real()? as f32;
    match name {
        "stegano" => fx::watermark(&mut s, image(rt, g(0)?)?).map_err(error)?,
        "magnify" | "minify" => {
            let size = [w, height].map(|x| {
                if name == "magnify" {
                    x * 2
                } else {
                    (x / 2).max(1)
                }
            });
            s = pixel_edit::apply(
                s,
                Edit::Resize {
                    size,
                    nearest: false,
                },
            )
            .map_err(error)?;
        }
        "erase" => {
            let p = bg()?;
            for q in s.rgba.chunks_exact_mut(4) {
                q.copy_from_slice(&p);
            }
        }
        "border" | "extent" | "shave" | "chop" | "raise" => {
            let shape = g(0)?;
            let bounds = dimensions(rt, shape)?;
            let [x, y] = bounds.map(|v| v.min(65535));
            let pos = offset(rt, shape)?;
            s = match name {
                "extent" => fx::extent(&s, bounds, pos, bg()?),
                "chop" => fx::chop(&s, pos.map(|i| i.max(0) as u32), bounds),
                "shave" => fx::extent(
                    &s,
                    [w.saturating_sub(x * 2), height.saturating_sub(y * 2)],
                    [x as i32, y as i32],
                    bg()?,
                ),
                "raise" => {
                    fx::bevel(&mut s, [x, y], int(a, 1, 1)? != 0);
                    Ok(s)
                }
                _ => fx::extent(
                    &s,
                    [w + x * 2, height + y * 2],
                    [-(x as i32), -(y as i32)],
                    pixel(rt, h, "borderColor")?,
                ),
            }
            .map_err(error)?;
        }
        "channel" => {
            let mask = channel(need_int(a, 0, name)?)?;
            if mask.count_ones() != 1 {
                return Err(error("single channel required"));
            }
            for p in s.rgba.chunks_exact_mut(4) {
                let v = p[mask.trailing_zeros() as usize];
                p[..3].fill(v);
            }
        }
        "setGamma1" | "setGamma3" => {
            let first = n(0, 1.)?;
            for i in 0..3 {
                let v = if name == "setGamma3" {
                    n(i, 1.)?
                } else {
                    first
                };
                if v <= 0. {
                    return Err(error("gamma must be positive"));
                }
                fx::curve(&mut s, 1 << i, |x| x.powf(1. / v));
            }
            rt.set_object_member(h, "__gamma", R(first));
        }
        "level" | "levelChannel" => {
            let i = usize::from(name == "levelChannel");
            let mask = if i == 1 {
                channel(need_int(a, 0, name)?)?
            } else {
                7
            };
            let (lo, hi, gamma) = (n(i, 0.)? / 255., n(i + 1, 255.)? / 255., n(i + 2, 1.)?);
            if lo >= hi || gamma <= 0. {
                return Err(error("invalid levels"));
            }
            fx::curve(&mut s, mask, |x| {
                ((x - lo) / (hi - lo)).clamp(0., 1.).powf(1. / gamma)
            });
        }
        "modulate" => fx::modulate(
            &mut s,
            n(0, 100.)? / 100.,
            n(1, 100.)? / 100.,
            (n(2, 100.)? - 100.) / 200.,
        ),
        "sigmoidalContrast" => {
            let k = n(1, 3.)?;
            let mid = n(2, 127.5)? / 255.;
            if !(0.001..=64.).contains(&k) || !(0.0..=1.).contains(&mid) {
                return Err(error("sigmoid range"));
            }
            let f = |x: f64| 1. / (1. + (k * (mid - x)).exp());
            let a0 = f(0.);
            let span = f(1.) - a0;
            let sharpen = int(a, 0, 1)? != 0;
            fx::curve(&mut s, 7, |x| {
                if sharpen {
                    (f(x) - a0) / span
                } else {
                    mid - ((1. / (a0 + x * span)) - 1.).ln() / k
                }
            });
        }
        "gaussianBlur" => s = pixel_edit::apply(s, Edit::Blur(n(1, 1.)? as f32)).map_err(error)?,
        "unsharpmask" => {
            s = fx::unsharp(
                &s,
                n(1, 1.)? as f32,
                n(2, 1.)? as f32,
                n(3, 0.)? as f32 * 255.,
            )
            .map_err(error)?
        }
        "texture" => s = fx::tile(image(rt, g(0)?)?, [w, height]).map_err(error)?,
        "stereo" => s = fx::stereo(&s, image(rt, g(0)?)?).map_err(error)?,
        "addNoise" => fx::add_noise(&mut s, need_int(a, 0, name)?).map_err(error)?,
        "transparent" | "opaque" => {
            let key = rgba(rt, g(0)?)?;
            let mut to = key;
            if name == "opaque" {
                to = rgba(rt, g(1)?)?;
            } else {
                to[3] = 0;
            }
            fx::replace(&mut s, key, to, fuzz);
        }
        "floodFillOpacity" | "matteFloodfill" => {
            let (key, xy, alpha, invert) = if name == "matteFloodfill" {
                (
                    rgba(rt, g(0)?)?,
                    [coord(2)?, coord(3)?],
                    coord(1)?,
                    int(a, 4, 0)? != 0,
                )
            } else {
                let xy = [coord(0)?, coord(1)?];
                if xy[0] >= w || xy[1] >= height {
                    return Err(error("invalid flood origin"));
                }
                let i = ((xy[1] * w + xy[0]) * 4) as usize;
                let key = if a.len() > 3 {
                    rgba(rt, g(3)?)?
                } else {
                    s.rgba[i..i + 4].try_into().unwrap()
                };
                (key, xy, coord(2)?, a.len() > 3)
            };
            fx::flood_alpha(&mut s, xy, key, 255 - alpha.min(255) as u8, invert, fuzz)
                .map_err(error)?;
        }
        "swirl" | "implode" | "wave" | "shear" | "spread" => {
            let x = n(0, 1.)? as f32;
            let y = n(1, 1.)? as f32;
            let op = match name {
                "swirl" => Distort::Swirl(x),
                "implode" => Distort::Implode(x),
                "wave" => Distort::Wave(x, y),
                "shear" => Distort::Shear(x.to_radians().tan(), y.to_radians().tan()),
                _ => Distort::Spread(x as u32),
            };
            s = fx::distort(&s, op, bg()?).map_err(error)?;
        }
        "quantize" | "segment" | "map" | "cycleColormap" | "getColorMap" | "setColorMap" => {
            let max = rt
                .object_member(h, "quantizeColors")
                .to_integer()?
                .clamp(1, 65536) as usize;
            if name == "map" {
                let mut reference = image(rt, g(0)?)?.clone();
                let pal = fx::quantize(&mut reference, max).map_err(error)?;
                fx::remap_palette(&mut s, &pal).map_err(error)?;
            } else {
                let cap = if name == "segment" {
                    (256. / n(0, 2.)?.max(1.)) as usize
                } else {
                    max
                };
                let mut pal = fx::quantize(&mut s, cap.max(1)).map_err(error)?;
                match name {
                    "getColorMap" => {
                        return Ok(colors::pixel(
                            rt,
                            *pal.get(coord(0)? as usize)
                                .ok_or_else(TjsError::invalid_param)?,
                        ));
                    }
                    "setColorMap" => {
                        let key = *pal
                            .get(coord(0)? as usize)
                            .ok_or_else(TjsError::invalid_param)?;
                        fx::replace(&mut s, key, rgba(rt, g(1)?)?, 0.);
                    }
                    "cycleColormap" => {
                        let delta = need_int(a, 0, name)?.rem_euclid(pal.len() as i64) as usize;
                        let original = pal.clone();
                        pal.rotate_left(delta);
                        fx::map_colors(&mut s, &original, &pal);
                    }
                    _ => {}
                }
            }
        }
        _ => {
            let radius = if matches!(name, "adaptiveThreshold" | "shade") {
                1
            } else {
                (n(0, 1.)?.ceil() as u32).clamp(1, 63)
            };
            let size = if name == "adaptiveThreshold" {
                [coord(0)?, coord(1)?]
            } else {
                [radius * 2 + 1; 2]
            };
            let op = match name {
                "adaptiveThreshold" => Local::Threshold(n(2, 0.)? as f32),
                "oilPaint" => Local::Oil,
                "enhance" => Local::Smooth,
                "emboss" => Local::Emboss,
                "edge" => Local::Edge,
                "charcoal" => Local::Charcoal,
                "shade" => Local::Shade(int(a, 2, 0)? != 0, n(0, 30.)? as f32, n(1, 30.)? as f32),
                "medianFilter" | "despeckle" => Local::Median,
                _ => return Err(error("unknown filter")),
            };
            s = fx::local(&s, size, op).map_err(error)?;
        }
    }
    publish(rt, h, s)?;
    Ok(V::Void)
}
