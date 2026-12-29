// SPDX-License-Identifier: MPL-2.0
//! Cropped coverage for a simple horizontal line spanning several authorised
//! faces. Positioning, advance and decoration metrics come from the same font
//! snapshots as the layer text path. A synthetic bold copy adds no advance.
use anyhow::{Result, ensure};
use crysirror_core::service::{FontLibrary, GlyphCell, TextMeasurement};

pub struct Span<'a> {
    pub font: &'a str,
    pub text: &'a str,
    pub size: u16,
    pub offset_y: i32,
    /// Bold, underline, strikeout. Pass false for pre-styled bitmap faces.
    pub style: [bool; 3],
}
const LIMIT: usize = 16 << 20;
pub fn raster<'a>(
    library: &dyn FontLibrary,
    layout: &dyn TextMeasurement,
    spans: impl Iterator<Item = Span<'a>>,
) -> Result<Option<GlyphCell>> {
    let mut spans = spans.peekable();
    let mut pen = 0f32;
    let mut cells = Vec::new();
    let mut work = 0usize;
    let (mut l, mut t, mut r, mut b) = (i64::MAX, i64::MAX, i64::MIN, i64::MIN);
    while let Some(span) = spans.next() {
        let [bold, underline, strikeout] = span.style;
        let size = f32::from(span.size);
        let positions = layout.position_simple(span.font, span.size, span.text)?;
        ensure!(
            positions.len() + cells.len() <= 65536,
            "simple ink glyph count"
        );
        for p in positions {
            let id = library.glyph_id(span.font, p.character)?;
            let cell = library.decorated_glyph_cell(span.font, size, id, underline, strikeout)?;
            let w = cell.width as usize;
            let h = cell.height as usize;
            if w == 0 || h == 0 {
                continue;
            }
            ensure!(
                w.checked_mul(h) == Some(cell.coverage.len()),
                "simple ink coverage dimensions"
            );
            work = work.saturating_add(cell.coverage.len());
            ensure!(work <= LIMIT, "simple ink glyph area");
            let x = pen.round() as i32 as i64
                + p.baseline[0].round() as i32 as i64
                + i64::from(cell.origin[0]);
            let y = i64::from(span.offset_y)
                + p.baseline[1].round() as i32 as i64
                + i64::from(cell.origin[1]);
            for (i, &v) in cell.coverage.iter().enumerate() {
                if v > 0. {
                    let (u, v) = (x + (i % w) as i64, y + (i / w) as i64);
                    l = l.min(u);
                    t = t.min(v);
                    r = r.max(u + i64::from(bold));
                    b = b.max(v);
                }
            }
            cells.push((x, y, cell, bold));
        }
        if spans.peek().is_some() {
            pen += layout.measure_simple(span.font, size, span.text)?.advance;
        }
    }
    if r < l {
        return Ok(None);
    }
    let width = u32::try_from(r - l + 1)?;
    let height = u32::try_from(b - t + 1)?;
    ensure!(
        u64::from(width) * u64::from(height) <= LIMIT as u64,
        "simple ink image area"
    );
    let mut coverage = vec![0f32; width as usize * height as usize];
    for (x, y, cell, bold) in cells {
        let w = cell.width as usize;
        for (i, v) in cell.coverage.into_iter().enumerate() {
            if !(v > 0.) {
                continue;
            }
            let at = (y - t + (i / w) as i64) as usize * width as usize
                + (x - l + (i % w) as i64) as usize;
            for sample in &mut coverage[at..=at + usize::from(bold)] {
                *sample = (*sample + v).min(1.);
            }
        }
    }
    Ok(Some(GlyphCell {
        width,
        height,
        coverage,
        origin: [l.try_into()?, t.try_into()?],
    }))
}
