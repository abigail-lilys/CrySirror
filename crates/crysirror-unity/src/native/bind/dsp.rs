// SPDX-License-Identifier: MPL-2.0
//! 2019.4 DSPGraph module (Unity.Audio natives, the ABI of the
//! com.unity.audio.dspgraph 0.1.0-preview.5 package, the last release built
//! on the native graph).
//!
//! - Handles are 24-byte guest nodes {Next, Id, Version, DidAllocate}; a
//!   handle is valid while its node's version matches and alive while its
//!   id is set. Releasing one clears the id and bumps the version.
//! - Graph edits queue in command blocks and apply at the next `BeginMix`
//!   (see `graph`). Kernels run through their job reflection producer
//!   (function 0 execute, 1 initialize, 2 dispose) on a guest
//!   NativeAudioData of the player's layout (143130), synchronously for
//!   both execution modes; `ReadMix` copies the root buffer.
//! - Audio output hooks are the mixer's clients: each DSP buffer of real
//!   time they get BeginMix(frames) and EndMix over a silent stereo
//!   buffer, whose result is streamed to the host as one PCM ring voice.
//!   This is the only mixer thread: `AssertMixerThread` holds inside hook
//!   and kernel callbacks.
//! - Validation messages and exception types are the player's (146DA0..,
//!   ArgumentException; driven-graph and thread checks raise
//!   InvalidOperationException); 8/16-bit provider reads are unimplemented
//!   in the player (147600) and raise its UnityException.
use super::on;
use crate::native::{Engine, R, Shared, host, math};
use crysirror_dotnet::clr::{Runtime, Value, heap::RootedObject};
use std::collections::{BTreeMap, HashMap};

mod graph;
mod standalone;
pub(super) mod legacy;
use graph::{Action, Cmd, Event, Graph};

const RATE: u32 = 48000;
const HOOK_CHANNELS: usize = 2;
/// At most this many buffers are mixed per host frame after a stall.
const MAX_CATCH_UP: u64 = 8;

#[derive(Clone, Copy, PartialEq, Eq, Hash, Default, Debug)]
pub(crate) struct H {
    pub(super) node: usize,
    pub(super) version: i32,
}

#[derive(Default)]
pub(crate) struct Handles {
    free: Vec<usize>,
}

impl Handles {
    pub(super) fn alloc(&mut self, vm: &mut Runtime, e: &Engine) -> R<H> {
        let node = match self.free.pop() {
            Some(n) => n,
            None => {
                let n = vm.allocate_domain_storage(24, 8)?;
                vm.write_native(n, &[0; 24])?;
                n
            }
        };
        vm.write_native(node + 8, &(-1i32).to_le_bytes())?;
        // Unity 6000.3 moved Handle to AudioModule. AllocationFlags == 0
        // is checked by Handle.ValidAndNotDisposed, unlike the older DidAllocate.
        let allocation = i32::from(!e.since(6000, 3));
        vm.write_native(node + 16, &allocation.to_le_bytes())?;
        let version = i32::from_le_bytes(vm.read_native(node + 12, 4)?.try_into().unwrap());
        Ok(H { node, version })
    }
    pub(super) fn flush(&mut self, vm: &mut Runtime, h: H) -> R<()> {
        if valid(vm, h)?.is_none() {
            return Ok(());
        }
        vm.write_native(h.node + 8, &(-1i32).to_le_bytes())?;
        vm.write_native(h.node + 12, &h.version.wrapping_add(1).to_le_bytes())?;
        self.free.push(h.node);
        Ok(())
    }
}

/// The node id when `h` is valid (its id may still be unset, -1).
fn valid(vm: &mut Runtime, h: H) -> R<Option<i32>> {
    if h.node == 0 {
        return Ok(None);
    }
    let b = vm.read_native(h.node + 8, 8)?;
    let id = i32::from_le_bytes(b[0..4].try_into().unwrap());
    let version = i32::from_le_bytes(b[4..8].try_into().unwrap());
    Ok((version == h.version).then_some(id))
}
fn live_id(vm: &mut Runtime, h: H) -> R<Option<i32>> {
    Ok(valid(vm, h)?.filter(|&id| id != -1))
}
fn set_id(vm: &mut Runtime, h: H, id: i32) -> R<()> {
    vm.write_native(h.node + 8, &id.to_le_bytes())
}

struct Hook {
    handle: H,
    reflection: isize,
    job: usize,
    initialized: bool,
}

#[derive(Default)]
pub(crate) struct Dsp {
    handles: Handles,
    graphs: HashMap<usize, Graph>,
    hooks: BTreeMap<usize, Hook>,
    driven: Option<H>,
    legacy_handler: u32,
    legacy_allocations: HashMap<usize, H>,
    /// DSPSampleProvider.m_SampleProvider → provider id.
    provider_ptrs: HashMap<usize, i32>,
    /// Native node address → graph key, for ExecuteContext.PostEvent.
    node_graphs: HashMap<usize, usize>,
    mixing: u32,
    mixed_buffers: Option<u64>,
    mixed_buffer_size: Option<u32>,
    /// Hook output waiting for the host voice.
    pub(crate) pcm: Vec<[f32; 2]>,
}

fn dsp(e: &Engine) -> R<std::sync::MutexGuard<'_, Dsp>> {
    e.dsp.lock().map_err(|_| host("DSPGraph lock"))
}

fn exception(ty: &str, message: impl Into<String>) -> crysirror_dotnet::clr::Error {
    crysirror_dotnet::clr::Error::Managed { type_name: ty.into(), message: message.into(), stack_trace: Vec::new() }
}
fn argument(message: &str) -> crysirror_dotnet::clr::Error {
    exception("System.ArgumentException", message)
}

fn read_h(vm: &mut Runtime, v: &Value) -> R<H> {
    let s = math::deref(vm, v)?;
    Ok(H {
        node: super::physics::member(vm, &s, "m_Node")?.as_native_int()? as usize,
        version: super::physics::member(vm, &s, "Version")?.as_i32()?,
    })
}
fn write_h(vm: &mut Runtime, out: &Value, h: H) -> R<()> {
    let s = math::deref(vm, out)?;
    let ty = vm.runtime_type(&s)?;
    let mut image = [0u8; 16];
    image[..8].copy_from_slice(&(h.node as u64).to_le_bytes());
    image[8..12].copy_from_slice(&h.version.to_le_bytes());
    let v = vm.native_value_from_image(&ty, &image)?;
    math::put(vm, out, v)
}

/// The graph a live graph handle names ("Invalid Graph Handle", 146FD0).
fn graph_key(vm: &mut Runtime, d: &Dsp, v: &Value) -> R<usize> {
    let h = read_h(vm, v)?;
    if live_id(vm, h)?.is_some() && d.graphs.get(&h.node).is_some_and(|g| g.handle == h) {
        return Ok(h.node);
    }
    Err(argument("Invalid Graph Handle"))
}

/// A live block of graph `g` ("Invalid Handle", 146DA0).
fn block(vm: &mut Runtime, d: &Dsp, g: usize, v: &Value) -> R<H> {
    let h = read_h(vm, v)?;
    if live_id(vm, h)?.is_some() && d.graphs[&g].blocks.contains_key(&h.node) {
        return Ok(h);
    }
    Err(argument("Invalid Handle"))
}

/// A valid node other than the root (146F40).
fn node_arg(vm: &mut Runtime, v: &Value) -> R<H> {
    let h = read_h(vm, v)?;
    match valid(vm, h)? {
        None => Err(argument("Invalid Handle")),
        Some(0) => Err(argument("Cannot modify root DSPGraph node")),
        Some(_) => Ok(h),
    }
}

/// Unity passes either a direct address (localloc) or a managed reference
/// (ldarga and UnsafeUtility.AddressOf<T>). Copy before the stack frame
/// or the event value goes away.
fn payload(vm: &mut Runtime, source: &Value, len: usize) -> R<Vec<u8>> {
    if len == 0 { return Ok(Vec::new()); }
    if let Value::ByRef(r) = source {
        let value = vm.read_byref(r)?;
        let ty = vm.runtime_type(&value)?;
        let mut bytes = vm.native_value_image(&ty, &value)?;
        if bytes.len() < len {
            return Err(argument("DSP data exceeds referenced value size"));
        }
        bytes.truncate(len);
        Ok(bytes)
    } else {
        Ok(vm.read_native(source.as_native_int()? as usize, len)?)
    }
}

