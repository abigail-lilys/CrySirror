// Copyright (c) 2026 CrySirror contributors.
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. https://mozilla.org/MPL/2.0/.
//! Reusable GPU subtree transition descriptions, independent of any native VM.
use super::*;
pub use crysirror_image::layer_ex::{GlitchFrame, GlitchParams, GlitchTransition};
/// Maximum per-axis radius supported by the bounded GPU tile filter.
pub const MAX_TRANSITION_BLUR_RADIUS: u32 = 128;
/// Edge at which the incoming image enters a scroll transition.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ScrollEdge {
    Left,
    Top,
    Right,
    Bottom,
}

/// Input that remains stationary as the other slides across it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ScrollInput {
    Outgoing,
    Incoming,
}

/// A scoped, renderer-owned transition between two isolated subtree inputs.
/// Filters use encoded byte-domain pixels, edge replication and bounded radii.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum SubtreeTransitionEffect {
    /// Increasing blur of the old input and decreasing blur of the new one,
    /// followed by gamma-space byte-weight blending. Static inputs are GPU
    /// snapshots; dynamic inputs are recaptured each frame.
    Blur {
        /// Maximum old-input box radius [horizontal, vertical], in pixels.
        before: [u32; 2],
        /// Maximum new-input radius, decreasing toward zero.
        after: [u32; 2],
        /// Recapture changing inputs every frame; false freezes first ready inputs.
        #[serde(default)]
        dynamic: bool,
    },
    /// Grayscale, clamped-edge box-blurred rule image, optionally inverted,
    /// controlling a rule wipe. Acceleration matches the legacy pow curve.
    Dim {
        /// Client-scoped immutable rule image and wipe softness.
        rule: RuleWipe,
        /// Rule box radius [horizontal, vertical], before optional inversion.
        blur: [u32; 2],
        /// Invert the filtered grayscale level (255 minus the result).
        #[serde(default)]
        negative: bool,
        /// Above one: t^a; below minus one: 1-(1-t)^(-a); otherwise linear.
        #[serde(default = "default_acceleration")]
        acceleration: f64,
    },
    /// Block/line displacement with channel splitting (KiriKiri
    /// GlitchEffect `glitch`/`fadeglitch`). Each frame regenerates its
    /// field from `seed + elapsed_ms`; inputs are recaptured every frame.
    /// A `fade` transition may use its destination as its own source.
    Glitch {
        params: GlitchParams,
        mode: GlitchTransition,
        #[serde(default)]
        seed: u64,
    },
    /// Slide two subtrees across a shared rectangle, copying one input per pixel.
    Scroll {
        /// Edge where the incoming image appears.
        from: ScrollEdge,
        /// Keep this input fixed; when omitted, both inputs move together.
        #[serde(default)]
        stationary: Option<ScrollInput>,
    },
    /// Centered zoom of the old and new subtrees with a byte-domain dissolve.
    ZoomFade {
        /// Old image's final scale in percent.
        outgoing_percent: u32,
        /// New image's initial scale in percent.
        incoming_percent: u32,
    },
    /// A divisible scanline program (wave, mosaic, turn, rotate, ripple,
    /// row slide, channel fade, column spin) evaluated into a per-frame
    /// integer table over the destination root rectangle.
    Scanline { program: ScanlineProgram },
}
pub use crysirror_image::scanline_transition::{Frame as ScanlineFrame, LayerBlend, Program as ScanlineProgram};
fn default_acceleration() -> f64 {
    1.
}
impl SubtreeTransitionEffect {
    pub fn validate(&self) -> Result<()> {
        let radius = match self {
            Self::Scroll { .. } => return Ok(()),
            // Options are checked against the root size when a frame is built.
            Self::Scanline { program } => return program.validate_options(),
            Self::Blur { before, after, .. } => {
                ensure!(
                    before
                        .iter()
                        .chain(after)
                        .all(|r| *r <= MAX_TRANSITION_BLUR_RADIUS),
                    "transition blur radius limit"
                );
                return Ok(());
            }
            Self::Glitch { params, mode, .. } => {
                params.validate()?;
                return mode.validate();
            }
            Self::ZoomFade { outgoing_percent, incoming_percent } => {
                ensure!(*outgoing_percent > 0 && *incoming_percent > 0, "positive zoom fade scales");
                return Ok(());
            }
            Self::Dim {
                rule,
                blur,
                acceleration,
                ..
            } => {
                ensure!(
                    acceleration.is_finite(),
                    "transition acceleration must be finite"
                );
                ensure!(
                    !rule.asset.is_empty() && rule.asset.len() <= 512 && rule.vague <= 4096,
                    "dim rule asset/vague"
                );
                blur
            }
        };
        ensure!(
            radius.iter().all(|r| *r <= MAX_TRANSITION_BLUR_RADIUS),
            "transition blur radius limit"
        );
        Ok(())
    }
    /// Progress curve; blur intentionally stays linear (the native provider
    /// parses accel but never calls its otherwise-defined curve function).
    pub fn progress(&self, elapsed_ms: u64, duration_ms: u64) -> f64 {
        let t = (elapsed_ms as f64 / duration_ms.max(1) as f64).clamp(0., 1.);
        match self {
            Self::Dim { acceleration, .. } if *acceleration > 1. => t.powf(*acceleration),
            Self::Dim { acceleration, .. } if *acceleration < -1. => {
                1. - (1. - t).powf(-*acceleration)
            }
            _ => t,
        }
    }
    /// Radius for a frame, using truncation of the linear native time ratio.
    pub fn radii(&self, elapsed_ms: u64, duration_ms: u64) -> ([u32; 2], [u32; 2]) {
        let t = self.progress(elapsed_ms, duration_ms);
        match self {
            Self::Blur { before, after, .. } => (
                before.map(|n| (f64::from(n) * t).floor() as u32),
                after.map(|n| (f64::from(n) * (1. - t)).floor() as u32),
            ),
            Self::Dim { blur, .. } => (*blur, [0, 0]),
            Self::Glitch { .. } | Self::ZoomFade { .. } | Self::Scroll { .. } | Self::Scanline { .. } => ([0, 0], [0, 0]),
        }
    }
    /// Integer blend phase and inverse endpoint scales for centered sampling.
    pub fn zoom_sample(&self, elapsed_ms: u64, duration_ms: u64) -> Option<(u8, [f32; 2])> {
        let Self::ZoomFade { outgoing_percent, incoming_percent } = self else { return None };
        let duration = duration_ms.max(1);
        let phase = (u128::from(elapsed_ms.min(duration)) * 255 / u128::from(duration)) as u8;
        let t = f64::from(phase) / 255.0;
        let before = 1.0 + (f64::from(*outgoing_percent) / 100.0 - 1.0) * t;
        let after = 1.0 + (f64::from(*incoming_percent) / 100.0 - 1.0) * (1.0 - t);
        Some((phase, [(1.0 / before) as f32, (1.0 / after) as f32]))
    }
    /// The table of a scanline program frame over a `size` root.
    pub fn scanline_frame(&self, elapsed_ms: u64, duration_ms: u64, size: [u32; 2]) -> Option<Result<ScanlineFrame>> {
        let Self::Scanline { program } = self else { return None };
        Some(program.frame(elapsed_ms, duration_ms, size))
    }
    /// A transition of one subtree (no exchange input) is allowed to name its
    /// destination as source; only an old-image fade can.
    pub fn allows_self_source(&self) -> bool {
        matches!(self, Self::Glitch { mode: GlitchTransition::Fade { fade_in: false, .. }, .. })
    }
    /// The glitch field and row choices of a frame over a `size` root.
    pub fn glitch_frame(&self, elapsed_ms: u64, duration_ms: u64, size: [u32; 2]) -> Option<GlitchFrame> {
        let Self::Glitch { params, mode, seed } = self else { return None };
        let t = self.progress(elapsed_ms, duration_ms);
        Some(mode.frame(params, size, t, seed.wrapping_add(elapsed_ms)))
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn independent_effect_curves_radii_and_limits() {
        let blur = SubtreeTransitionEffect::Blur {
            before: [32, 16],
            after: [8, 4],
            dynamic: false,
        };
        assert_eq!(blur.radii(250, 1000), ([8, 4], [6, 3]));
        assert_eq!(blur.progress(1000, 1000), 1.);
        let mut dim = SubtreeTransitionEffect::Dim {
            rule: RuleWipe {
                asset: "mask.png".into(),
                vague: 64,
            },
            blur: [16, 8],
            negative: true,
            acceleration: 2.,
        };
        assert_eq!(dim.progress(500, 1000), 0.25);
        assert!(dim.validate().is_ok());
        if let SubtreeTransitionEffect::Dim { acceleration, .. } = &mut dim {
            *acceleration = -2.;
        }
        assert_eq!(dim.progress(500, 1000), 0.75);
        assert!(
            SubtreeTransitionEffect::Blur {
                before: [129, 0],
                after: [0, 0],
                dynamic: true
            }
            .validate()
            .is_err()
        );
    }
}
