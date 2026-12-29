// SPDX-License-Identifier: MPL-2.0
//! `MessagePack.MessagePackSerializer` (MessagePack-CSharp 1.x) for byte
//! arrays, following its DynamicObjectResolver and built-in formatters:
//! `[MessagePackObject(true)]` maps by member name, `[Key(int)]` arrays by
//! index (gaps are nil), `[Key(string)]` maps, `[IgnoreMember]` and
//! `[IgnoreDataMember]` skip, serialization callbacks run, Unity vectors and
//! colors are float arrays, enums use the underlying integer, DateTime is the
//! timestamp extension (UTC), TimeSpan its ticks, HashSet/Queue/Stack arrays
//! in enumeration order, Version its string, multidimensional arrays their
//! lengths and row-major elements. Formatters are not emitted at
//! run time.
use crate::msgpack::{self as mp, Value as M};
use crate::native::{Engine, R, Shared, host, math::f32_arg};
use crysirror_dotnet::clr::{
    MethodHandle, Runtime, TypeHandle, Value,
    heap::RootedObject,
    runtime::MethodKey,
    value::{FieldHandle, ManagedByRef, ObjectData, StructValue},
};
use std::collections::HashMap;
use std::sync::Arc;

#[derive(Clone, Debug)]
enum Key {
    Int(i64),
    Str(String),
}

#[derive(Clone, Debug)]
struct Member {
    key: Key,
    ty: TypeHandle,
    field: Option<FieldHandle>,
    getter: Option<MethodHandle>,
    setter: Option<MethodHandle>,
}

#[derive(Debug)]
pub(crate) struct ObjInfo {
    ty: TypeHandle,
    members: Vec<Member>,
    // Retain the first inherited declaration for duplicate keys, exactly as
    // the linear search does for small records. Never cache guest values.
    names: Option<HashMap<String, usize>>,
    int_keys: bool,
    value_type: bool,
    before: Option<MethodHandle>,
    after: Option<MethodHandle>,
    ctor: Option<MethodHandle>,
}

#[derive(Default)]
pub(crate) struct Cache(std::sync::Mutex<HashMap<TypeHandle, Arc<ObjInfo>>>);

fn err(m: impl Into<String>) -> crysirror_dotnet::clr::Error {
    crysirror_dotnet::clr::Error::Managed {
        type_name: "System.InvalidOperationException".into(),
        message: m.into(),
        stack_trace: Vec::new(),
    }
}

/// Fixed constructor argument of a custom attribute: bool, int32 or string.
enum Arg {
    Bool(bool),
    Int(i64),
    Str(String),
    None,
}

fn attr_arg(asm: &crysirror_dotnet::clr::Assembly, attr: &crysirror_dotnet::clr::metadata::CustomAttribute) -> Arg {
    use crysirror_dotnet::clr::metadata::{MemberRefSig, TypeSig};
    let params = match attr.constructor >> 24 {
        0x0a => match asm.member_ref(attr.constructor).map(|m| &m.signature) {
            Ok(MemberRefSig::Method(s)) => s.params.clone(),
            _ => return Arg::None,
        },
        0x06 => match asm.method(attr.constructor) {
            Ok(m) => m.signature.params.clone(),
            _ => return Arg::None,
        },
        _ => return Arg::None,
    };
    let b = &attr.value;
    match params.first() {
        Some(TypeSig::Bool) => Arg::Bool(b.get(2).is_some_and(|&v| v != 0)),
        Some(TypeSig::I4) => Arg::Int(i64::from(i32::from_le_bytes(b.get(2..6).and_then(|s| s.try_into().ok()).unwrap_or([0; 4])))),
        Some(TypeSig::String) => {
            let Some(&first) = b.get(2) else { return Arg::None };
            if first == 0xff {
                return Arg::None;
            }
            let (len, n) = if first & 0x80 == 0 { (usize::from(first), 1) } else { (((usize::from(first) & 0x3f) << 8) | usize::from(*b.get(3).unwrap_or(&0)), 2) };
            b.get(2 + n..2 + n + len).map_or(Arg::None, |s| Arg::Str(String::from_utf8_lossy(s).into_owned()))
        }
        None => Arg::Bool(false),
        _ => Arg::None,
    }
}

fn find_attr<'a>(asm: &'a crysirror_dotnet::clr::Assembly, token: u32, name: &str) -> Option<&'a crysirror_dotnet::clr::metadata::CustomAttribute> {
    asm.custom_attributes_for(token).find(|a| asm.custom_attribute_type_name(a).ok().as_deref() == Some(name))
}

