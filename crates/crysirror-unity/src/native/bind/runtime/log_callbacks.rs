// SPDX-License-Identifier: MPL-2.0
//! The player installs one logging callback. Application owns the two
//! multicast delegates and decides which subscribers to notify.
use super::*;

const APP: &str = "UnityEngine.Application";

pub(super) fn install(vm: &mut Runtime, e: &Shared) {
    // Capture the session's main managed thread, not the first subscriber.
    let main = vm.managed_thread_id();
    on(
        vm,
        e,
        APP,
        &["SetLogCallbackDefined"],
        1,
        true,
        move |e, _, a| {
            e.settings()?.log_callback_main = bool_arg(&a[0])?.then_some(main);
            Ok(None)
        },
    );
}

pub(in crate::native::bind) fn notify(
    e: &Engine,
    vm: &mut Runtime,
    message: &str,
    stack: &str,
    level: i32,
) -> R<()> {
    let main = e.settings()?.log_callback_main;
    let Some(main) = main else { return Ok(()) };
    // Never hold the log or settings lock across managed code. A listener
    // may remove itself or change the registration during the call.
    let app = e.managed_type(vm, APP)?;
    let message = Value::Object(vm.string(message)?);
    let stack = Value::Object(vm.string(stack)?);
    let level = Value::I32(level);
    let on_main = main == vm.managed_thread_id();
    if let Ok(method) = vm.find_method(app.assembly, APP, "CallLogCallback", 4) {
        vm.invoke(
            method,
            &[message, stack, level, Value::I32(i32::from(on_main))],
        )?;
    } else {
        // Earlier players only exposed a three-argument method.
        vm.invoke_static(
            app.assembly,
            APP,
            "CallLogCallback",
            &[message, stack, level],
        )?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::native::{bind, session};

    #[test]
    #[ignore = "UNITY_FRAMEWORK_DIR, UNITY_FRAMEWORK_VERSION and matching UNITY_PLAYER_LOG assembly"]
    fn original_player_log_and_keywords() -> anyhow::Result<()> {
        let version = std::env::var("UNITY_FRAMEWORK_VERSION")?;
        let dir = std::path::PathBuf::from(std::env::var("UNITY_FRAMEWORK_DIR")?);
        let mut vm = Runtime::with_game_config(Default::default());
        for name in [
            "Unity.Scripting",
            "UnityEngine.SharedInternalsModule",
            "UnityEngine.ManagedKernelModule",
            "UnityEngine.ScriptingModule",
        ] {
            let path = dir.join(format!("{name}.dll"));
            if path.is_file() {
                vm.load_assembly(&std::fs::read(path)?)?;
            }
        }
        let core = vm.load_assembly(&std::fs::read(dir.join("UnityEngine.CoreModule.dll"))?)?;
        let test = vm.load_assembly(&std::fs::read(std::env::var("UNITY_PLAYER_LOG")?)?)?;
        let e = session::empty_engine_for_target(
            &version,
            [128, 128],
            Some(if version.starts_with("2019.") { 19 } else { 24 }),
        );
        bind::install(&mut vm, &e);
        let probe = |vm: &mut Runtime, name: &str| vm.invoke_static(test, "PlayerLog", name, &[]);
        let counts = |vm: &mut Runtime, m: i32, t: i32| -> anyhow::Result<()> {
            assert_eq!(probe(vm, "MainCount")?, Some(Value::I32(m)));
            assert_eq!(probe(vm, "ThreadCount")?, Some(Value::I32(t)));
            Ok(())
        };
        let string = |vm: &mut Runtime, name: &str| -> anyhow::Result<String> {
            let value = probe(vm, name)?.unwrap();
            Ok(text(vm, &value)?)
        };
        probe(&mut vm, "Subscribe")?;
        for _ in 0..2 {
            probe(&mut vm, "Emit")?;
        }
        counts(&mut vm, 2, 2)?;
        assert_eq!(probe(&mut vm, "Level")?, Some(Value::I32(2)));
        assert_eq!(string(&mut vm, "Message")?, "warning 東京");
        vm.invoke_static(core, APP, "SetLogCallbackDefined", &[Value::I32(0)])?;
        probe(&mut vm, "Emit")?;
        counts(&mut vm, 2, 2)?;
        for _ in 0..2 {
            vm.invoke_static(core, APP, "SetLogCallbackDefined", &[Value::I32(1)])?;
        }
        notify(&e, &mut vm, "error", "frame 1", 4)?;
        assert_eq!(string(&mut vm, "Trace")?, "frame 1");
        assert_eq!(probe(&mut vm, "Level")?, Some(Value::I32(4)));
        let mut n = 3;
        if e.since(2021, 2) {
            const SET: &str = "UnityEngine.Rendering.ShaderKeywordSet";
            let v = vm.default_value(&e.managed_type(&vm, SET)?)?;
            let space =
                vm.default_value(&e.managed_type(&vm, "UnityEngine.Rendering.LocalKeywordSpace")?)?;
            let word = Value::Object(vm.string("FOG_LINEAR")?);
            let global = e.gfx()?.global_keywords.clone();
            for (name, extra) in [
                ("EnableGlobalKeyword", vec![Value::I32(7)]),
                ("EnableKeywordName", vec![word.clone()]),
                ("IsGlobalKeywordEnabled", vec![Value::I32(7)]),
                ("IsKeywordEnabled", vec![space, Value::I32(0)]),
                ("IsKeywordNameEnabled", vec![word.clone()]),
                ("DisableKeywordName", vec![word]),
                ("DisableGlobalKeyword", vec![Value::I32(7)]),
                ("GetEnabledKeywords", vec![]),
            ] {
                let mut args = vec![v.clone()];
                args.extend(extra);
                let result = vm.invoke_static(core, SET, name, &args)?;
                if name.starts_with("Is") {
                    assert_eq!(result, Some(Value::I32(0)));
                } else if name == "GetEnabledKeywords" {
                    let array = result.unwrap();
                    assert!(!array.is_null());
                    assert!(vm.array_values(&array)?.is_empty());
                    let ty = vm.runtime_type(&array)?;
                    let element = vm.array_element_type(&ty).unwrap();
                    assert_eq!(
                        element,
                        e.managed_type(&vm, "UnityEngine.Rendering.ShaderKeyword")?
                    );
                } else {
                    assert!(result.is_none());
                }
                n += 1;
                assert_eq!(probe(&mut vm, "MainCount")?, Some(Value::I32(n)), "{name}");
                assert_eq!(probe(&mut vm, "ThreadCount")?, Some(Value::I32(n)), "{name}");
                assert_eq!(probe(&mut vm, "Level")?, Some(Value::I32(0)));
                assert_eq!(
                    string(&mut vm, "Message")?,
                    "ShaderKeywordSet cannot be used outside of IPreprocessShaders or IPreprocessComputeShaders."
                );
                assert_eq!(global, e.gfx()?.global_keywords);
            }
        }
        let main = vm.managed_thread_id();
        e.settings()?.log_callback_main = Some(main.wrapping_add(1));
        notify(&e, &mut vm, "background", "", 3)?;
        counts(&mut vm, n, n + 1)?;
        e.settings()?.log_callback_main = Some(main);
        probe(&mut vm, "RemoveMain")?;
        probe(&mut vm, "Emit")?;
        counts(&mut vm, n, n + 2)?;
        probe(&mut vm, "RemoveThreaded")?;
        probe(&mut vm, "Emit")?;
        counts(&mut vm, n, n + 2)?;
        Ok(())
    }
}

#[cfg(all(test, feature = "il2cpp-guest"))]
#[test]
#[ignore = "UNITY_TEXT_LINUX, Linux 6000.7.0f1 player"]
fn original_keyword_diagnostic_and_subscriber_registration()
-> Result<(), Box<dyn std::error::Error>> {
    let (mut m, base) = crate::native::bind::textcore_guest::player_image()?;
    m.start()?;
    let entries = base + 0x32560f0;
    let count = base + 0x3257008;
    m.w32(count, 0)?;
    m.w64(base + 0x3257010, 0)?;
    for (enable, n) in [(true, 1), (true, 1), (false, 0), (false, 0)] {
        m.set(7, u64::from(enable));
        m.call(base + 0x2ca4e00, &[])?;
        assert_eq!(m.r32(count)?, n);
        if enable {
            assert_eq!(m.r64(entries)?, base + 0x291eea0);
        }
    }
    // Observe all eight managed binding entries at the native formatter,
    // before it would call the uninitialized Mono runtime.
    let formatter = base + 0x3037260;
    m.vm.add_breakpoint(formatter);
    let state = m.alloc(0x100)?;
    m.write(state, &[0; 256])?;
    for offset in [
        0x2d9fe40, 0x2d9fe70, 0x2d9fea0, 0x2d9ffd0, 0x2da0000, 0x2da0120, 0x2da0150, 0x2da0270,
    ] {
        let frame = m.begin_call(base + offset, &[])?;
        m.set(7, state);
        m.set(6, state + 64);
        m.set(2, 0);
        let stop = m.vm.run();
        assert_eq!(m.vm.cpu.read_pc(), formatter, "{offset:x} {stop:?}");
        let format = m.reg(6);
        assert_eq!(
            m.cstr(format)?,
            "ShaderKeywordSet cannot be used outside of IPreprocessShaders or IPreprocessComputeShaders."
        );
        m.end_call(frame);
    }
    Ok(())
}
