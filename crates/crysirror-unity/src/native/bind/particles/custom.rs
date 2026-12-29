// SPDX-License-Identifier: MPL-2.0
//! Script-authored particle streams. The order of GetParticles changes as
//! particles die. The custom streams follow particle identity across compaction.
use super::*;
use crysirror_dotnet::clr::Error;
use crysirror_vfx::Particle;

const VECTOR: &str = "UnityEngine.Vector4";
type Values = HashMap<u64, [f32; 4]>;
pub(super) type Channels = [Values; 2];

fn argument(kind: &str, name: &str) -> Error {
    Error::Managed {
        type_name: format!("System.{kind}Exception"),
        message: name.into(),
        stack_trace: Vec::new(),
    }
}
fn channel(v: &Value) -> R<usize> {
    match v.as_i32()? {
        n @ 0..=1 => Ok(n as usize),
        _ => Err(argument("ArgumentOutOfRange", "stream")),
    }
}
fn assign(stream: &mut Values, particles: &[Particle], values: &[[f32; 4]]) {
    stream.clear();
    stream.extend(particles.iter().zip(values).map(|(p, v)| (p.id, *v)));
}
fn gather(stream: &mut Values, particles: &[Particle]) -> Vec<[f32; 4]> {
    let mut next = Values::with_capacity(stream.len().min(particles.len()));
    let values = particles
        .iter()
        .map(|p| {
            if let Some(data) = stream.remove(&p.id) {
                next.insert(p.id, data);
                data
            } else {
                [0.; 4]
            }
        })
        .collect();
    *stream = next;
    values
}

fn set(e: &Engine, id: i32, ch: usize, values: &[[f32; 4]]) -> R<()> {
    let particles = live(e, id)?;
    let mut state = e.particles()?;
    assign(
        &mut state.custom.entry(id).or_default()[ch],
        &particles,
        values,
    );
    Ok(())
}

fn get(e: &Engine, id: i32, ch: usize) -> R<Vec<[f32; 4]>> {
    let particles = live(e, id)?;
    let mut state = e.particles()?;
    Ok(match state.custom.get_mut(&id) {
        Some(streams) => gather(&mut streams[ch], &particles),
        None => vec![[0.; 4]; particles.len()],
    })
}

fn data(e: &Engine, vm: &mut Runtime, args: &[Value], write: bool) -> R<Option<Value>> {
    let id = e.world()?.id(&args[0])?;
    let ch = channel(&args[2])?;
    if args[1].is_null() {
        return Err(argument("ArgumentNull", "customData"));
    }
    let list = args[1].as_object()?;
    if write {
        let values = vm
            .list_values(list)?
            .iter()
            .map(|item| Ok(e.layouts.vec4(vm, item)?.to_array()))
            .collect::<R<Vec<_>>>()?;
        set(e, id, ch, &values)?;
        Ok(None)
    } else {
        let values = get(e, id, ch)?;
        let out = values
            .iter()
            .map(|item| e.layouts.make(vm, VECTOR, item))
            .collect::<R<Vec<_>>>()?;
        vm.list_assign(list, out)?;
        Ok(Some(Value::I32(values.len() as i32)))
    }
}

pub(super) fn install(vm: &mut Runtime, e: &Shared) {
    // 2017/18 pass the list as System.Object via a managed method. Retain
    // those wrappers and bind the public typed icall in newer players.
    for (write, name) in [
        (true, "SetCustomParticleData"),
        (false, "GetCustomParticleData"),
    ] {
        let Ok(root) = e.managed_type(vm, PS) else {
            return;
        };
        if vm
            .find_method(root.assembly, PS, &format!("{name}_Injected"), 3)
            .is_ok()
        {
            continue;
        }
        let internal = format!("{name}Internal");
        let native = if vm.find_method(root.assembly, PS, &internal, 2).is_ok() {
            &internal
        } else {
            name
        };
        on(vm, e, PS, &[native], 2, false, move |e, vm, a| {
            data(e, vm, a, write)
        });
    }
}

