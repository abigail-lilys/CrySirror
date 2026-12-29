// SPDX-License-Identifier: MPL-2.0
//! The Linux standalone Mono players do not create platform accessibility
//! nodes. The managed hierarchy remains authoritative. In particular, a
//! failed create must never grant focus or install a synthetic node.
use super::{binding_spans::Allocator, extras::get_field, managed_utf16};
use crate::native::{R, Shared, host, lock};
use crysirror_dotnet::clr::{ObjectRef, Runtime, TypeHandle, Value};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
};

mod record;

const MODULE: &str = "UnityEngine.AccessibilityModule";
const MANAGER: &str = "UnityEngine.Accessibility.AccessibilityNodeManager";
const DATA: &str = "UnityEngine.Accessibility.AccessibilityNodeData";
const ACTION: &str = "UnityEngine.Accessibility.AccessibilityAction";

const SERVICE: &str = "UnityEngine.Accessibility.AccessibilityManager";
// Mono AccessibilityModule MVID bytes, paired with the matching Linux CoreModule.
const PROFILES: &[(&str, u128)] = &[
    ("2023.2.22f1", 0x475d8dc759628d45a449f9333e5cd731),
    ("6000.0.85f2", 0x48bd06693078744faa823050cd6c74f0),
    ("6000.1.17f1", 0x7ceb44ca4f51bd4286ca0f4778bda94e),
    ("6000.2.15f1", 0x8296e453ab69e442bdf12a1ac92f3558),
    ("6000.3.30f1", 0x9c6a296235a74c4dba530956580ae37c),
    ("6000.4.12f1", 0xe04d83f80ec4434e852d39bb7dadd537),
    ("6000.5.11f1", 0x453718c871f0c74da8215c81a836f3f5),
    ("6000.6.12f1", 0xb3180b050480cb4b9d4ecfbd55902bb8),
    ("6000.7.0f1", 0xbfb6196dc355e74f9fe289aff291ecda),
];

fn legacy(version: &str) -> bool {
    matches!(
        version,
        "2023.2.22f1" | "6000.0.85f2" | "6000.1.17f1" | "6000.2.15f1"
    )
}

fn profile(vm: &Runtime, e: &Shared) -> bool {
    e.build_target == Some(24)
        && vm.assemblies().any(|(_, m)| {
            m.name == MODULE
                && PROFILES.contains(&(
                    e.unity_version.as_str(),
                    u128::from_be_bytes(m.module_version_id),
                ))
        })
        && vm.assemblies().any(|(_, m)| {
            m.name == "UnityEngine.CoreModule"
                && super::props::mono6::verified_linux_core(e, m.module_version_id)
        })
}

// AccessibilityNodeDataFromMono (2023.2 0xf8b7e0; 6000.7 0x1cbb170)
// traverses the managed strings and child array before platform dispatch.
// The two records have different field order; never use raw struct offsets.
fn marshal_node(vm: &mut Runtime, arg: &Value, ty: &TypeHandle) -> R<()> {
    let node = managed_utf16::typed_referenced_value(vm, arg, ty)?;
    for field in [
        "<label>k__BackingField",
        "<value>k__BackingField",
        "<hint>k__BackingField",
    ] {
        let v = get_field(vm, &node, field)?;
        if !v.is_null() {
            vm.string_value(&v)?;
        }
    }
    let children = get_field(vm, &node, "<childIds>k__BackingField")?;
    if !children.is_null() {
        let int = vm.builtin("System.Int32");
        let (dims, _) = vm.native_array_image(&children, &int)?;
        if dims.len() != 1 {
            return Err(host("expected one-dimensional accessibility child IDs"));
        }
    }
    Ok(())
}

