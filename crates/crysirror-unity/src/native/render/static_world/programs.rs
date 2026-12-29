// SPDX-License-Identifier: MPL-2.0
//! Unity renderers drawn by their original shader programs: the material's
//! Shader pass for the forward base light (or an unlit pass) is selected by
//! keywords, its D3D11 vertex and pixel programs are translated by
//! `crysirror-dxbc`, and the engine supplies the constant buffers Unity
//! fills (object/camera matrices, time, lighting, fog and material
//! properties by name) plus textures, samplers and the pass state.
//!
//! Projection matrices are Unity's Direct3D ones (reversed depth); the
//! translated vertex stage returns standard depth for the world renderer.
pub(crate) mod sky;
mod shared;
mod billboards;
pub(crate) mod reflections;
pub(crate) use reflections::Reflections;
pub(crate) use billboards::draw_particles;
mod wind;
mod lights;
#[cfg(test)]
mod wave_test;
pub(crate) use sky::draw_sky;
use super::super::super::{
    Engine,
    bind::{camera, material, mesh, props},
    gfx::MaterialData,
};
use crate::shader::{self, Param, ParamKind, PassState, ShaderInfo, SubProgram};
use anyhow::{Context, Result, bail, ensure};
use crysirror_dxbc::{Binding, Linkage, SampleType, Shader, TextureDim, Translation};
use crysirror_scene::program::{self as sp, BindingLayout, ProgramPackage, ProgramSpec};
use glam::{Mat4, Vec3, Vec4};
use crysirror_dotnet::clr::fast_hash::HashMap;
use std::collections::BTreeSet;
use std::sync::Arc;

pub(super) fn forward_profile(version: &str) -> bool {
    // Releases whose shader serialization and forward constants are known.
    let release = {
        let mut parts = version.split('.').map(|p| p.parse::<u32>().unwrap_or(0));
        (parts.next().unwrap_or(0), parts.next().unwrap_or(0))
    };
    matches!(release, (2017, 4) | (2018, 2) | (2019, 4)) || (2020..7000).contains(&release.0)
}

pub(super) struct Translated {
    vertex: Translation,
    fragment: Translation,
    vs: SubProgram,
    ps: SubProgram,
    state: PassState,
    queue_tag: Option<String>,
    /// Textures named by the subshader's GrabPasses.
    grab_names: Vec<String>,
    texture_defaults: std::collections::BTreeMap<String, String>,
    gamma_properties: BTreeSet<String>,
    declared: Declared,
    /// The fragment stage's shadow map slot, read from the sun shadow mask.
    visibility: Option<u32>,
}

/// Declared numeric properties with their (ShaderPropertyType, default),
/// which serve materials that do not store them.
type Declared = std::collections::BTreeMap<String, (i64, [f32; 4])>;

/// Shaders, translations and uploaded packages, cached by identity.
#[derive(Default)]
pub(crate) struct Programs {
    wind: wind::Cache,
    // Only cold variant translation needs the decompressed DXBC. Release
    // it at frame completion. Parsed metadata is shared with the script API.
    blobs: HashMap<i32, shader::ProgramBlob>,
    translations: HashMap<(i32, Vec<String>, PassChoice), Option<Arc<Translated>>>,
    packages: HashMap<(i32, u64, (usize, usize), bool, i32, Vec<String>, PassChoice), String>,
    pub(crate) failures: BTreeSet<String>,
    draws: Draws,
    cubes: HashMap<i32, String>,
    cube_versions: HashMap<i32,u32>,
    cube_requests: BTreeSet<i32>,
    /// One current (pixel revision, content-addressed asset) per texture.
    textures: HashMap<i32, (u64, String)>,
    // Keep uploads for a partially assembled pass across budget boundaries.
    requested_images: BTreeSet<i32>,
    /// Upload bytes left this frame (raw texels or package bytes); the
    /// host bounds a frame's generated assets and other layers need their
    /// share. A frame always admits one upload so large ones progress.
    pub(crate) budget: u64,
    pub(crate) uploaded_this_frame: bool,
    /// Buffers scripts bound, shared by the draws reading them.
    blocks: shared::Blocks,
}

/// Program texture and package upload bytes per frame.
pub(crate) const UPLOAD_BYTES_PER_FRAME: u64 = 24 << 20;

enum Upload {
    Ready(String),
    /// Over this frame's upload budget.
    Later,
    /// Not a Texture2D with pixels.
    None,
}

impl Programs {
    /// The program texture asset of a Texture2D at its current pixels:
    /// a losslessly compressed surface in a generated GLB.
    fn texture(&mut self, e: &Engine, host: &mut dyn crysirror_core::service::HostServices, client: crysirror_core::state::ClientId, id: i32) -> Result<Upload> {
        self.requested_images.insert(id);
        // Serialized Texture2D data is already backed by the asset bundle.
        // Keep its encoded resource, not a second full-size CPU decode. Guest
        // writes, external handles and sparse pages still use their live pixels.
        let revision = e.gfx()?.textures.get(&id).map_or(0, |p| p.revision);
        if let Some((rev, path)) = self.textures.get(&id) && *rev == revision {
            return Ok(Upload::Ready(path.clone()));
        }
        static BC_PROFILE: std::sync::OnceLock<(bool, bool)> = std::sync::OnceLock::new();
        let (low_memory, full_authored) = *BC_PROFILE.get_or_init(|| {
            let low = std::env::var_os("CRYSIRROR_LOW_MEMORY_3D").is_some_and(|v| v == "1");
            // Preserve the full authored mip chain on Metal. Mutable, sparse
            // and incomplete assets still use the normal pixel route. The GPU
            // backend checks BC sampling support and has an RGBA fallback.
            let full = !low && cfg!(any(target_os = "macos", target_os = "windows", target_os = "linux"))
                && std::env::var_os("CRYSIRROR_UNITY_FULL_AUTHORED_BC")
                    .map_or(cfg!(target_os = "macos"), |v| v == "1");
            (low, full)
        });
        if (low_memory || full_authored)
            && let Some((bytes, payload)) = material::authored_program_bc(e, id, self.budget, self.uploaded_this_frame, full_authored)?
        {
            let Some(payload) = payload else { return Ok(Upload::Later); };
            if !self.reserve(bytes) { return Ok(Upload::Later); }
            return self.publish_texture(host, client, id, revision, &payload);
        }
        // Check the extent before decoding an over-budget image. Do not
        // repeatedly expand a large texture while preceding uploads drain.
        if self.uploaded_this_frame && e.world()?.obj(id)?.class == material::CLASS_TEXTURE_2D {
            let (w, h) = material::texture_size(e, id)?;
            if w > 0 && h > 0 && w as u64 * h as u64 * 4 > self.budget {
                return Ok(Upload::Later);
            }
        }
        static COMPACT_BC_BASE: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        if cfg!(any(target_os = "macos", target_os = "windows", target_os = "linux"))
            && *COMPACT_BC_BASE.get_or_init(|| std::env::var_os("CRYSIRROR_UNITY_COMPACT_BC_BASE").is_some_and(|v| v == "1"))
            && let Some((rgba_bytes, payload)) = material::compact_program_bc_base(e, id)?
        {
            // Preserve admission accounting and the existing RGBA mip upload
            // path even though the CPU transport owns only the authored blocks.
            if !self.reserve(rgba_bytes) { return Ok(Upload::Later); }
            return self.publish_texture(host, client, id, revision, &payload);
        }
        let Some(pixels) = material::model_pixels(e, id)?.filter(|p| p.width > 0 && p.height > 0) else { return Ok(Upload::None) };
        if std::env::var_os("CRYSIRROR_UNITY_PUBLISH_TRACE").is_some() {
            let obj = e.world()?.obj(id).map(|o| (o.class, o.name.clone())).ok();
            eprintln!("publish pixels texture={id} object={obj:?} size={}x{}", pixels.width, pixels.height);
        }
        if !self.reserve(pixels.rgba.len() as u64) {
            return Ok(Upload::Later);
        }
        // Serialized targets carry m_MipMap, runtime descriptors store
        // useMipMap in bit 0. Missing information keeps the existing policy.
        let class = e.world()?.obj(id)?.class;
        let single_level = crate::native::bind::rendertexture::is_render_texture(class)
            && props::with_fields(e, id, |f, _| {
                f.int("m_Flags").map(|v| v & 1).or_else(|| f.int("m_MipMap")) == Some(0)
            })?;
        let glb = if single_level {
            sp::encode_rgba_base_level(pixels.width, pixels.height, &pixels.rgba)?
        } else {
            sp::encode_rgba_texture_pixels(pixels.width, pixels.height, &pixels.rgba)?
        };
        self.publish_texture(host, client, id, pixels.revision, &glb)
    }

    fn publish_texture(&mut self, host: &mut dyn crysirror_core::service::HostServices, client: crysirror_core::state::ClientId, id: i32, revision: u64, glb: &[u8]) -> Result<Upload> {
        let slot = 0x6200_0000u32 ^ (id as u32 & 0x00ff_ffff);
        if std::env::var_os("CRYSIRROR_UNITY_PUBLISH_TRACE").is_some() {
            eprintln!("publish texture={id} revision={revision} bytes={}", glb.len());
        }
        let path = match host.upload_model(client, slot, glb) {
            Ok(p) => p.relative().to_owned(),
            Err(crysirror_core::Error::Limit(_)) => return Ok(Upload::Later),
            Err(err) => return Err(err.into()),
        };
        if let Some(old) = self.replace_texture(id, revision, &path) {
            host.release_model(client, &crysirror_core::path::VfsPath::new(crysirror_core::path::Mount::Asset, &old)?)?;
        }
        Ok(Upload::Ready(path))
    }

    // An identical blit increments the Unity revision but reuses the host URI.
    // Retiring that URI would invalidate the newly installed binding as well.
    fn replace_texture(&mut self, id: i32, revision: u64, path: &str) -> Option<String> {
        self.textures.insert(id, (revision, path.to_owned()))
            .map(|(_, old)| old)
            .filter(|old| old != path)
    }

