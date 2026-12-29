use super::*;

const MARKERS: &[&str] = &[
    "System.SerializableAttribute",
    "System.NonSerializedAttribute",
    "System.FlagsAttribute",
    "System.ParamArrayAttribute",
    "System.ThreadStaticAttribute",
    "System.Runtime.CompilerServices.CompilerGeneratedAttribute",
    "System.Runtime.CompilerServices.IsReadOnlyAttribute",
    "System.Runtime.CompilerServices.IsByRefLikeAttribute",
    "System.Runtime.CompilerServices.ExtensionAttribute",
    "System.Runtime.CompilerServices.ReferenceAssemblyAttribute",
    "System.Runtime.InteropServices.InAttribute",
    "System.Runtime.InteropServices.OutAttribute",
    "System.Runtime.InteropServices.OptionalAttribute",
    "System.Runtime.InteropServices.ComImportAttribute",
    "System.Runtime.InteropServices.PreserveSigAttribute",
];
const STRINGS: &[(&str, &str)] = &[
    ("System.Reflection.DefaultMemberAttribute", "MemberName"),
    ("System.Reflection.AssemblyTitleAttribute", "Title"),
    (
        "System.Reflection.AssemblyDescriptionAttribute",
        "Description",
    ),
    ("System.Reflection.AssemblyCompanyAttribute", "Company"),
    ("System.Reflection.AssemblyProductAttribute", "Product"),
    ("System.Reflection.AssemblyCopyrightAttribute", "Copyright"),
    ("System.Reflection.AssemblyTrademarkAttribute", "Trademark"),
    (
        "System.Reflection.AssemblyConfigurationAttribute",
        "Configuration",
    ),
    (
        "System.Reflection.AssemblyInformationalVersionAttribute",
        "InformationalVersion",
    ),
    ("System.Reflection.AssemblyFileVersionAttribute", "Version"),
    ("System.Reflection.AssemblyVersionAttribute", "Version"),
    ("System.Reflection.AssemblyCultureAttribute", "Culture"),
    ("System.Runtime.InteropServices.GuidAttribute", "Value"),
];

pub(super) fn known_attribute(name: &str) -> bool {
    MARKERS.contains(&name)
        || STRINGS.iter().any(|(n, _)| *n == name)
        || matches!(
            name,
            USAGE
                | "System.ObsoleteAttribute"
                | "System.CLSCompliantAttribute"
                | "System.Runtime.CompilerServices.RuntimeCompatibilityAttribute"
                | "System.Runtime.Versioning.TargetFrameworkAttribute"
                | "System.Reflection.AssemblyMetadataAttribute"
                | "System.Runtime.InteropServices.FieldOffsetAttribute"
        )
}

// Name, exact managed type, writable, public field (otherwise property).
pub(super) fn properties(name: &str) -> Vec<(&'static str, &'static str, bool, bool)> {
    if let Some((_, member)) = STRINGS.iter().find(|(n, _)| *n == name) {
        return vec![(member, "System.String", false, false)];
    }
    match name {
        USAGE => vec![
            ("ValidOn", "System.AttributeTargets", false, false),
            ("AllowMultiple", "System.Boolean", true, false),
            ("Inherited", "System.Boolean", true, false),
        ],
        "System.ObsoleteAttribute" => vec![
            ("Message", "System.String", false, false),
            ("IsError", "System.Boolean", false, false),
            ("DiagnosticId", "System.String", true, false),
            ("UrlFormat", "System.String", true, false),
        ],
        "System.CLSCompliantAttribute" => vec![("IsCompliant", "System.Boolean", false, false)],
        "System.Runtime.CompilerServices.RuntimeCompatibilityAttribute" => {
            vec![("WrapNonExceptionThrows", "System.Boolean", true, false)]
        }
        "System.Runtime.Versioning.TargetFrameworkAttribute" => vec![
            ("FrameworkName", "System.String", false, false),
            ("FrameworkDisplayName", "System.String", true, false),
        ],
        "System.Reflection.AssemblyMetadataAttribute" => vec![
            ("Key", "System.String", false, false),
            ("Value", "System.String", false, false),
        ],
        "System.Runtime.InteropServices.FieldOffsetAttribute" => {
            vec![("Value", "System.Int32", false, false)]
        }
        _ => vec![],
    }
}

