// SPDX-License-Identifier: MPL-2.0 AND Apache-2.0
//! The watermark a package asks for (`meta.watermark`); a conforming
//! player always draws it. Adaptation of krkrlivliv 167b98e4
//! `src/core/Mark.{h,cpp}` (LivLiv Player `runtime/brand.ts` sizes and
//! shapes; Apache-2.0, see the module notice). The logo is painted once
//! from distances to its strokes.
use super::puppet::{DrawItem, DrawList};
use super::{Box4, INF, Image, ImagePtr, Vec2, clamp01, js_round};
use std::sync::{Arc, OnceLock};

/// The logo box in logo units.
const BX: f64 = 27.;
const BY: f64 = 44.;
const BW: f64 = 430.;
const BH: f64 = 133.;
/// Room for the shadow and edge (logo units) and the picture resolution.
const PAD: f64 = 20.;
const SCALE: f64 = 1.5;
/// The blinking eye.
const EX: f64 = 145.;
const EY: f64 = 67.;
const ER: f64 = 13.5;
type Line = Vec<Vec2>;

fn quad(l: &mut Line, c: Vec2, e: Vec2) {
    let s = l[l.len() - 1];
    for i in 1..=8 {
        let t = f64::from(i) / 8.;
        let u = 1. - t;
        l.push([u * u * s[0] + 2. * u * t * c[0] + t * t * e[0], u * u * s[1] + 2. * u * t * c[1] + t * t * e[1]]);
    }
}
fn letters() -> &'static [Line] {
    static V: OnceLock<Vec<Line>> = OnceLock::new();
    V.get_or_init(|| {
        let mut o = vec![];
        for x in [101.5, 257.5] {
            let mut l = vec![[x, 62.5], [x, 141.5]];
            quad(&mut l, [x, 158.5], [x + 14., 158.5]);
            o.push(l);
        }
        for x in [145.0, 303.0] {
            o.push(vec![[x, 107.5], [x, 158.5]]);
        }
        for x in [176.3, 335.3] {
            o.push(vec![[x, 107.5], [x + 24.2, 158.5], [x + 48.4, 107.5]]);
        }
        o
    })
}
fn blush() -> &'static [Line] {
    static V: OnceLock<Vec<Line>> = OnceLock::new();
    V.get_or_init(|| vec![vec![[40.5, 122.], [49.5, 142.1]], vec![[60.5, 122.], [69.5, 142.1]], vec![[421.5, 122.], [412.5, 142.1]], vec![[441.5, 122.], [432.5, 142.1]]])
}
fn wink() -> &'static [Line] {
    static V: OnceLock<Vec<Line>> = OnceLock::new();
    V.get_or_init(|| vec![vec![[293.5, 77.], [312.5, 77.]]])
}
fn distance(ls: &[Line], x: f64, y: f64) -> f64 {
    let mut best = INF;
    for l in ls {
        for i in 1..l.len() {
            let (ax, ay) = (l[i - 1][0], l[i - 1][1]);
            let (dx, dy) = (l[i][0] - ax, l[i][1] - ay);
            let t = clamp01(((x - ax) * dx + (y - ay) * dy) / (dx * dx + dy * dy));
            best = best.min((x - ax - dx * t).hypot(y - ay - dy * t));
        }
    }
    best
}
/// Straight-alpha colour stacking.
#[derive(Default)]
struct Px {
    r: f64,
    g: f64,
    b: f64,
    a: f64,
}
impl Px {
    fn over(&mut self, r: f64, g: f64, b: f64, a: f64) {
        let o = a + self.a * (1. - a);
        if o <= 0. {
            return;
        }
        self.r = (r * a + self.r * self.a * (1. - a)) / o;
        self.g = (g * a + self.g * self.a * (1. - a)) / o;
        self.b = (b * a + self.b * self.a * (1. - a)) / o;
        self.a = o;
    }
}
/// Negative distance inside → coverage.
fn cover(d: f64) -> f64 {
    clamp01(0.5 - d * SCALE)
}
fn shadow(d: f64) -> f64 {
    0.55 * 0.5 * libm::erfc(d / (BH * 0.06 * 2f64.sqrt()))
}
fn paint(x0: f64, y0: f64, w: f64, h: f64, center: bool, eye_only: bool) -> ImagePtr {
    let (iw, ih) = ((w * SCALE).ceil() as i32, (h * SCALE).ceil() as i32);
    let mut px = vec![0u8; iw as usize * ih as usize * 4];
    for j in 0..ih {
        for i in 0..iw {
            let x = x0 + (f64::from(i) + 0.5) / SCALE;
            let y = y0 + (f64::from(j) + 0.5) / SCALE;
            let dl = if eye_only { INF } else { distance(letters(), x, y) - 12.5 };
            let da = if eye_only { (x - EX).hypot(y - EY) - ER } else { (distance(blush(), x, y) - 6.25).min(distance(wink(), x, y) - 8.) };
            let d = dl.min(da);
            let mut p = Px::default();
            if center {
                let inside = cover(d);
                p.over(0., 0., 0., 0.2 * cover(d - 3.2) * (1. - inside));
                p.over(1., 1., 1., 0.3 * inside);
            } else {
                p.over(0., 0., 0., shadow(d));
                p.over(1., 1., 1., 0.95 * cover(dl));
                p.over(1., f64::from(0x4d) / 255., f64::from(0x5e) / 255., cover(da));
            }
            let q = 4 * (j as usize * iw as usize + i as usize);
            px[q..q + 4].copy_from_slice(&[p.r, p.g, p.b, p.a].map(|v| js_round(v * 255.) as u8));
        }
    }
    Arc::new(Image { w: iw, h: ih, rgba: Arc::new(px) })
}
fn eye_open(ms: f64) -> f64 {
    let f = ms % 5500. / 5500.;
    if f < 0.93 {
        1.
    } else if f < 0.955 {
        1. - (f - 0.93) / 0.025 * 0.88
    } else {
        0.12 + (f - 0.955) / 0.045 * 0.88
    }
}
fn rect(o: &mut DrawList, tex: i32, x0: f64, y0: f64, x1: f64, y1: f64) {
    let b = (o.positions.len() / 2) as u32;
    o.items.push(DrawItem { texture: tex, first_index: o.indices.len() as u32, index_count: 6, ..DrawItem::default() });
    for k in 0..4 {
        let (r, d) = (k & 1 != 0, k & 2 != 0);
        o.positions.extend([(if r { x1 } else { x0 }) as f32, (if d { y1 } else { y0 }) as f32]);
        o.tex_coords.extend([if r { 1. } else { 0. }, if d { 1. } else { 0. }]);
        o.colors.push(0xffff_ffff);
    }
    o.indices.extend([0, 1, 2, 2, 1, 3].map(|k| b + k));
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Kind {
    #[default]
    None,
    Logo,
    Text,
}
/// `Mark`.
#[derive(Clone, Debug, Default)]
pub struct Mark {
    kind: Kind,
    center: bool,
    text_size: f64,
    text_pad: f64,
    tex: Vec<ImagePtr>,
}
impl Mark {
    /// The author's text mark: `img` holds the text, `size` its height and
    /// `pad` the room around it (picture pixels).
    pub fn set_text(&mut self, img: ImagePtr, size: f64, pad: f64) {
        self.kind = Kind::Text;
        self.tex = vec![img];
        self.text_size = size;
        self.text_pad = pad;
    }
    pub fn set_logo(&mut self, center: bool) {
        // The same pictures for every character.
        static CORNER: OnceLock<[ImagePtr; 2]> = OnceLock::new();
        static MID: OnceLock<[ImagePtr; 2]> = OnceLock::new();
        let pics = |c: bool| {
            [paint(BX - PAD, BY - PAD, BW + 2. * PAD, BH + 2. * PAD, c, false), paint(EX - ER - PAD, EY - ER - PAD, 2. * (ER + PAD), 2. * (ER + PAD), c, true)]
        };
        self.kind = Kind::Logo;
        self.center = center;
        self.tex = CORNER.get_or_init(|| pics(false)).to_vec();
        if center {
            self.tex.extend(MID.get_or_init(|| pics(true)).iter().cloned());
        }
    }
    pub fn active(&self) -> bool {
        self.kind != Kind::None
    }
    pub fn textures(&self) -> &[ImagePtr] {
        &self.tex
    }
    /// `frame`: the fitted box (model coordinates); `unit`: model units per
    /// screen pixel; `ms`: the time (the logo's eye blinks).
    pub fn draw(&self, o: &mut DrawList, f: &Box4, unit: f64, ms: f64) {
        o.clear();
        (o.s, o.tx, o.ty) = (1., 0., 0.);
        if self.kind == Kind::None {
            return;
        }
        let (w, h) = (f[2] - f[0], f[3] - f[1]);
        let s = w.min(h);
        let margin = (12. * unit).max(s * 0.035);
        let (right, bottom) = (f[2] - margin, f[3] - margin);
        if self.kind == Kind::Text {
            let Some(t) = self.tex.first() else { return };
            let k = (12. * unit).max(s * 0.026) / self.text_size;
            let (x1, y1) = (right + self.text_pad * k, bottom + self.text_pad * k);
            rect(o, 0, x1 - f64::from(t.w) * k, y1 - f64::from(t.h) * k, x1, y1);
            return;
        }
        // (x, y): top left.
        let logo = |o: &mut DrawList, t: i32, x: f64, y: f64, lw: f64| {
            let k = lw / BW;
            let e = eye_open(ms);
            let (ex, ey) = (x + (EX - BX) * k, y + (EY - BY) * k);
            let r = (ER + PAD) * k;
            rect(o, t, x - PAD * k, y - PAD * k, x + (BW + PAD) * k, y + (BH + PAD) * k);
            rect(o, t + 1, ex - r, ey - r * e, ex + r, ey + r * e);
        };
        if self.center {
            let cw = s * 0.3;
            logo(o, 2, f[0] + (w - cw) / 2., f[1] + h * 0.62 - cw * BH / BW / 2., cw);
        }
        let lw = (64. * unit).max(s * 0.13);
        logo(o, 0, right - lw, bottom - lw * BH / BW, lw);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn the_logo_paints_once_and_draws_two_rects_per_logo() {
        let mut m = Mark::default();
        assert!(!m.active());
        m.set_logo(true);
        assert_eq!(m.textures().len(), 4);
        let t = &m.textures()[0];
        assert_eq!((t.w, t.h), (705, 260));
        let mut o = DrawList::default();
        m.draw(&mut o, &[0., 0., 1000., 800.], 1., 0.);
        assert_eq!(o.items.len(), 4);
        assert_eq!(o.indices.len(), 24);
        assert_eq!(eye_open(0.), 1.);
        assert!((eye_open(5500. * 0.955) - 0.12).abs() < 1e-9);
    }
}
