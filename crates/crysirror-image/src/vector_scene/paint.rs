//! Coverage-mask painting for vector paths: GDI+-style pens (dashes, start/
//! end/dash caps, anchors, inset alignment, device-pixel minimum width) and
//! brushes tiny-skia has no shader for (hatch, wrapped textures, path
//! gradients). Every figure is reduced to one coverage mask, then painted
//! once, so overlapping cap/stroke geometry never blends twice.
use super::*;
#[path="compound.rs"]
mod compound;
use tiny_skia::{FillRule, Path, PathBuilder, Rect, Stroke, StrokeDash};

fn ts(m: [f32; 6]) -> Transform {
    Transform::from_row(m[0], m[1], m[2], m[3], m[4], m[5])
}
fn rule(even_odd: bool) -> FillRule {
    if even_odd {
        FillRule::EvenOdd
    } else {
        FillRule::Winding
    }
}

/// End point, outward unit direction and whether this end belongs to the
/// source figure (as opposed to a dash boundary).
struct OpenEnds {
    start: Point,
    start_dir: Point,
    end: Point,
    end_dir: Point,
}
fn unit(p: Point) -> Option<Point> {
    let l = p.length();
    (l > 1e-6).then(|| Point::from_xy(p.x / l, p.y / l))
}
/// Open subpaths with their outward end tangents. Closed subpaths have no caps.
fn open_subpaths(path: &Path) -> Vec<OpenEnds> {
    use tiny_skia::PathSegment as S;
    let mut out = vec![];
    // (start, first direction, last point, last direction)
    let mut cur: Option<(Point, Option<Point>, Point, Option<Point>)> = None;
    let flush = |cur: &mut Option<(Point, Option<Point>, Point, Option<Point>)>,
                 out: &mut Vec<OpenEnds>| {
        if let Some((s, Some(sd), e, Some(ed))) = cur.take() {
            out.push(OpenEnds {
                start: s,
                start_dir: Point::from_xy(-sd.x, -sd.y),
                end: e,
                end_dir: ed,
            });
        }
    };
    for seg in path.segments() {
        let (controls, to): (Vec<Point>, Point) = match seg {
            S::MoveTo(p) => {
                flush(&mut cur, &mut out);
                cur = Some((p, None, p, None));
                continue;
            }
            S::LineTo(p) => (vec![], p),
            S::QuadTo(c, p) => (vec![c], p),
            S::CubicTo(c1, c2, p) => (vec![c1, c2], p),
            S::Close => {
                cur = None;
                continue;
            }
        };
        let Some((s, sd, last, ed)) = cur.as_mut() else {
            continue;
        };
        let mut pts = vec![*last];
        pts.extend(controls);
        pts.push(to);
        if sd.is_none() {
            *sd = pts[1..]
                .iter()
                .find_map(|q| unit(Point::from_xy(q.x - s.x, q.y - s.y)));
        }
        let tail = pts
            .iter()
            .rev()
            .skip(1)
            .find_map(|q| unit(Point::from_xy(to.x - q.x, to.y - q.y)));
        if tail.is_some() {
            *ed = tail;
        }
        *last = to;
    }
    flush(&mut cur, &mut out);
    out
}
fn near(a: Point, b: Point) -> bool {
    (a.x - b.x).abs() < 1e-3 && (a.y - b.y).abs() < 1e-3
}
fn polygon(points: &[Point]) -> Option<Path> {
    let mut b = PathBuilder::new();
    b.move_to(points[0].x, points[0].y);
    for p in &points[1..] {
        b.line_to(p.x, p.y);
    }
    b.close();
    b.finish()
}
fn rotate(d: Point, degrees: f32) -> Point {
    let (s, c) = degrees.to_radians().sin_cos();
    Point::from_xy(d.x * c - d.y * s, d.x * s + d.y * c)
}
fn add(p: Point, d: Point, k: f32) -> Point {
    Point::from_xy(p.x + d.x * k, p.y + d.y * k)
}
/// Cap geometry at `p` with outward direction `d`. Unfilled arrows return a
/// polyline that the caller strokes with the pen.
fn cap_geometry(cap: VectorEndCap, p: Point, d: Point, width: f32) -> (Option<Path>, Option<Path>) {
    let n = Point::from_xy(-d.y, d.x);
    let hw = width / 2.0;
    let filled = match cap {
        VectorEndCap::Flat => None,
        VectorEndCap::Square => polygon(&[
            add(p, n, hw),
            add(add(p, n, hw), d, hw),
            add(add(p, n, -hw), d, hw),
            add(p, n, -hw),
        ]),
        VectorEndCap::Round => PathBuilder::from_circle(p.x, p.y, hw),
        VectorEndCap::Triangle => polygon(&[add(p, n, hw), add(p, d, hw), add(p, n, -hw)]),
        VectorEndCap::SquareAnchor => polygon(&[
            add(p, rotate(d, 45.0), width),
            add(p, rotate(d, 135.0), width),
            add(p, rotate(d, 225.0), width),
            add(p, rotate(d, 315.0), width),
        ]),
        VectorEndCap::DiamondAnchor => {
            polygon(&[add(p, d, width), add(p, n, width), add(p, d, -width), add(p, n, -width)])
        }
        VectorEndCap::RoundAnchor => PathBuilder::from_circle(p.x, p.y, width),
        VectorEndCap::ArrowAnchor => {
            let size = width * 4.0 / 3f32.sqrt();
            polygon(&[add(p, rotate(d, 30.0), -size), add(p, rotate(d, -30.0), -size), p])
        }
        VectorEndCap::Arrow {
            width: w,
            height: h,
            middle_inset,
            filled,
        } => {
            let base = add(p, d, -h);
            let wing1 = add(base, n, w / 2.0);
            let wing2 = add(base, n, -w / 2.0);
            if !filled {
                let mut b = PathBuilder::new();
                b.move_to(wing1.x, wing1.y);
                b.line_to(p.x, p.y);
                b.line_to(wing2.x, wing2.y);
                return (None, b.finish());
            }
            let middle = add(p, d, -(h - middle_inset));
            polygon(&[p, wing1, middle, wing2])
        }
    };
    (filled, None)
}
fn native_cap(cap: VectorLineCap) -> Option<tiny_skia::LineCap> {
    match cap {
        VectorLineCap::Butt => Some(tiny_skia::LineCap::Butt),
        VectorLineCap::Round => Some(tiny_skia::LineCap::Round),
        VectorLineCap::Square => Some(tiny_skia::LineCap::Square),
        VectorLineCap::Triangle => None,
    }
}
fn end_cap(cap: VectorLineCap) -> VectorEndCap {
    match cap {
        VectorLineCap::Butt => VectorEndCap::Flat,
        VectorLineCap::Round => VectorEndCap::Round,
        VectorLineCap::Square => VectorEndCap::Square,
        VectorLineCap::Triangle => VectorEndCap::Triangle,
    }
}
fn join(j: VectorLineJoin) -> tiny_skia::LineJoin {
    match j {
        VectorLineJoin::Miter => tiny_skia::LineJoin::Miter,
        VectorLineJoin::Round => tiny_skia::LineJoin::Round,
        VectorLineJoin::Bevel => tiny_skia::LineJoin::Bevel,
        VectorLineJoin::MiterClip => tiny_skia::LineJoin::MiterClip,
    }
}
/// The stroke as filled path-space outlines (union semantics).
pub(crate) fn stroke_outlines(path: &Path, s: &VectorStroke, m: Transform) -> Result<Vec<Path>> {
    let res = tiny_skia::PathStroker::compute_resolution_scale(&m);
    let mut width = s.width;
    let floor = if s.min_device_width > 0.0 {
        s.min_device_width / res
    } else if width <= 0.0 {
        1.0 / res
    } else {
        0.0
    };
    width = width.max(floor);
    let source = if s.dash.is_empty() {
        path.clone()
    } else {
        let dash = StrokeDash::new(s.dash.clone(), s.dash_offset).context("vector dash pattern")?;
        match path.dash(&dash, res) {
            Some(p) => p,
            None => return Ok(vec![]),
        }
    };
    let custom = s.start_cap.is_some() || s.end_cap.is_some() || native_cap(s.cap).is_none();
    let stroke = Stroke {
        width,
        miter_limit: s.miter_limit,
        line_cap: if custom {
            tiny_skia::LineCap::Butt
        } else {
            native_cap(s.cap).unwrap()
        },
        line_join: join(s.join),
        dash: None,
    };
    let mut out: Vec<Path> = source.stroke(&stroke, res).into_iter().collect();
    if custom {
        let figures = open_subpaths(path);
        let dash_cap = end_cap(s.cap);
        for ends in open_subpaths(&source) {
            for (point, dir, is_start) in [
                (ends.start, ends.start_dir, true),
                (ends.end, ends.end_dir, false),
            ] {
                let original = figures.iter().any(|f| {
                    if is_start {
                        near(f.start, point)
                    } else {
                        near(f.end, point)
                    }
                });
                let cap = if original {
                    if is_start { s.start_cap } else { s.end_cap }.unwrap_or(dash_cap)
                } else {
                    dash_cap
                };
                let (filled, line) = cap_geometry(cap, point, dir, width);
                out.extend(filled);
                if let Some(line) = line {
                    out.extend(line.stroke(
                        &Stroke {
                            width,
                            line_cap: tiny_skia::LineCap::Butt,
                            ..stroke.clone()
                        },
                        res,
                    ));
                }
            }
        }
    }
    Ok(out)
}
fn all_closed(path: &Path) -> bool {
    open_subpaths(path).is_empty()
}
/// Coverage of a filled or stroked path in device space.
pub(crate) fn coverage(
    size: [u32; 2],
    commands: &[PathCommand],
    m: [f32; 6],
    fill: Option<bool>,
    stroke: Option<&VectorStroke>,
    anti_alias: bool,
) -> Result<Option<Mask>> {
    let path = crate::vector_geometry::build_path(commands)?;
    let mut mask = Mask::new(size[0], size[1]).context("vector coverage allocation")?;
    let t = ts(m);
    if let Some(even_odd) = fill {
        mask.fill_path(&path, rule(even_odd), anti_alias, t);
        return Ok(Some(mask));
    }
    let Some(s) = stroke else { return Ok(None) };
    let closed = all_closed(&path);
    if s.side != 0 || !s.compound.is_empty() || (closed && (s.inset || s.outset)) {
        let bands = if s.compound.is_empty() { &[0., 1.][..] } else { &s.compound[..] };
        let origin = if s.side < 0 { 1. } else if s.side > 0 { 0. } else if !closed { 0.5 } else if s.inset { 0. } else if s.outset { 1. } else { 0.5 };
        let symmetric = origin == 0.5 && bands.iter().zip(bands.iter().rev())
            .all(|(a, b)| (a + b - 1.).abs() < 1e-6);
        // Subtract nested stroked outlines, then select the side of the path.
        // Symmetric bands only need a single pass, including across open caps.
        let mut side = Mask::new(size[0], size[1]).context("pen side mask")?;
        let mut ring = Mask::new(size[0], size[1]).context("pen band mask")?;
        let mut edge = Mask::new(size[0], size[1]).context("pen edge mask")?;
        let mut outline = s.clone();
        outline.inset = false;
        outline.outset = false;
        outline.side = 0;
        outline.compound.clear();
        let width = if s.width > 0. { s.width } else {
            1. / tiny_skia::PathStroker::compute_resolution_scale(&t)
        };
        if !symmetric {
            if closed && s.side == 0 {
                side.fill_path(&path, FillRule::Winding, anti_alias, t);
            } else {
                compound::side_mask(&mut side, &path, s, width, t, anti_alias)?;
            }
        }
        let mut raster = |radius: f32, output: &mut Mask| -> Result<()> {
            output.clear();
            if radius > 0. {
                outline.width = 2. * radius * width;
                for p in stroke_outlines(&path, &outline, t)? {
                    output.fill_path(&p, FillRule::Winding, anti_alias, t);
                }
            }
            Ok(())
        };
        for pair in bands.chunks_exact(2) {
            for inside in [true, false] {
                if symmetric && !inside { continue; }
                let (near, far) = if inside {
                    ((pair[0] - origin).max(0.), pair[1] - origin)
                } else {
                    ((origin - pair[1]).max(0.), origin - pair[0])
                };
                if far <= near { continue; }
                raster(far, &mut ring)?;
                raster(near, &mut edge)?;
                for (i, dst) in mask.data_mut().iter_mut().enumerate() {
                    let value = ring.data()[i].saturating_sub(edge.data()[i]);
                    let factor = if symmetric { 255 } else if inside { side.data()[i] } else { 255 - side.data()[i] };
                    *dst = dst.saturating_add(((u16::from(value) * u16::from(factor) + 127) / 255) as u8);
                }
            }
        }
    } else {
        for outline in stroke_outlines(&path, s, t)? {
            mask.fill_path(&outline, FillRule::Winding, anti_alias, t);
        }
    }
    Ok(Some(mask))
}
/// Tight device bounds of what `coverage` would paint, before clipping to a
/// canvas: fill geometry, or the stroke outlines including caps.
pub fn painted_bounds(
    commands: &[PathCommand],
    m: [f32; 6],
    stroke: Option<&VectorStroke>,
) -> Result<Option<[f32; 4]>> {
    let path = crate::vector_geometry::build_path(commands)?;
    let t = ts(m);
    let paths = match stroke {
        None => vec![path],
        Some(s) if s.inset && all_closed(&path) => vec![path],
        Some(s) if s.side != 0 && matches!(commands, [PathCommand::Move { .. }, PathCommand::Line { .. }]) => {
            let Some(line) = open_subpaths(&path).pop() else { return Ok(None) };
            let offset = f32::from(s.side) * s.width * 0.5;
            let normal = Transform::from_translate(-line.end_dir.y * offset, line.end_dir.x * offset);
            let shifted = path.transform(normal).context("directed stroke bounds")?;
            stroke_outlines(&shifted, s, t)?
        }
        Some(s) if s.side != 0 || (s.outset && all_closed(&path)) => {
            let mut outer = s.clone();
            outer.width *= 2.;
            stroke_outlines(&path, &outer, t)?
        }
        Some(s) => stroke_outlines(&path, s, t)?,
    };
    let mut out: Option<[f32; 4]> = None;
    for p in paths {
        let Some(p) = p.transform(t) else { continue };
        let r = p.compute_tight_bounds().unwrap_or(p.bounds());
        let b = [r.x(), r.y(), r.width(), r.height()];
        out = Some(out.map_or(b, |o| crate::vector_geometry::union_bounds(o, b)));
    }
    Ok(out)
}

