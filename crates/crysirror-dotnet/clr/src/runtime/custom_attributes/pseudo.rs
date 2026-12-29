use super::*;

impl Runtime {
    pub(super) fn ca_builtin_constructor_object(
        &mut self,
        owner: &TypeHandle,
        parameters: &[TypeHandle],
    ) -> Result<Value> {
        let mut values = Vec::new();
        for ty in parameters {
            values.push(Value::Object(
                self.reflection_object(RuntimeToken::Type(ty.clone().into()))?,
            ));
        }
        let type_type = self.builtin_type("System.Type");
        let types = Value::Object(self.make_array(type_type, values)?);
        let name = Value::Object(self.string(".ctor")?);
        self.ca_instance(
            "System.Reflection.ConstructorInfo",
            &[
                (META_ASSEMBLY, Value::I64(-1)),
                (META_TOKEN, Value::I32(0)),
                (
                    DECLARING_TYPE,
                    Value::Token(RuntimeToken::Type(owner.clone().into())),
                ),
                (ARG_VALUE, name),
                (SYNTHETIC_PARAMETERS, types),
            ],
        )
    }

    fn ca_pseudo_value(
        &mut self,
        name: &str,
        arguments: Vec<AttributeValue>,
        data: bool,
    ) -> VmResult<Value> {
        let owner = self.builtin_type(name);
        let mut parameters = Vec::new();
        for value in &arguments {
            parameters.push(self.ca_value_type(usize::MAX, &value.ty)?);
        }
        let mark = self.transient_roots.len();
        let result = (|| {
            if data {
                let constructor = self.ca_builtin_constructor_object(&owner, &parameters)?;
                self.transient_roots.push(constructor.clone());
                let mut values = Vec::new();
                for argument in &arguments {
                    let value = self.ca_typed_argument(usize::MAX, argument)?;
                    self.transient_roots.push(value.clone());
                    values.push(value);
                }
                let typed = self.builtin_type(TYPED);
                let fixed = self.ca_readonly(typed, values)?;
                self.transient_roots.push(fixed.clone());
                let named = self.builtin_type(NAMED);
                let named = self.ca_readonly(named, vec![])?;
                self.transient_roots.push(named.clone());
                return Ok(self.ca_instance(
                    CAD,
                    &[
                        (CAD_CTOR, constructor),
                        (CAD_TYPE, Value::Token(RuntimeToken::Type(owner.into()))),
                        (CAD_FIXED, fixed),
                        (CAD_NAMED, named),
                    ],
                )?);
            }
            let object = Value::Object(self.new_object(&owner)?);
            self.transient_roots.push(object.clone());
            let mut values = vec![object.clone()];
            for argument in &arguments {
                let value = self.ca_argument_value(usize::MAX, argument)?;
                self.transient_roots.push(value.clone());
                values.push(value);
            }
            let mut method_args = parameters.clone();
            method_args.push(TypeHandle::builtin(1));
            let external = ExternalMethod {
                owner,
                name: ".ctor".into(),
                assembly: usize::MAX,
                method_token: None,
                method_args,
                signature: MethodSig {
                    has_this: true,
                    explicit_this: false,
                    generic_arity: 0,
                    calling_convention: 0,
                    sentinel: None,
                    params: (0..parameters.len())
                        .map(|i| TypeSig::MVar(i as u32))
                        .collect(),
                    return_type: TypeSig::MVar(parameters.len() as u32),
                },
            };
            self.call_external(&external, &values)?;
            Ok(object)
        })();
        self.transient_roots.truncate(mark);
        result
    }

    pub(super) fn ca_pseudo(
        &mut self,
        target: &AttributeTarget,
        filter: &TypeHandle,
        data: bool,
        defined: bool,
    ) -> VmResult<Vec<Value>> {
        if target.assembly == usize::MAX || target.token == 0 {
            return Ok(vec![]);
        }
        let mut specifications = Vec::<(&str, Vec<AttributeValue>)>::new();
        match target.token >> 24 {
            2 => {
                let flags = self
                    .assembly(target.assembly)?
                    .type_def(target.token)?
                    .flags;
                if flags & 0x2000 != 0 {
                    specifications.push(("System.SerializableAttribute", vec![]));
                }
                if flags & 0x1000 != 0 {
                    specifications
                        .push(("System.Runtime.InteropServices.ComImportAttribute", vec![]));
                }
            }
            4 => {
                let flags = self.assembly(target.assembly)?.field(target.token)?.flags;
                if flags & 0x80 != 0 {
                    specifications.push(("System.NonSerializedAttribute", vec![]));
                }
                if let Some(layout) = self
                    .assembly(target.assembly)?
                    .field_layouts
                    .iter()
                    .find(|l| l.field == target.token)
                {
                    specifications.push((
                        "System.Runtime.InteropServices.FieldOffsetAttribute",
                        vec![AttributeValue {
                            ty: AttributeType::I4,
                            value: AttributeValueData::Scalar(Constant::I4(layout.offset as i32)),
                        }],
                    ));
                }
            }
            6 => {
                let definition = self.assembly(target.assembly)?.method(target.token)?;
                if definition.impl_flags & 0x80 != 0 {
                    specifications.push((
                        "System.Runtime.InteropServices.PreserveSigAttribute",
                        vec![],
                    ));
                }
            }
            8 => {
                let flags = self
                    .assembly(target.assembly)?
                    .params
                    .iter()
                    .find(|p| p.token == target.token)
                    .ok_or_else(|| invalid("attribute parameter token"))?
                    .flags;
                for (bit, name) in [
                    (1, "System.Runtime.InteropServices.InAttribute"),
                    (2, "System.Runtime.InteropServices.OutAttribute"),
                    (16, "System.Runtime.InteropServices.OptionalAttribute"),
                ] {
                    if flags & bit != 0 {
                        specifications.push((name, vec![]));
                    }
                }
            }
            _ => (),
        }
        // These descriptors require their own complete interop metadata
        // materialization. Never silently report that present metadata is absent.
        let marshal = self
            .assembly(target.assembly)?
            .field_marshals
            .iter()
            .any(|m| m.parent == target.token);
        let pinvoke = self
            .assembly(target.assembly)?
            .impl_maps
            .iter()
            .any(|m| m.member == target.token);
        for (present, name) in [
            (marshal, "System.Runtime.InteropServices.MarshalAsAttribute"),
            (pinvoke, "System.Runtime.InteropServices.DllImportAttribute"),
        ] {
            if present {
                let ty = self.builtin_type(name);
                if self.ca_filter_matches(&ty, filter)? {
                    if defined {
                        return Ok(vec![Value::I32(1)]);
                    }
                    return Err(Error::Unsupported(format!(
                        "reflection materialization of {name}"
                    ))
                    .into());
                }
            }
        }
        let mark = self.transient_roots.len();
        let result = (|| {
            let mut values = Vec::new();
            for (name, arguments) in specifications {
                let ty = self.builtin_type(name);
                if !self.ca_filter_matches(&ty, filter)? {
                    continue;
                }
                if defined {
                    return Ok(vec![Value::I32(1)]);
                }
                let value = self.ca_pseudo_value(name, arguments, data)?;
                self.transient_roots.push(value.clone());
                values.push(value);
            }
            Ok(values)
        })();
        self.transient_roots.truncate(mark);
        result
    }
}
