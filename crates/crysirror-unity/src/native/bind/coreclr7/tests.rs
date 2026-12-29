// SPDX-License-Identifier: MPL-2.0
use super::*;
use crate::native::{Clock, bind, session::empty_engine_for_target};
use anyhow::{Context, Result, ensure};
use std::{env, fs, path::PathBuf};

fn modules() -> Result<(Runtime, usize)> {
    let dir = PathBuf::from(env::var("UNITY_FRAMEWORK_DIR")?);
    let mut vm = Runtime::with_game_config(Default::default());
    for dep in [
        "Unity.Scripting",
        "UnityEngine.ScriptingModule",
        "UnityEngine.TypeRegistryModule",
        "UnityEngine.ManagedKernelModule",
    ] {
        vm.load_assembly(&fs::read(dir.join(format!("{dep}.dll")))?)?;
    }
    let module = vm.load_assembly(&fs::read(dir.join("UnityEngine.CoreModule.dll"))?)?;
    ensure!(is_core(vm.assembly(module)?));
    Ok((vm, module))
}

#[test]
#[ignore = "official 7000.0.0b2 Linux CoreCLR Managed directory"]
fn original_public_screen_and_settings() -> Result<()> {
    let (mut vm, module) = modules()?;
    let e = empty_engine_for_target(VERSION, [701, 443], Some(24));
    bind::install(&mut vm, &e);
    for size in [[701, 443], [1253, 807]] {
        *e.screen.lock().unwrap() = size;
        for (name, expected) in [("get_width", size[0]), ("get_height", size[1])] {
            ensure!(!vm.has_exact_binding(&MethodKey::new(SCREEN, name, &[], true)));
            ensure!(vm.has_exact_binding(&MethodKey::new(
                SCREEN,
                format!("{name}_Injected"),
                &[],
                true
            )));
            let handle = vm.find_method(module, SCREEN, name, 0)?;
            assert_eq!(
                vm.invoke(handle, &[])?.context(name)?.as_i32()?,
                expected as i32
            );
        }
    }
    for (suffix, values) in [
        ("targetFrameRate", [73, 144, -1]),
        ("runInBackground", [1, 0, 1]),
    ] {
        let get = vm.find_method(module, APP, &format!("get_{suffix}"), 0)?;
        let set = vm.find_method(module, APP, &format!("set_{suffix}"), 1)?;
        for v in values {
            ensure!(vm.invoke(set.clone(), &[Value::I32(v)])?.is_none());
            assert_eq!(vm.invoke(get.clone(), &[])?.context(suffix)?.as_i32()?, v);
            let s = e.settings()?;
            assert_eq!(
                if suffix == "targetFrameRate" {
                    s.target_frame_rate
                } else {
                    i32::from(s.run_in_background)
                },
                v
            );
        }
    }
    let bad = vm.find_method(module, APP, "set_targetFrameRate_Injected", 2)?;
    assert!(
        vm.invoke(bad, &[Value::I32(1), Value::NativeInt(0)])
            .is_err()
    );
    assert_eq!(e.settings()?.target_frame_rate, -1);
    Ok(())
}

