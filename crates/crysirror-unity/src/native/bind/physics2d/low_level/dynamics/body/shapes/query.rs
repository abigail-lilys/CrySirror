// SPDX-License-Identifier: MPL-2.0
//! World queries share the live body poses and the convex sweep kernel with
//! PhysicsShape. The 6000.5 span ABI and the 6000.7 origin ABI are distinct.
use super::*;
use crate::native::bind::physics2d::geometry::Motion;

mod mover;
struct Filter {
    world: u32,
    categories: i64,
    hits: i64,
    ignore: i32,
    excluded: u64,
}
impl Filter {
    fn read(
        e: &Engine,
        vm: &mut Runtime,
        a: &[Value],
        index: usize,
        exclude: Option<usize>,
    ) -> R<Self> {
        let world = world_id(vm, &a[0])?;
        let excluded = match exclude {
            Some(i) => body_id(vm, &a[i])?,
            None => 0,
        };
        Self::from_value(e, vm, &a[index], world, excluded)
    }
    fn from_value(e: &Engine, vm: &Runtime, v: &Value, world: u32, excluded: u64) -> R<Self> {
        let mask = |key| member(vm, &member(vm, v, key)?, "bitMask")?.as_i64();
        let categories = mask("m_Categories")?;
        let hits = mask("m_HitCategories")?;
        let ignore = if e.since(6000, 5) {
            member(vm, v, "m_IgnoreFilter")?.as_i32()?
        } else {
            0
        };
        Ok(Self {
            world,
            categories,
            hits,
            ignore,
            excluded,
        })
    }
    fn candidates<'a>(
        &'a self,
        state: &'a State,
    ) -> impl Iterator<Item = (u64, Collider, Vec2, Vec2)> + 'a {
        state.shapes.objects.iter().filter_map(move |(&id, s)| {
            let body = state.bodies.get(&s.body)?;
            if !body.enabled || self.world != body.world || self.excluded == id {
                return None;
            }
            // BodyType starts with Dynamic, but IgnoreFilter starts with Static.
            let body_bit = 1 << (STATIC - body.kind);
            let shape_bit = [32, 64, 256, 128, 512][s.collider.kind() as usize];
            if self.ignore & (body_bit | shape_bit) != 0
                || !s
                    .def
                    .contact
                    .query_hit(self.categories, self.hits, self.ignore)
            {
                return None;
            }
            Some((id, s.collider, body.position, body.rot))
        })
    }
}

