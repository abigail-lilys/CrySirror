// SPDX-License-Identifier: MPL-2.0
//! The Enviro/WeatherMap D3D11 pass used by the 2018 player. Its pixel program
//! synthesizes two coverage channels from five gradient-noise octaves. It
//! samples no input texture, so a null Graphics.Blit source is valid.
use super::*;

use crate::native::world::Kind;
use crysirror_image::gradient_noise::{Axis, GradientPlane};

const FREQUENCIES: [f32; 5] = [1., 2.02, 4.100_599_8, 8.242_206, 16.566_833];

fn axes(uv: f32, wind: f32, offset: f32, speed: f32, tiling: i32) -> [Axis; 5] {
    let coordinate = ((wind * speed * 10. + uv) + offset) * 2. * tiling as f32;
    FREQUENCIES.map(|frequency| Axis::new(coordinate * frequency))
}

fn paint(pixels: &mut Pixels, m: &crate::native::gfx::MaterialData) {
    let speed = m.floats.get("_AnimSpeedScale").copied().unwrap_or(0.);
    let tiling = m.floats.get("_Tiling").copied().unwrap_or(10.) as i32;
    let coverage = m.floats.get("_Coverage").copied().unwrap_or(0.5);
    let wind = m.colors.get("_WindDir").copied().unwrap_or_default();
    let location = m.colors.get("_Location").copied().unwrap_or_default();
    let plane = GradientPlane::shared();
    let w = pixels.width as usize;
    let h = pixels.height as f32;
    let xs: Vec<_> = (0..w)
        .map(|i| {
            axes(
                (i as f32 + 0.5) / w as f32,
                wind.x,
                location.x,
                speed,
                tiling,
            )
        })
        .collect();
    let encode = |v: f32| (255. * v.clamp(0., 1.)).round() as u8;
    let rows = |first: usize, lines: &mut [u8]| {
        for (i, line) in lines.chunks_exact_mut(w * 4).enumerate() {
            let y = axes(
                1. - ((first + i) as f32 + 0.5) / h,
                wind.y,
                location.y,
                speed,
                tiling,
            );
            for (texel, x) in line.chunks_exact_mut(4).zip(&xs) {
                let n = plane.sample(x[0], y[0]) * 2.2
                    + plane.sample(x[1], y[1]) * 1.1
                    + plane.sample(x[2], y[2]) * 0.55
                    + plane.sample(x[3], y[3]) * 0.275
                    + plane.sample(x[4], y[4]) * 0.1375;
                texel.copy_from_slice(&[encode(n * 2. + coverage), 0, encode(n + coverage), 0]);
            }
        }
    };
    if w == 0 {
        return;
    }
    bands(std::sync::Arc::make_mut(&mut pixels.rgba), w, 4096, rows);
}

// Use disjoint bands only when there is enough work to amortize thread
// creation. The caller processes the first band while the others run.
pub(super) fn bands(data: &mut [u8], width: usize, min_pixels: usize, rows: impl Fn(usize, &mut [u8]) + Sync) {
    let stride = width * 4;
    let height = data.len() / stride;
    let limit = (data.len() / 4 / min_pixels).min(16);
    if cfg!(target_family = "wasm") || height < 64 || limit < 2 {
        return rows(0, data);
    }
    let workers = std::thread::available_parallelism().map_or(1, |n| n.get()).min(limit);
    if workers == 1 {
        return rows(0, data);
    }
    let band = height.div_ceil(workers);
    let (first, rest) = data.split_at_mut(band * stride);
    std::thread::scope(|scope| {
        let rows = &rows;
        for (i, lines) in rest.chunks_mut(band * stride).enumerate() {
            scope.spawn(move || rows((i + 1) * band, lines));
        }
        rows(0, first);
    });
}

