// SPDX-License-Identifier: MPL-2.0
use super::*;
use crate::{
    managed::Fields,
    native::{bind, classes::RAY_TRACING_SHADER, session},
};
use Value::I32 as N;

#[test]
#[ignore = "needs original CoreModule"]
fn original_ray_shader_state() -> anyhow::Result<()> {
    let dir = std::path::PathBuf::from(std::env::var("UNITY_FRAMEWORK_DIR")?);
    let mut vm = Runtime::with_game_config(Default::default());
    for name in [
        "mscorlib",
        "netstandard",
        "Unity.Scripting",
        "UnityEngine.SharedInternalsModule",
        "UnityEngine.ManagedKernelModule",
        "UnityEngine.ScriptingModule",
        "UnityEngine.CoreModule",
    ] {
        let path = dir.join(format!("{name}.dll"));
        if path.is_file() {
            vm.load_assembly(&std::fs::read(path)?)?;
        }
    }
    let e = session::empty_engine_for_target(
        &std::env::var("UNITY_FRAMEWORK_VERSION")?,
        [32, 32],
        Some(24),
    );
    bind::install(&mut vm, &e);
    let ty = e
        .managed_type(&vm, SHADER_STD)
        .or_else(|_| e.managed_type(&vm, SHADER_EXP))?;
    let name = vm.type_name(&ty)?;
    let make = |vm: &mut Runtime| -> anyhow::Result<_> {
        let h = vm.new_object(&ty)?;
        let row = |renderer, global: &str| {
            Param::Struct(Fields(vec![
                ("targetRenderer".into(), Param::Int(renderer)),
                (
                    "globalKeywords".into(),
                    Param::Array(vec![Param::String(global.into())]),
                ),
                (
                    "localKeywords".into(),
                    Param::Array(vec![Param::String("FAST".into())]),
                ),
                (
                    "dynamicKeywords".into(),
                    Param::Array(vec![Param::String("FAST".into())]),
                ),
            ]))
        };
        let fields = Fields(vec![(
            "variants".into(),
            Param::Array(vec![row(18, "OTHER"), row(2, "SUN")]),
        )]);
        let id = bind::material::new_asset(&e, vm, h, RAY_TRACING_SHADER, "Rays", fields)?;
        Ok((id, Value::Object(h)))
    };
    let (id, obj) = make(&mut vm)?;
    let (_, other) = make(&mut vm)?;
    let call = |vm: &mut Runtime, m: &str, args: &[Value]| {
        let method = vm.find_method(ty.assembly, &name, m, args.len() - 1)?;
        vm.invoke(method, args)
    };
    for (buffer, method) in [
        ("UnityEngine.ComputeBuffer", "SetConstantComputeBuffer"),
        ("UnityEngine.GraphicsBuffer", "SetConstantGraphicsBuffer"),
    ] {
        let bt = e.managed_type(&vm, buffer)?;
        let h = vm.new_object(&bt)?;
        let ptr = compute::new_buffer(&e, &mut vm, 8, 4, 512)?;
        vm.set_field(h, "m_Ptr", Value::NativeInt(ptr))?;
        let (base, _) = compute::batch_range(&e, ptr as u32, 0, 0)?;
        vm.write_native(base + 16, &0x3456789au32.to_le_bytes())?;
        call(
            &mut vm,
            method,
            &[obj.clone(), N(17), Value::Object(h), N(16), N(4)],
        )?;
        let range = e.gfx()?.compute_constants[&(id, 17)];
        assert_eq!(compute::words(&e, &mut vm, range)?, Some(vec![0x3456789a]));
        vm.write_native(base + 16, &29u32.to_le_bytes())?;
        assert_eq!(compute::words(&e, &mut vm, range)?, Some(vec![29]));
        let handle = if e.since(2023, 1) && buffer.ends_with("GraphicsBuffer") {
            let handle = compute::modern::handle(&e, &mut vm, ptr)?;
            call(
                &mut vm,
                "SetGraphicsBufferHandle",
                &[obj.clone(), N(42), handle.clone()],
            )?;
            assert_eq!(
                e.gfx()?.compute_params[&id]["buffer.42"],
                Param::Int(ptr as i64)
            );
            Some(handle)
        } else {
            None
        };
        vm.invoke_static(bt.assembly, buffer, "DestroyBuffer", &[Value::Object(h)])?;
        assert!(compute::words(&e, &mut vm, range)?.is_none());
        if let Some(handle) = handle {
            call(
                &mut vm,
                "SetGraphicsBufferHandle",
                &[obj.clone(), N(42), handle],
            )?;
            assert_eq!(e.gfx()?.compute_params[&id]["buffer.42"], Param::Int(0));
        }
    }
    if e.since(2023, 1) {
        let rt = e.managed_type(&vm, AS_STD)?;
        let settings = e.managed_type(&vm, &format!("{AS_STD}/Settings"))?;
        let desc = vm.default_value(&settings)?;
        let p = vm
            .invoke_static(rt.assembly, AS_STD, "Create", &[desc])?
            .unwrap();
        let raw = p.as_native_int()?;
        let h = vm.new_object(&rt)?;
        vm.set_field(h, "m_Ptr", p)?;
        let binding = Value::Object(h);
        let cs = "UnityEngine.ComputeShader";
        let ct = e.managed_type(&vm, cs)?;
        let c = vm.new_object(&ct)?;
        let cid = bind::material::new_asset(&e, &mut vm, c, 72, "Kernel", Fields::default())?;
        let attach = vm.find_method(
            ct.assembly,
            cs,
            "Internal_SetRayTracingAccelerationStructure",
            3,
        )?;
        vm.invoke(attach, &[Value::Object(c), N(3), N(50), binding.clone()])?;
        let int = vm.builtin("System.Int32");
        let attach =
            vm.find_method_by_signature(&ty, "SetAccelerationStructure", &[int, rt.clone()])?;
        vm.invoke(attach, &[obj.clone(), N(50), binding.clone()])?;
        if e.since(2023, 2) {
            vm.invoke_static(
                rt.assembly,
                "UnityEngine.Shader",
                "SetGlobalRayTracingAccelerationStructureImpl",
                &[N(50), binding.clone()],
            )?;
            assert_eq!(e.gfx()?.acceleration_bindings[&(None, 50)], raw);
        }
        assert_eq!(e.gfx()?.acceleration_bindings[&(Some((id, 0)), 50)], raw);
        assert_eq!(e.gfx()?.acceleration_bindings[&(Some((cid, 3)), 50)], raw);
        e.gfx()?.forget_asset(cid, 72);
        assert!(
            !e.gfx()?
                .acceleration_bindings
                .contains_key(&(Some((cid, 3)), 50))
        );
        assert_eq!(e.gfx()?.acceleration_bindings[&(Some((id, 0)), 50)], raw);
        vm.invoke_static(rt.assembly, AS_STD, "Destroy", &[binding])?;
        assert!(e.gfx()?.acceleration_bindings.is_empty());
        if e.since(6000, 0) {
            let mat = e.managed_type(&vm, "UnityEngine.Material")?;
            let mat_obj = vm.new_object(&mat)?;
            let mid =
                bind::material::new_asset(&e, &mut vm, mat_obj, 21, "Mat", Fields::default())?;
            let sh = e.managed_type(&vm, "UnityEngine.Shader")?;
            let mut f = Fields::default();
            let pass = Param::Struct(Fields(vec![(
                "m_HasInstancingVariant".into(),
                Param::Bool(true),
            )]));
            let sub = Param::Struct(Fields(vec![("m_Passes".into(), Param::Array(vec![pass]))]));
            props::set_field(&mut f, "m_ParsedForm.m_SubShaders", Param::Array(vec![sub]));
            let sh_obj = vm.new_object(&sh)?;
            let sid = bind::material::new_asset(&e, &mut vm, sh_obj, 48, "Instanced", f)?;
            let check = |vm: &mut Runtime| {
                vm.invoke_static(
                    rt.assembly,
                    AS_STD,
                    "CheckMaterialEnablesInstancing",
                    &[Value::Object(mat_obj)],
                )
            };
            assert_eq!(check(&mut vm)?, Some(N(1)));
            bind::material::update_material(&e, &mut vm, mid, |m| m.shader = Some(sid))?;
            assert_eq!(check(&mut vm)?, Some(N(0)));
            let set = vm.find_method(
                mat.assembly,
                "UnityEngine.Material",
                "set_enableInstancing",
                1,
            )?;
            vm.invoke(set, &[Value::Object(mat_obj), N(1)])?;
            assert_eq!(check(&mut vm)?, Some(N(1)));
        }
    }
    if !e.since(6000, 3) {
        return Ok(());
    }
    let keys = crate::player_bindings::string_array(
        &mut vm,
        ["FAST", "OTHER", "FAST", "SUN"]
            .into_iter()
            .map(str::to_owned),
    )?;
    call(&mut vm, "SetShaderKeywords", &[obj.clone(), keys])?;
    let get = |vm: &mut Runtime, key: &str, obj: &Value| -> anyhow::Result<_> {
        let array = call(vm, key, std::slice::from_ref(obj))?.unwrap();
        Ok(vm.array_values(&array)?)
    };
    let names = get(&mut vm, "GetShaderKeywords", &obj)?;
    assert_eq!(names.len(), 2);
    assert_eq!(text(&mut vm, &names[0])?, "SUN");
    let keys = get(&mut vm, "GetEnabledKeywords", &obj)?;
    assert_eq!(keys.len(), 2);
    let fast = keys[1].clone();
    assert_eq!(member(&vm, &fast, "m_Index")?, N(1));
    call(
        &mut vm,
        "EnableLocalKeyword",
        &[other.clone(), fast.clone()],
    )?;
    assert!(get(&mut vm, "GetEnabledKeywords", &other)?.is_empty());
    call(
        &mut vm,
        "DisableLocalKeyword",
        &[obj.clone(), keys[0].clone()],
    )?;
    let stable = get(&mut vm, "GetEnabledKeywords", &obj)?;
    assert_eq!(member(&vm, &stable[0], "m_Index")?, N(1));
    call(
        &mut vm,
        "SetLocalKeyword",
        &[obj.clone(), fast.clone(), N(0)],
    )?;
    assert_eq!(
        call(
            &mut vm,
            "IsLocalKeywordEnabled",
            &[obj.clone(), fast.clone()]
        )?,
        Some(N(0))
    );
    let local = e.managed_type(&vm, "UnityEngine.Rendering.LocalKeyword")?;
    let array = Value::Object(vm.new_array(local, vec![fast])?);
    call(&mut vm, "SetEnabledKeywords", &[obj.clone(), array])?;
    for (m, expected) in [
        ("IsKeywordEnabled", Some(N(1))),
        ("DisableKeyword", None),
        ("IsKeywordEnabled", Some(N(0))),
        ("EnableKeyword", None),
        ("IsKeywordEnabled", Some(N(1))),
    ] {
        let string = vm.builtin("System.String");
        let method = vm.find_method_by_signature(&ty, m, &[string])?;
        let n = Value::Object(vm.string("FAST")?);
        assert_eq!(vm.invoke(method, &[obj.clone(), n])?, expected);
    }
    e.gfx()?.forget_asset(id, RAY_TRACING_SHADER);
    assert!(!e.gfx()?.compute_keywords.contains_key(&id));
    assert!(!e.gfx()?.compute_params.contains_key(&id));
    assert!(!e.gfx()?.compute_constants.keys().any(|k| k.0 == id));
    Ok(())
}
