// SPDX-License-Identifier: MPL-2.0
//! Linux 6000.7 UnityPlayer.so: PropertyStreamHandle 1bf6d10/1bf6d60,
//! read mask 1bf6e90, scene 1bf7c30/1bf7e00, batches 1bf8140/1bf85c0.
//! Reads consult input mask +0x38. Writes mark a separate mask +0x58.
//! The raw payload is an integer of the original EntityId's full width.
use super::*;
use crate::native::math::deref;
const STREAM: &str = "UnityEngine.Animations.PropertyStreamHandle";
const SCENE: &str = "UnityEngine.Animations.PropertySceneHandle";
const BATCH: &str = "UnityEngine.Animations.AnimationStreamHandleUtility";
const SCENE_BATCH: &str = "UnityEngine.Animations.AnimationSceneHandleUtility";
const ID: &str = "UnityEngine.EntityId";
const REF: i32 = 9;

pub(super) fn profile(vm: &Runtime, e: &Engine) -> bool {
    vm.assemblies().any(|(asm, m)| {
        m.name == "UnityEngine.CoreModule"
            && props::mono6::verified_linux_core(e, m.module_version_id)
            && vm.find_type(asm, ID).is_ok()
    })
}

pub(super) fn capture_inputs(s: &mut Stream) {
    s.entity_inputs.clear();
    s.entity_inputs.extend(s.entities.keys().copied());
    s.entity_inputs.extend(
        s.clip_bindings
            .iter()
            .filter_map(|(k, (b, _))| b.pptr.then_some(*k)),
    );
}

// Discrete channels use the same winning input as clip object references.
pub(super) fn mix(out: &mut Stream, inputs: &[(Stream, f32)]) {
    for k in inputs.iter().flat_map(|(s, _)| s.entities.keys()) {
        if let Some((s, _)) = inputs
            .iter()
            .filter(|(s, w)| *w > 0.0 && (s.entities.contains_key(k) || s.is_reference(k)))
            .max_by(|a, b| a.1.total_cmp(&b.1))
            && let Some(&raw) = s.entities.get(k)
        {
            out.entities.insert(*k, raw);
            out.props.remove(k);
        }
    }
}

fn instance(e: &Engine, obj: &Value) -> R<u64> {
    let w = e.world()?;
    let Some(id) = w.try_id(obj) else {
        return Ok(0);
    };
    Ok(u64::from(w.instance_id(id)? as u32))
}

fn scene_value(e: &Engine, vm: &mut Runtime, b: &PropBind) -> R<Option<u64>> {
    let Some((id, script)) = component(e, vm, b)? else {
        return Ok(None);
    };
    let obj = match script {
        Some(obj) => vm.get_field(obj, &b.property)?,
        None => props::get_object(e, vm, id, &b.property)?,
    };
    Ok(Some(instance(e, &obj)?))
}

pub(super) fn apply_value(e: &Engine, vm: &mut Runtime, b: &PropBind, raw: u64) -> R<()> {
    let Some((id, script)) = component(e, vm, b)? else {
        return Ok(());
    };
    // A foreign high word cannot alias the low word of a live object.
    let obj = {
        let w = e.world()?;
        let target = u32::try_from(raw)
            .ok()
            .and_then(|low| w.generation_from_instance_id(low as i32));
        w.wrapper_opt(target)
    };
    if let Some(o) = script {
        vm.set_field(o, &b.property, obj)?;
    } else {
        props::set_object(e, id, &b.property, &obj)?;
    }
    Ok(())
}

fn read(e: &Engine, vm: &mut Runtime, sid: isize, b: &PropBind) -> R<u64> {
    let key = b.key();
    let (raw, clip) = stream(e, sid, |s| {
        (
            s.entities.get(&key).copied(),
            s.props.get(&key).copied().filter(|_| s.is_reference(&key)),
        )
    })?;
    if let Some(raw) = raw {
        return Ok(raw);
    }
    if let Some(value) = clip {
        let obj = super::super::slots::object(e, vm, value)?;
        return instance(e, &obj);
    }
    Ok(scene_value(e, vm, b)?.unwrap_or(0))
}

