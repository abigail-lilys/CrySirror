// SPDX-License-Identifier: MPL-2.0
//! Small engine calls which 2020.3 to Unity 6 declare: services a player
//! has without a peer (profiler, consent, multiplayer roles, server
//! arguments) and second declarations of calls bound elsewhere.
use super::*;
use super::generated_wrappers::shared;
use super::props::{P, table};
use crate::managed::{Fields, Value as Stored};
use crate::native::{host, math::{boolean, deref, f32_arg, put}, text};
use std::collections::BTreeMap;
use std::sync::Mutex;

const INSTANCE: bool = false;
const STATIC: bool = true;

/// Process-wide values scripts may set and read back.
#[derive(Default)]
pub(crate) struct Settings {
    numbers: BTreeMap<&'static str, i32>,
    user_id: String,
    arguments: BTreeMap<String, Option<String>>,
}

pub(crate) type State = Mutex<Settings>;

fn state(e: &Engine) -> R<std::sync::MutexGuard<'_, Settings>> {
    e.late_settings.lock().map_err(|_| host("engine settings lock"))
}

fn number(vm: &mut Runtime, e: &Shared, owner: &str, get: &'static str, set: &str, default: i32) {
    on(vm, e, owner, &[get], 0, STATIC, move |e, _, _| Ok(Some(Value::I32(state(e)?.numbers.get(get).copied().unwrap_or(default)))));
    on(vm, e, owner, &[set], 1, STATIC, move |e, _, a| {
        state(e)?.numbers.insert(get, a[0].as_i32()?);
        Ok(None)
    });
}

pub(super) fn install(vm: &mut Runtime, e: &Shared) {
    if !e.since(2020, 1) {
        return;
    }
    services(vm, e);
    arguments(vm, e);
    memory(vm, e);
    graphics(vm, e);
    objects(vm, e);
    fonts(vm, e);
}

