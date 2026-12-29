// SPDX-License-Identifier: MIT
//! `territory`: the territory panel (design §02.10.3 row 3).
//!
//! Responsibility: a map/stronghold panel with a selection event. Input: a
//! map variable and the selection event; output: a panel layer plus a
//! selection write to the variable store; boundary: shared image/layer/input.
//! The minimal path never reaches it (design row 3), and both its variable
//! source and its panel geometry are unproven,
//! so every declared entry is `Open`: entering the unit fails by name and no
//! blank panel is drawn. The unit is registered so that a script call site
//! fails visibly at the unit boundary instead of at a missing global.

use super::{Entry, EntryStatus};

pub const ENTRIES: &[Entry] = &[
    Entry {
        name: "enter",
        status: EntryStatus::Open,
        purpose: "opens the territory panel for a map; not reached by the minimal path",
        signature: "map: integer",
    },
    Entry {
        name: "select",
        status: EntryStatus::Open,
        purpose: "writes the selected stronghold into the variable store; store not decoded",
        signature: "index: integer",
    },
];