fn info(e: &Engine, vm: &mut Runtime, ty: &TypeHandle) -> R<Arc<ObjInfo>> {
    if let Some(i) = e.msgpack.0.lock().map_err(|_| host("msgpack cache"))?.get(ty) {
        return Ok(i.clone());
    }
    let mut chain = Vec::new();
    let mut cur = Some(ty.clone());
    while let Some(t) = cur {
        if t.is_builtin() || chain.len() > 32 {
            break;
        }
        let def = vm.assembly(t.assembly)?.type_def(t.token)?.clone();
        chain.push((t.clone(), def.clone()));
        cur = match def.extends {
            Some(b) => Some(vm.resolve_type(t.assembly, b, &t.generic_args, &[])?),
            None => None,
        };
    }
    let key_as_name = {
        let asm = vm.assembly(ty.assembly)?;
        match find_attr(asm, ty.token, "MessagePack.MessagePackObjectAttribute").map(|a| attr_arg(asm, a)) {
            Some(Arg::Bool(b)) => b,
            Some(_) => false,
            None => true,
        }
    };
    let mut members = Vec::new();
    for (t, def) in chain.iter().rev() {
        let asm = vm.assembly(t.assembly)?.clone();
        let ignored = |token: u32| {
            find_attr(&asm, token, "MessagePack.IgnoreMemberAttribute").is_some()
                || find_attr(&asm, token, "System.Runtime.Serialization.IgnoreDataMemberAttribute").is_some()
        };
        let key_of = |token: u32, name: &str| -> Option<Key> {
            match find_attr(&asm, token, "MessagePack.KeyAttribute").map(|a| attr_arg(&asm, a)) {
                Some(Arg::Int(i)) => Some(Key::Int(i)),
                Some(Arg::Str(s)) => Some(Key::Str(s)),
                _ if key_as_name => Some(Key::Str(name.to_owned())),
                _ => None,
            }
        };
        for &ft in &def.fields {
            let f = asm.field(ft)?;
            // Public instance fields.
            if f.flags & 0x10 != 0 || f.flags & 7 != 6 || ignored(ft) {
                continue;
            }
            let Some(key) = key_of(ft, &f.name) else { continue };
            let handle = FieldHandle::new(t.assembly, ft, t.clone());
            let fty = vm.field_type(&handle)?;
            members.push(Member { key, ty: fty, field: Some(handle), getter: None, setter: None });
        }
        for p in asm.properties.iter().filter(|p| p.owner == t.token) {
            let (Some(get), set) = (p.getter, p.setter) else { continue };
            let g = asm.method(get)?;
            if g.flags & 7 != 6 || !g.signature.has_this || !g.signature.params.is_empty() || ignored(p.token) {
                continue;
            }
            let Some(key) = key_of(p.token, &p.name) else { continue };
            let mut gh = MethodHandle::new(t.assembly, get);
            gh.type_args = (t.generic_args.clone()).into();
            let sh = set.map(|s| {
                let mut h = MethodHandle::new(t.assembly, s);
                h.type_args = (t.generic_args.clone()).into();
                h
            });
            let ret = g.signature.return_type.clone();
            let pty = vm.signature_type(t.assembly, &ret, &t.generic_args, &[])?;
            members.push(Member { key, ty: pty, field: None, getter: Some(gh), setter: sh });
        }
    }
    let int_keys = !members.is_empty() && members.iter().all(|m| matches!(m.key, Key::Int(_)));
    if int_keys {
        members.sort_by_key(|m| match m.key {
            Key::Int(i) => i,
            Key::Str(_) => 0,
        });
    }
    let value_type = vm.value_type_handle(ty)?;
    let find = |vm: &mut Runtime, names: &[&str]| -> R<Option<MethodHandle>> {
        for n in names {
            if let Some(m) = crate::player_scene::message(vm, ty, n).map_err(crate::native::anyhow_err)? {
                return Ok(Some(m));
            }
        }
        Ok(None)
    };
    let before = find(vm, &["OnBeforeSerialize", "MessagePack.IMessagePackSerializationCallbackReceiver.OnBeforeSerialize"])?;
    let after = find(vm, &["OnAfterDeserialize", "MessagePack.IMessagePackSerializationCallbackReceiver.OnAfterDeserialize"])?;
    let ctor = crate::player_scene::message(vm, ty, ".ctor").map_err(crate::native::anyhow_err)?;
    let names = (!int_keys && members.len() >= 8).then(|| {
        let mut names = HashMap::with_capacity(members.len());
        for (index, member) in members.iter().enumerate() {
            if let Key::Str(name) = &member.key {
                names.entry(name.clone()).or_insert(index);
            }
        }
        names
    });
    let i = Arc::new(ObjInfo { ty: ty.clone(), members, names, int_keys, value_type, before, after, ctor });
    e.msgpack.0.lock().map_err(|_| host("msgpack cache"))?.insert(ty.clone(), i.clone());
    Ok(i)
}

const UNITY_FLOATS: &[(&str, &str, usize)] = &[
    ("UnityEngine.Vector2", "UnityEngine.Vector2", 2),
    ("UnityEngine.Vector3", "UnityEngine.Vector3", 3),
    ("UnityEngine.Vector4", "UnityEngine.Vector4", 4),
    ("UnityEngine.Quaternion", "UnityEngine.Quaternion", 4),
    ("UnityEngine.Color", "UnityEngine.Color", 4),
    ("UnityEngine.Rect", "UnityEngine.Rect", 4),
];

fn num(v: &M) -> f64 {
    match v {
        M::Int(i) => *i as f64,
        M::UInt(u) => *u as f64,
        M::Float(f) => *f,
        M::Bool(b) => f64::from(u8::from(*b)),
        _ => 0.0,
    }
}

fn int(v: &M) -> i64 {
    match v {
        M::Int(i) => *i,
        M::UInt(u) => *u as i64,
        M::Float(f) => *f as i64,
        M::Bool(b) => i64::from(*b),
        _ => 0,
    }
}

/// Host-only children must stay rooted while constructors/setters/callbacks run.
/// Each Deserialize owns its own stack of roots, even with managed reentry:
/// after the callback returns, CLR's Immediate path pushes the value onto
/// the managed caller stack before the next GC/thread safepoint.
#[derive(Default)]
struct ReadRoots {
    held: Vec<RootedObject>,
    // A nested record consumes just its suffix before its parent resumes.
    // Keep one buffer per Deserialize, never across callbacks or VM calls.
    members: Vec<(usize, Value)>,
}

impl ReadRoots {
    fn keep(&mut self, vm: &Runtime, value: &Value) -> R<()> {
        let mut result = Ok(());
        value.visit_object_refs(|object| {
            // Nested objects were protected before their constructor ran.
            // Avoid registering that same handle a second time on return.
            if result.is_ok() && self.held.last().is_none_or(|r| r.object() != object) {
                result = vm.root(object).map(|root| self.held.push(root));
            }
        });
        result
    }
}

fn read_string(vm: &mut Runtime, v: &M) -> R<Value> {
    match v {
        M::Str(s) => Ok(Value::Object(vm.string(s)?)),
        M::Nil => Ok(Value::Null),
        other => Err(err(format!("expected string, got {other:?}"))),
    }
}

