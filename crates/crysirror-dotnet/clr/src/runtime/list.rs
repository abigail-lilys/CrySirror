//! `List<T>` and `ReadOnlyCollection<T>` contracts. Physical capacity is a real
//! managed array; growth publishes a replacement and never resizes old spans.
use super::*;
mod algorithms;
mod api;
mod enumeration;
mod readonly;
mod storage;
mod mono_fields;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod dev33_tests;

const LIST: &str = "System.Collections.Generic.List`1";
const ENUM: &str = "System.Collections.Generic.List`1+Enumerator";
const READONLY: &str = "System.Collections.ObjectModel.ReadOnlyCollection`1";
// Keep the existing serialization/native-container field identities.
const DATA: u32 = 0xff00_0001;
const VERSION: u32 = 0xff00_0002;
const CAPACITY: u32 = 0xff00_0003;
const COUNT: u32 = 0xfb30_0001;
const OWNER: u32 = 0xfb30_0010;
const POSITION: u32 = 0xfb30_0011;
const CURRENT: u32 = 0xfb30_0012;
const VALID: u32 = 0xfb30_0013;
const EMPTY_READONLY: u32 = 0xfb30_0020;
impl Runtime {
    /// The backing-array and logical-size slots of an intrinsic `List<T>`.
    pub(super) fn list_fields(list: &TypeHandle) -> (FieldHandle, FieldHandle) {
        (field(list, DATA), field(list, COUNT))
    }
}
fn field(ty: &TypeHandle, token: u32) -> FieldHandle {
    FieldHandle::new(usize::MAX, token, ty.clone())
}
fn unsupported(e: &ExternalMethod) -> Trap {
    Error::Unsupported(format!("List overload {} {:?}", e.name, e.signature)).into()
}
fn range(name: &str) -> Error {
    managed("System.ArgumentOutOfRangeException", name)
}
fn argument(message: &str) -> Error {
    managed("System.ArgumentException", message)
}
fn modified() -> Error {
    managed(
        "System.InvalidOperationException",
        "Collection was modified; enumeration operation may not execute.",
    )
}
fn count(n: usize) -> Result<i32> {
    i32::try_from(n).map_err(|_| managed("System.OutOfMemoryException", "List capacity"))
}
fn boolean(b: bool) -> Option<Value> {
    Some(Value::I32(i32::from(b)))
}

impl Runtime {
    /// Create a live read-only view over an internal, already typed IList<T>.
    /// The caller retains the source while publishing the returned wrapper.
    pub(crate) fn list_readonly_view(
        &mut self, source: ObjectRef, element: &TypeHandle,
    ) -> Result<Value> {
        let mut ty = self.builtin_type(READONLY);
        ty.generic_args = (vec![element.clone()]).into();
        Ok(Value::Object(self.heap.allocate(ObjectData::Instance {
            ty: ty.clone(),
            fields: crate::value::FieldMap::from_iter([(field(&ty, OWNER), Value::Object(source))]),
        })?))
    }

    /// Array.AsReadOnly shares the normal read-only wrapper representation.
    pub(crate) fn array_readonly_wrapper(
        &mut self,
        array: ObjectRef,
        element: &TypeHandle,
    ) -> Result<Value> {
        let mut ty = self.builtin_type(READONLY);
        ty.generic_args = (vec![element.clone()]).into();
        Ok(Value::Object(self.heap.allocate(ObjectData::Instance {
            ty: ty.clone(),
            fields: crate::value::FieldMap::from_iter([(field(&ty, OWNER), Value::Object(array))]),
        })?))
    }

