// SPDX-License-Identifier: MPL-2.0
//! Retained layers, parent transforms, clips and painter ordering. Derived from
//! siglus_rs layer.rs storage/ordering and render_math.rs projection semantics.
mod checkpoint;
mod colored_text;
mod glyph_fade;
pub use glyph_fade::GlyphFade;
mod crossfade;
mod depth_order;
use depth_order::DepthOrders;
pub use depth_order::{DepthOrderKey, DepthOrderStep, compare_primitives};
pub mod crop;
pub mod filters;
pub mod render_target;
mod crossfade_effect;
mod external_motion;
mod image_dependencies;
pub mod motion;
pub mod pose_copies;
pub mod queued;
pub mod ordered_state;
mod snapshot_opacity;
mod viewport_clip;
use crate::projection;
use anyhow::{Context, Result, bail, ensure};
pub use crossfade::{CompositeFrame, RuleWipe, SubtreeCrossfade};
pub use crossfade_effect::{GlitchFrame, GlitchParams, GlitchTransition, LayerBlend, MAX_TRANSITION_BLUR_RADIUS, ScanlineFrame, ScanlineProgram, ScrollEdge, ScrollInput, SubtreeTransitionEffect};
use crysirror_core::{
    path::{Mount, VfsPath},
    state::ClientId,
};
pub use external_motion::{ExternalMotionPose, ExternalMotionStamp, ExternalMotionStatus};
use glam::{Mat3, Vec2, Vec3};
use motion::MotionTracks;
pub use motion::{MotionProperty, MotionStatus, MotionTrackSpec, MotionTrackStatus};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
};
fn one() -> f32 {
    1.
}
fn up() -> [f32; 3] {
    [0., 1., 0.]
}
fn eye() -> [f32; 3] {
    [0., 0., -1000.]
}
fn fov() -> f32 {
    45.
}
fn yes() -> bool {
    true
}
fn white() -> [u8; 4] {
    [255; 4]
}
fn unit_rgb() -> [f32; 3] { [1.; 3] }
/// Additive pose channels in logical pixels, scale units and radians. They
/// compose before pivot/anchor construction, including collapsed base scales.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct PoseOffset {
    pub translation: [f32;3],
    pub scale: [f32;3],
    pub rotation: [f32;3],
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct SpriteTransform {
    /// Procedural deltas applied to the current base pose before matrix
    /// construction. Base motion tracks retain independent clocks/endpoints.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pose_offset: Option<PoseOffset>,
    ///Optional column-major affine4x4, applied after local scale/YPR rotation
    ///and before the rectangle/pivot anchor. This preserves shear and arbitrary
    ///producer matrices without guessing Euler angles. No perspective row.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub local_matrix: Option<[f32; 16]>,
    pub z: f32,
    pub scale_x: f32,
    pub scale_y: f32,
    pub scale_z: f32,
    pub rotate: f32,
    pub rotate_x: f32,
    pub rotate_y: f32,
    pub pivot_x: f32,
    pub pivot_y: f32,
    pub pivot_z: f32,
    pub object_anchor: bool,
    pub texture_center_x: f32,
    pub texture_center_y: f32,
    /// A canvas-centred perspective profile, independent of look-at cameras.
    #[serde(default,skip_serializing_if="Option::is_none")]
    pub canvas_projection:Option<projection::CanvasLens>,
    pub camera_enabled: bool,
    pub camera_eye: [f32; 3],
    pub camera_target: [f32; 3],
    pub camera_up: [f32; 3],
    pub camera_view_angle_deg: f32,
    /// If false, ancestors transform this node's anchor position but their
    /// linear basis does not rotate, scale or shear its own geometry:
    /// `world_point = parent(anchor) + own_point - anchor`.
    /// Local scale/rotation/pivot and inherited opacity/clipping still apply.
    #[serde(default = "yes")]
    pub inherit_parent_basis: bool,
    /// Optional geometric secondary order for this payload, never inherited.
    #[serde(default,skip_serializing_if="Option::is_none")]
    pub geometry_order:Option<projection::GeometryOrder>,
    pub billboard: bool,
    pub culling: bool,
}
impl Default for SpriteTransform {
    fn default() -> Self {
        Self {
            pose_offset: None,
            local_matrix: None,
            z: 0.,
            scale_x: one(),
            scale_y: one(),
            scale_z: one(),
            rotate: 0.,
            rotate_x: 0.,
            rotate_y: 0.,
            pivot_x: 0.,
            pivot_y: 0.,
            pivot_z: 0.,
            object_anchor: false,
            texture_center_x: 0.,
            texture_center_y: 0.,
            canvas_projection:None,
            camera_enabled: false,
            camera_eye: eye(),
            camera_target: [0.; 3],
            camera_up: up(),
            camera_view_angle_deg: fov(),
            inherit_parent_basis: true,
            geometry_order:None,
            billboard: false,
            culling: false,
        }
    }
}
impl SpriteTransform {
    pub fn resolved(&self) -> (Self, [f32; 2]) {
        let mut value=self.clone();
        let Some(offset)=value.pose_offset.take() else { return (value,[0.;2]); };
        value.z+=offset.translation[2];
        value.scale_x+=offset.scale[0];
        value.scale_y+=offset.scale[1];
        value.scale_z+=offset.scale[2];
        value.rotate_x+=offset.rotation[0];
        value.rotate_y+=offset.rotation[1];
        value.rotate+=offset.rotation[2];
        (value,[offset.translation[0],offset.translation[1]])
    }
    /// Whether the optional matrix and pose offset permit flat 2D composition.
    /// Retained layers can also inherit full affine 3D transforms.
    pub fn matrix_is_2d(&self) -> bool {
        self.pose_offset.as_ref().is_none_or(|o|o.translation[2]==0. && o.rotation[0]==0. && o.rotation[1]==0. && o.scale[2]==0.) && self.local_matrix
            .is_none_or(|m| m[2] == 0. && m[6] == 0. && m[8] == 0. && m[9] == 0. && m[14] == 0.)
    }
    /// A zero X/Y scale empties the subtree only for a flat 2D basis. With
    /// an X/Y rotation (or a 3D local matrix) the zeroed local axis becomes
    /// depth while local Z remains visible: QLIE titles flatten a curved
    /// model with scale_y=0 under rotate_x=-90 to obtain a screen-facing sheet.
    pub fn collapsed(&self)->bool {
        let (offset,rotation)=self.pose_offset.as_ref().map_or(([0.;3],[0.;3]),|o|(o.scale,o.rotation));
        let flat=self.rotate_x+rotation[0]==0.&&self.rotate_y+rotation[1]==0.&&self.matrix_is_2d();
        flat&&(self.scale_x+offset[0]==0.||self.scale_y+offset[1]==0.)
    }
    pub fn validate(&self) -> Result<()> {
        if let Some(order)=self.geometry_order {order.validate()?;}
        if let Some(lens)=self.canvas_projection {lens.validate()?;}
        if let Some(offset)=&self.pose_offset {
            ensure!(offset.translation.iter().chain(&offset.scale).chain(&offset.rotation)
                .all(|v|v.is_finite() && v.abs()<=1_000_000.),"invalid procedural pose offset");
            self.resolved().0.validate()?;
        }
        if let Some(matrix) = self.local_matrix {
            ensure!(
                matrix
                    .iter()
                    .all(|v| v.is_finite() && v.abs() <= 1_000_000.),
                "invalid local matrix values"
            );
            ensure!(
                matrix[3] == 0. && matrix[7] == 0. && matrix[11] == 0. && matrix[15] == 1.,
                "local matrix must be affine"
            );
            let determinant = glam::Mat4::from_cols_array(&matrix).determinant();
            ensure!(
                determinant.is_finite() && determinant != 0.,
                "singular local matrix"
            );
            ensure!(
                !self.billboard,
                "billboard with local matrix requires an explicit World transform"
            );
        }
        let values = [
            self.z,
            self.scale_x,
            self.scale_y,
            self.scale_z,
            self.rotate,
            self.rotate_x,
            self.rotate_y,
            self.pivot_x,
            self.pivot_y,
            self.pivot_z,
            self.texture_center_x,
            self.texture_center_y,
            self.camera_view_angle_deg,
        ];
        ensure!(
            values
                .iter()
                .chain(&self.camera_eye)
                .chain(&self.camera_target)
                .chain(&self.camera_up)
                .all(|v| v.is_finite() && v.abs() <= 1_000_000.),
            "invalid sprite transform"
        );
        // Exact zero scale is a retained collapsed pose. Extraction omits its
        // surface/subtree until a later sample expands it; never replace zero
        // with epsilon or feed a singular quad into coverage/hit inversion.

        if self.camera_enabled {
            let d = Vec3::from_array(self.camera_target) - Vec3::from_array(self.camera_eye);
            ensure!(
                d.cross(Vec3::from_array(self.camera_up)).length_squared() > 1e-12
                    && (1.0..179.).contains(&self.camera_view_angle_deg),
                "invalid sprite camera"
            );
        }
        Ok(())
    }
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Blend {
    /// Source-over alpha blending.
    #[default]
    Normal,
    /// Additive.
    Add,
    /// Subtractive.
    Subtract,
    /// Multiply.
    Multiply,
    /// Screen.
    Screen,
    /// Source-atop: drawn only where the destination has alpha, which it
    /// keeps (KiriKiri holdAlpha draws). Meaningful in isolated canvas
    /// snapshots, where the destination is the surface's own content.
    Atop,
    /// Photoshop multiply keeping the destination alpha (KiriKiri
    /// omPsMultiplicative with holdAlpha): D·(1 - a + a·S).
    AtopMultiply,
    /// Photoshop screen keeping the destination alpha (omPsScreen with
    /// holdAlpha): D·(1 - a·S) + a·S·Da.
    AtopScreen,
    /// Replace the colour and keep the destination alpha (KiriKiri copyRect
    /// on dfOpaque with holdAlpha, TVP_BB_COPY_MAIN): straight S·Da.
    AtopCopy,
    /// Fixed-function (ONE, INVSRCALPHA) on straight texels: S + D·(1 - Sa),
    /// every channel including alpha.
    SourceOver,
    /// (ZERO, SRCCOLOR): D·S on every channel, alpha ignored as a weight.
    Modulate,
    /// (INVDESTCOLOR, ZERO): S·(1 - D) on every channel.
    InverseDestination,
    /// (DESTCOLOR, ONE): S·D + D on every channel.
    ModulateAdd,
    /// Keep the destination only under the source alpha: D·Sa, including
    /// alpha. Source RGB is ignored; use inside an isolated Canvas for masks.
    DestinationIn,
    /// Remove the destination under the source alpha: D·(1 - Sa), including
    /// alpha. Source RGB is ignored (erasing shapes inside an isolated target).
    DestinationOut,
    /// Replace the colour and keep the larger alpha: colour (ONE, ZERO) ADD,
    /// alpha (ONE, ONE) MAX on straight texels (Effekseer's Opacity blend on
    /// WebGL). Pair with `LayerFilter::alpha_test` for its discarded texels.
    Opaque,
    /// Destination-reading stored-byte blend. Uses shared integer colour
    /// kernels in gamma-encoded RGB and /128 RGB tint quantization. The mode
    /// defines coverage and output alpha: legacy modes retain destination
    /// alpha; Scalar256 writes its effective source coverage. AlphaOver255
    /// uses normalized tint and accumulates source-over alpha. The flags may
    /// explicitly normalize an opaque source or an XRGB output target.
    StoredByte {
        mode: crysirror_image::rgb_lut::ConstantByteBlend,
        #[serde(default)]
        force_source_opaque: bool,
        #[serde(default)]
        force_output_opaque: bool,
    },
}
// Zero coverage does not imply an identity operation for destination-reading
// alpha policies. Keep this check shared by extraction and canvas pruning.
fn blend_writes_at_zero_opacity(blend: Blend) -> bool {
    matches!(blend, Blend::StoredByte {
        mode: crysirror_image::rgb_lut::ConstantByteBlend::Scalar256
            | crysirror_image::rgb_lut::ConstantByteBlend::OpaqueScreen255
            | crysirror_image::rgb_lut::ConstantByteBlend::OpaqueMultiply255, ..
    } | Blend::StoredByte { force_output_opaque: true, .. })
}
pub(crate) fn writes_at_zero_opacity(paint: &Paint, blend: Blend) -> bool {
    match paint {
        Paint::ProjectedMesh { frame, .. } => frame.parts.iter()
            .any(|part| blend_writes_at_zero_opacity(part.blend.unwrap_or(blend))),
        Paint::LegacyMesh { spec } => spec.blend_override.map_or_else(
            || spec.model.materials.iter().any(|material| blend_writes_at_zero_opacity(material.blend)), blend_writes_at_zero_opacity),
        _ => blend_writes_at_zero_opacity(blend),
    }
}
/// Per-layer 2D filter stack with the stage order and parameter meaning of
/// the Siglus/tona3 sprite effect (ADR 0021). Color math runs on 8-bit
/// gamma-encoded values like the original: distortion sampling → tint/alpha →
/// tone curve → invert → mono → bright → dark → color rate → add → mask →
/// gray-as-alpha → alpha test.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LayerFilter {
    /// Gamma-space RGB modulation before the effect stack, preserving alpha.
    /// Works for retained snapshots and other paints without image tint slots.
    #[serde(default = "unit_rgb")]
    pub multiply: [f32; 3],
    /// Optional normalized RGB luminance coefficients. None preserves the
    /// established filter profile; adapters may declare a native color model.
    #[serde(default)]
    pub luma_weights: Option<[f32; 3]>,
    /// Multiply filtered RGB by sampled alpha raised to this power (0..4),
    /// independently of the blend mode and without replacing stored alpha.
    #[serde(default)]
    pub rgb_alpha_power: f32,
    /// Sampling effects may preserve source alpha without applying vertex tint
    /// alpha. Parent transform/clip ownership remains unchanged.
    #[serde(default)]
    pub ignore_tint_alpha: bool,
    /// Interpolate gamma-encoded RGB texels before color effects. This matches
    /// raster APIs whose texture sampler does not decode sRGB before filtering.
    #[serde(default)]
    pub encoded_sampling: bool,
    /// Mix toward grayscale (0..1).
    #[serde(default)]
    pub mono: f32,
    /// Mix toward the inverted color (0..1).
    #[serde(default)]
    pub invert: f32,
    /// Mix toward white (0..1).
    #[serde(default)]
    pub bright: f32,
    /// Mix toward black (0..1).
    #[serde(default)]
    pub dark: f32,
    /// Mix toward `color` (0..1).
    #[serde(default)]
    pub color_rate: f32,
    /// Target color of `color_rate` (0..1 per channel).
    #[serde(default)]
    pub color: [f32; 3],
    /// Signed per-channel addition (-1..1).
    #[serde(default)]
    pub add: [f32; 3],
    /// Tone-curve LUT lookup, or `null`.
    #[serde(default)]
    pub tone_curve: Option<ToneCurve>,
    /// Grayscale mask image multiplied into alpha, or `null`.
    #[serde(default)]
    pub mask: Option<LayerMask>,
    /// An independent canvas-space red-channel matte, multiplied into source
    /// alpha after colour effects and continuous rule-image coverage.
    #[serde(default, skip_serializing_if="Option::is_none")]
    pub stencil: Option<LayerStencil>,
    /// Discard pixels whose alpha is below 1/255.
    #[serde(default)]
    pub alpha_test: bool,
    /// Source-sampling distortion, or `null`.
    #[serde(default)]
    pub distortion: Option<Distortion>,
    /// A translated fragment program (`crysirror_shaders::glsl_filter`)
    /// replacing every other stage of this filter.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub program: Option<LayerProgram>,
}
/// A layer fragment program: a WebGL filter fragment shader (translated by
/// `crysirror_shaders::glsl_filter`), its std140 parameter block as 32-bit
/// words, and up to three further image inputs (the second and later
/// samplers).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LayerProgram {
    pub glsl: String,
    #[serde(default)]
    pub params: Vec<u32>,
    #[serde(default)]
    pub images: Vec<String>,
    /// Nearest-neighbour sampling of every input.
    #[serde(default)]
    pub nearest: bool,
}
impl Default for LayerFilter {
    fn default() -> Self {
        Self { multiply: [1.; 3], luma_weights: None, rgb_alpha_power: 0.,
            ignore_tint_alpha: false, encoded_sampling: false, mono: 0.,
            invert: 0., bright: 0., dark: 0., color_rate: 0., color: [0.; 3],
            add: [0.; 3], tone_curve: None, mask: None, stencil:None, alpha_test: false, distortion: None, program: None }
    }
}
#[derive(Clone,Debug,PartialEq,Serialize,Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LayerStencil {
    pub asset:String,
    pub canvas:[u32;2],
    pub origin:[f32;2],
    /// Point-sample byte mattes instead of interpolating them.
    #[serde(default)]
    pub nearest:bool,
    /// Outside the positioned bitmap is uncovered rather than edge-clamped.
    #[serde(default)]
    pub outside_zero:bool,
    /// Independent component coverage, including alpha. The presenter uses
    /// destination attenuation plus contribution passes for supported blends.
    #[serde(default)]
    pub rgba:bool,
}
/// Tone-curve lookup: each channel indexes column `value` of `row` in a
/// LUT image (e.g. 256×N), after mixing `saturation` toward mono.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ToneCurve {
    /// LUT image asset.
    pub asset: String,
    /// LUT row to sample.
    #[serde(default)]
    pub row: f32,
    /// Mix toward mono before the lookup (0..1).
    #[serde(default)]
    pub saturation: f32,
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LayerMask {
    /// Grayscale mask image asset.
    pub asset: String,
    /// Replace alpha with the final gray level (Siglus mask mode 1).
    #[serde(default)]
    pub gray_alpha: bool,
    /// Rgba multiplies all source channels. Selecting one encoded mask byte
    /// replaces source alpha with clamp(trunc(byte*scale+offset),0,255)/255,
    /// applied per texel before linear interpolation.
    #[serde(default)]
    pub channel:MaskChannel,
    #[serde(default)]
    pub offset:f32,
    /// Signed multiplier of the selected encoded byte, before `offset` and
    /// saturation. Negative values implement inverted rule-image wipes.
    #[serde(default = "one_f")]
    pub scale:f32,
    /// Multiply the selected mask byte by each original source alpha byte.
    #[serde(default)]
    pub preserve_source_alpha:bool,
    /// Combine each source texel's stored alpha with the selected mask byte
    /// before sampling. An absent value uses the existing replacement or
    /// multiplication behavior.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub alpha_operation: Option<MaskAlphaOperation>,
    /// Address mask pixels in source-image coordinates; outside pixels keep
    /// their original alpha instead of stretching or clamping the mask.
    #[serde(default)]
    pub source_space:bool,
    /// Continuous coverage computed after interpolating mask bytes. None keeps
    /// the existing per-texel integer mask profile unchanged.
    #[serde(default, skip_serializing_if="Option::is_none")]
    pub coverage: Option<MaskCoverage>,
}
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MaskCoverage {
    pub progress: f32,
    pub feather: f32,
    /// Some selects design-canvas pixels independently of the sprite's UVs.
    /// None stretches the mask over the sprite's own source UV rectangle.
    #[serde(default)]
    pub canvas: Option<[u32; 2]>,
}
#[derive(Clone,Copy,Debug,Default,PartialEq,Eq,Serialize,Deserialize)]
#[serde(rename_all="snake_case")]
pub enum MaskChannel {#[default] Rgba,Red,Green,Blue,Alpha}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MaskAlphaOperation {
    Limit,
    Subtract,
}
/// Source-sampling effects (Siglus wipe modes 1–6), in texture UV space.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Distortion {
    /// Nine clamped taps: one center and eight surrounding samples at ±offset.
    /// Weights are explicit, without implicit normalization or alpha replacement.
    NineTap { offset: [f32; 2], center_weight: f32, neighbor_weight: f32 },
    /// Quantize UV independently per axis: floor(uv*steps+phase)/steps.
    /// Source alpha is preserved, including transparent atlas padding.
    Quantized { steps: [f32; 2], phase: [f32; 2] },
    /// Cells of `cut` UV width; height = cut × `aspect`.
    Mosaic {
        cut: f32,
        #[serde(default = "one_f")]
        aspect: f32,
    },
    /// Sinusoidal row (`vertical: false`) or column offset driven by `progress`.
    Raster {
        #[serde(default)]
        vertical: bool,
        fractions: f32,
        waves: f32,
        power: f32,
        progress: f32,
    },
    /// Radial blur toward `center` (UV), 10 weighted taps.
    RadialBlur {
        center: [f32; 2],
        power: f32,
        coeff: f32,
    },
    /// Rows (or columns when `vertical`) shifted by amplitude·sin(2π(cycles·t + phase)), all in UV.
    Wave {
        #[serde(default)]
        vertical: bool,
        amplitude: f32,
        cycles: f32,
        phase: f32,
    },
    /// Multiply alpha by `fade` where luminance ≤ `threshold` (or ≥ when `invert`).
    ThresholdFade {
        fade: f32,
        threshold: f32,
        #[serde(default)]
        invert: bool,
    },
}
fn one_f() -> f32 {
    1.
}
impl LayerFilter {
    pub fn validate(&self) -> Result<()> {
        let unit = |v: f32| v.is_finite() && (0.0..=1.).contains(&v);
        ensure!(self.multiply.into_iter().all(unit), "invalid filter RGB multiplier");
        ensure!(self.rgb_alpha_power.is_finite()&&(0.0..=4.).contains(&self.rgb_alpha_power),"invalid filter RGB alpha exponent");
        if let Some(weights)=self.luma_weights {
            ensure!(weights.into_iter().all(unit)&&(weights.iter().sum::<f32>()-1.).abs()<0.00001,"invalid filter luminance weights");
        }
        ensure!(
            [
                self.mono,
                self.invert,
                self.bright,
                self.dark,
                self.color_rate
            ]
            .into_iter()
            .all(unit)
                && self.color.into_iter().all(unit)
                && self
                    .add
                    .iter()
                    .all(|v| v.is_finite() && (-1.0..=1.).contains(v)),
            "invalid layer filter color parameters"
        );
        if let Some(t) = &self.tone_curve {
            VfsPath::new(Mount::Asset, &t.asset).map_err(|e| anyhow::anyhow!("{e}"))?;
            ensure!(unit(t.row) && unit(t.saturation), "invalid tone curve");
        }
        if let Some(m) = &self.mask {
            VfsPath::new(Mount::Asset, &m.asset).map_err(|e| anyhow::anyhow!("{e}"))?;
            ensure!(m.offset.is_finite()&&(-65535.0..=65535.0).contains(&m.offset),"invalid mask byte offset");
            ensure!(m.scale.is_finite()&&(-256.0..=256.0).contains(&m.scale),"invalid mask byte scale");
            if m.alpha_operation.is_some() {
                ensure!(m.channel != MaskChannel::Rgba && !m.gray_alpha && !m.preserve_source_alpha
                    && m.coverage.is_none(), "alpha operation requires a single byte mask");
            }
            ensure!(m.channel!=MaskChannel::Rgba||m.scale==1.,"RGBA multiplication has no scalar alpha scale");
            ensure!(m.channel!=MaskChannel::Rgba||m.offset==0.,"RGBA multiplication has no scalar alpha offset");
            ensure!(!m.gray_alpha||m.channel==MaskChannel::Rgba,"mask alpha channel conflicts with gray alpha");
            if let Some(c) = m.coverage {
                ensure!(unit(c.progress) && unit(c.feather),"invalid continuous mask coverage");
                ensure!(m.channel != MaskChannel::Rgba && !m.gray_alpha && !m.source_space,
                    "continuous coverage requires one mask channel and its own coordinate policy");
                ensure!(c.canvas.is_none_or(|s| s.iter().all(|v| (1..=16384).contains(v))),
                    "continuous mask canvas bounds");
            }
        }
        if let Some(p) = &self.program {
            ensure!(!p.glsl.is_empty() && p.glsl.len() <= 65_536, "layer program source size");
            ensure!(p.params.len() <= 4096 && p.params.len() % 4 == 0, "layer program parameter block");
            ensure!(p.images.len() <= 3, "layer program image inputs");
            for image in &p.images {
                VfsPath::new(Mount::Asset, image).map_err(|e| anyhow::anyhow!("{e}"))?;
            }
            let rest = LayerFilter { program: None, ..self.clone() };
            ensure!(rest == LayerFilter::default(), "a layer program replaces the other filter stages");
        }
        if let Some(s)=&self.stencil {
            VfsPath::new(Mount::Asset,&s.asset).map_err(|e|anyhow::anyhow!("{e}"))?;
            ensure!(s.canvas.iter().all(|v|(1..=16384).contains(v))&&s.origin.iter().all(|v|v.is_finite()&&v.abs()<=1_000_000.),"invalid canvas stencil geometry");
            ensure!(self.tone_curve.is_none(),"canvas stencil and tone curve require independent sampler slots");
            ensure!(self.mask.as_ref().is_none_or(|m|m.coverage.is_some()),"canvas stencil cannot alias the legacy byte-mask coordinate registers");
            ensure!(self.mask.as_ref().and_then(|m|m.coverage).and_then(|c|c.canvas).is_none_or(|c|c==s.canvas),"mask/stencil canvas mismatch");
        }
        if let Some(d) = self.distortion {
            let f = |v: f32, lo: f32, hi: f32| v.is_finite() && (lo..=hi).contains(&v);
            ensure!(
                match d {
                    Distortion::NineTap { offset, center_weight, neighbor_weight } =>
                        offset.into_iter().all(|value|f(value,0.,1.))&&unit(center_weight)&&unit(neighbor_weight)
                            && center_weight+8.*neighbor_weight<=4.,
                    Distortion::Quantized { steps, phase } =>
                        steps.into_iter().all(|value|f(value,1.,100_000.))&&phase.into_iter().all(unit),
                    Distortion::Mosaic { cut, aspect } =>
                        f(cut, 1e-5, 1.) && f(aspect, 1e-3, 1000.),
                    Distortion::Wave { amplitude, cycles, phase, .. } =>
                        f(amplitude, -1., 1.) && f(cycles, -4096., 4096.) && phase.is_finite(),
                    Distortion::Raster {
                        fractions,
                        waves,
                        power,
                        progress,
                        ..
                    } =>
                        f(fractions, 1., 10_000.)
                            && f(waves, -1000., 1000.)
                            && f(power, -1000., 1000.)
                            && f(progress, 0., 1.),
                    Distortion::RadialBlur {
                        center,
                        power,
                        coeff,
                    } =>
                        center.iter().all(|c| f(*c, -10., 10.))
                            && f(power, 0., 10_000.)
                            && f(coeff, 0., 1000.),
                    Distortion::ThresholdFade {
                        fade, threshold, ..
                    } => f(fade, 0., 1.) && f(threshold, 0., 1.),
                },
                "invalid layer distortion"
            );
        }
        Ok(())
    }
}

