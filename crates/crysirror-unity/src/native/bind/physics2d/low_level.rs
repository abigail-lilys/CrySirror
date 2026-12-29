// SPDX-License-Identifier: MPL-2.0
//! Unity 6000.3+ `UnityEngine.LowLevelPhysics2D` bindings:
//! `PhysicsWorld`, `PhysicsBody`, `PhysicsShape`, `PhysicsJoint`, and
//! `PhysicsLowLevelSettings` over safe CPU 2D body/shape simulation and queries.
use crate::native::{
    Engine, R, Shared,
    bind::on,
    math::{bool_arg, boolean, deref, f32_arg},
};
use crysirror_dotnet::clr::{Runtime, Value};
use glam::Vec2;
use std::collections::BTreeMap;

mod dynamics;
pub(crate) use dynamics::{Phase, run_phase, settings, watchers};

const WORLD_TY: &str = "UnityEngine.LowLevelPhysics2D.PhysicsWorld";
const BODY_TY: &str = "UnityEngine.LowLevelPhysics2D.PhysicsBody";
const SHAPE_TY: &str = "UnityEngine.LowLevelPhysics2D.PhysicsShape";
const JOINT_TY: &str = "UnityEngine.LowLevelPhysics2D.PhysicsJoint";
const SETTINGS_TY: &str = "UnityEngine.LowLevelPhysics2D.PhysicsLowLevelSettings";

#[derive(Clone, Debug)]
struct World2 {
    gravity: Vec2,
    bodies: Vec<u32>,
}

#[derive(Clone, Debug)]
struct Body2 {
    world: u32,
    body_type: i32, // 0=Dynamic, 1=Kinematic, 2=Static
    position: Vec2,
    rotation: f32,
    linear_velocity: Vec2,
    angular_velocity: f32,
    mass: f32,
    gravity_scale: f32,
    awake: bool,
    force: Vec2,
    torque: f32,
}

#[derive(Clone, Debug)]
enum Geom2 {
    Circle { center: Vec2, radius: f32 },
    Box { center: Vec2, half: Vec2 },
    Segment { a: Vec2, b: Vec2 },
    Polygon { center: Vec2, radius: f32 },
}

#[derive(Clone, Debug)]
struct Shape2 {
    body: u32,
    geom: Geom2,
    density: f32,
    friction: f32,
    bounciness: f32,
    is_trigger: bool,
}

#[derive(Clone, Debug)]
struct Joint2 {
    _world: u32,
    _body_a: u32,
    _body_b: u32,
}

pub(crate) struct Worlds {
    dynamics: dynamics::State,
    next_world: u32,
    next_body: u32,
    next_shape: u32,
    next_joint: u32,
    default_gravity: Vec2,
    worlds: BTreeMap<u32, World2>,
    bodies: BTreeMap<u32, Body2>,
    shapes: BTreeMap<u32, Shape2>,
    joints: BTreeMap<u32, Joint2>,
}

impl Default for Worlds {
    fn default() -> Self {
        let mut worlds = BTreeMap::new();
        worlds.insert(
            1,
            World2 {
                gravity: Vec2::new(0.0, -9.81),
                bodies: Vec::new(),
            },
        );
        Self {
            dynamics: Default::default(),
            next_world: 2,
            next_body: 1,
            next_shape: 1,
            next_joint: 1,
            default_gravity: Vec2::new(0.0, -9.81),
            worlds,
            bodies: BTreeMap::new(),
            shapes: BTreeMap::new(),
            joints: BTreeMap::new(),
        }
    }
}

fn store(e: &Engine) -> R<std::sync::MutexGuard<'_, Worlds>> {
    crate::native::lock(&e.low_level_physics2d, "low level physics2d")
}

fn decode_handle(vm: &mut Runtime, v: &Value) -> R<u32> {
    match deref(vm, v)? {
        Value::Struct(s) => {
            let ty = s.ty.clone();
            let bytes = vm.native_value_image(&ty, &Value::Struct(s))?;
            if bytes.len() >= 4 {
                return Ok(u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]));
            }
            Ok(0)
        }
        Value::I32(n) => Ok(n as u32),
        Value::I64(n) => Ok(n as u32),
        Value::NativeInt(n) => Ok(n as u32),
        _ => Ok(0),
    }
}

