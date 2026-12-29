// SPDX-License-Identifier: MPL-2.0
//! Immutable projected geometry for the ordered Layer compositor. Projection
//! and shading producers run in shared CPU services, without GPU handles.
use crate::layer::Blend;
use anyhow::{Result, ensure};
use crysirror_core::path::{Mount, VfsPath};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MeshFrame {
    /// Local projected canvas dimensions. Layer quads map this plane into
    /// the destination; individual vertex depth and clip W remain intact.
    pub size: [f32; 2],
    pub parts: Vec<Part>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Vertex {
    /// X/Y in local projected pixels, NDC depth, and homogeneous clip W.
    pub position: [f32; 4],
    pub uv: [f32; 2],
    /// Linear RGBA, before retained layer tint/opacity.
    pub color: [f32; 4],
    /// Values of the part program's varyings, one vec4 each in
    /// `MeshProgram::varyings` order, interpolated perspective-correctly.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub varyings: Vec<[f32; 4]>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Part {
    pub vertices: Vec<Vertex>,
    pub indices: Vec<u32>,
    /// None samples opaque white. Paths remain client scoped and immutable.
    #[serde(default)]
    pub texture: Option<String>,
    /// None inherits the retained layer blend.
    #[serde(default)]
    pub blend: Option<Blend>,
    /// Gamma-space RGB addition, composed with the layer's filter.
    #[serde(default)]
    pub add: [f32; 3],
    #[serde(default = "linear")]
    pub linear: bool,
    /// A fragment program replacing texture × colour shading.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub program: Option<MeshProgram>,
    /// Depth-test this program part's fragments (`LessEqual` on the
    /// projected depth) against the frame's layer depth buffer, which is
    /// cleared at the start of each frame and only mesh parts write. Parts
    /// drawn into owned render targets, which have no depth buffer, are not
    /// tested (as WebGL framebuffers without a depth attachment).
    #[serde(default)]
    pub depth_test: bool,
    /// Write the depth of tested fragments (as GL, never without the test).
    #[serde(default)]
    pub depth_write: bool,
}
fn linear() -> bool {
    true
}
/// Maximum varyings of a mesh program.
pub const MAX_VARYINGS: usize = 10;
/// Maximum samplers of a mesh program.
pub const MAX_SAMPLERS: usize = 8;
/// A fragment program over a projected part (`crysirror_shaders::glsl_filter::
/// translate_mesh`): GLSL ES 1.00/3.00 text with straight, gamma-encoded
/// texture reads and output, which the layer tint then multiplies. Vertex
/// colour reaches it only through varyings. Discard is the program's own.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MeshProgram {
    pub glsl: String,
    /// Declared varying names, bound in order to `Vertex::varyings`.
    #[serde(default)]
    pub varyings: Vec<String>,
    /// Little-endian words of the std140 parameter block.
    #[serde(default)]
    pub params: Vec<u32>,
    /// Images of the declared samplers in order; None samples opaque white.
    #[serde(default)]
    pub images: Vec<MeshImage>,
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MeshImage {
    #[serde(default)]
    pub asset: Option<String>,
    #[serde(default = "linear")]
    pub linear: bool,
    /// Repeat addressing; otherwise clamp to edge.
    #[serde(default)]
    pub repeat: bool,
}
impl MeshFrame {
    /// Project model-space triangles with an explicit homogeneous camera.
    /// Clips all six D3D/WebGPU planes before dividing, retaining clip W for
    /// perspective-correct GPU sampling. Native adapters supply data/matrices.
    pub fn project_homogeneous(&self, matrix: glam::Mat4, cull_clockwise: bool) -> Result<Self> {
        self.validate()?;
        ensure!(matrix.is_finite(), "mesh projection matrix");
        #[derive(Clone)]
        struct Corner {
            p: glam::Vec4,
            uv: [f32; 2],
            color: [f32; 4],
            varyings: Vec<[f32; 4]>,
        }
        fn distance(p: glam::Vec4, plane: usize) -> f32 {
            match plane {
                0 => p.w + p.x,
                1 => p.w - p.x,
                2 => p.w + p.y,
                3 => p.w - p.y,
                4 => p.z,
                _ => p.w - p.z,
            }
        }
        fn mix(a: &Corner, b: &Corner, t: f32) -> Corner {
            Corner {
                p: a.p.lerp(b.p, t),
                uv: core::array::from_fn(|i| a.uv[i] + (b.uv[i] - a.uv[i]) * t),
                color: core::array::from_fn(|i| a.color[i] + (b.color[i] - a.color[i]) * t),
                varyings: a
                    .varyings
                    .iter()
                    .zip(&b.varyings)
                    .map(|(x, y)| core::array::from_fn(|i| x[i] + (y[i] - x[i]) * t))
                    .collect(),
            }
        }
        let mut result = Self {
            size: self.size,
            parts: Vec::with_capacity(self.parts.len()),
        };
        for source in &self.parts {
            let mut part = source.clone();
            part.vertices.clear();
            part.indices.clear();
            for triangle in source.indices.chunks_exact(3) {
                let mut polygon = triangle
                    .iter()
                    .map(|&index| {
                        let v = &source.vertices[index as usize];
                        Corner {
                            p: matrix * glam::Vec4::from_array(v.position),
                            uv: v.uv,
                            color: v.color,
                            varyings: v.varyings.clone(),
                        }
                    })
                    .collect::<Vec<_>>();
                ensure!(
                    polygon.iter().all(|v| v.p.is_finite()),
                    "mesh projection overflow"
                );
                for plane in 0..6 {
                    if polygon.is_empty() {
                        break;
                    }
                    let mut clipped = Vec::with_capacity(polygon.len() + 1);
                    let mut a = polygon.last().unwrap();
                    let mut da = distance(a.p, plane);
                    for b in &polygon {
                        let db = distance(b.p, plane);
                        if (da >= 0.) != (db >= 0.) {
                            clipped.push(mix(a, b, da / (da - db)));
                        }
                        if db >= 0. {
                            clipped.push(b.clone());
                        }
                        a = b;
                        da = db;
                    }
                    polygon = clipped;
                }
                if polygon.len() < 3 || polygon.iter().any(|v| v.p.w <= 1e-20) {
                    continue;
                }
                let vertices = polygon
                    .into_iter()
                    .map(|v| Vertex {
                        position: [
                            (v.p.x / v.p.w + 1.) * self.size[0] * 0.5,
                            (1. - v.p.y / v.p.w) * self.size[1] * 0.5,
                            v.p.z / v.p.w,
                            v.p.w,
                        ],
                        uv: v.uv,
                        color: v.color,
                        varyings: v.varyings,
                    })
                    .collect::<Vec<_>>();
                let a = &vertices[0].position;
                let b = &vertices[1].position;
                let c = &vertices[2].position;
                let area = (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0]);
                if area == 0. || (cull_clockwise && area > 0.) {
                    continue;
                }
                let base = part.vertices.len() as u32;
                part.indices.extend(
                    (1..vertices.len() as u32 - 1).flat_map(|i| [base, base + i, base + i + 1]),
                );
                part.vertices.extend(vertices);
            }
            if !part.indices.is_empty() {
                result.parts.push(part);
            }
        }
        result.validate()?;
        Ok(result)
    }
    pub fn validate(&self) -> Result<()> {
        ensure!(
            self.size
                .iter()
                .all(|v| v.is_finite() && *v > 0. && *v <= 16384.),
            "projected mesh dimensions"
        );
        ensure!(self.parts.len() <= 65536, "projected mesh part budget");
        let mut vertices = 0usize;
        let mut indices = 0usize;
        for part in &self.parts {
            vertices = vertices
                .checked_add(part.vertices.len())
                .ok_or_else(|| anyhow::anyhow!("projected mesh vertex overflow"))?;
            indices = indices
                .checked_add(part.indices.len())
                .ok_or_else(|| anyhow::anyhow!("projected mesh index overflow"))?;
            ensure!(
                vertices <= 1_000_000 && indices <= 3_000_000,
                "projected mesh geometry budget"
            );
            ensure!(
                part.indices.len() % 3 == 0
                    && part
                        .indices
                        .iter()
                        .all(|i| (*i as usize) < part.vertices.len()),
                "projected mesh triangle indices"
            );
            ensure!(
                part.add.iter().all(|v| v.is_finite() && v.abs() <= 1.),
                "projected mesh additive color"
            );
            let varyings = part.program.as_ref().map_or(0, |p| p.varyings.len());
            ensure!(part.program.is_some() || !(part.depth_test || part.depth_write), "projected mesh depth needs a part program");
            if let Some(program) = &part.program {
                ensure!(varyings <= MAX_VARYINGS, "mesh program varying budget");
                ensure!(
                    !program.images.is_empty() && program.images.len() <= MAX_SAMPLERS,
                    "mesh program sampler budget"
                );
                ensure!(program.glsl.len() <= 65536 && program.params.len() <= 4096, "mesh program size");
                ensure!(
                    !matches!(part.blend, Some(Blend::StoredByte { .. })),
                    "mesh programs use fixed-function blends"
                );
                for image in program.images.iter().filter_map(|i| i.asset.as_ref()) {
                    immutable_image(image)?;
                }
            }
            for vertex in &part.vertices {
                ensure!(
                    vertex
                        .position
                        .iter()
                        .chain(&vertex.uv)
                        .chain(&vertex.color)
                        .chain(vertex.varyings.iter().flatten())
                        .all(|v| v.is_finite())
                        && vertex.position[3].abs() >= 1e-20
                        && vertex.varyings.len() == varyings,
                    "projected mesh vertex attributes"
                );
            }
            if let Some(texture) = &part.texture {
                immutable_image(texture)?;
            }
        }
        Ok(())
    }
}
fn immutable_image(texture: &str) -> Result<()> {
    VfsPath::new(Mount::Asset, texture).map_err(|e| anyhow::anyhow!("{e}"))?;
    ensure!(
        !texture.starts_with("__surface/") && crysirror_core::service::frame_history_layer(texture).is_none(),
        "projected mesh requires immutable image dependencies"
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn program(varyings: &[&str]) -> MeshProgram {
        MeshProgram {
            glsl: String::new(),
            varyings: varyings.iter().map(|v| (*v).into()).collect(),
            params: Vec::new(),
            images: vec![MeshImage { asset: None, linear: true, repeat: false }],
        }
    }

    #[test]
    fn clipping_interpolates_varyings() {
        // A triangle crossing the right clip plane x = w.
        let v = |x: f32, y: f32, k: f32| Vertex { position: [x, y, 0.5, 1.], uv: [0.; 2], color: [1.; 4], varyings: vec![[k, 2. * k, 0., 1.]] };
        let frame = MeshFrame {
            size: [100., 100.],
            parts: vec![Part {
                vertices: vec![v(0., 0., 0.), v(2., 0., 1.), v(0., 0.5, 1.)],
                indices: vec![0, 1, 2],
                texture: None,
                blend: None,
                add: [0.; 3],
                linear: true,
                program: Some(program(&["v_A"])),
                depth_test: false,
                depth_write: false,
            }],
        };
        let out = frame.project_homogeneous(glam::Mat4::IDENTITY, false).unwrap();
        let part = &out.parts[0];
        // The edge along y = 0 from x 0 to 2 is cut at x 1, halfway:
        // varying 0.5.
        let cut = part.vertices.iter().find(|v| (v.position[0] - 100.).abs() < 1e-3 && (v.position[1] - 50.).abs() < 1e-3).unwrap();
        assert_eq!(cut.varyings, [[0.5, 1., 0., 1.]]);
        assert!(part.vertices.iter().all(|v| v.varyings.len() == 1));
    }

    #[test]
    fn varying_counts_must_match_the_program() {
        let frame = MeshFrame {
            size: [10., 10.],
            parts: vec![Part {
                vertices: vec![Vertex { position: [0., 0., 0., 1.], uv: [0.; 2], color: [1.; 4], varyings: Vec::new() }],
                indices: Vec::new(),
                texture: None,
                blend: None,
                add: [0.; 3],
                linear: true,
                program: Some(program(&["v_A"])),
                depth_test: false,
                depth_write: false,
            }],
        };
        assert!(frame.validate().is_err());
    }
}

/// The position of a vertex that no outer or no inner circle cuts.
pub const NO_OUTER_ARC: [f32; 2] = [0., 0.];
pub const NO_INNER_ARC: [f32; 2] = [2., 0.];

/// Shade a part as the area inside one unit circle and outside another, for
/// rounded fills and borders. `arcs` holds each vertex's position in the
/// outer (xy) and inner (zw) circle's space.
pub fn shade_unit_arcs(part: &mut Part, arcs: &[[f32; 4]]) -> Result<()> {
    ensure!(arcs.len() == part.vertices.len(), "one arc position per vertex");
    for (v, arc) in part.vertices.iter_mut().zip(arcs) {
        v.varyings = vec![[v.uv[0], v.uv[1], 0., 0.], gamma(v.color), *arc];
        v.color = [1.; 4];
    }
    part.program = Some(MeshProgram {
        glsl: include_str!("unit_arc.glsl").into(),
        varyings: vec!["fillUv".into(), "fillTint".into(), "arc".into()],
        params: Vec::new(),
        images: vec![MeshImage { asset: part.texture.take(), linear: part.linear, repeat: false }],
    });
    Ok(())
}

/// How a ramp continues past its ends.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RampAddress {
    Wrap,
    Clamp,
    Mirror,
}

