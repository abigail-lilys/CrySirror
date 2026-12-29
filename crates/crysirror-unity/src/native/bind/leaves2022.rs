// SPDX-License-Identifier: MPL-2.0
//! The remaining single calls of 2020.1–2022.3, over state other modules own.
use super::{Engine, R, Shared, extras::{get_field, put_fields}, modern_calls::{native_name, read_vec3s}, on, physics::named, props};
use crate::managed::{self, Value as Field};
use crate::native::{host, math::{bool_arg, boolean, deref, f32_arg, put}, text};
use crysirror_dotnet::clr::{Runtime, Value};
use std::{collections::BTreeMap, sync::{Arc, Mutex}};

type Call = (&'static str, &'static str, usize, bool);

/// Bind `new` to the implementation of `known`, whose arguments are the same.
fn same(vm: &mut Runtime, e: &Shared, new: Call, known: Call) {
    if let Some(shared) = super::generated_wrappers::shared(vm, e, known.0, known.1, known.2, known.3) {
        on(vm, e, new.0, &[new.1], new.2, new.3, move |_, vm, a| shared(vm, a));
    }
}

fn constant(vm: &mut Runtime, e: &Shared, ty: &str, name: &str, arity: usize, is_static: bool, value: Option<Value>) {
    on(vm, e, ty, &[name], arity, is_static, move |_, _, _| Ok(value.clone()));
}

/// A setting only scripts read back.
fn setting(vm: &mut Runtime, e: &Shared, ty: &str, name: &str, default: Value) {
    let value = Arc::new(Mutex::new(default));
    let read = value.clone();
    on(vm, e, ty, &[&format!("get_{name}")], 0, true, move |_, _, _| Ok(Some(read.lock().map_err(|_| host("setting"))?.clone())));
    on(vm, e, ty, &[&format!("set_{name}")], 1, true, move |_, _, a| {
        *value.lock().map_err(|_| host("setting"))? = a[0].clone();
        Ok(None)
    });
}

fn me(e: &Engine, a: &[Value]) -> R<i32> {
    e.world()?.id(&a[0])
}

pub(super) fn install(vm: &mut Runtime, e: &Shared) {
    input(vm, e);
    objects(vm, e);
    drawing(vm, e);
    particles(vm, e);
    diagnostics(vm, e);
    physics(vm, e);
}

/// 2022.3 late patches name the input queries by UTF-8 pointer too.
fn input(vm: &mut Runtime, e: &Shared) {
    const UNSAFE: &str = "UnityEngine.Internal.InputUnsafeUtility";
    const INPUT: &str = "UnityEngine.Input";
    for name in ["GetAxis", "GetAxisRaw", "GetButton", "GetButtonDown", "GetButtonUp", "GetKeyString", "GetKeyDownString", "GetKeyUpString"] {
        let Some(shared) = super::generated_wrappers::shared(vm, e, INPUT, name, 1, true) else { continue };
        let direct = shared.clone();
        on(vm, e, UNSAFE, &[name], 1, true, move |_, vm, a| direct(vm, a));
        on(vm, e, UNSAFE, &[&format!("{name}__Unmanaged")], 2, true, move |_, vm, a| {
            let name = native_name(vm, &a[0], &a[1], false)?;
            let name = vm.string(&name)?;
            let _root = vm.root(name)?;
            shared(vm, &[Value::Object(name)])
        });
    }
}

fn scene_handle(vm: &mut Runtime, scene: &Value) -> R<i32> {
    let scene = deref(vm, scene)?;
    let handle = get_field(vm, &scene, "m_Handle")?;
    super::entity_ids::decode(vm, &handle)
}

fn instance_ids(vm: &mut Runtime, at: &Value, count: &Value) -> R<Vec<i32>> {
    let n = usize::try_from(count.as_i32()?).ok().filter(|n| *n <= crate::MAX_OBJECTS).ok_or_else(|| host("instance id count"))?;
    if n == 0 {
        return Ok(Vec::new());
    }
    let bytes = vm.read_native(at.as_native_int()? as usize, n * 4)?;
    Ok(bytes.chunks_exact(4).map(|b| i32::from_le_bytes(b.try_into().unwrap())).collect())
}

