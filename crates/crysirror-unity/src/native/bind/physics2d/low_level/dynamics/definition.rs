// SPDX-License-Identifier: MPL-2.0
//! World definitions are snapshots of current settings. Handles, user data,
//! simulation time, tweens' storage and callback targets live on the world.
use super::*;

mod drawing;

// Player 6000.7 Linux 0x14c1adf counts the calling thread in the limit.
// The parallel body stage uses at most this many independent chunks.
pub(super) fn workers(request: i32) -> i32 {
    request.clamp(1, rayon::current_num_threads().min(64) as i32)
}

// Debug geometry submission is separate from the settings in a definition.
// Keep the value-type palette by value, including older layouts with fewer
// colours. Capacity in 6000.5+ is a creation hint, not a live property.
#[derive(Default)]
pub(super) struct Draw(Vec<(String, Value)>);
impl Draw {
    pub(super) fn read(vm: &Runtime, v: &Value) -> R<Self> {
        let mut values = Vec::new();
        let row = deref(vm, v)?;
        let Value::Struct(row) = row else {
            return Err(host("expected PhysicsWorldDefinition"));
        };
        for (key, value) in &row.fields {
            let name = vm.assembly(key.assembly)?.field(key.token)?.name.as_str();
            if !name.starts_with("m_Draw") {
                continue;
            }
            values.push((name.to_owned(), value.clone()));
        }
        Ok(Self(values))
    }

    fn update(&mut self, next: Self) -> R<()> {
        for (name, value) in next.0 {
            // Linux 0x14bf870 through 0x14c0950 reject invalid live writes.
            // 6000.7 Linux 0x14c1510 unsigned comparison excludes negative targets.
            if name == "m_DrawTarget" && value.as_i32()? as u32 >= 3 {
                continue;
            }
            let range = match name.as_str() {
                "m_DrawThickness" => Some(1.0..=10.0),
                "m_DrawFillAlpha" => Some(0.0..=1.0),
                "m_DrawPointScale" | "m_DrawNormalScale" | "m_DrawForceScale"
                | "m_DrawImpulseScale" => Some(0.0001..=10.0),
                _ => None,
            };
            if let Some(range) = range
                && !range.contains(&f32_arg(&value)?)
            {
                continue;
            }
            if let Some((_, old)) = self.0.iter_mut().find(|(k, _)| *k == name) {
                *old = value;
            } else {
                self.0.push((name, value));
            }
        }
        Ok(())
    }
}

impl World {
    fn definition(&self, api: Api, e: &Engine, vm: &mut Runtime) -> R<Value> {
        let mut fields = vec![
            ("m_Gravity", e.layouts.new_vec2(vm, self.gravity)?),
            ("m_SimulationType", Value::I32(self.simulation as i32)),
            ("m_SimulationSubSteps", Value::I32(self.substeps)),
            ("m_SimulationWorkers", Value::I32(self.workers)),
            ("m_TransformWriteMode", Value::I32(self.projection.mode)),
            ("m_TransformPlane", Value::I32(self.projection.plane)),
            ("m_SleepingAllowed", Value::I32(self.sleeping as i32)),
            ("m_ContinuousAllowed", Value::I32(self.continuous as i32)),
            (
                "m_ContactFilterCallbacks",
                Value::I32(self.filter_callbacks as i32),
            ),
            (
                "m_AutoBodyUpdateCallbacks",
                Value::I32(self.auto_body as i32),
            ),
            (
                "m_AutoJointThresholdCallbacks",
                Value::I32(self.auto_joint as i32),
            ),
            ("m_BounceThreshold", Value::F32(self.bounce)),
            ("m_ContactHitEventThreshold", Value::F32(self.hit_threshold)),
            ("m_ContactFrequency", Value::F32(self.contact_frequency)),
            ("m_ContactDamping", Value::F32(self.contact_damping)),
            ("m_ContactSpeed", Value::F32(self.contact_speed)),
            (
                "m_ContactRecycleDistance",
                Value::F32(self.recycle_distance),
            ),
            ("m_MaximumLinearSpeed", Value::F32(self.max_speed)),
        ];
        if e.since(6000, 5) {
            fields.extend([
                (
                    "m_TransformPlaneCustom",
                    self.projection.custom_value(api, e, vm)?,
                ),
                ("m_TransformTweenMode", Value::I32(self.tween.mode)),
                ("m_SyncInterpolation", Value::I32(self.tween.sync as i32)),
            ]);
        } else {
            fields.push(("m_TransformTweening", Value::I32(self.tween.mode)));
        }
        if e.since(6000, 7) {
            fields.extend([
                ("m_EventGroupingAllowed", Value::I32(self.grouping as i32)),
                (
                    "m_PreContactCallbacks",
                    Value::I32(self.pre_callbacks as i32),
                ),
                ("m_BounceIterations", Value::I32(self.bounce_iterations)),
                (
                    "m_BouncePropagation",
                    Value::I32(self.bounce_propagation as i32),
                ),
                ("m_ContactFilterModeOverride", Value::I32(self.filter_mode)),
                (
                    "m_ContactFilterGroupModeOverride",
                    Value::I32(self.group_mode),
                ),
            ]);
        } else {
            fields.extend([
                ("m_PreSolveCallbacks", Value::I32(self.pre_callbacks as i32)),
                (
                    "m_AutoContactCallbacks",
                    Value::I32(self.auto_contact as i32),
                ),
                (
                    "m_AutoTriggerCallbacks",
                    Value::I32(self.auto_trigger as i32),
                ),
            ]);
        }
        fields.extend(
            self.draw
                .0
                .iter()
                .map(|(name, v)| (name.as_str(), v.clone())),
        );
        named(e, vm, &api.name("PhysicsWorldDefinition"), &fields)
    }
}

