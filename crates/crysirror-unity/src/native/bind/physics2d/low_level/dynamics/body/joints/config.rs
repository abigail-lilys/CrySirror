// SPDX-License-Identifier: MPL-2.0
//! The managed definitions change layout between releases. Decode by field
//! identity, not offsets. Store only values, never CLR references.
use super::*;
use std::ops::{Index, IndexMut};
#[derive(Clone, Copy)]
pub(super) struct Frame {
    pub p: Vec2,
    pub r: Vec2,
}
impl Frame {
    fn read(e: &Engine, vm: &mut Runtime, v: &Value) -> R<Self> {
        let p = vector(e, vm, v, "position")?;
        if !p.is_finite() {
            return Err(host("invalid joint anchor"));
        }
        let rot = member(vm, v, "rotation")?;
        Ok(Self {
            p,
            r: rotation(e, vm, &rot)?,
        })
    }
    fn value(self, e: &Engine, vm: &mut Runtime, api: Api) -> R<Value> {
        let p = e.layouts.new_vec2(vm, self.p)?;
        let r = rotate_value(api, e, vm, self.r)?;
        named(
            e,
            vm,
            &api.name("PhysicsTransform"),
            &[("position", p), ("rotation", r)],
        )
    }
    pub fn world(self, b: &Body) -> Self {
        Self {
            p: b.position + b.rot.rotate(self.p),
            r: b.rot.rotate(self.r),
        }
    }
    fn local(self, b: &Body) -> Self {
        let inv = Vec2::new(b.rot.x, -b.rot.y);
        Self {
            p: inv.rotate(self.p - b.position),
            r: inv.rotate(self.r),
        }
    }
}
macro_rules! fields {
    ($($name:ident),*)=>{
        #[derive(Clone,Copy,Debug,PartialEq,Eq)]
        pub(super) enum Field { $($name,)* Count }
        impl Field {
            fn name(self)->&'static str {match self {$(Self::$name=>concat!("m_",stringify!($name)),)* Self::Count=>unreachable!()}}
        }
    }
}
fields!(
    CollideConnected,
    ForceThreshold,
    TorqueThreshold,
    TuningFrequency,
    TuningDamping,
    EnableMotor,
    MotorSpeed,
    MaxMotorForce,
    MaxMotorTorque,
    EnableSpring,
    SpringFrequency,
    SpringDamping,
    EnableLimit,
    Distance,
    SpringLowerForce,
    SpringUpperForce,
    MinDistanceLimit,
    MaxDistanceLimit,
    EnableUnpinned,
    SpringTargetAngle,
    LowerAngleLimit,
    UpperAngleLimit,
    SpringTargetTranslation,
    LowerTranslationLimit,
    UpperTranslationLimit,
    LinearFrequency,
    LinearDamping,
    AngularFrequency,
    AngularDamping,
    AngularVelocity,
    MaxForce,
    MaxTorque,
    SpringLinearFrequency,
    SpringAngularFrequency,
    SpringLinearDamping,
    SpringAngularDamping,
    SpringMaxForce,
    SpringMaxTorque
);
use Field::*;
fn fields(kind: Option<Kind>) -> &'static [Field] {
    match kind {
        None => &[
            CollideConnected,
            ForceThreshold,
            TorqueThreshold,
            TuningFrequency,
            TuningDamping,
        ],
        Some(Kind::Ignore) => &[],
        Some(Kind::Distance) => &[
            Distance,
            EnableSpring,
            SpringFrequency,
            SpringDamping,
            SpringLowerForce,
            SpringUpperForce,
            EnableMotor,
            MotorSpeed,
            MaxMotorForce,
            EnableLimit,
            MinDistanceLimit,
            MaxDistanceLimit,
        ],
        Some(Kind::Slider) => &[
            EnableSpring,
            SpringFrequency,
            SpringDamping,
            SpringTargetTranslation,
            EnableMotor,
            MotorSpeed,
            MaxMotorForce,
            EnableLimit,
            LowerTranslationLimit,
            UpperTranslationLimit,
        ],
        Some(Kind::Wheel) => &[
            EnableSpring,
            SpringFrequency,
            SpringDamping,
            EnableMotor,
            MotorSpeed,
            MaxMotorTorque,
            EnableLimit,
            LowerTranslationLimit,
            UpperTranslationLimit,
        ],
        Some(Kind::Hinge) => &[
            EnableUnpinned,
            EnableSpring,
            SpringTargetAngle,
            SpringFrequency,
            SpringDamping,
            EnableMotor,
            MotorSpeed,
            MaxMotorTorque,
            EnableLimit,
            LowerAngleLimit,
            UpperAngleLimit,
        ],
        Some(Kind::Fixed) => &[
            LinearFrequency,
            LinearDamping,
            AngularFrequency,
            AngularDamping,
        ],
        Some(Kind::Relative) => &[
            AngularVelocity,
            MaxForce,
            MaxTorque,
            SpringLinearFrequency,
            SpringAngularFrequency,
            SpringLinearDamping,
            SpringAngularDamping,
            SpringMaxForce,
            SpringMaxTorque,
        ],
    }
}
impl Field {
    fn boolean(self) -> bool {
        matches!(
            self,
            CollideConnected | EnableMotor | EnableSpring | EnableLimit | EnableUnpinned
        )
    }
    fn parse(self, v: &Value) -> R<f32> {
        if self.boolean() {
            return Ok(if bool_arg(v)? { 1. } else { 0. });
        }
        let f = finite(f32_arg(v)?)?;
        match self {
            MotorSpeed
            | AngularVelocity
            | SpringLowerForce
            | SpringTargetTranslation
            | SpringTargetAngle
            | LowerTranslationLimit
            | UpperTranslationLimit
            | LowerAngleLimit
            | UpperAngleLimit => Ok(f),
            _ => nonnegative(f),
        }
    }
    fn value(self, c: &Config) -> Value {
        if self.boolean() {
            Value::I32(c.enabled(self) as i32)
        } else {
            Value::F32(c[self])
        }
    }
}
pub(super) struct Config {
    pub kind: Kind,
    pub anchors: [Frame; 2],
    pub velocity: Vec2,
    values: [f32; Count as usize],
    world_drawing: bool,
    draw_scale: f32,
    auto_anchor: [bool; 2],
    auto_axis: bool,
    auto_distance: bool,
}
impl Index<Field> for Config {
    type Output = f32;
    fn index(&self, f: Field) -> &f32 {
        &self.values[f as usize]
    }
}
impl IndexMut<Field> for Config {
    fn index_mut(&mut self, f: Field) -> &mut f32 {
        &mut self.values[f as usize]
    }
}
impl Config {
    pub fn enabled(&self, f: Field) -> bool {
        self[f] != 0.
    }
    pub fn new(kind: Kind) -> Self {
        // 6000.7 Linux Player GetDefaultDefinition (no project settings).
        let mut c = Config {
            kind,
            anchors: [Frame {
                p: Vec2::ZERO,
                r: Vec2::X,
            }; 2],
            velocity: Vec2::ZERO,
            values: [0.; Count as usize],
            world_drawing: true,
            draw_scale: 1.,
            auto_anchor: [false; 2],
            auto_axis: matches!(kind, Kind::Wheel | Kind::Slider),
            auto_distance: kind == Kind::Distance,
        };
        c[ForceThreshold] = 1e6;
        c[TorqueThreshold] = 1e6;
        c[TuningFrequency] = 60.;
        c[TuningDamping] = 2.;
        if kind == Kind::Distance {
            c[Distance] = 1.;
            c[MaxDistanceLimit] = 1e5;
            c[SpringLowerForce] = -f32::MAX;
            c[SpringUpperForce] = f32::MAX;
        }
        if kind == Kind::Wheel {
            c[EnableSpring] = 1.;
            c[SpringFrequency] = 1.;
            c[SpringDamping] = 0.7;
        }
        c
    }
    pub fn resolve(&mut self, a: &Body, b: &Body) {
        let mut x = self.anchors[0].world(a);
        let mut y = self.anchors[1].world(b);
        if self.auto_anchor[0] {
            x = y;
            self.anchors[0] = x.local(a)
        }
        if self.auto_anchor[1] {
            y = x;
            self.anchors[1] = y.local(b)
        }
        let d = y.p - x.p;
        if self.auto_distance {
            self[Distance] = d.length()
        }
        if self.auto_axis
            && let Some(dir) = d.try_normalize()
        {
            x.r = dir;
            self.anchors[0].r = x.local(a).r;
            if self.kind == Kind::Slider {
                y.r = dir;
                self.anchors[1].r = y.local(b).r;
            }
        }
    }
    pub fn read(kind: Kind, e: &Engine, vm: &mut Runtime, v: &Value, create: bool) -> R<Self> {
        let mut c = Self::new(kind);
        if e.since(6000, 5) {
            c.world_drawing = bool_arg(&member(vm, v, "m_WorldDrawing")?)?;
        }
        if kind == Kind::Ignore {
            return Ok(c);
        }
        for (i, key) in ["m_LocalAnchorA", "m_LocalAnchorB"].into_iter().enumerate() {
            let anchor = member(vm, v, key)?;
            c.anchors[i] = Frame::read(e, vm, &anchor)?;
        }
        c.draw_scale = finite(f32_arg(&member(vm, v, "m_DrawScale")?)?)?;
        if kind == Kind::Relative {
            c.velocity = vector(e, vm, v, "m_LinearVelocity")?;
            if !c.velocity.is_finite() {
                return Err(host("invalid relative velocity"));
            }
        }
        let auto = create && e.since(6000, 7);
        if auto {
            c.auto_anchor = [
                bool_arg(&member(vm, v, "m_AutoAnchorA")?)?,
                bool_arg(&member(vm, v, "m_AutoAnchorB")?)?,
            ];
        }
        c.auto_axis = auto && c.auto_axis && bool_arg(&member(vm, v, "m_AutoAxis")?)?;
        c.auto_distance = auto && c.auto_distance && bool_arg(&member(vm, v, "m_AutoDistance")?)?;
        for &f in fields(None).iter().chain(fields(Some(kind))) {
            c[f] = f.parse(&member(vm, v, f.name())?)?;
        }
        Ok(c)
    }
    pub fn value(
        &self,
        e: &Engine,
        vm: &mut Runtime,
        api: Api,
        ids: [u64; 2],
        defaults: bool,
    ) -> R<Value> {
        let ty = e.managed_type(vm, &api.name("PhysicsBody"))?;
        let mut data = vec![
            (
                "m_BodyA",
                vm.native_value_from_image(&ty, &ids[0].to_le_bytes())?,
            ),
            (
                "m_BodyB",
                vm.native_value_from_image(&ty, &ids[1].to_le_bytes())?,
            ),
        ];
        if e.since(6000, 5) {
            data.push(("m_WorldDrawing", Value::I32(self.world_drawing as i32)))
        }
        if self.kind != Kind::Ignore {
            data.push(("m_LocalAnchorA", self.anchors[0].value(e, vm, api)?));
            data.push(("m_LocalAnchorB", self.anchors[1].value(e, vm, api)?));
            data.push(("m_DrawScale", Value::F32(self.draw_scale)));
            if defaults && e.since(6000, 7) {
                if self.auto_axis {
                    data.push(("m_AutoAxis", Value::I32(1)))
                }
                if self.auto_distance {
                    data.push(("m_AutoDistance", Value::I32(1)))
                }
            }
            if self.kind == Kind::Relative {
                data.push(("m_LinearVelocity", e.layouts.new_vec2(vm, self.velocity)?))
            }
            for &f in fields(None).iter().chain(fields(Some(self.kind))) {
                data.push((f.name(), f.value(self)))
            }
        }
        named(
            e,
            vm,
            &api.name(&format!("{}Definition", self.kind.ty())),
            &data,
        )
    }
}
// Linux 0x1517d1a–0x1517d3a: visual changes leave warm-start impulses
// and sleeping state alone. The scale range is inclusive at both ends.
fn drawing(vm: &mut Runtime, e: &Shared, api: Api) {
    for scale in [false, true] {
        let suffix = if scale { "DrawScale" } else { "WorldDrawing" };
        for write in [false, true] {
            let op = if write { "Set" } else { "Get" };
            api.bind(
                vm,
                e,
                &format!("PhysicsJoint_{op}{suffix}_Injected"),
                if write { 2 } else { 1 },
                move |e, vm, a| {
                    let id = body_id(vm, &a[0])?;
                    let mut g = store(e)?;
                    let Some(j) = g.dynamics.joints.objects.get_mut(&id) else {
                        e.warn("Drawing property on invalid PhysicsJoint");
                        return Ok(if write {
                            None
                        } else if scale {
                            Some(Value::F32(0.))
                        } else {
                            boolean(false)
                        });
                    };
                    if !write {
                        return Ok(if scale {
                            Some(Value::F32(j.config.draw_scale))
                        } else {
                            boolean(j.config.world_drawing)
                        });
                    }
                    if scale {
                        let v = f32_arg(&a[1])?;
                        if (0.0001..=10.).contains(&v) {
                            j.config.draw_scale = v;
                        }
                    } else {
                        j.config.world_drawing = bool_arg(&a[1])?;
                    }
                    Ok(None)
                },
            );
        }
    }
}