/// Enviro/ShadowCookie ps_4_0 samples t0.r, then broadcasts
/// mad(-red, cb0[2].x, 1) to all channels. Both images are top-down.
/// The weather source is a linear, single-level render texture.
fn cookie(src: &Pixels, dst: &mut Pixels, intensity: f32, point: bool) -> R<()> {
    let (sw, sh) = (src.width as usize, src.height as usize);
    let (dw, dh) = (dst.width as usize, dst.height as usize);
    let valid = |w: usize, h: usize, size: usize| {
        w > 0 && h > 0 && w.checked_mul(h).and_then(|n| n.checked_mul(4)) == Some(size)
    };
    if !valid(sw, sh, src.rgba.len()) || !valid(dw, dh, dst.rgba.len()) {
        return Err(crate::native::host("invalid shadow cookie extent"));
    }
    let rgba = std::sync::Arc::make_mut(&mut dst.rgba);
    if intensity == 0.0 {
        rgba.fill(255);
        return Ok(());
    }
    let encode = |r: f32| (255.0 - r * intensity).clamp(0., 255.).round_ties_even() as u8;
    // Point and 1:1 reads only have 256 possible inputs. Keep the exact
    // shader rounding, including halfway values and out-of-range intensity.
    if (sw, sh) == (dw, dh) || point {
        let lut: [u8; 256] = std::array::from_fn(|r| encode(r as f32));
        if (sw, sh) == (dw, dh) {
            bands(rgba, dw, 131072, |start, lines| {
                let input = &src.rgba[start * dw * 4..];
                for (pixel, texel) in lines.chunks_exact_mut(4).zip(input.chunks_exact(4)) {
                    pixel.fill(lut[texel[0] as usize]);
                }
            });
        } else {
            let nearest = |i: usize, n: usize, m: usize| {
                (((i as f32 + 0.5) * n as f32 / m as f32) as usize).min(n - 1)
            };
            let columns: Vec<_> = (0..dw).map(|i| nearest(i, sw, dw) * 4).collect();
            for (y, row) in rgba.chunks_exact_mut(dw * 4).enumerate() {
                let start = nearest(y, sh, dh) * sw * 4;
                for (pixel, &x) in row.chunks_exact_mut(4).zip(&columns) {
                    pixel.fill(lut[src.rgba[start + x] as usize]);
                }
            }
        }
        return Ok(());
    }
    // Reuse horizontal footprints across scanlines. Interpolate only red,
    // in the same order as mip_sampler::bilinear_at, before quantization.
    let axis = |i: usize, n: usize, m: usize, stride: usize| {
        let u = (i as f32 + 0.5) * n as f32 / m as f32 - 0.5;
        let j = u.floor();
        let offset = |x: f32| (x as usize).min(n - 1) * stride;
        (offset(j), offset(j + 1.), u - j)
    };
    let columns: Vec<_> = (0..dw).map(|i| axis(i, sw, dw, 4)).collect();
    bands(rgba, dw, 65536, |start, lines| {
        for (y, row) in lines.chunks_exact_mut(dw * 4).enumerate() {
            let (a, b, t) = axis(start + y, sh, dh, sw * 4);
            for (pixel, &(l, r, s)) in row.chunks_exact_mut(4).zip(&columns) {
                let at = |i| src.rgba[i] as f32;
                let horizontal = |base: usize| at(base + l) + (at(base + r) - at(base + l)) * s;
                let top = horizontal(a);
                let bottom = horizontal(b);
                pixel.fill(encode(top + (bottom - top) * t));
            }
        }
    });
    Ok(())
}

