// SPDX-License-Identifier: MPL-2.0
//! HierarchyNodeType identity is per managed runtime, not per tree. The
//! original manager tries a static managed type provider first, then assigns
//! monotonically increasing IDs to previously unseen runtime classes.
//! 2023.2 Linux 119f640, 11a4120, 11a4227; 6000.7 Linux 1a90ca1,
//! 1a90e60, 1a913d5 and 1a914b7.
use super::bulk::argument;
use super::*;
use crysirror_dotnet::clr::MethodHandle;

pub(super) const KIND: &str = "Unity.Hierarchy.HierarchyNodeType";
pub(super) const BASE: &str = "Unity.Hierarchy.HierarchyNodeTypeHandlerBase";

#[derive(Default)]
pub(super) struct Types {
    ids: HashMap<TypeHandle, i32>,
    allocated: i32,
}

pub(super) fn read(vm: &mut Runtime, asm: usize, arg: &Value) -> R<i32> {
    let ty = vm.find_type(asm, KIND)?;
    let v = managed_utf16::typed_referenced_value(vm, arg, &ty)?;
    let bytes = vm.native_value_image(&ty, &v)?;
    Ok(i32::from_le_bytes(
        bytes
            .try_into()
            .map_err(|_| host("invalid HierarchyNodeType size"))?,
    ))
}

pub(super) fn write(vm: &mut Runtime, asm: usize, out: &Value, kind: i32) -> R<()> {
    let ty = vm.find_type(asm, KIND)?;
    let v = vm.native_value_from_image(&ty, &kind.to_le_bytes())?;
    put(vm, out, v)
}

pub(super) fn type_id(vm: &mut Runtime, types: &Mutex<Types>, arg: &Value, split: bool) -> R<i32> {
    let ty = vm.type_of_object(arg)?.ok_or_else(|| argument("type"))?;
    if let Some(id) = types
        .lock()
        .map_err(|_| host("hierarchy type lock"))?
        .ids
        .get(&ty)
    {
        return Ok(*id);
    }
    // InvokeTryGetNodeType (2023.2) / TryGetStaticNodeType (Unity 6)
    // look up a non-public static method with BindingFlags 0x28. Resolve
    // the same method in CLR metadata without invoking under a mutex.
    let name = if split {
        "Internal_GetNodeType"
    } else {
        "GetStaticNodeType"
    };
    let callback = {
        let asm = vm.assembly(ty.assembly)?;
        let def = asm.type_def(ty.token)?;
        let mut methods = def
            .methods
            .iter()
            .filter_map(|t| asm.method(*t).ok())
            .filter(|m| m.name == name && (m.flags & 0x10) != 0 && (m.flags & 7) != 6);
        let first = methods.next();
        if methods.next().is_some() {
            return Err(argument("ambiguous node type provider"));
        }
        if let Some(m) = first {
            if !m.signature.params.is_empty() || m.signature.return_type != TypeSig::I4 {
                return Err(argument("expected static node type provider returning int"));
            }
            let mut handle = MethodHandle::new(ty.assembly, m.token);
            handle.type_args = ty.generic_args.clone();
            Some(handle)
        } else {
            None
        }
    };
    let provided = if let Some(method) = callback {
        Some(
            vm.invoke(method, &[])?
                .ok_or_else(|| argument("missing node type"))?
                .as_i32()?,
        )
    } else {
        None
    };
    let mut types = types.lock().map_err(|_| host("hierarchy type lock"))?;
    if let Some(id) = types.ids.get(&ty) {
        return Ok(*id);
    }
    let id = if let Some(value) = provided {
        value
    } else {
        types.allocated = types
            .allocated
            .checked_add(1)
            .ok_or_else(|| host("hierarchy node type exhaustion"))?;
        types.allocated
    };
    types.ids.insert(ty, id);
    Ok(id)
}

