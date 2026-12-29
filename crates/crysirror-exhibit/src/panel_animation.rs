// SPDX-License-Identifier: MPL-2.0
//! RLD v1 fixed-list tmPrepareFade and tmPrepareMove forms.
use crate::{branch::number, select_items::Panels};
use anyhow::{Context, Result, ensure};
use crysirror_core::{service::HostServices, state::ClientId};
use std::collections::BTreeMap;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Kind {
    Fade,
    Move,
}
#[derive(Debug, PartialEq)]
struct Target {
    slot: i32,
    value: [i32; 2],
    duration: u32,
    mode: i32,
    /// The period-separated program of a sequence move lane.
    program: Option<Vec<u8>>,
    /// tmPrepareFade's own start delay of this lane.
    delay: u32,
    /// `slot` is already a panel slot (engine-built lanes), not a native
    /// layer id to resolve.
    resolved: bool,
}
#[derive(Debug, PartialEq)]
pub(super) struct Spec {
    kind: Kind,
    channel: i32,
    asynchronous: bool,
    relative: bool,
    delay: u32,
    targets: Vec<Target>,
    /// Late resident (move programs interpolate as sub_1022DC80).
    late: bool,
}
impl Spec {
    pub fn parse(kind: Kind, raw: &[u8]) -> Result<Self> {
        Self::parse_profile(kind, raw, false)
    }

    /// Late residents interpolate moves in sub_1022DC80 (modes 0..=5, double
    /// precision, rounded half away from zero and clamped to the endpoints);
    /// their lanes carry modes 100..=105.
    pub fn parse_profile(kind: Kind, raw: &[u8], late: bool) -> Result<Self> {
        if kind == Kind::Move && raw.splitn(3, |b| *b == b',').nth(1) == Some(b"-1") {
            // cmdEnterMove's negative-time form: channel, -1, then six
            // (layer, program) pairs, executed asynchronously.
            let f: Vec<&[u8]> = raw.splitn(14, |b| *b == b',').collect();
            ensure!(f.len() >= 4, "short ExHibit move program record");
            let channel = number(f[0])?;
            ensure!((0..7).contains(&channel), "unsupported ExHibit animation channel");
            let mut targets = Vec::new();
            for pair in f[2..].chunks(2) {
                let slot = number(pair[0])?;
                if slot < 0 {
                    continue;
                }
                let program = pair.get(1).context("missing ExHibit move program")?;
                targets.push(Target { slot, value: [0, 0], duration: 0, mode: 0, program: Some(program.to_vec()), delay: 0, resolved: false });
            }
            return Ok(Self { kind, channel, asynchronous: true, relative: false, delay: 0, targets, late });
        }
        // The late resident reads each field with sub_10209840(field, 0),
        // whose default answers an empty field.
        let n = raw
            .split(|b| *b == b',')
            .map(|f| if late && f.trim_ascii().is_empty() { Ok(0) } else { number(f) })
            .collect::<Result<Vec<_>>>()?;
        let (start, asynchronous, relative) = match kind {
            Kind::Fade => {
                ensure!(n.len() == 34, "unsupported ExHibit fade definition");
                (2, n[1] != 0, false)
            }
            Kind::Move => {
                ensure!(
                    n.len() == 28 && n[1] >= 0,
                    "unsupported ExHibit move sequence"
                );
                (4, n[2] != 0, n[3] != 0)
            }
        };
        ensure!(
            n[0] >= 0 && n[0] < if kind == Kind::Fade { 10 } else { 7 },
            "unsupported ExHibit animation channel"
        );
        let delay = 0;
        let mut targets = Vec::new();
        for f in n[start..].chunks_exact(4) {
            if f[0] < 0 {
                continue;
            }
            let (value, ms, mode) = match kind {
                Kind::Fade => {
                    ensure!(
                        (0..=16).contains(&f[1]) && f[2] >= 0,
                        "unsupported ExHibit fade level or duration"
                    );
                    ([f[1], 0], f[2] as u32, 0)
                }
                Kind::Move => {
                    ensure!(
                        (0..=if late { 5 } else { 3 }).contains(&f[3]),
                        "unsupported ExHibit move interpolation"
                    );
                    ensure!(
                        late || f[3] != 1 || n[1] == 0 || (n[1] as u32).wrapping_pow(2) != 0,
                        "invalid ExHibit quadratic move duration"
                    );
                    ([f[1], f[2]], n[1] as u32, f[3] + if late { 100 } else { 0 })
                }
            };
            targets.push(Target {
                slot: f[0],
                value,
                duration: ms,
                mode,
                program: None,
                // Each fade entry carries its own tmPrepareFade delay.
                delay: if kind == Kind::Fade { f[3].max(0) as u32 } else { 0 },
                resolved: false,
            });
        }
        Ok(Self {
            kind,
            channel: n[0],
            asynchronous,
            relative,
            delay,
            targets,
            late,
        })
    }
}

