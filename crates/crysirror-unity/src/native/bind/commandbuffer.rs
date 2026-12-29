// SPDX-License-Identifier: MPL-2.0
//! `CommandBuffer`: a native command list. Every body-less member records
//! its name and arguments (object arguments rooted); members that return a
//! value give Unity's result for a recorded command (true for validation,
//! a fence handle, 0 bytes). Executing a buffer applies the commands that
//! change engine state: global shader properties, keywords and blits.
//! Async readback captures CPU-visible texture and buffer data in command
//! order. Buffer-only compute dispatches share the direct CPU execution path.
use super::on;
use crate::native::{Engine, R, Shared, host, math::f32_arg};
use crysirror_dotnet::clr::{Runtime, Value, heap::RootedObject, metadata::TypeSig};
use std::collections::HashMap;

mod fences;
/// Commands without a visible effect on this renderer.
const SILENT: &[&str] = &[
    "BeginSample", "BeginSample_CustomSampler", "BeginSample_ProfilerMarker", "EndSample", "EndSample_CustomSampler", "EndSample_ProfilerMarker",
    "SetGlobalDepthBias", "SetExecutionFlags", "ValidateAgainstExecutionFlags",
    "SetInstanceMultiplier", "ClearRandomWriteTargets", "SetShadowSamplingMode_Impl", "IncrementUpdateCount",
    "Internal_SetSinglePassStereo", "ConfigureFoveatedRendering", "ResetShadingRate_Impl", "SetShadingRateFragmentSize_Impl", "SetShadingRateCombiner_Impl",
    "Internal_SwitchIntoFastMemory", "Internal_SwitchOutOfFastMemory", "SetLateLatchProjectionMatrices", "MarkLateLatchMatrixShaderPropertyID", "UnmarkLateLatchMatrix", "SetFoveatedRenderingMode", "SetSinglePassStereo", "SetWireframe",
];
const CB: &str = "UnityEngine.Rendering.CommandBuffer";

#[derive(Clone)]
pub(crate) struct Command {
    pub name: String,
    pub args: Vec<Value>,
    /// The numbers of an array argument, which the caller may reuse.
    numbers: Vec<f32>,
    /// The structs of each array or span argument naming render targets.
    elements: Vec<Vec<Value>>,
    /// The property block of a draw, whose owner may reuse it.
    block: Option<Box<crate::native::gfx::MaterialData>>,
    readback: Option<super::readback::Recorded>,
    _roots: Vec<RootedObject>,
}

#[derive(Default)]
pub(crate) struct Buffers {
    fences: fences::Fences,
    lists: HashMap<isize, (String, Vec<Command>)>,
    next: isize,
    // 2017 SRP sky events retain the native list independently of its
    // managed wrapper; duplicate event links are distinct retained entries.
    sky_2017: HashMap<(i32, i32), Vec<isize>>,
    owner_count_2017: HashMap<isize, usize>,
}

impl Engine {
    fn buffers(&self) -> R<std::sync::MutexGuard<'_, Buffers>> {
        self.command_buffers.try_lock().map_err(|_| host("reentrant command buffer lock"))
    }
}

fn ptr(vm: &mut Runtime, this: &Value) -> R<isize> {
    match vm.get_field(this.as_object()?, "m_Ptr")? {
        Value::NativeInt(p) => Ok(p),
        _ => Err(host("CommandBuffer without native pointer")),
    }
}

fn new_list(e: &Engine) -> R<isize> {
    let mut b = e.buffers()?;
    b.next += 1;
    let p = 0x6000_0000 + b.next;
    b.lists.insert(p, (String::new(), Vec::new()));
    if e.unity_version == "2017.4.24f1" {
        b.owner_count_2017.insert(p,1);
    }
    Ok(p)
}

