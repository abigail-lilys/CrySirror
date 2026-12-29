// SPDX-License-Identifier: MPL-2.0
//! Unity's fixed simulation consumes forces once; scene transforms and
//! managed Rigidbody getters share the persistent CrySirror physics world.
mod articulation;
mod calls;
mod events;
pub(in crate::native) mod joints;
mod scene;
mod simulation;
pub(super) mod wheels;

use super::{Engine, R, Shared, anyhow_err, auto, host};
use crysirror_dotnet::clr::Runtime;
use crysirror_physics::{
    BodyDesc, BodyHandle, BodyKey, BodyKind, ColliderDesc, PhysicsWorld, Pose, WorldConfig,
};
use glam::Vec3;
use std::collections::BTreeMap;
use std::sync::MutexGuard;

pub(crate) use calls::install;
const OWNER: &str = "UnityEngine.Rigidbody";

struct Tracked {
    handle: BodyHandle,
    desc: BodyDesc,
    colliders: Vec<ColliderDesc>,
    transform: i32,
    published: Pose,
    kinematic_target: Option<Pose>,
}

#[derive(Clone, Copy)]
struct Effort {
    vector: Vec3,
    mode: i32,
    torque: bool,
    position: Option<Vec3>,
}

pub(crate) struct Dynamics {
    world: PhysicsWorld,
    bodies: BTreeMap<i32, Tracked>,
    pending: Vec<(i32, Effort)>,
    meshes: BTreeMap<i32, scene::LiveMesh>,
    contacts: crysirror_physics::ContactTracker,
    joints: BTreeMap<i32, joints::Linked>,
    ground: Option<BodyHandle>,
}

fn key(id: i32) -> BodyKey {
    BodyKey {
        id: id as u32,
        generation: 1,
    }
}
fn same(a: Pose, b: Pose) -> bool {
    a.translation.abs_diff_eq(b.translation, 1e-6) && a.rotation.dot(b.rotation).abs() > 1. - 1e-6
}

/// Collider pairs passed to Physics.IgnoreCollision, applied to new worlds.
fn ignored_pairs() -> R<MutexGuard<'static, std::collections::BTreeSet<(i32, i32)>>> {
    static PAIRS: std::sync::OnceLock<std::sync::Mutex<std::collections::BTreeSet<(i32, i32)>>> = std::sync::OnceLock::new();
    PAIRS.get_or_init(Default::default).lock().map_err(|_| host("ignored collider pairs lock"))
}

/// The rigidbody a collider belongs to (its own or an ancestor's).
pub(super) fn body_of(e: &Engine, collider: i32) -> R<Option<i32>> {
    let w = e.world()?;
    let tr = w.transform_of(w.owner(collider)?)?;
    scene::owning_body(&w, tr)
}

/// Layers the given layer collides with (the layer collision matrix row).
pub(super) fn collision_mask(e: &Engine, layer: u32) -> R<u32> {
    let (f, _) = auto::static_fields(e, "UnityEngine.Physics")?;
    Ok(scene::layer_filter(&f, layer))
}

pub(super) fn ignore_collision(e: &Engine, a: i32, b: i32, ignore: bool) -> R<()> {
    let pair = (a.min(b), a.max(b));
    if ignore { ignored_pairs()?.insert(pair); } else { ignored_pairs()?.remove(&pair); }
    if let Some(d) = lock(e)?.as_mut() {
        d.world.set_pair_ignored(a as u32, b as u32, ignore);
    }
    Ok(())
}

fn lock(e: &Engine) -> R<MutexGuard<'_, Option<Dynamics>>> {
    e.dynamics
        .try_lock()
        .map_err(|_| host("reentrant Unity physics world"))
}

