// SPDX-License-Identifier: MPL-2.0
//! The player's locomotion controller over the `anim-player` state machine
//! and blend trees.
//!
//! The unaudited gait requests are still approximated from
//! the transition table: from rest, input relative to the facing direction
//! requests `idle-run-f`/`-r`/`-l`/`-b` (front within 45°, sides to 135°,
//! else back); a running reversal can request `run-180` only outside
//! movement rows that bar it (63F3D4); releasing the
//! stick requests `run-idle` (or `idle` from states that name it); ten
//! seconds at rest requests an ambient idle. Jumps, falls and landings
//! have no incoming transitions and are entered directly: Space enters
//! `run-jump-long` (grounded directional BasicJump, then ballistic
//! when `jump-long` takes ownership) or `jump-in-place` (legacy lift);
//! leaving the ground by more than 0.5 m enters `fall`; touching down
//! from `fall` enters `fall-land-soft`/`-medium`/`-hard` (drops under
//! 1.5 m, under 4 m, beyond) `-run` or `-idle`, while GroundLanding for
//! BasicJump uses its captured stick sample and impact velocity. `auto` transitions
//! chain the rest (`run-jump-long` → `jump-long`, `jump-in-place` →
//! `jump-in-place-land` → `idle`).
//!
//! Each frame the current state is presented by an [`Animator`]. Ground
//! speed is the blended clips' root motion (`align`) along the facing
//! direction. Thresholds and rates in this module are not native values.
//!
//! Hanging and climbing ([`Mode::Hang`], [`Mode::Climb`]) follow an edge:
//! the hang and climb clips' `apReference` channel locates the edge (the
//! action-pack reference) relative to their `align`, so with `AP =
//! align(0) · apReference(0)` the root stands at `edge · AP⁻¹ · align(t)`
//! (`ledge-grab-idle-hurt`: the edge 1.53 m above and 0.5 m ahead of the
//! root; the chest and knee climb steps agree on the root 0.6 m below and
//! 0.34 m behind the edge where they meet). From the hang, sideways input
//! requests `ledge-shimmy-left`/`-right`, releasing it `ledge-grab`;
//! forward input over a standable top enters `ledge-climb-up` (→ `-2` by
//! `auto`, then the `idle`/`run` request picks `climb-onto-1-75m^…`);
//! the drop input enters `fall`. Falling or jumping with an edge in reach
//! enters `fall-grab-edge`, then `ledge-grab`. Jumping from the hang to
//! another edge plays `ledge-jump-begin` → `-mid` → `-end`; the native
//! controller picks `ledge-jump-up-short`/`-long`/`-right-…` clips by name
//! (their `apReference` places the target edge 2.43 m or 3.90 m above
//! the root), the frontal templates select the three matching clip leaves.
use crate::anim_state::{Machine, StateTable, Transition};
use crate::anim_tree::{Graph, Inputs};
use crate::dc::sid;
use anyhow::{Context, Result};
use glam::{Quat, Vec3};
use std::collections::HashMap;
use std::f32::consts::{FRAC_PI_4, PI};

mod evade;
mod knee;
mod wall_shimmy;
pub use wall_shimmy::Target as WallShimmyTarget;
pub use knee::KneeTarget;
mod vault;
pub use vault::VaultTarget;

/// States the controller drives; their trees' clips are the player rig's.
pub const STATES: &[&str] = &[
    wall_shimmy::STATES[0], wall_shimmy::STATES[1], wall_shimmy::STATES[2], wall_shimmy::STATES[3],
    wall_shimmy::STATES[4], wall_shimmy::STATES[5], wall_shimmy::STATES[6], wall_shimmy::STATES[7],
    knee::STATES[0], knee::STATES[1], knee::STATES[2], knee::STATES[3], knee::STATES[4], knee::STATES[5],
    "idle^vault", "run^vault", "edge^vault", "vault^idle", "vault^run", "vault^fall", "vault^edge",
    // These native traversal actions select original anim-player trees. Register
    // their leaves on the player rig as well as selecting their states. With
    // no base clip, the transition's clock never starts and cannot reach rest.
    "edge-cover-left-enter-close", "edge-cover-right-enter-close",
    "edge-cover-left-enter-far", "edge-cover-right-enter-far",
    "edge-cover-left-enter-steep", "edge-cover-right-enter-steep",
    "edge-cover-left", "edge-cover-right",
    "edge-push-left", "edge-push-right",
    "edge-cover-left^evade-fwd-climb", "edge-cover-right^evade-fwd-climb",
    "edge-cover-left^evade-fwd-climb^idle", "edge-cover-right^evade-fwd-climb^idle",
    "edge-cover-left^evade-fwd-climb^run", "edge-cover-right^evade-fwd-climb^run",
    "edge-cover-left^evade-side-fwd","edge-cover-left^evade-side-fwd-exit",
    "edge-cover-right^evade-side-fwd","edge-cover-right^evade-side-fwd-exit",
    "edge-move-left","edge-move-right","edge-move-left-2","edge-move-right-2",
    "edge-cover-left->edge-move-right","edge-cover-right->edge-move-left",
    "edge-move-left->edge-move-right","edge-move-right->edge-move-left",
    "edge-move-left->edge-move-right-2","edge-move-right->edge-move-left-2",
    "edge-move-1->edge-cover-left","edge-move-2->edge-cover-left",
    "edge-move-1->edge-cover-right","edge-move-2->edge-cover-right",
    "corner-cover-left-enter-close", "corner-cover-right-enter-close",
    "corner-cover-left", "corner-cover-right",
    "edge-cover-idle-exit-l", "edge-cover-idle-exit-r",
    "edge-cover-run-exit-l", "edge-cover-run-exit-r",
    "off-balance-enter","off-balance",
    "perch", "perch-point",
    "idle",
    "idle^evade", "run^evade", "evade", "evade^idle", "evade^run",
    "idle-run-f",
    "idle-run-fr",
    "idle-run-fl",
    "idle-run-r",
    "idle-run-l",
    "idle-run-b",
    "idle-run-br",
    "idle-run-bl",
    "run",
    "run-idle",
    "run-180",
    "idle-turn-r",
    "idle-turn-l",
    "idle-turn-br",
    "idle-turn-bl",
    "ambient-casual",
    "ambient-stand-a1",
    "ambient-stand-a2",
    "ambient-stand-a3",
    "idle-climb-short", "run-climb-short", "climb-short-mid-jump", "climb-short-run",
    "idle-climb-short-close", "run-climb-short-close", "climb-short-close-mid-jump",
    "climb-short-close-idle", "climb-short-close-run",
    "idle-climb-ledge-grab", "run-climb-ledge-grab", "climb-ledge-grab-mid-jump",
    "idle-climb-ledge-grab-close", "run-climb-ledge-grab-close", "climb-ledge-grab-mid-jump-close",
    "jump-in-place",
    "jump-in-place-land",
    "run-jump-long",
    "jump-long",
    "jump-long-land-run",
    "jump-long-land-run-hard",
    "jump-long-land-idle",
    "jump-long-land-idle-med",
    "fall",
    "fall-land-soft-idle",
    "fall-land-soft-run",
    "fall-land-medium-idle",
    "fall-land-medium-run",
    "fall-land-hard-idle",
    "fall-land-hard-run",
    "ledge-grab", "edge-aim", "edge-aim-m", "hang-aim", "hang-aim-m",
    "ledge-grab-climb",
    "ledge-shimmy-left",
    "ledge-shimmy-right",
    "climb-out-90-lt",
    "climb-out-90-lt^idle",
    "climb-out-90-rt",
    "climb-out-90-rt^idle",
    "climb-in-90-lt",
    "climb-in-90-lt^idle",
    "climb-in-90-rt",
    "climb-in-90-rt^idle",
    "climb-up-lh",
    "climb-up-lh^idle",
    "climb-up-rh",
    "climb-up-rh^idle",
    "climb-down-lh",
    "climb-down-lh^idle",
    "climb-down-rh",
    "climb-down-rh^idle",
    "ledge-climb-up",
    "ledge-climb-up-2",
    "climb-onto-1-75m^idle",
    "climb-onto-1-75m^run",
    "fall-grab-edge",
    "run-ledge-drop", "run-ledge-hang-drop",
    "ledge-corner-begin", "ledge-corner-mid", "ledge-corner-end",
    "ledge-jump-begin",
    "ledge-jump-mid",
    "ledge-jump-end",
    "aim-idle",
    "aim-run-forward",
    "aim-run-backward",
    "throw-grenade",
    "air-punch",
    "hero-generic-hit-reaction",
    "hero-generic-hit-reaction-left",
    "hero-generic-hit-reaction-right",
    "hero-multi-death-front",
    "hero-multi-death-back",
    "death-stand-explosion-front",
    "death-stand-explosion-back",
    "fall-death",
    "free-rope-grab",
    "jump^free-rope-swing",
    "free-rope-idle",
    "free-rope-swing-mid^front",
    "free-rope-swing-mid^back",
    "free-rope-swing-front^mid",
    "free-rope-swing-back^mid",
    "free-rope^jump-long",
    "free-rope^jump-long-mid",
    "ledge-overhead-swing-enter",
    "ledge-overhead-swing",
    "ledge-overhead-swing-jump", "ledge-overhead-swing-jump-mid", "ledge-overhead-swing-jump-long", "ledge-overhead-swing-jump^fall", "swing-bars-land",
    "ledge-overhead-forward",
    "ledge-overhead-forward-b",
    "ledge-grab^stiff-vine-lt", "ledge-grab^stiff-vine-lt^idle",
    "ledge-grab^stiff-vine-rt", "ledge-grab^stiff-vine-rt^idle",
    "stiff-vine-idle", "stiff-vine-idle^climb", "stiff-vine-climb", "stiff-vine-slide",
    "from-stiff-vine-180^jump-180-mid", "2-hand-grab", "2-hand-grab-2", "1-hand-grab-hang",
    "wall-jump-ant-90",
    "wall-jump-90-long-jump",
    "wall-rope-enter-bottom-grab",
    "wall-rope-enter-bottom-settle",
    "wall-rope-idle^climb-up",
    "jump^wall-rope-idle",
    "wall-rope-idle",
    "wall-rope-climb-up",
    "wall-rope-climb-down",
    "wall-rope-exit-bottom^idle",
    "wall-rope-climb-onto-1-75m^idle",
    "wall-rope-jump",
    "wall-rope-jump-miss",
    "wall-rope-idle^swing",
    "wall-rope-swing",
    "wall-rope-swing^idle",
    "wall-rope-swing-180",
    "wall-rope-jump-ledge-end",
    "climb-edge^wall-rope-rt",
    "climb-edge^wall-rope-rt^idle",
    "climb-edge^wall-rope-lt",
    "climb-edge^wall-rope-lt^idle",
    "climb-wall-rope^edge-rt",
    "climb-wall-rope^edge-rt^idle",
    "climb-wall-rope^edge-lt",
    "climb-wall-rope^edge-lt^idle",
];
const WALL_ROPE: &[&str] = &["wall-rope-enter-bottom-grab", "wall-rope-enter-bottom-settle", "wall-rope-idle^climb-up", "jump^wall-rope-idle", "wall-rope-idle", "wall-rope-climb-up", "wall-rope-climb-down", "wall-rope-idle^swing", "wall-rope-swing", "wall-rope-swing-180", "wall-rope-swing^idle"];
// 0x6169c0 accepts both grab and its automatic successor as attached.
// The caret marks a transition, not a release: only free-rope^jump-* leaves.
const ROPE: &[&str] = &[
    "free-rope-grab", "jump^free-rope-swing", "free-rope-idle",
    "free-rope-swing-mid^front", "free-rope-swing-mid^back",
    "free-rope-swing-front^mid", "free-rope-swing-back^mid",
];
/// Airborne states besides the jumps and the fall: rope and bar
/// releases, wall jumps.
/// Swing rate (rad/s) above which a wall rope plays its swing states.
const WALL_ROPE_SWING: f32 = 0.6;
const FLIGHT: &[&str] = &["free-rope^jump-long", "free-rope^jump-long-mid", "ledge-overhead-swing-jump", "ledge-overhead-swing-jump-mid", "ledge-overhead-swing-jump-long", "ledge-overhead-swing-jump^fall", "wall-jump-90-long-jump", "wall-rope-jump", "wall-rope-jump-miss"];

/// One-shot ground actions that return to `idle` when their clip ends,
/// and the death states, which hold.
const ACTIONS: &[&str] = &["wall-rope-exit-bottom^idle", "wall-rope-climb-onto-1-75m^idle", "throw-grenade", "air-punch", "hero-generic-hit-reaction", "hero-generic-hit-reaction-left", "hero-generic-hit-reaction-right"];
const DEATHS: &[&str] = &["hero-multi-death-front", "hero-multi-death-back", "death-stand-explosion-front", "death-stand-explosion-back", "fall-death"];
const AIM: &[&str] = &["aim-idle", "aim-run-forward", "aim-run-backward"];

pub(crate) fn top_drop_state(n:&str)->bool { matches!(n,"run-ledge-drop"|"run-ledge-hang-drop") }
pub(crate) fn top_drop_clip(n:&str)->bool { matches!(n.trim_end_matches("@mirror"),"run^drop^ledge-grab"|"run^drop^ledge-hang") }
const HANG: &[&str] = &["run-ledge-drop", "run-ledge-hang-drop", "ledge-grab-climb", "wall-rope-jump-ledge-end", "ledge-grab", "edge-aim", "edge-aim-m", "hang-aim", "hang-aim-m", "ledge-shimmy-left", "ledge-shimmy-right", "fall-grab-edge", "ledge-overhead-swing-enter", "ledge-overhead-swing", "swing-bars-land"];
const LEAP: &[&str] = &["ledge-corner-begin", "ledge-corner-mid", "ledge-corner-end", "ledge-jump-begin", "ledge-jump-mid", "ledge-jump-end", "climb-up-lh", "climb-up-rh", "climb-down-lh", "climb-down-rh", "ledge-overhead-forward", "ledge-overhead-forward-b"];
const CLIMB: &[&str] = &["ledge-climb-up", "ledge-climb-up-2", "climb-onto-1-75m^idle", "climb-onto-1-75m^run"];

/// How the adapter places the player for the current state.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Mode {
    #[default]
    Ground,
    /// On an edge: the root follows the grab point.
    Hang,
    /// Climbing onto an edge's top: the root follows the clip from the
    /// edge where the climb began.
    Climb,
    /// Jumping from one edge to another (`ledge-jump-begin` → `-mid` →
    /// `-end`, `auto`): the adapter moves the root between the grips.
    Leap,
    /// Swimming at a water surface (`swim-…`).
    Swim,
    /// In cover at a cover point (`edge-cover-…` low, `corner-cover-…`
    /// high): the root stays at the cover.
    Cover,
    /// On a free rope (`free-rope-…`): the adapter swings the root about
    /// the rope's anchor.
    Rope,
    /// On a wall rope (`wall-rope-…`): the adapter holds the root on the
    /// rope at the climbed height.
    WallRope,
    /// Two native clips bridge the held edge and the wall rope.
    RopeTransfer,
    Pipe,
}

/// Requests in anim-player's ledge-grab and wall-rope-idle transition group.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum RopeTransfer {
    ToRope { right: bool },
    ToEdge { right: bool },
}

impl RopeTransfer {
    fn request(self) -> u32 {
        match self {
            Self::ToRope { right: true } => 0xce34_0538,
            Self::ToRope { right: false } => 0xb1fb_62df,
            Self::ToEdge { right: true } => 0x08fd_b8ec,
            Self::ToEdge { right: false } => 0x7732_df0b,
        }
    }
}

const AMBIENT: &[&str] = &["ambient-casual", "ambient-stand-a1", "ambient-stand-a2", "ambient-stand-a3"];
/// Base player action queried by SS, distinct from the animation substate.
/// PPU 0x675664 / message 0x27807427 / 0x708ef0 compare the class of
/// the active action, even for a stationary Move (0x51e430). Do not
/// classify every supported pose as ordinary movement: e.g. a directed
/// movie, death, perch or a landing can also have its feet on the ground.
pub(crate) fn ground_action_class(state: &str) -> Option<&'static str> {
    if AIM.contains(&state) { Some("GunMove") }
    else if AMBIENT.contains(&state) { Some("IdleAmbient") }
    else if matches!(state, "idle" | "run" | "run-idle" | "run-180")
        || state.starts_with("idle-run-") || state.starts_with("idle-turn-") { Some("Move") }
    else { None }
}

/// BCAS25009 reports the active Swim action as B713A9FD. Docks
/// raft-winch +1D24 explicitly rejects this class inside region-winch-4.
/// Older title publishing is left untouched.
pub(crate) fn script_swim_action(uc3: bool) -> &'static str {
    if uc3 { "Swim" } else { "Swimming" }
}

// BCAS25009 603D74 and 603C10 read the same live "base" animation
// controller via 835D9C -> 7C2AD8 -> 7D5F80. Match the compiled names,
// not their English prefixes (run-idle is not RUNNING).
pub(crate) const UC3_MELEE_RUNNING: [u32; 11] = [
    sid("run"), sid("idle-run-f"), sid("idle-run-fr"), sid("idle-run-r"),
    sid("idle-run-br"), sid("idle-run-b"), sid("idle-run-bl"), sid("idle-run-l"),
    sid("idle-run-fl"), sid("aim-run-forward"), sid("aim-run-backward"),
];
pub(crate) const UC3_MELEE_LANDING: [u32; 11] = [
    sid("fall-land-soft-idle"), sid("fall-land-soft-run"),
    sid("fall-land-medium-idle"), sid("fall-land-medium-run"),
    sid("fall-land-hard-idle"), sid("fall-land-hard-run"),
    sid("jump-long-land-idle"), sid("jump-long-land-idle-med"), sid("jump-long-land-idle-no-stumble"),
    sid("jump-long-land-run"), sid("jump-long-land-run-hard"),
];

const AMBIENT_AFTER: f32 = 10.;
const JUMP_LIFT: f32 = 4.5;
const FALL_AFTER: f32 = 0.5;
const TURN_RATE: f32 = 6.;
const LEAN_RATE: f32 = 8.;

#[derive(Clone, Copy)]
pub(crate) enum PhaseNative { Start, Range, MaxFrames, FromSpeed }
pub(crate) fn phase_native(name: u32) -> Option<PhaseNative> {
    const TABLE: [(u32, PhaseNative); 4] = [
        (sid("calc-start-phase"), PhaseNative::Start),
        (sid("calc-start-phase-range"), PhaseNative::Range),
        (sid("calc-start-phase-max-frames"), PhaseNative::MaxFrames),
        (sid("calc-new-phase-from-speed"), PhaseNative::FromSpeed),
    ];
    TABLE.iter().find(|(id, _)| *id == name).map(|(_, op)| *op)
}

impl PhaseNative {
    pub(crate) fn evaluate<'a>(self, args: &[u32], clip: impl Fn(u32) -> Option<&'a ClipInfo>, feet: impl FnOnce() -> Option<[Vec3; 2]>) -> Result<f32> {
        let f = f32::from_bits;
        match (self, args) {
            (Self::FromSpeed, [phase, speed, id, dt, rest @ ..]) if rest.len() <= 1 =>
                Ok(clip(*id).map_or(f(*phase), |c| c.phase_from_speed(f(*phase), f(*speed), f(*dt), rest.first().map_or(0., |m| f(*m))))),
            (op, [id, rest @ ..]) => {
                let (start, end, max) = match (op, rest) {
                    (Self::Start, []) => (0., 1., -1),
                    (Self::Range, [a, b]) => (f(*a), f(*b), -1),
                    (Self::MaxFrames, [n]) => (0., 1., *n as i32),
                    _ => anyhow::bail!("invalid locomotion phase arguments"),
                };
                Ok(clip(*id).and_then(|c| feet().map(|v| c.start_phase(v, start, end, max))).unwrap_or(0.))
            }
            _ => anyhow::bail!("missing locomotion phase arguments"),
        }
    }
}

/// What the controller knows of a decoded clip.
#[derive(Clone, Debug, Default)]
pub struct ClipInfo {
    pub name: String,
    pub duration: f32,
    pub looping: bool,
    /// `align` root speed, metres per second.
    pub speed: f32,
    pub additive: bool,
    pub partial: bool,
    pub fps: f32,
    pub phase_per_frame: f32,
    pub ankles: std::sync::Arc<[[Vec3; 2]]>,
    pub phase_frames: usize,
    /// `align` per frame (clip space).
    pub align: Vec<(Vec3, Quat)>,
    /// The action-pack reference in clip space, `align(0) ·
    /// apReference(0)`, when the clip has one.
    pub ap: Option<(Vec3, Quat)>,
    /// Lateral/forward position of the fixed-pipe action point at each
    /// authored animation sample (align · apReference). The along-pipe
    /// distance stays owned by the climb/slide controller, not this plane.
    pub pipe_plane: Vec<glam::Vec2>,
    /// Live apReference for coupled grip and scripted states. Their anchors
    /// have different origins; align alone is not a shared coordinate.
    pub grip_reference: Vec<(Vec3, Quat)>,
    /// Precomputed 2EC850 samples (normalized phase, |apReference|).
    /// Populated for the proven stationary low-edge reference motions only.
    pub cover_phase_table: Vec<(f32,f32)>,
}

impl ClipInfo {
    /// 2E06E0 → 2E2BB4: the player advances by fps × phase_per_frame,
    /// not by the reciprocal of the number of samples divided by fps.
    /// A static leaf has no elapsed time; don't make it the action clock.
    pub(crate) fn phase_period(&self) -> f32 {
        let rate = self.fps * self.phase_per_frame;
        if self.phase_frames > 1 && rate.is_finite() && rate > 0. { rate.recip() } else { 0. }
    }

    /// The phase clock stops at the last key of one-shots. A looping
    /// action wraps by intervals, not the (inclusive) sample count.
    pub(crate) fn grip_time(&self, time: f32) -> f32 {
        let period = self.phase_period();
        if self.looping && period > 0. { time.rem_euclid(period) } else { time }
    }

    pub(crate) fn grip_goal_at(&self, seconds: f32) -> Option<(Vec3, Quat)> {
        let frame = self.grip_time(seconds) * self.fps;
        coupled_ap_goal(&self.align, &self.grip_reference, frame)
    }

    pub(crate) fn grip_reference_at(&self, time: f32) -> Option<(Vec3, Quat)> {
        let last = self.grip_reference.len().checked_sub(1)?;
        let frame = (time * self.fps).clamp(0., last as f32);
        let i = frame as usize;
        let (pa, qa) = self.grip_reference[i];
        let (pb, qb) = self.grip_reference[(i + 1).min(last)];
        Some((pa.lerp(pb, frame.fract()), qa.slerp(qb, frame.fract())))
    }

    /// sub_4F4DD0 first projects the pair of ankle distances onto each
    /// interval, then ranks the two interpolated 3D positions.
    pub(crate) fn start_phase(&self, live: [Vec3; 2], start: f32, end: f32, max_frames: i32) -> f32 {
        let n = self.ankles.len();
        if n < 2 || !(0.0..=1.0).contains(&start) || !(start..=1.0).contains(&end) { return 0.; }
        let cap = if max_frames < 0 { self.phase_frames } else { (max_frames as f32 * self.fps / 30.) as usize };
        let first = (start * n as f32) as usize;
        let stop = n.min(cap).min((end * n as f32) as usize + 1);
        let mut best = 10000.;
        let mut phase = start;
        for i in first..stop {
            let prev = self.ankles[if i > 0 { i - 1 } else { n - 1 }];
            let now = self.ankles[i];
            let distances = |pair: [Vec3; 2]| glam::Vec2::new(pair[0].distance(live[0]), pair[1].distance(live[1]));
            let a = distances(prev);
            let delta = distances(now) - a;
            let alpha = if delta.length_squared() > 0. { (-a.dot(delta) / delta.length_squared()).clamp(0., 1.) } else { 0. };
            let cost = prev[0].lerp(now[0], alpha).distance_squared(live[0]) + prev[1].lerp(now[1], alpha).distance_squared(live[1]);
            if cost < best {
                best = cost;
                let before = if i > 0 { i - 1 } else { n - 2 };
                phase = (before as f32 + alpha) / (n - 1) as f32;
            }
        }
        phase.clamp(start, end) % 1.
    }

