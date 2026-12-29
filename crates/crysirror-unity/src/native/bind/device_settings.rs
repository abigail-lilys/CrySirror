// SPDX-License-Identifier: MPL-2.0
//! Graphics-device settings cells of the 2019.4 player, the release-build
//! native diagnostics hooks and the built-in realtime reflection update.
//!
//! - `GfxDevice` fields +0x2768/+0x276C hold the graphics-jobs and
//!   wait-for-present sync points. The base constructor (KKS 887D80)
//!   zeroes them; only the native graphics-jobs device (48D6B0) starts the
//!   jobs point at 1. The player here has no graphics jobs, so both start
//!   at 0 and are kept as set.
//! - `GraphicsDeviceDebug.settings` is the two-float block at +0x2770,
//!   zeroed by the same constructor.
//! - Depth mode is the serialized PlayerSettings enum, distinct from the
//!   effective transient-depth policy for the current graphics device.
//! - Paper white has no getter in 2019.4 and only affects HDR output,
//!   which the host does not present; the value is retained.
//! - `Diagnostics.Utils`: the release player compiles `NativeAssert` out
//!   (9551C0 only converts the message). Error and warning go to the
//!   player log. `ForceCrash` terminates the session visibly instead of
//!   faulting the host process.
pub(super) mod hdr;

use super::{auto, extras::put_fields, on, physics::member, probes};
use crate::native::{
    Shared, host,
    math::{boolean, deref, f32_arg},
    text,
};
use crysirror_dotnet::clr::{Runtime, Value};

#[derive(Default)]
pub(crate) struct DeviceSettings {
    jobs_sync: i32,
    present_sync: i32,
    debug: [f32; 2],
    depth_memoryless: Option<i32>,
    paper_white: f32,
    /// Live ray-tracing acceleration structure handles (`ray_tracing.rs`).
    pub(super) acceleration_structures: std::collections::BTreeSet<isize>,
    pub(super) next_structure: isize,
}

const VERSION: &str = "2019.4.9f1";

pub(super) fn install(vm: &mut Runtime, e: &Shared) {
    if e.since(2020, 1) {
        install_framebuffer(vm, e);
        return;
    }
    if matches!(e.unity_version.as_str(), "2019.3.17f1" | VERSION) {
        install_legacy_display(vm, e);
    }
    match e.unity_version.as_str() {
        VERSION => install_2019_4(vm, e),
        "2019.1.15f1" | "2019.2.23f1" | "2019.3.17f1" => {}
        _ => return,
    }
    // The Win64 2019.1 release has MemorylessManager (setter RVA
    // 0x93eff0) and Diagnostics, but no GraphicsDeviceDebugSettings.
    install_common(vm, e);
}

fn install_2019_4(vm: &mut Runtime, e: &Shared) {
    const GDS: &str = "UnityEngine.Experimental.Rendering.GraphicsDeviceSettings";
    on(vm, e, GDS, &["get_graphicsJobsSyncPoint"], 0, true, |e, _, _| {
        Ok(Some(Value::I32(e.device_settings()?.jobs_sync)))
    });
    on(vm, e, GDS, &["set_graphicsJobsSyncPoint"], 1, true, |e, _, a| {
        e.device_settings()?.jobs_sync = a[0].as_i32()?;
        Ok(None)
    });
    on(vm, e, GDS, &["get_waitForPresentSyncPoint"], 0, true, |e, _, _| {
        Ok(Some(Value::I32(e.device_settings()?.present_sync)))
    });
    on(vm, e, GDS, &["set_waitForPresentSyncPoint"], 1, true, |e, _, a| {
        e.device_settings()?.present_sync = a[0].as_i32()?;
        Ok(None)
    });

    // 18090D7C0: refresh every realtime, every-frame probe of the built-in
    // reflection system, then its pending render queue.
    on(
        vm,
        e,
        "UnityEngine.Experimental.Rendering.BuiltinRuntimeReflectionSystem",
        &["BuiltinUpdate"],
        0,
        true,
        |e, _, _| Ok(boolean(probes::update_realtime(e)?)),
    );
}

