//! Typed byte aliases retain their original managed owner. A read gathers the
//! requested native-endian bytes from its current values; a write validates and
//! decodes every affected value before committing to that same owner.
use super::*;
use crate::heap::{
    decode_native_value, encode_native_value, NativeValueKind, NativeValueLayout, RootedObject,
};
mod addresses;

#[cfg(test)]
mod tests;
#[cfg(test)]
mod output_tests;

#[derive(Clone, Debug)]
pub(crate) struct MemoryViewLayout {
    layout: NativeValueLayout,
    default: Value,
}

fn bytes(count: usize) -> Result<Vec<u8>> {
    let mut result = Vec::new();
    result
        .try_reserve_exact(count)
        .map_err(|e| Error::ResourceLimit(e.to_string()))?;
    result.resize(count, 0);
    Ok(result)
}

impl Runtime {
    /// Extend existing output validators with the byte-address contract. Check
    /// before callbacks or destination writes, including an interior field of
    /// a readonly byte view. Existing validators still own non-view references
    /// and the declared type of a nested field.
    pub(crate) fn validate_memory_view_output(
        &self,
        address: &ManagedByRef,
        expected: Option<&TypeHandle>,
    ) -> Result<()> {
        if Self::address_is_readonly(address) {
            return Err(invalid("output reference is readonly"));
        }
        match address {
            ManagedByRef::Native { .. } | ManagedByRef::Reinterpreted(_) => {
                if expected.is_some_and(|expected| Some(expected) != address.view_element()) {
                    return Err(invalid("output byte reference has a different declared type"));
                }
                self.read_byref(address)?;
                return Ok(());
            }
            _ => {}
        }
        let mut root = address;
        while let ManagedByRef::StructField { parent, .. } = root {
            root = parent;
        }
        if let ManagedByRef::MemoryView(view) = root {
        let MemoryView { read_only, .. } = &**view;
            if *read_only {
                return Err(invalid("output reference is a readonly byte view"));
            }
            if let ManagedByRef::MemoryView(view) = address {
        let MemoryView { target_element, .. } = &**view;
                if expected.is_some_and(|expected| expected != target_element) {
                    return Err(invalid(
                        "output byte view has a different declared element type",
                    ));
                }
            }
            self.read_byref(address)?;
        }
        Ok(())
    }

    pub(crate) fn memory_view_layout(&mut self, element: &TypeHandle) -> Result<Arc<MemoryViewLayout>> {
        if let Some(layout) = self.memory_view_layouts.get(element) {
            return Ok(layout.clone());
        }
        // Managed-reference containment is checked even for an empty input.
        let layout = self.reference_free_value_layout(element)?;
        let default = self.default_value(element)?;
        let mut references = false;
        default.visit_object_refs(|_| references = true);
        if references {
            return Err(invalid(
                "reference-free byte codec has a managed default owner",
            ));
        }
        let layout = Arc::new(MemoryViewLayout { layout, default });
        self.memory_view_layouts
            .try_reserve(1)
            .map_err(|e| Error::ResourceLimit(e.to_string()))?;
        self.memory_view_layouts
            .insert(element.clone(), layout.clone());
        Ok(layout)
    }

    pub(crate) fn memory_view_size(&mut self, element: &TypeHandle) -> Result<usize> {
        Ok(self.memory_view_layout(element)?.layout.size)
    }

    fn cached_memory_view_layout(&self, element: &TypeHandle) -> Result<&MemoryViewLayout> {
        self.memory_view_layouts
            .get(element)
            .map(AsRef::as_ref)
            .ok_or_else(|| {
                let name = self.type_name(element).unwrap_or_default();
                invalid(&format!("byte view has no validated value layout for {name}"))
            })
    }

