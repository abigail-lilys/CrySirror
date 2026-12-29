// SPDX-License-Identifier: MPL-2.0
//! DirectorModule, 2023.2 Linux. 0x118a890 creates a graph node for
//! DataPlayable<T>. Its payload, unlike ScriptPlayable<T>, has no lifecycle
//! callbacks. The original generic IL sets input count and boxes the value.
use super::*;
use crate::native::bind::playables::add_node;
use std::collections::BTreeMap;
use std::sync::{Mutex, Weak};
const OWNER: &str = "UnityEngine.Playables.PlayableSystems";
const BIND: &str = "UnityEngine.Playables.DataPlayableBindings";

#[derive(Clone)]
pub(super) struct Stages {
    engine: Weak<Engine>,
    index: i32,
    mask: u8,
    module: usize,
}
#[derive(Clone)]
pub(super) struct Registry {
    engine: Weak<Engine>,
    module: usize,
    entries: Arc<Mutex<Vec<(TypeHandle, u8)>>>,
}

impl Registry {
    // 118a3e0 starts at zero. 1183a90 assigns per class, not per stage.
    // 11839c0 copies the stage vector when the output acquires a stream type.
    pub(super) fn stages(&self, ty: TypeHandle, stage: Option<i32>) -> R<Stages> {
        let mut entries = self
            .entries
            .lock()
            .map_err(|_| host("playable type registry"))?;
        let index = entries
            .iter()
            .position(|(key, _)| key == &ty)
            .unwrap_or_else(|| {
                entries.push((ty, 0));
                entries.len() - 1
            });
        if let Some(stage) = stage {
            entries[index].1 |= 1 << stage;
        }
        Ok(Stages {
            engine: self.engine.clone(),
            index: index as i32,
            mask: entries[index].1,
            module: self.module,
        })
    }
}

pub(super) fn install(vm: &mut Runtime, e: &Shared, module: usize) -> Registry {
    vm.bind_named(BIND, "CreateHandleInternal_Injected", 2, true, |vm, a| {
        let graph = checked(vm, &a[0], "PlayableGraph")?;
        let id = {
            let mut t = tables()?;
            if !t.graphs.contains_key(&graph) {
                return Err(invalid("PlayableGraph", false));
            }
            let id = add_node(&mut t, graph)?;
            t.playables.get_mut(&id).unwrap().data_payload = true;
            id
        };
        if let Err(err) = put_handle(vm, &a[1], id) {
            tables()?.remove_nodes(graph, id, false)?;
            return Err(err);
        }
        Ok(boolean(true))
    });
    let registry = Registry {
        engine: Arc::downgrade(e),
        module,
        entries: Default::default(),
    };
    let r = registry.clone();
    vm.bind_named(OWNER, "RegisterStreamStage", 2, true, move |vm, a| {
        let ty = vm
            .type_of_object(&a[0])?
            .ok_or_else(|| host("expected data stream System.Type"))?;
        let stage = a[1].as_i32()?;
        if !(0..7).contains(&stage) {
            return Err(host("unsupported PlayableSystemStage"));
        }
        Ok(Some(Value::I32(r.stages(ty, Some(stage))?.index)))
    });
    registry
}

