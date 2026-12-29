// SPDX-License-Identifier: MPL-2.0
//! Blend trees of the player's animation states (`anim-player.bin`).
//!
//! A state's node (state record +0x10) is one of:
//! - a blend node (type `StringId` `0xb249ac72`): `{left, right, flags,
//!   weight lambda, f32 1.0}`; the lambda gets `(node, info, phase,
//!   instance)` and returns the right child's weight;
//! - a select node (`0x1c3f471c`): `{default, alternatives array, flags,
//!   selector lambda, 0}`; the lambda gets `(node, info, instance)` and
//!   returns the child to evaluate (`default` or an element of the array);
//! - `anim-node-animation`: `{clip StringId, ?, ?, phase lambda, ?, clip
//!   lambda}`; the phase lambda `(node, info, instance, state phase, key span)`
//!   returns the phase to sample (look sweeps read it from `info`: the
//!   NPCs' +144), the clip lambda `(node, info, instance)` a clip
//!   `StringId` replacing the stored one (`face-reaction`).
//!
//! The lambdas read two blocks the PPU fills per actor. `info` holds
//! the state's floats: for the locomotion states (from the clips their
//! blends lead to) +28/+32 lean right/left, +40 the walk blend, +44 the
//! downhill spine, +48/+52 stairs up/down; `+0x228` is a cycle phase.
//! `instance` holds enums at +36: +48 the movement type (the index of the
//! `#b35a5e92` table, `walk-hurt` 14), +52 the weapon (the `weapon-base`
//! overlay list, `no-weapon` 1, `long-gun` 3). A blend whose right side is
//! an additive clip (ANIM resource flag bit 1, local deltas) adds it on top of the left
//! side. The flags words are not interpreted. Inputs the adapter does not
//! produce stay zero, which selects the default branches.
use crate::dc::{Dc, sid};
use crate::script::{MAX_ARGS, Natives, Outcome, Status, Thread};
use anyhow::{Context, Result, bail, ensure};

pub const TYPE_BLEND: u32 = 0xb249_ac72;
pub const TYPE_SELECT: u32 = 0x1c3f_471c;
pub const TYPE_ANIMATION: u32 = sid("anim-node-animation");
/// The movement-type table: `{array, count}` of 0x6c-byte records with the
/// type's `StringId` at +0x40, its name at +0x48 and its index at +0x4c.
const MOVEMENT_TYPES: u32 = 0xb35a_5e92;
const INFO_BYTES: usize = 0x400;
const INSTANCE_BYTES: usize = 0x200;
const MAX_DEPTH: usize = 48;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Leaf {
    pub clip: u32,
    pub weight: f32,
    pub additive: bool,
    /// Sparse absolute pose overriding its authored joints, never the base clock.
    pub partial: bool,
    /// Sample phase (0–1) from the leaf's phase lambda; `None` follows the
    /// state's phase.
    pub phase: Option<f32>,
}

/// Per-frame inputs: `(byte offset, value)` writes into the two blocks.
#[derive(Clone, Debug, Default)]
pub struct Inputs {
    pub info: Vec<(u32, f32)>,
    pub instance: Vec<(u32, u32)>,
    pub phase: f32,
}

pub struct Graph {
    pub dc: Dc,
    /// The module's name `StringId` (`anim-player`, `anim-npc`).
    pub module: u32,
    info: u32,
    instance: u32,
    /// UC3 tree and state lambdas take holders, not the blocks: leaves
    /// and blends `(info holder, instance holder[, phase])`, state
    /// lambdas `(state, info holder, ...)`, each reading `*(holder + 8)`.
    /// That native object nests pointers (+0x14, +0x44) the runtime has
    /// not reconstructed; it is zero here, so lambdas that follow them
    /// fault and the node keeps its authored default (see `uc3_faults`).
    uc3: Option<(u32, u32)>,
    /// UC3 lambda calls that faulted and fell back to the stored value.
    pub uc3_faults: u64,
    /// Movement-type `StringId` by index.
    pub movement_types: Vec<u32>,
    /// 63F2EC → 644E54; +80 gates the directed turn out of run.
    movement_turns: Vec<bool>,
    /// 6CFB50 reads the selected DC movement row +36 on landing.
    short_climb_rates: Vec<f32>,
    /// Weapon `StringId` by index.
    pub weapons: Vec<u32>,
    pub(crate) foot_pose: Option<crate::scene::AnklePose>,
}

