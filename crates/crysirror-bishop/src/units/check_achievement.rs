// SPDX-License-Identifier: MIT
//! `check_achievement`: the achievement check (design §02.10.3 row 6).
//!
//! Responsibility: evaluate one condition over a variable-table snapshot and
//! return a boolean/event; there is no UI. The adapter does not own a decoded
//! variable store and no condition body was
//! recovered, so the declared entry is `Open` and the unit is **not** an
//! `OriginalNoop`: a check with an unproven side effect must fail by name, not
//! report silently that nothing happened. Unknown conditions fail the same
//! way.

use super::{Entry, EntryStatus};

pub const ENTRIES: &[Entry] = &[Entry {
    name: "check",
    status: EntryStatus::Open,
    purpose: "evaluates a named achievement condition; condition bodies and variable store not decoded",
    signature: "condition: string",
}];

