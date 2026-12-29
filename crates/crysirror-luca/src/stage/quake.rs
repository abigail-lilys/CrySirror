// SPDX-License-Identifier: MPL-2.0
//! Harmonia Win64 0x199780, 0x150B50 and 0x14FD60.
//! A screen-plane shake moves the scene without moving the text window.
use super::*;
use crysirror_scene::animation::{ScalarOscillator, SignalFade, Waveform};

pub(super) const PLANE: u32 = 0x4c55_0500;

#[derive(Clone)]
pub(super) struct Quake {
    phase: u64,
    signal: ScalarOscillator,
    start_ms: u64,
    full_ticks: u64,
    pub(super) plane: u8,
    pub(super) paired: bool,
    horizontal: bool,
    amplitude: f32,
    stop_on_skip: bool,
}
impl Quake {
    pub(super) fn parse(data: &[u8]) -> Result<Self> {
        // Both the displacement and optional controller gain use binary16.
        let (base, motor) = match data {
            [body @ .., a, b] if data.len() == 12 => {
                (body, half::f16::from_le_bytes([*a, *b]).to_f32())
            }
            _ => (data, 0.),
        };
        let &[
            255,
            plane @ 0..=2,
            wave @ (1 | 101),
            lo,
            hi,
            a,
            b,
            axis @ (0 | 2),
            hold,
            tail @ (0 | 2),
        ] = base
        else {
            bail!("unsupported LUCA QUAKE layout")
        };
        let amplitude = half::f16::from_le_bytes([a, b]).to_f32() * 0.5;
        let frames = u16::from_le_bytes([lo, hi]);
        ensure!(
            frames > 0
                && frames <= i16::MAX as u16
                && (hold != 0 || tail != 0)
                && (0.0..=1024.).contains(&amplitude)
                && motor.is_finite()
                && motor >= 0.,
            "invalid LUCA QUAKE parameters"
        );
        // 0x14FD60 truncates phase to script ticks before sampling.
        let period_ms = u64::from(frames);
        let full_ticks = period_ms * u64::from(hold);
        let signal = ScalarOscillator {
            waveform: Waveform::Sine,
            absolute: false,
            period_ms,
            duration_ms: u64::from(tail) * period_ms,
            delay_ms: 0,
            sustained: false,
            fade: SignalFade::Out,
            seed: 0,
        };
        signal.validate()?;
        Ok(Self {
            phase: 0,
            signal,
            start_ms: 0,
            full_ticks,
            plane,
            paired: false,
            horizontal: axis == 2,
            amplitude,
            stop_on_skip: wave == 101,
        })
    }
    // Win32 0x4903A0 passes tenths of a pixel to 0x46ADC0.
    // 0x46A950 decrements the hold and twice the tail in half cycles.
    // Both observed mode bytes use the shared triangular approximation.
    pub(super) fn sg(data: &[u8]) -> Result<(Address, Option<Self>)> {
        let &[group, index, _, lo, hi, a, b, axis, hold, tail] = data else {
            bail!("short SG_QUAKE")
        };
        let target = if group == 255 {
            Address::screen(index)
        } else {
            Address::new(group as i8, index as i8)?
        };
        let period = u64::from(u16::from_le_bytes([lo, hi]));
        if period == 0 {
            return Ok((target, None));
        }
        let full_ticks = (period / 2) * (u64::from(hold) + 2 * u64::from(tail));
        let signal = ScalarOscillator {
            waveform: Waveform::Triangle,
            absolute: false,
            period_ms: period,
            duration_ms: 0,
            delay_ms: 0,
            sustained: true,
            fade: SignalFade::None,
            seed: 0,
        };
        signal.validate()?;
        Ok((
            target,
            Some(Self {
                signal,
                start_ms: 0,
                full_ticks,
                phase: 1,
                plane: 0,
                paired: false,
                horizontal: axis == 2,
                amplitude: f32::from(i16::from_le_bytes([a, b])) * 0.075,
                stop_on_skip: true,
            }),
        ))
    }

