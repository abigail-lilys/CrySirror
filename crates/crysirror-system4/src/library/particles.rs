//! Sprites that a library keeps moving: `DrawRain`, `DrawSnow`, `DrawRipple`,
//! and the numbers of `DrawNumeral`. A moving sprite is drawn anew whenever the
//! screen is, at most every 16 ms.
use super::{Answer, Canvas, Desk, canvas::Mode, int, nothing, truth};
use crate::assets::Class;
use std::{collections::BTreeMap, sync::Arc};

/// A source of chance, not the original's.
struct Dice(u32);
impl Dice {
    fn next(&mut self) -> u32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 17;
        self.0 ^= self.0 << 5;
        self.0
    }
    /// From 0 up to, not including, `n`.
    fn below(&mut self, n: i32) -> i32 {
        (self.next() % n.max(1) as u32) as i32
    }
    fn share(&mut self) -> f32 {
        self.next() as f32 / u32::MAX as f32
    }
}

struct Rain {
    lines: i32,
    length: i32,
    angle: f32,
    started: bool,
}
struct Flake {
    from: [i32; 2],
    to: [i32; 2],
    time: u32,
    scale: f32,
}
struct Snow {
    size: [u32; 2],
    alpha: bool,
    surface: i32,
    time: i32,
    swing: i32,
    count: i32,
    flakes: Vec<Flake>,
}
struct Ripple {
    size: [f32; 2],
    time: i32,
    clip: i32,
    count: i32,
    /// Where each ring is and when it began.
    rings: Vec<([i32; 2], u32)>,
}
enum Moving {
    Rain(Rain),
    Snow(Snow),
    Ripple(Ripple),
}
struct Number {
    digits: i32,
    width: i32,
    zeros: bool,
    value: i32,
    brightness: i32,
}

pub(super) struct Particles {
    dice: Dice,
    moving: BTreeMap<i32, Moving>,
    last: u64,
    digits: BTreeMap<i32, Arc<Vec<Canvas>>>,
    numbers: BTreeMap<i32, Number>,
}
impl Default for Particles {
    fn default() -> Self {
        Self {
            dice: Dice(0x2545_f491),
            moving: BTreeMap::new(),
            last: 0,
            digits: BTreeMap::new(),
            numbers: BTreeMap::new(),
        }
    }
}

