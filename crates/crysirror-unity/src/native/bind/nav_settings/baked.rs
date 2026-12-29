// SPDX-License-Identifier: MPL-2.0
//! Runtime instances of serialized class 238 DNAV surfaces, including the
//! class 196 reference installed by streamed and ordinary scene loading.
use super::{NAV, data, on};
use crate::{
    managed::Fields,
    native::{
        Engine, R, Shared, anyhow_err,
        assets::Source,
        host,
        math::{f32_arg, put},
        world::Kind,
    },
    navmesh::{Surface, SurfaceHit},
};
use crysirror_dotnet::clr::{Runtime, Value};
use glam::{Quat, Vec3};
use std::{collections::BTreeMap, sync::Arc};

#[derive(Clone)]
struct Baked {
    has_height_adjustments: bool,
    surface: Arc<Surface>,
    agent: i32,
    position: Vec3,
    rotation: Quat,
}

impl Baked {
    fn read(f: &Fields, cached: Option<Arc<Surface>>) -> R<Self> {
        let position = f
            .components("m_Position")
            .filter(|v| v.len() == 3)
            .ok_or_else(|| host("NavMeshData.m_Position"))?;
        let rotation = f
            .components("m_Rotation")
            .filter(|v| v.len() == 4)
            .ok_or_else(|| host("NavMeshData.m_Rotation"))?;
        let agent = f
            .int("m_AgentTypeID")
            .ok_or_else(|| host("NavMeshData.m_AgentTypeID"))? as i32;
        Ok(Self {
            has_height_adjustments: ["m_HeightMeshes", "m_Heightmaps"]
                .iter()
                .any(|name| f.array(name).is_some_and(|a| !a.is_empty())),
            surface: match cached {
                Some(s) => s,
                None => Arc::new(Surface::decode(f).map_err(anyhow_err)?),
            },
            agent,
            position: Vec3::from_slice(&position),
            rotation: Quat::from_slice(&rotation),
        })
    }

    fn sample(&self, from: Vec3, radius: f32, areas: u32) -> Option<SurfaceHit> {
        let local = self.rotation.conjugate() * (from - self.position);
        let mut hit = self.surface.sample(local, radius, areas)?;
        hit.point = self.position + self.rotation * hit.point;
        Some(hit)
    }
}

struct Registered {
    baked: Baked,
    asset: i32,
    owner: i32,
}

#[derive(Default)]
pub(super) struct Instances {
    entries: BTreeMap<i32, Registered>,
    links: BTreeMap<i32, Link>,
    next_link: i32,
    scene_links: BTreeMap<i32, i32>,
    scenes: BTreeMap<i32, Option<Baked>>,
    next: i32,
    /// Surfaces built at run time, by NavMeshData asset.
    built: BTreeMap<i32, Arc<Surface>>,
}

/// A surface instance for low-level queries: stable key, surface, pose
/// and agent type. Scene surfaces have the top bit set.
pub(super) struct QuerySurface {
    pub key: u32,
    pub surface: Arc<Surface>,
    pub position: Vec3,
    pub rotation: Quat,
    pub agent: i32,
}

pub(super) fn query_surfaces(e: &Engine) -> R<Vec<QuerySurface>> {
    sync_scenes(e)?;
    let settings = data(e)?;
    let all = &settings.baked;
    let of = |key: u32, b: &Baked| QuerySurface { key, surface: b.surface.clone(), position: b.position, rotation: b.rotation, agent: b.agent };
    Ok(all
        .scenes
        .iter()
        .filter_map(|(&h, b)| b.as_ref().map(|b| of(h as u32 | 0x8000_0000, b)))
        .chain(all.entries.iter().map(|(&h, r)| of(h as u32, &r.baked)))
        .collect())
}

/// The pose stored on a NavMeshData asset.
pub(super) fn data_pose(e: &Engine, id: i32) -> R<(Vec3, Quat)> {
    let w = e.world()?;
    let Kind::Asset(asset) = &w.obj(id)?.kind else { return Err(host("expected NavMeshData asset")) };
    let f = asset.fields.as_ref().ok_or_else(|| host("unloaded NavMeshData fields"))?;
    let p = f.components("m_Position").filter(|v| v.len() == 3).ok_or_else(|| host("NavMeshData.m_Position"))?;
    let r = f.components("m_Rotation").filter(|v| v.len() == 4).ok_or_else(|| host("NavMeshData.m_Rotation"))?;
    Ok((Vec3::from_slice(&p), Quat::from_slice(&r)))
}

