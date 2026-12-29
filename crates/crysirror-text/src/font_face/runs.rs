// SPDX-License-Identifier: MPL-2.0
//! Single-face OpenType shaping for callers whose text indices are UTF-16.
use super::FontFace;
use anyhow::{Context, Result, ensure};
use rustybuzz::{Direction, Face, Feature, UnicodeBuffer, ttf_parser::Tag};
use unicode_bidi::{BidiInfo, Level};
use unicode_script::{Script, UnicodeScript};
use unicode_segmentation::UnicodeSegmentation;

/// Mark grapheme boundaries in the caller's UTF-16 coordinates, including
/// the final caret. Each unmatched surrogate occupies one replacement unit.
pub fn utf16_grapheme_boundaries(units: &[u16]) -> Vec<bool> {
    let text = String::from_utf16_lossy(units);
    let mut breaks = vec![false; units.len() + 1];
    let mut pos = 0;
    breaks[0] = true;
    for cluster in text.graphemes(true) {
        pos += cluster.encode_utf16().count();
        breaks[pos] = true;
    }
    breaks
}

/// Unicode line breaking opportunities in UTF-16 coordinates. Callers that
/// wrap shaped text must additionally exclude positions inside a glyph cluster.
#[cfg(feature = "dictionary-segmentation")]
pub fn utf16_line_boundaries(units: &[u16]) -> Vec<bool> {
    let mut breaks = vec![false; units.len() + 1];
    let segmenter = icu_segmenter::LineSegmenter::new_dictionary(Default::default());
    for pos in segmenter.segment_utf16(units) {
        breaks[pos] = true;
    }
    breaks
}

#[cfg(all(test, feature = "dictionary-segmentation"))]
#[test]
fn line_breaks_preserve_clusters_and_hard_breaks() {
    for (text, expected) in [
        ("abc  def", &[0, 5, 8][..]),
        ("a\r\nb", &[0, 3, 4]),
        ("東京", &[0, 1, 2]),
        ("🚲\u{301}", &[0, 3]),
        ("x\u{a0}y", &[0, 3]),
    ] {
        let bits = utf16_line_boundaries(&text.encode_utf16().collect::<Vec<_>>());
        let indices = bits
            .iter()
            .enumerate()
            .filter_map(|(i, &b)| b.then_some(i))
            .collect::<Vec<_>>();
        assert_eq!(indices, expected, "{text:?}");
    }
}

/// Word-break positions in the same UTF-16 coordinates as the shaped run.
/// Include punctuation and whitespace segments as well as lexical words.
/// Use a dictionary for scripts without spaces between words. Work directly
/// in UTF-16 so no UTF-8 index map or second copy of the run is needed.
#[cfg(feature = "dictionary-segmentation")]
pub fn utf16_word_boundaries(units: &[u16]) -> Vec<bool> {
    let mut breaks = vec![false; units.len() + 1];
    let segmenter = icu_segmenter::WordSegmenter::new_dictionary(Default::default());
    for pos in segmenter.segment_utf16(units) {
        breaks[pos] = true;
    }
    breaks
}

#[cfg(all(test, feature = "dictionary-segmentation"))]
#[test]
fn dictionary_breaks_are_utf16_offsets() {
    for (text, expected) in [
        ("", &[0][..]),
        ("今日は晴れ", &[0, 2, 3, 5]),
        ("星の光", &[0, 1, 2, 3]),
        ("中文文本", &[0, 2, 4]),
        ("ประเทศไทย", &[0, 9]),
        ("東京2026", &[0, 2, 6]),
        ("🚲東京", &[0, 2, 4]),
        ("a\u{301} b", &[0, 2, 3, 4]),
    ] {
        let bits = utf16_word_boundaries(&text.encode_utf16().collect::<Vec<_>>());
        let indices = bits
            .iter()
            .enumerate()
            .filter_map(|(i, &b)| b.then_some(i))
            .collect::<Vec<_>>();
        assert_eq!(indices, expected, "{text:?}");
    }
}

/// Unicode general category L for callers inspecting one UTF-16 code unit.
/// A surrogate is not a letter when considered in isolation.
pub fn utf16_is_letter(unit: u16) -> bool {
    use unicode_properties::{GeneralCategoryGroup, UnicodeGeneralCategory};
    char::from_u32(unit.into())
        .is_some_and(|c| c.general_category_group() == GeneralCategoryGroup::Letter)
}

