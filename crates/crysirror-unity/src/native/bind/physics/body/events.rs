// SPDX-License-Identifier: MPL-2.0
//! `OnCollision*`/`OnTrigger*` for the 3D world. Releases from 2022.2 build
//! `Collision` in managed code (`Physics.OnSceneContact`) from native contact
//! records; older ones receive an object whose fields the engine fills.
use super::super::super::{contacts, extras::get_field, text::make_struct};
use super::super::{PHYS, SCENE, on};
use super::*;
use crate::native::world::Kind;
use crysirror_dotnet::clr::{Value, value::{FieldHandle, ManagedByRef}};
use crysirror_physics::{ContactPhase, ContactPoint, Transition};

const CLASS_CONTROLLER: i32 = 143;
const HEADER: &str = "UnityEngine.ContactPairHeader";
const PAIR: &str = "UnityEngine.ContactPair";
const POINT: &str = "UnityEngine.ContactPairPoint";

/// One side of a contact: the collider, its rigidbody, and the motion of
/// that body before the solver ran.
#[derive(Clone, Copy)]
struct Side {
    collider: i32,
    body: Option<i32>,
    linear: Vec3,
    angular: Vec3,
}

pub(super) struct Event {
    phase: ContactPhase,
    sensor: bool,
    sides: [Side; 2],
    /// Normals point toward `sides[0]`.
    points: Vec<ContactPoint>,
}

/// Body velocities on entry to the solver, by body id.
pub(super) type Motion = BTreeMap<i32, (Vec3, Vec3)>;

fn names(sensor: bool) -> [&'static str; 3] {
    [ContactPhase::Enter, ContactPhase::Stay, ContactPhase::Exit].map(|p| contacts::message(p, sensor, false))
}

/// Character controllers enter triggers without any rigidbody in the scene.
pub(super) fn controllers_trigger(e: &Engine, vm: &mut Runtime) -> R<bool> {
    let any = {
        let w = e.world()?;
        w.physics_colliders.iter().any(|id| w.objects.get(id).is_some_and(|o| o.class == CLASS_CONTROLLER))
    };
    Ok(any && contacts::listening(e, vm, &names(true))?)
}

/// `Physics.ContactEvent` has subscribers.
fn contact_event(e: &Engine, vm: &mut Runtime) -> R<bool> {
    let Some(ty) = e.managed_type_if_loaded(vm, PHYS)? else { return Ok(false) };
    let assembly = vm.assembly(ty.assembly)?;
    let token = assembly
        .type_def(ty.token)?
        .fields
        .iter()
        .copied()
        .find(|&t| assembly.field(t).is_ok_and(|f| f.name == "ContactEvent"));
    let Some(token) = token else { return Ok(false) };
    let field = ManagedByRef::Static(FieldHandle::new(ty.assembly, token, ty).into());
    Ok(vm.read_byref(&field).is_ok_and(|v| !v.is_null()))
}

/// Classify this step's contacts and keep those a script can observe.
pub(super) fn collect(e: &Engine, vm: &mut Runtime, sim: &mut Dynamics, motion: &Motion) -> R<Vec<Event>> {
    let transitions = sim.contacts.advance(&sim.world);
    if transitions.is_empty() {
        return Ok(Vec::new());
    }
    let subscribed = contact_event(e, vm)?;
    let collisions = subscribed || contacts::listening(e, vm, &names(false))?;
    let triggers = contacts::listening(e, vm, &names(true))?;
    let mut out = Vec::new();
    for t in transitions {
        if !(if t.sensor { triggers } else { collisions }) {
            continue;
        }
        let Some(sides) = sides(e, sim, &t, motion)? else { continue };
        let name = contacts::message(t.phase, t.sensor, false);
        let mut wanted = subscribed && !t.sensor;
        for side in &sides {
            for go in targets(e, side, t.sensor)? {
                wanted = wanted || contacts::wanted(e, vm, go, name)?;
            }
        }
        if wanted {
            let points = t.shapes.iter().flat_map(|p| sim.world.contact_points(p)).collect();
            out.push(Event { phase: t.phase, sensor: t.sensor, sides, points });
        }
    }
    Ok(out)
}