/// `lerp-scale`, `minmax` and `angle-mod`, the only natives the tree
/// lambdas call (PPU 0x1416cc, 0x14ab64 and 0x2db59c).
#[derive(Default)]
struct TreeNatives<'a> {
    motion: Option<&'a std::collections::HashMap<u32, crate::player::ClipInfo>>,
    feet: Option<[glam::Vec3; 2]>,
    errors: Vec<String>,
}

const PHASE_NAMES: [&str; 4] = ["calc-start-phase", "calc-start-phase-range", "calc-start-phase-max-frames", "calc-new-phase-from-speed"];
const LERP_SCALE: u32 = 0;
const MINMAX: u32 = 1;
const ANGLE_MOD: u32 = 2;

impl Natives for TreeNatives<'_> {
    fn call(&mut self, _dc: &mut Dc, id: u32, a: &[u32; MAX_ARGS], argc: u32) -> Result<(u32, Status)> {
        let f = |i: usize| f32::from_bits(a[i]);
        let v = match (id, argc) {
            // `t = clamp((x − a) / (b − a), 0, 1)`, `c (1 − t) + d t`.
            (LERP_SCALE, 5) => {
                let t = ((f(4) - f(0)) / (f(1) - f(0))).max(0.);
                let t = if t.is_nan() { 0. } else { t.min(1.) };
                (1. - t) * f(2) + t * f(3)
            }
            // `min(max(x, lo), hi)`.
            (MINMAX, 3) => f(0).max(f(1)).min(f(2)),
            // `fmod(x, 360)` brought into [−180, 180].
            (ANGLE_MOD, 1) => {
                let r = f(0) % 360.;
                if r < -180. {
                    r + 360.
                } else if r <= 180. {
                    r
                } else {
                    r - 360.
                }
            }
            (3..=6, _) => {
                let motion = self.motion.context("phase callback without player clips")?;
                let op = crate::player::phase_native(sid(PHASE_NAMES[(id - 3) as usize])).unwrap();
                op.evaluate(&a[..argc as usize], |id| motion.get(&id), || self.feet)?
            }
            (7, 2) => f(0) * f(1),
            // player-lerp-anim-update-rate (BCAS20097 2DB638).
            // The two arguments are resolved clip SIDs, not durations.
            (8, 4) => {
                let motion = self.motion.context("jump rate without player clips")?;
                let rate = |id| -> Result<f32> {
                    let c = motion.get(&id).context("jump rate without selected clip")?;
                    Ok(if c.phase_frames > 1 { c.fps * c.phase_per_frame } else { 0. })
                };
                (1. - f(3)) * rate(a[1])? + f(3) * rate(a[2])?
            }
            _ => bail!("anim tree native {id} with {argc} arguments"),
        };
        Ok((v.to_bits(), Status::Continue))
    }
    fn lookup(&self, s: u32) -> Option<u32> {
        if s == sid("lerp-scale") {
            Some(LERP_SCALE)
        } else if s == sid("minmax") {
            Some(MINMAX)
        } else if s == sid("angle-mod") {
            Some(ANGLE_MOD)
        } else if s == sid("from-ups") {
            Some(7)
        } else if s == sid("player-lerp-anim-update-rate") {
            Some(8)
        } else {
            PHASE_NAMES.iter().position(|n| sid(n) == s).map(|i| 3 + i as u32)
        }
    }
    fn error(&mut self, message: String) {
        self.errors.push(message);
    }
}

impl Graph {
    /// Load the player's `anim-player.bin`.
    pub fn new(bytes: &[u8]) -> Result<Self> {
        let graph = Self::load("anim-player", bytes)?;
        // UC3's anim-player has no movement-type table (#b35a5e92).
        ensure!(graph.dc.uc3 || !graph.movement_types.is_empty(), "anim-player.bin without its movement-type table");
        Ok(graph)
    }

