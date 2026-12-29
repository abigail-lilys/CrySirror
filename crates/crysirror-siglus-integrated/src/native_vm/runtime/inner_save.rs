//! Internal slots use the native length-prefixed local stream, without
//! a file header. A sparse slot still costs one length word on disk.
use super::{LocalSaveSnapshot, globals::SyscomRuntimeState};
use crate::native_vm::original_save::{
    MAX_SNAPSHOT_COUNT, MAX_UNPACKED_BYTES, OriginalLocalSaveEnvelope,
};
use std::{
    collections::{BTreeMap, HashSet},
    sync::Arc,
};

type Child = Arc<OriginalLocalSaveEnvelope>;

/// The file envelope has one flat child table. Slot streams contain only
/// time IDs. A copy shares the table visible when its SAVEPOINT was taken.
#[derive(Clone, Default)]
pub(crate) struct InnerSelections(BTreeMap<usize, InnerChoices>);

// A script can repeatedly save over a slot containing its own earlier
// stream. No VM or host objects are retained, and neither destruction nor
// diagnostics should recurse through that history on a console stack.
impl std::fmt::Debug for InnerSelections {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("InnerSelections")
            .field("slots", &self.0.len())
            .finish()
    }
}

impl Drop for InnerSelections {
    fn drop(&mut self) {
        // Drop shared tables only at the last owner. Follow both directly
        // nested streams and tables retained by earlier selection points.
        fn detach(table: &mut InnerSelections, pending: &mut Vec<Arc<InnerSelections>>) {
            for slot in std::mem::take(&mut table.0).into_values() {
                pending.extend(slot.nested);
                let mut children = Arc::into_inner(slot.pool).unwrap_or_default();
                children.extend(slot.stacked);
                while let Some(child) = children.pop() {
                    if let Some(owned) = Arc::into_inner(child) {
                        pending.extend(owned.session_inner);
                        children.extend(owned.sel_saves);
                    }
                }
            }
        }
        let mut pending = Vec::new();
        detach(self, &mut pending);
        while let Some(table) = pending.pop() {
            if let Some(mut owned) = Arc::into_inner(table) {
                detach(&mut owned, &mut pending);
            }
        }
    }
}

#[derive(Debug, Clone, Default)]
pub(crate) struct InnerChoices {
    pub(crate) pool: Arc<Vec<Child>>,
    // A pending decision belongs to the captured SAVEPOINT. Never append
    // it to the active table or expose it through RETURN_TO_SEL before DROP.
    pub(crate) stacked: Option<Child>,
    // None denotes a cold stream. Only its enclosing file's table is known.
    pub(crate) nested: Option<Arc<InnerSelections>>,
}

/// Charge the reachable tables, pending decisions and shared envelopes
/// once per admission, including dependencies absent from the native file.
#[derive(Default)]
struct SelectionBudget {
    tables: HashSet<*const InnerSelections>,
    pools: HashSet<*const Child>,
    seen: HashSet<*const OriginalLocalSaveEnvelope>,
    bytes: usize,
}