impl Runtime {
    /// Used only by virtual dispatch, after any managed override has won.
    /// Nonvirtual Object calls deliberately do not pass through this bridge.
    pub(crate) fn custom_attribute_virtual_target(
        &mut self,
        target: &CallTarget,
        actual: &TypeHandle,
    ) -> Result<Option<CallTarget>> {
        let CallTarget::External(external) = target else {
            return Ok(None);
        };
        if external.owner != TypeHandle::builtin(28)
            || !actual.is_builtin()
            || !external.signature.has_this
            || external.signature.explicit_this
            || external.signature.calling_convention != 0
            || external.signature.sentinel.is_some()
            || external.signature.generic_arity != 0
            || !external.method_args.is_empty()
        {
            return Ok(None);
        }
        let signature = match external.name.as_str() {
            "Equals" => {
                external.signature.params == [TypeSig::Object]
                    && external.signature.return_type == TypeSig::Bool
            }
            "GetHashCode" => {
                external.signature.params.is_empty()
                    && external.signature.return_type == TypeSig::I4
            }
            _ => false,
        };
        if !signature {
            return Ok(None);
        }
        let attribute = self.builtin_type(ATTRIBUTE);
        if !self.type_assignable(actual, &attribute)? {
            return Ok(None);
        }
        let mut forwarded = external.clone();
        std::sync::Arc::make_mut(&mut forwarded).owner = attribute;
        Ok(Some(CallTarget::External(forwarded)))
    }

    pub(super) fn ca_intrinsic_call(
        &mut self,
        e: &ExternalMethod,
        args: &[Value],
        owner: &str,
    ) -> VmResult<Option<Value>> {
        let void = TypeHandle::builtin(1);
        let boolean = TypeHandle::builtin(2);
        let int = TypeHandle::builtin(8);
        let string = TypeHandle::builtin(14);
        let object = TypeHandle::builtin(28);
        if owner == ATTRIBUTE {
            match e.name.as_str() {
                ".ctor" if self.ca_match(e, args, true, &[], &void, 0) => return Ok(None),
                "get_TypeId" if self.ca_match(e, args, true, &[], &object, 0) => {
                    let ty = self.value_type(&args[0])?;
                    return Ok(Some(Value::Object(
                        self.reflection_object(RuntimeToken::Type(ty.into()))?,
                    )));
                }
                "IsDefaultAttribute" if self.ca_match(e, args, true, &[], &boolean, 0) => {
                    return Ok(Some(Value::I32(0)))
                }
                "Equals" | "Match"
                    if self.ca_match(e, args, true, &[object.clone()], &boolean, 0) =>
                {
                    return Ok(Some(Value::I32(i32::from(
                        self.ca_attribute_equal(&args[0], &args[1], 0)?,
                    ))));
                }
                "GetHashCode" if self.ca_match(e, args, true, &[], &int, 0) => {
                    let ty = self.value_type(&args[0])?;
                    let data = self.heap.get(args[0].as_object()?)?.clone();
                    if let ObjectData::Instance { fields, .. } = data {
                        let mut ordered = fields.into_iter().collect::<Vec<_>>();
                        ordered.sort_by_key(|(key, _)| (key.assembly, key.token));
                        for (key, value) in ordered {
                            if matches!(value, Value::Null) {
                                continue;
                            }
                            if let Value::Object(o) = &value {
                                if matches!(self.heap.get(*o)?, ObjectData::Array { .. }) {
                                    continue;
                                }
                            }
                            let value_type = if key.assembly != usize::MAX {
                                let definition =
                                    self.assembly(key.assembly)?.field(key.token)?.clone();
                                self.resolve_sig(
                                    key.assembly,
                                    &definition.ty,
                                    &key.owner.generic_args,
                                    &[],
                                )?
                            } else {
                                self.value_type(&value)?
                            };
                            return Ok(Some(Value::I32(self.modern_hash(&value, &value_type)?)));
                        }
                    }
                    let type_object =
                        Value::Object(self.reflection_object(RuntimeToken::Type(ty.into()))?);
                    let ty = self.builtin_type("System.Type");
                    return Ok(Some(Value::I32(self.modern_hash(&type_object, &ty)?)));
                }
                _ => return Err(unsupported(e)),
            }
        }
        let properties = properties(owner);
        if e.name == ".ctor" {
            let mut values = Vec::new();
            for (_, name, _, _) in &properties {
                let ty = self.builtin_type(name);
                values.push(self.default_value(&ty)?);
            }
            let parameters = if MARKERS.contains(&owner)
                || owner == "System.Runtime.CompilerServices.RuntimeCompatibilityAttribute"
            {
                vec![]
            } else if STRINGS.iter().any(|(n, _)| *n == owner)
                || owner == "System.Runtime.Versioning.TargetFrameworkAttribute"
            {
                vec![string.clone()]
            } else if owner == USAGE {
                vec![self.builtin_type("System.AttributeTargets")]
            } else if owner == "System.CLSCompliantAttribute" {
                vec![boolean.clone()]
            } else if owner == "System.Runtime.InteropServices.FieldOffsetAttribute" {
                vec![int]
            } else if owner == "System.Reflection.AssemblyMetadataAttribute" {
                vec![string.clone(), string.clone()]
            } else if owner == "System.ObsoleteAttribute" {
                match e.signature.params.len() {
                    0 => vec![],
                    1 => vec![string.clone()],
                    2 => vec![string.clone(), boolean],
                    _ => return Err(unsupported(e)),
                }
            } else {
                return Err(unsupported(e));
            };
            if !self.ca_match(e, args, true, &parameters, &void, 0) {
                return Err(unsupported(e));
            }
            if owner == USAGE {
                values[1] = Value::I32(0);
                values[2] = Value::I32(1);
            }
            if owner == "System.Runtime.Versioning.TargetFrameworkAttribute"
                && matches!(args[1], Value::Null)
            {
                return Err(null("frameworkName").into());
            }
            for (index, value) in args[1..].iter().enumerate() {
                values[index] = value.clone();
            }
            for (index, value) in values.into_iter().enumerate() {
                self.ca_put(&args[0], INTRINSIC_FIRST + index as u32, value)?;
            }
            return Ok(None);
        }
        for (index, (name, type_name, writable, _)) in properties.iter().enumerate() {
            let ty = self.builtin_type(type_name);
            if e.name == format!("get_{name}") && self.ca_match(e, args, true, &[], &ty, 0) {
                return Ok(Some(self.ca_get(&args[0], INTRINSIC_FIRST + index as u32)?));
            }
            if *writable
                && e.name == format!("set_{name}")
                && self.ca_match(e, args, true, &[ty], &void, 0)
            {
                self.ca_put(&args[0], INTRINSIC_FIRST + index as u32, args[1].clone())?;
                return Ok(None);
            }
        }
        Err(unsupported(e))
    }