    fn unused_images<'a>(&self, paths: impl Iterator<Item = &'a str>) -> Vec<i32> {
        let active: std::collections::HashSet<_> = paths.collect();
        self.textures.iter().filter_map(|(&id, (_, path))| {
            (!self.requested_images.contains(&id) && !active.contains(path.as_str())).then_some(id)
        }).collect()
    }

    pub(super) fn release_unused_images(
        &mut self,
        host: &mut dyn crysirror_core::service::HostServices,
        client: crysirror_core::state::ClientId,
        active: &std::collections::BTreeMap<u32, ProgramSpec>,
    ) -> Result<()> {
        use crysirror_core::path::{Mount, VfsPath};
        if self.textures.is_empty() {
            return Ok(());
        }
        let unused = self.unused_images(active.values()
            .flat_map(|draw| draw.textures.iter().filter_map(|t| t.image.as_deref())));
        if unused.is_empty() {
            return Ok(());
        }
        let mut retired = BTreeSet::new();
        for id in unused {
            let path = &self.textures[&id].1;
            host.release_model(client, &VfsPath::new(Mount::Asset, path)?)?;
            retired.insert(self.textures.remove(&id).unwrap().1);
        }
        // A culled renderer can return later with the same material and
        // revision. Force it to resolve its inputs again on reappearance.
        self.draws.0.retain(|_, draw| !draw.textures.iter()
            .any(|t| t.image.as_ref().is_some_and(|p| retired.contains(p))));
        Ok(())
    }

    pub(crate) fn finish_translation(&mut self) {
        self.blobs.clear();
    }

    pub(crate) fn begin_frame(&mut self) {
        self.wind.begin_frame();
        self.blocks.begin_frame();
        self.cube_requests.clear();
        self.requested_images.clear();
        self.budget = UPLOAD_BYTES_PER_FRAME;
        self.uploaded_this_frame = false;
    }

    /// Camera volume inputs have a separate 16 MiB admission window on
    /// desktop. Only one sky is submitted per frame. Smaller targets share
    /// the normal limit. Allow a first oversized upload just as for meshes.
    fn with_volume_budget<T>(&mut self, run: impl FnOnce(&mut Self) -> T) -> T {
        if !cfg!(any(target_os = "macos", target_os = "windows", target_os = "linux")) {
            return run(self);
        }
        let budget = std::mem::replace(&mut self.budget, 16 << 20);
        let started = std::mem::replace(&mut self.uploaded_this_frame, false);
        let result = run(self);
        self.budget = budget;
        self.uploaded_this_frame = started;
        result
    }

    /// Reserve `bytes` of this frame's upload budget.
    fn reserve(&mut self, bytes: u64) -> bool {
        if self.uploaded_this_frame && bytes > self.budget {
            return false;
        }
        self.budget = self.budget.saturating_sub(bytes);
        self.uploaded_this_frame = true;
        true
    }
}

fn factor(v: f32) -> sp::Factor {
    use sp::Factor as F;
    // UnityEngine.Rendering.BlendMode.
    match v as i32 {
        0 => F::Zero,
        1 => F::One,
        2 => F::Dst,
        3 => F::Src,
        4 => F::OneMinusDst,
        5 => F::SrcAlpha,
        6 => F::OneMinusSrc,
        7 => F::DstAlpha,
        8 => F::OneMinusDstAlpha,
        9 => F::SrcAlphaSaturated,
        10 => F::OneMinusSrcAlpha,
        _ => F::One,
    }
}

fn blend_op(v: f32) -> sp::BlendOp {
    match v as i32 {
        1 => sp::BlendOp::Subtract,
        2 => sp::BlendOp::ReverseSubtract,
        3 => sp::BlendOp::Min,
        4 => sp::BlendOp::Max,
        _ => sp::BlendOp::Add,
    }
}

fn compare(v: f32) -> sp::Compare {
    use sp::Compare as C;
    // UnityEngine.Rendering.CompareFunction (0 = disabled: always passes).
    match v as i32 {
        1 => C::Never,
        2 => C::Less,
        3 => C::Equal,
        4 => C::LessEqual,
        5 => C::Greater,
        6 => C::NotEqual,
        7 => C::GreaterEqual,
        _ => C::Always,
    }
}

fn state(pass: &PassState, m: &MaterialData, declared: &Declared) -> sp::ProgramState {
    let floats = |n: &str| m.floats.get(n).copied().or_else(|| declared.get(n).map(|(_, d)| d[0]));
    let b = &pass.blend[0];
    let (src, dst, sa, da) = (b.src.resolve(&floats), b.dst.resolve(&floats), b.src_alpha.resolve(&floats), b.dst_alpha.resolve(&floats));
    let blend = (!(src == 1. && dst == 0. && sa == 1. && da == 0.)).then(|| {
        [
            sp::BlendComponent { src: factor(src), dst: factor(dst), op: blend_op(b.op.resolve(&floats)) },
            sp::BlendComponent { src: factor(sa), dst: factor(da), op: blend_op(b.op_alpha.resolve(&floats)) },
        ]
    });
    sp::ProgramState {
        blend,
        write_mask: b.mask.resolve(&floats) as u8,
        depth_compare: compare(pass.z_test.resolve(&floats)),
        depth_write: pass.z_write.resolve(&floats) != 0.,
        cull: match pass.cull.resolve(&floats) as i32 {
            0 => sp::Cull::None,
            1 => sp::Cull::Front,
            _ => sp::Cull::Back,
        },
        depth_bias: pass.offset_units.resolve(&floats) as i32,
        depth_bias_slope: pass.offset_factor.resolve(&floats),
    }
}

/// The pass drawn for a forward renderer: ForwardBase, else a pass with no
/// light mode (Always/Vertex/unlit).
fn light_mode(p: &shader::Pass) -> &str {
    p.state.tags.get("LIGHTMODE").or_else(|| p.tags.get("LIGHTMODE")).map(String::as_str).unwrap_or("")
}

/// Which pass of a shader a draw runs.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub(crate) enum PassChoice {
    /// The built-in renderer's forward pass.
    #[default]
    Forward,
    /// A pass of a sky material, drawn on the sky's own geometry.
    Sky(usize),
    /// Sub-shader and pass a scriptable pipeline asked for.
    Pipeline(usize, usize),
}

/// The passes a pipeline draws for the light modes it lists: of each mode
/// the first pass, in the first sub-shader made for `pipeline`. `None`: no
/// sub-shader is for this pipeline.
fn pipeline_passes(info: &ShaderInfo, pipeline: &str, modes: &[String]) -> Option<Vec<PassChoice>> {
    let (si, ss) = info.sub_shaders.iter().enumerate().find(|(_, s)| {
        s.tags.get("RENDERPIPELINE").is_none_or(|t| t.is_empty() || pipeline.split(',').any(|p| p.trim().eq_ignore_ascii_case(t)))
    })?;
    let mut out = Vec::new();
    for mode in modes {
        let found = ss.passes.iter().position(|p| {
            let tag = light_mode(p);
            p.kind == 0 && !p.extra_stages && (tag.eq_ignore_ascii_case(mode) || (tag.is_empty() && mode.eq_ignore_ascii_case("SRPDefaultUnlit")))
        });
        if let Some(pi) = found && !out.contains(&PassChoice::Pipeline(si, pi)) {
            out.push(PassChoice::Pipeline(si, pi));
        }
    }
    Some(out)
}

/// The passes drawn for a material: those of the running pipeline's light
/// modes, else the forward pass.
pub(crate) fn material_passes(e: &Engine, vm: &mut crysirror_dotnet::clr::Runtime, material_id: i32, modes: &[String]) -> Result<Vec<PassChoice>> {
    if modes.is_empty() {
        return Ok(vec![PassChoice::Forward]);
    }
    let Some(shader) = material::material(e, vm, material_id)?.shader else { return Ok(vec![PassChoice::Forward]) };
    let info = material::shader_info(e, shader)?;
    Ok(pipeline_passes(&info, &material::render_pipeline_tag()?, modes).unwrap_or_else(|| vec![PassChoice::Forward]))
}

fn select_pass(info: &ShaderInfo) -> Option<(usize, usize)> {
    for want in ["ForwardBase", ""] {
        for (si, ss) in info.sub_shaders.iter().enumerate() {
            for (pi, p) in ss.passes.iter().enumerate() {
                if p.kind != 0 || p.extra_stages {
                    continue;
                }
                let mode = light_mode(p);
                let mode = if mode.eq_ignore_ascii_case("Always") { "" } else { mode };
                if mode.eq_ignore_ascii_case(want) {
                    return Some((si, pi));
                }
            }
        }
    }
    None
}