impl Dynamics {
    fn sync(&mut self, e: &Engine, vm: &mut Runtime, settings: &crate::managed::Fields) -> R<()> {
        let actors = scene::actors(e, vm, settings, &mut self.meshes)?;
        let removed: Vec<_> = self
            .bodies
            .keys()
            .filter(|id| !actors.contains_key(id))
            .copied()
            .collect();
        for id in removed {
            self.world.remove(key(id)).map_err(anyhow_err)?;
            self.bodies.remove(&id);
        }
        self.pending.retain(|(id, _)| actors.contains_key(id));
        for (id, mut actor) in actors {
            let observed = actor.desc.pose;
            if let Some(old) = self.bodies.get_mut(&id) {
                if !same(observed, old.published) {
                    self.world
                        .set_pose(old.handle, observed, true)
                        .map_err(anyhow_err)?;
                    old.published = observed;
                }
                actor.desc.pose = old.desc.pose;
                if old.desc != actor.desc || old.colliders != actor.colliders {
                    self.world
                        .upsert(key(id), &actor.desc, &actor.colliders)
                        .map_err(anyhow_err)?;
                    old.desc = actor.desc;
                    old.colliders = actor.colliders;
                }
            } else {
                let handle = self
                    .world
                    .upsert(key(id), &actor.desc, &actor.colliders)
                    .map_err(anyhow_err)?;
                self.bodies.insert(
                    id,
                    Tracked {
                        handle,
                        desc: actor.desc,
                        colliders: actor.colliders,
                        transform: actor.transform,
                        published: observed,
                        kinematic_target: None,
                    },
                );
            }
        }
        Ok(())
    }
    /// Advance one step, returning the velocities the solver started from.
    fn step(&mut self, dt: f32) -> R<events::Motion> {
        for (id, effort) in std::mem::take(&mut self.pending) {
            let Some(b) = self.bodies.get(&id) else {
                continue;
            };
            if b.desc.kind != BodyKind::Dynamic {
                continue;
            }
            let h = b.handle;
            let v = effort.vector;
            let mode = effort.mode;
            let result = if effort.torque {
                match mode {
                    0 | 1 => self
                        .world
                        .torque(h, v * if mode == 0 { dt } else { 1. }, true),
                    2 | 5 => {
                        let state = self.world.state(h).map_err(anyhow_err)?;
                        self.world.set_velocity(
                            h,
                            state.linear_velocity,
                            state.angular_velocity + v * if mode == 5 { dt } else { 1. },
                            true,
                        )
                    }
                    _ => unreachable!(),
                }
            } else {
                let factor = match mode {
                    0 => dt,
                    1 => 1.,
                    2 => b.desc.mass.unwrap_or(1.),
                    5 => b.desc.mass.unwrap_or(1.) * dt,
                    _ => unreachable!(),
                };
                self.world.impulse(h, v * factor, effort.position)
            };
            result.map_err(anyhow_err)?;
        }
        let mut motion = events::Motion::new();
        for (&id, b) in self.bodies.iter().filter(|(_, b)| b.desc.kind != BodyKind::Fixed) {
            let state = self.world.state(b.handle).map_err(anyhow_err)?;
            motion.insert(id, (state.linear_velocity, state.angular_velocity));
        }
        self.world.step_fixed(dt).map_err(anyhow_err)?;
        // Contacts are read from the touching pairs, not the event queue.
        self.world.drain_events();
        Ok(motion)
    }
}

fn prepare<'a>(
    slot: &'a mut Option<Dynamics>,
    e: &Engine,
    vm: &mut Runtime,
    dt: f32,
) -> R<&'a mut Dynamics> {
    let (settings, _) = auto::static_fields(e, "UnityEngine.Physics")?;
    let gravity = settings
        .components("m_Gravity")
        .filter(|s| s.len() == 3)
        .map_or(Vec3::new(0., -9.81, 0.), |s| Vec3::from_slice(&s));
    if slot.is_none() {
        let world = PhysicsWorld::new(
            1,
            WorldConfig {
                gravity,
                fixed_dt: dt,
                ..Default::default()
            },
        )
        .map_err(anyhow_err)?;
        let mut world = world;
        for &(a, b) in ignored_pairs()?.iter() {
            world.set_pair_ignored(a as u32, b as u32, true);
        }
        *slot = Some(Dynamics {
            world,
            bodies: BTreeMap::new(),
            pending: vec![],
            meshes: BTreeMap::new(),
            contacts: Default::default(),
            joints: BTreeMap::new(),
            ground: None,
        });
    }
    let sim = slot.as_mut().unwrap();
    sim.world.configure(gravity, dt).map_err(anyhow_err)?;
    sim.sync(e, vm, &settings)?;
    sim.sync_joints(e, vm)?;
    Ok(sim)
}

pub(crate) fn fixed(e: &Engine, vm: &mut Runtime) -> R<()> {
    if idle(e, vm)? {
        return Ok(());
    }
    if auto::physics_flag(e, vm, "m_AutoSimulation", true)? {
        simulate(e, vm, e.clock()?.fixed_delta)?;
    }
    Ok(())
}

/// Nothing in the scene can move or raise physics events.
fn idle(e: &Engine, vm: &mut Runtime) -> R<bool> {
    let (bodies, simulated) = (!e.world()?.rigidbodies.is_empty(), lock(e)?.is_some());
    Ok(!bodies && !simulated && !events::controllers_trigger(e, vm)?)
}