    fn memory_view_storage_bytes(&self, owner: ObjectRef, source: &TypeHandle) -> Result<usize> {
        let layout = &self.cached_memory_view_layout(source)?.layout;
        let count = match self.heap.get(owner)? {
            ObjectData::Array {
                element_type,
                lengths,
                lower_bounds,
                elements,
            } if element_type == source
                && lengths.as_slice() == [elements.len()]
                && lower_bounds.as_slice() == [0] =>
            {
                elements.len()
            }
            ObjectData::String(text) if *source == TypeHandle::builtin(3) => text.len(),
            _ => {
                return Err(invalid(
                    "byte view owner or source element identity changed",
                ))
            }
        };
        count
            .checked_mul(layout.size)
            .ok_or_else(|| invalid("byte view storage size overflow"))
    }

    fn memory_view_range(
        &self,
        owner: ObjectRef,
        source: &TypeHandle,
        offset: usize,
        count: usize,
    ) -> Result<()> {
        let available = self.memory_view_storage_bytes(owner, source)?;
        if offset > available || count > available - offset {
            return Err(invalid("byte view exceeds managed owner bounds"));
        }
        Ok(())
    }

    fn memory_view_read_bytes(
        &self,
        owner: ObjectRef,
        source: &TypeHandle,
        offset: usize,
        count: usize,
    ) -> Result<Vec<u8>> {
        self.memory_view_range(owner, source, offset, count)?;
        let mut output = bytes(count)?;
        if count == 0 {
            return Ok(output);
        }
        let layout = &self.cached_memory_view_layout(source)?.layout;
        let stride = layout.size;
        let end = offset + count;
        // A packed array already holds the native encoding.
        if let ObjectData::Array { elements, .. } = self.heap.get(owner)?
            && let Some(packed) = elements.packed().filter(|p| p.stride() == stride)
        {
            output.copy_from_slice(packed.bytes().get(offset..end).ok_or_else(|| invalid("byte view index"))?);
            return Ok(output);
        }
        match self.heap.get(owner)? {
            ObjectData::Array { elements, .. } => {
                let mut encoded = bytes(stride)?;
                for index in offset / stride..=(end - 1) / stride {
                    encode_native_value(layout, &elements.get(index).ok_or_else(|| invalid("byte view index"))?, &mut encoded)?;
                    let base = index * stride;
                    let from = offset.max(base);
                    let to = end.min(base + stride);
                    output[from - offset..to - offset]
                        .copy_from_slice(&encoded[from - base..to - base]);
                }
            }
            ObjectData::String(text) => {
                for index in offset / 2..=(end - 1) / 2 {
                    let encoded = text[index].to_ne_bytes();
                    let base = index * 2;
                    let from = offset.max(base);
                    let to = end.min(base + 2);
                    output[from - offset..to - offset]
                        .copy_from_slice(&encoded[from - base..to - base]);
                }
            }
            _ => return Err(invalid("invalid byte view owner")),
        }
        Ok(output)
    }

    fn memory_view_write_bytes(
        &mut self,
        owner: ObjectRef,
        source: &TypeHandle,
        offset: usize,
        input: &[u8],
    ) -> Result<()> {
        self.memory_view_range(owner, source, offset, input.len())?;
        let layout = self
            .memory_view_layouts
            .get(source)
            .cloned()
            .ok_or_else(|| invalid("byte view source codec missing"))?;
        if input.is_empty() {
            return Ok(());
        }
        if let ObjectData::String(text) = self.heap.get_mut(owner)? {
            // Only an explicitly writable address (GetReference/Unsafe.AsRef)
            // reaches this path. Ordinary string-backed spans retain readonly.
            for (index, byte) in input.iter().enumerate() {
                let position = offset + index;
                let mut unit = text[position / 2].to_ne_bytes();
                unit[position % 2] = *byte;
                text[position / 2] = u16::from_ne_bytes(unit);
            }
            return Ok(());
        }
        let stride = layout.layout.size;
        if let ObjectData::Array { elements, .. } = self.heap.get_mut(owner)?
            && let Some(packed) = elements.packed_mut().filter(|p| p.stride() == stride)
        {
            packed.bytes_mut().get_mut(offset..offset + input.len()).ok_or_else(|| invalid("byte view index"))?.copy_from_slice(input);
            return Ok(());
        }
        let ObjectData::Array { elements, .. } = self.heap.get(owner)? else {
            return Err(invalid("byte view write owner is not array or string"));
        };
        let first = offset / stride;
        let end = offset + input.len();
        let last = (end - 1) / stride;
        let mut pending = Vec::new();
        pending
            .try_reserve_exact(last - first + 1)
            .map_err(|e| Error::ResourceLimit(e.to_string()))?;
        let mut encoded = bytes(stride)?;
        for index in first..=last {
            let mut value = elements.get(index).ok_or_else(|| invalid("byte view index"))?;
            encode_native_value(&layout.layout, &value, &mut encoded)?;
            let base = index * stride;
            let from = offset.max(base);
            let to = end.min(base + stride);
            encoded[from - base..to - base].copy_from_slice(&input[from - offset..to - offset]);
            decode_native_value(&layout.layout, &encoded, &mut value)?;
            pending.push(value);
        }
        // No managed callback, safepoint or fallible codec follows the first
        // store. In-place element writes preserve active native pin mirrors.
        self.heap.admit_array_value_update(owner,first,&pending)?;
        let ObjectData::Array { elements, .. } = self.heap.get_mut(owner)? else {
            return Err(invalid("byte view owner changed during write"));
        };
        for (k, value) in pending.into_iter().enumerate().take(last + 1 - first) {
            elements.set(first + k, value)?;
        }
        Ok(())
    }

