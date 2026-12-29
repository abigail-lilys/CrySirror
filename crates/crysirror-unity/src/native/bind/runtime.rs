// SPDX-License-Identifier: MPL-2.0
//! Application, Time, Screen, Debug, QualitySettings, SystemInfo, Cursor,
//! Random, Input and the math internal calls (Mathf, Quaternion, Matrix4x4).
use super::on;
use crate::native::{
    Engine, R, Shared, host,
    bind::core::{euler, look_rotation},
    math::{bool_arg, boolean, f32_arg, put},
    text,
};
use crysirror_dotnet::clr::{Runtime, Value};
use glam::{EulerRot, Mat4, Quat, Vec2, Vec3};

/// Pointer and key state presented to `UnityEngine.Input` for a frame.
#[derive(Clone, Debug, Default)]
pub(crate) struct InputState {
    events: native_events::Events,
    pub(crate) tracking: super::xr::Tracking,
    pub mouse: Vec2,
    pub scroll: Vec2,
    pub buttons: [bool; 3],
    pub pressed: [bool; 3],
    pub released: [bool; 3],
    pub keys: std::collections::HashSet<i32>,
    held_before_reset: Option<std::collections::HashSet<i32>>,
    pub keys_down: std::collections::HashSet<i32>,
    pub keys_up: std::collections::HashSet<i32>,
    pub text: String,
    ime: ime::Ime,
    axes: Vec<input_frame::Axis>,
    last_mouse: Option<Vec2>,
    mouse_delta: Vec2,
}

#[path = "runtime/input_frame.rs"]
mod input_frame;
#[path = "runtime/input6.rs"]
mod input6;
mod legacy_math;
mod time_precision;
pub(crate) mod native_events;
#[path = "runtime/ime.rs"]
pub(crate) mod ime;
#[path = "runtime/device.rs"]
mod device;

impl InputState {
    /// Move the pointer from guest code (bottom-left Unity coordinates).
    /// It stays there until the host reports the next pointer position.
    pub(crate) fn warp(&mut self, mouse: Vec2) {
        self.mouse = mouse;
        self.last_mouse = Some(mouse);
    }

    /// A synthesized button transition, visible to this frame's queries.
    pub(crate) fn inject_button(&mut self, button: usize, down: bool) {
        if self.held_before_reset.is_some() {
            return;
        }
        let code = 323 + button as i32;
        if down && !self.buttons[button] {
            self.buttons[button] = true;
            self.pressed[button] = true;
            self.keys.insert(code);
            self.keys_down.insert(code);
        } else if !down && self.buttons[button] {
            self.buttons[button] = false;
            self.released[button] = true;
            self.keys.remove(&code);
            self.keys_up.insert(code);
        }
    }
}

pub(super) mod log_callbacks;
mod reports;
/// Mutable engine settings scripts read back.
#[derive(Clone, Debug)]
pub(crate) struct Settings {
    pub publisher: Option<std::sync::Arc<dyn crate::player::LegacyServices>>,
    pub curve_key_verified: bool,
    pub panther: Option<bool>,
    pub publisher_version: Option<String>,
    pub capture_exceptions: bool,
    pub(crate) log_callback_main: Option<u64>,
    pub(crate) report_metadata_2019: std::collections::BTreeMap<String, String>,
    pub(crate) report_log_lines_2019: u32,
    pub graphics_tier:i32,
    pub quality: super::quality::Quality,
    pub target_frame_rate: i32,
    pub run_in_background: bool,
    pub cursor_visible: bool,
    pub cursor_lock: i32,
    pub fullscreen: bool,
    pub quit_requested: bool,
    pub quit_exit_code: i32,
    pub unload_requested: bool,
    pub random: [u32; 4],
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            log_callback_main: None,
            publisher: None,
            curve_key_verified: false,
            panther: None,
            publisher_version: None,
            capture_exceptions: true,
            report_metadata_2019: Default::default(),
            // Retail 33AEB0 sizes the captured-log ring at 10 lines.
            report_log_lines_2019: 10,
            graphics_tier:2,
            quality: Default::default(),
            target_frame_rate: -1,
            run_in_background: false,
            cursor_visible: true,
            cursor_lock: 0,
            fullscreen: false,
            quit_requested: false,
            quit_exit_code: 0,
            unload_requested: false,
            random: seed(0x1234_5678),
        }
    }
}

/// Unity's Random: xorshift128 seeded like Mersenne Twister's init.
pub(super) fn seed(s: u32) -> [u32; 4] {
    let mut st = [s, 0, 0, 0];
    for i in 1..4 {
        st[i] = 1_812_433_253u32.wrapping_mul(st[i - 1] ^ (st[i - 1] >> 30)).wrapping_add(i as u32);
    }
    st
}

fn next(st: &mut [u32; 4]) -> u32 {
    let mut t = st[0];
    t ^= t << 11;
    t ^= t >> 8;
    st[0] = st[1];
    st[1] = st[2];
    st[2] = st[3];
    st[3] = st[3] ^ (st[3] >> 19) ^ t;
    st[3]
}

pub(super) fn unit(st: &mut [u32; 4]) -> f32 {
    (next(st) & 0x7f_ffff) as f32 / 8_388_607.0
}

impl Engine {
    pub(crate) fn settings(&self) -> R<std::sync::MutexGuard<'_, Settings>> {
        self.settings.lock().map_err(|_| crate::native::host("settings lock"))
    }
    pub(crate) fn input(&self) -> R<std::sync::MutexGuard<'_, InputState>> {
        self.input.lock().map_err(|_| crate::native::host("input lock"))
    }
    pub(crate) fn device_settings(&self) -> R<std::sync::MutexGuard<'_, super::device_settings::DeviceSettings>> {
        self.device_settings.lock().map_err(|_| crate::native::host("device settings lock"))
    }
}

/// KeyCode values of the names `Input.GetKey(string)` accepts.
fn key_code(name: &str) -> Option<i32> {
    let n = name.to_ascii_lowercase();
    if let Some(rest) = n.strip_prefix("joystick ") {
        let (slot, button) = if let Some(b) = rest.strip_prefix("button ") {
            (0, b)
        } else {
            let (pad,b)=rest.split_once(" button ")?;
            let slot=pad.parse::<i32>().ok()?;
            if !(1..=8).contains(&slot) {return None}
            (slot,b)
        };
        let b=button.parse::<i32>().ok()?;
        return (0..20).contains(&b).then_some(330 + 20 * slot + b);
    }
    Some(match n.as_str() {
        "backspace" => 8,
        "tab" => 9,
        "return" | "enter" => 13,
        "escape" => 27,
        "space" => 32,
        "delete" => 127,
        "up" => 273,
        "down" => 274,
        "right" => 275,
        "left" => 276,
        "insert" => 277,
        "home" => 278,
        "end" => 279,
        "page up" => 280,
        "page down" => 281,
        "right shift" => 303,
        "left shift" => 304,
        "right ctrl" => 305,
        "left ctrl" => 306,
        "right alt" => 307,
        "left alt" => 308,
        "mouse 0" => 323,
        "mouse 1" => 324,
        "mouse 2" => 325,
        s if s.len() == 1 => s.as_bytes()[0] as i32,
        s if s.starts_with('f') && s[1..].parse::<i32>().is_ok() => 281 + s[1..].parse::<i32>().ok()?,
        _ => return None,
    })
}

pub(crate) fn record_exception(e: &Engine, detail: &str) -> R<()> {
    if e.settings()?.capture_exceptions && let Err(err) = reports::capture(e, detail) {
        e.warn(format!("CrashReport: {err}"));
    }
    e.warn(format!("Debug.LogException: {detail}"));
    Ok(())
}

