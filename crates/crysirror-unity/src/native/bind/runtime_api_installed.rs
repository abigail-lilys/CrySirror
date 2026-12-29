// SPDX-License-Identifier: MPL-2.0
use super::*;
use crysirror_dotnet::clr::{Value, value::ManagedByRef};
use std::path::PathBuf;

/// The 2019.4 TextCore externs as KKS declares them, on a supplied font.
#[test]
#[ignore = "UNITY_KKS_DATA, UNITY_QA_STATE and CRYSIRROR_TEST_FONT point to the KKS player, isolated storage and a licensed font"]
fn installed_kks_font_engine_face_glyph_pack_render() -> Result<()> {
    let data = PathBuf::from(std::env::var_os("UNITY_KKS_DATA").context("UNITY_KKS_DATA")?);
    let scratch = PathBuf::from(std::env::var_os("UNITY_QA_STATE").context("UNITY_QA_STATE")?);
    let font = std::fs::read(std::env::var_os("CRYSIRROR_TEST_FONT").context("CRYSIRROR_TEST_FONT")?)?;
    let mut vfs = crysirror_runtime::vfs::DiskVfs::new(data.parent().context("game root")?, &scratch)?;
    let client = ClientId(1);
    vfs.register(client, "unity", "font-engine")?;
    let config = Config { data_dir: data.file_name().and_then(|n| n.to_str()).context("data dir")?.into(), backend: Backend::Mono, canvas: None };
    let live = Live::start(prepare(config, vfs.storage(client)?, Cancellation::default())?, 0)?;
    let mut vm = live.domain.lock()?;
    let e = &live.session.as_ref().context("Mono session")?.engine;
    const FE: &str = "UnityEngine.TextCore.LowLevel.FontEngine";
    let asm = e.managed_type(&vm, FE)?.assembly;
    let call = |vm: &mut crysirror_dotnet::clr::Runtime, name: &str, args: &[Value]| -> Result<Option<Value>> {
        let m = vm.find_method(asm, FE, name, args.len())?;
        Ok(vm.invoke(m, args)?)
    };
    let boxed = |vm: &mut crysirror_dotnet::clr::Runtime, ty: &str| -> Result<ManagedByRef> {
        let t = e.managed_type(vm, ty)?;
        let raw = vm.default_value(&t)?;
        let obj = vm.box_value(raw, &t)?.as_object()?;
        std::mem::forget(vm.root(obj)?);
        Ok(ManagedByRef::Boxed(obj))
    };
    let int_ref = |vm: &mut crysirror_dotnet::clr::Runtime, v: i32| -> Result<ManagedByRef> {
        let t = vm.builtin("System.Int32");
        let obj = vm.box_value(Value::I32(v), &t)?.as_object()?;
        std::mem::forget(vm.root(obj)?);
        Ok(ManagedByRef::Boxed(obj))
    };
    let bytes = Value::Object(vm.new_byte_array(font)?);
    ensure!(call(&mut vm, "LoadFontFace_With_Size_FromSourceFontFile_Internal", &[bytes, Value::I32(48)])?.context("load")?.as_i32()? == 0);
    let info = boxed(&mut vm, "UnityEngine.TextCore.FaceInfo")?;
    ensure!(call(&mut vm, "GetFaceInfo_Internal", &[Value::ByRef(info.clone())])?.context("face info")?.as_i32()? == 0);
    let info_v = vm.read_byref(&info)?;
    ensure!(crate::native::bind::extras::get_field(&vm, &info_v, "m_PointSize")?.as_i32()? == 48);
    ensure!(crate::native::math::f32_arg(&crate::native::bind::extras::get_field(&vm, &info_v, "m_LineHeight")?)? > 40.);
    let a = call(&mut vm, "GetGlyphIndex", &[Value::I32('A' as i32)])?.context("index")?.as_i32()?;
    ensure!(a > 0, "glyph index of A");
    let glyph = boxed(&mut vm, "UnityEngine.TextCore.LowLevel.GlyphMarshallingStruct")?;
    ensure!(call(&mut vm, "TryGetGlyphWithUnicodeValue_Internal", &[Value::I32('A' as i32), Value::I32(0), Value::ByRef(glyph.clone())])?.context("glyph")?.as_i32()? != 0);
    // Pack it into a 256×256 atlas with padding 5.
    let rect_ty = e.managed_type(&vm, "UnityEngine.TextCore.GlyphRect")?;
    let whole = crate::native::bind::text::make_struct(e, &mut vm, "UnityEngine.TextCore.GlyphRect", &[("m_X", Value::I32(0)), ("m_Y", Value::I32(0)), ("m_Width", Value::I32(256)), ("m_Height", Value::I32(256))])?;
    let blank = vm.default_value(&rect_ty)?;
    let free = Value::Object(vm.new_array(rect_ty.clone(), vec![whole, blank.clone(), blank.clone(), blank.clone(), blank.clone(), blank.clone(), blank.clone(), blank.clone()])?);
    let used = Value::Object(vm.new_array(rect_ty.clone(), vec![blank.clone(); 8])?);
    let (fc, uc) = (int_ref(&mut vm, 1)?, int_ref(&mut vm, 0)?);
    let packed = call(&mut vm, "TryPackGlyphInAtlas_Internal", &[Value::ByRef(glyph.clone()), Value::I32(5), Value::I32(0), Value::I32(4165), Value::I32(256), Value::I32(256), free, Value::ByRef(fc.clone()), used, Value::ByRef(uc.clone())])?.context("pack")?;
    ensure!(packed.as_i32()? != 0 && vm.read_byref(&uc)?.as_i32()? == 1);
    let g = vm.read_byref(&glyph)?;
    let rect = crate::native::bind::extras::get_field(&vm, &g, "glyphRect")?;
    ensure!(crate::native::bind::extras::get_field(&vm, &rect, "m_X")?.as_i32()? == 5 && crate::native::bind::extras::get_field(&vm, &rect, "m_Width")?.as_i32()? > 10);
    // Render SDFAA into a byte buffer: outside far, inside near full.
    let gty = e.managed_type(&vm, "UnityEngine.TextCore.LowLevel.GlyphMarshallingStruct")?;
    let glyphs = Value::Object(vm.new_array(gty, vec![g])?);
    let buffer = vm.new_byte_array(vec![0; 256 * 256])?;
    ensure!(call(&mut vm, "RenderGlyphsToTextureBuffer_Internal", &[glyphs, Value::I32(1), Value::I32(5), Value::I32(4165), Value::Object(buffer), Value::I32(256), Value::I32(256)])?.context("render")?.as_i32()? == 0);
    let out = vm.byte_array(buffer)?;
    ensure!(out.iter().any(|&b| b > 200) && out[255 * 256 + 255] == 0, "rendered distance field");
    Ok(())
}

