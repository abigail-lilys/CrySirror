// SPDX-License-Identifier: MPL-2.0
//! Expand contextual GSUB tables for clients that apply the lookup actions
//! themselves. Preserve sets of alternatives at each input position.
use super::ligature::ids;
use super::*;
use ttf_parser::opentype_layout::{
    ChainedContextLookup as Chain, ClassDefinition, ContextLookup as Simple, SequenceLookupRecord,
};

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ContextRule {
    pub backtrack: Vec<Vec<u16>>,
    pub input: Vec<Vec<u16>>,
    pub lookahead: Vec<Vec<u16>>,
    pub actions: Vec<(u16, u16)>,
}

fn classes(def: ClassDefinition<'_>) -> std::collections::BTreeMap<u16, Vec<u16>> {
    let mut map = std::collections::BTreeMap::<u16, Vec<u16>>::new();
    let mut push = |id, class| {
        if class != 0 {
            map.entry(class).or_default().push(id)
        }
    };
    match def {
        ClassDefinition::Format1 { start, classes } => {
            for (id, class) in (start.0..=u16::MAX).zip(classes) {
                push(id, class)
            }
        }
        ClassDefinition::Format2 { records } => {
            for r in records {
                for id in r.start.0..=r.end.0 {
                    push(id, r.value)
                }
            }
        }
        ClassDefinition::Empty => {}
    }
    map
}

fn actions(records: impl IntoIterator<Item = SequenceLookupRecord>) -> Vec<(u16, u16)> {
    records
        .into_iter()
        .map(|a| (a.sequence_index, a.lookup_list_index))
        .collect()
}
fn one(g: u16) -> Vec<u16> {
    vec![g]
}

impl FontFace {
    /// GSUB types 5 and 6. When provided, `first` matches against the
    /// alternatives in the first input position, excluding backtrack.
    pub fn contextual_rules(
        &self,
        index: Option<u16>,
        chained: bool,
        first: Option<&BTreeSet<u16>>,
    ) -> Option<Vec<ContextRule>> {
        let mut rows = Vec::new();
        let Some(table) = self.table(LayoutKind::Substitution) else {
            return index.is_none().then_some(rows);
        };
        let mut emit = |r: ContextRule| {
            if first.is_none_or(|set| {
                r.input
                    .first()
                    .is_some_and(|a| a.iter().any(|g| set.contains(g)))
            }) {
                rows.push(r)
            }
        };
        let indices = match index {
            Some(i) => u32::from(i)..u32::from(i) + 1,
            None => 0..u32::from(table.lookups.len()),
        };
        for i in indices {
            let l = table.lookups.get(i as u16)?;
            for j in 0..l.subtables.len() {
                let s = l.subtables.get::<SubstitutionSubtable>(j);
                match s {
                    Some(SubstitutionSubtable::Context(sub)) if !chained => match sub {
                        Simple::Format1 { coverage, sets } => {
                            for (i, g) in ids(coverage).into_iter().enumerate() {
                                for rule in sets.get(i as u16).into_iter().flatten() {
                                    emit(ContextRule {
                                        input: std::iter::once(g)
                                            .chain(rule.input)
                                            .map(one)
                                            .collect(),
                                        actions: actions(rule.lookups),
                                        ..Default::default()
                                    })
                                }
                            }
                        }
                        Simple::Format2 {
                            classes: definition,
                            sets,
                            ..
                        } => {
                            let groups = classes(definition);
                            for i in 0..sets.len() {
                                for rule in sets.get(i).into_iter().flatten() {
                                    emit(ContextRule {
                                        input: std::iter::once(i)
                                            .chain(rule.input)
                                            .map(|c| groups.get(&c).cloned().unwrap_or_default())
                                            .collect(),
                                        actions: actions(rule.lookups),
                                        ..Default::default()
                                    })
                                }
                            }
                        }
                        Simple::Format3 {
                            coverage,
                            coverages,
                            lookups,
                        } => emit(ContextRule {
                            input: std::iter::once(coverage)
                                .chain(coverages)
                                .map(ids)
                                .collect(),
                            actions: actions(lookups),
                            ..Default::default()
                        }),
                    },
                    Some(SubstitutionSubtable::ChainContext(sub)) if chained => match sub {
                        Chain::Format1 { coverage, sets } => {
                            for (i, g) in ids(coverage).into_iter().enumerate() {
                                for rule in sets.get(i as u16).into_iter().flatten() {
                                    emit(ContextRule {
                                        backtrack: rule.backtrack.into_iter().map(one).collect(),
                                        input: std::iter::once(g)
                                            .chain(rule.input)
                                            .map(one)
                                            .collect(),
                                        lookahead: rule.lookahead.into_iter().map(one).collect(),
                                        actions: actions(rule.lookups),
                                    })
                                }
                            }
                        }
                        Chain::Format2 {
                            backtrack_classes,
                            input_classes,
                            lookahead_classes,
                            sets,
                            ..
                        } => {
                            let back = classes(backtrack_classes);
                            let input = classes(input_classes);
                            let ahead = classes(lookahead_classes);
                            for i in 0..sets.len() {
                                for rule in sets.get(i).into_iter().flatten() {
                                    emit(ContextRule {
                                        backtrack: rule
                                            .backtrack
                                            .into_iter()
                                            .map(|c| back.get(&c).cloned().unwrap_or_default())
                                            .collect(),
                                        input: std::iter::once(i)
                                            .chain(rule.input)
                                            .map(|c| input.get(&c).cloned().unwrap_or_default())
                                            .collect(),
                                        lookahead: rule
                                            .lookahead
                                            .into_iter()
                                            .map(|c| ahead.get(&c).cloned().unwrap_or_default())
                                            .collect(),
                                        actions: actions(rule.lookups),
                                    })
                                }
                            }
                        }
                        Chain::Format3 {
                            coverage,
                            backtrack_coverages,
                            input_coverages,
                            lookahead_coverages,
                            lookups,
                        } => emit(ContextRule {
                            backtrack: backtrack_coverages.into_iter().map(ids).collect(),
                            input: std::iter::once(coverage)
                                .chain(input_coverages)
                                .map(ids)
                                .collect(),
                            lookahead: lookahead_coverages.into_iter().map(ids).collect(),
                            actions: actions(lookups),
                        }),
                    },
                    _ if index.is_some() => return None,
                    _ => {}
                }
            }
        }
        Some(rows)
    }
}
