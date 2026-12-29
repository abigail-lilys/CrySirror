// SPDX-License-Identifier: MPL-2.0
//! 6000.7 ScriptableProcessorBindings: the realtime side copies caller data,
//! the control side exposes a one-update, processor-specific linked list.
use super::*;

// ProcessorInstance.AvailableData.Element: type hash, payload pointer,
// size, alignment, handle, pad, next. One storage allocation per entry
// makes the lifetime of the payload match its element exactly.
const NODE: usize = 40;
// Internal native payloads, distinct from the managed SeekMessage hash.
pub(super) const SEEK: i64 = 0x0d4493431c8189b0; // 1e10c7f, 1e11430
pub(super) const MISSED: i64 = 0xbb5c5ecaaf7b7a3du64 as i64; // 1e11627
#[derive(Default)]
pub(super) struct Returns {
    incoming: Vec<usize>,
    available: Vec<usize>,
}
impl Returns {
    fn push(&mut self, vm: &mut Runtime, a: &[Value], handle: u32) -> R<()> {
        let data = a[2].as_native_int()? as usize;
        let size =
            usize::try_from(a[3].as_i32()?).map_err(|_| host("negative processor data size"))?;
        let align =
            usize::try_from(a[4].as_i32()?).map_err(|_| host("negative processor alignment"))?;
        let tag = a[5].as_i64()?;
        if size == 0 || !align.is_power_of_two() {
            return Err(host("invalid processor data layout"));
        }
        vm.check_owned_guest_range(data, size)?;
        let payload = vm.read_native(data, size)?;
        self.append(vm, handle, tag, align, &payload)
    }
    pub(super) fn append(
        &mut self,
        vm: &mut Runtime,
        handle: u32,
        tag: i64,
        align: usize,
        payload: &[u8],
    ) -> R<()> {
        let size = payload.len();
        let offset = NODE.next_multiple_of(align);
        let node = vm.allocate_domain_storage(offset + size, align.max(8))?;
        let mut h = [0u8; NODE];
        h[..8].copy_from_slice(&tag.to_le_bytes());
        h[8..16].copy_from_slice(&((node + offset) as u64).to_le_bytes());
        h[16..20].copy_from_slice(&(size as u32).to_le_bytes());
        h[20..24].copy_from_slice(&(align as u32).to_le_bytes());
        h[24..28].copy_from_slice(&handle.to_le_bytes());
        let write = (|| -> R<()> {
            vm.write_native(node, &h)?;
            vm.write_native(node + offset, payload)?;
            if let Some(&last) = self.incoming.last() {
                vm.write_native(last + 32, &(node as u64).to_le_bytes())?;
            }
            Ok(())
        })();
        if let Err(err) = write {
            vm.release_domain_storage(node)?;
            return Err(err);
        }
        self.incoming.push(node);
        Ok(())
    }
    // 1dd06c5 clears the old heads. 1dd0ba0/1dd0bf8 append received
    // elements at the tail, preserving order even with interleaved handles.
    pub(super) fn publish(&mut self, vm: &mut Runtime) -> R<()> {
        while let Some(&node) = self.available.last() {
            vm.release_domain_storage(node)?;
            self.available.pop();
        }
        std::mem::swap(&mut self.available, &mut self.incoming);
        Ok(())
    }
    pub(super) fn release(&mut self, vm: &mut Runtime) -> R<()> {
        self.publish(vm)?;
        self.publish(vm)
    }
}

pub(super) fn install(vm: &mut Runtime, e: &Shared) {
    let engine = e.clone();
    vm.bind_named(
        BIND,
        "AddDataToProcessorHandleInternal_Injected",
        6,
        true,
        move |vm, a| {
            // 1e6ec70 -> 1ddde60 rejects invalid handles with false.
            // The native clip consumes the internal Seek frame pair at
            // 1e11490. Never accept caller-supplied native decoder pointers.
            let mut audio = engine.audio()?;
            let m = manager(&mut audio, a[0].as_native_int()? as usize)?;
            let Ok(idx) = m.processors.check(m.identity, bits(vm, &a[1])?) else {
                return Ok(boolean(false));
            };
            if a[5].as_i64()? != SEEK {
                return Err(host("unsupported AudioClip processor payload type"));
            }
            if a[3].as_i32()? != 8 || a[4].as_i32()? != 4 {
                return Err(host("invalid queued seek layout"));
            }
            let addr = a[2].as_native_int()? as usize;
            vm.check_owned_guest_range(addr, 8)?;
            let payload = vm.read_native(addr, 8)?;
            m.processors.enqueue(
                idx,
                Seek {
                    target: i32::from_le_bytes(payload[..4].try_into().unwrap()),
                    when: i32::from_le_bytes(payload[4..].try_into().unwrap()),
                },
            );
            Ok(boolean(true))
        },
    );
    let engine = e.clone();
    vm.bind_named(
        BIND,
        "ReturnDataFromProcessorInternal_Injected",
        6,
        true,
        move |vm, a| {
            // 1e6e700 -> 1dde200 verifies the current real-time access first.
            let id = bits(vm, &a[1])?;
            let mut audio = engine.audio()?;
            let generator = access(&mut audio, vm, a[0].as_native_int()? as usize, id)?;
            generator.returns.push(vm, a, id)?;
            Ok(None)
        },
    );
    let engine = e.clone();
    vm.bind_named(
        BIND,
        "GetControlDataElementListForProcessorInternal_Injected",
        2,
        true,
        move |vm, a| {
            let mut audio = engine.audio()?;
            let m = manager(&mut audio, a[0].as_native_int()? as usize)?;
            let id = bits(vm, &a[1])?;
            // 1e6e60a-627 also allows the generation just marked for disposal.
            let idx = (id & 0xffff) as usize;
            let ptr = m
                .processors
                .entries
                .get(idx)
                .filter(|slot| {
                    let version = ((id >> 16) & 4095) as u16;
                    id != 0
                        && id >> 28 == m.identity & 15
                        && (slot.generation == version
                            || (slot.retiring && slot.generation == version % 4095 + 1))
                })
                .and_then(|slot| slot.generator.as_ref())
                .and_then(|g| g.returns.available.first())
                .copied()
                .unwrap_or_default();
            Ok(Some(Value::NativeInt(ptr as isize)))
        },
    );
}

