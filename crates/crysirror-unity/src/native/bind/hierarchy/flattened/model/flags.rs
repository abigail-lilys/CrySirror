// SPDX-License-Identifier: MPL-2.0
//! Hierarchy view selections. 6000.7 Linux 1ab8950 / 1ab8aa0 enumerate
//! the full snapshot, translating matching keys to *visible* indices.
//! 1ab76d0 counts valid input occurrences, not just changed nodes.
use super::super::super::bulk;
use super::*;

impl Model {
    pub(super) fn matching<'a>(
        &'a self,
        name: &'a str,
        mask: i32,
    ) -> impl DoubleEndedIterator<Item = Key> + 'a {
        self.output
            .iter()
            .flat_map(|p| p.source.rows.iter())
            .map(|r| r.node)
            .filter(move |&k| k != Key::ROOT && self.matches(name, k, mask))
    }
    pub(super) fn fetch(
        &self,
        vm: &mut Runtime,
        name: &str,
        a: &[Value],
        wrapper: Option<&TypeHandle>,
    ) -> R<i32> {
        let mut matching = self.matching(name, a[1].as_i32()?);
        let index = |k| self.positions("IndexOf_Injected", k);
        if name.starts_with("GetFirst") {
            return matching.next().map_or(Ok(-1), index);
        }
        if name.starts_with("GetLast") {
            return matching.next_back().map_or(Ok(-1), index);
        }
        let nodes = name.starts_with("GetNodes");
        let stride = if nodes { 8 } else { 4 };
        let (dst, len) = bulk::span(
            vm,
            &a[2],
            wrapper.ok_or_else(|| host("hierarchy result span"))?,
            stride,
        )?;
        let mut bytes = Vec::new();
        for k in matching.take(len) {
            if nodes {
                bytes.extend(k.bytes());
            } else {
                bytes.extend(index(k)?.to_le_bytes());
            }
        }
        if !bytes.is_empty() {
            vm.write_native(dst, &bytes)?;
        }
        Ok((bytes.len() / stride) as i32)
    }
    fn apply_flags(&mut self, name: &str, key: Key, mask: i32, direction: Option<i32>) -> R<bool> {
        self.valid(key)?;
        let Some(direction) = direction else {
            return Ok(self.edit(name, key, mask));
        };
        let snapshot = self.current()?.source.clone();
        let mut i = *snapshot.indices.get(&key).ok_or_else(|| argument("node"))?;
        let mut changed = false;
        match direction {
            0 => {
                while i != 0 {
                    changed |= self.edit(name, snapshot.rows[i].node, mask);
                    i = snapshot.rows[i].parent as usize;
                }
            }
            1 => {
                for r in &snapshot.rows[i..snapshot.rows[i].next] {
                    changed |= self.edit(name, r.node, mask);
                }
            }
            _ => return Err(argument("direction")),
        }
        Ok(changed)
    }

    pub(super) fn modify(
        &mut self,
        vm: &mut Runtime,
        name: &str,
        a: &[Value],
        node: &TypeHandle,
        wrapper: Option<&TypeHandle>,
    ) -> R<(Option<Value>, i32)> {
        let all = a.len() == 2;
        let mask = a[if all { 1 } else { 2 }].as_i32()?;
        let direction = if name.contains("Recursive") {
            Some(a[3].as_i32()?)
        } else if a.len() == 4 && a[3].as_i32()? != 0 {
            Some(1)
        } else {
            None
        };
        let mut changed = false;
        let mut result = None;
        if all {
            if let Some(s) = self.output.as_ref().map(|p| p.source.clone()) {
                for r in &s.rows {
                    changed |= self.edit(name, r.node, mask);
                }
            }
        } else if name.ends_with("Nodes_Injected") || name.ends_with("Indices_Injected") {
            let is_index = name.ends_with("Indices_Injected");
            let stride = if is_index { 4 } else { 8 };
            let (ptr, len) = bulk::span(
                vm,
                &a[1],
                wrapper.ok_or_else(|| host("hierarchy input span"))?,
                stride,
            )?;
            let mut accepted = 0;
            if len != 0 {
                let bytes = vm.read_native(ptr, stride * len)?;
                for item in bytes.chunks_exact(stride) {
                    let key = if is_index {
                        let i = i32::from_le_bytes(item.try_into().unwrap()) as usize;
                        let p = self.current()?;
                        let Some(&row) = p.visible.get(i) else {
                            continue;
                        };
                        p.source.rows[row].node
                    } else {
                        Key {
                            id: i32::from_le_bytes(item[..4].try_into().unwrap()),
                            generation: i32::from_le_bytes(item[4..].try_into().unwrap()),
                        }
                    };
                    if self.valid(key).is_err() {
                        continue;
                    }
                    changed |= self.apply_flags(name, key, mask, direction)?;
                    accepted += 1;
                }
            }
            if direction.is_none() {
                result = Some(Value::I32(accepted));
            }
        } else {
            let k = Key::read(vm, node, &a[1])?;
            changed = self.apply_flags(name, k, mask, direction)?;
        }
        let event = if changed { self.notify(mask) } else { 0 };
        Ok((result, event))
    }
}