fn objects(vm: &mut Runtime, e: &Shared) {
    const RESOURCES: &str = "UnityEngine.Resources";
    on(vm, e, "UnityEngine.Component", &["GetComponentIndex"], 0, false, |e, _, a| {
        let w = e.world()?;
        let id = w.id(&a[0])?;
        let index = w.go(w.owner(id)?)?.components.iter().position(|c| *c == id);
        Ok(Some(Value::I32(index.map_or(-1, |i| i as i32))))
    });
    constant(vm, e, "UnityEngine.Object", "MarkDirty", 0, false, None);
    on(vm, e, RESOURCES, &["InstanceIDToObjectList"], 3, true, |e, vm, a| {
        let ids = instance_ids(vm, &a[0], &a[1])?;
        let values = {
            let w = e.world()?;
            ids.iter().map(|id| w.wrapper_opt(w.generation_from_instance_id(*id))).collect()
        };
        vm.list_assign(a[2].as_object()?, values)?;
        Ok(None)
    });
    on(vm, e, RESOURCES, &["InstanceIDsToValidArray_Internal"], 4, true, |e, vm, a| {
        let ids = instance_ids(vm, &a[0], &a[1])?;
        if a[3].as_i32()? != ids.len() as i32 {
            return Err(host("the validity array must match the instance ids"));
        }
        let valid: Vec<u8> = {
            let w = e.world()?;
            ids.iter().map(|id| u8::from(w.generation_from_instance_id(*id).is_some())).collect()
        };
        if !valid.is_empty() {
            vm.write_native(a[2].as_native_int()? as usize, &valid)?;
        }
        Ok(None)
    });
    same(vm, e, (RESOURCES, "UnloadAssetImplResourceManager", 1, true), (RESOURCES, "UnloadAsset", 1, true));

    const SCENES: &str = "UnityEngine.SceneManagement.SceneManager";
    on(vm, e, SCENES, &["CanSetAsActiveScene_Injected"], 1, true, |e, vm, a| {
        let handle = scene_handle(vm, &a[0])?;
        Ok(boolean(e.world()?.scene(handle).is_some_and(|s| s.loaded)))
    });
    if let Some(shared) = super::generated_wrappers::shared(vm, e, SCENES, "MoveGameObjectToScene_Injected", 2, true) {
        on(vm, e, SCENES, &["MoveGameObjectsToSceneByInstanceId_Injected"], 3, true, move |e, vm, a| {
            for id in instance_ids(vm, &a[0], &a[1])? {
                let object = {
                    let w = e.world()?;
                    w.wrapper_opt(w.generation_from_instance_id(id))
                };
                if !object.is_null() {
                    shared(vm, &[object, a[2].clone()])?;
                }
            }
            Ok(None)
        });
    }
    // Placed at the original's local position, into the given scene.
    on(vm, e, "UnityEngine.GameObject", &["InstantiateGameObjects_Injected"], 5, true, |e, vm, a| {
        let source = {
            let w = e.world()?;
            w.wrapper_opt(w.generation_from_instance_id(a[0].as_i32()?))
        };
        if source.is_null() {
            return Err(host("InstantiateGameObjects: the source instance id is not loaded"));
        }
        let handle = scene_handle(vm, &a[4])?;
        let scene = e.world()?.scene(handle).is_some().then_some(handle);
        let (mut objects, mut transforms) = (Vec::new(), Vec::new());
        for _ in 0..a[3].as_i32()?.max(0) {
            let copy = super::core::clone_into(e, vm, &source, None, scene, |_, _, _| Ok(()))?;
            let w = e.world()?;
            let go = w.id(&copy)?;
            objects.extend(w.instance_id(go)?.to_le_bytes());
            transforms.extend(w.instance_id(w.transform_of(go)?)?.to_le_bytes());
        }
        for (at, bytes) in [(&a[1], objects), (&a[2], transforms)] {
            if !bytes.is_empty() {
                vm.write_native(at.as_native_int()? as usize, &bytes)?;
            }
        }
        Ok(None)
    });

    const TRANSFORM: &str = "UnityEngine.Transform";
    // An editor-only link of the scale axes.
    constant(vm, e, TRANSFORM, "IsConstrainProportionsScale", 0, false, boolean(false));
    constant(vm, e, TRANSFORM, "SetConstrainProportionsScale", 1, false, None);

    on(vm, e, "UnityEngine.TextAsset", &["GetPreviewBytes"], 1, false, |e, vm, a| {
        let limit = usize::try_from(a[1].as_i32()?).unwrap_or(0);
        let bytes = super::material::script_bytes(&*e.world()?, &a[0])?.iter().take(limit).copied().collect::<Vec<_>>();
        Ok(Some(Value::Object(vm.new_byte_array(bytes)?)))
    });

    const TRAIL: &str = "UnityEngine.TrailRenderer";
    on(vm, e, TRAIL, &["AddPositionsWithNativeContainer"], 2, false, |e, vm, a| {
        let id = me(e, a)?;
        let count = usize::try_from(a[2].as_i32()?).map_err(|_| host("negative position count"))?;
        let mut all = super::lines::positions(e, id)?;
        all.extend(read_vec3s(vm, &a[1], count)?);
        super::lines::store_positions(e, id, &all)?;
        Ok(None)
    });
    // Points fade by dropping out, so every stored one is visible.
    same(vm, e, (TRAIL, "GetVisiblePositions", 1, false), (TRAIL, "GetPositions", 1, false));

    const TERRAIN: &str = "UnityEngine.Terrain";
    if let Some(all) = super::generated_wrappers::shared(vm, e, TERRAIN, "get_activeTerrains", 0, true) {
        on(vm, e, TERRAIN, &["Internal_FillActiveTerrainList"], 1, true, move |_, vm, a| {
            let array = all(vm, &[])?.ok_or_else(|| host("terrain list"))?;
            let values = vm.array_values(&array)?;
            vm.list_assign(a[0].as_object()?, values)?;
            Ok(None)
        });
    }
    constant(vm, e, TERRAIN, "GetKeepUnusedCameraRenderingResources", 1, false, boolean(false));
    constant(vm, e, TERRAIN, "SetKeepUnusedCameraRenderingResources", 2, false, None);
    for (name, edges) in [("get_pointCount", 0), ("get_edgeCount", 1)] {
        on(vm, e, "UnityEngine.EdgeCollider2D", &[name], 0, false, move |e, _, a| {
            let id = me(e, a)?;
            let points = props::with_fields(e, id, |f, _| match props::field(f, "m_Points") {
                Some(Field::Array(points)) => points.len() as i32,
                _ => 0,
            })?;
            Ok(Some(Value::I32((points - edges).max(0))))
        });
    }
    on(vm, e, "UnityEngine.EdgeCollider2D", &["SetPoints"], 1, false, |e, vm, a| {
        let id = me(e, a)?;
        let mut points = Vec::new();
        for point in vm.list_values(a[1].as_object()?)? {
            points.push(Field::Floats(e.layouts.vec2(vm, &point)?.to_array().to_vec()));
        }
        // An edge has at least two points.
        if points.len() < 2 {
            return Ok(boolean(false));
        }
        props::update_fields(e, id, |f| props::set_field(f, "m_Points", Field::Array(points)))?;
        Ok(boolean(true))
    });
}

