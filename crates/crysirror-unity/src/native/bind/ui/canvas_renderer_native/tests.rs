// SPDX-License-Identifier: MPL-2.0
use super::*;
use crate::native::{
    bind::core::{add_component, create_game_object},
    bind::ui::CLASS_CANVAS,
    gfx::{MeshData, SubMesh},
    render,
};
use anyhow::{Context, ensure};
use crysirror_dotnet::clr::value::ManagedByRef;
use glam::{Vec2, Vec3};
use std::{path::PathBuf, sync::Arc};

#[test]
#[ignore = "exact original Linux Mono UIModule and authored canvas geometry"]
fn unity_mono_canvas_renderer_real_cil_draw_and_owned_negatives() -> anyhow::Result<()> {
    let fixture = PathBuf::from(
        std::env::var_os("UNITY_CANVAS_RENDERER_FIXTURE")
            .context("UNITY_CANVAS_RENDERER_FIXTURE")?,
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
    let (ty, calls) = profile(&mut vm, version).context("published CanvasRenderer signature")?;
    assert_eq!(calls.len(), 8);
    assert!(profile(&mut vm, "7000.0.0b1").is_none());
    let core = vm
        .assemblies()
        .find(|(_, a)| a.name == CORE)
        .context("real original CoreModule")?
        .0;
    let engine = crate::native::session::empty_engine_for_target(version, [1280, 720], Some(24));
    assert!(!install(&mut vm, &engine));
    crate::native::session::mount_test_assets(&engine, &dir, "canvas-renderer-native")?;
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

    let root = create_game_object(&engine, &mut vm, None, "RootCanvas", false)?;
    let child = create_game_object(&engine, &mut vm, None, "ColoredQuad", false)?;
    let other = create_game_object(&engine, &mut vm, None, "UnrelatedRenderer", false)?;
    let canvas_type = vm.find_type(ui, "UnityEngine.Canvas")?;
    let group_type = vm.find_type(ui, "UnityEngine.CanvasGroup")?;
    let canvas = add_component(&engine, &mut vm, root, &canvas_type)?;
    let pg = add_component(&engine, &mut vm, root, &group_type)?;
    let cg = add_component(&engine, &mut vm, child, &group_type)?;
    let rend = add_component(&engine, &mut vm, child, &ty)?;
    let unrelated = add_component(&engine, &mut vm, other, &ty)?;
    let (canvas_obj, control, wrong_id, root_group, child_group) = {
        let mut w = engine.world()?;
        let p = w.transform_of(root)?;
        let c = w.transform_of(child)?;
        w.set_parent(c, Some(p), false)?;
        (
            w.wrapper(rend)?,
            w.wrapper(unrelated)?,
            p,
            w.wrapper(pg)?,
            w.wrapper(cg)?,
        )
    };
    assert_eq!(engine.world()?.obj(canvas)?.class, CLASS_CANVAS);
    let set_group = vm.find_method(ui, "UnityEngine.CanvasGroup", "set_alpha", 1)?;
    vm.invoke(set_group.clone(), &[root_group, Value::F32(0.5)])?;
    vm.invoke(set_group, &[child_group, Value::F32(0.25)])?;
    let get_color = vm.find_method(ui, OWNER, "GetColor", 0)?;
    let set_color = vm.find_method(ui, OWNER, "SetColor", 1)?;
    let get_alpha = vm.find_method(ui, OWNER, "GetAlpha", 0)?;
    let set_alpha = vm.find_method(ui, OWNER, "SetAlpha", 1)?;
    let inherited = vm.find_method(ui, OWNER, "GetInheritedAlpha", 0)?;
    let set_cull = vm.find_method(ui, OWNER, "set_cull", 1)?;
    let get_cull = vm.find_method(ui, OWNER, "get_cull", 0)?;
    let enable = vm.find_method(ui, OWNER, "EnableRectClipping", 1)?;
    let disable = vm.find_method(ui, OWNER, "DisableRectClipping", 0)?;
    let has_clip = vm.find_method(ui, OWNER, "get_hasRectClipping", 0)?;
    let color_value = vm
        .invoke(get_color.clone(), std::slice::from_ref(&canvas_obj))?
        .context("Color")?;
    assert_eq!(engine.layouts.color(&mut vm, &color_value)?, [1.0; 4]);
    assert_eq!(
        vm.invoke(inherited.clone(), std::slice::from_ref(&canvas_obj))?,
        Some(Value::F32(0.125))
    );
    assert_eq!(
        vm.invoke(inherited.clone(), std::slice::from_ref(&control))?,
        Some(Value::F32(1.0))
    );

    let initial_color = engine.layouts.new_color(&mut vm, [0.25, 0.5, 0.75, 0.25])?;
    vm.invoke(set_color, &[canvas_obj.clone(), initial_color.clone()])?;
    assert_eq!(
        vm.invoke(get_alpha.clone(), std::slice::from_ref(&canvas_obj))?,
        Some(Value::F32(0.25))
    );
    vm.invoke(set_alpha, &[canvas_obj.clone(), Value::F32(0.5)])?;
    let color = vm
        .invoke(get_color.clone(), std::slice::from_ref(&canvas_obj))?
        .context("Color")?;
    assert_eq!(
        engine.layouts.color(&mut vm, &color)?,
        [0.25, 0.5, 0.75, 0.5]
    );
    assert_eq!(
        vm.invoke(inherited.clone(), std::slice::from_ref(&canvas_obj))?,
        Some(Value::F32(0.125))
    );
    assert_eq!(
        vm.invoke(get_alpha, std::slice::from_ref(&control))?,
        Some(Value::F32(1.0))
    );

    // Supply one authored, real indexed mesh as fixture input. The result
    // asserted below is emitted by render::frame, not a mock of the renderer.
    let positions = vec![
        Vec3::ZERO,
        Vec3::new(160.0, 0.0, 0.0),
        Vec3::new(160.0, 160.0, 0.0),
        Vec3::new(0.0, 160.0, 0.0),
    ];
    let mesh = Arc::new(MeshData {
        positions,
        colors: vec![[1.0, 1.0, 1.0, 0.5]; 4],
        submeshes: vec![SubMesh {
            topology: 0,
            indices: vec![0, 1, 2, 0, 2, 3],
            base_vertex: 0,
        }],
        ..Default::default()
    });
    let mut view = None;
    if version.starts_with("6000.") {
        assert!(vm.has_any_binding(OWNER, "GetMesh_Injected", 1, true));
        let get = vm.find_method(ui, OWNER, "GetMesh", 0)?;
        let set = vm.find_method(ui, OWNER, "SetMesh", 1)?;
        let clear = vm.find_method(ui, OWNER, "Clear", 0)?;
        let read = |vm: &mut Runtime, renderer: &Value| -> anyhow::Result<Value> {
            Ok(vm
                .invoke(get.clone(), std::slice::from_ref(renderer))?
                .context("GetMesh")?)
        };
        assert_eq!(read(&mut vm, &canvas_obj)?, Value::Null);
        let mt = vm.find_type(core, "UnityEngine.Mesh")?;
        let src = Value::Object(vm.new_object(&mt)?);
        let _src_root = vm.root(src.as_object()?)?;
        let ctor = vm.find_method(core, "UnityEngine.Mesh", ".ctor", 0)?;
        vm.invoke(ctor, std::slice::from_ref(&src))?;
        let mid = engine.world()?.id(&src)?;
        engine.gfx()?.store_mesh(mid, mesh.clone());
        let submit = |vm: &mut Runtime| vm.invoke(set.clone(), &[canvas_obj.clone(), src.clone()]);
        submit(&mut vm)?;
        let first = read(&mut vm, &canvas_obj)?;
        assert_ne!(first, src);
        assert_eq!(read(&mut vm, &canvas_obj)?, first);
        assert_eq!(read(&mut vm, &control)?, Value::Null);
        let first_id = engine.world()?.id(&first)?;
        let count = vm.find_method(core, "UnityEngine.Mesh", "get_vertexCount", 0)?;
        let vertices =
            |vm: &mut Runtime, mesh: &Value| vm.invoke(count.clone(), std::slice::from_ref(mesh));
        assert_eq!(vertices(&mut vm, &first)?, Some(Value::I32(4)));
        engine.gfx()?.store_mesh(mid, MeshData::default());
        assert_eq!(vertices(&mut vm, &first)?, Some(Value::I32(4)));
        assert_eq!(vertices(&mut vm, &src)?, Some(Value::I32(0)));
        engine.gfx()?.store_mesh(mid, mesh.clone());
        submit(&mut vm)?;
        assert!(engine.world()?.obj(first_id).is_err());
        assert!(!engine.gfx()?.meshes.contains_key(&first_id));
        let second = read(&mut vm, &canvas_obj)?;
        let second_id = engine.world()?.id(&second)?;
        assert_ne!(first, second);
        vm.invoke(clear, std::slice::from_ref(&canvas_obj))?;
        assert_eq!(read(&mut vm, &canvas_obj)?, Value::Null);
        assert!(engine.world()?.obj(second_id).is_err());
        assert_eq!(vertices(&mut vm, &src)?, Some(Value::I32(4)));
        submit(&mut vm)?;
        let final_mesh = read(&mut vm, &canvas_obj)?;
        let final_id = engine.world()?.id(&final_mesh)?;
        view = Some(final_id);
        engine.gfx()?.store_mesh(final_id, MeshData::default());
        assert_eq!(vertices(&mut vm, &final_mesh)?, Some(Value::I32(0)));
        // Mutating the readback wrapper must not change the submitted quad below.
    } else {
        update(&engine, rend, |state| state.mesh = Some(mesh))?;
    }
    let draw = |vm: &mut Runtime| -> anyhow::Result<_> {
        let frame = render::frame(&engine, vm)?;
        let parts = frame
            .groups
            .into_iter()
            .flat_map(|g| g.parts)
            .map(|p| p.part)
            .collect::<Vec<_>>();
        Ok(parts)
    };
    let check_packet = |parts: &[crysirror_scene::projected_mesh::Part], bounds| {
        assert_eq!(parts.len(), 1);
        let p = &parts[0];
        assert!(!p.indices.is_empty());
        let mut b = [f32::MAX, f32::MAX, f32::MIN, f32::MIN];
        for v in &p.vertices {
            assert_eq!(v.color, [0.25, 0.5, 0.75, 0.03125]);
            let [x, y, ..] = v.position;
            let y = 720.0 - y;
            b = [b[0].min(x), b[1].min(y), b[2].max(x), b[3].max(y)];
        }
        assert_eq!(b, bounds);
    };
    check_packet(&draw(&mut vm)?, [0.0, 0.0, 160.0, 160.0]);
    let clip = engine
        .layouts
        .make(&mut vm, RECT, &[25.0, 30.0, 80.0, 40.0])?;
    vm.invoke(enable, &[canvas_obj.clone(), clip])?;
    assert_eq!(
        vm.invoke(has_clip.clone(), std::slice::from_ref(&canvas_obj))?,
        boolean(true)
    );
    assert_eq!(
        vm.invoke(has_clip.clone(), std::slice::from_ref(&control))?,
        boolean(false)
    );
    check_packet(&draw(&mut vm)?, [25.0, 30.0, 105.0, 70.0]);
    vm.invoke(set_cull.clone(), &[canvas_obj.clone(), Value::I32(1)])?;
    assert_eq!(
        vm.invoke(get_cull.clone(), std::slice::from_ref(&canvas_obj))?,
        boolean(true)
    );
    assert_eq!(
        vm.invoke(get_cull, std::slice::from_ref(&control))?,
        boolean(false)
    );
    assert!(draw(&mut vm)?.is_empty());
    vm.invoke(set_cull, &[canvas_obj.clone(), Value::I32(0)])?;
    check_packet(&draw(&mut vm)?, [25.0, 30.0, 105.0, 70.0]);
    vm.invoke(disable, &[canvas_obj.clone()])?;
    assert_eq!(
        vm.invoke(has_clip, std::slice::from_ref(&canvas_obj))?,
        boolean(false)
    );
    check_packet(&draw(&mut vm)?, [0.0, 0.0, 160.0, 160.0]);

    let v2 = vm.find_type(core, "UnityEngine.Vector2")?;
    let color_type = vm.find_type(core, COLOR)?;
    let original_vector = engine.layouts.new_vec2(&mut vm, Vec2::ONE)?;
    let wrong_array = vm.new_array(v2, vec![original_vector.clone()])?;
    let _wrong_root = vm.root(wrong_array)?;
    let array = vm.new_array(color_type, vec![initial_color.clone()])?;
    let _arr_root = vm.root(array)?;
    let byref = |array| Value::ByRef(ManagedByRef::ArrayElement { array, index: 0 });
    let exact_byref = byref(array);
    let current = Value::NativeInt(rend as isize);
    let native_get = vm.find_method(ui, OWNER, "GetColor_Injected", 2)?;
    let native_set = vm.find_method(ui, OWNER, "SetColor_Injected", 2)?;
    let native_clip = vm.find_method(ui, OWNER, "EnableRectClipping_Injected", 2)?;
    for (bad, arg) in [
        (Value::NativeInt(0), exact_byref.clone()),
        (Value::NativeInt(isize::MAX), exact_byref.clone()),
        (Value::NativeInt(wrong_id as isize), exact_byref.clone()),
        (Value::I32(rend), exact_byref.clone()),
        (current.clone(), byref(wrong_array)),
        (current.clone(), initial_color),
    ] {
        assert!(
            vm.invoke_preserving_exception(native_get.clone(), &[bad.clone(), arg.clone()])
                .is_err()
        );
        assert!(
            vm.invoke_preserving_exception(native_set.clone(), &[bad, arg])
                .is_err()
        );
    }
    assert!(
        vm.invoke_preserving_exception(native_clip, &[current.clone(), exact_byref.clone()])
            .is_err()
    );
    check_packet(&draw(&mut vm)?, [0.0, 0.0, 160.0, 160.0]);
    crate::native::lifecycle::destroy_now(&engine, &mut vm, rend)?;
    if let Some(view) = view {
        assert!(engine.world()?.obj(view).is_err());
        assert!(!engine.gfx()?.meshes.contains_key(&view));
    }
    assert!(
        vm.invoke_preserving_exception(native_get, &[current, exact_byref])
            .is_err()
    );
    assert!(draw(&mut vm)?.is_empty());
    println!(
        "{version}: CPU packet RGBA [0.25,0.5,0.75,0.03125]; 160x160→(25,30)-(105,70)→culled→restored; managed ownership/ABI negatives"
    );
    Ok(())
}

#[test]
#[ignore = "requires original 2022.3 Linux Mono UIModule"]
fn original_direct_canvas_mesh() -> anyhow::Result<()> {
    let dir = PathBuf::from(std::env::var("UNITY_FRAMEWORK_DIR")?);
    let mut vm = Runtime::with_game_config(Default::default());
    for name in [
        "mscorlib",
        "netstandard",
        "UnityEngine.SharedInternalsModule",
        "UnityEngine.CoreModule",
        "UnityEngine.UIModule",
    ] {
        let file = dir.join(format!("{name}.dll"));
        if file.is_file() {
            vm.load_assembly(&std::fs::read(file)?)?;
        }
    }
    let engine = crate::native::session::empty_engine_for_target(
        &std::env::var("UNITY_FRAMEWORK_VERSION")?,
        [640, 360],
        Some(24),
    );
    crate::native::bind::install(&mut vm, &engine);
    let ty = engine.managed_type(&vm, OWNER)?;
    let child = create_game_object(&engine, &mut vm, None, "Panel", false)?;
    let rend = add_component(&engine, &mut vm, child, &ty)?;
    let cr = engine.world()?.wrapper(rend)?;
    let get = vm.find_method(ty.assembly, OWNER, "GetMesh", 0)?;
    let set = vm.find_method(ty.assembly, OWNER, "SetMesh", 1)?;
    let clear = vm.find_method(ty.assembly, OWNER, "Clear", 0)?;
    let read = |vm: &mut Runtime| vm.invoke(get.clone(), std::slice::from_ref(&cr));
    assert_eq!(read(&mut vm)?, Some(Value::Null));
    let mt = engine.managed_type(&vm, "UnityEngine.Mesh")?;
    let src = Value::Object(vm.new_object(&mt)?);
    let _root = vm.root(src.as_object()?)?;
    vm.invoke(
        vm.find_method(mt.assembly, "UnityEngine.Mesh", ".ctor", 0)?,
        std::slice::from_ref(&src),
    )?;
    let mid = engine.world()?.id(&src)?;
    let authored = MeshData {
        positions: vec![Vec3::ZERO, Vec3::X * 10., Vec3::Y * 6.],
        submeshes: vec![SubMesh {
            indices: vec![0, 1, 2],
            ..Default::default()
        }],
        ..Default::default()
    };
    engine.gfx()?.store_mesh(mid, authored.clone());
    let submit = |vm: &mut Runtime| vm.invoke(set.clone(), &[cr.clone(), src.clone()]);
    submit(&mut vm)?;
    engine.gfx()?.store_mesh(mid, MeshData::default());
    let view = read(&mut vm)?.context("GetMesh returned no result")?;
    assert_ne!(view, src);
    assert_eq!(read(&mut vm)?, Some(view.clone()));
    let id = engine.world()?.id(&view)?;
    let count = vm.find_method(mt.assembly, "UnityEngine.Mesh", "get_vertexCount", 0)?;
    assert_eq!(vm.invoke(count, &[view])?, Some(Value::I32(3)));
    let half = Vec3::new(5., 3., 0.);
    assert_eq!(engine.gfx()?.meshes[&id].bounds, (half, half));
    engine.gfx()?.store_mesh(mid, authored);
    submit(&mut vm)?;
    assert!(engine.world()?.obj(id).is_err());
    assert!(!engine.gfx()?.meshes.contains_key(&id));
    let second = read(&mut vm)?.unwrap();
    let next = engine.world()?.id(&second)?;
    assert_ne!(next, id);
    vm.invoke(clear, std::slice::from_ref(&cr))?;
    assert!(engine.world()?.obj(next).is_err());
    assert_eq!(read(&mut vm)?, Some(Value::Null));
    assert_eq!(engine.gfx()?.meshes[&mid].positions.len(), 3);
    Ok(())
}
