// SPDX-License-Identifier: MPL-2.0
//! Managed Terrain, DetailRenderer and TreeRenderer in standalone players.
//! The wrappers are plain CLR objects, not UnityEngine.Objects.
use super::*;
use crate::native::{
    bind::{graphics::DrawCall, material, mesh, renderer},
    gfx::{MeshData, SubMesh},
    math::{bool_arg, boolean, deref, f32_arg},
};
use crysirror_dotnet::clr::ObjectRef;
use glam::{Mat4, Vec2, Vec4};
use std::collections::HashSet;

const LAND: &str = "UnityEngine.TerrainRenderer";
const GRASS: &str = "UnityEngine.DetailRenderer";
const TREE: &str = "UnityEngine.TreeRenderer";
#[derive(Default)]
pub(crate) struct State {
    pub(super) arrays: HashMap<(i32, &'static str), Stored>,
    pub(super) overrides: HashMap<(i32, &'static str), Vec<f32>>,
    pub(super) base_dirty: HashSet<i32>,
    objects: HashMap<ObjectRef, Instance>,
    pub(super) dirty: HashMap<i32, HashSet<(usize, usize)>>,
    pub(super) ranges: HashMap<i32, (u64, Vec<(f32, f32)>)>,
}
#[derive(Clone, Default)]
struct Instance {
    data: Option<i32>,
    position: Vec3,
    lightmap: i32,
    lightmap_size: i32,
    neighbors: [Option<ObjectRef>; 4],
    geometry: Option<i32>,
    material: Option<i32>,
    planned: Option<(i32, u32)>,
    built: Option<(u64, u32)>,
    built_edges: [Option<(i32, u64)>; 4],
    trees: Vec<(Vec3, i32, f32, f32)>,
    reload_trees: bool,
}
impl State {
    pub(crate) fn release(&mut self, id: i32) {
        self.arrays.retain(|(owner, _), _| *owner != id);
        self.overrides.retain(|(owner, _), _| *owner != id);
        self.base_dirty.remove(&id);
        self.dirty.remove(&id);
        self.ranges.remove(&id);
        self.objects.retain(|_, x| x.data != Some(id));
    }
}
fn with<T>(e: &Engine, v: &Value, op: impl FnOnce(&mut Instance) -> T) -> R<T> {
    let mut g = e.gfx()?;
    let x = g
        .early_terrain
        .objects
        .get_mut(&v.as_object()?)
        .ok_or_else(|| host("terrain renderer has been disposed"))?;
    Ok(op(x))
}
fn data(x: &Instance) -> R<i32> {
    x.data.ok_or_else(|| host("terrain renderer has no data"))
}
fn index(v: &Value) -> R<usize> {
    usize::try_from(v.as_i32()?).map_err(|_| host("negative terrain index"))
}
fn rect(d: &Data, x: usize, z: usize, lod: usize) -> R<[usize; 5]> {
    if lod > 13 {
        return Err(host("invalid terrain level"));
    }
    let step = 1usize << lod;
    let span = PATCH * step;
    let (x, z) = (x.saturating_mul(span), z.saturating_mul(span));
    if x >= d.width.saturating_sub(1) || z >= d.height.saturating_sub(1) {
        return Err(host("terrain patch outside heightmap"));
    }
    Ok([
        x,
        z,
        (x + span).min(d.width - 1),
        (z + span).min(d.height - 1),
        step,
    ])
}
fn patch_count(d: &Data) -> usize {
    let mut w = d.width.saturating_sub(1).div_ceil(PATCH);
    let mut h = d.height.saturating_sub(1).div_ceil(PATCH);
    let mut n = 0;
    while w > 0 && h > 0 {
        n += w * h;
        if w == 1 && h == 1 {
            break;
        }
        w = w.div_ceil(2);
        h = h.div_ceil(2);
    }
    n
}
fn point(d: &Data, x: usize, z: usize) -> Vec3 {
    Vec3::new(
        x as f32,
        d.heights.get(z * d.width + x).copied().unwrap_or_default(),
        z as f32,
    ) * d.scale
}
fn error(d: &Data, [x, z, end_x, end_z, step]: [usize; 5]) -> f32 {
    if step == 1 {
        return 0.;
    }
    let mut worst = 0f32;
    for j in z..=end_z {
        for i in x..=end_x {
            let a = x + (i - x) / step * step;
            let b = z + (j - z) / step * step;
            let c = (a + step).min(end_x);
            let f = (b + step).min(end_z);
            let u = (i - a) as f32 / (c - a).max(1) as f32;
            let v = (j - b) as f32 / (f - b).max(1) as f32;
            let p = point(d, a, b).y;
            let q = point(d, c, f).y;
            let estimate = if u > v {
                p * (1. - u) + point(d, c, b).y * (u - v) + q * v
            } else {
                p * (1. - v) + point(d, a, f).y * (v - u) + q * u
            };
            worst = worst.max((estimate - point(d, i, j).y).abs());
        }
    }
    worst
}
fn grid(d: &Data, [x, z, ex, ez, step]: [usize; 5], normals: bool) -> R<MeshData> {
    let cols = (ex - x).div_ceil(step) + 1;
    let rows = (ez - z).div_ceil(step) + 1;
    if cols * rows > 1_048_576 {
        return Err(host("terrain mesh vertex budget exceeded"));
    }
    let mut mesh = MeshData::default();
    let mut indices = Vec::new();
    for j in 0..rows {
        let b = (z + j * step).min(ez);
        for i in 0..cols {
            let a = (x + i * step).min(ex);
            let n = mesh.positions.len() as u32;
            mesh.positions.push(point(d, a, b));
            mesh.uv[0].push(Vec4::new(
                a as f32 / (d.width - 1) as f32,
                b as f32 / (d.height - 1) as f32,
                0.,
                0.,
            ));
            if normals {
                let dx = point(d, (a + 1).min(d.width - 1), b) - point(d, a.saturating_sub(1), b);
                let dz = point(d, a, (b + 1).min(d.height - 1)) - point(d, a, b.saturating_sub(1));
                mesh.normals.push(dz.cross(dx).normalize_or(Vec3::Y));
            }
            if j + 1 < rows && i + 1 < cols && !is_hole(d, a, b) {
                let below = n + cols as u32;
                indices.extend([n, below, below + 1, n, below + 1, n + 1]);
            }
        }
    }
    mesh.index_format = i32::from(mesh.positions.len() > 65535);
    mesh.submeshes.push(SubMesh {
        topology: 0,
        indices,
        base_vertex: 0,
    });
    mesh.recalculate_bounds();
    Ok(mesh)
}
// SetNeighbors order is left, top (+Z), right, bottom. Use one
// interior sample on each side of the seam so adjacent patches have the
// same slope even when their tessellation steps differ.
fn tile_attributes(
    mesh: &mut MeshData,
    d: &Data,
    adjacent: [Option<&Data>; 4],
    lightmap_size: i32,
) {
    if lightmap_size > 0 {
        let texel = 1.0 / lightmap_size as f32;
        mesh.uv[1] = mesh.uv[0]
            .iter()
            .map(|uv| *uv * (1. - texel) + Vec4::new(texel * 0.5, texel * 0.5, 0., 0.))
            .collect();
    }
    if adjacent.iter().all(Option::is_none) {
        return;
    }
    let extent = size(d);
    for (n, uv) in mesh.normals.iter_mut().zip(&mesh.uv[0]) {
        if uv.x != 0. && uv.x != 1. && uv.y != 0. && uv.y != 1. {
            continue;
        }
        let x = (uv.x * (d.width - 1) as f32).round() as usize;
        let z = (uv.y * (d.height - 1) as f32).round() as usize;
        let mut left = point(d, x.saturating_sub(1), z);
        let mut right = point(d, (x + 1).min(d.width - 1), z);
        let mut bottom = point(d, x, z.saturating_sub(1));
        let mut top = point(d, x, (z + 1).min(d.height - 1));
        if x == 0
            && let Some(t) = adjacent[0]
        {
            left = point(t, t.width - 2, z) - Vec3::X * size(t).x;
        }
        if z + 1 == d.height
            && let Some(t) = adjacent[1]
        {
            top = point(t, x, 1) + Vec3::Z * extent.z;
        }
        if x + 1 == d.width
            && let Some(t) = adjacent[2]
        {
            right = point(t, 1, z) + Vec3::X * extent.x;
        }
        if z == 0
            && let Some(t) = adjacent[3]
        {
            bottom = point(t, x, t.height - 2) - Vec3::Z * size(t).z;
        }
        *n = (top - bottom).cross(right - left).normalize_or(Vec3::Y);
    }
}

fn replace_indices(vm: &Runtime, m: &mut MeshData, array: &Value) -> R<()> {
    let mut indices = Vec::new();
    for i in vm.array_values(array)? {
        let n = i.as_i32()? as u32;
        if n as usize >= m.positions.len() {
            return Err(host("invalid terrain mesh index"));
        }
        indices.push(n);
    }
    if !indices.len().is_multiple_of(3) {
        return Err(host("incomplete terrain triangle"));
    }
    m.submeshes = vec![SubMesh {
        indices,
        topology: 0,
        base_vertex: 0,
    }];
    Ok(())
}

fn asset(e: &Engine, vm: &mut Runtime, ty: &str, class: i32) -> R<i32> {
    let ty = e.managed_type(vm, ty)?;
    let wrapper = vm.new_object(&ty)?;
    material::new_asset(e, vm, wrapper, class, "Terrain", Default::default())
}
fn commit(e: &Engine, vm: &mut Runtime, a: &Value, m: MeshData) -> R<i32> {
    let previous = with(e, a, |x| x.geometry)?;
    let id = match previous {
        Some(id) => id,
        None => asset(e, vm, "UnityEngine.Mesh", 43)?,
    };
    e.gfx()?.store_mesh(id, m);
    with(e, a, |x| x.geometry = Some(id))?;
    Ok(id)
}
fn draw(
    e: &Engine,
    vm: &mut Runtime,
    this: &Value,
    cam: i32,
    layer: i32,
    mat: Option<i32>,
) -> R<()> {
    let x = with(e, this, |x| x.clone())?;
    let mesh = x
        .geometry
        .ok_or_else(|| host("terrain draw before geometry creation"))?;
    let material = match mat.or(x.material) {
        Some(id) => id,
        None => {
            let id = asset(e, vm, "UnityEngine.Material", 21)?;
            let base = props::object_id(e, vm, data(&x)?, "m_SplatDatabase.m_BaseMap")?;
            if let Some(t) = base {
                material::update_material(e, vm, id, |m| {
                    let tex = m.textures.entry("_MainTex".into()).or_default();
                    tex.texture = Some(t);
                    tex.scale = Vec2::ONE;
                })?;
            }
            with(e, this, |x| x.material = Some(id))?;
            id
        }
    };
    e.gfx()?.draw_queue.push(DrawCall {
        instance: None,
        shadow_prototype: None,
        mesh,
        material: Some(material),
        submesh: 0,
        camera: Some(cam),
        layer,
        matrix: Mat4::from_translation(x.position),
    });
    Ok(())
}
fn setup(vm: &mut Runtime, e: &Shared, owner: &'static str) {
    let create = |e: &Engine, vm: &mut Runtime, a: &[Value]| {
        let offset = usize::from(a.len() == 5);
        let id = e.world()?.try_id(&a[offset + 1]);
        let position = e.layouts.vec3(vm, &a[offset + 2])?;
        let lightmap = if a.len() > 3 {
            a[offset + 3].as_i32()?
        } else {
            -1
        };
        let instance = Instance {
            data: id,
            position,
            lightmap,
            reload_trees: true,
            ..Default::default()
        };
        e.gfx()?
            .early_terrain
            .objects
            .insert(a[0].as_object()?, instance);
        Ok(None)
    };
    if e.unity_version.starts_with("2.") {
        on(vm, e, owner, &[".ctor"], 2, false, create);
    } else {
        let name = format!("INTERNAL_CALL_{}", owner.split('.').last().unwrap());
        on(
            vm,
            e,
            owner,
            &[&name],
            if owner == LAND { 5 } else { 4 },
            true,
            create,
        );
    }
    on(
        vm,
        e,
        owner,
        &["Dispose", "Cleanup"],
        0,
        false,
        |e, _, a| {
            let key = a[0].as_object()?;
            let mut g = e.gfx()?;
            if let Some(x) = g.early_terrain.objects.remove(&key) {
                for obj in g.early_terrain.objects.values_mut() {
                    for adjacent in &mut obj.neighbors {
                        if *adjacent == Some(key) {
                            *adjacent = None;
                        }
                    }
                }
                if let Some(id) = x.geometry {
                    g.forget_asset(id, 43);
                }
                if let Some(id) = x.material {
                    g.forget_asset(id, 21);
                }
            }
            Ok(None)
        },
    );
    on(vm, e, owner, &["get_lightmapIndex"], 0, false, |e, _, a| {
        Ok(Some(Value::I32(with(e, &a[0], |x| x.lightmap)?)))
    });
    on(vm, e, owner, &["set_lightmapIndex"], 1, false, |e, _, a| {
        let n = a[1].as_i32()?;
        with(e, &a[0], |x| x.lightmap = n)?;
        Ok(None)
    });
}
// Heightmap::SetResolution, 4.7.2 win64 0x140552e20. Internal patches
// share an edge. The division uses the number of vertices per patch.
fn adjusted_resolution(request: i32) -> R<usize> {
    let blocks = (request.max(0) as usize / (PATCH + 1)).max(2);
    let n = blocks.next_power_of_two() * PATCH + 1;
    if n > 4097 {
        return Err(host(
            "terrain resolution exceeds standalone heightmap limit",
        ));
    }
    Ok(n)
}

fn dimensions(vm: &mut Runtime, e: &Shared) {
    for name in [
        "get_heightmapWidth",
        "get_heightmapHeight",
        "get_heightmapResolution",
        "get_Internal_heightmapResolution",
    ] {
        on(vm, e, TD, &[name], 0, false, move |e, _, a| {
            let id = e.world()?.id(&a[0])?;
            let d = load(e, id)?;
            let n = if name == "get_heightmapHeight" {
                d.height
            } else {
                d.width
            };
            Ok(Some(Value::I32(n as i32)))
        });
    }
    on(
        vm,
        e,
        TD,
        &[
            "set_heightmapResolution",
            "set_Internal_heightmapResolution",
        ],
        1,
        false,
        |e, _, a| {
            let id = e.world()?.id(&a[0])?;
            let n = adjusted_resolution(a[1].as_i32()?)?;
            let mut heights = Vec::new();
            heights
                .try_reserve_exact(n * n)
                .map_err(|_| host("terrain heightmap allocation failed"))?;
            heights.resize(n * n, 0.);
            update(e, id, |d| {
                d.width = n;
                d.height = n;
                d.heights = heights;
                d.holes.clear();
            })?;
            let mut g = e.gfx()?;
            g.early_terrain.ranges.remove(&id);
            g.early_terrain
                .overrides
                .retain(|(owner, _), _| *owner != id);
            Ok(None)
        },
    );
    for name in ["get_heightmapScale", "get_size"] {
        on(vm, e, TD, &[name], 0, false, move |e, vm, a| {
            let id = e.world()?.id(&a[0])?;
            let d = load(e, id)?;
            let value = if name == "get_size" {
                size(&d)
            } else {
                d.scale
            };
            e.layouts.new_vec3(vm, value).map(Some)
        });
    }
    on(vm, e, TD, &["set_size"], 1, false, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        let v = deref(vm, &a[1])?;
        let extent = e.layouts.vec3(vm, &v)?;
        if !extent.is_finite() {
            return Err(host("terrain dimensions must be finite"));
        }
        update(e, id, |d| {
            let cells = Vec3::new(
                (d.width.max(2) - 1) as f32,
                1.,
                (d.height.max(2) - 1) as f32,
            );
            d.scale = extent / cells;
        })?;
        Ok(None)
    });
}

pub(super) fn install(vm: &mut Runtime, e: &Shared) {
    dimensions(vm, e);
    for owner in [LAND, TREE, GRASS] {
        setup(vm, e, owner);
    }
    on(vm, e, LAND, &["get_terrainData"], 0, false, |e, _, a| {
        let id = with(e, &a[0], |x| x.data)?;
        Ok(Some(e.world()?.wrapper_opt(id)))
    });
    on(vm, e, LAND, &["set_terrainData"], 1, false, |e, _, a| {
        let id = e.world()?.try_id(&a[1]);
        with(e, &a[0], |x| {
            x.data = id;
            x.built = None;
            x.planned = None;
        })?;
        Ok(None)
    });
    on(vm, e, LAND, &["SetNeighbors"], 4, false, |e, _, a| {
        let mut links = [None; 4];
        for (dst, v) in links.iter_mut().zip(&a[1..]) {
            if !v.is_null() {
                *dst = Some(v.as_object()?);
            }
        }
        with(e, &a[0], |x| {
            x.neighbors = links;
            x.built = None;
        })?;
        Ok(None)
    });
    on(vm, e, LAND, &["SetLightmapSize"], 1, false, |e, _, a| {
        let n = a[1].as_i32()?;
        with(e, &a[0], |x| {
            x.lightmap_size = n;
            x.built = None;
        })?;
        Ok(None)
    });
    for (owner, names) in [
        (
            LAND,
            &["ReloadAll", "ReloadBounds", "ReloadPrecomputedError"][..],
        ),
        (GRASS, &["ReloadAllDetails", "ReloadDirtyDetails"][..]),
        (TREE, &["ReloadTrees", "InvalidateImposters"][..]),
    ] {
        on(vm, e, owner, names, 0, false, |e, _, a| {
            let id = with(e, &a[0], |x| {
                x.built = None;
                x.reload_trees = true;
                x.data
            })?;
            if let Some(id) = id {
                e.gfx()?.early_terrain.ranges.remove(&id);
            }
            Ok(None)
        });
    }
    for n in [4, 5, 6] {
        on(
            vm,
            e,
            LAND,
            &["Internal_RenderStep1"],
            n,
            false,
            move |e, _, a| {
                let cam = e.world()?.id(&a[1])?;
                let level = a[if n == 6 { 3 } else { 2 }].as_i32()?.clamp(0, 13) as u32;
                with(e, &a[0], |x| x.planned = Some((cam, level)))?;
                Ok(None)
            },
        );
    }
    on(vm, e, LAND, &["RenderStep2"], 0, false, |e, vm, a| {
        let (id, plan, built, prev, links, lightmap_size) = with(e, &a[0], |x| {
            (
                x.data,
                x.planned,
                x.built,
                x.built_edges,
                x.neighbors,
                x.lightmap_size,
            )
        })?;
        let (_, lod) = plan.ok_or_else(|| host("RenderStep2 without RenderStep1"))?;
        let d = load(e, id.ok_or_else(|| host("missing TerrainData"))?)?;
        let mut edges = [None; 4];
        for (i, link) in links.into_iter().enumerate() {
            let Some(key) = link else { continue };
            let Some(other) = with(e, &Value::Object(key), |x| x.data)? else {
                continue;
            };
            if !e.gfx()?.terrain_data.contains_key(&other) {
                load(e, other)?;
            }
            edges[i] = e
                .gfx()?
                .terrain_data
                .get(&other)
                .filter(|t| t.width == d.width && t.height == d.height)
                .map(|t| (other, t.revision));
        }
        if built != Some((d.revision, lod)) || prev != edges {
            if d.width < 2 || d.height < 2 {
                return Err(host("empty terrain grid"));
            }
            let mut m = grid(&d, [0, 0, d.width - 1, d.height - 1, 1 << lod], true)?;
            {
                let g = e.gfx()?;
                let adjacent = edges.map(|edge| edge.and_then(|(id, _)| g.terrain_data.get(&id)));
                tile_attributes(&mut m, &d, adjacent, lightmap_size);
            }
            commit(e, vm, &a[0], m)?;
            with(e, &a[0], |x| {
                x.built = Some((d.revision, lod));
                x.built_edges = edges;
            })?;
        }
        Ok(None)
    });
    for n in [3, 4] {
        on(vm, e, LAND, &["RenderStep3"], n, false, |e, vm, a| {
            let cam = e.world()?.id(&a[1])?;
            let mat = a.get(4).and_then(|v| e.world().ok()?.try_id(v));
            draw(e, vm, &a[0], cam, a[2].as_i32()?, mat)?;
            Ok(None)
        });
    }
    patch_calls(vm, e);
    vegetation(vm, e);
}

fn patch_calls(vm: &mut Runtime, e: &Shared) {
    on(vm, e, TD, &["Init"], 3, false, |e, _, a| {
        let id = e.world()?.id(&a[0])?;
        let (splat, detail, base) = (index(&a[1])?, index(&a[2])?, index(&a[3])?);
        if splat > 4096 || detail > 4096 || base > 4096 {
            return Err(host("terrain texture resolution too large"));
        }
        let _ = load(e, id)?;
        update(e, id, |d| {
            d.detail_resolution = Some((detail.div_ceil(PATCH) as i32, PATCH as i32));
            d.details.clear();
            d.alpha = None;
        })?;
        props::update_fields(e, id, |f| {
            for (path, n) in [
                ("m_SplatDatabase.m_AlphamapResolution", splat),
                ("m_DetailDatabase.m_PatchCount", detail.div_ceil(PATCH)),
                ("m_DetailDatabase.m_PatchSamples", PATCH),
                ("m_SplatDatabase.m_BaseMapResolution", base),
            ] {
                props::set_field(f, path, managed::Value::Int(n as i64));
            }
        })?;
        Ok(None)
    });
    on(vm, e, TD, &["GetTotalPatchCount"], 0, false, |e, _, a| {
        let id = e.world()?.id(&a[0])?;
        Ok(Some(Value::I32(patch_count(&load(e, id)?) as i32)))
    });
    for name in ["GetMaximumHeightError", "GetBounds"] {
        on(vm, e, TD, &[name], 3, false, move |e, vm, a| {
            let id = e.world()?.id(&a[0])?;
            let d = load(e, id)?;
            let r = rect(&d, index(&a[1])?, index(&a[2])?, index(&a[3])?)?;
            if name == "GetMaximumHeightError" {
                return Ok(Some(Value::F32(error(&d, r))));
            }
            let [x, z, ex, ez, _] = r;
            let (mut lo, mut hi) = (Vec3::splat(f32::MAX), Vec3::splat(f32::MIN));
            for j in z..=ez {
                for i in x..=ex {
                    let p = point(&d, i, j);
                    lo = lo.min(p);
                    hi = hi.max(p);
                }
            }
            Ok(Some(mesh::bounds_value(
                e,
                vm,
                (hi + lo) * 0.5,
                (hi - lo) * 0.5,
            )?))
        });
    }
    on(vm, e, TD, &["UpdatePatchMesh"], 6, false, |e, vm, a| {
        let (id, m) = {
            let w = e.world()?;
            (w.id(&a[0])?, w.id(&a[1])?)
        };
        let d = load(e, id)?;
        let r = rect(&d, index(&a[2])?, index(&a[3])?, index(&a[4])?)?;
        let mut surface = grid(&d, r, bool_arg(&a[5])?)?;
        if !a[6].is_null() {
            replace_indices(vm, &mut surface, &a[6])?;
        }
        e.gfx()?.store_mesh(m, surface);
        Ok(None)
    });
    on(
        vm,
        e,
        TD,
        &["UpdatePatchIndicesFast"],
        2,
        true,
        |e, vm, a| {
            let id = e.world()?.id(&a[0])?;
            let mut m = (*mesh::mesh(e, id)?).clone();
            replace_indices(vm, &mut m, &a[1])?;
            e.gfx()?.store_mesh(id, m);
            Ok(None)
        },
    );
    on(vm, e, TD, &["ComputeDelayedLod"], 0, false, |e, _, a| {
        let id = e.world()?.id(&a[0])?;
        let d = load(e, id)?;
        let limits = patch_extents(&d);
        let mut g = e.gfx()?;
        g.early_terrain.ranges.insert(id, (d.revision, limits));
        for x in g
            .early_terrain
            .objects
            .values_mut()
            .filter(|x| x.data == Some(id))
        {
            x.built = None;
        }
        Ok(None)
    });
    on(vm, e, TD, &["GetBaseMap"], 0, false, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        props::get_object(e, vm, id, "m_SplatDatabase.m_BaseMap").map(Some)
    });
    for name in [
        "RefreshTreeInstances",
        "RefreshTreePrototypes",
        "UpdateDetailPrototypesIfDirty",
        "UpdateUsers",
    ] {
        on(
            vm,
            e,
            TD,
            &[name],
            usize::from(name == "UpdateUsers"),
            false,
            move |e, _, a| {
                let id = e.world()?.id(&a[0])?;
                let flags = if name == "UpdateUsers" {
                    a[1].as_i32()?
                } else {
                    -1
                };
                let mut g = e.gfx()?;
                if flags != 0 {
                    for x in g
                        .early_terrain
                        .objects
                        .values_mut()
                        .filter(|x| x.data == Some(id))
                    {
                        if name != "UpdateDetailPrototypesIfDirty" {
                            x.reload_trees = true;
                        }
                        x.built = None;
                    }
                }
                Ok(None)
            },
        );
    }
    for name in ["IsPatchEmpty", "IsPatchDirty"] {
        on(vm, e, TD, &[name], 2, false, move |e, _, a| {
            let id = e.world()?.id(&a[0])?;
            let (x, z) = (index(&a[1])?, index(&a[2])?);
            let d = load(e, id)?;
            let per = d.detail_resolution.map_or(PATCH, |p| p.1.max(1) as usize);
            if name == "IsPatchDirty" {
                return Ok(boolean(
                    e.gfx()?
                        .early_terrain
                        .dirty
                        .get(&id)
                        .is_some_and(|set| set.contains(&(x, z))),
                ));
            }
            let occupied = d.details.values().any(|(n, grid)| {
                (z.saturating_mul(per)..z.saturating_add(1).saturating_mul(per).min(*n)).any(|j| {
                    (x.saturating_mul(per)..x.saturating_add(1).saturating_mul(per).min(*n))
                        .any(|i| grid[j * n + i] > 0)
                })
            });
            Ok(boolean(!occupied))
        });
    }
}