/// Make `surface` the data of asset `id`: its registered instances use it
/// from now on, and its source bounds and build settings are recorded.
pub(super) fn install_built(e: &Engine, id: i32, surface: Surface, center: Vec3, extents: Vec3, built: &crate::navmesh::build::Settings) -> R<()> {
    let surface = Arc::new(surface);
    {
        let mut w = e.world()?;
        if let Kind::Asset(a) = &mut w.obj_mut(id)?.kind
            && let Some(f) = a.fields.as_mut()
        {
            use crate::managed::{Fields, Value as Field};
            f.set("m_SourceBounds", Field::Struct(Fields(vec![
                ("m_Center".into(), Field::Floats(center.to_array().to_vec())),
                ("m_Extent".into(), Field::Floats(extents.to_array().to_vec())),
            ])));
            f.set("m_NavMeshBuildSettings", Field::Struct(Fields([
                ("agentRadius", built.radius),
                ("agentHeight", built.height),
                ("agentSlope", built.slope_degrees),
                ("agentClimb", built.climb),
                ("cellSize", built.cell),
                ("minRegionArea", built.min_region_area),
            ].map(|(name, v)| (name.into(), Field::Float(f64::from(v)))).to_vec())));
        }
    }
    let mut settings = data(e)?;
    for entry in settings.baked.entries.values_mut().filter(|r| r.asset == id) {
        entry.baked.surface = surface.clone();
    }
    settings.baked.built.insert(id, surface);
    Ok(())
}

fn register(e: &Engine, asset: &Value, transform: Option<(Vec3, Quat)>) -> R<i32> {
    let id = e.world()?.id(asset)?;
    let existing = {
        let d = data(e)?;
        d.baked.built.get(&id).cloned().or_else(|| d.baked.entries.values().find(|entry| entry.asset == id).map(|entry| entry.baked.surface.clone()))
    };
    let w = e.world()?;
    let o = w.obj(id)?;
    let Kind::Asset(asset) = &o.kind else {
        return Err(host("expected NavMeshData asset"));
    };
    let f = asset
        .fields
        .as_ref()
        .ok_or_else(|| host("unloaded NavMeshData fields"))?;
    let mut baked = Baked::read(f, existing)?;
    drop(w);
    // UnityPlayer 2019.4.9, RVAs 0x9fab60 / 0x9fac30: both overloads
    // call 0x9fad00; the explicit variant passes its own pose directly.
    if let Some((p, r)) = transform {
        baked.position = p;
        baked.rotation = r;
    }
    let mut settings = data(e)?;
    let instances = &mut settings.baked;
    instances.next = instances
        .next
        .checked_add(1)
        .ok_or_else(|| host("NavMeshData handle space exhausted"))?;
    let handle = instances.next;
    instances.entries.insert(
        handle,
        Registered {
            baked,
            asset: id,
            owner: 0,
        },
    );
    Ok(handle)
}

// Scene handles remain distinct when a scene is loaded additively twice.
// The first query after a scene change resolves its single settings PPtr.
fn sync_scenes(e: &Engine) -> R<()> {
    let scenes: Vec<_> = e
        .world()?
        .scenes
        .iter()
        .filter(|s| s.loaded)
        .filter_map(|s| Some((s.handle, s.source_file?)))
        .collect();
    data(e)?
        .baked
        .scenes
        .retain(|handle, _| scenes.iter().any(|(h, _)| h == handle));
    for (handle, file) in scenes {
        if data(e)?.baked.scenes.contains_key(&handle) {
            continue;
        }
        let mut files = e.files()?;
        let info = files.files[file]
            .file
            .objects
            .iter()
            .find(|o| o.class_id == 196);
        let mut baked = None;
        if let Some(info) = info {
            let bytes = files.files[file].file.bytes(info).map_err(anyhow_err)?;
            if !matches!(bytes.len(), 8 | 12) {
                return Err(host("unsupported NavMeshSettings PPtr layout"));
            }
            let file_id = i32::from_le_bytes(bytes[0..4].try_into().unwrap());
            let path_id = if bytes.len() == 8 {i64::from(i32::from_le_bytes(bytes[4..8].try_into().unwrap()))}
                else {i64::from_le_bytes(bytes[4..12].try_into().unwrap())};
            if path_id != 0 {
                let file = files
                    .resolve(file, file_id)
                    .map_err(anyhow_err)?
                    .ok_or_else(|| host("missing scene NavMeshData dependency"))?;
                let f = files.decode(Source { file, path_id }).map_err(anyhow_err)?;
                baked = Some(Baked::read(&f, None)?);
            }
        }
        drop(files);
        data(e)?.baked.scenes.insert(handle, baked);
    }
    Ok(())
}

pub(super) fn placement(
    e: &Engine,
    from: Vec3,
    radius: f32,
    agent: Option<i32>,
    areas: u32,
) -> R<Option<(SurfaceHit, i32)>> {
    sync_scenes(e)?;
    let settings = data(e)?;
    let all = &settings.baked;
    let result = all
        .scenes
        .values()
        .flatten()
        .map(|b| (b, 0))
        .chain(all.entries.values().map(|r| (&r.baked, r.owner)))
        .filter(|(b, _)| agent.is_none_or(|id| id == -1 || id == b.agent))
        .filter_map(|(b, owner)| {
            Some((
                b.sample(from, radius, areas)?,
                owner,
                b.has_height_adjustments,
            ))
        })
        .min_by(|(a, _, _), (b, _, _)| a.priority(b, from));
    match result {
        Some((_, _, true)) => Err(host(
            "NavMesh.SamplePosition: separate terrain or height mesh adjustment is unsupported",
        )),
        Some((hit, owner, false)) => Ok(Some((hit, owner))),
        None => Ok(None),
    }
}

