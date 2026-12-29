// SPDX-License-Identifier: MPL-2.0
//! Calls which releases from 2020.1 to 2022.3 added across small engine
//! classes: placed and asynchronous instantiation, bundle unloading, HDR
//! output, pen input, lighting settings, profiler recorders and categories.
use super::{Engine, R, Shared, core, extras::{get_field, put_fields}, material, on, props};
use crate::managed::{Fields, Value as Field};
use crate::native::{host, math::{bool_arg, boolean, deref, f32_arg, put}, text};
use crysirror_dotnet::clr::{Error, Runtime, Value};
use glam::{Quat, Vec3};
use std::{collections::BTreeMap, sync::{Arc, Mutex}};

/// Class id of `LightingSettings`.
const LIGHTING_SETTINGS: i32 = 850595691;
const OBJECT: &str = "UnityEngine.Object";
const ASYNC: &str = "UnityEngine.AsyncInstantiateOperation";

pub(super) fn install(vm: &mut Runtime, e: &Shared) {
    instantiation(vm, e);
    bundles(vm, e);
    device(vm, e);
    lighting(vm, e);
    pipelines(vm, e);
    recorders(vm, e);
    categories(vm, e);
}

fn index_error(message: &str) -> Error {
    Error::Managed { type_name: "System.IndexOutOfRangeException".into(), message: message.into(), stack_trace: Vec::new() }
}

/// `InstantiateParameters`: a parent, or a scene for the new root.
struct Target {
    parent: Option<i32>,
    scene: Option<i32>,
    world: bool,
}

fn scene_id(e: &Engine, vm: &mut Runtime, scene: &Value) -> R<Option<i32>> {
    let scene = deref(vm, scene)?;
    let handle = get_field(vm, &scene, "m_Handle")?;
    let handle = super::entity_ids::decode(vm, &handle)?;
    if handle == 0 {
        return Ok(None);
    }
    if !e.world()?.scenes.iter().any(|s| s.handle == handle) {
        return Err(Error::Managed {
            type_name: "System.ArgumentException".into(),
            message: "The scene of the instantiate parameters is not loaded".into(),
            stack_trace: Vec::new(),
        });
    }
    Ok(Some(handle))
}

fn target(e: &Engine, vm: &mut Runtime, v: &Value) -> R<Target> {
    let v = deref(vm, v)?;
    let parent = get_field(vm, &v, "parent")?;
    let scene = get_field(vm, &v, "scene")?;
    let world = bool_arg(&get_field(vm, &v, "worldSpace")?)?;
    let parent = e.world()?.try_id(&parent);
    Ok(Target { parent, scene: scene_id(e, vm, &scene)?, world })
}

fn clone(e: &Engine, vm: &mut Runtime, original: &Value, to: &Target, position: Option<Vec3>, rotation: Option<Quat>) -> R<Value> {
    core::clone_into(e, vm, original, to.parent, to.scene, |e, vm, tr| {
        if to.world && to.parent.is_some() && position.is_none() {
            core::keep_world_placement(e, vm, original, tr)?;
        }
        let local = to.parent.is_some() && !to.world;
        let mut w = e.world()?;
        if let Some(p) = position {
            if local { w.set_local_position(tr, p)? } else { w.set_world_position(tr, p)? }
        }
        if let Some(q) = rotation {
            if local { w.tr_mut(tr)?.rotation = q } else { w.set_world_rotation(tr, q)? }
        }
        Ok(())
    })
}