    /// sub_2ECAB0 advances along the 3D align polyline, with a clip-time
    /// ceiling and an optional minimum number of keyframes per second.
    /// The returned phase can cross 1 so callers can observe the loop.
    pub(crate) fn phase_from_speed(&self, start: f32, speed: f32, dt: f32, minimum: f32) -> f32 {
        let mut remaining = speed * dt;
        let frames = self.align.len().saturating_sub(1);
        if frames == 0 || !(0.0..=1.0).contains(&start) || !remaining.is_finite() || remaining <= 1e-4 {
            return start;
        }
        let floor = start + minimum * dt * self.phase_per_frame;
        let ceiling = start + self.fps * dt * self.phase_per_frame;
        let mut phase = start;
        let mut loops = 0.;
        loop {
            let before = remaining;
            let sample = phase * frames as f32;
            let index = (sample as usize).min(frames);
            let mut candidate = 1.;
            for i in index..frames {
                let begin = if i == index { sample.fract() } else { 0. };
                let length = self.align[i].0.distance(self.align[i + 1].0);
                let available = (1. - begin) * length;
                if length > 0. && remaining <= available {
                    candidate = (i as f32 + begin + remaining / length) / frames as f32;
                    remaining = 0.;
                    break;
                }
                remaining -= available;
            }
            phase = candidate.min(ceiling).max(floor - loops);
            if phase >= 1. {
                loops += 1.;
                phase -= 1.;
            }
            if remaining <= 1e-4 || before - remaining < 1e-5 {
                return loops + phase;
            }
        }
    }

    /// `align` at `time` seconds (clamped, interpolated).
    pub fn align_at(&self, time: f32) -> (Vec3, Quat) {
        let Some(&first) = self.align.first() else { return (Vec3::ZERO, Quat::IDENTITY) };
        let x = (time * self.fps.max(1.)).clamp(0., (self.align.len() - 1) as f32);
        let (i, f) = (x.floor() as usize, x.fract());
        let (a, b) = (self.align.get(i).copied().unwrap_or(first), self.align.get(i + 1).copied().unwrap_or(self.align[self.align.len() - 1]));
        (a.0.lerp(b.0, f), a.1.slerp(b.1, f))
    }
}

/// Original 2EB898 → 2EB0F8/2EAE04. Compose each reference key
/// with its own Align; interpolate the two resulting tracks through
/// 2EB048, then return inverse(apReference) as used by 2D5C80.
/// Directly interpolating the bare reference translates a turning actor
/// off its target even if the sampled rotation is correct.
pub(crate) fn coupled_ap_goal(align: &[(Vec3, Quat)], reference: &[(Vec3, Quat)], frame: f32) -> Option<(Vec3, Quat)> {
    let last = reference.len().checked_sub(1)?;
    let at = frame.clamp(0., last as f32);
    let (i, j, t) = (at as usize, (at as usize + 1).min(last), at.fract());
    let key = |index: usize| {
        let &(a, r) = align.get(index)?;
        let (v, q) = reference[index];
        Some((a, r, a + r*v, r*q))
    };
    let (a, r, p, q) = key(i)?;
    let (b, s, v, u) = key(j)?;
    let inv = q.slerp(u, t).inverse();
    Some((inv * (a.lerp(b, t) - p.lerp(v, t)), inv * r.slerp(s, t)))
}

pub(crate) fn overhead_forward(id: u32) -> bool {
    id == sid("ledge-overhead-forward") || id == sid("ledge-overhead-forward-b")
}

// 5A8EB4 initializes info +120 = .5 and +116/+120 = (0,10).
// 5AB5A8 measures the consecutive AP distance, clamps to [.5, 1],
// then 9244A0 smooths it into the short/long blend for both hands.
#[derive(Clone, Copy, Debug)]
struct OverheadBlend {
    value: f32,
    speed: f32,
}

impl OverheadBlend {
    fn advance(&mut self, distance: f32, dt: f32) -> f32 {
        let step = dt * 0.1;
        for _ in 0..10 {
            let delta = distance.clamp(0.5, 1.) - self.value;
            let old = self.speed;
            self.speed = step.mul_add((-10_f32).mul_add(old + old, delta * 100.), old);
            let travel = (step * 0.5) * (old + self.speed);
            self.value += travel.abs().min(delta.abs()).copysign(travel);
            if travel.abs() > delta.abs() { self.speed = 0.; }
        }
        self.value
    }
}

/// Root relative to the authored bar. Both contributions are needed: in
/// the source motions align(i) * apReference(i) gives a static grip frame.
pub(crate) fn bar_relative_pose(c: &ClipInfo, time: f32) -> Option<(Vec3, Quat)> {
    let (origin, turn) = c.ap?;
    let (at, rotation) = c.align_at(time);
    Some((turn.inverse() * (at - origin), turn.inverse() * rotation))
}

pub(crate) fn bar_relative_root(c: &ClipInfo, time: f32) -> Option<Vec3> {
    bar_relative_pose(c, time).map(|(at, _)| at)
}

fn outside_settle(state: u32) -> bool {
    state == sid("climb-out-90-lt^idle") || state == sid("climb-out-90-rt^idle")
}

fn supported_turn(state: u32) -> bool {
    state == sid("ledge-corner-begin") || state == sid("ledge-corner-mid") || state == sid("ledge-corner-end")
}

pub(crate) fn outside_corner_state(state: u32) -> bool {
    state == sid("climb-out-90-lt") || state == sid("climb-out-90-rt") || outside_settle(state) || supported_turn(state)
}

pub(crate) fn outside_settle_layer(layer: &Layer) -> bool {
    !layer.partial && !layer.additive
        && matches!(layer.clip.trim_end_matches(crate::anim::MIRROR_SUFFIX).trim_end_matches("-hurt"),
            "ledge-hang-corner-out-90^idle" | "ledge-grab-handheld^corner-90-out--end")
}

/// These terminal actions bind the receiver before giving control
/// to the ordinary grip. Keep single-clip, looping fallback jumps
/// separate from the verified four-leaf action's one-shot terminal.
pub(crate) fn vertical_settle_layer(l: &Layer) -> bool {
    !l.partial && !l.additive && (l.clip == "ledge-jump-up-short--end"
        || (!l.looping && matches!(l.clip.trim_end_matches(crate::anim::MIRROR_SUFFIX),
            "ledge-jump-up-short--end" | "ledge-jump-up-long--end")) ||
        matches!(l.clip.trim_end_matches(crate::anim::MIRROR_SUFFIX),
            "climb-up--^idle" | "climb-down--^idle"))
}

fn shimmy(state: u32) -> bool {
    state == sid("ledge-shimmy-left") || state == sid("ledge-shimmy-right")
}

/// Active ledge AP facing, relative to its **current** owner's edge.
/// 59F7F0 dispatches 59086C (D74738+64), whose 373150 angular solve
/// uses controller +176. Do not filter the parent motion, grab point,
/// or independent align motion of a scripted corner, jump or swing.
#[derive(Default)]
pub(crate) struct GripTurn {
    residual: f32,
    velocity: f32,
}

impl GripTurn {
    pub(crate) fn settled(&self) -> bool { self.residual == 0. && self.velocity == 0. }


    /// The signed angle from the new face to the old one, measured
    /// with both edges in the same live parent transform. Remaining
    /// rotation follows a shimmy into the idle grip, not a new action.
    pub(crate) fn advance(&mut self, state: u32, old_minus_new: f32, dt: f32) -> f32 {
        if !shimmy(state) && state != sid("ledge-grab") {
            *self = Self::default();
            return 0.;
        }
        if old_minus_new != 0. && shimmy(state) {
            let d = self.residual + old_minus_new;
            self.residual = d.sin().atan2(d.cos());
        }
        if self.residual == 0. && self.velocity == 0. {
            return 0.;
        }
        // 590A80 loads 12 from the original TOC. Integrate the signed
        // error toward zero, carrying the derivative across reversals.
        const RATE: f32 = 12.;
        let x = RATE * dt;
        let decay = (1. + x + 0.48 * x * x + 0.235 * x * x * x).recip();
        let change = dt * (RATE * self.residual + self.velocity);
        self.velocity = (self.velocity - RATE * change) * decay;
        self.residual = (self.residual + change) * decay;
        self.residual
    }
}

#[test]
fn player_grip_release_linked_facing_matches_original_ppu() {
    // See tools/replay_nd_linked_grip.py. Original 59086C, 16 ms.
    let mut turn = GripTurn::default();
    let state = sid("ledge-shimmy-left");
    assert_eq!(turn.advance(state, 0., 0.016), 0.);
    let first = 0.20 + turn.advance(state, -0.20, 0.016);
    assert!((first - 0.00319609).abs() < 1e-6);
    assert!((turn.velocity - 0.38039935).abs() < 1e-5);
    for _ in 1..14 {
        turn.advance(sid("ledge-grab"), 0., 0.016);
    }
    assert!((0.20 + turn.residual - 0.14964923).abs() < 1e-6);
    assert_eq!(turn.advance(sid("ledge-overhead-swing-enter"), 0.25, 0.016), 0.);
    assert_eq!(turn.advance(state, 0., 0.016), 0.);
    let wrapped = -3. + turn.advance(state, 3.10 - -3., 0.016);
    assert!((wrapped + std::f32::consts::TAU - 3.1029274).abs() < 1e-6);
    let mut turn = GripTurn::default();
    turn.advance(state, -0.20, 0.016);
    for _ in 1..4 {
        turn.advance(state, 0., 0.016);
    }
    let reverse = sid("ledge-shimmy-right");
    turn.advance(reverse, 0.35, 0.016);
    for _ in 1..9 {
        turn.advance(reverse, 0., 0.016);
    }
    assert!((-0.15 + turn.residual - -0.03781321).abs() < 1e-6);
    assert!((turn.velocity - -0.79687876).abs() < 1e-5);
}

fn shimmy_layer(layer: &Layer) -> bool {
    !layer.partial && !layer.additive && matches!(layer.clip.trim_end_matches(crate::anim::MIRROR_SUFFIX),
        "ledge-grab-shuffle-r-hurt" | "ledge-hang-strafe-r-short" |
        "ledge-grab-strafe-r-hurt" | "ledge-hang-strafe-r-med-hurt")
}

/// D74928+14 -> 59CC48, on a valid grip. 2E4804 takes the active
/// node, not its fading predecessor. 2E4318 samples both endpoints
/// under the *same* live weights. For the four hurt shuffle leaves
/// the two channels have identity rotations, so 1CF54 is translation
/// addition. The AP contribution cancels align during a planted hand.
fn shimmy_motion(clips: &HashMap<u32, ClipInfo>, current: &[Layer], from: f32, to: f32) -> Option<f32> {
    let mut dx = 0.;
    let mut sum = 0.;
    for layer in current.iter().filter(|l| !l.additive && !l.partial && l.weight > 0.) {
        if !shimmy_layer(layer) { return None; }
        let c = clips.get(&sid(&layer.clip))?;
        let marker = |phase: f32| -> Option<f32> {
            let t = phase * c.phase_period();
            Some(c.align_at(t).0.x + c.grip_reference_at(t)?.0.x)
        };
        let mut step = marker(to)? - marker(from)?;
        if to < from {
            // +69FFC/+6A55C loop. The seam is not a backwards step.
            step += marker(1.)? - marker(0.)?;
        }
        dx += layer.weight * step;
        sum += layer.weight;
    }
    (sum > 0.).then(|| dx / sum)
}

fn grip_idle_layer(layer: &Layer) -> bool {
    !layer.partial && !layer.additive && matches!(layer.clip.as_str(), "ledge-grab-idle-hurt" | "ledge-hang-idle-base")
}

/// 2D6408 (flag 4) → 2D60F8 → 2D5C80 reads 76655CC5 and EB87513F
/// at each node's own phase. In the shared grip frame this is
/// inverse(align * apReference) * align, i.e. inverse(apReference).
/// E5A28 then mixes the *targets* with the live node weights (+228).
/// Restrict this to audited AP pairs. Within +20C94 / +20FE8 / +21180
/// 2E149C → 2E13C4 lerps the two references before inversion. These
/// four grip channels have identity rotations, so weighting their
/// inverse translations is equivalent. Partial/additive layers are not APs.
pub(crate) fn bar_grip_target(machine: &Machine, clips: &HashMap<u32, ClipInfo>, layers: &[Layer]) -> Option<Vec3> {
    let from = machine.previous.map_or(0, |(id, _)| id);
    let enter = sid("ledge-overhead-swing-enter");
    let swing = sid("ledge-overhead-swing");
    let jump = sid("ledge-overhead-swing-jump-long");
    // +99B0/+9968 and +9890 are all AP states (0x44). On a left
    // shuffle the mirrored apReference and the idle AP are on opposite
    // sides of the edge frame. Keep the original interpolation, even
    // when the stick is released. Lateral align travel is owned by s.
    // The support weight can change inside idle without a state
    // change. Missing/unaudited AP channels still use follow_grip.
    let grasp = (shimmy(machine.state) || machine.state == sid("ledge-grab"))
        && layers.iter().any(|l| shimmy_layer(l) || grip_idle_layer(l)
            || (from == sid("fall-grab-edge") && l.clip == "falling-ledge-grab"));
    // 2D6408 also blends the incoming 0x04 against the fading
    // 0x44 idle, possibly still over the vertical 0x46 receiver.
    // Only these injured first-stage APs have been checked here.
    let pulling = machine.state == sid("ledge-climb-up") && from == sid("ledge-grab")
        && layers.iter().any(grip_idle_layer)
        && layers.iter().all(|l| l.partial || l.additive || grip_idle_layer(l)
            || vertical_settle_layer(l)
            || matches!(l.clip.as_str(), "ledge-hang-idle^chest-hurt" | "ledge-grab^ledge-grab-chest-hurt"));
    // +9BF0 -> +9CC8/+9D10: the finished knee stays bound to
    // this same grip. +6AF4C/+6AF70 use pose time for motion too.
    // 2E149C skips the overlay APs, not the fading knee target.
    let rising = from == sid("ledge-climb-up-2") && {
        let mut full = layers.iter().filter(|l| !l.partial && !l.additive && l.weight > 0.);
        matches!((full.next(), full.next(), full.next()), (Some(knee), Some(top), None)
            if knee.clip == "ledge-grab-chest^ledge-grab-knee-hurt" && !knee.looping
                && clips.get(&sid(&knee.clip)).is_some_and(|c| knee.time >= c.phase_period())
                && ((machine.state == sid("climb-onto-1-75m^idle") && top.clip == "ledge-grab-knee^idle")
                    || (machine.state == sid("climb-onto-1-75m^run") && top.clip == "ledge-grab-knee^run")))
    };
    if !(pulling || rising || grasp || from == sid("ledge-grab") && machine.state == enter
        || from == enter && [swing, sid("ledge-shimmy-left"), sid("ledge-shimmy-right")].contains(&machine.state)
        || from == swing && machine.state == jump
        || from == jump && machine.state == sid("ledge-overhead-swing-jump^fall")) {
        return None;
    }
    let mut target = Vec3::ZERO;
    let mut total = 0.;
    for l in layers.iter().filter(|l| !l.partial && !l.additive && l.weight > 0.) {
        // The outgoing corner or vertical settle retains a separate,
        // owner-relative AP. Compose it after moving the new grip.
        if outside_settle_layer(l) || vertical_settle_layer(l) { continue; }
        let c = clips.get(&sid(&l.clip))?;
        let (position, rotation) = c.grip_reference_at(l.time)?;
        let local = rotation.inverse() * -position;
        target += l.weight * local;
        total += l.weight;
    }
    if total > 0. { Some(target / total) } else { None }
}

/// 5ABE90 -> 5AC160 (D74AD8+38, 5A8130) admits only the primary
/// swing. 5AA904 -> 5A83D8 tests normalized phase and the raw Cross
/// *edge* (+928) before it can queue request 1. This does not decide
/// which subsequent physics update can consume the request.
fn bar_release_pending(state: u32, phase: f32, hit: bool, pending: bool) -> bool {
    state == sid("ledge-overhead-swing") && (pending || hit && (0.04..=0.7).contains(&phase))
}

#[cfg(test)]
#[test]
fn player_grip_release_only_queues_during_live_bar_window() {
    let enter = sid("ledge-overhead-swing-enter");
    let swing = sid("ledge-overhead-swing");
    assert!(!bar_release_pending(enter, 0.38, true, false));
    assert!(!bar_release_pending(sid("ledge-overhead-swing-180"), 0.38, true, false));
    assert!(!bar_release_pending(swing, 0.03999, true, false));
    assert!(bar_release_pending(swing, 0.04, true, false));
    assert!(!bar_release_pending(swing, 0.38, false, false));
    assert!(bar_release_pending(swing, 0.7, true, false));
    assert!(!bar_release_pending(swing, 0.70001, true, false));
    assert!(bar_release_pending(swing, 0.8, false, true));
    assert!(!bar_release_pending(enter, 0.38, false, true));
}

/// BCAS20097 5AA6B8 (-1 / entry from rest) and the normal, undamped
/// 5AC0C0 + 5AC1C8 update. This is the release gate's pendulum, not an
/// extra rotation on the pose. 5AC774 binds the unrotated action frame
/// *before* 5AC324 builds the separate visualization transform.
struct BarSweep {
    angle: f32,
    velocity: f32,
    weight: f32,
}

impl BarSweep {
    fn from_rest() -> Self {
        Self { angle: 0., velocity: -3.4, weight: 0. }
    }

    fn step(&mut self, dt: f32) -> bool {
        self.weight = 2_f32.mul_add(dt, self.weight).min(1.);
        self.velocity = dt.mul_add(-9.8 * self.angle.sin(), self.velocity);
        self.angle = dt.mul_add(self.velocity, self.angle);
        // 5AC788. For this entry only the velocity remains negative
        // until after the .50 s inherited-pose blend has completed:
        // the gate therefore sees the unblended angle. Direct entry
        // and 180 re-entry have different initial conditions.
        self.velocity > 0. && self.angle > 0. && self.weight > 0.9
    }
}

#[cfg(test)]
#[test]
fn player_grip_release_forward_gate_matches_original_update() {
    // tools/replay_nd_bar_hand_landing.py: initial conditions, actual
    // timer, integration and branch. Not a test of the receiver query.
    for (dt, first, angle, velocity) in [
        (0.016, 69, 0.037300423, 3.4009204),
        (1. / 30., 33, 0.024111155, 3.4031036),
        (1. / 60., 66, 0.023711078, 3.4011269),
    ] {
        let mut sweep = BarSweep::from_rest();
        for tick in 1..=first {
            assert_eq!(sweep.step(dt), tick == first, "dt={dt}, tick={tick}");
            assert!(sweep.velocity <= 0. || sweep.weight == 1.);
        }
        assert!((sweep.angle - angle).abs() < 1e-5);
        assert!((sweep.velocity - velocity).abs() < 1e-5);
    }
}

/// Fallback only for unclassified/direct entries without a known
/// initial angular velocity. Find the sweep that meets the launch pose.
/// Starting the release anywhere in the loop can move the root metres in
/// a single tick. The two motions have different clip-space origins.
pub(crate) fn bar_release_phase(c: &ClipInfo, jump: &ClipInfo) -> Option<f32> {
    if c.fps<=0. || jump.fps<=0. {return None;}
    let start=bar_relative_root(jump,0.)?;
    let forward=bar_relative_root(jump,1./jump.fps)?-start;
    (0..c.align.len().checked_sub(1)?).filter_map(|i| {
        let a=bar_relative_root(c,i as f32/c.fps)?;
        let v=bar_relative_root(c,(i+1) as f32/c.fps)?-a;
        if v.dot(forward)<=0. {return None;}
        let t=((start-a).dot(v)/v.length_squared().max(1e-8)).clamp(0.,1.);
        Some(((a+t*v-start).length_squared(),(i as f32+t)/c.fps))
    }).min_by(|a,b| a.0.total_cmp(&b.0)).map(|(_,time)|time)
}

