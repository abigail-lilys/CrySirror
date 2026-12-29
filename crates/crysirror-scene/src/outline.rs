// SPDX-License-Identifier: MPL-2.0
//! Polygon outlines of the covered area of a coverage mask.
use glam::Vec2;

/// Outer boundaries of the 4-connected areas of `width * height` cells whose
/// coverage is at least `threshold`, along cell edges in mask space (first
/// row at y = 0). Holes are left out. Corners closer than `tolerance` to the
/// simplified edge are dropped; a rectangle always keeps its four corners.
pub fn mask_outlines(mask: &[u8], width: usize, height: usize, threshold: u8, tolerance: f32) -> Vec<Vec<Vec2>> {
    assert!(mask.len() >= width * height, "coverage mask is smaller than its size");
    let covered = |x: i64, y: i64| {
        x >= 0 && y >= 0 && (x as usize) < width && (y as usize) < height && mask[y as usize * width + x as usize] >= threshold
    };
    // Directed edges keep the covered cell on their right: 0 +x, 1 +y, 2 -x, 3 -y.
    const STEP: [(i64, i64); 4] = [(1, 0), (0, 1), (-1, 0), (0, -1)];
    let edge = |x: i64, y: i64, d: usize| match d {
        0 => covered(x, y) && !covered(x, y - 1),
        1 => covered(x - 1, y) && !covered(x, y),
        2 => covered(x - 1, y - 1) && !covered(x - 1, y),
        _ => covered(x, y - 1) && !covered(x - 1, y - 1),
    };
    // A boundary passes each top edge (direction 0) once.
    let mut seen = vec![false; width * height];
    let mut out = Vec::new();
    for start in 0..width * height {
        let (sx, sy) = ((start % width) as i64, (start / width) as i64);
        if seen[start] || !edge(sx, sy, 0) {
            continue;
        }
        let (mut x, mut y, mut d) = (sx, sy, 0usize);
        let mut corners: Vec<Vec2> = Vec::new();
        let mut twice_area = 0i64;
        loop {
            if d == 0 {
                seen[y as usize * width + x as usize] = true;
            }
            let (nx, ny) = (x + STEP[d].0, y + STEP[d].1);
            twice_area += x * ny - nx * y;
            (x, y) = (nx, ny);
            // Turning toward the covered side first separates diagonal cells.
            let next = [d + 1, d, d + 3].map(|n| n % 4).into_iter().find(|&n| edge(x, y, n));
            let Some(next) = next else { break };
            if next != d {
                corners.push(Vec2::new(x as f32, y as f32));
            }
            d = next;
            if (x, y, d) == (sx, sy, 0) {
                break;
            }
        }
        // The same walk circles a hole with the opposite orientation.
        if twice_area > 0 {
            out.push(simplify(corners, tolerance));
        }
    }
    out
}

/// Douglas-Peucker on a closed polygon.
fn simplify(points: Vec<Vec2>, tolerance: f32) -> Vec<Vec2> {
    if points.len() <= 4 || tolerance <= 0.0 {
        return points;
    }
    let far = (1..points.len()).max_by(|&a, &b| points[a].distance_squared(points[0]).total_cmp(&points[b].distance_squared(points[0])));
    let far = far.unwrap_or(0);
    let mut keep = vec![false; points.len() + 1];
    (keep[0], keep[far]) = (true, true);
    let mut spans = vec![(0, far), (far, points.len())];
    while let Some((a, b)) = spans.pop() {
        let (p, q) = (points[a], points[b % points.len()]);
        let axis = (q - p).normalize_or_zero();
        let distance = |i: usize| {
            let v = points[i] - p;
            if axis == Vec2::ZERO { v.length() } else { v.perp_dot(axis).abs() }
        };
        if let Some(worst) = (a + 1..b).max_by(|&i, &j| distance(i).total_cmp(&distance(j)))
            && distance(worst) > tolerance
        {
            keep[worst] = true;
            spans.extend([(a, worst), (worst, b)]);
        }
    }
    let kept: Vec<Vec2> = points.iter().zip(&keep).filter(|(_, k)| **k).map(|(p, _)| *p).collect();
    if kept.len() < 3 { points } else { kept }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn full_mask_is_its_rectangle() {
        let mut path = mask_outlines(&[255; 12], 4, 3, 1, 1.0).remove(0);
        path.sort_by(|a, b| a.x.total_cmp(&b.x).then(a.y.total_cmp(&b.y)));
        assert_eq!(path, [Vec2::ZERO, Vec2::new(0., 3.), Vec2::new(4., 0.), Vec2::new(4., 3.)]);
        assert!(mask_outlines(&[0; 12], 4, 3, 1, 1.0).is_empty());
    }

    #[test]
    fn separate_areas_and_holes() {
        // A ring with a hole, and one cell touching it only diagonally.
        let mask = [
            1, 1, 1, 0, //
            1, 0, 1, 0, //
            1, 1, 1, 0, //
            0, 0, 0, 1,
        ];
        let paths = mask_outlines(&mask, 4, 4, 1, 0.0);
        assert_eq!(paths.iter().map(Vec::len).collect::<Vec<_>>(), [4, 4]);
    }

    #[test]
    fn staircases_are_smoothed() {
        let n = 16;
        let mask: Vec<u8> = (0..n * n).map(|i| u8::from(i % n <= i / n)).collect();
        let path = mask_outlines(&mask, n, n, 1, 1.0).remove(0);
        assert!(path.len() <= 6, "{path:?}");
    }
}