fn instantiation(vm: &mut Runtime, e: &Shared) {
    on(vm, e, OBJECT, &["Internal_CloneSingleWithScene_Injected"], 2, true, |e, vm, a| {
        let scene = scene_id(e, vm, &a[1])?;
        clone(e, vm, &a[0], &Target { parent: None, scene, world: false }, None, None).map(Some)
    });
    on(vm, e, OBJECT, &["Internal_CloneSingleWithParams_Injected"], 2, true, |e, vm, a| {
        let to = target(e, vm, &a[1])?;
        clone(e, vm, &a[0], &to, None, None).map(Some)
    });
    on(vm, e, OBJECT, &["Internal_InstantiateSingleWithParams_Injected"], 4, true, |e, vm, a| {
        let (p, q) = (e.layouts.vec3(vm, &a[1])?, e.layouts.quat(vm, &a[2])?);
        let to = target(e, vm, &a[3])?;
        clone(e, vm, &a[0], &to, Some(p), Some(q)).map(Some)
    });
    // The copies exist at once; the operation reports them next frame.
    on(vm, e, OBJECT, &["Internal_InstantiateAsyncWithParams_Injected"], 7, true, |e, vm, a| {
        let to = target(e, vm, &a[2])?;
        let count = a[1].as_i32()?;
        let mut floats = |at: &Value, n: &Value, width: usize| -> R<Vec<f32>> {
            let n = usize::try_from(n.as_i32()?).map_err(|_| host("negative placement count"))?;
            if n == 0 {
                return Ok(Vec::new());
            }
            let bytes = vm.read_native(at.as_native_int()? as usize, n * width * 4)?;
            Ok(bytes.chunks_exact(4).map(|b| f32::from_le_bytes(b.try_into().unwrap())).collect())
        };
        let (positions, rotations) = (floats(&a[3], &a[4], 3)?, floats(&a[5], &a[6], 4)?);
        let mut roots = Vec::new();
        for i in 0..count.max(0) as usize {
            let p = (!positions.is_empty()).then(|| Vec3::from_slice(&positions[i * 3 % positions.len()..]));
            let q = (!rotations.is_empty()).then(|| Quat::from_slice(&rotations[i * 4 % rotations.len()..]));
            let copy = clone(e, vm, &a[0], &to, p, q)?;
            roots.push(vm.root(copy.as_object()?)?);
        }
        let ty = vm.runtime_type(&a[0])?;
        let values = roots.iter().map(|r| Value::Object(r.object())).collect();
        let result = vm.new_array(ty, values)?;
        let result = vm.root(result)?;
        let (operation, id) = e.new_operation(vm, ASYNC, Default::default())?;
        vm.set_field(operation, "m_Result", Value::Object(result.object()))?;
        e.defer_op(id)?;
        Ok(Some(Value::Object(operation)))
    });
    for owner in [ASYNC, "UnityEngine.AssetBundleUnloadOperation"] {
        on(vm, e, owner, &["WaitForCompletion"], 0, false, |e, vm, a| {
            let id = vm.get_field(a[0].as_object()?, "m_Ptr")?.as_native_int()?;
            if !e.with_op(id, |o| o.done)? {
                e.with_op(id, |o| o.deferred = false)?;
                e.complete_op(vm, id)?;
            }
            Ok(None)
        });
    }
    on(vm, e, ASYNC, &["IsWaitingForSceneActivation"], 0, false, |_, _, _| Ok(boolean(false)));
    // Nothing is left to cancel once the copies exist.
    on(vm, e, ASYNC, &["Cancel"], 0, false, |_, _, _| Ok(None));
    let slice = Arc::new(Mutex::new(2.0f32));
    let read = slice.clone();
    on(vm, e, ASYNC, &["get_IntegrationTimeMS"], 0, true, move |_, _, _| {
        Ok(Some(Value::F32(*read.lock().map_err(|_| host("integration time"))?)))
    });
    on(vm, e, ASYNC, &["set_IntegrationTimeMS"], 1, true, move |_, _, a| {
        *slice.lock().map_err(|_| host("integration time"))? = f32_arg(&a[0])?;
        Ok(None)
    });
}

