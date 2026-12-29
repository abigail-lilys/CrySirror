//! Operations an embedding engine host performs on guest state: typed
//! collections it fills on behalf of internal calls, reflection `Type`
//! objects, boxing, virtual dispatch and name-based internal-call bindings.
//! Each operation keeps the runtime's own validation of the guest values.
use super::*;

// Packed arrays and CIL codecs have separate layout policies. Check the
// whole tree, including offsets. Padding must still be zeroed on export.
fn dense_image(native: &crate::heap::NativeValueLayout, packed: &PackedLayout) -> bool {
    use crate::heap::NativeValueKind;
    use crate::value::PackedKind;
    if native.size != packed.size {
        return false;
    }
    match (&native.kind, &packed.kind) {
        // Both layouts originate from the same closed element/field type.
        (NativeValueKind::Scalar(_), PackedKind::Scalar(_)) => true,
        (NativeValueKind::Fields(a), PackedKind::Fields(b)) if a.len() == b.len() => {
            let mut at = 0;
            for ((field, offset, image), (other, pos, item)) in a.iter().zip(b) {
                // Explicit layouts can alias fields (e.g. Color32's rgba
                // word and four bytes). The same bytes must be covered on
                // both sides. Never copy uncovered gaps or trailing padding.
                if field != other || offset != pos || *offset > at || !dense_image(image, item) {
                    return false;
                }
                let Some(end) = offset.checked_add(image.size) else { return false };
                at = at.max(end);
            }
            at == native.size
        }
        _ => false,
    }
}

/// An internal call identified by owner, name, parameter count and staticness.
/// Engine profiles rename parameter types of the same native entry between
/// releases (for example `ref Vector3` versus `out Vector3`); arity does not.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct NamedKey {
    pub type_name: String,
    pub name: String,
    pub arity: usize,
    pub is_static: bool,
}

impl Runtime {
    /// Poll the normal allocation and pressure thresholds at a host boundary.
    /// A native guest can allocate through bindings without entering the CIL
    /// interpreter. Call only after temporary host borrows have ended and
    /// all objects needed by the next callback have been rooted.
    pub fn host_gc_safepoint(&mut self) -> Result<()> {
        self.gc_safepoint()
    }

    /// Pin `object` under a new pinned GC handle: the handle and the native
    /// address of the object's data (first element of an array).
    pub fn pin_gc_object(&mut self, object: ObjectRef) -> Result<(isize, isize)> {
        let layout = self.gc_object_layout(object)?;
        let id = self.heap.allocate_gc_handle(crate::heap::GcHandleKind::Pinned, Some(object), Some(layout))?;
        let address = self.heap.gc_handle_address(id)?;
        Ok((id, address))
    }

    /// Identify an entire live pin on a zero-based array of the given element
    /// type, length and stride. The returned object stays owned by the runtime.
    pub fn resolve_pinned_vector(
        &self,
        address: usize,
        element_type: &TypeHandle,
        length: usize,
        stride: usize,
    ) -> Result<ObjectRef> {
        self.heap.resolve_pinned_vector(address, element_type, length, stride)
    }

    /// Release a GC handle allocated by the embedding host.
    pub fn free_gc_handle(&mut self, handle: isize) -> Result<()> {
        self.heap.free_gc_handle(handle)
    }

    /// The field a `System.Reflection.FieldInfo` object reflects.
    pub fn field_of_object(&self, value: &Value) -> Result<Option<FieldHandle>> {
        let Value::Object(object) = value else { return Ok(None) };
        Ok(match self.heap.get(*object)? {
            ObjectData::Reflection { target: RuntimeToken::Field(f), .. } => Some(f.as_ref().clone()),
            _ => None,
        })
    }

    /// The method or constructor a `System.Reflection.MethodBase` object
    /// reflects.
    pub fn method_of_object(&self, value: &Value) -> Result<Option<MethodHandle>> {
        let Value::Object(object) = value else { return Ok(None) };
        Ok(match self.heap.get(*object)? {
            ObjectData::Reflection { target: RuntimeToken::Method(m), .. } => Some(m.as_ref().clone()),
            _ => None,
        })
    }