pub(crate) fn install(vm: &mut Runtime, e: &Shared) {
    reports::install(vm,e);
    const A: &str = "UnityEngine.Application";
    on(vm, e, A, &["get_platform"], 0, true, |e, _, _| {
        let platform = match e.build_target {
            Some(2 | 3 | 4 | 27) => 1, // OSXPlayer
            Some(17 | 24 | 25) => 13,  // LinuxPlayer
            _ => 2,                    // WindowsPlayer
        };
        Ok(Some(Value::I32(platform)))
    });
    on(vm, e, A, &["get_isPlaying"], 0, true, |_, _, _| Ok(boolean(true)));
    on(vm, e, A, &["get_isEditor"], 0, true, |_, _, _| Ok(boolean(false)));
    on(vm, e, A, &["get_isBatchMode"], 0, true, |_, _, _| Ok(boolean(false)));
    on(vm, e, A, &["get_isFocused"], 0, true, |_, _, _| Ok(boolean(true)));
    on(vm, e, A, &["get_unityVersion"], 0, true, |e, vm, _| {
        let v = e.unity_version.clone();
        e.string(vm, &v)
    });
    for getter in ["get_productName", "get_companyName", "get_version", "get_cloudProjectId", "get_buildGUID", "get_identifier"] {
        on(vm, e, A, &[getter], 0, true, move |e, vm, _| {
            let app = &e.identity;
            let text = match getter {
                "get_productName" => Some(app.product.as_str()),
                "get_companyName" => Some(app.company.as_str()),
                "get_version" => app.version.as_deref(),
                "get_cloudProjectId" => app.cloud_project.as_deref(),
                "get_buildGUID" => app.build_guid.as_deref(),
                // The standalone Windows player uses its empty identifier.
                "get_identifier" => Some(""),
                _ => unreachable!(),
            };
            e.string(vm, text.ok_or_else(|| host(format!("Unity Application.{getter}: missing serialized setting")))?)
        });
    }
    on(vm, e, A, &["HasProLicense"], 0, true, |e, _, _| {
        Ok(boolean(e.identity.pro_build.ok_or_else(|| host("Unity BuildSettings.hasPROVersion is unavailable"))?))
    });
    on(vm, e, A, &["get_runInBackground"], 0, true, |e, _, _| Ok(boolean(e.settings()?.run_in_background)));
    on(vm, e, A, &["set_runInBackground"], 1, true, |e, _, a| {
        e.settings()?.run_in_background = bool_arg(&a[0])?;
        Ok(None)
    });
    on(vm, e, A, &["get_targetFrameRate"], 0, true, |e, _, _| Ok(Some(Value::I32(e.settings()?.target_frame_rate))));
    on(vm, e, A, &["set_targetFrameRate"], 1, true, |e, _, a| {
        e.settings()?.target_frame_rate = a[0].as_i32()?;
        Ok(None)
    });
    on(vm, e, A, &["set_backgroundLoadingPriority"], 1, true, |_, _, _| Ok(None));
    on(vm, e, A, &["get_backgroundLoadingPriority"], 0, true, |_, _, _| Ok(Some(Value::I32(2))));
    on(vm, e, A, &["get_systemLanguage"], 0, true, |_, _, _| Ok(Some(Value::I32(22)))); // Japanese
    on(vm, e, A, &["get_internetReachability"], 0, true, |_, _, _| Ok(Some(Value::I32(0))));
    on(vm, e, A, &["Quit"], 0, true, |e, _, _| {
        let mut s = e.settings()?;
        s.quit_requested = true;
        s.quit_exit_code = 0;
        Ok(None)
    });
    on(vm, e, A, &["Quit"], 1, true, |e, _, a| {
        let code = a[0].as_i32()?;
        let mut s = e.settings()?;
        s.quit_requested = true;
        s.quit_exit_code = code;
        Ok(None)
    });
    on(vm, e, A, &["CancelQuit"], 0, true, |e, _, _| {
        let mut s = e.settings()?;
        s.quit_requested = false;
        s.quit_exit_code = 0;
        Ok(None)
    });
    on(vm, e, A, &["OpenURL"], 1, true, |e, vm, a| {
        let url = text(vm, &a[0])?;
        e.warn(format!("Application.OpenURL({url}) is not opened by the player"));
        Ok(None)
    });
    log_callbacks::install(vm, e);
    on(vm, e, A, &["CanStreamedLevelBeLoaded", "CanStreamedLevelBeLoadedByName"], 1, true, |e, vm, a| Ok(boolean(super::scenes::can_stream(e, vm, &a[0])?)));
    on(vm, e, A, &["get_genuine", "get_genuineCheckAvailable"], 0, true, |_, _, _| Ok(boolean(true)));
    on(vm, e, A, &["get_installMode"], 0, true, |_, _, _| Ok(Some(Value::I32(3))));
    on(vm, e, A, &["get_sandboxType"], 0, true, |_, _, _| Ok(Some(Value::I32(1))));
    on(vm, e, A, &["get_absoluteURL"], 0, true, |e, vm, _| e.string(vm, ""));

    const T: &str = "UnityEngine.Time";
    time_precision::install(vm, e);
    let time = |name: &'static str, f: fn(&crate::native::Clock) -> Value| (name, f);
    for (name, f) in [
        time("get_time", |c| Value::F32(c.current_time() as f32)),
        time("get_timeAsDouble", |c| Value::F64(c.current_time())),
        time("get_deltaTime", |c| Value::F32(if c.in_fixed { c.fixed_delta } else { c.delta })),
        time("get_smoothDeltaTime", |c| Value::F32(c.smooth_delta)),
        time("get_unscaledTime", |c| Value::F32(c.current_unscaled_time() as f32)),
        time("get_unscaledDeltaTime", |c| Value::F32(if c.in_fixed { c.fixed_unscaled_delta() } else { c.unscaled_delta })),
        time("get_fixedTime", |c| Value::F32(c.fixed_time as f32)),
        time("get_fixedUnscaledTime", |c| Value::F32(c.fixed_unscaled_time as f32)),
        time("get_fixedDeltaTime", |c| Value::F32(c.fixed_delta)),
        time("get_fixedUnscaledDeltaTime", |c| Value::F32(c.fixed_unscaled_delta())),
        time("get_timeScale", |c| Value::F32(c.time_scale)),
        time("get_frameCount", |c| Value::I32(c.frame)),
        time("get_renderedFrameCount", |c| Value::I32(c.rendered_frames)),
        time("get_realtimeSinceStartup", |c| Value::F32(c.realtime as f32)),
        time("get_timeSinceLevelLoad", |c| Value::F32((c.current_time() - c.level_load_time) as f32)),
        time("get_maximumDeltaTime", |c| Value::F32(c.maximum_delta)),
        time("get_inFixedTimeStep", |c| Value::I32(i32::from(c.in_fixed))),
        time("get_captureFramerate", |c| Value::I32(c.capture_rate)),
    ] {
        on(vm, e, T, &[name], 0, true, move |e, _, _| Ok(Some(f(&e.clock()?))));
    }
    on(vm, e, T, &["set_timeScale"], 1, true, |e, _, a| {
        e.clock.lock().map_err(|_| crate::native::host("clock"))?.time_scale = f32_arg(&a[0])?.max(0.0);
        Ok(None)
    });
    on(vm, e, T, &["set_fixedDeltaTime"], 1, true, |e, _, a| {
        e.clock.lock().map_err(|_| crate::native::host("clock"))?.fixed_delta = f32_arg(&a[0])?.max(1e-4);
        Ok(None)
    });
    on(vm, e, T, &["set_maximumDeltaTime"], 1, true, |e, _, a| {
        let mut c = e.clock.lock().map_err(|_| crate::native::host("clock"))?;
        c.maximum_delta = f32_arg(&a[0])?.max(c.fixed_delta);
        Ok(None)
    });
    on(vm, e, T, &["set_captureFramerate"], 1, true, |e, _, a| {
        let mut clock = e.clock.lock().map_err(|_| crate::native::host("clock"))?;
        clock.capture_rate = a[0].as_i32()?.max(0);
        clock.capture_delta = if clock.capture_rate > 0 { 1.0 / clock.capture_rate as f32 } else { 0.0 };
        Ok(None)
    });

    const S: &str = "UnityEngine.Screen";
    on(vm, e, S, &["get_width"], 0, true, |e, _, _| Ok(Some(Value::I32(e.screen.lock().map(|s| s[0]).unwrap_or(1280) as i32))));
    on(vm, e, S, &["get_height"], 0, true, |e, _, _| Ok(Some(Value::I32(e.screen.lock().map(|s| s[1]).unwrap_or(720) as i32))));
    on(vm, e, S, &["get_dpi"], 0, true, |_, _, _| Ok(Some(Value::F32(96.0))));
    on(vm, e, S, &["get_fullScreen"], 0, true, |e, _, _| Ok(boolean(e.settings()?.fullscreen)));
    on(vm, e, S, &["set_fullScreen"], 1, true, |e, _, a| {
        e.settings()?.fullscreen = bool_arg(&a[0])?;
        Ok(None)
    });
    on(vm, e, S, &["get_fullScreenMode"], 0, true, |e, _, _| Ok(Some(Value::I32(if e.settings()?.fullscreen { 1 } else { 3 }))));
    on(vm, e, S, &["set_fullScreenMode"], 1, true, |e, _, a| {
        e.settings()?.fullscreen = a[0].as_i32()? != 3;
        Ok(None)
    });
    // The host owns the window size; the requested mode is recorded.
    for arity in [2, 3, 4] {
        on(vm, e, S, &["SetResolution"], arity, true, move |e, _, a| {
            if arity >= 3 {
                let full = match &a[2] {
                    Value::I32(v) => *v != 0 && *v != 3,
                    _ => false,
                };
                e.settings()?.fullscreen = full;
            }
            Ok(None)
        });
    }
    on(vm, e, S, &["get_currentResolution_Injected", "INTERNAL_get_currentResolution"], 1, true, |e, vm, a| {
        let current = e.gfx()?.main_window.0;
        let s = display_mode(e, current)?.system;
        let v = e.layouts.make(vm, "UnityEngine.Resolution", &[s[0] as f32, s[1] as f32, 60.0, 1.0])?;
        put(vm, &a[0], v)?;
        Ok(None)
    });
    on(vm, e, S, &["get_resolutions"], 0, true, |e, vm, _| {
        let id = e.gfx()?.main_window.0;
        resolutions(e, vm, id)
    });
    on(vm, e, S, &["get_sleepTimeout", "GetScreenOrientation", "get_orientation"], 0, true, |_, _, _| Ok(Some(Value::I32(0))));
    on(vm, e, S, &["set_sleepTimeout", "RequestOrientation", "set_orientation"], 1, true, |_, _, _| Ok(None));

    const D: &str = "UnityEngine.DebugLogHandler";
    if e.unity_version == "2017.4.24f1" {
        // EC UnityPlayer RVA 0x660600: ignore null and a lone CR; replace
        // CRLF with LF before writing the UTF-8 string with the "%s" sink.
        on(vm, e, "UnityEngine.UnityLogWriter", &["WriteStringToUnityLog"], 1, true, |e, vm, a| {
            if a[0].is_null() {
                return Ok(None);
            }
            let message = text(vm, &a[0])?;
            let message = message.split('\0').next().unwrap_or_default();
            if message != "\r" {
                let mut log = crate::native::lock(&e.log, "UnityLogWriter")?;
                if log.len() < 10_000 {
                    log.push(message.replace("\r\n", "\n"));
                }
            }
            Ok(None)
        });
    }
    on(vm, e, "UnityEngine.UnityLogWriter", &["WriteStringToUnityLogImpl"], 1, true, |e, vm, a| {
        let message = text(vm, &a[0])?;
        let mut log = crate::native::lock(&e.log, "UnityLogWriter")?;
        if log.len() < 10_000 {
            log.push(message);
        }
        Ok(None)
    });
    let exact_repeated_logs = crate::player_objects::win64_mono_scene17(
        vm, &e.unity_version, e.build_target.unwrap_or(-1),
    ).is_some();
    let log = move |e: &Engine, vm: &mut Runtime, level: &Value, msg: &Value| -> R<Option<Value>> {
        let m = if msg.is_null() { String::new() } else { text(vm, msg)? };
        let kind = match level.as_i32().unwrap_or(3) {
            0 => "Error",
            1 => "Assert",
            2 => "Warning",
            4 => "Exception",
            _ => "Log",
        };
        let message = format!("Debug.{kind}: {m}");
        if exact_repeated_logs {
            let mut log = crate::native::lock(&e.log, "Debug log")?;
            if log.len() < 10_000 {
                log.push(message);
            }
        } else {
            e.warn(message);
        }
        log_callbacks::notify(e, vm, &m, "", level.as_i32()?)?;
        Ok(None)
    };
    on(vm, e, D, &["Internal_Log"], 3, true, move |e, vm, a| log(e, vm, &a[0], &a[1]));
    on(vm, e, D, &["Internal_Log"], 4, true, move |e, vm, a| log(e, vm, &a[0], &a[2]));
    on(vm, e, D, &["Internal_LogException"], 2, true, |e, vm, a| {
        let (ty, msg, stack) = match vm.exception_summary(a[0].as_object()?) {
            Ok(s) => s,
            Err(_) => {
                let ty = vm.runtime_type(&a[0]).map(|t| vm.type_name(&t).unwrap_or_default()).unwrap_or_default();
                let msg = vm.get_field(a[0].as_object()?, "_message").ok().and_then(|m| text(vm, &m).ok()).unwrap_or_default();
                (ty, msg, Vec::new())
            }
        };
        let trace: String = stack.iter().take(12).map(|l| format!("\n  at {l}")).collect();
        let detail = format!("{ty}: {msg}{trace}");
        record_exception(e, &detail)?;
        log_callbacks::notify(e, vm, &format!("{ty}: {msg}"), &trace, 4)?;
        Ok(None)
    });
    const DBG: &str = "UnityEngine.Debug";
    if let Some(module) = crate::player::legacy5::original_engine(vm, &e.unity_version)
        && let Ok(handle) = vm.find_method(module, DBG, "Internal_Log", 3)
        && let Ok(assembly) = vm.assembly(module)
        && let Some(object) = assembly.type_def_by_name("UnityEngine.Object")
        && let Ok(method) = assembly.method(handle.token)
    {
        use crysirror_dotnet::clr::metadata::TypeSig;
        if super::matches_static_icall(method, &[TypeSig::I4, TypeSig::String, TypeSig::Class(object)], &TypeSig::Void) {
            on(vm, e, DBG, &["Internal_Log"], 3, true, move |e, vm, a| log(e, vm, &a[0], &a[1]));
        }
    }
    on(vm, e, DBG, &["get_isDebugBuild"], 0, true, |_, _, _| Ok(boolean(false)));
    on(vm, e, DBG, &["get_developerConsoleVisible"], 0, true, |_, _, _| Ok(boolean(false)));
    on(vm, e, DBG, &["set_developerConsoleVisible"], 1, true, |_, _, _| Ok(None));
    on(vm, e, DBG, &["Break", "ClearDeveloperConsole"], 0, true, |_, _, _| Ok(None));
    on(vm, e, DBG, &["DrawLine_Injected", "INTERNAL_CALL_DrawLine"], 5, true, |_, _, _| Ok(None));
    on(vm, e, DBG, &["DrawRay_Injected", "INTERNAL_CALL_DrawRay"], 5, true, |_, _, _| Ok(None));

    super::quality::install(vm, e);
    super::format_utility::install(vm, e);
    super::tilemap::install(vm, e);
    device::install(vm, e);

    const SI: &str = "UnityEngine.SystemInfo";
    let ints: [(&[&str], i32); 12] = [
        (&["GetGraphicsShaderLevel", "get_graphicsShaderLevel"], 50),
        (&["GetProcessorCount", "get_processorCount"], std::thread::available_parallelism().map_or(1, |n| n.get() as i32)),
        (&["GetPhysicalMemoryMB", "get_systemMemorySize"], 16384),
        (&["GetGraphicsMemorySize", "get_graphicsMemorySize"], 8192),
        (&["GetMaxTextureSize", "get_maxTextureSize"], 16384),
        (&["GetMaxCubemapSize", "get_maxCubemapSize"], 16384),
        (&["SupportedRenderTargetCount", "get_supportedRenderTargetCount"], 8),
        (&["SupportedRandomWriteTargetCount"], 8),
        (&["GetDeviceType", "get_deviceType"], 3),
        (&["GetOperatingSystemFamily", "get_operatingSystemFamily"], 2),
        (&["GetGraphicsDeviceType", "get_graphicsDeviceType"], 2),
        (&["GetNPOTSupport", "get_npotSupport", "GetCopyTextureSupport", "get_copyTextureSupport"], 31),
    ];
    for (names, v) in ints {
        on(vm, e, SI, names, 0, true, move |_, _, _| Ok(Some(Value::I32(v))));
    }
    for (names, v) in [
        (&["GetDeviceName", "get_deviceName"][..], "CRYSIRROR"),
        (&["GetDeviceModel", "get_deviceModel"], "CrySirror"),
        (&["GetGraphicsDeviceName", "get_graphicsDeviceName"], "CrySirror wgpu"),
        (&["GetGraphicsDeviceVendor", "get_graphicsDeviceVendor"], "CrySirror"),
        (&["GetGraphicsDeviceVersion", "get_graphicsDeviceVersion"], "Direct3D 11.0 [level 11.1]"),
        (&["GetOperatingSystem", "get_operatingSystem"], "Windows 10  (10.0.0) 64bit"),
        (&["GetProcessorType", "get_processorType"], "CrySirror CPU"),
        (&["GetDeviceUniqueIdentifier", "get_deviceUniqueIdentifier"], VIRTUAL_DEVICE_ID),
    ] {
        on(vm, e, SI, names, 0, true, move |e, vm, _| e.string(vm, v));
    }
    // Unity 5.1 Win64 31e120 is shared by both getters. 5.2 and 5.3
    // analytics tail-call SystemInfo (617e80 / 687f20). Keep the same
    // virtual identity; Windows has no mobile ad tracking provider.
    const VIRTUAL_DEVICE_ID: &str = "00000000000000000000000000000000";
    if e.unity_version == "5.1.5f1" {
        on(vm,e,SI,&["get_cleanDeviceUniqueIdentifier"],0,true,|e,vm,_| e.string(vm,VIRTUAL_DEVICE_ID));
    }
    if e.build_target == Some(19) && matches!(e.unity_version.as_str(), "5.2.5f1" | "5.3.8f2") {
        const A: &str = "UnityEngine.Analytics.UnityAnalyticsManager";
        on(vm,e,A,&["get_deviceUniqueIdentifier"],0,true,|e,vm,_| e.string(vm,VIRTUAL_DEVICE_ID));
        on(vm,e,A,&["get_unityAdsId"],0,true,|e,vm,_| e.string(vm,""));
        on(vm,e,A,&["get_unityAdsTrackingEnabled"],0,true,|_,_,_| Ok(boolean(false)));
    }
    for name in [
        "SupportsImageEffects", "get_supportsImageEffects",
        "SupportsRenderTextures", "get_supportsRenderTextures", "Supports3DTextures", "get_supports3DTextures",
        "Supports2DArrayTextures", "get_supports2DArrayTextures", "SupportsShadows", "get_supportsShadows",
        "SupportsInstancing", "get_supportsInstancing", "SupportsMotionVectors", "get_supportsMotionVectors",
        "SupportsCubemapArrayTextures", "SupportsAsyncCompute", "SupportsGPUFence", "get_supportsAsyncGPUReadback",
        "SupportsAsyncGPUReadback", "UsesReversedZBuffer", "get_usesReversedZBuffer",
    ] {
        on(vm, e, SI, &[name], 0, true, |_, _, _| Ok(boolean(true)));
    }
    // The bounded DXBC path lacks sampling and other operations required by general compute.
    for name in ["SupportsComputeShaders", "get_supportsComputeShaders"] {
        on(vm, e, SI, &[name], 0, true, |_, _, _| Ok(boolean(super::compute::GENERAL_COMPUTE)));
    }
    on(vm, e, SI, &["HasRenderTextureNative", "SupportsRenderTextureFormat", "SupportsTextureFormatNative", "SupportsTextureFormat"], 1, true, |_, _, _| Ok(boolean(true)));
    on(vm, e, SI, &["IsFormatSupported"], 2, true, |_, _, _| Ok(boolean(true)));
    on(vm, e, SI, &["GetCompatibleFormat"], 2, true, |_, _, a| Ok(Some(a[0].clone())));
    on(vm, e, SI, &["GetGraphicsFormat"], 1, true, |_, _, a| Ok(Some(Value::I32(if a[0].as_i32()? == 0 { 8 } else { 48 }))));
    on(vm, e, SI, &["get_graphicsMultiThreaded", "GetGraphicsMultiThreaded"], 0, true, |_, _, _| Ok(boolean(false)));

    const CU: &str = "UnityEngine.Cursor";
    on(vm, e, CU, &["get_visible"], 0, true, |e, _, _| Ok(boolean(e.settings()?.cursor_visible)));
    on(vm, e, CU, &["set_visible"], 1, true, |e, _, a| {
        e.settings()?.cursor_visible = bool_arg(&a[0])?;
        Ok(None)
    });
    on(vm, e, CU, &["get_lockState"], 0, true, |e, _, _| Ok(Some(Value::I32(e.settings()?.cursor_lock))));
    on(vm, e, CU, &["set_lockState"], 1, true, |e, _, a| {
        e.settings()?.cursor_lock = a[0].as_i32()?;
        Ok(None)
    });
    on(vm, e, CU, &["SetCursor_Injected", "INTERNAL_CALL_SetCursor"], 3, true, |_, _, _| Ok(None));

    const RA: &str = "UnityEngine.Random";
    on(vm, e, RA, &["InitState"], 1, true, |e, _, a| {
        e.settings()?.random = seed(a[0].as_i32()? as u32);
        Ok(None)
    });
    on(vm, e, RA, &["get_seed"], 0, true, |e, _, _| Ok(Some(Value::I32(e.settings()?.random[0] as i32))));
    on(vm, e, RA, &["set_seed"], 1, true, |e, _, a| {
        e.settings()?.random = seed(a[0].as_i32()? as u32);
        Ok(None)
    });
    on(vm, e, RA, &["Range"], 2, true, |e, _, a| {
        let (lo, hi) = (f32_arg(&a[0])?, f32_arg(&a[1])?);
        let t = unit(&mut e.settings()?.random);
        Ok(Some(Value::F32(lo + (hi - lo) * t)))
    });
    on(vm, e, RA, &["RandomRangeInt"], 2, true, |e, _, a| {
        let (lo, hi) = (a[0].as_i32()?, a[1].as_i32()?);
        if lo == hi {
            return Ok(Some(Value::I32(lo)));
        }
        let (min, max) = if lo < hi { (lo, hi) } else { (hi, lo) };
        let span = (i64::from(max) - i64::from(min)) as u64;
        let r = u64::from(next(&mut e.settings()?.random)) % span;
        Ok(Some(Value::I32((i64::from(min) + r as i64) as i32)))
    });
    on(vm, e, RA, &["get_value"], 0, true, |e, _, _| Ok(Some(Value::F32(unit(&mut e.settings()?.random)))));
    on(vm, e, RA, &["get_insideUnitSphere_Injected", "INTERNAL_get_insideUnitSphere"], 1, true, |e, vm, a| {
        let v = loop {
            let mut s = e.settings()?;
            let v = Vec3::new(unit(&mut s.random), unit(&mut s.random), unit(&mut s.random)) * 2.0 - Vec3::ONE;
            if v.length_squared() <= 1.0 {
                break v;
            }
        };
        e.layouts.put_vec3(vm, &a[0], v)?;
        Ok(None)
    });
    on(vm, e, RA, &["get_onUnitSphere_Injected", "INTERNAL_get_onUnitSphere"], 1, true, |e, vm, a| {
        let mut s = e.settings()?;
        let z = unit(&mut s.random) * 2.0 - 1.0;
        let t = unit(&mut s.random) * std::f32::consts::TAU;
        drop(s);
        let r = (1.0 - z * z).max(0.0).sqrt();
        e.layouts.put_vec3(vm, &a[0], Vec3::new(r * t.cos(), r * t.sin(), z))?;
        Ok(None)
    });
    on(vm, e, RA, &["GetRandomUnitCircle"], 1, true, |e, vm, a| {
        let mut s = e.settings()?;
        let r = unit(&mut s.random).sqrt();
        let t = unit(&mut s.random) * std::f32::consts::TAU;
        drop(s);
        e.layouts.put_vec2(vm, &a[0], Vec2::new(r * t.cos(), r * t.sin()))?;
        Ok(None)
    });
    on(vm, e, RA, &["get_rotation_Injected", "INTERNAL_get_rotation", "get_rotationUniform_Injected", "INTERNAL_get_rotationUniform"], 1, true, |e, vm, a| {
        let mut s = e.settings()?;
        let (u1, u2, u3) = (unit(&mut s.random), unit(&mut s.random), unit(&mut s.random));
        drop(s);
        let (a1, b1) = ((1.0 - u1).sqrt(), u1.sqrt());
        let t = std::f32::consts::TAU;
        let q = Quat::from_xyzw(a1 * (t * u2).sin(), a1 * (t * u2).cos(), b1 * (t * u3).sin(), b1 * (t * u3).cos());
        e.layouts.put_quat(vm, &a[0], q)?;
        Ok(None)
    });
    on(vm, e, RA, &["get_state_Injected"], 1, true, |e, vm, a| {
        let st = e.settings()?.random;
        let v = e.layouts.make(vm, "UnityEngine.Random+State", &st.map(|x| x as i32 as f32))?;
        put(vm, &a[0], v)?;
        Ok(None)
    });
    on(vm, e, RA, &["set_state_Injected"], 1, true, |e, vm, a| {
        let c = e.layouts.read(vm, "UnityEngine.Random+State", &a[0])?;
        e.settings()?.random = [c[0] as i32 as u32, c[1] as i32 as u32, c[2] as i32 as u32, c[3] as i32 as u32];
        Ok(None)
    });

    // The player exposes no network interfaces to the guest.
    let engine = e.clone();
    vm.bind(
        crysirror_dotnet::clr::runtime::MethodKey::new("System.Net.NetworkInformation.NetworkInterface", "GetAllNetworkInterfaces", &[], true),
        move |vm, _| {
            let ty = engine.managed_type(vm, "System.Net.NetworkInformation.NetworkInterface")?;
            Ok(Some(Value::Object(vm.new_array(ty, Vec::new())?)))
        },
    );
    // No editor/profiler connection exists in a standalone CrySirror player.
    const PC: &str = "UnityEngine.PlayerConnectionInternal";
    for (name, arity) in [("Initialize", 0), ("SendMessage", 3), ("Poll", 0), ("RegisterInternal", 1), ("UnregisterInternal", 1), ("DisconnectAll", 0)] {
        on(vm, e, PC, &[name], arity, true, |_, _, _| Ok(None));
        on(vm, e, PC, &[name], arity, false, |_, _, _| Ok(None));
    }
    for name in ["IsConnected", "TrySendMessage"] {
        for arity in [0, 3] {
            on(vm, e, PC, &[name], arity, true, |_, _, _| Ok(boolean(false)));
            on(vm, e, PC, &[name], arity, false, |_, _, _| Ok(boolean(false)));
        }
    }
    for name in ["UnityEngine.IPlayerEditorConnectionNative.Initialize", "UnityEngine.IPlayerEditorConnectionNative.Poll", "UnityEngine.IPlayerEditorConnectionNative.DisconnectAll"] {
        on(vm, e, PC, &[name], 0, false, |_, _, _| Ok(None));
    }
    display_calls(vm, e);
    const CU2: &str = "UnityEngine.ColorUtility";
    on(vm, e, CU2, &["DoTryParseHtmlColor"], 2, true, |e, vm, a| {
        let s = text(vm, &a[0])?;
        let Some(c) = html_color(&s) else { return Ok(boolean(false)) };
        let v = e.layouts.make(vm, "UnityEngine.Color32", &c.map(f32::from))?;
        put(vm, &a[1], v)?;
        Ok(boolean(true))
    });
    input(vm, e);
    math(vm, e);
}

