// SPDX-License-Identifier: MPL-2.0
//! Translate scene MeshFilter/MeshRenderer pairs to retained, depth-tested
//! World entities. A WorldView layer places the selected camera between its
//! clear and subsequent camera/UI draws.
mod atlas;
pub(crate) mod lod;

/// Only select an explicitly requested available level. Automatic
/// screen-relative selection is not yet wired to the camera.
pub(crate) fn mesh_level(fields: &crate::managed::Fields, count: usize) -> usize {
    fields.int("m_ForceMeshLod").and_then(|n| usize::try_from(n).ok())
        .filter(|&n| n < count).unwrap_or(0)
}
mod model;
pub(crate) mod volumes;
pub(crate) mod programs;
mod skin;
pub(crate) use skin::frame_weights;
#[cfg(test)]
mod renderer_shared_materials_tests;
#[cfg(test)]
mod renderer_property_block_tests;
#[cfg(test)]
mod skinned_root_bone_tests;
pub(crate) use skin::{bake_mesh, buffers as skinned_buffers};
#[cfg(test)]
mod tests;

use super::super::{
    Engine,
    bind::{camera, material, mesh, props, renderer},
    loader::ASSET_SCENE,
    world::Kind,
};
use crate::{gltf, world6::UnityMaterial};

/// The draw extraction uses the renderer's override instead of the mesh
/// AABB only when that renderer has one. The box is already in world space.
pub(crate) fn renderer_override_outside(
    e: &Engine, renderer_id: i32, clip: Mat4,
) -> crate::native::R<Option<bool>> {
    Ok(renderer::world_bounds_override(e, renderer_id)?.map(|bounds| lod::outside(clip, bounds)))
}
use anyhow::{Context, Result};
use crysirror_core::{path::VfsPath, service::HostServices, state::ClientId};
use crysirror_dotnet::clr::Runtime;
use crysirror_scene::{
    components::{AnimationState, ShadowCasting},
    model::Camera,
    world::Transform,
};
use glam::{EulerRot, Mat4, Vec2, Vec3};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet, HashMap};

#[derive(Clone, PartialEq)]
struct Geometry {
    mesh: i32,
    revision: u64,
    level: usize,
    batch: Option<(usize, usize)>,
    materials: Vec<Option<UnityMaterial>>,
    atlas: Option<atlas::Receiver>,
    rig: Option<skin::Rig>,
    textures: Vec<(i32, Option<u64>)>,
    // Nonuniformly scaled, rotated ancestors can introduce shear which
    // World TRS cannot express. Bake only the residual into local vertices.
    residual: Mat4,
}

#[derive(Clone)]
struct Retained {
    geometry: Geometry,
    image_leases: std::sync::Arc<[std::sync::Arc<str>]>,
    transform: Transform,
    asset: Option<VfsPath>,
    animation: Option<AnimationState>,
    casting: ShadowCasting,
    /// A program-drawn renderer's material instances and property blocks,
    /// which its shadow-only PBR form was built from.
    program_materials: Option<ProgramMaterials>,
}

type ProgramMaterials = Vec<Option<(std::sync::Arc<crate::native::gfx::MaterialData>, Option<std::sync::Arc<crate::native::gfx::MaterialData>>)>>;

fn same_materials(a: &ProgramMaterials, b: &ProgramMaterials) -> bool {
    use std::sync::Arc;
    a.len() == b.len()
        && a.iter().zip(b).all(|(x, y)| match (x, y) {
            (None, None) => true,
            (Some((m, k)), Some((n, l))) => Arc::ptr_eq(m, n) && k.as_ref().map(Arc::as_ptr) == l.as_ref().map(Arc::as_ptr),
            _ => false,
        })
}

/// A presented ParticleSystem: its engine VFX entity state.
#[derive(Clone)]
struct RetainedParticles {
    trails: Option<std::sync::Arc<crate::managed::Fields>>,
    transform: Value,
    system: crysirror_vfx::SystemSpec,
}

/// Inputs of one particle conversion; equal keys reuse the conversion.
#[derive(Clone, PartialEq)]
struct ParticleKey {
    program: Option<crysirror_vfx::BillboardProgram>,
    system_rev: u64,
    renderer_rev: u64,
    values_rev: u64,
    materials: Vec<Option<i32>>,
    world: [f32; 16],
    emitting: bool,
    paused: bool,
    restarts: u64,
    time: Option<u32>,
    /// Revision of script-set particles (`SetParticles`), if any.
    explicit: Option<u64>,
    /// Scripted `Emit` total.
    emitted: u64,
}

impl ParticleKey {
    /// StopEmitting leaves the previous epoch's live particles draining.
    /// StopEmittingAndClear advances the epoch and discards that tail.
    fn needs_instance(&self, retained_epoch: Option<u64>) -> bool {
        self.emitting
            || self.paused
            || self.emitted != 0
            || self.explicit.is_some()
            || retained_epoch == Some(self.restarts)
    }
}

#[derive(Default)]
pub(crate) struct Presentation {
    retained: BTreeMap<i32, Retained>,
    batch_bounds: lod::BatchBounds,
    image_uris: HashMap<String, std::sync::Weak<str>>,
    encoded: model::EncodedImages,
    particles: BTreeMap<i32, RetainedParticles>,
    particle_cache: BTreeMap<i32, (ParticleKey, Option<RetainedParticles>)>,
    programs: programs::Programs,
    volumes: volumes::Registry,
    /// Program-drawn submeshes by world entity id.
    program_entities: BTreeMap<u32, crysirror_scene::program::ProgramSpec>,
    camera: Option<Camera>,
    pub(crate) environment: Option<Value>,
    pub(crate) lighting_report: String,
    warnings: BTreeSet<String>,
}

pub(crate) struct ViewLayer {
    pub order: usize,
    pub camera: i32,
    pub rect: [f32; 4],
    pub renderers: usize,
    pub skins: usize,
    pub sky_passes: usize,
}

fn x_mirror(v: Vec3) -> [f32; 3] {
    gltf::mirror_point(v.to_array())
}

fn camera_data(view: &camera::View) -> Option<Camera> {
    let p = view.projection;
    // Perspective and orthographic projections in the adapter are OpenGL
    // style. Reject off-axis/oblique custom matrices until World can carry them.
    let ortho = p.w_axis.w == 1.0;
    if p.x_axis.x <= 0.
        || p.y_axis.y <= 0.
        || p.x_axis.y != 0.
        || p.x_axis.z != 0.
        || p.x_axis.w != 0.
        || p.y_axis.x != 0.
        || p.y_axis.z != 0.
        || p.y_axis.w != 0.
        || p.z_axis.x != 0.
        || p.z_axis.y != 0.
        || (!ortho
            && (p.z_axis.w != -1. || p.w_axis.w != 0. || p.w_axis.x != 0. || p.w_axis.y != 0.))
        || (ortho && p.z_axis.w != 0.)
    {
        return None;
    }
    let (mut near, mut far, orthographic) = if ortho {
        (
            (p.w_axis.z + 1.) / p.z_axis.z,
            (p.w_axis.z - 1.) / p.z_axis.z,
            Some([
                (-1. - p.w_axis.x) / p.x_axis.x,
                (1. - p.w_axis.x) / p.x_axis.x,
                (1. - p.w_axis.y) / p.y_axis.y,
                (-1. - p.w_axis.y) / p.y_axis.y,
            ]),
        )
    } else {
        (
            p.w_axis.z / (p.z_axis.z - 1.),
            p.w_axis.z / (p.z_axis.z + 1.),
            None,
        )
    };
    let inverse = view.world_to_camera.inverse();
    let mut pos = inverse.transform_point3(Vec3::ZERO);
    let mut target_pos = inverse.transform_point3(Vec3::NEG_Z);
    // Unity allows orthographic cameras with near <= 0 (common in 2D setups).
    // Shifting eye and target backward along -forward by `shift` with
    // near' = near + shift and far' = far + shift preserves the exact
    // orthographic frustum and depth mapping while keeping near > 0 for
    // CrySirror's scene camera contract.
    if ortho && near <= 0.0 && far > near {
        let shift = 1.0 - near;
        let forward = (target_pos - pos).normalize_or(Vec3::Z);
        pos -= forward * shift;
        target_pos -= forward * shift;
        near += shift;
        far += shift;
    }
    Some(Camera {
        eye: x_mirror(pos),
        target: x_mirror(target_pos),
        up: x_mirror(inverse.transform_vector3(Vec3::Y).normalize()),
        fov_y_degrees: if ortho {
            60.
        } else {
            (2. * (1. / p.y_axis.y).atan()).to_degrees()
        },
        near,
        far,
        orthographic,
    })
}

fn split_transform(matrix: Mat4) -> Option<(Transform, Mat4)> {
    if !matrix.is_finite() || matrix.determinant().abs() < 1e-12 {
        return None;
    }
    let m = Mat4::from_cols_array(&gltf::mirror_matrix(matrix.to_cols_array()));
    let (scale, rotation, pos) = m.to_scale_rotation_translation();
    let (x, y, z) = rotation.normalize().to_euler(EulerRot::XYZ);
    let t = Transform {
        translation: pos.to_array(),
        rotation_degrees: [x, y, z].map(f32::to_degrees),
        scale: scale.to_array(),
    };
    let residual = t.matrix().inverse() * m;
    let residual = if residual.abs_diff_eq(Mat4::IDENTITY, 1e-5) {
        Mat4::IDENTITY
    } else {
        Mat4::from_cols_array(&gltf::mirror_matrix(residual.to_cols_array()))
    };
    Some((t, residual))
}

pub(crate) fn mask_value(f: &crate::managed::Fields, name: &str) -> u32 {
    f.fields(name)
        .and_then(|s| s.int("m_Bits"))
        .or_else(|| f.int(name))
        .unwrap_or(-1) as u32
}

