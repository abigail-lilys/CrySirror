// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. A copy is available at https://mozilla.org/MPL/2.0/.
//! A client-scoped program device: RGBA8 surfaces with an optional 8-bit
//! stencil plane, draws of GLSL vertex/fragment programs into them and
//! readback, recorded as ordered operations. Device handles never cross this
//! boundary; surfaces are named by client-chosen ids.
//!
//! Interface of a program draw (the kzgpu device contract,
//! wamsoft/kzgpu 39db5ab761d5eb3f9b2f553f3bc3bd674caf396c
//! `include/kzgpu/GpuDevice.h`):
//! - Targets and textures have their first row at the top and V = 0 there;
//!   clip-space y = +1 is the top row. `gl_FragCoord` has its origin at the
//!   top-left pixel corner.
//! - Uniform values are named; each holds its elements' 32-bit words packed
//!   without padding (matrices column-major), floats as IEEE bits and
//!   integers and booleans as two's complement.
//! - A sampler without a surface reads opaque white.
//! - Colour and alpha blend separately in the RGBA8 target; a fragment that
//!   survives `discard` writes the stencil reference when the state asks.
use super::*;
use alloc::{boxed::Box, string::String, vec::Vec};

pub type SurfaceId = u64;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum BlendFactor {
    Zero,
    One,
    SrcColor,
    OneMinusSrcColor,
    DstColor,
    OneMinusDstColor,
    SrcAlpha,
    OneMinusSrcAlpha,
    DstAlpha,
    OneMinusDstAlpha,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum BlendOp {
    Add,
    Subtract,
    ReverseSubtract,
    Min,
    Max,
}
/// Colour and alpha equations: (operation, source factor, destination factor).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Blend {
    pub color: (BlendOp, BlendFactor, BlendFactor),
    pub alpha: (BlendOp, BlendFactor, BlendFactor),
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Primitive {
    Points,
    Lines,
    LineStrip,
    Triangles,
    TriangleStrip,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Stencil {
    Off,
    /// Draw only where the plane equals the reference; the plane is kept.
    Equal(u8),
    /// Always pass and write the reference where the fragment survives.
    Replace(u8),
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PipelineState {
    /// `None` writes the fragment colour unblended.
    pub blend: Option<Blend>,
    pub color_write: bool,
    pub stencil: Stencil,
    /// Cull triangles that wind clockwise in normalized device coordinates
    /// (GL's counter-clockwise front face).
    pub cull_back: bool,
    /// Left, top, width and height in target pixels.
    pub scissor: Option<[i32; 4]>,
    /// Viewport size from the target origin, at most the target size.
    pub viewport: [u32; 2],
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Wrap {
    Clamp,
    Repeat,
    Mirror,
}
/// Filtering and addressing; surfaces with several levels also filter
/// linearly between levels.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct SamplerDesc {
    pub linear: bool,
    pub wrap: [Wrap; 2],
}
impl Default for SamplerDesc {
    fn default() -> Self {
        Self { linear: true, wrap: [Wrap::Clamp; 2] }
    }
}
/// GLSL ES 1.00/3.00 or desktop GLSL source of both stages.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct ProgramSource {
    pub vertex: String,
    pub fragment: String,
}
/// One vertex attribute's value per vertex; missing components read as
/// (0, 0, 0, 1).
#[derive(Clone, Debug, PartialEq)]
pub enum AttributeValues {
    Float(Vec<[f32; 4]>),
    Int(Vec<[i32; 4]>),
}
impl AttributeValues {
    pub fn len(&self) -> usize {
        match self {
            Self::Float(v) => v.len(),
            Self::Int(v) => v.len(),
        }
    }
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}
pub struct ProgramDraw {
    pub target: SurfaceId,
    pub state: PipelineState,
    pub primitive: Primitive,
    pub program: Arc<ProgramSource>,
    /// Uniform words by name; unnamed uniforms read zero.
    pub uniforms: Vec<(String, Vec<u32>)>,
    /// Attribute values by name, every list as long as the vertex count.
    pub attributes: Vec<(String, AttributeValues)>,
    /// Vertices drawn, in order.
    pub indices: Vec<u32>,
    /// Surfaces by sampler name.
    pub textures: Vec<(String, Option<(SurfaceId, SamplerDesc)>)>,
}
impl ProgramDraw {
    pub fn uniform(&self, name: &str) -> &[u32] {
        self.uniforms.iter().find(|u| u.0 == name).map_or(&[], |u| u.1.as_slice())
    }
    pub fn attribute(&self, name: &str) -> Option<&AttributeValues> {
        self.attributes.iter().find(|a| a.0 == name).map(|a| &a.1)
    }
}
/// One mip level: straight RGBA8, first row at the top.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SurfaceLevel {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}
/// Level 0 and the stencil plane of a surface during an [`DeviceOp::Edit`].
pub struct EditTarget<'a> {
    pub width: u32,
    pub height: u32,
    pub rgba: &'a mut [u8],
    pub stencil: &'a mut [u8],
}
pub type SurfaceEdit = dyn FnOnce(&mut EditTarget<'_>, &dyn Fn() -> Result<()>) -> Result<()> + Send;

pub enum DeviceOp {
    /// A surface with its mip levels, level 0 first; each further level is
    /// `max(1, size >> n)`.
    Create { id: SurfaceId, levels: Vec<SurfaceLevel> },
    /// Straight RGBA rows into level 0.
    Upload { id: SurfaceId, at: [u32; 2], size: [u32; 2], rgba: Vec<u8> },
    /// Level 0 to level 0, clipped to both surfaces.
    Copy { src: SurfaceId, from: [u32; 2], dst: SurfaceId, to: [u32; 2], size: [u32; 2] },
    Free(SurfaceId),
    Clear { target: SurfaceId, color: [f32; 4] },
    /// Zeroes the stencil plane, creating it when absent.
    ClearStencil(SurfaceId),
    Draw(Box<ProgramDraw>),
    /// CPU work on level 0 and the stencil plane in device order.
    Edit { target: SurfaceId, edit: Box<SurfaceEdit> },
    /// Left, top, width, height of level 0; one result per read, in order.
    Read { target: SurfaceId, rect: [u32; 4] },
}
impl DeviceOp {
    /// Bytes the operation keeps alive until it runs.
    pub fn bytes(&self) -> usize {
        match self {
            Self::Create { levels, .. } => levels.iter().map(|l| l.rgba.len()).sum(),
            Self::Upload { rgba, .. } => rgba.len(),
            Self::Draw(d) => {
                d.indices.len() * 4
                    + d.attributes.iter().map(|a| a.1.len() * 16).sum::<usize>()
                    + d.uniforms.iter().map(|u| u.1.len() * 4).sum::<usize>()
            }
            _ => 64,
        }
    }
}
/// A device instance owning one client's surfaces. Runs block the calling
/// worker until the operations completed; readbacks return in read order.
pub trait ProgramDevice: Send + Sync {
    /// Submit inline at the host batch boundary for native graphics contexts.
    fn requires_host_thread(&self) -> bool { false }
    /// Short backend name for diagnostics.
    fn backend(&self) -> &'static str;
    fn run(&self, ops: Vec<DeviceOp>, check: &dyn Fn() -> Result<()>) -> Result<Vec<Vec<u8>>>;
}
/// Installed by a host before boot. Capabilities and surfaces are never saved.
pub trait ProgramDeviceProvider: Send + Sync {
    fn client(self: Arc<Self>, client: ClientId) -> Result<Arc<dyn ProgramDevice>>;
}
