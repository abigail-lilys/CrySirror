// SPDX-License-Identifier: MPL-2.0
//! `UnityEngine.Experimental.AI` NavMeshWorld and NavMeshQuery over the
//! baked surfaces. A `PolygonId` packs the surface instance key (high 32
//! bits; scene surfaces have the top bit) and the polygon index + 1. Path
//! searches complete in `BeginFindPath` (A* over the polygon graph with the
//! area costs); `UpdateFindPath` reports success and `GetPathResult` copies
//! the polygon corridor. Locations walk the surface in XZ (Detour-style
//! raycast through shared edges). Off-mesh links are not polygons here.
use super::{baked, on};
use crate::native::{
    Engine, R, Shared, host,
    bind::extras::get_field,
    math::{boolean, put},
};
use crysirror_dotnet::clr::{Runtime, Value};
use glam::{Mat4, Vec3};
use std::collections::HashMap;
use std::sync::Mutex;

const Q: &str = "UnityEngine.Experimental.AI.NavMeshQuery";
const W: &str = "UnityEngine.Experimental.AI.NavMeshWorld";
const FAILURE: i32 = 1 << 31;
const SUCCESS: i32 = 1 << 30;
const IN_PROGRESS: i32 = 1 << 29;
const INVALID_PARAM: i32 = 8;
const BUFFER_TOO_SMALL: i32 = 16;
const PARTIAL: i32 = 64;

#[derive(Default)]
struct Query {
    path: Vec<u64>,
    status: i32,
}

static QUERIES: Mutex<Option<(isize, HashMap<isize, Query>)>> = Mutex::new(None);

fn queries<T>(f: impl FnOnce(&mut isize, &mut HashMap<isize, Query>) -> T) -> R<T> {
    let mut g = QUERIES.lock().map_err(|_| host("NavMeshQuery lock"))?;
    let (next, map) = g.get_or_insert_with(|| (0x4e51_0000, HashMap::new()));
    Ok(f(next, map))
}

fn poly_id(key: u32, index: usize) -> u64 {
    (u64::from(key) << 32) | (index as u64 + 1)
}

/// Surface and polygon of a PolygonId.
fn resolve(surfaces: &[baked::QuerySurface], id: u64) -> Option<(&baked::QuerySurface, usize)> {
    let (key, index) = ((id >> 32) as u32, (id & 0xffff_ffff) as usize);
    let s = surfaces.iter().find(|s| s.key == key)?;
    let i = index.checked_sub(1)?;
    (i < s.surface.polygon_count()).then_some((s, i))
}

fn to_local(s: &baked::QuerySurface, p: Vec3) -> Vec3 {
    s.rotation.conjugate() * (p - s.position)
}

fn to_world(s: &baked::QuerySurface, p: Vec3) -> Vec3 {
    s.position + s.rotation * p
}

fn polygon_arg(vm: &mut Runtime, v: &Value) -> R<u64> {
    let p = crate::native::math::deref(vm, v)?;
    Ok(get_field(vm, &p, "polyRef")?.as_i64()? as u64)
}

fn location_arg(e: &Engine, vm: &mut Runtime, v: &Value) -> R<(u64, Vec3)> {
    let l = crate::native::math::deref(vm, v)?;
    let poly = get_field(vm, &l, "<polygon>k__BackingField")?;
    let id = get_field(vm, &poly, "polyRef")?.as_i64()? as u64;
    let pos = get_field(vm, &l, "<position>k__BackingField")?;
    Ok((id, e.layouts.vec3(vm, &pos)?))
}

fn polygon_value(e: &Engine, vm: &mut Runtime, id: u64) -> R<Value> {
    super::super::text::make_struct(e, vm, "UnityEngine.Experimental.AI.PolygonId", &[("polyRef", Value::I64(id as i64))])
}

fn location_value(e: &Engine, vm: &mut Runtime, id: u64, p: Vec3) -> R<Value> {
    let poly = polygon_value(e, vm, id)?;
    let pos = e.layouts.new_vec3(vm, p)?;
    super::super::text::make_struct(e, vm, "UnityEngine.Experimental.AI.NavMeshLocation", &[("<polygon>k__BackingField", poly), ("<position>k__BackingField", pos)])
}

