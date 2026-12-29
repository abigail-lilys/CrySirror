// SPDX-License-Identifier: MPL-2.0
use super::*;
use crate::native::{bind, session};
use std::{env, fs, path::PathBuf};

thread_local! {
    static CALLED: std::cell::RefCell<std::collections::BTreeSet<String>> = Default::default();
}
pub(super) fn record(label: &str) {
    CALLED.with(|calls| {
        calls.borrow_mut().insert(label.to_owned());
    });
}

#[test]
#[ignore = "requires original 6000.3–7 modules and PhysicsCoreBodies.dll"]
fn original_physics_core_bodies() -> anyhow::Result<()> {
    let dir = PathBuf::from(env::var("UNITY_FRAMEWORK_DIR")?);
    let mut vm = Runtime::with_game_config(Default::default());
    for name in [
        "UnityEngine.SharedInternalsModule.dll",
        "UnityEngine.ScriptingModule.dll",
        "UnityEngine.ManagedKernelModule.dll",
        "Unity.Scripting.dll",
        "UnityEngine.CoreModule.dll",
        "UnityEngine.BurstModule.dll",
        "UnityEngine.Physics2DModule.dll",
        "UnityEngine.PhysicsCore2DModule.dll",
    ] {
        let p = dir.join(name);
        if p.exists() {
            vm.load_assembly(&fs::read(p)?)?;
        }
    }
    let harness = vm.load_assembly(&fs::read(env::var("UNITY_BODY_HARNESS")?)?)?;
    let e = session::empty_engine_for_target(
        &env::var("UNITY_FRAMEWORK_VERSION")?,
        [360, 240],
        Some(24),
    );
    crate::burst::install(&mut vm);
    bind::install(&mut vm, &e);
    let scene = e.world()?.new_scene("Ownership", "Ownership.unity", 0);
    e.world()?.active_scene = scene;
    let go = bind::core::create_game_object(&e, &mut vm, None, "Physics owner", false)?;
    let owner = e.world()?.wrapper(go)?;
    CALLED.with(|calls| calls.borrow_mut().clear());
    safety::MEMBER_SCOPES.with(|seen| seen.set(0));
    let result = vm
        .invoke_static(harness, "PhysicsCoreBodies", "Run", &[])?
        .unwrap();
    assert_eq!(result.as_i32()?, 0, "failed PhysicsCoreBodies assertion");
    assert_eq!(safety::MEMBER_SCOPES.with(|seen| seen.get()), 7,
        "managed member calls must exercise disabled, read and write paths");
    let result = vm
        .invoke_static(harness, "PhysicsCoreBodies", "Owners", &[owner.clone()])?
        .unwrap();
    assert_eq!(
        result.as_i32()?,
        0,
        "failed PhysicsCoreBodies ownership assertion"
    );
    for mode in [0, 2, 3, 1] {
        if mode >= 2 && !e.since(6000, 5) {
            continue;
        }
        eprintln!("clock mode {mode}");
        if e.since(6000, 5) {
            // Select a project mode independently of the tween configuration.
            e.world()?.transform_change_mode = match mode {
                2 => 1, // FrameStart
                3 => 3, // Update
                _ => 2, // FixedUpdate
            };
        }
        {
            let mut clock = e.clock.lock().unwrap();
            *clock = crate::native::Clock {
                time_scale: 1.,
                maximum_delta: 0.2,
                fixed_delta: 0.016,
                ..Default::default()
            };
        }
        let prep = vm
            .invoke_static(
                harness,
                "PhysicsCoreBodies",
                "PrepareClock",
                &[owner.clone(), Value::I32(mode)],
            )?
            .unwrap();
        assert_eq!(prep.as_i32()?, 0, "prepare clock mode {mode}");
        for (phase, ms) in [20, 4, 32].into_iter().enumerate() {
            e.clock.lock().unwrap().advance_frame(ms, 0);
            crate::native::lifecycle::frame(&e, &mut vm)?;
            let check = vm
                .invoke_static(
                    harness,
                    "PhysicsCoreBodies",
                    "CheckClock",
                    &[Value::I32(phase as i32), Value::I32(mode)],
                )?
                .unwrap();
            assert_eq!(check.as_i32()?, 0, "clock mode {mode} phase {phase}");
        }
    }
    if e.since(6000, 5) {
        e.world()?.transform_change_mode = 0;
        vm.invoke_static(harness, "PhysicsCoreBodies", "PrepareManualWatch", &[owner.clone()])?;
        e.clock.lock().unwrap().advance_frame(20, 0);
        crate::native::lifecycle::frame(&e, &mut vm)?;
        let result = vm.invoke_static(harness, "PhysicsCoreBodies", "CheckManualWatch", &[])?.unwrap();
        assert_eq!(result.as_i32()?, 0, "manual transform notifications");
        assert!(e.world()?.transform_watchers.is_empty());
    }
    for variant in [1, 2] {
        let args = [Value::I32(variant)];
        let asset = vm.invoke_static(harness, "PhysicsCoreBodies", "ProjectSettings", &args)?.unwrap();
        let id = e.world()?.id(&asset)?;
        settings::restore(&e, &mut vm, id)?;
        let check = vm.invoke_static(harness, "PhysicsCoreBodies", "ProjectChecks", &args)?.unwrap();
        assert_eq!(check.as_i32()?, 0, "project settings variant {variant}");
        e.clock.lock().unwrap().advance_frame(20, 0);
        crate::native::lifecycle::frame(&e, &mut vm)?;
        let frame = vm.invoke_static(harness, "PhysicsCoreBodies", "CheckProjectFrame", &args)?.unwrap();
        assert_eq!(frame.as_i32()?, 0, "automatic physics variant {variant}");
        if e.since(6000, 5) {
            let filter = vm.invoke_static(harness, "PhysicsCoreBodies", "ProjectContacts", &[])?.unwrap();
            assert_eq!(filter.as_i32()?, 0, "project contact filters variant {variant}");
        }
    }
    vm.invoke_static(harness, "PhysicsCoreBodies", "BindEphemeral", &[])?;
    vm.collect_garbage()?;
    let result = vm
        .invoke_static(harness, "PhysicsCoreBodies", "CheckEphemeral", &[])?
        .unwrap();
    assert_eq!(
        result.as_i32()?,
        0,
        "physics callback retained a collected target"
    );
    assert!(store(&e)?.dynamics.bodies.is_empty());
    assert_eq!(store(&e)?.dynamics.worlds.len(), 1);
    crate::native::bind::collections::expire_temp(&e, &mut vm)?;
    CALLED.with(|calls| {
        for label in calls.borrow().iter() {
            println!("called {label}");
        }
    });
    Ok(())
}

