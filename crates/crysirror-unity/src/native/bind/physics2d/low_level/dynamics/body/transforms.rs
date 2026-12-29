// SPDX-License-Identifier: MPL-2.0
//! Script simulation writes current body poses. Keep the scene hierarchy in
//! world space, including its unconstrained axis, when an ancestor also moves.
use super::*;
use crate::native::bind::entity_ids;
use glam::{Quat, Vec3};

#[derive(Clone, Default)]
pub(in super::super) struct Projection {
    pub(in super::super) mode: i32,
    pub(in super::super) plane: i32,
    custom: Vec<u8>,
    pub(in super::super) callback: Option<crysirror_dotnet::clr::heap::RootedObject>,
}

fn image(vm: &mut Runtime, v: &Value) -> R<Vec<u8>> {
    let v = deref(vm, v)?;
    let ty = vm.runtime_type(&v)?;
    vm.native_value_image(&ty, &v)
}

pub(in super::super) fn body_mode(n: i32) -> R<i32> {
    if (0..=3).contains(&n) {
        Ok(n)
    } else {
        Err(host("invalid body transform write mode"))
    }
}
fn world_mode(e: &Engine, n: i32) -> R<i32> {
    match n {
        0..=2 => Ok(n),
        3 if e.since(6000, 5) => Ok(n),
        _ => Err(host("invalid world transform write mode")),
    }
}
fn plane(e: &Engine, n: i32) -> R<i32> {
    if (0..=2).contains(&n) || (n == 3 && e.since(6000, 5)) {
        Ok(n)
    } else {
        Err(host("invalid physics transform plane"))
    }
}
impl Projection {
    pub(in super::super) fn read(e: &Engine, vm: &mut Runtime, v: &Value) -> R<Self> {
        let custom = if e.since(6000, 5) {
            let value = member(vm, v, "m_TransformPlaneCustom")?;
            image(vm, &value)?
        } else {
            Vec::new()
        };
        Ok(Self {
            callback: None,
            mode: world_mode(e, member(vm, v, "m_TransformWriteMode")?.as_i32()?)?,
            plane: plane(e, member(vm, v, "m_TransformPlane")?.as_i32()?)?,
            custom,
        })
    }
    pub(in super::super) fn custom_value(
        &self,
        api: Api,
        e: &Engine,
        vm: &mut Runtime,
    ) -> R<Value> {
        let ty = e.managed_type(vm, &api.name("PhysicsWorld+TransformPlaneCustom"))?;
        if self.custom.is_empty() {
            vm.default_value(&ty)
        } else {
            vm.native_value_from_image(&ty, &self.custom)
        }
    }
}
struct Write {
    ev: BodyUpdate,
    id: i32,
    mode: i32,
    velocity: Vec2,
    omega: f32,
    depth: i32,
    from: Vec3,
    orientation: Quat,
}
fn writes(e: &Engine, world: u32) -> R<Vec<Write>> {
    let mut rows = {
        let state = store(e)?;
        let s = &state.dynamics;
        let w = s
            .worlds
            .get(&world)
            .ok_or_else(|| host("invalid transform write world"))?;
        w.updates
            .iter()
            .filter_map(|ev| {
                let b = s.bodies.get(&ev.id)?;
                if b.world != world
                    || !b.enabled
                    || b.transform_object == 0
                    || b.transform_write_mode == 3
                {
                    return None;
                }
                Some(Write {
                    ev: *ev,
                    id: b.transform_object,
                    mode: b.transform_write_mode,
                    velocity: b.v,
                    omega: b.omega,
                    depth: 0,
                    from: Vec3::ZERO,
                    orientation: Quat::IDENTITY,
                })
            })
            .collect::<Vec<_>>()
    };
    // Snapshot before touching a parent. Scene objects may have been destroyed
    // between assignment and simulation. Never retain the managed wrapper.
    let scene = e.world()?;
    rows.retain(|row| scene.tr(row.id).is_ok());
    for row in &mut rows {
        let mut ancestor = scene.tr(row.id)?.parent;
        while let Some(id) = ancestor {
            if row.depth as usize >= crate::MAX_OBJECTS {
                return Err(host("cyclic Transform hierarchy"));
            }
            row.depth += 1;
            ancestor = scene.tr(id)?.parent;
        }
        row.from = scene.world_position(row.id)?;
        row.orientation = scene.world_rotation(row.id)?;
    }
    rows.sort_by_key(|r| r.depth);
    Ok(rows)
}
impl Write {
    fn record(
        self,
        api: Api,
        e: &Engine,
        vm: &mut Runtime,
        projection: Option<&[Value]>,
    ) -> R<Value> {
        let ty = e.managed_type(vm, &api.name("PhysicsBody"))?;
        let body = vm.native_value_from_image(&ty, &self.ev.id.to_le_bytes())?;
        let pos = e.layouts.new_vec2(vm, self.ev.position)?;
        let rot = rotate_value(api, e, vm, self.ev.rot)?;
        let pose = named(
            e,
            vm,
            &api.name("PhysicsTransform"),
            &[("position", pos), ("rotation", rot)],
        )?;
        let v = e.layouts.new_vec2(vm, self.velocity)?;
        let from = e.layouts.new_vec3(vm, self.from)?;
        let orientation = e.layouts.new_quat(vm, self.orientation)?;
        let mut fields = vec![
            ("m_Body", body),
            ("m_TransformWriteMode", Value::I32(self.mode)),
            ("m_PhysicsTransform", pose),
            ("m_LinearVelocity", v),
            ("m_AngularVelocity", Value::F32(self.omega)),
            ("m_PositionFrom", from),
            ("m_RotationFrom", orientation),
        ];
        if e.since(6000, 5) {
            let entity = e.managed_type(vm, "UnityEngine.EntityId")?;
            fields.push(("m_TransformId", entity_ids::encode(vm, &entity, self.id)?));
            fields.push(("m_TransformDepth", Value::I32(self.depth)));
        }
        let ty = api.name("PhysicsBody+TransformWriteTween");
        // .3/.4 update the extrapolation origin in the managed job. In .5+
        // CalculateWorldTransformWrite calls back to the managed pose projector
        // for Extrapolate (6000.7 Linux 0x1628bb0, 88-byte rows). Extrapolating
        // from the scene's previous display pose would lag by a fixed step.
        if self.mode == 2
            && let Some(args) = projection
        {
            use crysirror_dotnet::clr::value::ManagedByRef;
            let tween = named(e, vm, &ty, &fields)?;
            let pos = e.managed_type(vm, "UnityEngine.Vector3")?;
            let rot = e.managed_type(vm, "UnityEngine.Quaternion")?;
            let xyz = e.layouts.new_vec3(vm, self.from)?;
            let p = vm.new_array(pos, vec![xyz])?;
            let _p = vm.root(p)?;
            let orientation = e.layouts.new_quat(vm, self.orientation)?;
            let q = vm.new_array(rot, vec![orientation])?;
            let _q = vm.root(q)?;
            let p = ManagedByRef::ArrayElement { array: p, index: 0 };
            let q = ManagedByRef::ArrayElement { array: q, index: 0 };
            let owner = api.name("PhysicsTransformWriter");
            let module = e.managed_type(vm, &owner)?.assembly;
            let custom = deref(vm, &args[1])?;
            vm.invoke_static(
                module,
                &owner,
                "WriteWorldTransformsGetPhysicsTransformPose3D",
                &[
                    tween,
                    args[0].clone(),
                    custom,
                    Value::I32((args[2].as_i32()? == 1) as i32),
                    Value::ByRef(p.clone()),
                    Value::ByRef(q.clone()),
                ],
            )?;
            for (name, value) in &mut fields {
                match *name {
                    "m_PositionFrom" => *value = vm.read_byref(&p)?,
                    "m_RotationFrom" => *value = vm.read_byref(&q)?,
                    _ => {}
                }
            }
        }
        named(e, vm, &ty, &fields)
    }
}

