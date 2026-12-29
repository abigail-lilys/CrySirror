// SPDX-License-Identifier: MPL-2.0
//! Harmonia task::CollapseNoise. The script selects the density. The host
//! owns the solid quads, their parent transform and source-over blending.
use super::*;
use crysirror_core::random::Mt19937;
use crysirror_scene::animation::ScalarTween;

const FIRST: u32 = 0x4c55_0640;
const WIDTH: u32 = 1920;
const HEIGHT: u32 = 1080;

#[derive(Clone, Copy, Debug)]
pub(super) enum Request {
    Attach(Address, u8),
    Density(u8),
}

impl Request {
    pub(super) fn parse(data: &[u8]) -> Result<Self> {
        // 0x209A80 reads a signed group. A negative group preserves the
        // existing task owner and leaves the next word for 0x33F2B0.
        Ok(match data {
            &[4, 0, 0, 2, 255, 255, 1, 0] => Self::Attach(Address(2), 1),
            &[4, 0, 0, 3, 255, 255, 10, 0] => Self::Attach(Address(3), 10),
            &[4, 0, 255, mode @ (2 | 4), 0] => Self::Density(mode),
            _ => bail!("unsupported LUCA CollapseNoise layout"),
        })
    }
}

#[derive(Clone, Copy)]
struct Density {
    mode: u8,
    vertical: usize,
    horizontal: usize,
    flecks: usize,
    min_side: u32,
    max_side: u32,
}
impl Density {
    fn new(mode: u8) -> Result<Self> {
        let (vertical, horizontal, flecks, min_side, max_side) = match mode {
            1 => (5, 0, 20, 2, 6),
            2 => (10, 0, 20, 8, 12),
            4 => (10, 10, 20, 32, 64),
            10 => (5, 0, 0, 0, 0),
            _ => bail!("unsupported LUCA noise density {mode}"),
        };
        Ok(Self {
            mode,
            vertical,
            horizontal,
            flecks,
            min_side,
            max_side,
        })
    }
}

struct Line {
    track: ScalarTween,
    until: u64,
    alpha: u8,
}

struct Fleck {
    rect: [u32; 4],
    alpha: u8,
    until: u64,
}

pub(super) struct Noise {
    random: Mt19937,
    density: Density,
    start: u64,
    last: Option<u64>,
    vertical: Vec<Line>,
    horizontal: Vec<Line>,
    flecks: Vec<Fleck>,
    jitter: Option<(ScalarTween, u64)>,
}

fn next(random: &mut Mt19937, range: u32) -> u32 {
    (random.next_u32() & 0x7fff_ffff) % range
}

impl Line {
    fn new(random: &mut Mt19937, span: u32, tick: u64) -> Result<Self> {
        let start = next(random, span) as f32;
        let distance = 22. - next(random, 172) as f32;
        let timer = next(random, 60);
        let duration = u64::from(timer) + 4;
        // A zero divisor in the native float-to-int conversion places
        // the line offscreen for the remaining lifetime.
        let end = if timer == 0 {
            i32::MIN as f32
        } else {
            (start + distance / (timer as f32 / 20.)).trunc()
        };
        Ok(Self {
            track: ScalarTween::new(start, end, tick, duration, Easing::Linear)?,
            until: tick + duration,
            alpha: next(random, 64) as u8,
        })
    }
}