    /// Byte offset of `field` in the native layout of its reference-free
    /// declaring type (`None` when that type holds references).
    pub fn field_native_offset(&mut self, field: &FieldHandle) -> Result<Option<usize>> {
        if self.type_contains_references(&field.owner, &mut HashSet::default())? {
            return Ok(None);
        }
        let layout = self.cil_layout(&field.owner)?;
        let crate::heap::NativeValueKind::Fields(fields) = &layout.kind else { return Ok(None) };
        Ok(fields.iter().find(|(f, _, _)| f.assembly == field.assembly && f.token == field.token).map(|(_, offset, _)| *offset))
    }

    /// Native image (CIL layout bytes) of a reference-free value of `ty`,
    /// including fixed-size buffers between its declared fields.
    pub fn native_value_image(&mut self, ty: &TypeHandle, value: &Value) -> Result<Vec<u8>> {
        // Native calls use the same closed, reference-free CIL layout as
        // ldobj/stobj. Share its bounded per-runtime cache across both
        // directions. The bytes and decoded values always belong to this call.
        let layout = self.cil_layout(ty)?;
        let mut bytes = vec![0; layout.size];
        crate::heap::encode_native_value(&layout, value, &mut bytes)?;
        Ok(bytes)
    }

    /// The reference-free value of `ty` whose native image is `bytes`.
    pub fn native_value_from_image(&mut self, ty: &TypeHandle, bytes: &[u8]) -> Result<Value> {
        let layout = self.cil_layout(ty)?;
        let mut value = self.default_value(ty)?;
        crate::heap::decode_native_value(&layout, bytes, &mut value)?;
        Ok(value)
    }

    /// Build a zero-based row-major array from reference-free CIL images.
    /// Move dense storage directly into the managed heap. Fixed buffers,
    /// explicit overlays and padded records still use the scalar codec.
    pub fn array_from_native_image(
        &mut self,
        ty: &TypeHandle,
        lengths: &[usize],
        bytes: Vec<u8>,
    ) -> Result<ObjectRef> {
        let layout = self.cil_layout(ty)?;
        let count = lengths.iter().try_fold(1usize, |n, l| n.checked_mul(*l))
            .ok_or_else(|| Error::ResourceLimit("native array count overflow".into()))?;
        if lengths.is_empty() || layout.size == 0 || count.checked_mul(layout.size) != Some(bytes.len()) {
            return Err(invalid("invalid native array dimensions"));
        }
        self.note_array_elements(ty)?;
        self.heap.check_array_allocation_for_type(ty, count, lengths.len(), &Value::I32(0))?;
        if let Some(packed) = self.heap.packed_layout(ty)
            && dense_image(&layout, &packed)
        {
            return self.heap.allocate(ObjectData::Array {
                element_type: ty.clone(),
                lengths: lengths.to_vec(),
                lower_bounds: vec![0; lengths.len()],
                elements: crate::value::Elements::from_bytes(packed, bytes)?,
            });
        }
        let values = bytes.chunks_exact(layout.size)
            .map(|item| self.native_value_from_image(ty, item))
            .collect::<Result<Vec<_>>>()?;
        self.new_md_array(ty.clone(), lengths, values)
    }

    /// Borrow the current array storage when it matches the CIL image.
    /// The borrow ends before the next managed call or collection.
    pub fn native_array_image(
        &mut self,
        array: &Value,
        ty: &TypeHandle,
    ) -> Result<(&[usize], std::borrow::Cow<'_, [u8]>)> {
        let layout = self.cil_layout(ty)?;
        let ObjectData::Array { element_type, lengths, elements, .. } = self.heap.get(array.as_object()?)? else {
            return Err(invalid("expected a native array"));
        };
        if element_type != ty || layout.size == 0 {
            return Err(invalid("native array element type mismatch"));
        }
        if let Some(packed) = elements.packed()
            && dense_image(&layout, packed.layout())
        {
            return Ok((lengths, std::borrow::Cow::Borrowed(packed.bytes())));
        }
        let len = elements.len().checked_mul(layout.size)
            .ok_or_else(|| Error::ResourceLimit("native array size overflow".into()))?;
        let mut bytes = vec![0; len];
        for (value, dst) in elements.iter().zip(bytes.chunks_exact_mut(layout.size)) {
            crate::heap::encode_native_value(&layout, &value, dst)?;
        }
        Ok((lengths, std::borrow::Cow::Owned(bytes)))
    }

