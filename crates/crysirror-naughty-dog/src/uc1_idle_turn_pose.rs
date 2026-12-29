// SPDX-License-Identifier: MPL-2.0
//! CPU joint composition for the UC1 OldPlayer idle-turn transition.
//! The old neutral→entry result and the original two-input turn result
//! are separate pose buffers. The outer transition blends those buffers,
//! not five globally weighted leaves. Root/align motion is a separate
//! controller result and must not be applied by this module.
use std::collections::{BTreeMap, HashSet};

use anyhow::{ensure, Result};
use crysirror_scene::components::{NodePose, MAX_NODE_POSES};
use glam::{Quat, Vec3};

use crate::{anim::Clip, skeleton::Skeleton};

#[derive(Clone, Copy)]
pub(crate) struct Leaf<'a> {
    pub clip: &'a Clip,
    pub seconds: f32,
    pub looping: bool,
}

#[derive(Clone, Copy)]
pub(crate) struct IdleTurnPose<'a> {
    pub neutral: Leaf<'a>,
    pub neutral_delta: Leaf<'a>,
    pub entry: Leaf<'a>,
    pub turn: [Leaf<'a>; 2],
    pub old_entry_fraction: f32,
    pub inner_turn_fraction: f32,
    pub outer_turn_fraction: f32,
}

#[derive(Clone, Copy)]
struct Local {
    translation: Vec3,
    rotation: Quat,
    scale: Vec3,
}

impl Local {
    const IDENTITY: Self = Self { translation: Vec3::ZERO, rotation: Quat::IDENTITY, scale: Vec3::ONE };

    fn with_delta(mut self, delta: Self) -> Self {
        self.translation += self.rotation * (self.scale * delta.translation);
        self.rotation = (self.rotation * delta.rotation).normalize();
        self.scale *= delta.scale;
        self
    }

    fn fade(self, next: Self, fraction: f32) -> Self {
        Self {
            translation: self.translation.lerp(next.translation, fraction),
            rotation: self.rotation.slerp(next.rotation, fraction).normalize(),
            scale: self.scale.lerp(next.scale, fraction),
        }
    }

    fn node(self) -> NodePose {
        NodePose {
            translation: Some(self.translation.to_array()),
            rotation: Some(self.rotation.to_array()),
            scale: Some(self.scale.to_array()),
        }
    }
}

// One original child owning the joint is enough. In particular, the
// default transform does not participate as though either child keyed it.
fn fold(a: Option<Local>, b: Option<Local>, fraction: f32) -> Option<Local> {
    match (a, b) {
        (Some(a), Some(b)) => Some(a.fade(b, fraction)),
        _ => a.or(b),
    }
}

impl IdleTurnPose<'_> {
    pub(crate) fn compose(self, rig: &Skeleton) -> Result<BTreeMap<String, NodePose>> {
        ensure!([self.old_entry_fraction, self.inner_turn_fraction, self.outer_turn_fraction]
            .into_iter().all(|t| (0. ..=1.).contains(&t)), "UC1 idle turn invalid pose fractions");
        // A completed entry fade has retired the old neutral's node
        // buffer. Do not treat it as a sparse partner at weight zero.
        let neutral = (self.old_entry_fraction<1.).then(||->Result<_>{
            Ok((SampledLeaf::bind(self.neutral, rig, false)?,
                SampledLeaf::bind(self.neutral_delta, rig, true)?))
        }).transpose()?;
        let entry = SampledLeaf::bind(self.entry, rig, false)?;
        let turn_a = SampledLeaf::bind(self.turn[0], rig, false)?;
        let turn_b = SampledLeaf::bind(self.turn[1], rig, false)?;

        compose_joints(rig, |j, rest| {
            let old = if let Some((neutral,delta))=&neutral {
                fold(local_delta(neutral,delta,j,rest)?,entry.joint(j, rest)?,self.old_entry_fraction)
            }else{entry.joint(j,rest)?};
            let turn = fold(turn_a.joint(j, rest)?, turn_b.joint(j, rest)?, self.inner_turn_fraction);
            Ok(fold(old, turn, self.outer_turn_fraction))
        })
    }
}

