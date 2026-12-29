// SPDX-License-Identifier: MPL-2.0
//! E-mote physics controls: `EPBustControl` (a damped spring bob),
//! `EPPendControl` (a two-segment pendulum with a bend oscillator, used by
//! hair and parts controls) and `EPWindControl` (travelling wind pulses).
//! Recovered from the E-mote driver DLL as the eluna player
//! (`crysirror-codec-emote`) runs it; the function names in comments are
//! that DLL's. f32 throughout, in the driver's operation order. Time is in
//! SDK ticks; each delta is subdivided at 1.1 ticks while the anchor is
//! interpolated from its previous position.
use serde::{Deserialize, Serialize};

/// Largest controller sub-step: a 17 ms update advances once, a 24 ms one
/// uses 1.1 + 0.34 ticks.
pub const MAX_SUBSTEP_TICKS: f32 = 1.1;
/// Deltas at or below this do not step.
pub const EPSILON_TICKS: f32 = 0.00000011920929;
const PEND_BEND_POWER_STEP: f32 = 0.03125;
const PEND_BEND_TRIGGER_VALUE: f32 = 28.0;
const TAU: f32 = std::f32::consts::PI * 2.0;

/// One `EPWindControl` pulse.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
pub struct WindPulse {
    pub active: bool,
    pub position: f32,
    pub power: f32,
}

/// `EPWindControl`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WindState {
    pub start: f32,
    pub goal: f32,
    /// Positive API speed. The native EPWindControl stores direction
    /// separately by applying sign(goal-start) to this value.
    pub speed: f32,
    pub pow_min: f32,
    pub pow_max: f32,
    pub elapsed_ticks: f32,
    /// Native +28 accumulator. EPWindControl attempts one pulse spawn each
    /// time this crosses zero, then subtracts exactly one tick.
    pub spawn_accumulator: f32,
    pub signed_speed: f32,
    /// Recovered EPWindControl storage: 128 entries of {active,pos,power}.
    #[serde(with = "pulses")]
    pub pulses: [WindPulse; 128],
}

mod pulses {
    use super::WindPulse;
    use serde::{Deserialize, Deserializer, Serialize, Serializer, de::Error};
    pub fn serialize<S: Serializer>(v: &[WindPulse; 128], s: S) -> Result<S::Ok, S::Error> {
        v.as_slice().serialize(s)
    }
    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<[WindPulse; 128], D::Error> {
        let v = Vec::<WindPulse>::deserialize(d)?;
        v.try_into().map_err(|v: Vec<WindPulse>| D::Error::invalid_length(v.len(), &"128 wind pulses"))
    }
}

impl WindState {
    /// `EPWindControl::step` (sub_1021AAE0). `random` yields 0..1.
    pub fn progress(&mut self, delta_ticks: f32, mut random: impl FnMut() -> f32) {
        if !delta_ticks.is_finite() || delta_ticks <= 0.0 {
            return;
        }
        self.elapsed_ticks += delta_ticks;
        self.spawn_accumulator += delta_ticks;
        while self.spawn_accumulator >= 0.0 {
            self.spawn_accumulator -= 1.0;
            if random() < 0.0625 {
                if let Some(pulse) = self.pulses.iter_mut().find(|pulse| !pulse.active) {
                    pulse.active = true;
                    pulse.position = self.start;
                    pulse.power = self.pow_min + (self.pow_max - self.pow_min) * random();
                }
            }
        }
        for pulse in &mut self.pulses {
            if !pulse.active {
                continue;
            }
            pulse.position += self.signed_speed * delta_ticks;
            if (self.signed_speed > 0.0 && pulse.position > self.goal) || (self.signed_speed < 0.0 && self.goal > pulse.position) {
                pulse.active = false;
            }
        }
    }
    /// The field at a pendulum X (sub_1021B1B0): pulses are checked in
    /// storage order, each has a strict support interval `(position -
    /// 2*power, position + 2*power)`, and the first matching pulse
    /// contributes `sign(speed)*power`.
    pub fn sample(&self, x: f32) -> f32 {
        for pulse in &self.pulses {
            if !pulse.active {
                continue;
            }
            let radius = pulse.power * 2.0;
            if x > pulse.position - radius && pulse.position + radius > x {
                let direction = if self.signed_speed < 0.0 { -1.0 } else { 1.0 };
                return direction * pulse.power;
            }
        }
        0.0
    }
}

