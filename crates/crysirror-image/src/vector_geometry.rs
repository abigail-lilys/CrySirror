// Copyright (c) 2026 CrySirror contributors.
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. A copy is available at https://mozilla.org/MPL/2.0/.
//! Shared vector authoring geometry and exact filled-path bounds.
use crate::vector::{PathCommand, VectorPath};
use anyhow::{Context, Result, ensure};
pub type Affine2 = [f32; 6];
pub const IDENTITY: Affine2 = [1., 0., 0., 1., 0., 0.];
/// Validate finite invertible affine coordinates, shared with VectorPath.
pub fn validate_affine(m: Affine2) -> Result<()> {
    ensure!(
        m.iter().all(|v| v.is_finite() && v.abs() <= 1_000_000.),
        "vector transform"
    );
    ensure!(
        (m[0] * m[3] - m[1] * m[2]).abs() > 1e-8,
        "singular vector transform"
    );
    Ok(())
}
/// Apply first, then second. This is GDI+'s row-vector Append order, expressed
/// in the engine's six-value affine convention. No VM policy is involved.
pub fn append_affine(first: Affine2, second: Affine2) -> Result<Affine2> {
    validate_affine(first)?;
    validate_affine(second)?;
    let [a, b, c, d, e, f] = first;
    let [g, h, i, j, k, l] = second;
    let out = [
        g * a + i * b,
        h * a + j * b,
        g * c + i * d,
        h * c + j * d,
        g * e + i * f + k,
        h * e + j * f + l,
    ];
    validate_affine(out)?;
    Ok(out)
}
pub fn translation(x: f32, y: f32) -> Result<Affine2> {
    let m = [1., 0., 0., 1., x, y];
    validate_affine(m)?;
    Ok(m)
}
pub fn scaling(x: f32, y: f32) -> Result<Affine2> {
    let m = [x, 0., 0., y, 0., 0.];
    validate_affine(m)?;
    Ok(m)
}
pub fn rotation(degrees: f32) -> Result<Affine2> {
    ensure!(
        degrees.is_finite() && degrees.abs() <= 1_000_000.,
        "vector angle"
    );
    let (s, c) = degrees.to_radians().sin_cos();
    Ok([c, s, -s, c, 0., 0.])
}
/// Filled rectangle contour. Nonpositive dimensions are an explicit unsupported
/// geometry rather than a fabricated draw/bounds success.
pub fn rectangle([x, y, w, h]: [f32; 4]) -> Result<Vec<PathCommand>> {
    ensure!(
        [x, y, w, h]
            .iter()
            .all(|v| v.is_finite() && v.abs() <= 1_000_000.)
            && w > 0.
            && h > 0.,
        "vector rectangle"
    );
    polygon(&[[x, y], [x + w, y], [x + w, y + h], [x, y + h]], true)
}
pub fn polygon(points: &[[f32; 2]], closed: bool) -> Result<Vec<PathCommand>> {
    let minimum = if closed { 3 } else { 2 };
    ensure!(
        points.len() >= minimum && points.len() <= 8190,
        "vector point budget"
    );
    ensure!(
        points
            .iter()
            .flatten()
            .all(|v| v.is_finite() && v.abs() <= 1_000_000.),
        "vector point"
    );
    let mut out = vec![PathCommand::Move { to: points[0] }];
    out.extend(points[1..].iter().map(|p| PathCommand::Line { to: *p }));
    if closed {
        out.push(PathCommand::Close)
    }
    Ok(out)
}
/// Append a connected polyline or start a new figure, retaining logical path
/// state separately from raster output. Callers keep the original figure flag.
pub fn append_polyline(
    commands: &mut Vec<PathCommand>,
    points: &[[f32; 2]],
    new_figure: bool,
) -> Result<()> {
    let incoming = polygon(points, false)?;
    ensure!(
        commands.len() + incoming.len() <= 8192,
        "vector command budget"
    );
    if commands.is_empty() || new_figure || matches!(commands.last(), Some(PathCommand::Close)) {
        commands.extend(incoming)
    } else {
        commands.push(PathCommand::Line { to: points[0] });
        commands.extend(incoming.into_iter().skip(1));
    }
    Ok(())
}
pub(crate) fn build_path(commands: &[PathCommand]) -> Result<tiny_skia::Path> {
    let mut b = tiny_skia::PathBuilder::new();
    for c in commands {
        match *c {
            PathCommand::Move { to } => b.move_to(to[0], to[1]),
            PathCommand::Line { to } => b.line_to(to[0], to[1]),
            PathCommand::Quad { control, to } => b.quad_to(control[0], control[1], to[0], to[1]),
            PathCommand::Cubic {
                control1,
                control2,
                to,
            } => b.cubic_to(
                control1[0],
                control1[1],
                control2[0],
                control2[1],
                to[0],
                to[1],
            ),
            PathCommand::Close => b.close(),
        }
    }
    b.finish().context("empty vector geometry")
}
/// Exact axis-aligned filled geometry bounds after the affine transform.
/// Stroke extents are deliberately excluded. Curves use tiny-skia's extrema
/// solver; polygon/rectangle bounds are exact up to f32 arithmetic.
pub fn fill_bounds(commands: &[PathCommand], transform: Affine2) -> Result<[f32; 4]> {
    let p = VectorPath {
        commands: commands.to_vec(),
        fill: Some([0; 4]),
        stroke: None,
        transform,
        even_odd: true,
    };
    p.validate()?;
    let [a, b, c, d, e, f] = transform;
    let path = build_path(commands)?
        .transform(tiny_skia::Transform::from_row(a, b, c, d, e, f))
        .context("transformed vector path")?;
    let r = path.compute_tight_bounds().context("vector bounds")?;
    Ok([r.x(), r.y(), r.width(), r.height()])
}
pub fn union_bounds(a: [f32; 4], b: [f32; 4]) -> [f32; 4] {
    let x = a[0].min(b[0]);
    let y = a[1].min(b[1]);
    [
        x,
        y,
        (a[0] + a[2]).max(b[0] + b[2]) - x,
        (a[1] + a[3]).max(b[1] + b[3]) - y,
    ]
}

