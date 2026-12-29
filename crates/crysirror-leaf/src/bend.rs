// SPDX-License-Identifier: MPL-2.0
//! Native commands select the shared displacement and supply its phase.
pub use crysirror_scene::layer::filters::{DISPLACEMENT as PROGRAM, Displacement as Bend};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_host_can_read_the_program() {
        let program = crysirror_shaders::glsl_filter::translate(PROGRAM).unwrap();
        let names: Vec<_> = program.uniforms.iter().map(|one| &*one.name).collect();
        assert_eq!(names, ["a", "b"]);
        assert_eq!(program.block_size, 32);
        let squares = Bend::Squares(8.0).program([800.0, 600.0]);
        assert_eq!(squares["params"].as_array().unwrap().len(), 8);
    }
}