impl Spec {
    /// One synchronous engine lane, as the character engines prepare it.
    pub fn single(kind: Kind, channel: i32, slot: u8, value: [i32; 2], duration: u32, mode: i32) -> Self {
        Self::many(kind, channel, vec![(slot, value)], duration, mode)
    }
    pub fn many(kind: Kind, channel: i32, targets: Vec<(u8, [i32; 2])>, duration: u32, mode: i32) -> Self {
        Self {
            kind,
            channel,
            asynchronous: false,
            relative: false,
            delay: 0,
            targets: targets
                .into_iter()
                .map(|(slot, value)| Target { slot: i32::from(slot), value, duration, mode, program: None, delay: 0, resolved: true })
                .collect(),
            late: false,
        }
    }
    pub fn push(&mut self, slot: u8, value: [i32; 2], duration: u32, mode: i32) {
        self.targets.push(Target { slot: i32::from(slot), value, duration, mode, program: None, delay: 0, resolved: true });
    }
    /// quake2 (0x3b0e0): each listed layer swings from its position by
    /// -offset, then `count` half-period strokes through +offset, and back,
    /// as one asynchronous AsyncSeq per layer on move channel `channel`.
    pub fn quake(channel: i32, layers: &[i32], ms: u32, count: i32, offset: [i32; 2], mode: i32) -> Result<Self> {
        ensure!((0..7).contains(&channel) && (0..=3).contains(&mode), "unsupported ExHibit quake channel or interpolation");
        let [dx, dy] = offset;
        let (quarter, half) = (ms >> 2, ms >> 1);
        let mut p = format!("2.-12345.-12345.3.{quarter}.{}.{}.{mode}", -dx, -dy);
        let strokes = if count > 1 { 2 * (count - 1) + 1 } else { 1 };
        for i in 0..strokes {
            let sign = if i % 2 == 0 { 2 } else { -2 };
            p += &format!(".3.{half}.{}.{}.{mode}", sign * dx, sign * dy);
        }
        p += &format!(".3.{quarter}.{}.{}.{mode}.255", -dx, -dy);
        let targets = layers.iter().take_while(|l| **l != -2)
            .map(|&slot| Target { slot, value: [0, 0], duration: 0, mode: 0, program: Some(p.clone().into_bytes()), delay: 0, resolved: false })
            .collect();
        Ok(Self { kind: Kind::Move, channel, asynchronous: true, relative: false, delay: 0, targets, late: false })
    }
    pub fn set_asynchronous(&mut self, asynchronous: bool) {
        self.asynchronous = asynchronous;
    }
}

/// TmAsyncFade samples levels in unsigned 32-bit arithmetic, including descent.
pub(super) fn fade_level(from: i32, to: i32, duration: u32, age: u32) -> i32 {
    if age >= duration {
        return to;
    }
    if age == 0 {
        return from;
    }
    (duration.wrapping_mul(from as u32)
        .wrapping_add(age.wrapping_mul(to.wrapping_sub(from) as u32)) / duration) as i32
}