/// `ColorUtility.TryParseHtmlString`: #RGB, #RGBA, #RRGGBB, #RRGGBBAA and
/// the named colors Unity accepts.
pub(crate) fn html_color(s: &str) -> Option<[u8; 4]> {
    let named = [
        ("red", [255, 0, 0, 255]), ("cyan", [0, 255, 255, 255]), ("blue", [0, 0, 255, 255]),
        ("darkblue", [0, 0, 160, 255]), ("lightblue", [173, 216, 230, 255]), ("purple", [128, 0, 128, 255]),
        ("yellow", [255, 255, 0, 255]), ("lime", [0, 255, 0, 255]), ("fuchsia", [255, 0, 255, 255]),
        ("white", [255, 255, 255, 255]), ("silver", [192, 192, 192, 255]), ("grey", [128, 128, 128, 255]),
        ("black", [0, 0, 0, 255]), ("orange", [255, 165, 0, 255]), ("brown", [165, 42, 42, 255]),
        ("maroon", [128, 0, 0, 255]), ("green", [0, 128, 0, 255]), ("olive", [128, 128, 0, 255]),
        ("navy", [0, 0, 128, 255]), ("teal", [0, 128, 128, 255]), ("aqua", [0, 255, 255, 255]),
        ("magenta", [255, 0, 255, 255]),
    ];
    let t = s.trim();
    if let Some(&(_, c)) = named.iter().find(|(n, _)| n.eq_ignore_ascii_case(t)) {
        return Some(c);
    }
    let hex = t.strip_prefix('#')?;
    let nib = |c: u8| (c as char).to_digit(16).map(|v| v as u8);
    let b = hex.as_bytes();
    let short = |i: usize| nib(b[i]).map(|v| v * 17);
    let long = |i: usize| Some(nib(b[i])? * 16 + nib(b[i + 1])?);
    Some(match b.len() {
        3 => [short(0)?, short(1)?, short(2)?, 255],
        4 => [short(0)?, short(1)?, short(2)?, short(3)?],
        6 => [long(0)?, long(2)?, long(4)?, 255],
        8 => [long(0)?, long(2)?, long(4)?, long(6)?],
        _ => return None,
    })
}