fn install_legacy_display(vm: &mut Runtime, e: &Shared) {
    on(
        vm,
        e,
        "UnityEngine.HDROutputSettings",
        &["SetPaperWhiteInNits"],
        1,
        true,
        |e, _, a| {
            e.device_settings()?.paper_white = f32_arg(&a[0])?;
            Ok(None)
        },
    );

    // GraphicsSettings +284 is the serialized upgrade flag.
    const GS: &str = "UnityEngine.Rendering.GraphicsSettings";
    on(
        vm,
        e,
        GS,
        &["AllowEnlightenSupportForUpgradedProject"],
        0,
        true,
        |e, _, _| {
            let (fields, _) = auto::static_fields(e, GS)?;
            Ok(boolean(
                fields
                    .bool("m_AllowEnlightenSupportForUpgradedProject")
                    .unwrap_or(false),
            ))
        },
    );
}

// Win64 2019.4 + Linux 6000.7. The native setter updates the live player
// setting. It must not overwrite the original serialized project asset.
fn depth_mode(e: &crate::native::Engine) -> crate::native::R<i32> {
    if let Some(mode) = e.device_settings()?.depth_memoryless {
        return Ok(mode);
    }
    let (settings, _) = auto::static_fields(e, "UnityEngine.PlayerSettings")?;
    let initial = settings.int("framebufferDepthMemorylessMode").unwrap_or_default() as i32;
    Ok(*e.device_settings()?.depth_memoryless.get_or_insert(initial))
}

fn memoryless(mode: i32, automatic: bool) -> bool {
    mode == 1 || (mode == 2 && automatic)
}

fn install_framebuffer(vm: &mut Runtime, e: &Shared) {
    const DEBUG: &str = "UnityEngineInternal.GraphicsDeviceDebug";
    on(vm, e, DEBUG, &["get_settings_Injected"], 1, true, |e, vm, a| {
        let [start, upload] = e.device_settings()?.debug;
        put_fields(
            vm,
            &a[0],
            &[
                ("sleepAtStartOfGraphicsJobs", Value::F32(start)),
                ("sleepBeforeTextureUpload", Value::F32(upload)),
            ],
        )?;
        Ok(None)
    });
    on(vm, e, DEBUG, &["set_settings_Injected"], 1, true, |e, vm, a| {
        let value = deref(vm, &a[0])?;
        let start = f32_arg(&member(vm, &value, "sleepAtStartOfGraphicsJobs")?)?;
        let upload = f32_arg(&member(vm, &value, "sleepBeforeTextureUpload")?)?;
        e.device_settings()?.debug = [start, upload];
        Ok(None)
    });

    const MEMORYLESS: &str = "UnityEngineInternal.MemorylessManager";
    on(
        vm,
        e,
        MEMORYLESS,
        &["GetFramebufferDepthMemorylessMode"],
        0,
        true,
        |e, _, _| Ok(Some(Value::I32(depth_mode(e)?))),
    );
    on(
        vm,
        e,
        MEMORYLESS,
        &["SetFramebufferDepthMemorylessMode"],
        1,
        true,
        |e, _, a| {
            e.device_settings()?.depth_memoryless = Some(a[0].as_i32()?);
            Ok(None)
        },
    );

    // 6000.7 Linux +0x2c8a7b0. The host currently preserves depth
    // across passes. Automatic therefore selects stored depth. Forced
    // describes the player policy, not a GPU allocation guarantee.
    on(vm, e, MEMORYLESS, &["IsFramebufferDepthMemoryless"], 0, true, |e, _, _| {
        Ok(boolean(memoryless(depth_mode(e)?, false)))
    });
}

fn install_common(vm: &mut Runtime, e: &Shared) {
    install_framebuffer(vm, e);
    const UTILS: &str = "UnityEngine.Diagnostics.Utils";
    on(vm, e, UTILS, &["NativeAssert"], 1, true, |_, vm, a| {
        if !a[0].is_null() {
            text(vm, &a[0])?;
        }
        Ok(None)
    });
    for (name, kind) in [("NativeError", "Error"), ("NativeWarning", "Warning")] {
        on(vm, e, UTILS, &[name], 1, true, move |e, vm, a| {
            let message = if a[0].is_null() {
                String::new()
            } else {
                text(vm, &a[0])?
            };
            e.warn(format!("Debug.{kind}: {message}"));
            Ok(None)
        });
    }
    on(vm, e, UTILS, &["ForceCrash"], 1, true, |_, _, a| {
        let category = match a[0].as_i32()? {
            0 => "AccessViolation",
            1 => "FatalError",
            2 => "Abort",
            3 => "PureVirtualFunction",
            n => return Err(host(format!("forced crash category {n}"))),
        };
        Err(host(format!(
            "player terminated by Diagnostics.Utils.ForceCrash({category})"
        )))
    });
}