#[test]
#[ignore = "official 7000.0.0b2 Linux CoreCLR Managed directory"]
fn original_public_clock() -> Result<()> {
    let (mut vm, module) = modules()?;
    let e = empty_engine_for_target(VERSION, [640, 480], Some(24));
    bind::install(&mut vm, &e);
    let base = (1u64 << 26) as f64 + 0.125;
    *e.clock.lock().unwrap() = Clock {
        time: base,
        fixed_time: base,
        level_load_time: base - 1.0,
        unscaled_time: base * 2.0,
        fixed_unscaled_time: base * 2.0,
        fixed_delta: 0.125,
        maximum_delta: 0.5,
        ..Default::default()
    };
    let set = vm.find_method(module, TIME, "set_timeScale", 1)?;
    vm.invoke(set.clone(), &[Value::F32(0.5)])?;
    e.clock.lock().unwrap().advance_frame(500, 750);
    let read = |vm: &mut Runtime, name: &str| -> Result<Value> {
        let method = vm.find_method(module, TIME, &format!("get_{name}"), 0)?;
        vm.invoke(method, &[])?.with_context(|| name.to_owned())
    };
    for (name, value) in [
        ("time", base + 0.25),
        ("fixedTime", base),
        ("unscaledTime", base * 2.0 + 0.5),
        ("fixedUnscaledTime", base * 2.0),
        ("realtimeSinceStartup", 0.75),
        ("timeSinceLevelLoad", 1.25),
    ] {
        assert_eq!(read(&mut vm, name)?.as_f32()?, value as f32, "{name}");
        assert_eq!(
            read(&mut vm, &format!("{name}AsDouble"))?.as_f64()?,
            value,
            "{name}AsDouble"
        );
    }
    for (name, value) in [
        ("timeScale", 0.5),
        ("deltaTime", 0.25),
        ("fixedDeltaTime", 0.125),
        ("fixedUnscaledDeltaTime", 0.25),
        ("unscaledDeltaTime", 0.5),
        ("maximumDeltaTime", 0.5),
    ] {
        assert_eq!(read(&mut vm, name)?.as_f32()?, value, "{name}");
    }
    assert_eq!(read(&mut vm, "frameCount")?.as_i32()?, 1);
    let mut steps = vec![];
    crate::native::clock::fixed_updates(&e, || {
        let mut query = |name| read(&mut vm, name).map_err(crate::native::anyhow_err);
        steps.push((
            query("inFixedTimeStep")?.as_i32()?,
            query("timeAsDouble")?.as_f64()?,
            query("deltaTime")?.as_f32()?,
            query("unscaledDeltaTime")?.as_f32()?,
        ));
        Ok(())
    })?;
    assert_eq!(
        steps,
        [
            (1, base + 0.125, 0.125, 0.25),
            (1, base + 0.25, 0.125, 0.25)
        ]
    );
    assert_eq!(read(&mut vm, "inFixedTimeStep")?.as_i32()?, 0);
    vm.invoke(set, &[Value::F32(0.0)])?;
    e.clock.lock().unwrap().advance_frame(500, 1250);
    assert_eq!(read(&mut vm, "timeAsDouble")?.as_f64()?, base + 0.25);
    assert_eq!(
        read(&mut vm, "unscaledTimeAsDouble")?.as_f64()?,
        base * 2.0 + 1.0
    );
    assert_eq!(read(&mut vm, "frameCount")?.as_i32()?, 2);
    Ok(())
}

#[test]
#[ignore = "official 7000.0.0b2 Linux CoreCLR Managed directory"]
fn rejects_wrong_version_platform_module_and_indirect_signature() -> Result<()> {
    let (mut vm, module) = modules()?;
    for (version, platform) in [("6000.7.0f1", 24), ("7000.0.0b1", 24), (VERSION, 19)] {
        let e = empty_engine_for_target(version, [300, 200], Some(platform));
        super::super::runtime::install(&mut vm, &e);
        install(&mut vm, &e);
        assert!(!vm.has_exact_binding(&MethodKey::new(SCREEN, "get_width_Injected", &[], true)));
    }
    let asm = vm.assembly(module)?;
    let mut m = asm.method(0x06000ef8)?.clone();
    ensure!(key(asm, SCREEN, &m).is_some());
    m.body.as_mut().unwrap().code[11..15].copy_from_slice(&0x11000005u32.to_le_bytes());
    assert!(key(asm, SCREEN, &m).is_none());
    let mut altered = asm.clone();
    altered.module_version_id[0] ^= 1;
    assert!(!is_core(&altered));
    Ok(())
}