    /// Load an animation module (`anim-player`, `anim-npc`). Only
    /// `anim-player` defines the movement-type table.
    pub fn load(name: &str, bytes: &[u8]) -> Result<Self> {
        let mut dc = Dc::default();
        dc.load(sid(name), bytes)?;
        if dc.uc3 {
            uc3_anim_actor(&mut dc, sid(name))?;
        }
        let module = dc.module(sid(name)).context("animation module")?.clone();
        let entry = |name: u32| module.entries.iter().find(|(n, _)| *n == name).map(|(_, a)| *a);
        let m = &dc.mem;
        let mut movement_types = Vec::new();
        let mut movement_turns = Vec::new();
        let mut short_climb_rates = Vec::new();
        if let Some(table) = entry(MOVEMENT_TYPES) {
            let (array, count) = (m.u32(table)?, m.u32(table + 4)?);
            ensure!(count <= 256, "ND movement-type count");
            movement_types = vec![0; count as usize];
            movement_turns = vec![false; count as usize];
            short_climb_rates = vec![1.; count as usize];
            for i in 0..count {
                let r = array + 0x6c * i;
                let index = m.u32(r + 0x4c)? as usize;
                ensure!(index < movement_types.len(), "ND movement-type index");
                movement_types[index] = m.u32(r + 0x40)?;
                movement_turns[index] = m.u32(r + 0x50)? != 0;
                short_climb_rates[index] = (m.f32(r + 36)? * 0.296_735_9).max(1.);
            }
        }
        let mut weapons = Vec::new();
        for (_, a) in &module.entries {
            if m.type_of(*a).ok() == Some(sid("player-overlay-info")) && m.u32(a + 4).ok() == Some(sid("weapon-base")) {
                let n = m.u32(a + 8)?;
                ensure!(n <= 64, "ND weapon count");
                let list = m.u32(a + 0xc)?;
                weapons = (0..n).map(|i| m.u32(list + 8 * i + 4)).collect::<Result<_>>()?;
            }
        }
        let info = dc.mem.alloc(INFO_BYTES)?;
        let instance = dc.mem.alloc(INSTANCE_BYTES)?;
        let uc3 = if dc.uc3 {
            let holders = dc.mem.alloc(0x18)?;
            dc.mem.write_u32(holders + 8, info)?;
            dc.mem.write_u32(holders + 0x14, instance)?;
            Some((holders, holders + 0xc))
        } else { None };
        Ok(Self { dc, module: sid(name), info, instance, uc3, uc3_faults: 0, movement_types, movement_turns, short_climb_rates, weapons, foot_pose: None })
    }

    pub fn movement_index(&self, name: u32) -> Option<u32> {
        self.movement_types.iter().position(|s| *s == name).map(|i| i as u32)
    }

    pub(crate) fn movement_allows_turn(&self, index: u32) -> Option<bool> {
        self.movement_turns.get(index as usize).copied()
    }

    pub(crate) fn short_climb_rate(&self, index: u32) -> Option<f32> {
        self.short_climb_rates.get(index as usize).copied()
    }

    pub fn weapon_index(&self, name: u32) -> Option<u32> {
        self.weapons.iter().position(|s| *s == name).map(|i| i as u32)
    }

    /// Every clip a tree can reach, for loading.
    pub fn clips(&self, node: u32) -> Vec<u32> {
        let mut out = Vec::new();
        self.collect(node, 0, &mut out);
        out.sort_unstable();
        out.dedup();
        out
    }

    fn collect(&self, node: u32, depth: usize, out: &mut Vec<u32>) {
        let m = &self.dc.mem;
        if node == 0 || depth > MAX_DEPTH {
            return;
        }
        match m.type_of(node) {
            Ok(TYPE_BLEND) => {
                for at in [node, node + 4] {
                    if let Ok(c) = m.u32(at) {
                        self.collect(c, depth + 1, out);
                    }
                }
            }
            Ok(TYPE_SELECT) => {
                if let Ok(c) = m.u32(node) {
                    self.collect(c, depth + 1, out);
                }
                if let Ok(array) = m.u32(node + 4).and_then(|a| if a == 0 { Ok(Vec::new()) } else { self.array(a) }) {
                    for c in array {
                        self.collect(c, depth + 1, out);
                    }
                }
            }
            Ok(TYPE_ANIMATION) => {
                if let Ok(c) = m.u32(node) {
                    out.push(c);
                }
            }
            _ => {}
        }
    }

    /// Alternatives of a select node. DC arrays carry no length; the
    /// elements are taken while they point at tree nodes.
    fn array(&self, at: u32) -> Result<Vec<u32>> {
        let m = &self.dc.mem;
        let mut out = Vec::new();
        for i in 0..64 {
            let Ok(v) = m.u32(at + 4 * i) else { break };
            if !matches!(m.type_of(v), Ok(TYPE_BLEND | TYPE_SELECT | TYPE_ANIMATION)) {
                break;
            }
            out.push(v);
        }
        Ok(out)
    }