impl Programs {
    fn translate(&mut self, e: &Engine, shader_id: i32, keywords: &BTreeSet<String>, choice: PassChoice) -> Option<Arc<Translated>> {
        let key = (shader_id, keywords.iter().cloned().collect::<Vec<_>>(), choice);
        if let Some(t) = self.translations.get(&key) {
            return t.clone();
        }
        let result = (|| -> Result<Translated> {
            let info = material::shader_info(e,shader_id)?;
            let (si, pi) = match choice {
                PassChoice::Sky(index) => (0, index),
                PassChoice::Pipeline(si, pi) => (si, pi),
                PassChoice::Forward => select_pass(&info).with_context(|| format!("{}: no forward or unlit pass", info.name))?,
            };
            let pass = info.sub_shaders.get(si).and_then(|s| s.passes.get(pi)).context("missing shader pass")?;
            let vs = shader::select(&pass.vertex, keywords).context("no vertex variant")?.clone();
            // The fragment variant of the chosen vertex variant: its keywords, or
            // the best subset of them (stages may strip unused keywords).
            let ps = pass.fragment.iter().find(|f| f.keywords == vs.keywords && f.tier == vs.tier).or_else(|| shader::select(&pass.fragment, &vs.keywords)).context("no fragment variant")?.clone();
            if !self.blobs.contains_key(&shader_id) {
                let bytes = props::with_fields(e,shader_id,|f,_| shader::d3d11_blob(f))??;
                self.blobs.insert(shader_id,bytes);
            }
            let blob = &self.blobs[&shader_id];
            let (vs, ps) = (vs.resolved(blob)?, ps.resolved(blob)?);
            let v = Shader::parse(shader::program(blob, vs.blob_index)?)?;
            let f = Shader::parse(shader::program(blob, ps.blob_index)?)?;
            let unlinked = Linkage::unlinked(&v.outputs, &f.inputs);
            ensure!(unlinked.is_empty(), "{}: fragment variant {:?} reads {unlinked:?}, which vertex variant {:?} does not write", info.name, ps.keywords, vs.keywords);
            let varyings = Linkage::varyings(&v.outputs, &f.inputs);
            let vertex = v.to_wgsl(0, &Linkage { inputs: Default::default(), outputs: varyings.clone(), reversed_depth: true }).with_context(|| format!("{} vertex", info.name))?;
            let link = Linkage { inputs: varyings, outputs: Default::default(), reversed_depth: false };
            let blend = &pass.state.blend[0];
            // Translation is cached across materials. Only specialize a
            // fixed blend state, never one driven by material properties.
            let straight = blend.src.property.is_none() && blend.src.value == 5.
                && blend.dst.property.is_none() && blend.dst.value == 10.
                && blend.op.property.is_none() && blend.op.value == 0.;
            let visibility = match choice {
                PassChoice::Pipeline(..) => ps.textures.iter().find(|t| MAIN_SHADOW_MAPS.contains(&t.name.as_str())).map(|t| t.slot),
                _ => None,
            };
            let options = crysirror_dxbc::wgsl::Options { straight_alpha: straight, visibility };
            let fragment = crysirror_dxbc::wgsl::translate_pixel(&f, 1, &link, options).with_context(|| format!("{} fragment", info.name))?;
            let queue_tag = info.sub_shaders[si].tags.get("QUEUE").or_else(|| pass.tags.get("QUEUE")).cloned();
            let grab_names = info.sub_shaders[si].passes.iter().filter(|p| p.kind == 2 && !p.texture_name.is_empty()).map(|p| p.texture_name.clone()).collect();
            // ShaderLab Color and [Gamma] properties are supplied in sRGB.
            // Global vectors do not go through material color conversion.
            let gamma_properties = info.properties.iter()
                .filter(|p| p.ty == 0 || p.flags & 8 != 0 || p.attributes.iter().any(|a| a == "Gamma"))
                .map(|p| p.name.clone()).collect();
            let declared = info.properties.iter().filter(|p| p.ty != 4).map(|p| (p.name.clone(), (p.ty, p.default))).collect();
            Ok(Translated { vertex, fragment, vs, ps, gamma_properties, declared, visibility, state: pass.state.clone(), queue_tag, grab_names, texture_defaults: info.texture_defaults.clone() })
        })();
        let value = match result {
            Ok(t) => Some(Arc::new(t)),
            Err(err) => {
                let msg = match choice {
                    PassChoice::Sky(i) => format!("sky pass {i} shader {shader_id}: {err:#}"),
                    _ => format!("shader {shader_id} [{}]: {err:#}; drawn by the PBR approximation", key.1.join(" ")),
                };
                if self.failures.insert(msg.clone()) {
                    e.warn(msg);
                }
                None
            }
        };
        self.translations.insert(key, value.clone());
        value
    }
}

/// Per-frame values Unity provides to every draw of a camera.
pub(crate) struct Frame {
    wind: Vec<wind::Zone>,
    points: Vec<lights::Point>,
    /// Additional light indices of each renderer a pipeline draws.
    object_lights: std::collections::HashMap<i32, Arc<[i32]>>,
    anisotropic: i64,
    soft_particles: bool,
    scene: i32,
    pub view: Mat4,
    pub projection: Mat4,
    // Sky draws flatten clip depth. Inverse camera uniforms still need the
    // original invertible projection used for ray and depth reconstruction.
    camera_projection: Mat4,
    pub camera: Vec3,
    pub near: f32,
    pub far: f32,
    pub screen: [f32; 2],
    pub time: f32,
    pub delta: f32,
    pub(super) directionals: super::Directionals,
    /// The light casts shadows (`SHADOWS_SCREEN` draws sample the engine's
    /// screen-space sun shadow mask) at this strength.
    pub shadows: Option<f32>,
    pub ambient: [Vec4; 3],
    radiance: Option<[f32;27]>,
    pub fog_color: Vec4,
    pub fog_params: Vec4,
    /// The fog variant pipeline shaders compile (built-in ones read the
    /// parameters unconditionally).
    pub fog_keyword: Option<&'static str>,
    pub linear: bool,
    /// Hash of the global keywords and the shadow keyword.
    pub keywords: u64,
}

// Aniso 0 opts out even under ForceEnable. wgpu requires linear min,
// mag and mip filters together to sample an anisotropic footprint.
fn mip_filter(filter: i64, requested: i64, quality: i64) -> (sp::Filter, u16) {
    let level = match (filter, requested, quality) {
        (0, _, _) | (_, ..=0, _) | (_, _, 0) => 1,
        (_, _, 2) => requested.clamp(9, 16),
        _ => requested.min(16),
    };
    let mip = if filter == 2 || level > 1 { sp::Filter::Linear } else { sp::Filter::Nearest };
    (mip, level as u16)
}

#[test]
fn sampler_obeys_quality_and_point_filter_opt_out() {
    use sp::Filter::{Linear, Nearest};
    assert_eq!(mip_filter(1, 4, 1), (Linear, 4));
    assert_eq!(mip_filter(1, 4, 0), (Nearest, 1));
    assert_eq!(mip_filter(2, 4, 0), (Linear, 1));
    assert_eq!(mip_filter(0, 8, 2), (Nearest, 1));
    assert_eq!(mip_filter(1, 0, 2), (Nearest, 1));
    assert_eq!(mip_filter(1, 1, 2), (Linear, 9));
    assert_eq!(mip_filter(1, 12, 2), (Linear, 12));
}

/// Unity's Direct3D projection: GL-style `p` remapped to reversed depth
/// (near 1, far 0).
pub(crate) fn d3d_projection(p: Mat4) -> Mat4 {
    let remap = Mat4::from_cols(Vec4::new(1., 0., 0., 0.), Vec4::new(0., 1., 0., 0.), Vec4::new(0., 0., -0.5, 0.), Vec4::new(0., 0., 0.5, 1.));
    remap * p
}

impl Frame {
    pub(crate) fn new(e: &Engine, cam: i32, screen: [f32; 2]) -> Result<Self> {
        let (linear, shadows) = {
            let s = e.settings()?;
            (s.quality.color_space == 1, s.quality.shadows() != 0)
        };
        Self::with_lights(e, cam, screen, super::directionals(e, linear, shadows)?)
    }

    pub(super) fn with_lights(e: &Engine, cam: i32, screen: [f32; 2], directionals: super::Directionals) -> Result<Self> {
        let view = camera::view(e, cam)?;
        let near = props::get_num(e, cam, "near clip plane", 0.3)? as f32;
        let far = props::get_num(e, cam, "far clip plane", 1000.0)? as f32;
        let camera = view.world_to_camera.inverse().transform_point3(Vec3::ZERO);
        let clock = e.clock()?;
        let (time, delta) = (clock.time as f32, clock.delta);
        let linear = e.settings()?.quality.color_space == 1;
        let to_linear = |c: f32| super::project_color(c, linear);
        let shadows = directionals.scene.and_then(|l| l.shadow);
        let (rs, _) = super::super::super::bind::auto::static_fields(e, "UnityEngine.RenderSettings")?;
        let rcolor = |n: &str, d: [f32; 3]| rs.components(n).filter(|c| c.len() >= 3).map_or(d, |c| [c[0], c[1], c[2]]);
        let intensity = rs.float("m_AmbientIntensity").unwrap_or(1.) as f32;
        let sky = rcolor("m_AmbientSkyColor", [0.212, 0.227, 0.259]).map(|c| to_linear(c) * intensity);
        let equator = rcolor("m_AmbientEquatorColor", [0.114, 0.125, 0.133]).map(|c| to_linear(c) * intensity);
        let ground = rcolor("m_AmbientGroundColor", [0.047, 0.043, 0.035]).map(|c| to_linear(c) * intensity);
        // unity_SHAr/g/b for a flat (or trilight) ambient: L0 in w, the
        // sky-ground gradient on the y axis.
        let trilight = rs.int("m_AmbientMode").unwrap_or(0) == 1;
        let ambient = std::array::from_fn(|c| {
            if trilight {
                Vec4::new(0., (sky[c] - ground[c]) * 0.5, 0., (sky[c] + 2. * equator[c] + ground[c]) * 0.25)
            } else {
                Vec4::new(0., 0., 0., sky[c])
            }
        });
        let fog = rs.components("m_FogColor").filter(|c| c.len() >= 4).unwrap_or_else(|| vec![0.5, 0.5, 0.5, 1.]);
        let fog_color = Vec4::new(to_linear(fog[0]), to_linear(fog[1]), to_linear(fog[2]), fog[3]);
        let density = rs.float("m_FogDensity").unwrap_or(0.01) as f32;
        let (start, end) = (rs.float("m_LinearFogStart").unwrap_or(0.) as f32, rs.float("m_LinearFogEnd").unwrap_or(300.) as f32);
        let fog_params = Vec4::new(density / std::f32::consts::LN_2.sqrt(), density / std::f32::consts::LN_2, -1. / (end - start).max(1e-4), end / (end - start).max(1e-4));
        let fog_keyword = rs.bool("m_Fog").unwrap_or(false).then(|| match rs.int("m_FogMode").unwrap_or(3) {
            1 => "FOG_LINEAR",
            2 => "FOG_EXP",
            _ => "FOG_EXP2",
        });
        let projection = d3d_projection(view.projection);
        let quality = super::super::super::bind::auto::static_fields(e, "UnityEngine.QualitySettings")?.0;
        let anisotropic = quality.int("anisotropicTextures").unwrap_or(1);
        let points = lights::points(e, linear, super::linear_intensity(e)?)?;
        let object_lights = e.gfx()?.srp.submitted.lights.get(&cam).cloned().unwrap_or_default();
        Ok(Self {
            wind: wind::zones(e)?,
            view: view.world_to_camera,
            projection,
            camera_projection: projection,
            camera,
            near,
            far,
            screen,
            time,
            delta,
            directionals,
            shadows,
            scene: e.world()?.active_scene,
            ambient,
            radiance: super::volumes::ambient_coefficients(&rs, linear).or_else(|| crate::native::bind::extras::radiance(&rs)),
            fog_color,
            fog_params,
            fog_keyword,
            linear,
            keywords: {
                use std::hash::{BuildHasher, BuildHasherDefault};
                BuildHasherDefault::<std::collections::hash_map::DefaultHasher>::default().hash_one((&e.gfx()?.global_keywords, shadows.is_some(), !points.is_empty(), anisotropic))
            },
            points,
            object_lights,
            anisotropic,
            soft_particles: quality.bool("softParticles").unwrap_or(false),
        })
    }
}

