// SPDX-License-Identifier: MPL-2.0
//! Runtime controller parameter storage belongs to the Animator instance.
//! The declaration/order/defaults and conditions belong to the shared controller.
use super::{Engine, R, Shared, blend::Values, prepare};
use crate::{
    animator::{Controller, crc32, items},
    managed::{Fields, Value as Field},
    native::{host, text},
};
use crysirror_dotnet::clr::{Runtime, Value};
use std::collections::HashMap;

#[path = "parameters_mono.rs"]
mod modern_mono;
pub(super) use modern_mono::verified as verified_linux_animation;

#[derive(Clone, Copy)]
pub(super) enum Scalar {
    Float(f32),
    Integer(i32),
    Bool(bool),
    Trigger(bool),
}
impl Scalar {
    fn kind(self) -> i32 {
        match self {
            Self::Float(_) => 1,
            Self::Integer(_) => 3,
            Self::Bool(_) => 4,
            Self::Trigger(_) => 9,
        }
    }
}
struct Decl {
    hash: u32,
    name: String,
    default: Scalar,
}
struct Condition {
    mode: i64,
    param: u32,
    threshold: f32,
}
pub(super) struct Table {
    declarations: Vec<Decl>,
    conditions: Vec<Vec<Vec<Vec<Condition>>>>,
}
pub(super) type Scalars = HashMap<u32, Scalar>;
impl Table {
    pub(super) fn decode(fields: &Fields, c: &Controller, floats: &Values) -> R<Self> {
        let graph = fields
            .fields("m_Controller")
            .ok_or_else(|| host("controller constant"))?;
        let unwrap = |name: &str| graph.fields(name).map(|s| s.fields("data").unwrap_or(s));
        let defaults = unwrap("m_DefaultValues");
        let scalar = |table: &str, index: usize| -> R<i32> {
            let field = defaults
                .and_then(|f| f.get(table))
                .ok_or_else(|| host(format!("missing Animator {table}")))?;
            match field {
                Field::Bytes(xs) => xs.get(index).map(|v| i32::from(*v)),
                Field::Array(v) => v.get(index).and_then(|v| match v {
                    Field::Int(i) => Some(*i as i32),
                    Field::Bool(v) => Some(i32::from(*v)),
                    _ => None,
                }),
                _ => None,
            }
            .ok_or_else(|| host(format!("Animator parameter default outside {table}")))
        };
        let mut declarations = Vec::new();
        if let Some(params) = unwrap("m_Values") {
            for p in items(params, "m_ValueArray") {
                let hash =
                    p.int("m_ID")
                        .ok_or_else(|| host("missing parameter hash"))? as u32;
                let index = p
                    .int("m_Index")
                    .ok_or_else(|| host("missing parameter index"))?
                    as usize;
                let default = match p.int("m_Type") {
                    Some(1) => {
                        Scalar::Float(*floats.get(&hash).ok_or_else(|| host("float default"))?)
                    }
                    Some(3) => Scalar::Integer(scalar("m_IntValues", index)?),
                    Some(4) => Scalar::Bool(scalar("m_BoolValues", index)? != 0),
                    Some(9) => Scalar::Trigger(scalar("m_BoolValues", index)? != 0),
                    n => return Err(host(format!("unknown Animator parameter type {n:?}"))),
                };
                let name = c
                    .names
                    .get(&hash)
                    .cloned()
                    .ok_or_else(|| host("Animator parameter name missing from TOS"))?;
                declarations.push(Decl {
                    hash,
                    name,
                    default,
                });
            }
        }
        let machines: Vec<_> = items(graph, "m_StateMachineArray").collect();
        let mut conditions = Vec::new();
        for l in items(graph, "m_LayerArray") {
            let machine = machines
                .get(l.int("m_StateMachineIndex").unwrap_or(0) as usize)
                .ok_or_else(|| host("Animator machine index"))?;
            let mut states = Vec::new();
            for s in items(machine, "m_StateConstantArray") {
                let mut transitions = Vec::new();
                for t in items(s, "m_TransitionConstantArray") {
                    let mut list = Vec::new();
                    for c in items(t, "m_ConditionConstantArray") {
                        let mode = c
                            .int("m_ConditionMode")
                            .ok_or_else(|| host("Animator condition mode"))?;
                        if !matches!(mode, 1..=4 | 6 | 7) {
                            return Err(host(format!("unknown Animator condition mode {mode}")));
                        }
                        list.push(Condition {
                            mode,
                            param: c
                                .int("m_EventID")
                                .ok_or_else(|| host("condition parameter"))?
                                as u32,
                            threshold: c.float("m_EventThreshold").unwrap_or(0.) as f32,
                        });
                    }
                    transitions.push(list)
                }
                states.push(transitions)
            }
            conditions.push(states)
        }
        Ok(Self {
            declarations,
            conditions,
        })
    }
    pub(super) fn initial(&self) -> Scalars {
        self.declarations
            .iter()
            .filter(|d| !matches!(d.default, Scalar::Float(_)))
            .map(|d| (d.hash, d.default))
            .collect()
    }
    pub(super) fn test(
        &self,
        layer: usize,
        state: usize,
        transition: usize,
        floats: &Values,
        scalars: &mut Scalars,
    ) -> bool {
        let list = &self.conditions[layer][state][transition];
        for c in list {
            let value = scalars
                .get(&c.param)
                .copied()
                .or_else(|| floats.get(&c.param).copied().map(Scalar::Float));
            let pass = match (value, c.mode) {
                (Some(Scalar::Bool(b) | Scalar::Trigger(b)), 1) => b,
                (Some(Scalar::Bool(b) | Scalar::Trigger(b)), 2) => !b,
                (Some(Scalar::Float(v)), 3) => v > c.threshold,
                (Some(Scalar::Float(v)), 4) => v < c.threshold,
                (Some(Scalar::Integer(i)), m) => match m {
                    3 => i > c.threshold as i32,
                    4 => i < (c.threshold as i32),
                    6 => i == c.threshold as i32,
                    7 => i != c.threshold as i32,
                    _ => false,
                },
                _ => false,
            };
            if !pass {
                return false;
            }
        }
        for c in list {
            if let Some(Scalar::Trigger(v)) = scalars.get_mut(&c.param) {
                *v = false
            }
        }
        true
    }
}

