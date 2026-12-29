// SPDX-License-Identifier: MPL-2.0
//! Internal calls of the shipped UnityEngine assemblies. Each binding is
//! registered by owner, name and arity, so the 2017.4 (`INTERNAL_get_x`),
//! 2018.2 and 2019.4 (`get_x_Injected`) spellings share one implementation.
pub(crate) mod animation;
mod binding_spans;
mod string_marshalling;
mod sprite_masks;
pub(crate) mod coreclr7;
mod hierarchy;
pub(crate) mod assets;
pub(crate) mod audio;
pub(crate) mod auto;
pub(crate) mod camera;
pub(crate) mod commandbuffer;
mod early_wrappers;
mod entity_ids;
mod baselib_sync;
mod baselib_time;
mod rational_time;
mod unity6;
mod transform_handle;
mod renamed6000;
mod late6000;
mod text_edit;
#[cfg(all(test, feature = "il2cpp-guest"))]
mod textcore_guest;
pub(crate) mod late_misc;
#[cfg(test)]
mod early_objects_tests;
#[cfg(test)]
pub(crate) mod inventory;
#[cfg(test)]
mod probe_tests;
#[cfg(test)]
mod pre7_api_tests;
mod framework18;
pub(crate) mod generated_wrappers;
mod historical_calls;
mod historical_names;
mod modern_calls;
mod release2020;
mod late2022;
mod virtual_texturing;
mod leaves2022;
mod release2022;
mod release2023;
pub(crate) mod native_forms;
mod tiers;
pub(crate) mod indirect;
pub(crate) mod sprite_data;
pub(crate) mod sprite_shape;
pub(crate) mod core;
pub(crate) mod graphics;
pub(crate) mod graphics_format;
pub(crate) mod graphics_state_collection;
pub(crate) mod imgui;
pub(crate) mod jobs;
pub(crate) mod collections;
pub(crate) mod instrument;
mod managed_utf16;
pub(crate) mod json;
mod defaults;
pub(crate) mod material;
pub(crate) mod substance;
pub(crate) mod mesh;
pub(crate) mod msgpack;
pub(crate) mod particles;
pub(crate) mod nav_settings;
pub(crate) mod capture;
pub(crate) mod splash;
/// 2019 moved the SRP context into Rendering and split the video
/// playback ABI from MovieTexture. The minor still decides the overloads.
fn is_2019(version: &str) -> bool {
    matches!(version.rsplit_once('.').map(|pair| pair.0), Some("2019.1" | "2019.2" | "2019.3" | "2019.4"))
}

pub(crate) mod srp;
mod contacts;
pub(crate) mod physics;
pub(crate) mod playerloop;
pub(crate) mod probes;
pub(crate) mod props;
pub(crate) mod quality;
pub(crate) mod format_utility;
pub(crate) mod tilemap;
pub(crate) mod renderer;
pub(crate) mod rendertexture;
pub(crate) mod runtime;
pub(crate) mod scenes;
pub(crate) mod text;
pub(crate) mod ui;
pub(crate) mod values;
mod player_buffer;
pub(crate) mod web;
mod unet;
pub(crate) mod legacy_network;
pub(crate) mod caching;
pub(crate) mod player_stubs;
pub(crate) mod xr;
pub(crate) mod analytics;
pub(crate) mod misc_core;
pub(crate) mod core_rest;
pub(crate) mod font_engine;
mod diagnostic_switch;
pub(crate) mod managed_references;
pub(crate) mod object_dispatcher;
mod accessibility_nodes;
mod visual_manager;
pub(crate) mod runtime_services;
pub(crate) mod device_settings;
mod ray_tracing;
pub(crate) mod batch_renderer_group;
pub(crate) mod uir;
pub(crate) mod dsp;
pub(crate) mod devices;
pub(crate) mod readback;
pub(crate) mod tasks;
pub(crate) mod sh;
pub(crate) mod light_probes;
pub(crate) mod shader_keywords;
pub(crate) mod shader_variants;
pub(crate) mod sorting;
pub(crate) mod components_extra;
pub(crate) mod win32;
pub(crate) mod steam;
pub(crate) mod binary_formatter;
pub(crate) mod extras;
pub(crate) mod legacy_gui;
pub(crate) mod vfx;
pub(crate) mod playables;
pub(crate) mod video;
pub(crate) mod terrain;
pub(crate) mod physics2d;
pub(crate) mod lines;
pub(crate) mod culling;
pub(crate) mod cloth;
pub(crate) mod compute;
pub(crate) mod custom_render_texture;
pub(crate) mod yoga;