fn read(e: &Engine, vm: &mut Runtime, v: &M, ty: &TypeHandle, depth: usize, roots: &mut ReadRoots) -> R<Value> {
    if depth > 64 {
        return Err(err("MessagePack nesting exceeds 64"));
    }
    // Built-in handles use CLI element codes. Numeric leaves dominate
    // nested records and need neither reflection nor an allocated type name.
    if ty.is_primitive_scalar() {
        match ty.token {
            2 => return Ok(Value::I32(i32::from(matches!(v, M::Bool(true)) || int(v) != 0))),
            3..=9 => return Ok(Value::I32(int(v) as i32)),
            10 | 11 => return Ok(Value::I64(int(v))),
            12 => return Ok(Value::F32(num(v) as f32)),
            13 => return Ok(Value::F64(num(v))),
            _ => {}
        }
    }
    // CLI ELEMENT_TYPE_STRING. Do not allocate a second host string for
    // the type name for each text field in the document.
    if *ty == TypeHandle::builtin(14) {
        return read_string(vm, v);
    }
    // A known record already passed enum and special formatter dispatch.
    // Drop the cache lock before invoking any reentrant constructor or setter.
    if !ty.is_builtin() && !matches!(v, M::Nil) {
        let cached = e.msgpack.0.lock().map_err(|_| host("msgpack cache"))?.get(ty).cloned();
        if let Some(record) = cached {
            return read_object(e, vm, v, &record, depth, roots);
        }
    }
    let name = vm.type_name(ty)?;
    if ty.is_builtin() {
        let base = name.split('`').next().unwrap_or(&name);
        let out = match base {
            "System.String" => read_string(vm, v)?,
            "System.Decimal" => vm.default_value(ty)?,
            // VersionFormatter: the Version.ToString() text.
            "System.Version" => match v {
                M::Nil => Value::Null,
                M::Str(t) => vm.parse_version(t)?,
                other => return Err(err(format!("expected version string, got {other:?}"))),
            },
            // DateTimeFormatter: the timestamp extension, read as UTC.
            "System.DateTime" => match v {
                M::Ext(-1, b) => vm.new_time_value("System.DateTime", timestamp_ticks(b), 1),
                other => return Err(err(format!("expected a timestamp, got {:.120}", format!("{other:?}")))),
            },
            // TimeSpanFormatter: ticks.
            "System.TimeSpan" => vm.new_time_value("System.TimeSpan", int(v), 0),
            "System.Collections.Generic.HashSet" | "System.Collections.Generic.Queue" | "System.Collections.Generic.Stack" => match v {
                M::Nil => Value::Null,
                M::Array(items) => {
                    let elem = ty.generic_args.first().cloned().ok_or_else(|| host("collection without T"))?;
                    let mut values = Vec::with_capacity(items.len());
                    for it in items {
                        let x = read(e, vm, it, &elem, depth + 1, roots)?;
                        roots.keep(vm, &x)?;
                        values.push(x);
                    }
                    Value::Object(vm.new_collection(ty, values)?.ok_or_else(|| host(format!("{name} is not a collection")))?)
                }
                other => return Err(err(format!("expected array, got {other:?}"))),
            },
            "System.Nullable" => match v {
                M::Nil => Value::Null,
                other => {
                    let inner = ty.generic_args.first().cloned().ok_or_else(|| host("Nullable without T"))?;
                    let x = read(e, vm, other, &inner, depth + 1, roots)?;
                    vm.box_value(x, &inner)?
                }
            },
            "System.Collections.Generic.List" => match v {
                M::Nil => Value::Null,
                M::Array(items) => {
                    let elem = ty.generic_args.first().cloned().ok_or_else(|| host("List without T"))?;
                    let mut values = Vec::with_capacity(items.len());
                    for it in items {
                        let x = read(e, vm, it, &elem, depth + 1, roots)?;
                        roots.keep(vm, &x)?;
                        values.push(x);
                    }
                    Value::Object(vm.new_list(ty, values)?)
                }
                other => return Err(err(format!("expected array, got {other:?}"))),
            },
            "System.Collections.Generic.Dictionary" => match v {
                M::Nil => Value::Null,
                M::Map(pairs) => {
                    let (k, val) = (ty.generic_args[0].clone(), ty.generic_args[1].clone());
                    let mut entries = Vec::with_capacity(pairs.len());
                    for (a, b) in pairs {
                        let ka = read(e, vm, a, &k, depth + 1, roots)?;
                        roots.keep(vm, &ka)?;
                        let vb = read(e, vm, b, &val, depth + 1, roots)?;
                        roots.keep(vm, &vb)?;
                        entries.push((ka, vb));
                    }
                    let dict = vm.new_dictionary(ty, entries)?;
                    Value::Object(dict)
                }
                other => return Err(err(format!("expected map, got {other:?}"))),
            },
            _ => {
                let rank = vm.array_rank(ty).unwrap_or(1);
                if let Some(elem) = vm.array_element_type(ty).filter(|_| (2..=4).contains(&rank)) {
                    // Two- to four-dimensional formatters: [lengths..., [row-major elements]].
                    match v {
                        M::Nil => Value::Null,
                        M::Array(h) if h.len() == rank + 1 => {
                            let lengths: Vec<usize> = h[..rank].iter().map(|x| usize::try_from(int(x)).map_err(|_| err("negative array length"))).collect::<R<_>>()?;
                            let M::Array(items) = &h[rank] else { return Err(err("multidimensional array elements expected")) };
                            let mut values = Vec::with_capacity(items.len());
                            for it in items {
                                let x = read(e, vm, it, &elem, depth + 1, roots)?;
                                roots.keep(vm, &x)?;
                                values.push(x);
                            }
                            Value::Object(vm.new_md_array(elem, &lengths, values)?)
                        }
                        other => return Err(err(format!("expected a {rank}-dimensional array header, got {:.120}", format!("{other:?}")))),
                    }
                } else if let Some(elem) = vm.array_element_type(ty) {
                    match v {
                        M::Nil => Value::Null,
                        M::Bin(b) if elem == TypeHandle::builtin(5) => Value::Object(vm.new_byte_array(b.to_vec())?),
                        M::Bin(b) => Value::Object(vm.new_array(elem, b.iter().map(|&x| Value::I32(i32::from(x))).collect())?),
                        M::Array(items) => {
                            let mut values = Vec::with_capacity(items.len());
                            for it in items {
                                let x = read(e, vm, it, &elem, depth + 1, roots)?;
                                roots.keep(vm, &x)?;
                                values.push(x);
                            }
                            Value::Object(vm.new_array(elem, values)?)
                        }
                        other => return Err(err(format!("expected array, got {other:?}"))),
                    }
                } else {
                    return Err(crysirror_dotnet::clr::Error::Unsupported(format!("MessagePack formatter for {name}")));
                }
            }
        };
        return Ok(out);
    }
    if let Some(storage) = vm.enum_underlying(ty)? {
        return Ok(match vm.type_name(&storage)?.as_str() {
            "System.Int64" | "System.UInt64" => Value::I64(int(v)),
            _ => Value::I32(int(v) as i32),
        });
    }
    if let Some(&(_, layout, n)) = UNITY_FLOATS.iter().find(|(t, _, _)| *t == name) {
        let M::Array(items) = v else { return Err(err(format!("{name} expects an array, got {:.200}", format!("{v:?}")))) };
        return read_components(e, vm, layout, &items[..items.len().min(n)]);
    }
    if name == "UnityEngine.Color32" {
        let M::Array(items) = v else { return Err(err("Color32 expects an array")) };
        return read_components(e, vm, "UnityEngine.Color32", &items[..items.len().min(4)]);
    }
    if matches!(v, M::Nil) {
        return if vm.value_type_handle(ty)? { vm.default_value(ty) } else { Ok(Value::Null) };
    }
    let i = info(e, vm, ty)?;
    read_object(e, vm, v, &i, depth, roots)
}

