// SPDX-License-Identifier: MPL-2.0
//! Checked CPU bitmap primitives. Coordinates are pixels, rectangles are half-open.
//! Native buffer numbers, presentation, and inclusive-corner conversion belong to adapters.
use crate::ImageSurface;
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BitmapRect {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
}
impl BitmapRect {
    pub const fn new(x: i32, y: i32, width: u32, height: u32) -> Self {
        Self {
            x,
            y,
            width,
            height,
        }
    }
}
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PixelMath {
    /// Copy/opacity-lerp all four channels; /255 with nearest rounding.
    #[default]
    Copy,
    /// Copy/opacity-lerp RGB only, retaining destination alpha.
    CopyRgb,
    /// Copy/opacity-lerp alpha only, retaining destination RGB.
    CopyAlpha,
    /// Copy all four channels only when the source alpha is nonzero. Alpha
    /// selects coverage; it does not become an additional blend weight.
    CopyNonTransparent,
    /// Equal 32-bit pixels become zero, others take the source.
    MatchClear,
    /// Equal 32-bit pixels are kept, others become zero.
    MatchKeep,
    /// Conventional straight RGBA source-over, including destination alpha.
    SourceOver,
    /// Encoded-byte scalar interpolation /256; full opacity copies RGBA,
    /// otherwise alpha is zero. No color-space conversion is performed.
    OpaqueScalar256,
    /// Scalar source-alpha /256 interpolation into an opaque bitmap. Writes
    /// alpha zero even at source alpha zero; opacity zero skips the whole draw.
    MaskScalar256,
    /// MaskScalar256's RGB interpolation that keeps the destination alpha
    /// (krkr `TVPAlphaBlend_HDA`: sopa = s.a, or s.a*opacity>>8 below 255).
    MaskHoldAlphaScalar256,
    /// Interpolate all four stored channels by source alpha /256.
    MaskRgbaScalar256,
    /// Explicit per-mask /256 profile: mask0 skips; mask255 uses weight and
    /// 256-weight; partial masks use a=mask*weight>>8 and 255-a. RGB products
    /// are summed then shifted. Destination alpha is retained.
    MaskPiecewise256 { weight: u16 },
    /// Independent /256 floors for source-alpha RGB products. Mask0 skips;
    /// mask255 copies RGB. Destination alpha is retained; opacity must be255.
    MaskSeparate256,
    /// Mask0 skips, mask255 copies RGB; partial weights are a+1 /255-a.
    /// The sum is shifted once by8; destination alpha is retained.
    MaskIncrement256,
    /// Photoshop-like blend (krkr `tvpps.c`): per channel `f(s, d)`, then
    /// d + ((f - d)·a >> 8) with a = s.a (·opacity >> 8 below 255). With
    /// `hold_alpha` the destination alpha is kept (`_HDA`), otherwise the
    /// result alpha is zero, as the native kernels write it.
    Ps { blend: PsBlend, hold_alpha: bool },
    /// Encoded-byte scalar opaque-source blend onto straight alpha. Full
    /// opacity copies RGB and writes alpha 255; partial opacity uses the
    /// scalar opacity-on-opacity lookup table, ignoring source alpha.
    OpaqueOnAlphaScalar256,
    /// Encoded-byte scalar straight-alpha blend using the scalar lookup table.
    /// This deliberately preserves the scalar transparent-pixel quirks; it is
    /// not the SIMD or conventional /255 source-over profile.
    AlphaOnAlphaScalar256,
    /// Straight mask blend: truncate opacity*source_alpha/255, rounded RGB,
    /// alpha = dst_alpha + floor((255-dst_alpha)*effective_alpha/255).
    Mask255,
    /// Premultiplied RGB + byte mask: src + floor((256-mask)*dst/256),
    /// saturating; mask zero skips, destination alpha is retained.
    /// Only opacity=255 is supported; native fade parameters need a separate operation.
    PremultipliedMask256,
    /// Byte-table operation (`rgb_lut::byte_table::pixel`) at its own
    /// 0..=256 opacity; the blit opacity only gates the draw.
    ByteTable {
        blend: crysirror_core::image_blend::ByteTableBlend,
        opacity: u16,
        alpha_channel: bool,
    },
}
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Sampling {
    #[default]
    Nearest,
}
const fn opaque() -> u8 {
    255
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BlitOptions {
    pub source_rect: BitmapRect,
    pub destination: [i32; 2],
    #[serde(default = "opaque")]
    pub opacity: u8,
    #[serde(default)]
    pub mode: PixelMath,
    /// Exact RGB key, compared before blending; keyed pixels do not write any channel.
    #[serde(default)]
    pub color_key: Option<[u8; 3]>,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StretchOptions {
    pub source_rect: BitmapRect,
    pub destination: BitmapRect,
    #[serde(default = "opaque")]
    pub opacity: u8,
    #[serde(default)]
    pub mode: PixelMath,
    #[serde(default)]
    pub sampling: Sampling,
    #[serde(default)]
    pub color_key: Option<[u8; 3]>,
}

fn lerp(d: u8, s: u8, a: u32) -> u8 {
    ((u32::from(d) * (255 - a) + u32::from(s) * a + 127) / 255) as u8
}
// Reference contract: krkrz fd5c4baa6a2ef5978db1bd043634351f48667daf,
// visual/tvpgl.c TVPCreateTable and the scalar *_c blend functions. In particular
// TVPCreateTable mixes binary64 constants and binary32 stored intermediates.
// Keep those rounding boundaries rather than substituting an idealized ratio.
// SIMD upstream paths have different alpha/endpoint semantics and are excluded.
fn scalar_alpha_tables() -> &'static [[u8; 2]] {
    static TABLES: std::sync::OnceLock<Vec<[u8; 2]>> = std::sync::OnceLock::new();
    TABLES.get_or_init(|| {
        (0..65536u32)
            .map(|index| {
                let source = index >> 8;
                let dest = index & 255;
                let weight = if dest == 0 {
                    255
                } else {
                    let da = (f64::from(dest) / 255.0) as f32;
                    let sa = (f64::from(source) / 255.0) as f32;
                    let ratio = sa / da;
                    let denominator = (1.0 - f64::from(sa) + f64::from(ratio)) as f32;
                    ((ratio / denominator * 255.0) as u32).min(255) as u8
                };
                let alpha = 255 - (255 - dest) * (255 - source) / 255;
                [weight, alpha as u8]
            })
            .collect()
    })
}
fn lerp256(d: u8, s: u8, weight: u8) -> u8 {
    (i32::from(d) + ((i32::from(s) - i32::from(d)) * i32::from(weight)).div_euclid(256)) as u8
}
/// The krkr Photoshop-like colour operations with exact table forms.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PsBlend {
    Normal,
    Overlay,
    HardLight,
    SoftLight,
    ColorDodge,
    ColorBurn,
    Lighten,
    Darken,
    /// `TVPPsAddBlend`: saturated sum, then alpha-blended onto the destination.
    Additive,
    /// `TVPPsSubBlend`: `d - (255 - s)` saturated at zero, then alpha-blended.
    Subtractive,
    /// `TVPPsMulBlend`: `(s * d) >> 8`, then alpha-blended.
    Multiplicative,
    /// `TVPPsScreenBlend`: `d + ((s - (s * d >> 8)) * a >> 8)`.
    Screen,
    /// `TVPPsColorDodge5Blend`: Photoshop 5 form; the source is faded by its
    /// alpha first and the dodge table result replaces the colour.
    ColorDodge5,
    /// `TVPPsDiffBlend`: `|s - d|`, then alpha-blended.
    Difference,
    /// `TVPPsDiff5Blend`: Photoshop 5 form; faded source, `|s' - d|` replaces
    /// the colour and the destination alpha byte passes through.
    Difference5,
    /// `TVPPsExclusionBlend`: `d + ((s - (s * d >> 7)) * a >> 8)`.
    Exclusion,
}

