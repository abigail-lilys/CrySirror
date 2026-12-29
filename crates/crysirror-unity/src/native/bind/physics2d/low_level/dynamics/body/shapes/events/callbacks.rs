// SPDX-License-Identifier: MPL-2.0
//! PhysicsCore2D callbacks use weak managed identities. The returned target
//! arrays contain value events, not object pointers. Their managed getters
//! resolve the target again, so rebinding or destroying B during A's handler
//! is visible before dispatch reaches B.
use super::*;
mod before;
use crysirror_dotnet::clr::{heap::WeakObject, value::ManagedByRef};
use std::collections::HashSet;

#[derive(Clone, Copy)]
enum Family {
    Body,
    Trigger,
    Contact,
    Joint,
}
const FAMILIES: [Family; 4] = [
    Family::Body,
    Family::Trigger,
    Family::Contact,
    Family::Joint,
];
impl Family {
    fn name(self) -> &'static str {
        match self {
            Self::Body => "BodyUpdate",
            Self::Trigger => "Trigger",
            Self::Contact => "Contact",
            Self::Joint => "JointThreshold",
        }
    }
    fn records(self) -> &'static [&'static str] {
        match self {
            Self::Body => &["BodyUpdate"],
            Self::Trigger => &["TriggerBegin", "TriggerEnd"],
            Self::Contact => &["ContactBegin", "ContactEnd"],
            Self::Joint => &["JointThreshold"],
        }
    }
    // No managed work to schedule when the journal has no events of this
    // kind. In particular, older managed wrappers allocate two buffers.
    fn pending(self, s: &State, world: u32) -> bool {
        match self {
            Self::Body => !s.worlds[&world].updates.is_empty(),
            Self::Joint => s.joints.events.get(&world).is_some_and(|v| !v.is_empty()),
            Self::Contact | Self::Trigger => {
                s.shapes.journals.get(&(world as u16 - 1)).is_some_and(|j| {
                    if matches!(self, Self::Trigger) {
                        !j.entered.is_empty() || !j.exited.is_empty()
                    } else {
                        !j.began.is_empty() || !j.ended.is_empty()
                    }
                })
            }
        }
    }
    fn auto(self, w: &mut World) -> &mut bool {
        match self {
            Self::Body => &mut w.auto_body,
            Self::Trigger => &mut w.auto_trigger,
            Self::Contact => &mut w.auto_contact,
            Self::Joint => &mut w.auto_joint,
        }
    }
}
impl Event {
    fn targets(self) -> (&'static str, [u64; 2]) {
        match self {
            Self::Body(ev) => ("Body", [ev.id, 0]),
            Self::Joint(id) => ("Joint", [id, 0]),
            Self::Trigger(((a, b), _)) => ("Shape", [a, b]),
            Self::Contact((t, _)) | Self::Hit(t) => ("Shape", [t.pair.0, t.pair.1]),
        }
    }
}

impl State {
    fn callback(&mut self, vm: &Runtime, kind: &str, id: u64) -> Option<WeakObject> {
        let target = user_data::slots(self, kind, id)?.callback?;
        vm.heap.is_live(target.object()).then_some(target)
    }
    fn set_callback(&mut self, kind: &str, id: u64, target: Option<WeakObject>) -> bool {
        let Some(s) = user_data::slots(self, kind, id) else {
            return false;
        };
        s.callback = target;
        if kind == "Chain" {
            for key in &self.shapes.chains[&id].segments {
                if let Some(shape) = self.shapes.objects.get_mut(key) {
                    shape.slots.callback = target
                }
            }
        }
        true
    }
    fn callback_count(&self, vm: &Runtime, world: u32) -> R<i32> {
        if !self.worlds.contains_key(&world) {
            return Err(host("invalid physics callback world"));
        }
        // The 6000.7 API counts distinct target objects, including targets
        // shared by a chain and its segments. Object.GetHashCode can collide.
        let mut seen = HashSet::new();
        let mut visit = |s: &Slots| {
            if let Some(t) = s.callback
                && vm.heap.is_live(t.object())
            {
                seen.insert(t);
            }
        };
        for b in self.bodies.values().filter(|b| b.world == world) {
            visit(&b.slots);
            for id in &b.shapes {
                if let Some(sh) = self.shapes.objects.get(id) {
                    visit(&sh.slots)
                }
            }
        }
        let slot = world as u16 - 1;
        for (&id, chain) in &self.shapes.chains {
            if (id >> 32) as u16 == slot {
                visit(&chain.slots)
            }
        }
        for (&id, joint) in &self.joints.objects {
            if (id >> 32) as u16 == slot {
                visit(&joint.slots)
            }
        }
        Ok(seen.len() as i32)
    }
    fn eligible(&mut self, vm: &Runtime, id: u32, op: &str) -> R<Vec<Event>> {
        let mut events = self.records(id, op)?;
        // 6000.7 Linux GetContactCallbackTargets 0x168c341/0x168c437
        // retains a pair once if either shape has a target.
        events.retain(|ev| {
            let (kind, ids) = ev.targets();
            ids.into_iter()
                .any(|id| id != 0 && self.callback(vm, kind, id).is_some())
        });
        Ok(events)
    }
}