#[test]
#[ignore = "official 7000.0.0b2 Linux CoreCLR Managed directory"]
fn original_quaternion_public_path_and_outputs() -> Result<()> {
    use crysirror_dotnet::clr::{TypeHandle, value::ManagedByRef};
    use glam::{Quat, Vec3};
    let (mut vm, module) = modules()?;
    let e = empty_engine_for_target(VERSION, [800, 450], Some(24));
    bind::install(&mut vm, &e);
    let q = vm.find_type(module, QUAT)?;
    let v = vm.find_type(module, "UnityEngine.Vector3")?;
    let f = TypeHandle::builtin(0x0c);
    let axis = e.layouts.new_vec3(&mut vm, Vec3::Y)?;
    let x = e.layouts.new_vec3(&mut vm, Vec3::X)?;
    let z = e.layouts.new_vec3(&mut vm, Vec3::Z)?;
    let identity = e.layouts.new_quat(&mut vm, Quat::IDENTITY)?;
    let call =
        |vm: &mut Runtime, name: &str, params: &[TypeHandle], args: &[Value]| -> Result<Value> {
            let h = vm.find_method_by_signature(&q, name, params)?;
            vm.invoke(h, args)?.with_context(|| name.to_owned())
        };
    let rot = call(
        &mut vm,
        "AngleAxis",
        &[f.clone(), v.clone()],
        &[Value::F32(90.), axis.clone()],
    )?;
    let expect = |vm: &mut Runtime, r: &Value, target: Vec3| -> Result<()> {
        let dir = e.layouts.quat(vm, r)? * Vec3::Z;
        ensure!(
            dir.abs_diff_eq(target, 1e-5),
            "{dir} does not match {target}"
        );
        Ok(())
    };
    expect(&mut vm, &rot, Vec3::X)?;
    for (name, args) in [
        ("FromToRotation", [z.clone(), x.clone()]),
        ("LookRotation", [x.clone(), axis.clone()]),
    ] {
        let value = call(&mut vm, name, &[v.clone(), v.clone()], &args)?;
        expect(&mut vm, &value, Vec3::X)?;
    }
    let inverse = call(
        &mut vm,
        "Inverse",
        std::slice::from_ref(&q),
        std::slice::from_ref(&rot),
    )?;
    expect(&mut vm, &inverse, -Vec3::X)?;
    for (name, expected) in [
        ("Slerp", Vec3::X),
        ("Lerp", Vec3::X),
        ("SlerpUnclamped", -Vec3::Z),
        ("LerpUnclamped", Vec3::new(0.5395043, 0., -0.84198284)),
    ] {
        let r = call(
            &mut vm,
            name,
            &[q.clone(), q.clone(), f.clone()],
            &[identity.clone(), rot.clone(), Value::F32(2.)],
        )?;
        expect(&mut vm, &r, expected)?;
    }
    let euler = call(
        &mut vm,
        "Euler",
        &[f.clone(), f.clone(), f.clone()],
        &[Value::F32(0.), Value::F32(-90.), Value::F32(0.)],
    )?;
    expect(&mut vm, &euler, -Vec3::X)?;
    let boxed = vm.box_value(euler, &q)?.as_object()?;
    let _root = vm.root(boxed)?;
    let this = Value::ByRef(ManagedByRef::Boxed(boxed));
    let angles = call(&mut vm, "get_eulerAngles", &[], std::slice::from_ref(&this))?;
    ensure!(
        e.layouts
            .vec3(&mut vm, &angles)?
            .abs_diff_eq(Vec3::new(0., 270., 0.), 1e-4)
    );
    let angle = vm.new_array(f, vec![Value::F32(-999.)])?;
    let _angle = vm.root(angle)?;
    let vector = vm.new_array(v, vec![x])?;
    let _vector = vm.root(vector)?;
    let byref = |array| ManagedByRef::ArrayElement { array, index: 0 };
    let h = vm.find_method(module, QUAT, "ToAngleAxis", 2)?;
    vm.invoke(
        h,
        &[
            this,
            Value::ByRef(byref(angle)),
            Value::ByRef(byref(vector)),
        ],
    )?;
    ensure!((vm.read_byref(&byref(angle))?.as_f32()? - 90.).abs() < 1e-4);
    let axis = vm.read_byref(&byref(vector))?;
    ensure!(e.layouts.vec3(&mut vm, &axis)?.abs_diff_eq(-Vec3::Y, 1e-5));
    Ok(())
}

#[test]
#[ignore = "official 7000.0.0b2 Linux CoreCLR Managed directory"]
fn original_cursor_settings() -> Result<()> {
    let (mut vm, module) = modules()?;
    let e = empty_engine_for_target(VERSION, [800, 450], Some(24));
    bind::install(&mut vm, &e);
    for (name, values) in [("visible", [1, 0, 1]), ("lockState", [1, 2, 0])] {
        for v in values {
            vm.invoke_static(module, CURSOR, &format!("set_{name}"), &[Value::I32(v)])?;
            assert_eq!(
                vm.invoke_static(module, CURSOR, &format!("get_{name}"), &[])?,
                Some(Value::I32(v))
            );
            let settings = e.settings()?;
            assert_eq!(
                if name == "visible" {
                    i32::from(settings.cursor_visible)
                } else {
                    settings.cursor_lock
                },
                v
            );
        }
    }
    Ok(())
}

