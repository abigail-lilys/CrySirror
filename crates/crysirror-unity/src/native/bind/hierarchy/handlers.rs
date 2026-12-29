// SPDX-License-Identifier: MPL-2.0
//! 2023.2 0x11a4d50 and Unity 6 0x1aa9fa0 use runtime type IDs
//! but store registered instances on the individual hierarchy. Managed
//! construction, initialization, virtual calls and disposal run outside
//! the tree lock: user code can enqueue commands during a callback.
pub(super) mod callbacks;
use super::bulk::argument;
use super::types::{BASE, KIND, Types, type_id};
use super::*;

pub(super) const HELPER: &str = "Unity.Hierarchy.HierarchyTestsHelper";
const LIST: &str = "Unity.Hierarchy.HierarchyCommandList";
type Trees = Arc<Mutex<HashMap<usize, Tree>>>;

#[derive(Clone, Copy)]
pub(super) struct Handler {
    pub(super) kind: i32,
    pub(super) handle: isize,
    native: usize,
}

pub(super) fn object(vm: &mut Runtime, handle: isize) -> R<Value> {
    Ok(vm
        .resolve_gc_handle(&Value::NativeInt(handle))?
        .map_or(Value::Null, Value::Object))
}

pub(super) fn callback(
    vm: &mut Runtime,
    asm: usize,
    name: &str,
    args: &[Value],
) -> R<Option<Value>> {
    let method = vm.find_method(asm, BASE, name, args.len())?;
    vm.invoke(method, args)
}

impl Handler {
    fn result(&self, vm: &mut Runtime, split: bool) -> R<Value> {
        if split {
            object(vm, self.handle)
        } else {
            Ok(Value::NativeInt(self.handle))
        }
    }
    pub(super) fn dispose(self, vm: &mut Runtime, asm: usize) -> R<()> {
        let result = callback(vm, asm, "InvokeDispose", &[Value::NativeInt(self.handle)]);
        vm.free_gc_handle(self.handle)?;
        if self.native != 0 {
            vm.release_domain_storage(self.native)?;
        }
        result.map(|_| ())
    }
}

fn create(
    vm: &mut Runtime,
    asm: usize,
    trees: &Trees,
    id: usize,
    kind: i32,
    ty: &Value,
    split: bool,
) -> R<Handler> {
    let owner = trees
        .lock()
        .map_err(|_| host("hierarchy lock"))?
        .get(&id)
        .ok_or_else(|| argument("hierarchy"))?
        .owner;
    let hierarchy = object(vm, owner)?;
    if hierarchy.is_null() {
        return Err(host("missing hierarchy owner"));
    }
    if split {
        let value = callback(vm, asm, "InvokeCreateInstance", &[ty.clone(), hierarchy])?
            .ok_or_else(|| argument("handler"))?;
        let handle = vm.create_rooted_gc_handle(value.as_object()?)?;
        return Ok(Handler {
            kind,
            handle,
            native: 0,
        });
    }
    let commands = vm.find_type(asm, LIST)?;
    let cmd = vm.new_object(&commands)?;
    let _root = vm.root(cmd)?;
    let ctor = vm.find_method(asm, LIST, ".ctor", 3)?;
    let kind_ty = vm.find_type(asm, KIND)?;
    let kind_arg = vm.native_value_from_image(&kind_ty, &kind.to_le_bytes())?;
    vm.invoke(
        ctor,
        &[Value::Object(cmd), hierarchy, kind_arg, Value::I32(65536)],
    )?;
    let ptr = vm.get_field(cmd, "m_Ptr")?.as_native_int()? as usize;
    let cmd_handle = trees
        .lock()
        .map_err(|_| host("hierarchy lock"))?
        .get(&id)
        .and_then(|t| t.commands.handles.get(&ptr))
        .copied()
        .ok_or_else(|| host("missing hierarchy command handle"))?;
    let native = vm.allocate_domain_storage(16, 8)?;
    let result = callback(
        vm,
        asm,
        "CreateNodeTypeHandlerFromType",
        &[
            Value::NativeInt(native as isize),
            ty.clone(),
            Value::NativeInt(owner),
            Value::NativeInt(cmd_handle),
        ],
    )
    .and_then(|v| v.ok_or_else(|| argument("handler"))?.as_native_int())
    .and_then(|h| {
        if h != 0 {
            Ok(h)
        } else {
            Err(argument("handler"))
        }
    });
    match result {
        Ok(handle) => Ok(Handler {
            kind,
            handle,
            native,
        }),
        Err(err) => {
            vm.release_domain_storage(native)?;
            let dispose = vm.find_method(asm, LIST, "Dispose", 0)?;
            vm.invoke(dispose, &[Value::Object(cmd)])?;
            Err(err)
        }
    }
}

