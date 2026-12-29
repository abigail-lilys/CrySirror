// SPDX-License-Identifier: MPL-2.0
use super::{Engine, R, Shared, prepare};
use crate::{
    animator::{Binding, mix_poses},
    managed::{Fields, Value as Field},
    native::{host, math::f32_arg},
};
use crysirror_dotnet::clr::{Runtime, Value};
use std::collections::HashMap;

type Pose = Vec<(Binding, usize, f32)>;
pub(super) type Channel = (Binding, usize);
pub(super) struct Mask {
    additive: bool,
    paths: HashMap<u32, f32>,
}
impl Mask {
    pub(super) fn read(layer: &Fields) -> R<Self> {
        let mut paths = HashMap::new();
        if let Some(f) = layer.fields("m_SkeletonMask") {
            for val in f
                .fields("data")
                .unwrap_or(f)
                .array("m_Data")
                .unwrap_or_default()
            {
                let Field::Struct(v) = val else {
                    return Err(host("invalid Animator skeleton mask"));
                };
                let path = v
                    .int("m_PathHash")
                    .ok_or_else(|| host("missing mask path"))? as u32;
                let weight =
                    v.float("m_Weight")
                        .ok_or_else(|| host("missing mask weight"))? as f32;
                paths.insert(path, weight.clamp(0., 1.));
            }
        }
        let mode = layer
            .int("(int&)m_LayerBlendingMode")
            .or_else(|| layer.int("m_LayerBlendingMode"))
            .unwrap_or(0);
        Ok(Self {
            additive: mode != 0,
            paths,
        })
    }
    fn weight(&self, b: &Binding) -> f32 {
        if self.paths.is_empty() {
            1.
        } else {
            self.paths.get(&b.path).copied().unwrap_or(0.)
        }
    }
}

#[derive(Default)]
pub(super) struct Mixer {
    pub weights: Vec<f32>,
    rest: HashMap<Channel, Option<f32>>,
    defaults: HashMap<Channel, Option<f32>>,
    captured: bool,
}

impl Mixer {
    pub(super) fn rebind(&mut self, old: &[String], new: &[String]) {
        if old == new {
            return;
        }
        self.captured = false;
        self.rest = Self::renumber(std::mem::take(&mut self.rest), old, new);
        self.defaults = Self::renumber(std::mem::take(&mut self.defaults), old, new);
    }

    fn renumber(from: HashMap<Channel, Option<f32>>, old: &[String], new: &[String]) -> HashMap<Channel, Option<f32>> {
        let mut out = HashMap::new();
        for ((mut b, channel), v) in from {
            if !b.script.is_null() {
                let i = b.script.path_id.saturating_sub(1) as usize;
                let Some(slot) = old
                    .get(i)
                    .and_then(|name| new.iter().position(|n| n == name))
                else {
                    continue;
                };
                b.script.path_id = (slot + 1) as i64;
            }
            out.insert((b, channel), v);
        }
        out
    }

    /// Remember the values states return to, before anything is written.
    pub(super) fn capture(&mut self, e: &Engine, vm: &mut Runtime, go: i32, m: &super::Motion) -> R<()> {
        if self.captured {
            return Ok(());
        }
        let missing: Vec<Channel> = m.defaulted.iter().flatten()
            .collect::<std::collections::HashSet<_>>().into_iter()
            .filter(|c| !self.defaults.contains_key(*c)).cloned().collect();
        if !missing.is_empty() {
            let values = super::pose::rest(e, vm, go, &m.script_types, &missing)?;
            self.defaults.extend(missing.into_iter().zip(values));
        }
        self.captured = true;
        Ok(())
    }

    pub(super) fn write_defaults(&self, m: &super::Motion, state: usize, pose: &mut Pose) {
        for c in m.defaulted.get(state).into_iter().flatten() {
            if let Some(Some(v)) = self.defaults.get(c) {
                pose.push((c.0.clone(), c.1, *v));
            }
        }
    }

