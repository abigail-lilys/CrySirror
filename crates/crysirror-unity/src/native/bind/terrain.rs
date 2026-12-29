// SPDX-License-Identifier: MPL-2.0
//! Terrain and TerrainData. The heightmap (`m_Heightmap.m_Heights`, 16-bit
//! samples over 32766), the splat alpha textures and the detail patches
//! are read from the serialized asset on first use; edits through the
//! managed API keep a per-asset copy that later queries observe.
//! `SampleHeight` interpolates the same triangle split as Unity's
//! heightmap (bilinear per cell) relative to the terrain position.
use super::{on, props};
use crate::managed;
use crate::native::world::{self, Kind};
use crate::native::{Engine, R, Shared, host};
use crysirror_dotnet::clr::{Runtime, Value};
use glam::Vec3;
use std::collections::HashMap;
use std::sync::Mutex;

mod legacy;
mod scatter;
mod surface;
#[cfg(test)]
mod prototype_tests;
pub(crate) mod early;

const T: &str = "UnityEngine.Terrain";
const TD: &str = "UnityEngine.TerrainData";
const CLASS_TERRAIN: i32 = 218;
const CLASS_TERRAIN_DATA: i32 = 156;
const HEIGHT_SCALE: f32 = 32766.0;

#[derive(Clone, Default)]
pub(crate) struct Data {
    revision: u64,
    width: usize,
    height: usize,
    heights: Vec<f32>,
    scale: Vec3,
    alpha: Option<(usize, usize, Vec<f32>)>,
    details: HashMap<usize, (usize, Vec<i32>)>,
    detail_resolution: Option<(i32, i32)>,
    /// Holes by heightmap cell (true = hole); empty means no holes.
    holes: Vec<bool>,
}

fn neighbors() -> R<std::sync::MutexGuard<'static, HashMap<i32, [Option<i32>; 4]>>> {
    static N: std::sync::OnceLock<Mutex<HashMap<i32, [Option<i32>; 4]>>> = std::sync::OnceLock::new();
    N.get_or_init(Default::default).lock().map_err(|_| host("terrain neighbors lock"))
}

fn load(e: &Engine, id: i32) -> R<Data> {
    if let Some(d) = e.gfx()?.terrain_data.get(&id) {
        return Ok(d.clone());
    }
    let (f, _) = props::component_fields(e, id)?;
    let hm = props::field(&f, "m_Heightmap");
    let hm = match hm { Some(managed::Value::Struct(s)) => s.clone(), _ => managed::Fields::default() };
    let width = props::num(props::field(&hm, "m_Width")).or_else(|| props::num(props::field(&hm, "m_Resolution"))).unwrap_or(33.0) as usize;
    let height = props::num(props::field(&hm, "m_Height")).or_else(|| props::num(props::field(&hm, "m_Resolution"))).unwrap_or(33.0) as usize;
    if width > 8193 || height > 8193 || width == 0 || height == 0 {
        return Err(host("terrain heightmap dimensions outside the supported range"));
    }
    let heights = match props::field(&hm, "m_Heights") {
        Some(managed::Value::Array(v)) => v.iter().map(|x| props::num(Some(x)).unwrap_or(0.0) as f32 / HEIGHT_SCALE).collect(),
        Some(managed::Value::Bytes(b)) => b.chunks_exact(2).map(|c| f32::from(i16::from_le_bytes([c[0], c[1]])) / HEIGHT_SCALE).collect(),
        _ => vec![0.0; width * height],
    };
    if heights.len() != width * height {
        return Err(host("terrain height sample count does not match dimensions"));
    }
    let scale = props::floats(props::field(&hm, "m_Scale"), 3).map_or(Vec3::ONE, |s| Vec3::new(s[0], s[1], s[2]));
    let holes = surface::decode_holes(&hm, width, height)?;
    let data = Data { width, height, heights, scale, holes, ..Default::default() };
    e.gfx()?.terrain_data.insert(id, data.clone());
    Ok(data)
}

fn update(e: &Engine, id: i32, f: impl FnOnce(&mut Data)) -> R<()> {
    if !e.gfx()?.terrain_data.contains_key(&id) { load(e, id)?; }
    if let Some(d) = e.gfx()?.terrain_data.get_mut(&id) {
        f(d);
        d.revision = d.revision.wrapping_add(1);
    }
    Ok(())
}

fn size(d: &Data) -> Vec3 {
    Vec3::new(d.scale.x * (d.width.max(2) - 1) as f32, d.scale.y, d.scale.z * (d.height.max(2) - 1) as f32)
}

fn sample(d: &Data, u: f32, v: f32) -> f32 {
    if d.width == 0 || d.height == 0 || d.heights.is_empty() {
        return 0.0;
    }
    let x = (u.clamp(0.0, 1.0) * (d.width - 1) as f32).min((d.width - 1) as f32);
    let z = (v.clamp(0.0, 1.0) * (d.height - 1) as f32).min((d.height - 1) as f32);
    let (x0, z0) = (x.floor() as usize, z.floor() as usize);
    let (x1, z1) = ((x0 + 1).min(d.width - 1), (z0 + 1).min(d.height - 1));
    let (fx, fz) = (x - x0 as f32, z - z0 as f32);
    let h = |x: usize, z: usize| d.heights.get(z * d.width + x).copied().unwrap_or(0.0);
    let (a, b, c, dd) = (h(x0, z0), h(x1, z0), h(x0, z1), h(x1, z1));
    // Two triangles per cell, split along the (x0,z0)-(x1,z1) diagonal.
    let n = if fx > fz { a + (b - a) * fx + (dd - b) * fz } else { a + (dd - c) * fx + (c - a) * fz };
    n * d.scale.y
}

/// Size of a TerrainData (x, height scale, z).
pub(crate) fn data_size(e: &Engine, id: i32) -> R<Vec3> {
    Ok(size(&load(e, id)?))
}

/// Heightmap triangles of a TerrainData in terrain-local space for NavMesh
/// building, sampled at about `spacing` (at least every heightmap texel).
pub(crate) fn navmesh_triangles(e: &Engine, id: i32, spacing: f32) -> R<Vec<[Vec3; 3]>> {
    let d = load(e, id)?;
    let (w, h) = (d.width.max(2), d.height.max(2));
    let texel = d.scale.x.min(d.scale.z).max(1e-4);
    let step = ((spacing / texel).floor() as usize).max(1);
    let at = |x: usize, z: usize| {
        let (x, z) = (x.min(w - 1), z.min(h - 1));
        Vec3::new(x as f32 * d.scale.x, d.heights.get(z * d.width + x).copied().unwrap_or(0.) * d.scale.y, z as f32 * d.scale.z)
    };
    let mut out = Vec::new();
    let mut z = 0;
    while z + 1 < h {
        let z1 = (z + step).min(h - 1);
        let mut x = 0;
        while x + 1 < w {
            let x1 = (x + step).min(w - 1);
            let (a, b, c, dd) = (at(x, z), at(x1, z), at(x, z1), at(x1, z1));
            // The (x0,z0)-(x1,z1) diagonal of `sample`, both faces up.
            out.push([a, dd, b]);
            out.push([a, c, dd]);
            x = x1;
        }
        z = z1;
    }
    Ok(out)
}

fn lightmap_index(i: i32) -> i32 {
    if (0..65535).contains(&i) {i} else {-1}
}

fn terrain_data(e: &Engine, vm: &mut Runtime, terrain: i32) -> R<Option<i32>> {
    props::object_id(e, vm, terrain, "m_TerrainData")
}

fn float_2d(vm: &mut Runtime, rows: usize, cols: usize, values: Vec<f32>) -> R<Value> {
    let elements = values.into_iter().map(Value::F32).collect();
    Ok(Value::Object(vm.new_md_array(crysirror_dotnet::clr::TypeHandle::builtin(12), &[rows, cols], elements)?))
}

/// Quads per patch side for patch extents and LOD error tables.
const PATCH: usize = 16;

/// Script overrides of patch extents and height errors.
fn patches(d: &Data) -> (usize, usize) {
    ((d.width.saturating_sub(1) / PATCH).max(1), (d.height.saturating_sub(1) / PATCH).max(1))
}

