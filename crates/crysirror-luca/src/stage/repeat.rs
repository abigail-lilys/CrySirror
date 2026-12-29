// SPDX-License-Identifier: MPL-2.0
//! Non-blocking picture effects: CUSTOMMOVE (0x2DAC60, 0x2DAB30)
//! and MCFADE (0x197280, 0x109640, 0x116B50).
use super::*;
use crysirror_core::random::Mt19937;
use crysirror_scene::animation::{ScalarTween, sample_integer_line};

#[derive(Clone, Copy)]
pub(super) enum Pattern {
    Arc {
        frames: u16,
        angles: [i16; 2],
        radii: [f32; 2],
        pause: u16,
    },
    Raster {
        power: i16,
        half_wave: i16,
        period: u16,
    },
    Shake {
        frames: u16,
        count: u16,
        amplitude: [i16; 2],
        pause: u16,
        wave: u8,
    },
    Drift,
    Vertical,
    Movement {
        frames: u16,
        y: f32,
    },
    Opacity {
        period: u16,
        low: u8,
        high: u8,
        pause: u16,
    },
}
impl Pattern {
    pub(super) fn is_raster(self) -> bool {
        matches!(self, Self::Raster { .. })
    }
    pub(super) fn moves(self) -> bool {
        matches!(
            self,
            Self::Movement { .. } | Self::Arc { .. } | Self::Shake { .. }
        )
    }
    pub(super) fn native(op: u8, data: &[u8]) -> Result<(Address, Self)> {
        let &[g, i, ref args @ ..] = data else {
            bail!("missing LUCA motion target")
        };
        let addr = Address::new(g as i8, i as i8)?;
        let mut args = args;
        let word = crate::script::word;
        let pattern = match op {
            0x44 => {
                let frames = word(&mut args)?;
                let angles = [word(&mut args)? as i16, word(&mut args)? as i16];
                let mut radii = [0.; 2];
                for r in &mut radii {
                    *r = f32::from_le_bytes(
                        args.split_off(..4)
                            .context("short MCARC radius")?
                            .try_into()?,
                    );
                }
                let pause = if args.is_empty() { 0 } else { word(&mut args)? };
                Self::Arc {
                    frames,
                    angles,
                    radii,
                    pause,
                }
            }
            0x46 => {
                let frames = word(&mut args)?;
                let count = word(&mut args)?;
                let amplitude = [word(&mut args)? as i16, word(&mut args)? as i16];
                let pause = if args.is_empty() { 0 } else { word(&mut args)? };
                if !args.is_empty() {
                    ensure!(word(&mut args)? == 0, "unsupported LUCA MCSHAKE motor");
                }
                let wave = if let Some((&v, rest)) = args.split_first() {
                    args = rest;
                    v
                } else {
                    0
                };
                Self::Shake {
                    frames,
                    count,
                    amplitude,
                    pause,
                    wave,
                }
            }
            0x51 => {
                ensure!(word(&mut args)? == 1, "unsupported LUCA RASTER mode");
                Self::Raster {
                    power: word(&mut args)? as i16,
                    half_wave: word(&mut args)? as i16,
                    period: word(&mut args)?,
                }
            }
            _ => bail!("unknown LUCA repeat"),
        };
        ensure!(args.is_empty(), "trailing LUCA motion arguments");
        pattern.validate()?;
        Ok((addr, pattern))
    }
    fn validate(self) -> Result<()> {
        match self {
            Self::Arc {
                frames,
                radii,
                pause,
                ..
            } => ensure!(
                (1..32768).contains(&frames)
                    && pause < 32768
                    && radii.iter().all(|r| r.abs() < 32760. && r.fract() == 0.),
                "unsupported LUCA MCARC parameters"
            ),
            Self::Shake {
                frames,
                count,
                pause,
                wave,
                ..
            } => ensure!(
                (1..32768).contains(&frames) && count <= frames && pause < 32768 && wave <= 5,
                "unsupported LUCA MCSHAKE parameters"
            ),
            Self::Raster {
                power,
                half_wave,
                period,
            } => ensure!(
                (1..32768).contains(&period) && half_wave > 0 && power.unsigned_abs() <= 4096,
                "invalid LUCA RASTER parameters"
            ),
            _ => {}
        }
        Ok(())
    }
    pub(super) fn movement(data: &[u8]) -> Result<(Address, Self)> {
        let &[g, i, lo, hi, 0, 0, 0, 0, 0, 0, a, b, c, d] = data else {
            bail!("unsupported LUCA MCMOVE layout")
        };
        let frames = i16::from_le_bytes([lo, hi]);
        let y = f32::from_le_bytes([a, b, c, d]);
        ensure!(
            frames > 0 && y.abs() < 32760.,
            "invalid LUCA MCMOVE timing or coordinate"
        );
        Ok((
            Address::new(g as i8, i as i8)?,
            Self::Movement {
                frames: frames as u16,
                y,
            },
        ))
    }
    pub(super) fn opacity(data: &[u8]) -> Result<(Address, Self)> {
        let &[g, i, a, b, low, high, c, d] = data else {
            bail!("unsupported LUCA MCFADE layout")
        };
        let period = u16::from_le_bytes([a, b]);
        let pause = u16::from_le_bytes([c, d]);
        ensure!(
            (2..=32766).contains(&period) && period % 2 == 0 && pause <= 32767,
            "invalid LUCA MCFADE timing"
        );
        Ok((
            Address::new(g as i8, i as i8)?,
            Self::Opacity {
                period,
                low,
                high,
                pause,
            },
        ))
    }
    // 0x196650 and 0x197280 select the first free 24-byte
    // motion channel. The two callbacks use different float slots.
    pub(super) fn saved(row: &[u8; 140]) -> Result<Option<Self>> {
        // CUSTOMMOVE uses a separate signed word (0x2D9F60) and
        // argument (0x192557). Load at 0x1F8856 runs the callback anew.
        ensure!(
            row[85..92] == [0; 7],
            "unsupported LUCA CUSTOMMOVE parameters"
        );
        if row[84] != 0 {
            ensure!(row[..48] == [0; 48], "overlapping LUCA picture cycles");
            return Ok(Some(match row[84] {
                2 => Self::Vertical,
                3 => Self::Drift,
                _ => bail!("unsupported saved LUCA CUSTOMMOVE"),
            }));
        }
        if row[..48] == [0; 48] {
            return Ok(None);
        }
        let f = |at: usize| f32::from_le_bytes(row[at..at + 4].try_into().unwrap());
        let frames = u16::from_le_bytes([row[10], row[11]]);
        let pattern = match u16::from_le_bytes([row[8], row[9]]) {
            1 if (1..=32767).contains(&frames) && f(4).abs() < 32760. => {
                Self::Movement { frames, y: f(4) }
            }
            3 => Self::Arc {
                frames,
                angles: [f(12) as i16, f(16) as i16],
                radii: [f(0), f(4)],
                pause: u16::from_le_bytes([row[20], row[21]]),
            },
            n if n & 15 == 7 && n >> 4 <= 5 => Self::Shake {
                frames,
                count: f(12) as u16,
                amplitude: [f(0) as i16, f(4) as i16],
                pause: f(16) as u16,
                wave: (n >> 4) as u8,
            },
            11 if f(0) == 1. => Self::Raster {
                power: f(12) as i16,
                half_wave: frames as i16,
                period: f(16) as u16,
            },
            8 if (2..=32766).contains(&frames) && frames % 2 == 0 && f(0) <= 32767. => {
                Self::Opacity {
                    period: frames,
                    low: f(12) as u8,
                    high: f(16) as u8,
                    pause: f(0) as u16,
                }
            }
            _ => bail!("unsupported LUCA saved picture cycle"),
        };
        pattern.validate()?;
        // Also reject fractional integer fields, nonzero mode, an active
        // second channel and unrecognized parameters.
        ensure!(
            pattern.fields() == row[..48],
            "unsupported LUCA saved cycle parameters"
        );
        Ok(Some(pattern))
    }
    fn fields(self) -> [u8; 48] {
        fn fields(row: &mut [u8; 48], kind: u8, frames: u16, p: [f32; 2], q: [f32; 2]) {
            row[8] = kind;
            row[10..12].copy_from_slice(&frames.to_le_bytes());
            for (at, n) in [0, 4, 12, 16].into_iter().zip(p.into_iter().chain(q)) {
                row[at..at + 4].copy_from_slice(&n.to_le_bytes());
            }
        }
        let mut row = [0; 48];
        match self {
            Self::Movement { frames, y } => {
                row[4..8].copy_from_slice(&y.to_le_bytes());
                row[8] = 1;
                row[10..12].copy_from_slice(&frames.to_le_bytes());
            }
            Self::Opacity {
                period,
                low,
                high,
                pause,
            } => {
                row[..4].copy_from_slice(&f32::from(pause).to_le_bytes());
                row[8] = 8;
                row[10..12].copy_from_slice(&period.to_le_bytes());
                row[12..16].copy_from_slice(&f32::from(low).to_le_bytes());
                row[16..20].copy_from_slice(&f32::from(high).to_le_bytes());
            }
            Self::Arc {
                frames,
                angles,
                radii,
                pause,
            } => {
                fields(&mut row, 3, frames, radii, angles.map(f32::from));
                row[20..22].copy_from_slice(&pause.to_le_bytes());
            }
            Self::Shake {
                frames,
                count,
                amplitude,
                pause,
                wave,
            } => fields(
                &mut row,
                7 | (wave << 4),
                frames,
                amplitude.map(f32::from),
                [count, pause].map(f32::from),
            ),
            Self::Raster {
                power,
                half_wave,
                period,
            } => fields(
                &mut row,
                11,
                half_wave as u16,
                [1., 0.],
                [f32::from(power), f32::from(period)],
            ),
            Self::Drift | Self::Vertical => {}
        }
        row
    }
    pub(super) fn start(
        self,
        now: u64,
        rect: [f32; 4],
        transform: crysirror_scene::layer::SpriteTransform,
    ) -> Repeat {
        Repeat {
            start: now,
            pattern: self,
            rect,
            pivot: [0.; 2],
            noise_scale: None,
            base_opacity: 255,
            drift: matches!(self, Self::Drift | Self::Vertical).then(|| {
                Box::new(Drift {
                    rng: Mt19937::new(5489),
                    tweens: None,
                    vertical: matches!(self, Self::Vertical).then_some(transform),
                    until: 0,
                })
            }),
        }
    }
}