#[cfg(test)]
pub(super) fn exercise(
    vm: &mut Runtime,
    ty: &TypeHandle,
    obj: crysirror_dotnet::clr::ObjectRef,
    child: &Value,
    grand: &Value,
) -> anyhow::Result<()> {
    use crate::native::bind::extras::put_fields;
    use crysirror_dotnet::clr::value::ManagedByRef;
    let asm = ty.assembly;
    let m = vm.find_method(asm, MODEL, "SetFlagsIndices_Injected", 3)?;
    let sig = vm.assembly(asm)?.method(m.token)?.signature.params[1].clone();
    let (_, wrapper) = managed_utf16::parameter(vm, asm, &sig).unwrap();
    let value = vm.default_value(&wrapper)?;
    let boxed = vm.box_value(value, &wrapper)?.as_object()?;
    let _held = vm.root(boxed)?;
    let span = Value::ByRef(ManagedByRef::Boxed(boxed));
    let ptr = vm.get_field(obj, "m_Ptr")?;
    let data = vm.allocate_domain_storage(32, 8)?;
    let length = |vm: &mut Runtime, n| {
        put_fields(
            vm,
            &span,
            &[
                ("begin", Value::NativeInt(data as isize)),
                ("length", Value::I32(n)),
            ],
        )
    };
    let run = |vm: &mut Runtime, n: &str, a: &[Value]| {
        let method = vm.find_method(asm, MODEL, n, a.len() + 1)?;
        let all = std::iter::once(ptr.clone())
            .chain(a.iter().cloned())
            .collect::<Vec<_>>();
        vm.invoke(method, &all)
    };
    length(vm, 4)?;
    let bytes: Vec<_> = [0i32, 1, 1, -1]
        .into_iter()
        .flat_map(i32::to_le_bytes)
        .collect();
    vm.write_native(data, &bytes)?;
    let mask = Value::I32(2);
    // Two writes to the same index both count, an invalid index does not.
    assert_eq!(
        run(
            vm,
            "SetFlagsIndices_Injected",
            &[span.clone(), mask.clone()]
        )?,
        Some(Value::I32(3))
    );
    let old = vm
        .find_method(asm, MODEL, "HasAllFlagsCount_Injected", 2)
        .is_ok();
    let flags = if old { "AllFlags" } else { "Flags" };
    let count = format!("Has{flags}Count_Injected");
    assert_eq!(run(vm, &count, &[mask.clone()])?, Some(Value::I32(2)));
    // Linux 2023.2 HasFlagsCount (0x11aeb84) counts (bits & mask) != 0.
    // The first node has 3, the second only 2. Later all-bit calls count one.
    let either = vm
        .find_method(asm, MODEL, "Internal_Create_Injected", 2)
        .is_ok();
    assert_eq!(
        run(vm, &count, &[Value::I32(3)])?,
        Some(Value::I32(if either { 2 } else { 1 }))
    );
    length(vm, 1)?;
    vm.fill_guest_memory(data, 0x55, 32)?;
    assert_eq!(
        run(
            vm,
            &format!("GetNodesWith{flags}Span_Injected"),
            &[mask.clone(), span.clone()]
        )?,
        Some(Value::I32(1))
    );
    let node = vm.find_type(asm, NODE)?;
    assert_eq!(
        vm.read_native(data, 8)?,
        Key::read(vm, &node, child)?.bytes()
    );
    assert_eq!(vm.read_native(data + 8, 8)?, [0x55; 8]);
    let mut collapse = vec![child.clone(), Value::I32(EXPANDED)];
    if vm
        .find_method(asm, MODEL, "ClearFlagsNode_Injected", 4)
        .is_ok()
    {
        collapse.push(Value::I32(0));
    }
    run(vm, "ClearFlagsNode_Injected", &collapse)?;
    run(vm, "Update_Injected", &[])?;
    length(vm, 3)?;
    assert_eq!(
        run(
            vm,
            &format!("GetIndicesWith{flags}Span_Injected"),
            &[mask.clone(), span.clone()]
        )?,
        Some(Value::I32(2))
    );
    assert_eq!(vm.read_native(data, 8)?, [0, 0, 0, 0, 255, 255, 255, 255]);
    run(vm, "ClearFlagsAll_Injected", &[mask.clone()])?;
    if vm
        .find_method(asm, MODEL, "SetFlagsRecursiveNode_Injected", 4)
        .is_ok()
    {
        run(
            vm,
            "SetFlagsRecursiveNode_Injected",
            &[grand.clone(), mask.clone(), Value::I32(0)],
        )?;
        assert_eq!(run(vm, &count, &[mask.clone()])?, Some(Value::I32(2)));
        run(
            vm,
            "ToggleFlagsRecursiveNode_Injected",
            &[child.clone(), mask.clone(), Value::I32(1)],
        )?;
        assert_eq!(run(vm, &count, &[mask])?, Some(Value::I32(0)));
    }
    vm.release_domain_storage(data)?;
    Ok(())
}
