// SPDX-License-Identifier: MPL-2.0
//! CullingResults contains nested pointers read directly by the render
//! pipeline. Both the descriptor and its payloads must be in the caller's
//! address space until DoRenderLoop_Internal returns.
use super::{Engine, R, Runtime, host};
#[cfg(feature = "il2cpp-guest")]
use crate::player_il2cpp::guest_memory;

pub(super) fn read(_e: &Engine, vm: &mut Runtime, address: usize, size: usize) -> R<Vec<u8>> {
    if size == 0 {
        return Ok(Vec::new());
    }
    if size > i32::MAX as usize || address.checked_add(size).is_none() {
        return Err(host("invalid SRP input buffer"));
    }
    #[cfg(feature = "il2cpp-guest")]
    if let Some(bytes) = guest_memory(_e, |m| m.read(address as u64, size))? {
        return Ok(bytes);
    }
    vm.read_native(address, size)
}

pub(super) fn write(_e: &Engine, vm: &mut Runtime, address: usize, bytes: &[u8]) -> R<()> {
    if bytes.is_empty() {
        return Ok(());
    }
    if address.checked_add(bytes.len()).is_none() {
        return Err(host("invalid SRP output buffer"));
    }
    #[cfg(feature = "il2cpp-guest")]
    if guest_memory(_e, |m| m.write(address as u64, bytes))?.is_some() {
        return Ok(());
    }
    vm.write_native(address, bytes)
}

#[cfg(feature = "il2cpp-guest")]
pub(super) fn guest_row(e: &Engine, bytes: &[u8]) -> R<Option<usize>> {
    let address = guest_memory(e, |m| {
        let ptr = m.alloc(bytes.len() as u64)?;
        if let Err(err) = m.write(ptr, bytes) {
            m.dealloc(ptr);
            return Err(err);
        }
        Ok(ptr)
    })?;
    if let Some(ptr) = address {
        e.gfx()?.srp.guest_rows.push(ptr);
    }
    Ok(address.map(|ptr| ptr as usize))
}

#[cfg(feature = "il2cpp-guest")]
pub(super) fn release_rows(e: &Engine) -> R<()> {
    let mut g = e.gfx()?;
    if g.srp.guest_rows.is_empty() {
        return Ok(());
    }
    guest_memory(e, |m| {
        for ptr in g.srp.guest_rows.drain(..).rev() {
            m.dealloc(ptr);
        }
        Ok(())
    })?
    .ok_or_else(|| host("SRP lost its IL2CPP memory owner"))
}

#[cfg(all(test, feature = "il2cpp-guest"))]
pub(crate) fn verify_guest_rows(e: &Engine, vm: &mut Runtime) -> R<()> {
    let lights = guest_row(e, &[7; 116])?.unwrap();
    let mut info = [0u8; 40];
    info[..8].copy_from_slice(&(lights as u64).to_le_bytes());
    let owner = guest_row(e, &info)?.unwrap();
    write(e, vm, owner + 24, &1u32.to_le_bytes())?;
    let descriptor = read(e, vm, owner, 40)?;
    assert_eq!(descriptor[24], 1);
    let ptr = u64::from_le_bytes(descriptor[..8].try_into().unwrap());
    assert_eq!(read(e, vm, ptr as usize, 116)?, vec![7; 116]);
    assert!(vm.read_native(lights, 1).is_err());
    assert!(read(e, vm, usize::MAX, 2).is_err());
    release_rows(e)?;
    assert!(e.gfx()?.srp.guest_rows.is_empty());
    // The machine's free list should now reuse the released size class.
    assert_eq!(guest_row(e, &[0; 116])?, Some(lights));
    release_rows(e)
}