/// The root of the heaviest clip now: its name, `align` and reference.
#[derive(Clone, Debug, PartialEq)]
pub struct Root {
    pub clip: String,
    pub align: (Vec3, Quat),
    /// `align` one frame earlier.
    pub before: (Vec3, Quat),
    pub ap: Option<(Vec3, Quat)>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Layer {
    pub clip: String,
    /// Retain sampling mode while fading an earlier state's pose out.
    pub looping: bool,
    pub time: f32,
    pub weight: f32,
    pub additive: bool,
    pub partial: bool,
}

/// The two injured pipe subtrees use a unit-weight joint-local offset,
/// not an extra contribution on top of the final crossfade. BCAS20097
/// anim-player +10383C / +103984 and +23994 (01000100), 2E1044 →
/// 2CFCA8 mode 2 → IceAnimation 7540/4A60. Require an intact adjacent
/// pair, including the common outer weight. Other actions are unaudited.
pub(crate) fn pipe_joint_delta(layers: &[Layer], i: usize) -> bool {
    let Some([base, delta]) = i.checked_sub(1).and_then(|j| layers.get(j..=i)) else { return false };
    base.clip == "idle-base-noarms" && !base.additive && !base.partial &&
        delta.additive && !delta.partial && base.weight == delta.weight &&
        matches!(delta.clip.as_str(), "hurt-wall-pipe-idle" | "hurt-wall-pipe-idle^climb")
}

/// 2E7FC8 clears the channel deltas before 2E4318 samples the old and
/// new phases. 2EDBA0 composes the two *changes* per node and then blends
/// nodes, not the difference of two blended poses. 685CB8 advances the
/// spline by that vector's length. 2D6408 separately places the body
/// using the inverse of the live apReference in that grip frame.
///
/// The installed injured and ordinary ascents both use translation-only
/// channels on these resolved leaves, including their idle-to-climb
/// crossfade. Other stages, a mixed stance, slide and exit are not covered.
pub(crate) fn fixed_pipe_step(
    clips: &HashMap<u32, ClipInfo>, layers: &[Layer], seconds: f32,
) -> Option<(f32, Vec3)> {
    let mut delta = Vec3::ZERO;
    let mut reference = Vec3::ZERO;
    let mut weight = 0.;
    let mut injured = None;
    for l in layers.iter().filter(|l| l.weight > 0.) {
        if l.clip == "idle-base-noarms" { continue; }
        let hurt = match l.clip.as_str() {
            "hurt-wall-pipe-idle" | "hurt-wall-pipe-idle^climb" | "hurt-wall-pipe-climb" => true,
            "wall-pipe-idle" | "wall-pipe-idle^climb" | "wall-pipe-climb" => false,
            _ => return None,
        };
        if injured.replace(hurt).is_some_and(|previous| previous != hurt) { return None; }
        let c = clips.get(&sid(&l.clip))?;
        let at = c.grip_time(l.time);
        let (ap, rot) = c.grip_reference_at(at)?;
        reference += (rot.inverse() * ap) * l.weight;
        weight += l.weight;
        let marker = |t| -> Option<Vec3> {
            Some(c.align_at(t).0 + c.grip_reference_at(t)?.0)
        };
        // The clip clock wraps by key intervals. Never count the reset
        // from the final authored grip to frame zero as another reach.
        let previous = at - seconds;
        let mut step = marker(at)? - marker(previous.max(0.))?;
        if previous < 0. && c.looping && c.phase_period() > 0. {
            let end = c.phase_period();
            step += marker(end)? - marker((end + previous).max(0.))?;
        }
        delta += step * l.weight;
    }
    (weight > 0.).then(|| (delta.length() / weight, reference / weight))
}

/// PPU 2E4318 -> 2EDBA0. Both installed push leaves have translation-only
/// align tracks and a constant half-turn apReference. The two channel
/// changes are local to their own start rotations. Adding the two world
/// translations would discard the side-to-side component of move-cover-m.
/// Each auto successor starts a fresh cycle, never count the phase reset.
pub(crate) fn push_motion(
    clips: &HashMap<u32, ClipInfo>,
    layers: &[Layer],
    advance: f32,
) -> Option<f32> {
    let l = layers
        .iter()
        .find(|l| matches!(l.clip.as_str(), "move-cover" | "move-cover-m"))?;
    ap_motion(clips.get(&sid(&l.clip))?, l, advance)
}

fn ap_motion(c: &ClipInfo, l: &Layer, advance: f32) -> Option<f32> {
    let period = c.phase_period();
    if period <= 0. || advance <= 0. || advance > period {
        return None;
    }
    let changes = |from: f32, to: f32| -> Option<Vec3> {
        let (a, r) = c.align_at(from);
        let (b, _) = c.align_at(to);
        let (s, q) = c.grip_reference_at(from)?;
        let (t, _) = c.grip_reference_at(to)?;
        Some(r.inverse() * (b - a) + q.inverse() * (t - s))
    };
    let from = l.time - advance;
    let mut delta = changes(from.max(0.), l.time)?;
    if from < 0. {
        delta += changes(period + from, period)?;
    }
    Some(delta.length() * l.weight)
}
/// Lateral-only fallback for the remaining fixed-pipe states.
pub(crate) fn presented_pipe_plane(clips:&HashMap<u32,ClipInfo>, layers:&[Layer])->Option<glam::Vec2> {
    let mut plane=glam::Vec2::ZERO;
    let mut weight=0.;
    for l in layers.iter().filter(|l| l.weight>0.) {
        let Some(c)=clips.get(&sid(&l.clip)).filter(|c|!c.pipe_plane.is_empty()) else {continue};
        let x=(l.time*c.fps.max(1.)).clamp(0.,(c.pipe_plane.len()-1)as f32);
        let i=x as usize;
        plane+=c.pipe_plane[i].lerp(c.pipe_plane[(i+1).min(c.pipe_plane.len()-1)],x.fract())*l.weight;
        weight+=l.weight;
    }
    (weight>0.).then(||plane/weight)
}

/// Frontal jump samples from sub_52B1FC. Coordinates are metres in the
/// departure edge frame. Positive local X uses the mirrored lateral clip.
const LEDGE_JUMPS: &[(&str, f32, f32)] = &[
    ("ledge-jump-up-long", 0., 2.5),
    ("ledge-jump-up-short", 0., 1.),
    ("ledge-jump-up-right-short", 0.707, 0.707),
    ("ledge-jump-up-right-long", 1.785, 1.667),
    ("ledge-jump-right-long", 2.5, 0.),
    ("ledge-jump-right-short", 1., 0.),
    ("ledge-jump-down-right-grab", 1.783, -1.665),
    ("ledge-jump-down-right-grab-short", 0.707, -0.707),
    ("ledge-jump-down-grab", 0., -2.5),
    ("ledge-jump-down-grab-short--tmp", 0., -1.),
];
const JUMP_PARTS: [&str; 3] = ["", "--mid", "--end"];
const JUMP_LEAVES: [u32; 3] = [sid("ledge-jump-up-long"), sid("ledge-jump-up-long--mid"), sid("ledge-jump-up-long--end")];

// 52B1FC: logical movement selectors, not literal animation IDs.
const SUPPORTED_OUTSIDE: [&str; 3] = [
    "ledge-grab-handheld^corner-90-out",
    "ledge-grab-handheld^corner-90-out--mid",
    "ledge-grab-handheld^corner-90-out--end",
];

pub(crate) fn ledge_jump_clips(wanted: &mut std::collections::HashSet<u32>, mirrored: &mut std::collections::HashSet<u32>) {
    // 6D4B40 stores this nominal target independently of the
    // movement and support selectors used later by ledge-grab-climb.
    wanted.insert(sid("jump-up-2-75m"));
    for name in SUPPORTED_OUTSIDE {
        for id in [sid(name), sid(&format!("{name}-hurt"))] {
            wanted.insert(id);
            mirrored.insert(id);
        }
    }
    for &(name, x, _) in LEDGE_JUMPS {
        for part in JUMP_PARTS {
            let id = sid(&format!("{name}{part}"));
            wanted.insert(id);
            if x > 0. || name.starts_with("ledge-jump-up-") { mirrored.insert(id); }
        }
    }
}

/// 596814 → 5A48DC → 52CB1C (BCAS20097). The AA/AB/BA/BB
/// leaves share a predicted grip, not four independently fitted arcs.
#[derive(Clone, Copy, Debug)]
struct UpwardJump {
    rows: [[u32; 3]; 4],
    mirror: u32,
    angle: f32,
    reach: f32,
    predicted: Vec3,
}

fn jumping(id: u32) -> bool {
    id == sid("ledge-jump-begin") || id == sid("ledge-jump-mid") || id == sid("ledge-jump-end")
}

impl UpwardJump {
    fn resolve(graph: &mut Graph, clips: &HashMap<u32, ClipInfo>, f: &Frame) -> Result<Option<Self>> {
        if !f.jump_frames_ready || f.ledge_support != Some(LedgeSupport::Braced)
            || !["walk-hurt", "run-hurt"].iter().any(|m| graph.movement_index(sid(m)) == Some(f.movement)) {
            return Ok(None);
        }
        let Some(d) = f.ledge_jump_offset else { return Ok(None); };
        let radius = d.truncate().length();
        // Only the verified top sector and 598A00 blended path. Leave
        // the alternate controller, ladders and free hangs alone.
        if !d.is_finite() || d.x.abs() >= d.y || d.z < -radius { return Ok(None); }
        let dir = d.truncate().abs() / radius;
        let a = dir.y.min(1.).acos();
        let b = ((dir.x + dir.y) * std::f32::consts::FRAC_1_SQRT_2).min(1.).acos();
        let angle = a / (a + b);
        let reach = ((radius - 1.) / 1.5).clamp(0., 1.);
        let (mirror, side, suffix) = if d.x < 0. { (0, -1., "") } else { (7, 1., crate::anim::MIRROR_SUFFIX) };
        let straight = Vec3::Y.lerp(Vec3::Y * 2.5, reach);
        let diagonal = Vec3::new(side * 0.707, 0.707, 0.).lerp(Vec3::new(side * 1.785, 1.667, 0.), reach);
        graph.set_inputs(&Inputs { instance: vec![(36, LedgeSupport::Braced as u32), (48, f.movement), (52, f.weapon)], ..Default::default() })?;
        let mut rows = [[0; 3]; 4];
        for (row, name) in rows.iter_mut().zip(["up-short", "up-long", "up-right-short", "up-right-long"]) {
            for (slot, part) in row.iter_mut().zip(JUMP_PARTS) {
                let name = format!("ledge-jump-{name}{part}");
                *slot = graph.resolve_movement_clip(sid(&name))?;
                if *slot != sid(&name) || !clips.get(&sid(&format!("{name}{suffix}")))
                    .is_some_and(|c| !c.grip_reference.is_empty() && c.phase_period() > 0.) {
                    return Ok(None);
                }
            }
        }
        Ok(Some(Self { rows, mirror, angle, reach, predicted: straight.lerp(diagonal, angle) }))
    }

    fn publish(&self, inputs: &mut Inputs) {
        // +9DE8/+9E30 sample four rows, +9E78 reads only +216.
        // 5A4E08 switches the end slot past half reach.
        for (j, row) in self.rows.iter().enumerate() {
            for (i, &id) in row.iter().enumerate() {
                inputs.instance.push((240 + (j * 12 + i * 4) as u32, id));
            }
        }
        for i in 0..3 {
            let slot = usize::from(i == 2 && self.reach > 0.5);
            let off = 4 * i as u32;
            inputs.instance.extend([(208 + off, self.rows[slot][i]), (220 + off, self.mirror & (1 << i))]);
        }
        inputs.instance.extend([(232, self.angle.to_bits()), (236, self.reach.to_bits())]);
    }
}

fn ledge_jump_parts(offset: Vec3, clips: &HashMap<u32, ClipInfo>) -> Option<[u32; 3]> {
    LEDGE_JUMPS.iter().filter_map(|&(name, x, y)| {
        let mirror = if x > 0. && offset.x > 0. { crate::anim::MIRROR_SUFFIX } else { "" };
        let ids = JUMP_PARTS.map(|part| sid(&format!("{name}{part}{mirror}")));
        let score = (offset.x.abs() - x).powi(2) + (offset.y - y).powi(2);
        ids.iter().all(|id| clips.contains_key(id)).then_some((score, ids))
    }).min_by(|a, b| a.0.total_cmp(&b.0)).map(|(_, ids)| ids)
}

/// Named DC *trees*, not clip names. 0x67a6d8 reads these IDs at
/// 0xb50a10 and starts one on the shot component, not the locomotion machine.
/// The matching leaves in proto.pak have actual native additive flags.
pub(crate) const RUN_SHOT_TREES:[&str;3]=["flinch-run-a1","flinch-run-a2","flinch-run-a3"];
#[derive(Clone, Debug)]
struct RunShotLayer { tree:u32, elapsed:f32, weight:f32 }

/// One frame of input.
#[derive(Clone, Debug, Default)]
pub struct Frame {
    pub off_balance:Option<Vec3>,
    /// Authored stationary perch (0x663e38), distinct from crouched cover.
    pub perch_heading:Option<f32>,
    /// 662AD0: preview of a pointable edge, not permission to launch.
    pub perch_point: bool,
    /// Ordinary on-foot Vault. Separate from a climbable ledge and from
    /// the armed/parented variants of the skill.
    pub vault: Option<VaultTarget>,
    /// F71400 rear knee transfer, independent of vault and ground jump.
    pub knee: Option<KneeTarget>,
    /// Ground acquisition of a lateral walk constrained to an action spline.
    pub wall_shimmy: Option<WallShimmyTarget>,
    /// 700188: short landing probe for an active vault^fall.
    pub vault_floor_contact: bool,
    /// A native ground-targeted ledge launch. It is not the air catch.
    pub ground_ledge:Option<(&'static str,f32)>,
    pub ground_ledge_finished:bool,
    /// 6CA3A0 → 6EFD80, driven by D81108, independent of ANIM duration.
    pub ground_ledge_phase: Option<f32>,
    pub top_ledge_drop: Option<&'static str>,
    /// Unconsumed grounded Circle after other retail actions.
    pub ground_evade: bool,
    pub ground_evade_allowed: bool,
    pub ground_ledge_valid:bool,
    /// Desired world heading (radians, as `yaw`) while the stick is held.
    pub heading: Option<f32>,
    /// BCAS20097 turn-only script controller. Never an ordinary move stick.
    pub(crate) uc2_script_turn: Option<(u64, glam::Vec2)>,
    /// 6C7F38 gates the in-place fallback, not all uses of Cross.
    pub in_place_jump_disabled: bool,
    /// 300 Hz game clock, independent of the host presentation rate.
    pub jump_tick: i64,
    pub shorter_jumps: bool,
    pub scripted_jump: bool,
    pub jump: bool,
    pub grounded: bool,
    /// Filtered pad before camera, scripted heading and walk/run mapping.
    pub jump_pad: [f32; 2],
    /// Signed world Y velocity, before the contact zeros vertical motion.
    pub vertical_velocity: f32,
    /// Metres dropped since leaving the ground.
    pub dropped: f32,
    /// Airborne with an edge in reach of the hands.
    pub grab: bool,
    /// While hanging: sideways input (+1 right), forward input over a
    /// standable top, the drop input, and a jump to another edge.
    pub lateral: f32,
    /// Ordinary type-2 motion only. Special actions keep their own tests.
    pub shimmy_input: Option<ShimmyInput>,
    pub climb: bool,
    pub drop: bool,
    pub leap: bool,
    pub ledge_jump_offset: Option<Vec3>,
    /// Both moving rail frames resolved, with no pending facing correction.
    pub jump_frames_ready: bool,
    pub pipe_request: Option<u32>,
    /// Original fixed-pipe long backward leap; not a free jump or a generic ledge hop.
    pub pipe_reverse_start: bool,
    pub pipe_reverse_landed: bool,
    /// 6F7240 landing skill result, not the ordinary falling grab.
    pub bar_landing: Option<BarLanding>,
    /// Ground rise per metre ahead.
    pub slope: f32,
    pub movement: u32,
    /// Neutral UC3 run state's selected full-body overlay leaf.
    pub(crate) uc3_stealth_ground: Option<crate::uc3_movement_profile::StealthGround>,
    pub ground_speed: f32,
    pub weapon: u32,
    pub seconds: f32,
    /// Take cover of this kind (0 high-left, 1 high-right, 2 low-left, 3
    /// low-right), or leave cover.
    pub cover: Option<u8>,
    /// 56D288 stationary fixed-edge entry: the exact requested anim-state
    /// SID, not the reference motion that 552500 selects for the phase.
    pub scripted_cover_entry: Option<(u32,f32)>,
    /// Only active for the actual selected fixed low cover feature. Signed in the wall/goal frame.
    pub low_cover_stick: Option<f32>,
    /// 55F844 → 55EC7C → EdgeExitForward action, not generic cover release.
    pub low_cover_forward: Option<u32>,
    /// 558168 and 553C70 are both true on the selected moving feature.
    pub edge_push: bool,
    /// Projected edge height and whether AP +Z is still held.
    pub edge_climb: Option<(f32, bool)>,
    pub uncover: bool,
    /// While hanging: step to the hand hold above (+1) or below (−1)
    /// (wall and ladder climbing, `climb-up-lh/rh`, `climb-down-lh/rh`).
    pub step: i8,
    /// Native inner/outer corner transition request when both rail endpoints meet.
    pub corner: Option<u32>,
    /// 59F7F0: an ordinary outside turn with both walls supporting the feet.
    pub braced_corner: bool,
    /// Deep water at the player's position, and the sprint input.
    pub swim: bool,
    pub movement_fast: bool,
    /// Aiming (the camera's yaw to face), throwing a grenade, a melee
    /// strike, a hit taken (side: −1 left, 0 front, 1 right) and death
    /// (the death state to play).
    pub aim: Option<f32>,
    /// Actual presented view when the braced side-aim branch is admitted.
    pub edge_aim_view: Option<Vec3>,
    pub throw: bool,
    pub melee: bool,
    pub hurt: Option<i8>,
    /// Ordinary projectile impact. Unlike melee/explosion it is not the
    /// full-body generic-reaction state, even during a landing/transition.
    pub bullet_hit:bool,
    pub death: Option<&'static str>,
    /// A free rope within reach of the hands while airborne; on a rope,
    /// the swing's angular velocity (rad/s, + forward) and the release.
    pub rope_grab: bool,
    pub rope_swing: f32,
    /// Fraction of the current quarter swing. None at rest or off the rope.
    pub rope_phase: Option<f32>,
    /// The held edge is a free-standing bar (no wall under it).
    pub bar: bool,
    /// A verified overhead receiver, not a general-purpose ledge jump.
    pub bar_stride: Option<f32>,
    /// Current ledge support, independent of overhead-swing clearance.
    pub ledge_support: Option<LedgeSupport>,
    /// A wall right ahead during a long jump.
    pub wall_ahead: bool,
    /// A wall rope in reach: grab it from the air (`jump^wall-rope-idle`)
    /// or from the ground at its foot (`wall-rope-enter-bottom-grab`); on
    /// it, the climb input (+1 up, −1 down) and whether the top or the
    /// bottom is reached.
    pub wall_rope_grab: Option<bool>,
    pub wall_rope_climb: i8,
    /// Holding up at a locked top is not a neutral stick (6A04B4).
    pub wall_rope_up_blocked: bool,
    pub wall_rope_top: bool,
    pub wall_rope_bottom: bool,
    /// The sideways swing rate on a wall rope (rad/s, + toward the
    /// player's right).
    pub wall_rope_swing: f32,
    pub wall_rope_turn: bool,
    pub wall_rope_target: bool,
    pub wall_rope_linear_speed: f32,
    pub wall_rope_left: bool,
    pub rope_transfer: Option<RopeTransfer>,
    /// Land hard whatever the drop (`player-force-hard-land`).
    pub hard_land: bool,
}

#[derive(Clone, Debug, Default)]
pub struct Step {
    pub layers: Vec<Layer>,
    pub(crate) basic_motion: Option<JumpMotion>,
    /// Ground speed along `yaw`.
    pub speed: f32,
    /// Upward velocity to apply (a jump take-off).
    pub lift: Option<f32>,
    pub state: Option<String>,
    pub mode: Mode,
    pub root: Option<Root>,
}

/// The incoming state can interrupt an unfinished transition into
/// ledge-grab. The older node still blends underneath that pair
/// (2E7FC8 -> 2E2A5C). Its shuffle is held by flag 4 or its one-shot
/// corner or vertical action has already reached its last sample.
struct GripTail {
    last: Vec<Layer>,
    edge: Transition,
    elapsed: f32,
}

/// BCAS20097 6F54F0's slot-0 task carries D72208 (pose request)
/// and D72098 (motion). Retain the predecessor beyond the pose fade:
/// it still drives 2D6B60 when no jump is visible on the skeleton.
#[derive(Clone, Copy)]
struct GroundLanding {
    target: u32,
    jump_time: Option<f32>,
}

/// Measured endpoints of a single settled ordinary AnimSet leaf
/// within one actual Animator tick. It does not grant a motion write.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct OrdinaryAlignStep {
    pub(crate) seconds: f32,
    pub(crate) before: f32,
    pub(crate) after: f32,
    pub(crate) local: Vec3,
}

/// Weak identity of the Actor, drawable and exact Stage lifetime that
/// owns a verified ordinary NPC base Animator. It is not a state SID.
pub(crate) type NpcBaseLife = (u32, u32, u64);

/// 2D50E8 -> 2E67C0 -> 2E3610: the installed zero-blend initial
/// base job. These are controller fields, before any pose layers are
/// made. Only the birth sample is represented; transitions need a
/// separate +220/+224 motion accumulator and cannot borrow this sample.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct InitialNpcJob {
    pub(crate) life: NpcBaseLife,
    pub(crate) state: u32,
    pub(crate) primary: u32,
    pub(crate) rate: f32,
    pub(crate) motion: f32,
    pub(crate) phase: f32,
}

impl InitialNpcJob {
    pub(crate) fn releases_birth(self) -> bool {
        if self.state == 0x34a9_9977 { self.phase > 0.899_999_976_158_142_1_f32 }
        else { self.motion >= 0.999_899_983_406_066_9_f32 }
    }
}

/// Presents an `anim-actor` state machine: the current state's tree
/// evaluated each frame, its clips phase-locked to the heaviest one (whose
/// length times the state for `auto`), and the previous state's clips
/// faded out over the transition's fade time. Shared by the player and
/// the NPCs; `map` turns tree leaves into clips (an NPC's anim set).
pub struct Animator {
    /// EdgePush action +24, and the current action channel +248.
    push_channel: Option<(i64, f32)>,
    npc_birth_life: Option<NpcBaseLife>,
    initial_npc_job: Option<InitialNpcJob>,
    npc_birth_released: bool,
    pub machine: Machine,
    current: Vec<Layer>,
    previous: Vec<Layer>,
    fade_time: f32,
    duration: f32,
    /// State ID and bound primary CD. Its cadence need not belong to
    /// any visible leaf. Keep it until a state rebind, not a pose tick.
    primary: Option<(u32, u32)>,
    /// The heaviest non-additive clip and its time.
    main: Option<(u32, f32)>,
    requested_entry_phase: Option<(u32,f32)>,
    ordinary_slot_blend: Option<(u32, crate::anim_state::Transition, bool)>,
    ordinary_align: Option<OrdinaryAlignStep>,
    guard_ordinary_pose: Option<NpcBaseLife>,
    bar_contact: bool,
    landing: Option<GroundLanding>,
    grip_tail: Option<GripTail>,
    pub(crate) shimmy_dx: Option<f32>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BarLanding {
    Braced,
    FreeHang,
}

pub(crate) fn scripted_ap_entry_weight(elapsed: f32) -> f32 {
    // 230518 → 2E7C38 curve 2; both +216 and +228 use .3 s, but
    // they are independently calculated. Neither is a normalized clip phase.
    let t = (elapsed / 0.3).clamp(0., 1.);
    t * t * (3. - 2. * t)
}

impl Animator {
    /// The length of the bound state clip (0 before the first pose).
    pub fn clock_duration(&self) -> f32 {
        self.duration
    }

    pub fn new(machine: Machine) -> Self {
        Self { machine, push_channel: None, npc_birth_life: None, initial_npc_job: None, npc_birth_released: false, current: Vec::new(), previous: Vec::new(), fade_time: 0., duration: 0., primary: None, main: None, requested_entry_phase: None, ordinary_slot_blend: None, ordinary_align: None, guard_ordinary_pose: None, bar_contact: false, landing: None, grip_tail: None, shimmy_dx: None }
    }

    /// The cold constructor is observed once per weak Actor, including
    /// rejected or unavailable sources; later idle cannot impersonate a
    /// successful earlier birth. Unsupported actors retain their old pose.
    pub(crate) fn observe_npc_birth(&mut self, life: NpcBaseLife) -> bool {
        if self.npc_birth_life == Some(life) { return false; }
        self.npc_birth_life = Some(life);
        self.initial_npc_job = None;
        self.npc_birth_released = false;
        true
    }

    pub(crate) fn bind_initial_npc_base(&mut self, life: NpcBaseLife, state: u32,
        primary: u32, clip: &ClipInfo) -> bool {
        let rate = clip.fps * clip.phase_per_frame;
        if self.npc_birth_life != Some(life) || self.initial_npc_job.is_some()
            || self.npc_birth_released || !matches!(state, 0x1804_c26f | 0x9edc_41ef)
            || sid(&clip.name) != primary || !(clip.phase_period() > 0.)
            || !rate.is_finite() || rate <= 0.
        { return false; }
        *self = Self::new(Machine { state, time: 0., previous: None, fade: 0. });
        self.npc_birth_life = Some(life);
        self.initial_npc_job = Some(InitialNpcJob { life, state, primary, rate, motion: 1., phase: 0. });
        true
    }

    /// 1CE988 only observes the live head. Do not use `self.current`,
    /// `fade_time` or the normalized weight of a displayed leaf.
    pub(crate) fn release_initial_npc_birth(&mut self, life: NpcBaseLife) -> Option<InitialNpcJob> {
        let head = self.initial_npc_job?;
        if self.npc_birth_released || self.npc_birth_life != Some(life) || head.life != life
            || self.machine.state != head.state || self.machine.previous.is_some() || self.machine.time != 0.
            || !head.releases_birth()
        { return None; }
        self.npc_birth_released = true;
        Some(head)
    }

    /// Exact prepared ordinary base. An overlapping transition or a
    /// matching state SID without a bound/sampled leaf is not free slot0.
    pub(crate) fn ordinary_slot_sample(&self, clip_id: u32, clip: &ClipInfo) -> Option<f32> {
        let (bound, time) = self.main?;
        let layer = self.single_motion_layer()?;
        let phase = time / clip.phase_period();
        (self.ordinary_slot_blend.as_ref().is_none_or(|(_, edge, pending)| !pending && self.fade_time >= edge.fade) && self.previous.is_empty() && self.grip_tail.is_none()
            && bound == clip_id && layer.clip == clip.name
            && (0. ..=1.).contains(&phase)).then_some(phase)
    }