// ---------------------------------------------------------------------------
// GDI+-style figure builders. Invalid native input (wrong point counts) yields
// an empty figure: GDI+ returns InvalidParameter and adds nothing, and callers
// that ignore the status draw nothing.
// ---------------------------------------------------------------------------

fn finite_pts(points: &[[f32; 2]]) -> bool {
    points.len() <= 8190 && points.iter().flatten().all(|v| v.is_finite() && v.abs() <= 1_000_000.)
}
/// Rectangle contour in GDI+ order (any sign of width/height).
pub fn gdi_rectangle([x, y, w, h]: [f32; 4]) -> Vec<PathCommand> {
    if ![x, y, w, h].iter().all(|v| v.is_finite() && v.abs() <= 1_000_000.) {
        return vec![];
    }
    vec![
        PathCommand::Move { to: [x, y] },
        PathCommand::Line { to: [x + w, y] },
        PathCommand::Line { to: [x + w, y + h] },
        PathCommand::Line { to: [x, y + h] },
        PathCommand::Close,
    ]
}
/// Closed polygon; fewer than three points adds nothing.
pub fn gdi_polygon(points: &[[f32; 2]]) -> Vec<PathCommand> {
    if points.len() < 3 || !finite_pts(points) {
        return vec![];
    }
    polygon(points, true).unwrap_or_default()
}
/// Open polyline; fewer than two points adds nothing.
pub fn gdi_lines(points: &[[f32; 2]]) -> Vec<PathCommand> {
    if points.len() < 2 || !finite_pts(points) {
        return vec![];
    }
    polygon(points, false).unwrap_or_default()
}
/// Cubic Bézier chain: 3n+1 points.
pub fn gdi_beziers(points: &[[f32; 2]]) -> Vec<PathCommand> {
    if points.len() < 4 || (points.len() - 1) % 3 != 0 || !finite_pts(points) {
        return vec![];
    }
    let mut out = vec![PathCommand::Move { to: points[0] }];
    for c in points[1..].chunks_exact(3) {
        out.push(PathCommand::Cubic {
            control1: c[0],
            control2: c[1],
            to: c[2],
        });
    }
    out
}
/// GDI+ angles are measured on the stretched ellipse: convert a polar angle
/// (degrees) to the parametric angle of the unit circle (radians), keeping the
/// number of whole turns.
fn unstretch(angle: f64, rx: f64, ry: f64) -> f64 {
    let a = angle.to_radians();
    if a.cos().abs() < 1e-5 || a.sin().abs() < 1e-5 {
        return a;
    }
    let mut s = (a.sin() / ry.abs()).atan2(a.cos() / rx.abs());
    let turns = (a / std::f64::consts::TAU).round() - (s / std::f64::consts::TAU).round();
    s += turns * std::f64::consts::TAU;
    s
}
/// Elliptical arc of the ellipse inscribed in (x, y, w, h), from `start`
/// sweeping `sweep` degrees (clockwise in y-down space), as cubic Béziers of
/// at most 90° each. The sweep is clamped to ±360°.
pub fn gdi_arc([x, y, w, h]: [f32; 4], start: f32, sweep: f32) -> Vec<PathCommand> {
    if ![x, y, w, h, start, sweep].iter().all(|v| v.is_finite() && v.abs() <= 1_000_000.) {
        return vec![];
    }
    let (rx, ry) = (f64::from(w) / 2., f64::from(h) / 2.);
    let (cx, cy) = (f64::from(x) + rx, f64::from(y) + ry);
    let sweep = f64::from(sweep).clamp(-360., 360.);
    let a0 = unstretch(f64::from(start), rx, ry);
    let a1 = if sweep.abs() >= 360. {
        a0 + sweep.signum() * std::f64::consts::TAU
    } else {
        unstretch(f64::from(start) + sweep, rx, ry)
    };
    let point = |t: f64| [(cx + rx * t.cos()) as f32, (cy + ry * t.sin()) as f32];
    let mut out = vec![PathCommand::Move { to: point(a0) }];
    let total = a1 - a0;
    let parts = ((total.abs() / std::f64::consts::FRAC_PI_2) - 1e-9).ceil().max(1.) as usize;
    let step = total / parts as f64;
    for i in 0..parts {
        let (t0, t1) = (a0 + step * i as f64, a0 + step * (i + 1) as f64);
        let k = 4. / 3. * ((t1 - t0) / 4.).tan();
        let (s0, c0) = t0.sin_cos();
        let (s1, c1) = t1.sin_cos();
        out.push(PathCommand::Cubic {
            control1: [(cx + rx * (c0 - k * s0)) as f32, (cy + ry * (s0 + k * c0)) as f32],
            control2: [(cx + rx * (c1 + k * s1)) as f32, (cy + ry * (s1 - k * c1)) as f32],
            to: point(t1),
        });
    }
    out
}
/// Closed ellipse starting at angle 0 (the right-most point).
pub fn gdi_ellipse(rect: [f32; 4]) -> Vec<PathCommand> {
    let mut out = gdi_arc(rect, 0., 360.);
    if !out.is_empty() {
        out.push(PathCommand::Close);
    }
    out
}
/// Pie: centre, line to the arc start, arc, close.
pub fn gdi_pie(rect: [f32; 4], start: f32, sweep: f32) -> Vec<PathCommand> {
    let arc = gdi_arc(rect, start, sweep);
    if arc.is_empty() {
        return arc;
    }
    let [x, y, w, h] = rect;
    let mut out = vec![PathCommand::Move { to: [x + w / 2., y + h / 2.] }];
    for c in arc {
        out.push(match c {
            PathCommand::Move { to } => PathCommand::Line { to },
            other => other,
        });
    }
    out.push(PathCommand::Close);
    out
}
/// Cardinal spline through `points` with GDI+ tension (0.5 is the default;
/// control points sit `tension/3` of the neighbour chord from each point).
/// `range` selects (first segment, segment count) of the full spline; the
/// neighbouring points outside the range still shape the tangents.
pub fn gdi_curve(points: &[[f32; 2]], tension: f32, range: Option<(usize, usize)>) -> Vec<PathCommand> {
    let n = points.len();
    if n < 2 || !finite_pts(points) || !tension.is_finite() {
        return vec![];
    }
    let (first, count) = range.unwrap_or((0, n - 1));
    if count == 0 || first.checked_add(count).is_none_or(|end| end > n - 1) {
        return vec![];
    }
    let t = tension / 3.;
    let tangent = |i: usize| -> [f32; 2] {
        let prev = points[i.saturating_sub(1)];
        let next = points[(i + 1).min(n - 1)];
        // End points use their single neighbour chord.
        [(next[0] - prev[0]) * t, (next[1] - prev[1]) * t]
    };
    let mut out = vec![PathCommand::Move { to: points[first] }];
    for i in first..first + count {
        let (a, b) = (points[i], points[i + 1]);
        let (ta, tb) = (tangent(i), tangent(i + 1));
        out.push(PathCommand::Cubic {
            control1: [a[0] + ta[0], a[1] + ta[1]],
            control2: [b[0] - tb[0], b[1] - tb[1]],
            to: b,
        });
    }
    out
}
/// Closed cardinal spline (wrapping neighbours); needs at least three points.
pub fn gdi_closed_curve(points: &[[f32; 2]], tension: f32) -> Vec<PathCommand> {
    let n = points.len();
    if n < 3 || !finite_pts(points) || !tension.is_finite() {
        return vec![];
    }
    let t = tension / 3.;
    let tangent = |i: usize| {
        let prev = points[(i + n - 1) % n];
        let next = points[(i + 1) % n];
        [(next[0] - prev[0]) * t, (next[1] - prev[1]) * t]
    };
    let mut out = vec![PathCommand::Move { to: points[0] }];
    for i in 0..n {
        let (a, b) = (points[i], points[(i + 1) % n]);
        let (ta, tb) = (tangent(i), tangent((i + 1) % n));
        out.push(PathCommand::Cubic {
            control1: [a[0] + ta[0], a[1] + ta[1]],
            control2: [b[0] - tb[0], b[1] - tb[1]],
            to: b,
        });
    }
    out.push(PathCommand::Close);
    out
}
/// Append a figure to a path the way GDI+ GraphicsPath does: an open figure
/// (arc, line, Bézier, curve) continues the current open figure with a
/// connecting line unless a new figure was started; closed figures always
/// stand alone. Returns whether the next figure must start fresh.
pub fn gdi_append(commands: &mut Vec<PathCommand>, figure: Vec<PathCommand>, new_figure: bool) -> Result<bool> {
    let Some(PathCommand::Move { to }) = figure.first().cloned() else {
        return Ok(new_figure);
    };
    ensure!(commands.len() + figure.len() <= 8192, "vector command budget");
    let closed = matches!(figure.last(), Some(PathCommand::Close));
    let open_tail = !commands.is_empty() && !matches!(commands.last(), Some(PathCommand::Close));
    if !closed && !new_figure && open_tail {
        commands.push(PathCommand::Line { to });
        commands.extend(figure.into_iter().skip(1));
    } else {
        commands.extend(figure);
    }
    Ok(closed)
}