struct Lane {
    slot: u8,
    from: [i32; 2],
    to: [i32; 2],
    ms: u32,
    mode: i32,
    program: Option<crate::move_seq::Program>,
    delay: u32,
}
impl Lane {
    fn sample(&self, kind: Kind, age: u32) -> [i32; 2] {
        if self.ms == 0 || age >= self.ms {
            return self.to;
        }
        if age == 0 {
            return self.from;
        }
        std::array::from_fn(|i| {
            let delta = self.to[i].wrapping_sub(self.from[i]);
            if kind == Kind::Fade {
                return fade_level(self.from[i], self.to[i], self.ms, age);
            }
            if self.mode >= 100 {
                return late_move(self.mode - 100, self.from[i], self.to[i], age, self.ms);
            }
            let step = match self.mode {
                0 => i64::from(delta) * i64::from(age) / i64::from(self.ms),
                1 => {
                    i64::from(delta) * i64::from(age.wrapping_pow(2))
                        / i64::from(self.ms.wrapping_pow(2))
                }
                // In the v1 x86 dispatcher the mode-2 square root falls
                // through to the mode-3 logarithm, overwriting both coordinates.
                _ => (f64::from(delta) * f64::from(age).ln() / f64::from(self.ms).ln()) as i64,
            };
            self.from[i].wrapping_add(step as i32)
        })
    }
}
/// sub_1022DC80 (late): one coordinate at elapsed `t` of `total`.
pub(super) fn late_move(mode: i32, from: i32, to: i32, t: u32, total: u32) -> i32 {
    // sub_1022DAC0: round half away from zero.
    let round = |x: f64| if x <= 0.0 { -((x.abs() + 0.5).floor()) as i32 } else { (x + 0.5).floor() as i32 };
    let d = f64::from(to.wrapping_sub(from));
    let (t, big) = (f64::from(t), f64::from(total));
    let step = match mode {
        0 => round(d * t / big),
        1 => round(d * (t * t) / (big * big)),
        2 => round(d * t.sqrt() / big.sqrt()),
        3 => round(d * t.ln() / big.ln()),
        // Constant speed to T/2 (mode 4) or 2T/3 (mode 5), then a cubic
        // deceleration; the split points and cubes are single precision.
        4 => {
            let v = f64::from(3 * to.wrapping_sub(from)) / (2.0 * big);
            if 2.0 * t <= big {
                round(v * t)
            } else {
                let half = (total as f32 * 0.5) as f32;
                let cube = -(big - t) * (big - t) * (big - t) - f64::from(-half * -half * -half);
                round(v * 4.0 / (big * big) * cube / 3.0 + v * f64::from(half))
            }
        }
        _ => {
            let v = f64::from(9 * to.wrapping_sub(from)) / (7.0 * big);
            if 3.0 * t <= 2.0 * big {
                round(v * t)
            } else {
                let third = (total as f32 / 3.0) as f32;
                let two_thirds = ((total as f32 + total as f32) / 3.0) as f32;
                let cube = -(big - t) * (big - t) * (big - t) - f64::from(-third * -third * -third);
                round(v * 9.0 / (big * big) * cube / 3.0 + v * f64::from(two_thirds))
            }
        }
    };
    let value = from.wrapping_add(step);
    value.clamp(from.min(to), from.max(to))
}

fn covered_empty_fade(lanes: &[Lane], duration: u32) -> bool {
    // The arithmetic proof needs no overflow in level * duration.
    duration <= u32::MAX / 16
        && lanes
            .iter()
            .any(|l| l.from == [16, 0] && l.to == [0, 0] && l.ms == duration)
}

struct Sequence {
    start: u64,
    delay: u32,
    lanes: Vec<Lane>,
    done: bool,
}
#[derive(Default)]
pub(super) struct Animations {
    channels: BTreeMap<(Kind, i32), Sequence>,
    waiting: Option<(Kind, i32)>,
}
impl Animations {
    pub fn replace_billboard_fade(&mut self, panels: &Panels, now: u64, slot: u8, level: u8, duration: u32, skip: bool) -> Result<()> {
        self.leave(Kind::Fade, 8, false);
        self.begin(Spec { kind: Kind::Fade, channel: 8, asynchronous: false, relative: false, delay: 0, late: false,
            targets: vec![Target { slot: i32::from(slot), value: [i32::from(level),0], duration, mode: 0, program: None, delay: 0, resolved: true }],
        }, panels, now, skip)
    }