fn services(vm: &mut Runtime, e: &Shared) {
    const FILE: &str = "UnityEngine.IO.File";
    number(vm, e, FILE, "GetMainThreadFileIORestriction", "SetMainThreadFileIORestriction", 0);
    number(vm, e, FILE, "GetRecordZeroSeeks", "SetRecordZeroSeeks", 0);
    // The counters exist in development players; elsewhere they stay zero.
    for name in [
        "GetTotalBytesRead", "GetTotalBytesWritten", "GetTotalCloseCalls", "GetTotalFilesClosed", "GetTotalFilesOpened", "GetTotalOpenCalls",
        "GetTotalReadCalls", "GetTotalSeekCalls", "GetTotalWriteCalls", "GetTotalZeroSeekCalls",
    ] {
        on(vm, e, FILE, &[name], 0, STATIC, |_, _, _| Ok(Some(Value::I64(0))));
    }
    const SNAPSHOT: &str = "Unity.Profiling.Memory.MemoryProfiler";
    on(vm, e, SNAPSHOT, &["StartOperation"], 4, STATIC, |_, _, _| Ok(None));
    on(vm, e, SNAPSHOT, &["RequestEditorTakeSnapshotOfPlayer"], 2, STATIC, |_, _, _| Ok(None));
    on(vm, e, "UnityEngine.Profiling.Profiler", &["InternalGetTotalFragmentationInfo"], 2, STATIC, |_, vm, a| {
        let count = usize::try_from(a[1].as_i32()?).map_err(|_| host("negative fragmentation bucket count"))?;
        let address = a[0].as_native_int()? as usize;
        let total = super::instrument::fragmentation(vm, address, count)?;
        Ok(Some(Value::I64(total)))
    });
    const API: &str = "UnityEngine.ApiRestrictions";
    on(vm, e, API, &["PushDisableApiInternal", "PopDisableApiInternal"], 3, STATIC, |_, _, _| Ok(None));
    on(vm, e, API, &["TryApiInternal"], 4, STATIC, |_, _, _| Ok(boolean(true)));
    on(vm, e, "UnityEngine.Application", &["get_isBuildingEditorResources"], 0, STATIC, |_, _, _| Ok(boolean(false)));
    on(vm, e, "UnityEngine.Rendering.Watermark", &["IsVisible"], 0, STATIC, |_, _, _| Ok(boolean(false)));
    on(vm, e, "UnityEngine.QualitySettings", &["GetQualitySettings"], 0, STATIC, |_, _, _| Ok(Some(Value::Null)));
    on(vm, e, "UnityEngine.Networking.NetworkTransport", &["LoadEncryptionLibraryInternal"], 1, STATIC, |_, _, _| Ok(boolean(false)));
    on(vm, e, "UnityEngine.Networking.DownloadHandlerTexture", &["ClearNativeTexture"], 0, INSTANCE, |_, _, _| Ok(None));
    on(vm, e, "UnityEngine.Debug", &["get_diagnosticSwitches"], 0, STATIC, |e, vm, _| {
        let ty = e.managed_type(vm, "UnityEngine.DiagnosticSwitch")?;
        Ok(Some(Value::Object(vm.new_array(ty, Vec::new())?)))
    });
    // A standalone player runs both roles unless it was built otherwise.
    const ROLES: &str = "UnityEngine.Multiplayer.Internal.MultiplayerManager";
    on(vm, e, ROLES, &["get_activeMultiplayerRoleMask"], 0, STATIC, |_, _, _| Ok(Some(Value::I32(3))));
    on(vm, e, ROLES, &["GetMultiplayerRoleMaskForGameObject", "GetMultiplayerRoleMaskForComponent"], 1, STATIC, |_, _, _| Ok(Some(Value::I32(3))));
    const IDS: &str = "UnityEngine.Identifiers.Identifiers";
    on(vm, e, IDS, &["GetInstallationId"], 0, STATIC, |e, vm, _| e.string(vm, ""));
    on(vm, e, IDS, &["GetUserId"], 0, STATIC, |e, vm, _| {
        let id = state(e)?.user_id.clone();
        e.string(vm, &id)
    });
    on(vm, e, IDS, &["SetUserId"], 1, STATIC, |e, vm, a| {
        let id = if a[0].is_null() { String::new() } else { text(vm, &a[0])? };
        state(e)?.user_id = id;
        Ok(None)
    });
    // {analytics, ads}; 0 is unspecified for both.
    const CONSENT: &str = "UnityEngine.UnityConsent.EndUserConsent";
    on(vm, e, CONSENT, &["GetConsentState"], 0, STATIC, |e, vm, _| {
        let ty = e.managed_type(vm, "UnityEngine.UnityConsent.ConsentState")?;
        let size = vm.unmanaged_size(&ty)?.ok_or_else(|| host("ConsentState layout"))?;
        let mut image = vec![0; size];
        for (i, bytes) in image.chunks_exact_mut(4).enumerate().take(2) {
            let v = state(e)?.numbers.get(["consent0", "consent1"][i]).copied().unwrap_or(0);
            bytes.copy_from_slice(&v.to_le_bytes());
        }
        vm.native_value_from_image(&ty, &image).map(Some)
    });
    on(vm, e, CONSENT, &["SetConsentState"], 1, STATIC, |e, vm, a| {
        let v = deref(vm, &a[0])?;
        let ty = e.managed_type(vm, "UnityEngine.UnityConsent.ConsentState")?;
        let image = vm.native_value_image(&ty, &v)?;
        for (i, bytes) in image.chunks_exact(4).enumerate().take(2) {
            state(e)?.numbers.insert(["consent0", "consent1"][i], i32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]));
        }
        Ok(None)
    });
}

/// `UnityEngine.DedicatedServer.Arguments`: the game was started without
/// any, so only what scripts set is there.
fn arguments(vm: &mut Runtime, e: &Shared) {
    const ARGS: &str = "UnityEngine.DedicatedServer.Arguments";
    number(vm, e, ARGS, "GetArgumentErrorPolicy", "SetArgumentErrorPolicy", 0);
    on(vm, e, ARGS, &["GetBoolArgument"], 1, STATIC, |e, vm, a| {
        let name = text(vm, &a[0])?;
        Ok(boolean(state(e)?.arguments.contains_key(&name)))
    });
    on(vm, e, ARGS, &["SetBoolArgument"], 1, STATIC, |e, vm, a| {
        let name = text(vm, &a[0])?;
        state(e)?.arguments.insert(name, None);
        Ok(None)
    });
    for (get, set, integer) in [("GetIntArgument", "SetIntArgument", true), ("GetStringArgument", "SetStringArgument", false)] {
        on(vm, e, ARGS, &[get], 2, STATIC, move |e, vm, a| {
            let name = text(vm, &a[0])?;
            let held = state(e)?.arguments.get(&name).cloned().flatten();
            let value = match (&held, integer) {
                (Some(s), true) => s.parse().ok().map(Value::I32),
                (Some(s), false) => e.string(vm, s)?,
                (None, _) => None,
            };
            let found = value.is_some();
            put(vm, &a[1], value.unwrap_or(if integer { Value::I32(0) } else { Value::Null }))?;
            Ok(boolean(found))
        });
        on(vm, e, ARGS, &[set], 2, STATIC, move |e, vm, a| {
            let name = text(vm, &a[0])?;
            let value = if integer { a[1].as_i32()?.to_string() } else { text(vm, &a[1])? };
            state(e)?.arguments.insert(name, Some(value));
            Ok(None)
        });
    }
}

