// SPDX-License-Identifier: MPL-2.0
//! Unity 6000.3–7 PhysicsComposer. Layer inputs are borrowed only while
//! AddLayer runs. Result buffers have their own managed allocator lifetime.
use super::*;
use crate::native::bind::physics2d::geometry::partition_paths;
use clipper2_rust::{ClipType, Clipper64, FillRule, Paths64, Point64};
mod output;
#[cfg(test)]
mod tests;

#[derive(Default)]
pub(super) struct Store {
    slots: Vec<(u16, Option<Composer>)>,
    free: Vec<usize>,
}
struct Composer {
    allocator: i32,
    max: usize,
    delaunay: bool,
    layers: Vec<(u16, Option<Layer>)>,
    free: Vec<usize>,
    rejected: i32,
    islands: Vec<(i32, i32)>,
}
struct Layer {
    order: i32,
    op: i32,
    paths: Vec<Vec<Vec2>>,
}
fn index(key: u64) -> usize {
    (key as u32).wrapping_sub(1) as usize
}
fn key(i: usize, gen_value: u16) -> u64 {
    (i + 1) as u64 | ((gen_value as u64) << 32)
}
impl Store {
    // Linux 6000.7 1565fd9 promotes Temp to TempJob. Composer indices are
    // one-based externally; destruction/reuse advances the 16-bit generation.
    fn create(&mut self, allocator: i32) -> R<u64> {
        if !(2..=4).contains(&allocator) {
            return Ok(0);
        }
        let i = self.free.pop().unwrap_or(self.slots.len());
        if i >= crate::MAX_OBJECTS {
            return Err(host("physics composer capacity"));
        }
        if i == self.slots.len() {
            self.slots.push((0, None));
        }
        let slot = &mut self.slots[i];
        slot.0 = slot.0.wrapping_add(1);
        slot.1 = Some(Composer {
            allocator: allocator.max(3),
            max: 8,
            delaunay: true,
            layers: vec![],
            free: vec![],
            rejected: 0,
            islands: vec![],
        });
        Ok(key(i, slot.0))
    }
    fn get(&mut self, id: u64) -> Option<&mut Composer> {
        let (revision, slot) = self.slots.get_mut(index(id))?;
        if *revision != (id >> 32) as u16 {
            return None;
        }
        slot.as_mut()
    }
    fn destroy(&mut self, id: u64) -> bool {
        if self.get(id).is_none() {
            return false;
        }
        let i = index(id);
        self.slots[i].1 = None;
        self.free.push(i);
        true
    }
}
fn handle_row(owner: usize, i: usize, revision: u16) -> [u8; 12] {
    let mut row = [0; 12];
    row[..4].copy_from_slice(&((i + 1) as u32).to_le_bytes());
    row[4..8].copy_from_slice(&(owner as u32).to_le_bytes());
    row[8..10].copy_from_slice(&revision.to_le_bytes());
    row
}
impl Composer {
    fn add(&mut self, id: u64, l: Layer) -> R<[u8; 12]> {
        let i = self.free.pop().unwrap_or(self.layers.len());
        if i >= crate::MAX_OBJECTS {
            return Err(host("too many composer layers"));
        }
        if i == self.layers.len() {
            self.layers.push((0, None));
        }
        let slot = &mut self.layers[i];
        slot.0 = slot.0.wrapping_add(1);
        slot.1 = Some(l);
        Ok(handle_row(index(id), i, slot.0))
    }
    fn remove(&mut self, id: u64, row: [u8; 12]) {
        let i = u32::from_le_bytes(row[..4].try_into().unwrap()).wrapping_sub(1) as usize;
        if let Some((r, slot)) = self.layers.get_mut(i)
            && row[..10] == handle_row(index(id), i, *r)[..10]
            && slot.take().is_some()
        {
            self.free.push(i);
        }
    }
    fn clear(&mut self) {
        for (i, (_, slot)) in self.layers.iter_mut().enumerate() {
            if slot.take().is_some() {
                self.free.push(i);
            }
        }
    }
    // 155e2a0: the first layer seeds the subject, later layers use
    // Operation OR/AND/NOT/XOR and nonzero winding for both operands.
    fn paths(&self, scale: Vec2) -> R<Paths64> {
        let mut layers = self
            .layers
            .iter()
            .filter_map(|(_, l)| l.as_ref())
            .collect::<Vec<_>>();
        layers.sort_by_key(|l| l.order);
        let mut out = vec![];
        for (idx, l) in layers.into_iter().enumerate() {
            let mut input = vec![];
            for path in &l.paths {
                let mut row = vec![];
                for p in path {
                    let pt = (*p * scale).as_dvec2() * 10_000_000.;
                    if !pt.is_finite() || pt.abs().max_element() >= (1u64 << 50) as f64 {
                        return Err(host("composer coordinate outside safe range"));
                    }
                    row.push(Point64::new(pt.x as i64, pt.y as i64));
                }
                input.push(row);
            }
            let mut c = Clipper64::new();
            c.set_preserve_collinear(false);
            let op = if idx == 0 {
                c.add_subject(&input);
                ClipType::Union
            } else {
                c.add_subject(&out);
                c.add_clip(&input);
                match l.op {
                    0 => ClipType::Union,
                    1 => ClipType::Intersection,
                    2 => ClipType::Difference,
                    3 => ClipType::Xor,
                    _ => return Err(host("composer operation")),
                }
            };
            if !c.execute(op, FillRule::NonZero, &mut out, None) || c.error_code() != 0 {
                return Err(host("composer boolean operation failed"));
            }
        }
        Ok(out)
    }
}
fn read_layer(e: &Engine, vm: &mut Runtime, v: &Value) -> R<Option<Layer>> {
    let int = |name| member(vm, v, name)?.as_i32();
    let op = int("m_Operation")?;
    let order = int("m_Order")?;
    let kind = int("m_LayerType")?;
    let geometry = int("m_GeometryType")?;
    let stride = f32_arg(&member(vm, v, "m_CurveStride")?)?;
    let reverse = bool_arg(&member(vm, v, "m_ReverseWinding")?)?;
    let t = member(vm, v, "m_Transform")?;
    let rot = member(vm, &t, "rotation")?;
    let pos = member(vm, &t, "position")?;
    let p = e.layouts.vec2(vm, &pos)?;
    let direction = member(vm, &rot, "direction")?;
    let r = e.layouts.vec2(vm, &direction)?;
    let b = member(vm, v, "m_DataBuffer")?;
    let n = member(vm, &b, "m_Size")?.as_i32()?;
    let addr = member(vm, &b, "m_Buffer")?.as_native_int()? as usize;
    if !p.is_finite()
        || !(r.length_squared() > 0.9994 && r.length_squared() < 1.0006)
        || !(0..=3).contains(&op)
        || !(0.01..=1.).contains(&stride)
        || addr == 0
        || n <= 0
        || !(0..3).contains(&kind)
    {
        return Ok(None);
    }
    if n as usize > crate::MAX_OBJECTS {
        return Err(host("composer span length"));
    }
    let mut paths = vec![];
    match kind {
        2 => {
            if n < 3 {
                return Ok(None);
            }
            let bytes = vm.read_native(addr, n as usize * 8)?;
            paths.push(
                bytes
                    .chunks_exact(8)
                    .map(|s| {
                        Vec2::new(
                            f32::from_le_bytes(s[..4].try_into().unwrap()),
                            f32::from_le_bytes(s[4..].try_into().unwrap()),
                        )
                    })
                    .collect::<Vec<_>>(),
            );
        }
        0 if geometry == 3 => {
            let bytes = vm.read_native(addr, n as usize * 144)?;
            for row in bytes.chunks_exact(144) {
                let count = u32::from_le_bytes(row[140..144].try_into().unwrap()) as usize;
                if !(3..=8).contains(&count) {
                    return Ok(None);
                }
                if f32::from_le_bytes(row[136..140].try_into().unwrap()) != 0. {
                    return Err(host("rounded composer polygon unsupported"));
                }
                paths.push(
                    row[..count * 8]
                        .chunks_exact(8)
                        .map(|s| {
                            Vec2::new(
                                f32::from_le_bytes(s[..4].try_into().unwrap()),
                                f32::from_le_bytes(s[4..].try_into().unwrap()),
                            )
                        })
                        .collect(),
                );
            }
        }
        _ => return Err(host("unimplemented PhysicsComposer layer geometry")),
    }
    for row in &mut paths {
        for pt in row.iter_mut() {
            *pt = p + r.rotate(*pt);
            if !pt.is_finite() {
                return Ok(None);
            }
        }
        if reverse {
            row.reverse();
        }
    }
    Ok(Some(Layer { order, op, paths }))
}

