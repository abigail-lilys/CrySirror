// SPDX-License-Identifier: MPL-2.0
//! Win64 ABI checks. No scenes, physical devices or real preferences.
use super::*;
use crate::player_il2cpp::installed;

fn call(b: &GuestBridge, vm: &mut Runtime, sig: &str, args: &[u64]) -> Res<u64> {
    let old = {
        let mut m = b.machine.borrow_mut();
        let old = m.reg(4);
        // Exports called by the handler push their own frames below RSP.
        // Reserve shadow space on the guest stack, not beside heap buffers.
        assert!(args.len() <= 15);
        let stack = old - 128;
        m.set(4, stack);
        for (i, &arg) in args.iter().enumerate() {
            if i < 4 {
                m.set([10, 2, 8, 9][i], arg);
            } else {
                m.w64(stack + 8 + i as u64 * 8, arg)?;
            }
        }
        old
    };
    let _park = b.runtime_slot.park(vm).unwrap();
    let result = b.dispatch_import(sig);
    let mut m = b.machine.borrow_mut();
    m.set(4, old);

    let Out::Ret(value) = result? else {
        panic!("non-return from {sig}")
    };
    Ok(value)
}

#[test]
#[ignore = "requires Win64 2020.3 IL2CPP player services and Burst"]
fn original_guest_win64_player_services() -> Res<()> {
    let path = "Assets/Fixture/Stage.unity";
    let (mut vm, b, c) = installed::boot_with_services(Some(vec![path.into()]))?;
    let _active = ActiveGuard::enter(&b);
    eprintln!(
        "Win64 services: connected={} unbound={:?} unconverted={:?} no_owner={} no_signature={}",
        c.connected,
        c.unbound,
        c.unconverted,
        c.no_owner.len(),
        c.no_signature.len()
    );
    assert!(c.unbound.is_empty() && c.unconverted.is_empty());
    let string = |vm: &mut Runtime, sig: &str, args: &[u64]| -> Res<String> {
        let v = call(&b, vm, sig, args)?;
        b.guest.string(&mut b.machine.borrow_mut(), v)
    };
    let data = string(&mut vm, "UnityEngine.Application::get_dataPath()", &[])?;
    assert!(
        data.starts_with("C:/game/") && data.ends_with("_Data"),
        "{data:?}"
    );
    for (getter, expected) in [
        ("get_streamingAssetsPath", format!("{data}/StreamingAssets")),
        ("get_persistentDataPath", "C:/game/UserData".into()),
        ("get_temporaryCachePath", "C:/cache".into()),
    ] {
        assert_eq!(
            string(
                &mut vm,
                &format!("UnityEngine.Application::{getter}()"),
                &[]
            )?,
            expected
        );
    }
    let scene = "UnityEngine.SceneManagement.SceneUtility::GetScenePathByBuildIndex(System.Int32)";
    for (index, expected) in [(0, path), (1, ""), (u32::MAX as u64, "")] {
        assert_eq!(string(&mut vm, scene, &[index])?, expected);
    }
    let key = b.guest.new_string(&mut b.machine.borrow_mut(), "missing")?;
    let fallback = b.guest.new_string(&mut b.machine.borrow_mut(), "未設定")?;
    assert_eq!(
        string(
            &mut vm,
            "UnityEngine.PlayerPrefs::GetString(System.String,System.String)",
            &[key, fallback]
        )?,
        "未設定"
    );

    let service = "Unity.Burst.LowLevel.BurstCompilerService";
    let shared = format!(
        "{service}::GetOrCreateSharedMemory(UnityEngine.Hash128&,System.UInt32,System.UInt32)"
    );
    let hash = b.machine.borrow_mut().alloc(16)?;
    b.machine.borrow_mut().write(hash, &[0x55; 16])?;
    let ptr = call(&b, &mut vm, &shared, &[hash, 24, 64])?;
    assert_ne!(ptr, 0);
    assert_eq!(ptr % 64, 0);
    b.machine.borrow_mut().w32(ptr + 12, 0x5432)?;
    let again = call(
        &b,
        &mut vm,
        &format!("{service}::GetOrCreateSharedMemory"),
        &[hash, 24, 64],
    )?;
    assert_eq!(again, ptr);
    assert_eq!(b.machine.borrow_mut().r32(again + 12)?, 0x5432);
    assert_eq!(call(&b, &mut vm, &shared, &[hash, 8, 64])?, 0);
    b.machine.borrow_mut().dealloc(hash);
    let compile = format!("{service}::CompileAsyncDelegateMethod(System.Object,System.String)");
    let lookup = format!("{service}::GetAsyncCompiledAsyncDelegateMethod(System.Int32)");
    let id = call(&b, &mut vm, &compile, &[0, 0])?;
    let next = call(
        &b,
        &mut vm,
        &format!("{service}::CompileAsyncDelegateMethod"),
        &[0, 0],
    )?;
    assert_eq!(next, id + 1);
    assert_eq!(call(&b, &mut vm, &lookup, &[id])?, 0);
    assert!(
        b.engine
            .log
            .lock()
            .unwrap()
            .iter()
            .any(|s| s.contains("requires a delegate"))
    );

    let log = format!(
        "{service}::Log(System.Void*,Unity.Burst.LowLevel.BurstCompilerService/BurstLogType,System.Byte*,System.Byte*,System.Int32)"
    );
    let message = b.machine.borrow_mut().new_cstr("報告")?;
    let file = b.machine.borrow_mut().new_cstr("code.cs")?;
    call(&b, &mut vm, &log, &[0, 0, message, file, 37])?;
    assert!(
        b.engine
            .log
            .lock()
            .unwrap()
            .iter()
            .any(|s| s == "報告 (code.cs:37)")
    );
    b.machine.borrow_mut().dealloc(message);
    b.machine.borrow_mut().dealloc(file);
    Ok(())
}