enum Value {
    V(Vec4),
    M(Mat4),
    I([i32; 4]),
}

fn ortho_params(p: Mat4) -> Vec4 {
    if p.w_axis.w == 1. && p.z_axis.w == 0. {
        Vec4::new(2. / p.x_axis.x, 2. / p.y_axis.y, 0., 1.)
    } else {
        Vec4::ZERO
    }
}

/// The sun's shadow map in the scriptable pipelines.
const MAIN_SHADOW_MAPS: [&str; 2] = ["_MainLightShadowmapTexture", "_DirectionalShadowmapTexture"];

/// Shadow constants of a variant whose shadow map is the visibility mask:
/// every cascade maps to the middle of the map, or for `behind` (surfaces
/// the mask does not describe) beyond its far plane, which is lit.
fn mask_constant(words: &mut [u32], p: &Param, light: Option<super::DirectionalLight>, behind: bool) -> bool {
    match p.name.as_str() {
        "_MainLightWorldToShadow" | "_WorldToShadow" => {
            let z = if behind { 0. } else { 0.5 };
            let m = Mat4::from_cols(Vec4::ZERO, Vec4::ZERO, Vec4::ZERO, Vec4::new(0.5, 0.5, z, 1.));
            if p.array == 0 {
                write(words, p, &Value::M(m));
            } else {
                write_array(words, p, &m.to_cols_array().repeat(p.array as usize));
            }
            true
        }
        // The mask already carries the strength; one sample suffices.
        "_MainLightShadowParams" | "_MainLightShadowData" => {
            let casts = light.is_some_and(|l| l.shadow.is_some());
            write(words, p, &Value::V(Vec4::new(f32::from(u8::from(casts)), 0., 0., 0.)));
            true
        }
        _ => false,
    }
}

/// The additional lights reaching a renderer, by the names of 2019.1 and
/// later and of the lightweight pipeline before them.
fn light_indices(words: &mut [u32], p: &Param, lights: &[i32]) -> bool {
    let count = lights.len().min(8) as f32;
    let index = |i: usize| lights.get(i).map_or(0., |&n| n as f32);
    match p.name.as_str() {
        "unity_LightData" => write(words, p, &Value::V(Vec4::new(0., count, 1., 0.))),
        "unity_LightIndicesOffsetAndCount" => write(words, p, &Value::V(Vec4::new(0., count, 0., 0.))),
        "unity_LightIndices" if p.array != 0 => write_array(words, p, &std::array::from_fn::<_, 8, _>(index)),
        "unity_4LightIndices0" => write(words, p, &Value::V(Vec4::from_array(std::array::from_fn(index)))),
        "unity_4LightIndices1" => write(words, p, &Value::V(Vec4::from_array(std::array::from_fn(|i| index(i + 4))))),
        _ => return false,
    }
    true
}

fn frame_texture(name: &str, grabs: &[String]) -> Option<sp::SceneTexture> {
    match name {
        "_CameraDepthTexture" => Some(sp::SceneTexture::ReversedDepth),
        "_GrabTexture" | "_CameraOpaqueTexture" => Some(sp::SceneTexture::Color),
        "_ShadowMapTexture" | "_ScreenSpaceShadowmapTexture" => Some(sp::SceneTexture::ShadowMask),
        n if grabs.iter().any(|g| g == n) => Some(sp::SceneTexture::Color),
        _ => None,
    }
}

fn frame_texel_size(name: &str, grabs: &[String], [w, h]: [f32; 2]) -> Option<Vec4> {
    frame_texture(name.strip_suffix("_TexelSize")?, grabs)?;
    Some(Vec4::new(w.max(1.).recip(), h.max(1.).recip(), w, h))
}

#[test]
fn water_depth_and_named_grab_use_the_camera_dimensions() {
    let grabs = vec!["_Background".to_owned()];
    for name in ["_Background_TexelSize", "_CameraDepthTexture_TexelSize", "_CameraOpaqueTexture_TexelSize"] {
        assert_eq!(frame_texel_size(name, &grabs, [1280., 720.]), Some(Vec4::new(1./1280., 1./720., 1280., 720.)));
    }
    assert!(frame_texel_size("_NormalMap_TexelSize", &grabs, [1280.,720.]).is_none());
    assert_eq!(frame_texture("_Background", &grabs), Some(sp::SceneTexture::Color));
    let p = d3d_projection(Mat4::orthographic_rh_gl(-8., 8., -4., 4., 0.3, 200.));
    assert_eq!(ortho_params(p), Vec4::new(16.,8.,0.,1.));
    assert_eq!(ortho_params(d3d_projection(Mat4::perspective_rh_gl(1., 1., 0.3, 100.))), Vec4::ZERO);
}

/// A constant by Unity name for one draw.
fn builtin(name: &str, f: &Frame, light: Option<super::DirectionalLight>, object: Mat4, probe: &[Vec4; 7]) -> Option<Value> {
    let vp = f.projection * f.view;
    let (n, fa) = (f.near, f.far);
    let t = f.time;
    Some(match name {
        "unity_ObjectToWorld" => Value::M(object),
        "unity_WorldToObject" => Value::M(object.inverse()),
        "unity_MatrixVP" => Value::M(vp),
        "unity_MatrixV" => Value::M(f.view),
        "unity_MatrixInvV" => Value::M(f.view.inverse()),
        "unity_MatrixInvP" => Value::M(f.camera_projection.inverse()),
        "unity_MatrixInvVP" => Value::M((f.camera_projection * f.view).inverse()),
        "unity_ProbesOcclusion" => Value::V(Vec4::ONE),
        "_MainLightShadowParams" => Value::V(Vec4::new(light.and_then(|l| l.shadow).unwrap_or(0.), 0., 0., 0.)),
        "glstate_matrix_projection" => Value::M(f.projection),
        "unity_CameraProjection" => Value::M(f.camera_projection),
        "unity_CameraInvProjection" => Value::M(f.camera_projection.inverse()),
        "unity_MatrixMVP" | "glstate_matrix_mvp" => Value::M(vp * object),
        "unity_MatrixMV" | "glstate_matrix_modelview0" => Value::M(f.view * object),
        "unity_MatrixITMV" | "glstate_matrix_invtrans_modelview0" => Value::M((f.view * object).inverse().transpose()),
        "_WorldSpaceCameraPos" => Value::V(f.camera.extend(0.)),
        "_ProjectionParams" => Value::V(Vec4::new(1., n, fa, 1. / fa)),
        "_ScreenParams" => Value::V(Vec4::new(f.screen[0], f.screen[1], 1. + 1. / f.screen[0], 1. + 1. / f.screen[1])),
        // Reversed depth: x = -1 + far/near, y = 1.
        "_ZBufferParams" => {
            let x = -1. + fa / n;
            Value::V(Vec4::new(x, 1., x / fa, 1. / fa))
        }
        "unity_OrthoParams" => Value::V(ortho_params(f.camera_projection)),
        "_Time" => Value::V(Vec4::new(t / 20., t, t * 2., t * 3.)),
        "_SinTime" => Value::V(Vec4::new((t / 8.).sin(), (t / 4.).sin(), (t / 2.).sin(), t.sin())),
        "_CosTime" => Value::V(Vec4::new((t / 8.).cos(), (t / 4.).cos(), (t / 2.).cos(), t.cos())),
        "unity_DeltaTime" => Value::V(Vec4::new(f.delta, 1. / f.delta.max(1e-6), f.delta, 1. / f.delta.max(1e-6))),
        "_WorldSpaceLightPos0" => Value::V(light.map_or(Vec4::Y, |l| (-l.forward).normalize_or(Vec3::Y).extend(0.))),
        "_LightColor0" => Value::V(light.map_or(Vec4::ZERO, |l| (l.color * l.intensity).extend(1.))),
        // x: 1 - strength; z = w = 0: no distance fade (the engine's
        // cascades end the shadows).
        "_LightShadowData" => Value::V(Vec4::new(1. - light.and_then(|l| l.shadow).unwrap_or(0.), 0., 0., 0.)),
        "unity_SHAr" => Value::V(probe[0]),
        "unity_SHAg" => Value::V(probe[1]),
        "unity_SHAb" => Value::V(probe[2]),
        "unity_SHBr" => Value::V(probe[3]),
        "unity_SHBg" => Value::V(probe[4]),
        "unity_SHBb" => Value::V(probe[5]),
        "unity_SHC" => Value::V(probe[6]),
        "unity_FogColor" => Value::V(f.fog_color),
        "unity_FogParams" => Value::V(f.fog_params),
        // No LOD transition in progress: no fade or SpeedTree LOD morph.
        "unity_LODFade" => Value::V(Vec4::ZERO),
        "unity_WorldTransformParams" => Value::V(Vec4::new(0., 0., 0., if object.determinant() < 0. { -1. } else { 1. })),
        "unity_ColorSpaceLuminance" => Value::V(if f.linear { Vec4::new(0.0396819152, 0.458021790, 0.00609653955, 1.) } else { Vec4::new(0.22, 0.707, 0.071, 0.) }),
        "unity_ColorSpaceDouble" => Value::V(if f.linear { Vec4::new(4.59479380, 4.59479380, 4.59479380, 2.) } else { Vec4::splat(2.) }),
        "unity_ColorSpaceGrey" => Value::V(if f.linear { Vec4::new(0.214041144, 0.214041144, 0.214041144, 0.5) } else { Vec4::splat(0.5) }),
        "unity_DynamicLightmapST" | "unity_LightmapST" => Value::V(Vec4::new(1., 1., 0., 0.)),
        "unity_Lightmap_HDR" | "unity_DynamicLightmap_HDR" => Value::V(Vec4::new(1., 1., 0., 0.)),
        "unity_StereoEyeIndex" => Value::I([0; 4]),
        _ => return None,
    })
}