fn bundles(vm: &mut Runtime, e: &Shared) {
    const BUNDLE: &str = "UnityEngine.AssetBundle";
    if let Some(unload) = super::generated_wrappers::shared(vm, e, BUNDLE, "Unload", 1, false) {
        on(vm, e, BUNDLE, &["UnloadAsync"], 1, false, move |e, vm, a| {
            unload(vm, a)?;
            const RESULT: &str = "UnityEngine.AssetBundleUnloadOperation";
            let known = e.managed_type_if_loaded(vm, RESULT).ok().flatten().is_some();
            let (operation, id) = e.new_operation(vm, if known { RESULT } else { "UnityEngine.AsyncOperation" }, Default::default())?;
            e.defer_op(id)?;
            Ok(Some(Value::Object(operation)))
        });
    }
    const REQUEST: &str = "UnityEngine.AssetBundleRequest";
    if let Some(asset) = super::generated_wrappers::shared(vm, e, REQUEST, "get_asset", 0, false) {
        on(vm, e, REQUEST, &["GetResult"], 0, false, move |_, vm, a| asset(vm, a));
    }
    // The shared read cache's shape; bundles are read through the VFS.
    const CACHE: &str = "UnityEngine.AssetBundleLoadingCache";
    on(vm, e, CACHE, &["get_blockSize"], 0, true, |_, _, _| Ok(Some(Value::I32(64 << 10))));
    for (get, set, default) in [("get_blockCount", "set_blockCount", 16), ("get_maxBlocksPerFile", "set_maxBlocksPerFile", 4)] {
        let value = Arc::new(Mutex::new(default));
        let read = value.clone();
        on(vm, e, CACHE, &[get], 0, true, move |_, _, _| Ok(Some(Value::I32(*read.lock().map_err(|_| host("bundle cache"))?))));
        on(vm, e, CACHE, &[set], 1, true, move |_, _, a| {
            *value.lock().map_err(|_| host("bundle cache"))? = a[0].as_i32()?;
            Ok(None)
        });
    }
}

fn device(vm: &mut Runtime, e: &Shared) {
    const APP: &str = "UnityEngine.Application";
    for (index, name) in ["get_unityVersionVer", "get_unityVersionMaj", "get_unityVersionMin"].into_iter().enumerate() {
        let number: String = e.unity_version.split('.').nth(index).unwrap_or("0").chars().take_while(char::is_ascii_digit).collect();
        let number = number.parse().unwrap_or(0);
        on(vm, e, APP, &[name], 0, true, move |_, _, _| Ok(Some(Value::I32(number))));
    }
    if e.since(2023, 1) {
        super::device_settings::hdr::install_sdr(vm, e);
    } else {
        const HDR: &str = "UnityEngine.HDROutputSettings";
        on(vm, e, HDR, &["GetActive", "GetAvailable", "GetHDRModeChangeRequested", "GetAutomaticHDRTonemapping"], 1, true, |_, _, _| Ok(boolean(false)));
        on(vm, e, HDR, &["RequestHDRModeChangeInternal"], 2, true, |e, _, a| {
            if bool_arg(&a[1])? {
                e.warn("HDR output was requested; this display has none");
            }
            Ok(None)
        });
        on(vm, e, HDR, &["SetAutomaticHDRTonemapping", "SetPaperWhiteNits"], 2, true, |_, _, _| Ok(None));
    }

    // No pen is attached.
    const INPUT: &str = "UnityEngine.Input";
    on(vm, e, INPUT, &["CheckDisabled"], 0, true, |_, _, _| Ok(boolean(false)));
    on(vm, e, INPUT, &["get_penEventCount"], 0, true, |_, _, _| Ok(Some(Value::I32(0))));
    on(vm, e, INPUT, &["ResetPenEvents", "ClearLastPenContactEvent"], 0, true, |_, _, _| Ok(None));
    on(vm, e, INPUT, &["GetLastPenContactEvent_Injected"], 1, true, |e, vm, a| {
        let ty = e.managed_type(vm, "UnityEngine.PenData")?;
        let none = vm.default_value(&ty)?;
        put(vm, &a[0], none)?;
        Ok(None)
    });
    on(vm, e, INPUT, &["GetPenEvent_Injected"], 2, true, |_, _, _| Err(index_error("Index out of bounds.")));
    // Milliseconds; the Windows default.
    on(vm, e, "UnityEngine.Event", &["GetDoubleClickTime"], 0, true, |_, _, _| Ok(Some(Value::I32(500))));

    const DEBUG: &str = "UnityEngine.Debug";
    on(vm, e, DEBUG, &["get_developerConsoleEnabled"], 0, true, |_, _, _| Ok(boolean(false)));
    on(vm, e, DEBUG, &["set_developerConsoleEnabled"], 1, true, |_, _, _| Ok(None));
    for owner in ["UnityEngine.Rendering.PIX", "UnityEngine.Experimental.Rendering.ExternalGPUProfiler"] {
        on(vm, e, owner, &["IsAttached"], 0, true, |_, _, _| Ok(boolean(false)));
        on(vm, e, owner, &["BeginGPUCapture", "EndGPUCapture"], 0, true, |_, _, _| Ok(None));
    }
    let inside = Arc::new(Mutex::new(false));
    let read = inside.clone();
    on(vm, e, "UnityEngine.GUI", &["get_isInsideList"], 0, true, move |_, _, _| Ok(boolean(*read.lock().map_err(|_| host("GUI list flag"))?)));
    on(vm, e, "UnityEngine.GUI", &["set_isInsideList"], 1, true, move |_, _, a| {
        *inside.lock().map_err(|_| host("GUI list flag"))? = bool_arg(&a[0])?;
        Ok(None)
    });
    // Gizmos are an editor overlay.
    on(vm, e, "UnityEngine.Gizmos", &["DrawLineList"], 2, true, |_, _, _| Ok(None));
    on(vm, e, "UnityEngine.Gizmos", &["DrawLineStrip"], 3, true, |_, _, _| Ok(None));

    const CAMERA: &str = "UnityEngine.Camera";
    on(vm, e, CAMERA, &["get_skyboxMaterial"], 0, false, |e, vm, a| {
        let skybox = {
            let w = e.world()?;
            let go = w.owner(w.id(&a[0])?)?;
            w.go(go)?.components.iter().copied().find(|c| w.objects.get(c).is_some_and(|o| o.class == 45))
        };
        let material = match skybox {
            Some(id) => props::object_id(e, vm, id, "m_CustomSkybox")?,
            None => None,
        };
        Ok(Some(e.world()?.wrapper_opt(material)))
    });
}