/// The attenuation value of 148C90: `dimension` lanes, the rest zero (one
/// lane is splatted).
fn attenuation(vm: &mut Runtime, address: &Value, dimension: u8) -> R<[f32; 4]> {
    if !(1..=4).contains(&dimension) {
        return Err(argument("Per-channel attenuation not supported for more than 4 channels."));
    }
    let b = payload(vm, address, 4 * dimension as usize)?;
    let f = |i: usize| f32::from_le_bytes(b[i * 4..i * 4 + 4].try_into().unwrap());
    Ok(match dimension {
        1 => [f(0); 4],
        d => std::array::from_fn(|i| if i < d as usize { f(i) } else { 0. }),
    })
}

fn provider_ptr(vm: &mut Runtime, id: i32) -> R<usize> {
    let p = vm.allocate_domain_storage(8, 8)?;
    vm.write_native(p, &(id as u32 as u64).to_le_bytes())?;
    Ok(p)
}

fn free_memory(e: &Engine, vm: &mut Runtime, address: usize) -> R<()> {
    if address == 0 {
        return Ok(());
    }
    if let Ok(mut m) = e.collection_memory.lock() {
        m.forget(address);
    }
    vm.release_domain_storage(address)?;
    Ok(())
}

type Descriptions = (Vec<[f32; 3]>, Vec<(bool, i32)>);

// AudioJobExtensions emits sequential {min,max,default} and
// {isArray,padding,size} records on both Windows Mono ABIs.
fn descriptions(vm: &mut Runtime, a: &[Value]) -> R<Descriptions> {
    let records = |vm: &mut Runtime, address: &Value, count: &Value, stride: usize| -> R<Vec<u8>> {
        let n = count.as_i32()?.max(0) as usize;
        if n == 0 { return Ok(Vec::new()); }
        let size = n.checked_mul(stride).ok_or_else(|| host("DSP descriptor size overflow"))?;
        Ok(vm.read_native(address.as_native_int()? as usize, size)?)
    };
    let raw = records(vm, &a[0], &a[1], 12)?;
    let params = raw.chunks_exact(12).map(|c| std::array::from_fn(|i| f32::from_le_bytes(c[i * 4..i * 4 + 4].try_into().unwrap()))).collect();
    let raw = records(vm, &a[2], &a[3], 8)?;
    let mut providers = Vec::new();
    for c in raw.chunks_exact(8) {
        let size = i32::from_le_bytes(c[4..8].try_into().unwrap());
        if size > 65536 { return Err(host("DSP provider array exceeds mixer capacity")); }
        providers.push((c[0] != 0 && size < 0, size));
    }
    Ok((params, providers))
}

fn enqueue(e: &Engine, vm: &mut Runtime, a: &[Value], cmd: impl FnOnce(&mut Runtime) -> R<Cmd>) -> R<Option<Value>> {
    let (g, b) = {
        let d = dsp(e)?;
        let g = graph_key(vm, &d, &a[0])?;
        (g, block(vm, &d, g, &a[1])?)
    };
    let c = cmd(vm)?;
    dsp(e)?.graphs.get_mut(&g).ok_or_else(|| argument("Invalid Graph Handle"))?.blocks.get_mut(&b.node).ok_or_else(|| argument("Invalid Handle"))?.push(c);
    Ok(None)
}

fn not_past(e: &Engine, vm: &mut Runtime, graph: &Value, clock: u64, what: &str) -> R<()> {
    let d = dsp(e)?;
    let g = graph_key(vm, &d, graph)?;
    if clock < d.graphs[&g].clock {
        return Err(argument(&format!("Cannot schedule new {what} in DSP clock past")));
    }
    Ok(())
}

fn check_provider(e: &Engine, id: i32) -> R<()> {
    if super::audio::provider::format(e, id)?.is_none() {
        return Err(argument("Received invalid AudioSampleProvider id."));
    }
    Ok(())
}

fn run_actions(e: &Engine, vm: &mut Runtime, g: usize, actions: Vec<Action>) -> R<()> {
    for a in actions {
        match a {
            Action::Init { reflection, job } => {
                dsp(e)?.mixing += 1;
                let r = super::jobs::run_producer(e, vm, reflection, job, 0, 1);
                dsp(e)?.mixing -= 1;
                r?;
            }
            Action::Update { request, node, update, update_reflection, reflection, job, matches } => {
                if matches {
                    dsp(e)?.mixing += 1;
                    let r = super::jobs::run_producer2(e, vm, update_reflection, update, reflection, job, node.node as isize, 0);
                    dsp(e)?.mixing -= 1;
                    r?;
                }
                let mut d = dsp(e)?;
                let Some(graph) = d.graphs.get_mut(&g) else { continue };
                match request.filter(|r| graph.requests.contains_key(&r.node) && live_id(vm, *r).ok().flatten().is_some()) {
                    Some(request) => {
                        super::jobs::schedule::signal_fence(e, graph.requests[&request.node].fence)?;
                        graph.events.push_back(Event::Request { request, update, error: !matches });
                    }
                    None => {
                        drop(d);
                        free_memory(e, vm, update)?;
                    }
                }
            }
            Action::DestroyProvider(id) => super::audio::provider::remove(e, id)?,
            Action::FreeProviderPtr(p) => {
                dsp(e)?.provider_ptrs.remove(&p);
                vm.release_domain_storage(p)?;
            }
        }
    }
    Ok(())
}

/// Apply the completed blocks of graph `g` (14BFB0).
fn apply_pending(e: &Engine, vm: &mut Runtime, g: usize) -> R<()> {
    loop {
        let mut log = Vec::new();
        let mut actions = Vec::new();
        {
            let mut d = dsp(e)?;
            let Dsp { handles, graphs, provider_ptrs, node_graphs, .. } = &mut *d;
            let graph = graphs.get_mut(&g).ok_or_else(|| argument("Invalid Graph Handle"))?;
            let Some(cmds) = graph.pending.pop_front() else { break };
            graph.apply(handles, vm, cmds, &mut actions, &mut log)?;
            for n in graph.nodes.iter().flatten() {
                node_graphs.insert(n.handle.node, g);
                for slot in n.providers.iter().flatten().flatten() {
                    provider_ptrs.insert(slot.ptr, slot.id);
                }
            }
        }
        for m in log {
            e.warn(format!("DSPGraph: {m}"));
        }
        run_actions(e, vm, g, actions)?;
    }
    Ok(())
}

/// Write `values` as consecutive little-endian f32s.
fn f32_bytes(values: &[f32]) -> Vec<u8> {
    values.iter().flat_map(|v| v.to_le_bytes()).collect()
}