/// Normalized min/max height of each patch, row-major.
fn patch_extents(d: &Data) -> Vec<(f32, f32)> {
    let (px, pz) = patches(d);
    let mut out = Vec::with_capacity(px * pz);
    for j in 0..pz {
        for i in 0..px {
            let (mut lo, mut hi) = (f32::MAX, f32::MIN);
            for z in j * PATCH..=((j + 1) * PATCH).min(d.height.saturating_sub(1)) {
                for x in i * PATCH..=((i + 1) * PATCH).min(d.width.saturating_sub(1)) {
                    let h = d.heights.get(z * d.width + x).copied().unwrap_or(0.0);
                    lo = lo.min(h);
                    hi = hi.max(h);
                }
            }
            out.push(if lo <= hi { (lo, hi) } else { (0.0, 0.0) });
        }
    }
    out
}

fn install_rest(vm: &mut Runtime, e: &Shared) {
    fn me(e: &Engine, a: &[Value]) -> R<i32> { e.world()?.id(&a[0]) }
    // The 2019.4 player's limits per BoundaryValueType.
    on(vm, e, TD, &["GetBoundaryValue"], 1, true, |_, _, a| {
        const LIMITS: [i32; 9] = [4097, 8, 128, 16384, 16, 16, 2048, 16, 2048];
        Ok(Some(Value::I32(usize::try_from(a[0].as_i32()?).ok().and_then(|i| LIMITS.get(i)).copied().unwrap_or(0))))
    });
    on(vm, e, TD, &["GetPatchMinMaxHeights"], 0, false, |e, vm, a| {
        let id = me(e, a)?;
        let stored = e.gfx()?.early_terrain.overrides.get(&(id, "patchExtents")).cloned();
        let list = match stored {
            Some(v) => v.chunks_exact(2).map(|c| (c[0], c[1])).collect(),
            None => {
                let d = load(e, id)?;
                e.gfx()?.early_terrain.ranges.get(&id)
                    .filter(|(revision, _)| *revision == d.revision)
                    .map_or_else(|| patch_extents(&d), |(_, limits)| limits.clone())
            },
        };
        let ty = e.managed_type(vm, "UnityEngine.PatchExtents")?;
        let mut items = Vec::with_capacity(list.len());
        for (lo, hi) in list {
            items.push(super::text::make_struct(e, vm, "UnityEngine.PatchExtents", &[("m_min", Value::F32(lo)), ("m_max", Value::F32(hi))])?);
        }
        Ok(Some(Value::Object(vm.new_array(ty, items)?)))
    });
    on(vm, e, TD, &["OverrideMinMaxPatchHeights"], 1, false, |e, vm, a| {
        let id = me(e, a)?;
        let items = if a[1].is_null() { Vec::new() } else { vm.array_values(&a[1])? };
        let mut flat = Vec::with_capacity(items.len() * 2);
        for v in &items {
            flat.push(crate::native::math::f32_arg(&super::extras::get_field(vm, v, "m_min")?)?);
            flat.push(crate::native::math::f32_arg(&super::extras::get_field(vm, v, "m_max")?)?);
        }
        e.gfx()?.early_terrain.overrides.insert((id, "patchExtents"), flat);
        Ok(None)
    });
    // Per-patch LOD error: the patch's height range in world units.
    on(vm, e, TD, &["GetMaximumHeightError"], 0, false, |e, vm, a| {
        let id = me(e, a)?;
        let stored = e.gfx()?.early_terrain.overrides.get(&(id, "heightError")).cloned();
        let list = match stored {
            Some(v) => v,
            None => {
                let d = load(e, id)?;
                patch_extents(&d).into_iter().map(|(lo, hi)| (hi - lo) * size(&d).y).collect()
            }
        };
        let ty = vm.builtin("System.Single");
        Ok(Some(Value::Object(vm.new_array(ty, list.into_iter().map(Value::F32).collect())?)))
    });
    on(vm, e, TD, &["OverrideMaximumHeightError"], 1, false, |e, vm, a| {
        let id = me(e, a)?;
        let v = if a[1].is_null() { Vec::new() } else { vm.array_values(&a[1])?.iter().map(|x| crate::native::math::f32_arg(x)).collect::<R<Vec<_>>>()? };
        e.gfx()?.early_terrain.overrides.insert((id, "heightError"), v);
        Ok(None)
    });
    // GPU textures of the hole map are not kept: null.
    on(vm, e, TD, &["GetHolesTexture", "GetCompressedHolesTexture"], 0, false, |_, _, _| Ok(Some(Value::Null)));
    // Copy the active RenderTexture's red channel into the heightmap
    // (heights are stored at half scale, as in the player's R16 texture).
    on(vm, e, TD, &["Internal_CopyActiveRenderTextureToHeightmap_Injected"], 4, false, |e, vm, a| {
        let id = me(e, a)?;
        let rect = crate::native::math::deref(vm, &a[1])?;
        let g = |n: &str| super::extras::get_field(vm, &rect, n).and_then(|v| v.as_i32());
        let (rx, ry, rw, rh) = (g("m_XMin")?, g("m_YMin")?, g("m_Width")?, g("m_Height")?);
        let (dx, dy) = (a[2].as_i32()?, a[3].as_i32()?);
        copy_active(e, id, (rx, ry, rw, rh), (dx, dy), false)?;
        Ok(None)
    });
    on(vm, e, TD, &["Internal_CopyActiveRenderTextureToHoles_Injected"], 4, false, |e, vm, a| {
        let id = me(e, a)?;
        let rect = crate::native::math::deref(vm, &a[1])?;
        let g = |n: &str| super::extras::get_field(vm, &rect, n).and_then(|v| v.as_i32());
        let (rx, ry, rw, rh) = (g("m_XMin")?, g("m_YMin")?, g("m_Width")?, g("m_Height")?);
        let (dx, dy) = (a[2].as_i32()?, a[3].as_i32()?);
        copy_active(e, id, (rx, ry, rw, rh), (dx, dy), true)?;
        Ok(None)
    });
    // A new GameObject with Terrain and TerrainCollider sharing the data.
    on(vm, e, T, &["CreateTerrainGameObject"], 1, true, |e, vm, a| {
        let go_ty = e.managed_type(vm, "UnityEngine.GameObject")?;
        let go = vm.new_object(&go_ty)?;
        let _root = vm.root(go)?;
        let string = vm.builtin("System.String");
        let ctor = vm.find_method_by_signature(&go_ty, ".ctor", &[string])?;
        let name = Value::Object(vm.string("Terrain")?);
        vm.invoke(ctor, &[Value::Object(go), name])?;
        let add = vm.find_method(go_ty.assembly, "UnityEngine.GameObject", "AddComponent", 1)?;
        for (ty, setter) in [("UnityEngine.Terrain", "set_terrainData"), ("UnityEngine.TerrainCollider", "set_terrainData")] {
            let t = e.managed_type(vm, ty)?;
            let type_object = vm.type_object(&t)?;
            let c = vm.invoke(add.clone(), &[Value::Object(go), Value::Object(type_object)])?.ok_or_else(|| host("AddComponent"))?;
            let m = vm.find_method(t.assembly, ty, setter, 1)?;
            vm.invoke(m, &[c, a[0].clone()])?;
        }
        Ok(Some(Value::Object(go)))
    });
    if e.unity_version.starts_with("5.0.") || e.unity_version.starts_with("5.1.") {
        // Win64 5.0.4f1 Terrain::ShiftLightmapIndex 0x5419d0. Decode
        // 0xffff as -1 *before* adding the signed scene offset.
        on(vm,e,T,&["get_lightmapIndex"],0,false,|e,_,a|{
            let id=e.world()?.id(&a[0])?;
            let idx=props::with_fields(e,id,|f,_|props::num(props::field(f,"m_LightmapIndex")).unwrap_or(-1.) as i32)?;
            Ok(Some(Value::I32(lightmap_index(idx))))
        });
        for name in ["set_lightmapIndex","ShiftLightmapIndex"] {
            on(vm,e,T,&[name],1,false,move|e,_,a|{
                let id=e.world()?.id(&a[0])?;
                let arg=a[1].as_i32()?;
                props::update_fields(e,id,|f|{
                    let idx=if name=="ShiftLightmapIndex" {
                        let old=props::num(props::field(f,"m_LightmapIndex")).unwrap_or(-1.) as i32;
                        lightmap_index(old).wrapping_add(arg)
                    } else {arg};
                    let raw=lightmap_index(idx) as u16;
                    props::set_field(f,"m_LightmapIndex",managed::Value::Int(i64::from(raw)));
                })?;
                Ok(None)
            });
        }
    }
    on(vm, e, T, &["GetTerrainDataInternal"], 0, false, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        let data = terrain_data(e, vm, id)?;
        Ok(Some(e.world()?.wrapper_opt(data)))
    });
    props::table(vm,e,T,&[("reflectionProbeUsage","m_ReflectionProbeUsage",props::P::Int(1))]);
    on(vm, e, T, &["GetClosestReflectionProbes", "GetClosestReflectionProbesInternal"], 1, false, |e, vm, a| {
        let id=e.world()?.id(&a[0])?;
        if let Some(data)=terrain_data(e,vm,id)? {
            let extent=data_size(e,data)?*0.5;
            let origin={let w=e.world()?;w.world_position(w.transform_of(w.owner(id)?)?)?};
            super::renderer::closest_probes(e,vm,id,(origin+extent,extent),&a[1])?;
        } else { vm.list_assign(a[1].as_object()?,Vec::new())?; }
        Ok(None)
    });
}