    /// Intrinsic collection base fields also belong to ordinary guest-derived
    /// classes. Resolve the actual constructed base instead of erasing the
    /// receiver's managed type or requiring an exact builtin instance.
    pub(crate) fn collection_native_base(&mut self, actual: &TypeHandle) -> Result<TypeHandle> {
        let mut ty = actual.clone();
        let mut seen = HashSet::default();
        while !ty.is_builtin() {
            if !seen.insert(ty.clone()) {
                return Err(Error::TypeLoad("cyclic collection inheritance".into()));
            }
            let Some(parent) = self.assembly(ty.assembly)?.type_def(ty.token)?.extends else {
                return Ok(ty);
            };
            let base = self.resolve_type(ty.assembly, parent, &ty.generic_args, &[])?;
            // A base naming the core library's own definition of a native
            // collection is that intrinsic collection.
            ty = self.canonical_corlib_type(&base)?;
        }
        Ok(ty)
    }
    // Only called for IEnumerable<T> and IEnumerator<T>. Validate variance
    // on the closed interface, not on invariant List<T> or its element alone.
    // The actual enumerator retains the source T for versioning and storage.
    fn list_enumeration_view(&mut self, source: &TypeHandle, view: &TypeHandle) -> Result<bool> {
        if !view.is_builtin() || view.generic_args.len() != 1 {
            return Ok(false);
        }
        if source.generic_args == view.generic_args {
            return Ok(true);
        }
        let mut actual = view.clone();
        actual.generic_args = source.generic_args.clone();
        self.type_assignable(&actual, view)
    }
    fn list_type(&mut self, name: &str, args: &[TypeHandle]) -> TypeHandle {
        let mut ty = self.builtin_type(name);
        ty.generic_args = (args.to_vec()).into();
        ty
    }
    fn list_get(&self, object: ObjectRef, token: u32) -> Result<Value> {
        match self.heap.get(object)? {
            ObjectData::Instance { ty, fields } => fields
                .get(&self.list_storage_field(ty, token)?)
                .cloned()
                .ok_or_else(|| invalid("List storage is uninitialized")),
            _ => Err(invalid("List requires an instance")),
        }
    }
    fn list_put(&mut self, object: ObjectRef, token: u32, value: Value) -> Result<()> {
        let key = match self.heap.get(object)? {
            ObjectData::Instance { ty, .. } => self.list_storage_field(ty, token)?,
            _ => return Err(invalid("List requires an instance")),
        };
        match self.heap.get_mut(object)? {
            ObjectData::Instance { fields, .. } => {
                fields.insert(key, value);
                Ok(())
            }
            _ => Err(invalid("List requires an instance")),
        }
    }
    fn list_number(&self, object: ObjectRef, token: u32) -> Result<i32> {
        if token == CAPACITY {
            let array = self.list_data(object)?;
            if let ObjectData::Array { elements, .. } = self.heap.get(array)? {
                return count(elements.len());
            }
            return Err(invalid("invalid List backing array"));
        }
        self.list_get(object, token)?.as_i32()
    }
    fn list_data(&self, object: ObjectRef) -> Result<ObjectRef> {
        self.list_get(object, DATA)?.as_object()
    }
    fn list_at(&self, array: ObjectRef, index: usize) -> Result<Value> {
        match self.heap.get(array)? {
            ObjectData::Array { elements, .. } => elements
                .get(index)
                
                .ok_or_else(|| managed("System.IndexOutOfRangeException", "List backing index")),
            _ => Err(invalid("List backing store")),
        }
    }
    fn list_set(&mut self, array: ObjectRef, index: usize, value: Value) -> Result<()> {
        match self.heap.get_mut(array)? {
            ObjectData::Array { elements, .. } => {
                elements.set(index, value).map_err(|_| {
                    managed("System.IndexOutOfRangeException", "List backing index")
                })?;
                Ok(())
            }
            _ => Err(invalid("List backing store")),
        }
    }
    fn list_bump(&mut self, object: ObjectRef) -> Result<()> {
        let v = self.list_number(object, VERSION)?.wrapping_add(1);
        self.list_put(object, VERSION, Value::I32(v))
    }
    fn list_tick(&mut self) -> VmResult<()> {
        self.steps = self
            .steps
            .checked_add(1)
            .ok_or_else(|| Error::ResourceLimit("List execution budget overflow".into()))?;
        if self.config.max_steps.is_some_and(|n| self.steps > n) {
            return Err(Error::ResourceLimit("List exhausted execution budget".into()).into());
        }
        self.thread_safepoint()?;
        Ok(())
    }
    fn list_signature(
        &mut self,
        e: &ExternalMethod,
        args: &[Value],
        params: &[TypeHandle],
        result: &TypeHandle,
        arity: usize,
    ) -> bool {
        if arity == 0 && self.collection_internal_signature(e, args, params, result) {
            return true;
        }
        e.owner.is_builtin()
            && e.signature.has_this
            && !e.signature.explicit_this
            && e.signature.generic_arity as usize == arity
            && e.method_args.len() == arity
            && e.signature.calling_convention == 0
            && e.signature.sentinel.is_none()
            && e.signature.params.len() == params.len()
            && args.len() == params.len() + 1
            && self.linq_signature_type_kind(e, &e.signature.return_type, 0)
            && e.signature
                .params
                .iter()
                .all(|sig| self.linq_signature_type_kind(e, sig, 0))
            && e.signature.params.iter().zip(params).all(|(s, t)| {
                self.resolve_sig(e.assembly, s, &e.owner.generic_args, &e.method_args)
                    .ok()
                    .as_ref()
                    == Some(t)
            })
            && self
                .resolve_sig(
                    e.assembly,
                    &e.signature.return_type,
                    &e.owner.generic_args,
                    &e.method_args,
                )
                .ok()
                .as_ref()
                == Some(result)
    }

