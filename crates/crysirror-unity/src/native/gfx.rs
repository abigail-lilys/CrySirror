// SPDX-License-Identifier: MPL-2.0
//! Native graphics state behind managed wrappers: meshes, materials, shader
//! property ids, textures (decoded RGBA and runtime pixels) and the state of
//! each CanvasRenderer. Keys are instance ids.
use crate::managed::{self, Fields};
use glam::{Vec2, Vec3, Vec4};
use crysirror_dotnet::clr::fast_hash::HashMap;

#[derive(Clone, Debug, Default)]
pub(crate) struct SubMesh {
    pub topology: i32,
    pub indices: Vec<u32>,
    pub base_vertex: u32,
}

#[derive(Clone, Debug)]
pub(crate) struct MeshChannelSite {
    pub attribute: i32,
    pub format: i32,
    pub dimension: i32,
    pub stream: i32,
    pub offset: i32,
}

#[derive(Clone, Debug, Default)]
pub(crate) struct MeshChannelLayout {
    pub channels: Vec<MeshChannelSite>,
    pub strides: [i32; 4],
}

#[derive(Clone, Debug, Default)]
pub(crate) enum MeshChannelSource {
    #[default]
    RuntimeOwned,
    Serialized(MeshChannelLayout),
    UnverifiedSerialized,
}

impl MeshChannelSource {
    pub fn invalidate(&mut self) {
        if matches!(self, Self::Serialized(_)) {
            *self = Self::UnverifiedSerialized;
        }
    }
}

/// Procedural ranges are relative to each physical submesh, in indices.
#[derive(Clone, Debug)]
pub(crate) struct MeshLods {
    pub count: usize,
    pub ranges: Vec<Vec<[u32; 2]>>,
}

#[derive(Clone, Debug, Default)]
pub(crate) struct MeshData {
    pub revision: u64,
    pub dynamic: bool,
    pub script_access_disabled: bool,
    /// The original procedural constructor creates one implicit base LOD.
    pub verified_procedural_lod: bool,
    pub lod_curve: [f32; 2],
    pub lods: Option<Box<MeshLods>>,
    pub skin: Option<std::sync::Arc<MeshSkin>>,
    pub index_format: i32,
    pub index_starts: Vec<u32>,
    pub channel_source: MeshChannelSource,
    pub positions: Vec<Vec3>,
    pub normals: Vec<Vec3>,
    pub tangents: Vec<Vec4>,
    /// Linear 0..1 RGBA.
    pub colors: Vec<[f32; 4]>,
    pub uv: [Vec<Vec4>; 8],
    pub submeshes: Vec<SubMesh>,
    /// Retain degenerate stitch indices only when the caller supplied a strip.
    pub legacy_strips: HashMap<usize, std::sync::Arc<[u32]>>,
    pub bounds: (Vec3, Vec3),
}

#[derive(Clone, Debug, Default)]
pub(crate) struct MeshSkin {
    pub weight_layout: Option<i32>,
    /// Native variable influence table including absolute per-vertex offsets.
    pub packed_weights: std::sync::Arc<[u32]>,
    pub joints: Vec<[u16; 4]>,
    pub weights: Vec<[f32; 4]>,
    pub bind_poses: Vec<[f32; 16]>,
    pub shapes: Vec<crate::unity6::BlendShape>,
}

impl MeshData {
    pub(crate) fn lod_count(&self) -> usize {
        self.lods.as_ref().map_or(1, |levels| levels.count)
    }

    pub(crate) fn lod_range(&self, sub: usize, level: usize) -> Option<[u32; 2]> {
        let part = self.submeshes.get(sub)?;
        if level >= self.lod_count() { return None; }
        match self.lods.as_ref().and_then(|l| l.ranges.get(sub)) {
            Some(row) => row.get(level).copied(),
            None => Some([0, part.indices.len().try_into().ok()?]),
        }
    }

    /// Never concatenate alternative detail levels into one draw. Even a
    /// DontValidateIndices write must be checked before accessing the slice.
    pub(crate) fn lod_indices(&self, sub: usize, level: usize) -> Option<&[u32]> {
        let [start, count] = self.lod_range(sub, level)?;
        self.submeshes[sub].indices.get(start as usize..start.checked_add(count)? as usize)
    }

