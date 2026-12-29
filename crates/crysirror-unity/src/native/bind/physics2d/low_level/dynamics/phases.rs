// SPDX-License-Identifier: MPL-2.0
//! PhysicsLowLevel / PhysicsCore2D per-world simulation and interpolated display.
use super::*;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Phase {
    Fixed = 0,
    Update = 1,
    Script = 2,
    Late,
    BeforeFixedScripts,
}
impl Phase {
    pub(super) fn read(n: i32) -> R<Self> {
        match n {
            0 => Ok(Self::Fixed),
            1 => Ok(Self::Update),
            2 => Ok(Self::Script),
            _ => Err(host("invalid PhysicsWorld simulation type")),
        }
    }
}

// Native GetTransformWriteTweens returns an Allocator.None view (Linux
// 6000.7, 0x1686140). Its backing store belongs to the world, not a frame.
#[derive(Default)]
pub(super) struct Tween {
    pub(super) mode: i32,
    pub(super) sync: bool,
    address: usize,
    bytes: usize,
    pub(super) len: i32,
    pub(super) access: bool,
}

impl Tween {
    pub(super) fn read(e: &Engine, vm: &mut Runtime, v: &Value) -> R<Self> {
        let modern = e.since(6000, 5);
        Ok(Self {
            mode: if modern {
                body::transforms::body_mode(member(vm, v, "m_TransformTweenMode")?.as_i32()?)?
            } else {
                bool_arg(&member(vm, v, "m_TransformTweening")?)? as i32
            },
            sync: modern && bool_arg(&member(vm, v, "m_SyncInterpolation")?)?,
            ..Self::default()
        })
    }
    fn buffer(&self, api: Api, e: &Engine, vm: &mut Runtime) -> R<Value> {
        named(
            e,
            vm,
            &format!("{}+PhysicsBuffer", api.ty),
            &[
                ("m_Buffer", Value::NativeInt(self.address as isize)),
                ("m_Size", Value::I32(self.len)),
                ("m_Allocator", Value::I32(1)),
            ],
        )
    }
    fn assign(&mut self, vm: &mut Runtime, data: &[u8], len: i32) -> R<()> {
        if data.len() > self.bytes {
            let ptr = vm.allocate_domain_storage(data.len(), 16)?;
            if let Err(err) = vm.write_native(ptr, data) {
                vm.release_domain_storage(ptr)?;
                return Err(err);
            }
            if self.address != 0 {
                vm.release_domain_storage(self.address)?;
            }
            self.address = ptr;
            self.bytes = data.len();
        } else if !data.is_empty() {
            vm.write_native(self.address, data)?;
        }
        self.len = len;
        Ok(())
    }
}

pub(crate) fn run_phase(e: &Engine, vm: &mut Runtime, phase: Phase) -> R<()> {
    if !e.since(6000, 3) {
        return Ok(());
    }
    let (api, ids) = {
        let g = store(e)?;
        let s = &g.dynamics;
        let Some(api) = s.api else { return Ok(()) };
        // Player 6000.7 checks +0x868 at 0x14a6230, 0x14a720c and
        // 0x14a73c0. Explicit PhysicsWorld.Simulate remains available.
        if s.settings.disabled {
            return Ok(());
        }
        // Capture handles only. A managed callback can destroy or retime the
        // next world. Never hold a physics lock while executing script code.
        let ids = s
            .worlds
            .iter()
            .filter_map(|(&id, w)| {
                let active = if matches!(phase, Phase::Late | Phase::BeforeFixedScripts) {
                    w.simulation == Phase::Fixed
                        && w.tween.mode != 0
                        && w.tween.len > 0
                        && (phase != Phase::BeforeFixedScripts
                            || (w.tween.sync && w.tween.mode != 3))
                } else {
                    w.simulation == phase
                };
                (active && !w.paused && !w.simulating).then_some(id)
            })
            .collect::<Vec<_>>();
        (api, ids)
    };
    if matches!(phase, Phase::Fixed | Phase::Update) {
        watchers::automatic(e, vm, if phase == Phase::Fixed { 2 } else { 3 })?;
    }
    if ids.is_empty() {
        return Ok(());
    }
    let clock = e.clock()?;
    for id in ids {
        if matches!(phase, Phase::Late | Phase::BeforeFixedScripts) {
            api.interpolate(e, vm, id, clock.time, phase == Phase::BeforeFixedScripts)?;
        } else {
            let active = store(e)?
                .dynamics
                .worlds
                .get(&id)
                .is_some_and(|w| w.simulation == phase && !w.paused && !w.simulating);
            if active {
                api.simulate(
                    e,
                    vm,
                    id,
                    if phase == Phase::Fixed {
                        clock.fixed_delta
                    } else {
                        clock.delta
                    },
                    phase,
                )?;
            }
        }
    }
    Ok(())
}

