// SPDX-License-Identifier: MPL-2.0
//! Discrete contacts with a coupled normal solve for clipped faces.
use super::*;
mod bounce;
mod continuous;
pub(super) mod recycle;
mod warm;

#[derive(Clone, Copy, PartialEq)]
struct Filter {
    categories: i64,
    contacts: i64,
    group: i32,
}
impl Filter {
    fn read(vm: &Runtime, v: &Value) -> R<Self> {
        let mask = |name| member(vm, &member(vm, v, name)?, "bitMask")?.as_i64();
        Ok(Self {
            categories: mask("m_Categories")?,
            contacts: mask("m_Contacts")?,
            group: member(vm, v, "m_GroupIndex")?.as_i32()?,
        })
    }
    // PhysicsShape_ContactFilter_CanContact (Linux 6000.7 0x167de90).
    // The globals at 0x3114df4 and 0x3114df5 are Both and Group by default.
    fn permits(self, other: Self, mode: i32, group_mode: i32) -> bool {
        if group_mode == 2 {
            if self.group != other.group {
                return false;
            }
        } else if self.group != 0 && self.group == other.group {
            return self.group > 0;
        }
        let a = self.categories & other.contacts != 0;
        let b = other.categories & self.contacts != 0;
        if mode == 2 { a || b } else { a && b }
    }
}

#[derive(Clone, Copy)]
struct Property {
    value: f32,
    mixing: i32,
    priority: i32,
}
impl Property {
    fn mix(self, other: Self) -> f32 {
        let mode = match self.priority.cmp(&other.priority) {
            std::cmp::Ordering::Greater => self.mixing,
            std::cmp::Ordering::Less => other.mixing,
            std::cmp::Ordering::Equal => self.mixing.max(other.mixing),
        };
        let (a, b) = (self.value, other.value);
        match mode {
            0 => (a + b) * 0.5,
            1 => (a * b).sqrt(),
            2 => a * b,
            3 => a.min(b),
            4 => a.max(b),
            _ => unreachable!(),
        }
    }
}
#[derive(Clone, Copy)]
pub(super) struct Properties {
    filter: Filter,
    trigger: bool,
    trigger_events: bool,
    filter_callbacks: bool,
    pre_callbacks: bool,
    contact_events: bool,
    hit_events: bool,
    friction: Property,
    bounce: Property,
    speed: f32,
    rolling: f32,
}
impl Properties {
    pub(super) fn force_target(&self, mask: i64, triggers: bool) -> bool {
        self.filter.categories & mask != 0 && (triggers || !self.trigger)
    }
    pub(super) fn query_hit(&self, categories: i64, hits: i64, ignore: i32) -> bool {
        self.filter.categories & hits != 0
            && self.filter.contacts & categories != 0
            && ignore & (if self.trigger { 8 } else { 16 }) == 0
    }
    pub(super) fn changes_pair(self, next: Self) -> bool {
        self.trigger != next.trigger
            || self.filter != next.filter
            || self.filter_callbacks != next.filter_callbacks
    }
    pub(super) fn read(vm: &Runtime, v: &Value, m: &Value) -> R<Self> {
        let prop = |name: &str| -> R<Property> {
            let mixing = member(vm, m, &format!("m_{name}Mixing"))?.as_i32()?;
            if !(0..=4).contains(&mixing) {
                return Err(host("invalid surface mixing mode"));
            }
            Ok(Property {
                value: f32_arg(&member(vm, m, &format!("m_{name}"))?)?,
                mixing,
                priority: member(vm, m, &format!("m_{name}Priority"))?.as_i32()?,
            })
        };
        Ok(Self {
            filter: Filter::read(vm, &member(vm, v, "contactFilter")?)?,
            filter_callbacks: bool_arg(&member(vm, v, "m_ContactFilterCallbacks")?)?,
            pre_callbacks: bool_arg(
                &member(vm, v, "m_PreContactCallbacks")
                    .or_else(|_| member(vm, v, "m_PreSolveCallbacks"))?,
            )?,
            trigger_events: bool_arg(&member(vm, v, "m_TriggerEvents")?)?,
            contact_events: bool_arg(&member(vm, v, "m_ContactEvents")?)?,
            hit_events: bool_arg(&member(vm, v, "m_HitEvents")?)?,
            trigger: bool_arg(&member(vm, v, "m_IsTrigger")?)?,
            friction: prop("Friction")?,
            bounce: prop("Bounciness")?,
            speed: f32_arg(&member(vm, m, "m_TangentSpeed")?)?,
            rolling: f32_arg(&member(vm, m, "m_RollingResistance")?)?,
        })
    }
}