fn simulate(e: &Engine, vm: &mut Runtime, dt: f32) -> R<()> {
    if idle(e, vm)? {
        return Ok(());
    }
    let mut slot = lock(e)?;
    let sim = prepare(&mut slot, e, vm, dt)?;
    if sim.bodies.is_empty() {
        return Ok(());
    }
    constant_forces(e, sim)?;
    wheels::step(e, vm, sim, dt)?;
    let before = articulation::velocities(sim)?;
    let motion = sim.step(dt)?;
    articulation::publish_step(sim, before, dt)?;
    let mut w = e.world()?;
    let mut poses = Vec::new();
    for b in sim
        .bodies
        .values_mut()
        .filter(|b| b.desc.kind != BodyKind::Fixed)
    {
        let pose = sim.world.state(b.handle).map_err(anyhow_err)?.pose;
        b.kinematic_target = None;
        if pose != b.published {
            b.published = pose;
            let mut depth = 0;
            let mut tr = b.transform;
            while let Some(parent) = w.tr(tr)?.parent {
                tr = parent;
                depth += 1;
            }
            poses.push((depth, b.transform, pose));
        }
    }
    poses.sort_by_key(|&(d, tr, _)| (d, tr));
    for (_, tr, pose) in poses {
        w.set_world_position(tr, pose.translation)?;
        w.set_world_rotation(tr, pose.rotation)?;
    }
    drop(w);
    let events = events::collect(e, vm, sim, &motion)?;
    let broken = sim.broken()?;
    drop(slot);
    events::dispatch(e, vm, events)?;
    joints::release_broken(e, vm, broken)
}

const CLASS_CONSTANT_FORCE: i32 = 75;

/// ConstantForce components push their force, relative force, torque and
/// relative torque (ForceMode.Force) onto the Rigidbody of their
/// GameObject before each simulation step.
fn constant_forces(e: &Engine, sim: &mut Dynamics) -> R<()> {
    let found: Vec<(i32, [Vec3; 4])> = {
        let w = e.world()?;
        let v3 = |f: &crate::managed::Fields, n: &str| f.components(n).filter(|c| c.len() == 3).map_or(Vec3::ZERO, |c| Vec3::new(c[0] as f32, c[1] as f32, c[2] as f32));
        w.order.iter().filter_map(|&id| {
            let o = w.objects.get(&id)?;
            if o.class != CLASS_CONSTANT_FORCE {
                return None;
            }
            let crate::native::world::Kind::Component(c) = &o.kind else { return None };
            if !c.fields.bool("m_Enabled").unwrap_or(c.enabled) || !w.active_in_hierarchy(c.go) {
                return None;
            }
            let body = w.go(c.go).ok()?.components.iter().copied().find(|b| w.objects.get(b).is_some_and(|o| o.class == 54))?;
            Some((body, [v3(&c.fields, "m_Force"), v3(&c.fields, "m_RelativeForce"), v3(&c.fields, "m_Torque"), v3(&c.fields, "m_RelativeTorque")]))
        }).collect()
    };
    for (body, [force, relative_force, torque, relative_torque]) in found {
        let Some(b) = sim.bodies.get(&body) else { continue };
        let rotation = sim.world.state(b.handle).map_err(anyhow_err)?.pose.rotation;
        for (vector, is_torque) in [(force, false), (rotation * relative_force, false), (torque, true), (rotation * relative_torque, true)] {
            if vector != Vec3::ZERO && vector.is_finite() {
                sim.pending.push((body, Effort { vector, mode: 0, torque: is_torque, position: None }));
            }
        }
    }
    Ok(())
}

pub(in crate::native::bind) fn cloth_reaction(e: &Engine, vm: &mut Runtime, collider: i32, vector: Vec3, point: Vec3) -> R<()> {
    let Some(id) = body_of(e, collider)? else {return Ok(())};
    if vector == Vec3::ZERO || !vector.is_finite() || !point.is_finite() {return Ok(())}
    access(e, vm, id, |w, b, pending| {
        if b.desc.kind == BodyKind::Dynamic && b.desc.enabled {
            if pending.len() >= crate::MAX_OBJECTS {return Err(host("pending Unity rigidbody force limit"));}
            pending.push((id, Effort {vector, mode: 1, torque: false, position: Some(point)}));
            w.wake(b.handle).map_err(anyhow_err)?;
        }
        Ok(())
    })
}

fn access<T>(
    e: &Engine,
    vm: &mut Runtime,
    id: i32,
    f: impl FnOnce(&mut PhysicsWorld, &mut Tracked, &mut Vec<(i32, Effort)>) -> R<T>,
) -> R<T> {
    let mut slot = lock(e)?;
    let current = {
        let w = e.world()?;
        let crate::native::world::Kind::Component(c) = &w.obj(id)?.kind else {
            return Err(host("Rigidbody receiver must be a component"));
        };
        let kinematic = if w.obj(id)?.class == crate::native::world::ARTICULATION {
            articulation::kinematic(&w, id)?
        } else {
            c.fields.bool("m_IsKinematic").unwrap_or(false)
        };
        let enabled = w.active_in_hierarchy(c.go);
        slot.as_ref()
            .and_then(|s| s.bodies.get(&id))
            .is_some_and(|b| {
                (b.desc.kind == BodyKind::KinematicPosition) == kinematic
                    && b.desc.enabled == enabled
            })
    };
    if !current {
        prepare(&mut slot, e, vm, e.clock()?.fixed_delta)?;
    }
    let sim = slot.as_mut().unwrap();
    let b = sim
        .bodies
        .get_mut(&id)
        .ok_or_else(|| host("Rigidbody is outside an active physics scene"))?;
    f(&mut sim.world, b, &mut sim.pending)
}