/// A surface corridor followed by a runtime link is one edge in this search.
pub(super) fn plan(
    e: &Engine,
    from: Vec3,
    to: Vec3,
    agent: Option<i32>,
    areas: u32,
    snap: f32,
    costs: &[f32; 32],
) -> R<Option<PlannedPath>> {
    sync_scenes(e)?;
    let settings = data(e)?;
    let world = &settings.baked;
    let type_matches = |id| agent.is_none_or(|wanted| wanted == -1 || wanted == id);
    let surfaces: Vec<_> = world
        .scenes
        .values()
        .flatten()
        .chain(world.entries.values().map(|r| &r.baked))
        .filter(|s| type_matches(s.agent))
        .collect();
    let walk = |a, b, radius| surface_route(&surfaces, a, b, areas, radius, costs);
    let mut crossings = Vec::new();
    for (&handle, link) in world
        .links
        .iter()
        .filter(|(_, l)| l.active && type_matches(l.agent) && areas & (1 << l.area) != 0)
    {
        let price = if link.cost > 0.0 {
            link.cost
        } else {
            costs[link.area as usize]
        };
        let cost = link.start.distance(link.end) * price;
        let radius = snap.max(link.width * 0.5);
        crossings.push((link.start, link.end, cost, radius, handle));
        if link.bidirectional {
            crossings.push((link.end, link.start, cost, radius, handle));
        }
    }
    if crossings.is_empty() {
        return Ok(walk(from, to, snap).map(|route| PlannedPath {
            corners: route.corners,
            complete: route.complete,
            crossings: vec![],
        }));
    }

    // Node 0 is the start. Every other node is the exit of a directed link.
    // Keep the best incoming segment so a multi-link path can be reconstructed.
    let count = crossings.len() + 1;
    let mut distances = vec![f32::INFINITY; count];
    let mut visited = vec![false; count];
    let mut parents: Vec<Option<(usize, Vec<Vec3>)>> = vec![None; count];
    let mut best: Option<(usize, Route)> = None;
    distances[0] = 0.;
    while let Some(node) = (0..count)
        .filter(|&n| !visited[n] && distances[n].is_finite())
        .min_by(|&a, &b| distances[a].total_cmp(&distances[b]))
    {
        visited[node] = true;
        let distance = distances[node];
        if best
            .as_ref()
            .is_some_and(|(_, r)| r.complete && r.cost <= distance)
        {
            break;
        }
        let (at, radius) = if node == 0 {
            (from, snap)
        } else {
            let (_, exit, _, radius, _) = crossings[node - 1];
            (exit, radius)
        };
        if let Some(mut tail) = walk(at, to, radius) {
            tail.cost += distance;
            if best.as_ref().is_none_or(|(_, old)| tail.precedes(old, to)) {
                best = Some((node, tail));
            }
        }
        for (i, &(entry, _, price, width, _)) in crossings.iter().enumerate() {
            let next = i + 1;
            if visited[next] || distance + price >= distances[next] {
                continue;
            }
            if let Some(approach) = walk(at, entry, radius.max(width))
                && approach.complete
            {
                let total = distance + approach.cost + price;
                if total < distances[next] {
                    distances[next] = total;
                    parents[next] = Some((node, approach.corners));
                }
            }
        }
    }
    let Some((mut node, tail)) = best else {
        return Ok(None);
    };
    let mut segments = Vec::new();
    while let Some((previous, segment)) = parents[node].take() {
        segments.push((segment, crossings[node - 1]));
        node = previous;
    }
    let mut path = PlannedPath {
        corners: Vec::new(),
        crossings: Vec::new(),
        complete: tail.complete,
    };
    for (segment, (start, end, _, _, handle)) in segments.into_iter().rev() {
        path.extend(segment);
        path.extend([start]);
        path.extend([end]);
        path.crossings.push(Crossing {
            handle,
            start,
            end,
            exit_corner: path.corners.len() - 1,
        });
    }
    path.extend(tail.corners);
    Ok(Some(path))
}

pub(super) struct PlannedPath {
    pub corners: Vec<Vec3>,
    pub complete: bool,
    pub crossings: Vec<Crossing>,
}

impl PlannedPath {
    fn extend(&mut self, segment: impl IntoIterator<Item=Vec3>) {
        for point in segment {
            if self.corners.last().is_none_or(|prev| prev.distance_squared(point) >= 1e-8) {
                self.corners.push(point);
            }
        }
    }
}