impl Api {
    pub(super) fn plane_changed(
        self,
        e: &Engine,
        vm: &mut Runtime,
        handle: &Value,
        old: i32,
        next: i32,
    ) -> R<()> {
        if old != next && e.since(6000, 7) {
            let events = self.name("PhysicsEvents");
            let module = e.managed_type(vm, &events)?.assembly;
            let world = deref(vm, handle)?;
            vm.invoke_static(
                module,
                &events,
                "InvokeWorldTransformPlaneChangeEvent",
                &[world, Value::I32(old), Value::I32(next)],
            )?;
        }
        Ok(())
    }
    fn initialize_draw(self, e: &Engine, vm: &mut Runtime, id: u32) -> R<bool> {
        let empty = {
            let g = store(e)?;
            let Some(w) = g.dynamics.worlds.get(&id) else {
                e.warn("Definition access on invalid PhysicsWorld");
                return Ok(false);
            };
            w.draw.0.is_empty()
        };
        // The boot world can exist without a project settings asset.
        if empty {
            let basic = settings::world_definition(self, e, vm, false)?;
            store(e)?.dynamics.world(id)?.draw = Draw::read(vm, &basic)?;
        }
        Ok(true)
    }
    fn write_world(self, e: &Engine, vm: &mut Runtime, a: &[Value]) -> R<()> {
        let id = world_id(vm, &a[0])?;
        if !self.initialize_draw(e, vm, id)? {
            return Ok(());
        }
        let v = deref(vm, &a[1])?;
        let extended = bool_arg(&a[2])?;
        let mut projection = body::Projection::read(e, vm, &v)?;
        let tween = phases::Tween::read(e, vm, &v)?;
        let draw = Draw::read(vm, &v)?;
        // 0x14bcad0 applies extension fields first, even for snapshot restore.
        // Keep the live callback and existing unmanaged tween allocation.
        let (old, next) = {
            let g = &mut store(e)?.dynamics;
            let w = g.world(id)?;
            let int = |key| member(vm, &v, key)?.as_i32();
            let flag = |key| bool_arg(&member(vm, &v, key)?);
            w.simulation = Phase::read(int("m_SimulationType")?)?;
            let n = int("m_SimulationSubSteps")?;
            if let Ok(n) = substeps(n) {
                w.substeps = n;
            }
            let n = int("m_SimulationWorkers")?;
            if (0..=64).contains(&n) {
                w.workers = workers(n);
            }
            w.draw.update(draw)?;
            w.filter_callbacks = flag("m_ContactFilterCallbacks")?;
            w.auto_body = flag("m_AutoBodyUpdateCallbacks")?;
            w.auto_joint = flag("m_AutoJointThresholdCallbacks")?;
            if e.since(6000, 7) {
                w.pre_callbacks = flag("m_PreContactCallbacks")?;
                w.filter_mode = mode(int("m_ContactFilterModeOverride")?)?;
                w.group_mode = mode(int("m_ContactFilterGroupModeOverride")?)?;
            } else {
                w.pre_callbacks = flag("m_PreSolveCallbacks")?;
                w.auto_contact = flag("m_AutoContactCallbacks")?;
                w.auto_trigger = flag("m_AutoTriggerCallbacks")?;
            }
            w.tween.sync = tween.sync;
            w.tween.mode = tween.mode;
            w.tween.len = 0;
            let old = w.projection.plane;
            projection.callback = w.projection.callback.take();
            w.projection = projection;
            (old, w.projection.plane)
        };
        // Call out without holding the store. The listener can read the world,
        // edit fields or destroy the handle and even reuse its slot.
        self.plane_changed(e, vm, &a[0], old, next)?;
        if extended {
            return Ok(());
        }
        let g = &mut store(e)?.dynamics;
        let Some(w) = g.worlds.get_mut(&id) else {
            return Ok(());
        };
        if let Ok(gravity) = gravity(e, vm, &member(vm, &v, "m_Gravity")?) {
            w.gravity = gravity;
        }
        // Each native setter validates independently. An invalid live value
        // must not discard the valid fields that follow it in the row.
        for (key, field) in [
            ("m_BounceThreshold", &mut w.bounce),
            ("m_ContactHitEventThreshold", &mut w.hit_threshold),
            ("m_ContactFrequency", &mut w.contact_frequency),
            ("m_ContactDamping", &mut w.contact_damping),
            ("m_ContactSpeed", &mut w.contact_speed),
            ("m_ContactRecycleDistance", &mut w.recycle_distance),
        ] {
            let n = f32_arg(&member(vm, &v, key)?)?;
            if n.is_finite() && n >= 0. {
                *field = n;
            }
        }
        let speed = f32_arg(&member(vm, &v, "m_MaximumLinearSpeed")?)?;
        if speed.is_finite() && speed >= 0. {
            w.max_speed = speed.max(0.0001);
        }
        if e.since(6000, 7) {
            w.bounce_iterations = member(vm, &v, "m_BounceIterations")?.as_i32()?.clamp(1, 63);
            w.bounce_propagation = bool_arg(&member(vm, &v, "m_BouncePropagation")?)?;
            w.grouping = bool_arg(&member(vm, &v, "m_EventGroupingAllowed")?)?;
        }
        w.continuous = bool_arg(&member(vm, &v, "m_ContinuousAllowed")?)?;
        let allowed = bool_arg(&member(vm, &v, "m_SleepingAllowed")?)?;
        let wake = !allowed && w.sleeping;
        w.sleeping = allowed;
        if wake {
            for b in g.bodies.values_mut().filter(|b| b.world == id) {
                b.wake();
            }
        }
        Ok(())
    }
}