impl SelectionBudget {
    fn child<'a>(&mut self, child: &'a Child, pending: &mut Vec<&'a Arc<InnerSelections>>) {
        if self.seen.insert(Arc::as_ptr(child)) {
            self.bytes = self.bytes.saturating_add(child.flat_save_bytes());
            pending.extend(child.session_inner.as_ref());
        }
    }

    fn pool<'a>(&mut self, pool: &'a [Child], pending: &mut Vec<&'a Arc<InnerSelections>>) {
        if !pool.is_empty() && self.pools.insert(pool.as_ptr()) {
            self.bytes = self.bytes.saturating_add(std::mem::size_of_val(pool));
            for child in pool {
                self.child(child, pending);
            }
        }
    }

    fn charge(
        &mut self,
        pool: &[Child],
        stacked: Option<&Child>,
        nested: Option<&Arc<InnerSelections>>,
    ) {
        let mut pending = Vec::new();
        self.pool(pool, &mut pending);
        if let Some(candidate) = stacked {
            self.child(candidate, &mut pending);
            self.pool(&candidate.sel_saves, &mut pending);
        }
        pending.extend(nested);
        while let Some(table) = pending.pop() {
            if table.0.is_empty() || !self.tables.insert(Arc::as_ptr(table)) {
                continue;
            }
            self.bytes = self.bytes.saturating_add(
                table
                    .0
                    .len()
                    .saturating_mul(std::mem::size_of::<(usize, InnerChoices)>()),
            );
            for choices in table.0.values() {
                self.pool(&choices.pool, &mut pending);
                if let Some(candidate) = &choices.stacked {
                    self.child(candidate, &mut pending);
                    self.pool(&candidate.sel_saves, &mut pending);
                }
                pending.extend(choices.nested.as_ref());
            }
        }
    }
}

impl LocalSaveSnapshot {
    /// Keep recent decisions in native order. Also bound live references
    /// that are invisible in the file, without counting shared slots twice.
    pub(crate) fn attach_selection_history(&self, saved: &mut OriginalLocalSaveEnvelope) -> bool {
        let Some(limit) = (MAX_UNPACKED_BYTES - 4).checked_sub(saved.flat_save_bytes()) else {
            return false;
        };
        let mut budget = SelectionBudget::default();
        budget.charge(&[], None, Some(&self.inner));
        if budget.bytes > limit || budget.seen.len() >= MAX_SNAPSHOT_COUNT {
            return false;
        }
        for child in &self.sel_saves {
            debug_assert!(child.sel_saves.is_empty());
            budget.charge(std::slice::from_ref(child), None, None);
            if budget.bytes > limit
                || budget.seen.len() >= MAX_SNAPSHOT_COUNT
                || saved.sel_saves.len() >= MAX_SNAPSHOT_COUNT - 1
            {
                log::warn!("Siglus selection history reached the local save limit");
                break;
            }
            saved.sel_saves.push(child.clone());
        }
        true
    }

    pub(super) fn retained_selection_bytes(&self) -> usize {
        let mut budget = SelectionBudget::default();
        budget.charge(&self.sel_saves, self.stacked.as_ref(), Some(&self.inner));
        budget.bytes
    }
}

impl SyscomRuntimeState {
    pub(crate) fn inner_slot(raw: i64) -> Option<usize> {
        usize::try_from(raw)
            .ok()
            .filter(|&i| i < MAX_SNAPSHOT_COUNT)
    }

    pub(crate) fn inner_stream(&self, index: usize) -> Option<&[u8]> {
        self.inner_save_streams
            .get(index)
            .filter(|s| !s.is_empty())
            .map(Vec::as_slice)
    }

    pub(crate) fn inner_choices(&self, index: usize) -> InnerChoices {
        self.inner_selections
            .0
            .get(&index)
            .cloned()
            .unwrap_or_default()
    }

    pub(crate) fn bind_inner_selections(&mut self, children: &[Child]) {
        self.inner_selections = Arc::default();
        if children.is_empty() || !self.inner_save_exists {
            return;
        }
        let tables = &mut Arc::make_mut(&mut self.inner_selections).0;
        let pool = Arc::new(children.to_vec());
        for (index, stream) in self.inner_save_streams.iter().enumerate() {
            if !stream.is_empty() {
                tables.insert(
                    index,
                    InnerChoices {
                        pool: pool.clone(),
                        stacked: None,
                        nested: None,
                    },
                );
            }
        }
    }