// ---------------------------------------------------------------------------
// GDI+ matrix operations (row vectors: [m11, m12, m21, m22, dx, dy]).
// ---------------------------------------------------------------------------

/// Combine `m` with `op`: prepend applies `op` first, append applies it last.
pub fn combine(m: Affine2, op: Affine2, append: bool) -> Affine2 {
    let (first, second) = if append { (m, op) } else { (op, m) };
    let [a, b, c, d, e, f] = first;
    let [g, h, i, j, k, l] = second;
    [
        g * a + i * b,
        h * a + j * b,
        g * c + i * d,
        h * c + j * d,
        g * e + i * f + k,
        h * e + j * f + l,
    ]
}
/// Shear: x' = x + sx·y, y' = sy·x + y.
pub fn shearing(sx: f32, sy: f32) -> Affine2 {
    [1., sy, sx, 1., 0., 0.]
}
/// Rotation about a point.
pub fn rotation_at(degrees: f32, center: [f32; 2]) -> Result<Affine2> {
    let r = rotation(degrees)?;
    let to = [1., 0., 0., 1., -center[0], -center[1]];
    let back = [1., 0., 0., 1., center[0], center[1]];
    Ok(combine(combine(to, r, true), back, true))
}
pub fn invert_affine(m: Affine2) -> Option<Affine2> {
    let det = f64::from(m[0]) * f64::from(m[3]) - f64::from(m[1]) * f64::from(m[2]);
    if !det.is_finite() || det.abs() < 1e-12 {
        return None;
    }
    let [a, b, c, d, e, f] = m.map(f64::from);
    let out = [d / det, -b / det, -c / det, a / det, (c * f - d * e) / det, (b * e - a * f) / det];
    let out = out.map(|v| v as f32);
    out.iter().all(|v| v.is_finite()).then_some(out)
}
pub fn transform_point(m: Affine2, p: [f32; 2]) -> [f32; 2] {
    [m[0] * p[0] + m[2] * p[1] + m[4], m[1] * p[0] + m[3] * p[1] + m[5]]
}
/// Axis-aligned bounds of a transformed rectangle.
pub fn transform_rect(m: Affine2, [x, y, w, h]: [f32; 4]) -> [f32; 4] {
    let pts = [[x, y], [x + w, y], [x, y + h], [x + w, y + h]].map(|p| transform_point(m, p));
    let (mut lo, mut hi) = (pts[0], pts[0]);
    for p in pts {
        lo = [lo[0].min(p[0]), lo[1].min(p[1])];
        hi = [hi[0].max(p[0]), hi[1].max(p[1])];
    }
    [lo[0], lo[1], hi[0] - lo[0], hi[1] - lo[1]]
}

