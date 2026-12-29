//! `dDemo`, the opening of one title: thirteen scenes of moving pictures from
//! an ALK file, timed by the clock.

use std::f32::consts::PI;
use std::rc::Rc;

use super::demos::Alk;
use crate::cg::to_image;
use crate::engine::{Engine, R};
use crate::raster::{Image, Rect, mix};

const PICTURES: usize = 86;
const TRACK: i32 = 13;
const SCENES: [i32; 13] = [
    5400, 4752, 24_963, 4000, 20_000, 4000, 21_000, 4000, 6402, 4000, 10_370, 31_613, 10_338,
];

const WHITE: u32 = 0xff_ffff;
const BLACK: u32 = 0;
/// Colour of the frames behind the turning pictures.
const CREAM: u32 = 0xf4_ddb5;

#[derive(Default)]
pub(super) struct Stage {
    file: Option<Alk>,
    repeat: bool,
    cancel: bool,
}

type Picture = Rc<Image>;

fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}
/// Weight of a ramp that reaches full strength after `length`.
fn ramp(t: i32, length: i32) -> u32 {
    (t.max(0) * 255 / length.max(1)).min(255) as u32
}
/// Up in the first half of `length` and down in the second.
fn pulse(t: i32, length: i32) -> u32 {
    let t = t % length;
    ramp(if t >= length / 2 { length - t } else { t }, length / 2)
}

/// How a picture goes onto the canvas.
#[derive(Clone, Copy)]
struct Ink {
    alpha: u32,
    tint: u32,
    /// Ignore the picture's own alpha.
    solid: bool,
}

const SOLID: Ink = Ink {
    alpha: 255,
    tint: WHITE,
    solid: true,
};

fn ink(alpha: u32) -> Ink {
    Ink {
        alpha,
        tint: WHITE,
        solid: false,
    }
}

impl Ink {
    fn lay(self, t: &mut u32, s: u32) {
        let c = match self.tint {
            WHITE => s,
            BLACK => 0,
            tint => {
                let one = |shift: u32| ((s >> shift & 255) * (tint >> shift & 255) / 255) << shift;
                one(16) | one(8) | one(0)
            }
        };
        let a = if self.solid {
            255
        } else {
            (s >> 24) * self.alpha / 255
        };
        *t = 0xff00_0000 | mix(c, *t, a);
    }
}

/// A corner on the canvas and the texture pixel that belongs to it.
type Corner = ([f32; 2], [f32; 2]);

/// The scene being drawn, with the pictures it used last.
struct Canvas {
    out: Image,
    file: Alk,
    recent: Vec<(usize, Option<Picture>)>,
}