fn detail_mesh(
    d: &Data,
    patch: Option<(usize, usize)>,
    density: f32,
    viewer: Option<(Vec3, f32)>,
) -> R<MeshData> {
    let mut mesh = MeshData::default();
    let mut triangles = Vec::new();
    let per = d.detail_resolution.map_or(PATCH, |r| r.1.max(1) as usize);
    let mut layers: Vec<_> = d.details.keys().copied().collect();
    layers.sort_unstable();
    for layer in layers {
        let (res, counts) = &d.details[&layer];
        if *res == 0 {
            continue;
        }
        for (i, &count) in counts.iter().enumerate() {
            if count <= 0 {
                continue;
            }
            let (x, z) = (i % res, i / res);
            if patch.is_some_and(|p| p != (x / per, z / per)) {
                continue;
            }
            let amount = (count as f32 * density.clamp(0., 1.)).round() as usize;
            if amount > 32768 {
                return Err(host("terrain detail density exceeds mesh budget"));
            }
            for k in 0..amount {
                let uv = Vec2::new(x as f32 + (k as f32 + 0.5) / amount as f32, z as f32 + 0.5)
                    / *res as f32;
                let p = Vec3::new(uv.x * size(d).x, sample(d, uv.x, uv.y), uv.y * size(d).z);
                if viewer.is_some_and(|(eye, r)| eye.distance_squared(p) > r * r) {
                    continue;
                }
                if mesh.positions.len() >= 262144 {
                    return Err(host("terrain detail vertex budget exceeded"));
                }
                for axis in [Vec3::X, Vec3::Z] {
                    let base = mesh.positions.len() as u32;
                    for (s, t) in [(0., 0.), (0., 1.), (1., 1.), (1., 0.)] {
                        mesh.positions.push(p + axis * (s - 0.5) + Vec3::Y * t);
                        mesh.uv[0].push(Vec4::new(s, t, 0., 0.));
                        mesh.normals.push(Vec3::Y);
                    }
                    triangles.extend([base, base + 1, base + 2, base, base + 2, base + 3]);
                }
            }
        }
    }
    mesh.index_format = i32::from(mesh.positions.len() > 65535);
    mesh.submeshes.push(SubMesh {
        indices: triangles,
        topology: 0,
        base_vertex: 0,
    });
    mesh.recalculate_bounds();
    Ok(mesh)
}
fn read_tree(e: &Engine, vm: &mut Runtime, v: &Value) -> R<(Vec3, i32, f32, f32)> {
    let p = e.layouts.vec3(vm, &tree_field(vm, v, "position")?)?;
    let idx = tree_field(vm, v, "prototypeIndex")?.as_i32()?;
    let scale = |n: &str, key: &str| {
        tree_field(vm, v, n)
            .or_else(|_| tree_field(vm, v, key))
            .and_then(|x| f32_arg(&x))
            .unwrap_or(1.)
    };
    Ok((
        p,
        idx,
        scale("widthScale", "m_WidthScale"),
        scale("heightScale", "m_HeightScale"),
    ))
}
fn refresh(e: &Engine, vm: &mut Runtime, this: &Value) -> R<()> {
    let (reload, id) = with(e, this, |x| (x.reload_trees, x.data))?;
    if reload {
        let items = trees(
            e,
            vm,
            id.ok_or_else(|| host("tree renderer has no TerrainData"))?,
        )?;
        let entries = items
            .iter()
            .map(|item| read_tree(e, vm, item))
            .collect::<R<Vec<_>>>()?;
        with(e, this, |x| {
            x.trees = entries;
            x.reload_trees = false;
        })?;
    }
    Ok(())
}
fn eye(e: &Engine, camera: i32) -> R<Vec3> {
    let w = e.world()?;
    w.world_position(w.transform_of(w.owner(camera)?)?)
}
fn vegetation(vm: &mut Runtime, e: &Shared) {
    on(vm, e, TD, &["GenerateDetailMesh"], 5, false, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        let patch = (index(&a[1])?, index(&a[2])?);
        let mut d = load(e, id)?;
        let extent = e.layouts.vec3(vm, &a[3])?;
        d.scale = extent
            / Vec3::new(
                d.width.saturating_sub(1).max(1) as f32,
                1.,
                d.height.saturating_sub(1).max(1) as f32,
            );
        let mesh = detail_mesh(&d, Some(patch), 1., None)?;
        let m = asset(e, vm, "UnityEngine.Mesh", 43)?;
        let mut gfx = e.gfx()?;
        gfx.store_mesh(m, mesh);
        if let Some(set) = gfx.early_terrain.dirty.get_mut(&id) {
            set.remove(&patch);
        }
        drop(gfx);
        Ok(Some(e.world()?.wrapper(m)?))
    });
    for n in [4, 5] {
        on(vm, e, GRASS, &["Render"], n, false, move |e, vm, a| {
            let x = with(e, &a[0], |x| x.clone())?;
            let cam = e.world()?.id(&a[1])?;
            let (distance, layer, density) = if n == 5 {
                (f32_arg(&a[3])?, a[5].as_i32()?, 1.)
            } else {
                (f32_arg(&a[2])?, a[3].as_i32()?, f32_arg(&a[4])?)
            };
            let d = load(e, data(&x)?)?;
            let m = detail_mesh(
                &d,
                None,
                density,
                Some((eye(e, cam)? - x.position, distance)),
            )?;
            if !m.positions.is_empty() {
                commit(e, vm, &a[0], m)?;
                draw(e, vm, &a[0], cam, layer, None)?;
            }
            Ok(None)
        });
    }
    on(vm, e, TREE, &["InjectTree"], 1, false, |e, vm, a| {
        refresh(e, vm, &a[0])?;
        let v = deref(vm, &a[1])?;
        let item = read_tree(e, vm, &v)?;
        with(e, &a[0], |x| x.trees.push(item))?;
        Ok(None)
    });
    for (name, n, st) in [
        ("RemoveTrees", 3, false),
        ("INTERNAL_CALL_RemoveTrees", 4, true),
    ] {
        on(vm, e, TREE, &[name], n, st, |e, vm, a| {
            refresh(e, vm, &a[0])?;
            let p = e.layouts.vec3(vm, &a[1])?;
            let r = f32_arg(&a[2])?;
            let idx = a[3].as_i32()?;
            let id = with(e, &a[0], |x| data(x))??;
            let extent = size(&load(e, id)?);
            with(e, &a[0], |x| {
                x.trees.retain(|(v, i, _, _)| {
                    let delta = *v * extent + x.position - p;
                    (idx >= 0 && idx != *i) || Vec2::new(delta.x, delta.z).length_squared() > r * r
                })
            })?;
            Ok(None)
        });
    }
    for (method, n) in [
        ("Render", 1),
        ("Render", 3),
        ("Render", 8),
        ("RenderShadowCasters", 4),
        ("RenderShadowCasters", 5),
    ] {
        on(vm, e, TREE, &[method], n, false, move |e, vm, a| {
            refresh(e, vm, &a[0])?;
            let (camera, distance, layer, limit) = if n == 1 || n == 3 {
                let args = deref(vm, &a[n])?;
                let read = |k| super::super::extras::get_field(vm, &args, k);
                (
                    if n == 1 {
                        read("camera")?
                    } else {
                        a[1].clone()
                    },
                    f32_arg(&read("meshTreeDistance")?)?,
                    read("layer")?.as_i32()?,
                    read("maximumMeshTrees")?.as_i32()?,
                )
            } else if n == 8 {
                (
                    a[1].clone(),
                    f32_arg(&a[3])?,
                    a[8].as_i32()?,
                    a[6].as_i32()?,
                )
            } else {
                (
                    a[n - 3].clone(),
                    f32_arg(&a[n - 2])?,
                    a[n].as_i32()?,
                    a[n - 1].as_i32()?,
                )
            };
            let cam = e.world()?.id(&camera)?;
            let eye = eye(e, cam)?;
            let x = with(e, &a[0], |x| x.clone())?;
            let id = data(&x)?;
            let extent = size(&load(e, id)?);
            let mut visible = x
                .trees
                .iter()
                .map(|&(pos, i, w, h)| {
                    let p = pos * extent + x.position;
                    (p.distance_squared(eye), p, i, w, h)
                })
                .filter(|v| v.0 <= distance * distance)
                .collect::<Vec<_>>();
            visible.sort_by(|a, b| a.0.total_cmp(&b.0));
            visible.truncate(limit.max(0) as usize);
            if visible.is_empty() {
                return Ok(None);
            }
            let list = stored_array(e, id, "crysirror:get_treePrototypes")?
                .ok_or_else(|| host("tree instances have no prototypes"))?;
            let prototypes = vm.array_values(&Value::Object(list.object()))?;
            for (_, p, idx, w, h) in visible {
                let proto = prototypes
                    .get(idx as usize)
                    .ok_or_else(|| host("tree prototype index"))?;
                let prefab = super::super::extras::get_field(vm, proto, "m_Prefab")
                    .or_else(|_| super::super::extras::get_field(vm, proto, "prefab"))?;
                let renderer = {
                    let world = e.world()?;
                    let go = world.id(&prefab)?;
                    world
                        .go(go)?
                        .components
                        .iter()
                        .copied()
                        .find(|&i| world.obj(i).is_ok_and(|o| o.class == 23))
                        .ok_or_else(|| host("tree prototype mesh renderer missing"))?
                };
                let Some(mesh) = renderer::renderer_mesh(e, vm, renderer)? else {
                    continue;
                };
                let matrix = Mat4::from_scale_rotation_translation(
                    Vec3::new(w, h, w),
                    glam::Quat::IDENTITY,
                    p,
                );
                if method == "RenderShadowCasters" {
                    e.gfx()?.draw_queue.push(DrawCall {
                        instance: None,
                        shadow_prototype: Some(renderer),
                        mesh,
                        material: None,
                        submesh: 0,
                        layer,
                        camera: Some(cam),
                        matrix,
                    });
                    continue;
                }
                let materials = renderer::shared_materials(e, vm, renderer)?;
                for (submesh, material) in materials.into_iter().enumerate() {
                    e.gfx()?.draw_queue.push(DrawCall {
                        instance: None,
                        shadow_prototype: None,
                        mesh,
                        material,
                        submesh: submesh as i32,
                        layer,
                        camera: Some(cam),
                        matrix,
                    });
                }
            }
            Ok(None)
        });
    }
}

