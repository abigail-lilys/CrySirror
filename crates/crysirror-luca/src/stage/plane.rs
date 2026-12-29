// SPDX-License-Identifier: MPL-2.0
//! Win64 screen slots (116 bytes). BASE sets the transform origin. SIZE
//! reinitializes the slot. SCISSOR selects an independent pixel rectangle.
use super::*;
use crysirror_scene::animation::{ScalarOscillator, SignalFade, Waveform};
use crysirror_scene::layer::SpriteTransform;

#[derive(Clone, Copy)]
pub(super) enum Control {
    Base([i16; 2]),
    Spin(i16),
    Size([u16; 2]),
    Pend {
        step: u16,
        turns: u16,
        angle: i16,
        forced: bool,
    },
    Scale {
        periods: [u16; 2],
        low: f32,
        high: f32,
        sine: bool,
        limit: u16,
    },
}

pub(super) fn parse(op: u8, data: &[u8]) -> Result<(Address, Control)> {
    let &[255, plane @ 1..=3, ref tail @ ..] = data else {
        bail!("unsupported LUCA screen target")
    };
    ensure!(
        tail.len() % 2 == 0 && tail.len() <= 18,
        "invalid LUCA plane operands"
    );
    let mut args = [0i16; 9];
    for (dst, bytes) in args.iter_mut().zip(tail.chunks_exact(2)) {
        *dst = i16::from_le_bytes(bytes.try_into()?);
    }
    let ctrl = match op {
        0x45 if tail.len() == 2 => Control::Spin(args[0]),
        0x42 if tail.len() == 4 => Control::Base([args[0], args[1]]),
        0x55 if tail.len() == 4 => {
            ensure!(
                (1..=1280).contains(&args[0]) && (1..=720).contains(&args[1]),
                "invalid LUCA SIZE bounds"
            );
            Control::Size([args[0] as u16, args[1] as u16])
        }
        0x3d if (10..=12).contains(&tail.len()) => {
            let [frames, count, x, y, z, force, ..] = args;
            ensure!(
                frames >= 0 && count >= 0 && count % 2 == 0 && x == 0 && y == 0 && z != 0,
                "unsupported LUCA PEND parameters"
            );
            // 0x1EDC20 halves finite timing and count. 0x13D9B0
            // divides the former by the latter for each half turn.
            let step = if count > 0 { frames / count } else { frames };
            ensure!(
                step == 0 && frames == 0 || step >= 2,
                "invalid LUCA PEND period"
            );
            Control::Pend {
                step: step as u16,
                turns: count as u16,
                angle: z,
                forced: force != 0,
            }
        }
        0x53 if tail.len() >= 16 => {
            let [limit, mode, x, y, lo, _, hi, _, sine] = args;
            ensure!(
                mode == 0
                    && limit >= 0
                    && (1..=255).contains(&x)
                    && (0..=255).contains(&y)
                    && (1..=1600).contains(&lo)
                    && (1..=1600).contains(&hi),
                "unsupported LUCA SCALECOSSIN parameters"
            );
            Control::Scale {
                periods: [x as u16, y as u16],
                low: f32::from(lo) / 100.,
                high: f32::from(hi) / 100.,
                sine: sine != 0,
                limit: limit as u16,
            }
        }
        _ => bail!("unsupported LUCA plane operation {op:#x}"),
    };
    Ok((Address::screen(plane), ctrl))
}

#[derive(Clone, Default)]
pub(super) struct Pose {
    pivot: Option<[i16; 2]>,
    size: Option<[u16; 2]>,
    spin: Option<(u64, i16)>,
    pend: Option<(u64, Control)>,
    scale: Option<(u64, Control)>,
}