fn lighting(vm: &mut Runtime, e: &Shared) {
    const SETTINGS: &str = "UnityEngine.LightingSettings";
    on(vm, e, SETTINGS, &["Internal_Create"], 1, true, |e, vm, a| {
        material::new_asset(e, vm, a[0].as_object()?, LIGHTING_SETTINGS, "", Fields::default())?;
        Ok(None)
    });
    props::table(vm, e, SETTINGS, &[
        ("bakedGI", "m_EnableBakedLightmaps", props::P::Bool(true)),
        ("realtimeGI", "m_EnableRealtimeLightmaps", props::P::Bool(false)),
        ("realtimeEnvironmentLighting", "m_RealtimeEnvironmentLighting", props::P::Bool(true)),
    ]);
}

/// Render pipeline global settings, by pipeline type name.
fn pipelines(vm: &mut Runtime, e: &Shared) {
    const GRAPHICS: &str = "UnityEngine.Rendering.GraphicsSettings";
    let known = Arc::new(Mutex::new(BTreeMap::<String, i32>::new()));
    let table = known.clone();
    on(vm, e, GRAPHICS, &["RegisterRenderPipeline"], 2, true, move |e, vm, a| {
        let name = text(vm, &a[0])?;
        let settings = e.world()?.try_id(&a[1]);
        let mut table = table.lock().map_err(|_| host("render pipeline settings"))?;
        match settings {
            Some(id) => table.insert(name, id),
            None => table.remove(&name),
        };
        Ok(None)
    });
    let table = known.clone();
    on(vm, e, GRAPHICS, &["UnregisterRenderPipeline"], 1, true, move |_, vm, a| {
        let name = text(vm, &a[0])?;
        table.lock().map_err(|_| host("render pipeline settings"))?.remove(&name);
        Ok(None)
    });
    on(vm, e, GRAPHICS, &["GetSettingsForRenderPipeline"], 1, true, move |e, vm, a| {
        let name = text(vm, &a[0])?;
        let id = known.lock().map_err(|_| host("render pipeline settings"))?.get(&name).copied();
        let id = match id {
            Some(id) => Some(id),
            None => serialized_pipeline_settings(e, vm, &name)?,
        };
        let w = e.world()?;
        Ok(Some(w.wrapper_opt(id.filter(|id| w.objects.contains_key(id)))))
    });
}

