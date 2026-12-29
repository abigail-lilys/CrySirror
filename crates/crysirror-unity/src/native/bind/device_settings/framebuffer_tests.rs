// SPDX-License-Identifier: MPL-2.0
use super::*;
use crate::{
    managed::Value as Field,
    native::{bind, session},
};

#[test]
fn forced_and_automatic_depth_follow_different_policies() {
    for automatic in [false, true] {
        for mode in [i32::MIN, -1, 0, 1, 2, 3, i32::MAX] {
            let expected = match mode {
                1 => true,
                2 => automatic,
                _ => false,
            };
            assert_eq!(memoryless(mode, automatic), expected);
        }
    }
}

#[cfg(feature = "il2cpp-guest")]
#[test]
#[ignore = "UNITY_TEXT_LINUX, Linux 6000.7.0f1 UnityPlayer.so"]
fn original_depth_policy_native() -> Result<(), Box<dyn std::error::Error>> {
    let (mut machine, base) = bind::textcore_guest::player_image()?;
    machine.start()?;
    let player = machine.alloc(0x1000)?;
    let policy = player + 0x800;
    machine.w64(base + 0x31fa9c0, policy)?;
    machine.w64(base + 0x3190c18, 0)?;
    assert_eq!(machine.call(base + 0x2c8a7b0, &[])? as u8, 0);
    machine.w64(base + 0x3190c18, player)?;
    machine.w64(player + 0x590, 0)?;
    for automatic in [false, true] {
        machine.w32(policy, u32::from(automatic))?;
        for mode in [0, 1, 1, 2, 3, -1, i32::MIN, i32::MAX] {
            machine.set(7, mode as u32 as u64);
            machine.call(base + 0x2c8a740, &[])?;
            assert_eq!(machine.call(base + 0x2c8a700, &[])? as i32, mode);
            assert_eq!(
                machine.call(base + 0x2c8a7b0, &[])? as u8,
                u8::from(memoryless(mode, automatic))
            );
        }
    }
    Ok(())
}

#[test]
#[ignore = "UNITY_FRAMEWORK_DIR, UNITY_FRAMEWORK_VERSION for the original desktop CoreModule"]
fn original_framebuffer_api() -> anyhow::Result<()> {
    let version = std::env::var("UNITY_FRAMEWORK_VERSION")?;
    let dir = std::path::PathBuf::from(std::env::var("UNITY_FRAMEWORK_DIR")?);
    let mut vm = Runtime::with_game_config(Default::default());
    for module in [
        "Unity.Scripting",
        "UnityEngine.SharedInternalsModule",
        "UnityEngine.ManagedKernelModule",
        "UnityEngine.ScriptingModule",
    ] {
        let p = dir.join(format!("{module}.dll"));
        if p.is_file() {
            vm.load_assembly(&std::fs::read(p)?)?;
        }
    }
    let core = vm.load_assembly(&std::fs::read(dir.join("UnityEngine.CoreModule.dll"))?)?;
    let e = session::empty_engine_for_target(
        &version,
        [320, 180],
        Some(if version.starts_with("2019.") { 19 } else { 24 }),
    );
    bind::install(&mut vm, &e);
    const MM: &str = "UnityEngineInternal.MemorylessManager";
    const PLAYER: &str = "UnityEngine.PlayerSettings";
    auto::store(
        &e,
        PLAYER,
        None,
        "framebufferDepthMemorylessMode",
        Field::Int(2),
    )?;
    assert_eq!(
        vm.invoke_static(core, MM, "get_depthMemorylessMode", &[])?,
        Some(Value::I32(2))
    );
    let effective = vm.find_method(core, MM, "get_isDepthMemoryless", 0).ok();
    if version.starts_with("6000.7.") {
        assert!(effective.is_some());
    }
    for mode in [0, 1, 1, 2, 3, -1, i32::MIN, i32::MAX] {
        vm.invoke_static(core, MM, "set_depthMemorylessMode", &[Value::I32(mode)])?;
        assert_eq!(
            vm.invoke_static(core, MM, "get_depthMemorylessMode", &[])?,
            Some(Value::I32(mode))
        );
        if let Some(method) = &effective {
            assert_eq!(
                vm.invoke(method.clone(), &[])?,
                Some(Value::I32(i32::from(mode == 1)))
            );
        }
    }
    assert_eq!(
        auto::static_fields(&e, PLAYER)?
            .0
            .int("framebufferDepthMemorylessMode"),
        Some(2)
    );
    let separate = session::empty_engine_for_target(&version, [320, 180], Some(24));
    assert_eq!(depth_mode(&separate)?, 0);
    const DEBUG: &str = "UnityEngineInternal.GraphicsDeviceDebug";
    let fields = ["sleepAtStartOfGraphicsJobs", "sleepBeforeTextureUpload"];
    for (start, upload) in [(0.75, -2.5), (-0.0, 13.25)] {
        let settings = bind::physics::named(
            &e,
            &mut vm,
            "UnityEngineInternal.GraphicsDeviceDebugSettings",
            &[
                (fields[0], Value::F32(start)),
                (fields[1], Value::F32(upload)),
            ],
        )?;
        vm.invoke_static(core, DEBUG, "set_settings", &[settings])?;
        let read = vm.invoke_static(core, DEBUG, "get_settings", &[])?.unwrap();
        for (name, expected) in fields.into_iter().zip([start, upload]) {
            assert_eq!(
                f32_arg(&member(&vm, &read, name)?)?.to_bits(),
                expected.to_bits()
            );
        }
    }
    if version.starts_with("2019.3.") || version.starts_with("2019.4.") {
        const GS: &str = "UnityEngine.Rendering.GraphicsSettings";
        for allow in [false, true, false] {
            auto::store(
                &e,
                GS,
                None,
                "m_AllowEnlightenSupportForUpgradedProject",
                Field::Bool(allow),
            )?;
            assert_eq!(
                vm.invoke_static(core, GS, "AllowEnlightenSupportForUpgradedProject", &[])?,
                Some(Value::I32(i32::from(allow)))
            );
        }
        for nits in [80., 203.5] {
            vm.invoke_static(
                core,
                "UnityEngine.HDROutputSettings",
                "SetPaperWhiteInNits",
                &[Value::F32(nits)],
            )?;
            assert_eq!(e.device_settings()?.paper_white, nits);
        }
    }
    Ok(())
}