// Unity vector, quaternion and colour formatters all have at most four components.
fn read_components(e: &Engine, vm: &mut Runtime, layout: &str, items: &[M]) -> R<Value> {
    let mut components = [0.; 4];
    for (dst, src) in components.iter_mut().zip(items) {
        *dst = num(src) as f32;
    }
    e.layouts.make(vm, layout, &components[..items.len()])
}

fn read_object(e: &Engine, vm: &mut Runtime, v: &M, i: &ObjInfo, depth: usize, roots: &mut ReadRoots) -> R<Value> {
    let ty = &i.ty;
    let mark = roots.members.len();
    match v {
        M::Array(items) if i.int_keys => {
            for (mi, m) in i.members.iter().enumerate() {
                let Key::Int(k) = m.key else { continue };
                if let Some(x) = items.get(k as usize) {
                    let val = read(e, vm, x, &m.ty, depth + 1, roots)?;
                    roots.keep(vm, &val)?;
                    roots.members.push((mi, val));
                }
            }
        }
        M::Map(pairs) => {
            for (k, x) in pairs {
                let index = match (k, &i.names) {
                    (M::Str(name), Some(names)) => names.get(name).copied(),
                    (M::Str(name), None) => i.members.iter().position(|m| matches!(&m.key, Key::Str(s) if s == name)),
                    _ => {
                        let n = int(k);
                        i.members.iter().position(|m| matches!(m.key, Key::Int(a) if a == n))
                    }
                };
                let Some(mi) = index else { continue };
                let val = read(e, vm, x, &i.members[mi].ty, depth + 1, roots)?;
                roots.keep(vm, &val)?;
                roots.members.push((mi, val));
            }
        }
        other => return Err(err(format!("{} expects {}, got {other:?}", vm.type_name(ty).unwrap_or_default(), if i.int_keys { "an array" } else { "a map" }))),
    }
    if i.value_type {
        let mut s = match vm.default_value(ty)? {
            Value::Struct(s) => s,
            _ => Box::new(StructValue::new(ty.clone())),
        };
        for (mi, val) in roots.members.drain(mark..) {
            if let Some(f) = &i.members[mi].field {
                s.fields.insert(f.clone(), val);
            }
        }
        return Ok(Value::Struct(s));
    }
    let obj = vm.new_object(ty)?;
    roots.keep(vm, &Value::Object(obj))?;
    if let Some(c) = &i.ctor {
        vm.invoke(c.clone(), &[Value::Object(obj)])?;
    }
    for (mi, val) in roots.members.drain(mark..) {
        let m = &i.members[mi];
        if let Some(f) = &m.field {
            vm.write_byref(&ManagedByRef::Field { object: obj, field: f.clone().into() }, val)?;
        } else if let Some(s) = &m.setter {
            vm.invoke(s.clone(), &[Value::Object(obj), val])?;
        }
    }
    if let Some(a) = &i.after {
        vm.invoke(a.clone(), &[Value::Object(obj)])?;
    }
    Ok(Value::Object(obj))
}

fn timestamp_ticks(b: &[u8]) -> i64 {
    const UNIX_TICKS: i64 = 621_355_968_000_000_000;
    let (secs, nanos) = match b.len() {
        4 => (i64::from(u32::from_be_bytes(b.try_into().unwrap_or([0; 4]))), 0),
        8 => {
            let v = u64::from_be_bytes(b.try_into().unwrap_or([0; 8]));
            ((v & 0x3_ffff_ffff) as i64, (v >> 34) as i64)
        }
        12 => (i64::from_be_bytes(b[4..12].try_into().unwrap_or([0; 8])), i64::from(u32::from_be_bytes(b[..4].try_into().unwrap_or([0; 4])))),
        _ => (0, 0),
    };
    UNIX_TICKS + secs * 10_000_000 + nanos / 100
}

// ---- writer ----