impl Noise {
    pub(super) fn mode(&self) -> u8 {
        self.density.mode
    }
    pub(super) fn new(mode: u8) -> Result<Self> {
        Ok(Self {
            random: Mt19937::new(5489),
            density: Density::new(mode)?,
            start: 0,
            last: None,
            vertical: Vec::new(),
            horizontal: Vec::new(),
            flecks: Vec::new(),
            jitter: None,
        })
    }
    pub(super) fn change(
        &mut self,
        a: Address,
        mode: u8,
        now: u64,
        commands: &mut Vec<Value>,
    ) -> Result<()> {
        let next = Density::new(mode)?;
        ensure!(
            self.density.vertical <= next.vertical
                && self.density.horizontal <= next.horizontal
                && self.density.flecks <= next.flecks,
            "unsupported LUCA noise density decrease"
        );
        self.density = next;
        // TASK and MESSAGE can complete in the same host tick. Publish
        // the extra lines before the VM exposes that message to input.
        self.last = None;
        self.advance(a, now, commands)?;
        Ok(())
    }
    pub(super) fn remove(&self, commands: &mut Vec<Value>) {
        for (offset, count) in [
            (0, self.vertical.len()),
            (10, self.horizontal.len()),
            (20, self.flecks.len()),
        ] {
            for i in 0..count {
                commands.push(json!({"op":"remove","id":FIRST+offset+i as u32}));
            }
        }
    }
    pub(super) fn begin(&mut self, a: Address, now: u64, commands: &mut Vec<Value>) -> Result<()> {
        self.start = now;
        self.advance(a, now, commands)?;
        Ok(())
    }
    // Update on the owner even while a message holds the VM. IDs in the
    // three ranges stay stable when TASK -1 changes the particle counts.
    pub(super) fn advance(
        &mut self,
        a: Address,
        now: u64,
        commands: &mut Vec<Value>,
    ) -> Result<Option<f32>> {
        let tick = now.saturating_sub(self.start).saturating_mul(60) / 1000;
        if self.last == Some(tick) {
            return Ok(None);
        }
        self.last = Some(tick);
        let offset = self.jitter.as_ref().map_or(0., |(t, _)| t.sample(tick));
        if self.jitter.as_ref().is_none_or(|(_, until)| tick >= *until) {
            let target = next(&mut self.random, 20) as f32 - 10.;
            let duration = u64::from(next(&mut self.random, 8)) + 2;
            self.jitter = Some((
                ScalarTween::new(offset, target, tick, duration, Easing::Linear)?,
                tick + duration,
            ));
        }
        let mut put = |id: u32, rect: [i32; 4], gray: u8, alpha: u8| {
            commands.push(json!({"op":"put","layer":{"id":FIRST+id,"order":a.order(),
                "parent":a.id(),"rect":rect,"opacity":alpha,
                "paint":{"kind":"solid","color":[gray,gray,gray,255]}}}));
        };
        let d = self.density;
        for (lines, count, span) in [
            (&mut self.vertical, d.vertical, WIDTH),
            (&mut self.horizontal, d.horizontal, HEIGHT),
        ] {
            while lines.len() < count {
                lines.push(Line::new(&mut self.random, span, tick)?);
            }
            for line in lines {
                if tick >= line.until {
                    *line = Line::new(&mut self.random, span, tick)?;
                }
            }
        }
        // 0x33FF00 uses the second group's alpha to select the first
        // group's width. Uninitialized entries have width one.
        for (i, line) in self.vertical.iter().enumerate() {
            let width = self
                .horizontal
                .get(i)
                .map_or(1, |h| 1 + i32::from(h.alpha) / 64);
            // Keep fully offscreen coordinates within host layer bounds.
            let x = (line.track.sample(tick) as i32).max(-width);
            put(i as u32, [x, 0, width, HEIGHT as i32], 128, line.alpha);
        }
        for (i, line) in self.horizontal.iter().enumerate() {
            let height = 1 + i32::from(line.alpha) / 32;
            let y = (line.track.sample(tick) as i32).max(-height);
            put(10 + i as u32, [0, y, WIDTH as i32, height], 128, line.alpha);
        }
        for i in 0..d.flecks {
            if self.flecks.get(i).is_some_and(|f| tick < f.until) {
                continue;
            }
            let mut rng = |range| next(&mut self.random, range);
            let rect = [
                rng(WIDTH),
                rng(HEIGHT),
                d.min_side + rng(d.max_side - d.min_side),
                d.min_side + rng(d.max_side - d.min_side),
            ];
            let alpha = 64 + rng(64) as u8;
            let until = tick + 1 + u64::from(rng(7));
            let dot = Fleck { rect, alpha, until };
            put(20 + i as u32, dot.rect.map(|v| v as i32), 0, dot.alpha);
            if i == self.flecks.len() {
                self.flecks.push(dot);
            } else {
                self.flecks[i] = dot;
            }
        }
        Ok(Some(offset))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn noise_reuses_ids_and_releases_every_child() -> Result<()> {
        let a = Address(2);
        let mut noise = Noise::new(1)?;
        let mut out = vec![];
        noise.begin(a, 0, &mut out)?;
        assert_eq!(out.len(), 25);
        for (mode, lines) in [(2, 10), (4, 20)] {
            out.clear();
            noise.change(a, mode, 0, &mut out)?;
            // Existing flecks retain their lifetimes across a density change.
            assert_eq!(out.len(), lines);
            for (i, cmd) in out.drain(..).enumerate() {
                assert_eq!(cmd["layer"]["id"], FIRST + i as u32);
                assert_eq!(cmd["layer"]["parent"], a.id());
            }
            assert_eq!(noise.advance(a, 0, &mut out)?, None);
            assert!(out.is_empty());
        }
        assert!(noise.change(a, 1, 0, &mut out).is_err());
        for tick in 1..400u64 {
            let ms = (tick * 1000).div_ceil(60);
            out.clear();
            let x = noise.advance(a, ms, &mut out)?.unwrap();
            assert!((-10.0..=9.0).contains(&x));
            assert!((20..=40).contains(&out.len()));
            for cmd in out.drain(..) {
                let l = &cmd["layer"];
                let id = l["id"].as_u64().unwrap() as u32;
                assert!((FIRST..FIRST + 40).contains(&id));
                assert_eq!(l["parent"], a.id());
                for axis in 0..2 {
                    let rect = &l["rect"];
                    assert!(rect[axis].as_i64().unwrap() >= -rect[axis + 2].as_i64().unwrap());
                }
            }
            assert_eq!(noise.advance(a, ms, &mut out)?, None);
            assert!(out.is_empty());
        }
        noise.remove(&mut out);
        assert_eq!(out.len(), 40);
        for (i, cmd) in out.iter().enumerate() {
            assert_eq!(cmd, &json!({"op":"remove","id":FIRST+i as u32}));
        }
        Ok(())
    }
}
