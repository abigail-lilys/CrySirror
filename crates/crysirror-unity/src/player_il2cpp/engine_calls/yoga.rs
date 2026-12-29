// SPDX-License-Identifier: MPL-2.0
//! The native Yoga tree never owns the managed node. Keep a weak guest GC
//! handle, promoting only while the measure or baseline callback is active.
use super::*;
use crate::native::{Engine, R, host};

fn current(e: &Engine) -> R<Rc<GuestBridge>> {
    ACTIVE_BRIDGE
        .with(|slot| slot.borrow().clone())
        .filter(|b| std::ptr::eq(e, b.engine.as_ref()))
        .ok_or_else(|| host("Yoga: inactive guest"))
}

fn error(err: Stop) -> ClrError {
    host(format!("IL2CPP Yoga: {err}"))
}

pub(crate) fn weak(e: &Engine, ptr: u64) -> R<Handle> {
    let bridge = current(e)?;
    let mut m = bridge
        .machine
        .try_borrow_mut()
        .map_err(|_| host("Yoga: guest busy"))?;
    bridge.guest.weak(&mut m, ptr).map_err(error)
}

pub(crate) fn release(e: &Engine, handle: Handle) -> R<()> {
    let bridge = current(e)?;
    let mut m = bridge
        .machine
        .try_borrow_mut()
        .map_err(|_| host("Yoga: guest busy"))?;
    bridge.guest.release(&mut m, handle).map_err(error)
}

pub(crate) fn invoke(
    e: &Engine,
    vm: &mut Runtime,
    owner: Handle,
    name: &str,
    args: &[Value],
    size: usize,
) -> R<Option<Vec<u8>>> {
    let bridge = current(e)?;
    let class = "UnityEngine.Yoga.Native";
    let ty = e.managed_type(vm, class)?;
    let trampoline = vm.find_method(ty.assembly, class, name, args.len() + 2)?;
    let method = bridge
        .metadata
        .guest_method(&trampoline)
        .ok_or_else(|| host(format!("Yoga: missing guest {name}")))?;
    let fields = args
        .iter()
        .map(|v| match v {
            Value::F32(v) => Ok(v.to_le_bytes()),
            Value::I32(v) => Ok(v.to_le_bytes()),
            _ => Err(host("Yoga: invalid callback parameter")),
        })
        .collect::<R<Vec<_>>>()?;
    let guard = bridge.runtime_slot.park(vm).ok_or_else(|| host("Yoga: guest CLR already parked"))?;
    let (raw, keep, output) = {
        let mut m = bridge
            .machine
            .try_borrow_mut()
            .map_err(|_| host("Yoga: guest busy"))?;
        let raw = bridge.guest.target(&mut m, owner).map_err(error)?;
        if raw == 0 {
            return Ok(None);
        }
        let output = m.alloc(size as u64).map_err(error)?;
        let keep = bridge.guest.retain(&mut m, raw).map_err(|err| {
            m.dealloc(output);
            error(err)
        })?;
        (raw, keep, output)
    };
    let ptr = output.to_le_bytes();
    let mut values = vec![InvokeArg::Object(raw)];
    values.extend(fields.iter().map(|b| InvokeArg::Value(b)));
    values.push(InvokeArg::Value(&ptr));
    let outcome = bridge.invoke_guest_reentrant(method, 0, &values);
    drop(guard);
    let mut m = bridge.machine.borrow_mut();
    let result = match outcome {
        Ok(Outcome::Returned(_)) => m.read(output, size).map(Some).map_err(error),
        Ok(Outcome::Threw { class, message }) => {
            Err(host(format!("Yoga.{name}: {class}: {message}")))
        }
        Err(err) => Err(error(err)),
    };
    m.dealloc(output);
    bridge.guest.release(&mut m, keep).map_err(error)?;
    result
}
