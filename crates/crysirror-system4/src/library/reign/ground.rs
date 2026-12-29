//! Where one can stand and walk: heights, walls, lines of sight and ways
//! through the triangles of a floor.
use super::super::solid::{Matrix, add, cross, dot, scaled, sub};
use std::{
    cmp::Ordering,
    collections::{BTreeMap, BinaryHeap, HashMap},
};

type Spot = [f32; 2];

fn less(a: Spot, b: Spot) -> Spot {
    [a[0] - b[0], a[1] - b[1]]
}
fn more(a: Spot, b: Spot, by: f32) -> Spot {
    [a[0] + b[0] * by, a[1] + b[1] * by]
}
fn along(a: Spot, b: Spot) -> f32 {
    a[0] * b[0] + a[1] * b[1]
}
fn aside(a: Spot, b: Spot) -> f32 {
    a[0] * b[1] - a[1] * b[0]
}
fn length(a: Spot) -> f32 {
    along(a, a).sqrt()
}
fn unit(a: Spot) -> Spot {
    let length = length(a);
    if length > 0. {
        a.map(|n| n / length)
    } else {
        a
    }
}
fn flat(at: [f32; 3]) -> Spot {
    [at[0], at[2]]
}
fn far(a: [f32; 3], b: [f32; 3]) -> f32 {
    let d = sub(a, b);
    dot(d, d).sqrt()
}

#[derive(Clone, Debug)]
struct Triangle {
    corners: [[f32; 3]; 3],
    middle: [f32; 3],
    /// Smallest and largest x and z.
    bounds: [Spot; 2],
    neighbours: Vec<usize>,
}
impl Triangle {
    fn new(corners: [[f32; 3]; 3]) -> Self {
        let of = |pick: fn(f32, f32) -> f32| {
            [0, 2].map(|i| pick(pick(corners[0][i], corners[1][i]), corners[2][i]))
        };
        let middle = scaled(add(add(corners[0], corners[1]), corners[2]), 1. / 3.);
        Self {
            corners,
            middle,
            bounds: [of(f32::min), of(f32::max)],
            neighbours: Vec::new(),
        }
    }
    fn holds(&self, at: Spot) -> bool {
        let inside = (0..2).all(|i| self.bounds[0][i] <= at[i] && at[i] <= self.bounds[1][i]);
        inside
            && (0..3).all(|i| {
                let (a, b) = (flat(self.corners[i]), flat(self.corners[(i + 1) % 3]));
                aside(less(b, a), less(at, a)) <= 0.
            })
    }
    /// The height of its plane at a place.
    fn height(&self, [x, z]: Spot) -> f32 {
        let [a, b, c] = self.corners;
        let n = cross(sub(b, a), sub(c, a));
        a[1] - (n[0] * (x - a[0]) + n[2] * (z - a[2])) / n[1]
    }
    /// How far along a line it is hit, from either side.
    fn hit(&self, from: [f32; 3], way: [f32; 3]) -> Option<f32> {
        let [a, b, c] = self.corners;
        let (ab, ac) = (sub(b, a), sub(c, a));
        let p = cross(way, ac);
        let det = dot(ab, p);
        if det.abs() < 1e-6 {
            return None;
        }
        let s = sub(from, a);
        let u = dot(s, p) / det;
        let q = cross(s, ab);
        let v = dot(way, q) / det;
        let t = dot(ac, q) / det;
        (u >= 0. && v >= 0. && u + v <= 1. && t > 1e-6).then_some(t)
    }
}
/// A side of a triangle that no other triangle shares: a wall.
#[derive(Clone, Debug)]
struct Wall {
    ends: [Spot; 2],
    /// Away from the floor.
    out: Spot,
    triangle: usize,
}
impl Wall {
    fn near(&self, [low, high]: [Spot; 2]) -> bool {
        (0..2).all(|i| {
            self.ends[0][i].min(self.ends[1][i]) <= high[i]
                && low[i] <= self.ends[0][i].max(self.ends[1][i])
        })
    }
}
/// The place on a line between two ends that is nearest to `at`.
fn nearest(at: Spot, [a, b]: [Spot; 2]) -> Spot {
    let v = less(b, a);
    let size = along(v, v);
    if size == 0. {
        a
    } else {
        more(a, v, (along(less(at, a), v) / size).clamp(0., 1.))
    }
}
fn meet([a, b]: [Spot; 2], [c, d]: [Spot; 2]) -> bool {
    let (r, s) = (less(b, a), less(d, c));
    let whole = aside(r, s);
    let (t, u) = (aside(less(c, a), s) / whole, aside(less(c, a), r) / whole);
    whole != 0. && (0. ..=1.).contains(&t) && (0. ..=1.).contains(&u)
}

