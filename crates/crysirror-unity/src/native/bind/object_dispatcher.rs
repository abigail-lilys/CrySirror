// SPDX-License-Identifier: MPL-2.0
//! Player ObjectDispatcher. The managed wrappers own the NativeArray copies.
//! Native callback views last only until Invoke returns.
use crate::native::{
    Engine, R, Shared, host,
    math::bool_arg,
    world::{Kind, World},
};
use crysirror_dotnet::clr::{Runtime, TypeHandle, Value};
use std::collections::{HashMap, HashSet};

const OWNER: &str = "UnityEngine.ObjectDispatcher";
const OBJECT: i32 = -1;
#[derive(Default)]
pub(crate) struct Dispatchers {
    next: isize,
    live: HashMap<isize, System>,
}
struct System {
    history: i32,
    tracks: HashMap<(TypeHandle, i32), Track>,
}
#[derive(Default)]
struct Track {
    mask: i32,
    last: i32,
    // Generations are not reusable Unity instance IDs. Resolve the latter
    // only on emission (or just before retirement).
    seen: HashMap<i32, u64>,
    destroyed: Vec<i32>,
    dirty: HashSet<i32>,
}
impl Dispatchers {
    pub(crate) fn transform(&mut self, tr: i32, global: bool, local: bool, parent: bool) {
        if self.live.is_empty() {
            return;
        }
        for system in self.live.values_mut() {
            for ((_, mode), track) in &mut system.tracks {
                if match mode {
                    0 => global,
                    1 => local,
                    2 => parent,
                    _ => false,
                } {
                    track.dirty.insert(tr);
                }
            }
        }
    }
}

fn scope(w: &World, id: i32) -> R<i32> {
    let asset = match &w.obj(id)?.kind {
        Kind::Asset(a) => a.source.is_some(),
        Kind::Script(s) if s.go.is_none() => w.instance_id(id)? > 0,
        _ => w.go(w.owner(id)?)?.scene == crate::native::loader::ASSET_SCENE,
    };
    Ok(if asset { 2 } else { 1 })
}

pub(crate) fn retire(w: &mut World, id: i32) -> R<()> {
    if w.dispatch.live.is_empty() || !w.objects.contains_key(&id) {
        return Ok(());
    }
    let ty = w.obj(id)?.ty.clone();
    let instance = w.instance_id(id)?;
    let flags = scope(w, id)?;
    for system in w.dispatch.live.values_mut() {
        for ((wanted, mode), track) in &mut system.tracks {
            track.seen.remove(&id);
            track.dirty.remove(&id);
            if *mode == OBJECT && flags & track.mask != 0 && &ty == wanted {
                track.destroyed.push(instance);
            }
        }
    }
    Ok(())
}
pub(crate) fn frame(e: &Engine) -> R<()> {
    if !matches!(e.unity_version.as_str(), "2022.3.62f3" | "2023.2.22f1")
        && !e.unity_version.starts_with("6000.")
    {
        return Ok(());
    }
    let mut w = e.world()?;
    if w.dispatch.live.is_empty() {
        return Ok(());
    }
    let now = e.clock()?.frame;
    for system in w.dispatch.live.values_mut() {
        let history = system.history;
        system.tracks.retain(|(ty,m),t|{
            if *m==OBJECT && now.saturating_sub(t.last)>history {
                e.warn(format!("ObjectDispatcher has not collected changes for {ty:?} for more than {history} frames. Type tracking disabled."));
                return false;
            }
            true
        });
    }
    Ok(())
}

