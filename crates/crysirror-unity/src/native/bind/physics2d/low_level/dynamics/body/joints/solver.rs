// SPDX-License-Identifier: MPL-2.0
//! Sequential impulses in the velocity phase. Each scalar constraint is
//! evaluated at the two anchor frames, including torque about the centres
//! of mass. Each solve can warm-start from the last accumulated row impulses.
use super::*;
use Field::*;
use std::f32::consts::TAU;

#[derive(Default)]
pub(super) struct Reaction {
    force: Vec2,
    torque: f32,
    motor: f32,
    spring: f32,
}
#[derive(Clone, Copy)]
struct Motion {
    inv: Vec2,
    spin: f32,
    v: Vec2,
    omega: f32,
}
impl Motion {
    fn from_body(b: &Body) -> Self {
        let mut m = Self {
            inv: Vec2::ZERO,
            spin: 0.,
            v: b.v,
            omega: b.omega,
        };
        if b.kind == DYNAMIC {
            if b.mass.kg > 0. {
                if b.locks & 1 == 0 {
                    m.inv.x = b.mass.kg.recip()
                }
                if b.locks & 2 == 0 {
                    m.inv.y = b.mass.kg.recip()
                }
            }
            if b.locks & 4 == 0 && b.mass.inertia > 0. {
                m.spin = b.mass.inertia.recip()
            }
        }
        m
    }
}
#[derive(Clone, Copy)]
struct Geometry {
    delta: Vec2,
    axis: Vec2,
    angle: f32,
    arm: [Vec2; 2],
}
impl Geometry {
    fn new(c: &Config, a: &Body, b: &Body) -> Self {
        let x = c.anchors[0].world(a);
        let y = c.anchors[1].world(b);
        Self {
            delta: y.p - x.p,
            axis: x.r,
            angle: x.r.perp_dot(y.r).atan2(x.r.dot(y.r)),
            arm: [x.p - a.center(), y.p - b.center()],
        }
    }
    fn translation(self) -> f32 {
        self.axis.dot(self.delta)
    }
    fn slide_speed(self, a: &Body, b: &Body) -> f32 {
        self.axis.dot(
            b.v + b.omega * self.arm[1].perp() - a.v - a.omega * (self.arm[0] + self.delta).perp(),
        )
    }
    fn linear_error(self, c: &Config) -> f32 {
        let outside = |v: f32, lo, hi| {
            if c.enabled(EnableLimit) {
                (c[lo] - v).max(v - c[hi]).max(0.)
            } else {
                0.
            }
        };
        match c.kind {
            Kind::Ignore | Kind::Relative => 0.,
            Kind::Hinge if c.enabled(EnableUnpinned) => 0.,
            Kind::Hinge | Kind::Fixed => self.delta.length(),
            Kind::Distance if c.enabled(EnableSpring) => {
                outside(self.delta.length(), MinDistanceLimit, MaxDistanceLimit)
            }
            Kind::Distance => (self.delta.length() - c[Distance]).abs(),
            Kind::Wheel | Kind::Slider => self.axis.perp_dot(self.delta).hypot(outside(
                self.translation(),
                LowerTranslationLimit,
                UpperTranslationLimit,
            )),
        }
    }
    fn angular_error(self, c: &Config) -> f32 {
        let angle = self.angle.to_degrees();
        match c.kind {
            Kind::Fixed | Kind::Slider => angle.abs(),
            Kind::Hinge if c.enabled(EnableLimit) => (c[LowerAngleLimit] - angle)
                .max(angle - c[UpperAngleLimit])
                .max(0.),
            _ => 0.,
        }
    }
}
#[derive(Clone, Copy)]
enum Channel {
    Constraint,
    Motor,
    Spring,
}
struct Row {
    axis: Vec2,
    arm: [f32; 2],
    target: f32,
    softness: f32,
    lower: f32,
    upper: f32,
    impulse: f32,
    channel: Channel,
    // Y of a capped 2D motor/spring projects the pair onto a disk.
    disk: Option<f32>,
}
impl Row {
    fn linear(g: Geometry, axis: Vec2, slide: bool) -> Self {
        let r = g.arm[0] + if slide { g.delta } else { Vec2::ZERO };
        Self {
            axis,
            arm: [-r.perp_dot(axis), g.arm[1].perp_dot(axis)],
            ..Self::angular()
        }
    }
    fn angular() -> Self {
        Self {
            axis: Vec2::ZERO,
            arm: [-1., 1.],
            target: 0.,
            softness: 0.,
            lower: f32::NEG_INFINITY,
            upper: f32::INFINITY,
            impulse: 0.,
            channel: Channel::Constraint,
            disk: None,
        }
    }
    fn cap(mut self, limit: f32) -> Self {
        self.lower = -limit;
        self.upper = limit;
        self
    }
    fn motor(mut self, target: f32, limit: f32) -> Self {
        self.channel = Channel::Motor;
        self.target = target;
        self.cap(limit)
    }
    fn rigid(mut self, error: f32, c: &Config, h: f32) -> Self {
        let w = TAU * c[TuningFrequency];
        let den = 2. * c[TuningDamping] + h * w;
        if den > 0. {
            self.target = -error * w / den
        }
        self
    }
    fn spring(mut self, error: f32, hz: f32, damping: f32, h: f32) -> Self {
        // Implicit damped spring. The effective mass cancels from the
        // nondimensional softness; no explicit k*x kick at high frequency.
        let w = TAU * hz;
        let den = 2. * damping + h * w;
        self.channel = Channel::Spring;
        self.target = -error * w / den;
        self.softness = 1. / (h * w * den);
        self
    }
    fn solve(&mut self, p: &mut [Motion; 2]) {
        let [a, b] = *p;
        let [ra, rb] = self.arm;
        let inv = self.axis.dot((a.inv + b.inv) * self.axis) + ra * ra * a.spin + rb * rb * b.spin;
        if inv <= 0. {
            return;
        }
        let speed = self.axis.dot(b.v - a.v) + ra * a.omega + rb * b.omega;
        let next = (self.impulse + (self.target - speed) / inv) / (1. + self.softness);
        self.apply(p, next.clamp(self.lower, self.upper))
    }
    fn apply(&mut self, p: &mut [Motion; 2], total: f32) {
        let impulse = total - self.impulse;
        self.impulse = total;
        p[0].v -= impulse * self.axis * p[0].inv;
        p[1].v += impulse * self.axis * p[1].inv;
        for (m, r) in p.iter_mut().zip(self.arm) {
            m.omega += impulse * r * m.spin
        }
    }
}
fn limits(
    rows: &mut Vec<Row>,
    row: impl Fn() -> Row,
    c: &Config,
    h: f32,
    x: f32,
    lo: f32,
    hi: f32,
) {
    if !c.enabled(EnableLimit) {
        return;
    }
    let (lo, hi) = (lo.min(hi), hi.max(lo));
    if lo == hi {
        rows.push(row().rigid(x - lo, c, h));
        return;
    }
    // Speculative bounds allow approaching a limit at most by the gap this step.
    let mut lower = row().rigid((x - lo).min(0.), c, h);
    lower.target -= (x - lo).max(0.) / h;
    lower.lower = 0.;
    let mut upper = row().rigid((x - hi).max(0.), c, h);
    upper.target += (hi - x).max(0.) / h;
    upper.upper = 0.;
    rows.extend([lower, upper]);
}
fn build(c: &Config, g: Geometry, h: f32, rows: &mut Vec<Row>) {
    let spring = c.enabled(EnableSpring) && c[SpringFrequency] > 0.;
    let motor = c.enabled(EnableMotor);
    let rigid_or_soft = |r: Row, x, hz, damp| {
        if hz > 0. {
            r.spring(x, hz, damp, h)
        } else {
            r.rigid(x, c, h)
        }
    };
    let hinge = || {
        let mut r = Row::angular();
        if c.enabled(EnableUnpinned) {
            r.arm = [1., 0.]
        }
        r
    };
    match c.kind {
        Kind::Ignore => return,
        Kind::Fixed => {
            for d in [Vec2::X, Vec2::Y] {
                rows.push(rigid_or_soft(
                    Row::linear(g, d, false),
                    g.delta.dot(d),
                    c[LinearFrequency],
                    c[LinearDamping],
                ))
            }
            rows.push(rigid_or_soft(
                Row::angular(),
                g.angle,
                c[AngularFrequency],
                c[AngularDamping],
            ))
        }
        Kind::Distance => {
            let len = g.delta.length();
            let dir = g.delta.try_normalize().unwrap_or(g.axis);
            let row = || Row::linear(g, dir, false);
            if !c.enabled(EnableSpring) {
                rows.push(row().rigid(len - c[Distance], c, h));
                return;
            }
            if spring {
                let mut r =
                    row().spring(len - c[Distance], c[SpringFrequency], c[SpringDamping], h);
                r.lower = c[SpringLowerForce].min(0.) * h;
                r.upper = c[SpringUpperForce] * h;
                rows.push(r)
            }
            if motor {
                rows.push(row().motor(c[MotorSpeed], h * c[MaxMotorForce]))
            }
            limits(
                rows,
                row,
                c,
                h,
                len,
                c[MinDistanceLimit],
                c[MaxDistanceLimit],
            )
        }
        Kind::Slider | Kind::Wheel => {
            let row = || Row::linear(g, g.axis, true);
            let x = g.translation();
            rows.push(Row::linear(g, g.axis.perp(), true).rigid(g.axis.perp_dot(g.delta), c, h));
            if c.kind == Kind::Slider {
                rows.push(Row::angular().rigid(g.angle, c, h))
            }
            if spring {
                rows.push(row().spring(
                    x - c[SpringTargetTranslation],
                    c[SpringFrequency],
                    c[SpringDamping],
                    h,
                ))
            }
            if motor {
                rows.push(if c.kind == Kind::Slider {
                    row().motor(c[MotorSpeed], h * c[MaxMotorForce])
                } else {
                    Row::angular().motor(c[MotorSpeed].to_radians(), h * c[MaxMotorTorque])
                })
            }
            limits(
                rows,
                row,
                c,
                h,
                x,
                c[LowerTranslationLimit],
                c[UpperTranslationLimit],
            )
        }
        Kind::Hinge => {
            if !c.enabled(EnableUnpinned) {
                for d in [Vec2::X, Vec2::Y] {
                    rows.push(Row::linear(g, d, false).rigid(g.delta.dot(d), c, h))
                }
            }
            if spring {
                rows.push(hinge().spring(
                    g.angle - c[SpringTargetAngle].to_radians(),
                    c[SpringFrequency],
                    c[SpringDamping],
                    h,
                ))
            }
            if motor {
                rows.push(hinge().motor(c[MotorSpeed].to_radians(), h * c[MaxMotorTorque]))
            }
            limits(
                rows,
                hinge,
                c,
                h,
                g.angle,
                c[LowerAngleLimit].to_radians(),
                c[UpperAngleLimit].to_radians(),
            );
        }
        Kind::Relative => {
            let cap = |f| if c[f] > 0. { c[f] * h } else { f32::INFINITY };
            if c[SpringLinearFrequency] > 0. && c[SpringMaxForce] > 0. {
                for d in [Vec2::X, Vec2::Y] {
                    let mut r = Row::linear(g, d, false).spring(
                        g.delta.dot(d),
                        c[SpringLinearFrequency],
                        c[SpringLinearDamping],
                        h,
                    );
                    r.disk = (d == Vec2::Y).then_some(h * c[SpringMaxForce]);
                    rows.push(r)
                }
            }
            if c[SpringAngularFrequency] > 0. && c[SpringMaxTorque] > 0. {
                rows.push(
                    Row::angular()
                        .spring(
                            g.angle,
                            c[SpringAngularFrequency],
                            c[SpringAngularDamping],
                            h,
                        )
                        .cap(h * c[SpringMaxTorque]),
                )
            }
            if c[MaxForce] > 0. || c.velocity != Vec2::ZERO {
                for d in [Vec2::X, Vec2::Y] {
                    let mut r = Row::linear(g, d, false).motor(c.velocity.dot(d), f32::INFINITY);
                    r.disk = (d == Vec2::Y).then_some(cap(MaxForce));
                    rows.push(r)
                }
            }
            if c[MaxTorque] > 0. || c[AngularVelocity] != 0. {
                rows.push(Row::angular().motor(c[AngularVelocity], cap(MaxTorque)))
            }
        }
    }
}

