// SPDX-License-Identifier: MPL-2.0
//! Calls which Unity 6 players declare around memory labels, UI Toolkit
//! start-up, style storage and renamed scene data accessors.
use super::generated_wrappers::shared;
use super::*;
use crate::native::math::{boolean, put};
use crate::native::host;
use std::sync::atomic::{AtomicU32, Ordering};

const INSTANCE: bool = false;
const STATIC: bool = true;

pub(super) fn install(vm: &mut Runtime, e: &Shared) {
    if !e.since(6000, 0) {
        return;
    }
    labels(vm, e);
    style_data(vm, e);
    sprites(vm, e);
    misc(vm, e);
    rendering(vm, e);
}

/// Shading rate, global property and renderer queries.
fn rendering(vm: &mut Runtime, e: &Shared) {
    const RATE: &str = "UnityEngine.Rendering.ShadingRateInfo";
    const RENDERER: &str = "UnityEngine.Renderer";
    const SHADER: &str = "UnityEngine.Shader";
    // The device draws every pixel at the full rate.
    for name in ["SupportsPerDrawCall", "SupportsPerImageTile"] {
        on(vm, e, RATE, &[name], 0, STATIC, |_, _, _| Ok(boolean(false)));
    }
    for (name, arity) in [("GetGraphicsFormat", 0), ("QueryNativeValue", 1)] {
        on(vm, e, RATE, &[name], arity, STATIC, |_, _, _| Ok(Some(Value::I32(0))));
    }
    on(vm, e, RATE, &["GetImageTileSize"], 0, STATIC, |e, vm, _| {
        let ty = e.managed_type(vm, "UnityEngine.Vector2Int")?;
        Ok(Some(vm.default_value(&ty)?))
    });
    on(vm, e, RATE, &["GetAvailableFragmentSizes"], 0, STATIC, |e, vm, _| {
        let ty = e.managed_type(vm, "UnityEngine.Rendering.ShadingRateFragmentSize")?;
        Ok(Some(Value::Object(vm.new_array(ty, Vec::new())?)))
    });
    on(vm, e, "UnityEngine.Rendering.ShadingRateImage", &["GetAllocSizeInternal"], 4, STATIC, |_, vm, a| {
        put(vm, &a[2], Value::I32(0))?;
        put(vm, &a[3], Value::I32(0))?;
        Ok(None)
    });
    on(vm, e, "UnityEngine.Camera", &["get_isProcessingRenderRequest"], 0, INSTANCE, |_, _, _| Ok(boolean(false)));
    for (name, world) in [("Internal_HasCustomBounds", true), ("Internal_HasCustomLocalBounds", false)] {
        on(vm, e, RENDERER, &[name], 0, INSTANCE, move |e, _, a| {
            let id = e.world()?.id(&a[0])?;
            let own = e.gfx()?.renderer_bounds.get(&id).copied().unwrap_or_default();
            Ok(boolean(if world { own.world.is_some() } else { own.local.is_some() }))
        });
    }
    on(vm, e, RENDERER, &["Internal_GetSpriteMaskInteraction"], 0, INSTANCE, |e, _, a| {
        let id = e.world()?.id(&a[0])?;
        Ok(Some(Value::I32(props::get_num(e, id, "m_MaskInteraction", 0.)? as i32)))
    });
    on(vm, e, RENDERER, &["Internal_SetSpriteMaskInteraction"], 1, INSTANCE, |e, _, a| {
        let (id, value) = (e.world()?.id(&a[0])?, i64::from(a[1].as_i32()?));
        props::update_fields(e, id, |f| props::set_field(f, "m_MaskInteraction", crate::managed::Value::Int(value)))?;
        Ok(None)
    });
    // MaterialPropertyType; integers share the float table.
    fn names(e: &Engine, kind: i32) -> R<Vec<String>> {
        let g = e.gfx()?;
        let mut names: Vec<String> = match kind {
            0 => g.global_floats.keys().cloned().collect(),
            2 => g.global_vectors.keys().cloned().collect(),
            3 => g.global_matrices.keys().cloned().collect(),
            4 => g.global_textures.keys().cloned().collect(),
            _ => Vec::new(),
        };
        names.sort_unstable();
        Ok(names)
    }
    on(vm, e, SHADER, &["GetGlobalPropertyCount"], 0, STATIC, |e, _, _| {
        let count = (0..=6).map(|kind| Ok(names(e, kind)?.len())).sum::<R<usize>>()?;
        Ok(Some(Value::I32(count as i32)))
    });
    on(vm, e, SHADER, &["GetGlobalPropertyCountImpl"], 1, STATIC, |e, _, a| Ok(Some(Value::I32(names(e, a[0].as_i32()?)?.len() as i32))));
    on(vm, e, SHADER, &["ExtractGlobalPropertyNamesImpl"], 2, STATIC, |e, vm, a| {
        let array = a[1].as_object()?;
        for (index, name) in names(e, a[0].as_i32()?)?.into_iter().enumerate() {
            let text = e.string(vm, &name)?.unwrap_or(Value::Null);
            vm.write_byref(&crysirror_dotnet::clr::value::ManagedByRef::ArrayElement { array, index }, text)?;
        }
        Ok(None)
    });
}