#[derive(Clone)]
pub(super) struct Repeat {
    start: u64,
    pattern: Pattern,
    rect: [f32; 4],
    pivot: [f32; 2],
    noise_scale: Option<[f32; 2]>,
    base_opacity: u8,
    drift: Option<Box<Drift>>,
}

#[derive(Clone)]
struct Drift {
    rng: Mt19937,
    vertical: Option<crysirror_scene::layer::SpriteTransform>,
    tweens: Option<[ScalarTween; 2]>,
    until: u64,
}

impl Repeat {
    pub(super) fn vertical(now: u64, transform: crysirror_scene::layer::SpriteTransform) -> Self {
        Pattern::Vertical.start(now, [0.; 4], transform)
    }
    pub(super) fn bind(&mut self, pivot: [f32; 2], noise_scale: Option<[f32; 2]>, opacity: u8) {
        self.pivot = pivot;
        self.noise_scale = noise_scale;
        self.base_opacity = opacity;
    }
    pub(super) fn raster_filter(&self, now: u64) -> Option<Value> {
        let Pattern::Raster {
            power,
            half_wave,
            period,
        } = self.pattern
        else {
            return None;
        };
        // 0x1189E0 uses two temporal cycles and a quarter-period ramp.
        let t = now.saturating_sub(self.start) as f64 * 0.06 / f64::from(period);
        let amplitude = (4. * t).min(1.) as f32 * f32::from(power) / self.rect[2];
        let cycles = self.rect[3] / (2. * position(f32::from(half_wave)));
        Some(
            json!({"distortion":{"kind":"wave","amplitude":amplitude,"cycles":cycles,"phase":(2.*t).fract()}}),
        )
    }
    pub(super) fn is_vertical(&self) -> bool {
        matches!(self.pattern, Pattern::Vertical)
    }
    pub(super) fn save(&self, row: &mut [u8; 140]) {
        row[..48].copy_from_slice(&self.pattern.fields());
        match self.pattern {
            Pattern::Vertical => row[84] = 2,
            Pattern::Drift => row[84] = 3,
            Pattern::Arc { .. } | Pattern::Shake { .. } | Pattern::Raster { .. } => {}
            Pattern::Movement { .. } => {
                if let Some([x, y]) = self.noise_scale {
                    row[104..108].copy_from_slice(&x.to_le_bytes());
                    row[108..112].copy_from_slice(&y.to_le_bytes());
                }
            }
            Pattern::Opacity { .. } => row[122] = self.base_opacity,
        }
    }
    pub(super) fn origin(&self) -> Option<[f32; 4]> {
        (self.pattern.moves() || matches!(self.pattern, Pattern::Drift)).then_some(self.rect)
    }
    pub(super) fn advance(
        &mut self,
        a: Address,
        now: u64,
        commands: &mut Vec<Value>,
    ) -> Result<()> {
        let tick = now.saturating_sub(self.start).saturating_mul(60) / 1000;
        match self.pattern {
            Pattern::Opacity {
                period,
                low,
                high,
                pause,
            } => {
                let period = u64::from(period);
                let phase = tick % (period + u64::from(pause));
                let x = phase.min(period.saturating_sub(phase));
                let opacity = sample_integer_line(
                    x as i64,
                    0,
                    i64::from(low),
                    (period / 2) as i64,
                    i64::from(high),
                );
                commands.push(json!({"op":"set_opacity","id":a.id(),"opacity":opacity}));
            }
            Pattern::Movement { frames, y } => {
                // 0x11F890 installs type 20. 0x11EAF0 samples the current
                // tick before incrementing and resets after the final tick.
                let n = u64::from(frames);
                let t = tick % (n + 1);
                let mut rect = self.rect;
                let mut offset_y = 0.;
                for (axis, target) in [0., position(y)].into_iter().enumerate() {
                    let origin = [960., 540.][axis] - self.pivot[axis];
                    let start = self.rect[axis] - origin;
                    let offset = if t == n {
                        start
                    } else {
                        ScalarTween::new(start, target, 0, n, Easing::Linear)?
                            .sample(t)
                            .trunc()
                    };
                    rect[axis] = origin + offset;
                    if axis == 1 {
                        offset_y = offset;
                    }
                }
                commands.push(json!({"op":"set_rect","id":a.id(),"rect":rect}));
                if self.noise_scale.is_some() {
                    // 0x33F870 couples the task's scale to slot zero's Y.
                    let scale = 1. + (offset_y + 364.) / 11520.;
                    commands.push(json!({"op":"set_transform","id":a.id(),"transform":{"pivot_x":self.pivot[0],"pivot_y":self.pivot[1],"scale_x":scale,"scale_y":scale}}));
                }
            }
            Pattern::Arc {
                frames,
                angles,
                radii,
                pause,
            } => {
                // 0x116B50 samples relative to the starting angle and holds
                // the endpoint during the extra frames at the end of a turn.
                let n = u64::from(frames);
                let t = tick % (n + u64::from(pause));
                let [start, end] = angles.map(|v| f32::from(v).to_radians());
                let angle = ScalarTween::new(start, end, 0, n, Easing::Linear)?.sample(t.min(n));
                let mut rect = self.rect;
                rect[0] += ((angle.cos() - start.cos()) * radii[0] * 1.5).round();
                rect[1] += ((start.sin() - angle.sin()) * radii[1] * 1.5).round();
                commands.push(json!({"op":"set_rect","id":a.id(),"rect":rect}));
            }
            Pattern::Shake {
                frames,
                count,
                amplitude,
                pause,
                wave,
            } => {
                let mut rect = self.rect;
                let value = shake_sample(tick, frames, count, pause, wave)?;
                for axis in 0..2 {
                    rect[axis] += value * f32::from(amplitude[axis]) * 1.5;
                }
                commands.push(json!({"op":"set_rect","id":a.id(),"rect":rect}));
            }
            Pattern::Raster { .. } => {
                commands
                    .push(json!({"op":"set_filter","id":a.id(),"filter":self.raster_filter(now)}));
            }
            Pattern::Drift | Pattern::Vertical => {
                let motion = self.drift.as_mut().context("missing LUCA drift")?;
                let mut rect = self.rect;
                let mut offset = [0.; 2];
                if let Some([x, y]) = &motion.tweens {
                    offset = [x.sample(tick), y.sample(tick)];
                }
                if tick >= motion.until {
                    let mut next = || ((motion.rng.next_u32() % 4) as f32 - 2.) / 1.25;
                    let target = if motion.vertical.is_some() {
                        [0., (motion.rng.next_u32() % 4) as f32 - 2.]
                    } else {
                        [next(), next()]
                    };
                    let duration = u64::from(motion.rng.next_u32() % 8 + 2);
                    motion.tweens = Some([
                        ScalarTween::new(offset[0], target[0], tick, duration, Easing::Linear)?,
                        ScalarTween::new(offset[1], target[1], tick, duration, Easing::Linear)?,
                    ]);
                    motion.until = tick + duration;
                }
                if let Some(transform) = &mut motion.vertical {
                    transform.pose_offset = Some(crysirror_scene::layer::PoseOffset {
                        translation: [0., offset[1], 0.],
                        ..Default::default()
                    });
                    commands.push(json!({"op":"set_transform","id":a.id(),"transform":transform}));
                    return Ok(());
                }
                rect[0] += offset[0];
                rect[1] += offset[1];
                commands.push(json!({"op":"set_rect","id":a.id(),"rect":rect}));
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saved_cycle_rejects_unknown_channels_and_non_integer_fades() -> Result<()> {
        let mut row = [0; 140];
        row[8] = 8;
        row[10] = 60;
        row[16..20].copy_from_slice(&128f32.to_le_bytes());
        assert!(Pattern::saved(&row)?.is_some());
        row[24 + 8] = 1;
        assert!(Pattern::saved(&row).is_err());
        row[24 + 8] = 0;
        for n in [f32::NAN, -1., 128.5, 256.] {
            row[16..20].copy_from_slice(&n.to_le_bytes());
            assert!(Pattern::saved(&row).is_err());
        }
        Ok(())
    }

    #[test]
    fn saved_drift_rejects_unknown_arguments_and_overlapping_motion() -> Result<()> {
        let mut row = [0; 140];
        row[84] = 3;
        assert!(matches!(Pattern::saved(&row)?, Some(Pattern::Drift)));
        for index in [8, 32, 85, 88, 91] {
            row[index] = 1;
            assert!(Pattern::saved(&row).is_err());
            row[index] = 0;
        }
        row[84] = 1;
        assert!(Pattern::saved(&row).is_err());
        Ok(())
    }
    #[test]
    fn vertical_drift_leaves_base_pan_and_scale_alone() -> Result<()> {
        let mut active = Repeat::vertical(
            0,
            crysirror_scene::layer::SpriteTransform {
                scale_x: 1.5,
                scale_y: 1.5,
                ..Default::default()
            },
        );
        let mut displaced = false;
        for tick in 0..90u64 {
            let mut out = vec![];
            active.advance(Address(0), (1000 * tick).div_ceil(60), &mut out)?;
            assert_eq!(out.len(), 1);
            assert_eq!(out[0]["op"], "set_transform");
            let transform = &out[0]["transform"];
            assert_eq!(transform["scale_x"], 1.5);
            let xyz = &transform["pose_offset"]["translation"];
            assert_eq!(xyz[0], 0.);
            let y = xyz[1].as_f64().unwrap();
            assert!((-2.0..=1.0).contains(&y));
            displaced |= y != 0.;
        }
        assert!(displaced);
        Ok(())
    }

    #[test]
    fn movement_restores_the_origin_and_drives_the_noise_zoom() -> Result<()> {
        let mut request = [0; 14];
        request[10..].copy_from_slice(&4f32.to_le_bytes());
        assert!(Pattern::movement(&request).is_err());
        request[2] = 9;
        let (a, pattern) = Pattern::movement(&request)?;
        let mut cycle = pattern.start(0, [0., 0., 1920., 1080.], Default::default());
        cycle.bind([960., 540.], Some([1.; 2]), 255);
        for (ms, y) in [
            (0, 0.),
            (50, 2.),
            (100, 4.),
            (134, 5.),
            (150, 0.),
            (200, 1.),
        ] {
            let mut commands = vec![];
            cycle.advance(a, ms, &mut commands)?;
            assert_eq!(commands[0]["rect"][1], y);
            let transform = &commands[1]["transform"];
            let scale = 1. + (364. + y) / 11520.;
            assert!((transform["scale_y"].as_f64().unwrap() - scale).abs() < 1e-6);
            assert_eq!(transform["scale_x"], transform["scale_y"]);
        }
        Ok(())
    }

    #[test]
    fn opacity_reverses_pauses_and_restarts_at_draw_time() -> Result<()> {
        let (a, pattern) = Pattern::opacity(&[3, 0, 120, 0, 0, 64, 30, 0])?;
        let mut cycle = pattern.start(200, [0.; 4], Default::default());
        for (ms, value) in [
            (0, 0),
            (500, 32),
            (1000, 64),
            (1500, 32),
            (2000, 0),
            (2400, 0),
            (3000, 32),
        ] {
            let mut commands = Vec::new();
            cycle.advance(a, ms + 200, &mut commands)?;
            assert_eq!(
                commands,
                [json!({"op":"set_opacity", "id":a.id(), "opacity":value})]
            );
        }
        assert!(Pattern::opacity(&[0; 7]).is_err());
        assert!(Pattern::opacity(&[0; 8]).is_err());
        Ok(())
    }
}

// 0x150830 and 0x14FA90. Shapes 0–2 count half-turns, while 3–5
// repeat the positive part of the signal over twice the frame count.
pub(super) fn shake_sample(
    tick: u64,
    frames: u16,
    count: u16,
    pause: u16,
    wave: u8,
) -> Result<f32> {
    use crysirror_scene::animation::{ScalarOscillator, SignalFade, Waveform};
    let n = u64::from(frames);
    let active = if wave >= 3 { 2 * n } else { n };
    let t = tick % (active + u64::from(pause));
    let phase = if t >= active {
        0
    } else {
        t * u64::from(count.max(1)) * 4
    };
    let signal = ScalarOscillator {
        waveform: if wave % 3 == 0 {
            Waveform::Triangle
        } else {
            Waveform::Sine
        },
        absolute: wave == 3,
        period_ms: n * 8,
        duration_ms: 0,
        delay_ms: 0,
        sustained: true,
        fade: SignalFade::None,
        seed: 0,
    };
    let offset = match wave {
        2 => 2 * n,
        4 => 6 * n,
        _ => 0,
    };
    let value = signal.sample(phase + offset, 0)?;
    Ok(if wave >= 4 { 0.5 + 0.5 * value } else { value })
}

#[cfg(test)]
mod native_tests {
    use super::*;

    #[test]
    fn arc_shake_and_raster_roundtrip_the_original_fields() -> Result<()> {
        for (pattern, kind) in [
            (
                Pattern::Arc {
                    frames: 60,
                    angles: [0, 360],
                    radii: [-10., 20.],
                    pause: 5,
                },
                3,
            ),
            (
                Pattern::Shake {
                    frames: 60,
                    count: 2,
                    amplitude: [5, -4],
                    pause: 6,
                    wave: 1,
                },
                23,
            ),
            (
                Pattern::Raster {
                    power: 10,
                    half_wave: 30,
                    period: 120,
                },
                11,
            ),
        ] {
            let mut row = [0; 140];
            row[..48].copy_from_slice(&pattern.fields());
            assert_eq!(row[8], kind);
            assert_eq!(Pattern::saved(&row)?.unwrap().fields(), pattern.fields());
            row[24] = 1;
            assert!(Pattern::saved(&row).is_err());
        }
        Ok(())
    }
}
