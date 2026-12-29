// SPDX-License-Identifier: MPL-2.0
//! Input devices and sensors a desktop player has none of, with consistent
//! "no device" behaviour:
//!
//! - Gyroscope and compass: disabled (enabling has no effect), identity
//!   attitude and zero vectors/headings; location services are not enabled
//!   by the user and never start (zero location/heading data).
//! - No webcam devices: a WebCamTexture keeps its requested settings, stays
//!   16×16 and not playing, reads transparent black, and `Play` fails
//!   visibly.
//! - `Ping`: there is no ICMP capability, so a ping never completes and
//!   its time stays −1.
//! - Cluster input: no cluster is joined (not master, disconnected, node 0);
//!   inputs added or edited report failure, values set locally read back.
//! - Android runtime permissions are granted (as `HasUserAuthorization`);
//!   there is no on-screen keyboard area.
//! - Windows photo/video capture finds no camera: creation calls back with
//!   null (synchronously), there are no resolutions or frame rates, nothing
//!   records, and members of a capture object (none can exist) fail
//!   visibly. Windows speech recognition is unsupported: recognizers get
//!   null handles and recognize nothing.
use super::on;
use super::props;
use crate::managed::{self, Fields};
use crate::native::math::{boolean, put};
use crate::native::{Engine, R, Shared, host, text};
use crysirror_dotnet::clr::{Runtime, Value};
use glam::{Quat, Vec2, Vec3};
use std::collections::HashMap;

#[derive(Default)]
pub(crate) struct Devices {
    gyro_requests: std::collections::HashSet<i32>,
    gyro_interval: HashMap<i32, f32>,
    compass_requested: bool,
    location_requested: bool,
    pub(super) granted: i32,
    pub(super) pending: Option<(i32, isize)>,
    axes: HashMap<String, f32>,
    buttons: HashMap<String, bool>,
    trackers: HashMap<String, (Vec3, Quat)>,
    pings: HashMap<isize, String>,
    next_ping: isize,
    node: i32,
}

pub(super) fn state(e: &Engine) -> R<std::sync::MutexGuard<'_, Devices>> {
    e.devices.lock().map_err(|_| host("devices lock"))
}

