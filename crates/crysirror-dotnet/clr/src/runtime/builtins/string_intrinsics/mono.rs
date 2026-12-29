// SPDX-License-Identifier: MPL-2.0
//! Helpers called by retained System.String IL in Unity Mono mscorlib.
use super::*;

pub(super) fn call(
    vm: &mut Runtime,
    e: &ExternalMethod,
    args: &[Value],
) -> VmResult<Option<Value>> {
    let sig = &e.signature;
    if e.owner != TypeHandle::builtin(14)
        || vm.corlib_il != Some(e.assembly)
        || sig.has_this
        || sig.explicit_this
        || sig.calling_convention != 0
        || sig.sentinel.is_some()
        || sig.generic_arity != 0
        || !e.method_args.is_empty()
        || args.len() != sig.params.len()
    {
        return Err(unsupported(e));
    }
    use TypeSig::{Char, I4, Ptr, String, Void};
    match (e.name.as_str(), sig.params.as_slice(), &sig.return_type) {
        ("CompareOrdinalHelper", [String, String], I4)
            if !args[0].is_null() && !args[1].is_null() =>
        {
            Ok(Some(Value::I32(vm.ordinal_compare(&args[0], &args[1])?)))
        }
        ("FastAllocateString", [I4], String) => {
            let n = usize::try_from(args[0].as_i32()?)
                .map_err(|_| managed("System.OutOfMemoryException", "invalid string length"))?;
            vm.heap.check_string_allocation(n)?;
            vm.text_work(n)?;
            let mut units = Vec::new();
            units
                .try_reserve_exact(n)
                .map_err(|_| managed("System.OutOfMemoryException", "string allocation"))?;
            units.resize(n, 0);
            let string = vm.string_utf16(units)?;
            if vm
                .frames
                .last()
                .is_some_and(|f| f.method.assembly == e.assembly)
            {
                vm.pin_new_corlib_string(string)?;
            }
            Ok(Some(Value::Object(string)))
        }
        ("wstrcpy", [Ptr(dst), Ptr(src), I4], Void)
            if **dst == Char
                && **src == Char
                && vm
                    .frames
                    .last()
                    .is_some_and(|f| f.method.assembly == e.assembly) =>
        {
            let n = usize::try_from(args[2].as_i32()?)
                .map_err(|_| invalid("negative UTF-16 copy length"))?;
            vm.text_work(n)?;
            vm.copy_corlib_chars(
                args[0].as_native_int()? as usize,
                args[1].as_native_int()? as usize,
                n,
            )?;
            Ok(None)
        }
        _ => Err(unsupported(e)),
    }
}