impl Pose {
    fn bind(&mut self, op: Control, now: u64) {
        match op {
            Control::Base(xy) => self.pivot = Some(xy),
            Control::Spin(period) => self.spin = (period != 0).then_some((now, period)),
            Control::Size(wh) => {
                *self = Self {
                    size: Some(wh),
                    pivot: self.pivot,
                    ..Default::default()
                }
            }
            Control::Pend { step, .. } => self.pend = (step != 0).then_some((now, op)),
            Control::Scale { .. } => self.scale = Some((now, op)),
        }
    }
    fn sample(&mut self, a: Address, now: u64, skip: bool, out: &mut Vec<Value>) -> Result<()> {
        let elapsed = |start| now.saturating_sub(start).saturating_mul(60) / 1000;
        let [pivot_x, pivot_y] = self
            .pivot
            .map(|xy| xy.map(|v| position(f32::from(v))))
            .unwrap_or_else(|| {
                self.size
                    .unwrap_or([1280, 720])
                    .map(|v| position(f32::from(v)) * 0.5)
            });
        let mut transform = SpriteTransform {
            pivot_x,
            pivot_y,
            ..Default::default()
        };
        if let Some((start, period)) = self.spin {
            ensure!(self.pend.is_none(), "LUCA screen MCROT overlaps PEND");
            transform.rotate = rotation(now, start, period);
        }
        let osc = |period, waveform| ScalarOscillator {
            waveform,
            absolute: false,
            period_ms: period,
            duration_ms: 0,
            delay_ms: 0,
            sustained: true,
            fade: SignalFade::None,
            seed: 0,
        };
        if let Some((
            start,
            Control::Pend {
                step,
                turns,
                angle,
                forced,
            },
        )) = self.pend
        {
            let tick = elapsed(start);
            let span = u64::from(step);
            if turns > 0 && (tick >= span * u64::from(turns - 1) || skip && !forced) {
                self.pend = None;
            } else {
                // 0x14F680 starts at rest with half a step to the first peak.
                transform.rotate = f32::from(angle).to_radians()
                    * osc(2 * span, Waveform::Triangle).sample(tick, 0)?;
            }
        }
        if let Some((
            start,
            Control::Scale {
                periods,
                low,
                high,
                sine,
                limit,
            },
        )) = self.scale
        {
            let tick = elapsed(start);
            if limit != 0 && tick > u64::from(limit) {
                self.scale = None;
            } else {
                // 0x178100 starts cosine at the lower bound and sine at
                // the midpoint. A zero second period leaves Y unchanged.
                for (dst, p) in [&mut transform.scale_x, &mut transform.scale_y]
                    .into_iter()
                    .zip(periods)
                {
                    if p == 0 {
                        continue;
                    }
                    let phase = if sine { 2 } else { 3 };
                    let wave = osc(4 * u64::from(p), Waveform::Sine)
                        .sample(tick * 4 + phase * u64::from(p), 0)?;
                    *dst = low + (high - low) * (0.5 + 0.5 * wave);
                }
            }
        }
        out.push(json!({"op":"set_transform","id":a.id(),"transform":transform}));
        Ok(())
    }
}

#[derive(Clone, Default)]
pub(super) struct Planes {
    queued: BTreeMap<Address, Vec<Control>>,
    active: BTreeMap<Address, Pose>,
}
pub(super) fn rotation(now: u64, start: u64, period: i16) -> f32 {
    let elapsed = now.saturating_sub(start).saturating_mul(60);
    let phase = elapsed % (u64::from(period.unsigned_abs()) * 1000);
    phase as f32 * std::f32::consts::TAU / (1000. * f32::from(period))
}

// The prefix of the 116-byte screen row persists logical geometry and
// signed turn period, independent of the current display sample.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) struct Geometry {
    pub base: [i16; 2],
    pub size: [u16; 2],
    pub spin: i16,
}
impl Geometry {
    pub(super) fn extent(self) -> [f32; 2] {
        if self.size == [0; 2] {
            [1920., 1080.]
        } else {
            self.size.map(|v| position(f32::from(v)))
        }
    }
}
impl Planes {
    pub(super) fn geometry(
        &self,
        a: Address,
        now: u64,
        transform: SpriteTransform,
    ) -> Result<Geometry> {
        let Some(pose) = self.active.get(&a) else {
            ensure!(
                transform == SpriteTransform::default(),
                "unsupported LUCA screen transform"
            );
            return Ok(Geometry::default());
        };
        let state = Geometry {
            base: pose.pivot.unwrap_or_default(),
            size: pose.size.unwrap_or_default(),
            spin: pose.spin.map_or(0, |p| p.1),
        };
        ensure!(
            pose.pivot != Some([0; 2]),
            "ambiguous zero LUCA BASE in saved screen"
        );
        let [pivot_x, pivot_y] = pose
            .pivot
            .map(|xy| xy.map(|v| position(f32::from(v))))
            .unwrap_or_else(|| state.extent().map(|v| v * 0.5));
        let rotate = pose.spin.map_or(0., |(start, p)| rotation(now, start, p));
        ensure!(
            transform
                == SpriteTransform {
                    pivot_x,
                    pivot_y,
                    rotate,
                    ..Default::default()
                },
            "unexpected LUCA screen transform"
        );
        Ok(state)
    }

    pub(super) fn stage(&mut self, a: Address, c: Control) -> Result<()> {
        let queue = self.queued.entry(a).or_default();
        ensure!(queue.len() < 32, "too many LUCA screen changes");
        queue.push(c);
        Ok(())
    }
    pub(super) fn clear(&mut self, a: Address) {
        self.queued.remove(&a);
        self.active.remove(&a);
    }
    pub(super) fn can_save(&self) -> bool {
        self.queued.is_empty()
            && self
                .active
                .values()
                .all(|p| p.pend.is_none() && p.scale.is_none())
    }
    pub(super) fn playing(&self) -> bool {
        self.active
            .values()
            .any(|p| matches!(p.pend, Some((_, Control::Pend { turns: 1.., .. }))))
    }
    pub(super) fn draw(&mut self, now: u64, out: &mut Vec<Value>) -> Result<()> {
        for (a, list) in std::mem::take(&mut self.queued) {
            let pose = self.active.entry(a).or_default();
            for op in list {
                pose.bind(op, now);
            }
            pose.sample(a, now, false, out)?;
        }
        Ok(())
    }
    pub(super) fn advance(&mut self, now: u64, skip: bool, out: &mut Vec<Value>) -> Result<()> {
        for (&a, pose) in &mut self.active {
            if pose.pend.is_some() || pose.scale.is_some() || pose.spin.is_some() {
                pose.sample(a, now, skip, out)?;
            }
        }
        Ok(())
    }
}