/// Runtime state for one EPBustControl spring (one entry per bustControl item).
///
/// The original control keeps a root point, a bob point, a velocity vector,
/// and a root-to-target offset. The group updater interpolates the target
/// baseLayer position over fixed substeps before calling EPBustControl::step.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BustPhysicsState {
    /// EPBustControl root point, original object +28/+32/+36. `param.op`
    /// initializes this absolute physics-space point; it is not a baseLayer
    /// offset. After the first controller step only X/Y follow the anchor.
    pub root: [f32; 3],
    /// Current bob position, corresponding to the original object at +52.
    pub bob: [f32; 3],
    /// Current bob velocity, corresponding to the original object at +64.
    pub vel: [f32; 3],
    /// Y rest/bias term used by the var_ud output.
    pub ofs: f32,
    /// MEmotePlayer bust-entry first-frame flag (entry +4 in sub_10273DA0).
    /// This is separate from EPBustControl's own reset flag.
    pub group_first_tick: bool,
    /// EPBustControl first-step flag (object +24 in sub_101D4300).
    pub controller_first_tick: bool,
    /// Native +40/+44: root-to-input-anchor delta captured on the first
    /// controller step and preserved while the baseLayer anchor moves.
    pub root_delta: [f32; 2],
    /// Previous baseLayer anchor *without* OuterForce. The native group
    /// updater interpolates from this point to current_anchor + OuterForce.
    pub last_anchor: Option<[f32; 3]>,
}

/// Runtime state for one EPPendControl two-segment pendulum.
///
/// The original control owns a root, two rest points, two current bob points,
/// two velocities, and a bend oscillator. Hair and parts controls both use
/// this state type.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HairPhysicsState {
    /// Current bob position for the two segments, original +112 and +124.
    pub bob: [[f32; 3]; 2],
    /// Current velocity for the two segments, original +136 and +148.
    pub vel: [[f32; 3]; 2],
    /// Y rest/bias term used by var_ud.
    pub ofs: f32,
    /// Set on the first group update.
    pub first_tick: bool,
    /// Original root offset: root = target_baseLayer + root_offset.
    pub root_offset: [f32; 3],
    /// Previous baseLayer target, used for the original interpolated substep loop.
    pub last_anchor: Option<[f32; 3]>,
    /// Bend oscillator phase, original field +164.
    pub bend_phase: f32,
    /// Bend oscillator power, original field +168.
    pub bend_power: f32,
}

/// The running controllers of one E-mote player: bust springs, hair and
/// parts pendulums (in control order) and the wind field.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct EmotePhysicsSnapshot {
    pub bust: Vec<BustPhysicsState>,
    pub pend: Vec<HairPhysicsState>,
    pub wind: Option<WindState>,
}

/// `bustControl` parameters.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct BustParams {
    pub gravity: f32,
    pub spring: f32,
    pub friction: f32,
    pub scale_x: f32,
    pub scale_y: f32,
}

/// `hairControl` / `partsControl` parameters.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct PendParams {
    pub gravity: f32,
    pub friction_x: f32,
    pub friction_y: f32,
    pub b_rate: f32,
    pub v_bound: f32,
    pub bend_spd: f32,
    pub bend_vol: f32,
    pub lengths: [f32; 2],
    pub scale_x: [f32; 2],
    pub scale_y: [f32; 2],
    /// Which segment drives the vertical output (0 or 1).
    pub ud_eft: usize,
}

/// sub_1021A4F0: `atan((1.15 * value) * (PI / 80)) / (PI / 80)`, the smooth
/// saturating response EPBustControl and EPPendControl apply before their
/// variables are written. Not a deadzone.
pub fn output_response(value: f32) -> f32 {
    const K: f32 = std::f32::consts::PI / 80.0;
    ((1.15 * value) * K).atan() / K
}

/// The DLL's global force basis (0, 1, 0) rotated by -angle.
pub fn rotated_down(angle_radians: f32) -> [f32; 3] {
    let c = (-angle_radians).cos();
    let s = (-angle_radians).sin();
    [-s, c, 0.0]
}

fn lerp_vec3(a: [f32; 3], b: [f32; 3], t: f32) -> [f32; 3] {
    [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t, a[2] + (b[2] - a[2]) * t]
}
fn add_vec3(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}
fn sub_vec3(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}
fn scale_vec3(a: [f32; 3], s: f32) -> [f32; 3] {
    [a[0] * s, a[1] * s, a[2] * s]
}
fn dot_vec3(a: [f32; 3], b: [f32; 3]) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}
fn vec3_len(a: [f32; 3]) -> f32 {
    dot_vec3(a, a).sqrt()
}

