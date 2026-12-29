// SPDX-License-Identifier: MPL-2.0
//! PhysicsShape handles are scoped to the world, and removed with their body.
//! Store only blittable value images, never managed pointers or array borrows.
use super::*;
use crate::native::bind::{extras::put_fields, physics2d::geometry::Collider};
mod buoyancy;
mod chain;
mod contact;
mod definition;
mod events;
mod groups;
mod motion;
mod proxy;
mod selection;
mod query;
mod user_data;
mod wind;
use definition::Definition;

const GEOMETRIES: [&str; 5] = ["Circle", "Capsule", "Segment", "Polygon", "ChainSegment"];
struct Attached {
    body: u64,
    collider: Collider,
    proxy: Option<proxy::Proxy>,
    geometry: Vec<u8>,
    def: Definition,
    visitors: Vec<u64>,
    group: u64,
    chain: u64,
    slots: Slots,
}
impl Attached {
    fn mass(&self) -> Mass {
        let (kg, center, inertia) = self.collider.mass(self.def.density);
        Mass {
            kg,
            center,
            inertia,
        }
    }
}
#[derive(Default)]
pub(in super::super) struct Shapes {
    retain_proxies: bool,
    objects: BTreeMap<u64, Attached>,
    journals: BTreeMap<u16, events::Journal>,
    serial: u64,
    group_serial: u64,
    chains: BTreeMap<u64, chain::Chain>,
    chain_serial: u32,
    free: Vec<(u32, u16)>,
    last: u32,
}
impl Shapes {
    fn get(&self, id: u64) -> R<&Attached> {
        self.objects
            .get(&id)
            .ok_or_else(|| host("invalid physics shape"))
    }
    fn get_mut(&mut self, id: u64) -> R<&mut Attached> {
        self.objects
            .get_mut(&id)
            .ok_or_else(|| host("invalid physics shape"))
    }
    fn add(&mut self, shape: Attached) -> R<u64> {
        if self.objects.len() >= crate::MAX_OBJECTS {
            return Err(host("physics shape limit"));
        }
        let (slot, generation) = match self.free.pop() {
            Some(pair) => pair,
            None => {
                self.last = self
                    .last
                    .checked_add(1)
                    .ok_or_else(|| host("shape handles exhausted"))?;
                (self.last, 1)
            }
        };
        let key = slot as u64 | (shape.body & 0xffff_0000_0000) | ((generation as u64) << 48);
        self.objects.insert(key, shape);
        Ok(key)
    }
    fn remove(&mut self, id: u64) -> Option<Attached> {
        let item = self.objects.remove(&id)?;
        self.invalidate(id);
        if let Some(g) = ((id >> 48) as u16).checked_add(1) {
            self.free.push((id as u32, g))
        }
        Some(item)
    }
    pub(in super::super) fn remove_body(&mut self, b: Body) {
        for id in b.shapes {
            if let Some(item) = self.remove(id)
                && item.chain != 0
            {
                self.chains.remove(&item.chain);
            }
        }
    }
}
impl State {
    pub(in super::super) fn invalidate_body(&mut self, key: u64) {
        if let Some(body) = self.bodies.get(&key) {
            for id in &body.shapes {
                if self.shapes.retain_proxies && let Some(shape) = self.shapes.objects.get_mut(id) {
                    shape.sync_proxy(body, self.settings);
                }
                self.shapes.invalidate(*id);
            }
        }
    }
    pub(super) fn refresh_mass(&mut self, key: u64) -> R<()> {
        let b = self
            .bodies
            .get_mut(&key)
            .ok_or_else(|| host("invalid shape parent"))?;
        if b.kind != DYNAMIC {
            return Ok(());
        }
        let previous = b.center();
        // Online parallel-axis theorem: combine two *central* moments without
        // subtracting two large inertias when fixtures sit far from local zero.
        let mut mass = Mass {
            kg: 0.,
            inertia: 0.,
            center: Vec2::ZERO,
        };
        for id in &b.shapes {
            let next = self.shapes.get(*id)?.mass();
            if next.kg <= 0. {
                continue;
            }
            let delta = next.center - mass.center;
            let sum = mass.kg + next.kg;
            let t = next.kg / sum;
            mass.inertia += next.inertia + mass.kg * t * delta.length_squared();
            mass.center += t * delta;
            mass.kg = sum;
        }
        b.mass = b.apply_overrides(mass);
        b.v += b.omega * (b.center() - previous).perp();
        Ok(())
    }
    fn detach(&mut self, id: u64, update: bool) -> R<bool> {
        if self.shapes.objects.get(&id).is_some_and(|s| s.chain != 0) {
            return Ok(false);
        }
        let Some(s) = self.shapes.remove(id) else {
            return Ok(false);
        };
        self.body(s.body)?.shapes.retain(|k| *k != id);
        if update {
            self.refresh_mass(s.body)?
        }
        Ok(true)
    }
    fn detach_many(&mut self, ids: impl Iterator<Item = u64>, update: bool) -> R<()> {
        let mut parents = std::collections::BTreeSet::new();
        for id in ids {
            if self.shapes.objects.get(&id).is_some_and(|s| s.chain != 0) {
                continue;
            }
            if let Some(item) = self.shapes.remove(id) {
                parents.insert(item.body);
            }
        }
        for key in parents {
            let b = self
                .bodies
                .get_mut(&key)
                .ok_or_else(|| host("invalid shape parent"))?;
            b.shapes.retain(|id| self.shapes.objects.contains_key(id));
            if update {
                self.refresh_mass(key)?;
            }
        }
        Ok(())
    }
    fn attach(&mut self, item: Attached) -> R<u64> {
        let key = item.body;
        let update = item.def.start_mass;
        self.body(key)?;
        let id = self.shapes.add(item)?;
        self.rebuild_proxy(id);
        self.body(key)?.shapes.push(id);
        if update {
            self.refresh_mass(key)?;
        }
        Ok(id)
    }
}
fn image(vm: &mut Runtime, v: &Value) -> R<Vec<u8>> {
    let v = deref(vm, v)?;
    let ty = vm.runtime_type(&v)?;
    vm.native_value_image(&ty, &v)
}
fn bounds(e: &Engine, vm: &mut Runtime, out: &Value, (lo, hi): (Vec2, Vec2)) -> R<()> {
    let lo = e.layouts.new_vec2(vm, lo)?;
    let hi = e.layouts.new_vec2(vm, hi)?;
    put_fields(vm, out, &[("m_LowerBound", lo), ("m_UpperBound", hi)])
}
// The managed FromSpan<T> helper lets a pointer to a pinned local escape
// into its caller. The CLR releases its pin mirror on return. For these
// synchronous ReadOnlySpan inputs, copy the slice while it is still valid.
// The frame allocator owns the image. The returned PhysicsBuffer is a
// borrowed view (Allocator.None) and cannot dispose that memory itself.
fn install_input_buffer(vm: &mut Runtime, e: &Shared, api: Api) {
    use crate::native::bind::collections;
    let name = format!("{}+PhysicsBuffer", api.ty);
    let Ok(ty) = e.managed_type(vm, &name) else {
        return;
    };
    let Ok(handle) = vm.find_method(ty.assembly, &name, "FromSpan", 1) else {
        return;
    };
    let engine = e.clone();
    let _ = vm.bind_generic_definition(&handle, move |vm, m, a| {
        let element = m
            .method_args
            .first()
            .ok_or_else(|| host("missing physics buffer element type"))?;
        let stride = vm
            .unmanaged_size(element)?
            .filter(|s| (1..=1024).contains(s))
            .ok_or_else(|| host("invalid physics element size"))?;
        let bytes = vm.span_image(&a[0])?;
        let count = bytes.len() / stride;
        if count > crate::MAX_OBJECTS || bytes.len() % stride != 0 {
            return Err(host("invalid physics input length"));
        }
        let ptr = if count == 0 {
            0
        } else {
            let address = collections::malloc(
                &engine,
                vm,
                &[
                    Value::I64(bytes.len() as i64),
                    Value::I32(16),
                    Value::I32(2),
                ],
            )?
            .ok_or_else(|| host("missing physics input allocation"))?
            .as_native_int()?;
            vm.write_native(address as usize, &bytes)?;
            address
        };
        Ok(Some(named(
            &engine,
            vm,
            &name,
            &[
                ("m_Buffer", Value::NativeInt(ptr)),
                ("m_Size", Value::I32(count as i32)),
                ("m_Allocator", Value::I32(1)),
            ],
        )?))
    });
}
pub(super) fn install(vm: &mut Runtime, e: &Shared, api: Api) {
    install_input_buffer(vm, e, api);
    definition::install(vm, e, api);
    groups::install(vm, e, api);
    user_data::install(vm, e, api);
    selection::install(vm, e, api);
    proxy::install(vm, e, api);
    chain::install(vm, e, api);
    contact::install(vm, e, api);
    events::install(vm, e, api);
    query::install(vm, e, api);
    wind::install(vm, e, api);
    buoyancy::install(vm, e, api);
    motion::install(vm, e, api);
    api.bind(
        vm,
        e,
        "PhysicsBody_GetShapeCount_Injected",
        1,
        |e, vm, a| {
            let id = body_id(vm, &a[0])?;
            Ok(Some(Value::I32(
                store(e)?.dynamics.body(id)?.shapes.len() as i32
            )))
        },
    );
    api.bind(
        vm,
        e,
        "PhysicsBody_GetShapes_Injected",
        3,
        move |e, vm, a| {
            let id = body_id(vm, &a[0])?;
            let keys = store(e)?.dynamics.body(id)?.shapes.clone();
            api.handles(e, vm, &a[1], &a[2], keys.into_iter().map(u64::to_le_bytes))
        },
    );
    api.bind(
        vm,
        e,
        "PhysicsBody_ApplyMassFromShapes_Injected",
        1,
        |e, vm, a| {
            let id = body_id(vm, &a[0])?;
            store(e)?.dynamics.refresh_mass(id)?;
            Ok(None)
        },
    );
    api.bind(
        vm,
        e,
        "PhysicsBody_CalculateAABB_Injected",
        2,
        |e, vm, a| {
            let id = body_id(vm, &a[0])?;
            let g = store(e)?;
            let s = &g.dynamics;
            let b = s
                .bodies
                .get(&id)
                .ok_or_else(|| host("invalid physics body"))?;
            let mut result = None;
            for key in &b.shapes {
                let (a, z) = s.shapes.get(*key)?.collider.bounds(b.position, b.rot);
                result = Some(match result {
                    Some((lo, hi)) => (a.min(lo), z.max(hi)),
                    None => (a, z),
                })
            }
            bounds(e, vm, &a[1], result.unwrap_or((b.position, b.position)))?;
            Ok(None)
        },
    );
    for (kind, name) in GEOMETRIES.into_iter().enumerate() {
        let kind = kind as i32;
        api.bind(
            vm,
            e,
            &format!("PhysicsShape_Create{name}Shape_Injected"),
            4,
            move |e, vm, a| {
                let body = body_id(vm, &a[0])?;
                let collider = Collider::read(kind, e, vm, &a[1])?;
                let geometry = image(vm, &a[1])?;
                let def = Definition::read(vm, &a[2])?;
                let key = store(e)?.dynamics.attach(Attached {
                    proxy: None,
                    body,
                    collider,
                    geometry,
                    def,
                    visitors: Vec::new(),
                    group: 0,
                    chain: 0,
                    slots: Slots::default(),
                })?;
                let r = api.out(e, vm, "PhysicsShape", &key.to_le_bytes(), &a[3]);
                if r.is_err() {
                    store(e)?.dynamics.detach(key, true)?;
                }
                r
            },
        );
        if e.since(6000, 7) {
            api.bind(
                vm,
                e,
                &format!("PhysicsShape_SetBatch{name}Geometry_Injected"),
                2,
                move |e, vm, a| {
                    let handles = batch::records(vm, &a[0], 8)?;
                    let n = handles.len() / 8;
                    let count = member(vm, &a[1], "length")?.as_i32()? as usize;
                    // Linux 6000.7 0x16722bc, 0x1672516: one shared value or
                    // one per shape. 0x167291f/0x1672a98 count down on success.
                    if n == 0 || (count != 1 && count != n) {
                        return Err(host("invalid shape batch dimensions"));
                    }
                    let ty = e.managed_type(vm, &api.name(&format!("{name}Geometry")))?;
                    let stride = vm
                        .unmanaged_size(&ty)?
                        .filter(|s| (1..=1024).contains(s))
                        .ok_or_else(|| host("invalid geometry stride"))?;
                    let rows = batch::records(vm, &a[1], stride)?;
                    let mut parsed = Vec::with_capacity(count);
                    for row in rows.chunks_exact(stride) {
                        let value = vm.native_value_from_image(&ty, row)?;
                        parsed.push(Collider::validated(kind, e, vm, &value)?);
                    }
                    let mut g = store(e)?;
                    let mut failed = n as i32;
                    for (i, row) in handles.chunks_exact(8).enumerate() {
                        let id = u64::from_le_bytes(row.try_into().unwrap());
                        let index = if count == 1 { 0 } else { i };
                        let (Some(item), Some(collider)) =
                            (g.dynamics.shapes.objects.get_mut(&id), parsed[index])
                        else {
                            continue;
                        };
                        item.collider = collider;
                        item.geometry.clear();
                        item.geometry
                            .extend_from_slice(&rows[index * stride..][..stride]);
                        g.dynamics.shapes.invalidate(id);
                        g.dynamics.rebuild_proxy(id);
                        failed -= 1;
                    }
                    Ok(Some(Value::I32(failed)))
                },
            );
        }
        for set in [false, true] {
            let op = if set { "Set" } else { "Get" };
            api.bind(
                vm,
                e,
                &format!("PhysicsShape_{op}{name}Geometry_Injected"),
                2,
                move |e, vm, a| {
                    let id = body_id(vm, &a[0])?;
                    let mut g = store(e)?;
                    let shape = g.dynamics.shapes.get_mut(id)?;
                    if set {
                        let c = Collider::read(kind, e, vm, &a[1])?;
                        shape.geometry = image(vm, &a[1])?;
                        shape.collider = c;
                        g.dynamics.rebuild_proxy(id);
                        g.dynamics.shapes.invalidate(id);
                        Ok(None)
                    } else {
                        if kind != shape.collider.kind() {
                            return Err(host("shape geometry type mismatch"));
                        }
                        api.out(e, vm, &format!("{name}Geometry"), &shape.geometry, &a[1])
                    }
                },
            );
        }
    }
    api.bind(vm, e, "PhysicsShape_IsValid_Injected", 1, |e, vm, a| {
        let id = body_id(vm, &a[0])?;
        Ok(boolean(store(e)?.dynamics.shapes.objects.contains_key(&id)))
    });
    api.bind(vm, e, "PhysicsShape_Destroy_Injected", 3, |e, vm, a| {
        let id = body_id(vm, &a[0])?;
        let mut g = store(e)?;
        let key = a[2].as_i32()?;
        Ok(boolean(
            g.dynamics
                .shapes
                .objects
                .get(&id)
                .is_some_and(|s| s.slots.owner_key == key)
                && g.dynamics.detach(id, bool_arg(&a[1])?)?,
        ))
    });
    let owner = e.since(6000, 7);
    api.bind(
        vm,
        e,
        "PhysicsShape_CreateShapeBatch_Injected",
        if owner { 8 } else { 6 },
        move |e, vm, a| {
            if owner && (a[4].as_native_int()? != 0 || a[5].as_i32()? != 0) {
                return Err(host("shape batches with an owner are unsupported"));
            }
            let body = body_id(vm, &a[0])?;
            // FromSpan uses PhysicsBuffer here, unlike SetBatchGeometry's
            // ManagedSpanWrapper. m_Size counts elements, not bytes.
            let count = member(vm, &a[1], "m_Size")?.as_i32()? as usize;
            {
                let mut g = store(e)?;
                g.dynamics.body(body)?;
                if count > crate::MAX_OBJECTS - g.dynamics.shapes.objects.len() {
                    return Err(host("physics shape limit"));
                }
            }
            // Unity 6000.7 Linux 0x165c42e: one shape type selects the stride
            // for the whole span. Resolve the layout in the game assembly.
            let kind = a[2].as_i32()?;
            let name = GEOMETRIES
                .get(kind as usize)
                .ok_or_else(|| host("invalid shape type"))?;
            let ty = e.managed_type(vm, &api.name(&format!("{name}Geometry")))?;
            let stride = vm
                .unmanaged_size(&ty)?
                .filter(|s| (1..=1024).contains(s))
                .ok_or_else(|| host("invalid geometry stride"))?;
            let rows = batch::read_buffer(vm, &a[1], stride, "m_Size", "m_Buffer")?;
            let def = Definition::read(vm, &a[3])?;
            let mut parsed = Vec::with_capacity(count);
            for row in rows.chunks_exact(stride) {
                let value = vm.native_value_from_image(&ty, row)?;
                parsed.push(Collider::read(kind, e, vm, &value)?);
            }
            // Validate all geometry first. Publish the mass change only after
            // the NativeArray succeeds, so failure leaves the original body intact.
            let mut ids = Vec::with_capacity(count);
            let result = (|| {
                {
                    let mut g = store(e)?;
                    for (collider, row) in parsed.into_iter().zip(rows.chunks_exact(stride)) {
                        let id = g.dynamics.shapes.add(Attached {
                            proxy: None,
                            body,
                            collider,
                            geometry: row.to_vec(),
                            def: def.clone(),
                            visitors: Vec::new(),
                            group: 0,
                            chain: 0,
                            slots: Slots::default(),
                        })?;
                        g.dynamics.rebuild_proxy(id);
                        ids.push(id);
                        g.dynamics.body(body)?.shapes.push(id);
                    }
                }
                api.handles(
                    e,
                    vm,
                    &a[a.len() - 2],
                    &a[a.len() - 1],
                    ids.iter().copied().map(u64::to_le_bytes),
                )
            })();
            if result.is_err() {
                store(e)?.dynamics.detach_many(ids.into_iter(), false)?;
            } else if def.start_mass && count != 0 {
                store(e)?.dynamics.refresh_mass(body)?;
            }
            result
        },
    );
    api.bind(
        vm,
        e,
        "PhysicsShape_DestroyBatch_Injected",
        if owner { 3 } else { 2 },
        move |e, vm, a| {
            let rows = batch::records(vm, &a[0], 8)?;
            let update = bool_arg(&a[1])?;
            let key = if owner { a[2].as_i32()? } else { 0 };
            let mut g = store(e)?;
            let ids = rows
                .chunks_exact(8)
                .map(|row| u64::from_le_bytes(row.try_into().unwrap()))
                .filter(|id| {
                    g.dynamics
                        .shapes
                        .objects
                        .get(id)
                        .is_some_and(|s| s.slots.owner_key == key)
                })
                .collect::<Vec<_>>();
            g.dynamics.detach_many(ids.into_iter(), update)?;
            Ok(None)
        },
    );
    for (op, n) in [
        ("GetWorld", 2),
        ("GetBody", 2),
        ("GetShapeType", 1),
        ("IsChainSegmentShape", 1),
        ("GetLocalCenter", 2),
        ("CalculateAABB", 2),
        ("ClosestPoint", 3),
        ("OverlapPoint", 2),
        ("CastRay", 3),
        ("CastShape", 3),
        ("GetMassConfiguration", 2),
        ("GetPerimeter", 1),
        ("GetPerimeterProjected", 2),
    ] {
        api.bind(
            vm,
            e,
            &format!("PhysicsShape_{op}_Injected"),
            n,
            move |e, vm, a| {
                let id = body_id(vm, &a[0])?;
                let g = store(e)?;
                let s = &g.dynamics;
                let shape = s.shapes.get(id)?;
                let b = s
                    .bodies
                    .get(&shape.body)
                    .ok_or_else(|| host("missing physics body"))?;
                let c = &shape.collider;
                match op {
                    "GetWorld" => {
                        return api.out(e, vm, "PhysicsWorld", &b.world.to_le_bytes(), &a[1]);
                    }
                    "GetBody" => {
                        return api.out(e, vm, "PhysicsBody", &shape.body.to_le_bytes(), &a[1]);
                    }
                    "GetShapeType" => return Ok(Some(Value::I32(c.kind()))),
                    "IsChainSegmentShape" => return Ok(boolean(c.kind() == 4)),
                    "GetLocalCenter" => e.layouts.put_vec2(vm, &a[1], c.center())?,
                    "CalculateAABB" => bounds(e, vm, &a[1], c.bounds(b.position, b.rot))?,
                    "GetMassConfiguration" => {
                        let m = shape.mass().value(api, e, vm)?;
                        put(vm, &a[1], m)?;
                    }
                    "GetPerimeter" => return Ok(Some(Value::F32(c.perimeter()))),
                    "GetPerimeterProjected" => {
                        let axis = e.layouts.vec2(vm, &a[1])?;
                        if !axis.is_finite() {
                            return Err(host("invalid projection axis"));
                        }
                        return Ok(Some(Value::F32(c.width(axis))));
                    }
                    "CastRay" | "CastShape" => {
                        c.cast(b.position, b.rot, op == "CastRay", e, vm, a)?
                    }
                    "ClosestPoint" | "OverlapPoint" => {
                        let q = e.layouts.vec2(vm, &a[1])?;
                        if !q.is_finite() {
                            return Err(host("invalid shape query point"));
                        }
                        let (inside, nearest) = c.point(b.position, b.rot, q);
                        if op == "OverlapPoint" {
                            return Ok(boolean(inside));
                        }
                        e.layouts.put_vec2(vm, &a[2], nearest)?;
                    }
                    _ => unreachable!(),
                }
                Ok(None)
            },
        )
    }
}
