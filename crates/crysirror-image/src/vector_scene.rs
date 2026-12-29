//! Shared premultiplied CPU vector painter. All scene resources and operations
//! are usable independently of a compatibility VM or a GPU backend.
use crate::ImageSurface;
use anyhow::{Context, Result, ensure};
pub use crysirror_core::vector_scene::*;
use std::collections::BTreeMap;
use tiny_skia::{
    BlendMode, Color, FilterQuality, GradientStop, Mask, MaskType, Paint, Pixmap, PixmapPaint,
    Point, Shader, SpreadMode, Transform,
};
mod filters;
mod paint;
pub use paint::painted_bounds;
pub(crate) use paint::stroke_outlines;
const IDENTITY: [f32; 6] = [1., 0., 0., 1., 0., 0.];
fn transform(m: [f32; 6]) -> Transform {
    Transform::from_row(m[0], m[1], m[2], m[3], m[4], m[5])
}
fn concat(a: [f32; 6], b: [f32; 6]) -> Result<[f32; 6]> {
    let result = [
        a[0] * b[0] + a[2] * b[1],
        a[1] * b[0] + a[3] * b[1],
        a[0] * b[2] + a[2] * b[3],
        a[1] * b[2] + a[3] * b[3],
        a[0] * b[4] + a[2] * b[5] + a[4],
        a[1] * b[4] + a[3] * b[5] + a[5],
    ];
    ensure!(
        result
            .iter()
            .all(|n| n.is_finite() && n.abs() <= 1_000_000_000.0),
        "vector inherited transform bound"
    );
    Ok(result)
}
fn color(c: [u8; 4]) -> Color {
    Color::from_rgba8(c[0], c[1], c[2], c[3])
}
fn spread(mode: VectorSpread) -> SpreadMode {
    match mode {
        VectorSpread::Pad => SpreadMode::Pad,
        VectorSpread::Repeat => SpreadMode::Repeat,
        VectorSpread::Reflect => SpreadMode::Reflect,
    }
}
fn quality(smooth: bool) -> FilterQuality {
    if smooth {
        FilterQuality::Bilinear
    } else {
        FilterQuality::Nearest
    }
}
fn premultiply(
    size: [u32; 2],
    mut rgba: Vec<u8>,
    check: &dyn Fn() -> Result<()>,
) -> Result<Pixmap> {
    ensure!(
        crate::rgba_len(size[0], size[1])? == rgba.len(),
        "vector bitmap byte layout"
    );
    for block in rgba.chunks_mut(262144) {
        check()?;
        for p in block.chunks_exact_mut(4) {
            for c in 0..3 {
                p[c] = ((u16::from(p[c]) * u16::from(p[3]) + 127) / 255) as u8;
            }
        }
    }
    Pixmap::from_vec(
        rgba,
        tiny_skia::IntSize::from_wh(size[0], size[1]).context("vector bitmap dimensions")?,
    )
    .context("vector pixmap allocation")
}
fn paint<'a>(brush: &VectorBrush, bitmaps: &'a BTreeMap<u32, Pixmap>) -> Result<Paint<'a>> {
    let stops = |stops: &[VectorGradientStop]| {
        stops
            .iter()
            .map(|s| GradientStop::new(s.offset, color(s.color)))
            .collect()
    };
    let shader: Shader<'a> = match brush {
        VectorBrush::Solid { color: c } => Shader::SolidColor(color(*c)),
        VectorBrush::LinearGradient {
            start,
            end,
            stops: s,
            spread: mode,
            transform: m,
        } => tiny_skia::LinearGradient::new(
            Point::from_xy(start[0], start[1]),
            Point::from_xy(end[0], end[1]),
            stops(s),
            spread(*mode),
            transform(*m),
        )
        .context("vector linear gradient geometry")?,
        VectorBrush::RadialGradient {
            center,
            focal,
            radius,
            stops: s,
            spread: mode,
            transform: m,
        } => tiny_skia::RadialGradient::new(
            Point::from_xy(focal[0], focal[1]),
            0.,
            Point::from_xy(center[0], center[1]),
            *radius,
            stops(s),
            spread(*mode),
            transform(*m),
        )
        .context("vector radial gradient geometry")?,
        VectorBrush::Bitmap {
            id,
            transform: m,
            spread: mode,
            smoothing,
        } => tiny_skia::Pattern::new(
            bitmaps
                .get(id)
                .context("vector bitmap brush missing")?
                .as_ref(),
            spread(*mode),
            quality(*smoothing),
            1.,
            transform(*m),
        ),
        VectorBrush::Hatch { .. } | VectorBrush::Texture { .. } | VectorBrush::PathGradient { .. } => {
            anyhow::bail!("vector brush requires the masked painter")
        }
    };
    Ok(Paint {
        shader,
        anti_alias: true,
        ..Paint::default()
    })
}
fn blend_mode(mode: VectorBlend) -> BlendMode {
    match mode {
        VectorBlend::SourceOver => BlendMode::SourceOver,
        VectorBlend::Multiply => BlendMode::Multiply,
        VectorBlend::Screen => BlendMode::Screen,
        VectorBlend::Lighten => BlendMode::Lighten,
        VectorBlend::Darken => BlendMode::Darken,
        VectorBlend::Difference => BlendMode::Difference,
        VectorBlend::Add => BlendMode::Plus,
        VectorBlend::Alpha => BlendMode::DestinationIn,
        VectorBlend::Xor => BlendMode::Xor,
        VectorBlend::Erase => BlendMode::DestinationOut,
        VectorBlend::Overlay => BlendMode::Overlay,
        VectorBlend::HardLight => BlendMode::HardLight,
        VectorBlend::Subtract | VectorBlend::Invert | VectorBlend::RasterOp { .. } => unreachable!("custom vector blending"),
    }
}
// ROP3 truth table index = (pattern << 2) | (source << 1) | destination.
fn raster_channel(table: u8, pattern: u8, source: u8, dest: u8) -> u8 {
    let mut value = 0;
    for i in 0..8 {
        if table & (1 << i) != 0 {
            value |= (if i & 4 == 0 { !pattern } else { pattern })
                & (if i & 2 == 0 { !source } else { source })
                & (if i & 1 == 0 { !dest } else { dest });
        }
    }
    value
}
fn composite(
    destination: &mut Pixmap,
    source: &Pixmap,
    opacity: f32,
    blend: VectorBlend,
    check: &dyn Fn() -> Result<()>,
) -> Result<()> {
    if !matches!(blend, VectorBlend::Subtract | VectorBlend::Invert | VectorBlend::RasterOp { .. }) {
        destination.draw_pixmap(
            0,
            0,
            source.as_ref(),
            &PixmapPaint {
                opacity,
                blend_mode: blend_mode(blend),
                ..PixmapPaint::default()
            },
            Transform::identity(),
            None,
        );
        return Ok(());
    }
    // Separable straight-colour blend with Porter-Duff source-over coverage.
    for (dst, src) in destination
        .data_mut()
        .chunks_mut(262144)
        .zip(source.data().chunks(262144))
    {
        check()?;
        for (d, s) in dst.chunks_exact_mut(4).zip(src.chunks_exact(4)) {
            let sa = f32::from(s[3]) / 255. * opacity;
            let da = f32::from(d[3]) / 255.;
            for c in 0..3 {
                let sp = f32::from(s[c]) / 255. * opacity;
                let dp = f32::from(d[c]) / 255.;
                let cs = if sa > 0. { sp / sa } else { 0. };
                let cd = if da > 0. { dp / da } else { 0. };
                if let VectorBlend::RasterOp { table, pattern } = blend {
                    let value = raster_channel(table, pattern[c], (cs*255.).round() as u8, (cd*255.).round() as u8);
                    d[c] = ((1.-sa)*f32::from(d[c]) + sa*f32::from(value)).round() as u8;
                    continue;
                }
                let mixed = match blend {
                    VectorBlend::Subtract => (cd - cs).max(0.),
                    VectorBlend::Invert => 1. - cd,
                    _ => unreachable!(),
                };
                d[c] = (((1. - sa) * dp + (1. - da) * sp + sa * da * mixed) * 255.)
                    .round()
                    .clamp(0., 255.) as u8;
            }
            d[3] = ((sa + da - sa * da) * 255.).round().clamp(0., 255.) as u8;
        }
    }
    Ok(())
}
struct Painter<'a> {
    size: [u32; 2],
    bitmaps: BTreeMap<u32, Pixmap>,
    check: &'a dyn Fn() -> Result<()>,
}
impl Painter<'_> {
    fn empty(&self) -> Result<Pixmap> {
        Pixmap::new(self.size[0], self.size[1]).context("vector group allocation")
    }
    fn draw(&self, target: &mut Pixmap, nodes: &[VectorNode], parent: [f32; 6]) -> Result<()> {
        for node in nodes {
            (self.check)()?;
            match node {
                VectorNode::Path {
                    commands,
                    transform: m,
                    fill,
                    stroke,
                    even_odd,
                    anti_alias,
                } => {
                    let m = concat(parent, *m)?;
                    if let Some(brush) = fill {
                        if let Some(mask) =
                            paint::coverage(self.size, commands, m, Some(*even_odd), None, *anti_alias)?
                        {
                            paint::paint_masked(target, brush, m, &mask, &self.bitmaps, self.check)?;
                        }
                    }
                    (self.check)()?;
                    if let Some(stroke) = stroke {
                        if let Some(mask) =
                            paint::coverage(self.size, commands, m, None, Some(stroke), *anti_alias)?
                        {
                            paint::paint_masked(target, &stroke.brush, m, &mask, &self.bitmaps, self.check)?;
                        }
                    }
                }
                VectorNode::Bitmap {
                    id,
                    transform: m,
                    smoothing,
                    opacity,
                } => {
                    target.draw_pixmap(
                        0,
                        0,
                        self.bitmaps
                            .get(id)
                            .context("vector bitmap missing")?
                            .as_ref(),
                        &PixmapPaint {
                            opacity: *opacity,
                            quality: quality(*smoothing),
                            ..PixmapPaint::default()
                        },
                        transform(concat(parent, *m)?),
                        None,
                    );
                }
                VectorNode::Group {
                    nodes,
                    transform: m,
                    opacity,
                    blend,
                    color_transform,
                    filters: effects,
                    clip,
                    mask,
                } => {
                    let inherited = concat(parent, *m)?;
                    let mut group = self.empty()?;
                    self.draw(&mut group, nodes, inherited)?;
                    if let Some(c) = color_transform {
                        filters::color_transform(&mut group, *c, self.check)?;
                    }
                    for effect in effects {
                        group = filters::apply(group, effect, self.check)?;
                    }
                    if let Some([x, y, w, h]) = clip {
                        let mut coverage = Mask::new(self.size[0], self.size[1])
                            .context("vector clip allocation")?;
                        if let Some(rect) = tiny_skia::Rect::from_xywh(*x, *y, *w, *h) {
                            coverage.fill_path(
                                &tiny_skia::PathBuilder::from_rect(rect),
                                tiny_skia::FillRule::Winding,
                                true,
                                transform(inherited),
                            );
                        }
                        group.apply_mask(&coverage);
                    }
                    if let Some(spec) = mask {
                        let mut surface = self.empty()?;
                        self.draw(&mut surface, &spec.nodes, inherited)?;
                        let mut coverage = Mask::from_pixmap(
                            surface.as_ref(),
                            match spec.kind {
                                VectorMaskKind::Alpha => MaskType::Alpha,
                                VectorMaskKind::Luminance => MaskType::Luminance,
                            },
                        );
                        if spec.invert {
                            for block in coverage.data_mut().chunks_mut(262144) {
                                (self.check)()?;
                                for a in block {
                                    *a = 255 - *a;
                                }
                            }
                        }
                        group.apply_mask(&coverage);
                    }
                    composite(target, &group, *opacity, *blend, self.check)?;
                }
            }
        }
        Ok(())
    }
}
/// Rasterise one validated scene into an immutable-resource-ready straight RGBA
/// image. Scratch/output admission is the caller's task ownership boundary.
pub fn render(spec: &VectorSceneSpec, check: &dyn Fn() -> Result<()>) -> Result<ImageSurface> {
    spec.validate().map_err(|e| anyhow::anyhow!("{e}"))?;
    check()?;
    let mut bitmaps = BTreeMap::new();
    for (&id, resource) in &spec.bitmaps {
        check()?;
        bitmaps.insert(
            id,
            premultiply(resource.size(), resource.rgba().to_vec(), check)?,
        );
    }
    let painter = Painter {
        size: spec.size,
        bitmaps,
        check,
    };
    let mut target = painter.empty()?;
    target.fill(color(spec.clear));
    painter.draw(&mut target, &spec.nodes, IDENTITY)?;
    check()?;
    Ok(ImageSurface {
        width: spec.size[0],
        height: spec.size[1],
        rgba: target.take_demultiplied(),
    })
}