impl Api {
    pub(super) fn world_value(self, e: &Engine, vm: &mut Runtime, id: u32) -> R<Value> {
        let ty = e.managed_type(vm, &self.name("PhysicsWorld"))?;
        vm.native_value_from_image(&ty, &id.to_le_bytes())
    }
    // syncInterpolation requests an additional reset to the solved pose
    // before FixedUpdate scripts. Display interpolation still runs normally.
    fn interpolate(self, e: &Engine, vm: &mut Runtime, id: u32, now: f64, sync: bool) -> R<()> {
        let (projection, mode, buffer, stamp, dt) = {
            let g = store(e)?;
            let Some(w) = g.dynamics.worlds.get(&id) else {
                return Ok(());
            };
            if w.simulation != Phase::Fixed
                || w.paused
                || w.last <= 0.
                || w.tween.len == 0
                || w.tween.mode == 0
                || (sync && (!w.tween.sync || w.tween.mode == 3))
            {
                return Ok(());
            }
            (
                w.projection.clone(),
                w.tween.mode,
                w.tween.buffer(self, e, vm)?,
                w.timestamp,
                w.last,
            )
        };
        let world = self.world_value(e, vm, id)?;
        let write = Value::I32(projection.mode);
        let plane = Value::I32(projection.plane);
        let (name, method, args) = if e.since(6000, 5) {
            let elapsed = (now - stamp).max(0.) as f32;
            let mut args = vec![
                world,
                Value::F32((elapsed / dt).clamp(0., 1.)),
                Value::F32(elapsed),
                write,
            ];
            let method = if mode == 3 {
                let Some(ref target) = projection.callback else {
                    return Ok(());
                };
                args.insert(0, Value::Object(target.object()));
                "WriteTransformTweensCustom"
            } else {
                args.insert(0, Value::I32(sync as i32));
                args.push(Value::I32(mode));
                "WriteTransformTweens"
            };
            args.extend([plane, projection.custom_value(self, e, vm)?, buffer]);
            ("PhysicsTransformTweener", method, args)
        } else {
            (
                "PhysicsNativeMethods",
                "WriteTransformTweens",
                vec![
                    world,
                    Value::F64(stamp),
                    Value::F32(dt),
                    write,
                    plane,
                    buffer,
                ],
            )
        };
        let owner = self.name(name);
        let module = e.managed_type(vm, &owner)?.assembly;
        vm.invoke_static(module, &owner, method, &args)?;
        Ok(())
    }

    pub(super) fn access_array(self, e: &Engine, vm: &mut Runtime, id: u32, create: bool) -> R<()> {
        if store(e)?.dynamics.world(id)?.tween.access == create {
            return Ok(());
        }
        let ty = self.name(if e.since(6000, 5) {
            "PhysicsTransformTweener"
        } else {
            "PhysicsNativeMethods"
        });
        let module = e.managed_type(vm, &ty)?.assembly;
        let world = self.world_value(e, vm, id)?;
        if create {
            vm.invoke_static(
                module,
                &ty,
                "CreateWorldTransformAccessArray",
                &[world, Value::I32(0), Value::I32(-1)],
            )?;
        } else {
            vm.invoke_static(module, &ty, "DestroyWorldTransformAccessArray", &[world])?;
        }
        store(e)?.dynamics.world(id)?.tween.access = create;
        Ok(())
    }
    pub(super) fn dispose_writes(self, e: &Engine, vm: &mut Runtime, id: u32) -> R<()> {
        self.access_array(e, vm, id, false)?;
        let ptr = store(e)?.dynamics.world(id)?.tween.address;
        if ptr != 0 {
            vm.release_domain_storage(ptr)?;
        }
        Ok(())
    }
}

