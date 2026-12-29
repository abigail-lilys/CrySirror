// SPDX-License-Identifier: MPL-2.0
//! Camera, lighting environment and PBR scene extraction (ADR 0010).
//! Plain data only: asset paths are logical and client-scoped; GPU resources
//! (textures, prefiltered environment maps, shadow maps) are rebuilt by the
//! renderer from these references and are never saved.
use crate::{
    model::{Camera, Geometry, Scene3d},
    world::{EntityHandle, World, geometry_data},
};
use anyhow::{Result, ensure};
use glam::Vec3;
use serde::{Deserialize, Serialize};

fn finite(v: &[f32]) -> bool {
    v.iter().all(|x| x.is_finite() && x.abs() <= 1_000_000.)
}
fn one() -> f32 {
    1.
}
fn sun_dir() -> [f32; 3] {
    [-0.4, -1.0, -0.3]
}
fn white3() -> [f32; 3] {
    [1.; 3]
}
fn sun_lux() -> f32 {
    3.
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Sun {
    /// Direction the light travels (world space).
    #[serde(default = "sun_dir")]
    pub direction: [f32; 3],
    /// Linear RGB color.
    #[serde(default = "white3")]
    pub color: [f32; 3],
    /// Illuminance (lux-like renderer units).
    #[serde(default = "sun_lux")]
    pub intensity: f32,
    /// Cast shadows (cascades or virtual shadow maps).
    #[serde(default = "yes")]
    pub shadows: bool,
    /// Fraction of the light a cast shadow removes (Unity `Light.shadowStrength`):
    /// visibility becomes `mix(1, shadow, strength)`.
    #[serde(default = "one")]
    pub shadow_strength: f32,
    /// Angular diameter of the sun disc in degrees (the real sun is about
    /// 0.53). Hardware ray-traced shadows sample the disc and denoise over
    /// time; 0 keeps one exact hard-shadow ray. Raster shadows ignore it.
    #[serde(default)]
    pub angular_diameter_degrees: f32,
}
fn yes() -> bool {
    true
}
impl Default for Sun {
    fn default() -> Self {
        Self {
            direction: sun_dir(),
            color: white3(),
            intensity: sun_lux(),
            shadows: true,
            shadow_strength: 1.,
            angular_diameter_degrees: 0.,
        }
    }
}

/// Height fog. The default model is exponential height fog (the UE
/// "ExponentialHeightFog" model): density decays with height above
/// `base_height` and the line integral along each view ray gives the
/// opacity; `model` selects a per-fragment Gaussian profile instead.
/// Both add directional inscattering toward the sun.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Fog {
    /// Linear inscattered color.
    #[serde(default = "fog_color")]
    pub color: [f32; 3],
    /// Extinction per world unit at `base_height`.
    #[serde(default = "fog_density")]
    pub density: f32,
    /// Exponential decay per world unit of height (0 = uniform fog).
    #[serde(default = "fog_falloff")]
    pub height_falloff: f32,
    /// World height where `density` applies.
    #[serde(default)]
    pub base_height: f32,
    /// Distance from the camera before fog starts.
    #[serde(default)]
    pub start_distance: f32,
    /// Opacity cap (keeps distant geometry and sky partly visible).
    #[serde(default = "one")]
    pub max_opacity: f32,
    /// Extra inscattering toward the sun (color × sun color × strength).
    #[serde(default)]
    pub sun_scattering: f32,
    /// Sharpness of the inscattering lobe toward the sun (1..256).
    #[serde(default = "fog_exponent")]
    pub sun_exponent: f32,
    /// How opacity grows with distance and height.
    #[serde(default)]
    pub model: FogModel,
    /// `smoothstep`: view depth where the fog reaches `max_opacity`.
    #[serde(default)]
    pub end_distance: f32,
    /// Optional authored, world-anchored modulation of the inscattered light.
    /// It never changes fog opacity or the underlying surface albedo.
    #[serde(default)]
    pub texture_modulation: Option<FogTextureModulation>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FogTextureModulation {
    pub texture: String,
    pub strength: f32,
    pub near_range: [f32; 3],
    pub far_range: [f32; 3],
    /// World units per second, applied before the reciprocal spatial range.
    pub near_velocity: [f32; 3],
    pub far_velocity: [f32; 3],
    pub near_fade: f32,
}
impl FogTextureModulation {
    fn valid(&self) -> bool {
        !self.texture.is_empty() && self.texture.len() <= 4096
            && self.texture.split('/').all(|p| !p.is_empty() && p != ".." && p != ".")
            && (0.0..=1000.).contains(&self.strength)
            && self.near_range.iter().chain(&self.far_range).all(|v| (1e-5..=1e6).contains(v))
            && finite(&self.near_velocity) && finite(&self.far_velocity)
            && (1e-5..=1e6).contains(&self.near_fade)
    }
}

/// The fog's opacity model.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FogModel {
    /// The ray integral of `density·e^(−height_falloff·(h−base_height))`.
    #[default]
    Exponential,
    /// Per fragment, `max_opacity·(1 − e^(−(d·b)²))` with
    /// `d = density·(distance − start_distance)⁺` and
    /// `b = (1 − height_falloff·(h − base_height))⁺`: a Gaussian in
    /// distance over a linear height ramp. A negative `height_falloff`
    /// thickens the fog with height.
    Gaussian,
    /// The Gaussian distance/height ramp, using linear camera-forward
    /// depth instead of radial distance (e.g. a console depth-buffer resolve).
    GaussianViewDepth,
    /// Saturated linear interpolation between start and end along camera Z.
    LinearViewDepth,
    /// Homogeneous exponential extinction along camera Z.
    ExponentialViewDepth,
    /// `max_opacity·smoothstep(start_distance, end_distance, depth)` with
    /// `depth` the fragment's view-space depth, ignoring `density` and
    /// height (linear fog of WebGL engines). Particles measure distance.
    Smoothstep,
}
fn fog_color() -> [f32; 3] {
    [0.45, 0.5, 0.6]
}
fn fog_density() -> f32 {
    0.02
}
fn fog_falloff() -> f32 {
    0.2
}
fn fog_exponent() -> f32 {
    8.
}
impl Fog {
    pub fn validate(&self) -> Result<()> {
        ensure!(
            finite(&self.color)
                && self.color.iter().all(|c| (0.0..=1000.).contains(c))
                && (0.0..=100.).contains(&self.density)
                && (if matches!(self.model, FogModel::Gaussian | FogModel::GaussianViewDepth) { -100.0..=100. } else { 0.0..=100. }).contains(&self.height_falloff)
                && self.base_height.is_finite()
                && self.base_height.abs() <= 1e6
                && (0.0..=1e6).contains(&self.start_distance)
                && self.end_distance.is_finite()
                && (self.model != FogModel::LinearViewDepth || self.end_distance > self.start_distance)
                && self.end_distance.abs() <= 1e6
                && (0.0..=1.).contains(&self.max_opacity)
                && (0.0..=1000.).contains(&self.sun_scattering)
                && (1.0..=256.).contains(&self.sun_exponent)
                && self.texture_modulation.as_ref().is_none_or(FogTextureModulation::valid),
            "invalid fog"
        );
        Ok(())
    }
}

