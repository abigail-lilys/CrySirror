// SPDX-License-Identifier: MPL-2.0
//! `AsyncGPUReadback` of textures and CPU-backed compute buffers.
//!
//! A request copies the texture's published mip pixels (Unity's
//! bottom-up row order) in the requested region and destination format,
//! and completes at the start of the next frame, when its completion
//! callback runs; `WaitForCompletion` and `WaitAllRequests` complete
//! immediately. Data stays readable through the frame after completion.
//! Requests for absent levels, for formats without an uncompressed encoding, or for
//! textures without pixels report `hasError`. Compute uploads are readable
//! without executing GPU kernels. A NativeArray destination must stay alive
//! in the same CLR or guest allocation generation until completion.
use super::{material, on};
use crate::native::bind::extras::{get_field, put_fields};
use crate::native::math::boolean;
use crate::native::{Engine, R, Shared, host};
use crysirror_dotnet::clr::heap::RootedObject;
use crysirror_dotnet::clr::runtime::NativeBufferBorrow;
use crysirror_dotnet::clr::{Runtime, Value};
use std::collections::BTreeMap;
use std::sync::Arc;

mod command;
pub(super) use command::Recorded;

#[derive(Clone, Copy)]
enum Lease {
    Clr(NativeBufferBorrow),
    #[cfg(feature = "il2cpp-guest")]
    Guest(u64),
}
#[derive(Clone, Copy)]
struct Destination {
    addr: usize,
    capacity: usize,
    generation: Lease,
}
impl Destination {
    fn read(e: &Engine, vm: &mut Runtime, value: &Value) -> R<Option<Self>> {
        if matches!(value, Value::Null | Value::NativeInt(0)) {
            return Ok(None);
        }
        // The wrapper's descriptor can be stack-local. Never retain its address.
        let bytes = super::player_buffer::read(e, vm, value.as_native_int()? as usize, 16)?;
        let addr = usize::try_from(u64::from_le_bytes(bytes[..8].try_into().unwrap()))
            .map_err(|_| host("invalid readback address"))?;
        let capacity = usize::try_from(i64::from_le_bytes(bytes[8..].try_into().unwrap()))
            .map_err(|_| host("invalid NativeArray length"))?;
        #[cfg(feature = "il2cpp-guest")]
        if let Some(generation) = crate::player_il2cpp::guest_buffer_serial(e, addr, capacity)? {
            return Ok(Some(Self {
                addr,
                capacity,
                generation: Lease::Guest(generation),
            }));
        }
        Ok(Some(Self {
            addr,
            capacity,
            generation: Lease::Clr(vm.borrow_native_buffer(addr, capacity)?),
        }))
    }
    fn live(self, _e: &Engine, vm: &Runtime) -> bool {
        match self.generation {
            Lease::Clr(g) => vm.borrow_native_buffer(self.addr, self.capacity).ok() == Some(g),
            #[cfg(feature = "il2cpp-guest")]
            Lease::Guest(g) => {
                crate::player_il2cpp::guest_buffer_serial(_e, self.addr, self.capacity).ok()
                    == Some(Some(g))
            }
        }
    }
}

struct Request {
    /// Immutable staging image owned by the session until retirement.
    base: Option<usize>,
    #[cfg(feature = "il2cpp-guest")]
    guest_copy: Option<super::player_buffer::Buffer>,
    force_update: bool,
    layer_size: usize,
    dimensions: [i32; 3],
    destination: Option<Destination>,
    error: bool,
    completed: Option<i32>,
    callback: Option<Arc<RootedObject>>,
}

#[derive(Default)]
pub(crate) struct Requests {
    live: BTreeMap<isize, Request>,
    next: isize,
}

fn requests(e: &Engine) -> R<std::sync::MutexGuard<'_, Requests>> {
    e.readbacks.lock().map_err(|_| host("readback lock"))
}

fn handle(vm: &Runtime, v: &Value) -> R<isize> {
    get_field(vm, v, "m_Ptr")?.as_native_int()
}

fn put_request(vm: &mut Runtime, out: &Value, h: isize) -> R<()> {
    put_fields(
        vm,
        out,
        &[("m_Ptr", Value::NativeInt(h)), ("m_Version", Value::I32(1))],
    )
}