    pub(crate) fn index_start(&self, i: usize) -> u32 {
        self.index_starts.get(i).copied().unwrap_or_else(|| self.submeshes[..i].iter().map(|s|s.indices.len() as u32).sum())
    }

    pub fn recalculate_bounds(&mut self) {
        self.bounds = self.geometry_bounds();
    }

    pub(crate) fn geometry_bounds(&self) -> (Vec3, Vec3) {
        if self.positions.is_empty() {
            return (Vec3::ZERO, Vec3::ZERO);
        }
        let (mut lo, mut hi) = (Vec3::splat(f32::MAX), Vec3::splat(f32::MIN));
        for p in &self.positions {
            lo = lo.min(*p);
            hi = hi.max(*p);
        }
        ((lo + hi) * 0.5, (hi - lo) * 0.5)
    }
}

#[derive(Clone, Debug, Default)]
pub(crate) struct TexEnv {
    pub texture: Option<i32>,
    pub scale: Vec2,
    pub offset: Vec2,
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub(crate) enum LegacyBlockArrayKind {
    Float,
    Vector,
    Matrix,
}

#[derive(Clone, Debug, Default)]
pub(crate) struct LegacyBlockArrays {
    pub values: HashMap<LegacyBlockArrayKind, Vec<f32>>,
    pub projected: Option<LegacyBlockArrayKind>,
}

/// Runtime-only .555 properties excluded from Material(Material).
#[derive(Clone, Debug, Default)]
pub(crate) struct LegacyMaterial55Transient {
    pub lanes: HashMap<String, u8>,
    pub arrays: HashMap<String, LegacyBlockArrays>,
    pub named_texenv: HashMap<String, TexEnv>,
    pub null_uv: Option<(Vec2, Vec2)>,
}

/// Render-node data retained by the pre-2022 hybrid renderer.
#[derive(Clone, Debug, Default)]
pub(crate) struct BatchNode {
    pub flags: u8,
    pub metadata: Option<[Option<std::sync::Arc<[u8]>>; 3]>,
}

impl BatchNode {
    // Shader::SRPBatcherInfoSetup, Linux 2020.3 (1681aab, 1681abd,
    // 1681b6f) and 2021.3 (15ed3ef, 15ed401, 15ed4b8).
    pub fn uniform(&self, name: &str, dst: &mut [u32]) -> bool {
        let Some(slots) = &self.metadata else { return false };
        let index = match name {
            "UnityDOTSInstancing_BuiltinPropertyMetadata" => 0,
            "UnityDOTSInstancing_MaterialPropertyMetadata" => 1,
            "UnityDOTSInstancing_UserPropertyMetadata" => 2,
            _ => return false,
        };
        dst.fill(0);
        if let Some(bytes) = &slots[index] {
            for (d, b) in dst.iter_mut().zip(bytes.as_chunks::<4>().0) {
                *d = u32::from_le_bytes(*b);
            }
        }
        true
    }
}

#[derive(Clone, Debug, Default)]
pub(crate) struct MaterialData {
    pub batch_node: Option<std::sync::Arc<BatchNode>>,
    /// Constant buffers by name.
    pub constant_buffers: HashMap<String, BufferRange>,
    pub shader: Option<i32>,
    pub floats: HashMap<String, f32>,
    pub integers: HashMap<String, i32>,
    pub colors: HashMap<String, Vec4>,
    pub textures: HashMap<String, TexEnv>,
    pub matrices: HashMap<String, glam::Mat4>,
    /// Non-owning ComputeBuffer IDs. Zero is an explicit unbinding.
    pub compute_buffers: HashMap<i32, isize>,
    /// Float/vector/matrix array properties as flat components.
    pub arrays: HashMap<String, Vec<f32>>,
    /// Typed CPU property slots of a Unity 5.5.6f1 MaterialPropertyBlock.
    pub legacy_block_arrays: HashMap<String, LegacyBlockArrays>,
    pub legacy_material55_transient: Option<Box<LegacyMaterial55Transient>>,
    pub keywords: Vec<String>,
    pub render_queue: i32,
    pub instancing: bool,
    pub double_sided_gi: bool,
}

/// A range of a compute or graphics buffer, by its handle (0 for none); a
/// size of 0 reaches the buffer's end.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct BufferRange {
    pub buffer: isize,
    pub offset: usize,
    pub size: usize,
}