fn sides(e: &Engine, sim: &Dynamics, t: &Transition, motion: &Motion) -> R<Option<[Side; 2]>> {
    // A collider that left the simulation (destroyed, disabled or on a
    // deactivated object) sends no exit.
    if t.phase == ContactPhase::Exit && !(sim.world.has_tag(t.tags.0) && sim.world.has_tag(t.tags.1)) {
        return Ok(None);
    }
    let w = e.world()?;
    let side = |tag: u32, key: BodyKey| {
        let (collider, owner) = (tag as i32, key.id as i32);
        let (linear, angular) = motion.get(&owner).copied().unwrap_or_default();
        Side { collider, body: (owner != collider).then_some(owner), linear, angular }
    };
    let sides = [side(t.tags.0, t.keys.0), side(t.tags.1, t.keys.1)];
    if sides.iter().any(|s| !w.objects.contains_key(&s.collider)) {
        return Ok(None);
    }
    if t.sensor {
        // Two static colliders never raise trigger events.
        let moves = |s: &Side| s.body.is_some() || w.objects.get(&s.collider).is_some_and(|o| o.class == CLASS_CONTROLLER);
        return Ok(sides.iter().any(moves).then_some(sides));
    }
    if t.phase == ContactPhase::Stay {
        let mut awake = false;
        for key in [t.keys.0, t.keys.1] {
            if let Some(b) = sim.bodies.get(&(key.id as i32)).filter(|b| b.desc.kind == BodyKind::Dynamic) {
                awake |= !sim.world.state(b.handle).map_err(anyhow_err)?.sleeping;
            }
        }
        if !awake {
            return Ok(None);
        }
    }
    Ok(Some(sides))
}

/// GameObjects told about a contact of `side`: triggers reach the collider's
/// object and its rigidbody's; collisions the rigidbody's, if there is one.
fn targets(e: &Engine, side: &Side, sensor: bool) -> R<Vec<i32>> {
    let w = e.world()?;
    let mut out = Vec::with_capacity(2);
    if sensor || side.body.is_none() {
        out.push(w.owner(side.collider)?);
    }
    if let Some(body) = side.body {
        let go = w.owner(body)?;
        if !out.contains(&go) {
            out.push(go);
        }
    }
    Ok(out)
}

pub(super) fn dispatch(e: &Engine, vm: &mut Runtime, events: Vec<Event>) -> R<()> {
    let native = e.managed_type_if_loaded(vm, HEADER)?.is_some();
    let (triggers, collisions): (Vec<_>, Vec<_>) = events.into_iter().partition(|ev| ev.sensor);
    for ev in &triggers {
        let name = contacts::message(ev.phase, true, false);
        for (me, other) in [(0, 1), (1, 0)] {
            let gone = { let w = e.world()?; ev.sides.iter().any(|s| !w.objects.contains_key(&s.collider)) };
            if gone {
                break;
            }
            let arg = e.world()?.wrapper(ev.sides[other].collider)?;
            for go in targets(e, &ev.sides[me], true)? {
                contacts::deliver(e, vm, go, name, &arg)?;
            }
        }
    }
    if collisions.is_empty() {
        return Ok(());
    }
    if native {
        return scene_contact(e, vm, &collisions);
    }
    for ev in &collisions {
        let name = contacts::message(ev.phase, false, false);
        for me in [0, 1] {
            let gone = { let w = e.world()?; ev.sides.iter().any(|s| !w.objects.contains_key(&s.collider)) };
            if gone {
                break;
            }
            for go in targets(e, &ev.sides[me], false)? {
                if contacts::wanted(e, vm, go, name)? {
                    let collision = collision(e, vm, ev, me)?;
                    let root = vm.root(collision)?;
                    contacts::deliver(e, vm, go, name, &Value::Object(root.object()))?;
                }
            }
        }
    }
    Ok(())
}