    pub(super) fn offset(&self, tick: u64) -> Result<Option<[f32; 2]>> {
        Ok(self
            .sample_tick(tick)?
            .map(|v| if self.horizontal { [-v, 0.] } else { [0., v] }))
    }

    // The paired screen command in this profile moves both native
    // planes identically. Apply that displacement only once to the scene.
    pub(super) fn affects(&self, plane: u8) -> bool {
        plane == self.plane || (plane == 1 && self.paired)
    }
    pub(super) fn same_motion(&self, other: &Self) -> bool {
        self.signal.period_ms == other.signal.period_ms
            && self.signal.duration_ms == other.signal.duration_ms
            && self.full_ticks == other.full_ticks
            && self.amplitude == other.amplitude
            && self.horizontal == other.horizontal
            && self.stop_on_skip == other.stop_on_skip
    }
    pub(super) fn begin(&mut self, now: u64) {
        self.start_ms = now;
    }
    pub(super) fn sample(&self, now: u64) -> Result<Option<f32>> {
        let elapsed = now.saturating_sub(self.start_ms).saturating_mul(60) / 1000;
        self.sample_tick(elapsed)
    }
    fn sample_tick(&self, elapsed: u64) -> Result<Option<f32>> {
        let value = if elapsed < self.full_ticks {
            let mut full = self.signal.clone();
            full.sustained = true;
            full.fade = SignalFade::None;
            full.sample(elapsed.saturating_add(self.phase), 0)?
        } else {
            if self.signal.sustained {
                return Ok(None);
            }
            let tail = elapsed - self.full_ticks;
            if self.signal.complete(tail) {
                return Ok(None);
            }
            self.signal.sample(tail, 0)?
        };
        Ok(Some(-self.amplitude * value))
    }
}

// Win64 0x2D9AD0 supplies the same count to both counters in 0x178FC0.
// 0x178100 decrements the first until it reaches minus the second.
pub(super) struct Zoom {
    signal: ScalarOscillator,
    start_ms: u64,
    peak: f32,
    end_tick: u64,
}
impl Zoom {
    fn parse_centered(percent: u16, frames: u16, cycles: u8) -> Result<Self> {
        ensure!(
            (100..=1600).contains(&percent) && frames > 0 && cycles > 0,
            "invalid LUCA FULLQUAKE_ZOOM"
        );
        let period = u64::from(frames);
        // Use quarter-tick units to represent the cosine phase exactly.
        let signal = ScalarOscillator {
            waveform: Waveform::Sine,
            absolute: false,
            period_ms: period * 4,
            duration_ms: 0,
            delay_ms: 0,
            sustained: true,
            fade: SignalFade::None,
            seed: 0,
        };
        signal.validate()?;
        Ok(Self {
            signal,
            start_ms: 0,
            peak: f32::from(percent) / 100.,
            end_tick: period * 2 * u64::from(cycles),
        })
    }
    pub(super) fn parse(data: &[u8]) -> Result<Self> {
        let &[a, b, c, d, 0, cycles, 0xc0, 3, 0x1c, 2, ref motor @ ..] = data else {
            bail!("unsupported LUCA FULLQUAKE_ZOOM layout")
        };
        ensure!(
            matches!(motor, [0, 0, 0, 0] | [0, 0, 0 | 128, 63]),
            "unsupported LUCA FULLQUAKE_ZOOM feedback"
        );
        Self::parse_centered(
            u16::from_le_bytes([a, b]),
            u16::from_le_bytes([c, d]),
            cycles,
        )
    }
    fn sample(&self, now: u64) -> Result<Option<f32>> {
        let tick = now.saturating_sub(self.start_ms).saturating_mul(60) / 1000;
        if tick >= self.end_tick {
            return Ok(None);
        }
        let wave = self
            .signal
            .sample(4 * tick + 3 * (self.signal.period_ms / 4), 0)?;
        Ok(Some(1. + (self.peak - 1.) * (0.5 + 0.5 * wave)))
    }
}

