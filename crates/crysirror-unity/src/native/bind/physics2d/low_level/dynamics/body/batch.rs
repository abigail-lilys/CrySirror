// SPDX-License-Identifier: MPL-2.0
//! Low-level 2D batches use sequential records in pinned managed spans.
//! Check the loaded value type's stride before interpreting any records.
use super::*;

#[derive(Clone, Copy)]
enum Batch {
    Velocity,
    Transform,
    Force,
    Impulse,
    Bodies,
}
impl Batch {
    fn layout(self) -> (&'static str, usize) {
        match self {
            Self::Velocity => ("PhysicsBody+BatchVelocity", 24),
            Self::Transform => ("PhysicsBody+BatchTransform", 28),
            Self::Force => ("PhysicsBody+BatchForce", 32),
            Self::Impulse => ("PhysicsBody+BatchImpulse", 32),
            Self::Bodies => ("PhysicsBody", 8),
        }
    }
    fn stride(self, api: Api, e: &Engine, vm: &mut Runtime) -> R<usize> {
        let (name, size) = self.layout();
        let ty = e.managed_type(vm, &api.name(name))?;
        if vm.unmanaged_size(&ty)? != Some(size) {
            return Err(host(format!("unexpected {name} stride")));
        }
        Ok(size)
    }
    fn apply(self, b: &mut Body, row: &[u8]) -> R<()> {
        let scalar = |i: usize| finite(f32::from_le_bytes(row[i..i + 4].try_into().unwrap()));
        let pair = |i: usize| -> R<Vec2> { Ok(Vec2::new(scalar(i)?, scalar(i + 4)?)) };
        match self {
            Self::Velocity => {
                if b.kind == STATIC {
                    return Ok(());
                }
                if row[20] != 0 {
                    b.v = pair(8)?;
                    if b.v != Vec2::ZERO {
                        b.wake()
                    }
                }
                if row[21] != 0 {
                    b.omega = scalar(16)?;
                    if b.omega != 0. {
                        b.wake()
                    }
                }
            }
            Self::Transform => {
                if row[25] != 0 {
                    let d = pair(16)?;
                    if (d.length_squared() - 1.).abs() > 0.0006 {
                        return Err(host("invalid batch rotation"));
                    }
                    b.rot = d;
                }
                if row[24] != 0 {
                    b.position = pair(8)?;
                }
            }
            Self::Force | Self::Impulse => {
                let wake = row[28] != 0;
                let instant = matches!(self, Self::Impulse);
                if row[29] != 0 {
                    let f = pair(8)?;
                    let torque = if row[30] != 0 {
                        (pair(16)? - b.center()).perp_dot(f)
                    } else {
                        0.
                    };
                    b.apply(f, torque, instant, wake);
                }
                if row[31] != 0 {
                    b.apply(Vec2::ZERO, scalar(24)?, instant, wake);
                }
            }
            Self::Bodies => unreachable!(),
        }
        Ok(())
    }
}
pub(super) fn records(vm: &mut Runtime, v: &Value, stride: usize) -> R<Vec<u8>> {
    read_buffer(vm, v, stride, "length", "begin")
}
pub(super) fn read_buffer(
    vm: &mut Runtime,
    v: &Value,
    stride: usize,
    length: &str,
    pointer: &str,
) -> R<Vec<u8>> {
    let len = member(vm, v, length)?.as_i32()? as usize;
    if len > crate::MAX_OBJECTS {
        return Err(host("physics batch limit"));
    }
    if len == 0 {
        return Ok(vec![]);
    }
    let addr = member(vm, v, pointer)?.as_native_int()? as usize;
    vm.check_guest_range(addr, len * stride)?;
    vm.read_native(addr, len * stride)
}
fn id(row: &[u8]) -> u64 {
    u64::from_le_bytes(row[..8].try_into().unwrap())
}
// Linux 6000.7, 0x15eb5e0. The managed writer uses the compacted index
// map to select the source poses for its TransformAccessArray job. Invalid
// bodies are skipped here and counted by the subsequent SetBatchTransform.
fn batch_transforms(api: Api, e: &Engine, vm: &mut Runtime, a: &[Value]) -> R<Option<Value>> {
    let stride = Batch::Transform.stride(api, e, vm)?;
    let rows = records(vm, &a[0], stride)?;
    let array = a[2].as_native_int()? as usize;
    let map = member(vm, &a[1], "begin")?.as_native_int()? as usize;
    let capacity = member(vm, &a[1], "length")?.as_i32()?;
    let reject = Ok(Some(Value::I32(-1)));
    if rows.is_empty() || map == 0 || array == 0 || capacity < (rows.len() / stride) as i32 {
        return reject;
    }
    let mut seen = std::collections::HashSet::new();
    let mut world = None;
    let mut ids = Vec::new();
    let mut indices = Vec::new();
    {
        let g = store(e)?;
        for (index, row) in rows.chunks_exact(stride).enumerate() {
            let Some(body) = g.dynamics.bodies.get(&id(row)) else {
                continue;
            };
            if world.is_some_and(|w| w != body.world)
                || body.transform_object == 0
                || !seen.insert(body.transform_object)
            {
                return reject;
            }
            world = Some(body.world);
            ids.push(Some(body.transform_object));
            indices.extend_from_slice(&(index as i32).to_le_bytes());
        }
    }
    {
        let scene = e.world()?;
        for &transform in &seen {
            if scene.tr(transform).is_err() {
                return reject;
            }
        }
    }
    let count = ids.len() as i32;
    if count > 0 {
        vm.check_guest_range(map, indices.len())?;
    }
    crate::native::bind::jobs::populate_transforms(e, vm, array, ids)?;
    if count > 0 {
        vm.write_native(map, &indices)?;
    }
    Ok(Some(Value::I32(count)))
}