    pub(crate) fn owns_ordinary_slot_graph(&self, from: u32, edge: &crate::anim_state::Transition) -> bool {
        self.machine.state == edge.target && self.machine.fade == edge.fade
            && self.machine.previous.is_some_and(|(state,_)| state == from)
            && self.ordinary_slot_blend.as_ref().is_some_and(|(owner, bound, _)| *owner == from && bound == edge)
    }

    pub(crate) fn release_ordinary_slot_graph(&mut self) {
        self.ordinary_align = None;
        if let Some((_, _, pending_pose)) = self.ordinary_slot_blend.take() && pending_pose {
            self.requested_entry_phase = None;
        }
    }

    pub(crate) fn observed_ordinary_align(&self) -> Option<OrdinaryAlignStep> {
        let sample = self.ordinary_align?;
        (self.ordinary_slot_blend.is_some() && self.main == Some((sid("res-sprint-no-gun"), sample.after)))
            .then_some(sample)
    }

    /// The prior normalized phase is an independent source sample,
    /// not the row's entry field. Retaining the same node must not
    /// call force, touch the fade, or create an animation owner.
    pub(crate) fn dispatch_ordinary_slot_graph(
        &mut self, from: u32, selection: &crate::anim_state::OrdinarySprintEdge,
        clip_id:u32, clip:&ClipInfo, expected_phase:f32,
    ) -> bool {
        use crate::anim_state::OrdinarySprintEdge::{Bind,Retain};
        if self.machine.state!=from || self.ordinary_slot_sample(clip_id,clip)!=Some(expected_phase) {
            return false;
        }
        match selection {
            Retain(edge) => edge.target==from,
            Bind { edge, inherit_phase } => {
                self.machine.force(edge.target, edge.fade);
                self.ordinary_align = None;
                self.requested_entry_phase = Some((edge.target, if *inherit_phase { expected_phase } else { edge.entry }));
                self.ordinary_slot_blend = Some((from, edge.clone(), true));
                true
            }
        }
    }

    pub(crate) fn scripted_ap_sprint_sample(&self) -> Option<f32> {
        if self.machine.state != sid("s_ambient-sprint") || !self.previous.is_empty() { return None; }
        let layer = self.single_motion_layer()?;
        (layer.clip == "res-sprint-no-gun" && layer.weight == 1. && layer.time.is_finite())
            .then_some(layer.time)
    }

    pub(crate) fn scripted_ap_outgoing(&self) -> Option<&Layer> {
        let (state, _) = self.machine.previous?;
        if state != sid("s_ambient-sprint") || self.machine.state != sid("s_scripted-ap-enter")
            || !self.previous.is_empty() || self.grip_tail.is_some() {
            return None;
        }
        let l = self.single_motion_layer()?;
        (l.clip == "res-sprint-no-gun" && l.weight == 1. && l.time.is_finite()).then_some(l)
    }

    pub(crate) fn scripted_ap_entry_clock(&self, clip: u32) -> Option<(f32, f32)> {
        let (id, t) = self.main?;
        (id == clip && self.machine.state == sid("s_scripted-ap-enter")
            && self.machine.previous.is_some_and(|(old, _)| old == sid("s_ambient-sprint"))
            && self.machine.fade == 0.3 && self.fade_time.is_finite()
            && self.fade_time >= 0. && t.is_finite()).then_some((self.fade_time, t))
    }

    pub(crate) fn scripted_ap_exit_phase(&self, clip: u32, data: &ClipInfo) -> Option<f32> {
        let (current, _) = self.main?;
        let period = data.phase_period();
        (self.machine.state == sid("s_scripted-ap-exit") && current == clip
            && period > 0. && period == self.duration && self.machine.time.is_finite())
            .then(|| (self.machine.time / period).clamp(0., 1.))
    }

    pub(crate) fn scripted_ap_return_sample(&self) -> Option<f32> {
        let (id, time) = self.main?;
        (self.machine.state == sid("s_ambient-sprint")
            && id == sid("res-sprint-no-gun") && time.is_finite()).then_some(time)
    }

    fn single_motion_layer(&self) -> Option<&Layer> {
        let mut layers = self.current.iter().filter(|l| !l.additive && !l.partial && l.weight > 0.);
        let layer = layers.next()?;
        layers.next().is_none().then_some(layer)
    }

    pub(crate) fn observe_guard_ordinary_pose(&mut self, owner: Option<NpcBaseLife>) {
        self.guard_ordinary_pose = owner.filter(|_| self.machine.state == sid("s_ambient-idle")
            && self.single_motion_layer().is_some());
    }

    /// Install only a genuine previous ordinary idle. Returning the
    /// prior state lets present retain its sampled pose on this tick.
    pub(crate) fn enter_unarmed_awareness(
        &mut self, owner:NpcBaseLife, edge: &Transition, old: &ClipInfo,
    ) -> Option<u32> {
        let from = sid("s_ambient-idle");
        if self.guard_ordinary_pose != Some(owner) || self.machine.state != from || edge.target != sid("s_aware-idle")
            || edge.request != sid("aware") || edge.entry != 0.
            || self.current.len() >= crysirror_scene::components::MAX_ANIMATION_LAYERS
            || self.single_motion_layer()?.weight != 1.
            // Ambient's two real logical aliases resolve to null-add.
            // Keep their separate samples; never evict a real pose to fit.
            || self.current.iter().any(|l| l.additive && l.clip != "null-add" || l.partial)
            || self.ordinary_slot_sample(sid(&old.name), old).is_none()
        { return None; }
        self.guard_ordinary_pose = None;
        self.machine.force(edge.target, edge.fade);
        Some(from)
    }

    fn begin_ground_landing(&mut self, target: u32) {
        let jump_time = self.single_motion_layer()
            .filter(|l| l.clip == "jump-long" && self.previous.is_empty())
            .map(|l| l.time);
        self.landing = Some(GroundLanding { target, jump_time });
        self.machine.force(target, 0.2); // DC237C: +216, not +228.
    }

    pub(crate) fn ground_landing_active(&self) -> bool {
        self.landing.is_some_and(|l| l.target == self.machine.state)
    }

    /// 2E4318 samples raw align per node. 2E2A5C → 2D6B60 blends
    /// their differences on the separate +228 motion curve. These
    /// five one-shots have identity align rotation/no phase callback.
    /// A third predecessor or a different binding is not this fixture.
    pub(crate) fn ground_landing_step(
        &self, clips: &HashMap<u32, ClipInfo>, seconds: f32, yaw: f32,
    ) -> Option<Vec3> {
        let landing = self.landing.filter(|l| l.target == self.machine.state)?;
        let layer = self.single_motion_layer()?;
        if !matches!(layer.clip.as_str(),
            "land-med^run-stumble" | "land-hard^run-stumble" | "land-med^idle" | "land-hard^idle"
        ) { return None; }
        let delta = |name: &str, t: f32| {
            let c = clips.get(&sid(name)).filter(|c| c.align.len() > 1)?;
            Some(c.align_at(t).0 - c.align_at(t - seconds).0)
        };
        let incoming = delta(&layer.clip, layer.time)?;
        let t = self.fade_time;
        let local = if t < 0.4 { // DC2360
            delta("jump-long", landing.jump_time? + t)?.lerp(incoming, t / 0.4)
        } else { incoming };
        let mut world = Quat::from_rotation_y(yaw) * local; // 52AE9C → actor+592
        world.y = world.y.min(0.); // 4FD9E8 only removes upward motion.
        Some(world)
    }

    /// A transition record can outlive its posed contributor. Query the
    /// actual library state when a controller needs homogeneous flags.
    pub(crate) fn unmixed_state(&self) -> Option<u32> {
        (!self.current.is_empty() && self.previous.is_empty() && self.grip_tail.is_none())
            .then_some(self.machine.state)
    }

    /// The fixed-pipe handoff audited here starts from a single live
    /// primary node. A multi-layer transition requires its own clocks.
    pub(crate) fn pipe_climb_node(&self) -> Option<&Layer> {
        let [node] = self.current.as_slice() else { return None };
        (self.machine.state == sid("stiff-vine-climb") && self.previous.is_empty()
            && !node.partial && !node.additive && node.weight == 1.).then_some(node)
    }

    /// Single outgoing +99B0 / +9968 node. Reuse the two live component
    /// references, not the heaviest leaf or the incoming locator's AP.
    pub(crate) fn shimmy_target(&self, clips: &HashMap<u32, ClipInfo>) -> Option<(u32, Vec3)> {
        if !shimmy(self.machine.state) || !self.previous.is_empty()
            || self.current.iter().any(|l| l.weight > 0. && !l.partial && !l.additive && !shimmy_layer(l)) {
            return None;
        }
        Some((self.machine.state, bar_grip_target(&self.machine, clips, &self.current)?))
    }

    /// 6ED1B8 reads the primary state ID and 2E2728 reads weight +228.
    pub(crate) fn bar_fall_ready(&self) -> bool {
        self.machine.state == sid("ledge-overhead-swing-jump^fall") && self.previous.is_empty()
    }

    pub(crate) fn settling_bar_landing(&self) -> bool {
        self.bar_contact && self.machine.state == sid("ledge-grab")
    }

    /// 6CFC70 → 2E7C38: the grip is live on the first update, yet
    /// 2D6408 still combines it with the non-AP predecessor. 2E3048
    /// refreshes only the head's info snapshot. The outgoing +352
    /// therefore stops advancing even if it never reached phase 1.
    pub(crate) fn ground_catch_motion(&self, clips: &HashMap<u32, ClipInfo>) -> Option<(Vec3, f32)> {
        if self.machine.state != sid("ledge-grab-climb") { return None; }
        let (from, _) = self.machine.previous?;
        let flight = if from == sid("climb-ledge-grab-mid-jump") { "jump-onto-1m" }
            else if from == sid("climb-ledge-grab-mid-jump-close") { "jump-onto-1m-close" }
            else { return None; };
        let previous = clips.get(&sid(flight))?;
        if previous.looping || previous.phase_period() <= 0. {
            return None;
        }
        let mut full = self.current.iter().filter(|l| !l.additive && !l.partial && l.weight > 0.);
        let incoming = full.next()?;
        if full.next().is_some() || !matches!(incoming.clip.trim_end_matches(crate::anim::MIRROR_SUFFIX),
            "jump-up-2-75m-hurt" | "jump-up-2-75m^ledge-hang") { return None; }
        let (point, rotation) = clips.get(&sid(&incoming.clip))?.grip_reference_at(incoming.time)?;
        Some((rotation.inverse() * -point, (self.fade_time / 0.2).min(1.)))
    }

    /// Keep the selected leaf clock, not necessarily the state's primary CD.
    pub(crate) fn main_sample(&self) -> Option<(u32, f32)> { self.main }

    /// The root of the heaviest clip at its current time, and one
    /// `seconds` step earlier (not before the clip's start).
    pub fn root(&self, clips: &HashMap<u32, ClipInfo>, seconds: f32) -> Option<Root> {
        let (clip, time) = self.main?;
        let info = clips.get(&clip)?;
        Some(Root { clip: info.name.clone(), align: info.align_at(time), before: info.align_at((time - seconds).max(0.)), ap: info.ap })
    }

