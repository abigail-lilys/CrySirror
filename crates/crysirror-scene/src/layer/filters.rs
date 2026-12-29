// SPDX-License-Identifier: MPL-2.0
//! Pixel-space layer filters. The caller supplies dimensions and animation
//! state for one frame. The host owns shader translation and presentation.
//! Derived from the original MPL-2.0 Leaf and MAGES. adapter filters.
//! The native reference revisions are listed in those crates' SOURCE.json.
use super::LayerProgram;

/// Pixel displacement and coverage fragment source.
pub const DISPLACEMENT: &str = include_str!("displacement.glsl");
/// Opaque screen and mask fragment source.
pub const SCREEN_FILTER: &str = include_str!("screen_filter.glsl");

fn program(source: &str, words: &[f32]) -> LayerProgram {
    LayerProgram {
        glsl: source.to_owned(),
        params: words.iter().map(|x| x.to_bits()).collect(),
        images: Vec::new(),
        nearest: true,
    }
}

/// Positions and distances use canvas pixels. One turn is a complete cycle.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Displacement {
    /// Sample displaced rows with a periodic vertical offset.
    Waves { height: f32, turn: f32 },
    /// Underwater distortion with a 40×30 pixel scale at unit strength.
    Water { much: f32, turn: f32 },
    /// Rings from the middle. Time goes from 0 to 1.
    Rings(f32),
    /// Rows move to the sides and come in again on the other side.
    Lines { width: f32, turn: f32 },
    /// Reveal a fraction of pixels using a deterministic seed.
    Specks { much: f32, seed: u16 },
    /// Two copies part to the sides, 0 to 1.
    Apart(f32),
    /// A lens at a place that pulls by so many pixels.
    Lens {
        at: [f32; 2],
        pull: f32,
        round: bool,
    },
    /// Rain ripples indexed by elapsed ticks and a placement seed.
    Drops { time: f32, seed: u16 },
    /// Pixelate in square cells of the given side length.
    Squares(f32),
}

impl Displacement {
    /// Fragment mode and its four parameters.
    fn numbers(self) -> (u8, [f32; 4]) {
        match self {
            Self::Waves { height, turn } => (0, [height, turn, 0.0, 0.0]),
            Self::Water { much, turn } => (1, [much, turn, 0.0, 0.0]),
            Self::Rings(time) => (2, [(time * 128.0).floor().clamp(0.0, 127.0), 0.0, 0.0, 0.0]),
            Self::Lines { width, turn } => (3, [width, turn, 0.0, 0.0]),
            Self::Specks { much, seed } => (4, [much, f32::from(seed), 0.0, 0.0]),
            Self::Apart(far) => (5, [far, 0.0, 0.0, 0.0]),
            Self::Lens {
                at: [x, y],
                pull,
                round: false,
            } => (6, [x, y, pull, pull * 0.75]),
            Self::Lens {
                at: [x, y], pull, ..
            } => (7, [x, y, pull, 0.0]),
            Self::Drops { time, seed } => (8, [time, f32::from(seed), 0.0, 0.0]),
            Self::Squares(side) => (9, [side.max(1.0), 0.0, 0.0, 0.0]),
        }
    }

    /// Build a retained layer program, preserving source alpha.
    pub fn layer_program(self, [width, height]: [f32; 2]) -> LayerProgram {
        let (kind, [b0, b1, b2, b3]) = self.numbers();
        program(
            DISPLACEMENT,
            &[f32::from(kind), width, height, 0.0, b0, b1, b2, b3],
        )
    }

    /// Serialize the filter for a layer command.
    pub fn program(self, size: [f32; 2]) -> serde_json::Value {
        serde_json::json!(self.layer_program(size))
    }
}

/// The screen program's std140 wave array capacity.
pub const MAX_EDGE_WAVES: usize = 20;
const WORDS: usize = 4 * (2 + MAX_EDGE_WAVES);

