// SPDX-License-Identifier: MPL-2.0
//! RenderTexture objects: descriptor state as serialized-style `m_*`
//! fields (plain accessors are served by the state binder), creation,
//! the temporary pool, color/depth buffer handles and `active`. A render
//! texture owns transparent pixels until a camera renders into it.
use super::{on, props};
use crate::managed::{self, Fields};
use crate::native::{
    Engine, R, Shared,
    gfx::Pixels,
    host,
    math::put,
};
use crysirror_dotnet::clr::{Runtime, Value, value::StructValue};

mod helper;

pub(crate) const CLASS_RENDER_TEXTURE: i32 = 84;
pub(crate) const CLASS_CUSTOM_RENDER_TEXTURE: i32 = 86;

/// RenderTexture and its CustomRenderTexture subclass.
pub(crate) fn is_render_texture(class: i32) -> bool {
    matches!(class, CLASS_RENDER_TEXTURE | CLASS_CUSTOM_RENDER_TEXTURE)
}
const RT: &str = "UnityEngine.RenderTexture";

pub(crate) struct Temporary {
    descriptor: Vec<(&'static str, i64)>,
    released: Option<i32>,
    // A script may return a temporary after ExecuteCommandBuffer but
    // before Submit. The queued command still owns this allocation.
    pending_submit: bool,
}

impl Temporary {
    /// Unity keeps a released texture for reuse during the next frames.
    pub(super) fn release(&mut self, frame: i32) {
        self.released.get_or_insert(frame);
    }
}

/// Gameplay may acquire several targets with identical descriptors at once.
/// Only a returned lease can be reused. Drop cold wrappers and their storage
/// after a few frames, or sooner when inactive buffers fill the cache.
pub(crate) fn prune(e: &Engine, vm: &mut Runtime) -> R<()> {
    const IDLE_BYTES: usize = (crysirror_core::limits::LARGE_ASSET_BYTES / 8) as usize;
    let frame = e.clock()?.frame;
    let mut gfx = e.gfx()?;
    let mut idle: Vec<_> = gfx.temporary_textures.iter().filter_map(|(&id, t)| {
        if t.pending_submit { return None; }
        t.released.map(|released| (released, id, gfx.textures.get(&id).map_or(0, |p| p.rgba.len())))
    }).collect();
    idle.sort_unstable_by_key(|&(released,id,_)| (std::cmp::Reverse(released),id));
    let mut bytes = 0usize;
    let mut removed = Vec::new();
    for (index, (released, id, len)) in idle.into_iter().enumerate() {
        if index >= 8 || bytes.saturating_add(len) > IDLE_BYTES.min(16 << 20) || frame.saturating_sub(released) >= 3 {
            gfx.forget_texture(id);
            removed.push(id);
        } else {
            bytes += len;
        }
    }
    drop(gfx);
    if !removed.is_empty() {
        let mut world = e.world()?;
        for &id in &removed {
            world.forget(vm, id)?;
        }
        world.order.retain(|id| !removed.contains(id));
    }
    Ok(())
}

pub(super) fn finish_submission(e: &Engine, vm: &mut Runtime) -> R<()> {
    let mut any = false;
    for t in e.gfx()?.temporary_textures.values_mut() {
        any |= std::mem::take(&mut t.pending_submit);
    }
    if any { prune(e, vm)?; }
    Ok(())
}

/// Descriptor member → stored field.
fn field_for(member: &str) -> Option<&'static str> {
    let m = member.trim_start_matches('<').split('>').next().unwrap_or(member).trim_start_matches('_');
    Some(match m {
        "width" => "m_Width",
        "height" => "m_Height",
        "msaaSamples" => "m_AntiAliasing",
        "volumeDepth" => "m_VolumeDepth",
        "mipCount" => "m_MipCount",
        "bindMS" => "m_BindTextureMS",
        "colorFormat" => "m_Format",
        "graphicsFormat" => "m_GraphicsFormat",
        "stencilFormat" => "m_StencilFormat",
        "depthBufferBits" => "m_Depth",
        "depthStencilFormat" => "m_DepthStencilFormat",
        "dimension" => "m_Dimension",
        "shadowSamplingMode" => "m_ShadowSamplingMode",
        "vrUsage" => "m_VrUsage",
        "flags" => "m_Flags",
        "memoryless" => "m_MemorylessMode",
        _ => return None,
    })
}

