// SPDX-License-Identifier: MPL-2.0
//! One-dimensional Mecanim motions sample adjacent child thresholds at a
//! shared normalized cycle. The compiled leaf duration scales its clip length.
use super::{Motion, Shared, prepare};
use crate::{
    animator::{Binding, Controller, crc32, items},
    managed::{Fields, Value as Field},
    native::{R, host, math::f32_arg, text},
};
use crysirror_dotnet::clr::{Runtime, Value};

use std::collections::HashMap;

type Pose = Vec<(Binding, usize, f32)>;
pub(super) type Values = HashMap<u32, f32>;

pub(super) struct Tree {
    parameter: u32,
    leaves: Vec<Leaf>,
}
struct Leaf {
    threshold: f32,
    slot: usize,
    duration_scale: f32,
    cycle_offset: f32,
}

fn section<'a>(f: &'a Fields, k: &str) -> Option<&'a Fields> {
    let s = f.fields(k)?;
    Some(s.fields("data").unwrap_or(s))
}

pub(super) fn decode(fields: &Fields, c: &mut Controller) -> R<(Values, Vec<Tree>)> {
    let graph = fields
        .fields("m_Controller")
        .ok_or_else(|| host("controller constant"))?;
    let tables = section(graph, "m_DefaultValues");
    let mut values = Values::new();
    if let Some(params) = section(graph, "m_Values") {
        for p in items(params, "m_ValueArray") {
            if p.int("m_Type") != Some(1) {
                continue;
            }
            let id = p.int("m_ID").ok_or_else(|| host("Animator parameter id"))? as u32;
            let i = p
                .int("m_Index")
                .ok_or_else(|| host("Animator parameter index"))? as usize;
            let table = tables.ok_or_else(|| host("Animator defaults missing"))?;
            let value = match table.get("m_FloatValues") {
                Some(Field::Floats(v)) => v.get(i).copied(),
                Some(Field::Array(v)) => v.get(i).and_then(|x| {
                    if let Field::Float(x) = x {
                        Some(*x as f32)
                    } else {
                        None
                    }
                }),
                _ => None,
            }
            .ok_or_else(|| host("Animator float default missing"))?;
            values.insert(id, value);
        }
    }
    let mut trees = Vec::new();
    let machines: Vec<_> = items(graph, "m_StateMachineArray").collect();
    for (layer_index, layer) in items(graph, "m_LayerArray").enumerate() {
        let machine = machines
            .get(layer.int("m_StateMachineIndex").unwrap_or(0) as usize)
            .ok_or_else(|| host("invalid Animator machine"))?;
        for (si, state) in items(machine, "m_StateConstantArray").enumerate() {
            let state_trees: Vec<_> = items(state, "m_BlendTreeConstantArray").collect();
            let overrides = state
                .array("m_BlendTreeConstantIndexArray")
                .unwrap_or_default();
            let sync = layer
                .int("m_StateMachineSynchronizedLayerIndex")
                .unwrap_or(0) as usize;
            let index = match overrides.get(sync) {
                Some(Field::Int(i)) => *i,
                _ if sync == 0 => 0,
                _ => -1,
            };
            let slot = if index >= 0 && !state_trees.is_empty() {
                let t = state_trees
                    .get(index as usize)
                    .ok_or_else(|| host("invalid synchronized Animator layer motion index"))?;
                let nodes: Vec<_> = items(t, "m_NodeArray").collect();
                if nodes.is_empty() {
                    None
                } else {
                    let mut seen = std::collections::HashSet::new();
                    compile_node(&nodes, 0, 0, c.clips.len(), &values, &mut trees, &mut seen)?
                }
            } else {
                None
            };
            c.layers[layer_index].states[si].clip = slot;
        }
    }
    Ok((values, trees))
}

