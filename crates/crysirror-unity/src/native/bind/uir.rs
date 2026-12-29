// SPDX-License-Identifier: MPL-2.0
//! UI Toolkit renderer (UIR) device calls, 2019.1–6000.7.
//!
//! - GPU buffers (2019.4: 2FA450/2FB160) are CPU byte stores filled by
//!   `UpdateBufferRanges` from guest ranges {offsetFromWriteStart, size,
//!   source} at a byte write start.
//! - `DrawRanges` (2FA960) draws u16-indexed triangle ranges {firstIndex,
//!   indexCount, minIndexVal, vertsReferenced} with the pass material set by
//!   `Material.SetPass` and, from 2020.1, the property blocks applied since.
//!   Vertices are decoded through the declaration of that release
//!   (`vertex.rs`), shaded on the CPU up to the texture read and presented
//!   below the screen-space canvases in submission order (`draw.rs`).
//! - The 2019.1/2 device queues byte uploads until a draw, fence wait or
//!   frame boundary. Later devices apply uploads synchronously.
//! - The player-loop callback updates and repaints the runtime panels once
//!   per frame after cameras (2FB150 from the display loop 793A10);
//!   device-reset notifications never fire because the device is never lost.
mod device;
#[cfg(test)]
mod device_tests;
mod draw;
pub(crate) mod intermediate;
mod layout;
mod mesh;
mod painter;
mod panel_renderer;
mod properties;
mod selectors;
mod shadow;
mod transform;
mod vertex;

use super::on;
use crate::native::{Engine, R, Shared, gfx::MaterialData, host, math::{boolean, put}};
use crysirror_dotnet::clr::{Runtime, Value};
use std::{collections::BTreeMap, sync::Arc};

pub(crate) use draw::parts;
#[cfg(test)]
pub(crate) use draw::report;

const UTIL: &str = "UnityEngine.UIElements.UIR.Utility";
const NATIVE: &str = "UnityEngine.UIElements.UIElementsRuntimeUtilityNative";
const RUNTIME: &str = "UnityEngine.UIElements.UIElementsRuntimeUtility";

#[derive(Default)]
pub(crate) struct Uir {
    next: isize,
    buffers: BTreeMap<isize, Arc<Vec<u8>>>,
    declarations: BTreeMap<isize, vertex::Declaration>,
    /// Properties applied to the device over the pass material.
    block: MaterialData,
    stencil_ref: Option<i32>,
    draws: draw::Draws,
    painters: BTreeMap<isize, painter::Painter>,
    /// Guest storage of generated meshes, released before the next frame.
    scratch: Vec<usize>,
    layout: layout::Mirror,
    /// Custom style properties behind their pointers.
    properties: BTreeMap<isize, properties::List>,
    /// The shader-info texture last read.
    info: Option<Arc<draw::Info>>,
    shape: Option<mesh::Shape>,
    /// Textures that serialized command lists keep.
    textures: BTreeMap<isize, Value>,
    queue: device::Queue,
    scissor: Option<[i32; 4]>,
    offsets: Option<Arc<layout::Offsets>>,
    elements: Option<Arc<transform::Shared6>>,
    handles: BTreeMap<isize, transform::Handles>,
    /// Class ids of every element, 6000.7.
    class_ids: usize,
    overlay_callback: bool,
    device_events: bool,
    // Managed callback targets registered for this domain. A host without
    // device loss must not generate spurious teardown / recreate pairs.
    legacy_callbacks: BTreeMap<&'static str, crysirror_dotnet::clr::MethodHandle>,
    registering: BTreeMap<i32, Vec<intermediate::Node>>,
}

impl Uir {
    fn handle(&mut self) -> isize {
        self.next += 1;
        self.next
    }
}

fn uir(e: &Engine) -> R<std::sync::MutexGuard<'_, Uir>> {
    e.uir.lock().map_err(|_| host("UIR lock"))
}

// The 2019.1/2 UIR device subscribes even without a runtime overlay.
// Never retain the device lock while managed handlers release buffers,
// wait for fences, or unsubscribe.
fn legacy_event(e: &Engine, vm: &mut Runtime, method: &str, args: &[Value]) -> R<()> {
    if !e.since(2019, 1) || e.since(2019, 3) {
        return Ok(());
    }
    let callback = {
        let mut device = uir(e)?;
        device.sync()?;
        device.legacy_callbacks.get(method).cloned()
    };
    if let Some(callback) = callback {
        vm.invoke(callback, args)?;
    }
    Ok(())
}