pub(super) fn install(
    vm: &mut Runtime,
    node: &TypeHandle,
    trees: &Arc<Mutex<HashMap<usize, Tree>>>,
    split: bool,
    arrays: Option<&super::super::mesh::ArrayCapsule>,
) {
    let asm = node.assembly;
    let Ok(kind) = vm.find_type(asm, KIND) else {
        return;
    };
    if vm.unmanaged_size(&kind).ok() != Some(Some(4)) {
        return;
    }
    let types = Arc::new(Mutex::new(Types::default()));
    handlers::install(vm, node, trees, split, &types, arrays);
    let getter = if split {
        "GetNodeType"
    } else {
        "GetNodeTypeFromType"
    };
    if vm.find_method(asm, BASE, getter, 1).is_ok() {
        let types = types.clone();
        vm.bind_named(BASE, getter, 1, true, move |vm, a| {
            Ok(Some(Value::I32(type_id(vm, &types, &a[0], split)?)))
        });
    }
    for method in [
        "GetNodeType_Injected",
        "GetNodeSortType_Injected",
        "GetNodeTypeFromType_Injected",
    ] {
        if vm.find_method(asm, OWNER, method, 3).is_err() {
            continue;
        }
        let trees = trees.clone();
        let node = node.clone();
        let types = types.clone();
        vm.bind_named(OWNER, method, 3, true, move |vm, a| {
            let id = a[0].as_native_int()? as usize;
            let kind = if method == "GetNodeTypeFromType_Injected" {
                if !trees
                    .lock()
                    .map_err(|_| host("hierarchy lock"))?
                    .contains_key(&id)
                {
                    return Err(host("disposed hierarchy"));
                }
                type_id(vm, &types, &a[1], split)?
            } else {
                // Linux 6000.7 1aa6360 and 2023.2 11a78d0 check generation
                // before reading the node type. The root's type is zero.
                let key = Key::read(vm, &node, &a[1])?;
                if key == Key::default() {
                    return Err(argument("node"));
                }
                let store = trees.lock().map_err(|_| host("hierarchy lock"))?;
                let tree = store.get(&id).ok_or_else(|| host("disposed hierarchy"))?;
                let kind = tree
                    .get(key)
                    .ok_or_else(|| argument("node no longer exists"))?
                    .kind;
                if method == "GetNodeSortType_Injected" {
                    // 1aab5ab looks up a mapping. 1a914bd publishes identity for
                    // assigned dynamic IDs. Do not assume a mapping for custom/native IDs.
                    let bound = types
                        .lock()
                        .map_err(|_| host("hierarchy type lock"))?
                        .allocated;
                    if !(0..=bound).contains(&kind) {
                        return Err(host("unresolved native hierarchy node sort type"));
                    }
                }
                kind
            };
            write(vm, asm, &a[2], kind)?;
            Ok(None)
        });
    }
}

