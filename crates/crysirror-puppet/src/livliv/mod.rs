// SPDX-License-Identifier: MPL-2.0 AND Apache-2.0
//! LivLiv characters (`.livliv` packages, model format v4 `livliv-model`
//! and v3 `livemaker-puppet`). Rust adaptation of wamsoft/krkrlivliv
//! 167b98e4e495274f8a39b3aad992563d3035758b, `src/core/` — itself a C++
//! port of the LivLiv Player runtime (Apache-2.0, Copyright 2026 LivLiv;
//! notices and terms in docs/third-party/livliv-{notice,license}.txt).
//!
//! The modules follow the original files: [`model`] (Model.cpp), [`params`]
//! (Params.cpp), [`motion`] (Motion.cpp, MotionTables.cpp), [`character`]
//! (Character.cpp), [`puppet`] (Puppet.cpp, PuppetDraw.cpp), [`analysis`]
//! (the image readers of Dynamics.cpp) and [`mark`] (Mark.cpp). Springs,
//! the full-body and soft-part dynamics live in
//! `crysirror_puppet_physics::{chain, livliv, soft}`. A character draws
//! into a [`crysirror_image::mesh2d::Batch`], the kzgpu mesh contract the
//! original `GpuSink` fills.
pub mod analysis;
pub mod character;
pub mod mark;
pub mod model;
pub mod motion;
mod motion_tables;
pub mod params;
pub mod puppet;


pub use character::Character;
pub use model::{Keyforms, ModelDef};

use std::sync::Arc;

pub const PI: f64 = std::f64::consts::PI;
pub const INF: f64 = f64::INFINITY;

pub type Vec2 = [f64; 2];
pub type Vec3 = [f64; 3];
pub type Box4 = [f64; 4];

pub fn clampd(v: f64, lo: f64, hi: f64) -> f64 {
    hi.min(lo.max(v))
}
pub fn clamp01(v: f64) -> f64 {
    clampd(v, 0., 1.)
}
pub fn sign(v: f64) -> f64 {
    if v > 0. {
        1.
    } else if v < 0. {
        -1.
    } else {
        0.
    }
}
/// JavaScript `Math.round` (halves round up).
pub fn js_round(v: f64) -> f64 {
    (v + 0.5).floor()
}
pub fn smooth(a: f64, b: f64, x: f64) -> f64 {
    let t = clamp01((x - a) / (b - a));
    t * t * (3. - 2. * t)
}

/// The blink and gaze random source; a seed repeats the same motion.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Random(u32);
impl Random {
    pub fn new(seed: u32) -> Self {
        Self(seed)
    }
    pub fn next(&mut self) -> f64 {
        self.0 = self.0.wrapping_add(0x6d2b79f5);
        let mut t = self.0;
        t = (t ^ (t >> 15)).wrapping_mul(t | 1);
        t ^= t.wrapping_add((t ^ (t >> 7)).wrapping_mul(t | 61));
        f64::from(t ^ (t >> 14)) / 4294967296.
    }
}
/// `randomSeed` (`std::random_device`).
pub fn random_seed() -> u32 {
    use std::hash::{BuildHasher, Hasher};
    let mut h = std::collections::hash_map::RandomState::new().build_hasher();
    h.write_u64(std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos() as u64));
    h.finish() as u32
}

/// A straight-alpha RGBA image.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Image {
    pub w: i32,
    pub h: i32,
    pub rgba: Arc<Vec<u8>>,
}
impl Image {
    pub fn empty(&self) -> bool {
        self.w <= 0 || self.h <= 0
    }
    pub fn alpha(&self, x: i32, y: i32) -> u8 {
        self.rgba[4 * (y as usize * self.w as usize + x as usize) + 3]
    }
}
pub type ImagePtr = Arc<Image>;