impl Canvas {
    fn full(&self) -> Rect {
        self.out.bounds()
    }
    fn fade(&mut self, color: u32, a: u32) {
        self.out
            .px
            .iter_mut()
            .for_each(|t| *t = 0xff00_0000 | mix(color, *t, a));
    }
    fn draw(&mut self, p: &Option<Picture>, part: Option<Rect>, to: Rect, ink: Ink) {
        if let Some(p) = p {
            let r = part.unwrap_or(p.bounds());
            self.out.stretch(
                p,
                [r.x as f32, r.y as f32, r.w as f32, r.h as f32],
                to,
                |t, s| ink.lay(t, s),
            );
        }
    }
    fn cover(&mut self, p: &Option<Picture>, ink: Ink) {
        self.draw(p, None, self.full(), ink);
    }
    fn triangle(&mut self, p: Option<&Image>, c: [Corner; 3], with_far_edge: bool, ink: Ink) {
        let [a, b, d] = c.map(|(at, _)| at);
        let cross = |p: [f32; 2], q: [f32; 2], x: f32, y: f32| {
            (q[0] - p[0]) * (y - p[1]) - (q[1] - p[1]) * (x - p[0])
        };
        let whole = cross(a, b, d[0], d[1]);
        if whole.abs() < 1e-3 || !whole.is_finite() {
            return;
        }
        let low = |i: usize| a[i].min(b[i]).min(d[i]).floor().max(0.) as i32;
        let high = |i: usize, end: i32| (a[i].max(b[i]).max(d[i]).ceil() as i32).min(end);
        let (left, right) = (low(0), high(0, self.out.w));
        for y in low(1)..high(1, self.out.h) {
            for x in left..right {
                let (px, py) = (x as f32 + 0.5, y as f32 + 0.5);
                let k = [
                    cross(b, d, px, py) / whole,
                    cross(d, a, px, py) / whole,
                    cross(a, b, px, py) / whole,
                ];
                // The two halves of a quad share the edge opposite `d`.
                if k[0] < 0. || k[1] < 0. || k[2] < 0. || !with_far_edge && k[2] == 0. {
                    continue;
                }
                let s = match p {
                    Some(p) => {
                        let at = |i: usize| k[0] * c[0].1[i] + k[1] * c[1].1[i] + k[2] * c[2].1[i];
                        let (u, v) = (
                            (at(0) as i32).clamp(0, p.w - 1),
                            (at(1) as i32).clamp(0, p.h - 1),
                        );
                        p.px[(v * p.w + u) as usize]
                    }
                    None => u32::MAX,
                };
                ink.lay(&mut self.out.px[(y * self.out.w + x) as usize], s);
            }
        }
    }
    fn quad(&mut self, p: Option<&Image>, c: [Corner; 4], ink: Ink) {
        if p.is_some_and(|p| p.px.is_empty()) {
            return;
        }
        self.triangle(p, [c[2], c[0], c[1]], true, ink);
        self.triangle(p, [c[0], c[2], c[3]], false, ink);
    }
    /// A flat card turned about its upright axis and seen in perspective.
    fn card(
        &mut self,
        p: Option<&Image>,
        shape: [[f32; 2]; 4],
        turn: f32,
        at: (f32, f32),
        ink: Ink,
    ) {
        let (w, h) = p.map_or((1., 1.), |p| (p.w as f32, p.h as f32));
        let half = [self.out.w as f32 / 2., self.out.h as f32 / 2.];
        let corners = [0, 1, 2, 3].map(|i: usize| {
            let [x, y] = shape[i];
            let far = (x * turn.sin() - at.1) * 0.500_062_5;
            let far = if far <= 0. { 1e-5 } else { far };
            // A field of view of sixty degrees at four to three.
            let place = [
                ((x * turn.cos() + at.0) * 1.2993 / far + 1.) * half[0],
                (y * 1.7321 / far + 1.) * half[1],
            ];
            (
                place,
                [
                    if matches!(i, 1 | 2) { w } else { 0. },
                    if i > 1 { h } else { 0. },
                ],
            )
        });
        self.quad(p, corners, ink);
    }
    /// A background whose sampled frame turns and shrinks with time, laid over
    /// itself upside down.
    fn drift(&mut self, p: &Option<Picture>, t: f32, degrees: f32, scale: f32, shift: (i32, i32)) {
        let Some(p) = p else { return };
        let (w, h) = (self.out.w, self.out.h);
        let (hw, hh) = (w as f32 / 2., h as f32 / 2.);
        let (sin, cos) = (degrees * PI / 180.).sin_cos();
        let mut ends = [(-hw, -hh), (hw, -hh), (hw, hh), (-hw, hh)].map(|(x, y)| {
            [
                ((cos * x - sin * y) * scale + hw) as i32 + shift.0,
                ((sin * x + cos * y) * scale + hh) as i32 + shift.1,
            ]
        });
        for axis in 0..2 {
            let last = [w, h][axis] - 1;
            // Push the frame back inside corner by corner, then cut the rest.
            for i in 0..4 {
                let off = ends[i][axis] - ends[i][axis].clamp(0, last);
                if off != 0 {
                    ends.iter_mut().for_each(|e| e[axis] -= off);
                }
            }
            ends.iter_mut()
                .for_each(|e| e[axis] = e[axis].clamp(0, last));
        }
        let (w, h) = (w as f32, h as f32);
        let starts = [[0., 0.], [w - 1., 0.], [w - 1., h - 1.], [0., h - 1.]];
        let places = [[0., 0.], [w, 0.], [w, h], [0., h]];
        let from = |i: usize| [0, 1].map(|a: usize| lerp(starts[i][a], ends[i][a] as f32, t));
        self.quad(
            Some(p),
            [0, 1, 2, 3].map(|i: usize| (places[i], from(i))),
            SOLID,
        );
        self.quad(
            Some(p),
            [0, 1, 2, 3].map(|i: usize| (places[i], from((i + 2) % 4))),
            ink(128),
        );
    }