fn record(e: &Engine, vm: &mut Runtime, buffer: &Value, name: &str, args: &[Value]) -> R<()> {
    let p = ptr(vm, buffer)?;
    let mut roots = Vec::new();
    let mut values = Vec::with_capacity(args.len());
    for a in args {
        let v = crate::native::math::deref(vm, a)?;
        if let Value::Object(o) = &v {
            roots.push(vm.root(*o)?);
        }
        values.push(v);
    }
    let numbers = if name.starts_with("SetGlobal") && name.contains("Array") && let Some(array @ Value::Object(_)) = values.get(1) {
        let array = match vm.list_values(array.as_object()?) {
            Ok(items) if vm.array_values(array).is_err() => {
                let ty = match name {
                    n if n.contains("Float") => "System.Single",
                    n if n.contains("Vector") => "UnityEngine.Vector4",
                    _ => "UnityEngine.Matrix4x4",
                };
                let ty = e.managed_type(vm, ty)?;
                Value::Object(vm.new_array(ty, items)?)
            }
            _ => array.clone(),
        };
        super::mesh::elements(e, vm, &array, None)?.1.concat()
    } else {
        Vec::new()
    };
    let mut elements = Vec::new();
    if name.strip_suffix("_Injected").unwrap_or(name) == "Internal_DrawMeshInstanced" {
        // The caller can overwrite its matrices as soon as recording returns.
        let mut matrices = super::renamed6000::elements(vm, &values[4])?;
        let count = usize::try_from(values[5].as_i32()?).map_err(|_| host("negative instance count"))?;
        if count > matrices.len() || count > 1023 {
            return Err(host("invalid DrawMeshInstanced count"));
        }
        matrices.truncate(count);
        elements.push(matrices);
    } else if name.starts_with("SetRenderTarget") || name.starts_with("BeginRenderPass") {
        for v in &values {
            let rows = match v {
                Value::Object(_) => true,
                Value::Struct(s) => s.ty.generic_args.len() == 1,
                _ => false,
            };
            if rows {
                elements.push(super::renamed6000::elements(vm, v)?);
            }
        }
    }
    let block = match values.last() {
        Some(block @ Value::Object(_)) if name.starts_with("Internal_Draw") => super::renderer::block(e, vm, block).ok().map(|(_, b)| Box::new(b)),
        _ => None,
    };
    let readback = super::readback::Recorded::parse(e, vm, name, &values)?;
    if let Some((_, list)) = e.buffers()?.lists.get_mut(&p) {
        list.push(Command { name: name.to_owned(), args: values, numbers, elements, block, readback, _roots: roots });
    }
    Ok(())
}

impl Buffers {
    fn retire_2017(&mut self, p: isize) {
        if self.owner_count_2017.get(&p).copied().unwrap_or(0) == 0
            && !self.sky_2017.values().any(|v| v.contains(&p)) {
            self.owner_count_2017.remove(&p);
            self.lists.remove(&p);
            self.fences.clear(p);
        }
    }
}

pub(crate) fn remove_sky_camera_2017(e: &Engine, camera: i32) -> R<()> {
    if e.unity_version != "2017.4.24f1" {
        return Ok(());
    }
    remove_sky_links_2017(e, camera, None, None)
}

fn remove_sky_links_2017(e: &Engine, camera: i32, event: Option<i32>, ptr: Option<isize>) -> R<()> {
    let mut b = e.buffers()?;
    let mut removed=Vec::new();
    b.sky_2017.retain(|&(id, evt), entries| {
        if id == camera && event.is_none_or(|x| x == evt) {
            entries.retain(|&p| {
                let remove=ptr.is_none_or(|x| x == p);
                if remove {removed.push(p);}
                !remove
            });
        }
        !entries.is_empty()
    });
    for p in removed {b.retire_2017(p);}
    Ok(())
}

pub(super) fn sky_event_2017(e: &Engine, id: i32, event: i32) -> R<Vec<Command>> {
    let b = e.buffers()?;
    let mut out = Vec::new();
    for p in b.sky_2017.get(&(id,event)).into_iter().flatten() {
        let list = &b.lists.get(p).ok_or_else(|| host("missing retained Unity 2017 sky command buffer"))?.1;
        out.extend(list.iter().cloned());
    }
    Ok(out)
}