#[derive(Clone, Copy)]
struct Entry {
    shape: u64,
    lo: Vec2,
    hi: Vec2,
    margin: f32,
}

// Keep just handles and value data over a CLR call. The callback may inspect
// the world or destroy a handle, so no storage mutex or object borrow survives.
pub(super) struct Request {
    pub ids: [u64; 2],
    pub filter: bool,
    pub pre: bool,
    pub manifold: events::Manifold,
}
#[derive(Default)]
struct Sweep {
    sorted: Vec<Entry>,
    index: usize,
    next: usize,
    pending: Option<[Entry; 2]>,
    rechecked: bool,
    warm: warm::Start,
    restitution: Vec<bounce::Point>,
    clipped: std::collections::BTreeSet<(u64, u64)>,
}
impl Sweep {
    fn pair(&mut self) -> Option<[Entry; 2]> {
        if let Some(pair) = self.pending.take() {
            return Some(pair);
        }
        if let Some((a, b)) = self.clipped.pop_first() {
            // No broad phase needed. Recheck the actual geometries, body
            // state and filters in solve, including edits since the TOI.
            return Some([a, b].map(|shape| Entry {
                shape,
                margin: 0.,
                lo: Vec2::ZERO,
                hi: Vec2::ZERO,
            }));
        }
        while let Some(&x) = self.sorted.get(self.index) {
            if let Some(&y) = self.sorted.get(self.next)
                && y.lo.x <= x.hi.x
            {
                self.next += 1;
                if y.lo.y > x.hi.y || x.lo.y > y.hi.y {
                    continue;
                }
                return Some(if x.shape < y.shape { [x, y] } else { [y, x] });
            }
            self.index += 1;
            self.next = self.index + 1;
        }
        None
    }
}
// Linux Player 6000.7 0x15aae87: the two softness coefficients are
// calculated once per world step, before running contact callbacks.
#[derive(Clone, Copy)]
struct ContactSpring {
    mass_scale: f32,
    bias_rate: f32,
}
impl ContactSpring {
    fn new(w: &World, h: f32, fixed: bool) -> Self {
        let capped = w.contact_frequency.min(0.125 / h);
        let omega = std::f32::consts::TAU * if fixed { capped * 2. } else { capped };
        if omega == 0. {
            return Self {
                mass_scale: 0.,
                bias_rate: 0.,
            };
        }
        let a = 2. * w.contact_damping + h * omega;
        let b = h * omega * a;
        let mass_scale = if b.is_infinite() { 1. } else { b / (1. + b) };
        Self {
            mass_scale,
            bias_rate: mass_scale * (omega / a),
        }
    }

    fn displacement(self, h: f32, separation: f32, speed: f32, limit: f32) -> f32 {
        // The sweep already advanced the transforms. A previously separated
        // pair only consumes the gap. For an existing overlap, reconstruct
        // the separation before the drift and apply the biased solve to the
        // displacement. The relaxed velocity pass below excludes this bias.
        if separation > 0. || h == 0. {
            return 0.;
        }
        let start = separation - speed * h;
        if start > 4. * f32::EPSILON {
            return -separation;
        }
        // 0x15bf6e0 clamps the scaled bias, not the incoming normal speed.
        let bias = (start * self.bias_rate).max(-limit);
        h * (-self.mass_scale * speed - bias).max(0.)
    }
}