pub(super) fn properties(vm: &mut Runtime, e: &Shared, api: Api, kind: Option<Kind>) {
    if kind.is_none() {
        drawing(vm, e, api);
    }
    let prefix = kind
        .map(Kind::prefix)
        .unwrap_or_else(|| "PhysicsJoint".into());
    for &f in fields(kind) {
        let name = match f {
            LowerAngleLimit => "LowerLimit",
            UpperAngleLimit => "UpperLimit",
            _ => &f.name()[2..],
        };
        api.bind(
            vm,
            e,
            &format!("{prefix}_Get{name}_Injected"),
            1,
            move |e, vm, a| {
                let id = body_id(vm, &a[0])?;
                Ok(Some(
                    f.value(&store(e)?.dynamics.joints.get(id, kind)?.config),
                ))
            },
        );
        api.bind(
            vm,
            e,
            &format!("{prefix}_Set{name}_Injected"),
            2,
            move |e, vm, a| {
                let id = body_id(vm, &a[0])?;
                let value = f.parse(&a[1])?;
                let mut g = store(e)?;
                let j = g.dynamics.joints.get_mut(id, kind)?;
                if j.config[f] != value {
                    j.config[f] = value;
                    j.impulses.clear();
                }
                Ok(None)
            },
        );
    }
    let vectors: &[&str] = match kind {
        None => &["LocalAnchorA", "LocalAnchorB"],
        Some(Kind::Relative) => &["LinearVelocity"],
        _ => &[],
    };
    for &name in vectors {
        let velocity = name == "LinearVelocity";
        let i = usize::from(name == "LocalAnchorB");
        api.bind(
            vm,
            e,
            &format!("{prefix}_Get{name}_Injected"),
            2,
            move |e, vm, a| {
                let id = body_id(vm, &a[0])?;
                let g = store(e)?;
                let cfg = &g.dynamics.joints.get(id, kind)?.config;
                let v = if velocity {
                    e.layouts.new_vec2(vm, cfg.velocity)?
                } else {
                    cfg.anchors[i].value(e, vm, api)?
                };
                put(vm, &a[1], v)?;
                Ok(None)
            },
        );
        api.bind(
            vm,
            e,
            &format!("{prefix}_Set{name}_Injected"),
            2,
            move |e, vm, a| {
                let id = body_id(vm, &a[0])?;
                let v = deref(vm, &a[1])?;
                let mut g = store(e)?;
                let j = g.dynamics.joints.get_mut(id, kind)?;
                let cfg = &mut j.config;
                if velocity {
                    let vel = e.layouts.vec2(vm, &v)?;
                    if !vel.is_finite() {
                        return Err(host("invalid relative velocity"));
                    }
                    cfg.velocity = vel;
                } else {
                    cfg.anchors[i] = Frame::read(e, vm, &v)?;
                }
                j.impulses.clear();
                Ok(None)
            },
        );
    }
}