pub(super) fn install_sky_events_2017(vm: &mut Runtime, e: &Shared) {
    if e.unity_version != "2017.4.24f1" {return;}
    const CAMERA:&str="UnityEngine.Camera";
    on(vm,e,CAMERA,&["AddCommandBuffer"],2,false,|e,vm,a|{
        let id=e.world()?.id(&a[0])?;
        let evt=a[1].as_i32()?;
        if !matches!(evt,14|15) {
            return super::instrument::add(e,vm,&a[0],&a[1],&a[2]);
        }
        let p=ptr(vm,&a[2])?;
        let mut b=e.buffers()?;
        if !b.lists.contains_key(&p) {return Err(crate::native::world::null_reference());}
        b.sky_2017.entry((id,evt)).or_default().push(p);
        Ok(None)
    });
    on(vm,e,CAMERA,&["RemoveCommandBuffer"],2,false,|e,vm,a|{
        let id=e.world()?.id(&a[0])?;
        let event=a[1].as_i32()?;
        if !matches!(event,14|15) {
            return super::instrument::remove(e,&a[0],Some(event),Some(&a[2]));
        }
        remove_sky_links_2017(e,id,Some(event),Some(ptr(vm,&a[2])?))?;
        Ok(None)
    });
    on(vm,e,CAMERA,&["RemoveCommandBuffers"],1,false,|e,_,a|{
        let id=e.world()?.id(&a[0])?;
        let event=a[1].as_i32()?;
        if !matches!(event,14|15) {return super::instrument::remove(e,&a[0],Some(event),None);}
        remove_sky_links_2017(e,id,Some(event),None)?;
        Ok(None)
    });
    on(vm,e,CAMERA,&["RemoveAllCommandBuffers"],0,false,|e,_,a|{
        let id=e.world()?.id(&a[0])?;
        remove_sky_camera_2017(e,id)?;
        super::instrument::remove(e,&a[0],None,None)
    });
    on(vm,e,CAMERA,&["get_commandBufferCount"],0,false,|e,_,a|{
        let id=e.world()?.id(&a[0])?;
        let n:usize=e.buffers()?.sky_2017.iter().filter(|((c,_),_)|*c==id).map(|(_,v)|v.len()).sum();
        let other=super::instrument::count(e,&a[0])?.unwrap_or(Value::I32(0)).as_i32()?;
        Ok(Some(Value::I32(n as i32+other)))
    });
    on(vm,e,CAMERA,&["GetCommandBuffers"],1,false,|e,vm,a|{
        let id=e.world()?.id(&a[0])?;
        let evt=a[1].as_i32()?;
        if !matches!(evt,14|15) {return super::instrument::get(e,vm,&a[0],evt);}
        let ids=e.buffers()?.sky_2017.get(&(id,evt)).cloned().unwrap_or_default();
        let ty=e.managed_type(vm,CB)?;
        let mut result=Vec::with_capacity(ids.len());
        for p in ids {
            let o=vm.new_object(&ty)?;
            vm.set_field(o,"m_Ptr",Value::NativeInt(p))?;
            *e.buffers()?.owner_count_2017.entry(p).or_insert(1)+=1;
            result.push(Value::Object(o));
        }
        Ok(Some(Value::Object(vm.new_array(ty,result)?)))
    });
}

/// Apply the state-changing commands of a buffer.
pub(crate) fn execute(e: &Engine, vm: &mut Runtime, buffer: &Value) -> R<()> {
    let p = ptr(vm, buffer)?;
    let commands = e.buffers()?.lists.get(&p).map(|(_, list)| list.clone()).unwrap_or_default();
    execute_snapshot(e, vm, commands)
}

pub(super) fn snapshot(e: &Engine, vm: &mut Runtime, buffer: &Value) -> R<Vec<Command>> {
    let id = ptr(vm, buffer)?;
    e.buffers()?.lists.get(&id).map(|(_, list)| list.clone())
        .ok_or_else(|| host("released SRP CommandBuffer"))
}