/// Eye adaptation: exposure maps the metered average luminance to middle
/// gray (0.18), clamped to a luminance range and adapted over time.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AutoExposure {
    /// Darkest/brightest average luminance (log2) the camera adapts to.
    #[serde(default = "ae_min")]
    pub min_log2: f32,
    /// Brightest average luminance (log2) the camera adapts to.
    #[serde(default = "ae_max")]
    pub max_log2: f32,
    /// Adaptation rates (1/s) toward brighter and darker scenes.
    #[serde(default = "ae_up")]
    pub speed_up: f32,
    /// Adaptation rate (1/s) toward darker scenes.
    #[serde(default = "ae_down")]
    pub speed_down: f32,
    /// Exposure compensation in stops, added to `Environment.exposure`.
    #[serde(default)]
    pub compensation: f32,
}
fn ae_min() -> f32 {
    -8.
}
fn ae_max() -> f32 {
    8.
}
fn ae_up() -> f32 {
    3.
}
fn ae_down() -> f32 {
    1.
}
impl AutoExposure {
    pub fn validate(&self) -> Result<()> {
        ensure!(
            [
                self.min_log2,
                self.max_log2,
                self.speed_up,
                self.speed_down,
                self.compensation
            ]
            .iter()
            .all(|x| x.is_finite())
                && -24. <= self.min_log2
                && self.min_log2 <= self.max_log2
                && self.max_log2 <= 24.
                && (0.0..=100.).contains(&self.speed_up)
                && (0.0..=100.).contains(&self.speed_down)
                && self.compensation.abs() <= 20.,
            "invalid auto exposure"
        );
        Ok(())
    }
}

/// Virtual shadow maps for the sun (ADR 0027): camera-centred clipmap of
/// 8192² virtual levels; level 0 has `texel_size` meters per shadow texel.
/// Replaces the cascades when set.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VirtualShadows {
    /// Meters per shadow texel at level 0.
    #[serde(default = "vsm_texel")]
    pub texel_size: f32,
    /// Clipmap levels (1..16); level l has texel `texel_size·2^l`.
    #[serde(default = "vsm_levels")]
    pub levels: u32,
}
fn vsm_texel() -> f32 {
    0.02
}
fn vsm_levels() -> u32 {
    10
}
impl VirtualShadows {
    pub fn validate(&self) -> Result<()> {
        ensure!(
            self.texel_size.is_finite()
                && (0.0001..=10.).contains(&self.texel_size)
                && (1..=16).contains(&self.levels),
            "invalid virtual shadows"
        );
        Ok(())
    }
}

/// Cluster-LOD virtualized geometry (ADR 0026): static model primitives get
/// a crack-free cluster DAG at load and draw the cut whose geometric error
/// projects to at most `pixel_error` pixels.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GeometryLod {
    /// Allowed projected geometric error in pixels (0 = full detail).
    #[serde(default = "one")]
    pub pixel_error: f32,
    /// Select and frustum-cull clusters on the GPU (compute + indirect
    /// draws); false keeps the CPU reference path.
    #[serde(default = "lod_gpu")]
    pub gpu: bool,
}
fn lod_gpu() -> bool {
    true
}
impl GeometryLod {
    pub fn validate(&self) -> Result<()> {
        ensure!(
            self.pixel_error.is_finite() && (0.0..=1000.).contains(&self.pixel_error),
            "invalid geometry LOD"
        );
        Ok(())
    }
}

/// Per-pixel diffuse irradiance from native ray queries (ADR 0060).
/// Requires the explicit hardware ray-tracing rendering path.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RayTracedGi {
    /// Cosine-weighted hemisphere rays per visible pixel (1..64).
    #[serde(default = "gi_samples")]
    pub samples: u32,
    /// Ray length in world meters; misses use environment irradiance.
    #[serde(default = "ssr_distance")]
    pub max_distance: f32,
    /// Multiplier of the computed diffuse irradiance (0..16).
    #[serde(default = "one")]
    pub intensity: f32,
}
fn gi_samples() -> u32 {
    8
}
impl RayTracedGi {
    pub fn validate(&self) -> Result<()> {
        ensure!(
            (1..=64).contains(&self.samples)
                && self.max_distance.is_finite()
                && (0.01..=10000.).contains(&self.max_distance)
                && self.intensity.is_finite()
                && (0.0..=16.).contains(&self.intensity),
            "invalid ray-traced GI"
        );
        Ok(())
    }
}

