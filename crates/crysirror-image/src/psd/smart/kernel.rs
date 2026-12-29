// SPDX-License-Identifier: MPL-2.0
//! Bounded approximations of Photoshop's spatial filters. The same input
//! pixel and descriptor always produce the same noise, including on crops.
use super::*;
use std::f32::consts::{PI, TAU};

#[derive(Clone, Debug)]
pub(super) enum Kernel {
    Motion(f32, f32),
    Radial(f32, bool),
    Rank(Rank, i32, u8),
    Solarize,
    Edges,
    Contour(u8, bool),
    Emboss(i32, i32, f32),
    Offset(i32, i32, Edge),
    Noise(f32, bool, bool, u32),
    Diffuse(u32, i8),
    Deinterlace(i32, bool),
    Fragment,
    Ntsc,
    Custom(Box<[f32; 25]>, f32, f32),
    Distort(Warp),
}

#[derive(Clone, Debug)]
pub(super) enum Rank {
    Min,
    Max,
    Median,
    Dust,
    Surface,
}
#[derive(Clone, Debug)]
pub(super) enum Edge {
    Transparent,
    Clamp,
    Wrap,
}
#[derive(Clone, Debug)]
pub(super) enum Warp {
    Twist(f32),
    Pinch(f32),
    Sphere(f32, bool, bool),
    Polar(bool),
    Ripple(f32, f32),
    Zigzag(f32, f32, bool),
    Wave(f32, f32, f32, f32),
}

pub(super) fn hash(mut n: u32) -> u32 {
    n ^= n >> 16;
    n = n.wrapping_mul(0x7feb352d);
    n ^= n >> 15;
    n = n.wrapping_mul(0x846ca68b);
    n ^ (n >> 16)
}

impl Kernel {
    pub(super) fn read(id: i32, d: &Descriptor) -> Result<Self> {
        let n = |key, default| number(d, key, default).clamp(-1e6, 1e6) as f32;
        let code = |key| match d.get(key) {
            Some(Item::Enum(s)) => s.as_str(),
            _ => "",
        };
        let angle = n("Angl", 0.).to_radians();
        let amount = n("Amnt", 10.) / 100.;
        let seed = d.get("FlRs").and_then(Item::int).unwrap_or(0) as u32;
        let radius = n("Rds ", 1.).round().clamp(1., 1024.) as i32;
        let threshold = n("Thsh", 15.) as u8;
        Ok(match id {
            1299476034 => {
                let dist = n("Dstn", 10.).clamp(0., 4096.);
                Self::Motion(dist * angle.cos(), -dist * angle.sin())
            }
            1382313026 => Self::Radial(amount, code("BlrM") == "Zm  "),
            1299737888 => Self::Rank(Rank::Max, radius, 0),
            1299082528 => Self::Rank(Rank::Min, radius, 0),
            1298427424 => Self::Rank(Rank::Median, radius, 0),
            1148417107 => Self::Rank(Rank::Dust, radius, threshold),
            1148416099 => Self::Rank(Rank::Dust, 1, 8),
            701 | 1399681602 | 633 | 1180922912 => Self::Rank(Rank::Surface, radius, threshold),
            1399616122 => Self::Solarize,
            1181639749 => Self::Edges,
            1416782659 => Self::Contour(n("Lvl ", 128.) as u8, code("Edg ") == "Lwr "),
            1164796531 => {
                let height = n("Hght", 1.);
                Self::Emboss(
                    (height * angle.cos()).round() as i32,
                    (-height * angle.sin()).round() as i32,
                    n("Amnt", 100.) / 100.,
                )
            }
            1332114292 => Self::Offset(
                n("Hrzn", 0.) as i32,
                n("Vrtc", 0.) as i32,
                match code("Fl  ") {
                    "Bckg" => Edge::Transparent,
                    "Rpt " => Edge::Clamp,
                    _ => Edge::Wrap,
                },
            ),
            1097092723 => Self::Noise(
                n("Nose", 1.) * 2.55,
                d.get("Mnch").and_then(Item::boolean).unwrap_or(false),
                code("Dstr") == "Gsn ",
                seed,
            ),
            1147564832 => Self::Diffuse(
                seed,
                match code("Md  ") {
                    "DrkO" => -1,
                    "LghO" => 1,
                    _ => 0,
                },
            ),
            1148089458 => {
                Self::Deinterlace(i32::from(code("IntE") == "ElmE"), code("IntC") == "CrtI")
            }
            1181902701 => Self::Fragment,
            1314149187 => Self::Ntsc,
            1131639917 => {
                let Some(Item::List(values)) = d.get("Mtrx") else {
                    bail!("PSD custom filter matrix")
                };
                ensure!(values.len() == 25, "PSD custom filter dimensions");
                let mut matrix = [0.; 25];
                for (weight, value) in matrix.iter_mut().zip(values) {
                    *weight = value
                        .number()
                        .context("PSD custom filter weight")?
                        .clamp(-999., 999.) as f32;
                }
                let scale = n("Scl ", 1.);
                ensure!(scale != 0., "PSD custom filter scale");
                Self::Custom(Box::new(matrix), scale, n("Ofst", 0.))
            }
            1417114220 => Self::Distort(Warp::Twist(angle)),
            1349411688 => Self::Distort(Warp::Pinch(amount.clamp(-1., 1.))),
            1399875698 => Self::Distort(Warp::Sphere(
                amount.clamp(-1., 1.),
                code("SphM") != "VrtO",
                code("SphM") != "HrzO",
            )),
            1349284384 => Self::Distort(Warp::Polar(code("Cnvr") == "PlrR")),
            1383099493 => Self::Distort(Warp::Ripple(
                amount,
                match code("RplS") {
                    "Sml " => 4.,
                    "Lrg " => 32.,
                    _ => 12.,
                },
            )),
            1516722791 => {
                Self::Distort(Warp::Zigzag(amount, n("NmbR", 5.), code("ZZTy") == "ArnC"))
            }
            1466005093 => {
                let wavelength = ((n("WLMn", 10.) + n("WLMx", 30.)) * 0.5).max(1.);
                let amplitude = (n("AmMn", 1.) + n("AmMx", 5.)) * 0.005;
                Self::Distort(Warp::Wave(
                    TAU / wavelength,
                    amplitude * n("SclH", 100.),
                    amplitude * n("SclV", 100.),
                    n("RndS", 0.),
                ))
            }
            _ => bail!("unsupported PSD smart filter {id}"),
        })
    }