/// A glyph with an explicit baseline in its containing layer's local pixels.
/// Layout, shaping and reveal policy remain with the producer; rendering is an
/// engine service. Optional styles override the containing run's defaults.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PositionedGlyph {
    /// Explicit per-glyph coverage and decoration profile. None inherits the
    /// containing run; Some fully specifies this glyph's profile.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub style: Option<PositionedGlyphStyle>,
    /// Optional client-scoped font alias for this scalar. None uses the run's
    /// font; explicit aliases retain the same shared reveal clock and layout.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub font: Option<String>,
    /// Optional geometry crop in the containing layer's local pixels. This
    /// clips each glyph after coverage/outline generation, without reshaping.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub crop: Option<[f32; 4]>,
    pub character: char,
    pub baseline: [f32; 2],
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<[u8; 4]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bold: Option<bool>,
    /// Horizontal outline raster scale, preserving the supplied baseline and
    /// logical advance. This changes coverage, not the layer transform.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub horizontal_scale:Option<f32>,
    /// Requested average character width in pixels, using the authorized
    /// outline face's OS/2 average width. Multiplied by horizontal_scale.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub font_width:Option<f32>,
    /// Center the rounded glyph advance in this integer logical cell, using
    /// truncation toward zero for the half-difference. Raster baseline y stays.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cell_width:Option<u16>,
    /// Draw an image cell instead of this scalar's outline. The scalar
    /// still counts as one reveal step; font, style and outline are unused.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub image: Option<GlyphImage>,
}

/// Image cell of a [`PositionedGlyph`] (inline picture glyphs, gaiji).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GlyphImage {
    /// Client-scoped image asset, as in [`Paint::Image`].
    pub asset: String,
    /// Destination x, y, width, height in the run's local pixels.
    pub rect: [f32; 4],
    /// Normalized source rectangle u0, v0, u1, v1 of the asset.
    pub uv: [f32; 4],
    #[serde(default = "white")]
    pub tint: [u8; 4],
}
impl GlyphImage {
    pub fn validate(&self) -> Result<()> {
        ensure!(
            !self.asset.is_empty()
                && self.asset.len() <= 4096
                && self.rect.iter().all(|v| v.is_finite() && v.abs() <= 1_000_000.)
                && self.rect[2] >= 0.
                && self.rect[3] >= 0.
                && self.uv.iter().all(|v| v.is_finite() && (0. ..=1.).contains(v)),
            "invalid positioned glyph image"
        );
        Ok(())
    }
}

#[derive(Clone,Copy,Debug,PartialEq,Eq,Serialize,Deserialize)]
#[serde(rename_all="snake_case")]
pub enum GlyphOutlineKernel {Disk,Square}
#[derive(Clone,Copy,Debug,PartialEq,Eq,Serialize,Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GlyphOutline {pub radius:u8,pub color:[u8;4],pub kernel:GlyphOutlineKernel}
#[derive(Clone,Copy,Debug,PartialEq,Serialize,Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GlyphShadow {pub offset:[f32;2],pub color:[u8;4]}
/// A two-colour fill sampled in the original square glyph cell, before reveal scaling.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GlyphGradient {
    /// Direction in cell coordinates.
    pub axis: GlyphGradientAxis,
    /// RGB endpoints in stored byte space.
    pub colors: [[u8; 3]; 2],
    /// Authored cell side length in pixels.
    pub cell_size: u16,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GlyphGradientAxis {
    Vertical,
    Horizontal,
    Diagonal,
}

impl GlyphGradient {
    pub fn sample(self, x: i32, y: i32) -> [u8; 3] {
        let size = i32::from(self.cell_size.max(1));
        let (x,y) = (x.clamp(0, size-1), y.clamp(0, size-1));
        std::array::from_fn(|c| {
            let from = i32::from(self.colors[0][c]);
            let step = ((i32::from(self.colors[1][c]) - from) << 10) / size;
            let offset = match self.axis {
                GlyphGradientAxis::Vertical => y * step,
                GlyphGradientAxis::Horizontal => x * step,
                GlyphGradientAxis::Diagonal => (x + y) * (step / 2),
            };
            (((from << 10) + offset) >> 10) as u8
        })
    }
}

#[derive(Clone,Copy,Debug,Default,PartialEq,Serialize,Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PositionedGlyphStyle {
    /// Colour only the glyph face. Its outline and shadow retain their own colours.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gradient: Option<GlyphGradient>,
    /// Keep CJK glyphs upright when the containing line rotates clockwise by
    /// 90 degrees. Brackets/dashes retain that outer rotation; flow is unchanged.
    #[serde(default)]
    pub upright_in_clockwise_line:bool,
    #[serde(default)]
    pub underline:bool,
    #[serde(default)]
    pub strikeout:bool,
    #[serde(default)]
    pub bold:bool,
    /// Synthetic oblique of the face about the baseline (fake italic, slope
    /// `ITALIC_SLOPE`), for natives that request an italic style.
    #[serde(default)]
    pub italic:bool,
    #[serde(default)]
    pub raster:crysirror_core::image_processing::GlyphCoverageQuality,
    #[serde(default)]
    pub outline:Option<GlyphOutline>,
    #[serde(default)]
    pub shadow:Option<GlyphShadow>,
}
/// Horizontal shift per pixel above the baseline of a synthetic italic
/// (tan 12°, the usual oblique angle of synthesized italics).
pub const ITALIC_SLOPE: f32 = 0.212_556_56;
impl PositionedGlyphStyle {
    fn validate(self)->Result<()> {
        self.raster.validate()?;
        ensure!(self.gradient.is_none_or(|g| g.cell_size > 0), "empty glyph gradient cell");
        ensure!(self.outline.is_none_or(|o|o.radius<=16),"glyph style outline radius");
        ensure!(self.shadow.is_none_or(|s|s.offset.iter().all(|v|v.is_finite()&&v.abs()<=1024.)),"glyph style shadow offset");
        Ok(())
    }
}

/// Unit of an explicitly positioned run. Each item contains one Unicode
/// scalar. A caller may separately map native cells or shaped clusters onto
/// positioned-glyph boundaries through GlyphReveal::prefix_steps.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GlyphRevealUnit {
    #[default]
    UnicodeScalar,
}