/// Run node `i`'s kernel on its gathered inputs (142190/143130).
fn run_node(e: &Engine, vm: &mut Runtime, g: usize, i: usize) -> R<()> {
    struct Plan {
        legacy: bool,
        reflection: isize,
        job: usize,
        handle: H,
        clock: u64,
        len: usize,
        buffer_size: u32,
        rate: u32,
        inputs: Vec<(graph::Port, Vec<f32>)>,
        outputs: Vec<graph::Port>,
        params: Vec<(f32, f32, f32, Vec<(u64, f32)>)>,
        providers: Vec<Vec<usize>>,
    }
    let plan = {
        let mut d = dsp(e)?;
        let graph = d.graphs.get_mut(&g).ok_or_else(|| argument("Invalid Graph Handle"))?;
        let inputs = graph.gather_inputs(i);
        let (len, clock, buffer_size, rate) = (graph.read_length as usize, graph.clock, graph.buffer_size, graph.rate);
        let Some(n) = graph.nodes[i].as_ref() else { return Ok(()) };
        Plan {
            legacy: graph.legacy,
            reflection: n.reflection,
            job: n.job,
            handle: n.handle,
            clock,
            len,
            buffer_size,
            rate,
            inputs: n.inputs.iter().copied().zip(inputs).collect(),
            outputs: n.outputs.clone(),
            params: n.params.iter().map(|p| (p.value, p.min, p.max, p.keys.clone())).collect(),
            providers: n.providers.iter().map(|l| l.iter().map(|s| s.map_or(0, |s| s.ptr)).collect()).collect(),
        }
    };
    // Providers that died since they were attached are dropped (143130).
    let mut dead = Vec::new();
    for &p in plan.providers.iter().flatten() {
        if p != 0 {
            let id = dsp(e)?.provider_ptrs.get(&p).copied();
            if id.is_none_or(|id| super::audio::provider::format(e, id).ok().flatten().is_none()) {
                dead.push(p);
            }
        }
    }
    let providers: Vec<Vec<usize>> = plan.providers.iter().map(|l| l.iter().map(|&p| if dead.contains(&p) { 0 } else { p }).collect()).collect();
    if !dead.is_empty() {
        let mut d = dsp(e)?;
        if let Some(n) = d.graphs.get_mut(&g).and_then(|gr| gr.nodes[i].as_mut()) {
            for slot in n.providers.iter_mut().flatten() {
                if slot.is_some_and(|s| dead.contains(&s.ptr)) {
                    *slot = None;
                }
            }
        }
        for p in dead {
            if d.provider_ptrs.remove(&p).is_some() {
                vm.release_domain_storage(p)?;
            }
        }
    }

    // Layout: NativeAudioData (96 or 120) | in buffers | out buffers | params |
    // keys | provider indices | providers | sample data.
    let n_in = plan.inputs.len();
    let n_out = plan.outputs.len();
    let n_keys: usize = plan.params.iter().map(|p| p.3.len()).sum();
    let n_prov: usize = providers.iter().map(Vec::len).sum();
    let mut at = 120;
    let mut take = |n: usize| {
        let o = at;
        at = (at + n + 15) & !15;
        o
    };
    let o_in = take(24 * n_in);
    let o_out = take(24 * n_out);
    let o_par = take(16 * plan.params.len());
    let o_keys = take(if plan.legacy {
        4 * plan.len * plan.params.iter().filter(|p| !p.3.is_empty()).count()
    } else { 32 * n_keys });
    let o_idx = take(4 * providers.len());
    let o_prov = take(8 * n_prov);
    let in_data: Vec<usize> = plan.inputs.iter().map(|(p, _)| take(4 * p.channels as usize * plan.len)).collect();
    let out_data: Vec<usize> = plan.outputs.iter().map(|p| take(4 * p.channels as usize * plan.len)).collect();
    let size = at.max(128);
    let base = vm.allocate_domain_storage(size, 16)?;
    let result = (|| -> R<(Vec<Vec<f32>>, Vec<f32>)> {
        let mut img = vec![0u8; size];
        let put = |img: &mut Vec<u8>, o: usize, b: &[u8]| img[o..o + b.len()].copy_from_slice(b);
        put(&mut img, 0, &plan.clock.to_le_bytes());
        put(&mut img, 8, &plan.buffer_size.to_le_bytes());
        put(&mut img, 12, &plan.rate.to_le_bytes());
        put(&mut img, 16, &(plan.len as u32).to_le_bytes());
        put(&mut img, 20, &(n_in as u32).to_le_bytes());
        put(&mut img, 24, &((base + o_in) as u64).to_le_bytes());
        put(&mut img, 32, &(n_out as u32).to_le_bytes());
        put(&mut img, 40, &((base + o_out) as u64).to_le_bytes());
        put(&mut img, 48, &(plan.params.len() as u32).to_le_bytes());
        put(&mut img, 56, &((base + o_par) as u64).to_le_bytes());
        // 2019.1 NativeAudioData has neither a parameter-key pointer
        // nor the node pointer. The producer receives the latter separately.
        let providers_at = if plan.legacy {
            64
        } else {
            put(&mut img, 64, &((base + o_keys) as u64).to_le_bytes());
            put(&mut img, 104, &(plan.handle.node as u64).to_le_bytes());
            72
        };
        put(&mut img, providers_at, &(providers.len() as u32).to_le_bytes());
        put(&mut img, providers_at + 8, &((base + o_idx) as u64).to_le_bytes());
        put(&mut img, providers_at + 16, &(n_prov as u32).to_le_bytes());
        put(&mut img, providers_at + 24, &((base + o_prov) as u64).to_le_bytes());
        for (k, ((port, data), &o)) in plan.inputs.iter().zip(&in_data).enumerate() {
            let rec = o_in + 24 * k;
            put(&mut img, rec, &port.channels.to_le_bytes());
            put(&mut img, rec + 4, &port.format.to_le_bytes());
            put(&mut img, rec + 8, &((base + o) as u64).to_le_bytes());
            img[rec + 16] = 1;
            put(&mut img, o, &f32_bytes(data));
        }
        for (k, (port, &o)) in plan.outputs.iter().zip(&out_data).enumerate() {
            let rec = o_out + 24 * k;
            put(&mut img, rec, &port.channels.to_le_bytes());
            put(&mut img, rec + 4, &port.format.to_le_bytes());
            put(&mut img, rec + 8, &((base + o) as u64).to_le_bytes());
            img[rec + 16] = 1;
        }
        let mut key = 0usize;
        for (k, (value, min, max, keys)) in plan.params.iter().enumerate() {
            let rec = o_par + 16 * k;
            if plan.legacy {
                let mut last = *value;
                if !keys.is_empty() {
                    let buf = o_keys + key * plan.len * 4;
                    put(&mut img, rec + 8, &((base + buf) as u64).to_le_bytes());
                    for frame in 0..plan.len {
                        last = graph::generate(plan.clock + frame as u64, plan.clock, *value, keys)
                            .max(*min).min(*max);
                        put(&mut img, buf + 4 * frame, &last.to_le_bytes());
                    }
                    key += 1;
                }
                put(&mut img, rec, &last.to_le_bytes());
                continue;
            }
            put(&mut img, rec, &value.to_le_bytes());
            put(&mut img, rec + 4, &(if keys.is_empty() { -1 } else { key as i32 }).to_le_bytes());
            put(&mut img, rec + 8, &min.to_le_bytes());
            put(&mut img, rec + 12, &max.to_le_bytes());
            for (j, &(clock, v)) in keys.iter().enumerate() {
                let r = o_keys + 32 * (key + j);
                let next = if j + 1 < keys.len() { (key + j + 1) as i32 } else { -1 };
                put(&mut img, r, &next.to_le_bytes());
                img[r + 4] = 1;
                put(&mut img, r + 8, &clock.to_le_bytes());
                put(&mut img, r + 16, &f32_bytes(&[v; 4]));
            }
            key += keys.len();
        }
        let mut slot = 0usize;
        for (k, list) in providers.iter().enumerate() {
            put(&mut img, o_idx + 4 * k, &(if list.is_empty() { -1 } else { slot as i32 }).to_le_bytes());
            for &p in list {
                put(&mut img, o_prov + 8 * slot, &(p as u64).to_le_bytes());
                slot += 1;
            }
        }
        vm.write_native(base, &img)?;
        dsp(e)?.mixing += 1;
        let arg = if plan.legacy { plan.handle.node as isize } else { 0 };
        let r = super::jobs::run_producer(e, vm, plan.reflection, plan.job, base as isize, arg);
        dsp(e)?.mixing -= 1;
        r?;
        let mut outputs = Vec::new();
        for (port, &o) in plan.outputs.iter().zip(&out_data) {
            let b = vm.read_native(base + o, 4 * port.channels as usize * plan.len)?;
            outputs.push(b.chunks_exact(4).map(|c| f32::from_le_bytes(c.try_into().unwrap())).collect());
        }
        let mut values = Vec::new();
        for k in 0..plan.params.len() {
            let b = vm.read_native(base + o_par + 16 * k, 4)?;
            values.push(f32::from_le_bytes(b.try_into().unwrap()));
        }
        Ok((outputs, values))
    })();
    vm.release_domain_storage(base)?;
    let (outputs, values) = result?;
    if let Some(graph) = dsp(e)?.graphs.get_mut(&g) {
        graph.finish_node(i, outputs, values);
    }
    Ok(())
}

/// One mix of graph `g` (148550): apply edits, then run the traversal.
fn begin_mix(e: &Engine, vm: &mut Runtime, g: usize, frames: u32, mode: i32) -> R<()> {
    apply_pending(e, vm, g)?;
    let order = {
        let mut d = dsp(e)?;
        let graph = d.graphs.get_mut(&g).ok_or_else(|| argument("Invalid Graph Handle"))?;
        if graph.channels == 0 {
            drop(d);
            e.warn("DSPGraph: DSPGraph initialized with 0 output channels, aborting mix");
            return Ok(());
        }
        graph.read_length = if frames == 0 || frames > graph.buffer_size { graph.buffer_size } else { frames };
        graph.traversal(mode & 4 != 0)
    };
    for i in order {
        if i == graph::ROOT {
            if let Some(graph) = dsp(e)?.graphs.get_mut(&g) {
                graph.run_root();
            }
        } else {
            run_node(e, vm, g, i)?;
        }
    }
    Ok(())
}