/// `TVPPsMakeTable` (krkrz visual/glgen/tvpps.c): table[s][d].
fn ps_tables() -> &'static [[[u8; 256]; 256]; 4] {
    static TABLES: std::sync::OnceLock<Box<[[[u8; 256]; 256]; 4]>> = std::sync::OnceLock::new();
    TABLES.get_or_init(|| {
        let mut t = Box::new([[[0u8; 256]; 256]; 4]);
        for s in 0..256usize {
            for d in 0..256usize {
                let (sf, df) = (s as f64, d as f64);
                t[0][s][d] = if s >= 128 {
                    ((df / 255.0).powf(128.0 / sf) * 255.0) as u8
                } else {
                    ((df / 255.0).powf((1.0 - sf / 255.0) / 0.5) * 255.0) as u8
                };
                t[1][s][d] = if 255 - s <= d {
                    0xff
                } else {
                    (d * 255 / (255 - s)) as u8
                };
                t[2][s][d] = if s <= 255 - d {
                    0
                } else {
                    (255 - (255 - d) * 255 / s) as u8
                };
                t[3][s][d] = if d < 128 {
                    (s * d * 2 / 255) as u8
                } else {
                    ((s + d) * 2 - s * d * 2 / 255 - 255) as u8
                };
            }
        }
        t
    })
}

fn ps_channel(blend: PsBlend, s: u8, d: u8) -> u8 {
    let [soft, dodge, burn, overlay] = ps_tables();
    let (si, di) = (usize::from(s), usize::from(d));
    match blend {
        PsBlend::Normal => s,
        PsBlend::Overlay => overlay[si][di],
        PsBlend::HardLight => overlay[di][si],
        PsBlend::SoftLight => soft[si][di],
        PsBlend::ColorDodge => dodge[si][di],
        PsBlend::ColorBurn => burn[si][di],
        PsBlend::Lighten => s.max(d),
        PsBlend::Darken => s.min(d),
        PsBlend::Additive => s.saturating_add(d),
        PsBlend::Subtractive => d.saturating_sub(255 - s),
        PsBlend::Multiplicative => ((u32::from(s) * u32::from(d)) >> 8) as u8,
        PsBlend::Difference => s.abs_diff(d),
        // Forms that are not "table result alpha-blended onto d" are computed
        // in `ps_pixel_channel`; these arms are their unfaded colour terms.
        PsBlend::ColorDodge5 => dodge[si][di],
        PsBlend::Difference5 => s.abs_diff(d),
        PsBlend::Screen | PsBlend::Exclusion => s,
    }
}

/// One colour channel of a krkr `tvpps.c` operation (`TVPPS_OPERATION` in
/// `visual/glgen/tvpps.c`, krkrz fd5c4baa), `a` being the faded source alpha.
fn ps_pixel_channel(blend: PsBlend, s: u8, d: u8, a: i32) -> u8 {
    let (si, di) = (i32::from(s), i32::from(d));
    match blend {
        // c = (s - s*d/256) * a + d (the packed form never goes negative).
        PsBlend::Screen => (di + ((si - ((si * di) >> 8)) * a).div_euclid(256)) as u8,
        // c = (s - s*d*2/256) * a + d.
        PsBlend::Exclusion => (di + ((si - ((si * di) >> 7)) * a).div_euclid(256)) as u8,
        // TVPPS_FADESRC first, then the table/difference replaces the colour.
        PsBlend::ColorDodge5 | PsBlend::Difference5 => {
            let faded = ((si * a) >> 8) as u8;
            ps_channel(blend, faded, d)
        }
        _ => {
            let f = ps_channel(blend, s, d);
            (di + ((i32::from(f) - di) * a).div_euclid(256)) as u8
        }
    }
}