pub(super) fn install(vm: &mut Runtime, e: &Shared, api: Api) {
    if let Ok(mut g) = store(e) {
        g.dynamics.api = Some(api);
        // PhysicsNativeMethods..cctor preallocates exactly 128 array slots.
        if !e.since(6000, 5) {
            g.dynamics.max_worlds = 128;
        }
    }
    // .5 allocates the entire managed transform table at once. .6+
    // resize on demand to the highest allocated world slot, including holes.
    if e.since(6000, 6) {
        api.bind(
            vm,
            e,
            "PhysicsGlobal_GetAllocatedWorldCapacity",
            0,
            |e, _, _| Ok(Some(Value::I32((store(e)?.dynamics.next_world - 1) as i32))),
        );
    } else if e.since(6000, 5) {
        api.bind(
            vm,
            e,
            "PhysicsGlobal_GetMaximumWorldsAllocated",
            0,
            |e, _, _| Ok(Some(Value::I32(i32::from(store(e)?.dynamics.max_worlds)))),
        );
    }
    for op in [
        "GetSimulationType",
        "SetSimulationType",
        "GetLastSimulationTimestamp",
        "GetTransformTweening",
        "SetTransformTweening",
        "GetTransformTweenMode",
        "SetTransformTweenMode",
        "GetSyncInterpolation",
        "SetSyncInterpolation",
        "ClearTransformWriteTweens",
        "GetTransformWriteTweens",
        "SetTransformWriteTweens",
    ] {
        let n = if op.starts_with("Set") || op == "GetTransformWriteTweens" {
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
                let w = g.dynamics.world(id)?;
                match op {
                    "GetSimulationType" => return Ok(Some(Value::I32(w.simulation as i32))),
                    "SetSimulationType" => {
                        // 6000.7 Linux 0x14bdc20 changes only the phase.
                        w.simulation = Phase::read(a[1].as_i32()?)?;
                    }
                    "GetLastSimulationTimestamp" => return Ok(Some(Value::F64(w.timestamp))),
                    "GetTransformTweening" => return Ok(boolean(w.tween.mode != 0)),
                    "GetTransformTweenMode" => return Ok(Some(Value::I32(w.tween.mode))),
                    "SetTransformTweenMode" | "SetTransformTweening" => {
                        let mode = if op == "SetTransformTweening" {
                            bool_arg(&a[1])? as i32
                        } else {
                            body::transforms::body_mode(a[1].as_i32()?)?
                        };
                        // 0x14c2e50 clears the samples even on reassignment.
                        w.tween.len = 0;
                        w.tween.mode = mode;
                    }
                    "GetSyncInterpolation" => return Ok(boolean(w.tween.sync)),
                    "SetSyncInterpolation" => w.tween.sync = bool_arg(&a[1])?,
                    "ClearTransformWriteTweens" => w.tween.len = 0,
                    "GetTransformWriteTweens" => {
                        let v = w.tween.buffer(api, e, vm)?;
                        put(vm, &a[1], v)?;
                    }
                    "SetTransformWriteTweens" => {
                        let ptr = member(vm, &a[1], "begin")?.as_native_int()? as usize;
                        let len = member(vm, &a[1], "length")?.as_i32()?;
                        if len < 0 || len as usize > crate::MAX_OBJECTS {
                            return Err(host("invalid transform tween count"));
                        }
                        let ty =
                            e.managed_type(vm, &api.name("PhysicsBody+TransformWriteTween"))?;
                        let size = vm
                            .unmanaged_size(&ty)?
                            .ok_or_else(|| host("invalid transform tween record"))?;
                        let data = if len > 0 {
                            let n = size * len as usize;
                            vm.check_guest_range(ptr, n)?;
                            vm.read_native(ptr, n)?.to_vec()
                        } else {
                            Vec::new()
                        };
                        w.tween.assign(vm, &data, len)?;
                    }
                    _ => unreachable!(),
                }
                Ok(None)
            },
        );
    }
}
