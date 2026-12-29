// SPDX-License-Identifier: MPL-2.0
//! DirectorModule's DataPlayableOutput. Keep the managed generic checks
//! and Release/Bind ordering in the original assembly.
use super::super::Tables;
use super::*;
use crate::native::bind::{extras::get_field, managed_utf16};
use crysirror_dotnet::clr::Error;
use std::collections::HashSet;

#[path = "data_systems.rs"]
pub(in crate::native::bind::playables) mod systems;

pub(super) const TYPE: &str = "UnityEngine.Playables.DataPlayableOutput";
const EXT: &str = "UnityEngine.Playables.DataPlayableOutputExtensions";

#[derive(Default)]
pub(super) struct State {
    stages: Option<systems::Stages>,
    ty: Option<Arc<RootedObject>>,
    stream: Option<Arc<RootedObject>>,
    player: Option<i32>,
    pending: bool,
    prepared_source: isize,
    changed: bool,
    edges: Vec<(isize, usize, isize, usize)>,
}

// 2023.2.22f1 Linux 0xd276e0/0xd27760 distinguish null and stale handles.
fn invalid(kind: &str, null: bool) -> Error {
    Error::Managed {
        type_name: if null {
            "System.NullReferenceException"
        } else {
            "System.ArgumentException"
        }
        .into(),
        message: if null {
            format!("The {kind} is null.")
        } else {
            format!("The {kind} is invalid. It has either been Disposed or was never created.")
        },
        stack_trace: Vec::new(),
    }
}

fn checked(vm: &Runtime, v: &Value, kind: &str) -> R<isize> {
    let h = handle(vm, v)?;
    let version = get_field(vm, v, "m_Version")?.as_i32()?;
    if h == 0 || version != 1 {
        return Err(invalid(kind, h == 0 && version == 0));
    }
    Ok(h)
}

fn access<T>(vm: &Runtime, v: &Value, f: impl FnOnce(&mut State) -> T) -> R<T> {
    let h = checked(vm, v, "PlayableOutput")?;
    let mut t = tables()?;
    let data = t
        .outputs
        .get_mut(&h)
        .and_then(|o| o.data.as_mut())
        .ok_or_else(|| invalid("PlayableOutput", false))?;
    Ok(f(data))
}

// 0xd1d690 checks duplicate source+port; 0xd1d80d leaves the port
// alone when assigning the same source twice. +0x58 is pending, +0x100
// is published at FireConnectionHashChanged, not when SetSource returns.
pub(super) fn set_source(t: &mut Tables, out: isize, src: isize, port: i32) -> R<()> {
    let output = &t.outputs[&out];
    if src != 0 {
        let node = t
            .playables
            .get(&src)
            .ok_or_else(|| super::super::kinds::invalid(src))?;
        if node.graph != output.graph {
            return Err(host("foreign data output source"));
        }
        if t.outputs
            .iter()
            .any(|(&id, o)| id != out && o.source == src && o.source_port == port)
        {
            return Ok(());
        }
    }
    if src != output.source {
        let o = t.outputs.get_mut(&out).unwrap();
        o.source = src;
        o.source_port = port;
        if let Some(state) = o.data.as_mut() {
            state.pending = true;
        }
    }
    Ok(())
}

// 0xd20deb (Evaluate), 0xd2161b / 0xd217ac (prepare frames).
// Compare reachable connections including ports but not weights. Keep
// traversal bounded by the number of nodes even for cyclic script graphs.
pub(in crate::native::bind::playables) fn prepare(t: &mut Tables, g: isize) {
    let Some(graph) = t.graphs.get(&g) else {
        return;
    };
    for (id, _) in &graph.outputs {
        let Some(out) = t.outputs.get_mut(id) else {
            continue;
        };
        let Some(state) = out.data.as_mut() else {
            continue;
        };
        let mut edges = Vec::new();
        let mut seen = HashSet::new();
        let mut todo = vec![out.source];
        while let Some(node) = todo.pop() {
            if !seen.insert(node) {
                continue;
            }
            let Some(item) = t.playables.get(&node) else {
                continue;
            };
            for (index, &(src, _)) in item.inputs.iter().enumerate() {
                if src != 0 {
                    edges.push((
                        node,
                        index,
                        src,
                        t.ports.get(&(node, index)).copied().unwrap_or(0),
                    ));
                    todo.push(src);
                }
            }
        }
        // 0xd1d890 also clears a destroyed source through the same setter.
        // remove_nodes has already detached it from our graph table.
        state.changed |= std::mem::take(&mut state.pending)
            || state.prepared_source != out.source
            || state.edges != edges;
        state.prepared_source = out.source;
        state.edges = edges;
    }
}