/// `drawAlpha`: area-averages the image alpha onto a `cols` × `rows` grid
/// placed at (ox, oy, w, h) in grid cells (0..1; nearest when enlarging).
pub fn draw_alpha(img: &Image, cols: i32, rows: i32, ox: f64, oy: f64, w: f64, h: f64) -> Vec<f32> {
    let mut out = vec![0f32; cols as usize * rows as usize];
    if img.empty() || !(w > 0. && h > 0.) {
        return out;
    }
    let (sx, sy) = (f64::from(img.w) / w, f64::from(img.h) / h);
    let c0 = 0.max(ox.floor() as i32);
    let c1 = cols.min((ox + w).ceil() as i32);
    let r0 = 0.max(oy.floor() as i32);
    let r1 = rows.min((oy + h).ceil() as i32);
    if c1 <= c0 || r1 <= r0 {
        return out;
    }
    #[derive(Clone, Copy, Default)]
    struct Span {
        a: i32,
        b: i32,
        wa: f64,
        wb: f64,
    }
    let span_of = |from: f64, to: f64, n: i32| {
        let from = clampd(from, 0., f64::from(n));
        let to = clampd(to, 0., f64::from(n));
        let a = (n - 1).min(from.floor() as i32);
        let mut s = Span { a, b: (n - 1).min(a.max(to.ceil() as i32 - 1)), wa: 0., wb: 0. };
        if !(to > from) {
            s.b = s.a;
            return s;
        }
        if s.a == s.b {
            s.wa = to - from;
        } else {
            s.wa = f64::from(s.a + 1) - from;
            s.wb = to - f64::from(s.b);
        }
        s
    };
    let xs: Vec<Span> = (c0..c1).map(|c| span_of((f64::from(c) - ox) * sx, (f64::from(c + 1) - ox) * sx, img.w)).collect();
    let mut acc = vec![0f64; xs.len()];
    let px = &img.rgba;
    for r in r0..r1 {
        let ys = span_of((f64::from(r) - oy) * sy, (f64::from(r + 1) - oy) * sy, img.h);
        acc.fill(0.);
        for y in ys.a..=ys.b {
            let wy = if y == ys.a {
                ys.wa
            } else if y == ys.b {
                ys.wb
            } else {
                1.
            };
            if wy <= 0. {
                continue;
            }
            let row = 4 * y as usize * img.w as usize + 3;
            let p = |x: i32| f64::from(px[row + 4 * x as usize]);
            for (c, s) in xs.iter().enumerate() {
                let mut v = p(s.a) * s.wa;
                for x in s.a + 1..s.b {
                    v += p(x);
                }
                if s.b > s.a {
                    v += p(s.b) * s.wb;
                }
                acc[c] += v * wy;
            }
        }
        for c in 0..xs.len() {
            out[r as usize * cols as usize + c0 as usize + c] = (acc[c] / (sx * sy) / 255.) as f32;
        }
    }
    out
}

/// Strict base64 (`base64Decode`): `None` unless the text is padded base64.
pub fn base64_decode(s: &str) -> Option<Vec<u8>> {
    let b = s.as_bytes();
    if b.len() % 4 != 0 {
        return None;
    }
    let mut n = b.len();
    while n > 0 && b[n - 1] == b'=' {
        n -= 1;
    }
    if b.len() - n > 2 {
        return None;
    }
    let value = |c: u8| -> Option<u32> {
        Some(match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => return None,
        } as u32)
    };
    let mut out = Vec::with_capacity(b.len() / 4 * 3);
    let (mut acc, mut bits) = (0u32, 0);
    for &c in &b[..n] {
        acc = (acc << 6) | value(c)?;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn random_and_base64_match_the_original() {
        // mulberry32 with seed 0: first output 0x3d7d6d49 / 2^32 ... checked
        // against the JavaScript reference value.
        let mut r = Random::new(0);
        let v = r.next();
        assert!((v - 0.26642920868471265).abs() < 1e-15, "{v}");
        assert_eq!(base64_decode("AQID").unwrap(), [1, 2, 3]);
        assert_eq!(base64_decode("AQ==").unwrap(), [1]);
        assert!(base64_decode("AQ=").is_none());
        assert!(base64_decode("A===").is_none());
        assert!(base64_decode("AQ*D").is_none());
    }
}