impl BufferRange {
    pub fn whole(buffer: isize) -> Self {
        Self { buffer, ..Self::default() }
    }
}

/// Decoded pixels of a texture, top-down RGBA8, and its upload.
#[derive(Clone, Debug)]
pub(crate) struct Pixels {
    pub width: u32,
    pub height: u32,
    /// Shared between texture readers; writers copy on write (`Arc::make_mut`).
    pub rgba: std::sync::Arc<[u8]>,
    /// Revision bumped on every change (uploads are cached per revision).
    pub revision: u64,
}

#[derive(Clone, Debug)]
pub(crate) struct CanvasRendererState {
    // Renderer-owned Mesh wrapper, distinct from the input of SetMesh.
    pub mesh_view: Option<i32>,
    pub mesh: Option<std::sync::Arc<MeshData>>,
    pub materials: Vec<Option<i32>>,
    pub pop_materials: Vec<Option<i32>>,
    pub texture: Option<i32>,
    /// Shader properties of a sprite's secondary textures, for custom
    /// materials; the built-in UI shaders sample none.
    pub secondary: Vec<(String, Option<i32>)>,
    pub color: [f32; 4],
    pub alpha: f32,
    pub clip: Option<[f32; 4]>,
    /// Feather width inside the clip rectangle.
    pub clip_softness: [f32; 2],
    pub cull: bool,
    pub is_mask: bool,
    pub has_pop: bool,
    pub cull_transparent: bool,
}

impl Default for CanvasRendererState {
    fn default() -> Self {
        Self {
            mesh: None,
            mesh_view: None,
            materials: Vec::new(),
            pop_materials: Vec::new(),
            texture: None,
            secondary: Vec::new(),
            color: [1.0; 4],
            alpha: 1.0,
            clip: None,
            clip_softness: [0.0; 2],
            cull: false,
            is_mask: false,
            has_pop: false,
            cull_transparent: false,
        }
    }
}

