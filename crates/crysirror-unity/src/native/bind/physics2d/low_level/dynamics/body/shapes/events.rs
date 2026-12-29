// SPDX-License-Identifier: MPL-2.0
//! Contact lifetime belongs to an explicitly simulated world. Keep handles and
//! solver values here; only materialize managed records on a script query.
use super::*;
mod callbacks;

#[derive(Clone, Copy, Default)]
pub(super) struct Sample {
    pub feature: u16,
    pub point: Vec2,
    pub separation: f32,
    pub velocity: f32,
    pub normal_impulse: f32,
    pub tangent_impulse: f32,

    pub total: f32,
    pub persisted: bool,
}

#[derive(Clone, Copy, Default)]
pub(super) struct Manifold {
    pub normal: Vec2,
    pub origin_a: Vec2,
    pub origin_b: Vec2,
    pub rolling: f32,
    pub count: usize,
    pub points: [Sample; 2],
}
impl Manifold {
    fn impact(&self) -> Sample {
        let [a, b] = self.points;
        if self.count > 1
            && b.normal_impulse > 0.
            && (a.normal_impulse <= 0. || b.velocity < a.velocity)
        {
            b
        } else {
            a
        }
    }
}

type Pair = (u64, u64);
#[derive(Clone, Copy)]
struct Touch {
    pair: Pair,
    id: [u8; 12],
    sample: Manifold,
    report: bool,
    seen: bool,
}
// Retain the group membership independently of shape lifetimes. End events
// can arrive after either shape has already been removed from the world.
#[derive(Default)]
struct Membership {
    pairs: BTreeMap<Pair, Pair>,
    counts: BTreeMap<Pair, usize>,
}
impl Membership {
    fn observe(&mut self, pair: Pair, groups: Option<Pair>) -> bool {
        if self.pairs.get(&pair).copied() == groups {
            return groups.is_none();
        }
        self.leave(pair);
        let Some(key) = groups else {
            return true;
        };
        self.pairs.insert(pair, key);
        let n = self.counts.entry(key).or_default();
        *n += 1;
        *n == 1
    }
    fn leave(&mut self, pair: Pair) -> bool {
        let Some(key) = self.pairs.remove(&pair) else {
            return true;
        };
        let n = self.counts.get_mut(&key).expect("active physics group");
        *n -= 1;
        if *n == 0 {
            self.counts.remove(&key);
            true
        } else {
            false
        }
    }
}

#[derive(Default)]
pub(super) struct Journal {
    grouping: bool,
    contact_groups: Membership,
    trigger_groups: Membership,
    invalid: std::collections::BTreeSet<u64>,
    // Shapes clipped at a time of impact form real contacts at the
    // start of the next simulation, before velocities can carry them past.
    pub(super) clipped: std::collections::BTreeSet<Pair>,
    touching: BTreeMap<Pair, Touch>,
    pub(super) references: BTreeMap<Pair, contact::recycle::Reference>,
    by_id: BTreeMap<[u8; 12], Pair>,
    triggers: BTreeMap<Pair, (bool, bool)>,
    began: Vec<(Touch, bool)>,
    ended: Vec<(Touch, bool)>,
    hits: BTreeMap<Pair, Touch>,
    entered: Vec<(Pair, bool)>,
    exited: Vec<(Pair, bool)>,
}

