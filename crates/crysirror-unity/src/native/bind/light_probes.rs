// SPDX-License-Identifier: MPL-2.0
//! `LightProbes` over the baked asset `LightmapSettings.m_LightProbes`
//! names (class 258: `m_Data.m_Positions`, `m_Data.m_Tetrahedralization`,
//! `m_BakedCoefficients`, `m_BakedLightOcclusion`).
//!
//! Interpolation follows the 2019.4 player: the tetrahedron walk starts at
//! the renderer's last cell (else 0) and moves across the face opposite the
//! smallest weight; inner cells weigh by the stored 3x4 matrix applied to
//! `p - v3`; outer cells (index 3 < 0) solve the hull-ray polynomial (cubic
//! for -1, quadratic otherwise), move the face along its hull rays and take
//! the triangle's barycentric weights. The SH is the weighted sum of baked
//! coefficients; occlusion sums each probe's occlusion into its shadow-mask
//! channel and leaves unused channels at 1. Without probes the ambient probe
//! is returned. Realtime (Enlighten) probe contributions are not added.
use super::on;
use crate::managed::{self, Fields};
use crate::native::bind::{auto, props};
use crate::native::math::{boolean, put};
use crate::native::{Engine, R, Shared, host, loader};
use crysirror_dotnet::clr::{Runtime, Value};
use glam::Vec3;
use std::collections::HashMap;
use std::sync::Mutex;

mod modern_self;
mod batch;
mod data;
mod arrays;

const LP: &str = "UnityEngine.LightProbes";
const SH: &str = "UnityEngine.Rendering.SphericalHarmonicsL2";

#[derive(Clone, Copy)]
struct Tet {
    indices: [i32; 4],
    neighbors: [i32; 4],
    matrix: [f32; 12],
}

#[derive(Default)]
pub(crate) struct Probes {
    positions: Vec<Vec3>,
    coefficients: Vec<[f32; 27]>,
    /// (light index, occlusion, mask channel) × 4 per probe.
    occlusion: Vec<[(f32, i8); 4]>,
    tets: Vec<Tet>,
    rays: Vec<Vec3>,
}

fn vec3(v: &managed::Value) -> Vec3 {
    props::floats(Some(v), 3).map_or(Vec3::ZERO, |f| Vec3::new(f[0], f[1], f[2]))
}

fn ints(s: &Fields, name: &str) -> [i32; 4] {
    let mut out = [-1; 4];
    for (i, o) in out.iter_mut().enumerate() {
        if let Some(v) = s.int(&format!("{name}[{i}]")) {
            *o = v as i32;
        }
    }
    out
}

fn array<'a>(f: &'a Fields, path: &str) -> &'a [managed::Value] {
    match props::field(f, path) {
        Some(managed::Value::Array(v)) => v,
        _ => &[],
    }
}

fn parse(f: &Fields) -> Probes {
    let positions = array(f, "m_Data.m_Positions").iter().map(vec3).collect();
    let rays = array(f, "m_Data.m_Tetrahedralization.m_HullRays").iter().map(vec3).collect();
    let tets = array(f, "m_Data.m_Tetrahedralization.m_Tetrahedra")
        .iter()
        .filter_map(|t| {
            let managed::Value::Struct(s) = t else { return None };
            let m = props::floats(s.get("matrix"), 12)?;
            let mut matrix = [0f32; 12];
            matrix.copy_from_slice(&m[..12]);
            Some(Tet { indices: ints(s, "indices"), neighbors: ints(s, "neighbors"), matrix })
        })
        .collect();
    let coefficients = array(f, "m_BakedCoefficients")
        .iter()
        .map(|c| {
            let mut sh = [0f32; 27];
            if let Some(v) = props::floats(Some(c), 27) {
                sh.copy_from_slice(&v[..27]);
            }
            sh
        })
        .collect();
    let occlusion = array(f, "m_BakedLightOcclusion")
        .iter()
        .map(|o| {
            let mut out = [(0.0, -1i8); 4];
            if let managed::Value::Struct(s) = o {
                let values = array(s, "m_Occlusion");
                let channels = array(s, "m_OcclusionMaskChannel");
                for (i, slot) in out.iter_mut().enumerate() {
                    let value = props::num(values.get(i)).unwrap_or(0.0) as f32;
                    let channel = props::num(channels.get(i)).map_or(-1, |c| c as i8);
                    *slot = (value, channel);
                }
            }
            out
        })
        .collect();
    Probes { positions, coefficients, occlusion, tets, rays }
}

