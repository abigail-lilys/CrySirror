//! Public Calendar constant fields from the pinned CoreCLR 8.0.22 oracle.
//! Handles retain the reflected type separately from the descriptor's declaring
//! type, so inherited lookup has the same observable ownership as real FieldInfo.
use super::*;

#[derive(Clone, Copy)]
pub(crate) struct IntrinsicLiteralField {
    pub owner: &'static str,
    pub name: &'static str,
    pub token: u32,
    pub flags: u16,
    pub value: i32,
}

const FIELDS: &[IntrinsicLiteralField] =
    &[IntrinsicLiteralField {
                    owner: "System.Globalization.Calendar",
                    name: "CurrentEra",
                    token: 67_110_712,
                    flags: 32_854,
                    value: 0,
                },
                IntrinsicLiteralField {
                    owner: "System.Globalization.GregorianCalendar",
                    name: "ADEra",
                    token: 67_111_105,
                    flags: 32_854,
                    value: 1,
                }];

impl Runtime {
    pub(crate) fn intrinsic_literal_fields(&self, owner: &TypeHandle)
        -> Result<Option<Vec<IntrinsicLiteralField>>> {
        if !owner.is_builtin() || !owner.generic_args.is_empty() {
            return Ok(None);
        }
        let name = self.base_type_name(owner)?;
        if !FIELDS.iter().any(|row| row.owner == name) { return Ok(None); }
        Ok(Some(FIELDS.iter().copied().filter(|row|
                            row.owner == name).collect()))
    }

    pub(crate) fn intrinsic_literal_field(&mut self, field: &FieldHandle)
        -> Result<Option<IntrinsicLiteralField>> {
        if field.assembly != usize::MAX { return Ok(None); }
        let Some(row) =
            FIELDS.iter().copied().find(|row|
                    row.token == field.token) else { return Ok(None); };
        if field.owner.is_builtin() && !field.owner.generic_args.is_empty() {
            return Ok(None);
        }
        let declaring = self.builtin_type(row.owner);
        if !self.type_assignable(&field.owner, &declaring)? {
            return Ok(None);
        }
        Ok(Some(row))
    }

    pub(crate) fn intrinsic_literal_field_call(&mut self,
        method: &ExternalMethod, args: &[Value])
        -> Option<VmResult<Option<Value>>> {
        if !method.signature.has_this || args.is_empty() { return None; }
        let RuntimeToken::Field(field) =
            self.reflected_token(&args[0]).ok()? else { return None; };
        let row =
            match self.intrinsic_literal_field(&field) {
                Ok(Some(row)) => row,
                Ok(None) => return None,
                Err(error) => return Some(Err(error.into())),
            };
        Some((||
                        {
                            let owner = self.base_type_name(&method.owner)?;
                            if !method.owner.is_builtin() ||
                                        !method.owner.generic_args.is_empty() ||
                                    !matches!(owner.as_str(), "System.Reflection.FieldInfo" |
                                            "System.Reflection.MemberInfo" | "System.Object") {
                                return Err(unsupported(method));
                            }
                            let (parameters, returned): (&[&str], &str) =
                                match method.name.as_str() {
                                    "get_Name" | "ToString" => (&[], "System.String"),
                                    "get_FieldType" | "get_DeclaringType" | "get_ReflectedType"
                                        => (&[], "System.Type"),
                                    "get_IsStatic" | "get_IsPublic" | "get_IsPrivate" |
                                        "get_IsFamily" | "get_IsAssembly" |
                                        "get_IsFamilyAndAssembly" | "get_IsFamilyOrAssembly" |
                                        "get_IsInitOnly" | "get_IsLiteral" =>
                                        (&[], "System.Boolean"),
                                    "get_Attributes" =>
                                        (&[], "System.Reflection.FieldAttributes"),
                                    "get_MemberType" => (&[], "System.Reflection.MemberTypes"),
                                    "get_MetadataToken" => (&[], "System.Int32"),
                                    "GetRawConstantValue" => (&[], "System.Object"),
                                    "GetValue" => (&["System.Object"], "System.Object"),
                                    "SetValue" =>
                                        (&["System.Object", "System.Object"], "System.Void"),
                                    _ => return Err(unsupported(method)),
                                };
                            let parameters =
                                parameters.iter().map(|name|
                                            self.builtin_type(name)).collect::<Vec<_>>();
                            let returned = self.builtin_type(returned);
                            if !self.async_signature_shape(method, args, true, 0,
                                        &parameters, &returned) {
                                return Err(unsupported(method));
                            }
                            let value =
                                match method.name.as_str() {
                                    "get_Name" => Value::Object(self.string(row.name)?),
                                    "ToString" =>
                                        Value::Object(self.string(&format!("Int32 {}", row.name))?),
                                    "get_FieldType" =>
                                        Value::Object(self.reflection_object(RuntimeToken::Type(TypeHandle::builtin(8).into()))?),
                                    "get_DeclaringType" => {
                                        let ty = self.builtin_type(row.owner);
                                        Value::Object(self.reflection_object(RuntimeToken::Type(ty.into()))?)
                                    }
                                    "get_ReflectedType" =>
                                        Value::Object(self.reflection_object(RuntimeToken::Type(field.owner.clone().into()))?),
                                    "get_IsStatic" | "get_IsPublic" | "get_IsLiteral" =>
                                        Value::I32(1),
                                    "get_IsPrivate" | "get_IsFamily" | "get_IsAssembly" |
                                        "get_IsFamilyAndAssembly" | "get_IsFamilyOrAssembly" |
                                        "get_IsInitOnly" => Value::I32(0),
                                    "get_Attributes" => Value::I32(i32::from(row.flags)),
                                    "get_MetadataToken" => Value::I32(row.token as i32),
                                    "get_MemberType" => Value::I32(4),
                                    "GetValue" | "GetRawConstantValue" =>
                                        self.box_for_type(Value::I32(row.value),
                                                &TypeHandle::builtin(8))?,
                                    "SetValue" =>
                                        return Err(managed("System.FieldAccessException",
                                                        "A literal field cannot be assigned.").into()),
                                    _ => unreachable!(),
                                };
                            Ok(Some(value))
                        })())
    }
}