// ---------------------------------------------------------------------------
// GDI+ gradient geometry and blend curves.
// ---------------------------------------------------------------------------

/// Linear gradient geometry: start/end in gradient space plus the transform
/// from gradient space to path space.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GradientAxis {
    pub start: [f32; 2],
    pub end: [f32; 2],
    pub transform: Affine2,
}
/// Rectangle gradient at an angle (degrees, clockwise). The axis runs from
/// the corner with the lowest projection to the one with the highest, so
/// the first colour touches one corner and the second the opposite corner.
/// A scalable angle is applied in the unit square and stretched to the
/// rectangle; otherwise the angle holds in path space.
pub fn gradient_rect_angle([x, y, w, h]: [f32; 4], angle: f32, scalable: bool) -> Option<GradientAxis> {
    if !(w.is_finite() && h.is_finite() && w != 0. && h != 0. && angle.is_finite()) {
        return None;
    }
    let (s, c) = angle.to_radians().sin_cos();
    let (rect, transform) = if scalable {
        ([0., 0., 1., 1.], [w, 0., 0., h, x, y])
    } else {
        ([x, y, w, h], IDENTITY)
    };
    let [rx, ry, rw, rh] = rect;
    let corners = [[rx, ry], [rx + rw, ry], [rx, ry + rh], [rx + rw, ry + rh]];
    let proj = |p: [f32; 2]| p[0] * c + p[1] * s;
    let lo = corners.iter().copied().min_by(|a, b| proj(*a).total_cmp(&proj(*b)))?;
    let span = corners.iter().map(|p| proj(*p)).fold(f32::MIN, f32::max) - proj(lo);
    if span.abs() < 1e-6 {
        return None;
    }
    Some(GradientAxis {
        start: lo,
        end: [lo[0] + c * span, lo[1] + s * span],
        transform,
    })
}
/// LinearGradientMode: 0 horizontal, 1 vertical, 2 forward diagonal,
/// 3 backward diagonal (diagonals stretch with the rectangle).
pub fn gradient_rect_mode(rect: [f32; 4], mode: i64) -> Option<GradientAxis> {
    match mode {
        0 => gradient_rect_angle(rect, 0., false),
        1 => gradient_rect_angle(rect, 90., false),
        2 => gradient_rect_angle(rect, 45., true),
        3 => gradient_rect_angle(rect, 135., true),
        _ => None,
    }
}
/// Triangular blend: factor 0 at both ends, `scale` at `focus`.
pub fn triangular_blend(focus: f32, scale: f32) -> Vec<[f32; 2]> {
    let mut out = vec![];
    if focus != 0. {
        out.push([0., 0.]);
    }
    out.push([focus, scale]);
    if focus != 1. {
        out.push([1., 0.]);
    }
    out
}
fn erf(x: f64) -> f64 {
    // Abramowitz & Stegun 7.1.26 (|error| < 1.5e-7).
    let t = 1. / (1. + 0.327_591_1 * x.abs());
    let y = 1.
        - (((((1.061_405_429 * t - 1.453_152_027) * t) + 1.421_413_741) * t - 0.284_496_736) * t
            + 0.254_829_592)
            * t
            * (-x * x).exp();
    if x >= 0. { y } else { -y }
}
/// Bell-shaped blend: a normal-distribution rise to `scale` at `focus` and
/// fall back to 0, two standard deviations each side, sampled at 16 steps.
pub fn bell_blend(focus: f32, scale: f32) -> Vec<[f32; 2]> {
    const STEPS: usize = 16;
    let range = 2. / 2f64.sqrt();
    let min = erf(-range);
    let k = f64::from(scale) / (-2. * min);
    let (focus64, mut out) = (f64::from(focus), vec![]);
    if focus != 0. {
        out.push([0., 0.]);
        for i in 1..STEPS {
            let u = i as f64 / STEPS as f64;
            out.push([(focus64 * u) as f32, (k * (erf(2. * range * u - range) - min)) as f32]);
        }
    }
    out.push([focus, scale]);
    if focus != 1. {
        for i in 1..STEPS {
            let u = i as f64 / STEPS as f64;
            out.push([
                (focus64 + (1. - focus64) * u) as f32,
                (k * (erf(range - 2. * range * u) - min)) as f32,
            ]);
        }
        out.push([1., 0.]);
    }
    out
}
fn lerp_color(a: [u8; 4], b: [u8; 4], t: f32, gamma: bool) -> [u8; 4] {
    let t = t.clamp(0., 1.);
    [0, 1, 2, 3].map(|i| {
        let (x, y) = (f32::from(a[i]) / 255., f32::from(b[i]) / 255.);
        let v = if gamma && i < 3 {
            (x.powf(2.2) + (y.powf(2.2) - x.powf(2.2)) * t).powf(1. / 2.2)
        } else {
            x + (y - x) * t
        };
        (v * 255.).round().clamp(0., 255.) as u8
    })
}
/// Gradient stops for a two-colour gradient with an optional blend curve of
/// (position, factor) pairs and optional gamma-correct (2.2) interpolation.
/// Gamma interpolation is approximated with eight stops per segment.
pub fn blend_stops(
    c1: [u8; 4],
    c2: [u8; 4],
    blend: &[[f32; 2]],
    gamma: bool,
) -> Vec<crysirror_core::vector_scene::VectorGradientStop> {
    use crysirror_core::vector_scene::VectorGradientStop as Stop;
    let curve: Vec<[f32; 2]> = if blend.is_empty() { vec![[0., 0.], [1., 1.]] } else { blend.to_vec() };
    let mut out = vec![];
    for (i, w) in curve.windows(2).enumerate() {
        let steps = if gamma { 8 } else { 1 };
        for k in 0..=steps {
            if i > 0 && k == 0 {
                continue;
            }
            let u = k as f32 / steps as f32;
            let pos = w[0][0] + (w[1][0] - w[0][0]) * u;
            let f = w[0][1] + (w[1][1] - w[0][1]) * u;
            out.push(Stop { offset: pos.clamp(0., 1.), color: lerp_color(c1, c2, f, gamma) });
        }
    }
    if out.len() == 1 {
        out.push(out[0].clone());
    }
    out.truncate(64);
    out
}
/// Preset (interpolation) colours at positions; gamma subdivision as above.
pub fn preset_stops(
    colors: &[[u8; 4]],
    positions: &[f32],
    gamma: bool,
) -> Vec<crysirror_core::vector_scene::VectorGradientStop> {
    use crysirror_core::vector_scene::VectorGradientStop as Stop;
    let n = colors.len().min(positions.len());
    let mut out = vec![];
    for i in 0..n.saturating_sub(1) {
        let steps = if gamma { 4 } else { 1 };
        for k in 0..=steps {
            if i > 0 && k == 0 {
                continue;
            }
            let u = k as f32 / steps as f32;
            let pos = positions[i] + (positions[i + 1] - positions[i]) * u;
            out.push(Stop { offset: pos.clamp(0., 1.), color: lerp_color(colors[i], colors[i + 1], u, gamma) });
        }
    }
    out.truncate(64);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn authoring_and_append_order_have_independent_geometry_bounds() {
        let p = rectangle([1., 2., 3., 4.]).unwrap();
        let m = append_affine(scaling(2., 3.).unwrap(), translation(10., -4.).unwrap()).unwrap();
        assert_eq!(fill_bounds(&p, m).unwrap(), [12., 2., 6., 12.]);
        assert_eq!(
            union_bounds([1., 2., 3., 4.], [0., 1., 8., 2.]),
            [0., 1., 8., 5.]
        );
        assert!(scaling(0., 1.).is_err());
    }
    #[test]
    fn gdi_figures_follow_graphics_path_rules() {
        // A full ellipse is four Béziers through the axis extremes.
        let e = gdi_ellipse([0., 0., 20., 10.]);
        assert_eq!(e.len(), 6);
        assert!(matches!(e[0], PathCommand::Move { to: [20., 5.] }));
        assert_eq!(fill_bounds(&e, IDENTITY).unwrap().map(|v| v.round()), [0., 0., 20., 10.]);
        // 45° on a stretched ellipse is the polar angle, not the parameter.
        let a = gdi_arc([0., 0., 40., 20.], 45., 0.001);
        let PathCommand::Move { to } = a[0] else { panic!() };
        assert!((to[0] - 20.).abs() > 0.1 && ((to[1] - 10.) - (to[0] - 20.)).abs() < 0.01);
        // Wrong Bézier counts add nothing; arcs continue an open figure.
        assert!(gdi_beziers(&[[0., 0.], [1., 1.], [2., 2.]]).is_empty());
        let mut path = vec![];
        let fresh = gdi_append(&mut path, gdi_lines(&[[0., 0.], [5., 0.]]), true).unwrap();
        gdi_append(&mut path, gdi_lines(&[[5., 5.], [0., 5.]]), fresh).unwrap();
        assert_eq!(path.iter().filter(|c| matches!(c, PathCommand::Move { .. })).count(), 1);
        let closed = gdi_append(&mut path, gdi_rectangle([0., 0., 1., 1.]), false).unwrap();
        assert!(closed);
        // Curves pass through every point.
        let c = gdi_curve(&[[0., 0.], [10., 10.], [20., 0.]], 0.5, None);
        assert!(matches!(c[1], PathCommand::Cubic { to: [10., 10.], .. }));
        assert_eq!(gdi_curve(&[[0., 0.], [1., 1.]], 0.5, Some((1, 1))).len(), 0);
    }
    #[test]
    fn matrix_order_and_gradient_axes() {
        let t = translation(10., 0.).unwrap();
        let s = scaling(2., 2.).unwrap();
        assert_eq!(transform_point(combine(t, s, true), [1., 0.]), [22., 0.]);
        assert_eq!(transform_point(combine(t, s, false), [1., 0.]), [12., 0.]);
        let inv = invert_affine(combine(t, s, true)).unwrap();
        assert_eq!(transform_point(inv, [22., 0.]), [1., 0.]);
        let axis = gradient_rect_mode([10., 20., 100., 50.], 0).unwrap();
        assert_eq!((axis.start, axis.end), ([10., 20.], [110., 20.]));
        let diag = gradient_rect_mode([0., 0., 100., 50.], 2).unwrap();
        assert_eq!(diag.transform, [100., 0., 0., 50., 0., 0.]);
        assert_eq!(triangular_blend(0.5, 1.), vec![[0., 0.], [0.5, 1.], [1., 0.]]);
        let bell = bell_blend(0.5, 1.);
        assert_eq!(bell.len(), 33);
        assert!((bell[16][1] - 1.).abs() < 1e-6 && bell[0][1] == 0.);
        let stops = blend_stops([0, 0, 0, 255], [255, 255, 255, 255], &triangular_blend(0.5, 1.), false);
        assert_eq!(stops.iter().map(|s| s.color[0]).collect::<Vec<_>>(), vec![0, 255, 0]);
    }
    #[test]
    fn disconnected_figures_keep_even_odd_fill_and_public_pixels() {
        let mut commands = rectangle([1., 1., 6., 6.]).unwrap();
        commands.extend(rectangle([3., 3., 2., 2.]).unwrap());
        let path = VectorPath {
            commands,
            fill: Some([20, 40, 60, 255]),
            stroke: None,
            transform: IDENTITY,
            even_odd: true,
        };
        let image = crate::ImageSurface::filled(8, 8, [0; 4])
            .unwrap()
            .draw_vector(&path, &|| Ok(()))
            .unwrap();
        assert_eq!(
            &image.rgba[(2 * 8 + 2) * 4..(2 * 8 + 2) * 4 + 4],
            &[20, 40, 60, 255]
        );
        assert_eq!(&image.rgba[(4 * 8 + 4) * 4..(4 * 8 + 4) * 4 + 4], &[0; 4]);
    }

    #[test]
    fn vector_raster_preserves_untouched_straight_pixels_exactly() {
        let original = crate::ImageSurface::filled(4, 4, [101, 37, 19, 128]).unwrap();
        let path = VectorPath {
            commands: rectangle([0., 0., 1., 1.]).unwrap(),
            fill: Some([255, 0, 0, 255]),
            stroke: None,
            transform: IDENTITY,
            even_odd: true,
        };
        let out = original.draw_vector(&path, &|| Ok(())).unwrap();
        assert_eq!(&out.rgba[..4], &[255, 0, 0, 255]);
        assert_eq!(
            &out.rgba[(3 * 4 + 3) * 4..(3 * 4 + 3) * 4 + 4],
            &[101, 37, 19, 128]
        );
    }
}