fn assign(vm: &Runtime, v: &Value) -> R<Option<WeakObject>> {
    Ok(match v {
        Value::Null => None,
        Value::Object(o) => Some(vm.heap.downgrade(*o)?),
        _ => return Err(host("expected managed physics callback target")),
    })
}
fn target_bytes(
    api: Api,
    e: &Engine,
    vm: &mut Runtime,
    world: u32,
    op: &str,
) -> R<(Vec<u8>, usize)> {
    let events = store(e)?.dynamics.eligible(vm, world, op)?;
    let mut bytes = Vec::new();
    let mut stride = 1;
    for ev in events {
        let value = ev.value(api, e, vm, op)?;
        let row = image(vm, &value)?;
        stride = row.len();
        bytes.extend_from_slice(&row)
    }
    Ok((bytes, stride))
}
impl Api {
    fn callback_buffer(
        self,
        e: &Engine,
        vm: &mut Runtime,
        a: &[Value],
        family: Family,
    ) -> R<Option<Value>> {
        let world = world_id(vm, &a[0])?;
        let kinds = family.records();
        let ty = self.name(&format!(
            "PhysicsCallbacks+{}CallbackTargets",
            family.name()
        ));
        let (bytes, stride) = target_bytes(self, e, vm, world, kinds[0])?;
        self.buffer_with(e, vm, &a[1], &bytes, stride, |vm, first| {
            if kinds.len() == 1 {
                let field = if matches!(family, Family::Body) {
                    "m_BodyUpdateCallbackTargets"
                } else {
                    "m_JointThresholdCallbackTargets"
                };
                let v = named(e, vm, &ty, &[(field, first)])?;
                put(vm, &a[2], v)?;
            } else {
                let (end, size) = target_bytes(self, e, vm, world, kinds[1])?;
                self.buffer_with(e, vm, &a[1], &end, size, |vm, last| {
                    let v = named(
                        e,
                        vm,
                        &ty,
                        &[
                            ("m_BeginCallbackTargets", first),
                            ("m_EndCallbackTargets", last),
                        ],
                    )?;
                    put(vm, &a[2], v)
                })?;
            }
            Ok(())
        })
    }

    // From 6000.7, Send*Callbacks calls into native code. Do the traversal
    // here but keep the original IL interface check, destroyed-object guard
    // and callvirt in PhysicsEvents.Send*Callback. Release the physics mutex
    // before calling any user or Unity code.
    fn send(self, e: &Engine, vm: &mut Runtime, world: u32, family: Family) -> R<()> {
        let name = self.name("PhysicsEvents");
        let module = e.managed_type(vm, &name)?.assembly;
        for &op in family.records() {
            let events = store(e)?.dynamics.eligible(vm, world, op)?;
            if events.is_empty() {
                continue;
            }
            let method = vm.find_method(module, &name, &format!("Send{op}Callback"), 2)?;
            for ev in events {
                let (kind, ids) = ev.targets();
                let value = ev.value(self, e, vm, op)?;
                let ty = vm.runtime_type(&value)?;
                let boxed = vm.box_value(value, &ty)?.as_object()?;
                let _guard = vm.root(boxed)?;
                for id in ids.into_iter().filter(|id| *id != 0) {
                    let target = store(e)?.dynamics.callback(vm, kind, id);
                    if let Some(t) = target {
                        vm.invoke(
                            method.clone(),
                            &[
                                Value::Object(t.object()),
                                Value::ByRef(ManagedByRef::Boxed(boxed)),
                            ],
                        )?;
                    }
                }
            }
        }
        Ok(())
    }
    pub(in super::super::super::super) fn simulate(
        self,
        e: &Engine,
        vm: &mut Runtime,
        id: u32,
        dt: f32,
        phase: Phase,
    ) -> R<()> {
        if !dt.is_finite() || dt < 0. {
            return Err(host("invalid physics time step"));
        }
        {
            let mut state = store(e)?;
            let w = state.dynamics.world(id)?;
            if w.simulating {
                return Err(host("recursive PhysicsWorld.Simulate"));
            }
            if w.paused || dt == 0. {
                return Ok(());
            }
            w.simulating = true;
        }
        let result = (|| {
            let name = self.name("PhysicsEvents");
            let module = e.managed_type(vm, &name)?.assembly;
            let ty = e.managed_type(vm, &self.name("PhysicsWorld"))?;
            let world = vm.native_value_from_image(&ty, &id.to_le_bytes())?;
            let args = [world, Value::F32(dt)];
            vm.invoke_static(module, &name, "InvokePreSimulate", &args)?;
            let stepped = safety::simulate(e, id, || {
                let Some(mut step) = store(e)?.dynamics.start_step(id, dt)? else {
                    return Ok(false);
                };
                let mut reply = None;
                loop {
                    let pending = step.resume(&mut store(e)?.dynamics, reply.take())?;
                    let Some(request) = pending else { break };
                    reply = Some(before::evaluate(self, e, vm, &args[0], request)?);
                }
                if let Some(w) = store(e)?.dynamics.worlds.get_mut(&id) {
                    w.timestamp = e.clock()?.current_time();
                    w.tween.len = 0;
                }
                Ok(true)
            })?;
            if !stepped {
                return Ok(());
            }
            self.write_transforms(e, vm, id, &args[0], phase)?;
            for family in FAMILIES {
                let enabled = {
                    let mut g = store(e)?;
                    let Some(w) = g.dynamics.worlds.get_mut(&id) else {
                        return Ok(());
                    };
                    *family.auto(w) && family.pending(&g.dynamics, id)
                };
                if enabled {
                    vm.invoke_static(
                        module,
                        &name,
                        &format!("Send{}Callbacks", family.name()),
                        &args[..1],
                    )?;
                }
            }
            vm.invoke_static(module, &name, "InvokePostSimulate", &args)?;
            Ok(())
        })();
        if let Some(w) = store(e)?.dynamics.worlds.get_mut(&id) {
            w.simulating = false;
        }
        result
    }
}