#[test]
fn isolated_worlds_reject_stale_handles_and_wrong_keys() -> R<()> {
    let mut s = State::default();
    let left = s.create_world(World::default())?;
    let right = s.create_world(World::default())?;
    assert!(!s.destroy_world(DEFAULT_WORLD, 0));
    assert!(!s.destroy_world(left, 1));
    assert!(s.step(left, 0.5)?);
    assert_eq!(s.world(right)?.last, 0.);
    assert_eq!(s.world(left)?.last, 0.5);
    assert!(s.destroy_world(left, 0));
    let fresh = s.create_world(World::default())?;
    assert_eq!(left as u16, fresh as u16);
    assert_ne!(left, fresh);
    assert!(s.step(left, 1.).is_err());
    assert!(!s.destroy_world(left, 0));
    assert!(s.world(fresh).is_ok());
    assert!(s.world(right).is_ok());
    Ok(())
}
#[test]
fn world_bounds_and_exhausted_generations_do_not_alias() -> R<()> {
    let mut s = State::default();
    s.free_worlds.push((2, u16::MAX));
    s.next_world = u16::MAX as u32 + 1;
    let w = s.create_world(World::default())?;
    assert!(s.destroy_world(w, 0));
    assert!(s.create_world(World::default()).is_err());
    assert!(s.step(DEFAULT_WORLD, f32::NAN).is_err());
    assert!(substeps(0).is_err());
    assert!(speed(f32::INFINITY).is_err());
    Ok(())
}