fn declarations(e: &Engine, vm: &mut Runtime, id: i32) -> R<Value> {
    let ty = e.managed_type(vm, "UnityEngine.AnimatorControllerParameter")?;
    let mut out = Vec::new();
    if prepare(e, id)? {
        let m = e.animators()?.instances[&id].motion.clone();
        for decl in &m.parameters.declarations {
            let obj = vm.new_object(&ty)?;
            let name = vm.string(&decl.name)?;
            vm.set_field(obj, "m_Name", Value::Object(name))?;
            vm.set_field(obj, "m_Type", Value::I32(decl.default.kind()))?;
            match decl.default {
                Scalar::Float(v) => vm.set_field(obj, "m_DefaultFloat", Value::F32(v))?,
                Scalar::Integer(v) => vm.set_field(obj, "m_DefaultInt", Value::I32(v))?,
                Scalar::Bool(v) | Scalar::Trigger(v) => {
                    vm.set_field(obj, "m_DefaultBool", Value::I32(i32::from(v)))?
                }
            }
            out.push(Value::Object(obj))
        }
    }
    Ok(Value::Object(vm.new_array(ty, out)?))
}
fn access_scalar(
    e: &Engine,
    id: i32,
    hash: u32,
    kind: i32,
    write: bool,
    toggle: bool,
    value: Option<&Value>,
) -> R<Option<Value>> {
    if prepare(e, id)? {
        let mut state = e.animators()?;
        let values = &mut state
            .instances
            .get_mut(&id)
            .ok_or_else(|| host("Animator released"))?
            .scalars;
        if let Some(v) = values.get_mut(&hash).filter(|v| v.kind() == kind) {
            let original = match *v {
                Scalar::Integer(i) => i,
                Scalar::Bool(b) | Scalar::Trigger(b) => i32::from(b),
                Scalar::Float(_) => unreachable!(),
            };
            if !write {
                return Ok(Some(Value::I32(original)));
            }
            *v = match kind {
                3 => Scalar::Integer(
                    value
                        .ok_or_else(|| host("Animator parameter value missing"))?
                        .as_i32()?,
                ),
                4 => Scalar::Bool(
                    value
                        .ok_or_else(|| host("Animator parameter value missing"))?
                        .as_i32()?
                        != 0,
                ),
                _ => Scalar::Trigger(toggle),
            };
            return Ok(None);
        }
        e.warn(format!("Animator has no type-{kind} parameter {hash}"));
    }
    Ok(if write { None } else { Some(Value::I32(0)) })
}

