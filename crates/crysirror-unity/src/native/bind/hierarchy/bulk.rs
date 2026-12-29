// SPDX-License-Identifier: MPL-2.0
//! HierarchyCoreModule bulk operations. Linux 6000.7 AddNodeSpan calls
//! 0x1a9b8f0. GetNodeChildrenSpan (0x1aabb50) compacts before copying the
//! shorter of the child list and destination. ExistsSpan (0x1aacd1e)
//! stores a byte for every node and ANDs the results without short circuit.
use super::*;
use crate::native::bind::{extras::get_field, mesh::ArrayCapsule};
use crysirror_dotnet::clr::Error;

pub(super) fn span(
    vm: &Runtime,
    arg: &Value,
    wrapper: &TypeHandle,
    stride: usize,
) -> R<(usize, usize)> {
    let value = managed_utf16::typed_referenced_value(vm, arg, wrapper)?;
    let address = get_field(vm, &value, "begin")?.as_native_int()? as usize;
    let len = get_field(vm, &value, "length")?.as_i32()? as usize;
    if len > crate::MAX_OBJECTS {
        return Err(host("Hierarchy span length"));
    }
    if len != 0 {
        vm.check_guest_range(address, len * stride)?;
    }
    Ok((address, len))
}

pub(super) fn argument(message: &str) -> Error {
    Error::Managed {
        type_name: "System.ArgumentException".into(),
        message: message.into(),
        stack_trace: vec![],
    }
}

pub(super) fn install(
    vm: &mut Runtime,
    owner: &TypeHandle,
    node: &TypeHandle,
    trees: &Arc<Mutex<HashMap<usize, Tree>>>,
    arrays: Option<&ArrayCapsule>,
) {
    use TypeSig::{Bool, ByRef, I, I4, ValueType, Void};
    let asm = owner.assembly;
    let n = ByRef(Box::new(ValueType(node.token)));
    const SPAN: &str = "UnityEngine.Bindings.ManagedSpanWrapper&";
    const ARR: &str = "UnityEngine.Bindings.BlittableArrayWrapper&";
    for (name, ret) in [
        ("AddNodeSpan_Injected", Void),
        ("GetNodeChildrenSpan_Injected", I4),
        ("ExistsSpan_Injected", Bool),
        ("GetChildren_Injected", Void),
    ] {
        let Ok(method) = vm.find_method(asm, OWNER, name, 3) else {
            continue;
        };
        let Ok(def) = vm.assembly(asm).and_then(|a| a.method(method.token)) else {
            continue;
        };
        let Some(sig) = def.signature.params.get(2).cloned() else {
            continue;
        };
        let exists = name == "ExistsSpan_Injected";
        let array = name == "GetChildren_Injected";
        if def.owner != owner.token
            || !mono6::matches_call(
                def,
                &[I, if exists { sig.clone() } else { n.clone() }, sig.clone()],
                &ret,
            )
            || vm.has_any_binding(OWNER, name, 3, true)
        {
            continue;
        }
        let wrapper = if array {
            let Some(arrays) = arrays else { continue };
            let ByRef(inner) = &sig else { continue };
            if vm.signature_type(asm, inner, &[], &[]).ok().as_ref() != Some(&arrays.ty) {
                continue;
            }
            arrays.ty.clone()
        } else {
            let Some((_, wrapper)) = managed_utf16::parameter(vm, asm, &sig) else {
                continue;
            };
            wrapper
        };
        let arrays = arrays.cloned();
        let trees = trees.clone();
        let node = node.clone();
        let params = [
            "System.IntPtr",
            if exists {
                SPAN
            } else {
                "Unity.Hierarchy.HierarchyNode&"
            },
            if array { ARR } else { SPAN },
        ];
        vm.bind(MethodKey::new(OWNER, name, &params, true), move |vm, a| {
            let id = a[0].as_native_int()? as usize;
            let mut store = trees.lock().map_err(|_| host("hierarchy lock"))?;
            let tree = store
                .get_mut(&id)
                .ok_or_else(|| host("hierarchy disposed"))?;
            if exists {
                let (from, count) = span(vm, &a[1], &wrapper, 8)?;
                let (to, len) = span(vm, &a[2], &wrapper, 1)?;
                if count != len {
                    return Err(argument("nodes and results must have the same length"));
                }
                let mut flags = Vec::with_capacity(len);
                if count != 0 {
                    for row in vm.read_native(from, count * 8)?.chunks_exact(8) {
                        let id = i32::from_le_bytes(row[..4].try_into().unwrap());
                        let generation = i32::from_le_bytes(row[4..].try_into().unwrap());
                        flags.push(u8::from(tree.get(Key { id, generation }).is_some()));
                    }
                    vm.write_native(to, &flags)?;
                }
                return Ok(Some(Value::I32(i32::from(!flags.contains(&0)))));
            }
            let key = Key::read(vm, &node, &a[1])?;
            if key == Key::default() {
                return Err(argument("node"));
            }
            tree.require(key)?;
            if array {
                let words: Vec<_> = tree
                    .require(key)?
                    .children
                    .iter()
                    .flat_map(|k| [k.id, k.generation])
                    .collect();
                arrays.as_ref().unwrap().write_words(vm, &a[2], 2, &words)?;
                return Ok(None);
            }
            let (ptr, count) = span(vm, &a[2], &wrapper, 8)?;
            if name == "AddNodeSpan_Injected" {
                if tree.count() + count >= i32::MAX as usize {
                    return Err(host("hierarchy node ID limit"));
                }
                let mut data = Vec::with_capacity(count * 8);
                for _ in 0..count {
                    data.extend(tree.add(key)?.bytes());
                }
                if count != 0 {
                    vm.write_native(ptr, &data)?;
                }
                Ok(None)
            } else {
                let batch: Vec<_> = tree
                    .require(key)?
                    .children
                    .iter()
                    .take(count)
                    .flat_map(|k| k.bytes())
                    .collect();
                if !batch.is_empty() {
                    vm.write_native(ptr, &batch)?;
                }
                Ok(Some(Value::I32((batch.len() / 8) as i32)))
            }
        });
    }
}

