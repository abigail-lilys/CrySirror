// SPDX-License-Identifier: MPL-2.0
//! Fixed-step integration: a frame delta split into sub-steps.

/// Sub-steps of at most `step` covering `total`, the last one shorter
/// (`crysirror-puppet` rigs: 1/120 s). Remainders up to 1e-6 are dropped.
pub fn remainder_steps(total: f32, step: f32) -> impl Iterator<Item = f32> {
    let mut remaining = total;
    std::iter::from_fn(move || {
        if remaining > 1e-6 && step > 0. {
            let h = remaining.min(step);
            remaining -= h;
            Some(h)
        } else {
            None
        }
    })
}

/// `n` equal sub-steps of at most `step` covering `total`, at least one
/// (LivLiv `Puppet::update`: `max(1, ceil(dt / step))`). Yields
/// `(index, sub_step)`.
pub fn equal_steps(total: f64, step: f64) -> impl Iterator<Item = (usize, f64)> {
    let n = ((total / step).ceil() as i64).max(1) as usize;
    let sub = total / n as f64;
    (0..n).map(move |i| (i, sub))
}

/// A fixed-tick accumulator: whole ticks out of a running time.
#[derive(Clone, Copy, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Ticks {
    pub carry: f64,
}
impl Ticks {
    /// Adds `dt` and returns the whole ticks of `tick` it completes.
    pub fn advance(&mut self, dt: f64, tick: f64) -> u32 {
        if !(dt > 0.) || !(tick > 0.) {
            return 0;
        }
        self.carry += dt;
        let n = (self.carry / tick).floor();
        self.carry -= n * tick;
        n.min(f64::from(u32::MAX)) as u32
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn remainder_steps_end_with_the_short_step() {
        let v: Vec<f32> = remainder_steps(0.02, 1. / 120.).collect();
        assert_eq!(v.len(), 3);
        assert!((v.iter().sum::<f32>() - 0.02).abs() < 1e-6);
        assert!(remainder_steps(0., 0.01).next().is_none());
    }
    #[test]
    fn equal_steps_cover_the_delta() {
        let v: Vec<_> = equal_steps(0.02, 1. / 120.).collect();
        assert_eq!(v.len(), 3);
        assert_eq!(equal_steps(0., 1. / 120.).count(), 1);
    }
    #[test]
    fn ticks_carry_the_remainder() {
        let mut t = Ticks::default();
        assert_eq!(t.advance(0.025, 0.01), 2);
        assert_eq!(t.advance(0.006, 0.01), 1);
    }
}
