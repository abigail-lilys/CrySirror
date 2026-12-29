// SPDX-License-Identifier: MPL-2.0
use super::*;
use crate::native::{bind, session};

fn field(vm: &Runtime, v: &Value, name: &str) -> Value {
    let Value::Struct(s) = v else {
        panic!("expected a struct")
    };
    s.fields
        .iter()
        .find_map(|(f, v)| {
            (vm.assembly(f.assembly)
                .unwrap()
                .field(f.token)
                .unwrap()
                .name
                == name)
                .then(|| v.clone())
        })
        .unwrap()
}

fn graph(mode: i64, cap: i64) -> Fields {
    let mut f = crate::native::bind::vfx::tests::asset(0, 0);
    props::set_field(&mut f, "m_Infos.m_InstancingMode", Field::Int(mode));
    props::set_field(&mut f, "m_Infos.m_InstancingCapacity", Field::Int(cap));
    f
}

#[test]
fn batch_capacity_limits_follow_the_buffer_descriptors() {
    let mut f = graph(1, 9000);
    assert_eq!(capacity(&f), 9000);
    let descriptor = |fields: &[(&str, i64)]| {
        Field::Struct(Fields(
            fields
                .iter()
                .map(|(k, n)| (k.to_string(), Field::Int(*n)))
                .collect(),
        ))
    };
    props::set_field(
        &mut f,
        "m_Buffers",
        Field::Array(vec![
            descriptor(&[("capacity", 8192), ("stride", 16)]),
            descriptor(&[("capacity", 16384), ("stride", 16)]),
        ]),
    );
    assert_eq!(capacity(&f), 8191);
    props::set_field(
        &mut f,
        "m_Systems",
        Field::Array(vec![descriptor(&[("flags", 4)])]),
    );
    assert_eq!(capacity(&f), 1024);
    props::set_field(&mut f, "m_Infos.m_InstancingMode", Field::Int(0));
    assert_eq!(capacity(&f), 11);
    props::set_field(&mut f, "m_Infos.m_InstancingDisabledReason", Field::Int(4));
    assert_eq!(capacity(&f), 1);
}