#[derive(Default)]
pub(crate) struct Gfx {
    pub skin_buffers: HashMap<i32, super::render::static_world::skinned_buffers::History>,
    pub track_skin_buffers: bool,
    pub terrain_data: HashMap<i32, super::bind::terrain::Data>,
    pub(crate) early_director: super::bind::playables::LegacyDirector,
    pub early_terrain: super::bind::terrain::early::State,
    // The last completed world and projected 2D passes. A frame with no
    // submission replaces the corresponding set with an empty one.
    pub visible_world: std::collections::HashSet<i32>,
    pub visible_sprites: std::collections::HashSet<i32>,
    pub substance: super::bind::substance::State,
    pub cameras: super::bind::camera::pass::Cameras,
    pub indirect: super::bind::indirect::Indirect,
    pub sprites: super::bind::sprite_data::Storage,
    pub shapes: HashMap<i32,std::sync::Arc<super::bind::sprite_shape::Shape>>,
    pub shape_buffers: HashMap<i32, super::bind::sprite_shape::Buffers>,
    pub tilemaps: super::bind::tilemap::State,
    /// `NativeLeakDetectionMode` set by the game.
    pub leak_detection: Option<i32>,
    pub registered_atlases: Vec<i32>,
    pub splash: super::bind::splash::Splash,
    pub srp: super::bind::srp::Pipeline,
    pub pages: super::bind::material::pages::State,
    pub movies: HashMap<i32, super::bind::video::legacy::Movie>,
    /// Native copies behind `Mesh.GetAllBoneWeights`/`GetBonesPerVertex`
    /// (Allocator.None arrays the mesh owns): content hash, weights and
    /// per-vertex count addresses.
    pub skin_views: HashMap<i32, (u64, usize, usize)>,
    /// Native bind pose arrays handed out by `Mesh.GetBindposes`.
    pub bind_pose_views: HashMap<i32, (u64, usize)>,
    // Only requested plugin buffer views occupy guest storage.
    pub weight_views: HashMap<(i32, i32), (u64, usize)>,
    pub plugin_mesh_views: HashMap<(i32, Option<i32>), (u64, usize)>,
    pub plugin_events: Vec<(crysirror_dotnet::clr::heap::RootedObject, i32)>,
    pub mesh_buffers: HashMap<i32, super::bind::mesh::Buffers>,
    /// `Mesh.MeshData` storage by its guest handle.
    pub staged_meshes: HashMap<usize, super::bind::mesh::Staged>,
    pub meshes: HashMap<i32, std::sync::Arc<MeshData>>,
    // CPU revision and the independently edited device mesh.
    pub device_meshes: HashMap<i32, (u64, std::sync::Arc<MeshData>)>,
    pub materials: HashMap<i32, std::sync::Arc<MaterialData>>,
    // Per instance, never inherited through shared MaterialData or cloning.
    pub material_changes: HashMap<i32, super::bind::material::Changes>,
    pub textures: HashMap<i32, Pixels>,
    pub temporary_textures: HashMap<i32, crate::native::bind::rendertexture::Temporary>,
    pub retired_uploads: std::collections::BTreeSet<String>,
    /// Counts texture uploads, so a presenter can resend layers whose
    /// image path was reused for new pixels.
    pub upload_epoch: u64,
    /// CPU edits that have not yet been uploaded by Texture2D.Apply.
    pub texture_edits: HashMap<i32, Pixels>,
    pub texture_updates: HashMap<i32,u32>,
    pub texture_settings: crate::native::bind::material::textures::State,
    pub mip_chains: HashMap<i32, crate::native::bind::material::mips::Chain>,
    pub volumes: HashMap<i32, crate::native::bind::material::volume::Volume>,
    pub renderers: HashMap<i32, CanvasRendererState>,
    pub canvas_depths: HashMap<i32, (i32, i32)>,
    pub canvas_render_order: HashMap<i32, i32>,
    pub property_ids: HashMap<String, i32>,
    pub property_names: Vec<String>,
    pub shader_names: HashMap<i32, String>,
    pub parsed_shaders: HashMap<i32, std::sync::Arc<crate::shader::ShaderInfo>>,
    /// Signature checks for encountered Enviro weather shader variants.
    pub weather_programs: HashMap<i32, bool>,
    /// Inputs and resulting target revision of the last weather pass per
    /// target; an identical pass over an untouched target is skipped.
    pub weather_inputs: HashMap<i32, (Vec<u32>, u64)>,
    pub moon_programs: HashMap<i32, Option<crate::native::bind::graphics::offscreen::Program>>,
    pub offscreen_mips: Option<(i32, std::sync::Arc<Vec<crysirror_image::ImageSurface>>)>,
    pub sky_samples: Option<super::render::static_world::programs::sky::ambient::SkySamples>,
    pub texture_borders: HashMap<i32, [f32; 4]>,
    pub offscreen_depth: HashMap<i32, Vec<f32>>,
    pub offscreen_stencil: HashMap<i32, Vec<u8>>,
    pub global_floats: HashMap<String, f32>,
    pub global_integers: HashMap<String, i32>,
    pub global_vectors: HashMap<String, Vec4>,
    pub global_textures: HashMap<String, i32>,
    pub global_texgen: HashMap<String, i32>,
    pub global_texture_matrices: HashMap<String, String>,
    pub material_buffers: HashMap<(i32, String), isize>,
    pub global_buffers: HashMap<String, isize>,
    pub material_constants: HashMap<(i32, String), BufferRange>,
    pub global_constants: HashMap<String, BufferRange>,
    // Weak bindings. Asset unload and acceleration structure disposal
    // each remove the references they own. None is the global scope.
    pub acceleration_bindings: HashMap<(Option<(i32, i32)>, i32), isize>,
    pub temporary_render_texture_depth: i32,
    /// Display id and client origin relative to that display in the virtual player.
    pub main_window: (isize, [i32; 2]),
    pub display_modes: HashMap<isize, crate::native::bind::runtime::DisplayMode>,
    pub active_displays: std::collections::HashSet<isize>,
    pub global_matrices: HashMap<String, glam::Mat4>,
    /// Global float/vector/matrix arrays as flat components.
    pub global_arrays: HashMap<String, Vec<f32>>,
    pub(crate) legacy55_shader_projected_array: HashMap<String, usize>,
    pub(crate) legacy55_shader_extra_arrays: [HashMap<String, Vec<f32>>; 3],
    pub global_keywords: Vec<String>,
    pub shader_changes: super::bind::material::GlobalChanges,
    /// `Shader.maximumChunksOverride`; 0 keeps every chunk loaded.
    pub shader_chunks_override: i32,
    pub keyword_names: super::bind::shader_keywords::Globals,
    /// Keywords enabled on ComputeShader objects.
    pub compute_keywords: HashMap<i32, Vec<String>>,
    pub compute_textures: HashMap<(i32, i32, i32), crate::native::bind::compute::textures::Binding>,
    pub compute_params: HashMap<i32, HashMap<String, crate::managed::Value>>,
    pub compute_constants: HashMap<(i32, i32), BufferRange>,
    pub local_keywords_2019: HashMap<i32, std::sync::Arc<Vec<String>>>,
    pub keyword_registry_2019: super::bind::shader_variants::keywords2019::Registry,
    pub next_revision: u64,
    /// Uploaded image paths by (texture id, revision).
    pub uploads: HashMap<i32, (u64, String)>,
    pub alpha_pages: HashMap<i32, std::sync::Arc<super::render::alpha_pages::Page>>,
    pub white: Option<i32>,
    pub black: Option<i32>,
    pub default_ui_material: Option<i32>,
    /// Material instances created by `Renderer.material(s)`.
    pub renderer_instances: HashMap<i32, Vec<Option<i32>>>,
    /// Property blocks by (renderer, material index or -1); each
    /// `SetPropertyBlock` stores a new instance.
    pub property_blocks: HashMap<(i32, i32), std::sync::Arc<MaterialData>>,
    /// Live overrides are independent of serialized prefab bounds.
    pub renderer_bounds: HashMap<i32, super::bind::renderer::BoundsOverrides>,
    pub property_block_owners: super::bind::renderer::PropertyBlockOwnership,
    /// Meshes created by `MeshFilter.mesh` (already instances).
    pub mesh_instances: std::collections::HashSet<i32>,
    pub active_render_texture: Option<i32>,
    pub srp_2017_explicit_projection: Option<glam::Mat4>,
    /// Graphics.DrawMesh* submissions of the current frame.
    pub draw_queue: Vec<crate::native::bind::graphics::DrawCall>,
    pub brg: crate::native::bind::batch_renderer_group::Groups,
    pub gl: crate::native::bind::graphics::Gl,
}