pub(super) struct Step {
    moving_contact: ContactSpring,
    fixed_contact: ContactSpring,
    world: u32,
    dt: f32,
    substeps: i32,
    sub: i32,
    started: bool,
    had_clips: bool,
    excluded: std::collections::BTreeSet<(u64, u64)>,
    sweep: Sweep,
    continuous: Option<continuous::Pass>,
    filters: (i32, i32),
}
impl State {
    pub(super) fn start_step(&mut self, world: u32, dt: f32) -> R<Option<Step>> {
        if !dt.is_finite() || dt < 0. {
            return Err(host("invalid physics time step"));
        }
        let settings = self.settings;
        let w = self.world(world)?;
        if w.paused || dt == 0. {
            return Ok(None);
        }
        w.updates.clear();
        let substeps = w.substeps;
        let filters = settings.filters(w.filter_mode, w.group_mode);
        let h = dt / substeps as f32;
        let moving_contact = ContactSpring::new(w, h, false);
        let fixed_contact = ContactSpring::new(w, h, true);
        for b in self.bodies.values_mut().filter(|b| b.world == world) {
            b.begin_update()
        }
        let clipped = self
            .shapes
            .journals
            .get_mut(&(world as u16 - 1))
            .map(|j| std::mem::take(&mut j.clipped))
            .unwrap_or_default();
        Ok(Some(Step {
            moving_contact,
            fixed_contact,
            world,
            dt,
            substeps,
            sub: if clipped.is_empty() { 0 } else { -1 },
            started: false,
            had_clips: !clipped.is_empty(),
            excluded: self.joints.begin_step(world),
            filters,
            sweep: Sweep {
                clipped,
                ..Default::default()
            },
            continuous: None,
        }))
    }
    #[cfg(test)]
    pub(in super::super::super) fn step(&mut self, world: u32, dt: f32) -> R<bool> {
        let Some(mut step) = self.start_step(world, dt)? else {
            return Ok(false);
        };
        if step.resume(self, None)?.is_some() {
            return Err(host("simulation requires managed callback"));
        }
        Ok(true)
    }
}
// Managed events and coupled constraints stay ordered. Only the independent
// body stages use workers, with a join before each solver barrier. The serial
// path never allocates a list of pointers.
fn body_stage(
    bodies: &mut BTreeMap<u64, Body>,
    world: u32,
    workers: i32,
    run: impl Fn(&mut Body) + Sync,
) {
    use rayon::prelude::*;
    const GRAIN: usize = 256;
    let large = workers > 1 && bodies.len() >= 2 * GRAIN;
    let live = bodies.values_mut().filter(|b| b.world == world);
    if !large {
        live.for_each(run);
        return;
    }
    let mut slice: Vec<_> = live.collect();
    let chunk = slice.len().div_ceil(workers as usize).max(GRAIN);
    slice.par_chunks_mut(chunk).for_each(|batch| {
        for body in batch {
            run(body);
        }
    });
}