pub(crate) fn has_stencil(e: &Engine, target:i32)->R<bool>{
    let depth=props::get_num(e,target,"m_Depth",0.)? as i32;
    let format=props::get_num(e,target,"m_DepthStencilFormat",legacy_depth_format(depth) as f64)? as i32;
    Ok(super::format_utility::depth_stencil_bits(format).1>0)
}

pub(crate) fn defaults(width: i32, height: i32) -> Fields {
    let mut f = Fields::default();
    for (k, v) in [
        ("m_Width", width),
        ("m_Height", height),
        ("m_AntiAliasing", 1),
        ("m_VolumeDepth", 1),
        ("m_MipCount", -1),
        ("m_Depth", 24),
        ("m_DepthStencilFormat", 92),
        ("m_Dimension", 2),
        ("m_Format", 0),
        ("m_Flags", 2),
    ] {
        f.0.push((k.into(), managed::Value::Int(i64::from(v))));
    }
    f
}

pub(crate) fn ensure_pixels(e: &Engine, id: i32) -> R<()> {
    let (w, h) = {
        let (f, _) = props::component_fields(e, id)?;
        (f.int("m_Width").unwrap_or(1).clamp(1, 8192) as u32, f.int("m_Height").unwrap_or(1).clamp(1, 8192) as u32)
    };
    let mut g = e.gfx()?;
    if g.textures.get(&id).is_some_and(|p| p.width == w && p.height == h) {
        return Ok(());
    }
    g.volumes.remove(&id);
    let len = (w * h * 4) as usize;
    let rgba = g.transparent(len)?;
    let revision = g.revision();
    g.mip_chains.remove(&id);
    g.textures.insert(id, Pixels { width: w, height: h, rgba, revision });
    Ok(())
}

/// A newly constructed or released target allocates its color storage on its
/// first binding. Publish the binding only after allocation succeeds.
pub(super) fn bind_target(e: &Engine, target: Option<i32>) -> R<()> {
    if let Some(id) = target {
        ensure_pixels(e, id)?;
    }
    e.gfx()?.set_active_render_texture(target);
    Ok(())
}

/// Unity renders into the *whole* target texture; Camera.rect and pixelRect
/// only select the viewport for back-buffer rendering.
pub(crate) fn clear_color(e: &Engine, id: i32, color: [f32; 4]) -> R<()> {
    ensure_pixels(e, id)?;
    let rgba = color.map(|v| (v.clamp(0.0, 1.0) * 255.0).round() as u8);
    let clear = super::compute::textures::Level::clear(e,id,color)?;
    let mut g = e.gfx()?;
    let target = g.textures.get(&id).ok_or_else(|| host("missing render texture pixels"))?;
    // A matching display preview can still contain different float or array data.
    if !is_filled(&target.rgba, rgba) {
        let revision = g.revision();
        let target = g.textures.get_mut(&id).ok_or_else(|| host("missing render texture pixels"))?;
        for texel in std::sync::Arc::make_mut(&mut target.rgba).chunks_exact_mut(4) {
            texel.copy_from_slice(&rgba);
        }
        target.revision = revision;
    }
    if let Some(clear) = clear {
        let base = clear.with_preview(&g.textures[&id]);
        g.mip_chains.entry(id).or_default().compute_levels.insert(0,base);
    } else if let Some(chain) = g.mip_chains.get_mut(&id) {
        chain.compute_levels.remove(&0);
    }
    Ok(())
}

fn is_filled(pixels: &[u8], rgba: [u8; 4]) -> bool {
    pixels.as_chunks::<4>().0.iter().all(|texel| *texel == rgba)
}

#[cfg(test)]
#[test]
fn a_target_is_filled_only_when_every_texel_matches() {
    let mut pixels = [7, 8, 9, 255].repeat(33);
    assert!(is_filled(&pixels, [7, 8, 9, 255]));
    assert!(!is_filled(&pixels, [7, 8, 9, 254]));
    pixels[32 * 4 + 1] = 0;
    assert!(!is_filled(&pixels, [7, 8, 9, 255]));
}

fn register(e: &Engine, vm: &mut Runtime, this: &Value) -> R<i32> {
    if let Some(id) = e.world()?.try_id(this) {
        return Ok(id);
    }
    super::material::new_asset(e, vm, this.as_object()?, CLASS_RENDER_TEXTURE, "", defaults(256, 256))
}

