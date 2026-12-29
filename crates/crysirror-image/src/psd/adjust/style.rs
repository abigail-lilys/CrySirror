// SPDX-License-Identifier: MPL-2.0
//! Pixel layer effects in libpsd effects.c, drop_shadow.c, inner_shadow.c,
//! outer_glow.c, inner_glow.c and color_overlay.c at a2b1f666. Legacy field
//! sizes also follow psd-tools fe4cf82a psd.effects_layer. Blur approximates
//! the native coverage curve with three separable passes.
use super::*;
use crate::layer_blend;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Kind {
    Drop,
    OuterGlow,
    InnerShadow,
    InnerGlow,
    Pattern,
    Overlay,
    Bevel,
}
#[derive(Clone, Debug)]
struct Effect {
    kind: Kind,
    mode: BlendMode,
    color: [u8; 3],
    opacity: u8,
    radius: u32,
    spread: u32,
    distance: i32,
    angle: Option<i32>,
    knock_out: bool,
    pattern: Option<pattern::Pattern>,
    bevel: Option<Bevel>,
}
#[derive(Clone, Debug, Default)]
pub(in crate::psd) struct Styles {
    modern: bool,
    effects: Vec<Effect>,
}
pub(in crate::psd) fn mode(d: &Descriptor, key: &str, default: BlendMode) -> Result<BlendMode> {
    let Some(Item::Enum(name)) = d.get(key) else {
        return Ok(default);
    };
    use BlendMode::*;
    Ok(match name.as_str() {
        "Nrml" | "normal" => Normal,
        "Mltp" | "multiply" => Multiply,
        "Scrn" | "screen" => Screen,
        "Ovrl" | "overlay" => Overlay,
        "SftL" | "softLight" => SoftLight,
        "HrdL" | "hardLight" => HardLight,
        "Drkn" | "darken" => Darken,
        "Lghn" | "lighten" => Lighten,
        "CBrn" | "colorBurn" => ColorBurn,
        "CDdg" | "colorDodge" => ColorDodge,
        "linearBurn" => LinearBurn,
        "linearDodge" => LinearDodge,
        "Dfrn" | "difference" => Difference,
        "Xclu" | "exclusion" => Exclusion,
        "H   " | "hue" => Hue,
        "Strt" | "saturation" => Saturation,
        "Clr " | "color" => Color,
        "Lmns" | "luminosity" => Luminosity,
        _ => bail!("unsupported PSD style blend {name}"),
    })
}
#[derive(Clone, Debug)]
struct Bevel {
    style: u8,
    depth: f64,
    altitude: i32,
    shadow: [u8; 3],
    mode: BlendMode,
    opacity: u8,
    texture: f64,
}
impl Bevel {
    fn modern(d: &Descriptor) -> Result<Effect> {
        let number = |k: &str, default| d.get(k).and_then(Item::int).unwrap_or(default);
        let flag = |k: &str, default| d.get(k).and_then(Item::boolean).unwrap_or(default);
        let opacity = |k| ((number(k, 75).clamp(0, 100) * 255 + 50) / 100) as u8;
        let style = match d.get("bvlS") {
            Some(Item::Enum(v)) => match v.as_str() {
                "OtrB" | "outerBevel" => 1,
                "Embs" | "emboss" => 3,
                "PlEb" | "pillowEmboss" => 4,
                "strokeEmboss" => 5,
                _ => 2,
            },
            _ => 2,
        };
        let direction = if matches!(d.get("bvlD"),Some(Item::Enum(v)) if v=="Out " || v=="out") {
            -1.
        } else {
            1.
        };
        let texture = if flag("InvT", false) { -1. } else { 1. }
            * f64::from(number("textureDepth", 100).clamp(-1000, 1000))
            / 100.;
        let pattern = if flag("useTexture", false) {
            Some(pattern::Pattern::read(d)?)
        } else {
            None
        };
        Ok(Effect {
            kind: Kind::Bevel,
            mode: mode(d, "hglM", BlendMode::Screen)?,
            color: color::rgb_field(d, "hglC").unwrap_or([255; 3]),
            opacity: opacity("hglO"),
            radius: number("blur", 5).max(0) as u32 + number("Sftn", 0).clamp(0, 64) as u32,
            spread: 0,
            distance: 0,
            angle: (!flag("uglg", true)).then(|| number("lagl", 120)),
            knock_out: true,
            pattern,
            bevel: Some(Bevel {
                style,
                depth: direction * f64::from(number("srgR", 100).clamp(0, 1000)) / 100.,
                altitude: number("Lald", 30),
                shadow: color::rgb_field(d, "sdwC").unwrap_or([0; 3]),
                mode: mode(d, "sdwM", BlendMode::Multiply)?,
                opacity: opacity("sdwO"),
                texture,
            }),
        })
    }