fn copy_active(e: &Engine, id: i32, (rx, ry, rw, rh): (i32, i32, i32, i32), (dx, dy): (i32, i32), holes: bool) -> R<()> {
    let Some(rt) = e.gfx()?.active_render_texture else { return Err(host("no active RenderTexture to copy from")) };
    let px = e.gfx()?.textures.get(&rt).cloned().ok_or_else(|| host("active RenderTexture has no pixels"))?;
    let d = load(e, id)?;
    let (w, h) = (px.width as i32, px.height as i32);
    update(e, id, |d| {
        let cols = d.width.saturating_sub(usize::from(holes));
        let rows = d.height.saturating_sub(usize::from(holes));
        if holes && d.holes.len() != cols * rows {
            d.holes = vec![false; cols * rows];
        }
        for j in 0..rh.max(0) {
            for i in 0..rw.max(0) {
                let (sx, sy) = (rx + i, ry + j);
                let (tx, ty) = (dx + i, dy + j);
                if sx < 0 || sy < 0 || sx >= w || sy >= h || tx < 0 || ty < 0 || tx as usize >= cols || ty as usize >= rows {
                    continue;
                }
                // Pixel rows are stored top first; y counts from the bottom.
                let at = (((h - 1 - sy) * w + sx) * 4) as usize;
                let r = f32::from(px.rgba[at]) / 255.0;
                let k = ty as usize * cols + tx as usize;
                if holes {
                    d.holes[k] = r < 0.5;
                } else {
                    d.heights[k] = (r * 65535.0 / HEIGHT_SCALE).min(1.0);
                }
            }
        }
    })?;
    let _ = d;
    Ok(())
}