pub(crate) fn flush_on_quit(e: &Engine, vm: &mut Runtime) -> R<()> {
    legacy_event(e, vm, "RaiseFlushPendingResources", &[])
}

/// Update and repaint the runtime panels for this frame.
pub(crate) fn repaint_overlays(e: &Engine, vm: &mut Runtime) -> R<()> {
    legacy_event(e, vm, "RaiseEngineUpdate", &[])?;
    if !uir(e)?.overlay_callback {
        return Ok(());
    }
    let scratch = std::mem::take(&mut uir(e)?.scratch);
    for address in scratch {
        vm.release_domain_storage(address)?;
    }
    let owner = if e.since(2020, 1) { NATIVE } else { RUNTIME };
    let ty = e.managed_type(vm, owner)?;
    if e.since(6000, 0) && vm.find_method(ty.assembly, owner, "RepaintPanels", 1).is_ok() {
        vm.invoke_static(ty.assembly, owner, "UpdatePanels", &[])?;
        vm.invoke_static(ty.assembly, owner, "RepaintPanels", &[Value::I32(0)])?;
        vm.invoke_static(ty.assembly, owner, "RenderOffscreenPanels", &[])?;
        // The canvas pass draws the overlay panels in between; all of them
        // go below the canvases here.
        vm.invoke_static(ty.assembly, RUNTIME, "BeginRenderOverlays", &[Value::I32(0)])?;
        vm.invoke_static(ty.assembly, RUNTIME, "EndRenderOverlays", &[Value::I32(0)])?;
        return Ok(());
    }
    let steps: &[&str] = if e.since(2021, 1) {
        &["UpdateRuntimePanels", "RepaintOffscreenPanels", "RepaintOverlayPanels"]
    } else if e.since(2020, 1) {
        &["UpdateRuntimePanels", "RepaintOverlayPanels"]
    } else {
        &["RepaintOverlayPanels"]
    };
    for step in steps {
        if vm.find_method(ty.assembly, owner, step, 0).is_ok() {
            vm.invoke_static(ty.assembly, owner, step, &[])?;
        }
    }
    // From 2021.2 the canvas pass draws the overlay panels of a display and
    // the callback above is empty. The callbacks live in a native module of
    // their own up to 2022.1.
    let ty = e.managed_type(vm, RUNTIME)?;
    for step in ["BeginRenderOverlays", "EndRenderOverlays"] {
        if e.since(2021, 2) && vm.find_method(ty.assembly, RUNTIME, step, 1).is_ok() {
            vm.invoke_static(ty.assembly, RUNTIME, step, &[Value::I32(0)])?;
        }
    }
    Ok(())
}

fn count(value: &Value) -> R<usize> {
    usize::try_from(value.as_i32()?).map_err(|_| host("negative UIR count"))
}

// Check the multiplication before crossing into guest memory. The guest
// CPU otherwise allocates a host copy before checking the source mapping.
fn read_records(e: &Engine, vm: &mut Runtime, addr: usize, count: usize, stride: usize) -> R<Vec<u8>> {
    let bytes = count.checked_mul(stride).filter(|&len| len <= 64 << 20)
        .ok_or_else(|| host("oversized UIR record array"))?;
    super::player_buffer::read(e, vm, addr, bytes)
}

fn read_i32(bytes: &[u8], at: usize) -> i32 {
    i32::from_le_bytes(bytes[at..at + 4].try_into().unwrap())
}