    /// Advance by `seconds` (taking `auto` transitions) and present.
    /// `before` is the state at the start of the frame, before any request.
    /// Returns the layers and the blended root speed.
    #[allow(clippy::too_many_arguments)]
    pub fn present(&mut self, graph: &mut Graph, table: &StateTable, clips: &HashMap<u32, ClipInfo>, map: &dyn Fn(u32) -> u32, mut inputs: Inputs, before: u32, seconds: f32) -> Result<(Vec<Layer>, f32)> {
        self.ordinary_align = None;
        let ordinary_clip = sid("res-sprint-no-gun");
        let ordinary_start = (self.ordinary_slot_blend.is_some() && self.machine.state == before)
            .then(|| {
                let clip = clips.get(&ordinary_clip)?;
                self.ordinary_slot_sample(ordinary_clip, clip)?;
                self.main.map(|(_, time)| time)
            }).flatten();
        let swing = sid("ledge-overhead-swing");
        let jump = sid("ledge-overhead-swing-jump-long");
        let jump_fall = sid("ledge-overhead-swing-jump^fall");
        let starts_jump = before == swing && self.machine.state == jump;
        if self.ordinary_slot_blend.as_ref().is_some_and(|(from, edge, _)|
            self.machine.state != edge.target || self.machine.fade != edge.fade
                || !self.machine.previous.is_some_and(|(s,_)| s == *from))
        { self.ordinary_slot_blend = None; }
        let ordinary_rebind = self.ordinary_slot_blend.as_mut()
            .is_some_and(|(_, _, pending)| std::mem::take(pending));
        // Slot 19 provides the exact installed entry clip. The phase
        // callback is uncoupled from the incoming .3 s motion/pose fade.
        let ap_entry = graph.module == sid("anim-npc") && self.machine.state == sid("s_scripted-ap-enter")
            && self.machine.previous.is_some_and(|(old, _)| old == sid("s_ambient-sprint"))
            && self.machine.fade == 0.3
            && inputs.info.iter().any(|(k, v)| *k == 356 && clips.contains_key(&v.to_bits()));
        let owned_ap_exit_clip = graph.module == sid("anim-npc")
            && inputs.info.iter().any(|(k, v)| *k == 392 && clips.contains_key(&v.to_bits()));
        let ap_departure = owned_ap_exit_clip && table.scripted_ap_exit.as_ref().and_then(|(exit, resume)| {
            let from = self.machine.previous?.0;
            if from == sid("s_scripted-ap-wait") && self.machine.state == exit.target { Some(exit) }
            else if from == exit.target && self.machine.state == resume.target { Some(resume) }
            else { None }
        }).is_some();
        let ap_exit_clock = owned_ap_exit_clip && self.machine.state == sid("s_scripted-ap-exit");
        let mut duration = self.duration;
        // 5AC10C reads the outgoing normalized clock before the weight
        // and phase tick. 2E67C0 calls +B5460 before 2E4318 advances
        // the *new* node, so even the first tick can cross into ^fall.
        if starts_jump && duration > 0.
            && let Some((_, time)) = self.machine.previous
            && let Some(state) = table.get(jump).filter(|s| s.entry_phase != 0)
            && let Some(clip) = clips.get(&sid("swing-bars-jump")).filter(|c| c.phase_period() > 0.) {
            let t = ((time / duration - 0.2) * 6.666667).clamp(0., 1.);
            inputs.info.push((128, t * 0.833));
            graph.set_inputs(&inputs)?;
            duration = clip.phase_period();
            self.machine.time = duration * graph.state_phase(state, true, clips, 0., duration.recip(), seconds)?;
        }
        // 561998 only changes the action's playback rate. Fade, input,
        // actor control and secondary layers remain on controller time.
        let mut advance = seconds * self.push_channel.map_or(1., |(_, rate)| rate);
        // 2E2BB4 stores a normalized clock. The +88 channel already
        // includes the state rate; never scale by the dominant leaf.
        // Apply the entry tick too (2E7FC8 updates explicit requests).
        self.shimmy_dx = None;
        let upward = jumping(self.machine.state) && inputs.instance.iter().any(|&(k, _)| k == 240);
        // 2E7FC8 → 2E6C58 also checks auto *before* advancing
        // the head. +6C0EC has a phase-only gate, unlike a generic
        // completion: once eligible, the new pose and fade both get dt.
        let mid = sid("ledge-jump-mid");
        let mid_exit = upward && before == mid && self.machine.state == mid && duration > 0.
            && table.get(mid).and_then(|s| s.auto())
                .filter(|e| e.target == sid("ledge-jump-end"))
                .and_then(|e| e.phase_start()).is_some_and(|lo| self.machine.time / duration >= lo)
            && self.machine.request(table, sid("auto"));
        // 2E7FC8 → 2E6C58, anim-player +AABF4/+AAC5C/+AAE8C/+AAEF4.
        // A launch already inside the phase window installs the child
        // *before* both clocks advance. Crossing 1 from outside it still
        // goes through advance() below, after the weight tick (e.g. 30 Hz).
        let launch = ground_ledge_launch(self.machine.state);
        let launch_exit = launch && self.machine.state == before && duration > 0.
            && table.get(before).and_then(|s| s.auto()).filter(|e| ground_ledge_air(e.target))
                .and_then(Transition::phase_start).is_some_and(|lo| self.machine.time / duration >= lo)
            && self.machine.request(table, sid("auto"));
        // +A8434/+A8664/+A8BAC: pre-tick normalized phase .90.
        let short_exit = (short_climb_exit(before) || knee::phase_exit(before)) && self.machine.state == before && duration > 0.
            && table.get(before).and_then(|s| s.auto()).and_then(Transition::phase_start)
                .is_some_and(|lo| self.machine.time / duration >= lo)
            && self.machine.request(table, sid("auto"));
        // BCAS20097 2E7FC8 → 2E6C58. +8FD8 → +5F0C8 is a
        // normalized phase test, not end-of-clip. Read the old clock
        // before advancing either pose and bind run on the same tick.
        let reverse_exit = graph.module == sid("anim-player") && before == sid("idle-run-b")
            && self.machine.state == before && duration > 0.
            && table.get(before).and_then(|s| s.auto()).filter(|e| e.target == sid("run"))
                .and_then(Transition::phase_start).is_some_and(|lo| self.machine.time / duration >= lo)
            && self.machine.request(table, sid("auto"));
        // Installed +A6C74/+A6E8C. Test the pre-tick normalized
        // phase (+DBBF8/+DBCBC); the first successor tick receives dt.
        let basic = graph.module == sid("anim-player") && basic_preparation(self.machine.state);
        let basic_exit = basic && before == self.machine.state && duration > 0.
            && table.get(before).and_then(|s| s.auto()).filter(|e| e.target == sid("jump-long"))
                .and_then(Transition::phase_start).is_some_and(|lo| self.machine.time / duration >= lo)
            && self.machine.request(table, sid("auto"));
        let shimmy_clock = shimmy(self.machine.state) && inputs.info.iter().any(|&(i, _)| i == 88);
        if shimmy_clock && let Some(state) = table.get(self.machine.state).filter(|s| s.update_phase != 0) {
            graph.set_inputs(&inputs)?;
            self.machine.time = if before == state.id && duration > 0. { self.machine.time / duration } else { 0. };
            duration = 1.;
            let phase = self.machine.time;
            let next = graph.state_phase(state, false, clips, phase, 1., seconds)?;
            advance = (next - phase).max(0.);
        } else if duration > 0. && self.machine.state == before && !shimmy(before) && !jumping(before)
            && !ground_ledge_air(before)
            && let Some(state) = table.get(before).filter(|s| s.update_phase != 0) {
            graph.set_inputs(&inputs)?;
            let phase = (self.machine.time / duration).clamp(0., 1.);
            let next = graph.state_phase(state, false, clips, phase, duration.recip(), seconds)?;
            advance = (next - phase).max(0.) * duration;
        }
        let entry_phase = self.machine.time;
        let elapsed = entry_phase + advance;
        // The landing entries do not wait for phase 1. +B0470, +B0BB0,
        // +B123C start at .80, .95 and .90 of the actual clip respectively.
        // Do not rescale the animation itself or change the pipe's clock.
        let is_hand = |id| id == sid("1-hand-grab-hang") || id == sid("2-hand-grab") || id == sid("2-hand-grab-2");
        if before == jump_fall && is_hand(self.machine.state) { self.bar_contact = true; }
        if !is_hand(self.machine.state) && self.machine.state != sid("ledge-grab") { self.bar_contact = false; }
        let end_time = if ap_exit_clock {
            inputs.info.iter().find(|(k, _)| *k == 392)
                .and_then(|(_, v)| clips.get(&v.to_bits())).map_or(duration, ClipInfo::phase_period)
        } else if mid_exit || launch_exit || short_exit || reverse_exit || basic_exit || (basic && before != self.machine.state) { 0. } else if self.bar_contact && is_hand(before) && self.machine.state == before {
            duration * table.get(before).and_then(|s| s.auto()).and_then(|e| e.phase_start()).unwrap_or(1.)
        } else { duration };
        let automatic = self.machine.advance(table, advance, end_time);
        // 2E265C and anim-player.bin +B6B6C/+B6BD0/+701E4/+703C0/
        // +704A8: the two one-shots, the breathing idle and then the
        // injury-specific pipe actions own these clocks. Apply the same
        // normalized time to the root and all leaves. Other state families
        // can have their own phase callbacks and aren't covered here.
        let pipe_clock = table.get(self.machine.state).is_some_and(|s| matches!(s.name.as_str(),
            "ledge-grab^stiff-vine-lt" | "ledge-grab^stiff-vine-rt" |
            "ledge-grab^stiff-vine-lt^idle" | "ledge-grab^stiff-vine-rt^idle" |
            "stiff-vine-idle" | "stiff-vine-idle^climb" | "stiff-vine-climb"));
        // 5A91E0: the negative-phase branch requests swing-enter and
        // writes .7 to info+132 for the following swing's entry lambda.
        // Direct swing requests take a supplied phase instead and never
        // visit swing-enter. A self-loop must not re-apply the entry.
        let bar_clock = overhead_forward(self.machine.state)
            || self.machine.state == sid("ledge-overhead-swing-enter")
            || self.machine.state == swing || self.machine.state == jump || self.machine.state == jump_fall;
        let from_bar_entry = before == sid("ledge-overhead-swing-enter");
        let starts_swing = from_bar_entry && self.machine.state == sid("ledge-overhead-swing");
        if starts_swing { inputs.info.push((132, 0.7)); }
        let turn_exit = self.machine.state == sid("ledge-grab")
            && self.machine.previous.is_some_and(|(id, _)| outside_settle(id));
        let supported_exit = self.machine.previous.is_some_and(|(id, _)| id == sid("ledge-corner-end"))
            && (self.machine.state == sid("ledge-grab") || shimmy(self.machine.state));
        let corner_clock = outside_corner_state(self.machine.state) || turn_exit || supported_exit;
        // +B7BA8/+B7F68/+B8DE0/+B9184 and +6C734 all use the
        // .4 s type-4 curve. Require the resolved outgoing ANIM, not
        // the generic jump state that also serves other directions.
        let outgoing = if self.machine.state != before { &self.current } else { &self.previous };
        let mut basis = outgoing.iter().filter(|l| !l.additive && !l.partial);
        let vertical_exit = self.machine.state == sid("ledge-grab")
            && basis.next().is_some_and(vertical_settle_layer) && basis.next().is_none()
            && self.machine.unique_edge(table).is_some();
        let ground_flight = ground_ledge_air(self.machine.state)
            && inputs.info.iter().any(|&(k, _)| k == 352);
        let vault_clock = vault::entry(self.machine.state) || vault::exit(self.machine.state);
        // +97B8 (state 44) → +67FF8 (auto, type 2, .8s). Retain the
        // final old AP even if the player requests shimmy on the next
        // update. This is independent of how the catch was selected.
        let fall_grip = sid("fall-grab-edge");
        let catch_exit = self.machine.state == sid("ledge-grab")
            && self.machine.previous.is_some_and(|(id, _)| id == fall_grip)
            && self.machine.unique_edge(table).is_some()
            && outgoing.iter().any(|l| l.clip == "falling-ledge-grab");
        let native_clock = climb_edge(self.machine.state) || self.push_channel.is_some() || vault_clock || knee::owns(self.machine.state) || wall_shimmy::owns(self.machine.state) || pipe_clock || bar_clock || self.bar_contact || corner_clock || vertical_exit
            || self.machine.state == fall_grip || catch_exit
            || upward || launch || ground_flight || short_climb_exit(self.machine.state) || basic
            || table.pickup_reach_frames(self.machine.state).is_some()
            || (self.machine.state == sid("jump-long") && self.machine.previous.is_some_and(|(id, _)| basic_preparation(id)));
        if native_clock && automatic {
            // 2E2BB4/2E4318 store overshoot in seconds at node +240.
            // 2E7FC8 advances the successor's pose by that remainder,
            // not another full tick and not an unconditional frame zero.
            self.machine.time = (elapsed - end_time).max(0.);
        }
        // +B5438 has zero fade. 2E6C58 -> 2E6588 -> 2E3E48 changes
        // the head in place (phase +232, not weight +228); the older
        // swing node and its +B517C blend are still alive. Do not start
        // a second synthetic transition from the two-key jump.
        let in_place = self.machine.state == jump_fall && self.machine.fade == 0.
            && self.machine.previous.is_some_and(|(from, _)| from == jump);
        let changed = ordinary_rebind || self.machine.state != before && (!in_place || starts_jump);
        if changed {
            if before != sid("ledge-grab") { self.grip_tail = None; }
            self.previous = std::mem::take(&mut self.current).into_iter().filter(|l| l.weight > 1e-3).collect();
            if (automatic && (outside_corner_state(before) || upward || catch_exit)) || vertical_exit {
                // The last node finished within this tick; don't leave
                // its earlier sample alive into the next transition.
                for l in &mut self.previous {
                    if let Some(c) = clips.get(&sid(&l.clip)) {
                        l.time = c.phase_period();
                        if vertical_exit || catch_exit { l.looping = false; }
                    }
                }
            }
            self.fade_time = 0.;
        }
        inputs.phase = if duration > 0. { (self.machine.time / duration).min(1.) } else { 0. };
        let tree = table.get(self.machine.state).map_or(0, |s| s.tree);
        let leaves = graph.evaluate_bound(tree, &inputs, clips, map)?;
        // 2E3610 / 2E3E48 bind on state installation. +ABF8 is the
        // verified single-leaf case: actor +30 selects the state clock,
        // while the pose always samples the rope leaf at its own rate.
        // Do not infer this contract for other locomotion controllers.
        let state_id = self.machine.state;
        if graph.module == sid("anim-player") && state_id == sid("wall-rope-idle") {
            if before != state_id || self.primary.map(|(s, _)| s) != Some(state_id) {
                let state = table.get(state_id).context("wall rope state")?;
                self.primary = Some((state_id, map(graph.primary_clip(state)?)));
            }
        } else {
            self.primary = None;
        }
        let primary_period = self.primary.and_then(|(_, id)| clips.get(&id)).and_then(|clip| {
            // 2E06E0 sets 30 for a single-key primary. That is not a
            // duration for a static pose; phase_period() stays zero there.
            let t = if clip.phase_frames <= 1 { 1. / 30. } else { clip.phase_period() };
            (t > 0.).then_some(t)
        });
        // Mirrored states play the mirrored clips where they were built.
        let mirrored = table.get(self.machine.state).is_some_and(|s| graph.mirrored(s.mirror));
        let mirror = |c: u32| clips.get(&c).map(|i| sid(&format!("{}{}", i.name, crate::anim::MIRROR_SUFFIX))).filter(|m| clips.contains_key(m)).unwrap_or(c);
        let uc3 = graph.dc.uc3;
        let stealth_ground_transition = |logical| uc3
            && crate::uc3_movement_profile::is_stealth_ground_transition(logical) && map(logical) != logical;
        let map = |c: u32| if mirrored { mirror(map(c)) } else { map(c) };
        // Inspect one authored state without changing its selection or pose.
        static TRACE_STATE: std::sync::OnceLock<Option<u32>> = std::sync::OnceLock::new();
        if *TRACE_STATE.get_or_init(|| std::env::var("ND_TRACE_PRESENT_STATE").ok().map(|s| sid(&s))) == Some(self.machine.state) {
            let picked: Vec<_> = leaves.iter().map(|l| (format!("{:08x}", l.clip), format!("{:08x}", map(l.clip)), clips.get(&map(l.clip)).map(|i| i.name.as_str()), l.weight, l.partial, l.additive)).collect();
            eprintln!("nd-present-state {:08x} tree={tree:08x} inputs={inputs:?} picked={picked:?}",self.machine.state);
        }
        let present: Vec<_> = leaves.into_iter().filter_map(|l| clips.get(&map(l.clip)).map(|i| (l, i))).collect();
        let base: f32 = present.iter().filter(|(l, _)| !l.additive && !l.partial).map(|(l, _)| l.weight).sum();
        // A static pose still contributes to the skin, but has no clock.
        // In the injured jump tree it has the same weight as the moving
        // jump and is listed last. Choosing it freezes the auto transition.
        let base_leaves = present.iter().filter(|(l, _)| !l.additive && !l.partial);
        let base_motion = base_leaves.clone().filter(|(_, i)| i.duration > 0.)
            .max_by(|a, b| a.0.weight.total_cmp(&b.0.weight));
        // Raw AP/align is independent of delta-vs-absolute skeletal channels.
        // On a pipe, idle-base-noarms breathes for 3.2 s underneath the 0.5 s
        // pipe transition; its empty AP and motionless align do not govern the
        // transition. A true moving base (walking with a spine delta) still does.
        let action = present.iter().filter(|(l, i)| l.additive && i.duration > 0. && i.ap.is_some())
            .max_by(|a, b| a.0.weight.total_cmp(&b.0.weight));
        let heaviest = base_motion.filter(|(_, i)| i.ap.is_some() || i.speed > 1e-4)
            .or(action).or(base_motion)
            .or_else(|| base_leaves.max_by(|a, b| a.0.weight.total_cmp(&b.0.weight)));
        let air_clock = if ground_flight { table.get(self.machine.state).filter(|s| s.update_phase != 0) } else { None };
        if !self.ground_landing_active() { self.landing = None; }
        let landing_clock = self.landing.is_some();
        let period = |i: &ClipInfo| if ap_entry || ap_exit_clock || ap_departure || native_clock || landing_clock
            || shimmy_clock || primary_period.is_some() || self.ordinary_slot_blend.is_some()
        { i.phase_period() } else { i.duration };
        // 2E4318 + +21D7C/+21DE4. Both rates and all four
        // selector IDs are fixed for this action. Express the clock as
        // one period so overshoot into the next node stays in seconds.
        let main = if let Some(primary) = primary_period { primary }
            else if shimmy_clock { 1. }
            else if upward && let Some(s) = table.get(self.machine.state).filter(|s| s.update_phase != 0) {
                let rate = graph.state_phase(s, false, clips, 0., 1., 1.)?;
                anyhow::ensure!(rate.is_finite() && rate > 0., "invalid ledge jump rate");
                rate.recip()
            } else { heaviest.map(|(_, i)| period(i)).unwrap_or(0.) };
        if main > 0. && !starts_jump && self.machine.state != before && let Some(state) = table.get(self.machine.state).filter(|s| s.entry_phase != 0) {
            let remainder = if starts_swing && automatic { self.machine.time } else { 0. };
            self.machine.time = main * graph.state_phase(state, true, clips, 0., main.recip(), seconds)? + remainder;
        }
        if (turn_exit || vertical_exit) && automatic && let Some(edge) = self.machine.unique_edge(table) {
            // +C17C0 / +C1C98 and vertical ^idle: enter at .04 plus overshoot.
            self.machine.time += main * edge.entry;
        }
        if let Some((target,phase))=self.requested_entry_phase.take()
            && self.machine.state==target && main>0. {
            // 2E7FC8 advances the fresh ordinary node after queue
            // dispatch. Only this newly proved explicit event uses it.
            self.machine.time=phase*main + if ordinary_rebind { seconds } else { 0. };
        }
        if let Some(state) = air_clock && main > 0. {
            // The graph still owns the clock. An automatic transition
            // into midjump can happen on this update, before the child
            // begins on the following controller tick.
            self.machine.time = main * graph.state_phase(state, false, clips, entry_phase / main, main.recip(), seconds)?;
        }
        self.duration = main;
        let phase = if main > 0. { self.machine.time / main } else { 0. };
        self.main = heaviest.map(|(l, i)| (map(l.clip), l.phase.unwrap_or(phase) * period(i)));
        self.current = present
            .iter()
            .map(|(l, i)| Layer {
                clip: i.name.clone(), time: l.phase.unwrap_or(phase) * period(i),
                // +9BF0 reaches its last key before the request.
                // 2E4318 keeps the predecessor at phase 1 while the
                // rise blends in, even as the host layer time advances.
                looping: !ap_entry && !ap_exit_clock && (i.looping || (!native_clock && !landing_clock
                    && !stealth_ground_transition(l.clip)
                    && !matches!(i.name.trim_end_matches(crate::anim::MIRROR_SUFFIX),
                        "ledge-grab-chest^ledge-grab-knee-hurt" | "jump-onto-1m" | "jump-onto-1m-close" | "climb-onto-1m"))),
                weight: if l.additive || l.partial || base <= 1e-4 { l.weight } else { l.weight / base },
                additive: l.additive, partial:l.partial,
            })
            .collect();
        // +B70F8/+B78E4/+B8330/+B8B38 on phase completion install
        // after the weight tick. A pre-tick +6C0EC is different. Track the
        // type-2 fade and one-shot end keys even though the departure
        // selector and its game-state clock are still host estimates.
        let receiving = self.current.iter().any(vertical_settle_layer);
        if receiving {
            for l in self.current.iter_mut().filter(|l| vertical_settle_layer(l)) {
                if let Some(c) = clips.get(&sid(&l.clip)) { l.looping = c.looping; }
            }
        }
        if shimmy_clock {
            self.shimmy_dx = shimmy_motion(clips, &self.current, entry_phase, phase);
        }
        // In 2E7FC8 automatic successors are installed *after* the
        // weight tick (2E2A5C), while explicit requests precede it.
        let bar_shimmy = self.machine.previous.is_some_and(|(from, _)| from == sid("ledge-overhead-swing-enter"))
            && matches!(self.machine.state, 0x64e0_3790 | 0x8709_8f83);
        let grab = sid("ledge-grab");
        let stopping = self.machine.state == grab && self.machine.previous.is_some_and(|(id, _)| shimmy(id))
            && self.previous.iter().any(shimmy_layer);
        let shuffling = shimmy(self.machine.state) && self.current.iter().any(shimmy_layer);
        let guard_aware_edge = (graph.module == sid("anim-npc"))
            .then(|| table.unarmed_idle_aware.as_ref()).flatten()
            .filter(|edge| self.machine.state == edge.target && self.machine.fade == edge.fade
                && self.machine.previous.is_some_and(|(id, _)| id == sid("s_ambient-idle")));
        let edge = if guard_aware_edge.is_some() { guard_aware_edge }
        else if supported_exit && self.machine.state == sid("ledge-shimmy-left") {
            // +6CED8 and +6CEFC have different request IDs but the
            // same target, flags and fade. unique_edge cannot select one.
            table.get(sid("ledge-corner-end")).and_then(|s| s.transition(self.machine.state))
        } else if in_place {
            table.get(swing).and_then(|s| s.transition(0x7a92_466e))
        } else if native_clock || receiving || bar_shimmy || shuffling || stopping || self.grip_tail.is_some() {
            self.machine.unique_edge(table)
        } else { None };
        if changed && let Some(stop) = edge
            && ((stopping && stop.holds_previous_phase() && self.previous.iter().all(shimmy_layer))
                || vertical_exit || (automatic && catch_exit)
                || ((turn_exit && automatic || supported_exit) && self.previous.iter().any(outside_settle_layer)))
            && !self.current.is_empty() && self.current.iter().all(grip_idle_layer)
        {
            self.grip_tail = Some(GripTail { last: self.previous.clone(), edge: stop.clone(), elapsed: 0. });
        }
        if !automatic || in_place || edge.is_none() { self.fade_time += seconds; }
        let t = match edge {
            // 230518 sends mode 2 (2E29BC/2EBCE0). The actual
            // Stage producer for this verified edge supplies both clocks.
            _ if ap_entry => scripted_ap_entry_weight(self.fade_time),
            _ if ap_departure => {
                let (exit, resume) = table.scripted_ap_exit.as_ref().expect("checked AP edge");
                if self.machine.state == exit.target { exit } else { resume }.blend_weight(self.fade_time)
            }
            _ if self.ordinary_slot_blend.is_some() => self.ordinary_slot_blend.as_ref()
                .expect("verified pending ordinary edge").1.blend_weight(self.fade_time),
            Some(edge) => edge.blend_weight(self.fade_time),
            None => (self.fade_time / self.machine.fade.max(0.05)).min(1.),
        };
        let held = edge.is_some_and(Transition::holds_previous_phase)
            && (self.grip_tail.is_some() || corner_clock);
        let completed_mid = upward && self.machine.state == sid("ledge-jump-end");
        if completed_mid && !self.previous.is_empty()
            && edge.is_some_and(|e| !e.holds_previous_phase())
            && let Some(s) = table.get(mid).filter(|s| s.update_phase != 0) {
            // 2E4318 continues the predecessor's +21DE4 clock.
            // Its four leaves share a phase, not a duration.
            let delta = graph.state_phase(s, false, clips, 0., 1., seconds)?;
            for l in &mut self.previous {
                if let Some(c) = clips.get(&sid(&l.clip)) {
                    let period = c.phase_period();
                    l.time = (l.time + delta * period).min(period);
                }
            }
        } else if landing_clock || vault::exit(self.machine.state) || (ground_flight && edge.is_some()) {
            // +4 = 0x80. Not held: the outgoing one-shot advances to
            // its final key and stays there while the type-2 fade runs.
            for l in &mut self.previous {
                if let Some(c) = clips.get(&sid(&l.clip)) {
                    l.time = (l.time + seconds).min(c.phase_period());
                    if landing_clock { l.looping = c.looping; }
                }
            }
        } else if ap_departure && self.machine.state == sid("s_ambient-sprint") {
            // The +205EC request predicts the end, then continues
            // sampling the original outgoing EXIT during the type-4
            // fade. Do not wrap it past its actual final key.
            for l in &mut self.previous {
                if let Some(c) = clips.get(&sid(&l.clip)) {
                    l.time = (l.time + seconds).min(c.phase_period());
                    l.looping = false;
                }
            }
        } else if !held && !turn_exit && !vertical_exit && !catch_exit && !completed_mid && !outside_settle(self.machine.state)
            && !((self.machine.state == sid("ledge-grab-climb") || short_climb_exit(self.machine.state)) && self.machine.previous.is_some_and(|(id, _)| ground_ledge_air(id))) {
            for l in &mut self.previous {
                l.time += seconds;
            }
        }
        if t >= 1. {
            self.grip_tail = None;
            self.previous.clear();
            if self.machine.state == sid("ledge-grab") { self.bar_contact = false; }
        }
        let mut layers: Vec<Layer> = self.previous.iter().map(|l| Layer { weight: l.weight * (1. - t), ..l.clone() }).collect();
        if let Some(stop) = &mut self.grip_tail {
            if !automatic { stop.elapsed += seconds; }
            if self.machine.state != grab && !layers.is_empty() && layers.iter().all(grip_idle_layer) {
                let idle = stop.edge.blend_weight(stop.elapsed);
                let remaining = layers.iter().map(|l| l.weight).sum::<f32>() * (1. - idle);
                for l in &mut layers { l.weight *= idle; }
                layers.splice(0..0, stop.last.iter().map(|l| Layer { weight: remaining * l.weight, ..l.clone() }));
            }
        }
        layers.extend(self.current.iter().map(|l| Layer { weight: if self.previous.is_empty() { l.weight } else { l.weight * t }, ..l.clone() }));
        layers.retain(|l| l.weight > 1e-4);
        let by_name = |n: &str| clips.values().find(|i| i.name == n);
        let speed = layers.iter().filter(|l| !l.additive && !l.partial).map(|l| l.weight * by_name(&l.clip).map_or(0., |i| i.speed)).sum::<f32>();
        if let Some(start) = ordinary_start
            && let Some(clip) = clips.get(&ordinary_clip)
            && self.ordinary_slot_blend.is_some()
            && self.machine.state == before
            && self.ordinary_slot_sample(ordinary_clip, clip).is_some()
            && let Some((_, end)) = self.main
            && clip.align.len() >= 2 && seconds > 0.
            && end > start && ((end - start) - seconds).abs() <= 1e-6
            && layers.len() == 1 && layers[0].weight == 1.
        {
            let (a, qa) = clip.align_at(start);
            let (b, qb) = clip.align_at(end);
            // The proved installed clip has a translation-only Align
            // interval. Do not substitute a root speed, a wrapped clock,
            // a second additive leaf, or a rotating root here.
            if qa.is_normalized() && qb.is_normalized() && qa.dot(qb).abs() >= 1.-1e-6 {
                let local = qa.conjugate() * (b - a);
                if local.is_finite() {
                    self.ordinary_align = Some(OrdinaryAlignStep { before: start, after: end, seconds, local });
                }
            }
        }
        Ok((layers, speed))
    }
}

/// Grip posture (59F7F0, instance +36). "Hanging" means at least one
/// foot is unsupported, not that the space below the grip is empty.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LedgeSupport { Braced = 0, Hanging = 1, Ladder = 2 }

#[derive(Clone, Copy)]
struct LedgeBlend {
    weight: f32,
    velocity: f32,
}

impl LedgeBlend {
    // 591494 initializes both channels on entry. 5906F8 then runs
    // 3FFEC on the live support target, even across state requests.
    fn sample(slot: &mut Option<Self>, support: LedgeSupport, dt: f32) -> f32 {
        let target = if support == LedgeSupport::Hanging { 1. } else { 0. };
        Self::filter(slot, target, 10., dt).weight
    }

    fn filter(slot: &mut Option<Self>, target: f32, rate: f32, dt: f32) -> &mut Self {
        let blend = slot.get_or_insert(Self { weight: target, velocity: 0. });
        let x = dt * rate;
        let decay = 1. / (1. + x + 0.48 * x * x + 0.235 * x * x * x);
        let d = blend.weight - target;
        let step = (rate * d + blend.velocity) * dt;
        blend.velocity = (blend.velocity - rate * step) * decay;
        blend.weight = target + (d + step) * decay;
        blend
    }
}

#[derive(Clone, Copy, Debug)]
pub struct ShimmyInput {
    /// Signed, camera-projected stick. Positive is actor right.
    pub axis: f32,
    /// Unobstructed distances in metres, measured along the active edge chain.
    pub left: f32,
    pub right: f32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum ShimmyRequest { Left, Right, Keep, Hold }

impl ShimmyInput {
    fn request(self, slot: &mut Option<LedgeBlend>, dt: f32) -> ShimmyRequest {
        use crate::collision::{FULL_SHIMMY_TRAVEL, MIN_SHIMMY_TRAVEL};
        // 591BC8 seeds +32 with the current setting and clears +48.
        // 5A5C0C filters it before selecting which way to measure clearance.
        let input = LedgeBlend::filter(slot, self.axis, 30., dt);
        let travel = if input.weight < 0. { self.left } else { self.right };
        let limit = travel.max(0.) / FULL_SHIMMY_TRAVEL;
        input.weight = input.weight.clamp(-limit, limit);
        if input.weight.abs() < 0.005 || travel < MIN_SHIMMY_TRAVEL {
            input.weight = 0.; // 5A62FC does not clear the derivative
            ShimmyRequest::Hold
        } else if input.weight > 0.05 {
            ShimmyRequest::Right
        } else if input.weight < -0.05 {
            ShimmyRequest::Left
        } else {
            ShimmyRequest::Keep // 5A722C: no new state request here
        }
    }
}

#[test]
fn shimmy_input_preserves_phase_and_vetoes_the_filtered_direction() {
    use ShimmyRequest::*;
    let rest = ShimmyInput { axis: 0., left: 1., right: 1. };
    let mut channel = None;
    assert_eq!(rest.request(&mut channel, 0.016), Hold);
    for _ in 0..4 {
        assert_eq!(ShimmyInput { axis: 1., ..rest }.request(&mut channel, 0.016), Right);
    }
    assert!((channel.unwrap().weight - 0.57244426).abs() < 1e-6);
    // Original 373150 -> 5A62C8 at 16 ms, after a four-tick press.
    for i in 0..15 {
        assert_eq!(rest.request(&mut channel, 0.016), if i < 9 { Right } else if i < 14 { Keep } else { Hold });
    }
    let mut channel = None;
    let left = ShimmyInput { axis: -1., left: 0.275, ..rest };
    assert_eq!(left.request(&mut channel, 0.016), Left);
    assert_eq!(channel.unwrap().weight, -0.5);
    // A reversal is still moving left, so the left end can veto it.
    assert_eq!(ShimmyInput { axis: 1., left: 0.104, ..rest }.request(&mut channel, 0.016), Hold);
    assert_eq!(channel.unwrap().weight, 0.);
    assert!(channel.unwrap().velocity > 0.);
}

/// D80A68, directional jump only. Do not infer task ownership from an
/// animation name: swings and scripted jumps have other launch paths.
struct BasicJump {
    yaw: f32,                        // +64, +80
    launch: Option<(i64, f32)>,      // +176, F504F4 sampled by 6C74D0
}

#[derive(Clone, Copy, Debug)]
pub(crate) enum JumpMotion {
    Preparation(Vec3),               // displacement from align keys
    Flight(Vec3),                    // velocity over the current dt
}

fn basic_preparation(id: u32) -> bool {
    id == sid("run-jump-long") || id == sid("idle-jump-long")
}

impl BasicJump {
    fn motion(&mut self, anim: &Animator, clips: &HashMap<u32, ClipInfo>, f: &Frame) -> Option<JumpMotion> {
        let turn = Quat::from_rotation_y(self.yaw);
        if basic_preparation(anim.machine.state) {
            // 4FCE28: pose fade .2, motion fade zero. 4FE68C turns the
            // *full* incoming +592 to the task target, not current facing.
            let layer = anim.single_motion_layer()?;
            if layer.clip.trim_end_matches(crate::anim::MIRROR_SUFFIX) != "run^jump-long" { return None; }
            let clip = clips.get(&sid(&layer.clip)).filter(|c| c.align.len() > 1)?;
            let step = clip.align_at(layer.time).0 - clip.align_at(layer.time - f.seconds).0;
            return Some(JumpMotion::Preparation(turn * step));
        }
        if anim.machine.state != sid("jump-long") { return None; }
        // 6C7DEC, 6C7E94: only the jump-long head enters flight. For the
        // no-child branch (+32 == 0), 6C7ED4 → 6F0800 → 6C7448 takes
        // (P(t)-P(t-dt))/dt, including the first tick at t=0.
        let &mut (start, scale) = self.launch.get_or_insert((f.jump_tick, if f.shorter_jumps { 0.9 } else { 1. }));
        let elapsed = (f.jump_tick - start) as f32 / 300.;
        let v0 = turn * Vec3::new(0., 2.75, 5.) * scale;
        Some(JumpMotion::Flight(v0 - Vec3::Y * (10. * (elapsed - 0.5 * f.seconds))))
    }
}

pub struct Controller {
    uc2_script_turn_motion: Option<crate::uc2_script_turn::Motion>,
    uc2_pickup_reach: Option<u32>,
    pub anim: Animator,
    pub yaw: f32,
    rest_time: f32,
    yaw_rate: f32,
    ambient: usize,
    /// The hand that led the last climbing step.
    hand: bool,
    jump_parts: Option<[u32; 3]>,
    /// BasicJump+100. None for transfers that do not pass through the
    /// normal run-jump-long preparation (rope and bar have their own tasks).
    jump_drive: Option<bool>,
    basic_jump: Option<BasicJump>,
    ground_evade: Option<evade::Action>,
    /// 6CFB50 snapshots actor instance+300 on entry to climb-short-run.
    short_run_rate: f32,
    vault: Option<vault::Action>,
    wall_shimmy: Option<wall_shimmy::Action>,
    knee: Option<knee::Action>,
    upward_jump: Option<UpwardJump>,
    /// 5A524C resolves the clips once, not again for every display frame.
    supported_corner: Option<([u32; 3], u32)>,
    balance_motion:[f32;2],
    ledge_blend: Option<LedgeBlend>,
    /// The support bit outlives the ordinary Hang owner during a pull-up.
    pullup_support: Option<LedgeSupport>,
    shimmy_blend: Option<LedgeBlend>,
    pending_bar_release: bool,
    bar_sweep: Option<BarSweep>,
    bar_blend: Option<OverheadBlend>,
    /// Original shot type 1 has exactly one independently ticking layer.
    run_shot:Option<RunShotLayer>,
    // Goal command lasts until reached. Once it reaches the walk goal the
    // two authored gait states auto-cycle; don't re-request the first foot.
    cover_goal:Option<(u32,bool)>,cover_side:Option<bool>,
    shot_interval:f32,
    shot_rng:u32,
}

pub(crate) fn climb_edge(id: u32) -> bool {
    matches!(id, 0xc1e4_f5d4 | 0x04f6_7644 | 0xb88a_eb73 | 0xedc1_fa67 | 0x51ad_950d | 0x4d81_c35c)
}

pub(crate) fn low_edge_travel_state(s:&str)->bool {
    matches!(s,"edge-cover-left"|"edge-cover-right") || s.starts_with("edge-move-") ||
        matches!(s,"edge-cover-left->edge-move-right"|"edge-cover-right->edge-move-left")
}

pub(crate) fn perch_state(state: u32) -> bool {
    state == sid("perch") || state == sid("perch-point")
}

pub(crate) fn short_climb_exit(state: u32) -> bool {
    state == sid("climb-short-run") || state == sid("climb-short-close-run") ||
        state == sid("climb-short-close-idle")
}

pub(crate) fn ground_ledge_air(state: u32) -> bool {
    state == sid("climb-short-mid-jump") || state == sid("climb-short-close-mid-jump") ||
        state == sid("climb-ledge-grab-mid-jump") || state == sid("climb-ledge-grab-mid-jump-close")
}

pub(crate) fn ground_ledge_launch(state: u32) -> bool {
    state == sid("idle-climb-short") || state == sid("run-climb-short") ||
        state == sid("idle-climb-short-close") || state == sid("run-climb-short-close") ||
        state == sid("idle-climb-ledge-grab") || state == sid("run-climb-ledge-grab") ||
        state == sid("idle-climb-ledge-grab-close") || state == sid("run-climb-ledge-grab-close")
}

pub(crate) fn ground_ledge_state(s:&str)->bool {
    let state = sid(s);
    ground_ledge_launch(state) || ground_ledge_air(state) || short_climb_exit(state)
}

fn wrap(a: f32) -> f32 {
    (a + PI).rem_euclid(2. * PI) - PI
}

impl Controller {
    pub fn new(table: &StateTable, yaw: f32) -> Self {
        Self { uc2_script_turn_motion: None, uc2_pickup_reach: None, anim: Animator::new(Machine::new(table)), yaw, rest_time: 0., yaw_rate: 0., ambient: 0, hand: false, jump_parts: None, jump_drive: None, basic_jump: None, ground_evade: None, short_run_rate: 1., vault: None, knee: None, wall_shimmy: None, upward_jump: None, supported_corner: None, pending_bar_release:false,bar_sweep:None,bar_blend:None,balance_motion:[0.;2],ledge_blend:None,pullup_support:None,shimmy_blend:None,run_shot:None,cover_goal:None,cover_side:None,shot_interval:0.,shot_rng:0x91a8_d375 }
    }

