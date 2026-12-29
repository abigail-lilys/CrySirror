// SPDX-License-Identifier: MPL-2.0
//! Unity value types (`Vector3`, `Quaternion`, `Color`, `Rect`, `Matrix4x4`,
//! …) exchanged with internal calls. Layouts come from the loaded UnityEngine
//! assemblies: instance fields in declaration order.
use crysirror_dotnet::clr::{
    Error, Runtime, TypeHandle, Value,
    value::{FieldHandle, ManagedByRef, StructValue},
};
use glam::{Mat4, Quat, Vec2, Vec3, Vec4};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};

pub(crate) type R<T> = Result<T, Error>;

#[derive(Clone)]
pub(crate) struct Layout {
    pub ty: TypeHandle,
    pub fields: Vec<FieldHandle>,
}

#[derive(Default)]
pub(crate) struct Layouts(Mutex<HashMap<String, Arc<NumericLayout>>>);

struct NumericLayout {
    layout: Layout,
    components: Vec<Component>,
    packed: Option<FieldHandle>,
}

enum Component {
    Float,
    Double,
    Long,
    Int,
    /// A nested numeric struct (`Bounds.m_Center`) and its component count.
    Nested(String, usize),
}

pub(crate) fn host(message: impl Into<String>) -> Error {
    Error::Host(message.into())
}

/// Structs of plain numbers that other Unity structs embed.
const NUMERIC_STRUCTS: [&str; 8] = [
    "UnityEngine.RefreshRate",
    "UnityEngine.Vector2",
    "UnityEngine.Vector3",
    "UnityEngine.Vector4",
    "UnityEngine.Quaternion",
    "UnityEngine.Color",
    "UnityEngine.Vector2Int",
    "UnityEngine.Vector3Int",
];

impl NumericLayout {
    fn width(&self) -> usize {
        self.components.iter().map(|c| if let Component::Nested(_, n) = c { *n } else { 1 }).sum()
    }
}

impl Layouts {
    pub fn get(&self, vm: &mut Runtime, name: &str) -> R<Layout> {
        Ok(self.shared(vm, name)?.layout.clone())
    }

    fn shared(&self, vm: &mut Runtime, name: &str) -> R<Arc<NumericLayout>> {
        if let Some(l) = self.0.lock().map_err(|_| host("layout lock"))?.get(name) {
            return Ok(l.clone());
        }
        let ty = crate::player_resources::managed_type(vm, name, None)
            .map_err(|e| host(format!("{e:#}")))?;
        let mut fields = match vm.instance_fields(&ty) {
            Ok(fields) => fields,
            Err(err) => {
                // Some older Mono reference sets omit mscorlib. ValueType
                // contributes no payload fields, so the TypeDef suffices for
                // non-generic structs that extend it directly.
                let a = vm.assembly(ty.assembly)?;
                let def = a.type_def(ty.token)?;
                if !ty.generic_args.is_empty() || def.extends.and_then(|t| a.type_name(t).ok()).as_deref() != Some("System.ValueType") {
                    return Err(err);
                }
                let mut fields = Vec::new();
                for &token in &def.fields {
                    if a.field(token)?.flags & 0x10 == 0 {
                        fields.push(FieldHandle::new(ty.assembly, token, ty.clone()));
                    }
                }
                fields
            }
        };
        let mut packed = None;
        // Color32's explicit layout overlays `rgba` on r, g, b, a.
        if name == "UnityEngine.Color32" {
            let mut named = Vec::new();
            for f in &fields {
                named.push((vm.assembly(f.assembly)?.field(f.token)?.name.clone(), f.clone()));
            }
            packed = named.iter().find(|(n, _)| n == "rgba").map(|(_, f)| f.clone());
            fields = ["r", "g", "b", "a"]
                .iter()
                .filter_map(|n| named.iter().find(|(m, _)| m == n).map(|(_, f)| f.clone()))
                .collect();
        }
        let mut components = Vec::with_capacity(fields.len());
        for f in &fields {
            use crysirror_dotnet::clr::metadata::TypeSig;
            let nested = match &vm.assembly(f.assembly)?.field(f.token)?.ty {
                TypeSig::R4 => Err(Component::Float),
                TypeSig::R8 => Err(Component::Double),
                TypeSig::I8 | TypeSig::U8 => Err(Component::Long),
                TypeSig::ValueType(token) => Ok(vm.assembly(f.assembly)?.type_name(*token)?),
                _ => Err(Component::Int),
            };
            components.push(match nested {
                Err(plain) => plain,
                Ok(inner) if NUMERIC_STRUCTS.contains(&inner.as_str()) => {
                    let width = self.shared(vm, &inner)?.width();
                    Component::Nested(inner, width)
                }
                Ok(_) => Component::Int,
            });
        }
        let layout = Arc::new(NumericLayout { layout: Layout { ty, fields }, components, packed });
        self.0
            .lock()
            .map_err(|_| host("layout lock"))?
            .insert(name.to_owned(), layout.clone());
        Ok(layout)
    }

