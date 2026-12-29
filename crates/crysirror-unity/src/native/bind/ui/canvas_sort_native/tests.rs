// SPDX-License-Identifier: MPL-2.0
use super::*;
use crate::native::{
    bind::core::{add_component, create_game_object},
    bind::ui::{CLASS_CANVAS_RENDERER, update},
    gfx::{MeshData, SubMesh},
    render,
};
use anyhow::{Context, ensure};
use glam::Vec3;
use std::{path::PathBuf, sync::Arc};

#[test]
#[ignore = "exact original Linux Mono UIModule and authored canvas geometry"]
fn unity_mono_canvas_sort_real_cil_draw_and_owned_negatives() -> anyhow::Result<()> {
    let fixture = PathBuf::from(
        std::env::var_os("UNITY_CANVAS_SORT_FIXTURE").context("UNITY_CANVAS_SORT_FIXTURE")?,
    );
    let version = fixture
        .file_name()
        .and_then(|x| x.to_str())
        .context("version")?;
    let dir = fixture.join("Smoke_Data/Managed");
    let raw_ui = std::fs::read(dir.join("UnityEngine.UIModule.dll"))?;
    let vm_with_framework = || -> anyhow::Result<Runtime> {
        let mut vm = Runtime::with_game_config(Default::default());
        for module in [
            "Unity.Scripting.dll",
            "UnityEngine.ScriptingModule.dll",
            "UnityEngine.CoreModule.dll",
            "UnityEngine.ManagedKernelModule.dll",
        ] {
            let path = dir.join(module);
            if path.is_file() {
                vm.load_assembly(&std::fs::read(path)?)?;
            }
        }
        Ok(vm)
    };
    let mut vm = vm_with_framework()?;
    let ui = vm.load_assembly(&raw_ui)?;
    let (ty, calls) = profile(&vm, version).context("published Canvas signature")?;
    assert_eq!(calls.len(), 5);
    assert!(profile(&vm, "7000.0.0b1").is_none());
    let engine = crate::native::session::empty_engine(version, [1280, 720]);
    assert!(!install(&mut vm, &engine));
    crate::native::session::mount_test_assets(&engine, &dir, "canvas-sort-native")?;
    let file = engine.files()?.player_file("globalgamemanagers")?;
    engine.bundles()?.resource_file = Some(file);
    let platform = |target| -> anyhow::Result<()> {
        let mut files = engine.files()?;
        Arc::get_mut(&mut files.files[file].file)
            .context("test-owned platform")?
            .platform = target;
        Ok(())
    };
    assert_eq!(engine.files()?.files[file].file.platform, 24);
    platform(19)?;
    assert!(!install(&mut vm, &engine));
    platform(24)?;
    let guid = vm.assembly(ui)?.module_version_id;
    let offsets: Vec<_> = raw_ui
        .windows(16)
        .enumerate()
        .filter(|(_, bytes)| *bytes == guid)
        .map(|(i, _)| i)
        .collect();
    let mut changes = 0;
    for i in offsets {
        let mut wrong = vm_with_framework()?;
        let mut changed = raw_ui.clone();
        changed[i] ^= 1;
        let id = wrong.load_assembly(&changed)?;
        if wrong.assembly(id)?.module_version_id != guid {
            changes += 1;
            assert!(!install(&mut wrong, &engine));
        }
    }
    ensure!(changes == 1);
    crate::native::bind::install(&mut vm, &engine);

    let root = create_game_object(&engine, &mut vm, None, "SortingRoot", false)?;
    let child = create_game_object(&engine, &mut vm, None, "SortingDescendant", false)?;
    let leaf = create_game_object(&engine, &mut vm, None, "SortingLeaf", false)?;
    let canvas = add_component(&engine, &mut vm, root, &ty)?;
    let nested = add_component(&engine, &mut vm, child, &ty)?;
    let grand = add_component(&engine, &mut vm, leaf, &ty)?;
    let render_ty = vm.find_type(ui, "UnityEngine.CanvasRenderer")?;
    let rend_a = add_component(&engine, &mut vm, root, &render_ty)?;
    let rend_b = add_component(&engine, &mut vm, child, &render_ty)?;
    let (root, nested_o, grand_o) = {
        let mut w = engine.world()?;
        let p = w.transform_of(root)?;
        let c = w.transform_of(child)?;
        let n = w.transform_of(leaf)?;
        w.set_parent(c, Some(p), false)?;
        w.set_parent(n, Some(c), false)?;
        assert_eq!(w.obj(rend_a)?.class, CLASS_CANVAS_RENDERER);
        (w.wrapper(canvas)?, w.wrapper(nested)?, w.wrapper(grand)?)
    };
    let is_root = vm.find_method(ui, OWNER, "get_isRootCanvas", 0)?;
    let get_order = vm.find_method(ui, OWNER, "get_sortingOrder", 0)?;
    let set_order = vm.find_method(ui, OWNER, "set_sortingOrder", 1)?;
    let get_override = vm.find_method(ui, OWNER, "get_overrideSorting", 0)?;
    let set_override = vm.find_method(ui, OWNER, "set_overrideSorting", 1)?;
    assert_eq!(
        vm.invoke(is_root.clone(), std::slice::from_ref(&root))?,
        boolean(true)
    );
    assert_eq!(
        vm.invoke(is_root.clone(), std::slice::from_ref(&nested_o))?,
        boolean(false)
    );
    assert_eq!(
        vm.invoke(is_root, std::slice::from_ref(&grand_o))?,
        boolean(false)
    );
    vm.invoke(set_order.clone(), &[root.clone(), Value::I32(3)])?;
    vm.invoke(set_order.clone(), &[nested_o.clone(), Value::I32(99)])?;
    vm.invoke(set_override.clone(), &[root.clone(), Value::I32(1)])?;
    assert_eq!(
        vm.invoke(get_override, std::slice::from_ref(&root))?,
        boolean(false)
    );
    assert_eq!(
        vm.invoke(get_order.clone(), std::slice::from_ref(&nested_o))?,
        Some(Value::I32(3))
    );
    assert_eq!(
        vm.invoke(get_order.clone(), std::slice::from_ref(&grand_o))?,
        Some(Value::I32(3))
    );

    for (id, color) in [
        (rend_a, [0.0, 0.0, 1.0, 1.0]),
        (rend_b, [1.0, 0.0, 0.0, 1.0]),
    ] {
        let mesh = Arc::new(MeshData {
            positions: vec![
                Vec3::ZERO,
                Vec3::new(10.0, 0.0, 0.0),
                Vec3::new(0.0, 10.0, 0.0),
            ],
            colors: vec![color; 3],
            submeshes: vec![SubMesh {
                topology: 0,
                indices: vec![0, 1, 2],
                base_vertex: 0,
            }],
            ..Default::default()
        });
        update(&engine, id, |s| s.mesh = Some(mesh))?;
    }
    // This is the existing full CPU frame path. Source colors identify which
    // geometry went through each sorting group after the actual CIL calls.
    let ordered_draw = |vm: &mut Runtime| -> anyhow::Result<Vec<(i32, Vec<bool>)>> {
        Ok(render::frame(&engine, vm)?
            .groups
            .into_iter()
            .map(|g| {
                let keys = g
                    .parts
                    .into_iter()
                    .map(|p| p.part.vertices[0].color[0] == 1.0)
                    .collect();
                (g.key.2, keys)
            })
            .collect())
    };
    assert_eq!(ordered_draw(&mut vm)?, [(3, vec![false, true])]);
    vm.invoke(set_override.clone(), &[nested_o.clone(), Value::I32(1)])?;
    assert_eq!(
        vm.invoke(get_order.clone(), std::slice::from_ref(&nested_o))?,
        Some(Value::I32(0))
    );
    assert_eq!(
        vm.invoke(get_order.clone(), std::slice::from_ref(&grand_o))?,
        Some(Value::I32(0))
    );
    assert_eq!(ordered_draw(&mut vm)?, [(0, vec![true]), (3, vec![false])]);
    vm.invoke(set_order.clone(), &[nested_o.clone(), Value::I32(5)])?;
    assert_eq!(ordered_draw(&mut vm)?, [(3, vec![false]), (5, vec![true])]);
    vm.invoke(set_order, &[nested_o.clone(), Value::I32(32768)])?;
    assert_eq!(
        vm.invoke(get_order.clone(), std::slice::from_ref(&grand_o))?,
        Some(Value::I32(-32768))
    );
    assert_eq!(
        ordered_draw(&mut vm)?,
        [(-32768, vec![true]), (3, vec![false])]
    );
    vm.invoke(set_override, &[nested_o, Value::I32(0)])?;
    assert_eq!(ordered_draw(&mut vm)?, [(3, vec![false, true])]);

    let getter = vm.find_method(ui, OWNER, "get_sortingOrder_Injected", 1)?;
    let setter = vm.find_method(ui, OWNER, "set_sortingOrder_Injected", 2)?;
    for bad in [
        Value::Null,
        Value::NativeInt(0),
        Value::NativeInt(isize::MAX),
        Value::NativeInt(rend_b as isize),
        Value::I32(canvas),
    ] {
        assert!(
            vm.invoke_preserving_exception(getter.clone(), &[bad.clone()])
                .is_err()
        );
        assert!(
            vm.invoke_preserving_exception(setter.clone(), &[bad, Value::I32(89)])
                .is_err()
        );
    }
    assert!(
        vm.invoke_preserving_exception(
            setter,
            &[Value::NativeInt(canvas as isize), Value::F32(100.0)]
        )
        .is_err()
    );
    assert_eq!(ordered_draw(&mut vm)?, [(3, vec![false, true])]);
    crate::native::lifecycle::destroy_now(&engine, &mut vm, nested)?;
    assert!(
        vm.invoke_preserving_exception(getter, &[Value::NativeInt(nested as isize)])
            .is_err()
    );
    println!(
        "{version}: true CPU packet groups merged → nested first → root first → signed wrap → merged; profile and cookie/ABI negatives"
    );
    Ok(())
}

