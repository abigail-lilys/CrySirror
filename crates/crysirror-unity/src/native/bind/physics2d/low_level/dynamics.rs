// SPDX-License-Identifier: MPL-2.0
//! PhysicsCore2D scripting boundary. World IDs are (index+1, generation).
//! A body contains a 32-bit slot, zero-based world and 16-bit generation,
//! wrapped in PhysicsHandle starting with 6000.5. Never alias a recycled ID.
use super::{Engine, R, Runtime, Shared, Value, Vec2, bool_arg, boolean, deref, f32_arg, store};
use crate::native::{
    bind::{
        physics::{member, named},
        register,
    },
    host,
    math::put,
};
use std::collections::BTreeMap;

mod body;
mod composer;
mod definition;
mod phases;
mod safety;
pub(crate) mod settings;
pub(crate) mod watchers;
use body::Body;
pub(crate) use phases::{Phase, run_phase};
#[cfg(test)]
mod tests;

#[derive(Clone, Copy)]
struct Api {
    ns: &'static str,
    ty: &'static str,
}
impl Api {
    fn name(self, ty: &str) -> String {
        format!("{}.{ty}", self.ns)
    }
    fn bind(
        self,
        vm: &mut Runtime,
        e: &Shared,
        method: &str,
        n: usize,
        f: impl Fn(&Engine, &mut Runtime, &[Value]) -> R<Option<Value>> + Send + Sync + 'static,
    ) {
        let Ok(ty) = e.managed_type(vm, self.ty) else {
            return;
        };
        // Don't register later methods on older versions or intercept the IL wrapper.
        if let Ok(m) = vm.find_method(ty.assembly, self.ty, method, n)
            && let Ok(d) = vm.assembly(ty.assembly).and_then(|a| a.method(m.token))
            && !d.signature.has_this
            && d.body.is_none()
            && d.impl_flags & 0x1000 != 0
        {
            let access =
                safety::Access::for_call(vm, ty.assembly, method, d.signature.params.first());
            let f = move |e: &Engine, vm: &mut Runtime, a: &[Value]| {
                if let Some(access) = &access {
                    access.call(e, vm, &a[0], |vm| f(e, vm, a))
                } else {
                    f(e, vm, a)
                }
            };
            #[cfg(test)]
            let f = {
                let label = format!("{}::{method}/{n}", self.ty);
                move |e: &Engine, vm: &mut Runtime, a: &[Value]| {
                    let result = f(e, vm, a)?;
                    tests::record(&label);
                    Ok(result)
                }
            };
            register(vm, e, self.ty, method, n, true, std::sync::Arc::new(f));
        }
    }
    fn out(
        self,
        e: &Engine,
        vm: &mut Runtime,
        ty: &str,
        bytes: &[u8],
        out: &Value,
    ) -> R<Option<Value>> {
        let t = e.managed_type(vm, &self.name(ty))?;
        if vm.unmanaged_size(&t)? != Some(bytes.len()) {
            return Err(host(format!("unexpected {ty} layout")));
        }
        let v = vm.native_value_from_image(&t, bytes)?;
        put(vm, out, v)?;
        Ok(None)
    }
}
fn handle<const N: usize>(vm: &mut Runtime, v: &Value) -> R<[u8; N]> {
    let v = deref(vm, v)?;
    let ty = vm.runtime_type(&v)?;
    vm.native_value_image(&ty, &v)?
        .try_into()
        .map_err(|_| host("unexpected physics handle layout"))
}
fn world_id(vm: &mut Runtime, v: &Value) -> R<u32> {
    Ok(u32::from_le_bytes(handle(vm, v)?))
}
fn body_id(vm: &mut Runtime, v: &Value) -> R<u64> {
    Ok(u64::from_le_bytes(handle(vm, v)?))
}
// Linux 6000.7 Player, PhysicsWorld_GetBodyMaxRotation (0x1be308,
// degrees per step) and PhysicsWorld_GetBodyTimeToSleep (0x1be1d4).
const MAX_ROTATION_DEGREES: f32 = 45.;
const SLEEP_SECONDS: f32 = 0.5;
const DEFAULT_WORLD: u32 = 1 | (1 << 16);

