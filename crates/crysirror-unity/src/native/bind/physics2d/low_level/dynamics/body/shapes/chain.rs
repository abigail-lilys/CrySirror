// SPDX-License-Identifier: MPL-2.0
//! World-owned chains. The individual segments are regular shape handles
//! in the broad phase, but their lifetime is tied to the parent chain.
use super::*;

pub(super) struct Chain {
    pub(super) slots: Slots,
    body: u64,
    pub(super) segments: Vec<u64>,
    closed: bool,
    world_drawing: bool,
}

fn defaults(api: Api, e: &Engine, vm: &mut Runtime) -> R<Value> {
    // 6000.7 Linux PhysicsChain_GetDefaultDefinition 0x1607848.
    let d = definition::defaults(api, e, vm)?;
    let material = member(vm, &d, "surfaceMaterial")?;
    let filter = member(vm, &d, "contactFilter")?;
    named(
        e,
        vm,
        &api.name("PhysicsChainDefinition"),
        &[
            ("m_SurfaceMaterial", material),
            ("m_ContactFilter", filter),
            ("m_IsLoop", Value::I32(1)),
            ("m_TriggerEvents", Value::I32(1)),
        ],
    )
}

fn segment_definition(api: Api, e: &Engine, vm: &mut Runtime, d: &Value) -> R<Definition> {
    let mut v = definition::defaults(api, e, vm)?;
    for (src, dst) in [
        ("m_SurfaceMaterial", "surfaceMaterial"),
        ("m_ContactFilter", "contactFilter"),
        ("m_TriggerEvents", "m_TriggerEvents"),
    ] {
        let field = member(vm, d, src)?;
        definition::set(vm, &mut v, dst, field)?;
    }
    // Native chain creation 0x15dc650: these are edges of zero area,
    // with trigger reporting inherited from the chain definition.
    definition::set(vm, &mut v, "m_ContactEvents", Value::I32(0))?;
    Definition::read(vm, &v)
}

fn vertices(e: &Engine, vm: &mut Runtime, src: &Value, closed: bool) -> R<Vec<Vec2>> {
    let bytes = if e.since(6000, 5) {
        batch::records(vm, src, 8)?
    } else {
        batch::read_buffer(vm, src, 8, "m_Count", "m_Points")?
    };
    let slop = store(e)?.dynamics.settings.linear_slop();
    let mut points = Vec::<Vec2>::with_capacity(bytes.len() / 8);
    for row in bytes.chunks_exact(8) {
        let p = Vec2::new(
            f32::from_le_bytes(row[..4].try_into().unwrap()),
            f32::from_le_bytes(row[4..].try_into().unwrap()),
        );
        if !p.is_finite()
            || points
                .last()
                .is_some_and(|q| q.distance_squared(p) <= slop * slop)
        {
            return Ok(vec![]);
        }
        points.push(p);
    }
    if points.len() < if closed { 3 } else { 4 }
        || (closed && points[0].distance_squared(*points.last().unwrap()) <= slop * slop)
    {
        return Ok(vec![]);
    }
    Ok(points)
}

fn edges(points: &[Vec2], closed: bool) -> impl ExactSizeIterator<Item = [Vec2; 4]> + '_ {
    let n = points.len();
    let range = if closed { 0..n } else { 1..n.saturating_sub(2) };
    range.map(move |i| {
        [
            points[i],
            points[(i + 1) % n],
            points[(i + n - 1) % n],
            points[(i + 2) % n],
        ]
    })
}