#[derive(Clone,Copy)]
pub(super) struct Crossing {
    pub handle:i32,
    pub start:Vec3,
    pub end:Vec3,
    pub exit_corner:usize,
}

pub(super) fn active_link_mask(e: &Engine, handle: i32) -> R<u32> {
    Ok(data(e)?.baked.links.get(&handle).filter(|l| l.active)
        .map_or(0, |l| 1u32.checked_shl(l.area).unwrap_or(0)))
}

pub(super) fn link_status(e: &Engine, handle: i32) -> R<Option<(bool, i32)>> {
    Ok(data(e)?
        .baked
        .links
        .get(&handle)
        .map(|link| (link.active, link.owner)))
}

pub(super) fn set_link_active(e: &Engine, handle: i32, active: bool) -> R<()> {
    let mut settings = data(e)?;
    if let Some(link) = settings.baked.links.get_mut(&handle) && link.active != active {
        link.active = active;
        settings.agent_runtime.invalidate(None);
    }
    Ok(())
}

struct Route {
    corners: Vec<Vec3>,
    complete: bool,
    cost: f32,
}

impl Route {
    fn precedes(&self, other: &Self, target: Vec3) -> bool {
        if self.complete != other.complete { return self.complete; }
        if !self.complete {
            let gap = |r: &Self| r.corners.last().map_or(f32::INFINITY, |p| p.distance_squared(target));
            let order = gap(self).total_cmp(&gap(other));
            if !order.is_eq() { return order.is_lt(); }
        }
        self.cost < other.cost
    }
}

fn surface_route(
    surfaces: &[&Baked],
    from: Vec3,
    to: Vec3,
    areas: u32,
    snap: f32,
    costs: &[f32; 32],
) -> Option<Route> {
    let mut best = None;
    for surface in surfaces {
        let inverse = surface.rotation.conjugate();
        let Some((corners, complete, cost)) = surface.surface.weighted_corners(
            inverse * (from - surface.position),
            inverse * (to - surface.position),
            snap,
            areas,
            costs,
        ) else {
            continue;
        };
        let corners = corners
            .into_iter()
            .map(|p| surface.position + surface.rotation * p)
            .collect();
        let route = Route {
            corners,
            complete,
            cost,
        };
        if best.as_ref().is_none_or(|old| route.precedes(old, to)) {
            best = Some(route);
        }
    }
    best
}

/// The closest surface point within `radius`, for agent placement.
pub(super) fn project(e: &Engine, at: Vec3, radius: f32, agent: Option<i32>, areas: u32) -> R<Option<Vec3>> {
    Ok(placement(e, at, radius, agent, areas)?.map(|(hit, _)| hit.point))
}

// In the early API the scene asks the manager to publish all authored
// OffMeshLink components. Keep their handles stable across repeated calls.
fn publish_scene_links(e: &Engine, vm: &mut Runtime) -> R<()> {
    use crate::native::bind::props;
    let ids = {
        let w = e.world()?;
        w.component_ids(191).iter().copied().filter(|&id| {
            w.obj(id).is_ok_and(|o| matches!(&o.kind, Kind::Component(c) if c.enabled && w.active_in_hierarchy(c.go)
                && w.go(c.go).is_ok_and(|go| go.scene != crate::native::loader::ASSET_SCENE)))
        }).collect::<Vec<_>>()
    };
    let mut found = Vec::new();
    for id in ids {
        let Some(a) = props::object_id(e, vm, id, "m_Start")? else {continue};
        let Some(b) = props::object_id(e, vm, id, "m_End")? else {continue};
        let (start, end) = {let w = e.world()?; (w.world_position(a)?, w.world_position(b)?)};
        let (f, _) = props::component_fields(e, id)?;
        let area = f.int("m_NavMeshLayer").or_else(|| f.int("m_Area")).unwrap_or(0);
        if !(0..32).contains(&area) {return Err(host("invalid OffMeshLink area"));}
        found.push((id, Link {
            active: f.bool("m_Activated").unwrap_or(true), area: area as u32,
            agent: f.int("m_AgentTypeID").unwrap_or(0) as i32,
            cost: f.float("m_CostOverride").unwrap_or(-1.) as f32,
            bidirectional: f.bool("m_BiDirectional").unwrap_or(true),
            start, end, width: 0., owner: id,
        }));
    }
    let mut settings = data(e)?;
    let inst = &mut settings.baked;
    let mut old = std::mem::take(&mut inst.scene_links);
    for (id, link) in found {
        let handle = match old.remove(&id) {
            Some(i) => i,
            None => {
                inst.next_link = inst.next_link.checked_add(1).ok_or_else(||host("NavMesh link handle space exhausted"))?;
                inst.next_link
            }
        };
        inst.scene_links.insert(id, handle);
        inst.links.insert(handle, link);
    }
    for handle in old.values() {inst.links.remove(handle);}
    settings.agent_runtime.invalidate(None);
    Ok(())
}

