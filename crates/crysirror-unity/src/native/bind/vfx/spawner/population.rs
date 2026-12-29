// SPDX-License-Identifier: MPL-2.0
//! CPU spawner -> non-killing particle capacity accounting. Unity 2019.1.15f1
//! Win64 RVA 280bb0 sums only particle systems. For flags & 5 Unity uses GPU
//! readback (kill / GPU event), which cannot be inferred from CPU births.
//! 2022.3.62f3 Linux VFXSpawnerSystem::Update (149fa84) retains the fraction;
//! VFXParticleSystem (1493db4,1494020) truncates and saturates per input.
use super::*;
use crate::native::{
    bind::{camera as view_camera, culling},
    world::Kind,
};
use glam::Vec3;
pub(super) mod standalone;

pub(super) struct Particle {
    pub(super) index: usize,
    pub(super) capacity: u32,
    pub(super) sources: Vec<usize>,
    pub(super) gpu_count: bool,
    bounds: Option<(i64, i64)>,
    readback: bool,
    per_camera: bool,
    padding: Option<i64>,
    name: Option<String>,
}
pub(super) fn binding(sys: &Fields, group: &str, key: &str) -> Option<i64> {
    records(sys, group)
        .find(|r| r.string("nameId") == Some(key))?
        .int("index")
}
pub(super) fn compile(systems: &[Field]) -> R<Vec<Particle>> {
    let mut outputs = HashMap::new();
    for (i, s) in systems.iter().enumerate() {
        let Field::Struct(sys) = s else {
            return Err(host("VFX system descriptor"));
        };
        if sys.int("type") != Some(0) {
            continue;
        }
        // 2022.3 Linux 149eb4c appends each matching CPU output slot.
        for row in records(sys, "buffers").filter(|r| r.string("nameId") == Some("spawner_output"))
        {
            let slot = row
                .int("index")
                .filter(|&v| v >= 0)
                .ok_or_else(|| host("invalid VFX spawner output slot"))?;
            if outputs.insert(slot, i).is_some() {
                return Err(host("ambiguous VFX spawner output slot"));
            }
        }
    }
    let mut particles = vec![];
    for (index, s) in systems.iter().enumerate() {
        let Field::Struct(sys) = s else {
            return Err(host("invalid VFX descriptor"));
        };
        if sys.int("type") != Some(1) {
            continue;
        }
        // Kill and GPU-event systems still run CPU spawners and bounds updates.
        // Their current population is only observable from a GPU counter.
        let flags = sys.int("flags").unwrap_or_default();
        let capacity = sys
            .int("capacity")
            .and_then(|n| u32::try_from(n).ok())
            .ok_or_else(|| host("invalid VFX particle capacity"))?;
        let mut sources = vec![];
        for row in records(sys, "buffers").filter(|r| r.string("nameId") == Some("spawner_input")) {
            let source = row
                .int("index")
                .and_then(|slot| outputs.get(&slot))
                .ok_or_else(|| host("unresolved VFX particle spawner input"))?;
            sources.push(*source);
        }
        if sources.is_empty() && flags & 4 == 0 {
            return Err(host("unsupported VFX particle source"));
        }
        let bounds =
            binding(sys, "values", "bounds_center").zip(binding(sys, "values", "bounds_size"));
        particles.push(Particle {
            index,
            capacity,
            sources,
            gpu_count: flags & 5 != 0,
            bounds,
            readback: sys.int("flags").unwrap_or_default() & 0x10 != 0,
            per_camera: records(sys,"tasks").any(|t|matches!(t.int("type"),Some(0x30000002 | 0x30000003))),
            padding: binding(sys, "values", "boundsPadding").filter(|&v| v >= 0),
            name: sys.string("name").map(str::to_owned),
        });
    }
    Ok(particles)
}

// 2022.3 Linux 1495cef resolves the system value "boundsPadding".
// 149411e copies its expression into the per-instance slot during Update.
// Do not read the live property sheet in a getter between simulation ticks.
impl Particle {
    pub(super) fn sample_padding(
        &self,
        e: &Engine,
        vm: &mut Runtime,
        id: i32,
        instance: &mut Instance,
    ) -> R<()> {
        if let Some(index) = self.padding {
            let (value, _) = expression_at(e, vm, instance.asset, id, index, "m_Vector3f")?;
            let v = props::floats(Some(&value), 3)
                .filter(|v| v.len() == 3)
                .ok_or_else(|| host("VFX bounds padding vector"))?;
            instance.padding.insert(self.index, [v[0], v[1], v[2]]);
        }
        Ok(())
    }
}

