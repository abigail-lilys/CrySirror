// SPDX-License-Identifier: MPL-2.0
//! Buffer and kernel calls which 2020.1 and later added. A buffer's native
//! pointer doubles as its `GraphicsBufferHandle`.
use super::*;

pub(in crate::native::bind) fn handle(e: &Engine, vm: &mut Runtime, p: isize) -> R<Value> {
    let id = u32::try_from(p).map_err(|_| host("graphics buffer handle"))?;
    crate::native::bind::physics::named(e, vm, "UnityEngine.GraphicsBufferHandle", &[("value", Value::I32(id as i32))])
}

fn owned(e: &Engine, vm: &mut Runtime, this: &Value, f: impl Fn(&Buffer) -> i32) -> R<Option<Value>> {
    Ok(Some(Value::I32(f(&lookup(e, vm, this)?))))
}

/// CPU writes go straight to the storage a shader would read.
fn begin_write(e: &Engine, vm: &mut Runtime, a: &[Value]) -> R<Option<Value>> {
    let b = lookup(e, vm, &a[0])?;
    let at = range(b, index(&a[1])?, index(&a[2])?)?;
    Ok(Some(Value::NativeInt(at as isize)))
}

fn copy_whole(e: &Engine, vm: &mut Runtime, a: &[Value]) -> R<Option<Value>> {
    let (from, to) = (lookup(e, vm, &a[0])?, lookup(e, vm, &a[1])?);
    let size = from.count * from.stride;
    if size != to.count * to.stride {
        return Err(host("Graphics.CopyBuffer needs buffers of the same size"));
    }
    vm.move_guest_memory(to.base, from.base, size)?;
    written(e, vm, to)?;
    Ok(None)
}

pub(super) fn install(vm: &mut Runtime, e: &Shared) {
    on(vm, e, GB, &["InitBuffer"], 4, true, |e, vm, a| {
        let p = new_graphics_buffer(e, vm, a[2].as_i32()?, a[3].as_i32()?, a[0].as_i32()?)?;
        if let Some(b) = buffers(e)?.get_mut(&p) {
            b.usage = a[1].as_i32()?;
        }
        Ok(Some(Value::NativeInt(p)))
    });
    on(vm, e, GB, &["InternalGetData"], 5, false, |e, vm, a| transfer(e, vm, a, false));
    on(vm, e, GB, &["get_target"], 0, false, |e, vm, a| owned(e, vm, &a[0], |b| b.kind));
    on(vm, e, GB, &["GetUsageFlags"], 0, false, |e, vm, a| owned(e, vm, &a[0], |b| b.usage));
    // ComputeBufferMode.Immutable; SubUpdates only selects the write path.
    on(vm, e, CB, &["get_usage"], 0, false, |e, vm, a| owned(e, vm, &a[0], |b| b.usage));
    on(vm, e, GB, &["SetName"], 1, false, |_, _, _| Ok(None));
    on(vm, e, GB, &["SetCounterValue"], 1, false, |e, vm, a| {
        let p = ptr(vm, &a[0])?;
        let value = a[1].as_i32()? as u32;
        buffers(e)?.get_mut(&p).ok_or_else(|| host("released buffer handle"))?.counter = value;
        Ok(None)
    });
    on(vm, e, GB, &["get_bufferHandle_Injected"], 1, false, |e, vm, a| {
        let p = ptr(vm, &a[0])?;
        let v = handle(e, vm, p)?;
        put(vm, &a[1], v)?;
        Ok(None)
    });
    for owner in [CB, GB] {
        on(vm, e, owner, &["IsValidBuffer"], 1, true, |e, vm, a| {
            Ok(Some(Value::I32(i32::from(!a[0].is_null() && binding_id(e, vm, &a[0])? != 0))))
        });
        on(vm, e, owner, &["BeginBufferWrite"], 2, false, begin_write);
        on(vm, e, owner, &["EndBufferWrite"], 1, false, |e, vm, a| {
            let b = lookup(e, vm, &a[0])?;
            written(e, vm, b)?;
            Ok(None)
        });
    }
    // C is a ComputeBuffer operand, G a GraphicsBuffer.
    for name in ["CopyCountCC", "CopyCountCG", "CopyCountGC", "CopyCountGG"] {
        on(vm, e, GB, &[name], 3, true, move |e, vm, a| {
            let (from, to) = (lookup(e, vm, &a[0])?, lookup(e, vm, &a[1])?);
            let counter = if from.counted { from.counter } else { 0 };
            vm.write_native(range(to, index(&a[2])?, 4)?, &counter.to_le_bytes())?;
            written(e, vm, to)?;
            Ok(None)
        });
    }
    on(vm, e, "UnityEngine.Graphics", &["CopyBufferImpl"], 2, true, copy_whole);
    for name in ["Internal_SetBuffer", "Internal_SetGraphicsBuffer"] {
        on(vm, e, CS, &[name], 3, false, bind_buffer);
    }
    for name in ["SetConstantBuffer", "SetConstantComputeBuffer", "SetConstantGraphicsBuffer"] {
        on(vm, e, CS, &[name], 4, false, bind_constant);
    }
    on(vm, e, CS, &["Internal_DispatchIndirectGraphicsBuffer"], 3, false, dispatch);
}