pub(crate) fn install(vm: &mut Runtime, e: &Shared) {
    // ---- Gyroscope / compass / location ----
    const G: &str = "UnityEngine.Gyroscope";
    on(vm, e, G, &["getEnabled_Internal"], 1, true, |_, _, _| Ok(boolean(false)));
    on(vm, e, G, &["setEnabled_Internal"], 2, true, |e, _, a| {
        let index = a[0].as_i32()?;
        if !(0..16).contains(&index) {return Err(host("invalid gyroscope index"));}
        let enabled = a[1].as_i32()? != 0;
        let mut devices = state(e)?;
        if enabled {
            if devices.gyro_requests.insert(index) {
                drop(devices);
                e.warn("Gyroscope.enabled: no host gyroscope available");
            }
        } else {
            devices.gyro_requests.remove(&index);
        }
        Ok(None)
    });
    on(vm, e, G, &["getUpdateInterval_Internal"], 1, true, |e, _, a| {
        Ok(Some(Value::F32(*state(e)?.gyro_interval.get(&a[0].as_i32()?).unwrap_or(&0.))))
    });
    on(vm, e, G, &["setUpdateInterval_Internal"], 2, true, |e, _, a| {
        let (index, interval) = (a[0].as_i32()?, crate::native::math::f32_arg(&a[1])?);
        if !(0..16).contains(&index) || !interval.is_finite() || interval <= 0. {
            return Err(host("invalid gyroscope index or sample interval"));
        }
        state(e)?.gyro_interval.insert(index, interval);
        Ok(None)
    });
    // Standalone Input deviceID names a tracker; no pose is synthesized
    // from mouse movement when a device has not published a pose.
    on(vm, e, "UnityEngine.Input", &["GetPosition"], 1, true, |e, vm, a| {
        let id = a[0].as_i32()?.to_string();
        let p = state(e)?.trackers.get(&id).map_or(Vec3::ZERO, |t| t.0);
        e.layouts.new_vec3(vm, p).map(Some)
    });
    on(vm, e, "UnityEngine.Input", &["GetRotation"], 1, true, |e, vm, a| {
        let id = a[0].as_i32()?.to_string();
        let q = state(e)?.trackers.get(&id).map_or(Quat::IDENTITY, |t| t.1);
        e.layouts.new_quat(vm, q).map(Some)
    });
    on(vm, e, G, &["attitude_Internal_Injected", "INTERNAL_CALL_attitude_Internal"], 2, true, |e, vm, a| {
        e.layouts.put_quat(vm, &a[1], Quat::IDENTITY)?;
        Ok(None)
    });
    for name in ["gravity_Internal_Injected", "rotationRate_Internal_Injected", "rotationRateUnbiased_Internal_Injected", "userAcceleration_Internal_Injected", "INTERNAL_CALL_gravity_Internal", "INTERNAL_CALL_rotationRate_Internal", "INTERNAL_CALL_rotationRateUnbiased_Internal", "INTERNAL_CALL_userAcceleration_Internal"] {
        on(vm, e, G, &[name], 2, true, |e, vm, a| {
            e.layouts.put_vec3(vm, &a[1], Vec3::ZERO)?;
            Ok(None)
        });
    }
    const C: &str = "UnityEngine.Compass";
    on(vm, e, C, &["set_enabled"], 1, false, |e, _, a| {
        let requested = a[1].as_i32()? != 0;
        let mut devices = state(e)?;
        if requested && !devices.compass_requested {
            e.warn("compass requested without a heading source");
        }
        devices.compass_requested = requested;
        Ok(None)
    });
    on(vm, e, C, &["get_enabled"], 0, false, |_, _, _| Ok(boolean(false)));
    on(vm, e, C, &["get_magneticHeading", "get_trueHeading", "get_headingAccuracy"], 0, false, |_, _, _| Ok(Some(Value::F32(0.0))));
    on(vm, e, C, &["get_timestamp"], 0, false, |_, _, _| Ok(Some(Value::F64(0.0))));
    on(vm, e, C, &["INTERNAL_get_rawVector", "get_rawVector_Injected"], 1, false, |e, vm, a| {
        e.layouts.put_vec3(vm, &a[1], Vec3::ZERO)?;
        Ok(None)
    });
    const L: &str = "UnityEngine.LocationService";
    on(vm, e, L, &["get_isEnabledByUser"], 0, false, |_, _, _| Ok(boolean(false)));
    on(vm, e, L, &["Start"], 2, false, |e, _, _| {
        state(e)?.location_requested = true;
        Ok(None)
    });
    on(vm, e, L, &["Stop"], 0, false, |e, _, _| {
        state(e)?.location_requested = false;
        Ok(None)
    });
    on(vm, e, L, &["get_status"], 0, false, |e, _, _| {
        // No desktop location provider: Stopped -> Failed -> Stopped.
        Ok(Some(Value::I32(if state(e)?.location_requested {3} else {0})))
    });
    on(vm, e, L, &["SetHeadingUpdatesEnabled"], 1, true, |_, _, _| Ok(None));
    for (name, ty) in [("GetLastLocation_Injected", "UnityEngine.LocationInfo"), ("GetLastHeading_Injected", "UnityEngine.LocationService+HeadingInfo")] {
        on(vm, e, L, &[name], 1, true, move |e, vm, a| {
            let t = e.managed_type(vm, ty)?;
            let zero = vm.default_value(&t)?;
            put(vm, &a[0], zero)?;
            Ok(None)
        });
    }
    on(vm, e, L, &["get_lastData"], 0, false, |e, vm, _| {
        let t = e.managed_type(vm, "UnityEngine.LocationInfo")?;
        Ok(Some(vm.default_value(&t)?))
    });

    // ---- Webcam ----
    const W: &str = "UnityEngine.WebCamTexture";
    on(vm, e, W, &["get_devices"], 0, true, |e, vm, _| {
        let t = e.managed_type(vm, "UnityEngine.WebCamDevice")?;
        Ok(Some(Value::Object(vm.new_array(t, Vec::new())?)))
    });
    on(vm, e, W, &["Internal_CreateWebCamTexture"], 5, true, |e, vm, a| {
        let device = if a[1].is_null() { String::new() } else { text(vm, &a[1])? };
        let mut f = Fields::default();
        for (k, v) in [("m_Width", 16), ("m_Height", 16), ("m_TextureFormat", 4), ("crysirror:requestedWidth", i64::from(a[2].as_i32()?)), ("crysirror:requestedHeight", i64::from(a[3].as_i32()?))] {
            props::set_field(&mut f, k, managed::Value::Int(v));
        }
        props::set_field(&mut f, "crysirror:requestedFPS", managed::Value::Float(f64::from(a[4].as_i32()?)));
        props::set_field(&mut f, "crysirror:deviceName", managed::Value::String(device));
        super::material::new_asset(e, vm, a[0].as_object()?, 158, "", f)?;
        Ok(None)
    });
    on(vm, e, W, &["INTERNAL_CALL_Play"], 1, true, |_, _, _| Err(host("WebCamTexture.Play: no webcam device is available")));
    on(vm, e, W, &["INTERNAL_CALL_Pause", "INTERNAL_CALL_Stop"], 1, true, |_, _, _| Ok(None));
    on(vm, e, W, &["get_isPlaying", "get_didUpdateThisFrame", "get_videoVerticallyMirrored", "get_isDepth"], 0, false, |_, _, _| Ok(boolean(false)));
    on(vm, e, W, &["get_videoRotationAngle"], 0, false, |_, _, _| Ok(Some(Value::I32(0))));
    for (prop, field, float) in [("requestedWidth", "crysirror:requestedWidth", false), ("requestedHeight", "crysirror:requestedHeight", false), ("requestedFPS", "crysirror:requestedFPS", true)] {
        let get: &'static str = Box::leak(format!("get_{prop}").into_boxed_str());
        let set: &'static str = Box::leak(format!("set_{prop}").into_boxed_str());
        on(vm, e, W, &[get], 0, false, move |e, _, a| {
            let id = e.world()?.id(&a[0])?;
            let v = props::get_num(e, id, field, 0.0)?;
            Ok(Some(if float { Value::F32(v as f32) } else { Value::I32(v as i32) }))
        });
        on(vm, e, W, &[set], 1, false, move |e, _, a| {
            let id = e.world()?.id(&a[0])?;
            let v = if float { managed::Value::Float(f64::from(crate::native::math::f32_arg(&a[1])?)) } else { managed::Value::Int(i64::from(a[1].as_i32()?)) };
            props::update_fields(e, id, |f| props::set_field(f, field, v))?;
            Ok(None)
        });
    }
    on(vm, e, W, &["get_deviceName"], 0, false, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        let name = props::with_fields(e, id, |f, _| match props::field(f, "crysirror:deviceName") { Some(managed::Value::String(s)) => s.clone(), _ => String::new() })?;
        e.string(vm, &name)
    });
    on(vm, e, W, &["set_deviceName"], 1, false, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        let name = if a[1].is_null() { String::new() } else { text(vm, &a[1])? };
        props::update_fields(e, id, |f| props::set_field(f, "crysirror:deviceName", managed::Value::String(name)))?;
        Ok(None)
    });
    on(vm, e, W, &["get_internalAutoFocusPoint_Injected"], 1, false, |e, vm, a| {
        e.layouts.put_vec2(vm, &a[1], Vec2::ZERO)?;
        Ok(None)
    });
    on(vm, e, W, &["set_internalAutoFocusPoint_Injected"], 1, false, |_, _, _| Ok(None));
    fn black(e: &Engine, vm: &mut Runtime, ty: &str, n: usize) -> R<Value> {
        let t = e.managed_type(vm, ty)?;
        let zero = vm.default_value(&t)?;
        Ok(Value::Object(vm.new_array(t, vec![zero; n])?))
    }
    on(vm, e, W, &["GetPixels"], 4, false, |e, vm, a| {
        let n = (a[3].as_i32()?.max(0) * a[4].as_i32()?.max(0)) as usize;
        Ok(Some(black(e, vm, "UnityEngine.Color", n)?))
    });
    on(vm, e, W, &["GetPixels32"], 1, false, |e, vm, a| {
        if !a[1].is_null() {
            return Ok(Some(a[1].clone()));
        }
        Ok(Some(black(e, vm, "UnityEngine.Color32", 16 * 16)?))
    });
    on(vm, e, W, &["INTERNAL_CALL_GetPixel"], 4, true, |e, vm, a| {
        e.layouts.put_color(vm, &a[3], [0.0; 4])?;
        Ok(None)
    });

    // ---- Ping ----
    const P: &str = "UnityEngine.Ping";
    fn new_ping(e: &Engine, address: String) -> R<isize> {
        let mut s = state(e)?;
        s.next_ping += 1;
        let id = s.next_ping;
        s.pings.insert(id, address);
        Ok(id)
    }
    on(vm, e, P, &["Internal_Create"], 1, true, |e, vm, a| {
        let address = if a[0].is_null() { String::new() } else { text(vm, &a[0])? };
        Ok(Some(Value::NativeInt(new_ping(e, address)?)))
    });
    // 2017.4: extern constructor.
    on(vm, e, P, &[".ctor"], 1, false, |e, vm, a| {
        let address = if a[1].is_null() { String::new() } else { text(vm, &a[1])? };
        let id = new_ping(e, address)?;
        vm.set_field(a[0].as_object()?, "m_Ptr", Value::NativeInt(id))?;
        Ok(None)
    });
    on(vm, e, P, &["Internal_Destroy"], 1, true, |e, _, a| {
        state(e)?.pings.remove(&a[0].as_native_int()?);
        Ok(None)
    });
    on(vm, e, P, &["DestroyPing"], 0, false, |e, vm, a| {
        let id = vm.get_field(a[0].as_object()?, "m_Ptr")?.as_native_int()?;
        state(e)?.pings.remove(&id);
        Ok(None)
    });
    on(vm, e, P, &["Internal_IsDone", "get_isDone"], 0, false, |_, _, _| Ok(boolean(false)));
    on(vm, e, P, &["get_time"], 0, false, |_, _, _| Ok(Some(Value::I32(-1))));
    on(vm, e, P, &["get_ip"], 0, false, |e, vm, a| {
        let id = vm.get_field(a[0].as_object()?, "m_Ptr")?.as_native_int()?;
        let ip = state(e)?.pings.get(&id).cloned().unwrap_or_default();
        e.string(vm, &ip)
    });

    // ---- Cluster ----
    const CI: &str = "UnityEngine.ClusterInput";
    on(vm, e, CI, &["AddInput", "EditInput"], 5, true, |_, _, _| Ok(boolean(false)));
    on(vm, e, CI, &["CheckConnectionToServer"], 1, true, |_, _, _| Ok(boolean(false)));
    on(vm, e, CI, &["GetAxis"], 1, true, |e, vm, a| {
        let name = text(vm, &a[0])?;
        Ok(Some(Value::F32(state(e)?.axes.get(&name).copied().unwrap_or(0.0))))
    });
    on(vm, e, CI, &["SetAxis"], 2, true, |e, vm, a| {
        let name = text(vm, &a[0])?;
        let v = crate::native::math::f32_arg(&a[1])?;
        state(e)?.axes.insert(name, v);
        Ok(None)
    });
    on(vm, e, CI, &["GetButton"], 1, true, |e, vm, a| {
        let name = text(vm, &a[0])?;
        Ok(boolean(state(e)?.buttons.get(&name).copied().unwrap_or(false)))
    });
    on(vm, e, CI, &["SetButton"], 2, true, |e, vm, a| {
        let name = text(vm, &a[0])?;
        let v = crate::native::math::bool_arg(&a[1])?;
        state(e)?.buttons.insert(name, v);
        Ok(None)
    });
    on(vm, e, CI, &["GetTrackerPosition_Injected", "INTERNAL_CALL_GetTrackerPosition"], 2, true, |e, vm, a| {
        let name = text(vm, &a[0])?;
        let p = state(e)?.trackers.get(&name).map_or(Vec3::ZERO, |t| t.0);
        e.layouts.put_vec3(vm, &a[1], p)?;
        Ok(None)
    });
    on(vm, e, CI, &["GetTrackerRotation_Injected", "INTERNAL_CALL_GetTrackerRotation"], 2, true, |e, vm, a| {
        let name = text(vm, &a[0])?;
        let r = state(e)?.trackers.get(&name).map_or(Quat::IDENTITY, |t| t.1);
        e.layouts.put_quat(vm, &a[1], r)?;
        Ok(None)
    });
    on(vm, e, CI, &["SetTrackerPosition_Injected", "INTERNAL_CALL_SetTrackerPosition"], 2, true, |e, vm, a| {
        let name = text(vm, &a[0])?;
        let p = e.layouts.vec3(vm, &a[1])?;
        state(e)?.trackers.entry(name).or_insert((Vec3::ZERO, Quat::IDENTITY)).0 = p;
        Ok(None)
    });
    on(vm, e, CI, &["SetTrackerRotation_Injected", "INTERNAL_CALL_SetTrackerRotation"], 2, true, |e, vm, a| {
        let name = text(vm, &a[0])?;
        let r = e.layouts.quat(vm, &a[1])?;
        state(e)?.trackers.entry(name).or_insert((Vec3::ZERO, Quat::IDENTITY)).1 = r;
        Ok(None)
    });
    const CN: &str = "UnityEngine.ClusterNetwork";
    on(vm, e, CN, &["get_isMasterOfCluster"], 0, true, |_, _, _| Ok(boolean(false)));
    on(vm, e, CN, &["get_isDisconnected"], 0, true, |_, _, _| Ok(boolean(true)));
    on(vm, e, CN, &["get_nodeIndex"], 0, true, |e, _, _| Ok(Some(Value::I32(state(e)?.node))));
    on(vm, e, CN, &["set_nodeIndex"], 1, true, |e, _, a| {
        state(e)?.node = a[0].as_i32()?;
        Ok(None)
    });

    // ---- Windows photo/video capture ----
    // CoreModule 2019.4.9f1, RVAs 0x255bc and 0x25c84. The two
    // managed relays have distinct delegate types and method names. Both
    // publish a null resource to the callback when the native handle is zero.
    for (ty, relay, returns_ptr) in [
        ("UnityEngine.Windows.WebCam.PhotoCapture", "InvokeOnCreatedResourceDelegate", true),
        ("UnityEngine.Windows.WebCam.VideoCapture", "InvokeOnCreatedVideoCaptureResourceDelegate", false),
    ] {
        on(vm, e, ty, &["Instantiate_Internal"], 2, true, move |e, vm, a| {
            let t = e.managed_type(vm, ty)?;
            let m = vm.find_method(t.assembly, ty, relay, 2)?;
            vm.invoke(m, &[a[1].clone(), Value::NativeInt(0)])?;
            Ok(returns_ptr.then_some(Value::NativeInt(0)))
        });
        on(vm, e, ty, &["GetSupportedResolutions_Internal"], 0, true, |e, vm, _| {
            let t = e.managed_type(vm, "UnityEngine.Resolution")?;
            Ok(Some(Value::Object(vm.new_array(t, Vec::new())?)))
        });
        for (name, arity) in [("Dispose_Internal", 0usize), ("DisposeThreaded_Internal", 0), ("GetUnsafePointerToVideoDeviceController", 0), ("StopPhotoModeAsync", 1), ("CapturePhotoToMemory_Internal", 1), ("CapturePhotoToDisk_Internal", 3), ("StartPhotoMode_Internal_Injected", 2), ("StopVideoModeAsync", 1), ("StartRecordingVideoToDisk_Internal", 2), ("StopRecordingAsync", 1), ("StartVideoMode_Internal_Injected", 3)] {
            on(vm, e, ty, &[name], arity, false, |_, _, _| Err(host("no camera: Windows capture objects cannot exist")));
        }
    }
    on(vm, e, "UnityEngine.Windows.WebCam.VideoCapture", &["GetSupportedFrameRatesForResolution_Internal"], 2, true, |_, vm, _| {
        let t = vm.builtin("System.Single");
        Ok(Some(Value::Object(vm.new_array(t, Vec::new())?)))
    });
    on(vm, e, "UnityEngine.Windows.WebCam.VideoCapture", &["get_IsRecording"], 0, false, |_, _, _| Ok(boolean(false)));
    on(vm, e, "UnityEngine.Windows.WebCam.WebCam", &["get_Mode"], 0, true, |_, _, _| Ok(Some(Value::I32(0))));
    const FRAME: &str = "UnityEngine.Windows.WebCam.PhotoCaptureFrame";
    for (name, arity) in [("CopyRawImageDataIntoBuffer_Internal", 1usize), ("Dispose_Internal", 0), ("GetCameraToWorldMatrix_Injected", 1), ("GetCapturePixelFormat", 0), ("GetDataLength", 0), ("GetHasLocationData", 0), ("GetProjection_Injected", 1), ("GetUnsafePointerToBuffer", 0), ("UploadImageDataToTexture_Internal", 1)] {
        on(vm, e, FRAME, &[name], arity, false, |_, _, _| Err(host("no camera: photo capture frames cannot exist")));
    }

    // ---- Windows speech ----
    const PRS: &str = "UnityEngine.Windows.Speech.PhraseRecognitionSystem";
    on(vm, e, PRS, &["get_isSupported"], 0, true, |_, _, _| Ok(boolean(false)));
    on(vm, e, PRS, &["get_Status"], 0, true, |_, _, _| Ok(Some(Value::I32(0))));
    on(vm, e, PRS, &["Restart", "Shutdown"], 0, true, |_, _, _| Ok(None));
    const PR: &str = "UnityEngine.Windows.Speech.PhraseRecognizer";
    on(vm, e, PR, &["CreateFromKeywords", "CreateFromGrammarFile"], 3, true, |_, _, _| Ok(Some(Value::NativeInt(0))));
    on(vm, e, PR, &["INTERNAL_CALL_CreateFromKeywords", "INTERNAL_CALL_CreateFromGrammarFile"], 4, true, |_, vm, a| {
        put(vm, &a[3], Value::NativeInt(0))?;
        Ok(None)
    });
    on(vm, e, PR, &["Destroy", "DestroyThreaded", "Start_Internal", "Stop_Internal"], 1, true, |_, _, _| Ok(None));
    on(vm, e, PR, &["IsRunning_Internal"], 1, true, |_, _, _| Ok(boolean(false)));
    const DR: &str = "UnityEngine.Windows.Speech.DictationRecognizer";
    on(vm, e, DR, &["Create"], 3, true, |_, _, _| Ok(Some(Value::NativeInt(0))));
    on(vm, e, DR, &["INTERNAL_CALL_Create"], 4, true, |_, vm, a| {
        put(vm, &a[3], Value::NativeInt(0))?;
        Ok(None)
    });
    on(vm, e, DR, &["Destroy", "DestroyThreaded", "Start", "Stop"], 1, true, |_, _, _| Ok(None));
    on(vm, e, DR, &["GetStatus"], 1, true, |_, _, _| Ok(Some(Value::I32(0))));
    on(vm, e, DR, &["GetAutoSilenceTimeoutSeconds"], 1, true, |_, _, _| Ok(Some(Value::F32(20.0))));
    on(vm, e, DR, &["GetInitialSilenceTimeoutSeconds"], 1, true, |_, _, _| Ok(Some(Value::F32(5.0))));
    on(vm, e, DR, &["SetAutoSilenceTimeoutSeconds", "SetInitialSilenceTimeoutSeconds"], 2, true, |_, _, _| Ok(None));

    // ---- Permissions / on-screen keyboard ----
    on(vm, e, "UnityEngine.Android.Permission", &["HasUserAuthorizedPermission"], 1, true, |_, _, _| Ok(boolean(true)));
    on(vm, e, "UnityEngine.Android.Permission", &["RequestUserPermission"], 1, true, |_, _, _| Ok(None));
    on(vm, e, "UnityEngine.TouchScreenKeyboard", &["get_area_Injected"], 1, true, |e, vm, a| {
        e.layouts.put_rect(vm, &a[0], [0.0; 4])?;
        Ok(None)
    });
}

