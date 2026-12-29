// SPDX-License-Identifier: MPL-2.0
//! krkr2 dec49af9 magickpp/{image,color,misc}.cpp. Images are owned by
//! their TJS handle and edits publish only after validation and conversion.
mod colors;
mod draw;
mod operations;
mod profiles;
use crate::natives::{Rt, int, need_int, object_arg, read_only, string, this_of};
use crysirror_image::{
    ImageSurface as Surface,
    pixel_edit::{self, Edit},
};
use crysirror_tjs2::{
    Result, TjsError,
    runtime::{ObjectHandle as H, Variant as V},
};

fn error(e: impl std::fmt::Display) -> TjsError {
    TjsError::runtime(format!("MagickPP: {e}"))
}
fn arg(a: &[V], i: usize) -> Result<H> {
    a.get(i)
        .and_then(object_arg)
        .ok_or_else(TjsError::invalid_param)
}
use crate::plugin_images::{image, publish};
fn dimensions(rt: &Rt, h: H) -> Result<[u32; 2]> {
    let get = |key| u32::try_from(rt.object_member(h, key).to_integer()?).map_err(error);
    Ok([get("width")?, get("height")?])
}
fn geometry(rt: &mut Rt, _: Option<H>, a: Vec<V>) -> Result<V> {
    let s = string(&a, 0, "Geometry")?;
    let h = rt.alloc_ordinary_object();
    rt.add_object_class_info(h, "Geometry");
    let mut nums = s.split(['x', 'X', '+', '-', '%', '!', '<', '>']);
    for key in ["width", "height", "xOff", "yOff"] {
        let n = match nums.next() {
            None | Some("") => 0,
            Some(s) => s.parse::<u32>().map_err(error)?,
        };
        rt.set_object_member(h, key, V::Integer(n.into()));
    }
    let offsets: Vec<_> = s.chars().filter(|c| matches!(c, '-' | '+')).collect();
    for (key, value) in [
        ("xNegative", offsets.first() == Some(&'-')),
        ("yNegative", offsets.get(1) == Some(&'-')),
        ("percent", s.contains('%')),
        ("aspect", s.contains('!')),
        ("greater", s.contains('>')),
        ("less", s.contains('<')),
        ("isValid", !s.is_empty()),
    ] {
        rt.set_object_member(h, key, V::Integer(value.into()));
    }
    rt.register_object_native_property(
        h,
        "string",
        move |rt, _| {
            let [w, y] = dimensions(rt, h)?;
            let mut s = format!("{w}x{y}");
            let x = rt.object_member(h, "xOff").to_integer()?;
            let dy = rt.object_member(h, "yOff").to_integer()?;
            if x != 0 || dy != 0 {
                for (key, n) in [("xNegative", x), ("yNegative", dy)] {
                    s.push(if rt.object_member(h, key).is_truthy() {
                        '-'
                    } else {
                        '+'
                    });
                    s += &n.to_string();
                }
            }
            for (key, c) in [
                ("percent", '%'),
                ("aspect", '!'),
                ("greater", '>'),
                ("less", '<'),
            ] {
                if rt.object_member(h, key).is_truthy() {
                    s.push(c)
                }
            }
            Ok(V::String(s))
        },
        read_only,
    );
    Ok(V::Object(h))
}
const CHANNELS: [&str; 4] = ["red", "green", "blue", "alpha"];
fn color(rt: &mut Rt, rgba: [f64; 4]) -> V {
    let h = rt.alloc_ordinary_object();
    rt.add_object_class_info(h, "Color");
    for (key, v) in CHANNELS.into_iter().zip(rgba) {
        rt.set_object_member(h, key, V::Real(v));
        rt.register_object_native_property(
            h,
            &format!("{key}Quantum"),
            move |rt, _| {
                Ok(V::Integer(
                    (rt.object_member(h, key).to_real()? * 255.).round() as i64,
                ))
            },
            move |rt, _, v| {
                rt.set_object_member(h, key, V::Real(v.to_real()? / 255.));
                Ok(())
            },
        );
    }
    colors::bind(rt, h);
    V::Object(h)
}
fn rgba(rt: &Rt, h: H) -> Result<[u8; 4]> {
    let mut c = [0; 4];
    for (i, k) in CHANNELS.into_iter().enumerate() {
        c[i] = (rt.object_member(h, k).to_real()?.clamp(0., 1.) * 255.).round() as u8;
    }
    c[3] = 255 - c[3];
    Ok(c)
}