/// Main-thread events of graph `g` (14BB20); `clearing` ignores node
/// events (graph disposal).
fn update(e: &Engine, vm: &mut Runtime, g: usize, clearing: bool) -> R<()> {
    let mut ignored = 0;
    loop {
        let (event, graph_h) = {
            let mut d = dsp(e)?;
            let Some(graph) = d.graphs.get_mut(&g) else { return Ok(()) };
            let Some(ev) = graph.events.pop_front() else { break };
            (ev, graph.handle)
        };
        match event {
            Event::Released { node, reflection, job } => {
                let legacy = dsp(e)?.graphs[&g].legacy;
                if legacy {
                    legacy::release_arrays(e, vm, node)?;
                } else if reflection != 0 && job != 0 {
                    super::jobs::run_producer(e, vm, reflection, job, 0, 2)?;
                }
                free_memory(e, vm, job)?;
            }
            Event::Node { node, hash, bytes } => {
                if clearing {
                    ignored += 1;
                    continue;
                }
                let handlers: Vec<RootedObject> = {
                    let d = dsp(e)?;
                    d.graphs.get(&g).map(|gr| gr.handlers.values().filter(|h| h.0 == hash).map(|h| h.1.clone()).collect()).unwrap_or_default()
                };
                for f in handlers {
                    let ty = vm.runtime_type(&Value::Object(f.object()))?;
                    let (Some(node_ty), Some(event_ty)) = (ty.generic_args.first().cloned(), ty.generic_args.get(1).cloned()) else { continue };
                    let mut image = vec![0u8; 32];
                    image[..8].copy_from_slice(&(node.node as u64).to_le_bytes());
                    image[8..12].copy_from_slice(&node.version.to_le_bytes());
                    image[16..24].copy_from_slice(&(graph_h.node as u64).to_le_bytes());
                    image[24..28].copy_from_slice(&graph_h.version.to_le_bytes());
                    let node_v = vm.native_value_from_image(&node_ty, &image)?;
                    let event_v = vm.native_value_from_image(&event_ty, &bytes)?;
                    vm.call_delegate(f.object(), &[node_v, event_v])?;
                }
            }
            Event::Request { request, update, error } => {
                let callback = {
                    let mut d = dsp(e)?;
                    if live_id(vm, request)?.is_none() {
                        drop(d);
                        free_memory(e, vm, update)?;
                        continue;
                    }
                    let Some(r) = d.graphs.get_mut(&g).and_then(|gr| gr.requests.get_mut(&request.node)) else { continue };
                    r.update = update;
                    r.error = error;
                    r.callback.clone()
                };
                if let Some(f) = callback {
                    let ty = vm.runtime_type(&Value::Object(f.object()))?;
                    if let Some(arg_ty) = ty.generic_args.first().cloned() {
                        let mut image = vec![0u8; 32];
                        image[..8].copy_from_slice(&(request.node as u64).to_le_bytes());
                        image[8..12].copy_from_slice(&request.version.to_le_bytes());
                        image[16..24].copy_from_slice(&(graph_h.node as u64).to_le_bytes());
                        image[24..28].copy_from_slice(&graph_h.version.to_le_bytes());
                        let arg = vm.native_value_from_image(&arg_ty, &image)?;
                        vm.call_delegate(f.object(), &[arg])?;
                    }
                }
            }
        }
    }
    if clearing && ignored > 0 {
        e.warn(format!("DSPGraph ignored {ignored} node events while clearing."));
    }
    Ok(())
}

// Commands still owned by a block have not transferred their allocations
// to a live node or request. Reclaim without executing the discarded edits.
fn discard_commands(e: &Engine, vm: &mut Runtime, handles: &mut Handles, cmds: Vec<Cmd>) -> R<()> {
    for cmd in cmds {
        match cmd {
            Cmd::Create { node, job, .. } => {
                handles.flush(vm, node)?;
                free_memory(e, vm, job)?;
            }
            Cmd::Update { update, .. } => free_memory(e, vm, update)?,
            Cmd::Connect { connection, .. } => handles.flush(vm, connection)?,
            _ => {}
        }
    }
    Ok(())
}

fn dispose_graph(e: &Engine, vm: &mut Runtime, g: usize) -> R<()> {
    apply_pending(e, vm, g)?;
    let mut log = Vec::new();
    let mut actions = Vec::new();
    {
        let mut d = dsp(e)?;
        let Dsp { handles, graphs, .. } = &mut *d;
        let graph = graphs.get_mut(&g).ok_or_else(|| argument("Invalid Graph Handle"))?;
        graph.handlers.clear();
        graph.clear(handles, vm, &mut actions, &mut log)?;
    }
    for m in log {
        e.warn(format!("DSPGraph: {m}"));
    }
    run_actions(e, vm, g, actions)?;
    update(e, vm, g, true)?;
    let mut d = dsp(e)?;
    if d.driven.is_some_and(|h| h.node == g) {
        d.driven = None;
        d.mixed_buffers = None;
    }
    let Dsp { handles, graphs, node_graphs, .. } = &mut *d;
    if let Some(graph) = graphs.remove(&g) {
        for (node, r) in graph.requests {
            super::jobs::schedule::signal_fence(e, r.fence)?;
            free_memory(e, vm, r.update)?;
            let version = i32::from_le_bytes(vm.read_native(node + 12, 4)?.try_into().unwrap());
            handles.flush(vm, H { node, version })?;
        }
        for (b, cmds) in graph.blocks {
            discard_commands(e, vm, handles, cmds)?;
            let id = H { node: b, version: i32::from_le_bytes(vm.read_native(b + 12, 4)?.try_into().unwrap()) };
            handles.flush(vm, id)?;
        }
        if let Some(root) = graph.nodes.first().and_then(Option::as_ref) {
            handles.flush(vm, root.handle)?;
        }
        handles.flush(vm, graph.handle)?;
    }
    node_graphs.retain(|_, v| *v != g);
    Ok(())
}

fn create_graph(e: &Engine, vm: &mut Runtime, format: i32, channels: u32, buffer_size: u32, rate: u32) -> R<H> {
    // Inputs come from unsigned managed parameters. Bound scratch storage before
    // allocating the two handles, including on a 32-bit host.
    if channels.checked_mul(buffer_size).is_none_or(|n| n > 16 * 1024 * 1024) {
        return Err(exception("System.OutOfMemoryException", "DSPGraph output buffer exceeds mixer capacity"));
    }
    let mut d = dsp(e)?;
    let h = d.handles.alloc(vm, e)?;
    let root = d.handles.alloc(vm, e)?;
    set_id(vm, h, 0)?;
    set_id(vm, root, 0)?;
    d.node_graphs.insert(root.node, h.node);
    d.graphs.insert(h.node, Graph::new(h, root, format, channels, buffer_size, rate));
    Ok(h)
}

