// SPDX-License-Identifier: MPL-2.0
//! Native PropGet/PropSet callers use the same member dispatch as the VM.
use super::*;
use crate::frontend::syntax::{ArrayElement, Expr, ExprKind};
use crate::vm::DispatchFlags;

impl<H: TjsHost + 'static> Runtime<H> {
    /// Read with TJS_MEMBERENSURE, TJS_MEMBERMUSTEXIST and TJS_IGNOREPROP.
    pub fn native_prop_get(
        &mut self,
        target: Variant,
        member: &Variant,
        bits: u32,
    ) -> Result<Variant> {
        let h = target.object_handle().ok_or_else(TjsError::invalid_type)?;
        let file = self.call_context_file_id();
        let mut vm = Vm::new(file, self)?;
        vm.prop_get_member(target, member, DispatchFlags::native(bits), Some(h))
    }
    /// Assign with tTJSDispatch2 flags, preserving hidden and static metadata.
    pub fn native_prop_set(
        &mut self,
        target: Variant,
        member: &Variant,
        value: Variant,
        bits: u32,
    ) -> Result<()> {
        let h = target.object_handle().ok_or_else(TjsError::invalid_type)?;
        let file = self.call_context_file_id();
        let name = Vm::new(file, self)?.indirect_member_name(member)?;
        let mut flags = bits;
        if self.array_elements(h).is_some() {
            let index = object::parse_array_index_name(&name);
            if index.is_some_and(|n| n >= 1 << 20)
                || (matches!(name.as_str(), "length" | "count") && value.to_integer()? > 1 << 20)
            {
                return Err(TjsError::runtime("native array size limit"));
            }
            if index.is_some() {
                if flags & 0x400 != 0 && self.heap[h.0].array_index_missing(&name) {
                    return Err(TjsError::member_not_found(&name));
                }
                flags |= 0x200;
            }
        }
        Vm::new(file, self)?.prop_set_member(
            target,
            member,
            value,
            DispatchFlags::native(flags),
            Some(h),
        )?;
        self.heap[h.0].members.set_attributes(&name, bits);
        Ok(())
    }
    /// Symbol metadata used by native EnumMembers clients.
    pub fn native_member_attributes(&self, h: ObjectHandle, name: &str) -> u32 {
        self.heap[h.0].members.attributes(name)
    }
    /// Read constant TJS data without compiling or running any script code.
    pub fn read_constant(&mut self, source: &str) -> Result<Variant> {
        let expr = crate::frontend::parser::const_data(source)?;
        self.constant_value(expr)
    }
    fn constant_value(&mut self, expr: Expr) -> Result<Variant> {
        use ExprKind as E;
        Ok(match expr.kind {
            E::Void => Variant::Void,
            E::Null => Variant::Null,
            E::Bool(v) => Variant::Integer(v.into()),
            E::Integer(v) => Variant::Integer(v),
            E::Real(v) => Variant::Real(v),
            E::Nan => Variant::Real(f64::NAN),
            E::Infinity => Variant::Real(f64::INFINITY),
            E::String(s) => Variant::String(s),
            E::Octet(v) => Variant::Octet(v),
            E::ConstArray(items) => {
                let values = items
                    .into_iter()
                    .map(|e| match e {
                        ArrayElement::Hole => Ok(Variant::Void),
                        ArrayElement::Value(x) => self.constant_value(x),
                    })
                    .collect::<Result<Vec<_>>>()?;
                Variant::Object(self.alloc_array_object(values))
            }
            E::ConstDictionary(items) => {
                let d = self.alloc_dictionary_object();
                for item in items {
                    let k = self.constant_value(item.key)?.to_tjs_string()?;
                    let v = self.constant_value(item.value)?;
                    self.set_object_member(d, k, v);
                }
                Variant::Object(d)
            }
            _ => return Err(TjsError::runtime("expected constant data")),
        })
    }
}
