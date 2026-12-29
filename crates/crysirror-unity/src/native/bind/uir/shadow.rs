// SPDX-License-Identifier: MPL-2.0
//! `box-shadow` of 6000.7: nested rounded outlines whose opacity follows the
//! integral of a Gaussian with half the blur radius as its deviation.
use super::mesh::{Mesh, Params, Point, cut};
use crate::native::R;
use crysirror_dotnet::clr::Runtime;
use glam::{Vec2, Vec4};

/// Outlines across the blur and points on a quarter circle.
const RINGS: usize = 12;
const CORNER: usize = 8;

struct Shadow {
    /// Left, top, right, bottom of the box.
    area: [f32; 4],
    radii: [Vec2; 4],
    color: Vec4,
    offset: Vec2,
    blur: f32,
    spread: f32,
    inset: bool,
}

/// Clockwise points of a rounded rectangle grown by `by`.
fn outline(area: [f32; 4], radii: [Vec2; 4], by: f32) -> Vec<Vec2> {
    let middle = Vec2::new(area[0] + area[2], area[1] + area[3]) * 0.5;
    let lo = (Vec2::new(area[0], area[1]) - by).min(middle);
    let hi = (Vec2::new(area[2], area[3]) + by).max(middle);
    let corners = [(lo, Vec2::ONE), (Vec2::new(hi.x, lo.y), Vec2::new(-1., 1.)), (hi, -Vec2::ONE), (Vec2::new(lo.x, hi.y), Vec2::new(1., -1.))];
    let mut out = Vec::with_capacity(4 * (CORNER + 1));
    for (i, ((origin, inward), radius)) in corners.into_iter().zip(radii).enumerate() {
        let radius = if radius.min_element() <= 0. { Vec2::splat(by.max(0.)) } else { (radius + by).max(Vec2::ZERO) };
        let radius = radius.min((hi - lo) * 0.5);
        let center = origin + inward * radius;
        for step in 0..=CORNER {
            let angle = (i as f32 + 2. + step as f32 / CORNER as f32) * std::f32::consts::FRAC_PI_2;
            out.push(center + Vec2::from_angle(angle) * radius);
        }
    }
    out
}

/// Coverage at a signed distance outside the edge, in blur radii.
fn falloff(distance: f32) -> f32 {
    // The Gaussian integral is within 0.02 of this logistic curve.
    let edge = 1. / (1. + (1.702 * 2.0f32).exp());
    ((1. / (1. + (1.702 * 2. * distance).exp())) - edge) / (1. - 2. * edge)
}

impl Shadow {
    fn mesh(&self) -> Mesh {
        let mut mesh = Mesh::default();
        let sign = if self.inset { -1. } else { 1. };
        let moved = [self.area[0] + self.offset.x, self.area[1] + self.offset.y, self.area[2] + self.offset.x, self.area[3] + self.offset.y];
        let rings = if self.blur > 0. { RINGS } else { 1 };
        let ring = |i: usize| {
            let t = if self.blur > 0. { i as f32 / rings as f32 * 2. - 1. } else { 0. };
            let alpha = if self.blur > 0. { falloff(t).clamp(0., 1.) } else { 1. };
            let alpha = if self.inset { 1. - alpha } else { alpha };
            let tint = self.color.truncate().extend(self.color.w * alpha);
            (outline(moved, self.radii, sign * self.spread + t * self.blur), tint)
        };
        let limit = self.inset.then(|| outline(self.area, self.radii, 0.));
        let mut add = |mut polygon: Vec<Point>| {
            if let Some(limit) = &limit {
                for (i, a) in limit.iter().enumerate() {
                    let along = limit[(i + 1) % limit.len()] - *a;
                    if along.length_squared() > 1e-12 {
                        polygon = cut(polygon, |p| along.perp_dot(p - *a));
                    }
                }
            }
            mesh.polygon(polygon);
        };
        let mut bands = Vec::new();
        let (mut previous, mut tint) = ring(0);
        if !self.inset {
            add(previous.iter().map(|&p| Point::new(p, tint)).collect());
        }
        if self.blur > 0. {
            for i in 1..=rings {
                let (next, next_tint) = ring(i);
                bands.push((previous, tint, next.clone(), next_tint));
                (previous, tint) = (next, next_tint);
            }
        }
        if self.inset {
            // Everything beyond the last outline is in full shadow.
            let tint = self.color;
            let reach = (self.area[2] - self.area[0]) + (self.area[3] - self.area[1]) + self.offset.length() + self.blur + self.spread.abs();
            let center = Vec2::new(moved[0] + moved[2], moved[1] + moved[3]) * 0.5;
            let far = previous.iter().map(|p| *p + (*p - center).normalize_or(Vec2::X) * reach * 2.).collect();
            bands.push((previous, tint, far, tint));
        }
        for (inner, inner_tint, outer, outer_tint) in bands {
            for i in 0..inner.len() {
                let j = (i + 1) % inner.len();
                add(vec![Point::new(inner[i], inner_tint), Point::new(outer[i], outer_tint), Point::new(outer[j], outer_tint), Point::new(inner[j], inner_tint)]);
            }
        }
        mesh
    }
}