pub(super) fn install(vm: &mut Runtime, e: &Shared) {
    on(vm, e, NAV, &["AddOffMeshLinks"], 0, true, |e, vm, _| {
        publish_scene_links(e, vm)?;
        Ok(None)
    });
    on(vm, e, NAV, &["RestoreNavMesh"], 0, true, |e, _, _| {
        let old = std::mem::take(&mut data(e)?.baked.scenes);
        if let Err(err) = sync_scenes(e) {
            data(e)?.baked.scenes = old;
            return Err(err);
        }
        data(e)?.agent_runtime.invalidate(None);
        Ok(None)
    });
    on(
        vm,
        e,
        NAV,
        &["AddNavMeshDataInternal"],
        1,
        true,
        |e, _, a| Ok(Some(Value::I32(register(e, &a[0], None)?))),
    );
    on(
        vm,
        e,
        NAV,
        &[
            "AddNavMeshDataTransformedInternal_Injected",
            "INTERNAL_CALL_AddNavMeshDataTransformedInternal",
        ],
        3,
        true,
        |e, vm, a| {
            let p = e.layouts.vec3(vm, &a[1])?;
            let q = e.layouts.quat(vm, &a[2])?;
            Ok(Some(Value::I32(register(e, &a[0], Some((p, q)))?)))
        },
    );
    on(
        vm,
        e,
        NAV,
        &["RemoveNavMeshDataInternal"],
        1,
        true,
        |e, _, a| {
            data(e)?.baked.entries.remove(&a[0].as_i32()?);
            Ok(None)
        },
    );
    on(
        vm,
        e,
        NAV,
        &["IsValidNavMeshDataHandle"],
        1,
        true,
        |e, _, a| {
            Ok(Some(Value::I32(i32::from(
                data(e)?.baked.entries.contains_key(&a[0].as_i32()?),
            ))))
        },
    );
    on(vm, e, NAV, &["InternalSetOwner"], 2, true, |e, _, a| {
        let mut s = data(e)?;
        let entry = s.baked.entries.get_mut(&a[0].as_i32()?);
        if let Some(entry) = entry {
            entry.owner = a[1].as_i32()?;
            return Ok(Some(Value::I32(1)));
        }
        Ok(Some(Value::I32(0)))
    });
    on(vm, e, NAV, &["InternalGetOwner"], 1, true, |e, _, a| {
        let id = data(e)?
            .baked
            .entries
            .get(&a[0].as_i32()?)
            .map(|entry| entry.owner);
        Ok(Some(e.world()?.wrapper_opt(id)))
    });
    for (filter, names) in [
        (
            false,
            ["SamplePosition_Injected", "INTERNAL_CALL_SamplePosition"],
        ),
        (
            true,
            [
                "SamplePositionFilter_Injected",
                "INTERNAL_CALL_SamplePositionFilter",
            ],
        ),
    ] {
        on(
            vm,
            e,
            NAV,
            &names,
            if filter { 5 } else { 4 },
            true,
            move |e, vm, a| {
                let origin = e.layouts.vec3(vm, &a[0])?;
                let agent = if filter { Some(a[3].as_i32()?) } else { None };
                let hit = placement(
                    e,
                    origin,
                    f32_arg(&a[2])?,
                    agent,
                    a[3 + usize::from(filter)].as_i32()? as u32,
                )?.map(|(hit, _)| (hit.point, hit.mask));
                let layout = e.layouts.get(vm, "UnityEngine.AI.NavMeshHit")?;
                let Value::Struct(mut result) = vm.default_value(&layout.ty)? else {
                    return Err(host("expected NavMeshHit"));
                };
                let position = hit.map_or(Vec3::splat(f32::INFINITY), |h| h.0);
                let point = e.layouts.new_vec3(vm, position)?;
                for field in layout.fields {
                    let value = match vm
                        .assembly(field.assembly)?
                        .field(field.token)?
                        .name
                        .as_str()
                    {
                        "m_Position" => point.clone(),
                        "m_Distance" => {
                            Value::F32(hit.map_or(f32::INFINITY, |h| origin.distance(h.0)))
                        }
                        "m_Mask" => Value::I32(hit.map_or(0, |h| h.1) as i32),
                        "m_Hit" => Value::I32(i32::from(hit.is_some())),
                        "m_Normal" => continue,
                        name => return Err(host(format!("unknown NavMeshHit field {name}"))),
                    };
                    result.fields.insert(field, value);
                }
                put(vm, &a[1], Value::Struct(result))?;
                Ok(Some(Value::I32(i32::from(hit.is_some()))))
            },
        );
    }
    // ---- triangulation and edges over every registered surface ----
    fn triangulation(e: &Engine) -> R<(Vec<Vec3>, Vec<u32>, Vec<i32>)> {
        sync_scenes(e)?;
        let settings = data(e)?;
        let all = &settings.baked;
        let (mut v, mut i, mut a) = (Vec::new(), Vec::new(), Vec::new());
        for b in all.scenes.values().flatten().chain(all.entries.values().map(|r| &r.baked)) {
            let (bv, bi, ba) = b.surface.triangulation();
            let base = v.len() as u32;
            v.extend(bv.into_iter().map(|p| b.position + b.rotation * p));
            i.extend(bi.into_iter().map(|x| x + base));
            a.extend(ba);
        }
        Ok((v, i, a))
    }
    fn triangulation_value(e: &Engine, vm: &mut Runtime) -> R<Value> {
        let (v, i, a) = triangulation(e)?;
        let layout = e.layouts.get(vm, "UnityEngine.AI.NavMeshTriangulation")?;
        let Value::Struct(mut s) = vm.default_value(&layout.ty)? else { return Err(host("NavMeshTriangulation layout")) };
        let v3 = e.managed_type(vm, "UnityEngine.Vector3")?;
        let mut verts = Vec::with_capacity(v.len());
        for p in v {
            verts.push(e.layouts.new_vec3(vm, p)?);
        }
        let int = vm.builtin("System.Int32");
        let verts = Value::Object(vm.new_array(v3, verts)?);
        let indices = Value::Object(vm.new_array(int.clone(), i.into_iter().map(|x| Value::I32(x as i32)).collect())?);
        let areas = Value::Object(vm.new_array(int, a.into_iter().map(Value::I32).collect())?);
        for f in layout.fields {
            let v = match vm.assembly(f.assembly)?.field(f.token)?.name.as_str() {
                "vertices" => verts.clone(),
                "indices" => indices.clone(),
                "areas" | "layers" => areas.clone(),
                _ => continue,
            };
            s.fields.insert(f, v);
        }
        Ok(Value::Struct(s))
    }
    on(vm, e, NAV, &["CalculateTriangulation_Injected"], 1, true, |e, vm, a| {
        let v = triangulation_value(e, vm)?;
        put(vm, &a[0], v)?;
        Ok(None)
    });
    on(vm, e, NAV, &["Triangulate"], 2, true, |e, vm, a| {
        let v = triangulation_value(e, vm)?;
        let vertices = super::super::extras::get_field(vm, &v, "vertices")?;
        let indices = super::super::extras::get_field(vm, &v, "indices")?;
        put(vm, &a[0], vertices)?;
        put(vm, &a[1], indices)?;
        Ok(None)
    });
    on(vm, e, NAV, &["TriangulateInternal"], 0, true, |e, vm, _| {
        let v = triangulation_value(e, vm)?;
        let ty = e.managed_type(vm, "UnityEngine.AI.NavMeshTriangulation")?;
        Ok(Some(vm.box_value(v, &ty)?))
    });
    for (name, filter) in [
        ("FindClosestEdge_Injected", false), ("INTERNAL_CALL_FindClosestEdge", false),
        ("FindClosestEdgeFilter_Injected", true), ("INTERNAL_CALL_FindClosestEdgeFilter", true),
    ] {
        on(vm, e, NAV, &[name], 3 + usize::from(filter), true, move |e, vm, a| {
            let at = e.layouts.vec3(vm, &a[0])?;
            let agent = if filter { Some(a[2].as_i32()?) } else { None };
            let areas = a[2 + usize::from(filter)].as_i32()? as u32;
            let (hit, found) = closest_edge_hit(e, vm, at, agent, areas)?;
            put(vm, &a[1], hit)?;
            Ok(Some(Value::I32(i32::from(found))))
        });
    }
    // Runtime links belong to the navigation world that registered them.
    on(vm, e, NAV, &["INTERNAL_CALL_AddLinkInternal", "AddLinkInternal_Injected"], 3, true, |e, vm, a| {
        let p = e.layouts.vec3(vm, &a[1])?;
        let q = e.layouts.quat(vm, &a[2])?;
        let link = crate::native::math::deref(vm, &a[0])?;
        let read = |vm: &mut Runtime, name: &str| super::super::physics::member(vm, &link, name);
        let (start, end) = (read(vm, "m_StartPosition")?, read(vm, "m_EndPosition")?);
        let (start, end) = (e.layouts.vec3(vm, &start)?, e.layouts.vec3(vm, &end)?);
        let width = f32_arg(&read(vm, "m_Width")?)?;
        let area = read(vm, "m_Area")?.as_i32()?;
        if !(0..32).contains(&area) {
            return Err(host(format!("invalid NavMesh link area {area}")));
        }
        let link = Link {
            active: true,
            start: p + q * start, end: p + q * end, width, owner: 0,
            cost: f32_arg(&read(vm, "m_CostModifier")?)?,
            bidirectional: read(vm, "m_Bidirectional")?.as_i32()? != 0,
            agent: read(vm, "m_AgentTypeID")?.as_i32()?,
            area: area as u32,
        };
        let mut settings = data(e)?;
        let instances = &mut settings.baked;
        let handle = instances.next_link.checked_add(1).ok_or_else(|| host("NavMesh link handle space exhausted"))?;
        instances.next_link = handle;
        instances.links.insert(handle, link);
        settings.agent_runtime.invalidate(None);
        Ok(Some(Value::I32(handle)))
    });
    on(vm, e, NAV, &["RemoveLinkInternal"], 1, true, |e, _, a| {
        let mut settings = data(e)?;
        if settings.baked.links.remove(&a[0].as_i32()?).is_some() {
            settings.agent_runtime.invalidate(None);
        }
        Ok(None)
    });
    on(vm, e, NAV, &["IsValidLinkHandle"], 1, true, |e, _, a| {
        Ok(Some(Value::I32(i32::from(data(e)?.baked.links.contains_key(&a[0].as_i32()?)))))
    });
    // From 2023 links are switched and queried through their handle. No
    // agent reserves a link, so none is occupied.
    on(vm, e, NAV, &["SetOffMeshConnectionActive"], 2, true, |e, _, a| {
        let active = crate::native::math::bool_arg(&a[1])?;
        let mut settings = data(e)?;
        let changed = settings.baked.links.get_mut(&a[0].as_i32()?).is_some_and(|l| std::mem::replace(&mut l.active, active) != active);
        if changed {
            settings.agent_runtime.invalidate(None);
        }
        Ok(None)
    });
    on(vm, e, NAV, &["IsOffMeshConnectionActive"], 1, true, |e, _, a| {
        Ok(Some(Value::I32(i32::from(data(e)?.baked.links.get(&a[0].as_i32()?).is_some_and(|l| l.active)))))
    });
    on(vm, e, NAV, &["IsOffMeshConnectionOccupied"], 1, true, |_, _, _| Ok(Some(Value::I32(0))));
    on(vm, e, NAV, &["InternalSetLinkOwner"], 2, true, |e, _, a| {
        let mut settings = data(e)?;
        let Some(link) = settings.baked.links.get_mut(&a[0].as_i32()?) else { return Ok(Some(Value::I32(0))) };
        link.owner = a[1].as_i32()?;
        Ok(Some(Value::I32(1)))
    });
    on(vm, e, NAV, &["InternalGetLinkOwner"], 1, true, |e, _, a| {
        let owner = data(e)?.baked.links.get(&a[0].as_i32()?).map(|l| l.owner);
        Ok(Some(e.world()?.wrapper_opt(owner)))
    });
    on(vm, e, NAV, &["RemoveAllNavMeshData"], 0, true, |e, _, _| {
        // Keep the scene handles so lazy discovery cannot resurrect removed surfaces.
        // A new scene handle still gets its normal load-time NavMesh.
        sync_scenes(e)?;
        let mut settings = data(e)?;
        let baked = &mut settings.baked;
        baked.entries.clear();
        baked.links.clear();
        baked.scene_links.clear();
        for scene in baked.scenes.values_mut() {
            *scene = None;
        }
        Ok(None)
    });
    // 2017 calls this on the markup struct; 2018 and 2019 use a static icall.
    for is_static in [true, false] {
        on(vm, e, "UnityEngine.AI.NavMeshBuildMarkup", &["InternalGetRootGO"], 1, is_static, move |e, vm, a| {
            let id = a[usize::from(!is_static)].as_i32()?;
            let transform = e.managed_type(vm, "UnityEngine.Transform")?;
            let world = e.world()?;
            let Some(object) = world.objects.get(&id) else { return Ok(Some(Value::Null)) };
            Ok(Some(if vm.type_assignable(&object.ty, &transform)? { world.wrapper(id)? } else { Value::Null }))
        });
    }
    for ty in ["UnityEngine.AI.NavMeshBuildSource"] {
        for is_static in [true, false] {
            on(vm, e, ty, &["InternalGetComponent", "InternalGetObject"], 1, is_static, move |e, _, a| {
                let id = a[usize::from(!is_static)].as_i32()?;
                let w = e.world()?;
                Ok(Some(w.wrapper_opt(w.objects.contains_key(&id).then_some(id))))
            });
        }
    }
    for is_static in [true, false] {
        on(vm, e, "UnityEngine.AI.OffMeshLinkData", &["GetOffMeshLinkInternal", "GetLinkOwnerInternal"], 1, is_static, move |e, _, a| {
            let id = a[usize::from(!is_static)].as_i32()?;
            let w = e.world()?;
            Ok(Some(w.wrapper_opt(w.objects.contains_key(&id).then_some(id))))
        });
    }
    // Link endpoints are read from the transforms when queried.
    on(vm, e, "UnityEngine.AI.OffMeshLink", &["UpdatePositions"], 0, false, |_, _, _| Ok(None));
}