#[derive(Default)]
struct Batch {
    objects: Vec<Value>,
    buffers: [Vec<u8>; 6],
    destroyed: Vec<i32>,
    count: i32,
}
fn floats(target: &mut Vec<u8>, values: impl IntoIterator<Item = f32>) {
    target.extend(values.into_iter().flat_map(f32::to_le_bytes));
}
// EntityId uses the low word of a UInt64 from 6000.5 onwards.
fn push_id(out: &mut Vec<u8>, id: i32, stride: usize) {
    out.extend_from_slice(&(id as u32 as u64).to_le_bytes()[..stride]);
}
fn collect(
    e: &Engine,
    w: &World,
    vm: &mut Runtime,
    key: &(TypeHandle, i32),
    track: &mut Track,
    sort: bool,
    arrays: bool,
) -> R<Batch> {
    let stride = super::entity_ids::stride(e, vm)?;
    if !matches!(stride, 4 | 8) {
        return Err(host("ObjectDispatcher entity id layout"));
    }
    let (ty, mode) = key;
    let mut rows = Vec::new();
    for &id in &w.order {
        let Some(obj) = w.objects.get(&id) else {
            continue;
        };
        let tr = if *mode == OBJECT {
            // EnableTypeTracking compares the actual scripting class with
            // the requested class before ObjectCreated (0xbf2726, 0xb51e36).
            if &obj.ty != ty
                || scope(w, id)? & track.mask == 0
                || track.seen.insert(id, obj.rev) == Some(obj.rev)
            {
                continue;
            }
            None
        } else {
            // TransformChangeDispatch instead resolves a component on each
            // changed GameObject (QueryComponentByType, 0xbf7b6a).
            if !vm.type_assignable(&obj.ty, ty)? {
                continue;
            }
            let Ok(go) = w.owner(id) else { continue };
            if w.go(go)?.scene == crate::native::loader::ASSET_SCENE {
                continue;
            }
            let tr = w.transform_of(go)?;
            if !track.dirty.contains(&tr) {
                continue;
            }
            Some(tr)
        };
        rows.push((w.instance_id(id)?, id, tr));
    }
    if sort {
        rows.sort_unstable_by_key(|r| r.0);
    }
    let mut batch = Batch {
        count: rows.len() as i32,
        ..Default::default()
    };
    for (instance, id, tr) in rows {
        if arrays {
            batch.objects.push(w.wrapper(id)?);
        }
        let b = &mut batch.buffers;
        push_id(&mut b[0], instance, stride);
        if let Some(tr) = tr {
            // 2022.3.62f3 DispatchTransformDataChangesAndClear 0xbf3f4b,
            // transform job 0xbf7b92. Parent is the Transform ID even for
            // Component watchers. Roots use zero. Modes select optional lanes.
            let t = w.tr(tr)?;
            let parent = t.parent.map(|p| w.instance_id(p)).transpose()?.unwrap_or(0);
            push_id(&mut b[1], parent, stride);
            match mode {
                0 => floats(&mut b[2], w.world_matrix(tr)?.to_cols_array()),
                1 => {
                    floats(&mut b[3], w.local_position(tr)?.to_array());
                    floats(&mut b[4], t.rotation.to_array());
                    floats(&mut b[5], t.scale.to_array());
                }
                _ => {}
            }
        }
    }
    if *mode == OBJECT {
        batch.destroyed = std::mem::take(&mut track.destroyed);
        if sort {
            batch.destroyed.sort_unstable();
        }
        for &id in &batch.destroyed {
            push_id(&mut batch.buffers[1], id, stride);
        }
    }
    track.dirty.clear();
    Ok(batch)
}
fn invoke(e: &Engine, vm: &mut Runtime, a: &[Value], name: &str, batch: Batch) -> R<()> {
    let objects = name == "DispatchTypeChangesAndClear";
    let callback = &a[if objects { 2 } else { 3 }];
    if callback.is_null() {
        return Ok(());
    }
    let mut allocated = Vec::new();
    let result = (|| -> R<()> {
        let mut args = Vec::new();
        if objects || name == "DispatchTransformChangesAndClear" {
            let array = if objects && bool_arg(&a[4])? {
                Value::Null
            } else {
                let ty = e.managed_type(
                    vm,
                    if objects {
                        "UnityEngine.Object"
                    } else {
                        "UnityEngine.Component"
                    },
                )?;
                Value::Object(vm.new_array(ty, batch.objects)?)
            };
            args.push(array);
        }
        if name != "DispatchTransformChangesAndClear" {
            for bytes in &batch.buffers[..if objects { 2 } else { 6 }] {
                let ptr = if bytes.is_empty() {
                    0
                } else {
                    let address = vm.allocate_domain_storage(bytes.len(), 16)?;
                    allocated.push(address);
                    vm.write_native(address, bytes)?;
                    address
                };
                args.push(Value::NativeInt(ptr as isize));
            }
            args.push(Value::I32(batch.count));
            if objects {
                args.push(Value::I32(batch.destroyed.len() as i32));
            }
            args.push(a.last().unwrap().clone());
        }
        vm.call_delegate(callback.as_object()?, &args)?;
        Ok(())
    })();
    for p in allocated {
        vm.release_domain_storage(p)?;
    }
    result
}
fn dispatch(e: &Engine, vm: &mut Runtime, name: &str, a: &[Value]) -> R<Option<Value>> {
    let now = e.clock()?.frame;
    let mut w = e.world()?;
    let state = &mut w.dispatch;
    if name == "CreateDispatchSystemHandle" {
        state.next = state
            .next
            .checked_add(1)
            .ok_or_else(|| host("ObjectDispatcher handles exhausted"))?;
        let ptr = state.next;
        // ObjectDispatcher constructors 0xbf051f / 0xb4fd0a. Both
        // setters clamp to a positive count (0xbf2a17 / 0xb52110).
        state.live.insert(
            ptr,
            System {
                history: 64,
                tracks: HashMap::new(),
            },
        );
        return Ok(Some(Value::NativeInt(ptr)));
    }
    let ptr = a[0].as_native_int()?;
    let system = state
        .live
        .get_mut(&ptr)
        .ok_or_else(|| host("Invalid ObjectDispatcher handle"))?;
    match name {
        "DestroyDispatchSystemHandle" => {
            state.live.remove(&ptr);
            return Ok(None);
        }
        "GetMaxDispatchHistoryFramesCount" => return Ok(Some(Value::I32(system.history))),
        "SetMaxDispatchHistoryFramesCount" => {
            system.history = a[1].as_i32()?.max(1);
            return Ok(None);
        }
        _ => {}
    }
    let ty = vm
        .type_of_object(&a[1])?
        .ok_or_else(|| host("ObjectDispatcher expected System.Type"))?;
    let mode = if name.contains("Transform") {
        let mode = a[2].as_i32()?;
        if !(0..=2).contains(&mode) {
            return Err(host("Invalid TransformTrackingType"));
        }
        mode
    } else {
        OBJECT
    };
    let key = (ty, mode);
    if name.starts_with("Enable") {
        let mask = if mode == OBJECT { a[2].as_i32()? } else { 1 };
        // EnableTypeTracking stores the new flags even when already
        // enabled (2022.3 player 0xbf25de), without resetting its cursor.
        system
            .tracks
            .entry(key)
            .and_modify(|t| t.mask = mask)
            .or_insert_with(|| Track {
                mask,
                last: now,
                ..Default::default()
            });
        return Ok(None);
    }
    if name.starts_with("Disable") {
        system.tracks.remove(&key);
        return Ok(None);
    }
    let sort = match name {
        "DispatchTypeChangesAndClear" => bool_arg(&a[3])?,
        "DispatchTransformChangesAndClear" => bool_arg(&a[4])?,
        _ => false,
    };
    let arrays =
        name == "DispatchTransformChangesAndClear" || (mode == OBJECT && !bool_arg(&a[4])?);
    let Some(mut track) = system.tracks.remove(&key) else {
        // DebugStringToFile and return without firing the callback,
        // not a managed exception or an invented empty result.
        e.warn(format!(
            "ObjectDispatcher tracking is not enabled for {key:?}"
        ));
        return Ok(None);
    };
    let batch = collect(e, &w, vm, &key, &mut track, sort, arrays);
    track.last = now;
    w.dispatch
        .live
        .get_mut(&ptr)
        .unwrap()
        .tracks
        .insert(key, track);
    drop(w);
    invoke(e, vm, a, name, batch?)?;
    Ok(None)
}