impl Joints {
    pub(in super::super::super) fn solve(
        &mut self,
        bodies: &mut BTreeMap<u64, Body>,
        world: u32,
        h: f32,
        warm_start: bool,
    ) {
        if self.objects.is_empty() || h <= 0. {
            return;
        }
        let mut indices = BTreeMap::new();
        let mut motions = Vec::new();
        let mut rows = Vec::new();
        let mut pairs = Vec::new();
        for (&id, j) in self.objects.iter_mut().filter(|(_, j)| j.world == world) {
            j.reaction = Reaction::default();
            let c = &j.config;
            let [a, b] = j.bodies;
            let (x, y) = (&bodies[&a], &bodies[&b]);
            if !x.enabled || !y.enabled || c.kind == Kind::Ignore || (!x.active() && !y.active()) {
                continue;
            }
            let start = rows.len();
            let mut g = Geometry::new(c, x, y);
            if c.enabled(EnableUnpinned) {
                g.angle = c.anchors[0].world(x).r.to_angle()
            }
            build(c, g, h, &mut rows);
            if rows.len() == start {
                j.impulses.clear();
                continue;
            }
            let endpoints = [(a, x), (b, y)].map(|(key, body)| {
                *indices.entry(key).or_insert_with(|| {
                    motions.push(Motion::from_body(body));
                    motions.len() - 1
                })
            });
            // Apply last solve's scalar impulses with today's axes, masses,
            // motor caps and lever arms. The iterative solve applies deltas.
            let active = &mut rows[start..];
            if warm_start && j.impulses.len() == active.len() {
                let [a, b] = endpoints;
                let mut p = [motions[a], motions[b]];
                for i in 0..active.len() {
                    let row = &mut active[i];
                    row.apply(&mut p, j.impulses[i].clamp(row.lower, row.upper));
                    if let Some(radius) = row.disk {
                        let v = Vec2::new(active[i - 1].impulse, active[i].impulse)
                            .clamp_length_max(radius);
                        active[i - 1].apply(&mut p, v.x);
                        active[i].apply(&mut p, v.y);
                    }
                }
                motions[a] = p[0];
                motions[b] = p[1];
            }
            pairs.push((id, endpoints, start..rows.len()));
        }
        // Iterate over the island, not all rows of a single pair in isolation.
        for _ in 0..8 {
            for (_, [a, b], range) in &pairs {
                let mut p = [motions[*a], motions[*b]];
                for i in range.clone() {
                    rows[i].solve(&mut p);
                    if let Some(radius) = rows[i].disk {
                        let v = Vec2::new(rows[i - 1].impulse, rows[i].impulse)
                            .clamp_length_max(radius);
                        rows[i - 1].apply(&mut p, v.x);
                        rows[i].apply(&mut p, v.y);
                    }
                }
                motions[*a] = p[0];
                motions[*b] = p[1];
            }
        }
        for (id, i) in indices {
            let m = motions[i];
            let b = bodies.get_mut(&id).unwrap();
            if b.kind == DYNAMIC && (b.v != m.v || b.omega != m.omega) {
                if !b.awake {
                    b.wake()
                }
                b.v = m.v;
                b.omega = m.omega;
                b.constrain();
            }
        }
        for (id, _, range) in pairs {
            let j = self.objects.get_mut(&id).unwrap();
            let r = &mut j.reaction;
            j.impulses.clear();
            for row in &rows[range] {
                j.impulses.push(row.impulse);
                let f = row.impulse / h;
                if row.axis == Vec2::ZERO {
                    r.torque += f
                } else {
                    r.force += row.axis * f
                }
                match row.channel {
                    Channel::Motor => r.motor += f,
                    Channel::Spring => r.spring += f,
                    Channel::Constraint => {}
                }
            }
            if r.force.length_squared() > j.config[ForceThreshold].powi(2)
                || r.torque.abs() > j.config[TorqueThreshold]
            {
                self.events.entry(world).or_default().insert(id);
            }
        }
    }
}
pub(super) fn queries(vm: &mut Runtime, e: &Shared, api: Api) {
    api.bind(
        vm,
        e,
        "PhysicsJoint_GetCurrentConstraintForce_Injected",
        2,
        |e, vm, a| {
            let id = body_id(vm, &a[0])?;
            let f = store(e)?.dynamics.joints.get(id, None)?.reaction.force;
            let v = e.layouts.new_vec2(vm, f)?;
            put(vm, &a[1], v)?;
            Ok(None)
        },
    );
    let names: &[(Option<Kind>, &[&str])] = &[
        (
            None,
            &[
                "CurrentConstraintTorque",
                "CurrentLinearSeparation",
                "CurrentAngularSeparation",
            ],
        ),
        (
            Some(Kind::Distance),
            &["CurrentDistance", "CurrentMotorForce", "CurrentSpringForce"],
        ),
        (
            Some(Kind::Hinge),
            &[
                "Angle",
                "CurrentSpeed",
                "CurrentMotorTorque",
                "CurrentSpringTorque",
            ],
        ),
        (
            Some(Kind::Wheel),
            &["CurrentMotorTorque", "CurrentSpringForce"],
        ),
        (
            Some(Kind::Slider),
            &[
                "CurrentMotorForce",
                "CurrentSpringForce",
                "CurrentTranslation",
                "CurrentSpeed",
            ],
        ),
    ];
    for &(kind, ops) in names {
        let prefix = kind
            .map(Kind::prefix)
            .unwrap_or_else(|| "PhysicsJoint".into());
        for &op in ops {
            api.bind(
                vm,
                e,
                &format!("{prefix}_Get{op}_Injected"),
                1,
                move |e, vm, a| {
                    let id = body_id(vm, &a[0])?;
                    let g = store(e)?;
                    let s = &g.dynamics;
                    let j = s.joints.get(id, kind)?;
                    let c = &j.config;
                    let (x, y) = (&s.bodies[&j.bodies[0]], &s.bodies[&j.bodies[1]]);
                    let mut geo = Geometry::new(c, x, y);
                    if c.enabled(EnableUnpinned) {
                        geo.angle = c.anchors[0].world(x).r.to_angle()
                    }
                    Ok(Some(Value::F32(match op {
                        "CurrentConstraintTorque" => j.reaction.torque,
                        "CurrentMotorForce" | "CurrentMotorTorque" => j.reaction.motor,
                        "CurrentSpringForce" | "CurrentSpringTorque" => j.reaction.spring,
                        "CurrentDistance" => geo.delta.length(),
                        "Angle" => geo.angle.to_degrees(),
                        "CurrentLinearSeparation" => geo.linear_error(c),
                        "CurrentAngularSeparation" => geo.angular_error(c),
                        "CurrentTranslation" => geo.translation(),
                        "CurrentSpeed" if c.kind == Kind::Slider => geo.slide_speed(x, y),
                        "CurrentSpeed" => if c.enabled(EnableUnpinned) {
                            x.omega
                        } else {
                            y.omega - x.omega
                        }
                        .to_degrees(),
                        _ => unreachable!(),
                    })))
                },
            );
        }
    }
}
