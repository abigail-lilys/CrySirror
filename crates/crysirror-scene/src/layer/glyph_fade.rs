// SPDX-License-Identifier: MPL-2.0
use super::Paint;
use anyhow::{Result, ensure};

/// Fixed-point sequential fade over a positioned, plain-color glyph run.
/// All times use the caller's integer clock units. Sampling is independent
/// of frame delivery and never mutates the original ink or placement.
pub struct GlyphFade {
    paint: Paint,
    ends: Vec<u64>,
    interval: u64,
    duration: u64,
}

impl GlyphFade {
    /// Keep an already-visible prefix, then spend one interval per charged
    /// scalar. Round each row's total duration down to a multiple of
    /// `line_quantum` (one for continuous timing). A new baseline starts a row.
    pub fn new(
        paint: Paint,
        initial: usize,
        interval: u32,
        line_quantum: u32,
        free: impl Fn(char) -> bool,
    ) -> Result<Self> {
        paint.validate()?;
        let Paint::GlyphRun {
            glyphs,
            reveal: None,
            ..
        } = &paint
        else {
            anyhow::bail!("glyph fade requires static positioned text")
        };
        ensure!(
            interval > 0 && line_quantum > 0 && initial <= glyphs.len(),
            "invalid glyph fade timing or prefix"
        );
        let interval = u64::from(interval);
        let quantum = u64::from(line_quantum);
        let mut ends = vec![0; initial];
        let mut time = 0;
        let mut line = None;
        let mut first = initial;
        for (index, glyph) in glyphs.iter().enumerate().skip(initial) {
            ensure!(
                glyph.image.is_none() && glyph.style.is_none(),
                "glyph fade requires plain ink"
            );
            if line != Some(glyph.baseline[1]) {
                time -= time % quantum;
                // A rounded row can end before the final cell's full interval.
                for end in &mut ends[first..] {
                    *end = (*end).min(time);
                }
                first = index;
                line = Some(glyph.baseline[1]);
            }
            if !free(glyph.character) {
                time += interval;
            }
            ends.push(time);
        }
        Ok(Self {
            paint,
            ends,
            interval,
            duration: time - time % quantum,
        })
    }

    /// Return a visible prefix with the current glyph's alpha modulated,
    /// or None when the caller can display the full run. The first unit of
    /// a cell contributes ink at its start.
    pub fn sample(&self, elapsed: u64) -> Option<Paint> {
        if elapsed >= self.duration {
            return None;
        }
        let i = self.ends.partition_point(|&end| end <= elapsed);
        let mut paint = self.paint.clone();
        let Paint::GlyphRun { glyphs, color, .. } = &mut paint else {
            unreachable!()
        };
        glyphs.truncate(i + 1);
        let start = i.checked_sub(1).map_or(0, |j| self.ends[j]);
        let ink = glyphs[i].color.get_or_insert(*color);
        ink[3] = (u64::from(ink[3]) * (elapsed - start + 1) / self.interval) as u8;
        Some(paint)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::layer::PositionedGlyph;

    #[test]
    fn fade_preserves_prefix_skips_spaces_and_resets_at_a_wrapped_line() -> Result<()> {
        let run: Paint = serde_json::from_value(serde_json::json!({
            "kind":"glyph_run","font":"a","size":24,"color":[255,255,255,255],
            "glyphs":[
                {"character":"a","baseline":[0,20]},
                {"character":" ","baseline":[10,20]},
                {"character":"b","baseline":[20,20],"color":[1,2,3,180]},
                {"character":"c","baseline":[0,44]}
            ]
        }))?;
        let fade = GlyphFade::new(run, 1, 6, 4, |c| c == ' ')?;
        let visible = |t| -> Vec<PositionedGlyph> {
            let Paint::GlyphRun { glyphs, .. } = fade.sample(t).unwrap() else {
                panic!()
            };
            glyphs
        };
        assert_eq!(visible(0).len(), 3);
        assert_eq!(visible(2)[2].color, Some([1, 2, 3, 90]));
        let next = visible(4);
        assert_eq!(next[2].color, Some([1, 2, 3, 180]));
        assert_eq!(next[3].color, Some([255, 255, 255, 42]));
        assert!(fade.sample(8).is_none());
        assert_eq!(visible(0)[2].color, Some([1, 2, 3, 30]));
        Ok(())
    }
}
