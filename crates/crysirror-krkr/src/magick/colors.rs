// SPDX-License-Identifier: MPL-2.0
//! Color factories and mutable projections from magickpp/color.cpp.
use super::*;
use crysirror_image::pixel_edit::filters as fx;
pub(super) fn factories(rt: &mut Rt, c: H) {
    for key in ["HSL", "YUV"] {
        rt.register_object_native(c, key, move |rt: &mut Rt, _, args: Vec<V>| {
            let rgb = if key == "HSL" {
                fx::from_hsl
            } else {
                fx::from_yuv
            };
            if args.len() < 3 {
                return Err(TjsError::bad_param_count());
            }
            let [r, g, b] = rgb([args[0].to_real()?, args[1].to_real()?, args[2].to_real()?])
                .map(|x| x as f64 / 255.);
            Ok(color(rt, [r, g, b, 0.]))
        });
    }
    for key in ["scaleDoubleToQuantum", "scaleQuantumToDouble"] {
        rt.register_object_native(c, key, move |_: &mut Rt, _, args: Vec<V>| {
            let n = args
                .first()
                .ok_or_else(TjsError::bad_param_count)?
                .to_real()?;
            Ok(if key == "scaleDoubleToQuantum" {
                V::Integer((n.clamp(0., 1.) * 255.).round() as i64)
            } else {
                V::Real(n / 255.)
            })
        });
    }
}
pub(super) fn bind(rt: &mut Rt, h: H) {
    rt.set_object_member(h, "isValid", V::Integer(1));
    for (i, key) in [
        "hue",
        "saturation",
        "luminosity",
        "y",
        "u",
        "v",
        "shade",
        "mono",
        "string",
    ]
    .into_iter()
    .enumerate()
    {
        rt.register_object_native_property(
            h,
            key,
            move |rt, _| {
                let [r, g, b, a] = rgba(rt, h)?;
                Ok(match i {
                    0..=2 => V::Real(fx::hsl([r, g, b])[i]),
                    3..=5 => V::Real(fx::yuv([r, g, b])[i - 3]),
                    6 => V::Real(fx::yuv([r, g, b])[0]),
                    7 => V::Integer((r == 255 && g == 255 && b == 255).into()),
                    _ => V::String(if a == 255 {
                        format!("#{r:02X}{g:02X}{b:02X}")
                    } else {
                        format!("#{r:02X}{g:02X}{b:02X}{a:02X}")
                    }),
                })
            },
            move |rt, _, v| {
                let [r, g, b, a] = rgba(rt, h)?;
                let rgb = match i {
                    0..=2 => {
                        let mut c = fx::hsl([r, g, b]);
                        c[i] = v.to_real()?;
                        fx::from_hsl(c)
                    }
                    3..=5 => {
                        let mut c = fx::yuv([r, g, b]);
                        c[i - 3] = v.to_real()?;
                        fx::from_yuv(c)
                    }
                    6 => [(v.to_real()? * 255.).round() as u8; 3],
                    7 => [if v.is_truthy() { 255 } else { 0 }; 3],
                    _ => {
                        let p = crysirror_image::css_color::parse(&v.to_tjs_string()?)
                            .ok_or_else(|| error("invalid color"))?;
                        put(rt, h, p);
                        return Ok(());
                    }
                };
                put(rt, h, [rgb[0], rgb[1], rgb[2], a]);
                Ok(())
            },
        );
    }
}
fn put(rt: &mut Rt, h: H, mut p: [u8; 4]) {
    p[3] = 255 - p[3];
    for (k, v) in CHANNELS.into_iter().zip(p) {
        rt.set_object_member(h, k, V::Real(f64::from(v) / 255.));
    }
}
pub(super) fn pixel(rt: &mut Rt, [r, g, b, a]: [u8; 4]) -> V {
    color(rt, [r, g, b, 255 - a].map(|n| f64::from(n) / 255.))
}