pub(super) struct State {
    api: Option<Api>,
    settings: settings::Settings,
    safety_enabled: bool,
    composers: composer::Store,
    pool: body::pool::Pool,
    project_definitions: BTreeMap<String, Value>,
    worlds: BTreeMap<u32, World>,
    next_world: u32,
    max_worlds: u16,
    free_worlds: Vec<(u16, u16)>,
    next: u32,
    free: Vec<(u32, u16)>,
    bodies: BTreeMap<u64, Body>,
    shapes: body::Shapes,
    joints: body::Joints,
}
impl Default for State {
    fn default() -> Self {
        Self {
            api: None,
            settings: Default::default(),
            safety_enabled: true,
            composers: Default::default(),
            pool: Default::default(),
            project_definitions: BTreeMap::new(),
            worlds: BTreeMap::from([(DEFAULT_WORLD, World::default())]),
            next_world: 2,
            max_worlds: u16::MAX,
            free_worlds: vec![],
            next: 1,
            free: vec![],
            bodies: BTreeMap::new(),
            shapes: Default::default(),
            joints: Default::default(),
        }
    }
}
impl State {
    fn create_world(&mut self, w: World) -> R<u32> {
        let (slot, generation) = match self.free_worlds.pop() {
            Some(pair) => pair,
            None => {
                if self.next_world > u32::from(self.max_worlds) {
                    return Err(host("world handle exhausted"));
                }
                let slot = self.next_world as u16;
                self.next_world += 1;
                (slot, 1)
            }
        };
        let id = u32::from(slot) | (u32::from(generation) << 16);
        self.worlds.insert(id, w);
        Ok(id)
    }
    fn destroy_world(&mut self, id: u32, owner_key: i32) -> bool {
        if id == DEFAULT_WORLD
            || self
                .worlds
                .get(&id)
                .is_none_or(|w| w.slots.owner_key != owner_key)
        {
            return false;
        }
        self.worlds.remove(&id);
        self.shapes.forget_world(id);
        self.joints.forget_world(id);
        let keys: Vec<_> = self
            .bodies
            .iter()
            .filter_map(|(&k, b)| (b.world == id).then_some(k))
            .collect();
        for k in keys {
            self.remove(k);
        }
        if let Some(g) = ((id >> 16) as u16).checked_add(1) {
            self.free_worlds.push((id as u16, g));
        }
        true
    }
    fn add(&mut self, b: Body) -> R<u64> {
        if !self.worlds.contains_key(&b.world) {
            return Err(host("invalid body world"));
        }
        if self.bodies.len() >= crate::MAX_OBJECTS {
            return Err(host("physics body limit"));
        }
        let (slot, generation) = match self.free.pop() {
            Some(id) => id,
            None => {
                let n = self.next;
                self.next = n
                    .checked_add(1)
                    .ok_or_else(|| host("body handle exhausted"))?;
                (n, 1)
            }
        };
        let key = slot as u64 | (((b.world & 0xffff) - 1) as u64) << 32 | (generation as u64) << 48;
        self.bodies.insert(key, b);
        Ok(key)
    }
    fn remove(&mut self, key: u64) -> bool {
        let Some(body) = self.bodies.remove(&key) else {
            return false;
        };
        self.joints.remove_body(key);
        self.shapes.remove_body(body);
        if let Some(g) = ((key >> 48) as u16).checked_add(1) {
            self.free.push((key as u32, g))
        }
        true
    }
    fn world(&mut self, id: u32) -> R<&mut World> {
        self.worlds
            .get_mut(&id)
            .ok_or_else(|| host("invalid physics world"))
    }
    fn body(&mut self, id: u64) -> R<&mut Body> {
        self.bodies
            .get_mut(&id)
            .ok_or_else(|| host("invalid physics body"))
    }
}
#[derive(Default, Clone)]
struct Slots {
    // Per-generation visual selection; independent of owner/user data.
    draw_selected: bool,
    data: [Option<std::sync::Arc<[u8]>>; 2],
    owner_key: i32,
    owner_id: i32,
    callback: Option<crysirror_dotnet::clr::heap::WeakObject>,
}
#[derive(Clone, Copy)]
struct BodyUpdate {
    id: u64,
    position: Vec2,
    rot: Vec2,
    asleep: bool,
}

