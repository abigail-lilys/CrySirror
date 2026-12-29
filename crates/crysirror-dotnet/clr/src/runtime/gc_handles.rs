//! Explicit GCHandle lifetime, finalization-aware weak phases, and selected
//! stable reference-free native layouts. Numeric handles are opaque identities.
use super::*;
use crate::heap::{
    GcHandleKind, NativeObjectLayout, NativeScalar, NativeValueKind, NativeValueLayout,
};

mod layouts;
#[cfg(test)]
mod tests;

const HANDLE: &str = "System.Runtime.InteropServices.GCHandle";
const KIND: &str = "System.Runtime.InteropServices.GCHandleType";
const ID: u32 = 0xf9d0_0001;

fn field(ty: &TypeHandle) -> FieldHandle {
    FieldHandle::new(usize::MAX, ID, ty.clone())
}
fn unsupported(e: &ExternalMethod) -> Trap {
    Error::Unsupported(format!("GCHandle overload {} {:?}", e.name, e.signature)).into()
}
fn object(value: &Value) -> Result<Option<ObjectRef>> {
    if matches!(value, Value::Null) {
        Ok(None)
    } else {
        value.as_object().map(Some)
    }
}

impl Runtime {
    /// Root a live managed object behind an opaque, domain-owned CLR handle.
    /// The embedding owner must retire the handle when it releases the object.
    /// This is not a pin and grants no unmanaged address access.
    pub fn create_rooted_gc_handle(&mut self, object: ObjectRef) -> Result<isize> {
        self.heap.allocate_gc_handle(GcHandleKind::Normal, Some(object), None)
    }

    /// Check a cached embedding handle without transferring its ownership.
    pub fn gc_handle_targets(&self, handle: isize, object: ObjectRef) -> bool {
        self.heap.gc_handle_target(handle).is_ok_and(|value| value == Some(object))
    }

    /// Materialize a live domain handle as the CLR value expected by managed
    /// GCHandle.Target. It is not a reinterpretation of an arbitrary pointer.
    pub fn materialize_gc_handle(&mut self, handle: isize) -> Result<Value> {
        self.heap.gc_handle_target(handle)?;
        let ty = self.builtin(HANDLE);
        Ok(self.gc_handle_value(&ty, handle))
    }

    /// Resolve an embedding callback's GCHandle in this runtime's handle
    /// table. Do not interpret a guest handle as a host address.
    pub fn resolve_gc_handle(&mut self, value: &Value) -> Result<Option<ObjectRef>> {
        let ty = self.builtin(HANDLE);
        let id = match value {
            Value::NativeInt(id) => *id,
            _ => self.gc_handle_id(value, &ty)?,
        };
        if id == 0 { return Ok(None); }
        self.heap.gc_handle_target(id)
    }

    pub(crate) fn gc_handle_default_value(&mut self, ty: &TypeHandle) -> Result<Option<Value>> {
        if ty.is_builtin() && self.base_type_name(ty)? == HANDLE && ty.generic_args.is_empty() {
            return Ok(Some(self.gc_handle_value(ty, 0)));
        }
        Ok(None)
    }

    fn gc_handle_value(&self, ty: &TypeHandle, id: isize) -> Value {
        Value::Struct(Box::new(StructValue {
            ty: ty.clone(),
            fields: crate::value::FieldMap::from_iter([(field(ty), Value::NativeInt(id))]),
        }))
    }

    fn gc_handle_id(&self, value: &Value, ty: &TypeHandle) -> Result<isize> {
        let mut value = self.deref(value)?;
        if let Value::Object(object) = value {
            if let ObjectData::Boxed {
                ty: actual,
                value: inner,
            } = self.heap.get(object)?
            {
                if actual == ty {
                    value = inner.clone();
                }
            }
        }
        let Value::Struct(record) = value else {
            return Err(invalid("GCHandle receiver is not a value"));
        };
        if record.ty != *ty {
            return Err(invalid("GCHandle receiver identity"));
        }
        match record.fields.get(&field(ty)) {
            None => Ok(0),
            Some(Value::NativeInt(id)) => Ok(*id),
            _ => Err(invalid("invalid GCHandle storage")),
        }
    }

