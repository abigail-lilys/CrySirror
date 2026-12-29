// SPDX-License-Identifier: MPL-2.0
//! `JsonUtility`: JSON in Unity's serializer rules (public or
//! `[SerializeField]` fields, `[Serializable]` nested types, arrays/lists,
//! engine objects as `{"instanceID": n}`).
use super::on;
use crate::managed;
use crate::native::{
    Engine, R, Shared, host,
    math::bool_arg,
    serial::{self, Context},
    text,
};
use crysirror_dotnet::clr::{ObjectRef, Runtime, TypeHandle, Value, value::{ManagedByRef, ObjectData}};
use serde_json::{Map, Number, Value as Json};

fn to_fields(j: &Json) -> managed::Value {
    match j {
        Json::Null => managed::Value::Struct(managed::Fields::default()),
        Json::Bool(b) => managed::Value::Bool(*b),
        Json::Number(n) => match n.as_i64() {
            Some(i) => managed::Value::Int(i),
            None => managed::Value::Float(n.as_f64().unwrap_or(0.0)),
        },
        Json::String(s) => managed::Value::String(s.clone()),
        Json::Array(a) => managed::Value::Array(a.iter().map(to_fields).collect()),
        Json::Object(o) => {
            if let (Some(Json::Number(id)), 1) = (o.get("instanceID"), o.len()) {
                return managed::Value::PPtr(crate::PPtr { file_id: 0, path_id: id.as_i64().unwrap_or(0) });
            }
            managed::Value::Struct(managed::Fields(o.iter().map(|(k, v)| (k.clone(), to_fields(v))).collect()))
        }
    }
}

fn parse(json: &str) -> R<managed::Fields> {
    let j: Json = serde_json::from_str(json)
        .map_err(|e| crysirror_dotnet::clr::Error::Managed { type_name: "System.ArgumentException".into(), message: format!("JSON parse error: {e}"), stack_trace: Vec::new() })?;
    match to_fields(&j) {
        managed::Value::Struct(f) => Ok(f),
        _ => Ok(managed::Fields::default()),
    }
}

// Unity serializes the native payload of these inline classes. Their
// managed field list contains only a non-serializable handle. Emitting {}
// discards every key when scripts clone a profile via ToJson/FromJson.
fn inline_class(name: &str) -> bool {
    matches!(name, "UnityEngine.AnimationCurve" | "UnityEngine.Gradient" | "UnityEngine.RectOffset")
}

fn inline_json(value: super::values::NativeValue) -> R<Json> {
    use super::values::NativeValue;
    use serde_json::json;
    Ok(match value {
        NativeValue::Curve(c) => {
            let slope = |x: f32| {
                if x == f32::INFINITY {
                    json!("Infinity")
                } else if x == f32::NEG_INFINITY {
                    json!("-Infinity")
                } else {
                    json!(x)
                }
            };
            let keys: Vec<_> = c.keys.iter().map(|k| json!({
                "time": k.time, "value": k.value,
                "inSlope": slope(k.in_tangent), "outSlope": slope(k.out_tangent),
                "weightedMode": k.mode, "inWeight": k.in_weight, "outWeight": k.out_weight,
            })).collect();
            json!({
                "m_Curve": keys, "m_PreInfinity": c.pre, "m_PostInfinity": c.post,
                "m_RotationOrder": c.rotation_order,
            })
        }
        NativeValue::Gradient(g) => {
            let mut map = Map::new();
            for (name, v) in super::lines::gradient_fields(&g).0 {
                let channel = match v {
                    managed::Value::Int(i) => json!(i),
                    managed::Value::Floats(c) if c.len() == 4 => {
                        json!({"r": c[0], "g": c[1], "b": c[2], "a": c[3]})
                    }
                    _ => return Err(host("invalid gradient payload")),
                };
                map.insert(name, channel);
            }
            Json::Object(map)
        }
        NativeValue::Offset([left, right, top, bottom]) => json!({
            "m_Left": left, "m_Right": right, "m_Top": top, "m_Bottom": bottom,
        }),
        _ => return Err(host("invalid inline JSON object")),
    })
}

fn from_json(e: &Engine, vm: &mut Runtime, json: &str, target: Option<ObjectRef>, ty: Option<TypeHandle>) -> R<Option<Value>> {
    let fields = parse(json)?;
    let (obj, ty) = match (target, ty) {
        (Some(o), _) => (o, vm.runtime_type(&Value::Object(o))?),
        (None, Some(t)) => {
            if vm.value_type_handle(&t)? {
                let v = serial::convert(e, vm, &t, &managed::Value::Struct(fields), Context::Instances, 0)?;
                let v = v.unwrap_or(vm.default_value(&t)?);
                return Ok(Some(vm.box_value(v, &t)?));
            }
            (serial::construct(e, vm, &t)?, t)
        }
        (None, None) => return Err(host("JsonUtility without a type")),
    };
    if e.derives(vm, &ty, "UnityEngine.Object")? && !e.derives(vm, &ty, "UnityEngine.MonoBehaviour")? && !e.derives(vm, &ty, "UnityEngine.ScriptableObject")? {
        return Err(host("JsonUtility supports plain classes, MonoBehaviour and ScriptableObject"));
    }
    let name = vm.type_name(&ty)?;
    if inline_class(&name) {
        super::values::restore_native(e, vm, &name, obj, &fields)?;
    } else {
        serial::restore(e, vm, obj, &ty, &fields, Context::Instances, 0)?;
    }
    Ok(Some(Value::Object(obj)))
}