// Standalone segments are values, with no owning physics chain. Both
// APIs validate the entire input before publishing any records. Linux
// 6000.7 0x1624d60 and 0x1625670, including the exact target size check.
fn standalone(
    api: Api,
    e: &Engine,
    vm: &mut Runtime,
    src: &Value,
    t: &Value,
    closed: bool,
) -> R<Vec<u8>> {
    let ty = e.managed_type(vm, &api.name("ChainSegmentGeometry"))?;
    if vm.unmanaged_size(&ty)? != Some(36) {
        return Err(host("unexpected chain segment layout"));
    }
    let mut points = vertices(e, vm, src, closed)?;
    let p = vector(e, vm, t, "position")?;
    let r = vector(e, vm, &member(vm, t, "rotation")?, "direction")?;
    if !p.is_finite()
        || !r.is_finite()
        || r.length_squared() <= 0.9994
        || r.length_squared() >= 1.0006
    {
        return Ok(Vec::new());
    }
    for v in &mut points {
        *v = p + r.rotate(*v);
    }
    let records = edges(&points, closed);
    let mut bytes = Vec::with_capacity(records.len() * 36);
    for row in records {
        for v in row {
            bytes.extend_from_slice(&v.x.to_le_bytes());
            bytes.extend_from_slice(&v.y.to_le_bytes());
        }
        bytes.extend_from_slice(&(-1i32).to_le_bytes());
    }
    Ok(bytes)
}

// Build every edge before publishing any of them. Open chains use the
// outermost vertices for adjacency only, including at the two endpoints.
fn geometry(
    api: Api,
    e: &Engine,
    vm: &mut Runtime,
    points: &[Vec2],
    closed: bool,
    key: u64,
) -> R<Vec<(Collider, Vec<u8>)>> {
    let records = edges(points, closed);
    let mut out = Vec::with_capacity(records.len());
    for [first, second, before, after] in records {
        let a = e.layouts.new_vec2(vm, first)?;
        let b = e.layouts.new_vec2(vm, second)?;
        let edge = named(
            e,
            vm,
            &api.name("SegmentGeometry"),
            &[("m_Point1", a), ("m_Point2", b)],
        )?;
        let prev = e.layouts.new_vec2(vm, before)?;
        let next = e.layouts.new_vec2(vm, after)?;
        let v = named(
            e,
            vm,
            &api.name("ChainSegmentGeometry"),
            &[
                ("m_Segment", edge),
                ("m_Ghost1", prev),
                ("m_Ghost2", next),
                ("m_ChainId", Value::I32(key as i32 - 1)),
            ],
        )?;
        out.push((Collider::read(4, e, vm, &v)?, image(vm, &v)?));
    }
    Ok(out)
}

impl State {
    fn remove_chain(&mut self, key: u64) -> R<bool> {
        let Some(chain) = self.shapes.chains.remove(&key) else {
            return Ok(false);
        };
        for id in chain.segments {
            self.shapes.remove(id);
        }
        let body = self
            .bodies
            .get_mut(&chain.body)
            .ok_or_else(|| host("invalid chain parent"))?;
        body.shapes.retain(|k| self.shapes.objects.contains_key(k));
        Ok(true)
    }
}

fn create(api: Api, e: &Engine, vm: &mut Runtime, a: &[Value]) -> R<Option<Value>> {
    let body = body_id(vm, &a[0])?;
    let closed = bool_arg(&member(vm, &a[2], "m_IsLoop")?)?;
    let points = vertices(e, vm, &a[1], closed)?;
    let mut g = store(e)?;
    let s = &mut g.dynamics;
    if points.is_empty() || !s.bodies.contains_key(&body) {
        return api.out(e, vm, "PhysicsChain", &0u64.to_le_bytes(), &a[3]);
    }
    let def = segment_definition(api, e, vm, &a[2])?;
    let slot = s
        .shapes
        .chain_serial
        .checked_add(1)
        .filter(|i| *i <= i32::MAX as u32)
        .ok_or_else(|| host("chain handles exhausted"))?;
    let key = u64::from(slot) | (body & 0xffff_0000_0000) | (1 << 48);
    let count = if closed {
        points.len()
    } else {
        points.len() - 3
    };
    if count > crate::MAX_OBJECTS - s.shapes.objects.len() {
        return Err(host("chain shape limit"));
    }
    let edges = geometry(api, e, vm, &points, closed, key)?;
    let mut segments = Vec::with_capacity(count);
    for (collider, geometry) in edges {
        let item = Attached {
            proxy: None,
            body,
            collider,
            geometry,
            def: def.clone(),
            chain: key,
            slots: Slots::default(),
            group: 0,
            visitors: Vec::new(),
        };
        match s.shapes.add(item) {
            Ok(id) => {
                s.rebuild_proxy(id);
                segments.push(id);
            }
            Err(err) => {
                for id in segments {
                    s.shapes.remove(id);
                }
                return Err(err);
            }
        }
    }
    s.body(body)?.shapes.extend_from_slice(&segments);
    s.shapes.chain_serial = slot;
    s.shapes.chains.insert(
        key,
        Chain {
            slots: Slots::default(),
            body,
            segments,
            closed,
            world_drawing: true,
        },
    );
    let r = api.out(e, vm, "PhysicsChain", &key.to_le_bytes(), &a[3]);
    if r.is_err() {
        s.remove_chain(key)?;
    }
    r
}

