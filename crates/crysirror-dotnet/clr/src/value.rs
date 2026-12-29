//! Managed values and identities shared by the interpreter and future backends.
//!
//! A metadata token is meaningful only in its assembly. Managed object handles
//! additionally carry a heap identity and generation; they are not native
//! addresses. Interior references preserve their owner so the collector can
//! retain it without interpreting an integer as a pointer.

use crate::fast_hash::HashMap;
use std::sync::Arc;

mod elements;
pub use elements::{Elements, Packed, PackedKind, PackedLayout, PackedScalar};

use crate::{Error, Result};

pub type AssemblyId = usize;

/// The identity of a constructed managed type.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct TypeHandle {
    pub assembly: AssemblyId,
    pub token: u32,
    pub generic_args: TypeArgs,
}

/// Generic arguments of a [`TypeHandle`]. Handles are cloned on every
/// type query, so the arguments are shared (copy on write) and the common
/// empty case holds no allocation. Reads and writes go through `Vec`.
#[derive(Clone, Default)]
pub struct TypeArgs(Option<Arc<Vec<TypeHandle>>>);

static NO_TYPE_ARGS: Vec<TypeHandle> = Vec::new();

impl std::ops::Deref for TypeArgs {
    type Target = Vec<TypeHandle>;
    #[inline]
    fn deref(&self) -> &Vec<TypeHandle> {
        self.0.as_deref().unwrap_or(&NO_TYPE_ARGS)
    }
}
impl std::ops::DerefMut for TypeArgs {
    fn deref_mut(&mut self) -> &mut Vec<TypeHandle> {
        Arc::make_mut(self.0.get_or_insert_with(Default::default))
    }
}
impl From<Vec<TypeHandle>> for TypeArgs {
    #[inline]
    fn from(v: Vec<TypeHandle>) -> Self {
        Self((!v.is_empty()).then(|| Arc::new(v)))
    }
}
impl From<&[TypeHandle]> for TypeArgs {
    fn from(v: &[TypeHandle]) -> Self {
        v.to_vec().into()
    }
}
impl FromIterator<TypeHandle> for TypeArgs {
    fn from_iter<I: IntoIterator<Item = TypeHandle>>(iter: I) -> Self {
        iter.into_iter().collect::<Vec<_>>().into()
    }
}
impl IntoIterator for TypeArgs {
    type Item = TypeHandle;
    type IntoIter = std::vec::IntoIter<TypeHandle>;
    fn into_iter(self) -> Self::IntoIter {
        self.0.map(Arc::unwrap_or_clone).unwrap_or_default().into_iter()
    }
}
impl<'a> IntoIterator for &'a TypeArgs {
    type Item = &'a TypeHandle;
    type IntoIter = std::slice::Iter<'a, TypeHandle>;
    fn into_iter(self) -> Self::IntoIter {
        self.iter()
    }
}
impl PartialEq for TypeArgs {
    #[inline]
    fn eq(&self, other: &Self) -> bool {
        match (&self.0, &other.0) {
            (Some(a), Some(b)) => Arc::ptr_eq(a, b) || a == b,
            (None, None) => true,
            // DerefMut can leave allocated storage empty after clear, pop or
            // retain. Type identity and hashing depend only on the arguments.
            (Some(args), None) | (None, Some(args)) => args.is_empty(),
        }
    }
}
impl Eq for TypeArgs {}
impl PartialEq<Vec<TypeHandle>> for TypeArgs {
    fn eq(&self, other: &Vec<TypeHandle>) -> bool {
        **self == *other
    }
}
impl PartialEq<[TypeHandle]> for TypeArgs {
    fn eq(&self, other: &[TypeHandle]) -> bool {
        self.as_slice() == other
    }
}
impl<const N: usize> PartialEq<[TypeHandle; N]> for TypeArgs {
    fn eq(&self, other: &[TypeHandle; N]) -> bool {
        self.as_slice() == other.as_slice()
    }
}
impl PartialEq<&[TypeHandle]> for TypeArgs {
    fn eq(&self, other: &&[TypeHandle]) -> bool {
        self.as_slice() == *other
    }
}
impl PartialEq<TypeArgs> for Vec<TypeHandle> {
    fn eq(&self, other: &TypeArgs) -> bool {
        *self == **other
    }
}
impl From<TypeArgs> for Vec<TypeHandle> {
    fn from(v: TypeArgs) -> Self {
        v.0.map(Arc::unwrap_or_clone).unwrap_or_default()
    }
}
impl std::hash::Hash for TypeArgs {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        (**self).hash(state)
    }
}
impl std::fmt::Debug for TypeArgs {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        (**self).fmt(f)
    }
}