fn apply(e: &Engine, id: i32, p: Vec3, q: Quat) -> R<()> {
    if !p.is_finite() || !q.is_finite() || q.length_squared() == 0. {
        return Err(host("invalid physics Transform pose"));
    }
    let mut scene = e.world()?;
    scene.set_world_position(id, p)?;
    scene.set_world_rotation(id, q)
}

impl Api {
    pub(super) fn write_transforms(
        self,
        e: &Engine,
        vm: &mut Runtime,
        id: u32,
        world: &Value,
        phase: Phase,
    ) -> R<()> {
        let (projection, tween) = {
            let state = store(e)?;
            let Some(w) = state.dynamics.worlds.get(&id) else {
                return Ok(());
            };
            if w.projection.mode == 0 || w.updates.is_empty() {
                return Ok(());
            }
            if !w.updates.iter().any(|u| {
                state
                    .dynamics
                    .bodies
                    .get(&u.id)
                    .is_some_and(|b| b.transform_object != 0 && b.transform_write_mode != 3)
            }) {
                return Ok(());
            }
            (w.projection.clone(), w.tween.mode)
        };
        let modern = e.since(6000, 5);
        if tween == 1 || !modern {
            self.access_array(e, vm, id, true)?;
        }
        let plane = Value::I32(projection.plane);
        if e.since(6000, 5) {
            // Unity selects its job path from the tween mode and only saves
            // samples for the FixedUpdate simulation type.
            let writer = self.name("PhysicsTransformWriter");
            let module = e.managed_type(vm, &writer)?.assembly;
            let custom = projection.custom_value(self, e, vm)?;
            let mut args = vec![
                world.clone(),
                Value::I32(phase as i32),
                Value::I32(projection.mode),
                plane,
                custom,
                Value::I32(tween),
            ];
            let method = if projection.mode == 3 {
                args.insert(
                    0,
                    projection
                        .callback
                        .as_ref()
                        .map_or(Value::Null, |o| Value::Object(o.object())),
                );
                "WriteWorldTransformsCustom"
            } else {
                "WriteWorldTransforms"
            };
            vm.invoke_static(module, &writer, method, &args)?;
        } else {
            let owner = self.name("PhysicsNativeMethods");
            let module = e.managed_type(vm, &owner)?.assembly;
            let count = writes(e, id)?.len();
            if count > 0 {
                vm.invoke_static(
                    module,
                    &owner,
                    "WriteWorldTransforms",
                    &[
                        world.clone(),
                        Value::I32(projection.mode),
                        plane,
                        Value::I32(count as i32),
                        Value::I32((phase == Phase::Fixed && tween != 0) as i32),
                    ],
                )?;
            }
        }
        Ok(())
    }
}

