// SPDX-License-Identifier: MPL-2.0
//! Unity 5.6.2f1/5.6.7f1 IMGUI container owner and ordered control IDs.
//! Native Win64 BeginContainer 462840, EndContainer 45EF70, GetControlID
//! 468600 and its per-owner hint scan 460460. Colours and GUI flags are
//! reset on Begin. The 5.6.7f1 Windows Player matches the measured control
//! behavior (Begin/End at 462A90/45EAD0). End clears the active owner, not restoring
//! parent's owner, colours, keyboard focus or hot control.
use crate::native::{R, host};
use std::collections::HashMap;

const MAX_OWNERS: usize = 16_384;
const MAX_IDS: usize = 65_536;
const MAX_DEPTH: i32 = 128;

#[derive(Default)]
struct Owner {
    controls: Vec<(i32, i32)>,
    cursor: usize,
}

#[derive(Default)]
pub(in crate::native::bind::imgui) struct Containers {
    depth: i32,
    owner: Option<i32>,
    owners: HashMap<i32, Owner>,
    sequence: i32,
    entries: usize,
}

impl Containers {
    pub(super) fn begin(&mut self, id: i32) -> R<()> {
        if self.depth >= MAX_DEPTH {
            return Err(host("IMGUI container depth exceeded"));
        }
        if self.owners.len() >= MAX_OWNERS && !self.owners.contains_key(&id) {
            return Err(host("IMGUI container owner limit exceeded"));
        }
        self.owners.entry(id).or_default().cursor = 0;
        self.owner = Some(id);
        self.depth += 1;
        Ok(())
    }

    pub(in crate::native::bind::imgui) fn end(&mut self) -> R<()> {
        if self.depth == 0 {
            return Err(host("IMGUI container End without Begin"));
        }
        self.depth -= 1;
        self.owner = None;
        Ok(())
    }

    pub(super) fn active(&self) -> bool {
        self.depth > 0
    }

    pub(super) fn depth(&self) -> i32 {
        self.depth
    }

    pub(super) fn reserve(&mut self, id: i32) {
        self.sequence = self.sequence.max(id);
    }

    /// Restart an owner's id scan without making it active.
    pub(in crate::native::bind::imgui) fn rewind(&mut self, id: i32) {
        self.owners.entry(id).or_default().cursor = 0;
    }

    pub(in crate::native::bind::imgui) fn contents_size(&self, id: i32) -> usize {
        self.owners.get(&id).map_or(0, |x| x.controls.len())
    }

    // 3.4.2 IDList::SkipToControlID (0x14015c1c0) scans the second
    // word of each record from the cursor and leaves a miss unchanged.
    pub(in crate::native::bind::imgui) fn skip_to(&mut self, id: i32, control: i32) {
        let Some(owner) = self.owners.get_mut(&id) else { return };
        if let Some(n) = owner.controls[owner.cursor..].iter().position(|&(_, c)| c == control) {
            owner.cursor += n;
        }
    }

    /// Allocate from a named owner, as the 2.5-3.5 id lists do.
    pub(in crate::native::bind::imgui) fn allocate_for(&mut self, id: i32, hint: i32) -> R<i32> {
        self.owners.entry(id).or_default();
        self.allocate_from(Some(id), hint)
    }

    pub(super) fn allocate(&mut self, hint: i32) -> R<i32> {
        self.allocate_from(self.owner, hint)
    }

    fn allocate_from(&mut self, owner: Option<i32>, hint: i32) -> R<i32> {
        let owner = owner.and_then(|id| self.owners.get_mut(&id));
        if let Some(owner) = owner {
            if let Some(rel) = owner.controls[owner.cursor..]
                .iter()
                .position(|&(h, _)| h == hint)
            {
                let pos = owner.cursor + rel;
                owner.cursor = pos + 1;
                return Ok(owner.controls[pos].1);
            }
            if self.entries >= MAX_IDS {
                return Err(host("IMGUI container control limit exceeded"));
            }
            self.sequence = next_sequence(self.sequence)?;
            owner.controls.push((hint, self.sequence));
            owner.cursor = owner.controls.len();
            self.entries += 1;
        } else {
            self.sequence = next_sequence(self.sequence)?;
        }
        Ok(self.sequence)
    }
}

fn next_sequence(current: i32) -> R<i32> {
    current
        .checked_add(1)
        .ok_or_else(|| host("IMGUI control ID exhausted"))
}

#[cfg(test)]
mod tests;