/// A colour ramp stored in a strip of the part's texture.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Ramp {
    pub address: RampAddress,
    /// The focus of a radial ramp, in the unit circle; `None` is linear.
    pub focus: Option<[f32; 2]>,
    /// Texture coordinates of the ramp's start, and from there to its end.
    pub origin: [f32; 2],
    pub extent: [f32; 2],
}

/// Fill a part with a ramp. Texture coordinates run along u for linear ramps
/// and span the circle's square for radial ones; `arcs` as in
/// [`shade_unit_arcs`].
pub fn shade_ramp(part: &mut Part, ramp: &Ramp, arcs: &[[f32; 4]]) -> Result<()> {
    shade_unit_arcs(part, arcs)?;
    let program = part.program.as_mut().expect("arc program");
    program.glsl = include_str!("ramp_fill.glsl").into();
    program.varyings = vec!["rampUv".into(), "rampTint".into(), "arc".into()];
    let [x, y] = ramp.focus.unwrap_or_default();
    let shape = [f32::from(ramp.focus.is_some() as u8), ramp.address as u8 as f32, x, y];
    let strip = [ramp.origin[0], ramp.origin[1], ramp.extent[0], ramp.extent[1]];
    program.params = [shape, strip].into_iter().flatten().map(f32::to_bits).collect();
    Ok(())
}

