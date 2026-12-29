use super::*;
use crate::resource_limits::{
    check_limit, checked_add, checked_mul, HeapResourceLimits, HeapResourceUsage,
};
use crate::value::{
    FieldHandle, ManagedByRef, MemoryView, MethodHandle, Reinterpreted, RuntimeToken, StructValue,
    TypeHandle,
};
use std::mem::size_of;

enum Part<'a> {
    Value(&'a Value),
    Type(&'a TypeHandle),
    Field(&'a FieldHandle),
    Method(&'a MethodHandle),
    ByRef(&'a ManagedByRef),
}

#[inline]
fn push<'a>(pending: &mut Vec<Part<'a>>, part: Part<'a>) -> Result<()> {
    // The containing slot was already charged. Scalar values and reference
    // identities own no child payload. Avoid growing the traversal stack for
    // these leaves, especially for arrays and fresh class layouts.
    match &part {
        Part::Value(
            Value::I32(_)
            | Value::I64(_)
            | Value::F32(_)
            | Value::F64(_)
            | Value::NativeInt(_)
            | Value::Null
            | Value::Object(_),
        ) => return Ok(()),
        Part::Type(ty) if ty.generic_args.is_empty() => return Ok(()),
        Part::Field(f) if f.owner.generic_args.is_empty() => return Ok(()),
        Part::Method(m) if m.type_args.is_empty() && m.method_args.is_empty() => return Ok(()),
        _ => {}
    }
    pending
        .try_reserve(1)
        .map_err(|error| Error::ResourceLimit(error.to_string()))?;
    pending.push(part);
    Ok(())
}

fn add(total: &mut usize, count: usize, width: usize) -> Result<()> {
    *total = checked_add(
        *total,
        checked_mul(count, width, "managed payload")?,
        "managed payload",
    )?;
    Ok(())
}

// Account for the first level in place. For List<T>, Dictionary<K,V>
// and their synthetic fields with leaf arguments there is no work stack
// to allocate. Nested metadata is still walked iteratively, and each
// occurrence is charged independently even if its TypeArgs is shared.
fn charge_type<'a>(
    total: &mut usize,
    pending: &mut Vec<Part<'a>>,
    ty: &'a TypeHandle,
) -> Result<()> {
    if !ty.generic_args.is_empty() {
        add(total, ty.generic_args.len(), size_of::<TypeHandle>())?;
        for argument in &ty.generic_args {
            push(pending, Part::Type(argument))?;
        }
    }
    Ok(())
}

fn fields<'a>(
    total: &mut usize,
    pending: &mut Vec<Part<'a>>,
    values: &'a crate::value::FieldMap,
) -> Result<()> {
    add(
        total,
        values.len(),
        size_of::<FieldHandle>() + size_of::<Value>(),
    )?;
    for (field, value) in values {
        charge_type(total, pending, &field.owner)?;
        push(pending, Part::Value(value))?;
    }
    Ok(())
}

fn owned_values(mut total: usize, mut pending: Vec<Part<'_>>) -> Result<usize> {
    while let Some(part) = pending.pop() {
        match part {
            Part::Type(ty) => charge_type(&mut total, &mut pending, ty)?,
            Part::Field(field) => charge_type(&mut total, &mut pending, &field.owner)?,
            Part::Method(method) => {
                add(&mut total, method.type_args.len(), size_of::<TypeHandle>())?;
                add(
                    &mut total,
                    method.method_args.len(),
                    size_of::<TypeHandle>(),
                )?;
                for ty in method.type_args.iter().chain(&method.method_args) {
                    push(&mut pending, Part::Type(ty))?;
                }
            }
            Part::Value(Value::Struct(value)) => {
                add(&mut total, 1, size_of::<StructValue>())?;
                push(&mut pending, Part::Type(&value.ty))?;
                fields(&mut total, &mut pending, &value.fields)?;
            }
            Part::Value(Value::ByRef(value)) => push(&mut pending, Part::ByRef(value))?,
            Part::Value(Value::MethodPtr(method)) => push(&mut pending, Part::Method(method))?,
            Part::Value(Value::Token(token)) => match token {
                RuntimeToken::Type(ty) => push(&mut pending, Part::Type(ty))?,
                RuntimeToken::Method(method) => push(&mut pending, Part::Method(method))?,
                RuntimeToken::Field(field) => push(&mut pending, Part::Field(field))?,
            },
            Part::ByRef(
                ManagedByRef::Field { field, .. }
                | ManagedByRef::Static(field)
                | ManagedByRef::ThreadStatic { field, .. },
            ) => {
                push(&mut pending, Part::Field(field))?;
            }
            Part::ByRef(ManagedByRef::StructField { parent, field }) => {
                add(&mut total, 1, size_of::<ManagedByRef>())?;
                push(&mut pending, Part::Field(field))?;
                push(&mut pending, Part::ByRef(parent))?;
            }
            Part::ByRef(ManagedByRef::MemoryView(view)) => { let MemoryView { source_element, target_element, .. } = &**view; add(&mut total, 1, size_of::<MemoryView>())?;
                push(&mut pending, Part::Type(source_element))?;
                push(&mut pending, Part::Type(target_element))?;
            }
            Part::ByRef(ManagedByRef::Reinterpreted(view)) => { let Reinterpreted { base, source_element, target_element, .. } = &**view;
                add(&mut total, 1, size_of::<Reinterpreted>())?;
                push(&mut pending, Part::ByRef(base))?;
                push(&mut pending, Part::Type(source_element))?;
                push(&mut pending, Part::Type(target_element))?;
            }
            Part::ByRef(ManagedByRef::Native { element, .. }) => {
                push(&mut pending, Part::Type(element))?;
            }
            _ => {}
        }
    }
    Ok(total)
}

pub(crate) fn value_payload_bytes(value: &Value) -> Result<usize> {
    let mut pending = Vec::new();
    push(&mut pending, Part::Value(value))?;
    owned_values(size_of::<Value>(), pending)
}

fn type_owned_bytes(ty: &TypeHandle) -> Result<usize> {
    let mut pending = Vec::new();
    let mut total = 0;
    charge_type(&mut total, &mut pending, ty)?;
    owned_values(total, pending)
}

pub(crate) fn object_payload_bytes(data: &ObjectData) -> Result<usize> {
    let mut total = size_of::<ObjectData>();
    let mut pending = Vec::new();
    match data {
        ObjectData::Instance { ty, fields: values } => {
            charge_type(&mut total, &mut pending, ty)?;
            fields(&mut total, &mut pending, values)?;
        }
        ObjectData::String(text) => add(&mut total, text.len(), size_of::<u16>())?,
        ObjectData::Array {
            element_type,
            lengths,
            lower_bounds,
            elements,
        } => {
            charge_type(&mut total, &mut pending, element_type)?;
            add(&mut total, lengths.len(), size_of::<usize>())?;
            add(&mut total, lower_bounds.len(), size_of::<isize>())?;
            total = checked_add(total, elements.payload_bytes(), "array entries")?;
            // Primitive and packed elements own no further storage.
            if !element_type.is_primitive_scalar() {
                for value in elements.values().unwrap_or_default() {
                    push(&mut pending, Part::Value(value))?;
                }
            }
        }
        ObjectData::Boxed { ty, value } => {
            charge_type(&mut total, &mut pending, ty)?;
            push(&mut pending, Part::Value(value))?;
        }
        ObjectData::Delegate { ty, invocations } => {
            charge_type(&mut total, &mut pending, ty)?;
            add(&mut total, invocations.len(), size_of::<DelegateTarget>())?;
            for invocation in invocations {
                push(&mut pending, Part::Method(&invocation.method))?;
                push(&mut pending, Part::Value(&invocation.target))?;
            }
        }
        ObjectData::Exception {
            ty,
            message,
            stack_trace,
            ..
        } => {
            charge_type(&mut total, &mut pending, ty)?;
            add(&mut total, message.len(), 1)?;
            add(&mut total, stack_trace.len(), size_of::<String>())?;
            for line in stack_trace {
                add(&mut total, line.len(), 1)?;
            }
        }
        ObjectData::Reflection { ty, target } => {
            charge_type(&mut total, &mut pending, ty)?;
            match target {
                RuntimeToken::Type(ty) => charge_type(&mut total, &mut pending, ty)?,
                RuntimeToken::Method(method) => push(&mut pending, Part::Method(method))?,
                RuntimeToken::Field(field) => push(&mut pending, Part::Field(field))?,
            }
        }
    }
    owned_values(total, pending)
}

impl Heap {
    /// The configured logical storage policy. This does not change the legacy
    /// [`HeapConfig::max_objects`] limit; when both are set, both must admit an
    /// allocation.
    pub fn resource_limits(&self) -> &HeapResourceLimits {
        &self.resource_limits
    }

    /// Validate the current heap before replacing its allocation policy.
    /// A rejected update leaves the old policy and all managed state unchanged.
    pub fn set_resource_limits(&mut self, limits: HeapResourceLimits) -> Result<()> {
        self.validate_resource_limits(&limits)?;
        self.resource_limits = limits;
        Ok(())
    }

    /// Measure logical owned storage, including nested value/type/method
    /// payloads, independently of the retained capacity of Rust containers.
    /// Referenced objects are counted once in their own occupied heap slot.
    /// Recompute from the objects so unrestricted host `get_mut` writes cannot
    /// leave a cached counter reporting an artificially smaller usage.
    pub fn resource_usage(&self) -> Result<HeapResourceUsage> {
        let mut usage = HeapResourceUsage {
            live_objects: self.live_objects,
            ..HeapResourceUsage::default()
        };
        for slot in &self.slots {
            if let Some(data) = &slot.data {
                let bytes = object_payload_bytes(data)?;
                usage.live_payload_bytes =
                    checked_add(usage.live_payload_bytes, bytes, "managed heap")?;
                usage.largest_object_payload_bytes = usage.largest_object_payload_bytes.max(bytes);
            }
        }
        usage.pinned_buffer_bytes = self.pinned_buffer_usage()?;
        Ok(usage)
    }

    pub(super) fn pinned_buffer_usage(&self) -> Result<usize> {
        self.native_pins.values().try_fold(0usize, |total, pin| {
            checked_add(total, pin.storage_bytes(), "pinned buffers")
        })
    }

    pub(super) fn check_native_buffer_admission(&self, bytes: usize) -> Result<()> {
        if let Some(limit) = self.resource_limits.max_pinned_buffer_bytes {
            check_limit(
                "owned pinned buffer bytes",
                Some(limit),
                checked_add(self.pinned_buffer_usage()?, bytes, "pinned buffers")?,
            )?;
        }
        Ok(())
    }

    pub(crate) fn validate_resource_limits(&self, limits: &HeapResourceLimits) -> Result<()> {
        let usage = self.resource_usage()?;
        check_limit(
            "live managed objects",
            limits.max_live_objects,
            usage.live_objects,
        )?;
        check_limit(
            "live managed payload bytes",
            limits.max_live_payload_bytes,
            usage.live_payload_bytes,
        )?;
        check_limit(
            "single managed payload bytes",
            limits.max_object_payload_bytes,
            usage.largest_object_payload_bytes,
        )?;
        check_limit(
            "owned pinned buffer bytes",
            limits.max_pinned_buffer_bytes,
            usage.pinned_buffer_bytes,
        )?;
        for slot in &self.slots {
            if let Some(data) = &slot.data {
                Self::check_object_dimensions(limits, data)?;
            }
        }
        Ok(())
    }

    fn check_object_dimensions(limits: &HeapResourceLimits, data: &ObjectData) -> Result<()> {
        match data {
            ObjectData::Array { elements, .. } => check_limit(
                "array element count",
                limits.max_array_elements,
                elements.len(),
            ),
            ObjectData::String(text) => check_limit(
                "UTF-16 string length",
                limits.max_string_code_units,
                text.len(),
            ),
            _ => Ok(()),
        }
    }

    fn check_payload_admission(&self, bytes: usize, replacement: Option<ObjectRef>) -> Result<()> {
        check_limit(
            "single managed payload bytes",
            self.resource_limits.max_object_payload_bytes,
            bytes,
        )?;
        if let Some(limit) = self.resource_limits.max_live_payload_bytes {
            let mut existing = self.resource_usage()?.live_payload_bytes;
            if let Some(object) = replacement {
                existing = existing
                    .checked_sub(object_payload_bytes(self.get(object)?)?)
                    .ok_or_else(|| {
                        Error::InvalidProgram(
                            "heap payload accounting disagrees with occupied slots".into(),
                        )
                    })?;
            }
            check_limit(
                "live managed payload bytes",
                Some(limit),
                checked_add(existing, bytes, "managed heap")?,
            )?;
        }
        Ok(())
    }

    pub(crate) fn check_allocation_budget(&self, data: &ObjectData) -> Result<()> {
        self.check_object_admission()?;
        Self::check_object_dimensions(&self.resource_limits, data)?;
        if self.resource_limits.max_object_payload_bytes.is_some()
            || self.resource_limits.max_live_payload_bytes.is_some()
        {
            self.check_payload_admission(object_payload_bytes(data)?, None)?;
        }
        Ok(())
    }

    fn check_object_admission(&self) -> Result<()> {
        let requested = checked_add(self.live_objects, 1, "managed objects")?;
        check_limit(
            "live managed objects",
            self.resource_limits.max_live_objects,
            requested,
        )?;
        check_limit("legacy managed objects", self.config.max_objects, requested)
    }

    fn check_replacement_target(&self, object: ObjectRef) -> Result<()> {
        self.index(object)?;
        if self.native_pins.contains_key(&object) {
            return Err(Error::InvalidProgram(
                "cannot replace storage while a native pin owns its layout".into(),
            ));
        }
        Ok(())
    }

    fn check_array_storage(
        &self,
        replacement: Option<ObjectRef>,
        element_type: Option<&TypeHandle>,
        count: usize,
        rank: usize,
        value: &Value,
    ) -> Result<()> {
        if let Some(object) = replacement {
            self.check_replacement_target(object)?;
        } else {
            self.check_object_admission()?;
        }
        if rank == 0 {
            return Err(Error::InvalidProgram("array rank must be positive".into()));
        }
        check_limit(
            "array element count",
            self.resource_limits.max_array_elements,
            count,
        )?;
        // Reject representation arithmetic overflow before a backing-vector
        // allocation even when no policy ceiling has been selected.
        let dimensions = checked_mul(
            rank,
            size_of::<usize>() + size_of::<isize>(),
            "array dimensions",
        )?;
        let base_bytes = checked_add(size_of::<ObjectData>(), dimensions, "array")?;
        checked_add(
            base_bytes,
            checked_mul(count, size_of::<Value>(), "array entries")?,
            "array",
        )?;
        if self.resource_limits.max_object_payload_bytes.is_some()
            || self.resource_limits.max_live_payload_bytes.is_some()
        {
            let element_bytes = if count == 0 {
                0
            } else {
                value_payload_bytes(value)?
            };
            let bytes = checked_add(
                base_bytes,
                checked_mul(count, element_bytes, "array elements")?,
                "array",
            )?;
            let type_bytes = element_type.map(type_owned_bytes).transpose()?.unwrap_or(0);
            self.check_payload_admission(
                checked_add(bytes, type_bytes, "array type")?,
                replacement,
            )?;
        }
        Ok(())
    }

    /// Check a new repeated-value array before allocating its backing vector.
    /// This overload does not charge owned generic arguments of the element
    /// type. Use [`Self::check_array_allocation_for_type`] for an exact estimate;
    /// [`Self::allocate`] always performs the final complete admission check.
    pub fn check_array_allocation(&self, count: usize, rank: usize, value: &Value) -> Result<()> {
        self.check_array_storage(None, None, count, rank, value)
    }

    /// The replacement form of [`Self::check_array_allocation`]. The current
    /// object's payload is deducted and its occupied slot is not charged twice.
    pub fn check_array_replacement(
        &self,
        object: ObjectRef,
        count: usize,
        rank: usize,
        value: &Value,
    ) -> Result<()> {
        self.check_array_storage(Some(object), None, count, rank, value)
    }

    /// Exact preflight for a repeated-value array, including owned element-type
    /// generic arguments. No backing vector is allocated by this check.
    pub fn check_array_allocation_for_type(
        &self,
        element_type: &TypeHandle,
        count: usize,
        rank: usize,
        value: &Value,
    ) -> Result<()> {
        self.check_array_storage(None, Some(element_type), count, rank, value)
    }

    /// Exact preflight for replacing an existing array/constructor placeholder.
    pub fn check_array_replacement_for_type(
        &self,
        object: ObjectRef,
        element_type: &TypeHandle,
        count: usize,
        rank: usize,
        value: &Value,
    ) -> Result<()> {
        self.check_array_storage(Some(object), Some(element_type), count, rank, value)
    }

    /// Preflight a UTF-16 allocation before materializing its backing vector.
    pub fn check_string_allocation(&self, count: usize) -> Result<()> {
        self.check_object_admission()?;
        self.check_string_storage(None, count)
    }

    /// Preflight UTF-16 replacement without charging another object or retaining
    /// the placeholder's old payload in the proposed live-payload total.
    pub fn check_string_replacement(&self, object: ObjectRef, count: usize) -> Result<()> {
        self.check_replacement_target(object)?;
        self.check_string_storage(Some(object), count)
    }

    fn check_string_storage(&self, replacement: Option<ObjectRef>, count: usize) -> Result<()> {
        check_limit(
            "UTF-16 string length",
            self.resource_limits.max_string_code_units,
            count,
        )?;
        let bytes = checked_add(
            size_of::<ObjectData>(),
            checked_mul(count, 2, "UTF-16 string")?,
            "UTF-16 string",
        )?;
        self.check_payload_admission(bytes, replacement)
    }

    /// Replace storage after validating shape, edges and the resource policy.
    /// This is the budget-aware alternative to unrestricted host `get_mut`.
    pub fn replace_data(&mut self, object: ObjectRef, data: ObjectData) -> Result<()> {
        self.check_replacement_target(object)?;
        let index = self.index(object)?;
        self.validate_shape(&data)?;
        Self::check_object_dimensions(&self.resource_limits, &data)?;
        // As for initial allocation, only walk the nested logical payload
        // when a byte ceiling is active. Shape, pins, dimensions and every
        // outgoing reference still need validation on an unlimited heap.
        if self.payload_limited() {
            self.check_payload_admission(object_payload_bytes(&data)?, Some(object))?;
        }
        let mut invalid = None;
        data.visit_object_refs(|child| {
            if invalid.is_none() {
                invalid = self.get(child).err();
            }
        });
        if let Some(error) = invalid {
            return Err(error);
        }
        *self.data_mut(index) = data;
        Ok(())
    }

    /// Admit replacement values within an unchanged array layout. This leaves
    /// its Vec allocation and any active native mirror untouched until the
    /// caller commits the already validated slots without a safepoint.
    pub(crate) fn admit_array_value_update(
        &self,
        object: ObjectRef,
        start: usize,
        values: &[Value],
    ) -> Result<()> {
        let data = self.get(object)?;
        let ObjectData::Array { elements, .. } = data else {
            return Err(crate::Error::InvalidProgram("array update owner".into()));
        };
        let end = start
            .checked_add(values.len())
            .filter(|end| *end <= elements.len())
            .ok_or_else(|| crate::Error::InvalidProgram("array update bounds".into()))?;
        for value in values {
            let mut error = None;
            value.visit_object_refs(|child| {
                if error.is_none() {
                    error = self.get(child).err();
                }
            });
            if let Some(error) = error {
                return Err(error);
            }
        }
        if self.resource_limits.max_live_payload_bytes.is_none()
            && self.resource_limits.max_object_payload_bytes.is_none()
        {
            return Ok(());
        }
        let mut bytes = object_payload_bytes(data)?;
        for value in elements.range_to_vec(start, end - start)? {
            bytes = bytes
                .checked_sub(value_payload_bytes(&value)?)
                .ok_or_else(|| {
                    crate::Error::InvalidProgram("array payload charge underflow".into())
                })?;
        }
        for value in values {
            bytes = checked_add(bytes, value_payload_bytes(value)?, "array updated payload")?;
        }
        self.check_payload_admission(bytes, Some(object))
    }

    /// Whether value updates are charged against payload limits.
    pub(crate) fn payload_limited(&self) -> bool {
        self.resource_limits.max_live_payload_bytes.is_some()
            || self.resource_limits.max_object_payload_bytes.is_some()
    }
    pub(crate) fn admit_value_update(
        &self,
        object: ObjectRef,
        old: &Value,
        new: &Value,
    ) -> Result<()> {
        let mut error = None;
        new.visit_object_refs(|child| {
            if error.is_none() {
                error = self.get(child).err();
            }
        });
        if let Some(error) = error {
            return Err(error);
        }
        if self.resource_limits.max_live_payload_bytes.is_none()
            && self.resource_limits.max_object_payload_bytes.is_none()
        {
            return Ok(());
        }
        let bytes = object_payload_bytes(self.get(object)?)?
            .checked_sub(value_payload_bytes(old)?)
            .ok_or_else(|| crate::Error::InvalidProgram("value payload charge underflow".into()))?;
        self.check_payload_admission(
            checked_add(bytes, value_payload_bytes(new)?, "updated value")?,
            Some(object),
        )
    }

    /// Native mirrors may update multiple padded values in one return. Check
    /// their combined retained payload before publishing the first object.
    pub(crate) fn admit_native_updates(&self, updates: &[(ObjectRef, ObjectData)]) -> Result<()> {
        if self.resource_limits.max_live_payload_bytes.is_none()
            && self.resource_limits.max_object_payload_bytes.is_none()
        {
            return Ok(());
        }
        let mut total = self.resource_usage()?.live_payload_bytes;
        for (object, data) in updates {
            let bytes = object_payload_bytes(data)?;
            check_limit(
                "single managed payload bytes",
                self.resource_limits.max_object_payload_bytes,
                bytes,
            )?;
            total = total
                .checked_sub(object_payload_bytes(self.get(*object)?)?)
                .ok_or_else(|| {
                    crate::Error::InvalidProgram("native update payload charge underflow".into())
                })?;
            total = checked_add(total, bytes, "native updated payload")?;
        }
        check_limit(
            "live managed payload bytes",
            self.resource_limits.max_live_payload_bytes,
            total,
        )
    }

    pub(crate) fn commit_native_updates(
        &mut self,
        updates: Vec<(ObjectRef, ObjectData)>,
    ) -> Result<()> {
        for (object, _) in &updates {
            self.index(*object)?;
        }
        self.admit_native_updates(&updates)?;
        // Native codecs already checked the unchanged reference-free layouts.
        // No callback, allocation or admission follows the first publication.
        for (object, data) in updates {
            *self.data_mut(object.slot as usize) = data;
        }
        Ok(())
    }

    /// Stage one object's mutation in a private copy, validate its complete
    /// shape/edges/policy, then publish it at the same managed identity. An error
    /// from either the closure or validation leaves the object unchanged.
    ///
    /// The closure must not rely on rollback of its own external side effects.
    /// The staging copy and allocator/container capacity are outside logical
    /// retained-payload accounting. This API is not a process RSS/OOM guarantee.
    /// Objects with active native mirrors cannot be replaced by this helper.
    pub fn mutate_data<T>(
        &mut self,
        object: ObjectRef,
        mutate: impl FnOnce(&mut ObjectData) -> Result<T>,
    ) -> Result<T> {
        self.check_replacement_target(object)?;
        let mut staged = self.get(object)?.clone();
        let result = mutate(&mut staged)?;
        self.replace_data(object, staged)?;
        Ok(result)
    }
}