impl Gfx {
    /// New large surfaces can share a live transparent image. Do not keep
    /// even a Weak<[u8]> after release: that would retain its allocation.
    /// Never reuse mutable edits or assume that an old revision is blank.
    pub(super) fn transparent(&self, len: usize) -> super::R<std::sync::Arc<[u8]>> {
        if len >= 1 << 20 {
            const ZERO: [u8; 4096] = [0; 4096];
            for p in self.textures.values().filter(|p| p.rgba.len() == len) {
                if p.rgba.chunks(ZERO.len()).all(|chunk| chunk == &ZERO[..chunk.len()]) {
                    return Ok(p.rgba.clone());
                }
            }
        }
        let mut rgba = Vec::new();
        rgba.try_reserve_exact(len).map_err(|_| super::host("texture pixel allocation failed"))?;
        rgba.resize(len, 0);
        Ok(rgba.into())
    }

    /// A source binding, a render target and its copy may refer to the
    /// same bytes. Keep per-object revisions, mip chains and uploads.
    pub(super) fn share_image(&self, pixels: &mut Pixels) {
        let n = pixels.rgba.len();
        if n < 1 << 20 { return; }
        for other in self.textures.values() {
            if other.rgba.len() != n { continue; }
            if std::sync::Arc::ptr_eq(&pixels.rgba, &other.rgba) { return; }
            // Quick rejects are only a filter. Require exact byte equality.
            if [0, n / 4, n / 2, n - 64].into_iter().all(|i|
                other.rgba[i..i + 64] == pixels.rgba[i..i + 64])
                && other.rgba == pixels.rgba
            {
                pixels.rgba = other.rgba.clone();
                return;
            }
        }
    }

