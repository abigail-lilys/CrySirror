use super::*;

impl Runtime {
    fn rm_read_source(&mut self, source: &Value) -> VmResult<Vec<u8>> {
        if matches!(source, Value::Null) {
            return Err(null("stream").into());
        }
        let object = source.as_object()?;
        let _root = self.root(object)?;
        if let Err(error) = self.io_stream_read(object, 0) {
            return Err(match error {
                Error::Managed { ref type_name, .. }
                    if matches!(
                        type_name.as_str(),
                        "System.ObjectDisposedException" | "System.NotSupportedException"
                    ) =>
                {
                    managed(
                        "System.ArgumentException",
                        "resource stream is not readable",
                    )
                }
                other => other,
            }
            .into());
        }
        if self.io_stream_position(object)? != 0 {
            return Err(Error::Unsupported(
                "ResourceReader requires a stream positioned at its resource image origin".into(),
            )
            .into());
        }
        let mut bytes = Vec::new();
        loop {
            let chunk = self.io_stream_read(object, 8192)?;
            if chunk.is_empty() {
                break;
            }
            bytes
                .try_reserve(chunk.len())
                .map_err(|_| managed("System.OutOfMemoryException", "resource image"))?;
            bytes.extend_from_slice(&chunk);
            self.rm_work(chunk.len())?;
        }
        Ok(bytes)
    }
    pub(super) fn rm_close(&mut self, object: ObjectRef) -> Result<()> {
        if self.rm_get(object, CLOSED)?.as_i32()? != 0 {
            return Ok(());
        }
        let source = self.rm_get(object, SOURCE)?;
        self.rm_set(object, CLOSED, Value::I32(1))?;
        self.rm_set(object, ENTRIES, Value::Null)?;
        self.rm_set(object, SOURCE, Value::Null)?;
        if let Value::Object(source) = source {
            let ty = self.base_type_name(&self.object_type_data(self.heap.get(source)?))?;
            if ty == READER {
                self.rm_close(source)?;
            } else {
                self.io_close_stream(source)?;
            }
        }
        Ok(())
    }
    pub(super) fn resource_reader_dispatch(
        &mut self,
        e: &ExternalMethod,
        args: &[Value],
        object: ObjectRef,
        owner: &str,
        actual: &str,
        p: &[&str],
        result: &str,
    ) -> VmResult<Option<Value>> {
        let reader = actual == READER;
        let direct = matches!(owner, SET | RUNTIME_SET | READER);
        match e.name.as_str() {
            ".ctor"
                if direct
                    && actual != RUNTIME_SET
                    && result == "System.Void"
                    && p == ["System.IO.Stream"] =>
            {
                let _receiver = self.root(object)?;
                let bytes = self.rm_read_source(&args[1])?;
                self.rm_initialize(object, &bytes, args[1].clone(), if reader { 0 } else { 2 })?;
                Ok(None)
            }
            ".ctor"
                if actual == SET
                    && owner == SET
                    && result == "System.Void"
                    && p == ["System.Resources.IResourceReader"] =>
            {
                if matches!(args[1], Value::Null) {
                    return Err(null("reader").into());
                }
                let source = args[1].as_object()?;
                let source_type = self.value_type(&args[1])?;
                if self.base_type_name(&source_type)? != READER {
                    return Err(Error::Unsupported(
                        "ResourceSet with custom IResourceReader".into(),
                    )
                    .into());
                }
                self.rm_check_open(source, true)?;
                let array = self.rm_get(source, ENTRIES)?;
                self.rm_set(object, ENTRIES, array)?;
                self.rm_set(object, CLOSED, Value::I32(0))?;
                self.rm_set(object, SOURCE, args[1].clone())?;
                self.rm_set(object, MODE, Value::I32(2))?;
                for entry in self.rm_entries(object)? {
                    self.rm_entry_value(entry, true)?;
                }
                Ok(None)
            }
            "Close" | "Dispose"
                if p.is_empty()
                    && result == "System.Void"
                    && (direct
                        || owner == "System.IDisposable"
                        || owner == "System.Resources.IResourceReader") =>
            {
                self.rm_close(object)?;
                Ok(None)
            }
            "GetEnumerator"
                if p.is_empty()
                    && ((direct || owner == "System.Resources.IResourceReader")
                        && result == "System.Collections.IDictionaryEnumerator"
                        || owner == "System.Collections.IEnumerable"
                            && result == "System.Collections.IEnumerator") =>
            {
                self.rm_check_open(object, reader)?;
                let mode = self.rm_get(object, MODE)?;
                let count = self.rm_entries(object)?.len();
                let snapshot = if mode.as_i32()? == 2 {
                    self.rm_get(object, ENTRIES)?
                } else {
                    Value::Null
                };
                Ok(Some(self.rm_instance(
                    ENUMERATOR,
                    &[
                        (SOURCE, Value::Object(object)),
                        (POSITION, Value::I32(-1)),
                        (MODE, mode),
                        (ENTRIES, snapshot),
                        (COUNT, Value::I32(count as i32)),
                    ],
                )?))
            }
            "GetObject" | "GetString"
                if !reader
                    && direct
                    && (p == ["System.String"] || p == ["System.String", "System.Boolean"])
                    && result
                        == if e.name == "GetString" {
                            "System.String"
                        } else {
                            "System.Object"
                        } =>
            {
                self.rm_check_open(object, false)?;
                let name = self.rm_name(&args[1])?;
                let ignore = args.len() == 3 && args[2].as_i32()? != 0;
                match self.rm_find(object, &name, ignore)? {
                    Some(entry) => {
                        let value =
                            self.rm_entry_value(entry, self.rm_get(object, MODE)?.as_i32()? == 2)?;
                        if e.name == "GetString"
                            && !matches!(value, Value::Null)
                            && self.rm_get(entry, CODE)?.as_i32()? != 1
                        {
                            return Err(invalid_operation("resource is not a string").into());
                        }
                        Ok(Some(value))
                    }
                    None => Ok(Some(Value::Null)),
                }
            }
            "GetResourceData"
                if reader
                    && owner == READER
                    && p == ["System.String", "System.String&", "System.Byte[]&"]
                    && result == "System.Void" =>
            {
                self.rm_check_open(object, true)?;
                let name = self.rm_name(&args[1])?;
                let entry = self.rm_find(object, &name, false)?.ok_or_else(|| {
                    managed("System.ArgumentException", "resource name was not found")
                })?;
                let code = self.rm_get(entry, CODE)?.as_i32()? as u32;
                let typename = if let Some(name) = file_format::type_name(code) {
                    Value::Object(self.string(&format!("ResourceTypeCode.{name}"))?)
                } else {
                    self.rm_get(entry, CUSTOM)?
                };
                let bytes = self.rm_byte_values(&self.rm_get(entry, DATA)?)?;
                let data = self.rm_bytes(&bytes)?;
                let (Value::ByRef(type_out), Value::ByRef(data_out)) = (&args[2], &args[3]) else {
                    return Err(invalid("GetResourceData requires byrefs").into());
                };
                self.write_byref(type_out, typename)?;
                self.write_byref(data_out, data)?;
                Ok(None)
            }
            "GetDefaultReader" | "GetDefaultWriter"
                if !reader && direct && p.is_empty() && result == "System.Type" =>
            {
                let ty = self.builtin_type(if e.name == "GetDefaultReader" {
                    READER
                } else {
                    "System.Resources.ResourceWriter"
                });
                Ok(Some(Value::Object(
                    self.reflection_object(RuntimeToken::Type(ty.into()))?,
                )))
            }
            _ => Err(unsupported(e)),
        }
    }
    pub(super) fn resource_enumerator_dispatch(
        &mut self,
        e: &ExternalMethod,
        object: ObjectRef,
        owner: &str,
        p: &[&str],
        result: &str,
    ) -> VmResult<Option<Value>> {
        let ordinary = owner == "System.Collections.IEnumerator" || owner == ENUMERATOR;
        let dict = owner == "System.Collections.IDictionaryEnumerator" || owner == ENUMERATOR;
        let valid = p.is_empty()
            && match e.name.as_str() {
                "MoveNext" => (ordinary || dict) && result == "System.Boolean",
                "Reset" => (ordinary || dict) && result == "System.Void",
                "get_Current" => ordinary && result == "System.Object",
                "get_Key" | "get_Value" => dict && result == "System.Object",
                "get_Entry" => dict && result == "System.Collections.DictionaryEntry",
                _ => false,
            };
        if !valid {
            return Err(unsupported(e));
        }
        let source = self.rm_get(object, SOURCE)?.as_object()?;
        let mode = self.rm_get(object, MODE)?.as_i32()?;
        let count = self.rm_get(object, COUNT)?.as_i32()? as usize;
        let position = self.rm_get(object, POSITION)?.as_i32()?;
        if e.name == "Reset" {
            if mode != 2 {
                self.rm_check_open(source, true)?;
            }
            self.rm_set(object, POSITION, Value::I32(-1))?;
            return Ok(None);
        }
        if e.name == "MoveNext" {
            let position = (i64::from(position) + 1).min(count as i64) as i32;
            self.rm_set(object, POSITION, Value::I32(position))?;
            return Ok(Some(Value::I32(i32::from((position as usize) < count))));
        }
        if mode != 2 {
            self.rm_check_open(source, true)?;
        }
        let entries = self.rm_entries(if mode == 2 { object } else { source })?;
        if position < 0 || position as usize >= entries.len() {
            return Err(invalid_operation("resource cursor is before or after its entries").into());
        }
        let entry = entries[position as usize];
        let key = self.rm_get(entry, NAME)?;
        if e.name == "get_Key" {
            return Ok(Some(key));
        }
        let value = self.rm_entry_value(entry, mode == 2)?;
        if e.name == "get_Value" {
            return Ok(Some(value));
        }
        let ty = self.builtin_type("System.Collections.DictionaryEntry");
        let value = self.ordered_pair(&ty, key, value);
        Ok(Some(if e.name == "get_Current" {
            self.box_for_type(value, &ty)?
        } else {
            value
        }))
    }
}