fn memory(vm: &mut Runtime, e: &Shared) {
    const UNSAFE: &str = "Unity.Collections.LowLevel.Unsafe.UnsafeUtility";
    on(vm, e, UNSAFE, &["MemSwap"], 3, STATIC, |_, vm, a| {
        let size = usize::try_from(a[2].as_i64()?).map_err(|_| host("negative swap size"))?;
        if size > 0 {
            let (p, q) = (a[0].as_native_int()? as usize, a[1].as_native_int()? as usize);
            let (left, right) = (vm.read_native(p, size)?, vm.read_native(q, size)?);
            vm.write_native(p, &right)?;
            vm.write_native(q, &left)?;
        }
        Ok(None)
    });
    const ALLOCATOR: &str = "UnityEngine.Bindings.BindingsAllocator";
    // Verified modern players install a matched allocator for UTF-16
    // spans first. The collection allocator cannot retire those blocks.
    if !vm.has_named_binding(ALLOCATOR, "Malloc", 1, STATIC) {
        on(vm, e, ALLOCATOR, &["Malloc"], 1, STATIC, |e, vm, a| {
            let size = usize::try_from(a[0].as_i32()?).map_err(|_| host("negative binding allocation"))?;
            Ok(Some(Value::NativeInt(collections::persistent_bytes(e, vm, &vec![0; size])? as isize)))
        });
    }
    for name in ["Free", "FreeNativeOwnedMemory"] {
        if !vm.has_any_binding(ALLOCATOR, name, 1, STATIC) {
            on(vm, e, ALLOCATOR, &[name], 1, STATIC, |e, vm, a| {
                collections::release_bytes(e, vm, a[0].as_native_int()? as usize)?;
                Ok(None)
            });
        }
    }
    // Game files are plain files here, never entries of a mounted archive.
    const VFS: &str = "Unity.IO.LowLevel.Unsafe.VirtualFileSystem";
    on(vm, e, VFS, &["ToLogicalPath"], 1, STATIC, |_, _, a| Ok(Some(a[0].clone())));
}

fn graphics(vm: &mut Runtime, e: &Shared) {
    const FORMATS: &str = "UnityEngine.Experimental.Rendering.GraphicsFormatUtility";
    for (name, base, back) in [("GetFormatString_Native_TextureFormat", "GetFormatString", false), ("ConvertToAlphaFormat_Native_TextureFormat", "ConvertToAlphaFormat", true)] {
        let Some(f) = shared(vm, e, FORMATS, base, 1, STATIC) else { continue };
        on(vm, e, FORMATS, &[name], 1, STATIC, move |_, vm, a| {
            let format = super::graphics_format::graphics(a[0].as_i32()?, false)?;
            let result = f(vm, &[Value::I32(format)])?;
            match result {
                Some(Value::I32(v)) if back => Ok(Some(Value::I32(super::graphics_format::texture_id(v)?))),
                other => Ok(other),
            }
        });
    }
    const CONTEXT: &str = "UnityEngine.Rendering.ScriptableRenderContext";
    on(vm, e, CONTEXT, &["HasInvokeOnRenderObjectCallbacks_Internal"], 0, STATIC, |_, _, _| Ok(boolean(false)));
    // Every shadow draw culls its own casters.
    on(vm, e, CONTEXT, &["Internal_CullShadowCasters"], 2, STATIC, |_, _, _| Ok(None));
    on(vm, e, "UnityEngine.Cubemap", &["get_isPreProcessed"], 0, INSTANCE, |_, _, _| Ok(boolean(false)));
    const SPRITES: &str = "UnityEngine.U2D.SpriteRendererDataAccessExtensions";
    on(vm, e, SPRITES, &["IsGPUSkinningEnabled"], 0, STATIC, |_, _, _| Ok(boolean(false)));
    on(vm, e, SPRITES, &["IsSRPBatchingEnabled"], 1, STATIC, |_, _, _| Ok(boolean(false)));
    on(vm, e, SPRITES, &["SetupMaterialProperties"], 1, STATIC, |_, _, _| Ok(None));
    on(vm, e, "UnityEngine.SpriteRenderer", &["GetCurrentMeshDataPtr"], 0, INSTANCE, |_, _, _| Ok(Some(Value::NativeInt(0))));
    const SHAPES: &str = "UnityEngine.U2D.SpriteShapeRenderer";
    for owner in ["UnityEngine.U2D.SpriteRendererDataAccessExtensions", "UnityEngine.Experimental.U2D.SpriteRendererDataAccessExtensions"] {
        if let Some(f) = shared(vm, e, owner, "SetLocalAABB_Injected", 2, STATIC) {
            on(vm, e, SHAPES, &["SetLocalAABB_Injected"], 1, INSTANCE, move |_, vm, a| f(vm, a));
            break;
        }
    }
    table(vm, e, "UnityEngine.Sprite", &[("extrude", "m_Extrude", P::Int(0))]);
}

