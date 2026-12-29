//! Device-independent pointer displacement in explicit owner-supplied ticks.
use crate::{Error, Result};
/// Incremental float32 interpolation with a per-axis one-step snap window.
/// A caller advances it only at its admitted input boundary; it samples no
/// clock, owns no OS pointer, and emits logical coordinates for a host to apply.
#[derive(Clone, Debug, PartialEq)]
pub struct SteppedPointerMotion {
    position: [f32; 2],
    target: [f32; 2],
    increment: [f32; 2],
    remaining: u32,
}
impl SteppedPointerMotion {
    pub fn new(start: [i32; 2], target: [i32; 2], steps: u16) -> Result<Self> {
        Self::with_ticks(start, target, steps.into())
    }

    /// The shared UI accepts longer motions than the u16 script API.
    pub fn with_ticks(start: [i32; 2], target: [i32; 2], steps: u32) -> Result<Self> {
        if steps == 0
            || start
                .iter()
                .chain(&target)
                .any(|v| v.unsigned_abs() > 1_000_000)
        {
            return Err(Error::Invalid("stepped pointer motion domain"));
        }
        let position = start.map(|v| v as f32);
        let target = target.map(|v| v as f32);
        Ok(Self {
            position,
            target,
            increment: core::array::from_fn(|axis| (target[axis] - position[axis]) / steps as f32),
            // After N-1 ticks we are exactly one step from the target. Use
            // the tick count for this boundary: repeated f32 additions may
            // miss it by a few ULPs or stall on sub-pixel increments.
            remaining: (steps - 1).max(1),
        })
    }
    pub fn active(&self) -> bool {
        self.remaining != 0
    }
    pub fn advance(&mut self) -> Option<[i32; 2]> {
        if !self.active() {
            return None;
        }
        self.remaining -= 1;
        for axis in 0..2 {
            let delta = self.increment[axis];
            self.position[axis] += delta;
            let distance = self.target[axis] - self.position[axis];
            if self.remaining == 0
                || distance.abs() <= delta.abs()
                || distance.signum() != delta.signum()
            {
                self.position[axis] = self.target[axis];
                self.increment[axis] = 0.0;
            }
        }
        if self.position == self.target {
            self.remaining = 0;
        }
        Some(self.position.map(|v| v as i32))
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn each_owner_tick_adds_float_delta_and_snaps_within_one_step() {
        let mut motion = SteppedPointerMotion::new([0, 100], [100, 0], 10).unwrap();
        assert_eq!(motion.advance(), Some([10, 90]));
        for _ in 0..7 {
            motion.advance();
        }
        assert!(motion.active());
        assert_eq!(motion.advance(), Some([100, 0]));
        assert!(!motion.active());
        assert_eq!(motion.advance(), None);
    }
    #[test]
    fn last_step_is_exact_in_both_directions_even_for_sub_ulp_increments() {
        let mut motion = SteppedPointerMotion::new([10, -10], [0, 0], 3).unwrap();
        assert_eq!(motion.advance(), Some([6, -6]));
        assert_eq!(motion.advance(), Some([0, 0]));
        assert_eq!(motion.advance(), None);
        let mut tiny = SteppedPointerMotion::new([999_999, 0], [1_000_000, 0], 100).unwrap();
        for _ in 0..98 {
            assert!(tiny.advance().is_some());
        }
        assert!(tiny.active());
        assert_eq!(tiny.advance(), Some([1_000_000, 0]));
        assert!(!tiny.active());
        for n in [1, 2] {
            let mut once = SteppedPointerMotion::new([1, 2], [4, 8], n).unwrap();
            assert_eq!(once.advance(), Some([4, 8]));
            assert_eq!(once.advance(), None);
        }
    }

    #[test]
    fn signed_fractional_steps_truncate_coordinates_and_zero_axes_finish() {
        let mut motion = SteppedPointerMotion::new([-10, 7], [0, 7], 3).unwrap();
        assert_eq!(motion.advance(), Some([-6, 7]));
        assert_eq!(motion.advance(), Some([0, 7]));
        assert!(!motion.active());
        assert!(SteppedPointerMotion::new([0; 2], [0; 2], 0).is_err());
        let mut stationary = SteppedPointerMotion::new([2; 2], [2; 2], 10).unwrap();
        assert_eq!(stationary.advance(), Some([2; 2]));
        assert!(!stationary.active());
    }
}