use super::{Engine, R, Shared};
use crysirror_dotnet::clr::{
    Runtime, Value,
    metadata::{MethodDef, TypeSig},
};
use std::sync::Arc;

pub(super) type BindFn = Arc<dyn Fn(&Engine, &mut Runtime, &[Value]) -> R<Option<Value>> + Send + Sync>;

pub(in crate::native::bind) fn matches_static_icall(method: &MethodDef, params: &[TypeSig], ret: &TypeSig) -> bool {
    const STATIC: u16 = 0x10;
    const ABSTRACT_OR_PINVOKE: u16 = 0x0400 | 0x2000;
    const INTERNAL_CALL: u16 = 0x1000;
    let sig = &method.signature;
    method.body.is_none()
        && method.flags & (STATIC | ABSTRACT_OR_PINVOKE) == STATIC
        && method.impl_flags == INTERNAL_CALL
        && !sig.has_this
        && !sig.explicit_this
        && sig.generic_arity == 0
        && sig.sentinel.is_none()
        && sig.calling_convention == 0
        && sig.params == params
        && sig.return_type == *ret
}

pub(crate) fn on(
    vm: &mut Runtime,
    engine: &Shared,
    ty: &str,
    names: &[&str],
    arity: usize,
    is_static: bool,
    f: impl Fn(&Engine, &mut Runtime, &[Value]) -> R<Option<Value>> + Send + Sync + 'static,
) {
    on_arc(vm, engine, ty, names, arity, is_static, Arc::new(f));
}

fn on_arc(
    vm: &mut Runtime,
    engine: &Shared,
    ty: &str,
    names: &[&str],
    arity: usize,
    is_static: bool,
    f: BindFn,
) {
    let release = generated_wrappers::release(&engine.unity_version);
    if release < 2017
        && let Some(old) = native_forms::historical_type(ty)
    {
        on_type(vm, engine, release, &old, names, arity, is_static, f.clone());
    }
    if release >= 6000 && ty == "UnityEngine.PhysicMaterial" {
        on_type(vm, engine, release, "UnityEngine.PhysicsMaterial", names, arity, is_static, f.clone());
    }
    on_type(vm, engine, release, ty, names, arity, is_static, f);
}

#[allow(clippy::too_many_arguments)]
fn on_type(
    vm: &mut Runtime,
    engine: &Shared,
    release: u32,
    ty: &str,
    names: &[&str],
    arity: usize,
    is_static: bool,
    f: BindFn,
) {
    let managed_gui = release <= 3 && imgui::legacy::managed_class(ty);
    for &name in names {
        if managed_gui && imgui::legacy::has_body(vm, ty, name, arity, is_static) {
            continue;
        }
        if release == 1
            && let Some(relays) = early_wrappers::relays(vm, ty, name, arity, is_static)
        {
            for relay in relays {
                let f = f.clone();
                let out = relay.out.clone();
                register(
                    vm,
                    engine,
                    ty,
                    &relay.name,
                    relay.arity,
                    true,
                    Arc::new(move |e, vm, a| match &out {
                        Some(ty) => early_wrappers::call_with_out(vm, ty, a, |vm, a| f(e, vm, a)),
                        None => f(e, vm, a),
                    }),
                );
            }
            continue;
        }
        if release >= 2023 {
            // Handlers registered here take managed arguments. Where a
            // generated method converts them to pointers, only that method
            // is bound: its InternalCall has another convention.
            if generated_wrappers::plan(vm, engine, ty, name, arity, is_static, f.clone()).unwrap_or(false)
                && name.ends_with("_Injected")
            {
                generated_wrappers::remember(engine, ty, name, arity, is_static, f.clone());
                continue;
            }
            if release >= 6000 && generated_wrappers::extended_icall(vm, engine, ty, name, arity, is_static) {
                let f = f.clone();
                register(
                    vm,
                    engine,
                    ty,
                    name,
                    arity + 1,
                    is_static,
                    Arc::new(move |e, vm, a| f(e, vm, &a[..a.len() - 1])),
                );
            }
            register(vm, engine, ty, name, arity, is_static, f.clone());
        } else {
            register(vm, engine, ty, name, arity, is_static, f.clone());
            bind_forms(vm, engine, ty, name, arity, is_static, &f);
        }
    }
}