/// The LightProbes object `LightmapSettings` currently uses.
fn current(e: &Engine, vm: &mut Runtime) -> R<Option<i32>> {
    let (f, file) = auto::static_fields(e, "UnityEngine.LightmapSettings")?;
    let Some(managed::Value::PPtr(p)) = f.get("m_LightProbes") else { return Ok(None) };
    if p.path_id == 0 {
        return Ok(None);
    }
    if p.file_id == props::INSTANCE_FILE {
        return Ok(Some(p.path_id as i32));
    }
    let Some(file) = file else { return Ok(None) };
    let v = loader::load_pptr(e, vm, file, *p)?;
    Ok(e.world()?.try_id(&v))
}

fn probes(e: &Engine, id: i32) -> R<Probes> {
    props::with_fields(e, id, |f, _| parse(f))
}

/// Last cell per renderer: the walk's starting point.
fn hints() -> R<std::sync::MutexGuard<'static, HashMap<i32, i32>>> {
    static H: std::sync::OnceLock<Mutex<HashMap<i32, i32>>> = std::sync::OnceLock::new();
    H.get_or_init(Default::default).lock().map_err(|_| host("light probe hint lock"))
}

fn barycentric(a: Vec3, b: Vec3, c: Vec3, p: Vec3) -> [f32; 3] {
    let (v0, v1, v2) = (b - a, c - a, p - a);
    let (d00, d01, d11) = (v0.dot(v0), v0.dot(v1), v1.dot(v1));
    let (d20, d21) = (v2.dot(v0), v2.dot(v1));
    let denom = d00 * d11 - d01 * d01;
    if denom == 0.0 {
        return [1.0, 0.0, 0.0];
    }
    let v = (d11 * d20 - d01 * d21) / denom;
    let w = (d00 * d21 - d01 * d20) / denom;
    [1.0 - v - w, v, w]
}

/// The roots of `t³ + a t² + b t + c` (one or three), as the player solves it.
fn cubic(a: f64, b: f64, c: f64) -> Vec<f64> {
    let a3 = a / 3.0;
    let p = b / 3.0 - a3 * a3;
    let q = a3 * a3 * a3 - a3 * b * 0.5 + c * 0.5;
    let p3 = p * p * p;
    let d = q * q + p3;
    if d <= 0.0 {
        let r = (-p3).sqrt();
        let phi = (-(q / r)).clamp(-1.0, 1.0).acos();
        let s = r.powf(1.0 / 3.0);
        let k = s - p / s;
        let tau = f64::from(std::f32::consts::TAU);
        vec![(phi / 3.0).cos() * k - a3, ((phi + tau) / 3.0).cos() * k - a3, ((phi + 2.0 * tau) / 3.0).cos() * k - a3]
    } else {
        let u = d.sqrt() - q;
        let s = if u <= 0.0 { -(-u).powf(1.0 / 3.0) } else { u.powf(1.0 / 3.0) };
        vec![s - (p / s + a3)]
    }
}

