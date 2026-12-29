// SPDX-License-Identifier: MPL-2.0
//! VFX Graph BurstSpawner / PeriodicBurstSpawner.
//! https://docs.unity3d.com/Packages/com.unity.visualeffectgraph@10.7/manual/Block-Burst.html
use super::*;

pub(super) struct Burst {
    count: i64,
    delay: i64,
    periodic: bool,
}

#[derive(Default)]
pub(super) struct Timer {
    next: Option<f32>,
}

impl Timer {
    fn tick(
        &mut self,
        state: &mut State,
        periodic: bool,
        mut sample: impl FnMut(bool) -> R<f32>,
    ) -> R<()> {
        if state.new_loop {
            self.next = Some(sample(true)?);
        }
        let Some(next) = self.next else { return Ok(()) };
        // The delay restarts with the active portion of every loop.
        if state.phase != 2 || state.phase_time < f64::from(next) {
            return Ok(());
        }
        // At most one burst per spawner update, even for zero delay. Advance
        // relative to the scheduled instant, not the end of the current frame.
        self.next = if periodic {
            Some(next + sample(true)?)
        } else {
            None
        };
        state.spawn += sample(false)?;
        Ok(())
    }
}

impl Burst {
    pub(super) fn compile(task: &Fields) -> R<Self> {
        let input = |key| {
            population::binding(task, "values", key)
                .filter(|&i| i >= 0)
                .ok_or_else(|| host(format!("missing VFX burst {key} expression")))
        };
        Ok(Self {
            count: input("Count")?,
            delay: input("Delay")?,
            periodic: task.int("type") == Some(0x10000002),
        })
    }

    pub(super) fn update(
        &self,
        e: &Engine,
        vm: &mut Runtime,
        id: i32,
        lane: &mut Lane,
        index: usize,
    ) -> R<()> {
        let asset = lane
            .event
            .asset
            .ok_or_else(|| host("missing VFX task asset"))?;
        lane.bursts
            .entry(index)
            .or_default()
            .tick(&mut lane.state, self.periodic, |delay| {
                let expr = if delay { self.delay } else { self.count };
                let range = props::with_fields(e, asset, |f, _| {
                    let sheet = f
                        .fields("m_Infos")?
                        .fields("m_PropertySheet")?
                        .fields("m_Vector2f")?;
                    Some(
                        records(sheet, "m_Array").any(|v| v.int("m_ExpressionIndex") == Some(expr)),
                    )
                })?
                .unwrap_or(false);
                let field = if range { "m_Vector2f" } else { "m_Float" };
                let (raw, _) = expression_at(e, vm, asset, id, expr, field)?;
                let value = if range {
                    let v = props::floats(Some(&raw), 2)
                        .filter(|v| v.len() == 2)
                        .ok_or_else(|| host("invalid VFX burst range"))?;
                    let t = crate::native::bind::runtime::unit(&mut lane.random);
                    v[0] + (v[1] - v[0]) * t
                } else {
                    props::num(Some(&raw)).ok_or_else(|| host("invalid VFX burst value"))? as f32
                };
                if !value.is_finite() {
                    return Err(host("non-finite VFX burst value"));
                }
                Ok(value)
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn single_burst_rearms_per_loop_and_adds_to_fraction() {
        let mut t = Timer::default();
        let mut state = State {
            phase: 2,
            new_loop: true,
            spawn: 0.25,
            ..Default::default()
        };
        let mut samples = vec![];
        for (new_loop, time, count) in [
            (true, 0.1, 0.25),
            (false, 0.5, 2.25),
            (false, 0.7, 2.25),
            (true, 0.1, 2.25),
            (false, 0.5, 4.25),
        ] {
            state.new_loop = new_loop;
            state.phase_time = time;
            state.total += 0.3;
            t.tick(&mut state, false, |delay| {
                samples.push(delay);
                Ok(if delay { 0.5 } else { 2. })
            })
            .unwrap();
            assert_eq!(state.spawn, count);
        }
        assert_eq!(samples, [true, false, true, false]);
    }

    #[test]
    fn periodic_burst_resamples_delay_and_does_not_spin() {
        let mut t = Timer::default();
        let mut s = State {
            phase: 2,
            new_loop: true,
            phase_time: 1.,
            ..Default::default()
        };
        let mut delays = [0.25, 0.5, 0.0].into_iter();
        for count in [3., 6.] {
            t.tick(&mut s, true, |delay| {
                Ok(if delay { delays.next().unwrap() } else { 3. })
            })
            .unwrap();
            s.new_loop = false;
            assert_eq!(s.spawn, count);
            assert_eq!(t.next, Some(0.75));
        }
        s.phase = 0;
        t.tick(&mut s, true, |_| panic!("inactive burst sampled"))
            .unwrap();
    }
}