/// The engine assembly of a release older than `limit`.
pub(crate) fn framework_before(vm: &Runtime, engine: &Shared, limit: u32) -> Option<usize> {
    let release = generated_wrappers::release(&engine.unity_version);
    (1..limit).contains(&release).then_some(())?;
    vm.assemblies().find(|(_, a)| a.name == "UnityEngine").map(|(id, _)| id)
}

/// Public signatures of `name` which reach native code directly: an
/// InternalCall, or the verified 1.x relay to one.
pub(crate) fn native_entries(
    vm: &Runtime,
    module: usize,
    owner: &str,
    name: &str,
    arity: usize,
) -> Vec<crysirror_dotnet::clr::metadata::MethodSig> {
    let Ok(asm) = vm.assembly(module) else { return Vec::new() };
    let Ok(def) = vm.find_type(module, owner).and_then(|t| asm.type_def(t.token)) else { return Vec::new() };
    def.methods
        .iter()
        .filter_map(|t| asm.method(*t).ok())
        .filter(|m| m.name == name && m.signature.params.len() == arity && m.signature.generic_arity == 0)
        .filter(|m| m.body.is_none() && m.impl_flags & 0x1003 == 0x1000 || early_wrappers::callee(asm, m).is_some())
        .map(|m| m.signature.clone())
        .collect()
}

/// The single framework assembly of releases before module splitting.
pub(crate) fn engine_module(vm: &Runtime) -> usize {
    vm.assemblies().find(|(_, a)| a.name == "UnityEngine").map_or(usize::MAX, |(id, _)| id)
}

pub(crate) fn native_entry(
    vm: &Runtime,
    module: usize,
    owner: &str,
    name: &str,
    arity: usize,
) -> Option<crysirror_dotnet::clr::metadata::MethodSig> {
    let mut found = native_entries(vm, module, owner, name, arity);
    if found.len() == 1 { found.pop() } else { None }
}

/// Register for calls which omit the last operands a later release added.
/// `defaults` are the values that later release passes for the old behavior.
#[allow(clippy::too_many_arguments)]
pub(crate) fn on_defaulted(
    vm: &mut Runtime,
    engine: &Shared,
    ty: &str,
    names: &[&str],
    arity: usize,
    is_static: bool,
    defaults: &'static [i32],
    f: impl Fn(&Engine, &mut Runtime, &[Value]) -> R<Option<Value>> + Send + Sync + 'static,
) {
    let f: BindFn = Arc::new(f);
    on_arc(vm, engine, ty, names, arity, is_static, f.clone());
    if generated_wrappers::release(&engine.unity_version) < 2017 {
        on_arc(
            vm,
            engine,
            ty,
            names,
            arity - defaults.len(),
            is_static,
            Arc::new(move |e, vm, a| {
                let mut all = a.to_vec();
                all.extend(defaults.iter().map(|v| Value::I32(*v)));
                f(e, vm, &all)
            }),
        );
    }
}

fn bind_forms(
    vm: &mut Runtime,
    engine: &Shared,
    ty: &str,
    name: &str,
    arity: usize,
    is_static: bool,
    f: &BindFn,
) {
    for form in native_forms::forms(vm, engine, ty, name, arity, is_static).unwrap_or_default() {
        if vm.has_any_binding(ty, &form.name, form.arity, form.is_static) {
            continue;
        }
        let f = f.clone();
        let shape = form.shape;
        register(
            vm,
            engine,
            ty,
            &form.name,
            form.arity,
            form.is_static,
            Arc::new(move |e, vm, a| {
                native_forms::call(vm, &shape, a, |vm, a| f(e, vm, a))
            }),
        );
    }
}

fn register(
    vm: &mut Runtime,
    engine: &Shared,
    ty: &str,
    name: &str,
    arity: usize,
    is_static: bool,
    f: BindFn,
) {
    let label = format!("{ty}::{name}");
    let e = engine.clone();
    vm.bind_named(ty, name, arity, is_static, move |vm, a| f(&e, vm, a).map_err(|err| native_error(&e, vm, &label, err)));
}

