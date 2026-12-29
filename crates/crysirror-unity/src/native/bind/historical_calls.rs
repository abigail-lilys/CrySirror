// SPDX-License-Identifier: MPL-2.0
//! Public calls through 5.6 whose operation a later release kept under
//! another name, owner or operand list. The shared handler does the work;
//! only the operands are arranged here. Instance and static declarations
//! both supply the receiver first, so an alias may cross that boundary.
use super::{Runtime, Shared, Value, engine_module, generated_wrappers::release, native_entry, on};
use crate::native::math::{bool_arg, boolean};

mod components;
mod unity1;
mod standalone;
mod immediate;
mod values;

type Call = (&'static str, &'static str, usize, bool);
const STATIC: bool = true;
const INSTANCE: bool = false;

/// Serve `old` with the handler of `new`. `arrange` turns the operands of
/// the old call into those of the new one.
fn alias(vm: &mut Runtime, e: &Shared, old: Call, new: Call, arrange: fn(&mut Vec<Value>)) {
    let (ty, name, arity, is_static) = old;
    if vm.has_any_binding(ty, name, arity, is_static) {
        return;
    }
    let Some(shared) = vm.named_callback(new.0, new.1, new.2, new.3) else { return };
    on(vm, e, ty, &[name], arity, is_static, move |_, vm, a| {
        let mut args = a.to_vec();
        arrange(&mut args);
        shared(vm, &args)
    });
}

fn same(_: &mut Vec<Value>) {}
fn push_zero(a: &mut Vec<Value>) {
    a.push(Value::I32(0));
}

pub(super) fn install(vm: &mut Runtime, e: &Shared) {
    if !(1..=5).contains(&release(&e.unity_version)) {
        return;
    }
    objects(vm, e);
    bundles(vm, e);
    textures(vm, e);
    renderers(vm, e);
    application(vm, e);
    screen(vm, e);
    gui(vm, e);
    services(vm, e);
    caching(vm, e);
    components::install(vm, e);
    if release(&e.unity_version) == 1 { unity1::install(vm, e); }
    if (2..=5).contains(&release(&e.unity_version)) { standalone::install(vm, e); }
    values::install(vm, e);
    immediate::install(vm, e);
}

fn objects(vm: &mut Runtime, e: &Shared) {
    const O: &str = "UnityEngine.Object";
    alias(vm, e, (O, "DestroyImmediate", 1, STATIC), (O, "DestroyImmediate", 2, STATIC), push_zero);
    alias(vm, e, (O, "FindObjectsOfTypeAll", 1, STATIC), (O, "FindObjectsOfTypeIncludingAssets", 1, STATIC), same);
    // The loader creates the native half before it runs constructors.
    on(vm, e, "UnityEngine.MonoBehaviour", &[".ctor"], 0, INSTANCE, |_, _, _| Ok(None));
    const SO: &str = "UnityEngine.ScriptableObject";
    if native_entry(vm, engine_module(vm), SO, ".ctor", 0).is_some() {
        alias(vm, e, (SO, ".ctor", 0, INSTANCE), (SO, "Internal_CreateScriptableObject", 1, STATIC), same);
    }
    const CLIP: &str = "UnityEngine.AnimationClip";
    alias(vm, e, (CLIP, ".ctor", 0, INSTANCE), (CLIP, "Internal_CreateAnimationClip", 1, STATIC), same);
    alias(vm, e, (CLIP, "AddEvent", 1, INSTANCE), (CLIP, "AddEventInternal", 1, INSTANCE), same);
    const PM: &str = "UnityEngine.PhysicMaterial";
    alias(vm, e, (PM, "Internal_CreateDynamicsMaterial", 1, INSTANCE), (PM, "Internal_CreateDynamicsMaterial", 2, STATIC), same);
    const RES: &str = "UnityEngine.Resources";
    alias(vm, e, (RES, "LoadAsync", 2, STATIC), (RES, "LoadAsyncInternal", 2, STATIC), same);
    // Documented to return null outside the editor.
    on(vm, e, RES, &["LoadAssetAtPath"], 2, STATIC, |_, _, _| Ok(Some(Value::Null)));
}