/// Memory labels only name an allocation for the profiler. Every label is
/// the persistent one, so memory taken with it is released normally.
fn labels(vm: &mut Runtime, e: &Shared) {
    const PERSISTENT: isize = 4;
    for owner in ["Unity.Collections.MemoryLabelBindings", "Unity.Profiling.LowLevel.Unsafe.ProfilerUnsafeUtility"] {
        on(vm, e, owner, &["GetOrCreateMemLabel"], 2, STATIC, |_, _, _| Ok(Some(Value::NativeInt(PERSISTENT))));
        on(vm, e, owner, &["GetOrCreateMemLabel__Unmanaged"], 4, STATIC, |_, _, _| Ok(Some(Value::NativeInt(PERSISTENT))));
        on(vm, e, owner, &["GetMemLabelRelatedMemorySize"], 1, STATIC, |_, _, _| Ok(Some(Value::I64(0))));
    }
}

/// Style groups live in native blocks `{ refcount, id, value }`. The player
/// hands a block out with one reference and an id no other block had.
fn style_data(vm: &mut Runtime, e: &Shared) {
    const OWNER: &str = "UnityEngine.UIElements.StyleDataAllocator";
    const HEADER: usize = 8;
    static NEXT: AtomicU32 = AtomicU32::new(1);
    // The kinds are numbered alphabetically; 6000.7 added two.
    const KINDS: [&str; 8] =
        ["AnimationData", "GridData", "InheritedData", "LayoutData", "RareData", "TransformData", "TransitionData", "VisualData"];
    fn size(e: &Engine, vm: &mut Runtime, kind: &Value) -> R<usize> {
        let mut present = Vec::with_capacity(KINDS.len());
        for name in KINDS {
            if let Some(ty) = e.managed_type_if_loaded(vm, &format!("UnityEngine.UIElements.{name}"))? {
                present.push(ty);
            }
        }
        let ty = usize::try_from(kind.as_i32()?).ok().and_then(|i| present.get(i)).ok_or_else(|| host("unknown UI Toolkit style data type"))?;
        vm.unmanaged_size(ty)?.ok_or_else(|| host("UI Toolkit style data holds references"))
    }
    on(vm, e, OWNER, &["Allocate"], 1, STATIC, |e, vm, a| {
        let mut block = vec![0u8; HEADER + size(e, vm, &a[0])?.next_multiple_of(HEADER)];
        block[..4].copy_from_slice(&1i32.to_ne_bytes());
        block[4..HEADER].copy_from_slice(&NEXT.fetch_add(1, Ordering::Relaxed).to_ne_bytes());
        Ok(Some(Value::NativeInt(collections::persistent_bytes(e, vm, &block)? as isize)))
    });
    on(vm, e, OWNER, &["Free"], 2, STATIC, |e, vm, a| {
        let address = a[0].as_native_int()? as usize;
        if address != 0 {
            collections::release_bytes(e, vm, address)?;
        }
        Ok(None)
    });
    on(vm, e, OWNER, &["SizeOf"], 1, STATIC, |e, vm, a| Ok(Some(Value::I32(size(e, vm, &a[0])? as i32))));
    on(vm, e, OWNER, &["BlockSizeOf"], 1, STATIC, |e, vm, a| {
        Ok(Some(Value::I32((HEADER + size(e, vm, &a[0])?.next_multiple_of(HEADER)) as i32)))
    });
    on(vm, e, OWNER, &["GetPoolBytesReserved", "GetPoolBytesUsed"], 1, STATIC, |_, _, _| Ok(Some(Value::I64(0))));
}