    fn shot_random(&mut self)->u32 {
        let mut x=self.shot_rng;x^=x<<13;x^=x>>17;x^=x<<5;self.shot_rng=x;x
    }
    /// 0x67b014 rate limits accepted bullet reactions with 1 + U seconds.
    /// Only the ordinary grounded Move path is reproduced here; an unbound
    /// jump/aim/cover reaction must not stop the real movement machine.
    fn tick_shot_input(&mut self, f:&Frame, state:&str, mode:Mode) {
        self.shot_interval=(self.shot_interval-f.seconds).max(0.);
        if !f.bullet_hit || f.death.is_some() || self.shot_interval>0. { return }
        self.shot_interval=1.+(self.shot_random()>>8) as f32/16_777_216.;
        if self.run_shot.is_some() || mode!=Mode::Ground || f.aim.is_some() || !f.grounded || f.ground_speed<=0.3 {return}
        if !(state=="run"||state=="run-180"||state.starts_with("idle-run-")||state=="run-idle"||state=="jump-long-land-run"||state.starts_with("fall-land-")&&state.ends_with("-run")) {return}
        let selection=(self.shot_random()%3) as usize;
        self.run_shot=Some(RunShotLayer { tree:sid(RUN_SHOT_TREES[selection]), elapsed:0.,
            weight:if f.ground_speed<=2. {0.65} else {1.} });
    }

    /// The pipe plane is anchored to the active idle animation's action-pack
    /// reference. The injured and ordinary poses place the wrists at different heights.
    pub fn pipe_reference(graph: &mut Graph, table: &StateTable, clips: &HashMap<u32, ClipInfo>, frame: &Frame) -> Result<Option<Vec3>> {
        let Some(state) = table.get(sid("stiff-vine-idle")) else { return Ok(None) };
        let input = Inputs { instance: vec![(48, frame.movement), (52, frame.weapon)], ..Default::default() };
        let leaves = graph.evaluate_bound(state.tree, &input, clips, &|id| id)?;
        // Additive only describes joint pose math. The separate raw AP channel
        // on (hurt-)wall-pipe-idle is the hand locator; the absolute sibling
        // idle-base-noarms has no AP at all.
        Ok(leaves.into_iter().filter(|l| l.weight > 0.)
            .filter_map(|l| Some((l.weight, clips.get(&l.clip)?.ap?.0)))
            .max_by(|a, b| a.0.total_cmp(&b.0)).map(|(_, at)| at))
    }

    /// Air controller endpoint, not a sample of the eventual catch.
    /// +B4 6CFDAC (ordinary) / 6CFDF4 (close) binds the lip to the
    /// new leaf. 2D6408 mixes outgoing motion for .20 / .05 s.
    pub(crate) fn short_climb_pose(&self, clips: &HashMap<u32, ClipInfo>, anchor: Vec3,
        yaw: f32, from: Vec3) -> Option<(Vec3, f32)> {
        if !short_climb_exit(self.anim.machine.state) { return None; }
        let (key, time) = self.anim.main?;
        let (local, q) = clips.get(&key)?.grip_reference_at(time)?;
        let heading = Quat::from_rotation_y(yaw);
        let rotation = heading * q.inverse();
        let fade = if self.anim.machine.state == sid("climb-short-run") { 0.2 } else { 0.05 };
        let factor = (self.anim.fade_time / fade).min(1.);
        let forward = heading.slerp(rotation, factor) * Vec3::Z;
        Some((from.lerp(anchor - rotation * local, factor), forward.x.atan2(forward.z)))
    }

    /// 6D4B40 → 6DAAAC → 6F1DF8 asks for B52BD0 in both variants.
    /// Preserve the public query signature used by the adapter.
    pub fn ground_ledge_catch_root(_graph: &mut Graph, table: &StateTable,
        clips: &HashMap<u32, ClipInfo>, frame: &Frame) -> Result<Option<Vec3>> {
        if let Some(("idle-climb-short-close" | "run-climb-short-close", _)) = frame.ground_ledge {
            // 6D9210 uses +292 (B52928) even when +B4 subsequently
            // chooses the running exit. The child targets this AP.
            return Ok(table.get(sid("climb-short-close-run")).and_then(|_| {
                table.get(sid("climb-short-close-idle"))?;
                let (v, q) = clips.get(&sid("climb-onto-1m^idle"))?.grip_reference_at(0.)?;
                Some(q.inverse() * -v)
            }));
        }
        if let Some(("idle-climb-short" | "run-climb-short", _)) = frame.ground_ledge {
            return Ok(table.get(sid("climb-short-run")).and_then(|_| {
                let (v, q) = clips.get(&sid("jump-onto-1m^run"))?.grip_reference_at(0.)?;
                Some(q.inverse() * -v)
            }));
        }
        Ok(table.get(sid("ledge-grab-climb")).and_then(|_| {
            bar_relative_root(clips.get(&sid("jump-up-2-75m"))?, 0.)
        }))
    }

    pub fn name(&self, table: &StateTable) -> String {
        table.get(self.anim.machine.state).map(|s| s.name.clone()).unwrap_or_default()
    }

    // 6EEAD4 -> 6FFA7C, 6EEDB0 -> 6FFB0C publish the selected
    // feature and AP before the Edge state samples the next pose.
    pub(crate) fn vault_receiver(&self) -> Option<(usize, f32, LedgeSupport)> {
        let task = self.vault.as_ref()?;
        let phase = self.anim.machine.time / self.anim.duration.max(f32::EPSILON);
        (self.anim.machine.state == sid("vault^edge") && !task.owns_exit(phase, false))
            .then(|| task.receiver()).flatten()
    }

    pub(crate) fn vault_floor_contact(&self, ground: &crate::ground::Ground, foot: Vec3) -> anyhow::Result<bool> {
        if self.vault.is_none() || self.anim.machine.state != sid("vault^fall") {
            return Ok(false);
        }
        let phase = self.anim.machine.time / self.anim.duration.max(f32::EPSILON);
        vault::floor_probe(ground, foot, phase)
    }

    pub(crate) fn vault_pose(&self, clips: &HashMap<u32, ClipInfo>, at: Vec3, dt: f32) -> Option<(Vec3, f32)> {
        let (p, q) = self.vault?.pose(&self.anim, clips, at, self.yaw, dt)?;
        let fwd = q * Vec3::Z;
        Some((p, fwd.x.atan2(fwd.z)))
    }

    pub(crate) fn wall_shimmy_pose(&mut self, clips: &HashMap<u32, ClipInfo>,
        layers: &[Layer], root: Vec3, dt: f32) -> Option<(Vec3, f32)> {
        self.wall_shimmy.as_mut()?.pose(&self.anim, clips, layers, root, self.yaw, dt)
    }

    pub(crate) fn knee_pose(&mut self, clips: &HashMap<u32, ClipInfo>, frame: &Frame) -> Option<(Vec3, f32)> {
        self.knee.as_mut()?.pose(&self.anim, clips, self.yaw, frame)
    }

    /// Take transition `request`, else enter `fallback` directly.
    fn go(&mut self, table: &StateTable, request: &str, fallback: Option<&str>, fade: f32) {
        if !self.anim.machine.request(table, sid(request)) {
            if let Some(target) = fallback.filter(|t| table.get(sid(t)).is_some()) {
                self.anim.machine.force(sid(target), fade);
            }
        }
    }

    /// The placement mode of the current state.
    pub fn mode(&self, table: &StateTable) -> Mode {
        let state = self.name(table);
        // 5A3BA0 → 59C078/2E4D28: yield control after .2 of the end
        // action. Keep that live node through the next actual input.
        let handback = state == "ledge-corner-end" && self.anim.duration > 0.
            && f64::from(self.anim.machine.time / self.anim.duration) > 0.2;
        if HANG.contains(&state.as_str()) || handback {
            Mode::Hang
        } else if CLIMB.contains(&state.as_str()) {
            Mode::Climb
        } else if matches!(state.as_str(), "from-stiff-vine-180^jump-180-mid" | "2-hand-grab" | "2-hand-grab-2" | "1-hand-grab-hang") || LEAP.contains(&state.as_str()) || state.starts_with("climb-in-90-") || state.starts_with("climb-out-90-") || (state.starts_with("climb-up-") || state.starts_with("climb-down-")) && state.ends_with("^idle") {
            Mode::Leap
        } else if state.starts_with("ledge-grab^stiff-vine-") || state.starts_with("stiff-vine-") {
            Mode::Pipe
        } else if ROPE.contains(&state.as_str()) {
            Mode::Rope
        } else if state.starts_with("climb-edge^wall-rope-") || state.starts_with("climb-wall-rope^edge-") {
            Mode::RopeTransfer
        } else if WALL_ROPE.contains(&state.as_str()) {
            Mode::WallRope
        } else if state.starts_with("swim-") {
            Mode::Swim
        } else if state.starts_with("edge-cover-") || state.starts_with("corner-cover-") || state.starts_with("edge-move-") || state.starts_with("edge-push-") {
            Mode::Cover
        } else {
            Mode::Ground
        }
    }

    pub(crate) fn ground_evade_active(&self) -> bool {
        self.ground_evade.is_some() && evade::owned_state(self.anim.machine.state)
    }

    /// Predicted displacement in the current rail's reference frame.
    pub(crate) fn upward_prediction(&self) -> Option<Vec3> {
        self.upward_jump.map(|jump| jump.predicted)
    }

    /// Enter the hang on an edge (a hanging start, a grab).
    pub fn hang(&mut self, fade: f32) {
        self.anim.machine.force(sid("ledge-grab"), fade);
    }

    /// 66F364 queues a phase-zero request against the outgoing *script*.
    /// The adapter keeps that node for its remaining pose and AP fade.
    /// Seed the new tree before the next input can transition away from
    /// it; otherwise present() resurrects the pre-script locomotion.
    pub(crate) fn begin_after_script(&mut self, graph: &mut Graph, table: &StateTable,
        clips: &HashMap<u32, ClipInfo>, (movement, weapon): (u32,u32), state: u32,
    ) -> Result<()> {
        self.anim = Animator::new(Machine::new(table));
        self.uc2_pickup_reach = None;
        self.ground_evade = None;
        self.ledge_blend = None;
        self.pullup_support = None;
        self.shimmy_blend = None;
        self.bar_sweep = None;
        self.bar_blend = None;
        self.pending_bar_release = false;
        self.anim.machine.force(state, 0.);
        let inputs = Inputs { instance: vec![(48, movement), (52, weapon)], ..Default::default() };
        self.anim.present(graph, table, clips, &|id| id, inputs, state, 0.)?;
        Ok(())
    }

    pub(crate) fn edge_climb_root(&self, clips: &HashMap<u32, ClipInfo>) -> Option<(Vec3, Quat)> {
        if !climb_edge(self.anim.machine.state) { return None; }
        let (id, time) = self.anim.main?;
        clips.get(&id)?.grip_goal_at(time)
    }

    pub(crate) fn edge_push_rate(&self) -> Option<f32> {
        self.anim.push_channel.map(|(_, rate)| rate)
    }

    pub(crate) fn arm_uc2_pickup_reach(&mut self, table: &StateTable,
        clips: &HashMap<u32, ClipInfo>, player_minus_item_y: f32) -> Option<u32> {
        if self.anim.machine.state != sid("idle") || self.uc2_pickup_reach.is_some()
            || !player_minus_item_y.is_finite() { return None; }
        // BCAS20097 6661E0 uses actor root minus current target root Y.
        let (state, leaf) = if player_minus_item_y < f32::from_bits(0xbf33_3333) {
            (0x7ca2_0b13, 0x894f_3448)
        } else { (0xbd34_a465, 0x1d9e_9093) };
        let row = table.get(state)?;
        let threshold = table.pickup_reach_frames(state)?;
        let clip = clips.get(&leaf)?;
        let length = clip.phase_period();
        if row.animation != leaf || clip.looping || clip.partial || clip.additive
            || !length.is_finite() || length * 30. <= threshold
            || row.transition(sid("idle")).and_then(|e| e.phase_start()).is_none()
        { return None; }
        self.uc2_pickup_reach = Some(state);
        Some(state)
    }

    /// The bound head and its actual clip clock, not frame delta, skin
    /// weight, a timer, or another state using the same pose.
    pub(crate) fn uc2_pickup_reach_sample(&self, state: u32, table: &StateTable,
        clips: &HashMap<u32, ClipInfo>) -> Option<bool> {
        if self.uc2_pickup_reach != Some(state) || self.anim.machine.state != state { return None; }
        let leaf = table.get(state)?.animation;
        let threshold = table.pickup_reach_frames(state)?;
        let (bound, time) = self.anim.main?;
        let clip = clips.get(&leaf)?;
        if bound != leaf || clip.phase_frames <= 1 || clip.phase_period() <= 0. || !time.is_finite() { return None; }
        // 2E3A8C -> 2EADC4: nominal clip frames, including non-30 fps assets.
        let phase = time / clip.phase_period();
        let nominal_frames = (clip.phase_frames - 1) as f32 * (30. / clip.fps);
        Some(phase * nominal_frames >= threshold)
    }

    fn uc2_pickup_reach_step(&mut self, graph: &mut Graph, table: &StateTable,
        clips: &HashMap<u32, ClipInfo>, f: &Frame, before: u32) -> Result<Option<Step>> {
        let Some(reach) = self.uc2_pickup_reach else { return Ok(None) };
        if !f.grounded || f.hurt.is_some() || f.death.is_some() || f.swim || f.scripted_jump
            || f.aim.is_some() || f.throw || f.melee || f.jump || f.ground_evade
        {
            // The overriding ordinary action is processed by the caller.
            self.uc2_pickup_reach = None;
            return Ok(None);
        }
        if before == sid("idle") {
            // 666234/666260: original phase-zero entry, 0.2 s pose fade.
            self.anim.machine.force(reach, 0.2);
        } else if before != reach {
            self.uc2_pickup_reach = None;
            return Ok(None);
        } else if self.anim.duration > 0.
            && let Some(edge) = table.get(reach).and_then(|s| s.transition(sid("idle")))
            && edge.phase_start().is_some_and(|phase| self.anim.machine.time / self.anim.duration >= phase)
        {
            // Only the stationary exit lane. Running pickup and carry
            // requests do not use this host receiver.
            self.anim.machine.request(table, sid("idle"));
            self.uc2_pickup_reach = None;
        }
        let mut step = self.finish(graph, table, clips, f, before, None, 0.)?;
        step.speed = 0.;
        Ok(Some(step))
    }

    fn uc2_script_turn_step(&mut self, graph: &mut Graph, table: &StateTable,
        clips: &HashMap<u32, ClipInfo>, f: &Frame, before: u32) -> Result<Option<Step>> {
        let input = f.uc2_script_turn.filter(|_| f.grounded && f.death.is_none()
            && self.mode(table) == Mode::Ground && f.hurt.is_none() && f.aim.is_none()
            && !f.throw && !f.melee && !f.scripted_jump);
        let Some((ticket, target)) = input else {
            self.uc2_script_turn_motion = None;
            return Ok(None);
        };
        if !self.uc2_script_turn_motion.is_some_and(|motion| motion.ticket == ticket && motion.state == before) {
            self.uc2_script_turn_motion = None;
            if before != sid("idle") { return Ok(None); }
            let Some(motion) = crate::uc2_script_turn::Motion::start(ticket, self.yaw, target) else {
                return Ok(None);
            };
            let Some(state) = table.get(motion.state) else { return Ok(None); };
            if !state.auto().is_some_and(|t| t.target == sid("idle"))
                || !clips.get(&state.animation).is_some_and(|c| !c.looping && c.phase_period() > 0.) {
                return Ok(None);
            }
            self.uc2_script_turn_motion = Some(motion);
            // 63E15C installs the native 0.1s entry fade. The anim-player
            // auto edge (not the waiter) controls when actual idle returns.
            self.anim.machine.force(motion.state, 0.1);
        }
        let motion = self.uc2_script_turn_motion.expect("bound UC2 scripted turn");
        let mut out = self.finish(graph, table, clips, f, before, None, 0.)?;
        if self.anim.machine.state == motion.state {
            let phase = self.anim.machine.time / self.anim.duration.max(f32::EPSILON);
            self.yaw = motion.yaw(phase);
        } else if self.anim.machine.state == sid("idle") {
            self.yaw = motion.yaw(1.);
            self.uc2_script_turn_motion = None;
        }
        out.speed = 0.;
        Ok(Some(out))
    }