fn json_value(e: &Engine, vm: &mut Runtime, v: &Value, ty: &TypeHandle, depth: usize) -> R<Json> {
    if depth > 10 {
        return Ok(Json::Null);
    }
    let name = vm.type_name(ty)?;
    let num = |f: f64| Number::from_f64(f).map_or(Json::Null, Json::Number);
    Ok(match (name.as_str(), v) {
        ("System.Boolean", Value::I32(b)) => Json::Bool(*b != 0),
        ("System.Single", Value::F32(f)) => num(f64::from(*f)),
        ("System.Double", Value::F64(f)) => num(*f),
        ("System.UInt32", Value::I32(i)) => Json::from(*i as u32),
        ("System.UInt64", Value::I64(i)) => Json::from(*i as u64),
        (_, Value::I32(i)) => Json::from(*i),
        (_, Value::I64(i)) => Json::from(*i),
        (_, Value::F32(f)) => num(f64::from(*f)),
        (_, Value::F64(f)) => num(*f),
        (_, Value::Null) => if name == "System.String" { Json::String(String::new()) } else { Json::Null },
        (_, Value::Struct(s)) => {
            let mut m = Map::new();
            let fields = vm.instance_fields(ty)?;
            for f in fields {
                let fname = vm.assembly(f.assembly)?.field(f.token)?.name.clone();
                let fty = vm.field_type(&f)?;
                let inner = s.fields.get(&f).cloned().unwrap_or(Value::Null);
                m.insert(fname, json_value(e, vm, &inner, &fty, depth + 1)?);
            }
            Json::Object(m)
        }
        (_, Value::Object(o)) => {
            if let Some(id) = e.world()?.by_wrapper.get(o).copied() {
                return Ok(serde_json::json!({ "instanceID": id }));
            }
            match vm.heap.get(*o)?.clone() {
                ObjectData::String(s) => Json::String(String::from_utf16_lossy(&s)),
                ObjectData::Array { element_type, elements, .. } => {
                    let mut out = Vec::new();
                    for x in elements.iter() {
                        out.push(json_value(e, vm, &x, &element_type, depth + 1)?);
                    }
                    Json::Array(out)
                }
                ObjectData::Instance { ty: actual, .. } if actual.is_builtin() && vm.type_name(&actual)?.starts_with("System.Collections.Generic.List") => {
                    let element = actual.generic_args.first().cloned().ok_or_else(|| host("List<T>"))?;
                    let mut out = Vec::new();
                    for x in vm.list_values(*o)? {
                        out.push(json_value(e, vm, &x, &element, depth + 1)?);
                    }
                    Json::Array(out)
                }
                ObjectData::Instance { ty: actual, .. } if !actual.is_builtin() => object_json(e, vm, *o, &actual, depth + 1)?,
                _ => Json::Null,
            }
        }
        _ => Json::Null,
    })
}

fn object_json(e: &Engine, vm: &mut Runtime, o: ObjectRef, ty: &TypeHandle, depth: usize) -> R<Json> {
    if inline_class(&vm.type_name(ty)?) {
        let ptr = super::values::ptr(vm, &Value::Object(o))?;
        return inline_json(e.native_get(ptr)?);
    }
    let mut m = Map::new();
    for f in crysirror_dotnet::clr::unity::serialized_field_handles(vm, ty)? {
        let name = vm.assembly(f.assembly)?.field(f.token)?.name.clone();
        let fty = vm.field_type(&f)?;
        let v = vm.read_byref(&ManagedByRef::Field { object: o, field: f.into() })?;
        m.insert(name, json_value(e, vm, &v, &fty, depth)?);
    }
    Ok(Json::Object(m))
}

fn to_json(e: &Engine, vm: &mut Runtime, v: &Value, pretty: bool) -> R<Option<Value>> {
    let s = match v {
        Value::Null => String::new(),
        Value::Object(o) => {
            let inner = match vm.heap.get(*o)? {
                ObjectData::Boxed { value, ty } => Some((value.clone(), ty.clone())),
                _ => None,
            };
            let j = match inner {
                Some((value, ty)) => json_value(e, vm, &value, &ty, 0)?,
                None => {
                    let ty = vm.runtime_type(v)?;
                    object_json(e, vm, *o, &ty, 0)?
                }
            };
            if pretty { serde_json::to_string_pretty(&j) } else { serde_json::to_string(&j) }.map_err(|e| host(e.to_string()))?
        }
        _ => String::new(),
    };
    e.string(vm, &s)
}

pub(crate) fn install(vm: &mut Runtime, e: &Shared) {
    const J: &str = "UnityEngine.JsonUtility";
    on(vm, e, J, &["FromJson"], 2, true, |e, vm, a| {
        let json = text(vm, &a[0])?;
        let ty = vm.type_of_object(&a[1])?;
        from_json(e, vm, &json, None, ty)
    });
    on(vm, e, J, &["FromJsonInternal"], 3, true, |e, vm, a| {
        let json = text(vm, &a[0])?;
        let target = match &a[1] {
            Value::Object(o) => Some(*o),
            _ => None,
        };
        let ty = vm.type_of_object(&a[2])?;
        from_json(e, vm, &json, target, ty)
    });
    on(vm, e, J, &["FromJsonOverwrite"], 2, true, |e, vm, a| {
        let json = text(vm, &a[0])?;
        from_json(e, vm, &json, Some(a[1].as_object()?), None)?;
        Ok(None)
    });
    on(vm, e, J, &["ToJson", "ToJsonInternal"], 2, true, |e, vm, a| to_json(e, vm, &a[0], bool_arg(&a[1])?));
    on(vm, e, J, &["ToJson"], 1, true, |e, vm, a| to_json(e, vm, &a[0], false));
}