#[test]
#[ignore = "requires Win64 2020.3 IL2CPP WebCam and XR modules"]
fn original_guest_win64_device_abi() -> Res<()> {
    let (mut vm, b, c) = installed::boot()?;
    let _active = ActiveGuard::enter(&b);
    eprintln!(
        "bare Win64: connected={} unbound={:?} unconverted={:?}",
        c.connected, c.unbound, c.unconverted
    );
    for (class, methods) in [
        (
            "PhotoCapture",
            &["Dispose_Internal", "DisposeThreaded_Internal"][..],
        ),
        (
            "VideoCapture",
            &["Dispose_Internal", "DisposeThreaded_Internal"][..],
        ),
        (
            "PhotoCaptureFrame",
            &[
                "Dispose_Internal",
                "GetCapturePixelFormat",
                "GetDataLength",
                "GetHasLocationData",
            ][..],
        ),
    ] {
        let name = format!("UnityEngine.Windows.WebCam.{class}");
        let ty = b.metadata.name_to_class[&name];
        let (object, offset, hold, dispose) = {
            let mut m = b.machine.borrow_mut();
            let object = b.guest.new_object(&mut m, ty)?;
            let hold = b.guest.retain(&mut m, object)?;
            let offset = b.guest.field_offset(&mut m, ty, "m_NativePtr")?;
            let dispose = b
                .guest
                .method_in_hierarchy(&mut m, ty, "Dispose", 0)?
                .unwrap();
            (object, offset, hold, dispose)
        };
        // The actual managed release path on a zero-initialized wrapper
        // must be idempotent. This does not require a physical camera.
        for _ in 0..2 {
            let _park = b.runtime_slot.park(&mut vm).unwrap();
            assert_eq!(
                b.invoke_guest_reentrant(dispose, object, &[])?,
                Outcome::Returned(0)
            );
        }
        for method in methods {
            let sig = format!("{name}::{method}()");
            let handlers = b.handlers.borrow();
            let call_info = &handlers[&sig];
            assert!(
                matches!(&call_info.shapes[..], [Shape::NativePtr { guest_offset, .. }] if *guest_offset == offset)
            );
            drop(handlers);
            let Err(Stop::Error(msg)) = call(&b, &mut vm, &sig, &[object]) else {
                panic!("unexpected capture success")
            };
            assert!(msg.contains("no camera"), "{msg}");
            assert_eq!(b.machine.borrow_mut().r64(object + offset)?, 0);
        }
        b.guest.release(&mut b.machine.borrow_mut(), hold)?;
    }
    for (owner, op, out, field, scalar, kind, id) in [
        (
            "XRMirrorViewBlitDesc",
            "GetBlitParameter",
            "XRBlitParams",
            "srcTex",
            "srcTexArraySlice",
            "UnityEngine.RenderTexture",
            84,
        ),
        (
            "XRRenderPass",
            "GetRenderParameter",
            "XRRenderParameter",
            "occlusionMesh",
            "textureArraySlice",
            "UnityEngine.Mesh",
            43,
        ),
    ] {
        let xr = "UnityEngine.XR.XRDisplaySubsystem";
        let camera = if op == "GetRenderParameter" {
            "UnityEngine.Camera,"
        } else {
            ""
        };
        let sig =
            format!("{xr}/{owner}::{op}_Injected({xr}/{owner}&,{camera}System.Int32,{xr}/{out}&)");
        let shapes = b.handlers.borrow()[&sig].shapes.clone();
        let Shape::PlainRef(_, input_size) = shapes[0] else {
            panic!("invalid XR input")
        };
        let Some(shape @ Shape::RecordOut(_)) = shapes.last() else {
            panic!("invalid XR output")
        };
        let class = b.metadata.name_to_class[&format!("{xr}+{out}")];
        let (input, dst, bytes, object_offset, scalar_offset) = {
            let mut m = b.machine.borrow_mut();
            let header = b.guest.object_header_size(&mut m)?;
            let object_offset = b.guest.field_offset(&mut m, class, field)? - header;
            let scalar_offset = b.guest.field_offset(&mut m, class, scalar)? - header;
            let bytes = b.guest.class_value_size(&mut m, class)?.0 as usize;
            let input = m.alloc(input_size as u64)?;
            m.write(input, &vec![0; input_size])?;
            let dst = m.alloc(bytes as u64 + 8)?;
            m.write(dst, &vec![0xcc; bytes + 8])?;
            (input, dst, bytes, object_offset, scalar_offset)
        };
        let mut args = vec![0; shapes.len()];
        args[0] = input;
        *args.last_mut().unwrap() = dst;
        let Err(Stop::Error(msg)) = call(&b, &mut vm, &sig, &args) else {
            panic!("unexpected provider success")
        };
        assert!(msg.contains("no XR provider"), "{msg}");
        assert_eq!(
            b.machine.borrow_mut().read(dst, bytes + 8)?,
            vec![0xcc; bytes + 8]
        );

        // Isolate ABI writeback from provider availability. Seed an actual
        // engine object and verify both its identity and the array slice.
        let ty = find(&vm, kind).unwrap();
        let object = clr(vm.new_object(&ty))?;
        clr(crate::native::bind::material::new_asset(
            &b.engine,
            &mut vm,
            object,
            id,
            "test",
            crate::managed::Fields(vec![]),
        ))?;
        let ptr = b.receiver_to_guest(&mut vm, &Value::Object(object))?;
        let mut m = b.machine.borrow_mut();
        let mut after = Vec::new();
        m.set(10, dst);
        let Value::ByRef(slot) = b.argument(&mut m, &mut vm, 0, shape, &mut after)? else {
            panic!()
        };
        let Value::Struct(mut record) = clr(vm.read_byref(&slot))? else {
            panic!()
        };
        for (key, v) in &mut record.fields {
            let name = &vm
                .assembly(key.assembly)
                .unwrap()
                .field(key.token)
                .unwrap()
                .name;
            if name == field {
                *v = Value::Object(object);
            }
            if name == scalar {
                *v = Value::I32(37);
            }
        }
        clr(vm.write_byref(&slot, Value::Struct(record)))?;
        b.finish(&mut m, &mut vm, after)?;
        assert_eq!(m.r64(dst + object_offset)?, ptr);
        assert_eq!(m.r32(dst + scalar_offset)?, 37);
        assert_eq!(m.r64(dst + bytes as u64)?, 0xcccccccccccccccc);
        m.dealloc(input);
        m.dealloc(dst);
    }
    Ok(())
}