fn new_image(rt: &mut Rt, s: Option<Surface>) -> Result<V> {
    let h = rt.alloc_ordinary_object();
    rt.add_object_class_info(h, "Image");
    if let Some(s) = s {
        publish(rt, h, s)?;
    }
    draw::attach(rt, h);
    operations::attach(rt, h);
    profiles::attach(rt, h);
    rt.set_object_member(h, "quality", V::Integer(90));
    for key in ["columns", "rows", "isValid"] {
        rt.register_object_native_property(
            h,
            key,
            move |rt, _| {
                Ok(V::Integer(image(rt, h).map_or(0, |s| match key {
                    "columns" => s.width as i64,
                    "rows" => s.height as i64,
                    _ => 1,
                })))
            },
            read_only,
        );
    }
    for name in [
        "display",
        "read",
        "write",
        "flip",
        "flop",
        "negate",
        "normalize",
        "equalize",
        "opacity",
        "blur",
        "sharpen",
        "crop",
        "trim",
        "zoom",
        "resize",
        "sample",
        "scale",
        "contrast",
        "rotate",
        "roll",
        "threshold",
        "solarize",
    ] {
        rt.register_object_native(h, name, move |rt: &mut Rt, t, a: Vec<V>| {
            let h = this_of(rt, t, name)?;
            match name {
                "read" => {
                    let file = string(&a, 0, name)?;
                    let data = rt.read_storage_binary(&file, "")?;
                    let s = crysirror_image::decode_standard(&data).map_err(error)?;
                    publish(rt, h, s)?;
                    profiles::load(rt, h, &data);
                }
                "display" => {
                    let l = arg(&a, 0)?;
                    rt.host().layer(l)?;
                    let s = image(rt, h)?;
                    crate::psbfile_plugin::defer_rgba(rt, l, [s.width, s.height], s.rgba.clone())?;
                }
                "write" => {
                    let file = string(&a, 0, name)?;
                    let quality = rt.object_member(h, "quality").to_integer()?;
                    profiles::write(rt, h, &file, quality)?;
                }
                _ => {
                    let edit = operation(rt, h, name, &a)?;
                    let s = pixel_edit::apply(image(rt, h)?.clone(), edit).map_err(error)?;
                    publish(rt, h, s)?;
                }
            }
            Ok(V::Void)
        });
    }
    Ok(V::Object(h))
}

fn operation(rt: &Rt, h: H, name: &str, a: &[V]) -> Result<Edit> {
    let byte = || Ok::<u8, TjsError>(need_int(a, 0, name)?.clamp(0, 255) as u8);
    let sigma = || {
        Ok::<f32, TjsError>(
            a.get(1)
                .or(a.first())
                .map(V::to_real)
                .transpose()?
                .unwrap_or(1.) as f32,
        )
    };
    Ok(match name {
        "flip" | "flop" => Edit::Flip {
            horizontal: name == "flop",
        },
        "negate" => Edit::Negate {
            gray_only: int(a, 0, 0)? != 0,
        },
        "normalize" => Edit::Normalize,
        "equalize" => Edit::Equalize,
        "trim" => Edit::Trim,
        "opacity" => Edit::Opacity(255 - byte()?),
        "threshold" => Edit::Threshold(byte()?),
        "solarize" => Edit::Solarize(byte()?),
        "blur" => Edit::Blur(sigma()?),
        "sharpen" => Edit::Sharpen(sigma()?),
        "rotate" => Edit::Rotate(need_int(a, 0, name)? as i32),
        "contrast" => Edit::Contrast(if int(a, 0, 1)? == 0 { -12. } else { 12. }),
        "roll" => Edit::Roll(need_int(a, 0, name)?, need_int(a, 1, name)?),
        "crop" | "zoom" | "resize" | "sample" | "scale" => {
            let g = arg(a, 0)?;
            let mut size = dimensions(rt, g)?;
            let flag = |key| rt.object_member(g, key).is_truthy();
            let s = image(rt, h)?;
            let old = [s.width, s.height];
            if name == "crop" {
                let mut origin = [0; 2];
                for (i, (key, sign)) in [("xOff", "xNegative"), ("yOff", "yNegative")]
                    .into_iter()
                    .enumerate()
                {
                    let n = u32::try_from(rt.object_member(g, key).to_integer()?).map_err(error)?;
                    origin[i] = if flag(sign) {
                        old[i].saturating_sub(size[i]).saturating_sub(n)
                    } else {
                        n
                    };
                }
                return Ok(Edit::Crop { origin, size });
            }
            if flag("percent") {
                if size[1] == 0 {
                    size[1] = size[0];
                }
                for i in 0..2 {
                    size[i] = old[i].saturating_mul(size[i]) / 100;
                }
            } else if !flag("aspect") {
                let ratio = (0..2)
                    .filter(|&i| size[i] != 0)
                    .map(|i| size[i] as f64 / old[i] as f64)
                    .reduce(f64::min)
                    .ok_or_else(TjsError::invalid_param)?;
                size = old.map(|n| (f64::from(n) * ratio).round().max(1.) as u32);
            }
            if flag("greater") && size[0] >= old[0] || flag("less") && size[0] <= old[0] {
                size = old;
            }
            Edit::Resize {
                size,
                nearest: name == "sample",
            }
        }
        _ => return Err(TjsError::invalid_param()),
    })
}