/// The group update of a bust control (sub_10273DA0). `out` receives
/// `(var_lr, var_ud)` after every controller step.
#[allow(clippy::too_many_arguments)]
pub fn step_bust(state: &mut BustPhysicsState, p: &BustParams, delta_ticks: f32, target_anchor: [f32; 3], angle_radians: f32, outer_force: [f32; 2], output_scale: f32, out: &mut impl FnMut(f32, f32)) {
    // sub_10273DA0 resolves baseLayer first, then adds the bust OuterForce to
    // the *current* endpoint. At the end of every group update it subtracts
    // that force again before saving entry+132/+136. Consequently the next
    // frame interpolates from previous_base (no force) to
    // current_base + current_force. Do not add a full force after lerp.
    let forced_target = [target_anchor[0] + outer_force[0], target_anchor[1] + outer_force[1], target_anchor[2]];
    if state.group_first_tick {
        state.group_first_tick = false;
        step_bust_once(state, p, 0.0, forced_target, angle_radians, output_scale, out);
        // Native entry+132/+136 stores the baseLayer point after subtracting
        // OuterForce, even on the first group update.
        state.last_anchor = Some(target_anchor);
        return;
    }
    let previous_anchor = state.last_anchor.unwrap_or(target_anchor);
    if delta_ticks > EPSILON_TICKS {
        let mut elapsed = 0.0;
        while (delta_ticks - EPSILON_TICKS) > elapsed {
            let step = (delta_ticks - elapsed).min(MAX_SUBSTEP_TICKS);
            elapsed += step;
            let ratio = (elapsed / delta_ticks).clamp(0.0, 1.0);
            let anchor = lerp_vec3(previous_anchor, forced_target, ratio);
            step_bust_once(state, p, step, anchor, angle_radians, output_scale, out);
        }
    }
    // Same bookkeeping as the native post-loop force subtraction.
    state.last_anchor = Some(target_anchor);
}

/// `EPBustControl::step` (sub_101D4300).
pub fn step_bust_once(state: &mut BustPhysicsState, p: &BustParams, dt: f32, input_anchor: [f32; 3], angle_radians: f32, output_scale: f32, out: &mut impl FnMut(f32, f32)) {
    // param.op is not an ordinary local offset. On the first call the root
    // stays and root.xy - input.xy is captured into +40/+44. Later calls
    // rebuild root.xy from the moving input anchor plus that saved delta.
    // root.z is never replaced by the baseLayer Z here.
    if state.controller_first_tick {
        state.root_delta = [state.root[0] - input_anchor[0], state.root[1] - input_anchor[1]];
        state.controller_first_tick = false;
    } else {
        state.root[0] = input_anchor[0] + state.root_delta[0];
        state.root[1] = input_anchor[1] + state.root_delta[1];
    }
    let down = rotated_down(angle_radians);
    let disp = sub_vec3(state.root, state.bob);
    // Native order: v += spring*dt*(root-bob); v += gravity*dt*down;
    // v -= friction*dt*v; bob += dt*v.
    state.vel[0] += p.spring * dt * disp[0];
    state.vel[1] += p.spring * dt * disp[1];
    state.vel[2] += p.spring * dt * disp[2];
    state.vel[0] += p.gravity * dt * down[0];
    state.vel[1] += p.gravity * dt * down[1];
    let damp = 1.0 - p.friction * dt;
    state.vel[0] *= damp;
    state.vel[1] *= damp;
    state.vel[2] *= damp;
    state.bob[0] += state.vel[0] * dt;
    state.bob[1] += state.vel[1] * dt;
    state.bob[2] += state.vel[2] * dt;
    // The displacement scales by the player bust scale first, then by the
    // authored X/Y output scales and the atan response.
    let mut out_disp = sub_vec3(state.root, state.bob);
    out_disp[0] *= output_scale;
    out_disp[1] *= output_scale;
    out_disp[2] *= output_scale;
    let var_lr = output_response(-out_disp[0] * p.scale_x);
    let var_ud = output_response((-out_disp[1] - state.ofs) * p.scale_y);
    out(var_lr, var_ud);
}