#[test]
#[ignore = "requires Win64 2020.3 IL2CPP Core and ParticleSystem modules"]
fn original_guest_win64_reference_arrays() -> Res<()> {
    use crate::native::bind::{core, material};
    let (mut vm, b, _) = installed::boot()?;
    let _active = ActiveGuard::enter(&b);
    let e = &b.engine;
    let scene = clr(e.world())?.new_scene("Array ABI", "Array.unity", 0);
    clr(e.world())?.active_scene = scene;
    let make = |vm: &mut Runtime, name: &str| -> Res<u64> {
        let ty = clr(e.managed_type(vm, name))?;
        let go = clr(core::create_game_object(e, vm, None, "Array", false))?;
        let id = clr(core::add_component(e, vm, go, &ty))?;
        let object = clr(clr(e.world())?.wrapper(id))?;
        b.receiver_to_guest(vm, &object)
    };
    let camera = make(&mut vm, "UnityEngine.Camera")?;
    let (arr, data, held) = {
        let mut m = b.machine.borrow_mut();
        let class = b.metadata.name_to_class["UnityEngine.Camera"];
        let array = b.guest.new_array(&mut m, class, 2)?;
        let held = b.guest.retain(&mut m, array)?;
        let data = b.guest.array(&mut m, array)?.0;
        b.guest.set_reference(&mut m, array, data + 8, camera)?;
        (array, data, held)
    };
    assert_eq!(
        call(
            &b,
            &mut vm,
            "UnityEngine.Camera::GetAllCamerasImpl(UnityEngine.Camera[])",
            &[arr]
        )?,
        1
    );
    {
        let mut m = b.machine.borrow_mut();
        assert_eq!(m.r64(data)?, camera);
        assert_eq!(m.r64(data + 8)?, camera);
        b.guest.release(&mut m, held)?;
    }

    let renderer = make(&mut vm, "UnityEngine.ParticleSystemRenderer")?;
    let ty = find(&vm, "UnityEngine.Mesh").unwrap();
    let mut meshes = Vec::new();
    for name in ["A", "B"] {
        let obj = clr(vm.new_object(&ty))?;
        clr(material::new_asset(
            e,
            &mut vm,
            obj,
            43,
            name,
            crate::managed::Fields(vec![]),
        ))?;
        meshes.push(b.receiver_to_guest(&mut vm, &Value::Object(obj))?);
    }
    let mut m = b.machine.borrow_mut();
    let class = b.metadata.name_to_class["UnityEngine.Mesh"];
    let array = b.guest.new_array(&mut m, class, 2)?;
    let held = b.guest.retain(&mut m, array)?;
    let slots = b.guest.array(&mut m, array)?.0;
    b.guest.set_reference(&mut m, array, slots, meshes[0])?;
    b.guest.set_reference(&mut m, array, slots + 8, meshes[1])?;
    drop(m);
    call(
        &b,
        &mut vm,
        "UnityEngine.ParticleSystemRenderer::SetMeshes(UnityEngine.Mesh[],System.Int32)",
        &[renderer, array, 1],
    )?;
    b.guest
        .set_reference(&mut b.machine.borrow_mut(), array, slots, 0)?;
    assert_eq!(
        call(
            &b,
            &mut vm,
            "UnityEngine.ParticleSystemRenderer::GetMeshes(UnityEngine.Mesh[])",
            &[renderer, array]
        )?,
        1
    );
    let mut m = b.machine.borrow_mut();
    assert_eq!(m.r64(slots)?, meshes[0]);
    assert_eq!(m.r64(slots + 8)?, meshes[1]);
    b.guest.release(&mut m, held)?;
    Ok(())
}