pub(super) fn install(vm: &mut Runtime, e: &Shared, spans: Option<&Allocator>) {
    if !profile(vm, e) {
        return;
    }
    let Ok(data) = e.managed_type(vm, DATA) else {
        return;
    };
    let Ok(span) = e.managed_type(vm, managed_utf16::SPAN) else {
        return;
    };
    let old = legacy(&e.unity_version);
    install_service(vm, e, &span, spans);
    if e.unity_version == "6000.7.0f1" {
        record::install(vm, e, data.clone());
    }

    // 2023.2 build 498ca26c: 0x7a02a0..0x7a0980 dispatch to 0xf8bf10..
    // 0xf8c010 (three xor eax,eax;ret and fourteen ret). 6000.7 build
    // 5de4bbd7: registration pairs 0x1cbf33e..0x1cbf6e4. Create returns
    // zero at 0x1cbde55 after conversion, focus returns zero at 0x1cbe33d.
    let record = data.clone();
    vm.bind_named(
        MANAGER,
        "CreateNativeNodeWithData_Injected",
        1,
        true,
        move |vm, a| {
            marshal_node(vm, &a[0], &record)?;
            Ok(Some(Value::I32(0)))
        },
    );
    vm.bind_named(MANAGER, "GetIsFocused", 1, true, |_, a| {
        a[0].as_i32()?;
        Ok(Some(Value::I32(0)))
    });
    // No platform side effects after the native wrapper consumes its inputs.
    for (name, arity) in [
        ("DestroyNativeNode", if old { 2 } else { 1 }),
        ("SetIsActive", 2),
        ("SetRole", 2),
        ("SetAllowsDirectInteraction", 2),
        ("SetState", 2),
        ("SetParent", 3),
    ] {
        vm.bind_named(MANAGER, name, arity, true, scalar_inputs);
    }
    let engine = e.clone();
    vm.bind_named(MANAGER, "SetFrame_Injected", 2, true, move |vm, a| {
        a[0].as_i32()?;
        engine.layouts.rect(vm, &a[1])?;
        Ok(None)
    });
    for name in ["SetLabel_Injected", "SetHint_Injected", "SetValue_Injected"] {
        let ty = span.clone();
        vm.bind_named(MANAGER, name, 2, true, move |vm, a| {
            a[0].as_i32()?;
            managed_utf16::read(vm, &a[1], &ty, usize::MAX)?;
            Ok(None)
        });
    }
    if !old {
        return;
    }
    vm.bind_named(MANAGER, "CreateNativeNode", 1, true, |_, a| {
        a[0].as_i32()?;
        Ok(Some(Value::I32(0)))
    });
    vm.bind_named(MANAGER, "SetLanguage", 2, true, scalar_inputs);
    vm.bind_named(MANAGER, "SetNodeData_Injected", 2, true, move |vm, a| {
        a[0].as_i32()?;
        marshal_node(vm, &a[1], &data)?;
        Ok(None)
    });
    let ids = span.clone();
    vm.bind_named(MANAGER, "SetChildren_Injected", 2, true, move |vm, a| {
        a[0].as_i32()?;
        let view = managed_utf16::typed_referenced_value(vm, &a[1], &ids)?;
        let ptr = get_field(vm, &view, "begin")?.as_native_int()? as usize;
        let count = usize::try_from(get_field(vm, &view, "length")?.as_i32()?)
            .map_err(|_| host("negative child count"))?;
        if count == 0 {
            return Ok(None);
        }
        vm.check_owned_guest_range(
            ptr,
            count
                .checked_mul(4)
                .ok_or_else(|| host("child IDs overflow"))?,
        )?;
        Ok(None)
    });
    if let Some(allocator) = spans {
        install_actions(vm, allocator.clone(), span);
    }
}

fn scalar_inputs(_: &mut Runtime, a: &[Value]) -> R<Option<Value>> {
    for arg in a {
        arg.as_i32()?;
    }
    Ok(None)
}