fn outer_weights(pr: &Probes, t: &Tet, p: Vec3) -> [f32; 4] {
    let pos = |i: i32| pr.positions.get(i as usize).copied().unwrap_or(Vec3::ZERO);
    let ray = |i: i32| pr.rays.get(i as usize).copied().unwrap_or(Vec3::ZERO);
    let (a, b, c) = (pos(t.indices[0]), pos(t.indices[1]), pos(t.indices[2]));
    if (c - a).cross(b - a).dot(p - a) < 0.0 {
        return [0.0, 0.0, 0.0, -1.0];
    }
    let m = &t.matrix;
    let coef = |r: usize| p.x * m[r] + p.y * m[3 + r] + p.z * m[6 + r] + m[9 + r];
    let (k2, k1, k0) = (coef(0), coef(1), coef(2));
    let s = if t.indices[3] == -1 {
        let roots = cubic(f64::from(k2), f64::from(k1), f64::from(k0));
        if roots.len() == 1 {
            roots[0] as f32
        } else {
            let mut best = roots.iter().copied().fold(f64::MIN, f64::max);
            for r in &roots {
                if *r >= 0.0 {
                    best = r.min(best);
                }
            }
            best as f32
        }
    } else if k2.abs() >= 1e-5 {
        let disc = k1 * k1 - 4.0 * k2 * k0;
        if disc >= 0.0 { (disc.sqrt() - k1) * (0.5 / k2) } else { 0.0 }
    } else if k1.abs() > 1e-5 {
        -(k0 / k1)
    } else {
        0.0
    };
    let w = barycentric(a + s * ray(t.indices[0]), b + s * ray(t.indices[1]), c + s * ray(t.indices[2]), p);
    [w[0], w[1], w[2], 0.0]
}

fn weights(pr: &Probes, t: &Tet, p: Vec3) -> [f32; 4] {
    if t.indices[3] < 0 {
        return outer_weights(pr, t, p);
    }
    let v3 = pr.positions.get(t.indices[3] as usize).copied().unwrap_or(Vec3::ZERO);
    let d = p - v3;
    let m = &t.matrix;
    let w = |r: usize| d.x * m[r] + d.y * m[3 + r] + d.z * m[6 + r];
    let (w0, w1, w2) = (w(0), w(1), w(2));
    [w0, w1, w2, 1.0 - w0 - w1 - w2]
}

/// The cell containing `p` and its weights, walking from `start`.
fn locate(pr: &Probes, p: Vec3, start: i32) -> (i32, [f32; 4]) {
    let n = pr.tets.len() as i32;
    let mut cell = if start < 0 || start >= n { 0 } else { start };
    let (mut prev, mut before) = (-1, -1);
    let mut w = [0f32; 4];
    for _ in 0..n {
        let t = &pr.tets[cell as usize];
        w = weights(pr, t, p);
        if w.iter().all(|x| *x >= 0.0) || cell == before {
            break;
        }
        before = prev;
        prev = cell;
        let next = if w[1] > w[0] && w[2] > w[0] && w[3] > w[0] {
            0
        } else if w[2] > w[1] && w[3] > w[1] {
            1
        } else if w[3] <= w[2] {
            3
        } else {
            2
        };
        cell = t.neighbors[next];
        if cell < 0 || cell >= n {
            break;
        }
    }
    (cell, w)
}

/// Interpolated SH and occlusion at `p`.
fn interpolate(e: &Engine, pr: &Probes, p: Vec3, renderer: Option<i32>) -> R<([f32; 27], [f32; 4])> {
    if pr.tets.is_empty() {
        return Ok((super::extras::ambient_sh(e)?, [1.0; 4]));
    }
    let start = renderer.and_then(|r| hints().ok()?.get(&r).copied()).unwrap_or(-1);
    let (cell, w) = locate(pr, p, start);
    if let Some(r) = renderer {
        hints()?.insert(r, cell);
    }
    let mut sh = [0f32; 27];
    let mut occlusion = [0f32; 4];
    let mut used = [false; 4];
    let Some(t) = pr.tets.get(cell as usize) else { return Ok((sh, [1.0; 4])) };
    let count = if t.indices[3] < 0 { 3 } else { 4 };
    for k in 0..count {
        let i = t.indices[k] as usize;
        if let Some(c) = pr.coefficients.get(i) {
            for (s, v) in sh.iter_mut().zip(c) {
                *s += w[k] * v;
            }
        }
        for &(value, channel) in pr.occlusion.get(i).map_or(&[][..], |o| &o[..]) {
            if (0..4).contains(&channel) {
                occlusion[channel as usize] += w[k] * value;
                used[channel as usize] = true;
            }
        }
    }
    for (o, u) in occlusion.iter_mut().zip(used) {
        if !u {
            *o = 1.0;
        }
    }
    Ok((sh, occlusion))
}

