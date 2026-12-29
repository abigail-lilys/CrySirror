//! Assembly manifest resources backed by validated immutable PE image slices.
//! Stream positions and reflection descriptors are ordinary traced fields; no
//! native pointer or inferred filesystem path is exposed.
use super::*;

#[path = "assembly_resources/registration.rs"]
mod registration;
#[cfg(test)]
#[path = "assembly_resources/tests.rs"]
mod tests;
pub(crate) use registration::AssemblyResourceRegistry;

const ASSEMBLY: u32 = 0xf990_0001;
const RESOURCE: u32 = 0xf990_0002;
const POSITION: u32 = 0xf990_0003;
const OPEN: u32 = 0xf990_0004;
const REFERENCED: u32 = 0xf990_0005;
const FILE_NAME: u32 = 0xf990_0006;
const LOCATION: u32 = 0xf990_0007;
const ASSEMBLY_CACHE: u32 = 0xf990_0008;
const PAYLOAD: u32 = 0xf990_0009;
const METADATA_OWNER: u32 = 0xf990_000a;
const STREAM: &str = "UnityClr.ManifestResourceStream";

fn unsupported(e: &ExternalMethod) -> Trap {
    Error::Unsupported(format!(
        "assembly resource method {} {:?}",
        e.name, e.signature
    ))
    .into()
}
fn disposed() -> Error {
    managed(
        "System.ObjectDisposedException",
        "resource stream is closed",
    )
}
fn readonly() -> Error {
    managed(
        "System.NotSupportedException",
        "resource stream is read-only",
    )
}
fn argument(message: &str) -> Error {
    managed("System.ArgumentException", message)
}
fn range(message: &str) -> Error {
    managed("System.ArgumentOutOfRangeException", message)
}

#[derive(Clone, Copy)]
struct ResolvedResource {
    assembly: usize,
    token: u32,
    forwarded: bool,
}