fn screen(size: [f32; 2], kind: f32, own: [f32; 4]) -> [f32; WORDS] {
    let mut words = [0.0; WORDS];
    words[..4].copy_from_slice(&[kind, size[0], size[1], 0.0]);
    words[4..8].copy_from_slice(&own);
    words
}

/// Filters that flatten a snapshot or derive a binary mask.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ScreenFilter {
    /// One axis of a Gaussian blur, limited to 34 taps on either side.
    Blur { vertical: bool, sigma: f32 },
    /// Square size in pixels.
    Mosaic(f32),
    /// White for non-black RGB, transparent otherwise.
    Silhouette,
}

impl ScreenFilter {
    /// Emit an opaque snapshot or binary mask at the supplied pixel size.
    pub fn layer_program(self, size: [f32; 2]) -> LayerProgram {
        let words = match self {
            Self::Blur { vertical, sigma } => {
                let [x, y] = if vertical { [0.0, 1.0] } else { [1.0, 0.0] };
                let sigma = sigma.max(0.001);
                screen(size, 0.0, [x, y, sigma, (3.0 * sigma).ceil().min(34.0)])
            }
            Self::Mosaic(side) => screen(size, 1.0, [side.max(1.0), 0.0, 0.0, 0.0]),
            Self::Silhouette => screen(size, 3.0, [0.0; 4]),
        };
        program(SCREEN_FILTER, &words)
    }
}

/// Outward displacement of selected boundaries, sampled once per grid mark.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct EdgeWave {
    /// Left, right, top and bottom use bits 0 through 3 respectively.
    pub edges: u8,
    /// Displacement in pixels.
    pub amplitude: f32,
    /// Initial phase in units of 1/65536 turn.
    pub phase: u16,
    /// Phase advance before sampling each mark, including the first.
    pub frequency: u16,
}

/// Sample positions for the mesh and inverse texture lookup. Dimensions
/// include endpoints. Both paths use at least two samples on each axis
/// and consume at most MAX_EDGE_WAVES contributions in caller order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WaveGrid {
    /// Horizontal sample count.
    pub columns: u16,
    /// Vertical sample count.
    pub rows: u16,
}

impl WaveGrid {
    /// Use inverse sampling when the input is a captured screen.
    pub fn layer_program(
        self,
        size: [f32; 2],
        waves: impl IntoIterator<Item = EdgeWave>,
    ) -> LayerProgram {
        let mut words = screen(
            size,
            2.0,
            [
                0.0,
                self.columns.max(2) as f32,
                self.rows.max(2) as f32,
                0.0,
            ],
        );
        for (i, wave) in waves.into_iter().take(MAX_EDGE_WAVES).enumerate() {
            let offset = 8 + i * 4;
            words[offset..offset + 4].copy_from_slice(&[
                (wave.edges & 15) as f32,
                wave.amplitude,
                wave.phase as f32,
                wave.frequency as f32,
            ]);
            words[4] = (i + 1) as f32;
        }
        program(SCREEN_FILTER, &words)
    }