// Linux player 2023.2 0xf8beb0/0xf8bed0 and 6000.7 0x1cbb3d0/0x1cbb410
// use a recursive owner lock. Never hold the host mutex over a managed call.
#[derive(Default)]
struct Exclusive {
    owner: Option<u64>,
    depth: usize,
}
impl Exclusive {
    fn enter(&mut self, tid: u64) -> R<bool> {
        if self.owner.is_some_and(|owner| owner != tid) {
            return Ok(false);
        }
        self.depth = self
            .depth
            .checked_add(1)
            .ok_or_else(|| host("accessibility lock overflow"))?;
        self.owner = Some(tid);
        Ok(true)
    }

    fn leave(&mut self, tid: u64) -> R<()> {
        if self.owner != Some(tid) {
            return Err(host("accessibility unlock without ownership"));
        }
        self.depth -= 1;
        if self.depth == 0 {
            self.owner = None;
        }
        Ok(())
    }
}

fn install_service(vm: &mut Runtime, e: &Shared, span: &TypeHandle, spans: Option<&Allocator>) {
    let version = e.unity_version.as_str();
    let state = Arc::new(Mutex::new(Exclusive::default()));
    let enter = state.clone();
    vm.bind_named(SERVICE, "Lock", 0, true, move |vm, _| {
        let tid = vm.managed_thread_id();
        loop {
            if lock(&enter, "accessibility lock")?.enter(tid)? {
                return Ok(None);
            }
            vm.park_domain_thread(Some(std::time::Duration::from_millis(1)))?;
        }
    });
    vm.bind_named(SERVICE, "Unlock", 0, true, move |vm, _| {
        lock(&state, "accessibility lock")?.leave(vm.managed_thread_id())?;
        Ok(None)
    });
    // Both Linux implementations report no screen reader (0xf8bd00,
    // 0x1cbaa2d). Notifications only perform managed argument conversion.
    vm.bind_named(SERVICE, "IsScreenReaderEnabled", 0, true, |_, _| {
        Ok(Some(Value::I32(0)))
    });
    if legacy(version) {
        if version == "2023.2.22f1" {
            // Linux 2023.2 0xf8bea0 discards the enum and does not alter
            // the adjacent getter. Later players changed the return type.
            vm.bind_named(
                SERVICE,
                "SetApplicationAccessibilityLanguage",
                1,
                true,
                scalar_inputs,
            );
            if let Some(allocator) = spans.cloned() {
                // 0xf8be60: empty language string, not the later SystemLanguage enum.
                vm.bind_named(
                    SERVICE,
                    "GetApplicationAccessibilityLanguage_Injected",
                    1,
                    true,
                    move |vm, a| {
                        allocator.write_string(vm, &a[0], "")?;
                        Ok(None)
                    },
                );
            }
        }
        let name = "UnityEngine.Accessibility.AccessibilityNotificationContext";
        if let Ok(ty) = e.managed_type(vm, name) {
            vm.bind_named(
                SERVICE,
                "SendAccessibilityNotification",
                1,
                true,
                move |vm, a| {
                    let ctx = managed_utf16::typed_referenced_value(vm, &a[0], &ty)?;
                    let msg = get_field(vm, &ctx, "<announcement>k__BackingField")?;
                    if !msg.is_null() {
                        vm.string_value(&msg)?;
                    }
                    Ok(None)
                },
            );
        }
    } else {
        // 6000.7 0x1cbaa40..0x1cbaccf convert UTF16 arguments and release
        // their temporaries. No platform delivery on this target.
        for (name, arity) in [
            ("SendAnnouncementNotification_Injected", 1),
            ("SendPageScrolledNotification_Injected", 2),
        ] {
            let ty = span.clone();
            vm.bind_named(SERVICE, name, arity, true, move |vm, a| {
                managed_utf16::read(vm, &a[0], &ty, usize::MAX)?;
                scalar_inputs(vm, &a[1..])
            });
        }
        for name in [
            "SendScreenChangedNotification",
            "SendLayoutChangedNotification",
        ] {
            vm.bind_named(SERVICE, name, 1, true, scalar_inputs);
        }
    }
}