struct World {
    gate: safety::Gate,
    name: String,
    slots: Slots,
    updates: Vec<BodyUpdate>,
    projection: body::Projection,
    workers: i32,
    draw: definition::Draw,
    simulation: Phase,
    timestamp: f64,
    tween: phases::Tween,
    simulating: bool,
    filter_callbacks: bool,
    pre_callbacks: bool,
    auto_body: bool,
    auto_joint: bool,
    auto_contact: bool,
    auto_trigger: bool,
    gravity: Vec2,
    substeps: i32,
    max_speed: f32,
    bounce: f32,
    bounce_iterations: i32,
    bounce_propagation: bool,
    grouping: bool,
    hit_threshold: f32,
    filter_mode: i32,
    group_mode: i32,
    paused: bool,
    sleeping: bool,
    continuous: bool,
    contact_frequency: f32,
    contact_damping: f32,
    contact_speed: f32,
    recycle_distance: f32,
    warm_start: bool,
    last: f32,
}
impl Default for World {
    fn default() -> Self {
        // Linux 6000.7 PhysicsWorld_GetDefaultDefinition, constructor 0x14a4450.
        Self {
            gate: Default::default(),
            name: String::new(),
            slots: Slots::default(),
            updates: Vec::new(),
            projection: body::Projection::default(),
            workers: definition::workers(64),
            draw: Default::default(),
            simulation: Phase::Fixed,
            timestamp: 0.,
            tween: phases::Tween::default(),
            simulating: false,
            filter_callbacks: false,
            pre_callbacks: false,
            auto_body: false,
            auto_joint: false,
            auto_contact: true,
            auto_trigger: true,
            gravity: Vec2::new(0., -9.81),
            substeps: 4,
            max_speed: 400.,
            bounce: 1.,
            // Zero selects the pre-6000.7 single-pass restitution solver.
            bounce_iterations: 0,
            bounce_propagation: false,
            grouping: true,
            hit_threshold: 1.,
            filter_mode: 0,
            group_mode: 0,
            paused: false,
            sleeping: true,
            continuous: true,
            contact_frequency: 30.,
            contact_damping: 10.,
            contact_speed: 3.,
            recycle_distance: 0.05,
            warm_start: true, // 6000.7 Linux 0x15a68c3, byte 0xb1c
            last: 0.,
        }
    }
}