    /// Whether a state's mirror lambda (`State::mirror`) asks for the
    /// mirrored clips, with the inputs of the last evaluation.
    /// BCAS20097 58D5F4 → 158180/158288. Named movement selectors take
    /// (info, instance); they are not the three-argument tree leaves.
    pub(crate) fn resolve_movement_clip(&mut self, name: u32) -> Result<u32> {
        let lambda = self.dc.module(self.module)
            .and_then(|m| m.entries.iter().find(|(id, _)| *id == name))
            .map(|&(_, at)| at).context("missing movement selector")?;
        self.call(lambda, &[self.info, self.instance])
    }

    pub fn mirrored(&mut self, lambda: u32) -> bool {
        let args = match self.uc3 { Some((info, instance)) => [0, info, instance], None => [0, self.info, self.instance] };
        lambda != 0 && self.call(lambda, &args).is_ok_and(|v| v != 0)
    }

    fn call(&mut self, lambda: u32, args: &[u32]) -> Result<u32> {
        let mut natives = TreeNatives::default();
        self.call_with(lambda, args, &mut natives)
    }

    /// 2E265C resolves state +44 (or +14), independently of 2E0814's
    /// leaf bindings. Use the same info/instance as the current node.
    pub(crate) fn primary_clip(&mut self, state: &crate::anim_state::State) -> Result<u32> {
        let script = self.dc.mem.u32(state.address + 0x44)?;
        if script == 0 { return Ok(state.animation); }
        if let Some((info, instance)) = self.uc3 {
            return Ok(self.uc3_call(script, &[state.address, info, instance]).unwrap_or(state.animation));
        }
        self.call(script, &[state.address, self.info, self.instance])
    }

    pub(crate) fn state_phase(&mut self, s: &crate::anim_state::State, enter: bool, clips: &std::collections::HashMap<u32, crate::player::ClipInfo>, phase: f32, rate: f32, dt: f32) -> Result<f32> {
        let feet = if enter { self.foot_pose.as_ref().and_then(|p| p.sample()) } else { None };
        let mut natives = TreeNatives { errors: Vec::new(), motion: Some(clips), feet };
        if let Some((info, instance)) = self.uc3 {
            // UC3 update-phase lambdas take six arguments with the info
            // holder second; without its native object, advance linearly.
            let lambda = if enter { s.entry_phase } else { s.update_phase };
            let args = [s.address, info, phase.to_bits(), rate.to_bits(), dt.to_bits(), instance];
            return Ok(match self.call_with(lambda, &args, &mut natives) {
                Ok(v) if f32::from_bits(v).is_finite() => f32::from_bits(v),
                _ => {
                    self.uc3_faults += 1;
                    if enter { 0. } else { phase + rate * dt }
                }
            });
        }
        let args = [s.address, self.info, self.instance, phase.to_bits(), rate.to_bits(), dt.to_bits()];
        let (lambda, args) = if enter { (s.entry_phase, &args[..4]) } else { (s.update_phase, &args[..]) };
        Ok(f32::from_bits(self.call_with(lambda, args, &mut natives)?))
    }

    /// A UC3 lambda, counting a fault instead of failing the evaluation.
    fn uc3_call(&mut self, lambda: u32, args: &[u32]) -> Option<u32> {
        let v = self.call(lambda, args).ok();
        if v.is_none() { self.uc3_faults += 1; }
        v
    }

    fn call_with(&mut self, lambda: u32, args: &[u32], natives: &mut TreeNatives<'_>) -> Result<u32> {
        let mut thread = Thread::new(&self.dc, lambda, args)?;
        match thread.run(&mut self.dc, natives)? {
            Outcome::Returned(v) if natives.errors.is_empty() => Ok(v),
            Outcome::Returned(_) => bail!("anim tree lambda: {}", natives.errors.join("; ")),
            other => bail!("anim tree lambda ended with {other:?}"),
        }
    }

    /// Evaluate a state's tree into weighted clips (`additive` tells which
    /// clips hold deltas). Leaves of the same clip are merged.
    pub fn evaluate(&mut self, node: u32, inputs: &Inputs, additive: &dyn Fn(u32) -> bool) -> Result<Vec<Leaf>> {
        self.evaluate_layered(node,inputs,additive,&|_| false)
    }

    pub(crate) fn evaluate_layered(&mut self, node:u32, inputs:&Inputs, additive:&dyn Fn(u32)->bool, partial:&dyn Fn(u32)->bool)->Result<Vec<Leaf>> {
        self.set_inputs(inputs)?;
        // Structural queries have no bound CD records.
        self.evaluate_loaded(node, inputs, additive, partial, &|_| 0.)
    }

