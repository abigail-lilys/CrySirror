// Copyright (c) 2026 CrySirror contributors.
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. A copy is available at https://mozilla.org/MPL/2.0/.
//! Appearance entries: createBrush / Appearance::addPen argument conversion
//! (LayerExDraw.cpp) onto shared vector brushes and strokes.
use super::{Img, err, finite, has, is_array, list, point, points, reals, rect_arg};
use crate::natives::{Rt, object_arg, unsupported};
use crysirror_core::vector_scene::{
    VectorBrush, VectorEndCap, VectorLineCap, VectorLineJoin, VectorSpread, VectorStroke, VectorWrap,
};
use crysirror_runtime::vector::{self, IDENTITY};
use crysirror_tjs2::{Result, runtime::Variant};

#[derive(Clone)]
pub(crate) struct Fill {
    pub brush: VectorBrush,
    pub texture: Option<Img>,
}
#[derive(Clone)]
pub(crate) struct Pen {
    pub stroke: VectorStroke,
    pub texture: Option<Img>,
}
#[derive(Clone)]
pub(crate) enum Paint {
    Fill(Fill),
    Pen(Pen),
}
#[derive(Clone)]
pub(crate) struct Info {
    pub offset: [f32; 2],
    pub paint: Paint,
}
impl Info {
    pub fn texture(&self) -> Option<&Img> {
        match &self.paint {
            Paint::Fill(f) => f.texture.as_ref(),
            Paint::Pen(p) => p.texture.as_ref(),
        }
    }
}
fn int(rt: &Rt, h: crysirror_tjs2::runtime::ObjectHandle, name: &str, default: i64) -> Result<i64> {
    match has(rt, h, name) {
        Some(v) => v.to_integer(),
        None => Ok(default),
    }
}
fn wrap(mode: i64) -> Result<VectorWrap> {
    Ok(match mode {
        0 => VectorWrap::Tile,
        1 => VectorWrap::TileFlipX,
        2 => VectorWrap::TileFlipY,
        3 => VectorWrap::TileFlipXy,
        4 => VectorWrap::Clamp,
        _ => return Err(err("invalid WrapMode")),
    })
}
/// GDI+ SetBlend/SetInterpolationColors require at least two entries from
/// position 0 to 1; anything else is InvalidParameter and is ignored.
fn valid_positions(p: &[f32]) -> bool {
    p.len() >= 2 && p[0] == 0. && p[p.len() - 1] == 1. && p.windows(2).all(|w| w[0] <= w[1])
}
#[derive(Default)]
struct Common {
    blend: Vec<[f32; 2]>,
    gamma: bool,
    preset: Option<(Vec<[u8; 4]>, Vec<f32>)>,
}
/// commonBrushParameter (blend, bell/triangular shapes, gamma, preset
/// colours), applied in the original order: a later call replaces the curve.
fn common(rt: &Rt, h: crysirror_tjs2::runtime::ObjectHandle) -> Result<Common> {
    let mut out = Common::default();
    if let Some(v) = has(rt, h, "blend") {
        let (factors, positions) = if is_array(rt, &v) {
            let l = list(rt, &v);
            (l.first().map(|v| reals(rt, v)).transpose()?.unwrap_or_default(), l.get(1).map(|v| reals(rt, v)).transpose()?.unwrap_or_default())
        } else {
            let b = object_arg(&v).unwrap();
            (reals(rt, &rt.object_member(b, "blendFactors"))?, reals(rt, &rt.object_member(b, "blendPositions"))?)
        };
        let n = factors.len().min(positions.len());
        if valid_positions(&positions[..n]) {
            out.blend = (0..n).map(|i| [positions[i], factors[i]]).collect();
            out.preset = None;
        }
    }
    for (key, bell) in [("blendBellShape", true), ("blendTriangularShape", false)] {
        if let Some(v) = has(rt, h, key) {
            // The dictionary form reads focus/scale from the brush itself.
            let (focus, scale) = if is_array(rt, &v) {
                let l = list(rt, &v);
                (finite(l.first().map_or(Ok(0.), Variant::to_real)?)?, finite(l.get(1).map_or(Ok(0.), Variant::to_real)?)?)
            } else {
                (finite(rt.object_member(h, "focus").to_real()?)?, finite(rt.object_member(h, "scale").to_real()?)?)
            };
            if (0.0..=1.0).contains(&focus) && (0.0..=1.0).contains(&scale) {
                out.blend = if bell { vector::bell_blend(focus, scale) } else { vector::triangular_blend(focus, scale) };
                out.preset = None;
            }
        }
    }
    if let Some(v) = has(rt, h, "useGammaCorrection") {
        out.gamma = v.is_truthy();
    }
    if let Some(v) = has(rt, h, "interpolationColors") {
        let (colors, positions) = if is_array(rt, &v) {
            let l = list(rt, &v);
            (l.first().map(|v| list(rt, v)).unwrap_or_default(), l.get(1).map(|v| reals(rt, v)).transpose()?.unwrap_or_default())
        } else {
            let b = object_arg(&v).unwrap();
            (list(rt, &rt.object_member(b, "presetColors")), reals(rt, &rt.object_member(b, "blendPositions"))?)
        };
        let colors = colors.iter().map(|c| c.to_integer().map(super::color)).collect::<Result<Vec<_>>>()?;
        let n = colors.len().min(positions.len());
        if valid_positions(&positions[..n]) {
            out.preset = Some((colors[..n].to_vec(), positions[..n].to_vec()));
            out.blend.clear();
        }
    }
    Ok(out)
}
fn spread(mode: i64) -> VectorSpread {
    match mode {
        1..=3 => VectorSpread::Reflect,
        _ => VectorSpread::Repeat,
    }
}
/// createBrush: an ARGB number or a brush dictionary.
pub(crate) fn brush(rt: &mut Rt, v: &Variant) -> Result<Fill> {
    let Some(h) = object_arg(v) else {
        return Ok(Fill { brush: VectorBrush::Solid { color: super::color(v.to_integer()?) }, texture: None });
    };
    let plain = |brush| Ok(Fill { brush, texture: None });
    match int(rt, h, "type", 0)? {
        0 => plain(VectorBrush::Solid { color: super::color(int(rt, h, "color", 0xffff_ffff)?) }),
        1 => {
            let style = crysirror_image::hatch::hatch_style(int(rt, h, "hatchStyle", 0)?)
                .ok_or_else(|| err("invalid GDI+ HatchStyle"))?;
            plain(VectorBrush::Hatch {
                style,
                fore: super::color(int(rt, h, "foreColor", 0xffff_ffff)?),
                back: super::color(int(rt, h, "backColor", 0xff00_0000)?),
            })
        }
        2 => {
            let name = rt.object_member(h, "image").to_tjs_string()?;
            let img = super::load_image(rt, &name)?;
            let source = match has(rt, h, "dstRect") {
                Some(r) => rect_arg(rt, &r)?,
                None => [0., 0., img.size[0] as f32, img.size[1] as f32],
            };
            // TextureBrush keeps the sub-image inside the bitmap.
            let [x, y, w, ht] = source;
            if x < 0. || y < 0. || w < 1. || ht < 1. || x + w > img.size[0] as f32 || y + ht > img.size[1] as f32 {
                return Err(err("TextureBrush rectangle is outside the image"));
            }
            Ok(Fill {
                brush: VectorBrush::Texture { id: 0, source, wrap: wrap(int(rt, h, "wrapMode", 0)?)?, transform: IDENTITY, smoothing: true },
                texture: Some(img),
            })
        }
        3 => {
            let pts = match has(rt, h, "points") {
                Some(p) => points(rt, &p)?,
                None => vec![],
            };
            if pts.is_empty() {
                return Err(err("must set poins"));
            }
            if pts.len() < 2 {
                return Err(err("PathGradientBrush needs at least two points"));
            }
            let wrap_mode = wrap(int(rt, h, "wrapMode", 0)?)?;
            let c = common(rt, h)?;
            let n = pts.len() as f32;
            let mut center = [pts.iter().map(|p| p[0]).sum::<f32>() / n, pts.iter().map(|p| p[1]).sum::<f32>() / n];
            let mut center_color = [0, 0, 0, 255];
            let mut surround = vec![[255; 4]];
            let mut focus = [0.; 2];
            if let Some(v) = has(rt, h, "centerColor") {
                center_color = super::color(v.to_integer()?);
            }
            if let Some(v) = has(rt, h, "centerPoint") {
                center = point(rt, &v)?;
            }
            if let Some(v) = has(rt, h, "focusScales") {
                let (fx, fy) = if is_array(rt, &v) {
                    let l = list(rt, &v);
                    (finite(l.first().map_or(Ok(0.), Variant::to_real)?)?, finite(l.get(1).map_or(Ok(0.), Variant::to_real)?)?)
                } else {
                    (finite(rt.object_member(h, "xScale").to_real()?)?, finite(rt.object_member(h, "yScale").to_real()?)?)
                };
                focus = [fx.clamp(0., 1.), fy.clamp(0., 1.)];
            }
            if let Some(v) = has(rt, h, "surroundColors") {
                let colors = list(rt, &v).iter().map(|c| c.to_integer().map(super::color)).collect::<Result<Vec<_>>>()?;
                // More colours than points is InvalidParameter (ignored).
                if !colors.is_empty() && colors.len() <= pts.len() {
                    surround = colors;
                }
            }
            let preset = c.preset.map(|(colors, positions)| vector::preset_stops(&colors, &positions, c.gamma)).unwrap_or_default();
            plain(VectorBrush::PathGradient { points: pts, center, center_color, surround, focus: focus[0], focus_y: Some(focus[1]), gamma: c.gamma, blend: c.blend, preset, wrap: wrap_mode, transform: IDENTITY })
        }
        4 => {
            let c1 = super::color(int(rt, h, "color1", 0)?);
            let c2 = super::color(int(rt, h, "color2", 0)?);
            let axis = if let Some(p1) = has(rt, h, "point1") {
                let p2 = rt.object_member(h, "point2");
                vector::GradientAxis { start: point(rt, &p1)?, end: point(rt, &p2)?, transform: IDENTITY }
            } else if let Some(r) = has(rt, h, "rect") {
                let r = rect_arg(rt, &r)?;
                let axis = if has(rt, h, "angle").is_some() {
                    vector::gradient_rect_angle(r, finite(rt.object_member(h, "angle").to_real()?)?, int(rt, h, "isAngleScalable", 0)? != 0)
                } else {
                    vector::gradient_rect_mode(r, int(rt, h, "mode", 0)?)
                };
                axis.ok_or_else(|| err("LinearGradientBrush rectangle is empty"))?
            } else {
                return Err(err("must set point1,2 or rect"));
            };
            if axis.start == axis.end {
                return Err(err("LinearGradientBrush points are equal"));
            }
            let c = common(rt, h)?;
            let stops = match c.preset {
                Some((colors, positions)) => vector::preset_stops(&colors, &positions, c.gamma),
                None => vector::blend_stops(c1, c2, &c.blend, c.gamma),
            };
            // SetWrapMode(Clamp) is InvalidParameter for linear gradients.
            let mode = match has(rt, h, "wrapMode") {
                Some(v) => v.to_integer()?,
                None => 0,
            };
            plain(VectorBrush::LinearGradient { start: axis.start, end: axis.end, stops, spread: spread(mode), transform: axis.transform })
        }
        _ => Err(err("invalid brush type")),
    }
}
fn line_cap(rt: &Rt, v: &Variant, pen_width: f32) -> Result<VectorEndCap> {
    if let Some(h) = object_arg(v) {
        let width = has(rt, h, "width").map_or(Ok(pen_width), |v| finite(v.to_real()?))?;
        let height = has(rt, h, "height").map_or(Ok(pen_width), |v| finite(v.to_real()?))?;
        let filled = int(rt, h, "filled", 1)? != 0;
        let middle = has(rt, h, "middleInset").map_or(Ok(0.), |v| finite(v.to_real()?))?;
        // AdjustableArrowCap sizes scale with the pen width.
        let k = pen_width.max(f32::MIN_POSITIVE);
        return Ok(VectorEndCap::Arrow { width: (width * k).abs(), height: (height * k).abs(), middle_inset: (middle * k).abs(), filled });
    }
    Ok(match v.to_integer()? {
        0 | 0x10 => VectorEndCap::Flat,
        1 => VectorEndCap::Square,
        2 => VectorEndCap::Round,
        3 => VectorEndCap::Triangle,
        0x11 => VectorEndCap::SquareAnchor,
        0x12 => VectorEndCap::RoundAnchor,
        0x13 => VectorEndCap::DiamondAnchor,
        0x14 => VectorEndCap::ArrowAnchor,
        _ => return Err(err("invalid LineCap")),
    })
}
/// Appearance::addPen: colour or brush dictionary, then a width or a pen
/// option dictionary.
pub(crate) fn pen(rt: &mut Rt, color_or_brush: &Variant, option: &Variant) -> Result<Pen> {
    let fill = if object_arg(color_or_brush).is_some() {
        brush(rt, color_or_brush)?
    } else {
        Fill { brush: VectorBrush::Solid { color: super::color(color_or_brush.to_integer()?) }, texture: None }
    };
    let mut stroke = VectorStroke {
        brush: fill.brush,
        width: 1.,
        cap: VectorLineCap::Butt,
        join: VectorLineJoin::MiterClip,
        miter_limit: 10.,
        dash: vec![],
        dash_offset: 0.,
        start_cap: None,
        end_cap: None,
        inset: false, outset: false, side: 0, compound: vec![],
        min_device_width: 0.,
    };
    let Some(h) = object_arg(option) else {
        stroke.width = finite(option.to_real()?)?.abs();
        return Ok(Pen { stroke, texture: fill.texture });
    };
    let width = has(rt, h, "width").map_or(Ok(1.), |v| finite(v.to_real()?))?.abs();
    stroke.width = width;
    if let Some(v) = has(rt, h, "alignment") {
        match v.to_integer()? {
            0 => {}
            1 => stroke.inset = true,
            2 => stroke.outset = true,
            3 => stroke.side = -1,
            4 => stroke.side = 1,
            _ => return Err(unsupported("pen alignment", "GDI+ values 0 through 4")),
        }
    }
    if let Some(v) = has(rt, h, "compoundArray") {
        let bands = reals(rt, &v)?;
        if !(2..=64).contains(&bands.len()) || bands.len() % 2 != 0
            || bands.iter().any(|x| !(0.0..=1.0).contains(x))
            || bands.windows(2).any(|w| w[0] > w[1])
            || bands.chunks_exact(2).any(|w| w[0] == w[1])
        {
            return Err(err("invalid Pen compoundArray"));
        }
        stroke.compound = bands;
    }
    if let Some(v) = has(rt, h, "dashCap") {
        stroke.cap = match v.to_integer()? {
            0 => VectorLineCap::Butt,
            2 => VectorLineCap::Round,
            3 => VectorLineCap::Triangle,
            _ => return Err(err("invalid DashCap")),
        };
    }
    if let Some(v) = has(rt, h, "dashOffset") {
        stroke.dash_offset = finite(v.to_real()?)? * width.max(1e-3);
    }
    if let Some(v) = has(rt, h, "dashStyle") {
        // Dash lengths are multiples of the pen width.
        let unit: Vec<f32> = if is_array(rt, &v) {
            reals(rt, &v)?
        } else {
            match v.to_integer()? {
                0 | 5 => vec![],
                1 => vec![3., 1.],
                2 => vec![1., 1.],
                3 => vec![3., 1., 1., 1.],
                4 => vec![3., 1., 1., 1., 1., 1.],
                _ => return Err(err("invalid DashStyle")),
            }
        };
        if unit.iter().any(|v| *v <= 0.) {
            return Err(err("Pen dash pattern lengths must be positive"));
        }
        let mut unit = unit;
        if unit.len() % 2 == 1 {
            unit.extend(unit.clone());
        }
        stroke.dash = unit.iter().map(|v| v * width.max(1e-3)).collect();
    }
    if let Some(v) = has(rt, h, "startCap") {
        stroke.start_cap = Some(line_cap(rt, &v, width)?);
    }
    if let Some(v) = has(rt, h, "endCap") {
        stroke.end_cap = Some(line_cap(rt, &v, width)?);
    }
    if let Some(v) = has(rt, h, "lineJoin") {
        stroke.join = match v.to_integer()? {
            0 => VectorLineJoin::MiterClip,
            1 => VectorLineJoin::Bevel,
            2 => VectorLineJoin::Round,
            3 => VectorLineJoin::Miter,
            _ => return Err(err("invalid LineJoin")),
        };
    }
    if let Some(v) = has(rt, h, "miterLimit") {
        stroke.miter_limit = finite(v.to_real()?)?.max(1.);
    }
    Ok(Pen { stroke, texture: fill.texture })
}