    /// Emit two triangles per sampled cell in painter order. The callback
    /// receives destination pixels and normalized source coordinates. The
    /// last row and column are always included, even for a partial step.
    pub fn triangles(
        self,
        [width, height]: [f32; 2],
        step: u16,
        waves: impl IntoIterator<Item = EdgeWave>,
        mut emit: impl FnMut([f32; 2], [f32; 2]),
    ) {
        let waves: Vec<_> = waves.into_iter().take(MAX_EDGE_WAVES).collect();
        let (columns, rows) = (
            usize::from(self.columns.max(2)),
            usize::from(self.rows.max(2)),
        );
        let step = usize::from(step.max(1));
        let edge = |bit: u8, count, at, sign: f32| {
            let mut edge = vec![at; count];
            for wave in waves.iter().filter(|w| w.edges & bit != 0) {
                let mut phase = wave.phase;
                for v in &mut edge {
                    phase = phase.wrapping_add(wave.frequency);
                    let angle = phase as f32 * std::f32::consts::TAU / 65536.0;
                    *v += wave.amplitude * (angle.sin() + sign);
                }
            }
            edge
        };
        let left = edge(1, rows, 0.0, -1.0);
        let right = edge(2, rows, width, 1.0);
        let top = edge(4, columns, 0.0, -1.0);
        let bottom = edge(8, columns, height, 1.0);
        for y in (0..rows - 1).step_by(step) {
            let y1 = (y + step).min(rows - 1);
            for x in (0..columns - 1).step_by(step) {
                let x1 = (x + step).min(columns - 1);
                for (i, j) in [(x, y), (x1, y), (x, y1), (x1, y), (x1, y1), (x, y1)] {
                    let u = i as f32 / (columns - 1) as f32;
                    let v = j as f32 / (rows - 1) as f32;
                    emit(
                        [
                            left[j] + (right[j] - left[j]) * u,
                            top[i] + (bottom[i] - top[i]) * v,
                        ],
                        [u, v],
                    );
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn partial_cells_preserve_uv_and_edge_phase_wraps() {
        let grid = WaveGrid {
            columns: 4,
            rows: 3,
        };
        let wave = EdgeWave {
            edges: 2,
            amplitude: 4.0,
            phase: 49152,
            frequency: 32768,
        };
        let mut vertices = Vec::new();
        grid.triangles([90.0, 40.0], 2, [wave], |pos, uv| vertices.push((pos, uv)));
        assert_eq!(vertices.len(), 12);
        assert_eq!(vertices[0], ([0.0, 0.0], [0.0, 0.0]));
        assert_eq!(vertices[7], ([98.0, 0.0], [1.0, 0.0]));
        assert_eq!(vertices[10], ([98.0, 40.0], [1.0, 1.0]));
        let p = grid.layer_program([90.0, 40.0], [wave; 25]);
        assert_eq!(p.params[4..7], [20.0, 4.0, 3.0].map(f32::to_bits));
        assert_eq!(p.params.len(), WORDS);
        assert!(p.nearest && p.images.is_empty());
    }

    #[test]
    fn masks_and_opaque_filters_have_distinct_modes() {
        for (effect, kind) in [
            (
                ScreenFilter::Blur {
                    vertical: false,
                    sigma: 3.0,
                },
                0.0f32,
            ),
            (ScreenFilter::Mosaic(8.0), 1.0),
            (ScreenFilter::Silhouette, 3.0),
        ] {
            let p = effect.layer_program([64.0, 32.0]);
            assert_eq!(p.params[0], kind.to_bits());
            assert_eq!(p.params.len(), WORDS);
        }
    }
}

/// Colorize luminance and mix with the source in gamma-encoded RGB.
/// Channel order is RGB. The mapping is max(0, luma * gain + offset)
/// raised to each channel's exponent. Alpha is preserved.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LumaTone {
    pub weights: [f32; 3],
    pub gain: [f32; 3],
    pub offset: [f32; 3],
    pub exponent: [f32; 3],
}

impl LumaTone {
    /// Build a linear-sampled filter for a picture or a backdrop.
    pub fn layer_program(self, amount: f32) -> anyhow::Result<LayerProgram> {
        self.with_adjustments(amount, None, [1.; 3], [0.; 4])
    }

    /// Apply a 256×1 opaque RGB lookup before measuring luminance. Each
    /// gamma-encoded source channel selects its own truncated byte index.
    pub fn with_curve(self, amount: f32, asset: &str) -> anyhow::Result<LayerProgram> {
        self.with_adjustments(amount, Some(asset), [1.; 3], [0.; 4])
    }

    /// Apply an optional RGB lookup, byte-domain channel gains, then an
    /// RGB target mix (fourth channel = amount) before computing luma.
    /// Unit gains bypass quantization. Non-unit gains use truncated input
    /// and output bytes and saturate at 255. Alpha passes through.
    pub fn with_adjustments(
        self,
        amount: f32,
        curve: Option<&str>,
        channel_gain: [f32; 3],
        color_mix: [f32; 4],
    ) -> anyhow::Result<LayerProgram> {
        anyhow::ensure!(
            curve.is_none_or(|asset| !asset.is_empty()),
            "empty tone curve asset"
        );
        let unit = |v: f32| (0.0..=1.0).contains(&v);
        anyhow::ensure!(
            unit(amount)
                && color_mix.into_iter().all(unit)
                && channel_gain
                    .into_iter()
                    .all(|v| (0.0..=65504.).contains(&v))
                && self.weights.into_iter().all(unit)
                && (self.weights.iter().sum::<f32>() - 1.).abs() < 1e-5
                && self.gain.into_iter().all(|v| (0.0..=4.0).contains(&v))
                && self.offset.into_iter().all(|v| (-1.0..=1.0).contains(&v))
                && self
                    .exponent
                    .into_iter()
                    .all(|v| (0.01..=16.0).contains(&v)),
            "invalid luminance tone parameters"
        );
        let mut words = [0.; 24];
        for (dst, src) in
            words
                .chunks_exact_mut(4)
                .zip([self.weights, self.gain, self.offset, self.exponent])
        {
            dst[..3].copy_from_slice(&src);
        }
        words[3] = amount;
        words[16..20].copy_from_slice(&color_mix);
        words[20..23].copy_from_slice(&channel_gain);
        words[23] = if channel_gain == [1.; 3] { 0. } else { 1. };
        let mut result = program(include_str!("luma_tone.glsl"), &words);
        if let Some(asset) = curve {
            result.images.push(asset.to_owned());
            result.glsl.push_str(include_str!("luma_curve.glsl"));
        } else {
            result.glsl.push_str("\nvoid main() {\n    vec4 src = texture2D(uSampler, vTextureCoord);\n    gl_FragColor = applyTone(src, src.rgb / max(src.a, 0.000001));\n}\n");
        }
        result.nearest = false;
        Ok(result)
    }
}

/// Side of a picture from which a feathered wipe grows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WipeOrigin {
    Left,
    Right,
    Top,
    Bottom,
}

impl WipeOrigin {
    /// Preserve premultiplied color and alpha under a moving byte coverage
    /// ramp. Extent and feather are counted in whole rows or columns. At
    /// zero progress the layer is transparent, at one it is fully visible.
    pub fn feathered(
        self,
        extent: u16,
        feather: u16,
        progress: f32,
    ) -> anyhow::Result<LayerProgram> {
        anyhow::ensure!(
            extent > 0 && (1..=extent).contains(&feather) && (0.0..=1.0).contains(&progress),
            "invalid feathered wipe"
        );
        let (x, y) = match self {
            Self::Left => (1., 0.),
            Self::Right => (-1., 0.),
            Self::Top => (0., 1.),
            Self::Bottom => (0., -1.),
        };
        let extent = f32::from(extent);
        let width = f32::from(feather);
        let start = ((extent + width) * progress - width).trunc();
        let peak = (255. * (width + start.min(0.)) / width).floor();
        Ok(program(
            include_str!("feathered_wipe.glsl"),
            &[x, y, extent, width, start.max(0.), peak, 0., 0.],
        ))
    }
}

#[test]
fn feathered_wipe_clips_a_ramp_at_both_ends() {
    let params = |p| WipeOrigin::Bottom.feathered(1080, 300, p).unwrap().params[4..6].to_vec();
    assert_eq!(params(0.), [0, 0]);
    assert_eq!(params(0.5), [390f32.to_bits(), 255f32.to_bits()]);
    assert_eq!(params(1.), [1080f32.to_bits(), 255f32.to_bits()]);
    for (extent, feather, p) in [
        (0, 1, 1.),
        (4, 0, 1.),
        (4, 5, 0.),
        (4, 1, f32::NAN),
        (4, 1, -0.01),
    ] {
        assert!(WipeOrigin::Left.feathered(extent, feather, p).is_err());
    }
}
