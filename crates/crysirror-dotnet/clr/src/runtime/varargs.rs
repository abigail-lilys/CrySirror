// SPDX-License-Identifier: MPL-2.0
//! Managed varargs. Extra values remain in the ordinary GC-rooted argument
//! vector. Only the call site supplies their exact declared types. Neither
//! RuntimeArgumentHandle nor ArgIterator ever contains a host pointer.
use super::*;

const FRAME: u32 = 0xfcd5_1100;
const INDEX: u32 = 0xfcd5_1101;

fn record(ty: TypeHandle, frame: u64, index: usize) -> Value {
    let mut r = StructValue::new(ty.clone());
    r.fields.insert(
        FieldHandle::new(usize::MAX, FRAME, ty.clone()),
        Value::I64(frame as i64),
    );
    r.fields.insert(
        FieldHandle::new(usize::MAX, INDEX, ty),
        Value::I32(index as i32),
    );
    Value::Struct(Box::new(r))
}
fn fields(v: &Value, ty: &TypeHandle) -> Result<(u64, usize)> {
    if let Value::Struct(r) = v
        && r.ty == *ty
        && let Some(Value::I64(id)) = r
            .fields
            .get(&FieldHandle::new(usize::MAX, FRAME, ty.clone()))
        && let Some(Value::I32(i)) = r
            .fields
            .get(&FieldHandle::new(usize::MAX, INDEX, ty.clone()))
    {
        return Ok((*id as u64, *i as usize));
    }
    Err(invalid("uninitialized argument iterator"))
}
impl Runtime {
    pub(super) fn optional_argument_types(
        &mut self,
        caller: &MethodHandle,
        token: u32,
        target: &CallTarget,
    ) -> Result<Box<[TypeHandle]>> {
        if token >> 24 != 10 {
            return Ok(Box::default());
        }
        let CallTarget::Managed(m) = target else {
            return Ok(Box::default());
        };
        let MemberRefSig::Method(sig) =
            &self.assembly(caller.assembly)?.member_ref(token)?.signature
        else {
            return Err(invalid("invalid call site"));
        };
        let Some(at) = sig.sentinel else {
            return Ok(Box::default());
        };
        let def = &self.assembly(m.assembly)?.method(m.token)?.signature;
        if sig.calling_convention != 5
            || def.calling_convention != 5
            || at != def.params.len()
            || sig.has_this != def.has_this
            || at > sig.params.len()
        {
            return Err(invalid("vararg call site does not match declaration"));
        }
        sig.params[at..]
            .to_vec()
            .iter()
            .map(|p| self.resolve_sig(caller.assembly, p, &caller.type_args, &caller.method_args))
            .collect()
    }
    pub(super) fn begin_call_site(
        &mut self,
        target: CallTarget,
        args: Vec<Value>,
        types: Box<[TypeHandle]>,
    ) -> VmResult<ManagedStart> {
        if types.is_empty() {
            return self.begin_target(target, args);
        }
        let CallTarget::Managed(m) = target else {
            return Err(invalid("unmanaged optional arguments").into());
        };
        self.begin_managed_site(m, args, types)
    }
    pub(super) fn argument_handle(&mut self, id: u64) -> Result<Value> {
        let m = &self.frame(id)?.method;
        if self
            .assembly(m.assembly)?
            .method(m.token)?
            .signature
            .calling_convention
            != 5
        {
            return Err(invalid("arglist outside a vararg method"));
        }
        Ok(record(
            self.builtin_type("System.RuntimeArgumentHandle"),
            id,
            0,
        ))
    }
    pub(crate) fn arg_iterator(
        &mut self,
        e: &ExternalMethod,
        args: &[Value],
    ) -> VmResult<Option<Value>> {
        let Some(Value::ByRef(dst)) = args.first() else {
            return Err(invalid("ArgIterator requires a receiver address").into());
        };
        if !e.signature.has_this
            || e.signature.calling_convention != 0
            || e.signature.generic_arity != 0
        {
            return Err(invalid("invalid ArgIterator call").into());
        }
        if e.name == ".ctor" && args.len() == 2 && e.signature.return_type.is_void() {
            let (id, _) = fields(&args[1], &self.builtin_type("System.RuntimeArgumentHandle"))?;
            self.frame(id)?;
            self.write_byref(dst, record(e.owner.clone(), id, 0))?;
            return Ok(None);
        }
        let (id, index) = fields(&self.read_byref(dst)?, &e.owner)?;
        let frame = self.frame(id)?;
        let len = frame.optional_types.len();
        let first = frame.args.len() - len;
        let next = || {
            frame.optional_types.get(index).cloned().ok_or_else(|| {
                managed(
                    "System.InvalidOperationException",
                    "Enumeration already finished.",
                )
            })
        };
        match (e.name.as_str(), &e.signature.return_type, &args[1..]) {
            ("GetRemainingCount", TypeSig::I4, []) => {
                Ok(Some(Value::I32(len.saturating_sub(index) as i32)))
            }
            ("End", TypeSig::Void, []) => {
                self.write_byref(dst, record(e.owner.clone(), id, len))?;
                Ok(None)
            }
            ("GetNextArgType", TypeSig::ValueType(_), []) => {
                Ok(Some(Value::Token(RuntimeToken::Type(next()?.into()))))
            }
            ("GetNextArg", TypeSig::TypedByRef, [] | [Value::Token(RuntimeToken::Type(_))]) => {
                let ty = next()?;
                if let Some(Value::Token(RuntimeToken::Type(requested))) = args.get(1)
                    && **requested != ty
                {
                    return Err(managed(
                        "System.InvalidCastException",
                        "Optional argument type mismatch.",
                    )
                    .into());
                }
                let value = self.make_typed_reference(
                    ManagedByRef::Argument {
                        frame: id,
                        index: first + index,
                    },
                    ty,
                )?;
                self.write_byref(dst, record(e.owner.clone(), id, index + 1))?;
                Ok(Some(value))
            }
            _ => {
                Err(Error::Unsupported(format!("ArgIterator::{} {:?}", e.name, e.signature)).into())
            }
        }
    }
}