    // Scenes.

    fn title(&mut self, bg: &Option<Picture>, sprite: &Option<Picture>, t: i32) {
        const SLIDE: i32 = 4700;
        let Some(s) = sprite else { return };
        self.drift(bg, t as f32 / SCENES[0] as f32, 40., 0.55, (-20, 100));
        let (w, h) = (self.out.w, self.out.h);
        let y = (h - s.h) / 2;
        if t < SLIDE {
            for from in [640, 480, 320] {
                let now = from - (from - s.w) * t / SLIDE;
                self.draw(sprite, None, Rect::new(w - 2 * now, y, now, s.h), ink(0x80));
            }
        } else {
            self.draw(sprite, None, Rect::new(w - 2 * s.w, y, s.w, s.h), ink(0xd0));
        }
        let grown = |full: i32| {
            if t < SLIDE {
                (full - 1) * t / SLIDE + 1
            } else {
                full
            }
        };
        self.out
            .fill(Rect::new(0, (s.h + h) / 2 - 4, grown(640), 2), 0xffc0_c0c0);
        self.out
            .fill(Rect::new(w - s.w, 0, 2, grown(480)), 0xffc0_c0c0);
    }
    fn logo(&mut self, bg: &Option<Picture>, sprite: &Option<Picture>, t: i32) {
        let Some(s) = sprite else { return };
        self.drift(bg, t as f32 / SCENES[1] as f32, -45., 0.1, (0, 200));
        let to = Rect::new((self.out.w - s.w) / 2, (self.out.h - s.h) / 2, s.w, s.h);
        self.draw(sprite, None, to, ink(ramp(t, 3000)));
        if t > 4000 {
            self.fade(BLACK, ramp(t - 4000, SCENES[1] - 4000));
        }
    }
    /// Two pictures that swing in, rest and swing out, behind a passing figure.
    fn parade(
        &mut self,
        bg: &Option<Picture>,
        cards: [&Option<Picture>; 2],
        figure: [&Option<Picture>; 2],
        t: i32,
        length: i32,
    ) {
        self.cover(bg, SOLID);
        let step = (length - 1000) / 8;
        if let Some(Some(card)) = cards.get((t / (step * 4)) as usize) {
            let phase = t % (step * 4);
            let k = (phase % step) as f32 / step as f32;
            let swing = (k * PI).sin() * 1.5;
            let (turn, x, z) = match phase / step {
                0 => (lerp(-90., 0., k), -swing, lerp(-9., -3.75, k)),
                3 => (lerp(0., 90., k), swing, lerp(-3.75, -9., k)),
                _ => (0., 0., -3.75),
            };
            let shape = |w: f32, h: f32| [[-w, -h], [w, -h], [w, h], [-w, h]];
            let turn = turn * PI / 180.;
            self.card(
                None,
                shape(1.00885, 0.74655),
                turn,
                (x, z),
                Ink {
                    tint: CREAM,
                    ..SOLID
                },
            );
            self.card(Some(card), shape(1., 0.73446), turn, (x, z), SOLID);
        }
        let [front, shadow] = figure;
        let width = front.as_ref().map_or(0, |p| p.w);
        let x = if width == 0 {
            0
        } else {
            (width + self.out.w) * t / length - width
        };
        for (p, tint) in [(shadow, BLACK), (front, WHITE)] {
            if let Some(s) = p {
                self.draw(p, None, Rect::new(x, 0, s.w, s.h), Ink { tint, ..ink(255) });
            }
        }
    }
    fn portrait(&mut self, picture: &Option<Picture>, veil: &Option<Picture>, t: i32) {
        let a = match t {
            ..250 => 0,
            250..1000 => ramp(t - 250, 750),
            1000..3000 => 255,
            _ => ramp(4000 - t, 1000),
        };
        self.cover(picture, ink(a));
        if let Some(p) = veil {
            let (w, h) = (self.out.w as f32, self.out.h as f32);
            let (pw, ph) = (p.w as f32, p.h as f32);
            let k = t as f32 / 12_000.;
            let corners = [
                ([0., 0.], [k * pw, 0.]),
                ([w, 0.], [pw, k * ph]),
                ([w, h], [(1. - k) * pw, ph]),
                ([0., h], [0., (1. - k) * ph]),
            ];
            self.quad(Some(p), corners, ink(128));
        }
    }
    /// A tall background rolls by while captions pass and pictures light up.
    fn roll(&mut self, bg: &Option<Picture>, item: &Option<Picture>, t: i32) {
        let unit = SCENES[11] / 8;
        let (w, h) = (self.out.w, self.out.h);
        if let Some(p) = bg {
            let way = p.h - h;
            let y = (way - (i64::from(way) * i64::from(t) / i64::from(SCENES[11])) as i32).max(0);
            self.draw(bg, Some(Rect::new(0, y, w.min(p.w), h)), self.full(), SOLID);
        }
        match t / unit {
            0 => {}
            n @ (1 | 3 | 5) => {
                if let Some(p) = item {
                    let y = (i64::from(p.h + h) * i64::from(t - unit * n) / i64::from(unit)) as i32
                        - p.h;
                    self.draw(item, None, Rect::new((w - p.w) / 2, y, p.w, p.h), ink(0x80));
                }
            }
            2 | 4 | 6 => self.cover(item, ink(pulse(t, unit))),
            _ => self.fade(WHITE, ramp(t - unit * 7, SCENES[11] - unit * 7)),
        }
    }
}