pub(super) fn install(vm: &mut Runtime, e: &Shared, api: Api) {
    for (op, filter) in [
        ("ContactFilterCallbacks", true),
        (
            if e.since(6000, 7) {
                "PreContactCallbacks"
            } else {
                "PreSolveCallbacks"
            },
            false,
        ),
    ] {
        for set in [false, true] {
            let action = if set { "Set" } else { "Get" };
            api.bind(
                vm,
                e,
                &format!("PhysicsWorld_{action}{op}_Injected"),
                if set { 2 } else { 1 },
                move |e, vm, a| {
                    let id = world_id(vm, &a[0])?;
                    let mut g = store(e)?;
                    let w = g.dynamics.world(id)?;
                    let flag = if filter {
                        &mut w.filter_callbacks
                    } else {
                        &mut w.pre_callbacks
                    };
                    if set {
                        *flag = bool_arg(&a[1])?;
                        Ok(None)
                    } else {
                        Ok(boolean(*flag))
                    }
                },
            );
        }
    }
    for kind in ["Body", "Shape", "Chain", "Joint"] {
        api.bind(
            vm,
            e,
            &format!("Physics{kind}_GetCallbackTarget_Injected"),
            1,
            move |e, vm, a| {
                let id = body_id(vm, &a[0])?;
                let t = store(e)?.dynamics.callback(vm, kind, id);
                Ok(Some(t.map_or(Value::Null, |t| Value::Object(t.object()))))
            },
        );
        api.bind(
            vm,
            e,
            &format!("Physics{kind}_SetCallbackTarget_Injected"),
            if e.since(6000, 7) { 3 } else { 2 },
            move |e, vm, a| {
                let id = body_id(vm, &a[0])?;
                let t = assign(vm, &a[1])?;
                if !store(e)?.dynamics.set_callback(kind, id, t) {
                    return Err(host("invalid physics callback handle"));
                }
                Ok(None)
            },
        );
        api.bind(
            vm,
            e,
            &format!("Physics{kind}_SetCallbackTargetSpan_Injected"),
            3,
            move |e, vm, a| {
                let bytes = batch::records(vm, &a[0], 8)?;
                let t = assign(vm, &a[1])?;
                let mut g = store(e)?;
                let mut invalid = 0;
                for row in bytes.chunks_exact(8) {
                    let id = u64::from_le_bytes(row.try_into().unwrap());
                    if !g.dynamics.set_callback(kind, id, t) {
                        invalid += 1
                    }
                }
                Ok(Some(Value::I32(invalid)))
            },
        );
    }
    api.bind(
        vm,
        e,
        "PhysicsWorld_GetCallbackTargetCount_Injected",
        1,
        |e, vm, a| {
            let world = world_id(vm, &a[0])?;
            Ok(Some(Value::I32(
                store(e)?.dynamics.callback_count(vm, world)?,
            )))
        },
    );
    for family in FAMILIES {
        let name = family.name();
        for set in [false, true] {
            let op = if set { "Set" } else { "Get" };
            api.bind(
                vm,
                e,
                &format!("PhysicsWorld_{op}Auto{name}Callbacks_Injected"),
                if set { 2 } else { 1 },
                move |e, vm, a| {
                    let world = world_id(vm, &a[0])?;
                    let mut state = store(e)?;
                    let flag = family.auto(state.dynamics.world(world)?);
                    if set {
                        *flag = bool_arg(&a[1])?;
                        Ok(None)
                    } else {
                        Ok(boolean(*flag))
                    }
                },
            );
        }
        api.bind(
            vm,
            e,
            &format!("PhysicsWorld_Get{name}CallbackTargets_Injected"),
            3,
            move |e, vm, a| api.callback_buffer(e, vm, a, family),
        );
        api.bind(
            vm,
            e,
            &format!("PhysicsWorld_Send{name}Callbacks_Injected"),
            1,
            move |e, vm, a| {
                let world = world_id(vm, &a[0])?;
                api.send(e, vm, world, family)?;
                Ok(None)
            },
        );
    }
}