    pub(crate) fn set_active_render_texture(&mut self, target: Option<i32>) {
        self.active_render_texture = target;
        if self.srp_2017_explicit_projection.is_some() {
            self.refresh_projection_2017();
        }
    }

    pub(crate) fn refresh_projection_2017(&mut self) {
        if let Some(projection) = self.srp_2017_explicit_projection {
            let y = if self.active_render_texture.is_some() {
                -1.
            } else {
                1.
            };
            let clip = glam::Mat4::from_cols(
                Vec4::X,
                Vec4::Y * y,
                Vec4::Z * 0.5,
                Vec4::W + Vec4::Z * 0.5,
            );
            self.gl.projection = clip * projection;
        }
        let vp = self.gl.projection * self.gl.model_view;
        self.global_matrices.insert("unity_MatrixVP".into(), vp);
    }

    pub(crate) fn texture_updated(&mut self, id: i32) {
        let count = self.texture_updates.entry(id).or_default();
        *count = count.wrapping_add(1);
    }
    /// Object.Destroy and AssetBundle.Unload(true) retire the same backing.
    pub(crate) fn forget_asset(&mut self, id: i32, class: i32) {
        if matches!(class, 72 | super::classes::RAY_TRACING_SHADER) {
            self.acceleration_bindings.retain(|(scope,_),_| !matches!(scope, Some((owner,_)) if *owner == id));
            self.compute_params.remove(&id);
            self.compute_textures.retain(|(shader,_,_),_| *shader != id);
            self.compute_keywords.remove(&id);
            self.compute_constants.retain(|(shader,_),_| *shader != id);
        }
        if matches!(class, 21 | 185) {
            // CanvasRenderer holds non-owning material references. Preserve
            // indices and counts when a mask or transient UI material dies.
            for canvas in self.renderers.values_mut() {
                for slot in canvas.materials.iter_mut().chain(&mut canvas.pop_materials) {
                    if *slot == Some(id) {
                        *slot = None;
                    }
                }
            }
        }
        if class == 21 {
            self.material_changes.remove(&id);
            self.material_buffers.retain(|(owner,_),_| *owner != id);
            self.material_constants.retain(|(owner, _), _| *owner != id);
        }
        self.terrain_data.remove(&id);
        self.early_terrain.release(id);
        self.renderer_bounds.remove(&id);
        self.property_block_owners.forget_renderer(&mut self.property_blocks, id);
        use super::bind::{material, mesh, rendertexture};
        match class {
            185 => {
                self.substance.forget(id);
                self.materials.remove(&id);
            }
            186 => {
                self.substance.forget(id);
                self.forget_texture(id);
            }
            152 | 171 | material::CLASS_TEXTURE_2D | material::volume::CLASS
            | material::volume::ARRAY_CLASS | material::volume::CUBE_CLASS
            | material::volume::CUBE_ARRAY_CLASS | rendertexture::CLASS_RENDER_TEXTURE
            | rendertexture::CLASS_CUSTOM_RENDER_TEXTURE => self.forget_texture(id),
            material::CLASS_SHADER => {
                self.parsed_shaders.remove(&id);
                self.local_keywords_2019.remove(&id);
                self.shader_names.remove(&id);
                self.moon_programs.remove(&id);
                self.weather_programs.remove(&id);
            }
            material::CLASS_MATERIAL => { self.materials.remove(&id); }
            mesh::CLASS_MESH => self.forget_mesh(id),
            _ => {}
        }
    }