#[test]
#[ignore = "requires the original Linux Mono VFXModule and dependencies"]
fn original_batch_lifecycle() -> anyhow::Result<()> {
    let dir = std::path::PathBuf::from(std::env::var("UNITY_FRAMEWORK_DIR")?);
    let mut vm = Runtime::with_game_config(Default::default());
    for name in [
        "mscorlib",
        "netstandard",
        "Unity.Scripting",
        "UnityEngine.SharedInternalsModule",
        "UnityEngine.ManagedKernelModule",
        "UnityEngine.ScriptingModule",
        "UnityEngine.CoreModule",
        "UnityEngine.VFXModule",
    ] {
        let dll = dir.join(format!("{name}.dll"));
        if dll.exists() {
            vm.load_assembly(&std::fs::read(dll)?)?;
        }
    }
    let e = session::empty_engine_for_target(
        &std::env::var("UNITY_FRAMEWORK_VERSION")?,
        [640, 360],
        Some(24),
    );
    bind::install(&mut vm, &e);
    let ty = e.managed_type(&vm, FX)?;
    let graph_ty = e.managed_type(&vm, "UnityEngine.VFX.VisualEffectAsset")?;
    let scene = e.world()?.new_scene("Batches", "Batches.unity", 0);
    e.world()?.scene_mut(scene).unwrap().loaded = true;
    e.world()?.active_scene = scene;
    let call = |vm: &mut Runtime, method: &str, a: &[Value]| {
        let m = vm.find_method(ty.assembly, MAN, method, a.len())?;
        vm.invoke(m, a)
    };
    let set = |vm: &mut Runtime, method: &str, a: &[Value]| {
        let m = vm.find_method(ty.assembly, FX, method, a.len() - 1)?;
        vm.invoke(m, a)
    };
    let handle = vm.new_object(&graph_ty)?;
    let _root = vm.root(handle)?;
    bind::material::new_asset(&e, &mut vm, handle, 2058629509, "Rain", graph(1, 2))?;
    let asset = Value::Object(handle);
    let stats = |vm: &mut Runtime| -> anyhow::Result<[i32; 6]> {
        let row = call(vm, "GetBatchedEffectInfo", std::slice::from_ref(&asset))?.unwrap();
        assert_eq!(field(vm, &row, "vfxAsset"), asset);
        Ok([
            "activeBatchCount",
            "inactiveBatchCount",
            "activeInstanceCount",
            "unbatchedInstanceCount",
            "totalInstanceCapacity",
            "maxInstancePerBatchCapacity",
        ]
        .map(|key| field(vm, &row, key).as_i32().unwrap()))
    };
    let batch = |vm: &mut Runtime, index| -> anyhow::Result<[i32; 2]> {
        let row = call(vm, "GetBatchInfo", &[asset.clone(), Value::I32(index)])?.unwrap();
        Ok(["capacity", "activeInstanceCount"].map(|key| field(vm, &row, key).as_i32().unwrap()))
    };
    assert_eq!(batch(&mut vm, 0)?, [0, 0]);
    assert_eq!(
        call(&mut vm, "get_batchEmptyLifetime", &[])?,
        Some(Value::I32(300))
    );
    call(&mut vm, "set_batchEmptyLifetime", &[Value::I32(4)])?;
    assert_eq!(
        call(&mut vm, "get_batchEmptyLifetime", &[])?,
        Some(Value::I32(4))
    );
    if e.since(2023, 2) {
        assert_eq!(
            call(&mut vm, "get_maxCapacity", &[])?,
            Some(Value::I32(100_000_000))
        );
        let h = vm.new_object(&graph_ty)?;
        let mut f = graph(1, 2);
        let row = |kind, key: &str| {
            Field::Struct(Fields(vec![
                ("type".into(), Field::Int(kind)),
                ("capacity".into(), Field::Int(4)),
                ("name".into(), Field::String("Rain".into())),
                (
                    "buffers".into(),
                    Field::Array(vec![Field::Struct(Fields(vec![
                        ("nameId".into(), Field::String(key.into())),
                        ("index".into(), Field::Int(0)),
                    ]))]),
                ),
            ]))
        };
        props::set_field(
            &mut f,
            "m_Systems",
            Field::Array(vec![row(0, "spawner_output"), row(1, "spawner_input")]),
        );
        let id = bind::material::new_asset(&e, &mut vm, h, 2058629509, "Capacity", f)?;
        for (limit, count) in [(3, 0), (4, 1)] {
            call(&mut vm, "set_maxCapacity", &[Value::I32(limit)])?;
            assert_eq!(super::super::graph(&e, id)?.particles.len(), count);
        }
        call(&mut vm, "set_maxCapacity", &[Value::I32(-1)])?;
        assert_eq!(call(&mut vm, "get_maxCapacity", &[])?, Some(Value::I32(-1)));
    }
    let mut objects = vec![];
    for _ in 0..3 {
        let go = bind::core::create_game_object(&e, &mut vm, None, "Emitter", false)?;
        let id = bind::core::add_component(&e, &mut vm, go, &ty)?;
        let fx = e.world()?.wrapper(id)?;
        set(
            &mut vm,
            "set_visualEffectAsset",
            &[fx.clone(), asset.clone()],
        )?;
        set(&mut vm, "set_pause", &[fx.clone(), Value::I32(1)])?;
        objects.push((go, fx));
    }
    super::super::frame(&e, &mut vm)?;
    assert_eq!(stats(&mut vm)?, [2, 0, 3, 0, 4, 2]);
    assert_eq!(batch(&mut vm, 0)?, [2, 2]);
    assert_eq!(batch(&mut vm, 1)?, [2, 1]);
    assert_eq!(batch(&mut vm, -1)?, [0, 0]);
    let mut list_ty = vm.builtin("System.Collections.Generic.List`1");
    list_ty.generic_args = vec![e.managed_type(&vm, SUMMARY)?].into();
    let list = vm.new_list(&list_ty, vec![])?;
    let _list = vm.root(list)?;
    for _ in 0..2 {
        call(&mut vm, "GetBatchedEffectInfos", &[Value::Object(list)])?;
        let rows = vm.list_values(list)?;
        assert_eq!(rows.len(), 1);
        assert_eq!(field(&vm, &rows[0], "activeInstanceCount"), Value::I32(3));
        assert_eq!(field(&vm, &rows[0], "vfxAsset"), asset);
        assert!(matches!(field(&vm,&rows[0],"totalCPUSizeInBytes"),Value::I64(n) if n>0));
    }
    let (go, fx) = objects.pop().unwrap();
    let assign = |vm: &mut Runtime, value| set(vm, "set_visualEffectAsset", &[fx.clone(), value]);
    e.clock.lock().unwrap().frame = 17;
    assign(&mut vm, Value::Null)?;
    assert_eq!(stats(&mut vm)?, [1, 1, 2, 0, 4, 2]);
    assert_eq!(batch(&mut vm, 1)?, [0, 0]);
    e.clock.lock().unwrap().frame = 21;
    call(&mut vm, "CleanupEmptyBatches", &[Value::I32(0)])?;
    assert_eq!(stats(&mut vm)?, [1, 1, 2, 0, 4, 2]);
    assign(&mut vm, asset.clone())?;
    assert_eq!(stats(&mut vm)?, [2, 0, 3, 0, 4, 2]);
    assign(&mut vm, Value::Null)?;
    assert_eq!(stats(&mut vm)?, [1, 1, 2, 0, 4, 2]);
    e.clock.lock().unwrap().frame = 26;
    super::super::frame(&e, &mut vm)?;
    assert_eq!(stats(&mut vm)?, [1, 0, 2, 0, 2, 2]);
    assign(&mut vm, asset.clone())?;
    assert_eq!(batch(&mut vm, 1)?, [2, 1]);
    if e.since(6000, 5) {
        let get = |vm: &mut Runtime, name| set(vm, name, std::slice::from_ref(&fx));
        assert_eq!(get(&mut vm, "get_allowInstancing")?, Some(Value::I32(1)));
        assert_eq!(
            get(&mut vm, "get_releaseInstanceWhenDisabled")?,
            Some(Value::I32(0))
        );
        set(&mut vm, "set_allowInstancing", &[fx.clone(), Value::I32(0)])?;
        assert_eq!(get(&mut vm, "get_allowInstancing")?, Some(Value::I32(0)));
        assert_eq!(stats(&mut vm)?, [2, 1, 3, 1, 5, 2]);
        get(&mut vm, "RecreateBatchInstance")?;
        assert_eq!(batch(&mut vm, 1)?, [1, 1]);
        bind::core::set_active(&e, &mut vm, go, false)?;
        assert_eq!(stats(&mut vm)?, [2, 1, 3, 1, 5, 2]);
        set(
            &mut vm,
            "set_releaseInstanceWhenDisabled",
            &[fx.clone(), Value::I32(1)],
        )?;
        assert_eq!(
            get(&mut vm, "get_releaseInstanceWhenDisabled")?,
            Some(Value::I32(1))
        );
        assert_eq!(stats(&mut vm)?, [1, 2, 2, 0, 5, 2]);
        bind::core::set_active(&e, &mut vm, go, true)?;
        assert_eq!(batch(&mut vm, 1)?, [1, 1]);
    }
    assign(&mut vm, Value::Null)?;
    call(&mut vm, "FlushEmptyBatches", &[])?;
    assert_eq!(stats(&mut vm)?, [1, 0, 2, 0, 2, 2]);
    Ok(())
}

