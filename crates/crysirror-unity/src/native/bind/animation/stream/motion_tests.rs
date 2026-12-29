// SPDX-License-Identifier: MPL-2.0
use super::*;
use crate::native::{bind, session};
use crysirror_dotnet::clr::value::ManagedByRef;
use std::{env, fs, path::PathBuf};

#[test]
#[ignore = "requires original 2020–6000 Linux Mono assemblies"]
fn original_lts_animation_motion() -> anyhow::Result<()> {
    let mut vm = Runtime::with_game_config(Default::default());
    let dir = PathBuf::from(env::var("UNITY_FRAMEWORK_DIR")?);
    let version = env::var("UNITY_FRAMEWORK_VERSION")?;
    vm.load_assembly(&fs::read(dir.join("UnityEngine.CoreModule.dll"))?)?;
    let asm = vm.load_assembly(&fs::read(dir.join("UnityEngine.AnimationModule.dll"))?)?;
    let e = session::empty_engine_for_target(&version, [64, 64], Some(24));
    bind::install(&mut vm, &e);
    let scene = e.world()?.new_scene("Motion", "Motion.unity", 0);
    e.world()?.active_scene = scene;
    let go = bind::core::create_game_object(&e, &mut vm, None, "root", false)?;
    let animator_ty = vm.find_type(asm, "UnityEngine.Animator")?;
    let animator = bind::core::add_component(&e, &mut vm, go, &animator_ty)?;
    let dst = new_stream(&e, animator, 0.5)?;
    let src = new_stream(&e, animator, 0.25)?;
    let linear = Vec3::new(-1., 2., 0.);
    let angular = Vec3::new(0., 3., 4.);
    stream(&e, src, |s| {
        s.velocity = linear;
        s.angular_velocity = angular;
    })?;
    stream(&e, dst, |s| {
        s.velocity = Vec3::X;
        s.inputs.push((src, 0.75));
    })?;
    let name = "UnityEngine.Animations.AnimationStream";
    let ty = vm.find_type(asm, name)?;
    let target = stream_value(&e, &mut vm, dst)?;
    let receiver = Value::ByRef(ManagedByRef::Boxed(vm.box_value(target, &ty)?.as_object()?));
    let source = stream_value(&e, &mut vm, src)?;
    let copy = vm.find_method(asm, name, "CopyAnimationStreamMotion", 1)?;
    let get = |vm: &mut Runtime, method: &str| -> anyhow::Result<Value> {
        let m = vm.find_method(asm, name, method, 0)?;
        Ok(vm
            .invoke(m, std::slice::from_ref(&receiver))?
            .expect("getter"))
    };
    props::update_fields(&e, animator, |f| {
        props::set_field(f, "m_ApplyRootMotion", crate::managed::Value::Bool(false))
    })?;
    vm.invoke(copy.clone(), &[receiver.clone(), source.clone()])?;
    let before = get(&mut vm, "get_velocity")?;
    assert_eq!(e.layouts.vec3(&mut vm, &before)?, Vec3::ZERO);
    let set = vm.find_method(asm, name, "set_velocity", 1)?;
    let ignored = e.layouts.new_vec3(&mut vm, Vec3::Y)?;
    vm.invoke(set, &[receiver.clone(), ignored])?;
    props::update_fields(&e, animator, |f| {
        props::set_field(f, "m_ApplyRootMotion", crate::managed::Value::Bool(true))
    })?;
    let unchanged = get(&mut vm, "get_velocity")?;
    assert_eq!(e.layouts.vec3(&mut vm, &unchanged)?, Vec3::X);
    vm.invoke(copy.clone(), &[receiver.clone(), source])?;
    let after = get(&mut vm, "get_velocity")?;
    let spin = get(&mut vm, "get_angularVelocity")?;
    assert_eq!(e.layouts.vec3(&mut vm, &after)?, linear);
    assert_eq!(e.layouts.vec3(&mut vm, &spin)?, angular);
    assert_eq!(get(&mut vm, "get_deltaTime")?, Value::F32(0.5));
    assert_eq!(get(&mut vm, "get_inputStreamCount")?, Value::I32(1));
    let invalid = vm.default_value(&ty)?;
    assert!(vm.invoke(copy, &[receiver, invalid]).is_err());
    free_stream(&e, dst)?;
    free_stream(&e, src)?;
    Ok(())
}