/// Name the native call in a host error and raise Unity's own exceptions
/// as instances of their managed types.
fn native_error(e: &Engine, vm: &mut Runtime, label: &str, err: crysirror_dotnet::clr::Error) -> crysirror_dotnet::clr::Error {
    use crysirror_dotnet::clr::Error;
    match err {
        Error::InvalidProgram(m) => Error::InvalidProgram(format!("{m} (in native {label})")),
        Error::Unsupported(m) if !m.contains(" (in native ") && !m.contains("\n  at ") => Error::Unsupported(format!("{m} (in native {label})")),
        Error::Host(m) if !m.contains(" (in native ") => Error::Host(format!("{m} (in native {label})")),
        Error::Managed { type_name, message, stack_trace }
            if stack_trace.is_empty() && type_name.starts_with("UnityEngine.") =>
        {
            match e.managed_type_if_loaded(vm, &type_name) {
                Ok(Some(ty)) => vm.guest_exception(&ty, &message).unwrap_or_else(|error| error),
                // Stripped players may lack the class in the CLR mirror. Keep
                // the managed error so the guest can raise it in its own VM.
                Ok(None) => Error::Managed { type_name, message, stack_trace },
                Err(error) => error,
            }
        }
        other => other,
    }
}

#[test]
fn stripped_exception_type_preserves_the_managed_error() {
    let e = crate::native::session::empty_engine("2021.3.33f1", [1280, 720]);
    let mut vm = Runtime::with_game_config(Default::default());
    let error = native_error(&e, &mut vm, "Transform::GetParent", crate::native::world::destroyed());
    assert!(matches!(error, crysirror_dotnet::clr::Error::Managed { type_name, message, .. }
        if type_name == "UnityEngine.MissingReferenceException" && message.contains("destroyed")));
}

pub(crate) use physics::body::joints::is_joint;