/// Draw nodes over an existing straight-RGBA image with source-over
/// composition. Pixels no node touches keep their exact original bytes.
/// `bitmaps` supplies the images bitmap/texture brushes reference by id.
pub fn draw_onto(
    image: &ImageSurface,
    nodes: &[VectorNode],
    bitmaps: &BTreeMap<u32, &ImageSurface>,
    check: &dyn Fn() -> Result<()>,
) -> Result<ImageSurface> {
    image.validate()?;
    ensure!(
        u64::from(image.width) * u64::from(image.height) <= crate::effects::MAX_EFFECT_PIXELS,
        "vector pixel budget"
    );
    let sizes = bitmaps
        .iter()
        .map(|(id, b)| (*id, [b.width, b.height]))
        .collect();
    crysirror_core::vector_scene::validate_nodes(nodes, &sizes)
        .map_err(|e| anyhow::anyhow!("{e}"))?;
    let mut pixmaps = BTreeMap::new();
    for (&id, b) in bitmaps {
        pixmaps.insert(id, premultiply([b.width, b.height], b.rgba.clone(), check)?);
    }
    let size = [image.width, image.height];
    let painter = Painter {
        size,
        bitmaps: pixmaps,
        check,
    };
    let mut target = premultiply(size, image.rgba.clone(), check)?;
    painter.draw(&mut target, nodes, IDENTITY)?;
    check()?;
    let mut rgba = target.take();
    let row = image.width as usize * 4;
    for (out, original) in rgba.chunks_mut(row).zip(image.rgba.chunks(row)) {
        check()?;
        for (p, o) in out.chunks_exact_mut(4).zip(original.chunks_exact(4)) {
            let untouched = p[3] == o[3]
                && (0..3).all(|c| p[c] == ((u16::from(o[c]) * u16::from(o[3]) + 127) / 255) as u8);
            if untouched {
                p.copy_from_slice(o);
                continue;
            }
            for c in 0..3 {
                p[c] = if p[3] == 0 {
                    0
                } else {
                    ((u32::from(p[c]) * 255 + u32::from(p[3]) / 2) / u32::from(p[3])).min(255) as u8
                };
            }
        }
    }
    Ok(ImageSurface {
        width: image.width,
        height: image.height,
        rgba,
    })
}
#[cfg(test)]
mod gdi_tests {
    use super::*;
    use crate::vector_geometry as g;
    fn path(commands: Vec<PathCommand>, fill: Option<VectorBrush>, stroke: Option<VectorStroke>) -> VectorNode {
        VectorNode::Path { commands, transform: IDENTITY, fill, stroke, even_odd: false, anti_alias: false }
    }
    fn pen(width: f32) -> VectorStroke {
        VectorStroke {
            brush: VectorBrush::Solid { color: [255, 0, 0, 255] },
            width,
            cap: VectorLineCap::Butt,
            join: VectorLineJoin::Miter,
            miter_limit: 10.,
            dash: vec![],
            dash_offset: 0.,
            start_cap: None,
            end_cap: None,
            inset: false, outset: false, side: 0, compound: vec![],
            min_device_width: 0.,
        }
    }
    fn at(img: &ImageSurface, x: u32, y: u32) -> [u8; 4] {
        let i = ((y * img.width + x) * 4) as usize;
        img.rgba[i..i + 4].try_into().unwrap()
    }
    #[test]
    fn dashes_caps_and_inset_pens() {
        let base = ImageSurface::filled(40, 20, [0; 4]).unwrap();
        let line = g::gdi_lines(&[[5., 10.], [35., 10.]]);
        let mut dashed = pen(2.);
        dashed.dash = vec![6., 2.];
        let out = draw_onto(&base, &[path(line.clone(), None, Some(dashed))], &BTreeMap::new(), &|| Ok(())).unwrap();
        assert_eq!(at(&out, 7, 10), [255, 0, 0, 255]);
        assert_eq!(at(&out, 12, 10), [0; 4]); // gap 11..13
        let mut capped = pen(4.);
        capped.end_cap = Some(VectorEndCap::RoundAnchor);
        let out = draw_onto(&base, &[path(line.clone(), None, Some(capped))], &BTreeMap::new(), &|| Ok(())).unwrap();
        assert_eq!(at(&out, 35, 7), [255, 0, 0, 255]); // anchor radius 4 above the end
        assert_eq!(at(&out, 5, 7), [0; 4]);
        let mut inset = pen(4.);
        inset.inset = true;
        let rect = g::gdi_rectangle([10., 5., 20., 10.]);
        let out = draw_onto(&base, &[path(rect, None, Some(inset))], &BTreeMap::new(), &|| Ok(())).unwrap();
        assert_eq!(at(&out, 9, 10), [0; 4]);
        assert_eq!(at(&out, 13, 10), [255, 0, 0, 255]);
        let b = painted_bounds(&line, IDENTITY, Some(&pen(2.))).unwrap().unwrap();
        assert_eq!(b.map(|v| v.round()), [5., 9., 30., 2.]);
    }
    #[test]
    fn compound_pen_leaves_a_gap_and_outset_preserves_the_interior() {
        let base = ImageSurface::filled(40, 20, [0; 4]).unwrap();
        let mut stroke = pen(8.);
        stroke.compound = vec![0., 0.25, 0.75, 1.];
        let line = g::gdi_lines(&[[5., 10.], [35., 10.]]);
        let out = draw_onto(&base, &[path(line, None, Some(stroke))], &BTreeMap::new(), &|| Ok(())).unwrap();
        assert_eq!([6, 9, 12, 14].map(|y| at(&out, 12, y)[3]), [255, 0, 255, 0]);
        let mut stroke = pen(4.);
        stroke.outset = true;
        let rect = g::gdi_rectangle([10., 5., 20., 10.]);
        let out = draw_onto(&base, &[path(rect, None, Some(stroke))], &BTreeMap::new(), &|| Ok(())).unwrap();
        assert_eq!([5, 6, 9, 10].map(|x| at(&out, x, 10)[3]), [0, 255, 255, 0]);
    }