#[test]
#[ignore = "requires installed KKS 2019.4.9f1 CoreModule"]
fn installed_kks_2019_device_settings_diagnostics_and_coverage() -> anyhow::Result<()> {
    let dir = std::path::PathBuf::from(std::env::var("UNITY_MODULES_2019")?);
    let mut vm = Runtime::with_game_config(Default::default());
    vm.load_assembly(&std::fs::read(dir.join("mscorlib.dll"))?)?;
    let core = vm.load_assembly(&std::fs::read(dir.join("UnityEngine.CoreModule.dll"))?)?;
    let crash = vm.load_assembly(&std::fs::read(dir.join("UnityEngine.CrashReportingModule.dll"))?)?;
    let e = crate::native::session::empty_engine("2019.4.9f1", [640, 480]);
    crate::native::bind::install(&mut vm, &e);

    const GDS: &str = "UnityEngine.Experimental.Rendering.GraphicsDeviceSettings";
    assert_eq!(vm.invoke_static(core, GDS, "get_graphicsJobsSyncPoint", &[])?, Some(Value::I32(0)));
    assert_eq!(vm.invoke_static(core, GDS, "get_waitForPresentSyncPoint", &[])?, Some(Value::I32(0)));
    vm.invoke_static(core, GDS, "set_graphicsJobsSyncPoint", &[Value::I32(2)])?;
    assert_eq!(vm.invoke_static(core, GDS, "get_graphicsJobsSyncPoint", &[])?, Some(Value::I32(2)));

    // The original managed property wrappers marshal through the injected calls.
    const DEBUG: &str = "UnityEngineInternal.GraphicsDeviceDebug";
    let settings = vm.invoke_static(core, DEBUG, "get_settings", &[])?.unwrap();
    assert_eq!(member(&vm, &settings, "sleepBeforeTextureUpload")?, Value::F32(0.));
    let changed = super::physics::named(&e, &mut vm, "UnityEngineInternal.GraphicsDeviceDebugSettings", &[
        ("sleepAtStartOfGraphicsJobs", Value::F32(1.5)),
        ("sleepBeforeTextureUpload", Value::F32(2.25)),
    ])?;
    vm.invoke_static(core, DEBUG, "set_settings", &[changed])?;
    let settings = vm.invoke_static(core, DEBUG, "get_settings", &[])?.unwrap();
    assert_eq!(member(&vm, &settings, "sleepAtStartOfGraphicsJobs")?, Value::F32(1.5));
    assert_eq!(member(&vm, &settings, "sleepBeforeTextureUpload")?, Value::F32(2.25));

    const UTILS: &str = "UnityEngine.Diagnostics.Utils";
    let message = e.string(&mut vm, "native warning")?.unwrap();
    vm.invoke_static(core, UTILS, "NativeWarning", &[message])?;
    let quiet = e.string(&mut vm, "release assert")?.unwrap();
    vm.invoke_static(core, UTILS, "NativeAssert", &[quiet])?;
    {
        let log = e.log.lock().unwrap();
        assert!(log.iter().any(|l| l == "Debug.Warning: native warning"));
        assert!(!log.iter().any(|l| l.contains("release assert")));
    }
    let err = vm.invoke_static(core, UTILS, "ForceCrash", &[Value::I32(2)]).unwrap_err();
    assert!(err.to_string().contains("ForceCrash(Abort)"), "{err}");

    const COV: &str = "UnityEngine.TestTools.Coverage";
    assert_eq!(vm.invoke_static(core, COV, "get_enabled", &[])?, Some(Value::I32(0)));
    let err = vm.invoke_static(core, COV, "ResetAll", &[]).unwrap_err();
    assert!(err.to_string().contains("Coverage is not enabled."), "{err}");

    const FENCE: &str = "UnityEngine.Rendering.GraphicsFence";
    assert_eq!(vm.invoke_static(core, FENCE, "HasFencePassed_Internal", &[Value::NativeInt(0)])?, Some(Value::I32(0)));
    let err = vm.invoke_static(core, FENCE, "GetVersionNumber", &[Value::NativeInt(0)]).unwrap_err();
    assert!(err.to_string().contains("GPUFence internals are null"), "{err}");

    const REPORT: &str = "UnityEngine.CrashReportHandler.CrashReportHandler";
    assert_eq!(vm.invoke_static(crash, REPORT, "get_logBufferSize", &[])?, Some(Value::I32(10)));
    let err = vm.invoke_static(crash, REPORT, "set_logBufferSize", &[Value::I32(51)]).unwrap_err();
    assert!(err.to_string().contains("less than or equal to 50"), "{err}");
    vm.invoke_static(crash, REPORT, "set_logBufferSize", &[Value::I32(50)])?;
    assert_eq!(vm.invoke_static(crash, REPORT, "get_logBufferSize", &[])?, Some(Value::I32(50)));
    Ok(())
}