pub(super) fn install(vm: &mut Runtime, e: &Shared, arrays: Option<&super::mesh::ArrayCapsule>) {
    scatter::install(vm, e, arrays);
    install_rest(vm, e);
    legacy::install(vm, e);
    fn me(e: &Engine, a: &[Value]) -> R<i32> { e.world()?.id(&a[0]) }
    // ---- Terrain ----
    on(vm, e, T, &["get_activeTerrains"], 0, true, |e, vm, _| {
        let ids: Vec<i32> = {
            let w = e.world()?;
            w.order.iter().copied().filter(|&id| w.obj(id).is_ok_and(|o| o.class == CLASS_TERRAIN)
                && w.owner(id).is_ok_and(|g| w.active_in_hierarchy(g))).collect()
        };
        let ty = e.managed_type(vm, T)?;
        let values = { let w = e.world()?; ids.iter().map(|&id| w.wrapper(id)).collect::<R<Vec<_>>>()? };
        Ok(Some(Value::Object(vm.new_array(ty, values)?)))
    });
    on(vm, e, T, &["GetPosition_Injected"], 1, false, |e, vm, a| {
        let p = { let w = e.world()?; let tr = w.transform_of(w.owner(me(e, a)?)?)?; w.world_position(tr)? };
        e.layouts.put_vec3(vm, &a[1], p)?;
        Ok(None)
    });
    on(vm, e, T, &["SampleHeight_Injected"], 1, false, |e, vm, a| {
        let id = me(e, a)?;
        let at = e.layouts.vec3(vm, &a[1])?;
        let Some(td) = terrain_data(e, vm, id)? else { return Ok(Some(Value::F32(0.0))) };
        let origin = { let w = e.world()?; let tr = w.transform_of(w.owner(id)?)?; w.world_position(tr)? };
        let d = load(e, td)?;
        let s = size(&d);
        let local = at - origin;
        Ok(Some(Value::F32(sample(&d, local.x / s.x.max(1e-6), local.z / s.z.max(1e-6)))))
    });
    on(vm, e, T, &["SetNeighbors"], 4, false, |e, _, a| {
        let id = me(e, a)?;
        let w = e.world()?;
        let n = [w.try_id(&a[1]), w.try_id(&a[2]), w.try_id(&a[3]), w.try_id(&a[4])];
        drop(w);
        neighbors()?.insert(id, n);
        Ok(None)
    });
    // Rendering re-reads the heightmap every frame; there is nothing to flush.
    on(vm, e, T, &["Flush"], 0, false, |_, _, _| Ok(None));
    on(vm, e, T, &["SetSplatMaterialPropertyBlock"], 1, false, |e, vm, a| {
        let id = me(e, a)?;
        let data = if a[1].is_null() { None } else { Some(super::renderer::block(e, vm, &a[1])?.1) };
        let mut g = e.gfx()?;
        match data { Some(d) => { g.property_blocks.insert((id, -1), std::sync::Arc::new(d)); } None => { g.property_blocks.remove(&(id, -1)); } }
        Ok(None)
    });
    on(vm, e, T, &["Internal_GetSplatMaterialPropertyBlock"], 1, false, |e, vm, a| {
        let id = me(e, a)?;
        let data = e.gfx()?.property_blocks.get(&(id, -1)).map(|b| (**b).clone()).unwrap_or_default();
        let p = super::renderer::block_ptr(vm, &a[1])?;
        e.native_set(p, super::values::NativeValue::Block(data))?;
        Ok(None)
    });

    // ---- TerrainData ----
    let create = |e: &Engine, vm: &mut Runtime, a: &[Value]| -> R<Option<Value>> {
        if e.world()?.try_id(&a[0]).is_some() {
            return Ok(None);
        }
        let ty = vm.runtime_type(&a[0])?;
        let mut w = e.world()?;
        let id = w.allocate_id(false);
        let mut fields = managed::Fields::default();
        props::set_field(&mut fields, "m_Heightmap", managed::Value::Struct(managed::Fields(vec![
            ("m_Width".into(), managed::Value::Int(33)),
            ("m_Height".into(), managed::Value::Int(33)),
            ("m_Scale".into(), managed::Value::Floats(vec![1.0, 1.0, 1.0])),
        ])));
        w.insert(vm, id, a[0].as_object()?, CLASS_TERRAIN_DATA, ty, String::new(), Kind::Asset(world::Asset { source: None, fields: Some(fields) }))?;
        Ok(None)
    };
    on(vm, e, TD, &["Internal_Create"], 1, true, create);
    if (2..=5).contains(&super::generated_wrappers::release(&e.unity_version)) {
        on(vm, e, TD, &["Internal_Create"], 1, false, move |e, vm, a| create(e, vm, &a[1..]));
        early::install(vm, e);
    }
    on(vm, e, TD, &["Internal_GetHeights"], 4, false, |e, vm, a| {
        let d = load(e, me(e, a)?)?;
        let (x, y, w, h) = (a[1].as_i32()?.max(0) as usize, a[2].as_i32()?.max(0) as usize, a[3].as_i32()?.max(0) as usize, a[4].as_i32()?.max(0) as usize);
        if x + w > d.width || y + h > d.height {
            return Err(host("TerrainData.GetHeights region outside the heightmap"));
        }
        let mut out = Vec::with_capacity(w * h);
        for row in y..y + h {
            out.extend_from_slice(&d.heights[row * d.width + x..row * d.width + x + w]);
        }
        float_2d(vm, h, w, out)
    }.map(Some));
    on(vm, e, TD, &["Internal_SetHeights"], 5, false, |e, vm, a| {
        let id = me(e, a)?;
        load(e, id)?;
        let (x, y) = (a[1].as_i32()?.max(0) as usize, a[2].as_i32()?.max(0) as usize);
        let (dims, values) = vm.array_dims(&a[5])?;
        let (h, w) = (dims.first().copied().unwrap_or(0), dims.get(1).copied().unwrap_or(0));
        let values = scatter::height_samples(e, &values)?;
        update(e, id, |d| for row in 0..h {
            for col in 0..w {
                if y + row < d.height && x + col < d.width {
                    d.heights[(y + row) * d.width + x + col] = values[row * w + col];
                }
            }
        })?;
        Ok(None)
    });
    on(vm, e, TD, &["GetInterpolatedNormal_Injected"], 3, false, |e, vm, a| {
        let d = load(e, me(e, a)?)?;
        let (u, v) = (crate::native::math::f32_arg(&a[1])?, crate::native::math::f32_arg(&a[2])?);
        e.layouts.put_vec3(vm, &a[3], surface::normal(&d, u, v))?;
        Ok(None)
    });
    // ---- Alphamaps: layer weights in the RGBA of the splat alpha textures ----
    fn alphamaps(e: &Engine, vm: &mut Runtime, id: i32) -> R<(usize, usize, Vec<f32>)> {
        if let Some(a) = load(e, id)?.alpha {
            return Ok(a);
        }
        let (f, _) = props::component_fields(e, id)?;
        let textures: Vec<Value> = match props::field(&f, "m_SplatDatabase.m_AlphaTextures") {
            Some(managed::Value::Array(v)) => v.clone().into_iter().filter_map(|p| match p { managed::Value::PPtr(_) => Some(p), _ => None }).map(|_| Value::Null).collect(),
            _ => Vec::new(),
        };
        let _ = textures;
        let ids: Vec<i32> = {
            let count = match props::field(&f, "m_SplatDatabase.m_AlphaTextures") { Some(managed::Value::Array(v)) => v.len(), _ => 0 };
            (0..count).filter_map(|i| props::object_id(e, vm, id, &format!("m_SplatDatabase.m_AlphaTextures.{i}")).ok().flatten()).collect()
        };
        let resolution = props::num(props::field(&f, "m_SplatDatabase.m_AlphamapResolution")).unwrap_or(512.0) as usize;
        let layers = match props::field(&f, "m_SplatDatabase.m_TerrainLayers").or_else(|| props::field(&f, "m_SplatDatabase.m_Splats")) {
            Some(managed::Value::Array(v)) => v.len(),
            _ => ids.len() * 4,
        }.max(1);
        let layers = if let Some(root) = stored_array(e,id,"crysirror:get_splatPrototypes")? {
            vm.array_values(&Value::Object(root.object()))?.len().max(1)
        } else {layers};
        let len = resolution.checked_mul(resolution).and_then(|n| n.checked_mul(layers))
            .filter(|&n| n > 0 && n <= 64*1024*1024).ok_or_else(||host("terrain alpha map dimensions exceed limit"))?;
        let mut out = vec![0f32; len];
        for (t, tex) in ids.iter().enumerate() {
            let Some(px) = super::material::pixels(e, *tex)? else { continue };
            for y in 0..resolution.min(px.height as usize) {
                for x in 0..resolution.min(px.width as usize) {
                    for c in 0..4 {
                        let layer = t * 4 + c;
                        if layer < layers {
                            out[(y * resolution + x) * layers + layer] = f32::from(px.rgba[(y * px.width as usize + x) * 4 + c]) / 255.0;
                        }
                    }
                }
            }
        }
        update(e, id, |d| d.alpha = Some((resolution, layers, out.clone())))?;
        Ok((resolution, layers, out))
    }
    if matches!(e.unity_version.split('.').next(), Some("2" | "3" | "4")) {
        on(vm, e, TD, &["RecalculateBaseMapIfDirty", "RecalculateBasemapIfDirty"], 0, false, |e, vm, a| {
            let id = me(e, a)?;
            if e.gfx()?.early_terrain.base_dirty.contains(&id)
                || props::object_id(e,vm,id,"m_SplatDatabase.m_BaseMap")?.is_none() {
                let alpha = alphamaps(e, vm, id)?;
                early::base_map(e, vm, id, alpha)?;
                e.gfx()?.early_terrain.base_dirty.remove(&id);
            }
            Ok(None)
        });
        on(vm, e, TD, &["SetBaseMapDirty"], 0, false, |e, _, a| {
            let id = me(e,a)?;
            e.gfx()?.early_terrain.base_dirty.insert(id);
            Ok(None)
        });
    }
    on(vm, e, TD, &["Internal_GetAlphamaps"], 4, false, |e, vm, a| {
        let id = me(e, a)?;
        let (res, layers, data) = alphamaps(e, vm, id)?;
        let (x, y, w, h) = (a[1].as_i32()?.max(0) as usize, a[2].as_i32()?.max(0) as usize, a[3].as_i32()?.max(0) as usize, a[4].as_i32()?.max(0) as usize);
        let mut out = Vec::with_capacity(w * h * layers);
        for row in y..y + h {
            for col in x..x + w {
                for l in 0..layers {
                    out.push(Value::F32(if row < res && col < res { data[(row * res + col) * layers + l] } else { 0.0 }));
                }
            }
        }
        Ok(Some(Value::Object(vm.new_md_array(crysirror_dotnet::clr::TypeHandle::builtin(12), &[h, w, layers], out)?)))
    });
    on(vm, e, TD, &["Internal_SetAlphamaps"], 5, false, |e, vm, a| {
        let id = me(e, a)?;
        let (res, layers, _) = alphamaps(e, vm, id)?;
        let (x, y) = (a[1].as_i32()?.max(0) as usize, a[2].as_i32()?.max(0) as usize);
        let (dims, values) = vm.array_dims(&a[5])?;
        let (h, w, l) = (dims.first().copied().unwrap_or(0), dims.get(1).copied().unwrap_or(0), dims.get(2).copied().unwrap_or(0));
        let values: Vec<f32> = values.iter().map(|v| crate::native::math::f32_arg(v).unwrap_or(0.0)).collect();
        e.gfx()?.early_terrain.base_dirty.insert(id);
        update(e, id, |d| if let Some((_, _, data)) = d.alpha.as_mut() {
            for row in 0..h { for col in 0..w { for k in 0..l.min(layers) {
                if y + row < res && x + col < res {
                    data[((y + row) * res + x + col) * layers + k] = values[(row * w + col) * l + k];
                }
            }}}
        })?;
        Ok(None)
    });
    on(vm, e, TD, &["GetAlphamapTexture"], 1, false, |e, vm, a| {
        let id = me(e, a)?;
        let i = a[1].as_i32()?;
        let t = props::object_id(e, vm, id, &format!("m_SplatDatabase.m_AlphaTextures.{i}"))?;
        Ok(Some(e.world()?.wrapper_opt(t)))
    });
    // ---- Details ----
    on(vm, e, TD, &["Internal_SetDetailResolution"], 2, false, |e, _, a| {
        let id = me(e, a)?;
        load(e, id)?;
        let r = (a[1].as_i32()?, a[2].as_i32()?);
        update(e, id, |d| { d.detail_resolution = Some(r); d.details.clear(); })?;
        Ok(None)
    });
    fn detail_resolution(e: &Engine, id: i32) -> R<usize> {
        if let Some((patches, per)) = load(e, id)?.detail_resolution {
            return Ok((patches * per).max(0) as usize);
        }
        let (f, _) = props::component_fields(e, id)?;
        let patches = props::num(props::field(&f, "m_DetailDatabase.m_PatchCount")).unwrap_or(0.0);
        let per = props::num(props::field(&f, "m_DetailDatabase.m_PatchSamples")).unwrap_or(0.0);
        Ok((patches * per) as usize)
    }
    on(vm, e, TD, &["GetDetailLayer"], 5, false, |e, vm, a| {
        let id = me(e, a)?;
        let res = detail_resolution(e, id)?;
        let (x, y, w, h, layer) = (a[1].as_i32()?.max(0) as usize, a[2].as_i32()?.max(0) as usize, a[3].as_i32()?.max(0) as usize, a[4].as_i32()?.max(0) as usize, a[5].as_i32()?.max(0) as usize);
        let grid = load(e, id)?.details.get(&layer).cloned();
        let mut out = Vec::with_capacity(w * h);
        for row in y..y + h {
            for col in x..x + w {
                out.push(Value::I32(grid.as_ref().filter(|(r, _)| row < *r && col < *r).map_or(0, |(r, g)| g[row * r + col])));
            }
        }
        let _ = res;
        Ok(Some(Value::Object(vm.new_md_array(crysirror_dotnet::clr::TypeHandle::builtin(8), &[h, w], out)?)))
    });
    on(vm, e, TD, &["Internal_SetDetailLayer"], 6, false, |e, vm, a| {
        let id = me(e, a)?;
        let res = detail_resolution(e, id)?.max(1);
        let (x, y, layer) = (a[1].as_i32()?.max(0) as usize, a[2].as_i32()?.max(0) as usize, a[5].as_i32()?.max(0) as usize);
        let (dims, values) = vm.array_dims(&a[6])?;
        let (h, w) = (dims.first().copied().unwrap_or(0), dims.get(1).copied().unwrap_or(0));
        let values: Vec<i32> = values.iter().map(|v| v.as_i32().unwrap_or(0)).collect();
        update(e, id, |d| {
            let (_, grid) = d.details.entry(layer).or_insert_with(|| (res, vec![0; res * res]));
            for row in 0..h { for col in 0..w {
                if y + row < res && x + col < res { grid[(y + row) * res + x + col] = values[row * w + col]; }
            }}
        })?;
        if w > 0 && h > 0 && x < res && y < res {
            let mut g = e.gfx()?;
            let per = g.terrain_data.get(&id).and_then(|d| d.detail_resolution)
                .map_or(PATCH, |p| p.1.max(1) as usize);
            let dirty = g.early_terrain.dirty.entry(id).or_default();
            for row in y/per..y.saturating_add(h).min(res).div_ceil(per) {
                for col in x/per..x.saturating_add(w).min(res).div_ceil(per) {
                    dirty.insert((col, row));
                }
            }
        }
        Ok(None)
    });
    // ---- Trees and prototypes: managed values kept on the asset ----
    for (getter, setter, element) in [
        ("get_treePrototypes", "set_treePrototypes", "UnityEngine.TreePrototype"),
        ("get_detailPrototypes", "set_detailPrototypes", "UnityEngine.DetailPrototype"),
        ("get_splatPrototypes", "set_splatPrototypes", "UnityEngine.SplatPrototype"),
        ("Internal_GetTreeInstances", "Internal_SetTreeInstances", "UnityEngine.TreeInstance"),
    ] {
        let slot: &'static str = Box::leak(format!("crysirror:{getter}").into_boxed_str());
        on(vm, e, TD, &[getter], 0, false, move |e, vm, a| {
            let id = me(e, a)?;
            let stored = stored_array(e, id, slot)?;
            if let Some(array) = stored {
                // Copies: the managed API returns a new array each call.
                let values = vm.array_values(&Value::Object(array.object()))?;
                return Ok(Some(prototype_copy(e, vm, element, values)?));
            }
            let ty = e.managed_type(vm, element)?;
            Ok(Some(Value::Object(vm.new_array(ty, Vec::new())?)))
        });
        on(vm, e, TD, &[setter], 1, false, move |e, vm, a| {
            let id = me(e, a)?;
            let values = if a[1].is_null() { Vec::new() } else { vm.array_values(&a[1])? };
            if getter == "get_splatPrototypes" {
                let layers = values.len();
                update(e, id, |d| {
                    if d.alpha.as_ref().is_some_and(|(_, n, _)| *n != layers) {d.alpha = None;}
                })?;
                e.gfx()?.early_terrain.base_dirty.insert(id);
            }
            let copy = prototype_copy(e, vm, element, values)?;
            let root = vm.root(copy.as_object()?)?;
            e.gfx()?.early_terrain.arrays.insert((id, slot), std::sync::Arc::new(root));
            Ok(None)
        });
    }
    install_more(vm, e);
}