    #[test]
    fn directed_pens_swap_sides_on_reversed_lines_and_closed_paths() {
        let base = ImageSurface::filled(32, 32, [0; 4]).unwrap();
        for side in [-1, 1] {
            let mut stroke = pen(3.);
            stroke.side = side;
            for reversed in [false, true] {
                let mut points = [[4., 6.], [28., 6.]];
                let mut corners = [[8., 14.], [24., 14.], [24., 26.], [8., 26.]];
                if reversed {
                    points.reverse();
                    corners.reverse();
                }
                let out = draw_onto(
                    &base,
                    &[
                        path(g::gdi_lines(&points), None, Some(stroke.clone())),
                        path(g::gdi_polygon(&corners), None, Some(stroke.clone())),
                    ],
                    &BTreeMap::new(),
                    &|| Ok(()),
                ).unwrap();
                let expected = if (side < 0) != reversed { [255, 0] } else { [0, 255] };
                for pair in [[4, 7], [3, 8], [12, 15]] {
                    assert_eq!(pair.map(|y| at(&out, 12, y)[3]), expected);
                }
            }
        }
    }

    #[test]
    fn asymmetric_bands_follow_the_direction_of_each_open_figure() {
        let base = ImageSurface::filled(40, 36, [0; 4]).unwrap();
        let mut stroke = pen(8.);
        stroke.compound = vec![0., 0.25, 0.5, 1.];
        let mut lines = g::gdi_lines(&[[5., 10.], [35., 10.]]);
        lines.extend(g::gdi_lines(&[[35., 26.], [5., 26.]]));
        let out = draw_onto(&base, &[path(lines, None, Some(stroke))], &BTreeMap::new(), &|| Ok(())).unwrap();
        assert_eq!([6, 9, 10, 13].map(|y| at(&out, 12, y)[3]), [255, 0, 255, 255]);
        assert_eq!([22, 25, 26, 29].map(|y| at(&out, 12, y)[3]), [255, 255, 0, 255]);
    }