fn drawing(vm: &mut Runtime, e: &Shared) {
    const MATHF: &str = "UnityEngine.Mathf";
    if let Some(noise) = super::generated_wrappers::shared(vm, e, MATHF, "PerlinNoise", 2, true) {
        on(vm, e, MATHF, &["PerlinNoise1D"], 1, true, move |_, vm, a| noise(vm, &[a[0].clone(), Value::F32(0.0)]));
    }
    on(vm, e, "UnityEngine.Matrix4x4", &["CompareApproximately_Injected"], 3, true, |e, vm, a| {
        let (x, y) = (e.layouts.mat4(vm, &a[0])?, e.layouts.mat4(vm, &a[1])?);
        Ok(boolean(x.abs_diff_eq(y, f32_arg(&a[2])?)))
    });
    // (primaries, white point, transfer function) by ColorGamut.
    const GAMUT: &str = "UnityEngine.ColorGamutUtility";
    for (column, name) in ["GetColorPrimaries", "GetWhitePoint", "GetTransferFunction"].into_iter().enumerate() {
        on(vm, e, GAMUT, &[name], 1, true, move |_, _, a| {
            const ROWS: [[i32; 3]; 7] = [[0, 0, 0], [0, 0, 1], [1, 0, 1], [2, 0, 0], [1, 0, 2], [1, 0, 2], [2, 0, 4]];
            let row = usize::try_from(a[0].as_i32()?).ok().and_then(|i| ROWS.get(i)).copied().unwrap_or([-1; 3]);
            Ok(Some(Value::I32(row[column])))
        });
    }
    on(vm, e, "UnityEngine.Material", &["HasConstantBufferImpl"], 1, false, |e, _, a| {
        let key = (me(e, a)?, super::renderer::prop_name(e, &a[1])?);
        Ok(boolean(e.gfx()?.material_constants.contains_key(&key)))
    });
    on(vm, e, "UnityEngine.MaterialPropertyBlock", &["HasConstantBufferImpl"], 1, false, |e, vm, a| {
        let name = super::renderer::prop_name(e, &a[1])?;
        let (_, data) = super::renderer::block(e, vm, &a[0])?;
        Ok(boolean(data.constant_buffers.get(&name).is_some_and(|r| r.buffer != 0)))
    });
    on(vm, e, "UnityEngine.Material", &["HasBufferImpl"], 1, false, |e, _, a| {
        let id = me(e, a)?;
        let name = super::renderer::prop_name(e, &a[1])?;
        Ok(boolean(e.gfx()?.material_buffers.contains_key(&(id, name))))
    });

    const TARGET: &str = "UnityEngine.RenderTexture";
    on(vm, e, TARGET, &["SetMipMapCount"], 1, false, |e, _, a| {
        let id = me(e, a)?;
        let count = i64::from(a[1].as_i32()?);
        props::update_fields(e, id, |f| props::set_field(f, "m_MipCount", Field::Int(count)))?;
        Ok(None)
    });
    on(vm, e, TARGET, &["SetShadowSamplingMode"], 1, false, |e, _, a| {
        let id = me(e, a)?;
        let mode = i64::from(a[1].as_i32()?);
        props::update_fields(e, id, |f| props::set_field(f, "m_ShadowSamplingMode", Field::Int(mode)))?;
        Ok(None)
    });

    const COMPUTE: &str = "UnityEngine.ComputeShader";
    for (name, enable) in [("EnableKeyword", true), ("DisableKeyword", false)] {
        on(vm, e, COMPUTE, &[name], 1, false, move |e, vm, a| {
            let id = me(e, a)?;
            let name = text(vm, &a[1])?;
            super::shader_keywords::set_compute(e, id, name, enable)?;
            Ok(None)
        });
    }
    on(vm, e, COMPUTE, &["IsKeywordEnabled"], 1, false, |e, vm, a| {
        let id = me(e, a)?;
        let name = text(vm, &a[1])?;
        Ok(boolean(e.gfx()?.compute_keywords.get(&id).is_some_and(|all| all.contains(&name))))
    });
    // Kernels are not executed.
    constant(vm, e, COMPUTE, "IsSupported", 1, false, boolean(false));

    const VARIANTS: &str = "UnityEngine.ShaderVariantCollection";
    if let Some(warm) = super::generated_wrappers::shared(vm, e, VARIANTS, "WarmUp", 0, false) {
        on(vm, e, VARIANTS, &["WarmUpProgressively"], 1, false, move |_, vm, a| {
            warm(vm, &a[..1])?;
            Ok(boolean(true))
        });
    }
    if let (Some(count), Some(warm)) = (super::generated_wrappers::shared(vm, e, VARIANTS, "get_variantCount", 0, false), super::generated_wrappers::shared(vm, e, VARIANTS, "get_isWarmedUp", 0, false)) {
        on(vm, e, VARIANTS, &["get_warmedUpVariantCount"], 0, false, move |_, vm, a| {
            let done = warm(vm, a)?.is_some_and(|v| v != Value::I32(0));
            if done { count(vm, a) } else { Ok(Some(Value::I32(0))) }
        });
    }

    // Texture mipmap limit groups: names with a limit bias of their own.
    const GROUPS: &str = "UnityEngine.TextureMipmapLimitGroups";
    const QUALITY: &str = "UnityEngine.QualitySettings";
    let groups = Arc::new(Mutex::new(BTreeMap::<String, (i32, i32)>::new()));
    let table = groups.clone();
    on(vm, e, GROUPS, &["GetGroups"], 0, true, move |e, vm, _| {
        let names: Vec<String> = table.lock().map_err(|_| host("mipmap limit groups"))?.keys().cloned().collect();
        let mut values = Vec::new();
        for name in names {
            values.push(e.string(vm, &name)?.unwrap_or(Value::Null));
        }
        let ty = crysirror_dotnet::clr::TypeHandle::builtin(14);
        Ok(Some(Value::Object(vm.new_array(ty, values)?)))
    });
    let table = groups.clone();
    on(vm, e, GROUPS, &["HasGroup"], 1, true, move |_, vm, a| {
        let name = text(vm, &a[0])?;
        Ok(boolean(table.lock().map_err(|_| host("mipmap limit groups"))?.contains_key(&name)))
    });
    let table = groups.clone();
    on(vm, e, QUALITY, &["GetTextureMipmapLimitSettings_Injected"], 2, true, move |_, vm, a| {
        let name = text(vm, &a[0])?;
        let (mode, bias) = table.lock().map_err(|_| host("mipmap limit groups"))?.get(&name).copied().unwrap_or((0, 0));
        put_fields(vm, &a[1], &[("<limitBiasMode>k__BackingField", Value::I32(mode)), ("<limitBias>k__BackingField", Value::I32(bias))])?;
        Ok(None)
    });
    on(vm, e, QUALITY, &["SetTextureMipmapLimitSettings_Injected"], 2, true, move |_, vm, a| {
        let name = text(vm, &a[0])?;
        let v = deref(vm, &a[1])?;
        let mode = get_field(vm, &v, "<limitBiasMode>k__BackingField")?.as_i32()?;
        let bias = get_field(vm, &v, "<limitBias>k__BackingField")?.as_i32()?;
        // Only groups the project declares can be set.
        if let Some(row) = groups.lock().map_err(|_| host("mipmap limit groups"))?.get_mut(&name) {
            *row = (mode, bias);
        }
        Ok(None)
    });
    on(vm, e, "UnityEngine.Rendering.OnDemandRendering", &["GetEffectiveRenderFrameRate"], 0, true, |e, _, _| {
        let delta = e.clock()?.unscaled_delta;
        Ok(Some(Value::F32(if delta > 0.0 { (1.0 / delta) as f32 } else { 0.0 })))
    });
    constant(vm, e, "UnityEngine.ReflectionProbe", "UpdateCachedState", 0, true, None);
    constant(vm, e, "UnityEngine.FrameTimingManager", "IsFeatureEnabled", 0, true, boolean(false));
    setting(vm, e, "UnityEngine.Rendering.LoadStoreActionDebugModeSettings", "LoadStoreDebugModeEnabled", Value::I32(0));
    const DEVICE: &str = "UnityEngine.Experimental.Rendering.GraphicsDeviceSettings";
    setting(vm, e, DEVICE, "waitForPresentSyncPoint", Value::I32(0));
    setting(vm, e, DEVICE, "graphicsJobsSyncPoint", Value::I32(0));
    constant(vm, e, "UnityEngine.Experimental.Rendering.BuiltinRuntimeReflectionSystem", "BuiltinUpdate", 0, true, boolean(false));

    const SCREEN: &str = "UnityEngine.Screen";
    fn display(e: &Engine, vm: &mut Runtime, id: isize) -> R<Value> {
        let [width, height] = super::runtime::display_mode(e, id)?.system;
        let name = e.string(vm, "Display")?.unwrap_or(Value::Null);
        let ty = e.managed_type(vm, "UnityEngine.DisplayInfo")?;
        let blank = vm.default_value(&ty)?;
        let rate = if matches!(get_field(vm, &blank, "refreshRate")?, Value::Struct(_)) {
            named(e, vm, "UnityEngine.RefreshRate", &[("numerator", Value::I32(60)), ("denominator", Value::I32(1))])?
        } else {
            Value::I32(60)
        };
        let area = named(e, vm, "UnityEngine.RectInt", &[
            ("m_XMin", Value::I32(0)), ("m_YMin", Value::I32(0)), ("m_Width", Value::I32(width as i32)), ("m_Height", Value::I32(height as i32)),
        ])?;
        named(e, vm, "UnityEngine.DisplayInfo", &[
            ("handle", Value::I64(id as i64 + 1)),
            ("width", Value::I32(width as i32)), ("height", Value::I32(height as i32)), ("refreshRate", rate), ("workArea", area), ("name", name),
        ])
    }
    on(vm, e, SCREEN, &["GetDisplayLayoutImpl"], 1, true, |e, vm, a| {
        let mut displays = vec![0];
        displays.extend(e.gfx()?.active_displays.iter().copied().filter(|&i| i > 0 && i < isize::MAX));
        displays.sort_unstable();
        let entries = displays.into_iter().map(|id| display(e, vm, id)).collect::<R<Vec<_>>>()?;
        vm.list_assign(a[0].as_object()?, entries)?;
        Ok(None)
    });
    on(vm, e, SCREEN, &["GetMainWindowDisplayInfo_Injected"], 1, true, |e, vm, a| {
        let current = e.gfx()?.main_window.0;
        let info = display(e, vm, current)?;
        put(vm, &a[0], info)?;
        Ok(None)
    });
    // Screen positions are display-local. Do not change desktop monitor origins
    // (Display.RelativeMouseAt) or move an unrelated OS window.
    on(vm, e, SCREEN, &["GetMainWindowPosition_Injected"], 1, true, |e, vm, a| {
        let [x, y] = e.gfx()?.main_window.1;
        put_fields(vm, &a[0], &[("m_X", Value::I32(x)), ("m_Y", Value::I32(y))])?;
        Ok(None)
    });
    const MOVE: &str = "MoveMainWindowImpl_Injected";
    let pointer = vm.assemblies().any(|(module, asm)| {
        asm.name == "UnityEngine.CoreModule" && vm.find_method(module, SCREEN, MOVE, 2)
            .and_then(|m| asm.method(m.token))
            .is_ok_and(|m| m.signature.return_type == crysirror_dotnet::clr::metadata::TypeSig::I)
    });
    // Bind the actual injected entry so the managed wrapper still calls
    // AsyncOperation.BindingsMarshaller.ConvertToManaged on pointer releases.
    super::register(vm, e, SCREEN, MOVE, 2, true, Arc::new(move |e, vm, a| {
        let id = super::runtime::display_index(e, get_field(vm, &a[0], "handle")?.as_i64()?)?;
        let x = get_field(vm, &a[1], "m_X")?.as_i32()?;
        let y = get_field(vm, &a[1], "m_Y")?.as_i32()?;
        Ok(Some(e.move_window(vm, (id, [x, y]), pointer)?))
    }));
}

