// SPDX-License-Identifier: MPL-2.0 AND Apache-2.0
//! What the character reads from its pictures: body coverage, occupied
//! lattice cells, under-layer cover, the room beside the iris and the
//! closed-lash line. Adaptation of the image readers of krkrlivliv 167b98e4
//! `src/core/Dynamics.cpp` (`bodyCoverOf`, `alphaGrid`, `coverAt`,
//! `lidCurveFits`, `nasalRoom`, `closedLashLine`; LivLiv Player,
//! Apache-2.0, see the module notice).
use super::model::{LayerDef, ModelDef};
use super::{INF, Image, Vec2, Vec3, clampd, draw_alpha, js_round};
use crysirror_puppet_physics::livliv::Field;

/// `bodyCoverOf`.
pub fn body_cover_of(img: &Image, l: &LayerDef, cw: f64, ch: f64, fw: f64) -> Field {
    let g = 4f64.max(fw / 16.);
    let (w, h) = ((cw / g).ceil() as i32, (ch / g).ceil() as i32);
    Field::blurred(g, w, h, draw_alpha(img, w, h, l.x / g, l.y / g, l.w / g, l.h / g), fw)
}

/// `alphaGrid`: cells any picture covers, grown by one cell.
pub fn alpha_grid(imgs: &[&Image], cols: i32, rows: i32, ox: f64, oy: f64, w: f64, h: f64) -> Vec<u8> {
    let n = cols as usize * rows as usize;
    let mut occ = vec![0u8; n];
    for i in imgs {
        let a = draw_alpha(i, cols, rows, ox, oy, w, h);
        for k in 0..n {
            if a[k] * 255. >= 0.5 {
                occ[k] = 1;
            }
        }
    }
    let mut out = occ.clone();
    for r in 0..rows {
        for q in 0..cols {
            if occ[r as usize * cols as usize + q as usize] == 0 {
                continue;
            }
            for rr in 0.max(r - 1)..=(rows - 1).min(r + 1) {
                for qq in 0.max(q - 1)..=(cols - 1).min(q + 1) {
                    out[rr as usize * cols as usize + qq as usize] = 1;
                }
            }
        }
    }
    out
}

/// `coverAt`: how much of `under` lies beneath each point of `img`.
pub fn cover_at(img: &Image, l: &LayerDef, under: &Image, u: &LayerDef, pts: &[f32], cell: f64) -> Vec<f32> {
    let (w, h) = (1.max(l.w as i32), 1.max(l.h as i32));
    let a = draw_alpha(img, w, h, 0., 0., l.w, l.h);
    let b = draw_alpha(under, w, h, u.x - l.x, u.y - l.y, u.w, u.h);
    let mut out = vec![0f32; pts.len() / 2];
    for (i, o) in out.iter_mut().enumerate() {
        let cx = f64::from(pts[2 * i]) - l.x;
        let cy = f64::from(pts[2 * i + 1]) - l.y;
        let (mut sa, mut sab, mut sb, mut k) = (0f64, 0f64, 0f64, 0);
        for y in 0.max(js_round(cy - cell) as i32)..h.min(js_round(cy + cell) as i32) {
            for x in 0.max(js_round(cx - cell) as i32)..w.min(js_round(cx + cell) as i32) {
                let at = y as usize * w as usize + x as usize;
                let (wa, wb) = (f64::from(a[at]), f64::from(b[at]));
                sa += wa;
                sab += wa * wb;
                sb += wb;
                k += 1;
            }
        }
        *o = (if sa > 1. {
            sab / sa
        } else if k != 0 {
            sb / f64::from(k)
        } else {
            0.
        }) as f32;
    }
    out
}

pub fn lid_curve_fits(m: &ModelDef) -> bool {
    m.has_profile && (m.profile_id == "anime_half" || m.profile_id == "painterly") && m.profile_facing == "front" && !m.profile_glasses && m.find("glasses").is_none()
}

/// The white of the eye beside the iris towards the nose.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Nasal {
    pub room: f64,
    pub sign: f64,
    pub inner: f64,
    pub w: f64,
}
/// `nasalRoom`.
pub fn nasal_room(a: &Image, i: &LayerDef, m: &Image, e: &LayerDef, sg: f64) -> Option<Nasal> {
    let (ux, uy) = (i.w / f64::from(a.w), i.h / f64::from(a.h));
    let white = |x: f64, y: f64| {
        let u = (((x - e.x) / e.w) * f64::from(m.w)).floor() as i32;
        let v = (((y - e.y) / e.h) * f64::from(m.h)).floor() as i32;
        u >= 0 && v >= 0 && u < m.w && v < m.h && m.alpha(u, v) >= 128
    };
    struct Row {
        y: f64,
        n: i32,
        near: f64,
        far: f64,
    }
    let mut rows = Vec::new();
    let mut top = 0;
    for v in 0..a.h {
        let y = i.y + (f64::from(v) + 0.5) * uy;
        let (mut n, mut lo, mut hi) = (0, INF, -INF);
        for u in 0..a.w {
            let x = i.x + (f64::from(u) + 0.5) * ux;
            if a.alpha(u, v) < 200 || !white(x, y) {
                continue;
            }
            n += 1;
            lo = lo.min(x);
            hi = hi.max(x);
        }
        if n != 0 {
            rows.push(Row { y, n, near: if sg > 0. { hi } else { lo }, far: if sg > 0. { lo } else { hi } });
            top = top.max(n);
        }
    }
    if rows.is_empty() {
        return None;
    }
    let (mut room, mut inner, mut width) = (vec![], vec![], vec![]);
    for r in &rows {
        if f64::from(r.n) < 0.9 * f64::from(top) {
            continue;
        }
        let mut k = 0;
        while white(r.near + sg * f64::from(k + 1) * ux, r.y) {
            k += 1;
        }
        room.push(f64::from(k) * ux);
        inner.push(r.near + sg * ux / 2.);
        width.push((r.near - r.far).abs() + ux);
    }
    let med = |mut v: Vec<f64>| {
        v.sort_by(f64::total_cmp);
        v[v.len() >> 1]
    };
    Some(Nasal { room: med(room), sign: sg, inner: med(inner), w: med(width) })
}