pub(super) fn install(vm: &mut Runtime, e: &Shared, api: Api) {
    let calls = Api {
        ty: if e.since(6000, 5) {
            "Unity.U2D.Physics.PhysicsComposerScripting2D"
        } else {
            "UnityEngine.LowLevelPhysics2D.PhysicsComposerScripting2D"
        },
        ns: api.ns,
    };
    calls.bind(
        vm,
        e,
        "PhysicsComposer_Create_Injected",
        2,
        move |e, vm, a| {
            let id = store(e)?.dynamics.composers.create(a[0].as_i32()?)?;
            let result = api.out(e, vm, "PhysicsComposer", &id.to_le_bytes(), &a[1]);
            if result.is_err() {
                store(e)?.dynamics.composers.destroy(id);
            }
            result
        },
    );
    calls.bind(vm, e, "Composer_IsValid_Injected", 1, |e, vm, a| {
        let id = body_id(vm, &a[0])?;
        Ok(boolean(store(e)?.dynamics.composers.get(id).is_some()))
    });
    calls.bind(vm, e, "PhysicsComposer_Destroy_Injected", 1, |e, vm, a| {
        let id = body_id(vm, &a[0])?;
        Ok(boolean(store(e)?.dynamics.composers.destroy(id)))
    });
    calls.bind(vm, e, "PhysicsComposer_DestroyAll", 0, |e, _, _| {
        let mut g = store(e)?;
        let s = &mut g.dynamics.composers;
        for (i, (_, slot)) in s.slots.iter_mut().enumerate() {
            if slot.take().is_some() {
                s.free.push(i);
            }
        }
        Ok(None)
    });
    calls.bind(
        vm,
        e,
        "PhysicsComposer_GetComposers_Injected",
        2,
        move |e, vm, a| {
            let allocator = a[0].as_i32()?;
            if !(2..=4).contains(&allocator) {
                return api.buffer(e, vm, &Value::I32(1), &a[1], &[], 8);
            }
            let ids = store(e)?
                .dynamics
                .composers
                .slots
                .iter()
                .enumerate()
                .filter(|(_, (_, s))| s.is_some())
                .map(|(i, (rev, _))| key(i, *rev).to_le_bytes())
                .collect::<Vec<_>>();
            api.handles(e, vm, &a[0], &a[1], ids.into_iter())
        },
    );
    calls.bind(
        vm,
        e,
        "PhysicsComposer_AddLayer_Injected",
        3,
        move |e, vm, a| {
            let id = body_id(vm, &a[0])?;
            let row = if let Some(c) = store(e)?.dynamics.composers.get(id)
                && let Some(l) = read_layer(e, vm, &a[1])?
            {
                c.add(id, l)?
            } else {
                [0; 12]
            };
            let result = api.out(e, vm, "PhysicsComposer+LayerHandle", &row, &a[2]);
            if result.is_err()
                && let Some(c) = store(e)?.dynamics.composers.get(id)
            {
                c.remove(id, row);
            }
            result
        },
    );
    calls.bind(
        vm,
        e,
        "PhysicsComposer_RemoveLayer_Injected",
        2,
        |e, vm, a| {
            let id = body_id(vm, &a[0])?;
            let row = handle(vm, &a[1])?;
            if let Some(c) = store(e)?.dynamics.composers.get(id) {
                c.remove(id, row);
            }
            Ok(None)
        },
    );
    calls.bind(
        vm,
        e,
        "PhysicsComposer_GetLayerHandles_Injected",
        2,
        move |e, vm, a| {
            let id = body_id(vm, &a[0])?;
            let (allocator, rows) = {
                let mut g = store(e)?;
                if let Some(c) = g.dynamics.composers.get(id) {
                    let rows = c
                        .layers
                        .iter()
                        .enumerate()
                        .filter(|(_, (_, s))| s.is_some())
                        .map(|(i, (rev, _))| handle_row(index(id), i, *rev))
                        .collect::<Vec<_>>();
                    (if rows.is_empty() { 1 } else { c.allocator }, rows)
                } else {
                    (1, vec![])
                }
            };
            api.handles(e, vm, &Value::I32(allocator), &a[1], rows.into_iter())
        },
    );
    for op in [
        "GetLayerCount",
        "GetRejectedGeometryCount",
        "GetUseDelaunay",
        "SetUseDelaunay",
        "GetMaxPolygonVertices",
        "SetMaxPolygonVertices",
        "ClearLayers",
    ] {
        calls.bind(
            vm,
            e,
            &format!("PhysicsComposer_{op}_Injected"),
            if op.starts_with("Set") { 2 } else { 1 },
            move |e, vm, a| {
                let id = body_id(vm, &a[0])?;
                let mut g = store(e)?;
                let Some(c) = g.dynamics.composers.get(id) else {
                    e.warn("Invalid PhysicsComposer");
                    return Ok(op.starts_with("Get").then_some(Value::I32(0)));
                };
                match op {
                    "GetLayerCount" => Ok(Some(Value::I32((c.layers.len() - c.free.len()) as i32))),
                    "GetRejectedGeometryCount" => Ok(Some(Value::I32(c.rejected))),
                    "GetUseDelaunay" => Ok(boolean(c.delaunay)),
                    "GetMaxPolygonVertices" => Ok(Some(Value::I32(c.max as i32))),
                    "SetUseDelaunay" => {
                        c.delaunay = bool_arg(&a[1])?;
                        Ok(None)
                    }
                    "SetMaxPolygonVertices" => {
                        let n = a[1].as_i32()?;
                        if (3..=8).contains(&n) {
                            c.max = n as usize;
                        } else {
                            e.warn("Composer polygon limit outside 3..8");
                        }
                        Ok(None)
                    }
                    _ => {
                        c.clear();
                        Ok(None)
                    }
                }
            },
        );
    }
    output::install(vm, e, api, calls);
}