impl Journal {
    pub(super) fn prior(&self) -> impl Iterator<Item = (Pair, &Manifold)> {
        self.touching
            .iter()
            .filter(|(_, t)| !t.seen)
            .map(|(&k, t)| (k, &t.sample))
    }
    pub(super) fn has_pair(&self, pair: Pair) -> bool {
        self.retained(pair)
            || self.triggers.contains_key(&pair)
            || self.triggers.contains_key(&(pair.1, pair.0))
    }
    pub(super) fn solved(&self, pair: Pair) -> bool {
        self.touching.get(&pair).is_some_and(|t| t.seen)
    }
    pub(super) fn retained(&self, pair: Pair) -> bool {
        self.touching.contains_key(&pair)
    }
    pub(super) fn begin(&mut self, first: bool, grouping: bool) {
        self.grouping = grouping;
        if first {
            self.began.clear();
            self.ended.clear();
            self.hits.clear();
            self.entered.clear();
            self.exited.clear();
            // A transform/filter edit or destruction expires the old contact
            // immediately. Its end event is published on the next simulation.
            if !self.invalid.is_empty() {
                for (&(a, b), t) in &mut self.touching {
                    t.seen = !(self.invalid.contains(&a) || self.invalid.contains(&b));
                }
                for (&(a, b), (seen, _)) in &mut self.triggers {
                    *seen = !(self.invalid.contains(&a) || self.invalid.contains(&b));
                }
                self.finish();
                self.invalid.clear();
            }
        }
        for t in self.touching.values_mut() {
            t.seen = false;
            if first {
                for p in &mut t.sample.points[..t.sample.count] {
                    p.total = 0.;
                    p.persisted = true;
                }
            }
        }
        for (seen, _) in self.triggers.values_mut() {
            *seen = false;
        }
    }
    pub(super) fn trigger(&mut self, pair: Pair, report: bool, groups: Option<Pair>) -> R<()> {
        if self.triggers.len() >= crate::MAX_OBJECTS && !self.triggers.contains_key(&pair) {
            return Err(host("physics trigger pair limit"));
        }
        let first = self.trigger_groups.observe(pair, groups.filter(|_| report));
        if self.triggers.insert(pair, (true, report)).is_none() && report {
            self.entered.push((pair, first || !self.grouping));
        }
        Ok(())
    }
    pub(super) fn record(
        &mut self,
        serial: &mut u64,
        pair: Pair,
        mut sample: Manifold,
        report: bool,
        hit: bool,
        groups: Option<Pair>,
    ) -> R<()> {
        let previous = self.touching.get(&pair);
        for point in &mut sample.points[..sample.count] {
            if let Some(old) = previous.and_then(|t| {
                t.sample.points[..t.sample.count]
                    .iter()
                    .find(|q| q.feature == point.feature)
            }) {
                point.persisted = old.persisted;
                point.total = old.total;
            }
            point.total += point.normal_impulse;
        }
        let id = if let Some(t) = self.touching.get(&pair) {
            t.id
        } else {
            if self.touching.len() >= crate::MAX_OBJECTS {
                return Err(host("physics contact limit"));
            }
            // ContactId is not a PhysicsHandle. The index and generation
            // are 32 bits each with the zero-based world at byte 4.
            *serial = serial
                .checked_add(1)
                .ok_or_else(|| host("physics contact IDs exhausted"))?;
            let mut id = [0; 12];
            id[..4].copy_from_slice(&(*serial as u32).to_le_bytes());
            id[4..6].copy_from_slice(&((pair.0 >> 32) as u16).to_le_bytes());
            id[8..].copy_from_slice(&((*serial >> 32) as u32).to_le_bytes());
            self.by_id.insert(id, pair);
            id
        };
        let touch = Touch {
            pair,
            id,
            sample,
            report,
            seen: true,
        };
        let first = self.contact_groups.observe(pair, groups.filter(|_| report));
        if self.touching.insert(pair, touch).is_none() && report {
            self.began.push((touch, first || !self.grouping));
        }
        if hit
            && self
                .hits
                .get(&pair)
                .is_none_or(|old| sample.impact().velocity < old.sample.impact().velocity)
        {
            self.hits.insert(pair, touch);
        }
        Ok(())
    }
    pub(super) fn apply_bounce(&mut self, pair: Pair, index: usize, delta: f32) {
        let contact = self
            .touching
            .get_mut(&pair)
            .expect("bounce follows contact solve");
        let point = &mut contact.sample.points[index];
        point.normal_impulse += delta;
        point.total += delta;
    }
    pub(super) fn finish(&mut self) {
        self.touching.retain(|_, t| {
            if !t.seen {
                self.by_id.remove(&t.id);
                self.references.remove(&t.pair);
                if t.report {
                    let last = self.contact_groups.leave(t.pair);
                    self.ended.push((*t, last || !self.grouping));
                }
            }
            t.seen
        });
        self.triggers.retain(|&k, &mut (seen, report)| {
            if !seen && report {
                let last = self.trigger_groups.leave(k);
                self.exited.push((k, last || !self.grouping));
            }
            seen
        });
    }
}