pub(crate) fn install(vm: &mut Runtime, e: &Shared) {
    if e.build_target != Some(24)
        || !vm.assemblies().any(|(_, m)| {
            m.name == "UnityEngine.CoreModule"
                && match e.unity_version.as_str() {
                    "2022.3.62f3" => {
                        m.module_version_id
                            == [
                                0x22, 0x28, 0xa8, 0xc3, 0xa5, 0x90, 0x81, 0x4e, 0x98, 0xee, 0xe7,
                                0x53, 0x62, 0x86, 0x28, 0x10,
                            ]
                    }
                    v if v == "2023.2.22f1" || v.starts_with("6000.") => {
                        super::props::mono6::verified_linux_core(e, m.module_version_id)
                    }
                    _ => false,
                }
        })
    {
        return;
    }
    for (name, n) in [
        ("CreateDispatchSystemHandle", 0),
        ("DestroyDispatchSystemHandle", 1),
        ("GetMaxDispatchHistoryFramesCount", 1),
        ("SetMaxDispatchHistoryFramesCount", 2),
        ("EnableTypeTracking", 3),
        ("DisableTypeTracking", 2),
        ("EnableTransformTracking", 3),
        ("DisableTransformTracking", 3),
        ("DispatchTypeChangesAndClear", 6),
        ("DispatchTransformDataChangesAndClear", 5),
        ("DispatchTransformChangesAndClear", 5),
    ] {
        super::on(vm, e, OWNER, &[name], n, true, move |e, vm, a| {
            dispatch(e, vm, name, a)
        });
    }
}