pub(super) fn parent(address: Address, active: bool) -> Value {
    json!({"op":"set_parent","id":address.id(),"parent":active.then_some(PLANE)})
}

impl Stage {
    pub(super) fn plane_active(&self) -> bool {
        self.quake.is_some() || self.zoom.is_some()
    }
    pub(super) fn attach_plane(&self, commands: &mut Vec<Value>) {
        commands.push(
            json!({"op":"put","layer":{"id":PLANE,"rect":[0,0,1920,1080],
            "paint":{"kind":"solid","color":[0,0,0,0]}}}),
        );
        commands.extend(
            self.live
                .iter()
                .filter(|(_, p)| p.plane == 0)
                .map(|(a, _)| parent(*a, true)),
        );
    }
    // SG_QUAKE is immediate, including when MESSAGE follows without DRAW.
    pub(super) fn start_sg(
        &mut self,
        host: &mut dyn HostServices,
        target: Address,
        mut quake: Option<Quake>,
    ) -> Result<()> {
        if let Some(q) = &mut quake {
            if self.fast_forward {
                return Ok(());
            }
            q.begin(self.now);
        }
        if target == Address::screen(9) {
            self.caption_quake = quake;
        } else if target == Address::screen(0) {
            if quake.is_none() {
                return self.end_quake(host);
            }
            let mut commands = Vec::new();
            if !self.plane_active() {
                self.attach_plane(&mut commands);
            }
            self.quake = quake;
            self.sample_plane(host, self.now, &mut commands)?;
            self.send(host, commands)?;
        } else {
            ensure!(self.live.contains_key(&target), "SG_QUAKE on absent slot");
            let rect = if let Some(old) = self.shakes.get(&target) {
                old.rect
            } else {
                let spec: crysirror_scene::layer::LayerSpec = serde_json::from_slice(
                    &host.query_engine(self.client, EngineQuery::Layer(target.id()))?,
                )?;
                spec.rect
            };
            let mut commands = Vec::new();
            if let Some(q) = quake {
                let active = shake::Active {
                    track: shake::Shake::Sg(q),
                    rect,
                    start: self.now,
                };
                active.advance(target, self.now, false, &mut commands)?;
                self.shakes.insert(target, active);
            } else if self.shakes.remove(&target).is_some() {
                commands.push(json!({"op":"set_rect","id":target.id(),"rect":rect}));
            }
            self.send(host, commands)?;
        }
        Ok(())
    }
    pub(crate) fn caption_offset(&mut self) -> Result<Option<[f32; 2]>> {
        let Some(q) = &self.caption_quake else {
            return Ok(None);
        };
        let tick = self.now.saturating_sub(q.start_ms).saturating_mul(60) / 1000;
        if !self.fast_forward
            && let Some(value) = q.offset(tick)?
        {
            return Ok(Some(value));
        }
        self.caption_quake = None;
        Ok(None)
    }

