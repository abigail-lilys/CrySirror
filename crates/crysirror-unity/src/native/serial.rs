// SPDX-License-Identifier: MPL-2.0
//! Unity's managed field deserialization: serialized `Fields` (decoded under
//! a type tree) restored onto guest objects by field name. Object references
//! resolve through the loader in the context of the source file.
use super::{Engine, R, host, loader};
use crate::{PPtr, managed};
use crysirror_dotnet::clr::{
    ObjectRef, Runtime, TypeHandle, Value,
    value::{FieldHandle, ManagedByRef, ObjectData, StructValue},
};
use std::collections::HashMap;

const MAX_DEPTH: usize = 12;

/// Where object references of the data being restored point.
#[derive(Clone, Copy)]
pub(crate) enum Context {
    /// A serialized file (index in `Files`).
    File(usize),
    /// Instantiation: references are already instance ids (`path_id`).
    Instances,
}

pub(crate) fn field_map(vm: &mut Runtime, ty: &TypeHandle) -> R<HashMap<String, FieldHandle>> {
    let mut map = HashMap::new();
    for f in vm.instance_fields(ty)? {
        let name = vm.assembly(f.assembly)?.field(f.token)?.name.clone();
        map.insert(name, f);
    }
    Ok(map)
}

/// An inline serializable object may be constructed with an owner that
/// Unity never writes to the stream (e.g. a plain interface field). Restore
/// the constructor's instance in place only when its backlink proves it
/// belongs to this target. Do not mutate shared defaults or engine objects.
pub(super) fn owned_inline(
    engine: &Engine, vm: &Runtime, parent: ObjectRef, field: &FieldHandle, ty: &TypeHandle,
) -> R<Option<ObjectRef>> {
    if ty.is_builtin() || ty.token >> 24 != 2 {
        return Ok(None);
    }
    let ObjectData::Instance { fields, .. } = vm.heap.get(parent)? else { return Ok(None) };
    let Some(Value::Object(child)) = fields.get(field) else { return Ok(None) };
    let ObjectData::Instance { ty: actual, fields, .. } = vm.heap.get(*child)? else { return Ok(None) };
    if *child == parent || actual != ty
        || !fields.values().any(|v| matches!(v, Value::Object(o) if *o == parent))
        || vm.assembly(ty.assembly)?.type_def(ty.token)?.flags & 0x2000 == 0
        || vm.assembly(field.assembly)?.has_custom_attribute(field.token, "UnityEngine.SerializeReference")?
        || engine.world()?.by_wrapper.contains_key(child)
    {
        return Ok(None);
    }
    Ok(Some(*child))
}