    /// 2E0814 binds a logical leaf through the current animation set.
    /// 2E01E8 reads that binding, not the state's main clock or the
    /// number of decoded joint samples. One key spans zero intervals.
    pub(crate) fn evaluate_bound(
        &mut self, node: u32, inputs: &Inputs,
        clips: &std::collections::HashMap<u32, crate::player::ClipInfo>,
        resolve: &dyn Fn(u32) -> u32,
    ) -> Result<Vec<Leaf>> {
        self.set_inputs(inputs)?;
        let binding = |id| clips.get(&resolve(id));
        self.evaluate_loaded(node, inputs,
            &|id| binding(id).is_some_and(|c| c.additive),
            // 2E0C14 returns an empty joint mask for an unresolved
            // descriptor. 2E1044 still emits the left decode at w=1
            // if the right mask doesn't cover it (null pose 0xA0002).
            // A missing leaf owns no channels; like a sparse overlay it
            // cannot attenuate a present full base. The presenter skips
            // its null binding, without inventing an alternate clip.
            &|id| binding(id).is_none_or(|c| c.partial),
            &|id| binding(id).map_or(0., |c| c.phase_frames.saturating_sub(1) as f32))
    }

    pub(crate) fn set_inputs(&mut self, inputs: &Inputs) -> Result<()> {
        for (block, len) in [(self.info, INFO_BYTES), (self.instance, INSTANCE_BYTES)] {
            for o in (0..len as u32).step_by(4) {
                self.dc.mem.write_u32(block + o, 0)?;
            }
        }
        for (o, v) in &inputs.info {
            ensure!((*o as usize) + 4 <= INFO_BYTES, "anim info offset");
            self.dc.mem.write_u32(self.info + o, v.to_bits())?;
        }
        for (o, v) in &inputs.instance {
            ensure!((*o as usize) + 4 <= INSTANCE_BYTES, "anim instance offset");
            self.dc.mem.write_u32(self.instance + o, *v)?;
        }
        Ok(())
    }

    fn evaluate_loaded(&mut self, node: u32, inputs: &Inputs, additive: &dyn Fn(u32) -> bool, partial: &dyn Fn(u32) -> bool, span: &dyn Fn(u32) -> f32) -> Result<Vec<Leaf>> {
        let mut out = Vec::new();
        self.node(node, 1., inputs.phase, additive, partial, span, 0, &mut out)?;
        let mut merged: Vec<Leaf> = Vec::with_capacity(out.len());
        for l in out {
            match merged.iter_mut().find(|m| m.clip == l.clip && m.additive == l.additive && m.partial == l.partial && m.phase == l.phase) {
                Some(m) => m.weight += l.weight,
                None => merged.push(l),
            }
        }
        merged.retain(|l| l.weight > 1e-4);
        Ok(merged)
    }