#[cfg(test)]
#[test]
#[ignore = "UNITY_FRAMEWORK_DIR and UNITY_FRAMEWORK_VERSION for original Mono player"]
fn original_object_dispatcher() -> anyhow::Result<()> {
    use super::extras::get_field;
    use crate::native::{lifecycle, session};
    use crysirror_dotnet::clr::MethodHandle;
    use glam::Vec3;
    let dir = std::path::PathBuf::from(std::env::var("UNITY_FRAMEWORK_DIR")?);
    let version = std::env::var("UNITY_FRAMEWORK_VERSION")?;
    let mut vm = Runtime::with_game_config(Default::default());
    for module in [
        "UnityEngine.ManagedKernelModule.dll",
        "UnityEngine.ScriptingModule.dll",
    ] {
        if dir.join(module).is_file() {
            vm.load_assembly(&std::fs::read(dir.join(module))?)?;
        }
    }
    let asm = vm.load_assembly(&std::fs::read(dir.join("UnityEngine.CoreModule.dll"))?)?;
    let e = session::empty_engine_for_target(&version, [640, 480], Some(24));
    super::install(&mut vm, &e);
    let owner = vm.find_type(asm, OWNER)?;
    let d = vm.new_object(&owner)?;
    let _root = vm.root(d)?;
    // Relative MethodDef rows distinguish same-arity overloads on these MVIDs.
    let valid = vm.find_method(asm, OWNER, "get_valid", 0)?.token & 0xffffff;
    let base = valid + if version == "2022.3.62f3" { 14 } else { 17 };
    let call = |vm: &mut Runtime, row: u32, args: &[Value]| -> R<Value> {
        let mut a = vec![Value::Object(d)];
        a.extend_from_slice(args);
        Ok(vm
            .invoke(MethodHandle::new(asm, 0x06000000 | row), &a)?
            .unwrap_or(Value::Null))
    };
    let i = Value::I32;
    call(&mut vm, valid + 3, &[])?;
    assert_eq!(call(&mut vm, valid + 1, &[])?, i(64));
    call(&mut vm, valid + 2, &[i(-7)])?;
    assert_eq!(call(&mut vm, valid + 1, &[])?, i(1));
    let scene = e.world()?.new_scene("A", "A", 0);
    e.world()?.active_scene = scene;
    let ty = vm.find_type(asm, "UnityEngine.Transform")?;
    let t = Value::Object(vm.type_object(&ty)?);
    let type_ty = vm.builtin("System.Type");
    let types = Value::Object(vm.new_array(type_ty, vec![t.clone()])?);
    let _types = vm.root(types.as_object()?)?;
    let p = super::core::create_game_object(&e, &mut vm, None, "parent", false)?;
    // RectTransform inherits Transform, but must not enter a Transform
    // object-change subscription, either live or upon destruction.
    let rect = super::core::create_game_object(&e, &mut vm, None, "rect", true)?;
    call(&mut vm, base + 4, &[i(2), types.clone()])?;
    call(&mut vm, base + 4, &[i(1), types.clone()])?;
    for mode in 0..3 {
        call(&mut vm, base + 8, &[i(mode), types.clone()])?;
    }
    let c = super::core::create_game_object(&e, &mut vm, None, "child", false)?;
    let (pt, ct) = {
        let w = e.world()?;
        (w.transform_of(p)?, w.transform_of(c)?)
    };
    let data = call(&mut vm, base, &[t.clone(), i(4), i(1), i(0)])?;
    let stride = if e.since(6000, 5) { 8 } else { 4 };
    let ids = |vm: &mut Runtime, data: &Value, name: &str| -> R<Vec<i32>> {
        let arr = get_field(vm, data, name)?;
        let len = get_field(vm, &arr, "m_Length")?.as_i32()? as usize;
        if len == 0 {
            return Ok(vec![]);
        }
        let ptr = get_field(vm, &arr, "m_Buffer")?.as_native_int()? as usize;
        Ok(vm
            .read_native(ptr, stride * len)?
            .chunks_exact(stride)
            .map(|b| {
                assert!(b[4..].iter().all(|&x| x == 0));
                i32::from_le_bytes(b[..4].try_into().unwrap())
            })
            .collect())
    };
    let mut expect = vec![ct, pt];
    expect.sort();
    assert_eq!(ids(&mut vm, &data, "changedID")?, expect);
    assert_eq!(
        vm.array_values(&get_field(&vm, &data, "changed")?)?,
        expect
            .iter()
            .map(|&id| e.world()?.wrapper(id))
            .collect::<R<Vec<_>>>()?
    );
    let data = call(&mut vm, base, &[t.clone(), i(4), i(0), i(1)])?;
    assert!(ids(&mut vm, &data, "changedID")?.is_empty());
    let rotation = glam::Quat::from_xyzw(0., 0., 1., 0.);
    let scale = Vec3::new(2., 3., 4.);
    {
        let mut w = e.world()?;
        w.set_parent(ct, Some(pt), false)?;
        w.set_local_position(pt, Vec3::X)?;
        w.set_local_position(ct, Vec3::Y)?;
        w.set_local_rotation(ct, rotation)?;
        w.tr_mut(ct)?.scale = scale;
        w.mark_scale_changed(ct);
    }
    let modified = call(&mut vm, base, &[t.clone(), i(4), i(1), i(1)])?;
    assert_eq!(ids(&mut vm, &modified, "changedID")?, expect);
    assert!(get_field(&vm, &modified, "changed")?.is_null());
    let hierarchy = call(&mut vm, base + 2, &[t.clone(), i(2), i(1)])?;
    assert_eq!(vm.array_values(&hierarchy)?, vec![e.world()?.wrapper(ct)?]);
    for mode in 0..2 {
        let data = call(&mut vm, base + 3, &[t.clone(), i(mode), i(4)])?;
        let changed = ids(&mut vm, &data, "transformedID")?;
        let index = changed.iter().position(|&id| id == ct).unwrap();
        assert_eq!(ids(&mut vm, &data, "parentID")?[index], pt);
        let root = changed.iter().position(|&id| id == pt).unwrap();
        assert_eq!(ids(&mut vm, &data, "parentID")?[root], 0);
        let mut check = |field: &str, values: &[f32]| -> R<()> {
            let arr = get_field(&vm, &data, field)?;
            let ptr = get_field(&vm, &arr, "m_Buffer")?.as_native_int()? as usize;
            let stride = std::mem::size_of_val(values);
            let actual = vm
                .read_native(ptr + index * stride, stride)?
                .chunks_exact(4)
                .map(|b| f32::from_le_bytes(b.try_into().unwrap()))
                .collect::<Vec<_>>();
            assert_eq!(actual.as_slice(), values, "{field}");
            Ok(())
        };
        if mode == 0 {
            check(
                "localToWorldMatrices",
                &[
                    -2., 0., 0., 0., 0., -3., 0., 0., 0., 0., 4., 0., 1., 1., 0., 1.,
                ],
            )?;
        } else {
            check("positions", &Vec3::Y.to_array())?;
            check("rotations", &rotation.to_array())?;
            check("scales", &scale.to_array())?;
        }
    }
    e.world()?.set_local_position(pt, Vec3::Z)?;
    let global = call(&mut vm, base + 2, &[t.clone(), i(0), i(1)])?;
    assert_eq!(vm.array_values(&global)?.len(), 2);
    let local = call(&mut vm, base + 2, &[t.clone(), i(1), i(1)])?;
    assert_eq!(vm.array_values(&local)?, vec![e.world()?.wrapper(pt)?]);
    call(&mut vm, base - 1, &[t.clone()])?;
    lifecycle::destroy_now(&e, &mut vm, rect)?;
    lifecycle::destroy_now(&e, &mut vm, c)?;
    let data = call(&mut vm, base, &[t.clone(), i(4), i(1), i(1)])?;
    assert_eq!(ids(&mut vm, &data, "destroyedID")?, [ct]);
    call(&mut vm, base + 7, &[types.clone()])?;
    call(&mut vm, base + 4, &[i(2), types.clone()])?;
    let assets = call(&mut vm, base, &[t.clone(), i(4), i(0), i(1)])?;
    assert!(ids(&mut vm, &assets, "changedID")?.is_empty());
    // A prefab lives in the registry's asset scene, independent of
    // the normal active scene. Exercise the positive asset filter too.
    e.world()?.active_scene = crate::native::loader::ASSET_SCENE;
    let prefab = super::core::create_game_object(&e, &mut vm, None, "prefab", false)?;
    e.world()?.active_scene = scene;
    let asset_id = e.world()?.transform_of(prefab)?;
    let assets = call(&mut vm, base, &[t.clone(), i(4), i(0), i(1)])?;
    assert_eq!(ids(&mut vm, &assets, "changedID")?, [asset_id]);
    // Expiring a type subscription leaves independent transform channels live.
    e.clock.lock().unwrap().frame += 1;
    frame(&e)?;
    assert!(
        e.world()?
            .dispatch
            .live
            .values()
            .any(|s| s.tracks.contains_key(&(ty.clone(), OBJECT)))
    );
    e.clock.lock().unwrap().frame += 1;
    frame(&e)?;
    assert!(
        e.world()?
            .dispatch
            .live
            .values()
            .all(|s| s.tracks.len() == 3 && !s.tracks.contains_key(&(ty.clone(), OBJECT)))
    );
    call(&mut vm, base - 1, &[t.clone()])?;
    assert!(
        e.log
            .lock()
            .unwrap()
            .iter()
            .any(|line| line.contains("tracking is not enabled"))
    );
    for mode in 0..3 {
        call(&mut vm, base + 9, &[i(mode), types.clone()])?;
    }
    assert!(
        e.world()?
            .dispatch
            .live
            .values()
            .all(|s| s.tracks.is_empty())
    );
    call(&mut vm, valid + 5, &[])?;
    assert_eq!(call(&mut vm, valid, &[])?, i(0));
    assert!(e.world()?.dispatch.live.is_empty());
    Ok(())
}