#[test]
fn grid_error_and_detail_follow_height_edits() {
    let mut d = Data {
        width: 33,
        height: 33,
        heights: vec![0.; 33 * 33],
        scale: Vec3::new(2., 8., 3.),
        ..Default::default()
    };
    d.heights[34] = 0.75;
    assert_eq!(patch_count(&d), 5);
    let r = rect(&d, 0, 0, 1).unwrap();
    assert_eq!(error(&d, r), 6.);
    assert!(rect(&d, 2, 0, 0).is_err());
    let m = grid(&d, rect(&d, 0, 0, 0).unwrap(), true).unwrap();
    assert_eq!(m.positions[18], Vec3::new(2., 6., 3.));
    assert_eq!(m.submeshes[0].indices.len(), 1536);
    d.details.insert(0, (2, vec![1, 0, 0, 1]));
    assert_eq!(detail_mesh(&d, None, 1., None).unwrap().positions.len(), 16);
    assert_eq!(
        detail_mesh(&d, None, 1., Some((Vec3::new(16., 0., 24.), 1.)))
            .unwrap()
            .positions
            .len(),
        8
    );
}

struct Splat {
    pixels: crate::native::gfx::Pixels,
    tile: Vec2,
    offset: Vec2,
}

fn bake(
    n: usize,
    size: Vec2,
    layers: &[(usize, Splat)],
    alpha: &(usize, usize, Vec<f32>),
) -> R<Vec<u8>> {
    let (res, count, weights) = alpha;
    if !(1..=4096).contains(&n)
        || *res == 0
        || res.checked_mul(*res).and_then(|v| v.checked_mul(*count)) != Some(weights.len())
    {
        return Err(host("invalid terrain basemap dimensions"));
    }
    let mut rgba = vec![0; n * n * 4];
    for y in 0..n {
        for x in 0..n {
            let uv = Vec2::new(x as f32 + 0.5, y as f32 + 0.5) / n as f32;
            let i = ((y * res / n) * res + x * res / n) * count;
            let mut color = Vec3::ZERO;
            for (channel, s) in layers {
                let weight = weights[i + channel].clamp(0., 1.);
                if weight <= 0. {
                    continue;
                }
                let tex = &s.pixels;
                let st = (uv * size + s.offset) / s.tile;
                let u =
                    ((st.x.rem_euclid(1.) * tex.width as f32) as usize).min(tex.width as usize - 1);
                let v = ((st.y.rem_euclid(1.) * tex.height as f32) as usize)
                    .min(tex.height as usize - 1);
                let pos = (v * tex.width as usize + u) * 4;
                color += Vec3::new(
                    tex.rgba[pos] as f32,
                    tex.rgba[pos + 1] as f32,
                    tex.rgba[pos + 2] as f32,
                ) * weight;
            }
            let j = (y * n + x) * 4;
            rgba[j..j + 3].copy_from_slice(&color.to_array().map(|v| v.round() as u8));
            rgba[j + 3] = 255;
        }
    }
    Ok(rgba)
}