fn premul(c: [u8; 4]) -> [u8; 4] {
    let a = u16::from(c[3]);
    [
        ((u16::from(c[0]) * a + 127) / 255) as u8,
        ((u16::from(c[1]) * a + 127) / 255) as u8,
        ((u16::from(c[2]) * a + 127) / 255) as u8,
        c[3],
    ]
}
fn hatch_tile(style: VectorHatch, fore: [u8; 4], back: [u8; 4]) -> Result<Pixmap> {
    let mut tile = Pixmap::new(8, 8).context("hatch tile")?;
    let (f, b) = (premul(fore), premul(back));
    for (y, row) in style.rows().iter().enumerate() {
        for x in 0..8 {
            let on = row & (0x80 >> x) != 0;
            let at = (y * 8 + x) * 4;
            tile.data_mut()[at..at + 4].copy_from_slice(if on { &f } else { &b });
        }
    }
    Ok(tile)
}
/// Texture tile: the source rectangle, mirrored per wrap, with a transparent
/// one-pixel margin for clamp. Returns the tile and its tile-space offset.
fn texture_tile(bitmap: &Pixmap, source: [f32; 4], wrap: VectorWrap) -> Result<(Pixmap, f32)> {
    let [sx, sy, sw, sh] = source;
    let (x0, y0) = (sx.floor().max(0.) as u32, sy.floor().max(0.) as u32);
    let w = (sw.round() as u32).clamp(1, bitmap.width() - x0.min(bitmap.width() - 1));
    let h = (sh.round() as u32).clamp(1, bitmap.height() - y0.min(bitmap.height() - 1));
    let (fx, fy) = match wrap {
        VectorWrap::TileFlipX => (2, 1),
        VectorWrap::TileFlipY => (1, 2),
        VectorWrap::TileFlipXy => (2, 2),
        _ => (1, 1),
    };
    let margin = u32::from(wrap == VectorWrap::Clamp);
    let mut tile = Pixmap::new(w * fx + margin * 2, h * fy + margin * 2).context("texture tile")?;
    let tw = tile.width() as usize;
    for ty in 0..h * fy {
        for tx in 0..w * fx {
            let mut u = tx % w;
            let mut v = ty % h;
            if tx >= w {
                u = w - 1 - u;
            }
            if ty >= h {
                v = h - 1 - v;
            }
            let from = (((y0 + v) * bitmap.width() + x0 + u) * 4) as usize;
            let to = (((ty + margin) as usize) * tw + (tx + margin) as usize) * 4;
            let px: [u8; 4] = bitmap.data()[from..from + 4].try_into().unwrap();
            tile.data_mut()[to..to + 4].copy_from_slice(&px);
        }
    }
    Ok((tile, margin as f32))
}
fn invert(m: [f32; 6]) -> Option<[f32; 6]> {
    let det = m[0] * m[3] - m[1] * m[2];
    if det.abs() < 1e-12 {
        return None;
    }
    let (a, b, c, d) = (m[3] / det, -m[1] / det, -m[2] / det, m[0] / det);
    Some([a, b, c, d, -(a * m[4] + c * m[5]), -(b * m[4] + d * m[5])])
}
fn mix(a: [f32; 4], b: [f32; 4], t: f32) -> [f32; 4] {
    [0, 1, 2, 3].map(|i| a[i] + (b[i] - a[i]) * t)
}
fn color_f(c: [u8; 4]) -> [f32; 4] {
    c.map(f32::from)
}
/// Piecewise-linear lookup of (position, value) pairs; identity when empty.
fn curve(points: &[[f32; 2]], t: f32) -> f32 {
    if points.is_empty() {
        return t;
    }
    if t <= points[0][0] {
        return points[0][1];
    }
    for w in points.windows(2) {
        if t <= w[1][0] {
            let span = w[1][0] - w[0][0];
            let k = if span > 0. { (t - w[0][0]) / span } else { 1. };
            return w[0][1] + (w[1][1] - w[0][1]) * k;
        }
    }
    points[points.len() - 1][1]
}
fn stops_at(stops: &[VectorGradientStop], t: f32) -> [f32; 4] {
    if t <= stops[0].offset {
        return color_f(stops[0].color);
    }
    for w in stops.windows(2) {
        if t <= w[1].offset {
            let span = w[1].offset - w[0].offset;
            let k = if span > 0. { (t - w[0].offset) / span } else { 1. };
            return mix(color_f(w[0].color), color_f(w[1].color), k);
        }
    }
    color_f(stops[stops.len() - 1].color)
}
// Find the radius of the focus polygon along the ray from the centre to
// the sampled outer edge. Anisotropic scaling can change which edge is hit.
fn focus_radius(points: &[[f32; 2]], center: [f32; 2], scale: [f32; 2], ray: [f32; 2]) -> f32 {
    if scale[0] == scale[1] {
        return scale[0];
    }
    let local = |p: [f32; 2]| [(p[0] - center[0]) * scale[0], (p[1] - center[1]) * scale[1]];
    let cross = |a: [f32; 2], b: [f32; 2]| a[0] * b[1] - a[1] * b[0];
    let mut a = local(*points.last().unwrap());
    let mut radius = 0_f32;
    for &p in points {
        let b = local(p);
        let edge = [b[0] - a[0], b[1] - a[1]];
        let det = cross(ray, edge);
        if det.abs() > 1e-8 {
            let t = cross(a, ray) / det;
            if (-1e-5..=1.00001).contains(&t) {
                radius = radius.max(cross(a, edge) / det);
            }
        } else if cross(a, ray).abs() < 1e-8 {
            // A zero scale collapses the polygon onto one axis.
            let axis = usize::from(ray[1].abs() > ray[0].abs());
            if ray[axis] != 0. {
                radius = radius.max(a[axis] / ray[axis]);
            }
        }
        a = b;
    }
    radius.min(1.)
}