/// Screen-space reflections (ADR 0023): rays marched against the depth
/// prepass, radiance reprojected from the previous HDR frame, blended over
/// the prefiltered environment specular by hit confidence and roughness.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ScreenSpaceReflections {
    /// Strength of the screen-space contribution (0..4).
    #[serde(default = "one")]
    pub intensity: f32,
    /// World-space ray length (m).
    #[serde(default = "ssr_distance")]
    pub max_distance: f32,
    /// Depth tolerance (m) for counting a ray as behind a surface.
    #[serde(default = "ssr_thickness")]
    pub thickness: f32,
    /// Roughness at which reflections have fully faded to the environment.
    #[serde(default = "ssr_roughness")]
    pub max_roughness: f32,
    /// Linear march steps (refined by a binary search).
    #[serde(default = "ssr_steps")]
    pub steps: u32,
    /// Trace GGX glossy rays against the scene when the renderer runs the
    /// hardware ray-tracing path (ADR 0058); screen space otherwise. The
    /// technique actually used is reported in the RT statistics.
    #[serde(default)]
    pub ray_traced: bool,
    /// GGX rays per pixel on the hardware path (1..64); exact mirrors use one.
    #[serde(default = "reflection_samples")]
    pub ray_samples: u32,
}
fn reflection_samples() -> u32 {
    16
}
fn ssr_distance() -> f32 {
    30.
}
fn ssr_thickness() -> f32 {
    0.3
}
fn ssr_roughness() -> f32 {
    0.6
}
fn ssr_steps() -> u32 {
    48
}
impl ScreenSpaceReflections {
    pub fn validate(&self) -> Result<()> {
        ensure!(
            [
                self.intensity,
                self.max_distance,
                self.thickness,
                self.max_roughness
            ]
            .iter()
            .all(|x| x.is_finite())
                && (0.0..=4.).contains(&self.intensity)
                && (0.01..=10_000.).contains(&self.max_distance)
                && (0.001..=100.).contains(&self.thickness)
                && (0.01..=1.).contains(&self.max_roughness)
                && (4..=256).contains(&self.steps)
                && (1..=64).contains(&self.ray_samples),
            "invalid screen-space reflections"
        );
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Tonemap {
    /// Khronos PBR Neutral: hue-preserving, matches glTF sample viewers.
    #[default]
    PbrNeutral,
    /// ACES filmic approximation (Narkowicz).
    Aces,
    /// Clamp only, for debugging linear output.
    None,
    /// Hable's filmic curve as published for Uncharted 2 (GDC 2010,
    /// "Uncharted 2: HDR Lighting"): shoulder 0.15, linear strength 0.50,
    /// linear angle 0.10, toe strength 0.20, toe numerator 0.02, toe
    /// denominator 0.30, white point 11.2, after a fixed 2× exposure bias.
    Filmic,
    /// Simple Reinhard `c / (1 + c)`.
    Reinhard,
    /// Hejl and Burgess-Dawson's filmic fit (Cineon): `x = max(0, c −
    /// 0.004)`, `(x(6.2x + 0.5) / (x(6.2x + 1.7) + 0.06))^2.2`.
    Cineon,
    /// Stephen Hill's ACES fit (the sRGB→ACES input matrix, the RRT+ODT
    /// rational fit, the output matrix) after a 1/0.6 exposure, as WebGL
    /// engines ship it.
    AcesFitted,
}

/// How the tonemapped colour is written to the display.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OutputTransfer {
    /// Linear light encoded as sRGB.
    #[default]
    Srgb,
    /// The shaded values written to the display unencoded, as renderers
    /// without colour management do (their textures and colours are taken
    /// as display values and lit as if linear).
    None,
}

/// Hable's filmic curve `f(x) = (x(Ax + CB) + DE) / (x(Ax + B) + DF) − E/F`
/// (A shoulder, B linear strength, C linear angle, D toe strength, E toe
/// numerator, F toe denominator), applied as `f(2^bias · x) / f(white)`.
/// The defaults are the published constants of [`Tonemap::Filmic`].
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FilmicCurve {
    #[serde(default = "filmic_shoulder")]
    pub shoulder: f32,
    #[serde(default = "filmic_linear")]
    pub linear: f32,
    #[serde(default = "filmic_angle")]
    pub angle: f32,
    #[serde(default = "filmic_toe")]
    pub toe: f32,
    #[serde(default = "filmic_toe_numerator")]
    pub toe_numerator: f32,
    #[serde(default = "filmic_toe_denominator")]
    pub toe_denominator: f32,
    #[serde(default = "filmic_white")]
    pub white: f32,
    /// Stops of exposure before the curve.
    #[serde(default = "one")]
    pub exposure_bias: f32,
}
impl Default for FilmicCurve {
    fn default() -> Self {
        Self { shoulder: 0.15, linear: 0.5, angle: 0.1, toe: 0.2, toe_numerator: 0.02, toe_denominator: 0.3, white: 11.2, exposure_bias: 1. }
    }
}
impl FilmicCurve {
    /// Uniform values: `[A, B, C, D]`, `[E, F, white, 2^bias]`.
    pub fn uniforms(&self) -> [[f32; 4]; 2] {
        let ok = |v: f32, d: f32| if v.is_finite() { v } else { d };
        let d = Self::default();
        [
            [ok(self.shoulder, d.shoulder), ok(self.linear, d.linear), ok(self.angle, d.angle), ok(self.toe, d.toe)],
            [ok(self.toe_numerator, d.toe_numerator), ok(self.toe_denominator, d.toe_denominator).max(1e-4), ok(self.white, d.white).max(1e-3), 2f32.powf(ok(self.exposure_bias, 1.).clamp(-16., 16.))],
        ]
    }
}
fn filmic_shoulder() -> f32 {
    0.15
}
fn filmic_linear() -> f32 {
    0.5
}
fn filmic_angle() -> f32 {
    0.1
}
fn filmic_toe() -> f32 {
    0.2
}
fn filmic_toe_numerator() -> f32 {
    0.02
}
fn filmic_toe_denominator() -> f32 {
    0.3
}
fn filmic_white() -> f32 {
    11.2
}

/// Colour adjustments before tonemapping (URP `ColorAdjustments`-style):
/// a linear colour filter, contrast around middle grey (0.18) and
/// saturation around Rec. 709 luminance. Neutral values are 1.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ColorGrading {
    /// Fraction of exposed scene luminance to mix in *before* RGB gain/lift.
    /// Independent from the post-filter saturation; zero is neutral.
    #[serde(default)]
    pub pre_filter_desaturation: f32,
    /// Linear-HDR lift after the colour filter and before contrast/tonemapping.
    #[serde(default)]
    pub color_offset: [f32; 3],
    #[serde(default = "white3")]
    pub color_filter: [f32; 3],
    #[serde(default = "one")]
    pub contrast: f32,
    #[serde(default = "one")]
    pub saturation: f32,
}

impl Default for ColorGrading {
    fn default() -> Self {
        Self { pre_filter_desaturation:0., color_filter: [1.; 3], color_offset: [0.;3], contrast: 1., saturation: 1. }
    }
}

/// Resource quality for the shared raster renderer. Unsupported sample
/// counts are reduced to the nearest supported count on the active device.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct RasterQuality {
    /// Requested raster sample count: 1, 2, 4 or 8.
    pub samples: u32,
    /// Edge size in pixels of each cascaded sun shadow map.
    pub shadow_map_size: u32,
    /// Maximum anisotropy of the trilinear material sampler, from 1 to 16.
    pub anisotropy: u16,
}
impl Default for RasterQuality {
    fn default() -> Self {
        Self { samples: 4, shadow_map_size: 2048, anisotropy: 16 }
    }
}

/// Depth-controlled spatial HDR reconstruction, applied before display/UI.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DepthOfField {
    /// View-space distances: near maximum, near focus edge, far focus edge, far maximum.
    pub distances: [f32; 4],
    pub strengths: [f32; 2],
    /// Native-resolution sample weights at distances zero through eight pixels.
    pub kernel: [f32; 9],
}
impl DepthOfField {
    pub fn active(&self) -> bool { self.strengths.iter().any(|s| *s > 0.) && self.kernel[0] > 0. }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SnowSheen {
    pub rim: [f32;3],
    pub scatter: [f32;3],
    pub cosines: [f32;4],
}

#[derive(Clone,Copy,Debug,PartialEq,Serialize,Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ParticleFieldLighting {
    pub tint:[f32;3],pub ambient:[f32;3],
    /// Forward fog colour W: half the current authored fog noise gain.
    #[serde(default)] pub fog_scatter_add:f32,
    pub range:[f32;4],pub floor_height:[f32;2],pub density:[f32;2],pub fog_color:[f32;3],
}
impl ParticleFieldLighting {
    pub fn finite(&self)->bool{
        self.fog_scatter_add.is_finite() && self.tint.iter().chain(&self.ambient).chain(&self.range).chain(&self.floor_height).chain(&self.density).chain(&self.fog_color).all(|x|x.is_finite())
    }
}
/// Separate screen-space regular, floor and remote-atmosphere parameters.
#[derive(Clone,Copy,Debug,PartialEq,Serialize,Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PostFogLayers {
    pub range:[f32;4], pub floor_height:[f32;2], pub density:[f32;4],
    pub color:[f32;3], pub remote_range:[f32;4], pub remote_density:f32,
    pub remote_color:[f32;3],
}
impl PostFogLayers {
    pub fn finite(&self)->bool {
        self.range.iter().chain(&self.floor_height).chain(&self.density).chain(&self.color)
            .chain(&self.remote_range).chain(&self.remote_color).all(|v|v.is_finite()) && self.remote_density.is_finite()
    }
}
/// Authored per-view four-region depth caster projections and receiver
/// lookup. Only explicit native-atlas programs can activate this pass.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NativeSunAtlas {
    pub camera: Camera,
    pub canvas: [u32; 2],
    pub view_proj_columns: [[[f32; 4]; 4]; 4],
    pub lookup: [[f32; 4]; 4],
}