#[test]
#[ignore = "requires original 6000.3–7 modules"]
fn original_physics_user_data_object() -> anyhow::Result<()> {
    use crate::native::{bind::entity_ids, lifecycle};
    use crysirror_dotnet::clr::value::ManagedByRef;
    let dir = PathBuf::from(env::var("UNITY_FRAMEWORK_DIR")?);
    let mut vm = Runtime::with_game_config(Default::default());
    for name in [
        "UnityEngine.SharedInternalsModule.dll",
        "UnityEngine.ScriptingModule.dll",
        "UnityEngine.ManagedKernelModule.dll",
        "Unity.Scripting.dll",
        "UnityEngine.CoreModule.dll",
        "UnityEngine.BurstModule.dll",
        "UnityEngine.Physics2DModule.dll",
        "UnityEngine.PhysicsCore2DModule.dll",
    ] {
        let p = dir.join(name);
        if p.exists() {
            vm.load_assembly(&fs::read(p)?)?;
        }
    }
    let e = session::empty_engine_for_target(
        &env::var("UNITY_FRAMEWORK_VERSION")?,
        [360, 240],
        Some(24),
    );
    crate::burst::install(&mut vm);
    bind::install(&mut vm, &e);
    let scene = e.world()?.new_scene("Data", "Data.unity", 0);
    e.world()?.active_scene = scene;
    let go = bind::core::create_game_object(&e, &mut vm, None, "User data object", false)?;
    let wrapper = e.world()?.wrapper(go)?;
    let api = store(&e)?
        .dynamics
        .api
        .ok_or_else(|| host("2D module unavailable"))?;
    let name = api.name("PhysicsUserData");
    let ty = e.managed_type(&vm, &name)?;
    let initial = vm.default_value(&ty)?;
    let obj = vm.box_value(initial, &ty)?.as_object()?;
    let _root = vm.root(obj)?;
    let data = Value::ByRef(ManagedByRef::Boxed(obj));
    let get = vm.find_method(ty.assembly, &name, "get_objectValue", 0)?;
    let get_id = vm.find_method(ty.assembly, &name, "get_objectValueId", 0)?;
    let set = vm.find_method(ty.assembly, &name, "set_objectValue", 1)?;
    assert_eq!(vm.invoke(get.clone(), &[data.clone()])?, Some(Value::Null));
    vm.invoke(set.clone(), &[data.clone(), wrapper.clone()])?;
    let id = vm.invoke(get_id.clone(), &[data.clone()])?.unwrap();
    assert_eq!(
        entity_ids::decode(&mut vm, &id)?,
        e.world()?.instance_id(go)?
    );
    assert_eq!(
        vm.invoke(get.clone(), &[data.clone()])?,
        Some(wrapper.clone())
    );
    vm.invoke(set.clone(), &[data.clone(), Value::Null])?;
    assert_eq!(vm.invoke(get.clone(), &[data.clone()])?, Some(Value::Null));
    vm.invoke(set, &[data.clone(), wrapper])?;
    lifecycle::destroy_now(&e, &mut vm, go)?;
    assert_eq!(vm.invoke(get, &[data.clone()])?, Some(Value::Null));
    // A destroyed target leaves the serialized ID intact.
    let stale = vm.invoke(get_id, &[data])?.unwrap();
    assert_eq!(
        entity_ids::decode(&mut vm, &stale)?,
        entity_ids::decode(&mut vm, &id)?
    );
    Ok(())
}
