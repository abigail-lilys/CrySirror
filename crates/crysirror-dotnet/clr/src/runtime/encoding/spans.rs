//! Span and bounded-pointer entry points over the same stateful codecs used by
//! the array API. Storage remains live across guest fallback callbacks.
use super::*;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Operation {
    Count,
    Write,
    String,
    Try,
    Convert,
}

impl Runtime {
    pub(super) fn enc_buffer_root(&self, buffer: EncodingBuffer<'_>) -> Result<Option<RootedObject>> {
        match buffer {
            EncodingBuffer::Array(object, _) => self.heap.root(object).map(Some),
            EncodingBuffer::Span(span) => self.span_root(span),
        }
    }

    pub(super) fn enc_buffer_write(
        &mut self, buffer: Option<EncodingBuffer<'_>>, offset: usize, values: &[u16],
    ) -> Result<()> {
        match buffer {
            None => Ok(()),
            Some(EncodingBuffer::Array(object, start)) => self.enc_write(Some(object), start + offset, values),
            Some(EncodingBuffer::Span(span)) => {
                let values = values.iter().map(|n| Value::I32(i32::from(*n))).collect::<Vec<_>>();
                self.span_write_values(span, offset, &values)
            }
        }
    }

    fn enc_span_type(&mut self, element: u32, writable: bool) -> TypeHandle {
        let mut ty = self.builtin_type(if writable { "System.Span`1" } else { "System.ReadOnlySpan`1" });
        ty.generic_args.push(TypeHandle::builtin(element));
        ty
    }

    fn enc_pointer_view(&mut self, pointer: &Value, count: i32, element: u32, writable: bool) -> Result<Value> {
        let address = pointer.as_native_int()? as usize;
        if address == 0 { return Err(null("conversion pointer")); }
        if count < 0 { return Err(range("conversion pointer count")); }
        let element_type = TypeHandle::builtin(element);
        self.memory_view_layout(&element_type)?;
        let ty = self.enc_span_type(element, writable);
        let span = self.span_view(&ty, Value::ByRef(ManagedByRef::Native {
            address, element: element_type.into(), read_only: !writable,
        }), 0, count);
        // Native addresses are restricted to this domain's live allocations,
        // stack storage and pin mirrors by the shared memory-view validator.
        self.span_validate(&span)?;
        Ok(span)
    }

    fn enc_pointer_arguments(&self, args: &[Value], has_destination: bool) -> Result<()> {
        // Public pointer overloads check both null pointers before counts;
        // validate these CLR arguments before the domain's storage bounds.
        if args[1].as_native_int()? == 0
            || has_destination && args[3].as_native_int()? == 0 {
            return Err(null("conversion pointer"));
        }
        if args[2].as_i32()? < 0 || has_destination && args[4].as_i32()? < 0 {
            return Err(range("conversion pointer count"));
        }
        Ok(())
    }

    fn enc_span_input(&mut self, span: &Value, element: u32) -> VmResult<Vec<u16>> {
        let count = self.enc_span_validate(span, element, false)?;
        let _root = self.span_root(span)?;
        if self.config.max_steps.is_some_and(|limit| (count as u64) > limit.saturating_sub(self.steps)) {
            return Err(Error::ResourceLimit("encoding input work budget".into()).into());
        }
        let mut units = Vec::new();
        units.try_reserve_exact(count).map_err(|error| Error::ResourceLimit(error.to_string()))?;
        for index in 0..count {
            self.enc_tick()?;
            units.push(self.read_byref(&self.span_element_address(span, index as i32)?)?.as_i32()? as u16);
        }
        Ok(units)
    }

    fn enc_span_destination(&self, span: &Value, element: u32) -> Result<usize> {
        let count = self.enc_span_validate(span, element, true)?;
        if count != 0 {
            self.validate_memory_view_output(&self.span_element_address(span, 0)?, Some(&TypeHandle::builtin(element)))?;
        }
        Ok(count)
    }

