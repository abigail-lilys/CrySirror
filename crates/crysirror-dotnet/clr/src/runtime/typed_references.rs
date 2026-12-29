//! ECMA-335 typed references retain both exact declared identity and a rooted
//! managed location. Their representation is never a native Rust fat pointer.
use super::*;

const ADDRESS: u32 = 0xfcd5_1001;
const TYPE: u32 = 0xfcd5_1002;

impl Runtime {
    pub(crate) fn make_typed_reference(
        &mut self,
        address: ManagedByRef,
        element: TypeHandle,
    ) -> Result<Value> {
        if self.address_element_type(&address)? != element {
            return Err(invalid("mkrefany target differs from address declaration"));
        }
        let ty = self.builtin_type("System.TypedReference");
        Ok(Value::Struct(Box::new(StructValue {
            ty: ty.clone(),
            fields: crate::value::FieldMap::from_iter([
                (
                    FieldHandle::new(usize::MAX, ADDRESS, ty.clone()),
                    Value::ByRef(address),
                ),
                (
                    FieldHandle::new(usize::MAX, TYPE, ty),
                    Value::Token(RuntimeToken::Type(element.into())),
                ),
            ]),
        })))
    }

    pub(crate) fn typed_reference_parts(
        &self,
        value: &Value,
    ) -> Result<(ManagedByRef, TypeHandle)> {
        let value = self.deref(value)?;
        let Value::Struct(record) = value else {
            return Err(invalid("typed reference payload"));
        };
        if !record.ty.is_builtin() || self.base_type_name(&record.ty)? != "System.TypedReference" {
            return Err(invalid("typed reference identity"));
        }
        let address = record
            .fields
            .get(&FieldHandle::new(usize::MAX, ADDRESS, record.ty.clone()));
        let ty = record
            .fields
            .get(&FieldHandle::new(usize::MAX, TYPE, record.ty.clone()));
        match (address, ty) {
            (Some(Value::ByRef(address)), Some(Value::Token(RuntimeToken::Type(ty)))) => {
                Ok((address.clone(), ty.as_ref().clone()))
            }
            _ => Err(managed(
                "System.NullReferenceException",
                "uninitialized typed reference",
            )),
        }
    }

    pub(crate) fn typed_references_call(
        &mut self,
        e: &ExternalMethod,
        args: &[Value],
    ) -> Option<VmResult<Option<Value>>> {
        if self.base_type_name(&e.owner).ok()?.as_str() != "System.TypedReference" {
            return None;
        }
        Some((|| {
            let unsupported = || {
                Error::Unsupported(format!(
                    "TypedReference overload {} {:?}",
                    e.name, e.signature
                ))
            };
            if !e.owner.generic_args.is_empty()
                || e.signature.generic_arity != 0
                || !e.method_args.is_empty()
                || e.signature.explicit_this
                || e.signature.calling_convention != 0
                || e.signature.sentinel.is_some()
            {
                return Err(unsupported().into());
            }
            if e.signature.has_this
                || e.signature.params != [TypeSig::TypedByRef]
                || args.len() != 1
            {
                return Err(unsupported().into());
            }
            let (address, element) = self.typed_reference_parts(&args[0])?;
            let returned = self.resolve_sig(e.assembly, &e.signature.return_type, &[], &[])?;
            match e.name.as_str() {
                "ToObject" if returned == TypeHandle::builtin(28) => {
                    let value = self.read_byref(&address)?;
                    Ok(Some(self.box_for_type(value, &element)?))
                }
                "GetTargetType" if self.base_type_name(&returned)? == "System.Type" => Ok(Some(
                    Value::Object(self.reflection_object(RuntimeToken::Type(element.into()))?),
                )),
                "TargetTypeToken"
                    if self.base_type_name(&returned)? == "System.RuntimeTypeHandle" =>
                {
                    Ok(Some(Value::Token(RuntimeToken::Type(element.into()))))
                }
                _ => Err(unsupported().into()),
            }
        })())
    }
}
