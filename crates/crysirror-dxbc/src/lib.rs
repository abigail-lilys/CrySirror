// SPDX-License-Identifier: MPL-2.0
//! Direct3D shader bytecode (DXBC, shader models 4.0–5.0) decoding and
//! translation to WGSL, so original D3D10/11 programs run through wgpu on
//! Metal, Vulkan and D3D12. Hull, domain and geometry stages have no
//! WebGPU equivalent and are rejected.
pub mod compute;
pub mod container;
pub mod decode;
pub mod wgsl;

pub use container::{ComponentType, Container, SigElement};
pub use decode::{Program, Stage};
pub use wgsl::{Binding, Interface, Linkage, SampleType, TextureDim, Translation};

/// A parsed DXBC program: signatures and decoded instructions.
pub struct Shader {
    pub inputs: Vec<SigElement>,
    pub outputs: Vec<SigElement>,
    pub program: Program,
}

impl Shader {
    pub fn parse(bytes: &[u8]) -> anyhow::Result<Self> {
        let c = Container::parse(bytes)?;
        Ok(Self { program: decode::decode(c.code)?, inputs: c.inputs, outputs: c.outputs })
    }

    /// WGSL for this stage, its resources in bind group `group`.
    pub fn to_wgsl(&self, group: u32, linkage: &Linkage) -> anyhow::Result<Translation> {
        wgsl::translate(&self.program, &self.inputs, &self.outputs, group, linkage)
    }
}