#[derive(Clone, Copy)]
struct Link {
    active: bool,
    area: u32,
    agent: i32,
    cost: f32,
    bidirectional: bool,
    start: Vec3,
    end: Vec3,
    width: f32,
    owner: i32,
}

/// NavMeshHit of the closest boundary edge to `at` (of `agent` when given).
pub(super) fn closest_edge_hit(e: &Engine, vm: &mut Runtime, at: Vec3, agent: Option<i32>, areas: u32) -> R<(Value, bool)> {
    sync_scenes(e)?;
    let found = {
        let settings = data(e)?;
        let all = &settings.baked;
        all.scenes.values().flatten().chain(all.entries.values().map(|r| &r.baked))
            .filter(|b| agent.is_none_or(|t| b.agent == t))
            .filter_map(|b| {
                let inv = b.rotation.conjugate();
                let (o, q, n, m) = b.surface.closest_edge(inv * (at - b.position), areas)?;
                Some((b.position + b.rotation * o, b.position + b.rotation * q, b.rotation * n, m))
            })
            .min_by(|x, y| x.0.distance_squared(at).total_cmp(&y.0.distance_squared(at)))
    };
    let layout = e.layouts.get(vm, "UnityEngine.AI.NavMeshHit")?;
    let Value::Struct(mut result) = vm.default_value(&layout.ty)? else { return Err(host("expected NavMeshHit")) };
    let (pos, normal, dist, mask) = match found {
        Some((o, q, n, m)) => (q, n, o.distance(q), m),
        None => (Vec3::splat(f32::INFINITY), Vec3::ZERO, f32::INFINITY, 0),
    };
    let (pv, nv) = (e.layouts.new_vec3(vm, pos)?, e.layouts.new_vec3(vm, normal)?);
    for field in layout.fields {
        let value = match vm.assembly(field.assembly)?.field(field.token)?.name.as_str() {
            "m_Position" => pv.clone(),
            "m_Normal" => nv.clone(),
            "m_Distance" => Value::F32(dist),
            "m_Mask" => Value::I32(mask as i32),
            "m_Hit" => Value::I32(i32::from(found.is_some())),
            _ => continue,
        };
        result.fields.insert(field, value);
    }
    Ok((Value::Struct(result), found.is_some()))
}