#[test]
#[ignore = "original Linux Mono 2023.2/6000.x hierarchy assemblies"]
fn original_hierarchy_node_types() -> anyhow::Result<()> {
    use crate::native::{bind, session};
    use crysirror_dotnet::clr::value::ManagedByRef;
    use std::{env, fs, path::PathBuf};
    const LIST: &str = "Unity.Hierarchy.HierarchyCommandList";
    const FLAT: &str = "Unity.Hierarchy.HierarchyFlattened";
    const ROW: &str = "Unity.Hierarchy.HierarchyFlattenedNode";
    const MODEL: &str = "Unity.Hierarchy.HierarchyViewModel";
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
        let path = dir.join(format!("{name}.dll"));
        if path.is_file() {
            vm.load_assembly(&fs::read(path)?)?;
        }
    }
    let asm = vm.load_assembly(&fs::read(dir.join("UnityEngine.HierarchyCoreModule.dll"))?)?;
    let engine = session::empty_engine_for_target(&version, [320, 180], Some(24));
    bind::install(&mut vm, &engine);
    let node = vm.find_type(asm, NODE)?;
    let kind = vm.find_type(asm, KIND)?;
    let fresh = |vm: &mut Runtime, name: &str| {
        let t = vm.find_type(asm, name)?;
        vm.new_object(&t)
    };
    let tree = fresh(&mut vm, OWNER)?;
    let _tree = vm.root(tree)?;
    let call = |vm: &mut Runtime, obj, ty: &str, name: &str, args: &[Value]| {
        let method = vm.find_method(asm, ty, name, args.len())?;
        let mut input = vec![Value::Object(obj)];
        input.extend_from_slice(args);
        vm.invoke(method, &input)
    };
    let invoke = |vm: &mut Runtime, name: &str, args: &[Value]| call(vm, tree, OWNER, name, args);
    invoke(&mut vm, ".ctor", &[])?;
    let root = invoke(&mut vm, "get_Root", &[])?.unwrap();
    let null = vm.default_value(&kind)?;
    assert_eq!(
        invoke(&mut vm, "GetNodeType", std::slice::from_ref(&root))?,
        Some(null.clone())
    );
    // Use the original non-generic Type entry points. The supplied metadata
    // types exercise the dynamic ID table, not custom handler registration.
    let base = vm.find_type(asm, BASE)?;
    let class_a = Value::Object(vm.type_object(&base)?);
    let class_b = Value::Object(vm.type_object(&node)?);
    let split = version == "2023.2.22f1";
    let get = vm.find_method(
        asm,
        BASE,
        if split {
            "GetNodeType"
        } else {
            "GetNodeTypeFromType"
        },
        1,
    )?;
    let first = vm
        .invoke(get.clone(), std::slice::from_ref(&class_a))?
        .unwrap()
        .as_i32()?;
    let second = vm
        .invoke(get.clone(), std::slice::from_ref(&class_b))?
        .unwrap()
        .as_i32()?;
    assert_eq!((first, second), (1, 2));
    assert_eq!(
        vm.invoke(get, std::slice::from_ref(&class_a))?,
        Some(Value::I32(first))
    );
    let a = invoke(&mut vm, "GetNodeTypeFromType", &[class_a])?.unwrap();
    let b = invoke(&mut vm, "GetNodeTypeFromType", &[class_b])?.unwrap();
    assert_eq!(vm.native_value_image(&kind, &a)?, first.to_le_bytes());
    assert_eq!(vm.native_value_image(&kind, &b)?, second.to_le_bytes());
    let plain = invoke(&mut vm, "Add", std::slice::from_ref(&root))?.unwrap();
    let boxed = vm.box_value(plain, &node)?.as_object()?;
    let _boxed = vm.root(boxed)?;
    let plain = Value::ByRef(ManagedByRef::Boxed(boxed));
    assert_eq!(
        invoke(&mut vm, "GetNodeType", std::slice::from_ref(&plain))?,
        Some(null.clone())
    );
    invoke(&mut vm, "Remove", std::slice::from_ref(&plain))?;
    assert!(invoke(&mut vm, "GetNodeType", std::slice::from_ref(&plain)).is_err());
    if split {
        invoke(&mut vm, "Dispose", &[])?;
        return Ok(());
    }
    let list_a = fresh(&mut vm, LIST)?;
    let list_b = fresh(&mut vm, LIST)?;
    let _a = vm.root(list_a)?;
    let _b = vm.root(list_b)?;
    let list_ty = vm.find_type(asm, LIST)?;
    let add = {
        let meta = vm.assembly(asm)?;
        let token = *meta
            .type_def(list_ty.token)?
            .methods
            .iter()
            .find(|t| {
                meta.method(**t).is_ok_and(|m| {
                    m.name == "Add"
                        && matches!(
                            m.signature.params.as_slice(),
                            [TypeSig::ByRef(_), TypeSig::ByRef(_)]
                        )
                })
            })
            .unwrap();
        MethodHandle::new(asm, token)
    };
    let mut keys = vec![];
    let mut roots = vec![];
    for (obj, k) in [(list_a, &a), (list_b, &b)] {
        call(
            &mut vm,
            obj,
            LIST,
            ".ctor",
            &[Value::Object(tree), k.clone(), Value::I32(64)],
        )?;
        let blank = vm.default_value(&node)?;
        let slot = vm.box_value(blank, &node)?.as_object()?;
        roots.push(vm.root(slot)?);
        let out = Value::ByRef(ManagedByRef::Boxed(slot));
        assert_eq!(
            vm.invoke(
                add.clone(),
                &[Value::Object(obj), root.clone(), out.clone()]
            )?,
            Some(Value::I32(1))
        );
        keys.push(out);
    }
    // The command stream belongs to the hierarchy. Disposing one producer
    // must not discard or retag its record before the other executes it.
    call(&mut vm, list_a, LIST, "Dispose", &[])?;
    call(&mut vm, list_b, LIST, "Execute", &[])?;
    assert!(invoke(&mut vm, "GetNodeType", std::slice::from_ref(&plain)).is_err());
    let flat = fresh(&mut vm, FLAT)?;
    let _flat = vm.root(flat)?;
    call(&mut vm, flat, FLAT, ".ctor", &[Value::Object(tree)])?;
    call(&mut vm, flat, FLAT, "Update", &[])?;
    for (idx, k) in [a.clone(), b.clone()].into_iter().enumerate() {
        let arg = std::slice::from_ref(&keys[idx]);
        assert_eq!(invoke(&mut vm, "GetNodeType", arg)?, Some(k.clone()));
        if vm.find_method(asm, OWNER, "GetNodeSortType", 1).is_ok() {
            assert_eq!(invoke(&mut vm, "GetNodeSortType", arg)?, Some(k.clone()));
        }
        let row = call(
            &mut vm,
            flat,
            FLAT,
            "get_Item",
            &[Value::I32(idx as i32 + 1)],
        )?
        .unwrap();
        let get_type = vm.find_method(asm, ROW, "get_Type", 0)?;
        assert_eq!(vm.invoke(get_type, &[row])?, Some(k));
    }
    if vm.find_method(asm, MODEL, "GetNodeType", 1).is_ok() {
        let model = fresh(&mut vm, MODEL)?;
        let _model = vm.root(model)?;
        call(
            &mut vm,
            model,
            MODEL,
            ".ctor",
            &[Value::Object(flat), Value::I32(0)],
        )?;
        call(&mut vm, model, MODEL, "Update", &[])?;
        let arg = std::slice::from_ref(&keys[1]);
        assert_eq!(
            call(&mut vm, model, MODEL, "GetNodeType", arg)?,
            Some(b.clone())
        );
        invoke(&mut vm, "Remove", arg)?;
        assert!(invoke(&mut vm, "GetNodeType", arg).is_err());
        assert_eq!(call(&mut vm, model, MODEL, "GetNodeType", arg)?, Some(b));
        call(&mut vm, flat, FLAT, "Update", &[])?;
        call(&mut vm, model, MODEL, "Update", &[])?;
        assert!(call(&mut vm, model, MODEL, "GetNodeType", arg).is_err());
        call(&mut vm, model, MODEL, "Dispose", &[])?;
    }
    call(&mut vm, flat, FLAT, "Dispose", &[])?;
    call(&mut vm, list_b, LIST, "Dispose", &[])?;
    invoke(&mut vm, "Dispose", &[])?;
    Ok(())
}