/// Letters, marks, decimal digits, underscore and the two join controls.
/// This tests a scalar's class, independently of segmentation.
pub fn unicode_word_character(c: char) -> bool {
    use unicode_properties::{GeneralCategory, GeneralCategoryGroup, UnicodeGeneralCategory};
    matches!(c, '_' | '\u{200c}' | '\u{200d}')
        || matches!(
            c.general_category_group(),
            GeneralCategoryGroup::Letter | GeneralCategoryGroup::Mark
        )
        || c.general_category() == GeneralCategory::DecimalNumber
}

/// A glyph in visual order. Multiple glyphs can share a logical cluster.
/// Coordinates are pixels relative to the current baseline.
#[derive(Clone, Copy, Debug)]
pub struct Utf16Glyph {
    pub id: u16,
    pub logical: u32,
    pub advance: [f32; 2],
    pub offset: [f32; 2],
}

impl FontFace {
    /// Shape paragraphs without wrapping or font substitution. Keep original
    /// UTF-16 offsets, including for supplementary and unpaired code units.
    pub fn shape_utf16(
        &self,
        units: &[u16],
        size: f32,
        rtl: bool,
        features: &[([u8; 4], u32)],
    ) -> Result<Vec<Utf16Glyph>> {
        ensure!(
            units.len() <= 1024 * 1024 && size.is_finite() && size > 0. && size <= 4096.,
            "shaping limits"
        );
        let face = Face::from_slice(&self.bytes, self.index).context("shaping face")?;
        let scale = size / face.units_per_em() as f32;
        let settings: Vec<_> = features
            .iter()
            .map(|(tag, val)| Feature::new(Tag::from_bytes(tag), *val, ..))
            .collect();
        let text = String::from_utf16_lossy(units);
        let mut index = vec![0_u32; text.len()];
        let mut pos = 0;
        for (at, ch) in text.char_indices() {
            index[at] = pos;
            pos += ch.len_utf16() as u32;
        }
        let bidi = BidiInfo::new(&text, Some(if rtl { Level::rtl() } else { Level::ltr() }));
        let mut output = Vec::new();
        for para in &bidi.paragraphs {
            let (levels, runs) = bidi.visual_runs(para, para.range.clone());
            for run in runs {
                if run.is_empty() {
                    continue;
                }
                let backward = levels[run.start].is_rtl();
                // Itemize scripts without separating combining marks from
                // their base. Leading neutral characters follow the first script.
                let mut ranges = Vec::new();
                let mut start = run.start;
                let mut previous = None;
                for (at, g) in text[run.clone()].grapheme_indices(true) {
                    let script = g.chars().map(|c| c.script()).find(|s| {
                        !matches!(s, Script::Common | Script::Inherited | Script::Unknown)
                    });
                    if let Some(s) = script {
                        if previous.is_some_and(|p| p != s) {
                            ranges.push(start..run.start + at);
                            start = run.start + at;
                        }
                        previous = Some(s);
                    }
                }
                ranges.push(start..run.end);
                if backward {
                    ranges.reverse();
                }
                for part in ranges {
                    let mut buffer = UnicodeBuffer::new();
                    for (at, ch) in text[part.clone()].char_indices() {
                        buffer.add(ch, index[part.start + at]);
                    }
                    buffer.set_direction(if backward {
                        Direction::RightToLeft
                    } else {
                        Direction::LeftToRight
                    });
                    buffer.guess_segment_properties();
                    let glyphs = rustybuzz::shape(&face, &settings, buffer);
                    output.extend(
                        glyphs
                            .glyph_infos()
                            .iter()
                            .zip(glyphs.glyph_positions())
                            .map(|(g, p)| Utf16Glyph {
                                id: g.glyph_id as u16,
                                logical: g.cluster,
                                advance: [p.x_advance as f32 * scale, p.y_advance as f32 * scale],
                                offset: [p.x_offset as f32 * scale, p.y_offset as f32 * scale],
                            }),
                    );
                }
            }
        }
        Ok(output)
    }
}