/// The timestamp extension (type -1) of UTC ticks: 32-bit seconds, 64-bit
/// nanoseconds and seconds, or 96-bit, as MessagePack-CSharp writes it.
fn w_timestamp(out: &mut Vec<u8>, ticks: i64) {
    const UNIX_TICKS: i64 = 621_355_968_000_000_000;
    let since = ticks - UNIX_TICKS;
    let (secs, nanos) = (since.div_euclid(10_000_000), since.rem_euclid(10_000_000) * 100);
    if secs >> 34 == 0 {
        let data = ((nanos as u64) << 34) | secs as u64;
        if data & 0xffff_ffff_0000_0000 == 0 {
            out.extend_from_slice(&[0xd6, 0xff]);
            out.extend_from_slice(&(data as u32).to_be_bytes());
        } else {
            out.extend_from_slice(&[0xd7, 0xff]);
            out.extend_from_slice(&data.to_be_bytes());
        }
    } else {
        out.extend_from_slice(&[0xc7, 12, 0xff]);
        out.extend_from_slice(&(nanos as u32).to_be_bytes());
        out.extend_from_slice(&secs.to_be_bytes());
    }
}

fn w_int(out: &mut Vec<u8>, v: i64) {
    match v {
        0..=0x7f => out.push(v as u8),
        -32..=-1 => out.push(v as i8 as u8),
        0x80..=0xff => out.extend_from_slice(&[0xcc, v as u8]),
        0x100..=0xffff => {
            out.push(0xcd);
            out.extend_from_slice(&(v as u16).to_be_bytes());
        }
        0x1_0000..=0xffff_ffff => {
            out.push(0xce);
            out.extend_from_slice(&(v as u32).to_be_bytes());
        }
        -128..=-33 => out.extend_from_slice(&[0xd0, v as i8 as u8]),
        -32768..=-129 => {
            out.push(0xd1);
            out.extend_from_slice(&(v as i16).to_be_bytes());
        }
        -2_147_483_648..=-32769 => {
            out.push(0xd2);
            out.extend_from_slice(&(v as i32).to_be_bytes());
        }
        v if v > 0 => {
            out.push(0xcf);
            out.extend_from_slice(&(v as u64).to_be_bytes());
        }
        v => {
            out.push(0xd3);
            out.extend_from_slice(&v.to_be_bytes());
        }
    }
}

fn w_header(out: &mut Vec<u8>, n: usize, fix: u8, fix_max: usize, b16: u8, b32: u8) {
    if n <= fix_max {
        out.push(fix | n as u8);
    } else if n <= 0xffff {
        out.push(b16);
        out.extend_from_slice(&(n as u16).to_be_bytes());
    } else {
        out.push(b32);
        out.extend_from_slice(&(n as u32).to_be_bytes());
    }
}

fn w_str(out: &mut Vec<u8>, s: &str) {
    let b = s.as_bytes();
    if b.len() <= 31 {
        out.push(0xa0 | b.len() as u8);
    } else if b.len() <= 0xff {
        out.extend_from_slice(&[0xd9, b.len() as u8]);
    } else if b.len() <= 0xffff {
        out.push(0xda);
        out.extend_from_slice(&(b.len() as u16).to_be_bytes());
    } else {
        out.push(0xdb);
        out.extend_from_slice(&(b.len() as u32).to_be_bytes());
    }
    out.extend_from_slice(b);
}

fn w_bin(out: &mut Vec<u8>, b: &[u8]) {
    if b.len() <= 0xff {
        out.extend_from_slice(&[0xc4, b.len() as u8]);
    } else if b.len() <= 0xffff {
        out.push(0xc5);
        out.extend_from_slice(&(b.len() as u16).to_be_bytes());
    } else {
        out.push(0xc6);
        out.extend_from_slice(&(b.len() as u32).to_be_bytes());
    }
    out.extend_from_slice(b);
}

fn items(vm: &Runtime, v: &Value) -> R<Vec<Value>> {
    match v {
        Value::Object(o) => match vm.heap.get(*o)? {
            ObjectData::Array { elements, .. } => Ok(elements.to_vec()),
            _ => vm.list_values(*o),
        },
        _ => Ok(Vec::new()),
    }
}

