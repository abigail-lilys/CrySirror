// SPDX-License-Identifier: MPL-2.0
//! Web handler byte buffers live in the address space of the calling player.
//! Copy uploads before returning to managed code. Keep the download address
//! valid for the lifetime of the handler's immutable payload.
use super::*;
pub(super) use crate::native::bind::player_buffer::Buffer;
#[cfg(all(test, feature = "il2cpp-guest"))]
use crate::player_il2cpp::guest_memory;

pub(super) fn upload(e: &Engine, vm: &mut Runtime, at: usize, len: usize) -> R<Vec<u8>> {
    if len > BODY_LIMIT as usize {
        return Err(host("upload body too large"));
    }
    crate::native::bind::player_buffer::read(e, vm, at, len)
}

#[cfg(all(test, feature = "il2cpp-guest"))]
pub(crate) fn verify_buffers(e: &Engine, vm: &mut Runtime) -> R<()> {
    let data = [0x80, 0, 0xf0, 7];
    let copy = Buffer::copy(e, vm, &data)?;
    let at = copy.address();
    assert!(matches!(copy, Buffer::Guest(_)));
    assert!(vm.read_native(at, 4).is_err());
    let body = upload(e, vm, at, 4)?;
    guest_memory(e, |m| m.write(at as u64, &[2, 3, 4, 5]))?;
    assert_eq!(body, data);
    assert_eq!(upload(e, vm, at + 1, 2)?, [3, 4]);
    assert!(upload(e, vm, 0, 1).is_err());
    assert!(upload(e, vm, at, BODY_LIMIT as usize + 1).is_err());
    assert!(upload(e, vm, 0, 0)?.is_empty());
    copy.release(e, vm)?;
    assert!(!guest_memory(e, |m| Ok(m.heap.contains_key(&(at as u64))))?.unwrap());
    Ok(())
}