    fn gc_write_handle(&mut self, target: &Value, value: Value) -> Result<()> {
        match target {
            Value::ByRef(reference) => self.write_byref(reference, value),
            Value::Object(object) => match self.heap.get_mut(*object)? {
                ObjectData::Boxed { value: inner, .. } => {
                    *inner = value;
                    Ok(())
                }
                _ => Err(invalid("GCHandle mutation requires a value receiver")),
            },
            // The VM may invoke a method on an unaddressed temporary. Its
            // storage disappears after this call, but the handle still frees.
            Value::Struct(_) => Ok(()),
            _ => Err(invalid("GCHandle mutation requires a value receiver")),
        }
    }

    fn gc_shape(&mut self, e: &ExternalMethod, sig: &TypeSig, ty: &TypeHandle) -> bool {
        if matches!(
            sig,
            TypeSig::ByRef(_) | TypeSig::Ptr(_) | TypeSig::Pinned(_) | TypeSig::Modified { .. }
        ) {
            return false;
        }
        if self
            .resolve_sig(e.assembly, sig, &e.owner.generic_args, &[])
            .ok()
            .as_ref()
            != Some(ty)
        {
            return false;
        }
        match sig {
            TypeSig::Class(_) => self.is_value_type(ty) == Ok(false),
            TypeSig::ValueType(_) => self.is_value_type(ty) == Ok(true),
            _ => true,
        }
    }

    fn gc_signature(
        &mut self,
        e: &ExternalMethod,
        args: &[Value],
        has_this: bool,
        params: &[TypeHandle],
        result: &TypeHandle,
    ) -> bool {
        let sig = &e.signature;
        sig.has_this == has_this
            && !sig.explicit_this
            && sig.calling_convention == 0
            && sig.sentinel.is_none()
            && sig.generic_arity == 0
            && e.method_args.is_empty()
            && sig.params.len() == params.len()
            && args.len() == params.len() + usize::from(has_this)
            && sig
                .params
                .iter()
                .zip(params)
                .all(|(sig, ty)| self.gc_shape(e, sig, ty))
            && self.gc_shape(e, &sig.return_type, result)
    }