    /// Components of a struct value (or a byref to one), as numbers.
    pub fn read(&self, vm: &mut Runtime, name: &str, value: &Value) -> R<Vec<f32>> {
        let cached = self.shared(vm, name)?;
        let layout = &cached.layout;
        let owned;
        let value = match value {
            Value::ByRef(r) => {
                owned = vm.read_byref(r)?;
                &owned
            }
            other => other,
        };
        let s = match value {
            Value::Struct(s) => s,
            Value::Null => return Err(host(format!("null {name}"))),
            other => return Err(host(format!("expected {name}, got {}", other.kind()))),
        };
        let mut out = Vec::with_capacity(cached.components.len());
        for (f, kind) in layout.fields.iter().zip(&cached.components) {
            out.push(match (s.fields.get(f), kind) {
                (Some(inner), Component::Nested(name, _)) => {
                    out.extend(self.read(vm, name, inner)?);
                    continue;
                }
                (None, Component::Nested(_, width)) => {
                    out.resize(out.len() + width, 0.0);
                    continue;
                }
                (Some(Value::F32(v)), _) => *v,
                (Some(Value::F64(v)), _) => *v as f32,
                (Some(Value::I32(v)), _) => *v as f32,
                (Some(Value::I64(v)), _) => *v as f32,
                (None, _) => 0.0,
                (Some(other), _) => return Err(host(format!("{name} component {}", other.kind()))),
            });
        }
        Ok(out)
    }

    /// A struct value from numeric components; integer fields round.
    pub fn make(&self, vm: &mut Runtime, name: &str, values: &[f32]) -> R<Value> {
        let cached = self.shared(vm, name)?;
        let layout = &cached.layout;
        let mut s = match vm.default_value(&layout.ty)? {
            Value::Struct(s) => s,
            _ => Box::new(StructValue::new(layout.ty.clone())),
        };
        if let Some(f) = &cached.packed {
            let packed = values.iter().take(4).enumerate().fold(0u32, |acc, (i, v)| acc | (u32::from(v.round().clamp(0.0, 255.0) as u8) << (8 * i)));
            s.fields.insert(f.clone(), Value::I32(packed as i32));
        }
        let mut at = 0;
        for (f, kind) in layout.fields.iter().zip(&cached.components) {
            let Some(v) = values.get(at) else { break };
            at += 1;
            let value = match kind {
                Component::Nested(inner, width) => {
                    let end = (at - 1 + width).min(values.len());
                    let part = self.make(vm, inner, &values[at - 1..end])?;
                    at = end;
                    part
                }
                Component::Float => Value::F32(*v),
                Component::Double => Value::F64(f64::from(*v)),
                Component::Long => Value::I64(*v as i64),
                Component::Int => Value::I32(v.round() as i32),
            };
            if let Some(slot) = s.fields.get_mut(f) {
                *slot = value;
            } else {
                s.fields.insert(f.clone(), value);
            }
        }
        Ok(Value::Struct(s))
    }

    pub fn write(&self, vm: &mut Runtime, name: &str, out: &Value, values: &[f32]) -> R<()> {
        let v = self.make(vm, name, values)?;
        match out {
            Value::ByRef(r) => vm.write_byref(r, v),
            _ => Err(host(format!("{name} output requires a byref"))),
        }
    }

    pub fn vec2(&self, vm: &mut Runtime, v: &Value) -> R<Vec2> {
        let c = self.read(vm, "UnityEngine.Vector2", v)?;
        Ok(Vec2::new(c[0], c[1]))
    }
    pub fn vec3(&self, vm: &mut Runtime, v: &Value) -> R<Vec3> {
        let c = self.read(vm, "UnityEngine.Vector3", v)?;
        Ok(Vec3::new(c[0], c[1], c[2]))
    }
    pub fn vec4(&self, vm: &mut Runtime, v: &Value) -> R<Vec4> {
        let c = self.read(vm, "UnityEngine.Vector4", v)?;
        Ok(Vec4::new(c[0], c[1], c[2], c[3]))
    }
    pub fn quat(&self, vm: &mut Runtime, v: &Value) -> R<Quat> {
        let c = self.read(vm, "UnityEngine.Quaternion", v)?;
        Ok(Quat::from_xyzw(c[0], c[1], c[2], c[3]))
    }
    pub fn color(&self, vm: &mut Runtime, v: &Value) -> R<[f32; 4]> {
        let c = self.read(vm, "UnityEngine.Color", v)?;
        Ok([c[0], c[1], c[2], c[3]])
    }
    /// `Rect` as x, y, width, height.
    pub fn rect(&self, vm: &mut Runtime, v: &Value) -> R<[f32; 4]> {
        let c = self.read(vm, "UnityEngine.Rect", v)?;
        Ok([c[0], c[1], c[2], c[3]])
    }
    pub fn mat4(&self, vm: &mut Runtime, v: &Value) -> R<Mat4> {
        let c = self.read(vm, "UnityEngine.Matrix4x4", v)?;
        // Fields are declared m00, m10, m20, m30, m01, …: column-major.
        Ok(Mat4::from_cols_slice(&c[..16]))
    }