    /// Bind every overload of `type_name::name` with `arity` parameters that
    /// has no exact [`Runtime::bind`] binding.
    pub fn bind_named(
        &mut self,
        type_name: &str,
        name: &str,
        arity: usize,
        is_static: bool,
        callback: impl Fn(&mut Runtime, &[Value]) -> Result<Option<Value>> + Send + Sync + 'static,
    ) {
        self.named_bindings.insert(
            NamedKey { type_name: type_name.into(), name: name.into(), arity, is_static },
            Arc::new(callback),
        );
        self.reset_prepared();
    }

    /// Whether a name/arity binding exists (coverage diagnostics).
    pub fn has_named_binding(&self, type_name: &str, name: &str, arity: usize, is_static: bool) -> bool {
        self.named_bindings.contains_key(&NamedKey { type_name: type_name.into(), name: name.into(), arity, is_static })
    }

    /// Only an exact key can replace a method with a managed body.
    pub fn has_exact_binding(&self, key: &MethodKey) -> bool {
        self.bindings.contains_key(key)
    }

    /// Whether any binding (name/arity or exact signature) covers a method.
    pub fn has_any_binding(&self, type_name: &str, name: &str, arity: usize, is_static: bool) -> bool {
        self.has_named_binding(type_name, name, arity, is_static)
            || self.bindings.keys().any(|k| k.type_name == type_name && k.name == name && k.parameter_types.len() == arity && k.is_static == is_static)
    }

    /// The callback behind a name/arity binding, to serve another
    /// declaration of the same operation.
    pub fn named_callback(&self, type_name: &str, name: &str, arity: usize, is_static: bool) -> Option<HostCallback> {
        self.named_bindings
            .get(&NamedKey { type_name: type_name.into(), name: name.into(), arity, is_static })
            .cloned()
    }

    /// The callback behind an exact signature binding, if registered.
    pub fn exact_callback(&self, key: &MethodKey) -> Option<HostCallback> {
        self.bindings.get(key).cloned()
    }

    /// Resolves either an exact binding matching `parameter_types` or a
    /// name/arity binding for `type_name::name`.
    pub fn any_callback(
        &self,
        type_name: &str,
        name: &str,
        parameter_types: &[String],
        is_static: bool,
    ) -> Option<HostCallback> {
        let key = MethodKey {
            type_name: type_name.into(),
            name: name.into(),
            parameter_types: parameter_types.to_vec(),
            is_static,
        };
        self.bindings
            .get(&key)
            .cloned()
            .or_else(|| self.named_callback(type_name, name, parameter_types.len(), is_static))
    }

    pub(crate) fn host_binding(&self, key: &MethodKey) -> Option<HostCallback> {
        if let Some(callback) = self.bindings.get(key) {
            return Some(callback.clone());
        }
        if self.named_bindings.is_empty() {
            return None;
        }
        self.named_bindings
            .get(&NamedKey {
                type_name: key.type_name.clone(),
                name: key.name.clone(),
                arity: key.parameter_types.len(),
                is_static: key.is_static,
            })
            .cloned()
    }

    /// Whether a value of `ty` holds no managed references (Unity "blittable").
    pub fn is_reference_free(&mut self, ty: &TypeHandle) -> Result<bool> {
        Ok(!self.type_contains_references(ty, &mut HashSet::default())?)
    }

    /// Native byte size of a value of `ty`; a reference occupies one word.
    /// Value types containing references have no unmanaged size.
    pub fn unmanaged_size(&mut self, ty: &TypeHandle) -> Result<Option<usize>> {
        if self.type_contains_references(ty, &mut HashSet::default())? {
            return Ok((!self.is_value_type(ty)?).then_some(std::mem::size_of::<usize>()));
        }
        Ok(Some(self.reference_free_value_layout(ty)?.size))
    }

    /// The `System.Type` object of a constructed type.
    pub fn type_object(&mut self, ty: &TypeHandle) -> Result<ObjectRef> {
        self.reflection_object(RuntimeToken::Type(ty.clone().into()))
    }

