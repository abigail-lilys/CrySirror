// SPDX-License-Identifier: MPL-2.0
use super::*;
use crate::managed::Value as Field;

const API: &str = "UnityEngine.ParticleSystem+SubEmittersModule";
const PATH: &str = "SubModule.subEmitters";

fn integer(entry: &Fields, name: &str) -> Value {
    Value::I32(entry.int(name).unwrap_or_default() as i32)
}

fn pointer(e: &Engine, object: &Value) -> R<Field> {
    let id = if object.is_null() {
        0
    } else {
        e.world()?.id(object)?
    };
    Ok(Field::PPtr(crate::PPtr {
        file_id: props::INSTANCE_FILE,
        path_id: i64::from(id),
    }))
}

fn out_of_range() -> crysirror_dotnet::clr::Error {
    crysirror_dotnet::clr::Error::Managed {
        type_name: "System.IndexOutOfRangeException".into(),
        message: "ParticleSystem sub-emitter index is out of range.".into(),
        stack_trace: Vec::new(),
    }
}

fn access(
    e: &Engine,
    vm: &mut Runtime,
    method: &str,
    by_module: bool,
    a: &[Value],
) -> R<Option<Value>> {
    let id = owner(e, vm, &a[0], by_module)?.ok_or_else(|| host("unbound SubEmittersModule"))?;
    if method == "GetEnabled" {
        return Ok(Some(Value::I32(i32::from(props::with_fields(
            e,
            id,
            |f, _| {
                f.fields("SubModule")
                    .and_then(|m| m.bool("enabled"))
                    .unwrap_or(false)
            },
        )?))));
    }
    if method == "SetEnabled" {
        let enabled = bool_arg(&a[1])?;
        props::update_fields(e, id, |f| {
            props::set_field(f, "SubModule.enabled", Field::Bool(enabled))
        })?;
        e.particles()?.values_revision += 1;
        return Ok(None);
    }
    if method == "GetSubEmittersCount" {
        let len = props::with_fields(e, id, |f, _| match props::field(f, PATH) {
            Some(Field::Array(list)) => list.len(),
            _ => 0,
        })?;
        return Ok(Some(Value::I32(len as i32)));
    }
    let (mut list, file) = props::with_fields(e, id, |f, file| {
        let list = match props::field(f, PATH) {
            Some(Field::Array(list)) => list.clone(),
            _ => Vec::new(),
        };
        (list, file)
    })?;
    if method == "RemoveSubEmitterObject" {
        let removed = e.world()?.id(&a[1])?;
        let mut kept = Vec::with_capacity(list.len());
        for entry in list {
            let Field::Struct(f) = &entry else { continue };
            let emitter = props::resolve_pointer(e, vm, file, f.pptr("emitter"))?;
            if e.world()?.try_id(&emitter) != Some(removed) {
                kept.push(entry);
            }
        }
        list = kept;
    } else if method == "AddSubEmitter" {
        list.push(Field::Struct(Fields(vec![
            ("emitter".into(), pointer(e, &a[1])?),
            ("type".into(), Field::Int(i64::from(a[2].as_i32()?))),
            ("properties".into(), Field::Int(i64::from(a[3].as_i32()?))),
            (
                "emitProbability".into(),
                Field::Float(a.get(4).map(f32_arg).transpose()?.unwrap_or(1.) as f64),
            ),
        ])));
    } else {
        let index = usize::try_from(a[1].as_i32()?).map_err(|_| out_of_range())?;
        let Some(Field::Struct(entry)) = list.get_mut(index) else {
            return Err(out_of_range());
        };
        match method {
            "RemoveSubEmitter" => {
                list.remove(index);
            }
            "GetSubEmitterType" => return Ok(Some(integer(entry, "type"))),
            "GetSubEmitterProperties" => return Ok(Some(integer(entry, "properties"))),
            "GetSubEmitterEmitProbability" => {
                return Ok(Some(Value::F32(
                    entry.float("emitProbability").unwrap_or(1.) as f32,
                )));
            }
            "GetSubEmitterSystem" => {
                let ptr = entry.pptr("emitter");
                return props::resolve_pointer(e, vm, file, ptr).map(Some);
            }
            "SetSubEmitterSystem" => props::set_field(entry, "emitter", pointer(e, &a[2])?),
            "SetSubEmitterType" => {
                props::set_field(entry, "type", Field::Int(i64::from(a[2].as_i32()?)))
            }
            "SetSubEmitterProperties" => {
                props::set_field(entry, "properties", Field::Int(i64::from(a[2].as_i32()?)))
            }
            "SetSubEmitterEmitProbability" => props::set_field(
                entry,
                "emitProbability",
                Field::Float(f64::from(f32_arg(&a[2])?)),
            ),
            _ => return Err(host("unknown sub-emitter operation")),
        }
    }
    props::update_fields(e, id, |f| props::set_field(f, PATH, Field::Array(list)))?;
    e.particles()?.values_revision += 1;
    Ok(None)
}

pub(super) fn install(vm: &mut Runtime, e: &Shared) {
    for (name, arity) in [
        ("GetEnabled", 1),
        ("SetEnabled", 2),
        ("GetSubEmittersCount", 1),
        ("AddSubEmitter", 4),
        ("RemoveSubEmitter", 2),
        ("RemoveSubEmitterObject", 2),
        ("GetSubEmitterSystem", 2),
        ("SetSubEmitterSystem", 3),
        ("GetSubEmitterType", 2),
        ("SetSubEmitterType", 3),
        ("GetSubEmitterProperties", 2),
        ("SetSubEmitterProperties", 3),
        ("GetSubEmitterEmitProbability", 2),
        ("SetSubEmitterEmitProbability", 3),
    ] {
        on(vm, e, API, &[name], arity, true, move |e, vm, a| {
            access(e, vm, name, false, a)
        });
        let injected = match name {
            "GetEnabled" => "get_enabled_Injected".to_owned(),
            "SetEnabled" => "set_enabled_Injected".to_owned(),
            "GetSubEmittersCount" => "get_subEmittersCount_Injected".to_owned(),
            name => format!("{name}_Injected"),
        };
        let arity = if name == "AddSubEmitter" { 5 } else { arity };
        on(vm, e, API, &[&injected], arity, true, move |e, vm, a| {
            access(e, vm, name, true, a)
        });
    }
}