#[test]
#[ignore = "requires original Linux Mono CoreModule"]
fn original_buffer_counter_flags() -> anyhow::Result<()> {
    use crate::native::{bind, session};
    use Value::I32 as N;
    let dir = std::path::PathBuf::from(std::env::var("UNITY_FRAMEWORK_DIR")?);
    let version = std::env::var("UNITY_FRAMEWORK_VERSION")?;
    let mut vm = Runtime::with_game_config(Default::default());
    let asm = vm.load_assembly(&std::fs::read(dir.join("UnityEngine.CoreModule.dll"))?)?;
    let e = session::empty_engine_for_target(&version, [32, 32], Some(24));
    bind::install(&mut vm, &e);
    let make = |vm: &mut Runtime, name, kind| -> anyhow::Result<_> {
        let ty = vm.find_type(asm, name)?;
        let obj = vm.new_object(&ty)?;
        let args = if name == CB {
            vec![N(3), N(4), N(kind), N(0)]
        } else if vm.find_method(asm, GB, "InitBuffer", 4).is_ok() {
            vec![N(kind), N(0), N(3), N(4)]
        } else {
            vec![N(kind), N(3), N(4)]
        };
        let raw = vm.invoke_static(asm, name, "InitBuffer", &args)?.unwrap();
        let (base, _) = batch_range(&e, raw.as_native_int()? as u32, 0, 0)?;
        vm.set_field(obj, "m_Ptr", raw)?;
        Ok((Value::Object(obj), base))
    };
    let (dst, base) = make(&mut vm, CB, 1)?;
    let (graphics, other) = make(&mut vm, GB, 32)?;
    for (owner, kind) in [(CB, 4), (CB, 2), (GB, 128), (GB, 64)] {
        let (source, _) = make(&mut vm, owner, kind)?;
        let set = vm.find_method(asm, owner, "SetCounterValue", 1)?;
        vm.invoke(set, &[source.clone(), N(0x10400000 + kind)])?;
        let mut wanted = [0xcc; 12];
        wanted[4..8].copy_from_slice(&(0x10400000 + kind).to_le_bytes());
        let mut paths = vec![
            (
                GB,
                if owner == CB {
                    "CopyCountCC"
                } else {
                    "CopyCountGC"
                },
                dst.clone(),
                base,
            ),
            (
                GB,
                if owner == CB {
                    "CopyCountCG"
                } else {
                    "CopyCountGG"
                },
                graphics.clone(),
                other,
            ),
        ];
        if owner == CB {
            paths.push((CB, "CopyCount", dst.clone(), base));
        }
        for (decl, method, to, address) in paths {
            vm.fill_guest_memory(address, 0xcc, 12)?;
            vm.invoke_static(asm, decl, method, &[source.clone(), to, N(4)])?;
            assert_eq!(vm.read_native(address, 12)?, wanted, "{method} {kind}");
        }
    }
    assert!(!lookup(&e, &mut vm, &dst)?.counted);
    assert!(!lookup(&e, &mut vm, &graphics)?.counted);

    // Authored cs_5_0 probe: dst[dst.IncrementCounter()] = dispatchThreadID.x.
    // Run it through the installed overloads, then read both the hidden count
    // and the two words it reserved. The first word must remain untouched.
    use crate::managed::{Fields, Value as M};
    let mut body = [
        0x50050u32,
        0,
        4 << 24 | 158 | (1 << 23),
        0x11e002,
        0,
        4,
        2 << 24 | 95,
        0x20012,
        2 << 24 | 104,
        1,
        4 << 24 | 155,
        2,
        1,
        1,
        5 << 24 | 178,
        0x100012,
        0,
        0x11e002,
        0,
        8 << 24 | 168,
        0x11e012,
        0,
        0x10000a,
        0,
        0x4001,
        0,
        0x2000a,
        1 << 24 | 62,
    ];
    body[1] = body.len() as u32;
    let size = body[1] * 4;
    let code = [
        u32::from_le_bytes(*b"DXBC"),
        0,
        0,
        0,
        0,
        1,
        44 + size,
        1,
        36,
        u32::from_le_bytes(*b"SHEX"),
        size,
    ]
    .into_iter()
    .chain(body)
    .flat_map(u32::to_le_bytes)
    .collect();
    let binding = M::Struct(Fields(vec![
        ("name".into(), M::String("dst".into())),
        ("bindPoint".into(), M::Int(0)),
    ]));
    let kernel = M::Struct(Fields(vec![
        ("name".into(), M::String("Insert".into())),
        ("code".into(), M::Bytes(code)),
        ("outBuffers".into(), M::Array(vec![binding])),
    ]));
    let ty = vm.find_type(asm, CS)?;
    let shader = vm.new_object(&ty)?;
    bind::material::new_asset(
        &e,
        &mut vm,
        shader,
        72,
        "counter probe",
        Fields(vec![("kernels".into(), M::Array(vec![kernel]))]),
    )?;
    let (buf, addr) = make(&mut vm, CB, 4)?;
    vm.fill_guest_memory(addr, 0xaa, 12)?;
    let set = vm.find_method(asm, CB, "SetCounterValue", 1)?;
    vm.invoke(set, &[buf.clone(), N(1)])?;
    let int = vm.builtin("System.Int32");
    let cb = vm.find_type(asm, CB)?;
    let attach = vm.find_method_by_signature(&ty, "SetBuffer", &[int.clone(), int, cb])?;
    let id = e.gfx()?.property_id("dst");
    vm.invoke(attach, &[Value::Object(shader), N(0), N(id), buf.clone()])?;
    let dispatch = vm.find_method(asm, CS, "Dispatch", 4)?;
    vm.invoke(dispatch, &[Value::Object(shader), N(0), N(1), N(1), N(1)])?;
    vm.invoke_static(asm, CB, "CopyCount", &[buf, dst, N(0)])?;
    assert_eq!(vm.read_native(base, 4)?, 3u32.to_le_bytes());
    let bytes = vm.read_native(addr, 12)?;
    assert_eq!(bytes[..4], [0xaa; 4]);
    let mut words = bytes[4..]
        .as_chunks::<4>()
        .0
        .iter()
        .copied()
        .map(u32::from_le_bytes)
        .collect::<Vec<_>>();
    words.sort_unstable();
    assert_eq!(words, [0, 1]);
    Ok(())
}
