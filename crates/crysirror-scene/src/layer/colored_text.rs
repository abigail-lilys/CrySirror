// SPDX-License-Identifier: MPL-2.0
use super::{Paint, PositionedGlyph};
use anyhow::{Result, ensure};
use crysirror_core::service::TextMeasurement;

impl Paint {
    /// Lay out adjacent colored spans in a single simple-horizontal-v1 pass.
    /// Colors are straight RGBA. A span boundary never starts a new line.
    /// The returned glyph run clips ink to the supplied local pixel bounds.
    pub fn wrapped_spans(
        layout: &dyn TextMeasurement,
        font: &str,
        size: u16,
        bounds: [u32; 2],
        spans: &[(&str, [u8; 4])],
    ) -> Result<Self> {
        Self::layout_spans(layout, font, size, bounds, spans, None)
    }

    /// Wrap colored spans and space their baselines at a fixed pixel pitch.
    /// The face must use uniform rows. Preserve its ascent, blank rows and
    /// horizontal positions. Reject rows whose origin falls outside the box.
    pub fn wrapped_spans_with_pitch(
        layout: &dyn TextMeasurement,
        font: &str,
        size: u16,
        bounds: [u32; 2],
        spans: &[(&str, [u8; 4])],
        pitch: u16,
    ) -> Result<Self> {
        ensure!(pitch > 0, "zero line pitch");
        let metrics = layout.measure_simple(font, f32::from(size), "")?;
        ensure!(
            metrics.ascent.is_finite()
                && metrics.line_height.is_finite()
                && metrics.line_height > 0.,
            "invalid row metrics"
        );
        Self::layout_spans(layout, font, size, bounds, spans, Some((metrics, pitch)))
    }

    fn layout_spans(
        layout: &dyn TextMeasurement,
        font: &str,
        size: u16,
        bounds: [u32; 2],
        spans: &[(&str, [u8; 4])],
        rows: Option<(crysirror_core::service::TextExtent, u16)>,
    ) -> Result<Self> {
        ensure!(spans.len() <= 65_536, "too many text spans");
        let mut text = String::new();
        for &(part, _) in spans {
            ensure!(part.len() <= 1024 * 1024 - text.len(), "text exceeds 1 MiB");
            text.push_str(part);
        }
        let mut measure = bounds;
        if let Some((metrics, pitch)) = &rows {
            // A pitch shorter than the face's line height can admit more
            // lines than the unadjusted layout would otherwise return.
            let lines = bounds[1].div_ceil(u32::from(*pitch));
            measure[1] = measure[1].max((lines as f32 * metrics.line_height).ceil() as u32);
        }
        let positions = layout.position_wrapped(font, size, &text, measure)?;
        ensure!(positions.len() <= 65_536, "wrapped glyph budget");
        let mut colors = spans.iter().flat_map(|&(part, color)| {
            part.chars()
                .filter(|ch| !ch.is_control())
                .map(move |ch| (ch, color))
        });
        let mut glyphs = Vec::with_capacity(positions.len());
        for placement in positions {
            let Some((character, color)) = colors.next() else {
                anyhow::bail!("extra wrapped glyph");
            };
            ensure!(character == placement.character, "wrapped scalar mismatch");
            let mut baseline = placement.baseline;
            if let Some((metrics, pitch)) = &rows {
                let offset = baseline[1] - metrics.ascent;
                let line = (offset / metrics.line_height).round();
                ensure!(
                    line >= 0. && (offset - line * metrics.line_height).abs() <= 1. / 64.,
                    "nonuniform text baselines"
                );
                let y = line * f32::from(*pitch);
                ensure!(y < bounds[1] as f32, "text row outside pitch bounds");
                baseline[1] = metrics.ascent + y;
            }
            glyphs.push(PositionedGlyph {
                character,
                baseline,
                color: Some(color),
                crop: Some([0., 0., bounds[0] as f32, bounds[1] as f32]),
                font: None,
                style: None,
                size: None,
                bold: None,
                horizontal_scale: None,
                font_width: None,
                cell_width: None,
                image: None,
            });
        }
        let paint = Self::GlyphRun {
            font: font.to_owned(),
            size: f32::from(size),
            color: [255; 4],
            glyphs,
            bold: false,
            blur: None,
            outline: None,
            reveal: None,
        };
        paint.validate()?;
        Ok(paint)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crysirror_core::service::{SimpleTextPlacement, TextExtent};

    struct Layout(char);
    impl TextMeasurement for Layout {
        fn measure_simple(&self, _: &str, _: f32, _: &str) -> crysirror_core::Result<TextExtent> {
            Ok(TextExtent {
                advance: 0.,
                ascent: 18.,
                descent: -6.,
                line_height: 24.,
            })
        }

        fn position_wrapped(
            &self,
            _: &str,
            _: u16,
            text: &str,
            bounds: [u32; 2],
        ) -> crysirror_core::Result<Vec<SimpleTextPlacement>> {
            assert_eq!(text, "A\t月\nB");
            assert!(matches!(bounds, [120, 48 | 72 | 96]));
            Ok(vec![
                SimpleTextPlacement {
                    character: 'A',
                    baseline: [0., 18.],
                },
                SimpleTextPlacement {
                    character: self.0,
                    baseline: [41.5, 18.],
                },
                SimpleTextPlacement {
                    character: 'B',
                    baseline: [0., 42.],
                },
            ])
        }
    }

    #[test]
    fn pitch_changes_rows_without_moving_the_first_baseline_or_changing_ink() -> Result<()> {
        let ink = [145, 170, 255, 212];
        let spans = [("A\t月\n", [255; 4]), ("B", ink)];
        let layout = |height, pitch| {
            Paint::wrapped_spans_with_pitch(&Layout('月'), "font", 24, [120, height], &spans, pitch)
        };
        for (height, pitch) in [(72, 36), (48, 12)] {
            let Paint::GlyphRun { glyphs, .. } = layout(height, pitch)? else {
                unreachable!()
            };
            assert_eq!(glyphs[1].baseline, [41.5, 18.]);
            assert_eq!(glyphs[2].baseline, [0., 18. + f32::from(pitch)]);
            assert_eq!(glyphs[2].color, Some(ink));
            assert_eq!(glyphs[2].crop, Some([0., 0., 120., height as f32]));
        }
        assert!(layout(48, 0).is_err());
        assert!(layout(48, 48).is_err());
        Ok(())
    }

    #[test]
    fn spans_preserve_baselines_and_skip_controls_when_assigning_colors() -> Result<()> {
        let blue = [98, 188, 255, 255];
        let spans = [("A\t", blue), ("月\n", [255; 4]), ("B", blue)];
        let paint = |ch| Paint::wrapped_spans(&Layout(ch), "font", 24, [120, 48], &spans);
        let Paint::GlyphRun { glyphs, .. } = paint('月')? else {
            unreachable!()
        };
        assert_eq!(glyphs[1].baseline, [41.5, 18.]);
        assert_eq!(
            glyphs.iter().map(|g| g.color.unwrap()).collect::<Vec<_>>(),
            [blue, [255; 4], blue]
        );
        assert!(glyphs.iter().all(|g| g.crop == Some([0., 0., 120., 48.])));
        assert!(paint('日').is_err());
        Ok(())
    }
}
