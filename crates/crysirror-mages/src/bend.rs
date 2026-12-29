// SPDX-License-Identifier: MPL-2.0
//! Convert SC3 blur passes, mosaic size, waves and mask commands to shared layer filters.

use crate::{
    draw::{HEIGHT, WIDTH},
    scene::background::{WAVE_GRID, Wave},
};
use serde_json::{Value, json};
use std::sync::Arc;

use crysirror_scene::layer::filters::ScreenFilter;

/// A pass of the original's blur spreads so many pixels across and down.
const SPREAD: [f32; 2] = [WIDTH / 480.0, HEIGHT / 255.0];
/// Passes there may be, and the largest squares.
const PASSES: i32 = 8;
const SQUARES: f32 = 20.0;

#[derive(Clone, Debug, PartialEq)]
pub enum Bend {
    /// So many passes of the blur at once, in one direction.
    Blur {
        down: bool,
        passes: i32,
    },
    /// Squares of one color, by their size.
    Mosaic(f32),
    Waves(Arc<[Wave]>),
    /// White wherever it is not black.
    Silhouette,
}

impl Bend {
    /// What makes up a blur of the strength in the shared words: it goes down and across
    /// by turns.
    pub fn blur(strength: i32) -> impl Iterator<Item = Self> {
        let passes = (strength / 2).clamp(0, PASSES);
        [(true, (passes + 1) / 2), (false, passes / 2)]
            .into_iter()
            .filter(|(_, passes)| *passes > 0)
            .map(|(down, passes)| Self::Blur { down, passes })
    }

    pub fn mosaic(size: i32) -> Option<Self> {
        (size > 1).then(|| Self::Mosaic((size as f32).min(SQUARES)))
    }

    /// The program with its numbers, as a layer's filter names it.
    pub fn program(&self) -> Value {
        let size = [WIDTH, HEIGHT];
        let program = match self {
            Self::Blur { down, passes } => {
                let sigma = SPREAD[usize::from(*down)] * (*passes as f32).sqrt();
                ScreenFilter::Blur {
                    vertical: *down,
                    sigma,
                }
                .layer_program(size)
            }
            Self::Mosaic(side) => ScreenFilter::Mosaic(*side).layer_program(size),
            Self::Waves(waves) => WAVE_GRID.layer_program(size, waves.iter().map(Wave::sample)),
            Self::Silhouette => ScreenFilter::Silhouette.layer_program(size),
        };
        json!(program)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crysirror_scene::layer::filters::{MAX_EDGE_WAVES, SCREEN_FILTER as PROGRAM};
    const NUMBERS: usize = 4 * (2 + MAX_EDGE_WAVES);

    #[test]
    fn sc3_turns_wrap_before_uniform_conversion() {
        let wave = Wave {
            edges: 0x13,
            phase: -1,
            frequency: 65537,
            amplitude: 9,
            speed: 0,
        };
        let filter = Bend::Waves(vec![wave].into()).program();
        let params: Vec<u32> = serde_json::from_value(filter["params"].clone()).unwrap();
        assert_eq!(
            &params[4..12],
            &[1.0, 160.0, 90.0, 0.0, 3.0, 9.0, 65535.0, 1.0].map(f32::to_bits)
        );
    }

    #[test]
    fn the_host_can_read_the_program() {
        let program = crysirror_shaders::glsl_filter::translate(PROGRAM).unwrap();
        let names: Vec<_> = program.uniforms.iter().map(|one| &*one.name).collect();
        assert_eq!(names, ["shape", "own", "wave_list"]);
        assert_eq!(program.block_size as usize, 4 * NUMBERS);
        let squares = Bend::Mosaic(8.0).program();
        assert_eq!(squares["params"].as_array().unwrap().len(), NUMBERS);
    }
}