/// A `Collision` as seen by side `me` (releases before 2022.2).
fn collision(e: &Engine, vm: &mut Runtime, ev: &Event, me: usize) -> R<crysirror_dotnet::clr::ObjectRef> {
    let (this, other) = (ev.sides[me], ev.sides[1 - me]);
    let flip = if me == 0 { 1.0 } else { -1.0 };
    let (this_id, other_id) = {
        let w = e.world()?;
        (w.instance_id(this.collider)?, w.instance_id(other.collider)?)
    };
    let point_ty = e.managed_type(vm, "UnityEngine.ContactPoint")?;
    let (this_ref, other_ref) = { let w = e.world()?; (w.wrapper(this.collider)?, w.wrapper(other.collider)?) };
    let mut points = Vec::with_capacity(ev.points.len());
    for p in &ev.points {
        let point = e.layouts.new_vec3(vm, p.point)?;
        let normal = e.layouts.new_vec3(vm, p.normal * flip)?;
        points.push(make_struct(e, vm, "UnityEngine.ContactPoint", &[
            ("m_Point", point),
            ("m_Normal", normal),
            ("m_ThisColliderInstanceID", Value::I32(this_id)),
            ("m_OtherColliderInstanceID", Value::I32(other_id)),
            ("m_ThisColliderEntityId", Value::I32(this_id)),
            ("m_OtherColliderEntityId", Value::I32(other_id)),
            ("m_ThisCollider", this_ref.clone()),
            ("m_OtherCollider", other_ref.clone()),
            ("m_Separation", Value::F32(p.separation)),
        ])?);
    }
    let count = points.len() as i32;
    let array = {
        let array = vm.new_array(point_ty, points)?;
        vm.root(array)?
    };
    let ty = e.managed_type(vm, "UnityEngine.Collision")?;
    let object = {
        let object = vm.new_object(&ty)?;
        vm.root(object)?
    };
    let impulse: Vec3 = ev.points.iter().map(|p| p.normal * p.normal_impulse).sum();
    let impulse = e.layouts.new_vec3(vm, impulse * flip)?;
    let relative = e.layouts.new_vec3(vm, other.linear - this.linear)?;
    let body = e.world()?.wrapper_opt(other.body);
    let contacts = Value::Object(array.object());
    let fields: Vec<String> = vm
        .instance_fields(&ty)?
        .iter()
        .map(|f| Ok(vm.assembly(f.assembly)?.field(f.token)?.name.clone()))
        .collect::<R<_>>()?;
    for (name, value) in [
        ("m_Impulse", impulse),
        ("m_RelativeVelocity", relative),
        ("m_Rigidbody", body.clone()),
        ("m_Body", body),
        ("m_Collider", other_ref),
        ("m_ContactCount", Value::I32(count)),
        ("m_Contacts", contacts.clone()),
        ("m_LegacyContacts", contacts),
    ] {
        if fields.iter().any(|f| f == name) {
            vm.set_field(object.object(), name, value)?;
        }
    }
    Ok(object.object())
}

/// An object id in the declared type of `field` (`int` or `EntityId`).
fn id_value(e: &Engine, vm: &mut Runtime, record: &str, field: &str, id: Option<i32>) -> R<Value> {
    let raw = match id {
        Some(id) => e.world()?.instance_id(id)?,
        None => 0,
    };
    let empty = make_struct(e, vm, record, &[])?;
    match get_field(vm, &empty, field)? {
        Value::Struct(s) => {
            let size = vm.unmanaged_size(&s.ty)?.ok_or_else(|| host("Unity entity id layout"))?;
            let mut image = vec![0; size];
            image[..4].copy_from_slice(&raw.to_le_bytes());
            vm.native_value_from_image(&s.ty.clone(), &image)
        }
        _ => Ok(Value::I32(raw)),
    }
}

/// The instance id held by an `int` or `EntityId` argument.
fn id_argument(vm: &mut Runtime, v: &Value) -> R<i32> {
    match crate::native::math::deref(vm, v)? {
        Value::Struct(s) => {
            let ty = s.ty.clone();
            let image = vm.native_value_image(&ty, &Value::Struct(s))?;
            let low = image.get(..4).and_then(|b| b.try_into().ok()).ok_or_else(|| host("Unity entity id layout"))?;
            Ok(i32::from_le_bytes(low))
        }
        v => v.as_i32(),
    }
}

