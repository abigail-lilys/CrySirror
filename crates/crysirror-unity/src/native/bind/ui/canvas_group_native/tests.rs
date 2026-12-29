// SPDX-License-Identifier: MPL-2.0
use super::*;
use anyhow::{Context, ensure};
use std::path::PathBuf;

#[test]
#[ignore = "exact original Linux Mono UIModule, CoreModule and authored Player assets"]
fn unity_mono_canvas_group_profile_owned_hierarchy_and_negatives() -> anyhow::Result<()> {
    let fixture = PathBuf::from(
        std::env::var_os("UNITY_CANVAS_GROUP_FIXTURE").context("UNITY_CANVAS_GROUP_FIXTURE")?,
    );
    let version = fixture
        .file_name()
        .and_then(|x| x.to_str())
        .context("version")?;
    let dir = fixture.join("Smoke_Data/Managed");
    let original = std::fs::read(dir.join("UnityEngine.UIModule.dll"))?;
    let make = || -> anyhow::Result<Runtime> {
        let mut vm = Runtime::with_game_config(Default::default());
        for file in [
            "Unity.Scripting.dll",
            "UnityEngine.ScriptingModule.dll",
            "UnityEngine.CoreModule.dll",
            "UnityEngine.ManagedKernelModule.dll",
        ] {
            let path = dir.join(file);
            if path.is_file() {
                vm.load_assembly(&std::fs::read(path)?)?;
            }
        }
        Ok(vm)
    };
    let mut vm = make()?;
    let a = vm.load_assembly(&original)?;
    let (owner, calls) = profile(&vm, version).context("the exact eight original calls")?;
    assert_eq!(calls.len(), 8);
    assert!(profile(&vm, "7000.0.0b1").is_none());
    let engine = crate::native::session::empty_engine(version, [1280, 720]);
    assert!(!install(&mut vm, &engine));
    crate::native::session::mount_test_assets(&engine, &dir, "canvas-group-native")?;
    let file = engine.files()?.player_file("globalgamemanagers")?;
    engine.bundles()?.resource_file = Some(file);
    let platform = |target| -> anyhow::Result<()> {
        let mut files = engine.files()?;
        std::sync::Arc::get_mut(&mut files.files[file].file)
            .context("test-owned metadata")?
            .platform = target;
        Ok(())
    };
    assert_eq!(engine.files()?.files[file].file.platform, 24);
    platform(19)?;
    assert!(!install(&mut vm, &engine));
    platform(24)?;
    let guid = vm.assembly(a)?.module_version_id;
    let mut count = 0;
    for offset in original
        .windows(16)
        .enumerate()
        .filter(|(_, b)| *b == guid)
        .map(|(i, _)| i)
    {
        let mut changed = original.clone();
        changed[offset] ^= 1;
        let mut wrong = make()?;
        let id = wrong.load_assembly(&changed)?;
        if wrong.assembly(id)?.module_version_id != guid {
            assert!(profile(&wrong, version).is_none());
            assert!(!install(&mut wrong, &engine));
            count += 1;
        }
    }
    ensure!(count == 1);
    crate::native::bind::install(&mut vm, &engine);

    use crate::native::bind::core::{add_component, create_game_object};
    let p = create_game_object(&engine, &mut vm, None, "Parent", true)?;
    let c = create_game_object(&engine, &mut vm, None, "Child", true)?;
    let untouched = create_game_object(&engine, &mut vm, None, "Unrelated", true)?;
    {
        let mut world = engine.world()?;
        let (p, c) = (world.transform_of(p)?, world.transform_of(c)?);
        world.set_parent(c, Some(p), false)?;
    }
    let (pg, cg, other) = (
        add_component(&engine, &mut vm, p, &owner)?,
        add_component(&engine, &mut vm, c, &owner)?,
        add_component(&engine, &mut vm, untouched, &owner)?,
    );
    let (parent, child, unaffected) = {
        let w = engine.world()?;
        (w.wrapper(pg)?, w.wrapper(cg)?, w.wrapper(other)?)
    };
    let get = vm.find_method(a, OWNER, "get_alpha", 0)?;
    let set = vm.find_method(a, OWNER, "set_alpha", 1)?;
    let get_ignore = vm.find_method(a, OWNER, "get_ignoreParentGroups", 0)?;
    let set_ignore = vm.find_method(a, OWNER, "set_ignoreParentGroups", 1)?;
    for val in [&parent, &child, &unaffected] {
        assert_eq!(
            vm.invoke(get.clone(), &[val.clone()])?,
            Some(Value::F32(1.0))
        );
        assert_eq!(
            vm.invoke(get_ignore.clone(), &[val.clone()])?,
            boolean(false)
        );
    }
    for (o, v) in [(&parent, 0.5), (&child, 0.25), (&unaffected, 0.625)] {
        vm.invoke(set.clone(), &[o.clone(), Value::F32(v)])?;
    }
    assert_eq!(super::super::group_alpha(&engine, c)?, 0.125);
    vm.invoke(set_ignore.clone(), &[child.clone(), Value::I32(1)])?;
    assert_eq!(super::super::group_alpha(&engine, c)?, 0.25);
    assert_eq!(super::super::group_alpha(&engine, p)?, 0.5);
    assert_eq!(super::super::group_alpha(&engine, untouched)?, 0.625);
    vm.invoke(set_ignore, &[child.clone(), Value::I32(0)])?;
    assert_eq!(super::super::group_alpha(&engine, c)?, 0.125);

    let invalid_type = engine.world()?.transform_of(c)?;
    let method = vm.find_method(a, OWNER, "set_alpha_Injected", 2)?;
    let get_raw = vm.find_method(a, OWNER, "get_alpha_Injected", 1)?;
    for value in [
        Value::Null,
        Value::NativeInt(0),
        Value::I32(pg),
        Value::NativeInt(invalid_type as isize),
        Value::NativeInt(isize::MAX),
    ] {
        assert!(
            vm.invoke_preserving_exception(method.clone(), &[value.clone(), Value::F32(1.0)])
                .is_err()
        );
        assert!(
            vm.invoke_preserving_exception(get_raw.clone(), &[value])
                .is_err()
        );
    }
    assert_eq!(super::super::group_alpha(&engine, c)?, 0.125);
    assert_eq!(
        vm.invoke(get.clone(), &[child.clone()])?,
        Some(Value::F32(0.25))
    );
    vm.invoke(set.clone(), &[child.clone(), Value::F32(f32::INFINITY)])?;
    assert_eq!(
        vm.invoke(get.clone(), &[child.clone()])?,
        Some(Value::F32(1.0))
    );
    vm.invoke(set.clone(), &[child.clone(), Value::F32(f32::NEG_INFINITY)])?;
    assert_eq!(
        vm.invoke(get.clone(), &[child.clone()])?,
        Some(Value::F32(0.0))
    );
    vm.invoke(set, &[child.clone(), Value::F32(f32::NAN)])?;
    assert!(
        vm.invoke(get.clone(), &[child])?
            .context("NaN alpha")?
            .as_f32()?
            .is_nan()
    );
    lifecycle::destroy_now(&engine, &mut vm, cg)?;
    let stale = Value::NativeInt(cg as isize);
    assert!(
        vm.invoke_preserving_exception(method, &[stale.clone(), Value::F32(1.)])
            .is_err()
    );
    assert!(vm.invoke_preserving_exception(get_raw, &[stale]).is_err());
    assert_eq!(super::super::group_alpha(&engine, c)?, 0.5);
    assert_eq!(super::super::group_alpha(&engine, untouched)?, 0.625);
    println!(
        "{version}: original managed alpha/mask calls, real inherited alpha 0.125 -> 0.25 -> 0.125; foreign type/raw/null/stale and profile negatives"
    );
    Ok(())
}