fn write(e: &Engine, sid: isize, b: &PropBind, raw: u64, masked: bool) -> R<()> {
    let key = b.key();
    stream(e, sid, |s| {
        if !masked || !s.entity_inputs.contains(&key) {
            s.entities.insert(key, raw);
            s.props.remove(&key);
        }
    })
}

fn unpack(bytes: &[u8]) -> u64 {
    let mut raw = [0; 8];
    raw[..bytes.len()].copy_from_slice(bytes);
    u64::from_le_bytes(raw)
}

fn batch(
    e: &Engine,
    vm: &mut Runtime,
    a: &[Value],
    scene: bool,
    writing: bool,
    width: usize,
) -> R<Option<Value>> {
    let handles = a[1].as_native_int()? as usize;
    let data = a[2].as_native_int()? as usize;
    let count = a[3].as_i32()?;
    if handles == 0 || data == 0 || count <= 0 {
        return Ok(None);
    }
    let count = count as usize;
    let stride = if scene { 8 } else { 16 };
    vm.check_owned_guest_range(handles, count * stride)?;
    vm.check_owned_guest_range(data, count * width)?;
    let sid = stream_of(vm, &deref(vm, &a[0])?)?;
    let animator = stream(e, sid, |s| s.animator)?;
    let (version, table) = bindings(e, animator, |b| {
        (
            b.version,
            if scene {
                b.scene_props.clone()
            } else {
                b.props.clone()
            },
        )
    })?;
    let masked = writing && a[4].as_i32()? != 0;
    for i in 0..count {
        let addr = handles + i * stride;
        let p = data + i * width;
        let slot = vm.read_native(addr, stride)?;
        let word = |n: usize| u32::from_le_bytes(slot[n..n + 4].try_into().unwrap());
        let index = word(4);
        if index == u32::MAX || word(0) == 0 {
            continue;
        }
        if scene {
            if slot[0] == 1
                && let Some(b) = table.get(index as usize).filter(|b| b.reference)
                && let Some(raw) = scene_value(e, vm, b)?
            {
                vm.write_native(p, &raw.to_le_bytes()[..width])?;
            }
            continue;
        }
        if word(12) == 0 {
            continue;
        }
        let mut resolved = word(8);
        if word(0) != version || resolved == u32::MAX {
            let valid = table.get(index as usize).is_some();
            resolved = if valid { index } else { u32::MAX };
            vm.write_native(addr + 8, &resolved.to_le_bytes())?;
            vm.write_native(addr, &(if valid { version } else { 1 }).to_le_bytes())?;
        }
        let Some(b) = table
            .get(resolved as usize)
            .filter(|b| b.reference && word(12) == REF as u32)
        else {
            continue;
        };
        if writing {
            let bytes = vm.read_native(p, width)?;
            write(e, sid, b, unpack(&bytes), masked)?;
        } else {
            let raw = read(e, vm, sid, b)?;
            vm.write_native(p, &raw.to_le_bytes()[..width])?;
        }
    }
    Ok(None)
}