impl World {
    fn from_definition(e: &Engine, vm: &mut Runtime, v: &Value) -> R<Self> {
        Ok(Self {
            projection: body::Projection::read(e, vm, v)?,
            workers: definition::workers(member(vm, v, "m_SimulationWorkers")?.as_i32()?),
            draw: definition::Draw::read(vm, v)?,
            continuous: bool_arg(&member(vm, v, "m_ContinuousAllowed")?)?,
            // Player 6000.7 Linux 0x15a6835: definitions saturate on creation.
            contact_frequency: f32_arg(&member(vm, v, "m_ContactFrequency")?)?
                .max(0.)
                .min(f32::MAX),
            contact_damping: f32_arg(&member(vm, v, "m_ContactDamping")?)?
                .max(0.)
                .min(f32::MAX),
            contact_speed: f32_arg(&member(vm, v, "m_ContactSpeed")?)?
                .max(0.)
                .min(f32::MAX),
            recycle_distance: body::nonnegative(f32_arg(&member(
                vm,
                v,
                "m_ContactRecycleDistance",
            )?)?)?,
            simulation: Phase::read(member(vm, v, "m_SimulationType")?.as_i32()?)?,
            tween: phases::Tween::read(e, vm, v)?,
            filter_callbacks: bool_arg(&member(vm, v, "m_ContactFilterCallbacks")?)?,
            pre_callbacks: bool_arg(&member(
                vm,
                v,
                if e.since(6000, 7) {
                    "m_PreContactCallbacks"
                } else {
                    "m_PreSolveCallbacks"
                },
            )?)?,
            auto_body: bool_arg(&member(vm, v, "m_AutoBodyUpdateCallbacks")?)?,
            auto_joint: bool_arg(&member(vm, v, "m_AutoJointThresholdCallbacks")?)?,
            // Linux 6000.7 simulation dispatches trigger/contact unconditionally
            // between the optional body (0x14a984d) and joint (0x14aa115) sends.
            auto_contact: e.since(6000, 7) || bool_arg(&member(vm, v, "m_AutoContactCallbacks")?)?,
            auto_trigger: e.since(6000, 7) || bool_arg(&member(vm, v, "m_AutoTriggerCallbacks")?)?,
            gravity: gravity(e, vm, &member(vm, v, "m_Gravity")?)?,
            substeps: substeps(member(vm, v, "m_SimulationSubSteps")?.as_i32()?)?,
            max_speed: speed(f32_arg(&member(vm, v, "m_MaximumLinearSpeed")?)?)?,
            sleeping: bool_arg(&member(vm, v, "m_SleepingAllowed")?)?,
            grouping: e.since(6000, 7) && bool_arg(&member(vm, v, "m_EventGroupingAllowed")?)?,
            bounce_iterations: if e.since(6000, 7) {
                member(vm, v, "m_BounceIterations")?.as_i32()?.clamp(1, 63)
            } else {
                0
            },
            bounce_propagation: e.since(6000, 7)
                && bool_arg(&member(vm, v, "m_BouncePropagation")?)?,
            bounce: bounce(f32_arg(&member(vm, v, "m_BounceThreshold")?)?)?,
            hit_threshold: bounce(f32_arg(&member(vm, v, "m_ContactHitEventThreshold")?)?)?,
            filter_mode: if e.since(6000, 7) {
                mode(member(vm, v, "m_ContactFilterModeOverride")?.as_i32()?)?
            } else {
                0
            },
            group_mode: if e.since(6000, 7) {
                mode(member(vm, v, "m_ContactFilterGroupModeOverride")?.as_i32()?)?
            } else {
                0
            },
            ..World::default()
        })
    }
}
fn gravity(e: &Engine, vm: &mut Runtime, v: &Value) -> R<Vec2> {
    let g = e.layouts.vec2(vm, v)?;
    if !g.is_finite() {
        return Err(host("invalid physics gravity"));
    }
    Ok(g)
}
fn substeps(n: i32) -> R<i32> {
    if !(1..=1024).contains(&n) {
        return Err(host("invalid physics substep count"));
    }
    Ok(n)
}
fn mode(n: i32) -> R<i32> {
    if (0..=2).contains(&n) {
        Ok(n)
    } else {
        Err(host("invalid contact filtering mode"))
    }
}
fn bounce(n: f32) -> R<f32> {
    if n.is_finite() && n >= 0. {
        Ok(n)
    } else {
        Err(host("invalid bounce threshold"))
    }
}
fn speed(n: f32) -> R<f32> {
    if !n.is_finite() || n <= 0. {
        return Err(host("invalid physics speed limit"));
    }
    Ok(n)
}
impl Api {
    fn handles<const N: usize>(
        self,
        e: &Engine,
        vm: &mut Runtime,
        allocator: &Value,
        out: &Value,
        ids: impl Iterator<Item = [u8; N]>,
    ) -> R<Option<Value>> {
        let bytes: Vec<_> = ids.flatten().collect();
        self.buffer(e, vm, allocator, out, &bytes, N)
    }
    fn buffer(
        self,
        e: &Engine,
        vm: &mut Runtime,
        allocator: &Value,
        out: &Value,
        bytes: &[u8],
        stride: usize,
    ) -> R<Option<Value>> {
        self.buffer_with(e, vm, allocator, bytes, stride, |vm, buffer| {
            put(vm, out, buffer)
        })
    }
    fn buffer_with(
        self,
        e: &Engine,
        vm: &mut Runtime,
        allocator: &Value,
        bytes: &[u8],
        stride: usize,
        write: impl FnOnce(&mut Runtime, Value) -> R<()>,
    ) -> R<Option<Value>> {
        use crate::native::bind::collections;
        let p = if bytes.is_empty() {
            0
        } else {
            collections::malloc(
                e,
                vm,
                &[
                    Value::I64(bytes.len() as i64),
                    Value::I32(16),
                    allocator.clone(),
                ],
            )?
            .ok_or_else(|| host("missing physics allocation"))?
            .as_native_int()? as usize
        };
        if p == 0 && !bytes.is_empty() {
            return Err(host("invalid physics allocator"));
        }
        let result = (|| {
            if p != 0 {
                vm.write_native(p, bytes)?;
                // NativeArray.Dispose uses FreeTracked, including for Temp arrays.
                collections::track(e, p)?;
            }
            let buffer = named(
                e,
                vm,
                &format!("{}+PhysicsBuffer", self.ty),
                &[
                    ("m_Buffer", Value::NativeInt(p as isize)),
                    ("m_Size", Value::I32((bytes.len() / stride) as i32)),
                    ("m_Allocator", allocator.clone()),
                ],
            )?;
            write(vm, buffer)?;
            Ok(None)
        })();
        if result.is_err() && p != 0 {
            let mut allocations = crate::native::lock(&e.collection_memory, "Unity allocations")?;
            vm.release_domain_storage(p)?;
            allocations.forget(p);
        }
        result
    }
}
fn world_span(vm: &mut Runtime, v: &Value) -> R<Vec<u32>> {
    let addr = member(vm, v, "begin")?.as_native_int()? as usize;
    let len = member(vm, v, "length")?.as_i32()? as usize;
    if len > u16::MAX as usize {
        return Err(host("invalid world span length"));
    }
    if len == 0 {
        return Ok(Vec::new());
    }
    vm.check_guest_range(addr, len * 4)?;
    Ok(vm
        .read_native(addr, len * 4)?
        .chunks_exact(4)
        .map(|id| u32::from_le_bytes(id.try_into().unwrap()))
        .collect())
}
fn install_names(
    vm: &mut Runtime,
    e: &Shared,
    api: Api,
    allocator: &crate::native::bind::binding_spans::Allocator,
) {
    use crate::native::bind::managed_utf16;
    let Ok(span) = e.managed_type(vm, managed_utf16::SPAN) else {
        return;
    };
    let allocator = allocator.clone();
    // The 6000.7 managed wrapper applies the 64 UTF-16 unit limit, protects
    // surrogate pairs, and supplies World #index when the native name is empty.
    api.bind(
        vm,
        e,
        "PhysicsWorld_GetName_Injected",
        2,
        move |e, vm, a| {
            let id = world_id(vm, &a[0])?;
            // The manager initializes its reserved world at 0x14b681b.
            // Invalid IDs log an error and return an empty native string.
            let name = match store(e)?.dynamics.worlds.get(&id) {
                Some(_) if id == DEFAULT_WORLD => "Default World".to_owned(),
                Some(world) => world.name.clone(),
                None => {
                    e.warn("PhysicsWorld.GetName: invalid world");
                    String::new()
                }
            };
            allocator.write_string(vm, &a[1], &name)?;
            Ok(None)
        },
    );
    api.bind(
        vm,
        e,
        "PhysicsWorld_SetName_Injected",
        3,
        move |e, vm, a| {
            let id = world_id(vm, &a[0])?;
            let name = managed_utf16::read(vm, &a[1], &span, 64)?.unwrap_or_default();
            let key = a[2].as_i32()?;
            // Linux 6000.7 compares the owner key at +0x190 before replacing
            // the native string at +0x160. Rejected writes preserve the name.
            let mut state = store(e)?;
            let Some(world) = state.dynamics.worlds.get_mut(&id) else {
                drop(state);
                e.warn("PhysicsWorld.SetName: invalid world");
                return Ok(None);
            };
            if id == DEFAULT_WORLD {
                drop(state);
                e.warn("PhysicsWorld.SetName: cannot rename the default world");
            } else if world.slots.owner_key == key {
                world.name = name;
            } else {
                drop(state);
                e.warn("PhysicsWorld.SetName: owner key mismatch");
            }
            Ok(None)
        },
    );
}