fn compile_node(
    nodes: &[&Fields],
    idx: usize,
    depth: usize,
    clip_count: usize,
    values: &Values,
    trees: &mut Vec<Tree>,
    seen: &mut std::collections::HashSet<usize>,
) -> R<Option<usize>> {
    if depth > 32 || !seen.insert(idx) {
        return Err(host(
            "cyclic, shared or excessively deep Animator blend node",
        ));
    }
    let node = nodes
        .get(idx)
        .ok_or_else(|| host("invalid blend child index"))?;
    let children = node.array("m_ChildIndices").unwrap_or_default();
    if children.is_empty() {
        let slot = node.int("m_ClipID").unwrap_or(-1);
        if slot == -1 || slot == i64::from(u32::MAX) {
            return Ok(None);
        }
        if slot < 0 || slot as usize >= clip_count {
            return Err(host("invalid Animator clip index"));
        }
        return Ok(Some(slot as usize));
    }
    if node.int("m_BlendType") != Some(0) {
        return Err(host(format!(
            "unsupported Animator blend tree mode {:?}",
            node.int("m_BlendType")
        )));
    }
    let thresholds = section(node, "m_Blend1dData").unwrap_or(node);
    let thresholds = match thresholds.get("m_ChildThresholdArray") {
        Some(Field::Floats(v)) => v.clone(),
        Some(Field::Array(v)) => v
            .iter()
            .map(|v| match v {
                Field::Float(f) => Ok(*f as f32),
                _ => Err(host("invalid blend threshold")),
            })
            .collect::<R<Vec<_>>>()?,
        _ => return Err(host("missing 1D blend thresholds")),
    };
    if thresholds.len() != children.len()
        || thresholds.iter().any(|x| !x.is_finite())
        || thresholds.windows(2).any(|x| x[0] >= x[1])
    {
        return Err(host("invalid 1D blend threshold order"));
    }
    let parameter = node
        .int("m_BlendEventID")
        .ok_or_else(|| host("missing 1D blend parameter"))? as u32;
    if !values.contains_key(&parameter) {
        return Err(host("1D blend tree references unknown float parameter"));
    }
    let mut leaves = Vec::new();
    for (child, threshold) in children.iter().zip(thresholds) {
        let Field::Int(child) = child else {
            return Err(host("invalid blend child"));
        };
        let slot = compile_node(
            nodes,
            *child as usize,
            depth + 1,
            clip_count,
            values,
            trees,
            seen,
        )?
        .ok_or_else(|| host("missing 1D blend child motion"))?;
        let child = nodes[*child as usize];
        let duration_scale = if slot >= clip_count {
            1.
        } else {
            if child.bool("m_Mirror") == Some(true) {
                return Err(host("mirrored blend clip requires Humanoid retargeting"));
            }
            let v = child
                .float("m_Duration")
                .ok_or_else(|| host("missing blend child duration"))? as f32;
            if !(v > 0. && v.is_finite()) {
                return Err(host("invalid blend child duration"));
            }
            v
        };
        leaves.push(Leaf {
            threshold,
            slot,
            duration_scale,
            cycle_offset: child.float("m_CycleOffset").unwrap_or(0.) as f32,
        });
    }
    let virtual_slot = clip_count + trees.len();
    trees.push(Tree { parameter, leaves });
    Ok(Some(virtual_slot))
}

impl Tree {
    fn pair(&self, p: &Values) -> (&Leaf, &Leaf, f32) {
        let x = p[&self.parameter];
        let i = self.leaves.partition_point(|leaf| leaf.threshold < x);
        let a = &self.leaves[i.saturating_sub(1)];
        let b = &self.leaves[i.min(self.leaves.len() - 1)];
        let weight = if a.threshold == b.threshold {
            0.
        } else {
            (x - a.threshold) / (b.threshold - a.threshold)
        };
        (a, b, weight.clamp(0., 1.))
    }
}
impl Motion {
    fn channels(&self, slot: usize, out: &mut std::collections::HashSet<super::layers::Channel>) {
        if let Some(clip) = self.clips.get(slot) {
            for b in clip.iter().flat_map(|c| &c.bindings) {
                // Humanoid muscles and the root's own placement are motion,
                // not properties with a default.
                if b.class_id != 95 && !(b.path == 0 && b.class_id == 4 && b.attribute != 3) {
                    out.extend((0..b.curves).map(|k| (b.clone(), k)));
                }
            }
        } else if let Some(tree) = self.trees.get(slot - self.clips.len()) {
            for leaf in &tree.leaves {
                self.channels(leaf.slot, out);
            }
        }
    }

    pub(super) fn defaulted_channels(&self) -> Vec<Vec<super::layers::Channel>> {
        let Some(layer) = self.controller.layers.first() else { return Vec::new() };
        let own: Vec<std::collections::HashSet<_>> = layer.states.iter().map(|s| {
            let mut out = std::collections::HashSet::new();
            if let Some(slot) = s.clip {
                self.channels(slot, &mut out);
            }
            out
        }).collect();
        let all: std::collections::HashSet<_> = own.iter().flatten().collect();
        layer.states.iter().zip(&own).map(|(s, own)| {
            if !s.write_defaults {
                return Vec::new();
            }
            all.iter().filter(|c| !own.contains(**c)).map(|c| (*c).clone()).collect()
        }).collect()
    }

