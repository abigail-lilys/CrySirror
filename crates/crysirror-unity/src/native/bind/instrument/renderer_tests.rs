// SPDX-License-Identifier: MPL-2.0
use crate::native::{bind, session};
use crysirror_dotnet::clr::{Runtime, Value};
use std::{env, fs, path::PathBuf};

#[test]
#[ignore = "requires installed original Mono UnityEngine modules"]
fn original_renderer_group_and_buffer_identity() -> anyhow::Result<()> {
    let dir = PathBuf::from(env::var("UNITY_FRAMEWORK_DIR")?);
    let version = env::var("UNITY_FRAMEWORK_VERSION")?;
    let mut vm = Runtime::with_game_config(Default::default());
    for name in ["mscorlib", "netstandard", "UnityEngine.ScriptingModule"] {
        let file = dir.join(format!("{name}.dll"));
        if file.is_file() {
            vm.load_assembly(&fs::read(file)?)?;
        }
    }
    let asm = vm.load_assembly(&fs::read(dir.join("UnityEngine.CoreModule.dll"))?)?;
    let e = session::empty_engine_for_target(&version, [800, 600], Some(24));
    bind::install(&mut vm, &e);
    let scene = e.world()?.new_scene("Render", "Render.unity", 0);
    e.world()?.active_scene = scene;
    let go = bind::core::create_game_object(&e, &mut vm, None, "Actor", false)?;
    let component = |vm: &mut Runtime, name: &str| -> anyhow::Result<Value> {
        let ty = vm.find_type(asm, name)?;
        let id = bind::core::add_component(&e, vm, go, &ty)?;
        Ok(e.world()?.wrapper(id)?)
    };
    let group = component(&mut vm, "UnityEngine.LODGroup")?;
    let mesh = component(&mut vm, "UnityEngine.MeshRenderer")?;
    let renderer = vm.find_type(asm, "UnityEngine.Renderer")?;
    let lod = vm.find_type(asm, "UnityEngine.LOD")?;
    let mut level = vm.default_value(&lod)?;
    let refs = vm.new_array(renderer, vec![mesh.clone(), Value::Null])?;
    let Value::Struct(ref mut row) = level else {
        panic!()
    };
    for (f, value) in row.fields.iter_mut() {
        *value = match vm.assembly(f.assembly)?.field(f.token)?.name.as_str() {
            "screenRelativeTransitionHeight" => Value::F32(0.75),
            "fadeTransitionWidth" => Value::F32(0.25),
            "renderers" => Value::Object(refs),
            _ => continue,
        };
    }
    let levels = vm.new_array(lod, vec![level])?;
    let set = vm.find_method(asm, "UnityEngine.LODGroup", "SetLODs", 1)?;
    let get = vm.find_method(asm, "UnityEngine.LODGroup", "GetLODs", 0)?;
    vm.invoke(set, &[group.clone(), Value::Object(levels)])?;
    let result = vm.invoke(get, &[group])?.unwrap();
    let saved = vm.array_values(&result)?;
    assert_eq!(saved.len(), 1);
    for (key, expected) in [
        ("screenRelativeTransitionHeight", 0.75),
        ("fadeTransitionWidth", 0.25),
    ] {
        assert_eq!(
            bind::extras::get_field(&vm, &saved[0], key)?,
            Value::F32(expected)
        );
    }
    let objects = bind::extras::get_field(&vm, &saved[0], "renderers")?;
    assert_eq!(vm.array_values(&objects)?, vec![mesh, Value::Null]);
    let cb = "UnityEngine.Rendering.CommandBuffer";
    let ty = vm.find_type(asm, cb)?;
    let ctor = vm.find_method(asm, cb, ".ctor", 0)?;
    let first = vm.new_object(&ty)?;
    let _first = vm.root(first)?;
    let second = vm.new_object(&ty)?;
    let _second = vm.root(second)?;
    let buffers = [Value::Object(first), Value::Object(second)];
    for buffer in &buffers {
        vm.invoke(ctor.clone(), std::slice::from_ref(buffer))?;
    }
    for owner in ["UnityEngine.Camera", "UnityEngine.Light"] {
        let obj = component(&mut vm, owner)?;
        let add = vm.find_method(asm, owner, "AddCommandBuffer", 2)?;
        let get = vm.find_method(asm, owner, "GetCommandBuffers", 1)?;
        let remove = vm.find_method(asm, owner, "RemoveCommandBuffer", 2)?;
        let clear = vm.find_method(asm, owner, "RemoveCommandBuffers", 1)?;
        let ev = Value::I32(0);
        for buffer in &buffers {
            vm.invoke(add.clone(), &[obj.clone(), ev.clone(), buffer.clone()])?;
        }
        let query = |vm: &mut Runtime, event: i32| -> anyhow::Result<Vec<Value>> {
            let v = vm
                .invoke(get.clone(), &[obj.clone(), Value::I32(event)])?
                .unwrap();
            Ok(vm.array_values(&v)?)
        };
        assert_eq!(query(&mut vm, 0)?, buffers);
        assert!(query(&mut vm, 1)?.is_empty());
        vm.invoke(remove, &[obj.clone(), ev.clone(), buffers[0].clone()])?;
        assert_eq!(query(&mut vm, 0)?, buffers[1..]);
        vm.invoke(clear, &[obj.clone(), ev])?;
        assert!(query(&mut vm, 0)?.is_empty());
    }
    Ok(())
}