fn record(e: &Engine, vm: &mut Runtime, name: &str, values: &[(&str, Value)]) -> R<Vec<u8>> {
    let ty = e.managed_type(vm, name)?;
    let value = make_struct(e, vm, name, values)?;
    vm.native_value_image(&ty, &value)
}

/// Hand the step's contacts to `Physics.OnSceneContact` as native records:
/// headers, then one pair per header, then the points of all pairs.
fn scene_contact(e: &Engine, vm: &mut Runtime, events: &[Event]) -> R<()> {
    let mut size = |name: &str| -> R<usize> {
        let ty = e.managed_type(vm, name)?;
        vm.unmanaged_size(&ty)?.ok_or_else(|| host(format!("{name} layout")))
    };
    let (header, pair, point) = (size(HEADER)?, size(PAIR)?, size(POINT)?);
    let total: usize = events.iter().map(|ev| ev.points.len()).sum();
    let base = vm.allocate_domain_storage(events.len() * (header + pair) + total * point, 16)?;
    let result = fill_records(e, vm, events, base, [header, pair, point]).and_then(|()| {
        let physics = e.managed_type(vm, PHYS)?;
        let method = vm.find_method(physics.assembly, PHYS, "OnSceneContact", 3)?;
        let scene_ty = e.managed_type(vm, SCENE)?;
        let scene = vm.default_value(&scene_ty)?;
        let args = [scene, Value::NativeInt(base as isize), Value::I32(events.len() as i32)];
        crate::native::lifecycle::guarded(e, vm, "Physics.OnSceneContact", |vm| vm.invoke(method, &args))
    });
    vm.release_domain_storage(base)?;
    result.map(|_| ())
}

fn fill_records(e: &Engine, vm: &mut Runtime, events: &[Event], base: usize, [header, pair, point]: [usize; 3]) -> R<()> {
    let pairs = base + events.len() * header;
    let mut next = pairs + events.len() * pair;
    for (i, ev) in events.iter().enumerate() {
        let [a, b] = ev.sides;
        let pair_at = pairs + i * pair;
        let mut bytes = Vec::with_capacity(ev.points.len() * point);
        let mut sum = Vec3::ZERO;
        for p in &ev.points {
            let impulse = p.normal * p.normal_impulse;
            sum += impulse;
            let position = e.layouts.new_vec3(vm, p.point)?;
            let normal = e.layouts.new_vec3(vm, p.normal)?;
            let impulse = e.layouts.new_vec3(vm, impulse)?;
            bytes.extend(record(e, vm, POINT, &[
                ("m_Position", position),
                ("m_Separation", Value::F32(p.separation)),
                ("m_Normal", normal),
                ("m_InternalFaceIndex0", Value::I32(-1)),
                ("m_Impulse", impulse),
                ("m_InternalFaceIndex1", Value::I32(-1)),
            ])?);
        }
        if !bytes.is_empty() {
            vm.write_native(next, &bytes)?;
        }
        let events_flag = match ev.phase {
            ContactPhase::Enter => 0x4,
            ContactPhase::Stay => 0x8,
            ContactPhase::Exit => 0x10,
        };
        let (first, second) = (
            id_value(e, vm, PAIR, "m_ColliderID", Some(a.collider))?,
            id_value(e, vm, PAIR, "m_OtherColliderID", Some(b.collider))?,
        );
        let sum = e.layouts.new_vec3(vm, sum)?;
        let bytes = record(e, vm, PAIR, &[
            ("m_ColliderID", first),
            ("m_OtherColliderID", second),
            ("m_StartPtr", Value::NativeInt(next as isize)),
            ("m_NbPoints", Value::I32(ev.points.len() as i32)),
            ("m_Flags", Value::I32(0x10)),
            ("m_Events", Value::I32(events_flag)),
            ("m_ImpulseSum", sum),
        ])?;
        vm.write_native(pair_at, &bytes)?;
        next += ev.points.len() * point;
        let (first, second) =
            (id_value(e, vm, HEADER, "m_BodyID", a.body)?, id_value(e, vm, HEADER, "m_OtherBodyID", b.body)?);
        // `Collision.relativeVelocity` negates this for the unflipped side.
        let relative = e.layouts.new_vec3(vm, a.linear - b.linear)?;
        let mut velocity = [Value::Null, Value::Null, Value::Null, Value::Null];
        for (slot, v) in velocity.iter_mut().zip([a.linear, a.angular, b.linear, b.angular]) {
            *slot = e.layouts.new_vec3(vm, v)?;
        }
        let [this_linear, this_angular, other_linear, other_angular] = velocity;
        let bytes = record(e, vm, HEADER, &[
            ("m_BodyID", first),
            ("m_OtherBodyID", second),
            ("m_StartPtr", Value::NativeInt(pair_at as isize)),
            ("m_NbPairs", Value::I32(1)),
            ("m_RelativeVelocity", relative),
            ("m_ThisBodyLinearVelocity", this_linear),
            ("m_ThisBodyAngularVelocity", this_angular),
            ("m_OtherBodyLinearVelocity", other_linear),
            ("m_OtherBodyAngularVelocity", other_angular),
        ])?;
        vm.write_native(base + i * header, &bytes)?;
    }
    Ok(())
}