fn input(vm: &mut Runtime, e: &Shared) {
    native_events::install(vm, e);
    input6::install(vm, e);
    const I: &str = "UnityEngine.Input";
    on(vm, e, I, &["GetKeyInt", "GetKey"], 1, true, |e, vm, a| {
        let code = match &a[0] {
            Value::I32(c) => *c,
            v => key_code(&text(vm, v)?).unwrap_or(-1),
        };
        Ok(boolean(e.input()?.keys.contains(&code)))
    });
    on(vm, e, I, &["GetKeyDownInt", "GetKeyDown"], 1, true, |e, vm, a| {
        let code = match &a[0] {
            Value::I32(c) => *c,
            v => key_code(&text(vm, v)?).unwrap_or(-1),
        };
        Ok(boolean(e.input()?.keys_down.contains(&code)))
    });
    on(vm, e, I, &["GetKeyUpInt", "GetKeyUp"], 1, true, |e, vm, a| {
        let code = match &a[0] {
            Value::I32(c) => *c,
            v => key_code(&text(vm, v)?).unwrap_or(-1),
        };
        Ok(boolean(e.input()?.keys_up.contains(&code)))
    });
    for (name, set) in [("GetKeyString", 0), ("GetKeyDownString", 1), ("GetKeyUpString", 2)] {
        on(vm, e, I, &[name], 1, true, move |e, vm, a| {
            let code = key_code(&text(vm, &a[0])?).unwrap_or(-1);
            let i = e.input()?;
            Ok(boolean(match set {
                0 => i.keys.contains(&code),
                1 => i.keys_down.contains(&code),
                _ => i.keys_up.contains(&code),
            }))
        });
    }
    for (name, which) in [("GetMouseButton", 0), ("GetMouseButtonDown", 1), ("GetMouseButtonUp", 2)] {
        on(vm, e, I, &[name], 1, true, move |e, _, a| {
            let b = a[0].as_i32()?;
            if !(0..3).contains(&b) { return Ok(boolean(false)); }
            let b = b as usize;
            let i = e.input()?;
            Ok(boolean(match which {
                0 => i.buttons[b],
                1 => i.pressed[b],
                _ => i.released[b],
            }))
        });
    }
    if let Some(target) = input_frame::direct_mouse_position(vm, &e.unity_version) {
        on(vm, e, I, &[&target], 0, true, |e, vm, _| {
            let m = e.input()?.mouse;
            e.layouts.new_vec3(vm, m.extend(0.)).map(Some)
        });
    }
    on(vm, e, I, &["get_mousePosition_Injected", "INTERNAL_get_mousePosition"], 1, true, |e, vm, a| {
        let m = e.input()?.mouse;
        e.layouts.put_vec3(vm, &a[0], Vec3::new(m.x, m.y, 0.0))?;
        Ok(None)
    });
    on(vm, e, I, &["get_mouseScrollDelta_Injected", "INTERNAL_get_mouseScrollDelta"], 1, true, |e, vm, a| {
        let s = e.input()?.scroll;
        e.layouts.put_vec2(vm, &a[0], s)?;
        Ok(None)
    });
    on(vm, e, I, &["get_anyKey"], 0, true, |e, _, _| {
        let i = e.input()?;
        Ok(boolean(!i.keys.is_empty() || i.buttons.iter().any(|b| *b)))
    });
    on(vm, e, I, &["get_anyKeyDown"], 0, true, |e, _, _| {
        let i = e.input()?;
        Ok(boolean(!i.keys_down.is_empty() || i.pressed.iter().any(|b| *b)))
    });
    ime::install(vm, e);
    for (name, raw) in [("GetAxis", false), ("GetAxisRaw", true)] {
        on(vm, e, I, &[name], 1, true, move |e, vm, a| {
            let axis = text(vm, &a[0])?;
            Ok(Some(Value::F32(e.input()?.axis_value(&axis, raw)?)))
        });
    }
    for (index, name) in ["GetButton", "GetButtonDown", "GetButtonUp"].into_iter().enumerate() {
        on(vm, e, I, &[name], 1, true, move |e, vm, a| {
            let axis = text(vm, &a[0])?;
            Ok(boolean(e.input()?.axis_button(&axis, index)?))
        });
    }
    on(vm, e, I, &["get_touchCount"], 0, true, |_, _, _| Ok(Some(Value::I32(0))));
    on(vm, e, I, &["get_mousePresent"], 0, true, |_, _, _| Ok(boolean(true)));
    on(vm, e, I, &["get_touchSupported", "get_touchPressureSupported", "get_multiTouchEnabled", "get_simulateMouseWithTouches", "get_imeIsSelected"], 0, true, |_, _, _| Ok(boolean(false)));
    on(vm, e, I, &["set_multiTouchEnabled", "set_simulateMouseWithTouches"], 1, true, |_, _, _| Ok(None));
    on(vm, e, I, &["ResetInputAxes"], 0, true, |e, _, _| {
        e.input()?.reset_axes();
        Ok(None)
    });
    on(vm, e, I, &["GetJoystickNames"], 0, true, |e, vm, _| {
        let names = e.input()?.tracking.names();
        Ok(Some(crate::player_bindings::string_array(vm, names.into_iter())?))
    });
    on(vm, e, I, &["get_acceleration_Injected", "INTERNAL_get_acceleration"], 1, true, |e, vm, a| {
        e.layouts.put_vec3(vm, &a[0], Vec3::ZERO)?;
        Ok(None)
    });
}