impl Particles {
    pub(super) fn call(&mut self, library: &[u8], name: &str, desk: &mut Desk<'_>) -> Answer {
        match library {
            b"DrawNumeral" => return self.numeral(name, desk),
            b"DrawRain" | b"DrawRipple" if name == "Init" => {
                let number = desk.int(0)?;
                if !desk.has_sprite(number) {
                    return int(0);
                }
                let new = if library == b"DrawRain" {
                    Moving::Rain(Rain {
                        lines: 1000,
                        length: 300,
                        angle: 5.0,
                        started: false,
                    })
                } else {
                    Moving::Ripple(Ripple {
                        size: [6.0, 3.0],
                        time: 100,
                        clip: 0,
                        count: 384,
                        rings: Vec::new(),
                    })
                };
                self.moving.insert(number, new);
                return int(1);
            }
            b"DrawSnow" if name == "Init" => {
                let [number, w, h] = desk.ints(0)?;
                let size = [w.try_into()?, h.try_into()?];
                desk.set_picture(number, Canvas::new(size, [0; 4])?)?;
                let snow = Snow {
                    size,
                    alpha: false,
                    surface: 0,
                    time: 3000,
                    swing: 160,
                    count: 1024,
                    flakes: Vec::new(),
                };
                self.moving.insert(number, Moving::Snow(snow));
                return nothing();
            }
            _ => {}
        }
        let number = desk.int(0)?;
        if name == "Release" {
            self.moving.remove(&number);
            return nothing();
        }
        let now = desk.host.now_ms() as u32;
        let size = desk
            .bridge
            .sact
            .as_ref()
            .and_then(|s| s.sprites.as_ref())
            .and_then(|s| s.get(number))
            .map(|s| s.size);
        let moving = self.moving.get_mut(&number);
        match (library, moving) {
            (b"DrawRain", Some(Moving::Rain(rain))) => match name {
                "SetNumofLine" => rain.lines = desk.int(1)?,
                "SetLength" => rain.length = desk.int(1)?,
                // The open source player keeps the speed and does not use it.
                "SetSpeed" => {}
                "SetAngle" => rain.angle = desk.float(1)?,
                "Start" => rain.started = true,
                _ => return Ok(None),
            },
            (b"DrawSnow", Some(Moving::Snow(snow))) => match name {
                "SetType" => {
                    snow.alpha = desk.int(1)? == 1;
                    let method = i32::from(!snow.alpha);
                    let sprites = desk.bridge.sact.as_mut().and_then(|s| s.sprites.as_mut());
                    if let Some(sprites) = sprites {
                        sprites.update(desk.owner, number, desk.host, |s| {
                            s.draw_method = method;
                            Ok(())
                        })?;
                    }
                }
                "SetSurface" => snow.surface = desk.int(1)?,
                "SetNumof" => snow.count = desk.int(1)?,
                "SetMaxAmp" => snow.swing = desk.int(1)?,
                "SetMaxTime" => snow.time = desk.int(1)?,
                "Start" => {
                    if snow.flakes.is_empty() {
                        let [w, h] = snow.size.map(|n| n as i32);
                        let dice = &mut self.dice;
                        snow.flakes = (0..snow.count.clamp(0, 16384))
                            .map(|_| {
                                let x = dice.below(w);
                                Flake {
                                    from: [x, dice.below(h) - h],
                                    to: [
                                        x + dice.below(snow.swing) - snow.swing / 2,
                                        h + dice.below(h),
                                    ],
                                    time: ((0.8 + 0.4 * dice.share()) * snow.time as f32).max(1.0)
                                        as u32,
                                    scale: 0.25 + 0.75 * dice.share(),
                                }
                            })
                            .collect();
                    }
                }
                _ => return Ok(None),
            },
            (b"DrawRipple", Some(Moving::Ripple(ripple))) => match name {
                "SetNumof" => ripple.count = desk.int(1)?,
                "SetSize" => ripple.size = [desk.float(1)?, desk.float(2)?],
                "SetTime" => ripple.time = desk.int(1)?.max(1),
                "SetClipAMap" => ripple.clip = desk.int(1)?,
                "SetSpeed" => {}
                "Start" => {
                    if let Some([w, h]) = size.filter(|_| ripple.rings.is_empty()) {
                        let dice = &mut self.dice;
                        ripple.rings = (0..ripple.count.clamp(0, 16384))
                            .map(|_| {
                                let at = [dice.below(w as i32), dice.below(h as i32)];
                                (at, now.wrapping_sub(dice.below(ripple.time) as u32))
                            })
                            .collect();
                    }
                }
                _ => return Ok(None),
            },
            // The sprite was never made ready, or for another library.
            _ => {}
        }
        nothing()
    }