impl Shapes {
    pub(in super::super) fn invalidate(&mut self, id: u64) {
        if let Some(j) = self.journals.get_mut(&((id >> 32) as u16))
            && (!j.touching.is_empty() || !j.triggers.is_empty())
        {
            j.invalid.insert(id);
        }
    }
    pub(super) fn invalidated(&self, id: u64) -> bool {
        self.journals
            .get(&((id >> 32) as u16))
            .is_some_and(|j| j.invalid.contains(&id))
    }
    fn lookup(&self, id: [u8; 12]) -> Option<Touch> {
        let slot = u16::from_le_bytes([id[4], id[5]]);
        let j = self.journals.get(&slot)?;
        let k = j.by_id.get(&id)?;
        if j.invalid.contains(&k.0) || j.invalid.contains(&k.1) {
            return None;
        }
        self.objects.get(&k.0)?;
        self.objects.get(&k.1)?;
        j.touching.get(k).copied()
    }
    pub(in super::super::super) fn forget_world(&mut self, world: u32) {
        self.journals.remove(&((world as u16) - 1));
    }
}

pub(super) fn shape(api: Api, e: &Engine, vm: &mut Runtime, key: u64) -> R<Value> {
    let ty = e.managed_type(vm, &api.name("PhysicsShape"))?;
    vm.native_value_from_image(&ty, &key.to_le_bytes())
}
impl Touch {
    fn fields(self, api: Api, e: &Engine, vm: &mut Runtime) -> R<Vec<(&'static str, Value)>> {
        let ty = e.managed_type(vm, &api.name("PhysicsShape+ContactId"))?;
        Ok(vec![
            ("m_ShapeA", shape(api, e, vm, self.pair.0)?),
            ("m_ShapeB", shape(api, e, vm, self.pair.1)?),
            ("m_ContactId", vm.native_value_from_image(&ty, &self.id)?),
        ])
    }
    fn value(self, api: Api, e: &Engine, vm: &mut Runtime) -> R<Value> {
        let manifold = self.sample.value(api, e, vm, false)?;
        let mut contact = self.fields(api, e, vm)?;
        contact.push(("m_Manifold", manifold));
        named(e, vm, &api.name("PhysicsShape+Contact"), &contact)
    }
}
impl Manifold {
    pub(super) fn value(self, api: Api, e: &Engine, vm: &mut Runtime, query: bool) -> R<Value> {
        let s = self;
        let root = api.name("PhysicsShape+ContactManifold");
        if s.count == 0 {
            return named(e, vm, &root, &[]);
        }
        let point_value = |vm: &mut Runtime, p: Sample| -> R<Value> {
            let offset = s.normal * (p.separation * 0.5);
            let split = e.since(6000, 7);
            let (pa, pb) = if split {
                (p.point - offset, p.point + offset)
            } else {
                (p.point, p.point)
            };
            // 6000.7 Player 14d0640: direct queries keep both anchors at
            // the midpoint, split pointA/B, and have no solver history.
            let (a, b, base) = if query {
                (p.point, p.point, 0.)
            } else {
                (
                    pa,
                    pb,
                    p.separation - (pb - s.origin_b - pa + s.origin_a).dot(s.normal),
                )
            };
            let mut fields = vec![
                ("m_Id", Value::I32(i32::from(p.feature))),
                ("m_AnchorA", e.layouts.new_vec2(vm, a - s.origin_a)?),
                ("m_AnchorB", e.layouts.new_vec2(vm, b - s.origin_b)?),
                ("m_Separation", Value::F32(p.separation)),
                ("m_BaseSeparation", Value::F32(base)),
                ("m_NormalImpulse", Value::F32(p.normal_impulse)),
                ("m_TangentImpulse", Value::F32(p.tangent_impulse)),
                ("m_TotalNormalImpulse", Value::F32(p.total)),
                ("m_NormalVelocity", Value::F32(p.velocity)),
                ("m_Persisted", Value::I32(p.persisted as i32)),
            ];
            if split {
                fields.push(("m_PointA", e.layouts.new_vec2(vm, pa)?));
                fields.push(("m_PointB", e.layouts.new_vec2(vm, pb)?));
            } else {
                fields.push(("m_Point", e.layouts.new_vec2(vm, p.point)?));
            }
            named(e, vm, &format!("{root}+ManifoldPoint"), &fields)
        };
        let mut list = vec![("m_ContactInfo0", point_value(vm, s.points[0])?)];
        if s.count == 2 {
            list.push(("m_ContactInfo1", point_value(vm, s.points[1])?));
        }
        let points = named(e, vm, &format!("{root}+ManifoldPointArray"), &list)?;
        let normal = e.layouts.new_vec2(vm, s.normal)?;
        named(
            e,
            vm,
            &root,
            &[
                ("m_Normal", normal),
                ("m_RollingImpulse", Value::F32(s.rolling)),
                ("m_Points", points),
                ("m_PointCount", Value::I32(s.count as i32)),
            ],
        )
    }
}
pub(super) fn write_records<T>(
    api: Api,
    e: &Engine,
    vm: &mut Runtime,
    allocator: &Value,
    out: &Value,
    records: Vec<T>,
    convert: impl Fn(T, &mut Runtime) -> R<Value>,
) -> R<Option<Value>> {
    let mut bytes = Vec::new();
    let mut size = 1;
    for v in records {
        let value = convert(v, vm)?;
        let row = image(vm, &value)?;
        if row.is_empty() || (!bytes.is_empty() && row.len() != size) {
            return Err(host("invalid contact array layout"));
        }
        size = row.len();
        bytes.extend_from_slice(&row);
    }
    api.buffer(e, vm, allocator, out, &bytes, size)
}
#[derive(Clone, Copy)]
enum Event {
    Body(BodyUpdate),
    Joint(u64),
    Trigger((Pair, bool)),
    Contact((Touch, bool)),
    Hit(Touch),
}
impl Event {
    fn value(self, api: Api, e: &Engine, vm: &mut Runtime, op: &str) -> R<Value> {
        let mut fields = match self {
            Self::Body(ev) => return ev.value(api, e, vm),
            Self::Joint(id) => {
                let ty = e.managed_type(vm, &api.name("PhysicsJoint"))?;
                let joint = vm.native_value_from_image(&ty, &id.to_le_bytes())?;
                vec![("m_Joint", joint)]
            }
            Self::Trigger(((a, b), _)) => vec![
                ("m_TriggerShape", shape(api, e, vm, a)?),
                ("m_VisitorShape", shape(api, e, vm, b)?),
            ],
            Self::Contact((c, _)) => c.fields(api, e, vm)?,
            Self::Hit(c) => {
                let mut f = c.fields(api, e, vm)?;
                f.push(("m_Point", e.layouts.new_vec2(vm, c.sample.impact().point)?));
                f.push(("m_Normal", e.layouts.new_vec2(vm, c.sample.normal)?));
                f.push(("m_ApproachSpeed", Value::F32(-c.sample.impact().velocity)));
                f
            }
        };
        if e.since(6000, 7)
            && let Self::Trigger((_, flag)) | Self::Contact((_, flag)) = self
        {
            fields.push((
                if op.ends_with("Begin") {
                    "m_FirstGroup"
                } else {
                    "m_LastGroup"
                },
                Value::I32(flag as i32),
            ));
        }
        named(
            e,
            vm,
            &api.name(&format!("PhysicsEvents+{op}Event")),
            &fields,
        )
    }
}