fn check_mode(mode: PixelMath, opacity: u8) -> Result<()> {
    ensure!(
        !matches!(mode, PixelMath::MaskSeparate256 | PixelMath::MaskIncrement256) || opacity == 255,
        "exact mask blend requires opacity255"
    );
    if let PixelMath::MaskPiecewise256 { weight } = mode {
        ensure!(
            weight <= 256 && opacity == 255,
            "mask_piecewise256 weight/opacity bounds"
        );
    }
    ensure!(
        mode != PixelMath::PremultipliedMask256 || opacity == 255,
        "premultiplied_mask256 requires opacity 255; native fades are not implemented"
    );
    Ok(())
}
fn combine(d: &mut [u8], s: &[u8], opacity: u8, mode: PixelMath) {
    let op = u32::from(opacity);
    if op == 0 {
        return;
    }
    match mode {
        PixelMath::ByteTable { blend, opacity, alpha_channel } => {
            let out = crate::rgb_lut::byte_table::pixel(blend, [d[0], d[1], d[2], d[3]], [s[0], s[1], s[2], s[3]], opacity, alpha_channel);
            d[..4].copy_from_slice(&out);
        }
        PixelMath::MaskSeparate256 => match s[3] {
            0 => {}
            255 => d[..3].copy_from_slice(&s[..3]),
            mask => {
                let a = u32::from(mask);
                for c in 0..3 {
                    d[c] = ((u32::from(s[c]) * a >> 8) + (u32::from(d[c]) * (256 - a) >> 8)) as u8;
                }
            }
        },
        PixelMath::MaskIncrement256 => {
            if s[3] == 0 { return; }
            let a = u32::from(s[3]) + 1;
            for c in 0..3 {
                d[c] = ((u32::from(s[c]) * a + u32::from(d[c]) * (256-a)) >> 8) as u8;
            }
        }
        PixelMath::MaskPiecewise256 { weight } => {
            if weight == 0 || s[3] == 0 {
                return;
            }
            let (a, b) = if s[3] == 255 {
                (u32::from(weight), 256 - u32::from(weight))
            } else {
                let a = u32::from(s[3]) * u32::from(weight) >> 8;
                (a, 255 - a)
            };
            for c in 0..3 {
                d[c] = ((u32::from(s[c]) * a + u32::from(d[c]) * b) >> 8) as u8;
            }
        }
        PixelMath::Ps { blend, hold_alpha } => {
            let a = if opacity == 255 {
                u32::from(s[3])
            } else {
                u32::from(s[3]) * op >> 8
            } as i32;
            for c in 0..3 {
                d[c] = ps_pixel_channel(blend, s[c], d[c], a);
            }
            // Non-HDA kernels store the operation result, whose alpha byte is
            // cleared -- except Diff5, whose `d & ~n` term keeps d's alpha.
            if !hold_alpha && blend != PsBlend::Difference5 {
                d[3] = 0;
            }
        }
        PixelMath::MaskHoldAlphaScalar256 | PixelMath::MaskRgbaScalar256 => {
            let a = if opacity == 255 {
                u32::from(s[3])
            } else {
                u32::from(s[3]) * op >> 8
            } as i32;
            let channels = if mode == PixelMath::MaskRgbaScalar256 { 4 } else { 3 };
            for c in 0..channels {
                d[c] = (i32::from(d[c]) + ((i32::from(s[c]) - i32::from(d[c])) * a).div_euclid(256))
                    as u8;
            }
        }
        PixelMath::OpaqueScalar256 | PixelMath::MaskScalar256 => {
            if mode == PixelMath::OpaqueScalar256 && opacity == 255 {
                d.copy_from_slice(s);
                return;
            }
            let a = if mode == PixelMath::OpaqueScalar256 {
                op
            } else if opacity == 255 {
                u32::from(s[3])
            } else {
                u32::from(s[3]) * op / 256
            } as i32;
            for c in 0..3 {
                d[c] = (i32::from(d[c]) + ((i32::from(s[c]) - i32::from(d[c])) * a).div_euclid(256))
                    as u8;
            }
            d[3] = 0;
        }
        PixelMath::MatchClear | PixelMath::MatchKeep => {
            let equal = d[..4] == s[..4];
            if equal == (mode == PixelMath::MatchClear) {
                d[..4].fill(0);
            } else {
                d[..4].copy_from_slice(&s[..4]);
            }
        }
        PixelMath::OpaqueOnAlphaScalar256 | PixelMath::AlphaOnAlphaScalar256 => {
            if mode == PixelMath::OpaqueOnAlphaScalar256 && opacity == 255 {
                d[..3].copy_from_slice(&s[..3]);
                d[3] = 255;
                return;
            }
            let alpha = if mode == PixelMath::OpaqueOnAlphaScalar256 {
                op
            } else if opacity == 255 {
                u32::from(s[3])
            } else {
                u32::from(s[3]) * op / 256
            };
            let [weight, alpha] = scalar_alpha_tables()[(alpha as usize) * 256 + usize::from(d[3])];
            for c in 0..3 {
                d[c] = lerp256(d[c], s[c], weight);
            }
            d[3] = alpha;
        }
        PixelMath::Copy
        | PixelMath::CopyRgb
        | PixelMath::CopyAlpha
        | PixelMath::CopyNonTransparent => {
            if mode == PixelMath::CopyNonTransparent && s[3] == 0 {
                return;
            }
            let channels = match mode {
                PixelMath::CopyRgb => 0..3,
                PixelMath::CopyAlpha => 3..4,
                _ => 0..4,
            };
            for c in channels {
                d[c] = lerp(d[c], s[c], op);
            }
        }
        PixelMath::Mask255 => {
            let a = op * u32::from(s[3]) / 255;
            for c in 0..3 {
                d[c] = lerp(d[c], s[c], a);
            }
            d[3] = (u32::from(d[3]) + (255 - u32::from(d[3])) * a / 255) as u8;
        }
        PixelMath::PremultipliedMask256 => {
            if s[3] == 0 {
                return;
            }
            for c in 0..3 {
                d[c] = (u32::from(s[c]) + ((256 - u32::from(s[3])) * u32::from(d[c]) >> 8)).min(255)
                    as u8;
            }
        }
        PixelMath::SourceOver => {
            let sa = (u32::from(s[3]) * op + 127) / 255;
            if sa == 0 {
                return;
            }
            let da = u32::from(d[3]);
            let alpha_numerator = sa * 255 + da * (255 - sa);
            for c in 0..3 {
                let numerator = u32::from(s[c]) * sa * 255 + u32::from(d[c]) * da * (255 - sa);
                d[c] = ((numerator + alpha_numerator / 2) / alpha_numerator) as u8;
            }
            d[3] = ((alpha_numerator + 127) / 255) as u8;
        }
    }
}
fn clipped(rect: BitmapRect, width: u32, height: u32) -> (i64, i64, i64, i64) {
    let x = i64::from(rect.x);
    let y = i64::from(rect.y);
    (
        x.max(0),
        y.max(0),
        (x + i64::from(rect.width)).min(i64::from(width)),
        (y + i64::from(rect.height)).min(i64::from(height)),
    )
}
impl ImageSurface {
    /// Copy a stored byte channel without premultiplication or colour conversion.
    pub fn copy_channel(
        &self,
        source: &ImageSurface,
        source_channel: u8,
        destination_channels: u8,
        invert: bool,
        check: &dyn Fn() -> Result<()>,
    ) -> Result<Self> {
        self.validate()?;
        source.validate()?;
        ensure!(source_channel < 4 && (1..=15).contains(&destination_channels), "stored channel copy selection");
        ensure!(self.width == source.width && self.height == source.height, "stored channel copy dimensions");
        ensure!(u64::from(self.width) * u64::from(self.height) <= crate::effects::MAX_EFFECT_PIXELS, "stored channel copy pixel budget");
        check()?;
        let mut out = self.clone();
        for (dst, src) in out.rgba.chunks_exact_mut(self.width as usize * 4).zip(source.rgba.chunks_exact(self.width as usize * 4)) {
            check()?;
            for (dst, src) in dst.chunks_exact_mut(4).zip(src.chunks_exact(4)) {
                let value = src[usize::from(source_channel)];
                let value = if invert { 255 - value } else { value };
                for (channel, byte) in dst.iter_mut().enumerate() {
                    if destination_channels & (1 << channel) != 0 { *byte = value; }
                }
            }
        }
        Ok(out)
    }
    /// Replace alpha with one channel of an equally sized engine surface.
    /// Both inputs are validated before any destination pixel is changed.
    pub fn apply_channel_mask(&mut self, mask: &ImageSurface, channel: usize) -> Result<()> {
        self.validate()?;
        mask.validate()?;
        ensure!(
            channel < 4 && self.width == mask.width && self.height == mask.height,
            "channel mask dimensions/channel mismatch"
        );
        for (dst, src) in self.rgba.chunks_exact_mut(4).zip(mask.rgba.chunks_exact(4)) {
            dst[3] = src[channel];
        }
        Ok(())
    }
    pub fn filled(width: u32, height: u32, rgba: [u8; 4]) -> Result<Self> {
        let len = crate::rgba_len(width, height)?;
        let mut pixels = vec![0; len];
        for p in pixels.chunks_exact_mut(4) {
            p.copy_from_slice(&rgba);
        }
        Ok(Self {
            width,
            height,
            rgba: pixels,
        })
    }
    /// Replace all channels in the clipped rectangle, including transparent pixels.
    pub fn fill_rect(&mut self, rect: BitmapRect, rgba: [u8; 4]) -> Result<()> {
        self.validate()?;
        let (x1, y1, x2, y2) = clipped(rect, self.width, self.height);
        for y in y1..y2 {
            for x in x1..x2 {
                let at = ((y * i64::from(self.width) + x) * 4) as usize;
                self.rgba[at..at + 4].copy_from_slice(&rgba);
            }
        }
        Ok(())
    }
    /// Clip source and destination while preserving their original pixel correspondence.
    /// For overlapping self-copies, pass a snapshot of the source surface.
    pub fn blit(&mut self, src: &Self, options: BlitOptions) -> Result<()> {
        blit_rgba8(
            &mut self.rgba,
            [self.width, self.height],
            &src.rgba,
            [src.width, src.height],
            options,
        )
    }