/// Samplers are named handles; the GC mode is kept as set.
#[test]
#[ignore = "UNITY_KKS_DATA and UNITY_QA_STATE point to the KKS player and isolated storage"]
fn installed_kks_samplers_and_gc_mode() -> Result<()> {
    let data = PathBuf::from(std::env::var_os("UNITY_KKS_DATA").context("UNITY_KKS_DATA")?);
    let scratch = PathBuf::from(std::env::var_os("UNITY_QA_STATE").context("UNITY_QA_STATE")?);
    let mut vfs = crysirror_runtime::vfs::DiskVfs::new(data.parent().context("game root")?, &scratch)?;
    let client = ClientId(1);
    vfs.register(client, "unity", "samplers")?;
    let config = Config { data_dir: data.file_name().and_then(|n| n.to_str()).context("data dir")?.into(), backend: Backend::Mono, canvas: None };
    let live = Live::start(prepare(config, vfs.storage(client)?, Cancellation::default())?, 0)?;
    let mut vm = live.domain.lock()?;
    let e = &live.session.as_ref().context("Mono session")?.engine;
    let cs = e.managed_type(&vm, "UnityEngine.Profiling.CustomSampler")?;
    let create = vm.find_method(cs.assembly, "UnityEngine.Profiling.CustomSampler", "Create", 1)?;
    let name = Value::Object(vm.string("crysirror-sampler")?);
    let sampler = vm.invoke(create, &[name.clone()])?.context("sampler")?;
    let s = e.managed_type(&vm, "UnityEngine.Profiling.Sampler")?;
    let get = vm.find_method(s.assembly, "UnityEngine.Profiling.Sampler", "Get", 1)?;
    let found = vm.invoke(get, &[name])?.context("found sampler")?;
    let get_name = vm.find_method(s.assembly, "UnityEngine.Profiling.Sampler", "get_name", 0)?;
    let n = vm.invoke(get_name, &[found])?.context("name")?;
    ensure!(crate::native::text(&vm, &n)? == "crysirror-sampler");
    let valid = vm.find_method(s.assembly, "UnityEngine.Profiling.Sampler", "get_isValid", 0)?;
    ensure!(vm.invoke(valid, &[sampler])? == Some(Value::I32(1)));
    let gc = e.managed_type(&vm, "UnityEngine.Scripting.GarbageCollector")?;
    let set = vm.find_method(gc.assembly, "UnityEngine.Scripting.GarbageCollector", "set_GCMode", 1)?;
    vm.invoke(set, &[Value::I32(0)])?;
    let getm = vm.find_method(gc.assembly, "UnityEngine.Scripting.GarbageCollector", "get_GCMode", 0)?;
    ensure!(vm.invoke(getm, &[])? == Some(Value::I32(0)));
    Ok(())
}