#[test]
#[ignore = "requires original instance Canvas accessors in UnityEngine.UIModule"]
fn original_canvas_raycast_order() -> anyhow::Result<()> {
    let dir = PathBuf::from(std::env::var("UNITY_FRAMEWORK_DIR")?);
    let version = std::env::var("UNITY_FRAMEWORK_VERSION")?;
    let mut vm = Runtime::with_game_config(Default::default());
    for module in [
        "mscorlib",
        "netstandard",
        "UnityEngine.SharedInternalsModule",
        "UnityEngine.CoreModule",
    ] {
        let file = dir.join(format!("{module}.dll"));
        if file.is_file() {
            vm.load_assembly(&std::fs::read(file)?)?;
        }
    }
    let ui = vm.load_assembly(&std::fs::read(dir.join("UnityEngine.UIModule.dll"))?)?;
    let engine = crate::native::session::empty_engine(&version, [640, 360]);
    crate::native::bind::install(&mut vm, &engine);
    let scene = engine.world()?.new_scene("Buttons", "Buttons.unity", 0);
    engine.world()?.active_scene = scene;
    let ty = vm.find_type(ui, OWNER)?;
    let mut add = |name: &str| -> anyhow::Result<_> {
        let go = create_game_object(&engine, &mut vm, None, name, true)?;
        let id = add_component(&engine, &mut vm, go, &ty)?;
        let w = engine.world()?;
        Ok((w.transform_of(go)?, id, w.wrapper(id)?))
    };
    let (parent, _, root) = add("Root")?;
    let (child, id, nested) = add("Panel")?;
    let (grandchild, _, leaf) = add("Button")?;
    let get = vm.find_method(ui, OWNER, "get_sortingOrder", 0)?;
    let set = vm.find_method(ui, OWNER, "set_sortingOrder", 1)?;
    let toggle = vm.find_method(ui, OWNER, "set_overrideSorting", 1)?;
    let check = |vm: &mut Runtime, n: i32| -> anyhow::Result<()> {
        for value in [&nested, &leaf] {
            assert_eq!(
                vm.invoke(get.clone(), std::slice::from_ref(value))?,
                Some(Value::I32(n))
            );
        }
        Ok(())
    };
    vm.invoke(set.clone(), &[root.clone(), Value::I32(97)])?;
    vm.invoke(set.clone(), &[nested.clone(), Value::I32(10)])?;
    {
        let mut w = engine.world()?;
        w.set_parent(child, Some(parent), false)?;
        w.set_parent(grandchild, Some(child), false)?;
    }
    check(&mut vm, 97)?;
    // Writing the inherited order must not destroy the retained override.
    vm.invoke(set.clone(), &[nested.clone(), Value::I32(-4)])?;
    check(&mut vm, 97)?;
    assert_eq!(sort_state(&*engine.world()?, id)?, (false, 10));
    vm.invoke(toggle.clone(), &[nested.clone(), Value::I32(1)])?;
    check(&mut vm, 10)?;
    vm.invoke(set.clone(), &[nested.clone(), Value::I32(65534)])?;
    check(&mut vm, -2)?;
    vm.invoke(set, &[root, Value::I32(4)])?;
    check(&mut vm, -2)?;
    vm.invoke(toggle, &[nested.clone(), Value::I32(0)])?;
    check(&mut vm, 4)?;
    Ok(())
}
