// SPDX-License-Identifier: MPL-2.0
//! GUIEventManager owns copies, independent of source, destination and
//! the OnGUI master event. 2022.3.62f3 Linux: 0x85d290 unwraps Event.m_Ptr
//! before calling 0xb95b10 (same rejection mask), 0xb95b50 PopEvent,
//! 0xb95c60 GetEventCount. 2023.2.22f1 Linux player 0xaf7590 QueueEvent,
//! 0xaf75d0 PopEvent, 0xaf76e0 GetEventCount, 0xaf7710 GetEventAtIndex.
//! The indexed wrapper assigns into its output (0x7d5270); unlike Pop,
//! it never removes the entry.
use super::{
    Delivery, EVENT, Engine, EventData, R, Runtime, Shared, Value, host, native_ptr, on, ptr,
};
use crate::native::bind::{matches_static_icall, props::mono6};
use crysirror_dotnet::clr::{metadata::TypeSig, runtime::MethodKey};

const MODULES: &[(&str, u128)] = &[
    ("2023.2.22f1", 0x6d50020d2015d449bfb9fd57f8dcea18),
    ("6000.0.85f2", 0x55199356538474489f954c29a6fe04d8),
    ("6000.1.17f1", 0x55870dab00ac234ebb1bef705d1977eb),
    ("6000.2.15f1", 0x714b1ee1922fc54d9da5524bc08ce7f7),
    ("6000.3.30f1", 0x5473b28a881f5c42aacdf3888cd29d8b),
    ("6000.4.12f1", 0x3a23d097c530ea408e045eef4517998c),
    ("6000.5.11f1", 0x324be435d7a15c45a0f4282d5bb67d98),
    ("6000.6.12f1", 0x5f2cf02514937e49ba939b4de750388a),
    // Event moved from IMGUIModule to UICommonModule.
    ("6000.7.0f1", 0xb441eb1149b08046bff255c99febb0dd),
];

fn count(e: &Engine) -> R<Option<Value>> {
    Ok(Some(Value::I32(e.bags()?.queued_events.len() as i32)))
}
fn queue(e: &Engine, src: isize) -> R<()> {
    let mut b = e.bags()?;
    let event = b
        .events
        .get(&src)
        .ok_or_else(|| host("released IMGUI Event"))?;
    // QueueEvent rejects the seven types selected by 0x318e00, including
    // Ignore and drag events. Layout and Repaint are valid queue entries.
    if matches!(event.raw_type, 9 | 10 | 11 | 15 | 16 | 20 | 21) {
        return Ok(());
    }
    if b.queued_events.len() >= crate::MAX_OBJECTS {
        return Err(host("IMGUI queue budget exceeded"));
    }
    let snapshot = event.clone();
    b.queued_events
        .try_reserve(1)
        .map_err(|_| host("IMGUI queue allocation failed"))?;
    b.queued_events.push_back(snapshot);
    Ok(())
}
fn read(e: &Engine, dst: isize, index: Option<i32>) -> R<Option<Value>> {
    let mut b = e.bags()?;
    // Validate the destination before consuming anything. Native deque
    // indexing assumes the caller checked Count. Guard this boundary here.
    if !b.events.contains_key(&dst) {
        return Err(host("released IMGUI Event"));
    }
    let event = if let Some(i) = index {
        let slot = usize::try_from(i).ok().and_then(|j| b.queued_events.get(j));
        slot.ok_or_else(|| host("IMGUI queue index outside GetEventCount"))?
            .clone()
    } else if let Some(first) = b.queued_events.pop_front() {
        first
    } else {
        return Ok(Some(Value::I32(0)));
    };
    b.events.insert(dst, event);
    Ok(index.is_none().then_some(Value::I32(1)))
}

