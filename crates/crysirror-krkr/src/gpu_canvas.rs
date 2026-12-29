// SPDX-License-Identifier: MPL-2.0
//! Kirikiri Z's Canvas classes in GPU mode, the TJS face of kzgpu:
//! `Canvas`, `Texture`, `Offscreen`, `ShaderProgram`, `VertexBuffer`,
//! `VertexBinder`, `Matrix32`, `Matrix44` and `GLCompositor`. Ported from
//! wamsoft/krkrz d54e9bb1137398dac189b75db122dc0e3b2c300e
//! (`common/visual/gpu/Gpu*Intf.cpp`, `common/visual/opengl/Matrix32Intf.cpp`,
//! `Matrix44Intf.cpp`, `EffectCommand.cpp`; Kirikiri Z licence,
//! docs/third-party/krkrz.txt) over the kzgpu device contract of
//! wamsoft/kzgpu 39db5ab761d5eb3f9b2f553f3bc3bd674caf396c.
//!
//! The VM records program-device operations against surface ids
//! (`crysirror_core::service::DeviceOp`) and one worker submits them, in
//! order, to the client's program device: the host's GPU device when it
//! installed one (`HostServices::program_device`, every script GLSL
//! ShaderProgram), else the CPU reference device of
//! `crysirror_image::gpu_raster` (the kzgpu built-in programs only; script
//! programs fail visibly). 2D mesh plug-ins drawing into the innermost Canvas
//! (`mesh2d`) and `gl_effect` filters run as CPU edits of the surface.
//! `GLCompositor.capture` suspends the VM until its readback lands in the
//! layer; `Canvas.capture` waits for the worker like the original's
//! synchronous readback.
pub(crate) mod device;
mod canvas;
mod matrix;
mod resources;
pub(crate) mod window;

use crate::natives::{Rt, object_arg, this_of};
use crysirror_core::service::{ProgramDevice, SurfaceLevel};
use crysirror_image::gpu_raster::device::CpuProgramDevice;
use crysirror_tasks::{Task, TaskPool};
use crysirror_tjs2::{
    Result, TjsError,
    runtime::{ObjectHandle as H, Variant as V},
};
use device::{Id, Op, Readback};
use std::{
    collections::BTreeMap,
    sync::Arc,
};

pub(crate) use canvas::{drawing, paint_mesh};

/// Bytes of surfaces alive on the device.
const SURFACE_BUDGET: usize = 512 << 20;
const QUEUE_BYTES: usize = 32 << 20;

#[derive(Default)]
pub(crate) struct State {
    next: Id,
    /// The host's program device, installed at boot.
    pub(crate) host_device: Option<Arc<dyn ProgramDevice>>,
    device: Option<Arc<dyn ProgramDevice>>,
    /// Set when the CPU reference device runs the draws.
    cpu: Option<Arc<CpuProgramDevice>>,
    queue: Vec<Op>,
    /// One slot per queued read, in order.
    reads: Vec<Readback>,
    queued: usize,
    pool: Option<TaskPool>,
    running: Option<Task<()>>,
    /// Bytes per live surface id.
    sizes: BTreeMap<Id, usize>,
    textures: BTreeMap<usize, resources::Tex>,
    shaders: BTreeMap<usize, resources::Shader>,
    buffers: BTreeMap<usize, resources::VBuf>,
    next_mapping: i64,
    binders: BTreeMap<usize, resources::Binder>,
    matrices: BTreeMap<usize, [f32; 6]>,
    matrices44: BTreeMap<usize, [[f32; 4]; 4]>,
    canvases: BTreeMap<usize, canvas::Canvas>,
    compositors: BTreeMap<usize, canvas::Compositor>,
    /// Canvases between BeginDrawing and EndDrawing, innermost last.
    drawing: Vec<H>,
    /// A compositor readback the VM waits for: layer, pixels, unpremultiply.
    pending: Option<(H, [u32; 2], Readback, bool)>,
    screen_job: Option<window::Capture>,
}
impl State {
    pub(crate) fn roots(&self, out: &mut Vec<H>) {
        out.extend(self.drawing.iter().copied());
        if let Some((h, ..)) = &self.pending {
            out.push(*h);
        }
    }
    pub(crate) fn invalidate(&mut self, h: H) {
        if self.screen_job.as_ref().is_some_and(|j|j.owner==h||j.window==h) {self.screen_job=None;}
        if let Some(t) = self.textures.remove(&h.0) {
            self.free(t.id);
        }
        if let Some(c) = self.canvases.remove(&h.0) {
            for id in c.owned() {
                self.free(id);
            }
        }
        if let Some(c) = self.compositors.remove(&h.0)
            && let Some((id, _)) = c.target
        {
            self.free(id);
        }
        self.shaders.remove(&h.0);
        self.buffers.remove(&h.0);
        self.binders.remove(&h.0);
        self.matrices.remove(&h.0);
        self.matrices44.remove(&h.0);
        self.drawing.retain(|d| *d != h);
        if self.pending.as_ref().is_some_and(|p| p.0 == h) {
            self.pending = None;
        }
    }
    fn free(&mut self, id: Id) {
        if self.sizes.remove(&id).is_some() {
            self.queue.push(Op::Free(id));
        }
    }
}