    pub(crate) fn memory_view_read(&self, address: &ManagedByRef) -> Result<Value> {
        let ManagedByRef::MemoryView(view) = address
        else {
            return Err(invalid("expected a typed byte address"));
        };
        let MemoryView { owner, source_element, target_element, byte_offset, .. } = &**view;
        let target = self.cached_memory_view_layout(target_element)?;
        let input =
            self.memory_view_read_bytes(*owner, source_element, *byte_offset, target.layout.size)?;
        let mut value = target.default.clone();
        decode_native_value(&target.layout, &input, &mut value)?;
        Ok(value)
    }

    pub(crate) fn memory_view_write(&mut self, address: &ManagedByRef, value: Value) -> Result<()> {
        let ManagedByRef::MemoryView(view) = address
        else {
            return Err(invalid("expected a typed byte address"));
        };
        let MemoryView { owner, source_element, target_element, byte_offset, read_only, } = &**view;
        if *read_only {
            return Err(invalid("byte view is readonly"));
        }
        if !self.value_fits(&value, target_element)? {
            return Err(invalid("byte view write type identity"));
        }
        let target = self.cached_memory_view_layout(target_element)?;
        let mut output = bytes(target.layout.size)?;
        encode_native_value(&target.layout, &value, &mut output)?;
        self.memory_view_write_bytes(*owner, source_element, *byte_offset, &output)
    }

