// SPDX-License-Identifier: MPL-2.0
//! Explicit sub-emission. Keep the caller's index into the original array,
//! including null references (the renderer's compact list loses these).
use super::*;
use glam::Mat4;

fn trigger(
    e: &Engine,
    vm: &mut Runtime,
    id: i32,
    index: i32,
    supplied: Option<Vec<Value>>,
) -> R<Option<Value>> {
    let (enabled, entry, file) = props::with_fields(e, id, |f, file| {
        let module = f.fields("SubModule");
        let enabled = module.and_then(|m| m.bool("enabled")).unwrap_or(false);
        let entry = module
            .and_then(|m| m.array("subEmitters"))
            .and_then(|rows| rows.get(index as usize))
            .cloned();
        (enabled, entry, file)
    })?;
    // Linux 6000.7 Player 0x10b86a0 logs invalid requests and returns.
    if !enabled {
        e.warn("ParticleSystem.TriggerSubEmitter: SubEmittersModule is disabled");
        return Ok(None);
    }
    let Some(managed::Value::Struct(entry)) = entry else {
        e.warn(format!(
            "ParticleSystem.TriggerSubEmitter: invalid index {index}"
        ));
        return Ok(None);
    };
    let object = props::resolve_pointer(e, vm, file, entry.pptr("emitter"))?;
    let Some(child) = e.world()?.try_id(&object) else {
        e.warn(format!(
            "ParticleSystem.TriggerSubEmitter: missing child {index}"
        ));
        return Ok(None);
    };
    if child == id || entry.int("type") != Some(4) {
        return Err(host(
            "explicit triggering of automatic or recursive sub-emitters is unsupported",
        ));
    }
    let probability = entry.float("emitProbability").unwrap_or(1.) as f32;
    if probability <= 0. {
        return Ok(None);
    }
    let flags = entry.int("properties").unwrap_or(0);
    let frame = match published_frame(e, id)? {
        Some(frame) => frame,
        None => unpublished_frame(e, vm, id)?,
    };
    let parents = match supplied {
        None => live(e, id)?,
        Some(rows) => {
            let mut particles = Vec::with_capacity(rows.len());
            for (i, value) in rows.iter().enumerate() {
                if let Some(p) = read_particle(e, vm, &frame, value, i as u64, true)? {
                    particles.push(p);
                }
            }
            particles
        }
    };
    if parents.is_empty() {
        return Ok(None);
    }
    let time = presented(e, if flags & 16 != 0 { id } else { child })?.time;
    if !script::prepare_system(e, vm, child, Some(time))? {
        return Err(host("manual sub-emitter has no initialization module"));
    }
    let mut state = e.particles()?;
    state.trigger_sequence = state.trigger_sequence.wrapping_add(1);
    let event = state.trigger_sequence;
    let sim = state
        .scripted
        .get_mut(&child)
        .ok_or_else(|| host("missing sub-emitter simulation"))?;
    sim.trigger(
        &parents,
        if frame.local {
            frame.engine
        } else {
            Mat4::IDENTITY
        },
        flags,
        probability,
        event,
    )?;
    Ok(None)
}