fn math(vm: &mut Runtime, e: &Shared) {
    const M: &str = "UnityEngine.Mathf";
    on(vm, e, M, &["ClosestPowerOfTwo"], 1, true, |_, _, a| {
        let v = a[0].as_i32()?.max(1) as u32;
        let hi = v.next_power_of_two();
        let lo = hi >> 1;
        Ok(Some(Value::I32(if lo > 0 && v - lo < hi - v { lo } else { hi } as i32)))
    });
    on(vm, e, M, &["NextPowerOfTwo"], 1, true, |_, _, a| Ok(Some(Value::I32((a[0].as_i32()?.max(0) as u32).next_power_of_two() as i32))));
    on(vm, e, M, &["IsPowerOfTwo"], 1, true, |_, _, a| Ok(boolean((a[0].as_i32()? as u32).is_power_of_two())));
    on(vm, e, M, &["GammaToLinearSpace"], 1, true, |_, _, a| {
        let c = f32_arg(&a[0])?;
        Ok(Some(Value::F32(if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) })))
    });
    on(vm, e, M, &["LinearToGammaSpace"], 1, true, |_, _, a| {
        let c = f32_arg(&a[0])?;
        Ok(Some(Value::F32(if c <= 0.0031308 { c * 12.92 } else { 1.055 * c.powf(1.0 / 2.4) - 0.055 })))
    });
    on(vm, e, M, &["PerlinNoise"], 2, true, |_, _, a| Ok(Some(Value::F32(perlin(f32_arg(&a[0])?, f32_arg(&a[1])?)))));
    on(vm, e, M, &["FloatToHalf"], 1, true, |_, _, a| Ok(Some(Value::I32(i32::from(f32_to_half(f32_arg(&a[0])?))))));
    on(vm, e, M, &["HalfToFloat"], 1, true, |_, _, a| Ok(Some(Value::F32(half_to_f32(a[0].as_i32()? as u16)))));

    const QN: &str = "UnityEngine.Quaternion";
    use legacy_math::{F32, VEC3, value_result};
    value_result(vm, e, QN, &["Inverse_Injected", "INTERNAL_CALL_Inverse"], &[QN], |e, vm, a| {
        let q = e.layouts.quat(vm, &a[0])?;
        Ok(q.inverse().to_array())
    });
    for (names, slerp, clamp) in [
        (&["Slerp_Injected", "INTERNAL_CALL_Slerp"][..], true, true),
        (&["SlerpUnclamped_Injected", "INTERNAL_CALL_SlerpUnclamped"], true, false),
        (&["Lerp_Injected", "INTERNAL_CALL_Lerp"], false, true),
        (&["LerpUnclamped_Injected", "INTERNAL_CALL_LerpUnclamped"], false, false),
    ] {
        value_result(vm, e, QN, names, &[QN, QN, F32], move |e, vm, a| {
            let p = e.layouts.quat(vm, &a[0])?;
            let q = e.layouts.quat(vm, &a[1])?;
            let t = f32_arg(&a[2])?;
            let t = if clamp { t.clamp(0.0, 1.0) } else { t };
            let r = if slerp { p.slerp(q, t) } else { p.lerp(if p.dot(q) < 0.0 { -q } else { q }, t).normalize() };
            Ok(r.to_array())
        });
    }
    // The original AxisAngle takes the axis first and the angle in radians.
    // The later AngleAxis takes degrees first. Keep their ABIs distinct.
    if e.unity_version.starts_with("1.") || e.unity_version.starts_with("2.") {
        legacy_math::direct_result(vm, e, QN, "AxisAngle", &[VEC3, F32], |e, vm, a| {
            let axis = e.layouts.vec3(vm, &a[0])?.normalize_or_zero();
            let angle = f32_arg(&a[1])?;
            let q = if axis == Vec3::ZERO { Quat::IDENTITY } else { Quat::from_axis_angle(axis, angle) };
            Ok(q.to_array())
        });
    }
    value_result(vm, e, QN, &["AngleAxis_Injected", "INTERNAL_CALL_AngleAxis"], &[F32, VEC3], |e, vm, a| {
        let angle = f32_arg(&a[0])?.to_radians();
        let axis = e.layouts.vec3(vm, &a[1])?.normalize_or_zero();
        let q = if axis == Vec3::ZERO { Quat::IDENTITY } else { Quat::from_axis_angle(axis, angle) };
        Ok(q.to_array())
    });
    value_result(vm, e, QN, &["FromToRotation_Injected", "INTERNAL_CALL_FromToRotation"], &[VEC3, VEC3], |e, vm, a| {
        let f = e.layouts.vec3(vm, &a[0])?.normalize_or_zero();
        let t = e.layouts.vec3(vm, &a[1])?.normalize_or_zero();
        Ok(Quat::from_rotation_arc(f, t).to_array())
    });
    value_result(vm, e, QN, &["LookRotation_Injected", "INTERNAL_CALL_LookRotation"], &[VEC3, VEC3], |e, vm, a| {
        let f = e.layouts.vec3(vm, &a[0])?;
        let u = e.layouts.vec3(vm, &a[1])?;
        let q = if f.length_squared() < 1e-12 { Quat::IDENTITY } else { look_rotation(f, u) };
        Ok(q.to_array())
    });
    on(vm, e, QN, &["Internal_FromEulerRad_Injected", "INTERNAL_CALL_Internal_FromEulerRad"], 2, true, |e, vm, a| {
        let v = e.layouts.vec3(vm, &a[0])?;
        e.layouts.put_quat(vm, &a[1], Quat::from_euler(EulerRot::YXZ, v.y, v.x, v.z))?;
        Ok(None)
    });
    on(vm, e, QN, &["Internal_ToEulerRad_Injected", "INTERNAL_CALL_Internal_ToEulerRad"], 2, true, |e, vm, a| {
        let q = e.layouts.quat(vm, &a[0])?;
        let d = euler(q);
        e.layouts.put_vec3(vm, &a[1], Vec3::new(d.x.to_radians(), d.y.to_radians(), d.z.to_radians()))?;
        Ok(None)
    });
    on(vm, e, QN, &["Internal_ToAxisAngleRad_Injected", "INTERNAL_CALL_Internal_ToAxisAngleRad"], 3, true, |e, vm, a| {
        let q = e.layouts.quat(vm, &a[0])?;
        let (axis, angle) = q.normalize().to_axis_angle();
        e.layouts.put_vec3(vm, &a[1], axis)?;
        put(vm, &a[2], Value::F32(angle))?;
        Ok(None)
    });

    const V3: &str = "UnityEngine.Vector3";
    on(vm, e, V3, &["Slerp_Injected", "INTERNAL_CALL_Slerp", "SlerpUnclamped_Injected", "INTERNAL_CALL_SlerpUnclamped"], 4, true, |e, vm, a| {
        let p = e.layouts.vec3(vm, &a[0])?;
        let q = e.layouts.vec3(vm, &a[1])?;
        let t = f32_arg(&a[2])?;
        let (lp, lq) = (p.length(), q.length());
        let r = if lp < 1e-6 || lq < 1e-6 {
            p.lerp(q, t)
        } else {
            let rot = Quat::from_rotation_arc(p / lp, q / lq);
            Quat::IDENTITY.slerp(rot, t) * (p / lp) * (lp + (lq - lp) * t)
        };
        e.layouts.put_vec3(vm, &a[3], r)?;
        Ok(None)
    });
    on(vm, e, V3, &["RotateTowards_Injected", "INTERNAL_CALL_RotateTowards"], 5, true, |e, vm, a| {
        let cur = e.layouts.vec3(vm, &a[0])?;
        let tgt = e.layouts.vec3(vm, &a[1])?;
        let max_rad = f32_arg(&a[2])?;
        let max_mag = f32_arg(&a[3])?;
        let (lc, lt) = (cur.length(), tgt.length());
        let angle = if lc > 1e-6 && lt > 1e-6 { (cur / lc).angle_between(tgt / lt) } else { 0.0 };
        let t = if angle > 1e-6 { (max_rad / angle).min(1.0) } else { 1.0 };
        let dir = if lc > 1e-6 && lt > 1e-6 { Quat::IDENTITY.slerp(Quat::from_rotation_arc(cur / lc, tgt / lt), t) * (cur / lc) } else { tgt.normalize_or_zero() };
        let mag = lc + (lt - lc).clamp(-max_mag, max_mag);
        e.layouts.put_vec3(vm, &a[4], dir * mag)?;
        Ok(None)
    });

    const MX: &str = "UnityEngine.Matrix4x4";
    value_result(vm, e, MX, &["Inverse_Injected", "INTERNAL_CALL_Inverse"], &[MX], |e, vm, a| {
        let m = e.layouts.mat4(vm, &a[0])?;
        Ok(m.inverse().to_cols_array())
    });
    value_result(vm, e, MX, &["Transpose_Injected", "INTERNAL_CALL_Transpose"], &[MX], |e, vm, a| {
        let m = e.layouts.mat4(vm, &a[0])?;
        Ok(m.transpose().to_cols_array())
    });
    value_result(vm, e, MX, &["TRS_Injected", "INTERNAL_CALL_TRS"], &[VEC3, QN, VEC3], |e, vm, a| {
        let p = e.layouts.vec3(vm, &a[0])?;
        let q = e.layouts.quat(vm, &a[1])?;
        let s = e.layouts.vec3(vm, &a[2])?;
        Ok(Mat4::from_scale_rotation_translation(s, q, p).to_cols_array())
    });
    value_result(vm, e, MX, &["Ortho_Injected", "INTERNAL_CALL_Ortho"], &[F32; 6], |_, _, a| {
        let f: Vec<f32> = a[..6].iter().map(f32_arg).collect::<R<_>>()?;
        Ok(Mat4::orthographic_rh_gl(f[0], f[1], f[2], f[3], f[4], f[5]).to_cols_array())
    });
    value_result(vm, e, MX, &["Perspective_Injected", "INTERNAL_CALL_Perspective"], &[F32; 4], |_, _, a| {
        let f: Vec<f32> = a[..4].iter().map(f32_arg).collect::<R<_>>()?;
        Ok(Mat4::perspective_rh_gl(f[0].to_radians(), f[1], f[2], f[3]).to_cols_array())
    });
    on(vm, e, MX, &["GetRotation_Injected"], 2, true, |e, vm, a| {
        let m = e.layouts.mat4(vm, &a[0])?;
        let (_, r, _) = m.to_scale_rotation_translation();
        e.layouts.put_quat(vm, &a[1], r)?;
        Ok(None)
    });
    on(vm, e, MX, &["GetLossyScale_Injected"], 2, true, |e, vm, a| {
        let m = e.layouts.mat4(vm, &a[0])?;
        let (s, _, _) = m.to_scale_rotation_translation();
        e.layouts.put_vec3(vm, &a[1], s)?;
        Ok(None)
    });
    on(vm, e, MX, &["GetDeterminant_Injected", "INTERNAL_CALL_Determinant"], 1, true, |e, vm, a| {
        let m = e.layouts.mat4(vm, &a[0])?;
        Ok(Some(Value::F32(m.determinant())))
    });
    on(vm, e, MX, &["INTERNAL_get_rotation"], 1, false, |e, vm, a| {
        let m = e.layouts.mat4(vm, &a[0])?;
        let (_, r, _) = m.to_scale_rotation_translation();
        e.layouts.put_quat(vm, &a[1], r)?;
        Ok(None)
    });
    on(vm, e, MX, &["INTERNAL_get_lossyScale"], 1, false, |e, vm, a| {
        let m = e.layouts.mat4(vm, &a[0])?;
        let (s, _, _) = m.to_scale_rotation_translation();
        e.layouts.put_vec3(vm, &a[1], s)?;
        Ok(None)
    });
    let _ = bool_arg;
}