fn write(e: &Engine, vm: &mut Runtime, out: &mut Vec<u8>, v: &Value, ty: &TypeHandle, depth: usize) -> R<()> {
    if depth > 64 {
        return Err(err("MessagePack nesting exceeds 64"));
    }
    let name = vm.type_name(ty)?;
    let base = name.split('`').next().unwrap_or(&name);
    if ty.is_builtin() {
        match (base, v) {
            (_, Value::Null) => out.push(0xc0),
            ("System.Boolean", x) => out.push(if x.as_i32()? != 0 { 0xc3 } else { 0xc2 }),
            ("System.UInt32", Value::I32(i)) => w_int(out, i64::from(*i as u32)),
            ("System.Byte" | "System.UInt16" | "System.Char", Value::I32(i)) => w_int(out, i64::from(*i)),
            (_, Value::I32(i)) => w_int(out, i64::from(*i)),
            ("System.UInt64", Value::I64(i)) if *i < 0 => {
                out.push(0xcf);
                out.extend_from_slice(&(*i as u64).to_be_bytes());
            }
            (_, Value::I64(i)) => w_int(out, *i),
            (_, Value::F32(f)) => {
                out.push(0xca);
                out.extend_from_slice(&f.to_be_bytes());
            }
            (_, Value::F64(f)) => {
                out.push(0xcb);
                out.extend_from_slice(&f.to_be_bytes());
            }
            ("System.String", s) => w_str(out, &String::from_utf16_lossy(&vm.string_value(s)?)),
            ("System.Version", x) => w_str(out, &vm.version_string(x)?),
            ("System.DateTime", x) => w_timestamp(out, vm.datetime_utc_ticks(x)?),
            ("System.TimeSpan", x) => w_int(out, vm.time_value_parts(x)?.0),
            ("System.Collections.Generic.HashSet" | "System.Collections.Generic.Queue" | "System.Collections.Generic.Stack", x) => {
                let elem = ty.generic_args.first().cloned().ok_or_else(|| host("collection without T"))?;
                let list = vm.collection_values(x)?.ok_or_else(|| host(format!("{name} is not a collection")))?;
                w_header(out, list.len(), 0x90, 15, 0xdc, 0xdd);
                for x in list {
                    write(e, vm, out, &x, &elem, depth + 1)?;
                }
            }
            ("System.Nullable", Value::Object(o)) => {
                let inner = ty.generic_args.first().cloned().ok_or_else(|| host("Nullable without T"))?;
                let value = match vm.heap.get(*o)? {
                    ObjectData::Boxed { value, .. } => value.clone(),
                    _ => Value::Null,
                };
                write(e, vm, out, &value, &inner, depth + 1)?;
            }
            ("System.Collections.Generic.List", _) => {
                let elem = ty.generic_args.first().cloned().ok_or_else(|| host("List without T"))?;
                let list = items(vm, v)?;
                w_header(out, list.len(), 0x90, 15, 0xdc, 0xdd);
                for x in list {
                    write(e, vm, out, &x, &elem, depth + 1)?;
                }
            }
            ("System.Collections.Generic.Dictionary", Value::Object(o)) => {
                let (k, val) = (ty.generic_args[0].clone(), ty.generic_args[1].clone());
                let entries = vm.dictionary_pairs(*o)?;
                w_header(out, entries.len(), 0x80, 15, 0xde, 0xdf);
                for (a, b) in entries {
                    write(e, vm, out, &a, &k, depth + 1)?;
                    write(e, vm, out, &b, &val, depth + 1)?;
                }
            }
            _ => {
                let rank = vm.array_rank(ty).unwrap_or(1);
                if let Some(elem) = vm.array_element_type(ty).filter(|_| (2..=4).contains(&rank)) {
                    let (lengths, values) = vm.array_dims(v)?;
                    w_header(out, rank + 1, 0x90, 15, 0xdc, 0xdd);
                    for l in &lengths {
                        w_int(out, *l as i64);
                    }
                    w_header(out, values.len(), 0x90, 15, 0xdc, 0xdd);
                    for x in values {
                        write(e, vm, out, &x, &elem, depth + 1)?;
                    }
                } else if let Some(elem) = vm.array_element_type(ty) {
                    if elem == TypeHandle::builtin(5) {
                        let object = v.as_object()?;
                        if let ObjectData::Array { elements, .. } = vm.heap.get(object)?
                            && let Some(raw) = elements.bytes()
                        {
                            w_bin(out, raw);
                        } else {
                            w_bin(out, &vm.byte_array(object)?);
                        }
                    } else {
                        let list = items(vm, v)?;
                        w_header(out, list.len(), 0x90, 15, 0xdc, 0xdd);
                        for x in list {
                            write(e, vm, out, &x, &elem, depth + 1)?;
                        }
                    }
                } else {
                    return Err(crysirror_dotnet::clr::Error::Unsupported(format!("MessagePack formatter for {name}")));
                }
            }
        }
        return Ok(());
    }
    if vm.enum_underlying(ty)?.is_some() {
        match v {
            Value::I64(i) => w_int(out, *i),
            other => w_int(out, i64::from(other.as_i32()?)),
        }
        return Ok(());
    }
    if let Some(&(_, layout, n)) = UNITY_FLOATS.iter().find(|(t, _, _)| *t == name) {
        let f = e.layouts.read(vm, layout, v)?;
        w_header(out, n, 0x90, 15, 0xdc, 0xdd);
        for x in f.iter().take(n) {
            out.push(0xca);
            out.extend_from_slice(&x.to_be_bytes());
        }
        return Ok(());
    }
    if name == "UnityEngine.Color32" {
        let f = e.layouts.read(vm, "UnityEngine.Color32", v)?;
        w_header(out, 4, 0x90, 15, 0xdc, 0xdd);
        for x in f.iter().take(4) {
            w_int(out, *x as i64);
        }
        return Ok(());
    }
    if v.is_null() {
        out.push(0xc0);
        return Ok(());
    }
    let actual = vm.runtime_type(v)?;
    let ty = if actual.is_builtin() { ty.clone() } else { actual };
    let i = info(e, vm, &ty)?;
    if let (Some(b), Value::Object(_)) = (&i.before, v) {
        vm.invoke(b.clone(), std::slice::from_ref(v))?;
    }
    let get = |vm: &mut Runtime, m: &Member| -> R<Value> {
        if let Some(f) = &m.field {
            return match v {
                Value::Object(o) => vm.read_byref(&ManagedByRef::Field { object: *o, field: f.clone().into() }),
                Value::Struct(s) => Ok(s.fields.get(f).cloned().unwrap_or(Value::Null)),
                _ => Ok(Value::Null),
            };
        }
        match (&m.getter, v) {
            (Some(g), Value::Object(_)) => Ok(vm.invoke(g.clone(), std::slice::from_ref(v))?.unwrap_or(Value::Null)),
            _ => Ok(Value::Null),
        }
    };
    if i.int_keys {
        let max = i.members.iter().filter_map(|m| match m.key { Key::Int(k) => Some(k), _ => None }).max().unwrap_or(-1);
        let n = (max + 1).max(0) as usize;
        w_header(out, n, 0x90, 15, 0xdc, 0xdd);
        let mut slots: Vec<Option<&Member>> = vec![None; n];
        for m in &i.members {
            if let Key::Int(k) = m.key {
                slots[k as usize] = Some(m);
            }
        }
        for s in slots {
            match s {
                Some(m) => {
                    let x = get(vm, m)?;
                    write(e, vm, out, &x, &m.ty, depth + 1)?;
                }
                None => out.push(0xc0),
            }
        }
    } else {
        w_header(out, i.members.len(), 0x80, 15, 0xde, 0xdf);
        for m in &i.members {
            match &m.key {
                Key::Str(s) => w_str(out, s),
                Key::Int(k) => w_int(out, *k),
            }
            let x = get(vm, m)?;
            write(e, vm, out, &x, &m.ty, depth + 1)?;
        }
    }
    Ok(())
}