    /// Nearest-neighbor scaling anchored at the untrimmed destination origin.
    /// Sampling outside the source surface leaves destination pixels untouched.
    pub fn stretch_blit(&mut self, src: &Self, options: StretchOptions) -> Result<()> {
        self.validate()?;
        src.validate()?;
        check_mode(options.mode, options.opacity)?;
        let s = options.source_rect;
        let d = options.destination;
        if s.width == 0 || s.height == 0 || d.width == 0 || d.height == 0 {
            return Ok(());
        }
        let (x1, y1, x2, y2) = clipped(d, self.width, self.height);
        for y in y1..y2 {
            let sy = i64::from(s.y)
                + (((y - i64::from(d.y)) as u64 * u64::from(s.height)) / u64::from(d.height))
                    as i64;
            if sy < 0 || sy >= i64::from(src.height) {
                continue;
            }
            for x in x1..x2 {
                let sx = i64::from(s.x)
                    + (((x - i64::from(d.x)) as u64 * u64::from(s.width)) / u64::from(d.width))
                        as i64;
                if sx < 0 || sx >= i64::from(src.width) {
                    continue;
                }
                let at = ((sy * i64::from(src.width) + sx) * 4) as usize;
                let pixel = &src.rgba[at..at + 4];
                if options.color_key.is_some_and(|key| pixel[..3] == key) {
                    continue;
                }
                let target = ((y * i64::from(self.width) + x) * 4) as usize;
                combine(
                    &mut self.rgba[target..target + 4],
                    pixel,
                    options.opacity,
                    options.mode,
                );
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn separate_mask_floors_each_product_and_keeps_destination_alpha() {
        let source = ImageSurface {
            width: 5,
            height: 1,
            rgba: [0, 1, 128, 254, 255]
                .into_iter()
                .flat_map(|a| [255, 255, 255, a])
                .collect(),
        };
        let mut target = ImageSurface::filled(5, 1, [255, 255, 255, 91]).unwrap();
        target
            .blit(
                &source,
                options(
                    BitmapRect::new(0, 0, 5, 1),
                    [0, 0],
                    PixelMath::MaskSeparate256,
                ),
            )
            .unwrap();
        assert_eq!(
            target.rgba,
            [255, 254, 254, 254, 255]
                .into_iter()
                .flat_map(|c| [c, c, c, 91])
                .collect::<Vec<_>>()
        );
        let saved = target.clone();
        let mut invalid = options(
            BitmapRect::new(0, 0, 5, 1),
            [0, 0],
            PixelMath::MaskSeparate256,
        );
        invalid.opacity = 128;
        assert!(target.blit(&source, invalid).is_err());
        assert_eq!(target, saved);
        assert_eq!(
            serde_json::from_str::<PixelMath>("\"mask_separate256\"").unwrap(),
            PixelMath::MaskSeparate256
        );
    }
    #[test]
    fn piecewise_mask_uses_distinct_partial_complement_and_preserves_coverage() {
        let source = ImageSurface {
            width: 3,
            height: 1,
            rgba: vec![1, 1, 1, 0, 1, 1, 1, 128, 1, 1, 1, 255],
        };
        let mut target = ImageSurface::filled(3, 1, [255, 255, 255, 99]).unwrap();
        target
            .blit(
                &source,
                BlitOptions {
                    source_rect: BitmapRect::new(0, 0, 3, 1),
                    destination: [0, 0],
                    opacity: 255,
                    mode: PixelMath::MaskPiecewise256 { weight: 128 },
                    color_key: None,
                },
            )
            .unwrap();
        assert_eq!(
            target.rgba,
            [255, 255, 255, 99, 190, 190, 190, 99, 128, 128, 128, 99]
        );
        assert!(
            target
                .blit(
                    &source,
                    BlitOptions {
                        source_rect: BitmapRect::new(0, 0, 3, 1),
                        destination: [0, 0],
                        opacity: 128,
                        mode: PixelMath::MaskPiecewise256 { weight: 128 },
                        color_key: None
                    }
                )
                .is_err()
        );
    }
    fn options(rect: BitmapRect, destination: [i32; 2], mode: PixelMath) -> BlitOptions {
        BlitOptions {
            source_rect: rect,
            destination,
            opacity: 255,
            mode,
            color_key: None,
        }
    }
    const SCALAR_MODES: [PixelMath; 4] = [
        PixelMath::OpaqueScalar256,
        PixelMath::MaskScalar256,
        PixelMath::OpaqueOnAlphaScalar256,
        PixelMath::AlphaOnAlphaScalar256,
    ];
    // Derived vectors from the unmodified pinned glgen/gengl.pl-generated C,
    // compiled with clang -O2 -fno-fast-math -ffp-contract=off on arm64 macOS.
    // Inputs are self-authored; no upstream implementation or assets are bundled.
    #[test]
    fn scalar_profiles_match_independent_c_endpoint_vectors() {
        let vectors: &[(usize, u8, u8, u8, [u8; 4])] = &[
            (0, 0, 0, 255, [255, 0, 231, 0]),
            (0, 17, 0, 255, [238, 0, 231, 0]),
            (0, 0, 255, 255, [255, 255, 231, 255]),
            (0, 128, 128, 128, [127, 127, 124, 0]),
            (0, 255, 255, 128, [127, 127, 124, 0]),
            (0, 17, 255, 255, [238, 255, 231, 255]),
            (0, 128, 0, 128, [127, 127, 124, 0]),
            (0, 128, 128, 0, [128, 127, 17, 128]),
            (1, 0, 0, 255, [0, 255, 17, 0]),
            (1, 17, 0, 255, [17, 255, 17, 0]),
            (1, 0, 255, 255, [254, 254, 230, 0]),
            (1, 128, 128, 128, [127, 127, 70, 0]),
            (1, 255, 255, 128, [128, 126, 123, 0]),
            (1, 17, 255, 255, [237, 254, 230, 0]),
            (1, 128, 0, 128, [128, 255, 17, 0]),
            (1, 128, 128, 0, [128, 127, 17, 128]),
            (2, 0, 0, 255, [255, 0, 231, 255]),
            (2, 17, 0, 255, [238, 0, 231, 255]),
            (2, 0, 255, 255, [255, 255, 231, 255]),
            (2, 128, 128, 128, [127, 127, 159, 192]),
            (2, 255, 255, 128, [127, 127, 124, 255]),
            (2, 17, 255, 255, [238, 255, 231, 255]),
            (2, 128, 0, 128, [127, 85, 159, 192]),
            (2, 128, 128, 0, [128, 127, 17, 128]),
            (3, 0, 0, 255, [254, 0, 230, 0]),
            (3, 17, 0, 255, [17, 255, 17, 17]),
            (3, 0, 255, 255, [254, 254, 230, 255]),
            (3, 128, 128, 128, [127, 127, 102, 160]),
            (3, 255, 255, 128, [128, 126, 123, 255]),
            (3, 17, 255, 255, [237, 254, 230, 255]),
            (3, 128, 0, 128, [128, 255, 17, 128]),
            (3, 128, 128, 0, [128, 127, 17, 128]),
        ];
        for &(mode, da, sa, opacity, expected) in vectors {
            let mut dest = [da, 255 - sa, 17, da];
            combine(
                &mut dest,
                &[255 - da, sa, 231, sa],
                opacity,
                SCALAR_MODES[mode],
            );
            assert_eq!(
                dest, expected,
                "mode={mode} da={da} sa={sa} opacity={opacity}"
            );
        }
    }
    #[test]
    fn ps_soft_light_matches_the_native_table_and_holds_alpha() {
        // TVPPsTableSoftLight[200][100] = (100/255)^(128/200)*255 truncated = 140.
        assert_eq!(ps_channel(PsBlend::SoftLight, 200, 100), 140);
        assert_eq!(ps_channel(PsBlend::Overlay, 64, 64), 32);
        assert_eq!(ps_channel(PsBlend::ColorDodge, 255, 1), 255);
        let mut d = [100, 100, 100, 77];
        combine(
            &mut d,
            &[200, 200, 200, 255],
            255,
            PixelMath::Ps {
                blend: PsBlend::SoftLight,
                hold_alpha: true,
            },
        );
        assert_eq!(d, [139, 139, 139, 77]);
        let mut d = [100, 100, 100, 77];
        combine(
            &mut d,
            &[200, 200, 200, 255],
            255,
            PixelMath::Ps {
                blend: PsBlend::SoftLight,
                hold_alpha: false,
            },
        );
        assert_eq!(d[3], 0);
    }
    #[test]
    fn ps_arithmetic_modes_follow_the_native_operations() {
        let ps = |blend, hold_alpha, d: [u8; 4], s: [u8; 4], opacity| {
            let mut d = d;
            combine(&mut d, &s, opacity, PixelMath::Ps { blend, hold_alpha });
            d
        };
        // Saturating add/sub, then the TVPPS_ALPHABLEND lerp.
        assert_eq!(
            ps(
                PsBlend::Additive,
                true,
                [200, 10, 0, 9],
                [100, 20, 0, 255],
                255
            ),
            [254, 29, 0, 9]
        );
        assert_eq!(
            ps(
                PsBlend::Subtractive,
                true,
                [200, 10, 0, 9],
                [100, 250, 0, 255],
                255
            ),
            [45, 5, 0, 9]
        );
        assert_eq!(
            ps(
                PsBlend::Multiplicative,
                true,
                [200, 255, 0, 9],
                [128, 255, 9, 255],
                255
            ),
            [100, 254, 0, 9]
        );
        // Every lerp is TVPPS_ALPHABLEND's floor of (f - d) * a / 256.
        assert_eq!(
            ps(
                PsBlend::Screen,
                true,
                [100, 0, 0, 9],
                [100, 200, 0, 255],
                255
            ),
            [160, 199, 0, 9]
        );
        assert_eq!(
            ps(
                PsBlend::Difference,
                true,
                [10, 200, 0, 9],
                [200, 10, 0, 128],
                255
            ),
            [100, 195, 0, 9]
        );
        assert_eq!(
            ps(
                PsBlend::Exclusion,
                true,
                [128, 0, 0, 9],
                [128, 64, 0, 255],
                255
            ),
            [128, 63, 0, 9]
        );
        // Photoshop 5 forms fade the source and do not lerp afterwards.
        assert_eq!(
            ps(
                PsBlend::Difference5,
                false,
                [10, 200, 0, 77],
                [200, 10, 0, 128],
                255
            ),
            [90, 195, 0, 77]
        );
        assert_eq!(
            ps(
                PsBlend::ColorDodge5,
                false,
                [100, 0, 0, 77],
                [0, 0, 0, 255],
                255
            ),
            [100, 0, 0, 0]
        );
        // Without holdAlpha the stored alpha byte is cleared.
        assert_eq!(
            ps(
                PsBlend::Additive,
                false,
                [1, 1, 1, 200],
                [1, 1, 1, 255],
                255
            )[3],
            0
        );
    }
    #[test]
    fn hold_alpha_blend_keeps_destination_alpha() {
        // krkrz TVPAlphaBlend_HDA(_o): rgb d + ((s-d)*sopa >> 8), alpha kept.
        let mut d = [100, 200, 0, 77];
        combine(
            &mut d,
            &[200, 0, 255, 128],
            255,
            PixelMath::MaskHoldAlphaScalar256,
        );
        assert_eq!(d, [150, 100, 127, 77]);
        let mut d = [100, 200, 0, 77];
        combine(
            &mut d,
            &[200, 0, 255, 128],
            128,
            PixelMath::MaskHoldAlphaScalar256,
        );
        assert_eq!(d, [125, 150, 63, 77]);
    }
    #[test]
    fn scalar_alpha_clipping_and_opacity_zero_preserve_other_pixels() {
        let source = ImageSurface::filled(2, 1, [127, 128, 231, 128]).unwrap();
        let mut dest = ImageSurface::filled(3, 1, [128, 127, 17, 128]).unwrap();
        let mut opts = options(
            BitmapRect::new(-1, 0, 4, 1),
            [-1, 0],
            PixelMath::AlphaOnAlphaScalar256,
        );
        opts.opacity = 128;
        dest.blit(&source, opts).unwrap();
        assert_eq!(
            dest.rgba,
            [127, 127, 102, 160, 127, 127, 102, 160, 128, 127, 17, 128]
        );
        let before = dest.clone();
        opts.opacity = 0;
        for mode in SCALAR_MODES {
            opts.mode = mode;
            dest.blit(&source, opts).unwrap();
        }
        assert_eq!(dest, before);
    }
    /// The local oracle is generated independently from the pinned upstream C.
    /// Its header contains both entire tables, followed by four modes times
    /// seven opacities times every source/destination alpha pair, in RGBA order.
    #[test]
    #[ignore = "requires CRYSIRROR_SCALAR_ORACLE from the pinned upstream C oracle"]
    fn scalar_profiles_match_full_external_c_oracle() {
        let data = std::fs::read(std::env::var_os("CRYSIRROR_SCALAR_ORACLE").expect("oracle path"))
            .unwrap();
        assert_eq!(data.len(), 4 + 2 * 65536 + 4 * 7 * 256 * 256 * 4);
        assert_eq!(&data[..4], b"CSO1");
        for (index, &[weight, alpha]) in scalar_alpha_tables().iter().enumerate() {
            assert_eq!(weight, data[4 + index], "weight table index {index}");
            assert_eq!(alpha, data[4 + 65536 + index], "alpha table index {index}");
        }
        let mut offset = 4 + 2 * 65536;
        for mode in SCALAR_MODES {
            for opacity in [0, 1, 2, 127, 128, 254, 255] {
                for da in 0..=255u8 {
                    for sa in 0..=255u8 {
                        let mut dest = [da, 255 - sa, 17, da];
                        combine(&mut dest, &[255 - da, sa, 231, sa], opacity, mode);
                        assert_eq!(
                            dest,
                            data[offset..offset + 4],
                            "{mode:?} da={da} sa={sa} opacity={opacity}"
                        );
                        offset += 4;
                    }
                }
            }
        }
        assert_eq!(offset, data.len());
    }
    #[test]
    fn clipping_keeps_source_destination_correspondence_and_accepts_extreme_rects() {
        let mut src = ImageSurface::filled(3, 1, [0, 0, 0, 255]).unwrap();
        src.rgba = vec![10, 0, 0, 1, 20, 0, 0, 2, 30, 0, 0, 3];
        let mut dst = ImageSurface::filled(3, 1, [99, 0, 0, 77]).unwrap();
        dst.blit(
            &src,
            options(BitmapRect::new(-1, 0, 4, 1), [-1, 0], PixelMath::Copy),
        )
        .unwrap();
        assert_eq!(dst.rgba, src.rgba);
        dst.fill_rect(
            BitmapRect::new(i32::MAX, i32::MIN, u32::MAX, u32::MAX),
            [0; 4],
        )
        .unwrap();
        assert_eq!(dst.rgba, src.rgba);
    }
    #[test]
    fn math_profiles_preserve_their_distinct_alpha_and_rounding() {
        let src = ImageSurface::filled(1, 1, [64, 64, 64, 128]).unwrap();
        let mut premul = ImageSurface::filled(1, 1, [200, 100, 50, 17]).unwrap();
        premul
            .blit(
                &src,
                options(
                    BitmapRect::new(0, 0, 1, 1),
                    [0, 0],
                    PixelMath::PremultipliedMask256,
                ),
            )
            .unwrap();
        assert_eq!(premul.rgba, [164, 114, 89, 17]);
        let mut straight = ImageSurface::filled(1, 1, [200, 100, 50, 17]).unwrap();
        straight
            .blit(
                &src,
                options(BitmapRect::new(0, 0, 1, 1), [0, 0], PixelMath::Mask255),
            )
            .unwrap();
        assert_eq!(straight.rgba, [132, 82, 57, 136]);
        let mut standard = ImageSurface::filled(1, 1, [0, 0, 255, 0]).unwrap();
        standard
            .blit(
                &src,
                options(BitmapRect::new(0, 0, 1, 1), [0, 0], PixelMath::SourceOver),
            )
            .unwrap();
        assert_eq!(standard.rgba, [64, 64, 64, 128]);
        let mut opts = options(
            BitmapRect::new(0, 0, 1, 1),
            [0, 0],
            PixelMath::PremultipliedMask256,
        );
        opts.opacity = 128;
        let before = premul.clone();
        assert!(premul.blit(&src, opts).is_err());
        assert_eq!(premul, before);
    }
    #[test]
    fn copy_alpha_retains_rgb_and_has_independent_opacity_and_clipping() {
        let source = ImageSurface {
            width: 3,
            height: 1,
            rgba: vec![200, 210, 220, 0, 190, 180, 170, 127, 160, 150, 140, 255],
        };
        for opacity in [0u8, 1, 127, 128, 254, 255] {
            let mut target = ImageSurface::filled(2, 1, [9, 19, 29, 61]).unwrap();
            target
                .blit(
                    &source,
                    BlitOptions {
                        source_rect: BitmapRect::new(0, 0, 3, 1),
                        destination: [-1, 0],
                        opacity,
                        mode: PixelMath::CopyAlpha,
                        color_key: None,
                    },
                )
                .unwrap();
            for (index, source_alpha) in [127u32, 255].into_iter().enumerate() {
                let alpha =
                    ((61 * (255 - u32::from(opacity)) + source_alpha * u32::from(opacity) + 127)
                        / 255) as u8;
                assert_eq!(&target.rgba[index * 4..index * 4 + 4], &[9, 19, 29, alpha]);
            }
        }
    }
    #[test]
    fn nearest_clipping_preserves_phase_and_color_key_preserves_alpha() {
        let src = ImageSurface {
            width: 3,
            height: 1,
            rgba: vec![10, 0, 0, 1, 20, 0, 0, 2, 30, 0, 0, 3],
        };
        let mut dst = ImageSurface::filled(3, 1, [99, 0, 0, 77]).unwrap();
        dst.stretch_blit(
            &src,
            StretchOptions {
                source_rect: BitmapRect::new(0, 0, 3, 1),
                destination: BitmapRect::new(-1, 0, 4, 1),
                opacity: 255,
                mode: PixelMath::CopyRgb,
                sampling: Sampling::Nearest,
                color_key: Some([20, 0, 0]),
            },
        )
        .unwrap();
        assert_eq!(dst.rgba, vec![10, 0, 0, 77, 99, 0, 0, 77, 30, 0, 0, 77]);
    }
    #[test]
    fn nontransparent_copy_uses_alpha_as_a_selector() {
        let src = ImageSurface {
            width: 2,
            height: 1,
            rgba: vec![99, 88, 77, 0, 90, 80, 70, 1],
        };
        let mut dst = ImageSurface::filled(2, 1, [1, 2, 3, 255]).unwrap();
        dst.blit(
            &src,
            options(
                BitmapRect::new(0, 0, 2, 1),
                [0, 0],
                PixelMath::CopyNonTransparent,
            ),
        )
        .unwrap();
        assert_eq!(dst.rgba, [1, 2, 3, 255, 90, 80, 70, 1]);
    }
    #[test]
    fn invalid_surfaces_fail_before_mutation() {
        let mut dst = ImageSurface::filled(1, 1, [1, 2, 3, 4]).unwrap();
        let src = ImageSurface {
            width: 1,
            height: 1,
            rgba: vec![],
        };
        let before = dst.clone();
        assert!(
            dst.blit(
                &src,
                options(BitmapRect::new(0, 0, 1, 1), [0, 0], PixelMath::Copy)
            )
            .is_err()
        );
        assert_eq!(dst, before);
        assert!(ImageSurface::filled(0, 1, [0; 4]).is_err());
    }
}

/// Borrowed, checked RGBA blit. Preserves source/destination coordinates while
/// clipping, and uses the same blend semantics as `ImageSurface::blit`.
/// The borrow contract requires distinct source and destination allocations.
pub fn blit_rgba8(
    destination: &mut [u8],
    size: [u32; 2],
    source: &[u8],
    source_size: [u32; 2],
    options: BlitOptions,
) -> Result<()> {
    visit_blit_rgba8(
        destination,
        size,
        source,
        source_size,
        options,
        &|| Ok(()),
        &mut |d, s| combine(d, s, options.opacity, options.mode),
    )
}
/// Common checked pixel correspondence, shared by every stored bitmap blend.
#[allow(clippy::too_many_arguments)]
pub(crate) fn visit_blit_rgba8(
    destination: &mut [u8],
    size: [u32; 2],
    source: &[u8],
    source_size: [u32; 2],
    options: BlitOptions,
    check: &dyn Fn() -> Result<()>,
    pixel_op: &mut dyn FnMut(&mut [u8], &[u8]),
) -> Result<()> {
    ensure!(
        crate::rgba_len(size[0], size[1])? == destination.len(),
        "destination pixel length mismatch"
    );
    ensure!(
        crate::rgba_len(source_size[0], source_size[1])? == source.len(),
        "source pixel length mismatch"
    );
    check_mode(options.mode, options.opacity)?;
    let r = options.source_rect;
    let (dx, dy) = (
        i64::from(options.destination[0]),
        i64::from(options.destination[1]),
    );
    let (sx, sy) = (i64::from(r.x), i64::from(r.y));
    let x1 = 0.max(-sx).max(-dx);
    let y1 = 0.max(-sy).max(-dy);
    let x2 = i64::from(r.width)
        .min(i64::from(source_size[0]) - sx)
        .min(i64::from(size[0]) - dx);
    let y2 = i64::from(r.height)
        .min(i64::from(source_size[1]) - sy)
        .min(i64::from(size[1]) - dy);
    check()?;
    for y in y1..y2 {
        check()?;
        for x in x1..x2 {
            let s = (((sy + y) * i64::from(source_size[0]) + sx + x) * 4) as usize;
            let d = (((dy + y) * i64::from(size[0]) + dx + x) * 4) as usize;
            let pixel = &source[s..s + 4];
            if options.color_key.is_some_and(|key| pixel[..3] == key) {
                continue;
            }
            pixel_op(&mut destination[d..d + 4], pixel);
        }
    }
    Ok(())
}