pub(in crate::native::bind::imgui) fn install(vm: &mut Runtime, e: &Shared) {
    let verified = vm.assemblies().any(|(_, a)| {
        a.name == "UnityEngine.CoreModule" && mono6::verified_linux_core(e, a.module_version_id)
    });
    let image = vm.assemblies().find_map(|(asm, a)| {
        (verified
            && matches!(
                a.name.as_str(),
                "UnityEngine.IMGUIModule" | "UnityEngine.UICommonModule"
            )
            && MODULES.contains(&(
                e.unity_version.as_str(),
                u128::from_be_bytes(a.module_version_id),
            )))
        .then_some(asm)
    });
    let Some(asm) = image else {
        // The older API takes the managed object itself. Do not intercept
        // a newer player's managed QueueEvent wrapper around the pointer ABI.
        if let Ok(owner) = e.managed_type(vm, EVENT)
            && vm
                .find_method(owner.assembly, EVENT, "QueueEvent", 1)
                .and_then(|m| vm.assembly(owner.assembly)?.method(m.token))
                .is_ok_and(|m| {
                    m.owner == owner.token
                        && matches_static_icall(m, &[TypeSig::Class(owner.token)], &TypeSig::Void)
                })
            && !vm.has_any_binding(EVENT, "QueueEvent", 1, true)
        {
            let e = e.clone();
            vm.bind(
                MethodKey::new(EVENT, "QueueEvent", &[EVENT], true),
                move |vm, args| {
                    queue(&e, ptr(vm, &args[0])?)?;
                    Ok(None)
                },
            );
        }
        // Older players expose the destination wrapper directly.
        on(vm, e, EVENT, &["GetEventCount"], 0, true, |e, _, _| {
            count(e)
        });
        on(vm, e, EVENT, &["PopEvent"], 1, true, |e, vm, a| {
            read(e, ptr(vm, &a[0])?, None)
        });
        return;
    };
    let Ok(owner) = vm.find_type(asm, EVENT) else {
        return;
    };
    use TypeSig::{Bool, I, I4, Void};
    for (name, args, result) in [
        ("GetEventCount", vec![], I4),
        ("QueueEvent_Injected", vec![I], Void),
        ("PopEvent_Injected", vec![I], Bool),
        ("GetEventAtIndex_Injected", vec![I4, I], Void),
    ] {
        if !vm
            .find_method(asm, EVENT, name, args.len())
            .and_then(|m| vm.assembly(asm)?.method(m.token))
            .is_ok_and(|m| m.owner == owner.token && matches_static_icall(m, &args, &result))
            || vm.has_any_binding(EVENT, name, args.len(), true)
        {
            continue;
        }
        let keys = args
            .iter()
            .map(|t| {
                if t == &I {
                    "System.IntPtr"
                } else {
                    "System.Int32"
                }
            })
            .collect::<Vec<_>>();
        let e = e.clone();
        vm.bind(
            MethodKey::new(EVENT, name, &keys, true),
            move |_, a| match name {
                "GetEventCount" => count(&e),
                "QueueEvent_Injected" => {
                    queue(&e, native_ptr(&a[0])?)?;
                    Ok(None)
                }
                "PopEvent_Injected" => read(&e, native_ptr(&a[0])?, None),
                _ => read(&e, native_ptr(&a[1])?, Some(a[0].as_i32()?)),
            },
        );
    }
}

pub(in crate::native::bind::imgui) fn take(
    e: &Engine,
) -> R<Option<(Delivery, glam::Vec2, EventData)>> {
    let Some(event) = e.bags()?.queued_events.pop_front() else {
        return Ok(None);
    };
    let delivery = Delivery {
        raw_type: event.raw_type,
        button: event.button,
        key: event.key_code,
        character: event.character,
        delta: event.delta,
    };
    Ok(Some((delivery, event.mouse, event)))
}

pub(in crate::native::bind::imgui) fn prime(e: &Engine, event: &EventData) -> R<()> {
    let master = e.bags()?.current_event;
    super::access(e, master, |v| v.clone_from(event))
}

pub(in crate::native::bind::imgui) fn master(e: &Engine) -> R<EventData> {
    let p = e.bags()?.current_event;
    super::copy(e, p)
}

#[test]
fn event_queue_owns_payload_and_isolates_domains() -> anyhow::Result<()> {
    use crate::native::session;
    let first = session::empty_engine("2023.2.22f1", [320, 180]);
    let second = session::empty_engine("2023.2.22f1", [320, 180]);
    let src = super::allocate(
        &first,
        EventData {
            raw_type: 14,
            display_index: 2,
            command_name: "保存".into(),
            mouse: glam::Vec2::new(45., 67.),
            delta: glam::Vec2::new(0.25, -2.),
            modifiers: 3,
            pressure: 0.625,
            ..Default::default()
        },
    )?;
    queue(&first, src)?;
    super::destroy_event(&first, src)?;
    assert_eq!(count(&first)?, Some(Value::I32(1)));
    assert_eq!(count(&second)?, Some(Value::I32(0)));
    assert!(read(&first, src, None).is_err());
    let dst = super::allocate(&first, EventData::new(0))?;
    first.bags()?.current_event = dst;
    let (delivery, mouse, snapshot) = take(&first)?.unwrap();
    assert_eq!(delivery.raw_type, 14);
    assert_eq!(mouse, glam::Vec2::new(45., 67.));
    assert_eq!(delivery.delta, glam::Vec2::new(0.25, -2.));
    prime(&first, &snapshot)?;
    let got = master(&first)?;
    assert_eq!(got.command_name, "保存");
    assert_eq!(
        (got.display_index, got.modifiers, got.pressure),
        (2, 3, 0.625)
    );
    assert_eq!(read(&first, dst, None)?, Some(Value::I32(0)));
    assert_eq!(master(&first)?.command_name, "保存");
    Ok(())
}