pub(super) fn execute_snapshot(e: &Engine, vm: &mut Runtime, commands: Vec<Command>) -> R<()> {
    for Command { name, args, numbers, elements, block, readback, _roots } in commands {
        if let Some(op) = readback {
            op.execute(e, vm, &args)?;
            continue;
        }
        let prop = |e: &Engine, v: &Value| -> R<String> { Ok(e.gfx()?.property_name(v.as_i32()?)) };
        // Generated wrappers record under their public name.
        match name.strip_suffix("_Injected").unwrap_or(&name) {
            "SetComputeIntParam" | "SetComputeFloatParam" if args.len()==3 => {
                let value=if name.starts_with("SetComputeInt") {
                    crate::managed::Value::Int(i64::from(args[2].as_i32()?))
                } else {
                    crate::managed::Value::Float(f64::from(f32_arg(&args[2])?))
                };
                super::compute::param(e,&args[0],args[1].as_i32()?.to_string(),value)?;
            }
            "SetComputeVectorParam" | "SetComputeMatrixParam" if args.len()==3 => {
                let values=if name.starts_with("SetComputeVector") {
                    e.layouts.vec4(vm,&args[2])?.to_array().to_vec()
                } else {
                    e.layouts.mat4(vm,&args[2])?.to_cols_array().to_vec()
                };
                super::compute::param(e,&args[0],args[1].as_i32()?.to_string(),crate::managed::Value::Floats(values))?;
            }
            "Internal_SetComputeTextureParam" if matches!(args.len(), 5 | 6) => {
                let target = super::srp::targets::global_texture(e, vm, &args[3])?;
                super::compute::textures::set(e, &args, target)?;
            }
            "Internal_SetComputeBufferParam" | "Internal_SetComputeGraphicsBufferParam" if args.len()==4 => {
                super::compute::bind_buffer(e,vm,&args)?;
            }
            "Internal_SetComputeConstantComputeBufferParam" | "Internal_SetComputeConstantGraphicsBufferParam" if args.len()==5 => {
                super::compute::bind_constant(e,vm,&args)?;
            }
            "Internal_DispatchCompute" if args.len()==5 => { super::compute::dispatch(e,vm,&args)?; }
            "Internal_DispatchComputeIndirect" | "Internal_DispatchComputeIndirectGraphicsBuffer" if args.len()==4 => {
                super::compute::dispatch(e,vm,&args)?;
            }
            "SignalGPUFence" => e.buffers()?.fences.signal(args[0].as_native_int()?)?,
            "WaitOnGPUFence_Internal" => e.buffers()?.fences.wait(args[0].as_native_int()?)?,
            "SetGlobalFloat" | "SetGlobalInt" if args.len() == 2 => {
                let key = prop(e, &args[0])?;
                let v = match &args[1] {
                    Value::I32(i) => *i as f32,
                    other => f32_arg(other)?,
                };
                e.gfx()?.global_floats.insert(key, v);
            }
            "SetGlobalVector" | "SetGlobalColor" | "INTERNAL_CALL_SetGlobalVector" | "INTERNAL_CALL_SetGlobalColor" => {
                let (k, v) = if name.starts_with("INTERNAL") { (&args[1], &args[2]) } else { (&args[0], &args[1]) };
                let key = prop(e, k)?;
                let value = if name.contains("Color") { glam::Vec4::from_array(e.layouts.color(vm, v)?) } else { e.layouts.vec4(vm, v)? };
                e.gfx()?.global_vectors.insert(key, value);
            }
            "SetGlobalTexture_Impl" => {
                let key = prop(e, &args[0])?;
                if let Some(t) = super::srp::targets::global_texture(e, vm, &args[1])? {
                    e.gfx()?.global_textures.insert(key, t);
                }
            }
            "SetGlobalBuffer" | "SetGlobalBufferInternal" | "SetGlobalGraphicsBufferInternal" => {
                let key = prop(e, &args[0])?;
                let buffer = super::compute::binding_id(e, vm, &args[1])?;
                e.gfx()?.global_buffers.insert(key, buffer);
            }
            "SetGlobalConstantBuffer" | "SetGlobalConstantBufferInternal" | "SetGlobalConstantGraphicsBufferInternal" => {
                let key = prop(e, &args[1])?;
                let range = super::compute::constant_range(e, vm, &args[0], &args[2], &args[3])?;
                e.gfx()?.global_constants.insert(key, range);
            }
            "SetGlobalInteger" => {
                let key = prop(e, &args[0])?;
                let v = args[1].as_i32()?;
                e.gfx()?.global_integers.insert(key, v);
            }
            "SetGlobalMatrix" => {
                let key = prop(e, &args[0])?;
                let v = e.layouts.mat4(vm, &args[1])?;
                e.gfx()?.global_matrices.insert(key, v);
            }
            n if n.starts_with("SetGlobal") && n.contains("Array") => {
                let key = prop(e, &args[0])?;
                e.gfx()?.global_arrays.insert(key, numbers);
            }
            "EnableShaderKeyword" | "DisableShaderKeyword" | "EnableKeywordFast" | "DisableKeywordFast" | "SetKeywordFast"
            | "EnableGlobalKeyword" | "DisableGlobalKeyword" | "SetGlobalKeyword" => {
                let k = match &args[0] {
                    v @ Value::Struct(_) => super::modern_calls::keyword_name(e, vm, v)?,
                    v => crate::native::text(vm, v)?,
                };
                let enable = if name.starts_with("Set") { super::super::math::bool_arg(&args[1])? } else { name.starts_with("Enable") };
                let mut g = e.gfx()?;
                g.record_global_keyword(&k);
                g.global_keywords.retain(|x| x != &k);
                if enable {
                    g.global_keywords.push(k);
                }
            }
            "EnableMaterialKeyword" | "DisableMaterialKeyword" | "SetMaterialKeyword" => {
                let k = super::modern_calls::keyword_name(e, vm, &args[1])?;
                let enable = if name.starts_with("Set") { super::super::math::bool_arg(&args[2])? } else { name.starts_with("Enable") };
                super::modern_calls::set_material_keyword(e, vm, &args[0], k, enable)?;
            }
            "Internal_DrawRendererList" | "DrawRendererList" => super::srp::draw_list(e, vm, &args[0])?,
            command => {
                if !super::srp::targets::execute(e, vm, command, &args, &elements, block.as_deref())? && !SILENT.contains(&command) {
                    e.warn(format!("CommandBuffer.{command} is recorded but not executed"));
                }
            }
        }
    }
    Ok(())
}

