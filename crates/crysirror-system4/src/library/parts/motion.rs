//! Changes over time: a script describes them all, begins, and moves the time on.
use super::super::{Answer, Desk, Outcome, int, nothing, truth};
use super::{
    Parts,
    faces::{Body, Cg, Face, Number, numbered_name},
    input::Cue,
    shelf::{Shown, find},
};
use crate::assets::Class;
use anyhow::Result;
use std::sync::Arc;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum What {
    Place,
    Alpha,
    Picture,
    Gauge,
    UprightGauge,
    Number,
    ScaleX,
    ScaleY,
    TurnX,
    TurnY,
    TurnZ,
    Shake,
    Add,
    Multiply,
}
pub(super) const WHAT: [What; 14] = [
    What::Place,
    What::Alpha,
    What::Picture,
    What::Gauge,
    What::UprightGauge,
    What::Number,
    What::ScaleX,
    What::ScaleY,
    What::TurnX,
    What::TurnY,
    What::TurnZ,
    What::Shake,
    What::Add,
    What::Multiply,
];
#[derive(Clone, Debug)]
pub(super) struct Motion {
    pub(super) what: What,
    pub(super) from: [f64; 3],
    pub(super) to: [f64; 3],
    pub(super) begin: i32,
    pub(super) end: i32,
    /// For a change of pictures: the name and the pictures.
    pub(super) name: Vec<u8>,
    pub(super) pictures: Vec<Arc<Shown>>,
}
impl Motion {
    /// How far it is, from 0 before it to 1 behind it.
    fn progress(&self, now: i32) -> f64 {
        if now >= self.end {
            return 1.0;
        }
        (f64::from(now) - f64::from(self.begin)).max(0.0)
            / (f64::from(self.end) - f64::from(self.begin))
    }
    fn value(&self, now: i32) -> [f64; 3] {
        let progress = self.progress(now);
        if progress >= 1.0 {
            self.to
        } else {
            [0, 1, 2].map(|i| self.from[i] + (self.to[i] - self.from[i]) * progress)
        }
    }
    /// A place near the last one, less far away the later it is.
    fn shaken(&self, now: i32, random: &mut u32) -> [i32; 2] {
        let left = 1.0 - self.progress(now);
        [0, 1].map(|i| {
            let range = ((self.from[i] * left) as i32).max(0);
            *random = random.wrapping_mul(1_103_515_245).wrapping_add(12_345);
            let off = if range > 0 {
                (*random >> 8) as i32 % range - range / 2
            } else {
                0
            };
            (self.to[i] as i32).saturating_add(off)
        })
    }
}
#[derive(Clone, Debug)]
struct Noise {
    at: i32,
    cue: Cue,
    played: bool,
}
#[derive(Debug)]
pub(super) struct Motions {
    whole: Vec<Motion>,
    noises: Vec<Noise>,
    running: bool,
    paused: bool,
    now: i32,
    end: i32,
    /// How much faster time goes while messages are skipped.
    skip_rate: i32,
    random: u32,
}
impl Default for Motions {
    fn default() -> Self {
        Self {
            whole: vec![],
            noises: vec![],
            running: false,
            paused: false,
            now: 0,
            end: 0,
            skip_rate: 1,
            random: 1,
        }
    }
}
fn insert(list: &mut Vec<Motion>, motion: Motion) {
    let at = list.partition_point(|m| m.begin <= motion.begin);
    list.insert(at, motion);
}