pub(super) fn read(p: &Params, vm: &mut Runtime) -> R<Mesh> {
    let [x, y, w, h] = p.rect(vm, "rect")?;
    let mut area = [x, y, x + w, y + h];
    let mut radii = p.radii(vm, Vec2::new(w, h) * 0.5)?;
    let inset = p.int(vm, "inset")? != 0.;
    if inset {
        // Inside the borders.
        let [l, t, r, b] = [p.float(vm, "leftWidth")?, p.float(vm, "topWidth")?, p.float(vm, "rightWidth")?, p.float(vm, "bottomWidth")?];
        area = [x + l, y + t, (x + w - r).max(x + l), (y + h - b).max(y + t)];
        for (radius, width) in radii.iter_mut().zip([Vec2::new(l, t), Vec2::new(r, t), Vec2::new(r, b), Vec2::new(l, b)]) {
            *radius = (*radius - width).max(Vec2::ZERO);
        }
    }
    let shadow = Shadow { area, radii, color: p.color(vm, "color")?, offset: p.vec2(vm, "offset")?, blur: p.float(vm, "blurRadius")?.max(0.), spread: p.float(vm, "spreadRadius")?, inset };
    Ok(shadow.mesh())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shadow(inset: bool, blur: f32) -> Shadow {
        Shadow { area: [0., 0., 40., 20.], radii: [Vec2::ZERO; 4], color: Vec4::ONE, offset: Vec2::ZERO, blur, spread: 0., inset }
    }

    /// Opacity integrated over the mesh.
    fn weight(mesh: &Mesh) -> f32 {
        mesh.triangles().map(|t| (t[1].p - t[0].p).perp_dot(t[2].p - t[0].p) * 0.5 * (t[0].tint.w + t[1].tint.w + t[2].tint.w) / 3.).sum()
    }

    #[test]
    fn a_sharp_shadow_is_its_box() {
        assert!((weight(&shadow(false, 0.).mesh()) - 800.).abs() < 0.5);
        assert!(weight(&shadow(true, 0.).mesh()) < 0.5);
    }

    #[test]
    fn blur_spreads_outwards_and_stays_inside_when_inset() {
        let outer = shadow(false, 4.).mesh();
        assert!((weight(&outer) - 800.).abs() < 60., "{}", weight(&outer));
        assert!(outer.triangles().flatten().any(|p| p.p.x < -3.));
        let inner = shadow(true, 4.).mesh();
        assert!(weight(&inner) > 50.);
        assert!(inner.triangles().flatten().all(|p| p.p.x > -1e-3 && p.p.y < 20.001));
    }
}