#[test]
#[ignore = "UNITY_FRAMEWORK_DIR and UNITY_FRAMEWORK_VERSION for an original Win64 2019 Mono player"]
fn original_2019_diagnostics_and_device_properties() -> anyhow::Result<()> {
    let version = std::env::var("UNITY_FRAMEWORK_VERSION")?;
    let dir = std::path::PathBuf::from(std::env::var("UNITY_FRAMEWORK_DIR")?);
    let mut vm = Runtime::with_game_config(Default::default());
    let core = vm.load_assembly(&std::fs::read(dir.join("UnityEngine.CoreModule.dll"))?)?;
    let e = crate::native::session::empty_engine_for_target(&version, [640,480], Some(19));
    crate::native::bind::install(&mut vm, &e);
    const MM: &str = "UnityEngineInternal.MemorylessManager";
    for mode in [0,2,1,0] {
        vm.invoke_static(core, MM, "set_depthMemorylessMode", &[Value::I32(mode)])?;
        assert_eq!(vm.invoke_static(core, MM, "get_depthMemorylessMode", &[])?, Some(Value::I32(mode)));
    }
    if !version.starts_with("2019.1.") {
        const DEBUG: &str = "UnityEngineInternal.GraphicsDeviceDebug";
        let changed = super::physics::named(&e, &mut vm, "UnityEngineInternal.GraphicsDeviceDebugSettings", &[
            ("sleepAtStartOfGraphicsJobs", Value::F32(0.75)),
            ("sleepBeforeTextureUpload", Value::F32(2.5)),
        ])?;
        vm.invoke_static(core, DEBUG, "set_settings", &[changed])?;
        let current = vm.invoke_static(core, DEBUG, "get_settings", &[])?.unwrap();
        assert_eq!(member(&vm, &current, "sleepAtStartOfGraphicsJobs")?, Value::F32(0.75));
        assert_eq!(member(&vm, &current, "sleepBeforeTextureUpload")?, Value::F32(2.5));
    }
    const UTILS: &str = "UnityEngine.Diagnostics.Utils";
    for method in ["NativeWarning", "NativeError", "NativeAssert"] {
        let arg = e.string(&mut vm, method)?.unwrap();
        vm.invoke_static(core, UTILS, method, &[arg])?;
    }
    {
        let log = e.log.lock().unwrap();
        assert!(log.iter().any(|s| s == "Debug.Warning: NativeWarning"));
        assert!(log.iter().any(|s| s == "Debug.Error: NativeError"));
        assert!(!log.iter().any(|s| s.contains("NativeAssert")));
    }
    let err = vm.invoke_static(core, UTILS, "ForceCrash", &[Value::I32(2)]).unwrap_err();
    assert!(err.to_string().contains("ForceCrash(Abort)"), "{err}");
    Ok(())
}

#[cfg(test)]
mod framebuffer_tests;