/// The texture's format as a TextureFormat id (GraphicsFormat mapped).
fn source_format(e: &Engine, id: i32) -> R<i32> {
    let (f, _) = material::asset_fields(e, id)?;
    if let Some(t) = f.int("m_TextureFormat") {
        return Ok(t as i32);
    }
    match f.int("m_GraphicsFormat").or_else(|| f.int("m_ColorFormat")) {
        Some(g) => super::graphics_format::texture_id(g as i32),
        None => Ok(4),
    }
}

/// Bytes of the region in `format`, bottom-up rows; None on error.
pub(crate) fn capture(
    e: &Engine,
    id: i32,
    mip: i32,
    region: Option<[i32; 6]>,
    format: Option<i32>,
) -> R<Option<(Vec<Vec<u8>>, [i32; 3])>> {
    let id = super::material::pages::resolve(e, id)?;
    if let Some(level) = super::compute::textures::stored(e, id, mip)? {
        return level.capture(region, format);
    }
    let volume = e.gfx()?.volumes.get(&id).map(|v| v.published_level(mip));
    if let Some(level) = volume {
        let Some(([w, h, d], data)) = level else {
            return Ok(None);
        };
        let [x, rw, y, rh, z, depth] = region.unwrap_or([0, w as i32, 0, h as i32, 0, d as i32]);
        if [(x, rw, w), (y, rh, h), (z, depth, d)]
            .iter()
            .any(|&(a, n, dim)| a < 0 || n <= 0 || a as usize + n as usize > dim)
        {
            return Ok(None);
        }
        let fmt = match format {
            Some(f) => f,
            None => source_format(e, id)?,
        };
        let mut layers = Vec::new();
        for layer in z..z + depth {
            let mut bytes = Vec::new();
            for row in y..y + rh {
                let start = (layer as usize * h + row as usize) * w + x as usize;
                bytes.extend_from_slice(data[start..start + rw as usize].as_flattened());
            }
            layers.push(super::material::textures::encode_texels(&bytes, fmt)?);
        }
        return Ok(Some((layers, [rw, rh, depth])));
    }
    // Texture2D.SetPixels modifies only the CPU copy until Apply. Never
    // expose those edits to a GPU request, including deferred commands.
    let p = if mip == 0 {
        let Some(p) = material::pixels(e, id)? else {
            return Ok(None);
        };
        p
    } else {
        if mip < 0 || mip >= material::mips::count(e, id)? {
            return Ok(None);
        }
        material::mips::published(e, id, mip)?
    };
    let (w, h) = (p.width as i32, p.height as i32);
    let [x, rw, y, rh, z, depth] = region.unwrap_or([0, w, 0, h, 0, 1]);
    if x < 0 || y < 0 || rw <= 0 || rh <= 0 || rw > w - x || rh > h - y || z != 0 || depth != 1 {
        return Ok(None);
    }
    let bottom_up = super::material::textures::flip_rows(&p.rgba, p.width, p.height);
    let mut block = Vec::with_capacity((rw * rh * 4) as usize);
    for row in y..y + rh {
        let start = ((row * w + x) * 4) as usize;
        block.extend_from_slice(&bottom_up[start..start + (rw * 4) as usize]);
    }
    let format = match format {
        Some(f) => f,
        None => source_format(e, id)?,
    };
    match super::material::textures::encode_texels(&block, format) {
        Ok(bytes) => Ok(Some((vec![bytes], [rw, rh, depth]))),
        Err(_) => Ok(None),
    }
}

enum Source {
    Buffer(usize, usize),
    Texture(Vec<Vec<u8>>, [i32; 3]),
}