    fn node(&mut self, node: u32, weight: f32, phase: f32, additive: &dyn Fn(u32) -> bool, partial: &dyn Fn(u32) -> bool, span: &dyn Fn(u32) -> f32, depth: usize, out: &mut Vec<Leaf>) -> Result<()> {
        ensure!(depth <= MAX_DEPTH, "ND anim tree depth");
        if node == 0 || weight <= 1e-4 {
            return Ok(());
        }
        let m = &self.dc.mem;
        match m.type_of(node)? {
            TYPE_BLEND => {
                let (left, right, lambda) = (m.u32(node)?, m.u32(node + 4)?, m.u32(node + 0xc)?);
                let stored = m.f32(node + 0x10)?;
                let w = if lambda == 0 { stored }
                    else if let Some((info, instance)) = self.uc3 { self.uc3_call(lambda, &[info, instance, phase.to_bits()]).map_or(stored, f32::from_bits) }
                    else { f32::from_bits(self.call(lambda, &[node, self.info, phase.to_bits(), self.instance])?) };
                let w = if w.is_finite() { w.clamp(0., 1.) } else { 0. };
                let mut right_leaves = Vec::new();
                self.node(right, 1., phase, additive, partial, span, depth + 1, &mut right_leaves)?;
                let delta = !right_leaves.is_empty() && right_leaves.iter().all(|l| additive(l.clip));
                // A sparse absolute pose applies only to named joint tracks.
                // At weight one, the rest of the rig still uses the base tree.
                let sparse = right_leaves.iter().any(|l|l.weight>1e-4) && right_leaves.iter().filter(|l|l.weight>1e-4).all(|l|partial(l.clip) || additive(l.clip));
                let start = out.len();
                self.node(left, if delta || sparse { weight } else { weight * (1. - w) }, phase, additive, partial, span, depth + 1, out)?;
                if sparse && !delta {
                    attenuate_overlapping_sparse(&mut out[start..], &right_leaves, w);
                }
                out.extend(right_leaves.into_iter().map(|l| Leaf { weight: l.weight * weight * w, additive: delta || l.additive, ..l }));
            }
            TYPE_SELECT => {
                let (default, lambda) = (m.u32(node)?, m.u32(node + 0xc)?);
                let target = if lambda == 0 { default }
                    else if let Some((info, instance)) = self.uc3 { self.uc3_call(lambda, &[info, instance]).unwrap_or(default) }
                    else { self.call(lambda, &[node, self.info, self.instance])? };
                self.node(if target == 0 { default } else { target }, weight, phase, additive, partial, span, depth + 1, out)?;
            }
            TYPE_ANIMATION => {
                let (stored, phase_lambda, clip_lambda) = (m.u32(node)?, m.u32(node + 0xc)?, m.u32(node + 0x14)?);
                let clip = if clip_lambda == 0 { stored }
                    else if let Some((info, instance)) = self.uc3 { self.uc3_call(clip_lambda, &[info, instance]).filter(|c| *c != 0).unwrap_or(stored) }
                    else { Some(self.call(clip_lambda, &[node, self.info, self.instance])?).filter(|c| *c != 0).unwrap_or(stored) };
                let phase = if phase_lambda == 0 { None } else if let Some((info, instance)) = self.uc3 {
                    self.uc3_call(phase_lambda, &[info, instance, phase.to_bits()]).map(f32::from_bits)
                        .filter(|p| p.is_finite()).map(|p| p.clamp(0., 1.))
                } else {
                    // 2E03BC..2E03FC → 2DF794: fifth argument is a float.
                    let args = [node, self.info, self.instance, phase.to_bits(), span(clip).to_bits()];
                    let sample = f32::from_bits(self.call(phase_lambda, &args)?);
                    sample.is_finite().then(|| sample.clamp(0., 1.))
                };
                out.push(Leaf { clip, weight, additive: false, partial: partial(clip), phase });
            }
            other => bail!("ND anim node type {other:08x}"),
        }
        Ok(())
    }
}