fn bundles(vm: &mut Runtime, e: &Shared) {
    const AB: &str = "UnityEngine.AssetBundle";
    alias(vm, e, (AB, "Load", 2, INSTANCE), (AB, "LoadAsset_Internal", 2, INSTANCE), same);
    on(vm, e, AB, &["LoadAll"], 1, INSTANCE, {
        let shared = vm.named_callback(AB, "LoadAssetWithSubAssets_Internal", 2, INSTANCE);
        move |e, vm, a| {
            let all = e.string(vm, "")?.unwrap_or(Value::Null);
            match &shared {
                Some(shared) => shared(vm, &[a[0].clone(), all, a[1].clone()]),
                None => Err(crate::native::host("AssetBundle.LoadAll is unavailable")),
            }
        }
    });
    if let Some(shared) = vm.named_callback(AB, "LoadAssetAsync_Internal", 2, INSTANCE) {
        // Before 5.0 the request's managed getter repeats the load itself.
        on(vm, e, AB, &["LoadAsync"], 2, INSTANCE, move |_, vm, a| {
            let request = shared(vm, a)?;
            if let Some(Value::Object(o)) = &request
                && vm.get_field(*o, "m_AssetBundle").is_ok()
            {
                for (field, value) in ["m_AssetBundle", "m_Path", "m_Type"].into_iter().zip(a) {
                    vm.set_field(*o, field, value.clone())?;
                }
            }
            Ok(request)
        });
    }
    alias(vm, e, (AB, "CreateFromFile", 1, STATIC), (AB, "LoadFromFile", 1, STATIC), same);
    alias(vm, e, (AB, "Internal_CreateFromFile", 2, STATIC), (AB, "LoadFromFile", 3, STATIC), |a| a.insert(1, Value::I32(0)));
    alias(vm, e, (AB, "CreateFromMemory", 1, STATIC), (AB, "LoadFromMemoryAsync", 2, STATIC), push_zero);
    alias(vm, e, (AB, "CreateFromMemoryImmediate", 1, STATIC), (AB, "LoadFromMemory", 2, STATIC), push_zero);
    on(vm, e, "UnityEngine.AssetBundleCreateRequest", &["DisableCompatibilityChecks"], 0, INSTANCE, |e, vm, a| {
        let id = vm.get_field(a[0].as_object()?, "m_Ptr")?.as_native_int()?;
        e.with_op(id, |o| o.skip_bundle_checks = true)?;
        Ok(None)
    });
}

fn textures(vm: &mut Runtime, e: &Shared) {
    const T: &str = "UnityEngine.Texture";
    const T2: &str = "UnityEngine.Texture2D";
    const T3: &str = "UnityEngine.Texture3D";
    const IC: &str = "UnityEngine.ImageConversion";
    for owner in [T2, T3] {
        alias(vm, e, (owner, "Apply", 1, INSTANCE), (owner, "Apply", 2, INSTANCE), push_zero);
    }
    for (name, arity) in [("LoadImage", 1), ("LoadImage", 2), ("EncodeToPNG", 0), ("EncodeToJPG", 1), ("EncodeToEXR", 1)] {
        alias(vm, e, (T2, name, arity, INSTANCE), (IC, name, arity + 1, STATIC), same);
    }
    alias(vm, e, (T2, "PackTextures", 3, INSTANCE), (T2, "PackTextures", 4, INSTANCE), push_zero);
    for name in ["SetAllPixels32", "SetPixels32"] {
        alias(vm, e, (T2, "SetPixels32", 2, INSTANCE), (T2, name, 2, INSTANCE), same);
    }
    alias(vm, e, (T2, "LoadRawTextureData", 1, INSTANCE), (T2, "LoadRawTextureData_ImplArray", 1, INSTANCE), same);
    alias(vm, e, (T, "Internal_GetTexelSize", 2, STATIC), (T, "INTERNAL_get_texelSize", 1, INSTANCE), same);
    const RT: &str = "UnityEngine.RenderTexture";
    alias(vm, e, (RT, "Internal_CreateRenderTexture", 0, INSTANCE), (RT, "Internal_CreateRenderTexture", 1, STATIC), same);
    const HELPER: &str = "UnityEngine.RenderBufferHelper";
    const RB: &str = "UnityEngine.RenderBuffer";
    for (name, target, arity) in [
        ("GetLoadAction", "GetLoadAction_Injected", 0), ("GetStoreAction", "GetStoreAction_Injected", 0),
        ("SetLoadAction", "SetLoadAction_Injected", 1), ("SetStoreAction", "SetStoreAction_Injected", 1),
    ] {
        alias(vm, e, (HELPER, name, arity + 1, STATIC), (RB, target, arity, INSTANCE), same);
        alias(vm, e, (HELPER, name, arity + 1, STATIC), (RB, target, arity + 1, STATIC), same);
    }
}

