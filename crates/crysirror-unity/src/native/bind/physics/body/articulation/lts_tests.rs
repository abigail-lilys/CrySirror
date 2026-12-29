// SPDX-License-Identifier: MPL-2.0
use super::*;
use crate::managed::Fields;
use crate::native::{bind, session};
use crysirror_dotnet::clr::value::ManagedByRef;
use std::{env, fs, path::PathBuf};

#[test]
#[ignore = "requires original 2020–2022 LTS Linux Mono assemblies"]
fn original_lts_articulation() -> anyhow::Result<()> {
    check(false)
}

#[test]
#[ignore = "original Linux Mono PhysicsModule 2023.2 or Unity 6.0–6.7"]
fn original_player_articulation() -> anyhow::Result<()> {
    check(true)
}

fn check(modern_player: bool) -> anyhow::Result<()> {
    let mut vm = Runtime::with_game_config(Default::default());
    let dir = PathBuf::from(env::var("UNITY_FRAMEWORK_DIR")?);
    let version = env::var("UNITY_FRAMEWORK_VERSION")?;
    for module in [
        "Unity.Scripting",
        "UnityEngine.SharedInternalsModule",
        "UnityEngine.ManagedKernelModule",
        "UnityEngine.ScriptingModule",
        "UnityEngine.CoreModule",
    ] {
        let path = dir.join(format!("{module}.dll"));
        if path.is_file() {
            vm.load_assembly(&fs::read(path)?)?;
        }
    }
    let asm = vm.load_assembly(&fs::read(dir.join("UnityEngine.PhysicsModule.dll"))?)?;
    let e = session::empty_engine_for_target(&version, [64, 64], Some(24));
    // An empty engine does not load TimeManager (Clock::from_player).
    let dt = 0.02;
    e.clock.lock().unwrap().fixed_delta = dt;
    assert_eq!(modern::verified(&vm, &e), modern_player);
    bind::install(&mut vm, &e);
    let scene = e.world()?.new_scene("Arm", "Arm.unity", 0);
    e.world()?.active_scene = scene;
    let ty = vm.find_type(asm, BODY)?;
    let root = bind::core::create_game_object(&e, &mut vm, None, "base", false)?;
    let base = bind::core::add_component(&e, &mut vm, root, &ty)?;
    props::update_fields(&e, base, |f| {
        props::set_field(f, "m_Immovable", Field::Bool(true))
    })?;
    let link = |vm: &mut Runtime, name: &str| -> anyhow::Result<Value> {
        let go = bind::core::create_game_object(&e, vm, None, name, false)?;
        {
            let mut w = e.world()?;
            let t = w.transform_of(go)?;
            let parent = w.transform_of(root)?;
            w.set_parent(t, Some(parent), false)?;
        }
        let child = bind::core::add_component(&e, vm, go, &ty)?;
        props::update_fields(&e, child, |f| {
            props::set_field(f, "m_ArticulationJointType", Field::Int(1));
            props::set_field(f, "m_LinearX", Field::Int(2));
            props::set_field(f, "m_UseGravity", Field::Bool(false));
            props::set_field(f, "m_Mass", Field::Float(2.));
            props::set_field(
                f,
                "m_XDrive",
                Field::Struct(Fields(vec![
                    ("stiffness".into(), Field::Float(200.)),
                    ("target".into(), Field::Float(2.)),
                    ("forceLimit".into(), Field::Float(10.)),
                ])),
            );
        })?;
        Ok(e.world()?.wrapper(child)?)
    };
    let left = link(&mut vm, "left")?;
    let right = link(&mut vm, "right")?;
    let root = e.world()?.wrapper(base)?;
    let call = |vm: &mut Runtime, method: &str, args: &[Value]| -> R<Option<Value>> {
        let m = vm.find_method(asm, BODY, method, args.len() - 1)?;
        vm.invoke(m, args)
    };
    let reduced = |vm: &mut Runtime, method: &str, link: &Value| -> R<Vec<f32>> {
        let value = call(vm, method, std::slice::from_ref(link))?.unwrap();
        get_reduced(&e, vm, &value)
    };
    let mut lt = vm.builtin("System.Collections.Generic.List`1");
    lt.generic_args = vec![vm.builtin("System.Single")].into();
    let list = vm.new_object(&lt)?;
    let args = [root.clone(), Value::Object(list)];
    vm.list_assign(list, vec![Value::F32(3.), Value::F32(-4.)])?;
    call(&mut vm, "SetJointAccelerations", &args)?;
    assert_eq!(reduced(&mut vm, "get_jointAcceleration", &left)?, vec![3.]);
    assert_eq!(
        reduced(&mut vm, "get_jointAcceleration", &right)?,
        vec![-4.]
    );
    assert!(reduced(&mut vm, "get_jointAcceleration", &root)?.is_empty());
    vm.list_assign(list, vec![Value::F32(55.)])?;
    call(&mut vm, "SetJointAccelerations", &args)?;
    assert_eq!(reduced(&mut vm, "get_jointAcceleration", &left)?, vec![3.]);
    let from_left = call(
        &mut vm,
        "get_jointAcceleration",
        std::slice::from_ref(&left),
    )?
    .unwrap();
    call(
        &mut vm,
        "set_jointAcceleration",
        &[right.clone(), from_left],
    )?;
    assert_eq!(
        call(&mut vm, "GetJointAccelerations", &args)?,
        Some(Value::I32(2))
    );
    assert_eq!(floats(&mut vm, &args[1])?, vec![3., 3.]);
    if version == "2022.3.62f3" || modern_player {
        let method = "GetJointForcesForAcceleration";
        let input = call(
            &mut vm,
            "get_jointAcceleration",
            std::slice::from_ref(&left),
        )?
        .unwrap();
        let force = call(&mut vm, method, &[left.clone(), input.clone()])?.unwrap();
        assert_eq!(
            get_reduced(&e, &mut vm, &force)?,
            vec![if modern_player { 3. } else { 6. }]
        );
        let reduced_space = vm.find_type(asm, REDUCED)?;
        let zero_dof = vm.default_value(&reduced_space)?;
        let invalid = call(&mut vm, method, &[left.clone(), zero_dof])?.unwrap();
        assert!(get_reduced(&e, &mut vm, &invalid)?.is_empty());
    }
    let jac = vm.find_type(asm, "UnityEngine.ArticulationJacobian")?;
    let empty = vm.default_value(&jac)?;
    let out = Value::ByRef(ManagedByRef::Boxed(vm.box_value(empty, &jac)?.as_object()?));
    let count = call(&mut vm, "GetDenseJacobian", &[root.clone(), out.clone()])?;
    assert_eq!(count, Some(Value::I32(24)));
    let field = |name| bind::extras::get_field(&vm, &out, name);
    assert_eq!(field("rowsCount")?, Value::I32(12));
    assert_eq!(field("colsCount")?, Value::I32(2));
    let data = field("matrixData")?;
    let matrix = floats(&mut vm, &data)?;
    let mut expected = vec![0.; 24];
    expected[0] = 1.;
    expected[13] = 1.;
    assert_eq!(matrix, expected);
    if version == "2022.3.62f3" || modern_player {
        assert_eq!(reduced(&mut vm, "get_driveForce", &right)?, vec![0.]);
        for (add, get, v) in [
            ("AddForce", "GetAccumulatedForce", Vec3::Y),
            ("AddTorque", "GetAccumulatedTorque", Vec3::Z),
        ] {
            let impulse = e.layouts.new_vec3(&mut vm, v)?;
            call(&mut vm, add, &[left.clone(), impulse, Value::I32(1)])?;
            let result = call(&mut vm, get, &[left.clone(), Value::F32(0.25)])?.unwrap();
            assert_eq!(e.layouts.vec3(&mut vm, &result)?, v * 4.);
        }
    }
    if version == "6000.7.0f1" {
        for (clear, f, t) in [
            ("ClearForce", Vec3::ZERO, 4. * Vec3::Z),
            ("ClearTorque", Vec3::ZERO, Vec3::ZERO),
        ] {
            call(&mut vm, clear, std::slice::from_ref(&left))?;
            for (get, expected) in [("GetAccumulatedForce", f), ("GetAccumulatedTorque", t)] {
                let actual = call(&mut vm, get, &[left.clone(), Value::F32(0.25)])?.unwrap();
                assert_eq!(e.layouts.vec3(&mut vm, &actual)?, expected);
            }
        }
    }
    simulate(&e, &mut vm, dt)?;
    let velocity = reduced(&mut vm, "get_jointVelocity", &right)?[0];
    let accel = reduced(&mut vm, "get_jointAcceleration", &right)?[0];
    assert!(velocity > 0.);
    assert!((accel - velocity / dt).abs() < 1e-4);
    if version == "2022.3.62f3" || modern_player {
        let drive = reduced(&mut vm, "get_driveForce", &right)?[0];
        assert!(drive > 0. && drive <= 10.001, "{drive}");
        call(&mut vm, "GetDriveForces", &args)?;
        assert_eq!(floats(&mut vm, &args[1])?[1], drive);
        for get in ["GetAccumulatedForce", "GetAccumulatedTorque"] {
            let result = call(&mut vm, get, &[left.clone(), Value::F32(dt)])?.unwrap();
            assert_eq!(e.layouts.vec3(&mut vm, &result)?, Vec3::ZERO);
        }
        // Floating base: equal 2 kg sliders accelerating by +3 each, with
        // a 1 kg free base. Its recoil is -12/5 and each force is 1.2.
        props::update_fields(&e, base, |f| {
            props::set_field(f, "m_Immovable", Field::Bool(false))
        })?;
        vm.list_assign(list, vec![Value::F32(3.), Value::F32(3.)])?;
        call(&mut vm, "SetJointAccelerations", &args)?;
        let input = call(
            &mut vm,
            "get_jointAcceleration",
            std::slice::from_ref(&left),
        )?
        .unwrap();
        let output = call(
            &mut vm,
            "GetJointForcesForAcceleration",
            &[left.clone(), input],
        )?
        .unwrap();
        let force = get_reduced(&e, &mut vm, &output)?[0];
        let expected = if modern_player { 3. } else { 1.2 };
        assert!((force - expected).abs() < 0.001, "{force}");
    }
    if modern_player {
        let unrelated = e.world()?.owner(base)?;
        for pointer in [0, unrelated] {
            assert!(
                vm.invoke_static(
                    asm,
                    BODY,
                    "PublishTransform_Injected",
                    &[Value::NativeInt(pointer as isize)]
                )
                .is_err()
            );
        }
        // Force solver and Transform to disagree: PublishTransform pulls
        // the simulated pose, with no simulation step and no writeback from
        // the externally moved Transform before the read.
        let id = e.world()?.id(&right)?;
        let (tr, pose) = access(&e, &mut vm, id, |w, b, _| {
            Ok((b.transform, w.state(b.handle).map_err(anyhow_err)?.pose))
        })?;
        e.world()?
            .set_world_position(tr, pose.translation + Vec3::new(1., 2., 3.))?;
        e.world()?
            .set_world_rotation(tr, glam::Quat::from_rotation_x(1.) * pose.rotation)?;
        call(&mut vm, "PublishTransform", std::slice::from_ref(&right))?;
        let w = e.world()?;
        assert!(w.world_position(tr)?.abs_diff_eq(pose.translation, 1e-5));
        assert!(w.world_rotation(tr)?.dot(pose.rotation).abs() > 0.99999);
    }
    Ok(())
}
