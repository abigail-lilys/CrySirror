// SPDX-License-Identifier: MPL-2.0
//! Drawing preset and WebP controls shared by desktop, console and browser hosts.
use crate::{ImageSurface, rgba_len};
use anyhow::{Result, ensure};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Options {
    pub lossless: i32,
    pub quality: f32,
    pub method: i32,
    pub image_hint: i32,
    pub target_size: i32,
    pub target_psnr: f32,
    pub segments: i32,
    pub sns_strength: i32,
    pub filter_strength: i32,
    pub filter_sharpness: i32,
    pub filter_type: i32,
    pub autofilter: i32,
    pub alpha_compression: i32,
    pub alpha_filtering: i32,
    pub alpha_quality: i32,
    pub pass: i32,
    pub show_compressed: i32,
    pub preprocessing: i32,
    pub partitions: i32,
    pub partition_limit: i32,
    pub emulate_jpeg_size: i32,
    pub thread_level: i32,
    pub low_memory: i32,
    pub near_lossless: i32,
    pub exact: i32,
    pub use_delta_palette: i32,
    pub use_sharp_yuv: i32,
    pub qmin: i32,
    pub qmax: i32,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            lossless: 0,
            quality: 100.0,
            method: 4,
            image_hint: 0,
            target_size: 0,
            target_psnr: 0.0,
            segments: 4,
            sns_strength: 25,
            filter_strength: 10,
            filter_sharpness: 6,
            filter_type: 1,
            autofilter: 0,
            alpha_compression: 1,
            alpha_filtering: 1,
            alpha_quality: 100,
            pass: 1,
            show_compressed: 0,
            preprocessing: 0,
            partitions: 0,
            partition_limit: 0,
            emulate_jpeg_size: 0,
            thread_level: 0,
            low_memory: 0,
            near_lossless: 100,
            exact: 0,
            use_delta_palette: 0,
            use_sharp_yuv: 0,
            qmin: 0,
            qmax: 100,
        }
    }
}

pub fn encode(surface: &ImageSurface, options: Options) -> Result<Vec<u8>> {
    let (w, h) = (surface.width, surface.height);
    ensure!(
        (1..=16383).contains(&w)
            && (1..=16383).contains(&h)
            && rgba_len(w, h)? == surface.rgba.len()
            && surface.rgba.len() <= 64 << 20,
        "invalid WebP surface"
    );
    ensure!(
        options.quality.is_finite() && options.target_psnr.is_finite(),
        "nonfinite WebP control"
    );
    encode_portable(surface, options)
}