pub(super) fn install(vm: &mut Runtime, e: &Shared, api: Api) {
    let counts = e.since(6000, 7);
    if counts {
        api.bind(
            vm,
            e,
            "PhysicsBody_GetBatchTransformObjects_Injected",
            3,
            move |e, vm, a| batch_transforms(api, e, vm, a),
        );
    }
    api.bind(
        vm,
        e,
        "PhysicsBody_CreateBatch_Injected",
        if counts { 7 } else { 5 },
        move |e, vm, a| {
            let world = world_id(vm, &a[0])?;
            let count = a[2].as_i32()? as usize;
            if counts && (a[3].as_native_int()? != 0 || a[4].as_i32()? != 0) {
                return Err(host("physics batch creation with an owner is unsupported"));
            }
            // Unity 6000.7 0x15e7033..0x15e7053: repeat a single definition or
            // consume exactly one definition per requested body.
            let n = member(vm, &a[1], "length")?.as_i32()? as usize;
            if count == 0 || count > crate::MAX_OBJECTS || (n != 1 && n != count) {
                return Err(host("invalid body batch dimensions"));
            }
            {
                let mut g = store(e)?;
                g.dynamics.world(world)?;
                if g.dynamics.bodies.len() > crate::MAX_OBJECTS - count {
                    return Err(host("physics body limit"));
                }
            }
            let ty = e.managed_type(vm, &api.name("PhysicsBodyDefinition"))?;
            let stride = vm
                .unmanaged_size(&ty)?
                .filter(|&s| s > 0 && s <= 1024)
                .ok_or_else(|| host("invalid body definition stride"))?;
            let rows = records(vm, &a[1], stride)?;
            let mut defs = Vec::with_capacity(n);
            for row in rows.chunks_exact(stride) {
                let definition = vm.native_value_from_image(&ty, row)?;
                defs.push(Body::create(e, vm, world, &definition)?);
            }
            let mut keys = Vec::with_capacity(count);
            let result = (|| {
                {
                    let mut g = store(e)?;
                    for def in defs.iter().cycle().take(count) {
                        keys.push(g.dynamics.add(def.clone())?);
                    }
                }
                api.handles(
                    e,
                    vm,
                    &a[a.len() - 2],
                    &a[a.len() - 1],
                    keys.iter().copied().map(u64::to_le_bytes),
                )
            })();
            if result.is_err() {
                let mut g = store(e)?;
                for key in keys {
                    g.dynamics.remove(key);
                }
            }
            result
        },
    );
    for (op, kind) in [
        ("Velocity", Batch::Velocity),
        ("Transform", Batch::Transform),
        ("Force", Batch::Force),
        ("Impulse", Batch::Impulse),
    ] {
        api.bind(
            vm,
            e,
            &format!("PhysicsBody_SetBatch{op}_Injected"),
            1,
            move |e, vm, a| {
                let stride = kind.stride(api, e, vm)?;
                let rows = records(vm, &a[0], stride)?;
                let mut g = store(e)?;
                // Linux 6000.7 SetBatchVelocity 0x15e9160 increments the
                // return count on invalid handles, not successful writes.
                let mut ignored = 0;
                for row in rows.chunks_exact(stride) {
                    if let Some(b) = g.dynamics.bodies.get_mut(&id(row)) {
                        kind.apply(b, row)?;
                        if matches!(kind, Batch::Transform) {
                            g.dynamics.invalidate_body(id(row));
                        }
                    } else {
                        ignored += 1
                    }
                }
                Ok(counts.then_some(Value::I32(ignored)))
            },
        );
        if !matches!(kind, Batch::Velocity | Batch::Transform) {
            continue;
        }
        api.bind(
            vm,
            e,
            &format!("PhysicsBody_GetBatch{op}_Injected"),
            3,
            move |e, vm, a| {
                let stride = kind.stride(api, e, vm)?;
                let ids = records(vm, &a[0], 8)?;
                let mut bytes = Vec::with_capacity(ids.len() / 8 * stride);
                {
                    let g = store(e)?;
                    for key in ids.chunks_exact(8) {
                        let Some(b) = g.dynamics.bodies.get(&id(key)) else {
                            continue;
                        };
                        bytes.extend_from_slice(key);
                        let fields = match kind {
                            Batch::Velocity => &[b.v.x, b.v.y, b.omega][..],
                            Batch::Transform => &[b.position.x, b.position.y, b.rot.x, b.rot.y][..],
                            _ => unreachable!(),
                        };
                        for n in fields {
                            bytes.extend_from_slice(&n.to_le_bytes())
                        }
                        // Both fields are present in readbacks (0x15e9af6/0x15ebfe6).
                        bytes.extend_from_slice(&[1, 1, 0, 0]);
                    }
                }
                api.buffer(e, vm, &a[1], &a[2], &bytes, stride)
            },
        );
    }
    api.bind(
        vm,
        e,
        "PhysicsBody_DestroyBatch_Injected",
        if counts { 2 } else { 1 },
        move |e, vm, a| {
            let stride = Batch::Bodies.stride(api, e, vm)?;
            let ids = records(vm, &a[0], stride)?;
            let owner = if counts { a[1].as_i32()? } else { 0 };
            let mut g = store(e)?;
            for row in ids.chunks_exact(stride) {
                let key = id(row);
                if g.dynamics
                    .bodies
                    .get(&key)
                    .is_some_and(|b| b.slots.owner_key == owner)
                {
                    g.dynamics.remove(key);
                }
            }
            Ok(None)
        },
    );
}