impl Probes {
    pub(crate) fn sample_renderer(&self, e: &Engine, vm: &mut Runtime, id: i32) -> R<Option<[f32; 27]>> {
        if self.tets.is_empty() || self.coefficients.is_empty()
            || props::get_num(e, id, "m_LightProbeUsage", 1.)? as i32 != 1 {
            return Ok(None);
        }
        let p = match props::object_id(e, vm, id, "m_ProbeAnchor")? {
            Some(tr) => e.world()?.world_position(tr)?,
            None => super::renderer::world_bounds(e, vm, id)?.0,
        };
        Ok(Some(interpolate(e, self, p, Some(id))?.0))
    }
}

pub(crate) fn current_probes(e: &Engine, vm: &mut Runtime) -> R<Probes> {
    Ok(match current(e, vm)? {
        Some(id) => probes(e, id)?,
        None => Probes::default(),
    })
}

fn get_interpolated(e: &Engine, vm: &mut Runtime, position: &Value, renderer: &Value, out: &Value) -> R<Option<Value>> {
    let p = e.layouts.vec3(vm, position)?;
    let renderer = e.world()?.try_id(renderer);
    let pr = current_probes(e, vm)?;
    let (sh, _) = interpolate(e, &pr, p, renderer)?;
    let v = e.layouts.make(vm, SH, &sh)?;
    put(vm, out, v)?;
    Ok(None)
}