/// A material or global property by name (colors converted to the
/// project's color space as Unity uploads them).
fn property(name: &str, m: &MaterialData, globals: &super::super::super::gfx::Gfx, linear: bool, gamma: &BTreeSet<String>, declared: &Declared, sizes: &dyn Fn(i32) -> Option<(u32, u32)>) -> Option<Value> {
    if let Some(&v) = m.integers.get(name) {
        return Some(Value::I([v; 4]));
    }
    if let Some(&v) = m.floats.get(name) {
        return Some(Value::V(Vec4::splat(super::project_color(v, linear && gamma.contains(name)))));
    }
    if let Some(c) = m.colors.get(name) {
        let cv = |x| super::project_color(x, true);
        return Some(Value::V(if linear && gamma.contains(name) {
            Vec4::new(cv(c.x), cv(c.y), cv(c.z), c.w)
        } else { *c }));
    }
    if let Some((ty, c)) = declared.get(name) {
        if *ty == 5 {
            return Some(Value::I([c[0] as i32; 4]));
        }
        let c = Vec4::from_array(*c);
        let convert = |x| super::project_color(x, linear && gamma.contains(name));
        return Some(Value::V(match ty {
            0 | 1 => Vec4::new(convert(c.x), convert(c.y), convert(c.z), c.w),
            _ => Vec4::splat(convert(c.x)),
        }));
    }
    if let Some(&v) = globals.global_integers.get(name) {
        return Some(Value::I([v; 4]));
    }
    if let Some(v) = globals.global_floats.get(name) {
        return Some(Value::V(Vec4::splat(*v)));
    }
    if let Some(c) = globals.global_vectors.get(name) {
        return Some(Value::V(*c));
    }
    if let Some(mx) = m.matrices.get(name).or_else(|| globals.global_matrices.get(name)) {
        return Some(Value::M(*mx));
    }
    if let Some(base) = name.strip_suffix("_ST")
        && let Some(t) = m.textures.get(base)
    {
        return Some(Value::V(Vec4::new(t.scale.x, t.scale.y, t.offset.x, t.offset.y)));
    }
    if let Some(base) = name.strip_suffix("_TexelSize") {
        let id = m.textures.get(base).and_then(|t| t.texture).or_else(|| globals.global_textures.get(base).copied());
        let (w, h) = id.and_then(sizes).unwrap_or((4, 4));
        return Some(Value::V(Vec4::new(1. / w as f32, 1. / h as f32, w as f32, h as f32)));
    }
    if let Some(base) = name.strip_suffix("_ST") && !globals.global_textures.contains_key(base) {
        return Some(Value::V(Vec4::new(1., 1., 0., 0.)));
    }
    if name.ends_with("_HDR") {
        return Some(Value::V(Vec4::new(1., 1., 0., 0.)));
    }
    None
}

/// Use the actual renderer's constant lookup in original managed API tests.
/// This is not a draw or an assertion about GPU output.
#[cfg(test)]
pub(crate) fn test_vec4_material_property(
    e: &Engine,
    m: &MaterialData,
    uniform: &str,
) -> crate::native::R<Option<Vec4>> {
    let g = e.gfx()?;
    let size = |id| g.textures.get(&id).map(|t| (t.width, t.height));
    Ok(match property(uniform, m, &g, false, &BTreeSet::new(), &Declared::new(), &size) {
        Some(Value::V(value)) => Some(value),
        _ => None,
    })
}

// D3D constant buffer arrays start each element on a register boundary,
// including float[]. Matrix4x4 values arrive in Unity column-major order.
fn write_array(words: &mut [u32], p: &Param, data: &[f32]) {
    let (width, stride) = match p.kind {
        ParamKind::Matrix { .. } => (16, 16),
        ParamKind::Vector { dim: 1 } => (1, 4),
        ParamKind::Vector { .. } => (4, 4),
    };
    let Some(out) = words.get_mut((p.offset / 4) as usize..) else {
        return;
    };
    for (dst, src) in out
        .chunks_mut(stride)
        .zip(data.chunks_exact(width))
        .take(p.array as usize)
    {
        for (i, (word, &value)) in dst.iter_mut().zip(src).enumerate() {
            let keep = match p.kind {
                ParamKind::Matrix { rows } => i % 4 < rows as usize,
                ParamKind::Vector { dim } => i < dim as usize,
            };
            if keep {
                *word = if matches!(p.ty, 1 | 2 | 4 | 5) {
                    (value as i32) as u32
                } else {
                    value.to_bits()
                };
            }
        }
    }
}

#[test]
fn animated_program_arrays_keep_register_stride_and_bounds() {
    let mut p = Param {
        name: "waves".into(),
        offset: 16,
        array: 2,
        ty: 0,
        kind: ParamKind::Vector { dim: 1 },
    };
    let mut words = [99; 40];
    write_array(&mut words, &p, &[1., 2., 3.]);
    assert_eq!(
        [words[4], words[5], words[8], words[12]],
        [1f32.to_bits(), 99, 2f32.to_bits(), 99]
    );
    p.kind = ParamKind::Vector { dim: 4 };
    for phase in [0.125f32, 0.75] {
        write_array(&mut words, &p, &[0., 1., 2., phase, 3., 4., 5., -phase]);
        assert_eq!(
            (f32::from_bits(words[7]), f32::from_bits(words[11])),
            (phase, -phase)
        );
    }
    p.kind = ParamKind::Matrix { rows: 4 };
    write_array(
        &mut words,
        &p,
        &(0..32).map(|i| i as f32).collect::<Vec<_>>(),
    );
    assert_eq!(
        [words[20], words[35], words[36]],
        [16f32.to_bits(), 31f32.to_bits(), 99]
    );
}

fn write(words: &mut [u32], p: &Param, v: &Value) {
    let at = (p.offset / 4) as usize;
    let float_ty = !matches!(p.ty, 1 | 2 | 4 | 5);
    let put = |words: &mut [u32], i: usize, x: f32| {
        if let Some(w) = words.get_mut(at + i) {
            *w = if float_ty { x.to_bits() } else { (x as i32) as u32 };
        }
    };
    match (v, &p.kind) {
        (Value::V(v), ParamKind::Vector { dim }) => {
            for i in 0..(*dim as usize).min(4) {
                put(words, i, v[i]);
            }
        }
        (Value::I(v), ParamKind::Vector { dim }) => {
            for i in 0..(*dim as usize).min(4) {
                if let Some(w) = words.get_mut(at + i) {
                    *w = v[i] as u32;
                }
            }
        }
        // Column-major: each 16-byte register holds one matrix column,
        // `rows` components of it.
        (Value::M(m), ParamKind::Matrix { rows }) => {
            for c in 0..4 {
                for r in 0..(*rows as usize).min(4) {
                    put(words, c * 4 + r, m.col(c)[r]);
                }
            }
        }
        (Value::V(v), ParamKind::Matrix { .. }) => put(words, 0, v.x),
        _ => {}
    }
}

/// The resource part of one (mesh, submesh, material) draw, reused while
/// its material, mesh, keywords and textures are unchanged.
struct Resolved {
    material: Arc<MaterialData>,
    /// The renderer's property block over the material, if any.
    block: Option<Arc<MaterialData>>,
    mesh_revision: u64,
    keywords: u64,
    receive_shadows: bool,
    translated: Arc<Translated>,
    /// (texture property, resolved instance and its pixel revision).
    texture_ids: Vec<(String, Option<(i32, u64)>)>,
    package: String,
    textures: Vec<sp::TextureData>,
    samplers: Vec<sp::SamplerSpec>,
    state: sp::ProgramState,
    queue: u16,
}

/// Resolved draws by (mesh, submesh, deformed, material, pass).
#[derive(Default)]
pub(crate) struct Draws(HashMap<(i32, (usize, usize), bool, i32, PassChoice), Resolved>);

/// The deformation of a SkinnedMeshRenderer draw: its bone palette into
/// the draw's object space and active blend shape (channel, frame, weight).
pub(crate) struct Deformation {
    pub palette: Vec<[f32; 16]>,
    pub frames: Vec<(usize, usize, f32)>,
}

fn texture_id(e: &Engine, m: &MaterialData, name: &str, reflection: reflections::Blend) -> Option<(i32, u64)> {
    // The pipeline's occlusion passes do not run: nothing is occluded.
    if name == "_ScreenSpaceOcclusionTexture" {
        return None;
    }
    let g = e.gfx().ok()?;
    let id = m.textures.get(name).and_then(|t| t.texture).or_else(|| g.global_textures.get(name).copied()).or_else(||reflection.binding(name))?;
    let id = g.pages.resolve(id);
    Some((id, g.textures.get(&id).map_or_else(||u64::from(g.texture_updates.get(&id).copied().unwrap_or(0)), |p| p.revision)))
}