pub(super) fn install(vm: &mut Runtime, e: &Shared, api: Api) {
    callbacks::install(vm, e, api);
    api.bind(vm, e, "PhysicsBody_WakeTouching_Injected", 1, |e, vm, a| {
        let id = body_id(vm, &a[0])?;
        let state = &mut store(e)?.dynamics;
        state.body(id)?;
        // Walk physical contacts even when reporting has been switched off.
        // Sensor visitors are tracked separately and do not transfer wake.
        let shapes = &state.shapes;
        if let Some(j) = shapes.journals.get(&((id >> 32) as u16)) {
            for &(a, b) in j.touching.keys() {
                if j.invalid.contains(&a) || j.invalid.contains(&b) {
                    continue;
                }
                let (Some(x), Some(y)) = (shapes.objects.get(&a), shapes.objects.get(&b)) else {
                    continue;
                };
                let peer = if x.body == id {
                    y.body
                } else if y.body == id {
                    x.body
                } else {
                    continue;
                };
                if let Some(target) = state.bodies.get_mut(&peer)
                    && !target.awake
                {
                    target.wake();
                }
            }
        }
        Ok(None)
    });
    api.bind(vm, e, "PhysicsContactId_IsValid_Injected", 1, |e, vm, a| {
        let id = handle(vm, &a[0])?;
        Ok(boolean(store(e)?.dynamics.shapes.lookup(id).is_some()))
    });
    api.bind(
        vm,
        e,
        "PhysicsContactId_GetContact_Injected",
        2,
        move |e, vm, a| {
            let id = handle(vm, &a[0])?;
            let t = store(e)?
                .dynamics
                .shapes
                .lookup(id)
                .ok_or_else(|| host("invalid physics contact"))?;
            let value = t.value(api, e, vm)?;
            put(vm, &a[1], value)?;
            Ok(None)
        },
    );
    for source in ["Body", "Shape"] {
        api.bind(
            vm,
            e,
            &format!("Physics{source}_GetContacts_Injected"),
            3,
            move |e, vm, a| {
                let id = body_id(vm, &a[0])?;
                let items = {
                    let g = store(e)?;
                    let state = &g.dynamics;
                    let shapes = &state.shapes;
                    if source == "Body" {
                        if !state.bodies.contains_key(&id) {
                            return Err(host("invalid physics body"));
                        }
                    } else {
                        shapes.get(id)?;
                    }
                    shapes
                        .journals
                        .get(&((id >> 32) as u16))
                        .into_iter()
                        .flat_map(|j| j.touching.values())
                        .filter(|t| {
                            let (x, y) = t.pair;
                            if shapes.invalidated(x) || shapes.invalidated(y) {
                                return false;
                            }
                            let (Some(a), Some(b)) =
                                (shapes.objects.get(&x), shapes.objects.get(&y))
                            else {
                                return false;
                            };
                            if source == "Body" {
                                a.body == id || b.body == id
                            } else {
                                x == id || y == id
                            }
                        })
                        .copied()
                        .collect::<Vec<_>>()
                };
                write_records(api, e, vm, &a[1], &a[2], items, |t, vm| t.value(api, e, vm))
            },
        );
    }
    for op in [
        "TriggerBegin",
        "TriggerEnd",
        "ContactBegin",
        "ContactEnd",
        "ContactHit",
    ] {
        api.bind(
            vm,
            e,
            &format!("PhysicsWorld_Get{op}Events_Injected"),
            2,
            move |e, vm, a| {
                let world = world_id(vm, &a[0])?;
                let events = store(e)?.dynamics.records(world, op)?;
                write_records(api, e, vm, &Value::I32(2), &a[1], events, |ev, vm| {
                    ev.value(api, e, vm, op)
                })
            },
        );
    }
}