/// Unwrap MessagePack-CSharp's LZ4 block extension (type 99).
fn decode_root(bytes: &[u8]) -> R<M> {
    let v = mp::decode(bytes).map_err(|e| err(format!("MessagePack: {e:#}")))?;
    if let M::Ext(99, payload) = &v {
        let mut r = mp::Reader::new(payload);
        let len = r.value().map_err(|e| err(format!("{e:#}")))?;
        let len = int(&len).max(0) as usize;
        let body = &payload[r.at..];
        let raw = lz4_flex::block::decompress(body, len).map_err(|e| err(format!("LZ4 MessagePack block: {e}")))?;
        return mp::decode(&raw).map_err(|e| err(format!("MessagePack: {e:#}")));
    }
    Ok(v)
}

/// Decode a packed System.Byte[] while borrowing the heap. The decoder
/// returns an owning tree, with no VM callbacks until the borrow is over.
/// The exact previous coercions/errors are retained for other shapes.
#[cfg(test)]
fn decode_array(vm: &Runtime, input: &Value) -> R<M> {
    decode_prepared(vm, input, None)
}

fn decode_prepared(vm: &Runtime, input: &Value, catalog: Option<&crate::player_paths::prefetch::Pipeline>) -> R<M> {
    if let Value::Object(o) = input
        && let ObjectData::Array { element_type, lengths, elements, .. } = vm.heap.get(*o)?
        && *element_type == TypeHandle::builtin(5)
        && lengths.len() == 1
        && let Some(wire) = elements.bytes()
    {
        if let Some(tree) = catalog.and_then(|c| c.take(wire)) {
            return Ok(tree);
        }
        return decode_root(wire);
    }
    decode_expanded(vm, input)
}

fn decode_expanded(vm: &Runtime, input: &Value) -> R<M> {
    let wire: Vec<u8> = crate::native::serial::array_items(vm, input)?.iter().map(|v| v.as_i32().unwrap_or(0) as u8).collect();
    decode_root(&wire)
}

