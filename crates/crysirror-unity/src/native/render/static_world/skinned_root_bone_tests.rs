// SPDX-License-Identifier: MPL-2.0
use super::skin;
use crate::native::{bind, gfx::MeshSkin, lifecycle, session};
use anyhow::Context;
use crysirror_dotnet::clr::{Runtime, Value};
use glam::{Mat4, Vec3};
use std::{env, fs, path::PathBuf};

const OWNER: &str = "UnityEngine.SkinnedMeshRenderer";

#[test]
#[ignore = "requires exact recent official Linux Mono managed modules"]
fn original_skinned_renderer_root_bone_chooses_actual_draw_palette_space() -> anyhow::Result<()> {
    let version = env::var("UNITY_FRAMEWORK_VERSION")?;
    let dir = PathBuf::from(env::var_os("UNITY_FRAMEWORK_DIR").context("UNITY_FRAMEWORK_DIR")?);
    let mut vm = Runtime::with_game_config(Default::default());
    for name in [
        "mscorlib.dll",
        "netstandard.dll",
        "UnityEngine.ScriptingModule.dll",
        "UnityEngine.ManagedKernelModule.dll",
    ] {
        let fp = dir.join(name);
        if fp.is_file() {
            vm.load_assembly(&fs::read(fp)?)?;
        }
    }
    let asm = vm.load_assembly(&fs::read(dir.join("UnityEngine.CoreModule.dll"))?)?;
    let wrong = session::empty_engine_for_target(&version, [320, 180], Some(19));
    bind::install(&mut vm, &wrong);
    assert!(!vm.has_any_binding(OWNER, "get_rootBone_Injected", 1, true));
    let e = session::empty_engine_for_target(&version, [320, 180], Some(24));
    bind::install(&mut vm, &e);
    assert!(vm.has_any_binding(OWNER, "get_rootBone_Injected", 1, true));
    let scene = e.world()?.new_scene("SkinRoot", "SkinRoot.unity", 0);
    e.world()?.active_scene = scene;
    let make = |vm: &mut Runtime, n, at| -> anyhow::Result<(i32, i32, Value)> {
        let go = bind::core::create_game_object(&e, vm, None, n, false)?;
        let mut w = e.world()?;
        let t = w.transform_of(go)?;
        w.set_local_position(t, at)?;
        Ok((go, t, w.wrapper(t)?))
    };
    let (renderer_go, renderer_tr, _) = make(&mut vm, "Renderer", Vec3::new(3., 0., 0.))?;
    let sm = vm.find_type(asm, OWNER)?;
    let transform = vm.find_type(asm, "UnityEngine.Transform")?;
    let renderer = bind::core::add_component(&e, &mut vm, renderer_go, &sm)?;
    let object = e.world()?.wrapper(renderer)?;
    let (_, bone, bone_obj) = make(&mut vm, "Joint", Vec3::new(9., 2., 0.))?;
    let (_, _, root_a) = make(&mut vm, "RootA", Vec3::new(2., 4., 0.))?;
    let (root_b_go, _, root_b) = make(&mut vm, "RootB", Vec3::new(11., 1., 2.))?;
    let set_bones = vm.find_method(asm, OWNER, "set_bones", 1)?;
    let get = vm.find_method(asm, OWNER, "get_rootBone", 0)?;
    let set = vm.find_method(asm, OWNER, "set_rootBone", 1)?;
    let native = vm.find_method(asm, OWNER, "set_rootBone_Injected", 2)?;
    let raw_renderer = vm.get_field(object.as_object()?, "m_CachedPtr")?;
    for m in [&get, &set, &set_bones] {
        assert!(vm.assembly(asm)?.method(m.token)?.body.is_some());
    }
    let bones = Value::Object(vm.new_array(transform, vec![bone_obj])?);
    vm.invoke(set_bones, &[object.clone(), bones])?;

    let bind = Mat4::from_translation(-Vec3::X);
    let data = MeshSkin {
        bind_poses: vec![bind.to_cols_array()],
        ..Default::default()
    };
    let rw = e.world()?.world_matrix(renderer_tr)?;
    let want_world = Vec3::new(8., 2., 0.);
    let assert_draw = |vm: &mut Runtime, root_expected, palette_local| -> anyhow::Result<()> {
        let (f, file) = bind::props::component_fields(&e, renderer)?;
        let (rig, _) = skin::capture(&e, vm, &f, file, &data)?;
        assert_eq!(rig.bones, [Some(bone)]);
        let root = skin::draw_space(&e, vm, renderer, !rig.bones.is_empty(), rw)?;
        assert_eq!(root.transform_point3(Vec3::ZERO), root_expected);
        let palette = skin::palette(&e, &rig, &data, root)?;
        let local = Mat4::from_cols_array(&palette[0]).transform_point3(Vec3::ZERO);
        assert_eq!(local, palette_local);
        assert_eq!(root.transform_point3(local), want_world);
        assert_eq!(skin::draw_space(&e, vm, renderer, false, rw)?, rw);
        Ok(())
    };

    assert_eq!(
        vm.invoke(get.clone(), std::slice::from_ref(&object))?,
        Some(Value::Null)
    );
    assert_draw(&mut vm, Vec3::new(3., 0., 0.), Vec3::new(5., 2., 0.))?;
    vm.invoke(set.clone(), &[object.clone(), root_a.clone()])?;
    assert_eq!(
        vm.invoke(get.clone(), std::slice::from_ref(&object))?,
        Some(root_a.clone())
    );
    let not_transform = e.world()?.wrapper(renderer_go)?;
    let bad = vm.get_field(not_transform.as_object()?, "m_CachedPtr")?;
    assert!(
        vm.invoke(native.clone(), &[raw_renderer.clone(), bad])
            .is_err()
    );
    assert_draw(&mut vm, Vec3::new(2., 4., 0.), Vec3::new(6., -2., 0.))?;
    vm.invoke(set.clone(), &[object.clone(), root_b.clone()])?;
    assert_eq!(
        vm.invoke(get.clone(), std::slice::from_ref(&object))?,
        Some(root_b)
    );
    assert_draw(&mut vm, Vec3::new(11., 1., 2.), Vec3::new(-3., 1., -2.))?;
    lifecycle::destroy_now(&e, &mut vm, root_b_go)?;
    assert_eq!(
        vm.invoke(get.clone(), std::slice::from_ref(&object))?,
        Some(Value::Null)
    );
    assert_draw(&mut vm, Vec3::new(3., 0., 0.), Vec3::new(5., 2., 0.))?;
    vm.invoke(set.clone(), &[object.clone(), root_a])?;
    vm.invoke(set, &[object.clone(), Value::Null])?;
    assert_eq!(
        vm.invoke(get, std::slice::from_ref(&object))?,
        Some(Value::Null)
    );
    let read = |vm: &mut Runtime, previous: bool| -> anyhow::Result<Option<(usize, Vec3)>> {
        let method = if previous {
            "GetPreviousVertexBuffer"
        } else {
            "GetVertexBuffer"
        };
        let call = vm.find_method(asm, OWNER, method, 0)?;
        let buffer = vm.invoke(call, &[object.clone()])?.unwrap();
        if buffer.is_null() {
            return Ok(None);
        }
        let _root = vm.root(buffer.as_object()?)?;
        let (address, size) = bind::compute::readback_range(&e, vm, &buffer, None)?.unwrap();
        assert_eq!(size, 24);
        let raw = vm.read_native(address, size)?;
        let xyz: Vec<_> = raw
            .chunks_exact(4)
            .map(|c| f32::from_le_bytes(c.try_into().unwrap()))
            .collect();
        assert_eq!(xyz[3..], [0., 1., 0.]);
        let dispose = vm.find_method(asm, "UnityEngine.GraphicsBuffer", "Dispose", 0)?;
        vm.invoke(dispose, &[buffer])?;
        Ok(Some((address, Vec3::from_slice(&xyz))))
    };
    assert_eq!(read(&mut vm, false)?, None);
    let mesh = vm.find_type(asm, "UnityEngine.Mesh")?;
    let m = vm.new_object(&mesh)?;
    let _held = vm.root(m)?;
    let ctor = vm.find_method(asm, "UnityEngine.Mesh", ".ctor", 0)?;
    vm.invoke(ctor, &[Value::Object(m)])?;
    let mid = e.world()?.id(&Value::Object(m))?;
    let skin = std::sync::Arc::new(MeshSkin {
        joints: vec![[0; 4]],
        weights: vec![[1., 0., 0., 0.]],
        ..data
    });
    e.gfx()?.store_mesh(
        mid,
        crate::native::gfx::MeshData {
            positions: vec![Vec3::ZERO],
            normals: vec![Vec3::Y],
            skin: Some(skin.clone()),
            ..Default::default()
        },
    );
    let assign = vm.find_method(asm, OWNER, "set_sharedMesh", 1)?;
    vm.invoke(assign, &[object.clone(), Value::Object(m)])?;
    let shared_mesh = vm.find_method(asm, OWNER, "get_sharedMesh", 0)?;
    assert_eq!(
        vm.invoke(shared_mesh, &[object.clone()])?,
        Some(Value::Object(m))
    );
    let target = vm.find_method(asm, OWNER, "set_vertexBufferTarget", 1)?;
    vm.invoke(target, &[object.clone(), Value::I32(33)])?;
    let target = vm.find_method(asm, OWNER, "get_vertexBufferTarget", 0)?;
    assert_eq!(vm.invoke(target, &[object.clone()])?, Some(Value::I32(33)));
    let submit = |vm: &mut Runtime, frame: i32, x: f32| -> anyhow::Result<()> {
        e.clock.lock().unwrap().frame = frame;
        e.world()?.set_local_position(bone, Vec3::new(x, 2., 0.))?;
        let (f, file) = bind::props::component_fields(&e, renderer)?;
        let (rig, pose) = skin::capture(&e, vm, &f, file, &skin)?;
        skin::buffers::capture(&e, vm, renderer, mid, rw, &rig, &pose)
    };
    let motion = vm.find_method(asm, OWNER, "set_skinnedMotionVectors", 1)?;
    vm.invoke(motion.clone(), &[object.clone(), Value::I32(1)])?;
    submit(&mut vm, 1, 9.)?;
    let first = read(&mut vm, false)?.unwrap();
    assert_eq!(first.1, Vec3::new(5., 2., 0.));
    assert_eq!(read(&mut vm, true)?, Some(first));
    submit(&mut vm, 2, 10.)?;
    submit(&mut vm, 2, 11.)?;
    let second = read(&mut vm, false)?.unwrap();
    assert_ne!(first.0, second.0);
    assert_eq!(second.1, Vec3::new(7., 2., 0.));
    assert_eq!(read(&mut vm, true)?, Some(first));
    submit(&mut vm, 3, 14.)?;
    assert_eq!(
        read(&mut vm, false)?,
        Some((first.0, Vec3::new(10., 2., 0.)))
    );
    assert_eq!(read(&mut vm, true)?, Some(second));
    vm.invoke(motion, &[object.clone(), Value::I32(0)])?;
    submit(&mut vm, 4, 16.)?;
    assert_eq!(read(&mut vm, false)?, read(&mut vm, true)?);
    assert!(vm.domain_storage_length(second.0).is_none());
    lifecycle::destroy_now(&e, &mut vm, renderer)?;
    skin::buffers::collect(&e, &mut vm)?;
    assert!(vm.domain_storage_length(first.0).is_none());
    assert!(
        vm.invoke(native, &[raw_renderer, Value::NativeInt(0)])
            .is_err()
    );
    println!(
        "{version}: original rootBone CIL selects the actual draw palette space while preserving the final world bone transform"
    );
    Ok(())
}