    pub(super) fn start_zoom(&mut self, host: &mut dyn HostServices, mut zoom: Zoom) -> Result<()> {
        ensure!(
            !self
                .quake
                .as_ref()
                .is_some_and(|q| q.paired || q.plane != 0),
            "LUCA zoom during paired QUAKE"
        );
        if !self.plane_active() {
            let mut commands = Vec::new();
            self.attach_plane(&mut commands);
            self.send(host, commands)?;
        }
        zoom.start_ms = self.now;
        self.zoom = Some(zoom);
        Ok(())
    }
    pub(super) fn sample_plane(
        &mut self,
        host: &mut dyn HostServices,
        now: u64,
        commands: &mut Vec<Value>,
    ) -> Result<()> {
        if !self.plane_active() {
            return Ok(());
        }
        let shift = self
            .quake
            .as_ref()
            .filter(|q| !q.stop_on_skip || !self.fast_forward)
            .map(|q| q.sample(now))
            .transpose()?
            .flatten();
        let scale = self
            .zoom
            .as_ref()
            .filter(|_| !self.fast_forward)
            .map(|z| z.sample(now))
            .transpose()?
            .flatten();
        if shift.is_none() && scale.is_none() {
            return self.end_quake(host);
        }
        if shift.is_none() {
            self.quake = None
        }
        if scale.is_none() {
            self.zoom = None
        }
        let scale = scale.unwrap_or(1.);
        let displacement = shift.unwrap_or(0.);
        let (x, y) = if self.quake.as_ref().is_some_and(|q| q.horizontal) {
            (-displacement, 0.)
        } else {
            (0., displacement)
        };
        commands.push(json!({"op":"set_rect","id":PLANE,"rect":[x,y,1920,1080]}));
        commands.push(json!({"op":"set_transform","id":PLANE,"transform":{"pivot_x":960.,"pivot_y":540.,"scale_x":scale,"scale_y":scale}}));
        Ok(())
    }
    pub(super) fn end_quake(&mut self, host: &mut dyn HostServices) -> Result<()> {
        self.queued_quake = None;
        if self.plane_active() {
            let mut commands: Vec<_> = self
                .live
                .iter()
                .filter(|(_, p)| {
                    !p.screen_child()
                        && self
                            .quake
                            .as_ref()
                            .map_or(p.plane == 0, |q| q.affects(p.plane))
                })
                .map(|(a, _)| parent(*a, false))
                .collect();
            commands.push(json!({"op":"remove","id":PLANE}));
            self.send(host, commands)?;
            self.quake = None;
            self.zoom = None;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn centered_zoom_reaches_peak_and_releases() -> Result<()> {
        let mut spec = [164, 0, 18, 0, 0, 3, 192, 3, 28, 2, 0, 0, 0, 0];
        let zoom = Zoom::parse(&spec)?;
        assert_eq!(zoom.sample(0)?, Some(1.));
        assert_eq!(zoom.sample(150)?, Some(1.64));
        assert_eq!(zoom.sample(300)?, Some(1.));
        assert_eq!(zoom.sample(1650)?, Some(1.64));
        assert_eq!(zoom.sample(1800)?, None);
        spec[6] = 0;
        assert!(Zoom::parse(&spec).is_err());
        Ok(())
    }
    #[test]
    fn win32_slot_uses_signed_tenths_and_half_cycle_counts() -> Result<()> {
        let mut spec = [1, 0, 1, 12, 0, 0, 0, 2, 1, 1];
        for amount in [-200i16, 200] {
            spec[5..7].copy_from_slice(&amount.to_le_bytes());
            let (a, q) = Quake::sg(&spec)?;
            assert_eq!(a, Address::new(1, 0)?);
            let q = q.unwrap();
            let peak = f32::from(amount) * 0.075;
            assert_eq!(q.offset(2)?, Some([peak, 0.]));
            assert_eq!(q.offset(8)?, Some([-peak, 0.]));
            assert!(q.offset(17)?.is_some());
            assert!(q.offset(18)?.is_none());
        }
        assert!(Quake::sg(&[255, 0, 1, 0, 0, 0, 0, 0, 0, 0])?.1.is_none());
        Ok(())
    }
    #[test]
    fn full_cycles_precede_the_two_cycle_decay() -> Result<()> {
        let mut spec = [255, 0, 1, 48, 0, 0, 0x50, 0, 4, 2];
        let mut quake = Quake::parse(&spec)?;
        quake.begin(200);
        assert_eq!(quake.sample(400)?, Some(-16.));
        assert_eq!(quake.sample(800)?, Some(16.));
        assert_eq!(quake.sample(3600)?, Some(-14.));
        assert_eq!(quake.sample(5000)?, None);
        spec[8] = 0;
        assert_eq!(Quake::parse(&spec)?.sample(200)?, Some(-14.));
        spec[0] = 3;
        assert!(Quake::parse(&spec).is_err());
        Ok(())
    }
}