pub(super) fn install(
    vm: &mut Runtime,
    e: &Shared,
    strings: Option<&crate::native::bind::binding_spans::Allocator>,
) -> bool {
    let api = if e.since(6000, 5) {
        Api {
            ns: "Unity.U2D.Physics",
            ty: "Unity.U2D.Physics.Scripting2D",
        }
    } else {
        Api {
            ns: "UnityEngine.LowLevelPhysics2D",
            ty: "UnityEngine.LowLevelPhysics2D.PhysicsLowLevelScripting2D",
        }
    };
    if e.managed_type(vm, api.ty).is_err() {
        return false;
    }
    // The initial default world precedes the optional project settings asset.
    if e.since(6000, 7)
        && let Ok(mut state) = store(e)
        && let Some(w) = state.dynamics.worlds.get_mut(&DEFAULT_WORLD)
        && w.bounce_iterations == 0
    {
        w.bounce_iterations = 2;
    }
    api.bind(vm, e, "PolygonGeometry_CreatePolygons_Injected", 7, move |e, vm, a| {
        match super::super::geometry::compose(e, vm, a)? {
            Some(bytes) => api.buffer(e, vm, &a[5], &a[6], &bytes, 144),
            None => {
                e.warn("Invalid PolygonGeometry.CreatePolygons input");
                api.buffer(e, vm, &Value::I32(1), &a[6], &[], 144)
            }
        }
    });
    composer::install(vm, e, api);
    body::install(vm, e, api);
    phases::install(vm, e, api);
    definition::install(vm, e, api);
    watchers::install(vm, e, api);
    settings::install(vm, e, api);
    safety::install(vm, e, api);
    if let Some(strings) = strings {
        install_names(vm, e, api, strings);
    }
    for (name, limit) in [
        ("PhysicsWorld_GetBodyMaxRotation", MAX_ROTATION_DEGREES),
        ("PhysicsWorld_GetBodyTimeToSleep", SLEEP_SECONDS),
    ] {
        api.bind(vm, e, name, 0, move |_, _, _| Ok(Some(Value::F32(limit))));
    }
    api.bind(vm, e, "PhysicsWorld_Create_Injected", 2, move |e, vm, a| {
        let w = World::from_definition(e, vm, &a[0])?;
        let id = store(e)?.dynamics.create_world(w)?;
        let result = api.out(e, vm, "PhysicsWorld", &id.to_le_bytes(), &a[1]);
        if result.is_err() {
            store(e)?.dynamics.destroy_world(id, 0);
        }
        result
    });
    api.bind(
        vm,
        e,
        "PhysicsWorld_Destroy_Injected",
        2,
        move |e, vm, a| {
            let id = world_id(vm, &a[0])?;
            let key = a[1].as_i32()?;
            let owned = store(e)?
                .dynamics
                .worlds
                .get(&id)
                .is_some_and(|w| w.slots.owner_key == key);
            if id == DEFAULT_WORLD || !owned {
                return Ok(boolean(false));
            }
            api.dispose_writes(e, vm, id)?;
            Ok(boolean(store(e)?.dynamics.destroy_world(id, key)))
        },
    );
    api.bind(vm, e, "PhysicsWorld_Reset_Injected", 1, move |e, vm, a| {
        let id = world_id(vm, &a[0])?;
        let mut g = store(e)?;
        let s = &mut g.dynamics;
        // Linux 6000.7 0x14b7d50 reinitializes only the empty solver.
        // World identity, configuration and owner survive. Pool generations
        // must not be rewound into aliases of already destroyed handles.
        let Some(w) = s.worlds.get_mut(&id) else {
            e.warn("Cannot reset an invalid PhysicsWorld");
            return Ok(None);
        };
        if s.bodies.values().any(|b| b.world == id) {
            e.warn("A world must be empty before its state can be reset.");
            return Ok(None);
        }
        s.shapes.forget_world(id);
        s.joints.forget_world(id);
        w.updates.clear();
        w.tween.len = 0;
        w.timestamp = 0.;
        w.last = 0.;
        Ok(None)
    });
    api.bind(
        vm,
        e,
        "PhysicsWorld_GetWorlds_Injected",
        2,
        move |e, vm, a| {
            let mut ids: Vec<_> = store(e)?.dynamics.worlds.keys().copied().collect();
            ids.sort_unstable_by_key(|id| *id as u16);
            api.handles(e, vm, &a[0], &a[1], ids.into_iter().map(u32::to_le_bytes))
        },
    );
    api.bind(
        vm,
        e,
        "PhysicsWorld_GetBodies_Injected",
        3,
        move |e, vm, a| {
            let id = world_id(vm, &a[0])?;
            let mut ids: Vec<_> = {
                let mut g = store(e)?;
                g.dynamics.world(id)?;
                g.dynamics
                    .bodies
                    .iter()
                    .filter_map(|(&k, b)| (b.world == id).then_some(k))
                    .collect()
            };
            ids.sort_unstable_by_key(|k| *k as u32);
            api.handles(e, vm, &a[1], &a[2], ids.into_iter().map(u64::to_le_bytes))
        },
    );
    for name in [
        "PhysicsWorld_GetDefaultWorld_Injected",
        "PhysicsGlobal_GetDefaultWorld_Injected",
    ] {
        api.bind(vm, e, name, 1, move |e, vm, a| {
            api.out(e, vm, "PhysicsWorld", &DEFAULT_WORLD.to_le_bytes(), &a[0])
        });
    }
    api.bind(vm, e, "PhysicsWorld_GetWorldCount", 0, |e, _, _| {
        Ok(Some(Value::I32(store(e)?.dynamics.worlds.len() as i32)))
    });
    for op in [
        "IsValid",
        "IsDefaultWorld",
        "IsEmpty",
        "GetGravity",
        "SetGravity",
        "GetContinuousAllowed",
        "SetContinuousAllowed",
        "GetWarmStartingAllowed",
        "SetWarmStartingAllowed",
        "GetContactFrequency",
        "SetContactFrequency",
        "GetContactDamping",
        "SetContactDamping",
        "GetContactSpeed",
        "SetContactSpeed",
        "GetContactRecycleDistance",
        "SetContactRecycleDistance",
        "GetSleepingAllowed",
        "SetSleepingAllowed",
        "GetEventGroupingAllowed",
        "SetEventGroupingAllowed",
        "GetBounceIterations",
        "SetBounceIterations",
        "GetBouncePropagation",
        "SetBouncePropagation",
        "GetBounceThreshold",
        "SetBounceThreshold",
        "GetContactHitEventThreshold",
        "SetContactHitEventThreshold",
        "GetContactFilterModeOverride",
        "SetContactFilterModeOverride",
        "GetContactFilterGroupModeOverride",
        "SetContactFilterGroupModeOverride",
        "GetPaused",
        "SetPaused",
        "GetSimulationSubSteps",
        "SetSimulationSubSteps",
        "GetMaximumLinearSpeed",
        "SetMaximumLinearSpeed",
        "GetLastSimulationDeltaTime",
        "GetAwakeBodyCount",
    ] {
        let n = if op.starts_with("Set") || op == "GetGravity" {
            2
        } else {
            1
        };
        api.bind(
            vm,
            e,
            &format!("PhysicsWorld_{op}_Injected"),
            n,
            move |e, vm, a| {
                let id = world_id(vm, &a[0])?;
                let mut g = store(e)?;
                let s = &mut g.dynamics;
                if op == "IsValid" {
                    return Ok(boolean(s.worlds.contains_key(&id)));
                }
                // 6000.7 Linux 0x14c96f0 / 0x14ddaa0: the switch at
                // world +0xb1d controls the post-solver fast body pass.
                if matches!(
                    op,
                    "GetContactFrequency"
                        | "SetContactFrequency"
                        | "GetContactDamping"
                        | "SetContactDamping"
                        | "GetContactSpeed"
                        | "SetContactSpeed"
                        | "GetContactRecycleDistance"
                        | "SetContactRecycleDistance"
                ) && !s.worlds.contains_key(&id)
                {
                    e.warn("Contact setting access on invalid PhysicsWorld");
                    return Ok(if n == 1 { Some(Value::F32(0.)) } else { None });
                }
                if matches!(
                    op,
                    "GetContinuousAllowed"
                        | "SetContinuousAllowed"
                        | "GetWarmStartingAllowed"
                        | "SetWarmStartingAllowed"
                ) && !s.worlds.contains_key(&id)
                {
                    e.warn("Solver setting access on invalid PhysicsWorld");
                    return Ok(if n == 1 { boolean(false) } else { None });
                }
                if op == "IsDefaultWorld" {
                    return Ok(boolean(id == DEFAULT_WORLD));
                }
                if matches!(
                    op,
                    "GetBounceIterations"
                        | "SetBounceIterations"
                        | "GetBouncePropagation"
                        | "SetBouncePropagation"
                ) && !s.worlds.contains_key(&id)
                {
                    e.warn("Bounce setting access on invalid PhysicsWorld");
                    return Ok(if n == 1 { Some(Value::I32(0)) } else { None });
                }
                let w = s.world(id)?;
                Ok(match op {
                    "IsEmpty" => boolean(!s.bodies.values().any(|b| b.world == id)),
                    "GetAwakeBodyCount" => Some(Value::I32(
                        s.bodies
                            .values()
                            .filter(|b| b.world == id && b.active())
                            .count() as i32,
                    )),
                    "GetEventGroupingAllowed" => boolean(w.grouping),
                    "SetEventGroupingAllowed" => {
                        w.grouping = bool_arg(&a[1])?;
                        None
                    }
                    "GetContactFrequency" => Some(Value::F32(w.contact_frequency)),
                    "GetContactDamping" => Some(Value::F32(w.contact_damping)),
                    "GetContactSpeed" => Some(Value::F32(w.contact_speed)),
                    "SetContactFrequency" | "SetContactDamping" | "SetContactSpeed" => {
                        // Live writes reject invalid values (0x14c68d0, 0x14c6e30, 0x14c7390).
                        let value = f32_arg(&a[1])?;
                        if !value.is_finite() || value < 0. {
                            e.warn("PhysicsWorld contact setting must be finite and non-negative");
                        } else {
                            match op {
                                "SetContactFrequency" => w.contact_frequency = value,
                                "SetContactDamping" => w.contact_damping = value,
                                _ => w.contact_speed = value,
                            }
                        }
                        None
                    }
                    "GetContactRecycleDistance" => Some(Value::F32(w.recycle_distance)),
                    "SetContactRecycleDistance" => {
                        // Player 6000.7 0x14c78f0. Unlike the definition setter,
                        // an invalid write leaves the live distance untouched.
                        let d = f32_arg(&a[1])?;
                        if d >= 0. {
                            w.recycle_distance = d.min(f32::MAX);
                        } else {
                            e.warn("PhysicsWorld.contactRecycleDistance must be non-negative");
                        }
                        None
                    }
                    "GetWarmStartingAllowed" => boolean(w.warm_start),
                    "SetWarmStartingAllowed" => {
                        w.warm_start = bool_arg(&a[1])?;
                        None
                    }
                    "GetContinuousAllowed" => boolean(w.continuous),
                    "SetContinuousAllowed" => {
                        w.continuous = bool_arg(&a[1])?;
                        None
                    }
                    "GetSleepingAllowed" => boolean(w.sleeping),
                    "SetSleepingAllowed" => {
                        let allowed = bool_arg(&a[1])?;
                        let wake = w.sleeping && !allowed;
                        w.sleeping = allowed;
                        if wake {
                            for b in s.bodies.values_mut().filter(|b| b.world == id) {
                                b.wake();
                            }
                        }
                        None
                    }
                    "GetContactHitEventThreshold" => Some(Value::F32(w.hit_threshold)),
                    "SetContactHitEventThreshold" => {
                        w.hit_threshold = bounce(f32_arg(&a[1])?)?;
                        None
                    }
                    "GetBounceIterations" => Some(Value::I32(w.bounce_iterations)),
                    "GetBouncePropagation" => boolean(w.bounce_propagation),
                    "SetBounceIterations" => {
                        // 6000.7 0x14c4d40: live values outside [1,63] are ignored.
                        let count = a[1].as_i32()?;
                        if (1..=63).contains(&count) {
                            w.bounce_iterations = count;
                        } else {
                            e.warn("PhysicsWorld bounce iterations must be in 1..=63");
                        }
                        None
                    }
                    "SetBouncePropagation" => {
                        w.bounce_propagation = bool_arg(&a[1])?;
                        None
                    }
                    "GetBounceThreshold" => Some(Value::F32(w.bounce)),
                    "SetBounceThreshold" => {
                        w.bounce = bounce(f32_arg(&a[1])?)?;
                        None
                    }
                    "GetContactFilterModeOverride" => Some(Value::I32(w.filter_mode)),
                    "GetContactFilterGroupModeOverride" => Some(Value::I32(w.group_mode)),
                    "SetContactFilterModeOverride" => {
                        w.filter_mode = mode(a[1].as_i32()?)?;
                        None
                    }
                    "SetContactFilterGroupModeOverride" => {
                        w.group_mode = mode(a[1].as_i32()?)?;
                        None
                    }
                    "GetPaused" => boolean(w.paused),
                    "SetPaused" => {
                        w.paused = bool_arg(&a[1])?;
                        None
                    }
                    "GetGravity" => {
                        e.layouts.put_vec2(vm, &a[1], w.gravity)?;
                        None
                    }
                    "SetGravity" => {
                        w.gravity = gravity(e, vm, &a[1])?;
                        None
                    }
                    "GetSimulationSubSteps" => Some(Value::I32(w.substeps)),
                    "SetSimulationSubSteps" => {
                        w.substeps = substeps(a[1].as_i32()?)?;
                        None
                    }
                    "GetMaximumLinearSpeed" => Some(Value::F32(w.max_speed)),
                    "SetMaximumLinearSpeed" => {
                        w.max_speed = speed(f32_arg(&a[1])?)?;
                        None
                    }
                    "GetLastSimulationDeltaTime" => Some(Value::F32(w.last)),
                    _ => unreachable!(),
                })
            },
        );
    }
    if !e.since(6000, 5) {
        api.bind(
            vm,
            e,
            "PhysicsWorld_Simulate_Injected",
            3,
            move |e, vm, a| {
                let id = world_id(vm, &a[0])?;
                api.simulate(e, vm, id, f32_arg(&a[1])?, Phase::read(a[2].as_i32()?)?)?;
                Ok(None)
            },
        );
    }
    let reports_invalid = e.since(6000, 7);
    let (method, n) = if e.since(6000, 5) {
        ("PhysicsWorld_Simulate_Injected", 2)
    } else {
        ("PhysicsWorld_SimulateBatch_Injected", 3)
    };
    api.bind(vm, e, method, n, move |e, vm, a| {
        let ids = world_span(vm, &a[0])?;
        let dt = f32_arg(&a[1])?;
        // 6000.7 Linux Player 0x1687100 counts invalid IDs. The managed
        // single-world wrapper discards that count. Older span calls are void.
        let mut invalid = 0;
        for id in ids {
            if !store(e)?.dynamics.worlds.contains_key(&id) {
                invalid += 1;
                continue;
            }
            api.simulate(
                e,
                vm,
                id,
                dt,
                if e.since(6000, 5) {
                    Phase::Script
                } else {
                    Phase::read(a[2].as_i32()?)?
                },
            )?;
        }
        Ok(reports_invalid.then_some(Value::I32(invalid)))
    });
    true
}