fn objects(vm: &mut Runtime, e: &Shared) {
    // PhysicsMaterialCombine2D: Average, Mean, Multiply, Minimum, Maximum;
    // the later mode of a pair wins.
    on(vm, e, "UnityEngine.PhysicsMaterial2D", &["GetCombinedValues"], 4, STATIC, |_, _, a| {
        let (x, y) = (f32_arg(&a[0])?, f32_arg(&a[1])?);
        let v = match a[2].as_i32()?.max(a[3].as_i32()?) {
            0 => (x + y) * 0.5,
            1 => (x * y).max(0.).sqrt(),
            2 => x * y,
            3 => x.min(y),
            4 => x.max(y),
            mode => return Err(host(format!("PhysicsMaterialCombine2D {mode}"))),
        };
        Ok(Some(Value::F32(v)))
    });
    on(vm, e, "UnityEngine.TextAsset", &["Internal_CreateInstanceFromBytes"], 2, STATIC, |e, vm, a| {
        let bytes = vm.span_image(&a[1])?;
        let mut f = Fields::default();
        f.0.push(("m_Script".into(), Stored::Bytes(bytes)));
        material::new_asset(e, vm, a[0].as_object()?, 49, "", f)?;
        Ok(None)
    });
    on(vm, e, "UnityEngine.AI.NavMeshData", &["get_hasHeightMeshData"], 0, INSTANCE, |_, _, _| Ok(boolean(false)));
    const BUILDER: &str = "UnityEngine.AI.NavMeshBuilder";
    if let Some(collect) = shared(vm, e, BUILDER, "CollectSourcesInternal_Injected", 7, STATIC) {
        // 2022.2 added link generation before the markups and a filter
        // after them.
        on(vm, e, BUILDER, &["CollectSourcesInternal_Injected"], 9, STATIC, move |_, vm, a| {
            if a[6].as_i32()? != 0 || a[8].as_i32()? != 0 {
                return Err(host("NavMeshBuilder.CollectSources with generated links or only marked objects"));
            }
            let mut a = a.to_vec();
            a.truncate(8);
            a.remove(6);
            collect(vm, &a)
        });
    }
    const PARTICLES: &str = "UnityEngine.ParticleSystemExtensionsImpl";
    if let Some(f) = shared(vm, e, PARTICLES, "GetTriggerParticles", 3, STATIC) {
        on(vm, e, PARTICLES, &["GetTriggerParticlesWithData"], 4, STATIC, move |_, vm, a| f(vm, &a[..3]));
    }
    on(vm, e, "UnityEngine.AudioSource", &["get_containerActivePlayables"], 0, INSTANCE, |e, vm, _| {
        let ty = e.managed_type(vm, "UnityEngine.AudioSource+Playable").or_else(|_| e.managed_type(vm, "UnityEngine.Audio.ActivePlayable"))?;
        Ok(Some(Value::Object(vm.new_array(ty, Vec::new())?)))
    });
    on(vm, e, "UnityEngine.SceneManagement.Scene", &["SetPathAndGUIDInternal"], 3, STATIC, |e, vm, a| {
        let path = if a[1].is_null() { String::new() } else { text(vm, &a[1])? };
        let mut w = e.world()?;
        let scene = w.scene_mut(a[0].as_i32()?).ok_or_else(|| host("invalid scene handle"))?;
        scene.path = path;
        Ok(None)
    });
    table(vm, e, "UnityEngine.TerrainData", &[("detailScatterMode", "m_DetailDatabase.m_DetailScatterMode", P::Int(0))]);
}

fn fonts(vm: &mut Runtime, e: &Shared) {
    on(vm, e, "UnityEngine.Font", &["GetOSFallbacks"], 0, STATIC, |_, vm, _| {
        let ty = vm.builtin("System.String");
        Ok(Some(Value::Object(vm.new_array(ty, Vec::new())?)))
    });
}