// 2019.1.15f1 RVA 272cc0 dispatches camera work independently of
// simulation. Only manual local bounds are handled here, not GPU-generated
// bounds or draw shaders. Do not mark every emitter as visible on submission.
fn process(e: &Engine, vm: &mut Runtime, cam: i32) -> R<()> {
    let view = view_camera::view(e, cam)?;
    let planes = culling::frustum_planes(props::with_fields(e, cam, |f, _| {
        view_camera::culling(f, &view)
    })?);
    let mask = props::with_fields(e, cam, |f, _| match f.get("m_CullingMask") {
        Some(Field::Struct(s)) => s.int("m_Bits").unwrap_or(-1),
        n => props::num(n).map_or(-1, |v| v as i64),
    })?;
    let ids = e.world()?.component_ids(CLASS).to_vec();
    for id in ids {
        let (rid, model, enabled) = {
            let w = e.world()?;
            let go = w.owner(id)?;
            let obj = w.go(go)?;
            let Some(rid) = obj
                .components
                .iter()
                .copied()
                .find(|&k| w.obj(k).is_ok_and(|o| o.class == 73398921))
            else {
                continue;
            };
            let enabled = w.active_in_hierarchy(go)
                && (0..32).contains(&obj.layer)
                && mask & (1i64 << obj.layer) != 0
                && [id, rid].into_iter().all(|k| {
                    w.obj(k)
                        .is_ok_and(|o| matches!(&o.kind,Kind::Component(c) if c.enabled))
                });
            (rid, w.world_matrix(w.transform_of(go)?)?, enabled)
        };
        let Some(asset) = props::object_id(e, vm, id, "m_Asset")? else {
            continue;
        };
        let boxes = {
            let m = manager(e)?;
            let Some(g) = m
                .instances
                .get(&id)
                .filter(|i| i.asset == asset)
                .and_then(|i| i.graph.as_ref())
            else {
                continue;
            };
            g.particles
                .iter()
                .filter_map(|p| p.bounds)
                .collect::<Vec<_>>()
        };
        if boxes.is_empty() {
            continue;
        }
        let mut vector = |index| -> R<Vec3> {
            let (value, _) = expression_at(e, vm, asset, id, index, "m_Vector3f")?;
            let v = props::floats(Some(&value), 3)
                .filter(|v| v.len() == 3)
                .ok_or_else(|| host("VFX manual bounds vector"))?;
            Ok(Vec3::new(v[0], v[1], v[2]))
        };
        let mut visible = false;
        if enabled {
            for (center, size) in boxes {
                let c = model.transform_point3(vector(center)?);
                let h = vector(size)?.abs() * 0.5;
                let radius = model.x_axis.truncate().abs() * h.x
                    + model.y_axis.truncate().abs() * h.y
                    + model.z_axis.truncate().abs() * h.z;
                if planes
                    .iter()
                    .all(|p| p.truncate().dot(c) + p.w + p.truncate().abs().dot(radius) >= 0.)
                {
                    visible = true;
                    break;
                }
            }
        }
        if visible {
            e.gfx()?.visible_world.insert(rid);
        } else {
            e.gfx()?.visible_world.remove(&rid);
        }
    }
    Ok(())
}

fn live_count(instance: &Instance) -> R<u32> {
    if instance.graph.as_ref().is_some_and(|g| g.particles.iter().any(|p| p.gpu_count)) {
        return Err(host("VFX live count requires GPU kill/event readback"));
    }
    Ok(instance.counts.values().copied().fold(0u32, u32::wrapping_add))
}