impl NativeSunAtlas {
    pub fn valid(&self) -> bool {
        self.canvas.into_iter().all(|n| (1..=32768).contains(&n))
            && self.lookup.iter().flatten().all(|v| v.is_finite())
            && self.view_proj_columns.iter().all(|m| {
                m.iter().flatten().all(|v| v.is_finite())
                    && [m[0][3], m[1][3], m[2][3], m[3][3]] == [0., 0., 0., 1.]
                    && {
                        let det = glam::Mat4::from_cols_array_2d(m).determinant();
                        det.is_finite() && det != 0.
                    }
            })
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Environment {
    /// Optional scene-linear glow. When present it replaces the legacy bloom mix.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub glow: Option<Glow>,
    /// Opt-in original title HDR RGB glow, separate from generic PBR bloom
    /// and display HDR. The field is published only by the exact engine view.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub nd_title_glow: Option<NdTitleGlow>,
    /// Title-only native SDR display transfer; the exact authored camera
    /// must match the camera in the current scene submission.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub nd_title_sdr_camera: Option<Camera>,
    /// Display RGB cube flattened to a strip of horizontal blue slices.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color_lut: Option<ColorLut>,
    /// Scene-only edge attenuation, before the display transfer and UI.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vignette: Option<Vignette>,
    /// Resolve unshadowed spherical irradiance and sun visibility into a
    /// screen attachment before opaque materials sample it. Opt in only
    /// when the client has authored screen-light receivers.
    #[serde(default)]
    pub screen_surface_lighting: bool,
    #[serde(default,skip_serializing_if="Option::is_none")]
    pub depth_of_field: Option<DepthOfField>,
    /// Thin-lens focus distance, circle of confusion radius at infinity (pixels)
    /// and maximum radius (pixels). Mutually exclusive with depth_of_field.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thin_lens: Option<[f32; 3]>,
    /// Sparse projection of authored detail normals onto visible receiver positions.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub projected_normals: Option<std::sync::Arc<crate::surface_print::ProjectedNormals>>,
    /// Shared 64×64 R8 UV mask, four texels per word, x first.
    #[serde(default,skip_serializing_if="Option::is_none")]
    pub drawable_uv_mask: Option<std::sync::Arc<Vec<u32>>>,
    /// World-space mirror plane (n·x+w=0) for surfaces requesting the
    /// camera-projected reflection buffer; never a global environment reflection.
    #[serde(default,skip_serializing_if="Option::is_none")]
    pub planar_reflection: Option<[f32;4]>,
    /// Native sunlight depth atlas. Not a replacement for ordinary PBR shadows.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub native_sun_atlas: Option<NativeSunAtlas>,
    /// Equirectangular Radiance `.hdr` asset for image-based lighting and the
    /// sky. `None` uses a procedural gradient sky.
    #[serde(default)]
    pub hdr: Option<String>,
    /// Multiplier of the environment light (sky, IBL, GI fallback).
    #[serde(default = "one")]
    pub intensity: f32,
    /// Rotation of the environment around +Y, degrees.
    #[serde(default)]
    pub rotation_degrees: f32,
    /// Exposure in EV stops added before tonemapping.
    #[serde(default)]
    pub exposure: f32,
    /// HDR to display mapping.
    #[serde(default)]
    pub tonemap: Tonemap,
    /// Display encoding after tonemapping.
    #[serde(default)]
    pub output_transfer: OutputTransfer,
    /// Draw the environment as the background (false: black).
    #[serde(default = "yes")]
    pub show_sky: bool,
    /// Directional sun light; `null` for none.
    #[serde(default)]
    pub sun: Option<Sun>,
    /// Key light of toon materials (direction, colour, intensity; shadow
    /// fields unused), for scenes that light characters apart from the world
    /// (Unity per-layer character lights). `null` lights them with the sun;
    /// cast shadows always come from the sun.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub toon_light: Option<Sun>,
    /// `toon_light.direction` is in camera space (x right, y up, z toward
    /// the viewer): a key light attached to the camera, e.g. a Unity light
    /// parented to it. The renderer applies the camera rotation each frame.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub toon_light_camera: bool,
    /// Uniform ambient radiance (linear RGB) replacing the environment's
    /// diffuse spherical harmonics, e.g. a flat `RenderSettings.ambientLight`.
    /// Scaled by `intensity` like the environment it replaces.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ambient: Option<[f32; 3]>,
    /// World-space, cosine-convolved, basis-weighted irradiance polynomial.
    /// RGB terms: 1, y, z, x, xy, yz, 3zz-1, xz, xx-yy. Overrides flat ambient.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub diffuse_sh: Option<[[f32; 3]; 9]>,
    /// Scene multiplier for diffuse irradiance carried by baked vertex colours.
    #[serde(default = "one")]
    pub baked_vertex_scale: f32,
    /// Optional host directional radiance for materials that explicitly read a
    /// separate light database. It is not another lamp and does not affect
    /// ambient, fog, shadows, particles or ordinary PBR sunlight.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub material_directional_radiance: Option<[f32;3]>,
    /// Linear rim and scatter tints (RGB) plus signed in/out cosines for authored
    /// snow materials. Not irradiance or an adjustment to the whole scene.
    #[serde(default,skip_serializing_if="Option::is_none")]
    pub snow_sheen: Option<SnowSheen>,
    /// Linear multiplier for authored vertex colours, independent from irradiance.
    #[serde(default,skip_serializing_if="Option::is_none")]
    pub particle_tint: Option<[f32;3]>,
    /// Scene ambient RGB times the particle vertex tint for explicitly ambient-lit effects only.
    #[serde(default,skip_serializing_if="Option::is_none")]
    pub particle_ambient_tint: Option<[f32;3]>,
    /// Forward-lit particle inputs, independent of sky/post fog and of a
    /// visibility term already multiplied into the generic particle tint.
    #[serde(default,skip_serializing_if="Option::is_none")]
    pub particle_field_lighting: Option<ParticleFieldLighting>,
    /// Radial distances separating authored world particle layers, never guessed on missing data.
    #[serde(default,skip_serializing_if="Option::is_none")]
    pub particle_layer_distances:Option<[f32;2]>,
    /// Opt-in fog + reduced world particle layer. None keeps the forward route.
    #[serde(default,skip_serializing_if="Option::is_none")]
    pub reduced_particle_edge:Option<f32>,
    /// Authored screen resolve bank. Never apply together with per-surface fog.
    #[serde(default,skip_serializing_if="Option::is_none")]
    pub post_fog_layers:Option<PostFogLayers>,
    /// The original opaque HDR screen fog pass, without reduced particles.
    #[serde(default,skip_serializing_if="std::ops::Not::not")]
    pub native_scene_fog:bool,
    /// Bloom mix strength (0 disables).
    #[serde(default = "bloom")]
    pub bloom: f32,
    /// Screen-space ambient occlusion strength (0 disables).
    #[serde(default = "ao")]
    pub ambient_occlusion: f32,
    /// Temporal anti-aliasing (jittered projection + reprojection).
    #[serde(default = "yes")]
    pub temporal_aa: bool,
    /// Post-tonemap SMAA 1x on the world only. 0 low, 1 medium, 2 high.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub smaa: Option<u8>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub raster_quality: Option<RasterQuality>,
    /// Maximum distance covered by the cascaded sun shadows.
    #[serde(default = "shadow_distance")]
    pub shadow_distance: f32,
    /// Exponential height fog (ADR 0019).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fog: Option<Fog>,
    /// Eye adaptation (ADR 0019); `null` keeps a fixed exposure.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auto_exposure: Option<AutoExposure>,
    /// Screen-space reflections (ADR 0023).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reflections: Option<ScreenSpaceReflections>,
    /// Per-pixel ray-traced diffuse GI; requires the hardware rendering path.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ray_traced_gi: Option<RayTracedGi>,
    /// Cluster-LOD virtualized geometry (ADR 0026).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub geometry_lod: Option<GeometryLod>,
    /// Virtual shadow maps for the sun, replacing cascades (ADR 0027).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub virtual_shadows: Option<VirtualShadows>,
    /// Colour adjustments before tonemapping; `null` is neutral.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub grading: Option<ColorGrading>,
    /// Curve of the `filmic` tonemap; `null` keeps the published one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub filmic_curve: Option<FilmicCurve>,
}
fn ao() -> f32 {
    1.
}
fn shadow_distance() -> f32 {
    60.
}
fn bloom() -> f32 {
    0.04
}
/// Client-owned data texture in top-down order (green increases upward).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ColorLut {
    pub texture: String,
    pub contribution: f32,
}

/// Additive HDR bloom with an absolute linear threshold and knee width.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Glow {
    pub threshold: f32,
    pub knee: f32,
    pub clamp: f32,
    pub gain: [f32; 3],
    /// Share of the wider blur mixed into each level on the way up, 0 to 1.
    /// Without it the levels add up.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scatter: Option<f32>,
}

