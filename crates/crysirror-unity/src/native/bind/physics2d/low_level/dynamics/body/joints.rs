// SPDX-License-Identifier: MPL-2.0
//! PhysicsCore2D joint handles share the body's world slot. A joint owns
//! neither endpoint. Removing either endpoint invalidates all typed views.
use super::*;
use std::collections::BTreeSet;
mod config;
mod solver;
use config::{Config, Field};
use solver::Reaction;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Kind {
    Distance,
    Ignore,
    Relative,
    Slider,
    Hinge,
    Fixed,
    Wheel,
}
const KINDS: [Kind; 7] = [
    Kind::Distance,
    Kind::Ignore,
    Kind::Relative,
    Kind::Slider,
    Kind::Hinge,
    Kind::Fixed,
    Kind::Wheel,
];
impl Kind {
    fn ty(self) -> String {
        format!("Physics{self:?}Joint")
    }
    fn prefix(self) -> String {
        if self == Self::Ignore {
            "IgnorePhysicsJoint".into()
        } else {
            format!("{self:?}Joint")
        }
    }
}
pub(super) struct Joint {
    pub(super) slots: Slots,
    pub(super) world: u32,
    bodies: [u64; 2],
    config: Config,
    reaction: Reaction,
    impulses: Vec<f32>,
}
#[derive(Default)]
pub(in super::super) struct Joints {
    pub(super) objects: BTreeMap<u64, Joint>,
    next: u32,
    pub(super) events: BTreeMap<u32, BTreeSet<u64>>,
}
impl Joints {
    fn get(&self, id: u64, kind: Option<Kind>) -> R<&Joint> {
        self.objects
            .get(&id)
            .filter(|j| kind.is_none_or(|k| k == j.config.kind))
            .ok_or_else(|| host("invalid physics joint or joint type"))
    }
    fn get_mut(&mut self, id: u64, kind: Option<Kind>) -> R<&mut Joint> {
        self.objects
            .get_mut(&id)
            .filter(|j| kind.is_none_or(|k| k == j.config.kind))
            .ok_or_else(|| host("invalid physics joint or joint type"))
    }
    pub(in super::super) fn remove_body(&mut self, id: u64) {
        self.objects.retain(|_, j| !j.bodies.contains(&id));
    }
    pub(in super::super) fn forget_world(&mut self, world: u32) {
        self.events.remove(&world);
    }
    pub(in super::super) fn begin_step(&mut self, world: u32) -> BTreeSet<(u64, u64)> {
        if let Some(events) = self.events.get_mut(&world) {
            events.clear()
        }
        self.objects
            .values()
            .filter(|j| {
                j.world == world
                    && (j.config.kind == Kind::Ignore || !j.config.enabled(Field::CollideConnected))
            })
            .map(|j| {
                let [a, b] = j.bodies;
                (a.min(b), a.max(b))
            })
            .collect()
    }
}
impl State {
    fn wake_pair(&mut self, pair: [u64; 2]) {
        for id in pair {
            if let Some(b) = self.bodies.get_mut(&id) {
                b.wake()
            }
        }
    }
    fn create_joint(&mut self, world: u32, ids: [u64; 2], mut config: Config) -> R<u64> {
        let [a, b] = ids;
        if a == b
            || !self.worlds.contains_key(&world)
            || ids
                .iter()
                .any(|id| self.bodies.get(id).is_none_or(|v| v.world != world))
        {
            return Ok(0);
        }
        if self.joints.objects.len() >= crate::MAX_OBJECTS {
            return Err(host("physics joint limit"));
        }
        config.resolve(&self.bodies[&a], &self.bodies[&b]);
        self.joints.next = self
            .joints
            .next
            .checked_add(1)
            .ok_or_else(|| host("physics joint handles exhausted"))?;
        let key = (1u64 << 48) | (((world as u16 - 1) as u64) << 32) | self.joints.next as u64;
        self.joints.objects.insert(
            key,
            Joint {
                slots: Slots::default(),
                world,
                bodies: ids,
                config,
                reaction: Reaction::default(),
                impulses: Vec::new(),
            },
        );
        self.wake_pair(ids);
        Ok(key)
    }
    fn destroy_joint(&mut self, id: u64, key: i32) -> bool {
        if self
            .joints
            .objects
            .get(&id)
            .is_none_or(|j| j.slots.owner_key != key)
        {
            return false;
        }
        if let Some(j) = self.joints.objects.remove(&id) {
            self.wake_pair(j.bodies);
        }
        true
    }
}