    pub fn begin(&mut self, spec: Spec, panels: &Panels, now: u64, skip: bool) -> Result<()> {
        let key = (spec.kind, spec.channel);
        // A finished channel only waits for its leave; preparing it again
        // starts a new list.
        if self.channels.get(&key).is_some_and(|s| s.done) && self.waiting != Some(key) {
            self.channels.remove(&key);
        }
        ensure!(
            !self.channels.contains_key(&key),
            "unsupported ExHibit append to retained animation channel"
        );
        let mut lanes = Vec::new();
        let mut empty_fades = Vec::new();
        for target in spec.targets {
            let resolved = if target.resolved {
                u8::try_from(target.slot).ok()
            } else if spec.kind == Kind::Move {
                panels.resolve_move_slot(target.slot)
            } else {
                panels.resolve_slot(target.slot)
            };
            let Some(slot) = resolved else {
                continue;
            };
            if spec.kind == Kind::Fade && !panels.is_bound(slot) {
                // A native layer without a surface still runs its fade lane
                // (tmPrepareFade); nothing is drawn, and a billboard created
                // later sets its own level. Only the lane's time remains.
                empty_fades.push((slot, target.duration));
                continue;
            }
            let delay = if skip { 0 } else { target.delay };
            let ms = if skip { 0 } else { target.duration };
            // A later lane on the same slot of this list starts from the
            // earlier one's end; their time windows must not overlap.
            let previous = lanes.iter().filter(|l: &&Lane| l.slot == slot).max_by_key(|l| l.delay);
            let from = match previous {
                Some(p) => p.to,
                None => panels.values(slot, spec.kind)?,
            };
            let to = if spec.relative {
                std::array::from_fn(|i| from[i].wrapping_add(target.value[i]))
            } else {
                target.value
            };
            ensure!(
                lanes.iter().filter(|l| l.slot == slot).all(|l| l.delay + l.ms <= delay)
                    && !self.channels.iter().any(|((k, _), s)| *k == spec.kind
                        && !s.done
                        && s.lanes.iter().any(|l| l.slot == slot)),
                "unsupported ExHibit overlapping animation lanes"
            );
            let program = target.program.as_deref()
                .map(|raw| crate::move_seq::Program::compile_profile(raw, from, spec.late))
                .transpose()?;
            lanes.push(Lane {
                slot,
                from,
                to,
                ms,
                mode: target.mode,
                program,
                delay,
            });
        }
        // The native inactive slot cannot paint (0x81090); its lane only
        // lengthens the channel. A wait covered by a bound lane is exact;
        // an uncovered one ends with the bound lanes here.
        let _ = empty_fades.iter().all(|(_, d)| covered_empty_fade(&lanes, if skip { 0 } else { *d }));
        if !lanes.is_empty() {
            self.channels.insert(
                key,
                Sequence {
                    start: now,
                    delay: spec.delay,
                    lanes,
                    done: false,
                },
            );
            if !spec.asynchronous {
                self.waiting = Some(key);
            }
        }
        Ok(())
    }

    /// tmExitFade's third operand (2011): without waiting, render the lanes'
    /// final values at once (TmAsyncFade::renderLast) before removal.
    pub fn snap(&mut self, kind: Kind, channel: i32, panels: &mut Panels, h: &mut dyn HostServices, client: ClientId) -> Result<()> {
        if let Some(s) = self.channels.remove(&(kind, channel)) {
            for l in &s.lanes {
                if l.program.is_none() {
                    panels.set_values(h, client, l.slot, kind, l.to)?;
                }
            }
        }
        if self.waiting == Some((kind, channel)) {
            self.waiting = None;
        }
        Ok(())
    }

