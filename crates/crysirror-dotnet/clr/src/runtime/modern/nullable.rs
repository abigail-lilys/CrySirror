// SPDX-License-Identifier: MPL-2.0
use super::*;

impl Runtime {
    pub(crate) fn nullable_contract(
        &mut self,
        method: &ExternalMethod,
        args: &[Value],
    ) -> Option<VmResult<Option<Value>>> {
        if !method.owner.is_builtin() {
            return None;
        }
        let owner = self.base_type_name(&method.owner).ok()?;
        if owner == "System.Nullable`1" {
            return Some((|| {
                let [inner] = &method.owner.generic_args[..] else {
                    return Err(unsupported(method));
                };
                let (params, result) = match (method.name.as_str(), method.signature.params.len()) {
                    (".ctor", 1) => (vec![inner.clone()], TypeHandle::builtin(1)),
                    ("get_HasValue", 0) => (vec![], TypeHandle::builtin(2)),
                    ("get_Value" | "GetValueOrDefault", 0) => (vec![], inner.clone()),
                    ("GetValueOrDefault", 1) => (vec![inner.clone()], inner.clone()),
                    ("ToString", 0) => (vec![], TypeHandle::builtin(14)),
                    ("GetHashCode", 0) => (vec![], TypeHandle::builtin(8)),
                    ("Equals", 1) => (vec![TypeHandle::builtin(28)], TypeHandle::builtin(2)),
                    _ => return Err(unsupported(method)),
                };
                if !self.async_signature_shape(method, args, true, 0, &params, &result) {
                    return Err(unsupported(method));
                }
                self.nullable_call(method, args)
            })());
        }
        if owner != "System.Nullable" || !method.owner.generic_args.is_empty() {
            return None;
        }
        Some((|| {
            if method.name == "GetUnderlyingType" {
                let type_ty = self.builtin_type("System.Type");
                if !self.async_signature_shape(
                    method,
                    args,
                    false,
                    0,
                    std::slice::from_ref(&type_ty),
                    &type_ty,
                ) {
                    return Err(unsupported(method));
                }
                if args[0] == Value::Null {
                    return Err(self.completion_parameter_error(
                        "System.ArgumentNullException",
                        "nullableType",
                    ));
                }
                let reflected = self.reflected_type(&args[0])?;
                if reflected.generic_args.is_empty() {
                    return Ok(Some(Value::Null));
                }
                return Ok(Some(match self.nullable_inner(&reflected)? {
                    Some(inner) => {
                        Value::Object(self.reflection_object(RuntimeToken::Type(inner.into()))?)
                    }
                    None => Value::Null,
                }));
            }
            let [inner] = &method.method_args[..] else {
                return Err(unsupported(method));
            };
            if !self.is_value_type(inner)? || self.nullable_inner(inner)?.is_some() {
                return Err(unsupported(method));
            }
            let equal = match method.name.as_str() {
                "Equals" => true,
                "Compare" => false,
                _ => return Err(unsupported(method)),
            };
            let mut nullable = self.builtin_type("System.Nullable`1");
            nullable.generic_args.push(inner.clone());
            let result = TypeHandle::builtin(if equal { 2 } else { 8 });
            if !self.async_signature_shape(
                method,
                args,
                false,
                1,
                &[nullable.clone(), nullable.clone()],
                &result,
            ) {
                return Err(unsupported(method));
            }
            let (has_left, left) = self.nullable_parts(&args[0])?;
            let (has_right, right) = self.nullable_parts(&args[1])?;
            let value = if has_left && has_right {
                if equal {
                    i32::from(self.linq_equal(inner, &left, &right, &Value::Null)?)
                } else {
                    self.linq_compare(inner, &left, &right, &Value::Null)?
                }
            } else if equal {
                i32::from(has_left == has_right)
            } else {
                has_left.cmp(&has_right) as i32
            };
            Ok(Some(Value::I32(value)))
        })())
    }
}