/// The pipeline's global settings in the project's GraphicsSettings.
pub(super) fn serialized_pipeline_settings(e: &Engine, vm: &mut Runtime, name: &str) -> R<Option<i32>> {
    let (fields, file) = super::auto::static_fields(e, "UnityEngine.Rendering.GraphicsSettings")?;
    let Some(Field::Array(rows)) = props::field(&fields, "m_SRPDefaultSettings") else {
        // Unity 6 players keep only the settings of the active pipeline.
        let Some(Field::PPtr(pointer)) = props::field(&fields, "m_CurrentRenderPipelineGlobalSettings") else { return Ok(None) };
        let settings = props::resolve_pointer(e, vm, file, Some(*pointer))?;
        return Ok(e.world()?.try_id(&settings));
    };
    for row in rows {
        let Field::Struct(row) = row else { continue };
        if row.string("first") == Some(name)
            && let Some(pointer) = row.pptr("second")
        {
            let settings = props::resolve_pointer(e, vm, file, Some(pointer))?;
            return Ok(e.world()?.try_id(&settings));
        }
    }
    Ok(None)
}

/// No statistic is recorded: every handle is invalid, as for a counter the
/// player does not know.
fn recorders(vm: &mut Runtime, e: &Shared) {
    const HANDLE: &str = "Unity.Profiling.LowLevel.Unsafe.ProfilerRecorderHandle";
    const RECORDER: &str = "Unity.Profiling.ProfilerRecorder";
    on(vm, e, HANDLE, &["GetAvailable"], 1, true, |_, vm, a| {
        vm.list_assign(a[0].as_object()?, Vec::new())?;
        Ok(None)
    });
    for (name, arity) in [("GetByName_Injected", 3usize), ("GetByName_Unsafe_Injected", 4), ("GetByName__Unmanaged_Injected", 4)] {
        on(vm, e, HANDLE, &[name], arity, true, move |_, vm, a| {
            put_fields(vm, &a[arity - 1], &[("handle", Value::I64(-1))])?;
            Ok(None)
        });
    }
    // A marker without flags: the caller's description is already zero.
    on(vm, e, HANDLE, &["GetDescriptionInternal_Injected"], 2, true, |_, _, _| Ok(None));
    on(vm, e, RECORDER, &["GetSampleInternal_Injected"], 3, true, |_, _, _| Ok(None));
    on(vm, e, RECORDER, &["Create_Injected"], 4, true, |_, vm, a| {
        // Zero is "never created", whose accessors throw.
        put_fields(vm, &a[3], &[("handle", Value::I64(1))])?;
        Ok(None)
    });
    on(vm, e, RECORDER, &["Control_Injected"], 2, true, |_, _, _| Ok(None));
    on(vm, e, RECORDER, &["GetValid_Injected", "GetRunning_Injected", "GetWrapped_Injected"], 1, true, |_, _, _| Ok(boolean(false)));
    on(vm, e, RECORDER, &["GetCurrentValue_Injected", "GetLastValue_Injected"], 1, true, |_, _, _| Ok(Some(Value::I64(0))));
    on(vm, e, RECORDER, &["GetCurrentValueAsDouble_Injected", "GetLastValueAsDouble_Injected"], 1, true, |_, _, _| Ok(Some(Value::F64(0.0))));
    on(vm, e, RECORDER, &["GetValueUnitType_Injected", "GetValueDataType_Injected"], 1, true, |_, _, _| Ok(Some(Value::I32(0))));
    on(vm, e, RECORDER, &["GetCount_Injected"], 2, true, |_, _, _| Ok(Some(Value::I32(0))));
    on(vm, e, RECORDER, &["CopyTo_List_Injected"], 3, true, |_, _, _| Ok(None));
    on(vm, e, RECORDER, &["CopyTo_Pointer_Injected"], 4, true, |_, _, _| Ok(Some(Value::I32(0))));

    const PROFILER: &str = "UnityEngine.Profiling.Profiler";
    on(vm, e, PROFILER, &["Internal_IsCategoryEnabled"], 1, true, |_, _, _| Ok(boolean(false)));
    on(vm, e, PROFILER, &["Internal_SetCategoryEnabled"], 2, true, |_, _, _| Ok(None));
    on(vm, e, PROFILER, &["Internal_EmitFrameMetaData_Native", "Internal_EmitFrameMetaData_Array"], 6, true, |_, _, _| Ok(None));
    on(vm, e, PROFILER, &["Internal_EmitGlobalMetaData_Native", "Internal_EmitGlobalMetaData_Array"], 7, true, |_, _, _| Ok(None));
    const SAMPLER: &str = "UnityEngine.Profiling.CustomSampler";
    on(vm, e, SAMPLER, &["CreateInternal"], 2, true, |e, vm, a| {
        let handle = super::instrument::marker(&text(vm, &a[0])?);
        Ok(Some(Value::NativeInt(super::instrument::marker_pointer(e, vm, handle)?)))
    });
    on(vm, e, SAMPLER, &["Begin_Internal", "End_Internal"], 1, true, |_, _, _| Ok(None));
    on(vm, e, SAMPLER, &["BeginWithObject_Internal"], 2, true, |_, _, _| Ok(None));
    const TIMES: &str = "UnityEngine.Profiling.Recorder";
    on(vm, e, TIMES, &["GetGpuElapsedNanoseconds"], 0, false, |_, _, _| Ok(Some(Value::I64(0))));
    on(vm, e, TIMES, &["GetGpuSampleBlockCount"], 0, false, |_, _, _| Ok(Some(Value::I32(0))));
}