pub(super) fn read_descriptor(e: &Engine, vm: &mut Runtime, desc: &Value) -> R<Vec<(&'static str, i64)>> {
    let v = crate::native::math::deref(vm, desc)?;
    let Value::Struct(s) = v else { return Err(host("RenderTextureDescriptor")) };
    let mut out = Vec::new();
    for (f, value) in s.fields.into_iter() {
        let name = vm.assembly(f.assembly)?.field(f.token)?.name.clone();
        if let Some(target) = field_for(&name) {
            let n = match value {
                Value::I32(i) => i64::from(i),
                Value::I64(i) => i,
                _ => continue,
            };
            out.push((target, n));
        }
    }
    // CLR struct fields are keyed by metadata handles, with no iteration
    // order. Equal descriptors must compare equal across separate calls.
    out.sort_unstable_by_key(|(member, _)| *member);
    let _ = e;
    Ok(out)
}

fn write_descriptor(e: &Engine, vm: &mut Runtime, id: i32, out: &Value) -> R<()> {
    let ty = e.managed_type(vm, "UnityEngine.RenderTextureDescriptor")?;
    let mut s = match vm.default_value(&ty)? {
        Value::Struct(s) => *s,
        _ => StructValue::new(ty.clone()),
    };
    let (fields, _) = props::component_fields(e, id)?;
    for f in vm.instance_fields(&ty)? {
        let name = vm.assembly(f.assembly)?.field(f.token)?.name.clone();
        if let Some(src) = field_for(&name)
            && let Some(v) = fields.int(src)
        {
            s.fields.insert(f, Value::I32(v as i32));
        }
    }
    put(vm, out, Value::Struct(Box::new(s)))
}

/// 16 bits have no stencil, more select D24S8 or D32S8.
pub(super) fn legacy_depth_format(bits: i32) -> i32 {
    match bits {
        ..=0 => 0,
        1..=16 => 90,
        17..=24 => 92,
        _ => 94,
    }
}