/// Engine-owned positioned-text clock. Layout, markup and wait policies are
/// callers' concerns; no VM needs its own generic typewriter timer.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GlyphReveal {
    #[serde(default)]
    pub unit: GlyphRevealUnit,
    /// Milliseconds per positioned scalar, or per prefix step when supplied.
    /// Zero reveals the run instantly.
    pub interval_ms: u64,
    /// Exact rational scalar clock. When present this overrides interval_ms;
    /// the engine retains fractional milliseconds through elapsed_ms.
    #[serde(default)]
    pub rate_per_second: Option<u32>,
    /// Prefix already visible when new text is appended to a page.
    #[serde(default)]
    pub initial_visible: usize,
    /// Optional cumulative positioned-glyph prefixes for successive reveal
    /// ticks. Layout owners map clusters/native cells onto glyph boundaries;
    /// the engine owns timing. None retains one glyph per tick. Repeated
    /// prefixes intentionally spend a tick without exposing another glyph.
    #[serde(default)]
    pub prefix_steps: Option<Vec<usize>>,
    #[serde(default)]
    pub elapsed_ms: u64,
    #[serde(default)]
    pub forced_complete: bool,
    #[serde(default)]
    pub paused: bool,
}
impl Serialize for GlyphReveal {
    fn serialize<S: serde::Serializer>(
        &self,
        serializer: S,
    ) -> std::result::Result<S::Ok, S::Error> {
        use serde::ser::SerializeStruct;
        // Sparse JSON remains compatible with existing authoring APIs. A
        // positional binary format must always encode every field, including
        // the None tag, or its deserializer consumes the following field.
        let rate = !serializer.is_human_readable() || self.rate_per_second.is_some();
        let steps = !serializer.is_human_readable() || self.prefix_steps.is_some();
        let mut out = serializer.serialize_struct(
            "GlyphReveal", 6 + usize::from(rate) + usize::from(steps),
        )?;
        out.serialize_field("unit", &self.unit)?;
        out.serialize_field("interval_ms", &self.interval_ms)?;
        if rate {
            out.serialize_field("rate_per_second", &self.rate_per_second)?;
        }
        out.serialize_field("initial_visible", &self.initial_visible)?;
        if steps {
            out.serialize_field("prefix_steps", &self.prefix_steps)?;
        }
        out.serialize_field("elapsed_ms", &self.elapsed_ms)?;
        out.serialize_field("forced_complete", &self.forced_complete)?;
        out.serialize_field("paused", &self.paused)?;
        out.end()
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GlyphRevealStatus {
    pub visible: usize,
    pub total: usize,
    pub complete: bool,
}
impl GlyphReveal {
    /// Change a retained reveal rate without hiding or newly exposing glyphs
    /// at admission. Already-spent native cluster steps are removed, so ruby,
    /// shadows and image glyphs retain their common reveal boundaries.
    pub fn change_rate(&mut self,total:usize,rate:u32)->Result<()> {
        self.validate(total)?;
        ensure!((1..=1_000_000).contains(&rate),"invalid glyph reveal rate");
        let visible=self.visible_count(total);
        let spent=match self.rate_per_second {
            Some(old)=>usize::try_from(u128::from(self.elapsed_ms)*u128::from(old)/1000).unwrap_or(usize::MAX),
            None if self.interval_ms>0=>usize::try_from(self.elapsed_ms/self.interval_ms).unwrap_or(usize::MAX),
            _=>usize::MAX,
        };
        if let Some(steps)=self.prefix_steps.as_mut(){if visible==total {steps.clear();} else {steps.drain(..spent.min(steps.len()));}}
        self.initial_visible=visible;self.elapsed_ms=0;self.rate_per_second=Some(rate);
        self.validate(total)
    }
    pub fn validate(&self, total: usize) -> Result<()> {
        ensure!(
            self.initial_visible <= total && self.interval_ms <= 86_400_000,
            "invalid glyph reveal prefix/interval"
        );
        ensure!(
            self.rate_per_second
                .is_none_or(|rate| (1..=1_000_000).contains(&rate)),
            "invalid glyph reveal rate"
        );
        if let Some(steps) = &self.prefix_steps {
            ensure!(
                steps.len() <= 65_536
                    && steps.iter().all(|prefix| *prefix >= self.initial_visible && *prefix <= total)
                    && steps.windows(2).all(|pair| pair[0] <= pair[1])
                    && steps.last().copied().unwrap_or(self.initial_visible) == total,
                "invalid glyph reveal prefix steps"
            );
        }
        Ok(())
    }
    pub fn visible_count(&self, total: usize) -> usize {
        if self.forced_complete || (self.rate_per_second.is_none() && self.interval_ms == 0) {
            return total;
        }
        let ticks = match self.rate_per_second {
            Some(rate) => {
                usize::try_from(u128::from(self.elapsed_ms) * u128::from(rate) / 1000)
                    .unwrap_or(usize::MAX)
            }
            None => usize::try_from(self.elapsed_ms / self.interval_ms).unwrap_or(usize::MAX),
        };
        if let Some(steps) = &self.prefix_steps {
            return if ticks == 0 {
                self.initial_visible.min(total)
            } else {
                steps.get(ticks - 1).copied().unwrap_or(total).min(total)
            };
        }
        self.initial_visible.saturating_add(ticks).min(total)
    }
    /// Fractional scalar/step numerator retained by an exact rate clock, in 1/1000
    /// units. No rounded integer interval or per-frame truncation is used.
    pub fn rate_remainder(&self) -> u16 {
        self.rate_per_second.map_or(0, |rate| {
            ((u128::from(self.elapsed_ms) * u128::from(rate)) % 1000) as u16
        })
    }
    pub fn status(&self, total: usize) -> GlyphRevealStatus {
        let visible = self.visible_count(total);
        GlyphRevealStatus {
            visible,
            total,
            // An explicit clock may hold the last prefix for additional ticks.
            complete: visible == total && (self.forced_complete || self.prefix_steps.as_ref().is_none_or(|steps| {
                match self.rate_per_second {
                    Some(rate) => u128::from(self.elapsed_ms) * u128::from(rate) >= steps.len() as u128 * 1000,
                    None => self.elapsed_ms >= self.interval_ms.saturating_mul(steps.len() as u64),
                }
            })),
        }
    }
    fn advance(&mut self, total: usize, delta_ms: u64) {
        if !self.paused && !self.status(total).complete {
            let remaining = self.prefix_steps.as_ref().map_or_else(
                || total.saturating_sub(self.initial_visible),
                Vec::len,
            ) as u128;
            let duration = match self.rate_per_second {
                Some(0) => 0,
                Some(rate) => {
                    u64::try_from((remaining * 1000).div_ceil(u128::from(rate))).unwrap_or(u64::MAX)
                }
                None => (remaining as u64).saturating_mul(self.interval_ms),
            };
            self.elapsed_ms = self.elapsed_ms.saturating_add(delta_ms).min(duration);
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Paint {
    /// Draw into this client's transient coverage plane. Later ordinary draws
    /// consume its blue byte as source alpha coverage; the color target is
    /// unchanged. The inner payload must not itself be a coverage command.
    CoverageWrite { paint:Box<Paint> },
    /// Replace the client's coverage state with a uniform byte value.
    CoverageReset { value:u8 },
    /// A positioned-glyph source view. Geometry/filter/opacity belong to this
    /// layer; content and reveal state remain owned by the source layer.
    GlyphView {
        source:u32,
        #[serde(default)] offset:[f32;2],
        /// Half-open positioned-glyph range in the source run. Views retain
        /// the source reveal phase, including ticks spent on earlier glyphs.
        #[serde(default, skip_serializing_if="Option::is_none")]
        range:Option<[usize;2]>,
        /// Optional rasterized surface size in view-local pixels. When set,
        /// extraction freezes the currently visible glyphs into an engine
        /// `Paint::Snapshot` of this size so spatial filters, rule masks, UV
        /// crops and distortions operate over one complete bitmap.
        #[serde(default, skip_serializing_if="Option::is_none")]
        raster_size:Option<[u32;2]>,
    },

    /// Transform/opacity carrier with no raster payload.
    Group {
        #[serde(default = "white")]
        tint:[u8;4],
        #[serde(default)]
        add:[f32;3],
    },
    /// Global ordered composition command, consumed during frame extraction.
    OrderedState { command: ordered_state::Command },
    /// Solid RGBA8 fill.
    Solid {
        #[serde(default = "white")]
        color: [u8; 4],
    },
    /// Image asset with an RGBA8 tint.
    Image {
        asset: String,
        #[serde(default = "white")]
        tint: [u8; 4],
    },
    /// Text with an explicit project font alias, pixel size, color and layout.
    Text {
        text: String,
        font: String,
        size: u16,
        #[serde(default = "white")]
        color: [u8; 4],
        #[serde(default = "layout")]
        layout: String,
    },
    /// Retained explicit glyph positions, rendered as independent cached glyph
    /// quads. No VM renderer or flattened text/screen image is involved.
    GlyphRun {
        font: String,
        size: f32,
        #[serde(default = "white")]
        color: [u8; 4],
        #[serde(default)]
        bold: bool,
        glyphs: Vec<PositionedGlyph>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reveal: Option<GlyphReveal>,
        /// Blurred coverage (text shadows/edges): each glyph's coverage is
        /// spread by `radius` and scaled by `level`/256 (KiriKiri drawText).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        blur: Option<GlyphBlur>,
        /// Maximum-coverage border behind each independently retained face.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        outline:Option<GlyphOutline>,
    },
    /// Frozen, source-local static scene, rasterized once at `size` before the
    /// outer Layer's transform, opacity, UV crop and filter are applied.
    /// Inputs contain no nested snapshots, external parents or dynamic state.
    Snapshot {
        size: [u32; 2],
        /// Shared, immutable frozen tree (cheap to clone with the system).
        layers: Arc<Vec<LayerSpec>>,
    },
    /// Immutable projected triangles drawn directly in retained order. Vertex
    /// depth and clip W survive to rasterization; no composed-screen texture.
    ProjectedMesh {
        frame: Arc<crate::projected_mesh::MeshFrame>,
        #[serde(default = "white")]
        tint: [u8; 4],
    },
    /// What has been drawn beneath this layer in the current frame, read back into a quad.
    /// With a filter's distortion this is a screen effect over a depth band: layers ordered
    /// above stay untouched. Only the top-level frame has such a backdrop; inside isolated
    /// targets the layer draws nothing. With `history` it shows what the previous frame had
    /// at this depth, then captures again: drawn with an opacity below 255 that is a feedback trail.
    Backdrop {
        #[serde(default)]
        history: bool,
        /// Read through a mip chain, as a WebGL screen copy is after
        /// `generateMipmap`: the capture sits at the origin of a transparent
        /// canvas this many times the frame's width and height (1..=8; a
        /// power-of-two canvas for an exact box filter), whose levels are
        /// 2×2 averages of the stored colour; the layer's UV addresses the
        /// canvas and texture reads with a level bias select levels
        /// trilinearly. Absent: one level, UV over the frame.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        mip_canvas: Option<[f32; 2]>,
    },
    /// The PBR World seen by its camera, rendered over a transparent
    /// background (straight colour, alpha is coverage) and fitted to this
    /// layer's rect at its place in retained order, so layers ordered
    /// beneath show through it. While a frame has such a layer the World is
    /// not drawn beneath all layers.
    WorldView,
    /// Logical fixed-function mesh resource. Shared frame extraction evaluates
    /// shading and projection against its real retained ancestor matrices.
    LegacyMesh {
        spec: Arc<crate::legacy_mesh::Spec>,
    },
    /// Immutable, validated engine mesh resource. Capturing an evaluated
    /// puppet freezes its completed geometry; textures remain client-scoped
    /// immutable image dependencies, with no rig/player or device handles.
    Mesh {
        frame: Arc<crysirror_puppet::PuppetFrame>,
        #[serde(default = "white")]
        tint: [u8; 4],
    },
    /// 2D deformable puppet (ADR 0029): an engine puppet rig JSON asset,
    /// fitted into the layer rect (aspect preserved).
    Puppet {
        asset: String,
        #[serde(default = "white")]
        tint: [u8; 4],
    },
}
fn layout() -> String {
    crysirror_core::service::SIMPLE_TEXT_LAYOUT.into()
}
impl Paint {
    pub fn validate(&self) -> Result<()> {
        match self {
            Self::CoverageWrite{paint}=>{
                ensure!(!matches!(paint.as_ref(),Self::CoverageWrite{..}|Self::CoverageReset{..}|Self::Group{..}|Self::OrderedState{..}),"invalid nested coverage payload");
                paint.validate()?;
            },
            Self::CoverageReset{..}=>{},
            Self::GlyphView{offset,range,raster_size,..}=>ensure!(
                offset.iter().all(|v|v.is_finite()&&v.abs()<=1_000_000.)
                    && range.is_none_or(|[start,end]|start<=end&&end<=65536)
                    && raster_size.is_none_or(|size|size.iter().all(|v|(1..=8192).contains(v))),
                "glyph view offset/range/raster bounds"
            ),
            Self::Group {add,..} => ensure!(add.iter().all(|v|v.is_finite()&&v.abs()<=1.),"group additive color bounds"),
            Self::OrderedState { command } => command.validate()?,
            Self::Backdrop { mip_canvas, .. } => ensure!(
                mip_canvas.is_none_or(|c| c.iter().all(|v| v.is_finite() && (1.0..=8.).contains(v))),
                "backdrop mip canvas scale outside 1..=8"
            ),
            Self::WorldView => {}
            Self::LegacyMesh { spec } => spec.validate()?,
            Self::ProjectedMesh { frame, .. } => frame.validate()?,
            Self::Image { asset, .. } => {
                VfsPath::new(Mount::Asset, asset).map_err(|e| anyhow::anyhow!("{e}"))?;
            }
            Self::Mesh { frame, .. } => {
                frame.validate()?;
                for texture in &frame.textures {
                    ensure!(
                        crysirror_core::service::frame_history_layer(texture).is_none()
                            && !texture.starts_with("__surface/"),
                        "immutable mesh cannot retain live surface/media/frame history"
                    );
                    VfsPath::new(Mount::Asset, texture).map_err(|e| anyhow::anyhow!("{e}"))?;
                }
            }
            Self::Puppet { asset, .. } => {
                VfsPath::new(Mount::Asset, asset).map_err(|e| anyhow::anyhow!("{e}"))?;
                ensure!(
                    !asset.to_ascii_lowercase().ends_with(".psb"),
                    "puppet layers take engine rigs, not PSB (import it first)"
                );
            }
            Self::Text {
                text,
                font,
                size,
                layout,
                ..
            } => ensure!(
                text.len() <= 1024 * 1024
                    && !font.is_empty()
                    && (1..=512).contains(size)
                    && matches!(
                        layout.as_str(),
                        crysirror_core::service::SIMPLE_TEXT_LAYOUT
                            | crysirror_core::service::UNWRAPPED_TEXT_LAYOUT
                    ),
                "unsupported text paint/profile"
            ),
            Self::GlyphRun {
                font,
                size,
                glyphs,
                reveal,
                blur,
                outline,
                ..
            } => {
                ensure!(
                    !font.is_empty() && font.len() <= 256 && !font.chars().any(char::is_control),
                    "invalid glyph-run font alias"
                );
                ensure!(
                    blur.is_none_or(|b| b.radius <= 64),
                    "glyph blur radius must be 0..=64"
                );
                ensure!(outline.is_none_or(|o|o.radius<=16),"glyph outline radius must be 0..=16");
                ensure!(
                    blur.is_none_or(|b| match b.kernel {
                        GlyphCoverageKernel::WeightedBlur => true,
                        GlyphCoverageKernel::BoxSumRect { .. } => b.radius == 0 && b.level == 256,
                        GlyphCoverageKernel::ObliqueBoxSum {
                            numerator,
                            denominator,
                            ..
                        } =>
                            b.radius == 0
                                && b.level == 256
                                && numerator <= 16
                                && (1..=16).contains(&denominator),
                        _ => b.radius <= 16 && b.level == 256,
                    }),
                    "glyph outline/face requires radius 0..=16 and level 256"
                );
                let valid_size = |s: f32| s.is_finite() && (1.0..=512.0).contains(&s);
                ensure!(
                    valid_size(*size) && glyphs.len() <= 65_536,
                    "invalid glyph-run size/budget"
                );
                for glyph in glyphs {
                    if let Some(style)=glyph.style {style.validate()?;}
                    if let Some(image)=&glyph.image {image.validate()?;}
                    ensure!(
                        !glyph.character.is_control()
                            && glyph
                                .baseline
                                .iter()
                                .all(|v| v.is_finite() && v.abs() <= 1_000_000.)
                            && glyph.size.is_none_or(valid_size)
                            && glyph.font.as_ref().is_none_or(|font| !font.is_empty() && font.len() <= 256 && !font.chars().any(char::is_control))
                            && glyph.horizontal_scale.is_none_or(|s|s.is_finite()&&(0.03125..=32.).contains(&s))
                            && glyph.font_width.is_none_or(|w|w.is_finite()&&(0.01..=4096.).contains(&w))
                            && glyph.cell_width.is_none_or(|w|(1..=4096).contains(&w))
                            && glyph.crop.is_none_or(crop::valid_rect),
                        "invalid positioned glyph"
                    );
                }
                if let Some(reveal) = reveal {
                    reveal.validate(glyphs.len())?;
                }
            }
            Self::Snapshot { size, layers } => validate_immutable_snapshot(*size, layers)?,
            Self::Solid { .. } => {}
        }
        Ok(())
    }
    pub fn glyph_reveal_status(&self) -> Option<GlyphRevealStatus> {
        match self {
            Self::GlyphRun { glyphs, reveal, .. } => Some(reveal.as_ref().map_or(
                GlyphRevealStatus {
                    visible: glyphs.len(),
                    total: glyphs.len(),
                    complete: true,
                },
                |r| r.status(glyphs.len()),
            )),
            _ => None,
        }
    }
}
/// Retained layers across all clients. Native UIs (a KiriKiri settings
/// screen) present many canvas surfaces whose nodes each become a layer.
pub const MAX_LAYERS: usize = 16384;
/// Snapshots may contain snapshot draws (a captured tree that already held a
/// frozen region); renderers rasterize inner payloads first. QLIE config/save
/// captures can wrap transition and message snapshots, so keep the recursion
/// bound above that native composition depth.
pub const MAX_SNAPSHOT_NESTING: usize = 8;
/// Levels of snapshot payloads below `layers` (0 when none holds a snapshot).
pub fn snapshot_nesting(layers: &[LayerSpec]) -> usize {
    layers
        .iter()
        .filter_map(|l| match &l.paint {
            Paint::Snapshot { layers, .. } => Some(1 + snapshot_nesting(layers)),
            Paint::CoverageWrite { paint } => match paint.as_ref() {
                Paint::Snapshot { layers, .. } => Some(1 + snapshot_nesting(layers)),
                _ => None,
            },
            _ => None,
        })
        .max()
        .unwrap_or(0)
}
fn validate_immutable_snapshot(size: [u32; 2], layers: &Arc<Vec<LayerSpec>>) -> Result<()> {
    // Installation and nested frame extraction can validate the same frozen
    // page many times. A weak reference keeps allocation identity unique,
    // without retaining the page or accepting a later copy-on-write mutation.
    type ValidatedPages = BTreeMap<usize, ([u32; 2], std::sync::Weak<Vec<LayerSpec>>)>;
    thread_local! {
        static VALID: std::cell::RefCell<ValidatedPages> = std::cell::RefCell::new(BTreeMap::new());
    }
    let key = Arc::as_ptr(layers) as usize;
    if VALID.with(|cache| {
        cache
            .borrow()
            .get(&key)
            .is_some_and(|(checked, weak)| *checked == size && weak.strong_count() != 0)
    }) {
        return Ok(());
    }
    validate_snapshot(size, layers)?;
    VALID.with(|cache| {
        let mut cache = cache.borrow_mut();
        if cache.len() >= 2048 {
            cache.retain(|_, (_, weak)| weak.strong_count() != 0);
        }
        if cache.len() < 2048 { cache.insert(key, (size, Arc::downgrade(layers))); }
    });
    Ok(())
}

fn validate_snapshot(size: [u32; 2], layers: &[LayerSpec]) -> Result<()> {
    ensure!(
        size.iter().all(|v| (1..=8192).contains(v)),
        "snapshot resolution budget"
    );
    ensure!(
        !layers.is_empty() && layers.len() <= 4096,
        "snapshot layer budget"
    );
    let by_id: BTreeMap<_, _> = layers.iter().map(|s| (s.id, s)).collect();
    ensure!(by_id.len() == layers.len(), "snapshot duplicate layer IDs");
    ensure!(
        layers.iter().filter(|s| s.parent.is_none()).count() == 1,
        "snapshot needs one local root"
    );
    let parents: BTreeSet<_> = layers.iter().filter_map(|s| s.parent).collect();
    ensure!(
        snapshot_nesting(layers) < MAX_SNAPSHOT_NESTING,
        "snapshot nesting budget"
    );
    for layer in layers {
        ensure!(
            !matches!(layer.paint, Paint::Puppet { .. }),
            "snapshot dynamic puppet is unsupported"
        );
        ensure!(
            layer.paint.glyph_reveal_status().is_none_or(|r| r.complete),
            "snapshot dynamic glyph reveal is unsupported"
        );
        ensure!(
            matches!(
                layer.blend,
                Blend::Normal
                    | Blend::Add
                    | Blend::Subtract
                    | Blend::Multiply
                    | Blend::Screen
                    | Blend::Atop
                    | Blend::AtopMultiply
                    | Blend::AtopScreen
                    | Blend::AtopCopy
                    | Blend::DestinationIn
                    | Blend::DestinationOut
                    | Blend::Opaque
                    | Blend::StoredByte { .. }
            ),
            "snapshot layer blend is unsupported"
        );
        if parents.contains(&layer.id) && !matches!(layer.paint,Paint::Group{..}) {
            ensure!(
                layer.opacity == 255,
                "snapshot group opacity requires isolated composition"
            );
        }
        // Immutable model poses are projected by the same shared hierarchy
        // during capture. There is no separate2D-only snapshot renderer.
        let mut parent = layer.parent;
        let mut depth = 0;
        while let Some(id) = parent {
            depth += 1;
            ensure!(depth < 30, "snapshot depth/cycle budget (layer {}, parent {}, {} layers)", layer.id, id, layers.len());
            parent = by_id
                .get(&id)
                .context("snapshot parent outside frozen tree")?
                .parent;
        }
    }
    // Nested payloads are validated by this install; the nesting budget above
    // bounds that recursion.
    LayerSystem::default().install(ClientId(0), layers)?;
    Ok(())
}

/// Glyph coverage blur of a [`Paint::GlyphRun`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GlyphBlur {
    /// Weighted-blur radius 0..=64; outline/face extent 0..=16. Zero blur
    /// only scales coverage by `level`; zero outline/face leaves it unchanged.
    pub radius: u8,
    /// Coverage gain in 1/256 units; values above 255 amplify (thick edges).
    pub level: u16,
    /// Coverage operation. Existing serialized blur records retain the native
    /// weighted-blur kernel; outline/face use unscaled 256-level coverage.
    #[serde(default)]
    pub kernel: GlyphCoverageKernel,
}
/// Engine-owned glyph coverage operators; native adapters select policy and
/// placement while Text and the shared renderer own mask resources.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GlyphCoverageKernel {
    #[default]
    /// Existing weighted coverage blur, scaled by level/256.
    WeightedBlur,
    /// Circular maximum-coverage outline, with origin shifted by -radius.
    DiskOutline,
    /// Alpha union of a (radius+1) square of face copies, growing down/right.
    SquareFace,
    /// Separable unnormalised (2*radius+1) box sum clamped to 255, origin
    /// shifted by -radius.
    BoxSum,
    /// Independent horizontal/vertical unnormalised coverage sums. The
    /// explicit extents replace `GlyphBlur.radius` (which must be zero).
    BoxSumRect { radius_x: u8, radius_y: u8 },
    /// Apply a rational horizontal oblique shear to coverage before the
    /// rectangular sum. Zero extents retain the sheared face unchanged.
    ObliqueBoxSum {
        numerator: u8,
        denominator: u8,
        radius_x: u8,
        radius_y: u8,
    },
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LayerSpec {
    /// Ordered geometry instances sharing this layer's current bitmap.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pose_copies: Option<Arc<pose_copies::PoseCopies>>,
    /// Pause automatic motion, glyph reveal and subtree crossfade clocks.
    /// Descendants inherit the pause; explicit external samples still apply.
    #[serde(default)]
    pub clock_paused: bool,
    /// Client-local layer id.
    pub id: u32,
    /// Parent layer id; transform, visibility, opacity and clip are inherited.
    #[serde(default)]
    pub parent: Option<u32>,
    /// Rectangle [x, y, w, h] in canvas pixels.
    pub rect: [f32; 4],
    /// Solid fill, image or text.
    pub paint: Paint,
    /// Pivot, anchor, rotation, scale and z.
    #[serde(default)]
    pub transform: SpriteTransform,
    /// Explicit [major, minor] draw order.
    #[serde(default)]
    pub order: [i32; 2],
    /// Optional stable admission rank within an equal flat [major,minor]
    /// bucket. None retains the layer-ID/subdraw rule. Geometry parents do
    /// not introduce sorting fences, and explicit depth scopes stay scoped.
    #[serde(default,skip_serializing_if="Option::is_none")]
    pub tie_order:Option<u64>,
    /// Clip rectangle [x, y, w, h], or `null`.
    #[serde(default)]
    pub clip: Option<[f32; 4]>,
    /// Inherited clip [x,y,w,h] in logical render-target coordinates. Unlike
    /// `clip`, this rectangle is unaffected by this layer's/parents' transforms.
    /// Zero width or height clips the complete subtree. None adds no clip.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub viewport_clip: Option<[f32; 4]>,
    /// Non-inherited source geometry crop in layer-local [x,y,w,h] coordinates.
    /// Image/text content keeps its original size; UVs follow surviving geometry.
    /// Positioned glyph runs crop each expanded glyph in this same local space.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_crop: Option<[f32; 4]>,
    /// Opacity 0..255, multiplied down the tree.
    #[serde(default = "alpha")]
    pub opacity: u8,
    /// Inherited visibility.
    #[serde(default = "yes")]
    pub visible: bool,
    /// Blend mode.
    #[serde(default)]
    pub blend: Blend,
    /// Source UV rectangle [u0, v0, u1, v1] of an image paint.
    #[serde(default)]
    pub uv: Option<[f32; 4]>,
    /// Explicit image texture addressing. Non-default modes accept bounded
    /// repeated UV coordinates and are supported only by image paints.
    #[serde(default)]
    pub sampling: ImageSampling,
    /// Siglus-style 2D filter stack (ADR 0021).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub filter: Option<LayerFilter>,
}
fn alpha() -> u8 {
    255
}
#[derive(Clone, Debug)]
pub struct Primitive {
    /// Persistent sampled backing and explicit painter destination.
    pub target: Option<render_target::RenderTargetBinding>,
    pub output: Option<render_target::RenderTargetBinding>,
    pub coverage: coverage::Operation,
    pub tie_order:Option<u64>,
    /// Derived client-scoped floating-depth scopes, inherited by child payloads.
    pub depth_order: Option<DepthOrderKey>,
    /// Engine-isolated subtree inputs; renderer composites once, after child draws.
    pub composite: Option<Arc<CompositeFrame>>,
    pub owner: u32,
    pub id: u32,
    pub sub: u8,
    pub order: [i32; 2],
    pub size: [u32; 2],
    /// Exact local width/height before transform; `size` rounds texture extents.
    pub extent: [f32; 2],
    pub paint: Paint,
    pub quad: [[f32; 4]; 4],
    pub clip: Option<[f32; 4]>,
    pub opacity: u8,
    pub blend: Blend,
    pub uv: [f32; 4],
    pub sampling: ImageSampling,
    pub filter: Option<LayerFilter>,
    /// Evaluated puppet meshes of a `Paint::Puppet` layer (ADR 0029).
    pub puppet: Option<Arc<crysirror_puppet::PuppetFrame>>,
}
/// Commands to a puppet layer; parameter and motion names are checked
/// against the rig when the runtime applies them.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum PuppetCommand {
    /// Ease a parameter to `value` and hold it (overrides motions).
    SetParameter {
        parameter: String,
        value: f32,
        #[serde(default)]
        duration_ms: f32,
    },
    /// Return a parameter to motion/physics control.
    ReleaseParameter { parameter: String },
    /// Start a motion (restarts it if playing).
    Play {
        motion: String,
        #[serde(default)]
        looping: Option<bool>,
        #[serde(default = "one")]
        weight: f32,
    },
    /// Fade a motion out; an empty name stops all motions.
    Stop {
        #[serde(default)]
        motion: String,
    },
}
impl PuppetCommand {
    pub fn validate(&self) -> Result<()> {
        let ok = match self {
            Self::SetParameter {
                parameter,
                value,
                duration_ms,
            } => {
                !parameter.is_empty()
                    && value.is_finite()
                    && duration_ms.is_finite()
                    && (0.0..=600_000.).contains(duration_ms)
            }
            Self::ReleaseParameter { parameter } => !parameter.is_empty(),
            Self::Play { motion, weight, .. } => {
                !motion.is_empty() && weight.is_finite() && (0.0..=1.).contains(weight)
            }
            Self::Stop { .. } => true,
        };
        ensure!(ok, "invalid puppet command");
        Ok(())
    }
}
/// Saved puppet state of one layer plus commands not yet applied.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PuppetSlot {
    /// Rig asset the state belongs to; a different rig restarts it.
    pub asset: String,
    #[serde(default)]
    pub state: Option<crysirror_puppet::PuppetState>,
    #[serde(default)]
    pub pending: Vec<PuppetCommand>,
}
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LayerSystem {
    #[serde(default)]
    crossfades: BTreeMap<u32, BTreeMap<u32, SubtreeCrossfade>>,
    clients: BTreeMap<u32, BTreeMap<u32, LayerSpec>>,
    #[serde(default)]
    targets: render_target::Targets,
    /// Derived adjacency retained across small Canvas rebuild batches. It is
    /// invalidated on rollback/install and reconstructed after deserialization.
    #[serde(skip)]
    child_index: BTreeMap<u32, BTreeMap<u32, BTreeSet<u32>>>,
    /// Puppet layers' states by client and layer id (ADR 0029).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    puppets: BTreeMap<u32, BTreeMap<u32, PuppetSlot>>,
    /// Last evaluated puppet meshes; derived, rebuilt by the runtime.
    #[serde(skip)]
    puppet_frames: BTreeMap<(u32, u32), Arc<crysirror_puppet::PuppetFrame>>,
    #[serde(skip)]
    dynamic_puppets: BTreeSet<(u32, u32)>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    transition: Option<ActiveTransition>,
    #[serde(default)]
    transition_serial: u64,
    #[serde(default)]
    motions: MotionTracks,
    #[serde(default)]
    sequences:queued::Sequences,
    #[serde(default)]
    depth_orders: DepthOrders,
    /// An open multi-batch transaction (see [`LayerSystem::transaction`]).
    #[serde(skip)]
    txn: TxnSlot,
}

/// Open transactions, innermost last. A clone of a system is outside them.
#[derive(Debug, Default)]
struct TxnSlot(Vec<LayerTxn>);
impl Clone for TxnSlot {
    fn clone(&self) -> Self {
        Self(Vec::new())
    }
}

type SideState = (
    BTreeMap<u32, BTreeMap<u32, SubtreeCrossfade>>,
    BTreeMap<u32, BTreeMap<u32, PuppetSlot>>,
    BTreeMap<(u32, u32), Arc<crysirror_puppet::PuppetFrame>>,
    BTreeSet<(u32, u32)>,
    Option<ActiveTransition>,
    u64,
    MotionTracks,
    queued::Sequences,
    DepthOrders,
    render_target::Targets,
);

/// Originals of every layer the transaction's batches touched (first touch
/// wins), plus the side state and owner set at its start.
#[derive(Debug)]
struct LayerTxn {
    journal: BTreeMap<(u32, u32), Option<LayerSpec>>,
    owners: BTreeSet<u32>,
    side: SideState,
}

/// Full-screen transition from the engine's previously presented scene to the
/// current one. Named engine effects have explicit contracts; the `Siglus`
/// variant separately preserves its native WIPE table (ADR 0022).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TransitionSpec {
    /// Transition effect.
    pub effect: TransitionEffect,
    /// Duration in milliseconds. A hard byte rule with a stationary threshold
    /// accepts u64::MAX to hold a caller-updated mask until EndTransition.
    pub duration_ms: u64,
    /// Progress curve (Siglus speed modes 0-3).
    #[serde(default)]
    pub easing: Easing,
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum TransitionEffect {
    /// Plain cross-dissolve.
    Crossfade,
    /// Grayscale mask image: bright pixels reveal first; `fade` 0..=8 is the
    /// Siglus soft-edge step (0 = hard edge).
    Mask {
        asset: String,
        #[serde(default)]
        fade: u8,
        /// Continuous soft-edge width in rule levels (1..=4096), replacing the
        /// discrete `fade` step: a pixel of rule level r (0..=255) is new at
        /// weight (r + t·(vague+255) − 255) / vague, clamped (N-System
        /// CDIBOverlap Alpha mode 2).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        vague: Option<u16>,
    },
    /// An integer-clock reveal over an 8-bit grayscale rule. In hard mode
    /// a pixel is replaced when its rule is at or below the current phase.
    /// Soft mode uses (rule + phase - 256), clamped to a byte, as a /256
    /// blend weight over stored color bytes.
    ByteRule {
        /// Client-scoped rule image stretched over the output.
        asset: String,
        /// Complement the stored rule byte before comparison or blending.
        invert: bool,
        /// Select the byte-weighted blend instead of threshold replacement.
        soft: bool,
        /// Phase numerator advanced per clock step.
        numerator: u32,
        /// Divisor applied after multiplication by the integral step count.
        denominator: u32,
        /// Milliseconds per discrete clock step.
        step_ms: u32,
    },
    /// Stretch scene pixels into a top-left rectangle at discrete clock steps.
    PixelStretch {
        /// Logical incoming and outgoing raster dimensions.
        canvas: [u32; 2],
        /// Grow horizontally, vertically, or on both axes.
        axes: [bool; 2],
        /// Shrink the outgoing scene into the lower-right rectangle over black.
        shrink_outgoing: bool,
        /// Logical pixels per step before division by the clock denominator.
        numerator: u32,
        denominator: u32,
        step_ms: u32,
    },
    /// direction 0 down, 1 up, 2 right, 3 left (Siglus type 200, both scenes move).
    Slide { direction: u8 },
    /// Mosaic out of the old scene and into the new one (type 230).
    Mosaic { size: u32 },
    /// The new scene grows from the canvas centre (scale 0→1) while turning
    /// one revolution, counter-clockwise or `reverse`d, over the old scene
    /// (N-System CDIBOverlap Rotate, DrawRotate 0x42BC50).
    SpinZoom {
        #[serde(default)]
        reverse: bool,
    },
    /// The new scene offset along `vector` (px) by a triangle wave of
    /// `count` round trips, uncovered pixels keeping the old scene;
    /// `damped` scales the offset by 1 − t/2; `stretch` grows the scene by
    /// the offset about its centre instead of moving it (N-System Bound,
    /// DrawBound 0x42CA60, modes 0/1 and +10).
    Bounce {
        count: u16,
        vector: [i16; 2],
        #[serde(default)]
        damped: bool,
        #[serde(default)]
        stretch: bool,
    },
    /// A perspective page flip over black: the old scene turns away about
    /// `axis` (0 vertical, 1 horizontal, 2 the view axis) through a quarter
    /// turn, then the new scene turns in; `focal` is the pinhole distance in
    /// px (N-System RotDoor, MoveRotDoor 0x42E000).
    DoorFlip { axis: u8, focal: u16 },
    /// The new scene appears in place inside a centred band that grows to
    /// the full canvas along the chosen `axes`; with `part`, the old scene's
    /// two halves slide apart with the band's edges instead of staying put
    /// (ExHibit TmAsyncDraw effects 18, 19 and 20).
    CentreReveal { axes: [bool; 2], #[serde(default)] part: bool },
    /// Ordered Bayer-4 fade in logical canvas pixels. This is a shared engine
    /// effect with an independent code, not an alias for a Siglus wipe type.
    OrderedDither {
        cell: [u32; 2],
        #[serde(default)]
        diagonal: bool,
        steps: u32,
    },
    /// A raw Siglus wipe type with its option list. Pattern types (5..=199)
    /// without `mask` use the original generated masks.
    Siglus {
        code: i32,
        #[serde(default)]
        options: Vec<i32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        mask: Option<String>,
    },
}
/// Siglus wipe speed modes 0-3.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Easing {
    /// Siglus speed mode 0.
    #[default]
    Linear,
    /// Mode 1: p².
    EaseIn,
    /// Mode 2: 1 − (1 − p)².
    EaseOut,
    /// Mode 3: smoothstep.
    Smooth,
    /// Quartic acceleration/deceleration for retained animation curves.
    EaseInQuart,
    EaseOutQuart,
    EaseInOutQuart,
    EaseOutInQuart,
    /// Engine-owned parameterized progress families, including overshooting
    /// spring/back curves and periodic/quantized envelopes.
    Progress { shape: crysirror_image::progress_curve::ProgressShape },
}
impl Easing {
    pub fn validate(self) -> Result<()> {
        if let Self::Progress { shape } = self { shape.validate()?; }
        Ok(())
    }
    /// Binary64 evaluation for integer envelope tables. The existing binary32
    /// sampling profile remains unchanged for retained scalar motion callers.
    pub fn apply_f64(self, raw: f64) -> f64 {
        use crysirror_image::progress_curve::{ProgressDirection, ProgressShape};
        let p = raw.clamp(0., 1.);
        match self {
            Self::Progress { shape: ProgressShape::Power { exponent, direction } }
                if exponent == 3. && matches!(direction, ProgressDirection::In | ProgressDirection::Out) => {
                let p = if direction == ProgressDirection::Out {1. - p} else {p};
                let cube = p * p * p;
                if direction == ProgressDirection::Out {1. - cube} else {cube}
            }
            Self::Progress { shape } => shape.apply(p),
            Self::Linear => p,
            Self::EaseIn => p * p,
            Self::EaseOut => 1. - (1. - p) * (1. - p),
            Self::Smooth => p * p * (3. - 2. * p),
            Self::EaseInQuart => p * p * p * p,
            Self::EaseOutQuart => {let p=1. - p; 1. - p * p * p * p},
            Self::EaseInOutQuart => if p < 0.5 { 8. * p.powi(4) } else { 1. - (-2. * p + 2.).powi(4) / 2. },
            Self::EaseOutInQuart => if p < 0.5 { (1. - (1. - 2. * p).powi(4)) / 2. } else { 0.5 + (2. * p - 1.).powi(4) / 2. },
        }
    }
    /// siglus_rs `runtime/wipe.rs::eased_progress`.
    pub fn apply(self, raw: f32) -> f32 {
        let p = raw.clamp(0., 1.);
        match self {
            Easing::Progress { shape } => shape.apply(f64::from(p)) as f32,
            Easing::Linear => p,
            Easing::EaseIn => p * p,
            Easing::EaseOut => 1. - (1. - p) * (1. - p),
            Easing::Smooth => p * p * (3. - 2. * p),
            Easing::EaseInQuart => p.powi(4),
            Easing::EaseOutQuart => 1. - (1. - p).powi(4),
            Easing::EaseInOutQuart => if p < 0.5 {8. * p.powi(4)}else{1. - (-2. * p + 2.).powi(4) / 2.},
            Easing::EaseOutInQuart => if p < 0.5 {(1. - (1. - 2. * p).powi(4)) / 2.}else{0.5 + (2. * p - 1.).powi(4) / 2.},
        }
    }
}
/// Transition codes implemented by shared GPU pipelines. Engine-owned effects
/// use their own range; Siglus page curls (300/301) remain unsupported.
pub fn transition_code_supported(code: i32) -> bool {
    matches!(code, 0..=2 | 5..=199 | 200 | 210..=215 | 220 | 221 | 230 | 231 | 240..=243 | 900 | 901 | 910..=913 | ORDERED_DITHER_TRANSITION_CODE | BYTE_RULE_TRANSITION_CODE | PIXEL_STRETCH_TRANSITION_CODE)
}
pub const PIXEL_STRETCH_TRANSITION_CODE: i32 = 1002;
pub const BYTE_RULE_TRANSITION_CODE: i32 = 1001;
pub const ORDERED_DITHER_TRANSITION_CODE: i32 = 1000;
/// Types whose mask comes from `wipe_mask::generate` when none is given.
pub fn transition_code_uses_generated_mask(code: i32) -> bool {
    (5..200).contains(&code) && code != 50
}
impl TransitionSpec {
    /// (code, 16 options, explicit mask asset).
    pub fn resolve(&self) -> (i32, [i32; 16], Option<String>) {
        let mut o = [0; 16];
        match &self.effect {
            TransitionEffect::Crossfade => (0, o, None),
            TransitionEffect::PixelStretch { canvas, axes, shrink_outgoing, .. } => {
                o[1] = canvas[0] as i32;
                o[2] = canvas[1] as i32;
                o[3] = i32::from(axes[0]);
                o[4] = i32::from(axes[1]);
                o[5] = i32::from(*shrink_outgoing);
                (PIXEL_STRETCH_TRANSITION_CODE, o, None)
            }
            TransitionEffect::ByteRule { asset, invert, soft, .. } => {
                o[1] = i32::from(*invert);
                o[2] = i32::from(*soft);
                (BYTE_RULE_TRANSITION_CODE, o, Some(asset.clone()))
            }
            TransitionEffect::Mask { asset, fade, vague } => {
                o[0] = i32::from(*fade);
                o[1] = vague.map_or(0, i32::from);
                (900, o, Some(asset.clone()))
            }
            TransitionEffect::Slide { direction } => {
                o[0] = i32::from(*direction);
                o[1] = 1;
                o[2] = 1;
                (200, o, None)
            }
            TransitionEffect::Mosaic { size } => {
                o[0] = *size as i32;
                (230, o, None)
            }
            TransitionEffect::SpinZoom { reverse } => {
                o[0] = i32::from(*reverse);
                (910, o, None)
            }
            TransitionEffect::Bounce { count, vector, damped, stretch } => {
                o[0] = i32::from(*count);
                o[1] = i32::from(vector[0]);
                o[2] = i32::from(vector[1]);
                o[3] = i32::from(*damped);
                o[4] = i32::from(*stretch);
                (911, o, None)
            }
            TransitionEffect::DoorFlip { axis, focal } => {
                o[0] = i32::from(*axis);
                o[1] = i32::from(*focal);
                (912, o, None)
            }
            TransitionEffect::CentreReveal { axes, part } => {
                o[0] = i32::from(axes[0]);
                o[1] = i32::from(axes[1]);
                o[2] = i32::from(*part);
                (913, o, None)
            }
            TransitionEffect::OrderedDither {
                cell,
                diagonal,
                steps,
            } => {
                o[0] = cell[0] as i32;
                o[1] = cell[1] as i32;
                o[2] = i32::from(*diagonal);
                o[3] = *steps as i32;
                (ORDERED_DITHER_TRANSITION_CODE, o, None)
            }
            TransitionEffect::Siglus {
                code,
                options,
                mask,
            } => {
                for (d, s) in o.iter_mut().zip(options) {
                    *d = *s;
                }
                (*code, o, mask.clone())
            }
        }
    }
    pub fn validate(&self) -> Result<()> {
        let held_mask = self.duration_ms == u64::MAX
            && matches!(self.effect, TransitionEffect::ByteRule { numerator: 0, soft: false, .. });
        ensure!(
            (1..=600_000).contains(&self.duration_ms) || held_mask,
            "invalid transition duration"
        );
        match &self.effect {
            TransitionEffect::PixelStretch { canvas, axes, denominator, step_ms, .. } => {
                ensure!(canvas.iter().all(|d|(1..=16384).contains(d)) && axes.iter().any(|v|*v) && *denominator>0 && *step_ms>0,"invalid pixel stretch");
            }
            TransitionEffect::ByteRule { asset, denominator, step_ms, .. } => {
                VfsPath::new(Mount::Asset, asset).map_err(|e| anyhow::anyhow!("{e}"))?;
                ensure!(*denominator > 0 && *step_ms > 0, "byte rule transition clock");
            }
            TransitionEffect::Mask { asset, fade, vague } => {
                ensure!(*fade <= 8 && !asset.is_empty(), "invalid mask transition");
                ensure!(vague.is_none_or(|v| (1..=4096).contains(&v)), "mask vague 1..=4096");
            }
            TransitionEffect::Slide { direction } => {
                ensure!(*direction < 4, "slide direction 0..=3")
            }
            TransitionEffect::Mosaic { size } => {
                ensure!((1..=1024).contains(size), "mosaic size 1..=1024")
            }
            TransitionEffect::SpinZoom { .. } => {}
            TransitionEffect::Bounce { count, .. } => ensure!(*count <= 1024, "bounce count 0..=1024"),
            TransitionEffect::DoorFlip { axis, focal } => {
                ensure!(*axis < 3 && *focal >= 1, "door flip axis 0..=2, focal >= 1")
            }
            TransitionEffect::CentreReveal { axes, part } => {
                ensure!(axes.iter().any(|v| *v), "centre reveal needs an axis");
                ensure!(!*part || axes[0] != axes[1], "centre reveal parts along one axis");
            }
            TransitionEffect::OrderedDither { cell, steps, .. } => {
                ensure!(
                    cell.iter().all(|v| (1..=8192).contains(v)) && (1..=65_536).contains(steps),
                    "ordered dither cell/step limits"
                );
            }
            TransitionEffect::Siglus {
                code,
                options,
                mask,
            } => {
                ensure!(
                    transition_code_supported(*code) && !matches!(*code, ORDERED_DITHER_TRANSITION_CODE | BYTE_RULE_TRANSITION_CODE | PIXEL_STRETCH_TRANSITION_CODE),
                    "Siglus wipe type {code} is not supported by the compositor"
                );
                ensure!(
                    options.len() <= 15,
                    "at most 15 Siglus wipe options (slot 15 is the seed)"
                );
                ensure!(
                    mask.as_ref().map_or(true, |m| !m.is_empty()),
                    "empty mask asset"
                );
            }
            TransitionEffect::Crossfade => {}
        }
        Ok(())
    }
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ActiveTransition {
    pub owner: u32,
    pub serial: u64,
    pub spec: TransitionSpec,
    pub elapsed_ms: u64,
}
/// What the renderer needs for this frame's transition.
#[derive(Clone, Debug, PartialEq)]
pub struct TransitionFrame {
    pub owner: u32,
    /// Changes for every started transition; the renderer freezes the
    /// previously presented frame when it sees a new serial.
    pub serial: u64,
    pub code: i32,
    pub options: [i32; 16],
    pub progress: f32,
    pub mask: Option<String>,
    pub generated_mask: bool,
}
pub fn rect_valid(rect: [f32; 4]) -> bool {
    rect.iter().all(|v| v.is_finite() && v.abs() <= 1_000_000.)
        && rect[2] > 0.
        && rect[3] > 0.
        && rect[2] <= 16384.
        && rect[3] <= 16384.
}
pub fn intersect(a: [f32; 4], b: [f32; 4]) -> Option<[f32; 4]> {
    let x = a[0].max(b[0]);
    let y = a[1].max(b[1]);
    let r = (a[0] + a[2]).min(b[0] + b[2]);
    let d = (a[1] + a[3]).min(b[1] + b[3]);
    (r > x && d > y).then_some([x, y, r - x, d - y])
}
fn viewport_clip_valid(rect: [f32; 4]) -> bool {
    rect.iter().all(|v| v.is_finite())
        && rect[2] >= 0.
        && rect[3] >= 0.
        && (rect[0] + rect[2]).is_finite()
        && (rect[1] + rect[3]).is_finite()
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum LayerCommand {
    /// Allocate or replace mutable backing for an existing owned drawable.
    CreateRenderTarget {
        id: u32,
        spec: render_target::RenderTargetSpec,
        /// Reset source UV/crop/sampling while preserving pose and motion.
        #[serde(default)]
        reset_view: bool,
    },
    /// Redirect this drawable into a retained target; None restores the frame.
    SetOutput { id: u32, target: Option<u32> },
    /// Replace bitmap geometry instances without replacing image, pose tracks,
    /// source crop, camera or target ownership. None removes all instances.
    SetPoseCopies {id:u32,copies:Option<Arc<pose_copies::PoseCopies>>},
    /// Advance this client's automatic motion, reveal and transition clocks.
    /// Other clients, physical input, external producers and global time stay
    /// on their own clocks. Bounded to one day per admitted operation.
    AdvanceTime { delta_ms: u64 },
    /// Pause/resume a retained subtree without cancelling its clock state.
    SetClockPaused {id:u32,paused:bool},
    /// Atomically retarget every live owned Image paint using one immutable
    /// generation. Frozen Snapshot paints and other clients retain their leases.
    RebindImage {from:String,to:String},
    /// Create an owner-scoped incremental channel sequence on an existing node.
    BeginSequence {id:u32,spec:queued::SequenceSpec},
    /// Mutate or advance retained banked queues; Advance uses exact receipts.
    Sequence {id:u32,operation:queued::SequenceOperation},
    ///Register an external procedural producer; query MotionStatus for its
    ///fresh generation before admitting worker samples. No code is hosted.
    BeginExternalMotion {
        id: u32,
        driver: u32,
    },
    ///Publish one consecutive producer revision. Pose changes can share this
    ///atomic Layer batch; stale results roll back every operation in the batch.
    CommitExternalMotion {
        id: u32,
        driver: u32,
        stamp: ExternalMotionStamp,
        complete: bool,
        #[serde(default)]
        pose: Option<ExternalMotionPose>,
    },
    ///Request the real producer's skip branch, without fabricating an endpoint.
    RequestExternalMotionSkip {
        id: u32,
        driver: u32,
        #[serde(with = "crate::input_buffer::exact_u64")]
        generation: u64,
    },
    ///Retire the producer capability, invalidating outstanding worker samples.
    RemoveExternalMotion {
        id: u32,
        driver: u32,
        #[serde(with = "crate::input_buffer::exact_u64")]
        generation: u64,
    },
    ///Change rectangle geometry while preserving other motion/producer state.
    SetRect {
        id: u32,
        rect: [f32; 4],
    },
    /// Stable finite floating depth within order major buckets; inherited by
    /// descendants. None returns this node to ordinary ordering in its scope.
    SetDepth {
        id: u32,
        depth: Option<f32>,
    },
    /// Start or replace one local scalar track on an owned layer.
    BeginMotion {
        id: u32,
        track: MotionTrackSpec,
    },
    /// Advance an external track in its caller-declared clock units.
    SetMotionElapsed {
        id: u32,
        property: MotionProperty,
        elapsed: u64,
    },
    /// Cancel selected/all tracks, optionally applying their final values.
    EndMotion {
        id: u32,
        #[serde(default)]
        property: Option<MotionProperty>,
        #[serde(default)]
        finish: bool,
    },
    /// Change an existing Solid paint without replacing its layer or cancelling
    /// unrelated motion. Other paint kinds fail explicitly.
    SetSolidColor {
        id: u32,
        color: [u8; 4],
    },
    /// Replace paint while retaining layer geometry and motion/sequence state.
    /// Non-image paints clear image-only sampling and UV crop state.
    SetPaint {
        id: u32,
        paint: Paint,
    },
    Put {
        layer: LayerSpec,
    },
    Remove {
        id: u32,
    },
    /// Reparent an owned node without cancelling its retained motion or paint.
    SetParent {
        id: u32,
        parent: Option<u32>,
    },
    SetTransform {
        id: u32,
        transform: SpriteTransform,
    },
    SetVisible {
        id: u32,
        visible: bool,
    },
    /// Complete a positioned text run through the engine clock/state service.
    CompleteReveal {
        id: u32,
    },
    SetOpacity {
        id: u32,
        opacity: u8,
    },
    /// Change composition without replacing paint, hierarchy or motion.
    SetBlend {
        id: u32,
        blend: Blend,
    },
    SetOrder {
        id: u32,
        order: [i32; 2],
    },
    SetClip {
        id: u32,
        clip: Option<[f32; 4]>,
    },
    /// Set an inherited render-target clip, preserving geometry and motion.
    SetViewportClip {
        id: u32,
        clip: Option<[f32; 4]>,
    },
    /// Change own source geometry/UV crop without touching children or motion.
    SetSourceCrop {
        id: u32,
        crop: Option<[f32; 4]>,
    },
    ///Update positioned-glyph clips without replacing paint or canceling motion.
    SetGlyphCrops {id:u32,crops:Vec<Option<[f32;4]>>},
    SetFilter {
        id: u32,
        filter: Option<LayerFilter>,
    },
    /// Drive a puppet layer (ADR 0029).
    Puppet {
        id: u32,
        command: PuppetCommand,
    },
    /// Start a screen transition owned by this client.
    Transition {
        transition: TransitionSpec,
    },
    /// Crossfade two equally sized sibling subtrees using isolated engine targets;
    /// with `rule`, each pixel's progress follows a grayscale rule image.
    BeginCrossfade {
        id: u32,
        source: u32,
        duration_ms: u64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        rule: Option<RuleWipe>,
        /// Driven by `SetCrossfadeElapsed` instead of the engine clock.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        external: bool,
    },
    /// Engine-owned blur or processed-rule transition over isolated subtrees.
    BeginCrossfadeEffect {
        id: u32,
        source: u32,
        duration_ms: u64,
        effect: SubtreeTransitionEffect,
        #[serde(default)]
        external: bool,
    },
    /// Progress of an `external` crossfade, in ms of its duration.
    SetCrossfadeElapsed {
        id: u32,
        elapsed_ms: u64,
    },
    /// Release a subtree transition after observing completion or cancellation.
    EndCrossfade {
        id: u32,
    },
    /// Finish this client's transition immediately (skip).
    EndTransition,
}
impl LayerSystem {
    /// Commit accepted frame ordering history at the exclusive owner boundary.
    /// Intermediate SetDepth calls and frame extraction never advance history.
    pub fn commit_frame_order(&mut self) -> Result<()> {
        self.depth_orders.commit(&self.clients)
    }
    /// Explicit local depth (an inherited scope is visible in frame keys).
    pub fn depth(&self, client: ClientId, id: u32) -> Result<Option<f32>> {
        ensure!(self.get(client, id).is_some(), "layer depth target missing");
        Ok(self.depth_orders.get(client.0, id))
    }
    pub(super) fn depth_key(&self, client: u32, id: u32) -> Result<Option<DepthOrderKey>> {
        Ok(self.depth_orders.keys(&self.clients)?.remove(&(client, id)))
    }
    /// Inspect the same client-scoped logical node used by render extraction.
    /// Owner-scoped retained motion state; an unknown layer is an error.
    pub fn motion_status(&self, client: ClientId, id: u32) -> Result<MotionStatus> {
        ensure!(self.get(client, id).is_some(), "motion layer missing");
        Ok(self.motions.status(client.0, id))
    }
    pub fn sequence_status(&self,client:ClientId,id:u32)->Result<Option<queued::SequenceStatus>>{
        ensure!(self.get(client,id).is_some(),"sequence layer missing");Ok(self.sequences.status(client.0,id))
    }
    /// Preview a dependency-bearing queue update without changing this owner.
    pub fn sequence_preview(&self,client:ClientId,id:u32,rate:f32,fast:bool)->Result<Option<queued::SequenceStatus>> {
        ensure!(self.get(client,id).is_some(),"sequence layer missing");self.sequences.preview(client.0,id,rate,fast)
    }
    /// Freeze this owner's painter prefix without including later payloads.
    /// Required ancestors remain as transparent transform/clip carriers.
    pub fn prefix_snapshot_specs(
        &self,
        client: ClientId,
        order_exclusive: [i32; 2],
    ) -> Result<Vec<LayerSpec>> {
        ensure!(!self.targets.allocations.keys().any(|(owner,_)| *owner == client.0), "prefix capture of persistent targets requires pixel readback");
        ensure!(
            self.transition.as_ref().is_none_or(|t| t.owner != client.0),
            "prefix capture during screen transition requires its explicit composition scope"
        );
        ensure!(
            self.crossfades.get(&client.0).is_none_or(|f| f.is_empty()),
            "prefix capture of active subtree crossfade requires an isolated scope"
        );
        ensure!(
            !self
                .depth_orders
                .keys(&self.clients)?
                .keys()
                .any(|(owner, _)| *owner == client.0),
            "prefix capture with remapped depth ordering requires an explicit depth scope"
        );
        let Some(owner) = self.clients.get(&client.0) else {
            return Ok(Vec::new());
        };
        let selected = owner
            .values()
            .filter(|spec| spec.order < order_exclusive)
            .map(|spec| spec.id)
            .collect::<BTreeSet<_>>();
        let mut required = selected.clone();
        for &id in &selected {
            let mut parent = owner[&id].parent;
            let mut depth = 0;
            while let Some(id) = parent {
                ensure!(depth <= owner.len(), "prefix capture parent cycle");
                let spec = owner.get(&id).context("prefix capture parent missing")?;
                required.insert(id);
                parent = spec.parent;
                depth += 1;
            }
        }
        let suppressed=self.sequences.suppressed_layers(client.0);
        let mut layers = Vec::with_capacity(required.len());
        for id in required {
            let mut spec = owner[&id].clone();
            if suppressed.contains(&id){spec.visible=false;}
            if !selected.contains(&id) {
                spec.paint = Paint::Solid { color: [0; 4] };
            } else {
                match &mut spec.paint {
                    Paint::GlyphRun { glyphs, reveal, .. } => {
                        if let Some(r) = reveal.take() {
                            glyphs.truncate(r.visible_count(glyphs.len()));
                        }
                    }
                    Paint::Puppet { .. } => {
                        bail!("prefix capture requires an immutable evaluated puppet mesh")
                    }
                    _ => {}
                }
            }
            layers.push(spec);
        }
        Ok(layers)
    }
    pub fn get(&self, client: ClientId, id: u32) -> Option<&LayerSpec> {
        self.clients.get(&client.0)?.get(&id)
    }
    /// Inspect an immutable owner-published dynamic mesh frame. This is CPU
    /// geometry/resource metadata, never a renderer or device pointer.
    pub fn dynamic_puppet_frame(
        &self,
        client: u32,
        id: u32,
    ) -> Option<&Arc<crysirror_puppet::PuppetFrame>> {
        self.dynamic_puppets
            .contains(&(client, id))
            .then(|| self.puppet_frames.get(&(client, id)))
            .flatten()
    }
    /// Whether removing this node would also affect a client-owned child.
    pub fn has_children(&self, client: ClientId, id: u32) -> bool {
        self.clients
            .get(&client.0)
            .is_some_and(|layers| layers.values().any(|layer| layer.parent == Some(id)))
    }
    /// Frozen static, visible subtree input for shared retained Canvas capture.
    /// The requested root is evaluated in its own local image space.
    /// Frozen specs of `root`'s visible subtree. An isolated crossfade inside
    /// it is captured at its nearest endpoint (not the blended intermediate).
    pub(crate) fn snapshot_subtree_specs(
        &self,
        client: ClientId,
        root: u32,
    ) -> Result<Vec<LayerSpec>> {
        ensure!(!self.targets.allocations.keys().any(|(owner,_)| *owner == client.0), "subtree capture of persistent targets requires pixel readback");
        let owner = self
            .clients
            .get(&client.0)
            .context("snapshot client missing")?;
        ensure!(owner.contains_key(&root), "snapshot layer {root} missing");
        // Native save UI may capture the foreground page while its back page
        // is the hidden input of a transition. The snapshot owns one endpoint
        // in the requested page's local coordinates, including when it is the
        // destination root itself.
        let root_fade = self.crossfade(client, root);
        let capture_root = root_fade
            .filter(|fade| fade.elapsed_ms * 2 >= fade.duration_ms)
            .map_or(root, |fade| fade.source);
        let excluded = root_fade
            .filter(|fade| capture_root == root && fade.source != root)
            .map(|fade| fade.source);
        let mut children: BTreeMap<u32, Vec<u32>> = BTreeMap::new();
        for (&id, layer) in owner {
            if let Some(parent) = layer.parent {
                children.entry(parent).or_default().push(id);
            }
        }
        let suppressed=self.sequences.suppressed_layers(client.0);
        let mut selected = BTreeSet::new();
        let mut stack = vec![(capture_root, 0usize)];
        let mut out = Vec::new();
        while let Some((id, depth)) = stack.pop() {
            let original = &owner[&id];
            if id != capture_root && (Some(id) == excluded || !original.visible || suppressed.contains(&id)) {
                continue;
            }
            ensure!(depth < 30, "snapshot subtree depth budget");
            ensure!(selected.insert(id), "snapshot subtree cycle");
            ensure!(selected.len() <= 4096, "snapshot subtree node budget");
            let mut layer = original.clone();
            let (paint,operation)=coverage::payload(owner,&layer.paint,true)?;
            layer.paint=match operation {
                coverage::Operation::None=>paint,
                coverage::Operation::Write=>Paint::CoverageWrite{paint:Box::new(paint)},
                coverage::Operation::Reset{value}=>Paint::CoverageReset{value},
            };
            if id == capture_root {
                layer.parent = None;
                layer.rect[0] = 0.;
                layer.rect[1] = 0.;
                let lens=layer.transform.canvas_projection;
                layer.transform = SpriteTransform::default();
                if let Some(lens)=lens {layer.transform.canvas_projection=Some(lens);layer.transform.z=lens.plane;}
                layer.visible = true;
                layer.opacity = if suppressed.contains(&id){0}else{255};
            }
            ensure!(
                matches!(layer.blend, Blend::Normal | Blend::Add | Blend::Subtract | Blend::Multiply | Blend::Screen | Blend::Atop | Blend::AtopMultiply | Blend::AtopScreen | Blend::AtopCopy | Blend::DestinationIn | Blend::DestinationOut | Blend::Opaque | Blend::StoredByte { .. }),
                "snapshot layer blend is unsupported"
            );
            if let Some(frame) = self.puppet_frames.get(&(client.0, id)) {
                let tint = match &layer.paint {
                    Paint::Puppet { tint, .. } | Paint::Mesh { tint, .. } => *tint,
                    _ => [255; 4],
                };
                layer.paint = Paint::Mesh {
                    frame: frame.clone(),
                    tint,
                };
                layer.paint.validate()?;
            } else {
                ensure!(
                    !matches!(layer.paint, Paint::Puppet { .. })
                        && !self.dynamic_puppets.contains(&(client.0, id)),
                    "snapshot puppet frame has not completed owner publication"
                );
            }
            if matches!(&layer.paint, Paint::Snapshot { layers, .. }
                if 1 + snapshot_nesting(layers) >= MAX_SNAPSHOT_NESTING) {
                // Capturing the subtree adds another isolated render target.
                // Compact an already-full bitmap before wrapping it, retaining
                // the original live layer and the normal snapshot budget.
                layer.paint = crate::canvas::flatten_snapshot(&layer.paint)
                    .context("snapshot nesting budget")?;
            }
            ensure!(
                layer.paint.glyph_reveal_status().is_none_or(|r| r.complete),
                "snapshot of dynamic glyph reveal is unsupported"
            );
            if let Some(ids) = children.get(&id).filter(|_|!suppressed.contains(&id)) {
                // Partial group alpha is isolated after the complete visible
                // tree (and any transition endpoint) is frozen.
                stack.extend(ids.iter().map(|child| (*child, depth + 1)));
            }
            out.push(layer);
        }
        if out.iter().any(|layer| layer.viewport_clip.is_some()) {
            let by_id = owner.iter().map(|(id, layer)| (*id, layer)).collect();
            let inverse = viewport_clip::inverse_to_root(capture_root, &by_id)?;
            viewport_clip::rebase(&mut out, inverse)?;
        }
        // An active isolated composition wholly inside the captured subtree is
        // frozen at its nearest endpoint (before below half progress, else the
        // source in the destination's place). One crossing the root fails.
        for (id, fade) in self.crossfades.get(&client.0).into_iter().flatten() {
            if *id == root { continue; }
            let inside = |n: u32| selected.contains(&n) && n != capture_root;
            if inside(*id) && inside(fade.source) {
                let before = fade.elapsed_ms * 2 < fade.duration_ms;
                let drop = descendants_of(&out, if before { fade.source } else { *id });
                let dest_rect = owner[id].rect;
                let dest_visible = owner[id].visible;
                out.retain(|l| !drop.contains(&l.id));
                if !before {
                    if let Some(src) = out.iter_mut().find(|l| l.id == fade.source) {
                        src.rect[0] = dest_rect[0];
                        src.rect[1] = dest_rect[1];
                        src.visible = dest_visible;
                    }
                }
                continue;
            }
            // A composition strictly above the root blends the captured result
            // later, so it cannot change the captured subtree's own pixels.
            ensure!(
                !selected.contains(id) && !selected.contains(&fade.source),
                "snapshot of active composite is unsupported (root {root}, destination {id}, source {})",
                fade.source
            );
        }
        self.depth_orders
            .freeze(client.0, &self.clients, &mut out)?;
        snapshot_opacity::isolate(&mut out)?;
        if capture_root != root {
            for layer in &mut out {
                if layer.id == capture_root {
                    layer.id = root;
                }
                if layer.parent == Some(capture_root) {
                    layer.parent = Some(root);
                }
            }
        }
        out.sort_by_key(|layer| {
            (
                layer.order,
                layer.tie_order.unwrap_or(u64::from(layer.id)),
                layer.id,
            )
        });
        Ok(out)
    }
    /// Apply atomically. Commands mutate in place while an undo journal keeps
    /// the original value of every touched layer (and a copy of the small side
    /// state); an error restores them. Only touched layers are re-validated.
    fn side_state(&self) -> SideState {
        (
            self.crossfades.clone(),
            self.puppets.clone(),
            self.puppet_frames.clone(),
            self.dynamic_puppets.clone(),
            self.transition.clone(),
            self.transition_serial,
            self.motions.clone(),
            self.sequences.clone(),
            self.depth_orders.clone(),
            self.targets.clone(),
        )
    }
    /// Run `f` as one atomic unit over several `apply_batch` calls without
    /// cloning the layer tree: on error every layer the calls touched and the
    /// side state are restored. A nested transaction that succeeds folds its
    /// originals into the enclosing one.
    pub fn transaction<T>(&mut self, f: impl FnOnce(&mut Self) -> Result<T>) -> Result<T> {
        self.txn.0.push(LayerTxn {
            journal: BTreeMap::new(),
            owners: self.clients.keys().copied().collect(),
            side: self.side_state(),
        });
        let depth = self.txn.0.len();
        let result = f(self);
        ensure!(self.txn.0.len() == depth, "layer transaction stack");
        let txn = self.txn.0.pop().expect("transaction state");
        if result.is_ok() {
            if let Some(outer) = self.txn.0.last_mut() {
                for (key, original) in txn.journal {
                    outer.journal.entry(key).or_insert(original);
                }
            }
        } else {
            self.child_index.clear();
            for ((client, id), original) in txn.journal {
                let owner = self.clients.entry(client).or_default();
                match original {
                    Some(spec) => owner.insert(id, spec),
                    None => owner.remove(&id),
                };
            }
            self.clients
                .retain(|client, owner| txn.owners.contains(client) || !owner.is_empty());
            (
                self.crossfades,
                self.puppets,
                self.puppet_frames,
                self.dynamic_puppets,
                self.transition,
                self.transition_serial,
                self.motions,
                self.sequences,
                self.depth_orders,
                self.targets,
            ) = txn.side;
        }
        result
    }
    pub fn apply_batch(&mut self, client: ClientId, commands: &[LayerCommand]) -> Result<()> {
        self.apply_batch_inner(client, commands, true)
    }

    /// Canvas presentation roots are rebuilt as one atomic unit. A transition
    /// can reference several of those roots, so check it after the whole rebuild.
    pub(super) fn rebuild_presentations(&mut self, rebuild: impl FnOnce(&mut Self) -> Result<()>) -> Result<()> {
        self.transaction(|layers| {
            rebuild(layers)?;
            layers.validate_crossfades()
        })
    }

    pub(super) fn apply_presentation_batch(&mut self, client: ClientId, commands: &[LayerCommand]) -> Result<()> {
        self.apply_batch_inner(client, commands, false)
    }

    fn apply_batch_inner(&mut self, client: ClientId, commands: &[LayerCommand], validate_crossfades: bool) -> Result<()> {
        ensure!(commands.len() <= 4096, "layer command limit");
        let side = self.side_state();
        let had_owner = self.clients.contains_key(&client.0);
        let mut journal: BTreeMap<u32, Option<LayerSpec>> = BTreeMap::new();
        let result = self
            .apply_in_place(client, commands, &mut journal)
            .and_then(|()| {
                if !commands.is_empty() { self.targets.advance(); }
                self.sync_puppets();
                self.validate_touched(client, journal.keys().copied())?;
                if validate_crossfades {
                    self.validate_crossfades()?;
                }
                Ok(())
            });
        if let Err(e) = result {
            self.child_index.remove(&client.0);
            let owner = self.clients.entry(client.0).or_default();
            for (id, original) in journal {
                match original {
                    Some(spec) => owner.insert(id, spec),
                    None => owner.remove(&id),
                };
            }
            if !had_owner && owner.is_empty() {
                self.clients.remove(&client.0);
            }
            (
                self.crossfades,
                self.puppets,
                self.puppet_frames,
                self.dynamic_puppets,
                self.transition,
                self.transition_serial,
                self.motions,
                self.sequences,
                self.depth_orders,
                self.targets,
            ) = side;
            return Err(e);
        }
        if let Some(txn) = self.txn.0.last_mut() {
            for (id, original) in journal {
                txn.journal.entry((client.0, id)).or_insert(original);
            }
        }
        Ok(())
    }
    fn apply_in_place(
        &mut self,
        client: ClientId,
        commands: &[LayerCommand],
        journal: &mut BTreeMap<u32, Option<LayerSpec>>,
    ) -> Result<()> {
        let staged = self;
        // Each owner index is built on its first Remove and kept current across
        // batches; one Canvas edit must not rescan thousands of unrelated nodes.
        for command in commands {
            match command {
                LayerCommand::CreateRenderTarget { id, spec, reset_view } => {
                    ensure!(staged.crossfades.get(&client.0).is_none_or(|fades|fades.is_empty()), "render target allocation during isolated crossfade requires its explicit target scope");
                    let layer = staged.get(client, *id).context("render target layer missing")?;
                    ensure!(matches!(layer.paint, Paint::Solid {..} | Paint::Image {..} | Paint::Group {..}), "render target requires bitmap paint");
                    staged.targets.create(client.0, *id, spec.clone())?;
                    if *reset_view {
                        let layer=staged.clients.get_mut(&client.0).and_then(|owner|owner.get_mut(id)).context("render target view owner missing")?;
                        journal.entry(*id).or_insert_with(||Some(layer.clone()));
                        layer.uv=None;
                        layer.sampling=ImageSampling::default();
                        layer.source_crop=None;
                    }
                    continue;
                }
                LayerCommand::SetOutput { id, target } => {
                    let layer = staged.get(client, *id).context("render output layer missing")?;
                    ensure!(matches!(layer.paint, Paint::Solid {..} | Paint::Image {..} | Paint::GlyphRun {..} | Paint::Text {..} | Paint::Group {..} | Paint::ProjectedMesh {..} | Paint::Mesh {..}), "render output requires a bitmap, text or mesh drawable");
                    if let Some(target) = target {
                        ensure!(staged.targets.allocations.contains_key(&(client.0, *target)), "owned render output target missing");
                        staged.targets.outputs.insert((client.0, *id), *target);
                    } else {
                        staged.targets.outputs.remove(&(client.0, *id));
                    }
                    continue;
                }
                LayerCommand::AdvanceTime { delta_ms } => {
                    ensure!(*delta_ms <= 86_400_000, "layer clock advance limit");
                    if let Some(owner) = staged.clients.get(&client.0) {
                        for (&id, layer) in owner {
                            journal.entry(id).or_insert_with(|| Some(layer.clone()));
                        }
                    }
                    staged.advance_owner_time(client, *delta_ms);
                    continue;
                }
                LayerCommand::SetParent { id, parent } => {
                    if let Some(parent) = parent {
                        ensure!(*parent != *id && staged.get(client, *parent).is_some(), "owned layer parent missing or self-referential");
                    }
                    let layer = staged.clients.get_mut(&client.0).and_then(|owner| owner.get_mut(id)).context("reparent layer missing")?;
                    journal.entry(*id).or_insert_with(|| Some(layer.clone()));
                    layer.parent = *parent;
                    staged.child_index.remove(&client.0);
                    continue;
                }
                LayerCommand::RebindImage{from,to}=>{
                    crysirror_core::path::VfsPath::new(crysirror_core::path::Mount::Asset,from)?;
                    crysirror_core::path::VfsPath::new(crysirror_core::path::Mount::Asset,to)?;
                    if let Some(owner)=staged.clients.get_mut(&client.0){
                        for (id,layer) in owner.iter_mut(){
                            if matches!(&layer.paint,Paint::Image{asset,..} if asset==from){
                                ensure!(!staged.targets.allocations.contains_key(&(client.0,*id)), "rebind persistent target seed through explicit replacement");
                                journal.entry(*id).or_insert_with(||Some(layer.clone()));
                                if let Paint::Image{asset,..}=&mut layer.paint{*asset=to.clone();}
                            }
                        }
                    }
                    continue;
                },
                LayerCommand::BeginExternalMotion { id, .. }
                | LayerCommand::CommitExternalMotion { id, .. }
                | LayerCommand::RequestExternalMotionSkip { id, .. }
                | LayerCommand::RemoveExternalMotion { id, .. } => {
                    ensure!(
                        staged.get(client, *id).is_some(),
                        "external motion layer missing"
                    );
                    match command {
                        LayerCommand::BeginExternalMotion { id, driver } => {
                            staged.motions.external.begin(client.0, *id, *driver)?
                        }
                        LayerCommand::CommitExternalMotion {
                            id,
                            driver,
                            stamp,
                            complete,
                            pose,
                        } => {
                            if let Some(pose) = pose {
                                let layer = staged
                                    .clients
                                    .get_mut(&client.0)
                                    .unwrap()
                                    .get_mut(id)
                                    .unwrap();
                                journal.entry(*id).or_insert_with(|| Some(layer.clone()));
                                if let Some(rect) = pose.rect {
                                    layer.rect = rect;
                                }
                                if let Some(transform) = &pose.transform {
                                    layer.transform = transform.clone();
                                }
                                if let Some(offset) = &pose.offset {
                                    layer.transform.pose_offset = Some(offset.clone());
                                }
                                if let Some(opacity) = pose.opacity {
                                    layer.opacity = opacity;
                                }
                            }
                            staged
                                .motions
                                .external
                                .commit(client.0, *id, *driver, *stamp, *complete)?;
                        }
                        LayerCommand::RequestExternalMotionSkip {
                            id,
                            driver,
                            generation,
                        } => staged.motions.external.request_skip(
                            client.0,
                            *id,
                            *driver,
                            *generation,
                        )?,
                        LayerCommand::RemoveExternalMotion {
                            id,
                            driver,
                            generation,
                        } => staged
                            .motions
                            .external
                            .remove(client.0, *id, *driver, *generation)?,
                        _ => unreachable!(),
                    }
                    continue;
                }
                LayerCommand::SetSolidColor { id, color } => {
                    let layer = staged
                        .clients
                        .get_mut(&client.0)
                        .and_then(|o| o.get_mut(id))
                        .context("solid color layer missing")?;
                    ensure!(!staged.targets.allocations.contains_key(&(client.0, *id)), "mutate a render target through routed drawing or explicit replacement");
                    ensure!(
                        matches!(layer.paint, Paint::Solid { .. }),
                        "solid color requires Solid paint"
                    );
                    journal.entry(*id).or_insert_with(|| Some(layer.clone()));
                    if let Paint::Solid { color: stored } = &mut layer.paint {
                        *stored = *color;
                    }
                    continue;
                }
                LayerCommand::SetDepth { id, depth } => {
                    ensure!(
                        staged
                            .clients
                            .get(&client.0)
                            .is_some_and(|o| o.contains_key(id)),
                        "layer depth target missing"
                    );
                    staged.depth_orders.set(client.0, *id, *depth)?;
                    continue;
                }
                LayerCommand::SetPoseCopies {id,copies} => {
                    let layer=staged.clients.get_mut(&client.0).and_then(|o|o.get_mut(id)).context("pose copy owner layer missing")?;
                    if let Some(copies)=copies {copies.validate(&layer.paint)?;}
                    journal.entry(*id).or_insert_with(||Some(layer.clone()));
                    layer.pose_copies=copies.clone();
                    ensure!(staged.clients[&client.0].values().map(|s|s.pose_copies.as_ref().map_or(0,|c|c.poses.len())).sum::<usize>()<=4096,"client pose copy budget");
                    continue;
                }
                LayerCommand::BeginSequence {id,..}|LayerCommand::Sequence{id,..}=>{
                    ensure!(staged.get(client,*id).is_some(),"sequence owner layer missing");
                    let samples=match command{
                        LayerCommand::BeginSequence{spec,..}=>staged.sequences.begin(client.0,*id,spec.clone())?,
                        LayerCommand::Sequence{operation,..}=>staged.sequences.operate(client.0,*id,operation.clone())?,
                        _=>unreachable!(),
                    };
                    for(target,binding,value)in samples{
                        let layer=staged.clients.get_mut(&client.0).and_then(|owner|owner.get_mut(&target)).context("sequence bound layer missing")?;
                        journal.entry(target).or_insert_with(||Some(layer.clone()));
                        match binding{
                            queued::BindingTarget::FiniteGate=>{},
                            queued::BindingTarget::Motion{property}=>property.set_layer(layer,value),
                            queued::BindingTarget::ImageUv{origin,step,terminal_frame,..}=>{
                                if value>=0.||terminal_frame.is_some(){
                                    let frame=if value<0.{terminal_frame.unwrap() as f32}else{value.trunc()};
                                    let x=frame*step[0];let y=frame*step[1];
                                    let uv=[origin[0]+x,origin[1]+y,origin[2]+x,origin[3]+y];
                                    ensure!(uv.iter().all(|v|v.is_finite()),"sequence image UV overflow");layer.uv=Some(uv);
                                }
                            },
                            queued::BindingTarget::TexelImageUv{allocation,reference,source,step,terminal_frame,..}=>{
                                if value>=0.||terminal_frame.is_some(){
                                    let frame=if value<0.{terminal_frame.unwrap() as f32}else{value.trunc()};
                                    let shifted=[source[0]+frame*step[0],source[1]+frame*step[1],source[2]+frame*step[0],source[3]+frame*step[1]];
                                    if let Some(quad)=crop::texel_center_quad(allocation,reference,shifted,[0.,0.])? {
                                        layer.uv=Some(quad.uv);layer.rect[2]=quad.size[0];layer.rect[3]=quad.size[1];
                                    }
                                }
                            },
                            queued::BindingTarget::NineTapOffset{axis}=>{
                                if let Some(Distortion::NineTap{offset,..})=layer.filter.as_mut().and_then(|filter|filter.distortion.as_mut()){
                                    offset[usize::from(axis)]=value;
                                }
                            },
                        }
                    }
                    continue;
                }
                LayerCommand::BeginMotion { id, track } => {
                    let layer = staged
                        .clients
                        .get_mut(&client.0)
                        .and_then(|o| o.get_mut(id))
                        .context("motion layer missing")?;
                    journal.entry(*id).or_insert_with(|| Some(layer.clone()));
                    let current = track.property.layer_value(layer);
                    let value = staged.motions.begin(client.0, *id, track, current, true)?;
                    track.property.set_layer(layer, value);
                    continue;
                }
                LayerCommand::SetMotionElapsed {
                    id,
                    property,
                    elapsed,
                } => {
                    let layer = staged
                        .clients
                        .get_mut(&client.0)
                        .and_then(|o| o.get_mut(id))
                        .context("motion layer missing")?;
                    journal.entry(*id).or_insert_with(|| Some(layer.clone()));
                    let value = staged.motions.advance(client.0, *id, *property, *elapsed)?;
                    property.set_layer(layer, value);
                    continue;
                }
                LayerCommand::EndMotion {
                    id,
                    property,
                    finish,
                } => {
                    let layer = staged
                        .clients
                        .get_mut(&client.0)
                        .and_then(|o| o.get_mut(id))
                        .context("motion layer missing")?;
                    journal.entry(*id).or_insert_with(|| Some(layer.clone()));
                    for (p, value) in staged.motions.end(client.0, *id, *property, *finish)? {
                        p.set_layer(layer, value);
                    }
                    continue;
                }
                LayerCommand::BeginCrossfade {
                    id,
                    source,
                    duration_ms,
                    rule,
                    external,
                } => {
                    staged.begin_crossfade(
                        client,
                        *id,
                        *source,
                        *duration_ms,
                        rule.clone(),
                        *external,
                        false,
                    )?;
                    continue;
                }
                LayerCommand::BeginCrossfadeEffect {
                    id,
                    source,
                    duration_ms,
                    effect,
                    external,
                } => {
                    effect.validate()?;
                    staged.begin_crossfade(
                        client,
                        *id,
                        *source,
                        *duration_ms,
                        None,
                        *external,
                        effect.allows_self_source(),
                    )?;
                    staged
                        .crossfades
                        .get_mut(&client.0)
                        .unwrap()
                        .get_mut(id)
                        .unwrap()
                        .effect = Some(effect.clone());
                    continue;
                }
                LayerCommand::SetCrossfadeElapsed { id, elapsed_ms } => {
                    staged.set_crossfade_elapsed(client, *id, *elapsed_ms)?;
                    continue;
                }
                LayerCommand::EndCrossfade { id } => {
                    if let Some(fades) = staged.crossfades.get_mut(&client.0) {
                        fades.remove(id);
                    }
                    continue;
                }
                LayerCommand::Transition { transition } => {
                    transition.validate()?;
                    ensure!(
                        staged
                            .transition
                            .as_ref()
                            .map_or(true, |t| t.owner == client.0),
                        "another client owns the active transition"
                    );
                    staged.transition_serial += 1;
                    staged.transition = Some(ActiveTransition {
                        owner: client.0,
                        serial: staged.transition_serial,
                        spec: transition.clone(),
                        elapsed_ms: 0,
                    });
                    continue;
                }
                LayerCommand::Puppet { id, command } => {
                    command.validate()?;
                    let layer = staged
                        .clients
                        .get(&client.0)
                        .and_then(|o| o.get(id))
                        .context("layer missing")?;
                    let Paint::Puppet { asset, .. } = &layer.paint else {
                        bail!("layer {id} is not a puppet")
                    };
                    let asset = asset.clone();
                    let slot = staged
                        .puppets
                        .entry(client.0)
                        .or_default()
                        .entry(*id)
                        .or_default();
                    slot.asset = asset;
                    ensure!(
                        slot.pending.len() < 1024,
                        "too many pending puppet commands"
                    );
                    slot.pending.push(command.clone());
                    continue;
                }
                LayerCommand::EndTransition => {
                    ensure!(
                        staged
                            .transition
                            .as_ref()
                            .map_or(true, |t| t.owner == client.0),
                        "another client owns the active transition"
                    );
                    staged.transition = None;
                    continue;
                }
                _ => {}
            }
            let owner = staged.clients.entry(client.0).or_default();
            match command {
                LayerCommand::Put { layer } => {
                    if staged.targets.allocations.contains_key(&(client.0, layer.id)) {
                        ensure!(owner.get(&layer.id).is_some_and(|old| match (&old.paint,&layer.paint) {
                            (Paint::Solid{color:a},Paint::Solid{color:b})=>a==b,
                            (Paint::Image{asset:a,tint:at},Paint::Image{asset:b,tint:bt})=>a==b&&at==bt,
                            (Paint::Group{tint:a,add:aa},Paint::Group{tint:b,add:ba})=>a==b&&aa==ba,
                            _=>false,
                        }), "replace persistent target pixels explicitly");
                    }
                    // Snapshot payloads are immutable: checked once on entry,
                    // not on every revalidation.
                    if matches!(layer.paint, Paint::Snapshot { .. }) {
                        layer.paint.validate()?;
                    }
                    staged.motions.cancel(client.0, layer.id);
                    staged.sequences.cancel_owner(client.0,layer.id);
                    let previous = owner.insert(layer.id, layer.clone());
                    if let Some(index) = staged.child_index.get_mut(&client.0) {
                        if let Some(p) = previous.as_ref().and_then(|s| s.parent) {
                            if let Some(set) = index.get_mut(&p) {
                                set.remove(&layer.id);
                            }
                        }
                        if let Some(p) = layer.parent {
                            index.entry(p).or_default().insert(layer.id);
                        }
                    }
                    journal.entry(layer.id).or_insert(previous);
                }
                LayerCommand::Remove { id } => {
                    ensure!(owner.contains_key(id), "layer {id} missing for removal");
                    let index = staged.child_index.entry(client.0).or_insert_with(|| {
                        let mut index: BTreeMap<u32, BTreeSet<u32>> = BTreeMap::new();
                        for (id, s) in owner.iter() {
                            if let Some(p) = s.parent {
                                index.entry(p).or_default().insert(*id);
                            }
                        }
                        index
                    });
                    let mut remove = BTreeSet::from([*id]);
                    let mut stack = vec![*id];
                    while let Some(n) = stack.pop() {
                        for c in index.get(&n).into_iter().flatten() {
                            if remove.insert(*c) {
                                stack.push(*c);
                            }
                        }
                    }
                    staged.sequences.cancel(client.0,&remove);
                    for r in &remove {
                        staged.targets.remove(client.0, *r);
                        staged.depth_orders.remove(client.0, *r);
                        staged.motions.cancel(client.0, *r);
                        if let Some(spec) = owner.remove(r) {
                            if let Some(set) = spec.parent.and_then(|p| index.get_mut(&p)) {
                                set.remove(r);
                            }
                            journal.entry(*r).or_insert(Some(spec));
                        }
                        index.remove(r);
                    }
                    if let Some(fades) = staged.crossfades.get_mut(&client.0) {
                        fades.retain(|id, f| !remove.contains(id) && !remove.contains(&f.source));
                    }
                    staged
                        .dynamic_puppets
                        .retain(|(c, id)| *c != client.0 || !remove.contains(id));
                    staged
                        .puppet_frames
                        .retain(|(c, id), _| *c != client.0 || !remove.contains(id));
                }
                other => {
                    let id = match other {
                        LayerCommand::SetPaint { id, .. }
                        | LayerCommand::SetTransform { id, .. }
                        | LayerCommand::SetRect { id, .. }
                        | LayerCommand::SetVisible { id, .. }
                        | LayerCommand::SetClockPaused { id, .. }
                        | LayerCommand::CompleteReveal { id }
                        | LayerCommand::SetOpacity { id, .. }
                        | LayerCommand::SetBlend { id, .. }
                        | LayerCommand::SetOrder { id, .. }
                        | LayerCommand::SetClip { id, .. }
                        | LayerCommand::SetViewportClip { id, .. }
                        | LayerCommand::SetSourceCrop { id, .. }
                        | LayerCommand::SetGlyphCrops { id, .. }
                        | LayerCommand::SetFilter { id, .. } => id,
                        _ => unreachable!(),
                    };
                    let layer = owner.get_mut(id).with_context(|| format!("layer {id} missing"))?;
                    journal.entry(*id).or_insert_with(|| Some(layer.clone()));
                    match other {
                        LayerCommand::SetPaint {paint,..} => {
                            ensure!(!staged.targets.allocations.contains_key(&(client.0, *id)), "replace persistent target pixels explicitly");
                            paint.validate()?;
                            layer.paint=paint.clone();
                            if !matches!(paint,Paint::Image{..}) {
                                layer.sampling=ImageSampling::default();
                                layer.uv=None;
                            }
                        },
                        LayerCommand::SetRect { rect, .. } => layer.rect = *rect,
                        LayerCommand::SetTransform { transform, .. } => {
                            layer.transform = transform.clone()
                        }
                        LayerCommand::SetVisible { visible, .. } => layer.visible = *visible,
                        LayerCommand::SetClockPaused { paused, .. } => layer.clock_paused = *paused,
                        LayerCommand::CompleteReveal { .. } => match &mut layer.paint {
                            Paint::GlyphRun { reveal, .. } => {
                                if let Some(reveal) = reveal {
                                    reveal.forced_complete = true;
                                }
                            }
                            _ => bail!("reveal target is not a positioned glyph run"),
                        },
                        LayerCommand::SetOpacity { opacity, .. } => layer.opacity = *opacity,
                        LayerCommand::SetBlend { blend, .. } => layer.blend = *blend,
                        LayerCommand::SetOrder { order, .. } => layer.order = *order,
                        LayerCommand::SetClip { clip, .. } => layer.clip = *clip,
                        LayerCommand::SetViewportClip { clip, .. } => layer.viewport_clip = *clip,
                        LayerCommand::SetSourceCrop { crop, .. } => layer.source_crop = *crop,
                        LayerCommand::SetGlyphCrops {crops,..} => match &mut layer.paint {
                            Paint::GlyphRun {glyphs,..} => {
                                ensure!(glyphs.len()==crops.len(),"positioned glyph crop count");
                                for (glyph,crop) in glyphs.iter_mut().zip(crops){glyph.crop=*crop;}
                            }
                            _=>bail!("glyph crop target is not a positioned glyph run"),
                        },
                        LayerCommand::SetFilter { filter, .. } => layer.filter = filter.clone(),
                        _ => unreachable!(),
                    }
                }
            }
        }
        Ok(())
    }
    /// Keeps exactly one slot per puppet layer; a changed rig restarts it.
    fn sync_puppets(&mut self) {
        let clients = &self.clients;
        for (client, slots) in self.puppets.iter_mut() {
            slots.retain(|id, slot| {
                matches!(clients.get(client).and_then(|o| o.get(id)).map(|l| &l.paint),
                    Some(Paint::Puppet { asset, .. }) if *asset == slot.asset)
            });
        }
        for (client, owner) in &self.clients {
            for (id, layer) in owner {
                if let Paint::Puppet { asset, .. } = &layer.paint {
                    self.puppets
                        .entry(*client)
                        .or_default()
                        .entry(*id)
                        .or_insert_with(|| PuppetSlot {
                            asset: asset.clone(),
                            ..Default::default()
                        });
                }
            }
        }
        self.puppets.retain(|_, s| !s.is_empty());
        let puppets = &self.puppets;
        self.dynamic_puppets
            .retain(|(c, id)| clients.get(c).is_some_and(|s| s.contains_key(id)));
        let dynamic = &self.dynamic_puppets;
        self.puppet_frames.retain(|(c, id), _| {
            dynamic.contains(&(*c, *id)) || puppets.get(c).is_some_and(|s| s.contains_key(id))
        });
    }
    /// (client, layer id, rig asset) of every puppet layer.
    pub fn puppet_layers(&self) -> Vec<(u32, u32, String)> {
        self.puppets
            .iter()
            .flat_map(|(c, s)| s.iter().map(|(id, slot)| (*c, *id, slot.asset.clone())))
            .collect()
    }
    pub fn puppet_slot(&self, client: u32, id: u32) -> Option<&PuppetSlot> {
        self.puppets.get(&client)?.get(&id)
    }
    /// Stores the runtime's evaluation: new state, consumed commands, mesh.
    pub fn set_puppet(
        &mut self,
        client: u32,
        id: u32,
        state: crysirror_puppet::PuppetState,
        frame: Arc<crysirror_puppet::PuppetFrame>,
    ) -> Result<()> {
        let slot = self
            .puppets
            .get_mut(&client)
            .and_then(|s| s.get_mut(&id))
            .context("puppet layer missing")?;
        slot.state = Some(state);
        slot.pending.clear();
        self.puppet_frames.insert((client, id), frame);
        Ok(())
    }
    /// Validate and publish an engine puppet frame on an owned layer.
    /// The frame is derived state; no fake rig asset or VM renderer is needed.
    pub fn set_dynamic_puppet(
        &mut self,
        client: u32,
        id: u32,
        frame: Arc<crysirror_puppet::PuppetFrame>,
    ) -> Result<()> {
        frame.validate()?;
        ensure!(
            self.clients
                .get(&client)
                .is_some_and(|s| s.contains_key(&id)),
            "dynamic puppet layer missing"
        );
        ensure!(
            self.puppet_slot(client, id).is_none(),
            "static rig layer cannot also own a dynamic puppet"
        );
        self.dynamic_puppets.insert((client, id));
        self.puppet_frames.insert((client, id), frame);
        Ok(())
    }
    pub fn client_ids(&self) -> impl Iterator<Item = u32> + '_ {
        self.clients
            .keys()
            .copied()
            .chain(self.transition.as_ref().map(|t| t.owner))
    }
    pub fn transition(&self) -> Option<&ActiveTransition> {
        self.transition.as_ref()
    }
    /// Inspect the same client-scoped progress the renderer uses.
    pub fn reveal_status(&self, client: ClientId, id: u32) -> Option<GlyphRevealStatus> {
        self.clients
            .get(&client.0)?
            .get(&id)?
            .paint
            .glyph_reveal_status()
    }
    fn paused_clock_nodes(&self)->BTreeSet<(u32,u32)> {
        let mut paused=BTreeSet::new();
        for (&owner,layers) in &self.clients {
            let mut pending=layers.values().filter(|layer|layer.clock_paused).map(|layer|layer.id).collect::<Vec<_>>();
            if pending.is_empty() {continue;}
            let mut children=BTreeMap::<u32,Vec<u32>>::new();
            for (&id,layer) in layers {if let Some(parent)=layer.parent {children.entry(parent).or_default().push(id);}}
            while let Some(id)=pending.pop() {
                if paused.insert((owner,id)) {if let Some(ids)=children.get(&id) {pending.extend(ids.iter().copied());}}
            }
        }
        paused
    }
    /// Advance engine-owned text and transition clocks.
    fn advance_owner_time(&mut self, client: ClientId, delta_ms: u64) {
        let paused=self.paused_clock_nodes();
        for (owner, id, property, value) in self.motions.tick_owner_filtered(client.0, delta_ms,|id|paused.contains(&(client.0,id))) {
            if let Some(layer) = self.clients.get_mut(&owner).and_then(|o| o.get_mut(&id)) {
                property.set_layer(layer, value);
            }
        }
        if let Some(fades) = self.crossfades.get_mut(&client.0) {
            for (&id,fade) in fades.iter_mut().filter(|(_,f)| !f.external) {
                if paused.contains(&(client.0,id)) {continue;}
                fade.elapsed_ms = fade.elapsed_ms.saturating_add(delta_ms).min(fade.duration_ms);
            }
        }
        if let Some(owner) = self.clients.get_mut(&client.0) {
            for layer in owner.values_mut() {
                if paused.contains(&(client.0,layer.id)) {continue;}
                if let Paint::GlyphRun { glyphs, reveal: Some(reveal), .. } = &mut layer.paint {
                    reveal.advance(glyphs.len(), delta_ms);
                }
            }
        }
        if let Some(transition) = self.transition.as_mut().filter(|t| t.owner == client.0) {
            transition.elapsed_ms = transition.elapsed_ms.saturating_add(delta_ms);
            if transition.elapsed_ms >= transition.spec.duration_ms {
                self.transition = None;
            }
        }
    }
    /// Advance engine-owned text and transition clocks.
    pub fn tick(&mut self, delta_ms: u64) {
        self.targets.advance();
        let paused=self.paused_clock_nodes();
        for (owner, id, property, value) in self.motions.tick_filtered(delta_ms,|owner,id|paused.contains(&(owner,id))) {
            if let Some(layer) = self.clients.get_mut(&owner).and_then(|o| o.get_mut(&id)) {
                if let Some(txn) = self.txn.0.last_mut() {
                    txn.journal
                        .entry((owner, id))
                        .or_insert_with(|| Some(layer.clone()));
                }
                property.set_layer(layer, value);
            }
        }
        for (&owner,fades) in &mut self.crossfades {
          for (&id,fade) in fades.iter_mut().filter(|(_,f)|!f.external) {
            if paused.contains(&(owner,id)) {continue;}
            fade.elapsed_ms = fade
                .elapsed_ms
                .saturating_add(delta_ms)
                .min(fade.duration_ms);
          }
        }
        for (&owner,layers) in &mut self.clients {
          for (&id,layer) in layers {
            if paused.contains(&(owner,id)) {continue;}
            if let Paint::GlyphRun {
                glyphs,
                reveal: Some(reveal),
                ..
            } = &mut layer.paint
            {
                reveal.advance(glyphs.len(), delta_ms);
            }
          }
        }
        if let Some(t) = &mut self.transition {
            t.elapsed_ms = t.elapsed_ms.saturating_add(delta_ms);
            if t.elapsed_ms >= t.spec.duration_ms {
                self.transition = None;
            }
        }
    }
    pub fn transition_frame(&self) -> Option<TransitionFrame> {
        let t = self.transition.as_ref()?;
        let (code, mut options, mask) = t.spec.resolve();
        if let TransitionEffect::ByteRule { numerator, denominator, step_ms, .. } | TransitionEffect::PixelStretch { numerator, denominator, step_ms, .. } = &t.spec.effect {
            let steps = t.elapsed_ms / u64::from(*step_ms);
            options[0] = (steps * u64::from(*numerator) / u64::from(*denominator)).min(16384) as i32;
        }
        // Slot 15 is the per-wipe random seed (types 242/243 and random masks).
        options[15] = (t.serial as u32 as i32) & 0x7fff_ffff;
        let raw = t.elapsed_ms as f32 / t.spec.duration_ms as f32;
        Some(TransitionFrame {
            owner: t.owner,
            serial: t.serial,
            code,
            options,
            progress: t.spec.easing.apply(raw),
            generated_mask: mask.is_none() && transition_code_uses_generated_mask(code),
            mask,
        })
    }
    pub fn install(&mut self, client: ClientId, specs: &[LayerSpec]) -> Result<()> {
        let mut staged = self.clone();
        staged.child_index.remove(&client.0);
        let owner = staged.clients.entry(client.0).or_default();
        for s in specs {
            ensure!(
                owner.insert(s.id, s.clone()).is_none(),
                "duplicate layer id"
            );
        }
        if !specs.is_empty() { staged.targets.advance(); }
        staged.sync_puppets();
        staged.validate()?;
        *self = staged;
        Ok(())
    }
    /// Global invariants plus the layers a batch touched (still present).
    fn validate_touched(&self, client: ClientId, ids: impl Iterator<Item = u32>) -> Result<()> {
        self.sequences.validate(|owner,id|self.clients.get(&owner).is_some_and(|layers|layers.contains_key(&id)))?;
        if let Some(t) = &self.transition {
            t.spec.validate()?;
            ensure!(t.serial <= self.transition_serial, "transition serial");
        }
        ensure!(
            self.clients.len() <= 64
                && self.clients.values().map(BTreeMap::len).sum::<usize>() <= MAX_LAYERS,
            "layer count"
        );
        for (client, slots) in &self.puppets {
            for (id, slot) in slots {
                ensure!(
                    matches!(self.clients.get(client).and_then(|o| o.get(id)).map(|l| &l.paint),
                        Some(Paint::Puppet { asset, .. }) if *asset == slot.asset),
                    "puppet state without its puppet layer"
                );
                for c in &slot.pending {
                    c.validate()?;
                }
            }
        }
        if let Some(owner) = self.clients.get(&client.0) {
            ensure!(owner.values().map(|s|s.pose_copies.as_ref().map_or(0,|c|c.poses.len())).sum::<usize>()<=4096,"client pose copy budget");
            for id in ids {
                if let Some(s) = owner.get(&id) {
                    // Snapshot payloads were checked when they entered.
                    validate_layer(owner, id, s, false)?;
                }
            }
        }
        self.depth_orders.validate(&self.clients)?;
        self.targets.validate(&self.clients)?;
        Ok(())
    }
    /// Full validation, including frozen snapshot payloads (restore paths).
    pub fn validate(&self) -> Result<()> {
        self.validate_with(true)
    }
    fn validate_with(&self, snapshots: bool) -> Result<()> {
        self.sequences.validate(|owner,id|self.clients.get(&owner).is_some_and(|layers|layers.contains_key(&id)))?;
        self.motions.validate(true, |owner, id| {
            self.clients
                .get(&owner)
                .is_some_and(|o| o.contains_key(&id))
        })?;
        if let Some(t) = &self.transition {
            t.spec.validate()?;
            ensure!(t.serial <= self.transition_serial, "transition serial");
        }
        ensure!(
            self.clients.len() <= 64
                && self.clients.values().map(BTreeMap::len).sum::<usize>() <= MAX_LAYERS,
            "layer count"
        );
        for (client, slots) in &self.puppets {
            for (id, slot) in slots {
                ensure!(
                    matches!(self.clients.get(client).and_then(|o| o.get(id)).map(|l| &l.paint),
                        Some(Paint::Puppet { asset, .. }) if *asset == slot.asset),
                    "puppet state without its puppet layer"
                );
                for c in &slot.pending {
                    c.validate()?;
                }
            }
        }
        for owner in self.clients.values() {
            ensure!(owner.values().map(|s|s.pose_copies.as_ref().map_or(0,|c|c.poses.len())).sum::<usize>()<=4096,"client pose copy budget");
            for (id, s) in owner {
                validate_layer(owner, *id, s, snapshots)?;
            }
        }
        self.depth_orders.validate(&self.clients)?;
        self.targets.validate(&self.clients)?;
        self.validate_crossfades()
    }
    pub fn set_visible(&mut self, client: ClientId, id: u32, visible: bool) -> Result<()> {
        self.targets.advance();
        self.clients
            .get_mut(&client.0)
            .and_then(|c| c.get_mut(&id))
            .context("layer missing")?
            .visible = visible;
        Ok(())
    }
    pub fn frame(&self, canvas: [u32; 2]) -> Result<Vec<Primitive>> {
        let mut frame = self.composite_frame(canvas)?;
        self.route_frame(&mut frame)?;
        Ok(frame)
    }
    fn frame_plain(&self, canvas: [u32; 2]) -> Result<Vec<Primitive>> {
        // State is valid by construction: every mutation path validates what
        // it changed (apply_batch, install, restore via `validate`).
        ensure!(
            canvas.iter().all(|v| *v > 0 && *v <= 8192),
            "layer canvas bounds"
        );
        let mut out = Vec::new();
        let depth_keys = self.depth_orders.keys(&self.clients)?;
        for (client, owner) in &self.clients {
            let suppressed=self.sequences.suppressed_layers(*client);
            // Ordered state can replace a later leaf's blend. Its final
            // effective zero-coverage policy is known only in resolve().
            let ordered_blend_writes=owner.values().any(|s| matches!(&s.paint,
                Paint::OrderedState { command: ordered_state::Command::Push { state } }
                    if state.blend.is_some_and(blend_writes_at_zero_opacity)));
            for stored in owner.values() {
              for (sub, variant) in pose_copies::variants(stored) {
                let spec=variant.as_ref();
                if matches!(&spec.paint,Paint::Group{..}){continue;}
                let is_command=matches!(&spec.paint,Paint::OrderedState{..}|Paint::CoverageReset{..}|Paint::CoverageWrite{..});
                let mut chain = vec![spec];
                let mut p = spec.parent;
                while let Some(id) = p {
                    let parent = owner.get(&id).context("layer parent missing")?;
                    chain.push(parent);
                    // Unvalidated (e.g. directly deserialized) state: a chain
                    // longer than the owner's layer count is a cycle.
                    ensure!(chain.len() <= owner.len(), "layer parent cycle");
                    p = parent.parent;
                }
                chain.reverse();
                let zero_writes=ordered_blend_writes||writes_at_zero_opacity(&spec.paint,spec.blend);
                if chain.iter().any(|s| !s.visible ||(!is_command&&((s.opacity==0&&!zero_writes)||s.transform.collapsed()))||suppressed.contains(&s.id)) {
                    continue;
                }
                let mut matrix = glam::Mat4::IDENTITY;
                let mut inherited_camera = None;
                let mut inherited_3d = false;
                let mut inherited_order=None;
                let mut clip = Some([0., 0., canvas[0] as f32, canvas[1] as f32]);
                let mut opacity = 255u32;
                let mut group_multiply=[1.;3];
                let mut group_add=[0f32;3];
                for s in chain.iter().take(chain.len() - 1) {
                    let (t,_) = s.transform.resolved();
                    if let Some(policy)=t.geometry_order.filter(|p|p.apply_to_descendants) {
                        if let Some(g)=projection::sprite_quad_geometry_in_hierarchy(&s.transform,
                            [s.rect[0],s.rect[1]],[0.,0.,s.rect[2],s.rect[3]],
                            canvas.map(|v|v as f32),matrix,inherited_camera,inherited_3d) {
                            inherited_order=Some(policy.key(g.world)?);
                        }
                    }
                    ensure!(
                        !t.billboard,
                        "camera-facing billboard parents require an explicit world hierarchy"
                    );
                    if let Some(c) = s.clip {
                        let geometry = projection::sprite_quad_geometry_in_hierarchy(
                            &s.transform, [s.rect[0],s.rect[1]],
                            [c[0],c[1],c[0]+c[2],c[1]+c[3]],
                            [canvas[0] as f32,canvas[1] as f32], matrix,
                            inherited_camera, inherited_3d,
                        );
                        clip = geometry.and_then(|g| {
                            let points=g.projected.map(|p|Vec2::new(p.x,p.y));
                            clip.and_then(|old|intersect(old,point_bounds(points)))
                        });
                    }
                    if let Some(c) = s.viewport_clip {
                        clip = clip.and_then(|old| intersect(old, c));
                    }
                    matrix = projection::sprite_parent_matrix(&s.transform,s.rect[0],s.rect[1],matrix)
                        * projection::sprite_model_matrix(&s.transform,s.rect[0],s.rect[1]);
                    // A rotation about X or Y alone can give a flat child depth.
                    inherited_3d |= projection::uses_3d(&t);
                    if t.camera_enabled||t.canvas_projection.is_some() { inherited_camera=Some(&s.transform); }
                    opacity = opacity * u32::from(s.opacity) / 255;
                    if let Paint::Group{tint,add}=&s.paint {
                        opacity=opacity*u32::from(tint[3])/255;
                        for axis in 0..3 {
                            group_multiply[axis]*=f32::from(tint[axis])/255.;
                            group_add[axis]=(group_add[axis]+add[axis]).clamp(-1.,1.);
                        }
                    }
                }
                if let Some(c) = spec.viewport_clip {
                    clip = clip.and_then(|old| intersect(old, c));
                }
                if let Some(c) = spec.clip {
                    let projected = projection::sprite_quad_geometry_in_hierarchy(
                        &spec.transform,
                        [spec.rect[0],spec.rect[1]],
                        [c[0],c[1],c[0]+c[2],c[1]+c[3]],
                        [canvas[0] as f32,canvas[1] as f32],
                        matrix,inherited_camera,inherited_3d,
                    );
                    clip = projected.and_then(|g| {
                        let points = g
                            .projected
                            .map(|p| Vec2::new(p.x, p.y));
                        clip.and_then(|old| intersect(old, point_bounds(points)))
                    });
                }
                let clip=match clip {Some(clip)=>clip,None if is_command=>[0.,0.,0.,0.],None=>continue};
                let (mut paint,coverage)=coverage::payload(owner,&spec.paint,false)?;
                let (local, uv) = if let Paint::GlyphRun { glyphs, .. } = &mut paint {
                    if let Some(crop) = spec.source_crop {
                        if crop[2] == 0. || crop[3] == 0. {
                            continue;
                        }
                        for glyph in glyphs {
                            glyph.crop = Some(match glyph.crop {
                                Some(old) => intersect(old, crop).unwrap_or([0.; 4]),
                                None => crop,
                            });
                        }
                    }
                    (
                        [0., 0., spec.rect[2], spec.rect[3]],
                        spec.uv.unwrap_or([0., 0., 1., 1.]),
                    )
                } else {
                    let Some(crop) = crop::crop_rect(
                        [0., 0., spec.rect[2], spec.rect[3]],
                        spec.source_crop,
                        spec.uv.unwrap_or([0., 0., 1., 1.]),
                    )?
                    else {
                        continue;
                    };
                    (crop.rect, crop.uv)
                };
                let geometry = if matches!(&paint,Paint::LegacyMesh{..}|Paint::OrderedState{..}) {
                    // Model admission uses its vertices, never the carrier's
                    // unit rectangle (which may lie behind the camera).
                    Some(projection::SpriteQuadGeometry {
                        projected: [projection::ProjectedPoint{x:0.,y:0.,depth:0.,clip_w:1.};4],
                        world:[[0.;3];4],
                    })
                } else { projection::sprite_quad_geometry_in_hierarchy(
                    &spec.transform,
                    [spec.rect[0],spec.rect[1]],
                    [local[0],local[1],local[0]+local[2],local[1]+local[3]],
                    [canvas[0] as f32,canvas[1] as f32],
                    matrix,inherited_camera,inherited_3d,
                ) };
                let Some(geometry) = geometry else {
                    continue;
                };
                let mut quad = geometry.projected.map(|p| [p.x,p.y,p.depth,p.clip_w]);
                let mut filter=spec.filter.clone();
                if group_multiply!=[1.;3]||group_add!=[0.;3] {
                    let filter=filter.get_or_insert_with(LayerFilter::default);
                    for axis in 0..3 {
                        filter.multiply[axis]*=group_multiply[axis];
                        filter.add[axis]=(filter.add[axis]+group_add[axis]).clamp(-1.,1.);
                    }
                }
                let mut mesh=None;
                let camera = if spec.transform.camera_enabled||spec.transform.canvas_projection.is_some() { &spec.transform }
                    else { inherited_camera.unwrap_or(&spec.transform) };
                if let Paint::LegacyMesh { spec: model } = &paint {
                    if model.ignore_coverage {
                        if let Some(filter)=&mut filter {filter.mask=None;}
                    }
                    let model_matrix = projection::sprite_parent_matrix(&spec.transform,spec.rect[0],spec.rect[1],matrix)
                        * projection::sprite_model_matrix(&spec.transform,spec.rect[0],spec.rect[1]);
                    mesh=Some(crate::legacy_mesh::evaluate_world(model,model_matrix,camera,canvas)?);
                    quad=[[0.,0.,0.,1.],[canvas[0]as f32,0.,0.,1.],
                        [canvas[0]as f32,canvas[1]as f32,0.,1.],[0.,canvas[1]as f32,0.,1.]];
                }
                ensure!(
                    quad.iter().flatten().all(|v| v.is_finite()),
                    "non-finite layer geometry"
                );
                // Coverage commands expose their inner paint during extraction.
                // Only textured payloads retain the wrapper's image sampler;
                // a solid or glyph coverage write has no image to sample.
                let sampling = if matches!(&paint, Paint::Image { .. } | Paint::ProjectedMesh { .. } | Paint::LegacyMesh { .. }) {
                    spec.sampling
                } else {
                    ImageSampling::default()
                };
                out.push(ordered_state::Pending { world:geometry.world,camera:camera.clone(),mesh,
                    ordinary_2d: !inherited_3d && !projection::uses_3d(&spec.transform),
                    geometry_order:spec.transform.geometry_order,
                    primitive:Primitive {
                    target: None, output: None,
                    coverage,
                    tie_order:spec.tie_order,
                    depth_order: depth_keys.get(&(*client, spec.id)).cloned(),
                    composite: None,
                    owner: *client,
                    id: spec.id,
                    sub,
                    order: [spec.order[0],spec.order[1].checked_add(if spec.transform.geometry_order.is_none(){inherited_order.unwrap_or(0)}else{0}).context("inherited geometry order overflow")?],
                    size: [spec.rect[2].ceil() as u32, spec.rect[3].ceil() as u32],
                    extent: [local[2], local[3]],
                    paint,
                    quad,
                    clip: Some(clip),
                    opacity: (opacity * u32::from(spec.opacity) / 255) as u8,
                    blend: spec.blend,
                    uv,
                    sampling,
                    filter,
                    puppet: match &spec.paint {
                        Paint::Mesh { frame, .. } => Some(frame.clone()),
                        _ => self.puppet_frames.get(&(*client, spec.id)).cloned(),
                    },
                }});
              }
            }
        }
        ordered_state::resolve(out,canvas)
    }
}
pub fn rectangle(
    owner: u32,
    id: u32,
    sub: u8,
    rect: [f32; 4],
    paint: Paint,
    clip: Option<[f32; 4]>,
    order: [i32; 2],
) -> Primitive {
    let [x, y, w, h] = rect;
    Primitive {
        target: None, output: None,
        coverage:coverage::Operation::None,
        tie_order:None,
        depth_order: None,
        composite: None,
        owner,
        id,
        sub,
        order,
        size: [w.ceil().max(1.) as u32, h.ceil().max(1.) as u32],
        extent: [w, h],
        paint,
        quad: [
            [x, y, 0., 1.],
            [x + w, y, 0., 1.],
            [x + w, y + h, 0., 1.],
            [x, y + h, 0., 1.],
        ],
        clip,
        opacity: 255,
        blend: Blend::Normal,
        uv: [0., 0., 1., 1.],
        sampling: ImageSampling::default(),
        filter: None,
        puppet: None,
    }
}

// Clips are axis-aligned scissors; rotating a clip uses its four-corner AABB.
fn transformed_bounds(m: Mat3, r: [f32; 4]) -> [f32; 4] {
    let corners = [
        [r[0], r[1]],
        [r[0] + r[2], r[1]],
        [r[0] + r[2], r[1] + r[3]],
        [r[0], r[1] + r[3]],
    ]
    .map(|p| m.transform_point2(Vec2::from_array(p)));
    let min = corners
        .iter()
        .copied()
        .fold(Vec2::splat(f32::INFINITY), Vec2::min);
    let max = corners
        .iter()
        .copied()
        .fold(Vec2::splat(f32::NEG_INFINITY), Vec2::max);
    [min.x, min.y, max.x - min.x, max.y - min.y]
}

/// Maps a point in a layer's local pixels into its parent's local pixels
/// through the layer's 2D pose (rectangle anchor, pivot, rotation, scale and
/// local matrix), the same affine used by frame extraction.
pub fn local_to_parent(s: &LayerSpec, point: [f32; 2]) -> [f32; 2] {
    affine(s).transform_point2(Vec2::from_array(point)).to_array()
}

fn affine(s: &LayerSpec) -> Mat3 {
    let (t,translation) = s.transform.resolved();
    let (anchor, offset) = if t.object_anchor {
        (
            Vec2::new(s.rect[0], s.rect[1]),
            Vec2::new(
                t.texture_center_x + t.pivot_x,
                t.texture_center_y + t.pivot_y,
            ),
        )
    } else {
        (
            Vec2::new(s.rect[0] + t.pivot_x, s.rect[1] + t.pivot_y),
            Vec2::new(t.pivot_x, t.pivot_y),
        )
    };
    let local = t.local_matrix.map_or(Mat3::IDENTITY, |m| {
        Mat3::from_cols(
            Vec3::new(m[0], m[1], 0.),
            Vec3::new(m[4], m[5], 0.),
            Vec3::new(m[12], m[13], 1.),
        )
    });
    Mat3::from_translation(anchor+Vec2::from_array(translation))
        * local
        * Mat3::from_angle(t.rotate)
        * Mat3::from_scale(Vec2::new(t.scale_x, t.scale_y))
        * Mat3::from_translation(-offset)
}
/// Choose the inherited affine basis before composing this node's own pose.
/// The same operation is used by live extraction and frozen-root rebasing.
fn parent_basis(parent: Mat3, s: &LayerSpec) -> Mat3 {
    let (t, translation) = s.transform.resolved();
    if t.inherit_parent_basis {
        return parent;
    }
    let anchor = Vec2::new(s.rect[0], s.rect[1])
        + Vec2::from_array(translation)
        + if t.object_anchor {
            Vec2::ZERO
        } else {
            Vec2::new(t.pivot_x, t.pivot_y)
        };
    Mat3::from_translation(parent.transform_point2(anchor) - anchor)
}
fn point_bounds(corners: [Vec2; 4]) -> [f32; 4] {
    let min = corners
        .iter()
        .copied()
        .fold(Vec2::splat(f32::INFINITY), Vec2::min);
    let max = corners
        .iter()
        .copied()
        .fold(Vec2::splat(f32::NEG_INFINITY), Vec2::max);
    [min.x, min.y, max.x - min.x, max.y - min.y]
}

/// `root` and every spec below it within `specs`.
fn descendants_of(specs: &[LayerSpec], root: u32) -> BTreeSet<u32> {
    let mut ids = BTreeSet::from([root]);
    loop {
        let before = ids.len();
        for s in specs {
            if s.parent.is_some_and(|p| ids.contains(&p)) {
                ids.insert(s.id);
            }
        }
        if ids.len() == before {
            return ids;
        }
    }
}

/// Per-layer invariants. The parent walk is bounded by depth instead of a
/// visited set: a cycle exceeds the depth limit, so no allocation is needed.
fn validate_layer(
    owner: &BTreeMap<u32, LayerSpec>,
    id: u32,
    s: &LayerSpec,
    snapshots: bool,
) -> Result<()> {
    ensure!(
        id == s.id && rect_valid(s.rect),
        "invalid layer identity/bounds"
    );
    if snapshots || !matches!(s.paint, Paint::Snapshot { .. }) {
        s.paint.validate()?;
    }
    s.transform.validate()?;
    if let Some(copies)=&s.pose_copies {copies.validate(&s.paint)?;}
    if let Some(clip) = s.clip {
        ensure!(rect_valid(clip), "invalid layer clip");
    }
    if let Some(clip) = s.viewport_clip {
        ensure!(viewport_clip_valid(clip), "invalid layer viewport clip");
    }
    ensure!(
        s.source_crop.is_none_or(crop::valid_rect),
        "invalid layer source crop"
    );
    if let Some(f) = &s.filter {
        f.validate()?;
    }
    ensure!(
        s.sampling == ImageSampling::default() || matches!(s.paint, Paint::Image { .. }|Paint::ProjectedMesh{..}|Paint::LegacyMesh{..}|Paint::CoverageWrite{..}),
        "image sampling requires an image paint"
    );
    if let Some(uv) = s.uv {
        ensure!(
            !matches!(s.paint, Paint::GlyphRun { .. }),
            "glyph runs do not take image UV crops"
        );
        ensure!(s.sampling.valid_uv(uv), "invalid source UV");
    }
    let mut depth = 0;
    let mut p = s.parent;
    while let Some(parent) = p {
        depth += 1;
        ensure!(depth <= 64 && parent != id, "layer parent cycle/depth");
        p = owner.get(&parent).context("layer parent missing")?.parent;
    }
    Ok(())
}

/// Per-axis image texture addressing. Explicit modes never change other
/// clients, unrelated layers, fonts, masks or render-target sampling.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TextureAddressMode {
    /// Extend the nearest edge texel; UV coordinates remain inside 0..1.
    #[default]
    ClampToEdge,
    /// Repeat the texture after each integer UV boundary.
    Repeat,
    /// Alternate forward and reversed texture copies across UV boundaries.
    MirrorRepeat,
}
/// Sampler state stored with a retained image layer, independent of a GPU.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all="snake_case")]
pub enum ImageSampleProfile {
    #[default]
    Hardware,
    /// Gamma-encoded byte RGBA, two separable 7-bit interpolation stages.
    StoredByte128,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ImageSampling {
    /// Linear interpolation, or nearest-neighbour sampling when false.
    /// Defaults to true to preserve existing retained-image presentation.
    pub linear: bool,
    pub profile: ImageSampleProfile,
    /// Horizontal texture coordinate addressing.
    pub address_u: TextureAddressMode,
    /// Vertical texture coordinate addressing.
    pub address_v: TextureAddressMode,
}
impl Default for ImageSampling {
    fn default() -> Self {
        Self { linear: true, profile:ImageSampleProfile::default(), address_u: TextureAddressMode::default(), address_v: TextureAddressMode::default() }
    }
}
impl ImageSampling {
    pub fn valid_uv(self, uv: [f32; 4]) -> bool {
        fn axis(mode: TextureAddressMode, a: f32, b: f32) -> bool {
            if !a.is_finite() || !b.is_finite() || b <= a {
                return false;
            }
            match mode {
                TextureAddressMode::ClampToEdge => {
                    (0.0..=1.0).contains(&a) && (0.0..=1.0).contains(&b)
                }
                _ => a.abs() <= 4096.0 && b.abs() <= 4096.0,
            }
        }
        axis(self.address_u, uv[0], uv[2]) && axis(self.address_v, uv[1], uv[3])
    }
}

pub mod coverage;
#[cfg(test)]
mod collapse_tests {
    use super::SpriteTransform;
    #[test]
    fn zero_scale_collapses_only_flat_bases() {
        let flat = SpriteTransform { scale_y: 0., ..Default::default() };
        assert!(flat.collapsed());
        // QLIE title sheet: local Y flattened, then turned to face the camera.
        let turned = SpriteTransform { scale_y: 0., rotate_x: -std::f32::consts::FRAC_PI_2, ..Default::default() };
        assert!(!turned.collapsed());
    }
}

#[cfg(test)]
mod snapshot_nesting_tests {
    use super::*;
    use std::sync::Arc;

    fn layer(id: u32, paint: Paint) -> LayerSpec {
        LayerSpec {
            id,
            parent: None,
            rect: [0., 0., 16., 16.],
            paint,
            transform: SpriteTransform {
                rotate: 0.5,
                ..Default::default()
            },
            order: [0, 0],
            tie_order: None,
            clip: None,
            viewport_clip: None,
            source_crop: None,
            opacity: 255,
            visible: true,
            blend: Blend::Normal,
            uv: None,
            sampling: ImageSampling::default(),
            filter: Some(LayerFilter { mono: 0.5, ..Default::default() }),
            pose_copies: None,
            clock_paused: false,
        }
    }

    fn nested(depth: usize) -> Paint {
        let mut paint = Paint::Solid { color: [255; 4] };
        for _ in 0..depth {
            paint = Paint::Snapshot {
                size: [16, 16],
                layers: Arc::new(vec![layer(1, paint)]),
            };
        }
        paint
    }

    fn system(depth: usize) -> LayerSystem {
        let mut layers = LayerSystem::default();
        layers
            .install(ClientId(1), &[layer(10, nested(depth))])
            .expect("nested snapshot input");
        layers
    }

    #[test]
    fn qlie_capture_chain_keeps_unflattenable_snapshot_payloads() {
        // Config capture after transition/message snapshots failed at the old
        // three-level bound because this filtered payload cannot be flattened.
        let layers = system(3);
        let specs = layers
            .snapshot_subtree_specs(ClientId(1), 10)
            .expect("QLIE-style capture chain");
        Paint::Snapshot {
            size: [16, 16],
            layers: Arc::new(specs),
        }
        .validate()
        .expect("captured chain stays inside the nesting bound");
    }

    #[test]
    fn snapshot_nesting_bound_still_rejects_unflattenable_overflow() {
        let layers = system(MAX_SNAPSHOT_NESTING);
        let error = layers
            .snapshot_subtree_specs(ClientId(1), 10)
            .expect_err("overflow must not bypass the snapshot bound");
        assert!(format!("{error:#}").contains("snapshot nesting budget"));
    }
}

#[cfg(test)]
mod mask_operation_tests {
    use super::*;

    #[test]
    fn old_masks_round_trip_and_only_scalar_masks_accept_alpha_operations() {
        let mut mask: LayerMask = serde_json::from_str(r#"{"asset":"mask.png"}"#).unwrap();
        assert_eq!(mask.alpha_operation, None);
        assert!(serde_json::to_value(&mask).unwrap().get("alpha_operation").is_none());
        let valid = |mask| LayerFilter { mask: Some(mask), ..Default::default() }.validate().is_ok();
        assert!(valid(mask.clone()));
        for op in [MaskAlphaOperation::Limit, MaskAlphaOperation::Subtract] {
            mask.alpha_operation = Some(op);
            assert!(!valid(mask.clone()));
            let scalar = LayerMask { channel: MaskChannel::Red, ..mask.clone() };
            assert!(valid(scalar.clone()));
            assert!(!valid(LayerMask { preserve_source_alpha: true, ..scalar }));
        }
    }
}

#[cfg(test)]
mod glyph_control_tests {
    use super::*;

    #[test]
    fn glyph_run_validate_still_rejects_control_characters() {
        let glyph = |character: char| PositionedGlyph {
            style: None,
            font: None,
            crop: None,
            character,
            baseline: [0., 24.],
            size: None,
            color: None,
            bold: None,
            horizontal_scale: None,
            font_width: None,
            cell_width: None,
            image: None,
        };
        let valid = Paint::GlyphRun {
            font: "project-font".into(),
            size: 24.,
            color: [255; 4],
            bold: false,
            glyphs: vec![glyph('A')],
            reveal: None,
            blur: None,
            outline: None,
        };
        valid.validate().expect("printable glyph passes scene validation");

        for control in ['\u{0000}', '\u{0008}', '\n', '\r', '\t', '\u{007f}', '\u{0085}'] {
            let rejected = Paint::GlyphRun {
                font: "project-font".into(),
                size: 24.,
                color: [255; 4],
                bold: false,
                glyphs: vec![glyph(control)],
                reveal: None,
                blur: None,
                outline: None,
            };
            let err = rejected
                .validate()
                .expect_err("scene layer keeps control-character rejection");
            assert!(
                err.to_string().contains("invalid positioned glyph"),
                "unexpected error for {control:?}: {err}"
            );
        }
    }
}