    pub fn step(&mut self, graph: &mut Graph, table: &StateTable, clips: &HashMap<u32, ClipInfo>, f: &Frame) -> Result<Step> {
        let before = self.anim.machine.state;
        // 6F12D8 -> AD2BC(.5, 1) -> 920B8 -> 6EEABC, 6EFF20.
        // 6C7BBC updates the sample in the preparation, NOT after
        // 6C7DEC arms jump-long. Only zero vs nonzero is used here.
        if !basic_preparation(before) && before != sid("jump-long") { self.basic_jump = None; }
        if basic_preparation(before) {
            let [x, y] = f.jump_pad;
            self.jump_drive = Some((x * x + y * y).sqrt() > 0.5);
        } else if before != sid("jump-long") {
            self.jump_drive = None;
        }
        let release_gate = if before == sid("ledge-overhead-swing") {
            self.bar_sweep.as_mut().map(|s| s.step(f.seconds))
        } else {
            if before != sid("ledge-overhead-swing-enter") { self.bar_sweep = None; }
            None
        };
        self.pending_bar_release = bar_release_pending(
            before, self.anim.machine.time / self.anim.duration.max(f32::EPSILON),
            f.jump, self.pending_bar_release,
        );
        let state = self.name(table);
        let finished = self.anim.duration > 0. && self.anim.machine.time >= self.anim.duration;
        let mode = self.mode(table);
        if let Some(step) = self.uc2_script_turn_step(graph, table, clips, f, before)? {
            return Ok(step);
        }
        if let Some(step) = self.uc2_pickup_reach_step(graph, table, clips, f, before)? {
            return Ok(step);
        }
        self.tick_shot_input(f,&state,mode);
        if f.shimmy_input.is_none() { self.shimmy_blend = None; }
        if let Some(action) = &mut self.ground_evade {
            if let Some(moving) = action.tick(&mut self.anim, table, f) {
                let mut out = self.finish(graph, table, clips, f, before, None, 0.)?;
                // 5B1380 -> 5430A4 supplies velocity independently of
                // visual root keys. Use the ordinary standing sweep.
                if moving { out.speed = evade::ORDINARY_SPEED; }
                return Ok(out);
            }
            self.ground_evade = None;
        }
        if let Some(action) = self.wall_shimmy.as_mut() {
            if action.tick(&mut self.anim, table, f) {
                return self.finish(graph, table, clips, f, before, None, 0.);
            }
            self.wall_shimmy = None;
        }
        if f.death.is_none() && self.knee.is_none() && self.vault.is_none()
            && let Some(target) = &f.wall_shimmy
            && let Some(action) = wall_shimmy::Action::start(target, &mut self.anim, table, clips) {
            self.wall_shimmy = Some(action);
            return self.finish(graph, table, clips, f, before, None, 0.);
        }
        if let Some(action) = self.knee.as_mut() {
            if action.tick(&mut self.anim, table, f) {
                return self.finish(graph, table, clips, f, before, None, 0.);
            }
            self.knee = None;
        }
        if before == sid("ledge-grab") && f.jump && f.death.is_none()
            && let Some(action) = f.knee.and_then(|t| knee::Action::new(t, clips, table)) {
            self.knee = Some(action);
            self.anim.machine.force(sid("from-edge-medium-back"), 0.2);
            return self.finish(graph, table, clips, f, before, None, 0.);
        }
        // D836F8 +0 (6FFBB0) reads the existing normalized phase
        // before advancing this frame. +188 is the jump stick sample,
        // not sequence time or the original press's drive direction.
        if let Some(task) = &mut self.vault {
            let phase = self.anim.machine.time / self.anim.duration.max(f32::EPSILON);
            if f.death.is_none() && vault::entry(before) {
                task.bind_entry(phase);
                if phase > 0.8 {
                    let [x, y] = f.jump_pad;
                    let moving = (x * x + y * y).sqrt() > 0.5;
                    let next = task.switch(&self.anim, moving);
                    self.anim.machine.force(next, 0.2);
                }
                return self.finish(graph, table, clips, f, before, None, 0.);
            }
            if f.death.is_none() && vault::exit(before) && task.owns_exit(phase, f.vault_floor_contact) {
                return self.finish(graph, table, clips, f, before, None, 0.);
            }
            if f.death.is_none() && self.vault_receiver().is_some() {
                // 590090 -> 58C554 -> 58C5A8: Edge, not free fall.
                self.vault = None;
                self.hang(0.2);
                return self.finish(graph, table, clips, f, before, None, 0.);
            }
            // 6EE594(1) → 6EFE10 / 6EFEC0 releases the action.
            self.vault = None;
        }
        if f.death.is_none() && f.ground_evade && mode == Mode::Ground
            && ground_action_class(&state) == Some("Move")
            && let Some(action) = evade::Action::start(&mut self.anim, &mut self.yaw, table, f)
        {
            self.ground_evade = Some(action);
            let mut out = self.finish(graph, table, clips, f, before, None, 0.)?;
            out.speed = evade::ORDINARY_SPEED;
            return Ok(out);
        }
        // 62bbf8 selects a distinct rooted entry on a real top-edge Evade.
        // anim-player's auto request returns either motion to ledge-grab.
        if f.death.is_none() && f.grounded && mode==Mode::Ground
            && ground_action_class(&state).is_some() && let Some(s)=f.top_ledge_drop {
            self.anim.machine.force(sid(s),0.15);
            return self.finish(graph,table,clips,f,before,None,0.);
        }
        if top_drop_state(&state) && f.death.is_none(){
            return self.finish(graph,table,clips,f,before,None,0.);
        }
        if ground_ledge_state(&state) && f.death.is_none() {
            if !f.ground_ledge_valid {self.anim.machine.force(sid("fall"),0.1);}
            else if before == sid("climb-short-run") || before == sid("climb-short-close-run") {
                // +A8BD0/+A8688: idle→run-idle from .80/.50 respectively.
                if f.heading.is_none() && self.anim.duration > 0. && table.get(before)
                    .and_then(|s| s.transition(sid("idle"))).and_then(Transition::phase_start)
                    .is_some_and(|lo| self.anim.machine.time / self.anim.duration >= lo) {
                    self.anim.machine.request(table, sid("idle"));
                }
            } else if f.ground_ledge_finished && before == sid("climb-short-close-mid-jump") {
                // 6EFF20 → 6CA598 → 6C9DD4 copies current radial amplitude
                // to +184; 6CFDF4 → 6CF7C8 tests zero on the completion tick.
                let [x, y] = f.jump_pad;
                let moving = (x * x + y * y).sqrt() > 0.5;
                let next = if moving {
                    self.short_run_rate = graph.short_climb_rate(f.movement).context("close climb movement row")?;
                    "climb-short-close-run"
                } else {
                    "climb-short-close-idle"
                };
                self.anim.machine.force(sid(next), 0.05);
            } else if f.ground_ledge_finished && before == sid("climb-short-mid-jump") {
                self.short_run_rate = graph.short_climb_rate(f.movement).context("short climb movement row")?;
                self.anim.machine.force(sid("climb-short-run"), 0.1);
            } else if f.ground_ledge_finished {
                // 6CFC70 → 4FD72C: .30 s for pose, .20 for motion.
                self.anim.machine.force(sid("ledge-grab-climb"), 0.3);
            }
            return self.finish(graph,table,clips,f,before,None,0.);
        }
        let balancing=matches!(state.as_str(),"off-balance-enter"|"off-balance");
        if let Some(dir)=f.off_balance.filter(|_|f.death.is_none()&&(balancing || mode==Mode::Ground)) {
            if !balancing {
                // sub_65c6dc requests state 0xfeaa73d1, fade 0.3; its own
                // DC auto edge enters the looping state 0xdb1142dc.
                self.anim.machine.force(sid("off-balance-enter"),0.3);
                self.balance_motion=[0.;2];
            }
            if dir.x*dir.x+dir.z*dir.z>1e-8 {self.yaw=dir.x.atan2(dir.z);}
            return self.finish(graph,table,clips,f,before,None,0.);
        } else if balancing {
            self.anim.machine.force(sid(if f.grounded{"idle"}else{"fall"}),0.3);
        }
        if matches!(mode, Mode::Hang | Mode::WallRope) && !f.jump && !f.drop {
            if let Some(transfer) = f.rope_transfer {
                if self.anim.machine.request(table, transfer.request()) {
                    return self.finish(graph, table, clips, f, before, None, 0.);
                }
            }
        }
        if mode == Mode::Pipe && f.pipe_reverse_start {
            // 0x6e7fc4 chooses this distinct departure for the straight-back
            // subtype. The input has already identified a reachable receiving lip.
            self.anim.machine.force(sid("from-stiff-vine-180^jump-180-mid"), 0.2);
            return self.finish(graph, table, clips, f, before, None, 0.);
        }
        if state == "ledge-overhead-swing-jump^fall" && let Some(landing) = f.bar_landing {
            // 6F7240 -> 507C00 -> 4FCE28 selects a contact, not fall-grab-edge.
            let contact = match landing {
                BarLanding::Braced => "2-hand-grab",
                BarLanding::FreeHang => "1-hand-grab-hang",
            };
            self.anim.machine.force(sid(contact), 0.2);
            return self.finish(graph, table, clips, f, before, None, 0.);
        }
        if state == "from-stiff-vine-180^jump-180-mid" && f.pipe_reverse_landed {
            // 0x6ea0f4; the two contact/settle states return to ledge-grab
            // via the actual anim-player table, not an immediate attached pose.
            self.anim.machine.force(sid("2-hand-grab"), 0.2);
            return self.finish(graph, table, clips, f, before, None, 0.);
        }
        if matches!(mode, Mode::Pipe | Mode::Hang) && let Some(request) = f.pipe_request {
            let phase = if self.anim.duration > 0. { self.anim.machine.time / self.anim.duration } else { 0. };
            if self.anim.machine.pipe_request(table, request, phase) {
                return self.finish(graph, table, clips, f, before, None, 0.);
            }
        }
        match mode {
            Mode::Pipe => {
                if f.drop { self.anim.machine.force(sid("fall"), 0.1); }
                return self.finish(graph, table, clips, f, before, None, 0.);
            }
            Mode::RopeTransfer => return self.finish(graph, table, clips, f, before, None, 0.),
            Mode::WallRope => {
                let busy = matches!(state.as_str(), "wall-rope-enter-bottom-grab" | "wall-rope-enter-bottom-settle" | "wall-rope-idle^climb-up" | "jump^wall-rope-idle" | "wall-rope-climb-up" | "wall-rope-climb-down" | "wall-rope-idle^swing" | "wall-rope-swing^idle") && !finished;
                let swinging = f.wall_rope_swing.abs() > WALL_ROPE_SWING;
                // 6A336C → 69F90C(4): release replaces either live climb
                // with wall-rope-idle. These two loops auto-transition to
                // themselves, so "finished" never opens the ordinary gate.
                // Take the direct idle rows (+72188 / +726E0) only; the
                // entrance, swing and one-shot actions retain their owners.
                if !f.jump && !f.drop && !swinging && !f.wall_rope_turn
                    && f.wall_rope_climb == 0 && !f.wall_rope_up_blocked
                    && matches!(state.as_str(), "wall-rope-climb-up" | "wall-rope-climb-down")
                    && self.anim.machine.request(table, sid("idle"))
                {
                    return self.finish(graph, table, clips, f, before, None, 0.);
                }
                if f.jump && (state != "wall-rope-swing-180" || f.wall_rope_target) {
                    // Away from the wall, or sideways with a swing.
                    self.yaw = if swinging { wrap(self.yaw - f.wall_rope_swing.signum() * PI / 2.) } else { wrap(self.yaw + PI) };
                    if f.wall_rope_target {
                        self.anim.machine.force(sid("wall-rope-jump"), 0.5);
                    } else {
                        self.anim.machine.force(sid("wall-rope-jump-miss"), 0.2);
                    }
                    return self.finish(graph, table, clips, f, before, Some(JUMP_LIFT), 0.);
                }
                if !f.drop && (state == "wall-rope-swing-180" || (f.wall_rope_turn && self.anim.machine.request(table, 0x668c_107f))) {
                    return self.finish(graph, table, clips, f, before, None, 0.);
                }
                if f.drop {
                    self.anim.machine.force(sid("fall"), 0.2);
                } else if !busy {
                    let on_swing = state.starts_with("wall-rope-swing") || state == "wall-rope-idle^swing";
                    let target = match f.wall_rope_climb {
                        _ if swinging && on_swing => "wall-rope-swing",
                        _ if swinging => "wall-rope-idle^swing",
                        _ if on_swing && state != "wall-rope-swing^idle" => "wall-rope-swing^idle",
                        c if c > 0 && f.wall_rope_top => "wall-rope-climb-onto-1-75m^idle",
                        c if c > 0 => "wall-rope-climb-up",
                        c if c < 0 && f.wall_rope_bottom => "wall-rope-exit-bottom^idle",
                        c if c < 0 => "wall-rope-climb-down",
                        _ => "wall-rope-idle",
                    };
                    if state != target || finished {
                        let request = match target {
                            "wall-rope-idle^swing" => Some(0x73bc_e895),
                            "wall-rope-swing^idle" | "wall-rope-idle" => Some(sid("idle")),
                            "wall-rope-climb-up" => Some(sid("climb-up")),
                            "wall-rope-climb-down" => Some(sid("climb-down")),
                            _ => None,
                        };
                        if !request.is_some_and(|r| self.anim.machine.request(table, r)) {
                            self.anim.machine.force(sid(target), 0.15);
                        }
                    }
                }
                return self.finish(graph, table, clips, f, before, None, 0.);
            }
            Mode::Rope => {
                if f.jump || f.drop {
                    self.anim.machine.force(sid("free-rope^jump-long"), 0.1);
                    let lift = (f.jump).then_some(JUMP_LIFT);
                    return self.finish(graph, table, clips, f, before, lift, 0.);
                }
                // Let grab auto-chain. The four swing states and their entry
                // share one request, whose TARGET depends on the active state.
                // Forcing idle at low angular speed loses every turning point.
                if state == "free-rope-idle" {
                    if f.rope_swing.abs() > 0.8 {
                        self.anim.machine.request(table, sid("swing"));
                    }
                } else if state != "free-rope-grab" {
                    if let Some(phase) = f.rope_phase {
                        let (_, wrap) = self.rope_phase_step(phase, f.seconds);
                        if wrap && self.anim.machine.request(table, 0x4137_6cd9) {
                            self.anim.requested_entry_phase = Some((self.anim.machine.state, phase));
                        }
                    } else {
                        self.anim.machine.request(table, sid("idle"));
                    }
                }
                return self.finish(graph, table, clips, f, before, None, 0.);
            }
            Mode::Hang if f.bar && f.bar_stride.is_some() && state == "ledge-grab" => {
                // 5A0748 request 2 → 5A1A0C → 5A8B10 → 5A8EB4.
                // 5A9394 below is request 3, not a prerequisite for 2.
                self.anim.machine.force(sid("ledge-overhead-forward"), 0.2);
                return self.finish(graph, table, clips, f, before, None, 0.);
            }
            Mode::Hang if f.bar && state == "ledge-grab" => {
                // 5A9394 → 4FD6CC → 4FCF84: type 1, 0.20 s both ways.
                self.anim.machine.force(sid("ledge-overhead-swing-enter"), 0.2);
                self.bar_sweep = Some(BarSweep::from_rest());
                return self.finish(graph, table, clips, f, before, None, 0.);
            }
            Mode::Hang if state.starts_with("ledge-overhead-swing") => {
                if f.drop {
                    self.anim.machine.force(sid("fall"), 0.2);
                } else if self.pending_bar_release && state == "ledge-overhead-swing" {
                    let forward = release_gate.unwrap_or_else(|| {
                        let now = self.anim.machine.time;
                        clips.get(&sid("swing-bars-swing")).zip(clips.get(&sid("swing-bars-jump")))
                            .and_then(|(hold, jump)| bar_release_phase(hold, jump))
                            .is_none_or(|t| now <= t && now + f.seconds >= t || (now-t).abs() <= f.seconds * 0.5)
                    });
                    // Separate +B517C animation predicate. This long-jump
                    // route does not emulate every 6F1224/6F2FF4 receiver.
                    if forward && self.anim.duration > 0.
                        && self.anim.machine.bar_jump_goal(table, self.anim.machine.time / self.anim.duration) {
                        self.pending_bar_release = false;
                    }
                } else if !f.bar && f.lateral.abs()>0.5 {
                    self.anim.machine.request(table, if state=="ledge-overhead-swing-enter" {
                        if f.lateral>0. {0x87098f83} else {0x64e03790}
                    } else {0x41c84248});
                } else if f.leap && state == "ledge-overhead-swing" {
                    // Hand over hand to the next bar ahead.
                    self.anim.machine.force(sid("ledge-overhead-forward"), 0.1);
                }
                return self.finish(graph, table, clips, f, before, None, 0.);
            }
            Mode::Hang => {
                if f.drop {
                    self.anim.machine.force(sid("fall"), 0.2);
                } else if matches!(state.as_str(), "edge-aim" | "edge-aim-m" | "hang-aim" | "hang-aim-m") {
                    // Keep the chosen side; the graph owns the return fade.
                    if f.aim.is_none() {
                        // +708 and +E98 both target ledge-grab. The
                        // hanging tables (+8230C/+82710) key the fade by
                        // hang-aim-exit instead of the target's name.
                        let request = if matches!(state.as_str(), "hang-aim" | "hang-aim-m") {
                            sid("hang-aim-exit")
                        } else { sid("ledge-grab") };
                        self.anim.machine.request(table, request);
                    }
                } else if state == "ledge-grab" && f.aim.is_some()
                    && let Some(view) = f.edge_aim_view
                    && let Some(record_id) = (match f.ledge_support {
                        Some(LedgeSupport::Braced) => Some(0x9f13_f8bd),
                        Some(LedgeSupport::Hanging) => Some(0x1dc9_65fd),
                        _ => None,
                    })
                    && let Some(&record) = graph.dc.symbols.get(&record_id)
                    && graph.dc.mem.type_of(record)? == 0x01eb_57c6
                {
                    // 660864 selects by foot support. 660D50–660EA4
                    // compares the actual camera forward (352B84), not
                    // the manual yaw. Equality selects the +14 mirror.
                    let actor = Quat::from_rotation_y(self.yaw) * Vec3::Z;
                    let left = view.cross(actor).y > 0.;
                    let next = graph.dc.mem.u32(record + if left { 0x10 } else { 0x14 })?;
                    if table.get(next).is_some() {
                        self.anim.machine.force(next, 0.2);
                    }
                } else if state == "swing-bars-land" {
                    if f.lateral.abs()>0.5 { self.anim.machine.request(table, if f.lateral>0. {0x87098f83} else {0x64e03790}); }
                } else if state == "wall-rope-jump-ledge-end" || state == "ledge-grab-climb" {
                    // The catch clip returns to ledge-grab with an authored 0.8 s fade.
                } else if state == "fall-grab-edge" {
                    if finished {
                        self.anim.machine.force(sid("ledge-grab"), 0.15);
                    }
                } else if state == "ledge-grab" && f.jump && !f.scripted_jump
                    && let Some(target) = f.vault.filter(|t| t.from_edge.is_some())
                {
                    // Group 4 (6F2D24) starts this action directly via
                    // 700EC0, not through a pull-up table transition.
                    self.vault = Some(vault::Action::new(target, &self.anim));
                    self.anim.machine.force(sid("edge^vault"), 0.2);
                } else if let Some(request) = f.corner {
                    if f.braced_corner && matches!(request, 0x4a90_1f95 | 0x355f_7872) {
                        // 5405F4 returns false. 5A02B4 → 596B10 selects
                        // 879F07C8, not a hanging begin/settle pair.
                        graph.set_inputs(&Inputs {
                            instance: vec![(48, f.movement), (52, f.weapon)], ..Default::default()
                        })?;
                        let mut resolved = [0; 3];
                        for (clip, name) in resolved.iter_mut().zip(SUPPORTED_OUTSIDE) {
                            *clip = graph.resolve_movement_clip(sid(name))?;
                        }
                        if self.anim.machine.request(table, 0x879f_07c8) {
                            self.supported_corner = Some((resolved, if request == 0x4a90_1f95 { 7 } else { 0 }));
                        }
                    } else {
                        self.anim.machine.request(table, request);
                    }
                } else if f.step != 0 {
                    self.hand = !self.hand;
                    let target = format!("climb-{}-{}", if f.step > 0 { "up" } else { "down" }, if self.hand { "lh" } else { "rh" });
                    self.anim.machine.force(sid(&target), 0.1);
                } else if f.leap {
                    // +686A4 is the plain grip request. A layered
                    // vertical or corner exit still has its own AP.
                    let simple = state == "ledge-grab" && self.anim.previous.is_empty()
                        && self.anim.current.len() == 1 && self.anim.current[0].clip == "ledge-grab-idle-hurt";
                    if simple && let Some(jump) = UpwardJump::resolve(graph, clips, f)?
                        && self.anim.machine.request(table, 0xf795_f9f7) {
                        self.jump_parts = None;
                        self.upward_jump = Some(jump);
                    } else {
                        self.upward_jump = None;
                        self.jump_parts = f.ledge_jump_offset.and_then(|d| ledge_jump_parts(d, clips));
                        self.anim.machine.force(sid("ledge-jump-begin"), 0.1);
                    }
                } else if f.climb {
                    self.pullup_support = f.ledge_support.filter(|s| *s != LedgeSupport::Ladder);
                    self.anim.machine.force(sid("ledge-climb-up"), 0.15);
                } else {
                    let request = match f.shimmy_input {
                        Some(input) => input.request(&mut self.shimmy_blend, f.seconds),
                        None if f.lateral > 0.5 => ShimmyRequest::Right,
                        None if f.lateral < -0.5 => ShimmyRequest::Left,
                        None => ShimmyRequest::Hold,
                    };
                    match request {
                        ShimmyRequest::Right => self.go(table, "ledge-shimmy-right", None, 0.15),
                        ShimmyRequest::Left => self.go(table, "ledge-shimmy-left", None, 0.15),
                        ShimmyRequest::Hold if state != "ledge-grab" => self.go(table, "ledge-grab", Some("ledge-grab"), 0.15),
                        _ => {}
                    }
                }
                return self.finish(graph, table, clips, f, before, None, 0.);
            }
            Mode::Leap => {
                if state == "ledge-jump-end" && finished {
                    // 5A3BA0 → 2E7C38, request 2113723F. Select the
                    // actual edge for the supported terminal leaf only;
                    // the jump controller still owns request timing.
                    if self.anim.current.iter().any(vertical_settle_layer) {
                        self.go(table, "ledge-grab", Some("ledge-grab"), 0.15);
                    } else {
                        self.anim.machine.force(sid("ledge-grab"), 0.15);
                    }
                } else if overhead_forward(before) && f.bar_stride.is_none() {
                    // 5AB5A8 → 2E7F08 / 2E5110. The normal A/B changes
                    // are automatic (+B4BFC/+B4D50), not ground exits.
                    self.anim.machine.request(table, sid("ledge-grab"));
                }
                return self.finish(graph, table, clips, f, before, None, 0.);
            }
            Mode::Climb => {
                // The last climb step takes the `idle`/`run` request.
                if state == "ledge-climb-up-2" && finished {
                    let target = if f.heading.is_some() { "run" } else { "idle" };
                    self.go(table, target, Some(&format!("climb-onto-1-75m^{target}")), 0.1);
                }
                return self.finish(graph, table, clips, f, before, None, 0.);
            }
            Mode::Swim => {
                if !f.swim {
                    self.go(table, "idle", Some("idle"), 0.3);
                } else {
                    let target = match f.heading {
                        None => "swim-idle",
                        Some(_) if f.movement_fast => "swim-surface-crawl",
                        Some(_) => "swim-surface-breast",
                    };
                    if state != target {
                        self.anim.machine.force(sid(target), 0.3);
                    }
                }
                if let Some(h) = f.heading {
                    let d = wrap(h - self.yaw);
                    self.yaw = wrap(self.yaw + d.clamp(-TURN_RATE * 0.5 * f.seconds, TURN_RATE * 0.5 * f.seconds));
                }
                return self.finish(graph, table, clips, f, before, None, 0.);
            }
            Mode::Cover => {
                let side = if state.contains("left") { "l" } else { "r" };
                if state.ends_with("-exit-l") || state.ends_with("-exit-r") {
                    if finished {
                        self.go(table, "idle", Some("idle"), 0.2);
                    }
                } else if matches!(state.as_str(),"edge-cover-left^evade-side-fwd"|"edge-cover-left^evade-side-fwd-exit"|"edge-cover-right^evade-side-fwd"|"edge-cover-right^evade-side-fwd-exit"){
                    // 56B894 can re-enter a real edge only from the second
                    // phase. No candidate means the authored auto edge runs.
                    if let Some((id,phase))=f.scripted_cover_entry {
                        self.anim.machine.force(id,0.2);
                        self.anim.requested_entry_phase=Some((id,phase));
                        self.cover_goal=None;self.cover_side=None;
                    }
                } else if climb_edge(before) {
                    // 56A608 requests a *goal* above .8, but the phase
                    // predicate on the first transition is [1,1].
                    if matches!(before, 0xc1e4_f5d4 | 0x04f6_7644) {
                        let phase = self.anim.machine.time / self.anim.duration.max(f32::EPSILON);
                        if phase > 0.8 {
                            let run = f.edge_climb.is_some_and(|(_, held)| held);
                            self.anim.machine.edge_climb_goal(table, run, phase.min(1.));
                        }
                    }
                } else if f.edge_climb.is_some() && matches!(state.as_str(), "edge-cover-left" | "edge-cover-right") {
                    // 56AF84 case 0 posts a direct 4FD72C (fade .1, entry 0).
                    let id = if side == "l" { 0xc1e4_f5d4 } else { 0x04f6_7644 };
                    self.anim.machine.force(id, 0.1);
                    self.cover_goal = None;
                    self.cover_side = None;
                } else if matches!(state.as_str(), "edge-push-left" | "edge-push-right") {
                    // EdgePush::update (561A7C) releases to its own side,
                    // or leaves via the installed exit transition.
                    if f.uncover || !f.edge_push {
                        let target = match (f.uncover, f.heading.is_some()) {
                            (true, true) => format!("edge-cover-run-exit-{side}"),
                            (true, false) => format!("edge-cover-idle-exit-{side}"),
                            _ => state.replace("edge-push-", "edge-cover-"),
                        };
                        self.anim.machine.request(table, sid(&target));
                    }
                } else if f.edge_push && !f.uncover && matches!(state.as_str(), "edge-cover-left" | "edge-cover-right") {
                    // 55F844 -> 561FD4. Request the actual graph edge,
                    // including the authored blend, not an unconditional cut.
                    let id = sid(if side == "l" { "edge-push-left" } else { "edge-push-right" });
                    if self.anim.machine.request(table, id) {
                        self.cover_goal = None;
                    }
                } else if let Some(id)=f.low_cover_forward {
                    // 561D30 posts 4FD72C (direct state, 0.2/0.2 fade, t=0).
                    self.anim.machine.force(id,0.2);self.cover_goal=None;
                } else if f.uncover {
                    let exit = if f.heading.is_some() { format!("edge-cover-run-exit-{side}") } else { format!("edge-cover-idle-exit-{side}") };
                    if state.starts_with("edge-cover-") {
                        self.anim.machine.force(sid(&exit), 0.15);
                    } else {
                        self.go(table, "idle", Some("idle"), 0.2);
                    }
                } else if let Some(local)=f.low_cover_stick && low_edge_travel_state(&state) {
                    let is_left=if local < -0.7 {true} else if local>0.7 {false}
                        else {self.cover_side.unwrap_or(state.starts_with("edge-cover-left"))};
                    let moving=local.abs()>0.7;
                    let target=sid(match(moving,is_left){
                        (true,true)=>"edge-move-left",(true,false)=>"edge-move-right",
                        (false,true)=>"edge-cover-left",(false,false)=>"edge-cover-right"});
                    self.cover_side=Some(is_left);
                    if self.cover_goal.is_none_or(|(g,_)|g!=target){self.cover_goal=Some((target,false));}
                    if self.cover_goal==Some((target,false)) {
                        if self.anim.machine.state!=target {
                            let phase=if self.anim.duration>0. {(self.anim.machine.time/self.anim.duration).clamp(0.,1.)}else{0.};
                            self.anim.machine.cover_goal(table,target,phase);
                        }
                        if self.anim.machine.state==target {self.cover_goal=Some((target,true));}
                    }
                } else if state.contains("-enter-") && finished {
                    let base = state.split("-enter-").next().unwrap_or(&state).to_owned();
                    self.anim.machine.force(sid(&base), 0.15);
                }
                return self.finish(graph, table, clips, f, before, None, 0.);
            }
            Mode::Ground => {}
        }
        if f.swim {
            self.anim.machine.force(sid("swim-idle"), 0.3);
            return self.finish(graph, table, clips, f, before, None, 0.);
        }
        if let Some(kind) = f.cover {
            self.cover_goal=None;self.cover_side=None;
            let (family, side) = (if kind >= 2 { "edge-cover" } else { "corner-cover" }, if kind % 2 == 0 { "left" } else { "right" });
            let enter = format!("{family}-{side}-enter-close");
            let target = if table.get(sid(&enter)).is_some() { enter } else { format!("{family}-{side}") };
            let script=f.scripted_cover_entry.filter(|(id,_)|table.get(*id).is_some());
            self.anim.machine.force(script.map_or_else(||sid(&target),|(id,_)|id),0.15);
            self.anim.requested_entry_phase=script;
            return self.finish(graph, table, clips, f, before, None, 0.);
        }
        // Death holds its state; one-shot actions play out; aiming walks
        // facing the camera.
        if DEATHS.contains(&state.as_str()) {
            return self.finish(graph, table, clips, f, before, None, 0.);
        }
        if let Some(d) = f.death {
            self.anim.machine.force(sid(d), 0.1);
            return self.finish(graph, table, clips, f, before, None, 0.);
        }
        // 662F4C: once Perch owns the actor, stick previews run through
        // 662AD0, not Move. Cross with no 6F2A78 target stays here too:
        // the other exit predicate (D7EE28+24 → 6620EC) returns false.
        // Do not acquire the skill just by walking through its volume.
        let perching = perch_state(self.anim.machine.state);
        let perch_launch = perching && f.grounded && f.jump && f.ground_ledge.is_some();
        if !perch_launch && f.aim.is_none() && f.hurt.is_none() && !f.throw && !f.melee
            && f.cover.is_none() && !f.swim
            && (perching || (state == "idle" && f.grounded && f.heading.is_none() && !f.jump))
            && let Some(yaw) = f.perch_heading
        {
            if !f.grounded {
                // 5787B0 → 540A24: the support failure precedes Cross.
                self.anim.machine.force(sid("fall"), 0.2);
                return self.finish(graph, table, clips, f, before, None, 0.);
            }
            self.yaw = yaw;
            if !perching {
                self.go(table, "perch", Some("perch"), 0.1);
            } else {
                let target = sid(if f.perch_point { "perch-point" } else { "perch" });
                if self.anim.machine.state != target {
                    // Installed C3B54 ↔ C3E04: use the authored transition and fade.
                    self.anim.machine.request(table, target);
                }
            }
            let mut step = self.finish(graph, table, clips, f, before, None, 0.)?;
            step.speed = 0.;
            return Ok(step);
        } else if perching && !perch_launch {
            // Another controller (script, hit etc.) takes over.
            self.anim.machine.force(sid("idle"), 0.);
        }
        if ACTIONS.contains(&state.as_str()) {
            if finished {
                self.go(table, "idle", Some("idle"), 0.2);
            }
            return self.finish(graph, table, clips, f, before, None, 0.);
        }
        let grounded_state = !matches!(state.as_str(), "run-jump-long" | "jump-long" | "fall" | "jump-in-place") && !FLIGHT.contains(&state.as_str());
        if grounded_state && f.grounded {
            if f.throw {
                self.anim.machine.force(sid("throw-grenade"), 0.1);
                return self.finish(graph, table, clips, f, before, None, 0.);
            }
            if f.melee {
                self.anim.machine.force(sid("air-punch"), 0.1);
                return self.finish(graph, table, clips, f, before, None, 0.);
            }
            if let Some(side) = f.hurt {
                let target = match side {
                    s if s < 0 => "hero-generic-hit-reaction-left",
                    s if s > 0 => "hero-generic-hit-reaction-right",
                    _ => "hero-generic-hit-reaction",
                };
                self.anim.machine.force(sid(target), 0.1);
                return self.finish(graph, table, clips, f, before, None, 0.);
            }
            if let Some(yaw) = f.aim {
                self.yaw = yaw;
                let target = match f.heading.map(|h| wrap(h - yaw)) {
                    Some(a) if a.abs() > FRAC_PI_4 * 3. => "aim-run-backward",
                    Some(_) => "aim-run-forward",
                    None => "aim-idle",
                };
                if state != target {
                    self.go(table, target, Some(target), 0.15);
                }
                return self.finish(graph, table, clips, f, before, None, 0.);
            }
            if AIM.contains(&state.as_str()) {
                self.go(table, "idle", Some("idle"), 0.2);
            }
        }
        let airborne = matches!(state.as_str(), "run-jump-long" | "jump-long" | "fall" | "jump-in-place") || FLIGHT.contains(&state.as_str());
        if let Some(from_air) = f.wall_rope_grab.filter(|air| *air == airborne) {
            self.anim.machine.force(sid(if from_air { "jump^wall-rope-idle" } else { "wall-rope-enter-bottom-grab" }), 0.1);
            return self.finish(graph, table, clips, f, before, None, 0.);
        }
        if airborne && f.rope_grab {
            self.anim.machine.force(sid("free-rope-grab"), 0.1);
            return self.finish(graph, table, clips, f, before, None, 0.);
        }
        // A wall jump: jump again against a wall during a long jump; the
        // player turns away from the wall.
        if matches!(state.as_str(), "run-jump-long" | "jump-long") && f.wall_ahead && f.jump {
            self.yaw = wrap(self.yaw + PI);
            self.anim.machine.force(sid("wall-jump-90-long-jump"), 0.05);
            return self.finish(graph, table, clips, f, before, Some(JUMP_LIFT), 0.);
        }
        if airborne && f.grab {
            let catch = if state == "wall-rope-jump" { "wall-rope-jump-ledge-end" } else { "fall-grab-edge" };
            self.anim.machine.force(sid(catch), if state == "wall-rope-jump" { 0.2 } else { 0.1 });
            return self.finish(graph, table, clips, f, before, None, 0.);
        }
        let at_rest = state == "idle" || perching || state == "run-idle" || state.starts_with("ambient-") || state.starts_with("idle-turn-") || state.ends_with("-land-idle") || state == "jump-in-place-land" || state.starts_with("fall-land-") && state.ends_with("-idle");
        let moving_state = state == "run" || state.starts_with("idle-run-") || state == "run-180" || state.ends_with("-land-run");
        let mut lift = None;
        let relative = f.heading.map(|h| wrap(h - self.yaw));
        if airborne {
            if f.grounded && state != "jump-in-place" && state != "run-jump-long" {
                if state == "fall" || FLIGHT.contains(&state.as_str()) {
                    let grade = if f.hard_land {
                        "hard"
                    } else if f.dropped < 1.5 {
                        "soft"
                    } else if f.dropped < 4. {
                        "medium"
                    } else {
                        "hard"
                    };
                    let target = format!("fall-land-{grade}-{}", if f.heading.is_some() { "run" } else { "idle" });
                    self.anim.machine.force(sid(&target), 0.1);
                } else if let Some(drive) = self.jump_drive.take() {
                    // D83088+8 -> 6F54F0. Actor+576 lane 1, DC2390.
                    // The neutral pair is deliberately ordered by the
                    // authored SIDs, not by what "med" might suggest.
                    let target = match (drive, f.vertical_velocity > -5.) {
                        (true, true) => "jump-long-land-run",
                        (true, false) => "jump-long-land-run-hard",
                        (false, true) => "jump-long-land-idle-med",
                        (false, false) => "jump-long-land-idle",
                    };
                    self.anim.begin_ground_landing(sid(target));
                } else if f.heading.is_some() {
                    self.anim.machine.force(sid("jump-long-land-run"), 0.1);
                } else {
                    self.go(table, "idle", Some("jump-long-land-idle"), 0.1);
                }
            }
        } else if !f.grounded && f.dropped > FALL_AFTER {
            self.anim.machine.force(sid("fall"), 0.2);
        } else if f.jump
            && (f.heading.is_some() || (f.grounded && f.ground_ledge.is_some()) || !f.in_place_jump_disabled)
        {
            if f.grounded && !f.scripted_jump && let Some(target) = f.vault {
                // 6F0D70 visits Vault before BasicJump. 701DC4 uses
                // achieved speed, not the requested movement set.
                let name = if f.ground_speed > 2. { "run^vault" } else { "idle^vault" };
                self.vault = Some(vault::Action::new(target, &self.anim));
                self.anim.machine.force(sid(name), 0.2);
                return self.finish(graph, table, clips, f, before, None, 0.);
            } else if f.grounded && let Some((name,yaw))=f.ground_ledge {
                self.yaw=yaw;
                // 6D46F0 → 6D4B40 → 4FCE28, ordinary ground entry.
                self.anim.machine.force(sid(name), 0.15);
            } else if let Some(yaw) = f.heading {
                // Direction comes from the host's mapped world stick. The
                // +576 velocity producer that distinguishes idle/run is not
                // reconstructed. Both preparations select the same tree.
                if f.grounded && !f.scripted_jump {
                    self.basic_jump = Some(BasicJump { yaw, launch: None });
                    self.anim.machine.force(sid("run-jump-long"), 0.2);
                } else {
                    self.anim.machine.force(sid("run-jump-long"), 0.1);
                    lift = Some(JUMP_LIFT);
                }
            } else {
                // D80948 +8 gates +16 (6C6EBC requests EED96072).
                // Standing jumps rise too, so they reach edges overhead
                // (the clip's own vertical root motion is not applied).
                self.anim.machine.force(sid("jump-in-place"), 0.1);
                lift = Some(JUMP_LIFT);
            }
        } else if let Some(a) = relative {
            if at_rest {
                let dir = if a.abs() < FRAC_PI_4 {
                    "idle-run-f"
                } else if a.abs() < 3. * FRAC_PI_4 {
                    if a > 0. { "idle-run-r" } else { "idle-run-l" }
                } else {
                    "idle-run-b"
                };
                self.go(table, dir, Some(dir), 0.2);
            } else if state == "run" && a.abs() > 3. * FRAC_PI_4
                // 63F3D4: a zero +80 sends even a full reversal to
                // 63D748 → 63D92C, which keeps run. The positive-row
                // dispatch and its side selection remain approximate.
                && graph.movement_allows_turn(f.movement) != Some(false)
            {
                self.go(table, "run-180", Some("run-180"), 0.2);
            }
        } else if moving_state {
            if state == "run" || state.starts_with("idle-run-") {
                self.go(table, "run-idle", Some("run-idle"), 0.2);
            } else {
                self.go(table, "idle", Some("idle"), 0.2);
            }
        } else if state == "idle" {
            self.rest_time += f.seconds;
            if self.rest_time > AMBIENT_AFTER {
                self.rest_time = 0.;
                let target = AMBIENT[self.ambient % AMBIENT.len()];
                self.ambient += 1;
                self.go(table, target, Some(target), 0.5);
            }
        }
        if state != "idle" || f.heading.is_some() {
            self.rest_time = 0.;
        }
        // Facing: turn toward the stick, quickly while running and over the
        // start and reversal clips.
        let old_yaw = self.yaw;
        if let Some(task) = &self.basic_jump
            && (basic_preparation(self.anim.machine.state) || self.anim.machine.state == sid("jump-long"))
        {
            // 6C7BBC → 92AE58. Facing turns independently of the trajectory.
            self.yaw = wrap(self.yaw + wrap(task.yaw - self.yaw) * (5. * f.seconds).clamp(0., 1.));
        } else if let Some(h) = f.heading {
            let name = self.name(table);
            if !matches!(name.as_str(), "jump-long" | "run-jump-long" | "fall") {
                let rate = if name == "run" { TURN_RATE } else { TURN_RATE * 0.75 };
                let d = wrap(h - self.yaw);
                self.yaw = wrap(self.yaw + d.clamp(-rate * f.seconds, rate * f.seconds));
            }
        }
        let rate = if f.seconds > 0. { wrap(self.yaw - old_yaw) / f.seconds } else { 0. };
        self.yaw_rate += (rate - self.yaw_rate) * (f.seconds * 8.).min(1.);
        let lean = (self.yaw_rate / LEAN_RATE).clamp(-1., 1.);
        self.finish(graph, table, clips, f, before, lift, lean)
    }