fn update(api: Api, e: &Engine, vm: &mut Runtime, a: &[Value]) -> R<Option<Value>> {
    let key = body_id(vm, &a[0])?;
    let closed = bool_arg(&a[2])?;
    let points = vertices(e, vm, &a[1], closed)?;
    let mut g = store(e)?;
    let s = &mut g.dynamics.shapes;
    let chain = s.chains.get(&key).ok_or_else(|| host("invalid chain"))?;
    if chain.closed != closed || points.len() != chain.segments.len() + if closed { 0 } else { 3 } {
        log::warn!(
            "unity: PhysicsChain.UpdateVertices requires matching topology and valid vertices"
        );
        return Ok(None);
    }
    let edges = geometry(api, e, vm, &points, closed, key)?;
    let segments = chain.segments.clone();
    for (id, (collider, geometry)) in segments.iter().copied().zip(edges) {
        let item = s.get_mut(id)?;
        item.collider = collider;
        item.geometry = geometry;
        s.invalidate(id);
    }
    for id in segments {
        g.dynamics.rebuild_proxy(id);
    }
    Ok(None)
}

fn material(vm: &mut Runtime, e: &Shared, api: Api) {
    for field in [
        "Friction",
        "Bounciness",
        "FrictionMixing",
        "BouncinessMixing",
    ] {
        for write in [false, true] {
            let op = if write { "Set" } else { "Get" };
            api.bind(
                vm,
                e,
                &format!("PhysicsChain_{op}{field}_Injected"),
                if write { 2 } else { 1 },
                move |e, vm, a| {
                    let key = body_id(vm, &a[0])?;
                    let mut g = store(e)?;
                    let shapes = &mut g.dynamics.shapes;
                    let chain = shapes
                        .chains
                        .get(&key)
                        .ok_or_else(|| host("invalid chain"))?;
                    let prop = format!("m_{field}");
                    // The native getter reads the first edge. Setters apply
                    // the modified material to every child in the chain.
                    let value = shapes.get(chain.segments[0])?.def.value(api, e, vm)?;
                    let mut surface = member(vm, &value, "surfaceMaterial")?;
                    if !write {
                        return Ok(Some(member(vm, &surface, &prop)?));
                    }
                    definition::set(vm, &mut surface, &prop, deref(vm, &a[1])?)?;
                    for id in chain.segments.clone() {
                        shapes.update_property(
                            id,
                            api,
                            e,
                            vm,
                            "surfaceMaterial",
                            false,
                            surface.clone(),
                        )?;
                    }
                    Ok(None)
                },
            );
        }
    }
}