    /// Keep the active references first. Retain distinct envelopes with
    /// identical time IDs, but never emit another copy for a copied slot.
    pub(crate) fn selection_envelopes(&self, active: &[Child], prior: &[Child]) -> Vec<Child> {
        let mut result = active.to_vec();
        let mut seen: HashSet<_> = active.iter().map(Arc::as_ptr).collect();
        let mut tables = HashSet::new();
        for pool in std::iter::once(prior)
            .chain(self.inner_selections.0.values().map(|c| c.pool.as_slice()))
        {
            if tables.insert(pool.as_ptr()) {
                result.extend(
                    pool.iter()
                        .filter(|child| seen.insert(Arc::as_ptr(child)))
                        .cloned(),
                );
            }
        }
        result
    }

    /// Check before cloning. Charge a shared table once, including the space
    /// for its references. Overwriting a populated slot replaces its charge.
    fn fits_inner_stream(
        &self,
        index: usize,
        bytes: usize,
        children: &[Child],
        stacked: Option<&Child>,
        nested: Option<&Arc<InnerSelections>>,
    ) -> bool {
        if index >= MAX_SNAPSHOT_COUNT || bytes == 0 {
            return false;
        }
        let count = self.inner_save_streams.len().max(index + 1);
        let Some(remaining) = MAX_UNPACKED_BYTES
            .checked_sub(4 + count * 4)
            .and_then(|n| n.checked_sub(bytes))
            .and_then(|n| {
                self.inner_save_streams
                    .iter()
                    .enumerate()
                    .filter(|(i, _)| *i != index)
                    .try_fold(n, |n, (_, s)| n.checked_sub(s.len()))
            })
        else {
            return false;
        };
        let mut budget = SelectionBudget::default();
        budget.charge(children, stacked, nested);
        for (&i, choices) in &self.inner_selections.0 {
            if i != index {
                budget.charge(
                    &choices.pool,
                    choices.stacked.as_ref(),
                    choices.nested.as_ref(),
                );
            }
        }
        budget.bytes <= remaining && budget.seen.len() <= MAX_SNAPSHOT_COUNT
    }

    pub(crate) fn fits_inner_snapshot(&self, index: usize, snapshot: &LocalSaveSnapshot) -> bool {
        self.fits_inner_stream(
            index,
            snapshot.local_stream.len(),
            &snapshot.sel_saves,
            snapshot.stacked.as_ref(),
            Some(&snapshot.inner),
        )
    }

    pub(crate) fn put_inner_snapshot(
        &mut self,
        index: usize,
        snapshot: &LocalSaveSnapshot,
    ) -> bool {
        if !self.fits_inner_snapshot(index, snapshot) {
            return false;
        }
        self.install_inner_stream(
            index,
            snapshot.local_stream.clone(),
            InnerChoices {
                pool: Arc::new(snapshot.sel_saves.clone()),
                stacked: snapshot.stacked.clone(),
                nested: Some(snapshot.inner.clone()),
            },
        );
        true
    }

    fn install_inner_stream(&mut self, index: usize, stream: Vec<u8>, choices: InnerChoices) {
        if choices.pool.is_empty()
            && choices.stacked.is_none()
            && choices.nested.as_ref().is_none_or(|v| v.0.is_empty())
        {
            Arc::make_mut(&mut self.inner_selections).0.remove(&index);
        } else {
            Arc::make_mut(&mut self.inner_selections)
                .0
                .insert(index, choices);
        }
        if self.inner_save_streams.len() <= index {
            self.inner_save_streams.resize_with(index + 1, Vec::new);
        }
        self.inner_save_streams[index] = stream;
        self.inner_save_exists = true;
    }

    pub(crate) fn copy_inner_stream(&mut self, from: usize, to: usize) -> bool {
        let Some(stream) = self.inner_stream(from) else {
            return false;
        };
        if from == to {
            return true;
        }
        let choices = self.inner_choices(from);
        if !self.fits_inner_stream(
            to,
            stream.len(),
            &choices.pool,
            choices.stacked.as_ref(),
            choices.nested.as_ref(),
        ) {
            return false;
        }
        self.install_inner_stream(to, stream.to_vec(), choices);
        true
    }