/// Mix the output hooks for the real time elapsed since the last frame
/// and queue their stereo output for the host voice.
pub(crate) fn mix(e: &Engine, vm: &mut Runtime) -> R<()> {
    let buffer = e.audio()?.dsp_buffer_size();
    let due = (e.clock()?.realtime * RATE as f64 / buffer as f64) as u64;
    let (hooks, run, driven) = {
        let mut d = dsp(e)?;
        if d.hooks.is_empty() && d.driven.is_none() {
            return Ok(());
        }
        // A block count belongs to one block size. Do not replay the entire
        // session, or wait for the old count, after an AudioSettings reset.
        if d.mixed_buffer_size.replace(buffer) != Some(buffer) {
            d.mixed_buffers = None;
            for hook in d.hooks.values_mut() {
                hook.initialized = false;
            }
        }
        let done = d.mixed_buffers.unwrap_or(due.saturating_sub(1));
        let n = due.saturating_sub(done).min(MAX_CATCH_UP);
        d.mixed_buffers = Some(due);
        let hooks: Vec<_> = d.hooks.iter()
            .map(|(&k, h)| (k, h.handle, h.reflection, h.job, h.initialized))
            .collect();
        (hooks, n, d.driven)
    };
    for &(key, _, reflection, job, initialized) in &hooks {
        if !initialized {
            let data = vm.allocate_domain_storage(24, 8)?;
            let mut img = [0u8; 24];
            img[0..4].copy_from_slice(&(HOOK_CHANNELS as i32).to_le_bytes());
            img[4..8].copy_from_slice(&2i32.to_le_bytes());
            img[8..16].copy_from_slice(&(buffer as i64).to_le_bytes());
            img[16..20].copy_from_slice(&(RATE as i32).to_le_bytes());
            vm.write_native(data, &img)?;
            dsp(e)?.mixing += 1;
            let r = super::jobs::run_producer(e, vm, reflection, job, data as isize, 4);
            dsp(e)?.mixing -= 1;
            vm.release_domain_storage(data)?;
            r?;
            if let Some(h) = dsp(e)?.hooks.get_mut(&key) {
                h.initialized = true;
            }
        }
    }
    let samples = buffer as usize * HOOK_CHANNELS;
    for _ in 0..run {
        if let Some(h) = driven {
            legacy::mix_device(e, vm, h, buffer)?;
            // The 2019.1 module has no output hook API.
            continue;
        }
        let out = vm.allocate_domain_storage(4 * samples + 16, 16)?;
        let end = out + 4 * samples;
        let result = (|| -> R<Vec<f32>> {
            vm.write_native(out, &vec![0u8; 4 * samples])?;
            let mut desc = [0u8; 16];
            desc[..8].copy_from_slice(&(out as u64).to_le_bytes());
            desc[8..12].copy_from_slice(&(samples as i32).to_le_bytes());
            desc[12..16].copy_from_slice(&(HOOK_CHANNELS as i32).to_le_bytes());
            vm.write_native(end, &desc)?;
            for &(key, _, reflection, job, _) in &hooks {
                if !dsp(e)?.hooks.contains_key(&key) {
                    continue;
                }
                dsp(e)?.mixing += 1;
                let r = super::jobs::run_producer(e, vm, reflection, job, buffer as isize, 0)
                    .and_then(|_| super::jobs::run_producer(e, vm, reflection, job, end as isize, 1));
                dsp(e)?.mixing -= 1;
                r?;
            }
            let b = vm.read_native(out, 4 * samples)?;
            Ok(b.chunks_exact(4).map(|c| f32::from_le_bytes(c.try_into().unwrap())).collect())
        })();
        vm.release_domain_storage(out)?;
        let block = result?;
        dsp(e)?.pcm.extend(block.chunks_exact(2).map(|f| [f[0], f[1]]));
    }
    Ok(())
}