#[test]
#[ignore = "official 7000.0.0b2 Linux CoreCLR Managed directory"]
fn original_legacy_input_keys_mouse_and_reset() -> Result<()> {
    use crysirror_core::service::{InputFrame, buttons};
    use glam::{Vec2, Vec3};
    let (mut vm, module) = modules()?;
    let dir = PathBuf::from(env::var("UNITY_FRAMEWORK_DIR")?);
    let input = vm.load_assembly(&fs::read(dir.join("UnityEngine.InputLegacyModule.dll"))?)?;
    ensure!(is_input(vm.assembly(input)?));
    let e = empty_engine_for_target(VERSION, [800, 450], Some(24));
    bind::install(&mut vm, &e);
    let it = vm.find_type(input, INPUT)?;
    let key = vm.find_type(module, "UnityEngine.KeyCode")?;
    let held = InputFrame {
        buttons_down: buttons::ESCAPE | buttons::MOUSE_LEFT,
        buttons_pressed: buttons::ESCAPE | buttons::MOUSE_LEFT | buttons::WHEEL_UP,
        pointer_x: 65,
        pointer_y: 22,
    };
    let query = |vm: &mut Runtime, name: &str, args: &[Value]| -> Result<Value> {
        vm.invoke_static(input, INPUT, name, args)?
            .with_context(|| name.to_owned())
    };
    for (frame, level, down, up) in [
        (Some(held), 1, 1, 0),
        (None, 0, 0, 0),
        (
            Some(InputFrame {
                buttons_pressed: 0,
                pointer_x: 70,
                pointer_y: 18,
                ..held
            }),
            1,
            0,
            0,
        ),
        (Some(InputFrame::default()), 0, 0, 1),
    ] {
        if let Some(frame) = frame {
            e.input()?.receive(frame, 450.);
        } else {
            for _ in 0..2 {
                vm.invoke_static(input, INPUT, "ResetInputAxes", &[])?;
            }
        }
        for (edge, expected) in [("", level), ("Down", down), ("Up", up)] {
            let h = vm.find_method_by_signature(
                &it,
                &format!("GetKey{edge}"),
                std::slice::from_ref(&key),
            )?;
            assert_eq!(vm.invoke(h, &[Value::I32(27)])?, Some(Value::I32(expected)));
            let name = format!("GetMouseButton{edge}");
            assert_eq!(query(&mut vm, &name, &[Value::I32(0)])?.as_i32()?, expected);
            assert_eq!(query(&mut vm, &name, &[Value::I32(1)])?.as_i32()?, 0);
        }
        assert_eq!(query(&mut vm, "get_anyKey", &[])?.as_i32()?, level);
        assert_eq!(query(&mut vm, "get_anyKeyDown", &[])?.as_i32()?, down);
        let mouse = query(&mut vm, "get_mousePosition", &[])?;
        let pos = frame.unwrap_or(held);
        assert_eq!(
            e.layouts.vec3(&mut vm, &mouse)?,
            Vec3::new(pos.pointer_x as f32, 450. - pos.pointer_y as f32, 0.)
        );
        let scroll = query(&mut vm, "get_mouseScrollDelta", &[])?;
        assert_eq!(
            e.layouts.vec2(&mut vm, &scroll)?,
            Vec2::new(0., down as f32)
        );
        let delta = query(&mut vm, "get_mousePositionDelta", &[])?;
        let movement = e.layouts.vec3(&mut vm, &delta)?;
        if frame.is_none() {
            assert_eq!(movement, Vec3::ZERO);
        }
        if level == 1 && down == 0 {
            assert_eq!(movement, Vec3::new(5., 4., 0.));
        }
    }
    Ok(())
}

