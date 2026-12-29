// SPDX-License-Identifier: MPL-2.0
//! Synchronous host -> guest -> host handoffs. Only the real runtime enters
//! the slot. An empty runtime occupies the caller's inaccessible &mut while
//! its domain is parked. Reuse those empty runtimes within this bridge.
use crysirror_dotnet::clr::{Runtime, RuntimeConfig};
use std::cell::RefCell;

#[derive(Default)]
pub(in crate::player_il2cpp) struct RuntimeSlot {
    parked: RefCell<Option<Runtime>>,
    spares: RefCell<Vec<Runtime>>,
}

// No RefCell borrow spans guest code. A handler may synchronously park
// the same domain again before returning it to the preceding guest frame.
pub(in crate::player_il2cpp) struct Parked<'a> {
    slot: &'a RuntimeSlot,
    caller: &'a mut Runtime,
}

impl RuntimeSlot {
    pub(in crate::player_il2cpp) fn park<'a>(
        &'a self,
        caller: &'a mut Runtime,
    ) -> Option<Parked<'a>> {
        let mut slot = self.parked.borrow_mut();
        if slot.is_some() {
            return None;
        }
        let spare = self
            .spares
            .borrow_mut()
            .pop()
            .unwrap_or_else(|| Runtime::with_game_config(RuntimeConfig::default()));
        *slot = Some(std::mem::replace(caller, spare));
        Some(Parked { slot: self, caller })
    }

    pub(super) fn with_host<T>(&self, call: impl FnOnce(&mut Runtime) -> T) -> Option<T> {
        struct Restore<'a>(&'a RuntimeSlot, Option<Runtime>);
        impl Drop for Restore<'_> {
            fn drop(&mut self) {
                let mut parked = self.0.parked.borrow_mut();
                debug_assert!(parked.is_none());
                *parked = self.1.take();
            }
        }
        let domain = self.parked.take()?;
        let mut restore = Restore(self, Some(domain));
        Some(call(restore.1.as_mut().unwrap()))
    }
}

impl Drop for Parked<'_> {
    fn drop(&mut self) {
        let real = self
            .slot
            .parked
            .take()
            .expect("guest import returned without the CLR");
        let empty = std::mem::replace(self.caller, real);
        // Deep recursion can unwind to a much smaller steady-state depth.
        let mut spares = self.slot.spares.borrow_mut();
        if spares.len() < 4 {
            spares.push(empty);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crysirror_dotnet::clr::Value;

    fn runtime() -> Runtime {
        Runtime::with_game_config(Default::default())
    }

    #[test]
    fn nested_guest_returns_the_same_domain_through_errors_and_reuses_scratch() {
        let slot = RuntimeSlot::default();
        let mut vm = runtime();
        let marker = Value::Object(vm.string("outer").unwrap());
        vm.set_app_domain_value("marker", marker.clone()).unwrap();
        let mut other = runtime();
        for _ in 0..32 {
            let guard = slot.park(&mut vm).unwrap();
            assert!(slot.park(&mut other).is_none());
            let result = slot.with_host(|rt| {
                assert!(slot.with_host(|_| ()).is_none());
                let _nested = slot.park(rt).unwrap();
                slot.with_host(|rt| {
                    assert_eq!(rt.app_domain_value("marker").unwrap(), marker);
                    Err::<(), _>("managed exception")
                })
                .unwrap()
            });
            assert_eq!(result, Some(Err("managed exception")));
            drop(guard);
            assert_eq!(slot.spares.borrow().len(), 2);
            assert_eq!(vm.app_domain_value("marker").unwrap(), marker);
        }
        let _guard = slot.park(&mut other).unwrap();
        assert_eq!(slot.spares.borrow().len(), 1);
        assert_eq!(
            slot.with_host(|rt| rt.app_domain_value("marker").unwrap()),
            Some(Value::Null)
        );
    }

    #[test]
    #[cfg(panic = "unwind")]
    fn panic_in_nested_import_restores_both_owners() {
        let slot = RuntimeSlot::default();
        let mut vm = runtime();
        let marker = Value::Object(vm.string("live").unwrap());
        vm.set_app_domain_value("marker", marker.clone()).unwrap();
        let failed = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _outer = slot.park(&mut vm).unwrap();
            slot.with_host(|rt| {
                let _inner = slot.park(rt).unwrap();
                slot.with_host(|_| panic!("host callback failed"));
            });
        }));
        assert!(failed.is_err());
        assert_eq!(vm.app_domain_value("marker").unwrap(), marker);
        assert!(slot.parked.borrow().is_none());
        assert_eq!(slot.spares.borrow().len(), 2);
    }
}
