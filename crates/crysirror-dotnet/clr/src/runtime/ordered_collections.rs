//! Selected ordered collections backed by traced AVL nodes, never sorted-array
//! lookup. Comparisons finish before a structural edit; rotations invoke no IL.
use super::*;
mod api;
mod enumeration;
mod set_ops;
mod sorted_list;
#[cfg(test)]
mod tests;
mod tree;

const ROOT: u32 = 0xf960_0001;
const COUNT: u32 = 0xf960_0002;
const VERSION: u32 = 0xf960_0003;
const COMPARER: u32 = 0xf960_0004;
const KEYS: u32 = 0xf960_0005;
const VALUES: u32 = 0xf960_0006;
const SYNCROOT: u32 = 0xf960_0007;
const OWNER: u32 = 0xf960_0010;
const NODE: u32 = 0xf960_0011;
const POSITION: u32 = 0xf960_0012;
const MODE: u32 = 0xf960_0013;
const STACK: u32 = 0xf960_0014;
const KEY: u32 = 0xf960_0020;
const VALUE: u32 = 0xf960_0021;
const LEFT: u32 = 0xf960_0022;
const RIGHT: u32 = 0xf960_0023;
const PARENT: u32 = 0xf960_0024;
const HEIGHT: u32 = 0xf960_0025;
const SET: &str = "System.Collections.Generic.SortedSet`1";
const DICT: &str = "System.Collections.Generic.SortedDictionary`2";
const LIST: &str = "System.Collections.Generic.SortedList`2";
const PAIR: &str = "System.Collections.Generic.KeyValuePair`2";
const ENTRY: &str = "System.Collections.DictionaryEntry";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Set,
    Dictionary,
    Keys,
    Values,
}
fn kind(name: &str) -> Option<Kind> {
    match name {
        SET => Some(Kind::Set),
        DICT | LIST => Some(Kind::Dictionary),
        "System.Collections.Generic.SortedList`2+KeyList" => Some(Kind::Keys),
        "System.Collections.Generic.SortedList`2+ValueList" => Some(Kind::Values),
        "System.Collections.Generic.SortedDictionary`2+KeyCollection" => Some(Kind::Keys),
        "System.Collections.Generic.SortedDictionary`2+ValueCollection" => Some(Kind::Values),
        _ => None,
    }
}
pub(super) fn is_ordered_value_type(name: &str) -> bool {
    name == PAIR || name == ENTRY || name.strip_suffix("+Enumerator").and_then(kind).is_some()
}
fn field(ty: &TypeHandle, token: u32) -> FieldHandle {
    FieldHandle::new(usize::MAX, token, ty.clone())
}
fn unsupported(e: &ExternalMethod) -> Trap {
    Error::Unsupported(format!(
        "ordered collection overload {} {:?}",
        e.name, e.signature
    ))
    .into()
}
fn null(name: &str) -> Error {
    managed("System.ArgumentNullException", name)
}
fn modified() -> Error {
    managed(
        "System.InvalidOperationException",
        "ordered collection was modified",
    )
}
fn argument(message: &str) -> Error {
    managed("System.ArgumentException", message)
}
fn boolean(value: bool) -> Option<Value> {
    Some(Value::I32(i32::from(value)))
}