    /// Validate an existing managed span without materializing its elements.
    /// Constructors enforce covariance for ordinary readonly array views.
    pub(crate) fn span_validate(&self, span: &Value) -> Result<()> {
        let (ty, owner, start, length) = self.span_parts(span)?;
        if length < 0 {
            return Err(invalid("negative span memory range"));
        }
        let element = ty
            .generic_args
            .first()
            .ok_or_else(|| invalid("span has no element type"))?;
        let end = (start as usize)
            .checked_add(length as usize)
            .ok_or_else(|| invalid("span range overflow"))?;
        match owner {
            Value::Null if start == 0 && length == 0 => Ok(()),
            Value::Object(object) => match self.heap.get(object)? {
                ObjectData::Array {
                    element_type,
                    lengths,
                    lower_bounds,
                    elements,
                } if lengths.as_slice() == [elements.len()]
                    && lower_bounds.as_slice() == [0]
                    && end <= elements.len()
                    && (element_type == element
                        || self.base_type_name(&ty)? == "System.ReadOnlySpan`1"
                            && self
                                .span_covariant_elements
                                .contains(&(element_type.clone(), element.clone()))) =>
                {
                    Ok(())
                }
                // MemoryMarshal.AsMemory can expose the existing string owner
                // through Memory<char>. Reading its Span remains supported;
                // its address is still StringElement and every write rejects.
                ObjectData::String(text)
                    if *element == TypeHandle::builtin(3) && end <= text.len() =>
                {
                    Ok(())
                }
                _ => Err(invalid("span owner or bounds are invalid")),
            },
            Value::ByRef(ManagedByRef::MemoryView(view)) => { let MemoryView { owner, source_element, target_element, byte_offset, read_only, } = *view;
                if &target_element != element {
                    return Err(invalid("byte span target element identity"));
                }
                if read_only && self.base_type_name(&ty)? == "System.Span`1" {
                    return Err(invalid("writable span cannot own a readonly byte address"));
                }
                let width = self.cached_memory_view_layout(element)?.layout.size;
                let start = (start as usize)
                    .checked_mul(width)
                    .and_then(|n| byte_offset.checked_add(n))
                    .ok_or_else(|| invalid("byte span start overflow"))?;
                let count = (length as usize)
                    .checked_mul(width)
                    .ok_or_else(|| invalid("byte span length overflow"))?;
                self.memory_view_range(owner, &source_element, start, count)
            }
            Value::ByRef(address @ (ManagedByRef::Native { .. } | ManagedByRef::Reinterpreted { .. })) => {
                let actual = match &address {
                    ManagedByRef::Native { element, .. } => element,
                    ManagedByRef::Reinterpreted(view) => { let Reinterpreted { target_element, .. } = &**view; target_element },
                    _ => unreachable!(),
                };
                if actual != element { return Err(invalid("span byte address type mismatch")); }
                if Self::address_is_readonly(&address) && self.base_type_name(&ty)? == "System.Span`1" {
                    return Err(invalid("writable span owns readonly address"));
                }
                let width = self.cached_memory_view_layout(element)?.layout.size;
                let delta = (start as usize).checked_mul(width).and_then(|n| isize::try_from(n).ok()).ok_or_else(|| invalid("span address overflow"))?;
                let count = (length as usize).checked_mul(width).ok_or_else(|| invalid("span byte length overflow"))?;
                let address = self.address_view_cached(address,element,element,delta,false)?;
                self.validate_address_bytes(&address,count)
            }
            _ => Err(invalid("span owner is not managed storage")),
        }
    }

    pub(crate) fn span_root(&self, span: &Value) -> Result<Option<RootedObject>> {
        self.span_validate(span)?;
        let (_, owner, _, _) = self.span_parts(span)?;
        match owner {
            Value::Null => Ok(None),
            Value::Object(owner) => self.heap.root(owner).map(Some),
            Value::ByRef(ManagedByRef::MemoryView(view)) => self.heap.root(view.owner).map(Some),
            Value::ByRef(address) => {
                let mut object = None;
                Value::ByRef(address).visit_object_refs(|value| object = Some(value));
                object.map(|object| self.heap.root(object)).transpose()
            }
            _ => Err(invalid("invalid span root")),
        }
    }

    pub(crate) fn span_element_address(&self, span: &Value, index: i32) -> Result<ManagedByRef> {
        self.span_validate(span)?;
        let (ty, owner, start, length) = self.span_parts(span)?;
        if index < 0 || index >= length {
            return Err(managed(
                "System.IndexOutOfRangeException",
                "span index outside its bounds",
            ));
        }
        let index = (start as usize)
            .checked_add(index as usize)
            .ok_or_else(|| invalid("span index overflow"))?;
        match owner {
            Value::Object(owner) => {
                if matches!(self.heap.get(owner)?, ObjectData::String(_)) {
                    Ok(ManagedByRef::StringElement {
                        string: owner,
                        index,
                    })
                } else {
                    Ok(ManagedByRef::ArrayElement {
                        array: owner,
                        index,
                    })
                }
            }
            Value::ByRef(ManagedByRef::MemoryView(view)) => { let MemoryView { owner, source_element, target_element, byte_offset, read_only, } = *view;
                let width = self.cached_memory_view_layout(&target_element)?.layout.size;
                let byte_offset = index
                    .checked_mul(width)
                    .and_then(|n| byte_offset.checked_add(n))
                    .ok_or_else(|| invalid("byte view index overflow"))?;
                Ok(ManagedByRef::from(MemoryView {
                    owner,
                    source_element,
                    target_element,
                    byte_offset,
                    read_only: read_only || self.base_type_name(&ty)? == "System.ReadOnlySpan`1",
                }))
            }
            Value::ByRef(address) => {
                let element = &ty.generic_args[0];
                let width = self.cached_memory_view_layout(element)?.layout.size;
                let delta = index.checked_mul(width).and_then(|n| isize::try_from(n).ok()).ok_or_else(|| invalid("span byte element overflow"))?;
                self.address_view_cached(address,element,element,delta,self.base_type_name(&ty)? == "System.ReadOnlySpan`1")
            }
            _ => Err(invalid("span has no addressable owner")),
        }
    }