const MODIFIED: &str = "UnityEngine.ModifiableContactPair";

/// The live component a contact shape or actor pointer stands for.
fn shape_component(e: &Engine, pointer: &Value) -> R<Option<i32>> {
    let w = e.world()?;
    Ok(i32::try_from(pointer.as_native_int()?).ok().and_then(|id| w.generation_from_instance_id(id)))
}

pub(super) fn install(vm: &mut Runtime, e: &Shared) {
    for (name, collider) in [("GetColliderByInstanceID", true), ("GetBodyByInstanceID", false)] {
        on(vm, e, PHYS, &[name], 1, true, move |e, vm, a| {
            let id = id_argument(vm, &a[0])?;
            let w = e.world()?;
            let found = w.generation_from_instance_id(id).filter(|g| match w.objects.get(g) {
                Some(o) if matches!(o.kind, Kind::Component(_)) => collider != matches!(o.class, 54 | crate::native::world::ARTICULATION),
                _ => false,
            });
            Ok(Some(w.wrapper_opt(found)))
        });
    }
    // Contact shapes and actors are identified by instance id, so the
    // pointers handed to contact-modification callbacks are those ids.
    for name in ["ResolveShapeToCollider", "ResolveActorToComponent"] {
        on(vm, e, PHYS, &[name], 1, true, |e, _, a| {
            let w = e.world()?;
            let found = i32::try_from(a[0].as_native_int()?).ok().and_then(|id| w.generation_from_instance_id(id));
            Ok(Some(w.wrapper_opt(found)))
        });
    }
    on(vm, e, PHYS, &["ResolveShapeToInstanceID", "ResolveActorToInstanceID"], 1, true, |_, _, a| {
        Ok(Some(Value::I32(a[0].as_native_int()? as i32)))
    });
    // 2021.3 PhysicsManager::Resolve{Collider,Body}InstanceID (Linux
    // d407b0/d407c0) reads the instance id of the object associated with
    // the shape or actor. A static actor can lack a component association.
    for (name, shape) in [("ResolveColliderInstanceID", true), ("ResolveBodyInstanceID", false)] {
        on(vm, e, MODIFIED, &[name], 1, true, move |e, _, a| {
            let w = e.world()?;
            let id = i32::try_from(a[0].as_native_int()?).ok()
                .filter(|handle| w.generation_from_instance_id(*handle)
                    .and_then(|g| w.objects.get(&g))
                    .is_some_and(|obj| if shape {
                        super::super::geometry::collider_class(obj.class)
                    } else {
                        matches!(obj.class, 54 | crate::native::world::ARTICULATION)
                    }))
                .unwrap_or(0);
            Ok(Some(Value::I32(id)))
        });
    }
    // 6000.5 moved these to the contact pair and returns entity ids.
    on(vm, e, MODIFIED, &["ResolveShapeToEntityId", "ResolveActorToEntityId"], 1, true, |_, _, a| Ok(Some(Value::I32(a[0].as_native_int()? as i32))));
    on(vm, e, MODIFIED, &["TranslateTriangleIndex"], 2, true, |_, _, a| Ok(Some(a[1].clone())));
    on(vm, e, PHYS, &["IsShapeTrigger"], 1, true, |e, _, a| {
        let id = shape_component(e, &a[0])?.ok_or_else(|| host("contact shape of a destroyed collider"))?;
        let trigger = crate::native::bind::props::get_num(e, id, "m_IsTrigger", 0.)? != 0.;
        Ok(crate::native::math::boolean(trigger))
    });
    for (name, velocities) in [
        ("GetActorLinearVelocity_Injected", ["get_linearVelocity_Injected", "get_velocity_Injected"]),
        ("GetActorAngularVelocity_Injected", ["get_angularVelocity_Injected", "get_angularVelocity_Injected"]),
    ] {
        let getter = |vm: &Runtime, owner: &str| velocities.iter().find_map(|name| super::super::super::generated_wrappers::shared(vm, e, owner, name, 1, false));
        let (rigid, articulated) = (getter(vm, "UnityEngine.Rigidbody"), getter(vm, "UnityEngine.ArticulationBody"));
        for owner in [PHYS, MODIFIED] {
            let (rigid, articulated) = (rigid.clone(), articulated.clone());
            on(vm, e, owner, &[name], 2, true, move |e, vm, a| {
                // A static actor has no body.
                let Some(id) = shape_component(e, &a[0])? else {
                    e.layouts.put_vec3(vm, &a[1], glam::Vec3::ZERO)?;
                    return Ok(None);
                };
                let (class, body) = { let w = e.world()?; (w.obj(id)?.class, w.wrapper(id)?) };
                let getter = if class == crate::native::world::ARTICULATION { &articulated } else { &rigid };
                match getter {
                    Some(getter) if matches!(class, 54 | crate::native::world::ARTICULATION) => getter(vm, &[body, a[1].clone()]),
                    _ => {
                        e.layouts.put_vec3(vm, &a[1], glam::Vec3::ZERO)?;
                        Ok(None)
                    }
                }
            });
        }
    }
    // The backend keeps the source triangle order when cooking.
    on(vm, e, PHYS, &["TranslateTriangleIndex", "TranslateTriangleIndexFromID"], 2, true, |_, _, a| Ok(Some(a[1].clone())));
    for (name, phase) in [
        ("SendOnCollisionEnter", ContactPhase::Enter),
        ("SendOnCollisionStay", ContactPhase::Stay),
        ("SendOnCollisionExit", ContactPhase::Exit),
    ] {
        on(vm, e, PHYS, &[name], 2, true, move |e, vm, a| {
            let go = {
                let w = e.world()?;
                match w.try_id(&a[0]) {
                    Some(id) => w.owner(id)?,
                    None => return Ok(None),
                }
            };
            contacts::deliver(e, vm, go, contacts::message(phase, false, false), &a[1])?;
            Ok(None)
        });
    }
    for (name, list) in [("ExtractContactsArray", false), ("ExtractContacts", true)] {
        on(vm, e, PAIR, &[name], 2, false, move |e, vm, a| {
            let flipped = crate::native::math::bool_arg(&a[2])?;
            let own = crate::native::math::deref(vm, &a[0])?;
            let start = get_field(vm, &own, "m_StartPtr")?.as_native_int()? as usize;
            let count = get_field(vm, &own, "m_NbPoints")?.as_i32()?.max(0) as usize;
            let (mut this, mut other) = (get_field(vm, &own, "m_ColliderID")?, get_field(vm, &own, "m_OtherColliderID")?);
            if flipped {
                std::mem::swap(&mut this, &mut other);
            }
            let point_ty = e.managed_type(vm, POINT)?;
            let size = vm.unmanaged_size(&point_ty)?.ok_or_else(|| host("contact point layout"))?;
            let mut values = Vec::with_capacity(count);
            for i in 0..count {
                let image = vm.read_native(start + i * size, size)?;
                let p = vm.native_value_from_image(&point_ty, &image)?;
                let mut normal = get_field(vm, &p, "m_Normal")?;
                if flipped {
                    let n = e.layouts.vec3(vm, &normal)?;
                    normal = e.layouts.new_vec3(vm, -n)?;
                }
                let (point, impulse, separation) =
                    (get_field(vm, &p, "m_Position")?, get_field(vm, &p, "m_Impulse")?, get_field(vm, &p, "m_Separation")?);
                values.push(make_struct(e, vm, "UnityEngine.ContactPoint", &[
                    ("m_Point", point),
                    ("m_Normal", normal),
                    ("m_Impulse", impulse),
                    ("m_ThisColliderInstanceID", this.clone()),
                    ("m_OtherColliderInstanceID", other.clone()),
                    ("m_Separation", separation),
                ])?);
            }
            if list {
                vm.list_assign(a[1].as_object()?, values)?;
                return Ok(Some(Value::I32(count as i32)));
            }
            super::super::super::physics2d::fill_buffer(vm, &a[1], values)
        });
    }
    // Force queued since the last step (consumed by it), as a mean over `step`.
    for (names, torque) in [
        (["GetAccumulatedForce", "GetAccumulatedForce_Injected"], false),
        (["GetAccumulatedTorque", "GetAccumulatedTorque_Injected"], true),
    ] {
        on(vm, e, OWNER, &names, 2, false, move |e, vm, a| {
            let id = e.world()?.id(&a[0])?;
            let step = crate::native::math::f32_arg(&a[1])?;
            let total = access(e, vm, id, |w, b, pending| {
                let mass = w.local_mass(b.handle).map_err(anyhow_err)?.mass;
                Ok(pending
                    .iter()
                    .filter(|(body, effort)| *body == id && effort.torque == torque)
                    .map(|(_, effort)| match effort.mode {
                        0 => effort.vector,
                        1 => effort.vector / step,
                        2 => effort.vector * mass / step,
                        _ => effort.vector * mass,
                    })
                    .sum::<Vec3>())
            })?;
            e.layouts.put_vec3(vm, &a[2], if total.is_finite() { total } else { Vec3::ZERO })?;
            Ok(None)
        });
    }
}