pub(crate) fn layer_matches(mask: u32, layer: i32) -> bool {
    u32::try_from(layer)
        .ok()
        .and_then(|l| 1u32.checked_shl(l))
        .is_some_and(|b| b & mask != 0)
}

/// Scene lights are stored in Unity space. Only the world renderer mirrors
/// X. The program path needs the opposite direction (toward the light).
#[derive(Clone, Copy)]
struct DirectionalLight {
    id: i32,
    forward: Vec3,
    color: Vec3,
    intensity: f32,
    shadow: Option<f32>,
}

pub(crate) fn project_color(c: f32, linear: bool) -> f32 {
    if !linear {
        c
    } else if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

fn linear_intensity(e: &Engine) -> Result<bool> {
    let (f, _) = super::super::bind::auto::static_fields(e, "UnityEngine.Rendering.GraphicsSettings")?;
    Ok(f.bool("m_LightsUseLinearIntensity").unwrap_or(true))
}

fn light_radiance(color: Vec3, intensity: f32, linear: bool, multiply_linear: bool) -> Vec3 {
    if linear && !multiply_linear {
        Vec3::from_array((color * intensity).to_array().map(|x| project_color(x, true)))
    } else {
        Vec3::from_array(color.to_array().map(|x| project_color(x, linear))) * intensity
    }
}

impl DirectionalLight {
    fn read(id: i32, fields: &crate::managed::Fields, forward: Vec3, intensity: f32, linear: bool, shadows: bool, multiply_linear: bool) -> Self {
        let color = props::floats(fields.get("m_Color"), 3)
            .filter(|c| c.len() >= 3)
            .map_or(Vec3::ONE, |c| Vec3::from_slice(&c));
        let color = light_radiance(color, intensity, linear, multiply_linear) / intensity.max(1e-8);
        let shadow = fields.fields("m_Shadows")
            .filter(|s| shadows && s.int("m_Type").unwrap_or(0) != 0)
            .map(|s| s.float("m_Strength").unwrap_or(1.).clamp(0., 1.) as f32);
        Self { id, forward, color, intensity, shadow }
    }

    fn world_sun(&self) -> Value {
        json!({"direction":x_mirror(self.forward),"color":self.color.to_array(),"intensity":self.intensity,
            "shadows":self.shadow.is_some(),"shadow_strength":self.shadow.unwrap_or(0.)})
    }
}

/// One screen-space shadow map is shared by the camera. Prefer an
/// unrestricted light for it and for the non-program environment. Forward
/// meshes independently choose the strongest light affecting their layer.
#[derive(Default)]
struct Directionals {
    scene: Option<DirectionalLight>,
    scene_mask: u32,
    layers: [Option<DirectionalLight>; 32],
}

impl Directionals {
    fn insert(&mut self, mask: u32, light: DirectionalLight) {
        if mask == 0 || !(light.intensity > 0.) {
            return;
        }
        if self.scene.is_none_or(|old| {
            (mask == u32::MAX && self.scene_mask != u32::MAX)
                || ((mask == u32::MAX) == (self.scene_mask == u32::MAX)
                    && light.intensity > old.intensity)
        }) {
            self.scene = Some(light);
            self.scene_mask = mask;
        }
        let mut bits = mask;
        while bits != 0 {
            let slot = &mut self.layers[bits.trailing_zeros() as usize];
            if slot.is_none_or(|old| light.intensity > old.intensity) {
                *slot = Some(light);
            }
            bits &= bits - 1;
        }
    }

    // The shared renderer has one environment sun / screen shadow map.
    // When every light is restricted, spend that map on the light selected
    // by the most camera-eligible renderers. The original shader draws still
    // receive their own layer's direction and radiance independently.
    fn choose_shared(&mut self, mask: u32, renderers: &[(i32, i32)]) {
        if self.scene_mask == u32::MAX || renderers.is_empty() {
            return;
        }
        let mut counts = [0usize; 32];
        for &(_, layer) in renderers {
            if layer_matches(mask, layer) {
                counts[layer as usize] += 1;
            }
        }
        let mut best = 0;
        self.scene = None;
        for (i, light) in self.layers.iter().enumerate() {
            let Some(light) = *light else { continue };
            if counts[i] == 0 { continue; }
            let count = self.layers.iter().zip(counts)
                .filter(|(other, _)| other.is_some_and(|l| l.id == light.id))
                .map(|(_, n)| n).sum::<usize>();
            if count > best || (count == best && self.scene.is_some_and(|l| light.intensity > l.intensity)) {
                best = count;
                self.scene = Some(light);
            }
        }
    }

    fn for_layer(&self, layer: i32) -> Option<DirectionalLight> {
        let mut light = (*self.layers.get(layer as usize)?)?;
        // Never project another light's shadow map onto this surface.
        if !self.scene.is_some_and(|sun| sun.id == light.id) {
            light.shadow = None;
        }
        Some(light)
    }
}

fn directionals(e: &Engine, linear: bool, shadows: bool) -> Result<Directionals> {
    let multiply_linear = linear_intensity(e)?;
    let w = e.world()?;
    let mut lights = Directionals::default();
    for &id in w.component_ids(108) {
        let Some(o) = w.objects.get(&id) else {
            continue;
        };
        let Kind::Component(c) = &o.kind else {
            continue;
        };
        if o.class != 108
            || !c.enabled
            || !w.active_in_hierarchy(c.go)
            || w.go(c.go)?.scene == ASSET_SCENE
            || c.fields.int("m_Type") != Some(1)
        {
            continue;
        }
        let intensity = c.fields.float("m_Intensity").unwrap_or(1.) as f32;
        if intensity <= 0. || c.fields.int("m_Lightmapping") == Some(2) {
            continue;
        }
        let dir = w.world_rotation(w.transform_of(c.go)?)? * Vec3::Z;
        lights.insert(
            mask_value(&c.fields, "m_CullingMask"),
            DirectionalLight::read(id, &c.fields, dir, intensity, linear, shadows, multiply_linear),
        );
    }
    Ok(lights)
}

fn environment(e: &Engine, vm: &mut Runtime, volumes: &mut volumes::Registry, camera: i32, shared: Option<DirectionalLight>) -> Result<Value> {
    let linear = e.settings()?.quality.color_space == 1;
    let sun = shared.map(|light| light.world_sun());
    let (settings, source) =
        crate::native::bind::auto::static_fields(e, "UnityEngine.RenderSettings")?;
    let ambient =
        source.map(|_| crate::world6::RenderSettings6::decode(&settings).ambient_linear());
    let mut env = json!({"sun":sun,"ambient":ambient,"show_sky":false,"bloom":0.0,"tonemap":"none","temporal_aa":false,"ambient_occlusion":0.0});
    let scene=e.world()?.active_scene;
    let dynamic=e.gfx()?.indirect.environment(scene);
    if let Some(coeff) = dynamic.map(volumes::diffuse_sh).or_else(||volumes::irradiance(&settings, linear)) {
        env["diffuse_sh"] = json!(coeff);
    }
    volumes::fog(&settings, linear, &mut env);
    volumes.apply(e, vm, camera, &mut env)?;
    Ok(env)
}

pub(crate) fn candidates(e: &Engine) -> Result<Vec<(i32, i32)>> {
    let w = e.world()?;
    let mut out = Vec::new();
    for &id in &w.order {
        let Some(o) = w.objects.get(&id) else {
            continue;
        };
        let Kind::Component(c) = &o.kind else {
            continue;
        };
        if !matches!(o.class, 23 | 161 | renderer::CLASS_SKINNED_MESH_RENDERER)
            || !c.fields.bool("m_Enabled").unwrap_or(c.enabled)
            || !w.active_in_hierarchy(c.go)
            || c.fields.bool("m_ForceRenderingOff") == Some(true)
        {
            continue;
        }
        let go = w.go(c.go)?;
        if go.scene != ASSET_SCENE {
            out.push((id, go.layer));
        }
    }
    Ok(out)
}

/// Active ParticleSystems (class 198) with an enabled ParticleSystemRenderer
/// (199) on the same GameObject: (system, renderer, layer).
/// The enabled ParticleSystemRenderer beside ParticleSystem `ps`.
fn particle_renderer(e: &Engine, ps: i32) -> Result<Option<i32>> {
    let w = e.world()?;
    let go = w.go(w.owner(ps)?)?;
    Ok(go.components.iter().copied().find(|r| {
        w.objects.get(r).is_some_and(|o| {
            o.class == crate::particles::PARTICLE_SYSTEM_RENDERER
                && matches!(&o.kind, Kind::Component(rc) if rc.fields.bool("m_Enabled").unwrap_or(rc.enabled) && rc.fields.bool("m_ForceRenderingOff") != Some(true))
        })
    }))
}

/// Enabled SubModule entries of `ps`: (child system, type, probability).
pub(crate) fn sub_emitters(e: &Engine, vm: &mut Runtime, ps: i32) -> Result<Vec<(i32, i64, f32)>> {
    let (entries, file) = props::with_fields(e, ps, |f,file| {
        let entries = f.fields("SubModule").filter(|m| m.bool("enabled").unwrap_or(false))
            .and_then(|m| m.array("subEmitters")).unwrap_or_default().to_vec();
        (entries,file)
    })?;
    let mut out = Vec::with_capacity(entries.len());
    for entry in entries {
        let crate::managed::Value::Struct(entry) = entry else { continue };
        let Some(p) = entry.pptr("emitter") else { continue };
        if p.path_id == 0 {
            continue;
        }
        let child = if p.file_id == props::INSTANCE_FILE {
            Some(p.path_id as i32)
        } else if let Some(file) = file {
            let v = crate::native::loader::load_pptr(e, vm, file, p)?;
            e.world()?.try_id(&v)
        } else {
            None
        };
        if let Some(child) = child
            && child != ps
        {
            let probability = entry.float("emitProbability").unwrap_or(1.0) as f32;
            out.push((child, entry.int("type").unwrap_or(0), probability.clamp(0., 1.)));
        }
    }
    Ok(out)
}

fn particle_candidates(e: &Engine) -> Result<Vec<(i32, i32, i32)>> {
    let w = e.world()?;
    let mut out = Vec::new();
    for &id in &w.order {
        let Some(o) = w.objects.get(&id) else { continue };
        let Kind::Component(c) = &o.kind else { continue };
        if o.class != crate::particles::PARTICLE_SYSTEM || !w.active_in_hierarchy(c.go) {
            continue;
        }
        let go = w.go(c.go)?;
        if go.scene == ASSET_SCENE {
            continue;
        }
        let renderer = go.components.iter().copied().find(|r| {
            w.objects.get(r).is_some_and(|o| {
                o.class == crate::particles::PARTICLE_SYSTEM_RENDERER
                    && matches!(&o.kind, Kind::Component(rc) if rc.fields.bool("m_Enabled").unwrap_or(rc.enabled) && rc.fields.bool("m_ForceRenderingOff") != Some(true))
            })
        });
        if let Some(r) = renderer {
            out.push((id, r, go.layer));
        }
    }
    Ok(out)
}

/// Legacy particle emitters (EllipsoidParticleEmitter, MeshParticleEmitter)
/// of active scene objects with their layers.
fn legacy_candidates(e: &Engine) -> Result<Vec<(i32, i32)>> {
    use crate::native::bind::particles::legacy;
    let w = e.world()?;
    let mut out = Vec::new();
    for &id in &w.order {
        let Some(o) = w.objects.get(&id) else { continue };
        let Kind::Component(c) = &o.kind else { continue };
        if !legacy::is_emitter(o.class) || !w.active_in_hierarchy(c.go) {
            continue;
        }
        let go = w.go(c.go)?;
        if go.scene != ASSET_SCENE {
            out.push((id, go.layer));
        }
    }
    Ok(out)
}

fn texture_revisions(
    e: &Engine,
    materials: &[Option<UnityMaterial>],
    atlas: Option<atlas::Receiver>,
) -> Result<Vec<(i32, Option<u64>)>> {
    let gfx = e.gfx()?;
    let ids = materials
        .iter()
        .flatten()
        .flat_map(|m| m.textures.values().map(|t| t.texture.path_id as i32))
        .chain(atlas.into_iter().flat_map(|a| std::iter::once(a.color).chain(a.direction)))
        .collect::<BTreeSet<_>>();
    Ok(ids
        .into_iter()
        .map(|id| (id, gfx.textures.get(&id).map(|p| p.revision)))
        .collect())
}

// Serialize uniform words directly. Going through json! for every animated
// draw expanded each u32 to a Value and then cloned the entire array again.
#[derive(serde::Serialize)]
#[serde(untagged)]
enum WorldOp {
    Other(Value),
    Program {
        op: &'static str,
        id: u32,
        program: Box<crysirror_scene::program::ProgramSpec>,
    },
    Block {
        op: &'static str,
        block: u32,
        words: Option<std::sync::Arc<Vec<u32>>>,
    },
}

/// Bytes and commands of one submission; the host refuses larger batches.
const BATCH_BYTES: usize = 3 << 20;
const BATCH_COMMANDS: usize = 4096;

/// `CRYSIRROR_UNITY_PROGRAM_TRACE`: print which members of a retained
/// program changed, two levels deep.
fn trace_program_change(id: u32, prev: &crysirror_scene::program::ProgramSpec, next: &crysirror_scene::program::ProgramSpec) {
    if std::env::var_os("CRYSIRROR_UNITY_PROGRAM_TRACE").is_none() {
        return;
    }
    let (Ok(a), Ok(b)) = (serde_json::to_value(prev), serde_json::to_value(next)) else { return };
    fn walk(path: &str, a: &Value, b: &Value, depth: usize, out: &mut Vec<String>) {
        if a == b {
            return;
        }
        match (a, b) {
            (Value::Object(x), Value::Object(y)) if depth > 0 => {
                for (k, v) in y {
                    walk(&format!("{path}.{k}"), x.get(k).unwrap_or(&Value::Null), v, depth - 1, out);
                }
            }
            (Value::Array(x), Value::Array(y)) if depth > 0 && x.len() == y.len() => {
                for (i, (v, w)) in x.iter().zip(y).enumerate() {
                    walk(&format!("{path}[{i}]"), v, w, depth - 1, out);
                }
            }
            _ => out.push(format!("{path}: {} -> {}", short(a), short(b))),
        }
    }
    fn short(v: &Value) -> String {
        let s = v.to_string();
        if s.len() > 80 { format!("{}...", &s[..80]) } else { s }
    }
    let mut out = Vec::new();
    walk("", &a, &b, 4, &mut out);
    eprintln!("program {id} {}", out.join(" | "));
}

#[derive(Default, serde::Serialize)]
struct WorldBatch {
    world: Vec<WorldOp>,
}

impl WorldBatch {
    fn push(&mut self, value: Value) {
        self.world.push(WorldOp::Other(value));
    }

    /// The commands in order as encoded batches within the host's limits.
    fn encode(&self) -> Result<Vec<Vec<u8>>> {
        const HEAD: &[u8] = br#"{"world":["#;
        let mut out = Vec::new();
        let mut batch = HEAD.to_vec();
        let mut commands = 0;
        for op in &self.world {
            let start = batch.len();
            if commands > 0 {
                batch.push(b',');
            }
            serde_json::to_writer(&mut batch, op)?;
            if commands > 0 && (batch.len() > BATCH_BYTES || commands == BATCH_COMMANDS) {
                let mut next = HEAD.to_vec();
                next.extend_from_slice(&batch[start + 1..]);
                batch.truncate(start);
                batch.extend_from_slice(b"]}");
                out.push(std::mem::replace(&mut batch, next));
                commands = 0;
            }
            commands += 1;
        }
        if commands > 0 {
            batch.extend_from_slice(b"]}");
            out.push(batch);
        }
        Ok(out)
    }

    fn update(&mut self, id: u32, program: &crysirror_scene::program::ProgramSpec) {
        self.world.push(WorldOp::Program {
            op: "set_program",
            id,
            program: Box::new(program.clone()),
        });
    }

    /// Bring a retained program from `prev` to `next`, sending only the
    /// constant blocks when nothing else changed.
    fn revise(&mut self, id: u32, prev: &crysirror_scene::program::ProgramSpec, next: &crysirror_scene::program::ProgramSpec) {
        trace_program_change(id, prev, next);
        match prev.uniform_delta(next) {
            Some(blocks) => self.push(json!({"op":"set_program_uniforms","id":id,"blocks":blocks})),
            None => self.update(id, next),
        }
    }
}

impl Presentation {
    pub(in crate::native) fn encoded_bytes(&self) -> usize {
        self.encoded.values().map(|png| png.capacity()).sum()
    }

    /// The VFX entity of one ParticleSystem: serialized modules with script
    /// edits, the renderer's material and texture, playback and transform.
    fn particle_entry(
        &mut self,
        e: &Engine,
        vm: &mut Runtime,
        host: &mut dyn HostServices,
        client: ClientId,
        ps: i32,
        renderer_id: i32,
        program: Option<crysirror_vfx::BillboardProgram>,
    ) -> Result<Option<RetainedParticles>> {
        let playback = crate::native::bind::particles::presented(e, ps)?;
        let mut key = {
            let w = e.world()?;
            let go = w.owner(ps)?;
            ParticleKey {
                program: program.clone(),
                system_rev: w.obj(ps)?.rev,
                renderer_rev: w.obj(renderer_id)?.rev,
                values_rev: crate::native::bind::particles::values_revision(e)?,
                materials: Vec::new(),
                world: w.world_matrix(w.transform_of(go)?)?.to_cols_array(),
                emitting: playback.emitting,
                paused: playback.paused,
                restarts: playback.restarts,
                time: None,
                explicit: None,
                emitted: crate::native::bind::particles::emitted(e, ps)?,
            }
        };
        let explicit = crate::native::bind::particles::explicit(e, ps)?;
        key.explicit = explicit.as_ref().map(|(revision, _)| *revision);
        let needed = key.needs_instance(self.particles.get(&ps).map(|p| p.system.revision));
        key.materials = renderer::shared_materials(e, vm, renderer_id)?;
        if let Some((cached, entry)) = self.particle_cache.get(&ps) {
            let mut probe = key.clone();
            // A time-dependent conversion is redone at 1/256 time steps.
            probe.time = cached.time.map(|_| (playback.time * 256.0) as u32);
            if *cached == probe {
                return Ok(if needed { entry.clone() } else { None });
            }
        }
        // Even dormant systems need their coordinate frame published for a
        // subsequent SetParticles. Only the world simulation slot is deferred.
        let entry = self.convert_particles(e, vm, host, client, ps, renderer_id, &playback, program)?;
        let dependent = entry.as_ref().is_some_and(|(_, d)| *d);
        key.time = dependent.then(|| (playback.time * 256.0) as u32);
        let mut entry = entry.map(|(r, _)| r);
        if let Some(main) = entry.as_mut().and_then(|r| r.system.emitters.first_mut()) {
            main.emitted = key.emitted;
        }
        if let (Some(entry), Some((_, list))) = (&mut entry, explicit)
            && let Some(main) = entry.system.emitters.first_mut()
            && main.target == crysirror_vfx::SimulationTarget::Cpu
        {
            main.capacity = main.capacity.max(list.len() as u32);
            main.explicit = Some(list);
        }
        self.particle_cache.insert(ps, (key, entry.clone()));
        Ok(if needed { entry } else { None })
    }

    /// The VFX entity of a legacy emitter: its simulated particles as the
    /// explicit particles of one CPU emitter, drawn by its ParticleRenderer.
    fn legacy_entry(&mut self, e: &Engine, vm: &mut Runtime, host: &mut dyn HostServices, client: ClientId, id: i32) -> Result<Option<RetainedParticles>> {
        use crate::native::bind::particles::legacy;
        use crate::gltf::{mirror_point, mirror_quat};
        let Some(frame) = legacy::frame(e, vm, id)? else { return Ok(None) };
        let name = {
            let w = e.world()?;
            super::super::world::entity_label(&w.obj(w.owner(id)?)?.name, id)
        };
        let Some(material) = model::materials(e, vm, frame.renderer)?.into_iter().next().flatten() else {
            self.warn_once(e, format!("ParticleRenderer {} {name}: no material", frame.renderer));
            return Ok(None);
        };
        let Some((blend, tint, soft, _)) = crate::particles::shader_blend(&material) else {
            self.warn_once(e, format!("ParticleRenderer {} {name}: particle shader {} is not converted", frame.renderer, material.shader));
            return Ok(None);
        };
        let texture = match material.texture("_MainTex") {
            Some(t) => crate::native::session::texture_path(e, host, client, t.texture.path_id as i32)?,
            None => None,
        };
        let (facing, columns, rows, frames, fps) = legacy::render_mode(&frame.renderer_fields, frame.mean_energy);
        let mut particles = frame.particles;
        for p in &mut particles {
            p.color = [0, 1, 2, 3].map(|i| (p.color[i] * tint[i]).clamp(0., 64.));
            p.color[3] = p.color[3].min(1.);
        }
        let emitter = crysirror_vfx::EmitterSpec {
            id: "legacy".into(),
            space: if frame.world_space { crysirror_vfx::SimulationSpace::World } else { crysirror_vfx::SimulationSpace::Local },
            capacity: (particles.len() as u32).max(1),
            seed: 1,
            spawn: crysirror_vfx::SpawnSpec { rate: 0.0.into(), looping: false, burst_looping: false, auto_start: false, ..Default::default() },
            render: crysirror_vfx::RenderSpec::Sprite { texture, columns, rows, frames, fps, soft_distance: if soft { 0.5 } else { 0. }, triplanar_coverage: None, blend, facing },
            explicit: Some(particles),
            ..Default::default()
        };
        let system = crysirror_vfx::SystemSpec { emitters: vec![emitter], revision: 0, enabled: true, ..Default::default() };
        let (_, rot, pos) = if frame.world_space { (Vec3::ONE, glam::Quat::IDENTITY, Vec3::ZERO) } else { frame.world.to_scale_rotation_translation() };
        let q = glam::Quat::from_array(mirror_quat(rot.to_array())).normalize();
        let (x, y, z) = q.to_euler(EulerRot::XYZ);
        let transform = json!({"translation": mirror_point(pos.to_array()), "rotation_degrees": [x.to_degrees(), y.to_degrees(), z.to_degrees()], "scale": [1.0, 1.0, 1.0]});
        Ok(Some(RetainedParticles { transform, system, trails: None }))
    }

    fn convert_particles(
        &mut self,
        e: &Engine,
        vm: &mut Runtime,
        host: &mut dyn HostServices,
        client: ClientId,
        ps: i32,
        renderer_id: i32,
        playback: &crate::native::bind::particles::Presented,
        program: Option<crysirror_vfx::BillboardProgram>,
    ) -> Result<Option<(RetainedParticles, bool)>> {
        use crate::gltf::{mirror_point, mirror_quat};
        let fields = crate::native::bind::particles::effective_fields(e, vm, ps)?;
        let (renderer_fields, _) = props::component_fields(e, renderer_id)?;
        let (world, name) = {
            let w = e.world()?;
            let go = w.owner(ps)?;
            (w.world_matrix(w.transform_of(go)?)?, super::super::world::entity_label(&w.obj(go)?.name, ps))
        };
        let material = model::materials(e, vm, renderer_id)?.into_iter().next().flatten();
        let seed = (ps as u32).wrapping_mul(0x9e37_79b9) | 1;
        let mut import = match crate::particles::convert_pass(&fields, Some(&renderer_fields), world, material.as_ref(), seed, playback.time, program) {
            Ok(i) => i,
            Err(err) => {
                self.warn_once(e, format!("ParticleSystem {ps} {name}: {err:#}"));
                return Ok(None);
            }
        };
        if !import.notes.is_empty() {
            self.warn_once(e, format!("ParticleSystem {ps} {name}: {}", import.notes.join("; ")));
        }
        if let Some(t) = import.texture
            && let Some(path) = crate::native::session::texture_path(e, host, client, t.path_id as i32)?
        {
            for emitter in &mut import.system.emitters {
                if let crysirror_vfx::RenderSpec::Sprite { texture, .. } = &mut emitter.render {
                    *texture = Some(path.clone());
                }
            }
        }
        self.attach_sub_emitters(e, vm, host, client, ps, &mut import)?;
        import.system.revision = playback.restarts;
        import.system.enabled = playback.emitting;
        import.system.paused = playback.paused;
        let q = glam::Quat::from_array(mirror_quat(import.rotation)).normalize();
        let engine = glam::Mat4::from_rotation_translation(q, glam::Vec3::from(mirror_point(import.position)));
        let local = import.system.emitters.first().is_some_and(|m| m.space == crysirror_vfx::SimulationSpace::Local);
        crate::native::bind::particles::publish(e, ps, &import.system, engine, world, local)?;
        let (x, y, z) = q.to_euler(EulerRot::XYZ);
        let transform = json!({"translation": mirror_point(import.position), "rotation_degrees": [x.to_degrees(), y.to_degrees(), z.to_degrees()], "scale": [1.0, 1.0, 1.0]});
        let trails = fields.fields("TrailModule").filter(|m| m.bool("enabled")==Some(true) && m.int("mode").unwrap_or(0)==0)
            .map(|m| std::sync::Arc::new(m.clone()));
        Ok(Some((RetainedParticles { transform, system: import.system, trails }, import.time_dependent)))
    }

    /// SubModule children become emitters of the parent system, spawned by
    /// parent particle events at the parent particle. Birth, collision and
    /// death are converted; a birth child spawns its burst once at the birth
    /// (Unity keeps a birth child emitting over the parent's life), and
    /// trigger-volume children are reported. Script-driven manual children
    /// publish their own explicit particles below. Each child spawns its total
    /// burst count (one without bursts) in the parent's emission frame.
    fn attach_sub_emitters(&mut self, e: &Engine, vm: &mut Runtime, host: &mut dyn HostServices, client: ClientId, ps: i32, import: &mut crate::particles::ParticleImport) -> Result<()> {
        let refs = sub_emitters(e, vm, ps)?;
        if refs.is_empty() || import.system.emitters.len() != 1 {
            return Ok(());
        }
        for (index, (child, kind, probability)) in refs.into_iter().enumerate() {
            let event = match kind {
                0 => crysirror_vfx::EventKind::Birth,
                1 => crysirror_vfx::EventKind::Collision,
                2 => crysirror_vfx::EventKind::Death,
                4 => continue,
                _ => {
                    self.warn_once(e, format!("ParticleSystem {ps}: sub-emitter type {kind} is not converted"));
                    continue;
                }
            };
            let Some(renderer_id) = particle_renderer(e, child)? else { continue };
            let fields = crate::native::bind::particles::effective_fields(e, vm, child)?;
            let (renderer_fields, _) = props::component_fields(e, renderer_id)?;
            let world = {
                let w = e.world()?;
                w.world_matrix(w.transform_of(w.owner(child)?)?)?
            };
            let material = model::materials(e, vm, renderer_id)?.into_iter().next().flatten();
            let seed = (child as u32).wrapping_mul(0x9e37_79b9) | 1;
            let mut sub = match crate::particles::convert(&fields, Some(&renderer_fields), world, material.as_ref(), seed, 0.) {
                Ok(i) => i,
                Err(err) => {
                    self.warn_once(e, format!("ParticleSystem {ps} sub-emitter {child}: {err:#}"));
                    continue;
                }
            };
            let Some(mut emitter) = sub.system.emitters.pop() else { continue };
            if let Some(t) = sub.texture
                && let Some(path) = crate::native::session::texture_path(e, host, client, t.path_id as i32)?
                && let crysirror_vfx::RenderSpec::Sprite { texture, .. } = &mut emitter.render
            {
                *texture = Some(path);
            }
            let count = emitter.spawn.bursts.iter().map(|b| b.count).sum::<u32>().max(1);
            emitter.id = format!("sub{index}");
            emitter.spawn.rate = 0.0.into();
            emitter.spawn.bursts.clear();
            emitter.spawn.looping = true;
            emitter.spawn.auto_start = true;
            let parent_capacity = import.system.emitters[0].capacity;
            emitter.capacity = emitter.capacity.max(count.saturating_mul(parent_capacity).min(16_384));
            import.system.emitters[0].events.push(crysirror_vfx::EventHandler { event, emitter: emitter.id.clone(), count, inherit_velocity: 0., probability });
            import.system.emitters.push(emitter);
        }
        Ok(())
    }

    fn warn_once(&mut self, e: &Engine, message: String) {
        if self.warnings.len() < 1024 && self.warnings.insert(message.clone()) {
            e.warn(message);
        }
    }

    pub fn sync(
        &mut self,
        e: &Engine,
        vm: &mut Runtime,
        host: &mut dyn HostServices,
        client: ClientId,
        screen: Vec2,
        skies: &[super::skybox::Submission],
    ) -> Result<Option<ViewLayer>> {
        self.lighting_report.clear();
        let report = super::draw_report().is_some();
        let renderers = candidates(e)?;
        let mut systems = particle_candidates(e)?;
        if report {
            use std::fmt::Write;
            let w = e.world()?;
            let mut scene = 0;
            let mut enabled = 0;
            let mut active = 0;
            let mut linked = 0;
            let mut layers = BTreeMap::new();
            for &id in w.component_ids(renderer::CLASS_SKINNED_MESH_RENDERER) {
                let Some(Kind::Component(c)) = w.objects.get(&id).map(|o| &o.kind) else { continue };
                let Ok(go) = w.go(c.go) else { continue };
                if go.scene == ASSET_SCENE { continue; }
                scene += 1;
                if !c.fields.bool("m_Enabled").unwrap_or(c.enabled) { continue; }
                enabled += 1;
                if !w.active_in_hierarchy(c.go) || c.fields.bool("m_ForceRenderingOff") == Some(true) { continue; }
                active += 1;
                *layers.entry(go.layer).or_insert(0usize) += 1;
                if c.fields.pptr("m_Mesh").is_some_and(|p| p.path_id != 0) { linked += 1; }
            }
            let _ = writeln!(self.lighting_report,
                "SkinnedCandidates scene={scene} enabled={enabled} active={active} linked={linked} layers={layers:?}");
        }
        // Sub-emitter children are drawn as emitters of their parents.
        let mut children = BTreeSet::new();
        for &(ps, _, _) in &systems {
            for (child, kind, _) in sub_emitters(e, vm, ps)? {
                if kind != 4 || !crate::native::bind::particles::manual_visible(e, child)? {
                    children.insert(child);
                }
            }
        }
        systems.retain(|(ps, _, _)| !children.contains(ps));
        let legacy = legacy_candidates(e)?;
        let mut chosen = None;
        let scripted = {
            let g = e.gfx()?;
            !g.draw_queue.is_empty() || g.brg.any()
        };
        if scripted || !renderers.is_empty() || !systems.is_empty() || !legacy.is_empty() || !skies.is_empty() {
            for (order, cam) in camera::cameras(e)?.into_iter().enumerate().rev() {
                let (f, _) = props::component_fields(e, cam)?;
                let mask = mask_value(&f, "m_CullingMask");
                if !(scripted || skies.iter().any(|s| s.camera == cam) || renderers.iter().any(|&(_, layer)| layer_matches(mask, layer))
                    || systems.iter().any(|&(_, _, layer)| layer_matches(mask, layer))
                    || legacy.iter().any(|&(_, layer)| layer_matches(mask, layer)))
                    || !super::screen_camera(&f)
                {
                    continue;
                }
                let view = camera::view(e, cam)?;
                let [x, y, width, height] = view.pixel;
                if !(width > 0. && height > 0.) {
                    continue;
                }
                if let Some(camera) = camera_data(&view) {
                    chosen = Some((
                        camera,
                        mask,
                        ViewLayer {
                            order,
                            camera: cam,
                            rect: [x, screen.y - y - height, width, height],
                            renderers: 0,
                            skins: 0,
                            sky_passes: 0,
                        },
                    ));
                    break;
                }
            }
        }
        let pass = if let Some((cam,mask,view))=&mut chosen && !{let gfx=e.gfx()?;gfx.srp.active} {
            let pass=camera::pass::Pass::begin(e,vm,view.camera,None)?;
            let (fields,_)=props::component_fields(e,view.camera)?;
            *mask=mask_value(&fields,"m_CullingMask");
            if let Some(updated)=camera_data(&camera::view(e,view.camera)?) { *cam=updated; }
            Some(pass)
        } else { None };
        let mut uploads = Vec::new();
        self.batch_bounds.retire();
        // Once per extraction; don't acquire the Gfx lock again for each
        // mesh in the common case that no renderer overrides its bounds.
        let have_bounds_overrides = !e.gfx()?.renderer_bounds.is_empty();
        self.image_uris.retain(|_, uri| uri.strong_count() != 0);
        let mut shadow_only = 0usize;
        let mut rejected_batches = 0usize;
        let mut released = Vec::new();
        let mut next = BTreeMap::new();
        let mut next_particles = BTreeMap::new();
        let mut visible_renderers = std::collections::HashSet::new();
        let mut next_programs = BTreeMap::new();
        let mut lightmaps = atlas::List::default();
        let overrides = std::env::var_os("CRYSIRROR_UNITY_PROGRAMS");
        let desktop = cfg!(any(target_os = "macos", target_os = "windows", target_os = "linux"));
        let hd_material_view = e.gfx()?.srp.hd_material_view;
        if hd_material_view && chosen.is_some() {
            self.warn_once(e, "HDRP requires general compute and submitted no scene draws; rendering mesh materials with the shared PBR path".into());
        }
        if report {
            use std::fmt::Write;
            let gfx = e.gfx()?;
            let _ = writeln!(self.lighting_report,
                "WorldInput camera={:?} candidates={} srp={} submitted_cameras={} hd_material_view={}",
                chosen.as_ref().map(|(_,_,v)| v.camera), renderers.len(), gfx.srp.active,
                gfx.srp.submitted.order.len(), hd_material_view);
        }
        let program_mode = !hd_material_view && overrides.as_ref().map_or(desktop && programs::forward_profile(&e.unity_version), |v| v != "0");
        // Billboards are selected by executable shader and stream layout.
        let particle_programs = overrides.as_ref().map_or(desktop, |v| v != "0");
        self.programs.begin_frame();
        let mut ops = WorldBatch::default();
        let mut env = None;
        let prepared: Result<()> = (|| {
            if let Some((camera, mask, view)) = &mut chosen {
                if let Some(sky) = skies.iter().find(|s| s.camera == view.camera) {
                    match programs::draw_sky(&mut self.programs, e, vm, host, client, sky, screen.to_array()) {
                        Ok(specs) => {
                            for (index, spec) in specs.into_iter().enumerate() {
                                let eid = 0x6000_0000 + index as u32;
                                match self.program_entities.get(&eid) {
                                    None => ops.push(json!({"op":"spawn","entity":{"id":eid,"name":format!("sky#{index}"),"geometry":crysirror_scene::model::Geometry::Program(spec.clone())}})),
                                    Some(prev) if *prev != spec => ops.revise(eid, prev, &spec),
                                    Some(_) => {}
                                }
                                next_programs.insert(eid, spec);
                                view.sky_passes += 1;
                            }
                        }
                        Err(err) => self.warn_once(e, format!("camera {} sky program: {err:#}", view.camera)),
                    }
                }
                let reflections = if program_mode {
                    programs::Reflections::read(e, vm).unwrap_or_else(|err| {
                        self.warn_once(e, format!("camera {} environment: {err:#}", view.camera));
                        Default::default()
                    })
                } else { Default::default() };
                let probes = if program_mode {
                    Some(crate::native::bind::light_probes::current_probes(e, vm)?)
                } else { None };
                let (linear, shadows) = {
                    let settings = e.settings()?;
                    (settings.quality.color_space == 1, settings.quality.shadows() != 0)
                };
                let mut lights = directionals(e, linear, shadows)?;
                lights.choose_shared(*mask, &renderers);
                let shared = lights.scene;
                let frame = if program_mode {
                    Some(programs::Frame::with_lights(e, view.camera, [screen.x, screen.y], lights)?)
                } else { None };
                // Resolve streamed sprite inputs before large static meshes
                // exhaust the shared frame budget. Keep the original order of
                // world commands and never give particles a second budget.
                let mut staged_particles = HashMap::new();
                let particle_frame = if !program_mode && particle_programs && !systems.is_empty() {
                    Some(programs::Frame::new(e, view.camera, [screen.x,screen.y])?)
                } else { None };
                for &(ps, renderer_id, layer) in &systems {
                    if !layer_matches(*mask, layer) {
                        continue;
                    }
                    let eid = 0x5000_0000 | (ps as u32 & 0x0fff_ffff);
                    let draw = if let Some(frame) = frame.as_ref().or(particle_frame.as_ref()) {
                        match programs::draw_particles(&mut self.programs,e,vm,host,client,frame,renderer_id,eid) {
                            Ok(draw) => draw,
                            Err(err) => {
                                self.warn_once(e,format!("particle renderer {renderer_id}: {err:#}"));
                                None
                            }
                        }
                    } else { None };
                    if let Some(draw) = draw {
                        staged_particles.insert(ps, draw);
                    }
                }
                let count_skins = |items: &[(i32, i32)]| -> Result<usize> {
                    let w = e.world()?;
                    Ok(items.iter().filter(|(id, layer)| layer_matches(*mask, *layer)
                        && w.objects.get(id).is_some_and(|o| o.class == renderer::CLASS_SKINNED_MESH_RENDERER)).count())
                };
                let mut renderers=renderers;
                if report {
                    self.lighting_report.push_str(&format!("SkinnedView mask={:#010x} in_mask={}", *mask, count_skins(&renderers)?));
                }
                let camera_view = camera::view(e, view.camera)?;
                lod::filter(e, &camera_view, &mut renderers)?;
                if report {
                    self.lighting_report.push_str(&format!(" after_lod={}", count_skins(&renderers)?));
                }
                let clip = props::with_fields(e,view.camera,|f,_|camera::culling(f,&camera_view))?;
                {
                    let gfx=e.gfx()?;
                    if gfx.srp.active && !hd_material_view {
                        let ids=gfx.srp.submitted.order.get(&view.camera);
                        let rank=ids.into_iter().flatten().enumerate().map(|(n,&id)|(id,n)).collect::<std::collections::HashMap<_,_>>();
                        renderers.retain(|(id,_)|rank.contains_key(id));
                        renderers.sort_by_key(|(id,_)|rank[id]);
                    }
                }
                if report {
                    self.lighting_report.push_str(&format!(" srp={} admitted={}\n", e.gfx()?.srp.active, count_skins(&renderers)?));
                }
                if report && let Some(frame) = &frame {
                    use std::fmt::Write;
                    let (rs, _) = crate::native::bind::auto::static_fields(e, "UnityEngine.RenderSettings")?;
                    let _ = writeln!(self.lighting_report, "Ambient mode={:?} intensity={:?} sky={:?} dynamic={}",
                        rs.int("m_AmbientMode"), rs.float("m_AmbientIntensity"), rs.components("m_AmbientSkyColor"),
                        e.gfx()?.indirect.environment(e.world()?.active_scene).is_some());
                    for (layer, light) in frame.directionals.layers.iter().enumerate() {
                        if let Some(l) = light {
                            let _ = writeln!(self.lighting_report, "ForwardLight layer={layer} id={} radiance={:?}", l.id, l.color * l.intensity);
                        }
                    }
                }
                for (id, layer) in renderers {
                    if !layer_matches(*mask, layer) {
                        continue;
                    }
                    let Some(mid) = renderer::renderer_mesh(e, vm, id)? else {
                        continue;
                    };
                    let (fields, file) = props::component_fields(e, id)?;
                    let batch = renderer::static_batch_range(&fields);
                    // A simulated Cloth replaces the skinned mesh with its
                    // renderer-local result.
                    let cloth = crate::native::bind::cloth::render_mesh(e, id)?;
                    let mut matrix = renderer::draw_matrix(e, vm, id, &fields, file, batch.is_some())?;
                    let (name, skinned) = {
                        let w = e.world()?;
                        let go = w.owner(id)?;
                        (
                            super::super::world::entity_label(&w.obj(go)?.name, id),
                            w.obj(id)?.class == renderer::CLASS_SKINNED_MESH_RENDERER && cloth.is_none(),
                        )
                    };
                    let (revision, level) = match &cloth {
                        Some(c) => (c.revision, 0),
                        None => {
                            let data = mesh::draw_mesh(e, mid)?;
                            (data.revision, mesh_level(&fields, data.lod_count()))
                        }
                    };
                    let renderer_world = matrix;
                    let skin_data = if skinned { e.gfx()?.meshes.get(&mid).and_then(|m| m.skin.clone()) } else { None };
                    let (rig, animation) = if skinned {
                        let Some(s) = skin_data.as_ref() else {
                            self.warn_once(e,format!("SkinnedMeshRenderer {id} {name}: mesh {mid} has no skin channels or blend shapes"));
                            continue;
                        };
                        let (rig, animation) = match skin::capture(e, vm, &fields, file, s) {
                            Ok(r) => r,
                            Err(err) => {
                                self.warn_once(
                                    e,
                                    format!("SkinnedMeshRenderer {id} {name}: {err:#}"),
                                );
                                continue;
                            }
                        };
                        if !rig.bones.is_empty() {
                            matrix = Mat4::IDENTITY;
                        }
                        (Some(rig), Some(animation))
                    } else {
                        (None, None)
                    };
                    // Renderer.shadowCastingMode (TwoSided only changes culling).
                    let mut casting = match fields.int("m_CastShadows").unwrap_or(1) {
                        0 => ShadowCasting::Off,
                        3 => ShadowCasting::Only,
                        _ => ShadowCasting::On,
                    };
                    let override_outside = if have_bounds_overrides {
                        renderer_override_outside(e, id, clip)?
                    } else {
                        None
                    };
                    let outside = if let Some(outside) = override_outside {
                        outside
                    } else if !skinned && cloth.is_none() {
                        let data = mesh::draw_mesh(e, mid)?;
                        let bounds = match batch {
                            Some(range) => self.batch_bounds.get(mid, &data, range),
                            None => Some(data.bounds),
                        };
                        bounds.is_some_and(|bounds| lod::outside(clip * matrix, bounds))
                    } else { false };
                    if outside {
                        rejected_batches += usize::from(batch.is_some());
                        if !casting.casts() || frame.as_ref().is_some_and(|f| f.shadows.is_none()) {
                            continue;
                        }
                        casting = ShadowCasting::Only;
                    }
                    if let (Some(rig), Some(pose)) = (&rig, &animation)
                        && e.gfx()?.track_skin_buffers
                    {
                        skinned_buffers::capture(e, vm, id, mid, renderer_world, rig, pose)?;
                    }
                    // Off-camera casters still cast into the visible scene.
                    // Their depth pass consumes coverage, never baked lighting.
                    let atlas = if casting.visible() && !skinned && cloth.is_none() {
                        lightmaps.receiver(e, vm, &fields)?
                    } else { None };
                    let mut program_drawn = false;
                    let mut program_materials = None;
                    // Original shader programs for static meshes whose every
                    // submesh has a translated pass. A shadow-casting one
                    // keeps its PBR form as a shadow-only caster.
                    if let Some(frame) = frame.as_ref().filter(|_| casting.visible() && cloth.is_none() && atlas.is_none()) {
                        let local_probe = probes.as_ref().map(|pr| pr.sample_renderer(e, vm, id)).transpose()?.flatten();
                        // A skinned renderer deforms into its root bone's space
                        // (the renderer's own without bones).
                        let deformation = match (&rig, &skin_data) {
                            (Some(rig), Some(k)) => {
                                let made = (|| -> Result<(programs::Deformation, Mat4)> {
                                    let root = skin::draw_space(e, vm, id, !rig.bones.is_empty(), renderer_world)?;
                                    let frames = skin::frame_weights(&k.shapes, &props::floats(fields.get("m_BlendShapeWeights"), 0).unwrap_or_default())?;
                                    let palette = if rig.bones.is_empty() { Vec::new() } else { skin::palette(e, rig, k, root)? };
                                    Ok((programs::Deformation { palette, frames }, root))
                                })();
                                match made {
                                    Ok(d) => Some(d),
                                    Err(err) => {
                                        self.warn_once(e, format!("renderer {id} {name}: program deformation: {err:#}"));
                                        None
                                    }
                                }
                            }
                            _ => None,
                        };
                        let program_ready = !skinned || deformation.is_some();
                        let object = deformation.as_ref().map_or(matrix, |(_, root)| *root);
                        let ids = if program_ready { renderer::shared_materials(e, vm, id)? } else { Vec::new() };
                        let count = mesh::draw_mesh(e, mid)?.submeshes.len();
                        let subs: Vec<usize> = match batch {
                            Some((first, n)) => (first..first + n).collect(),
                            None => (0..count).collect(),
                        };
                        let modes = {
                            let gfx = e.gfx()?;
                            if gfx.srp.active { gfx.srp.submitted.modes_of(view.camera, id) } else { Vec::new() }
                        };
                        let mut specs = Vec::new();
                        // Draws wanted: a pipeline may run several passes of
                        // a material, or none.
                        let mut wanted = 0;
                        'submeshes: for (k, &s) in subs.iter().enumerate() {
                            let mat = ids.get(k).or(ids.last()).copied().flatten();
                            let passes = match mat {
                                Some(mat) => programs::material_passes(e, vm, mat, &modes)?,
                                None => vec![programs::PassChoice::Forward],
                            };
                            wanted += passes.len();
                            let Some(mat) = mat else { break };
                            for choice in passes {
                            match programs::draw(&mut self.programs, e, vm, host, client, frame, mid, (s, level), mat, object, deformation.as_ref().map(|(d, _)| d), fields.bool("m_ReceiveShadows").unwrap_or(true), (id, k), local_probe, layer, &reflections, fields.int("m_ReflectionProbeUsage").unwrap_or(1), choice) {
                                Ok(Some(spec)) => specs.push((specs.len(), spec)),
                                Ok(None) => break 'submeshes,
                                Err(err) => {
                                    self.warn_once(e, format!("renderer {id} {name}: program draw: {err:#}"));
                                    break 'submeshes;
                                }
                            }
                            }
                        }
                        if skinned && report && self.lighting_report.len() < 16384 {
                            use std::fmt::Write;
                            let _ = writeln!(self.lighting_report, "Skin id={id} name={name:?} layer={layer} mesh={mid} programs={}/{} materials={ids:?} probe={:?}",
                                specs.len(), subs.len(), local_probe.map(|sh| [sh[0], sh[9], sh[18]]));
                        }
                        if specs.len() == wanted && !subs.is_empty() && program_ready {
                            for (k, spec) in specs {
                                let eid = 0x4000_0000u32 | ((id as u32 & 0x00ff_ffff) << 5) | (k as u32 & 31);
                                match self.program_entities.get(&eid) {
                                    None => ops.push(json!({"op":"spawn","entity":{"id":eid,"name":format!("{name}#{k}"),"geometry":serde_json::to_value(crysirror_scene::model::Geometry::Program(spec.clone()))?}})),
                                    Some(prev) if *prev != spec => ops.revise(eid, prev, &spec),
                                    Some(_) => {}
                                }
                                next_programs.insert(eid, spec);
                            }
                            visible_renderers.insert(id);
                            view.renderers += 1;
                            view.skins += usize::from(skinned);
                            if !casting.casts() {
                                continue;
                            }
                            casting = ShadowCasting::Only;
                            program_drawn = true;
                            let gfx = e.gfx()?;
                            let mut key = Vec::with_capacity(ids.len());
                            for (slot, m) in ids.iter().enumerate() {
                                key.push(match m {
                                    Some(m) => {
                                        let block = gfx.property_blocks.get(&(id, slot as i32)).or_else(|| gfx.property_blocks.get(&(id, -1))).cloned();
                                        Some((gfx.materials.get(m).cloned().context("program material not loaded")?, block))
                                    }
                                    None => None,
                                });
                            }
                            program_materials = Some(key);
                        }
                    }
                    let Some((transform, residual)) = split_transform(matrix) else {
                        continue;
                    };
                    let prev = self.retained.get(&id);
                    // A program-drawn renderer's shadow-only form is kept while
                    // its mesh, materials, blocks and texture pixels are unchanged.
                    let reuse = prev.filter(|p| {
                        p.geometry.mesh == mid
                            && p.geometry.revision == revision
                            && p.geometry.level == level
                            && p.geometry.batch == batch
                            && p.geometry.rig == rig
                            && p.casting == casting
                            && matches!((&p.program_materials, &program_materials), (Some(a), Some(b)) if same_materials(a, b))
                            && p.geometry.atlas == atlas
                            && texture_revisions(e, &p.geometry.materials, atlas).is_ok_and(|t| t == p.geometry.textures)
                    });
                    let mut geom = match reuse {
                        Some(p) => Geometry { residual, ..p.geometry.clone() },
                        None => {
                            let mut materials = model::materials(e, vm, id)?;
                            if !casting.visible() {
                                for m in materials.iter_mut().flatten() {
                                    model::shadow_inputs(m)?;
                                }
                            }
                            let textures = texture_revisions(e, &materials, atlas)?;
                            Geometry { mesh: mid, revision, level, batch, materials, rig, textures, residual, atlas }
                        }
                    };
                    let changed = prev.is_none_or(|p| p.geometry != geom);
                    shadow_only += usize::from(!casting.visible());
                    let mut leases = Vec::new();
                    let asset = if changed {
                        let decoded = match &cloth {
                            Some(c) => c.clone(),
                            None => mesh::draw_mesh(e, mid)?,
                        };
                        let mut publish = |png: &[u8]| -> Result<String> {
                            let path = host.upload_model_image(client, png, "png")?;
                            let uri = path.relative().rsplit('/').next().unwrap_or_default().to_owned();
                            Ok(uri)
                        };
                        let revision = |id| Ok(e.gfx()?.textures.get(&id).map_or(0, |p| p.revision));
                        let mut images = model::ModelImages {
                            encoded: &mut self.encoded, revision: Some(&revision), publish: Some(model::Publication { uris: &mut self.image_uris, leases: &mut leases, register: &mut publish }),
                        };
                        let glb =
                            match model::build(&name, &decoded, &geom, animation.as_ref(), |tex| {
                                Ok(material::model_pixels(e, tex)?)
                            }, &mut images) {
                                Ok(glb) => glb,
                                Err(err) => {
                                    e.warn(format!("renderer {id} {name}: {err:#}"));
                                    None
                                }
                            };
                        geom.textures = texture_revisions(e, &geom.materials, atlas)?;
                        match glb {
                            Some(b) => {
                                let asset = host.upload_model(client, id as u32, &b)?;
                                uploads.push(asset.clone());
                                Some(asset)
                            }
                            None => None,
                        }
                    } else {
                        prev.and_then(|p| p.asset.clone())
                    };
                    if let Some(asset) = &asset {
                        visible_renderers.insert(id);
                        if !program_drawn {
                            view.renderers += 1;
                            view.skins += usize::from(skinned);
                        }
                        if prev.and_then(|p| p.asset.as_ref()) != Some(asset) || prev.is_some_and(|p| p.casting != casting) {
                            if prev.is_some_and(|p| p.asset.is_some()) {
                                ops.push(json!({"op":"despawn","id":id as u32}));
                            }
                            ops.push(json!({"op":"spawn","entity":{"id":id as u32,"name":name,"geometry":{"kind":"scene","asset":asset.relative()},"transform":transform,"animation":animation,"shadow_casting":casting}}));
                        } else {
                            if prev.is_some_and(|p| p.transform != transform) {
                                ops.push(
                                json!({"op":"set_transform","id":id as u32,"transform":transform}),
                            );
                            }
                            if prev.is_some_and(|p| p.animation != animation) {
                                ops.push(json!({"op":"set_animation","id":id as u32,"animation":animation}));
                            }
                        }
                    } else if prev.is_some_and(|p| p.asset.is_some()) {
                        ops.push(json!({"op":"despawn","id":id as u32}));
                    }
                    next.insert(
                        id,
                        Retained {
                            geometry: geom,
                            image_leases: if !changed {
                                prev.expect("unchanged retained model").image_leases.clone()
                            } else if asset.is_some() {
                                leases.into()
                            } else {
                                Default::default()
                            },
                            transform,
                            asset,
                            animation,
                            casting,
                            program_materials,
                        },
                    );
                }
                // Script-issued draws: the Graphics.DrawMesh queue and the
                // instances BatchRendererGroup culling left visible. They
                // have no renderer component, so they use synthetic keys
                // and their per-instance values as the key's property block.
                let mut transient = Vec::new();
                let mut tree_shadows = Vec::new();
                {
                    let g = e.gfx()?;
                    for d in g.draw_queue.iter().filter(|d| d.camera.is_none_or(|c| c == view.camera)) {
                        if let Some(renderer) = d.shadow_prototype {
                            if layer_matches(*mask, d.layer) {
                                tree_shadows.push((Some(renderer), d.clone()));
                            }
                        } else if let Some(m) = d.material {
                            let instance = d.instance.as_ref();
                            if instance.is_some_and(|i| i.casting != 0) && layer_matches(*mask,d.layer) {
                                tree_shadows.push((None,d.clone()));
                            }
                            if !instance.is_some_and(|i| i.casting == 3) {
                                transient.push((d.mesh, d.submesh, m, d.matrix, d.layer,
                                    instance.is_none_or(|i| i.receive), instance.and_then(|i| i.block.clone()), false));
                            }
                        }
                    }
                }
                // Program meshes alone never enter the scene shadow pass.
                // Reuse a retained alpha-cutout caster for each prototype instance.
                for (i, (renderer, draw)) in tree_shadows.into_iter().enumerate() {
                    let (mid,matrix)=(draw.mesh,draw.matrix);
                    let Some((transform, residual)) = split_transform(matrix) else { continue };
                    let id = 0x6e00_0000_i32.checked_add(i32::try_from(i)?).context("tree entity index")?;
                    let decoded = mesh::draw_mesh(e, mid)?;
                    let (mut materials,batch) = if let Some(renderer) = renderer {
                        (model::materials(e,vm,renderer)?,None)
                    } else {
                        let Some(mat)=draw.material else {continue};
                        let block=draw.instance.as_ref().and_then(|i|i.block.as_deref());
                        (vec![Some(model::draw_material(e,vm,mat,block)?)],Some((draw.submesh as usize,1)))
                    };
                    for m in materials.iter_mut().flatten() { model::shadow_inputs(m)?; }
                    let textures = texture_revisions(e, &materials, None)?;
                    let geometry = Geometry { mesh: mid, revision: decoded.revision, level: 0, batch,
                        materials, atlas: None, rig: None, textures, residual };
                    let prev = self.retained.get(&id);
                    let asset = if let Some(p) = prev.filter(|p| p.geometry == geometry) {
                        p.asset.clone()
                    } else {
                        let mut images = model::ModelImages::embedded(&mut self.encoded);
                        let glb = model::build("tree shadow", &decoded, &geometry, None,
                            |tex| Ok(material::model_pixels(e, tex)?), &mut images)?;
                        let Some(glb) = glb else { continue };
                        let asset = host.upload_model(client, id as u32, &glb)?;
                        uploads.push(asset.clone());
                        Some(asset)
                    };
                    let Some(path) = asset.as_ref() else { continue };
                    if prev.and_then(|p| p.asset.as_ref()) != Some(path) {
                        if prev.is_some() { ops.push(json!({"op":"despawn","id":id as u32})); }
                        ops.push(json!({"op":"spawn","entity":{"id":id as u32,"name":"tree shadow",
                            "geometry":{"kind":"scene","asset":path.relative()},"transform":transform,
                            "shadow_casting":ShadowCasting::Only}}));
                    } else if prev.is_some_and(|p| p.transform != transform) {
                        ops.push(json!({"op":"set_transform","id":id as u32,"transform":transform}));
                    }
                    shadow_only += 1;
                    next.insert(id, Retained {geometry, image_leases:Default::default(), transform, asset,
                        animation:None, casting:ShadowCasting::Only, program_materials:None});
                }
                for i in crate::native::bind::batch_renderer_group::visible(e, vm, view.camera)? {
                    transient.push((i.mesh, i.submesh, i.material, i.matrix, i.layer, i.receive, Some(std::sync::Arc::new(i.values)), i.invert));
                }
                if frame.is_none() && !transient.is_empty() {
                    self.warn_once(e, "script mesh draws are presented only by the program renderer".into());
                }
                if let Some(frame) = frame.as_ref() {
                    for (n, (mesh_id, sub, mat, matrix, layer, receive, values, invert)) in transient.into_iter().enumerate() {
                        if !layer_matches(*mask, layer) {
                            continue;
                        }
                        let key = i32::MIN + n as i32;
                        {
                            let mut g = e.gfx()?;
                            match values {
                                Some(v) => { g.property_blocks.insert((key, -1), v); }
                                None => { g.property_blocks.remove(&(key, -1)); }
                            }
                        }
                        let modes: Vec<String> = if e.gfx()?.srp.active {
                            ["SRPDefaultUnlit", "UniversalForward", "UniversalForwardOnly", "LightweightForward"].map(String::from).into()
                        } else { Vec::new() };
                        for (pass, choice) in programs::material_passes(e, vm, mat, &modes)?.into_iter().enumerate() {
                        match programs::draw(&mut self.programs, e, vm, host, client, frame, mesh_id, (sub.max(0) as usize, 0), mat, matrix, None, receive, (key, 0), None, layer, &reflections, 1, choice) {
                            Ok(Some(mut spec)) => {
                                if invert {
                                    use crysirror_scene::program::Cull;
                                    spec.state.cull = match spec.state.cull {
                                        Cull::None => Cull::None,
                                        Cull::Front => Cull::Back,
                                        Cull::Back => Cull::Front,
                                    };
                                }
                                let eid = 0x7000_0000 | (pass as u32 & 7) << 25 | (n as u32 & 0x01ff_ffff);
                                match self.program_entities.get(&eid) {
                                    None => ops.push(json!({"op":"spawn","entity":{"id":eid,"name":format!("draw#{n}"),"geometry":crysirror_scene::model::Geometry::Program(spec.clone())}})),
                                    Some(prev) if *prev != spec => ops.revise(eid, prev, &spec),
                                    Some(_) => {}
                                }
                                next_programs.insert(eid, spec);
                                view.renderers += 1;
                            }
                            Ok(None) => {}
                            Err(err) => self.warn_once(e, format!("script mesh draw {mesh_id}: {err:#}")),
                        }
                        }
                        e.gfx()?.property_blocks.remove(&(key,-1));
                    }
                }
                for &(ps, renderer_id, layer) in &systems {
                    if !layer_matches(*mask, layer) { continue; }
                    let eid = 0x5000_0000 | (ps as u32 & 0x0fff_ffff);
                    let draw = staged_particles.remove(&ps);
                    let layout = draw.as_ref().map(|(layout,_)|layout.clone());
                    let Some(mut entry) = self.particle_entry(e, vm, host, client, ps, renderer_id, layout)? else { continue };
                    if let Some(module) = &entry.trails {
                        crate::native::bind::particles::trails::advance(e, ps, module)?;
                    }
                    crate::native::bind::particles::apply_manual(e, ps, &mut entry.system)?;
                    if let Some((_,spec))=draw {
                        match self.program_entities.get(&eid) {
                            None => ops.push(json!({"op":"spawn","entity":{"id":eid,"name":format!("billboards:{ps}"),"geometry":crysirror_scene::model::Geometry::Program(spec.clone())}})),
                            Some(prev) if *prev != spec => ops.revise(eid, prev, &spec),
                            Some(_) => {}
                        }
                        next_programs.insert(eid,spec);
                    }
                    view.renderers += 1;
                    match self.particles.get(&ps) {
                        None => {
                            let name = {
                                let w = e.world()?;
                                super::super::world::entity_label(&w.obj(w.owner(ps)?)?.name, ps)
                            };
                            ops.push(json!({"op":"spawn","entity":{"id":ps as u32,"name":format!("particles:{name}"),"transform":entry.transform,"vfx":entry.system}}));
                        }
                        Some(prev) => {
                            if prev.transform != entry.transform {
                                ops.push(json!({"op":"set_transform","id":ps as u32,"transform":entry.transform}));
                            }
                            if prev.system != entry.system {
                                ops.push(json!({"op":"set_vfx","id":ps as u32,"vfx":entry.system}));
                            }
                        }
                    }
                    visible_renderers.insert(renderer_id);
                    next_particles.insert(ps, entry);
                }
                for &(id, layer) in &legacy {
                    if !layer_matches(*mask, layer) {
                        continue;
                    }
                    let Some(entry) = self.legacy_entry(e, vm, host, client, id)? else { continue };
                    view.renderers += 1;
                    match self.particles.get(&id) {
                        None => {
                            let name = {
                                let w = e.world()?;
                                super::super::world::entity_label(&w.obj(w.owner(id)?)?.name, id)
                            };
                            ops.push(json!({"op":"spawn","entity":{"id":id as u32,"name":format!("legacy-particles:{name}"),"transform":entry.transform,"vfx":entry.system}}));
                        }
                        Some(prev) => {
                            if prev.transform != entry.transform {
                                ops.push(json!({"op":"set_transform","id":id as u32,"transform":entry.transform}));
                            }
                            if prev.system != entry.system {
                                ops.push(json!({"op":"set_vfx","id":id as u32,"vfx":entry.system}));
                            }
                        }
                    }
                    {
                        let w = e.world()?;
                        if let Some(&renderer) = w.go(w.owner(id)?)?.components.iter().find(|&&rid|
                            w.objects.get(&rid).is_some_and(|o| o.class == crate::native::bind::particles::legacy::RENDERER)
                        ) {
                            visible_renderers.insert(renderer);
                        }
                    }
                    next_particles.insert(id, entry);
                }
                if view.renderers > 0 || view.sky_passes > 0 {
                    if self.camera.as_ref() != Some(camera) {
                        ops.push(json!({"op":"set_camera","camera":camera}));
                    }
                    let mut new = environment(e, vm, &mut self.volumes, view.camera, shared)?;
                    if let Some((id, contribution)) = self.volumes.lut
                        && let Some(pixels) = material::pixels(e, id)?
                    {
                        if (2..=64).contains(&pixels.height) && pixels.width == pixels.height * pixels.height {
                            if let Some(texture) = crate::native::session::texture_path(e, host, client, id)? {
                                new["color_lut"] = json!({"texture":texture,"contribution":contribution});
                            }
                        } else {
                            self.warn_once(e, format!("unsupported color LUT {}x{}",pixels.width,pixels.height));
                        }
                    }
                    if self.environment.as_ref() != Some(&new) {
                        ops.push(json!({"op":"set_environment","environment":new}));
                    }
                    env = Some(new);
                }
            }
            for (&id, r) in &self.retained {
                if let Some(asset) = &r.asset {
                    if !next.contains_key(&id) {
                        ops.push(json!({"op":"despawn","id":id as u32}));
                    }
                    if next.get(&id).and_then(|n| n.asset.as_ref()) != Some(asset) {
                        released.push(asset.clone());
                    }
                }
            }
            for &id in self.particles.keys() {
                if !next_particles.contains_key(&id) {
                    ops.push(json!({"op":"despawn","id":id as u32}));
                }
            }
            for &id in self.program_entities.keys() {
                if !next_programs.contains_key(&id) {
                    ops.push(json!({"op":"despawn","id":id}));
                }
            }
            let (set, removed) = self.programs.block_changes(next_programs.values());
            let block = |(block, words)| WorldOp::Block { op: "set_program_block", block, words };
            ops.world.splice(0..0, set.into_iter().map(block));
            ops.world.extend(removed.into_iter().map(block));
            if !ops.world.is_empty() {
                if std::env::var_os("CRYSIRROR_BATCH_TRACE").is_some() {
                    let mut kinds = std::collections::BTreeMap::<String, (usize, usize)>::new();
                    for op in &ops.world {
                        let k = match op {
                            WorldOp::Other(v) => v.get("op").and_then(|v| v.as_str()).unwrap_or("?").to_owned(),
                            WorldOp::Program { op, .. } => format!("program:{op}"),
                            WorldOp::Block { op, .. } => (*op).to_owned(),
                        };
                        let n = serde_json::to_vec(op).map_or(0, |b| b.len());
                        let e = kinds.entry(k).or_default();
                        e.0 += 1;
                        e.1 += n;
                    }
                    eprintln!("world {kinds:?}");
                }
                for batch in ops.encode()? {
                    host.submit_engine(client, 1, &batch)?;
                }
            }
            Ok(())
        })();
        self.programs.finish_translation();
        if let Err(err) = prepared {
            for p in uploads {
                if !self.retained.values().any(|r| r.asset.as_ref() == Some(&p)) {
                    host.release_model(client, &p)?;
                }
            }
            return Err(err);
        }
        if let Some(pass)=pass {pass.finish(vm)?;}
        // Publish only after successful submission. Shadow-only draws count.
        e.gfx()?.visible_world = visible_renderers;
        self.retained = next;
        if self.particles.len() != next_particles.len()
            && std::env::var_os("CRYSIRROR_UNITY_TRANSITION_REPORT").as_deref() == Some(std::ffi::OsStr::new("1"))
        {
            let emitting = next_particles.values().filter(|p| p.system.enabled).count();
            let emitters: usize = next_particles.values().map(|p| p.system.emitters.len()).sum();
            let capacity: u64 = next_particles.values().flat_map(|p| &p.system.emitters)
                .map(|emitter| u64::from(emitter.capacity)).sum();
            eprintln!("Unity model admission retained={} shadow_only={shadow_only} outside_batches={rejected_batches} encoded_bytes={}",
                self.retained.len(), self.encoded_bytes());
            eprintln!("Unity particles candidates={} legacy={} submitted={} emitting={emitting} emitters={emitters} capacity={capacity}",
                systems.len(), legacy.len(), next_particles.len());
        }
        if !self.particle_cache.is_empty() {
            let w = e.world()?;
            self.particle_cache.retain(|id, _| w.objects.contains_key(id));
        }
        self.particles = next_particles;
        self.program_entities = next_programs;
        self.programs.blocks_sent(self.program_entities.values());
        self.programs.release_unused_images(host, client, &self.program_entities)?;
        self.programs.release_unused_cubes(host, client, &self.program_entities)?;
        self.environment = env;
        let visible = chosen.filter(|(_, _, v)| v.renderers > 0 || v.sky_passes > 0);
        self.camera = visible.as_ref().map(|(c, _, _)| c.clone());
        for p in released {
            host.release_model(client, &p)?;
        }
        Ok(visible.map(|(_, _, v)| v))
    }
}


#[cfg(test)]
mod particle_residency {
    use super::ParticleKey;

    #[test]
    fn defer_dormant_but_preserve_manual_pause_and_drain() {
        let mut key = ParticleKey {
            program: None,
            system_rev: 0,
            renderer_rev: 0,
            values_rev: 0,
            materials: Vec::new(),
            world: [0.; 16],
            emitting: false,
            paused: false,
            restarts: 0,
            time: None,
            explicit: None,
            emitted: 0,
        };
        assert!(!key.needs_instance(None));
        key.emitting = true;
        assert!(key.needs_instance(None));
        key.emitting = false;
        assert!(key.needs_instance(Some(0)));
        key.restarts += 1;
        assert!(!key.needs_instance(Some(0)));
        key.paused = true;
        assert!(key.needs_instance(None));
        key.paused = false;
        key.explicit = Some(1);
        assert!(key.needs_instance(None));
        key.explicit = None;
        key.emitted = 1;
        assert!(key.needs_instance(None));
    }
}

#[cfg(test)]
mod modern_lightmap_tests;