// Unity's native pointer parameters carry object IDs going in, but the
// managed Unmarshal on the way out consumes a GCHandle to the wrapper.
fn marshal(e: &Engine, vm: &mut Runtime, id: i32) -> R<Option<Value>> {
    let mut scene = e.world()?;
    let handle = if id == 0 || scene.obj(id).is_err() {
        0
    } else {
        scene.marshal_handle(vm, id)?
    };
    Ok(Some(Value::NativeInt(handle)))
}

fn records(
    api: Api,
    e: &Engine,
    vm: &mut Runtime,
    id: u32,
    ptr: usize,
    projection: Option<&[Value]>,
) -> R<(Vec<u8>, usize)> {
    let rows = writes(e, id)?;
    let mut bytes = Vec::new();
    let mut stride = 1;
    let mut ids = Vec::new();
    for row in rows {
        if ptr != 0 {
            ids.push(Some(row.id));
        }
        let v = row.record(api, e, vm, projection)?;
        let data = image(vm, &v)?;
        stride = data.len();
        if stride == 0 {
            return Err(host("empty transform tween record"));
        }
        bytes.extend_from_slice(&data);
    }
    if ptr != 0 {
        crate::native::bind::jobs::populate_transforms(e, vm, ptr, ids)?;
    }
    Ok((bytes, stride))
}