/// Record the generated methods of 2023.2 and later with their managed
/// operands; their InternalCalls only see pointers to temporary spans.
fn record_generated(vm: &mut Runtime, e: &Shared, ty: &crysirror_dotnet::clr::TypeHandle) -> R<()> {
    use super::generated_wrappers as wrappers;
    let mut calls = Vec::new();
    {
        let asm = vm.assembly(ty.assembly)?;
        let def = asm.type_def(ty.token)?;
        for m in def.methods.iter().filter_map(|t| asm.method(*t).ok()) {
            if m.signature.has_this && m.signature.generic_arity == 0 && wrappers::injected(asm, &def.methods, m).is_some() {
                calls.push((m.name.clone(), m.signature.params.clone(), m.signature.return_type.clone()));
            }
        }
    }
    for (name, params, ret) in calls {
        let arity = params.len();
        if wrappers::is_planned(e, CB, &name, arity, false) || vm.has_any_binding(CB, &format!("{name}_Injected"), arity + 1, true) {
            continue;
        }
        let mut types = Vec::with_capacity(arity);
        for p in &params {
            let t = vm.signature_type(ty.assembly, p, &[], &[])?;
            types.push(vm.type_name(&t)?);
        }
        let key = crysirror_dotnet::clr::runtime::MethodKey { type_name: CB.into(), name: name.clone(), parameter_types: types, is_static: false };
        if vm.has_exact_binding(&key) {
            continue;
        }
        let result = if ret == TypeSig::Void { None } else { Some(vm.signature_type(ty.assembly, &ret, &[], &[])?) };
        let engine = std::sync::Arc::downgrade(e);
        vm.bind(key, move |vm, a| {
            let e = engine.upgrade().ok_or_else(|| host("the engine is gone"))?;
            record(&e, vm, &a[0], &name, &a[1..])?;
            Ok(match (&ret, &result) {
                (TypeSig::Bool, _) => Some(Value::I32(1)),
                (TypeSig::I, _) => Some(Value::NativeInt(1)),
                (_, Some(t)) => Some(vm.default_value(t)?),
                (_, None) => None,
            })
        });
    }
    Ok(())
}