pub(super) fn install(vm: &mut Runtime, e: &Shared) {
    let Ok(ty) = e.managed_type(vm, TYPE) else {
        return;
    };
    let Ok(span) = e.managed_type(vm, managed_utf16::SPAN) else {
        return;
    };
    let Ok(callback) = vm.find_method(ty.assembly, TYPE, "Internal_CallOnPlayerChanged", 3) else {
        return;
    };
    let registry = systems::install(vm, e, ty.assembly);
    vm.bind_named(
        EXT,
        "InternalCreateDataOutput_Injected",
        4,
        true,
        move |vm, a| {
            let graph = checked(vm, &a[0], "PlayableGraph")?;
            let name = managed_utf16::read(vm, &a[1], &span, usize::MAX)?.unwrap_or_default();
            let stream_ty = vm.type_of_object(&a[2])?.ok_or_else(|| host("expected data stream System.Type"))?;
            let ty = root(vm, &a[2])?;
            let id = create(graph, name, OutputKind::Data)?
                .ok_or_else(|| invalid("PlayableGraph", false))?;
            tables()?
                .outputs
                .get_mut(&id)
                .ok_or_else(|| invalid("PlayableOutput", false))?
                .data = Some(Box::new(State {
                ty,
                stages: Some(registry.stages(stream_ty, None)?),
                ..Default::default()
            }));
            if let Err(err) = put_handle(vm, &a[3], id) {
                destroy(graph, id)?;
                return Err(err);
            }
            Ok(boolean(true))
        },
    );
    vm.bind_named(TYPE, "InternalGetType", 1, true, |vm, a| {
        Ok(Some(access(vm, &a[0], |s| rooted(&s.ty))?))
    });
    // 0x1183960 replaces a strong scripting GC handle. The original
    // SetDataStream<T> performs IsAssignableFrom before boxing its operand.
    vm.bind_named(TYPE, "InternalSetStream", 2, true, |vm, a| {
        let stream = root(vm, &a[1])?;
        access(vm, &a[0], |s| s.stream = stream)?;
        Ok(None)
    });
    vm.bind_named(TYPE, "InternalGetStream", 1, true, |vm, a| {
        Ok(Some(access(vm, &a[0], |s| rooted(&s.stream))?))
    });
    vm.bind_named(TYPE, "InternalGetConnectionChanged", 1, true, |vm, a| {
        Ok(boolean(access(vm, &a[0], |s| s.changed)?))
    });
    vm.bind_named(TYPE, "InternalClearConnectionChanged", 1, true, |vm, a| {
        access(vm, &a[0], |s| s.changed = false)?;
        Ok(None)
    });
    let engine = e.clone();
    vm.bind_named(TYPE, "InternalGetPlayer_Injected", 1, true, move |vm, a| {
        let id = access(vm, &a[0], |s| s.player)?;
        let mut world = engine.world()?;
        let ptr = match id {
            Some(id) if world.obj(id).is_ok() => world.marshal_handle(vm, id)?,
            _ => 0,
        };
        Ok(Some(Value::NativeInt(ptr)))
    });
    let engine = e.clone();
    vm.bind_named(TYPE, "InternalSetPlayer_Injected", 2, true, move |vm, a| {
        let id =
            i32::try_from(a[1].as_native_int()?).map_err(|_| crate::native::world::destroyed())?;
        let new = (id != 0).then_some(id);
        let current = if new.is_some() {
            engine.world()?.wrapper(id)?
        } else {
            Value::Null
        };
        let previous = access(vm, &a[0], |s| std::mem::replace(&mut s.player, new))?;
        // 0x1183dd0 stores the new PPtr before invoking 0x118aa90.
        // Release and Bind are allowed to reenter output accessors.
        if previous != new {
            let old = engine.world()?.wrapper_opt(previous);
            let h = crate::native::math::deref(vm, &a[0])?;
            vm.invoke(callback.clone(), &[h, old, current])?;
        }
        Ok(None)
    });
}