pub(in crate::native::bind::vfx) fn install(vm: &mut Runtime, e: &Shared) {
    standalone::install(vm,e);
    on(
        vm,
        e,
        owner!(e, "VisualEffect"),
        &["get_aliveParticleCount"],
        0,
        false,
        |e, vm, a| {
            let id = e.world()?.id(&a[0])?;
            let asset = props::object_id(e, vm, id, "m_Asset")?;
            let m = manager(e)?;
            let count = m
                .instances
                .get(&id)
                .filter(|i| Some(i.asset) == asset)
                .map_or(Ok(0), live_count)?;
            Ok(Some(Value::I32(count as i32)))
        },
    );
    // First matching particle name. 2021.3 Linux 1466fc0,1480fd0 and
    // 2022.3 14c7e10 return Vector3f::zero on a miss (relocations
    // 209a208 -> 3103a4 / 1f49e18 -> 1fd83ec).
    // 6000.7 Linux 190c490 still selects the first matching system,
    // then its instance slot in the shared batch, not the asset default.
    if e.since(2021, 3) {
        let method = if e.since(2022, 1) {
            "GetCurrentBoundsPadding_Injected"
        } else {
            "GetCurrentPadding_Injected"
        };
        on(
            vm,
            e,
            owner!(e, "VisualEffect"),
            &[method],
            2,
            false,
            |e, vm, a| {
                let id = e.world()?.id(&a[0])?;
                let asset = props::object_id(e, vm, id, "m_Asset")?;
                let name = e
                    .gfx()?
                    .registered_property_name(a[1].as_i32()?)
                    .map(str::to_owned);
                let current = {
                    let state = manager(e)?;
                    state
                        .instances
                        .get(&id)
                        .filter(|i| Some(i.asset) == asset)
                        .and_then(|i| {
                            let name = name.as_deref()?;
                            let p = i
                                .graph
                                .as_ref()?
                                .particles
                                .iter()
                                .find(|p| p.name.as_deref() == Some(name))?;
                            i.padding.get(&p.index).copied()
                        })
                        .unwrap_or_default()
                };
                e.layouts
                    .write(vm, "UnityEngine.Vector3", &a[2], &current)?;
                Ok(None)
            },
        );
    }
    // 2022.3.62f3 Linux 14c61e0 and 2023.2.22f1 Linux 144fa00:
    // DestroyData(true,true), CreateData(), InitData(componentSheet,true),
    // UpdateRenderer(). Invalidate old visibility until the next cull.
    // 6000.7 Linux 1905f70 tears down the old data, creates and
    // initializes it again. Re-associate the slot with the rebuilt graph.
    if e.since(2022, 3) {
        on(
            vm,
            e,
            owner!(e, "VisualEffect"),
            &["RecreateData"],
            0,
            false,
            |e, vm, a| {
                let (id, renderer) = {
                    let w = e.world()?;
                    let id = w.id(&a[0])?;
                    let go = w.owner(id)?;
                    (
                        id,
                        w.go(go)?
                            .components
                            .iter()
                            .copied()
                            .find(|&k| w.obj(k).is_ok_and(|o| o.class == 73398921)),
                    )
                };
                let asset = props::object_id(e, vm, id, "m_Asset")?;
                {
                    let mut state = manager(e)?;
                    if state.active.contains(&id) {
                        return Err(host("reentrant VFX RecreateData during callback"));
                    }
                    state.instances.remove(&id);
                }
                batches::refresh(e,vm,Some(id))?;
                if let Some(renderer) = renderer {
                    e.gfx()?.visible_world.remove(&renderer);
                }
                if let Some(asset) = asset {
                    let compiled = graph(e, asset)?;
                    manager(e)?.instances.insert(
                        id,
                        Instance {
                            asset,
                            graph: Some(compiled),
                            ..Instance::default()
                        },
                    );
                }
                Ok(None)
            },
        );
    }
    if experimental(&e.unity_version) {
        on(
            vm,
            e,
            owner!(e, "VFXManager"),
            &["ProcessCamera"],
            1,
            true,
            |e, vm, a| {
                let cam = e.world()?.id(&a[0])?;
                process(e, vm, cam)?;
                Ok(None)
            },
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::native::{bind, session};

    #[test]
    fn spawner_routes_all_output_slots_independent_of_descriptor_order() {
        fn links(kind: i64, name: &str, slots: &[i64]) -> Field {
            let mut row = Fields::default();
            props::set_field(&mut row, "type", Field::Int(kind));
            props::set_field(&mut row, "capacity", Field::Int(8));
            props::set_field(
                &mut row,
                "buffers",
                Field::Array(
                    slots
                        .iter()
                        .map(|&slot| {
                            Field::Struct(Fields(vec![
                                ("nameId".into(), Field::String(name.into())),
                                ("index".into(), Field::Int(slot)),
                            ]))
                        })
                        .collect(),
                ),
            );
            Field::Struct(row)
        }
        let input = links(1, "spawner_input", &[9, 14]);
        let a = links(0, "spawner_output", &[2, 14]);
        let b = links(0, "spawner_output", &[9]);
        assert!(compile(&[input.clone(), a.clone()]).is_err());
        assert!(compile(&[a.clone(), a.clone()]).is_err());
        let graph = compile(&[input, a, b]).unwrap();
        assert_eq!(graph.len(), 1);
        assert_eq!(graph[0].sources, [2, 1]);
    }

    #[test]
    fn gpu_population_keeps_cpu_events_and_rejects_unavailable_readback() {
        let system = |kind, flags, name: &str| {
            Field::Struct(Fields(vec![
                ("type".into(), Field::Int(kind)),
                ("flags".into(), Field::Int(flags)),
                ("capacity".into(), Field::Int(7)),
                ("buffers".into(), Field::Array(vec![Field::Struct(Fields(vec![
                    ("nameId".into(), Field::String(name.into())),
                    ("index".into(), Field::Int(3)),
                ]))])),
            ]))
        };
        let particles = compile(&[
            system(0, 0, "spawner_output"),
            system(1, 1, "spawner_input"),
            system(1, 4, "eventList"),
            system(1, 0, "spawner_input"),
        ]).unwrap();
        assert!(compile(&[system(1, 1, "spawner_input")]).is_err());
        let mut graph = Graph {
            file: None,
            initial: "Start".into(),
            events: HashMap::from([
                ("Start".into(), (vec![0], vec![])),
                ("End".into(), (vec![], vec![0])),
            ]),
            particles,
            systems: vec![vec![], vec![], vec![], vec![]],
        };
        let mut inst = Instance { started: true, ..Default::default() };
        let mut vm = Runtime::with_game_config(Default::default());
        let e = session::empty_engine("2021.3.1f1", [1280, 720]);
        inst.queue.push_back(("Start".into(), Some(Attributes::default())));
        step(&e, &mut vm, 0, &graph, &mut inst, 0.25).unwrap();
        assert_eq!(inst.lanes[&0].state.total, 0.25);
        assert_eq!(inst.counts, HashMap::from([(3, 0)]));
        inst.queue.push_back(("End".into(), None));
        step(&e, &mut vm, 0, &graph, &mut inst, 0.25).unwrap();
        assert!(inst.lanes.is_empty());
        inst.counts.insert(3, 6);
        inst.graph = Some(graph);
        assert!(live_count(&inst).unwrap_err().to_string().contains("GPU kill/event"));
        graph = inst.graph.take().unwrap();
        graph.particles.retain(|p| !p.gpu_count);
        inst.graph = Some(graph);
        assert_eq!(live_count(&inst).unwrap(), 6);
    }

    #[test]
    #[ignore = "set UNITY_DATA, UNITY_QA_STATE and UNITY_BUNDLES with VisualEffectAsset graphs"]
    fn installed_vfx_population_sources() -> anyhow::Result<()> {
        use anyhow::Context;
        use crysirror_core::{path::{Mount, VfsPath}, state::ClientId};
        use std::path::PathBuf;
        let data = PathBuf::from(std::env::var("UNITY_DATA")?);
        let qa = PathBuf::from(std::env::var("UNITY_QA_STATE")?);
        let mut vfs = crysirror_runtime::vfs::DiskVfs::new(data.parent().context("game root")?, &qa)?;
        let client = ClientId(1);
        vfs.register(client, "unity", "vfx-graphs")?;
        let storage = vfs.storage(client)?;
        let dir = data.file_name().and_then(|n| n.to_str()).context("data dir")?;
        let trees = crate::native::trees::build(&*storage, dir, &|| Ok(()), &mut Vec::new())?;
        let mut files = Files::new(storage.clone(), dir, trees);
        let mut checked = 0;
        for name in std::env::var("UNITY_BUNDLES")?.split(',') {
            let path = VfsPath::new(Mount::Asset, name)?;
            let bundle = crate::bundle::Bundle::open(storage.open_asset(&path)?)?;
            let id = files.open_bundle(&path, bundle)?;
            for &file in &files.bundles[id].files {
                for obj in &files.files[file].file.objects {
                    if obj.class_id != 2058629509 {
                        continue;
                    }
                    let fields = files.decode(Source { file, path_id: obj.path_id })?;
                    let info = fields.fields("m_Infos").context("VFX infos")?;
                    let buffers = records(info, "m_CPUBuffers")
                        .filter(|b| records(b, "layout").any(|l| l.string("name") == Some("spawnCount")))
                        .cloned().collect::<Vec<_>>();
                    let engine = session::empty_engine("2020.3.33f1", [1280, 720]);
                    let event = read_event(&engine, 1, event_layout(&buffers)?)?;
                    assert!(event.values.contains_key(&engine.gfx()?.property_id("spawnCount")));
                    let systems = fields.array("m_Systems").context("VFX systems")?;
                    let particles = compile(systems)?;
                    for p in &particles {
                        assert!(p.sources.iter().all(|&s| matches!(
                            &systems[s], Field::Struct(f) if f.int("type") == Some(0)
                        )));
                        assert!(p.gpu_count || !p.sources.is_empty());
                    }
                    let tasks: Vec<_> = records(&fields, "m_Systems")
                        .filter(|s| s.int("type") == Some(0))
                        .flat_map(|s| records(s, "tasks"))
                        .filter_map(|t| t.int("type"))
                        .collect();
                    eprintln!("{name} {}: {} systems, {} GPU counters, spawner tasks {tasks:x?}",
                        obj.path_id, particles.len(), particles.iter().filter(|p| p.gpu_count).count());
                    checked += particles.len();
                }
            }
            files.unload_bundle(id);
        }
        anyhow::ensure!(checked > 0, "no particle systems found");
        Ok(())
    }

    #[test]
    #[ignore = "requires Unity 2019.1 or 2019.2 Mono framework DLLs"]
    fn original_experimental_population() -> anyhow::Result<()> {
        population_check(true,false)
    }
    #[test]
    #[ignore = "requires 2021.3, 2022.3 or 2023.2 Mono VFXModule"]
    fn original_vfx_population_padding_and_recreation() -> anyhow::Result<()> {
        population_check(false,false)
    }
    #[test]
    #[ignore = "requires original Linux Mono VFXModule 2021.3, 2022.3, 2023.2 or 6000"]
    fn original_vfx_standalone_calls()->anyhow::Result<()>{
        population_check(false,true)
    }
    fn population_check(early: bool, standalone_calls:bool) -> anyhow::Result<()> {
        let dir = std::path::PathBuf::from(std::env::var("UNITY_FRAMEWORK_DIR")?);
        let version = std::env::var("UNITY_FRAMEWORK_VERSION")?;
        assert_eq!(experimental(&version), early);
        let mut vm = Runtime::with_game_config(Default::default());
        for module in [
            "mscorlib",
            "netstandard",
            "Unity.Scripting",
            "UnityEngine.ManagedKernelModule",
            "UnityEngine.ScriptingModule",
            "UnityEngine.SharedInternalsModule",
            "UnityEngine.CoreModule",
            "UnityEngine.VFXModule",
        ] {
            let file = dir.join(format!("{module}.dll"));
            if file.exists() {
                vm.load_assembly(&std::fs::read(file)?)?;
            }
        }
        let e = session::empty_engine_for_target(
            &version,
            [640, 360],
            Some(if early { 19 } else { 24 }),
        );
        bind::install(&mut vm, &e);
        let scene = e.world()?.new_scene("Buffers", "Buffers.unity", 0);
        e.world()?.scene_mut(scene).unwrap().loaded = true;
        e.world()?.active_scene = scene;
        let camera = e.managed_type(&vm, "UnityEngine.Camera")?;
        let mut add_camera = |name| -> anyhow::Result<_> {
            let go = bind::core::create_game_object(&e, &mut vm, None, name, false)?;
            let id = bind::core::add_component(&e, &mut vm, go, &camera)?;
            Ok((go, e.world()?.wrapper(id)?))
        };
        let (first, a) = add_camera("a")?;

        e.world()?.go_mut(first)?.tag = "MainCamera".into();

        let fx = owner!(e, "VisualEffect");
        let man = owner!(e, "VFXManager");
        let ty = e.managed_type(&vm, fx)?;
        let graph = e.managed_type(&vm, owner!(e, "VisualEffectAsset"))?;

        let go = bind::core::create_game_object(&e, &mut vm, None, "fx", false)?;
        let id = bind::core::add_component(&e, &mut vm, go, &ty)?;
        let obj = e.world()?.wrapper(id)?;
        let renderer = e.managed_type(&vm, owner!(e, "VFXRenderer"))?;
        bind::core::add_component(&e, &mut vm, go, &renderer)?;
        let handle = vm.new_object(&graph)?;
        let _root = vm.root(handle)?;
        let mut f = crate::native::bind::vfx::tests::asset(0, 0);
        fn row<const N: usize>(v: [(&str, Field); N]) -> Field {
            Field::Struct(Fields(
                v.into_iter().map(|(k, v)| (k.to_string(), v)).collect(),
            ))
        }
        let slot = |name: &str, k| {
            row([
                ("nameId", Field::String(name.into())),
                ("index", Field::Int(k)),
            ])
        };
        let task = row([
            ("type", Field::Int(0x10000000)),
            ("values", Field::Array(vec![slot("Rate", 41)])),
        ]);
        let sp = row([
            ("type", Field::Int(0)),
            ("tasks", Field::Array(vec![task])),
            ("buffers", Field::Array(vec![slot("spawner_output", 0)])),
        ]);
        let particle = |flags| {
            row([
                ("type", Field::Int(1)),
                ("capacity", Field::Int(4)),
                ("name", Field::String("Rain".into())),
                ("flags", Field::Int(flags)),
                ("buffers", Field::Array(vec![slot("spawner_input", 0)])),
                (
                    "values",
                    Field::Array(vec![
                        slot("bounds_center", 51),
                        slot("bounds_size", 52),
                        slot("boundsPadding", 39),
                    ]),
                ),
            ])
        };
        for flags in [1, 4, 5] {
            let particles = compile(&[sp.clone(), particle(flags)]).unwrap();
            assert!(particles[0].gpu_count);
            assert_eq!(particles[0].sources, [0]);
        }
        props::set_field(&mut f, "m_Systems", Field::Array(vec![sp, particle(0)]));
        let vector = |index, v| {
            row([
                ("m_ExpressionIndex", Field::Int(index)),
                ("m_Value", Field::Floats(v)),
            ])
        };
        props::set_field(
            &mut f,
            "m_Infos.m_PropertySheet.m_Vector3f.m_Array",
            Field::Array(vec![
                vector(51, vec![0., 0., 6.]),
                vector(52, vec![1.; 3]),
                vector(39, vec![1., 2., 4.]),
            ]),
        );
        props::set_field(
            &mut f,
            "m_Infos.m_Events",
            Field::Array(vec![row([
                ("name", Field::String("Boot".into())),
                ("playSystems", Field::Array(vec![Field::Int(0)])),
            ])]),
        );
        bind::material::new_asset(&e, &mut vm, handle, 2058629509, "fx", f)?;
        let setter = vm.find_method(ty.assembly, fx, "set_visualEffectAsset", 1)?;
        vm.invoke(setter, &[obj.clone(), Value::Object(handle)])?;
        let sim = vm.find_method(ty.assembly, fx, "Simulate", 2)?;
        let alive = vm.find_method(ty.assembly, fx, "get_aliveParticleCount", 0)?;
        if !early {
            let method = if e.since(2022, 1) {
                "GetCurrentBoundsPadding"
            } else {
                "GetCurrentPadding"
            };
            let int = vm.builtin("System.Int32");
            let pad = vm.find_method_by_signature(&ty, method, &[int])?;
            let padding = |vm: &mut Runtime, name: &str| -> anyhow::Result<Vec<f32>> {
                let key = e.gfx()?.property_id(name);
                let v = vm
                    .invoke(pad.clone(), &[obj.clone(), Value::I32(key)])?
                    .unwrap();
                Ok(e.layouts.read(vm, "UnityEngine.Vector3", &v)?)
            };
            assert_eq!(padding(&mut vm, "Rain")?, [0.; 3]);
            let read = |vm: &mut Runtime| vm.invoke(alive.clone(), std::slice::from_ref(&obj));
            vm.invoke(sim.clone(), &[obj.clone(), Value::F32(0.3), Value::I32(2)])?;
            assert_eq!(read(&mut vm)?, Some(Value::I32(3)));
            assert_eq!(padding(&mut vm, "Rain")?, [1., 2., 4.]);
            assert_eq!(padding(&mut vm, "Missing")?, [0.; 3]);
            let position = e.gfx()?.property_id("position");
            override_field(
                &e,
                id,
                position,
                "m_Vector3f",
                Field::Floats(vec![3., 5., 6.]),
            )?;
            assert_eq!(padding(&mut vm, "Rain")?, [1., 2., 4.]);
            vm.invoke(sim.clone(), &[obj.clone(), Value::F32(0.3), Value::I32(1)])?;
            assert_eq!(padding(&mut vm, "Rain")?, [3., 5., 6.]);
            if standalone_calls{
                return standalone::check(&e,&mut vm,&ty,obj,a,handle);
            }
            if !e.since(2022, 3) {
                return Ok(());
            }
            let recreate = vm.find_method(ty.assembly, fx, "RecreateData", 0)?;
            let asset = e.world()?.id(&Value::Object(handle))?;
            let key = e.gfx()?.property_id("spawnCount");
            override_field(&e, id, key, "m_Float", Field::Float(10.))?;
            props::update_fields(&e, asset, |f| {
                let Field::Array(s) = get_mut(f, "m_Systems").unwrap() else {
                    panic!()
                };
                let Field::Struct(p) = &mut s[1] else {
                    panic!()
                };
                props::set_field(p, "capacity", Field::Int(2));
            })?;
            vm.invoke(recreate, std::slice::from_ref(&obj))?;
            assert_eq!(read(&mut vm)?, Some(Value::I32(0)));
            vm.invoke(sim, &[obj.clone(), Value::F32(0.3), Value::I32(1)])?;
            assert_eq!(read(&mut vm)?, Some(Value::I32(2)));
            return Ok(());
        }
        let culled = vm.find_method(ty.assembly, fx, "get_culled", 0)?;
        let reset = vm.find_method(ty.assembly, fx, "Reinit", 0)?;
        let process = |vm: &mut Runtime, cam: Value| {
            vm.invoke_static(ty.assembly, man, "ProcessCamera", &[cam])
        };
        assert!(
            process(&mut vm, Value::Null)
                .unwrap_err()
                .to_string()
                .contains("NullReferenceException")
        );
        for n in [1, 3, 4, 4] {
            vm.invoke(sim.clone(), &[obj.clone(), Value::F32(0.3), Value::I32(1)])?;
            process(&mut vm, a.clone())?;
            assert_eq!(
                vm.invoke(alive.clone(), std::slice::from_ref(&obj))?,
                Some(Value::I32(n))
            );
        }
        assert_eq!(
            vm.invoke(culled.clone(), std::slice::from_ref(&obj))?,
            Some(Value::I32(0))
        );
        let set_mask =
            vm.find_method(camera.assembly, "UnityEngine.Camera", "set_cullingMask", 1)?;
        for (mask, hidden) in [(0, 1), (-1, 0)] {
            vm.invoke(set_mask.clone(), &[a.clone(), Value::I32(mask)])?;
            process(&mut vm, a.clone())?;
            assert_eq!(
                vm.invoke(culled.clone(), std::slice::from_ref(&obj))?,
                Some(Value::I32(hidden))
            );
        }
        let tr = e.world()?.transform_of(go)?;
        e.world()?.set_local_position(tr, Vec3::new(0., 0., -20.))?;
        process(&mut vm, a)?;
        assert_eq!(
            vm.invoke(culled, std::slice::from_ref(&obj))?,
            Some(Value::I32(1))
        );
        vm.invoke(reset, std::slice::from_ref(&obj))?;
        assert_eq!(vm.invoke(alive, &[obj])?, Some(Value::I32(0)));
        Ok(())
    }
}