pub(crate) fn install(vm: &mut Runtime, e: &Shared) {
    let owners: Vec<(usize, TypeHandle)> = vm
        .assemblies()
        .filter_map(|(id, _)| vm.find_type(id, "MessagePack.MessagePackSerializer").ok().map(|t| (id, t)))
        .collect();
    for (asm, ty) in owners {
        let methods: Vec<(u32, String, usize, bool)> = {
            let a = match vm.assembly(asm) {
                Ok(a) => a,
                Err(_) => continue,
            };
            let Ok(def) = a.type_def(ty.token) else { continue };
            def.methods
                .iter()
                .filter_map(|&t| {
                    let m = a.method(t).ok()?;
                    let first_bytes = matches!(m.signature.params.first(), Some(crysirror_dotnet::clr::metadata::TypeSig::SzArray(inner)) if **inner == crysirror_dotnet::clr::metadata::TypeSig::U1);
                    (m.signature.generic_arity == 1).then(|| (t, m.name.clone(), m.signature.params.len(), first_bytes))
                })
                .collect()
        };
        for (token, name, arity, first_bytes) in methods {
            let handle = MethodHandle::new(asm, token);
            let engine = e.clone();
            match (name.as_str(), arity, first_bytes) {
                ("Deserialize", 1 | 2, true) => {
                    let _ = vm.bind_generic_definition(&handle, move |vm, m, a| {
                        let e = &*engine;
                        let mut roots = ReadRoots::default();
                        let t = m.method_args.first().cloned().ok_or_else(|| host("Deserialize<T> without T"))?;
                        if a[0].is_null() {
                            return Err(crysirror_dotnet::clr::Error::Managed { type_name: "System.ArgumentNullException".into(), message: "bytes".into(), stack_trace: Vec::new() });
                        }
                        let tree = decode_prepared(vm, &a[0], Some(&e.catalog))?;
                        Ok(Some(read(e, vm, &tree, &t, 0, &mut roots)?))
                    });
                }
                ("Serialize", 1 | 2, false) => {
                    let _ = vm.bind_generic_definition(&handle, move |vm, m, a| {
                        let e = &*engine;
                        let _scope = e.scope();
                        let t = m.method_args.first().cloned().ok_or_else(|| host("Serialize<T> without T"))?;
                        let mut out = Vec::new();
                        write(e, vm, &mut out, &a[0], &t, 0)?;
                        Ok(Some(Value::Object(vm.new_byte_array(out)?)))
                    });
                }
                _ => {}
            }
        }
    }
    // Emitting resolvers are never reached; their static state needs no
    // dynamic assembly.
    vm.bind(MethodKey::new("MessagePack.Internal.DynamicAssembly", ".ctor", &["System.String"], false), |_, _| Ok(None));
    let _ = f32_arg;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn timestamps_round_trip_in_each_width() {
        const UNIX: i64 = 621_355_968_000_000_000;
        // 32-bit seconds, 64-bit with nanoseconds, 96-bit before 1970.
        for (ticks, header) in [(UNIX + 1_700_000_000 * 10_000_000, [0xd6u8, 0xff]), (UNIX + 1_700_000_000 * 10_000_000 + 1234, [0xd7, 0xff]), (UNIX - 10_000_000, [0xc7, 12])] {
            let mut out = Vec::new();
            w_timestamp(&mut out, ticks);
            assert_eq!(out[..2], header);
            let body = if header[0] == 0xc7 { &out[3..] } else { &out[2..] };
            assert_eq!(timestamp_ticks(body), ticks);
        }
    }
    #[test]
    #[ignore = "set CRYSIRROR_MSGPACK_BORROW_FIXTURE to the compiled MsgpackBorrowFixture.cs DLL"]
    fn native_deserialize_packed_borrow_survives_reentry_no_aliasing() -> R<()> {
        use std::sync::atomic::{AtomicUsize, Ordering};
        const LOOPS: i32 = 4096;
        const PROBE: &str = "MsgpackRootFixture.Probe";
        {
            let engine = crate::native::session::empty_engine("2018.2.21f1", [640, 480]);
            let mut vm = Runtime::new();
            let asm = vm.load_assembly(
                &std::fs::read(
                    std::env::var_os("CRYSIRROR_MSGPACK_BORROW_FIXTURE").expect("fixture path"),
                )
                .unwrap(),
            )?;
            install(&mut vm, &engine);
            let collect_count = Arc::new(AtomicUsize::new(0));
            let collect_counter = collect_count.clone();
            let collect = vm.find_method(asm, PROBE, "Collect", 0)?;
            vm.bind_generic_definition(&collect, move |vm, _, _| {
                if collect_counter.fetch_add(1, Ordering::Relaxed) % 128 == 0 {
                    vm.collect_garbage()?;
                }
                Ok(None)
            })?;
            let leaf = b"\x81\xa4Text\xa1x";
            let packet = [
                b"\x83\xa6Struct".as_slice(),
                leaf,
                b"\xa5Array\x91",
                leaf,
                b"\xa5Child",
                leaf,
            ]
            .concat();
            let input = vm.new_byte_array(packet)?;
            let input_hold = vm.root(input)?;
            let outer_scope = engine.scope();
            let sentinel = Value::Object(vm.string("frame-sentinel")?);
            engine.keep(&vm, &sentinel)?;
            let r = vm.invoke_static(
                asm,
                PROBE,
                "Run",
                &[Value::Object(input), Value::I32(LOOPS)],
            )?;
            assert_eq!(r, Some(Value::I32(LOOPS)));
            let before = engine.temp.lock().unwrap().1.len();
            let malformed = Value::Object(vm.new_byte_array(vec![0x81])?);
            assert_eq!(
                vm.invoke_static(asm, PROBE, "Malformed", &[malformed])?,
                Some(Value::I32(1))
            );
            assert!(collect_count.load(Ordering::Relaxed) >= (3 * LOOPS) as usize);
            assert_eq!(before, 1);
            let fault_packet = [b"\x81\xa5Child".as_slice(), leaf].concat();
            let fault_input = Value::Object(vm.new_byte_array(fault_packet)?);
            assert_eq!(
                vm.invoke_static(asm, PROBE, "Fault", &[fault_input])?,
                Some(Value::I32(1))
            );
            assert_eq!(engine.temp.lock().unwrap().1.len(), 1);
            vm.collect_garbage()?;
            assert_eq!(vm.get_string(sentinel.as_object()?)?, "frame-sentinel");
            let live_counts = vm.heap.live_object_count();
            assert!(
                live_counts < 1000,
                "temporary graph escaped after {LOOPS} calls: {live_counts}"
            );
            drop((input_hold, outer_scope));
            vm.collect_garbage()?;
            assert!(engine.temp.lock().unwrap().1.is_empty());
            assert!(vm.get_string(sentinel.as_object()?).is_err());
        }
        Ok(())
    }

    #[test]
    fn borrowed_packed_wire_preserves_legacy_decode_and_releases_heap_borrow() -> R<()> {
        let mut vm = Runtime::new();
        let raw = vec![0xc4, 3, 0x80, 0x00, 0xff];
        let packet = Value::Object(vm.new_byte_array(raw.clone())?);
        let root = vm.root(packet.as_object()?)?;
        let legacy = decode_expanded(&vm, &packet)?;
        let optimized = decode_array(&vm, &packet)?;
        assert_eq!(legacy, optimized);
        assert_eq!(optimized, M::Bin(vec![0x80, 0, 0xff]));
        let ObjectData::Array { elements, .. } = vm.heap.get_mut(root.object())? else {
            panic!("byte array")
        };
        elements.bytes_mut().unwrap()[2] = 0x21;
        vm.collect_garbage()?;
        assert_eq!(
            optimized,
            M::Bin(vec![0x80, 0, 0xff]),
            "result owns original bytes"
        );
        assert_eq!(
            decode_array(&vm, &packet)?,
            M::Bin(vec![0x21, 0, 0xff]),
            "reads current bytes"
        );
        for wire in [
            vec![],
            vec![0xc4],
            vec![0xc4, 2, 0xff],
            vec![0xc1],
            vec![0x81],
            vec![0xc7, 1, 99, 0xc1],
        ] {
            let damaged = Value::Object(vm.new_byte_array(wire)?);
            assert_eq!(
                decode_array(&vm, &damaged).unwrap_err().to_string(),
                decode_expanded(&vm, &damaged).unwrap_err().to_string()
            );
        }
        let mut extension = vec![u8::try_from(raw.len()).unwrap()];
        extension.extend(lz4_flex::block::compress(&raw));
        let mut compressed = vec![0xc7, u8::try_from(extension.len()).unwrap(), 99];
        compressed.extend(extension);
        let source = Value::Object(vm.new_byte_array(compressed)?);
        assert_eq!(decode_array(&vm, &source)?, decode_expanded(&vm, &source)?);
        assert_eq!(decode_array(&vm, &source)?, M::Bin(vec![0x80, 0, 0xff]));
        let int_type = vm.builtin("System.Int32");
        let coerced = Value::Object(vm.new_array(
            int_type,
            vec![Value::I32(-60), Value::I32(1), Value::I32(639)],
        )?);
        assert_eq!(
            decode_array(&vm, &coerced)?,
            decode_expanded(&vm, &coerced)?
        );
        assert_eq!(decode_array(&vm, &coerced)?, M::Bin(vec![0x7f]));
        for invalid in [Value::I32(0), Value::Null] {
            assert_eq!(
                decode_array(&vm, &invalid).unwrap_err().to_string(),
                decode_expanded(&vm, &invalid).unwrap_err().to_string()
            );
        }
        Ok(())
    }
}
