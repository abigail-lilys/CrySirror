// SPDX-License-Identifier: MIT
//! `day_result`: the day-result screen (design §02.10.3 row 5).
//!
//! Responsibility: a result panel built from the `#day`/`#result` variables
//! through shared text/layer. The minimal path never reaches it and the
//! variable store is not decoded, so the
//! declared entry is `Open`: showing the screen fails by name instead of
//! drawing a blank result panel.

use super::{Entry, EntryStatus};

pub const ENTRIES: &[Entry] = &[Entry {
    name: "show",
    status: EntryStatus::Open,
    purpose: "shows the day-result panel from #day/#result; variable store not decoded",
    signature: "(no arguments)",
}];