fn encode_handle(e: &Engine, vm: &mut Runtime, type_name: &str, id: u32) -> R<Value> {
    if let Some(ty) = e.managed_type_if_loaded(vm, type_name)? {
        if let Some(size) = vm.unmanaged_size(&ty)?
            && size >= 4
        {
            let mut bytes = vec![0u8; size];
            bytes[..4].copy_from_slice(&id.to_le_bytes());
            return vm.native_value_from_image(&ty, &bytes);
        }
    }
    Ok(Value::I32(id as i32))
}

fn point_in_shape(body: &Body2, shape: &Shape2, world_point: Vec2) -> bool {
    let (s, c) = (-body.rotation).sin_cos();
    let d = world_point - body.position;
    let local = Vec2::new(d.x * c - d.y * s, d.x * s + d.y * c);
    match shape.geom {
        Geom2::Circle { center, radius } | Geom2::Polygon { center, radius } => {
            local.distance_squared(center) <= radius * radius
        }
        Geom2::Box { center, half } => {
            let q = (local - center).abs();
            q.x <= half.x && q.y <= half.y
        }
        Geom2::Segment { a, b } => {
            let ab = b - a;
            let len2 = ab.length_squared().max(1e-8);
            let t = ((local - a).dot(ab) / len2).clamp(0.0, 1.0);
            local.distance_squared(a + ab * t) <= 1e-4
        }
    }
}

fn ray_hit_shape(body: &Body2, shape: &Shape2, origin: Vec2, dir: Vec2, max_dist: f32) -> Option<f32> {
    let (s, c) = (-body.rotation).sin_cos();
    let rot = |v: Vec2| Vec2::new(v.x * c - v.y * s, v.x * s + v.y * c);
    let ro = rot(origin - body.position);
    let rd = rot(dir);
    let len = rd.length();
    if len <= 1e-6 {
        return None;
    }
    let rd = rd / len;
    match shape.geom {
        Geom2::Circle { center, radius } | Geom2::Polygon { center, radius } => {
            let oc = ro - center;
            let b = oc.dot(rd);
            let c_term = oc.length_squared() - radius * radius;
            let disc = b * b - c_term;
            if disc < 0.0 {
                return None;
            }
            let t = -b - disc.sqrt();
            let t = if t >= 0.0 { t } else { -b + disc.sqrt() };
            (t >= 0.0 && t <= max_dist).then_some(t)
        }
        Geom2::Box { center, half } => {
            let min = center - half;
            let max = center + half;
            let mut tmin = 0.0f32;
            let mut tmax = max_dist;
            for axis in 0..2 {
                let (o, d, lo, hi) = if axis == 0 {
                    (ro.x, rd.x, min.x, max.x)
                } else {
                    (ro.y, rd.y, min.y, max.y)
                };
                if d.abs() < 1e-6 {
                    if o < lo || o > hi {
                        return None;
                    }
                } else {
                    let mut t1 = (lo - o) / d;
                    let mut t2 = (hi - o) / d;
                    if t1 > t2 {
                        std::mem::swap(&mut t1, &mut t2);
                    }
                    tmin = tmin.max(t1);
                    tmax = tmax.min(t2);
                    if tmin > tmax {
                        return None;
                    }
                }
            }
            (tmin >= 0.0 && tmin <= max_dist).then_some(tmin)
        }
        Geom2::Segment { a, b } => {
            let v1 = ro - a;
            let v2 = b - a;
            let v3 = Vec2::new(-rd.y, rd.x);
            let dot = v2.dot(v3);
            if dot.abs() < 1e-6 {
                return None;
            }
            let t1 = (v2.x * v1.y - v2.y * v1.x) / dot;
            let t2 = v1.dot(v3) / dot;
            (t1 >= 0.0 && t1 <= max_dist && (0.0..=1.0).contains(&t2)).then_some(t1)
        }
    }
}