    pub(crate) fn gc_handles_call(
        &mut self,
        e: &ExternalMethod,
        args: &[Value],
    ) -> Option<VmResult<Option<Value>>> {
        let name = self.base_type_name(&e.owner).ok()?;
        let direct = e.owner.is_builtin() && name == HANDLE;
        let interface = e.owner.is_builtin()
            && name == "System.IEquatable`1"
            && e.owner.generic_args.len() == 1
            && self.base_type_name(&e.owner.generic_args[0]).ok()?.as_str() == HANDLE;
        let inherited = if e.owner.is_builtin()
            && matches!(name.as_str(), "System.Object" | "System.ValueType")
            && e.signature.has_this
            && !args.is_empty()
        {
            self.value_type(&self.deref(&args[0]).ok()?)
                .ok()
                .filter(|ty| {
                    ty.is_builtin() && self.base_type_name(ty).ok().as_deref() == Some(HANDLE)
                })
        } else {
            None
        };
        if !direct && !interface && inherited.is_none() {
            return None;
        }
        if inherited.is_some() && !matches!(e.name.as_str(), "GetHashCode" | "Equals") {
            return None;
        }
        Some((|| {
            let ty = if direct {
                e.owner.clone()
            } else if interface {
                e.owner.generic_args[0].clone()
            } else {
                inherited.clone().unwrap()
            };
            // Interface dispatch preserves the slot's generic identity while
            // validating against the concrete receiver's exact public method.
            if ty.generic_args.len() != 0
                || (interface && (e.name != "Equals" || !e.signature.has_this || args.is_empty()))
            {
                return Err(unsupported(e));
            }
            let obj = TypeHandle::builtin(28);
            let void = TypeHandle::builtin(1);
            let boolean = TypeHandle::builtin(2);
            let native = TypeHandle::builtin(24);
            let int = TypeHandle::builtin(8);
            let kind = self.builtin_type(KIND);
            let valid = match e.name.as_str() {
                "Alloc" => {
                    self.gc_signature(e, args, false, std::slice::from_ref(&obj), &ty)
                        || self.gc_signature(e, args, false, &[obj.clone(), kind], &ty)
                }
                "Free" => self.gc_signature(e, args, true, &[], &void),
                "get_Target" => self.gc_signature(e, args, true, &[], &obj),
                "set_Target" => self.gc_signature(e, args, true, std::slice::from_ref(&obj), &void),
                "get_IsAllocated" => self.gc_signature(e, args, true, &[], &boolean),
                "AddrOfPinnedObject" => self.gc_signature(e, args, true, &[], &native),
                "FromIntPtr" => {
                    self.gc_signature(e, args, false, std::slice::from_ref(&native), &ty)
                }
                "ToIntPtr" => self.gc_signature(e, args, false, std::slice::from_ref(&ty), &native),
                "op_Explicit" => {
                    self.gc_signature(e, args, false, std::slice::from_ref(&native), &ty)
                        || self.gc_signature(e, args, false, std::slice::from_ref(&ty), &native)
                }
                "GetHashCode" => self.gc_signature(e, args, true, &[], &int),
                "Equals" => {
                    self.gc_signature(e, args, true, std::slice::from_ref(&obj), &boolean)
                        || inherited.is_none()
                            && self.gc_signature(e, args, true, std::slice::from_ref(&ty), &boolean)
                }
                "op_Equality" | "op_Inequality" => {
                    self.gc_signature(e, args, false, &[ty.clone(), ty.clone()], &boolean)
                }
                _ => false,
            };
            if !valid {
                return Err(unsupported(e));
            }
            match e.name.as_str() {
                "Alloc" => {
                    let kind = match args.get(1).map(Value::as_i32).transpose()?.unwrap_or(2) {
                        0 => GcHandleKind::Weak,
                        1 => GcHandleKind::WeakTrackResurrection,
                        2 => GcHandleKind::Normal,
                        3 => GcHandleKind::Pinned,
                        _ => {
                            return Err(managed("System.ArgumentOutOfRangeException", "type").into())
                        }
                    };
                    let target = object(&args[0])?;
                    let layout = if kind == GcHandleKind::Pinned {
                        target
                            .map(|object| self.gc_object_layout(object))
                            .transpose()?
                    } else {
                        None
                    };
                    let id = self.heap.allocate_gc_handle(kind, target, layout)?;
                    Ok(Some(self.gc_handle_value(&ty, id)))
                }
                "FromIntPtr" | "op_Explicit" if matches!(args[0], Value::NativeInt(_)) => {
                    let Value::NativeInt(id) = args[0] else {
                        unreachable!()
                    };
                    self.heap.gc_handle_kind(id)?;
                    Ok(Some(self.gc_handle_value(&ty, id)))
                }
                "ToIntPtr" | "op_Explicit" => {
                    Ok(Some(Value::NativeInt(self.gc_handle_id(&args[0], &ty)?)))
                }
                "op_Equality" | "op_Inequality" => {
                    let equal =
                        self.gc_handle_id(&args[0], &ty)? == self.gc_handle_id(&args[1], &ty)?;
                    Ok(Some(Value::I32(i32::from(
                        equal == (e.name == "op_Equality"),
                    ))))
                }
                _ => {
                    let id = self.gc_handle_id(&args[0], &ty)?;
                    match e.name.as_str() {
                        "get_IsAllocated" => Ok(Some(Value::I32(i32::from(id != 0)))),
                        "get_Target" => Ok(Some(
                            self.heap
                                .gc_handle_target(id)?
                                .map(Value::Object)
                                .unwrap_or(Value::Null),
                        )),
                        "set_Target" => {
                            let kind = self.heap.gc_handle_kind(id)?;
                            let target = object(&args[1])?;
                            let layout = if kind == GcHandleKind::Pinned {
                                target
                                    .map(|object| self.gc_object_layout(object))
                                    .transpose()?
                            } else {
                                None
                            };
                            self.heap.set_gc_handle_target(id, target, layout)?;
                            Ok(None)
                        }
                        "Free" => {
                            self.heap.free_gc_handle(id)?;
                            self.gc_write_handle(&args[0], self.gc_handle_value(&ty, 0))?;
                            Ok(None)
                        }
                        "AddrOfPinnedObject" => {
                            Ok(Some(Value::NativeInt(self.heap.gc_handle_address(id)?)))
                        }
                        "GetHashCode" => {
                            Ok(Some(Value::I32((id as i32) ^ ((id as i64 >> 32) as i32))))
                        }
                        "Equals" => Ok(Some(Value::I32(i32::from(
                            self.gc_handle_id(&args[1], &ty).ok() == Some(id),
                        )))),
                        _ => Err(unsupported(e)),
                    }
                }
            }
        })())
    }
}