fn stage(vm: &mut Runtime, source: Option<Source>, destination: Option<Destination>) -> R<Request> {
    let mut r = Request {
        base: None,
        #[cfg(feature = "il2cpp-guest")]
        guest_copy: None,
        force_update: false,
        layer_size: 0,
        dimensions: [0; 3],
        destination: None,
        error: true,
        completed: None,
        callback: None,
    };
    let Some(source) = source else { return Ok(r) };
    let (layer_size, dims) = match &source {
        Source::Buffer(_, len) => (*len, [*len as i32, 1, 1]),
        Source::Texture(layers, dims) => {
            let Some(first) = layers.first() else {
                return Ok(r);
            };
            if layers.len() != dims[2] as usize || layers.iter().any(|l| l.len() != first.len()) {
                return Err(host("readback layer layout mismatch"));
            }
            (first.len(), *dims)
        }
    };
    let size = layer_size
        .checked_mul(dims[2] as usize)
        .filter(|n| *n > 0 && *n <= i32::MAX as usize)
        .ok_or_else(|| host("readback size out of range"))?;
    if destination.is_some_and(|d| d.capacity < size) {
        return Ok(r);
    }
    r.destination = destination;
    let base = vm.allocate_domain_storage(size, 16)?;
    let written = match source {
        Source::Buffer(src, len) => vm.move_guest_memory(base, src, len),
        Source::Texture(layers, _) => layers
            .iter()
            .enumerate()
            .try_for_each(|(i, l)| vm.write_native(base + i * layer_size, l)),
    };
    if let Err(err) = written {
        vm.release_domain_storage(base)?;
        return Err(err);
    }
    r.base = Some(base);
    r.layer_size = layer_size;
    r.dimensions = dims;
    r.error = false;
    Ok(r)
}

fn submit(
    e: &Engine,
    vm: &mut Runtime,
    a: &[Value],
    src: Option<Source>,
    into: bool,
) -> R<Option<Value>> {
    let mut q = requests(e)?;
    let h = q
        .next
        .checked_add(1)
        .ok_or_else(|| host("readback handle overflow"))?;
    let into = into && !matches!(a[a.len() - 2], Value::Null | Value::NativeInt(0));
    let destination = if into {
        Destination::read(e, vm, &a[a.len() - 2])?
    } else {
        None
    };
    let r = stage(vm, src, destination)?;
    if let Err(err) = put_request(vm, &a[a.len() - 1], h) {
        if let Some(base) = r.base {
            vm.release_domain_storage(base)?;
        }
        return Err(err);
    }
    q.next = h;
    q.live.insert(h, r);
    Ok(None)
}

fn types(e: &Engine) -> (&'static str, &'static str) {
    if e.unity_version.starts_with("2018.1.") {
        (
            "UnityEngine.Experimental.Rendering.AsyncGPUReadback",
            "UnityEngine.Experimental.Rendering.AsyncGPUReadbackRequest",
        )
    } else {
        (
            "UnityEngine.Rendering.AsyncGPUReadback",
            "UnityEngine.Rendering.AsyncGPUReadbackRequest",
        )
    }
}

impl Request {
    fn publish(&mut self, e: &Engine, vm: &mut Runtime, frame: i32) -> R<()> {
        if let (Some(base), Some(dst)) = (self.base, &self.destination) {
            let size = self.layer_size * self.dimensions[2] as usize;
            if dst.live(e, vm) {
                match dst.generation {
                    Lease::Clr(_) => vm.move_guest_memory(dst.addr, base, size)?,
                    #[cfg(feature = "il2cpp-guest")]
                    Lease::Guest(_) => {
                        let data = vm.read_native(base, size)?;
                        crate::player_il2cpp::guest_memory(e, |m| m.write(dst.addr as u64, &data))?
                            .ok_or_else(|| host("readback destination without player"))?;
                    }
                }
            } else {
                self.error = true;
            }
        }
        self.completed = Some(frame);
        Ok(())
    }

    fn address(&mut self, e: &Engine, vm: &mut Runtime, layer: i32) -> R<usize> {
        if self.completed.is_none() || self.error || !(0..self.dimensions[2]).contains(&layer) {
            return Err(host("AsyncGPUReadbackRequest data is not available"));
        }
        let base = if let Some(dst) = &self.destination {
            if !dst.live(e, vm) {
                return Err(host("expired readback destination"));
            }
            dst.addr
        } else {
            let base = self.base.ok_or_else(|| host("readback data missing"))?;
            // NativeArray returned by IL2CPP GetData is dereferenced by x64
            // code. Publish a single stable allocation in that address space.
            #[cfg(feature = "il2cpp-guest")]
            if crate::player_il2cpp::guest_memory(e, |_| Ok(()))?.is_some() {
                if self.guest_copy.is_none() {
                    let bytes =
                        vm.read_native(base, self.layer_size * self.dimensions[2] as usize)?;
                    self.guest_copy = Some(super::player_buffer::Buffer::copy(e, vm, &bytes)?);
                }
                return Ok(
                    self.guest_copy.as_ref().unwrap().address() + self.layer_size * layer as usize
                );
            }
            base
        };
        Ok(base + self.layer_size * layer as usize)
    }
}

