// SPDX-License-Identifier: MPL-2.0
//! OpenType GPOS type 5. A ligature component has one optional anchor per
//! class. Do not compact missing cells: the component number is significant.
use super::*;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LigatureAttachment {
    pub ligature: u16,
    pub mark: u16,
    pub mark_anchor: [i16; 2],
    pub anchors: Vec<Option<[i16; 2]>>,
}

pub(super) fn ids(coverage: Coverage<'_>) -> Vec<u16> {
    match coverage {
        Coverage::Format1 { glyphs } => glyphs.into_iter().map(|g| g.0).collect(),
        Coverage::Format2 { records } => records
            .into_iter()
            .flat_map(|r| r.start.0..=r.end.0)
            .take(65536)
            .collect(),
    }
}

impl FontFace {
    /// Return unscaled component anchors, in lookup and subtable order.
    /// A requested sequence filters ligature IDs only and preserves repeats.
    /// An explicit lookup with the wrong type returns None.
    pub fn ligature_attachments(
        &self,
        index: Option<u16>,
        glyphs: Option<&[u16]>,
        mark: Option<u16>,
    ) -> Option<Vec<LigatureAttachment>> {
        let mut result = Vec::new();
        let Some(table) = self.table(LayoutKind::Positioning) else {
            return index.is_none().then_some(result);
        };
        let indexes = match index {
            Some(i) => i..=i,
            None => match table.lookups.len().checked_sub(1) {
                Some(last) => 0..=last,
                None => return Some(result),
            },
        };
        for i in indexes {
            let lookup = table.lookups.get(i)?;
            for j in 0..lookup.subtables.len() {
                let Some(PositioningSubtable::MarkToLigature(s)) =
                    lookup.subtables.get::<PositioningSubtable>(j)
                else {
                    if index.is_some() {
                        return None;
                    }
                    continue;
                };
                let all;
                let requested = if let Some(ids) = glyphs {
                    ids
                } else {
                    all = ids(s.ligature_coverage);
                    &all
                };
                let marks = mark.map_or_else(|| ids(s.mark_coverage), |m| vec![m]);
                for &ligature in requested {
                    let Some(row) = s.ligature_coverage.get(GlyphId(ligature)) else {
                        continue;
                    };
                    let matrix = s.ligature_array.get(row)?;
                    for &mark in &marks {
                        let Some(col) = s.mark_coverage.get(GlyphId(mark)) else {
                            continue;
                        };
                        let (class, a) = s.marks.get(col)?;
                        if class >= matrix.cols {
                            return None;
                        }
                        let anchors = (0..matrix.rows)
                            .map(|r| matrix.get(r, class).map(|p| [p.x, p.y]))
                            .collect();
                        result.push(LigatureAttachment {
                            ligature,
                            mark,
                            mark_anchor: [a.x, a.y],
                            anchors,
                        });
                    }
                }
            }
        }
        Some(result)
    }
}
