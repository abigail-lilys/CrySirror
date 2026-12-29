// SPDX-License-Identifier: MPL-2.0 AND Apache-2.0
//! Drawing (layers in order as mesh + picture + blend + stencil items),
//! touch handling and view mapping. Adaptation of krkrlivliv 167b98e4
//! `src/core/PuppetDraw.cpp` (LivLiv Player, Apache-2.0; see the module
//! notice).
use super::{Fit, InPart, Layer, Puppet, Touch};
use crate::livliv::model::Group;
use crate::livliv::params::{eye_fade, parts_gains, smile_eyes};
use crate::livliv::{Box4, INF, Vec2, clamp01, clampd, js_round, smooth};
use crysirror_puppet_physics::livliv::{CROUCH_CAM, TOP_ROOM};
use crysirror_puppet_physics::soft::{DENT_R, TAKE, dent_norm};

const FACE_REF: u32 = 251;
/// Steps of the soft white-of-eye edge.
const SOFT_LEVELS: i32 = 8;
const SHADOW_K: [f64; 3] = [0.48, 0.76, 0.68];
const TURN_K: [f64; 3] = [0.42, 0.72, 0.66];
const LID_K: [f64; 3] = [0.52, 0.64, 0.44];
fn byte_of(v: f64) -> u32 {
    clampd(js_round(v * 255.), 0., 255.) as u32
}
/// Premultiplied white.
fn grey(a: f64) -> u32 {
    let v = byte_of(a);
    v | v << 8 | v << 16 | v << 24
}
fn alpha_only(a: f64) -> u32 {
    0x00ff_ffff | byte_of(a) << 24
}
fn rgb_only(a: f64) -> u32 {
    let v = byte_of(a);
    v | v << 8 | v << 16
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Blend {
    #[default]
    Normal,
    /// dst × (1 − α × absorb).
    Multiply,
    Add,
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Stencil {
    #[default]
    None,
    Write,
    Test,
}
/// One draw of a texture over an index range. A `Write` with no indices
/// clears the stencil.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DrawItem {
    /// Index into `Puppet::textures`, -1 for none.
    pub texture: i32,
    pub blend: Blend,
    pub stencil: Stencil,
    pub stencil_ref: u32,
    /// A `Write` marks where alpha exceeds this.
    pub cut: f32,
    pub absorb: [f32; 3],
    pub first_index: u32,
    pub index_count: u32,
}
impl Default for DrawItem {
    fn default() -> Self {
        Self { texture: -1, blend: Blend::Normal, stencil: Stencil::None, stencil_ref: 0, cut: 0.5, absorb: [0.; 3], first_index: 0, index_count: 0 }
    }
}
/// RGBA8 colours; every picture is used premultiplied. Vertices are placed
/// at `x * s + tx, y * s + ty` (approach and hop moves).
#[derive(Clone, Debug, PartialEq)]
pub struct DrawList {
    pub positions: Vec<f32>,
    pub tex_coords: Vec<f32>,
    pub colors: Vec<u32>,
    pub indices: Vec<u32>,
    pub items: Vec<DrawItem>,
    pub s: f64,
    pub tx: f64,
    pub ty: f64,
}
impl Default for DrawList {
    fn default() -> Self {
        Self { positions: vec![], tex_coords: vec![], colors: vec![], indices: vec![], items: vec![], s: 1., tx: 0., ty: 0. }
    }
}
impl DrawList {
    pub fn clear(&mut self) {
        self.positions.clear();
        self.tex_coords.clear();
        self.colors.clear();
        self.indices.clear();
        self.items.clear();
    }
}

struct Mover {
    s: f64,
    tx: f64,
    ty: f64,
}

impl Puppet {
    fn push_mesh(o: &mut DrawList, l: &Layer, v: &[f32], color: u32) -> (u32, u32) {
        let base = (o.positions.len() / 2) as u32;
        let first = o.indices.len() as u32;
        o.positions.extend_from_slice(v);
        o.tex_coords.extend_from_slice(&l.uv);
        o.colors.extend(std::iter::repeat_n(color, v.len() / 2));
        o.indices.extend(l.tri.iter().map(|t| base + t));
        (first, l.tri.len() as u32)
    }
    #[allow(clippy::too_many_arguments)]
    fn emit(o: &mut DrawList, l: &Layer, tex: i32, alpha: f64, verts: Option<&[f32]>, st: Stencil, sref: u32, cut: f32, absorb: Option<&[f64; 3]>) {
        if tex < 0 || l.tri.is_empty() {
            return;
        }
        let mut it = DrawItem { texture: tex, stencil: st, stencil_ref: sref, cut, ..DrawItem::default() };
        if let Some(a) = absorb {
            it.blend = Blend::Multiply;
            it.absorb = a.map(|v| v as f32);
        }
        let color = if st == Stencil::Write {
            0xffff_ffff
        } else if absorb.is_some() {
            alpha_only(alpha)
        } else {
            grey(alpha)
        };
        (it.first_index, it.index_count) = Self::push_mesh(o, l, verts.unwrap_or(&l.out), color);
        o.items.push(it);
    }
    fn emit_plain(o: &mut DrawList, l: &Layer, tex: i32, alpha: f64) {
        Self::emit(o, l, tex, alpha, None, Stencil::None, 0, 0.5, None);
    }
    /// An overlay whose strength `f(x, y, u, v)` varies over the layer; each
    /// triangle is split `sub` ways into vertex colours.
    fn emit_shaded(o: &mut DrawList, l: &Layer, tex: i32, blend: Blend, absorb: Option<&[f64; 3]>, sub: i32, f: impl Fn(f64, f64, f64, f64) -> f64) {
        if tex < 0 {
            return;
        }
        let mut it = DrawItem { texture: tex, blend, first_index: o.indices.len() as u32, ..DrawItem::default() };
        if let Some(a) = absorb {
            it.absorb = a.map(|v| v as f32);
        }
        let color = |a: f64| match blend {
            Blend::Multiply => alpha_only(a),
            Blend::Add => rgb_only(a),
            Blend::Normal => grey(a),
        };
        let at: Vec<f64> = (0..l.out.len() / 2).map(|i| f(f64::from(l.out[2 * i]), f64::from(l.out[2 * i + 1]), f64::from(l.uv[2 * i]), f64::from(l.uv[2 * i + 1]))).collect();
        let push = |o: &mut DrawList, x: f64, y: f64, u: f64, v: f64, a: f64| {
            o.positions.extend([x as f32, y as f32]);
            o.tex_coords.extend([u as f32, v as f32]);
            o.colors.push(color(a));
        };
        for t in (0..l.tri.len()).step_by(3) {
            let q = [l.tri[t] as usize, l.tri[t + 1] as usize, l.tri[t + 2] as usize];
            let p: [[f64; 4]; 3] = std::array::from_fn(|k| {
                [f64::from(l.out[2 * q[k]]), f64::from(l.out[2 * q[k] + 1]), f64::from(l.uv[2 * q[k]]), f64::from(l.uv[2 * q[k] + 1])]
            });
            let mix = |b: f64, c: f64, k: usize| p[0][k] + (p[1][k] - p[0][k]) * b + (p[2][k] - p[0][k]) * c;
            let fm = |b: f64, c: f64| f(mix(b, c, 0), mix(b, c, 1), mix(b, c, 2), mix(b, c, 3));
            let mut n = sub;
            if n > 1 {
                // Triangles whose strength does not change are not split.
                let a0 = at[q[0]];
                let m = [fm(1. / 3., 1. / 3.), fm(0.5, 0.), fm(0., 0.5), fm(0.5, 0.5)];
                let mut d = (at[q[1]] - a0).abs().max((at[q[2]] - a0).abs());
                for v in m {
                    d = d.max((v - a0).abs());
                }
                if d < 0.002 {
                    n = 1;
                }
            }
            if n == 1 && at[q[0]] < 0.002 && at[q[1]] < 0.002 && at[q[2]] < 0.002 {
                continue;
            }
            let base = (o.positions.len() / 2) as u32;
            if n == 1 {
                for k in 0..3 {
                    push(o, p[k][0], p[k][1], p[k][2], p[k][3], at[q[k]]);
                }
                o.indices.extend([base, base + 1, base + 2]);
                continue;
            }
            for r in 0..=n {
                for c in 0..=n - r {
                    let (b, e) = (f64::from(c) / f64::from(n), f64::from(r) / f64::from(n));
                    let (x, y, u, v) = (mix(b, e, 0), mix(b, e, 1), mix(b, e, 2), mix(b, e, 3));
                    push(o, x, y, u, v, f(x, y, u, v));
                }
            }
            let mut row = base;
            for r in 0..n {
                let w = (n - r + 1) as u32;
                let next = row + w;
                for c in 0..w - 1 {
                    o.indices.extend([row + c, row + c + 1, next + c]);
                    if c + 2 < w {
                        o.indices.extend([row + c + 1, next + c + 1, next + c]);
                    }
                }
                row = next;
            }
        }
        it.index_count = o.indices.len() as u32 - it.first_index;
        if it.index_count != 0 {
            o.items.push(it);
        }
    }

    /// The automatic moves (x, y as screen fractions, y up).
    pub fn set_move(&mut self, x: f64, s: f64, talk_hop: f64, act_y: f64, cam_y: f64, act_s: f64) {
        self.move_x = x;
        self.move_s = s;
        self.act_s = act_s;
        if self.fb.is_none() {
            self.move_y = talk_hop + act_y + cam_y;
            self.crouch = 0.;
            self.dip = 0.;
            return;
        }
        self.move_y = act_y.max(0.);
        self.crouch = act_y.min(0.) + (-CROUCH_CAM).max(cam_y.min(0.));
        self.dip = talk_hop.min(0.);
    }
    /// The automatic moves as a scale and shift inside the fitted box.
    fn mover(&self) -> Mover {
        let f = self.fit_box(if self.m.anchors.frame.is_some() { Fit::Frame } else { Fit::Whole });
        let w: Box4 = [0., 0., self.m.canvas_w, self.m.canvas_h];
        let b = if self.fb.is_some() { w } else { f };
        let h = f[3] - f[1];
        let (cy, cx) = ((b[1] + b[3]) / 2., (b[0] + b[2]) / 2.);
        let place = |s: f64| {
            let mut ty = cy - cy * s - self.move_y * h;
            if self.cut_bottom {
                // Keep a cut bottom edge out of the frame.
                ty += 0f64.max(self.m.canvas_h - (self.m.canvas_h * s + ty));
            }
            if let Some(fb) = &self.fb {
                // Scale around the feet.
                ty = fb.ground_y * (1. - s) - self.move_y * h;
            }
            ty
        };
        let mut s = if self.move_s > 0. { self.move_s } else { 1. };
        let mut ty = place(s);
        if self.act_s > 1. {
            // Approaching must not cut off the top of the head.
            let top = self.m.anchors.top_y;
            let k0 = s / self.act_s;
            let t0 = top * k0 + place(k0);
            let edge = b[1];
            let lim = t0.min(edge + TOP_ROOM * (b[3] - b[1]));
            if t0 > edge && top * s + ty < lim {
                if self.fb.is_some() {
                    let (mut lo, mut hi) = (k0, s);
                    for _ in 0..20 {
                        let q = (lo + hi) / 2.;
                        if top * q + place(q) < lim {
                            hi = q;
                        } else {
                            lo = q;
                        }
                    }
                    s = lo;
                    ty = place(s);
                } else {
                    ty += lim - (top * s + ty);
                }
            }
        }
        Mover { s, tx: cx - cx * s + if self.fb.is_some() { 0. } else { self.move_x * (f[2] - f[0]) }, ty }
    }
    pub fn to_view(&self, p: Vec2) -> Vec2 {
        let v = self.mover();
        [p[0] * v.s + v.tx, p[1] * v.s + v.ty]
    }
    pub fn from_view(&self, p: Vec2) -> Vec2 {
        let v = self.mover();
        [(p[0] - v.tx) / v.s, (p[1] - v.ty) / v.s]
    }
    pub fn fit_box(&self, fit: Fit) -> Box4 {
        let whole = [0., 0., self.m.canvas_w, self.m.canvas_h];
        let Some(f) = self.m.anchors.frame else { return whole };
        if fit == Fit::Whole {
            return whole;
        }
        let Some(fb) = &self.fb else { return f };
        if fit == Fit::Frame {
            return f;
        }
        let y0 = f[1];
        let y1 = self.m.canvas_h.min(fb.knee_y + 0.18 * (fb.ankle_y - fb.knee_y));
        if !(y1 - y0 > f[3] - f[1]) {
            return f;
        }
        let cx = (f[0] + f[2]) / 2.;
        let w = (y1 - y0) * (f[2] - f[0]) / (f[3] - f[1]);
        [cx - w / 2., y0, cx + w / 2., y1]
    }

    fn draw_mouth(&self, o: &mut DrawList, l: &Layer, a: f64) {
        let mo = clamp01(self.params.mouth_open);
        let f = self.mouth_frame.min(l.frames.len() as i32 - 1);
        if f <= 0 || f == self.vis_shut {
            Self::emit_plain(o, l, l.frames[f.max(0) as usize], a);
            return;
        }
        let fu = f as usize;
        let py = l.def.pivot.map_or(l.def.y, |p| p[1]);
        let k = if self.frame_kind[fu] == "half" { 0.88 + 0.12 * self.frame_ease(fu, mo) } else { 0.9 + 0.1 * self.frame_ease(fu, mo) };
        let mut v = l.out.clone();
        for i in (1..v.len()).step_by(2) {
            v[i] = (f64::from(v[i]) + (f64::from(l.rest[i]) - py) * (k - 1.) * (1. - f64::from(l.w_jaw[i >> 1]))) as f32;
        }
        Self::emit(o, l, l.frames[fu], a, Some(&v), Stencil::None, 0, 0.5, None);
    }
    fn draw_new_brows(&self, o: &mut DrawList) {
        for e in &self.layers {
            if e.brow_tex >= 0 && e.def.role == "expr" && !self.hidden.contains(&e.def.id) {
                let a = self.expr_alpha(&e.def) * self.mood_alpha(&e.def);
                if a > 0.01 {
                    Self::emit(o, e, e.brow_tex, a, (!e.out_b.is_empty()).then_some(&e.out_b[..]), Stencil::None, 0, 0.5, None);
                }
            }
        }
    }

    pub fn draw(&self, o: &mut DrawList) {
        o.clear();
        let mv = self.mover();
        (o.s, o.tx, o.ty) = (mv.s, mv.tx, mv.ty);
        if self.layers.is_empty() {
            return;
        }
        let p = &self.params;
        let a = &self.m.anchors;
        let layers = &self.layers;
        let (mut last_expr, mut last_brow) = (-1i32, -1i32);
        for (i, l) in layers.iter().enumerate() {
            if self.talk_left > 0. && l.def.role == "expr" {
                last_expr = i as i32;
            }
            if l.def.id == "brows" || l.def.role == "expr_brows" {
                last_brow = i as i32;
            }
        }
        let mut deferred: Option<(usize, f64)> = None;
        let mut new_brows = last_brow < 0;
        let fx = self.fx;
        let (bs, gs) = (fx.shadow, fx.shading);
        let shadow_on = bs > 0. && self.bangs >= 0 && layers[self.bangs as usize].def.depth > 0.;
        let gloss_on = gs > 0.;
        let mut face_stencil = false;
        let mut sref = 0u32;
        let nb = self.body_offset(a.cx, a.neck_y);
        let hp = self.head_xform(a.cx, a.cy, 0.);
        let (head_x, head_y) = (hp[0] + nb[0], hp[1] + nb[1]);
        let (ang, ang_y) = (p.angle_x / 30., p.angle_y / 30.);
        // The shade of the side turned away.
        let far = |o: &mut DrawList, l: &Layer, x0: f64, y0: f64, span: f64, dir: f64, amount: f64| {
            let q = span.max(1.);
            Self::emit_shaded(o, l, l.tex, Blend::Multiply, Some(&TURN_K), 1, |x, y, _, _| {
                smooth(0.18, 1.05, (x - x0) / q * dir) * (1. - smooth(0.20, 1.30, ((y - y0) / q).abs())) * amount
            });
        };
        let mut soft_levels = vec![0i32; layers.len()];
        let mut stencil_refs = vec![0u32; layers.len()];
        for l in layers {
            if l.def.role_starts("iris_") && l.soft > 0. && !l.def.clip.is_empty() {
                let pi = self.layer_index(&l.def.clip);
                if pi >= 0 {
                    soft_levels[pi as usize] = SOFT_LEVELS;
                }
            }
        }
        // A Write without triangles clears the stencil.
        o.items.push(DrawItem { stencil: Stencil::Write, texture: -1, index_count: 0, ..DrawItem::default() });

        for li in 0..layers.len() {
            let l = &layers[li];
            let d = &l.def;
            let role = d.role.as_str();
            if let Some((k, da)) = deferred
                && li as i32 > last_expr
            {
                self.draw_mouth(o, &layers[k], da);
                deferred = None;
            }
            if !new_brows && li as i32 > last_brow {
                new_brows = true;
                self.draw_new_brows(o);
            }
            stencil_refs[li] = 0;
            if self.hidden.contains(&d.id) {
                continue;
            }
            let ma = self.mood_alpha(d);
            if ma <= 0.01 {
                continue;
            }
            if li as i32 == self.bangs && shadow_on && face_stencil {
                // The shadow the bangs cast on the face.
                let hf = &self.hair_field;
                let cf = &self.chain_front;
                let fh = 40f64.max(a.face[3] - a.face[1]);
                let fl = 0.5 * (hf.front_l[0].x + hf.front_l[1].x + hf.front_r[0].x + hf.front_r[1].x);
                let bx = (cf[0].x + cf[1].x + fl) * 0.5;
                let sx = (-ang * 0.032 * fh + bx * 0.36) * bs;
                let sy = (0.025 * fh + ang_y * 0.020 * fh) * bs;
                let mut v = vec![0f32; l.out.len()];
                for t in [[0.48, 0.088 * bs], [1.0, 0.062 * bs]] {
                    for i in (0..v.len()).step_by(2) {
                        v[i] = (f64::from(l.out[i]) + sx * t[0]) as f32;
                        v[i + 1] = (f64::from(l.out[i + 1]) + sy * t[0]) as f32;
                    }
                    Self::emit(o, l, l.tex, 0.18f64.min(t[1]), Some(&v), Stencil::Test, FACE_REF, 0., Some(&SHADOW_K));
                }
            }
            if matches!(role, "hole" | "edge" | "edge_wide") {
                continue;
            }
            if role == "mouth" && l.frames.len() >= 3 {
                if (li as i32) < last_expr {
                    deferred = Some((li, ma));
                } else {
                    self.draw_mouth(o, l, ma);
                }
                continue;
            }
            if role == "expr" {
                let al = self.expr_alpha(d);
                let e = self.eyes_alpha(l, al);
                let tex = if self.talk_left > 0. && l.talk >= 0 { l.talk } else { l.tex };
                if e == al {
                    if al > 0.01 {
                        Self::emit_plain(o, l, tex, al * ma);
                    }
                } else if al.max(e) > 0.01 {
                    let a0 = (if al > 0.01 { al } else { 0. }) * ma;
                    let z1 = e * ma;
                    let zz = l.eye_zone;
                    Self::emit_shaded(o, l, tex, Blend::Normal, None, 4, |_, _, u, v| {
                        let mut z = 0f64;
                        for k in 0..2 {
                            let x = (u - f64::from(zz[4 * k])).abs() / f64::from(zz[4 * k + 2]);
                            let y = (v - f64::from(zz[4 * k + 1])).abs() / f64::from(zz[4 * k + 3]);
                            z = z.max(1. - smooth(1., smile_eyes::SOFT, (x * x * x * x + y * y * y * y).sqrt().sqrt()));
                        }
                        a0 + (z1 - a0) * z
                    });
                }
                continue;
            }
            if role == "expr_brows" {
                let al = self.expr_alpha(d);
                if al > 0.01 {
                    Self::emit_plain(o, l, l.tex, al * ma);
                }
                continue;
            }
            if d.id == "brows" {
                let mut fade = 0f64;
                for e in layers {
                    if e.def.role == "expr" && (e.def.brows == "redrawn" || e.brow_tex >= 0) && !self.hidden.contains(&e.def.id) {
                        fade = fade.max(self.expr_alpha(&e.def));
                    }
                }
                let al = (1. - fade) * self.brow_style.over_bangs_alpha.unwrap_or(1.);
                if al > 0.01 {
                    Self::emit_plain(o, l, l.tex, al * ma);
                }
                continue;
            }
            if d.role_starts("lid_") {
                let al = 1. - smooth(0.05, 0.35, self.drawn_open(if role == "lid_L" { p.eye_l_open } else { p.eye_r_open }));
                if al > 0.01 {
                    Self::emit_plain(o, l, l.tex, al * ma);
                }
                continue;
            }
            let handover = true;
            if d.role_starts("eye_") {
                Self::emit_plain(o, l, l.tex, eye_fade(self.drawn_open(if role == "eye_L" { p.eye_l_open } else { p.eye_r_open }), handover) * ma);
                if l.mask >= 0 {
                    // The white of the eye into the stencil; with a moving
                    // iris, its soft edge in steps.
                    let n = 1.max(soft_levels[li]) as u32;
                    if sref + n > 250 {
                        sref = 0;
                    }
                    stencil_refs[li] = sref + 1;
                    if n == 1 {
                        sref += 1;
                        Self::emit(o, l, l.mask, 1., None, Stencil::Write, sref, 0.5, None);
                    } else {
                        let (first, count) = Self::push_mesh(o, l, &l.out, 0xffff_ffff);
                        for k in 1..=n {
                            sref += 1;
                            o.items.push(DrawItem {
                                texture: l.mask,
                                stencil: Stencil::Write,
                                stencil_ref: sref,
                                cut: ((f64::from(k) - 0.5) / f64::from(n)) as f32,
                                first_index: first,
                                index_count: count,
                                ..DrawItem::default()
                            });
                        }
                    }
                }
                continue;
            }
            if role == "blush" {
                let al = self.blush_of(d);
                if al > 0.01 {
                    Self::emit_plain(o, l, l.tex, al.min(1.) * ma);
                }
                continue;
            }
            if d.role_starts("iris_") || d.role_starts("shine_") {
                let pi = if d.clip.is_empty() { -1 } else { self.layer_index(&d.clip) };
                let open = self.drawn_open(if role.ends_with('L') { p.eye_l_open } else { p.eye_r_open });
                let alpha = eye_fade(open, handover) * ma;
                if pi >= 0 && stencil_refs[pi as usize] != 0 {
                    let er = stencil_refs[pi as usize];
                    let n = 1.max(soft_levels[pi as usize]);
                    if n == 1 {
                        Self::emit(o, l, l.tex, alpha, None, Stencil::Test, er, 0.5, None);
                    } else {
                        for k in 1..=n {
                            let c = f64::from(k) / f64::from(n);
                            let al = alpha * ((if c >= 0.5 { 1. } else { 0. }) * (1. - l.soft) + c * l.soft);
                            if al > 0.002 {
                                Self::emit(o, l, l.tex, al, None, Stencil::Test, er + k as u32 - 1, 0.5, None);
                            }
                        }
                    }
                }
                if gloss_on && d.role_starts("iris_") && pi >= 0 && layers[pi as usize].mask >= 0 && !self.hidden.contains(&layers[pi as usize].def.id) && open > 0.12 {
                    // The shade under the upper lid.
                    let e = &layers[pi as usize];
                    let (mut y0, mut y1) = (INF, -INF);
                    for i in (1..e.out.len()).step_by(2) {
                        y0 = y0.min(f64::from(e.out[i]));
                        y1 = y1.max(f64::from(e.out[i]));
                    }
                    if y1 > y0 + 4. {
                        let h = (y1 - y0).max(1.);
                        let al = 0.065f64.min(0.045 * eye_fade(open, handover) * gs);
                        Self::emit_shaded(o, e, e.mask, Blend::Multiply, Some(&LID_K), 4, |_, y, _, _| {
                            let t = (y - y0) / h;
                            (1. - smooth(0.02, 0.26, t)) * smooth(-0.10, 0.02, t) * al
                        });
                    }
                }
                continue;
            }
            Self::emit_plain(o, l, l.tex, ma);
            if d.group == Group::Body && gloss_on && self.body_yaw.abs() > 0.5 {
                let fb = self.fb.as_ref();
                let hem = fb.map_or(0., |f| a.body.as_ref().and_then(|b| b.hem_y).unwrap_or(f.hy));
                far(
                    o,
                    l,
                    head_x,
                    if fb.is_some() { (a.neck_y + hem) * 0.52 } else { (a.neck_y + a.bottom_y) * 0.5 },
                    120f64.max((a.face[2] - a.face[0]) * if fb.is_some() { 1.75 } else { 1.45 }),
                    if self.body_yaw < 0. { -1. } else { 1. },
                    0.095f64.min(0.068 * 1f64.min(self.body_yaw.abs() / 22.) * gs) * ma,
                );
            }
            if d.id == "face" {
                if gloss_on && p.angle_x.abs() > 0.5 {
                    far(o, l, head_x, head_y, a.rx, if p.angle_x < 0. { -1. } else { 1. }, 0.10f64.min(0.072 * 1f64.min(ang.abs()) * gs) * ma);
                }
                if shadow_on {
                    Self::emit(o, l, l.tex, 1., None, Stencil::Write, FACE_REF, 0.45, None);
                    face_stencil = true;
                }
            }
            if li as i32 == self.bangs && gloss_on && l.shine >= 0 {
                // Hair gloss, flowing over the bangs as the head turns.
                let hf = &self.hair_field;
                let fl = 0.5 * (hf.front_l[0].x + hf.front_r[0].x);
                let gx = head_x + ang * 0.34 * a.rx + (self.chain_front[0].x + fl) * 0.40;
                let gy = head_y - 0.47 * a.ry - ang_y * 0.22 * a.ry;
                let (w, h) = (a.rx, a.ry * 0.76);
                let al = 0.21f64.min(0.155 * gs) * ma;
                Self::emit_shaded(o, l, l.shine, Blend::Add, None, 3, |x, y, _, _| {
                    let (qx, qy) = ((x - gx) / w, (y - gy) / h);
                    let arch = qy + 0.24 * qx * qx;
                    let band = (-arch * arch * 44.).exp() * (-qx * qx * 1.35).exp();
                    if band < 0.004 {
                        return 0.;
                    }
                    band * (0.22 + 0.78 * (0.5 + 0.5 * (qx * 16. + 0.4).sin() * (qx * 27. - 0.5).cos()).max(0.).powf(1.35)) * al
                });
            }
        }
        if let Some((k, da)) = deferred {
            self.draw_mouth(o, &layers[k], da);
        }
        if !new_brows {
            self.draw_new_brows(o);
        }
    }

    // ------------------------------------------------------------ touch
    /// The rest position under the drawn point (x, y) of a layer.
    fn rest_on(l: &Layer, x: f64, y: f64) -> Option<Vec2> {
        let (o, r, t) = (&l.out, &l.rest, &l.tri);
        let f = |v: &[f32], i: usize| f64::from(v[i]);
        for i in (0..t.len()).step_by(3) {
            let (pa, pb, pc) = (2 * t[i] as usize, 2 * t[i + 1] as usize, 2 * t[i + 2] as usize);
            let (ax, ay, bx, by, cx, cy) = (f(o, pa), f(o, pa + 1), f(o, pb), f(o, pb + 1), f(o, pc), f(o, pc + 1));
            if x < ax.min(bx).min(cx) || x > ax.max(bx).max(cx) || y < ay.min(by).min(cy) || y > ay.max(by).max(cy) {
                continue;
            }
            let d = (by - cy) * (ax - cx) + (cx - bx) * (ay - cy);
            if d.abs() < 1e-6 {
                continue;
            }
            let u = ((by - cy) * (x - cx) + (cx - bx) * (y - cy)) / d;
            let v = ((cy - ay) * (x - cx) + (ax - cx) * (y - cy)) / d;
            let w = 1. - u - v;
            if u < -1e-4 || v < -1e-4 || w < -1e-4 {
                continue;
            }
            return Some([u * f(r, pa) + v * f(r, pb) + w * f(r, pc), u * f(r, pa + 1) + v * f(r, pb + 1) + w * f(r, pc + 1)]);
        }
        None
    }
    pub fn touch(&mut self, phase: Touch, x: f64, y: f64) -> bool {
        if self.soft.is_none() {
            return false;
        }
        if phase == Touch::Down {
            let s = self.soft.as_ref().expect("soft");
            if !s.has_cheeks || !x.is_finite() || !y.is_finite() || !(parts_gains(&self.tuning).cheek > 0.) {
                return false;
            }
            let f = self.layer_index("face");
            let rest = if f >= 0 { Self::rest_on(&self.layers[f as usize], x, y).unwrap_or([x, y]) } else { [x, y] };
            let mut best = None;
            let mut most = TAKE;
            for (k, r) in s.runs.iter().enumerate() {
                if !r.is_cheek() {
                    continue;
                }
                let w = r.at(rest[0], rest[1]);
                if w > most {
                    most = w;
                    best = Some(k);
                }
            }
            let Some(bk) = best else { return false };
            let gap = self.touch_reaction.as_ref().map_or(2., |r| r.gap);
            let goes_on = !s.touch_cancel && s.touch_up_t >= s.touch_down_t && self.time - s.touch_up_t <= gap;
            if !goes_on {
                let mut pool: Vec<String> = vec![];
                if let Some(r) = &self.touch_reaction {
                    for n in &r.pool {
                        let id = self.reaction_expression(n);
                        if !id.is_empty() && !pool.contains(&id) {
                            pool.push(id);
                        }
                    }
                }
                self.run_face.clear();
                if !pool.is_empty() {
                    if pool.len() > 1 {
                        pool.retain(|p| *p != self.own_face);
                    }
                    let k = (pool.len() - 1).min((self.react_random.next() * pool.len() as f64) as usize);
                    self.run_face = pool[k].clone();
                }
                self.own_face = if !self.run_face.is_empty() {
                    self.run_face.clone()
                } else {
                    self.touch_reaction.as_ref().map_or(String::new(), |r| self.reaction_expression(&r.expression))
                };
            }
            self.press_n = if goes_on { self.press_n + 1 } else { 1 };
            let time = self.time;
            let soft = self.soft.as_mut().expect("soft");
            soft.touch_down(bk, [x, y], rest, time);
            let br = &soft.runs[bk];
            let rp = DENT_R * br.def.radius[0].min(br.def.radius[1]);
            let at = br.press_at;
            let mut bend = 0f64;
            for l in &self.layers {
                for s in l.in_parts.iter().filter(|s: &&InPart| s.k == bk) {
                    let mut env = vec![0f32; l.rest.len() / 2];
                    for (j, &i) in s.i.iter().enumerate() {
                        env[i as usize] = s.d[4 * j + 1];
                    }
                    bend = bend.max(dent_norm(&l.rest, &l.tri, &env, at, rp));
                }
            }
            if bend > 0. {
                self.soft.as_mut().expect("soft").runs[bk].dent_norm = bend;
            }
            return true;
        }
        let time = self.time;
        let (c, sn) = (self.soft_roll[0], self.soft_roll[1]);
        let soft = self.soft.as_mut().expect("soft");
        let Some(k) = soft.held() else { return false };
        if phase == Touch::Move {
            let at = soft.runs[k].hold.at;
            let (dx, dy) = (x - at[0], y - at[1]);
            soft.touch_move(dx * c + dy * sn, -dx * sn + dy * c, time);
        } else {
            soft.touch_up(time, phase == Touch::Cancel);
        }
        true
    }
    /// Pokes the chains near (x, y); returns how many it moved.
    pub fn poke(&mut self, x: f64, y: f64, strength: f64) -> i32 {
        let mut hit = 0;
        for (c, d) in self.chains.iter_mut().zip(&self.chain_defs) {
            let reach = 1.5 * d.sigma.unwrap_or(40.) + 20.;
            let m = c.rest.len() / 2;
            let mut near = INF;
            for j in 0..m {
                near = near.min((f64::from(c.rest[2 * j]) - x).hypot(f64::from(c.rest[2 * j + 1]) - y));
            }
            if near > reach {
                continue;
            }
            hit += 1;
            let side = if x < f64::from(c.rest[0]) { 1. } else { -1. };
            for j in 1..m {
                let k = (1. - near / reach) * f64::from(c.s[j]) * 9. * strength;
                c.q[2 * j] = (f64::from(c.q[2 * j]) - side * k) as f32;
                c.q[2 * j + 1] = (f64::from(c.q[2 * j + 1]) + k * 0.3) as f32;
            }
        }
        hit
    }
    /// The current view position of `head`, `crown`, `eyes` or `body`, and
    /// a point at its side.
    pub fn anchor(&self, name: &str) -> Option<(Vec2, Vec2)> {
        if self.layers.is_empty() {
            return None;
        }
        let a = &self.m.anchors;
        let body = name == "body";
        let neck = self.body_offset(a.cx, a.neck_y);
        let point = |x: f64, y: f64| {
            let mut p;
            if body {
                p = self.body_offset(x, y);
                p[0] += x;
                p[1] += y;
            } else {
                p = self.head_xform(x, y, 0.);
                p[0] += neck[0];
                p[1] += neck[1];
            }
            self.to_view(p)
        };
        if name == "eyes" {
            if a.eyes.is_empty() {
                return None;
            }
            let cx = |i: usize| (a.eyes[i][0] + a.eyes[i][2]) / 2.;
            let cy = |i: usize| (a.eyes[i][1] + a.eyes[i][3]) / 2.;
            return Some(if a.eyes.len() >= 2 {
                let l = if cx(0) <= cx(1) { 0 } else { 1 };
                let r = 1 - l;
                (point((cx(l) + cx(r)) / 2., (cy(l) + cy(r)) / 2.), point(cx(r), cy(r)))
            } else {
                (point(cx(0), cy(0)), point(a.eyes[0][2], cy(0)))
            });
        }
        let (mut x, mut y, mut r) = (a.cx, a.cy, a.rx);
        if name == "crown" {
            y = a.top_y.max((a.cy - a.ry).min(a.hair_root_y));
        } else if body {
            x = a.chest.map_or(a.cx, |c| c[0]);
            y = a.chest.map_or_else(|| (a.neck_y + self.fb.as_ref().map_or(a.bottom_y, |f| f.hy)) / 2., |c| c[1]);
            r *= 1.5;
        } else if name != "head" {
            return None;
        }
        Some((point(x, y), point(x + r, y)))
    }
    /// The layers at a drawn point, front first.
    pub fn layers_at(&self, x: f64, y: f64) -> Vec<String> {
        let mut out = vec![];
        let mut solid = 0;
        let alpha_at = |l: &Layer, tex: i32| -> i32 {
            if tex < 0 {
                return 0;
            }
            let Some(r) = Self::rest_on(l, x, y) else { return 0 };
            let img = &self.textures[tex as usize];
            let (u, v) = ((r[0] - l.def.x) / l.def.w, (r[1] - l.def.y) / l.def.h);
            if u >= 0. && v >= 0. && u < 1. && v < 1. { i32::from(img.alpha((u * f64::from(img.w)) as i32, (v * f64::from(img.h)) as i32)) } else { 0 }
        };
        for l in self.layers.iter().rev() {
            if solid >= 2 {
                break;
            }
            if !self.shown(l) {
                continue;
            }
            let al = alpha_at(l, l.tex);
            if al < 8 {
                continue;
            }
            if !l.def.clip.is_empty() {
                let pi = self.layer_index(&l.def.clip);
                if pi >= 0 && alpha_at(&self.layers[pi as usize], self.layers[pi as usize].tex) < 128 {
                    continue;
                }
            }
            out.push(l.def.id.clone());
            if al >= 128 {
                solid += 1;
            }
        }
        out
    }
}
