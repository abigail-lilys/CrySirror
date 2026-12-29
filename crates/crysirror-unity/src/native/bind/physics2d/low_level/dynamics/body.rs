// SPDX-License-Identifier: MPL-2.0
//! Free-body motion for the PhysicsCore2D API. The low-level enum differs
//! from Rigidbody2D, and angular velocities here are radians per second.
use super::*;
mod batch;
mod definition;
mod joints;
pub(super) mod pool;
mod shapes;
pub(super) mod transforms;
pub(super) use joints::Joints;
pub(super) use shapes::Shapes;
pub(super) use transforms::Projection;
const DYNAMIC: i32 = 0;
const STATIC: i32 = 2;

#[derive(Clone, Copy)]
struct Mass {
    kg: f32,
    inertia: f32,
    center: Vec2,
}
impl Mass {
    fn read(e: &Engine, vm: &mut Runtime, v: &Value) -> R<Self> {
        Ok(Self {
            kg: f32_arg(&member(vm, v, "m_Mass")?)?,
            inertia: f32_arg(&member(vm, v, "m_RotationalInertia")?)?,
            center: vector(e, vm, v, "m_Center")?,
        })
    }
    fn value(self, api: Api, e: &Engine, vm: &mut Runtime) -> R<Value> {
        let center = e.layouts.new_vec2(vm, self.center)?;
        named(
            e,
            vm,
            &api.name("PhysicsBody+MassConfiguration"),
            &[
                ("m_Mass", Value::F32(self.kg)),
                ("m_RotationalInertia", Value::F32(self.inertia)),
                ("m_Center", center),
            ],
        )
    }
}
fn vector(e: &Engine, vm: &mut Runtime, v: &Value, name: &str) -> R<Vec2> {
    let f = member(vm, v, name)?;
    e.layouts.vec2(vm, &f)
}
fn rotation(e: &Engine, vm: &mut Runtime, v: &Value) -> R<Vec2> {
    let d = vector(e, vm, v, "direction")?;
    if !d.is_finite() || (d.length_squared() - 1.).abs() > 0.0006 {
        return Err(host("invalid physics rotation"));
    }
    Ok(d)
}
fn rotate_value(api: Api, e: &Engine, vm: &mut Runtime, d: Vec2) -> R<Value> {
    let direction = e.layouts.new_vec2(vm, d)?;
    named(
        e,
        vm,
        &api.name("PhysicsRotate"),
        &[("direction", direction)],
    )
}
fn finite(n: f32) -> R<f32> {
    if n.is_finite() {
        Ok(n)
    } else {
        Err(host("non-finite physics value"))
    }
}
pub(super) fn nonnegative(n: f32) -> R<f32> {
    if finite(n)? < 0. {
        return Err(host("negative physics value"));
    }
    Ok(n)
}
fn defaults(api: Api, e: &Engine, vm: &mut Runtime) -> R<Value> {
    // 6000.7 Linux Player PhysicsBody_GetDefaultDefinition 0x15e5a9f.
    // Use named fields so older releases keep their shorter bool groups.
    let mut data = vec![
        ("m_BodyType", Value::I32(STATIC)),
        ("m_TransformWriteMode", Value::I32(1)),
        ("m_Rotation", rotate_value(api, e, vm, Vec2::X)?),
        ("m_GravityScale", Value::F32(1.)),
        ("m_CollisionThreshold", Value::F32(0.5)),
        ("m_SleepThreshold", Value::F32(0.05)),
        ("m_SleepingAllowed", Value::I32(1)),
        ("m_Awake", Value::I32(1)),
        ("m_Enabled", Value::I32(1)),
    ];
    if e.since(6000, 5) {
        data.push(("m_ContactRecyclingAllowed", Value::I32(1)));
        data.push(("m_WorldDrawing", Value::I32(1)));
    }
    if e.since(6000, 7) {
        data.push((
            "m_MassConfiguration",
            Mass {
                kg: 1.,
                center: Vec2::ZERO,
                inertia: 1.,
            }
            .value(api, e, vm)?,
        ));
    }
    named(e, vm, &api.name("PhysicsBodyDefinition"), &data)
}