/// No sensors or webcams; pings never complete.
#[test]
#[ignore = "UNITY_KKS_DATA and UNITY_QA_STATE point to the KKS player and isolated storage"]
fn installed_kks_absent_devices() -> Result<()> {
    let data = PathBuf::from(std::env::var_os("UNITY_KKS_DATA").context("UNITY_KKS_DATA")?);
    let scratch = PathBuf::from(std::env::var_os("UNITY_QA_STATE").context("UNITY_QA_STATE")?);
    let mut vfs = crysirror_runtime::vfs::DiskVfs::new(data.parent().context("game root")?, &scratch)?;
    let client = ClientId(1);
    vfs.register(client, "unity", "devices")?;
    let config = Config { data_dir: data.file_name().and_then(|n| n.to_str()).context("data dir")?.into(), backend: Backend::Mono, canvas: None };
    let live = Live::start(prepare(config, vfs.storage(client)?, Cancellation::default())?, 0)?;
    let mut vm = live.domain.lock()?;
    let e = &live.session.as_ref().context("Mono session")?.engine;
    let input = e.managed_type(&vm, "UnityEngine.Input")?;
    let gyro_get = vm.find_method(input.assembly, "UnityEngine.Input", "get_gyro", 0)?;
    let gyro = vm.invoke(gyro_get, &[])?.context("gyro")?;
    let set = vm.find_method(input.assembly, "UnityEngine.Gyroscope", "set_enabled", 1)?;
    vm.invoke(set, &[gyro.clone(), Value::I32(1)])?;
    let get = vm.find_method(input.assembly, "UnityEngine.Gyroscope", "get_enabled", 0)?;
    ensure!(vm.invoke(get, &[gyro])? == Some(Value::I32(0)), "gyroscope stays disabled");
    let cam = e.managed_type(&vm, "UnityEngine.WebCamTexture")?;
    let devices = vm.find_method(cam.assembly, "UnityEngine.WebCamTexture", "get_devices", 0)?;
    let list = vm.invoke(devices, &[])?.context("devices")?;
    ensure!(vm.array_values(&list)?.is_empty(), "no webcams");
    let ping_ty = e.managed_type(&vm, "UnityEngine.Ping")?;
    let ping = vm.new_object(&ping_ty)?;
    let _root = vm.root(ping)?;
    let ctor = vm.find_method_by_signature(&ping_ty, ".ctor", &[crysirror_dotnet::clr::TypeHandle::builtin(14)])?;
    let address = Value::Object(vm.string("127.0.0.1")?);
    vm.invoke(ctor, &[Value::Object(ping), address])?;
    let done = vm.find_method(ping_ty.assembly, "UnityEngine.Ping", "get_isDone", 0)?;
    ensure!(vm.invoke(done, &[Value::Object(ping)])? == Some(Value::I32(0)));
    let time = vm.find_method(ping_ty.assembly, "UnityEngine.Ping", "get_time", 0)?;
    ensure!(vm.invoke(time, &[Value::Object(ping)])? == Some(Value::I32(-1)));
    Ok(())
}

/// The managed 2019.4 `YogaNode` API over the Yoga natives: a row of a
/// fixed child and a growing child, then the style read back.
#[test]
#[ignore = "UNITY_KKS_DATA and UNITY_QA_STATE point to the KKS player and isolated storage"]
fn installed_kks_yoga_row_layout() -> Result<()> {
    let data = PathBuf::from(std::env::var_os("UNITY_KKS_DATA").context("UNITY_KKS_DATA")?);
    let scratch = PathBuf::from(std::env::var_os("UNITY_QA_STATE").context("UNITY_QA_STATE")?);
    let mut vfs = crysirror_runtime::vfs::DiskVfs::new(data.parent().context("game root")?, &scratch)?;
    let client = ClientId(1);
    vfs.register(client, "unity", "yoga")?;
    let config = Config { data_dir: data.file_name().and_then(|n| n.to_str()).context("data dir")?.into(), backend: Backend::Mono, canvas: None };
    let live = Live::start(prepare(config, vfs.storage(client)?, Cancellation::default())?, 0)?;
    let mut vm = live.domain.lock()?;
    let e = &live.session.as_ref().context("Mono session")?.engine;
    const YN: &str = "UnityEngine.Yoga.YogaNode";
    let node_ty = e.managed_type(&vm, YN)?;
    let config_ty = e.managed_type(&vm, "UnityEngine.Yoga.YogaConfig")?;
    let asm = node_ty.assembly;
    let ctor = vm.find_method_by_signature(&node_ty, ".ctor", &[config_ty])?;
    let new_node = |vm: &mut crysirror_dotnet::clr::Runtime| -> Result<Value> {
        let o = vm.new_object(&node_ty)?;
        std::mem::forget(vm.root(o)?);
        vm.invoke(ctor.clone(), &[Value::Object(o), Value::Null])?;
        Ok(Value::Object(o))
    };
    let call = |vm: &mut crysirror_dotnet::clr::Runtime, this: &Value, name: &str, args: &[Value]| -> Result<Option<Value>> {
        let m = vm.find_method(asm, YN, name, args.len())?;
        let mut all = vec![this.clone()];
        all.extend_from_slice(args);
        Ok(vm.invoke(m, &all)?)
    };
    let pt = |vm: &mut crysirror_dotnet::clr::Runtime, v: f32| e.layouts.make(vm, "UnityEngine.Yoga.YogaValue", &[v, 1.0]);
    let f = |v: Option<Value>| -> Result<f32> { Ok(crate::native::math::f32_arg(&v.context("float")?)?) };

    let root = new_node(&mut vm)?;
    call(&mut vm, &root, "set_FlexDirection", &[Value::I32(2)])?;
    let (w, h) = (pt(&mut vm, 200.0)?, pt(&mut vm, 50.0)?);
    call(&mut vm, &root, "set_Width", &[w])?;
    call(&mut vm, &root, "set_Height", &[h])?;
    let fixed = new_node(&mut vm)?;
    let w60 = pt(&mut vm, 60.0)?;
    call(&mut vm, &fixed, "set_Width", &[w60])?;
    let grow = new_node(&mut vm)?;
    call(&mut vm, &grow, "set_FlexGrow", &[Value::F32(1.0)])?;
    call(&mut vm, &root, "Insert", &[Value::I32(0), fixed.clone()])?;
    call(&mut vm, &root, "Insert", &[Value::I32(1), grow.clone()])?;
    call(&mut vm, &root, "CalculateLayout", &[Value::F32(f32::NAN), Value::F32(f32::NAN)])?;
    ensure!(f(call(&mut vm, &grow, "get_LayoutX", &[])?)? == 60.0);
    ensure!(f(call(&mut vm, &grow, "get_LayoutWidth", &[])?)? == 140.0);
    ensure!(f(call(&mut vm, &grow, "get_LayoutHeight", &[])?)? == 50.0);
    ensure!(f(call(&mut vm, &grow, "get_FlexGrow", &[])?)? == 1.0);
    let width = call(&mut vm, &fixed, "get_Width", &[])?.context("width")?;
    ensure!(e.layouts.read(&mut vm, "UnityEngine.Yoga.YogaValue", &width)? == vec![60.0, 1.0]);
    ensure!(call(&mut vm, &root, "get_IsDirty", &[])?.context("dirty")?.as_i32()? == 0);

    // Keep this domain alive while a second player opens the same module.
    // Native Yoga node/config counts must remain private to each domain.
    let count = |vm: &mut crysirror_dotnet::clr::Runtime, assembly| -> Result<i32> {
        let method = vm.find_method(assembly, "UnityEngine.Yoga.Native", "YGNodeGetInstanceCount", 0)?;
        Ok(vm.invoke(method, &[])?.context("count")?.as_i32()?)
    };
    let first = count(&mut vm, asm)?;
    ensure!(first >= 3);
    let client2 = ClientId(2);
    vfs.register(client2, "unity", "yoga-other")?;
    let config2 = Config { data_dir: data.file_name().and_then(|n| n.to_str()).context("data dir")?.into(), backend: Backend::Mono, canvas: None };
    let second = Live::start(prepare(config2, vfs.storage(client2)?, Cancellation::default())?, 0)?;
    let mut vm2 = second.domain.lock()?;
    let asm2 = second.session.as_ref().context("second session")?.engine.managed_type(&vm2, YN)?.assembly;
    ensure!(count(&mut vm2, asm2)? == 0);
    let create = vm2.find_method(asm2, "UnityEngine.Yoga.Native", "YGNodeNew", 0)?;
    let handle = vm2.invoke(create, &[])?.context("new node")?;
    ensure!(count(&mut vm2, asm2)? == 1);
    let free = vm2.find_method(asm2, "UnityEngine.Yoga.Native", "YGNodeFreeInternal", 1)?;
    vm2.invoke(free, &[handle])?;
    ensure!(count(&mut vm2, asm2)? == 0);
    ensure!(count(&mut vm, asm)? == first);
    Ok(())
}