// 0xd20deb..d21032 evaluates seven stage buckets. 1187ad0 packs native
// HPlayableOutput entries and clears changed only after a handled callback.
// Don't hold the graph mutex across managed dispatch: callbacks may reenter.
pub(in crate::native::bind::playables) fn dispatch(
    e: &Engine,
    vm: &mut Runtime,
    graphs: &[isize],
    range: std::ops::Range<u8>,
) -> R<()> {
    if graphs.is_empty() {
        return Ok(());
    }
    let mut groups = BTreeMap::<(u8, usize, i32), Vec<isize>>::new();
    {
        let t = tables()?;
        for g in graphs {
            let Some(graph) = t.graphs.get(g) else {
                continue;
            };
            for (id, _) in &graph.outputs {
                let Some(s) = t
                    .outputs
                    .get(id)
                    .and_then(|o| o.data.as_ref())
                    .and_then(|d| d.stages.as_ref())
                else {
                    continue;
                };
                if !std::ptr::eq(s.engine.as_ptr(), e) {
                    continue;
                }
                for stage in range.clone() {
                    if s.mask & (1 << stage) != 0 {
                        groups
                            .entry((stage, s.module, s.index))
                            .or_default()
                            .push(*id);
                    }
                }
            }
        }
    }
    for ((stage, module, index), mut ids) in groups {
        {
            let t = tables()?;
            ids.retain(|id| t.outputs.contains_key(id));
        }
        if ids.is_empty() {
            continue;
        }
        let ptr = vm.allocate_domain_storage(ids.len() * 16, 16)?;
        let result = (|| -> R<bool> {
            for (i, id) in ids.iter().enumerate() {
                let mut image = [0u8; 16];
                image[..8].copy_from_slice(&(*id as i64).to_le_bytes());
                image[8..12].copy_from_slice(&1i32.to_le_bytes());
                vm.write_native(ptr + 16 * i, &image)?;
            }
            let handled = vm.invoke_static(
                module,
                OWNER,
                "Internal_CallSystemDelegate",
                &[
                    Value::I32(index),
                    Value::I32(stage as i32),
                    Value::NativeInt(ptr as isize),
                    Value::I32(ids.len() as i32),
                ],
            )?;
            Ok(handled == Some(Value::I32(1)))
        })();
        vm.release_domain_storage(ptr)?;
        if result? {
            let mut t = tables()?;
            for id in ids {
                if let Some(s) = t.outputs.get_mut(&id).and_then(|o| o.data.as_mut()) {
                    s.changed = false;
                }
            }
        }
    }
    Ok(())
}