pub(crate) fn install(vm: &mut Runtime, e: &Shared) {
    fences::install(vm,e);
    on(vm, e, CB, &["InitBuffer"], 0, true, |e, _, _| Ok(Some(Value::NativeInt(new_list(e)?))));
    on(vm, e, CB, &["InitBuffer"], 1, true, |e, vm, a| {
        let p = new_list(e)?;
        vm.set_field(a[0].as_object()?, "m_Ptr", Value::NativeInt(p))?;
        Ok(None)
    });
    on(vm, e, CB, &["ReleaseBuffer"], 0, false, |e, vm, a| {
        if let Ok(p) = ptr(vm, &a[0]) {
            let mut b=e.buffers()?;
            if e.unity_version == "2017.4.24f1" {
                if let Some(c)=b.owner_count_2017.get_mut(&p) {*c=c.saturating_sub(1);}
                b.retire_2017(p);
            } else {
                b.fences.clear(p);
                b.lists.remove(&p);
            }
        }
        Ok(None)
    });
    on(vm, e, CB, &["Clear"], 0, false, |e, vm, a| {
        let p = ptr(vm, &a[0])?;
        let mut b=e.buffers()?;
        b.fences.clear(p);
        if let Some((_, list)) = b.lists.get_mut(&p) {
            list.clear();
        }
        Ok(None)
    });
    on(vm, e, CB, &["get_name"], 0, false, |e, vm, a| {
        let p = ptr(vm, &a[0])?;
        let n = e.buffers()?.lists.get(&p).map(|(n, _)| n.clone()).unwrap_or_default();
        e.string(vm, &n)
    });
    on(vm, e, CB, &["set_name"], 1, false, |e, vm, a| {
        let p = ptr(vm, &a[0])?;
        let n = if a[1].is_null() { String::new() } else { crate::native::text(vm, &a[1])? };
        if let Some((name, _)) = e.buffers()?.lists.get_mut(&p) {
            *name = n;
        }
        Ok(None)
    });
    on(vm, e, CB, &["get_sizeInBytes"], 0, false, |_, _, _| Ok(Some(Value::I32(0))));
    on(vm, e, "UnityEngine.Graphics", &["ExecuteCommandBuffer"], 1, true, |e, vm, a| {
        execute(e, vm, &a[0])?;
        Ok(None)
    });
    on(vm, e, "UnityEngine.Graphics", &["ExecuteCommandBufferAsync"], 2, true, |e, vm, a| {
        execute(e, vm, &a[0])?;
        Ok(None)
    });
    // Every other member records itself.
    let Ok(ty) = e.managed_type(vm, CB) else { return };
    let mut members = Vec::new();
    {
        let Ok(asm) = vm.assembly(ty.assembly) else { return };
        let Ok(def) = asm.type_def(ty.token) else { return };
        for &t in &def.methods {
            let Ok(m) = asm.method(t) else { continue };
            if m.body.is_some() || m.flags & 0x0400 != 0 {
                continue;
            }
            members.push((m.name.clone(), m.signature.params.len(), !m.signature.has_this, m.signature.return_type.clone()));
        }
    }
    let asm_id = ty.assembly;
    if super::generated_wrappers::applies(&e.unity_version) && record_generated(vm, e, &ty).is_err() {
        return;
    }
    for (name, arity, is_static, ret) in members {
        if vm.has_named_binding(CB, &name, arity, is_static) {
            continue;
        }
        // Reached only through a generated method bound above.
        if let (Some(base), Some(arity)) = (name.strip_suffix("_Injected"), arity.checked_sub(1))
            && super::generated_wrappers::is_planned(e, CB, base, arity, false)
        {
            continue;
        }
        let label: &'static str = Box::leak(name.into_boxed_str());
        on(vm, e, CB, &[label], arity, is_static, move |e, vm, a| {
            // INTERNAL_CALL forms pass the buffer first.
            if !a.is_empty() {
                record(e, vm, &a[0], label, &a[1..])?;
            }
            Ok(match &ret {
                TypeSig::Void => None,
                TypeSig::Bool => Some(Value::I32(1)),
                TypeSig::I => Some(Value::NativeInt(1)),
                TypeSig::I4 | TypeSig::U4 => Some(Value::I32(0)),
                _ => {
                    let t = vm.signature_type(asm_id, &ret, &[], &[])?;
                    Some(vm.default_value(&t)?)
                }
            })
        });
    }
}