pub(super) fn install(
    vm: &mut Runtime,
    e: &Shared,
    strings: Option<&crate::native::bind::binding_spans::Allocator>,
) {
    if !e.since(6000, 0) {
        return;
    }

    // In shipping modules PhysicsWorld and PhysicsBody are managed wrappers.
    // Let their IL validate inputs and select the actual static injected ABI.
    if dynamics::install(vm, e, strings) {
        return;
    }

    // ---- PhysicsLowLevelSettings ----
    on(vm, e, SETTINGS_TY, &["get_defaultGravity", "get_defaultGravity_Injected"], 0, true, |e, vm, _| {
        let g = store(e)?.default_gravity;
        e.layouts.new_vec2(vm, g).map(Some)
    });
    on(vm, e, SETTINGS_TY, &["get_defaultGravity_Injected"], 1, true, |e, vm, a| {
        let g = store(e)?.default_gravity;
        e.layouts.put_vec2(vm, &a[0], g)?;
        Ok(None)
    });
    on(vm, e, SETTINGS_TY, &["set_defaultGravity", "set_defaultGravity_Injected"], 1, true, |e, vm, a| {
        store(e)?.default_gravity = e.layouts.vec2(vm, &a[0])?;
        Ok(None)
    });
    on(vm, e, SETTINGS_TY, &["get_defaultWorld"], 0, true, |e, vm, _| {
        encode_handle(e, vm, WORLD_TY, 1).map(Some)
    });

    // ---- PhysicsWorld ----
    on(vm, e, WORLD_TY, &["get_defaultWorld"], 0, true, |e, vm, _| {
        encode_handle(e, vm, WORLD_TY, 1).map(Some)
    });
    for arity in [0usize, 1] {
        on(vm, e, WORLD_TY, &["Create", "Create_Injected"], arity, true, |e, vm, _| {
            let id = {
                let mut s = store(e)?;
                let id = s.next_world;
                s.next_world = s.next_world.wrapping_add(1).max(2);
                let gravity = s.default_gravity;
                s.worlds.insert(
                    id,
                    World2 {
                        gravity,
                        bodies: Vec::new(),
                    },
                );
                id
            };
            encode_handle(e, vm, WORLD_TY, id).map(Some)
        });
    }
    on(vm, e, WORLD_TY, &["Destroy", "Destroy_Injected"], 1, true, |e, vm, a| {
        let id = decode_handle(vm, &a[0])?;
        if id > 1 {
            let mut s = store(e)?;
            if let Some(w) = s.worlds.remove(&id) {
                for b in w.bodies {
                    s.bodies.remove(&b);
                    s.shapes.retain(|_, sh| sh.body != b);
                }
            }
        }
        Ok(None)
    });
    on(vm, e, WORLD_TY, &["get_isValid", "IsValid"], 1, true, |e, vm, a| {
        let id = decode_handle(vm, &a[0])?;
        Ok(boolean(store(e)?.worlds.contains_key(&id)))
    });
    on(vm, e, WORLD_TY, &["get_isValid"], 0, false, |e, vm, a| {
        let id = decode_handle(vm, &a[0])?;
        Ok(boolean(store(e)?.worlds.contains_key(&id)))
    });
    on(vm, e, WORLD_TY, &["get_gravity", "get_gravity_Injected"], 0, false, |e, vm, a| {
        let id = decode_handle(vm, &a[0])?;
        let g = store(e)?.worlds.get(&id).map_or(Vec2::new(0.0, -9.81), |w| w.gravity);
        e.layouts.new_vec2(vm, g).map(Some)
    });
    on(vm, e, WORLD_TY, &["set_gravity", "set_gravity_Injected"], 1, false, |e, vm, a| {
        let id = decode_handle(vm, &a[0])?;
        let g = e.layouts.vec2(vm, &a[1])?;
        if let Some(w) = store(e)?.worlds.get_mut(&id) {
            w.gravity = g;
        }
        Ok(None)
    });
    on(vm, e, WORLD_TY, &["Simulate", "Simulate_Injected"], 1, false, |e, vm, a| {
        let id = decode_handle(vm, &a[0])?;
        let dt = f32_arg(&a[1])?.max(0.0);
        if dt > 0.0 {
            let mut s = store(e)?;
            if let Some(w) = s.worlds.get(&id).cloned() {
                for bid in w.bodies {
                    if let Some(b) = s.bodies.get_mut(&bid)
                        && b.awake
                    {
                        if b.body_type == 0 {
                            // Dynamic body symplectic Euler step.
                            let inv_m = if b.mass > 1e-6 { 1.0 / b.mass } else { 0.0 };
                            b.linear_velocity += (w.gravity * b.gravity_scale + b.force * inv_m) * dt;
                            b.angular_velocity += b.torque * inv_m * dt;
                            b.position += b.linear_velocity * dt;
                            b.rotation += b.angular_velocity * dt;
                            b.force = Vec2::ZERO;
                            b.torque = 0.0;
                        } else if b.body_type == 1 {
                            b.position += b.linear_velocity * dt;
                            b.rotation += b.angular_velocity * dt;
                        }
                    }
                }
            }
        }
        Ok(None)
    });
    for arity in [1usize, 2] {
        on(vm, e, WORLD_TY, &["OverlapPoint", "OverlapPoint_Injected"], arity, false, |e, vm, a| {
            let wid = decode_handle(vm, &a[0])?;
            let pt = e.layouts.vec2(vm, &a[1])?;
            let hit_shape = {
                let s = store(e)?;
                s.shapes
                    .iter()
                    .find(|(_, sh)| {
                        s.bodies
                            .get(&sh.body)
                            .is_some_and(|b| b.world == wid && point_in_shape(b, sh, pt))
                    })
                    .map(|(&sid, _)| sid)
                    .unwrap_or(0)
            };
            encode_handle(e, vm, SHAPE_TY, hit_shape).map(Some)
        });
    }
    for arity in [3usize, 4] {
        on(vm, e, WORLD_TY, &["Raycast", "Raycast_Injected"], arity, false, |e, vm, a| {
            let wid = decode_handle(vm, &a[0])?;
            let origin = e.layouts.vec2(vm, &a[1])?;
            let dir = e.layouts.vec2(vm, &a[2])?;
            let max_dist = f32_arg(&a[3])?.max(0.0);
            let best = {
                let s = store(e)?;
                let mut closest: Option<(f32, u32)> = None;
                for (&sid, sh) in &s.shapes {
                    if let Some(b) = s.bodies.get(&sh.body)
                        && b.world == wid
                        && let Some(t) = ray_hit_shape(b, sh, origin, dir, max_dist)
                        && closest.is_none_or(|(best_t, _)| t < best_t)
                    {
                        closest = Some((t, sid));
                    }
                }
                closest.map_or(0, |(_, sid)| sid)
            };
            encode_handle(e, vm, SHAPE_TY, best).map(Some)
        });
    }

    // ---- PhysicsBody ----
    for arity in [1usize, 2] {
        on(vm, e, BODY_TY, &["Create", "Create_Injected"], arity, true, |e, vm, a| {
            let wid = decode_handle(vm, &a[0])?.max(1);
            let bid = {
                let mut s = store(e)?;
                let bid = s.next_body;
                s.next_body = s.next_body.wrapping_add(1).max(1);
                s.bodies.insert(
                    bid,
                    Body2 {
                        world: wid,
                        body_type: 0,
                        position: Vec2::ZERO,
                        rotation: 0.0,
                        linear_velocity: Vec2::ZERO,
                        angular_velocity: 0.0,
                        mass: 1.0,
                        gravity_scale: 1.0,
                        awake: true,
                        force: Vec2::ZERO,
                        torque: 0.0,
                    },
                );
                if let Some(w) = s.worlds.get_mut(&wid) {
                    w.bodies.push(bid);
                }
                bid
            };
            encode_handle(e, vm, BODY_TY, bid).map(Some)
        });
    }
    on(vm, e, BODY_TY, &["Destroy", "Destroy_Injected"], 0, false, |e, vm, a| {
        let bid = decode_handle(vm, &a[0])?;
        let mut s = store(e)?;
        if let Some(b) = s.bodies.remove(&bid) {
            if let Some(w) = s.worlds.get_mut(&b.world) {
                w.bodies.retain(|&x| x != bid);
            }
            s.shapes.retain(|_, sh| sh.body != bid);
        }
        Ok(None)
    });
    on(vm, e, BODY_TY, &["get_isValid"], 0, false, |e, vm, a| {
        let bid = decode_handle(vm, &a[0])?;
        Ok(boolean(store(e)?.bodies.contains_key(&bid)))
    });
    on(vm, e, BODY_TY, &["get_position", "get_position_Injected"], 0, false, |e, vm, a| {
        let bid = decode_handle(vm, &a[0])?;
        let pos = store(e)?.bodies.get(&bid).map_or(Vec2::ZERO, |b| b.position);
        e.layouts.new_vec2(vm, pos).map(Some)
    });
    on(vm, e, BODY_TY, &["set_position", "set_position_Injected"], 1, false, |e, vm, a| {
        let bid = decode_handle(vm, &a[0])?;
        let pos = e.layouts.vec2(vm, &a[1])?;
        if let Some(b) = store(e)?.bodies.get_mut(&bid) {
            b.position = pos;
        }
        Ok(None)
    });
    on(vm, e, BODY_TY, &["get_linearVelocity", "get_linearVelocity_Injected"], 0, false, |e, vm, a| {
        let bid = decode_handle(vm, &a[0])?;
        let v = store(e)?.bodies.get(&bid).map_or(Vec2::ZERO, |b| b.linear_velocity);
        e.layouts.new_vec2(vm, v).map(Some)
    });
    on(vm, e, BODY_TY, &["set_linearVelocity", "set_linearVelocity_Injected"], 1, false, |e, vm, a| {
        let bid = decode_handle(vm, &a[0])?;
        let v = e.layouts.vec2(vm, &a[1])?;
        if let Some(b) = store(e)?.bodies.get_mut(&bid) {
            b.linear_velocity = v;
        }
        Ok(None)
    });
    for (get, set, kind) in [
        ("get_rotation", "set_rotation", 0u8),
        ("get_angularVelocity", "set_angularVelocity", 1),
        ("get_mass", "set_mass", 2),
        ("get_gravityScale", "set_gravityScale", 3),
    ] {
        on(vm, e, BODY_TY, &[get], 0, false, move |e, vm, a| {
            let bid = decode_handle(vm, &a[0])?;
            let val = store(e)?.bodies.get(&bid).map_or(0.0, |b| match kind {
                0 => b.rotation,
                1 => b.angular_velocity,
                2 => b.mass,
                _ => b.gravity_scale,
            });
            Ok(Some(Value::F32(val)))
        });
        on(vm, e, BODY_TY, &[set], 1, false, move |e, vm, a| {
            let bid = decode_handle(vm, &a[0])?;
            let val = f32_arg(&a[1])?;
            if let Some(b) = store(e)?.bodies.get_mut(&bid) {
                match kind {
                    0 => b.rotation = val,
                    1 => b.angular_velocity = val,
                    2 => b.mass = val.max(0.0),
                    _ => b.gravity_scale = val,
                }
            }
            Ok(None)
        });
    }
    on(vm, e, BODY_TY, &["get_bodyType"], 0, false, |e, vm, a| {
        let bid = decode_handle(vm, &a[0])?;
        Ok(Some(Value::I32(store(e)?.bodies.get(&bid).map_or(0, |b| b.body_type))))
    });
    on(vm, e, BODY_TY, &["set_bodyType"], 1, false, |e, vm, a| {
        let bid = decode_handle(vm, &a[0])?;
        let t = a[1].as_i32()?;
        if let Some(b) = store(e)?.bodies.get_mut(&bid) {
            b.body_type = t;
        }
        Ok(None)
    });
    on(vm, e, BODY_TY, &["get_isAwake"], 0, false, |e, vm, a| {
        let bid = decode_handle(vm, &a[0])?;
        Ok(boolean(store(e)?.bodies.get(&bid).is_some_and(|b| b.awake)))
    });
    on(vm, e, BODY_TY, &["Wake"], 0, false, |e, vm, a| {
        let bid = decode_handle(vm, &a[0])?;
        if let Some(b) = store(e)?.bodies.get_mut(&bid) {
            b.awake = true;
        }
        Ok(None)
    });
    on(vm, e, BODY_TY, &["Sleep"], 0, false, |e, vm, a| {
        let bid = decode_handle(vm, &a[0])?;
        if let Some(b) = store(e)?.bodies.get_mut(&bid) {
            b.awake = false;
        }
        Ok(None)
    });
    on(vm, e, BODY_TY, &["ApplyForce", "ApplyForce_Injected"], 2, false, |e, vm, a| {
        let bid = decode_handle(vm, &a[0])?;
        let f = e.layouts.vec2(vm, &a[1])?;
        if let Some(b) = store(e)?.bodies.get_mut(&bid) {
            b.force += f;
            b.awake = true;
        }
        Ok(None)
    });
    on(vm, e, BODY_TY, &["ApplyLinearImpulse", "ApplyLinearImpulse_Injected"], 2, false, |e, vm, a| {
        let bid = decode_handle(vm, &a[0])?;
        let imp = e.layouts.vec2(vm, &a[1])?;
        if let Some(b) = store(e)?.bodies.get_mut(&bid) {
            let inv_m = if b.mass > 1e-6 { 1.0 / b.mass } else { 0.0 };
            b.linear_velocity += imp * inv_m;
            b.awake = true;
        }
        Ok(None)
    });
    on(vm, e, BODY_TY, &["ApplyTorque"], 2, false, |e, vm, a| {
        let bid = decode_handle(vm, &a[0])?;
        let t = f32_arg(&a[1])?;
        if let Some(b) = store(e)?.bodies.get_mut(&bid) {
            b.torque += t;
            b.awake = true;
        }
        Ok(None)
    });

    // ---- PhysicsShape ----
    for (name, kind) in [
        ("CreateCircle", 0u8),
        ("CreateBox", 1),
        ("CreateCapsule", 2),
        ("CreatePolygon", 3),
        ("CreateSegment", 4),
    ] {
        for arity in [2usize, 3] {
            on(vm, e, SHAPE_TY, &[name, &format!("{name}_Injected")], arity, true, move |e, vm, a| {
                let bid = decode_handle(vm, &a[0])?;
                let geom = match kind {
                    0 => {
                        let radius = f32_arg(&a[1]).unwrap_or(0.5).max(1e-4);
                        Geom2::Circle { center: Vec2::ZERO, radius }
                    }
                    1 => {
                        let size = e.layouts.vec2(vm, &a[1]).unwrap_or(Vec2::ONE);
                        Geom2::Box { center: Vec2::ZERO, half: (size * 0.5).max(Vec2::splat(1e-4)) }
                    }
                    4 => {
                        let a_pt = e.layouts.vec2(vm, &a[1]).unwrap_or(Vec2::ZERO);
                        let b_pt = if a.len() > 2 {
                            e.layouts.vec2(vm, &a[2]).unwrap_or(Vec2::X)
                        } else {
                            Vec2::X
                        };
                        Geom2::Segment { a: a_pt, b: b_pt }
                    }
                    _ => Geom2::Polygon { center: Vec2::ZERO, radius: 0.5 },
                };
                let sid = {
                    let mut s = store(e)?;
                    let sid = s.next_shape;
                    s.next_shape = s.next_shape.wrapping_add(1).max(1);
                    s.shapes.insert(
                        sid,
                        Shape2 {
                            body: bid,
                            geom,
                            density: 1.0,
                            friction: 0.4,
                            bounciness: 0.0,
                            is_trigger: false,
                        },
                    );
                    sid
                };
                encode_handle(e, vm, SHAPE_TY, sid).map(Some)
            });
        }
    }
    on(vm, e, SHAPE_TY, &["Destroy", "Destroy_Injected"], 0, false, |e, vm, a| {
        let sid = decode_handle(vm, &a[0])?;
        store(e)?.shapes.remove(&sid);
        Ok(None)
    });
    on(vm, e, SHAPE_TY, &["get_isValid"], 0, false, |e, vm, a| {
        let sid = decode_handle(vm, &a[0])?;
        Ok(boolean(store(e)?.shapes.contains_key(&sid)))
    });
    on(vm, e, SHAPE_TY, &["get_body"], 0, false, |e, vm, a| {
        let sid = decode_handle(vm, &a[0])?;
        let bid = store(e)?.shapes.get(&sid).map_or(0, |s| s.body);
        encode_handle(e, vm, BODY_TY, bid).map(Some)
    });
    on(vm, e, SHAPE_TY, &["TestPoint", "TestPoint_Injected"], 1, false, |e, vm, a| {
        let sid = decode_handle(vm, &a[0])?;
        let pt = e.layouts.vec2(vm, &a[1])?;
        let hit = {
            let s = store(e)?;
            s.shapes
                .get(&sid)
                .and_then(|sh| s.bodies.get(&sh.body).map(|b| point_in_shape(b, sh, pt)))
                .unwrap_or(false)
        };
        Ok(boolean(hit))
    });
    for (get, set, kind) in [
        ("get_density", "set_density", 0u8),
        ("get_friction", "set_friction", 1),
        ("get_bounciness", "set_bounciness", 2),
    ] {
        on(vm, e, SHAPE_TY, &[get], 0, false, move |e, vm, a| {
            let sid = decode_handle(vm, &a[0])?;
            let val = store(e)?.shapes.get(&sid).map_or(0.0, |s| match kind {
                0 => s.density,
                1 => s.friction,
                _ => s.bounciness,
            });
            Ok(Some(Value::F32(val)))
        });
        on(vm, e, SHAPE_TY, &[set], 1, false, move |e, vm, a| {
            let sid = decode_handle(vm, &a[0])?;
            let val = f32_arg(&a[1])?;
            if let Some(s) = store(e)?.shapes.get_mut(&sid) {
                match kind {
                    0 => s.density = val,
                    1 => s.friction = val,
                    _ => s.bounciness = val,
                }
            }
            Ok(None)
        });
    }
    on(vm, e, SHAPE_TY, &["get_isTrigger"], 0, false, |e, vm, a| {
        let sid = decode_handle(vm, &a[0])?;
        Ok(boolean(store(e)?.shapes.get(&sid).is_some_and(|s| s.is_trigger)))
    });
    on(vm, e, SHAPE_TY, &["set_isTrigger"], 1, false, |e, vm, a| {
        let sid = decode_handle(vm, &a[0])?;
        let t = bool_arg(&a[1])?;
        if let Some(s) = store(e)?.shapes.get_mut(&sid) {
            s.is_trigger = t;
        }
        Ok(None)
    });

    // ---- PhysicsJoint ----
    for name in [
        "CreateDistanceJoint",
        "CreateHingeJoint",
        "CreateSliderJoint",
        "CreateWeldJoint",
        "CreateFixedJoint",
    ] {
        for arity in [2usize, 3] {
            on(vm, e, JOINT_TY, &[name, &format!("{name}_Injected")], arity, true, |e, vm, a| {
                let wid = decode_handle(vm, &a[0])?.max(1);
                let ba = decode_handle(vm, &a[1])?;
                let bb = if a.len() > 2 { decode_handle(vm, &a[2])? } else { 0 };
                let jid = {
                    let mut s = store(e)?;
                    let jid = s.next_joint;
                    s.next_joint = s.next_joint.wrapping_add(1).max(1);
                    s.joints.insert(
                        jid,
                        Joint2 {
                            _world: wid,
                            _body_a: ba,
                            _body_b: bb,
                        },
                    );
                    jid
                };
                encode_handle(e, vm, JOINT_TY, jid).map(Some)
            });
        }
    }
    on(vm, e, JOINT_TY, &["Destroy", "Destroy_Injected"], 0, false, |e, vm, a| {
        let jid = decode_handle(vm, &a[0])?;
        store(e)?.joints.remove(&jid);
        Ok(None)
    });
    on(vm, e, JOINT_TY, &["get_isValid"], 0, false, |e, vm, a| {
        let jid = decode_handle(vm, &a[0])?;
        Ok(boolean(store(e)?.joints.contains_key(&jid)))
    });
}