/// `Mathf.PerlinNoise`: the reference improved noise in the plane z = 0, on
/// absolute coordinates, scaled to about [0, 1] (2019.4 0x7580e0).
pub(super) fn perlin(x: f32, y: f32) -> f32 {
    const P: [u8; 256] = [
        151, 160, 137, 91, 90, 15, 131, 13, 201, 95, 96, 53, 194, 233, 7, 225, 140, 36, 103, 30, 69, 142, 8, 99, 37, 240, 21, 10, 23, 190, 6, 148,
        247, 120, 234, 75, 0, 26, 197, 62, 94, 252, 219, 203, 117, 35, 11, 32, 57, 177, 33, 88, 237, 149, 56, 87, 174, 20, 125, 136, 171, 168, 68, 175,
        74, 165, 71, 134, 139, 48, 27, 166, 77, 146, 158, 231, 83, 111, 229, 122, 60, 211, 133, 230, 220, 105, 92, 41, 55, 46, 245, 40, 244, 102, 143, 54,
        65, 25, 63, 161, 1, 216, 80, 73, 209, 76, 132, 187, 208, 89, 18, 169, 200, 196, 135, 130, 116, 188, 159, 86, 164, 100, 109, 198, 173, 186, 3, 64,
        52, 217, 226, 250, 124, 123, 5, 202, 38, 147, 118, 126, 255, 82, 85, 212, 207, 206, 59, 227, 47, 16, 58, 17, 182, 189, 28, 42, 223, 183, 170, 213,
        119, 248, 152, 2, 44, 154, 163, 70, 221, 153, 101, 155, 167, 43, 172, 9, 129, 22, 39, 253, 19, 98, 108, 110, 79, 113, 224, 232, 178, 185, 112, 104,
        218, 246, 97, 228, 251, 34, 242, 193, 238, 210, 144, 12, 191, 179, 162, 241, 81, 51, 145, 235, 249, 14, 239, 107, 49, 192, 214, 31, 181, 199, 106, 157,
        184, 84, 204, 176, 115, 121, 50, 45, 127, 4, 150, 254, 138, 236, 205, 93, 222, 114, 67, 29, 24, 72, 243, 141, 128, 195, 78, 66, 215, 61, 156, 180,
    ];
    let perm = |i: i32| i32::from(P[(i & 255) as usize]);
    let fade = |t: f32| t * t * t * (t * (t * 6.0 - 15.0) + 10.0);
    let grad = |hash: i32, x: f32, y: f32| {
        let h = hash & 15;
        let u = if h < 8 { x } else { y };
        let v = if h < 4 { y } else if h == 12 || h == 14 { x } else { 0.0 };
        (if h & 1 == 0 { u } else { -u }) + (if h & 2 == 0 { v } else { -v })
    };
    let (x, y) = (x.abs(), y.abs());
    let (xi, yi) = (x as i32, y as i32);
    let (xf, yf) = (x - xi as f32, y - yi as f32);
    let (u, v) = (fade(xf.min(1.0)), fade(yf.min(1.0)));
    let corner = |dx: i32, dy: i32| {
        let hash = perm(perm(perm((xi & 255) + dx) + (yi & 255) + dy));
        grad(hash, xf - dx as f32, yf - dy as f32)
    };
    let lerp = |t: f32, a: f32, b: f32| a + t * (b - a);
    let noise = lerp(v, lerp(u, corner(0, 0), corner(1, 0)), lerp(u, corner(0, 1), corner(1, 1)));
    (noise + 0.69) / 1.483
}