#[derive(Clone)]
pub(super) struct Body {
    slots: Slots,
    previous: (Vec2, Vec2, bool),
    transform_object: i32,
    transform_write_mode: i32,
    world_drawing: bool,
    draw_target: i32,
    draw_depth: f32,
    pub(super) world: u32,
    shapes: Vec<u64>,
    mass_override: i32,
    configured_mass: Mass,
    kind: i32,
    locks: i32,
    position: Vec2,
    rot: Vec2,
    v: Vec2,
    omega: f32,
    mass: Mass,
    force: Vec2,
    torque: f32,
    gravity: f32,
    drag: f32,
    spin_drag: f32,
    awake: bool,
    enabled: bool,
    can_sleep: bool,
    fast_rotation: bool,
    fast_collisions: bool,
    recycle_contacts: bool,
    collision_threshold: f32,
    sleep_threshold: f32,
    sleep_time: f32,
}
impl Body {
    fn create(e: &Engine, vm: &mut Runtime, world: u32, v: &Value) -> R<Self> {
        let kind = member(vm, v, "m_BodyType")?.as_i32()?;
        let locks = member(vm, v, "m_BodyConstraints")?.as_i32()?;
        let enabled = bool_arg(&member(vm, v, "m_Enabled")?)?;
        let can_sleep = bool_arg(&member(vm, v, "m_SleepingAllowed")?)?;
        let awake = kind != STATIC && (bool_arg(&member(vm, v, "m_Awake")?)? || !can_sleep);
        let position = vector(e, vm, v, "m_Position")?;
        let vel = vector(e, vm, v, "m_LinearVelocity")?;
        let rotation_field = member(vm, v, "m_Rotation")?;
        let rot = rotation(e, vm, &rotation_field)?;
        if !position.is_finite()
            || !vel.is_finite()
            || !(0..=STATIC).contains(&kind)
            || locks & !7 != 0
        {
            return Err(host("invalid physics body definition"));
        }
        let scalar = |name| finite(f32_arg(&member(vm, v, name)?)?);
        let mut b = Self {
            slots: Slots::default(),
            previous: (position, rot, awake),
            transform_object: 0,
            world_drawing: !e.since(6000, 5) || bool_arg(&member(vm, v, "m_WorldDrawing")?)?,
            draw_target: if e.since(6000, 7) {
                member(vm, v, "m_DrawTarget")?.as_i32()?
            } else {
                0
            },
            draw_depth: if e.since(6000, 7) {
                scalar("m_DrawDepth")?
            } else {
                0.
            },
            transform_write_mode: transforms::body_mode(
                member(vm, v, "m_TransformWriteMode")?.as_i32()?,
            )?,
            shapes: Vec::new(),
            mass_override: 0,
            configured_mass: Mass {
                kg: 0.,
                inertia: 0.,
                center: Vec2::ZERO,
            },
            world,
            kind,
            locks,
            position,
            rot,
            v: vel,
            omega: scalar("m_AngularVelocity")?,
            mass: Mass {
                kg: 0.,
                inertia: 0.,
                center: Vec2::ZERO,
            },
            force: Vec2::ZERO,
            torque: 0.,
            gravity: scalar("m_GravityScale")?,
            drag: nonnegative(scalar("m_LinearDamping")?)?,
            spin_drag: nonnegative(scalar("m_AngularDamping")?)?,
            sleep_threshold: nonnegative(scalar("m_SleepThreshold")?)?,
            sleep_time: 0.,
            awake,
            enabled,
            can_sleep,
            fast_rotation: bool_arg(&member(vm, v, "m_FastRotationAllowed")?)?,
            fast_collisions: bool_arg(&member(vm, v, "m_FastCollisionsAllowed")?)?,
            collision_threshold: scalar("m_CollisionThreshold")?,
            recycle_contacts: !e.since(6000, 5)
                || bool_arg(&member(vm, v, "m_ContactRecyclingAllowed")?)?,
        };
        if !awake {
            b.stop()
        }
        if e.since(6000, 7) {
            b.mass_override = member(vm, v, "m_MassOverride")?.as_i32()? & 7;
            let m = Mass::read(e, vm, &member(vm, v, "m_MassConfiguration")?)?;
            nonnegative(m.kg)?;
            nonnegative(m.inertia)?;
            if !m.center.is_finite() {
                return Err(host("invalid configured center of mass"));
            }
            b.configured_mass = m;
            if kind == DYNAMIC {
                b.mass = b.apply_overrides(b.mass);
            }
        }
        Ok(b)
    }
    // 6000.7 Linux 0x15c7619. Preserve the configuration across automatic
    // mass rebuilds. Only locked components replace the shapes' properties.
    fn apply_overrides(&self, mut calculated: Mass) -> Mass {
        let fixed_inertia = self.mass_override & 2 != 0;
        if self.mass_override & 1 != 0 {
            if !fixed_inertia && calculated.kg > 0.0 {
                calculated.inertia *= self.configured_mass.kg / calculated.kg;
            }
            calculated.kg = self.configured_mass.kg;
        }
        if self.mass_override & 4 != 0 {
            let offset = self.configured_mass.center - calculated.center;
            calculated.center = self.configured_mass.center;
            if !fixed_inertia {
                calculated.inertia += calculated.kg * offset.length_squared();
            }
        }
        if fixed_inertia {
            calculated.inertia = self.configured_mass.inertia;
        }
        calculated
    }
    pub(super) fn active(&self) -> bool {
        self.enabled && self.awake && self.kind != STATIC
    }
    fn stop(&mut self) {
        self.v = Vec2::ZERO;
        self.omega = 0.;
        self.clear();
    }
    fn clear(&mut self) {
        self.force = Vec2::ZERO;
        self.torque = 0.;
    }
    pub(super) fn wake(&mut self) {
        if self.kind != STATIC && self.enabled {
            self.awake = true;
            self.sleep_time = 0.;
        }
    }
    fn center(&self) -> Vec2 {
        self.position + self.rot.rotate(self.mass.center)
    }
    fn apply(&mut self, force: Vec2, torque: f32, instant: bool, wake: bool) {
        if self.kind != DYNAMIC || !self.enabled {
            return;
        }
        if wake {
            self.wake()
        }
        if !self.awake {
            return;
        }
        if instant {
            if self.mass.kg > 0. {
                self.v += force / self.mass.kg;
            }
            if self.mass.inertia > 0. {
                self.omega += torque / self.mass.inertia;
            }
            self.constrain()
        } else {
            self.force += force;
            self.torque += torque
        }
    }
    fn constrain(&mut self) {
        if self.locks & 1 != 0 {
            self.v.x = 0.
        }
        if self.locks & 2 != 0 {
            self.v.y = 0.
        }
        if self.locks & 4 != 0 {
            self.omega = 0.
        }
    }
    pub(super) fn integrate(&mut self, gravity: Vec2, max_speed: f32, dt: f32, h: f32) {
        if !self.active() {
            return;
        }
        if self.kind == DYNAMIC {
            self.v /= 1. + h * self.drag;
            self.omega /= 1. + h * self.spin_drag;
            if self.mass.kg > 0. {
                self.v += h * (gravity * self.gravity + self.force / self.mass.kg)
            }
            if self.mass.inertia > 0. {
                self.omega += h * self.torque / self.mass.inertia
            }
        }
        self.constrain();
        self.v = self.v.clamp_length_max(max_speed);
        if !self.fast_rotation {
            let limit = MAX_ROTATION_DEGREES.to_radians() / dt;
            self.omega = self.omega.clamp(-limit, limit)
        }
    }
    pub(super) fn advance(&mut self, h: f32) {
        if !self.active() {
            return;
        }
        let center = self.center() + self.v * h;
        // PhysicsRotate.IntegrateRotation advances a unit complex pair.
        self.rot = (self.rot + self.rot.perp() * (h * self.omega)).normalize();
        self.position = center - self.rot.rotate(self.mass.center);
    }
    pub(super) fn begin_update(&mut self) {
        self.previous = (self.position, self.rot, self.active());
    }
    pub(super) fn update_event(&self, id: u64) -> Option<BodyUpdate> {
        let (pos, rot, active) = self.previous;
        let asleep = active && !self.awake;
        (asleep || pos != self.position || rot != self.rot).then_some(BodyUpdate {
            id,
            position: self.position,
            rot: self.rot,
            asleep,
        })
    }
    pub(super) fn finish(&mut self, w: &World, dt: f32) {
        if !self.active() {
            return;
        }
        self.clear();
        if self.kind == DYNAMIC
            && w.sleeping
            && self.can_sleep
            && self.v.length() + self.omega.abs() * self.mass.center.length() < self.sleep_threshold
        {
            self.sleep_time += dt;
            if self.sleep_time >= SLEEP_SECONDS {
                self.awake = false;
                self.stop()
            }
        } else {
            self.sleep_time = 0.
        }
    }
}