/// The program draw of one renderer submesh, or none to keep the PBR path.
#[allow(clippy::too_many_arguments)]
pub(crate) fn draw(
    programs: &mut Programs,
    e: &Engine,
    vm: &mut crysirror_dotnet::clr::Runtime,
    host: &mut dyn crysirror_core::service::HostServices,
    client: crysirror_core::state::ClientId,
    frame: &Frame,
    mesh_id: i32,
    selection: (usize, usize),
    material_id: i32,
    object: Mat4,
    deformation: Option<&Deformation>,
    receive_shadows: bool,
    renderer: (i32, usize),
    local_probe: Option<[f32; 27]>,
    layer: i32,
    reflections: &Reflections,
    usage: i64,
    choice: PassChoice,
) -> Result<Option<ProgramSpec>> {
    let base = material::material(e, vm, material_id)?;
    if base.shader.is_none() {
        return Ok(None);
    }
    // The renderer's property block (for this material slot, else for all)
    // overrides the material's values, as the PBR path applies it.
    let block = {
        let gfx = e.gfx()?;
        gfx.property_blocks.get(&(renderer.0, renderer.1 as i32)).or_else(|| gfx.property_blocks.get(&(renderer.0, -1))).cloned()
    };
    let m = match &block {
        Some(b) => {
            let mut merged = (*base).clone();
            merged.batch_node = b.batch_node.clone();
            merged.colors.extend(b.colors.iter().map(|(k, v)| (k.clone(), *v)));
            merged.textures.extend(b.textures.iter().map(|(k, v)| (k.clone(), v.clone())));
            merged.integers.extend(b.integers.iter().map(|(k, v)| (k.clone(), *v)));
            merged.floats.extend(b.floats.iter().map(|(k, v)| (k.clone(), *v)));
            merged.matrices.extend(b.matrices.iter().map(|(k, v)| (k.clone(), *v)));
            merged.arrays.extend(b.arrays.iter().map(|(k, v)| (k.clone(), v.clone())));
            Arc::new(merged)
        }
        None => base.clone(),
    };
    let data = mesh::draw_mesh(e, mesh_id)?;
    let (center, extent) = data.bounds;
    let size = object.x_axis.truncate().abs() * extent.x + object.y_axis.truncate().abs() * extent.y + object.z_axis.truncate().abs() * extent.z;
    let center = object.transform_point3(center);
    let reflection = reflections.select(usage, center, size);
    let deformed = deformation.is_some();
    let light = frame.directionals.for_layer(layer);
    let receive_shadows = receive_shadows && light.is_some_and(|l| l.shadow.is_some());
    let key = (mesh_id, selection, deformed, material_id, choice);
    let fresh = programs.draws.0.get(&key).is_some_and(|r| {
        Arc::ptr_eq(&r.material, &base) && r.block.as_ref().map(Arc::as_ptr) == block.as_ref().map(Arc::as_ptr) && r.mesh_revision == data.revision && r.keywords == frame.keywords && r.receive_shadows == receive_shadows && r.texture_ids.iter().all(|(n, id)| texture_id(e, &m, n, reflection) == *id)
    });
    if !fresh {
        match resolve(programs, e, host, client, frame, &m, &data, mesh_id, selection, deformed, receive_shadows, choice, reflection)? {
            Some(mut r) => {
                r.material = base.clone();
                r.block = block.clone();
                programs.draws.0.insert(key, r);
            }
            None => return Ok(None),
        }
    }
    let r = &programs.draws.0[&key];
    if fresh {
        // A sibling submesh can still be pending. Keep these resolved
        // resources even if the whole renderer falls back for this tick.
        for &(id, _) in r.texture_ids.iter().filter_map(|(_, t)| t.as_ref()) {
            if programs.cubes.contains_key(&id) {
                programs.cube_requests.insert(id);
            } else {
                programs.requested_images.insert(id);
            }
        }
    }
    let wind = if m.floats.contains_key("_WindQuality") || r.translated.vs.buffers.iter().any(|b| b.params.iter().any(|p| p.name == "_ST_WindVector")) {
        Some(programs.wind.sample(e, renderer.0, &m, object, frame)?)
    } else { None };
    let lights = r.translated.vs.keywords.contains("VERTEXLIGHT_ON").then(|| {
        lights::Packed::new(&frame.points, layer, center, size)
    });
    let translated = r.translated.clone();
    let shared = shared::bindings(&mut programs.blocks, e, vm, &translated, material_id, block.as_deref())?;
    let r = &programs.draws.0[&key];
    let uniforms = lit_constants(e, &r.translated, &shared, Some(renderer.0), frame, light, object, &m, local_probe, wind.as_ref(), lights.as_ref(), reflection)?;
    // Blend shape frames in the package's (channel, frame) order.
    let skin = deformation.map(|d| {
        let shapes = data.skin.as_ref().map_or(&[][..], |s| &s.shapes[..]);
        let first: Vec<usize> = shapes.iter().scan(0, |n, s| {
            let f = *n;
            *n += s.frames.len();
            Some(f)
        }).collect();
        sp::SkinPose { palette: d.palette.clone(), morphs: d.frames.iter().filter_map(|&(c, f, w)| Some(((first.get(c)? + f) as u32, w))).collect() }
    });
    Ok(Some(ProgramSpec { package: r.package.clone(), uniforms, textures: r.textures.clone(), samplers: r.samplers.clone(), state: r.state.clone(), queue: r.queue, shared, skin }))
}


fn constants(e: &Engine, t: &Translated, frame: &Frame, object: Mat4, m: &MaterialData, local_probe: Option<[f32; 27]>, wind: Option<&wind::Sample>, lights: Option<&lights::Packed>, reflection: reflections::Blend) -> Result<Vec<sp::UniformData>> {
    lit_constants(e, t, &[], None, frame, frame.directionals.scene, object, m, local_probe, wind, lights, reflection)
}

// URP UnityInput.hlsl uses asuint on unity_RenderingLayer.x (the
// layer mask) and .y (unity_RendererUserValue). Preserve all 32 bits.
pub(crate) fn renderer_layer_words(e: &Engine, renderer: Option<i32>) -> Vec4 {
    let (mask, user) = renderer.and_then(|id| props::with_fields(e, id, |f, _| {
        (f.int("m_RenderingLayerMask").unwrap_or(1), f.int("m_ShaderUserValue").unwrap_or(0))
    }).ok()).unwrap_or((1, 0));
    Vec4::new(f32::from_bits(mask as u32), f32::from_bits(user as u32), 0., 0.)
}

#[cfg(test)]
pub(crate) fn renderer_layer_uniform(e: &Engine, id: i32) -> [u32; 4] {
    let mut words = [0; 4];
    let p = Param { name: "unity_RenderingLayer".into(), offset: 0, array: 0, ty: 0, kind: ParamKind::Vector { dim: 4 } };
    write(&mut words, &p, &Value::V(renderer_layer_words(e, Some(id))));
    words
}

fn lit_constants(e: &Engine, t: &Translated, shared: &[sp::SharedData], renderer: Option<i32>, frame: &Frame, light: Option<super::DirectionalLight>, object: Mat4, m: &MaterialData, local_probe: Option<[f32; 27]>, wind: Option<&wind::Sample>, lights: Option<&lights::Packed>, reflection: reflections::Blend) -> Result<Vec<sp::UniformData>> {
    // Constants, per draw and frame.
    let additional = renderer.and_then(|id| frame.object_lights.get(&id)).map_or(&[][..], |l| &l[..]);
    let behind = crate::shader::queue_of(t.queue_tag.as_deref(), m.render_queue) > 2500;
    let gfx = e.gfx()?;
    let sizes = |id: i32| {
        let id = gfx.pages.resolve(id);
        gfx.textures.get(&id).map(|p| (p.width, p.height)).or_else(|| {
            // A staged texture still supplies the original _TexelSize.
            props::with_fields(e, id, |f, _| {
                let w = u32::try_from(f.int("m_Width")?).ok()?;
                let h = u32::try_from(f.int("m_Height")?).ok()?;
                (w > 0 && h > 0).then_some((w, h))
            }).ok().flatten()
        })
    };
    let rendering_layers = || {
        if renderer.is_some_and(|id| id < 0) && let Some(mask) = m.colors.get("unity_RenderingLayer") {
            return *mask;
        }
        renderer_layer_words(e, renderer)
    };
    let probe = gfx.indirect.probe_with_radiance(frame.ambient,local_probe.or_else(||gfx.indirect.environment(frame.scene)).or(frame.radiance),object.w_axis.truncate(),frame.scene);
    let mut uniforms = Vec::new();
    for (group, sub, tr) in [(0u32, &t.vs, &t.vertex), (1, &t.ps, &t.fragment)] {
        for b in &tr.bindings {
            let Binding::Uniform { slot, binding, size } = b else { continue };
            if shared.iter().any(|s| (s.group, s.binding) == (group, *binding)) { continue; }
            // A buffer nothing sets is left out and reads zeros.
            let mut set = false;
            let mut words = vec![0u32; *size as usize * 4];
            if let Some(cb) = sub.buffers.iter().find(|c| c.slot == *slot) {
                if m.batch_node.as_ref().is_some_and(|node| node.uniform(&cb.name, &mut words)) {
                    uniforms.push(sp::UniformData { group, binding: *binding, words });
                    continue;
                }
                for p in &cb.params {
                    if lights.is_some_and(|l| l.write(&mut words, p)) || light_indices(&mut words, p, additional) { set = true; continue; }
                    if t.visibility.is_some() && mask_constant(&mut words, p, light, behind) { set = true; continue; }
                    if p.array != 0 && let Some(data) = m.arrays.get(&p.name).or_else(|| gfx.global_arrays.get(&p.name)) {
                        write_array(&mut words, p, data);
                        set = true;
                        continue;
                    }
                    let debug = if p.name == "_Color" {gfx.indirect.inspect().map(Value::V)}else{None};
                    let value = frame_texel_size(&p.name, &t.grab_names, frame.screen).map(Value::V).or_else(|| reflection.uniform(&p.name)).or(debug).or_else(|| wind.and_then(|s| s.uniform(&p.name))).or_else(|| (p.name == "unity_RenderingLayer").then(|| Value::V(rendering_layers()))).or_else(|| builtin(&p.name, frame, light, object, &probe)).or_else(|| property(&p.name, m, &gfx, frame.linear, &t.gamma_properties, &t.declared, &sizes));
                    if let Some(v) = value {
                        write(&mut words, p, &v);
                        set = true;
                    }
                }
            }
            if set {
                uniforms.push(sp::UniformData { group, binding: *binding, words });
            }
        }
    }
    Ok(uniforms)
}

