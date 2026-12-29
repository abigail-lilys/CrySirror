// SPDX-License-Identifier: MPL-2.0
//! Linux 6000.7 HierarchyNodeTypeHandlerBase. The original static Invoke*
//! methods perform the managed virtual dispatch. Native defaults only apply
//! when that particular overload is not overridden.
use super::*;
use crysirror_dotnet::clr::value::ManagedByRef;

pub(in crate::native::bind::hierarchy) fn stage(
    vm: &mut Runtime,
    asm: usize,
    handlers: &[Handler],
    begin: bool,
) -> R<()> {
    let name = if begin {
        "InvokeUpdateBegin"
    } else {
        "InvokeUpdateEnd"
    };
    for handler in handlers {
        callback(vm, asm, name, &[Value::NativeInt(handler.handle)])?;
    }
    Ok(())
}

fn overrides(vm: &mut Runtime, asm: usize, h: Handler, name: &str, n: usize) -> R<bool> {
    let obj = object(vm, h.handle)?;
    let base = vm.find_method(asm, BASE, name, n)?;
    Ok(vm.virtual_method(base.clone(), &obj)? != base)
}

fn boxed(vm: &mut Runtime, ty: &TypeHandle, value: Value) -> R<ManagedByRef> {
    Ok(ManagedByRef::Boxed(vm.box_value(value, ty)?.as_object()?))
}

// 1aa8ea0/1aa9080 walk the registered handler table, not the world object
// store. Null short-circuits. A direct call on a handler has no such walk.
fn scalar(
    vm: &mut Runtime,
    asm: usize,
    hs: &[Handler],
    tree: bool,
    node: &TypeHandle,
    entity: &TypeHandle,
    to_node: bool,
    a: &[Value],
) -> R<Option<Value>> {
    let (input, output, name) = if to_node {
        (entity, node, "GetNodeFromEntityId")
    } else {
        (node, entity, "GetEntityIdFromNode")
    };
    let v = deref(vm, &a[1])?;
    let zero = vm.native_value_from_image(output, &[0; 8])?;
    if !tree || vm.native_value_image(input, &v)? != [0; 8] {
        for &h in hs {
            if !overrides(vm, asm, h, name, 1)? {
                continue;
            }
            let arg = boxed(vm, input, v.clone())?;
            let _arg = if let ManagedByRef::Boxed(obj) = &arg {
                Some(vm.root(*obj)?)
            } else {
                None
            };
            let result = boxed(vm, output, zero.clone())?;
            callback(
                vm,
                asm,
                &format!("Invoke{name}"),
                &[
                    Value::NativeInt(h.handle),
                    Value::ByRef(arg),
                    Value::ByRef(result.clone()),
                ],
            )?;
            let out = vm.read_byref(&result)?;
            if vm.native_value_image(output, &out)? != [0; 8] {
                put(vm, &a[2], out)?;
                return Ok(None);
            }
        }
    }
    put(vm, &a[2], zero)?;
    Ok(None)
}

// 1aa8f40 / 1aa9110 clear the hierarchy destination ONCE. Each handler
// sees earlier writes and returns how many slots it could not resolve.
// The base implementations (1a95a70/1a9629e) count the null slots.
fn batch(
    vm: &mut Runtime,
    asm: usize,
    hs: &[Handler],
    tree: bool,
    wrapper: &TypeHandle,
    name: &str,
    a: &[Value],
) -> R<Option<Value>> {
    let (src, n) = bulk::span(vm, &a[1], wrapper, 8)?;
    let (dst, m) = bulk::span(vm, &a[2], wrapper, 8)?;
    if n != m {
        return Err(argument("input and output lengths must match"));
    }
    if n != 0 {
        vm.check_owned_guest_range(dst, n * 8)?;
        if tree {
            vm.write_native(dst, &vec![0; n * 8])?;
        }
    }
    let mut remaining = n as i32;
    for &h in hs {
        if tree && remaining == 0 {
            break;
        }
        if overrides(vm, asm, h, name, 2)? {
            let int = vm.builtin("System.Int32");
            let out = boxed(vm, &int, Value::I32(0))?;
            callback(
                vm,
                asm,
                &format!("Invoke{name}"),
                &[
                    Value::NativeInt(h.handle),
                    Value::NativeInt(src as isize),
                    Value::I32(n as i32),
                    Value::NativeInt(dst as isize),
                    Value::ByRef(out.clone()),
                ],
            )?;
            remaining = vm.read_byref(&out)?.as_i32()?;
        } else if m != 0 {
            remaining = vm
                .read_native(dst, m * 8)?
                .chunks_exact(8)
                .filter(|x| *x == [0; 8])
                .count() as i32;
        }
    }
    Ok(Some(Value::I32(remaining)))
}

pub(super) fn install(vm: &mut Runtime, node: &TypeHandle, trees: &Trees) {
    let asm = node.assembly;
    if vm.find_method(asm, BASE, "InvokeUpdateBegin", 1).is_err() {
        return;
    }
    let Ok(entity) = crate::player_resources::managed_type(
        vm,
        "UnityEngine.EntityId",
        Some("UnityEngine.CoreModule"),
    ) else {
        return;
    };
    if vm.unmanaged_size(&entity).ok() != Some(Some(8)) {
        return;
    }
    for owner in [OWNER, BASE] {
        for name in [
            "GetNodeFromEntityId",
            "GetEntityIdFromNode",
            "GetNodesFromEntityIds",
            "GetEntityIdsFromNodes",
            "GetDefaultNodeFlags",
        ] {
            let icall = format!("{name}_Injected");
            let Ok(method) = vm.find_method(asm, owner, &icall, 3) else {
                continue;
            };
            let is_batch = name.ends_with("Ids") || name.ends_with("Nodes");
            let wrapper = if is_batch {
                let Ok(sig) = vm
                    .assembly(asm)
                    .and_then(|a| a.method(method.token))
                    .map(|m| m.signature.params[1].clone())
                else {
                    continue;
                };
                let Some((_, wrapper)) = managed_utf16::parameter(vm, asm, &sig) else {
                    continue;
                };
                Some(wrapper)
            } else {
                None
            };
            let (trees, node, entity) = (trees.clone(), node.clone(), entity.clone());
            vm.bind_named(owner, &icall, 3, true, move |vm, a| {
                let ptr = a[0].as_native_int()? as usize;
                let tree = owner == OWNER;
                let hs = {
                    let store = trees.lock().map_err(|_| host("hierarchy lock"))?;
                    if tree {
                        store
                            .get(&ptr)
                            .ok_or_else(|| argument("hierarchy"))?
                            .handlers
                            .clone()
                    } else {
                        let h = store
                            .values()
                            .flat_map(|t| &t.handlers)
                            .find(|h| h.native == ptr && ptr != 0)
                            .ok_or_else(|| argument("handler"))?;
                        vec![*h]
                    }
                };
                if name == "GetDefaultNodeFlags" {
                    let h = hs[0];
                    if overrides(vm, asm, h, name, 2)? {
                        return callback(
                            vm,
                            asm,
                            "InvokeGetDefaultNodeFlags",
                            &[Value::NativeInt(h.handle), a[1].clone(), a[2].clone()],
                        );
                    }
                    // 1a95581 returns the flags supplied by the view.
                    return Ok(Some(a[2].clone()));
                }
                if let Some(wrapper) = &wrapper {
                    return batch(vm, asm, &hs, tree, wrapper, name, a);
                }
                scalar(
                    vm,
                    asm,
                    &hs,
                    tree,
                    &node,
                    &entity,
                    name == "GetNodeFromEntityId",
                    a,
                )
            });
        }
    }
}