impl Engine {
    /// Decode a picture of the demo, keeping the last few.
    fn stage_picture(&self, c: &mut Canvas, no: usize) -> Option<Picture> {
        if let Some((_, p)) = c.recent.iter().find(|(n, _)| *n == no) {
            return p.clone();
        }
        let mask = !(18..=60).contains(&no);
        let p = c
            .file
            .frame(no)
            .and_then(|d| self.codecs.picture(&d).ok())
            .map(|p| {
                let mask = mask && p.kind == crate::io::PictureKind::Pms8;
                Rc::new(to_image(&p, mask))
            });
        if p.is_none() {
            self.warn(format!("demo picture {no} cannot be decoded"));
        }
        if c.recent.len() >= 10 {
            c.recent.remove(0);
        }
        c.recent.push((no, p.clone()));
        p
    }

    fn draw_scene(&self, c: &mut Canvas, scene: usize, t: i32) {
        c.out.px.fill(0xff00_0000);
        let get = |c: &mut Canvas, no: usize| self.stage_picture(c, no);
        match scene {
            0 => {
                let (bg, sprite) = (get(c, 79), get(c, 77));
                c.title(&bg, &sprite, t);
            }
            1 => {
                let (bg, sprite) = (get(c, 78), get(c, 76));
                c.logo(&bg, &sprite, t);
            }
            2 | 4 | 6 => {
                let n = scene / 2 - 1;
                let p = [9, 3 + n * 2, 4 + n * 2, n, n + 73].map(|no| get(c, no));
                c.parade(&p[0], [&p[1], &p[2]], [&p[3], &p[4]], t, SCENES[scene]);
            }
            3 | 5 | 7 | 9 => {
                let (picture, veil) = (get(c, 11 + (scene - 3) / 2), get(c, 9));
                c.portrait(&picture, &veil, t);
            }
            8 => {
                let step = SCENES[8] / 7;
                let n = (t / step) as usize;
                if n > 0 {
                    let under = get(c, 80 + (n - 1).min(5));
                    c.cover(&under, SOLID);
                }
                if n < 6 {
                    let over = get(c, 80 + n);
                    c.cover(&over, ink(ramp(t % step, step)));
                }
            }
            10 => match t {
                ..6454 => {
                    let frame = (t / 461) as usize;
                    let p = get(
                        c,
                        match t % 461 {
                            ..153 => 18 + frame,
                            153..307 => 32 + frame * 2,
                            _ => 33 + frame * 2,
                        },
                    );
                    c.cover(&p, SOLID);
                }
                _ => {
                    let p = get(c, 10);
                    let (w, h) = (c.out.w as f32, c.out.h as f32);
                    if t < 9610 {
                        let k = (1. - (t - 6454) as f32 / 3156.).powi(4);
                        let (pw, ph) = (lerp(w, 16., k), lerp(h, h / 4., k));
                        let part = Rect::new(
                            ((w - pw) / 2.) as i32,
                            (h - ph) as i32,
                            pw as i32,
                            ph as i32,
                        );
                        c.draw(&p, Some(part), c.full(), ink(255));
                    } else {
                        c.cover(&p, ink(255 - ramp(t - 9610, SCENES[10] - 9610)));
                    }
                }
            },
            11 => {
                let bg = get(c, 60);
                let item = match t / (SCENES[11] / 8) {
                    n @ (1 | 3 | 5) => get(c, 63 - n as usize / 2),
                    n @ (2 | 4 | 6) => get(c, 68 + n as usize / 2),
                    _ => None,
                };
                c.roll(&bg, &item, t);
            }
            _ => {
                match t {
                    ..3826 => {
                        let p = get(c, 64);
                        c.cover(&p, SOLID);
                    }
                    3826..7803 => {
                        let p = get(c, 65);
                        c.cover(&p, ink(255));
                    }
                    _ => c.fade(WHITE, 255),
                }
                match t {
                    ..2076 => c.fade(WHITE, 255 - ramp(t, 2076)),
                    2226..3826 => {
                        let p = get(c, 65);
                        c.cover(&p, ink(ramp(t - 2226, 1600)));
                    }
                    3976..7803 => c.fade(WHITE, ramp(t - 3976, 3827)),
                    7803..9397 => {
                        let (card, over) = (get(c, 67), get(c, 66));
                        let shape = [
                            [0., -0.515_24],
                            [0.288_06, 0.227_2],
                            [0., 0.515_24],
                            [-0.288_06, -0.227_2],
                        ];
                        let turn = (t - 7803) as f32 * 4. * PI / 1594.;
                        if let Some(p) = &card {
                            c.card(Some(p), shape, turn, (0.01, -2.4), SOLID);
                        }
                        c.cover(&over, ink(ramp(t - 7803, 1594)));
                    }
                    9397.. => {
                        let p = get(c, 66);
                        c.cover(&p, SOLID);
                    }
                    _ => {}
                }
            }
        }
    }

