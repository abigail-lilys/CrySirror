// SPDX-License-Identifier: MIT
//! `training`: the training menu (design §02.10.3 row 4).
//!
//! Responsibility: a training menu over shared text/input that writes the
//! selection result into the variable store. The minimal path never reaches
//! it and the training-item table plus the variable store
//! are not decoded, so every declared entry is
//! `Open`: opening the menu fails by name, no blank panel is drawn.

use super::{Entry, EntryStatus};

pub const ENTRIES: &[Entry] = &[
    Entry {
        name: "open",
        status: EntryStatus::Open,
        purpose: "opens the training menu; not reached by the minimal path",
        signature: "(no arguments)",
    },
    Entry {
        name: "select",
        status: EntryStatus::Open,
        purpose: "writes the selected training item into the variable store; store not decoded",
        signature: "index: integer",
    },
];