fn renderers(vm: &mut Runtime, e: &Shared) {
    const RE: &str = "UnityEngine.Renderer";
    alias(vm, e, (RE, "get_materials", 0, INSTANCE), (RE, "GetMaterialArray", 0, INSTANCE), same);
    alias(vm, e, (RE, "get_sharedMaterials", 0, INSTANCE), (RE, "GetSharedMaterialArray", 0, INSTANCE), same);
    for name in ["set_materials", "set_sharedMaterials"] {
        alias(vm, e, (RE, name, 1, INSTANCE), (RE, "SetMaterialArray", 1, INSTANCE), same);
    }
    const Q: &str = "UnityEngine.QualitySettings";
    for name in ["IncreaseLevel", "DecreaseLevel"] {
        alias(vm, e, (Q, name, 0, STATIC), (Q, name, 1, STATIC), push_zero);
    }
    alias(vm, e, (Q, "get_currentLevel", 0, STATIC), (Q, "GetQualityLevel", 0, STATIC), same);
    alias(vm, e, (Q, "set_currentLevel", 1, STATIC), (Q, "SetQualityLevel", 2, STATIC), push_zero);
    const CB: &str = "UnityEngine.ComputeBuffer";
    for name in ["InternalSetData", "InternalGetData"] {
        let Some(shared) = vm.named_callback(CB, name, 5, INSTANCE) else { continue };
        on(vm, e, CB, &[name], 2, INSTANCE, move |_, vm, a| {
            let count = vm.array_values(&a[1])?.len() as i32;
            shared(vm, &[a[0].clone(), a[1].clone(), Value::I32(0), Value::I32(0), Value::I32(count), a[2].clone()])
        });
    }
}

fn application(vm: &mut Runtime, e: &Shared) {
    const A: &str = "UnityEngine.Application";
    on(vm, e, A, &["get_isPlayer", "Internal_IsInsidePlayer"], 0, STATIC, |_, _, _| Ok(boolean(true)));
    alias(vm, e, (A, "SetLogCallbackDefined", 2, STATIC), (A, "SetLogCallbackDefined", 1, STATIC), |a| a.truncate(1));
    alias(vm, e, (A, "get_bundleIdentifier", 0, STATIC), (A, "get_identifier", 0, STATIC), same);
    for (old, new) in [
        ("IsBatchmode", "get_isBatchmode"), ("IsHumanControllingUs", "get_isHumanControllingUs"),
        ("IsRunningUnitTests", "get_isTestRun"), ("get_isRunningUnitTests", "get_isTestRun"),
    ] {
        alias(vm, e, (A, old, 0, STATIC), (A, new, 0, STATIC), same);
    }
    if let Some(finished) = vm.named_callback("UnityEngine.Rendering.SplashScreen", "get_isFinished", 0, STATIC) {
        on(vm, e, A, &["get_isShowingSplashScreen"], 0, STATIC, move |_, vm, a| {
            Ok(boolean(!bool_arg(&finished(vm, a)?.unwrap_or(Value::I32(1)))?))
        });
    }
    for arity in [1, 2] {
        on(vm, e, A, &["CaptureScreenshot", "Internal_CaptureScreenshot"], arity, STATIC, |e, vm, a| {
            let name = crate::native::text(vm, &a[0])?;
            // 0 and 1 both mean the screen's own size.
            let scale = a.get(1).map(Value::as_i32).transpose()?.unwrap_or(1).max(1) as u32;
            e.captures.lock().map_err(|_| crate::native::host("capture lock"))?.screenshot(name, scale);
            Ok(None)
        });
    }
    const D: &str = "UnityEngine.Debug";
    const HANDLER: &str = "UnityEngine.DebugLogHandler";
    // Before LogType reached this call: 0 log, 1 warning, 2 error.
    alias(vm, e, (D, "Internal_Log", 2, STATIC), (HANDLER, "Internal_Log", 3, STATIC), |a| a.insert(0, Value::I32(3)));
    if let Some(log) = vm.named_callback(HANDLER, "Internal_Log", 3, STATIC) {
        on(vm, e, D, &["Internal_Log"], 3, STATIC, move |_, vm, a| {
            let level = match a[0].as_i32()? {
                0 => 3,
                1 => 2,
                2 => 0,
                n => return Err(crate::native::host(format!("unknown Debug log level {n}"))),
            };
            log(vm, &[Value::I32(level), a[1].clone(), a[2].clone()])
        });
    }
    alias(vm, e, (D, "Internal_LogException", 2, STATIC), (HANDLER, "Internal_LogException", 2, STATIC), same);
    // Lines appear only in the editor's views.
    for arity in [3, 4] {
        on(vm, e, D, &["INTERNAL_CALL_DrawLine"], arity, STATIC, |_, _, _| Ok(None));
    }
    const W: &str = "UnityEngine.UnityLogWriter";
    alias(vm, e, (W, "WriteStringToUnityLog", 1, STATIC), (W, "WriteStringToUnityLogImpl", 1, STATIC), same);
    alias(vm, e, (D, "WriteLineToLogFile", 1, STATIC), (W, "WriteStringToUnityLogImpl", 1, STATIC), same);
}