fn err(e: impl std::fmt::Display) -> TjsError {
    TjsError::runtime(e.to_string())
}
fn arg(a: &[V], i: usize) -> Result<&V> {
    a.get(i).ok_or_else(TjsError::bad_param_count)
}
/// The argument, or `None` when it is absent or void.
fn given(a: &[V], i: usize) -> Option<&V> {
    a.get(i).filter(|v| !matches!(v, V::Void))
}
fn int(a: &[V], i: usize) -> Result<i64> {
    arg(a, i)?.to_integer()
}
fn real(a: &[V], i: usize) -> Result<f64> {
    let n = arg(a, i)?.to_real()?;
    if !n.is_finite() {
        return Err(err("non-finite numeric argument"));
    }
    Ok(n)
}
fn st(rt: &mut Rt) -> &mut State {
    &mut rt.host_mut().gpu
}
fn obj_of(rt: &Rt, v: &V) -> Option<H> {
    object_arg(v).map(|h| rt.bound_this(h).unwrap_or(h))
}
fn class(rt: &mut Rt, name: &'static str, init: crate::natives::Native) -> H {
    crate::natives::native_class(rt, name, init)
}
fn method(rt: &mut Rt, class: H, name: &'static str, f: crate::natives::Native) {
    rt.register_object_native(class, name, f);
}
fn read_only(rt: &mut Rt, class: H, name: &'static str, get: fn(&mut Rt, H) -> Result<V>) {
    rt.register_object_native_property(
        class,
        name,
        move |rt: &mut Rt, t| {
            let h = this_of(rt, t, name)?;
            get(rt, h)
        },
        crate::natives::read_only,
    );
}
fn constant(rt: &mut Rt, class: H, name: &'static str, value: i64) {
    rt.register_object_native_property(class, name, move |_, _| Ok(V::Integer(value)), crate::natives::read_only);
}

impl State {
    /// The client's device, chosen once: the host's GPU device, else the CPU
    /// reference device.
    fn device(&mut self) -> Arc<dyn ProgramDevice> {
        if let Some(d) = &self.device {
            return d.clone();
        }
        let d: Arc<dyn ProgramDevice> = match self.host_device.clone() {
            Some(d) => d,
            None => {
                let cpu = Arc::new(CpuProgramDevice::new(&crysirror_shaders::kzgpu::PROGRAMS));
                self.cpu = Some(cpu.clone());
                cpu
            }
        };
        self.device = Some(d.clone());
        d
    }
    /// The CPU reference device, when it is the one in use.
    pub(super) fn cpu(&mut self) -> Option<Arc<CpuProgramDevice>> {
        self.device();
        self.cpu.clone()
    }
}