type Stored = std::sync::Arc<crysirror_dotnet::clr::heap::RootedObject>;
// TerrainData owns native copies. Editing one returned prototype must
// not change the stored prefab or scalar fields until the next setter.
fn prototype_copy(e: &Engine, vm: &mut Runtime, element: &str, mut values: Vec<Value>) -> R<Value> {
    use crysirror_dotnet::clr::value::ManagedByRef;
    let ty = e.managed_type(vm, element)?;
    let mut pinned = Vec::new();
    if matches!(element, "UnityEngine.TreePrototype" | "UnityEngine.DetailPrototype") {
        let fields = vm.instance_fields(&ty)?;
        for item in &mut values {
            if item.is_null() { continue; }
            let src = item.as_object()?;
            let dst = vm.new_object(&ty)?;
            pinned.push(vm.root(dst)?);
            for field in &fields {
                let field_ref = |object| ManagedByRef::Field { object, field: field.clone().into() };
                let v = vm.read_byref(&field_ref(src))?;
                vm.write_byref(&field_ref(dst), v)?;
            }
            *item = Value::Object(dst);
        }
    }
    Ok(Value::Object(vm.new_array(ty, values)?))
}

fn stored_array(e: &Engine, id: i32, slot: &'static str) -> R<Option<Stored>> {
    Ok(e.gfx()?.early_terrain.arrays.get(&(id, slot)).cloned())
}

fn bool_2d(vm: &mut Runtime, rows: usize, cols: usize, values: Vec<bool>) -> R<Value> {
    let elements = values.into_iter().map(|b| Value::I32(i32::from(b))).collect();
    Ok(Value::Object(vm.new_md_array(crysirror_dotnet::clr::TypeHandle::builtin(2), &[rows, cols], elements)?))
}

/// Steepness in degrees of the surface normal at (u, v).
fn steepness(d: &Data, u: f32, v: f32) -> f32 {
    surface::normal(d, u, v).y.clamp(-1.0, 1.0).acos().to_degrees()
}

fn is_hole(d: &Data, x: usize, y: usize) -> bool {
    let cells = d.width.saturating_sub(1);
    x < cells && y < d.height.saturating_sub(1) && d.holes.get(y * cells + x).copied().unwrap_or(false)
}

const TREES: &str = "crysirror:Internal_GetTreeInstances";

fn trees(e: &Engine, vm: &mut Runtime, id: i32) -> R<Vec<Value>> {
    Ok(match stored_array(e, id, TREES)? {
        Some(a) => vm.array_values(&Value::Object(a.object()))?,
        None => Vec::new(),
    })
}

fn store_trees(e: &Engine, vm: &mut Runtime, id: i32, values: Vec<Value>) -> R<()> {
    let ty = e.managed_type(vm, "UnityEngine.TreeInstance")?;
    let copy = vm.new_array(ty, values)?;
    let root = vm.root(copy)?;
    e.gfx()?.early_terrain.arrays.insert((id, TREES), std::sync::Arc::new(root));
    Ok(())
}

fn tree_field(vm: &Runtime, v: &Value, name: &str) -> R<Value> {
    // Fields through 5.x are private: `m_Position`, `m_Index`.
    super::extras::get_field(vm, v, name).or_else(|error| match name {
        "position" => super::extras::get_field(vm, v, "m_Position"),
        "prototypeIndex" => super::extras::get_field(vm, v, "m_Index"),
        _ => Err(error),
    })
}

/// Remove trees within `radius` (normalized) of `position` (normalized xz)
/// of `prototype` (-1: any); returns how many were removed.
fn remove_trees(e: &Engine, vm: &mut Runtime, id: i32, position: glam::Vec2, radius: f32, prototype: i32) -> R<i32> {
    let all = trees(e, vm, id)?;
    let mut keep = Vec::with_capacity(all.len());
    let mut removed = 0;
    for t in all {
        let p = e.layouts.vec3(vm, &tree_field(vm, &t, "position")?)?;
        let index = tree_field(vm, &t, "prototypeIndex")?.as_i32()?;
        if (prototype < 0 || index == prototype) && glam::Vec2::new(p.x, p.z).distance(position) <= radius {
            removed += 1;
        } else {
            keep.push(t);
        }
    }
    store_trees(e, vm, id, keep)?;
    Ok(removed)
}