    /// Present the state and report the step.
    #[allow(clippy::too_many_arguments)]
    fn finish(&mut self, graph: &mut Graph, table: &StateTable, clips: &HashMap<u32, ClipInfo>, f: &Frame, before: u32, lift: Option<f32>, lean: f32) -> Result<Step> {
        // sub_6A4618 blends the run and walk clips by tangential speed.
        let rope_speed = f.wall_rope_linear_speed.abs();
        let rope_walk = 1. - ((rope_speed - 1.6) / (5. - 1.6)).clamp(0., 1.);
        let mut inputs = Inputs {
            info: vec![(60, f.ground_speed), (0xd8, rope_speed / (5. - 3.4 * rope_walk)), (0xdc, rope_walk), (28, lean.max(0.)), (32, (-lean).max(0.)), (40, (f.slope * 2.).clamp(0., 1.)), (44, (-f.slope * 2.).clamp(0., 1.))],
            instance: vec![(28, u32::from(f.wall_rope_left)), (48, f.movement), (52, f.weapon)],
            phase: 0.,
        };
        // D74A58 +C (59D940/44) republishes F504FC into instance +36 on
        // every pull-up update, not just the frame that left Hang. The exit
        // at 5906BC, not the lack of a new foot sweep, clears the selector.
        let state = self.anim.machine.state;
        if state != sid("ledge-climb-up") && state != sid("ledge-climb-up-2") {
            self.pullup_support = None;
        }
        // anim-player +20C94 (idle), +21180 (shuffle), +4B190 (step).
        // The discrete selector and the filtered pose weight are distinct.
        if let Some(support) = f.ledge_support {
            let weight = LedgeBlend::sample(&mut self.ledge_blend, support, f.seconds);
            inputs.info.extend([(80, weight), (0, weight)]);
            inputs.instance.push((36, support as u32));
            // +F7C/+1220 select these two *rate* clips for
            // walk-hurt/run-hurt (14/11); not necessarily the
            // visible clips. 591334 -> 58DF08 uses CD +28 * +36.
            if shimmy(self.anim.machine.state) && f.shimmy_input.is_some()
                && ["walk-hurt", "run-hurt"].iter().any(|m| graph.movement_index(sid(m)) == Some(f.movement))
                && let Some(input) = self.shimmy_blend
                && let Some(braced) = clips.get(&sid("ledge-grab-strafe-r-hurt"))
                && let Some(hanging) = clips.get(&sid("ledge-hang-strafe-r-med-hurt"))
            {
                let t = weight.clamp(0., 1.);
                let rate = (1. - t) * braced.fps * braced.phase_per_frame + t * hanging.fps * hanging.phase_per_frame;
                // 5A63C0 writes the absolute, post-clearance axis.
                // 5907B4 writes the independently filtered clock.
                inputs.info.extend([(76, input.weight.abs()), (88, rate)]);
            }
        } else {
            self.ledge_blend = None;
            if let Some(support) = self.pullup_support {
                inputs.instance.push((36, support as u32));
            } else if (state == sid("edge^vault") || state == sid("vault^edge"))
                && let Some(support) = self.vault.as_ref().and_then(vault::Action::support)
            {
                inputs.instance.push((36, support as u32));
            }
        }
        if supported_turn(self.anim.machine.state) {
            if let Some((ids, mask)) = self.supported_corner {
                for (i, clip) in ids.into_iter().enumerate() {
                    let off = i as u32 * 4;
                    inputs.instance.extend([(208 + off, clip), (220 + off, mask & (1 << i))]);
                }
            }
        } else {
            self.supported_corner = None;
        }
        if outside_corner_state(self.anim.machine.state) {
            // 53A2D0 → 536F18, ordinary uninterrupted action +404.
            // Use actor default instance[288] (anim-player +7284),
            // not the graph scratch block's implicit zero. 58E68C's
            // separate runtime speed modifiers are not modeled here.
            inputs.info.push((92, 1.));
            inputs.instance.push((288, 1f32.to_bits()));
        }
        if self.anim.machine.state == sid("climb-short-run") || self.anim.machine.state == sid("climb-short-close-run") {
            // 6CFB50: both +296 values clamp to 1 (child.duration >= .25).
            // anim-player +42064 and +42458 run the same rate lambda.
            // +300 snapshots the movement metadata, not actual speed.
            let rate = self.short_run_rate;
            inputs.instance.extend([(296, 1f32.to_bits()), (300, rate.to_bits())]);
        }
        if overhead_forward(state) && let Some(length) = f.bar_stride {
            let blend = self.bar_blend.get_or_insert(OverheadBlend { value: 0.5, speed: 0. });
            inputs.info.push((120, blend.advance(length, f.seconds)));
        } else {
            self.bar_blend = None;
        }
        if let Some(phase) = f.ground_ledge_phase {
            inputs.info.push((352, phase));
        }
        // anim-player +49A44: phase + from-ups(info[568 + 24], dt).
        if let Some(phase) = f.rope_phase {
            inputs.info.push((592, self.rope_phase_step(phase, f.seconds).0));
        }
        if f.off_balance.is_some() {
            // 0x65c390: horizontal steering expressed in player space,
            // signed smoothed component split into opposite blend channels.
            let angle=f.heading.map(|h|h-self.yaw);
            let target=angle.map_or(0.,f32::sin);
            let dt=f.seconds;let [velocity,current]=self.balance_motion;
            let exp=1./(1.+dt+0.48*dt*dt+0.235*dt*dt*dt);
            let dx=current-target;let d=dt*(dx+velocity);
            self.balance_motion=[(velocity-d)*exp,target+(dx+d)*exp];
            let side=self.balance_motion[1].clamp(-1.,1.);
            inputs.info.extend([(632,(-side).max(0.)),(636,side.max(0.)),(640,0.8+0.4*(0.5+0.5*angle.map_or(0.,f32::cos)))]);
        }
        if !jumping(self.anim.machine.state) {
            self.jump_parts = None;
            self.upward_jump = None;
        } else if let Some(jump) = self.upward_jump {
            jump.publish(&mut inputs);
        }
        let parts = self.jump_parts;
        let stealth_ground = f.uc3_stealth_ground.filter(|_| graph.dc.uc3
            && matches!(state, x if x == sid("run") || x == sid("run-idle")
                || x == sid("idle-run-f") || x == sid("idle-run-fr") || x == sid("idle-run-fl")
                || x == sid("idle-run-r") || x == sid("idle-run-l") || x == sid("idle-run-b")
                || x == sid("idle-run-br") || x == sid("idle-run-bl")));
        let map = |id| {
            if let Some(native) = stealth_ground.and_then(|overlay| overlay.clip(id))
                && clips.get(&native).is_some_and(|c| !c.partial && !c.additive && c.duration > 0.
                    && (id != sid("relaxed-run") || c.looping)) {
                return native;
            }
            parts.and_then(|p| JUMP_LEAVES.iter().position(|&leaf| leaf == id).map(|i| p[i])).unwrap_or(id)
        };
        // 561FD4 timestamps the request, 561998 samples the 300 Hz
        // world clock, including the entry tick. A loop is not re-entry.
        let id = self.anim.machine.state;
        if climb_edge(id) && let Some((height, _)) = f.edge_climb {
            // 55F844 -> 2D2BC0 +68. anim-player +107E0C selects the tall leaf.
            inputs.instance.push((68, u32::from(height > 1.2)));
        }
        self.anim.push_channel = if id == sid("edge-push-left") || id == sid("edge-push-right") {
            let start = self.anim.push_channel.filter(|_| id == before).map_or(f.jump_tick, |(start, _)| start);
            let t = ((f.jump_tick - start) as f32 * (1. / 300.) / 2.5).clamp(0., 1.);
            Some((start, t + (1. - t) * 0.1))
        } else { None };
        let (mut layers, speed) = self.anim.present(graph, table, clips, &map, inputs.clone(), before, f.seconds)?;
        // Native 0x679e30 -> 0x2d9484 -> 0x2e7c38: separate layer, a
        // 0.2 s blend-in and clip phase. Never use its align or duration
        // to drive feet, jump acceptance, or the locomotion state machine.
        if let Some(shot)=self.run_shot.as_mut() {
            let mut duration=0.0f32;
            if let Some(state)=table.get(shot.tree) {
                let leaves=graph.evaluate_bound(state.tree, &inputs, clips, &|id| id)?;
                for leaf in leaves {
                    let Some(c)=clips.get(&leaf.clip).filter(|c|c.additive && c.duration>0. && leaf.weight>0.) else {continue};
                    duration=duration.max(c.duration);
                    if shot.elapsed<c.duration {layers.push(Layer {clip:c.name.clone(),time:shot.elapsed,looping:true,weight:leaf.weight*shot.weight*(shot.elapsed/0.2).min(1.),additive:true,partial:c.partial});}
                }
            }
            shot.elapsed+=f.seconds;
            if shot.elapsed>=duration {self.run_shot=None;}
        }
        let changed = self.anim.machine.state != before;
        let root = self.anim.root(clips, f.seconds);
        let state = self.anim.machine.state;
        if !basic_preparation(state) && state != sid("jump-long") { self.basic_jump = None; }
        let basic_motion = self.basic_jump.as_mut().and_then(|task| task.motion(&self.anim, clips, f));
        Ok(Step { layers, basic_motion, speed, lift, state: changed.then(|| self.name(table)), mode: self.mode(table), root })
    }

    /// BCAS20097 0x617e2c..0x617e5c, 0x61800c..0x6180d8. Ignore
    /// backwards jitter and advances over half a cycle. A backwards jump
    /// greater than half a cycle is a wrap and requests the next tree.
    fn rope_phase_step(&self, desired: f32, dt: f32) -> (f32, bool) {
        if dt <= 0. || self.anim.duration <= 0. {
            return (0., false);
        }
        let delta = desired - self.anim.machine.time / self.anim.duration;
        if delta < -0.5 {
            ((delta + 1.) / dt, true)
        } else if (0.0..=0.5).contains(&delta) {
            (delta / dt, false)
        } else {
            (0., false)
        }
    }
}