    /// The type a `System.Type` object designates.
    pub fn type_of_object(&self, value: &Value) -> Result<Option<TypeHandle>> {
        let Value::Object(object) = value else { return Ok(None) };
        Ok(match self.heap.get(*object)? {
            ObjectData::Reflection { target: RuntimeToken::Type(ty), .. } => Some(ty.as_ref().clone()),
            _ => None,
        })
    }

    /// Exact runtime type of a guest value (boxed values report their payload).
    pub fn runtime_type(&mut self, value: &Value) -> Result<TypeHandle> {
        self.value_type(value)
    }

    pub fn new_array(&mut self, element_type: TypeHandle, elements: Vec<Value>) -> Result<ObjectRef> {
        self.make_array(element_type, elements)
    }

    /// A `byte[]` holding `bytes`, stored packed without per-element values.
    pub fn new_byte_array(&mut self, bytes: Vec<u8>) -> Result<ObjectRef> {
        let element_type = TypeHandle::builtin(5);
        let layout = self.heap.packed_layout(&element_type).ok_or_else(|| invalid("byte arrays are packed"))?;
        let len = bytes.len();
        self.heap.allocate(ObjectData::Array {
            element_type,
            lengths: vec![len],
            lower_bounds: vec![0],
            elements: crate::value::Elements::from_bytes(layout, bytes)?,
        })
    }

    /// `count` bytes of guest native memory at `address` (NativeArray and
    /// Marshal allocations), validated against the live allocations.
    pub fn read_native(&mut self, address: usize, count: usize) -> Result<Vec<u8>> {
        self.native_memory_read(address, count)
    }

    /// Write `bytes` into guest native memory at `address`, validated
    /// against the live allocations.
    pub fn write_native(&mut self, address: usize, bytes: &[u8]) -> Result<()> {
        self.native_memory_write(address, bytes)
    }

    /// Validate an adapter operation's entire guest range before its first write.
    pub fn check_guest_range(&self, address: usize, length: usize) -> Result<()> {
        self.native_memory_validate(address, length)
    }

    /// Move between validated guest ranges. Walk backward for rightward
    /// overlap, with at most one block of staging for ordinary allocations.
    pub fn move_guest_memory(&mut self, dest: usize, src: usize, length: usize) -> Result<()> {
        self.native_memory_validate(src, length)?;
        self.native_memory_validate(dest, length)?;
        if dest == src || length == 0 { return Ok(()); }
        let backwards = dest > src && dest - src < length;
        let mut copied = 0;
        while copied < length {
            let n = (length-copied).min(64*1024);
            let at = if backwards {length-copied-n} else {copied};
            let bytes = self.native_memory_read(src+at,n)?;
            self.native_memory_write(dest+at,&bytes)?;
            copied += n;
        }
        Ok(())
    }

    /// The bytes of a `byte[]` (or any packed one-byte-element array).
    pub fn byte_array(&self, array: ObjectRef) -> Result<Vec<u8>> {
        match self.heap.get(array)? {
            ObjectData::Array { elements, .. } => match elements.bytes() {
                Some(b) => Ok(b.to_vec()),
                None => elements.iter().map(|v| v.as_i32().map(|b| b as u8)).collect(),
            },
            _ => Err(invalid("expected a byte array")),
        }
    }

    /// A zero-based multidimensional array (row-major elements).
    pub fn new_md_array(&mut self, element_type: TypeHandle, lengths: &[usize], elements: Vec<Value>) -> Result<ObjectRef> {
        let count = lengths.iter().try_fold(1usize, |n, &l| n.checked_mul(l)).ok_or_else(|| Error::ResourceLimit("array size overflow".into()))?;
        if count != elements.len() || lengths.is_empty() {
            return Err(invalid("multidimensional array element count"));
        }
        if lengths.len() == 1 {
            return self.make_array(element_type, elements);
        }
        self.heap.check_array_allocation_for_type(&element_type, count, lengths.len(), &Value::I32(0))?;
        self.heap.allocate(ObjectData::Array {
            element_type,
            lengths: lengths.to_vec(),
            lower_bounds: vec![0; lengths.len()],
            elements: elements.into(),
        })
    }

