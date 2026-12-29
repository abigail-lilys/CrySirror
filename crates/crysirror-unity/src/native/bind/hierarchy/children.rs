// SPDX-License-Identifier: MPL-2.0
//! Hierarchy::EnumerateChildrenPtr (Linux 6000.7 0x1a9daf0) returns a
//! pointer to the compact child list. The enumeration wrapper captures the
//! hierarchy version and validates it on access, before reading any key.
use super::*;
const HEADER: &str = "Unity.Hierarchy.HierarchyNodeChildrenAlloc";

// Sampled 6000.0–2 read Reserved[0] at 20. Later modules use ControlBit
// at 16 and store the number of holes at 20. Read the original declaration.
pub(super) fn flag_offset(vm: &mut Runtime, asm: usize, split_owner: bool) -> Option<usize> {
    let ty = vm.find_type(asm, HEADER).ok()?;
    for field in vm.instance_fields(&ty).ok()? {
        let name = vm
            .assembly(asm)
            .ok()?
            .field(field.token)
            .ok()?
            .name
            .as_str();
        let expected = match name {
            "ControlBit" => 16,
            // 2023.2 reads Reserved[0] immediately after Capacity.
            "Reserved" if split_owner => 16,
            "Reserved" => 20,
            _ => continue,
        };
        return vm
            .field_native_offset(&field)
            .ok()
            .flatten()
            .filter(|offset| *offset == expected);
    }
    None
}

impl Node {
    // Linux 6000.7 1ab1530, 1aa6507 and 1a9b090. The compact array
    // stores four inline keys, then grows by powers of two. Track this
    // separately from the allocator-dependent capacity of Vec.
    pub(super) fn capacity(&self) -> usize {
        self.child_capacity.max(4)
    }
    pub(super) fn append_child(&mut self, key: Key) {
        self.children.push(key);
        self.note_growth();
    }
    pub(super) fn note_growth(&mut self) {
        self.child_capacity = self.capacity().max(self.children.len().next_power_of_two());
    }
    pub(super) fn reserve_children(&mut self, vm: &mut Runtime, cap: usize) -> R<()> {
        if cap <= self.capacity() {
            return Ok(());
        }
        let rounded = cap.next_power_of_two();
        if rounded > crate::MAX_OBJECTS {
            return Err(host("hierarchy child capacity"));
        }
        self.children
            .try_reserve(rounded.saturating_sub(self.children.len()))
            .map_err(|_| host("hierarchy child capacity"))?;
        if let Some((_, addr)) = self.child_storage.take() {
            vm.release_domain_storage(addr)?;
        }
        self.child_capacity = rounded;
        Ok(())
    }

    pub(super) fn children_ptr(&mut self, vm: &mut Runtime, version: i32, flag: usize) -> R<Value> {
        if let Some((rev, addr)) = self.child_storage {
            if rev == version {
                return Ok(Value::NativeInt(addr as isize));
            }
            vm.release_domain_storage(addr)?;
            self.child_storage = None;
        }
        let count = self.children.len();
        let inline = self.capacity() == 4;
        let mut image = vec![0; 32 + if inline { 0 } else { self.capacity() * 8 }];
        let base = vm.allocate_domain_storage(image.len(), 8)?;
        let keys = if inline {
            &mut image[..]
        } else {
            image[..8].copy_from_slice(&((base + 32) as u64).to_le_bytes());
            image[8..12].copy_from_slice(&(count as i32).to_le_bytes());
            image[12..16].copy_from_slice(&(self.capacity() as i32).to_le_bytes());
            image[flag..flag + 4].copy_from_slice(&i32::MIN.to_le_bytes());
            &mut image[32..]
        };
        for (key, out) in self.children.iter().zip(keys.chunks_exact_mut(8)) {
            out.copy_from_slice(&key.bytes());
        }
        if let Err(err) = vm.write_native(base, &image) {
            vm.release_domain_storage(base)?;
            return Err(err);
        }
        self.child_storage = Some((version, base));
        Ok(Value::NativeInt(base as isize))
    }
}

#[cfg(test)]
pub(super) fn exercise(
    vm: &mut Runtime,
    owner: &TypeHandle,
    tree: crysirror_dotnet::clr::ObjectRef,
    parent: &Value,
) -> anyhow::Result<()> {
    use crysirror_dotnet::clr::value::ManagedByRef;
    let asm = owner.assembly;
    let ty = vm.find_type(asm, "Unity.Hierarchy.HierarchyNodeChildren")?;
    let node = vm.find_type(asm, NODE)?;
    let enumerate = vm.find_method(asm, OWNER, "EnumerateChildren", 1)?;
    let add = vm.find_method(asm, OWNER, "Add", 1)?;
    let remove = vm.find_method(asm, OWNER, "RemoveChildren", 1)?;
    let count = vm.find_method(asm, "Unity.Hierarchy.HierarchyNodeChildren", "get_Count", 0)?;
    let item = vm.find_method(asm, "Unity.Hierarchy.HierarchyNodeChildren", "get_Item", 1)?;
    let args = [Value::Object(tree), parent.clone()];
    let mut expected = Vec::new();
    for n in 0..=6 {
        let list = vm.invoke(enumerate.clone(), &args)?.unwrap();
        let id = vm.box_value(list, &ty)?.as_object()?;
        let _hold = vm.root(id)?;
        let receiver = Value::ByRef(ManagedByRef::Boxed(id));
        assert_eq!(
            vm.invoke(count.clone(), &[receiver.clone()])?,
            Some(Value::I32(n))
        );
        for (i, key) in expected.iter().enumerate() {
            let v = vm
                .invoke(item.clone(), &[receiver.clone(), Value::I32(i as i32)])?
                .unwrap();
            assert_eq!(Key::read(vm, &node, &v)?, *key);
        }
        if n < 6 {
            let added = vm.invoke(add.clone(), &args)?.unwrap();
            expected.push(Key::read(vm, &node, &added)?);
            if n > 0 {
                let err = vm
                    .invoke(item.clone(), &[receiver, Value::I32(0)])
                    .unwrap_err();
                assert!(
                    err.to_string().contains("InvalidOperationException"),
                    "{err}"
                );
            }
        }
    }
    vm.invoke(remove, &args)?;
    Ok(())
}