/// Built-in ids are those `ProfilerCategory` names; scripts add more.
const CATEGORIES: [(u16, &str); 21] = [
    (0, "Render"), (1, "Scripts"), (4, "GUI"), (5, "Physics"), (6, "Animation"), (7, "AI"), (8, "Audio"), (11, "Video"),
    (12, "Particles"), (13, "Lighting"), (14, "Network"), (15, "Loading"), (16, "Other"), (22, "VR"), (23, "Memory"),
    (24, "Internal"), (25, "FileIO"), (30, "Input"), (31, "Virtual Texturing"), (32, "GPU"), (33, "Physics2D"),
];
const FIRST_SCRIPT_CATEGORY: u16 = 64;

#[derive(Default)]
struct Scripted {
    names: Vec<String>,
    /// UTF-8 name storage handed to scripts, by category id.
    storage: BTreeMap<u16, usize>,
}

impl Scripted {
    fn find(&self, name: &str) -> Option<u16> {
        CATEGORIES.iter().find(|(_, n)| *n == name).map(|(id, _)| *id).or_else(|| {
            self.names.iter().position(|n| n == name).map(|i| FIRST_SCRIPT_CATEGORY + i as u16)
        })
    }

    fn name(&self, id: u16) -> Option<&str> {
        match id.checked_sub(FIRST_SCRIPT_CATEGORY) {
            Some(i) => self.names.get(usize::from(i)).map(String::as_str),
            None => CATEGORIES.iter().find(|(n, _)| *n == id).map(|(_, n)| *n),
        }
    }
}