    /// Lengths and row-major elements of an array of any rank.
    pub fn array_dims(&self, value: &Value) -> Result<(Vec<usize>, Vec<Value>)> {
        let (_, lengths, _, elements) = self.array_shape(value)?;
        Ok((lengths, elements))
    }

    pub fn array_values(&self, value: &Value) -> Result<Vec<Value>> {
        self.array_elements(value)
    }

    pub fn box_value(&mut self, value: Value, ty: &TypeHandle) -> Result<Value> {
        self.box_for_type(value, ty)
    }

    pub fn value_type_handle(&mut self, ty: &TypeHandle) -> Result<bool> {
        self.is_value_type(ty)
    }

    /// Replace the contents of a `List<T>` with `values` (cleared first).
    pub fn list_assign(&mut self, list: ObjectRef, values: Vec<Value>) -> Result<()> {
        let actual = self.object_type_data(self.heap.get(list)?);
        let ty = self.collection_native_base(&actual)?;
        self.list_marshal_set_count(list, values.len()).map_err(|e| match e {
            Trap::Error(e) => e,
            Trap::Exception(_) => Error::Host("List resize raised an exception".into()),
        })?;
        let (data, _) = self.list_storage(list)?;
        let ObjectData::Array { elements, .. } = self.heap.get_mut(data)? else {
            return Err(Error::InvalidProgram("List backing store".into()));
        };
        for (k, value) in values.into_iter().enumerate().take(elements.len()) {
            elements.set(k, value)?;
        }
        let _ = ty;
        Ok(())
    }

    /// A new `List<T>` (`ty` is the constructed list type) holding `values`.
    pub fn new_list(&mut self, ty: &TypeHandle, values: Vec<Value>) -> Result<ObjectRef> {
        let capacity = values.len();
        self.list_new_values(ty, values, capacity)
    }

    /// The backing array of a `List<T>` and its logical count.
    pub fn list_backing(&self, list: ObjectRef) -> Result<(ObjectRef, usize)> {
        self.list_storage(list)
    }

    /// Set a `List<T>`'s count, growing its storage with default values.
    pub fn list_resize(&mut self, list: ObjectRef, count: usize) -> Result<()> {
        self.list_marshal_set_count(list, count).map_err(|e| match e {
            Trap::Error(e) => e,
            Trap::Exception(_) => Error::Host("List resize raised an exception".into()),
        })
    }

    /// A new `Dictionary<K, V>` holding `entries` (later keys replace earlier).
    pub fn new_dictionary(&mut self, ty: &TypeHandle, entries: Vec<(Value, Value)>) -> Result<ObjectRef> {
        let lower = |e: Trap| match e {
            Trap::Error(e) => e,
            Trap::Exception(_) => Error::Host("Dictionary construction raised an exception".into()),
        };
        let object = self.dictionary_new(ty, entries.len() as i32, Value::Null).map_err(lower)?.as_object()?;
        let root = self.root(object)?;
        if self.game_host && !self.heap.payload_limited() && !entries.is_empty()
            && ty.generic_args.as_slice() == [TypeHandle::builtin(8), TypeHandle::builtin(8)]
            && entries.iter().all(|pair| matches!(pair, (Value::I32(_), Value::I32(_))))
        {
            self.populate_integer_table(object, &entries).map_err(lower)?;
        } else {
            for (k, v) in entries {
                self.dict_insert(object, ty, k, v, 1).map_err(lower)?;
            }
        }
        drop(root);
        Ok(object)
    }

    /// Key/value pairs of a `Dictionary<K, V>` in enumeration order.
    pub fn dictionary_pairs(&self, object: ObjectRef) -> Result<Vec<(Value, Value)>> {
        let flat = self.dictionary_entries(object)?.unwrap_or_default();
        Ok(flat.chunks(2).map(|c| (c[0].clone(), c[1].clone())).collect())
    }

    /// The items of a `List<T>` in order.
    pub fn list_values(&self, list: ObjectRef) -> Result<Vec<Value>> {
        let (data, count) = self.list_storage(list)?;
        let ObjectData::Array { elements, .. } = self.heap.get(data)? else {
            return Err(Error::InvalidProgram("List backing store".into()));
        };
        elements.range_to_vec(0, count)
    }