fn particles(vm: &mut Runtime, e: &Shared) {
    const RENDERER: &str = "UnityEngine.ParticleSystemRenderer";
    const WEIGHTS: [&str; 4] = ["m_MeshWeighting", "m_MeshWeighting1", "m_MeshWeighting2", "m_MeshWeighting3"];
    on(vm, e, RENDERER, &["GetMeshWeightings"], 1, false, |e, vm, a| {
        let id = me(e, a)?;
        let array = a[1].as_object()?;
        let n = vm.array_values(&a[1])?.len().min(WEIGHTS.len());
        for (index, field) in WEIGHTS.iter().enumerate().take(n) {
            let weight = props::get_num(e, id, field, 1.0)? as f32;
            vm.write_byref(&crysirror_dotnet::clr::value::ManagedByRef::ArrayElement { array, index }, Value::F32(weight))?;
        }
        Ok(Some(Value::I32(n as i32)))
    });
    on(vm, e, RENDERER, &["SetMeshWeightings"], 2, false, |e, vm, a| {
        let id = me(e, a)?;
        let values = vm.array_values(&a[1])?;
        let count = usize::try_from(a[2].as_i32()?).unwrap_or(0);
        for (value, field) in values.iter().take(count).zip(WEIGHTS) {
            let value = Field::Float(f64::from(f32_arg(value)?));
            props::update_fields(e, id, |f| props::set_field(f, field, value))?;
        }
        Ok(None)
    });
    on(vm, e, RENDERER, &["GetActiveTrailVertexStreams"], 1, false, |e, vm, a| {
        let (f, _) = props::component_fields(e, me(e, a)?)?;
        let streams: Vec<i32> = match props::field(&f, "m_TrailVertexStreams") {
            Some(Field::Bytes(b)) => b.iter().map(|&x| i32::from(x)).collect(),
            Some(Field::Array(v)) => v.iter().filter_map(|x| props::num(Some(x)).map(|n| n as i32)).collect(),
            _ => vec![0, 1, 3, 4],
        };
        vm.list_assign(a[1].as_object()?, streams.into_iter().map(Value::I32).collect())?;
        Ok(None)
    });
    on(vm, e, RENDERER, &["SetActiveTrailVertexStreams"], 1, false, |e, vm, a| {
        let id = me(e, a)?;
        let items = vm.list_values(a[1].as_object()?)?;
        let bytes = items.iter().map(|v| v.as_i32().map(|n| n.clamp(0, 255) as u8).map_err(Into::into)).collect::<R<Vec<_>>>()?;
        props::update_fields(e, id, |f| props::set_field(f, "m_TrailVertexStreams", Field::Bytes(bytes)))?;
        Ok(None)
    });

    // Since 2020.2 collision planes and trigger colliders are open lists.
    fn list(e: &Engine, vm: &mut Runtime, module: &Value, path: &str) -> R<(i32, Vec<managed::Value>)> {
        let module = deref(vm, module)?;
        let system = get_field(vm, &module, "m_ParticleSystem")?;
        let id = e.world()?.id(&system)?;
        let (f, _) = props::component_fields(e, id)?;
        let rows = match props::field(&f, path) { Some(Field::Array(v)) => v.clone(), _ => Vec::new() };
        Ok((id, rows))
    }
    for (module, path, kind) in [
        ("UnityEngine.ParticleSystem+CollisionModule", "CollisionModule.m_Planes", "Plane"),
        ("UnityEngine.ParticleSystem+TriggerModule", "TriggerModule.primitives", "Collider"),
    ] {
        let store = move |e: &Engine, id: i32, rows: Vec<Field>| -> R<()> {
            props::update_fields(e, id, |f| props::set_field(f, path, Field::Array(rows)))?;
            e.particles()?.values_revision += 1;
            Ok(())
        };
        let pointer = |e: &Engine, v: &Value| -> R<Field> {
            let id = e.world()?.try_id(v).map_or(0, i64::from);
            Ok(Field::PPtr(crate::PPtr { file_id: props::INSTANCE_FILE, path_id: id }))
        };
        on(vm, e, module, &[&format!("Add{kind}_Injected")], 2, true, move |e, vm, a| {
            let (id, mut rows) = list(e, vm, &a[0], path)?;
            rows.push(pointer(e, &a[1])?);
            store(e, id, rows)?;
            Ok(None)
        });
        on(vm, e, module, &[&format!("Remove{kind}_Injected")], 2, true, move |e, vm, a| {
            let (id, mut rows) = list(e, vm, &a[0], path)?;
            let index = usize::try_from(a[1].as_i32()?).ok().filter(|i| *i < rows.len()).ok_or_else(|| host("particle module list index out of bounds"))?;
            rows.remove(index);
            store(e, id, rows)?;
            Ok(None)
        });
        on(vm, e, module, &[&format!("Remove{kind}Object_Injected")], 2, true, move |e, vm, a| {
            let (id, rows) = list(e, vm, &a[0], path)?;
            let file = props::component_fields(e, id)?.1;
            let gone = e.world()?.try_id(&a[1]);
            let mut kept = Vec::new();
            for row in rows {
                let target = match &row {
                    Field::PPtr(p) => {
                        let v = props::resolve_pointer(e, vm, file, Some(p.clone()))?;
                        e.world()?.try_id(&v)
                    }
                    _ => None,
                };
                if gone.is_none() || target != gone {
                    kept.push(row);
                }
            }
            store(e, id, kept)?;
            Ok(None)
        });
    }
}