#[test]
#[ignore = "requires matching Linux Mono framework modules"]
fn original_imgui_event_queue() -> anyhow::Result<()> {
    use crate::native::{bind, session};
    use std::{env, fs, path::PathBuf};
    let dir = PathBuf::from(env::var("UNITY_FRAMEWORK_DIR")?);
    let version = env::var("UNITY_FRAMEWORK_VERSION")?;
    let mut vm = Runtime::with_game_config(Default::default());
    for name in [
        "mscorlib",
        "netstandard",
        "UnityEngine.SharedInternalsModule",
        "UnityEngine.ManagedKernelModule",
        "UnityEngine.ScriptingModule",
        "UnityEngine.CoreModule",
        "UnityEngine.UICommonModule",
        "UnityEngine.IMGUIModule",
    ] {
        let file = dir.join(format!("{name}.dll"));
        if file.is_file() {
            vm.load_assembly(&fs::read(file)?)?;
        }
    }
    let e = session::empty_engine_for_target(&version, [640, 360], Some(24));
    bind::install(&mut vm, &e);
    let ty = e.managed_type(&vm, EVENT)?;
    let invoke = |vm: &mut Runtime, receiver: &Value, method: &str, args: &[Value]| {
        let handle = vm.find_method(ty.assembly, EVENT, method, args.len())?;
        let mut a = vec![receiver.clone()];
        a.extend_from_slice(args);
        vm.invoke(handle, &a)
    };
    let static_call = |vm: &mut Runtime, name: &str, args: &[Value]| {
        vm.invoke_static(ty.assembly, EVENT, name, args)
    };
    let src = Value::Object(vm.new_object(&ty)?);
    let dst = Value::Object(vm.new_object(&ty)?);
    let _src = vm.root(src.as_object()?)?;
    let _dst = vm.root(dst.as_object()?)?;
    for value in [&src, &dst] {
        invoke(&mut vm, value, ".ctor", &[])?;
    }
    let src_args = std::slice::from_ref(&src);
    let dst_args = std::slice::from_ref(&dst);
    let get = |vm: &mut Runtime, method: &str| invoke(vm, &dst, method, &[]);
    let set = |vm: &mut Runtime, method: &str, n: i32| invoke(vm, &src, method, &[Value::I32(n)]);
    let len = |vm: &mut Runtime| static_call(vm, "GetEventCount", &[]);
    for t in [9, 10, 11, 15, 16, 20, 21] {
        set(&mut vm, "set_type", t)?;
        static_call(&mut vm, "QueueEvent", src_args)?;
    }
    assert_eq!(len(&mut vm)?, Some(Value::I32(0)));
    for (i, t) in [4, 5, 0, 1, 8, 7, 12, 14].into_iter().enumerate() {
        set(&mut vm, "set_type", t)?;
        set(&mut vm, "set_button", i as i32)?;
        set(&mut vm, "set_displayIndex", 2)?;
        set(&mut vm, "set_modifiers", 3)?;
        static_call(&mut vm, "QueueEvent", src_args)?;
    }
    set(&mut vm, "set_type", 11)?;
    set(&mut vm, "set_button", 99)?;
    assert_eq!(len(&mut vm)?, Some(Value::I32(8)));
    if version.starts_with("2022.") {
        assert!(
            vm.find_method(ty.assembly, EVENT, "GetEventAtIndex", 2)
                .is_err()
        );
        assert!(static_call(&mut vm, "QueueEvent", &[Value::Null]).is_err());
        assert!(static_call(&mut vm, "PopEvent", &[Value::Null]).is_err());
    } else {
        static_call(&mut vm, "GetEventAtIndex", &[Value::I32(5), dst.clone()])?;
        assert_eq!(get(&mut vm, "get_rawType")?, Some(Value::I32(7)));
        assert_eq!(get(&mut vm, "get_button")?, Some(Value::I32(5)));
        for bad in [-1, 8] {
            assert!(
                static_call(&mut vm, "GetEventAtIndex", &[Value::I32(bad), dst.clone()]).is_err()
            );
            assert_eq!(get(&mut vm, "get_button")?, Some(Value::I32(5)));
        }
        assert_eq!(len(&mut vm)?, Some(Value::I32(8)));
        assert!(
            static_call(
                &mut vm,
                "PopEvent_Injected",
                &[Value::NativeInt(isize::MAX)]
            )
            .is_err()
        );
    }
    assert_eq!(len(&mut vm)?, Some(Value::I32(8)));
    for (i, t) in [4, 5, 0, 1, 8, 7, 12, 14].into_iter().enumerate() {
        assert_eq!(
            static_call(&mut vm, "PopEvent", dst_args)?,
            Some(Value::I32(1))
        );
        assert_eq!(get(&mut vm, "get_rawType")?, Some(Value::I32(t)));
        assert_eq!(get(&mut vm, "get_button")?, Some(Value::I32(i as i32)));
        assert_eq!(get(&mut vm, "get_displayIndex")?, Some(Value::I32(2)));
        assert_eq!(get(&mut vm, "get_modifiers")?, Some(Value::I32(3)));
        assert_eq!(len(&mut vm)?, Some(Value::I32(7 - i as i32)));
    }
    assert_eq!(
        static_call(&mut vm, "PopEvent", dst_args)?,
        Some(Value::I32(0))
    );
    assert_eq!(get(&mut vm, "get_rawType")?, Some(Value::I32(14)));
    Ok(())
}