fn apply(e: &Engine, id: i32, values: &[(&'static str, i64)]) -> R<()> {
    props::update_fields(e, id, |f| {
        for (k, v) in values {
            props::set_field(f, k, managed::Value::Int(*v));
        }
        // Since 2021.2 the depth buffer has a format; its bits follow.
        let has = |name: &str| values.iter().find(|(k, _)| *k == name).map(|(_, v)| *v as i32);
        if let Some(format) = has("m_DepthStencilFormat") {
            props::set_field(f, "m_Depth", managed::Value::Int(super::format_utility::depth_stencil_bits(format).0.into()));
        } else if let Some(bits) = has("m_Depth") {
            props::set_field(f, "m_DepthStencilFormat", managed::Value::Int(legacy_depth_format(bits).into()));
        }
    })
}

pub(super) fn buffer(e: &Engine, vm: &mut Runtime, id: i32, depth: bool, out: &Value) -> R<()> {
    let ty = e.managed_type(vm, "UnityEngine.RenderBuffer")?;
    let mut s = match vm.default_value(&ty)? {
        Value::Struct(s) => *s,
        _ => StructValue::new(ty.clone()),
    };
    for f in vm.instance_fields(&ty)? {
        let name = vm.assembly(f.assembly)?.field(f.token)?.name.clone();
        match name.as_str() {
            "m_RenderTextureInstanceID" => {
                s.fields.insert(f, Value::I32(id));
            }
            "m_BufferPtr" => {
                s.fields.insert(f, Value::NativeInt((id as isize) << 1 | isize::from(depth)));
            }
            _ => {}
        }
    }
    super::entity_ids::fit(vm, &mut s)?;
    put(vm, out, Value::Struct(Box::new(s)))
}

// RenderTextureDescriptor._flags in the 2018.2 CoreModule. The descriptor
// and the individual native property accessors must observe the same bits.
const MIP: i64 = 1;
const AUTO: i64 = 2;
const SRGB: i64 = 4;

fn set_flag(e: &Engine, id: i32, flag: i64, on: bool) -> R<()> {
    props::update_fields(e, id, |f| {
        let flags = f.int("m_Flags").unwrap_or(AUTO);
        let bits = if on { flags | flag } else { flags & !flag };
        props::set_field(f, "m_Flags", managed::Value::Int(bits));
    })?;
    if flag == MIP && !on {
        e.gfx()?.mip_chains.remove(&id);
    }
    Ok(())
}

pub(super) fn mip_count(f: &Fields) -> i32 {
    if f.int("m_Flags").unwrap_or(0) & MIP == 0 { return 1; }
    let size = f.int("m_Width").unwrap_or(1).max(f.int("m_Height").unwrap_or(1));
    let full = size.max(1).ilog2() as i32 + 1;
    match f.int("m_MipCount") {
        Some(n) if n > 0 => n.min(i64::from(full)) as i32,
        _ => full,
    }
}

pub(crate) fn auto_mips(e: &Engine, id: i32) -> R<bool> {
    Ok(is_render_texture(e.world()?.obj(id)?.class)
        && props::get_num(e, id, "m_Flags", 0.)? as i64 & (MIP | AUTO) == MIP | AUTO)
}

pub(super) fn generate_mips(e: &Engine, id: i32) -> R<()> {
    if props::get_num(e,id,"m_Flags",0.)? as i64 & MIP == 0 {
        return Err(host("RenderTexture.GenerateMips requires useMipMap"));
    }
    let mut gfx = e.gfx()?;
    let base = gfx.textures.get(&id).cloned().ok_or_else(|| host("RenderTexture is not created"))?;
    let chain = gfx.mip_chains.entry(id).or_default();
    // The snapshot is shared until the next write. The image sampler
    // materializes only levels actually consumed by subsequent draws.
    chain.base = Some(base);
    chain.published.clear();
    chain.compute_levels.retain(|&level,_| level == 0);
    gfx.texture_updated(id);
    Ok(())
}

pub(super) fn temporary(e: &Engine, vm: &mut Runtime, values: Vec<(&'static str, i64)>) -> R<Option<Value>> {
    let reusable = e.gfx()?.temporary_textures.iter().filter_map(|(&id,t)| {
        (!t.pending_submit && t.descriptor == values && t.released.is_some()).then_some(id)
    }).min();
    if let Some(id) = reusable {
        apply(e, id, &values)?;
        helper::reset_actions(e, id)?;
        e.gfx()?.volumes.remove(&id);
        ensure_pixels(e, id)?;
        if let Some(t) = e.gfx()?.temporary_textures.get_mut(&id) {
            t.released = None;
        }
        return Ok(Some(e.world()?.wrapper(id)?));
    }
    let ty = e.managed_type(vm, RT)?;
    let obj = vm.new_object(&ty)?;
    let id = register(e, vm, &Value::Object(obj))?;
    apply(e, id, &values)?;
    ensure_pixels(e, id)?;
    e.gfx()?.temporary_textures.insert(id, Temporary { descriptor: values, released: None, pending_submit: false });
    e.world()?.obj_mut(id)?.name = "TempBuffer".into();
    Ok(Some(Value::Object(obj)))
}

pub(crate) fn install(vm: &mut Runtime, e: &Shared) {
    helper::install(vm, e);
    on(vm, e, RT, &["Internal_Create", "Internal_CreateRenderTexture"], 1, true, |e, vm, a| {
        register(e, vm, &a[0])?;
        Ok(None)
    });
    for (names, arity, is_static) in [
        (&["Create"][..], 0usize, false),
        (&["INTERNAL_CALL_Create"], 1, true),
    ] {
        on(vm, e, RT, names, arity, is_static, |e, vm, a| {
            let id = register(e, vm, &a[0])?;
            ensure_pixels(e, id)?;
            Ok(Some(Value::I32(1)))
        });
    }
    for (names, arity, is_static) in [(&["IsCreated"][..], 0usize, false), (&["INTERNAL_CALL_IsCreated"], 1, true)] {
        on(vm, e, RT, names, arity, is_static, |e, _, a| {
            let id = e.world()?.id(&a[0])?;
            Ok(Some(Value::I32(i32::from(e.gfx()?.textures.contains_key(&id)))))
        });
    }
    for (names, arity, is_static) in [(&["Release"][..], 0usize, false), (&["INTERNAL_CALL_Release"], 1, true)] {
        on(vm, e, RT, names, arity, is_static, |e, _, a| {
            let id = e.world()?.id(&a[0])?;
            helper::reset_actions(e, id)?;
            let mut g = e.gfx()?;
            g.textures.remove(&id);
            g.volumes.remove(&id);
            g.offscreen_depth.remove(&id);
            g.offscreen_stencil.remove(&id);
            g.mip_chains.remove(&id);
            if g.offscreen_mips.as_ref().is_some_and(|(texture, _)| *texture == id) {
                g.offscreen_mips = None;
            }
            if let Some((_, path)) = g.uploads.remove(&id) {
                g.retired_uploads.insert(path);
            }
            Ok(None)
        });
    }
    for (property, bit) in [("useMipMap", MIP), ("autoGenerateMips", AUTO), ("sRGB", SRGB), ("enableRandomWrite", 16)] {
        on(vm, e, RT, &[&format!("get_{property}")], 0, false, move |e, _, a| {
            let id = e.world()?.id(&a[0])?;
            let flags = props::get_num(e, id, "m_Flags", AUTO as f64)? as i64;
            Ok(Some(Value::I32(i32::from(flags & bit != 0))))
        });
        let setter = if bit == SRGB { "SetSRGBReadWrite".to_owned() } else { format!("set_{property}") };
        on(vm, e, RT, &[&setter], 1, false, move |e, _, a| {
            let id = e.world()?.id(&a[0])?;
            set_flag(e, id, bit, a[1].as_i32()? != 0)?;
            Ok(None)
        });
    }
    on(vm, e, RT, &["Internal_SetSRGBReadWrite"], 2, true, |e, _, a| {
        let id = e.world()?.id(&a[0])?;
        set_flag(e, id, SRGB, a[1].as_i32()? != 0)?;
        Ok(None)
    });
    for (name, arity, is_static) in [("GenerateMips", 0, false), ("INTERNAL_CALL_GenerateMips", 1, true)] {
        on(vm, e, RT, &[name], arity, is_static, |e, _, a| {
            let id = e.world()?.id(&a[0])?;
            generate_mips(e, id)?;
            Ok(None)
        });
    }
    on(vm, e, RT, &["SetGlobalShaderProperty"], 1, false, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        let name = crate::native::text(vm, &a[1])?;
        e.gfx()?.global_textures.insert(name, id);
        Ok(None)
    });
    for (names, arity, is_static) in [
        (&["DiscardContents"][..], 2usize, false),
        (&["INTERNAL_CALL_DiscardContents"], 1, true),
        (&["MarkRestoreExpected", "ResolveAA"], 0, false),
        (&["INTERNAL_CALL_MarkRestoreExpected"], 1, true),
        (&["ResolveAATo"], 1, false),
        (&["Internal_ResolveAntiAliasedSurface"], 1, false),
        (&["ConvertToEquirect"], 2, false),
    ] {
        on(vm, e, RT, names, arity, is_static, |_, _, _| Ok(None));
    }
    for (names, arity, is_static) in [(&["GetDescriptor_Injected"][..], 1usize, false), (&["INTERNAL_CALL_GetDescriptor"], 2, true)] {
        on(vm, e, RT, names, arity, is_static, |e, vm, a| {
            let id = e.world()?.id(&a[0])?;
            write_descriptor(e, vm, id, &a[1])?;
            Ok(None)
        });
    }
    for (names, arity, is_static) in [(&["SetRenderTextureDescriptor_Injected"][..], 1usize, false), (&["INTERNAL_CALL_SetRenderTextureDescriptor"], 2, true)] {
        on(vm, e, RT, names, arity, is_static, |e, vm, a| {
            let id = register(e, vm, &a[0])?;
            let values = read_descriptor(e, vm, &a[1])?;
            apply(e, id, &values)?;
            Ok(None)
        });
    }
    for (names, arity) in [(&["GetTemporary_Internal_Injected"][..], 1usize), (&["INTERNAL_CALL_GetTemporary_Internal"], 1)] {
        on(vm, e, RT, names, arity, true, |e, vm, a| {
            let values = read_descriptor(e, vm, &a[0])?;
            temporary(e, vm, values)
        });
    }
    // Before the descriptor (5.6 and earlier): width, height, depth, then
    // format, read/write mode, sample count and memoryless mode as added.
    for arity in 3..=7 {
        on(vm, e, RT, &["GetTemporary"], arity, true, |e, vm, a| {
            let mut n = [0, 0, 0, 7, 0, 1, 0];
            for (slot, v) in n.iter_mut().zip(a) {
                *slot = v.as_i32()?;
            }
            let [width, height, depth, format, read_write, samples, memoryless] = n.map(i64::from);
            let srgb = if read_write == 1 { 0 } else { SRGB };
            temporary(e, vm, vec![
                ("m_Width", width), ("m_Height", height), ("m_Depth", depth), ("m_Format", format),
                ("m_AntiAliasing", samples.max(1)), ("m_VolumeDepth", 1), ("m_Dimension", 2),
                ("m_MemorylessMode", memoryless), ("m_Flags", AUTO | srgb),
            ])
        });
    }
    // Texel-to-pixel offsets exist only on Direct3D 9; this device has none.
    on(vm, e, RT, &["Internal_GetTexelOffset"], 2, true, |e, vm, a| {
        e.layouts.put_vec2(vm, &a[1], glam::Vec2::ZERO)?;
        Ok(None)
    });
    on(vm, e, RT, &["ReleaseTemporary"], 1, true, |e, vm, a| {
        let Some(id) = e.world()?.try_id(&a[0]) else { return Ok(None) };
        let frame = e.clock()?.frame;
        {
            let mut gfx = e.gfx()?;
            let queued = gfx.srp.has_pending_commands();
            if let Some(t) = gfx.temporary_textures.get_mut(&id) {
                t.release(frame);
                t.pending_submit |= queued;
            }
        }
        prune(e, vm)?;
        Ok(None)
    });
    for (names, depth, arity, is_static) in [
        (&["GetColorBuffer_Injected"][..], false, 1usize, false),
        (&["GetDepthBuffer_Injected"], true, 1, false),
        (&["GetColorBuffer"], false, 1, false),
        (&["GetDepthBuffer"], true, 1, false),
    ] {
        on(vm, e, RT, names, arity, is_static, move |e, vm, a| {
            let id = register(e, vm, &a[0])?;
            if helper::enabled(e) {
                ensure_pixels(e, id)?;
            }
            buffer(e, vm, id, depth, &a[1])?;
            Ok(None)
        });
    }
    for (name, field) in [("Internal_GetWidth", "m_Width"), ("Internal_GetHeight", "m_Height"), ("Internal_GetDimension", "m_Dimension"), ("Internal_GetVRUsage", "m_VrUsage")] {
        on(vm, e, RT, &[name], 1, true, move |e, _, a| {
            let id = e.world()?.id(&a[0])?;
            Ok(Some(Value::I32(props::get_num(e, id, field, 0.0)? as i32)))
        });
    }
    for (name, field) in [("Internal_SetWidth", "m_Width"), ("Internal_SetHeight", "m_Height"), ("Internal_SetDimension", "m_Dimension"), ("Internal_SetVRUsage", "m_VrUsage")] {
        on(vm, e, RT, &[name], 2, true, move |e, vm, a| {
            let id = register(e, vm, &a[0])?;
            let v = a[1].as_i32()?;
            apply(e, id, &[(field, i64::from(v))])?;
            Ok(None)
        });
    }
    on(vm, e, RT, &["GetIsPowerOfTwo", "get_isPowerOfTwo"], 0, false, |e, _, a| {
        let id = e.world()?.id(&a[0])?;
        let (w, h) = (props::get_num(e, id, "m_Width", 1.0)? as u32, props::get_num(e, id, "m_Height", 1.0)? as u32);
        Ok(Some(Value::I32(i32::from(w.is_power_of_two() && h.is_power_of_two()))))
    });
    on(vm, e, RT, &["SupportsStencil"], 1, true, |_, _, _| Ok(Some(Value::I32(1))));
    on(vm, e, RT, &["GetNativeDepthBufferPtr"], 0, false, |_, _, _| Ok(Some(Value::NativeInt(0))));
    on(vm, e, RT, &["INTERNAL_CALL_GetNativeDepthBufferPtr"], 2, true, |_, vm, a| {
        put(vm, &a[1], Value::NativeInt(0))?;
        Ok(None)
    });
    on(vm, e, RT, &["GetActiveVRUsage"], 0, false, |_, _, _| Ok(Some(Value::I32(0))));
    on(vm, e, RT, &["get_active", "GetActive"], 0, true, |e, _, _| {
        let id = e.gfx()?.active_render_texture;
        Ok(Some(e.world()?.wrapper_opt(id)))
    });
    on(vm, e, RT, &["set_active", "SetActive"], 1, true, |e, _, a| {
        let id = e.world()?.try_id(&a[0]);
        bind_target(e, id)?;
        Ok(None)
    });
    const TX: &str = "UnityEngine.Texture";
    on(vm, e, TX, &["INTERNAL_CALL_GetNativeTexturePtr"], 2, true, |e, vm, a| {
        put(vm, &a[1], super::material::pages::handle(e,&a[0])?)?;
        Ok(None)
    });
    on(vm, e, TX, &["Internal_GetActiveTextureColorSpace"], 0, false, |_, _, _| Ok(Some(Value::I32(0))));
    on(vm, e, TX, &["SetStreamingTextureMaterialDebugProperties"], 0, true, |_, _, _| Ok(None));
}