/// Legacy particles on the 2017.4 player: emitter and animator added to a
/// new GameObject, an explicit Emit, Simulate with force and colour
/// animation, and the particles array round-tripped.
#[test]
#[ignore = "UNITY_DATA and UNITY_QA_STATE point to the EmotionCreators (2017.4) player and isolated storage"]
fn installed_ec_legacy_particles_emit_simulate_animate() -> Result<()> {
    let data = PathBuf::from(std::env::var_os("UNITY_DATA").context("UNITY_DATA")?);
    let scratch = PathBuf::from(std::env::var_os("UNITY_QA_STATE").context("UNITY_QA_STATE")?);
    let mut vfs = crysirror_runtime::vfs::DiskVfs::new(data.parent().context("game root")?, &scratch)?;
    let client = ClientId(1);
    vfs.register(client, "unity", "legacy-particles")?;
    let config = Config { data_dir: data.file_name().and_then(|n| n.to_str()).context("data dir")?.into(), backend: Backend::Mono, canvas: None };
    let live = Live::start(prepare(config, vfs.storage(client)?, Cancellation::default())?, 0)?;
    let mut vm = live.domain.lock()?;
    let e = &live.session.as_ref().context("Mono session")?.engine;
    let go = e.managed_type(&vm, "UnityEngine.GameObject")?;
    let holder = vm.new_object(&go)?;
    std::mem::forget(vm.root(holder)?);
    let ctor = vm.find_method(go.assembly, "UnityEngine.GameObject", ".ctor", 0)?;
    vm.invoke(ctor, &[Value::Object(holder)])?;
    let add = vm.find_method(go.assembly, "UnityEngine.GameObject", "AddComponent", 1)?;
    let mut component = |vm: &mut crysirror_dotnet::clr::Runtime, name: &str| -> Result<(Value, crysirror_dotnet::clr::TypeHandle)> {
        let ty = e.managed_type(vm, name)?;
        let t = vm.type_object(&ty)?;
        let c = vm.invoke(add.clone(), &[Value::Object(holder), Value::Object(t)])?.context("AddComponent")?;
        std::mem::forget(vm.root(c.as_object()?)?);
        Ok((c, ty))
    };
    let (emitter, ety) = component(&mut vm, "UnityEngine.EllipsoidParticleEmitter")?;
    let (animator, _) = component(&mut vm, "UnityEngine.ParticleAnimator")?;
    let call = |vm: &mut crysirror_dotnet::clr::Runtime, this: &Value, ty: &str, name: &str, args: &[Value]| -> Result<Option<Value>> {
        let t = e.managed_type(vm, ty)?;
        let m = vm.find_method(t.assembly, ty, name, args.len())?;
        let mut all = vec![this.clone()];
        all.extend_from_slice(args);
        Ok(vm.invoke(m, &all)?)
    };
    const PE: &str = "UnityEngine.ParticleEmitter";
    const PA: &str = "UnityEngine.ParticleAnimator";
    // No continuous emission; 4 s lifetime; world space.
    call(&mut vm, &emitter, PE, "set_emit", &[Value::I32(0)])?;
    call(&mut vm, &emitter, PE, "set_minEnergy", &[Value::F32(4.0)])?;
    call(&mut vm, &emitter, PE, "set_maxEnergy", &[Value::F32(4.0)])?;
    let up = e.layouts.new_vec3(&mut vm, glam::Vec3::Y)?;
    call(&mut vm, &emitter, PE, "set_worldVelocity", &[up])?;
    ensure!(crate::native::math::f32_arg(&call(&mut vm, &emitter, PE, "get_minEnergy", &[])?.context("minEnergy")?)? == 4.0);
    // Emit(int) goes through Emit2.
    let emit = vm.find_method_by_signature(&ety.clone(), "Emit", &[crysirror_dotnet::clr::TypeHandle::builtin(8)]).or_else(|_| {
        let base = e.managed_type(&vm, PE)?;
        vm.find_method_by_signature(&base, "Emit", &[crysirror_dotnet::clr::TypeHandle::builtin(8)]).map_err(anyhow::Error::from)
    })?;
    vm.invoke(emit, &[emitter.clone(), Value::I32(10)])?;
    ensure!(call(&mut vm, &emitter, PE, "get_particleCount", &[])?.context("count")?.as_i32()? == 10);
    // Animator: constant downward force 1 m/s², colour keys from white to red.
    let down = e.layouts.new_vec3(&mut vm, glam::Vec3::NEG_Y)?;
    call(&mut vm, &animator, PA, "set_force", &[down])?;
    let color_ty = e.layouts.get(&mut vm, "UnityEngine.Color")?.ty;
    let mut keys = Vec::new();
    for c in [[1.0, 1.0, 1.0, 1.0], [1.0, 0.75, 0.75, 1.0], [1.0, 0.5, 0.5, 1.0], [1.0, 0.25, 0.25, 1.0], [1.0, 0.0, 0.0, 1.0]] {
        keys.push(e.layouts.make(&mut vm, "UnityEngine.Color", &c)?);
    }
    let keys = Value::Object(vm.new_array(color_ty, keys)?);
    call(&mut vm, &animator, PA, "set_colorAnimation", &[keys])?;
    call(&mut vm, &emitter, PE, "Simulate", &[Value::F32(2.0)])?;
    let particles = call(&mut vm, &emitter, PE, "get_particles", &[])?.context("particles")?;
    let list = vm.array_values(&particles)?;
    ensure!(list.len() == 10);
    let get = |vm: &crysirror_dotnet::clr::Runtime, v: &Value, n: &str| crate::native::bind::extras::get_field(vm, v, n);
    let energy = crate::native::math::f32_arg(&get(&vm, &list[0], "m_Energy")?)?;
    ensure!((energy - 2.0).abs() < 1e-4, "energy {energy}");
    let velocity = get(&vm, &list[0], "m_Velocity")?;
    let v = e.layouts.vec3(&mut vm, &velocity)?;
    ensure!((v.y - -1.0).abs() < 1e-4, "velocity {v}");
    let color = get(&vm, &list[0], "m_Color")?;
    let c = e.layouts.read(&mut vm, "UnityEngine.Color", &color)?;
    ensure!((c[1] - 0.5).abs() < 1e-4, "colour {c:?}");
    // Assigning a shorter array keeps those particles.
    let first = vm.array_values(&particles)?.into_iter().take(3).collect::<Vec<_>>();
    let pty = e.layouts.get(&mut vm, "UnityEngine.Particle")?.ty;
    let three = Value::Object(vm.new_array(pty, first)?);
    call(&mut vm, &emitter, PE, "set_particles", &[three])?;
    ensure!(call(&mut vm, &emitter, PE, "get_particleCount", &[])?.context("count")?.as_i32()? == 3);
    call(&mut vm, &emitter, PE, "Simulate", &[Value::F32(3.0)])?;
    ensure!(call(&mut vm, &emitter, PE, "get_particleCount", &[])?.context("count")?.as_i32()? == 0);
    Ok(())
}