fn encode_portable(surface: &ImageSurface, o: Options) -> Result<Vec<u8>> {
    let byte = |v: i32, max: i32| -> Result<u8> {
        ensure!((0..=max).contains(&v), "invalid WebP parameter {v}");
        Ok(v as u8)
    };
    ensure!(
        (0.0..=100.0).contains(&o.quality)
            && o.target_psnr >= 0.0
            && o.target_size >= 0
            && o.segments >= 1,
        "invalid WebP encoding parameters"
    );
    let mut config = crate::WebpLossyOptions::new(o.quality);
    config.method = byte(o.method, 6)?;
    config.target_size = (o.target_size > 0).then_some(o.target_size as usize);
    config.target_psnr = (o.target_psnr > 0.).then_some(o.target_psnr);
    config.alpha_quality = byte(o.alpha_quality, 100)?;
    config.segments = byte(o.segments, 4)?;
    config.sns_strength = byte(o.sns_strength, 100)?;
    let level = (u16::from(byte(o.filter_strength, 100)?) * 63 + 50) / 100;
    config.filter_level = (byte(o.autofilter, 1)? == 0).then_some(level as u8);
    config.filter_sharpness = byte(o.filter_sharpness, 7)?;
    config.simple_filter = byte(o.filter_type, 1)? == 0;
    config.exact = byte(o.exact, 1)? != 0;
    config.partitions = byte(o.partitions, 3)?;
    config.partition_limit = byte(o.partition_limit, 100)?;
    config.alpha_compression = byte(o.alpha_compression, 1)? != 0;
    config.alpha_filtering = byte(o.alpha_filtering, 2)?;
    config.passes = byte(o.pass, 10)?;
    config.quality_range = [byte(o.qmin, 100)?, byte(o.qmax, 100)?];
    ensure!(o.pass > 0 && o.qmin <= o.qmax, "invalid WebP search bounds");
    let hint = byte(o.image_hint, 3)?;
    let preprocess = byte(o.preprocessing, 7)?;
    let thread = byte(o.thread_level, 1)? != 0;
    let low_mem = byte(o.low_memory, 1)? != 0;
    let near = byte(o.near_lossless, 100)?;
    let sharp = byte(o.use_sharp_yuv, 1)? != 0 || preprocess & 4 != 0;
    let jpeg = byte(o.emulate_jpeg_size, 1)? != 0;
    let preview = byte(o.show_compressed, 1)? != 0;
    let palette = byte(o.use_delta_palette, 1)? != 0;
    let lossless = byte(o.lossless, 1)? != 0;
    if lossless {
        let mut pixels = std::borrow::Cow::Borrowed(surface.rgba.as_slice());
        if !config.exact && pixels.chunks_exact(4).any(|p| p[3] == 0) {
            for p in pixels.to_mut().chunks_exact_mut(4) {
                if p[3] == 0 {
                    p[..3].fill(0);
                }
            }
        }
        if near < 100 {
            // Keep flat fields and edges exact. Round interior samples only
            // when all four neighbours fall in the same local error budget.
            let mut data = pixels.to_vec();
            let step = 1i32 << (5 - near / 20);
            let stride = surface.width as usize * 4;
            for y in 1..surface.height.saturating_sub(1) as usize {
                for x in 1..surface.width.saturating_sub(1) as usize {
                    let offset = y * stride + x * 4;
                    if config.exact && pixels[offset + 3] == 0 {
                        continue;
                    }
                    for i in offset..offset + 3 {
                        let v = i32::from(pixels[i]);
                        let neighbors =
                            [i - 4, i + 4, i - stride, i + stride].map(|j| i32::from(pixels[j]));
                        if neighbors.iter().any(|&a| a != v)
                            && neighbors.iter().all(|&a| (a - v).abs() < step)
                        {
                            data[i] = (((v + step / 2) / step) * step).min(255) as u8;
                        }
                    }
                }
            }
            pixels = std::borrow::Cow::Owned(data);
        }
        let produce = |predictor| -> Result<Vec<u8>> {
            let mut bytes = vec![];
            let mut encoder = image_webp::WebPEncoder::new(&mut bytes);
            let mut params = image_webp::EncoderParams::default();
            params.use_predictor_transform = predictor;
            encoder.set_params(params);
            encoder.encode(
                &pixels,
                surface.width,
                surface.height,
                image_webp::ColorType::Rgba8,
            )?;
            Ok(bytes)
        };
        let predictor = o.method > 0 && hint != 3;
        let mut data = produce(predictor)?;
        if !low_mem && (palette || o.method >= 5) {
            let alt = produce(!predictor)?;
            if alt.len() < data.len() {
                data = alt;
            }
        }
        return Ok(data);
    }
    if jpeg {
        // Match a JPEG-style quality curve using the same PSNR search.
        if config.target_size.is_none() && config.target_psnr.is_none() {
            config.target_psnr = Some(20. + 0.22 * o.quality);
            config.passes = config.passes.max(4);
        }
    }
    if low_mem {
        config.method = config.method.min(2);
    }
    if hint != 0 {
        config.sns_strength = match hint {
            1 => config.sns_strength / 2,
            2 => config.sns_strength.max(50),
            _ => 0,
        };
    }
    let mut pixels = std::borrow::Cow::Borrowed(surface.rgba.as_slice());
    if sharp || preprocess & 3 != 0 {
        let mut adjusted = surface.rgba.clone();
        let stride = surface.width as usize * 4;
        let process = |start: usize, chunk: &mut [u8]| {
            for (n, p) in chunk.chunks_exact_mut(4).enumerate() {
                let i = start + n * 4;
                if i < stride
                    || i + stride >= surface.rgba.len()
                    || i % stride == 0
                    || i % stride + 4 == stride
                {
                    continue;
                }
                let mut diff = [0i32; 3];
                for c in 0..3 {
                    let j = i + c;
                    let neighbors =
                        [j - 4, j + 4, j - stride, j + stride].map(|k| i32::from(surface.rgba[k]));
                    diff[c] = i32::from(p[c]) - (neighbors.iter().sum::<i32>() + 2) / 4;
                }
                let luma = (77 * diff[0] + 150 * diff[1] + 29 * diff[2]) / 256;
                for c in 0..3 {
                    let mut v = i32::from(p[c]);
                    if sharp {
                        v += (diff[c] - luma) / 2;
                    }
                    if preprocess & 1 != 0 && diff[c].abs() < 8 {
                        v -= diff[c] / 2;
                    }
                    if preprocess & 2 != 0 {
                        v += [-1, 1, 1, -1][(i / 4 % 2) + 2 * (i / stride % 2)];
                    }
                    p[c] = v.clamp(0, 255) as u8;
                }
            }
        };
        if thread
            && !cfg!(any(
                target_arch = "wasm32",
                target_os = "vita",
                target_os = "horizon"
            ))
            && adjusted.len() >= 256 * 1024
        {
            let middle = adjusted.len() / 8 * 4;
            let (left, right) = adjusted.split_at_mut(middle);
            std::thread::scope(|scope| {
                let handle = std::thread::Builder::new().spawn_scoped(scope, || process(0, left));
                process(middle, right);
                handle?
                    .join()
                    .map_err(|_| anyhow::anyhow!("WebP preprocessing worker failed"))
            })?;
        } else {
            process(0, &mut adjusted);
        }
        pixels = std::borrow::Cow::Owned(adjusted);
    }
    if preview {
        // The drawing API returns bytes only. Ask for reconstruction but
        // never overwrite the caller's read-only surface.
        return Ok(webp_lossy::Encoder::new(config)
            .encode(webp_lossy::Picture::Rgba {
                width: surface.width,
                height: surface.height,
                data: &pixels,
            })?
            .data);
    }
    crate::encode_webp_lossy(surface.width, surface.height, &pixels, config)
}