impl Runtime {
    pub(crate) fn assembly_resources_call(
        &mut self,
        e: &ExternalMethod,
        args: &[Value],
    ) -> Option<VmResult<Option<Value>>> {
        if !e.owner.is_builtin() {
            return None;
        }
        let owner = self.base_type_name(&e.owner).ok()?;
        let type_assembly = matches!(
            owner.as_str(),
            "System.Type" | "System.RuntimeType" | "System.Reflection.TypeInfo"
        ) && e.name == "get_Assembly";
        let assembly_api = matches!(
            owner.as_str(),
            "System.Reflection.Assembly" | "System.Reflection.RuntimeAssembly"
        );
        let info_api = owner == "System.Reflection.ManifestResourceInfo";
        let stream_api = matches!(
            owner.as_str(),
            "System.IO.Stream"
                | "System.IO.UnmanagedMemoryStream"
                | "UnityClr.ManifestResourceStream"
                | "System.IDisposable"
        ) && args
            .first()
            .and_then(|v| self.deref(v).ok())
            .and_then(|v| self.value_type(&v).ok())
            .is_some_and(|ty| {
                ty.is_builtin() && self.base_type_name(&ty).ok().as_deref() == Some(STREAM)
            });
        if !type_assembly && !assembly_api && !info_api && !stream_api {
            return None;
        }
        Some((|| {
            // async_interface_call's private descriptor carries concrete
            // parameter/return types in method_args. Guest MemberRefs retain
            // their real assembly/token and cannot enter this route. Keep
            // ordinary Assembly/ManifestResourceInfo admission unchanged.
            let private_stream = stream_api
                && e.assembly == usize::MAX
                && e.method_token.is_none()
                && e.method_args.len() == e.signature.params.len() + 1
                && e.signature.params.iter().enumerate()
                    .all(|(index, sig)| *sig == TypeSig::MVar(index as u32))
                && e.signature.return_type == TypeSig::MVar(e.signature.params.len() as u32);
            if e.signature.explicit_this
                || e.signature.calling_convention != 0
                || e.signature.sentinel.is_some()
                || e.signature.generic_arity != 0
                || !private_stream && !e.method_args.is_empty()
                || !e.owner.generic_args.is_empty()
                || stream_api && !e.signature.has_this
                || e.signature.params.len() + usize::from(e.signature.has_this) != args.len()
            {
                return Err(unsupported(e));
            }
            let parameters = e
                .signature
                .params
                .iter()
                .map(|s| self.resolve_sig(e.assembly, s, &[], &e.method_args))
                .collect::<Result<Vec<_>>>()?;
            let result = self.resolve_sig(e.assembly, &e.signature.return_type, &[], &e.method_args)?;
            if stream_api {
                return self.assembly_resource_stream_call(e, args, &parameters, &result);
            }
            if info_api {
                return self.assembly_resource_info_call(e, args, &parameters, &result);
            }
            let assembly_type = self.builtin_type("System.Reflection.Assembly");
            if type_assembly {
                if !e.signature.has_this || !parameters.is_empty() || result != assembly_type {
                    return Err(unsupported(e));
                }
                let ty = self.reflected_type(&args[0])?;
                let id = self.assembly_for_reflected_type(&ty)?;
                return Ok(Some(self.resource_assembly_object(id)?));
            }
            if !e.signature.has_this {
                match e.name.as_str() {
                    "op_Equality" | "op_Inequality"
                        if parameters == [assembly_type.clone(), assembly_type.clone()]
                            && result == TypeHandle::builtin(2) =>
                    {
                        // RuntimeAssembly objects have canonical reference identity.
                        // Custom Assembly.Equals overrides are outside this route.
                        for value in args {
                            if !matches!(value, Value::Null) {
                                self.reflected_resource_assembly(value)?;
                            }
                        }
                        let equal = args[0] == args[1];
                        return Ok(Some(Value::I32(i32::from(if e.name == "op_Equality" {
                            equal
                        } else {
                            !equal
                        }))));
                    }
                    "GetExecutingAssembly" if parameters.is_empty() && result == assembly_type => {
                        let id =
                            self.frames
                                .last()
                                .map(|f| f.method.assembly)
                                .ok_or_else(|| {
                                    Error::Unsupported(
                                        "GetExecutingAssembly outside managed execution".into(),
                                    )
                                })?;
                        return Ok(Some(self.resource_assembly_object(id)?));
                    }
                    "GetEntryAssembly" if parameters.is_empty() && result == assembly_type => {
                        return Ok(Some(match self.entry_assembly() {
                            Some(id) => self.resource_assembly_object(id)?,
                            None => Value::Null,
                        }));
                    }
                    "GetAssembly"
                        if parameters == [self.builtin_type("System.Type")]
                            && result == assembly_type =>
                    {
                        if matches!(args[0], Value::Null) {
                            return Err(managed("System.ArgumentNullException", "type").into());
                        }
                        let ty = self.reflected_type(&args[0])?;
                        let id = self.assembly_for_reflected_type(&ty)?;
                        return Ok(Some(self.resource_assembly_object(id)?));
                    }
                    _ => return Err(unsupported(e)),
                }
            }
            let string_type = TypeHandle::builtin(14);
            let names_type = self.compound_type(string_type.clone(), CompoundTypeKind::Vector)?;
            let info_type = self.builtin_type("System.Reflection.ManifestResourceInfo");
            let stream_type = self.builtin_type("System.IO.Stream");
            let type_type = self.builtin_type("System.Type");
            let valid = match e.name.as_str() {
                "get_Location" => parameters.is_empty() && result == string_type,
                "GetManifestResourceNames" => parameters.is_empty() && result == names_type,
                "GetManifestResourceInfo" => {
                    parameters == [string_type.clone()] && result == info_type
                }
                "GetManifestResourceStream" => {
                    (parameters == [string_type.clone()] || parameters == [type_type, string_type])
                        && result == stream_type
                }
                _ => false,
            };
            if !valid {
                return Err(unsupported(e));
            }
            let assembly = self.reflected_resource_assembly(&args[0])?;
            if e.name == "get_Location" {
                return Ok(Some(app_context::assembly_location_value(self, assembly)?));
            }
            if e.name == "GetManifestResourceNames" {
                let names = self
                    .assembly(assembly)?
                    .manifest_resources
                    .iter()
                    .map(|r| r.name.clone())
                    .collect::<Vec<_>>();
                let mut values = Vec::with_capacity(names.len());
                for name in names {
                    values.push(Value::Object(self.string(&name)?));
                }
                return Ok(Some(Value::Object(
                    self.make_array(TypeHandle::builtin(14), values)?,
                )));
            }
            let name = if args.len() == 3 {
                self.scoped_resource_name(&args[1], &args[2])?
            } else {
                self.resource_name(&args[1])?
            };
            let Some(resource) = self.resolve_manifest_resource(assembly, &name)? else {
                return Ok(Some(Value::Null));
            };
            if e.name == "GetManifestResourceInfo" {
                return Ok(Some(self.resource_info_object(resource)?));
            }
            Ok(Some(self.resource_stream_object(resource)?))
        })())
    }