fn screen(vm: &mut Runtime, e: &Shared) {
    const S: &str = "UnityEngine.Screen";
    // 5.0 rewrote lockCursor as this pair of Cursor properties.
    on(vm, e, S, &["get_lockCursor"], 0, STATIC, |e, _, _| Ok(boolean(e.settings()?.cursor_lock == 1)));
    on(vm, e, S, &["set_lockCursor"], 1, STATIC, |e, _, a| {
        let lock = bool_arg(&a[0])?;
        let mut settings = e.settings()?;
        settings.cursor_lock = i32::from(lock);
        settings.cursor_visible = !lock;
        Ok(None)
    });
    const C: &str = "UnityEngine.Cursor";
    alias(vm, e, (S, "get_showCursor", 0, STATIC), (C, "get_visible", 0, STATIC), same);
    alias(vm, e, (S, "set_showCursor", 1, STATIC), (C, "set_visible", 1, STATIC), same);
    let get = vm.named_callback(S, "IsOrientationEnabled", 1, STATIC);
    let set = vm.named_callback(S, "SetOrientationEnabled", 2, STATIC);
    if let (Some(get), Some(set)) = (get, set) {
        // EnabledOrientation flags.
        for (name, flag) in [("Portrait", 1), ("PortraitUpsideDown", 2), ("LandscapeLeft", 4), ("LandscapeRight", 8)] {
            let (get, set) = (get.clone(), set.clone());
            on(vm, e, S, &[&format!("get_autorotateTo{name}")], 0, STATIC, move |_, vm, _| get(vm, &[Value::I32(flag)]));
            on(vm, e, S, &[&format!("set_autorotateTo{name}")], 1, STATIC, move |_, vm, a| set(vm, &[Value::I32(flag), a[0].clone()]));
        }
    }
}

fn gui(vm: &mut Runtime, e: &Shared) {
    const EV: &str = "UnityEngine.Event";
    alias(vm, e, (EV, "Init", 0, INSTANCE), (EV, "Init", 1, INSTANCE), push_zero);
    alias(vm, e, (EV, "Use", 0, INSTANCE), (EV, "Internal_Use", 0, INSTANCE), same);
    const U: &str = "UnityEngine.GUIUtility";
    alias(vm, e, (U, "get_keyboardControl", 0, STATIC), (U, "Internal_GetKeyboardControl", 0, STATIC), same);
    alias(vm, e, (U, "set_keyboardControl", 1, STATIC), (U, "Internal_SetKeyboardControl", 1, STATIC), same);
    if let Some(skin) = vm.named_callback(U, "Internal_GetDefaultSkin", 1, STATIC) {
        on(vm, e, U, &["Internal_LoadSkin"], 2, STATIC, move |_, vm, a| match a[0].as_i32()? {
            0 => skin(vm, &a[..1]),
            n => Err(crate::native::host(format!("built-in editor skin {n} is unavailable in a player"))),
        });
    }
    // 5.6 added the calling script's instance ID after the window ID.
    const G: &str = "UnityEngine.GUI";
    for (old, new, arity) in [
        ("INTERNAL_CALL_DoWindow", "INTERNAL_CALL_Internal_DoWindow", 8),
        ("INTERNAL_CALL_DoModalWindow", "INTERNAL_CALL_Internal_DoModalWindow", 7),
    ] {
        alias(vm, e, (G, old, arity, STATIC), (G, new, arity + 1, STATIC), |a| a.insert(1, Value::I32(0)));
    }
}

