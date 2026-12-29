// SPDX-License-Identifier: MPL-2.0
//! RLD v1 hand-held camera over the current CG (UxAdvSystem 0x3a4d0,
//! 0x3ab50, 0x3ad40, 0x3ae00; TmAsyncHandycam 0x12680/0x128f0/0x13020).
//!
//! `0x54` crops a view-sized rectangle out of a "work" surface: the CG's
//! valid rectangle, rescaled by view/crop when the crop is not view-sized.
//! Each segment picks a duration in [tmin, tmax], a main offset in
//! [mmin, mmax] and a sub offset in [smin, smax]. The sub offset always
//! has a random sign; the main one alternates when flag bit 2 is set,
//! else it is random too. Flag bit 0 swaps the main axis to Y. Targets
//! are clamped to the work surface and reached with FCAsyncEffect::calcInt
//! interpolation; the next segment starts from the reached rectangle.
//! `0x56` with subtype 1 replaces the work image with another CG over a
//! 16-step 300 ms blend (c_draw); other forms queue new parameters for the
//! next segment boundary, moving to the new initial rectangle first.
//! `0x55` asks the effect to finish its segment (and, with flag bit 1,
//! return to the initial rectangle), waits, and leaves the background
//! clip at the final camera position (in CG pixels, both axes scaled by
//! the horizontal crop/view ratio as the original does).
//!
//! The native random source is the C runtime's; this module uses its own
//! generator. A positive blur blends frames with the previous output,
//! which the host does not reproduce.
use crate::clip::offset;
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Params {
    crop: [i32; 4],
    valid: [i32; 4],
    main: [i32; 2],
    sub: [i32; 2],
    time: [u32; 2],
    mode: i32,
    blur: i32,
    flags: i32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Command {
    Enter(Params),
    /// ctrlHandycam: parameters, transition time and its interpolation.
    Control(Params, u32, i32),
    /// drawHandycam(cg, x, y, w, h); non-positive w/h select the whole CG.
    Draw(i32, [i32; 4]),
    Leave,
}

fn fields(raw: &[u8]) -> Result<Vec<i32>> {
    raw.split(|b| *b == b',').map(crate::branch::number).collect()
}

impl Params {
    fn from(f: &[i32]) -> Result<Self> {
        ensure!(f.len() >= 17, "short ExHibit handycam parameters");
        let p = Self {
            crop: [f[0], f[1], f[2], f[3]],
            valid: [f[4], f[5], f[6], f[7]],
            main: [f[8], f[9]],
            sub: [f[10], f[11]],
            time: [u32::try_from(f[12])?, u32::try_from(f[13])?],
            mode: f[14],
            blur: f[15],
            flags: f[16],
        };
        ensure!(
            p.crop[2] > 0 && p.crop[3] > 0 && p.valid[2] > 0 && p.valid[3] > 0
                && (0..=3).contains(&p.mode) && (0..=16).contains(&p.blur)
                && p.flags & !0x3f == 0,
            "unsupported ExHibit handycam parameters"
        );
        Ok(p)
    }
}

impl Params {
    /// The parameters with both rectangles passed through `map`.
    pub fn mapped(self, map: impl Fn([i32; 4]) -> [i32; 4]) -> Self {
        Self { crop: map(self.crop), valid: map(self.valid), ..self }
    }
}

impl Command {
    pub fn enter(raw: &[u8]) -> Result<Self> {
        let f = fields(raw)?;
        ensure!(f.len() == 17, "unsupported ExHibit cmdEnterHandycam layout");
        Ok(Self::Enter(Params::from(&f)?))
    }
    pub fn control(raw: &[u8], extended: bool) -> Result<Self> {
        let f = fields(raw)?;
        let f = if extended {
            if f.first() == Some(&1) {
                ensure!(f.len() == 6, "unsupported ExHibit drawHandycam layout");
                return Ok(Self::Draw(f[1], [f[2], f[3], f[4], f[5]]));
            }
            ensure!(f.len() == 20, "unsupported ExHibit cmdCtrlHandycam layout");
            &f[1..]
        } else {
            ensure!(f.len() == 19, "unsupported ExHibit cmdCtrlHandycam layout");
            &f[..]
        };
        let ms = u32::try_from(f[17]).context("negative ExHibit handycam control time")?;
        ensure!((0..=3).contains(&f[18]), "unsupported ExHibit handycam control interpolation");
        Ok(Self::Control(Params::from(f)?, ms, f[18]))
    }
}

/// The work surface as a rectangle of one CG.
#[derive(Clone, Debug, PartialEq)]
struct Source {
    asset: String,
    cg: [u32; 2],
    rect: [f64; 4],
}

struct Segment {
    start: u64,
    from: [i32; 2],
    to: [i32; 2],
    duration: u32,
    mode: i32,
}

pub(super) struct Handycam {
    params: Params,
    view: [u32; 2],
    work: [i32; 2],
    init: [i32; 2],
    current: [i32; 2],
    source: Source,
    blend: Option<(Source, u64, u32)>,
    segment: Segment,
    reflect: bool,
    pending: Option<(Params, u32, i32)>,
    exiting: bool,
    returning: bool,
    done: bool,
    rng: u64,
    /// Final clip rectangle origin factors: valid origin and crop/view ratio.
    origin: [i32; 2],
    ratio: [i32; 2],
    entry: [i32; 4],
}

impl Handycam {
    /// enterHandycam (0x3a4d0). `clip` is the current background clip in CG
    /// pixels (UxAdvSystem this[362..365]); `cg` the current CG asset.
    pub fn enter(p: Params, asset: String, cg: [u32; 2], clip: [i32; 4], view: [u32; 2], now: u64) -> Result<Self> {
        let [vw, vh] = view.map(|v| v as i32);
        let [mut x, mut y, w, h] = p.crop;
        let [mut vx, mut vy, valid_w, valid_h] = p.valid;
        let [cw, ch] = cg.map(|v| v as i32);
        if p.flags & 8 != 0 {
            vy = ch - vy - valid_h;
            y = ch - y - h;
        }
        if p.flags & 16 != 0 {
            vx = cw - vx - valid_w;
            x = cw - x - w;
        }
        if p.flags & 32 != 0 && clip[2] > 0 && clip[3] > 0
            && vx <= clip[0] && vx + valid_w >= clip[0] + clip[2]
            && vy <= clip[1] && vy + valid_h >= clip[1] + clip[3]
        {
            x = clip[0];
            y = clip[1];
        }
        ensure!(vw > 0 && vh > 0, "invalid ExHibit view");
        let (work, init) = if w != vw || h != vh {
            ([valid_w * vw / w, valid_h * vh / h], [vw * (x - vx) / w, vh * (y - vy) / h])
        } else {
            ([valid_w, valid_h], [x - vx, y - vy])
        };
        let source = Source {
            asset,
            cg,
            rect: [f64::from(vx), f64::from(vy), f64::from(valid_w), f64::from(valid_h)],
        };
        let mut camera = Self {
            params: p,
            view,
            work,
            init,
            current: init,
            source,
            blend: None,
            segment: Segment { start: now, from: init, to: init, duration: 0, mode: p.mode },
            reflect: false,
            pending: None,
            exiting: false,
            returning: false,
            done: false,
            rng: 0x9e37_79b9_7f4a_7c15 ^ now,
            origin: [vx, vy],
            ratio: [w, vw],
            entry: [x, y, w, h],
        };
        camera.next_segment(now);
        Ok(camera)
    }

    /// The new background clip after enterHandycam, in CG pixels.
    pub fn entry_clip(&self) -> [i32; 4] {
        self.entry
    }

    fn random(&mut self, range: [i32; 2]) -> i32 {
        // xorshift64*; native draws (b - a + 1) values from rand(), and an
        // empty range (b < a) yields a (0x89f30).
        self.rng ^= self.rng >> 12;
        self.rng ^= self.rng << 25;
        self.rng ^= self.rng >> 27;
        let v = self.rng.wrapping_mul(0x2545_f491_4f6c_dd1d) >> 33;
        let span = (i64::from(range[1]) - i64::from(range[0]) + 1).max(1) as u64;
        range[0] + (v % span) as i32
    }

    /// TmAsyncHandycam::initWork(false).
    fn next_segment(&mut self, now: u64) {
        let p = self.params;
        let duration = self.random([p.time[0] as i32, p.time[1] as i32]).max(0) as u32;
        let mut main = self.random(p.main);
        let mut sub = self.random(p.sub);
        if self.random([0, 1]) != 0 {
            sub = -sub;
        }
        if p.flags & 4 != 0 {
            if self.reflect {
                main = -main;
            }
            self.reflect = !self.reflect;
        } else if self.random([0, 1]) != 0 {
            main = -main;
        }
        let (dx, dy) = if p.flags & 1 == 0 { (main, sub) } else { (sub, main) };
        let [vw, vh] = self.view.map(|v| v as i32);
        let clamp = |v: i32, size: i32, limit: i32| -> i32 {
            if v < 0 { 0 } else if v + size >= limit { limit - size } else { v }
        };
        let to = [clamp(self.current[0] + dx, vw, self.work[0]), clamp(self.current[1] + dy, vh, self.work[1])];
        self.segment = Segment { start: now, from: self.current, to, duration, mode: p.mode };
    }

    pub fn control(&mut self, p: Params, ms: u32, mode: i32) -> Result<()> {
        ensure!(p.valid == self.params.valid && p.crop[2..] == self.params.crop[2..],
            "unsupported ExHibit handycam control of the work surface");
        self.pending = Some((p, ms, mode));
        Ok(())
    }

    pub fn draw(&mut self, asset: String, cg: [u32; 2], rect: [i32; 4], now: u64) {
        let [w, h] = [if rect[2] <= 0 { cg[0] as i32 } else { rect[2] }, if rect[3] <= 0 { cg[1] as i32 } else { rect[3] }];
        let next = Source { asset, cg, rect: [f64::from(rect[0]), f64::from(rect[1]), f64::from(w), f64::from(h)] };
        if let Some((pending, _, _)) = self.blend.take() {
            self.source = pending;
        }
        self.blend = Some((next, now, 300));
    }

    pub fn leave(&mut self) {
        self.exiting = true;
    }

    pub fn finished(&self) -> bool {
        self.done
    }

    /// Final clip rectangle (leaveHandycam), in CG pixels of the entry CG.
    pub fn final_clip(&self) -> [i32; 4] {
        let [w, vw] = self.ratio;
        let [mut left, mut top] = self.current;
        if w != vw {
            left = left * w / vw;
            top = top * w / vw;
        }
        let [cw, ch] = self.source.cg.map(|v| v as i32);
        let mut rect = [self.origin[0] + left, self.origin[1] + top, self.params.crop[2], self.params.crop[3]];
        if rect[0] + rect[2] > cw {
            rect[0] += cw - (rect[0] + rect[2]);
        }
        if rect[1] + rect[3] > ch {
            rect[1] += ch - (rect[1] + rect[3]);
        }
        rect
    }

    fn uv(&self, source: &Source) -> [f32; 4] {
        let [ww, wh] = self.work.map(f64::from);
        let [vw, vh] = self.view.map(f64::from);
        let [sx, sy, sw, sh] = source.rect;
        let [cw, ch] = source.cg.map(f64::from);
        let x = sx + f64::from(self.current[0]) * sw / ww;
        let y = sy + f64::from(self.current[1]) * sh / wh;
        let w = vw * sw / ww;
        let h = vh * sh / wh;
        [(x / cw) as f32, (y / ch) as f32, ((x + w) / cw) as f32, ((y + h) / ch) as f32]
    }

    /// Advance to `now` and return the layer commands for this frame.
    pub fn tick(&mut self, now: u64, skip: bool) -> Result<Value> {
        if self.done {
            return Ok(json!({"layers": []}));
        }
        let s = &self.segment;
        let age = u32::try_from(now.saturating_sub(s.start)).unwrap_or(u32::MAX);
        if skip || age >= s.duration {
            self.current = s.to;
            if self.exiting {
                if self.params.flags & 2 != 0 && !self.returning && self.current != self.init {
                    self.returning = true;
                    self.segment = Segment { start: now, from: self.current, to: self.init, duration: self.params.time[0], mode: self.params.mode };
                } else {
                    self.done = true;
                }
            } else if let Some((p, ms, mode)) = self.pending.take() {
                let [vw, vh] = self.view.map(|v| v as i32);
                let [w, h] = [p.crop[2], p.crop[3]];
                let init = if w != vw || h != vh {
                    [vw * (p.crop[0] - p.valid[0]) / w, vh * (p.crop[1] - p.valid[1]) / h]
                } else {
                    [p.crop[0] - p.valid[0], p.crop[1] - p.valid[1]]
                };
                self.params = p;
                self.init = init;
                if self.current != init {
                    self.segment = Segment { start: now, from: self.current, to: init, duration: ms, mode };
                } else {
                    self.next_segment(now);
                }
            } else {
                self.next_segment(now);
            }
        } else {
            self.current = std::array::from_fn(|i| s.from[i] + offset(s.to[i] - s.from[i], age, s.duration, s.mode));
        }
        let [vw, vh] = self.view;
        let mut layers = vec![json!({"op":"put","layer":{"id":1,"order":[0,0],"rect":[0,0,vw,vh],
            "paint":{"kind":"image","asset":self.source.asset},"uv":self.uv(&self.source)}})];
        if let Some((next, start, ms)) = &self.blend {
            let level = if skip { 16 } else { (16 * now.saturating_sub(*start) / u64::from((*ms).max(1))).min(16) as u32 };
            if level >= 16 {
                let next = next.clone();
                layers[0]["layer"]["paint"]["asset"] = json!(next.asset);
                layers[0]["layer"]["uv"] = json!(self.uv(&next));
                layers.push(json!({"op":"remove","id":2}));
                self.source = next;
                self.blend = None;
            } else {
                layers.push(json!({"op":"put","layer":{"id":2,"order":[0,1],"rect":[0,0,vw,vh],
                    "paint":{"kind":"image","asset":next.asset},"uv":self.uv(next),"opacity":level * 16}}));
            }
        }
        Ok(json!({"layers": layers}))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn installed_entry_scales_the_valid_rectangle() -> Result<()> {
        let Command::Enter(p) = Command::enter(b"40,30,1520,1140,0,0,1600,1200,8,16,4,8,1200,1200,0,0,4")? else { panic!() };
        let mut c = Handycam::enter(p, "cg".into(), [1600, 1200], [0; 4], [800, 600], 0)?;
        assert_eq!((c.work, c.init), ([842, 631], [21, 15]));
        assert_eq!(c.entry_clip(), [40, 30, 1520, 1140]);
        // Reflection alternates the main sign; the target stays on the surface.
        let first = c.segment.to[0] - c.segment.from[0];
        c.tick(1200, false)?;
        let second = c.segment.to[0] - c.segment.from[0];
        assert!(first > 0 && second < 0, "{first} {second}");
        assert!(c.segment.to[0] >= 0 && c.segment.to[0] + 800 <= 842);
        c.leave();
        c.tick(2400, false)?;
        assert!(c.finished());
        let clip = c.final_clip();
        assert_eq!(clip[2..], [1520, 1140]);
        assert!(matches!(Command::control(b"1,852,0,0,0,0", true)?, Command::Draw(852, [0, 0, 0, 0])));
        assert!(matches!(Command::control(b"0,40,30,1520,1140,0,0,1600,1200,8,16,4,8,1000,1000,0,0,4,500,0", true)?, Command::Control(_, 500, 0)));
        Ok(())
    }
}