impl TypeHandle {
    pub fn new(assembly: AssemblyId, token: u32) -> Self {
        Self {
            assembly,
            token,
            generic_args: TypeArgs::default(),
        }
    }

    /// Built-in types use their CLI element-type code as the token.
    pub fn builtin(element_type: u32) -> Self {
        Self::new(usize::MAX, element_type)
    }

    /// Boolean, Char, the integer and floating-point types and the native
    /// integers: values that never hold references.
    #[inline]
    pub fn is_primitive_scalar(&self) -> bool {
        self.is_builtin() && self.generic_args.is_empty() && matches!(self.token, 2..=13 | 24 | 25)
    }
    pub fn is_builtin(&self) -> bool {
        self.assembly == usize::MAX
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct MethodHandle {
    pub assembly: AssemblyId,
    pub token: u32,
    pub type_args: TypeArgs,
    pub method_args: TypeArgs,
}

impl MethodHandle {
    pub fn new(assembly: AssemblyId, token: u32) -> Self {
        Self {
            assembly,
            token,
            type_args: (Vec::new()).into(),
            method_args: (Vec::new()).into(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct FieldHandle {
    pub assembly: AssemblyId,
    pub token: u32,
    pub owner: TypeHandle,
}

impl FieldHandle {
    pub fn new(assembly: AssemblyId, token: u32, owner: TypeHandle) -> Self {
        Self {
            assembly,
            token,
            owner,
        }
    }
}

/// An opaque managed identity, checked on every heap access.
///
/// Copying this value does not root the object. Host callers that retain an
/// object across a collection must use [`crate::heap::RootedObject`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ObjectRef {
    pub heap_id: u32,
    pub slot: u32,
    pub generation: u32,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum RuntimeToken {
    Type(Arc<TypeHandle>),
    Method(Arc<MethodHandle>),
    Field(Arc<FieldHandle>),
}

/// An interior managed reference, separate from ordinary object references.
///
/// Frame ids prevent a reference to a returned frame from accidentally naming
/// a new frame at the same depth. The executor must validate frame liveness
/// and include live frame/static values in the roots passed to the collector.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum ManagedByRef {
    Argument {
        frame: u64,
        index: usize,
    },
    Local {
        frame: u64,
        index: usize,
    },
    Field {
        object: ObjectRef,
        field: Arc<FieldHandle>,
    },
    ArrayElement {
        array: ObjectRef,
        index: usize,
    },
    /// An immutable UTF-16 location used by string-backed `ReadOnlySpan<char>`.
    StringElement {
        string: ObjectRef,
        index: usize,
    },
    MemoryView(Box<MemoryView>),
    Reinterpreted(Box<Reinterpreted>),
    /// A typed location in a checked native allocation or active pin mirror.
    /// Zero represents a null byref and may be compared without dereferencing.
    Native {
        address: usize,
        element: Arc<TypeHandle>,
        read_only: bool,
    },
    Static(Arc<FieldHandle>),
    /// A thread-relative static address captures the originating managed thread.
    /// It must not silently retarget another thread after an execution handoff.
    ThreadStatic {
        thread_id: u64,
        field: Arc<FieldHandle>,
    },
    Boxed(ObjectRef),
    StructField {
        parent: Box<ManagedByRef>,
        field: Arc<FieldHandle>,
    },
}

/// A typed, native-endian byte view into an existing reference-free array
/// (or immutable UTF-16 string). The runtime validates both cached layouts
/// and the owner's identity before every access; this is never a pointer
/// into Rust's `Value` representation or an independent backing copy.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct MemoryView {
    pub owner: ObjectRef,
    pub source_element: TypeHandle,
    pub target_element: TypeHandle,
    pub byte_offset: usize,
    pub read_only: bool,
}
impl From<MemoryView> for ManagedByRef {
    fn from(view: MemoryView) -> Self {
        Self::MemoryView(Box::new(view))
    }
}

/// A byte reinterpretation of a live local, field, box or other managed
/// location. The source address, not a copied value, owns its lifetime.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Reinterpreted {
    pub base: ManagedByRef,
    pub source_element: TypeHandle,
    pub target_element: TypeHandle,
    pub byte_offset: isize,
    pub read_only: bool,
}
impl ManagedByRef {
    /// Declared element of a native address or byte view.
    pub(crate) fn view_element(&self) -> Option<&TypeHandle> {
        match self {
            Self::Native { element, .. } => Some(element),
            Self::MemoryView(view) => Some(&view.target_element),
            Self::Reinterpreted(view) => Some(&view.target_element),
            _ => None,
        }
    }
}
impl From<Reinterpreted> for ManagedByRef {
    fn from(view: Reinterpreted) -> Self {
        Self::Reinterpreted(Box::new(view))
    }
}

// Evaluation stacks, locals, fields and reference arrays all store `Value`s,
// so its size bounds both interpreter speed and managed memory. Addresses of
// locals, arguments and array elements must also stay allocation-free.
const _: () = assert!(size_of::<Value>() == 24 && size_of::<ManagedByRef>() == 24);

/// Field values, or an immutable zero template shared until its first write.
#[derive(Clone, Debug)]
enum FieldValues {
    Owned(Vec<Value>),
    Frozen(Arc<Vec<Value>>),
}
impl Default for FieldValues {
    fn default() -> Self {
        Self::Owned(Vec::new())
    }
}
impl FieldValues {
    fn into_vec(self) -> Vec<Value> {
        match self {
            Self::Owned(v) => v,
            Self::Frozen(v) => Arc::unwrap_or_clone(v),
        }
    }
}
impl std::ops::Deref for FieldValues {
    type Target = Vec<Value>;
    #[inline]
    fn deref(&self) -> &Vec<Value> {
        match self {
            Self::Owned(v) => v,
            Self::Frozen(v) => v,
        }
    }
}
impl std::ops::DerefMut for FieldValues {
    #[inline]
    fn deref_mut(&mut self) -> &mut Vec<Value> {
        if let Self::Frozen(v) = self {
            *self = Self::Owned(v.as_ref().clone());
        }
        let Self::Owned(v) = self else { unreachable!() };
        v
    }
}

/// The field handles of a [`FieldMap`]. Instances cloned from one type
/// template share a single table; adding or removing a field copies it.
#[derive(Clone, Debug, Default)]
struct FieldKeys(Option<Arc<Vec<FieldHandle>>>);
impl FieldKeys {
    fn new(keys: Vec<FieldHandle>) -> Self {
        Self((!keys.is_empty()).then(|| Arc::new(keys)))
    }
    fn edit(&mut self) -> &mut Vec<FieldHandle> {
        Arc::make_mut(self.0.get_or_insert_with(Default::default))
    }
    fn same(&self, other: &Self) -> bool {
        match (&self.0, &other.0) {
            (Some(a), Some(b)) => Arc::ptr_eq(a, b),
            (None, None) => true,
            _ => false,
        }
    }
}
impl std::ops::Deref for FieldKeys {
    type Target = [FieldHandle];
    #[inline]
    fn deref(&self) -> &[FieldHandle] {
        self.0.as_deref().map_or(&[], Vec::as_slice)
    }
}

/// Instance and value-type field storage. A type has few fields and their
/// handles share an owner, so a token-first linear scan replaces hashing the
/// whole handle (owner generic arguments included) on every access.
/// Iteration is in insertion order; equality ignores order.
///
/// `keys` and `values` always have the same length.
#[derive(Clone, Debug, Default)]
pub struct FieldMap {
    keys: FieldKeys,
    values: FieldValues,
}

impl PartialEq for FieldMap {
    fn eq(&self, other: &Self) -> bool {
        if self.keys.same(&other.keys) {
            return *self.values == *other.values;
        }
        self.len() == other.len()
            && self
                .iter()
                .all(|(k, v)| other.get(k).is_some_and(|w| w == v))
    }
}

impl FieldMap {
    // Freeze only validated immutable templates. A mutable borrow, including
    // an interior managed byref, always thaws a private copy first.
    pub(crate) fn freeze(&mut self) {
        if self.is_empty() || matches!(self.values, FieldValues::Frozen(_)) {
            return;
        }
        for v in self.values.iter_mut() {
            if let Value::Struct(s) = v {
                s.fields.freeze();
            }
        }
        self.values = FieldValues::Frozen(Arc::new(
            std::mem::take(&mut self.values).into_vec(),
        ));
    }
    pub(crate) fn shares_template(&self, template: &Self) -> bool {
        matches!((&self.values,&template.values),(FieldValues::Frozen(a),FieldValues::Frozen(b)) if Arc::ptr_eq(a,b))
    }

    pub fn new() -> Self {
        Self::default()
    }
    pub fn with_capacity(capacity: usize) -> Self {
        Self {
            keys: FieldKeys((capacity != 0).then(|| Arc::new(Vec::with_capacity(capacity)))),
            values: FieldValues::Owned(Vec::with_capacity(capacity)),
        }
    }
    fn push(&mut self, key: FieldHandle, value: Value) {
        self.keys.edit().push(key);
        self.values.push(value);
    }
    #[inline]
    fn position(&self, key: &FieldHandle) -> Option<usize> {
        self.position_parts(key.assembly, key.token, &key.owner)
    }
    #[inline]
    fn position_parts(&self, assembly: AssemblyId, token: u32, owner: &TypeHandle) -> Option<usize> {
        // Synthetic dictionary fields and many managed layouts are dense.
        // Check the entire identity, even at the predicted offset.
        let matches = |f: &FieldHandle| f.token == token && f.assembly == assembly && &f.owner == owner;
        let keys = &*self.keys;
        let first = keys.first()?;
        let pos = token.wrapping_sub(first.token) as usize;
        if keys.get(pos).is_some_and(matches) {
            return Some(pos);
        }
        keys.iter().position(matches)
    }
    #[inline]
    pub(crate) fn synthetic(&self, owner: &TypeHandle, token: u32) -> Option<&Value> {
        self.position_parts(usize::MAX, token, owner).map(|i| &self.values[i])
    }
    #[inline]
    pub(crate) fn set_synthetic(&mut self, owner: &TypeHandle, token: u32, value: Value) {
        if let Some(i) = self.position_parts(usize::MAX, token, owner) {
            self.values[i] = value;
        } else {
            self.push(FieldHandle::new(usize::MAX, token, owner.clone()), value);
        }
    }
    #[inline]
    pub fn get(&self, key: &FieldHandle) -> Option<&Value> {
        self.position(key).map(|i| &self.values[i])
    }
    /// `get` that first tries a position seen before for this field, and
    /// reports where the field is.
    #[inline]
    pub(crate) fn get_hinted(&self, hint: usize, key: &FieldHandle) -> Option<(usize, &Value)> {
        let at = match self.keys.get(hint) {
            Some(k) if k == key => hint,
            _ => self.position(key)?,
        };
        Some((at, &self.values[at]))
    }
    #[inline]
    pub(crate) fn get_hinted_mut(&mut self, hint: usize, key: &FieldHandle) -> Option<&mut Value> {
        let at = self.get_hinted(hint, key)?.0;
        Some(&mut self.values[at])
    }
    #[inline]
    pub fn get_mut(&mut self, key: &FieldHandle) -> Option<&mut Value> {
        self.position(key).map(|i| &mut self.values[i])
    }
    pub fn insert(&mut self, key: FieldHandle, value: Value) -> Option<Value> {
        match self.position(&key) {
            Some(i) => Some(std::mem::replace(&mut self.values[i], value)),
            None => {
                self.push(key, value);
                None
            }
        }
    }
    pub fn remove(&mut self, key: &FieldHandle) -> Option<Value> {
        self.position(key).map(|i| {
            self.keys.edit().remove(i);
            self.values.remove(i)
        })
    }
    pub fn contains_key(&self, key: &FieldHandle) -> bool {
        self.position(key).is_some()
    }
    pub fn entry_or_insert(&mut self, key: FieldHandle, value: Value) -> &mut Value {
        let i = match self.position(&key) {
            Some(i) => i,
            None => {
                self.push(key, value);
                self.values.len() - 1
            }
        };
        &mut self.values[i]
    }
    pub fn len(&self) -> usize {
        self.values.len()
    }
    pub fn is_empty(&self) -> bool {
        self.values.is_empty()
    }
    pub fn clear(&mut self) {
        self.keys = FieldKeys::default();
        self.values.clear();
    }
    pub fn capacity(&self) -> usize {
        self.values.capacity()
    }
    pub fn try_reserve(
        &mut self,
        additional: usize,
    ) -> std::result::Result<(), std::collections::TryReserveError> {
        self.values.try_reserve(additional)?;
        // A shared table is copied, at its new size, by the insertion itself.
        match self.keys.0.as_mut().map(Arc::get_mut) {
            Some(Some(keys)) => keys.try_reserve(additional),
            _ => Ok(()),
        }
    }
    pub fn iter(&self) -> impl Iterator<Item = (&FieldHandle, &Value)> + Clone {
        self.keys.iter().zip(self.values.iter())
    }
    pub fn iter_mut(&mut self) -> impl Iterator<Item = (&FieldHandle, &mut Value)> {
        self.keys.iter().zip(self.values.iter_mut())
    }
    pub fn keys(&self) -> impl Iterator<Item = &FieldHandle> + Clone {
        self.keys.iter()
    }
    pub fn values(&self) -> impl Iterator<Item = &Value> + Clone {
        self.values.iter()
    }
    pub fn values_mut(&mut self) -> impl Iterator<Item = &mut Value> {
        self.values.iter_mut()
    }
    pub fn retain(&mut self, mut keep: impl FnMut(&FieldHandle, &mut Value) -> bool) {
        let kept: Vec<bool> = self.iter_mut().map(|(k, v)| keep(k, v)).collect();
        if kept.iter().all(|k| *k) {
            return;
        }
        let mut flags = kept.iter();
        self.keys.edit().retain(|_| *flags.next().unwrap());
        let mut flags = kept.iter();
        self.values.retain(|_| *flags.next().unwrap());
    }
}

impl std::ops::Index<&FieldHandle> for FieldMap {
    type Output = Value;
    fn index(&self, key: &FieldHandle) -> &Value {
        self.get(key).expect("field is present")
    }
}

impl IntoIterator for FieldMap {
    type Item = (FieldHandle, Value);
    type IntoIter = std::iter::Zip<std::vec::IntoIter<FieldHandle>, std::vec::IntoIter<Value>>;
    fn into_iter(self) -> Self::IntoIter {
        let keys = self.keys.0.map(Arc::unwrap_or_clone).unwrap_or_default();
        keys.into_iter().zip(self.values.into_vec())
    }
}

impl<'a> IntoIterator for &'a FieldMap {
    type Item = (&'a FieldHandle, &'a Value);
    type IntoIter = std::iter::Zip<std::slice::Iter<'a, FieldHandle>, std::slice::Iter<'a, Value>>;
    fn into_iter(self) -> Self::IntoIter {
        self.keys.iter().zip(self.values.iter())
    }
}

impl<'a> IntoIterator for &'a mut FieldMap {
    type Item = (&'a FieldHandle, &'a mut Value);
    type IntoIter = std::iter::Zip<std::slice::Iter<'a, FieldHandle>, std::slice::IterMut<'a, Value>>;
    fn into_iter(self) -> Self::IntoIter {
        self.keys.iter().zip(self.values.iter_mut())
    }
}

impl FromIterator<(FieldHandle, Value)> for FieldMap {
    fn from_iter<I: IntoIterator<Item = (FieldHandle, Value)>>(iter: I) -> Self {
        let mut map = Self::new();
        map.extend(iter);
        map
    }
}

impl Extend<(FieldHandle, Value)> for FieldMap {
    fn extend<I: IntoIterator<Item = (FieldHandle, Value)>>(&mut self, iter: I) {
        for (k, v) in iter {
            self.insert(k, v);
        }
    }
}

impl From<HashMap<FieldHandle, Value>> for FieldMap {
    fn from(map: HashMap<FieldHandle, Value>) -> Self {
        // The source is already unique. Its exact length avoids reserving
        // spare (handle, Value) slots on every instance of the managed type.
        let mut entries: Vec<_> = map.into_iter().collect();
        entries.sort_unstable_by_key(|(field, _)| (field.assembly, field.token));
        let (keys, values) = entries.into_iter().unzip();
        Self { keys: FieldKeys::new(keys), values: FieldValues::Owned(values) }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct StructValue {
    pub ty: TypeHandle,
    pub fields: FieldMap,
}

impl StructValue {
    pub fn new(ty: TypeHandle) -> Self {
        Self {
            ty,
            fields: FieldMap::new(),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Value {
    I32(i32),
    I64(i64),
    F32(f32),
    F64(f64),
    NativeInt(isize),
    Null,
    Object(ObjectRef),
    Struct(Box<StructValue>),
    ByRef(ManagedByRef),
    MethodPtr(Arc<MethodHandle>),
    Token(RuntimeToken),
}

impl Value {
    pub fn kind(&self) -> &'static str {
        match self {
            Self::I32(_) => "int32",
            Self::I64(_) => "int64",
            Self::F32(_) => "float32",
            Self::F64(_) => "float64",
            Self::NativeInt(_) => "native int",
            Self::Null => "null",
            Self::Object(_) => "object",
            Self::Struct(_) => "value type",
            Self::ByRef(_) => "managed byref",
            Self::MethodPtr(_) => "method pointer",
            Self::Token(_) => "runtime token",
        }
    }

    fn mismatch(&self, expected: &str) -> Error {
        Error::InvalidProgram(format!("expected {expected}, received {}", self.kind()))
    }

    pub fn as_i32(&self) -> Result<i32> {
        match self {
            Self::I32(value) => Ok(*value),
            _ => Err(self.mismatch("int32")),
        }
    }

    pub fn as_i64(&self) -> Result<i64> {
        match self {
            Self::I64(value) => Ok(*value),
            _ => Err(self.mismatch("int64")),
        }
    }

    pub fn as_f32(&self) -> Result<f32> {
        match self {
            Self::F32(value) => Ok(*value),
            _ => Err(self.mismatch("float32")),
        }
    }

    pub fn as_f64(&self) -> Result<f64> {
        match self {
            Self::F64(value) => Ok(*value),
            _ => Err(self.mismatch("float64")),
        }
    }

    pub fn as_native_int(&self) -> Result<isize> {
        match self {
            Self::NativeInt(value) => Ok(*value),
            _ => Err(self.mismatch("native int")),
        }
    }

    pub fn as_object(&self) -> Result<ObjectRef> {
        match self {
            Self::Object(object) => Ok(*object),
            Self::Null => Err(Error::Managed {
                type_name: "System.NullReferenceException".into(),
                message: "Object reference not set to an instance of an object.".into(),
                stack_trace: Vec::new(),
            }),
            _ => Err(self.mismatch("object reference")),
        }
    }

    pub fn object_ref(&self) -> Option<ObjectRef> {
        match self {
            Self::Object(object) => Some(*object),
            _ => None,
        }
    }

    pub fn is_null(&self) -> bool {
        matches!(self, Self::Null)
    }

    /// Visit managed heap owners contained in this value, including nested
    /// value types and interior references. Traversal uses an explicit stack.
    ///
    /// Argument/local/static byrefs are resolved by the executor, whose live
    /// frames and statics must already be among the collector roots.
    #[inline]
    pub fn visit_object_refs(&self, mut visitor: impl FnMut(ObjectRef)) {
        // Scalars and direct references need no work list.
        match self {
            Self::Object(object) => return visitor(*object),
            Self::Struct(_) | Self::ByRef(_) => {}
            _ => return,
        }
        self.visit_nested_refs(&mut visitor);
    }

    fn visit_nested_refs(&self, visitor: &mut impl FnMut(ObjectRef)) {
        enum Part<'a> {
            Value(&'a Value),
            ByRef(&'a ManagedByRef),
        }
        let mut pending = vec![Part::Value(self)];
        while let Some(part) = pending.pop() {
            match part {
                Part::Value(Self::Object(object)) => visitor(*object),
                Part::Value(Self::Struct(value)) => {
                    pending.extend(value.fields.values().map(Part::Value));
                }
                Part::Value(Self::ByRef(byref)) => pending.push(Part::ByRef(byref)),
                Part::ByRef(ManagedByRef::Field { object, .. }) => visitor(*object),
                Part::ByRef(ManagedByRef::ArrayElement { array, .. }) => visitor(*array),
                Part::ByRef(ManagedByRef::StringElement { string, .. }) => visitor(*string),
                Part::ByRef(ManagedByRef::MemoryView(view)) => visitor(view.owner),
                Part::ByRef(ManagedByRef::Boxed(object)) => visitor(*object),
                Part::ByRef(ManagedByRef::StructField { parent, .. }) => {
                    pending.push(Part::ByRef(parent));
                }
                Part::ByRef(ManagedByRef::Reinterpreted(view)) => {
                    pending.push(Part::ByRef(&view.base));
                }
                _ => {}
            }
        }
    }
}

impl From<i32> for Value {
    fn from(value: i32) -> Self {
        Self::I32(value)
    }
}
impl From<i64> for Value {
    fn from(value: i64) -> Self {
        Self::I64(value)
    }
}
impl From<f32> for Value {
    fn from(value: f32) -> Self {
        Self::F32(value)
    }
}
impl From<f64> for Value {
    fn from(value: f64) -> Self {
        Self::F64(value)
    }
}
impl From<ObjectRef> for Value {
    fn from(value: ObjectRef) -> Self {
        Self::Object(value)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct DelegateTarget {
    pub method: MethodHandle,
    pub target: Value,
}

#[derive(Clone, Debug, PartialEq)]
pub enum ObjectData {
    Instance {
        ty: TypeHandle,
        fields: FieldMap,
    },
    /// UTF-16 code units are preserved, including unpaired surrogates.
    String(Vec<u16>),
    Array {
        element_type: TypeHandle,
        lengths: Vec<usize>,
        lower_bounds: Vec<isize>,
        elements: Elements,
    },
    Boxed {
        ty: TypeHandle,
        value: Value,
    },
    Delegate {
        ty: TypeHandle,
        invocations: Vec<DelegateTarget>,
    },
    Exception {
        ty: TypeHandle,
        message: String,
        inner: Option<ObjectRef>,
        stack_trace: Vec<String>,
    },
    Reflection {
        ty: TypeHandle,
        target: RuntimeToken,
    },
}

impl ObjectData {
    pub fn visit_object_refs(&self, mut visitor: impl FnMut(ObjectRef)) {
        match self {
            Self::Instance { fields, .. } => {
                for value in fields.values() {
                    value.visit_object_refs(&mut visitor);
                }
            }
            // Primitive elements cannot hold references.
            Self::Array { element_type, .. } if element_type.is_primitive_scalar() => {}
            // Packed elements hold no references.
            Self::Array { elements, .. } => {
                for value in elements.values().unwrap_or_default() {
                    value.visit_object_refs(&mut visitor);
                }
            }
            Self::Boxed { value, .. } => value.visit_object_refs(visitor),
            Self::Delegate { invocations, .. } => {
                for target in invocations {
                    target.target.visit_object_refs(&mut visitor);
                }
            }
            Self::Exception {
                inner: Some(object),
                ..
            } => visitor(*object),
            Self::String(_) | Self::Exception { inner: None, .. } | Self::Reflection { .. } => {}
        }
    }
}

/// A shared type display name. `base_type_name` is queried on every
/// intrinsic dispatch; sharing avoids an allocation per query.
#[derive(Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct TypeName(Arc<str>);

impl Default for TypeName {
    fn default() -> Self {
        Self("".into())
    }
}
impl std::ops::Add<&str> for TypeName {
    type Output = String;
    fn add(self, rhs: &str) -> String {
        let mut s = self.0.to_string();
        s.push_str(rhs);
        s
    }
}

impl TypeName {
    #[inline]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}
impl std::ops::Deref for TypeName {
    type Target = str;
    #[inline]
    fn deref(&self) -> &str {
        &self.0
    }
}
impl AsRef<str> for TypeName {
    fn as_ref(&self) -> &str {
        &self.0
    }
}
impl std::borrow::Borrow<str> for TypeName {
    fn borrow(&self) -> &str {
        &self.0
    }
}
impl From<String> for TypeName {
    fn from(s: String) -> Self {
        Self(s.into())
    }
}
impl From<&str> for TypeName {
    fn from(s: &str) -> Self {
        Self(s.into())
    }
}
impl From<Arc<str>> for TypeName {
    fn from(s: Arc<str>) -> Self {
        Self(s)
    }
}
impl From<TypeName> for String {
    fn from(s: TypeName) -> Self {
        s.0.to_string()
    }
}
impl PartialEq<str> for TypeName {
    fn eq(&self, other: &str) -> bool {
        &*self.0 == other
    }
}
impl PartialEq<&str> for TypeName {
    fn eq(&self, other: &&str) -> bool {
        &*self.0 == *other
    }
}
impl PartialEq<String> for TypeName {
    fn eq(&self, other: &String) -> bool {
        &*self.0 == other.as_str()
    }
}
impl PartialEq<TypeName> for String {
    fn eq(&self, other: &TypeName) -> bool {
        self.as_str() == &*other.0
    }
}
impl PartialEq<TypeName> for &str {
    fn eq(&self, other: &TypeName) -> bool {
        *self == &*other.0
    }
}
impl PartialEq<TypeName> for str {
    fn eq(&self, other: &TypeName) -> bool {
        self == &*other.0
    }
}
impl std::fmt::Display for TypeName {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}
impl std::fmt::Debug for TypeName {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        std::fmt::Debug::fmt(&*self.0, f)
    }
}

#[cfg(test)]
#[test]
fn field_maps_share_keys_until_their_layout_changes() {
    let key = |token| FieldHandle::new(1, token, TypeHandle::new(1, 2));
    let mut template: FieldMap = (10..14).map(|t| (key(t), Value::I32(0))).collect();
    template.freeze();
    let mut a = template.clone();
    *a.get_mut(&key(11)).unwrap() = Value::I32(5);
    assert!(a.keys.same(&template.keys));
    assert_eq!(template[&key(11)], Value::I32(0));
    assert_ne!(a, template);
    a.retain(|k, _| k.token != 10);
    a.insert(key(20), Value::Null);
    assert_eq!(a.keys().map(|k| k.token).collect::<Vec<_>>(), [11, 12, 13, 20]);
    assert_eq!(a.remove(&key(11)), Some(Value::I32(5)));
    assert_eq!((a.len(), template.len()), (3, 4));
    assert_eq!(a.into_iter().map(|(k, _)| k.token).collect::<Vec<_>>(), [12, 13, 20]);
}