    pub(super) fn pixel(&self, src: &ImageSurface, x: i32, y: i32) -> [u8; 4] {
        let (w, h) = (src.width as i32, src.height as i32);
        let at = |x: i32, y: i32| -> [u8; 4] {
            let i = ((y.clamp(0, h - 1) * w + x.clamp(0, w - 1)) * 4) as usize;
            src.rgba[i..i + 4].try_into().unwrap()
        };
        let center = at(x, y);
        let mut p = center;
        let pos = (y * w + x) as u32;
        match *self {
            Self::Offset(dx, dy, ref edge) => {
                let (u, v) = (x - dx, y - dy);
                return match edge {
                    Edge::Wrap => at(u.rem_euclid(w), v.rem_euclid(h)),
                    Edge::Transparent if !(0..w).contains(&u) || !(0..h).contains(&v) => [0; 4],
                    _ => at(u, v),
                };
            }
            Self::Distort(ref warp) => {
                let (u, v) = warp.source(x as f32 + 0.5, y as f32 + 0.5, w as f32, h as f32);
                src.sample_projected(u as f64, v as f64, &mut p);
            }
            Self::Rank(ref op, r, threshold) => {
                // For large radii sample a regular 5x5 grid instead of a
                // potentially million-pixel window at every output pixel.
                let steps = r.min(2);
                let mut samples = [[0u8; 25]; 3];
                let mut count = 0;
                for j in -steps..=steps {
                    for i in -steps..=steps {
                        let q = at(x + i * r / steps, y + j * r / steps);
                        if q[3] == 0
                            || matches!(op, Rank::Surface)
                                && (0..3).any(|c| center[c].abs_diff(q[c]) > threshold)
                        {
                            continue;
                        }
                        for c in 0..3 {
                            samples[c][count] = q[c];
                        }
                        count += 1;
                    }
                }
                if count > 0 {
                    for c in 0..3 {
                        let values = &mut samples[c][..count];
                        p[c] = match op {
                            Rank::Min => *values.iter().min().unwrap(),
                            Rank::Max => *values.iter().max().unwrap(),
                            Rank::Surface => {
                                (values.iter().map(|&v| v as usize).sum::<usize>() / count) as u8
                            }
                            Rank::Median | Rank::Dust => {
                                let v = *values.select_nth_unstable(count / 2).1;
                                if v.abs_diff(p[c]) >= threshold {
                                    v
                                } else {
                                    p[c]
                                }
                            }
                        }
                    }
                }
            }
            Self::Motion(..) | Self::Radial(..) | Self::Fragment => {
                let mut sum = [0u32; 4];
                let count = match *self {
                    Self::Motion(dx, dy) => (dx.hypot(dy).round() as usize + 1).clamp(1, 33),
                    Self::Fragment => 4,
                    _ => 17,
                };
                for i in 0..count {
                    let t = i as f32 / (count - 1).max(1) as f32 - 0.5;
                    let (dx, dy) = match *self {
                        Self::Motion(dx, dy) => (dx * t, dy * t),
                        Self::Radial(amount, zoom) => {
                            let (u, v) = (
                                x as f32 - (w - 1) as f32 * 0.5,
                                y as f32 - (h - 1) as f32 * 0.5,
                            );
                            if zoom {
                                (u * t * amount, v * t * amount)
                            } else {
                                let (s, c) = (t * amount * PI).sin_cos();
                                (u * (c - 1.) - v * s, u * s + v * (c - 1.))
                            }
                        }
                        _ => [(-2., 0.), (2., 0.), (0., -2.), (0., 2.)][i],
                    };
                    let q = at(
                        x.saturating_add(dx.round() as i32),
                        y.saturating_add(dy.round() as i32),
                    );
                    for c in 0..3 {
                        sum[c] += u32::from(q[c]) * u32::from(q[3]);
                    }
                    sum[3] += u32::from(q[3]);
                }
                if sum[3] > 0 {
                    for c in 0..3 {
                        p[c] = ((sum[c] + sum[3] / 2) / sum[3]) as u8;
                    }
                }
            }
            Self::Noise(amount, mono, gaussian, seed) => {
                for c in 0..3 {
                    let rand = |i| {
                        hash((pos ^ seed).wrapping_mul(17).wrapping_add(i)) as f32 / u32::MAX as f32
                            - 0.5
                    };
                    let start = if mono { 0 } else { c as u32 * 4 };
                    let value = if gaussian {
                        (0..4).map(|i| rand(start + i)).sum()
                    } else {
                        2. * rand(start)
                    };
                    p[c] = (p[c] as f32 + amount * value).round() as u8;
                }
            }
            Self::Diffuse(seed, mode) => {
                let n = hash(seed ^ pos);
                let q = at(x + (n % 3) as i32 - 1, y + (n / 3 % 3) as i32 - 1);
                for c in 0..3 {
                    p[c] = match mode {
                        -1 => q[c].min(p[c]),
                        1 => q[c].max(p[c]),
                        _ => q[c],
                    };
                }
            }
            Self::Deinterlace(parity, interpolate) => {
                if y % 2 == parity && h > 1 {
                    let a = at(x, if y == 0 { 1 } else { y - 1 });
                    let b = at(x, if y + 1 == h { y - 1 } else { y + 1 });
                    for c in 0..4 {
                        p[c] = if interpolate {
                            a[c].midpoint(b[c])
                        } else {
                            a[c]
                        };
                    }
                }
            }
            Self::Solarize => {
                for v in &mut p[..3] {
                    if *v >= 128 {
                        *v = 255 - *v;
                    }
                }
            }
            Self::Ntsc => {
                let luma = 0.299 * p[0] as f32 + 0.587 * p[1] as f32 + 0.114 * p[2] as f32;
                for v in &mut p[..3] {
                    *v = (16. + 0.859 * luma + 0.75 * (*v as f32 - luma))
                        .round()
                        .clamp(16., 235.) as u8;
                }
            }
            Self::Edges | Self::Contour(..) => {
                let neighbors = [at(x - 1, y), at(x + 1, y), at(x, y - 1), at(x, y + 1)];
                for c in 0..3 {
                    p[c] = if let Self::Contour(level, lower) = *self {
                        if (p[c] < level) == lower
                            && neighbors.iter().any(|q| (q[c] < level) != lower)
                        {
                            0
                        } else {
                            255
                        }
                    } else {
                        let dx = neighbors[0][c].abs_diff(neighbors[1][c]);
                        let dy = neighbors[2][c].abs_diff(neighbors[3][c]);
                        255 - dx.saturating_add(dy)
                    };
                }
            }
            Self::Emboss(dx, dy, strength) => {
                let (a, b) = (at(x + dx, y + dy), at(x - dx, y - dy));
                for c in 0..3 {
                    p[c] = (128. + (a[c] as f32 - b[c] as f32) * strength).round() as u8;
                }
            }
            Self::Custom(ref weights, scale, offset) => {
                let mut sum = [0.; 3];
                for (i, &weight) in weights.iter().enumerate().filter(|(_, v)| **v != 0.) {
                    let q = at(x + i as i32 % 5 - 2, y + i as i32 / 5 - 2);
                    for c in 0..3 {
                        sum[c] += q[c] as f32 * weight;
                    }
                }
                for c in 0..3 {
                    p[c] = (sum[c] / scale + offset).round() as u8;
                }
            }
        }
        p
    }
}