/// Match the cooked program as well as its name. A different shader build
/// using the same material properties is not assumed to run the same code.
pub(super) fn try_blit(
    e: &Engine,
    vm: &mut Runtime,
    src: Option<i32>,
    material: Option<i32>,
    target: Option<i32>,
    pass: i32,
) -> R<bool> {
    let (Some(mat), Some(dst)) = (material, target) else {
        return Ok(false);
    };
    if !matches!(pass, -1 | 0) {
        return Ok(false);
    }
    let m = super::super::material::material(e, vm, mat)?;
    let Some(shader) = m.shader else {
        return Ok(false);
    };
    let (vs, ps, shadow) = match e.world()?.obj(shader)?.name.as_str() {
        "Enviro/WeatherMap" => ((420, 0x2e2427f5), (12560, 0x56c987e3), false),
        "Enviro/ShadowCookie" => ((420, 0xeda8725f), (180, 0x1de8ad67), true),
        _ => return Ok(false),
    };
    let known = e.gfx()?.weather_programs.get(&shader).copied();
    let matches = match known {
        Some(known) => known,
        None => {
            let world = e.world()?;
            let known = matches!(&world.obj(shader)?.kind, Kind::Asset(a) if a.fields.as_ref().is_some_and(|f| crate::native::shader_program::matches_pair(f,vs,ps)));
            drop(world);
            e.gfx()?.weather_programs.insert(shader, known);
            known
        }
    };
    if !matches {
        return Ok(false);
    }
    let source = if shadow {
        let Some(id) = src.or_else(|| m.textures.get("_MainTex").and_then(|t| t.texture)) else {
            return Ok(false);
        };
        // PreInit samples a freshly constructed weather RT before the
        // first RenderWeatherMap. Material sampling is its first use.
        if super::super::rendertexture::is_render_texture(e.world()?.obj(id)?.class) {
            super::super::rendertexture::ensure_pixels(e, id)?;
        }
        let Some(src) = super::super::material::pixels(e, id)? else {
            return Ok(false);
        };
        let point =
            super::super::props::get_num(e, id, "m_TextureSettings.m_FilterMode", 1.)? == 0.;
        let intensity = m
            .floats
            .get("_shadowIntensity")
            .copied()
            .or_else(|| e.gfx().ok()?.global_floats.get("_shadowIntensity").copied())
            .unwrap_or(0.);
        Some((src, intensity, point))
    } else {
        None
    };
    super::super::rendertexture::ensure_pixels(e, dst)?;
    // The pass is a pure function of these inputs: repeating it over a
    // target nobody changed since would write the same pixels.
    let key: Vec<u32> = match &source {
        Some((src, intensity, point)) => vec![1, src.width, src.height, (src.revision >> 32) as u32, src.revision as u32, intensity.to_bits(), u32::from(*point)],
        None => {
            let f = |n: &str, d: f32| m.floats.get(n).copied().unwrap_or(d).to_bits();
            let c = |n: &str| m.colors.get(n).copied().unwrap_or_default();
            let (wind, location) = (c("_WindDir"), c("_Location"));
            vec![0, f("_AnimSpeedScale", 0.), f("_Tiling", 10.), f("_Coverage", 0.5), wind.x.to_bits(), wind.y.to_bits(), location.x.to_bits(), location.y.to_bits()]
        }
    };
    if std::env::var_os("CRYSIRROR_WEATHER_SKIP").is_some() {
        return Ok(true);
    }
    if std::env::var_os("CRYSIRROR_WEATHER_TRACE").is_some() {
        let size = e.gfx()?.textures.get(&dst).map(|p| (p.width, p.height));
        eprintln!("weather dst={dst} size={size:?} key={key:?}");
    }
    let mut gfx = e.gfx()?;
    if let (Some((last, written)), Some(px)) = (gfx.weather_inputs.get(&dst), gfx.textures.get(&dst))
        && *last == key
        && px.revision == *written
    {
        return Ok(true);
    }
    let revision = gfx.revision();
    let px = gfx
        .textures
        .get_mut(&dst)
        .ok_or_else(|| crate::native::host("missing weather map target"))?;
    if let Some((src, intensity, point)) = source {
        cookie(&src, px, intensity, point)?;
    } else {
        paint(px, &m);
    }
    px.revision = revision;
    gfx.texture_updated(dst);
    let written = gfx.textures.get(&dst).map_or(revision, |p| p.revision);
    gfx.weather_inputs.insert(dst, (key, written));
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::native::gfx::MaterialData;

    #[test]
    fn cookie_red_channel_filter_and_source_ownership() {
        let src = Pixels {
            width: 2,
            height: 1,
            rgba: vec![0, 48, 93, 255, 255, 0, 1, 0].into(),
            revision: 0,
        };
        let mut dst = src.clone();
        cookie(&src, &mut dst, 0.5, false).unwrap();
        assert_eq!(&dst.rgba[..], &[255, 255, 255, 255, 128, 128, 128, 128]);
        assert_eq!(src.rgba[1], 48);
        dst.width = 1;
        dst.rgba = vec![0; 4].into();
        cookie(&src, &mut dst, 1., false).unwrap();
        assert_eq!(&dst.rgba[..], &[128; 4]);
        cookie(&src, &mut dst, 1., true).unwrap();
        assert_eq!(&dst.rgba[..], &[0; 4]);
    }

    #[test]
    fn cookie_scales_match_reference_filter_and_rounding() {
        for (sw, sh, dw, dh) in [
            (5usize, 3usize, 13usize, 9usize),
            (127, 39, 15, 8),
            (17, 13, 17, 13),
            (137, 99, 513, 385),
            (513, 515, 513, 515),
        ] {
            let src = Pixels {
                width: sw as u32,
                height: sh as u32,
                rgba: (0..sw * sh * 4)
                    .map(|i| (i * 103 + i / 16) as u8)
                    .collect::<Vec<_>>()
                    .into(),
                revision: 0,
            };
            let mut dst = Pixels {
                width: dw as u32,
                height: dh as u32,
                rgba: vec![0; dw * dh * 4].into(),
                revision: 0,
            };
            let texel = |x: i32, y: i32| {
                let column = x.clamp(0, sw as i32 - 1) as usize;
                let row = y.clamp(0, sh as i32 - 1) as usize;
                [src.rgba[(row * sw + column) * 4] as f32; 4]
            };
            for point in [false, true] {
                for intensity in [0., 0.2389, 0.5, 0.91, 1.2] {
                    cookie(&src, &mut dst, intensity, point).unwrap();
                    for (i, pixel) in dst.rgba.chunks_exact(4).enumerate() {
                        let u = ((i % dw) as f32 + 0.5) * sw as f32 / dw as f32;
                        let v = ((i / dw) as f32 + 0.5) * sh as f32 / dh as f32;
                        let red = if point {
                            texel(u as i32, v as i32)[0]
                        } else {
                            crysirror_image::mip_sampler::bilinear_at(u - 0.5, v - 0.5, texel)[0]
                        };
                        assert_eq!(
                            pixel,
                            [(255. - red * intensity).clamp(0., 255.).round_ties_even() as u8; 4]
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn coverage_pixels_match_the_original_d3d11_program() {
        let mut m = MaterialData::default();
        m.floats.extend([
            ("_AnimSpeedScale".into(), 0.75),
            ("_Tiling".into(), 3.),
            ("_Coverage".into(), 0.4),
        ]);
        m.colors.extend([
            ("_WindDir".into(), Vec4::new(0.06, -0.03, 0., 0.)),
            ("_Location".into(), Vec4::new(-0.25, 0.875, 0., 0.)),
        ]);
        let mut pixels = Pixels {
            width: 4,
            height: 2,
            rgba: vec![255; 32].into(),
            revision: 1,
        };
        paint(&mut pixels, &m);
        // Independent execution of the shipped ps_4_0 instruction stream at
        // the eight pixel centers, including both saturated red values.
        assert_eq!(
            pixels.rgba,
            std::sync::Arc::<[u8]>::from(
                [
                    255, 0, 186, 0, 189, 0, 146, 0, 205, 0, 154, 0, 24, 0, 63, 0, 25, 0, 63, 0,
                    252, 0, 177, 0, 228, 0, 165, 0, 255, 0, 198, 0,
                ]
                .to_vec()
            )
        );
    }
}