#[derive(Clone, Debug, Default)]
pub(super) struct Ground {
    triangles: Vec<Triangle>,
    walls: Vec<Wall>,
    /// Only for lines of sight and heights: nothing is known of its sides.
    pub(super) loose: bool,
}
/// Something to try next on the search for a way; the shortest guess first.
struct Next(f32, usize);
impl PartialEq for Next {
    fn eq(&self, other: &Self) -> bool {
        self.cmp(other) == Ordering::Equal
    }
}
impl Eq for Next {}
impl PartialOrd for Next {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}
impl Ord for Next {
    fn cmp(&self, other: &Self) -> Ordering {
        other.0.total_cmp(&self.0).then(other.1.cmp(&self.1))
    }
}
impl Ground {
    /// A floor of points and triangles between them.
    pub(super) fn new(points: &[[f32; 3]], triangles: &[[usize; 3]]) -> Self {
        let mut out = Self::loose(triangles.iter().map(|t| t.map(|i| points[i])));
        out.loose = false;
        // Sides that were seen once, by the points they go from and to.
        let mut open = BTreeMap::new();
        for (n, t) in triangles.iter().enumerate() {
            for i in 0..3 {
                let (a, b) = (t[i], t[(i + 1) % 3]);
                match open.remove(&(b, a)) {
                    Some(other) => out.join(other, n),
                    None => {
                        open.insert((a, b), n);
                    }
                }
            }
        }
        for ((a, b), triangle) in open {
            let ends = [flat(points[a]), flat(points[b])];
            let side = less(ends[1], ends[0]);
            let mut away = [side[1], -side[0]];
            if along(away, less(flat(out.triangles[triangle].middle), ends[0])) > 0. {
                away = away.map(|n| -n);
            }
            out.walls.push(Wall {
                ends,
                out: unit(away),
                triangle,
            });
        }
        out
    }
    pub(super) fn loose(triangles: impl Iterator<Item = [[f32; 3]; 3]>) -> Self {
        Self {
            triangles: triangles.map(Triangle::new).collect(),
            walls: Vec::new(),
            loose: true,
        }
    }
    fn join(&mut self, a: usize, b: usize) {
        self.triangles[a].neighbours.push(b);
        self.triangles[b].neighbours.push(a);
    }
    fn find(&self, at: Spot) -> Option<usize> {
        self.triangles.iter().position(|t| t.holds(at))
    }
    pub(super) fn height(&self, at: Spot) -> Option<f32> {
        self.find(at)
            .map(|n| self.triangles[n].height(at))
            .filter(|h| h.is_finite())
    }
    /// Where a line of sight ends.
    pub(super) fn hit(&self, from: [f32; 3], way: [f32; 3]) -> Option<[f32; 3]> {
        let far = self
            .triangles
            .iter()
            .filter_map(|t| t.hit(from, way))
            .min_by(f32::total_cmp)?;
        Some(add(from, scaled(way, far)))
    }
    /// Whether a line comes too near to a wall.
    fn blocked(&self, line: [Spot; 2], room: f32) -> bool {
        let low = std::array::from_fn(|i| line[0][i].min(line[1][i]) - room);
        let high = std::array::from_fn(|i| line[0][i].max(line[1][i]) + room);
        let close = |at: Spot, line: [Spot; 2]| length(less(at, nearest(at, line))) < room;
        self.walls.iter().filter(|w| w.near([low, high])).any(|w| {
            meet(line, w.ends)
                || line.iter().any(|at| close(*at, w.ends))
                || w.ends.iter().any(|at| close(*at, line))
        })
    }
    /// A way from one place to another over triangles that `matrix` shows on
    /// the screen, through their middles.
    pub(super) fn way(
        &self,
        from: [f32; 3],
        to: [f32; 3],
        matrix: &Matrix,
    ) -> Option<Vec<[f32; 3]>> {
        let shown = |n: usize| {
            let [x, y, z, w] = matrix.apply(self.triangles[n].middle);
            [x, y, z].iter().all(|c| c.abs() <= w)
        };
        let [start, goal] = [self.find(flat(from))?, self.find(flat(to))?];
        if !shown(start) || !shown(goal) {
            return None;
        }
        let guess = |n: usize| far(self.triangles[n].middle, self.triangles[goal].middle);
        let mut seen = HashMap::from([(start, (0., start))]);
        let mut next = BinaryHeap::from([Next(guess(start), start)]);
        let mut done = vec![false; self.triangles.len()];
        while let Some(Next(_, now)) = next.pop() {
            if now == goal {
                break;
            }
            if std::mem::replace(&mut done[now], true) {
                continue;
            }
            for n in &self.triangles[now].neighbours {
                let length =
                    seen[&now].0 + far(self.triangles[now].middle, self.triangles[*n].middle);
                if seen.get(n).is_none_or(|(old, _)| length < *old) && shown(*n) {
                    seen.insert(*n, (length, now));
                    next.push(Next(length + guess(*n), *n));
                }
            }
        }
        let mut way = vec![to];
        let mut at = goal;
        loop {
            let (_, before) = *seen.get(&at)?;
            way.push(self.triangles[at].middle);
            if at == start {
                break;
            }
            at = before;
        }
        way.push(from);
        way.reverse();
        Some(way)
    }
    /// Leaves out the places of a way that need no turn.
    pub(super) fn straighten(&self, way: &[[f32; 3]]) -> Vec<[f32; 3]> {
        fn part(ground: &Ground, way: &[[f32; 3]], out: &mut Vec<[f32; 3]>) {
            if let [first, .., last] = way {
                if way.len() > 2 && ground.blocked([flat(*first), flat(*last)], 0.5) {
                    let middle = (way.len() - 1) / 2;
                    part(ground, &way[..=middle], out);
                    part(ground, &way[middle..], out);
                } else {
                    out.push(*first);
                }
            }
        }
        let mut out = Vec::new();
        part(self, way, &mut out);
        out.extend(way.last());
        out
    }
    /// One floor of several that lie beside each other.
    pub(super) fn merged(grounds: &[(&Self, [f32; 3])]) -> Self {
        let mut out = Self::default();
        let mut open: Vec<Wall> = Vec::new();
        for (ground, at) in grounds {
            let first = out.triangles.len();
            out.triangles.extend(ground.triangles.iter().map(|t| {
                let mut moved = Triangle::new(t.corners.map(|c| add(c, *at)));
                moved.neighbours = t.neighbours.iter().map(|n| n + first).collect();
                moved
            }));
            open.extend(ground.walls.iter().map(|w| Wall {
                ends: w.ends.map(|e| more(e, flat(*at), 1.)),
                out: w.out,
                triangle: w.triangle + first,
            }));
        }
        let left = |w: &Wall| w.ends[0][0].min(w.ends[1][0]);
        open.sort_by(|a, b| left(a).total_cmp(&left(b)));
        const NEAR: f32 = 0.001;
        let same = |a: Spot, b: Spot| along(less(a, b), less(a, b)) <= NEAR;
        let mut gone = vec![false; open.len()];
        for a in 0..open.len() {
            if gone[a] {
                continue;
            }
            for b in a + 1..open.len() {
                let ([p, q], [r, s]) = (open[a].ends, open[b].ends);
                if left(&open[b]) - left(&open[a]) > NEAR.sqrt() {
                    break;
                }
                let whole = same(p, r) && same(q, s) || same(p, s) && same(q, r);
                if whole && !gone[b] && open[a].triangle != open[b].triangle {
                    out.join(open[a].triangle, open[b].triangle);
                    (gone[a], gone[b]) = (true, true);
                    break;
                }
            }
        }
        out.walls = open
            .into_iter()
            .zip(gone)
            .filter(|(_, gone)| !gone)
            .map(|(wall, _)| wall)
            .collect();
        out
    }
}