/// Evaluate a path-gradient brush at a brush-space point. None is outside.
pub(crate) fn path_gradient_at(
    points: &[[f32; 2]],
    center: [f32; 2],
    center_color: [u8; 4],
    surround: &[[u8; 4]],
    focus: [f32; 2],
    gamma: bool,
    blend: &[[f32; 2]],
    preset: &[VectorGradientStop],
    p: [f32; 2],
) -> Option<[f32; 4]> {
    let n = points.len();
    let (px, py) = (p[0] - center[0], p[1] - center[1]);
    for i in 0..n {
        let a = points[i];
        let b = points[(i + 1) % n];
        let (ax, ay) = (a[0] - center[0], a[1] - center[1]);
        let (bx, by) = (b[0] - center[0], b[1] - center[1]);
        // p = u·A + v·B (relative to the centre); inside the fan when u,v ≥ 0
        // and u+v ≤ 1. The centre weight is 1-(u+v).
        let det = ax * by - ay * bx;
        if det.abs() < 1e-9 {
            continue;
        }
        let u = (px * by - py * bx) / det;
        let v = (ax * py - ay * px) / det;
        const E: f32 = -1e-4;
        if u < E || v < E || u + v > 1.0 - E {
            continue;
        }
        let s = (u + v).max(0.0);
        let edge_k = if s > 0. { v / s } else { 0. };
        let ca = color_f(surround[i.min(surround.len() - 1)]);
        let cb = color_f(surround[((i + 1) % n).min(surround.len() - 1)]);
        let inner = if s > 0. {
            focus_radius(points, center, focus, [px / s, py / s])
        } else {
            0.
        };
        let t = if s <= inner { 1. } else { ((1. - s) / (1. - inner)).max(0.) };
        return Some(if preset.is_empty() {
            let convert = |mut c: [f32; 4], power: f32| {
                if gamma {
                    for v in &mut c[..3] {
                        *v = (*v / 255.).powf(power) * 255.;
                    }
                }
                c
            };
            let edge = mix(convert(ca, 2.2), convert(cb, 2.2), edge_k);
            convert(mix(edge, convert(color_f(center_color), 2.2), curve(blend, t)), 1. / 2.2)
        } else {
            stops_at(preset, t)
        });
    }
    None
}
fn wrap_into(v: f32, lo: f32, len: f32, flip: bool) -> f32 {
    let k = ((v - lo) / len).floor();
    let mut r = v - lo - k * len;
    if flip && (k as i64).rem_euclid(2) == 1 {
        r = len - r;
    }
    lo + r
}
#[allow(clippy::too_many_arguments)]
fn path_gradient_pixmap(
    size: [u32; 2],
    mask: &Mask,
    device_to_brush: [f32; 6],
    points: &[[f32; 2]],
    center: [f32; 2],
    center_color: [u8; 4],
    surround: &[[u8; 4]],
    focus: [f32; 2],
    gamma: bool,
    blend: &[[f32; 2]],
    preset: &[VectorGradientStop],
    wrap: VectorWrap,
    check: &dyn Fn() -> Result<()>,
) -> Result<Pixmap> {
    let mut out = Pixmap::new(size[0], size[1]).context("path gradient allocation")?;
    let (mut lo, mut hi) = ([f32::MAX; 2], [f32::MIN; 2]);
    for p in points {
        for k in 0..2 {
            lo[k] = lo[k].min(p[k]);
            hi[k] = hi[k].max(p[k]);
        }
    }
    let span = [hi[0] - lo[0], hi[1] - lo[1]];
    let m = device_to_brush;
    let w = size[0] as usize;
    for y in 0..size[1] as usize {
        if y % 64 == 0 {
            check()?;
        }
        for x in 0..w {
            if mask.data()[y * w + x] == 0 {
                continue;
            }
            let (dx, dy) = (x as f32 + 0.5, y as f32 + 0.5);
            let mut q = [
                m[0] * dx + m[2] * dy + m[4],
                m[1] * dx + m[3] * dy + m[5],
            ];
            if wrap != VectorWrap::Clamp && span[0] > 0. && span[1] > 0. {
                let (flip_x, flip_y) = match wrap {
                    VectorWrap::TileFlipX => (true, false),
                    VectorWrap::TileFlipY => (false, true),
                    VectorWrap::TileFlipXy => (true, true),
                    _ => (false, false),
                };
                q = [
                    wrap_into(q[0], lo[0], span[0], flip_x),
                    wrap_into(q[1], lo[1], span[1], flip_y),
                ];
            }
            let Some(c) = path_gradient_at(
                points,
                center,
                center_color,
                surround,
                focus,
                gamma,
                blend,
                preset,
                q,
            ) else {
                continue;
            };
            let c = c.map(|v| v.round().clamp(0., 255.) as u8);
            let at = (y * w + x) * 4;
            out.data_mut()[at..at + 4].copy_from_slice(&premul(c));
        }
    }
    Ok(out)
}
/// Paint `brush` (in path space under `m`) through `mask`.
pub(crate) fn paint_masked(
    target: &mut Pixmap,
    brush: &VectorBrush,
    m: [f32; 6],
    mask: &Mask,
    bitmaps: &BTreeMap<u32, Pixmap>,
    check: &dyn Fn() -> Result<()>,
) -> Result<()> {
    let size = [target.width(), target.height()];
    let full = Rect::from_xywh(0., 0., size[0] as f32, size[1] as f32).context("vector canvas")?;
    let fill_with = |target: &mut Pixmap, shader: Shader| {
        let p = Paint {
            shader,
            anti_alias: false,
            ..Paint::default()
        };
        target.fill_rect(full, &p, Transform::identity(), Some(mask));
    };
    match brush {
        VectorBrush::Hatch { style, fore, back } => {
            let tile = hatch_tile(*style, *fore, *back)?;
            let shader = tiny_skia::Pattern::new(
                tile.as_ref(),
                SpreadMode::Repeat,
                FilterQuality::Nearest,
                1.,
                Transform::identity(),
            );
            fill_with(target, shader);
        }
        VectorBrush::Texture {
            id,
            source,
            wrap,
            transform: t,
            smoothing,
        } => {
            let bitmap = bitmaps.get(id).context("vector texture missing")?;
            let (tile, margin) = texture_tile(bitmap, *source, *wrap)?;
            let local = Transform::from_translate(-margin, -margin)
                .post_concat(ts(*t))
                .post_concat(ts(m));
            let shader = tiny_skia::Pattern::new(
                tile.as_ref(),
                if *wrap == VectorWrap::Clamp {
                    SpreadMode::Pad
                } else {
                    SpreadMode::Repeat
                },
                quality(*smoothing),
                1.,
                local,
            );
            fill_with(target, shader);
        }
        VectorBrush::PathGradient {
            points,
            center,
            center_color,
            surround,
            focus,
            focus_y,
            gamma,
            blend,
            preset,
            wrap,
            transform: t,
        } => {
            let brush_to_device = concat(m, *t)?;
            let device_to_brush = invert(brush_to_device).context("singular path gradient")?;
            let pm = path_gradient_pixmap(
                size,
                mask,
                device_to_brush,
                points,
                *center,
                *center_color,
                surround,
                [*focus, focus_y.unwrap_or(*focus)],
                *gamma,
                blend,
                preset,
                *wrap,
                check,
            )?;
            target.draw_pixmap(
                0,
                0,
                pm.as_ref(),
                &PixmapPaint::default(),
                Transform::identity(),
                Some(mask),
            );
        }
        other => {
            let mut p = paint(other, bitmaps)?;
            p.shader.transform(ts(m));
            fill_with(target, p.shader);
        }
    }
    Ok(())
}