fn categories(vm: &mut Runtime, e: &Shared) {
    const U: &str = "Unity.Profiling.LowLevel.Unsafe.ProfilerUnsafeUtility";
    let scripted = Arc::new(Mutex::new(Scripted::default()));
    let start = std::time::Instant::now();
    on(vm, e, U, &["get_Timestamp"], 0, true, move |_, _, _| Ok(Some(Value::I64(start.elapsed().as_nanos() as i64))));
    on(vm, e, U, &["get_TimestampToNanosecondsConversionRatio_Injected"], 1, true, |_, vm, a| {
        put_fields(vm, &a[0], &[("Numerator", Value::I64(1)), ("Denominator", Value::I64(1))])?;
        Ok(None)
    });
    on(vm, e, U, &["CreateFlow"], 1, true, |_, _, _| Ok(Some(Value::I32(0))));
    on(vm, e, U, &["FlowEvent"], 2, true, |_, _, _| Ok(None));
    // A managed string, UTF-16 or UTF-8 with a length.
    #[derive(Clone, Copy)]
    enum Form {
        Text,
        Wide,
        Utf8,
    }
    fn name(vm: &mut Runtime, a: &[Value], form: Form) -> R<String> {
        match form {
            Form::Text => text(vm, &a[0]),
            Form::Wide => super::modern_calls::native_name(vm, &a[0], &a[1], true),
            Form::Utf8 => super::modern_calls::native_name(vm, &a[0], &a[1], false),
        }
    }
    for (suffix, form) in [("", Form::Text), ("_Unsafe", Form::Wide), ("__Unmanaged", Form::Utf8)] {
        let arity = if matches!(form, Form::Text) { 1 } else { 2 };
        let table = scripted.clone();
        on(vm, e, U, &[&format!("GetCategoryByName{suffix}")], arity, true, move |_, vm, a| {
            let name = name(vm, a, form)?;
            let id = table.lock().map_err(|_| host("profiler categories"))?.find(&name);
            Ok(Some(Value::I32(id.map_or(0xffff, i32::from))))
        });
        let table = scripted.clone();
        on(vm, e, U, &[&format!("CreateCategory{suffix}")], arity + 1, true, move |_, vm, a| {
            let name = name(vm, a, form)?;
            let mut table = table.lock().map_err(|_| host("profiler categories"))?;
            if let Some(id) = table.find(&name) {
                return Ok(Some(Value::I32(id.into())));
            }
            if table.names.len() >= 1024 {
                return Err(host("too many profiler categories"));
            }
            table.names.push(name);
            Ok(Some(Value::I32(i32::from(FIRST_SCRIPT_CATEGORY) + table.names.len() as i32 - 1)))
        });
    }
    on(vm, e, "UnityEngine.Profiling.Profiler", &["GetCategoriesCount"], 0, true, {
        let table = scripted.clone();
        move |_, _, _| Ok(Some(Value::I32((CATEGORIES.len() + table.lock().map_err(|_| host("profiler categories"))?.names.len()) as i32)))
    });
    // Category colours only tint the profiler window.
    fn grey(e: &Engine, vm: &mut Runtime) -> R<Value> {
        e.layouts.make(vm, "UnityEngine.Color32", &[128.0, 128.0, 128.0, 255.0])
    }
    on(vm, e, U, &["GetCategoryColor_Injected"], 2, true, |e, vm, a| {
        let color = grey(e, vm)?;
        put(vm, &a[1], color)?;
        Ok(None)
    });
    on(vm, e, U, &["GetCategoryDescription_Injected"], 2, true, move |e, vm, a| {
        let id = a[0].as_i32()? as u16;
        let mut table = scripted.lock().map_err(|_| host("profiler categories"))?;
        let name = table.name(id).unwrap_or_default().to_owned();
        let at = match table.storage.get(&id) {
            Some(&at) => at,
            None => {
                let at = vm.allocate_domain_storage(name.len() + 1, 8)?;
                vm.write_native(at, &[name.as_bytes(), &[0]].concat())?;
                table.storage.insert(id, at);
                at
            }
        };
        let color = grey(e, vm)?;
        put_fields(vm, &a[1], &[
            ("Id", Value::I32(id.into())),
            ("Flags", Value::I32(0)),
            ("Color", color),
            ("NameUtf8Len", Value::I32(name.len() as i32)),
            ("NameUtf8", Value::NativeInt(at as isize)),
        ])?;
        Ok(None)
    });
}