/// The group update of a hair or parts control (sub_10274480 /
/// sub_102749E0). `out` receives `[lr, lrm, ud]` after every step.
#[allow(clippy::too_many_arguments)]
pub fn step_pend(state: &mut HairPhysicsState, p: &PendParams, delta_ticks: f32, target_anchor: [f32; 3], angle_radians: f32, outer_force: [f32; 2], wind: Option<&WindState>, output_scale: f32, out: &mut impl FnMut([f32; 3])) {
    if state.first_tick {
        // Attach the restored simulation to this model's anchor without
        // discarding its equilibrium displacement or velocity.
        for bob in &mut state.bob {
            *bob = add_vec3(*bob, target_anchor);
        }
        state.last_anchor = Some(target_anchor);
        state.first_tick = false;
        step_pend_once(state, p, 0.0, target_anchor, angle_radians, outer_force, wind, output_scale, out);
        return;
    }
    if delta_ticks <= EPSILON_TICKS {
        return;
    }
    let previous_anchor = state.last_anchor.unwrap_or(target_anchor);
    let mut elapsed = 0.0;
    while (delta_ticks - EPSILON_TICKS) > elapsed {
        let step = (delta_ticks - elapsed).min(MAX_SUBSTEP_TICKS);
        elapsed += step;
        let ratio = (elapsed / delta_ticks).clamp(0.0, 1.0);
        let anchor = lerp_vec3(previous_anchor, target_anchor, ratio);
        step_pend_once(state, p, step, anchor, angle_radians, outer_force, wind, output_scale, out);
    }
    state.last_anchor = Some(target_anchor);
}

/// `EPPendControl::step` (sub_10201AB0) with its bend post-process.
#[allow(clippy::too_many_arguments)]
pub fn step_pend_once(state: &mut HairPhysicsState, p: &PendParams, dt: f32, target_anchor: [f32; 3], angle_radians: f32, outer_force: [f32; 2], wind: Option<&WindState>, output_scale: f32, out: &mut impl FnMut([f32; 3])) {
    let (lengths, scale_x, scale_y, ud_eft) = (p.lengths, p.scale_x, p.scale_y, p.ud_eft.min(1));
    // The hair/parts wrappers forward their OuterForce X/Y to sub_10274A80,
    // which adds them to the baseLayer root before EPPendControl::step: a
    // moving anchor, not an acceleration.
    let root = [target_anchor[0] + outer_force[0] + state.root_offset[0], target_anchor[1] + outer_force[1] + state.root_offset[1], target_anchor[2] + state.root_offset[2]];
    let rest0 = [root[0], root[1] + lengths[0], root[2]];
    let rest1 = [rest0[0], rest0[1] + lengths[1], rest0[2]];
    let rest = [rest0, rest1];
    let down = rotated_down(angle_radians);
    let gravity_vec = [down[0] * p.gravity, down[1] * p.gravity, 0.0];
    for j in 0..2 {
        let hinge = if j == 0 { root } else { state.bob[0] };
        let hinge_to_bob = sub_vec3(state.bob[j], hinge);
        let dist = vec3_len(hinge_to_bob);
        let seg_len = lengths[j].max(0.0);
        // The native normalization guard tests the direction's length. A
        // full-size segment must respond even to a subpixel excess.
        if dist > seg_len && dist > 0.015625 {
            let inward = scale_vec3(hinge_to_bob, -1.0 / dist);
            let excess = dist - seg_len;
            if j == 1 {
                state.bob[j] = add_vec3(state.bob[j], scale_vec3(inward, excess));
                let radial_velocity = dot_vec3(state.vel[j], inward);
                state.vel[j] = add_vec3(state.vel[j], scale_vec3(inward, -radial_velocity * p.v_bound * dt));
            } else {
                state.vel[j] = add_vec3(state.vel[j], scale_vec3(inward, excess * p.b_rate * dt));
            }
        }
        state.vel[j][0] += gravity_vec[0] * dt;
        state.vel[j][1] += gravity_vec[1] * dt;
        state.vel[j][2] += gravity_vec[2] * dt;
        // The wind field is sampled at the current bob X after gravity and
        // before friction, as an X velocity impulse (not multiplied by dt).
        if let Some(wind) = wind {
            state.vel[j][0] += wind.sample(state.bob[j][0]);
        }
        // Only X/Y velocity is damped; Z is left untouched.
        state.vel[j][0] -= state.vel[j][0] * p.friction_x * dt;
        state.vel[j][1] -= state.vel[j][1] * p.friction_y * dt;
        state.bob[j] = add_vec3(state.bob[j], scale_vec3(state.vel[j], dt));
    }
    let d0 = sub_vec3(rest[0], state.bob[0]);
    let d1 = sub_vec3(rest[1], state.bob[1]);
    // Each output is shaped by sub_1021A4F0 first; the bend post-process
    // (sub_10202260) then offsets the already-shaped LR/LRM pair.
    let ud_disp = if ud_eft == 0 { d0[1] } else { d1[1] };
    let var_ud = output_response((state.ofs - ud_disp) * scale_y[ud_eft] * output_scale);
    let bend = pendulum_bend(state, p.bend_spd, p.bend_vol, dt, var_ud);
    let tip = output_response(-d1[0] * scale_x[1] * output_scale) + bend;
    let middle = output_response(-d0[0] * scale_x[0] * output_scale) - bend;
    let mut outputs = [tip, middle, var_ud];
    // The three components publish as a group: an unbound component can
    // keep its smaller siblings above the quiet gate.
    if outputs.iter().all(|value| value.abs() <= 0.01) {
        outputs = [0.; 3];
    }
    out(outputs);
}