pub(super) fn base_map(
    e: &Engine,
    vm: &mut Runtime,
    id: i32,
    alpha: (usize, usize, Vec<f32>),
) -> R<()> {
    let mut layers = Vec::new();
    let mut add = |v: Value, i: usize, tile: Vec2, offset: Vec2| -> R<()> {
        if i >= alpha.1 || v.is_null() {
            return Ok(());
        }
        let tex = e.world()?.id(&v)?;
        let pixels = material::cpu_pixels(e, tex)?;
        if pixels.width == 0
            || pixels.height == 0
            || pixels.rgba.len() != pixels.width as usize * pixels.height as usize * 4
        {
            return Err(host("invalid terrain splat texture"));
        }
        layers.push((
            i,
            Splat {
                pixels,
                tile: tile.max(Vec2::splat(1e-5)),
                offset,
            },
        ));
        Ok(())
    };
    if let Some(stored) = stored_array(e, id, "crysirror:get_splatPrototypes")? {
        for (i, v) in vm
            .array_values(&Value::Object(stored.object()))?
            .iter()
            .enumerate()
        {
            let obj = v.as_object()?;
            let texture = vm.get_field(obj, "m_Texture")?;
            let tile = vm.get_field(obj, "m_TileSize")?;
            let tile = e.layouts.vec2(vm, &tile)?;
            let offset = vm.get_field(obj, "m_TileOffset")?;
            let offset = e.layouts.vec2(vm, &offset)?;
            add(texture, i, tile, offset)?;
        }
    } else {
        let (f, file) = props::component_fields(e, id)?;
        if let Some(managed::Value::Array(splats)) = props::field(&f, "m_SplatDatabase.m_Splats") {
            for (i, v) in splats.iter().enumerate() {
                let managed::Value::Struct(s) = v else {
                    continue;
                };
                let tex = props::resolve_pointer(
                    e,
                    vm,
                    file,
                    s.pptr("m_Texture").or_else(|| s.pptr("texture")),
                )?;
                let pair = |name, alt, d| {
                    props::floats(s.get(name).or_else(|| s.get(alt)), 2)
                        .map_or(d, |x| Vec2::new(x[0], x[1]))
                };
                add(
                    tex,
                    i,
                    pair("m_TileSize", "tileSize", Vec2::splat(15.)),
                    pair("m_TileOffset", "tileOffset", Vec2::ZERO),
                )?;
            }
        }
    }
    if layers.is_empty() {
        return Ok(());
    }
    let n = props::get_num(e, id, "m_SplatDatabase.m_BaseMapResolution", alpha.0 as f64)? as usize;
    let s = size(&load(e, id)?);
    let pixels = bake(n, Vec2::new(s.x, s.z), &layers, &alpha)?;
    let old = props::object_id(e, vm, id, "m_SplatDatabase.m_BaseMap")?;
    let texture = if let Some(t) =
        old.filter(|t| material::texture_size(e, *t).ok() == Some((n as i32, n as i32)))
    {
        t
    } else {
        let ty = e.managed_type(vm, "UnityEngine.Texture2D")?;
        let obj = Value::Object(vm.new_object(&ty)?);
        let t = material::create_texture(e, vm, &obj, n as i32, n as i32, 4)?;
        props::set_object(e, id, "m_SplatDatabase.m_BaseMap", &obj)?;
        t
    };
    let materials = {
        let mut g = e.gfx()?;
        let revision = g.revision();
        g.textures.insert(
            texture,
            crate::native::gfx::Pixels {
                width: n as u32,
                height: n as u32,
                rgba: pixels.into(),
                revision,
            },
        );
        g.early_terrain
            .objects
            .values()
            .filter(|x| x.data == Some(id))
            .filter_map(|x| x.material)
            .collect::<Vec<_>>()
    };
    for mat in materials {
        material::update_material(e, vm, mat, |m| {
            let slot = m.textures.entry("_MainTex".into()).or_default();
            slot.texture = Some(texture);
            slot.scale = Vec2::ONE;
        })?;
    }
    Ok(())
}