    fn legacy(c: &mut Cursor<'_>) -> Result<Option<Effect>> {
        let fixed = |n: i32| {
            if n.unsigned_abs() >= 65536 {
                n >> 16
            } else {
                n
            }
        };
        let angle = fixed(c.i32()?);
        let depth = fixed(c.i32()?).clamp(0, 1000);
        let radius = fixed(c.i32()?).max(0) as u32;
        let blend = |c: &mut Cursor<'_>| -> Result<BlendMode> {
            ensure!(&c.key()? == b"8BIM", "PSD bevel blend");
            let m = BlendMode::from_key(c.key()?);
            ensure!(
                !matches!(
                    m,
                    BlendMode::Invalid | BlendMode::PassThrough | BlendMode::Dissolve
                ),
                "PSD bevel mode"
            );
            Ok(m)
        };
        let (mode, shadow_mode) = (blend(c)?, blend(c)?);
        let color = color::space_color(c)?.context("PSD highlight")?;
        let shadow = color::space_color(c)?.context("PSD shadow")?;
        let (style, opacity, shade) = (c.u8()?, c.u8()?, c.u8()?);
        if c.u8()? == 0 {
            return Ok(None);
        }
        let global = c.u8()? != 0;
        let direction = if c.u8()? == 0 { 1. } else { -1. };
        Ok(Some(Effect {
            kind: Kind::Bevel,
            color,
            mode,
            opacity,
            radius,
            spread: 0,
            distance: 0,
            angle: (!global).then_some(angle),
            knock_out: true,
            pattern: None,
            bevel: Some(Bevel {
                style,
                depth: direction * f64::from(depth) / 100.,
                altitude: 30,
                shadow,
                mode: shadow_mode,
                opacity: shade,
                texture: 0.,
            }),
        }))
    }
}

