// SPDX-License-Identifier: MPL-2.0
//! In-memory edits on straight RGBA surfaces. All output extents are bounded
//! by the same decoded-image limit as the storage codecs.
pub mod filters;
pub mod profiles;
use crate::{ImageSurface, rgba_len};
use anyhow::{Result, ensure};
use image::{RgbaImage, imageops as op};

#[derive(Clone, Copy, Debug)]
pub enum Edit {
    Resize { size: [u32; 2], nearest: bool },
    Crop { origin: [u32; 2], size: [u32; 2] },
    Flip { horizontal: bool },
    Rotate(i32),
    Blur(f32),
    Sharpen(f32),
    Contrast(f32),
    Negate { gray_only: bool },
    Opacity(u8),
    Threshold(u8),
    Solarize(u8),
    Normalize,
    Equalize,
    Roll(i64, i64),
    Trim,
}

pub fn apply(surface: ImageSurface, edit: Edit) -> Result<ImageSurface> {
    surface.validate()?;
    let ImageSurface {
        width: w,
        height: h,
        rgba,
    } = surface;
    let mut image = RgbaImage::from_raw(w, h, rgba).expect("validated RGBA");
    use Edit::*;
    let out = match edit {
        Resize {
            size: [x, y],
            nearest,
        } => {
            rgba_len(x, y)?;
            op::resize(
                &image,
                x,
                y,
                if nearest {
                    op::FilterType::Nearest
                } else {
                    op::FilterType::Triangle
                },
            )
        }
        Crop {
            origin: [x, y],
            size: [width, height],
        } => {
            rgba_len(width, height)?;
            ensure!(x < w && y < h, "crop outside image");
            op::crop_imm(&image, x, y, width.min(w - x), height.min(h - y)).to_image()
        }
        Flip { horizontal: true } => op::flip_horizontal(&image),
        Flip { horizontal: false } => op::flip_vertical(&image),
        Rotate(angle) => match angle.rem_euclid(360) {
            0 => image,
            90 => op::rotate90(&image),
            180 => op::rotate180(&image),
            270 => op::rotate270(&image),
            degrees => {
                let mut out = RgbaImage::new(w, h);
                crate::bitmap_filter::rotate_centered(
                    &image,
                    w,
                    h,
                    degrees,
                    crate::bitmap_filter::CenteredRotation::Bilinear,
                    &mut out,
                );
                out
            }
        },
        Blur(sigma) | Sharpen(sigma) => {
            ensure!(
                sigma.is_finite() && sigma > 0. && sigma <= 64.,
                "invalid sigma"
            );
            if matches!(edit, Blur(_)) {
                op::blur(&image, sigma)
            } else {
                op::unsharpen(&image, sigma, 1)
            }
        }
        Contrast(amount) => op::contrast(&image, amount),
        Roll(dx, dy) => {
            let dx = dx.rem_euclid(i64::from(w)) as u32;
            let dy = dy.rem_euclid(i64::from(h)) as u32;
            RgbaImage::from_fn(w, h, |x, y| {
                *image.get_pixel((x + w - dx) % w, (y + h - dy) % h)
            })
        }
        Trim => {
            let bg = *image.get_pixel(0, 0);
            let (mut x0, mut y0, mut x1, mut y1) = (w, h, 0, 0);
            for (x, y, p) in image.enumerate_pixels() {
                if *p != bg && (p[3] != 0 || bg[3] != 0) {
                    x0 = x0.min(x);
                    y0 = y0.min(y);
                    x1 = x1.max(x + 1);
                    y1 = y1.max(y + 1);
                }
            }
            if x1 == 0 {
                RgbaImage::new(1, 1)
            } else {
                op::crop_imm(&image, x0, y0, x1 - x0, y1 - y0).to_image()
            }
        }
        Normalize | Equalize => {
            for channel in 0..3 {
                let mut hist = [0u32; 256];
                for p in image.pixels() {
                    hist[p[channel] as usize] += 1;
                }
                let first = hist.iter().position(|&n| n > 0).unwrap();
                let last = hist.iter().rposition(|&n| n > 0).unwrap();
                if last == first {
                    continue;
                }
                let mut total = 0;
                let base = hist[first];
                for (i, n) in hist.iter_mut().enumerate().take(last + 1).skip(first) {
                    total += *n;
                    *n = if matches!(edit, Normalize) {
                        ((i - first) * 255 / (last - first)) as u32
                    } else {
                        (total - base) * 255 / (w * h - base)
                    };
                }
                for p in image.pixels_mut() {
                    p[channel] = hist[p[channel] as usize] as u8;
                }
            }
            image
        }
        _ => {
            for p in image.pixels_mut() {
                match edit {
                    Negate { gray_only } if !gray_only || p[0] == p[1] && p[1] == p[2] => {
                        p.0[..3].iter_mut().for_each(|v| *v = 255 - *v)
                    }
                    Threshold(c) => p.0[..3]
                        .iter_mut()
                        .for_each(|v| *v = if *v > c { 255 } else { 0 }),
                    Solarize(c) => p.0[..3]
                        .iter_mut()
                        .filter(|v| **v > c)
                        .for_each(|v| *v = 255 - *v),
                    Opacity(alpha) => p[3] = alpha,
                    _ => {}
                }
            }
            image
        }
    };
    Ok(ImageSurface {
        width: out.width(),
        height: out.height(),
        rgba: out.into_raw(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn edits_keep_alpha_and_clip_bounds() {
        let s = ImageSurface {
            width: 2,
            height: 1,
            rgba: vec![0, 1, 2, 3, 10, 20, 30, 40],
        };
        let s = apply(s, Edit::Rotate(90)).unwrap();
        assert_eq!((s.width, s.height), (1, 2));
        let s = apply(s, Edit::Normalize).unwrap();
        assert_eq!(s.rgba, [0, 0, 0, 3, 255, 255, 255, 40]);
        let s = apply(
            s,
            Edit::Crop {
                origin: [0, 1],
                size: [2, 2],
            },
        )
        .unwrap();
        assert_eq!(s.rgba, [255, 255, 255, 40]);
        assert!(
            apply(
                s,
                Edit::Resize {
                    size: [u32::MAX, 3],
                    nearest: false
                }
            )
            .is_err()
        );
    }
}

/// Turn a periodic red-channel height field into a tangent-space normal
/// texture. Preserve the original height in alpha for parallax sampling.
pub fn height_normals(mut surface: ImageSurface, amplitude: f32) -> Result<ImageSurface> {
    surface.validate()?;
    ensure!(
        amplitude.is_finite() && amplitude.abs() <= 1e6,
        "invalid normal strength"
    );
    let (w, h) = (surface.width as usize, surface.height as usize);
    let red: Vec<u8> = surface.rgba.chunks_exact(4).map(|p| p[0]).collect();
    let sample = |x: usize, y: usize| f32::from(red[(y % h) * w + (x % w)]);
    let strength = amplitude / 510.;
    for (i, p) in surface.rgba.chunks_exact_mut(4).enumerate() {
        let (x, y) = (i % w, i / w);
        let dx = (sample(x + w - 1, y) - sample(x + 1, y)) * strength * h as f32 / w as f32;
        let dy = (sample(x, y + 1) - sample(x, y + h - 1)) * strength * w as f32 / h as f32;
        let scale = 127.5 / (1. + dx * dx + dy * dy).sqrt();
        p.copy_from_slice(&[
            (127.5 + dx * scale) as u8,
            (127.5 + dy * scale) as u8,
            (127.5 + scale) as u8,
            red[i],
        ]);
    }
    Ok(surface)
}

/// Modulate a straight-alpha surface before drawing a tinted sprite.
pub fn modulate(surface: &mut ImageSurface, rgba: [u8; 4], use_alpha: bool) {
    for p in surface.rgba.chunks_exact_mut(4) {
        if !use_alpha {
            p[3] = 255
        }
        for (v, m) in p.iter_mut().zip(rgba) {
            *v = ((u16::from(*v) * u16::from(m) + 127) / 255) as u8
        }
    }
}

/// Replace pixels matching an RGB key with transparent black.
pub fn color_key(surface: &mut ImageSurface, key: [u8; 3]) {
    for p in surface.rgba.chunks_exact_mut(4) {
        if p[..3] == key {
            p.fill(0)
        }
    }
}