fn vector_arg(e: &Engine, vm: &mut Runtime, v: &Value) -> R<Vec2> {
    let value = deref(vm, v)?;
    let p = e.layouts.vec2(vm, &value)?;
    if !p.is_finite() {
        return Err(host("invalid world query vector"));
    }
    Ok(p)
}
#[derive(Clone, Copy)]
enum Input {
    Aabb,
    Point,
    Proxy,
    Attached,
    Geometry(i32),
}
enum Query {
    Bounds(Vec2, Vec2),
    Convex(Motion),
}
impl Input {
    fn parse(self, e: &Engine, vm: &mut Runtime, v: &Value, origin: Vec2) -> R<Query> {
        Ok(match self {
            Self::Aabb => {
                let lo = vector(e, vm, v, "m_LowerBound")?;
                let hi = vector(e, vm, v, "m_UpperBound")?;
                if !lo.is_finite() || !hi.is_finite() || lo.cmpgt(hi).any() {
                    return Err(host("invalid overlap AABB"));
                }
                Query::Bounds(lo, hi)
            }
            Self::Point => Query::Convex(Motion::point(vector_arg(e, vm, v)?)?),
            Self::Proxy | Self::Attached => {
                Query::Convex(Motion::proxy(e, vm, v, origin, Vec2::ZERO)?)
            }
            Self::Geometry(k) => Query::Convex(Collider::read(k, e, vm, v)?.query_geometry(origin)),
        })
    }
    fn read(
        self,
        api: Api,
        e: &Engine,
        vm: &mut Runtime,
        v: &Value,
        origin: Vec2,
    ) -> R<Vec<Query>> {
        if !e.since(6000, 5) || matches!(self, Self::Attached) {
            return Ok(vec![self.parse(e, vm, v, origin)?]);
        }
        let name = match self {
            Self::Aabb => api.name("PhysicsAABB"),
            Self::Point => "UnityEngine.Vector2".to_owned(),
            Self::Proxy => api.name("PhysicsShape+ShapeProxy"),
            Self::Geometry(k) => api.name(&format!("{}Geometry", GEOMETRIES[k as usize])),
            Self::Attached => unreachable!(),
        };
        let ty = e.managed_type(vm, &name)?;
        let stride = vm
            .unmanaged_size(&ty)?
            .filter(|n| (1..=1024).contains(n))
            .ok_or_else(|| host("invalid query element size"))?;
        let data = batch::records(vm, v, stride)?;
        data.chunks_exact(stride)
            .map(|row| {
                let item = vm.native_value_from_image(&ty, row)?;
                self.parse(e, vm, &item, origin)
            })
            .collect()
    }
}
impl Query {
    fn hits(&self, c: Collider, pos: Vec2, rot: Vec2) -> bool {
        match *self {
            Self::Bounds(lo, hi) => {
                let (a, b) = c.bounds(pos, rot);
                lo.cmple(b).all() && a.cmple(hi).all()
            }
            Self::Convex(m) => c.query_overlap(pos, rot, m),
        }
    }
}
fn bind_overlap(api: Api, vm: &mut Runtime, e: &Shared, label: &str, kind: Input) {
    let offset = e.since(6000, 7) && matches!(kind, Input::Proxy | Input::Geometry(_));
    let with_shape = matches!(kind, Input::Attached) || offset && matches!(kind, Input::Proxy);
    for test in [true, false] {
        let prefix = if test { "Test" } else { "" };
        let f = 2 + offset as usize;
        let n = f + 1 + with_shape as usize + if test { 0 } else { 2 };
        let name = format!("PhysicsWorld_{prefix}Overlap{label}_Injected");
        api.bind(vm, e, &name, n, move |e, vm, a| {
            // Before 6000.7 the overloaded Shape call placed its allocator before the ignored shape.
            let exclude = with_shape.then_some(f + if test || offset { 1 } else { 2 });
            let filter = Filter::read(e, vm, a, f, exclude)?;
            let origin = if offset {
                vector_arg(e, vm, &a[2])?
            } else {
                Vec2::ZERO
            };
            let inputs = kind.read(api, e, vm, &a[1], origin)?;
            let mut ids = Vec::new();
            {
                let mut g = store(e)?;
                let state = &mut g.dynamics;
                state.world(filter.world)?;
                // 1698c90 visits inputs in span order. Callback 14e0cd0
                // appends each hit, including a second hit on the same shape.
                for q in inputs {
                    for (id, c, p, r) in filter.candidates(state) {
                        if q.hits(c, p, r) {
                            if test {
                                return Ok(boolean(true));
                            }
                            if ids.len() >= crate::MAX_OBJECTS {
                                return Err(host("world query result limit"));
                            }
                            ids.push(id.to_le_bytes());
                        }
                    }
                }
            }
            if test {
                return Ok(boolean(false));
            }
            // WorldOverlapResult is a single PhysicsShape.
            let alloc = f + 1 + usize::from(with_shape && offset);
            api.handles(e, vm, &a[alloc], &a[n - 1], ids.into_iter())
        });
    }
}
fn bind_cast(api: Api, vm: &mut Runtime, e: &Shared, label: &str, ray: bool, shape: bool) {
    let offset = e.since(6000, 7) && !ray;
    let f = if ray { 2 } else { 3 + offset as usize };
    let n = f + 4 + shape as usize;
    api.bind(
        vm,
        e,
        &format!("PhysicsWorld_Cast{label}_Injected"),
        n,
        move |e, vm, a| {
            let filter =
                Filter::read(e, vm, a, f, shape.then_some(f + if offset { 2 } else { 3 }))?;
            let mode = a[f + 1].as_i32()?;
            if !(0..=2).contains(&mode) {
                return Err(host("invalid world cast mode"));
            }
            let motion = if ray {
                Motion::ray(e, vm, &a[1])?
            } else {
                let origin = if offset {
                    vector_arg(e, vm, &a[2])?
                } else {
                    Vec2::ZERO
                };
                let delta = vector_arg(e, vm, &a[f - 1])?;
                Motion::proxy(e, vm, &a[1], origin, delta)?
            };
            let mut hits: Vec<(u64, f32, Vec2, Vec2)> = Vec::new();
            {
                let mut g = store(e)?;
                let state = &mut g.dynamics;
                state.world(filter.world)?;
                for (id, c, p, r) in filter.candidates(state) {
                    if let Some((t, point, normal)) = c.world_cast(p, r, motion, ray) {
                        if mode == 0 && !hits.is_empty() {
                            if t >= hits[0].1 {
                                continue;
                            }
                            hits.clear();
                        }
                        hits.push((id, t, point, normal));
                    }
                }
            }
            if mode == 2 {
                hits.sort_by(|a, b| a.1.total_cmp(&b.1));
            }
            let alloc = f + 2 + offset as usize;
            events::write_records(
                api,
                e,
                vm,
                &a[alloc],
                &a[n - 1],
                hits,
                |(id, t, p, r), vm| {
                    let shape = events::shape(api, e, vm, id)?;
                    let point = e.layouts.new_vec2(vm, p)?;
                    let normal = e.layouts.new_vec2(vm, r)?;
                    named(
                        e,
                        vm,
                        &api.name("PhysicsQuery+WorldCastResult"),
                        &[
                            ("m_Shape", shape),
                            ("m_Point", point),
                            ("m_Normal", normal),
                            ("m_Fraction", Value::F32(t)),
                        ],
                    )
                },
            )
        },
    );
}
fn pose(e: &Engine, vm: &mut Runtime, v: &Value) -> R<(Vec2, Vec2)> {
    let p = vector(e, vm, v, "position")?;
    if !p.is_finite() {
        return Err(host("invalid query transform"));
    }
    let r = rotation(e, vm, &member(vm, v, "rotation")?)?;
    Ok((p, r))
}

