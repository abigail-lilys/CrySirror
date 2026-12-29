// SPDX-License-Identifier: MPL-2.0
//! A CullingGroup keeps its original array and may change delegates at any time.
//! Re-read both from guest memory before evaluating the active range.
use super::*;

pub(crate) fn refresh_culling(
    e: &crate::native::Engine,
    vm: &mut Runtime,
    spheres: ObjectRef,
    managed: Option<ObjectRef>,
    count: usize,
) -> crate::native::R<()> {
    let Some(bridge) = ACTIVE_BRIDGE.with(|slot| slot.borrow().clone()) else {
        return Ok(());
    };
    if !std::ptr::eq(e, bridge.engine.as_ref()) {
        return Ok(());
    }
    let Some(array_handle) = bridge.managed.borrow().handle(spheres) else {
        return Ok(());
    };
    let mut get = || -> Res<()> {
        let mut m = bridge
            .machine
            .try_borrow_mut()
            .map_err(|_| Stop::Error("CullingGroup machine in use".into()))?;
        let guest = &bridge.guest;
        let ptr = guest.target(&mut m, array_handle)?;
        let (data, len, stride) = guest.array(&mut m, ptr)?;
        let ObjectData::Array {
            element_type,
            elements,
            ..
        } = clr(vm.heap.get(spheres))?
        else {
            return Err(Stop::Error("CullingGroup array expected".into()));
        };
        let ty = element_type.clone();
        let n = count.min(elements.len());
        if len != elements.len() as u64 || stride != 16 || clr(vm.unmanaged_size(&ty))? != Some(16)
        {
            return Err(Stop::Error("BoundingSphere array layout mismatch".into()));
        }
        if n > 0 {
            let bytes = m.read(data, n * 16)?;
            for (index, image) in bytes.chunks_exact(16).enumerate() {
                let v = clr(vm.native_value_from_image(&ty, image))?;
                clr(vm.write_byref(
                    &ManagedByRef::ArrayElement {
                        array: spheres,
                        index,
                    },
                    v,
                ))?;
            }
        }
        if let Some(obj) = managed {
            let handle = bridge.managed.borrow().handle(obj);
            if let Some(h) = handle {
                let raw = guest.target(&mut m, h)?;
                let class = guest.class_of(&mut m, raw)?;
                let off = guest.field_offset(&mut m, class, "m_OnStateChanged")?;
                let ptr = m.r64(raw + off)?;
                let callback = bridge.managed_reference(&mut m, vm, ptr)?;
                clr(vm.set_field(obj, "m_OnStateChanged", callback))?;
            }
        }
        Ok(())
    };
    get().map_err(|err| ClrError::Host(format!("IL2CPP CullingGroup: {err}")))
}
