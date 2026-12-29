// SPDX-License-Identifier: MPL-2.0
use super::*;
#[test]
fn visual_manager_hierarchy() {
    let mut m = Tree::new(1);
    for _ in 0..3 {
        let id = m.next().unwrap();
        m.nodes.insert(id, Node::default());
    }
    assert!(m.attach(2, 3, None));
    assert!(m.attach(2, 4, Some(0)));
    assert_eq!(m.nodes[&2].children, [4, 3]);
    assert!(!m.attach(3, 2, None));
    assert!(!m.attach(4, 3, Some(2)));
    assert_eq!(m.nodes[&3].parent, 2);
    assert!(m.attach(4, 3, None));
    assert_eq!(m.nodes[&2].children, [4]);
    m.panels.insert(5, 4);
    assert!(m.remove(4));
    assert_eq!(m.nodes[&3].parent, 0);
    assert_eq!(m.panels[&5], 0);
    assert!(m.nodes[&2].children.is_empty());
    assert!(!m.remove(ROOT));
    assert!(!m.remove(4));
}

/// Run the unmodified UIElements module with its original class initializer.
/// Register a second manager to observe synchronous callbacks in isolation.
#[test]
#[ignore = "original Linux Mono Unity UIElementsModule and matching CoreModule"]
fn original_visual_manager() -> anyhow::Result<()> {
    use crate::native::{bind, session};
    use crysirror_dotnet::clr::value::ManagedByRef;
    use std::{env, fs, path::PathBuf};
    let dir = PathBuf::from(env::var("UNITY_FRAMEWORK_DIR")?);
    let version = env::var("UNITY_FRAMEWORK_VERSION")?;
    let mut vm = Runtime::with_game_config(Default::default());
    for name in [
        "mscorlib",
        "netstandard",
        "UnityEngine.ScriptingModule",
        "UnityEngine.CoreModule",
        "UnityEngine.TextCoreTextEngineModule",
        "UnityEngine.TextCoreFontEngineModule",
        "UnityEngine.UIElementsNativeModule",
    ] {
        let p = dir.join(format!("{name}.dll"));
        if p.is_file() {
            vm.load_assembly(&fs::read(p)?)?;
        }
    }
    let asm = vm.load_assembly(&fs::read(dir.join("UnityEngine.UIElementsModule.dll"))?)?;
    let token = vm.find_type(asm, OWNER)?.token;
    let engine = session::empty_engine_for_target(&version, [320, 180], Some(24));
    bind::install(&mut vm, &engine);
    let native = vm
        .assembly(asm)?
        .type_def(token)?
        .methods
        .iter()
        .map(|&m| vm.assembly(asm).unwrap().method(m).unwrap())
        .filter(|m| m.impl_flags == 0x1000)
        .collect::<Vec<_>>();
    assert_eq!(native.len(), 52);
    let present = native
        .iter()
        .filter(|m| vm.has_any_binding(OWNER, &m.name, m.signature.params.len(), true))
        .count();
    assert_eq!(present, 52);
    let owner = vm.find_type(asm, OWNER)?;
    let ptr = vm
        .invoke_static(asm, OWNER, "Internal_Create", &[])?
        .unwrap();
    let obj = vm.new_object(&owner)?;
    let _owner = vm.root(obj)?;
    vm.set_field(obj, "m_Ptr", ptr.clone())?;
    let call = |vm: &mut Runtime, name: &str, args: &[Value]| {
        let m = vm.find_method(asm, OWNER, name, args.len())?;
        let mut a = vec![Value::Object(obj)];
        a.extend_from_slice(args);
        vm.invoke(m, &a)
    };
    let seen = Arc::new(Mutex::new(Vec::new()));
    for (index, (set, delegate)) in CALLBACKS.iter().enumerate() {
        let ty = vm.find_type(asm, &format!("{OWNER}+{delegate}"))?;
        let captured = seen.clone();
        let expected = ptr.clone();
        let handle = vm.register_game_callback(
            &ty,
            Arc::new(move |vm, argv| {
                assert_eq!(argv[0], expected);
                let id = get_field(vm, &argv[1], "m_Id")?.as_i32()?;
                let value = match index {
                    0 | 1 => argv[2].as_i32()?,
                    2 => 0,
                    _ => get_field(vm, &argv[2], "m_Id")?.as_i32()?,
                };
                // Reenter the same manager synchronously. Its state lock must
                // already have been released by the native mutation.
                let count = vm
                    .invoke_static(asm, OWNER, "NodeCount_Injected", &argv[..1])?
                    .unwrap()
                    .as_i32()?;
                assert!(count > 0);
                captured.lock().unwrap().push((index, id, value));
                Ok(None)
            }),
        )?;
        call(&mut vm, set, &[Value::NativeInt(handle)])?;
    }
    let mut roots = vec![];
    let mut add = |vm: &mut Runtime, name: &str, ty: &str| -> anyhow::Result<Value> {
        let data = call(vm, name, &[])?.unwrap();
        let handle = vm.find_type(asm, ty)?;
        let boxed = vm.box_value(data, &handle)?.as_object()?;
        roots.push(vm.root(boxed)?);
        Ok(Value::ByRef(ManagedByRef::Boxed(boxed)))
    };
    let a = add(&mut vm, "AddNode", NODE)?;
    let b = add(&mut vm, "AddNode", NODE)?;
    let c = add(&mut vm, "AddNode", NODE)?;
    let panel = add(&mut vm, "AddPanel", PANEL)?;
    let one = std::slice::from_ref(&a);
    let two = std::slice::from_ref(&b);
    let p = std::slice::from_ref(&panel);
    let yes = Some(Value::I32(1));
    let no = Some(Value::I32(0));
    let same = |vm: &Runtime, got: &Value, want: &Value| -> anyhow::Result<()> {
        for field in ["m_Id", "m_Version"] {
            assert_eq!(get_field(vm, got, field)?, get_field(vm, want, field)?);
        }
        Ok(())
    };
    assert_eq!(call(&mut vm, "NodeCount", &[])?, Some(Value::I32(3)));
    assert_eq!(call(&mut vm, "PanelCount", &[])?, yes);
    assert_eq!(call(&mut vm, "ContainsPanel", p)?, yes);
    assert_eq!(
        call(&mut vm, "SetRootContainer", &[panel.clone(), a.clone()])?,
        yes
    );
    let root = call(&mut vm, "GetRootContainer", p)?.unwrap();
    same(&vm, &root, &a)?;
    call(&mut vm, "SetPanel", &[a.clone(), panel.clone()])?;
    let got = call(&mut vm, "GetPanel", one)?.unwrap();
    same(&vm, &got, &panel)?;
    call(&mut vm, "SetPanel", &[b.clone(), panel.clone()])?;
    let id_a = get_field(&vm, &a, "m_Id")?.as_i32()?;
    let id_b = get_field(&vm, &b, "m_Id")?.as_i32()?;
    let panel_data = call(&mut vm, "GetPanelDataPtr", p)?
        .unwrap()
        .as_native_int()? as usize;
    assert_eq!(vm.read_native(panel_data, 4)?, id_a.to_le_bytes());
    let mut descriptor = 0;
    for index in 0..6 {
        let d = call(&mut vm, "GetPropertyPtr", &[Value::I32(index)])?
            .unwrap()
            .as_native_int()? as usize;
        assert_ne!(d, 0);
        if index == 0 {
            descriptor = d;
        }
    }
    let base = usize::from_le_bytes(vm.read_native(descriptor, 8)?.try_into().unwrap());
    let node_data = vm.find_type(asm, "UnityEngine.UIElements.VisualNodeData")?;
    let stride = vm.unmanaged_size(&node_data)?.unwrap();
    let row = base + (id_a as usize - 1) * stride;
    vm.write_native(row + 20, &3i32.to_le_bytes())?;
    let ab = [a.clone(), b.clone()];
    assert_eq!(call(&mut vm, "AddChild", &ab)?, yes);
    assert_eq!(
        *seen.lock().unwrap(),
        [(0, id_b, 0), (1, id_b, 4), (1, id_a, 4), (3, id_a, id_b)]
    );
    let parent = call(&mut vm, "GetParent", two)?.unwrap();
    same(&vm, &parent, &a)?;
    assert_eq!(call(&mut vm, "AddChild", &[b.clone(), a.clone()])?, no);
    assert_eq!(
        call(
            &mut vm,
            "InsertChildAtIndex",
            &[a.clone(), Value::I32(0), c.clone()]
        )?,
        yes
    );
    assert_eq!(call(&mut vm, "GetChildrenCount", one)?, Some(Value::I32(2)));
    assert_eq!(call(&mut vm, "IndexOfChild", &ab)?, yes);
    assert_eq!(
        call(&mut vm, "RemoveChildAtIndex", &[a.clone(), Value::I32(-1)])?,
        no
    );
    assert_eq!(
        call(&mut vm, "RemoveChildAtIndex", &[a.clone(), Value::I32(0)])?,
        yes
    );
    call(&mut vm, "SetEnabled", &[a.clone(), Value::I32(0)])?;
    assert_eq!(call(&mut vm, "IsEnabled", two)?, yes);
    assert_eq!(call(&mut vm, "IsEnabledInHierarchy", two)?, no);
    let children = call(&mut vm, "GetChildrenPtr", one)?
        .unwrap()
        .as_native_int()? as usize;
    assert_eq!(vm.read_native(children, 4)?, id_b.to_le_bytes());
    assert_eq!(call(&mut vm, "RemoveFromParent", two)?, yes);
    assert!(seen.lock().unwrap().contains(&(4, id_a, id_b)));
    assert_eq!(vm.read_native(children, 8)?, [0; 8]);
    assert_eq!(call(&mut vm, "IsEnabledInHierarchy", two)?, yes);
    assert_eq!(call(&mut vm, "RemoveChild", &ab)?, no);
    assert_eq!(call(&mut vm, "AddChild", &ab)?, yes);
    assert_eq!(call(&mut vm, "ClearChildren", one)?, yes);
    for (set, get, bits) in [
        ("SetPseudoStates", "GetPseudoStates", 3),
        ("SetRenderHints", "GetRenderHints", 1),
        ("SetLanguageDirection", "GetLanguageDirection", 2),
        ("SetLocalLanguageDirection", "GetLocalLanguageDirection", 1),
    ] {
        call(&mut vm, set, &[a.clone(), Value::I32(bits)])?;
        assert_eq!(call(&mut vm, get, one)?, Some(Value::I32(bits)));
    }
    let name = vm.string("構造🌳")?;
    let _name = vm.root(name)?;
    let label = [a.clone(), Value::Object(name)];
    call(&mut vm, "SetName", &label)?;
    let value = call(&mut vm, "GetName", one)?.unwrap();
    assert_eq!(vm.get_string(value.as_object()?)?, "構造🌳");
    for (op, ok) in [
        ("AddToClassList", 1),
        ("AddToClassList", 0),
        ("ClassListContains", 1),
        ("RemoveFromClassList", 1),
        ("ClassListContains", 0),
        ("AddToClassList", 1),
        ("ClearClassList", 1),
        ("ClassListContains", 0),
    ] {
        let args: &[Value] = if op == "ClearClassList" { one } else { &label };
        assert_eq!(call(&mut vm, op, args)?, Some(Value::I32(ok)));
    }
    assert!(seen.lock().unwrap().contains(&(2, id_a, 0)));
    assert!(seen.lock().unwrap().contains(&(0, id_b, 1)));
    assert!(seen.lock().unwrap().contains(&(1, id_a, 16)));
    let store = call(&mut vm, "GetClassNameStore", &[])?.unwrap();
    let _store = vm.root(store.as_object()?)?;
    let store_call = |vm: &mut Runtime, name: &str, arg: Value| {
        let method = vm.find_method(asm, STORE, name, 1)?;
        vm.invoke(method, &[store.clone(), arg])
    };
    let class = store_call(&mut vm, "GetClassNameId", label[1].clone())?.unwrap();
    assert!(class.as_i32()? > 0);
    assert_eq!(
        store_call(&mut vm, "Insert", label[1].clone())?,
        Some(class.clone())
    );
    let back = store_call(&mut vm, "GetClassName", class)?.unwrap();
    assert_eq!(vm.get_string(back.as_object()?)?, "構造🌳");
    let fresh_name = vm.string("missing")?;
    assert_eq!(
        store_call(&mut vm, "GetClassNameId", Value::Object(fresh_name))?,
        Some(Value::I32(-1))
    );
    let owned = vm
        .invoke_static(asm, STORE, "Internal_Create", &[])?
        .unwrap();
    vm.invoke_static(asm, STORE, "Internal_Destroy", &[owned])?;
    // The fifth entry spills the inline list. The header remains
    // readable across reallocations, as does the property descriptor.
    for _ in 0..5 {
        let item = add(&mut vm, "AddNode", NODE)?;
        assert_eq!(call(&mut vm, "AddChild", &[a.clone(), item])?, yes);
    }
    assert_eq!(vm.read_native(children + 8, 4)?, 5i32.to_le_bytes());
    assert_eq!(vm.read_native(children + 16, 4)?, i32::MIN.to_le_bytes());
    let heap = usize::from_le_bytes(vm.read_native(children, 8)?.try_into().unwrap());
    assert_ne!(heap, 0);
    assert_eq!(vm.read_native(heap, 4)?, 6i32.to_le_bytes());
    let current = usize::from_le_bytes(vm.read_native(descriptor, 8)?.try_into().unwrap());
    assert_eq!(
        vm.read_native(current + (id_a as usize - 1) * stride + 20, 4)?,
        3i32.to_le_bytes()
    );
    assert_eq!(call(&mut vm, "ClearChildren", one)?, yes);
    assert_eq!(vm.read_native(children, 32)?, [0; 32]);
    assert!(vm.read_native(heap, 4).is_err());
    assert_eq!(call(&mut vm, "RemovePanel", p)?, yes);
    assert_eq!(call(&mut vm, "ContainsPanel", p)?, no);
    assert_eq!(call(&mut vm, "RemoveNode", one)?, yes);
    assert_eq!(call(&mut vm, "ContainsNode", one)?, no);
    assert_eq!(call(&mut vm, "ContainsNode", two)?, yes);
    let fresh = add(&mut vm, "AddPanel", PANEL)?;
    call(&mut vm, "ClearPanels", &[])?;
    assert_eq!(call(&mut vm, "ContainsPanel", &[fresh])?, no);
    call(&mut vm, "ClearNodes", &[])?;
    assert_eq!(call(&mut vm, "ContainsNode", two)?, no);
    let root = add(&mut vm, "get_Root", NODE)?;
    assert_eq!(call(&mut vm, "ContainsNode", &[root])?, yes);
    vm.invoke_static(asm, OWNER, "Internal_Destroy", &[ptr])?;
    assert!(call(&mut vm, "NodeCount", &[]).is_err());
    Ok(())
}