/// Allocates a surface id and records its creation.
fn create(rt: &mut Rt, levels: Vec<SurfaceLevel>) -> Result<Id> {
    let base = levels.first().ok_or_else(|| err("empty GPU surface"))?;
    let mut bytes = 0usize;
    for (n, level) in levels.iter().enumerate() {
        // Charge enough for either the authored level or its GPU representation.
        let w = base.width.checked_shr(n as u32).unwrap_or(0).max(1);
        let h = base.height.checked_shr(n as u32).unwrap_or(0).max(1);
        let physical = crysirror_image::rgba_len(w, h).map_err(err)?;
        bytes = bytes.saturating_add(level.rgba.len().max(physical));
    }
    let s = st(rt);
    let used: usize = s.sizes.values().sum();
    if used.saturating_add(bytes) > SURFACE_BUDGET {
        return Err(err("GPU surface budget exceeded"));
    }
    s.next += 1;
    let id = s.next;
    s.sizes.insert(id, bytes);
    push(rt, Op::Create { id, levels })?;
    Ok(id)
}
fn blank(w: u32, h: u32) -> Result<SurfaceLevel> {
    Ok(SurfaceLevel { width: w, height: h, rgba: vec![0; crysirror_image::rgba_len(w, h).map_err(err)?] })
}
/// Records a read; its pixels land in the returned slot when the batch ran.
fn read(rt: &mut Rt, target: Id, rect: [u32; 4]) -> Result<Readback> {
    let out: Readback = Arc::default();
    st(rt).reads.push(out.clone());
    push(rt, Op::Read { target, rect })?;
    Ok(out)
}
fn push(rt: &mut Rt, op: Op) -> Result<()> {
    let s = st(rt);
    s.queued += op.bytes();
    s.queue.push(op);
    if s.queued > QUEUE_BYTES || s.queue.len() > 4096 {
        submit(rt)?;
    }
    Ok(())
}
/// Waits for the previous batch, then submits inline or to the device worker.
fn submit(rt: &mut Rt) -> Result<()> {
    let s = st(rt);
    if s.queue.is_empty() {
        return Ok(());
    }
    if let Some(job) = s.running.take() {
        job.wait().map_err(err)?;
    }
    let ops = std::mem::take(&mut s.queue);
    let reads = std::mem::take(&mut s.reads);
    s.queued = 0;
    let device = s.device();
    let inline = device.requires_host_thread();
    let batch = move |check: &dyn Fn() -> crysirror_core::Result<()>| -> anyhow::Result<()> {
        let out = device.run(ops, check).map_err(|e| anyhow::anyhow!("Canvas {} device: {e}", device.backend()))?;
        anyhow::ensure!(out.len() == reads.len(), "GPU readback count");
        for (slot, px) in reads.iter().zip(out) {
            *slot.lock().map_err(|_| anyhow::anyhow!("readback lock"))? = Some(px);
        }
        Ok(())
    };
    if inline {
        return batch(&|| Ok(())).map_err(err);
    }
    if s.pool.is_none() {
        s.pool = Some(TaskPool::new("krkr.gpu", 1, 1).map_err(err)?);
    }
    let task = s
        .pool
        .as_ref()
        .unwrap()
        .reserve()
        .map_err(err)?
        .spawn(move |cancel| {
            let check = || cancel.check().map_err(|e| crysirror_core::Error::Io(e.to_string()));
            batch(&check)
        })
        .map_err(err)?;
    s.running = Some(task);
    Ok(())
}
/// Runs everything recorded so far and waits for it.
fn finish(rt: &mut Rt) -> Result<()> {
    submit(rt)?;
    if let Some(job) = st(rt).running.take() {
        job.wait().map_err(err)?;
    }
    Ok(())
}
fn take(out: &Readback) -> Result<Vec<u8>> {
    out.lock().map_err(|_| err("readback lock"))?.take().ok_or_else(|| err("GPU readback did not complete"))
}

/// Writes straight RGBA pixels into a Layer or Bitmap image.
fn deliver(rt: &mut Rt, layer: H, size: [u32; 2], mut rgba: Vec<u8>, unpremultiply: bool) -> Result<()> {
    if rt.object_member(layer, "__gpuScreen").is_truthy() {
        // SDLGpuDrawDevice wraps its screen with SDL_BLENDMODE_NONE.
        // Our output layer must replace every pixel, including transparent black.
        for alpha in rgba.iter_mut().skip(3).step_by(4) { *alpha = 255; }
    } else if unpremultiply {
        // tTJSNI_GpuCompositor::Capture
        for p in rgba.chunks_exact_mut(4) {
            let a = u32::from(p[3]);
            if a == 0 {
                p.fill(0);
            } else if a < 255 {
                for c in &mut p[..3] {
                    *c = ((u32::from(*c) * 255 + a / 2) / a).min(255) as u8;
                }
            }
        }
    }
    crate::psbfile_plugin::defer_rgba(rt, layer, size, rgba)?;
    let l = rt.host_mut().layer_mut(layer)?;
    l.image_modified = true;
    l.dirty = true;
    Ok(())
}

/// Submits recorded work and delivers a finished compositor capture.
pub(crate) fn poll(rt: &mut Rt) -> anyhow::Result<bool> {
    let s = &mut rt.host_mut().gpu;
    if let Some(job) = s.running.as_mut() {
        match job.try_take()? {
            Some(()) => s.running = None,
            None => return Ok(s.pending.is_none()),
        }
    }
    if !s.queue.is_empty() {
        submit(rt).map_err(|e| anyhow::anyhow!("{e}"))?;
        return Ok(rt.host().gpu.pending.is_none());
    }
    let Some((layer, size, out, unpremultiply)) = rt.host_mut().gpu.pending.take() else { return Ok(true) };
    let rgba = take(&out).map_err(|e| anyhow::anyhow!("{e}"))?;
    if rt.object_valid(layer) {
        deliver(rt, layer, size, rgba, unpremultiply).map_err(|e| anyhow::anyhow!("{e}"))?;
    }
    Ok(true)
}

pub(crate) fn install(rt: &mut Rt) {
    matrix::install(rt);
    resources::install(rt);
    canvas::install(rt);
    window::install(rt);
}