#[cfg(test)]
#[test]
fn perlin_noise_repeats_the_reference_table() {
    // Lattice points carry no gradient; the period is 256 and signs drop.
    assert!((perlin(0.0, 0.0) - 0.465_273_1).abs() < 1e-6);
    assert!((perlin(3.0, 9.0) - 0.465_273_1).abs() < 1e-6);
    assert!((perlin(0.3, 0.7) - perlin(-256.3, 0.7)).abs() < 1e-4);
}

fn f32_to_half(v: f32) -> u16 {
    let b = v.to_bits();
    let sign = ((b >> 16) & 0x8000) as u16;
    let exp = ((b >> 23) & 0xff) as i32;
    let man = b & 0x7f_ffff;
    if exp == 0xff {
        return sign | 0x7c00 | if man != 0 { 0x200 } else { 0 };
    }
    let e = exp - 127 + 15;
    if e >= 0x1f {
        return sign | 0x7c00;
    }
    if e <= 0 {
        if e < -10 {
            return sign;
        }
        let m = (man | 0x80_0000) >> (1 - e);
        return sign | ((m + 0x1000) >> 13) as u16;
    }
    sign | ((e as u32) << 10 | ((man + 0x1000) >> 13)) as u16
}

pub(crate) fn half_to_f32(h: u16) -> f32 {
    let sign = u32::from(h & 0x8000) << 16;
    let exp = u32::from((h >> 10) & 0x1f);
    let man = u32::from(h & 0x3ff);
    let bits = match exp {
        0 if man == 0 => sign,
        0 => {
            let mut e = 127 - 15 + 1;
            let mut m = man;
            while m & 0x400 == 0 {
                m <<= 1;
                e -= 1;
            }
            sign | (e << 23) | ((m & 0x3ff) << 13)
        }
        0x1f => sign | 0x7f80_0000 | (man << 13),
        _ => sign | ((exp + 127 - 15) << 23) | (man << 13),
    };
    f32::from_bits(bits)
}