    pub(super) async fn call_stage(&mut self, name: &str) -> R<bool> {
        match name {
            "Init" => {
                self.dll.stage.file = self.open_alk(0).filter(|f| f.slot_count() >= PICTURES);
                let ready = self.dll.stage.file.is_some();
                self.demo_init(ready.into())?;
            }
            "SetKeyCancelFlag" => self.dll.stage.cancel = self.value()? != 0,
            "SetLoopFlag" => self.dll.stage.repeat = self.value()? != 0,
            "Run" => self.run_stage().await?,
            _ => return Ok(false),
        }
        Ok(true)
    }
    async fn run_stage(&mut self) -> R {
        let Some(file) = self.dll.stage.file.clone() else {
            return Ok(());
        };
        let view = self.gfx.view;
        let mut c = Canvas {
            out: Image::new(view.w, view.h, 0),
            file,
            recent: Vec::new(),
        };
        'show: loop {
            self.play_track(TRACK, 1, 100, 0);
            for (scene, &length) in SCENES.iter().enumerate() {
                let start = self.now();
                loop {
                    let t = (self.now() - start) as i32;
                    if self.dll.stage.cancel && self.held_keys() != 0 {
                        break 'show;
                    }
                    if t >= length {
                        break;
                    }
                    self.draw_scene(&mut c, scene, t);
                    let shown = std::mem::take(&mut c.out);
                    let old = self.overlay.replace(shown);
                    self.gfx.dirty = true;
                    self.frame().await?;
                    c.out = old
                        .filter(|i| i.w == view.w && i.h == view.h)
                        .unwrap_or_else(|| Image::new(view.w, view.h, 0));
                }
            }
            self.stop_track(0);
            if !self.dll.stage.repeat {
                break;
            }
        }
        self.stop_track(0);
        self.overlay = None;
        self.gfx.dirty = true;
        Ok(())
    }
}