impl Runtime {
    /// Read-only bridge for ImmutableSortedDictionary's temporary-map
    /// constructor. Return the actual default comparer object as well, since
    /// the source comparer receives the first virtual Equals call.
    pub(crate) fn immutable_sorted_dictionary_source_comparer(
        &mut self,
        source: &Value,
    ) -> VmResult<Option<Value>> {
        let ty = self.value_type(source)?;
        if ty.is_builtin() && self.base_type_name(&ty)? == DICT && ty.generic_args.len() == 2 {
            self.ordered_comparer(source.as_object()?, &ty.generic_args[0]).map(Some)
        } else {
            Ok(None)
        }
    }
    fn ordered_generic(&mut self, name: &str, args: &[TypeHandle]) -> TypeHandle {
        let mut ty = self.builtin_type(name);
        ty.generic_args = (args.to_vec()).into();
        ty
    }
    fn ordered_element(&mut self, ty: &TypeHandle, which: Kind) -> TypeHandle {
        match which {
            Kind::Dictionary => self.ordered_generic(PAIR, &ty.generic_args),
            Kind::Values => ty.generic_args[1].clone(),
            _ => ty.generic_args[0].clone(),
        }
    }
    fn ordered_instance(&mut self, ty: TypeHandle, values: Vec<(u32, Value)>) -> Result<ObjectRef> {
        let fields = values
            .into_iter()
            .map(|(token, value)| (field(&ty, token), value))
            .collect();
        self.heap.allocate(ObjectData::Instance { ty, fields })
    }
    fn ordered_get(&self, object: ObjectRef, token: u32) -> Result<Value> {
        match self.heap.get(object)? {
            ObjectData::Instance { ty, fields } => fields
                .get(&field(ty, token))
                .cloned()
                .ok_or_else(|| invalid("ordered collection is uninitialized")),
            _ => Err(invalid("ordered collection requires an instance")),
        }
    }
    fn ordered_put(&mut self, object: ObjectRef, token: u32, value: Value) -> Result<()> {
        match self.heap.get_mut(object)? {
            ObjectData::Instance { ty, fields } => {
                fields.insert(field(ty, token), value);
                Ok(())
            }
            _ => Err(invalid("ordered collection requires an instance")),
        }
    }
    fn ordered_number(&self, object: ObjectRef, token: u32) -> Result<i32> {
        self.ordered_get(object, token)?.as_i32()
    }
    fn ordered_link(&self, object: ObjectRef, token: u32) -> Result<Option<ObjectRef>> {
        match self.ordered_get(object, token)? {
            Value::Null => Ok(None),
            value => Ok(Some(value.as_object()?)),
        }
    }
    fn ordered_set_link(
        &mut self,
        object: ObjectRef,
        token: u32,
        value: Option<ObjectRef>,
    ) -> Result<()> {
        self.ordered_put(
            object,
            token,
            value.map(Value::Object).unwrap_or(Value::Null),
        )
    }
    fn ordered_bump(&mut self, object: ObjectRef) -> Result<()> {
        let version = self.ordered_number(object, VERSION)?.wrapping_add(1);
        self.ordered_put(object, VERSION, Value::I32(version))
    }
    fn ordered_work(&mut self) -> VmResult<()> {
        self.steps = self.steps.checked_add(1).ok_or_else(|| {
            Error::ResourceLimit("ordered collection execution budget overflow".into())
        })?;
        if self
            .config
            .max_steps
            .is_some_and(|limit| self.steps > limit)
        {
            return Err(Error::ResourceLimit(
                "ordered collection exhausted the execution budget".into(),
            )
            .into());
        }
        self.thread_safepoint()?;
        Ok(())
    }
    fn ordered_signature(
        &mut self,
        e: &ExternalMethod,
        args: &[Value],
        params: &[TypeHandle],
        result: &TypeHandle,
    ) -> bool {
        if !e.signature.has_this
            || e.signature.explicit_this
            || e.signature.generic_arity != 0
            || !e.method_args.is_empty()
            || e.signature.calling_convention != 0
            || e.signature.sentinel.is_some()
            || e.signature.params.len() != params.len()
            || args.len() != params.len() + 1
        {
            return false;
        }
        for (signature, expected) in e.signature.params.iter().zip(params) {
            if self
                .resolve_sig(e.assembly, signature, &e.owner.generic_args, &[])
                .as_ref()
                .ok()
                != Some(expected)
            {
                return false;
            }
        }
        self.resolve_sig(
            e.assembly,
            &e.signature.return_type,
            &e.owner.generic_args,
            &[],
        )
        .as_ref()
        .ok()
            == Some(result)
    }
    fn ordered_enum_signature(
        &mut self,
        e: &ExternalMethod,
        args: &[Value],
        ty: &TypeHandle,
        element: &TypeHandle,
    ) -> bool {
        let owner = self.base_type_name(&e.owner).unwrap_or_default();
        let result = if e.assembly == usize::MAX
            && e.signature.return_type == TypeSig::Object
            && matches!(
                owner.as_str(),
                "System.Collections.IEnumerable" | "System.Collections.Generic.IEnumerable`1"
            ) {
            TypeHandle::builtin(28)
        } else if e.owner == *ty && !self.base_type_name(ty).unwrap_or_default().starts_with(LIST) {
            self.ordered_generic(
                &(self.base_type_name(ty).unwrap_or_default() + "+Enumerator"),
                &ty.generic_args,
            )
        } else if owner == "System.Collections.IDictionary" {
            self.builtin_type("System.Collections.IDictionaryEnumerator")
        } else if e.owner.generic_args.is_empty() {
            self.builtin_type("System.Collections.IEnumerator")
        } else {
            let item = if owner == "System.Collections.Generic.IEnumerable`1" {
                e.owner.generic_args[0].clone()
            } else {
                element.clone()
            };
            self.ordered_generic("System.Collections.Generic.IEnumerator`1", &[item])
        };
        self.ordered_signature(e, args, &[], &result)
    }
    pub(crate) fn ordered_collections_default_value(
        &mut self,
        ty: &TypeHandle,
    ) -> Result<Option<Value>> {
        if !ty.is_builtin() {
            return Ok(None);
        }
        let name = self.base_type_name(ty)?;
        if name == PAIR && ty.generic_args.len() == 2 {
            let a = self.default_value(&ty.generic_args[0])?;
            let b = self.default_value(&ty.generic_args[1])?;
            return Ok(Some(self.ordered_pair(ty, a, b)));
        }
        if name == ENTRY && ty.generic_args.is_empty() {
            return Ok(Some(self.ordered_pair(ty, Value::Null, Value::Null)));
        }
        if name.strip_suffix("+Enumerator").and_then(kind).is_some() {
            return Ok(Some(Value::Struct(Box::new(StructValue {
                ty: ty.clone(),
                fields: crate::value::FieldMap::from_iter([
                    (field(ty, OWNER), Value::Null),
                    (field(ty, NODE), Value::Null),
                    (field(ty, POSITION), Value::I32(0)),
                    (field(ty, VERSION), Value::I32(0)),
                    (field(ty, MODE), Value::I32(0)),
                    (field(ty, STACK), Value::Null),
                ]),
            }))));
        }
        Ok(None)
    }
    pub(crate) fn ordered_collections_call(
        &mut self,
        e: &ExternalMethod,
        args: &[Value],
    ) -> Option<VmResult<Option<Value>>> {
        let declared = self.base_type_name(&e.owner).ok()?;
        let actual = if e.signature.has_this {
            self.value_type(&self.deref(args.first()?).ok()?).ok()?
        } else {
            e.owner.clone()
        };
        if !actual.is_builtin() {
            return None;
        }
        let name = self.base_type_name(&actual).ok()?;
        if matches!(declared.as_str(), "System.Object" | "System.ValueType") {
            return None;
        }
        let is_pair = name == PAIR || name == ENTRY;
        let is_enum = name.ends_with("+Enumerator");
        let which = kind(&name).or_else(|| name.strip_suffix("+Enumerator").and_then(kind));
        if !is_pair && which.is_none() {
            return None;
        }
        let good_shape = if name == ENTRY {
            actual.generic_args.is_empty()
        } else if name == PAIR || which != Some(Kind::Set) {
            actual.generic_args.len() == 2
        } else {
            actual.generic_args.len() == 1
        };
        if !good_shape
            || (e.owner != actual && !self.type_assignable(&actual, &e.owner).unwrap_or(false))
        {
            return Some(Err(unsupported(e)));
        }
        let mark = self.transient_roots.len();
        self.transient_roots.extend_from_slice(args);
        let result = if is_pair {
            self.ordered_pair_call(e, args, &actual, name == ENTRY)
        } else if is_enum {
            self.ordered_enum_call(e, args, &actual, which.unwrap())
        } else {
            self.ordered_api_call(e, args, &actual, which.unwrap())
        };
        self.transient_roots.truncate(mark);
        Some(result)
    }
    // These are synthetic fields owned by this runtime. No assumption about
    // the ABI or private field names of a managed assembly is involved.
    pub(super) fn numeric_entry_layout(
        &mut self, pair: &TypeHandle,
    ) -> Option<std::sync::Arc<crate::value::PackedLayout>> {
        use crate::value::{PackedKind, PackedLayout, PackedScalar};
        use std::sync::Arc;
        let [key, value] = pair.generic_args.as_slice() else { return None };
        if *key != TypeHandle::builtin(8) {
            return None;
        }
        let (slot, kind) = if *value == TypeHandle::builtin(8) {
            (0, PackedScalar::I32)
        } else if *value == TypeHandle::builtin(12) {
            (1, PackedScalar::F32)
        } else {
            return None;
        };
        let layout = self.numeric_entries[slot].get_or_insert_with(|| {
            Arc::new(PackedLayout {
                ty: pair.clone(),
                size: 8,
                kind: PackedKind::Fields(vec![
                    (field(pair, KEY), 0, Arc::new(PackedLayout::scalar(key.clone(), PackedScalar::I32))),
                    (field(pair, VALUE), 4, Arc::new(PackedLayout::scalar(value.clone(), kind))),
                ]),
            })
        });
        (layout.ty == *pair).then(|| layout.clone())
    }
    pub(crate) fn ordered_pair(&self, ty: &TypeHandle, key: Value, value: Value) -> Value {
        Value::Struct(Box::new(StructValue {
            ty: ty.clone(),
            fields: crate::value::FieldMap::from_iter([(field(ty, KEY), key), (field(ty, VALUE), value)]),
        }))
    }
    fn ordered_record(&self, value: &Value) -> Result<StructValue> {
        match self.deref(value)? {
            Value::Struct(record) => Ok(*record),
            Value::Object(object) => match self.heap.get(object)? {
                ObjectData::Boxed {
                    value: Value::Struct(record),
                    ..
                } => Ok((**record).clone()),
                _ => Err(invalid("ordered value requires a boxed struct")),
            },
            _ => Err(invalid("ordered value requires a struct")),
        }
    }
    fn ordered_write_record(&mut self, receiver: &Value, record: StructValue) -> Result<()> {
        let value = Value::Struct(Box::new(record));
        match receiver {
            Value::ByRef(reference) => self.write_byref(reference, value),
            Value::Object(object) => match self.heap.get_mut(*object)? {
                ObjectData::Boxed { value: target, .. } => {
                    *target = value;
                    Ok(())
                }
                _ => Err(invalid("ordered value needs boxed storage")),
            },
            _ => Err(invalid("ordered value needs an addressable receiver")),
        }
    }
    pub(crate) fn ordered_pair_parts(
        &self,
        value: &Value,
        ty: &TypeHandle,
    ) -> Result<(Value, Value)> {
        let owned;
        let record = match value {
            Value::Struct(record) => record.as_ref(),
            _ => {
                owned = self.ordered_record(value)?;
                &owned
            }
        };
        if record.ty != *ty {
            return Err(argument("key/value pair type mismatch"));
        }
        Ok((
            record
                .fields
                .get(&field(ty, KEY))
                .cloned()
                .ok_or_else(|| invalid("pair key is absent"))?,
            record
                .fields
                .get(&field(ty, VALUE))
                .cloned()
                .ok_or_else(|| invalid("pair value is absent"))?,
        ))
    }
    fn ordered_pair_call(
        &mut self,
        e: &ExternalMethod,
        args: &[Value],
        ty: &TypeHandle,
        entry: bool,
    ) -> VmResult<Option<Value>> {
        if e.owner != *ty {
            return Err(unsupported(e));
        }
        let key = if entry {
            TypeHandle::builtin(28)
        } else {
            ty.generic_args[0].clone()
        };
        let value = if entry {
            TypeHandle::builtin(28)
        } else {
            ty.generic_args[1].clone()
        };
        let void = TypeHandle::builtin(1);
        let valid = match e.name.as_str() {
            ".ctor" => self.ordered_signature(e, args, &[key.clone(), value.clone()], &void),
            "get_Key" => self.ordered_signature(e, args, &[], &key),
            "get_Value" => self.ordered_signature(e, args, &[], &value),
            "set_Key" if entry => {
                self.ordered_signature(e, args, std::slice::from_ref(&key), &void)
            }
            "set_Value" if entry => {
                self.ordered_signature(e, args, std::slice::from_ref(&value), &void)
            }
            "Deconstruct" if !entry => {
                let a = self.compound_type(key.clone(), CompoundTypeKind::ByRef)?;
                let b = self.compound_type(value.clone(), CompoundTypeKind::ByRef)?;
                self.ordered_signature(e, args, &[a, b], &void)
            }
            _ => false,
        };
        if !valid {
            return Err(unsupported(e));
        }
        let mut record = self.ordered_record(&args[0])?;
        match e.name.as_str() {
            ".ctor" => {
                record.fields.insert(field(ty, KEY), args[1].clone());
                record.fields.insert(field(ty, VALUE), args[2].clone());
                self.ordered_write_record(&args[0], record)?;
                Ok(None)
            }
            "get_Key" => Ok(Some(
                record
                    .fields
                    .get(&field(ty, KEY))
                    .cloned()
                    .unwrap_or(self.default_value(&key)?),
            )),
            "get_Value" => Ok(Some(
                record
                    .fields
                    .get(&field(ty, VALUE))
                    .cloned()
                    .unwrap_or(self.default_value(&value)?),
            )),
            "set_Key" | "set_Value" => {
                record.fields.insert(
                    field(ty, if e.name == "set_Key" { KEY } else { VALUE }),
                    args[1].clone(),
                );
                self.ordered_write_record(&args[0], record)?;
                Ok(None)
            }
            "Deconstruct" => {
                let (a, b) = self.ordered_pair_parts(&args[0], ty)?;
                let (Value::ByRef(ka), Value::ByRef(vb)) = (&args[1], &args[2]) else {
                    return Err(invalid("deconstruct requires byrefs").into());
                };
                self.write_byref(ka, a)?;
                self.write_byref(vb, b)?;
                Ok(None)
            }
            _ => unreachable!(),
        }
    }
}