/// Moves someone of a certain width from one place towards another over floors
/// that lie at certain places. `None` when they do not even stand on one.
pub(super) fn step(grounds: &[(&Ground, Spot)], from: Spot, to: Spot, room: f32) -> Option<Spot> {
    let stands = |at: Spot, without: Option<usize>| {
        grounds
            .iter()
            .enumerate()
            .any(|(n, (g, offset))| Some(n) != without && g.find(less(at, *offset)).is_some())
    };
    let mut at = to;
    if !stands(to, None) {
        if !stands(from, None) {
            return None;
        }
        let (mut good, mut bad) = (from, to);
        for _ in 0..32 {
            if length(less(bad, good)) <= room {
                break;
            }
            let middle = more(good, less(bad, good), 0.5);
            if stands(middle, None) {
                good = middle
            } else {
                bad = middle
            }
        }
        at = good;
    }
    for (n, (ground, offset)) in grounds.iter().enumerate() {
        for wall in &ground.walls {
            let ends = wall.ends.map(|e| more(e, *offset, 1.));
            let near = nearest(at, ends);
            let away = less(at, near);
            // Behind a side that another floor goes on from there is no wall.
            if along(away, away) >= room * room || stands(more(near, wall.out, 0.01), Some(n)) {
                continue;
            }
            // From on the wall itself the way back is to the floor.
            at = more(
                near,
                if along(away, away) > 1e-12 {
                    unit(away)
                } else {
                    wall.out.map(|n| -n)
                },
                room,
            );
        }
    }
    Some(at)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A square floor of 4 by 4 at height 1 with a bend: the back right quarter is missing.
    fn floor() -> Ground {
        let points = [
            [0., 0.],
            [2., 0.],
            [4., 0.],
            [0., 2.],
            [2., 2.],
            [4., 2.],
            [0., 4.],
            [2., 4.],
        ]
        .map(|[x, z]| [x, 1. + x / 4., z]);
        let square = |a, b, c, d| [[a, c, b], [b, c, d]];
        Ground::new(
            &points,
            &[square(0, 1, 3, 4), square(1, 2, 4, 5), square(3, 4, 6, 7)].concat(),
        )
    }
    #[test]
    fn heights_walls_and_sight() {
        let ground = floor();
        assert_eq!(ground.walls.len(), 8);
        assert_eq!(ground.height([1., 1.]), Some(1.25));
        assert_eq!(ground.height([3., 3.]), None);
        let hit = ground.hit([3., 9., 1.], [0., -1., 0.]).unwrap();
        assert!((hit[1] - 1.75).abs() < 1e-5);
        // Walking against a wall ends before it, sliding along it.
        let at = step(&[(&ground, [0.; 2])], [1., 1.], [-3., 1.], 0.5).unwrap();
        assert!(
            (at[0] - 0.5).abs() < 1e-4 && (at[1] - 1.).abs() < 1e-4,
            "{at:?}"
        );
        assert_eq!(step(&[(&ground, [0.; 2])], [9., 9.], [8., 8.], 0.5), None);
        assert_eq!(
            step(&[(&ground, [0.; 2])], [1., 1.], [1.5, 1.5], 0.25),
            Some([1.5, 1.5])
        );
    }
    #[test]
    fn a_way_goes_round_the_corner() {
        let ground = floor();
        let all = Matrix::sized([0.1, 0.1, 0.1]);
        let (from, to) = ([3.5, 1.9, 1.], [1., 1.2, 3.5]);
        let way = ground.way(from, to, &all).unwrap();
        assert_eq!((way[0], way[way.len() - 1]), (from, to));
        assert!(way.len() >= 6);
        let short = ground.straighten(&way);
        assert!(short.len() < way.len() && short.len() > 2, "{short:?}");
        // What is not on the screen cannot be reached.
        assert!(
            ground
                .way(from, to, &Matrix::sized([0.3, 0.1, 0.1]))
                .is_none()
        );
    }
    #[test]
    fn floors_side_by_side_are_one() {
        let ground = floor();
        let both = Ground::merged(&[(&ground, [0.; 3]), (&ground, [-4., 0., 0.])]);
        // One side of the first floor touches the second.
        assert_eq!(both.walls.len(), 14);
        let way = both.way(
            [1., 1.2, 1.],
            [-1., 1.7, 1.],
            &Matrix::sized([0.1, 0.1, 0.1]),
        );
        assert!(way.is_some());
        let pair = [(&ground, [0.; 2]), (&ground, [-4., 0.])];
        // No wall between them.
        assert_eq!(step(&pair, [1., 1.], [0.1, 1.], 0.5), Some([0.1, 1.]));
    }
}
