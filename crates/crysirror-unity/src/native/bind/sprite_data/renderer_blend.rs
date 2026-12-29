// SPDX-License-Identifier: MPL-2.0
//! SpriteRenderer owns the weights. Sprites (and their sparse deltas) are
//! shared, including when different renderers draw at different weights.
use super::{Engine, R, Runtime, Shared, Value, blend, host, props};
use crate::managed::Value as Field;
use crate::native::bind::props::mono6;
use crate::unity6::BlendShape;
use crysirror_dotnet::clr::{metadata::TypeSig, runtime::MethodKey};
use glam::{Vec2, Vec3, Vec4};

const OWNER: &str = "UnityEngine.SpriteRenderer";
const WEIGHTS: &str = "m_BlendShapeWeights";

fn weights(e: &Engine, rid: i32) -> R<Vec<f32>> {
    props::with_fields(e, rid, |f, _| {
        props::floats(f.get(WEIGHTS), 0).unwrap_or_default()
    })
}

fn count(e: &Engine, sid: i32) -> R<usize> {
    props::with_fields(e, sid, |f, _| {
        f.fields("m_RD")
            .and_then(|rd| rd.fields("m_BlendShapes"))
            .and_then(|s| s.array("channels"))
            .map_or(0, |a| a.len())
    })
}

pub(super) fn install(vm: &mut Runtime, e: &Shared, asm: usize) {
    let Ok(ty) = vm.find_type(asm, OWNER) else {
        return;
    };
    use TypeSig::{I, I4, R4, Void};
    for (name, params, result) in [
        ("GetBlendShapeChannelCount_Injected", vec![I], I4),
        ("GetBlendShapeWeight_Injected", vec![I, I4], R4),
        ("SetBlendShapeWeight_Injected", vec![I, I4, R4], Void),
    ] {
        if vm.has_any_binding(OWNER, name, params.len(), true)
            || !vm
                .find_method(asm, OWNER, name, params.len())
                .and_then(|m| vm.assembly(asm)?.method(m.token))
                .is_ok_and(|d| d.owner == ty.token && mono6::matches_call(d, &params, &result))
        {
            continue;
        }
        let (e, ty) = (e.clone(), ty.clone());
        let keys = ["System.IntPtr", "System.Int32", "System.Single"];
        vm.bind(
            MethodKey::new(OWNER, name, &keys[..params.len()], true),
            move |vm, a| {
                let obj = mono6::component_receiver(&e, vm, &ty, 212, &a[0])?;
                let rid = e.world()?.id(&obj)?;
                let n = props::object_id(&e, vm, rid, "m_Sprite")?
                    .map(|id| count(&e, id))
                    .transpose()?
                    .unwrap_or(0);
                // Linux 6000.7 Player 0x2c9a290 and 0x2674c20 check the
                // current sprite and use an unsigned comparison on the index.
                match &a[1..] {
                    [] => Ok(Some(Value::I32(n as i32))),
                    [Value::I32(i)] => {
                        let i = *i as usize;
                        let value = if i < n {
                            weights(&e, rid)?.get(i).copied().unwrap_or_default()
                        } else {
                            0.
                        };
                        Ok(Some(Value::F32(value)))
                    }
                    [Value::I32(i), Value::F32(w)] => {
                        let i = *i as usize;
                        if i < n {
                            let mut values = weights(&e, rid)?;
                            if values.len() < n {
                                values.resize(n, 0.);
                            }
                            values[i] = *w;
                            props::update_fields(&e, rid, |f| {
                                props::set_field(f, WEIGHTS, Field::Floats(values))
                            })?;
                        }
                        Ok(None)
                    }
                    _ => Err(host("SpriteRenderer blend weight ABI")),
                }
            },
        );
    }
}

pub(super) struct Pose {
    shapes: Vec<BlendShape>,
    active: Vec<(usize, usize, f32)>,
}

pub(super) fn pose(e: &Engine, sid: i32, rid: i32) -> R<Option<Pose>> {
    if !e.unity_version.starts_with("6000.") {
        return Ok(None);
    }
    let values = weights(e, rid)?;
    if values.iter().all(|&w| w == 0.) || count(e, sid)? == 0 {
        return Ok(None);
    }
    let shapes = blend::read(e, sid)?;
    let active = crate::native::render::static_world::frame_weights(&shapes, &values)
        .map_err(|err| host(format!("SpriteRenderer blend weights: {err}")))?;
    Ok((!active.is_empty()).then_some(Pose { shapes, active }))
}

impl Pose {
    pub(super) fn apply(&self, vertices: &mut [(Vec3, Vec2, Vec4)]) -> R<()> {
        for &(channel, frame, weight) in &self.active {
            for delta in &self.shapes[channel].frames[frame].1 {
                let vertex = vertices
                    .get_mut(delta.index as usize)
                    .ok_or_else(|| host("sprite blend vertex out of bounds"))?;
                vertex.0 += Vec3::from_array(delta.position) * weight;
            }
        }
        Ok(())
    }
}