#[test]
fn accessibility_exclusive_ownership() -> R<()> {
    let mut s = Exclusive::default();
    assert!(s.enter(8)?);
    assert!(s.enter(8)?);
    assert!(!s.enter(3)?);
    assert!(s.leave(3).is_err());
    s.leave(8)?;
    assert!(!s.enter(3)?);
    s.leave(8)?;
    assert!(s.leave(8).is_err());
    assert!(s.enter(3)?);
    s.leave(3)
}

// 2023.2 0xf8ba70 stores a weak managed handle (+0), id (+8) and
// string (+16). No RootedObject here: the managed finalizer owns release.
// 0xf8bae0 accepts null; 0xf8bb30/40 and 0xf8bb50/e0 read/write id and
// label through the native token, also used by the pointer constructor.
#[derive(Default)]
struct Actions {
    next: isize,
    entries: HashMap<isize, Action>,
}
struct Action {
    weak: Option<ObjectRef>,
    id: i32,
    label: String,
}

fn install_actions(vm: &mut Runtime, allocator: Allocator, span: TypeHandle) {
    let actions = Arc::new(Mutex::new(Actions::default()));
    let state = actions.clone();
    vm.bind_named(ACTION, "Internal_Create", 1, true, move |_, a| {
        let weak = if a[0].is_null() {
            None
        } else {
            Some(a[0].as_object()?)
        };
        let mut st = lock(&state, "accessibility actions")?;
        st.next = st
            .next
            .checked_add(1)
            .ok_or_else(|| host("action token overflow"))?;
        let ptr = st.next;
        st.entries.insert(
            ptr,
            Action {
                weak,
                id: 0,
                label: String::new(),
            },
        );
        Ok(Some(Value::NativeInt(ptr)))
    });
    let state = actions.clone();
    vm.bind_named(ACTION, "Internal_Destroy", 1, true, move |_, a| {
        let ptr = a[0].as_native_int()?;
        lock(&state, "accessibility actions")?.entries.remove(&ptr);
        Ok(None)
    });
    for (name, arity) in [
        ("get_id_Injected", 1),
        ("set_id_Injected", 2),
        ("get_label_Injected", 2),
        ("set_label_Injected", 2),
    ] {
        let state = actions.clone();
        let ty = span.clone();
        let spans = allocator.clone();
        vm.bind_named(ACTION, name, arity, true, move |vm, a| {
            let ptr = a[0].as_native_int()?;
            let mut st = lock(&state, "accessibility actions")?;
            let action = st
                .entries
                .get_mut(&ptr)
                .ok_or_else(|| host("released accessibility action"))?;
            match name {
                "get_id_Injected" => return Ok(Some(Value::I32(action.id))),
                "set_id_Injected" => action.id = a[1].as_i32()?,
                "get_label_Injected" => {
                    let label = action.label.clone();
                    drop(st);
                    spans.write_string(vm, &a[1], &label)?;
                }
                _ => {
                    action.label =
                        managed_utf16::read(vm, &a[1], &ty, usize::MAX)?.unwrap_or_default()
                }
            }
            Ok(None)
        });
    }
    vm.bind_named(MANAGER, "SetActions", 2, true, move |vm, a| {
        a[0].as_i32()?;
        if a[1].is_null() {
            return Ok(None);
        }
        // 0x7a09d0 marshals IntPtrObjectArrayElement rather than reading
        // public managed IDs. A node cannot keep the temporary vector alive.
        for obj in vm.array_values(&a[1])? {
            if obj.is_null() {
                continue;
            }
            let ptr = vm.get_field(obj.as_object()?, "m_Ptr")?.as_native_int()?;
            if ptr != 0 {
                let mut st = lock(&actions, "accessibility actions")?;
                let item = st
                    .entries
                    .get_mut(&ptr)
                    .ok_or_else(|| host("released accessibility action"))?;
                if item.weak.is_some_and(|o| !vm.heap.is_live(o)) {
                    item.weak = None;
                }
            }
        }
        Ok(None)
    });
}