/// 2019.4 CustomRenderTexture: managed constructor, initialization colour,
/// Initialize filling the pixels and update zones accepted.
#[test]
#[ignore = "UNITY_KKS_DATA and UNITY_QA_STATE point to the KKS player and isolated storage"]
fn installed_kks_custom_render_texture_initialize() -> Result<()> {
    let data = PathBuf::from(std::env::var_os("UNITY_KKS_DATA").context("UNITY_KKS_DATA")?);
    let scratch = PathBuf::from(std::env::var_os("UNITY_QA_STATE").context("UNITY_QA_STATE")?);
    let mut vfs = crysirror_runtime::vfs::DiskVfs::new(data.parent().context("game root")?, &scratch)?;
    let client = ClientId(1);
    vfs.register(client, "unity", "custom-render-texture")?;
    let config = Config { data_dir: data.file_name().and_then(|n| n.to_str()).context("data dir")?.into(), backend: Backend::Mono, canvas: None };
    let live = Live::start(prepare(config, vfs.storage(client)?, Cancellation::default())?, 0)?;
    let mut vm = live.domain.lock()?;
    let e = &live.session.as_ref().context("Mono session")?.engine;
    const CRT: &str = "UnityEngine.CustomRenderTexture";
    let ty = e.managed_type(&vm, CRT)?;
    let int = crysirror_dotnet::clr::TypeHandle::builtin(8);
    let ctor = vm.find_method_by_signature(&ty, ".ctor", &[int.clone(), int])?;
    let rt = vm.new_object(&ty)?;
    std::mem::forget(vm.root(rt)?);
    let rt = Value::Object(rt);
    vm.invoke(ctor, &[rt.clone(), Value::I32(4), Value::I32(2)])?;
    let call = |vm: &mut crysirror_dotnet::clr::Runtime, owner: &str, name: &str, args: &[Value]| -> Result<Option<Value>> {
        let t = e.managed_type(vm, owner)?;
        let m = vm.find_method(t.assembly, owner, name, args.len())?;
        let mut all = vec![rt.clone()];
        all.extend_from_slice(args);
        Ok(vm.invoke(m, &all)?)
    };
    ensure!(call(&mut vm, "UnityEngine.Texture", "get_width", &[])?.context("width")?.as_i32()? == 4);
    let red = e.layouts.make(&mut vm, "UnityEngine.Color", &[1.0, 0.0, 0.0, 1.0])?;
    call(&mut vm, CRT, "set_initializationColor", &[red])?;
    call(&mut vm, CRT, "Initialize", &[])?;
    let id = e.world()?.id(&rt)?;
    let pixels = e.gfx()?.textures.get(&id).context("CRT pixels")?.rgba.clone();
    ensure!(pixels.len() == 4 * 2 * 4 && pixels.chunks_exact(4).all(|p| p == [255, 0, 0, 255]), "{pixels:?}");
    ensure!(call(&mut vm, CRT, "get_cubemapFaceMask", &[])?.context("mask")?.as_i32()? == -1);
    // Zones are accepted and cleared.
    let zty = e.managed_type(&vm, "UnityEngine.CustomRenderTextureUpdateZone")?;
    let zone = crate::native::bind::text::make_struct(e, &mut vm, "UnityEngine.CustomRenderTextureUpdateZone", &[("passIndex", Value::I32(3))])?;
    let arr = Value::Object(vm.new_array(zty, vec![zone])?);
    call(&mut vm, CRT, "SetUpdateZones", &[arr])?;
    call(&mut vm, CRT, "ClearUpdateZones", &[])?;
    Ok(())
}