#[test]
fn splat_weights_change_pixels() {
    let layer = |i, bytes: [u8; 4]| {
        (
            i,
            Splat {
                pixels: crate::native::gfx::Pixels {
                    width: 1,
                    height: 1,
                    rgba: bytes.to_vec().into(),
                    revision: 0,
                },
                tile: Vec2::ONE,
                offset: Vec2::ZERO,
            },
        )
    };
    let layers = [layer(0, [240, 0, 0, 255]), layer(1, [0, 80, 0, 255])];
    let pixels = bake(
        2,
        Vec2::ONE,
        &layers,
        &(2, 2, vec![1., 0., 0., 1., 0.25, 0.75, 0.5, 0.5]),
    )
    .unwrap();
    assert_eq!(
        pixels,
        [
            240, 0, 0, 255, 0, 80, 0, 255, 60, 60, 0, 255, 120, 40, 0, 255
        ]
    );
}

#[test]
fn adjacent_tiles_share_normals_and_address_lightmap_texel_centers() {
    let left = Data {
        width: 3,
        height: 3,
        heights: vec![0.; 9],
        scale: Vec3::ONE,
        ..Default::default()
    };
    let mut right = left.clone();
    for row in right.heights.chunks_mut(3) {
        row[1] = 1.;
    }
    let mut a = grid(&left, [0, 0, 2, 2, 1], true).unwrap();
    let mut b = grid(&right, [0, 0, 2, 2, 2], true).unwrap();
    tile_attributes(&mut a, &left, [None, None, Some(&right), None], 4);
    tile_attributes(&mut b, &right, [Some(&left), None, None, None], 0);
    assert_eq!(a.normals[2], b.normals[0]);
    assert!(a.normals[2].x < -0.4);
    assert_eq!(a.uv[1][0].x, 0.125);
    assert_eq!(a.uv[1][8].y, 0.875);
    assert_eq!(a.uv[0][8].y, 1.);
    assert!(b.uv[1].is_empty());
}