impl BodyUpdate {
    pub(super) fn value(self, api: Api, e: &Engine, vm: &mut Runtime) -> R<Value> {
        let ev = self;
        let p = e.layouts.new_vec2(vm, ev.position)?;
        let r = rotate_value(api, e, vm, ev.rot)?;
        let t = named(
            e,
            vm,
            &api.name("PhysicsTransform"),
            &[("position", p), ("rotation", r)],
        )?;
        let ty = e.managed_type(vm, &api.name("PhysicsBody"))?;
        let body = vm.native_value_from_image(&ty, &ev.id.to_le_bytes())?;
        named(
            e,
            vm,
            &api.name("PhysicsEvents+BodyUpdateEvent"),
            &[
                ("m_Transform", t),
                ("m_Body", body),
                ("m_FellAsleep", Value::I32(ev.asleep as i32)),
            ],
        )
    }
}
impl State {
    fn records(&self, world: u32, op: &str) -> R<Vec<Event>> {
        let w = self
            .worlds
            .get(&world)
            .ok_or_else(|| host("invalid physics callback world"))?;
        match op {
            "BodyUpdate" => return Ok(w.updates.iter().copied().map(Event::Body).collect()),
            "JointThreshold" => {
                return Ok(self
                    .joints
                    .events
                    .get(&world)
                    .into_iter()
                    .flatten()
                    .copied()
                    .map(Event::Joint)
                    .collect());
            }
            _ => {}
        }
        let mut records = Vec::new();
        if let Some(j) = self.shapes.journals.get(&((world as u16) - 1)) {
            match op {
                "TriggerBegin" => records.extend(j.entered.iter().copied().map(Event::Trigger)),
                "TriggerEnd" => records.extend(j.exited.iter().copied().map(Event::Trigger)),
                "ContactBegin" => records.extend(j.began.iter().copied().map(Event::Contact)),
                "ContactEnd" => records.extend(j.ended.iter().copied().map(Event::Contact)),
                "ContactHit" => records.extend(j.hits.values().copied().map(Event::Hit)),
                _ => unreachable!(),
            }
        }

        Ok(records)
    }
}
