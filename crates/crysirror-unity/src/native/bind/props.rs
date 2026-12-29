// SPDX-License-Identifier: MPL-2.0
//! Built-in component properties stored in the component's serialized
//! fields. One table entry provides `get_x`/`set_x`, the 2017.4
//! `INTERNAL_get_x`/`INTERNAL_set_x` and 2018+ `get_x_Injected` forms.
pub(in crate::native::bind) mod mono6;
pub(in crate::native::bind) mod typed;
use super::on;
use crate::managed::{self, Fields};
use crate::native::{
    Engine, R, Shared, host, loader,
    math::{bool_arg, f32_arg},
    world::Kind,
};
use crate::PPtr;
use crysirror_dotnet::clr::{Runtime, Value};

#[derive(Clone, Copy)]
pub(crate) enum P {
    Float(f32),
    Int(i32),
    Bool(bool),
    /// `BitField { m_Bits }` (layer masks) read as an int.
    Mask(i32),
    Color([f32; 4]),
    Vec2([f32; 2]),
    Vec3([f32; 3]),
    Vec4([f32; 4]),
    Quat,
    Rect([f32; 4]),
    /// An engine object reference.
    Object,
}

impl P {
    /// The serialized form of the property's default.
    pub(crate) fn initial(self) -> managed::Value {
        use managed::Value as V;
        match self {
            P::Float(v) => V::Float(f64::from(v)),
            P::Int(v) => V::Int(i64::from(v)),
            P::Bool(v) => V::Bool(v),
            P::Mask(v) => V::Struct(Fields(vec![("m_Bits".into(), V::Int(i64::from(v as u32)))])),
            P::Color(v) | P::Vec4(v) | P::Rect(v) => V::Floats(v.to_vec()),
            P::Vec2(v) => V::Floats(v.to_vec()),
            P::Vec3(v) => V::Floats(v.to_vec()),
            P::Quat => V::Floats(vec![0., 0., 0., 1.]),
            P::Object => V::PPtr(PPtr::default()),
        }
    }
}

/// Runtime object references are stored with this file id and the instance
/// id as path id.
pub(crate) const INSTANCE_FILE: i32 = -7;

/// A field by dotted path; numeric segments index arrays.
pub(crate) fn field<'a>(f: &'a Fields, path: &str) -> Option<&'a managed::Value> {
    let mut parts = path.split('.');
    let mut v = f.get(parts.next()?)?;
    for p in parts {
        v = match v {
            managed::Value::Struct(s) => s.get(p)?,
            managed::Value::Array(items) => items.get(p.parse::<usize>().ok()?)?,
            _ => return None,
        };
    }
    Some(v)
}

pub(crate) fn set_field(f: &mut Fields, path: &str, v: managed::Value) {
    if f.set(path, v.clone()) {
        return;
    }
    let (head, rest) = path.split_once('.').map_or((path, None), |(h, r)| (h, Some(r)));
    match rest {
        None => f.0.push((head.to_owned(), v)),
        Some(rest) => {
            if !matches!(f.get(head), Some(managed::Value::Struct(_))) {
                f.0.retain(|(n, _)| n != head);
                f.0.push((head.to_owned(), managed::Value::Struct(Fields::default())));
            }
            if let Some((_, managed::Value::Struct(s))) = f.0.iter_mut().find(|(n, _)| n == head) {
                set_field(s, rest, v);
            }
        }
    }
}

pub(crate) fn num(v: Option<&managed::Value>) -> Option<f64> {
    match v? {
        managed::Value::Float(f) => Some(*f),
        managed::Value::Int(i) => Some(*i as f64),
        managed::Value::Bool(b) => Some(f64::from(u8::from(*b))),
        _ => None,
    }
}

pub(crate) fn floats(v: Option<&managed::Value>, n: usize) -> Option<Vec<f32>> {
    match v? {
        managed::Value::Floats(f) => Some(f.clone()),
        managed::Value::Struct(s) => {
            let vals: Vec<f32> = s.0.iter().filter_map(|(_, v)| num(Some(v)).map(|x| x as f32)).collect();
            (vals.len() >= n).then_some(vals)
        }
        _ => None,
    }
}

/// Component fields of a native component (and its source file).
pub(crate) fn component_fields(e: &Engine, id: i32) -> R<(Fields, Option<usize>)> {
    let w = e.world()?;
    let obj = w.obj(id)?;
    match &obj.kind {
        Kind::Component(c) => {
            // One-shot conversions consume an owned tree. Do not keep a
            // second expanded copy alive on a never-rendered prefab.
            let fields = match &obj.particle_source {
                Some(source) => source.owned_fields()?,
                None => c.fields.clone(),
            };
            Ok((fields, c.file))
        }
        Kind::Asset(a) => Ok((a.fields.clone().unwrap_or_default(), a.source.map(|s| s.file))),
        _ => Err(host("not a native component")),
    }
}