thread_local! {
    /// The `[SerializeReference]` instances of the objects being restored,
    /// innermost last.
    static REFERENCES: std::cell::RefCell<Vec<HashMap<i64, ObjectRef>>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// Keeps one object's reference table current until it is restored.
struct References;

impl Drop for References {
    fn drop(&mut self) {
        REFERENCES.with_borrow_mut(|stack| stack.pop());
    }
}

impl References {
    /// Create every instance of the object's `references` registry, then
    /// fill them: references may be shared and form cycles.
    fn restore(engine: &Engine, vm: &mut Runtime, owner: ObjectRef, fields: &managed::Fields, cx: Context, depth: usize) -> R<Option<Self>> {
        let Some(entries) = fields.fields("references").and_then(|r| r.array("RefIds")) else { return Ok(None) };
        let mut table = HashMap::new();
        let mut filled = Vec::new();
        for entry in entries {
            let managed::Value::Struct(entry) = entry else { continue };
            let (Some(rid), Some(class), Some(assembly)) = (entry.int("rid"), entry.string("class"), entry.string("assembly")) else { continue };
            if class.is_empty() {
                continue; // the null reference
            }
            let class = class.replace('/', "+");
            let module = vm.assemblies().find(|(_, a)| a.name == assembly).map(|(id, _)| id)
                .ok_or_else(|| host(format!("SerializeReference assembly {assembly}")))?;
            let ty = vm.find_type(module, &class)?;
            let object = construct(engine, vm, &ty)?;
            table.insert(rid, object);
            if let Some(data) = entry.fields("data") {
                filled.push((object, ty, data));
            }
        }
        // Publish the same identities used by the inline field converter
        // before callbacks can query their serialization host.
        if super::bind::managed_references::enabled(vm) {
            let mut w = engine.world()?;
            if let Some(&id) = w.by_wrapper.get(&owner) {
                w.managed_references.insert(id, table.iter().filter(|(rid, _)| **rid >= 0).map(|(&rid, &o)| (rid, o)).collect());
            }
        }
        REFERENCES.with_borrow_mut(|stack| stack.push(table));
        let guard = Self;
        for (object, ty, data) in filled {
            restore(engine, vm, object, &ty, data, cx, depth + 1)?;
            after_deserialize(engine, vm, object, &ty)?;
        }
        Ok(Some(guard))
    }
}

/// Restore `fields` onto instance `obj` of `ty`. Names with no managed
/// field (engine header fields, removed members) are ignored, as Unity does.
pub(crate) fn restore(
    engine: &Engine,
    vm: &mut Runtime,
    obj: ObjectRef,
    ty: &TypeHandle,
    fields: &managed::Fields,
    cx: Context,
    depth: usize,
) -> R<()> {
    if depth > MAX_DEPTH {
        return Ok(());
    }
    let _references = References::restore(engine, vm, obj, fields, cx, depth)?;
    // A missing conversion must not erase a value supplied by the guest
    // constructor. Record only writes that actually took place.
    #[cfg(feature = "il2cpp-guest")]
    let mut published = crate::player_il2cpp::restore_targets(engine);
    let map = field_map(vm, ty)?;
    for (name, value) in &fields.0 {
        let Some(field) = map.get(name) else { continue };
        let target = vm.field_type(field)?;
        if let managed::Value::Struct(data) = value
            && let Some(child) = owned_inline(engine, vm, obj, field, &target)?
        {
            restore(engine, vm, child, &target, data, cx, depth + 1)?;
            after_deserialize(engine, vm, child, &target)?;
            #[cfg(feature = "il2cpp-guest")]
            if let Some(handles) = &mut published { handles.push(field.clone()); }
            continue;
        }
        let v = convert(engine, vm, &target, value, cx, depth + 1)
            .map_err(|e| host(format!("field {}.{name}: {e}", vm.type_name(ty).unwrap_or_default())))?;
        if let Some(v) = v {
            vm.write_byref(&ManagedByRef::Field { object: obj, field: field.clone().into() }, v)?;
            #[cfg(feature = "il2cpp-guest")]
            if let Some(handles) = &mut published { handles.push(field.clone()); }
        }
    }
    #[cfg(feature = "il2cpp-guest")]
    if let Some(handles) = published {
        crate::player_il2cpp::publish_restore(engine, vm, obj, &handles)?;
    }
    Ok(())
}

fn restore_struct(
    engine: &Engine,
    vm: &mut Runtime,
    ty: &TypeHandle,
    fields: &managed::Fields,
    cx: Context,
    depth: usize,
) -> R<Value> {
    let _scope = engine.scope();
    let mut value = match vm.default_value(ty)? {
        Value::Struct(s) => s,
        _ => Box::new(StructValue::new(ty.clone())),
    };
    let map = field_map(vm, ty)?;
    for (name, v) in &fields.0 {
        let Some(field) = map.get(name) else { continue };
        let target = vm.field_type(field)?;
        if let Some(v) = convert(engine, vm, &target, v, cx, depth + 1)? {
            value.fields.insert(field.clone(), v);
        }
    }
    Ok(Value::Struct(value))
}

fn int(v: &managed::Value) -> R<i64> {
    match v {
        managed::Value::Int(i) => Ok(*i),
        managed::Value::Bool(b) => Ok(i64::from(*b)),
        managed::Value::Float(f) => Ok(*f as i64),
        other => Err(host(format!("expected an integer, got {other:?}"))),
    }
}

fn float(v: &managed::Value) -> R<f64> {
    match v {
        managed::Value::Float(f) => Ok(*f),
        managed::Value::Int(i) => Ok(*i as f64),
        other => Err(host(format!("expected a float, got {other:?}"))),
    }
}

fn floats(v: &managed::Value) -> Option<Vec<f32>> {
    match v {
        managed::Value::Floats(f) => Some(f.clone()),
        managed::Value::Struct(s) => s
            .0
            .iter()
            .map(|(_, v)| match v {
                managed::Value::Float(f) => Some(*f as f32),
                managed::Value::Int(i) => Some(*i as f32),
                _ => None,
            })
            .collect(),
        _ => None,
    }
}

// Borrow the serialized tree. Expanding every byte to a managed::Value
// before conversion used to duplicate the largest fields of a prefab.
fn payload(mut v: &managed::Value) -> &managed::Value {
    while let managed::Value::Struct(s) = v {
        if s.0.len() != 1 { break }
        v = &s.0[0].1;
    }
    v
}

fn convert_items(
    engine: &Engine, vm: &mut Runtime, element: &TypeHandle,
    v: &managed::Value, cx: Context, depth: usize,
) -> R<Vec<Value>> {
    let v = payload(v);
    let len = match v {
        managed::Value::Array(a) => a.len(),
        managed::Value::Bytes(b) => b.len(),
        managed::Value::Floats(f) => f.len(),
        _ => return Err(host("expected a serialized array")),
    };
    let mut out = Vec::new();
    out.try_reserve_exact(len).map_err(|_| host("serialized array allocation"))?;
    let mut push = |item: &managed::Value| -> R<()> {
        let value = match convert(engine, vm, element, item, cx, depth + 1)? {
            Some(value) => value,
            None => vm.default_value(element)?,
        };
        out.push(value);
        Ok(())
    };
    match v {
        managed::Value::Array(a) => for x in a { push(x)?; },
        managed::Value::Bytes(b) => for &x in b { push(&managed::Value::Int(i64::from(x)))?; },
        managed::Value::Floats(f) => for &x in f { push(&managed::Value::Float(f64::from(x)))?; },
        _ => unreachable!(),
    }
    Ok(out)
}

/// Convert one serialized value to the managed field type `ty`. `None`
/// keeps the constructor's value (unsupported engine-managed payloads).
pub(crate) fn convert(
    engine: &Engine,
    vm: &mut Runtime,
    ty: &TypeHandle,
    v: &managed::Value,
    cx: Context,
    depth: usize,
) -> R<Option<Value>> {
    let out = convert_inner(engine, vm, ty, v, cx, depth)?;
    if let Some(value) = &out {
        engine.keep(vm, value)?;
    }
    Ok(out)
}

fn convert_inner(
    engine: &Engine,
    vm: &mut Runtime,
    ty: &TypeHandle,
    v: &managed::Value,
    cx: Context,
    depth: usize,
) -> R<Option<Value>> {
    if let managed::Value::Struct(s) = v
        && let [(marker, managed::Value::Int(rid))] = &s.0[..]
        && marker == crate::typetree::MANAGED_REFERENCE
    {
        let object = REFERENCES.with_borrow(|stack| stack.last().and_then(|t| t.get(rid).copied()));
        let object = object.map_or(Value::Null, Value::Object);
        // A field whose declared type changed no longer accepts the data.
        let fits = object.is_null() || vm.is_assignable(&object, ty)?;
        return Ok(Some(if fits { object } else { Value::Null }));
    }
    let name = vm.type_name(ty)?;
    if ty.is_builtin() {
        let base = name.split('`').next().unwrap_or(&name).to_owned();
        return Ok(Some(match base.as_str() {
            "System.Boolean" | "System.SByte" | "System.Byte" | "System.Int16" | "System.UInt16"
            | "System.Char" | "System.Int32" | "System.UInt32" => Value::I32(int(v)? as i32),
            "System.Int64" | "System.UInt64" => Value::I64(int(v)?),
            "System.Single" => Value::F32(float(v)? as f32),
            "System.Double" => Value::F64(float(v)?),
            "System.String" => match v {
                managed::Value::String(s) => Value::Object(vm.string(s)?),
                _ => Value::Null,
            },
            "System.Collections.Generic.List" => {
                let element = ty.generic_args.first().cloned().ok_or_else(|| host("List without T"))?;
                let values = convert_items(engine, vm, &element, v, cx, depth)?;
                Value::Object(vm.new_list(ty, values)?)
            }
            _ => {
                if let Some(element) = vm.array_element_type(ty) {
                    if let managed::Value::Bytes(bytes) = payload(v)
                        && element == vm.builtin("System.Byte")
                    {
                        let mut data = Vec::new();
                        data.try_reserve_exact(bytes.len()).map_err(|_| host("serialized byte array allocation"))?;
                        data.extend_from_slice(bytes);
                        return Ok(Some(Value::Object(vm.new_byte_array(data)?)));
                    }
                    let values = convert_items(engine, vm, &element, v, cx, depth)?;
                    Value::Object(vm.new_array(element, values)?)
                } else {
                    return Ok(None);
                }
            }
        }));
    }
    if let Some(storage) = vm.enum_underlying(ty)? {
        return Ok(Some(match vm.type_name(&storage)?.as_str() {
            "System.Int64" | "System.UInt64" => Value::I64(int(v)?),
            _ => Value::I32(int(v)? as i32),
        }));
    }
    if vm.value_type_handle(ty)? {
        return Ok(Some(match name.as_str() {
            "UnityEngine.Vector2" | "UnityEngine.Vector3" | "UnityEngine.Vector4"
            | "UnityEngine.Quaternion" | "UnityEngine.Color" | "UnityEngine.Rect" => {
                let f = floats(v).ok_or_else(|| host(format!("{name} components")))?;
                engine.layouts.make(vm, &name, &f)?
            }
            "UnityEngine.Matrix4x4" => {
                let f = floats(v).ok_or_else(|| host("Matrix4x4 components"))?;
                let mut c = [0f32; 16];
                for r in 0..4 {
                    for col in 0..4 {
                        c[col * 4 + r] = f.get(r * 4 + col).copied().unwrap_or(0.0);
                    }
                }
                engine.layouts.make(vm, &name, &c)?
            }
            "UnityEngine.Color32" => {
                let rgba = match v {
                    managed::Value::Struct(s) => s.int("rgba").map(|v| v as u32),
                    managed::Value::Int(i) => Some(*i as u32),
                    _ => None,
                };
                let c = match (rgba, v) {
                    (Some(p), _) => p.to_le_bytes().map(f32::from),
                    (None, managed::Value::Struct(s)) => ["r", "g", "b", "a"]
                        .map(|k| s.int(k).unwrap_or(0) as f32),
                    _ => [0.0; 4],
                };
                engine.layouts.make(vm, &name, &c)?
            }
            "UnityEngine.LayerMask" => {
                let bits = match v {
                    managed::Value::Struct(s) => s.int("m_Bits").unwrap_or(0),
                    other => int(other)?,
                };
                engine.layouts.make(vm, &name, &[bits as f32])?
            }
            // The serialized names (`x`, `bytes[0]`) are not the private
            // managed ones; components map by position.
            "UnityEngine.Vector2Int" | "UnityEngine.Vector3Int" | "UnityEngine.Hash128" => {
                let managed::Value::Struct(s) = v else { return Err(host(name)) };
                let mut parts = s.0.iter().map(|(_, v)| int(v)).collect::<R<Vec<_>>>()?;
                let layout = engine.layouts.get(vm, &name)?;
                if name == "UnityEngine.Hash128" {
                    let width = 16 / layout.fields.len().max(1);
                    parts = parts
                        .chunks(width)
                        .map(|c| c.iter().rev().fold(0i64, |n, b| n << 8 | (b & 0xff)))
                        .collect();
                }
                if parts.len() != layout.fields.len() {
                    return Err(host(format!("{name} components")));
                }
                let long = name == "UnityEngine.Hash128" && parts.len() == 2;
                let mut out = StructValue::new(layout.ty.clone());
                for (f, part) in layout.fields.iter().zip(parts) {
                    out.fields.insert(f.clone(), if long { Value::I64(part) } else { Value::I32(part as i32) });
                }
                Value::Struct(Box::new(out))
            }
            "UnityEngine.Bounds" => {
                let managed::Value::Struct(s) = v else { return Err(host("Bounds")) };
                let center = s.components("m_Center").unwrap_or_else(|| vec![0.0; 3]);
                let extent = s.components("m_Extent").unwrap_or_else(|| vec![0.0; 3]);
                let layout = engine.layouts.get(vm, &name)?;
                let mut out = StructValue::new(layout.ty.clone());
                let c = engine.layouts.make(vm, "UnityEngine.Vector3", &center)?;
                let e = engine.layouts.make(vm, "UnityEngine.Vector3", &extent)?;
                for (f, val) in layout.fields.iter().zip([c, e]) {
                    out.fields.insert(f.clone(), val);
                }
                Value::Struct(Box::new(out))
            }
            _ => match v {
                managed::Value::Struct(s) => restore_struct(engine, vm, ty, s, cx, depth)?,
                _ => return Ok(None),
            },
        }));
    }
    // Reference types: engine objects by PPtr, else inline serializable classes.
    if engine.derives(vm, ty, "UnityEngine.Object")? {
        let managed::Value::PPtr(p) = v else { return Ok(Some(Value::Null)) };
        let target = resolve(engine, vm, cx, *p)?;
        if let Value::Object(o) = &target {
            let actual = vm.runtime_type(&Value::Object(*o))?;
            if !crate::player_resources::derives(vm, &actual, ty).map_err(super::anyhow_err)? {
                return Ok(Some(Value::Null));
            }
        }
        return Ok(Some(target));
    }
    if depth > MAX_DEPTH {
        return Ok(Some(Value::Null));
    }
    match name.as_str() {
        // GUIStyle's native fields become its style bags; the font and the
        // state backgrounds are object references resolved here.
        // 2.x and 3.x serialize the managed fields and copy them over with
        // `Apply()`. Later releases also cache a managed `m_Normal`, so the
        // field alone does not identify the old layout.
        "UnityEngine.GUIStyle"
            if super::bind::imgui::legacy::has_field(vm, ty.assembly, ty.token, "m_Normal")
                && vm.find_method(ty.assembly, &name, "Apply", 0).is_ok() =>
        {
            let managed::Value::Struct(s) = v else { return Ok(None) };
            let obj = construct(engine, vm, ty)?;
            restore(engine, vm, obj, ty, s, cx, depth)?;
            let apply = vm.find_method(ty.assembly, &name, "Apply", 0)?;
            vm.invoke(apply, &[Value::Object(obj)])?;
            return Ok(Some(Value::Object(obj)));
        }
        "UnityEngine.GUIStyle" => {
            let obj = construct(engine, vm, ty)?;
            if let managed::Value::Struct(s) = v {
                let mut refs = Vec::new();
                for (name, value) in super::bind::imgui::style_references(s) {
                    refs.push((name, resolve(engine, vm, cx, value)?));
                }
                super::bind::imgui::restore_style(engine, vm, obj, s, refs)?;
            }
            return Ok(Some(Value::Object(obj)));
        }
        "UnityEngine.AnimationCurve" | "UnityEngine.Gradient" | "UnityEngine.RectOffset"
            if name != "UnityEngine.RectOffset" || !super::bind::imgui::legacy::has_field(vm, ty.assembly, ty.token, "m_Left") => {
            let obj = construct(engine, vm, ty)?;
            if let managed::Value::Struct(s) = v {
                super::bind::values::restore_native(engine, vm, &name, obj, s)?;
            }
            return Ok(Some(Value::Object(obj)));
        }
        _ => {}
    }
    let managed::Value::Struct(s) = v else { return Ok(None) };
    let obj = construct(engine, vm, ty)?;
    restore(engine, vm, obj, ty, s, cx, depth)?;
    after_deserialize(engine, vm, obj, ty)?;
    Ok(Some(Value::Object(obj)))
}

/// Unity's `ISerializationCallbackReceiver.OnAfterDeserialize`, invoked once
/// the serialized fields of `obj` are written (nested instances first).
/// Exceptions are reported and swallowed, as the player logs them.
pub(crate) fn after_deserialize(engine: &Engine, vm: &mut Runtime, obj: ObjectRef, ty: &TypeHandle) -> R<()> {
    serialization_callback(engine, vm, obj, ty, "OnAfterDeserialize")
}

/// `OnBeforeSerialize`, invoked on the source before its fields are copied.
pub(crate) fn before_serialize(engine: &Engine, vm: &mut Runtime, obj: ObjectRef, ty: &TypeHandle) -> R<()> {
    serialization_callback(engine, vm, obj, ty, "OnBeforeSerialize")
}

fn serialization_callback(engine: &Engine, vm: &mut Runtime, obj: ObjectRef, ty: &TypeHandle, name: &str) -> R<()> {
    const INTERFACE: &str = "UnityEngine.ISerializationCallbackReceiver";
    let key = (ty.clone(), format!("\0{INTERFACE}.{name}"));
    let cached = engine.messages.lock().map_err(|_| host("message lock"))?.get(&key).cloned();
    let method = match cached {
        Some(method) => method,
        None => {
            let method = if implements(vm, ty, INTERFACE)? {
                match engine.message(vm, ty, &format!("{INTERFACE}.{name}"))? {
                    Some(m) => Some(m),
                    None => engine.message(vm, ty, name)?,
                }
            } else {
                None
            };
            engine.messages.lock().map_err(|_| host("message lock"))?.insert(key, method.clone());
            method
        }
    };
    let Some(method) = method else { return Ok(()) };
    let root = vm.root(obj)?;
    super::lifecycle::guarded_with(
        engine,
        vm,
        |vm| format!("{}.{name}", vm.type_name(ty).unwrap_or_default()),
        |vm| vm.invoke(method, &[Value::Object(obj)]),
    )?;
    drop(root);
    Ok(())
}

/// Whether `ty` or a base class declares the named interface.
fn implements(vm: &mut Runtime, ty: &TypeHandle, interface: &str) -> R<bool> {
    let mut current = ty.clone();
    for _ in 0..128 {
        if current.is_builtin() {
            return Ok(false);
        }
        let assembly = vm.assembly(current.assembly)?;
        let definition = assembly.type_def(current.token)?;
        if definition.interfaces.iter().any(|&t| assembly.type_name(t).is_ok_and(|n| n == interface)) {
            return Ok(true);
        }
        let Some(base) = definition.extends else { return Ok(false) };
        current = vm.resolve_type(current.assembly, base, &current.generic_args, &[])?;
    }
    Ok(false)
}

/// Allocate and run the parameterless constructor (if any).
pub(crate) fn construct(engine: &Engine, vm: &mut Runtime, ty: &TypeHandle) -> R<ObjectRef> {
    let obj = vm.new_object(ty)?;
    engine.keep(vm, &Value::Object(obj))?;
    if let Some(ctor) = engine.message(vm, ty, ".ctor")? {
        let root = vm.root(obj)?;
        vm.invoke(ctor, &[Value::Object(obj)])?;
        drop(root);
    }
    Ok(obj)
}

pub(crate) fn resolve(engine: &Engine, vm: &mut Runtime, cx: Context, p: PPtr) -> R<Value> {
    if p.is_null() {
        return Ok(Value::Null);
    }
    match cx {
        Context::File(file) => loader::load_pptr(engine, vm, file, p),
        Context::Instances => {
            let world = engine.world()?;
            Ok(world.wrapper_opt(Some(p.path_id as i32)))
        }
    }
}

/// Elements of a managed array value.
pub(crate) fn array_items(vm: &Runtime, v: &Value) -> R<Vec<Value>> {
    match v {
        Value::Null => Ok(Vec::new()),
        Value::Object(o) => match vm.heap.get(*o)? {
            ObjectData::Array { elements, .. } => Ok(elements.to_vec()),
            _ => Err(host("expected an array")),
        },
        _ => Err(host("expected an array")),
    }
}
