// SPDX-License-Identifier: MPL-2.0
//! Vector paths as triangle meshes: exact fills under either rule, with
//! self-intersections and holes, and strokes with caps and joins.
use crate::{vector::PathCommand, vector_geometry::build_path};
use anyhow::{Context, Result, ensure};
use std::collections::BTreeMap;

pub use tiny_skia::{LineCap, LineJoin};

/// A triangle list. Every triangle has the same winding: clockwise as seen
/// with y pointing down.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PathMesh {
    pub points: Vec<[f32; 2]>,
    pub indices: Vec<u32>,
}

#[derive(Clone, Debug)]
pub struct StrokeStyle {
    pub width: f32,
    pub cap: LineCap,
    pub join: LineJoin,
    pub miter_limit: f32,
    /// Alternating lengths drawn and skipped, repeated along each contour. An
    /// odd list alternates its roles on every repetition.
    pub dashes: Vec<f32>,
    pub dash_offset: f32,
}

/// Limits a mesh to the filled area of a path.
#[derive(Clone, Debug)]
pub struct Clip {
    pub commands: Vec<PathCommand>,
    pub even_odd: bool,
}

/// Triangles covering the filled area inside every clip. `tolerance` is the
/// largest distance between a curve and its chords.
pub fn fill_mesh(commands: &[PathCommand], even_odd: bool, clips: &[Clip], tolerance: f32) -> Result<PathMesh> {
    clipped(&build_path(commands)?, even_odd, clips, tolerance)
}

/// Triangles covering the stroked outline inside every clip; overlaps are
/// covered once.
pub fn stroke_mesh(commands: &[PathCommand], style: &StrokeStyle, clips: &[Clip], tolerance: f32) -> Result<PathMesh> {
    let dash = if style.dashes.is_empty() {
        None
    } else {
        let mut dashes = style.dashes.clone();
        if dashes.len() % 2 == 1 {
            dashes.extend_from_within(..);
        }
        Some(tiny_skia::StrokeDash::new(dashes, style.dash_offset).context("path dash pattern")?)
    };
    let mut path = build_path(commands)?;
    let resolution = 0.25 / tolerance.max(1e-3);
    if let Some(dash) = &dash {
        path = path.dash(dash, resolution).context("path cannot be dashed")?;
    }
    let stroke = tiny_skia::Stroke { width: style.width, miter_limit: style.miter_limit, line_cap: style.cap, line_join: style.join, dash: None };
    let outline = path.stroke(&stroke, resolution).context("path cannot be stroked")?;
    clipped(&outline, false, clips, tolerance)
}

fn clipped(path: &tiny_skia::Path, even_odd: bool, clips: &[Clip], tolerance: f32) -> Result<PathMesh> {
    let mut areas = vec![(flatten(path, tolerance)?, even_odd)];
    for clip in clips {
        areas.push((flatten(&build_path(&clip.commands)?, tolerance)?, clip.even_odd));
    }
    Ok(cover(&areas))
}

type Point = [f64; 2];

pub(crate) fn flatten(path: &tiny_skia::Path, tolerance: f32) -> Result<Vec<Vec<Point>>> {
    ensure!(tolerance.is_finite() && tolerance > 0., "path tolerance");
    let point = |p: tiny_skia::Point| [f64::from(p.x), f64::from(p.y)];
    // Chord count from the control polygon's second differences.
    let steps = |bend: f64| ((bend / (8. * f64::from(tolerance))).sqrt().ceil()).clamp(1., 256.) as u32;
    let mut contours: Vec<Vec<Point>> = Vec::new();
    for segment in path.segments() {
        if let tiny_skia::PathSegment::MoveTo(p) = segment {
            contours.push(vec![point(p)]);
            continue;
        }
        let contour = contours.last_mut().context("path segment before its start")?;
        let from = *contour.last().context("empty path contour")?;
        let bend = |a: Point, b: Point, c: Point| (a[0] - 2. * b[0] + c[0]).hypot(a[1] - 2. * b[1] + c[1]);
        match segment {
            tiny_skia::PathSegment::LineTo(p) => contour.push(point(p)),
            tiny_skia::PathSegment::QuadTo(b, c) => {
                let (b, c) = (point(b), point(c));
                let n = steps(2. * bend(from, b, c));
                contour.extend((1..=n).map(|i| {
                    let t = f64::from(i) / f64::from(n);
                    let u = 1. - t;
                    std::array::from_fn(|k| u * u * from[k] + 2. * u * t * b[k] + t * t * c[k])
                }));
            }
            tiny_skia::PathSegment::CubicTo(b, c, d) => {
                let (b, c, d) = (point(b), point(c), point(d));
                let n = steps(6. * bend(from, b, c).max(bend(b, c, d)));
                contour.extend((1..=n).map(|i| {
                    let t = f64::from(i) / f64::from(n);
                    let u = 1. - t;
                    std::array::from_fn(|k| u * u * u * from[k] + 3. * u * u * t * b[k] + 3. * u * t * t * c[k] + t * t * t * d[k])
                }));
            }
            // Filling closes every contour.
            tiny_skia::PathSegment::Close | tiny_skia::PathSegment::MoveTo(_) => {}
        }
    }
    Ok(contours)
}

