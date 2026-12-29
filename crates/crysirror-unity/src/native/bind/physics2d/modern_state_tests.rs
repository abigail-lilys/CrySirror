// SPDX-License-Identifier: MPL-2.0
use super::*;
use crate::native::{bind, session};
use anyhow::Context;
use std::{env, fs, path::PathBuf};

#[test]
#[ignore = "exact official 2023.1–2023.2 and Unity 6 Linux x64 Mono assemblies"]
fn original_modern_rigidbody2d_immediate_state_and_fixed_publication() -> anyhow::Result<()> {
    let version = env::var("UNITY_FRAMEWORK_VERSION")?;
    let dir = PathBuf::from(env::var("UNITY_FRAMEWORK_DIR")?);
    let mut vm = Runtime::with_game_config(Default::default());
    for f in ["mscorlib.dll", "netstandard.dll"] {
        if dir.join(f).is_file() {
            vm.load_assembly(&fs::read(dir.join(f))?)?;
        }
    }
    vm.load_assembly(&fs::read(dir.join("UnityEngine.CoreModule.dll"))?)?;
    let asm = vm.load_assembly(&fs::read(dir.join("UnityEngine.Physics2DModule.dll"))?)?;
    let e = session::empty_engine_for_target(&version, [320, 180], Some(24));
    e.clock
        .lock()
        .map_err(|_| anyhow::anyhow!("fixture clock"))?
        .fixed_delta = 0.02;
    bind::install(&mut vm, &e);
    let scene = e.world()?.new_scene("State", "Body.unity", 0);
    e.world()?.active_scene = scene;
    let go = bind::core::create_game_object(&e, &mut vm, None, "Immediate Rigidbody2D", false)?;
    let body = vm.find_type(asm, RB)?;
    let id = bind::core::add_component(&e, &mut vm, go, &body)?;
    let circle = vm.find_type(asm, "UnityEngine.CircleCollider2D")?;
    let collider = bind::core::add_component(&e, &mut vm, go, &circle)?;
    bind::props::update_fields(&e, collider, |f| {
        bind::props::set_field(f, "m_Offset", managed::Value::Floats(vec![0.75, -0.25]));
    })?;
    bind::props::update_fields(&e, id, |f| {
        bind::props::set_field(f, "m_GravityScale", managed::Value::Float(0.0));
    })?;
    let (tr, obj) = {
        let w = e.world()?;
        (w.transform_of(go)?, w.wrapper(id)?)
    };
    e.world()?
        .set_world_position(tr, Vec3::new(2.0, -5.0, 3.0))?;
    let call = |vm: &mut Runtime, name: &str, a: Option<Value>| -> anyhow::Result<Option<Value>> {
        let h = vm.find_method(asm, RB, name, usize::from(a.is_some()))?;
        assert!(
            vm.assembly(asm)?.method(h.token)?.body.is_some(),
            "original public CIL ({version} {name})"
        );
        let mut args = vec![obj.clone()];
        args.extend(a);
        Ok(vm.invoke(h, &args)?)
    };
    let vec_call = |vm: &mut Runtime, name, arg: Option<Vec2>| -> anyhow::Result<Vec2> {
        let arg = arg.map(|v| e.layouts.new_vec2(vm, v)).transpose()?;
        let v = call(vm, name, arg)?.context("original Vector2 result")?;
        Ok(e.layouts.vec2(vm, &v)?)
    };
    let vec_write = |vm: &mut Runtime, name, v: Vec2| -> anyhow::Result<()> {
        let arg = e.layouts.new_vec2(vm, v)?;
        assert_eq!(call(vm, name, Some(arg))?, None);
        Ok(())
    };
    let get_float = |vm: &mut Runtime, name| -> anyhow::Result<f32> {
        let Some(Value::F32(v)) = call(vm, name, None)? else {
            anyhow::bail!("expected float")
        };
        Ok(v)
    };
    let get_bool = |vm: &mut Runtime, name| -> anyhow::Result<bool> {
        let v = call(vm, name, None)?.context("expected bool")?;
        Ok(v.as_i32()? != 0)
    };
    let write = |vm: &mut Runtime, name, v| -> anyhow::Result<()> {
        assert_eq!(call(vm, name, v)?, None);
        Ok(())
    };
    let near = |v: Vec2, target: Vec2| {
        assert!(v.distance(target) < 2e-5, "{version}: {v:?} ≠ {target:?}");
    };
    let close =
        |v: f32, target: f32| assert!((v - target).abs() < 2e-5, "{version}: {v} ≠ {target}");
    let (linear_get, linear_set) = if version.starts_with("2023.") {
        ("get_velocity", "set_velocity")
    } else {
        ("get_linearVelocity", "set_linearVelocity")
    };

    near(
        vec_call(&mut vm, "get_position", None)?,
        Vec2::new(2.0, -5.0),
    );
    vec_write(&mut vm, "set_position", Vec2::new(7.0, -2.0))?;
    write(&mut vm, "set_rotation", Some(Value::F32(90.0)))?;
    near(
        vec_call(&mut vm, "get_position", None)?,
        Vec2::new(7.0, -2.0),
    );
    close(get_float(&mut vm, "get_rotation")?, 90.0);
    assert_eq!(e.world()?.world_position(tr)?, Vec3::new(2.0, -5.0, 3.0));
    assert_eq!(e.world()?.world_rotation(tr)?, Quat::IDENTITY);
    near(
        vec_call(&mut vm, "GetRelativePoint", Some(Vec2::new(2.0, -1.0)))?,
        Vec2::new(8.0, 0.0),
    );
    let center = vec_call(&mut vm, "get_worldCenterOfMass", None)?;
    near(center, Vec2::new(7.25, -1.25));

    let v = Vec2::new(3.0, -2.5);
    vec_write(&mut vm, linear_set, v)?;
    write(&mut vm, "set_angularVelocity", Some(Value::F32(-60.0)))?;
    near(vec_call(&mut vm, linear_get, None)?, v);
    close(get_float(&mut vm, "get_angularVelocity")?, -60.0);
    near(vec_call(&mut vm, "GetPointVelocity", Some(center))?, v);
    write(&mut vm, "Sleep", None)?;
    assert!(get_bool(&mut vm, "IsSleeping")? && !get_bool(&mut vm, "IsAwake")?);
    near(vec_call(&mut vm, linear_get, None)?, Vec2::ZERO);
    close(get_float(&mut vm, "get_angularVelocity")?, 0.0);
    write(&mut vm, "WakeUp", None)?;
    assert!(get_bool(&mut vm, "IsAwake")?);
    near(vec_call(&mut vm, linear_get, None)?, Vec2::ZERO);

    write(&mut vm, "Sleep", None)?;
    vec_write(&mut vm, "set_position", Vec2::new(8.5, -2.0))?;
    assert!(!get_bool(&mut vm, "IsSleeping")?);
    write(&mut vm, "Sleep", None)?;
    write(&mut vm, "set_rotation", Some(Value::F32(30.0)))?;
    assert!(!get_bool(&mut vm, "IsSleeping")?);
    write(&mut vm, "Sleep", None)?;
    vec_write(&mut vm, linear_set, Vec2::ZERO)?;
    assert!(get_bool(&mut vm, "IsSleeping")?);
    vec_write(&mut vm, linear_set, Vec2::X)?;
    assert!(get_bool(&mut vm, "IsAwake")?);
    write(&mut vm, "Sleep", None)?;
    write(&mut vm, "set_angularVelocity", Some(Value::F32(0.0)))?;
    assert!(get_bool(&mut vm, "IsSleeping")?);
    write(&mut vm, "set_angularVelocity", Some(Value::F32(30.0)))?;
    assert!(get_bool(&mut vm, "IsAwake")?);
    write(&mut vm, "set_angularVelocity", Some(Value::F32(0.0)))?;
    assert_eq!(e.world()?.world_position(tr)?, Vec3::new(2.0, -5.0, 3.0));

    crate::native::bind::physics2d::fixed(&e, &mut vm)?;
    assert!(
        e.world()?
            .world_position(tr)?
            .distance(Vec3::new(8.5, -2.0, 3.0))
            < 2e-5
    );
    close(angle_of(e.world()?.world_rotation(tr)?).to_degrees(), 30.0);
    println!(
        "{version}: original state and sleep/wake wrappers preserve solver/Transform timing, verified fixed publication"
    );
    Ok(())
}