pub(super) fn install(vm: &mut Runtime, e: &Shared) {
    if legacy::matches(vm, e) {
        legacy::install(vm, e);
        return;
    }
    // From 2019.2 the Handle and execution node are the same 64-bit
    // layouts. 2019.1 used Unity.Experimental.Audio with a different ABI.
    // The eight Linux Mono DSPGraph modules retain the same native
    // signatures and execution-node layout. Resolve Handle from its owner.
    let mono6 = vm.assemblies().any(|(_, a)| a.name == "UnityEngine.CoreModule"
        && super::props::mono6::verified_linux_core(e, a.module_version_id))
        && vm.assemblies().any(|(_, a)| a.name == "UnityEngine.DSPGraphModule");
    if !mono6 && !standalone::compatible(vm, e)
        && !matches!(e.unity_version.rsplit_once('.').map(|v| v.0), Some("2019.2" | "2019.3" | "2019.4"))
    {
        return;
    }
    const MEM: &str = "Unity.Audio.AudioMemoryManager";
    on(vm, e, MEM, &["Internal_AllocateAudioMemory"], 2, true, |_, vm, a| {
        let size = usize::try_from(a[0].as_i32()?).map_err(|_| host("negative audio allocation"))?;
        let align = usize::try_from(a[1].as_i32()?).unwrap_or(16).max(16);
        Ok(Some(Value::NativeInt(vm.allocate_domain_storage(size.max(1), align)? as isize)))
    });
    on(vm, e, MEM, &["Internal_FreeAudioMemory"], 1, true, |e, vm, a| {
        free_memory(e, vm, a[0].as_native_int()? as usize)?;
        Ok(None)
    });

    const HOOKS: &str = "Unity.Audio.AudioOutputHookManager";
    on(vm, e, HOOKS, &["Internal_CreateAudioOutputHook"], 3, true, |e, vm, a| {
        let (reflection, job) = (a[1].as_native_int()?, a[2].as_native_int()? as usize);
        if reflection == 0 || job == 0 {
            let what = if reflection == 0 { "reflectionData" } else { "jobData" };
            e.warn(format!("NULL {what} in AudioOutputHookManager::AsyncCreateAudioOutput"));
            return write_h(vm, &a[0], H { node: 0, version: -1 }).map(|_| None);
        }
        let mut d = dsp(e)?;
        let h = d.handles.alloc(vm, e)?;
        set_id(vm, h, 0)?;
        d.hooks.insert(h.node, Hook { handle: h, reflection, job, initialized: false });
        drop(d);
        write_h(vm, &a[0], h)?;
        Ok(None)
    });
    on(vm, e, HOOKS, &["Internal_DisposeAudioOutputHook"], 1, true, |e, vm, a| {
        let h = read_h(vm, &a[0])?;
        let hook = {
            let mut d = dsp(e)?;
            if valid(vm, h)?.is_none() || d.hooks.get(&h.node).is_none_or(|x| x.handle != h) {
                return Err(argument("Disposing invalid AudioOutputHook"));
            }
            let hook = d.hooks.remove(&h.node).expect("live hook");
            d.handles.flush(vm, h)?;
            hook
        };
        dsp(e)?.mixing += 1;
        let r = super::jobs::run_producer(e, vm, hook.reflection, hook.job, 0, 3);
        dsp(e)?.mixing -= 1;
        r?;
        free_memory(e, vm, hook.job)?;
        Ok(None)
    });

    const GRAPH: &str = "Unity.Audio.DSPGraphInternal";
    on(vm, e, GRAPH, &["Internal_CreateDSPGraph"], 5, true, |e, vm, a| {
        let format = a[1].as_i32()?;
        let (channels, buffer_size, rate) = (a[2].as_i32()? as u32, a[3].as_i32()? as u32, a[4].as_i32()? as u32);
        let h = create_graph(e, vm, format, channels, buffer_size, rate)?;
        write_h(vm, &a[0], h)?;
        Ok(None)
    });
    on(vm, e, GRAPH, &["Internal_DisposeDSPGraph"], 1, true, |e, vm, a| {
        let g = graph_key(vm, &*dsp(e)?, &a[0])?;
        dispose_graph(e, vm, g)?;
        Ok(None)
    });
    on(vm, e, GRAPH, &["Internal_CreateDSPCommandBlock"], 2, true, |e, vm, a| {
        let mut d = dsp(e)?;
        let g = graph_key(vm, &d, &a[0])?;
        let h = d.handles.alloc(vm, e)?;
        set_id(vm, h, 0)?;
        d.graphs.get_mut(&g).expect("live graph").blocks.insert(h.node, Vec::new());
        drop(d);
        write_h(vm, &a[1], h)?;
        Ok(None)
    });
    on(vm, e, GRAPH, &["Internal_AddNodeEventHandler"], 3, true, |e, vm, a| {
        let mut d = dsp(e)?;
        let g = graph_key(vm, &d, &a[0])?;
        let hash = a[1].as_i64()?;
        let handler = vm.root(a[2].as_object()?)?;
        let graph = d.graphs.get_mut(&g).expect("live graph");
        let id = graph.next_handler;
        graph.next_handler = id.wrapping_add(1);
        graph.handlers.insert(id, (hash, handler));
        Ok(Some(Value::I32(id as i32)))
    });
    on(vm, e, GRAPH, &["Internal_RemoveNodeEventHandler"], 2, true, |e, vm, a| {
        let mut d = dsp(e)?;
        let g = graph_key(vm, &d, &a[0])?;
        let removed = d.graphs.get_mut(&g).expect("live graph").handlers.remove(&(a[1].as_i32()? as u32)).is_some();
        Ok(math::boolean(removed))
    });
    on(vm, e, GRAPH, &["Internal_GetRootDSP"], 2, true, |e, vm, a| {
        let root = {
            let d = dsp(e)?;
            let g = graph_key(vm, &d, &a[0])?;
            d.graphs[&g].nodes[graph::ROOT].as_ref().expect("root").handle
        };
        write_h(vm, &a[1], root)?;
        Ok(None)
    });
    on(vm, e, GRAPH, &["Internal_GetDSPClock"], 1, true, |e, vm, a| {
        let d = dsp(e)?;
        let g = graph_key(vm, &d, &a[0])?;
        Ok(Some(Value::I64(d.graphs[&g].clock as i64)))
    });
    on(vm, e, GRAPH, &["Internal_BeginMix"], 3, true, |e, vm, a| {
        let g = graph_key(vm, &*dsp(e)?, &a[0])?;
        let (frames, mode) = (a[1].as_i32()?, a[2].as_i32()?);
        if (mode ^ (mode >> 1)) & 1 == 0 {
            return Err(argument("Execution mode must contain exactly one of: (jobified, synchronous)"));
        }
        begin_mix(e, vm, g, frames.max(0) as u32, mode)?;
        Ok(None)
    });
    on(vm, e, GRAPH, &["Internal_ReadMix"], 3, true, |e, vm, a| {
        let (address, frames) = (a[1].as_native_int()? as usize, a[2].as_i32()?);
        let bytes = {
            let d = dsp(e)?;
            let g = graph_key(vm, &d, &a[0])?;
            let graph = &d.graphs[&g];
            let (len, ch) = (graph.read_length as i64, graph.channels as i64);
            if frames as i64 * ch != len * ch {
                return Err(exception(
                    "System.InvalidOperationException",
                    format!("Incompatible buffer passed to ReadMix, buffer of size {} does not match previous read length {}", frames as i64 * ch, len * ch),
                ));
            }
            f32_bytes(&graph.root[..(len * ch) as usize])
        };
        vm.write_native(address, &bytes)?;
        Ok(None)
    });
    on(vm, e, GRAPH, &["Internal_Update"], 1, true, |e, vm, a| {
        let g = graph_key(vm, &*dsp(e)?, &a[0])?;
        update(e, vm, g, false)?;
        Ok(None)
    });
    on(vm, e, GRAPH, &["Internal_AssertMixerThread"], 1, true, |e, vm, a| {
        let d = dsp(e)?;
        graph_key(vm, &d, &a[0])?;
        if d.mixing == 0 {
            return Err(exception("System.InvalidOperationException", "This operation must be performed on the mixer thread"));
        }
        Ok(math::boolean(true))
    });
    on(vm, e, GRAPH, &["Internal_AssertMainThread"], 1, true, |e, vm, a| {
        let d = dsp(e)?;
        graph_key(vm, &d, &a[0])?;
        if d.mixing != 0 {
            return Err(exception("System.InvalidOperationException", "This operation must be performed on the main thread"));
        }
        Ok(math::boolean(true))
    });
    on(vm, e, GRAPH, &["Internal_AllocateHandle_Injected"], 2, true, |e, vm, a| {
        let h = {
            let mut d = dsp(e)?;
            graph_key(vm, &d, &a[0])?;
            d.handles.alloc(vm, e)?
        };
        write_h(vm, &a[1], h)?;
        Ok(None)
    });
    // The managed-graph entry points (package 0.1.0-preview.6+), 14AC90..
    on(vm, e, GRAPH, &["Internal_InitializeJob"], 3, true, |e, vm, a| {
        super::jobs::run_producer(e, vm, a[1].as_native_int()?, a[0].as_native_int()? as usize, 0, 1)?;
        Ok(None)
    });
    on(vm, e, GRAPH, &["Internal_ExecuteJob"], 4, true, |e, vm, a| {
        dsp(e)?.mixing += 1;
        let r = super::jobs::run_producer(e, vm, a[1].as_native_int()?, a[0].as_native_int()? as usize, a[2].as_native_int()?, 0);
        dsp(e)?.mixing -= 1;
        r?;
        Ok(None)
    });
    on(vm, e, GRAPH, &["Internal_DisposeJob"], 3, true, |e, vm, a| {
        super::jobs::run_producer(e, vm, a[1].as_native_int()?, a[0].as_native_int()? as usize, 0, 2)?;
        Ok(None)
    });
    on(vm, e, GRAPH, &["Internal_ExecuteUpdateJob"], 7, true, |e, vm, a| {
        let (update, update_reflection) = (a[0].as_native_int()? as usize, a[1].as_native_int()?);
        let (job, reflection) = (a[2].as_native_int()? as usize, a[3].as_native_int()?);
        super::jobs::run_producer2(e, vm, update_reflection, update, reflection, job, 0, 0)?;
        // The update ran synchronously: its fence is complete.
        let fence = math::deref(vm, &a[6])?;
        let ty = vm.runtime_type(&fence)?;
        let done = vm.native_value_from_image(&ty, &[0; 16])?;
        math::put(vm, &a[6], done)?;
        Ok(None)
    });
    on(vm, e, GRAPH, &["Internal_ScheduleGraph_Injected"], 5, true, |e, vm, a| {
        super::jobs::schedule::wait(e, vm, &a[0])?;
        // 2019.2's injected wrapper passes int32*& here, later versions
        // pass int32*. Resolve the actual pointer before scheduling.
        let _children = math::deref(vm, &a[3])?.as_native_int()?;
        let (nodes, count, dependencies) = (a[1].as_native_int()? as usize, a[2].as_i32()?.max(0) as usize, a[4].as_native_int()? as usize);
        for k in 0..count {
            let n = vm.read_native(nodes + 48 * k, 48)?;
            let q = |o: usize| i64::from_le_bytes(n[o..o + 8].try_into().unwrap()) as isize;
            let d = |o: usize| i32::from_le_bytes(n[o..o + 4].try_into().unwrap());
            dsp(e)?.mixing += 1;
            let r = super::jobs::run_producer(e, vm, q(0), q(8) as usize, q(16), d(32) as isize);
            dsp(e)?.mixing -= 1;
            r?;
            // Nodes run in order on this thread: each fence completes now.
            if dependencies != 0 {
                let slot = dependencies + 8 * d(36).max(0) as usize;
                let fence = u64::from_le_bytes(vm.read_native(slot, 8)?.try_into().unwrap()) as usize;
                if fence != 0 {
                    vm.write_native(fence, &[0; 16])?;
                }
            }
        }
        Ok(None)
    });
    on(vm, e, GRAPH, &["Internal_SyncFenceNoWorkSteal_Injected"], 1, true, |e, vm, a| {
        super::jobs::schedule::wait(e, vm, &a[0])?;
        Ok(None)
    });

    const BLOCK: &str = "Unity.Audio.DSPCommandBlockInternal";
    on(vm, e, BLOCK, &["Internal_CreateDSPNode"], 9, true, |e, vm, a| {
        let (g, _) = {
            let d = dsp(e)?;
            let g = graph_key(vm, &d, &a[0])?;
            (g, block(vm, &d, g, &a[1])?)
        };
        let reflection = a[3].as_native_int()?;
        let job = a[4].as_native_int()? as usize;
        let (params, providers) = descriptions(vm, &a[5..])?;
        let node = dsp(e)?.handles.alloc(vm, e)?;
        write_h(vm, &a[2], node)?;
        let _ = g;
        enqueue(e, vm, a, |_| Ok(Cmd::Create { node, reflection, job, params, providers }))
    });
    on(vm, e, BLOCK, &["Internal_SetFloat"], 7, true, |e, vm, a| {
        let node = node_arg(vm, &a[2])?;
        let (reflection, index, value, length) = (a[3].as_native_int()?, a[4].as_i32()? as u32, a[5].as_f32()?, a[6].as_i32()? as u32);
        enqueue(e, vm, a, |_| Ok(Cmd::SetFloat { node, reflection, index, value, length }))
    });
    on(vm, e, BLOCK, &["Internal_AddFloatKey"], 7, true, |e, vm, a| {
        let node = node_arg(vm, &a[2])?;
        let (reflection, index, clock, value) = (a[3].as_native_int()?, a[4].as_i32()? as u32, a[5].as_i64()? as u64, a[6].as_f32()?);
        not_past(e, vm, &a[0], clock, "key")?;
        enqueue(e, vm, a, |_| Ok(Cmd::Key { node, reflection, index, clock, value, sustain: false }))
    });
    on(vm, e, BLOCK, &["Internal_SustainFloat"], 6, true, |e, vm, a| {
        let node = node_arg(vm, &a[2])?;
        let (reflection, index, clock) = (a[3].as_native_int()?, a[4].as_i32()? as u32, a[5].as_i64()? as u64);
        not_past(e, vm, &a[0], clock, "sustain")?;
        enqueue(e, vm, a, |_| Ok(Cmd::Key { node, reflection, index, clock, value: 0., sustain: true }))
    });
    on(vm, e, BLOCK, &["Internal_UpdateAudioJob"], 6, true, |e, vm, a| {
        let node = node_arg(vm, &a[2])?;
        let (update, update_reflection, reflection) = (a[3].as_native_int()? as usize, a[4].as_native_int()?, a[5].as_native_int()?);
        enqueue(e, vm, a, |_| Ok(Cmd::Update { node, request: None, update, update_reflection, reflection }))
    });
    on(vm, e, BLOCK, &["Internal_CreateUpdateRequest"], 8, true, |e, vm, a| {
        let node = node_arg(vm, &a[2])?;
        let (update, update_reflection, reflection) = (a[5].as_native_int()? as usize, a[6].as_native_int()?, a[7].as_native_int()?);
        let g = graph_key(vm, &*dsp(e)?, &a[0])?;
        let callback = if a[4].is_null() { None } else { Some(vm.root(a[4].as_object()?)?) };
        let request = {
            let mut d = dsp(e)?;
            let r = d.handles.alloc(vm, e)?;
            set_id(vm, r, 0)?;
            d.graphs.get_mut(&g).expect("live graph").requests.insert(r.node, graph::Request { node, callback, update: 0, error: false, fence: 0 });
            r
        };
        write_h(vm, &a[3], request)?;
        enqueue(e, vm, a, |_| Ok(Cmd::Update { node, request: Some(request), update, update_reflection, reflection }))
    });
    on(vm, e, BLOCK, &["Internal_ReleaseDSPNode"], 3, true, |e, vm, a| {
        let node = node_arg(vm, &a[2])?;
        enqueue(e, vm, a, |_| Ok(Cmd::Release(node)))
    });
    on(vm, e, BLOCK, &["Internal_Connect"], 7, true, |e, vm, a| {
        let output = node_arg(vm, &a[2])?;
        let input = read_h(vm, &a[4])?;
        if valid(vm, input)?.is_none() {
            return Err(argument("Invalid Handle"));
        }
        let (output_port, input_port) = (a[3].as_i32()?, a[5].as_i32()?);
        {
            let d = dsp(e)?;
            let g = graph_key(vm, &d, &a[0])?;
            block(vm, &d, g, &a[1])?;
        }
        let connection = dsp(e)?.handles.alloc(vm, e)?;
        write_h(vm, &a[6], connection)?;
        enqueue(e, vm, a, |_| Ok(Cmd::Connect { connection, output, output_port, input, input_port }))
    });
    on(vm, e, BLOCK, &["Internal_Disconnect"], 6, true, |e, vm, a| {
        let output = node_arg(vm, &a[2])?;
        let input = read_h(vm, &a[4])?;
        if valid(vm, input)?.is_none() {
            return Err(argument("Invalid Handle"));
        }
        let (output_port, input_port) = (a[3].as_i32()?, a[5].as_i32()?);
        enqueue(e, vm, a, |_| Ok(Cmd::Disconnect { output, output_port, input, input_port }))
    });
    fn connection_arg(vm: &mut Runtime, v: &Value) -> R<H> {
        let h = read_h(vm, v)?;
        if valid(vm, h)?.is_none() {
            return Err(argument("Invalid Handle"));
        }
        Ok(h)
    }
    on(vm, e, BLOCK, &["Internal_DisconnectByHandle"], 3, true, |e, vm, a| {
        let c = connection_arg(vm, &a[2])?;
        enqueue(e, vm, a, |_| Ok(Cmd::DisconnectHandle(c)))
    });
    on(vm, e, BLOCK, &["Internal_SetAttenuation"], 6, true, |e, vm, a| {
        let connection = connection_arg(vm, &a[2])?;
        let value = attenuation(vm, &a[3], a[4].as_i32()? as u8)?;
        let length = a[5].as_i32()? as u32;
        enqueue(e, vm, a, |_| Ok(Cmd::Attenuation { connection, value, length }))
    });
    on(vm, e, BLOCK, &["Internal_AddAttenuationKey"], 6, true, |e, vm, a| {
        let connection = connection_arg(vm, &a[2])?;
        let clock = a[3].as_i64()? as u64;
        let value = attenuation(vm, &a[4], a[5].as_i32()? as u8)?;
        not_past(e, vm, &a[0], clock, "key")?;
        enqueue(e, vm, a, |_| Ok(Cmd::AttenuationKey { connection, clock, value, sustain: false }))
    });
    on(vm, e, BLOCK, &["Internal_SustainAttenuation"], 4, true, |e, vm, a| {
        let connection = connection_arg(vm, &a[2])?;
        let clock = a[3].as_i64()? as u64;
        not_past(e, vm, &a[0], clock, "sustain")?;
        enqueue(e, vm, a, |_| Ok(Cmd::AttenuationKey { connection, clock, value: [0.; 4], sustain: true }))
    });
    for (name, inlet) in [("Internal_AddInletPort", true), ("Internal_AddOutletPort", false)] {
        on(vm, e, BLOCK, &[name], 5, true, move |e, vm, a| {
            let node = node_arg(vm, &a[2])?;
            let (channels, format) = (a[3].as_i32()?, a[4].as_i32()?);
            enqueue(e, vm, a, |_| Ok(Cmd::Port { node, channels, format, inlet }))
        });
    }
    for (name, insert) in [("Internal_SetSampleProvider", false), ("Internal_InsertSampleProvider", true)] {
        on(vm, e, BLOCK, &[name], 7, true, move |e, vm, a| {
            let node = node_arg(vm, &a[2])?;
            let (item, index, id, destroy) = (a[3].as_i32()?, a[4].as_i32()?, a[5].as_i32()?, a[6].as_i32()? != 0);
            check_provider(e, id)?;
            enqueue(e, vm, a, |_| Ok(Cmd::Provider { node, item, index, id, destroy, insert }))
        });
    }
    on(vm, e, BLOCK, &["Internal_RemoveSampleProvider"], 5, true, |e, vm, a| {
        let node = node_arg(vm, &a[2])?;
        let (item, index) = (a[3].as_i32()?, a[4].as_i32()?);
        enqueue(e, vm, a, |_| Ok(Cmd::RemoveProvider { node, item, index }))
    });
    for (name, complete) in [("Internal_Complete", true), ("Internal_Cancel", false)] {
        on(vm, e, BLOCK, &[name], 2, true, move |e, vm, a| {
            let mut d = dsp(e)?;
            let g = graph_key(vm, &d, &a[0])?;
            let b = block(vm, &d, g, &a[1])?;
            let Dsp { handles, graphs, .. } = &mut *d;
            let graph = graphs.get_mut(&g).expect("live graph");
            let cmds = graph.blocks.remove(&b.node).unwrap_or_default();
            if complete {
                graph.pending.push_back(cmds);
            } else {
                discard_commands(e, vm, handles, cmds)?;
            }
            handles.flush(vm, b)?;
            Ok(None)
        });
    }

    const REQ: &str = "Unity.Audio.DSPNodeUpdateRequestHandleInternal";
    fn request<T>(e: &Engine, vm: &mut Runtime, a: &[Value], f: impl FnOnce(&mut Runtime, &mut graph::Request) -> R<T>) -> R<T> {
        let mut d = dsp(e)?;
        let g = graph_key(vm, &d, &a[0])?;
        let h = read_h(vm, &a[1])?;
        if live_id(vm, h)?.is_none() {
            return Err(argument("Invalid Handle"));
        }
        let r = d.graphs.get_mut(&g).and_then(|gr| gr.requests.get_mut(&h.node)).ok_or_else(|| argument("Invalid Handle"))?;
        f(vm, r)
    }
    on(vm, e, REQ, &["Internal_GetUpdateJobData"], 2, true, |e, vm, a| {
        Ok(Some(Value::NativeInt(request(e, vm, a, |_, r| Ok(r.update))? as isize)))
    });
    on(vm, e, REQ, &["Internal_HasError"], 2, true, |e, vm, a| Ok(math::boolean(request(e, vm, a, |_, r| Ok(r.error))?)));
    on(vm, e, REQ, &["Internal_GetDSPNode"], 3, true, |e, vm, a| {
        let node = request(e, vm, a, |_, r| Ok(r.node))?;
        write_h(vm, &a[2], node)?;
        Ok(None)
    });
    on(vm, e, REQ, &["Internal_GetFence"], 3, true, |e, vm, a| {
        request(e, vm, a, |_, _| Ok(()))?;
        let fence = math::deref(vm, &a[2])?;
        let ty = vm.runtime_type(&fence)?;
        let done = vm.native_value_from_image(&ty, &[0; 16])?;
        math::put(vm, &a[2], done)?;
        Ok(None)
    });
    on(vm, e, REQ, &["Internal_Dispose"], 2, true, |e, vm, a| {
        let h = read_h(vm, &a[1])?;
        let update = request(e, vm, a, |_, r| Ok(r.update))?;
        {
            let mut d = dsp(e)?;
            let g = graph_key(vm, &d, &a[0])?;
            let Dsp { handles, graphs, .. } = &mut *d;
            graphs.get_mut(&g).expect("live graph").requests.remove(&h.node);
            handles.flush(vm, h)?;
        }
        free_memory(e, vm, update)?;
        Ok(None)
    });

    const PROV: &str = "Unity.Audio.DSPSampleProviderInternal";
    fn read_into(e: &Engine, vm: &mut Runtime, id: Option<i32>, buffer: usize, length: i32) -> R<Option<Value>> {
        let Some(id) = id.filter(|&id| super::audio::provider::format(e, id).ok().flatten().is_some()) else {
            return Err(argument("Received invalid AudioSampleProvider id."));
        };
        if buffer == 0 && length != 0 {
            return Err(argument("Sample buffer cannot be null."));
        }
        let n = super::audio::provider::copy_samples(e, vm, id, buffer, length.max(0) as usize)?;
        Ok(Some(Value::I32(n as i32)))
    }
    on(vm, e, PROV, &["Internal_ReadFloatFromSampleProvider"], 3, true, |e, vm, a| {
        let id = dsp(e)?.provider_ptrs.get(&(a[0].as_native_int()? as usize)).copied();
        read_into(e, vm, id, a[1].as_native_int()? as usize, a[2].as_i32()?)
    });
    on(vm, e, PROV, &["Internal_ReadFloatFromSampleProviderById"], 3, true, |e, vm, a| {
        read_into(e, vm, Some(a[0].as_i32()?), a[1].as_native_int()? as usize, a[2].as_i32()?)
    });
    for name in [
        "Internal_ReadUInt8FromSampleProvider",
        "Internal_ReadSInt16FromSampleProvider",
        "Internal_ReadUInt8FromSampleProviderById",
        "Internal_ReadSInt16FromSampleProviderById",
    ] {
        on(vm, e, PROV, &[name], 4, true, |_, _, _| Err(exception("UnityEngine.UnityException", "Not Implemented.")));
    }
    on(vm, e, PROV, &["Internal_GetChannelCount"], 1, true, |e, _, a| {
        let id = dsp(e)?.provider_ptrs.get(&(a[0].as_native_int()? as usize)).copied();
        let ch = id.and_then(|id| super::audio::provider::format(e, id).ok().flatten()).map_or(0, |f| f.0);
        Ok(Some(Value::I32(ch as i32)))
    });
    on(vm, e, PROV, &["Internal_GetSampleRate"], 1, true, |e, _, a| {
        let id = dsp(e)?.provider_ptrs.get(&(a[0].as_native_int()? as usize)).copied();
        let rate = id.and_then(|id| super::audio::provider::format(e, id).ok().flatten()).map_or(0, |f| f.1);
        Ok(Some(Value::I32(rate as i32)))
    });

    on(vm, e, "Unity.Audio.ExecuteContextInternal", &["Internal_PostEvent"], 4, true, |e, vm, a| {
        let node_ptr = a[0].as_native_int()? as usize;
        let hash = a[1].as_i64()?;
        let bytes = payload(vm, &a[2], a[3].as_i32()?.max(0) as usize)?;
        let version = i32::from_le_bytes(vm.read_native(node_ptr + 12, 4)?.try_into().unwrap());
        let mut d = dsp(e)?;
        let g = d.node_graphs.get(&node_ptr).copied().ok_or_else(|| host("ExecuteContext.PostEvent from an unknown DSP node"))?;
        if let Some(graph) = d.graphs.get_mut(&g) {
            graph.events.push_back(Event::Node { node: H { node: node_ptr, version }, hash, bytes });
        }
        Ok(None)
    });
}