    #[test]
    fn gradient_focus_scales_each_axis_before_interpolating() {
        let points = [[-4., -4.], [4., -4.], [4., 4.], [-4., 4.]];
        let sample = |p, gamma| paint::path_gradient_at(&points, [0.; 2], [255; 4],
            &[[0; 4]], [0.75, 0.], gamma, &[], &[], p).unwrap();
        assert_eq!(sample([2., 0.], false), [255.; 4]);
        assert_eq!(sample([0., 2.], false), [127.5; 4]);
        let linear = sample([0., 2.], true);
        assert!(linear[0] > 180. && linear[3] == 127.5);
    }
    #[test]
    fn hatch_texture_and_path_gradient_brushes() {
        let base = ImageSurface::filled(16, 16, [0; 4]).unwrap();
        let hatch = VectorBrush::Hatch { style: VectorHatch::Horizontal, fore: [0, 0, 255, 255], back: [0, 255, 0, 255] };
        let out = draw_onto(&base, &[path(g::gdi_rectangle([0., 0., 16., 16.]), Some(hatch), None)], &BTreeMap::new(), &|| Ok(())).unwrap();
        assert_eq!(at(&out, 3, 7), [0, 0, 255, 255]);
        assert_eq!(at(&out, 3, 6), [0, 255, 0, 255]);
        let tex = ImageSurface { width: 2, height: 1, rgba: vec![255, 0, 0, 255, 0, 0, 255, 255] };
        let brush = VectorBrush::Texture { id: 0, source: [0., 0., 2., 1.], wrap: VectorWrap::TileFlipX, transform: IDENTITY, smoothing: false };
        let out = draw_onto(&base, &[path(g::gdi_rectangle([0., 0., 16., 16.]), Some(brush), None)], &BTreeMap::from([(0, &tex)]), &|| Ok(())).unwrap();
        // Tile [R B][B R] repeats every four pixels.
        assert_eq!([at(&out, 0, 0)[0], at(&out, 1, 0)[0], at(&out, 2, 0)[0], at(&out, 3, 0)[0], at(&out, 4, 0)[0]], [255, 0, 0, 255, 255]);
        let pg = VectorBrush::PathGradient {
            points: vec![[0., 0.], [16., 0.], [16., 16.], [0., 16.]],
            center: [8., 8.],
            center_color: [255, 255, 255, 255],
            surround: vec![[0, 0, 0, 255]],
            focus: 0.,
            focus_y: None,
            gamma: false,
            blend: vec![],
            preset: vec![],
            wrap: VectorWrap::Clamp,
            transform: IDENTITY,
        };
        let out = draw_onto(&base, &[path(g::gdi_rectangle([0., 0., 16., 16.]), Some(pg), None)], &BTreeMap::new(), &|| Ok(())).unwrap();
        assert!(at(&out, 8, 8)[0] > 230);
        assert!(at(&out, 0, 8)[0] < 20);
        assert_eq!(at(&out, 4, 8)[3], 255);
    }
}