    fn enc_span_validate(&self, span: &Value, element: u32, writable: bool) -> Result<usize> {
        let (ty, _, _, length) = self.span_parts(span)?;
        if ty.generic_args != [TypeHandle::builtin(element)]
            || self.base_type_name(&ty)? != if writable { "System.Span`1" } else { "System.ReadOnlySpan`1" }
        {
            return Err(invalid("incorrect encoding span type"));
        }
        self.span_validate(span)?;
        Ok(length as usize)
    }

    fn enc_span_outputs(&mut self, slots: &[Value], types: &[u32]) -> Result<()> {
        for (slot, code) in slots.iter().zip(types) {
            let Value::ByRef(address) = slot else { return Err(invalid("encoding out argument must be a managed reference")); };
            if self.address_element_type(address)? != TypeHandle::builtin(*code) {
                return Err(invalid("encoding out reference has the wrong element type"));
            }
            self.validate_memory_view_output(address, Some(&TypeHandle::builtin(*code)))?;
            self.read_byref(address)?;
        }
        Ok(())
    }

    fn enc_write_outputs(&mut self, slots: &[Value], values: &[i32]) -> Result<()> {
        for (slot, value) in slots.iter().zip(values) {
            let Value::ByRef(address) = slot else { return Err(invalid("encoding out argument must be a managed reference")); };
            self.write_byref(address, Value::I32(*value))?;
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn enc_convert_view(
        &mut self, state: ObjectRef, input: &[u16], source: &Value,
        destination: Option<&Value>, capacity: usize, encoder: bool,
        flush: bool, partial: bool, count: bool,
    ) -> VmResult<(usize, Vec<u16>, bool)> {
        let dest = destination.map(EncodingBuffer::Span);
        let live = Some(EncodingBuffer::Span(source));
        if encoder {
            self.enc_encode_buffers(state, input, capacity, flush, partial, count, dest, 0, live)
        } else {
            self.enc_decode_buffers(state, input, capacity, flush, partial, count, dest, 0, live)
        }
    }

    pub(super) fn encoding_view_api(
        &mut self, e: &ExternalMethod, args: &[Value], encoding: ObjectRef,
    ) -> Option<VmResult<Option<Value>>> {
        if e.name == "get_Preamble" && self.enc_signature(e, true, &[], S(5, false)) {
            return Some((|| {
                let kind = self.enc_int(encoding, KIND)?;
                let units = if self.enc_int(encoding, BOM)? != 0 { super::api::prefix(kind) } else { &[] };
                let ty = self.enc_span_type(5, false);
                if units.is_empty() { return Ok(Some(self.span_view(&ty, Value::Null, 0, 0))); }
                // Preamble views share immutable backing storage. GetPreamble
                // continues to return its independent mutable byte array.
                let field = FieldHandle::new(usize::MAX, CACHE + 32 + kind as u32, self.builtin_type(ENC));
                let array = if let Some(array) = self.statics.get(&field) { array.clone() } else {
                    let array = Value::Object(self.enc_array(5, units)?);
                    self.statics.insert(field, array.clone());
                    array
                };
                Ok(Some(self.span_from_array(&ty, array, 0, None)?))
            })());
        }
        let encoder = matches!(e.name.as_str(), "GetByteCount" | "GetBytes" | "TryGetBytes");
        let input_code = if encoder { 3 } else { 5 };
        let output_code = if encoder { 5 } else { 3 };
        let operation = match e.name.as_str() {
            "GetByteCount" | "GetCharCount" => Operation::Count,
            "GetBytes" | "GetChars" => Operation::Write,
            "GetString" => Operation::String,
            "TryGetBytes" | "TryGetChars" => Operation::Try,
            _ => return None,
        };
        let result = if operation == Operation::String { P(14) } else { P(8) };
        let span = match operation {
            Operation::Count | Operation::String => self.enc_signature(e, true, &[S(input_code, false)], result.clone()),
            Operation::Write => self.enc_signature(e, true, &[S(input_code, false), S(output_code, true)], result.clone()),
            Operation::Try => self.enc_signature(e, true, &[S(input_code, false), S(output_code, true), R(8)], P(2)),
            _ => false,
        };
        let pointer = match operation {
            Operation::Count | Operation::String => self.enc_signature(e, true, &[T(input_code), P(8)], result),
            Operation::Write => self.enc_signature(e, true, &[T(input_code), P(8), T(output_code), P(8)], P(8)),
            _ => false,
        };
        if !span && !pointer { return None; }
        Some((|| {
            if pointer { self.enc_pointer_arguments(args, operation == Operation::Write)?; }
            let input_view;
            let source = if pointer {
                input_view = self.enc_pointer_view(&args[1], args[2].as_i32()?, input_code, false)?;
                &input_view
            } else { &args[1] };
            let input = self.enc_span_input(source, input_code)?;
            let _source_root = self.span_root(source)?;
            let output_view;
            let destination = if matches!(operation, Operation::Write | Operation::Try) {
                Some(if pointer {
                    output_view = self.enc_pointer_view(&args[3], args[4].as_i32()?, output_code, true)?;
                    &output_view
                } else { &args[2] })
            } else { None };
            let capacity = destination.map(|s| self.enc_span_destination(s, output_code)).transpose()?.unwrap_or(usize::MAX);
            let _destination_root = destination.map(|s| self.span_root(s)).transpose()?;
            if operation == Operation::Try { self.enc_span_outputs(&args[3..4], &[8])?; }
            if operation == Operation::Write && !encoder && self.enc_int(encoding, KIND)? == 6 && input.len() > capacity {
                return Err(argument("conversion output too small").into());
            }
            let state = self.enc_state(encoding, encoder)?;
            let _state_root = self.heap.root(state)?;
            if operation == Operation::String {
                let count = self.enc_convert_view(state, &input, source, None, usize::MAX, false, true, false, true)?.1.len();
                i32::try_from(count).map_err(|_| range("conversion count"))?;
                let state = self.enc_state(encoding, false)?;
                let mut output = self.enc_convert_view(state, &input, source, None, count, false, true, false, false)?.1;
                output.resize(count, 0);
                return Ok(Some(Value::Object(self.string_utf16(output)?)));
            }
            // Unicode, UTF32 and code-page classes inherit the count-first
            // base Try implementation. UTF8/ASCII and Latin1 encoding have
            // specialized one-pass implementations with visible prefix writes.
            let kind = self.enc_int(encoding, KIND)?;
            let direct_try = matches!(kind, 0 | 3) || kind == 6 && encoder;
            let mut state = state;
            if operation == Operation::Try && !direct_try {
                let count = self.enc_convert_view(state, &input, source, None, usize::MAX, encoder, true, false, true)?.1.len();
                if count > capacity {
                    self.enc_write_outputs(&args[3..4], &[0])?;
                    return Ok(Some(Value::I32(0)));
                }
                state = self.enc_state(encoding, encoder)?;
            }
            let converted = self.enc_convert_view(state, &input, source, destination, capacity, encoder, true, false, operation == Operation::Count);
            let (_, output, _) = match converted {
                Err(Trap::Error(Error::Managed { type_name, message, .. }))
                    if operation == Operation::Try && direct_try
                        && type_name == "System.ArgumentException" && message == "conversion output too small" => {
                    // Even a buffer that holds no first scalar enters NLS's
                    // slow path and constructs a custom fallback buffer.
                    self.enc_buffer(state, encoder)?;
                    self.enc_write_outputs(&args[3..4], &[0])?;
                    return Ok(Some(Value::I32(0)));
                }
                result => result?,
            };
            let count = i32::try_from(output.len()).map_err(|_| range("conversion count"))?;
            if operation == Operation::Try {
                self.enc_write_outputs(&args[3..4], &[count])?;
                Ok(Some(Value::I32(1)))
            } else { Ok(Some(Value::I32(count))) }
        })())
    }

    pub(super) fn encoding_state_view_api(
        &mut self, e: &ExternalMethod, args: &[Value], state: ObjectRef, encoder: bool,
    ) -> Option<VmResult<Option<Value>>> {
        let operation = if e.name == if encoder { "GetByteCount" } else { "GetCharCount" } {
            Operation::Count
        } else if e.name == if encoder { "GetBytes" } else { "GetChars" } {
            Operation::Write
        } else if e.name == "Convert" { Operation::Convert } else { return None; };
        let input_code = if encoder { 3 } else { 5 };
        let output_code = if encoder { 5 } else { 3 };
        let span = match operation {
            Operation::Count => self.enc_signature(e, true, &[S(input_code, false), P(2)], P(8)),
            Operation::Write => self.enc_signature(e, true, &[S(input_code, false), S(output_code, true), P(2)], P(8)),
            Operation::Convert => self.enc_signature(e, true, &[S(input_code, false), S(output_code, true), P(2), R(8), R(8), R(2)], P(1)),
            _ => false,
        };
        let pointer = match operation {
            Operation::Count => self.enc_signature(e, true, &[T(input_code), P(8), P(2)], P(8)),
            Operation::Write => self.enc_signature(e, true, &[T(input_code), P(8), T(output_code), P(8), P(2)], P(8)),
            Operation::Convert => self.enc_signature(e, true, &[T(input_code), P(8), T(output_code), P(8), P(2), R(8), R(8), R(2)], P(1)),
            _ => false,
        };
        if !span && !pointer { return None; }
        Some((|| {
            if matches!(self.enc_field(state, KIND)?, Value::Null) {
                return Err(Error::Unsupported("guest Encoder/Decoder base Span or pointer algorithms without a supported state descriptor".into()).into());
            }
            if pointer { self.enc_pointer_arguments(args, operation != Operation::Count)?; }
            let input_view;
            let source = if pointer {
                input_view = self.enc_pointer_view(&args[1], args[2].as_i32()?, input_code, false)?;
                &input_view
            } else { &args[1] };
            let input = self.enc_span_input(source, input_code)?;
            let _source_root = self.span_root(source)?;
            let output_view;
            let destination = if operation != Operation::Count {
                Some(if pointer {
                    output_view = self.enc_pointer_view(&args[3], args[4].as_i32()?, output_code, true)?;
                    &output_view
                } else { &args[2] })
            } else { None };
            let capacity = destination.map(|s| self.enc_span_destination(s, output_code)).transpose()?.unwrap_or(usize::MAX);
            let _destination_root = destination.map(|s| self.span_root(s)).transpose()?;
            let flush_slot = if operation == Operation::Count { if pointer { 3 } else { 2 } } else if pointer { 5 } else { 3 };
            let flush = args[flush_slot].as_i32()? != 0;
            if operation == Operation::Convert {
                self.enc_span_outputs(&args[flush_slot + 1..], &[8, 8, 2])?;
            }
            let (used, output, complete) = self.enc_convert_view(state, &input, source, destination, capacity, encoder, flush,
                operation == Operation::Convert, operation == Operation::Count)?;
            let count = i32::try_from(output.len()).map_err(|_| range("conversion count"))?;
            if operation == Operation::Convert {
                self.enc_write_outputs(&args[flush_slot + 2..flush_slot + 3], &[count])?;
                self.enc_write_outputs(&args[flush_slot + 1..flush_slot + 2], &[used as i32])?;
                self.enc_write_outputs(&args[flush_slot + 3..], &[i32::from(complete)])?;
                Ok(None)
            } else { Ok(Some(Value::I32(count))) }
        })())
    }
}