#[cfg(test)]
pub(super) fn probe(
    vm: &mut Runtime,
    e: &Shared,
    module: usize,
    rt: usize,
    ptr: &Value,
    handle: &Value,
    manual: &Value,
) -> anyhow::Result<()> {
    use anyhow::Context;
    use crysirror_dotnet::clr::value::ManagedByRef;
    const MANUAL: &str = "UnityEngine.Audio.ControlContext+Manual";
    let burst = "Unity.Burst.BurstRuntime";
    let assembly = e.managed_type(vm, burst)?.assembly;
    let int = vm.builtin("System.Int32");
    let mut hash = vm.find_method(assembly, burst, "GetHashCode64", 0)?;
    hash.method_args = vec![int.clone()].into();
    let tag = vm.invoke(hash, &[])?.unwrap().as_i64()?;
    let addr = vm.allocate_domain_storage(8, 8)?;
    let reference = |address, element| {
        Value::ByRef(ManagedByRef::Native {
            address,
            element: Arc::new(element),
            read_only: false,
        })
    };
    let access = reference(
        rt,
        vm.find_type(module, "UnityEngine.Audio.RealtimeAccess")?,
    );
    let send = |vm: &mut Runtime, align: i32| {
        vm.invoke_static(
            module,
            BIND,
            "ReturnDataFromProcessor",
            &[
                access.clone(),
                handle.clone(),
                Value::NativeInt(addr as isize),
                Value::I32(4),
                Value::I32(align),
                Value::I64(tag),
            ],
        )
    };
    let list = |vm: &mut Runtime| -> R<usize> {
        Ok(vm
            .invoke_static(
                module,
                BIND,
                "GetAvailableDataForControl",
                &[ptr.clone(), handle.clone()],
            )?
            .unwrap()
            .as_native_int()? as usize)
    };
    let values = [-13i32, 0x11223344];
    assert!(send(vm, 3).is_err());
    for v in values {
        vm.write_native(addr, &v.to_le_bytes())?;
        send(vm, 4).context("RealtimeAccess.ReturnDataFromProcessor")?;
    }
    vm.write_native(addr, &[0; 8])?;
    assert_eq!(list(vm)?, 0);
    let empty = vm.default_value(&vm.find_type(module, "UnityEngine.Audio.ChannelBuffer")?)?;
    vm.invoke(
        vm.find_method(module, MANUAL, "EndMix", 1)?,
        &[manual.clone(), empty],
    )?;
    assert!(send(vm, 4).is_err());
    assert_eq!(list(vm)?, 0);
    let update = vm.find_method(module, MANUAL, "Update", 0)?;
    vm.invoke(update.clone(), std::slice::from_ref(manual))?;
    let first = list(vm)?;
    assert_ne!(first, 0);
    let element = "UnityEngine.Audio.ProcessorInstance+AvailableData+Element";
    let ty = vm.find_type(module, element)?;
    let mut read = vm.find_method(module, element, "TryGetData", 1)?;
    read.method_args = vec![int.clone()].into();
    let mut node = first;
    for value in values {
        // AvailableData.get_Current performs ldobj and returns a copy of
        // the node. Do not fabricate a byref to unvalidated native storage.
        let image = vm.read_native(node, NODE)?;
        let elm = vm.native_value_from_image(&ty, &image)?;
        let out = ManagedByRef::Boxed(vm.box_value(Value::I32(0), &int)?.as_object()?);
        let dest = Value::ByRef(out.clone());
        assert_eq!(
            vm.invoke(read.clone(), &[elm.clone(), dest])
                .context("Element.TryGetData<int>")?,
            Some(Value::I32(1))
        );
        assert_eq!(vm.read_byref(&out)?, Value::I32(value));
        node = vm
            .invoke(vm.find_method(module, element, "Next", 0)?, &[elm])?
            .unwrap()
            .as_native_int()? as usize;
    }
    assert_eq!(node, 0);
    assert_eq!(list(vm)?, first);
    vm.invoke(update, std::slice::from_ref(manual))?;
    assert_eq!(list(vm)?, 0);
    assert_eq!(vm.domain_storage_length(first), None);
    vm.release_domain_storage(addr)?;
    Ok(())
}