pub(super) fn install(vm: &mut Runtime, e: &Shared, api: Api) {
    batch::install(vm, e, api);
    // Linux 6000.7 0x14f23a0 rejects invalid live thresholds. The managed
    // definition setter independently uses Clamp01. Fast is bit 0x10 in
    // both the permanent and solver body records (0x14f3340).
    for op in [
        "GetCollisionThreshold",
        "SetCollisionThreshold",
        "GetFastCollisionsAllowed",
        "SetFastCollisionsAllowed",
        "GetContactRecyclingAllowed",
        "SetContactRecyclingAllowed",
    ] {
        let get = op.starts_with("Get");
        api.bind(
            vm,
            e,
            &format!("PhysicsBody_{op}_Injected"),
            if get { 1 } else { 2 },
            move |e, vm, a| {
                let key = body_id(vm, &a[0])?;
                let mut g = store(e)?;
                let Some(b) = g.dynamics.bodies.get_mut(&key) else {
                    e.warn("Collision property access on invalid PhysicsBody");
                    return Ok(match op {
                        "GetCollisionThreshold" => Some(Value::F32(0.)),
                        "GetFastCollisionsAllowed" | "GetContactRecyclingAllowed" => boolean(false),
                        _ => None,
                    });
                };
                Ok(match op {
                    "GetCollisionThreshold" => Some(Value::F32(b.collision_threshold)),
                    "SetCollisionThreshold" => {
                        let n = f32_arg(&a[1])?;
                        if (0.0..=1.0).contains(&n) {
                            b.collision_threshold = n;
                        } else {
                            e.warn("PhysicsBody.collisionThreshold must be between 0 and 1");
                        }
                        None
                    }
                    "GetContactRecyclingAllowed" => boolean(b.recycle_contacts),
                    "SetContactRecyclingAllowed" => {
                        b.recycle_contacts = bool_arg(&a[1])?;
                        None
                    }
                    "GetFastCollisionsAllowed" => boolean(b.fast_collisions),
                    "SetFastCollisionsAllowed" => {
                        b.fast_collisions = bool_arg(&a[1])?;
                        None
                    }
                    _ => unreachable!(),
                })
            },
        );
    }
    definition::install(vm, e, api);
    pool::install(vm, e, api);
    shapes::install(vm, e, api);
    transforms::install(vm, e, api);
    joints::install(vm, e, api);
    api.bind(
        vm,
        e,
        "PhysicsBody_GetDefaultDefinition_Injected",
        2,
        move |e, vm, a| {
            let v =
                match settings::project_definition(e, bool_arg(&a[0])?, "PhysicsBodyDefinition")? {
                    Some(snapshot) => snapshot,
                    None => defaults(api, e, vm)?,
                };
            put(vm, &a[1], v)?;
            Ok(None)
        },
    );
    api.bind(vm, e, "PhysicsBody_Create_Injected", 3, move |e, vm, a| {
        let world = world_id(vm, &a[0])?;
        let b = Body::create(e, vm, world, &a[1])?;
        let key = store(e)?.dynamics.add(b)?;
        let result = api.out(e, vm, "PhysicsBody", &key.to_le_bytes(), &a[2]);
        if result.is_err() {
            store(e)?.dynamics.remove(key);
        }
        result
    });
    api.bind(vm, e, "PhysicsBody_Destroy_Injected", 2, |e, vm, a| {
        let key = body_id(vm, &a[0])?;
        let mut g = store(e)?;
        let owner = a[1].as_i32()?;
        Ok(boolean(
            g.dynamics
                .bodies
                .get(&key)
                .is_some_and(|b| b.slots.owner_key == owner)
                && g.dynamics.remove(key),
        ))
    });
    api.bind(vm, e, "PhysicsBody_IsValid_Injected", 1, |e, vm, a| {
        let key = body_id(vm, &a[0])?;
        Ok(boolean(store(e)?.dynamics.bodies.contains_key(&key)))
    });
    api.bind(
        vm,
        e,
        "PhysicsBody_GetWorld_Injected",
        2,
        move |e, vm, a| {
            let key = body_id(vm, &a[0])?;
            let id = store(e)?.dynamics.body(key)?.world;
            api.out(e, vm, "PhysicsWorld", &id.to_le_bytes(), &a[1])
        },
    );
    for prop in [
        "Position",
        "Rotation",
        "Transform",
        "LinearVelocity",
        "LocalCenterOfMass",
        "WorldCenterOfMass",
        "MassConfiguration",
        "TotalForce",
    ] {
        for set in [false, true] {
            if set && prop == "WorldCenterOfMass" {
                continue;
            }
            let op = if set { "Set" } else { "Get" };
            api.bind(
                vm,
                e,
                &format!("PhysicsBody_{op}{prop}_Injected"),
                2,
                move |e, vm, a| {
                    let key = body_id(vm, &a[0])?;
                    let mut g = store(e)?;
                    let b = g.dynamics.body(key)?;
                    if set {
                        let v = &a[1];
                        match prop {
                            "Rotation" => b.rot = rotation(e, vm, v)?,
                            "Transform" => {
                                let p = vector(e, vm, v, "position")?;
                                let rot = rotation(e, vm, &member(vm, v, "rotation")?)?;
                                if !p.is_finite() {
                                    return Err(host("invalid physics transform"));
                                }
                                b.position = p;
                                b.rot = rot;
                            }
                            "MassConfiguration" => {
                                let m = Mass::read(e, vm, v)?;
                                nonnegative(m.kg)?;
                                nonnegative(m.inertia)?;
                                if !m.center.is_finite() {
                                    return Err(host("invalid center of mass"));
                                }
                                if b.mass_override != 0 {
                                    b.configured_mass = m;
                                    g.dynamics.refresh_mass(key)?;
                                } else if b.kind == DYNAMIC {
                                    b.mass = m;
                                }
                            }
                            _ => {
                                let vec = e.layouts.vec2(vm, v)?;
                                if !vec.is_finite() {
                                    return Err(host("invalid physics vector"));
                                }
                                match prop {
                                    "Position" => b.position = vec,
                                    "LocalCenterOfMass" => {
                                        if b.mass_override & 4 != 0 {
                                            b.configured_mass.center = vec;
                                            g.dynamics.refresh_mass(key)?;
                                        } else if b.kind == DYNAMIC {
                                            b.mass.center = vec
                                        }
                                    }
                                    "LinearVelocity" => {
                                        if b.kind != STATIC {
                                            if vec != Vec2::ZERO {
                                                b.wake()
                                            }
                                            b.v = vec
                                        }
                                    }
                                    "TotalForce" => {
                                        if b.kind == DYNAMIC {
                                            b.force = vec
                                        }
                                    }
                                    _ => unreachable!(),
                                }
                            }
                        }
                        if matches!(prop, "Rotation" | "Position" | "Transform") {
                            g.dynamics.invalidate_body(key);
                        }
                    } else {
                        let v = match prop {
                            "Rotation" => rotate_value(api, e, vm, b.rot)?,
                            "Transform" => {
                                let p = e.layouts.new_vec2(vm, b.position)?;
                                let r = rotate_value(api, e, vm, b.rot)?;
                                named(
                                    e,
                                    vm,
                                    &api.name("PhysicsTransform"),
                                    &[("position", p), ("rotation", r)],
                                )?
                            }
                            "MassConfiguration" => b.mass.value(api, e, vm)?,
                            _ => e.layouts.new_vec2(
                                vm,
                                match prop {
                                    "Position" => b.position,
                                    "LocalCenterOfMass" => b.mass.center,
                                    "WorldCenterOfMass" => b.center(),
                                    "LinearVelocity" => b.v,
                                    "TotalForce" => b.force,
                                    _ => unreachable!(),
                                },
                            )?,
                        };
                        put(vm, &a[1], v)?;
                    }
                    Ok(None)
                },
            );
        }
    }
    for op in [
        "LocalPoint",
        "WorldPoint",
        "LocalVector",
        "WorldVector",
        "LocalPointVelocity",
        "WorldPointVelocity",
    ] {
        api.bind(
            vm,
            e,
            &format!("PhysicsBody_Get{op}_Injected"),
            3,
            move |e, vm, a| {
                let key = body_id(vm, &a[0])?;
                let input = e.layouts.vec2(vm, &a[1])?;
                let mut g = store(e)?;
                let b = g.dynamics.body(key)?;
                let result = match op {
                    "LocalPoint" => Vec2::new(b.rot.x, -b.rot.y).rotate(input - b.position),
                    "LocalVector" => Vec2::new(b.rot.x, -b.rot.y).rotate(input),
                    "WorldPoint" => b.rot.rotate(input) + b.position,
                    "WorldVector" => b.rot.rotate(input),
                    "LocalPointVelocity" => {
                        b.v + b.rot.rotate(input - b.mass.center).perp() * b.omega
                    }
                    "WorldPointVelocity" => b.v + (input - b.center()).perp() * b.omega,
                    _ => unreachable!(),
                };
                e.layouts.put_vec2(vm, &a[2], result)?;
                Ok(None)
            },
        );
    }
    for prop in [
        "Mass",
        "RotationalInertia",
        "MassOverride",
        "AngularVelocity",
        "TotalTorque",
        "GravityScale",
        "LinearDamping",
        "AngularDamping",
        "SleepThreshold",
        "Awake",
        "Enabled",
        "SleepingAllowed",
        "FastRotationAllowed",
        "BodyType",
        "BodyConstraints",
    ] {
        api.bind(
            vm,
            e,
            &format!("PhysicsBody_Get{prop}_Injected"),
            1,
            move |e, vm, a| {
                let key = body_id(vm, &a[0])?;
                let mut g = store(e)?;
                let b = g.dynamics.body(key)?;
                Ok(match prop {
                    "Awake" => boolean(b.active()),
                    "Enabled" => boolean(b.enabled),
                    "SleepingAllowed" => boolean(b.can_sleep),
                    "FastRotationAllowed" => boolean(b.fast_rotation),
                    "BodyType" => Some(Value::I32(b.kind)),
                    "BodyConstraints" => Some(Value::I32(b.locks)),
                    "MassOverride" => Some(Value::I32(b.mass_override)),
                    _ => Some(Value::F32(match prop {
                        "Mass" => b.mass.kg,
                        "RotationalInertia" => b.mass.inertia,
                        "AngularVelocity" => b.omega,
                        "TotalTorque" => b.torque,
                        "GravityScale" => b.gravity,
                        "LinearDamping" => b.drag,
                        "AngularDamping" => b.spin_drag,
                        "SleepThreshold" => b.sleep_threshold,
                        _ => unreachable!(),
                    })),
                })
            },
        );
        api.bind(
            vm,
            e,
            &format!("PhysicsBody_Set{prop}_Injected"),
            2,
            move |e, vm, a| {
                let key = body_id(vm, &a[0])?;
                let mut g = store(e)?;
                let b = g.dynamics.body(key)?;
                let v = &a[1];
                match prop {
                    "BodyType" => {
                        let kind = v.as_i32()?;
                        if !(0..=STATIC).contains(&kind) {
                            return Err(host("invalid body type"));
                        }
                        if kind != b.kind {
                            b.kind = kind;
                            b.mass = Mass {
                                kg: 0.,
                                inertia: 0.,
                                center: Vec2::ZERO,
                            };
                            if kind == STATIC {
                                b.stop();
                                b.awake = false
                            } else {
                                b.wake()
                            }
                            g.dynamics.invalidate_body(key);
                            g.dynamics.refresh_mass(key)?;
                        }
                    }
                    "MassOverride" => {
                        let flags = v.as_i32()? & 7;
                        if flags != b.mass_override {
                            b.mass_override = flags;
                            g.dynamics.refresh_mass(key)?;
                        }
                    }
                    "BodyConstraints" => {
                        let mask = v.as_i32()?;
                        if mask & !7 != 0 {
                            return Err(host("invalid body constraints"));
                        }
                        b.locks = mask;
                        b.constrain()
                    }
                    "Awake" => {
                        if bool_arg(v)? {
                            b.wake()
                        } else if b.can_sleep {
                            b.awake = false;
                            b.stop()
                        }
                    }
                    "Enabled" => {
                        let was_enabled = b.enabled;
                        b.enabled = bool_arg(v)?;
                        if b.enabled {
                            b.wake();
                            if !was_enabled {
                                g.dynamics.invalidate_body(key);
                            }
                        } else {
                            b.clear();
                            g.dynamics.invalidate_body(key);
                        }
                    }
                    "SleepingAllowed" => {
                        b.can_sleep = bool_arg(v)?;
                        if !b.can_sleep {
                            b.wake()
                        }
                    }
                    "FastRotationAllowed" => b.fast_rotation = bool_arg(v)?,
                    _ => {
                        let n = finite(f32_arg(v)?)?;
                        match prop {
                            "Mass" => {
                                if b.mass_override & 1 != 0 {
                                    b.configured_mass.kg = nonnegative(n)?;
                                    g.dynamics.refresh_mass(key)?;
                                } else if b.kind == DYNAMIC {
                                    b.mass.kg = nonnegative(n)?
                                }
                            }
                            "RotationalInertia" => {
                                if b.mass_override & 2 != 0 {
                                    b.configured_mass.inertia = nonnegative(n)?;
                                    g.dynamics.refresh_mass(key)?;
                                } else if b.kind == DYNAMIC {
                                    b.mass.inertia = nonnegative(n)?
                                }
                            }
                            "AngularVelocity" => {
                                if b.kind != STATIC && b.locks & 4 == 0 {
                                    if n != 0. {
                                        b.wake()
                                    }
                                    b.omega = n
                                }
                            }
                            "TotalTorque" => {
                                if b.kind == DYNAMIC {
                                    b.torque = n
                                }
                            }
                            "GravityScale" => b.gravity = n,
                            "LinearDamping" => b.drag = nonnegative(n)?,
                            "AngularDamping" => b.spin_drag = nonnegative(n)?,
                            "SleepThreshold" => b.sleep_threshold = nonnegative(n)?,
                            _ => unreachable!(),
                        }
                    }
                }
                Ok(None)
            },
        );
    }
    for op in [
        "Force",
        "ForceToCenter",
        "LinearImpulse",
        "LinearImpulseToCenter",
        "Torque",
        "AngularImpulse",
    ] {
        let point = matches!(op, "Force" | "LinearImpulse");
        api.bind(
            vm,
            e,
            &format!("PhysicsBody_Apply{op}_Injected"),
            if point { 4 } else { 3 },
            move |e, vm, a| {
                let key = body_id(vm, &a[0])?;
                let mut g = store(e)?;
                let b = g.dynamics.body(key)?;
                let (force, turn) = if matches!(op, "Torque" | "AngularImpulse") {
                    (Vec2::ZERO, f32_arg(&a[1])?)
                } else {
                    let f = e.layouts.vec2(vm, &a[1])?;
                    let torque = if point {
                        (e.layouts.vec2(vm, &a[2])? - b.center()).perp_dot(f)
                    } else {
                        0.
                    };
                    (f, torque)
                };
                if !force.is_finite() || !turn.is_finite() {
                    return Err(host("invalid body force"));
                }
                b.apply(
                    force,
                    turn,
                    op.contains("Impulse"),
                    bool_arg(a.last().unwrap())?,
                );
                Ok(None)
            },
        );
    }
    api.bind(vm, e, "PhysicsBody_ClearForces_Injected", 1, |e, vm, a| {
        let key = body_id(vm, &a[0])?;
        store(e)?.dynamics.body(key)?.clear();
        Ok(None)
    });
}