    /// The items of an array, `List<T>` or span of a reference-free type as
    /// packed bytes and their layout; `None` for other element types.
    pub fn packed_items(&mut self, items: &Value) -> Result<Option<(std::sync::Arc<PackedLayout>, Vec<u8>)>> {
        let Value::Object(object) = items else {
            let Value::Struct(span) = items else { return Ok(None) };
            let Some(ty) = span.ty.generic_args.first().cloned() else { return Ok(None) };
            let Some(layout) = self.packed_layout(&ty)? else { return Ok(None) };
            return Ok(Some((layout, self.span_image(items)?)));
        };
        let (array, count) = match self.heap.get(*object)? {
            ObjectData::Array { elements, .. } => (*object, elements.len()),
            _ => self.list_storage(*object)?,
        };
        let ObjectData::Array { elements, element_type, .. } = self.heap.get(array)? else {
            return Err(Error::InvalidProgram("List backing store".into()));
        };
        if let Some(p) = elements.packed() {
            return Ok(Some((p.layout().clone(), p.bytes()[..count * p.stride()].to_vec())));
        }
        let (ty, values) = (element_type.clone(), elements.range_to_vec(0, count)?);
        let Some(layout) = self.packed_layout(&ty)? else { return Ok(None) };
        let packed = crate::value::Elements::pack(layout.clone(), &values)?;
        Ok(packed.bytes().map(|b| (layout, b.to_vec())))
    }

    /// The packed layout of a reference-free type.
    pub fn packed_layout(&mut self, ty: &TypeHandle) -> Result<Option<std::sync::Arc<PackedLayout>>> {
        match self.heap.packed_layout(ty) {
            Some(layout) => Ok(Some(layout)),
            None => self.packed_value_layout(ty),
        }
    }

    /// Replace the contents of a `List<T>` with items packed as `layout`,
    /// the layout of `T`.
    pub fn list_assign_packed(&mut self, list: ObjectRef, layout: &PackedLayout, bytes: &[u8]) -> Result<()> {
        if layout.size == 0 || bytes.len() % layout.size != 0 {
            return Err(Error::InvalidProgram("packed list byte length".into()));
        }
        self.list_resize(list, bytes.len() / layout.size)?;
        let (data, _) = self.list_storage(list)?;
        let ObjectData::Array { elements, element_type, .. } = self.heap.get_mut(data)? else {
            return Err(Error::InvalidProgram("List backing store".into()));
        };
        if *element_type != layout.ty {
            return Err(Error::InvalidProgram("packed list element type".into()));
        }
        match elements.packed_mut() {
            Some(p) if p.stride() == layout.size => p.bytes_mut()[..bytes.len()].copy_from_slice(bytes),
            _ => {
                for (k, item) in bytes.chunks_exact(layout.size).enumerate() {
                    elements.set(k, layout.read(item))?;
                }
            }
        }
        Ok(())
    }

    /// Resolve the override of `method` for `receiver`'s runtime type.
    pub fn virtual_method(&mut self, method: MethodHandle, receiver: &Value) -> Result<MethodHandle> {
        match self.virtual_target(CallTarget::Managed(method.clone()), receiver)? {
            CallTarget::Managed(m) => Ok(m),
            CallTarget::External(_) => Ok(method),
        }
    }

    /// Instance-field handles of `ty` and its managed bases, base first.
    pub fn instance_fields(&mut self, ty: &TypeHandle) -> Result<Vec<FieldHandle>> {
        let mut chain = Vec::new();
        let mut current = Some(ty.clone());
        let mut seen = HashSet::default();
        while let Some(t) = current {
            if t.is_builtin() || !seen.insert(t.clone()) {
                break;
            }
            let def = self.assembly(t.assembly)?.type_def(t.token)?.clone();
            chain.push((t.clone(), def.fields.clone()));
            current = match def.extends {
                Some(base) => Some(self.resolve_type(t.assembly, base, &t.generic_args, &[])?),
                None => None,
            };
        }
        let mut out = Vec::new();
        for (t, fields) in chain.into_iter().rev() {
            for token in fields {
                let field = self.assembly(t.assembly)?.field(token)?;
                if field.flags & 0x10 == 0 {
                    out.push(FieldHandle::new(t.assembly, token, t.clone()));
                }
            }
        }
        Ok(out)
    }