/// Cloth on a 2019.4 SkinnedMeshRenderer: a 3×3 sheet pinned along one
/// edge falls under gravity, keeps its pinned row and draws as a
/// simulated mesh.
#[test]
#[ignore = "UNITY_KKS_DATA and UNITY_QA_STATE point to the KKS player and isolated storage"]
fn installed_kks_cloth_sheet_hangs() -> Result<()> {
    let data = PathBuf::from(std::env::var_os("UNITY_KKS_DATA").context("UNITY_KKS_DATA")?);
    let scratch = PathBuf::from(std::env::var_os("UNITY_QA_STATE").context("UNITY_QA_STATE")?);
    let mut vfs = crysirror_runtime::vfs::DiskVfs::new(data.parent().context("game root")?, &scratch)?;
    let client = ClientId(1);
    vfs.register(client, "unity", "cloth")?;
    let config = Config { data_dir: data.file_name().and_then(|n| n.to_str()).context("data dir")?.into(), backend: Backend::Mono, canvas: None };
    let live = Live::start(prepare(config, vfs.storage(client)?, Cancellation::default())?, 0)?;
    let mut vm = live.domain.lock()?;
    let e = &live.session.as_ref().context("Mono session")?.engine;
    let call = |vm: &mut crysirror_dotnet::clr::Runtime, this: &Value, ty: &str, name: &str, args: &[Value]| -> Result<Option<Value>> {
        let t = e.managed_type(vm, ty)?;
        let m = vm.find_method(t.assembly, ty, name, args.len())?;
        let mut all = vec![this.clone()];
        all.extend_from_slice(args);
        Ok(vm.invoke(m, &all)?)
    };
    let go_ty = e.managed_type(&vm, "UnityEngine.GameObject")?;
    let go = vm.new_object(&go_ty)?;
    std::mem::forget(vm.root(go)?);
    let go = Value::Object(go);
    let ctor = vm.find_method(go_ty.assembly, "UnityEngine.GameObject", ".ctor", 0)?;
    vm.invoke(ctor, std::slice::from_ref(&go))?;
    let add = |vm: &mut crysirror_dotnet::clr::Runtime, name: &str| -> Result<Value> {
        let ty = e.managed_type(vm, name)?;
        let t = vm.type_object(&ty)?;
        let c = call(vm, &go, "UnityEngine.GameObject", "AddComponent", &[Value::Object(t)])?.context("AddComponent")?;
        std::mem::forget(vm.root(c.as_object()?)?);
        Ok(c)
    };
    // A 3×3 sheet in the XZ plane.
    let mesh_ty = e.managed_type(&vm, "UnityEngine.Mesh")?;
    let mesh = vm.new_object(&mesh_ty)?;
    std::mem::forget(vm.root(mesh)?);
    let mesh = Value::Object(mesh);
    vm.invoke(vm.find_method(mesh_ty.assembly, "UnityEngine.Mesh", ".ctor", 0)?, std::slice::from_ref(&mesh))?;
    let mut verts = Vec::new();
    for z in 0..3 {
        for x in 0..3 {
            verts.push(e.layouts.new_vec3(&mut vm, glam::Vec3::new(x as f32 * 0.5, 0.0, z as f32 * 0.5))?);
        }
    }
    let v3 = e.layouts.get(&mut vm, "UnityEngine.Vector3")?.ty;
    let verts = Value::Object(vm.new_array(v3, verts)?);
    call(&mut vm, &mesh, "UnityEngine.Mesh", "set_vertices", &[verts])?;
    let mut tris = Vec::new();
    for z in 0..2 {
        for x in 0..2 {
            let i = z * 3 + x;
            tris.extend([i, i + 3, i + 1, i + 1, i + 3, i + 4]);
        }
    }
    let int = vm.builtin("System.Int32");
    let tris = Value::Object(vm.new_array(int, tris.into_iter().map(Value::I32).collect())?);
    call(&mut vm, &mesh, "UnityEngine.Mesh", "set_triangles", &[tris])?;
    let smr = add(&mut vm, "UnityEngine.SkinnedMeshRenderer")?;
    call(&mut vm, &smr, "UnityEngine.SkinnedMeshRenderer", "set_sharedMesh", &[mesh])?;
    let cloth = add(&mut vm, "UnityEngine.Cloth")?;
    let vertices = call(&mut vm, &cloth, "UnityEngine.Cloth", "get_vertices", &[])?.context("vertices")?;
    ensure!(vm.array_values(&vertices)?.len() == 9);
    // Pin the z = 0 row; the rest is free.
    let cty = e.layouts.get(&mut vm, "UnityEngine.ClothSkinningCoefficient")?.ty;
    let mut coeff = Vec::new();
    for i in 0..9 {
        let max = if i < 3 { 0.0 } else { f32::MAX };
        coeff.push(crate::native::bind::text::make_struct(e, &mut vm, "UnityEngine.ClothSkinningCoefficient", &[("maxDistance", Value::F32(max)), ("collisionSphereDistance", Value::F32(f32::MAX))])?);
    }
    let coeff = Value::Object(vm.new_array(cty, coeff)?);
    call(&mut vm, &cloth, "UnityEngine.Cloth", "set_coefficients", &[coeff])?;
    call(&mut vm, &cloth, "UnityEngine.Cloth", "set_damping", &[Value::F32(0.5)])?;
    for _ in 0..120 {
        {
            let mut c = e.clock.lock().map_err(|_| anyhow::anyhow!("clock"))?;
            c.delta = 1.0 / 60.0;
            c.time += 1.0 / 60.0;
        }
        crate::native::bind::cloth::frame(e, &mut vm)?;
    }
    let vertices = call(&mut vm, &cloth, "UnityEngine.Cloth", "get_vertices", &[])?.context("vertices")?;
    let list = vm.array_values(&vertices)?;
    let p = |vm: &mut crysirror_dotnet::clr::Runtime, i: usize| e.layouts.vec3(vm, &list[i]);
    ensure!(p(&mut vm, 0)? == glam::Vec3::ZERO, "pinned vertex moved");
    let tip = p(&mut vm, 7)?;
    ensure!(tip.y < -0.8 && tip.distance(glam::Vec3::new(0.5, 0.0, 0.0)) <= 1.0 + 1e-3, "tip {tip}");
    let renderer = e.world()?.id(&smr)?;
    let drawn = crate::native::bind::cloth::render_mesh(e, renderer)?.context("cloth mesh")?;
    ensure!((drawn.positions[7] - tip).length() < 1e-5);
    Ok(())
}