#[test]
#[ignore = "requires original Linux Mono 2023.2 or Unity 6 modules"]
fn original_accessibility_nodes() -> anyhow::Result<()> {
    use crysirror_dotnet::clr::value::ManagedByRef;
    use std::{env, fs, path::PathBuf};
    let dir = PathBuf::from(env::var("UNITY_FRAMEWORK_DIR")?);
    let version = env::var("UNITY_FRAMEWORK_VERSION")?;
    let mut vm = Runtime::with_game_config(Default::default());
    for module in [
        "mscorlib",
        "netstandard",
        "UnityEngine.CoreModule",
        "UnityEngine.ScriptingModule",
        "Unity.Scripting",
    ] {
        let path = dir.join(format!("{module}.dll"));
        if path.is_file() {
            vm.load_assembly(&fs::read(path)?)?;
        }
    }
    let asm = vm.load_assembly(&fs::read(dir.join(format!("{MODULE}.dll")))?)?;
    let e = crate::native::session::empty_engine_for_target(&version, [320, 240], Some(24));
    assert!(profile(&vm, &e));
    let wrong = crate::native::session::empty_engine_for_target(&version, [320, 240], Some(19));
    assert!(!profile(&vm, &wrong));
    super::install(&mut vm, &e);
    let old = legacy(&version);
    let node = |vm: &mut Runtime, name: &str, args: &[Value]| -> R<Option<Value>> {
        let method = vm.find_method(asm, MANAGER, name, args.len())?;
        vm.invoke(method, args)
    };
    let ty = vm.find_type(asm, DATA)?;
    let blank = vm.default_value(&ty)?;
    let array = vm.new_array(ty, vec![blank])?;
    let r = ManagedByRef::ArrayElement { array, index: 0 };
    let id = Value::I32(31);
    let label = Value::Object(vm.string("読み上げ 🧭")?);
    for method in ["Lock", "Lock", "Unlock", "Unlock"] {
        vm.invoke_static(asm, SERVICE, method, &[])?;
    }
    assert_eq!(
        vm.invoke_static(asm, SERVICE, "IsScreenReaderEnabled", &[])?,
        Some(Value::I32(0))
    );
    if old {
        let context = vm.find_type(
            asm,
            "UnityEngine.Accessibility.AccessibilityNotificationContext",
        )?;
        let blank = vm.default_value(&context)?;
        let contexts = vm.new_array(context, vec![blank])?;
        let r = ManagedByRef::ArrayElement {
            array: contexts,
            index: 0,
        };
        vm.invoke_static(
            asm,
            SERVICE,
            "SendAccessibilityNotification",
            &[Value::ByRef(r)],
        )?;
        if version == "2023.2.22f1" {
            vm.invoke_static(
                asm,
                SERVICE,
                "SetApplicationAccessibilityLanguage",
                &[Value::I32(22)],
            )?;
            let language = vm
                .invoke_static(asm, SERVICE, "GetApplicationAccessibilityLanguage", &[])?
                .unwrap();
            assert!(language.is_null() || vm.string_value(&language)?.is_empty());
        }
    } else {
        vm.invoke_static(
            asm,
            SERVICE,
            "SendAnnouncementNotification",
            std::slice::from_ref(&label),
        )?;
        vm.invoke_static(
            asm,
            SERVICE,
            "SendPageScrolledNotification",
            &[label.clone(), id.clone()],
        )?;
        for method in [
            "SendScreenChangedNotification",
            "SendLayoutChangedNotification",
        ] {
            vm.invoke_static(asm, SERVICE, method, std::slice::from_ref(&id))?;
        }
    }
    let int = vm.builtin("System.Int32");
    let ids = Value::Object(vm.new_array(int, vec![Value::I32(32), Value::I32(33)])?);
    for (name, value) in [
        (if old { "set_id" } else { "set_nodeId" }, id.clone()),
        ("set_label", label.clone()),
        ("set_childIds", ids.clone()),
    ] {
        let method = vm.find_method(asm, DATA, name, 1)?;
        vm.invoke(method, &[Value::ByRef(r.clone()), value])?;
    }
    let data = vm.read_byref(&r)?;
    assert_eq!(
        node(
            &mut vm,
            "CreateNativeNodeWithData",
            std::slice::from_ref(&data)
        )?,
        Some(Value::I32(0))
    );
    let one = std::slice::from_ref(&id);
    assert_eq!(node(&mut vm, "GetIsFocused", one)?, Some(Value::I32(0)));
    for name in ["SetLabel", "SetValue", "SetHint"] {
        node(&mut vm, name, &[id.clone(), label.clone()])?;
    }
    let rect = e.layouts.new_rect(&mut vm, [3., 4., 100., 24.])?;
    node(&mut vm, "SetFrame", &[id.clone(), rect])?;
    for name in [
        "SetIsActive",
        "SetRole",
        "SetAllowsDirectInteraction",
        "SetState",
    ] {
        node(&mut vm, name, &[id.clone(), Value::I32(1)])?;
    }
    node(
        &mut vm,
        "SetParent",
        &[id.clone(), Value::I32(0), Value::I32(-1)],
    )?;
    if old {
        assert_eq!(node(&mut vm, "CreateNativeNode", one)?, Some(Value::I32(0)));
        node(&mut vm, "SetNodeData", &[id.clone(), data.clone()])?;
        node(&mut vm, "SetChildren", &[id.clone(), ids])?;
        node(&mut vm, "SetLanguage", &[id.clone(), Value::I32(22)])?;
        let action = vm.find_type(asm, ACTION)?;
        let obj = vm.new_object(&action)?;
        let this = Value::Object(obj);
        let call = |vm: &mut Runtime, name: &str, args: &[Value]| -> R<Option<Value>> {
            let method = vm.find_method(asm, ACTION, name, args.len())?;
            let mut full = vec![this.clone()];
            full.extend_from_slice(args);
            vm.invoke(method, &full)
        };
        call(&mut vm, ".ctor", &[])?;
        let ptr = vm.get_field(obj, "m_Ptr")?;
        assert_ne!(ptr.as_native_int()?, 0);
        assert_eq!(call(&mut vm, "get_id", &[])?, Some(Value::I32(0)));
        call(&mut vm, "set_id", &[Value::I32(-42)])?;
        call(&mut vm, "set_label", std::slice::from_ref(&label))?;
        let actions = Value::Object(vm.new_array(action, vec![this.clone()])?);
        node(&mut vm, "SetActions", &[id.clone(), actions])?;
        assert_eq!(call(&mut vm, "get_id", &[])?, Some(Value::I32(-42)));
        let actual = call(&mut vm, "get_label", &[])?.unwrap();
        assert_eq!(vm.string_value(&actual)?, vm.string_value(&label)?);
        call(&mut vm, "Dispose", &[])?;
        assert_eq!(vm.get_field(obj, "m_Ptr")?.as_native_int()?, 0);
        let get = vm.find_method(asm, ACTION, "get_id_Injected", 1)?;
        assert!(vm.invoke(get, &[ptr]).is_err());
        node(&mut vm, "DestroyNativeNode", &[id.clone(), Value::I32(0)])?;
    } else {
        node(&mut vm, "DestroyNativeNode", one)?;
    }
    assert_eq!(node(&mut vm, "GetIsFocused", one)?, Some(Value::I32(0)));
    assert_eq!(vm.read_byref(&r)?, data);
    if version == "6000.7.0f1" {
        record::check_original(&mut vm, &e, asm, &r)?;
    }
    Ok(())
}