    /// Resolve a field signature in the context of its declaring type.
    pub fn field_type(&mut self, field: &FieldHandle) -> Result<TypeHandle> {
        let sig = self.assembly(field.assembly)?.field(field.token)?.ty.clone();
        self.resolve_sig(field.assembly, &sig, &field.owner.generic_args, &[])
    }

    /// Resolve a signature in a generic context.
    pub fn signature_type(&mut self, assembly: usize, sig: &TypeSig, type_args: &[TypeHandle], method_args: &[TypeHandle]) -> Result<TypeHandle> {
        self.resolve_sig(assembly, sig, type_args, method_args)
    }

    /// Builtin element/primitive type handles by name (for example
    /// `System.Int32`), as used for arrays created by the host.
    pub fn builtin(&mut self, name: &str) -> TypeHandle {
        self.builtin_type(name)
    }

    /// The element type of an array type handle.
    pub fn array_element_type(&self, ty: &TypeHandle) -> Option<TypeHandle> {
        self.array_types.get(ty).map(|(element, _)| element.clone())
    }

    /// The rank of an array type: 1 for vectors (`T[]`) and `T[*]`.
    pub fn array_rank(&self, ty: &TypeHandle) -> Option<usize> {
        self.array_types.get(ty).map(|(_, rank)| *rank)
    }

    /// The single-dimension array type of `element`.
    pub fn sz_array_type(&mut self, element: &TypeHandle) -> Result<TypeHandle> {
        self.compound_type(element.clone(), CompoundTypeKind::Vector)
    }

    pub fn enum_underlying(&mut self, ty: &TypeHandle) -> Result<Option<TypeHandle>> {
        self.enum_storage_type(ty)
    }

    /// Raise an exception defined by a guest assembly from a host callback.
    /// Construct the actual type so guest catches, fields and virtual accessors
    /// retain their assembly identity across the host boundary.
    pub fn guest_exception(&mut self, ty: &TypeHandle, message: &str) -> Result<Error> {
        let exception = self.builtin_type("System.Exception");
        if !self.type_assignable(ty, &exception)? {
            return Err(invalid("host exception type must derive from System.Exception"));
        }
        let ctor = self.find_method_by_signature(ty, ".ctor", &[TypeHandle::builtin(14)])?;
        let instance = self.new_object(ty)?;
        let root = self.root(instance)?;
        let text = self.string(message)?;
        self.invoke_preserving_exception(ctor, &[Value::Object(instance), Value::Object(text)])?;
        let (name, message, trace) = self.exception_summary(instance)?;
        Ok(Error::rooted_managed(root, name, message, trace))
    }

    /// A new `OperationCanceledException` without a cancellation token.
    pub fn operation_canceled(&mut self) -> Result<ObjectRef> {
        let token = self.builtin_type("System.Threading.CancellationToken");
        let token = self.default_value(&token)?;
        self.semaphore_cancellation_error(token)
    }

    /// Type, message and managed stack of an exception object.
    pub fn exception_summary(&self, object: ObjectRef) -> Result<(String, String, Vec<String>)> {
        let (ty, message, _, stack) = self.exception_details(object)?;
        Ok((self.type_name(&ty)?, message, stack))
    }

    /// Invoke a rooted managed delegate from a synchronous host callback.
    /// Resolve each target through the CLR so that multicast ordering, bound
    /// receivers, closed generics and exceptions match Delegate.Invoke.
    pub fn call_delegate(&mut self, object: ObjectRef, args: &[Value]) -> Result<Option<Value>> {
        self.thread_status_check()?;
        let top = self.frames.is_empty();
        if top {
            self.reset_step_budget();
        }
        let _root = self.root(object)?;
        let result = self.invoke_delegate_list(&Value::Object(object), args)
            .map_err(|e| self.transport_error(e));
        if top {
            self.pending_exception = None;
        }
        result
    }

    pub fn call(&mut self, method: MethodHandle, args: &[Value]) -> Result<Option<Value>> {
        self.invoke(method, args)
    }
}