impl Styles {
    pub(in crate::psd) fn read(&mut self, key: &[u8; 4], body: &[u8]) {
        let modern = key != b"lrFX";
        if !modern && self.modern {
            return;
        }
        let mut c = Cursor::new(body, 0);
        let parsed = if modern {
            Self::objects(&mut c)
        } else {
            Self::legacy(&mut c)
        };
        // Photoshop often writes both records. Never apply a style twice.
        // Unsupported descriptor encodings can still use their legacy record.
        if let Ok(mut effects) = parsed {
            effects.sort_by_key(|e| e.kind);
            *self = Self { modern, effects };
        }
    }
    fn objects(c: &mut Cursor<'_>) -> Result<Vec<Effect>> {
        ensure!(
            c.u32()? <= 1 && c.u32()? == 16,
            "PSD effect descriptor version"
        );
        let root = descriptor(c)?;
        if root.get("masterFXSwitch").and_then(Item::boolean) == Some(false) {
            return Ok(vec![]);
        }
        let mut out = vec![];
        for (name, value) in &root.items {
            let kind = match name.as_str() {
                "DrSh" | "dropShadowMulti" => Kind::Drop,
                "IrSh" | "innerShadowMulti" => Kind::InnerShadow,
                "OrGl" => Kind::OuterGlow,
                "IrGl" => Kind::InnerGlow,
                "ebbl" => Kind::Bevel,
                "patternFill" | "patternFillMulti" => Kind::Pattern,
                "SoFi" | "solidFillMulti" => Kind::Overlay,
                _ => continue,
            };
            let list = if let Item::List(items) = value {
                items.as_slice()
            } else {
                std::slice::from_ref(value)
            };
            for entry in list {
                let Item::Object(d) = entry else { continue };
                let flag = |k: &str, default| d.get(k).and_then(Item::boolean).unwrap_or(default);
                if !flag("enab", true) || !flag("present", true) {
                    continue;
                }
                ensure!(out.len() < 32, "PSD layer effect limit");
                let int = |k: &str, default| d.get(k).and_then(Item::int).unwrap_or(default);
                if kind == Kind::Bevel {
                    out.push(Bevel::modern(d)?);
                    continue;
                }
                let pattern = if kind == Kind::Pattern {
                    Some(pattern::Pattern::read(d)?)
                } else {
                    None
                };
                let shadow = matches!(kind, Kind::Drop | Kind::InnerShadow);
                let default = if shadow {
                    BlendMode::Multiply
                } else if matches!(kind, Kind::Overlay | Kind::Pattern) {
                    BlendMode::Normal
                } else {
                    BlendMode::Screen
                };
                out.push(Effect {
                    kind,
                    mode: mode(d, "Md  ", default)?,
                    pattern,
                    bevel: None,
                    color: if kind == Kind::Pattern {
                        [0; 3]
                    } else {
                        color::rgb_field(d, "Clr ").context("PSD RGB layer effect")?
                    },
                    opacity: ((int("Opct", 100).clamp(0, 100) * 255 + 50) / 100) as u8,
                    radius: if matches!(kind, Kind::Overlay | Kind::Pattern) {
                        0
                    } else {
                        int("blur", 5).max(0) as u32
                    },
                    spread: int("Ckmt", 0).clamp(0, 100) as u32,
                    distance: if shadow { int("Dstn", 5) } else { 0 },
                    angle: (!flag("uglg", true)).then(|| int("lagl", 120)),
                    knock_out: flag("layerConceals", true),
                });
            }
        }
        Ok(out)
    }
    fn legacy(c: &mut Cursor<'_>) -> Result<Vec<Effect>> {
        ensure!(c.u16()? == 0, "PSD legacy effect version");
        let count = c.u16()?;
        ensure!(count <= 32, "PSD layer effect count");
        let mut out = vec![];
        for _ in 0..count {
            ensure!(&c.key()? == b"8BIM", "PSD effect signature");
            let tag = c.key()?;
            let len = c.u32()? as usize;
            let mut r = Cursor::new(c.take(len)?, 0);
            let version = r.u32()?;
            let kind = match &tag {
                b"cmnS" => {
                    if r.u8()? == 0 {
                        return Ok(vec![]);
                    }
                    continue;
                }
                b"dsdw" => Kind::Drop,
                b"isdw" => Kind::InnerShadow,
                b"oglw" => Kind::OuterGlow,
                b"iglw" => Kind::InnerGlow,
                b"bevl" if matches!(version, 0 | 2) => {
                    if let Some(effect) = Bevel::legacy(&mut r)? {
                        out.push(effect)
                    }
                    continue;
                }
                b"sofi" => Kind::Overlay,
                _ => continue,
            };
            if !matches!(version, 0 | 2) {
                continue;
            }
            let shadow = matches!(kind, Kind::Drop | Kind::InnerShadow);
            let overlay = kind == Kind::Overlay;
            let fixed = |n: u32| if n >= 65536 { n >> 16 } else { n };
            let (radius, spread) = if overlay {
                (0, 0)
            } else {
                (fixed(r.u32()?), fixed(r.u32()?).min(100))
            };
            let (angle, distance) = if shadow {
                (r.i32()?, fixed(r.u32()?) as i32)
            } else {
                (0, 0)
            };
            let mut rgb = if overlay {
                None
            } else {
                color::space_color(&mut r)?
            };
            ensure!(&r.key()? == b"8BIM", "PSD effect blend signature");
            let mode = BlendMode::from_key(r.key()?);
            let (enabled, global, opacity) = if overlay {
                rgb = color::space_color(&mut r)?;
                let opacity = r.u8()?;
                (r.u8()? != 0, false, opacity)
            } else {
                (r.u8()? != 0, shadow && r.u8()? != 0, r.u8()?)
            };
            if !enabled {
                continue;
            }
            ensure!(
                !matches!(
                    mode,
                    BlendMode::Invalid | BlendMode::PassThrough | BlendMode::Dissolve
                ),
                "PSD effect blend"
            );
            out.push(Effect {
                kind,
                mode,
                color: rgb.context("PSD RGB effect")?,
                opacity,
                radius,
                spread,
                distance,
                angle: (!global).then_some(angle),
                knock_out: true,
                bevel: None,
                pattern: None,
            });
        }
        Ok(out)
    }
    pub(super) fn enabled(&self) -> bool {
        !self.effects.is_empty()
    }