    /// Async interface bridges carry fully resolved argument/return identities
    /// in MVar substitutions, without a metadata image. Only that exact private
    /// descriptor is admitted here; an identical MemberRef in a guest assembly
    /// still follows each collection's ordinary generic-arity/type checks.
    pub(crate) fn collection_internal_signature(
        &self,
        e: &ExternalMethod,
        args: &[Value],
        params: &[TypeHandle],
        result: &TypeHandle,
    ) -> bool {
        e.assembly == usize::MAX
            && e.method_token.is_none()
            && e.owner.is_builtin()
            && e.signature.has_this
            && !e.signature.explicit_this
            && e.signature.generic_arity == 0
            && e.signature.calling_convention == 0
            && e.signature.sentinel.is_none()
            && e.signature.params.len() == params.len()
            && args.len() == params.len() + 1
            && e.signature
                .params
                .iter()
                .enumerate()
                .all(|(index, sig)| *sig == TypeSig::MVar(index as u32))
            && e.signature.return_type == TypeSig::MVar(params.len() as u32)
            && e.method_args
                .iter()
                .eq(params.iter().chain(std::iter::once(result)))
    }
    pub(crate) fn list_runtime_call(
        &mut self,
        e: &ExternalMethod,
        args: &[Value],
    ) -> Option<VmResult<Option<Value>>> {
        let owner = self.base_type_name(&e.owner).ok()?;
        if owner == READONLY && e.name == "get_Empty" {
            return Some(self.list_readonly_empty(e, args));
        }
        let declared = matches!(owner.as_str(), LIST | ENUM | READONLY);
        let interface = matches!(
            owner.as_str(),
            "System.Collections.Generic.IList`1"
                | "System.Collections.Generic.IReadOnlyList`1"
                | "System.Collections.Generic.ICollection`1"
                | "System.Collections.Generic.IReadOnlyCollection`1"
                | "System.Collections.Generic.IEnumerable`1"
                | "System.Collections.Generic.IEnumerator`1"
                | "System.Collections.IList"
                | "System.Collections.ICollection"
                | "System.Collections.IEnumerable"
                | "System.Collections.IEnumerator"
                | "System.IDisposable"
        );
        if !declared && (!e.signature.has_this || !interface) {
            return None;
        }
        let actual = args
            .first()
            .and_then(|a| self.deref(a).ok())
            .and_then(|v| self.value_type(&v).ok())
            .and_then(|ty| self.collection_native_base(&ty).ok());
        let name = actual.as_ref().and_then(|t| self.base_type_name(t).ok());
        if name.as_deref() == Some("System.Collections.ObjectModel.ReadOnlyObservableCollection`1") {
            return None; // Object-model routing preserves the wrapper and notification identity.
        }
        if !declared
            && !name
                .as_deref()
                .is_some_and(|n| matches!(n, LIST | ENUM | READONLY))
        {
            return None;
        }
        Some((|| {
            let ty = actual.ok_or_else(|| unsupported(e))?;
            if !ty.is_builtin() || ty.generic_args.len() != 1 {
                return Err(unsupported(e));
            }
            let mark = self.transient_roots.len();
            self.transient_roots.extend_from_slice(args);
            let result = match name.as_deref() {
                Some(LIST) => self.list_api(e, args, &ty),
                Some(ENUM) => self.list_enumerator_call(e, args, &ty),
                Some(READONLY) => self.list_readonly_call(e, args, &ty),
                _ => Err(unsupported(e)),
            };
            self.transient_roots.truncate(mark);
            result
        })())
    }
}