/// Complete pending requests (callbacks run in submission order) and
/// release requests completed before the previous frame.
fn complete(e: &Engine, vm: &mut Runtime, only: Option<isize>) -> R<()> {
    let frame = e.clock()?.frame;
    let callbacks = {
        let mut q = requests(e)?;
        let mut out = Vec::new();
        for (&h, r) in q.live.iter_mut() {
            if r.completed.is_some() || only.is_some_and(|o| o != h) {
                continue;
            }
            r.publish(e, vm, frame)?;
            if let Some(cb) = r.callback.take() {
                out.push((h, cb));
            }
        }
        out
    };
    for (h, root) in callbacks {
        let cb = Value::Object(root.object());
        let ty = e.managed_type(vm, types(e).1)?;
        let Value::Struct(mut req) = vm.default_value(&ty)? else {
            return Err(host("AsyncGPUReadbackRequest layout"));
        };
        let fields: Vec<_> = req.fields.iter().map(|(f, _)| f.clone()).collect();
        for f in fields {
            match vm.assembly(f.assembly)?.field(f.token)?.name.as_str() {
                "m_Ptr" => {
                    req.fields.insert(f, Value::NativeInt(h));
                }
                "m_Version" => {
                    req.fields.insert(f, Value::I32(1));
                }
                _ => {}
            }
        }
        let request = Value::Struct(req);
        crate::native::lifecycle::guarded(e, vm, "AsyncGPUReadback callback", |vm| {
            #[cfg(feature = "il2cpp-guest")]
            if crate::player_il2cpp::invoke_value_action(e, vm, &cb, &ty, &request)? {
                return Ok(None);
            }
            vm.call_delegate(cb.as_object()?, &[request])
        })?;
    }
    Ok(())
}

/// Frame start: complete last frame's requests; free expired data.
pub(crate) fn frame(e: &Engine, vm: &mut Runtime) -> R<()> {
    if requests(e)?.live.is_empty() {
        return Ok(());
    }
    let frame = e.clock()?.frame;
    let mut q = requests(e)?;
    let expired: Vec<_> = q
        .live
        .iter()
        .filter(|(_, r)| r.completed.is_some_and(|c| frame.saturating_sub(c) > 1))
        .map(|(&h, _)| h)
        .collect();
    for h in expired {
        let Some(r) = q.live.remove(&h) else { continue };
        #[cfg(feature = "il2cpp-guest")]
        if let Some(b) = r.guest_copy {
            b.release(e, vm)?;
        }
        if let Some(base) = r.base {
            vm.release_domain_storage(base)?;
        }
    }
    drop(q);
    complete(e, vm, None)
}