    pub(crate) fn clear_inner_stream(&mut self, index: usize) -> bool {
        if self.inner_stream(index).is_none() {
            return false;
        }
        Arc::make_mut(&mut self.inner_selections).0.remove(&index);
        self.inner_save_streams[index] = Vec::new();
        self.inner_save_exists = self.inner_save_streams.iter().any(|s| !s.is_empty());
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn copied_slots_share_children_and_replacement_releases_only_its_table() {
        let mut slots = SyscomRuntimeState::default();
        let child = |value| {
            let mut entry = OriginalLocalSaveEnvelope::from_slot_with_streams(
                &Default::default(),
                vec![value],
                vec![8, 9],
            );
            entry.title = "選択 🌻".into();
            assert_eq!(entry.to_bytes().len(), entry.flat_save_bytes() + 4);
            Arc::new(entry)
        };
        let first = child(1);
        let other = child(2);
        assert_eq!(first.save_id, other.save_id);
        let mut slot = LocalSaveSnapshot {
            local_stream: vec![3],
            sel_saves: vec![first.clone(), other],
            ..Default::default()
        };
        assert!(slots.put_inner_snapshot(1, &slot));
        assert!(slots.copy_inner_stream(1, 4));
        assert!(Arc::ptr_eq(
            &slots.inner_choices(1).pool,
            &slots.inner_choices(4).pool
        ));
        let children = slots.selection_envelopes(&[first], &[]);
        assert_eq!(children.len(), 2);
        assert_eq!(children[1].local_stream, [2]);
        assert!(slots.clear_inner_stream(1));
        assert_eq!(slots.selection_envelopes(&[], &[]).len(), 2);
        slot.sel_saves.clear();
        assert!(slots.put_inner_snapshot(4, &slot));
        assert!(slots.selection_envelopes(&[], &[]).is_empty());
        slots.bind_inner_selections(&children);
        assert!(slots.inner_choices(1).pool.is_empty());
        assert_eq!(slots.inner_choices(4).pool.len(), 2);
    }

    #[test]
    fn pending_decision_and_its_dependencies_are_budgeted_but_never_exported() {
        let mut slots = SyscomRuntimeState::default();
        let mut candidate = OriginalLocalSaveEnvelope::from_slot_with_streams(
            &Default::default(),
            vec![1, 2, 3],
            Vec::new(),
        );
        let dependency = Arc::new(candidate.clone());
        candidate.sel_saves.push(dependency.clone());
        let candidate = Arc::new(candidate);
        let charge = candidate.flat_save_bytes()
            + dependency.flat_save_bytes()
            + std::mem::size_of::<Child>();
        let bytes = MAX_UNPACKED_BYTES - 8 - charge;
        assert!(slots.fits_inner_stream(0, bytes, &[], Some(&candidate), None));
        assert!(!slots.fits_inner_stream(0, bytes + 1, &[], Some(&candidate), None));
        let snapshot = LocalSaveSnapshot {
            local_stream: vec![42],
            stacked: Some(candidate.clone()),
            ..Default::default()
        };
        assert!(slots.put_inner_snapshot(0, &snapshot));
        assert!(slots.copy_inner_stream(0, 1));
        // Two lengths and one other stream still fit when children are shared.
        assert!(slots.fits_inner_stream(1, bytes - 5, &[], Some(&candidate), None));
        assert!(slots.selection_envelopes(&[], &[]).is_empty());
        assert!(Arc::ptr_eq(
            &slots.inner_choices(1).stacked.unwrap(),
            &candidate
        ));
        slots.bind_inner_selections(&[dependency]);
        assert!(slots.inner_choices(1).stacked.is_none());
    }

    #[test]
    fn nested_budget_counts_hidden_dependencies_once_and_retains_them_only_while_reachable() {
        let mut slots = SyscomRuntimeState::default();
        let candidate = Arc::new(OriginalLocalSaveEnvelope::from_slot_with_streams(
            &Default::default(),
            vec![42; 1024],
            Vec::new(),
        ));
        let weak = Arc::downgrade(&candidate);
        let candidate_size = candidate.flat_save_bytes();
        let inner = LocalSaveSnapshot {
            local_stream: vec![1],
            stacked: Some(candidate),
            ..Default::default()
        };
        assert!(slots.put_inner_snapshot(0, &inner));
        drop(inner);
        let outer = LocalSaveSnapshot {
            local_stream: vec![2],
            inner: slots.inner_selections.clone(),
            ..Default::default()
        };
        let charge = candidate_size + std::mem::size_of::<(usize, InnerChoices)>();
        assert_eq!(outer.retained_selection_bytes(), charge);
        assert!(slots.put_inner_snapshot(0, &outer));
        assert!(slots.copy_inner_stream(0, 1));
        let bytes = MAX_UNPACKED_BYTES - 12 - 1 - charge;
        assert!(slots.fits_inner_stream(1, bytes, &[], None, Some(&outer.inner)));
        assert!(!slots.fits_inner_stream(1, bytes + 1, &[], None, Some(&outer.inner)));
        drop(outer);
        assert!(slots.clear_inner_stream(0));
        assert!(weak.upgrade().is_some());
        assert!(slots.clear_inner_stream(1));
        assert!(weak.upgrade().is_none());
    }

    #[test]
    fn deep_slot_history_uses_an_explicit_walk_for_budgeting_and_release() {
        let mut table = Arc::new(InnerSelections::default());
        for _ in 0..4096 {
            table = Arc::new(InnerSelections(BTreeMap::from([(
                0,
                InnerChoices {
                    nested: Some(table),
                    ..Default::default()
                },
            )])));
        }
        let mut budget = SelectionBudget::default();
        budget.charge(&[], None, Some(&table));
        assert_eq!(
            budget.bytes,
            4096 * std::mem::size_of::<(usize, InnerChoices)>()
        );
        drop(table);
    }

    #[test]
    fn selection_tables_reached_through_an_envelope_are_charged_and_released_once() {
        let mut table = Arc::new(InnerSelections::default());
        let first = Arc::downgrade(&table);
        let mut expected = 0;
        for _ in 0..4096 {
            let mut choice = OriginalLocalSaveEnvelope::empty_from_slot(&Default::default());
            choice.session_inner = Some(table.clone());
            expected += choice.flat_save_bytes()
                + std::mem::size_of::<Child>()
                + std::mem::size_of::<(usize, InnerChoices)>();
            // Two paths to the same earlier table.
            let slot = InnerChoices {
                pool: Arc::new(vec![Arc::new(choice)]),
                nested: Some(table),
                ..Default::default()
            };
            table = Arc::new(InnerSelections(BTreeMap::from([(0, slot)])));
        }
        let mut budget = SelectionBudget::default();
        budget.charge(&[], None, Some(&table));
        assert_eq!(budget.bytes, expected);
        assert!(first.upgrade().is_some());
        drop(table);
        assert!(first.upgrade().is_none());
    }

    #[test]
    fn inner_save_limits_include_holes_and_exclude_replaced_data() {
        let mut slots = SyscomRuntimeState::default();
        let slot = LocalSaveSnapshot {
            local_stream: vec![1, 2, 3],
            ..Default::default()
        };
        assert!(slots.put_inner_snapshot(0, &slot));
        assert!(slots.fits_inner_stream(0, MAX_UNPACKED_BYTES - 8, &[], None, None));
        assert!(!slots.fits_inner_stream(0, MAX_UNPACKED_BYTES - 7, &[], None, None));
        assert!(!slots.fits_inner_stream(2, MAX_UNPACKED_BYTES - 16, &[], None, None));
        assert!(!slots.put_inner_snapshot(usize::MAX, &slot));
        assert!(!slots.copy_inner_stream(0, MAX_SNAPSHOT_COUNT));
        assert_eq!(slots.inner_save_streams, [vec![1, 2, 3]]);
    }
}