fn physics(vm: &mut Runtime, e: &Shared) {
    const PHYSICS: &str = "UnityEngine.Physics";
    // Bodies are drawn at their simulated poses; nothing is interpolated.
    for name in ["InterpolateBodies_Internal_Injected", "ResetInterpolationPoses_Internal_Injected"] {
        constant(vm, e, PHYSICS, name, 1, true, None);
    }
    for name in ["UnbindAllSceneHandles", "UnbindAllStreamHandles"] {
        constant(vm, e, "UnityEngine.Animations.AnimatorJobExtensions", &format!("Internal{name}"), 1, true, None);
    }
    constant(vm, e, "UnityEngine.Animations.AnimationLayerMixerPlayable", "SetSingleLayerOptimizationInternal", 2, true, None);

    // A graph can be locked to a frame rate; evaluation stays per frame.
    const GRAPH: &str = "UnityEngine.Playables.PlayableGraph";
    let rates = Arc::new(Mutex::new(BTreeMap::<isize, i32>::new()));
    let table = rates.clone();
    on(vm, e, GRAPH, &["EnableMatchFrameRate_Injected"], 2, true, move |_, vm, a| {
        let graph = super::playables::handle_value(vm, &a[0])?;
        let rate = deref(vm, &a[1])?;
        let rate = get_field(vm, &rate, "m_Rate")?.as_i32()?;
        table.lock().map_err(|_| host("graph frame rates"))?.insert(graph, rate);
        Ok(None)
    });
    let table = rates.clone();
    on(vm, e, GRAPH, &["DisableMatchFrameRate_Injected"], 1, true, move |_, vm, a| {
        let graph = super::playables::handle_value(vm, &a[0])?;
        table.lock().map_err(|_| host("graph frame rates"))?.remove(&graph);
        Ok(None)
    });
    let table = rates.clone();
    on(vm, e, GRAPH, &["IsMatchFrameRateEnabled_Injected"], 1, true, move |_, vm, a| {
        let graph = super::playables::handle_value(vm, &a[0])?;
        Ok(boolean(table.lock().map_err(|_| host("graph frame rates"))?.contains_key(&graph)))
    });
    on(vm, e, GRAPH, &["GetFrameRate_Injected"], 2, true, move |_, vm, a| {
        let graph = super::playables::handle_value(vm, &a[0])?;
        let rate = rates.lock().map_err(|_| host("graph frame rates"))?.get(&graph).copied().unwrap_or(0);
        put_fields(vm, &a[1], &[("m_Rate", Value::I32(rate))])?;
        Ok(None)
    });
}

