// SPDX-License-Identifier: MPL-2.0
//! `NavMeshBuilder`: source collection from the scene (render meshes or
//! physics colliders, by layer, root or bounds, with markups) and runtime
//! building of `NavMeshData` through `crate::navmesh::build`. A build
//! replaces the data's surface for every registered instance of it.
use super::on;
use crate::{
    native::{
        Engine, R, Shared,
        bind::{mesh, props, renderer},
        host,
        math::deref,
        world::Kind,
    },
    navmesh::build::{self, Modifier, NULL_AREA},
};
use crysirror_dotnet::clr::{Runtime, Value};
use glam::{Mat4, Vec3};
use std::collections::HashMap;

const BUILDER: &str = "UnityEngine.AI.NavMeshBuilder";
const CLASS_MESH_RENDERER: i32 = 23;
const CLASS_MESH_COLLIDER: i32 = 64;
const CLASS_BOX_COLLIDER: i32 = 65;
const CLASS_SPHERE_COLLIDER: i32 = 135;
const CLASS_CAPSULE_COLLIDER: i32 = 136;
const CLASS_TERRAIN_COLLIDER: i32 = 154;
const CLASS_TERRAIN: i32 = 218;
/// Unity's built-in "Not Walkable" area.
const NOT_WALKABLE: i32 = 1;

/// Fields of a struct value (or byref to one) by name.
pub(super) fn named(vm: &mut Runtime, v: &Value) -> R<HashMap<String, Value>> {
    let Value::Struct(s) = deref(vm, v)? else { return Err(host("expected a struct value")) };
    let mut out = HashMap::new();
    for (f, value) in s.fields.iter() {
        out.insert(vm.assembly(f.assembly)?.field(f.token)?.name.clone(), value.clone());
    }
    Ok(out)
}

fn make(e: &Engine, vm: &mut Runtime, ty: &str, mut value: impl FnMut(&mut Runtime, &str) -> R<Option<Value>>) -> R<Value> {
    let layout = e.layouts.get(vm, ty)?;
    let Value::Struct(mut s) = vm.default_value(&layout.ty)? else { return Err(host(format!("{ty} layout"))) };
    for field in layout.fields {
        let name = vm.assembly(field.assembly)?.field(field.token)?.name.clone();
        if let Some(v) = value(vm, &name)? {
            s.fields.insert(field, v);
        }
    }
    crate::native::bind::entity_ids::fit(vm, &mut s)?;
    Ok(Value::Struct(s))
}

pub(super) fn num(map: &HashMap<String, Value>, name: &str) -> f32 {
    match map.get(name) {
        Some(Value::F32(v)) => *v,
        Some(Value::F64(v)) => *v as f32,
        Some(Value::I32(v)) => *v as f32,
        _ => 0.,
    }
}

pub(super) fn int(map: &HashMap<String, Value>, name: &str) -> i32 {
    match map.get(name) {
        Some(Value::I32(v)) => *v,
        _ => 0,
    }
}

fn object_id(vm: &mut Runtime, map: &HashMap<String, Value>, names: &[&str]) -> R<i32> {
    match names.iter().find_map(|n| map.get(*n)) {
        Some(v) => crate::native::bind::entity_ids::decode(vm, v),
        None => Ok(0),
    }
}

pub(super) struct Source {
    pub(super) transform: Mat4,
    size: Vec3,
    shape: i32,
    area: i32,
    object: i32,
    component: i32,
}

/// Whether `go`'s transform is `root` or below it.
fn under(e: &Engine, go: i32, root: i32) -> R<bool> {
    let w = e.world()?;
    let mut t = Some(w.transform_of(go)?);
    while let Some(id) = t {
        if id == root {
            return Ok(true);
        }
        t = w.tr(id)?.parent;
    }
    Ok(false)
}

