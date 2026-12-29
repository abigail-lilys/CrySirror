// SPDX-License-Identifier: MPL-2.0
//! Damped angular pendulums driven by weighted, normalised inputs (the
//! `crysirror-puppet` rig format's `physics` entries). Semi-implicit Euler
//! in f32; the state is `[angle degrees, angular velocity]`.

/// `[angle, angular velocity]`, the saved state of one pendulum.
pub type PendulumState = [f32; 2];

/// The angle a pendulum pulls towards: the summed normalised input,
/// saturated to -1..1, times `max_angle`.
pub fn target(input: f32, max_angle: f32) -> f32 {
    input.clamp(-1., 1.) * max_angle
}

/// One step of `h` seconds towards `target` with `stiffness` (1/s²) and
/// `damping` (1/s).
pub fn step(state: PendulumState, target: f32, stiffness: f32, damping: f32, h: f32) -> PendulumState {
    let [a, v] = state;
    let acc = stiffness * (target - a) - damping * v;
    let v = v + acc * h;
    [a + v * h, v]
}

/// The pendulum's output in -1..1 (`angle / max_angle`, saturated).
pub fn unit_output(state: PendulumState, max_angle: f32) -> f32 {
    (state[0] / max_angle).clamp(-1., 1.)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn swings_past_and_settles_on_the_target() {
        let mut s = [0., 0.];
        let mut peak = 0f32;
        for _ in 0..1200 {
            s = step(s, target(2., 30.), 60., 6., 1. / 120.);
            peak = peak.max(s[0]);
        }
        assert!(peak > 30.);
        assert!((s[0] - 30.).abs() < 0.05);
        assert_eq!(unit_output([45., 0.], 30.), 1.);
    }
}