pub(crate) fn install(vm: &mut Runtime, engine: &Shared) {
    let binding_spans = binding_spans::install(vm, engine);
    core::install(vm, engine, binding_spans.as_ref());
    string_marshalling::install(vm, engine, binding_spans.as_ref());
    animation::install(vm, engine);
    if let Some(allocator) = &binding_spans {
        animation::install_modern_queries(vm, engine, allocator.clone());
    }
    runtime::install(vm, engine);
    values::install(vm, engine);
    web::install(vm, engine);
    unet::install(vm, &engine.unity_version);
    legacy_network::install(vm, engine);
    capture::install(vm,engine);
    splash::install(vm,engine);
    srp::install(vm,engine);
    on(vm,engine,"UnityEngine.Networking.NetworkTransport",&["GetAssetId"],1,true,|e,vm,a|{
        let w=e.world()?;
        let go=w.id(&a[0])?;
        let mut guid=String::new();
        for &id in &w.go(go)?.components{
            let o=w.obj(id)?;
            if !matches!(o.kind,crate::native::world::Kind::Script(_)){continue}
            let Ok(hash)=vm.get_field(o.wrapper.object(),"m_AssetId") else{continue};
            if let crysirror_dotnet::clr::Value::Struct(s)=hash{
                let mut bytes=Vec::new();
                for i in 0..16{
                    let name=format!("i{i}");
                    if let Some((_,v))=s.fields.iter().find(|(k,_)|vm.assembly(k.assembly).and_then(|a|a.field(k.token)).is_ok_and(|f|f.name==name)){
                        bytes.push(v.as_i32()? as u8);
                    }
                }
                if bytes.len()==16 {guid=bytes.iter().map(|b|format!("{b:02x}")).collect();break}
            }
        }
        drop(w);
        e.string(vm,&guid)
    });
    caching::install(vm, engine);
    components_extra::install(vm, engine);
    scenes::install(vm, engine, binding_spans.as_ref());
    assets::install(vm, engine);
    json::install(vm, engine);
    camera::install(vm, engine);
    let arrays = mesh::install(vm, engine);
    managed_references::install(vm, engine, arrays.as_ref());
    if let Some(allocator) = &binding_spans {
        text_edit::install(vm, engine, allocator, arrays.as_ref());
    }
    hierarchy::install(vm, engine, binding_spans.as_ref(), arrays.as_ref());
    accessibility_nodes::install(vm, engine, binding_spans.as_ref());
    visual_manager::install(vm, engine, binding_spans.as_ref());
    material::install(vm, engine);
    material::install_tracking(vm, engine, arrays.as_ref());
    if let Some(allocator) = &binding_spans {
        material::install_stack_query(vm, engine, allocator.clone());
    }
    ui::install(vm, engine);
    msgpack::install(vm, engine);
    audio::install(vm, engine);
    imgui::install(vm, engine);
    jobs::install(vm, engine);
    collections::install(vm, engine);
    text::install(vm, engine);
    physics::install(vm, engine);
    nav_settings::install(vm, engine);
    probes::install(vm, engine);
    playerloop::install(vm, engine);
    renderer::install(vm, engine);
    rendertexture::install(vm, engine);
    graphics_format::install(vm, engine);
    graphics::install(vm, engine);
    commandbuffer::install(vm, engine);
    particles::install(vm, engine);
    particles::legacy::install(vm, engine);
    instrument::install(vm, engine);
    commandbuffer::install_sky_events_2017(vm, engine);
    win32::install(vm, engine);
    steam::install(vm, engine);
    binary_formatter::install(vm, engine);
    extras::install(vm, engine);
    legacy_gui::install(vm, engine);
    vfx::install(vm, engine);
    playables::install(vm, engine);
    video::install(vm, engine);
    terrain::install(vm, engine, arrays.as_ref());
    physics2d::install(vm, engine, binding_spans.as_ref());
    lines::install(vm, engine);
    culling::install(vm, engine);
    cloth::install(vm, engine);
    compute::install(vm, engine);
    custom_render_texture::install(vm, engine);
    yoga::install(vm, engine);
    xr::install(vm, engine);
    analytics::install(vm, engine);
    misc_core::install(vm, engine);
    core_rest::install(vm, engine);
    font_engine::install(vm, engine, arrays.as_ref());
    object_dispatcher::install(vm, engine);
    runtime_services::install(vm, engine, binding_spans.as_ref(), arrays.as_ref());
    device_settings::install(vm, engine);
    ray_tracing::install(vm, engine);
    graphics_state_collection::install(vm, engine);
    batch_renderer_group::install(vm, engine);
    uir::install(vm, engine);
    dsp::install(vm, engine);
    devices::install(vm, engine);
    readback::install(vm, engine);
    tasks::install(vm, engine);
    sh::install(vm, engine);
    light_probes::install(vm, engine);
    shader_variants::install(vm, engine);
    sorting::install(vm,engine);
    framework18::install(vm, engine);
    tiers::install(vm,engine);
    indirect::install(vm, engine);
    sprite_data::install(vm, engine);
    if let Some(allocator) = &binding_spans {
        sprite_data::blend::install(vm, engine, allocator);
    }
    sprite_shape::install(vm, engine);
    // Constant-returning player internals no subsystem bound.
    release2020::install(vm, engine);
    release2022::install(vm, engine);
    leaves2022::install(vm, engine);
    sprite_masks::install(vm, engine);
    release2023::install(vm, engine);
    entity_ids::install(vm, engine);
    baselib_time::install(vm, engine);
    baselib_sync::install(vm, engine);
    rational_time::install(vm, engine);
    unity6::install(vm, engine);
    renamed6000::install(vm, engine);
    late_misc::install(vm, engine);
    shader_keywords::install(vm, engine);
    modern_calls::install(vm, engine);
    transform_handle::install(vm, engine);
    late6000::install(vm, engine);
    historical_names::install(vm, engine);
    historical_calls::install(vm, engine);
    player_stubs::install(vm, engine);
    diagnostic_switch::install(vm, engine);
    // Win64 standalone Mono 2018.1.9f2 UnityPlayer.dll, SHA-256
    // b783e74da17c27ffb6b66a1ca23fb9d3d9facfbcba53e0e8804ccbfa71ea836e.
    // Name and function tables 1402f68/1403028 -> 5fdfb0 (mov eax,31)
    // and 1405980/1405a10 -> 404db0 (mov al,1). The preview layer is an
    // index. A standalone player is never recording editor animations.
    if engine.build_target == Some(19) && engine.unity_version == "2018.1.9f2" {
        on(vm, engine, "UnityEngine.Camera", &["get_PreviewCullingLayer"], 0, true,
            |_, _, _| Ok(Some(Value::I32(31))));
        on(vm, engine, "UnityEngine.DrivenRectTransformTracker", &["CanRecordModifications"], 0, true,
            |_, _, _| Ok(Some(Value::I32(1))));
    }
    // Last: only accessors no subsystem bound.
    auto::install(vm, engine);
    virtual_texturing::install(vm, engine);
    late2022::install(vm, engine);
    generated_wrappers::finish(vm, engine);
    coreclr7::install(vm, engine);
}