impl Parts {
    pub(super) fn motions(&mut self, name: &str, desk: &mut Desk<'_>) -> Answer {
        match name {
            // Nothing moves while a script waits for the pointer.
            "BeginMotion" => {
                if !self.input.began {
                    (self.motion.now, self.motion.running, self.motion.paused) = (0, true, false);
                    self.first_values(desk)?;
                }
                nothing()
            }
            "EndMotion" => {
                if !self.input.began {
                    self.end_motion();
                }
                nothing()
            }
            "IsMotion" => truth(self.motion.running),
            "GetMotionEndTime" => int(self.motion.end),
            "SetMotionTime" => {
                self.motion_time(desk, desk.int(0)?)?;
                nothing()
            }
            "SeekEndMotion" => {
                self.motion_time(desk, self.motion.end.saturating_sub(1))?;
                nothing()
            }
            "UpdateMotionTime" => {
                if !self.motion.paused {
                    let rate = if desk.flag(1)? {
                        self.motion.skip_rate
                    } else {
                        1
                    };
                    let time = self
                        .motion
                        .now
                        .saturating_add(desk.int(0)?.saturating_mul(rate));
                    self.motion_time(desk, time)?;
                }
                nothing()
            }
            "SetSpeedupRateByMessageSkip" | "SetComponentSpeedupRateByMessageSkip" => {
                self.motion.skip_rate = desk.int(1)?.max(1);
                nothing()
            }
            "GetPartsSpeedupRateByMessageSkip" | "GetComponentSpeedupRateByMessageSkip" => {
                int(self.motion.skip_rate)
            }
            "AddMotionSound" => {
                let cue = if desk.is_text(0) {
                    {
                        let name = desk.text(0)?;
                        self.cue_called(desk, &name)?
                    }
                } else {
                    Some(Cue::Sound(desk.int(0)?))
                };
                let at = desk.int(1)?;
                self.motion.end = self.motion.end.max(at);
                if let Some(cue) = cue {
                    self.motion.noises.push(Noise {
                        at,
                        cue,
                        played: false,
                    });
                }
                nothing()
            }
            "AddWholeMotionVibrationSize" => {
                let [w, h, begin, end] = desk.ints(0)?;
                let motion = Motion {
                    what: What::Shake,
                    from: [w.into(), h.into(), 0.0],
                    to: [0.0; 3],
                    begin,
                    end,
                    name: Vec::new(),
                    pictures: Vec::new(),
                };
                self.motion.end = self.motion.end.max(end);
                insert(&mut self.motion.whole, motion);
                nothing()
            }
            _ => match name
                .strip_prefix("AddMotion")
                .or_else(|| name.strip_prefix("AddComponentMotion"))
            {
                Some(name) => self.add_motion(name, desk),
                None => Ok(None),
            },
        }
    }
    fn add_motion(&mut self, name: &str, desk: &mut Desk<'_>) -> Answer {
        let what = match name {
            "Pos" => What::Place,
            "Alpha" => What::Alpha,
            "CG" => What::Picture,
            "HGaugeRate" => What::Gauge,
            "VGaugeRate" => What::UprightGauge,
            "NumeralNumber" => What::Number,
            "MagX" => What::ScaleX,
            "MagY" => What::ScaleY,
            "RotateX" => What::TurnX,
            "RotateY" => What::TurnY,
            "RotateZ" => What::TurnZ,
            "VibrationSize" => What::Shake,
            "AddColor" => What::Add,
            "MulColor" => What::Multiply,
            _ => return Ok(None),
        };
        let number = desk.int(0)?;
        let (mut from, mut to) = ([0.0; 3], [0.0; 3]);
        let mut next = 1;
        let ends = if what == What::Shake {
            vec![&mut from]
        } else {
            vec![&mut from, &mut to]
        };
        for value in ends
            .into_iter()
            .flat_map(|end| end.iter_mut().take(values(what)))
        {
            *value = desk.exact(next)?;
            next += 1;
        }
        let (mut cg_name, mut pictures) = (Vec::new(), Vec::new());
        if what == What::Picture {
            // By number, or by a name with the numbers to put into it.
            let by_name = desk.is_text(1);
            next = 1 + usize::from(by_name);
            let [first, count] = desk.ints(next)?;
            next += 2;
            if by_name {
                cg_name = desk.text(1)?;
            }
            pictures = self.motion_pictures(desk, &cg_name, first, count)?;
            (from[0], to[0]) = (first.into(), f64::from(first) + f64::from(count) - 1.0);
        }
        let [begin, end] = desk.ints(next)?;
        match what {
            What::Gauge | What::UprightGauge => {
                (from[0], to[0]) = (from[0] / from[1], to[0] / to[1]);
                if !from[0].is_finite() || !to[0].is_finite() {
                    return nothing();
                }
            }
            What::Shake => {
                let [x, y] = self.scene.part(number).own.at;
                to = [x.into(), y.into(), 0.0];
            }
            // The older library counts angles in radians.
            What::TurnX | What::TurnY | What::TurnZ if self.goat => {
                (from[0], to[0]) = (from[0].to_degrees(), to[0].to_degrees());
            }
            _ => {}
        }
        let motion = Motion {
            what,
            from,
            to,
            begin,
            end,
            name: cg_name,
            pictures,
        };
        self.motion.end = self.motion.end.max(end);
        insert(&mut self.scene.part(number).motions, motion);
        nothing()
    }
    pub(super) fn motion_pictures(
        &mut self,
        desk: &mut Desk<'_>,
        name: &[u8],
        first: i32,
        count: i32,
    ) -> Outcome<Vec<Arc<Shown>>> {
        let mut pictures = Vec::new();
        for n in 0..count.clamp(0, 1000) {
            let number = first.saturating_add(n);
            let number = if name.is_empty() {
                Some(number)
            } else {
                find(desk, Class::Cg, &numbered_name(name, number))?
            };
            let Some(picture) = number
                .map(|n| self.shelf.cg(desk, n))
                .transpose()?
                .flatten()
            else {
                break;
            };
            pictures.push(picture);
        }
        Ok(pictures)
    }
    /// The first motion of every kind sets its first value at once, whenever it begins.
    fn first_values(&mut self, desk: &mut Desk<'_>) -> Result<()> {
        for number in self.scene.order.clone() {
            let mut seen = Vec::new();
            for motion in self.scene.part(number).motions.clone() {
                if !seen.contains(&motion.what) {
                    seen.push(motion.what);
                    self.apply(desk, number, &motion)?;
                }
            }
        }
        self.shake_all();
        Ok(())
    }
    fn motion_time(&mut self, desk: &mut Desk<'_>, now: i32) -> Result<()> {
        if !self.motion.running || self.motion.now == now {
            return Ok(());
        }
        self.motion.now = now;
        for number in self.scene.order.clone() {
            let motions = self
                .scene
                .part(number)
                .motions
                .iter()
                .filter(|m| m.begin <= now)
                .cloned()
                .collect::<Vec<_>>();
            for motion in motions {
                self.apply(desk, number, &motion)?;
            }
        }
        self.shake_all();
        for noise in self
            .motion
            .noises
            .iter_mut()
            .filter(|n| n.at <= now && !n.played)
        {
            noise.played = true;
            self.cues.push(noise.cue.clone());
        }
        if now >= self.motion.end && !self.input.began {
            self.end_motion();
        }
        Ok(())
    }
    fn end_motion(&mut self) {
        (
            self.motion.now,
            self.motion.end,
            self.motion.running,
            self.motion.paused,
        ) = (0, 0, false, false);
        for number in self.scene.order.clone() {
            self.scene.part(number).motions.clear();
        }
        self.motion.whole.clear();
        self.motion.noises.clear();
    }
    pub(super) fn pause_motion(&mut self, pause: bool) {
        if self.input.began || !self.motion.running || self.motion.paused == pause {
            return;
        }
        self.motion.paused = pause;
        if pause {
            self.scene.move_root([0, 0]);
        }
    }
    fn shake_all(&mut self) {
        for motion in self.motion.whole.clone() {
            let at = motion.shaken(self.motion.now, &mut self.motion.random);
            self.scene.move_root(at);
        }
    }
    fn apply(&mut self, desk: &mut Desk<'_>, number: i32, motion: &Motion) -> Result<()> {
        let now = self.motion.now;
        let value = motion.value(now);
        let whole = value.map(|v| v as i32);
        let color = whole.map(|v| v.clamp(0, 255) as u8);
        let look = self.scene.part(number).look;
        match motion.what {
            What::Place => self.scene.change(number, |p| p.at = [whole[0], whole[1]]),
            What::Shake => {
                let at = motion.shaken(now, &mut self.motion.random);
                self.scene.change(number, |p| p.at = at);
            }
            What::Alpha => self.scene.change(number, |p| p.alpha = color[0]),
            What::ScaleX => self.scene.change(number, |p| p.scale[0] = value[0] as f32),
            What::ScaleY => self.scene.change(number, |p| p.scale[1] = value[0] as f32),
            What::TurnX => self.scene.change(number, |p| p.turn[0] = value[0] as f32),
            What::TurnY => self.scene.change(number, |p| p.turn[1] = value[0] as f32),
            What::TurnZ => self.scene.change(number, |p| p.turn[2] = value[0] as f32),
            What::Add => self.scene.change(number, |p| p.add = color),
            What::Multiply => self.scene.change(number, |p| p.multiply = color),
            What::Gauge | What::UprightGauge => {
                self.scene
                    .part(number)
                    .gauge(look, motion.what == What::UprightGauge)
                    .set_rate(value[0] as f32);
            }
            What::Number => {
                let part = self.scene.part(number);
                let mut shown = match &part.faces[look].body {
                    Body::Number(shown) => shown.clone(),
                    _ => Number::default(),
                };
                if shown.value != Some(whole[0]) {
                    shown.value = Some(whole[0]);
                    self.set_number(desk, number, look, shown)?;
                }
            }
            What::Picture => {
                let at = usize::try_from(whole[0] - motion.from[0] as i32).ok();
                let part = self.scene.part(number);
                match at.and_then(|at| motion.pictures.get(at)) {
                    Some(picture) => {
                        let cg = Cg {
                            number: whole[0],
                            name: Vec::new(),
                            picture: Some(picture.clone()),
                        };
                        part.set_cg(look, cg);
                    }
                    None if whole[0] == 0 => {
                        *part.face(look) = Face::new(Body::Picture(Cg::default()))
                    }
                    None => {}
                }
            }
        }
        Ok(())
    }
}
/// How many values a motion takes before and after.
fn values(what: What) -> usize {
    match what {
        What::Place | What::Gauge | What::UprightGauge | What::Shake => 2,
        What::Add | What::Multiply => 3,
        What::Picture => 0,
        _ => 1,
    }
}