#[test]
#[ignore = "requires original player CoreModule and UIModule"]
fn original_canvas_group_fade_endpoints() -> anyhow::Result<()> {
    use crate::native::{bind, session};
    let dir = PathBuf::from(std::env::var("UNITY_FRAMEWORK_DIR")?);
    let version = std::env::var("UNITY_FRAMEWORK_VERSION")?;
    let mut vm = Runtime::with_game_config(Default::default());
    for name in [
        "mscorlib",
        "netstandard",
        "UnityEngine.SharedInternalsModule",
        "UnityEngine.CoreModule",
    ] {
        let file = dir.join(format!("{name}.dll"));
        if file.exists() {
            vm.load_assembly(&std::fs::read(file)?)?;
        }
    }
    let ui = vm.load_assembly(&std::fs::read(dir.join("UnityEngine.UIModule.dll"))?)?;
    let e = session::empty_engine(&version, [320, 180]);
    bind::install(&mut vm, &e);
    let scene = e.world()?.new_scene("Fade", "Fade.unity", 0);
    e.world()?.active_scene = scene;
    let owner = vm.find_type(ui, OWNER)?;
    let mut group = |name| -> anyhow::Result<_> {
        let go = bind::core::create_game_object(&e, &mut vm, None, name, true)?;
        let id = bind::core::add_component(&e, &mut vm, go, &owner)?;
        let wrapper = e.world()?.wrapper(id)?;
        Ok((go, wrapper))
    };
    let (parent, p) = group("Parent")?;
    let (child, c) = group("Highlight")?;
    {
        let mut w = e.world()?;
        let (a, b) = (w.transform_of(parent)?, w.transform_of(child)?);
        w.set_parent(b, Some(a), false)?;
    }
    let get = vm.find_method(ui, OWNER, "get_alpha", 0)?;
    let set = vm.find_method(ui, OWNER, "set_alpha", 1)?;
    // A managed fade can leave a double on the evaluation stack before
    // calling the Single setter. Exercise first use and the cached binding.
    for raw in [0.1_f64, 0.875, -0.25, 1.5] {
        vm.invoke(set.clone(), &[c.clone(), Value::F64(raw)])?;
        assert_eq!(
            vm.invoke(get.clone(), std::slice::from_ref(&c))?,
            Some(Value::F32((raw as f32).clamp(0., 1.)))
        );
    }
    vm.invoke(set.clone(), &[c.clone(), Value::F32(0.0)])?;
    for (raw, expected) in [
        (f32::NEG_INFINITY, 0.0),
        (-0.1, 0.0),
        (f32::INFINITY, 1.0),
        (1.2, 1.0),
        (0.625, 0.625),
        (f32::NAN, 0.625),
    ] {
        vm.invoke(set.clone(), &[p.clone(), Value::F32(raw)])?;
        assert_eq!(
            vm.invoke(get.clone(), std::slice::from_ref(&p))?,
            Some(Value::F32(expected))
        );
        let a = super::super::group_alpha(&e, child)?;
        assert_eq!(a, 0.0);
        assert_eq!(
            serde_json::from_slice::<f32>(&serde_json::to_vec(&a)?)?,
            0.0
        );
    }
    vm.invoke(set, &[c, Value::F32(0.5)])?;
    assert_eq!(super::super::group_alpha(&e, child)?, 0.3125);
    Ok(())
}