    fn resource_field(&self, object: ObjectRef, token: u32) -> Result<Value> {
        match self.heap.get(object)? {
            ObjectData::Instance { ty, fields } => fields
                .get(&FieldHandle::new(usize::MAX, token, ty.clone()))
                .cloned()
                .ok_or_else(|| invalid("uninitialized resource object")),
            _ => Err(invalid("resource object must be an instance")),
        }
    }
    fn resource_set(&mut self, object: ObjectRef, token: u32, value: Value) -> Result<()> {
        match self.heap.get_mut(object)? {
            ObjectData::Instance { ty, fields } => {
                fields.insert(FieldHandle::new(usize::MAX, token, ty.clone()), value);
                Ok(())
            }
            _ => Err(invalid("resource object must be an instance")),
        }
    }
    fn resource_instance(&mut self, name: &str, fields: &[(u32, Value)]) -> Result<Value> {
        let ty = self.builtin_type(name);
        let mut stored_fields = fields
            .iter()
            .map(|(token, value)| {
                (
                    FieldHandle::new(usize::MAX, *token, ty.clone()),
                    value.clone(),
                )
            })
            .collect::<HashMap<_, _>>();
        if let Some((_, Value::I64(assembly))) = fields.iter().find(|(token, _)| *token == ASSEMBLY) {
            let assembly = usize::try_from(*assembly).map_err(|_| invalid("resource assembly index"))?;
            stored_fields.insert(FieldHandle::new(usize::MAX, METADATA_OWNER, ty.clone()),
                Value::Token(RuntimeToken::Type(TypeHandle::new(assembly, 0).into())));
        }
        Ok(Value::Object(
            self.heap.allocate(ObjectData::Instance { ty, fields: stored_fields.into() })?,
        ))
    }
    pub(super) fn resource_assembly_object(&mut self, assembly: usize) -> Result<Value> {
        self.assembly(assembly)?;
        let owner = self.builtin_type("System.Reflection.RuntimeAssembly");
        let cache = FieldHandle::new(assembly, ASSEMBLY_CACHE, owner);
        if let Some(value) = self.statics.get(&cache) {
            return Ok(value.clone());
        }
        let (cache, value) = self.prepare_resource_assembly_object(assembly)?;
        self.statics.insert(cache, value.clone());
        Ok(value)
    }
    /// Reserve the managed descriptor before a new PE image is published.
    /// The caller commits this returned cache entry only after all admission
    /// checks succeed; no guest callback occurs between preparation and commit.
    pub(super) fn prepare_resource_assembly_object(
        &mut self,
        assembly: usize,
    ) -> Result<(FieldHandle, Value)> {
        let owner = self.builtin_type("System.Reflection.RuntimeAssembly");
        let cache = FieldHandle::new(assembly, ASSEMBLY_CACHE, owner);
        self.statics.try_reserve(1)
            .map_err(|error| Error::ResourceLimit(error.to_string()))?;
        let value = self.resource_instance(
            "System.Reflection.RuntimeAssembly",
            &[(ASSEMBLY, Value::I64(assembly as i64))],
        )?;
        Ok((cache, value))
    }
    pub(super) fn reflected_resource_assembly(&self, value: &Value) -> Result<usize> {
        if matches!(value, Value::Null) {
            return Err(managed(
                "System.NullReferenceException",
                "assembly receiver is null",
            ));
        }
        if core_identity::profile_only_assembly(self,value){
            return Err(Error::Unsupported(
                "intrinsic framework Assembly identity has no loaded PE image or manifest resources".into()
            ));
        }
        let object = value.as_object()?;
        let ty = self.object_type_data(self.heap.get(object)?);
        if !ty.is_builtin() || self.base_type_name(&ty)? != "System.Reflection.RuntimeAssembly" {
            return Err(Error::Unsupported(
                "resources on custom Assembly implementations".into(),
            ));
        }
        let id = usize::try_from(self.resource_field(object, ASSEMBLY)?.as_i64()?)
            .map_err(|_| invalid("invalid resource assembly index"))?;
        self.assembly(id)?;
        Ok(id)
    }
    pub(super) fn assembly_for_reflected_type(&self, ty: &TypeHandle) -> Result<usize> {
        let mut ty = ty;
        for _ in 0..128 {
            if let Some((element, _)) = self.compound_elements.get(ty) {
                ty = element;
            } else {
                if ty.is_builtin() {
                    return Err(Error::Unsupported(
                        "Assembly objects for intrinsic framework types have no loaded PE image"
                            .into(),
                    ));
                }
                self.assembly(ty.assembly)?;
                return Ok(ty.assembly);
            }
        }
        Err(invalid("resource type nesting exceeds limit"))
    }
    fn resource_name(&self, value: &Value) -> Result<Vec<u16>> {
        if matches!(value, Value::Null) {
            return Err(managed(
                "System.ArgumentNullException",
                "resource name is null",
            ));
        }
        Self::resource_lookup_name(&self.string_value(value)?)
    }
    fn resource_lookup_name(name: &[u16]) -> Result<Vec<u16>> {
        // The selected CoreCLR resource lookup crosses a UTF-8 native boundary:
        // embedded NUL terminates the name, and invalid UTF-16 uses replacement.
        let name = String::from_utf16_lossy(name)
            .encode_utf16()
            .take_while(|unit| *unit != 0)
            .collect::<Vec<_>>();
        if name.is_empty() {
            return Err(argument("resource name is empty"));
        }
        Ok(name)
    }
    fn scoped_resource_name(&self, ty: &Value, name: &Value) -> Result<Vec<u16>> {
        if matches!(ty, Value::Null) {
            if matches!(name, Value::Null) {
                return Err(managed("System.ArgumentNullException", "type"));
            }
            return self.resource_name(name);
        }
        let ty = self.reflected_type(ty)?;
        let full = self.base_type_name(&ty)?;
        let namespace = full.rsplit_once('.').map(|(namespace, _)| namespace);
        let mut result = namespace.unwrap_or("").encode_utf16().collect::<Vec<_>>();
        if !matches!(name, Value::Null) {
            if namespace.is_some() {
                result.push(b'.' as u16);
            }
            result.extend(self.string_value(name)?);
        }
        Self::resource_lookup_name(&result)
    }
    fn resolve_manifest_resource(
        &self,
        first: usize,
        name: &[u16],
    ) -> Result<Option<ResolvedResource>> {
        let mut assembly = first;
        let mut visited = HashSet::default();
        for _ in 0..128 {
            if !visited.insert(assembly) {
                return Err(Error::TypeLoad(
                    "cyclic manifest resource forwarding".into(),
                ));
            }
            let image = self.assembly(assembly)?;
            let Some(resource) = image
                .manifest_resources
                .iter()
                .find(|r| r.name.encode_utf16().eq(name.iter().copied()))
            else {
                return Ok(None);
            };
            match resource.implementation >> 24 {
                0 | 0x26 => {
                    return Ok(Some(ResolvedResource {
                        assembly,
                        token: resource.token,
                        forwarded: assembly != first,
                    }))
                }
                0x23 => match self.resolve_assembly_reference(assembly, resource.implementation)? {
                    AssemblyBinding::Loaded {
                        assembly: target, ..
                    } => assembly = target,
                    AssemblyBinding::Intrinsic { .. } => {
                        return Err(Error::Unsupported(
                            "manifest resource forwarding to intrinsic-only framework assembly"
                                .into(),
                        ))
                    }
                },
                _ => {
                    return Err(Error::BadImage(
                        "invalid manifest resource implementation".into(),
                    ))
                }
            }
        }
        Err(Error::TypeLoad(
            "manifest resource forwarding depth exceeds 128".into(),
        ))
    }
    fn resource_info_object(&mut self, resource: ResolvedResource) -> Result<Value> {
        let entry = self
            .assembly(resource.assembly)?
            .manifest_resource(resource.token)?
            .clone();
        // CoreCLR 8 lists File-backed resources but does not expose their
        // ManifestResourceInfo. Mono differs; keep both oracle observations.
        if !entry.is_embedded() {
            return Ok(Value::Null);
        }
        let referenced = if resource.forwarded {
            self.resource_assembly_object(resource.assembly)?
        } else {
            Value::Null
        };
        self.resource_instance(
            "System.Reflection.ManifestResourceInfo",
            &[
                (REFERENCED, referenced),
                (FILE_NAME, Value::Null),
                (
                    LOCATION,
                    Value::I32(5 | if resource.forwarded { 2 } else { 0 }),
                ),
            ],
        )
    }
    fn assembly_resource_info_call(
        &mut self,
        e: &ExternalMethod,
        args: &[Value],
        parameters: &[TypeHandle],
        result: &TypeHandle,
    ) -> VmResult<Option<Value>> {
        let assembly = self.builtin_type("System.Reflection.Assembly");
        let location = self.builtin_type("System.Reflection.ResourceLocation");
        if !e.signature.has_this {
            return Err(unsupported(e));
        }
        if e.name == ".ctor"
            && parameters == [assembly.clone(), TypeHandle::builtin(14), location.clone()]
            && *result == TypeHandle::builtin(1)
        {
            let object = args[0].as_object()?;
            for (token, value) in [
                (REFERENCED, &args[1]),
                (FILE_NAME, &args[2]),
                (LOCATION, &args[3]),
            ] {
                self.resource_set(object, token, value.clone())?;
            }
            return Ok(None);
        }
        let (token, expected) = match e.name.as_str() {
            "get_ReferencedAssembly" => (REFERENCED, assembly),
            "get_FileName" => (FILE_NAME, TypeHandle::builtin(14)),
            "get_ResourceLocation" => (LOCATION, location),
            _ => return Err(unsupported(e)),
        };
        if !parameters.is_empty() || *result != expected {
            return Err(unsupported(e));
        }
        Ok(Some(self.resource_field(args[0].as_object()?, token)?))
    }
    fn resource_stream_object(&mut self, resource: ResolvedResource) -> Result<Value> {
        self.resource_image_bytes(resource)?;
        self.resource_instance(
            STREAM,
            &[
                (ASSEMBLY, Value::I64(resource.assembly as i64)),
                (RESOURCE, Value::I32(resource.token as i32)),
                (POSITION, Value::I64(0)),
                (OPEN, Value::I32(1)),
                (PAYLOAD, Value::Null),
            ],
        )
    }
    pub(super) fn resource_managed_stream(&mut self, payload: ObjectRef) -> Result<Value> {
        match self.heap.get(payload)? {
            ObjectData::Array {
                element_type,
                lengths,
                lower_bounds,
                ..
            } if *element_type == TypeHandle::builtin(5)
                && lengths.len() == 1
                && lower_bounds == &[0] => {}
            _ => return Err(invalid("resource stream payload must be a byte vector")),
        }
        self.resource_instance(
            STREAM,
            &[
                (POSITION, Value::I64(0)),
                (OPEN, Value::I32(1)),
                (PAYLOAD, Value::Object(payload)),
            ],
        )
    }
    fn resource_payload(&self, object: ObjectRef) -> Result<Option<ObjectRef>> {
        match self.resource_field(object, PAYLOAD)? {
            Value::Null => Ok(None),
            value => Ok(Some(value.as_object()?)),
        }
    }
    fn resource_stream_length(&self, object: ObjectRef) -> Result<usize> {
        if let Some(payload) = self.resource_payload(object)? {
            let ObjectData::Array { elements, .. } = self.heap.get(payload)? else {
                return Err(invalid("lost resource payload"));
            };
            Ok(elements.len())
        } else {
            Ok(self.resource_stream_bytes(object)?.len())
        }
    }
    pub(super) fn assembly_resource_stream_open(&self, object: ObjectRef) -> Result<bool> {
        Ok(self.resource_field(object, OPEN)?.as_i32()? != 0)
    }
    fn resource_stream_require_open(&self, object: ObjectRef) -> Result<()> {
        if self.assembly_resource_stream_open(object)? {
            Ok(())
        } else {
            Err(disposed())
        }
    }
    fn resource_stream_bytes(&self, object: ObjectRef) -> Result<&[u8]> {
        let assembly = usize::try_from(self.resource_field(object, ASSEMBLY)?.as_i64()?)
            .map_err(|_| invalid("resource assembly index"))?;
        let token = self.resource_field(object, RESOURCE)?.as_i32()? as u32;
        self.resource_image_bytes(ResolvedResource {
            assembly,
            token,
            forwarded: false,
        })
    }
    pub(super) fn assembly_resource_stream_read(
        &mut self,
        object: ObjectRef,
        count: usize,
    ) -> Result<Vec<u8>> {
        self.resource_stream_require_open(object)?;
        let position = self.resource_field(object, POSITION)?.as_i64()? as u64;
        let length = self.resource_stream_length(object)?;
        if position >= length as u64 || count == 0 {
            return Ok(Vec::new());
        }
        let position = position as usize;
        let count = count.min(length - position);
        let mut result = Vec::new();
        result.try_reserve_exact(count).map_err(|_| {
            managed(
                "System.OutOfMemoryException",
                "resource read buffer allocation failed",
            )
        })?;
        if let Some(payload) = self.resource_payload(object)? {
            let ObjectData::Array { elements, .. } = self.heap.get(payload)? else {
                return Err(invalid("lost resource payload"));
            };
            for value in elements.range_to_vec(position, count)? {
                result.push(value.as_i32()? as u8);
            }
        } else {
            result.extend_from_slice(
                &self.resource_stream_bytes(object)?[position..position + count],
            );
        }
        self.resource_set(object, POSITION, Value::I64((position + count) as i64))?;
        Ok(result)
    }
    pub(super) fn assembly_resource_stream_position(&self, object: ObjectRef) -> Result<usize> {
        self.resource_stream_require_open(object)?;
        usize::try_from(self.resource_field(object, POSITION)?.as_i64()?)
            .map_err(|_| range("resource stream position exceeds native size"))
    }
    pub(super) fn assembly_resource_stream_close(&mut self, object: ObjectRef) -> Result<()> {
        self.resource_set(object, OPEN, Value::I32(0))?;
        self.resource_set(object, PAYLOAD, Value::Null)
    }
    pub(super) fn assembly_resource_stream_flush(&self, object: ObjectRef) -> Result<()> {
        self.resource_stream_require_open(object)
    }
    pub(super) fn assembly_resource_work(&mut self) -> VmResult<()> {
        self.steps = self.steps.checked_add(1).ok_or_else(|| {
            Error::ResourceLimit("resource stream execution budget overflow".into())
        })?;
        if self
            .config
            .max_steps
            .is_some_and(|limit| self.steps > limit)
        {
            return Err(
                Error::ResourceLimit("resource stream exhausted execution budget".into()).into(),
            );
        }
        self.thread_safepoint()?;
        Ok(())
    }
    fn resource_buffer_range(
        &self,
        buffer: &Value,
        offset: &Value,
        count: &Value,
    ) -> Result<(ObjectRef, usize, usize)> {
        if matches!(buffer, Value::Null) {
            return Err(managed("System.ArgumentNullException", "buffer"));
        }
        let object = buffer.as_object()?;
        let ObjectData::Array {
            element_type,
            lengths,
            lower_bounds,
            elements,
        } = self.heap.get(object)?
        else {
            return Err(argument("expected byte array"));
        };
        if *element_type != TypeHandle::builtin(5) || lengths.len() != 1 || lower_bounds != &[0] {
            return Err(argument("expected byte vector"));
        }
        let offset = usize::try_from(offset.as_i32()?).map_err(|_| range("offset"))?;
        let count = usize::try_from(count.as_i32()?).map_err(|_| range("count"))?;
        if offset > elements.len() || count > elements.len() - offset {
            return Err(argument("offset and count exceed buffer length"));
        }
        Ok((object, offset, count))
    }
    fn assembly_resource_stream_call(
        &mut self,
        e: &ExternalMethod,
        args: &[Value],
        parameters: &[TypeHandle],
        result: &TypeHandle,
    ) -> VmResult<Option<Value>> {
        let int = TypeHandle::builtin(8);
        let long = TypeHandle::builtin(10);
        let void = TypeHandle::builtin(1);
        let bytes = self.compound_type(TypeHandle::builtin(5), CompoundTypeKind::Vector)?;
        let seek_origin = self.builtin_type("System.IO.SeekOrigin");
        let stream = self.builtin_type("System.IO.Stream");
        let bool_type = TypeHandle::builtin(2);
        let valid = match e.name.as_str() {
            "get_CanRead" | "get_CanSeek" | "get_CanWrite" | "get_CanTimeout" => {
                parameters.is_empty() && *result == bool_type
            }
            "get_Length" | "get_Position" | "get_Capacity" => {
                parameters.is_empty() && *result == long
            }
            "set_Position" | "SetLength" => parameters == [long.clone()] && *result == void,
            "Seek" => parameters == [long, seek_origin] && *result == TypeHandle::builtin(10),
            "Read" => parameters == [bytes.clone(), int.clone(), int.clone()] && *result == int,
            "Write" => parameters == [bytes, int.clone(), int.clone()] && *result == void,
            "ReadByte" => parameters.is_empty() && *result == int,
            "WriteByte" => parameters == [TypeHandle::builtin(5)] && *result == void,
            "Flush" | "Close" => parameters.is_empty() && *result == void,
            "Dispose" => (parameters.is_empty() || parameters == [bool_type]) && *result == void,
            "CopyTo" => {
                (parameters == [stream.clone()] || parameters == [stream, int.clone()])
                    && *result == void
            }
            "get_ReadTimeout" | "get_WriteTimeout" => parameters.is_empty() && *result == int,
            "set_ReadTimeout" | "set_WriteTimeout" => parameters == [int] && *result == void,
            _ => false,
        };
        let owner = self.base_type_name(&e.owner)?;
        if !valid
            || owner == "System.IDisposable" && (e.name != "Dispose" || !parameters.is_empty())
            || e.name == "get_Capacity"
                && owner != "System.IO.UnmanagedMemoryStream"
                && owner != STREAM
        {
            return Err(unsupported(e));
        }
        let object = self.deref(&args[0])?.as_object()?;
        match e.name.as_str() {
            "Close" | "Dispose" => {
                self.assembly_resource_stream_close(object)?;
                return Ok(None);
            }
            "get_CanRead" | "get_CanSeek" => {
                return Ok(Some(Value::I32(i32::from(
                    self.assembly_resource_stream_open(object)?,
                ))))
            }
            "get_CanWrite" | "get_CanTimeout" => return Ok(Some(Value::I32(0))),
            "get_ReadTimeout" | "set_ReadTimeout" | "get_WriteTimeout" | "set_WriteTimeout" => {
                return Err(managed(
                    "System.InvalidOperationException",
                    "resource streams do not support timeouts",
                )
                .into())
            }
            _ => {}
        }
        if matches!(e.name.as_str(), "set_Position" | "SetLength") && args[1].as_i64()? < 0 {
            return Err(range("value").into());
        }
        let buffer = if matches!(e.name.as_str(), "Read" | "Write") {
            Some(self.resource_buffer_range(&args[1], &args[2], &args[3])?)
        } else {
            None
        };
        if e.name == "CopyTo" {
            if matches!(args[1], Value::Null) {
                return Err(managed("System.ArgumentNullException", "destination").into());
            }
            if args.len() == 3 && args[2].as_i32()? <= 0 {
                return Err(range("bufferSize").into());
            }
        }
        self.resource_stream_require_open(object)?;
        match e.name.as_str() {
            "get_Length" | "get_Capacity" => Ok(Some(Value::I64(
                self.resource_stream_length(object)? as i64,
            ))),
            "get_Position" => Ok(Some(self.resource_field(object, POSITION)?)),
            "set_Position" => {
                self.resource_set(object, POSITION, args[1].clone())?;
                Ok(None)
            }
            "Seek" => {
                let base = match args[2].as_i32()? {
                    0 => 0,
                    1 => self.resource_field(object, POSITION)?.as_i64()?,
                    2 => self.resource_stream_length(object)? as i64,
                    _ => return Err(argument("invalid SeekOrigin").into()),
                };
                let position = base
                    .checked_add(args[1].as_i64()?)
                    .filter(|n| *n >= 0)
                    .ok_or_else(|| managed("System.IO.IOException", "seek outside stream range"))?;
                self.resource_set(object, POSITION, Value::I64(position))?;
                Ok(Some(Value::I64(position)))
            }
            "Read" => {
                let (target, start, count) = buffer.unwrap();
                let bytes = self.assembly_resource_stream_read(object, count)?;
                let ObjectData::Array { elements, .. } = self.heap.get_mut(target)? else {
                    return Err(invalid("lost resource read buffer").into());
                };
                for (k, byte) in bytes.iter().enumerate() {
                    elements.set(start + k, Value::I32(i32::from(*byte)))?;
                }
                Ok(Some(Value::I32(bytes.len() as i32)))
            }
            "ReadByte" => Ok(Some(Value::I32(
                self.assembly_resource_stream_read(object, 1)?
                    .first()
                    .map_or(-1, |b| i32::from(*b)),
            ))),
            "Write" | "WriteByte" | "SetLength" => Err(readonly().into()),
            "Flush" => Ok(None),
            "CopyTo" => self.io_copy_stream(object, e, args),
            _ => Err(unsupported(e)),
        }
    }
}