fn gamma([r, g, b, a]: [f32; 4]) -> [f32; 4] {
    let convert = |x: f32| if x <= 0.0031308 { 12.92 * x } else { 1.055 * x.powf(1. / 2.4) - 0.055 };
    [convert(r), convert(g), convert(b), a]
}

/// Reconstruct the edge of a signed-distance alpha atlas at fragment scale.
/// Call before publication. Vertex and stroke colors are linear, the mesh
/// program accepts straight sRGB. Supply the image through program.images[0].
pub fn shade_distance_glyphs(part: &mut Part, edge: f32, half_stroke: f32, softness: f32,
                             sharpness: f32, face: [f32;4], stroke: [f32;4]) {
    for v in &mut part.vertices {
        v.varyings=vec![[v.uv[0], v.uv[1], 0., 0.], gamma(v.color)];
        v.color=[1.;4];
    }
    let data=[[edge,half_stroke,softness,sharpness],gamma(face),gamma(stroke)];
    part.program=Some(MeshProgram{
        glsl:include_str!("sdf_glyph.glsl").into(),
        varyings:vec!["glyphUv".into(),"vertexTint".into()],
        params:data.into_iter().flatten().map(f32::to_bits).collect(),
        images:vec![MeshImage{asset:part.texture.take(),linear:true,repeat:false}],
    });
}