/// A right-hand sparse absolute pose leaves the body's other channels alone.
/// If the left subtree *already supplies that same clip*, the two samples
/// cover the same authored joints. The right branch takes its weighted share
/// of those joints from the left, not a second full share. This matters even
/// when the two samples have different phases. Do not cap the final scene
/// weights: that would still misweight the ordinary crossfade.
fn attenuate_overlapping_sparse(left: &mut [Leaf], right: &[Leaf], mix: f32) {
    for l in left.iter_mut().filter(|l| l.partial && !l.additive) {
        let covered: f32 = right.iter().filter(|r| r.partial && !r.additive && r.clip == l.clip)
            .map(|r| r.weight).sum();
        l.weight *= 1. - mix * covered.min(1.);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn call(id: u32, args: &[f32]) -> f32 {
        let mut a = [0u32; MAX_ARGS];
        for (i, v) in args.iter().enumerate() {
            a[i] = v.to_bits();
        }
        let mut n = TreeNatives::default();
        f32::from_bits(n.call(&mut Dc::default(), id, &a, args.len() as u32).unwrap().0)
    }

    #[test]
    fn nested_injured_arm_overlays_replace_only_their_covered_joints() {
        let leaf = |clip, weight, partial, additive, phase| Leaf { clip, weight, partial, additive, phase };
        let arm = sid("idle-hurt-arm-l-part");
        let arm2 = leaf(arm, 1., true, false, Some(0.5));
        let mut left = [leaf(1, 1., false, false, None), leaf(arm, 1., true, false, Some(0.1)),
                        leaf(2, 0.4, true, false, None), leaf(arm, 0.3, false, true, None)];
        attenuate_overlapping_sparse(&mut left, &[arm2], 0.64);
        assert!((left[1].weight - 0.36).abs() < 1e-6);
        assert!((left[1].weight + 0.64 - 1.).abs() < 1e-6);
        assert_eq!((left[0].weight, left[2].weight, left[3].weight), (1., 0.4, 0.3));
    }

    #[test]
    fn lerp_scale_and_minmax_follow_the_ppu_natives() {
        assert!((call(LERP_SCALE, &[0.4, 1., 0., 1., 0.7]) - 0.5).abs() < 1e-6);
        assert_eq!(call(LERP_SCALE, &[0.4, 1., 0., 1., 0.1]), 0.);
        assert_eq!(call(LERP_SCALE, &[0.4, 1., 2., 4., 5.]), 4.);
        assert_eq!(call(MINMAX, &[1.5, 0., 1.]), 1.);
        assert_eq!(call(MINMAX, &[-0.5, 0., 1.]), 0.);
        assert_eq!(call(ANGLE_MOD, &[270.]), -90.);
        assert_eq!(call(ANGLE_MOD, &[-540.]), -180.);
        assert_eq!(call(ANGLE_MOD, &[90.]), 90.);
        let n = TreeNatives::default();
        assert_eq!(n.lookup(sid("lerp-scale")), Some(LERP_SCALE));
        assert_eq!(n.lookup(sid("set-walk-type")), None);
    }
}

const ANIM_NODE_TYPES: [u32; 3] = [TYPE_BLEND, TYPE_SELECT, TYPE_ANIMATION];

/// Copy a UC3 `anim-actor` into the UC2 layout [`crate::anim_state`] and
/// this module read, on the module's script heap, and point the module
/// entry at the copy.
///
/// The UC3 actor has a seventh name pair (`anim-player-top-info`) and one
/// more pointer: state count +0x44, states +0x48, initial state +0x4c
/// (UC2 +0x30/+0x34/+0x38). A UC3 state is 0x3c bytes; UC2's is 0x48 with
/// transitions at +0x30, callbacks at +0x34/+0x38, mirror at +0x3c, the row
/// at +0x40 and the selector at +0x44, which UC3 keeps at +0x24…+0x38.
/// UC3 transitions are 0x30 bytes `{request, flags, blend, 1, target, 0, 0,
/// fade, motion fade, entry, 0, 0}`; UC2's are 0x24 bytes without the
/// fourth word and the two trailing ones. UC3 tree references (state +0x10,
/// blend and select children) address a node's type word; UC2 references
/// address the value after it, so each becomes +4.
pub(crate) fn uc3_anim_actor(dc: &mut Dc, module: u32) -> Result<()> {
    let m = dc.module(module).context("animation module")?.clone();
    // UC3 values carry no type word; the root entry `{name, type, value}`
    // at module +0x18 holds it.
    let Some(index) = (0..m.entries.len() as u32).position(|i| dc.mem.u32(m.base + 0x1c + 12 * i).ok() == Some(sid("anim-actor"))) else { return Ok(()) };
    let actor3 = m.entries[index].1;
    let (count, states3, initial) = (dc.mem.u32(actor3 + 0x44)?, dc.mem.u32(actor3 + 0x48)?, dc.mem.u32(actor3 + 0x4c)?);
    ensure!(count <= 4096, "UC3 anim state count");
    let base = dc.mem.alloc(4 + 0x48)?;
    let actor2 = base + 4;
    dc.mem.write_u32(base, sid("anim-actor"))?;
    for k in 0..10 {
        let w = dc.mem.u32(actor3 + 4 * k)?;
        dc.mem.write_u32(actor2 + 4 * k, w)?;
    }
    let (p0, p1) = (dc.mem.u32(actor3 + 0x38)?, dc.mem.u32(actor3 + 0x3c)?);
    let states2 = dc.mem.alloc(0x48 * count as usize)?;
    for (at, w) in [(0x28, p0), (0x2c, p1), (0x30, count), (0x34, states2), (0x38, initial)] {
        dc.mem.write_u32(actor2 + at, w)?;
    }
    for i in 0..count {
        let (s3, s2) = (states3 + 0x3c * i, states2 + 0x48 * i);
        let tree = uc3_node(dc, dc.mem.u32(s3 + 0x10)?)?;
        let group3 = dc.mem.u32(s3 + 0x24)?;
        let group2 = if group3 == 0 { 0 } else {
            let (n, list) = (dc.mem.u32(group3)?, dc.mem.u32(group3 + 4)?);
            ensure!(n <= 256, "UC3 anim transition count");
            let g = dc.mem.alloc(8 + 0x24 * n as usize)?;
            dc.mem.write_u32(g, n)?;
            dc.mem.write_u32(g + 4, g + 8)?;
            for k in 0..n {
                let (t3, t2) = (list + 0x30 * k, g + 8 + 0x24 * k);
                for (to, from) in [(0, 0), (4, 4), (8, 8), (0xc, 0x10), (0x18, 0x1c), (0x1c, 0x20), (0x20, 0x24)] {
                    let w = dc.mem.u32(t3 + from)?;
                    dc.mem.write_u32(t2 + to, w)?;
                }
                // BCAS25009 +86B00/+86B30: one pointer in the UC3
                // predicate array, not the UC2 {bounds, type, next} list.
                // Convert only the verified WallShimmy exit-run auto row.
                if module == sid("anim-player")
                    && matches!(dc.mem.u32(s3 + 4)?, 0xb6b1_18a4 | 0x07da_0dc9)
                    && dc.mem.u32(t3)? == sid("auto") && dc.mem.u32(t3 + 4)? == 0x80
                    && dc.mem.u32(t3 + 0x10)? == sid("run") && dc.mem.u32(t3 + 0xc)? == 1
                {
                    let at = dc.mem.u32(t3 + 8)?;
                    let bounds = if at != 0 { dc.mem.u32(at)? } else { 0 };
                    if bounds != 0 && dc.mem.u32(bounds)? == 2
                        && (0. ..=1.).contains(&dc.mem.f32(bounds + 4)?)
                    {
                        let converted = dc.mem.alloc(12)?;
                        dc.mem.write_u32(converted, bounds)?;
                        dc.mem.write_u32(converted + 4, 1)?;
                        dc.mem.write_u32(converted + 8, 0)?;
                        dc.mem.write_u32(t2 + 8, converted)?;
                    }
                }
            }
            g
        };
        let word = |dc: &Dc, at: u32| dc.mem.u32(s3 + at);
        let fields = [
            (0, word(dc, 0)?), (4, word(dc, 4)?), (8, word(dc, 8)?), (0xc, word(dc, 0xc)?), (0x10, tree), (0x14, word(dc, 0x14)?),
            (0x20, 1f32.to_bits()), (0x30, group2), (0x34, word(dc, 0x28)?), (0x38, word(dc, 0x2c)?), (0x3c, word(dc, 0x30)?),
            (0x40, word(dc, 0x34)?), (0x44, word(dc, 0x38)?),
        ];
        for (at, w) in fields {
            dc.mem.write_u32(s2 + at, w)?;
        }
    }
    let module = dc.modules.iter_mut().find(|x| x.name == module).context("animation module")?;
    let name = module.entries[index].0;
    module.entries[index].1 = actor2;
    dc.symbols.insert(name, actor2);
    Ok(())
}

/// The UC2 reference of the UC3 node at `p` (its type word), rewriting
/// its children in place; a reference that already addresses a value is
/// kept.
fn uc3_node(dc: &mut Dc, p: u32) -> Result<u32> {
    if p == 0 || !dc.mem.u32(p).is_ok_and(|t| ANIM_NODE_TYPES.contains(&t)) {
        return Ok(p);
    }
    let value = p + 4;
    match dc.mem.u32(p)? {
        TYPE_BLEND => {
            for at in [value, value + 4] {
                let child = uc3_node(dc, dc.mem.u32(at)?)?;
                dc.mem.write_u32(at, child)?;
            }
        }
        TYPE_SELECT => {
            let default = uc3_node(dc, dc.mem.u32(value)?)?;
            dc.mem.write_u32(value, default)?;
            let array = dc.mem.u32(value + 4)?;
            if array != 0 {
                for i in 0..64 {
                    let Ok(child) = dc.mem.u32(array + 4 * i) else { break };
                    if !dc.mem.u32(child).is_ok_and(|t| ANIM_NODE_TYPES.contains(&t)) {
                        break;
                    }
                    let child = uc3_node(dc, child)?;
                    dc.mem.write_u32(array + 4 * i, child)?;
                }
            }
        }
        // UC3 leaves are `{clip, phase lambda, clip lambda}`; UC2 keeps
        // the lambdas at +0xc and +0x14. The phase lambdas take
        // (node, info, instance) and return a constant 0/1 or a clamped
        // info field; the clip lambdas index clip name tables by an info
        // field. Copy the leaf into a UC2-sized node.
        TYPE_ANIMATION => {
            let leaf = dc.mem.alloc(4 + 0x18)?;
            dc.mem.write_u32(leaf, TYPE_ANIMATION)?;
            for (to, from) in [(4, 0), (0x10, 4), (0x18, 8)] {
                let w = dc.mem.u32(value + from)?;
                dc.mem.write_u32(leaf + to, w)?;
            }
            return Ok(leaf + 4);
        }
        _ => {}
    }
    Ok(value)
}