#[allow(clippy::too_many_arguments)]
fn resolve(
    programs: &mut Programs,
    e: &Engine,
    host: &mut dyn crysirror_core::service::HostServices,
    client: crysirror_core::state::ClientId,
    frame: &Frame,
    m: &Arc<MaterialData>,
    data: &super::super::super::gfx::MeshData,
    mesh_id: i32,
    (submesh, level): (usize, usize),
    deformed: bool,
    receive_shadows: bool,
    choice: PassChoice,
    reflection: reflections::Blend,
) -> Result<Option<Resolved>> {
    let Some(shader_id) = m.shader else { return Ok(None) };
    let mut keywords: BTreeSet<String> = m.keywords.iter().cloned().collect();
    keywords.extend(e.gfx()?.global_keywords.iter().cloned());
    let sky = matches!(choice, PassChoice::Sky(_));
    let pipeline = matches!(choice, PassChoice::Pipeline(..));
    if pipeline {
        // The sun's shadows come from the engine's screen-space mask, which
        // variants without that feature read through their shadow map.
        const MAPPED: [&str; 2] = ["_MAIN_LIGHT_SHADOWS", "_MAIN_LIGHT_SHADOWS_CASCADE"];
        const SCREEN: &str = "_MAIN_LIGHT_SHADOWS_SCREEN";
        if !receive_shadows {
            keywords.retain(|k| k != SCREEN && !MAPPED.contains(&k.as_str()));
        } else if let PassChoice::Pipeline(si, pi) = choice
            && MAPPED.iter().any(|k| keywords.contains(*k))
            && material::shader_info(e, shader_id)?.sub_shaders.get(si).and_then(|s| s.passes.get(pi)).is_some_and(|p| p.fragment.iter().any(|v| v.keywords.contains(SCREEN)))
        {
            keywords.retain(|k| !MAPPED.contains(&k.as_str()));
            keywords.insert(SCREEN.into());
        }
        keywords.extend(frame.fog_keyword.map(str::to_owned));
    } else if !sky {
        keywords.insert("DIRECTIONAL".into());
        keywords.insert("LIGHTPROBE_SH".into());
        if !frame.points.is_empty() { keywords.insert("VERTEXLIGHT_ON".into()); }
    }
    if !frame.linear {
        keywords.insert("UNITY_COLORSPACE_GAMMA".into());
    }
    if !pipeline && frame.shadows.is_some() && receive_shadows {
        keywords.insert("SHADOWS_SCREEN".into());
    }
    let Some(t) = programs.translate(e, shader_id, &keywords, choice) else { return Ok(None) };
    let Some(sub) = data.submeshes.get(if sky { 0 } else { submesh }) else { return Ok(None) };
    ensure!(sub.topology == 0, "program draws need triangle submeshes");
    let indices = data.lod_indices(if sky { 0 } else { submesh }, level).context("invalid mesh LOD interval")?;
    // Package: one tight stream per vertex input, the submesh indices.
    let pkey = (mesh_id, data.revision, (submesh, level), deformed, shader_id, keywords.iter().cloned().collect::<Vec<_>>(), choice);
    let package = match programs.packages.get(&pkey).cloned() {
        Some(p) => p,
        // Positions etc. as 16-byte streams plus 4-byte indices.
        None if !programs.reserve((data.positions.len() * 16 * t.vertex.inputs.len() + indices.len() * 4 + if deformed { data.positions.len() * 32 + data.skin.as_ref().map_or(0, |k| k.shapes.iter().flat_map(|s| &s.frames).map(|(_, d)| d.len() * 40).sum()) } else { 0 }) as u64) => return Ok(None),
        None => {
            let mut bin = Vec::new();
            let mut streams = Vec::new();
            let n = data.positions.len();
            // Streams the deformation rewrites: (positions, normals, tangents).
            let mut deform_streams: [Option<u32>; 3] = [None; 3];
            for io in &t.vertex.inputs {
                let Some(location) = io.location else { continue };
                let el = &io.element;
                if el.component != crysirror_dxbc::ComponentType::Float {
                    // Integer inputs (bone indices) are not mesh channels here.
                    bail!("integer vertex input {}", el.semantic);
                }
                let channel: Vec<Vec4> = match (el.semantic.to_ascii_uppercase().as_str(), el.index) {
                    ("POSITION", _) => data.positions.iter().map(|p| p.extend(1.)).collect(),
                    ("NORMAL", _) => data.normals.iter().map(|v| v.extend(0.)).collect(),
                    ("TANGENT", _) => data.tangents.clone(),
                    ("COLOR", _) => data.colors.iter().map(|c| Vec4::from_array(*c)).collect(),
                    ("TEXCOORD", i) if (i as usize) < 8 => data.uv[i as usize].clone(),
                    _ => Vec::new(),
                };
                let semantic = el.semantic.to_ascii_uppercase();
                let deform_slot = match (semantic.as_str(), el.index) {
                    ("POSITION", 0) => Some(0),
                    ("NORMAL", 0) => Some(1),
                    ("TANGENT", 0) => Some(2),
                    _ => None,
                };
                if let Some(d) = deform_slot {
                    deform_streams[d].get_or_insert(streams.len() as u32);
                }
                let default = if el.semantic.eq_ignore_ascii_case("COLOR") { Vec4::ONE } else { Vec4::new(0., 0., 0., 1.) };
                let start = bin.len() as u32;
                for i in 0..n {
                    let v = channel.get(i).copied().unwrap_or(default);
                    bin.extend_from_slice(bytemuck::cast_slice(&v.to_array()));
                }
                streams.push(sp::VertexStream { stride: 16, attributes: vec![sp::Attribute { location, format: sp::AttributeFormat::Float32x4, offset: 0 }], bytes: [start, bin.len() as u32] });
            }
            let start = bin.len() as u32;
            for &i in indices {
                bin.extend_from_slice(&(i + sub.base_vertex).to_le_bytes());
            }
            let indices = Some([start, bin.len() as u32]);
            let skin = match (deformed, data.skin.as_ref()) {
                (true, Some(k)) => {
                    let positions = deform_streams[0].context("a deformed draw needs a position input")?;
                    let range = |bin: &mut Vec<u8>, write: &dyn Fn(&mut Vec<u8>)| {
                        let start = bin.len() as u32;
                        write(bin);
                        [start, bin.len() as u32]
                    };
                    let skinned = !k.bind_poses.is_empty() && k.joints.len() == n && k.weights.len() == n;
                    let joints = range(&mut bin, &|b| {
                        if skinned {
                            for j in &k.joints {
                                b.extend_from_slice(bytemuck::cast_slice(&j.map(u32::from)));
                            }
                        }
                    });
                    let weights = range(&mut bin, &|b| {
                        if skinned {
                            for w in &k.weights {
                                b.extend_from_slice(bytemuck::cast_slice(w));
                            }
                        }
                    });
                    let mut morphs = Vec::new();
                    for shape in &k.shapes {
                        for (_, deltas) in &shape.frames {
                            morphs.push(range(&mut bin, &|b| {
                                for d in deltas {
                                    b.extend_from_slice(&d.index.to_le_bytes());
                                    b.extend_from_slice(bytemuck::cast_slice(&d.position));
                                    b.extend_from_slice(bytemuck::cast_slice(&d.normal));
                                    b.extend_from_slice(bytemuck::cast_slice(&d.tangent));
                                }
                            }));
                        }
                    }
                    Some(sp::ProgramSkin { positions, normals: deform_streams[1], tangents: deform_streams[2], joints, weights, morphs })
                }
                _ => None,
            };
            let bindings = layouts(&t.vertex, 0).chain(layouts(&t.fragment, 1)).collect();
            let package = ProgramPackage { vertex: t.vertex.wgsl.clone(), fragment: t.fragment.wgsl.clone(), streams, indices, vertex_count: n as u32, bindings, skin };
            let glb = sp::encode_package(&package, &bin)?;
            let id = if mesh_id == i32::MIN { 0x6400_0000 + programs.packages.len() as u32 } else if mesh_id == i32::MIN + 1 { 0x6300_0100 } else if let PassChoice::Sky(pass) = choice { 0x6300_0000 + pass as u32 } else { 0x6100_0000u32 ^ ((mesh_id as u32).wrapping_mul(31).wrapping_add(submesh as u32).wrapping_add((level as u32).wrapping_mul(0x10001)) & 0x007f_ffff) ^ (u32::from(deformed) << 23) };
            let path = match host.upload_model(client, id, &glb) {
                Ok(p) => p.relative().to_owned(),
                // The host's per-frame upload budget: retry next frame.
                Err(crysirror_core::Error::Limit(_)) => return Ok(None),
                Err(err) => return Err(err.into()),
            };
            programs.packages.insert(pkey, path.clone());
            path
        }
    };
    // Textures and samplers.
    let mut textures = Vec::new();
    let mut samplers = Vec::new();
    let mut texture_ids = Vec::new();
    for (group, sub, tr) in [(0u32, &t.vs, &t.vertex), (1, &t.ps, &t.fragment)] {
        let declared: Vec<u32> = tr.bindings.iter().filter_map(|b| match b { Binding::Texture { slot, .. } => Some(*slot), _ => None }).collect();
        for (param, slot) in shader::resolve_textures(sub, &declared)? {
            let resolved = texture_id(e, m, &param.name, reflection);
            texture_ids.push((param.name.clone(), resolved));
            let id = resolved.map(|(id, _)| id);
            let volume = tr.bindings.iter().any(|b| matches!(b, Binding::Texture { slot: s, dim: TextureDim::D3, .. } if *s == slot));
            let image = match id {
                Some(id) => match if tr.bindings.iter().any(|b| matches!(b, Binding::Texture { slot: s, dim: TextureDim::Cube, .. } if *s == slot)) {
                    programs.cube(e, host, client, id)?
                } else if volume {
                    programs.volume(e, host, client, id)?
                } else {
                    programs.texture(e, host, client, id)?
                } {
                    Upload::Ready(path) => Some(path),
                    Upload::Later => return Ok(None),
                    Upload::None => None,
                },
                None => None,
            };
            let (color_space, filter, wrap, aniso) = id.map_or((1, 1, 0, 1), |id| {
                props::with_fields(e, id, |f, _| {
                    let ts = f.fields("m_TextureSettings");
                    let g = |k: &str, d: i64| ts.and_then(|t| t.int(k)).unwrap_or(d);
                    (f.int("m_ColorSpace").unwrap_or(if volume { 0 } else { 1 }), g("m_FilterMode", 1), g("m_WrapU", 0), g("m_Aniso", 1))
                })
                .unwrap_or((1, 1, 0, 1))
            });
            let srgb = frame.linear && id.is_some() && color_space == 1;
            let masked = group == 1 && t.visibility == Some(param.slot);
            let scene = if masked { Some(sp::SceneTexture::ShadowMask) } else { frame_texture(&param.name, &t.grab_names) };
            // Only missing environment data uses the flat ambient fallback.
            // A declared property
            // falls back to its default texture; other (global) textures
            // are gray, ShaderLab's default for an unnamed texture (not
            // confirmed against the player for globals that are never set).
            let fallback = if param.name.starts_with("unity_SpecCube") || param.name == "_GlossyEnvironmentCubeMap" {
                [frame.ambient[0].w, frame.ambient[1].w, frame.ambient[2].w, 1.]
            } else if masked || param.name == "_ScreenSpaceOcclusionTexture" {
                [1.; 4]
            } else {
                shader::default_texture_value(t.texture_defaults.get(&param.name).map_or("gray", String::as_str))
            };
            textures.push(sp::TextureData { group, binding: crysirror_dxbc::wgsl::TEXTURE_BINDING_BASE + slot, image, srgb, fallback, scene, bottom_up: true });
            if let Some(s) = param.sampler {
                let lin = if filter == 0 { sp::Filter::Nearest } else { sp::Filter::Linear };
                let address = match if scene.is_some() { 1 } else { wrap } {
                    1 => sp::Address::Clamp,
                    2 => sp::Address::Mirror,
                    _ => sp::Address::Repeat,
                };
                let (mip, anisotropy) = mip_filter(filter, aniso, frame.anisotropic);
                samplers.push(sp::SamplerSpec { group, binding: crysirror_dxbc::wgsl::SAMPLER_BINDING_BASE + s, mag: lin, min: lin, mip, address: [address; 3], compare: None, anisotropy });
            }
        }
    }
    let queue = crate::shader::queue_of(t.queue_tag.as_deref(), m.render_queue);
    let state = state(&t.state, m, &t.declared);
    Ok(Some(Resolved { material: m.clone(), block: None, mesh_revision: data.revision, keywords: frame.keywords, receive_shadows, translated: t, texture_ids, package, textures, samplers, state, queue }))
}