/// Physics shapes were renamed to outlines in 6000.x.
fn sprites(vm: &mut Runtime, e: &Shared) {
    const SPRITE: &str = "UnityEngine.Sprite";
    for (name, before, arity) in [
        ("GetPhysicsOutlineCount", "GetPhysicsShapeCount", 0),
        ("Internal_GetPhysicsOutlinePointCount", "Internal_GetPhysicsShapePointCount", 1),
    ] {
        if let Some(f) = shared(vm, e, SPRITE, before, arity, INSTANCE) {
            on(vm, e, SPRITE, &[name], arity, INSTANCE, move |_, vm, a| f(vm, a));
        }
    }
    if let Some(f) = shared(vm, e, SPRITE, "GetPhysicsShapeImpl", 3, STATIC) {
        on(vm, e, SPRITE, &["GetPhysicsOutlineImpl"], 2, INSTANCE, move |_, vm, a| f(vm, a));
    }
    if let Some(f) = shared(vm, e, SPRITE, "OverridePhysicsShapeCount", 2, STATIC) {
        on(vm, e, SPRITE, &["OverridePhysicsOutlineCount"], 1, INSTANCE, move |_, vm, a| f(vm, a));
    }
    if let Some(f) = shared(vm, e, SPRITE, "OverridePhysicsShape", 3, STATIC) {
        on(vm, e, SPRITE, &["OverridePhysicsOutline"], 2, INSTANCE, move |_, vm, a| f(vm, a));
    }
}

fn misc(vm: &mut Runtime, e: &Shared) {
    const SH: &str = "UnityEngine.Rendering.SphericalHarmonicsL2";
    if let Some(f) = shared(vm, e, SH, "AddAmbientLight_Injected", 2, STATIC) {
        on(vm, e, SH, &["Internal_AddAmbientLight"], 2, STATIC, move |_, vm, a| f(vm, a));
    }
    // Generated text is not kept between frames here.
    // Jobs have finished once scheduled work is waited for; a manual fence
    // has no work and is complete from the start.
    const JOB: &str = "Unity.Jobs.JobHandle";
    on(vm, e, JOB, &["CreateManualJobFence"], 0, STATIC, |e, vm, _| {
        let ty = e.managed_type(vm, "Unity.Jobs.JobHandle")?;
        Ok(Some(vm.default_value(&ty)?))
    });
    on(vm, e, JOB, &["CompleteManualJobFence"], 1, STATIC, |_, _, _| Ok(boolean(true)));
    const INFO: &str = "UnityEngine.SystemInfo";
    for name in [
        "CanStoreMemorylessTextures", "SupportsBackbufferDepthMemoryless", "SupportsBackbufferInMultipleRenderTargets",
        "SupportsDepthAttachmentAsInputAttachment", "SupportsMultiDrawIndirect", "SupportsMultiDrawIndirectCountBuffer",
        "SupportsSwapChainPreTransform",
    ] {
        on(vm, e, INFO, &[name], 0, STATIC, |_, _, _| Ok(boolean(false)));
    }
    on(vm, e, INFO, &["MaxDrawIndirectCount"], 0, STATIC, |_, _, _| Ok(Some(Value::I32(1))));
    const SCREEN: &str = "UnityEngine.Screen";
    if let Some(f) = shared(vm, e, SCREEN, "GetDisplayLayoutImpl", 1, STATIC) {
        on(vm, e, "UnityEngine.DisplayInfo", &["GetLayoutImpl"], 1, STATIC, move |_, vm, a| f(vm, a));
    }
    on(vm, e, "UnityEngine.DisplayInfo", &["GetResolutionsImpl"], 1, STATIC, |e, vm, a| {
        let id = super::runtime::display_index(e, a[0].as_i64()?)?;
        super::runtime::resolutions(e, vm, id)
    });
    on(vm, e, SCREEN, &["GetCurrentBackbufferMSAASamplesInternal"], 0, STATIC, |_, _, _| Ok(Some(Value::I32(1))));
    on(vm, e, "UnityEngineInternal.DisplayInternal", &["PrimaryDisplayIndex"], 0, STATIC, |_, _, _| Ok(Some(Value::I32(0))));
    // Transforms are written directly; nothing waits in a hierarchy queue.
    const ACCESS: &str = "UnityEngine.Jobs.UnsafeTransformAccess";
    on(vm, e, ACCESS, &["QueueTransformDispatch"], 1, STATIC, |_, _, _| Ok(None));
    on(vm, e, ACCESS, &["BatchQueueTransformDispatch"], 2, STATIC, |_, _, _| Ok(None));
    on(vm, e, ACCESS, &["GetHierarchyDependency_Injected"], 2, STATIC, |e, vm, a| {
        let ty = e.managed_type(vm, "Unity.Jobs.JobHandle")?;
        let v = vm.default_value(&ty)?;
        put(vm, &a[1], v)?;
        Ok(None)
    });
}