pub(super) fn install(vm: &mut Runtime, e: &Shared) {
    if !e.since(2019, 1) {
        return;
    }
    if e.since(2023, 1) {
        panel_renderer::install(vm, e);
        layout::install(vm, e);
        properties::install(vm, e);
        selectors::install(vm, e);
        transform::install(vm, e);
        // Measurements are cached in the shared tree, not behind this record.
        on(vm, e, "UnityEngine.UIElements.Layout.LayoutCacheData", &["ClearCachedMeasurements"], 1, true, |_, _, _| Ok(None));
        // Assets are never reimported under a live style.
        for arity in [3, 4] {
            on(vm, e, "UnityEngine.UIElements.ComputedStyleUtility", &["HasStaleAssetReference"], arity, true, |_, _, _| Ok(boolean(false)));
        }
        for (name, arity) in [
            ("AddBatchAggregateCounters", 4),
            ("EmitProfilerPanelMetadata", 2),
            ("Native_AddPanelUpdateMetrics", 1),
            ("Native_EmitBatchMetricsForPanel", 4),
            ("Native_EmitEventTypeName", 2),
            ("Native_EmitPanelEvents", 2),
            ("Native_RegisterManagedCallbacks", 2),
        ] {
            on(vm, e, "UnityEngine.UIElements.ProfilerUIToolkit", &[name], arity, true, |_, _, _| Ok(None));
        }
    }
    if e.since(2019, 3) {
        intermediate::install(vm, e);
        mesh::install(vm, e);
        painter::install(vm, e);
    }
    on(vm, e, UTIL, &["AllocateBuffer"], 3, true, |e, _, a| {
        let count = usize::try_from(a[0].as_i32()?).map_err(|_| host("negative UIR buffer size"))?;
        let stride = usize::try_from(a[1].as_i32()?).map_err(|_| host("negative UIR element stride"))?;
        let size = count.checked_mul(stride).filter(|&s| s<=i32::MAX as usize)
            .ok_or_else(||host("UIR buffer size overflow"))?;
        let mut bytes = Vec::new();
        bytes.try_reserve_exact(size).map_err(|_|host("UIR buffer allocation failed"))?;
        bytes.resize(size, 0);
        let mut u = uir(e)?;
        let id = u.handle();
        u.buffers.insert(id, Arc::new(bytes));
        Ok(Some(Value::NativeInt(id)))
    });
    on(vm, e, UTIL, &["FreeBuffer"], 1, true, |e, _, a| {
        let mut device = uir(e)?;
        device.sync()?;
        device.buffers.remove(&a[0].as_native_int()?);
        Ok(None)
    });
    on(vm, e, UTIL, &["UpdateBufferRanges"], 5, true, |e, vm, a| {
        if !e.since(2019, 3) {
            device::update(e, vm, a)?;
            return Ok(None);
        }
        let id = a[0].as_native_int()?;
        let (ranges, count) = (a[1].as_native_int()? as usize, count(&a[2])?);
        let start = usize::try_from(a[3].as_i32()?).map_err(|_| host("negative UIR write offset"))?;
        let raw = read_records(e, vm, ranges, count, 16)?;
        for r in raw.chunks_exact(16) {
            let offset = u32::from_le_bytes(r[0..4].try_into().unwrap()) as usize;
            let size = u32::from_le_bytes(r[4..8].try_into().unwrap()) as usize;
            let source = u64::from_le_bytes(r[8..16].try_into().unwrap()) as usize;
            let mut u = uir(e)?;
            let buffer = u.buffers.get_mut(&id).ok_or_else(|| host("released UIR buffer"))?;
            let at = start.checked_add(offset).ok_or_else(|| host("UIR write overflow"))?;
            let end = at.checked_add(size).filter(|&n| n <= buffer.len()).ok_or_else(|| host("UIR buffer update outside the buffer"))?;
            let bytes = super::player_buffer::read(e, vm, source, size)?;
            Arc::make_mut(buffer)[at..end].copy_from_slice(&bytes);
        }
        Ok(None)
    });
    // {source, destination, ranges of three 32-bit offsets/size, count, flags}.
    on(vm, e, UTIL, &["CopyBufferRanges"], 5, true, |e, vm, a| {
        let count = count(&a[3])?;
        let raw = read_records(e, vm, a[2].as_native_int()? as usize, count, 12)?;
        let mut u = uir(e)?;
        let from = u.buffers.get(&a[0].as_native_int()?).cloned().ok_or_else(|| host("released UIR buffer"))?;
        let to = u.buffers.get_mut(&a[1].as_native_int()?).ok_or_else(|| host("released UIR buffer"))?;
        let to = Arc::make_mut(to);
        for r in raw.chunks_exact(12) {
            let [src, dst, size] = [0, 4, 8].map(|at| read_i32(r, at) as u32 as usize);
            let part = from.get(src..src.saturating_add(size)).ok_or_else(|| host("UIR copy outside its source"))?;
            to.get_mut(dst..dst.saturating_add(size)).ok_or_else(|| host("UIR copy outside its destination"))?.copy_from_slice(part);
        }
        Ok(None)
    });
    // Jobs are complete when they are scheduled.
    on(vm, e, UTIL, &["SyncJobFence", "SyncJobFence_Injected"], 1, true, |_, _, _| Ok(None));
    on(vm, e, UTIL, &["SupportsInstancedQuads"], 0, true, |_, _, _| Ok(boolean(false)));
    on(vm, e, UTIL, &["AllocateTextureRef"], 1, true, |e, _, a| {
        let mut u = uir(e)?;
        let id = u.handle();
        u.textures.insert(id, a[0].clone());
        Ok(Some(Value::NativeInt(id)))
    });
    on(vm, e, UTIL, &["ReleaseTextureRef"], 1, true, |e, _, a| {
        uir(e)?.textures.remove(&a[0].as_native_int()?);
        Ok(None)
    });
    // The target is a material in 2019 and a property block afterwards.
    let on_block = e.since(2020, 1);
    on(vm, e, UTIL, &["SetVectorArray"], 4, true, move |e, vm, a| {
        let name = super::renderer::prop_name(e, &a[1])?;
        let bytes = read_records(e, vm, a[2].as_native_int()? as usize, count(&a[3])?, 16)?;
        let values: Vec<f32> = bytes.chunks_exact(4).map(|c| f32::from_le_bytes(c.try_into().unwrap())).collect();
        if on_block {
            let (pointer, mut block) = super::renderer::block(e, vm, &a[0])?;
            block.arrays.insert(name, values);
            e.native_set(pointer, super::values::NativeValue::Block(block))?;
        } else {
            let id = e.world()?.id(&a[0])?;
            super::material::update_material(e, vm, id, |d| {
                d.arrays.insert(name, values);
            })?;
        }
        Ok(None)
    });
    on(vm, e, UTIL, &["SetPropertyBlock"], 1, true, |e, vm, a| {
        if a[0].is_null() {
            uir(e)?.block = MaterialData::default();
            return Ok(None);
        }
        let (_, block) = super::renderer::block(e, vm, &a[0])?;
        let mut u = uir(e)?;
        u.block.floats.extend(block.floats);
        u.block.colors.extend(block.colors);
        u.block.textures.extend(block.textures);
        u.block.arrays.extend(block.arrays);
        Ok(None)
    });
    on(vm, e, UTIL, &["GetVertexDeclaration"], 1, true, |e, vm, a| {
        let declaration = vertex::Declaration::read(e, vm, &a[0])?;
        let mut u = uir(e)?;
        let id = u.handle();
        u.declarations.insert(id, declaration);
        Ok(Some(Value::NativeInt(id)))
    });
    on(vm, e, UTIL, &["DrawRanges"], 5, true, |e, vm, a| {
        let stride = count(&a[2])?;
        let ranges = draw::ranges(e, vm, &a[3], &a[4])?;
        let declaration = if e.since(2019, 3) {
            vertex::Declaration::fixed_2019(stride)
        } else {
            uir(e)?.sync()?;
            vertex::Declaration::legacy_2019(stride)?
        };
        draw::submit(e, vm, a[0].as_native_int()?, a[1].as_native_int()?, &declaration, &ranges)?;
        Ok(None)
    });
    // 6000.7 adds why the ranges are drawn now.
    for arity in [6, 7] {
    on(vm, e, UTIL, &["DrawRanges"], arity, true, |e, vm, a| {
        if count(&a[2])? != 1 {
            return Err(host("UIR draws use one vertex stream"));
        }
        let stream = super::player_buffer::read(e, vm, a[1].as_native_int()? as usize, 8)?;
        let stream = i64::from_le_bytes(stream[..8].try_into().unwrap()) as isize;
        let ranges = draw::ranges(e, vm, &a[3], &a[4])?;
        let declaration = uir(e)?.declarations.get(&a[5].as_native_int()?).cloned().ok_or_else(|| host("unknown UIR vertex declaration"))?;
        draw::submit(e, vm, a[0].as_native_int()?, stream, &declaration, &ranges)?;
        Ok(None)
    });
    }
    on(vm, e, UTIL, &["ProfileDrawChainBegin"], 1, true, |_, _, _| Ok(None));
    // Every state is the panel mask state; `draw.rs` follows the reference.
    on(vm, e, UTIL, &["CreateStencilState_Injected"], 1, true, |e, _, _| Ok(Some(Value::NativeInt(uir(e)?.handle()))));
    on(vm, e, UTIL, &["SetStencilState"], 2, true, |e, _, a| {
        uir(e)?.stencil_ref = Some(a[1].as_i32()?);
        Ok(None)
    });
    on(vm, e, UTIL, &["HasMappedBufferRange"], 0, true, |_, _, _| Ok(boolean(false)));
    on(vm, e, UTIL, &["DebugIsMainThread"], 0, true, |_, _, _| Ok(boolean(true)));
    on(vm, e, UTIL, &["ProfileDrawChainBegin", "ProfileDrawChainEnd", "ProfileImmediateRendererBegin", "ProfileImmediateRendererEnd"], 0, true, |_, _, _| Ok(None));
    on(vm, e, UTIL, &["GetUnityProjectionMatrix_Injected"], 1, true, |e, vm, a| {
        let projection = e.gfx()?.gl.projection;
        e.layouts.put_mat4(vm, &a[0], projection)?;
        Ok(None)
    });
    on(vm, e, UTIL, &["GetDeviceProjectionMatrix_Injected"], 1, true, |e, vm, a| {
        let (projection, target) = {
            let g = e.gfx()?;
            (g.gl.projection, g.active_render_texture.is_some())
        };
        e.layouts.put_mat4(vm, &a[0], super::graphics::gpu_projection(projection, target))?;
        Ok(None)
    });
    on(vm, e, UTIL, &["SetScissorRect_Injected"], 1, true, |e, vm, a| {
        let r = crate::native::math::deref(vm, &a[0])?;
        let m = |n: &str| super::physics::member(vm, &r, n).and_then(|v| v.as_i32());
        let rect = [m("m_XMin")?, m("m_YMin")?, m("m_Width")?, m("m_Height")?];
        uir(e)?.scissor = Some(rect);
        Ok(None)
    });
    on(vm, e, UTIL, &["DisableScissor"], 0, true, |e, _, _| {
        uir(e)?.scissor = None;
        Ok(None)
    });
    on(vm, e, UTIL, &["IsScissorEnabled"], 0, true, |e, _, _| Ok(boolean(uir(e)?.scissor.is_some())));
    on(vm, e, UTIL, &["InsertCPUFence"], 0, true, |e, _, _| {
        Ok(Some(Value::I32(uir(e)?.queue.insert() as i32)))
    });
    on(vm, e, UTIL, &["CPUFencePassed"], 1, true, |e, _, a| {
        Ok(boolean(uir(e)?.queue.passed(a[0].as_i32()? as u32)))
    });
    let wait = if e.since(2019, 2) { "WaitForCPUFencePassed" } else { "WaitOnCPUFence" };
    on(vm, e, UTIL, &[wait], 1, true, |e, _, a| {
        uir(e)?.wait(a[0].as_i32()? as u32)?;
        Ok(None)
    });
    on(vm, e, UTIL, &["SyncRenderThread"], 0, true, |e, _, _| {
        uir(e)?.sync()?;
        Ok(None)
    });
    on(vm, e, UTIL, &["NotifyOfUIREvents"], 1, true, |e, vm, a| {
        let subscribe = a[0].as_i32()? != 0;
        let mut callbacks = BTreeMap::new();
        if subscribe && !e.since(2019, 3) {
            let ty = e.managed_type(vm, UTIL)?;
            for (name, arity) in [
                ("RaiseEngineUpdate", 0),
                ("RaiseFlushPendingResources", 0),
                ("RaiseGraphicsResourcesRecreate", 1),
            ] {
                callbacks.insert(name, vm.find_method(ty.assembly, UTIL, name, arity)?);
            }
        }
        let mut device = uir(e)?;
        device.legacy_callbacks = callbacks;
        device.device_events = subscribe;
        Ok(None)
    });
    // D3D flips the projection while a render texture is the target.
    on(vm, e, UTIL, &["GetInvertProjectionMatrix"], 0, true, |e, _, _| Ok(boolean(e.gfx()?.active_render_texture.is_some())));
    let viewport = if e.since(2019, 2) { "GetActiveViewport_Injected" } else { "GetViewport_Injected" };
    on(vm, e, UTIL, &[viewport], 1, true, |e, vm, a| {
        let v = {
            let g = e.gfx()?;
            g.gl.viewport
        };
        let v = if v[2] > 0. && v[3] > 0. {
            v
        } else {
            let s = super::core::screen_size(e);
            [0., 0., s.x, s.y]
        };
        let fields = [
            ("m_XMin", Value::I32(v[0] as i32)),
            ("m_YMin", Value::I32(v[1] as i32)),
            ("m_Width", Value::I32(v[2] as i32)),
            ("m_Height", Value::I32(v[3] as i32)),
        ];
        let rect = super::physics::named(e, vm, "UnityEngine.RectInt", &fields)?;
        put(vm, &a[0], rect)?;
        Ok(None)
    });
    for owner in [RUNTIME, NATIVE] {
        // Two callbacks from 6000.2 on, registered together.
        on(vm, e, owner, &["RegisterPlayerloopCallback", "RegisterRenderingCallbacks"], 0, true, |e, _, _| {
            uir(e)?.overlay_callback = true;
            Ok(None)
        });
        on(vm, e, owner, &["UnregisterPlayerloopCallback", "UnregisterRenderingCallbacks"], 0, true, |e, _, _| {
            uir(e)?.overlay_callback = false;
            Ok(None)
        });
    }
}