/// Run the shipped Linux functions with a controlled asset, two live
/// batches and one spare. Only the pool destructor is stopped at entry:
/// the guest has no Unity allocator for these authored records.
#[cfg(feature = "il2cpp-guest")]
#[test]
#[ignore = "UNITY_TEXT_LINUX requires the 6000.7.0f1 Linux release UnityPlayer.so"]
fn linux_player_batch_reference() -> Result<(), Box<dyn std::error::Error>> {
    let (mut m, base) = crate::native::bind::textcore_guest::player_image()?;
    for (name_slot, offset) in [
        (0x30a30c8, 0x18ffb30),
        (0x30a30d0, 0x19008d0),
        (0x30a3120, 0x18ffa90),
        (0x30a3158, 0x18ffad0),
    ] {
        assert_eq!(m.r64(base + name_slot + 0x5a0)?, base + offset);
    }
    m.start()?;
    let manager = m.alloc(0x2000)?;
    m.write(manager, &[0; 0x2000])?;
    let table = manager + 0x400;
    let asset = manager + 0x500;
    let obj = manager + 0x1400;
    let slot = manager + 0x700;
    let rows = manager + 0x800;
    let indices = manager + 0x900;
    let out = manager + 0x1000;
    let clock = manager + 0x1200;
    m.w64(base + 0x3190cb8, manager)?;
    m.w64(base + 0x3190c50, clock)?;
    m.w64(manager + 0x2c8, table)?;
    m.w32(manager + 0x2d4, 1)?;
    // Leave an empty sentinel for the miss probe. The player masks the
    // hash into eight-byte units and multiplies it by three (24-byte row).
    m.w32(manager + 0x2d0, 8)?;
    m.w32(table, u32::MAX)?;
    m.w32(table + 24, u32::MAX)?;
    m.w64(asset + 8, 1)?;
    let hash = 0x9e3779b97f4a7c15u64;
    let key = (hash >> 32 ^ hash >> 48) as u32;
    let table = table + u64::from(key & 8) * 3;
    m.w32(table, key & !3)?;
    m.w64(table + 8, 1)?;
    m.w64(table + 16, rows)?;
    m.w64(rows, 1)?;
    m.w64(base + 0x3223400, slot)?;
    m.w32(base + 0x3223408, 2)?;
    m.w64(slot + 24, asset)?;
    m.w64(rows + 0x88, indices)?;
    m.w64(rows + 0x98, 2)?;
    m.w64(rows + 0xa8, indices + 16)?;
    m.w64(rows + 0xb8, 1)?;
    for (i, (cap, count)) in [(2, 2), (1, 1), (8, 0)].into_iter().enumerate() {
        let batch = manager + 0xa00 + i as u64 * 0x180;
        m.w64(indices + 8 * i as u64, batch)?;
        m.w32(batch + 8, count)?;
        m.w32(batch + 0x20, cap)?;
        m.w64(batch + 0x30, 17)?;
    }
    let invoke = |m: &mut crysirror_guest_x64::Machine, off: u64, args: &[u64]| {
        for (&arg, r) in args.iter().zip([7, 6, 2, 1, 8, 9]) {
            m.set(r, arg);
        }
        m.call(base + off, &[])
    };
    let mut pool = Pool::default();
    pool.join(1, 2);
    pool.join(2, 2);
    pool.join(3, 1);
    pool.inactive.push(Batch {
        capacity: 8,
        members: vec![],
        released: 17,
    });
    invoke(&mut m, 0x1896a00, &[out, rows])?;
    for (i, (name, value)) in pool.summary(Value::Null).iter().skip(1).take(6).enumerate() {
        assert_eq!(
            m.r32(out + 8 + 4 * i as u64)?,
            value.as_i32()? as u32,
            "{name}"
        );
    }
    for index in [0, 1, 2, u32::MAX] {
        m.w64(out, u64::MAX)?;
        invoke(&mut m, 0x19008d0, &[asset, index.into(), out])?;
        let expected = pool
            .active
            .get(index as usize)
            .map(|b| (b.capacity, b.members.len() as u32))
            .unwrap_or_default();
        assert_eq!((m.r32(out)?, m.r32(out + 4)?), expected);
    }
    invoke(&mut m, 0x19008d0, &[obj, 0, out])?;
    assert_eq!(m.r64(out)?, 0);
    for n in [u32::MAX, 0, 4] {
        invoke(&mut m, 0x18ffad0, &[n.into()])?;
        assert_eq!(invoke(&mut m, 0x18ffa90, &[])? as u32, n);
    }
    for n in [0, 1, 100_000_000, u32::MAX] {
        invoke(&mut m, 0x18ff7a0, &[n.into()])?;
        assert_eq!(invoke(&mut m, 0x18ff760, &[])? as u32, n);
    }
    for n in [1, 0, 1] {
        invoke(&mut m, 0x1905360, &[obj, n])?;
        assert_eq!(invoke(&mut m, 0x1905330, &[obj])?, n);
        invoke(&mut m, 0x1905460, &[obj, 1 - n])?;
        assert_eq!(invoke(&mut m, 0x1905430, &[obj])? as u8, (1 - n) as u8);
        assert_eq!(invoke(&mut m, 0x1905330, &[obj])?, n);
    }
    m.w64(clock + 0x168, 21)?;
    invoke(&mut m, 0x18ffb30, &[0])?;
    pool.cleanup(21, 4, false);
    assert_eq!(m.r64(rows + 0xb8)?, pool.inactive.len() as u64);
    let release = base + 0x1897cd0;
    m.vm.add_breakpoint(release);
    for (now, force) in [(22, false), (18, true)] {
        m.w64(rows + 0xb8, 1)?;
        m.w64(clock + 0x168, now)?;
        let frame = m.begin_call(base + 0x18ffb30, &[])?;
        m.set(7, force as u64);
        let stop = m.vm.run();
        assert_eq!(m.vm.cpu.read_pc(), release, "{stop:?}");
        assert_eq!(m.reg(6), m.r64(indices + 16)?);
        assert_eq!(m.r64(rows + 0xb8)?, 0);
        assert_eq!(m.r64(rows + 0x98)?, 2);
        m.end_call(frame);
    }
    Ok(())
}