    pub(crate) fn forget_texture(&mut self, id: i32) {
        if self.sky_samples.as_ref().is_some_and(|s| s.references(id)) {
            self.sky_samples = None;
        }
        self.movies.remove(&id);
        self.texture_borders.remove(&id);
        self.offscreen_depth.remove(&id);
        self.offscreen_stencil.remove(&id);
        if self.offscreen_mips.as_ref().is_some_and(|(tex, _)| *tex == id) {
            self.offscreen_mips = None;
        }
        self.volumes.remove(&id);
        self.texture_edits.remove(&id);
        self.mip_chains.remove(&id);
        self.texture_updates.remove(&id);
        self.texture_settings.remove(id);
        self.textures.remove(&id);
        self.temporary_textures.remove(&id);
        self.global_textures.retain(|_, bound| *bound != id);
        self.compute_textures.retain(|_, binding| !binding.references(id));
        if self.active_render_texture == Some(id) {
            self.set_active_render_texture(None);
        }
        if let Some(page) = self.alpha_pages.remove(&id) {
            self.retired_uploads.insert(page.path.clone());
        }
        if let Some((_, path)) = self.uploads.remove(&id) {
            self.retired_uploads.insert(path);
        }
    }

    pub(crate) fn forget_mesh(&mut self, id: i32) {
        self.device_meshes.remove(&id);
        self.meshes.remove(&id);
        self.mesh_buffers.remove(&id);
    }
    pub(crate) fn store_mesh(&mut self, id: i32, mesh: impl Into<std::sync::Arc<MeshData>>) {
        let mut mesh = mesh.into();
        let next = std::sync::Arc::make_mut(&mut mesh);
        next.revision = self.revision();
        if let Some(previous) = self.meshes.get(&id) {
            next.dynamic |= previous.dynamic;
            next.script_access_disabled |= previous.script_access_disabled;
            // Replacement geometry may have been baked or combined, so its
            // original file offsets no longer describe the live buffer.
            next.channel_source.invalidate();
        }
        self.meshes.insert(id, mesh);
    }

    pub fn property_id(&mut self, name: &str) -> i32 {
        if let Some(&id) = self.property_ids.get(name) {
            return id;
        }
        let id = self.property_names.len() as i32;
        self.property_names.push(name.to_owned());
        self.property_ids.insert(name.to_owned(), id);
        id
    }
    pub(crate) fn registered_property_name(&self, id: i32) -> Option<&str> {
        self.property_names.get(id as usize).map(String::as_str)
    }
    pub fn record_global_keyword(&mut self, name: &str) {
        if self.shader_changes.enabled {
            let index = self.keyword_names.create(name);
            self.shader_changes.keywords.insert(index as i32);
        }
    }
    pub fn property_name(&self, id: i32) -> String {
        self.property_names.get(id as usize).cloned().unwrap_or_default()
    }
    pub fn revision(&mut self) -> u64 {
        self.next_revision += 1;
        self.next_revision
    }
}

/// Initial material state from a serialized Material (`m_SavedProperties`).
pub(crate) fn material_from_fields(f: &Fields, resolve: &mut dyn FnMut(crate::PPtr) -> Option<i32>) -> MaterialData {
    let mut m = MaterialData { render_queue: f.int("m_CustomRenderQueue").unwrap_or(-1) as i32, ..MaterialData::default() };
    m.instancing = f.bool("m_EnableInstancingVariants").unwrap_or(false);
    m.double_sided_gi = f.bool("m_DoubleSidedGI").unwrap_or(false);
    if let Some(p) = f.pptr("m_Shader") {
        m.shader = resolve(p);
    }
    if let Some(k) = f.string("m_ShaderKeywords") {
        m.keywords = k.split_whitespace().map(str::to_owned).collect();
    }
    let Some(props) = f.fields("m_SavedProperties") else { return m };
    let pairs = |name: &str| -> Vec<(String, managed::Value)> {
        props
            .array(name)
            .unwrap_or(&[])
            .iter()
            .filter_map(|v| match v {
                managed::Value::Struct(p) => Some((p.string("first").unwrap_or("").to_owned(), p.get("second")?.clone())),
                _ => None,
            })
            .collect()
    };
    for (k, v) in pairs("m_Floats") {
        if let managed::Value::Float(x) = v {
            m.floats.insert(k, x as f32);
        }
    }
    for (k, v) in pairs("m_Ints") {
        if let managed::Value::Int(x) = v {
            m.integers.insert(k, x as i32);
        }
    }
    for (k, v) in pairs("m_Colors") {
        if let Some(c) = crate::native::bind::props::floats(Some(&v), 4) {
            m.colors.insert(k, Vec4::new(c[0], c[1], c[2], c[3]));
        }
    }
    for (k, v) in pairs("m_TexEnvs") {
        if let managed::Value::Struct(t) = v {
            let fl = |n: &str, d: [f32; 2]| t.components(n).filter(|v| v.len() >= 2).map_or(Vec2::from(d), |v| Vec2::new(v[0], v[1]));
            m.textures.insert(
                k,
                TexEnv {
                    texture: t.pptr("m_Texture").and_then(|p| resolve(p)),
                    scale: fl("m_Scale", [1.0, 1.0]),
                    offset: fl("m_Offset", [0.0, 0.0]),
                },
            );
        }
    }
    m
}