    fn ca_attribute_equal(&mut self, left: &Value, right: &Value, depth: usize) -> VmResult<bool> {
        if depth >= 128 {
            return Err(
                Error::ResourceLimit("attribute equality nesting exceeds 128".into()).into(),
            );
        }
        if matches!(left, Value::Null) || matches!(right, Value::Null) {
            return Ok(left == right);
        }
        let lt = self.value_type(left)?;
        let rt = self.value_type(right)?;
        if lt != rt {
            return Ok(false);
        }
        if let (Value::Object(a), Value::Object(b)) = (left, right) {
            let ad = self.heap.get(*a)?.clone();
            let bd = self.heap.get(*b)?.clone();
            match (ad, bd) {
                (ObjectData::Array { elements: a, .. }, ObjectData::Array { elements: b, .. }) => {
                    if a.len() != b.len() {
                        return Ok(false);
                    }
                    for (a, b) in a.iter().zip(b.iter()) {
                        if !self.ca_attribute_equal(&a, &b, depth + 1)? {
                            return Ok(false);
                        }
                    }
                    return Ok(true);
                }
                (
                    ObjectData::Instance { fields: a, .. },
                    ObjectData::Instance { fields: b, .. },
                ) if depth == 0 => {
                    if a.len() != b.len() {
                        return Ok(false);
                    }
                    for (key, value) in &a {
                        let Some(other) = b.get(key) else {
                            return Ok(false);
                        };
                        if !self.ca_attribute_equal(value, other, depth + 1)? {
                            return Ok(false);
                        }
                    }
                    return Ok(true);
                }
                _ => (),
            }
        }
        self.intrinsic_equal(left, right)
    }
}