/// The 32 area costs at `ptr` (all 1 when null).
fn costs(vm: &mut Runtime, ptr: &Value) -> R<[f32; 32]> {
    let p = ptr.as_native_int().unwrap_or(0);
    let mut out = [1.0f32; 32];
    if p != 0 {
        let raw = vm.read_native(p as usize, 128)?;
        for (i, c) in raw.chunks_exact(4).enumerate() {
            out[i] = f32::from_le_bytes([c[0], c[1], c[2], c[3]]).max(1.0);
        }
    }
    Ok(out)
}

fn layout_size(e: &Engine, vm: &mut Runtime, name: &str) -> R<usize> {
    let ty = e.managed_type(vm, name)?;
    vm.unmanaged_size(&ty)?.ok_or_else(|| host(format!("{name} size")))
}

/// Move a location towards `target` along the surface.
fn move_location(surfaces: &[baked::QuerySurface], id: u64, from: Vec3, target: Vec3, areas: u32) -> (u64, Vec3) {
    let Some((s, i)) = resolve(surfaces, id) else { return (0, from) };
    let (visited, end, _) = s.surface.walk(i, to_local(s, from), to_local(s, target), areas, 256);
    let last = *visited.last().unwrap_or(&i);
    (poly_id(s.key, last), to_world(s, end))
}