pub(super) fn collect(e: &Engine, vm: &mut Runtime, mask: u32, bounds: Option<(Vec3, Vec3)>, root: Option<i32>, colliders: bool, default_area: i32, markups: &[(i32, bool, i32, bool)]) -> R<Vec<Source>> {
    let candidates: Vec<(i32, i32, i32)> = {
        let w = e.world()?;
        let wanted: &[i32] = if colliders {
            &[CLASS_BOX_COLLIDER, CLASS_SPHERE_COLLIDER, CLASS_CAPSULE_COLLIDER, CLASS_MESH_COLLIDER, CLASS_TERRAIN_COLLIDER]
        } else {
            &[CLASS_MESH_RENDERER, CLASS_TERRAIN]
        };
        w.order
            .iter()
            .filter_map(|&id| {
                let o = w.objects.get(&id)?;
                let Kind::Component(c) = &o.kind else { return None };
                (wanted.contains(&o.class) && c.enabled && w.active_in_hierarchy(c.go) && c.fields.bool("m_Enabled").unwrap_or(true)).then_some((id, o.class, c.go))
            })
            .collect()
    };
    let mut out = Vec::new();
    for (id, class, go) in candidates {
        let (layer, world) = {
            let w = e.world()?;
            (w.go(go)?.layer, w.world_matrix(w.transform_of(go)?)?)
        };
        if !u32::try_from(layer).ok().and_then(|l| 1u32.checked_shl(l)).is_some_and(|b| b & mask != 0) {
            continue;
        }
        if let Some(r) = root
            && !under(e, go, r)?
        {
            continue;
        }
        // The innermost markup on the hierarchy applies.
        let mut area = default_area;
        let mut ignore = false;
        let mut depth = usize::MAX;
        for &(markup_root, override_area, markup_area, ignored) in markups {
            if under(e, go, markup_root)? {
                let d = {
                    let w = e.world()?;
                    let mut n = 0usize;
                    let mut t = Some(w.transform_of(go)?);
                    while let Some(x) = t {
                        if x == markup_root {
                            break;
                        }
                        n += 1;
                        t = w.tr(x)?.parent;
                    }
                    n
                };
                if d <= depth {
                    depth = d;
                    ignore = ignored;
                    if override_area {
                        area = markup_area;
                    }
                }
            }
        }
        if ignore {
            continue;
        }
        let (f, _) = props::component_fields(e, id)?;
        let floats = |n: &str, k: usize, d: f32| props::floats(f.get(n), k).unwrap_or_else(|| vec![d; k]);
        let source = match class {
            CLASS_MESH_RENDERER => {
                let Some(mesh) = renderer::renderer_mesh(e, vm, id)? else { continue };
                Source { transform: world, size: Vec3::ZERO, shape: 0, area, object: mesh, component: id }
            }
            CLASS_TERRAIN | CLASS_TERRAIN_COLLIDER => {
                let Some(data) = props::object_id(e, vm, id, "m_TerrainData")? else { continue };
                let position = world.transform_point3(Vec3::ZERO);
                Source { transform: Mat4::from_translation(position), size: Vec3::ZERO, shape: 1, area, object: data, component: id }
            }
            CLASS_MESH_COLLIDER => {
                if f.bool("m_IsTrigger") == Some(true) {
                    continue;
                }
                let Some(mesh) = props::object_id(e, vm, id, "m_Mesh")? else { continue };
                Source { transform: world, size: Vec3::ZERO, shape: 0, area, object: mesh, component: id }
            }
            _ => {
                if f.bool("m_IsTrigger") == Some(true) {
                    continue;
                }
                let center = Vec3::from_slice(&floats("m_Center", 3, 0.));
                let transform = world * Mat4::from_translation(center);
                let (shape, size) = match class {
                    CLASS_BOX_COLLIDER => (2, Vec3::from_slice(&floats("m_Size", 3, 1.))),
                    CLASS_SPHERE_COLLIDER => (3, Vec3::splat(2. * f.float("m_Radius").unwrap_or(0.5) as f32)),
                    _ => {
                        let r = f.float("m_Radius").unwrap_or(0.5) as f32;
                        let h = f.float("m_Height").unwrap_or(2.) as f32;
                        // Unity's direction 0/1/2 = x/y/z axis of the capsule.
                        let size = match f.int("m_Direction").unwrap_or(1) {
                            0 => Vec3::new(h, 2. * r, 2. * r),
                            2 => Vec3::new(2. * r, 2. * r, h),
                            _ => Vec3::new(2. * r, h, 2. * r),
                        };
                        (4, size)
                    }
                };
                Source { transform, size, shape, area, object: 0, component: id }
            }
        };
        if let Some((lo, hi)) = bounds {
            let (blo, bhi) = source_bounds(e, &source)?;
            if bhi.cmplt(lo).any() || blo.cmpgt(hi).any() {
                continue;
            }
        }
        out.push(source);
    }
    Ok(out)
}