    pub(super) fn new(c: &crate::animator::Controller) -> Self {
        Self {
            weights: c.layers.iter().map(|l| l.weight).collect(),
            ..Default::default()
        }
    }
    pub(super) fn sample(
        &mut self,
        e: &Engine,
        vm: &mut Runtime,
        go: i32,
        m: &super::Motion,
        layers: Vec<(usize, Pose)>,
    ) -> R<Pose> {
        let mut layers = layers.into_iter();
        let mut sum = layers.next().map(|(_, p)| p).unwrap_or_default();
        let mut unique = std::collections::HashSet::new();
        let mut missing = Vec::new();
        let layers: Vec<_> = layers.collect();
        for (_, pose) in &layers {
            for (b, k, _) in pose {
                let key = (b.clone(), *k);
                if !self.rest.contains_key(&key) && unique.insert(key.clone()) {
                    missing.push(key)
                }
            }
        }
        if !missing.is_empty() {
            let defaults = super::pose::rest(e, vm, go, &m.script_types, &missing)?;
            self.rest.extend(missing.into_iter().zip(defaults));
        }
        if !self.rest.is_empty() {
            let present: std::collections::HashSet<_> =
                sum.iter().map(|(b, k, _)| (b.clone(), *k)).collect();
            for ((b, k), v) in &self.rest {
                if let Some(v) = v
                    && !present.contains(&(b.clone(), *k))
                {
                    sum.push((b.clone(), *k, *v));
                }
            }
        }
        for (layer, pose) in layers {
            let mask = &m.layers[layer].mask;
            if mask.additive {
                return Err(host(
                    "unsupported animation binding: additive layer reference pose",
                ));
            }
            let weight = self.weights[layer];
            sum = mix_poses(sum, pose, &|b| weight * mask.weight(b));
        }
        Ok(sum)
    }
}

pub(super) fn install(vm: &mut Runtime, e: &Shared) {
    for (method, write) in [("GetLayerWeight", false), ("SetLayerWeight", true)] {
        let twin: &'static str = if write { "SetLayerWeightInternal" } else { "GetLayerWeightInternal" };
        super::on_twin(
            vm,
            e,
            &[method],
            if write { 2 } else { 1 },
            &[twin],
            move |e, vm, a| {
                let id = super::subject(e, vm, &a[0])?;
                let layer = a[1].as_i32()? as usize;
                let ready = prepare(e, id)?;
                if ready {
                    let mut state = e.animators()?;
                    let inst = state
                        .instances
                        .get_mut(&id)
                        .ok_or_else(|| host("Animator released"))?;
                    if let Some(w) = inst.mixer.weights.get_mut(layer) {
                        if !write {
                            return Ok(Some(Value::F32(*w)));
                        }
                        let v = f32_arg(&a[2])?;
                        if !v.is_finite() {
                            return Err(host("non-finite Animator layer weight"));
                        }
                        // Unity 2018.2 controller-playable RVA 0x8355f0
                        // stores the supplied float in every valid layer slot.
                        *w = v;
                        return Ok(None);
                    }
                }
                Ok(if write {
                    None
                } else {
                    Some(Value::F32(if ready { 0. } else { -1. }))
                })
            },
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::PPtr;
    #[test]
    fn skeleton_mask_excludes_other_paths_and_scales_layer_weight() {
        let fields = |entries: Vec<(&str, Field)>| {
            Fields(
                entries
                    .into_iter()
                    .map(|(n, v)| (n.to_owned(), v))
                    .collect(),
            )
        };
        let entry = |path, weight| {
            Field::Struct(fields(vec![
                ("m_PathHash", Field::Int(path)),
                ("m_Weight", Field::Float(weight)),
            ]))
        };
        let mask = Mask::read(&fields(vec![(
            "m_SkeletonMask",
            Field::Struct(fields(vec![(
                "data",
                Field::Struct(fields(vec![(
                    "m_Data",
                    Field::Array(vec![entry(123, 0.5), entry(456, 0.)]),
                )])),
            )])),
        )]))
        .unwrap();
        let bind = |path| Binding {
            path,
            attribute: 1,
            class_id: 4,
            script: PPtr::default(),
            pptr: false,
            custom: 0,
            curves: 3,
        };
        let source = vec![(bind(123), 0, 8.), (bind(456), 0, 16.), (bind(789), 0, 32.)];
        let target = vec![
            (bind(123), 0, 16.),
            (bind(456), 0, 32.),
            (bind(789), 0, 64.),
        ];
        let out = mix_poses(source, target, &|b| mask.weight(b) * 0.5);
        assert_eq!(
            out.iter().map(|(_, _, v)| *v).collect::<Vec<_>>(),
            [10., 16., 32.]
        );
    }
}