pub(super) fn install(vm: &mut Runtime, e: &Shared, api: Api) {
    // Linux 0x1610c23 and 0x1610dce write independent chain and segment
    // flags. A later shape override never changes the chain getter (161111e).
    for chain in [false, true] {
        let owner = if chain {
            "PhysicsChain"
        } else {
            "PhysicsShape"
        };
        for write in [false, true] {
            let op = if write { "Set" } else { "Get" };
            api.bind(
                vm,
                e,
                &format!("{owner}_{op}WorldDrawing_Injected"),
                if write { 2 } else { 1 },
                move |e, vm, a| {
                    let id = body_id(vm, &a[0])?;
                    let mut g = store(e)?;
                    let shapes = &mut g.dynamics.shapes;
                    let drawing = if chain {
                        shapes.chains.get(&id).map(|c| c.world_drawing)
                    } else if let Some(s) = shapes.objects.get(&id) {
                        let def = s.def.value(api, e, vm)?;
                        Some(bool_arg(&member(vm, &def, "m_WorldDrawing")?)?)
                    } else {
                        None
                    };
                    let Some(drawing) = drawing else {
                        e.warn("Drawing property on invalid PhysicsShape or PhysicsChain");
                        return Ok(if write { None } else { boolean(false) });
                    };
                    if !write {
                        return Ok(boolean(drawing));
                    }
                    let next = bool_arg(&a[1])?;
                    let segments = if chain {
                        let c = shapes
                            .chains
                            .get_mut(&id)
                            .ok_or_else(|| host("invalid chain"))?;
                        c.world_drawing = next;
                        c.segments.clone()
                    } else {
                        vec![id]
                    };
                    for segment in segments {
                        shapes.update_property(
                            segment,
                            api,
                            e,
                            vm,
                            "m_WorldDrawing",
                            false,
                            Value::I32(next as i32),
                        )?;
                    }
                    Ok(None)
                },
            );
        }
    }

    api.bind(
        vm,
        e,
        "ChainSegmentGeometry_CreateSegments_Injected",
        5,
        move |e, vm, a| {
            let bytes = if (2..=4).contains(&a[3].as_i32()?) {
                standalone(api, e, vm, &a[0], &a[1], bool_arg(&a[2])?)?
            } else {
                Vec::new()
            };
            let allocator = if bytes.is_empty() {
                &Value::I32(1)
            } else {
                &a[3]
            };
            api.buffer(e, vm, allocator, &a[4], &bytes, 36)
        },
    );
    api.bind(
        vm,
        e,
        "ChainSegmentGeometry_UpdateSegments_Injected",
        4,
        move |e, vm, a| {
            let bytes = standalone(api, e, vm, &a[1], &a[2], bool_arg(&a[3])?)?;
            if !bytes.is_empty()
                && member(vm, &a[0], "length")?.as_i32()? as usize == bytes.len() / 36
            {
                let ptr = member(vm, &a[0], "begin")?.as_native_int()? as usize;
                vm.check_guest_range(ptr, bytes.len())?;
                vm.write_native(ptr, &bytes)?;
            }
            Ok(None)
        },
    );
    api.bind(
        vm,
        e,
        "PhysicsChain_GetDefaultDefinition_Injected",
        2,
        move |e, vm, a| {
            let value = match settings::project_definition(
                e,
                bool_arg(&a[0])?,
                "PhysicsChainDefinition",
            )? {
                Some(snapshot) => snapshot,
                None => defaults(api, e, vm)?,
            };
            put(vm, &a[1], value)?;
            Ok(None)
        },
    );
    api.bind(vm, e, "PhysicsChain_Create_Injected", 4, move |e, vm, a| {
        create(api, e, vm, a)
    });
    api.bind(
        vm,
        e,
        "PhysicsChain_UpdateVertices_Injected",
        3,
        move |e, vm, a| update(api, e, vm, a),
    );
    api.bind(
        vm,
        e,
        "PhysicsChain_Destroy_Injected",
        2,
        move |e, vm, a| {
            let id = body_id(vm, &a[0])?;
            let mut g = store(e)?;
            let key = a[1].as_i32()?;
            Ok(boolean(
                g.dynamics
                    .shapes
                    .chains
                    .get(&id)
                    .is_some_and(|c| c.slots.owner_key == key)
                    && g.dynamics.remove_chain(id)?,
            ))
        },
    );
    api.bind(
        vm,
        e,
        "PhysicsShape_GetChain_Injected",
        2,
        move |e, vm, a| {
            let id = body_id(vm, &a[0])?;
            let key = store(e)?.dynamics.shapes.get(id)?.chain;
            api.out(e, vm, "PhysicsChain", &key.to_le_bytes(), &a[1])
        },
    );
    material(vm, e, api);
    for (op, n) in [
        ("IsValid", 1),
        ("GetWorld", 2),
        ("GetBody", 2),
        ("GetSegmentCount", 1),
        ("GetSegments", 3),
        ("GetSegmentIndex", 2),
        ("CalculateAABB", 2),
        ("ClosestPoint", 4),
        ("CastRay", 4),
        ("CastShape", 4),
    ] {
        api.bind(
            vm,
            e,
            &format!("PhysicsChain_{op}_Injected"),
            n,
            move |e, vm, a| {
                let id = body_id(vm, &a[0])?;
                let g = store(e)?;
                let s = &g.dynamics;
                if op == "IsValid" {
                    return Ok(boolean(s.shapes.chains.contains_key(&id)));
                }
                let chain = s
                    .shapes
                    .chains
                    .get(&id)
                    .ok_or_else(|| host("invalid chain"))?;
                let b = &s.bodies[&chain.body];
                let ids = &chain.segments;
                let edges = || ids.iter().map(|&k| (k, s.shapes.objects[&k].collider));
                match op {
                    "GetWorld" => {
                        return api.out(e, vm, "PhysicsWorld", &b.world.to_le_bytes(), &a[1]);
                    }
                    "GetBody" => {
                        return api.out(e, vm, "PhysicsBody", &chain.body.to_le_bytes(), &a[1]);
                    }
                    "GetSegmentCount" => return Ok(Some(Value::I32(ids.len() as i32))),
                    "GetSegments" => {
                        return api.handles(
                            e,
                            vm,
                            &a[1],
                            &a[2],
                            ids.iter().copied().map(u64::to_le_bytes),
                        );
                    }
                    "GetSegmentIndex" => {
                        let k = body_id(vm, &a[1])?;
                        return Ok(Some(Value::I32(
                            ids.iter().position(|&v| v == k).map_or(-1, |i| i as i32),
                        )));
                    }
                    "CalculateAABB" => {
                        let mut lo = Vec2::splat(f32::INFINITY);
                        let mut hi = -lo;
                        for (_, edge) in edges() {
                            let (a, b) = edge.bounds(b.position, b.rot);
                            lo = lo.min(a);
                            hi = hi.max(b);
                        }
                        bounds(e, vm, &a[1], (lo, hi))?;
                    }
                    "ClosestPoint" => {
                        let q = e.layouts.vec2(vm, &a[1])?;
                        if !q.is_finite() {
                            return Err(host("invalid chain query point"));
                        }
                        let mut best = (f32::INFINITY, 0u64, Vec2::ZERO);
                        for (key, c) in edges() {
                            let p = c.point(b.position, b.rot, q).1;
                            let d = p.distance_squared(q);
                            if d < best.0 {
                                best = (d, key, p)
                            }
                        }
                        api.out(e, vm, "PhysicsShape", &best.1.to_le_bytes(), &a[2])?;
                        e.layouts.put_vec2(vm, &a[3], best.2)?;
                    }
                    "CastRay" | "CastShape" => {
                        let k = Collider::chain_cast(
                            edges(),
                            b.position,
                            b.rot,
                            op == "CastRay",
                            e,
                            vm,
                            a,
                        )?;
                        api.out(e, vm, "PhysicsShape", &k.to_le_bytes(), &a[2])?;
                    }
                    _ => unreachable!(),
                }
                Ok(None)
            },
        );
    }
}