#[test]
#[ignore = "requires Win64 2020.3 IL2CPP PlayerPrefs"]
fn original_guest_win64_utf16_text() -> Res<()> {
    let (mut vm, b, _) = installed::boot_with_services(Some(vec![]))?;
    let _active = ActiveGuard::enter(&b);
    let units = vec![0x4e00, 0xd83d, 0xde80, 0, 0xd800, 0x41, 0xdc00];
    let key = b.guest.new_string(&mut b.machine.borrow_mut(), "missing")?;
    let fallback = text::new(&mut b.machine.borrow_mut(), &units)?;
    let result = call(
        &b,
        &mut vm,
        "UnityEngine.PlayerPrefs::GetString(System.String,System.String)",
        &[key, fallback],
    )?;
    let mut m = b.machine.borrow_mut();
    let read_chars = Il2Cpp::export_addr(&m, "il2cpp_string_chars")?;
    let chars = m.call(read_chars, &[result])?;
    for (i, &unit) in units.iter().enumerate() {
        assert_eq!(m.r16(chars + 2 * i as u64)?, unit);
    }
    let elem = vm.builtin("System.String");
    let item = Value::Object(clr(vm.string_utf16(units.clone()))?);
    let empty = Value::Object(clr(vm.string(""))?);
    let src = Value::Object(clr(vm.new_array(elem, vec![Value::Null, item, empty]))?);
    let array = b.result(&mut m, &mut vm, &Shape::StringArray, Some(src), 0)?;
    let held = b.guest.retain(&mut m, array)?;
    m.set(10, array);
    let out = b.argument(&mut m, &mut vm, 0, &Shape::StringArray, &mut Vec::new())?;
    let items = clr(vm.array_values(&out))?;
    assert!(items[0].is_null());
    assert_eq!(clr(vm.string_value(&items[1]))?, units);
    assert_eq!(clr(vm.string_value(&items[2]))?, Vec::<u16>::new());
    b.guest.release(&mut m, held)?;
    Ok(())
}