    pub(crate) fn span_write_values(
        &mut self,
        span: &Value,
        offset: usize,
        values: &[Value],
    ) -> Result<()> {
        self.span_validate(span)?;
        let (ty, owner, start, length) = self.span_parts(span)?;
        if self.base_type_name(&ty)? != "System.Span`1" {
            return Err(invalid("span destination is readonly"));
        }
        let element = ty
            .generic_args
            .first()
            .ok_or_else(|| invalid("span has no element type"))?;
        if offset > length as usize || values.len() > length as usize - offset {
            return Err(invalid("span write exceeds destination bounds"));
        }
        for value in values {
            if !self.value_fits(value, element)? {
                return Err(invalid("span write value type differs"));
            }
        }
        if values.is_empty() {
            return Ok(());
        }
        match owner {
            Value::Object(owner) => {
                self.heap.admit_array_value_update(owner,start as usize+offset,values)?;
                let ObjectData::Array { elements, .. } = self.heap.get_mut(owner)? else {
                    return Err(invalid("span write owner"));
                };
                let begin = start as usize + offset;
                elements.write_range(begin, values)?;
                Ok(())
            }
            Value::ByRef(ManagedByRef::MemoryView(view)) => { let MemoryView { owner, source_element, target_element, byte_offset, read_only, } = *view;
                if read_only {
                    return Err(invalid("byte view destination is readonly"));
                }
                let target = self.cached_memory_view_layout(&target_element)?;
                let size = target.layout.size;
                let count = values
                    .len()
                    .checked_mul(size)
                    .ok_or_else(|| invalid("byte span write length overflow"))?;
                let mut output = bytes(count)?;
                for (value, block) in values.iter().zip(output.chunks_exact_mut(size)) {
                    encode_native_value(&target.layout, value, block)?;
                }
                let begin = (start as usize)
                    .checked_add(offset)
                    .and_then(|n| n.checked_mul(size))
                    .and_then(|n| byte_offset.checked_add(n))
                    .ok_or_else(|| invalid("byte span write offset overflow"))?;
                self.memory_view_write_bytes(owner, &source_element, begin, &output)
            }
            Value::ByRef(address) => {
                let layout = self.memory_view_layout(element)?;
                let count = values.len().checked_mul(layout.layout.size).ok_or_else(|| invalid("span write byte count overflow"))?;
                let mut output = bytes(count)?;
                for (value, block) in values.iter().zip(output.chunks_exact_mut(layout.layout.size)) {
                    encode_native_value(&layout.layout,value,block)?;
                }
                let delta = (start as usize).checked_add(offset).and_then(|n| n.checked_mul(layout.layout.size)).and_then(|n| isize::try_from(n).ok()).ok_or_else(|| invalid("span write offset overflow"))?;
                let address = self.address_view_cached(address,element,element,delta,false)?;
                self.address_write_bytes(&address,&output)
            }
            _ => Err(invalid("span write has no array owner")),
        }
    }