#[test]
#[ignore = "UNITY_FRAMEWORK_DIR and UNITY_FRAMEWORK_VERSION, original 2023.1+ CoreModule"]
fn original_sdr_display_contract() -> anyhow::Result<()> {
    let dir = std::path::PathBuf::from(std::env::var("UNITY_FRAMEWORK_DIR")?);
    let version = std::env::var("UNITY_FRAMEWORK_VERSION")?;
    let mut vm = Runtime::with_game_config(Default::default());
    for module in [
        "Unity.Scripting",
        "UnityEngine.SharedInternalsModule",
        "UnityEngine.ManagedKernelModule",
        "UnityEngine.ScriptingModule",
    ] {
        let p = dir.join(format!("{module}.dll"));
        if p.is_file() {
            vm.load_assembly(&std::fs::read(p)?)?;
        }
    }
    let core = vm.load_assembly(&std::fs::read(dir.join("UnityEngine.CoreModule.dll"))?)?;
    let e = session::empty_engine_for_target(&version, [320, 180], Some(24));
    bind::install(&mut vm, &e);
    const HDR: &str = "UnityEngine.HDROutputSettings";
    const PLAYER: &str = "UnityEngine.PlayerSettings";
    let display = vm.invoke_static(core, HDR, "get_main", &[])?.unwrap();
    let invoke = |vm: &mut Runtime, name: &str, extra: &[Value]| {
        let method = vm.find_method(core, HDR, name, extra.len())?;
        let mut args = vec![display.clone()];
        args.extend_from_slice(extra);
        vm.invoke(method, &args)
    };
    for name in ["get_active", "get_available", "get_automaticHDRTonemapping"] {
        assert_eq!(invoke(&mut vm, name, &[])?, Some(Value::I32(0)));
    }
    for (allow, use_hdr, expected) in [
        (false, false, "player settings"),
        (true, false, "player settings"),
        (false, true, "player settings"),
        (true, true, "available"),
    ] {
        auto::store(
            &e,
            PLAYER,
            None,
            "allowHDRDisplaySupport",
            Field::Bool(allow),
        )?;
        auto::store(&e, PLAYER, None, "useHDRDisplay", Field::Bool(use_hdr))?;
        for name in [
            "get_displayColorGamut",
            "get_graphicsFormat",
            "get_paperWhiteNits",
            "get_maxFullFrameToneMapLuminance",
            "get_maxToneMapLuminance",
            "get_minToneMapLuminance",
            "get_HDRModeChangeRequested",
        ] {
            let err = invoke(&mut vm, name, &[]).unwrap_err().to_string();
            assert!(
                err.contains("InvalidOperationException") && err.contains(expected),
                "{version} {name}: {err}"
            );
        }
        for (name, value) in [
            ("set_paperWhiteNits", Value::F32(200.)),
            ("RequestHDRModeChange", Value::I32(1)),
            ("set_automaticHDRTonemapping", Value::I32(0)),
        ] {
            let err = invoke(&mut vm, name, &[value]).unwrap_err().to_string();
            assert!(
                err.contains("InvalidOperationException") && err.contains(expected),
                "{version} {name}: {err}"
            );
        }
    }
    invoke(&mut vm, "set_automaticHDRTonemapping", &[Value::I32(1)])?;
    assert_eq!(
        invoke(&mut vm, "get_automaticHDRTonemapping", &[])?,
        Some(Value::I32(0))
    );
    assert!(
        e.log
            .lock()
            .unwrap()
            .iter()
            .any(|s| s.contains("automatic HDR tonemapping"))
    );
    let err = vm
        .invoke_static(core, HDR, "GetAvailable", &[Value::I32(-1)])
        .unwrap_err()
        .to_string();
    assert!(
        err.contains("InvalidOperationException") && err.contains("not supported"),
        "{err}"
    );
    Ok(())
}

