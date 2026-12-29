// SPDX-License-Identifier: MPL-2.0
use super::*;
pub(in crate::native::bind::animation) mod info;
use crate::managed::Fields;
use crysirror_dotnet::clr::{MethodHandle, metadata::TypeSig};

#[derive(Clone)]
pub(super) struct Event {
    time: f32,
    function: String,
    string: String,
    float: f32,
    int: i32,
    object: PPtr,
    options: i32,
}
pub(super) fn read(f: &Fields) -> R<Vec<Event>> {
    f.array("m_Events")
        .unwrap_or_default()
        .iter()
        .map(|v| {
            let Field::Struct(f) = v else {
                return Err(host("invalid AnimationEvent"));
            };
            let time = f.float("time").ok_or_else(|| host("AnimationEvent time"))? as f32;
            if !time.is_finite() {
                return Err(host("nonfinite AnimationEvent time"));
            }
            Ok(Event {
                time,
                function: f.string("functionName").unwrap_or_default().into(),
                string: f.string("data").unwrap_or_default().into(),
                float: f.float("floatParameter").unwrap_or(0.) as f32,
                int: f.int("intParameter").unwrap_or(0) as i32,
                object: f.pptr("objectReferenceParameter").unwrap_or_default(),
                options: f.int("messageOptions").unwrap_or(0) as i32,
            })
        })
        .collect()
}
fn crossings(
    times: &[f32],
    from: f32,
    to: f32,
    duration: f32,
    mode: i32,
    first: bool,
) -> R<Vec<usize>> {
    if !from.is_finite() || !to.is_finite() {
        return Err(host("invalid animation event interval"));
    }
    let forward = to >= from;
    let (lo, hi) = if forward { (from, to) } else { (to, from) };
    let mut hits = Vec::new();
    for (index, &t) in times
        .iter()
        .enumerate()
        .filter(|(_, t)| **t >= 0. && **t <= duration)
    {
        let mut emit = |at: f64| -> R<()> {
            if at >= lo as f64 && at <= hi as f64 && (first || at != from as f64) {
                if hits.len() >= crate::MAX_OBJECTS {
                    return Err(host("too many animation events in one update"));
                }
                hits.push((at, index));
            }
            Ok(())
        };
        let mut periodic = |t: f32, p: f32| -> R<()> {
            let n1 = ((f64::from(lo) - f64::from(t)) / f64::from(p)).ceil();
            let n2 = ((f64::from(hi) - f64::from(t)) / f64::from(p)).floor();
            let count = n2 - n1 + 1.;
            if count > crate::MAX_OBJECTS as f64 {
                return Err(host("too many animation event cycles"));
            }
            for n in 0..(count as usize) {
                emit(f64::from(t) + (n1 + n as f64) * f64::from(p))?;
            }
            Ok(())
        };
        if mode == 2 && duration > 0. {
            periodic(t, duration)?;
        } else if mode == 4 && duration > 0. {
            periodic(t, 2. * duration)?;
            if t != 0. && t != duration {
                periodic(2. * duration - t, 2. * duration)?;
            }
        } else {
            emit(t as f64)?;
        }
    }
    hits.sort_by(|a, b| {
        if forward {
            a.0.total_cmp(&b.0)
        } else {
            b.0.total_cmp(&a.0)
        }
    });
    Ok(hits.into_iter().map(|(_, k)| k).collect())
}
pub(super) fn collect(
    events: &[Event],
    s: &State,
    from: f32,
    mode: i32,
    first: bool,
) -> R<Vec<Event>> {
    if events.is_empty() {
        return Ok(Vec::new());
    }
    let times = events
        .iter()
        .map(|e| {
            if e.time > s.end {
                -1.
            } else {
                e.time - s.start
            }
        })
        .collect::<Vec<_>>();
    Ok(crossings(&times, from, s.time, s.length(), mode, first)?
        .into_iter()
        .map(|i| events[i].clone())
        .collect())
}
fn parameter_object(e: &Engine, vm: &mut Runtime, s: &State, event: &Event) -> R<Value> {
    if event.object.is_null() {
        return Ok(Value::Null);
    }
    if event.object.file_id == props::INSTANCE_FILE {
        return e.world()?.wrapper(event.object.path_id as i32);
    }
    let (_, file) = props::component_fields(e, s.clip)?;
    loader::load_pptr(
        e,
        vm,
        file.ok_or_else(|| host("AnimationEvent has no source file"))?,
        event.object,
    )
}
fn event_object(e: &Engine, vm: &mut Runtime, s: &State, event: &Event) -> R<(Value, Option<isize>)> {
    let ty = e.managed_type(vm, "UnityEngine.AnimationEvent")?;
    let o = vm.new_object(&ty)?;
    let _root = vm.root(o)?;
    if native_event::active(e) {
        let object = parameter_object(e, vm, s, event)?;
        let object = e.world()?.try_id(&object).unwrap_or(0);
        let this = Value::Object(o);
        let id = native_event::lend(vm, &this, native_event::Data {
            time: event.time, function: event.function.clone(), string: event.string.clone(),
            float: event.float, int: event.int, object, options: event.options,
            state: s.wrapper.clone(),
        })?;
        return Ok((this, Some(id)));
    }
    let name = Value::Object(vm.string(&event.function)?);
    let data = Value::Object(vm.string(&event.string)?);
    let object = parameter_object(e, vm, s, event)?;
    for (key, v) in [
        ("m_Time", Value::F32(event.time)),
        ("m_FunctionName", name),
        ("m_StringParameter", data),
        ("m_ObjectReferenceParameter", object),
        ("m_FloatParameter", Value::F32(event.float)),
        ("m_IntParameter", Value::I32(event.int)),
        ("m_MessageOptions", Value::I32(event.options)),
        ("m_Source", Value::I32(1)),
        ("m_StateSender", s.wrapper.as_ref().map_or(Value::Null, |w| Value::Object(w.object()))),
    ] {
        vm.set_field(o, key, v)?;
    }
    Ok((Value::Object(o), None))
}
pub(super) fn send(e: &Engine, vm: &mut Runtime, go: i32, s: &State, event: &Event) -> R<()> {
    if event.function.is_empty() {
        return Ok(());
    }
    let targets = {
        let w = e.world()?;
        w.go(go)?
            .components
            .iter()
            .filter_map(|id| {
                let o = w.obj(*id).ok()?;
                matches!(o.kind, Kind::Script(_)).then(|| (o.ty.clone(), o.wrapper.clone()))
            })
            .collect::<Vec<_>>()
    };
    let mut delivered = false;
    for (mut ty, owner) in targets {
        // A prior callback may have destroyed another receiver. Keeping the
        // managed object rooted for this iteration does not keep it attached.
        if e.world()?.try_id(&Value::Object(owner.object())).is_none() {
            continue;
        }
        while !ty.is_builtin() {
            let a = vm.assembly(ty.assembly)?;
            let d = a.type_def(ty.token)?;
            let m = d
                .methods
                .iter()
                .filter_map(|k| a.method(*k).ok())
                .find(|m| {
                    m.name == event.function
                        && m.signature.has_this
                        && m.signature.generic_arity == 0
                        && m.signature.params.len() <= 1
                });
            if let Some(m) = m {
                let mut h = MethodHandle::new(ty.assembly, m.token);
                h.type_args = (ty.generic_args.clone()).into();
                let sig = m.signature.params.first().cloned();
                let mut lent = None;
                let mut view = None;
                let mut args = vec![Value::Object(owner.object())];
                if let Some(p) = sig {
                    args.push(match p {
                        TypeSig::R4 => Value::F32(event.float),
                        TypeSig::I4 | TypeSig::U4 => Value::I32(event.int),
                        TypeSig::String => Value::Object(vm.string(&event.string)?),
                        TypeSig::ValueType(token) => {
                            let target = vm.resolve_type(ty.assembly, token, &ty.generic_args, &[])?;
                            if vm.type_name(&target)? != info::TYPE || !info::available(e, vm) {
                                return Err(host("unsupported AnimationEvent value parameter"));
                            }
                            let (arg, lease) = info::lend(e, vm, s, event)?;
                            view = Some(lease);
                            arg
                        }
                        TypeSig::Class(token) => {
                            let target =
                                vm.resolve_type(ty.assembly, token, &ty.generic_args, &[])?;
                            if vm.type_name(&target)? == "UnityEngine.AnimationEvent" {
                                let (object, native) = event_object(e, vm, s, event)?;
                                lent = native;
                                object
                            } else if e.derives(vm, &target, "UnityEngine.Object")? {
                                parameter_object(e, vm, s, event)?
                            } else {
                                return Err(host("unsupported AnimationEvent reference parameter"));
                            }
                        }
                        _ => return Err(host("unsupported AnimationEvent argument type")),
                    });
                }
                let result = vm.invoke(h, &args);
                drop(view);
                if let Some(id) = lent {
                    native_event::release(id)?;
                }
                result?;
                delivered = true;
                break;
            }
            let Some(base) = d.extends else { break };
            ty = vm.resolve_type(ty.assembly, base, &ty.generic_args, &[])?;
        }
    }
    if !delivered && event.options == 0 {
        e.warn(format!(
            "AnimationEvent '{}' has no receiver",
            event.function
        ));
    }
    Ok(())
}
#[test]
fn loop_and_pingpong_crossings_preserve_order_and_turnaround_uniqueness() {
    assert_eq!(
        crossings(&[0., 0.25, 0.75], 0., 1.3, 1., 2, true).unwrap(),
        [0, 1, 2, 0, 1]
    );
    assert_eq!(
        crossings(&[0., 0.25, 1.], 0.5, 2.3, 1., 4, false).unwrap(),
        [2, 1, 0, 1]
    );
    assert_eq!(
        crossings(&[0.2, 0.4], 0.5, 0.2, 1., 1, false).unwrap(),
        [1, 0]
    );
}