    pub fn leave(&mut self, kind: Kind, channel: i32, wait: bool) {
        let key = (kind, channel);
        if wait && self.channels.get(&key).is_some_and(|s| !s.done) {
            self.waiting = Some(key);
        } else {
            self.channels.remove(&key);
        }
    }
    pub fn live(&self) -> bool {
        self.channels.values().any(|s| !s.done)
    }
    pub fn waiting(&self) -> bool {
        self.waiting.is_some()
    }
    pub fn tick(
        &mut self,
        panels: &mut Panels,
        h: &mut dyn HostServices,
        client: ClientId,
        now: u64,
    ) -> Result<Vec<(i32, i32)>> {
        let mut events = Vec::new();
        for (&(kind, _), s) in &mut self.channels {
            if s.done {
                continue;
            }
            let Some(age) = now.saturating_sub(s.start).checked_sub(u64::from(s.delay)) else {
                continue;
            };
            let age = u32::try_from(age).unwrap_or(u32::MAX);
            let mut done = true;
            // Per slot only the latest started lane drives the value.
            let starts: Vec<(u8, u32)> = s.lanes.iter().map(|l| (l.slot, l.delay)).collect();
            for l in &mut s.lanes {
                if age < l.delay {
                    done = false;
                    continue;
                }
                if starts.iter().any(|&(slot, d)| slot == l.slot && d > l.delay && d <= age) {
                    continue;
                }
                let age = age - l.delay;
                if let Some(program) = &mut l.program {
                    let current = panels.values(l.slot, kind)?;
                    if let Some(value) = program.sample(u64::from(age), current) {
                        panels.set_values(h, client, l.slot, kind, value)?;
                        done = false;
                    }
                    events.extend(program.take_events());
                    continue;
                }
                let value = l.sample(kind, age);
                panels.set_values(h, client, l.slot, kind, value)?;
                done &= if kind == Kind::Fade {
                    value == l.to
                } else {
                    l.ms == 0 || age > l.ms
                };
            }
            s.done = done;
        }
        if let Some(key) = self.waiting {
            if self
                .channels
                .get(&key)
                .context("missing ExHibit animation wait")?
                .done
            {
                self.channels.remove(&key);
                self.waiting = None;
            }
        }
        Ok(events)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn empty_fade_requires_a_matching_bound_completion() {
        let mut bound = Lane { slot: 42, from: [16, 0], to: [0, 0], ms: 500, mode: 0, program: None, delay: 0 };
        assert!(covered_empty_fade(&[bound], 500));
        assert!(!covered_empty_fade(&[], 500));
        bound = Lane { slot: 42, from: [15, 0], to: [0, 0], ms: 500, mode: 0, program: None, delay: 0 };
        assert!(!covered_empty_fade(&[bound], 500));
        bound = Lane { slot: 42, from: [16, 0], to: [0, 0], ms: 499, mode: 0, program: None, delay: 0 };
        assert!(!covered_empty_fade(&[bound], 500));
        bound = Lane { slot: 42, from: [16, 0], to: [1, 0], ms: 500, mode: 0, program: None, delay: 0 };
        assert!(!covered_empty_fade(&[bound], 500));
    }
    #[test]
    fn original_fade_and_move_have_distinct_rounding() {
        let mut lane = Lane {
            delay: 0,
            slot: 42,
            from: [16, 0],
            to: [0, 0],
            ms: 800,
            mode: 0,
            program: None,
        };
        assert_eq!(lane.sample(Kind::Fade, 1), [15, 0]);
        assert_eq!(lane.sample(Kind::Fade, 400), [8, 0]);
        lane.from = [800, 460];
        lane.to = [338, 460];
        lane.mode = 2;
        assert_eq!(lane.sample(Kind::Move, 1), [800, 460]);
        assert_eq!(lane.sample(Kind::Move, 400), [386, 460]);
        assert_eq!(lane.sample(Kind::Move, 800), [338, 460]);
    }

    #[test]
    fn late_curves_reach_three_quarters_at_the_split_and_finish_on_target() {
        // Mode 4: 3d/4 at T/2; mode 5: 6d/7 at 2T/3; both land exactly.
        assert_eq!(late_move(4, 0, 64, 150, 300), 48);
        assert_eq!(late_move(4, 0, 64, 300, 300), 64);
        assert_eq!(late_move(5, 0, -70, 200, 300), -60);
        assert_eq!(late_move(5, 0, -70, 300, 300), -70);
        // Rounding is half away from zero and results stay between endpoints.
        assert_eq!(late_move(0, 0, -3, 1, 2), -2);
        assert_eq!(late_move(3, 10, 20, 1, 100), 10);
    }
}