pub(super) fn install(vm: &mut Runtime, e: &Shared, api: Api) {
    api.bind(
        vm,
        e,
        "PhysicsBody_GetTransformObject_Injected",
        1,
        |e, vm, a| {
            let id = body_id(vm, &a[0])?;
            let obj = store(e)?.dynamics.body(id)?.transform_object;
            marshal(e, vm, obj)
        },
    );
    api.bind(
        vm,
        e,
        "PhysicsBody_SetTransformObject_Injected",
        2,
        |e, vm, a| {
            let id = body_id(vm, &a[0])?;
            let obj =
                i32::try_from(a[1].as_native_int()?).map_err(|_| host("invalid transform id"))?;
            if obj != 0 {
                e.world()?.tr(obj)?;
            }
            store(e)?.dynamics.body(id)?.transform_object = obj;
            Ok(None)
        },
    );
    api.bind(
        vm,
        e,
        "PhysicsBody_GetTransformWriteMode_Injected",
        1,
        |e, vm, a| {
            let id = body_id(vm, &a[0])?;
            Ok(Some(Value::I32(
                store(e)?.dynamics.body(id)?.transform_write_mode,
            )))
        },
    );
    api.bind(
        vm,
        e,
        "PhysicsBody_SetTransformWriteMode_Injected",
        2,
        |e, vm, a| {
            let id = body_id(vm, &a[0])?;
            store(e)?.dynamics.body(id)?.transform_write_mode = body_mode(a[1].as_i32()?)?;
            Ok(None)
        },
    );
    api.bind(
        vm,
        e,
        "PhysicsWorld_GetTransformWriteMode_Injected",
        1,
        |e, vm, a| {
            let id = world_id(vm, &a[0])?;
            Ok(Some(Value::I32(
                store(e)?.dynamics.world(id)?.projection.mode,
            )))
        },
    );
    api.bind(
        vm,
        e,
        "PhysicsWorld_SetTransformWriteMode_Injected",
        2,
        |e, vm, a| {
            let id = world_id(vm, &a[0])?;
            store(e)?.dynamics.world(id)?.projection.mode = world_mode(e, a[1].as_i32()?)?;
            Ok(None)
        },
    );
    api.bind(
        vm,
        e,
        "PhysicsWorld_GetTransformPlane_Injected",
        1,
        |e, vm, a| {
            let id = world_id(vm, &a[0])?;
            Ok(Some(Value::I32(
                store(e)?.dynamics.world(id)?.projection.plane,
            )))
        },
    );
    api.bind(
        vm,
        e,
        "PhysicsWorld_SetTransformPlane_Injected",
        2,
        move |e, vm, a| {
            let id = world_id(vm, &a[0])?;
            let next = plane(e, a[1].as_i32()?)?;
            let old = std::mem::replace(&mut store(e)?.dynamics.world(id)?.projection.plane, next);
            api.plane_changed(e, vm, &a[0], old, next)?;
            Ok(None)
        },
    );
    // 6000.3/4 PhysicsUserData.objectValue and the renamed .5+ global
    // entry both feed an EntityId into UnmarshalUnityObject<Object>. The
    // public ID may now denote a replacement generation of a loaded asset.
    let object = if e.since(6000, 5) {
        "PhysicsGlobal_GetObject_Injected"
    } else {
        "PhysicsUserData_GetObject_Injected"
    };
    api.bind(vm, e, object, 1, |e, vm, a| {
        let instance = entity_ids::decode(vm, &a[0])?;
        let id = e
            .world()?
            .generation_from_instance_id(instance)
            .unwrap_or(0);
        marshal(e, vm, id)
    });
    if !e.since(6000, 5) {
        api.bind(
            vm,
            e,
            "PhysicsGlobal_PopulateWorldTransformWrite_Injected",
            3,
            move |e, vm, a| {
                let id = world_id(vm, &a[0])?;
                let (data, stride) = records(api, e, vm, id, a[1].as_native_int()? as usize, None)?;
                let p = member(vm, &a[2], "begin")?.as_native_int()? as usize;
                let cap = member(vm, &a[2], "length")?.as_i32()?;
                let n = (data.len() / stride) as i32;
                if n > cap {
                    return Err(host("transform writer span too small"));
                }
                if n > 0 {
                    vm.check_guest_range(p, data.len())?;
                    vm.write_native(p, &data)?;
                }
                Ok(Some(Value::I32(n)))
            },
        );
        return;
    }
    api.bind(vm, e, "PhysicsWorld_SetTransformAccess", 4, |e, vm, a| {
        let id = crate::native::bind::jobs::executing_transform(e, vm, &a[0])?;
        if bool_arg(&a[3])? {
            return Err(host("physics Transform change watcher unavailable"));
        }
        apply(
            e,
            id,
            e.layouts.vec3(vm, &a[1])?,
            e.layouts.quat(vm, &a[2])?,
        )?;
        Ok(None)
    });
    api.bind(
        vm,
        e,
        "PhysicsWorld_SetTransformPlaneCustom_Injected",
        2,
        |e, vm, a| {
            let id = world_id(vm, &a[0])?;
            let custom = image(vm, &a[1])?;
            store(e)?.dynamics.world(id)?.projection.custom = custom;
            Ok(None)
        },
    );
    api.bind(
        vm,
        e,
        "PhysicsWorld_GetTransformPlaneCustom_Injected",
        2,
        move |e, vm, a| {
            let id = world_id(vm, &a[0])?;
            let projection = store(e)?.dynamics.world(id)?.projection.clone();
            let value = projection.custom_value(api, e, vm)?;
            put(vm, &a[1], value)?;
            Ok(None)
        },
    );
    // The world writer target uses the strong handle allocator (Linux
    // 6000.7 0x168549a), separate from body/shape weak event callbacks.
    api.bind(
        vm,
        e,
        "PhysicsWorld_SetTransformWriteCallbackTarget_Injected",
        2,
        |e, vm, a| {
            let id = world_id(vm, &a[0])?;
            let target = match &a[1] {
                Value::Null => None,
                Value::Object(o) => Some(vm.heap.root(*o)?),
                _ => return Err(host("expected physics transform writer target")),
            };
            store(e)?.dynamics.world(id)?.projection.callback = target;
            Ok(None)
        },
    );
    api.bind(
        vm,
        e,
        "PhysicsWorld_GetTransformWriteCallbackTarget_Injected",
        1,
        |e, vm, a| {
            let id = world_id(vm, &a[0])?;
            Ok(Some(
                store(e)?
                    .dynamics
                    .world(id)?
                    .projection
                    .callback
                    .as_ref()
                    .map_or(Value::Null, |o| Value::Object(o.object())),
            ))
        },
    );
    api.bind(
        vm,
        e,
        "PhysicsGlobal_CalculateWorldTransformWrite_Injected",
        6,
        move |e, vm, a| {
            let id = world_id(vm, &a[0])?;
            let (bytes, stride) = records(
                api,
                e,
                vm,
                id,
                a[4].as_native_int()? as usize,
                Some(&a[1..4]),
            )?;
            api.buffer(e, vm, &Value::I32(3), &a[5], &bytes, stride)
        },
    );
    api.bind(
        vm,
        e,
        "PhysicsWorld_SetTransform_Injected",
        4,
        |e, vm, a| {
            let id =
                i32::try_from(a[0].as_native_int()?).map_err(|_| host("invalid transform id"))?;
            let p = e.layouts.vec3(vm, &a[1])?;
            let q = e.layouts.quat(vm, &a[2])?;
            if bool_arg(&a[3])? {
                return Err(host("physics Transform change watcher unavailable"));
            }
            apply(e, id, p, q)?;
            Ok(None)
        },
    );
}