pub(crate) fn install(vm: &mut Runtime, e: &Shared) {
    modern_self::install(vm, e);
    data::install(vm, e);
    // 2018.1.9f2 Win64 CoreModule, MethodDefs 1472/1473. This is the
    // editor's authoring component, separate from the baked LightProbes.
    // https://docs.unity3d.com/2018.1/Documentation/ScriptReference/LightProbeGroup-probePositions.html
    // The Player exposes an empty Vector3[] and leaves authoring data
    // untouched on assignment. Win64 name slot 1404220 maps via 1404238
    // to RVA 943130 (ret 0) for the setter. Override the serialized getter too.
    if e.unity_version == "2018.1.9f2" && e.build_target == Some(19) {
        const GROUP: &str = "UnityEngine.LightProbeGroup";
        on(vm, e, GROUP, &["get_probePositions"], 0, false, |e, vm, _| {
            let ty = e.managed_type(vm, "UnityEngine.Vector3")?;
            Ok(Some(Value::Object(vm.new_array(ty, Vec::new())?)))
        });
        on(vm, e, GROUP, &["set_probePositions"], 1, false, |_, _, _| Ok(None));
    }
    // Pre-SphericalHarmonicsL2 versions pass all 27 coefficients in a
    // flat Single[] and select the probe set with an explicit receiver.
    on(vm, e, LP, &["get_coefficients"], 0, false, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        let flat = probes(e, id)?.coefficients.into_iter().flatten().map(Value::F32).collect();
        Ok(Some(Value::Object(vm.new_array(crysirror_dotnet::clr::TypeHandle::builtin(12), flat)?)))
    });
    on(vm, e, LP, &["set_coefficients"], 1, false, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        let count = probes(e, id)?.positions.len();
        let values = vm.array_values(&a[1])?;
        if values.len() != count * 27 {return Err(host("LightProbes requires 27 floats per probe"));}
        let mut rows = Vec::with_capacity(count);
        for row in values.chunks_exact(27) {
            let floats = row.iter().map(crate::native::math::f32_arg).collect::<R<Vec<_>>>()?;
            rows.push(managed::Value::Floats(floats));
        }
        props::update_fields(e, id, |f| props::set_field(f, "m_BakedCoefficients", managed::Value::Array(rows)))?;
        Ok(None)
    });
    on(vm, e, LP, &["INTERNAL_CALL_GetInterpolatedLightProbe"], 4, true, |e, vm, a| {
        let p = e.layouts.vec3(vm, &a[1])?;
        let renderer = e.world()?.try_id(&a[2]);
        let array = a[3].as_object()?;
        if vm.array_values(&a[3])?.len() < 27 {return Err(host("Light probe output needs 27 floats"));}
        let pr = if a[0].is_null() {current_probes(e, vm)?} else {
            let id = e.world()?.id(&a[0])?;
            probes(e, id)?
        };
        let (sh, _) = interpolate(e, &pr, p, renderer)?;
        for (index, x) in sh.into_iter().enumerate() {
            vm.write_byref(&crysirror_dotnet::clr::value::ManagedByRef::ArrayElement {array, index}, Value::F32(x))?;
        }
        Ok(None)
    });
    on(vm, e, LP, &["GetInterpolatedProbe_Injected", "INTERNAL_CALL_GetInterpolatedProbe"], 3, true, |e, vm, a| {
        get_interpolated(e, vm, &a[0], &a[1], &a[2])
    });
    on(vm, e, LP, &[
        "Internal_CalculateInterpolatedLightAndOcclusionProbes",
        "CalculateInterpolatedLightAndOcclusionProbes_Internal",
    ], 4, true, batch::calculate);
    // `LightProbesQuery` (2022.2+): the same samples through plain memory,
    // with the enclosing cell carried between calls.
    const QUERY: &str = "UnityEngine.LightProbesQuery";
    on(vm, e, QUERY, &["Create"], 0, true, |_, _, _| Ok(Some(Value::NativeInt(1))));
    on(vm, e, QUERY, &["Destroy"], 1, true, |_, _, _| Ok(None));
    on(vm, e, QUERY, &["CalculateInterpolatedLightAndOcclusionProbe_Injected"], 5, true, |e, vm, a| {
        let p = e.layouts.vec3(vm, &a[1])?;
        let pr = current_probes(e, vm)?;
        let start = crate::native::math::deref(vm, &a[2])?.as_i32()?;
        if !pr.tets.is_empty() {
            put(vm, &a[2], Value::I32(locate(&pr, p, start).0))?;
        }
        let (sh, occlusion) = interpolate(e, &pr, p, None)?;
        let v = e.layouts.make(vm, SH, &sh)?;
        put(vm, &a[3], v)?;
        let v = e.layouts.make(vm, "UnityEngine.Vector4", &occlusion)?;
        put(vm, &a[4], v)?;
        Ok(None)
    });
    on(vm, e, QUERY, &["CalculateInterpolatedLightAndOcclusionProbes"], 6, true, |e, vm, a| {
        let n = usize::try_from(a[5].as_i32()?).map_err(|_| host("negative light probe count"))?;
        let address = |v: &Value| v.as_native_int().map(|p| p as usize);
        let (positions, cells) = (vm.read_native(address(&a[1])?, n * 12)?, vm.read_native(address(&a[2])?, n * 4)?);
        let pr = current_probes(e, vm)?;
        let (mut found, mut light, mut shade) = (Vec::new(), Vec::new(), Vec::new());
        for (p, cell) in positions.chunks_exact(12).zip(cells.chunks_exact(4)) {
            let f = |i: usize| f32::from_le_bytes(p[i * 4..i * 4 + 4].try_into().unwrap());
            let p = Vec3::new(f(0), f(1), f(2));
            let start = i32::from_le_bytes(cell.try_into().unwrap());
            let cell = if pr.tets.is_empty() { start } else { locate(&pr, p, start).0 };
            let (sh, occlusion) = interpolate(e, &pr, p, None)?;
            found.extend(cell.to_le_bytes());
            light.extend(sh.iter().flat_map(|v| v.to_le_bytes()));
            shade.extend(occlusion.iter().flat_map(|v| v.to_le_bytes()));
        }
        for (at, bytes) in [(&a[2], found), (&a[3], light), (&a[4], shade)] {
            if n != 0 {
                vm.write_native(address(at)?, &bytes)?;
            }
        }
        Ok(None)
    });
    on(vm, e, LP, &["GetCount"], 0, true, |e, vm, _| Ok(Some(Value::I32(current_probes(e, vm)?.positions.len() as i32))));
    // A renderer without lightmaps may use probes; lightmapped renderers
    // only in the player's mixed-lighting configurations, not modelled here.
    on(vm, e, LP, &["AreLightProbesAllowed"], 1, true, |e, _, a| {
        let Some(id) = e.world()?.try_id(&a[0]) else { return Ok(boolean(false)) };
        let unlit = |v: f64| matches!(v as i64 & 0xFFFF, 0xFFFE | 0xFFFF);
        let index = props::get_num(e, id, "m_LightmapIndex", 65535.0)?;
        let dynamic = props::get_num(e, id, "m_LightmapIndexDynamic", 65535.0)?;
        Ok(boolean(unlit(index) && unlit(dynamic)))
    });
    // Baked tetrahedralization is used as loaded; there is no additive
    // probe set to merge.
    on(vm, e, LP, &["Tetrahedralize", "TetrahedralizeAsync"], 0, true, |_, _, _| Ok(None));
    // Probes of every loaded scene are the ones the lightmap settings name.
    on(vm, e, LP, &["GetInstantiatedLightProbesForScene", "GetSharedLightProbesForScene"], 1, true, |e, vm, _| {
        let id = current(e, vm)?;
        Ok(Some(e.world()?.wrapper_opt(id)))
    });
    on(vm, e, LP, &["get_positions"], 0, false, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        let pr = probes(e, id)?;
        let ty = e.managed_type(vm, "UnityEngine.Vector3")?;
        let items = pr.positions.iter().map(|p| e.layouts.make(vm, "UnityEngine.Vector3", &p.to_array())).collect::<R<Vec<_>>>()?;
        Ok(Some(Value::Object(vm.new_array(ty, items)?)))
    });
    on(vm, e, LP, &["get_bakedProbes", "GetSHCoefficientsSelf"], 0, false, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        let pr = probes(e, id)?;
        let ty = e.managed_type(vm, SH)?;
        let items = pr.coefficients.iter().map(|c| e.layouts.make(vm, SH, c)).collect::<R<Vec<_>>>()?;
        Ok(Some(Value::Object(vm.new_array(ty, items)?)))
    });
    on(vm, e, LP, &["set_bakedProbes"], 1, false, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        let count = probes(e, id)?.positions.len();
        let items = if a[1].is_null() { Vec::new() } else { vm.array_values(&a[1])? };
        if items.len() != count {
            e.warn(format!("LightProbes.bakedProbes: {} coefficients for {count} probes; ignored", items.len()));
            return Ok(None);
        }
        let mut rows = Vec::with_capacity(items.len());
        for item in &items {
            let sh = e.layouts.read(vm, SH, item)?;
            rows.push(managed::Value::Floats(sh));
        }
        props::update_fields(e, id, |f| props::set_field(f, "m_BakedCoefficients", managed::Value::Array(rows)))?;
        Ok(None)
    });
    on(vm, e, LP, &["get_count"], 0, false, |e, _, a| {
        let id = e.world()?.id(&a[0])?;
        Ok(Some(Value::I32(probes(e, id)?.positions.len() as i32)))
    });
    on(vm, e, LP, &["get_cellCount"], 0, false, |e, _, a| {
        let id = e.world()?.id(&a[0])?;
        Ok(Some(Value::I32(probes(e, id)?.tets.len() as i32)))
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cubic_roots_match_the_polynomial() {
        // (t - 1)(t - 2)(t - 3) = t³ - 6t² + 11t - 6
        let mut roots = cubic(-6.0, 11.0, -6.0);
        roots.sort_by(f64::total_cmp);
        for (r, want) in roots.iter().zip([1.0, 2.0, 3.0]) {
            assert!((r - want).abs() < 1e-6, "{roots:?}");
        }
        let one = cubic(0.0, 0.0, -8.0);
        assert_eq!(one.len(), 1);
        assert!((one[0] - 2.0).abs() < 1e-9);
    }

    #[test]
    fn inner_cell_weights_reproduce_vertices() {
        // Unit tetrahedron with v3 at the origin: weights are p's coordinates.
        let pr = Probes {
            positions: vec![Vec3::X, Vec3::Y, Vec3::Z, Vec3::ZERO],
            tets: vec![Tet { indices: [0, 1, 2, 3], neighbors: [-1; 4], matrix: [1., 0., 0., 0., 1., 0., 0., 0., 1., 0., 0., 0.] }],
            ..Default::default()
        };
        let (cell, w) = locate(&pr, Vec3::new(0.25, 0.25, 0.25), 0);
        assert_eq!(cell, 0);
        assert_eq!(w, [0.25, 0.25, 0.25, 0.25]);
    }
}