#[test]
fn lossless_exact_keeps_hidden_rgb() -> Result<()> {
    let input = ImageSurface {
        width: 2,
        height: 1,
        rgba: vec![21, 32, 43, 0, 6, 7, 8, 255],
    };
    let data = encode(
        &input,
        Options {
            lossless: 1,
            exact: 1,
            method: 6,
            ..Options::default()
        },
    )?;
    assert_eq!(
        image::load_from_memory(&data)?.to_rgba8().as_raw(),
        &input.rgba
    );
    assert!(
        encode(
            &input,
            Options {
                pass: 11,
                ..Options::default()
            }
        )
        .is_err()
    );
    Ok(())
}

#[test]
fn webp_modes_and_control_validation() -> Result<()> {
    let surface = ImageSurface {
        width: 2,
        height: 1,
        rgba: vec![21, 32, 43, 0, 6, 7, 8, 255],
    };
    for lossless in [0, 1] {
        let data = encode_portable(
            &surface,
            Options {
                lossless,
                quality: 82.0,
                exact: 1,
                ..Options::default()
            },
        )?;
        let pixels = image::load_from_memory(&data)?.to_rgba8();
        assert_eq!(pixels.dimensions(), (2, 1));
        assert_eq!((pixels.as_raw()[3], pixels.as_raw()[7]), (0, 255));
        if lossless != 0 {
            assert_eq!(pixels.as_raw(), &surface.rgba);
        }
    }
    for options in [
        Options {
            segments: 0,
            ..Options::default()
        },
        Options {
            near_lossless: 101,
            ..Options::default()
        },
    ] {
        assert!(encode_portable(&surface, options).is_err());
    }
    Ok(())
}

#[test]
fn webp_token_partitions_and_alpha_round_trip() -> Result<()> {
    let s = ImageSurface {
        width: 33,
        height: 147,
        rgba: (0..33 * 147)
            .flat_map(|i| {
                [
                    (i * 13) as u8,
                    (i / 7) as u8,
                    (i * 21) as u8,
                    (i * 31) as u8,
                ]
            })
            .collect(),
    };
    let mut reference = None;
    for partitions in 0..4 {
        let bytes = encode(
            &s,
            Options {
                quality: 65.,
                partitions,
                method: 2,
                alpha_compression: partitions % 2,
                alpha_filtering: partitions % 3,
                ..Default::default()
            },
        )?;
        let actual = image::load_from_memory(&bytes)?.into_rgba8().into_raw();
        assert!(
            actual
                .chunks_exact(4)
                .zip(s.rgba.chunks_exact(4))
                .all(|(a, b)| a[3] == b[3])
        );
        assert_eq!(reference.get_or_insert_with(|| actual.clone()), &actual);
    }
    Ok(())
}