    /// Draws the next picture of everything that moves.
    pub(super) fn animate(&mut self, desk: &mut Desk<'_>) -> anyhow::Result<()> {
        let now = desk.host.now_ms();
        if self.moving.is_empty() || now.saturating_sub(self.last) < 16 {
            return Ok(());
        }
        self.last = now;
        let clock = now as u32;
        let numbers = self.moving.keys().copied().collect::<Vec<_>>();
        for number in numbers {
            if !desk.has_sprite(number) {
                self.moving.remove(&number);
                continue;
            }
            let dice = &mut self.dice;
            let canvas = match self.moving.get_mut(&number) {
                Some(Moving::Rain(rain)) if rain.started => {
                    let Some(mut canvas) = desk.sprite(number)? else {
                        continue;
                    };
                    canvas.pixels.chunks_exact_mut(4).for_each(|p| p[3] = 0);
                    let (sin, cos) = rain.angle.to_radians().sin_cos();
                    for _ in 0..(rain.lines / 10).clamp(0, 10_000) {
                        let from = [dice.below(canvas.width()), dice.below(canvas.height())];
                        let length = dice.below(rain.length.min(8192)) as f32;
                        let to = [
                            from[0] + (length * sin) as i32,
                            from[1] - (length * cos) as i32,
                        ];
                        let alpha = 128 + dice.below(128) as u8;
                        canvas.line(from, to, |p| p[3] = alpha);
                    }
                    canvas
                }
                Some(Moving::Snow(snow)) if !snow.flakes.is_empty() => {
                    let Some(flake) = desk.sprite(snow.surface)? else {
                        continue;
                    };
                    let clear = if snow.alpha { [0; 4] } else { [0, 0, 0, 255] };
                    let mut canvas = Canvas::new(snow.size, clear)?;
                    for f in &snow.flakes {
                        let at = (clock.wrapping_add(30_000) % f.time) as f32 / f.time as f32;
                        let place =
                            [0, 1].map(|i| f.from[i] + ((f.to[i] - f.from[i]) as f32 * at) as i32);
                        if place[0] < 0
                            || place[1] < 0
                            || place[0] >= canvas.width()
                            || place[1] >= canvas.height()
                        {
                            continue;
                        }
                        let size =
                            [flake.width(), flake.height()].map(|n| (n as f32 * f.scale) as i32);
                        let to = [
                            place[0] - size[0] / 2,
                            place[1] - size[1] / 2,
                            size[0],
                            size[1],
                        ];
                        if snow.alpha {
                            canvas.stretch(to, &flake, flake.bounds(), Mode::Lay);
                        } else {
                            canvas.stretch(to, &flake, flake.bounds(), Mode::Screen);
                        }
                    }
                    canvas
                }
                Some(Moving::Ripple(ripple)) if !ripple.rings.is_empty() => {
                    let (Some(mut canvas), clip) =
                        (desk.sprite(number)?, desk.sprite(ripple.clip)?)
                    else {
                        continue;
                    };
                    canvas.pixels.fill(0);
                    let (w, h) = (canvas.width(), canvas.height());
                    for (at, begin) in &mut ripple.rings {
                        let age = clock.wrapping_sub(*begin) as f32 / ripple.time as f32;
                        if age >= 1.0 {
                            *at = [dice.below(w), dice.below(h)];
                            *begin = begin.wrapping_add(ripple.time as u32 * age as u32);
                        } else {
                            ring(&mut canvas, *at, ripple.size.map(|n| (n * age) as i32));
                        }
                    }
                    if let Some(clip) = clip {
                        canvas.copy([0, 0], &clip, clip.bounds(), Mode::AlphaMask);
                    }
                    canvas
                }
                _ => continue,
            };
            desk.set_sprite(number, canvas)?;
        }
        Ok(())
    }