/// Transform image edge coordinates clockwise, then mirror the result on X.
/// Composing these transforms leaves the decoded asset immutable.
pub fn rotate_flip([w, h]: [u32; 2], code: u8) -> Result<(Affine2, [u32; 2])> {
    ensure!(code < 8 && w > 0 && h > 0, "invalid image orientation");
    let size = if code & 1 != 0 { [h, w] } else { [w, h] };
    let rotation = match code & 3 {
        0 => IDENTITY,
        1 => [0., 1., -1., 0., h as f32, 0.],
        2 => [-1., 0., 0., -1., w as f32, h as f32],
        _ => [0., -1., 1., 0., 0., w as f32],
    };
    let map = if code & 4 != 0 {
        append_affine(rotation, [-1., 0., 0., 1., size[0] as f32, 0.])?
    } else {
        rotation
    };
    Ok((map, size))
}

/// Convert an oriented crop to the original texture coordinates and map
/// the cropped tile's local origin back to the destination.
pub fn oriented_texture(
    orientation: Affine2,
    crop: [f32; 4],
    origin: [f32; 2],
) -> Result<([f32; 4], Affine2)> {
    let inverse = invert_affine(orientation).context("invalid image orientation")?;
    let source = transform_rect(inverse, crop);
    let transform = append_affine(translation(source[0], source[1])?, orientation)?;
    Ok((
        source,
        append_affine(transform, translation(-origin[0], -origin[1])?)?,
    ))
}

#[test]
fn oriented_crop_is_in_original_pixels() {
    let (right, size) = rotate_flip([4, 3], 1).unwrap();
    assert_eq!(size, [3, 4]);
    let (source, map) = oriented_texture(right, [1., 1., 2., 3.], [1., 1.]).unwrap();
    assert_eq!(source, [1., 0., 3., 2.]);
    assert_eq!(transform_point(map, [0.5, 0.5]), [1.5, 0.5]);
    for code in 0..8 {
        let (map, size) = rotate_flip([5, 3], code).unwrap();
        assert_eq!(
            transform_rect(map, [0., 0., 5., 3.]),
            [0., 0., size[0] as f32, size[1] as f32]
        );
    }
}