#[test]
#[ignore = "requires original Linux Mono 2023.2 or Unity 6 modules with mscorlib"]
fn original_accessibility_hierarchy() -> anyhow::Result<()> {
    use std::{env, fs, path::PathBuf};
    const TREE: &str = "UnityEngine.Accessibility.AccessibilityHierarchy";
    const NODE: &str = "UnityEngine.Accessibility.AccessibilityNode";
    let dir = PathBuf::from(env::var("UNITY_FRAMEWORK_DIR")?);
    let version = env::var("UNITY_FRAMEWORK_VERSION")?;
    let mut vm = Runtime::with_game_config(Default::default());
    for module in [
        "mscorlib",
        "netstandard",
        "System",
        "System.Core",
        "UnityEngine.SharedInternalsModule",
        "UnityEngine.ManagedKernelModule",
        "UnityEngine.ScriptingModule",
        "Unity.Scripting",
        "UnityEngine.CoreModule",
    ] {
        let path = dir.join(format!("{module}.dll"));
        if path.is_file() {
            vm.load_assembly(&fs::read(path)?)?;
        }
    }
    let asm = vm.load_assembly(&fs::read(dir.join(format!("{MODULE}.dll")))?)?;
    let e = crate::native::session::empty_engine_for_target(&version, [320, 240], Some(24));
    assert!(profile(&vm, &e));
    super::install(&mut vm, &e);
    let ty = vm.find_type(asm, TREE)?;
    let obj = vm.new_object(&ty)?;
    let _root = vm.root(obj)?;
    let tree = Value::Object(obj);
    let call = |vm: &mut Runtime, this: &Value, name: &str, args: &[Value]| -> R<Option<Value>> {
        let method = vm.find_method(
            asm,
            if this == &tree { TREE } else { NODE },
            name,
            args.len(),
        )?;
        let mut full = vec![this.clone()];
        full.extend_from_slice(args);
        vm.invoke(method, &full)
    };
    call(&mut vm, &tree, ".ctor", &[])?;
    let add = |vm: &mut Runtime, label: &str, parent: &Value| -> R<Value> {
        let text = Value::Object(vm.string(label)?);
        call(vm, &tree, "AddNode", &[text, parent.clone()])?
            .ok_or_else(|| host("AddNode returned void"))
    };
    let p = add(&mut vm, "first", &Value::Null)?;
    let q = add(&mut vm, "second", &Value::Null)?;
    let child = add(&mut vm, "読む 🧭", &p)?;
    let _child = vm.root(child.as_object()?)?;
    let _q = vm.root(q.as_object()?)?;
    assert_eq!(call(&mut vm, &child, "get_parent", &[])?, Some(p.clone()));
    let label = call(&mut vm, &child, "get_label", &[])?.unwrap();
    assert_eq!(
        vm.string_value(&label)?,
        "読む 🧭".encode_utf16().collect::<Vec<_>>()
    );
    let id = call(&mut vm, &child, "get_id", &[])?.unwrap();
    assert_ne!(Some(id.clone()), call(&mut vm, &p, "get_id", &[])?);
    for prop in ["role", "state"] {
        call(&mut vm, &child, &format!("set_{prop}"), &[Value::I32(1)])?;
        assert_eq!(
            call(&mut vm, &child, &format!("get_{prop}"), &[])?,
            Some(Value::I32(1))
        );
    }
    assert_eq!(
        call(
            &mut vm,
            &tree,
            "MoveNode",
            &[child.clone(), q.clone(), Value::I32(-1)]
        )?,
        Some(Value::I32(1))
    );
    assert_eq!(call(&mut vm, &child, "get_parent", &[])?, Some(q.clone()));
    assert_eq!(call(&mut vm, &child, "get_id", &[])?, Some(id));
    call(&mut vm, &tree, "RemoveNode", &[q.clone(), Value::I32(1)])?;
    for (node, expected) in [(p, 1), (q, 0), (child, 0)] {
        assert_eq!(
            call(&mut vm, &tree, "ContainsNode", &[node])?,
            Some(Value::I32(expected))
        );
    }
    Ok(())
}