/// The bend oscillator (sub_10202260).
pub fn pendulum_bend(state: &mut HairPhysicsState, bend_spd: f32, bend_vol: f32, dt: f32, vertical: f32) -> f32 {
    if bend_spd == 0.0 || bend_vol == 0.0 {
        return 0.0;
    }
    if vertical.abs() <= PEND_BEND_TRIGGER_VALUE {
        state.bend_power = (state.bend_power - PEND_BEND_POWER_STEP * dt).max(0.0);
    } else {
        state.bend_power = (state.bend_power + PEND_BEND_POWER_STEP * dt).min(1.0);
    }
    state.bend_phase = (state.bend_phase + bend_spd * state.bend_power * dt).rem_euclid(TAU);
    state.bend_phase.sin() * state.bend_power * bend_vol
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pend() -> HairPhysicsState {
        HairPhysicsState { bob: [[0., 10., 0.], [0., 20., 0.]], vel: [[0.; 3]; 2], ofs: 0., first_tick: false, root_offset: [0.; 3], last_anchor: None, bend_phase: 0., bend_power: 0. }
    }

    #[test]
    fn a_pendulum_lags_a_moving_anchor_and_writes_tip_and_middle() {
        let p = PendParams { gravity: 0.5, friction_x: 0.1, friction_y: 0.1, b_rate: 0.5, v_bound: 0.5, lengths: [10., 10.], scale_x: [1., 1.], scale_y: [1., 1.], ..Default::default() };
        let mut s = pend();
        let mut last = [0.; 3];
        step_pend(&mut s, &p, 1., [0.; 3], 0., [0.; 2], None, 1., &mut |o| last = o);
        step_pend(&mut s, &p, 2.4, [20., 0., 0.], 0., [0.; 2], None, 1., &mut |o| last = o);
        // The bob lags behind the anchor: the outputs point against the motion.
        assert!(last[0] < 0. && last[1] < 0., "{last:?}");
        assert_eq!(s.last_anchor, Some([20., 0., 0.]));
        let saved: HairPhysicsState = serde_json::from_str(&serde_json::to_string(&s).unwrap()).unwrap();
        assert_eq!(saved.bob, s.bob);
    }

    #[test]
    fn a_bust_springs_back_to_its_root() {
        let p = BustParams { spring: 0.2, friction: 0.2, scale_x: 1., scale_y: 1., ..Default::default() };
        let mut s = BustPhysicsState { root: [0.; 3], bob: [0.; 3], vel: [0.; 3], ofs: 0., group_first_tick: true, controller_first_tick: true, root_delta: [0.; 2], last_anchor: None };
        let mut lr = 0.;
        step_bust(&mut s, &p, 1., [0.; 3], 0., [0.; 2], 1., &mut |a, _| lr = a);
        step_bust(&mut s, &p, 1., [10., 0., 0.], 0., [0.; 2], 1., &mut |a, _| lr = a);
        assert!(lr < 0.);
        for _ in 0..400 {
            step_bust(&mut s, &p, 1., [10., 0., 0.], 0., [0.; 2], 1., &mut |a, _| lr = a);
        }
        assert!(lr.abs() < 1e-3);
    }

    #[test]
    fn wind_pulses_travel_and_push_in_their_direction() {
        let mut w = WindState { start: 0., goal: 100., speed: 2., pow_min: 1., pow_max: 1., elapsed_ticks: 0., spawn_accumulator: 0., signed_speed: 2., pulses: [WindPulse::default(); 128] };
        w.progress(1., || 0.);
        assert!(w.pulses[0].active && w.pulses[0].position == 2.);
        assert_eq!(w.sample(2.5), 1.);
        assert_eq!(w.sample(50.), 0.);
        let back: WindState = serde_json::from_str(&serde_json::to_string(&w).unwrap()).unwrap();
        assert_eq!(back, w);
        assert_eq!(output_response(0.), 0.);
        assert!((output_response(-3.) + output_response(3.)).abs() < 1e-6);
    }
}