pub(super) fn install(vm: &mut Runtime, e: &Shared) {
    if !profile(vm, e) {
        return;
    }
    let Ok(entity) = e.managed_type(vm, ID) else {
        return;
    };
    let Ok(Some(width @ (4 | 8))) = vm.unmanaged_size(&entity) else {
        return;
    };
    for (owner, name, scene, writing) in [
        (STREAM, "GetEntityIdInternal_Injected", false, false),
        (STREAM, "SetEntityIdInternal_Injected", false, true),
        (SCENE, "GetEntityIdInternal_Injected", true, false),
    ] {
        let entity = entity.clone();
        let e = e.clone();
        vm.bind_named(owner, name, 3, true, move |vm, a| {
            let sid = handle_stream(vm, a)?;
            let b = bound_prop(&e, vm, sid, &a[0], scene)?;
            let reference =
                b.reference && (scene || get_field(vm, &a[0], "bindType")?.as_i32()? == REF);
            if writing {
                if reference {
                    let value = deref(vm, &a[2])?;
                    let bytes = vm.native_value_image(&entity, &value)?;
                    write(&e, sid, &b, unpack(&bytes), false)?;
                }
            } else {
                let raw = if !reference {
                    0
                } else if scene {
                    scene_value(&e, vm, &b)?.unwrap_or(0)
                } else {
                    read(&e, vm, sid, &b)?
                };
                let value = vm.native_value_from_image(&entity, &raw.to_le_bytes()[..width])?;
                put(vm, &a[2], value)?;
            }
            Ok(None)
        });
    }
    for (owner, name, scene, writing) in [
        (BATCH, "ReadStreamEntityIdsInternal", false, false),
        (BATCH, "WriteStreamEntityIdsInternal", false, true),
        (SCENE_BATCH, "ReadSceneEntityIdsInternal", true, false),
    ] {
        let engine = e.clone();
        vm.bind_named(
            owner,
            name,
            if writing { 5 } else { 4 },
            true,
            move |vm, a| batch(&engine, vm, a, scene, writing, width),
        );
    }
    let engine = e.clone();
    vm.bind_named(STREAM, "GetReadMaskInternal", 1, false, move |vm, a| {
        let sid = handle_stream(vm, a)?;
        let b = bound_prop(&engine, vm, sid, &a[0], false)?;
        Ok(crate::native::math::boolean(stream(&engine, sid, |s| {
            if b.reference {
                s.entity_inputs.contains(&b.key())
            } else {
                s.props.contains_key(&b.key())
            }
        })?))
    });
}