pub(super) fn install(vm: &mut Runtime, e: &Shared) {
    modern_mono::install(vm, e);
    super::on_twin(vm, e, &["get_parameterCount"], 0, &["GetParameterCountInternal"], |e, vm, a| {
        let id = super::subject(e, vm, &a[0])?;
        let n = if prepare(e, id)? {
            e.animators()?.instances[&id]
                .motion
                .parameters
                .declarations
                .len()
        } else {
            0
        };
        Ok(Some(Value::I32(n as i32)))
    });
    super::on_twin(vm, e, &["get_parameters"], 0, &["GetParametersArrayInternal", "INTERNAL_CALL_GetParametersArrayInternal"], |e, vm, a| {
        let id = super::subject(e, vm, &a[0])?;
        Ok(Some(declarations(e, vm, id)?))
    });
    for (ty, is_static) in [(super::ANIMATOR, false), (super::ACP, true)] {
    crate::native::bind::on(vm, e, ty, &["GetParameterInternal"], if is_static { 2 } else { 1 }, is_static, |e, vm, a| {
        let id = super::subject(e, vm, &a[0])?;
        let all = declarations(e, vm, id)?;
        let found = usize::try_from(a[1].as_i32()?).ok().and_then(|i| vm.array_values(&all).ok()?.get(i).cloned());
        found.map(Some).ok_or_else(|| crysirror_dotnet::clr::Error::Managed {
            type_name: "System.IndexOutOfRangeException".into(),
            message: "Index must be between 0 and the Animator's parameter count".into(),
            stack_trace: Vec::new(),
        })
    });
    }
    for (method, kind, write, toggle) in [
        ("GetInteger", 3, false, false),
        ("SetInteger", 3, true, false),
        ("GetBool", 4, false, false),
        ("SetBool", 4, true, false),
        ("SetTrigger", 9, true, true),
        ("ResetTrigger", 9, true, false),
    ] {
        for suffix in ["ID", "String"] {
            let name = format!("{method}{suffix}");
            super::on_twin(
                vm,
                e,
                &[&name],
                if write && kind != 9 { 2 } else { 1 },
                &[&name],
                move |e, vm, a| {
                    let id = super::subject(e, vm, &a[0])?;
                    let hash = match &a[1] {
                        Value::I32(i) => *i as u32,
                        v => crc32(&text(vm, v)?),
                    };
                    access_scalar(e, id, hash, kind, write, toggle, a.get(2))
                },
            )
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::animator::{Controller, Layer, Playback, State, Transition};
    #[test]
    fn conditional_transition_consumes_trigger_only_after_all_conditions_pass() {
        let trigger = 10;
        let integer = 11;
        let speed = 12;
        let table = Table {
            declarations: Vec::new(),
            conditions: vec![vec![
                vec![vec![
                    Condition {
                        mode: 1,
                        param: trigger,
                        threshold: 0.,
                    },
                    Condition {
                        mode: 6,
                        param: integer,
                        threshold: 2.,
                    },
                    Condition {
                        mode: 3,
                        param: speed,
                        threshold: 0.5,
                    },
                ]],
                Vec::new(),
            ]],
        };
        let mut vals = Scalars::from([
            (trigger, Scalar::Trigger(true)),
            (integer, Scalar::Integer(1)),
        ]);
        let params = Values::from([(speed, 1.)]);
        let t = Transition {
            destination: 1,
            duration: 0.,
            offset: 0.,
            exit_time: 0.5,
            has_exit_time: true,
            fixed_duration: true,
            conditions: 3,
        };
        let state = |name, ts| State {
            name_id: name,
            path_id: name,
            full_path_id: name,
            clip: Some(0),
            write_defaults: true, speed: 1.,
            transitions: ts,
        };
        let controller = Controller {
            layers: vec![Layer {
                states: vec![state(1, vec![t]), state(2, Vec::new())],
                default_state: 0,
                weight: 1.,
            }],
            ..Default::default()
        };
        let mut playback = Playback::new(&controller);
        let tick = |p: &mut Playback, vals: &mut Scalars, dt| {
            p.advance_if(&controller, &|_| Some(1.), dt, &mut |l, s, t| {
                table.test(l, s, t, &params, vals)
            })
        };
        tick(&mut playback, &mut vals, 0.6);
        assert_eq!(playback.state(0), Some(0));
        assert!(matches!(vals.get(&trigger), Some(Scalar::Trigger(true))));
        vals.insert(integer, Scalar::Integer(2));
        tick(&mut playback, &mut vals, 0.4);
        assert_eq!(playback.state(0), Some(0));
        tick(&mut playback, &mut vals, 0.6);
        assert_eq!(playback.state(0), Some(1));
        assert!(matches!(vals.get(&trigger), Some(Scalar::Trigger(false))));
        assert!((playback.normalized_time(&controller, &|_| Some(1.), 0) - 0.1).abs() < 1e-5);
    }
}