    /// Return only contributing AnimationClip slots, combining repeated leaves.
    pub(super) fn clip_weights(
        &self,
        slot: usize,
        p: &Values,
        weight: f32,
        out: &mut Vec<(usize, f32)>,
    ) {
        if weight <= 0. {
            return;
        }
        if let Some(c) = self.clips.get(slot) {
            if c.is_some() {
                if let Some((_, w)) = out.iter_mut().find(|(i, _)| *i == slot) {
                    *w += weight
                } else {
                    out.push((slot, weight))
                }
            }
        } else if let Some(tree) = self.trees.get(slot - self.clips.len()) {
            let (a, b, w) = tree.pair(p);
            self.clip_weights(a.slot, p, weight * (1. - w), out);
            self.clip_weights(b.slot, p, weight * w, out);
        }
    }
    pub(super) fn length(&self, slot: usize, p: &Values) -> Option<f32> {
        if let Some(c) = self.clips.get(slot) {
            return c.as_ref().map(|c| c.duration());
        }
        let t = self.trees.get(slot.checked_sub(self.clips.len())?)?;
        let (a, b, w) = t.pair(p);
        let duration = |l: &Leaf| self.length(l.slot, p).map(|len| len * l.duration_scale);
        if w <= 0. {
            duration(a)
        } else if w >= 1. {
            duration(b)
        } else {
            Some(duration(a)? * (1. - w) + duration(b)? * w)
        }
    }
    pub(super) fn pose(&self, slot: usize, time: f32, p: &Values) -> Pose {
        if let Some(c) = self.clips.get(slot) {
            return c.as_ref().map_or_else(Vec::new, |c| c.bound_pose(time));
        }
        let Some(tree) = self.trees.get(slot - self.clips.len()) else {
            return Vec::new();
        };
        let (a, b, weight) = tree.pair(p);
        let length = self.length(slot, p).unwrap_or(0.);
        let phase = if length > 0. { time / length } else { 0. };
        let sample = |l: &Leaf| {
            let len = self.length(l.slot, p).unwrap_or(0.);
            self.pose(l.slot, (phase + l.cycle_offset) * len, p)
        };
        if weight <= 0. {
            return sample(a);
        }
        if weight >= 1. {
            return sample(b);
        }
        crate::animator::mix_poses(sample(a), sample(b), &|_| weight)
    }
}
// Native Animator::SetFloatIDDamp, Unity 2017.4 helper RVA 0x7f3e20
// and 2018.2 0x848150; 2019.4 contains the same scalar arithmetic.
// The delta magnitude is used even when supplied by a reversed clock.
fn damp(previous: f32, target: f32, duration: f32, delta: f32) -> f32 {
    if duration > 0. {
        let step = delta.abs();
        previous + (target - previous) * step / (duration + step)
    } else {
        target
    }
}

/// The public Mono and legacy entry points write the same retiming-aware float.
pub(super) fn access_float(
    e: &super::Engine,
    id: i32,
    hash: u32,
    write: bool,
    damped: bool,
    args: &[Value],
) -> R<Option<Value>> {
    if !prepare(e, id)? {
        return Ok(if write { None } else { Some(Value::F32(0.)) });
    }
    let mut state = e.animators()?;
    let instance = state
        .instances
        .get_mut(&id)
        .ok_or_else(|| host("Animator instance"))?;
    let Some(&old) = instance.params.get(&hash) else {
        e.warn(format!("Animator has no float parameter {hash}"));
        return Ok(if write { None } else { Some(Value::F32(0.)) });
    };
    if !write {
        return Ok(Some(Value::F32(old)));
    }
    let target = f32_arg(&args[0])?;
    let value = if damped {
        damp(old, target, f32_arg(&args[1])?, f32_arg(&args[2])?)
    } else {
        target
    };
    if !value.is_finite() {
        return Err(host("non-finite Animator blend parameter"));
    }
    if old != value {
        let before = instance.params.clone();
        instance.params.insert(hash, value);
        let motion = &instance.motion;
        instance
            .playback
            .retime(&motion.controller, &|s| motion.length(s, &before), &|s| {
                motion.length(s, &instance.params)
            });
    }
    Ok(None)
}

pub(super) fn install(vm: &mut Runtime, e: &Shared) {
    for (name, write, damped) in [
        ("GetFloatString", false, false),
        ("GetFloatID", false, false),
        ("SetFloatString", true, false),
        ("SetFloatID", true, false),
        ("SetFloatIDDamp", true, true),
        ("SetFloatStringDamp", true, true),
    ] {
        super::on_twin(
            vm,
            e,
            &[name],
            if damped {
                4
            } else if write {
                2
            } else {
                1
            },
            std::slice::from_ref(&name),
            move |e, vm, a| {
                let id = super::subject(e, vm, &a[0])?;
                let hash = match &a[1] {
                    Value::I32(i) => *i as u32,
                    v => crc32(&text(vm, v)?),
                };
                access_float(e, id, hash, write, damped, &a[2..])
            },
        );
    }
}