struct Edge {
    top: Point,
    bottom: Point,
    direction: i32,
    area: usize,
}

impl Edge {
    fn x(&self, y: f64) -> f64 {
        let t = (y - self.top[1]) / (self.bottom[1] - self.top[1]);
        self.top[0] + (self.bottom[0] - self.top[0]) * t.clamp(0., 1.)
    }
}

/// Split the plane at every vertex and crossing height; between two of them
/// the edges do not cross, so each filled span is a trapezoid. Spans between
/// the same two edges are joined across heights. A point is covered when each
/// area, given by its contours and whether it fills even-odd, contains it.
fn cover(areas: &[(Vec<Vec<Point>>, bool)]) -> PathMesh {
    let mut edges = Vec::new();
    for (area, contour) in areas.iter().enumerate().flat_map(|(i, a)| a.0.iter().map(move |c| (i, c))) {
        for (i, &a) in contour.iter().enumerate() {
            let b = contour[(i + 1) % contour.len()];
            if a[1] < b[1] {
                edges.push(Edge { top: a, bottom: b, direction: 1, area });
            } else if a[1] > b[1] {
                edges.push(Edge { top: b, bottom: a, direction: -1, area });
            }
        }
    }
    edges.sort_by(|a, b| a.top[1].total_cmp(&b.top[1]));
    let mut heights: Vec<f64> = edges.iter().flat_map(|e| [e.top[1], e.bottom[1]]).collect();
    for (i, a) in edges.iter().enumerate() {
        for b in edges[i + 1..].iter().take_while(|b| b.top[1] < a.bottom[1]) {
            let (y0, y1) = (b.top[1], a.bottom[1].min(b.bottom[1]));
            let (d0, d1) = (a.x(y0) - b.x(y0), a.x(y1) - b.x(y1));
            if d0 * d1 < 0. {
                heights.push(y0 + (y1 - y0) * d0 / (d0 - d1));
            }
        }
    }
    heights.sort_by(f64::total_cmp);
    let extent = heights.last().zip(heights.first()).map_or(0., |(b, a)| b - a);
    let same = (extent * 1e-9).max(1e-9);
    heights.dedup_by(|b, a| *b - *a <= same);

    let mut mesh = PathMesh::default();
    let mut open: BTreeMap<(usize, usize), f64> = BTreeMap::new();
    let mut active: Vec<usize> = Vec::new();
    let mut next = 0;
    let mut winding = vec![0; areas.len()];
    for band in heights.windows(2) {
        let y0 = band[0];
        let middle = (y0 + band[1]) * 0.5;
        active.retain(|&i| edges[i].bottom[1] > middle);
        while next < edges.len() && edges[next].top[1] < middle {
            if edges[next].bottom[1] > middle {
                active.push(next);
            }
            next += 1;
        }
        active.sort_by(|&a, &b| edges[a].x(middle).total_cmp(&edges[b].x(middle)));
        let mut spans = BTreeMap::new();
        winding.fill(0);
        let mut start = None;
        for &i in &active {
            winding[edges[i].area] += edges[i].direction;
            let filled = winding.iter().zip(areas).all(|(&w, area)| if area.1 { w & 1 != 0 } else { w != 0 });
            match (start, filled) {
                (None, true) => start = Some(i),
                (Some(left), false) => {
                    let from = open.remove(&(left, i)).unwrap_or(y0);
                    spans.insert((left, i), from);
                    start = None;
                }
                _ => {}
            }
        }
        for (pair, from) in std::mem::replace(&mut open, spans) {
            mesh.trapezoid(&edges, pair, from, y0);
        }
    }
    if let Some(&end) = heights.last() {
        for (pair, from) in open {
            mesh.trapezoid(&edges, pair, from, end);
        }
    }
    mesh
}

impl PathMesh {
    fn trapezoid(&mut self, edges: &[Edge], (left, right): (usize, usize), y0: f64, y1: f64) {
        let (l, r) = (&edges[left], &edges[right]);
        let base = self.points.len() as u32;
        let corners = [[l.x(y0), y0], [r.x(y0), y0], [r.x(y1), y1], [l.x(y1), y1]];
        let wide = |a: Point, b: Point| b[0] - a[0] > 1e-9;
        let (top, bottom) = (wide(corners[0], corners[1]), wide(corners[3], corners[2]));
        if !top && !bottom {
            return;
        }
        self.points.extend(corners.map(|c| [c[0] as f32, c[1] as f32]));
        if top {
            self.indices.extend([base, base + 1, base + 2]);
        }
        if bottom {
            self.indices.extend([base, base + 2, base + 3]);
        }
    }