#[test]
#[ignore = "2021.3 Linux Mono CoreModule and PhysicsModule"]
fn original_modifiable_pair_instance_ids() -> anyhow::Result<()> {
    use crate::native::bind::core::{add_component, create_game_object};
    let version = std::env::var("UNITY_FRAMEWORK_VERSION")?;
    let dir = std::path::PathBuf::from(std::env::var("UNITY_FRAMEWORK_DIR")?);
    let mut vm = Runtime::with_game_config(Default::default());
    vm.load_assembly(&std::fs::read(dir.join("UnityEngine.CoreModule.dll"))?)?;
    let asm = vm.load_assembly(&std::fs::read(dir.join("UnityEngine.PhysicsModule.dll"))?)?;
    let e = crate::native::session::empty_engine_for_target(&version, [64, 64], Some(24));
    crate::native::bind::install(&mut vm, &e);
    let scene = e.world()?.new_scene("Physics", "Physics.unity", 0);
    e.world()?.active_scene = scene;
    let mut create = |name, body| -> anyhow::Result<_> {
        let go = create_game_object(&e, &mut vm, None, name, false)?;
        let ty = vm.find_type(asm, if body { "UnityEngine.Rigidbody" } else { "UnityEngine.BoxCollider" })?;
        let component = add_component(&e, &mut vm, go, &ty)?;
        Ok(e.world()?.instance_id(component)?)
    };
    let body = create("actor", true)?;
    let first = create("first", false)?;
    let second = create("second", false)?;
    assert!(body != 0 && first != 0 && second != 0 && first != second);
    let pair = make_struct(&e, &mut vm, MODIFIED, &[
        ("actor", Value::NativeInt(body as isize)),
        ("otherActor", Value::NativeInt(0)),
        ("shape", Value::NativeInt(first as isize)),
        ("otherShape", Value::NativeInt(second as isize)),
    ])?;
    for (name, expected) in [
        ("get_colliderInstanceID", first),
        ("get_otherColliderInstanceID", second),
        ("get_bodyInstanceID", body),
        ("get_otherBodyInstanceID", 0),
    ] {
        let getter = vm.find_method(asm, MODIFIED, name, 0)?;
        assert_eq!(vm.invoke(getter, std::slice::from_ref(&pair))?, Some(Value::I32(expected)), "{name}");
    }
    Ok(())
}