#[cfg(feature = "il2cpp-guest")]
#[test]
#[ignore = "UNITY_TEXT_LINUX, Linux 6000.7.0f1 UnityPlayer.so"]
fn original_sdr_rejections_native() -> Result<(), Box<dyn std::error::Error>> {
    let (mut machine, base) = bind::textcore_guest::player_image()?;
    machine.start()?;
    let settings = machine.alloc(0x3000)?;
    let system = settings + 0x1000;
    let screen = settings + 0x2000;
    machine.w64(base + 0x3190c18, settings)?;
    machine.w64(base + 0x3200bc0, system)?;
    machine.w64(base + 0x31f2ab8, screen)?;
    machine.w64(base + 0x31fce38, 0)?;
    // Stop at the exception factory so the test observes the player's
    // choice of diagnostic without requiring an unrelated native Mono VM.
    let factory = base + 0x30049f0;
    machine.vm.add_breakpoint(factory);
    for (index, flags, reason) in [
        (0, 0, 0x35cedf),
        (0, 1, 0x35cedf),
        (0, 256, 0x35cedf),
        (0, 257, 0x333a54),
        (-1i32, 257, 0x2eeb91),
    ] {
        machine.w32(settings + 0x47a, flags)?;
        machine.w32(system + 0x4c0, 0)?;
        if index == 0 {
            machine.set(7, 0);
            assert_eq!(machine.call(base + 0x2cd1340, &[])? as u8, 0);
        }
        for offset in [
            0x2cd1630, 0x2cd16a0, 0x2cd1710, 0x2cd17f0, 0x2cd1860, 0x2cd18d0, 0x2cd1940, 0x2cd1780,
            0x2cd19b0, 0x2cd1500,
        ] {
            let frame = machine.begin_call(base + offset, &[])?;
            machine.set(7, index as u32 as u64);
            machine.set(6, 0);
            let exit = machine.vm.run();
            assert_eq!(machine.vm.cpu.read_pc(), factory, "{offset:x} {exit:?}");
            assert_eq!(
                machine.reg(6),
                base + reason,
                "{offset:x} index={index} flags={flags}"
            );
            machine.end_call(frame);
        }
    }
    // Sanity check the same player switches to reading the display
    // description once both project flags and the driver permit it.
    machine.w32(system + 0x4c0, 1)?;
    machine.w32(screen + 0x48, 256)?;
    machine.w32(screen + 0x5c, 834)?;
    machine.set(7, 0);
    assert_eq!(machine.call(base + 0x2cd1340, &[])? as u8, 1);
    assert_eq!(machine.call(base + 0x2cd1860, &[])? as u32, 834);
    Ok(())
}
