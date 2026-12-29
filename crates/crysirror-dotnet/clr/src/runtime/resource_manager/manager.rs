use super::*;

struct Fallback {
    neutral: String,
    satellite: bool,
    version: [u16; 4],
}
fn attribute_string(bytes: &[u8], position: &mut usize) -> Result<String> {
    let first = *bytes.get(*position).ok_or_else(file_format::corrupt)?;
    *position += 1;
    if first == 255 {
        return Err(file_format::corrupt());
    }
    let count = if first < 128 {
        usize::from(first)
    } else if first & 192 == 128 {
        let last = *bytes.get(*position).ok_or_else(file_format::corrupt)?;
        *position += 1;
        (usize::from(first & 63) << 8) | usize::from(last)
    } else if first & 224 == 192 {
        let tail = bytes
            .get(*position..*position + 3)
            .ok_or_else(file_format::corrupt)?;
        *position += 3;
        (usize::from(first & 31) << 24)
            | (usize::from(tail[0]) << 16)
            | (usize::from(tail[1]) << 8)
            | usize::from(tail[2])
    } else {
        return Err(file_format::corrupt());
    };
    let end = position
        .checked_add(count)
        .ok_or_else(file_format::corrupt)?;
    let text = std::str::from_utf8(bytes.get(*position..end).ok_or_else(file_format::corrupt)?)
        .map_err(|_| file_format::corrupt())?;
    *position = end;
    Ok(text.to_owned())
}
impl Runtime {
    fn rm_fallback(&self, assembly: usize) -> Result<Fallback> {
        let image = self.assembly(assembly)?;
        let mut fallback = Fallback {
            neutral: String::new(),
            satellite: false,
            version: image.version,
        };
        for attribute in image.custom_attributes_for(0x2000_0001) {
            let ty = image.custom_attribute_type_name(attribute)?;
            if !matches!(
                ty.as_str(),
                "System.Resources.NeutralResourcesLanguageAttribute"
                    | "System.Resources.SatelliteContractVersionAttribute"
            ) {
                continue;
            }
            if attribute.value.get(..2) != Some([1, 0].as_slice()) {
                return Err(file_format::corrupt());
            }
            let mut position = 2;
            let text = attribute_string(&attribute.value, &mut position)?;
            if ty.ends_with("NeutralResourcesLanguageAttribute") {
                fallback.neutral = culture::canonical(&text)?;
                if attribute.value.len() == position + 6 {
                    let location = u32::from_le_bytes(
                        attribute.value[position..position + 4].try_into().unwrap(),
                    );
                    if location > 1 {
                        return Err(managed(
                            "System.ArgumentException",
                            "invalid neutral resource fallback location",
                        ));
                    }
                    fallback.satellite = location == 1;
                    position += 4;
                }
            } else {
                let values = text
                    .split('.')
                    .map(str::parse::<u16>)
                    .collect::<std::result::Result<Vec<_>, _>>()
                    .map_err(|_| {
                        managed(
                            "System.ArgumentException",
                            "invalid satellite contract version",
                        )
                    })?;
                if !(2..=4).contains(&values.len()) {
                    return Err(managed(
                        "System.ArgumentException",
                        "invalid satellite contract version",
                    ));
                }
                fallback.version = [0; 4];
                fallback.version[..values.len()].copy_from_slice(&values);
            }
            if attribute.value.get(position..) != Some([0, 0].as_slice()) {
                return Err(Error::Unsupported(
                    "named resource fallback attribute arguments".into(),
                ));
            }
        }
        Ok(fallback)
    }
    fn rm_chain(&self, culture: &str, fallback: &Fallback, parents: bool) -> Vec<String> {
        let mut chain = Vec::new();
        let mut name = culture;
        loop {
            if name == fallback.neutral {
                name = "";
            }
            chain.push(name.to_owned());
            if name.is_empty() || !parents {
                break;
            }
            name = culture::parent(name);
        }
        chain
    }
    fn rm_cache_lookup(&self, manager: ObjectRef, name: &str) -> Result<Option<ObjectRef>> {
        for pair in self.array_elements(&self.rm_get(manager, CACHE)?)? {
            let pair = pair.as_object()?;
            if self.get_string(self.rm_get(pair, NAME)?.as_object()?)? == name {
                return Ok(Some(self.rm_get(pair, VALUE)?.as_object()?));
            }
        }
        Ok(None)
    }
    fn rm_cache_insert(&mut self, manager: ObjectRef, name: &str, set: ObjectRef) -> Result<()> {
        if self.rm_cache_lookup(manager, name)?.is_some() {
            return Ok(());
        }
        let mut entries = self.array_elements(&self.rm_get(manager, CACHE)?)?;
        let name = Value::Object(self.string(name)?);
        entries.push(self.rm_instance(
            "UnityClr.ResourceCacheEntry",
            &[(NAME, name), (VALUE, Value::Object(set))],
        )?);
        let array = self.make_array(TypeHandle::builtin(28), entries)?;
        self.rm_set(manager, CACHE, Value::Object(array))
    }
    fn rm_load_set(
        &mut self,
        manager: ObjectRef,
        name: &str,
        fallback: &Fallback,
        create: bool,
        throw_missing: bool,
    ) -> VmResult<Option<ObjectRef>> {
        if let Some(set) = self.rm_cache_lookup(manager, name)? {
            return Ok(Some(set));
        }
        if !create {
            return Ok(None);
        }
        let assembly = self.rm_get(manager, ASSEMBLY)?.as_i64()? as usize;
        let base = self.get_string(self.rm_get(manager, BASE)?.as_object()?)?;
        let culture = if name.is_empty() && fallback.satellite {
            fallback.neutral.as_str()
        } else {
            name
        };
        let target = if culture.is_empty() {
            Some(assembly)
        } else {
            let mut identity = self.assembly(assembly)?.identity()?;
            identity.name.push_str(".resources");
            identity.culture = culture.to_ascii_lowercase();
            identity.version = fallback.version;
            self.assembly_identities.get(&identity).copied()
        };
        let file = if culture.is_empty() {
            format!("{base}.resources")
        } else {
            format!("{base}.{culture}.resources")
        };
        let bytes = match target {
            Some(target) => self
                .resource_bytes_for_name(target, &file)?
                .map(<[u8]>::to_vec),
            None => None,
        };
        let Some(bytes) = bytes else {
            if name.is_empty() && throw_missing {
                return Err(managed(
                    if fallback.satellite {
                        "System.Resources.MissingSatelliteAssemblyException"
                    } else {
                        "System.Resources.MissingManifestResourceException"
                    },
                    "required neutral resources are not present in exactly bound loaded assemblies",
                )
                .into());
            }
            return Ok(None);
        };
        let mode = self.rm_get(manager, SET_TYPE)?.as_i32()?;
        let set = self
            .rm_instance(if mode == 2 { SET } else { RUNTIME_SET }, &[])?
            .as_object()?;
        let _root = self.root(set)?;
        self.rm_initialize(set, &bytes, Value::Null, mode)?;
        self.rm_cache_insert(manager, name, set)?;
        Ok(Some(set))
    }
    fn rm_get_set(
        &mut self,
        manager: ObjectRef,
        culture: &str,
        create: bool,
        parents: bool,
    ) -> VmResult<Option<ObjectRef>> {
        let assembly = self.rm_get(manager, ASSEMBLY)?.as_i64()? as usize;
        let fallback = self.rm_fallback(assembly)?;
        let mut visited = Vec::new();
        for name in self.rm_chain(culture, &fallback, parents) {
            visited.push(name.clone());
            if let Some(set) = self.rm_load_set(manager, &name, &fallback, create, parents)? {
                for name in visited {
                    self.rm_cache_insert(manager, &name, set)?;
                }
                return Ok(Some(set));
            }
        }
        Ok(None)
    }
    fn rm_manager_value(
        &mut self,
        manager: ObjectRef,
        name: &[u16],
        culture: &str,
        method: &str,
    ) -> VmResult<Value> {
        let assembly = self.rm_get(manager, ASSEMBLY)?.as_i64()? as usize;
        let fallback = self.rm_fallback(assembly)?;
        let ignore = self.rm_get(manager, IGNORE)?.as_i32()? != 0;
        let mut visited = Vec::new();
        let mut last_set = None;
        for culture in self.rm_chain(culture, &fallback, true) {
            visited.push(culture.clone());
            let Some(set) = self.rm_load_set(manager, &culture, &fallback, true, true)? else {
                continue;
            };
            for name in visited.drain(..) {
                self.rm_cache_insert(manager, &name, set)?;
            }
            if last_set == Some(set) {
                continue;
            }
            last_set = Some(set);
            self.rm_check_open(set, false)?;
            let Some(entry) = self.rm_find(set, name, ignore)? else {
                continue;
            };
            let code = self.rm_get(entry, CODE)?.as_i32()?;
            if code == 0 {
                continue;
            }
            if method == "GetString" && code != 1 || method == "GetStream" && code != 33 {
                return Err(
                    invalid_operation("resource type does not match the requested getter").into(),
                );
            }
            if method == "GetObject" && code == 33 {
                let data = self.rm_byte_values(&self.rm_get(entry, DATA)?)?;
                let mut data = file_format::Cursor::new(&data);
                let length = data.length()?;
                return Ok(self.io_readonly_memory_stream(data.take(length)?)?);
            }
            return Ok(self.rm_entry_value(entry, self.rm_get(set, MODE)?.as_i32()? == 2)?);
        }
        Ok(Value::Null)
    }
    pub(super) fn resource_manager_dispatch(
        &mut self,
        e: &ExternalMethod,
        args: &[Value],
        object: ObjectRef,
        p: &[&str],
        result: &str,
    ) -> VmResult<Option<Value>> {
        if self.base_type_name(&e.owner)? != MANAGER {
            return Err(unsupported(e));
        }
        match e.name.as_str() {
            ".ctor"
                if result == "System.Void"
                    && (p == ["System.String", "System.Reflection.Assembly"]
                        || p == ["System.String", "System.Reflection.Assembly", "System.Type"]
                        || p == ["System.Type"]) =>
            {
                let (base, assembly) = if p == ["System.Type"] {
                    if matches!(args[1], Value::Null) {
                        return Err(null("resourceSource").into());
                    }
                    let ty = self.reflected_type(&args[1])?;
                    (
                        self.base_type_name(&ty)?,
                        self.assembly_for_reflected_type(&ty)?,
                    )
                } else {
                    if matches!(args[1], Value::Null) {
                        return Err(null("baseName").into());
                    }
                    if matches!(args[2], Value::Null) {
                        return Err(null("assembly").into());
                    }
                    (
                        self.get_string(args[1].as_object()?)?.into(),
                        self.reflected_resource_assembly(&args[2])?,
                    )
                };
                let mut mode = 1;
                if p.len() == 3 && !matches!(args[3], Value::Null) {
                    let ty = self.reflected_type(&args[3])?;
                    if self.base_type_name(&ty)? != SET {
                        return Err(
                            Error::Unsupported("custom ResourceSet subclasses".into()).into()
                        );
                    }
                    mode = 2;
                }
                self.rm_fallback(assembly)?;
                let base = Value::Object(self.string(&base)?);
                let cache = self.make_array(TypeHandle::builtin(28), vec![])?;
                for (token, value) in [
                    (BASE, base),
                    (ASSEMBLY, Value::I64(assembly as i64)),
                    (IGNORE, Value::I32(0)),
                    (CACHE, Value::Object(cache)),
                    (SET_TYPE, Value::I32(mode)),
                ] {
                    self.rm_set(object, token, value)?;
                }
                Ok(None)
            }
            "get_BaseName" if p.is_empty() && result == "System.String" => {
                Ok(Some(self.rm_get(object, BASE)?))
            }
            "get_IgnoreCase" if p.is_empty() && result == "System.Boolean" => {
                Ok(Some(self.rm_get(object, IGNORE)?))
            }
            "set_IgnoreCase" if p == ["System.Boolean"] && result == "System.Void" => {
                self.rm_set(
                    object,
                    IGNORE,
                    Value::I32(i32::from(args[1].as_i32()? != 0)),
                )?;
                Ok(None)
            }
            "get_ResourceSetType" if p.is_empty() && result == "System.Type" => {
                let ty = self.builtin_type(if self.rm_get(object, SET_TYPE)?.as_i32()? == 2 {
                    SET
                } else {
                    RUNTIME_SET
                });
                Ok(Some(Value::Object(
                    self.reflection_object(RuntimeToken::Type(ty.into()))?,
                )))
            }
            "GetString" | "GetObject" | "GetStream"
                if (p == ["System.String"] || p == ["System.String", CULTURE])
                    && result
                        == match e.name.as_str() {
                            "GetString" => "System.String",
                            "GetStream" => "System.IO.UnmanagedMemoryStream",
                            _ => "System.Object",
                        } =>
            {
                let name = self.rm_name(&args[1])?;
                let culture = self.resource_culture_name(args.get(2).unwrap_or(&Value::Null))?;
                let _root = self.root(object)?;
                Ok(Some(
                    self.rm_manager_value(object, &name, &culture, &e.name)?,
                ))
            }
            "GetResourceSet"
                if p == [CULTURE, "System.Boolean", "System.Boolean"] && result == SET =>
            {
                if matches!(args[1], Value::Null) {
                    return Err(null("culture").into());
                }
                let culture = self.resource_culture_name(&args[1])?;
                let _root = self.root(object)?;
                Ok(Some(
                    self.rm_get_set(
                        object,
                        &culture,
                        args[2].as_i32()? != 0,
                        args[3].as_i32()? != 0,
                    )?
                    .map(Value::Object)
                    .unwrap_or(Value::Null),
                ))
            }
            "ReleaseAllResources" if p.is_empty() && result == "System.Void" => {
                let mut sets = std::collections::HashSet::new();
                for pair in self.array_elements(&self.rm_get(object, CACHE)?)? {
                    sets.insert(self.rm_get(pair.as_object()?, VALUE)?.as_object()?);
                }
                for set in sets {
                    self.rm_close(set)?;
                }
                let cache = self.make_array(TypeHandle::builtin(28), vec![])?;
                self.rm_set(object, CACHE, Value::Object(cache))?;
                Ok(None)
            }
            _ => Err(unsupported(e)),
        }
    }
}