/// Terrains whose TerrainData is `data`.
fn users(e: &Engine, vm: &mut Runtime, data: i32) -> R<Vec<i32>> {
    let terrains: Vec<i32> = { let w = e.world()?; w.order.iter().copied().filter(|&i| w.obj(i).is_ok_and(|o| o.class == CLASS_TERRAIN)).collect() };
    let mut out = Vec::new();
    for t in terrains {
        if terrain_data(e, vm, t)? == Some(data) {
            out.push(t);
        }
    }
    Ok(out)
}

fn install_more(vm: &mut Runtime, e: &Shared) {
    fn me(e: &Engine, a: &[Value]) -> R<i32> { e.world()?.id(&a[0]) }
    use crate::native::math::{boolean, f32_arg, bool_arg};
    // ---- Heights ----
    on(vm, e, TD, &["GetHeight"], 2, false, |e, _, a| {
        let d = load(e, me(e, a)?)?;
        let (x, y) = (a[1].as_i32()?.clamp(0, d.width as i32 - 1) as usize, a[2].as_i32()?.clamp(0, d.height as i32 - 1) as usize);
        Ok(Some(Value::F32(d.heights.get(y * d.width + x).copied().unwrap_or(0.0) * d.scale.y)))
    });
    on(vm, e, TD, &["GetInterpolatedHeight"], 2, false, |e, _, a| {
        let d = load(e, me(e, a)?)?;
        Ok(Some(Value::F32(sample(&d, f32_arg(&a[1])?, f32_arg(&a[2])?))))
    });
    on(vm, e, TD, &["GetSteepness"], 2, false, |e, _, a| {
        let d = load(e, me(e, a)?)?;
        Ok(Some(Value::F32(steepness(&d, f32_arg(&a[1])?, f32_arg(&a[2])?))))
    });
    // (results, resultXDimension, resultXOffset, resultYOffset, xBase, yBase,
    //  xCount, yCount, xInterval, yInterval): results[y, x] row-major.
    on(vm, e, TD, &["Internal_GetInterpolatedHeights"], 10, false, |e, vm, a| {
        let d = load(e, me(e, a)?)?;
        let (stride, ox, oy) = (a[2].as_i32()?.max(0) as usize, a[3].as_i32()?.max(0) as usize, a[4].as_i32()?.max(0) as usize);
        let (xb, yb) = (f32_arg(&a[5])?, f32_arg(&a[6])?);
        let (xc, yc) = (a[7].as_i32()?.max(0) as usize, a[8].as_i32()?.max(0) as usize);
        let (xi, yi) = (f32_arg(&a[9])?, f32_arg(&a[10])?);
        let array = a[1].as_object()?;
        for y in 0..yc {
            for x in 0..xc {
                let h = sample(&d, xb + x as f32 * xi, yb + y as f32 * yi);
                let index = (oy + y) * stride + ox + x;
                vm.write_byref(&crysirror_dotnet::clr::value::ManagedByRef::ArrayElement { array, index }, Value::F32(h))?;
            }
        }
        Ok(None)
    });
    on(vm, e, TD, &["Internal_SetHeightsDelayLOD"], 5, false, |e, vm, a| {
        let id = me(e, a)?;
        load(e, id)?;
        let (x, y) = (a[1].as_i32()?.max(0) as usize, a[2].as_i32()?.max(0) as usize);
        let (dims, values) = vm.array_dims(&a[5])?;
        let (h, w) = (dims.first().copied().unwrap_or(0), dims.get(1).copied().unwrap_or(0));
        let values = scatter::height_samples(e, &values)?;
        update(e, id, |d| for row in 0..h {
            for col in 0..w {
                if y + row < d.height && x + col < d.width {
                    d.heights[(y + row) * d.width + x + col] = values[row * w + col];
                }
            }
        })?;
        Ok(None)
    });
    on(vm, e, TD, &["get_bounds_Injected"], 1, false, |e, vm, a| {
        let d = load(e, me(e, a)?)?;
        let s = size(&d);
        let (lo, hi) = d.heights.iter().fold((f32::INFINITY, f32::NEG_INFINITY), |(lo, hi), h| (lo.min(*h), hi.max(*h)));
        let (lo, hi) = if lo > hi { (0.0, 0.0) } else { (lo * s.y, hi * s.y) };
        let v = e.layouts.make(vm, "UnityEngine.Bounds", &[s.x * 0.5, (lo + hi) * 0.5, s.z * 0.5, s.x * 0.5, (hi - lo) * 0.5, s.z * 0.5])?;
        crate::native::math::put(vm, &a[1], v)?;
        Ok(None)
    });
    // Heightmap resolutions are 2^n + 1 in [33, 4097].
    on(vm, e, TD, &["GetAdjustedSize"], 1, false, |_, _, a| {
        let size = a[1].as_i32()?.clamp(33, 4097);
        let n = ((size - 1) as f32).log2().round() as u32;
        Ok(Some(Value::I32((1 << n.clamp(5, 12)) + 1)))
    });
    // The CPU copy is authoritative, so GPU sync and dirty-region requests
    // have nothing left to do.
    for (owner, name, arity) in [
        (TD, "SyncHeightmap", 0), (TD, "Internal_DirtyHeightmapRegion", 5), (TD, "RecalculateBasemapIfDirty", 0), (TD, "SetBaseMapDirty", 0),
        (TD, "SetBasemapDirty", 1), (TD, "Internal_SyncAlphamaps", 0), (TD, "Internal_MarkAlphamapDirtyRegion", 5), (TD, "Internal_ClearAlphamapDirtyRegion", 1),
        (TD, "ResetDirtyDetails", 0), (TD, "RefreshPrototypes", 0), (TD, "RecalculateTreePositions", 0), (TD, "Internal_SyncHoles", 0),
        (TD, "Internal_DirtyHolesRegion", 5), (TD, "UpgradeScaledTreePrototype", 0), (T, "ApplyDelayedHeightmapModification", 0),
    ] {
        if matches!(e.unity_version.split('.').next(),Some("2"|"3"|"4")) && matches!(name, "RecalculateBasemapIfDirty" | "SetBaseMapDirty") {continue;}
        on(vm, e, owner, &[name], arity, false, |_, _, _| Ok(None));
    }
    on(vm, e, T, &["SetConnectivityDirty"], 0, true, |_, _, _| Ok(None));
    for (owner,name) in [
        ("UnityEngine.TerrainExtensions","UpdateGIMaterialsForTerrain_Injected"),
        ("UnityEngine.DynamicGI","INTERNAL_CALL_UpdateMaterialsForTerrain"),
    ] {
        on(vm,e,owner,&[name],2,true,|e,vm,a| {
            let id = e.world()?.id(&a[0])?;
            let data = terrain_data(e,vm,id)?.ok_or_else(|| host("Invalid terrainData."))?;
            let bounds = e.layouts.rect(vm,&a[1])?;
            let size = data_size(e,data)?;
            let (scene,origin) = {
                let w=e.world()?;
                let go=w.owner(id)?;
                (w.go(go)?.scene, w.world_position(w.transform_of(go)?)?)
            };
            let override_color = e.gfx()?.property_blocks.get(&(id,-1))
                .and_then(|m|m.colors.get("_EmissionColor")).copied();
            let emission = if let Some(c)=override_color { c.truncate() }
                else if let Some(mid)=props::object_id(e,vm,id,"m_MaterialTemplate")? {
                    super::material::material(e,vm,mid)?.colors.get("_EmissionColor").map_or(Vec3::ZERO, |c| c.truncate())
                } else { Vec3::ZERO };
            e.gfx()?.indirect.terrain_emission(id,scene,origin,size,bounds,emission);
            Ok(None)
        });
    }
    on(vm, e, TD, &["NeedUpgradeScaledTreePrototypes", "IsHolesTextureCompressed"], 0, false, |_, _, _| Ok(boolean(false)));
    on(vm, e, TD, &["GetAlphamapResolutionInternal"], 0, false, |e, _, a| {
        let id = me(e, a)?;
        let (f, _) = props::component_fields(e, id)?;
        Ok(Some(Value::F32(props::num(props::field(&f, "m_SplatDatabase.m_AlphamapResolution")).unwrap_or(512.0) as f32)))
    });

    // ---- Holes ----
    on(vm, e, TD, &["Internal_IsHole"], 2, false, |e, _, a| {
        let d = load(e, me(e, a)?)?;
        Ok(boolean(is_hole(&d, a[1].as_i32()?.max(0) as usize, a[2].as_i32()?.max(0) as usize)))
    });
    on(vm, e, TD, &["Internal_GetHoles"], 4, false, |e, vm, a| {
        let d = load(e, me(e, a)?)?;
        let (x, y, w, h) = (a[1].as_i32()?.max(0) as usize, a[2].as_i32()?.max(0) as usize, a[3].as_i32()?.max(0) as usize, a[4].as_i32()?.max(0) as usize);
        // GetHoles reports surface (true) rather than hole.
        let values = (0..h).flat_map(|r| (0..w).map(move |c| (r, c))).map(|(r, c)| !is_hole(&d, x + c, y + r)).collect();
        bool_2d(vm, h, w, values).map(Some)
    });
    on(vm, e, TD, &["Internal_SetHoles", "Internal_SetHolesDelayLOD"], 5, false, |e, vm, a| {
        let id = me(e, a)?;
        let (x, y) = (a[1].as_i32()?.max(0) as usize, a[2].as_i32()?.max(0) as usize);
        let (dims, values) = vm.array_dims(&a[5])?;
        let (h, w) = (dims.first().copied().unwrap_or(0), dims.get(1).copied().unwrap_or(0));
        let surface: Vec<bool> = values.iter().map(|v| v.as_i32().unwrap_or(1) != 0).collect();
        let d = load(e, id)?;
        if x + w > d.width.saturating_sub(1) || y + h > d.height.saturating_sub(1) {
            return Err(host("TerrainData.SetHoles region outside the hole map"));
        }
        update(e, id, |d| {
            let cells = d.width.saturating_sub(1);
            if d.holes.is_empty() {
                d.holes = vec![false; cells * d.height.saturating_sub(1)];
            }
            for r in 0..h {
                for c in 0..w {
                    if let Some(slot) = d.holes.get_mut((y + r) * cells + x + c) {
                        *slot = !surface[r * w + c];
                    }
                }
            }
        })?;
        Ok(None)
    });

    // ---- Trees ----
    on(vm, e, TD, &["AddTree"], 1, false, |e, vm, a| {
        let id = me(e, a)?;
        let t = crate::native::math::deref(vm, &a[1])?;
        let mut all = trees(e, vm, id)?;
        all.push(t);
        store_trees(e, vm, id, all)?;
        Ok(None)
    });
    on(vm, e, T, &["AddTreeInstance_Injected"], 1, false, |e, vm, a| {
        let terrain = me(e, a)?;
        let Some(id) = terrain_data(e, vm, terrain)? else { return Err(host("Terrain has no TerrainData")) };
        let t = crate::native::math::deref(vm, &a[1])?;
        let mut all = trees(e, vm, id)?;
        all.push(t);
        store_trees(e, vm, id, all)?;
        Ok(None)
    });
    on(vm, e, TD, &["Internal_GetTreeInstance_Injected"], 2, false, |e, vm, a| {
        let id = me(e, a)?;
        let all = trees(e, vm, id)?;
        let t = all.get(a[1].as_i32()? as usize).cloned().ok_or_else(|| host("tree instance index out of range"))?;
        crate::native::math::put(vm, &a[2], t)?;
        Ok(None)
    });
    on(vm, e, TD, &["SetTreeInstance_Injected"], 2, false, |e, vm, a| {
        let id = me(e, a)?;
        let mut all = trees(e, vm, id)?;
        let index = a[1].as_i32()? as usize;
        let slot = all.get_mut(index).ok_or_else(|| host("tree instance index out of range"))?;
        *slot = crate::native::math::deref(vm, &a[2])?;
        store_trees(e, vm, id, all)?;
        Ok(None)
    });
    // SetTreeInstances(instances, snapToHeightmap): snapping sets each
    // instance's height to the terrain surface (normalized y).
    on(vm, e, TD, &["SetTreeInstances"], 2, false, |e, vm, a| {
        let id = me(e, a)?;
        let mut all = if a[1].is_null() { Vec::new() } else { vm.array_values(&a[1])? };
        if bool_arg(&a[2])? {
            let d = load(e, id)?;
            for t in &mut all {
                let p = e.layouts.vec3(vm, &tree_field(vm, t, "position")?)?;
                let y = sample(&d, p.x, p.z) / d.scale.y.max(1e-6);
                let v = e.layouts.new_vec3(vm, Vec3::new(p.x, y, p.z))?;
                if let Value::Struct(s) = t {
                    let field = s.fields.iter().find(|(f, _)| vm.assembly(f.assembly).and_then(|asm| asm.field(f.token)).is_ok_and(|d| d.name == "position")).map(|(f, _)| f.clone());
                    if let Some(f) = field {
                        s.fields.insert(f, v);
                    }
                }
            }
        }
        store_trees(e, vm, id, all)?;
        Ok(None)
    });
    on(vm, e, TD, &["RemoveTrees_Injected"], 3, false, |e, vm, a| {
        let id = me(e, a)?;
        let p = e.layouts.vec2(vm, &a[1])?;
        Ok(Some(Value::I32(remove_trees(e, vm, id, p, f32_arg(&a[2])?, a[3].as_i32()?)?)))
    });
    on(vm, e, T, &["RemoveTrees_Injected"], 3, false, |e, vm, a| {
        let terrain = me(e, a)?;
        let Some(id) = terrain_data(e, vm, terrain)? else { return Ok(None) };
        let p = e.layouts.vec2(vm, &a[1])?;
        remove_trees(e, vm, id, p, f32_arg(&a[2])?, a[3].as_i32()?)?;
        Ok(None)
    });
    for (name, slot) in [("RemoveTreePrototype", "crysirror:get_treePrototypes"), ("RemoveDetailPrototype", "crysirror:get_detailPrototypes")] {
        on(vm, e, TD, &[name], 1, false, move |e, vm, a| {
            let id = me(e, a)?;
            let index = a[1].as_i32()?;
            if let Some(stored) = stored_array(e, id, slot)? {
                let mut values = vm.array_values(&Value::Object(stored.object()))?;
                if index >= 0 && (index as usize) < values.len() {
                    values.remove(index as usize);
                }
                let element = if slot.contains("tree") { "UnityEngine.TreePrototype" } else { "UnityEngine.DetailPrototype" };
                let ty = e.managed_type(vm, element)?;
                let copy = vm.new_array(ty, values)?;
                let root = vm.root(copy)?;
                e.gfx()?.early_terrain.arrays.insert((id, slot), std::sync::Arc::new(root));
            }
            if name == "RemoveTreePrototype" {
                // Instances of the removed prototype go; later ones shift down.
                let all = trees(e, vm, id)?;
                let mut keep = Vec::with_capacity(all.len());
                for mut t in all {
                    let i = tree_field(vm, &t, "prototypeIndex")?.as_i32()?;
                    if i == index {
                        continue;
                    }
                    if i > index && let Value::Struct(s) = &mut t {
                        let field = s.fields.iter().find(|(f, _)| vm.assembly(f.assembly).and_then(|asm| asm.field(f.token)).is_ok_and(|d| d.name == "prototypeIndex")).map(|(f, _)| f.clone());
                        if let Some(f) = field {
                            s.fields.insert(f, Value::I32(i - 1));
                        }
                    }
                    keep.push(t);
                }
                store_trees(e, vm, id, keep)?;
            }
            Ok(None)
        });
    }

    // ---- Users and layers ----
    on(vm, e, TD, &["get_users"], 0, false, |e, vm, a| {
        let id = me(e, a)?;
        let ids = users(e, vm, id)?;
        let values: Vec<Value> = { let w = e.world()?; ids.iter().filter_map(|&i| w.wrapper(i).ok()).collect() };
        let ty = e.managed_type(vm, T)?;
        Ok(Some(Value::Object(vm.new_array(ty, values)?)))
    });
    on(vm, e, TD, &["HasUser"], 1, false, |e, vm, a| {
        let id = me(e, a)?;
        let Some(go) = e.world()?.try_id(&a[1]) else { return Ok(boolean(false)) };
        let ids = users(e, vm, id)?;
        let w = e.world()?;
        Ok(boolean(ids.iter().any(|&t| w.owner(t).is_ok_and(|g| g == go))))
    });
    // Users are the terrains that reference the data; registration is
    // implied by that reference.
    on(vm, e, TD, &["AddUser", "RemoveUser"], 1, false, |_, _, _| Ok(None));
    on(vm, e, TD, &["get_terrainLayers"], 0, false, |e, vm, a| {
        let id = me(e, a)?;
        let (f, _) = props::component_fields(e, id)?;
        let count = match props::field(&f, "m_SplatDatabase.m_TerrainLayers") { Some(managed::Value::Array(v)) => v.len(), _ => 0 };
        let mut values = Vec::with_capacity(count);
        for i in 0..count {
            values.push(props::get_object(e, vm, id, &format!("m_SplatDatabase.m_TerrainLayers.{i}"))?);
        }
        let ty = e.managed_type(vm, "UnityEngine.TerrainLayer")?;
        Ok(Some(Value::Object(vm.new_array(ty, values)?)))
    });
    on(vm, e, TD, &["set_terrainLayers"], 1, false, |e, vm, a| {
        let id = me(e, a)?;
        let items = if a[1].is_null() { Vec::new() } else { vm.array_values(&a[1])? };
        let refs: Vec<managed::Value> = {
            let w = e.world()?;
            items.iter().map(|v| managed::Value::PPtr(w.try_id(v).map_or(crate::PPtr::default(), |t| crate::PPtr { file_id: props::INSTANCE_FILE, path_id: i64::from(t) }))).collect()
        };
        props::update_fields(e, id, |f| props::set_field(f, "m_SplatDatabase.m_TerrainLayers", managed::Value::Array(refs)))?;
        Ok(None)
    });
    on(vm, e, TD, &["GetSupportedLayers"], 4, false, |e, vm, a| {
        let id = me(e, a)?;
        let (xb, yb, w, h) = (a[1].as_i32()?.max(0) as usize, a[2].as_i32()?.max(0) as usize, a[3].as_i32()?.max(0) as usize, a[4].as_i32()?.max(0) as usize);
        let layers = match load(e, id)?.alpha {
            Some((res, n, weights)) => (0..n).filter(|&l| (yb..(yb + h).min(res)).any(|y| (xb..(xb + w).min(res)).any(|x| weights[(y * res + x) * n + l] > 0.0))).map(|l| Value::I32(l as i32)).collect(),
            None => Vec::new(),
        };
        let ty = vm.builtin("System.Int32");
        Ok(Some(Value::Object(vm.new_array(ty, layers)?)))
    });

    // ---- TerrainCollider ray against the heightfield ----
    on(vm, e, "UnityEngine.TerrainCollider", &["Raycast_Injected"], 5, false, |e, vm, a| {
        let collider = me(e, a)?;
        let Some(data) = props::object_id(e, vm, collider, "m_TerrainData")? else {
            crate::native::math::put(vm, &a[4], Value::I32(0)).ok();
            return Ok(None);
        };
        let d = load(e, data)?;
        let (origin, dir) = super::physics::ray(e, vm, &a[1])?;
        let dir = dir.normalize_or_zero();
        let max = f32_arg(&a[2])?.min(1e6);
        let hit_holes = bool_arg(&a[3])?;
        let pos = { let w = e.world()?; let tr = w.transform_of(w.owner(collider)?)?; w.world_position(tr)? };
        let s = size(&d);
        // Height above the surface along the ray (local terrain space).
        let above = |t: f32| -> Option<f32> {
            let p = origin + dir * t - pos;
            let (u, v) = (p.x / s.x, p.z / s.z);
            if !(0.0..=1.0).contains(&u) || !(0.0..=1.0).contains(&v) {
                return None;
            }
            if !hit_holes && is_hole(&d, (u * (d.width - 1) as f32) as usize, (v * (d.height - 1) as f32) as usize) {
                return None;
            }
            Some(p.y - sample(&d, u, v))
        };
        let step = (d.scale.x.min(d.scale.z) * 0.5).max(1e-3);
        let mut t = 0.0f32;
        let mut prev = above(0.0);
        let mut hit = None;
        while t < max {
            let next = (t + step).min(max);
            let h = above(next);
            if let (Some(a0), Some(a1)) = (prev, h)
                && a0 >= 0.0
                && a1 < 0.0
            {
                // Bisect the crossing.
                let (mut lo, mut hi) = (t, next);
                for _ in 0..24 {
                    let mid = (lo + hi) * 0.5;
                    if above(mid).is_some_and(|m| m >= 0.0) { lo = mid } else { hi = mid }
                }
                hit = Some((lo + hi) * 0.5);
                break;
            }
            prev = h;
            t = next;
        }
        let Some(t) = hit else {
            if let Value::ByRef(r) = &a[4] { vm.write_byref(r, Value::I32(0))?; }
            return Ok(None);
        };
        let point = origin + dir * t;
        let local = point - pos;
        let (u, v) = (local.x / s.x, local.z / s.z);
        let (du, dv) = (1.0 / (d.width.max(2) - 1) as f32, 1.0 / (d.height.max(2) - 1) as f32);
        let dx = (sample(&d, u + du, v) - sample(&d, u - du, v)) / (2.0 * du * s.x).max(1e-6);
        let dz = (sample(&d, u, v + dv) - sample(&d, u, v - dv)) / (2.0 * dv * s.z).max(1e-6);
        let normal = Vec3::new(-dx, 1.0, -dz).normalize();
        let layout = e.layouts.get(vm, "UnityEngine.RaycastHit")?;
        let Value::Struct(mut rec) = vm.default_value(&layout.ty)? else { return Err(host("RaycastHit layout")) };
        for f in &layout.fields {
            let name = vm.assembly(f.assembly)?.field(f.token)?.name.clone();
            let value = match name.as_str() {
                "m_Point" => e.layouts.new_vec3(vm, point)?,
                "m_Normal" => e.layouts.new_vec3(vm, normal)?,
                "m_Distance" => Value::F32(t),
                "m_UV" => e.layouts.new_vec2(vm, glam::Vec2::new(u, v))?,
                "m_Collider" => Value::I32(collider),
                _ => continue,
            };
            rec.fields.insert(f.clone(), value);
        }
        if let Value::ByRef(r) = &a[4] {
            vm.write_byref(r, Value::I32(1))?;
        }
        crate::native::math::put(vm, &a[5], Value::Struct(rec))?;
        Ok(None)
    });

    // ---- TerrainLayer ----
    const TL: &str = "UnityEngine.TerrainLayer";
    on(vm, e, TL, &["Internal_Create"], 1, true, |e, vm, a| {
        super::material::new_asset(e, vm, a[0].as_object()?, 1953259897, "", managed::Fields::default())?;
        Ok(None)
    });
    props::table(vm, e, TL, &[
        ("diffuseTexture", "m_DiffuseTexture", props::P::Object),
        ("normalMapTexture", "m_NormalMapTexture", props::P::Object),
        ("maskMapTexture", "m_MaskMapTexture", props::P::Object),
        ("tileSize", "m_TileSize", props::P::Vec2([15.0, 15.0])),
        ("tileOffset", "m_TileOffset", props::P::Vec2([0.0, 0.0])),
        ("specular", "m_Specular", props::P::Color([0.0, 0.0, 0.0, 0.0])),
        ("metallic", "m_Metallic", props::P::Float(0.0)),
        ("smoothness", "m_Smoothness", props::P::Float(0.0)),
        ("normalScale", "m_NormalScale", props::P::Float(1.0)),
        ("diffuseRemapMin", "m_DiffuseRemapMin", props::P::Vec4([0.0, 0.0, 0.0, 0.0])),
        ("diffuseRemapMax", "m_DiffuseRemapMax", props::P::Vec4([1.0, 1.0, 1.0, 1.0])),
        ("maskMapRemapMin", "m_MaskMapRemapMin", props::P::Vec4([0.0, 0.0, 0.0, 0.0])),
        ("maskMapRemapMax", "m_MaskMapRemapMax", props::P::Vec4([1.0, 1.0, 1.0, 1.0])),
    ]);
}