#[cfg(test)]
pub(super) fn exercise(
    vm: &mut Runtime,
    ty: &TypeHandle,
    obj: crysirror_dotnet::clr::ObjectRef,
    root: &Value,
    node: &TypeHandle,
) -> anyhow::Result<()> {
    use crysirror_dotnet::clr::{MethodHandle, value::ManagedByRef};
    let asm = ty.assembly;
    let a = vm.assembly(asm)?;
    let token = *a
        .type_def(ty.token)?
        .methods
        .iter()
        .find(|t| {
            a.method(**t)
                .is_ok_and(|m| m.name == "Add" && m.signature.params.get(1) == Some(&TypeSig::I4))
        })
        .unwrap();
    let list = vm
        .invoke(
            MethodHandle::new(asm, token),
            &[Value::Object(obj), root.clone(), Value::I32(5)],
        )?
        .unwrap();
    let _hold = vm.root(list.as_object()?)?;
    let keys = vm.array_values(&list)?;
    assert_eq!(keys.len(), 5);
    let getter = vm.find_method(asm, OWNER, "GetChildren", 1)?;
    let returned = vm
        .invoke(getter, &[Value::Object(obj), root.clone()])?
        .unwrap();
    assert_eq!(vm.array_values(&returned)?, keys);

    let get = vm.find_method(asm, OWNER, "GetNodeChildrenSpan_Injected", 3)?;
    let sig = vm.assembly(asm)?.method(get.token)?.signature.params[2].clone();
    let (_, wrapper) = managed_utf16::parameter(vm, asm, &sig).unwrap();
    let buffer = vm.allocate_domain_storage(64, 8)?;
    vm.write_native(buffer, &[0xaa; 64])?;
    let make = |vm: &mut Runtime, at: usize, count: i32| -> R<Value> {
        let v = vm.default_value(&wrapper)?;
        let reference = Value::ByRef(ManagedByRef::Boxed(vm.box_value(v, &wrapper)?.as_object()?));
        crate::native::bind::extras::put_fields(
            vm,
            &reference,
            &[
                ("begin", Value::NativeInt(at as isize)),
                ("length", Value::I32(count)),
            ],
        )?;
        Ok(reference)
    };
    let ptr = vm.get_field(obj, "m_Ptr")?;
    let dst = make(vm, buffer, 3)?;
    let _d = vm.root(match &dst {
        Value::ByRef(ManagedByRef::Boxed(o)) => *o,
        _ => unreachable!(),
    })?;
    assert_eq!(
        vm.invoke(get.clone(), &[ptr.clone(), root.clone(), dst.clone()])?,
        Some(Value::I32(3))
    );
    let mut expected = Vec::new();
    for k in &keys[..3] {
        expected.extend(Key::read(vm, node, k)?.bytes());
    }
    assert_eq!(vm.read_native(buffer, 24)?, expected);
    assert_eq!(vm.read_native(buffer + 24, 8)?, [0xaa; 8]);
    let empty = make(vm, 0, 0)?;
    assert_eq!(
        vm.invoke(get, &[ptr.clone(), root.clone(), empty])?,
        Some(Value::I32(0))
    );
    if let Ok(single) = vm.find_method(asm, OWNER, "SetNodeParentAt", 3) {
        let boxed = vm.box_value(keys[4].clone(), node)?.as_object()?;
        let _k = vm.root(boxed)?;
        let last = Value::ByRef(ManagedByRef::Boxed(boxed));
        let check = |vm: &mut Runtime, parent: &Value, order: &[usize]| -> anyhow::Result<()> {
            let get = vm.find_method(asm, OWNER, "GetChildren", 1)?;
            let arr = vm
                .invoke(get, &[Value::Object(obj), parent.clone()])?
                .unwrap();
            assert_eq!(
                vm.array_values(&arr)?,
                order.iter().map(|&i| keys[i].clone()).collect::<Vec<_>>()
            );
            Ok(())
        };
        let mut inputs = [
            Value::Object(obj),
            last.clone(),
            root.clone(),
            Value::I32(1),
        ];
        vm.invoke(single.clone(), &inputs)?;
        check(vm, root, &[0, 4, 1, 2, 3])?;
        inputs[3] = Value::I32(5);
        assert!(vm.invoke(single.clone(), &inputs).is_err());
        check(vm, root, &[0, 4, 1, 2, 3])?;
        inputs[3] = Value::I32(4);
        vm.invoke(single.clone(), &inputs)?;
        if let Ok(multi) = vm.find_method(asm, OWNER, "SetNodesParentAt_Injected", 4) {
            vm.invoke(
                multi.clone(),
                &[ptr.clone(), dst.clone(), last.clone(), Value::I32(0)],
            )?;
            check(vm, root, &[3, 4])?;
            check(vm, &last, &[0, 1, 2])?;
            vm.invoke(
                multi,
                &[ptr.clone(), dst.clone(), root.clone(), Value::I32(0)],
            )?;
        }
        check(vm, root, &[0, 1, 2, 3, 4])?;
    }
    if let Ok(exists) = vm.find_method(asm, OWNER, "ExistsSpan_Injected", 3) {
        let result = make(vm, buffer + 32, 3)?;
        let args = [ptr.clone(), dst.clone(), result];
        assert_eq!(vm.invoke(exists.clone(), &args)?, Some(Value::I32(1)));
        assert_eq!(vm.read_native(buffer + 32, 4)?, [1, 1, 1, 0xaa]);
        let k = vm.box_value(keys[1].clone(), node)?.as_object()?;
        let remove = vm.find_method(asm, OWNER, "Remove", 1)?;
        vm.invoke(
            remove,
            &[Value::Object(obj), Value::ByRef(ManagedByRef::Boxed(k))],
        )?;
        let add = vm.find_method(asm, OWNER, "Add", 1)?;
        vm.invoke(add, &[Value::Object(obj), root.clone()])?;
        assert_eq!(vm.invoke(exists.clone(), &args)?, Some(Value::I32(0)));
        assert_eq!(vm.read_native(buffer + 32, 4)?, [1, 0, 1, 0xaa]);
        let short = make(vm, buffer + 32, 2)?;
        assert!(vm.invoke(exists, &[ptr, dst, short]).is_err());
        assert_eq!(vm.read_native(buffer + 32, 4)?, [1, 0, 1, 0xaa]);
    }
    vm.release_domain_storage(buffer)?;
    Ok(())
}