pub(in crate::native::bind) fn install_wrapped(
    vm: &mut Runtime,
    e: &Shared,
    list: super::super::mesh::modern_descriptor_list::VectorList,
) {
    use super::super::props::mono6;
    use crysirror_dotnet::clr::runtime::MethodKey;
    let Ok(root) = e.managed_type(vm, PS) else {
        return;
    };
    for (write, name) in [
        (true, "SetCustomParticleData_Injected"),
        (false, "GetCustomParticleData_Injected"),
    ] {
        let Ok(m) = vm.find_method(root.assembly, PS, name, 3) else {
            continue;
        };
        let Ok(def) = vm
            .assembly(root.assembly)
            .and_then(|a| a.method(m.token))
            .cloned()
        else {
            continue;
        };
        let [TypeSig::I, TypeSig::ByRef(w), ch] = def.signature.params.as_slice() else {
            continue;
        };
        let ret = if write { TypeSig::Void } else { TypeSig::I4 };
        if def.owner != root.token || !mono6::matches_call(&def, &def.signature.params, &ret) {
            continue;
        }
        let Ok(w) = vm.signature_type(root.assembly, w, &[], &[]) else {
            continue;
        };
        let Ok(ch) = vm.signature_type(root.assembly, ch, &[], &[]) else {
            continue;
        };
        if vm.type_name(&w).ok().as_deref() != Some("UnityEngine.Bindings.BlittableListWrapper")
            || vm.type_name(&ch).ok().as_deref() != Some("UnityEngine.ParticleSystemCustomData")
        {
            continue;
        }
        let e = e.clone();
        let root = root.clone();
        let list = list.clone();
        vm.bind(
            MethodKey::new(
                PS,
                name,
                &[
                    "System.IntPtr",
                    "UnityEngine.Bindings.BlittableListWrapper&",
                    "UnityEngine.ParticleSystemCustomData",
                ],
                true,
            ),
            move |vm, a| {
                let owner = mono6::component_receiver(
                    &e,
                    vm,
                    &root,
                    crate::particles::PARTICLE_SYSTEM,
                    &a[0],
                )?;
                let id = e.world()?.id(&owner)?;
                let ch = channel(&a[2])?;
                if write {
                    let v = list.read(vm, &a[1])?;
                    set(&e, id, ch, &v)?;
                    Ok(None)
                } else {
                    let rows = get(&e, id, ch)?;
                    list.publish(vm, &a[1], &rows)?;
                    Ok(Some(Value::I32(rows.len() as i32)))
                }
            },
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::native::{bind, session};
    fn particle(id: u64) -> Particle {
        Particle {
            id,
            position: [0.; 3],
            previous_position: [0.; 3],
            velocity: [0.; 3],
            age: 0.,
            lifetime: 1.,
            color: [1.; 4],
            size: [1.; 2],
            rotation: 0.,
            ribbon_id: 0,
        }
    }
    #[test]
    fn streams_follow_survivors_and_forget_dead_ids() {
        let mut state = Particles::default();
        let streams = state.custom.entry(9).or_default();
        assign(
            &mut streams[0],
            &[particle(7), particle(11)],
            &[[2.; 4], [3.; 4]],
        );
        assert_eq!(
            gather(&mut streams[0], &[particle(11), particle(16)]),
            [[3.; 4], [0.; 4]]
        );
        assert_eq!(gather(&mut streams[0], &[particle(7)]), [[0.; 4]]);
        state.forget_system(9);
        assert!(state.custom.is_empty());
    }

    #[test]
    #[ignore = "requires original UnityEngine modules"]
    fn original_custom_particle_streams() -> anyhow::Result<()> {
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
        let scene = e.world()?.new_scene("Custom", "Custom.unity", 0);
        e.world()?.scene_mut(scene).unwrap().loaded = true;
        e.world()?.active_scene = scene;
        let go = bind::core::create_game_object(&e, &mut vm, None, "ps", false)?;
        let id = bind::core::add_component(&e, &mut vm, go, &ty)?;
        let owner = e.world()?.wrapper(id)?;
        let mut lt = vm.builtin("System.Collections.Generic.List`1");
        lt.generic_args = vec![e.managed_type(&vm, VECTOR)?].into();
        let list = vm.new_list(&lt, Vec::new())?;
        let _held = vm.root(list)?;
        let call = |vm: &mut Runtime, name: &str, ch: i32| {
            let m = vm.find_method(ty.assembly, PS, name, 2)?;
            vm.invoke(m, &[owner.clone(), Value::Object(list), Value::I32(ch)])
        };
        let epoch = playback(&e, id)?.restarts;
        e.particles()?
            .explicit
            .insert(id, (epoch, 1, vec![particle(7), particle(11)]));
        for ch in [0, 1] {
            let rows = [[2., 3., -4., ch as f32], [-5., 6., 7., ch as f32]]
                .iter()
                .map(|d| e.layouts.make(&mut vm, VECTOR, d))
                .collect::<R<Vec<_>>>()?;
            vm.list_assign(list, rows)?;
            call(&mut vm, "SetCustomParticleData", ch)?;
        }
        e.particles()?
            .explicit
            .insert(id, (epoch, 2, vec![particle(11)]));
        for ch in [1, 0] {
            vm.list_assign(list, vec![])?;
            assert_eq!(
                call(&mut vm, "GetCustomParticleData", ch)?,
                Some(Value::I32(1))
            );
            let rows = vm.list_values(list)?;
            assert_eq!(rows.len(), 1);
            assert_eq!(
                e.layouts.vec4(&mut vm, &rows[0])?.to_array(),
                [-5., 6., 7., ch as f32]
            );
        }
        set_playback(&e, id, |p| p.restarts += 1)?;
        assert_eq!(
            call(&mut vm, "GetCustomParticleData", 0)?,
            Some(Value::I32(0))
        );
        assert!(vm.list_values(list)?.is_empty());
        Ok(())
    }
}