    /// Left, top, right, bottom of the covered area.
    pub fn bounds(&self) -> Option<[f32; 4]> {
        self.points.iter().fold(None, |b: Option<[f32; 4]>, p| {
            let b = b.unwrap_or([p[0], p[1], p[0], p[1]]);
            Some([b[0].min(p[0]), b[1].min(p[1]), b[2].max(p[0]), b[3].max(p[1])])
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn polygon(points: &[[f32; 2]]) -> Vec<PathCommand> {
        let mut out: Vec<_> = points.iter().enumerate().map(|(i, &to)| if i == 0 { PathCommand::Move { to } } else { PathCommand::Line { to } }).collect();
        out.push(PathCommand::Close);
        out
    }

    fn area(mesh: &PathMesh) -> f32 {
        mesh.indices
            .chunks_exact(3)
            .map(|t| {
                let [a, b, c] = [t[0], t[1], t[2]].map(|i| mesh.points[i as usize]);
                let doubled = (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0]);
                assert!(doubled > 0., "winding {doubled}");
                doubled * 0.5
            })
            .sum()
    }

    #[test]
    fn fill_rules_differ_only_where_windings_repeat() {
        let mut path = polygon(&[[0., 0.], [10., 0.], [10., 10.], [0., 10.]]);
        path.extend(polygon(&[[2., 2.], [6., 2.], [6., 6.], [2., 6.]]));
        assert!((area(&fill_mesh(&path, false, &[], 0.1).unwrap()) - 100.).abs() < 1e-3);
        assert!((area(&fill_mesh(&path, true, &[], 0.1).unwrap()) - 84.).abs() < 1e-3);
    }

    #[test]
    fn a_crossing_polygon_covers_both_lobes() {
        let bow = polygon(&[[0., 0.], [4., 4.], [4., 0.], [0., 4.]]);
        let mesh = fill_mesh(&bow, false, &[], 0.1).unwrap();
        assert!((area(&mesh) - 8.).abs() < 1e-3);
        assert_eq!(mesh.bounds(), Some([0., 0., 4., 4.]));
    }

    #[test]
    fn strokes_have_their_width_and_caps() {
        let line = [PathCommand::Move { to: [0., 0.] }, PathCommand::Line { to: [10., 0.] }];
        let mut style = StrokeStyle { width: 2., cap: LineCap::Butt, join: LineJoin::Miter, miter_limit: 10., dashes: Vec::new(), dash_offset: 0. };
        assert!((area(&stroke_mesh(&line, &style, &[], 0.01).unwrap()) - 20.).abs() < 1e-2);
        style.cap = LineCap::Round;
        let round = area(&stroke_mesh(&line, &style, &[], 0.01).unwrap());
        assert!((round - 20. - std::f32::consts::PI).abs() < 0.05, "{round}");
    }

    #[test]
    fn dashes_skip_their_gaps_and_clips_intersect() {
        let line = [PathCommand::Move { to: [0., 0.] }, PathCommand::Line { to: [10., 0.] }];
        let mut style = StrokeStyle { width: 2., cap: LineCap::Butt, join: LineJoin::Miter, miter_limit: 10., dashes: vec![3., 1.], dash_offset: 0. };
        // Drawn at 0-3, 4-7 and 8-10.
        assert!((area(&stroke_mesh(&line, &style, &[], 0.01).unwrap()) - 16.).abs() < 1e-2);
        style.dash_offset = 3.;
        assert_eq!(stroke_mesh(&line, &style, &[], 0.01).unwrap().bounds(), Some([1., -1., 10., 1.]));
        style.dashes.clear();
        let clip = |x: f32| Clip { commands: polygon(&[[x, -5.], [x + 5., -5.], [x + 5., 0.], [x, 0.]]), even_odd: false };
        let mesh = stroke_mesh(&line, &style, &[clip(1.), clip(3.)], 0.01).unwrap();
        assert_eq!(mesh.bounds(), Some([3., -1., 6., 0.]));
        assert!((area(&mesh) - 3.).abs() < 1e-3);
    }

    #[test]
    fn curves_keep_their_area() {
        // A circle of four cubic arcs.
        let k = 0.552_284_8;
        let arc = |a: [f32; 2], b: [f32; 2], to: [f32; 2]| PathCommand::Cubic { control1: a, control2: b, to };
        let circle = [
            PathCommand::Move { to: [1., 0.] },
            arc([1., k], [k, 1.], [0., 1.]),
            arc([-k, 1.], [-1., k], [-1., 0.]),
            arc([-1., -k], [-k, -1.], [0., -1.]),
            arc([k, -1.], [1., -k], [1., 0.]),
            PathCommand::Close,
        ];
        let measured = area(&fill_mesh(&circle, false, &[], 0.0005).unwrap());
        assert!((measured - std::f32::consts::PI).abs() < 0.01, "{measured}");
    }
}
