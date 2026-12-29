//! Metadata-backed type shape, hierarchy and interface/nested discovery.
//! Guest TypeDefs are read from their actual image. Intrinsic metadata comes
//! from independently observed fixed CoreCLR images, not name heuristics.
use super::*;

mod catalog;
mod catalog_dev25;
mod catalog_dev26r_crypto;
mod catalog_dev29_xml;
mod catalog_dev30_compression;
mod catalog_dev31_legacy;
mod catalog_dev32_xml_serializer;
mod catalog_dev32_comparers;
mod catalog_dev33_uri;
mod catalog_dev33_formats;
mod catalog_dev33_normalization;
#[cfg(test)]
mod tests;

// The descriptor grammar includes shapes currently absent from the selected
// intrinsic base/interface metadata; all are checked by the metadata reader.
#[allow(dead_code)]
#[derive(Clone, Copy)]
enum Descriptor {
    Named(&'static str),
    Parameter(usize),
    Generic(&'static str, &'static [Descriptor]),
    Vector(&'static Descriptor),
    Array(&'static Descriptor, usize),
    Byref(&'static Descriptor),
    Pointer(&'static Descriptor),
}

struct IntrinsicMetadata {
    name: &'static str,
    assembly: &'static str,
    attributes: u32,
    token: u32,
    primitive: bool,
    is_enum: bool,
    value_type: bool,
    generic_tokens: &'static [u32],
    base: Option<Descriptor>,
    declaring: Option<&'static str>,
    interfaces: &'static [Descriptor],
    nested: &'static [&'static str],
}

fn unsupported(e: &ExternalMethod) -> Trap {
    Error::Unsupported(format!("type reflection member/signature {}", e.name)).into()
}

impl Runtime {
    fn type_reflection_signature_kind(
        &mut self,
        e: &ExternalMethod,
        sig: &TypeSig,
        depth: usize,
    ) -> bool {
        if depth > 64 {
            return false;
        }
        match sig {
            TypeSig::Class(_) | TypeSig::ValueType(_) => {
                let Ok(ty) = self.resolve_sig(e.assembly, sig, &[], &[]) else {
                    return false;
                };
                self.type_value_classification(&ty).ok()
                    == Some(matches!(sig, TypeSig::ValueType(_)))
            }
            TypeSig::SzArray(element) => self.type_reflection_signature_kind(e, element, depth + 1),
            TypeSig::String | TypeSig::Bool | TypeSig::I4 => true,
            _ => false,
        }
    }

    fn type_metadata_work(&mut self, count: usize) -> Result<()> {
        self.steps = self
            .steps
            .checked_add(count as u64)
            .ok_or_else(|| Error::ResourceLimit("type metadata work overflow".into()))?;
        if self
            .config
            .max_steps
            .is_some_and(|limit| self.steps > limit)
        {
            return Err(Error::ResourceLimit(
                "maximum instruction count exceeded".into(),
            ));
        }
        Ok(())
    }

    // Mono can implement an intrinsic type whose definition isn't in the
    // CoreCLR catalogue (e.g. mscorlib's COM reflection interfaces). Use
    // its actual TypeDef for metadata, keeping the runtime handle for calls.
    fn uncatalogued_corlib_type(&self, ty: &TypeHandle) -> Option<TypeHandle> {
        if !ty.is_builtin() || self.corlib_il.is_none()
            || self.intrinsic_type_known(&self.base_type_name(ty).ok()?)
        {
            return None;
        }
        let (assembly, token) = self.corlib_reflection_type_origin(ty)?;
        let mut definition = TypeHandle::new(assembly, token);
        definition.generic_args = ty.generic_args.clone();
        Some(definition)
    }

    fn type_intrinsic_metadata(&self, ty: &TypeHandle) -> Result<&'static IntrinsicMetadata> {
        let name = self.base_type_name(ty)?;
        let assembly = self.intrinsic_type_assembly_name(&name).ok_or_else(|| {
            Error::Unsupported(format!("type metadata profile identity for {name}"))
        })?;
        catalog::get(&name, assembly)
            .or_else(|| catalog_dev25::get(&name, assembly).or_else(|| catalog_dev26r_crypto::get(&name, assembly)).or_else(|| catalog_dev29_xml::get(&name, assembly).or_else(|| catalog_dev30_compression::get(&name, assembly).or_else(|| catalog_dev31_legacy::get(&name, assembly).or_else(|| catalog_dev32_xml_serializer::get(&name, assembly).or_else(|| catalog_dev32_comparers::get(&name, assembly).or_else(|| catalog_dev33_uri::get(&name, assembly).or_else(|| catalog_dev33_formats::get(&name, assembly).or_else(|| catalog_dev33_normalization::get(&name, assembly))))))))))
            .ok_or_else(|| Error::Unsupported(format!("type metadata catalogue for {name}")))
    }

    // A runtime-owned type can still have a real TypeDef in the selected
    // Mono core library. Use the same extends chain for BaseType and generic
    // constraints. Without corlib, require an assembly-qualified catalog row.
    pub(crate) fn intrinsic_declared_base(&mut self, ty: &TypeHandle) -> Option<Result<Option<TypeHandle>>> {
        if let Some(base) = self.corlib_reflection_base(ty) {
            return Some(base);
        }
        let name = self.base_type_name(ty).ok()?;
        let row = catalog::get(&name, self.intrinsic_type_assembly_name(&name)?)?;
        match row.base {
            Some(Descriptor::Named(parent)) => Some(Ok(Some(self.builtin_type(parent)))),
            None => Some(Ok(None)),
            _ => None,
        }
    }

    pub(crate) fn reflection_supplemental_value_type(&self, ty: &TypeHandle) -> Option<bool> {
        if !ty.is_builtin() {
            return None;
        }
        let name = self.base_type_name(ty).ok()?;
        let assembly = self.intrinsic_type_assembly_name(&name)?;
        if bcl_metadata::shape_known(&name) {
            return catalog::get(&name,assembly).map(|row|row.value_type);
        }
        catalog_dev25::get(&name, assembly).or_else(|| catalog_dev26r_crypto::get(&name, assembly)).or_else(|| catalog_dev29_xml::get(&name, assembly).or_else(|| catalog_dev30_compression::get(&name, assembly).or_else(|| catalog_dev31_legacy::get(&name, assembly).or_else(|| catalog_dev32_xml_serializer::get(&name, assembly).or_else(|| catalog_dev32_comparers::get(&name, assembly).or_else(|| catalog_dev33_uri::get(&name, assembly).or_else(|| catalog_dev33_formats::get(&name, assembly).or_else(|| catalog_dev33_normalization::get(&name, assembly))))))))).map(|row| row.value_type)
    }

    pub(crate) fn reflection_supplemental_enum_storage(
        &mut self,
        ty: &TypeHandle,
    ) -> Option<TypeHandle> {
        if !ty.is_builtin() {
            return None;
        }
        let name = self.base_type_name(ty).ok()?;
        let assembly = self.intrinsic_type_assembly_name(&name)?;
        if name=="System.Globalization.TimeSpanStyles" && catalog::get(&name,assembly).is_some() {
            return Some(TypeHandle::builtin(8));
        }
        let storage = catalog_dev25::enum_storage(&name, assembly).or_else(|| catalog_dev26r_crypto::enum_storage(&name, assembly)).or_else(|| catalog_dev29_xml::enum_storage(&name, assembly).or_else(|| catalog_dev30_compression::enum_storage(&name, assembly).or_else(|| catalog_dev31_legacy::enum_storage(&name, assembly).or_else(|| catalog_dev32_xml_serializer::enum_storage(&name, assembly).or_else(|| catalog_dev32_comparers::enum_storage(&name, assembly).or_else(|| catalog_dev33_uri::enum_storage(&name, assembly).or_else(|| catalog_dev33_formats::enum_storage(&name, assembly).or_else(|| catalog_dev33_normalization::enum_storage(&name, assembly)))))))))?;
        Some(self.builtin_type(storage))
    }

    pub(crate) fn reflection_supplemental_enum_entries(
        &mut self,
        ty: &TypeHandle,
    ) -> Result<Option<(bool, u32, &'static [(&'static str, u64)])>> {
        if !ty.is_builtin() || !ty.generic_args.is_empty() {
            return Ok(None);
        }
        let name = self.base_type_name(ty)?;
        let Some(assembly) = self.intrinsic_type_assembly_name(&name) else {
            return Ok(None);
        };
        if catalog::get(&name,assembly).is_some() {
            if let Some(entries)=bcl_metadata::enum_entries(&name){return Ok(Some(entries));}
        }
        Ok(catalog_dev25::enum_entries(&name, assembly).or_else(|| catalog_dev26r_crypto::enum_entries(&name, assembly)).or_else(|| catalog_dev29_xml::enum_entries(&name, assembly).or_else(|| catalog_dev30_compression::enum_entries(&name, assembly).or_else(|| catalog_dev31_legacy::enum_entries(&name, assembly).or_else(|| catalog_dev32_xml_serializer::enum_entries(&name, assembly).or_else(|| catalog_dev32_comparers::enum_entries(&name, assembly).or_else(|| catalog_dev33_uri::enum_entries(&name, assembly).or_else(|| catalog_dev33_formats::enum_entries(&name, assembly).or_else(|| catalog_dev33_normalization::enum_entries(&name, assembly))))))))))
    }

    pub(crate) fn reflection_supplemental_parents(
        &mut self,
        ty: &TypeHandle,
    ) -> Result<Option<Vec<TypeHandle>>> {
        if !ty.is_builtin() {
            return Ok(None);
        }
        let name = self.base_type_name(ty)?;
        let Some(assembly) = self.intrinsic_type_assembly_name(&name) else {
            return Ok(None);
        };
        // Reuse the fixed CoreCLR rows already used by reflection. Executable
        // formatting interface identity must not depend on a hand-picked list
        // of the scalar operations currently implemented.
        let number_row = if matches!(name.as_str(),
            "System.SByte" | "System.Byte" | "System.Int16" | "System.UInt16" |
            "System.Int32" | "System.UInt32" | "System.Int64" | "System.UInt64" |
            "System.IntPtr" | "System.UIntPtr" | "System.Int128" | "System.UInt128" |
            "System.Half" | "System.Single" | "System.Double" | "System.Decimal" |
            "System.IFormattable" | "System.ISpanFormattable" | "System.IUtf8SpanFormattable") || bcl_metadata::shape_known(&name) {
            catalog::get(&name, assembly)
        } else { None };
        let Some(row) = number_row.or_else(|| catalog_dev25::get(&name, assembly).or_else(|| catalog_dev26r_crypto::get(&name, assembly)).or_else(|| catalog_dev29_xml::get(&name, assembly).or_else(|| catalog_dev30_compression::get(&name, assembly).or_else(|| catalog_dev31_legacy::get(&name, assembly).or_else(|| catalog_dev32_xml_serializer::get(&name, assembly).or_else(|| catalog_dev32_comparers::get(&name, assembly).or_else(|| catalog_dev33_uri::get(&name, assembly).or_else(|| catalog_dev33_formats::get(&name, assembly).or_else(|| catalog_dev33_normalization::get(&name, assembly)))))))))) else {
            return Ok(None);
        };
        let context = self.reflection_type_context(ty)?;
        let mut result = Vec::new();
        for descriptor in row.base.iter().chain(row.interfaces.iter()) {
            result.push(self.type_descriptor(*descriptor, &context, 0)?);
        }
        Ok(Some(result))
    }

    pub(crate) fn bcl_reflection_base(&mut self,ty:&TypeHandle)->Option<Result<Option<TypeHandle>>>{
        if !ty.is_builtin() || !bcl_metadata::shape_known(&self.base_type_name(ty).ok()?){return None;}
        Some(self.type_base(ty,0))
    }

    fn type_descriptor(
        &mut self,
        descriptor: Descriptor,
        args: &[TypeHandle],
        depth: usize,
    ) -> Result<TypeHandle> {
        if depth > 128 {
            return Err(Error::TypeLoad(
                "type metadata descriptor depth exceeds 128".into(),
            ));
        }
        self.type_metadata_work(1)?;
        Ok(match descriptor {
            Descriptor::Named(name) => self.builtin_type(name),
            Descriptor::Parameter(index) => args
                .get(index)
                .cloned()
                .ok_or_else(|| invalid("intrinsic metadata generic parameter outside owner"))?,
            Descriptor::Generic(name, parameters) => {
                let mut ty = self.builtin_type(name);
                ty.generic_args = (parameters
                    .iter()
                    .map(|p| self.type_descriptor(*p, args, depth + 1))
                    .collect::<Result<Vec<_>>>()?).into();
                ty
            }
            Descriptor::Vector(element)
            | Descriptor::Array(element, _)
            | Descriptor::Byref(element)
            | Descriptor::Pointer(element) => {
                let kind = match descriptor {
                    Descriptor::Vector(_) => CompoundTypeKind::Vector,
                    Descriptor::Array(_, rank) => CompoundTypeKind::Array(rank),
                    Descriptor::Byref(_) => CompoundTypeKind::ByRef,
                    _ => CompoundTypeKind::Pointer,
                };
                let element = self.type_descriptor(*element, args, depth + 1)?;
                self.compound_type(element, kind)?
            }
        })
    }

    fn type_attributes(&self, ty: &TypeHandle) -> Result<u32> {
        if self.is_generic_parameter(ty) {
            return Ok(1);
        }
        if let Some((_, kind)) = self.compound_elements.get(ty) {
            // Runtime-created array/descriptor attributes, not element flags.
            return Ok(match kind {
                CompoundTypeKind::Vector | CompoundTypeKind::Array(_) => 0x2101,
                CompoundTypeKind::ByRef | CompoundTypeKind::Pointer => 1,
            });
        }
        let origin = self.uncatalogued_corlib_type(ty);
        let ty = origin.as_ref().unwrap_or(ty);
        if ty.is_builtin() {
            Ok(self.type_intrinsic_metadata(ty)?.attributes)
        } else {
            Ok(self.assembly(ty.assembly)?.type_def(ty.token)?.flags)
        }
    }

    fn type_declaring(&mut self, ty: &TypeHandle) -> Result<Option<TypeHandle>> {
        if let Some(parameter) = self.generic_parameter_info(ty)? {
            return Ok(Some(parameter.declaring_type));
        }
        if self.compound_elements.contains_key(ty) {
            return Ok(None);
        }
        let origin = self.uncatalogued_corlib_type(ty);
        let ty = origin.as_ref().unwrap_or(ty);
        if ty.is_builtin() {
            return Ok(self
                .type_intrinsic_metadata(ty)?
                .declaring
                .map(|name| self.builtin_type(name)));
        }
        Ok(self
            .assembly(ty.assembly)?
            .nested_types
            .iter()
            .find(|(nested, _)| *nested == ty.token)
            .map(|(_, parent)| TypeHandle::new(ty.assembly, *parent)))
    }

    fn type_base(&mut self, ty: &TypeHandle, depth: usize) -> Result<Option<TypeHandle>> {
        if depth > 128 {
            return Err(Error::TypeLoad(
                "type metadata hierarchy depth exceeds 128".into(),
            ));
        }
        self.type_metadata_work(1)?;
        if let Some(parameter) = self.generic_parameter_info(ty)? {
            let mut base = self.builtin_type(if parameter.flags & 8 != 0 {
                "System.ValueType"
            } else {
                "System.Object"
            });
            for candidate in self.generic_parameter_constraints(ty)? {
                if self.is_generic_parameter(&candidate)
                    && !self.generic_parameter_is_reference(&candidate)?
                {
                    continue;
                }
                if self.type_attributes(&candidate)? & 0x20 == 0 {
                    base = candidate;
                    break;
                }
            }
            return Ok(Some(base));
        }
        if let Some((_, kind)) = self.compound_elements.get(ty) {
            return Ok(match kind {
                CompoundTypeKind::Vector | CompoundTypeKind::Array(_) => {
                    Some(self.builtin_type("System.Array"))
                }
                _ => None,
            });
        }
        let args = self.reflection_type_context(ty)?;
        let origin = self.uncatalogued_corlib_type(ty);
        let ty = origin.as_ref().unwrap_or(ty);
        if ty.is_builtin() {
            self.type_intrinsic_metadata(ty)?
                .base
                .map(|descriptor| self.type_descriptor(descriptor, &args, depth + 1))
                .transpose()
        } else {
            let token = self.assembly(ty.assembly)?.type_def(ty.token)?.extends;
            token
                .map(|token| self.resolve_type(ty.assembly, token, &args, &[]))
                .transpose()
        }
    }

    fn type_value_classification(&mut self, ty: &TypeHandle) -> Result<bool> {
        if self.is_generic_parameter(ty) {
            return self.is_value_type(ty);
        }
        if self.compound_elements.contains_key(ty) {
            return Ok(false);
        }
        if ty.is_builtin() && self.uncatalogued_corlib_type(ty).is_none() {
            return Ok(self.type_intrinsic_metadata(ty)?.value_type);
        }
        Ok(match self.type_base(ty, 0)? {
            Some(base) if base.is_builtin() => matches!(
                self.base_type_name(&base)?.as_str(),
                "System.ValueType" | "System.Enum"
            ),
            _ => false,
        })
    }

    fn type_name_parts(
        &mut self,
        ty: &TypeHandle,
        depth: usize,
    ) -> Result<(String, Option<String>)> {
        if depth > 128 {
            return Err(Error::TypeLoad(
                "type metadata name depth exceeds 128".into(),
            ));
        }
        if let Some(parameter) = self.generic_parameter_info(ty)? {
            let (_, namespace) = self.type_name_parts(&parameter.declaring_type, depth + 1)?;
            return Ok((parameter.name, namespace));
        }
        if let Some((element, kind)) = self.compound_elements.get(ty).cloned() {
            let (mut name, namespace) = self.type_name_parts(&element, depth + 1)?;
            name.push_str(&match kind {
                CompoundTypeKind::Vector => "[]".into(),
                CompoundTypeKind::Array(1) => "[*]".into(),
                CompoundTypeKind::Array(rank) => format!("[{}]", ",".repeat(rank - 1)),
                CompoundTypeKind::ByRef => "&".into(),
                CompoundTypeKind::Pointer => "*".into(),
            });
            return Ok((name, namespace));
        }
        if !ty.is_builtin() {
            let definition = self.assembly(ty.assembly)?.type_def(ty.token)?.clone();
            let namespace = if let Some(parent) = self.type_declaring(ty)? {
                self.type_name_parts(&parent, depth + 1)?.1
            } else {
                (!definition.namespace.is_empty()).then_some(definition.namespace)
            };
            return Ok((definition.name, namespace));
        }
        // The registered identity also names runtime-owned adapters which are
        // deliberately not represented as CoreCLR TypeDefs in the catalogue.
        let full = self.base_type_name(ty)?;
        let name = full.rsplit(['.', '+']).next().unwrap_or(&full).to_string();
        let root = full.split('+').next().unwrap_or(&full);
        let namespace = root
            .rsplit_once('.')
            .map(|(namespace, _)| namespace.to_string());
        Ok((name, namespace))
    }

    fn type_visible(&mut self, ty: &TypeHandle, depth: usize) -> Result<bool> {
        if depth > 128 {
            return Err(Error::TypeLoad(
                "type metadata visibility depth exceeds 128".into(),
            ));
        }
        self.type_metadata_work(1)?;
        if self.is_generic_parameter(ty) {
            return Ok(true);
        }
        if let Some((element, _)) = self.compound_elements.get(ty).cloned() {
            return self.type_visible(&element, depth + 1);
        }
        let flags = self.type_attributes(ty)?;
        if let Some(parent) = self.type_declaring(ty)? {
            if flags & 7 != 2 || !self.type_visible(&parent, depth + 1)? {
                return Ok(false);
            }
        } else if flags & 7 != 1 {
            return Ok(false);
        }
        for argument in &ty.generic_args {
            if !self.type_visible(argument, depth + 1)? {
                return Ok(false);
            }
        }
        Ok(true)
    }

    fn type_interfaces_inner(
        &mut self,
        ty: &TypeHandle,
        active: &mut HashSet<TypeHandle>,
        depth: usize,
    ) -> Result<Vec<TypeHandle>> {
        if depth > 128 || !active.insert(ty.clone()) {
            return Err(Error::TypeLoad(
                "cyclic or excessively deep interface metadata".into(),
            ));
        }
        self.type_metadata_work(1)?;
        let result = (|| {
            let mut result = Vec::new();
            let mut seen = HashSet::default();
            if self.is_generic_parameter(ty) {
                for constraint in self.generic_parameter_constraints(ty)? {
                    if self.type_attributes(&constraint)? & 0x20 != 0
                        && seen.insert(constraint.clone())
                    {
                        result.push(constraint.clone());
                    }
                    for inherited in self.type_interfaces_inner(&constraint, active, depth + 1)? {
                        if seen.insert(inherited.clone()) {
                            result.push(inherited);
                        }
                    }
                }
                return Ok(result);
            }
            if let Some((element, kind)) = self.compound_elements.get(ty).cloned() {
                if matches!(kind, CompoundTypeKind::ByRef | CompoundTypeKind::Pointer) {
                    return Ok(result);
                }
                let array = self.builtin_type("System.Array");
                result = self.type_interfaces_inner(&array, active, depth + 1)?;
                seen.extend(result.iter().cloned());
                if kind == CompoundTypeKind::Vector
                    && !matches!(
                        self.compound_elements.get(&element),
                        Some((_, CompoundTypeKind::Pointer))
                    )
                {
                    for name in [
                        "System.Collections.Generic.IList`1",
                        "System.Collections.Generic.IReadOnlyList`1",
                        "System.Collections.Generic.IReadOnlyCollection`1",
                    ] {
                        let mut special = self.builtin_type(name);
                        special.generic_args.push(element.clone());
                        if seen.insert(special.clone()) {
                            result.push(special.clone());
                        }
                        if name == "System.Collections.Generic.IList`1" {
                            for inherited in
                                self.type_interfaces_inner(&special, active, depth + 1)?
                            {
                                if seen.insert(inherited.clone()) {
                                    result.push(inherited);
                                }
                            }
                        }
                    }
                }
                return Ok(result);
            }
            let args = self.reflection_type_context(ty)?;
            let origin = self.uncatalogued_corlib_type(ty);
            let ty = origin.as_ref().unwrap_or(ty);
            if ty.is_builtin() {
                let descriptors = self.type_intrinsic_metadata(ty)?.interfaces;
                for descriptor in descriptors {
                    result.push(self.type_descriptor(*descriptor, &args, depth + 1)?);
                }
                return Ok(result);
            }
            if let Some(base) = self.type_base(ty, depth + 1)? {
                result = self.type_interfaces_inner(&base, active, depth + 1)?;
                seen.extend(result.iter().cloned());
            }
            let tokens = self
                .assembly(ty.assembly)?
                .type_def(ty.token)?
                .interfaces
                .clone();
            for token in tokens {
                let interface = self.resolve_type(ty.assembly, token, &args, &[])?;
                if seen.insert(interface.clone()) {
                    result.push(interface.clone());
                }
                for inherited in self.type_interfaces_inner(&interface, active, depth + 1)? {
                    if seen.insert(inherited.clone()) {
                        result.push(inherited);
                    }
                }
            }
            Ok(result)
        })();
        active.remove(ty);
        result
    }

    fn type_nested(&mut self, ty: &TypeHandle, depth: usize) -> Result<Vec<TypeHandle>> {
        if depth > 128 {
            return Err(Error::TypeLoad(
                "nested type metadata depth exceeds 128".into(),
            ));
        }
        self.type_metadata_work(1)?;
        if self.is_generic_parameter(ty) {
            return match self.type_base(ty, depth + 1)? {
                Some(base) => self.type_nested(&base, depth + 1),
                None => Ok(Vec::new()),
            };
        }
        if self.compound_elements.contains_key(ty) {
            return Ok(Vec::new());
        }
        let origin = self.uncatalogued_corlib_type(ty);
        let ty = origin.as_ref().unwrap_or(ty);
        if ty.is_builtin() {
            let names = self.type_intrinsic_metadata(ty)?.nested;
            return Ok(names.iter().map(|name| self.builtin_type(name)).collect());
        }
        // Nested descriptors are definitions, even when the enclosing receiver
        // is constructed. Outer arguments are not implicitly substituted here.
        Ok(self
            .assembly(ty.assembly)?
            .nested_types
            .iter()
            .filter(|(_, owner)| *owner == ty.token)
            .map(|(nested, _)| TypeHandle::new(ty.assembly, *nested))
            .collect())
    }

    /// `GetNestedTypes(flags)` as Type objects (public or non-public filter).
    pub(crate) fn reflection_nested_types(&mut self, ty: &TypeHandle, flags: u32) -> VmResult<Vec<Value>> {
        let mut values = Vec::new();
        for nested in self.type_nested(ty, 0)? {
            let public = matches!(self.type_attributes(&nested)? & 7, 1 | 2);
            if flags & if public { 16 } else { 32 } != 0 {
                values.push(Value::Object(self.reflection_object(RuntimeToken::Type(nested.into()))?));
            }
        }
        Ok(values)
    }
    fn type_array_result(&mut self, types: Vec<TypeHandle>) -> VmResult<Option<Value>> {
        self.type_metadata_work(types.len())?;
        let element = self.builtin_type("System.Type");
        if types.is_empty() {
            return self.arr_empty(&element).map(Some).map_err(Into::into);
        }
        let mark = self.transient_roots.len();
        let result = (|| {
            let mut values = Vec::new();
            values
                .try_reserve_exact(types.len())
                .map_err(|e| Error::ResourceLimit(e.to_string()))?;
            for ty in types {
                let value = Value::Object(self.reflection_object(RuntimeToken::Type(ty.into()))?);
                self.transient_roots.push(value.clone());
                values.push(value);
            }
            Ok(Some(Value::Object(self.make_array(element, values)?)))
        })();
        self.transient_roots.truncate(mark);
        result
    }

    fn type_lookup(
        &mut self,
        types: Vec<TypeHandle>,
        value: &Value,
        flags: u32,
    ) -> VmResult<Option<Value>> {
        if matches!(value, Value::Null) {
            return Err(self.reflection_instantiation_error(
                "System.ArgumentNullException",
                "Type name is null.",
                Some("fullname"),
            ));
        }
        let units = self.string_value(value)?;
        let Ok(fullname) = String::from_utf16(&units) else {
            return Ok(Some(Value::Null));
        };
        let (namespace, name) = match fullname.rsplit_once('.') {
            Some((namespace, name)) => (Some(namespace), name),
            None => (None, fullname.as_str()),
        };
        let mut found = None;
        for ty in types {
            self.type_metadata_work(1)?;
            let attributes = self.type_attributes(&ty)?;
            let public = matches!(attributes & 7, 1 | 2);
            if flags & if public { 16 } else { 32 } == 0 {
                continue;
            }
            let (candidate, candidate_namespace) = self.type_name_parts(&ty, 0)?;
            // The namespace portion stays case-sensitive even for IgnoreCase.
            if namespace.is_some() && namespace != candidate_namespace.as_deref() {
                continue;
            }
            let equal = if flags & 1 == 0 {
                candidate == name
            } else if candidate.is_ascii() && name.is_ascii() {
                candidate.eq_ignore_ascii_case(name)
            } else {
                self.globalization_ordinal_ignore_case_units(
                    &candidate.encode_utf16().collect::<Vec<_>>(),
                    &name.encode_utf16().collect::<Vec<_>>(),
                )?
            };
            if equal {
                if found.is_some() {
                    return Err(managed(
                        "System.Reflection.AmbiguousMatchException",
                        "Ambiguous matching type name.",
                    )
                    .into());
                }
                found = Some(ty);
            }
        }
        Ok(Some(match found {
            Some(ty) => Value::Object(self.reflection_object(RuntimeToken::Type(ty.into()))?),
            None => Value::Null,
        }))
    }

    pub(crate) fn reflection_type_details_call(
        &mut self,
        e: &ExternalMethod,
        args: &[Value],
        key: &MethodKey,
    ) -> Option<VmResult<Option<Value>>> {
        let name = e.name.as_str();
        let recognized = matches!(
            name,
            "get_Attributes"
                | "get_MetadataToken"
                | "get_MemberType"
                | "get_DeclaringType"
                | "get_ReflectedType"
                | "get_Name"
                | "get_Namespace"
                | "get_BaseType"
                | "get_IsClass"
                | "get_IsInterface"
                | "get_IsAbstract"
                | "get_IsSealed"
                | "get_IsPrimitive"
                | "get_IsValueType"
                | "get_IsEnum"
                | "get_IsVisible"
                | "get_IsPublic"
                | "get_IsNotPublic"
                | "get_IsNested"
                | "get_IsNestedPublic"
                | "get_IsNestedPrivate"
                | "get_IsNestedFamily"
                | "get_IsNestedAssembly"
                | "get_IsNestedFamANDAssem"
                | "get_IsNestedFamORAssem"
                | "get_IsAutoLayout"
                | "get_IsExplicitLayout"
                | "get_IsLayoutSequential"
                | "get_IsAnsiClass"
                | "get_IsUnicodeClass"
                | "get_IsAutoClass"
                | "get_IsImport"
                | "get_IsSpecialName"
                | "get_HasElementType"
                | "get_IsSZArray"
                | "get_IsVariableBoundArray"
                | "get_IsTypeDefinition"
                | "get_UnderlyingSystemType"
                | "GetArrayRank"
                | "GetInterfaces"
                | "GetInterface"
                | "GetNestedTypes"
                | "GetNestedType"
                | "IsSubclassOf"
                | "IsAssignableTo"
        );
        if !recognized
            || !matches!(
                args.first()
                    .and_then(Value::object_ref)
                    .and_then(|o| self.heap.get(o).ok()),
                Some(ObjectData::Reflection {
                    target: RuntimeToken::Type(_),
                    ..
                })
            )
        {
            return None;
        }
        Some((|| {
            let member_info = matches!(
                name,
                "get_Name"
                    | "get_DeclaringType"
                    | "get_ReflectedType"
                    | "get_MemberType"
                    | "get_MetadataToken"
            );
            if !e.owner.is_builtin()
                || !e.owner.generic_args.is_empty()
                || !(matches!(
                    key.type_name.as_str(),
                    "System.Type" | "System.RuntimeType" | "System.Reflection.TypeInfo"
                ) || member_info && key.type_name == "System.Reflection.MemberInfo")
                || !e.signature.has_this
                || e.signature.explicit_this
                || e.signature.calling_convention != 0
                || e.signature.sentinel.is_some()
                || e.signature.generic_arity != 0
                || !e.method_args.is_empty()
                || args.len() != e.signature.params.len() + 1
                || !e
                    .signature
                    .params
                    .iter()
                    .chain(std::iter::once(&e.signature.return_type))
                    .all(|s| self.type_reflection_signature_kind(e, s, 0))
            {
                return Err(unsupported(e));
            }
            let mut actual = Vec::new();
            for sig in e
                .signature
                .params
                .iter()
                .chain(std::iter::once(&e.signature.return_type))
            {
                let ty = self.resolve_sig(e.assembly, sig, &[], &[])?;
                if !ty.is_builtin() {
                    return Err(unsupported(e));
                }
                actual.push(self.type_name(&ty)?);
            }
            let returned = actual.pop().unwrap();
            let p = actual.iter().map(String::as_str).collect::<Vec<_>>();
            let valid = match name {
                "GetInterfaces" | "GetNestedTypes" => {
                    returned == "System.Type[]"
                        && (p.is_empty()
                            || name == "GetNestedTypes" && p == ["System.Reflection.BindingFlags"])
                }
                "GetInterface" => {
                    returned == "System.Type"
                        && (p == ["System.String"] || p == ["System.String", "System.Boolean"])
                }
                "GetNestedType" => {
                    returned == "System.Type"
                        && (p == ["System.String"]
                            || p == ["System.String", "System.Reflection.BindingFlags"])
                }
                "IsSubclassOf" | "IsAssignableTo" => {
                    returned == "System.Boolean" && p == ["System.Type"]
                }
                _ => {
                    p.is_empty()
                        && returned
                            == match name {
                                "get_Attributes" => "System.Reflection.TypeAttributes",
                                "get_MemberType" => "System.Reflection.MemberTypes",
                                "get_MetadataToken" | "GetArrayRank" => "System.Int32",
                                "get_DeclaringType"
                                | "get_ReflectedType"
                                | "get_BaseType"
                                | "get_UnderlyingSystemType" => "System.Type",
                                "get_Name" | "get_Namespace" => "System.String",
                                _ => "System.Boolean",
                            }
                }
            };
            if !valid {
                return Err(unsupported(e));
            }
            let ty = self.reflected_type(&args[0])?;
            self.type_metadata_work(1)?;
            let boolean = |value| Ok(Some(Value::I32(i32::from(value))));
            match name {
                "get_Name" | "get_Namespace" => {
                    let (type_name, namespace) = self.type_name_parts(&ty, 0)?;
                    let text = if name == "get_Name" {
                        Some(type_name)
                    } else {
                        namespace
                    };
                    Ok(Some(match text {
                        Some(text) => Value::Object(self.string(&text)?),
                        None => Value::Null,
                    }))
                }
                "get_DeclaringType" | "get_ReflectedType" | "get_BaseType" => {
                    let other = if name == "get_BaseType" {
                        self.type_base(&ty, 0)?
                    } else {
                        self.type_declaring(&ty)?
                    };
                    Ok(Some(match other {
                        Some(other) => {
                            Value::Object(self.reflection_object(RuntimeToken::Type(other.into()))?)
                        }
                        None => Value::Null,
                    }))
                }
                "get_UnderlyingSystemType" => Ok(Some(args[0].clone())),
                "get_MetadataToken" => {
                    let token = if self.compound_elements.contains_key(&ty) {
                        0x0200_0000
                    } else if let Some(parameter) = self.generic_parameter_info(&ty)? {
                        if !ty.is_builtin() {
                            ty.token
                        } else if parameter.declaring_method.is_none() {
                            *self
                                .type_intrinsic_metadata(&parameter.declaring_type)?
                                .generic_tokens
                                .get(parameter.position)
                                .ok_or_else(|| {
                                    invalid("missing intrinsic generic parameter token")
                                })?
                        } else {
                            return Err(unsupported(e));
                        }
                    } else if let Some(definition) = self.uncatalogued_corlib_type(&ty) {
                        definition.token
                    } else if ty.is_builtin() {
                        self.type_intrinsic_metadata(&ty)?.token
                    } else {
                        ty.token
                    };
                    Ok(Some(Value::I32(token as i32)))
                }
                "get_IsPrimitive" => boolean(
                    !self.is_generic_parameter(&ty)
                        && !self.compound_elements.contains_key(&ty)
                        && ty.is_builtin()
                        && self.uncatalogued_corlib_type(&ty).is_none()
                        && self.type_intrinsic_metadata(&ty)?.primitive,
                ),
                "get_IsEnum" => {
                    let value = if self.is_generic_parameter(&ty)
                        || self.compound_elements.contains_key(&ty)
                    {
                        false
                    } else if ty.is_builtin() && self.uncatalogued_corlib_type(&ty).is_none() {
                        self.type_intrinsic_metadata(&ty)?.is_enum
                    } else {
                        match self.type_base(&ty, 0)? {
                            Some(base) => {
                                base.is_builtin() && self.base_type_name(&base)? == "System.Enum"
                            }
                            None => false,
                        }
                    };
                    boolean(value)
                }
                "get_IsValueType" => boolean(self.type_value_classification(&ty)?),
                "get_IsVisible" => boolean(self.type_visible(&ty, 0)?),
                "get_IsNested" => boolean(self.type_declaring(&ty)?.is_some()),
                "get_HasElementType" => boolean(self.compound_elements.contains_key(&ty)),
                "get_IsSZArray" => boolean(self.is_vector_type(&ty)),
                "get_IsVariableBoundArray" => boolean(matches!(
                    self.compound_elements.get(&ty),
                    Some((_, CompoundTypeKind::Array(_)))
                )),
                "get_IsTypeDefinition" => boolean(
                    !self.is_generic_parameter(&ty)
                        && !self.compound_elements.contains_key(&ty)
                        && ty.generic_args.is_empty(),
                ),
                "GetArrayRank" => match self.array_types.get(&ty) {
                    Some((_, rank)) => Ok(Some(Value::I32(*rank as i32))),
                    None => {
                        Err(managed("System.ArgumentException", "Type must be an array.").into())
                    }
                },
                "GetInterfaces" | "GetInterface" => {
                    // Validate null before traversing metadata, including types with no interfaces.
                    if name == "GetInterface" && matches!(args[1], Value::Null) {
                        return Err(self.reflection_instantiation_error(
                            "System.ArgumentNullException",
                            "Type name is null.",
                            Some("fullname"),
                        ));
                    }
                    let interfaces = self.type_interfaces_inner(&ty, &mut HashSet::default(), 0)?;
                    if name == "GetInterfaces" {
                        self.type_array_result(interfaces)
                    } else {
                        self.type_lookup(
                            interfaces,
                            &args[1],
                            48 | u32::from(args.len() == 3 && args[2].as_i32()? != 0),
                        )
                    }
                }
                "GetNestedTypes" | "GetNestedType" => {
                    if name == "GetNestedType" && matches!(args[1], Value::Null) {
                        return Err(self.reflection_instantiation_error(
                            "System.ArgumentNullException",
                            "Type name is null.",
                            Some("fullname"),
                        ));
                    }
                    let flags = if name == "GetNestedTypes" {
                        if args.len() == 1 {
                            28
                        } else {
                            args[1].as_i32()? as u32
                        }
                    } else if args.len() == 2 {
                        28
                    } else {
                        args[2].as_i32()? as u32
                    };
                    let nested = self.type_nested(&ty, 0)?;
                    if name == "GetNestedType" {
                        self.type_lookup(nested, &args[1], flags)
                    } else {
                        let mut selected = Vec::new();
                        for nested in nested {
                            let public = matches!(self.type_attributes(&nested)? & 7, 1 | 2);
                            if flags & if public { 16 } else { 32 } != 0 {
                                selected.push(nested);
                            }
                        }
                        self.type_array_result(selected)
                    }
                }
                "IsAssignableTo" => {
                    if matches!(args[1], Value::Null) {
                        boolean(false)
                    } else {
                        let target = self.reflected_type(&args[1])?;
                        boolean(self.type_assignable(&ty, &target)?)
                    }
                }
                "IsSubclassOf" => {
                    if matches!(args[1], Value::Null) {
                        return Err(self.reflection_instantiation_error(
                            "System.ArgumentNullException",
                            "Type is null.",
                            Some("type"),
                        ));
                    }
                    let target = self.reflected_type(&args[1])?;
                    // Runtime-implemented types never derive from loaded IL types.
                    let corlib = self.corlib_il;
                    let core = move |t: &TypeHandle| t.is_builtin() || corlib == Some(t.assembly);
                    if core(&ty) && !core(&target) {
                        return boolean(false);
                    }
                    // Unavailable core metadata only arises from a runtime
                    // ancestor, which cannot lead to an IL target.
                    let step = |vm: &mut Self, t: &TypeHandle, depth: usize| -> Result<Option<Option<TypeHandle>>> {
                        match vm.type_base(t, depth) {
                            Ok(b) => Ok(Some(b)),
                            Err(Error::Unsupported(_)) if !core(&target) => Ok(None),
                            Err(err) => Err(err),
                        }
                    };
                    let mut visited = HashSet::default();
                    let Some(mut current) = step(self, &ty, 0)? else { return boolean(false) };
                    while let Some(base) = current {
                        if base == target {
                            return boolean(true);
                        }
                        // Above a runtime-implemented base only core types remain.
                        if core(&base) && !core(&target) {
                            return boolean(false);
                        }
                        if visited.len() >= 128 || !visited.insert(base.clone()) {
                            return Err(
                                Error::TypeLoad("cyclic reflection base hierarchy".into()).into()
                            );
                        }
                        let Some(next) = step(self, &base, visited.len())? else { return boolean(false) };
                        current = next;
                    }
                    boolean(target == TypeHandle::builtin(28) && target != ty)
                }
                _ => {
                    let flags = self.type_attributes(&ty)?;
                    match name {
                        "get_Attributes" => Ok(Some(Value::I32(flags as i32))),
                        "get_MemberType" => {
                            Ok(Some(Value::I32(if flags & 7 <= 1 { 32 } else { 128 })))
                        }
                        "get_IsClass" => {
                            boolean(flags & 0x20 == 0 && !self.type_value_classification(&ty)?)
                        }
                        "get_IsInterface" => boolean(flags & 0x20 != 0),
                        "get_IsAbstract" => boolean(flags & 0x80 != 0),
                        "get_IsSealed" => boolean(flags & 0x100 != 0),
                        "get_IsSpecialName" => boolean(flags & 0x400 != 0),
                        "get_IsImport" => boolean(flags & 0x1000 != 0),
                        "get_IsPublic" => boolean(flags & 7 == 1),
                        "get_IsNotPublic" => boolean(flags & 7 == 0),
                        "get_IsNestedPublic" => boolean(flags & 7 == 2),
                        "get_IsNestedPrivate" => boolean(flags & 7 == 3),
                        "get_IsNestedFamily" => boolean(flags & 7 == 4),
                        "get_IsNestedAssembly" => boolean(flags & 7 == 5),
                        "get_IsNestedFamANDAssem" => boolean(flags & 7 == 6),
                        "get_IsNestedFamORAssem" => boolean(flags & 7 == 7),
                        "get_IsAutoLayout" => boolean(flags & 0x18 == 0),
                        "get_IsLayoutSequential" => boolean(flags & 0x18 == 8),
                        "get_IsExplicitLayout" => boolean(flags & 0x18 == 16),
                        "get_IsAnsiClass" => boolean(flags & 0x30000 == 0),
                        "get_IsUnicodeClass" => boolean(flags & 0x30000 == 0x10000),
                        "get_IsAutoClass" => boolean(flags & 0x30000 == 0x20000),
                        _ => Err(unsupported(e)),
                    }
                }
            }
        })())
    }
}