/// The original directional source has already retired neutral when
/// its first leaf reaches .9. This is the sole absolute-to-absolute
/// steady Run shape, before any authored tense/lean/slope child gains
/// weight. It does not renormalize or hide those separate leaves.
#[derive(Clone,Copy)]
#[allow(dead_code)]
pub(crate) struct HeldRunEntryPose<'a> {
    pub(crate) previous:Leaf<'a>,
    pub(crate) steady:Leaf<'a>,
    pub(crate) fraction:f32,
    tense:Option<(Leaf<'a>,f32)>,
    lean:Option<(Leaf<'a>,f32)>,
}

/// Ordered native Run joint-tree evaluator for an already-admitted
/// ordinary owner. Up and stairs replace an absolute branch; the
/// down-spine and lean children post-compose local joint deltas. No
/// root alignment, direction, pose clock or physics is invented.
#[allow(dead_code)]
pub(crate) fn compose_owned_run_grade_pose(previous:Leaf<'_>,
    direction:crate::uc1_player_graph::IdleRunDirection,
    topology:&crate::uc1_player_graph::RunTopology,
    frame:crate::uc1_player_graph::GroundSteadyFrame<'_>,clips:&[Clip],rig:&Skeleton,
    actor_base:crate::uc1_player_graph::GroundGraphOwner,mirror_word:u32)
    ->Result<BTreeMap<String,NodePose>>
{
    compose_owned_run_grade_fold(previous,direction,topology,frame,clips,rig,actor_base,mirror_word,None)
}

/// Ordinary settled Run fades into the separate authentic braking
/// leaf. Only the original unmirrored receipt and complete older fold
/// are admitted; the outgoing Run leaf clocks remain independent.
pub(crate) fn compose_owned_run_grade_brake_pose(previous:Leaf<'_>,
    direction:crate::uc1_player_graph::IdleRunDirection,topology:&crate::uc1_player_graph::RunTopology,
    frame:crate::uc1_player_graph::GroundSteadyFrame<'_>,clips:&[Clip],rig:&Skeleton,
    actor_base:crate::uc1_player_graph::GroundGraphOwner,brake:Leaf<'_>,weight:f32,
)->Result<BTreeMap<String,NodePose>> {
    ensure!(frame.fade[0]==1. && frame.fade[1]==1. && brake.clip.name=="move^idle2"
        && !brake.looping && (0. ..=1.).contains(&weight),
        "UC1 original steady brake requires a fully owned outgoing Run");
    compose_owned_run_grade_fold(previous,direction,topology,frame,clips,rig,actor_base,0,Some((brake,weight)))
}

#[allow(clippy::too_many_arguments)]
fn compose_owned_run_grade_fold(previous:Leaf<'_>,
    direction:crate::uc1_player_graph::IdleRunDirection,
    topology:&crate::uc1_player_graph::RunTopology,
    frame:crate::uc1_player_graph::GroundSteadyFrame<'_>,clips:&[Clip],rig:&Skeleton,
    actor_base:crate::uc1_player_graph::GroundGraphOwner,mirror_word:u32,brake:Option<(Leaf<'_>,f32)>,
)->Result<BTreeMap<String,NodePose>> {
    use crate::uc1_player_graph::IdleRunDirection;
    let fade=frame.fade[0];
    ensure!(direction==IdleRunDirection::FrontRight && previous.clip.name=="idle^move-b"
        && !previous.looping && (0. ..=1.).contains(&fade),"UC1 unsupported directional run owner");
    let controls=topology.ordinary_pose_controls(&frame,actor_base,mirror_word)
        .ok_or_else(||anyhow::anyhow!("unsupported stock grade pose controls"))?;
    // A full absolute replacement makes earlier untouched arrays
    // irrelevant. Mode 2 never retires the preserved base, even for
    // full weight. The old outer input is independent.
    let first=controls.iter().rposition(|&(factor,delta)|!delta && factor==1.).map_or(0,|i|i+1);
    let mut leaves:[Option<SampledLeaf<'_>>;8]=std::array::from_fn(|_|None);
    for (i,sample) in frame.leaves.iter().enumerate().skip(first) {
        let (factor,delta)=if i==0 {(1.,false)}else{controls[i-1]};
        if factor==0. {continue;}
        let mut found=clips.iter().filter(|clip|clip.name==sample.clip);
        let clip=found.next().ok_or_else(||anyhow::anyhow!("UC1 missing original grade clip {}",sample.clip))?;
        ensure!(found.next().is_none() && clip.looping && clip.additive==delta
            && clip.hierarchy==previous.clip.hierarchy,"UC1 incompatible original grade clip {}",clip.name);
        leaves[i]=Some(SampledLeaf::bind(Leaf{clip,looping:true,seconds:sample.sample.source_seconds},rig,delta)?);
    }
    let old=(fade<1.).then(||SampledLeaf::bind(previous,rig,false)).transpose()?;
    let brake=brake.map(|(leaf,weight)|SampledLeaf::bind(leaf,rig,false).map(|clip|(clip,weight))).transpose()?;
    compose_joints(rig,|j,rest|{
        if fade==0. {return old.as_ref().unwrap().joint(j,rest);}
        let mut next=None::<Local>;
        for (i,leaf) in leaves.iter().enumerate().skip(first) {
            let Some(leaf)=leaf else{continue;};
            let (weight,delta)=if i==0 {(1.,false)}else{controls[i-1]};
            if delta {
                if let Some(base)=next {
                    let delta=leaf.joint(j,Local::IDENTITY)?;
                    next=Some(delta.map_or(base,|delta|base.with_delta(Local::IDENTITY.fade(delta,weight))));
                }
            } else if weight==1. {
                next=leaf.joint(j,rest)?;
            } else {
                next=fold(next,leaf.joint(j,rest)?,weight);
            }
        }
        if let Some(old)=&old {next=fold(old.joint(j,rest)?,next,fade);}
        if let Some((brake,weight))=&brake {
            next=fold(next,brake.joint(j,rest)?,*weight);
        }
        Ok(next)
    })
}

#[allow(dead_code)]
impl<'a> HeldRunEntryPose<'a> {
    pub(crate) fn bind(previous:Leaf<'a>,source:crate::uc1_player_graph::IdleRunDirection,
        samples:[crate::uc1_player_graph::GroundSteadyLeaf<'_>;8],
        clips:&'a [Clip],fade:f32,actual_mirror:u32)->Result<Self>
    {
        // This admits the exact straight FR subset only. Neither a
        // sideways entry nor a mirrored generated clip is substituted.
        use crate::uc1_player_graph::IdleRunDirection;
        ensure!(source==IdleRunDirection::FrontRight && actual_mirror==0
            && previous.clip.name=="idle^move-b" && !previous.looping
            && samples[0].clip=="move" && samples[0].weight==1.
            && samples[1..].iter().all(|leaf|leaf.weight==0.)
            && (0. ..=1.).contains(&fade),"UC1 unsupported held-run pose tree");
        let mut motion=clips.iter().filter(|clip|clip.name==samples[0].clip);
        let steady=motion.next().ok_or_else(||anyhow::anyhow!("UC1 original move clip is not resident"))?;
        ensure!(motion.next().is_none() && steady.looping && !steady.additive
            && steady.hierarchy==previous.clip.hierarchy,
            "UC1 held-run clip is not a unique compatible absolute loop");
        Ok(Self{previous,steady:Leaf{clip:steady,seconds:samples[0].sample.source_seconds,looping:true},
            fraction:fade,tense:None,lean:None})
    }

    /// Accepted authored mode-1 base/tense then mode-2 one lean
    /// offset, before the outer directional→steady absolute fade.
    /// Takes checked graph control ports, not flattened leaf weights.
    pub(crate) fn bind_flat_controls(previous:Leaf<'a>,
        source:crate::uc1_player_graph::IdleRunDirection,
        topology:&crate::uc1_player_graph::RunTopology,packet:crate::uc1_player_graph::GroundSteadyPacket,
        samples:[crate::uc1_player_graph::GroundSteadyLeaf<'_>;8],
        clips:&'a [Clip],fade:f32,actual_mirror:u32)->Result<Self>
    {
        use crate::uc1_player_graph::IdleRunDirection;
        ensure!(source==IdleRunDirection::FrontRight && actual_mirror==0
            && previous.clip.name=="idle^move-b" && !previous.looping
            && (0. ..=1.).contains(&fade),"UC1 unsupported directional run owner");
        let controls=topology.flat_pose_controls(packet,&samples)
            .ok_or_else(||anyhow::anyhow!("UC1 unsupported authored flat run controls"))?;
        Self::bind_resolved_flat_controls(previous,samples,clips,fade,controls)
    }

    pub(crate) fn bind_flat_controls_with_unmasked_right(previous:Leaf<'a>,
        source:crate::uc1_player_graph::IdleRunDirection,topology:&crate::uc1_player_graph::RunTopology,
        frame:crate::uc1_player_graph::GroundSteadyFrame<'_>, clips:&'a [Clip],
        mirror_base:crate::uc1_player_graph::GroundGraphOwner,live_mirror_word:u32)->Result<Self>
    {
        use crate::uc1_player_graph::IdleRunDirection;
        let fade=frame.fade[0];
        ensure!(source==IdleRunDirection::FrontRight && previous.clip.name=="idle^move-b"
            && !previous.looping && (0. ..=1.).contains(&fade),"UC1 unsupported directional run owner");
        let controls=topology.flat_pose_controls_with_unmasked_right(&frame,mirror_base,live_mirror_word)
            .ok_or_else(||anyhow::anyhow!("UC1 unresolved original right-lean mirror receiver"))?;
        Self::bind_resolved_flat_controls(previous,frame.leaves,clips,fade,controls)
    }

    fn bind_resolved_flat_controls(previous:Leaf<'a>,
        samples:[crate::uc1_player_graph::GroundSteadyLeaf<'_>;8],
        clips:&'a [Clip],fade:f32,(tense,lean):(f32,Option<(usize,f32)>))->Result<Self>
    {
        let read=|i:usize,name:&str,additive:bool|->Result<Leaf<'a>> {
            let data=samples[i];
            ensure!(data.clip==name,"UC1 authored flat run leaf alias");
            let mut found=clips.iter().filter(|clip|clip.name==name);
            let clip=found.next().ok_or_else(||anyhow::anyhow!("UC1 missing flat run clip {name}"))?;
            ensure!(found.next().is_none() && clip.looping && clip.additive==additive
                && clip.hierarchy==previous.clip.hierarchy,"UC1 incompatible flat run clip {name}");
            Ok(Leaf{clip,seconds:data.sample.source_seconds,looping:true})
        };
        let steady=read(0,"move",false)?;
        let tense=(tense>0.).then(||read(1,"run-tense",false).map(|leaf|(leaf,tense))).transpose()?;
        let lean=lean.map(|(i,w)|{
            let name=match i {2=>"move-lean-l",3=>"move-lean-r",_=>anyhow::bail!("invalid UC1 lean leaf port")};
            read(i,name,true).map(|leaf|(leaf,w))
        }).transpose()?;
        Ok(Self{previous,steady,fraction:fade,tense,lean})
    }

    pub(crate) fn compose(self,rig:&Skeleton)->Result<BTreeMap<String,NodePose>> {
        ensure!((0. ..=1.).contains(&self.fraction) && self.previous.clip.name=="idle^move-b"
            && self.steady.clip.name=="move" && self.steady.looping,
            "UC1 unqualified steady run pose");
        let incoming=(self.tense.is_none_or(|(_,w)|w<1.))
            .then(||SampledLeaf::bind(self.steady,rig,false)).transpose()?;
        let tense=self.tense.map(|(leaf,w)|SampledLeaf::bind(leaf,rig,false)
            .map(|sample|(sample,w))).transpose()?;
        let lean=self.lean.map(|(leaf,w)|SampledLeaf::bind(leaf,rig,true)
            .map(|sample|(sample,w))).transpose()?;
        let previous=(self.fraction<1.).then(||SampledLeaf::bind(self.previous,rig,false)).transpose()?;
        compose_joints(rig,|j,rest| {
            let base=incoming.as_ref().map(|leaf|leaf.joint(j,rest)).transpose()?.flatten();
            let next=if let Some((tense,w))=&tense {fold(base,tense.joint(j,rest)?,*w)}else{base};
            let next=if let (Some(base),Some((lean,w)))=(next,&lean) {
                // CmdBlendJoints 0x6f08/09: interpolate local delta
                // against identity, then postcompose in the base joint
                // frame; unkeyed base joints must remain absent.
                Some(lean.joint(j,Local::IDENTITY)?.map_or(base,
                    |delta|base.with_delta(Local::IDENTITY.fade(delta,*w))))
            }else{next};
            if let Some(previous)=&previous {
                let old=previous.joint(j,rest)?;
                // The outgoing original graph exclusively owns a
                // zero-weight birth frame; the previous pose retires
                // at one. Sparse passthrough applies only in between.
                Ok(if self.fraction==0.{old}else{fold(old,next,self.fraction)})
            }else{Ok(next)}
        })
    }
}

/// A separately clocked, original settle pair becomes the parent
/// over the retained turn pair. Both subtree compositions occur
/// before their stock outer fade. This is joint pose transport only.
#[derive(Clone, Copy)]
#[allow(dead_code)]
pub(crate) struct TurnSettlePose<'a> {
    pub(crate) turn: [Leaf<'a>; 2],
    pub(crate) settle: [Leaf<'a>; 2],
    pub(crate) inner_fraction: f32,
    pub(crate) settle_fraction: f32,
}

#[allow(dead_code)]
impl TurnSettlePose<'_> {
    pub(crate) fn compose(self, rig: &Skeleton) -> Result<BTreeMap<String, NodePose>> {
        ensure!([self.inner_fraction, self.settle_fraction].into_iter()
            .all(|t| (0. ..=1.).contains(&t)), "UC1 turn-settle invalid pose fractions");
        let [a, b] = self.turn;
        let [c, d] = self.settle;
        ensure!(a.clip.name != b.clip.name && ![a, b, c, d].iter().any(|leaf| leaf.looping)
            && c.clip.name.strip_suffix("-settle") == Some(a.clip.name.as_str())
            && d.clip.name.strip_suffix("-settle") == Some(b.clip.name.as_str()),
            "UC1 turn-settle leaves must inherit the two authored track roles");
        let a = SampledLeaf::bind(a, rig, false)?;
        let b = SampledLeaf::bind(b, rig, false)?;
        let c = SampledLeaf::bind(c, rig, false)?;
        let d = SampledLeaf::bind(d, rig, false)?;
        compose_joints(rig, |j, rest| {
            let outgoing = fold(a.joint(j,rest)?, b.joint(j,rest)?,self.inner_fraction);
            let incoming = fold(c.joint(j,rest)?, d.joint(j,rest)?,self.inner_fraction);
            Ok(fold(outgoing,incoming,self.settle_fraction))
        })
    }
}

/// Early aligned short release can inherit the still-fading original
/// idle pair as well as the directional leaf and short brake; the new
/// idle pair becomes the parent before either earlier fold completes.
/// Only this exact owner tree is accepted, not a general clip stack.
pub(crate) struct ShortReturnPose<'a> {
    pub(crate) previous_idle: [Leaf<'a>; 2],
    pub(crate) entry: Leaf<'a>,
    pub(crate) short_brake: Leaf<'a>,
    pub(crate) next_idle: [Leaf<'a>; 2],
    pub(crate) fractions: [f32; 3],
}

impl ShortReturnPose<'_> {
    pub(crate) fn compose(self, rig:&Skeleton) -> Result<BTreeMap<String, NodePose>> {
        let [entry_w, brake_w, idle_w] = self.fractions;
        ensure!(self.fractions.into_iter().all(|t| (0. ..=1.).contains(&t)),
            "UC1 short return invalid pose fractions");
        let [old,old_delta]=self.previous_idle;
        let [new,new_delta]=self.next_idle;
        // Both are the same stock *idle* graph, not arbitrary outgoing
        // offsets or a retargeted pose borrowed from another actor bank.
        ensure!(std::ptr::eq(old.clip,new.clip) && std::ptr::eq(old_delta.clip,new_delta.clip),
            "UC1 short return neutral ownership changed");
        let old = SampledLeaf::bind(old, rig, false)?;
        let old_delta = SampledLeaf::bind(old_delta, rig, true)?;
        let entry = SampledLeaf::bind(self.entry, rig, false)?;
        let brake = SampledLeaf::bind(self.short_brake, rig, false)?;
        let new = SampledLeaf::bind(new, rig, false)?;
        let new_delta = SampledLeaf::bind(new_delta, rig, true)?;
        compose_joints(rig, |j,rest| {
            let old = fold(local_delta(&old,&old_delta,j,rest)?, entry.joint(j,rest)?, entry_w);
            let short = fold(old, brake.joint(j,rest)?, brake_w);
            Ok(fold(short, local_delta(&new,&new_delta,j,rest)?, idle_w))
        })
    }
}

fn local_delta(base:&SampledLeaf<'_>, delta:&SampledLeaf<'_>, j:usize, rest:Local) -> Result<Option<Local>> {
    base.joint(j, rest)?.map(|base| {
        delta.joint(j, Local::IDENTITY).map(|delta| delta.map_or(base, |d| base.with_delta(d)))
    }).transpose()
}

fn compose_joints(rig:&Skeleton, mut select: impl FnMut(usize,Local)->Result<Option<Local>>)
    -> Result<BTreeMap<String,NodePose>>
{
    ensure!(rig.names.len() == rig.rest.len() && rig.animated <= rig.names.len()
        && rig.names.len() <= MAX_NODE_POSES, "UC1 invalid composed rig bounds");
    let mut names = HashSet::new();
    let mut result = BTreeMap::new();
    // Count duplicate names across all joints, including unkeyed ones,
    // exactly as the existing scene library's add_rig does.
    for (j, name) in rig.names.iter().enumerate() {
        let first = names.insert(name);
        let (translation, rotation, scale) = rig.rest[j];
        let rest = Local { translation, rotation, scale };
        if let Some(pose) = select(j,rest)? {
            let name = if first { name.clone() } else { format!("{name}#joint{j}") };
            let node = pose.node();
            node.validate()?;
            ensure!(result.insert(name, node).is_none(), "UC1 duplicate composed scene binding");
        }
    }
    Ok(result)
}

struct SampledLeaf<'a> {
    clip: &'a Clip,
    left: usize,
    right: usize,
    fraction: f32,
}

impl<'a> SampledLeaf<'a> {
    fn bind(leaf: Leaf<'a>, rig: &Skeleton, additive: bool) -> Result<Self> {
        let clip = leaf.clip;
        ensure!(clip.hierarchy == rig.hash && clip.additive == additive
            && clip.joints.len() <= rig.animated && clip.frames > 0
            && clip.unsupported.is_empty() && clip.fps.is_finite() && clip.fps >= 1.
            && leaf.seconds.is_finite() && leaf.seconds >= 0. && (!leaf.looping || clip.looping),
            "UC1 idle turn incompatible leaf '{}'", clip.name);
        let duration = (clip.frames - 1) as f32 / clip.fps;
        // Routed times follow the same clip contract as the live scene
        // animation library: uniform source-frame times, clamp or wrap.
        let seconds = if leaf.looping && duration > 0. {
            leaf.seconds.rem_euclid(duration)
        } else {
            leaf.seconds.min(duration)
        };
        let frame = (seconds * clip.fps).min((clip.frames - 1) as f32);
        let left = frame as usize;
        Ok(Self { clip, left, right: (left + 1).min(clip.frames - 1), fraction: frame - left as f32 })
    }

    fn joint(&self, j: usize, fill: Local) -> Result<Option<Local>> {
        let Some(track) = self.clip.joints.get(j) else { return Ok(None) };
        if track.translation.is_none() && track.rotation.is_none() && track.scale.is_none() {
            return Ok(None);
        }
        let vec = |keys: Option<&[Vec3]>, default| -> Result<Vec3> {
            let Some(keys) = keys else { return Ok(default) };
            ensure!(keys.len() == self.clip.frames, "UC1 idle turn invalid vector key count");
            Ok(keys[self.left].lerp(keys[self.right], self.fraction))
        };
        let rotation = if let Some(keys) = track.rotation.as_ref() {
            ensure!(keys.len() == self.clip.frames, "UC1 idle turn invalid rotation key count");
            keys[self.left].slerp(keys[self.right], self.fraction).normalize()
        } else {
            fill.rotation
        };
        Ok(Some(Local {
            translation: vec(track.translation.as_deref(), fill.translation)?,
            rotation,
            scale: vec(track.scale.as_deref(), fill.scale)?,
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::anim::JointTrack;

    #[test]
    fn uc1_local_weighted_lean_matches_original_both_destination_packet() {
        // Installed BCUS98103 SPU command 32 with parameters
        // 0x6f08 and 0x6f09 returns this same independently executed
        // weight-.37 result; the unkeyed base slot is not replaced.
        let base=Local{translation:Vec3::new(10.,4.,-3.),
            rotation:Quat::from_rotation_z(1.5),scale:Vec3::new(3.,2.,1.)};
        let offset=Local{translation:Vec3::new(-2.,5.,8.),
            rotation:Quat::from_rotation_x(2.4),scale:Vec3::new(1.,5.,2.)};
        let result=base.with_delta(Local::IDENTITY.fade(offset,0.37));
        assert!(result.translation.abs_diff_eq(Vec3::new(6.152_232,2.047_288_7,-0.039_999_96),2e-5));
        assert!(result.scale.abs_diff_eq(Vec3::new(3.,4.96,1.37),2e-5));
        assert!(result.rotation.abs_diff_eq(Quat::from_xyzw(
            0.314_301_88,0.292_802_5,0.615_549_3,0.660_746_7),2e-5));
    }

    fn clip(name: &str, additive: bool, joints: Vec<JointTrack>) -> Clip {
        Clip {
            name: name.into(),
            hierarchy: 7,
            looping: false,
            additive,
            frames: 2,
            fps: 1.,
            joints,
            root_speed: 0.,
            align: Vec::new(),
            ap_reference: Vec::new(),
            ankles: Default::default(),
            phase_per_frame: 1.,
            phase_frames: 2,
            unsupported: Vec::new(),
            scalars: Vec::new(),
        }
    }

    #[test]
    fn uc1_short_return_retains_three_fades_and_separate_neutral_clocks() -> Result<()> {
        let rig = Skeleton {
            animation_bank: 0, hash: 7, names: vec!["root".into()], parents:vec![None],
            animated: 1, inverse_bind: Vec::new(), rest: vec![(Vec3::ZERO,Quat::IDENTITY,Vec3::ONE)], rig: None,
        };
        let track = |a,b| vec![JointTrack { translation:Some(vec![Vec3::X*a,Vec3::X*b]), ..Default::default() }];
        let idle = clip("same stock idle",false,track(0.,2.));
        let delta = clip("same stock delta",true,track(1.,1.));
        let entry = clip("entry",false,track(5.,5.));
        let short = clip("short brake",false,track(9.,9.));
        let extra = idle.clone();
        let sample = |clip,seconds| Leaf{clip,seconds,looping:false};
        let candidate = |new_clip| ShortReturnPose {
            previous_idle:[sample(&idle,0.),sample(&delta,0.)],entry:sample(&entry,0.),
            short_brake:sample(&short,0.),next_idle:[sample(new_clip,1.),sample(&delta,0.)],
            fractions:[0.25,0.5,0.25],
        };
        let output=candidate(&idle).compose(&rig)?;
        // Distinct real tree levels: lerp(1,5,.25)=2; lerp(2,9,.5)=5.5;
        // lerp(5.5,3,.25)=4.875. The two idle instances have different
        // bases because their source clocks differ, despite one bank.
        assert_eq!(output["root"].translation,Some([4.875,0.,0.]));
        assert!(candidate(&extra).compose(&rig).is_err());
        Ok(())
    }

    #[test]
    fn uc1_turn_settle_applies_two_child_folds_before_the_outer_transition() -> Result<()> {
        let rig = Skeleton {
            animation_bank: 0, hash: 7,
            names: ["hips", "hand", "foot"].map(str::to_owned).to_vec(),
            parents: vec![None,Some(0),Some(0)], animated: 3, inverse_bind: Vec::new(),
            rest: vec![(Vec3::splat(99.),Quat::IDENTITY,Vec3::ONE);3], rig: None,
        };
        let track=|a,b|JointTrack{translation:Some(vec![Vec3::X*a,Vec3::X*b]),..Default::default()};
        let a=clip("a", false, vec![track(1.,5.),track(4.,4.)]);
        let b=clip("b", false, vec![track(6.,8.)]);
        let ac=clip("a-settle", false, vec![track(10.,14.),JointTrack::default(),track(32.,32.)]);
        let bc=clip("b-settle", false, vec![track(20.,28.)]);
        let edge=|clip,seconds|Leaf{clip,seconds,looping:false};
        let pose=TurnSettlePose{turn:[edge(&a,0.25),edge(&b,0.5)],
            settle:[edge(&ac,0.5),edge(&bc,0.75)],inner_fraction:0.25,settle_fraction:0.5};
        let out=pose.compose(&rig)?;
        // Old pair lerps 2 to 7; new pair lerps 12 to 26;
        // the two evaluated buffers are 3.25, 15.5 respectively.
        assert_eq!(out["hips"].translation,Some([9.375,0.,0.]));
        assert_eq!(out["hand"].translation,Some([4.,0.,0.]));
        assert_eq!(out["foot"].translation,Some([32.,0.,0.]));
        let invalid=TurnSettlePose{settle:[edge(&bc,0.75),edge(&ac,0.5)],..pose};
        assert!(invalid.compose(&rig).is_err());
        Ok(())
    }

    #[test]
    fn uc1_idle_turn_sparse_children_keep_source_positions_and_delta_local() -> Result<()> {
        let rig = Skeleton {
            animation_bank: 0,
            hash: 7,
            names: ["body", "limb", "limb", "none"].map(str::to_owned).to_vec(),
            parents: vec![None,Some(0),Some(0),Some(0)],
            animated: 4,
            inverse_bind: Vec::new(),
            rest: vec![(Vec3::splat(99.), Quat::IDENTITY, Vec3::ONE);4], rig: None,
        };
        let trans = |p| JointTrack {translation:Some(vec![p,p]),..Default::default()};
        let neutral = clip("neutral", false, vec![
            JointTrack {translation: Some(vec![Vec3::ZERO;2]),
                rotation:Some(vec![Quat::from_rotation_z(std::f32::consts::FRAC_PI_2);2]),
                scale:Some(vec![Vec3::splat(2.);2])},
            trans(Vec3::X*2.),
        ]);
        let delta = clip("local", true, vec![trans(Vec3::X), JointTrack::default(), trans(Vec3::X*90.)]);
        let entry = clip("entry", false, vec![trans(Vec3::Y*6.)]);
        let a = clip("turn-a", false, vec![trans(Vec3::Y*10.),JointTrack::default(),trans(Vec3::Z*3.)]);
        let b = clip("turn-b", false, vec![trans(Vec3::Y*14.)]);
        let leaf = |clip| Leaf {clip,seconds:0.5,looping:false};
        let output = IdleTurnPose {
            neutral:leaf(&neutral),neutral_delta:leaf(&delta),entry:leaf(&entry),turn:[leaf(&a),leaf(&b)],
            old_entry_fraction:0.25,inner_turn_fraction:0.75,outer_turn_fraction:0.5,
        }.compose(&rig)?;
        // Old result blends the rotated+scaled local delta at y=2 with
        // y=6, then the new result blends 10→14 before the outer mix.
        let t = |name:&str| Vec3::from_array(output[name].translation.unwrap());
        assert!(t("body").distance(Vec3::Y*8.)<1e-5);
        assert_eq!(t("limb"),Vec3::X*2.);
        assert_eq!(t("limb#joint2"),Vec3::Z*3.);
        assert!(!output.contains_key("none"));
        let after_old_retired = IdleTurnPose {
            neutral:leaf(&neutral),neutral_delta:leaf(&delta),entry:leaf(&entry),turn:[leaf(&a),leaf(&b)],
            old_entry_fraction:1.,inner_turn_fraction:0.75,outer_turn_fraction:0.5,
        }.compose(&rig)?;
        assert!(!after_old_retired.contains_key("limb"),
            "retired neutral cannot keep its otherwise unowned sparse track");
        assert!(after_old_retired.contains_key("limb#joint2"));
        Ok(())
    }
}