impl Warp {
    fn source(&self, x: f32, y: f32, w: f32, h: f32) -> (f32, f32) {
        let (u, v) = (x / w, y / h);
        let (a, b) = (2. * u - 1., 2. * v - 1.);
        let r = a.hypot(b);
        let rotate = |angle: f32| {
            let (s, c) = angle.sin_cos();
            (a * c - b * s, b * c + a * s)
        };
        let (sx, sy) = match *self {
            Self::Polar(true) => return ((a.atan2(-b) / TAU).rem_euclid(1.), r),
            Self::Polar(false) => {
                return (
                    0.5 + 0.5 * v * (u * TAU).sin(),
                    0.5 - 0.5 * v * (u * TAU).cos(),
                );
            }
            Self::Ripple(amount, period) => {
                return (
                    u + amount * period * 0.25 * (y * TAU / period).sin() / w,
                    v + amount * period * 0.25 * (x * TAU / period).sin() / h,
                );
            }
            Self::Wave(k, dx, dy, phase) => {
                return (
                    u + dx * (k * y + phase).sin() / w,
                    v + dy * (k * x + phase).sin() / h,
                );
            }
            _ if r >= 1. || r == 0. => return (u, v),
            Self::Twist(angle) => rotate(-angle * (1. - r).powi(2)),
            Self::Pinch(amount) => {
                let scale = (r * PI * 0.5).sin().powf(-amount);
                (a * scale, b * scale)
            }
            Self::Sphere(amount, horizontal, vertical) => {
                let scale = 1. + amount * (r.asin() * 2. / (PI * r) - 1.);
                (
                    if horizontal { a * scale } else { a },
                    if vertical { b * scale } else { b },
                )
            }
            Self::Zigzag(amount, ridges, around) => {
                let delta = amount * (r * TAU * ridges).sin() * (1. - r) * 0.5;
                if around {
                    rotate(delta)
                } else {
                    (a * (1. + delta), b * (1. + delta))
                }
            }
        };
        (0.5 + 0.5 * sx, 0.5 + 0.5 * sy)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn apply(id: i32, args: &[(&str, Item)]) -> Result<Vec<u8>> {
        let mut d = Descriptor::default();
        d.items.push(("filterID".into(), Item::Int(id)));
        d.items
            .extend(args.iter().map(|(k, v)| (k.to_string(), v.clone())));
        let mut image = ImageSurface {
            width: 5,
            height: 1,
            rgba: [0, 0, 255, 0, 0]
                .into_iter()
                .flat_map(|v| [v, v, v, 255])
                .collect(),
        };
        Filter::read(&d)?.apply(&mut image, &mut 5)?;
        Ok(image.rgba)
    }

    #[test]
    fn spatial_filters_use_descriptors_and_original_neighbors() -> Result<()> {
        let channels = |id, args: &[(&str, Item)]| -> Result<Vec<u8>> {
            Ok(apply(id, args)?.into_iter().step_by(4).collect())
        };
        assert_eq!(
            channels(1299476034, &[("Dstn", Item::Unit(2.))])?,
            [0, 85, 85, 85, 0]
        );
        assert_eq!(channels(1299737888, &[])?, [0, 255, 255, 255, 0]);
        assert_eq!(channels(1299082528, &[])?, [0; 5]);
        assert_eq!(channels(1298427424, &[])?, [0; 5]);
        assert_eq!(channels(1164796531, &[])?, [128, 255, 128, 0, 128]);
        assert_eq!(channels(1181639749, &[])?, [255, 0, 255, 0, 255]);
        assert_eq!(
            channels(1332114292, &[("Hrzn", Item::Int(-3))])?,
            [0, 0, 0, 0, 255]
        );
        assert_eq!(
            &apply(
                1332114292,
                &[("Hrzn", Item::Int(1)), ("Fl  ", Item::Enum("Bckg".into()))]
            )?[..4],
            &[0; 4]
        );
        let args = [
            ("Nose", Item::Unit(65.)),
            ("Mnch", Item::Bool(true)),
            ("FlRs", Item::Int(42)),
        ];
        let pixels = apply(1097092723, &args)?;
        assert_eq!(pixels, apply(1097092723, &args)?);
        assert_ne!(pixels, apply(1097092723, &[])?);
        assert!(
            pixels
                .chunks_exact(4)
                .all(|p| p[0] == p[1] && p[1] == p[2] && p[3] == 255)
        );
        assert!(apply(-123, &[]).is_err());
        Ok(())
    }

    #[test]
    fn radial_and_twirl_sample_the_original_image() -> Result<()> {
        let image = ImageSurface {
            width: 9,
            height: 9,
            rgba: (0..81).flat_map(|i| [i, 0, 0, 255]).collect(),
        };
        let radial = Kernel::read(
            1382313026,
            &Descriptor {
                items: vec![("Amnt".into(), Item::Int(100))],
            },
        )?;
        let twist = Kernel::read(
            1417114220,
            &Descriptor {
                items: vec![("Angl".into(), Item::Int(180))],
            },
        )?;
        for kernel in [radial, twist] {
            assert_eq!(kernel.pixel(&image, 4, 4), [40, 0, 0, 255]);
            assert_ne!(kernel.pixel(&image, 4, 1), [13, 0, 0, 255]);
        }
        Ok(())
    }
}
