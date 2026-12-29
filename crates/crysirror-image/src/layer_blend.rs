// SPDX-License-Identifier: MPL-2.0
//! Straight-alpha layered document blending. CLIP and PSD share the same
//! separable and nonseparable color operators before source-over coverage.
use crate::psd::BlendMode as B;
type Color = [f32; 3];
fn lum(c: Color) -> f32 {
    0.3 * c[0] + 0.59 * c[1] + 0.11 * c[2]
}
fn min(c: Color) -> f32 {
    c[0].min(c[1]).min(c[2])
}
fn max(c: Color) -> f32 {
    c[0].max(c[1]).max(c[2])
}
fn sat(c: Color) -> f32 {
    max(c) - min(c)
}
fn set_sat(c: Color, s: f32) -> Color {
    let delta = sat(c);
    if delta == 0. {
        [0.; 3]
    } else {
        c.map(|v| (v - min(c)) * s / delta)
    }
}
fn set_lum(c: Color, l: f32) -> Color {
    let shifted = c.map(|v| v + l - lum(c));
    let lo = min(shifted);
    let hi = max(shifted);
    let scale = if lo < 0. {
        l / (l - lo)
    } else if hi > 1. {
        (1. - l) / (hi - l)
    } else {
        1.
    };
    shifted.map(|x| l + (x - l) * scale)
}
fn burn(d: f32, s: f32) -> f32 {
    if d >= 1. {
        1.
    } else if s == 0. {
        0.
    } else {
        1. - (1. - d) / s
    }
}
fn dodge(d: f32, s: f32) -> f32 {
    if d <= 0. {
        0.
    } else if s == 1. {
        1.
    } else {
        d / (1. - s)
    }
}
fn vivid(d: f32, s: f32) -> f32 {
    if s <= 0.5 {
        burn(d, 2. * s)
    } else {
        dodge(d, 2. * s - 1.)
    }
}
fn hard(d: f32, s: f32) -> f32 {
    if s <= 0.5 {
        2. * s * d
    } else {
        1. - 2. * (1. - d) * (1. - s)
    }
}
pub(crate) fn color(mode: B, back: [u8; 3], src: [u8; 3]) -> [u8; 3] {
    if mode == B::Normal {
        return src;
    }
    let b = back.map(|x| x as f32 / 255.);
    let f = src.map(|x| x as f32 / 255.);
    let result = match mode {
        B::Hue => set_lum(set_sat(f, sat(b)), lum(b)),
        B::Saturation => set_lum(set_sat(b, sat(f)), lum(b)),
        B::Luminosity => set_lum(b, lum(f)),
        B::Color => set_lum(f, lum(b)),
        B::DarkerColor => {
            if lum(f) < lum(b) {
                f
            } else {
                b
            }
        }
        B::LighterColor => {
            if lum(f) > lum(b) {
                f
            } else {
                b
            }
        }
        _ => std::array::from_fn(|i| {
            let (s, d) = (f[i], b[i]);
            match mode {
                B::Multiply => s * d,
                B::Screen => s + d - s * d,
                B::Darken => s.min(d),
                B::Lighten => s.max(d),
                B::ColorBurn => burn(d, s),
                B::ColorDodge => dodge(d, s),
                B::LinearBurn => s + d - 1.,
                B::LinearDodge => s + d,
                B::Overlay => hard(s, d),
                B::HardLight => hard(d, s),
                B::SoftLight => {
                    if s <= 0.5 {
                        d - (1. - 2. * s) * d * (1. - d)
                    } else {
                        let q = if d <= 0.25 {
                            ((16. * d - 12.) * d + 4.) * d
                        } else {
                            d.sqrt()
                        };
                        d + (2. * s - 1.) * (q - d)
                    }
                }
                B::VividLight => vivid(d, s),
                B::LinearLight => d + 2. * s - 1.,
                B::PinLight => {
                    if s < 0.5 {
                        d.min(2. * s)
                    } else {
                        d.max(2. * s - 1.)
                    }
                }
                B::HardMix => {
                    if vivid(d, s) < 0.5 {
                        0.
                    } else {
                        1.
                    }
                }
                B::Difference => (d - s).abs(),
                B::Exclusion => d + s - 2. * d * s,
                B::Subtract => d - s,
                B::Divide => {
                    if s == 0. {
                        1.
                    } else {
                        d / s
                    }
                }
                _ => unreachable!("invalid document blend mode"),
            }
        }),
    };
    result.map(|x| (x * 255.).round() as u8)
}
pub(crate) fn over(dst: &mut [u8], src: &[u8], alpha: u32, mode: B) {
    if alpha == 0 {
        return;
    }
    let da = u32::from(dst[3]);
    let rgb = color(mode, [dst[0], dst[1], dst[2]], [src[0], src[1], src[2]]);
    let total = alpha * 255 + da * (255 - alpha);
    for i in 0..3 {
        let top = (255 - da) * u32::from(src[i]) + da * u32::from(rgb[i]);
        dst[i] = ((alpha * top + da * (255 - alpha) * u32::from(dst[i]) + total / 2) / total) as u8;
    }
    dst[3] = ((total + 127) / 255) as u8;
}
/// Scale a pass-through group's net contribution, preserving backdrop alpha.
pub(crate) fn pass(dst: &mut [u8], effect: &[u8], weight: u32) {
    let a = weight * u32::from(effect[3]);
    let b = (255 - weight) * u32::from(dst[3]);
    if a + b > 0 {
        for i in 0..3 {
            dst[i] =
                ((a * u32::from(effect[i]) + b * u32::from(dst[i]) + (a + b) / 2) / (a + b)) as u8;
        }
    }
    dst[3] = ((a + b + 127) / 255) as u8;
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn blend_only_over_the_intersection() {
        let mut pixel = [0, 0, 0, 0];
        over(&mut pixel, &[90, 128, 255], 255, B::Multiply);
        assert_eq!(pixel, [90, 128, 255, 255]);
        over(&mut pixel, &[0, 255, 128], 255, B::Multiply);
        assert_eq!(pixel, [0, 128, 128, 255]);
        pass(&mut pixel, &[255, 0, 0, 0], 128);
        assert_eq!(pixel, [0, 128, 128, 127]);
    }
}