fn layouts(t: &Translation, group: u32) -> impl Iterator<Item = BindingLayout> + '_ {
    t.bindings.iter().map(move |b| match *b {
        Binding::Uniform { binding, size, .. } => BindingLayout::Uniform { group, binding, size },
        Binding::Storage { binding, .. } => BindingLayout::Storage { group, binding },
        Binding::Sampler { binding, comparison, .. } => BindingLayout::Sampler { group, binding, comparison },
        Binding::Texture { binding, dim, sample, .. } => BindingLayout::Texture {
            group,
            binding,
            dim: match dim {
                TextureDim::D1 | TextureDim::D1Array | TextureDim::Buffer => sp::TextureKind::D1,
                TextureDim::D2 => sp::TextureKind::D2,
                TextureDim::D2Ms | TextureDim::D2MsArray => sp::TextureKind::D2Multisampled,
                TextureDim::D3 => sp::TextureKind::D3,
                TextureDim::Cube => sp::TextureKind::Cube,
                TextureDim::D2Array => sp::TextureKind::D2Array,
                TextureDim::CubeArray => sp::TextureKind::CubeArray,
            },
            sample: match sample {
                SampleType::Float => sp::TextureSample::Float,
                SampleType::Sint => sp::TextureSample::Sint,
                SampleType::Uint => sp::TextureSample::Uint,
                SampleType::Depth => sp::TextureSample::Depth,
            },
        },
    })
}

#[test]
fn desktop_forward_profiles_and_frame_storage() {
    for v in ["2017.4.24f1","2018.2.21f1","2019.4.9f1"] {
        assert!(forward_profile(v));
        let (_,tree)=crate::layouts::for_version(v).into_iter().find(|(id,_)|*id==48).unwrap();
        let has=|name:&str|tree.nodes.iter().any(|node|node.name==name);
        assert!(has("compressedBlob"));
        assert_eq!(has("m_LocalKeywordIndices"),v.starts_with("2019."));
        assert_eq!(has("m_KeywordIndices"),!v.starts_with("2019."));
    }
    assert!(!forward_profile("2019.40.0"));
    assert!(forward_profile("6000.3.2f1"));
    let mut programs=Programs::default();
    programs.blobs.insert(42,Default::default());
    programs.finish_translation();
    assert!(programs.blobs.is_empty());
}

#[test]
fn identical_blit_does_not_release_the_live_texture() {
    let mut programs = Programs::default();
    assert_eq!(programs.replace_texture(-7, 1, "a"), None);
    assert_eq!(programs.replace_texture(-7, 2, "a"), None);
    assert_eq!(programs.textures[&-7].0, 2);
    assert_eq!(programs.replace_texture(-7, 3, "b").as_deref(), Some("a"));
    assert_eq!(programs.textures.len(), 1);
}

#[test]
fn integer_properties_reach_uniform_words_without_float_rounding() {
    let mut g = crate::native::gfx::Gfx::default();
    let mut m = MaterialData::default();
    let p = Param { name: "_Mask".into(), offset: 4, array: 0, ty: 1, kind: ParamKind::Vector { dim: 1 } };
    let mut words = [77; 3];
    for (local, expected) in [(false, 0x40000001), (true, i32::MIN+3)] {
        if local { m.integers.insert(p.name.clone(), expected); }
        else { g.global_integers.insert(p.name.clone(), expected); }
        let value = property(&p.name, &m, &g, true, &BTreeSet::new(), &Declared::default(), &|_| None).unwrap();
        write(&mut words, &p, &value);
        assert_eq!(words, [77, expected as u32, 77]);
    }
}

#[test]
fn shaderlab_declaration_controls_gamma_and_globals_stay_raw() {
    let mut g = crate::native::gfx::Gfx::default();
    let mut m = MaterialData::default();
    let c = Vec4::new(0.5, 0.25, 0.75, 0.5);
    let gamma = BTreeSet::from(["_Sky".to_owned(), "_Gain".to_owned()]);
    g.global_vectors.insert("_CloudColor".into(), c);
    m.colors.insert("_Sky".into(), c);
    m.colors.insert("_ColorVector".into(), c);
    m.floats.insert("_Gain".into(), 0.5);
    let declared = Declared::from([("_CloudColor2".to_owned(), (1, c.to_array())), ("_Gain".to_owned(), (2, [9.; 4])), ("_Src".to_owned(), (2, [1., 0., 0., 0.]))]);
    g.global_floats.insert("_Src".into(), 7.);
    let read = |name, linear| match property(name, &m, &g, linear, &gamma, &declared, &|_| None) {
        Some(Value::V(v)) => v,
        _ => panic!("missing uniform"),
    };
    assert_eq!(read("_CloudColor", true), c);
    assert_eq!(read("_CloudColor2", true), c);
    assert_eq!(read("_Src", true), Vec4::ONE);
    assert_eq!(read("_ColorVector", true), c);
    assert_eq!(read("_Sky", false), c);
    assert_eq!(read("_Sky", true).w, c.w);
    assert!((read("_Sky", true).x - 0.214041).abs() < 1e-5);
    assert!((read("_Gain", true).x - 0.214041).abs() < 1e-5);
}

#[test]
fn image_retirement_distinguishes_pending_and_visible_bindings() {
    let mut programs = Programs::default();
    programs.replace_texture(1, 0, "first");
    programs.replace_texture(2, 0, "pending");
    programs.replace_texture(3, 0, "removed");
    programs.requested_images.insert(2);
    assert_eq!(programs.unused_images(["first", "first"].into_iter()), vec![3]);
    programs.begin_frame();
    assert_eq!(programs.unused_images(["first", "removed"].into_iter()), vec![2]);
}

#[test]
#[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
fn recurring_weather_upload_does_not_starve_a_large_mip_chain() {
    let mut p = Programs::default();
    p.begin_frame();
    assert!(p.reserve(1 << 20));
    let deferred = p.with_volume_budget(|p| {
        assert!(p.reserve(4 << 20));
        assert!(p.reserve(8 << 20));
        !p.reserve(5 << 20)
    });
    assert!(deferred);
    assert_eq!(p.budget, 23 << 20);
    assert!(p.uploaded_this_frame);
    assert!(p.reserve(22 << 20));
    assert!(!p.reserve(2 << 20));
}