fn bind_pair(api: Api, vm: &mut Runtime, e: &Shared, name: &str, pair: Option<(i32, i32)>) {
    api.bind(
        vm,
        e,
        &format!("PhysicsQuery_{name}_Injected"),
        5,
        move |e, vm, a| {
            let ta = pose(e, vm, &a[1])?;
            let tb = pose(e, vm, &a[3])?;
            let (ca, cb) = if let Some((i, j)) = pair {
                (
                    Collider::read(i, e, vm, &a[0])?,
                    Collider::read(j, e, vm, &a[2])?,
                )
            } else {
                let ka = body_id(vm, &a[0])?;
                let kb = body_id(vm, &a[2])?;
                let g = store(e)?;
                let shapes = &g.dynamics.shapes;
                (shapes.get(ka)?.collider, shapes.get(kb)?.collider)
            };
            let mut m = events::Manifold::default();
            if let Some(patch) = ca.query_pair(ta, &cb, tb) {
                m.normal = patch.normal;
                m.origin_a = ta.0;
                m.origin_b = tb.0;
                m.count = patch.count;
                for (p, hit) in m.points.iter_mut().zip(patch.points).take(patch.count) {
                    p.point = hit.point;
                    p.separation = hit.separation;
                    p.feature = hit.feature;
                }
            }
            let value = m.value(api, e, vm, true)?;
            put(vm, &a[4], value)?;
            Ok(None)
        },
    )
}

pub(super) fn install(vm: &mut Runtime, e: &Shared, api: Api) {
    api.bind(
        vm,
        e,
        "PhysicsQuery_ShapeTimeOfImpact_Injected",
        2,
        |e, vm, a| {
            crate::native::bind::physics2d::geometry::time_of_impact(e, vm, a)?;
            Ok(None)
        },
    );
    mover::install(vm, e, api);
    bind_pair(api, vm, e, "ShapeAndShape", None);
    for (i, left) in GEOMETRIES.into_iter().enumerate() {
        for (j, right) in GEOMETRIES[..4].iter().enumerate() {
            if j == 2 && matches!(i, 2 | 4) {
                continue;
            }
            bind_pair(
                api,
                vm,
                e,
                &format!("{left}And{right}"),
                Some((i as i32, j as i32)),
            );
        }
    }
    bind_overlap(api, vm, e, "AABB", Input::Aabb);
    bind_overlap(api, vm, e, "Point", Input::Point);
    bind_overlap(api, vm, e, "ShapeProxy", Input::Proxy);
    if !e.since(6000, 7) {
        bind_overlap(api, vm, e, "Shape", Input::Attached);
        bind_cast(api, vm, e, "ShapeProxy", false, false);
    }
    for (k, name) in GEOMETRIES.into_iter().enumerate() {
        bind_overlap(
            api,
            vm,
            e,
            &format!("{name}Geometry"),
            Input::Geometry(k as i32),
        );
    }
    bind_cast(api, vm, e, "Ray", true, false);
    bind_cast(api, vm, e, "Shape", false, true);
}
