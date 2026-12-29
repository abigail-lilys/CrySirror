// SPDX-License-Identifier: MPL-2.0
//! Directed half of an open stroke. Keep the original curve as the dividing
//! edge. A straight line from the end back to the start would implicitly
//! close the path and put both halves of a straight stroke on the same side.
use super::*;
use tiny_skia::PathSegment as Segment;

fn append(builder: &mut PathBuilder, segment: Segment) {
    match segment {
        Segment::MoveTo(p) => builder.move_to(p.x, p.y),
        Segment::LineTo(p) => builder.line_to(p.x, p.y),
        Segment::QuadTo(a, p) => builder.quad_to(a.x, a.y, p.x, p.y),
        Segment::CubicTo(a, b, p) => builder.cubic_to(a.x, a.y, b.x, b.y, p.x, p.y),
        Segment::Close => builder.close(),
    }
}

fn half(path: &Path, pen: &VectorStroke, width: f32, scale: f32) -> Result<Option<Path>> {
    let Some(ends) = open_subpaths(path).pop() else {
        return Ok(None);
    };
    let radius = width * 0.5;
    let style = Stroke {
        width,
        miter_limit: pen.miter_limit,
        line_cap: tiny_skia::LineCap::Butt,
        line_join: join(pen.join),
        dash: None,
    };
    let Some(outline) = path.stroke(&style, scale) else {
        return Ok(None);
    };
    // tiny-skia-path 0.12 PathStroker::finish_contour emits the outer edge,
    // a straight butt cap, the reversed inner edge, and the other butt cap.
    // Locate the cap geometrically so curves can have different subdivisions
    // on the two edges. Ignore any subsequent cusp contours.
    let mut edge = Vec::new();
    let mut last = None::<Point>;
    let mut split = None;
    for segment in outline.segments() {
        let p = match segment {
            Segment::Close => break,
            Segment::MoveTo(p) if last.is_none() => p,
            Segment::MoveTo(_) => break,
            Segment::LineTo(p) => {
                if let Some(q) = last {
                    let mid = Point::from_xy((q.x + p.x) * 0.5, (q.y + p.y) * 0.5);
                    if near(mid, ends.end)
                        && (p.y - q.y) * ends.end_dir.x - (p.x - q.x) * ends.end_dir.y > 0.
                    {
                        split = Some(edge.len());
                    }
                }
                p
            }
            Segment::QuadTo(_, p) | Segment::CubicTo(_, _, p) => p,
        };
        edge.push(segment);
        last = Some(p);
    }
    let cap = split.context("cannot identify open pen end cap")?;
    anyhow::ensure!(cap + 2 < edge.len(), "incomplete open pen edge");
    let mut side = PathBuilder::new();
    for segment in path.segments() {
        append(&mut side, segment);
    }
    for &segment in &edge[cap..edge.len() - 1] {
        append(&mut side, segment);
    }
    side.close();
    // The outer ring controls the actual cap shape. Extend the half-mask
    // along the tangent to split round, triangle and square caps as well.
    for (p, dir, sign, cap) in [
        (ends.start, ends.start_dir, -1., pen.start_cap),
        (ends.end, ends.end_dir, 1., pen.end_cap),
    ] {
        let cap = cap.unwrap_or_else(|| end_cap(pen.cap));
        if matches!(cap, VectorEndCap::Flat) {
            continue;
        }
        let reach = match cap {
            VectorEndCap::Arrow { width, height, .. } => width.max(height).max(radius),
            VectorEndCap::SquareAnchor
            | VectorEndCap::RoundAnchor
            | VectorEndCap::DiamondAnchor
            | VectorEndCap::ArrowAnchor => 2. * width,
            _ => radius,
        };
        let n = Point::from_xy(-dir.y * sign, dir.x * sign);
        let tip = add(p, dir, reach);
        let mut points = [p, tip, add(tip, n, reach), add(p, n, reach)];
        if sign < 0. {
            points.reverse();
        }
        if let Some(poly) = polygon(&points) {
            side.push_path(&poly);
        }
    }
    Ok(side.finish())
}

pub(super) fn side_mask(
    mask: &mut Mask,
    path: &Path,
    pen: &VectorStroke,
    width: f32,
    t: Transform,
    aa: bool,
) -> Result<()> {
    let scale = tiny_skia::PathStroker::compute_resolution_scale(&t);
    let mut figure = PathBuilder::new();
    let mut closed = PathBuilder::new();
    let mut directed_count = 0u64;
    // A directed stroke consumes the full pen width on one side.
    // The ordinary compound mask splits a centred stroke in half.
    let mask_width = if pen.side == 0 { width } else { width * 2. };
    let flush = |figure: &mut PathBuilder, mask: &mut Mask| -> Result<()> {
        if let Some(p) = std::mem::replace(figure, PathBuilder::new()).finish()
            && let Some(region) = half(&p, pen, mask_width, scale)?
        {
            mask.fill_path(&region, FillRule::Winding, aa, t);
        }
        Ok(())
    };
    for seg in path.segments() {
        if matches!(seg, Segment::MoveTo(_)) && !figure.is_empty() {
            flush(&mut figure, mask)?;
        }
        append(&mut figure, seg);
        if matches!(seg, Segment::Close) {
            if let Some(p) = figure.finish() {
                if pen.side == 0 {
                    closed.push_path(&p);
                } else {
                    // In screen coordinates clockwise contours have their
                    // interior to the right. Resolve each subpath separately.
                    directed_count += 1;
                    ensure!(
                        directed_count <= 4096
                            && directed_count * u64::from(mask.width()) * u64::from(mask.height())
                                <= 1 << 29,
                        "directed stroke contour limit"
                    );
                    let mut previous = p.points()[p.points().len() - 1];
                    let mut area = 0f64;
                    for &next in p.points() {
                        area +=
                            previous.x as f64 * next.y as f64 - previous.y as f64 * next.x as f64;
                        previous = next;
                    }
                    if area >= 0. {
                        mask.fill_path(&p, FillRule::Winding, aa, t);
                    } else {
                        let mut ring = PathBuilder::new();
                        let mut outline = pen.clone();
                        outline.side = 0;
                        outline.width = width * 2.;
                        outline.compound.clear();
                        for band in stroke_outlines(&p, &outline, t)? {
                            ring.push_path(&band);
                        }
                        ring.push_path(&p);
                        if let Some(region) = ring.finish() {
                            // Keep only exterior coverage, excluding the deep interior.
                            let mut edge = Mask::new(mask.width(), mask.height())
                                .context("directed pen mask")?;
                            edge.fill_path(&region, FillRule::EvenOdd, aa, t);
                            let mut inside = Mask::new(mask.width(), mask.height())
                                .context("directed pen interior")?;
                            inside.fill_path(&p, FillRule::Winding, aa, t);
                            for ((v, &a), &b) in mask
                                .data_mut()
                                .iter_mut()
                                .zip(edge.data())
                                .zip(inside.data())
                            {
                                *v = (*v).max(a.saturating_sub(b));
                            }
                        }
                    }
                }
            }
            figure = PathBuilder::new();
        }
    }
    flush(&mut figure, mask)?;
    if let Some(p) = closed.finish() {
        mask.fill_path(&p, FillRule::Winding, aa, t);
    }
    Ok(())
}