/// World-space bounds of a source.
pub(super) fn source_bounds(e: &Engine, s: &Source) -> R<(Vec3, Vec3)> {
    let local = match s.shape {
        0 => mesh::mesh(e, s.object)?.bounds,
        1 => {
            let size = super::super::terrain::data_size(e, s.object)?;
            (Vec3::ZERO, size)
        }
        _ => (-s.size * 0.5, s.size * 0.5),
    };
    let mut lo = Vec3::splat(f32::INFINITY);
    let mut hi = Vec3::splat(f32::NEG_INFINITY);
    for i in 0..8 {
        let c = Vec3::new(
            if i & 1 == 0 { local.0.x } else { local.1.x },
            if i & 2 == 0 { local.0.y } else { local.1.y },
            if i & 4 == 0 { local.0.z } else { local.1.z },
        );
        let p = s.transform.transform_point3(c);
        lo = lo.min(p);
        hi = hi.max(p);
    }
    Ok((lo, hi))
}

fn box_triangles(m: Mat4, size: Vec3) -> Vec<[Vec3; 3]> {
    let h = size * 0.5;
    let v = |x: f32, y: f32, z: f32| m.transform_point3(Vec3::new(x * h.x, y * h.y, z * h.z));
    let c = [v(-1., -1., -1.), v(1., -1., -1.), v(1., -1., 1.), v(-1., -1., 1.), v(-1., 1., -1.), v(1., 1., -1.), v(1., 1., 1.), v(-1., 1., 1.)];
    // Outward faces: top, bottom, then sides.
    let quads = [[4, 7, 6, 5], [0, 1, 2, 3], [0, 4, 5, 1], [1, 5, 6, 2], [2, 6, 7, 3], [3, 7, 4, 0]];
    quads.iter().flat_map(|q| [[c[q[0]], c[q[1]], c[q[2]]], [c[q[0]], c[q[2]], c[q[3]]]]).collect()
}

fn sphere_triangles(m: Mat4, radius: f32) -> Vec<[Vec3; 3]> {
    let (rings, segments) = (6, 12);
    let p = |r: usize, s: usize| {
        let theta = std::f32::consts::PI * r as f32 / rings as f32;
        let phi = std::f32::consts::TAU * s as f32 / segments as f32;
        m.transform_point3(Vec3::new(theta.sin() * phi.cos(), theta.cos(), theta.sin() * phi.sin()) * radius)
    };
    let mut out = Vec::new();
    for r in 0..rings {
        for s in 0..segments {
            let (a, b, c, d) = (p(r, s), p(r, s + 1), p(r + 1, s + 1), p(r + 1, s));
            out.push([a, b, c]);
            out.push([a, c, d]);
        }
    }
    out
}

/// Triangles of a source in world space, and a modifier box.
fn triangles(e: &Engine, s: &Source, voxel: f32) -> R<(Vec<[Vec3; 3]>, Option<(Mat4, Vec3)>)> {
    Ok(match s.shape {
        0 => {
            let data = mesh::mesh(e, s.object)?;
            let mut out = Vec::new();
            for sub in data.submeshes.iter().filter(|sub| sub.topology == 0) {
                for t in sub.indices.chunks_exact(3) {
                    let at = |i: u32| data.positions.get((i + sub.base_vertex) as usize).map(|p| s.transform.transform_point3(*p));
                    if let (Some(a), Some(b), Some(c)) = (at(t[0]), at(t[1]), at(t[2])) {
                        // Unity's clockwise front faces (left-handed) give
                        // upward `(b - a) × (c - a)` for floors as stored.
                        out.push([a, b, c]);
                    }
                }
            }
            (out, None)
        }
        1 => {
            let local = super::super::terrain::navmesh_triangles(e, s.object, voxel)?;
            (local.into_iter().map(|t| t.map(|p| s.transform.transform_point3(p))).collect(), None)
        }
        2 => (box_triangles(s.transform, s.size), None),
        3 => (sphere_triangles(s.transform, s.size.x.max(s.size.y).max(s.size.z) * 0.5), None),
        4 => (box_triangles(s.transform, s.size), None),
        5 => (Vec::new(), Some((s.transform, s.size))),
        _ => (Vec::new(), None),
    })
}