fn services(vm: &mut Runtime, e: &Shared) {
    const SI: &str = "UnityEngine.SystemInfo";
    const G: &str = "UnityEngine.Graphics";
    on(vm, e, SI, &["get_supportsVertexPrograms"], 0, STATIC, |_, _, _| Ok(boolean(true)));
    on(vm, e, G, &["get_supportsVertexProgram"], 0, STATIC, |_, _, _| Ok(boolean(true)));
    on(vm, e, SI, &["get_usesOpenGLTextureCoords"], 0, STATIC, |_, _, _| Ok(boolean(false)));
    // Documented as -1 for a device without a known fill rate.
    on(vm, e, SI, &["get_graphicsPixelFillrate"], 0, STATIC, |_, _, _| Ok(Some(Value::I32(-1))));
    for (old, new) in [
        ("get_deviceName", "get_graphicsDeviceName"), ("get_deviceVendor", "get_graphicsDeviceVendor"),
        ("get_deviceVersion", "get_graphicsDeviceVersion"),
    ] {
        alias(vm, e, (G, old, 0, STATIC), (SI, new, 0, STATIC), same);
    }
    // Sizes were 32-bit; `Long` replaced them.
    const PROFILING: &str = "UnityEngine.Profiling.Profiler";
    for (name, arity) in [
        ("GetMonoHeapSize", 0), ("GetMonoUsedSize", 0), ("GetTotalAllocatedMemory", 0),
        ("GetTotalReservedMemory", 0), ("GetTotalUnusedReservedMemory", 0), ("GetRuntimeMemorySize", 1),
    ] {
        let Some(long) = vm.named_callback(PROFILING, &format!("{name}Long"), arity, STATIC) else { continue };
        on(vm, e, PROFILING, &[name], arity, STATIC, move |_, vm, a| {
            let bytes = long(vm, a)?.map(|v| v.as_i64()).transpose()?.unwrap_or(0);
            Ok(Some(Value::I32(bytes.clamp(0, i64::from(u32::MAX)) as u32 as i32)))
        });
    }
    alias(vm, e, (PROFILING, "BeginSample", 1, STATIC), (PROFILING, "BeginSampleOnly", 1, STATIC), same);
    const P: &str = "UnityEngine.PlayerPrefs";
    for (name, new) in [("SetInt", "TrySetInt"), ("SetFloat", "TrySetFloat"), ("SetString", "TrySetSetString")] {
        let Some(set) = vm.named_callback(P, new, 2, STATIC) else { continue };
        on(vm, e, P, &[name], 2, STATIC, move |_, vm, a| {
            set(vm, a)?;
            Ok(None)
        });
    }
}

/// Only the versioned Unity 5 transport retains validated downloads.
fn caching(vm: &mut Runtime, e: &Shared) {
    const C: &str = "UnityEngine.Caching";
    let Some(module) = super::framework_before(vm, e, 6) else { return };
    for (name, arity) in [("CleanCache", 0), ("CleanCacheInternal", 1), ("CleanNamedCache", 1)] {
        let Some(sig) = native_entry(vm, module, C, name, arity) else { continue };
        let answers = sig.return_type != crysirror_dotnet::clr::metadata::TypeSig::Void;
        on(vm, e, C, &[name], arity, STATIC, move |_, _, _| Ok(if answers { boolean(true) } else { None }));
    }
    if super::web::install_cache5(vm, e) { return; }
    for name in ["IsVersionCached", "MarkAsUsed"] {
        on(vm, e, C, &[name], 2, STATIC, |_, _, _| Ok(boolean(false)));
        let old = format!("INTERNAL_CALL_{name}");
        on(vm, e, C, &[&old], 2, STATIC, |_, _, _| Ok(boolean(false)));
    }
    alias(vm, e, (C, "get_spaceAvailable", 0, STATIC), (C, "get_maximumAvailableDiskSpace", 0, STATIC), same);
    alias(vm, e, (C, "get_spaceUsed", 0, STATIC), (C, "get_spaceOccupied", 0, STATIC), same);
}