pub(crate) fn update_fields(e: &Engine, id: i32, f: impl FnOnce(&mut Fields)) -> R<()> {
    let mut w = e.world()?;
    let obj = w.obj_mut(id)?;
    match &mut obj.kind {
        Kind::Component(c) => {
            if let Some(source) = &obj.particle_source {
                c.fields = source.owned_fields()?;
                obj.particle_source = None;
            }
            f(&mut c.fields)
        }
        Kind::Asset(a) => f(a.fields.get_or_insert_with(Fields::default)),
        _ => return Err(host("not a native component")),
    }
    Ok(())
}

/// Borrow the serialized fields of a native component or asset (and its
/// source file) under the world lock, without copying them.
pub(crate) fn with_fields<T>(e: &Engine, id: i32, f: impl FnOnce(&Fields, Option<usize>) -> T) -> R<T> {
    static EMPTY: Fields = Fields(Vec::new());
    let w = e.world()?;
    let obj = w.obj(id)?;
    match &obj.kind {
        Kind::Component(c) => {
            let fields = match &obj.particle_source {
                Some(source) => source.fields()?,
                None => &c.fields,
            };
            Ok(f(fields, c.file))
        }
        Kind::Asset(a) => Ok(f(a.fields.as_ref().unwrap_or(&EMPTY), a.source.map(|s| s.file))),
        _ => Err(host("not a native component")),
    }
}

pub(crate) fn get_num(e: &Engine, id: i32, path: &str, default: f64) -> R<f64> {
    // Header reads such as playOnAwake, looping and simulationSpeed
    // do not require any of the nested particle modules.
    if !path.contains('.') {
        let w = e.world()?;
        if let Kind::Component(c) = &w.obj(id)?.kind {
            return Ok(num(c.fields.get(path)).unwrap_or(default));
        }
    }
    with_fields(e, id, |f, _| num(field(f, path)).unwrap_or(default))
}

pub(crate) fn get_floats(e: &Engine, id: i32, path: &str, default: &[f32]) -> R<Vec<f32>> {
    with_fields(e, id, |f, _| floats(field(f, path), default.len()).unwrap_or_else(|| default.to_vec()))
}

/// The engine object a reference property designates.
pub(crate) fn get_object(e: &Engine, vm: &mut Runtime, id: i32, path: &str) -> R<Value> {
    let (p, file) = with_fields(e, id, |f, file| (field(f, path).cloned(), file))?;
    let Some(managed::Value::PPtr(p)) = p else { return Ok(Value::Null) };
    resolve_pointer(e, vm, file, Some(p))
}

pub(crate) fn resolve_pointer(
    e: &Engine,
    vm: &mut Runtime,
    file: Option<usize>,
    ptr: Option<crate::PPtr>,
) -> R<Value> {
    match ptr.filter(|p| !p.is_null()) {
        Some(p) if p.file_id == INSTANCE_FILE => {
            Ok(e.world()?.wrapper_opt(Some(p.path_id as i32)))
        }
        Some(p) => match file {
            Some(file) => loader::load_pptr(e, vm, file, p),
            None => Ok(Value::Null),
        },
        _ => Ok(Value::Null),
    }
}

pub(crate) fn object_id(e: &Engine, vm: &mut Runtime, id: i32, path: &str) -> R<Option<i32>> {
    let v = get_object(e, vm, id, path)?;
    Ok(e.world()?.try_id(&v))
}

pub(crate) fn set_object(e: &Engine, id: i32, path: &str, v: &Value) -> R<()> {
    let target = e.world()?.try_id(v);
    let p = target.map_or(PPtr::default(), |t| PPtr { file_id: INSTANCE_FILE, path_id: i64::from(t) });
    update_fields(e, id, |f| set_field(f, path, managed::Value::PPtr(p)))
}

/// Register `(property, serialized path, kind)` for managed class `ty`.
pub(crate) fn table(vm: &mut Runtime, e: &Shared, ty: &'static str, rows: &[(&'static str, &'static str, P)]) {
    table_fields(vm, e, ty, rows, false);
}

pub(super) fn mono6_table(
    vm: &mut Runtime, e: &Shared, ty: &'static str, rows: &[(&'static str, &'static str, P)],
) {
    if typed::typed_property_profile(vm, e, ty) {
        table_fields(vm, e, ty, rows, true);
    }
}