#[test]
#[ignore = "requires Win64 2020.3 IL2CPP Renderer.CopySharedMaterialArray"]
fn original_guest_win64_material_array() -> Res<()> {
    use crate::native::bind::{core, material};
    let (mut vm, b, _) = installed::boot()?;
    let _active = ActiveGuard::enter(&b);
    let e = &b.engine;
    let go = clr(core::create_game_object(
        e, &mut vm, None, "Renderer", false,
    ))?;
    let ty = clr(e.managed_type(&vm, "UnityEngine.MeshRenderer"))?;
    let id = clr(core::add_component(e, &mut vm, go, &ty))?;
    let obj = clr(clr(e.world())?.wrapper(id))?;
    let renderer = b.receiver_to_guest(&mut vm, &obj)?;
    let ty = clr(e.managed_type(&vm, "UnityEngine.Material"))?;
    let mut materials = Vec::new();
    for name in ["A", "B"] {
        let obj = clr(vm.new_object(&ty))?;
        clr(material::new_asset(
            e,
            &mut vm,
            obj,
            21,
            name,
            crate::managed::Fields(vec![]),
        ))?;
        materials.push(b.receiver_to_guest(&mut vm, &Value::Object(obj))?);
    }
    let mut m = b.machine.borrow_mut();
    let class = b.metadata.name_to_class["UnityEngine.Material"];
    let array = b.guest.new_array(&mut m, class, 3)?;
    let held = b.guest.retain(&mut m, array)?;
    let slots = b.guest.array(&mut m, array)?.0;
    b.guest.set_reference(&mut m, array, slots, materials[0])?;
    b.guest
        .set_reference(&mut m, array, slots + 16, materials[1])?;
    drop(m);
    call(
        &b,
        &mut vm,
        "UnityEngine.Renderer::SetMaterialArray(UnityEngine.Material[])",
        &[renderer, array],
    )?;
    assert_eq!(
        call(
            &b,
            &mut vm,
            "UnityEngine.Renderer::GetMaterialCount()",
            &[renderer]
        )?,
        3
    );
    let mut m = b.machine.borrow_mut();
    for (i, ptr) in [materials[1], materials[0], 0].into_iter().enumerate() {
        b.guest
            .set_reference(&mut m, array, slots + i as u64 * 8, ptr)?;
    }
    drop(m);
    call(
        &b,
        &mut vm,
        "UnityEngine.Renderer::CopySharedMaterialArray(UnityEngine.Material[])",
        &[renderer, array],
    )?;
    let mut m = b.machine.borrow_mut();
    assert_eq!(m.r64(slots)?, materials[0]);
    assert_eq!(m.r64(slots + 8)?, 0);
    assert_eq!(m.r64(slots + 16)?, materials[1]);
    b.guest.release(&mut m, held)?;
    Ok(())
}