pub(super) fn install(vm: &mut Runtime, e: &Shared, api: Api) {
    drawing::install(vm, e, api);
    api.bind(
        vm,
        e,
        "PhysicsWorld_ReadDefinition_Injected",
        2,
        move |e, vm, a| {
            let id = world_id(vm, &a[0])?;
            // Linux 6000.7 starts with built-in defaults, not project settings.
            let row = if api.initialize_draw(e, vm, id)? {
                store(e)?.dynamics.world(id)?.definition(api, e, vm)?
            } else {
                settings::world_definition(api, e, vm, false)?
            };
            put(vm, &a[1], row)?;
            Ok(None)
        },
    );
    api.bind(
        vm,
        e,
        "PhysicsWorld_WriteDefinition_Injected",
        3,
        move |e, vm, a| {
            api.write_world(e, vm, a)?;
            Ok(None)
        },
    );
    api.bind(
        vm,
        e,
        "PhysicsWorld_GetSimulationWorkers_Injected",
        1,
        |e, vm, a| {
            let id = world_id(vm, &a[0])?;
            let g = store(e)?;
            let Some(w) = g.dynamics.worlds.get(&id) else {
                e.warn("Worker count access on invalid PhysicsWorld");
                return Ok(Some(Value::I32(0)));
            };
            Ok(Some(Value::I32(w.workers)))
        },
    );
    api.bind(
        vm,
        e,
        "PhysicsWorld_SetSimulationWorkers_Injected",
        2,
        |e, vm, a| {
            let id = world_id(vm, &a[0])?;
            let n = a[1].as_i32()?;
            let mut g = store(e)?;
            if let Some(w) = g.dynamics.worlds.get_mut(&id)
                && (0..=64).contains(&n)
            {
                w.workers = workers(n);
            } else {
                e.warn("Invalid PhysicsWorld or worker count outside 0..=64");
            }
            Ok(None)
        },
    );
}