#[test]
#[ignore = "requires 2019.4.9f1 Mono player CoreModule"]
fn installed_2019_capture_creation_without_camera() -> anyhow::Result<()> {
    use crysirror_dotnet::clr::{
        runtime::MethodKey,
        value::{DelegateTarget, ObjectData},
    };
    use std::sync::{Arc, atomic::{AtomicUsize, Ordering}};

    let dir = std::path::PathBuf::from(std::env::var("UNITY_MODULES_2019")?);
    let mut vm = Runtime::with_game_config(Default::default());
    vm.load_assembly(&std::fs::read(dir.join("mscorlib.dll"))?)?;
    let core = vm.load_assembly(&std::fs::read(dir.join("UnityEngine.CoreModule.dll"))?)?;
    let e = crate::native::session::empty_engine("2019.4.9f1", [640, 480]);
    crate::native::bind::install(&mut vm, &e);

    // A contravariant static delegate target accepts either resource class.
    // Execute CreateAsync and the managed relays from the installed assembly.
    let calls = Arc::new(AtomicUsize::new(0));
    let observed = calls.clone();
    vm.bind(
        MethodKey::new("UnityEngine.Debug", "Log", &["System.Object"], true),
        move |_, args| {
            assert_eq!(args, &[Value::Null]);
            observed.fetch_add(1, Ordering::Relaxed);
            Ok(None)
        },
    );
    for (class, delegate) in [
        ("PhotoCapture", "OnCaptureResourceCreatedCallback"),
        ("VideoCapture", "OnVideoCaptureResourceCreatedCallback"),
    ] {
        let name = format!("UnityEngine.Windows.WebCam.{class}");
        let ty = vm.find_type(core, &format!("{name}+{delegate}"))?;
        let method = vm.find_method(core, "UnityEngine.Debug", "Log", 1)?;
        let cb = vm.heap.allocate(ObjectData::Delegate {
            ty,
            invocations: vec![DelegateTarget { method, target: Value::Null }],
        })?;
        let start = calls.load(Ordering::Relaxed);
        vm.invoke_static(core, &name, "CreateAsync", &[Value::I32(0), Value::Object(cb)])?;
        assert_eq!(calls.load(Ordering::Relaxed), start + 1, "{class}");
        let err = vm.invoke_static(core, &name, "CreateAsync", &[Value::I32(1), Value::Null])
            .unwrap_err();
        assert!(err.to_string().contains("ArgumentNullException"), "{class}: {err}");
        assert_eq!(calls.load(Ordering::Relaxed), start + 1);
    }
    Ok(())
}