fn definitions(vm: &mut Runtime, e: &Shared, api: Api, kind: Kind) {
    let prefix = kind.prefix();
    let count = if kind == Kind::Ignore { 1 } else { 2 };
    api.bind(
        vm,
        e,
        &format!("{prefix}_GetDefaultDefinition_Injected"),
        count,
        move |e, vm, a| {
            let v = if count == 2
                && bool_arg(&a[0])?
                && let Some(value) =
                    settings::project_definition(e, true, &format!("{}Definition", kind.ty()))?
            {
                value
            } else {
                Config::new(kind).value(e, vm, api, [0, 0], true)?
            };
            put(vm, &a[count - 1], v)?;
            Ok(None)
        },
    );
    api.bind(
        vm,
        e,
        &format!("{prefix}_Create_Injected"),
        3,
        move |e, vm, a| {
            let world = world_id(vm, &a[0])?;
            let def = deref(vm, &a[1])?;
            let mut ids = [0; 2];
            for (i, name) in ["m_BodyA", "m_BodyB"].into_iter().enumerate() {
                let body = member(vm, &def, name)?;
                ids[i] = body_id(vm, &body)?;
            }
            let cfg = Config::read(kind, e, vm, &def, true)?;
            let id = store(e)?.dynamics.create_joint(world, ids, cfg)?;
            api.out(e, vm, &kind.ty(), &id.to_le_bytes(), &a[2])
        },
    );
    api.bind(
        vm,
        e,
        &format!("{prefix}_ReadDefinition_Injected"),
        2,
        move |e, vm, a| {
            let id = body_id(vm, &a[0])?;
            let g = store(e)?;
            let j = g.dynamics.joints.get(id, Some(kind))?;
            let v = j.config.value(e, vm, api, j.bodies, false)?;
            put(vm, &a[1], v)?;
            Ok(None)
        },
    );
    api.bind(
        vm,
        e,
        &format!("{prefix}_WriteDefinition_Injected"),
        2,
        move |e, vm, a| {
            let id = body_id(vm, &a[0])?;
            let def = deref(vm, &a[1])?;
            let cfg = Config::read(kind, e, vm, &def, false)?;
            let mut g = store(e)?;
            let j = g.dynamics.joints.get_mut(id, Some(kind))?;
            j.config = cfg;
            j.impulses.clear();
            Ok(None)
        },
    );
}
pub(super) fn install(vm: &mut Runtime, e: &Shared, api: Api) {
    for kind in KINDS {
        definitions(vm, e, api, kind);
        config::properties(vm, e, api, Some(kind));
    }
    config::properties(vm, e, api, None);
    solver::queries(vm, e, api);
    api.bind(vm, e, "PhysicsJoint_IsValid_Injected", 1, |e, vm, a| {
        let id = body_id(vm, &a[0])?;
        Ok(boolean(store(e)?.dynamics.joints.objects.contains_key(&id)))
    });
    api.bind(
        vm,
        e,
        "PhysicsJoint_GetJointType_Injected",
        1,
        |e, vm, a| {
            let id = body_id(vm, &a[0])?;
            Ok(Some(Value::I32(
                store(e)?.dynamics.joints.get(id, None)?.config.kind as i32,
            )))
        },
    );
    for name in ["World", "BodyA", "BodyB"] {
        api.bind(
            vm,
            e,
            &format!("PhysicsJoint_Get{name}_Injected"),
            2,
            move |e, vm, a| {
                let id = body_id(vm, &a[0])?;
                let g = store(e)?;
                let j = g.dynamics.joints.get(id, None)?;
                match name {
                    "World" => api.out(e, vm, "PhysicsWorld", &j.world.to_le_bytes(), &a[1]),
                    _ => api.out(
                        e,
                        vm,
                        "PhysicsBody",
                        &j.bodies[usize::from(name == "BodyB")].to_le_bytes(),
                        &a[1],
                    ),
                }
            },
        );
    }
    api.bind(vm, e, "PhysicsJoint_WakeBodies_Injected", 1, |e, vm, a| {
        let id = body_id(vm, &a[0])?;
        let mut g = store(e)?;
        let pair = g.dynamics.joints.get(id, None)?.bodies;
        g.dynamics.wake_pair(pair);
        Ok(None)
    });
    api.bind(vm, e, "PhysicsJoint_Destroy_Injected", 2, |e, vm, a| {
        let id = body_id(vm, &a[0])?;
        Ok(boolean(
            store(e)?.dynamics.destroy_joint(id, a[1].as_i32()?),
        ))
    });
    api.bind(
        vm,
        e,
        "PhysicsJoint_DestroyBatch_Injected",
        if e.since(6000, 7) { 2 } else { 1 },
        |e, vm, a| {
            let ids = batch::records(vm, &a[0], 8)?;
            let key = if a.len() == 2 { a[1].as_i32()? } else { 0 };
            let mut g = store(e)?;
            for row in ids.chunks_exact(8) {
                g.dynamics
                    .destroy_joint(u64::from_le_bytes(row.try_into().unwrap()), key);
            }
            Ok(None)
        },
    );
    for (owner, count) in [("Body", true), ("Body", false), ("World", false)] {
        let op = if count { "JointCount" } else { "Joints" };
        api.bind(
            vm,
            e,
            &format!("Physics{owner}_Get{op}_Injected"),
            if count { 1 } else { 3 },
            move |e, vm, a| {
                let world = owner == "World";
                let id = if world {
                    world_id(vm, &a[0])? as u64
                } else {
                    body_id(vm, &a[0])?
                };
                let ids: Vec<_> = store(e)?
                    .dynamics
                    .joints
                    .objects
                    .iter()
                    .filter(|(_, j)| {
                        if world {
                            j.world as u64 == id
                        } else {
                            j.bodies.contains(&id)
                        }
                    })
                    .map(|(&key, _)| key)
                    .collect();
                if count {
                    return Ok(Some(Value::I32(ids.len() as i32)));
                }
                api.handles(e, vm, &a[1], &a[2], ids.into_iter().map(u64::to_le_bytes))
            },
        );
    }
    api.bind(
        vm,
        e,
        "PhysicsWorld_GetJointThresholdEvents_Injected",
        2,
        move |e, vm, a| {
            let world = world_id(vm, &a[0])?;
            let ty = e.managed_type(vm, &api.name("PhysicsEvents+JointThresholdEvent"))?;
            let stride = vm
                .unmanaged_size(&ty)?
                .filter(|n| matches!(n, 12 | 16))
                .ok_or_else(|| host("invalid joint threshold event layout"))?;
            let mut data = Vec::new();
            if let Some(events) = store(e)?.dynamics.joints.events.get(&world) {
                for id in events {
                    data.extend_from_slice(&id.to_le_bytes());
                    // The trailing pointer is opaque native callback storage.
                    data.resize(data.len() + stride - 8, 0);
                }
            }
            api.buffer(e, vm, &Value::I32(2), &a[1], &data, stride)
        },
    );
}