fn table_fields(
    vm: &mut Runtime, e: &Shared, ty: &'static str, rows: &[(&'static str, &'static str, P)],
    only_injected: bool,
) {
    let typed_pair = (only_injected || matches!(ty, "UnityEngine.Camera" | "UnityEngine.AudioSource"))
        && typed::typed_property_profile(vm, e, ty);
    if let Ok(mut defaults) = e.property_defaults.lock() {
        defaults.entry(ty).or_default().extend(rows.iter().map(|&(_, path, kind)| (path, kind)));
    }
    for &(prop, path, kind) in rows {
        let getters = [format!("get_{prop}"), format!("INTERNAL_get_{prop}"), format!("get_{prop}_Injected")];
        let setters = [format!("set_{prop}"), format!("INTERNAL_set_{prop}"), format!("set_{prop}_Injected")];
        let get = getters.each_ref().map(String::as_str);
        let set = setters.each_ref().map(String::as_str);
        let byref = !matches!(kind, P::Float(_) | P::Int(_) | P::Bool(_) | P::Mask(_) | P::Object);
        let getter = move |e: &Engine, vm: &mut Runtime, a: &[Value]| -> R<Option<Value>> {
            let id = e.world()?.id(&a[0])?;
            let v = match kind {
                P::Float(d) => Value::F32(get_num(e, id, path, f64::from(d))? as f32),
                P::Int(d) => Value::I32(get_num(e, id, path, f64::from(d))? as i32),
                P::Bool(d) => Value::I32(i32::from(get_num(e, id, path, f64::from(u8::from(d)))? != 0.0)),
                P::Mask(d) => {
                    let (f, _) = component_fields(e, id)?;
                    let bits = match field(&f, path) {
                        Some(managed::Value::Struct(s)) => s.int("m_Bits").unwrap_or(i64::from(d)),
                        other => num(other).map_or(i64::from(d), |v| v as i64),
                    };
                    Value::I32(bits as u32 as i32)
                }
                P::Object => get_object(e, vm, id, path)?,
                P::Color(d) => e.layouts.make(vm, "UnityEngine.Color", &get_floats(e, id, path, &d)?)?,
                P::Vec2(d) => e.layouts.make(vm, "UnityEngine.Vector2", &get_floats(e, id, path, &d)?)?,
                P::Vec3(d) => e.layouts.make(vm, "UnityEngine.Vector3", &get_floats(e, id, path, &d)?)?,
                P::Vec4(d) => e.layouts.make(vm, "UnityEngine.Vector4", &get_floats(e, id, path, &d)?)?,
                P::Quat => e.layouts.make(vm, "UnityEngine.Quaternion", &get_floats(e, id, path, &[0.0, 0.0, 0.0, 1.0])?)?,
                P::Rect(d) => e.layouts.make(vm, "UnityEngine.Rect", &get_floats(e, id, path, &d)?)?,
            };
            if byref && a.len() > 1 {
                crate::native::math::put(vm, &a[1], v)?;
                return Ok(None);
            }
            Ok(Some(v))
        };
        let setter = move |e: &Engine, vm: &mut Runtime, a: &[Value]| -> R<Option<Value>> {
            let id = e.world()?.id(&a[0])?;
            let mv = match kind {
                P::Float(_) => managed::Value::Float(f64::from(f32_arg(&a[1])?)),
                P::Int(_) => managed::Value::Int(i64::from(a[1].as_i32()?)),
                P::Bool(_) => managed::Value::Bool(bool_arg(&a[1])?),
                P::Mask(_) => managed::Value::Struct(Fields(vec![("m_Bits".into(), managed::Value::Int(i64::from(a[1].as_i32()? as u32)))])),
                P::Object => return set_object(e, id, path, &a[1]).map(|_| None),
                P::Color(_) => managed::Value::Floats(e.layouts.read(vm, "UnityEngine.Color", &a[1])?),
                P::Vec2(_) => managed::Value::Floats(e.layouts.read(vm, "UnityEngine.Vector2", &a[1])?),
                P::Vec3(_) => managed::Value::Floats(e.layouts.read(vm, "UnityEngine.Vector3", &a[1])?),
                P::Vec4(_) => managed::Value::Floats(e.layouts.read(vm, "UnityEngine.Vector4", &a[1])?),
                P::Quat => managed::Value::Floats(e.layouts.read(vm, "UnityEngine.Quaternion", &a[1])?),
                P::Rect(_) => managed::Value::Floats(e.layouts.read(vm, "UnityEngine.Rect", &a[1])?),
            };
            update_fields(e, id, |f| set_field(f, path, mv))?;
            Ok(None)
        };
        if typed_pair {
            typed::bind_property(vm, e, ty, prop, kind, getter, setter);
        }
        if only_injected {
            continue;
        }
        if byref {
            on(vm, e, ty, &get[1..], 1, false, getter);
            on(vm, e, ty, &set[1..], 1, false, setter);
            on(vm, e, ty, &get[..1], 0, false, getter);
        } else {
            on(vm, e, ty, &get[..1], 0, false, getter);
            on(vm, e, ty, &set[..1], 1, false, setter);
        }
    }
}
