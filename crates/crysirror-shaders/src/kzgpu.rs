// SPDX-License-Identifier: MPL-2.0
//! The built-in GLSL ES programs of wamsoft/kzgpu
//! 39db5ab761d5eb3f9b2f553f3bc3bd674caf396c (`shaders/builtin.json`), the
//! GPU core that Kirikiri Z's SDL_GPU mode and 2D mesh plug-ins share. The
//! sources under `kzgpu/` are the upstream files with their comments
//! translated to English; they are MIT licensed (`kzgpu/LICENSE`,
//! docs/third-party/kzgpu.txt). Hosts obtain WGSL through
//! [`crate::glsl_program::translate`], the same path as every other GLSL
//! program, instead of kzgpu's offline SPIR-V/DXIL/MSL packs.
use crate::glsl_program::{Program, translate};
use anyhow::{Context, Result};

const DEFAULT_VS: &str = include_str!("kzgpu/default.vert");
const FILL_VS: &str = include_str!("kzgpu/fill.vert");
const MESH2D_VS: &str = include_str!("kzgpu/mesh2d.vert");

/// `builtin.json`: program name, vertex source, fragment source.
pub const PROGRAMS: [(&str, &str, &str); 11] = [
    ("default", DEFAULT_VS, include_str!("kzgpu/default.frag")),
    ("fill", FILL_VS, include_str!("kzgpu/fill.frag")),
    ("transition_crossfade", DEFAULT_VS, include_str!("kzgpu/transition_crossfade.frag")),
    ("transition_universal", DEFAULT_VS, include_str!("kzgpu/transition_universal.frag")),
    ("clip_stencil", DEFAULT_VS, include_str!("kzgpu/clip_stencil.frag")),
    ("clip_mask", DEFAULT_VS, include_str!("kzgpu/clip_mask.frag")),
    ("effect_pointwise", DEFAULT_VS, include_str!("kzgpu/effect_pointwise.frag")),
    ("effect_lut", DEFAULT_VS, include_str!("kzgpu/effect_lut.frag")),
    ("effect_blur", DEFAULT_VS, include_str!("kzgpu/effect_blur.frag")),
    ("mesh2d", MESH2D_VS, include_str!("kzgpu/mesh2d.frag")),
    ("mesh2d_mask", MESH2D_VS, include_str!("kzgpu/mesh2d_mask.frag")),
];

/// The GLSL sources of a built-in program (`ShaderProgram::FromBuiltin`).
pub fn source(name: &str) -> Option<(&'static str, &'static str)> {
    PROGRAMS.iter().find(|p| p.0 == name).map(|p| (p.1, p.2))
}

/// Translates a built-in program to WGSL. Unknown names fail.
pub fn program(name: &str) -> Result<Program> {
    let (vs, fs) = source(name).with_context(|| format!("kzgpu has no built-in program {name:?}"))?;
    translate(vs, fs).with_context(|| format!("kzgpu program {name}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_builtin_program_translates() {
        for (name, _, _) in PROGRAMS {
            let p = program(name).unwrap_or_else(|e| panic!("{name}: {e:#}"));
            assert!(p.vertex_wgsl.contains("@vertex") && p.fragment_wgsl.contains("@fragment"), "{name}");
        }
        assert!(program("missing").is_err());
    }

    #[test]
    fn every_builtin_program_translates_with_console_frontend() {
        for (name, vs, fs) in PROGRAMS {
            let p = crate::glsl_program::translate_console(vs, fs)
                .unwrap_or_else(|e| panic!("{name}: {e:#}"));
            assert!(p.vertex_wgsl.contains("@vertex") && p.fragment_wgsl.contains("@fragment"), "{name}");
        }
    }

    #[test]
    fn mesh2d_interface_matches_the_renderer() {
        // GpuMesh2D.cpp binds a_pos, a_texCoord and a_color and writes these
        // uniforms by name.
        let p = program("mesh2d").unwrap();
        let attrs: Vec<_> = p.attributes.iter().map(|a| a.0.as_str()).collect();
        assert_eq!(attrs, ["a_pos", "a_texCoord", "a_color"]);
        let names: Vec<_> = p.uniforms.iter().map(|u| u.name.as_str()).collect();
        for n in ["a_modelMat4", "a_size", "a_opacity", "a_filterColor", "a_modes", "a_screenColor"] {
            assert!(names.contains(&n), "{n} missing from {names:?}");
        }
        assert_eq!(p.textures[0].name, "s_tex0");
        let mask = program("mesh2d_mask").unwrap();
        let names: Vec<_> = mask.uniforms.iter().map(|u| u.name.as_str()).collect();
        assert!(names.contains(&"a_alphaMulAdd") && names.contains(&"a_threshold"));
    }
}