#[test]
#[ignore = "original Linux 6000.2–6000.7 Mono modules"]
fn original_animation_entity_channels() -> anyhow::Result<()> {
    use crate::native::{bind, session};
    use crysirror_dotnet::clr::value::ManagedByRef;
    use std::{env, fs, path::PathBuf};
    let dir = PathBuf::from(env::var("UNITY_FRAMEWORK_DIR")?);
    let version = env::var("UNITY_FRAMEWORK_VERSION")?;
    let mut vm = Runtime::with_game_config(Default::default());
    for name in [
        "mscorlib",
        "netstandard",
        "Unity.Scripting",
        "UnityEngine.ManagedKernelModule",
        "UnityEngine.ScriptingModule",
        "UnityEngine.CoreModule",
    ] {
        let p = dir.join(format!("{name}.dll"));
        if p.is_file() {
            vm.load_assembly(&fs::read(p)?)?;
        }
    }
    let asm = vm.load_assembly(&fs::read(dir.join("UnityEngine.AnimationModule.dll"))?)?;
    let e = session::empty_engine_for_target(&version, [64, 64], Some(24));
    bind::install(&mut vm, &e);
    let scene = e.world()?.new_scene("References", "References.unity", 0);
    e.world()?.active_scene = scene;
    let go = bind::core::create_game_object(&e, &mut vm, None, "root", false)?;
    let animator_ty = vm.find_type(asm, "UnityEngine.Animator")?;
    let animator = bind::core::add_component(&e, &mut vm, go, &animator_ty)?;
    let sid = new_stream(&e, animator, 0.125)?;
    let avatar_ty = vm.find_type(asm, "UnityEngine.Avatar")?;
    let avatar = vm.new_object(&avatar_ty)?;
    bind::material::new_asset(&e, &mut vm, avatar, 90, "source", Default::default())?;
    props::set_object(&e, animator, "m_Avatar", &Value::Object(avatar))?;
    let scene_id = instance(&e, &Value::Object(avatar))?;
    assert_ne!(scene_id, 0);
    let transform = e.world()?.transform_of(go)?;
    let animator_value = e.world()?.wrapper(animator)?;
    let transform_value = e.world()?.wrapper(transform)?;
    let args = [
        animator_value,
        transform_value,
        Value::Object(vm.type_object(&animator_ty)?),
        e.string(&mut vm, "m_Avatar")?.unwrap(),
        Value::I32(1),
    ];
    let ext = "UnityEngine.Animations.AnimatorJobExtensions";
    let s = vm
        .invoke_static(asm, ext, "BindStreamProperty", &args)?
        .unwrap();
    let c = vm
        .invoke_static(asm, ext, "BindSceneProperty", &args)?
        .unwrap();
    assert_eq!(get_field(&vm, &s, "bindType")?, Value::I32(REF));
    let src = stream_value(&e, &mut vm, sid)?;
    let slot = |vm: &mut Runtime, name: &str, v: Value| -> R<Value> {
        let ty = vm.find_type(asm, name)?;
        Ok(Value::ByRef(ManagedByRef::Boxed(
            vm.box_value(v, &ty)?.as_object()?,
        )))
    };
    let stream_slot = slot(
        &mut vm,
        "UnityEngine.Animations.AnimationStream",
        src.clone(),
    )?;
    let h = slot(&mut vm, STREAM, s)?;
    let sh = slot(&mut vm, SCENE, c)?;
    let entity = e.managed_type(&mut vm, ID)?;
    let width = vm.unmanaged_size(&entity)?.unwrap();
    let read_id = |vm: &mut Runtime, ty: &str, h: &Value| -> R<u64> {
        let method = vm.find_method(asm, ty, "GetEntityId", 1)?;
        let v = vm.invoke(method, &[h.clone(), src.clone()])?.unwrap();
        Ok(unpack(&vm.native_value_image(&entity, &v)?))
    };
    assert_eq!(read_id(&mut vm, SCENE, &sh)?, scene_id);
    let high = 0xdead_beef_f123_4567_u64.to_le_bytes();
    let sample = vm.native_value_from_image(&entity, &high[..width])?;
    let set = vm.find_method(asm, STREAM, "SetEntityId", 2)?;
    vm.invoke(set, &[h.clone(), src.clone(), sample])?;
    assert_eq!(read_id(&mut vm, STREAM, &h)?, unpack(&high[..width]));
    assert_eq!(read_id(&mut vm, SCENE, &sh)?, scene_id);
    let handles = vm.allocate_domain_storage(32, 16)?;
    let data = vm.allocate_domain_storage(2 * width, 8)?;
    let mut raw = [0u8; 32];
    raw[0..4].copy_from_slice(&99u32.to_le_bytes());
    raw[8..12].copy_from_slice(&u32::MAX.to_le_bytes());
    raw[12..16].copy_from_slice(&REF.to_le_bytes());
    vm.write_native(handles, &raw)?;
    vm.write_native(data, &[0xa5; 16][..width * 2])?;
    let args = [
        stream_slot,
        Value::NativeInt(handles as isize),
        Value::NativeInt(data as isize),
        Value::I32(2),
    ];
    vm.invoke_static(asm, BATCH, "ReadStreamEntityIdsInternal", &args)?;
    assert_eq!(vm.read_native(data, width)?, high[..width]);
    assert_eq!(vm.read_native(data + width, width)?, vec![0xa5; width]);
    assert_eq!(vm.read_native(handles + 8, 4)?, [0; 4]);
    assert_eq!(
        vm.read_native(handles, 4)?,
        bindings(&e, animator, |b| b.version)?.to_le_bytes()
    );
    let mut write_args = args.to_vec();
    write_args.push(Value::I32(1));
    vm.write_native(data, &scene_id.to_le_bytes()[..width])?;
    vm.invoke_static(asm, BATCH, "WriteStreamEntityIdsInternal", &write_args)?;
    assert_eq!(read_id(&mut vm, STREAM, &h)?, scene_id);
    // Next job consumes the previous output. A masked write now preserves it.
    stream(&e, sid, capture_inputs)?;
    vm.write_native(data, &[0; 8][..width])?;
    vm.invoke_static(asm, BATCH, "WriteStreamEntityIdsInternal", &write_args)?;
    assert_eq!(read_id(&mut vm, STREAM, &h)?, scene_id);
    write_args[4] = Value::I32(0);
    vm.invoke_static(asm, BATCH, "WriteStreamEntityIdsInternal", &write_args)?;
    assert_eq!(read_id(&mut vm, STREAM, &h)?, 0);
    vm.write_native(handles, &[1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0])?;
    vm.invoke_static(asm, SCENE_BATCH, "ReadSceneEntityIdsInternal", &args)?;
    assert_eq!(unpack(&vm.read_native(data, width)?), scene_id);
    apply(&e, &mut vm, sid, 1.0)?;
    assert_eq!(read_id(&mut vm, SCENE, &sh)?, 0);
    vm.release_domain_storage(handles)?;
    vm.release_domain_storage(data)?;
    free_stream(&e, sid)?;
    Ok(())
}