#[test]
fn retiring_textures_unlinks_only_their_own_storage() {
    use super::bind::material::volume;
    let mut g = Gfx::default();
    let live = std::sync::Arc::<[u8]>::from([255; 16]);
    for (id, class) in [(1, volume::ARRAY_CLASS), (2, volume::CUBE_CLASS), (3, volume::CUBE_ARRAY_CLASS)] {
        g.textures.insert(id, Pixels { width: 2, height: 2, rgba: live.clone(), revision: 1 });
        g.uploads.insert(id, (1, format!("image{id}")));
        g.texture_updated(id);
        g.forget_asset(id, class);
        assert!(!g.textures.contains_key(&id));
        assert!(!g.texture_updates.contains_key(&id));
        assert!(g.retired_uploads.contains(&format!("image{id}")));
    }
    assert_eq!(std::sync::Arc::strong_count(&live),1);
}

#[test]
fn retired_material_clears_only_matching_canvas_slots() {
    let mut gfx = Gfx::default();
    gfx.renderers.insert(5, CanvasRendererState {
        materials: vec![Some(100), Some(200), Some(100)],
        pop_materials: vec![Some(200), Some(100)],
        ..Default::default()
    });
    gfx.forget_asset(100, super::bind::material::CLASS_MATERIAL);
    assert_eq!(gfx.renderers[&5].materials, [None, Some(200), None]);
    assert_eq!(gfx.renderers[&5].pop_materials, [Some(200), None]);
    gfx.forget_asset(200, 185);
    assert_eq!(gfx.renderers[&5].materials, [None; 3]);
    assert_eq!(gfx.renderers[&5].pop_materials, [None; 2]);
}

#[test]
fn live_large_surfaces_share_only_identical_pixels_and_detach_on_write() -> super::R<()> {
    use std::sync::Arc;
    let mut gfx = Gfx::default();
    let size = 1024 * 1024;
    let mut first = Pixels { width: 512, height: 512, revision: 1, rgba: gfx.transparent(size)? };
    gfx.textures.insert(1, first.clone());
    let mut other = Pixels { width: 512, height: 512, revision: 2, rgba: gfx.transparent(size)? };
    assert!(Arc::ptr_eq(&first.rgba, &other.rgba));
    Arc::make_mut(&mut first.rgba)[777] = 123;
    assert_eq!(other.rgba[777], 0);
    gfx.textures.insert(1, first.clone());
    gfx.share_image(&mut other);
    assert!(!Arc::ptr_eq(&first.rgba, &other.rgba));
    Arc::make_mut(&mut other.rgba)[777] = 123;
    gfx.share_image(&mut other);
    assert!(Arc::ptr_eq(&first.rgba, &other.rgba));
    assert_eq!(other.revision, 2);
    assert_eq!(gfx.transparent(size)?[777], 0);
    gfx.forget_texture(1);
    assert_eq!(Arc::strong_count(&first.rgba), 2);
    Ok(())
}
