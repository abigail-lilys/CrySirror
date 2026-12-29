// SPDX-License-Identifier: MPL-2.0
use super::*;
use crate::managed::Value as F;
use crate::native::{bind, session};
use crysirror_vfx::{SystemSpec, spawn_particle};

fn particle() -> Particle {
    let system = SystemSpec::default();
    let emitter = system.emitters[0].compile(&system.parameters).unwrap();
    let mut p = spawn_particle(&emitter, 0, Mat4::IDENTITY.to_cols_array_2d()).unwrap();
    p.position = [0., 0., 0.];
    p.previous_position = [0., 1., 0.];
    p.velocity = [0., -60., 0.];
    p.lifetime = 2.;
    p.size = [0.2; 2];
    p
}

#[test]
fn swept_plane_chooses_first_hit_and_retains_killed_contact() {
    let mut step = Step {
        fields: Fields::default(),
        transform: Mat4::IDENTITY,
        inverse: Mat4::IDENTITY,
        targets: vec![],
        events: BTreeMap::new(),
    };
    for (go, y) in [(1, 0.1), (2, 0.5)] {
        step.targets.push(Target {
            go,
            instance: 0,
            surface: Surface::Plane {
                origin: Vec3::Y * y,
                normal: Vec3::Y,
            },
        });
    }
    props::set_field(&mut step.fields, "m_Bounce", F::Float(0.5));
    props::set_field(&mut step.fields, "m_Dampen", F::Float(0.25));
    let mut p = particle();
    assert!(step.resolve(&mut p).unwrap());
    assert!((p.position[1] - 0.6).abs() < 1e-5);
    assert_eq!(p.velocity[1], 22.5);
    assert!(step.events.is_empty());
    p.previous_position = p.position;
    p.position[1] += 0.1;
    assert!(!step.resolve(&mut p).unwrap());
    props::set_field(&mut step.fields, "collisionMessages", F::Bool(true));
    props::set_field(&mut step.fields, "minKillSpeed", F::Float(23.));
    let mut p = particle();
    assert!(step.resolve(&mut p).unwrap());
    assert_eq!(p.age, p.lifetime);
    assert_eq!(step.events.len(), 1);
    assert_eq!(step.events[&2][0].velocity.y, -60.);
}

pub(crate) fn scene(e: &Shared, vm: &mut Runtime) -> R<(i32, i32, i32)> {
    let scene = e.world()?.new_scene("Contacts", "Contacts.unity", 0);
    e.world()?.scene_mut(scene).unwrap().loaded = true;
    e.world()?.active_scene = scene;
    let emitter = core::create_game_object(e, vm, None, "Emitter", false)?;
    let target = core::create_game_object(e, vm, None, "Target", false)?;
    let ty = e.managed_type(vm, PS)?;
    let id = core::add_component(e, vm, emitter, &ty)?;
    let ty = e.managed_type(vm, "UnityEngine.BoxCollider")?;
    let collider = core::add_component(e, vm, target, &ty)?;
    props::update_fields(e, id, |f| {
        props::set_field(f, "CollisionModule.enabled", F::Bool(true));
        props::set_field(f, "CollisionModule.type", F::Int(1));
        props::set_field(f, "CollisionModule.collisionMessages", F::Bool(true));
        props::set_field(f, "CollisionModule.m_Bounce", F::Float(0.5));
    })?;
    let mut system = SystemSpec::default();
    let em = &mut system.emitters[0];
    em.spawn.rate = 0.0.into();
    em.spawn.bursts = vec![crysirror_vfx::Burst { time: 0., count: 2 }];
    em.initialize.shape = crysirror_vfx::SpawnShape::Point;
    em.initialize.spread_degrees = 0.;
    em.initialize.speed = [60.; 2];
    em.initialize.direction = [0., -1., 0.].into();
    em.initialize.size = [0.2; 2];
    let tr = Mat4::from_translation(Vec3::Y);
    publish(e, id, &system, tr, tr, false)?;
    set_playback(e, id, |p| {
        p.paused = true;
        p.paused_time = 1. / 60.;
    })?;
    Ok((id, target, collider))
}

#[test]
#[ignore = "requires original Unity modules and matching ParticleContacts.dll"]
fn original_particle_collision_events() -> anyhow::Result<()> {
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
        "UnityEngine.PhysicsModule",
        "UnityEngine.ParticleSystemModule",
    ] {
        let path = dir.join(format!("{name}.dll"));
        if path.exists() {
            vm.load_assembly(&std::fs::read(path)?)?;
        }
    }
    let h = vm.load_assembly(&std::fs::read(std::env::var("UNITY_PARTICLE_HARNESS")?)?)?;
    let e = session::empty_engine_for_target(&version, [320, 180], Some(24));
    bind::install(&mut vm, &e);
    let (id, target, collider) = scene(&e, &mut vm)?;
    let go = e.world()?.owner(id)?;
    let ty = vm.find_type(h, "ParticleContacts")?;
    for receiver in [go, target] {
        core::add_component(&e, &mut vm, receiver, &ty)?;
    }
    frame(&e, &mut vm)?;
    frame(&e, &mut vm)?;
    let mut out = SystemSpec::default();
    apply_manual(&e, id, &mut out)?;
    let rows = out.emitters[0].explicit.as_ref().unwrap();
    assert_eq!(rows.len(), 2);
    assert!((rows[0].position[1] - 0.6).abs() < 1e-4, "{:?}", rows[0]);
    assert!((rows[0].velocity[1] - 30.).abs() < 1e-4);
    let args = {
        let w = e.world()?;
        [w.wrapper(id)?, w.wrapper(target)?, w.wrapper(collider)?]
    };
    assert_eq!(
        vm.invoke_static(h, "ParticleContacts", "Check", &args)?
            .unwrap()
            .as_i32()?,
        0
    );
    e.clock.lock().unwrap().frame += 1;
    frame(&e, &mut vm)?;
    assert_eq!(
        vm.invoke_static(h, "ParticleContacts", "After", &args[..2])?
            .unwrap()
            .as_i32()?,
        2
    );
    props::update_fields(&e, id, |f| {
        props::set_field(f, "CollisionModule.collidesWith", F::Int(0))
    })?;
    set_playback(&e, id, |p| p.restarts += 1)?;
    frame(&e, &mut vm)?;
    assert!(live(&e, id)?[0].velocity[1] < 0.);
    props::update_fields(&e, id, |f| {
        props::set_field(f, "CollisionModule.collidesWith", F::Int(-1))
    })?;
    props::update_fields(&e, collider, |f| {
        props::set_field(f, "m_IsTrigger", F::Bool(true))
    })?;
    set_playback(&e, id, |p| p.restarts += 1)?;
    frame(&e, &mut vm)?;
    assert!(live(&e, id)?[0].velocity[1] < 0.);
    props::update_fields(&e, collider, |f| {
        props::set_field(f, "m_IsTrigger", F::Bool(false))
    })?;
    props::update_fields(&e, id, |f| {
        props::set_field(f, "CollisionModule.m_EnergyLossOnCollision", F::Float(1.))
    })?;
    set_playback(&e, id, |p| p.restarts += 1)?;
    frame(&e, &mut vm)?;
    assert!(live(&e, id)?.is_empty());
    let state = e.particles()?;
    assert_eq!(state.contacts[&id].by_object[&target].len(), 2);
    Ok(())
}