    // Outer effects composite into the backdrop before the surface. Inner
    // effects operate on the unassociated RGB under its original silhouette.
    pub(super) fn paint(
        &self,
        rect: &Rect,
        source: &mut [u8],
        area: [u32; 4],
        dst: &mut [u8],
        layer: &Layer,
        clip: &[u8],
        doc: &Document,
        budget: &mut u64,
    ) -> Result<()> {
        if source.is_empty() {
            return Ok(());
        }
        let [x, y, w, h] = area;
        let (sw, sh) = (rect.width() as usize, rect.height() as usize);
        let mut fill = vec![layer.fill_opacity; sw * sh];
        for effect in &self.effects {
            if effect.opacity == 0 && effect.bevel.is_none() {
                continue;
            }
            let inner = matches!(
                effect.kind,
                Kind::InnerShadow | Kind::InnerGlow | Kind::Overlay
            );
            let tile = effect
                .pattern
                .as_ref()
                .map(|p| p.resolve(doc, rect, budget))
                .transpose()?;
            if effect.kind == Kind::Pattern {
                let tile = tile.context("PSD overlay tile")?;
                *budget = budget
                    .checked_sub((sw * sh) as u64)
                    .context("PSD overlay budget")?;
                for (i, p) in source.chunks_exact_mut(4).enumerate() {
                    if p[3] == 0 {
                        continue;
                    }
                    let rgba = tile.sample(
                        i64::from(rect.left) + (i % sw) as i64,
                        i64::from(rect.top) + (i / sw) as i64,
                    );
                    let a = (u32::from(rgba[3]) * u32::from(effect.opacity) + 127) / 255;
                    let original = p[3];
                    p[3] = fill[i];
                    layer_blend::over(p, &rgba, a, effect.mode);
                    fill[i] = p[3];
                    p[3] = original;
                }
                continue;
            }
            let reach = effect.radius;
            ensure!(
                reach <= 512 && effect.distance.unsigned_abs() <= 32768,
                "PSD layer effect extent"
            );
            let theta = (effect.angle.unwrap_or(doc.global_angle) as f64).to_radians();
            let dx = -(effect.distance as f64 * theta.cos()).round() as i64;
            let dy = (effect.distance as f64 * theta.sin()).round() as i64;
            let pad = reach as usize + 1;
            let (bw, bh) = (sw + 2 * pad, sh + 2 * pad);
            let cost = bw as u64 * bh as u64;
            ensure!(cost <= 16 << 20, "PSD layer effect surface");
            *budget = budget
                .checked_sub(cost)
                .context("PSD layer effect budget")?;
            let mut alpha = vec![0; bw * bh * 4];
            for (i, p) in source.chunks_exact(4).enumerate() {
                alpha[((i / sw + pad) * bw + i % sw + pad) * 4 + 3] = p[3];
            }
            if reach > 0 {
                let mut temp = vec![0; alpha.len()];
                for pass in 0..3 {
                    let r = ((reach + pass) / 3) as i32;
                    if r != 0 {
                        crate::fixed_raster::linear_blur(&alpha, &mut temp, bw, bh, r, false)?;
                        crate::fixed_raster::linear_blur(&temp, &mut alpha, bw, bh, r, true)?;
                    }
                }
            }
            let sample = |u: i64, v: i64| {
                let (a, b) = (u - dx + pad as i64, v - dy + pad as i64);
                if a < 0 || b < 0 || a >= bw as i64 || b >= bh as i64 {
                    0u32
                } else {
                    u32::from(alpha[(b as usize * bw + a as usize) * 4 + 3])
                }
            };
            let strength = |a: u32| {
                ((a * 100 / (100 - effect.spread).max(1)).min(255) * u32::from(effect.opacity)
                    + 127)
                    / 255
            };
            if let Some(bevel) = &effect.bevel {
                let altitude = effect
                    .angle
                    .map_or(doc.global_altitude, |_| bevel.altitude)
                    .clamp(0, 90);
                let light =
                    (altitude as f64).to_radians().cos() * bevel.depth * reach.max(1) as f64;
                let (left, top) = (i64::from(rect.left), i64::from(rect.top));
                let relief = |u: i64, v: i64| {
                    let texture = tile.as_ref().map_or(0., |t| {
                        let [r, g, b, a] = t.sample(left + u, top + v);
                        let value =
                            (0.299 * f64::from(r) + 0.587 * f64::from(g) + 0.114 * f64::from(b)
                                - 127.5)
                                * f64::from(a)
                                / 255.;
                        value * bevel.texture
                    });
                    f64::from(sample(u, v)) * (1. + texture / 255.)
                };
                let (sin, cos) = theta.sin_cos();
                // Light falls on the silhouette's outward normal. Inner and
                // outer relief use the same height field in layer coordinates.
                for v in -(pad as i64)..sh as i64 + pad as i64 {
                    for u in -(pad as i64)..sw as i64 + pad as i64 {
                        let local = (0..sw as i64).contains(&u) && (0..sh as i64).contains(&v);
                        let idx = if local {
                            v as usize * sw + u as usize
                        } else {
                            0
                        };
                        let coverage = if local {
                            u32::from(source[4 * idx + 3])
                        } else {
                            0
                        };
                        let slope = -((relief(u + 1, v) - relief(u - 1, v)) * cos
                            - (relief(u, v + 1) - relief(u, v - 1)) * sin)
                            * light;
                        let shade = |level: f64| {
                            let (rgb, mode, opacity) = if level > 0. {
                                (effect.color, effect.mode, effect.opacity)
                            } else {
                                (bevel.shadow, bevel.mode, bevel.opacity)
                            };
                            (
                                rgb,
                                mode,
                                (level.abs().min(255.) * f64::from(opacity) / 255.).round() as u32,
                            )
                        };
                        if coverage > 0 && bevel.style != 1 {
                            let (rgb, mode, a) = shade(slope);
                            let p = &mut source[4 * idx..4 * idx + 4];
                            p[3] = fill[idx];
                            layer_blend::over(p, &rgb, a, mode);
                            fill[idx] = p[3];
                            p[3] = coverage as u8;
                        }
                        let (col, row) = (u + left - i64::from(x), v + top - i64::from(y));
                        if bevel.style != 2
                            && coverage < 255
                            && (0..w as i64).contains(&col)
                            && (0..h as i64).contains(&row)
                        {
                            let (rgb, mode, mut a) =
                                shade(if bevel.style == 4 { -slope } else { slope });
                            let j = row as usize * w as usize + col as usize;
                            a = (a * (255 - coverage) + 127) / 255;
                            if layer.clipping != 0 {
                                a = (a * u32::from(clip[j]) + 127) / 255;
                            }
                            a = (a * u32::from(layer.opacity) + 127) / 255;
                            layer_blend::over(&mut dst[4 * j..4 * j + 4], &rgb, a, mode);
                        }
                    }
                }
            } else if inner {
                for (i, p) in source.chunks_exact_mut(4).enumerate() {
                    if p[3] == 0 {
                        continue;
                    }
                    let a = if effect.kind == Kind::Overlay {
                        255
                    } else {
                        255 - sample((i % sw) as i64, (i / sw) as i64)
                    };
                    let original = p[3];
                    p[3] = fill[i];
                    layer_blend::over(p, &effect.color, strength(a), effect.mode);
                    fill[i] = p[3];
                    p[3] = original;
                }
            } else {
                let left = i64::from(rect.left);
                let top = i64::from(rect.top);
                let sx = left + dx - pad as i64;
                let sy = top + dy - pad as i64;
                for row in sy.max(y.into())..(sy + bh as i64).min((y + h).into()) {
                    for col in sx.max(x.into())..(sx + bw as i64).min((x + w).into()) {
                        let i =
                            (row as usize - y as usize) * w as usize + col as usize - x as usize;
                        let (u, v) = (col - left, row - top);
                        let mut a = strength(sample(u, v));
                        if effect.knock_out && u >= 0 && v >= 0 && u < sw as i64 && v < sh as i64 {
                            let original = source[(v as usize * sw + u as usize) * 4 + 3];
                            a = (a * (255 - u32::from(original)) + 127) / 255;
                        }
                        if layer.clipping != 0 {
                            a = (a * u32::from(clip[i]) + 127) / 255;
                        }
                        a = (a * u32::from(layer.opacity) + 127) / 255;
                        layer_blend::over(
                            &mut dst[i * 4..i * 4 + 4],
                            &effect.color,
                            a,
                            effect.mode,
                        );
                    }
                }
            }
        }
        for (p, f) in source.chunks_exact_mut(4).zip(fill) {
            p[3] = ((u16::from(p[3]) * u16::from(f) + 127) / 255) as u8;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn legacy_effects_respect_masks_crop_origin_and_zero_fill() -> Result<()> {
        let mut doc = Document::parse(crate::psd::tests::fixture())?;
        doc.merged = None;
        let layer = &mut doc.layers[0];
        layer.opacity = 255;
        layer.fill_opacity = 0;
        layer.blend_mode = BlendMode::Normal;
        // Opaque red color overlay and a hard blue shadow one pixel left.
        let mut body = vec![0, 0, 0, 2];
        let mut overlay = 2u32.to_be_bytes().to_vec();
        overlay.extend(b"8BIMnorm");
        overlay.extend([0, 0, 255, 255, 0, 0, 0, 0, 0, 0, 255, 1]);
        overlay.extend([0; 10]);
        let mut shadow = vec![0; 16];
        shadow.extend(1u32.to_be_bytes());
        shadow.extend([0, 0, 0, 0, 0, 0, 255, 255, 0, 0]);
        shadow.extend(b"8BIMnorm");
        shadow.extend([1, 0, 255]);
        for (tag, record) in [(b"sofi", overlay), (b"dsdw", shadow)] {
            body.extend(b"8BIM");
            body.extend(tag);
            body.extend((record.len() as u32).to_be_bytes());
            body.extend(record);
        }
        layer_info(layer, b"lrFX", &body)?;
        let row = doc.composite_region([0, 0, 4, 1])?.unwrap();
        assert_eq!(&row[..8], &[0, 0, 255, 255, 255, 0, 0, 255]);
        assert_eq!(&row[8..], &[0; 8]);
        assert_eq!(doc.composite_region([0, 0, 1, 1])?.unwrap(), row[..4]);
        Ok(())
    }
}