// dotnet "$CSC" -nologo -nostdlib -target:library -out:"$UNITY_DATA_PLAYABLE_PROBE" \
//   -r:$UNITY_FRAMEWORK_DIR/mscorlib.dll -r:$UNITY_FRAMEWORK_DIR/netstandard.dll \
//   crates/crysirror-unity/tools/DataPlayableProbe.cs
#[test]
#[ignore = "requires Linux Mono 2023.2/6000.x and DataPlayableProbe.dll"]
fn original_data_playable_systems() -> anyhow::Result<()> {
    use crate::native::{bind, session};
    use anyhow::Context;
    use crysirror_dotnet::clr::value::ManagedByRef;
    use std::{env, fs, path::PathBuf};
    let dir = PathBuf::from(env::var("UNITY_FRAMEWORK_DIR")?);
    let ver = env::var("UNITY_FRAMEWORK_VERSION")?;
    let mut vm = Runtime::with_game_config(Default::default());
    for name in [
        "mscorlib",
        "netstandard",
        "System",
        "System.Core",
        "Unity.Scripting",
        "UnityEngine.ManagedKernelModule",
        "UnityEngine.ScriptingModule",
        "UnityEngine.SharedInternalsModule",
        "UnityEngine.CoreModule",
    ] {
        let path = dir.join(format!("{name}.dll"));
        if path.is_file() {
            vm.load_assembly(&fs::read(path)?)?;
        }
    }
    let asm = vm.load_assembly(&fs::read(dir.join("UnityEngine.DirectorModule.dll"))?)?;
    let probe = vm.load_assembly(&fs::read(env::var("UNITY_DATA_PLAYABLE_PROBE")?)?)?;
    let e = session::empty_engine_for_target(&ver, [320, 180], Some(24));
    bind::install(&mut vm, &e);
    let graph_ty = e.managed_type(&vm, GRAPH)?;
    let core = graph_ty.assembly;
    let graph = vm.invoke_static(core, GRAPH, "Create", &[])?.unwrap();
    let g = vm.box_value(graph.clone(), &graph_ty)?.as_object()?;
    let _g = vm.root(g)?;
    let g = Value::ByRef(ManagedByRef::Boxed(g));
    let data = "UnityEngine.Playables.DataPlayable`1";
    let int = vm.builtin("System.Int32");
    let method = |vm: &Runtime, n: &str, k: usize| -> R<_> {
        let mut m = vm.find_method(asm, data, n, k)?;
        m.type_args = vec![int.clone()].into();
        Ok(m)
    };
    let create = method(&vm, "Create", 3)?;
    let node = vm
        .invoke(
            create.clone(),
            &[graph.clone(), Value::I32(-22), Value::I32(3)],
        )
        .context("DataPlayable<int>.Create")?
        .unwrap();
    let mut ty = vm.find_type(asm, data)?;
    ty.generic_args = vec![int.clone()].into();
    let obj = vm.box_value(node, &ty)?.as_object()?;
    let _n = vm.root(obj)?;
    let n = Value::ByRef(ManagedByRef::Boxed(obj));
    let get = method(&vm, "GetPayload", 0)?;
    assert_eq!(vm.invoke(get.clone(), &[n.clone()])?, Some(Value::I32(-22)));
    vm.invoke(method(&vm, "SetPayload", 1)?, &[n.clone(), Value::I32(91)])?;
    vm.collect_garbage()?;
    assert_eq!(vm.invoke(get, &[n.clone()])?, Some(Value::I32(91)));
    let src = vm.invoke(method(&vm, "GetHandle", 0)?, &[n])?.unwrap();
    assert_eq!(tables()?.playables[&handle(&vm, &src)?].inputs.len(), 3);
    let stream = e.managed_type(&vm, "UnityEngine.Playables.PlayableBehaviour")?;
    let stream_obj = Value::Object(vm.type_object(&stream)?);
    for stage in [2, 2, 5] {
        assert_eq!(
            vm.invoke_static(
                asm,
                OWNER,
                "RegisterStreamStage",
                &[stream_obj.clone(), Value::I32(stage)]
            )?,
            Some(Value::I32(0))
        );
    }
    let alt = Value::Object(vm.type_object(&int)?);
    assert_eq!(
        vm.invoke_static(asm, OWNER, "RegisterStreamStage", &[alt, Value::I32(2)])?,
        Some(Value::I32(1))
    );
    let probe_ty = vm.find_type(probe, "DataPlayableProbe")?;
    let probe_obj = vm.new_object(&probe_ty)?;
    let _receiver = vm.root(probe_obj)?;
    let listener = vm.find_method(probe, "DataPlayableProbe", "Listener", 1)?;
    let delegate = vm.find_type(asm, &format!("{OWNER}+PlayableSystemDelegate"))?;
    let delegate = Value::Object(vm.type_object(&delegate)?);
    let observer = vm
        .invoke(listener, &[Value::Object(probe_obj), delegate])
        .context("delegate construction")?
        .unwrap();
    let register = vm.find_method(asm, OWNER, "RegisterSystemPhaseDelegate", 3)?;
    for stage in [2, 2, 5] {
        vm.invoke(
            register.clone(),
            &[stream_obj.clone(), Value::I32(stage), observer.clone()],
        )
        .context("RegisterSystemPhaseDelegate")?;
    }
    let mut output = vm.find_method(asm, TYPE, "Create", 2)?;
    output.method_args = vec![stream].into();
    for name in ["a", "b"] {
        let text = Value::Object(vm.string(name)?);
        vm.invoke(output.clone(), &[graph.clone(), text])?;
    }
    let eval = vm.find_method(core, GRAPH, "Evaluate", 1)?;
    vm.invoke(eval, &[g.clone(), Value::F32(0.25)])
        .context("stage dispatch")?;
    assert_eq!(vm.get_field(probe_obj, "calls")?, Value::I32(2));
    assert_eq!(vm.get_field(probe_obj, "count")?, Value::I32(2));
    vm.invoke(vm.find_method(core, GRAPH, "Play", 0)?, &[g.clone()])?;
    for (phase, system, expected) in [
        ("Update", "DirectorUpdate", 3),
        ("PostLateUpdate", "DirectorLateUpdate", 4),
    ] {
        bind::playerloop::native_step(&e, &mut vm, phase, system)?;
        assert_eq!(vm.get_field(probe_obj, "calls")?, Value::I32(expected));
        assert_eq!(vm.get_field(probe_obj, "count")?, Value::I32(2));
    }
    vm.invoke(vm.find_method(core, GRAPH, "Stop", 0)?, &[g.clone()])?;
    bind::playerloop::native_step(&e, &mut vm, "Update", "DirectorUpdate")?;
    bind::playerloop::native_step(&e, &mut vm, "PostLateUpdate", "DirectorLateUpdate")?;
    assert_eq!(vm.get_field(probe_obj, "calls")?, Value::I32(4));
    vm.invoke(vm.find_method(core, GRAPH, "Destroy", 0)?, &[g])?;
    assert!(
        vm.invoke(create, &[graph, Value::I32(9), Value::I32(1)])
            .is_err()
    );
    Ok(())
}
