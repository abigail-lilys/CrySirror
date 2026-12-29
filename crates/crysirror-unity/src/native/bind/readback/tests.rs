// SPDX-License-Identifier: MPL-2.0
use super::*;
use crate::native::{bind, session};
use crysirror_dotnet::clr::value::ManagedByRef;

#[test]
fn readback_borrow_cannot_write_reused_or_short_storage() -> anyhow::Result<()> {
    let mut vm = Runtime::with_game_config(Default::default());
    let e = session::empty_engine("2019.4.9f1", [48, 48]);
    let dest = vm.allocate_domain_storage(12, 8)?;
    let desc = vm.allocate_domain_storage(16, 8)?;
    let descriptor = Value::NativeInt(desc as isize);
    vm.write_native(desc, &(dest as u64).to_le_bytes())?;
    let make = |vm: &mut Runtime| {
        let target = Destination::read(&e, vm, &descriptor)?;
        stage(
            vm,
            Some(Source::Texture(
                vec![vec![1, 2, 3, 4], vec![5, 6, 7, 8]],
                [1, 1, 2],
            )),
            target,
        )
    };
    vm.write_native(desc + 8, &7_i64.to_le_bytes())?;
    assert!(make(&mut vm)?.error);
    vm.write_native(desc + 8, &12_i64.to_le_bytes())?;
    let mut ok = make(&mut vm)?;
    let mut dropped = make(&mut vm)?;
    assert!(ok.address(&e, &mut vm, 0).is_err());
    assert_eq!(vm.read_native(dest, 12)?, [0; 12]);
    ok.publish(&e, &mut vm, 1)?;
    assert_eq!(
        vm.read_native(dest, 12)?,
        [1, 2, 3, 4, 5, 6, 7, 8, 0, 0, 0, 0]
    );
    assert_eq!(ok.address(&e, &mut vm, 1)?, dest + 4);
    assert!(ok.address(&e, &mut vm, 2).is_err());
    vm.release_domain_storage(dest)?;
    let replacement = vm.allocate_domain_storage(12, 8)?;
    dropped.publish(&e, &mut vm, 2)?;
    assert!(dropped.error && ok.address(&e, &mut vm, 0).is_err());
    assert_eq!(vm.read_native(replacement, 12)?, [0; 12]);
    for addr in [desc, replacement, ok.base.unwrap(), dropped.base.unwrap()] {
        vm.release_domain_storage(addr)?;
    }
    Ok(())
}