#[test]
#[ignore = "official 7000.0.0b2 Linux CoreCLR Managed directory"]
fn original_fixed_step_limits_and_capture_clocks() -> Result<()> {
    let (mut vm, module) = modules()?;
    let e = empty_engine_for_target(VERSION, [640, 480], Some(24));
    bind::install(&mut vm, &e);
    let set = |vm: &mut Runtime, name: &str, value: Value| -> Result<()> {
        ensure!(
            vm.invoke_static(module, TIME, &format!("set_{name}"), &[value])?
                .is_none()
        );
        Ok(())
    };
    let get = |vm: &mut Runtime, name: &str| -> Result<Value> {
        vm.invoke_static(module, TIME, &format!("get_{name}"), &[])?
            .with_context(|| name.to_owned())
    };
    set(&mut vm, "timeScale", Value::F32(1.))?;
    set(&mut vm, "fixedDeltaTime", Value::F32(0.0625))?;
    set(&mut vm, "maximumDeltaTime", Value::F32(0.03125))?;
    assert_eq!(get(&mut vm, "maximumDeltaTime")?, Value::F32(0.0625));
    set(&mut vm, "fixedDeltaTime", Value::F32(0.125))?;
    assert_eq!(get(&mut vm, "maximumDeltaTime")?, Value::F32(0.125));
    e.clock.lock().unwrap().advance_frame(1000, 1000);
    assert_eq!(get(&mut vm, "deltaTime")?, Value::F32(0.125));
    let ty = vm.find_type(module, "Unity.IntegerTime.RationalTime")?;
    let image = |count: i64, n: u32, d: u32| {
        let mut b = count.to_le_bytes().to_vec();
        b.extend(n.to_le_bytes());
        b.extend(d.to_le_bytes());
        b
    };
    // The CoreModule's TicksPerSecond.k_DefaultTicksPerSecond is
    // 0x08695200. One eighth of a second is 17,640,000 ticks.
    let time = get(&mut vm, "timeAsRational")?;
    assert_eq!(
        vm.native_value_image(&ty, &time)?,
        image(17_640_000, 141_120_000, 1)
    );
    set(&mut vm, "captureFramerate", Value::I32(16))?;
    assert_eq!(get(&mut vm, "captureDeltaTime")?, Value::F32(0.0625));
    let delta = get(&mut vm, "captureDeltaTimeRational")?;
    assert_eq!(
        vm.native_value_image(&ty, &delta)?,
        image(8_820_000, 141_120_000, 1)
    );
    let custom = vm.native_value_from_image(&ty, &image(1, 8, 1))?;
    set(&mut vm, "captureDeltaTimeRational", custom)?;
    assert_eq!(get(&mut vm, "captureFramerate")?, Value::I32(8));
    e.clock.lock().unwrap().advance_frame(3, 1003);
    assert_eq!(get(&mut vm, "unscaledDeltaTime")?, Value::F32(0.125));
    assert_eq!(get(&mut vm, "timeAsDouble")?, Value::F64(0.25));
    let invalid = vm.native_value_from_image(&ty, &image(1, 8, 0))?;
    set(&mut vm, "captureDeltaTimeRational", invalid)?;
    assert_eq!(get(&mut vm, "captureDeltaTime")?, Value::F32(0.));
    e.clock.lock().unwrap().advance_frame(250, 1253);
    assert_eq!(get(&mut vm, "unscaledDeltaTime")?, Value::F32(0.25));
    Ok(())
}

#[test]
#[ignore = "official 7000.0.0b2 Linux CoreCLR Managed directory"]
fn original_render_counter_distinguishes_unpresented_updates() -> Result<()> {
    let (mut vm, module) = modules()?;
    let e = empty_engine_for_target(VERSION, [640, 480], Some(24));
    bind::install(&mut vm, &e);
    let read = |vm: &mut Runtime| -> Result<(i32, i32)> {
        let mut count = |name| -> Result<i32> {
            Ok(vm
                .invoke_static(module, TIME, name, &[])?
                .context("counter")?
                .as_i32()?)
        };
        Ok((count("get_frameCount")?, count("get_renderedFrameCount")?))
    };
    assert_eq!(read(&mut vm)?, (0, 0));
    e.clock.lock().unwrap().advance_frame(16, 16);
    assert_eq!(read(&mut vm)?, (1, 0));
    e.clock.lock().unwrap().mark_rendered();
    assert_eq!(read(&mut vm)?, (1, 1));
    e.clock.lock().unwrap().advance_frame(16, 32);
    e.clock.lock().unwrap().advance_frame(16, 48);
    assert_eq!(read(&mut vm)?, (3, 1));
    e.clock.lock().unwrap().mark_rendered();
    assert_eq!(read(&mut vm)?, (3, 2));
    Ok(())
}