    pub fn put_vec2(&self, vm: &mut Runtime, out: &Value, v: Vec2) -> R<()> {
        self.write(vm, "UnityEngine.Vector2", out, &v.to_array())
    }
    pub fn put_vec3(&self, vm: &mut Runtime, out: &Value, v: Vec3) -> R<()> {
        self.write(vm, "UnityEngine.Vector3", out, &v.to_array())
    }
    pub fn put_vec4(&self, vm: &mut Runtime, out: &Value, v: Vec4) -> R<()> {
        self.write(vm, "UnityEngine.Vector4", out, &v.to_array())
    }
    pub fn put_quat(&self, vm: &mut Runtime, out: &Value, q: Quat) -> R<()> {
        self.write(vm, "UnityEngine.Quaternion", out, &q.to_array())
    }
    pub fn put_color(&self, vm: &mut Runtime, out: &Value, c: [f32; 4]) -> R<()> {
        self.write(vm, "UnityEngine.Color", out, &c)
    }
    pub fn put_rect(&self, vm: &mut Runtime, out: &Value, r: [f32; 4]) -> R<()> {
        self.write(vm, "UnityEngine.Rect", out, &r)
    }
    pub fn put_mat4(&self, vm: &mut Runtime, out: &Value, m: Mat4) -> R<()> {
        self.write(vm, "UnityEngine.Matrix4x4", out, &m.to_cols_array())
    }
    pub fn new_vec3(&self, vm: &mut Runtime, v: Vec3) -> R<Value> {
        self.make(vm, "UnityEngine.Vector3", &v.to_array())
    }
    pub fn new_vec2(&self, vm: &mut Runtime, v: Vec2) -> R<Value> {
        self.make(vm, "UnityEngine.Vector2", &v.to_array())
    }
    pub fn new_quat(&self, vm: &mut Runtime, q: Quat) -> R<Value> {
        self.make(vm, "UnityEngine.Quaternion", &q.to_array())
    }
    pub fn new_color(&self, vm: &mut Runtime, c: [f32; 4]) -> R<Value> {
        self.make(vm, "UnityEngine.Color", &c)
    }
    pub fn new_mat4(&self, vm: &mut Runtime, m: Mat4) -> R<Value> {
        self.make(vm, "UnityEngine.Matrix4x4", &m.to_cols_array())
    }
    pub fn new_rect(&self, vm: &mut Runtime, r: [f32; 4]) -> R<Value> {
        self.make(vm, "UnityEngine.Rect", &r)
    }
}

/// Write a scalar through an `out`/`ref` argument.
pub(crate) fn put(vm: &mut Runtime, out: &Value, v: Value) -> R<()> {
    match out {
        Value::ByRef(r) => vm.write_byref(r, v),
        _ => Err(host("scalar output requires a byref")),
    }
}

pub(crate) fn f32_arg(v: &Value) -> R<f32> {
    match v {
        Value::F32(f) => Ok(*f),
        Value::F64(f) => Ok(*f as f32),
        Value::I32(i) => Ok(*i as f32),
        other => Err(host(format!("expected float32, got {}", other.kind()))),
    }
}

pub(crate) fn bool_arg(v: &Value) -> R<bool> {
    Ok(v.as_i32()? != 0)
}

pub(crate) fn boolean(b: bool) -> Option<Value> {
    Some(Value::I32(i32::from(b)))
}

/// Deref a byref argument to its value (other values pass through).
pub(crate) fn deref(vm: &Runtime, v: &Value) -> R<Value> {
    match v {
        Value::ByRef(r) => vm.read_byref(r),
        other => Ok(other.clone()),
    }
}

pub(crate) fn byref(v: &Value) -> R<&ManagedByRef> {
    match v {
        Value::ByRef(r) => Ok(r),
        _ => Err(host("expected a byref argument")),
    }
}