    pub(crate) fn span_storage_equal(&self, left: &Value, right: &Value) -> Result<bool> {
        self.span_validate(left)?;
        self.span_validate(right)?;
        let (a, ao, ast, al) = self.span_parts(left)?;
        let (b, bo, bst, bl) = self.span_parts(right)?;
        if a.generic_args != b.generic_args || al != bl {
            return Ok(false);
        }
        if !matches!(ao, Value::ByRef(_)) && !matches!(bo, Value::ByRef(_)) {
            return Ok(ao == bo && ast == bst);
        }
        if matches!(ao, Value::ByRef(ManagedByRef::Native { .. } | ManagedByRef::Reinterpreted { .. }))
            || matches!(bo, Value::ByRef(ManagedByRef::Native { .. } | ManagedByRef::Reinterpreted { .. })) {
            return Ok(self.address_identity(&self.span_reference(left)?)? == self.address_identity(&self.span_reference(right)?)?);
        }
        let width = self
            .cached_memory_view_layout(&a.generic_args[0])?
            .layout
            .size;
        let position = |owner: Value, start: i32| -> Result<(Option<ObjectRef>, usize)> {
            let delta = (start as usize)
                .checked_mul(width)
                .ok_or_else(|| invalid("span identity overflow"))?;
            match owner {
                Value::Null => Ok((None, delta)),
                Value::Object(owner) => Ok((Some(owner), delta)),
                Value::ByRef(ManagedByRef::MemoryView(view)) => { let MemoryView { owner, byte_offset, .. } = *view; Ok((
                    Some(owner),
                    byte_offset
                        .checked_add(delta)
                        .ok_or_else(|| invalid("span identity offset overflow"))?,
                )) },
                _ => Err(invalid("span identity owner")),
            }
        };
        Ok(position(ao, ast)? == position(bo, bst)?)
    }

    /// Equivalent of MemoryMarshal.AsBytes(array.AsSpan(0, count)).
    /// Keep the original owner alive, and never reinterpret reference arrays.
    pub fn array_byte_span(&mut self, array: &Value, count: i32, stride: i32) -> Result<Value> {
        let byte = TypeHandle::builtin(5);
        let mut bytes = self.builtin_type("System.Span`1");
        bytes.generic_args = vec![byte.clone()].into();
        if matches!(array, Value::Null) || count == 0 {
            return self.span_from_array(&bytes, Value::Null, 0, None);
        }
        let element = match self.heap.get(array.as_object()?)? {
            ObjectData::Array { element_type, .. } => element_type.clone(),
            _ => return Err(invalid("byte view requires an array")),
        };
        if usize::try_from(stride).ok() != Some(self.memory_view_size(&element)?) {
            return Err(invalid("byte view stride differs from element layout"));
        }
        let mut typed = bytes.clone();
        typed.generic_args = vec![element.clone()].into();
        let source = self.span_from_array(&typed, array.clone(), 0, Some(count))?;
        self.memory_view_cast(&source, &element, &byte, &bytes)
    }