#[test]
#[ignore = "original standalone CoreModule 2018.1/2 or 2019.1–4"]
fn original_readback_buffer_slice_lifetime() -> anyhow::Result<()> {
    let path = std::path::PathBuf::from(std::env::var("UNITY_FRAMEWORK_DIR")?);
    let v = std::env::var("UNITY_FRAMEWORK_VERSION")?;
    let mut vm = Runtime::with_game_config(Default::default());
    let core = vm.load_assembly(&std::fs::read(path.join("UnityEngine.CoreModule.dll"))?)?;
    let e = session::empty_engine(&v, [48, 48]);
    let other = session::empty_engine(&v, [48, 48]);
    bind::install(&mut vm, &e);
    let (api, request) = types(&e);
    let ty = vm.find_type(core, request)?;
    let cb = "UnityEngine.ComputeBuffer";
    let buffer = Value::Object(vm.new_object(&vm.find_type(core, cb)?)?);
    let _root = vm.root(buffer.as_object()?)?;
    let init = vm.find_method(core, cb, ".ctor", 2)?;
    vm.invoke(init, &[buffer.clone(), Value::I32(3), Value::I32(4)])?;
    assert!(super::super::compute::readback_range(&other, &mut vm, &buffer, None).is_err());
    let i32ty = vm.builtin("System.Int32");
    let words = vm.new_array(
        i32ty,
        vec![
            Value::I32(0x01020304),
            Value::I32(-1),
            Value::I32(0x42434445),
        ],
    )?;
    let _words = vm.root(words)?;
    let send = vm.find_method(core, cb, "InternalSetData", 5)?;
    let args = [
        buffer.clone(),
        Value::Object(words),
        Value::I32(0),
        Value::I32(0),
        Value::I32(3),
        Value::I32(4),
    ];
    vm.invoke(send.clone(), &args)?;
    let read = |vm: &mut Runtime, size, offset| -> anyhow::Result<_> {
        let r = vm
            .invoke_static(
                core,
                api,
                "Request_Internal_ComputeBuffer_2",
                &[buffer.clone(), Value::I32(size), Value::I32(offset)],
            )?
            .unwrap();
        let obj = vm.box_value(r, &ty)?.as_object()?;
        Ok((vm.root(obj)?, Value::ByRef(ManagedByRef::Boxed(obj))))
    };
    let dest = if v.starts_with("2019.3.") || v.starts_with("2019.4.") {
        let out = vm.allocate_domain_storage(8, 16)?;
        let desc = vm.allocate_domain_storage(16, 8)?;
        vm.write_native(desc, &(out as u64).to_le_bytes())?;
        vm.write_native(desc + 8, &8_i64.to_le_bytes())?;
        vm.invoke_static(
            core,
            api,
            "Request_Internal_ComputeBuffer_4",
            &[
                buffer.clone(),
                Value::I32(6),
                Value::I32(3),
                Value::NativeInt(desc as isize),
            ],
        )?;
        vm.release_domain_storage(desc)?;
        assert_eq!(vm.read_native(out, 8)?, [0; 8]);
        Some(out)
    } else {
        None
    };
    let (_root1, req) = read(&mut vm, 6, 3)?;
    let (_root2, invalid) = read(&mut vm, 8, 6)?;
    let query = |vm: &mut Runtime, req: &Value, name: &str| -> anyhow::Result<i32> {
        let m = vm.find_method(core, request, name, 0)?;
        Ok(vm.invoke(m, std::slice::from_ref(req))?.unwrap().as_i32()?)
    };
    assert_eq!(query(&mut vm, &req, "IsDone")?, 0);
    vm.write_byref(
        &ManagedByRef::ArrayElement {
            array: words,
            index: 1,
        },
        Value::I32(23),
    )?;
    vm.invoke(send, &args)?;
    vm.invoke_static(core, cb, "DestroyBuffer", std::slice::from_ref(&buffer))?;
    frame(&other, &mut vm)?;
    assert_eq!(query(&mut vm, &req, "IsDone")?, 0);
    let wait = vm.find_method(core, request, "WaitForCompletion", 0)?;
    vm.invoke(wait, std::slice::from_ref(&req))?;
    assert_eq!(query(&mut vm, &req, "IsDone")?, 1);
    assert_eq!(query(&mut vm, &invalid, "IsDone")?, 0);
    assert_eq!(query(&mut vm, &req, "HasError")?, 0);
    assert_eq!(query(&mut vm, &req, "GetLayerDataSize")?, 6);
    assert_eq!(query(&mut vm, &req, "GetLayerCount")?, 1);
    let raw = vm.find_method(core, request, "GetDataRaw", 1)?;
    let addr = vm
        .invoke(raw, &[req.clone(), Value::I32(0)])?
        .unwrap()
        .as_native_int()? as usize;
    assert_eq!(vm.read_native(addr, 6)?, [1, 255, 255, 255, 255, 0x45]);
    frame(&e, &mut vm)?;
    assert_eq!(query(&mut vm, &invalid, "HasError")?, 1);
    e.clock.lock().unwrap().frame += 1;
    frame(&e, &mut vm)?;
    assert_eq!(vm.read_native(addr, 6)?, [1, 255, 255, 255, 255, 0x45]);
    e.clock.lock().unwrap().frame += 1;
    frame(&e, &mut vm)?;
    assert!(vm.read_native(addr, 6).is_err());
    if let Some(out) = dest {
        assert_eq!(vm.read_native(out, 8)?, [1, 255, 255, 255, 255, 0x45, 0, 0]);
        vm.release_domain_storage(out)?;
    }
    assert_eq!(query(&mut vm, &req, "HasError")?, 1);
    Ok(())
}