impl Step {
    pub(super) fn resume(
        &mut self,
        s: &mut State,
        mut reply: Option<events::Manifold>,
    ) -> R<Option<Request>> {
        let world = self.world;
        let w = s
            .worlds
            .get_mut(&world)
            .ok_or_else(|| host("destroyed simulation world"))?;
        while self.sub < self.substeps {
            // The initial clipped pairs go through the same callback,
            // restitution and friction solve before the first integration.
            if self.sub >= 0 && self.sweep.pending.is_none() {
                let h = self.dt / self.substeps as f32;
                let (gravity, limit, dt) = (w.gravity, w.max_speed, self.dt);
                body_stage(&mut s.bodies, world, w.workers, |b| {
                    b.integrate(gravity, limit, dt, h)
                });
                s.joints.solve(&mut s.bodies, world, h, w.warm_start);
                body_stage(&mut s.bodies, world, w.workers, |b| b.advance(h));
            }
            if let Some(req) = s.shapes.solve(&mut s.bodies, w, self, reply.take())? {
                return Ok(Some(req));
            }
            self.sub += 1;
        }
        if w.continuous {
            let pass = self.continuous.get_or_insert_with(|| {
                continuous::Pass::begin(
                    world,
                    self.dt,
                    &s.bodies,
                    &s.shapes,
                    s.settings.linear_slop(),
                )
            });
            if let Some(req) = pass.resume(
                world,
                w,
                &mut s.bodies,
                &mut s.shapes,
                self.filters,
                &self.excluded,
                reply.take(),
            )? {
                return Ok(Some(req));
            }
        }
        for (&id, b) in s.bodies.iter_mut().filter(|(_, b)| b.world == world) {
            b.finish(w, self.dt);
            if s.shapes.retain_proxies && b.enabled && b.kind != STATIC {
                for key in &b.shapes {
                    if let Some(shape) = s.shapes.objects.get_mut(key) {
                        shape.sync_proxy(b, s.settings);
                    }
                }
            }
            if let Some(update) = b.update_event(id) {
                w.updates.push(update)
            }
        }
        w.last = self.dt;
        Ok(None)
    }
}
impl Shapes {
    fn solve(
        &mut self,
        bodies: &mut BTreeMap<u64, Body>,
        w: &World,
        step: &mut Step,
        mut reply: Option<events::Manifold>,
    ) -> R<Option<Request>> {
        let world = step.world;
        let initial = step.sub < 0;
        let last = step.sub + 1 == step.substeps;
        let excluded = &step.excluded;
        let sweep = &mut step.sweep;
        let slot = (world as u16) - 1;
        if self.objects.is_empty() && !self.journals.contains_key(&slot) {
            return Ok(None);
        }
        let journal = self.journals.entry(slot).or_default();
        if sweep.pending.is_none() && (!step.started || step.sub > 0) {
            journal.begin(!step.started, w.grouping);
            step.started = true;
        }
        if !initial && sweep.pending.is_none() {
            sweep.warm.seed(journal, &self.objects, bodies, w);
            sweep.rechecked = false;
            sweep.index = 0;
            sweep.next = 1;
            let sorted = &mut sweep.sorted;
            sorted.clear();
            for (&id, item) in &mut self.objects {
                let b = &bodies[&item.body];
                if b.world != world {
                    continue;
                }
                if last {
                    item.visitors.clear()
                }
                if !b.enabled {
                    continue;
                }
                let (lo, hi) = item.collider.bounds(b.position, b.rot);
                // A correction divided by inverse mass can leave an ulp-wide gap.
                // Expand only the broad phase here. New pairs still require overlap.
                let margin = 4. * f32::EPSILON * lo.abs().max(hi.abs()).max_element().max(1.);
                sorted.push(Entry {
                    lo: lo - Vec2::splat(margin),
                    hi: hi + Vec2::splat(margin),
                    shape: id,
                    margin,
                });
            }
            sorted.sort_unstable_by(|a, b| a.lo.x.total_cmp(&b.lo.x).then(a.shape.cmp(&b.shape)));
        }
        loop {
            let Some([x, y]) = sweep.pair() else {
                // Retained points may now have a small positive separation.
                // Retest just these pairs rather than inflating every AABB.
                if !initial && !sweep.rechecked && w.recycle_distance > 0. {
                    sweep.rechecked = true;
                    sweep.clipped.extend(
                        journal
                            .references
                            .keys()
                            .copied()
                            .filter(|p| !journal.solved(*p)),
                    );
                    continue;
                }
                break;
            };
            let response = reply.take();
            if response.is_some_and(|m| m.count == 0) {
                continue;
            }
            let (Some(a), Some(b)) = (self.objects.get(&x.shape), self.objects.get(&y.shape))
            else {
                continue;
            };
            if a.body == b.body || excluded.contains(&(a.body.min(b.body), a.body.max(b.body))) {
                continue;
            }
            let (u, v) = (a.def.contact, b.def.contact);
            if !u.filter.permits(v.filter, step.filters.0, step.filters.1) {
                continue;
            }
            let (ba, bb) = (&bodies[&a.body], &bodies[&b.body]);
            if !ba.enabled
                || !bb.enabled
                || (initial && (u.trigger || v.trigger))
                || (step.had_clips && step.sub == 0 && journal.solved((x.shape, y.shape)))
            {
                continue;
            }
            if !(u.trigger || v.trigger) && (ba.kind != DYNAMIC && bb.kind != DYNAMIC) {
                continue;
            }
            let pair = (x.shape, y.shape);
            // The native pair flag (0x15aa50e) requires opt-in from
            // both bodies. A script eligible to modify the manifold must
            // be given freshly generated points on every solve.
            let eligible = ba.recycle_contacts
                && bb.recycle_contacts
                && !(u.trigger || v.trigger || u.pre_callbacks || v.pre_callbacks);
            let reused = if eligible && w.recycle_distance > 0. {
                journal
                    .references
                    .get(&pair)
                    .and_then(|r| r.update(ba, bb, w.recycle_distance))
            } else {
                None
            };
            if sweep.rechecked && reused.is_none() {
                continue;
            }
            let fresh = reused.is_none();
            let Some(mut patch) = reused.or_else(|| {
                a.collider.contact(
                    (ba.position, ba.rot),
                    &b.collider,
                    (bb.position, bb.rot),
                    if journal.retained(pair) {
                        x.margin.max(y.margin)
                    } else {
                        0.
                    },
                )
            }) else {
                continue;
            };

            if let Some(m) = response {
                patch.normal = m.normal;
                patch.count = m.count;
                for (out, input) in patch.points.iter_mut().zip(m.points) {
                    out.feature = input.feature;
                    out.point = input.point;
                    out.separation = input.separation;
                }
            } else if (ba.kind == DYNAMIC || bb.kind == DYNAMIC)
                && (a.slots.callback.is_some() || b.slots.callback.is_some())
            {
                let filter = w.filter_callbacks
                    && (u.filter_callbacks || v.filter_callbacks)
                    && !journal.has_pair((x.shape, y.shape));
                let pre = w.pre_callbacks
                    && (u.pre_callbacks || v.pre_callbacks)
                    && !u.trigger
                    && !v.trigger;
                if filter || pre {
                    let mut manifold = events::Manifold {
                        origin_a: ba.position,
                        origin_b: bb.position,
                        normal: patch.normal,
                        count: patch.count,
                        ..Default::default()
                    };
                    for (out, clip) in manifold
                        .points
                        .iter_mut()
                        .zip(patch.points)
                        .take(patch.count)
                    {
                        *out = events::Sample {
                            feature: clip.feature,
                            point: clip.point,
                            separation: clip.separation,
                            velocity: (Endpoint::new(bb, clip.point).velocity
                                - Endpoint::new(ba, clip.point).velocity)
                                .dot(patch.normal),
                            ..Default::default()
                        };
                    }
                    sweep.pending = Some([x, y]);
                    return Ok(Some(Request {
                        ids: [x.shape, y.shape],
                        filter,
                        pre,
                        manifold,
                    }));
                }
            }
            let groups = (a.group != 0 && b.group != 0)
                .then_some((a.group.min(b.group), a.group.max(b.group)));
            if u.trigger || v.trigger {
                let report = u.trigger_events && v.trigger_events;
                if u.trigger {
                    journal.trigger((x.shape, y.shape), report, groups)?;
                }
                if v.trigger {
                    journal.trigger((y.shape, x.shape), report, groups)?;
                }
                if last {
                    if u.trigger {
                        self.objects
                            .get_mut(&x.shape)
                            .unwrap()
                            .visitors
                            .push(y.shape)
                    }
                    if v.trigger {
                        self.objects
                            .get_mut(&y.shape)
                            .unwrap()
                            .visitors
                            .push(x.shape)
                    }
                }
                continue;
            }
            if fresh {
                if eligible && w.recycle_distance > 0. {
                    journal
                        .references
                        .insert(pair, recycle::Reference::new(&self.objects, ba, bb, &patch));
                } else {
                    journal.references.remove(&pair);
                }
            }
            let (k1, k2) = (a.body, b.body);
            let [wa, wb] = sweep.warm.take(pair, [k1, k2]);
            let normal = patch.normal;
            let tangent = normal.perp();
            let count = patch.count;
            let mut contact = events::Manifold {
                origin_a: ba.position,
                origin_b: bb.position,
                normal,
                count,
                ..Default::default()
            };
            let mut target = [0.; 2];
            let mut penetration = [0.; 2];
            let spring = if ba.kind == STATIC || bb.kind == STATIC {
                step.fixed_contact
            } else {
                step.moving_contact
            };
            let h = if step.sub < 0 {
                0.
            } else {
                step.dt / step.substeps as f32
            };
            let p = patch.points.map(|point| Endpoint::new(ba, point.point));
            let q = patch.points.map(|point| Endpoint::new(bb, point.point));
            let enabled = ba.active() || bb.active();
            let restitution = u.bounce.mix(v.bounce);
            for i in 0..count {
                let clip = patch.points[i];
                let velocity = (q[i].velocity - p[i].velocity).dot(normal);
                let bounce = if w.bounce_iterations == 0 && velocity < -w.bounce {
                    restitution
                } else {
                    0.
                };
                if enabled {
                    let seeded = velocity + (wb.at(q[i].arm) - wa.at(p[i].arm)).dot(normal);
                    target[i] = -seeded - bounce * velocity;
                    if clip.separation > 0. {
                        // A separated pair must not pull bodies together or
                        // bounce unless their closing speed reaches the gap.
                        target[i] = -seeded - clip.separation * step.substeps as f32 / step.dt;
                    }
                    penetration[i] =
                        spring.displacement(h, clip.separation, velocity, w.contact_speed);
                }
                contact.points[i] = events::Sample {
                    feature: clip.feature,
                    point: clip.point,
                    separation: clip.separation,
                    velocity,
                    ..Default::default()
                };
            }
            let k = |i: usize, j: usize| {
                p[i].coupling(&p[j], normal, normal) + q[i].coupling(&q[j], normal, normal)
            };
            let matrix = NormalMass {
                aa: k(0, 0),
                ab: k(0, 1),
                bb: k(1, 1),
                count,
            };
            let impulses = matrix.solve(target);
            let correction = matrix.solve(penetration);
            let total = impulses[0] + impulses[1];
            let mut friction = 0.;
            let mut torque = 0.;
            let mut hit = false;
            if total > 0. {
                // Evaluate sliding at the center of pressure after applying
                // both normal impulses. Splitting by normal load respects the
                // Coulomb bound independently at each endpoint.
                let center = patch.points[0]
                    .point
                    .lerp(patch.points[1].point, impulses[1] / total);
                let pa = Endpoint::new(ba, center);
                let pb = Endpoint::new(bb, center);
                let mut speed =
                    (pb.velocity + wb.at(pb.arm) - pa.velocity - wa.at(pa.arm)).dot(tangent);
                for i in 0..count {
                    speed += impulses[i]
                        * (pa.coupling(&p[i], tangent, normal)
                            + pb.coupling(&q[i], tangent, normal));
                }
                let kt = pa.effective(tangent) + pb.effective(tangent);
                let limit = u.friction.mix(v.friction) * total;
                if kt > 0. {
                    friction = ((u.speed + v.speed - speed) / kt).clamp(-limit, limit);
                }
                let roll = u.rolling.max(v.rolling) * total;
                if pa.spin + pb.spin > 0. {
                    torque = ((ba.omega + wa.angular - bb.omega - wb.angular)
                        / (pa.spin + pb.spin))
                        .clamp(-roll, roll);
                }
                for i in 0..count {
                    let point = &mut contact.points[i];
                    point.normal_impulse = impulses[i];
                    point.tangent_impulse = friction * (impulses[i] / total);
                    hit |= impulses[i] > 0. && -point.velocity > w.hit_threshold;
                }
            }
            contact.rolling = torque;
            journal.record(
                &mut self.serial,
                (x.shape, y.shape),
                contact,
                u.contact_events || v.contact_events,
                hit && (u.hit_events || v.hit_events),
                groups,
            )?;
            if enabled && w.bounce_iterations > 0 && (w.bounce_propagation || restitution > 0.) {
                for i in 0..count {
                    let inverse = k(i, i);
                    if inverse > 0. {
                        sweep.restitution.push(bounce::Point::new(
                            pair,
                            [k1, k2],
                            i,
                            &contact,
                            restitution,
                            inverse.recip(),
                        ));
                    }
                }
            }
            for (key, ends, sign) in [(k1, p, -1.), (k2, q, 1.)] {
                let body = bodies.get_mut(&key).unwrap();
                if body.kind != DYNAMIC {
                    continue;
                }
                let mut shift = Vec2::ZERO;
                let mut angle = 0.;
                let mut spin = torque;
                for i in 0..count {
                    let arm = ends[i].arm;
                    let point = contact.points[i];
                    spin += arm
                        .perp_dot(normal * point.normal_impulse + tangent * point.tangent_impulse);
                    shift += normal * correction[i];
                    angle += arm.perp_dot(normal) * correction[i];
                }
                ends[0].apply(
                    body,
                    sign * shift,
                    sign * angle,
                    sign * (normal * total + tangent * friction),
                    sign * spin,
                );
            }
        }
        if !sweep.restitution.is_empty() {
            bounce::solve(
                &mut sweep.restitution,
                bodies,
                journal,
                w,
                step.dt / step.substeps as f32,
            );
            sweep.restitution.clear();
        }
        if !initial {
            journal.finish();
        }
        Ok(None)
    }
}
// Complementarity for two unilateral constraints. Test both supporting,
// each supporting alone, and neither. Negative impulse would pull the
// unsupported end of a tilting body back onto the ground.
struct NormalMass {
    aa: f32,
    ab: f32,
    bb: f32,
    count: usize,
}
impl NormalMass {
    fn solve(&self, [u, v]: [f32; 2]) -> [f32; 2] {
        let Self { aa, ab, bb, count } = *self;
        let one = |k: f32, r: f32| if k > 0. { (r / k).max(0.) } else { 0. };
        if count == 1 {
            return [one(aa, u), 0.];
        }
        if u <= 0. && v <= 0. {
            return [0., 0.];
        }
        let det = aa * bb - ab * ab;
        if det > 1e-6 * aa * bb {
            let x = (bb * u - ab * v) / det;
            let y = (aa * v - ab * u) / det;
            if x >= 0. && y >= 0. {
                return [x, y];
            }
        } else if aa == bb && aa == ab && u == v {
            return [0.5 * one(aa, u); 2];
        }
        let x = one(aa, u);
        if aa > 0. && (ab * x >= v || bb <= 0.) {
            return [x, 0.];
        }
        let y = one(bb, v);
        if bb > 0. && ab * y >= u {
            return [0., y];
        }
        // Singular systems, e.g. a pinned center and no translational
        // degrees of freedom. Project the residual without dividing by det.
        let y = one(bb, v - ab * x);
        [one(aa, u - ab * y), y]
    }
}
#[derive(Clone, Copy)]
struct Endpoint {
    arm: Vec2,
    inv: Vec2,
    spin: f32,
    velocity: Vec2,
}
impl Endpoint {
    fn new(b: &Body, point: Vec2) -> Self {
        let arm = point - b.center();
        let mut inv = Vec2::ZERO;
        let mut spin = 0.;
        if b.kind == DYNAMIC {
            if b.mass.kg > 0. {
                if b.locks & 1 == 0 {
                    inv.x = b.mass.kg.recip()
                }
                if b.locks & 2 == 0 {
                    inv.y = b.mass.kg.recip()
                }
            }
            if b.locks & 4 == 0 && b.mass.inertia > 0. {
                spin = b.mass.inertia.recip()
            }
        }
        Self {
            arm,
            inv,
            spin,
            velocity: b.v + b.omega * arm.perp(),
        }
    }
    fn effective(&self, d: Vec2) -> f32 {
        d.dot(d * self.inv) + self.arm.perp_dot(d).powi(2) * self.spin
    }
    fn coupling(&self, other: &Self, a: Vec2, b: Vec2) -> f32 {
        a.dot(b * self.inv) + self.spin * self.arm.perp_dot(a) * other.arm.perp_dot(b)
    }
    fn apply(&self, b: &mut Body, shift: Vec2, angle: f32, impulse: Vec2, torque: f32) {
        if !b.awake && (impulse != Vec2::ZERO || shift != Vec2::ZERO || angle != 0. || torque != 0.)
        {
            b.wake();
        }
        let turn = (angle * self.spin).clamp(
            -MAX_ROTATION_DEGREES.to_radians(),
            MAX_ROTATION_DEGREES.to_radians(),
        );
        if turn != 0. {
            let center = b.center();
            b.rot = Vec2::from_angle(turn).rotate(b.rot).normalize();
            b.position = center - b.rot.rotate(b.mass.center);
        }
        b.position += shift * self.inv;
        b.v += impulse * self.inv;
        b.omega += torque * self.spin;
    }
}
pub(super) fn install(vm: &mut Runtime, e: &Shared, api: Api) {
    api.bind(
        vm,
        e,
        "PhysicsShape_ContactFilter_CanContact_Injected",
        2,
        |e, vm, a| {
            let (mode, group) = store(e)?.dynamics.settings.filters(0, 0);
            Ok(boolean(Filter::read(vm, &a[0])?.permits(
                Filter::read(vm, &a[1])?,
                mode,
                group,
            )))
        },
    );
    api.bind(
        vm,
        e,
        "PhysicsShape_GetTriggerVisitors_Injected",
        3,
        move |e, vm, a| {
            let id = body_id(vm, &a[0])?;
            let visitors: Vec<_> = {
                let g = store(e)?;
                let shapes = &g.dynamics.shapes;
                let s = shapes.get(id)?;
                if !s.def.contact.trigger {
                    return Err(host("shape is not a trigger"));
                }
                s.visitors
                    .iter()
                    .copied()
                    .filter(|k| {
                        shapes.objects.contains_key(k)
                            && !shapes.invalidated(*k)
                            && !shapes.invalidated(id)
                    })
                    .collect()
            };
            api.handles(
                e,
                vm,
                &a[1],
                &a[2],
                visitors.into_iter().map(u64::to_le_bytes),
            )
        },
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn two_point_load_is_distributed_and_does_not_pull_on_lifting_edge() {
        let m = NormalMass {
            aa: 2.5,
            ab: -0.5,
            bb: 2.5,
            count: 2,
        };
        assert_eq!(m.solve([2., 2.]), [1., 1.]);
        assert_eq!(m.solve([-1., 2.5]), [0., 1.]);
        assert_eq!(m.solve([2.5, -1.]), [1., 0.]);
        assert_eq!(m.solve([-1., -2.]), [0., 0.]);
        let locked = NormalMass {
            aa: 1.,
            ab: 1.,
            bb: 1.,
            count: 2,
        };
        assert_eq!(locked.solve([2., 2.]), [1., 1.]);
        assert_eq!(locked.solve([1., 3.]), [0., 3.]);
    }
}