pub(super) fn install(vm: &mut Runtime, e: &Shared) {
    for (method, arity) in [
        ("TriggerSubEmitter", 1),
        ("TriggerSubEmitter", 2),
        ("Internal_TriggerSubEmitter", 2),
        ("TriggerSubEmitterForParticle_Injected", 2),
        ("TriggerSubEmitterForParticles", 2),
        ("TriggerSubEmitterForAllParticles", 1),
    ] {
        on(vm, e, PS, &[method], arity, false, |e, vm, args| {
            let id = e.world()?.id(&args[0])?;
            let rows = match args.get(2) {
                None | Some(Value::Null) => None,
                Some(Value::Object(list)) => Some(vm.list_values(*list)?.to_vec()),
                Some(p) => Some(vec![crate::native::math::deref(vm, p)?]),
            };
            trigger(e, vm, id, args[1].as_i32()?, rows)
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::managed::Value as Field;
    use crate::native::{bind, session};

    #[test]
    #[ignore = "requires original UnityEngine modules"]
    fn original_manual_particle_bursts() -> anyhow::Result<()> {
        let dir = std::path::PathBuf::from(std::env::var("UNITY_FRAMEWORK_DIR")?);
        let version = std::env::var("UNITY_FRAMEWORK_VERSION")?;
        let mut vm = Runtime::with_game_config(Default::default());
        for name in [
            "mscorlib",
            "netstandard",
            "UnityEngine.SharedInternalsModule",
            "UnityEngine.ManagedKernelModule",
            "UnityEngine.ScriptingModule",
            "UnityEngine.CoreModule",
            "UnityEngine.ParticleSystemModule",
        ] {
            let path = dir.join(format!("{name}.dll"));
            if path.exists() {
                vm.load_assembly(&std::fs::read(path)?)?;
            }
        }
        let e = session::empty_engine_for_target(&version, [640, 360], Some(24));
        bind::install(&mut vm, &e);
        let ty = e.managed_type(&vm, PS)?;
        let scene = e.world()?.new_scene("Bursts", "Bursts.unity", 0);
        e.world()?.scene_mut(scene).unwrap().loaded = true;
        e.world()?.active_scene = scene;
        let mut make = |name| -> anyhow::Result<_> {
            let go = bind::core::create_game_object(&e, &mut vm, None, name, false)?;
            Ok(bind::core::add_component(&e, &mut vm, go, &ty)?)
        };
        let parent = make("Parent")?;
        let child = make("Child")?;
        let owner = e.world()?.wrapper(parent)?;
        let child_object = e.world()?.wrapper(child)?;
        let mut entry = Fields(vec![
            ("type".into(), Field::Int(4)),
            ("properties".into(), Field::Int(7)),
            (
                "emitter".into(),
                Field::PPtr(crate::PPtr {
                    file_id: props::INSTANCE_FILE,
                    path_id: child.into(),
                }),
            ),
        ]);
        let configure = |probability: f64, entry: &mut Fields| {
            props::set_field(entry, "emitProbability", Field::Float(probability));
            props::update_fields(&e, parent, |f| {
                props::set_field(f, "SubModule.enabled", Field::Bool(true));
                props::set_field(
                    f,
                    "SubModule.subEmitters",
                    Field::Array(vec![
                        Field::Struct(Fields(vec![])),
                        Field::Struct(entry.clone()),
                    ]),
                );
            })
        };
        configure(1., &mut entry)?;
        props::update_fields(&e, child, |f| {
            props::set_field(f, "ShapeModule.enabled", Field::Bool(false));
            props::set_field(f, "InitialModule.maxNumParticles", Field::Int(5));
            props::set_field(f, "EmissionModule.m_BurstCount", Field::Int(1));
            props::set_field(
                f,
                "EmissionModule.m_Bursts",
                Field::Array(vec![Field::Struct(Fields(vec![
                    ("time".into(), Field::Float(0.)),
                    ("minCount".into(), Field::Int(2)),
                ]))]),
            );
        })?;
        let frame = unpublished_frame(&e, &mut vm, parent)?;
        let p = crysirror_vfx::Particle {
            id: 5,
            position: [-3., 1., 2.],
            previous_position: [-3., 1., 2.],
            velocity: [0.; 3],
            age: 0.,
            lifetime: 2.,
            color: [1., 0., 0., 1.],
            size: [2.; 2],
            rotation: 0.5,
            ribbon_id: 0,
        };
        let epoch = playback(&e, parent)?.restarts;
        e.particles()?
            .explicit
            .insert(parent, (epoch, 1, vec![p.clone()]));
        let all = vm.find_method(ty.assembly, PS, "TriggerSubEmitter", 1)?;
        let count = vm.find_method(ty.assembly, PS, "get_particleCount", 0)?;
        let read = |vm: &mut Runtime| vm.invoke(count.clone(), std::slice::from_ref(&child_object));
        let fire = |vm: &mut Runtime, n| vm.invoke(all.clone(), &[owner.clone(), Value::I32(n)]);
        fire(&mut vm, 0)?;
        fire(&mut vm, -1)?;
        assert_eq!(read(&mut vm)?, Some(Value::I32(0)));
        fire(&mut vm, 1)?;
        assert_eq!(read(&mut vm)?, Some(Value::I32(2)));
        let drawn = || -> anyhow::Result<_> {
            let mut spec = e.particles()?.published[&child].system.clone();
            apply_manual(&e, child, &mut spec)?;
            let mut world = crysirror_vfx::CpuWorld::default();
            let instance = crysirror_vfx::SystemInstance {
                key: 1,
                client: 1,
                transform: Mat4::IDENTITY.to_cols_array_2d(),
                spec,
            };
            let snapshot = world.advance_seconds(&[instance], 1. / 60.)?;
            Ok(snapshot.emitters[0].particles.to_vec())
        };
        let rows = drawn()?;
        assert_eq!(rows.len(), 2);
        for row in rows {
            assert_eq!(row.position, p.position);
            assert_eq!(row.color, p.color);
            assert_eq!(row.size, p.size);
            assert_eq!(row.rotation, p.rotation);
        }
        configure(0., &mut entry)?;
        fire(&mut vm, 1)?;
        assert_eq!(read(&mut vm)?, Some(Value::I32(2)));
        configure(1., &mut entry)?;
        let layout = particle_layout(&e, &mut vm)?;
        let mut other = p.clone();
        other.position = [7., -8., 11.];
        let row = to_unity_in_frame(&e, &mut vm, &layout, &frame, &other)?;
        let mut lt = vm.builtin("System.Collections.Generic.List`1");
        lt.generic_args = vec![layout.ty.clone()].into();
        let list = vm.new_list(&lt, vec![row])?;
        let _held = vm.root(list)?;
        let int = vm.builtin("System.Int32");
        let selected = vm.find_method_by_signature(&ty, "TriggerSubEmitter", &[int, lt])?;
        vm.invoke(
            selected,
            &[owner.clone(), Value::I32(1), Value::Object(list)],
        )?;
        assert_eq!(read(&mut vm)?, Some(Value::I32(4)));
        // The simulation frame rotates into the emitter and back in f32.
        let at_other = |position| {
            glam::Vec3::from_array(other.position)
                .abs_diff_eq(glam::Vec3::from_array(position), 1e-6)
        };
        assert!(at_other(drawn()?[2].position));
        let one = vm.list_values(list)?[0].clone();
        assert_eq!(vm.list_values(list)?.len(), 1);
        let mut single = all.clone();
        let asm = vm.assembly(ty.assembly)?;
        single.token = asm
            .type_def(ty.token)?
            .methods
            .iter()
            .copied()
            .find(|&token| {
                asm.method(token).is_ok_and(|m| {
                    m.name == "TriggerSubEmitter"
                        && matches!(
                            m.signature.params.as_slice(),
                            [TypeSig::I4, TypeSig::ByRef(_)]
                        )
                })
            })
            .expect("ref Particle overload");
        let boxed = vm.box_value(one.clone(), &layout.ty)?.as_object()?;
        let _held_particle = vm.root(boxed)?;
        let reference = crysirror_dotnet::clr::value::ManagedByRef::Boxed(boxed);
        vm.invoke(
            single,
            &[
                owner.clone(),
                Value::I32(1),
                Value::ByRef(reference.clone()),
            ],
        )?;
        assert_eq!(vm.read_byref(&reference)?, one);
        assert!(at_other(drawn()?[4].position));
        assert_eq!(read(&mut vm)?, Some(Value::I32(5)));
        assert!(manual_visible(&e, child)?);
        e.clock.lock().unwrap().time += 6.;
        assert!(!manual_visible(&e, child)?);
        assert_eq!(read(&mut vm)?, Some(Value::I32(0)));
        Ok(())
    }
}