/// A quadratic through the darkest pixel of each column, over x0..x1.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct LashLine {
    pub m: f64,
    pub sc: f64,
    pub c0: f64,
    pub c1: f64,
    pub c2: f64,
    pub x0: f64,
    pub x1: f64,
}
impl LashLine {
    pub fn at(&self, x: f64) -> f64 {
        let u = (clampd(x, self.x0, self.x1) - self.m) / self.sc;
        self.c0 + self.c1 * u + self.c2 * u * u
    }
}
fn fit(p: &[Vec2]) -> Option<LashLine> {
    let mut l = LashLine::default();
    for q in p {
        l.m += q[0];
    }
    l.m /= p.len() as f64;
    l.sc = 1f64.max((p[p.len() - 1][0] - p[0][0]) / 2.);
    l.x0 = p[0][0];
    l.x1 = p[p.len() - 1][0];
    let (mut s, mut t) = ([0f64; 5], [0f64; 3]);
    for q in p {
        let u = (q[0] - l.m) / l.sc;
        let mut w = 1.;
        for k in 0..5 {
            s[k] += w;
            if k < 3 {
                t[k] += w * q[1];
            }
            w *= u;
        }
    }
    type M3 = [Vec3; 3];
    let m: M3 = [[s[0], s[1], s[2]], [s[1], s[2], s[3]], [s[2], s[3], s[4]]];
    let det = |a: &M3| a[0][0] * (a[1][1] * a[2][2] - a[1][2] * a[2][1]) - a[0][1] * (a[1][0] * a[2][2] - a[1][2] * a[2][0]) + a[0][2] * (a[1][0] * a[2][1] - a[1][1] * a[2][0]);
    let d = det(&m);
    if !(d.abs() > 1e-9) {
        return None;
    }
    let mut co = [0f64; 3];
    for j in 0..3 {
        let mut q = m;
        for i in 0..3 {
            q[i][j] = t[i];
        }
        co[j] = det(&q) / d;
        if !co[j].is_finite() {
            return None;
        }
    }
    (l.c0, l.c1, l.c2) = (co[0], co[1], co[2]);
    Some(l)
}
/// `closedLashLine`.
pub fn closed_lash_line(img: &Image, l: &LayerDef) -> Option<LashLine> {
    let mut pts: Vec<Vec2> = Vec::new();
    for x in 0..img.w {
        let (mut best, mut by) = (255f64, -1);
        for y in 0..img.h {
            let o = 4 * (y as usize * img.w as usize + x as usize);
            let d = &img.rgba[o..o + 4];
            if d[3] < 200 {
                continue;
            }
            let lum = 0.3 * f64::from(d[0]) + 0.59 * f64::from(d[1]) + 0.11 * f64::from(d[2]);
            if lum < best {
                best = lum;
                by = y;
            }
        }
        if by >= 0 && best < 110. {
            pts.push([l.x + (f64::from(x) + 0.5) * (l.w / f64::from(img.w)), l.y + (f64::from(by) + 0.5) * (l.h / f64::from(img.h))]);
        }
    }
    if pts.is_empty() || (pts.len() as f64) < 0.2 * f64::from(img.w) {
        return None;
    }
    let f = fit(&pts)?;
    let res: Vec<f64> = pts.iter().map(|p| (p[1] - f.at(p[0])).abs()).collect();
    let mut sorted = res.clone();
    sorted.sort_by(f64::total_cmp);
    let tol = 1.5f64.max(2.5 * sorted[sorted.len() >> 1]);
    let kept: Vec<Vec2> = pts.iter().zip(&res).filter(|(_, r)| **r <= tol).map(|(p, _)| *p).collect();
    if kept.len() as f64 >= 0.6 * pts.len() as f64
        && let Some(g) = fit(&kept)
    {
        return Some(g);
    }
    Some(f)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    #[test]
    fn a_dark_arc_fits_a_lash_line() {
        let (w, h) = (40, 20);
        let mut px = vec![0u8; w * h * 4];
        for x in 0..w {
            let u = (x as f64 - 19.5) / 19.5;
            let y = (5. + 8. * u * u).round() as usize;
            for yy in 0..h {
                let o = 4 * (yy * w + x);
                let v = if yy == y { 20 } else { 230 };
                px[o..o + 4].copy_from_slice(&[v, v, v, 255]);
            }
        }
        let img = Image { w: w as i32, h: h as i32, rgba: Arc::new(px) };
        let l = LayerDef { w: w as f64, h: h as f64, ..Default::default() };
        let line = closed_lash_line(&img, &l).unwrap();
        assert!((line.at(20.) - 5.5).abs() < 1., "{line:?}");
        assert!(line.c2 > 0.);
    }
}