/// Editor, test and vendor tooling a player answers as absent.
fn diagnostics(vm: &mut Runtime, e: &Shared) {
    let (no, zero) = (boolean(false), Some(Value::I32(0)));
    for (ty, name, arity, value) in [
        ("UnityEngine.FrameDebugger", "IsLocalEnabled", 0, no.clone()),
        ("UnityEngine.FrameDebugger", "IsRemoteEnabled", 0, no.clone()),
        ("UnityEngine.GUIDebugger", "get_active", 0, no.clone()),
        ("UnityEngine.GUIStyle", "IsTooltipActive", 1, no.clone()),
        ("UnityEngine.Apple.FrameCapture", "IsDestinationSupportedImpl", 1, no.clone()),
        ("UnityEngine.NVIDIA.NVUnityPlugin", "IsLoaded", 0, no.clone()),
        ("UnityEngine.NVIDIA.NVUnityPlugin", "Load", 0, no.clone()),
        ("UnityEngine.Android.AndroidAssetPacks", "CoreUnityAssetPacksDownloaded", 0, no.clone()),
        ("UnityEngine.Microphone", "get_isAnyDeviceRecording", 0, no.clone()),
        ("UnityEngine.Event", "ClearEvents", 0, None),
        ("UnityEngine.PlayerConnectionInternal", "PollInternal", 0, None),
        ("UnityEngine.TestTools.Coverage", "set_enabled", 1, None),
        ("UnityEngine.Application", "SimulateMemoryUsage", 1, None),
        ("UnityEngine.Debug", "ExtractStackTraceNoAlloc", 3, zero.clone()),
        ("UnityEngine.UIElements.UIElementsRuntimeUtilityNative", "VisualElementCreation", 0, None),
        ("UnityEngine.ResourcesAPIInternal+EntitiesAssetGC", "EnableEntitiesAssetGCCallback", 0, None),
        ("UnityEngine.SubsystemsImplementation.SubsystemDescriptorStore", "ReportSingleSubsystemAnalytics", 1, None),
    ] {
        constant(vm, e, ty, name, arity, true, value);
    }
    on(vm, e, "UnityEngine.Gizmos", &["get_exposure"], 0, true, |_, _, _| Ok(Some(Value::Null)));
    constant(vm, e, "UnityEngine.Gizmos", "get_probeSize", 0, true, Some(Value::F32(0.0)));
    setting(vm, e, "UnityEngine.Analytics.AnalyticsCommon", "ugsAnalyticsEnabledInternal", Value::I32(0));
    on(vm, e, "UnityEngine.Analytics.Analytics", &["get_dashboardUrlInternal"], 0, true, |e, vm, _| e.string(vm, ""));
    const PNG: &str = "UnityEngine.ImageConversion";
    let legacy = Arc::new(Mutex::new(false));
    let read = legacy.clone();
    on(vm, e, PNG, &["GetEnableLegacyPngGammaRuntimeLoadBehavior"], 0, true, move |_, _, _| Ok(boolean(*read.lock().map_err(|_| host("PNG gamma"))?)));
    on(vm, e, PNG, &["SetEnableLegacyPngGammaRuntimeLoadBehavior"], 1, true, move |_, _, a| {
        *legacy.lock().map_err(|_| host("PNG gamma"))? = bool_arg(&a[0])?;
        Ok(None)
    });
}