pub(super) fn install(vm: &mut Runtime, e: &Shared) {
    on(vm, e, W, &["GetDefaultWorld_Injected", "GetDefaultWorldExp_Injected"], 1, true, |e, vm, a| {
        let v = super::super::text::make_struct(e, vm, W, &[("world", Value::NativeInt(0x4e57_0001))])?;
        put(vm, &a[0], v)?;
        Ok(None)
    });
    // Queries run synchronously: dependencies have nothing to wait for.
    on(vm, e, W, &["AddDependencyInternal_Injected", "AddDependencyInternalExp_Injected"], 2, true, |_, _, _| Ok(None));

    // 6000.5 appends `Exp` to every call of the experimental query.
    on(vm, e, Q, &["Create_Injected", "CreateExp_Injected"], 2, true, |_, _, _| {
        let h = queries(|next, map| {
            *next += 16;
            map.insert(*next, Query::default());
            *next
        })?;
        Ok(Some(Value::NativeInt(h)))
    });
    on(vm, e, Q, &["Destroy", "DestroyExp"], 1, true, |_, _, a| {
        let h = a[0].as_native_int()?;
        queries(|_, map| map.remove(&h))?;
        Ok(None)
    });
    on(vm, e, Q, &["BeginFindPath_Injected", "BeginFindPathExp_Injected"], 5, true, |e, vm, a| {
        let h = a[0].as_native_int()?;
        let (start, from) = location_arg(e, vm, &a[1])?;
        let (end, to) = location_arg(e, vm, &a[2])?;
        let areas = a[3].as_i32()? as u32;
        let costs = costs(vm, &a[4])?;
        let surfaces = baked::query_surfaces(e)?;
        let status = match (resolve(&surfaces, start), resolve(&surfaces, end)) {
            (Some((s, i)), Some((s2, j))) if s.key == s2.key => {
                let (path, complete) = s.surface.corridor(i, to_local(s, from), j, to_local(s, to), areas, &costs);
                let path: Vec<u64> = path.into_iter().map(|p| poly_id(s.key, p)).collect();
                let status = SUCCESS | if complete { 0 } else { PARTIAL };
                queries(|_, map| map.insert(h, Query { path, status }))?;
                IN_PROGRESS
            }
            _ => {
                queries(|_, map| map.insert(h, Query { path: Vec::new(), status: FAILURE | INVALID_PARAM }))?;
                FAILURE | INVALID_PARAM
            }
        };
        Ok(Some(Value::I32(status)))
    });
    on(vm, e, Q, &["UpdateFindPath", "UpdateFindPathExp"], 3, true, |_, vm, a| {
        let h = a[0].as_native_int()?;
        let (status, n) = queries(|_, map| map.get(&h).map_or((FAILURE | INVALID_PARAM, 0), |q| (q.status, q.path.len())))?;
        put(vm, &a[2], Value::I32(n as i32))?;
        Ok(Some(Value::I32(status)))
    });
    on(vm, e, Q, &["EndFindPath", "EndFindPathExp"], 2, true, |_, vm, a| {
        let h = a[0].as_native_int()?;
        let (status, n) = queries(|_, map| map.get(&h).map_or((FAILURE | INVALID_PARAM, 0), |q| (q.status, q.path.len())))?;
        put(vm, &a[1], Value::I32(n as i32))?;
        Ok(Some(Value::I32(status)))
    });
    on(vm, e, Q, &["GetPathResult", "GetPathResultExp"], 3, true, |_, vm, a| {
        let h = a[0].as_native_int()?;
        let (ptr, max) = (a[1].as_native_int()? as usize, a[2].as_i32()?.max(0) as usize);
        let path = queries(|_, map| map.get(&h).map(|q| q.path.clone()).unwrap_or_default())?;
        let n = path.len().min(max);
        let bytes: Vec<u8> = path[..n].iter().flat_map(|p| p.to_le_bytes()).collect();
        vm.write_native(ptr, &bytes)?;
        Ok(Some(Value::I32(n as i32)))
    });
    on(vm, e, Q, &["IsValidPolygon_Injected", "IsValidPolygonExp_Injected"], 2, true, |e, vm, a| {
        let id = polygon_arg(vm, &a[1])?;
        Ok(boolean(resolve(&baked::query_surfaces(e)?, id).is_some()))
    });
    on(vm, e, Q, &["GetAgentTypeIdForPolygon_Injected", "GetAgentTypeIdForPolygonExp_Injected"], 2, true, |e, vm, a| {
        let id = polygon_arg(vm, &a[1])?;
        Ok(Some(Value::I32(resolve(&baked::query_surfaces(e)?, id).map_or(-1, |(s, _)| s.agent))))
    });
    on(vm, e, Q, &["IsPositionInPolygon_Injected", "IsPositionInPolygonExp_Injected"], 3, true, |e, vm, a| {
        let p = e.layouts.vec3(vm, &a[1])?;
        let id = polygon_arg(vm, &a[2])?;
        let surfaces = baked::query_surfaces(e)?;
        Ok(boolean(resolve(&surfaces, id).is_some_and(|(s, i)| s.surface.inside_poly(i, to_local(s, p)))))
    });
    on(vm, e, Q, &["GetClosestPointOnPoly_Injected", "GetClosestPointOnPolyExp_Injected"], 4, true, |e, vm, a| {
        let id = polygon_arg(vm, &a[1])?;
        let p = e.layouts.vec3(vm, &a[2])?;
        let surfaces = baked::query_surfaces(e)?;
        let hit = resolve(&surfaces, id).and_then(|(s, i)| s.surface.closest_on_poly(i, to_local(s, p)).map(|q| to_world(s, q)));
        let out = e.layouts.new_vec3(vm, hit.unwrap_or(p))?;
        put(vm, &a[3], out)?;
        Ok(Some(Value::I32(if hit.is_some() { SUCCESS } else { FAILURE | INVALID_PARAM })))
    });
    on(vm, e, Q, &["MapLocation_Injected", "MapLocationExp_Injected"], 6, true, |e, vm, a| {
        let (p, extents) = (e.layouts.vec3(vm, &a[1])?, e.layouts.vec3(vm, &a[2])?);
        let (agent, areas) = (a[3].as_i32()?, a[4].as_i32()? as u32);
        let surfaces = baked::query_surfaces(e)?;
        let best = surfaces
            .iter()
            .filter(|s| s.agent == agent)
            .filter_map(|s| {
                let local = to_local(s, p);
                let (i, q) = s.surface.locate(local, extents.abs(), areas)?;
                Some((poly_id(s.key, i), to_world(s, q)))
            })
            .min_by(|x, y| x.1.distance_squared(p).total_cmp(&y.1.distance_squared(p)));
        let (id, q) = best.unwrap_or((0, p));
        let v = location_value(e, vm, id, q)?;
        put(vm, &a[5], v)?;
        Ok(None)
    });
    on(vm, e, Q, &["MoveLocation_Injected", "MoveLocationExp_Injected"], 5, true, |e, vm, a| {
        let (id, from) = location_arg(e, vm, &a[1])?;
        let target = e.layouts.vec3(vm, &a[2])?;
        let areas = a[3].as_i32()? as u32;
        let (poly, p) = move_location(&baked::query_surfaces(e)?, id, from, target, areas);
        let v = location_value(e, vm, poly, p)?;
        put(vm, &a[4], v)?;
        Ok(None)
    });
    for (name, same_area) in [("MoveLocations", false), ("MoveLocationsInSameAreas", true), ("MoveLocationsExp", false), ("MoveLocationsInSameAreasExp", true)] {
        on(vm, e, Q, &[name], 5, true, move |e, vm, a| {
            let (locations, targets) = (a[1].as_native_int()? as usize, a[2].as_native_int()? as usize);
            let (masks, count, area) = if same_area { (0usize, a[3].as_i32()?.max(0) as usize, a[4].as_i32()? as u32) } else { (a[3].as_native_int()? as usize, a[4].as_i32()?.max(0) as usize, 0) };
            let stride = layout_size(e, vm, "UnityEngine.Experimental.AI.NavMeshLocation")?;
            let surfaces = baked::query_surfaces(e)?;
            for k in 0..count {
                let raw = vm.read_native(locations + k * stride, 20)?;
                let id = u64::from_le_bytes(raw[..8].try_into().unwrap_or_default());
                let f = |o: usize| f32::from_le_bytes(raw[o..o + 4].try_into().unwrap_or_default());
                let from = Vec3::new(f(8), f(12), f(16));
                let t = vm.read_native(targets + k * 12, 12)?;
                let g = |o: usize| f32::from_le_bytes(t[o..o + 4].try_into().unwrap_or_default());
                let target = Vec3::new(g(0), g(4), g(8));
                let areas = if same_area { area } else { i32::from_le_bytes(vm.read_native(masks + k * 4, 4)?[..4].try_into().unwrap_or_default()) as u32 };
                let (poly, p) = move_location(&surfaces, id, from, target, areas);
                let mut out = poly.to_le_bytes().to_vec();
                for c in p.to_array() {
                    out.extend(c.to_le_bytes());
                }
                vm.write_native(locations + k * stride, &out)?;
            }
            Ok(None)
        });
    }
    on(vm, e, Q, &["GetPortalPoints_Injected", "GetPortalPointsExp_Injected"], 5, true, |e, vm, a| {
        let (id, next) = (polygon_arg(vm, &a[1])?, polygon_arg(vm, &a[2])?);
        let surfaces = baked::query_surfaces(e)?;
        let portal = match (resolve(&surfaces, id), resolve(&surfaces, next)) {
            (Some((s, i)), Some((s2, j))) if s.key == s2.key => s.surface.poly_exits(i).and_then(|x| x.iter().find(|(n, _, _)| *n == j)).map(|&(_, l, r)| (to_world(s, l), to_world(s, r))),
            _ => None,
        };
        let (l, r) = portal.unwrap_or((Vec3::ZERO, Vec3::ZERO));
        let (lv, rv) = (e.layouts.new_vec3(vm, l)?, e.layouts.new_vec3(vm, r)?);
        put(vm, &a[3], lv)?;
        put(vm, &a[4], rv)?;
        Ok(boolean(portal.is_some()))
    });
    for (name, inverse) in [("PolygonLocalToWorldMatrix_Injected", false), ("PolygonWorldToLocalMatrix_Injected", true), ("PolygonLocalToWorldMatrixExp_Injected", false), ("PolygonWorldToLocalMatrixExp_Injected", true)] {
        on(vm, e, Q, &[name], 3, true, move |e, vm, a| {
            let id = polygon_arg(vm, &a[1])?;
            let surfaces = baked::query_surfaces(e)?;
            let m = resolve(&surfaces, id).map_or(Mat4::IDENTITY, |(s, _)| Mat4::from_rotation_translation(s.rotation, s.position));
            let m = if inverse { m.inverse() } else { m };
            let v = e.layouts.make(vm, "UnityEngine.Matrix4x4", &m.to_cols_array())?;
            put(vm, &a[2], v)?;
            Ok(None)
        });
    }
    // Every polygon here is ground (off-mesh links are not polygons).
    on(vm, e, Q, &["GetPolygonType_Injected", "GetPolygonTypeExp_Injected"], 2, true, |_, _, _| Ok(Some(Value::I32(0))));
    on(vm, e, Q, &["Raycast_Injected", "RaycastExp_Injected"], 9, true, |e, vm, a| {
        let (id, from) = location_arg(e, vm, &a[1])?;
        let target = e.layouts.vec3(vm, &a[2])?;
        let areas = a[3].as_i32()? as u32;
        let (path_ptr, max) = (a[6].as_native_int().unwrap_or(0) as usize, a[8].as_i32()?.max(0) as usize);
        let surfaces = baked::query_surfaces(e)?;
        let Some((s, i)) = resolve(&surfaces, id) else {
            put(vm, &a[7], Value::I32(0))?;
            return Ok(Some(Value::I32(FAILURE | INVALID_PARAM)));
        };
        let (visited, end, wall) = s.surface.walk(i, to_local(s, from), to_local(s, target), areas, 4096);
        let end = to_world(s, end);
        let normal = wall.map_or(Vec3::ZERO, |n| s.rotation * n);
        let mask = s.surface.poly_area(*visited.last().unwrap_or(&i)).unwrap_or(1) as i32;
        let point = e.layouts.new_vec3(vm, end)?;
        let n = e.layouts.new_vec3(vm, normal)?;
        let hit = super::super::text::make_struct(e, vm, "UnityEngine.AI.NavMeshHit", &[("m_Position", point), ("m_Normal", n), ("m_Distance", Value::F32(from.distance(end))), ("m_Mask", Value::I32(mask)), ("m_Hit", Value::I32(i32::from(wall.is_some())))])?;
        put(vm, &a[5], hit)?;
        let ids: Vec<u64> = visited.iter().map(|&p| poly_id(s.key, p)).collect();
        let written = if path_ptr != 0 { ids.len().min(max) } else { 0 };
        if written > 0 {
            let bytes: Vec<u8> = ids[..written].iter().flat_map(|p| p.to_le_bytes()).collect();
            vm.write_native(path_ptr, &bytes)?;
        }
        put(vm, &a[7], Value::I32(written as i32))?;
        let mut status = SUCCESS;
        if path_ptr != 0 && ids.len() > max {
            status |= BUFFER_TOO_SMALL;
        }
        Ok(Some(Value::I32(status)))
    });
    on(vm, e, Q, &["GetEdgesAndNeighbors_Injected", "GetEdgesAndNeighborsExp_Injected"], 9, true, |e, vm, a| {
        let id = polygon_arg(vm, &a[1])?;
        let (max_verts, max_nei) = (a[2].as_i32()?.max(0) as usize, a[3].as_i32()?.max(0) as usize);
        let (verts, neighbors, edges) = (a[4].as_native_int().unwrap_or(0) as usize, a[5].as_native_int().unwrap_or(0) as usize, a[6].as_native_int().unwrap_or(0) as usize);
        let surfaces = baked::query_surfaces(e)?;
        let Some((s, i)) = resolve(&surfaces, id) else {
            put(vm, &a[7], Value::I32(0))?;
            put(vm, &a[8], Value::I32(0))?;
            return Ok(Some(Value::I32(FAILURE | INVALID_PARAM)));
        };
        let outline: Vec<Vec3> = s.surface.poly_outline(i).unwrap_or_default().iter().map(|&p| to_world(s, p)).collect();
        let local = s.surface.poly_outline(i).unwrap_or_default().to_vec();
        let exits = s.surface.poly_exits(i).unwrap_or_default().to_vec();
        let mut status = SUCCESS;
        if verts != 0 {
            let n = outline.len().min(max_verts);
            let bytes: Vec<u8> = outline[..n].iter().flat_map(|v| v.to_array()).flat_map(f32::to_le_bytes).collect();
            vm.write_native(verts, &bytes)?;
            if outline.len() > max_verts {
                status |= BUFFER_TOO_SMALL;
            }
        }
        // Each neighbor with the outline edge its portal lies on.
        let edge_of = |l: Vec3, r: Vec3| -> u8 {
            let mid = (l + r) * 0.5;
            let n = local.len();
            (0..n)
                .min_by(|&x, &y| {
                    let d = |k: usize| {
                        let (a, b) = (local[k], local[(k + 1) % n]);
                        let e = b - a;
                        let t = ((mid - a).dot(e) / e.length_squared().max(1e-12)).clamp(0.0, 1.0);
                        (a + e * t).distance_squared(mid)
                    };
                    d(x).total_cmp(&d(y))
                })
                .unwrap_or(0) as u8
        };
        let nn = exits.len().min(max_nei);
        if neighbors != 0 {
            let bytes: Vec<u8> = exits[..nn].iter().flat_map(|&(j, _, _)| poly_id(s.key, j).to_le_bytes()).collect();
            vm.write_native(neighbors, &bytes)?;
        }
        if edges != 0 {
            let bytes: Vec<u8> = exits[..nn].iter().map(|&(_, l, r)| edge_of(l, r)).collect();
            vm.write_native(edges, &bytes)?;
        }
        if exits.len() > max_nei && neighbors != 0 {
            status |= BUFFER_TOO_SMALL;
        }
        put(vm, &a[7], Value::I32(outline.len().min(max_verts) as i32))?;
        put(vm, &a[8], Value::I32(nn as i32))?;
        Ok(Some(Value::I32(status)))
    });
}