#[test]
#[ignore = "requires matching UnityEngine.CoreModule.dll and ReadbackCommands.dll"]
fn original_command_readback_callbacks() -> anyhow::Result<()> {
    let path = std::path::PathBuf::from(std::env::var("UNITY_FRAMEWORK_DIR")?);
    let v = std::env::var("UNITY_FRAMEWORK_VERSION")?;
    let mut vm = Runtime::with_game_config(Default::default());
    let core = vm.load_assembly(&std::fs::read(path.join("UnityEngine.CoreModule.dll"))?)?;
    let harness = vm.load_assembly(&std::fs::read(std::env::var("UNITY_READBACK_HARNESS")?)?)?;
    let e = session::empty_engine(&v, [48, 48]);
    bind::install(&mut vm, &e);
    let new = |vm: &mut Runtime, ty: &str, args: &[Value]| -> anyhow::Result<_> {
        let v = Value::Object(vm.new_object(&vm.find_type(core, ty)?)?);
        let r = vm.root(v.as_object()?)?;
        let init = vm.find_method(core, ty, ".ctor", args.len())?;
        vm.invoke(init, &[&[v.clone()][..], args].concat())?;
        Ok((r, v))
    };
    let (_buffer, b) = new(
        &mut vm,
        "UnityEngine.ComputeBuffer",
        &[Value::I32(3), Value::I32(4)],
    )?;
    let cb = "UnityEngine.Rendering.CommandBuffer";
    let (_cmd, c) = new(&mut vm, cb, &[])?;
    let call = |vm: &mut Runtime, n: &str, a: &[Value]| {
        vm.invoke_static(harness, "ReadbackCommands", n, a)
    };
    let counts = |vm: &mut Runtime| -> anyhow::Result<_> {
        Ok((
            call(vm, "Calls", &[])?.unwrap().as_i32()?,
            call(vm, "Result", &[])?.unwrap().as_i32()?,
        ))
    };
    call(&mut vm, "Immediate", std::slice::from_ref(&b))?;
    assert_eq!(counts(&mut vm)?, (0, 0));
    frame(&e, &mut vm)?;
    assert_eq!(counts(&mut vm)?, (1, 12));
    call(&mut vm, "Record", &[c.clone(), b.clone()])?;
    frame(&e, &mut vm)?;
    assert_eq!(counts(&mut vm)?, (1, 12));
    let (base, _) = super::super::compute::readback_range(&e, &mut vm, &b, None)?.unwrap();
    vm.write_native(base + 4, &[1, 2, 3, 4])?;
    super::super::commandbuffer::execute(&e, &mut vm, &c)?;
    vm.write_native(base + 4, &[5, 6, 7, 8])?;
    assert_eq!(counts(&mut vm)?, (1, 12));
    frame(&e, &mut vm)?;
    assert_eq!(counts(&mut vm)?, (2, 4));
    let snapshot = |vm: &mut Runtime| -> R<_> {
        let address = requests(&e)?
            .live
            .iter_mut()
            .next_back()
            .unwrap()
            .1
            .address(&e, vm, 0)?;
        vm.read_native(address, 4)
    };
    assert_eq!(snapshot(&mut vm)?, [1, 2, 3, 4]);
    if let Ok(wait) = vm.find_method(core, cb, "WaitAllAsyncReadbackRequests", 0) {
        vm.invoke(wait, std::slice::from_ref(&c))?;
        super::super::commandbuffer::execute(&e, &mut vm, &c)?;
        assert_eq!(counts(&mut vm)?, (3, 4));
        assert_eq!(snapshot(&mut vm)?, [5, 6, 7, 8]);
    }
    let before = counts(&mut vm)?;
    let clear = vm.find_method(core, cb, "Clear", 0)?;
    vm.invoke(clear, std::slice::from_ref(&c))?;
    super::super::commandbuffer::execute(&e, &mut vm, &c)?;
    frame(&e, &mut vm)?;
    assert_eq!(counts(&mut vm)?, before);
    Ok(())
}