#[test]
#[ignore = "requires the installed original Mono UnityEngine modules"]
fn original_screen_display_records() -> anyhow::Result<()> {
    use crate::native::{bind, session};
    use std::{env, fs, path::PathBuf};
    let dir = PathBuf::from(env::var("UNITY_FRAMEWORK_DIR")?);
    let version = env::var("UNITY_FRAMEWORK_VERSION")?;
    let mut vm = Runtime::with_game_config(Default::default());
    use anyhow::Context;
    for name in ["Unity.Scripting", "mscorlib", "netstandard", "UnityEngine.ScriptingModule"] {
        let file = dir.join(format!("{name}.dll"));
        if file.is_file() { vm.load_assembly(&fs::read(file)?)?; }
    }
    let asm = vm.load_assembly(&fs::read(dir.join("UnityEngine.CoreModule.dll"))?)?;
    let engine = session::empty_engine_for_target(&version, [872, 471], Some(24));
    bind::install(&mut vm, &engine);
    let info = vm.find_type(asm, "UnityEngine.DisplayInfo")?;
    let mut ty = vm.builtin("System.Collections.Generic.List`1");
    ty.generic_args = vec![info.clone()].into();
    let blank = vm.default_value(&info)?;
    let list = vm.new_list(&ty, vec![blank.clone(), blank])?;
    let _root = vm.root(list)?;
    let current = vm.find_method(asm, "UnityEngine.Screen", "get_mainWindowDisplayInfo", 0)?;
    let layout = vm.find_method(asm, "UnityEngine.Screen", "GetDisplayLayout", 1)?;
    for [w, h] in [[872, 471], [1280, 720]] {
        *engine.screen.lock().unwrap() = [w, h];
        let main = vm.invoke(current.clone(), &[])?.expect("main display");
        vm.invoke(layout.clone(), &[Value::Object(list)])?;
        let entries = vm.list_values(list)?;
        assert_eq!(entries.len(), 1);
        for value in [&main, &entries[0]] {
            assert_eq!(get_field(&vm, value, "width")?.as_i32()?, w as i32);
            assert_eq!(get_field(&vm, value, "height")?.as_i32()?, h as i32);
            let name = get_field(&vm, value, "name")?;
            assert_eq!(String::from_utf16_lossy(&vm.string_value(&name)?), "Display");
            let area = get_field(&vm, value, "workArea")?;
            assert_eq!(get_field(&vm, &area, "m_Width")?.as_i32()?, w as i32);
            assert_eq!(get_field(&vm, &area, "m_Height")?.as_i32()?, h as i32);
        }
    }
    let movement = vm.find_method(asm, "UnityEngine.Screen", "MoveMainWindowTo", 2)?;
    let read = vm.find_method(asm, "UnityEngine.Screen", "get_mainWindowPosition", 0)?;
    let done = vm.find_method(asm, "UnityEngine.AsyncOperation", "get_isDone", 0)?;
    let check = |vm: &mut Runtime, xy: [i32; 2]| -> anyhow::Result<()> {
        let value = vm.invoke(read.clone(), &[])?.unwrap();
        assert_eq!(get_field(vm, &value, "m_X")?.as_i32()?, xy[0]);
        assert_eq!(get_field(vm, &value, "m_Y")?.as_i32()?, xy[1]);
        Ok(())
    };
    let target = named(&engine, &mut vm, "UnityEngine.Vector2Int", &[
        ("m_X", Value::I32(-13)), ("m_Y", Value::I32(71)),
    ])?;
    let reference = |vm: &mut Runtime, value| -> anyhow::Result<_> {
        let array = vm.new_array(info.clone(), vec![value])?;
        Ok(Value::ByRef(crysirror_dotnet::clr::value::ManagedByRef::ArrayElement { array, index: 0 }))
    };
    let blank = vm.default_value(&info)?;
    let invalid = reference(&mut vm, blank)?;
    assert!(vm.invoke(movement.clone(), &[invalid, target.clone()]).is_err());
    assert!(engine.ops.lock().unwrap().0.is_empty());
    let mut extra = super::runtime::display_mode(&engine, 2)?;
    extra.system = [1600, 900];
    engine.gfx()?.display_modes.insert(2, extra);
    engine.gfx()?.active_displays.insert(2);
    vm.invoke(layout, &[Value::Object(list)])?;
    let entries = vm.list_values(list)?;
    assert_eq!(entries.len(), 2);
    if let Ok(get) = vm.find_method(asm, "UnityEngine.DisplayInfo", "GetResolutions", 1) {
        for (display, w) in entries.iter().zip([1280, 1600]) {
            let modes = vm.invoke(get.clone(), std::slice::from_ref(display))?.unwrap();
            let modes = vm.array_values(&modes)?;
            assert_eq!(modes.len(), 1);
            assert_eq!(get_field(&vm, &modes[0], "m_Width")?.as_i32()?, w);
        }
    }
    let second = reference(&mut vm, entries[1].clone())?;
    let op = vm.invoke(movement, &[second, target]).context("Screen.MoveMainWindowTo")?.unwrap();
    assert!(matches!(op, Value::Object(_)), "move operation: {op:?}");
    let _keep = vm.root(op.as_object()?)?;
    let args = std::slice::from_ref(&op);
    assert_eq!(vm.invoke(done.clone(), args).context("isDone before move")?, Some(Value::I32(0)));
    check(&mut vm, [0, 0]).context("initial position")?;
    engine.complete_deferred(&mut vm).context("commit move")?;
    check(&mut vm, [-13, 71])?;
    assert_eq!(vm.invoke(done, args)?, Some(Value::I32(1)));
    let moved = vm.invoke(current, &[])?.unwrap();
    assert_eq!(get_field(&vm, &moved, "handle")?, get_field(&vm, &entries[1], "handle")?);
    Ok(())
}
