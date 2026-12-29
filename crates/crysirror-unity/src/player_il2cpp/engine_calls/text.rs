// SPDX-License-Identifier: MPL-2.0
//! A managed string is a sequence of UTF-16 code units. A CLR handoff
//! must not normalize isolated surrogates or truncate at an embedded NUL.
use super::*;

pub(super) fn read(m: &mut Machine, vm: &mut Runtime, ptr: u64) -> Res<Value> {
    let len = m.call(Il2Cpp::export_addr(m, "il2cpp_string_length")?, &[ptr])? as i32;
    let bytes = usize::try_from(len)
        .ok()
        .and_then(|len| len.checked_mul(2))
        .ok_or_else(|| Stop::Error("invalid guest string length".into()))?;
    let chars = m.call(Il2Cpp::export_addr(m, "il2cpp_string_chars")?, &[ptr])?;
    let units = m
        .read(chars, bytes)?
        .chunks_exact(2)
        .map(|u| u16::from_le_bytes([u[0], u[1]]))
        .collect();
    Ok(Value::Object(clr(vm.string_utf16(units))?))
}

pub(super) fn new(m: &mut Machine, units: &[u16]) -> Res<u64> {
    let length =
        i32::try_from(units.len()).map_err(|_| Stop::Error("guest string too long".into()))?;
    let entry = Il2Cpp::export_addr(m, "il2cpp_string_new_utf16")?;
    let bytes: Vec<_> = units.iter().flat_map(|v| v.to_le_bytes()).collect();
    let ptr = m.alloc(bytes.len().max(2) as u64)?;
    let result = m
        .write(ptr, &bytes)
        .and_then(|()| m.call(entry, &[ptr, length as u64]));
    m.dealloc(ptr);
    result
}