/// Build `data` from managed settings, sources and local bounds.
fn update(e: &Engine, vm: &mut Runtime, data: &Value, settings: &Value, sources: &Value, bounds: &Value) -> R<bool> {
    let settings = named(vm, settings)?;
    let radius = num(&settings, "m_AgentRadius");
    let voxel = if int(&settings, "m_OverrideVoxelSize") != 0 { num(&settings, "m_VoxelSize") } else { radius / 3. };
    let s = build::Settings { radius, height: num(&settings, "m_AgentHeight"), slope_degrees: num(&settings, "m_AgentSlope"), climb: num(&settings, "m_AgentClimb"), cell: voxel.max(0.01), min_region_area: num(&settings, "m_MinRegionArea") };
    let b = named(vm, bounds)?;
    let center = e.layouts.vec3(vm, b.get("m_Center").ok_or_else(|| host("Bounds.m_Center"))?)?;
    let extents = e.layouts.vec3(vm, b.get("m_Extents").ok_or_else(|| host("Bounds.m_Extents"))?)?;
    // A List<NavMeshBuildSource>, an array, or from 6000.5 a span.
    let list = crate::native::bind::renamed6000::elements(vm, sources)?;
    let mut parsed = Vec::with_capacity(list.len());
    for item in &list {
        let f = named(vm, item)?;
        parsed.push(Source {
            transform: e.layouts.mat4(vm, f.get("m_Transform").ok_or_else(|| host("NavMeshBuildSource.m_Transform"))?)?,
            size: e.layouts.vec3(vm, f.get("m_Size").ok_or_else(|| host("NavMeshBuildSource.m_Size"))?)?,
            shape: int(&f, "m_Shape"),
            area: int(&f, "m_Area"),
            object: object_id(vm, &f, &["m_InstanceID", "m_EntityId"])?,
            component: object_id(vm, &f, &["m_ComponentID"])?,
        });
    }
    let id = e.world()?.id(data)?;
    bake(e, id, &parsed, &s, center, extents)?;
    Ok(true)
}

/// Build asset `id` from sources (world space) within local `center ± extents`.
fn bake(e: &Engine, id: i32, parsed: &[Source], s: &build::Settings, center: Vec3, extents: Vec3) -> R<()> {
    // Build in the data's local frame.
    let (position, rotation) = super::baked::data_pose(e, id)?;
    let to_local = Mat4::from_rotation_translation(rotation, position).inverse();
    let mut tris = Vec::new();
    let mut modifiers = Vec::new();
    for source in parsed {
        let (world, modifier) = triangles(e, source, s.cell)?;
        let area = if source.area == NOT_WALKABLE { NULL_AREA } else { source.area.clamp(0, 31) as u8 };
        tris.extend(world.into_iter().map(|t| (t.map(|p| to_local.transform_point3(p)), area)));
        if let Some((m, size)) = modifier {
            modifiers.push(Modifier { to_box: m.inverse() * to_local.inverse(), half: size * 0.5, area });
        }
    }
    let surface = build::build(&tris, &modifiers, (center - extents, center + extents), s);
    super::baked::install_built(e, id, surface, center, extents, s)
}

/// `NavMeshBuildMarkup`s as (root transform, override area, area, ignore).
fn markups(vm: &mut Runtime, array: &Value) -> R<Vec<(i32, bool, i32, bool)>> {
    if matches!(array, Value::Null) {
        return Ok(Vec::new());
    }
    let mut out = Vec::new();
    for v in vm.array_values(array)? {
        let f = named(vm, &v)?;
        out.push((object_id(vm, &f, &["m_InstanceID", "m_EntityId"])?, int(&f, "m_OverrideArea") != 0, int(&f, "m_Area"), int(&f, "m_IgnoreFromBuild") != 0));
    }
    Ok(out)
}

