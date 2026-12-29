// Copyright (c) 2026 CrySirror contributors.
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. A copy is available at https://mozilla.org/MPL/2.0/.
//! Whole-pixel sine row copying. Parameter semantics checked against
//! wamsoft/layerExRaster a4c9be0c7510cca552e27c0c3e931b2eaee399af.
use crate::ImageSurface;
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
/// Sine row displacement. Unlike sampling distortion, uncovered destination
/// pixels retain their old values. Displacement truncates toward zero; the phase
/// advances per row from -omega*time/cycle*(image_height/2), with integer height/2.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SineRowCopy {
    pub amplitude: i32,
    pub lines: i32,
    pub cycle: i32,
    pub time: i64,
}
impl ImageSurface {
    pub fn sine_copy_from(
        &self,
        source: &Self,
        spec: &SineRowCopy,
        check: &dyn Fn() -> Result<()>,
    ) -> Result<Self> {
        self.sine_copy_region(Some(source), spec, [0, 0, self.width, self.height], check)
    }

    /// Copy inside [left, top, width, height]. With no external source the
    /// worker reads its own writes in increasing x order, as in copyRaster.
    pub fn sine_copy_region(
        &self,
        source: Option<&Self>,
        spec: &SineRowCopy,
        [left, top, w, h]: [u32; 4],
        check: &dyn Fn() -> Result<()>,
    ) -> Result<Self> {
        self.validate()?;
        if let Some(src) = source {
            src.validate()?;
        }
        ensure!(
            left.checked_add(w).is_some_and(|v| v <= self.width)
                && top.checked_add(h).is_some_and(|v| v <= self.height),
            "row-copy clip"
        );
        ensure!(
            u64::from(self.width) * u64::from(self.height) <= crate::effects::MAX_EFFECT_PIXELS,
            "row-copy pixel budget"
        );
        if source.is_some_and(|src| [self.width, self.height] != [src.width, src.height])
            || spec.lines == 0
            || spec.cycle == 0
        {
            return Ok(self.clone());
        }
        let omega = std::f64::consts::TAU / f64::from(spec.lines);
        let mut phase =
            -omega * spec.time as f64 / f64::from(spec.cycle) * f64::from(self.height / 2);
        let mut out = self.clone();
        let width = self.width as usize;
        phase += omega * f64::from(top);
        for y in top as usize..(top + h) as usize {
            check()?;
            let shift = (phase.sin() * f64::from(spec.amplitude)) as i32;
            phase += omega;
            let count = i64::from(w) - i64::from(shift).abs();
            if count <= 0 {
                continue;
            }
            let sx = (-i64::from(shift)).max(0) as usize;
            let dx = i64::from(shift).max(0) as usize;
            let from = (y * width + left as usize + sx) * 4;
            let to = (y * width + left as usize + dx) * 4;
            let len = count as usize * 4;
            if let Some(src) = source {
                out.rgba[to..to + len].copy_from_slice(&src.rgba[from..from + len]);
            } else if to > from {
                // A right shift repeats the leading pixels. A whole-row
                // memmove would incorrectly read a snapshot of the overlap.
                for offset in (0..len).step_by(4) {
                    out.rgba
                        .copy_within(from + offset..from + offset + 4, to + offset);
                }
            } else if to < from {
                out.rgba.copy_within(from..from + len, to);
            }
        }
        Ok(out)
    }
}