#[test]
#[ignore = "requires installed Mono UnityEngine AI modules"]
fn original_transformed_navigation_arrays() -> anyhow::Result<()> {
    use crate::{managed::Value as Field, native::{bind, session}};
    use std::{env, fs, path::PathBuf};
    let dir = PathBuf::from(env::var("UNITY_FRAMEWORK_DIR")?);
    let version = env::var("UNITY_FRAMEWORK_VERSION")?;
    let mut vm = Runtime::with_game_config(Default::default());
    for name in ["mscorlib", "netstandard", "UnityEngine.ScriptingModule", "UnityEngine.CoreModule"] {
        let file = dir.join(format!("{name}.dll"));
        if file.is_file() { vm.load_assembly(&fs::read(file)?)?; }
    }
    let ai = vm.load_assembly(&fs::read(dir.join("UnityEngine.AIModule.dll"))?)?;
    let e = session::empty_engine_for_target(&version,[800,600],Some(24));
    bind::install(&mut vm,&e);
    let call = vm.find_method(ai, NAV, "CalculateTriangulation", 0)?;
    let read = |vm: &mut Runtime| -> anyhow::Result<_> {
        let value = vm.invoke(call.clone(), &[])?.unwrap();
        let array = |name| {
            let v = bind::extras::get_field(vm,&value,name)?;
            vm.array_values(&v)
        };
        Ok((array("vertices")?, array("indices")?, array("areas")?))
    };
    assert_eq!(read(&mut vm)?, (vec![],vec![],vec![]));
    let surface = Surface::decode(&Fields(vec![("m_NavMeshTiles".into(),
        Field::Array(vec![crate::navmesh::tests::rectangle(0,0,0)])),
        ("m_NavMeshBuildSettings".into(), Field::Struct(Fields(vec![
            ("agentClimb".into(),Field::Float(0.3))
        ]))) ]))?;
    // Registered data exists independently of the loaded scene set.
    data(&e)?.baked.entries.insert(1, Registered { asset: 1, owner: 0, baked: Baked {
        surface: Arc::new(surface), has_height_adjustments:false, agent:0,
        position:Vec3::new(3.,4.,5.), rotation:Quat::IDENTITY,
    }});
    let (vertices, indices, areas) = read(&mut vm)?;
    assert_eq!(vertices.len(),4);
    for (key, n) in [("x",3.),("y",4.),("z",5.)] {
        assert_eq!(bind::extras::get_field(&vm, &vertices[0], key)?, Value::F32(n));
    }
    assert_eq!(indices, [0,1,2,0,2,3].map(Value::I32));
    // The rectangle has area mask 1, i.e. area index 0.
    assert_eq!(areas, [Value::I32(0),Value::I32(0)]);
    data(&e)?.baked.entries.remove(&1);
    assert_eq!(read(&mut vm)?, (vec![],vec![],vec![]));
    Ok(())
}