pub(super) fn install(vm: &mut Runtime, e: &Shared) {
    on(vm, e, BUILDER, &["CollectSourcesInternal_Injected", "INTERNAL_CALL_CollectSourcesInternal"], 7, true, |e, vm, a| {
        let mask = a[0].as_i32()? as u32;
        let use_bounds = a[3].as_i32()? != 0;
        let bounds = if use_bounds {
            let b = named(vm, &a[1])?;
            let c = e.layouts.vec3(vm, b.get("m_Center").ok_or_else(|| host("Bounds.m_Center"))?)?;
            let x = e.layouts.vec3(vm, b.get("m_Extents").ok_or_else(|| host("Bounds.m_Extents"))?)?;
            Some((c - x, c + x))
        } else {
            None
        };
        let root = if matches!(a[2], Value::Null) { None } else { Some(e.world()?.id(&a[2])?) };
        let markups = markups(vm, &a[6])?;
        let sources = collect(e, vm, mask, bounds, root, a[4].as_i32()? == 1, a[5].as_i32()?, &markups)?;
        let ty = e.layouts.get(vm, "UnityEngine.AI.NavMeshBuildSource")?.ty;
        let mut values = Vec::with_capacity(sources.len());
        for s in &sources {
            let v = make(e, vm, "UnityEngine.AI.NavMeshBuildSource", |vm, name| {
                Ok(Some(match name {
                    "m_Transform" => e.layouts.make(vm, "UnityEngine.Matrix4x4", &s.transform.to_cols_array())?,
                    "m_Size" => e.layouts.new_vec3(vm, s.size)?,
                    "m_Shape" => Value::I32(s.shape),
                    "m_Area" => Value::I32(s.area),
                    "m_InstanceID" | "m_EntityId" => Value::I32(s.object),
                    "m_ComponentID" => Value::I32(s.component),
                    _ => return Ok(None),
                }))
            })?;
            values.push(v);
        }
        Ok(Some(Value::Object(vm.new_array(ty, values)?)))
    });
    // 5.6 adds debug-visualization settings after the build bounds.
    // They do not alter the baked mesh. Do not silently discard requests
    // for the editor's intermediate overlays.
    for (method, asynchronous) in [("INTERNAL_CALL_UpdateNavMeshDataListInternal", false),
        ("INTERNAL_CALL_UpdateNavMeshDataAsyncListInternal", true)] {
        on(vm,e,BUILDER,&[method],5,true,move |e,vm,a| {
            for name in ["m_ShowInputGeom","m_ShowVoxels","m_ShowRegions","m_ShowRawContours","m_ShowContours","m_ShowPolyMesh","m_ShowPolyMeshDetail","m_UseFocus"] {
                if crate::native::bind::extras::get_field(vm,&a[4],name)?.as_i32()? != 0 {
                    e.warn(format!("NavMesh build debug overlay {name} unavailable in standalone player"));
                }
            }
            let ok = update(e,vm,&a[0],&a[1],&a[2],&a[3])?;
            if !asynchronous {return Ok(Some(Value::I32(i32::from(ok))))}
            let (obj,op)=e.new_operation(vm,"UnityEngine.AsyncOperation",super::super::scenes::Operation::default())?;
            e.complete_op(vm,op)?;
            Ok(Some(Value::Object(obj)))
        });
    }
    on(vm, e, BUILDER, &["UpdateNavMeshDataListInternal_Injected", "INTERNAL_CALL_UpdateNavMeshDataListInternal"], 4, true, |e, vm, a| {
        Ok(Some(Value::I32(i32::from(update(e, vm, &a[0], &a[1], &a[2], &a[3])?))))
    });
    // The build completes before the operation is returned.
    on(vm, e, BUILDER, &["UpdateNavMeshDataAsyncListInternal_Injected", "INTERNAL_CALL_UpdateNavMeshDataAsyncListInternal"], 4, true, |e, vm, a| {
        update(e, vm, &a[0], &a[1], &a[2], &a[3])?;
        let (obj, op) = e.new_operation(vm, "UnityEngine.AsyncOperation", super::super::scenes::Operation::default())?;
        e.complete_op(vm, op)?;
        Ok(Some(Value::Object(obj)))
    });
    on(vm, e, BUILDER, &["Cancel"], 1, true, |_, _, _| Ok(None));
}

/// Test access: collect render-mesh sources in `bounds`, build asset `id`
/// from them, and return the source count.
#[cfg(test)]
pub(crate) fn build_scene(e: &Engine, vm: &mut Runtime, id: i32, bounds: (Vec3, Vec3), s: &build::Settings, center: Vec3, extents: Vec3) -> R<usize> {
    let sources = collect(e, vm, u32::MAX, Some(bounds), None, false, 0, &[])?;
    bake(e, id, &sources, s, center, extents)?;
    Ok(sources.len())
}