pub(super) fn install(
    vm: &mut Runtime,
    node: &TypeHandle,
    trees: &Trees,
    split: bool,
    types: &Arc<Mutex<Types>>,
    arrays: Option<&super::super::mesh::ArrayCapsule>,
) {
    let asm = node.assembly;
    callbacks::install(vm, node, trees);
    // 2023.2 .ctor IL_0010 and 6000.0–2 CreateNodeTypeHandlerFromType
    // IL_0096 already dispatch Initialize. Since 6000.3 only the native
    // owner invokes the callback after publishing the newly made handler.
    let factory = if split {
        (".ctor", 1)
    } else {
        ("CreateNodeTypeHandlerFromType", 4)
    };
    let managed_initializes = vm
        .find_method(asm, BASE, "Initialize", 0)
        .is_ok_and(|init| {
            vm.find_method(asm, BASE, factory.0, factory.1)
                .and_then(|m| vm.assembly(asm)?.method(m.token))
                .is_ok_and(|m| {
                    m.body.as_ref().is_some_and(|b| {
                        b.code
                            .windows(5)
                            .any(|w| w[0] == 0x6f && w[1..] == init.token.to_le_bytes())
                    })
                })
        });
    for (owner, name, n) in [
        (OWNER, "RegisterNodeTypeHandler_Injected", 2),
        (OWNER, "UnregisterNodeTypeHandler_Injected", 2),
        (OWNER, "GetOrCreateNodeTypeHandler_Injected", 2),
        (OWNER, "GetNodeTypeHandlerFromNode_Injected", 2),
        (OWNER, "GetNodeTypeHandlerFromType_Injected", 2),
        (OWNER, "GetNodeTypeHandlerFromName_Injected", 2),
        (OWNER, "GetNodeTypeHandlersBaseSpan_Injected", 2),
        (OWNER, "GetNodeTypeHandlersBaseCount_Injected", 1),
        (OWNER, "GetAllNodeTypeHandlersBase_Injected", 2),
        (HELPER, "GetRegisteredNodeTypes_Injected", 2),
        (HELPER, "GetNodeType", 1),
        (HELPER, "GetChildrenCapacity_Injected", 2),
        (HELPER, "FindNodeByNameRecursive_Injected", 4),
        (HELPER, "GetHierarchyScriptingObject_Injected", 1),
        (HELPER, "GetHierarchyCommandListScriptingObject_Injected", 1),
        (HELPER, "CompareNodeSortIndex_Injected", 3),
        (HELPER, "GetVersion_Injected", 1),
        (HELPER, "GetHierarchyVersion_Injected", 1),
        (HELPER, "GetHierarchyGlobalVersion_Injected", 1),
        (HELPER, "SetHierarchyGlobalVersion_Injected", 2),
    ] {
        let Ok(m) = vm.find_method(asm, owner, name, n) else {
            continue;
        };
        let span = vm
            .assembly(asm)
            .ok()
            .and_then(|a| a.method(m.token).ok())
            .and_then(|d| {
                d.signature
                    .params
                    .get(if name == "FindNodeByNameRecursive_Injected" {
                        2
                    } else {
                        1
                    })
            })
            .cloned()
            .and_then(|s| managed_utf16::parameter(vm, asm, &s).map(|(_, s)| s));
        if name == "GetRegisteredNodeTypes_Injected" && arrays.is_none() {
            continue;
        }
        if matches!(
            name,
            "GetNodeTypeHandlerFromName_Injected"
                | "GetNodeTypeHandlersBaseSpan_Injected"
                | "FindNodeByNameRecursive_Injected"
        ) && span.is_none()
        {
            continue;
        }
        let (trees, node, types, arrays) =
            (trees.clone(), node.clone(), types.clone(), arrays.cloned());
        vm.bind_named(owner, name, n, true, move |vm, a| {
            if name == "GetNodeType" {
                return Ok(Some(Value::I32(type_id(vm, &types, &a[0], split)?)));
            }
            let id = a[0].as_native_int()? as usize;
            let mut store = trees.lock().map_err(|_| host("hierarchy lock"))?;
            if name == "GetHierarchyCommandListScriptingObject_Injected" {
                let handle = store
                    .values()
                    .find_map(|t| t.commands.handles.get(&id))
                    .copied()
                    .ok_or_else(|| argument("cmdList"))?;
                return Ok(Some(object(vm, handle)?));
            }
            let tree = store.get_mut(&id).ok_or_else(|| argument("hierarchy"))?;
            match name {
                "GetHierarchyScriptingObject_Injected" => return Ok(Some(object(vm, tree.owner)?)),
                "GetVersion_Injected"
                | "GetHierarchyVersion_Injected"
                | "GetHierarchyGlobalVersion_Injected" => {
                    return Ok(Some(Value::I32(tree.version)));
                }
                "SetHierarchyGlobalVersion_Injected" => {
                    tree.version = a[1].as_i32()?;
                    vm.write_native(id + 8, &tree.version.to_le_bytes())?;
                    return Ok(None);
                }
                "GetChildrenCapacity_Injected" => {
                    let k = Key::read(vm, &node, &a[1])?;
                    return Ok(Some(Value::I32(tree.require(k)?.capacity() as i32)));
                }
                "FindNodeByNameRecursive_Injected" => {
                    // 1a8c9f0 iterates children in sibling order, compares
                    // length and bytes, and searches each subtree before the next.
                    let parent = Key::read(vm, &node, &a[1])?;
                    let text =
                        managed_utf16::read(vm, &a[2], span.as_ref().unwrap(), i32::MAX as usize)?
                            .unwrap_or_default();
                    let mut stack = tree
                        .require(parent)?
                        .children
                        .iter()
                        .rev()
                        .copied()
                        .collect::<Vec<_>>();
                    let mut found = Key::default();
                    while let Some(k) = stack.pop() {
                        let child = tree.require(k)?;
                        if child.name == text {
                            found = k;
                            break;
                        }
                        stack.extend(child.children.iter().rev().copied());
                    }
                    let v = vm.native_value_from_image(&node, &found.bytes())?;
                    put(vm, &a[3], v)?;
                    return Ok(None);
                }
                "CompareNodeSortIndex_Injected" => {
                    // 1ab15d0 compares valid nodes before stale ones, then signed sort indices.
                    let x = tree.get(Key::read(vm, &node, &a[1])?);
                    let y = tree.get(Key::read(vm, &node, &a[2])?);
                    let less = match (x, y) {
                        (Some(x), Some(y)) => x.sort_index < y.sort_index,
                        (Some(_), None) => true,
                        _ => false,
                    };
                    return Ok(Some(Value::I32(less as i32)));
                }
                "GetRegisteredNodeTypes_Injected" => {
                    let ids = tree.handlers.iter().map(|h| h.kind).collect::<Vec<_>>();
                    arrays.as_ref().unwrap().write_words(vm, &a[1], 1, &ids)?;
                    return Ok(None);
                }
                "GetNodeTypeHandlersBaseCount_Injected" => {
                    return Ok(Some(Value::I32(tree.handlers.len() as i32)));
                }
                "GetNodeTypeHandlersBaseSpan_Injected" => {
                    let (p, n) = bulk::span(vm, &a[1], span.as_ref().unwrap(), 8)?;
                    let bytes = tree
                        .handlers
                        .iter()
                        .take(n)
                        .flat_map(|h| h.handle.to_le_bytes())
                        .collect::<Vec<_>>();
                    if !bytes.is_empty() {
                        vm.write_native(p, &bytes)?;
                    }
                    return Ok(Some(Value::I32((bytes.len() / 8) as i32)));
                }
                "GetAllNodeTypeHandlersBase_Injected" => {
                    let handles = tree.handlers.clone();
                    drop(store);
                    let values = handles
                        .iter()
                        .map(|h| h.result(vm, true))
                        .collect::<R<Vec<_>>>()?;
                    vm.list_assign(a[1].as_object()?, values)?;
                    return Ok(None);
                }
                _ => {}
            }
            let none = if split {
                Value::Null
            } else {
                Value::NativeInt(0)
            };
            if name == "GetNodeTypeHandlerFromName_Injected" {
                let handles = tree.handlers.clone();
                drop(store);
                let requested =
                    managed_utf16::read(vm, &a[1], span.as_ref().unwrap(), i32::MAX as usize)?
                        .unwrap_or_default();
                for h in handles {
                    let v = callback(
                        vm,
                        asm,
                        "InvokeGetNodeTypeName",
                        &[Value::NativeInt(h.handle)],
                    )?
                    .ok_or_else(|| argument("name"))?;
                    if !v.is_null() && crate::native::text(vm, &v)? == requested {
                        return Ok(Some(h.result(vm, split)?));
                    }
                }
                return Ok(Some(none));
            }
            let kind = if name == "GetNodeTypeHandlerFromNode_Injected" {
                let k = Key::read(vm, &node, &a[1])?;
                let kind = tree.get(k).ok_or_else(|| argument("node"))?.kind;
                drop(store);
                kind
            } else {
                drop(store);
                type_id(vm, &types, &a[1], split)?
            };
            let mut store = trees.lock().map_err(|_| host("hierarchy lock"))?;
            let tree = store.get_mut(&id).ok_or_else(|| argument("hierarchy"))?;
            if name == "UnregisterNodeTypeHandler_Injected" {
                if let Some(index) = tree.handlers.iter().position(|h| h.kind == kind) {
                    let old = tree.handlers.remove(index);
                    drop(store);
                    old.dispose(vm, asm)?;
                }
                return Ok(None);
            }
            if let Some(handler) = tree.handlers.iter().find(|h| h.kind == kind) {
                return Ok(Some(handler.result(vm, split)?));
            }
            if !matches!(
                name,
                "GetOrCreateNodeTypeHandler_Injected" | "RegisterNodeTypeHandler_Injected"
            ) {
                return Ok(Some(none));
            }
            drop(store);
            let h = create(vm, asm, &trees, id, kind, &a[1], split)?;
            {
                let mut store = trees.lock().map_err(|_| host("hierarchy lock"))?;
                let tree = store.get_mut(&id).ok_or_else(|| argument("hierarchy"))?;
                tree.handlers.push(h);
            }
            if !managed_initializes
                && let Err(err) =
                    callback(vm, asm, "InvokeInitialize", &[Value::NativeInt(h.handle)])
            {
                if let Some(tree) = trees
                    .lock()
                    .map_err(|_| host("hierarchy lock"))?
                    .get_mut(&id)
                {
                    tree.handlers.retain(|k| k.handle != h.handle);
                }
                h.dispose(vm, asm)?;
                return Err(err);
            }
            Ok(Some(h.result(vm, split)?))
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::native::{bind, session};
    use std::{env, fs, path::PathBuf};
    fn setup() -> anyhow::Result<(Runtime, usize, bool)> {
        let dir = PathBuf::from(env::var("UNITY_FRAMEWORK_DIR")?);
        let version = env::var("UNITY_FRAMEWORK_VERSION")?;
        let mut vm = Runtime::with_game_config(Default::default());
        for name in [
            "mscorlib",
            "netstandard",
            "Unity.Scripting",
            "UnityEngine.ScriptingModule",
            "UnityEngine.CoreModule",
            "UnityEngine.HierarchyModule",
        ] {
            let p = dir.join(format!("{name}.dll"));
            if p.is_file() {
                vm.load_assembly(&fs::read(p)?)?;
            }
        }
        let asm = vm.load_assembly(&fs::read(dir.join("UnityEngine.HierarchyCoreModule.dll"))?)?;
        let engine = session::empty_engine_for_target(&version, [320, 180], Some(24));
        bind::install(&mut vm, &engine);
        Ok((vm, asm, version == "2023.2.22f1"))
    }
    fn call(
        vm: &mut Runtime,
        asm: usize,
        owner: &str,
        name: &str,
        receiver: Option<&Value>,
        args: &[Value],
    ) -> R<Option<Value>> {
        let m = vm.find_method(asm, owner, name, args.len())?;
        let input = receiver
            .into_iter()
            .chain(args.iter())
            .cloned()
            .collect::<Vec<_>>();
        vm.invoke(m, &input)
    }
    fn fresh(vm: &mut Runtime, asm: usize, name: &str, args: &[Value]) -> R<Value> {
        let ty = vm.find_type(asm, name)?;
        let obj = Value::Object(vm.new_object(&ty)?);
        call(vm, asm, name, ".ctor", Some(&obj), args)?;
        Ok(obj)
    }
    #[test]
    #[ignore = "original Linux Mono Unity 6000.6/7 and HierarchyCallbackProbe.cs"]
    fn original_hierarchy_callbacks() -> anyhow::Result<()> {
        use anyhow::Context;
        use crysirror_dotnet::clr::value::ManagedByRef;
        let (mut vm, asm, _) = setup()?;
        let probe = vm.load_assembly(&fs::read(env::var("UNITY_HIERARCHY_CALLBACK_PROBE")?)?)?;
        let ty = vm.find_type(probe, "HierarchyCallbackProbe")?;
        let class = Value::Object(vm.type_object(&ty)?);
        let tree = fresh(&mut vm, asm, OWNER, &[])?;
        let _tree = vm.root(tree.as_object()?)?;
        let invoke =
            |vm: &mut Runtime, name: &str, a: &[Value]| call(vm, asm, OWNER, name, Some(&tree), a);
        let h = invoke(&mut vm, "GetOrCreateNodeTypeHandler", &[class])?.unwrap();
        let v = object(&mut vm, h.as_native_int()?)?;
        let obj = v.as_object()?;
        let _obj = vm.root(obj)?;
        let run = |vm: &mut Runtime, name: &str| {
            call(vm, probe, "HierarchyCallbackProbe", name, Some(&v), &[])
        };
        let entity = crate::player_resources::managed_type(
            &vm,
            "UnityEngine.EntityId",
            Some("UnityEngine.CoreModule"),
        )?;
        let id = vm.native_value_from_image(&entity, &0x1234_5678_9abc_def0u64.to_le_bytes())?;
        vm.set_field(obj, "Known", id.clone())?;
        run(&mut vm, "Enqueue").context("probe enqueue")?;
        assert_eq!(
            invoke(&mut vm, "UpdateIncremental", &[]).context("first begin")?,
            Some(Value::I32(1))
        );
        assert_eq!(vm.get_field(obj, "Begins")?, Value::I32(1));
        assert_eq!(vm.get_field(obj, "CountBefore")?, Value::I32(0));
        assert_eq!(vm.get_field(obj, "Ends")?, Value::I32(0));
        assert_eq!(
            invoke(&mut vm, "get_UpdateStage", &[])?,
            Some(Value::I32(2))
        );
        assert_eq!(
            invoke(&mut vm, "UpdateIncremental", &[])?,
            Some(Value::I32(0))
        );
        assert_eq!(vm.get_field(obj, "CountAfter")?, Value::I32(2));
        invoke(&mut vm, "Update", &[])?;
        assert_eq!(vm.get_field(obj, "Ends")?, Value::I32(1));
        let child = vm.get_field(obj, "Child")?;
        assert_eq!(
            invoke(&mut vm, "GetNodeFromEntityId", std::slice::from_ref(&id))
                .context("entity to node")?,
            Some(child.clone())
        );
        let nt = vm.find_type(asm, NODE)?;
        let arg = Value::ByRef(ManagedByRef::Boxed(vm.box_value(child, &nt)?.as_object()?));
        assert_eq!(
            invoke(&mut vm, "GetEntityIdFromNode", std::slice::from_ref(&arg))
                .context("node to entity")?,
            Some(id)
        );
        assert_eq!(vm.get_field(obj, "Lookups")?, Value::I32(2));
        let flags = call(
            &mut vm,
            asm,
            BASE,
            "GetDefaultNodeFlags",
            Some(&v),
            &[arg, Value::I32(5)],
        )?;
        assert_eq!(flags, Some(Value::I32(5)));
        assert_eq!(
            run(&mut vm, "Batch").context("batch entity conversion")?,
            Some(Value::I32(1))
        );
        run(&mut vm, "Enqueue")?;
        invoke(&mut vm, "Update", &[])?;
        assert_eq!(vm.get_field(obj, "CountAfter")?, Value::I32(3));
        assert_eq!(vm.get_field(obj, "Ends")?, Value::I32(2));
        invoke(&mut vm, "Dispose", &[])?;
        assert_eq!(vm.get_field(obj, "Disposals")?, Value::I32(1));
        Ok(())
    }

    #[test]
    #[ignore = "original Linux Mono Unity 6000.6/7 and HierarchyCallbackProbe.cs"]
    fn original_hierarchy_view_callbacks() -> anyhow::Result<()> {
        use crysirror_dotnet::clr::value::ManagedByRef;
        const FLAT: &str = "Unity.Hierarchy.HierarchyFlattened";
        const MODEL: &str = "Unity.Hierarchy.HierarchyViewModel";
        let (mut vm, asm, _) = setup()?;
        let probe = vm.load_assembly(&fs::read(env::var("UNITY_HIERARCHY_CALLBACK_PROBE")?)?)?;
        let ty = vm.find_type(probe, "HierarchyViewProbe")?;
        let class = Value::Object(vm.type_object(&ty)?);
        let tree = fresh(&mut vm, asm, OWNER, &[])?;
        let _tree = vm.root(tree.as_object()?)?;
        let h = call(
            &mut vm,
            asm,
            OWNER,
            "GetOrCreateNodeTypeHandler",
            Some(&tree),
            &[class],
        )?
        .unwrap();
        let v = object(&mut vm, h.as_native_int()?)?;
        let obj = v.as_object()?;
        let _obj = vm.root(obj)?;
        let add = |vm: &mut Runtime| -> R<()> {
            call(vm, probe, "HierarchyViewProbe", "Enqueue", Some(&v), &[])?;
            call(vm, asm, OWNER, "Update", Some(&tree), &[])?;
            Ok(())
        };
        add(&mut vm)?;
        let flat = fresh(&mut vm, asm, FLAT, std::slice::from_ref(&tree))?;
        let _flat = vm.root(flat.as_object()?)?;
        let model = fresh(&mut vm, asm, MODEL, &[flat.clone(), Value::I32(1)])?;
        let _model = vm.root(model.as_object()?)?;
        let update = |vm: &mut Runtime| -> R<()> {
            call(vm, asm, FLAT, "Update", Some(&flat), &[])?;
            call(vm, asm, MODEL, "Update", Some(&model), &[])?;
            Ok(())
        };
        update(&mut vm)?;
        let node = vm.find_type(asm, NODE)?;
        let child = vm.get_field(obj, "Child")?;
        let arg = Value::ByRef(ManagedByRef::Boxed(
            vm.box_value(child, &node)?.as_object()?,
        ));
        assert_eq!(
            call(
                &mut vm,
                asm,
                MODEL,
                "GetNodeTypeHandlerFromNode",
                Some(&model),
                std::slice::from_ref(&arg)
            )?,
            Some(h)
        );
        assert_eq!(
            call(&mut vm, asm, MODEL, "GetFlags", Some(&model), &[arg])?,
            Some(Value::I32(3))
        );
        assert_eq!(vm.get_field(obj, "LastView")?, model);
        assert_eq!(vm.get_field(obj, "InitialFlags")?, Value::I32(1));
        let posts = vm.get_field(obj, "Published")?.as_i32()?;
        assert!(posts > 0);
        update(&mut vm)?;
        assert_eq!(vm.get_field(obj, "Published")?, Value::I32(posts));
        add(&mut vm)?;
        update(&mut vm)?;
        assert_eq!(vm.get_field(obj, "InitialFlags")?, Value::I32(2));
        assert_eq!(vm.get_field(obj, "Published")?, Value::I32(posts + 1));
        for (name, item) in [(MODEL, model), (FLAT, flat), (OWNER, tree)] {
            call(&mut vm, asm, name, "Dispose", Some(&item), &[])?;
        }
        Ok(())
    }

    #[test]
    #[ignore = "original Linux Mono Unity 2023.2/6000.x and HierarchyNodeTypeProbe.cs"]
    fn original_hierarchy_handler_registration() -> anyhow::Result<()> {
        let (mut vm, asm, split) = setup()?;
        let probe = vm.load_assembly(&fs::read(env::var("UNITY_HIERARCHY_PROBE")?)?)?;
        let ty = vm.find_type(probe, "HierarchyNodeTypeProbe")?;
        let class = Value::Object(vm.type_object(&ty)?);
        let _class = vm.root(class.as_object()?)?;
        let arg = std::slice::from_ref(&class);
        let tree = fresh(&mut vm, asm, OWNER, &[])?;
        let _tree = vm.root(tree.as_object()?)?;
        let invoke =
            |vm: &mut Runtime, name: &str, a: &[Value]| call(vm, asm, OWNER, name, Some(&tree), a);
        let helper =
            |vm: &mut Runtime, name: &str, a: &[Value]| call(vm, asm, HELPER, name, None, a);
        assert_eq!(helper(&mut vm, "GetNodeType", arg)?, Some(Value::I32(37)));
        let none = if split {
            Value::Null
        } else {
            Value::NativeInt(0)
        };
        assert_eq!(
            invoke(&mut vm, "GetNodeTypeHandlerFromType", arg)?,
            Some(none.clone())
        );
        let name = if split {
            "RegisterNodeTypeHandler"
        } else {
            "GetOrCreateNodeTypeHandler"
        };
        let h = invoke(&mut vm, name, arg)?.unwrap();
        assert_ne!(h, none);
        assert_eq!(invoke(&mut vm, name, arg)?, Some(h.clone()));
        assert_eq!(
            invoke(&mut vm, "GetNodeTypeHandlerFromType", arg)?,
            Some(h.clone())
        );
        let label = Value::Object(vm.string("枝")?);
        assert_eq!(
            invoke(&mut vm, "GetNodeTypeHandlerFromName", &[label])?,
            Some(h.clone())
        );
        let obj = if split {
            h
        } else {
            object(&mut vm, h.as_native_int()?)?
        };
        let wrapper = obj.as_object()?;
        let _obj = vm.root(wrapper)?;
        assert_eq!(vm.get_field(wrapper, "Created")?, Value::I32(1));
        let registered = helper(
            &mut vm,
            "GetRegisteredNodeTypes",
            std::slice::from_ref(&tree),
        )?
        .unwrap();
        assert_eq!(vm.array_values(&registered)?, vec![Value::I32(37)]);
        if split {
            invoke(&mut vm, "UnregisterNodeTypeHandler", arg)?;
            assert_eq!(
                invoke(&mut vm, "GetNodeTypeHandlerFromType", arg)?,
                Some(Value::Null)
            );
        } else {
            assert_eq!(vm.get_field(wrapper, "Initialized")?, Value::I32(1));
            assert_eq!(
                invoke(&mut vm, "GetNodeTypeHandlersBaseCount", &[])?,
                Some(Value::I32(1))
            );
            let list = call(
                &mut vm,
                probe,
                "HierarchyNodeTypeProbe",
                "GetCommands",
                Some(&obj),
                &[],
            )?
            .unwrap();
            assert_eq!(
                helper(
                    &mut vm,
                    "GetHierarchyCommandListScriptingObject",
                    std::slice::from_ref(&list)
                )?,
                Some(list.clone())
            );
        }
        invoke(&mut vm, "Dispose", &[])?;
        assert_eq!(vm.get_field(wrapper, "Disposed")?, Value::I32(1));
        Ok(())
    }

    #[test]
    #[ignore = "original Linux Mono Unity 2023.2/6000.x hierarchy modules"]
    fn original_hierarchy_helper_identity() -> anyhow::Result<()> {
        let (mut vm, asm, _) = setup()?;
        let tree = fresh(&mut vm, asm, OWNER, &[])?;
        let _tree = vm.root(tree.as_object()?)?;
        let flat = fresh(
            &mut vm,
            asm,
            "Unity.Hierarchy.HierarchyFlattened",
            std::slice::from_ref(&tree),
        )?;
        let model = fresh(
            &mut vm,
            asm,
            "Unity.Hierarchy.HierarchyViewModel",
            &[flat.clone(), Value::I32(0)],
        )?;
        let list = fresh(&mut vm, asm, LIST, &[tree.clone(), Value::I32(64)])?;
        let root = call(&mut vm, asm, OWNER, "get_Root", Some(&tree), &[])?.unwrap();
        if vm
            .find_method(asm, HELPER, "GetChildrenCapacity", 2)
            .is_ok()
        {
            let args = [tree.clone(), root.clone()];
            assert_eq!(
                call(&mut vm, asm, HELPER, "GetChildrenCapacity", None, &args)?,
                Some(Value::I32(4))
            );
            call(
                &mut vm,
                asm,
                OWNER,
                "ReserveChildren",
                Some(&tree),
                &[root.clone(), Value::I32(11)],
            )?;
            assert_eq!(
                call(&mut vm, asm, HELPER, "GetChildrenCapacity", None, &args)?,
                Some(Value::I32(16))
            );
        }
        if vm
            .find_method(asm, HELPER, "FindNodeByNameRecursive", 3)
            .is_ok()
        {
            let child = call(
                &mut vm,
                asm,
                OWNER,
                "Add",
                Some(&tree),
                std::slice::from_ref(&root),
            )?
            .unwrap();
            let ty = vm.find_type(asm, NODE)?;
            let boxed = vm.box_value(child.clone(), &ty)?.as_object()?;
            let arg = Value::ByRef(crysirror_dotnet::clr::value::ManagedByRef::Boxed(boxed));
            let label = Value::Object(vm.string("枝")?);
            call(
                &mut vm,
                asm,
                OWNER,
                "SetName",
                Some(&tree),
                &[arg, label.clone()],
            )?;
            assert_eq!(
                call(
                    &mut vm,
                    asm,
                    HELPER,
                    "FindNodeByNameRecursive",
                    None,
                    &[tree.clone(), root, label]
                )?,
                Some(child)
            );
        }
        for (owner, label, obj) in [
            (LIST, "CommandList", list),
            ("Unity.Hierarchy.HierarchyViewModel", "ViewModel", model),
            ("Unity.Hierarchy.HierarchyFlattened", "Flattened", flat),
            (OWNER, "", tree),
        ] {
            let name = format!("GetHierarchy{label}ScriptingObject");
            assert_eq!(
                call(
                    &mut vm,
                    asm,
                    HELPER,
                    &name,
                    None,
                    std::slice::from_ref(&obj)
                )?,
                Some(obj.clone())
            );
            call(&mut vm, asm, owner, "Dispose", Some(&obj), &[])?;
        }
        Ok(())
    }
}