/// A 2019.4 IAnimationJob (compiled with mcs against the KKS player) in an
/// AnimationScriptPlayable: the graph's output runs the job through its
/// reflection producer, which offsets a bound stream transform, and the
/// stream is written to the Animator hierarchy.
#[test]
#[ignore = "UNITY_KKS_DATA and UNITY_QA_STATE point to the KKS player and isolated storage; requires mcs"]
fn installed_kks_animation_job_moves_bound_transform() -> Result<()> {
    let data = PathBuf::from(std::env::var_os("UNITY_KKS_DATA").context("UNITY_KKS_DATA")?);
    let scratch = PathBuf::from(std::env::var_os("UNITY_QA_STATE").context("UNITY_QA_STATE")?);
    let managed = data.join("Managed");
    let build = scratch.join("animation-job-probe");
    std::fs::create_dir_all(&build)?;
    std::fs::write(build.join("JobProbe.cs"), r#"
using UnityEngine;
using UnityEngine.Animations;
using UnityEngine.Playables;
public struct OffsetJob : IAnimationJob {
  public TransformStreamHandle handle;
  public float offset;
  public void ProcessRootMotion(AnimationStream stream) {}
  public void ProcessAnimation(AnimationStream stream) {
    Vector3 p = handle.GetLocalPosition(stream);
    handle.SetLocalPosition(stream, p + new Vector3(offset, 0f, 0f));
  }
}
public static class JobProbe {
  public static float Run(Animator animator, Transform target) {
    PlayableGraph g = PlayableGraph.Create("probe");
    OffsetJob job = new OffsetJob();
    job.handle = animator.BindStreamTransform(target);
    job.offset = 2f;
    AnimationScriptPlayable sp = AnimationScriptPlayable.Create(g, job, 0);
    AnimationPlayableOutput output = AnimationPlayableOutput.Create(g, "out", animator);
    output.SetSourcePlayable(sp);
    g.Evaluate(0.1f);
    OffsetJob back = sp.GetJobData<OffsetJob>();
    return target.localPosition.x + back.offset * 100f;
  }
}"#)?;
    let refs = ["UnityEngine.CoreModule.dll", "UnityEngine.AnimationModule.dll"].map(|d| format!("-r:{}", managed.join(d).display()));
    ensure!(std::process::Command::new("mcs").args(["-target:library", "-nostdlib", &format!("-r:{}", managed.join("mscorlib.dll").display()), &refs[0], &refs[1], "-out:JobProbe.dll", "JobProbe.cs"]).current_dir(&build).status()?.success(), "mcs");
    let mut vfs = crysirror_runtime::vfs::DiskVfs::new(data.parent().context("game root")?, &scratch)?;
    let client = ClientId(1);
    vfs.register(client, "unity", "animation-job")?;
    let config = Config { data_dir: data.file_name().and_then(|n| n.to_str()).context("data dir")?.into(), backend: Backend::Mono, canvas: None };
    let live = Live::start(prepare(config, vfs.storage(client)?, Cancellation::default())?, 0)?;
    let mut vm = live.domain.lock()?;
    let e = &live.session.as_ref().context("Mono session")?.engine;
    let probe = vm.load_assembly(&std::fs::read(build.join("JobProbe.dll"))?)?;
    let go_ty = e.managed_type(&vm, "UnityEngine.GameObject")?;
    let go = vm.new_object(&go_ty)?;
    std::mem::forget(vm.root(go)?);
    let go = Value::Object(go);
    let ctor = vm.find_method(go_ty.assembly, "UnityEngine.GameObject", ".ctor", 0)?;
    vm.invoke(ctor, std::slice::from_ref(&go))?;
    let anim_ty = e.managed_type(&vm, "UnityEngine.Animator")?;
    let t = vm.type_object(&anim_ty)?;
    let add = vm.find_method(go_ty.assembly, "UnityEngine.GameObject", "AddComponent", 1)?;
    let animator = vm.invoke(add, &[go.clone(), Value::Object(t)])?.context("AddComponent")?;
    std::mem::forget(vm.root(animator.as_object()?)?);
    let get_tr = vm.find_method(go_ty.assembly, "UnityEngine.GameObject", "get_transform", 0)?;
    let transform = vm.invoke(get_tr, std::slice::from_ref(&go))?.context("transform")?;
    let run = vm.find_method(probe, "JobProbe", "Run", 2)?;
    let r = crate::native::math::f32_arg(&vm.invoke(run, &[animator, transform])?.context("result")?)?;
    // 2 from the job's write-back, 200 from the job data read back.
    ensure!((r - 202.0).abs() < 1e-4, "{r}");
    Ok(())
}

/// Exercise the installed getter through the managed dispatch table. No
/// serialized field exists for the result of the previous render pass.
#[test]
#[ignore = "requires UNITY_DATA and isolated UNITY_QA_STATE"]
fn installed_renderer_visibility() -> Result<()> {
    let data = PathBuf::from(std::env::var_os("UNITY_DATA").context("UNITY_DATA")?);
    let scratch = PathBuf::from(std::env::var_os("UNITY_QA_STATE").context("UNITY_QA_STATE")?);
    let mut vfs = crysirror_runtime::vfs::DiskVfs::new(data.parent().context("game root")?, &scratch)?;
    let client = ClientId(1);
    vfs.register(client, "unity", "renderer-visibility")?;
    let config = Config { data_dir: data.file_name().and_then(|n| n.to_str()).context("data dir")?.into(), backend: Backend::Mono, canvas: None };
    let live = Live::start(prepare(config, vfs.storage(client)?, Cancellation::default())?, 0)?;
    let mut vm = live.domain.lock()?;
    let e = &live.session.as_ref().context("Mono session")?.engine;
    let go = e.managed_type(&vm, "UnityEngine.GameObject")?;
    let holder = vm.new_object(&go)?;
    let _root = vm.root(holder)?;
    let ctor = vm.find_method(go.assembly, "UnityEngine.GameObject", ".ctor", 0)?;
    vm.invoke(ctor, &[Value::Object(holder)])?;
    let add = vm.find_method(go.assembly, "UnityEngine.GameObject", "AddComponent", 1)?;
    let ty = e.managed_type(&vm, "UnityEngine.MeshRenderer")?;
    let t = vm.type_object(&ty)?;
    let obj = vm.invoke(add, &[Value::Object(holder), Value::Object(t)])?.context("renderer")?;
    let id = e.world()?.id(&obj)?;
    let renderer = e.managed_type(&vm, "UnityEngine.Renderer")?;
    let getter = vm.find_method(renderer.assembly, "UnityEngine.Renderer", "get_isVisible", 0)?;
    let mut read = || vm.invoke(getter.clone(), std::slice::from_ref(&obj));
    assert_eq!(read()?, Some(Value::I32(0)));
    e.gfx()?.visible_world.insert(id);
    assert_eq!(read()?, Some(Value::I32(1)));
    e.gfx()?.visible_world.clear();
    e.gfx()?.visible_sprites.insert(id);
    assert_eq!(read()?, Some(Value::I32(1)));
    e.gfx()?.visible_sprites.clear();
    assert_eq!(read()?, Some(Value::I32(0)));
    Ok(())
}