/// Source contract of the original ordinary title's HDR RGB halo.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NdTitleGlow {
    /// Native area bright-pass/halo bank indexed in the original job order.
    pub bank: [f32; 9],
    /// Center tap followed by positive radii; mirrored about the center.
    pub kernel: [f32; 9],
}
impl NdTitleGlow {
    pub fn valid(self) -> bool {
        self.bank.iter().all(|x| x.is_finite() && x.abs() <= 1000.)
            && self.bank[5] > 0. && self.bank[8] > 0.
            && self.kernel.iter().all(|x| (0.0..=1.0).contains(x))
            && (self.kernel[0] + 2. * self.kernel[1..].iter().sum::<f32>() - 1.).abs() < 1e-4
    }
}

/// Parametric falloff centered in normalized screen coordinates.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Vignette {
    pub center: [f32; 2],
    pub color: [f32; 3],
    pub scale: f32,
    pub exponent: f32,
    pub power: f32,
    pub circular: bool,
}

impl Default for Environment {
    fn default() -> Self {
        Self {
            projected_normals: None,
            screen_surface_lighting:false,
            depth_of_field: None,
            thin_lens: None,
            drawable_uv_mask: None,
            planar_reflection: None,
            native_sun_atlas: None,
            hdr: None,
            intensity: 1.,
            rotation_degrees: 0.,
            exposure: 0.,
            tonemap: Tonemap::default(),
            output_transfer: OutputTransfer::default(),
            show_sky: true,
            sun: Some(Sun::default()),
            toon_light: None,
            toon_light_camera: false,
            ambient: None,
            diffuse_sh: None,
            baked_vertex_scale: 1.,
            material_directional_radiance: None,
            snow_sheen: None,
            particle_ambient_tint: None, particle_field_lighting:None, particle_tint:None, particle_layer_distances:None, reduced_particle_edge:None, post_fog_layers:None, native_scene_fog:false,
            color_lut: None,
            glow: None,
            nd_title_glow: None,
            nd_title_sdr_camera: None,
            vignette: None,
            bloom: bloom(),
            ambient_occlusion: ao(),
            temporal_aa: true,
            smaa: None,
            raster_quality: None,
            shadow_distance: shadow_distance(),
            fog: None,
            auto_exposure: None,
            reflections: None,
            ray_traced_gi: None,
            geometry_lod: None,
            virtual_shadows: None,
            grading: None,
            filmic_curve: None,
        }
    }
}
impl Environment {
    pub fn validate(&self) -> Result<()> {
        ensure!(self.native_sun_atlas.as_ref().is_none_or(|p| p.valid()), "invalid native sun atlas packet");
        ensure!(self.smaa.is_none_or(|q| q <= 2 && !self.temporal_aa), "invalid or conflicting SMAA quality");
        ensure!(self.drawable_uv_mask.as_ref().is_none_or(|p|p.len()==1024),"invalid drawable UV mask");
        if let Some(p) = &self.projected_normals { p.validate()?; }
        if let Some([focus, coefficient, limit]) = self.thin_lens {
            ensure!(self.depth_of_field.is_none() && focus.is_finite() && focus > 0.
                && coefficient.is_finite() && coefficient > 0. && limit > 0. && limit <= 18.,
                "invalid or conflicting thin-lens parameters");
        }
        if let Some(d) = &self.depth_of_field {
            ensure!(d.distances.iter().all(|v|v.is_finite()) && d.strengths.iter().chain(&d.kernel).all(|v|v.is_finite() && *v>=0.), "invalid depth-of-field curve");
        }
        if let Some(quality) = self.raster_quality {
            ensure!(
                matches!(quality.samples, 1 | 2 | 4 | 8)
                    && matches!(quality.shadow_map_size, 512 | 1024 | 2048 | 4096)
                    && (1..=16).contains(&quality.anisotropy),
                "invalid raster quality"
            );
        }
        ensure!(self.diffuse_sh.is_none_or(|sh| sh.iter().flatten().all(|x| x.is_finite() && x.abs()<=65504.)), "invalid diffuse spherical harmonics");
        if let Some(lut) = &self.color_lut {
            crysirror_core::path::VfsPath::new(crysirror_core::path::Mount::Asset, &lut.texture)?;
            ensure!((0.0..=1.).contains(&lut.contribution), "invalid LUT contribution");
        }
        if let Some(title) = self.nd_title_glow {
            ensure!(self.glow.is_none() && title.valid(), "invalid or conflicting retail title glow");
        }
        if let Some(b) = self.glow {
            ensure!([b.threshold, b.knee, b.clamp].iter().chain(&b.gain)
                .all(|x| (0.0..=65504.0).contains(x))
                && b.scatter.is_none_or(|s| (0.0..=1.).contains(&s)), "invalid glow");
        }
        if let Some(v) = self.vignette {
            ensure!(v.center.iter().all(|x| x.is_finite())
                && v.color.iter().all(|x| (0.0..=65504.0).contains(x))
                && (0.0..=100.0).contains(&v.scale) && (0.001..=32.0).contains(&v.exponent)
                && (0.001..=32.0).contains(&v.power), "invalid vignette");
        }
        if let Some(g) = &self.grading {
            let r = |x: f32, a: f32, b: f32| x.is_finite() && (a..=b).contains(&x);
            ensure!(g.color_filter.iter().all(|c| r(*c, 0., 16.)) && g.color_offset.iter().all(|c| c.is_finite()) && r(g.pre_filter_desaturation,0.,1.) && r(g.contrast, 0., 4.) && r(g.saturation, 0., 4.), "colour grading range");
        }
        ensure!(
            self.toon_light.as_ref().is_none_or(|l| l.direction.iter().chain(&l.color).all(|x| x.is_finite())
                && l.direction.iter().any(|x| *x != 0.)
                && l.intensity.is_finite()
                && (0.0..=1000.).contains(&l.intensity)),
            "toon light range"
        );
        ensure!(
            self.ambient.is_none_or(|a| a.iter().all(|x| x.is_finite() && (0.0..=65504.).contains(x))),
            "environment ambient range"
        );
        if let Some(h) = &self.hdr {
            ensure!(
                !h.is_empty() && !h.starts_with('/') && !h.contains("..") && !h.contains('\\'),
                "invalid environment asset path"
            );
        }
        ensure!(
            self.intensity.is_finite()
                && (0.0..=1000.).contains(&self.intensity)
                && (0.0..=1000.).contains(&self.baked_vertex_scale)
                && self.particle_tint.is_none_or(|v|v.iter().all(|x|x.is_finite() && *x>=0.))
                && self.particle_field_lighting.is_none_or(|v|v.finite())
                && self.post_fog_layers.is_none_or(|v|v.finite())
                && (!self.native_scene_fog || self.post_fog_layers.is_some() && self.fog.is_none())
                && self.particle_ambient_tint.is_none_or(|v|v.iter().all(|x|x.is_finite() && *x>=0.))
                && self.snow_sheen.is_none_or(|s|s.rim.iter().chain(&s.scatter).all(|v|v.is_finite() && *v>=0.) && s.cosines.iter().all(|v|v.is_finite()))
                && self.material_directional_radiance.is_none_or(|v|v.iter().all(|c| c.is_finite() && *c>=0.))
                && self.exposure.is_finite()
                && (-20.0..=20.).contains(&self.exposure)
                && self.rotation_degrees.is_finite()
                && (0.0..=1.).contains(&self.bloom)
                && (0.0..=4.).contains(&self.ambient_occlusion)
                && self.shadow_distance.is_finite()
                && (0.1..=100_000.).contains(&self.shadow_distance),
            "invalid environment parameters"
        );
        if let Some(f) = &self.fog {
            f.validate()?;
        }
        if let Some(a) = &self.auto_exposure {
            a.validate()?;
        }
        if let Some(g) = &self.ray_traced_gi {
            g.validate()?;
        }
        ensure!(self.planar_reflection.is_none_or(|p|p.iter().all(|v|v.is_finite()) && p[..3].iter().map(|x|x*x).sum::<f32>()>1e-10),"invalid reflection plane");
        if let Some(r) = &self.reflections {
            r.validate()?;
        }
        if let Some(g) = &self.geometry_lod {
            g.validate()?;
        }
        if let Some(v) = &self.virtual_shadows {
            v.validate()?;
        }
        if let Some(s) = &self.sun {
            ensure!(
                finite(&s.direction)
                    && Vec3::from_array(s.direction).length() > 1e-4
                    && finite(&s.color)
                    && s.color.iter().all(|c| *c >= 0.)
                    && s.intensity.is_finite()
                    && (0.0..=100_000.).contains(&s.intensity)
                    && (0.0..=10.).contains(&s.angular_diameter_degrees)
                    && (0.0..=1.).contains(&s.shadow_strength),
                "invalid sun"
            );
        }
        Ok(())
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct View {
    #[serde(default)]
    pub camera: Option<Camera>,
    /// (owning client, environment). Its presence selects the PBR renderer.
    #[serde(default)]
    pub environment: Option<(u32, Environment)>,
}
impl View {
    pub fn validate(&self) -> Result<()> {
        if let Some(c) = &self.camera {
            Scene3d {
                camera: c.clone(),
                meshes: vec![],
            }
            .validate()?;
        }
        if let Some((_, e)) = &self.environment {
            e.validate()?;
        }
        Ok(())
    }
}

/// One drawable for the PBR path, with its world matrix (column-major).
#[derive(Clone, Debug, PartialEq)]
pub enum PbrDrawable {
    /// A program draw (client shader programs over a package asset).
    Program {
        client: u32,
        spec: crate::program::ProgramSpec,
    },
    /// glTF mesh by client-scoped asset path.
    Model {
        client: u32,
        asset: String,
        mesh: u32,
    },
    /// Heightfield terrain (mesh and color map derived by the renderer).
    Terrain {
        client: u32,
        spec: crate::terrain::TerrainSpec,
    },
    /// Whole glTF scene with optional skeletal animation layers.
    Scene {
        client: u32,
        asset: String,
        animation: Vec<crate::components::AnimationLayer>,
        /// Non-zero morph target weights by target name.
        morphs: Vec<(String, f32)>,
        /// Coverage for all draws of this model.
        dither: f32,
        /// Instance opacity (`AnimationState::opacity`).
        opacity: Option<f32>,
        /// Instance tone mapping (`AnimationState::tone_mapped`).
        tone_mapped: Option<bool>,
        /// Node names whose subtrees are not drawn.
        hidden: Vec<String>,
        /// UV0 offsets of named nodes' meshes.
        uv_offsets: Vec<(String, [f32; 2])>,
        /// Toon blend-texture weights of named nodes' meshes.
        base_blend: Vec<(String, f32)>,
        /// Liquid levels of named nodes' meshes.
        liquid_levels: Vec<(String, [f32; 4])>,
        /// Instance key whose local pose is copied onto same-named nodes.
        follow: Option<u64>,
        /// Leader node the root nodes ride on (`AnimationState::attach`).
        attach: Option<String>,
        /// Procedural local poses by node name, applied last.
        nodes: Vec<(String, crate::components::NodePose)>,
    },
    /// Unlit line segments (`Geometry::Lines`), local positions.
    Lines {
        positions: Vec<[f32; 3]>,
        colors: Vec<[f32; 4]>,
        overlay: bool,
    },
    /// Untextured triangles (cubes, legacy meshes) with a base color.
    Triangles {
        vertices: Vec<[f32; 3]>,
        indices: Vec<u32>,
        color: [u8; 4],
    },
}
#[derive(Clone, Debug, PartialEq)]
pub struct PbrInstance {
    pub diffuse_probe: Option<Box<[[f32; 3]; 9]>>,
    pub material: Option<(u32, crate::material::MaterialSpec)>,
    /// Stable identity across frames (client << 32 | entity id; static
    /// project meshes use the high bit), used for motion vectors.
    pub key: u64,
    pub drawable: PbrDrawable,
    pub matrix: [[f32; 4]; 4],
    pub shadow_casting: crate::components::ShadowCasting,
}
#[derive(Clone, Debug, PartialEq)]
pub struct ParticleEmitter {
    pub key: u64,
    pub matrix: [[f32; 4]; 4],
    pub spec: crate::components::EmitterSpec,
}
/// A local light resolved to world space for the renderer.
#[derive(Clone, Debug, PartialEq)]
pub struct PbrLight {
    pub key: u64,
    pub position: [f32; 3],
    /// Unit emission axis (spot/rect), world space.
    pub direction: [f32; 3],
    /// Rect light half-extent axes (world space, scaled), zero otherwise.
    pub right: [f32; 3],
    pub up: [f32; 3],
    /// Linear color × candela.
    pub intensity: [f32; 3],
    pub range: f32,
    pub shape: crate::components::LightShape,
    pub falloff: crate::components::Falloff,
    pub shadows: bool,
    /// Emitter sphere radius for ray-traced penumbrae (0: hard).
    pub source_radius: f32,
}
#[derive(Clone, Debug, PartialEq)]
pub struct PbrScene {
    /// Immutable engine simulation product. No device or renderer-owned state.
    pub vfx: Option<std::sync::Arc<crysirror_vfx::FrameSnapshot>>,
    /// Derived VFX lifetime epoch; changed on runtime restore/replacement.
    pub vfx_epoch: u64,
    /// GPU simulations continue while hidden; this set controls drawing only.
    pub vfx_visible: Option<std::sync::Arc<std::collections::BTreeSet<u64>>>,
    /// World simulation time (seconds) for visual simulations.
    pub time: f32,
    pub emitters: Vec<ParticleEmitter>,
    pub camera: Camera,
    pub environment: Environment,
    pub environment_client: u32,
    pub instances: Vec<PbrInstance>,
    pub lights: Vec<PbrLight>,
    pub probes: Vec<PbrProbe>,
    pub volumes: Vec<PbrVolume>,
    /// Data program draws share, by client and block.
    pub program_blocks: std::collections::BTreeMap<(u32, u32), std::sync::Arc<Vec<u32>>>,
}
/// Irradiance volume in world space (ADR 0028).
#[derive(Clone, Debug, PartialEq)]
pub struct PbrVolume {
    pub key: u64,
    pub center: [f32; 3],
    pub spec: crate::components::IrradianceVolumeSpec,
}
/// Reflection capture at a world position with an axis-aligned box (ADR 0024).
#[derive(Clone, Debug, PartialEq)]
pub struct PbrProbe {
    pub key: u64,
    pub position: [f32; 3],
    pub extent: [f32; 3],
    pub intensity: f32,
    pub blend_distance: f32,
    pub revision: u32,
    /// (owning client, equirect .hdr asset) of an authored probe.
    pub source: Option<(u32, String)>,
    pub parallax: bool,
}

impl World {
    /// PBR extraction; `None` when no environment selects the PBR renderer.
    /// The project's static `Scene3d` meshes are included as untextured
    /// drawables so legacy content stays visible under PBR lighting.
    pub fn pbr_scene(&self, base: Option<&Scene3d>) -> Result<Option<PbrScene>> {
        self.validate()?;
        let selected = self.view.environment.clone().or_else(|| {
            self.client_ids()
                .find(|client| {
                    self.entities(crysirror_core::state::ClientId(*client))
                        .into_iter()
                        .any(|(_, _, spec)| {
                            spec.material.is_some()
                                || spec.vfx.is_some()
                                || spec.particles.is_some()
                        })
                })
                .map(|client| (client, Environment::default()))
        });
        let Some((env_client, environment)) = selected else {
            return Ok(None);
        };
        let camera = self
            .view
            .camera
            .clone()
            .or_else(|| base.map(|b| b.camera.clone()))
            .unwrap_or_else(crate::world::default_camera);
        let mut instances = Vec::new();
        let mut emitters = Vec::new();
        let mut lights = Vec::new();
        let mut probes = Vec::new();
        let mut volumes = Vec::new();
        if let Some(base) = base {
            for (mi, m) in base.meshes.iter().enumerate() {
                let (vertices, indices) = geometry_data(&m.geometry);
                let t = crate::world::Transform {
                    translation: m.translation,
                    rotation_degrees: m.rotation_degrees,
                    scale: m.scale,
                };
                instances.push(PbrInstance {
                    diffuse_probe: None,
                    material: None,
                    key: (1u64 << 63) | mi as u64,
                    drawable: PbrDrawable::Triangles {
                        vertices,
                        indices,
                        color: m.color,
                    },
                    matrix: t.matrix().to_cols_array_2d(),
                    shadow_casting: Default::default(),
                });
            }
        }
        for client in self.client_ids().collect::<Vec<_>>() {
            for (id, generation, spec) in self.entities(crysirror_core::state::ClientId(client)) {
                if !self.effective_visible(client, id) {
                    continue;
                }
                if let Some(p) = spec.particles.as_ref() {
                    let matrix = self
                        .global_matrix(EntityHandle {
                            client,
                            id,
                            generation,
                        })?
                        .to_cols_array_2d();
                    emitters.push(ParticleEmitter {
                        key: (u64::from(client) << 32) | u64::from(id),
                        matrix,
                        spec: p.clone(),
                    });
                }
                if let Some(v) = &spec.irradiance_volume {
                    let m = self.global_matrix(EntityHandle {
                        client,
                        id,
                        generation,
                    })?;
                    volumes.push(PbrVolume {
                        key: (u64::from(client) << 32) | u64::from(id),
                        center: m.transform_point3(Vec3::ZERO).to_array(),
                        spec: v.clone(),
                    });
                }
                if let Some(p) = &spec.reflection_probe {
                    let m = self.global_matrix(EntityHandle {
                        client,
                        id,
                        generation,
                    })?;
                    probes.push(PbrProbe {
                        key: (u64::from(client) << 32) | u64::from(id),
                        position: m.transform_point3(Vec3::ZERO).to_array(),
                        extent: p.extent,
                        intensity: p.intensity,
                        blend_distance: p.blend_distance,
                        revision: p.revision,
                        source: p.source.clone().map(|s| (client, s)),
                        parallax: p.parallax,
                    });
                }
                if let Some(l) = spec
                    .light
                    .as_ref()
                    .filter(|l| l.enabled && l.intensity > 0.)
                {
                    let m = self.global_matrix(EntityHandle {
                        client,
                        id,
                        generation,
                    })?;
                    let axis = |v: Vec3| m.transform_vector3(v);
                    let half = match l.shape {
                        crate::components::LightShape::Rect { size } => {
                            [size[0] * 0.5, size[1] * 0.5]
                        }
                        _ => [0.; 2],
                    };
                    let direction = axis(-Vec3::Z).normalize_or(-Vec3::Y);
                    let cd = l.candela();
                    lights.push(PbrLight {
                        key: (u64::from(client) << 32) | u64::from(id),
                        position: m.transform_point3(Vec3::ZERO).to_array(),
                        direction: direction.to_array(),
                        right: (axis(Vec3::X).normalize_or_zero() * half[0]).to_array(),
                        up: (axis(Vec3::Y).normalize_or_zero() * half[1]).to_array(),
                        intensity: l.color.map(|c| c * cd),
                        range: l.range,
                        shape: l.shape,
                        falloff: l.falloff,
                        shadows: l.shadows,
                        source_radius: l.source_radius * m.transform_vector3(Vec3::X).length(),
                    });
                }
                let Some(geometry) = &spec.geometry else {
                    continue;
                };
                let matrix = self
                    .global_matrix(EntityHandle {
                        client,
                        id,
                        generation,
                    })?
                    .to_cols_array_2d();
                let drawable = match geometry {
                    Geometry::Model { asset, mesh } => PbrDrawable::Model {
                        client,
                        asset: asset.clone(),
                        mesh: *mesh,
                    },
                    Geometry::Terrain(t) => PbrDrawable::Terrain {
                        client,
                        spec: t.clone(),
                    },
                    Geometry::Scene { asset } => PbrDrawable::Scene {
                        client,
                        asset: asset.clone(),
                        animation: spec
                            .animation
                            .as_ref()
                            .map(|a| a.layers.clone())
                            .unwrap_or_default(),
                        morphs: spec
                            .animation
                            .iter()
                            .flat_map(|a| &a.morphs)
                            .filter(|(_, w)| **w != 0.)
                            .map(|(n, w)| (n.clone(), *w))
                            .collect(),
                        dither: spec.animation.as_ref().and_then(|a| a.dither).unwrap_or(1.),
                        opacity: spec.animation.as_ref().and_then(|a| a.opacity),
                        tone_mapped: spec.animation.as_ref().and_then(|a| a.tone_mapped),
                        hidden: spec.animation.iter().flat_map(|a| a.hidden.iter().cloned()).collect(),
                        uv_offsets: spec.animation.iter().flat_map(|a| a.uv_offsets.iter().map(|(n, o)| (n.clone(), *o))).collect(),
                        base_blend: spec.animation.iter().flat_map(|a| a.base_blend.iter().map(|(n, w)| (n.clone(), *w))).collect(),
                        liquid_levels: spec.animation.iter().flat_map(|a| a.liquid_levels.iter().map(|(n, l)| (n.clone(), *l))).collect(),
                        follow: spec
                            .animation
                            .as_ref()
                            .and_then(|a| a.follow)
                            .filter(|leader| *leader != id)
                            .map(|leader| (u64::from(client) << 32) | u64::from(leader)),
                        attach: spec.animation.as_ref().and_then(|a| a.attach.clone()),
                        nodes: spec
                            .animation
                            .iter()
                            .flat_map(|a| &a.nodes)
                            .map(|(n, p)| (n.clone(), *p))
                            .collect(),
                    },
                    Geometry::Program(p) => PbrDrawable::Program { client, spec: p.clone() },
                    Geometry::Lines { positions, colors, overlay } => PbrDrawable::Lines {
                        positions: positions.clone(),
                        colors: colors.clone(),
                        overlay: *overlay,
                    },
                    g => {
                        let (vertices, indices) = geometry_data(g);
                        PbrDrawable::Triangles {
                            vertices,
                            indices,
                            color: spec.color,
                        }
                    }
                };
                // Instance opacity over a material override fades the
                // override itself.
                let mut drawable = drawable;
                let mut material = spec.material.clone();
                if let (Some(m), PbrDrawable::Scene { opacity, tone_mapped, .. }) = (&mut material, &mut drawable) {
                    if let Some(o) = opacity.take() {
                        *m = m.faded(o);
                    }
                    if let Some(t) = tone_mapped.take() {
                        m.tone_mapped = t;
                    }
                }
                instances.push(PbrInstance {
                    diffuse_probe: spec.diffuse_probe.clone(),
                    material: material.map(|m| (client, m)),
                    key: (u64::from(client) << 32) | u64::from(id),
                    drawable,
                    matrix,
                    shadow_casting: spec.shadow_casting,
                });
            }
        }
        Ok(Some(PbrScene {
            vfx: None,
            vfx_epoch: 0,
            vfx_visible: None,
            time: self.elapsed_ms as f32 / 1000.,
            emitters,
            camera,
            environment,
            environment_client: env_client,
            instances,
            lights,
            probes,
            volumes,
            program_blocks: self.program_blocks(),
        }))
    }
}

#[cfg(test)]
mod ray_lighting_tests {
    use super::*;
    #[test]
    fn native_ray_budgets_are_defaulted_and_bounded() {
        let g: RayTracedGi = serde_json::from_str("{}").unwrap();
        assert_eq!(g.samples, 8);
        g.validate().unwrap();
        for samples in [0, 65, u32::MAX] {
            assert!(
                RayTracedGi {
                    samples,
                    ..g.clone()
                }
                .validate()
                .is_err()
            );
        }
        let mut reflections: ScreenSpaceReflections = serde_json::from_str("{}").unwrap();
        assert_eq!(reflections.ray_samples, 16);
        reflections.ray_samples = 0;
        assert!(reflections.validate().is_err());
        assert!(
            RayTracedGi {
                max_distance: f32::NAN,
                ..g
            }
            .validate()
            .is_err()
        );
    }
}