// Virtual display parameters belong to the player, not to the OS monitor.
// A resize on the main surface changes the camera/UI canvas as well.
#[derive(Clone, Copy, Default)]
pub(crate) struct DisplayMode {
    pub(super) system: [u32; 2],
    render: [u32; 2],
    origin: [i32; 2],
}

pub(super) fn display_mode(e: &Engine, id: isize) -> R<DisplayMode> {
    let s = *e.screen.lock().map_err(|_| host("screen lock"))?;
    Ok(e.gfx()?.display_modes.get(&id).copied().unwrap_or(DisplayMode {
        system: s, render: s, origin: [0; 2],
    }))
}

pub(super) fn display_index(e: &Engine, handle: i64) -> R<isize> {
    let id = handle.checked_sub(1)
        .and_then(|n| isize::try_from(n).ok()).filter(|&i| i >= 0 && i < isize::MAX)
        .ok_or_else(|| host("invalid display handle"))?;
    if id != 0 && !e.gfx()?.active_displays.contains(&id) {
        return Err(host("inactive display"));
    }
    Ok(id)
}

pub(super) fn resolutions(e: &Engine, vm: &mut Runtime, id: isize) -> R<Option<Value>> {
    let [width, height] = display_mode(e, id)?.system;
    let resolution = e.layouts.make(vm, "UnityEngine.Resolution", &[width as f32, height as f32, 60.0, 1.0])?;
    let ty = e.layouts.get(vm, "UnityEngine.Resolution")?.ty;
    Ok(Some(Value::Object(vm.new_array(ty, vec![resolution])?)))
}

fn display_calls(vm: &mut Runtime, e: &Shared) {
    const DS: &str = "UnityEngine.Display";
    on(vm, e, DS, &["RelativeMouseAtImpl"], 4, true, |e, vm, a| {
        let (x, y) = (a[0].as_i32()?, a[1].as_i32()?);
        let result = {
            let gfx = e.gfx()?;
            gfx.display_modes.iter().filter(|(id, _)| gfx.active_displays.contains(id))
                .filter_map(|(&id, m)| {
                    let dx = x.checked_sub(m.origin[0])?;
                    let dy = y.checked_sub(m.origin[1])?;
                    ((dx as u32) < m.system[0] && (dy as u32) < m.system[1]).then_some((id, dx, dy))
                }).min_by_key(|item| item.0).unwrap_or((0, x, y))
        };
        put(vm, &a[2], Value::I32(result.1))?;
        put(vm, &a[3], Value::I32(result.2))?;
        Ok(Some(Value::I32(result.0 as i32)))
    });
    for (name, render) in [("GetSystemExtImpl", false), ("GetRenderingExtImpl", true)] {
        on(vm, e, DS, &[name], 3, true, move |e, vm, a| {
            let mode = display_mode(e, a[0].as_native_int()?)?;
            let [w, h] = if render { mode.render } else { mode.system };
            put(vm, &a[1], Value::I32(w as i32))?;
            put(vm, &a[2], Value::I32(h as i32))?;
            Ok(None)
        });
    }
    on(vm, e, DS, &["GetActiveImp", "GetActiveImpl"], 1, true, |e, _, a| {
        let id = a[0].as_native_int()?;
        Ok(boolean(id == 0 || e.gfx()?.active_displays.contains(&id)))
    });
    for (name, n) in [("ActivateDisplayImpl", 1), ("ActivateDisplayImpl", 4),
        ("SetParamsImpl", 5), ("SetRenderingResolutionImpl", 3)] {
        on(vm, e, DS, &[name], n, true, move |e, _, a| {
            let id = a[0].as_native_int()?;
            let mut mode = display_mode(e, id)?;
            if n > 1 {
                let (w, h) = (a[1].as_i32()?, a[2].as_i32()?);
                if n == 4 && w == 0 && h == 0 {
                    mode.render = mode.system;
                } else if (1..=16384).contains(&w) && (1..=16384).contains(&h) {
                    mode.render = [w as u32, h as u32];
                } else {
                    return Err(host("invalid display resolution"));
                }
                if n == 5 {
                    mode.origin = [a[3].as_i32()?, a[4].as_i32()?];
                    mode.system = mode.render;
                }
            }
            if id == 0 {
                *e.screen.lock().map_err(|_| host("screen lock"))? = mode.render;
            }
            let mut gfx = e.gfx()?;
            gfx.display_modes.insert(id, mode);
            if name == "ActivateDisplayImpl" || id == 0 { gfx.active_displays.insert(id); }
            Ok(None)
        });
    }
    on(vm, e, DS, &["RequiresBlitToBackbufferImpl"], 1, true, |e, _, a| {
        let mode = display_mode(e, a[0].as_native_int()?)?;
        Ok(boolean(mode.render != mode.system))
    });
    on(vm, e, DS, &["RequiresSrgbBlitToBackbufferImpl"], 1, true, |e, _, a| {
        let mode = display_mode(e, a[0].as_native_int()?)?;
        Ok(boolean(mode.render != mode.system && e.settings()?.quality.color_space == 1))
    });
    on(vm, e, DS, &["GetRenderingBuffersImpl"], 3, true, |e, vm, a| {
        if a[0].as_native_int()? != 0 {
            return Err(host("secondary display has no host render surface"));
        }
        for (depth, out) in [(false, &a[1]), (true, &a[2])] {
            super::rendertexture::buffer(e, vm, 0, depth, out)?;
        }
        Ok(None)
    });
}