#[test]
#[ignore = "requires original UnityEngine.DirectorModule and CoreModule"]
fn original_data_playable_output() -> anyhow::Result<()> {
    use crate::native::{bind, session};
    use anyhow::Context;
    use crysirror_dotnet::clr::{runtime::MethodKey, value::ManagedByRef};
    use std::sync::Mutex;
    let dir = std::path::PathBuf::from(std::env::var("UNITY_FRAMEWORK_DIR")?);
    let version = std::env::var("UNITY_FRAMEWORK_VERSION")?;
    let mut vm = Runtime::with_game_config(Default::default());
    for name in [
        "mscorlib",
        "netstandard",
        "UnityEngine.SharedInternalsModule",
        "UnityEngine.ManagedKernelModule",
        "UnityEngine.ScriptingModule",
        "Unity.Scripting",
        "UnityEngine.CoreModule",
        "UnityEngine.DirectorModule",
    ] {
        let path = dir.join(format!("{name}.dll"));
        if path.is_file() {
            vm.load_assembly(&std::fs::read(path)?)?;
        }
    }
    let e = session::empty_engine_for_target(&version, [320, 180], Some(24));
    bind::install(&mut vm, &e);
    let graph_ty = e.managed_type(&vm, GRAPH)?;
    let core = graph_ty.assembly;
    let output_ty = e.managed_type(&vm, TYPE)?;
    let dir = output_ty.assembly;
    let graph = vm.invoke_static(core, GRAPH, "Create", &[])?.unwrap();
    let box_graph = vm.box_value(graph.clone(), &graph_ty)?.as_object()?;
    let _root_graph = vm.root(box_graph)?;
    let g = Value::ByRef(ManagedByRef::Boxed(box_graph));
    let graph_id = handle(&vm, &g)?;
    let stream_ty = e.managed_type(&vm, "UnityEngine.Playables.PlayableBehaviour")?;
    let mut create = vm.find_method(dir, TYPE, "Create", 2)?;
    create.method_args = vec![stream_ty.clone()].into();
    let name = Value::Object(vm.string("動作 🎬")?);
    let record = vm.invoke(create.clone(), &[graph.clone(), name])?.unwrap();
    let boxed = vm.box_value(record, &output_ty)?.as_object()?;
    let _root_record = vm.root(boxed)?;
    let record = Value::ByRef(ManagedByRef::Boxed(boxed));
    let single = std::slice::from_ref(&record);
    let output = vm
        .invoke(vm.find_method(dir, TYPE, "GetHandle", 0)?, single)?
        .unwrap();
    let output_id = handle(&vm, &output)?;
    assert_eq!(
        tables()?.graphs[&graph_id].outputs,
        vec![(output_id, "動作 🎬".to_string())]
    );
    let count = vm.find_method(core, GRAPH, "GetOutputCountByTypeInternal", 1)?;
    let data_type = Value::Object(vm.type_object(&output_ty)?);
    assert_eq!(
        vm.invoke(count, &[g.clone(), data_type])?,
        Some(Value::I32(1))
    );
    let actual = vm
        .invoke(vm.find_method(dir, TYPE, "GetStreamType", 0)?, single)?
        .unwrap();
    assert_eq!(vm.type_of_object(&actual)?, Some(stream_ty.clone()));
    let mut get = vm.find_method(dir, TYPE, "GetDataStream", 0)?;
    get.method_args = vec![stream_ty.clone()].into();
    let mut set = vm.find_method(dir, TYPE, "SetDataStream", 1)?;
    set.method_args = vec![stream_ty.clone()].into();
    assert_eq!(
        vm.invoke(get.clone(), single)
            .context("DataPlayableOutput.GetDataStream")?,
        Some(Value::Null)
    );
    let stream = Value::Object(vm.new_object(&stream_ty)?);
    vm.invoke(set.clone(), &[record.clone(), stream.clone()])?;
    let int = vm.builtin("System.Int32");
    let mut wrong = set.clone();
    wrong.method_args = vec![int].into();
    let err = vm
        .invoke(wrong, &[record.clone(), Value::I32(7)])
        .unwrap_err();
    assert!(
        matches!(&err,Error::Managed{type_name,..} if type_name=="System.ArgumentException"),
        "{err:?}"
    );
    // Keep the runtime's type cache and static fields in the root set.
    vm.collect_garbage()?;
    assert!(vm.heap.is_live(stream.as_object()?));
    assert_eq!(
        vm.invoke(get.clone(), single)
            .context("DataPlayableOutput.GetDataStream")?,
        Some(stream.clone())
    );
    let ty = vm.find_type(core, OUTPUT)?;
    let boxed = vm.box_value(output.clone(), &ty)?.as_object()?;
    let _root_handle = vm.root(boxed)?;
    let out = Value::ByRef(ManagedByRef::Boxed(boxed));
    let src = vm
        .invoke(
            vm.find_method(core, GRAPH, "CreatePlayableHandle", 0)?,
            std::slice::from_ref(&g),
        )?
        .unwrap();
    let connect = vm.find_method(core, OUTPUT, "SetSourcePlayable", 2)?;
    let changed = vm.find_method(dir, TYPE, "GetConnectionChanged", 0)?;
    let evaluate = vm.find_method(core, GRAPH, "Evaluate", 1)?;
    let args = [out.clone(), src.clone(), Value::I32(0)];
    vm.invoke(connect.clone(), &args)
        .context("SetSourcePlayable")?;
    assert_eq!(vm.invoke(changed.clone(), single)?, Some(Value::I32(0)));
    vm.invoke(evaluate.clone(), &[g.clone(), Value::F32(0.)])
        .context("Evaluate")?;
    assert_eq!(vm.invoke(changed.clone(), single)?, Some(Value::I32(1)));
    vm.invoke(
        vm.find_method(dir, TYPE, "ClearConnectionChanged", 0)?,
        single,
    )?;
    vm.invoke(connect, &args)?;
    vm.invoke(evaluate.clone(), &[g.clone(), Value::F32(0.)])
        .context("Evaluate")?;
    assert_eq!(vm.invoke(changed.clone(), single)?, Some(Value::I32(0)));
    vm.invoke(
        vm.find_method(core, GRAPH, "DestroyPlayableInternal", 1)?,
        &[g.clone(), src],
    )?;
    assert_eq!(vm.invoke(changed.clone(), single)?, Some(Value::I32(0)));
    vm.invoke(evaluate, &[g.clone(), Value::F32(0.)])?;
    assert_eq!(vm.invoke(changed, single)?, Some(Value::I32(1)));
    let scene = e.world()?.new_scene("Playables", "Playables.unity", 0);
    e.world()?.active_scene = scene;
    let id = bind::core::create_game_object(&e, &mut vm, None, "player", false)?;
    let player = e.world()?.wrapper(id)?;
    let assign = vm.find_method(dir, TYPE, "InternalSetPlayer", 2)?;
    let read = vm.find_method(dir, TYPE, "InternalGetPlayer", 1)?;
    // Run the original notification first. Object does not implement the
    // internal IDataPlayer interface, so the managed isinst branches skip it.
    vm.invoke(assign.clone(), &[out.clone(), player.clone()])
        .context("InternalSetPlayer")?;
    assert_eq!(
        vm.invoke(read, std::slice::from_ref(&out))
            .context("InternalGetPlayer")?,
        Some(player.clone())
    );
    // Observe actual event arguments and re-enter the table inside dispatch.
    let seen = Arc::new(Mutex::new(Vec::new()));
    let events = seen.clone();
    vm.bind(
        MethodKey::new(
            TYPE,
            "Internal_CallOnPlayerChanged",
            &[OUTPUT, "System.Object", "System.Object"],
            true,
        ),
        move |vm, a| {
            let id = access(vm, &a[0], |s| s.player)?;
            events
                .lock()
                .unwrap()
                .push((a[1].clone(), a[2].clone(), id));
            Ok(None)
        },
    );
    for target in [player.clone(), Value::Null, Value::Null, player.clone()] {
        vm.invoke(assign.clone(), &[out.clone(), target])?;
    }
    assert_eq!(
        *seen.lock().unwrap(),
        vec![
            (player.clone(), Value::Null, None),
            (Value::Null, player, Some(id))
        ]
    );
    vm.invoke(
        vm.find_method(core, GRAPH, "DestroyOutputInternal", 1)?,
        &[g.clone(), output],
    )?;
    let err = vm.invoke(get, single).unwrap_err();
    assert!(
        matches!(&err,Error::Managed{type_name,..} if type_name=="System.ArgumentException"),
        "{err:?}"
    );
    vm.invoke(vm.find_method(core, GRAPH, "Destroy", 0)?, &[g])?;
    assert!(vm.invoke(create, &[graph, Value::Null]).is_err());
    Ok(())
}
