// SPDX-License-Identifier: MPL-2.0
//! OpenType layout data of a face as plain records, for text systems which
//! shape with their own tables instead of a shaping engine.
use super::FontFace;
mod ligature;
mod context;
pub use context::ContextRule;
pub use ligature::LigatureAttachment;
use rustybuzz::ttf_parser::{
    self, GlyphId, Tag,
    gpos::PositioningSubtable,
    gsub::{SingleSubstitution, SubstitutionSubtable},
    opentype_layout::{Coverage, LanguageSystem, LayoutTable, Lookup},
};
use std::collections::BTreeSet;

/// A glyph substitution; its variants are the GSUB lookup types 1 to 4.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Substitution {
    Single { target: u16, substitute: u16 },
    Multiple { target: u16, substitutes: Vec<u16> },
    Alternate { target: u16, substitutes: Vec<u16> },
    /// `components` includes the first glyph.
    Ligature { components: Vec<u16>, ligature: u16 },
}

/// A combining mark's anchor on a base glyph or on another mark, in pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MarkAttachment {
    pub base: u16,
    pub base_anchor: [f32; 2],
    pub mark: u16,
    pub mark_anchor: [f32; 2],
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LayoutKind {
    Substitution,
    Positioning,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LayoutLanguage {
    pub tag: String,
    pub features: Vec<u16>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LayoutScript {
    pub tag: String,
    /// The default language system comes first, tagged `DFLT`.
    pub languages: Vec<LayoutLanguage>,
}

/// The directory of a GSUB or GPOS table.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Layout {
    pub scripts: Vec<LayoutScript>,
    /// Feature tags with their lookup indices.
    pub features: Vec<(String, Vec<u16>)>,
    /// Lookup types (an extension counts as the type it wraps), flags and
    /// mark filtering sets.
    pub lookups: Vec<(u16, u16, Option<u16>)>,
}

/// Faces in a font file: 1 unless it is a collection.
pub fn face_count(bytes: &[u8]) -> u32 {
    ttf_parser::fonts_in_collection(bytes).unwrap_or(1)
}

fn tag(t: Tag) -> String {
    t.to_chars().iter().collect()
}

fn lookup_type(kind: LayoutKind, lookup: Lookup<'_>) -> u16 {
    match kind {
        LayoutKind::Substitution => lookup.subtables.get::<SubstitutionSubtable>(0).map_or(0, |s| match s {
            SubstitutionSubtable::Single(_) => 1,
            SubstitutionSubtable::Multiple(_) => 2,
            SubstitutionSubtable::Alternate(_) => 3,
            SubstitutionSubtable::Ligature(_) => 4,
            SubstitutionSubtable::Context(_) => 5,
            SubstitutionSubtable::ChainContext(_) => 6,
            SubstitutionSubtable::ReverseChainSingle(_) => 8,
        }),
        LayoutKind::Positioning => lookup.subtables.get::<PositioningSubtable>(0).map_or(0, |s| match s {
            PositioningSubtable::Single(_) => 1,
            PositioningSubtable::Pair(_) => 2,
            PositioningSubtable::Cursive(_) => 3,
            PositioningSubtable::MarkToBase(_) => 4,
            PositioningSubtable::MarkToLigature(_) => 5,
            PositioningSubtable::MarkToMark(_) => 6,
            PositioningSubtable::Context(_) => 7,
            PositioningSubtable::ChainContext(_) => 8,
        }),
    }
}

fn covered<'a>(coverage: Coverage<'a>, glyphs: &'a BTreeSet<u16>) -> impl Iterator<Item = (u16, u16)> + 'a {
    glyphs.iter().filter_map(move |&g| Some((g, coverage.get(GlyphId(g))?)))
}

impl FontFace {
    pub fn all_glyphs(&self) -> BTreeSet<u16> {
        (0..self.glyph_count()).collect()
    }

    /// The glyph of a character with a variation selector.
    pub fn variant_glyph_index(&self, unicode: u32, selector: u32) -> Option<u16> {
        let (c, v) = (char::from_u32(unicode)?, char::from_u32(selector)?);
        self.face().glyph_variation_index(c, v).map(|g| g.0)
    }

    fn table(&self, kind: LayoutKind) -> Option<LayoutTable<'_>> {
        let face = self.face();
        match kind {
            LayoutKind::Substitution => face.tables().gsub,
            LayoutKind::Positioning => face.tables().gpos,
        }
    }

    /// GPOS single positioning (lookup type 1), in design units. The order
    /// is subtable first, then caller order including repeated glyphs. Each
    /// tuple holds placement X/Y and advance X/Y, before hinting.
    pub fn single_adjustments(&self, index: u16, glyphs: &[u16]) -> Option<Vec<(u16, [i16; 4])>> {
        use ttf_parser::gpos::SingleAdjustment;
        let lookup = self.table(LayoutKind::Positioning)?.lookups.get(index)?;
        let mut out = Vec::new();
        if lookup.subtables.len() == 0 {
            return None;
        }
        for i in 0..lookup.subtables.len() {
            let PositioningSubtable::Single(sub) = lookup.subtables.get::<PositioningSubtable>(i)? else {
                return None;
            };
            for &id in glyphs {
                let Some(slot) = sub.coverage().get(GlyphId(id)) else { continue };
                let v = match &sub {
                    SingleAdjustment::Format1 { value, .. } => *value,
                    SingleAdjustment::Format2 { values, .. } => values.get(slot)?,
                };
                out.push((id, [v.x_placement, v.y_placement, v.x_advance, v.y_advance]));
            }
        }
        Some(out)
    }

    pub fn layout(&self, kind: LayoutKind) -> Layout {
        let Some(table) = self.table(kind) else { return Layout::default() };
        let language = |name: String, l: LanguageSystem<'_>| LayoutLanguage {
            tag: name,
            features: l.required_feature.into_iter().chain(l.feature_indices).collect(),
        };
        Layout {
            scripts: table
                .scripts
                .into_iter()
                .map(|s| LayoutScript {
                    tag: tag(s.tag),
                    languages: s
                        .default_language
                        .map(|l| language("DFLT".into(), l))
                        .into_iter()
                        .chain(s.languages.into_iter().map(|l| language(tag(l.tag), l)))
                        .collect(),
                })
                .collect(),
            features: table.features.into_iter().map(|f| (tag(f.tag), f.lookup_indices.into_iter().collect())).collect(),
            lookups: table.lookups.into_iter().map(|l| (lookup_type(kind, l), l.flags.0, l.mark_filtering_set)).collect(),
        }
    }

    /// Substitutions of one lookup, or of all, whose glyphs (every component
    /// for a ligature) are among `glyphs`.
    pub fn substitutions(&self, lookup: Option<u16>, glyphs: &BTreeSet<u16>) -> Vec<Substitution> {
        let Some(table) = self.table(LayoutKind::Substitution) else { return Vec::new() };
        let mut out = Vec::new();
        let ids = |a: ttf_parser::LazyArray16<'_, GlyphId>| a.into_iter().map(|g| g.0).collect::<Vec<_>>();
        for (_, l) in (0u16..).zip(table.lookups).filter(|(i, _)| lookup.is_none_or(|n| n == *i)) {
            for sub in l.subtables.into_iter::<SubstitutionSubtable>() {
                match sub {
                    SubstitutionSubtable::Single(s) => {
                        for (target, i) in covered(s.coverage(), glyphs) {
                            let substitute = match s {
                                SingleSubstitution::Format1 { delta, .. } => Some(target.wrapping_add_signed(delta)),
                                SingleSubstitution::Format2 { substitutes, .. } => substitutes.get(i).map(|g| g.0),
                            };
                            out.extend(substitute.map(|substitute| Substitution::Single { target, substitute }));
                        }
                    }
                    SubstitutionSubtable::Multiple(s) => {
                        for (target, i) in covered(s.coverage, glyphs) {
                            out.extend(s.sequences.get(i).map(|q| Substitution::Multiple { target, substitutes: ids(q.substitutes) }));
                        }
                    }
                    SubstitutionSubtable::Alternate(s) => {
                        for (target, i) in covered(s.coverage, glyphs) {
                            out.extend(s.alternate_sets.get(i).map(|q| Substitution::Alternate { target, substitutes: ids(q.alternates) }));
                        }
                    }
                    SubstitutionSubtable::Ligature(s) => {
                        for (first, i) in covered(s.coverage, glyphs) {
                            for ligature in s.ligature_sets.get(i).into_iter().flatten() {
                                let rest = ids(ligature.components);
                                if rest.iter().all(|g| glyphs.contains(g)) {
                                    let components = std::iter::once(first).chain(rest).collect();
                                    out.push(Substitution::Ligature { components, ligature: ligature.glyph.0 });
                                }
                            }
                        }
                    }
                    _ => {}
                }
            }
        }
        out
    }

    /// Mark attachments among `glyphs`: to base glyphs, or with `to_marks`
    /// to other marks.
    pub fn mark_attachments(&self, lookup: Option<u16>, to_marks: bool, glyphs: &BTreeSet<u16>) -> Vec<MarkAttachment> {
        let Some(table) = self.table(LayoutKind::Positioning) else { return Vec::new() };
        let scale = self.scale();
        let pixels = |a: ttf_parser::gpos::Anchor<'_>| [f32::from(a.x) * scale, f32::from(a.y) * scale];
        let mut out = Vec::new();
        for (_, l) in (0u16..).zip(table.lookups).filter(|(i, _)| lookup.is_none_or(|n| n == *i)) {
            for sub in l.subtables.into_iter::<PositioningSubtable>() {
                let (mark_coverage, base_coverage, marks, anchors) = match sub {
                    PositioningSubtable::MarkToBase(s) if !to_marks => (s.mark_coverage, s.base_coverage, s.marks, s.anchors),
                    PositioningSubtable::MarkToMark(s) if to_marks => (s.mark1_coverage, s.mark2_coverage, s.marks, s.mark2_matrix),
                    _ => continue,
                };
                for (base, row) in covered(base_coverage, glyphs) {
                    for (mark, i) in covered(mark_coverage, glyphs) {
                        if let Some((class, mark_anchor)) = marks.get(i)
                            && let Some(base_anchor) = anchors.get(row, class)
                        {
                            out.push(MarkAttachment { base, base_anchor: pixels(base_anchor), mark, mark_anchor: pixels(mark_anchor) });
                        }
                    }
                }
            }
        }
        out
    }
}