pub(crate) fn install(rt: &mut Rt, _: &str) -> Result<()> {
    if rt.global_member("MagickPP").object_handle().is_some() {
        return Ok(());
    }
    let module = rt.alloc_ordinary_object();
    let geom = rt.alloc_native_constructor(geometry);
    let c = rt.alloc_native_constructor(|rt: &mut Rt, _, _| Ok(color(rt, [0.; 4])));
    colors::factories(rt, c);
    profiles::install(rt, module);
    for (group, values) in [
        (
            "ChannelType",
            &[
                ("UndefinedChannel", 0),
                ("RedChannel", 1),
                ("CyanChannel", 1),
                ("GreenChannel", 2),
                ("MagentaChannel", 2),
                ("BlueChannel", 4),
                ("YellowChannel", 4),
                ("OpacityChannel", 8),
                ("MatteChannel", 8),
                ("BlackChannel", 32),
                ("DefaultChannels", 7),
            ][..],
        ),
        (
            "NoiseType",
            &[
                ("UniformNoise", 1),
                ("GaussianNoise", 2),
                ("MultiplicativeGaussianNoise", 3),
                ("ImpulseNoise", 4),
                ("LaplacianNoise", 5),
                ("PoissonNoise", 6),
            ][..],
        ),
    ] {
        let enum_obj = rt.alloc_ordinary_object();
        for &(name, value) in values {
            rt.set_object_member(enum_obj, name, V::Integer(value));
        }
        rt.set_object_member(module, group, V::Object(enum_obj));
    }
    rt.register_object_native(module, "readImages", operations::read_images);
    for name in ["RGB", "RGBA", "QRGB", "QRGBA", "GRAY", "MONO"] {
        rt.register_object_native(c, name, move |rt: &mut Rt, _, a: Vec<V>| {
            let mut parts = [0.; 4];
            let n = match name {
                "GRAY" | "MONO" => 1,
                "RGBA" | "QRGBA" => 4,
                _ => 3,
            };
            if a.len() < n {
                return Err(TjsError::bad_param_count());
            }
            for i in 0..n {
                parts[i] = a[i].to_real()? / if name.starts_with('Q') { 255. } else { 1. };
            }
            if n == 1 {
                parts[1] = parts[0];
                parts[2] = parts[0];
            }
            Ok(color(rt, parts))
        });
    }
    let im = rt.alloc_native_constructor(|rt: &mut Rt, _, _| new_image(rt, None));
    rt.register_object_native(im, "_layer", |rt: &mut Rt, _, a: Vec<V>| {
        let ([width, height], pixels) =
            crate::province_ex::pixels(rt, arg(&a, 0)?, "MagickPP.Image._layer")?;
        new_image(
            rt,
            Some(Surface {
                width,
                height,
                rgba: pixels.to_vec(),
            }),
        )
    });
    rt.register_object_native(im, "_copy", |rt: &mut Rt, _, a: Vec<V>| {
        let src = arg(&a, 0)?;
        let dest = new_image(rt, Some(image(rt, src)?.clone()))?;
        profiles::copy(rt, src, dest.object_handle().unwrap());
        Ok(dest)
    });
    rt.register_object_native(im, "_ctor", |rt: &mut Rt, _, a: Vec<V>| {
        let [width, height] = dimensions(rt, arg(&a, 0)?)?;
        let len = crysirror_image::rgba_len(width, height).map_err(error)?;
        let rgba = rgba(rt, arg(&a, 1)?)?.repeat(len / 4);
        new_image(
            rt,
            Some(Surface {
                width,
                height,
                rgba,
            }),
        )
    });
    for (name, h) in [("Geometry", geom), ("Color", c), ("Image", im)] {
        rt.add_object_class_info(h, name);
        rt.set_object_member(module, name, V::Object(h));
    }
    draw::install(rt, module);
    rt.set_global_member("MagickPP", V::Object(module));
    Ok(())
}