#[test]
#[ignore = "UNITY_MODULES_2019 and UNITY_TEST_VERSION for 2019.2–4 or standalone Linux 2020–6000"]
fn managed_2019_dsp_graph_clock_and_buffer() -> anyhow::Result<()> {
    use crysirror_dotnet::clr::value::ManagedByRef;
    let dir = std::path::PathBuf::from(std::env::var("UNITY_MODULES_2019")?);
    let mut vm = Runtime::with_game_config(Default::default());
    for name in ["mscorlib", "UnityEngine.SharedInternalsModule", "UnityEngine.ManagedKernelModule",
                 "UnityEngine.CoreModule", "UnityEngine.AudioModule"] {
        let file = dir.join(format!("{name}.dll"));
        if file.exists() {
            vm.load_assembly(&std::fs::read(file)?)?;
        }
    }
    let module = vm.load_assembly(&std::fs::read(dir.join("UnityEngine.DSPGraphModule.dll"))?)?;
    let version = std::env::var("UNITY_TEST_VERSION")?;
    let e = crate::native::session::empty_engine_for_target(&version, [64, 64],
        if version.starts_with("2019.") { Some(5) } else { Some(24) });
    crate::native::bind::install(&mut vm, &e);
    let ty = e.managed_type(&vm, "Unity.Audio.Handle")?;
    let initial = vm.default_value(&ty)?;
    let handle = vm.box_value(initial, &ty)?.as_object()?;
    let _root = vm.root(handle)?;
    let call = |vm: &mut Runtime, method: &str, args: &[Value]| {
        let mut a = vec![Value::ByRef(ManagedByRef::Boxed(handle))];
        a.extend_from_slice(args);
        vm.invoke_static(module, "Unity.Audio.DSPGraphInternal", method, &a)
    };
    call(&mut vm, "Internal_CreateDSPGraph", &[Value::I32(2), Value::I32(2), Value::I32(32), Value::I32(48000)])?;
    let valid = |vm: &mut Runtime| -> anyhow::Result<bool> {
        let name = if e.since(6000, 3) { "get_ValidAndNotDisposed" } else { "get_Valid" };
        let getter = vm.find_method(ty.assembly, "Unity.Audio.Handle", name, 0)?;
        let result = vm.invoke(getter, &[Value::ByRef(ManagedByRef::Boxed(handle))])?;
        Ok(result == Some(Value::I32(1)))
    };
    assert!(valid(&mut vm)?);
    let clock = |vm: &mut Runtime| call(vm, "Internal_GetDSPClock", &[]);
    assert_eq!(clock(&mut vm)?, Some(Value::I64(0)));
    assert!(call(&mut vm, "Internal_BeginMix", &[Value::I32(8), Value::I32(3)]).is_err());
    assert_eq!(clock(&mut vm)?, Some(Value::I64(0)));
    call(&mut vm, "Internal_BeginMix", &[Value::I32(8), Value::I32(2)])?;
    assert_eq!(clock(&mut vm)?, Some(Value::I64(8)));
    let dst = vm.allocate_domain_storage(80, 16)?;
    vm.write_native(dst, &[0xA5; 80])?;
    let read = |vm: &mut Runtime, n| call(vm, "Internal_ReadMix", &[Value::NativeInt(dst as isize), Value::I32(n)]);
    assert!(read(&mut vm, 9).is_err());
    assert_eq!(vm.read_native(dst, 80)?, [0xA5; 80]);
    read(&mut vm, 8)?;
    assert_eq!(vm.read_native(dst, 64)?, [0; 64]);
    assert_eq!(vm.read_native(dst + 64, 16)?, [0xA5; 16]);
    vm.release_domain_storage(dst)?;
    call(&mut vm, "Internal_DisposeDSPGraph", &[])?;
    assert!(clock(&mut vm).is_err());
    assert!(!valid(&mut vm)?);
    Ok(())
}
