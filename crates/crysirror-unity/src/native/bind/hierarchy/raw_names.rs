// SPDX-License-Identifier: MPL-2.0
//! Hierarchy::GetNameRaw returns a borrowed byte span, without the managed
//! UTF-16 allocation used by GetName. Linux 6000.7 0x1aa856e, 0x1aace12.
use super::*;

pub(super) fn install(
    vm: &mut Runtime,
    owner: &TypeHandle,
    node: &TypeHandle,
    trees: &Arc<Mutex<HashMap<usize, Tree>>>,
) {
    use TypeSig::{Bool, ByRef, I, ValueType, Void};
    let asm = owner.assembly;
    for (name, optional) in [
        ("GetNameRaw_Injected", false),
        ("TryGetNameRawInternal_Injected", true),
    ] {
        let mut args = vec![I, ByRef(Box::new(ValueType(node.token)))];
        let mut names = vec!["System.IntPtr", "Unity.Hierarchy.HierarchyNode&"];
        if optional {
            args.push(ByRef(Box::new(Bool)));
            names.push("System.Boolean&");
        }
        names.push("UnityEngine.Bindings.ManagedSpanWrapper&");
        let Ok(method) = vm.find_method(asm, OWNER, name, names.len()) else {
            continue;
        };
        let Ok(def) = vm.assembly(asm).and_then(|a| a.method(method.token)) else {
            continue;
        };
        let Some(sig) = def.signature.params.last().cloned() else {
            continue;
        };
        args.push(sig.clone());
        if def.owner != owner.token
            || !mono6::matches_call(def, &args, &Void)
            || vm.has_any_binding(OWNER, name, names.len(), true)
        {
            continue;
        }
        let Some((_, span)) = managed_utf16::parameter(vm, asm, &sig) else {
            continue;
        };
        if vm.unmanaged_size(&span).ok().flatten() != Some(16) {
            continue;
        }
        let trees = trees.clone();
        let node = node.clone();
        vm.bind(MethodKey::new(OWNER, name, &names, true), move |vm, a| {
            let id = a[0].as_native_int()? as usize;
            let key = Key::read(vm, &node, &a[1])?;
            let mut store = trees.lock().map_err(|_| host("hierarchy lock"))?;
            let tree = store
                .get_mut(&id)
                .ok_or_else(|| host("hierarchy disposed"))?;
            let exists = tree.get(key).is_some();
            if optional {
                put(vm, &a[2], Value::I32(i32::from(exists && key != Key::ROOT)))?;
            } else if !exists {
                return Err(bulk::argument("node"));
            }
            let mut image = [0; 16];
            if exists && key != Key::ROOT {
                let item = tree.edit(key);
                let bytes = item.name.as_bytes();
                if !bytes.is_empty() {
                    let base = match item.raw_name {
                        Some(base) => base,
                        None => {
                            let base = vm.allocate_domain_storage(bytes.len(), 1)?;
                            if let Err(err) = vm.write_native(base, bytes) {
                                vm.release_domain_storage(base)?;
                                return Err(err);
                            }
                            item.raw_name = Some(base);
                            base
                        }
                    };
                    image[..8].copy_from_slice(&(base as u64).to_le_bytes());
                    image[8..12].copy_from_slice(&(bytes.len() as i32).to_le_bytes());
                }
            }
            let output = vm.native_value_from_image(&span, &image)?;
            put(vm, a.last().unwrap(), output)?;
            Ok(None)
        });
    }
}

#[cfg(test)]
pub(super) fn exercise(
    vm: &mut Runtime,
    owner: &TypeHandle,
    tree: crysirror_dotnet::clr::ObjectRef,
    arg: &Value,
    root: &Value,
    label: &str,
) -> anyhow::Result<()> {
    use crysirror_dotnet::clr::value::ManagedByRef;
    let asm = owner.assembly;
    let Ok(get) = vm.find_method(asm, OWNER, "GetNameRaw", 1) else {
        return Ok(());
    };
    let try_get = vm.find_method(asm, OWNER, "TryGetNameRawInternal", 2)?;
    let boolean = vm.signature_type(asm, &TypeSig::Bool, &[], &[])?;
    let slot = vm.box_value(Value::I32(0), &boolean)?.as_object()?;
    let _hold = vm.root(slot)?;
    let flag = Value::ByRef(ManagedByRef::Boxed(slot));
    for (key, ok, expected) in [(arg, 1, label), (root, 0, "")] {
        let span = vm
            .invoke(get.clone(), &[Value::Object(tree), key.clone()])?
            .unwrap();
        assert_eq!(vm.span_image(&span)?, expected.as_bytes());
        let span = vm
            .invoke(
                try_get.clone(),
                &[Value::Object(tree), key.clone(), flag.clone()],
            )?
            .unwrap();
        assert_eq!(deref(vm, &flag)?.as_i32()?, ok);
        assert_eq!(vm.span_image(&span)?, expected.as_bytes());
    }
    Ok(())
}