pub(crate) fn install(vm: &mut Runtime, e: &Shared) {
    let (api, request) = types(e);
    for (name, arity, slice, into) in [
        ("Request_Internal_ComputeBuffer_1_Injected", 2, false, false),
        ("Request_Internal_ComputeBuffer_2_Injected", 4, true, false),
        ("Request_Internal_ComputeBuffer_3_Injected", 3, false, true),
        ("Request_Internal_ComputeBuffer_4_Injected", 5, true, true),
        // Since 2020.1 every form carries a destination, null without one.
        ("Request_Internal_ComputeBuffer_1_Injected", 3, false, true),
        ("Request_Internal_ComputeBuffer_2_Injected", 5, true, true),
        ("Request_Internal_GraphicsBuffer_1_Injected", 3, false, true),
        ("Request_Internal_GraphicsBuffer_2_Injected", 5, true, true),
    ] {
        on(vm, e, api, &[name], arity, true, move |e, vm, a| {
            let slice = if slice {
                Some((a[1].as_i32()?, a[2].as_i32()?))
            } else {
                None
            };
            let src = super::compute::readback_range(e, vm, &a[0], slice)?
                .map(|(base, size)| Source::Buffer(base, size));
            submit(e, vm, a, src, into)
        });
    }
    for (name, arity, region, convert, into) in [
        (
            "Request_Internal_Texture_1_Injected",
            3,
            false,
            false,
            false,
        ),
        ("Request_Internal_Texture_2_Injected", 4, false, true, false),
        ("Request_Internal_Texture_3_Injected", 9, true, false, false),
        ("Request_Internal_Texture_4_Injected", 10, true, true, false),
        ("Request_Internal_Texture_5_Injected", 4, false, false, true),
        ("Request_Internal_Texture_6_Injected", 5, false, true, true),
        ("Request_Internal_Texture_7_Injected", 11, true, true, true),
        ("Request_Internal_Texture_1_Injected", 4, false, false, true),
        ("Request_Internal_Texture_2_Injected", 5, false, true, true),
        ("Request_Internal_Texture_3_Injected", 10, true, false, true),
        ("Request_Internal_Texture_4_Injected", 11, true, true, true),
    ] {
        on(vm, e, api, &[name], arity, true, move |e, vm, a| {
            let id = e.world()?.id(&a[0])?;
            let rect = if region {
                Some([
                    a[2].as_i32()?,
                    a[3].as_i32()?,
                    a[4].as_i32()?,
                    a[5].as_i32()?,
                    a[6].as_i32()?,
                    a[7].as_i32()?,
                ])
            } else {
                None
            };
            let format = if convert {
                let f = a[if region { 8 } else { 2 }].as_i32()?;
                if super::generated_wrappers::release(&e.unity_version) >= 2019 {
                    let Ok(mapped) = super::graphics_format::texture_id(f) else {
                        return submit(e, vm, a, None, into);
                    };
                    Some(mapped)
                } else {
                    Some(f)
                }
            } else {
                None
            };
            let src =
                capture(e, id, a[1].as_i32()?, rect, format)?.map(|(l, d)| Source::Texture(l, d));
            submit(e, vm, a, src, into)
        });
    }
    // Player builds poll every frame. The update flag belongs to the request.
    on(
        vm,
        e,
        request,
        &["GetForcePlayerLoopUpdate_Injected"],
        1,
        true,
        |e, vm, a| {
            let h = handle(vm, &a[0])?;
            Ok(boolean(
                requests(e)?.live.get(&h).is_some_and(|r| r.force_update),
            ))
        },
    );
    on(
        vm,
        e,
        request,
        &["SetForcePlayerLoopUpdate_Injected"],
        2,
        true,
        |e, vm, a| {
            let h = handle(vm, &a[0])?;
            if let Some(r) = requests(e)?.live.get_mut(&h) {
                r.force_update = crate::native::math::bool_arg(&a[1])?;
            }
            Ok(None)
        },
    );
    on(vm, e, api, &["WaitAllRequests"], 0, true, |e, vm, _| {
        complete(e, vm, None)?;
        Ok(None)
    });

    on(vm, e, request, &["IsDone_Injected"], 1, true, |e, vm, a| {
        let h = handle(vm, &a[0])?;
        Ok(boolean(
            requests(e)?
                .live
                .get(&h)
                .is_none_or(|r| r.completed.is_some()),
        ))
    });
    on(
        vm,
        e,
        request,
        &["HasError_Injected"],
        1,
        true,
        |e, vm, a| {
            let h = handle(vm, &a[0])?;
            Ok(boolean(requests(e)?.live.get(&h).is_none_or(|r| r.error)))
        },
    );
    on(
        vm,
        e,
        request,
        &["WaitForCompletion_Injected", "Update_Injected"],
        1,
        true,
        |e, vm, a| {
            let h = handle(vm, &a[0])?;
            complete(e, vm, Some(h))?;
            Ok(None)
        },
    );
    for (name, field) in [
        ("GetWidth_Injected", 0usize),
        ("GetHeight_Injected", 1),
        ("GetDepth_Injected", 2),
        ("GetLayerCount_Injected", 3),
        ("GetLayerDataSize_Injected", 4),
    ] {
        on(vm, e, request, &[name], 1, true, move |e, vm, a| {
            let h = handle(vm, &a[0])?;
            let q = requests(e)?;
            let Some(r) = q.live.get(&h) else {
                return Ok(Some(Value::I32(0)));
            };
            Ok(Some(Value::I32(match field {
                0..=2 => r.dimensions[field],
                3 => r.dimensions[2],
                _ => r.layer_size as i32,
            })))
        });
    }
    on(
        vm,
        e,
        request,
        &["SetScriptingCallback_Injected"],
        2,
        true,
        |e, vm, a| {
            let h = handle(vm, &a[0])?;
            let cb = match &a[1] {
                Value::Object(o) => Some(Arc::new(vm.root(*o)?)),
                _ => None,
            };
            if let Some(r) = requests(e)?.live.get_mut(&h) {
                r.callback = cb;
            }
            Ok(None)
        },
    );
    on(
        vm,
        e,
        request,
        &["GetDataRaw_Injected"],
        2,
        true,
        |e, vm, a| {
            let h = handle(vm, &a[0])?;
            let layer = a[1].as_i32()?;
            let mut q = requests(e)?;
            let r = q
                .live
                .get_mut(&h)
                .ok_or_else(|| host("expired AsyncGPUReadbackRequest"))?;
            Ok(Some(Value::NativeInt(r.address(e, vm, layer)? as isize)))
        },
    );
}