    pub(crate) fn memory_view_cast(
        &mut self,
        input: &Value,
        from: &TypeHandle,
        to: &TypeHandle,
        span_type: &TypeHandle,
    ) -> Result<Value> {
        let source_layout = self.memory_view_layout(from)?;
        let target_layout = self.memory_view_layout(to)?;
        self.span_validate(input)?;
        let (input_type, owner, start, length) = self.span_parts(input)?;
        if input_type.generic_args != [from.clone()] || span_type.generic_args != [to.clone()] {
            return Err(invalid("MemoryMarshal cast element identity"));
        }
        let readonly = self.base_type_name(span_type)? == "System.ReadOnlySpan`1";
        if !readonly && self.base_type_name(span_type)? != "System.Span`1" {
            return Err(invalid("MemoryMarshal destination is not a span"));
        }
        if !readonly && self.base_type_name(&input_type)? != "System.Span`1" {
            return Err(invalid(
                "MemoryMarshal cannot make a writable view of a readonly span",
            ));
        }
        // CLR computes Cast's intermediate product in 64 bits even on a
        // 32-bit target. Do not truncate it before checking the result count.
        let byte_count = (length as u64)
            .checked_mul(source_layout.layout.size as u64)
            .ok_or_else(|| managed("System.OverflowException", "span byte length overflow"))?;
        let count = i32::try_from(byte_count / target_layout.layout.size as u64)
            .map_err(|_| managed("System.OverflowException", "span element count overflow"))?;
        let byte_count = usize::try_from(byte_count).map_err(|_| {
            Error::ResourceLimit("span storage exceeds the target address width".into())
        })?;
        let delta = (start as usize)
            .checked_mul(source_layout.layout.size)
            .ok_or_else(|| invalid("MemoryMarshal source offset overflow"))?;
        if let Value::ByRef(address @ (ManagedByRef::Native { .. } | ManagedByRef::Reinterpreted { .. })) = &owner {
            let delta = isize::try_from(delta).map_err(|_| invalid("MemoryMarshal source offset overflow"))?;
            let address = self.address_view_cached(address.clone(),from,to,delta,readonly)?;
            return Ok(self.span_view(span_type,Value::ByRef(address),0,count));
        }
        let (owner, source, byte_offset, readonly) = match owner {
            Value::Null => return Ok(self.span_view(span_type, Value::Null, 0, 0)),
            Value::Object(owner) => {
                if !readonly && matches!(self.heap.get(owner)?, ObjectData::String(_)) {
                    return Err(Error::Unsupported(
                        "writable byte aliases over string-backed Memory are not supported".into(),
                    ));
                }
                self.memory_view_range(owner, from, delta, byte_count)?;
                (owner, from.clone(), delta, readonly)
            }
            Value::ByRef(ManagedByRef::MemoryView(view)) => { let MemoryView { owner, source_element, byte_offset, read_only, .. } = *view; (
                owner,
                source_element,
                byte_offset
                    .checked_add(delta)
                    .ok_or_else(|| invalid("MemoryMarshal nested offset overflow"))?,
                readonly || read_only,
            ) },
            _ => return Err(invalid("MemoryMarshal cast source owner")),
        };
        if readonly && self.base_type_name(span_type)? == "System.Span`1" {
            return Err(invalid("MemoryMarshal byte storage is readonly"));
        }
        // A readonly byte address must remain readonly after a cast back to
        // its original array element type. ArrayElement has no readonly bit;
        // retain MemoryView in that case. StringElement is itself readonly.
        if source == *to
            && byte_offset % target_layout.layout.size == 0
            && (!readonly || matches!(self.heap.get(owner)?, ObjectData::String(_)))
        {
            let start = i32::try_from(byte_offset / target_layout.layout.size)
                .map_err(|_| invalid("span start overflow"))?;
            return Ok(self.span_view(span_type, Value::Object(owner), start, count));
        }
        let owner = Value::ByRef(ManagedByRef::from(MemoryView {
            owner,
            source_element: source,
            target_element: to.clone(),
            byte_offset,
            read_only: readonly,
        }));
        Ok(self.span_view(span_type, owner, 0, count))
    }
}

impl Runtime {
    /// Native bytes of a span's elements, which must be blittable.
    pub fn span_image(&mut self, span: &Value) -> Result<Vec<u8>> {
        let Some((address, length)) = self.span_bytes(span, true)? else { return Ok(Vec::new()) };
        self.address_read_bytes(&address, length)
    }

    /// Overwrite the leading elements of a writable span from native bytes.
    pub fn span_assign_image(&mut self, span: &Value, image: &[u8]) -> Result<()> {
        let Some((address, length)) = self.span_bytes(span, false)? else {
            return if image.is_empty() { Ok(()) } else { Err(invalid("span image exceeds destination")) };
        };
        if image.len() > length {
            return Err(invalid("span image exceeds destination"));
        }
        self.address_write_bytes(&address, image)
    }

    fn span_bytes(&mut self, span: &Value, read_only: bool) -> Result<Option<(ManagedByRef, usize)>> {
        let (ty, _, _, length) = self.span_parts(span)?;
        if length == 0 {
            return Ok(None);
        }
        let element = ty.generic_args.first().cloned().ok_or_else(|| invalid("span has no element type"))?;
        let width = self.memory_view_layout(&element)?.layout.size;
        let first = self.span_element_address(span, 0)?;
        let bytes = usize::try_from(length).ok().and_then(|n| n.checked_mul(width)).ok_or_else(|| invalid("span byte length overflow"))?;
        Ok(Some((self.address_view(first, &element, &element, 0, read_only)?, bytes)))
    }
}