    fn numeral(&mut self, name: &str, desk: &mut Desk<'_>) -> Answer {
        let number = desk.int(0)?;
        match name {
            "LoadCG" => {
                if self.digits.contains_key(&number) {
                    return truth(true);
                }
                let mut digits = Vec::new();
                for n in 0..10 {
                    let file = desk.numbered(Class::Cg, number.saturating_add(n))?;
                    let Some(picture) = (match file {
                        Some(file) => desk.decode(&file)?,
                        None => None,
                    }) else {
                        return truth(false);
                    };
                    digits.push(picture);
                }
                self.digits.insert(number, Arc::new(digits));
                return truth(true);
            }
            "UnloadCG" => {
                let used = self.numbers.values().any(|n| n.digits == number);
                return truth(!used && self.digits.remove(&number).is_some());
            }
            "Register" => {
                let [_, digits, width] = desk.ints(0)?;
                if !(0..=9).contains(&width) || !self.digits.contains_key(&digits) {
                    return truth(false);
                }
                let zeros = desk.flag(3)?;
                self.numbers.insert(
                    number,
                    Number {
                        digits,
                        width,
                        zeros,
                        value: 0,
                        brightness: 255,
                    },
                );
            }
            "Unregister" => return truth(self.numbers.remove(&number).is_some()),
            "GetValue" => return int(self.numbers.get(&number).map_or(0, |n| n.value)),
            "GetSingleWidth" => {
                let digits = self
                    .numbers
                    .get(&number)
                    .and_then(|n| self.digits.get(&n.digits));
                return int(digits.map_or(0, |d| d[0].width()));
            }
            "SetValue" | "SetBrightness" => {
                let value = desk.int(1)?;
                let Some(n) = self.numbers.get_mut(&number) else {
                    return truth(false);
                };
                let field = if name == "SetValue" {
                    &mut n.value
                } else {
                    &mut n.brightness
                };
                if std::mem::replace(field, value) == value {
                    return truth(true);
                }
            }
            _ => return Ok(None),
        }
        let n = &self.numbers[&number];
        let canvas = draw_number(n, &self.digits[&n.digits])?;
        desk.set_picture(number, canvas)?;
        truth(true)
    }
}
fn draw_number(n: &Number, digits: &[Canvas]) -> anyhow::Result<Canvas> {
    let width = n.width as usize;
    let text = if n.zeros {
        format!("{:0width$}", n.value)
    } else {
        format!("{:width$}", n.value)
    };
    let step = digits[0].width();
    let height = digits.iter().map(Canvas::height).max().unwrap_or(1);
    let widest = digits.iter().map(Canvas::width).max().unwrap_or(1);
    let size = [step * (text.len() as i32 - 1) + widest, height].map(|n| n as u32);
    let mut canvas = Canvas::new(size, [0; 4])?;
    for (i, digit) in text.bytes().enumerate().filter(|(_, c)| c.is_ascii_digit()) {
        let digit = &digits[usize::from(digit - b'0')];
        let mut bright = digit.clone();
        bright.copy([0, 0], digit, digit.bounds(), Mode::Bright(n.brightness));
        canvas.copy([i as i32 * step, 0], &bright, bright.bounds(), Mode::Lay);
    }
    Ok(canvas)
}
/// Draws the outline of an ellipse in white.
fn ring(canvas: &mut Canvas, [cx, cy]: [i32; 2], [rx, ry]: [i32; 2]) {
    if rx <= 0 || ry <= 0 {
        return;
    }
    let mut dot = |x: i32, y: i32| {
        for (x, y) in [
            (cx + x, cy + y),
            (cx - x, cy + y),
            (cx + x, cy - y),
            (cx - x, cy - y),
        ] {
            canvas.with(x, y, |p| p.fill(255));
        }
    };
    let across = |v: i32, r: i32, other: i32| {
        let share = v as f32 / r as f32;
        ((1.0 - share * share).max(0.0).sqrt() * other as f32).round() as i32
    };
    for x in 0..=rx {
        dot(x, across(x, rx, ry));
    }
    for y in 0..=ry {
        dot(across(y, ry, rx), y);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_are_drawn_from_ten_pictures() {
        let digits = (0..10)
            .map(|n| Canvas::new([2, 3], [n * 10, 0, 0, 255]).unwrap())
            .collect::<Vec<_>>();
        let mut n = Number {
            digits: 1,
            width: 4,
            zeros: false,
            value: 57,
            brightness: 255,
        };
        let c = draw_number(&n, &digits).unwrap();
        assert_eq!(c.size, [8, 3]);
        assert_eq!(c.pixel(0, 0), Some([0; 4]));
        assert_eq!(c.pixel(4, 0), Some([50, 0, 0, 255]));
        assert_eq!(c.pixel(7, 2), Some([70, 0, 0, 255]));
        n.zeros = true;
        assert_eq!(
            draw_number(&n, &digits).unwrap().pixel(0, 0),
            Some([0, 0, 0, 255])
        );
        n.value = 123_456;
        assert_eq!(draw_number(&n, &digits).unwrap().size, [12, 3]);
    }
    #[test]
    fn a_ring_is_closed_and_hollow() {
        let mut c = Canvas::new([21, 21], [0; 4]).unwrap();
        ring(&mut c, [10, 10], [8, 5]);
        for at in [(2, 10), (18, 10), (10, 5), (10, 15)] {
            assert_eq!(c.pixel(at.0, at.1), Some([255; 4]));
        }
        assert_eq!(c.pixel(10, 10), Some([0; 4]));
        ring(&mut c, [0, 0], [i32::MAX.min(0), 3]);
    }
}
