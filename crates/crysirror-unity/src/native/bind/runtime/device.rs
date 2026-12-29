// SPDX-License-Identifier: MPL-2.0
//! The rest of SystemInfo, Input and Light for the Windows standalone
//! player on the D3D11 device the other SystemInfo answers describe.
//!
//! The desktop has no battery report, accelerometer, gyroscope, location
//! service or vibration; geometry and tessellation stages, ray tracing,
//! sparse textures and compute programs are not executed by this renderer
//! and are reported unsupported. Light falloff tables and dirtiness only
//! feed the editor's lightmapper and are accepted without effect.
use super::*;
use std::collections::HashMap;
use std::sync::Mutex;

#[derive(Default)]
struct State {
    back_button_leaves_app: bool,
    compensate_sensors: Option<bool>,
    eat_key_press: Option<bool>,
    shadow_cull_distances: HashMap<i32, Vec<f32>>,
}

fn state() -> R<std::sync::MutexGuard<'static, State>> {
    static STATE: std::sync::OnceLock<Mutex<State>> = std::sync::OnceLock::new();
    STATE.get_or_init(Default::default).lock().map_err(|_| crate::native::host("device state lock"))
}

const LIGHT_CLASS: i32 = 108;

pub(super) fn install(vm: &mut Runtime, e: &Shared) {
    const SI: &str = "UnityEngine.SystemInfo";
    // BatteryStatus.Unknown with level -1: desktops report no battery.
    on(vm, e, SI, &["GetBatteryLevel", "get_batteryLevel"], 0, true, |_, _, _| Ok(Some(Value::F32(-1.0))));
    on(vm, e, SI, &["GetBatteryStatus", "get_batteryStatus"], 0, true, |_, _, _| Ok(Some(Value::I32(0))));
    on(vm, e, SI, &["GetGraphicsDeviceID", "get_graphicsDeviceID", "GetGraphicsDeviceVendorID", "get_graphicsDeviceVendorID"], 0, true, |_, _, _| Ok(Some(Value::I32(0))));
    let ints: [(&[&str], i32); 10] = [
        (&["GetMaxRenderTextureSize", "get_maxRenderTextureSize"], 16384),
        // D3D11 thread-group limits.
        (&["GetMaxComputeWorkGroupSize"], 1024),
        (&["GetMaxComputeWorkGroupSizeX"], 1024),
        (&["GetMaxComputeWorkGroupSizeY"], 1024),
        (&["GetMaxComputeWorkGroupSizeZ"], 64),
        (&["GetProcessorFrequencyMHz", "get_processorFrequency"], 3000),
        // RenderingThreadingMode.Direct, matching graphicsMultiThreaded = false.
        (&["GetRenderingThreadingMode"], 0),
        (&["SupportsMultisampledTextures", "get_supportsMultisampledTextures", "get_supportsStencil"], 1),
        (&["SupportsTextureWrapMirrorOnce", "get_supportsTextureWrapMirrorOnce"], 1),
        // No compute programs run, so no stage reads compute buffers.
        (&["MaxComputeBufferInputsCompute", "MaxComputeBufferInputsDomain", "MaxComputeBufferInputsFragment", "MaxComputeBufferInputsGeometry", "MaxComputeBufferInputsHull", "MaxComputeBufferInputsVertex"], 0),
    ];
    for (names, v) in ints {
        on(vm, e, SI, names, 0, true, move |_, _, _| Ok(Some(Value::I32(v))));
    }
    for name in [
        "GetGraphicsUVStartsAtTop", "get_graphicsUVStartsAtTop", "HasDynamicUniformArrayIndexingInFragmentShaders", "HasMipMaxLevel",
        "SupportsSparseTextures", "get_supportsSparseTextures", "Supports32bitsIndexBuffer", "Supports3DRenderTextures", "get_supports3DRenderTextures", "SupportsAudio", "get_supportsAudio",
        "SupportsMultisampleAutoResolve", "SupportsRawShadowDepthSampling", "get_supportsRawShadowDepthSampling", "SupportsRenderToCubemap",
        "get_supportsRenderToCubemap", "SupportsSeparatedRenderTargetsBlend", "get_supportsCubemapArrayTextures",
        "get_supportsAsyncCompute", "get_supportsGPUFence",
    ] {
        on(vm, e, SI, &[name], 0, true, |_, _, _| Ok(boolean(true)));
    }
    for name in [
        "HasHiddenSurfaceRemovalOnGPU", "IsGyroAvailable", "get_supportsGyroscope", "MinConstantBufferOffsetAlignment", "SupportsAccelerometer",
        "get_supportsAccelerometer", "SupportsGeometryShaders", "SupportsHardwareQuadTopology", "SupportsLocationService",
        "get_supportsLocationService", "SupportsMipStreaming", "SupportsRayTracing",
        "SupportsTessellationShaders", "SupportsVibration", "get_supportsVibration", "UsesLoadStoreActions",
    ] {
        on(vm, e, SI, &[name], 0, true, |_, _, _| Ok(boolean(false)));
    }
    // Unity 6 panels then pass their page tables as arrays, which property
    // blocks keep; a constant buffer bound to a block is not read.
    on(vm, e, SI, &["SupportsSetConstantBuffer"], 0, true, |e, _, _| Ok(boolean(!e.since(6000, 0))));
    on(vm, e, SI, &["SupportsBlendingOnRenderTextureFormat", "SupportsBlendingOnRenderTextureFormatNative"], 1, true, |_, _, a| {
        // Depth, shadow-map and integer formats do not blend.
        Ok(boolean(!matches!(a[0].as_i32()?, 1 | 3 | 7 | 18 | 19 | 21 | 22 | 23 | 26 | 27 | 28 | 29)))
    });
    on(vm, e, SI, &["SupportsVertexAttributeFormatNative"], 2, true, |_, _, a| {
        let dim = a[1].as_i32()?;
        Ok(boolean((1..=4).contains(&dim)))
    });

    const I: &str = "UnityEngine.Input";
    // No accelerometer events and no gyroscope on the desktop.
    on(vm, e, I, &["get_accelerationEventCount"], 0, true, |_, _, _| Ok(Some(Value::I32(0))));
    on(vm, e, I, &["GetAccelerationEvent_Injected", "INTERNAL_CALL_GetAccelerationEvent"], 2, true, |_, _, a| {
        Err(crysirror_dotnet::clr::Error::Managed {
            type_name: "System.IndexOutOfRangeException".into(),
            message: format!("acceleration event {} of 0", a[0].as_i32()?),
            stack_trace: Vec::new(),
        })
    });
    on(vm, e, I, &["GetGyroInternal", "mainGyroIndex_Internal"], 0, true, |_, _, _| Ok(Some(Value::I32(0))));
    for name in ["get_isGyroAvailable", "get_stylusTouchSupported"] {
        on(vm, e, I, &[name], 0, true, |_, _, _| Ok(boolean(false)));
    }
    // DeviceOrientation.Unknown.
    on(vm, e, I, &["get_deviceOrientation"], 0, true, |_, _, _| Ok(Some(Value::I32(0))));
    on(vm, e, I, &["get_backButtonLeavesApp"], 0, true, |_, _, _| Ok(boolean(state()?.back_button_leaves_app)));
    on(vm, e, I, &["set_backButtonLeavesApp"], 1, true, |_, _, a| {
        state()?.back_button_leaves_app = bool_arg(&a[0])?;
        Ok(None)
    });
    on(vm, e, I, &["get_compensateSensors"], 0, true, |_, _, _| Ok(boolean(state()?.compensate_sensors.unwrap_or(true))));
    on(vm, e, I, &["set_compensateSensors"], 1, true, |_, _, a| {
        state()?.compensate_sensors = Some(bool_arg(&a[0])?);
        Ok(None)
    });
    on(vm, e, I, &["get_eatKeyPressOnTextFieldFocus"], 0, true, |_, _, _| Ok(boolean(state()?.eat_key_press.unwrap_or(true))));
    on(vm, e, I, &["set_eatKeyPressOnTextFieldFocus"], 1, true, |_, _, a| {
        state()?.eat_key_press = Some(bool_arg(&a[0])?);
        Ok(None)
    });
    const L: &str = "UnityEngine.Light";
    // Lights of `type` whose culling mask includes `layer`, in load order.
    on(vm, e, L, &["GetLights"], 2, true, |e, vm, a| {
        let (ty, layer) = (a[0].as_i64()?, a[1].as_i32()?);
        let candidates: Vec<i32> = {
            let w = e.world()?;
            w.order.iter().copied().filter(|i| w.objects.get(i).is_some_and(|o| o.class == LIGHT_CLASS)).collect()
        };
        let mut found = Vec::new();
        for id in candidates {
            let (light_type, mask) = crate::native::bind::props::with_fields(e, id, |f, _| (f.int("m_Type").unwrap_or(1), f.int("m_CullingMask.m_Bits").unwrap_or(-1)))?;
            let active = { let w = e.world()?; w.owner(id).is_ok_and(|g| w.active_in_hierarchy(g)) };
            if active && light_type == ty && (0..32).contains(&layer) && (mask >> layer) & 1 == 1 {
                found.push(id);
            }
        }
        let element = e.managed_type(vm, "UnityEngine.Light")?;
        let values: Vec<Value> = { let w = e.world()?; found.iter().filter_map(|&i| w.wrapper(i).ok()).collect() };
        Ok(Some(Value::Object(vm.new_array(element, values)?)))
    });
    for name in ["SetAllLightsFalloffToInverseSquared", "SetAllLightsFalloffToUnityLegacy"] {
        on(vm, e, L, &[name], 0, true, |_, _, _| Ok(None));
    }
    on(vm, e, L, &["SetFalloffTable"], 1, false, |_, _, _| Ok(None));
    on(vm, e, L, &["SetLightDirty"], 0, false, |_, _, _| Ok(None));
    on(vm, e, L, &["get_layerShadowCullDistances"], 0, false, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        let values = state()?.shadow_cull_distances.get(&id).cloned().unwrap_or_else(|| vec![0.0; 32]);
        let ty = vm.builtin("System.Single");
        Ok(Some(Value::Object(vm.new_array(ty, values.into_iter().map(Value::F32).collect())?)))
    });
    on(vm, e, L, &["set_layerShadowCullDistances"], 1, false, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        let mut values = if a[1].is_null() { Vec::new() } else { vm.array_values(&a[1])?.iter().map(f32_arg).collect::<R<Vec<_>>>()? };
        values.resize(32, 0.0);
        state()?.shadow_cull_distances.insert(id, values);
        Ok(None)
    });
}
