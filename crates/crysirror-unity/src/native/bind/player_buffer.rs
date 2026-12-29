// SPDX-License-Identifier: MPL-2.0
//! Bytes crossing Unity calls belong to the active player. Never access a
//! player pointer through the host address space. No machine or CLR borrow
//! may be held while a script callback uses the copied data.
use crate::native::{Engine, R, host};
#[cfg(feature = "il2cpp-guest")]
use crate::player_il2cpp::guest_memory;
use crysirror_dotnet::clr::Runtime;

pub(crate) fn read(_e: &Engine, vm: &mut Runtime, at: usize, len: usize) -> R<Vec<u8>> {
    if len == 0 {
        return Ok(Vec::new());
    }
    if at == 0 || at.checked_add(len).is_none() {
        return Err(host("invalid player buffer"));
    }
    #[cfg(feature = "il2cpp-guest")]
    if let Some(bytes) = guest_memory(_e, |m| m.read(at as u64, len))? {
        return Ok(bytes);
    }
    vm.read_native(at, len)
}

pub(crate) enum Buffer {
    Clr(usize),
    #[cfg(feature = "il2cpp-guest")]
    Guest(u64),
}

impl Buffer {
    pub(crate) fn copy(_e: &Engine, vm: &mut Runtime, bytes: &[u8]) -> R<Self> {
        #[cfg(feature = "il2cpp-guest")]
        if let Some(ptr) = guest_memory(_e, |m| {
            let ptr = m.alloc(bytes.len() as u64)?;
            if let Err(err) = m.write(ptr, bytes) {
                m.dealloc(ptr);
                return Err(err);
            }
            Ok(ptr)
        })? {
            return Ok(Self::Guest(ptr));
        }
        let ptr = vm.allocate_domain_storage(bytes.len(), 16)?;
        if let Err(err) = vm.write_native(ptr, bytes) {
            vm.release_domain_storage(ptr)?;
            return Err(err);
        }
        Ok(Self::Clr(ptr))
    }

    pub(crate) fn address(&self) -> usize {
        match self {
            Self::Clr(p) => *p,
            #[cfg(feature = "il2cpp-guest")]
            Self::Guest(p) => *p as usize,
        }
    }

    pub(crate) fn release(self, _e: &Engine, vm: &mut Runtime) -> R<()> {
        match self {
            Self::Clr(ptr) => vm.release_domain_storage(ptr),
            #[cfg(feature = "il2cpp-guest")]
            Self::Guest(ptr) => guest_memory(_e, |m| {
                m.dealloc(ptr);
                Ok(())
            })?
            .ok_or_else(|| host("guest buffer without owning player")),
        }
    }
}