#[cfg(test)]
mod tests;

#[test]
#[ignore = "UNITY_FRAMEWORK_DIR and UNITY_FRAMEWORK_VERSION, Mono 2020.3–2023.2 player"]
fn original_volume_external_storage_readback() -> anyhow::Result<()> {
    const OWNER: &str = "UnityEngine.Texture3D";
    let dir = std::path::PathBuf::from(std::env::var("UNITY_FRAMEWORK_DIR")?);
    let mut vm = Runtime::with_game_config(Default::default());
    let core = vm.load_assembly(&std::fs::read(dir.join("UnityEngine.CoreModule.dll"))?)?;
    let e = crate::native::session::empty_engine(&std::env::var("UNITY_FRAMEWORK_VERSION")?, [64, 64]);
    crate::native::bind::install(&mut vm, &e);
    let ty = e.managed_type(&vm, OWNER)?;
    let make = |vm: &mut Runtime, depth: i32, token: Value| -> anyhow::Result<Value> {
        let obj = Value::Object(vm.new_object(&ty)?);
        let fmt = super::graphics_format::graphics(4, false)?;
        let mut args = vec![obj.clone(), Value::I32(2), Value::I32(2), Value::I32(depth),
                            Value::I32(2), Value::I32(fmt)];
        if e.since(2021, 1) {
            args.push(Value::I32(0));
        }
        args.extend([Value::I32(1), token]);
        assert_eq!(vm.invoke_static(core, OWNER, "Internal_CreateImpl", &args)?, Some(Value::I32(1)));
        Ok(obj)
    };
    let left = make(&mut vm, 2, Value::NativeInt(0))?;
    let right = make(&mut vm, 2, Value::NativeInt(0))?;
    let wrong = make(&mut vm, 1, Value::NativeInt(0))?;
    let token = |obj| material::pages::handle(&e, obj);
    let dest = make(&mut vm, 2, token(&left)?)?;
    let id = e.world()?.id(&dest)?;
    let map = vm.find_method(core, OWNER, "GetImageDataPointer", 0)?;
    let apply = vm.find_method(core, OWNER, "ApplyImpl", 2)?;
    let switch = vm.find_method(core, OWNER, "UpdateExternalTexture", 1)?;
    for (index, source) in [&left, &right].into_iter().enumerate() {
        if index != 0 {
            vm.invoke(switch.clone(), &[dest.clone(), token(source)?])?;
        }
        assert_eq!(token(&dest)?, token(source)?);
        let address = vm.invoke(map.clone(), &[dest.clone()])?.unwrap().as_native_int()? as usize;
        let color = [19 + index as u8, 32, 120, 255];
        vm.write_native(address, &color.repeat(8))?;
        vm.invoke(apply.clone(), &[dest.clone(), Value::I32(1), Value::I32(0)])?;
        assert!(vm.read_native(address, 1).is_err());
        let (bytes, dims) = capture(&e, id, 1, None, None)?.unwrap();
        assert_eq!(dims, [1, 1, 1]);
        assert_eq!(bytes, [color]);
        assert!(vm.invoke(switch.clone(), &[dest.clone(), token(&wrong)?]).is_err());
        assert_eq!(token(&dest)?, token(source)?);
    }
    let left_id = e.world()?.id(&left)?;
    assert_eq!(capture(&e, left_id, 1, None, None)?.unwrap().0[0], [19, 32, 120, 255]);
    Ok(())
}
