// SPDX-License-Identifier: MIT
//! The six `LoadExScript` units, rewritten as native modules (design §02.10.3).
//!
//! The retail engine's six unit bodies (`ScrollBar`, `CHInfoWindow`,
//! `territory`, `training`, `day_result`, `check_achievement`) are in no
//! shipped `data/` file, so this is a **rewrite**, not a recovery: the entry
//! tables below are the adapter's own minimal contract, drawn from the design
//! table's row-by-row responsibilities, inputs, outputs, shared-capability
//! boundary and visible-failure policy. Names are verbatim (capital `B` in
//! `ScrollBar`); every unit keeps only its own state machine, native policy
//! and events, and every observable effect goes through a shared capability
//! (`crysirror_core::state::Command` for text/layer, `InputFrame` for input,
//! the host's `submit` seam). No unit owns a renderer, mixer, window or event
//! loop.
//!
//! | Unit | Responsibility (minimal rewrite) | Input | Output | Shared boundary | Visible failure |
//! |---|---|---|---|---|---|
//! | `ScrollBar` | message/dialogue scroll bar: range, position, pointer drag and paging | range/position, `InputFrame` | scroll-offset event (for message-window paging) | shared text layout + shared input; ⊘ private scroll rendering | unknown parameter or unimplemented method → named error, the message window stays on its page |
//! | `CHInfoWindow` | chapter info window: show/hide a static text window (with a timer) | text (UTF-16LE source), display duration | shared layer/text visibility | shared text/layer | text decode failure or unknown parameter → named error, the window is not shown (⊘ silent empty window) |
//! | `territory` | territory panel (map/stronghold) | map variable, selection event | panel layer + selection write | shared image/layer/input | not reached by the minimal path: entries stay named `Open` and fail when entered, ⊘ blank panel |
//! | `training` | training menu | training-item table, selection result | panel + variable write | shared text/input | ditto |
//! | `day_result` | day-result screen | `#day`/`#result` variables | result panel (shared text/layer) | shared text/layer | ditto |
//! | `check_achievement` | achievement check (no UI) | variable-table snapshot | boolean/event | variable store (adapter) | ⊘ `OriginalNoop` before its side effects are proven; unknown condition → named `Open` |
//!
//! ## Registry
//!
//! `LoadExScript(name)` matches the six names byte for byte, records the call
//! in the boot chain and returns the unit's entry table: a Lua table whose
//! fields are shared-VM host functions (one per entry; see
//! [`crate::vm`] for the id layout) plus a metatable whose `__index` is a host
//! function that fails by name, so an unknown entry cannot silently resolve
//! to nil. An unknown unit name fails naming the request and the six names.
//!
//! A second `LoadExScript` of the same unit is **idempotent**: it returns the
//! same entry table and keeps the unit state. The choice is grounded in
//! [`crate::vm::Machine::boot`]: the boot script re-runs after a mid-boot
//! failure (the machine only flags `booted` on success), so a re-load must not
//! poison the retry; `bishop_rewritten_units_reach_title_frame` pins it with
//! `a == b` across two loads.
//!
//! ## Failure surface
//!
//! Every hole is a named refusal, never nil, an empty table or a blank panel:
//!
//! - unknown unit name → named error with the six verbatim names;
//! - unknown entry name → named error naming the unit, the entry and the
//!   declared entries;
//! - declared but unimplemented entry (`territory`, `training`, `day_result`,
//!   `check_achievement`) → named `Open` error;
//! - unknown argument type/count, empty text or an undecodable UTF-16LE body
//!   → named error naming the parameter;
//! - wheel paging is not modelled: the shared `InputFrame` carries buttons and
//!   a pointer, no wheel field, so the scroll bar consumes drag/click only.

use anyhow::{Result, bail, ensure};
use crysirror_core::service::{HostServices, InputFrame};
use crysirror_core::state::ClientId;
use crysirror_lua::Value;
use std::collections::BTreeSet;

pub mod ch_info_window;
pub mod check_achievement;
pub mod day_result;
pub mod scroll_bar;
pub mod territory;
pub mod training;

pub use ch_info_window::ChInfoWindow;
pub use scroll_bar::ScrollBar;

/// gap: the entry surface (unknown names, declared-but-Open entries, the
/// provisional entry shape of the rewrite).
pub const GAP_UNIT_ENTRIES: &str = "unit entries";
/// gap: argument shapes and text decoding of the rewritten entries.
pub const GAP_UNIT_PARAMETERS: &str = "unit parameters";
/// gap: pointer/wheel input consumption of the rewritten units.
pub const GAP_UNIT_INPUT: &str = "unit input";

/// One of the six units `boot.lua` loads, verbatim.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Unit {
    ScrollBar,
    ChInfoWindow,
    Territory,
    Training,
    DayResult,
    CheckAchievement,
}

/// The six names in `boot.lua` call order (design §02.10.3).
pub const UNITS: [Unit; 6] = [
    Unit::ScrollBar,
    Unit::ChInfoWindow,
    Unit::Territory,
    Unit::Training,
    Unit::DayResult,
    Unit::CheckAchievement,
];

impl Unit {
    /// The unit name exactly as `boot.lua` writes it.
    pub const fn script_name(self) -> &'static str {
        match self {
            Self::ScrollBar => "ScrollBar",
            Self::ChInfoWindow => "CHInfoWindow",
            Self::Territory => "territory",
            Self::Training => "training",
            Self::DayResult => "day_result",
            Self::CheckAchievement => "check_achievement",
        }
    }

    /// The verbatim name match: case-sensitive, no trimming, no aliases.
    pub fn from_script_name(name: &str) -> Option<Self> {
        UNITS.into_iter().find(|unit| unit.script_name() == name)
    }

    /// The unit's declared entry table (design §02.10.3 row for this unit).
    pub const fn entries(self) -> &'static [Entry] {
        match self {
            Self::ScrollBar => scroll_bar::ENTRIES,
            Self::ChInfoWindow => ch_info_window::ENTRIES,
            Self::Territory => territory::ENTRIES,
            Self::Training => training::ENTRIES,
            Self::DayResult => day_result::ENTRIES,
            Self::CheckAchievement => check_achievement::ENTRIES,
        }
    }
}

/// Implementation state of one declared entry.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EntryStatus {
    /// The minimal rewrite implements the entry in this module.
    Implemented,
    /// Declared by the design row but not reached by the minimal path (or its
    /// state source is not decoded); calling it fails with the gap.
    Open,
}

/// One declared entry of a unit's entry table.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Entry {
    pub name: &'static str,
    pub status: EntryStatus,
    pub purpose: &'static str,
    /// Argument shape, for the refusal and the reference.
    pub signature: &'static str,
}

/// A declared but unimplemented entry, refused by name.
pub(crate) fn open_entry(unit: Unit, entry: &Entry) -> anyhow::Error {
    anyhow::anyhow!(
        "Bishop unit `{}` entry `{}` is Open: {}",
        unit.script_name(),
        entry.name,
        entry.purpose
    )
}

/// An unknown entry name, refused with the unit's declared entries.
pub(crate) fn unknown_entry(unit: Unit, name: &str) -> anyhow::Error {
    let declared: Vec<&str> = unit.entries().iter().map(|entry| entry.name).collect();
    anyhow::anyhow!(
        "Bishop unit `{}` has no entry `{name}`; the minimal rewrite declares {}",
        unit.script_name(),
        declared.join(", ")
    )
}

/// A wrong argument count, type or value, refused with the parameter name.
pub(crate) fn bad_argument(
    unit: Unit,
    entry: &Entry,
    parameter: &str,
    found: &[Value],
) -> anyhow::Error {
    let found: Vec<&str> = found.iter().map(Value::type_name).collect();
    anyhow::anyhow!(
        "Bishop unit `{}` entry `{}` expects {} ({}) but parameter `{parameter}` found {} argument(s) ({})",
        unit.script_name(),
        entry.name,
        entry.signature,
        entry.purpose,
        found.len(),
        if found.is_empty() { "none".to_string() } else { found.join(", ") }
    )
}

/// Exactly `expected` arguments.
pub(crate) fn expect_arguments(
    unit: Unit,
    entry: &Entry,
    args: &[Value],
    expected: usize,
) -> Result<()> {
    ensure!(
        args.len() == expected,
        "{}",
        bad_argument(unit, entry, "arity", args)
    );
    Ok(())
}

/// Argument `index` as an integer.
pub(crate) fn int_argument(
    unit: Unit,
    entry: &Entry,
    args: &[Value],
    index: usize,
    parameter: &str,
) -> Result<i64> {
    args.get(index)
        .and_then(Value::as_i64)
        .ok_or_else(|| bad_argument(unit, entry, parameter, args))
}

/// Argument `index` as an exact boolean.
pub(crate) fn bool_argument(
    unit: Unit,
    entry: &Entry,
    args: &[Value],
    index: usize,
    parameter: &str,
) -> Result<bool> {
    match args.get(index) {
        Some(Value::Bool(value)) => Ok(*value),
        _ => Err(bad_argument(unit, entry, parameter, args)),
    }
}

/// Argument `index` as string bytes.
pub(crate) fn text_argument<'a>(
    unit: Unit,
    entry: &Entry,
    args: &'a [Value],
    index: usize,
    parameter: &str,
) -> Result<&'a [u8]> {
    args.get(index)
        .and_then(Value::as_bytes)
        .ok_or_else(|| bad_argument(unit, entry, parameter, args))
}

/// An `i64` narrowed into the unit state's `i32`/`u32` fields.
pub(crate) fn narrow(
    unit: Unit,
    entry: &Entry,
    args: &[Value],
    parameter: &str,
    value: i64,
) -> Result<i32> {
    i32::try_from(value).map_err(|_| bad_argument(unit, entry, parameter, args))
}

/// The live state of the six units inside one machine.
///
/// Only the two units with implemented minimal entries carry state; the other
/// four are registry entries whose declared entries are `Open`.
#[derive(Debug, Default)]
pub struct Units {
    loaded: BTreeSet<Unit>,
    scroll_bar: ScrollBar,
    info_window: ChInfoWindow,
    scroll_event: Option<i64>,
}

impl Units {
    /// The units loaded through `LoadExScript`, in `boot.lua` order.
    pub fn loaded(&self) -> Vec<&'static str> {
        UNITS
            .into_iter()
            .filter(|unit| self.loaded.contains(unit))
            .map(Unit::script_name)
            .collect()
    }

    /// Records one `LoadExScript` request (the idempotent second load keeps
    /// the entry table and the unit state).
    pub(crate) fn load(&mut self, unit: Unit) {
        self.loaded.insert(unit);
    }

    pub fn scroll_offset(&self) -> i64 {
        self.scroll_bar.offset()
    }

    /// The last scroll-offset event (a changed offset from a drag or a script
    /// `scroll`), for the message window that consumes it.
    pub fn scroll_event(&self) -> Option<i64> {
        self.scroll_event
    }

    /// Takes the last scroll-offset event (the message window's backlog
    /// consumer), so one drag pages once.
    pub fn take_scroll_event(&mut self) -> Option<i64> {
        self.scroll_event.take()
    }

    /// Removes the units' shared layers and resets their pointer state for a
    /// scene change: the info window disappears, the scroll bar starts
    /// invisible with no track.
    pub fn clear_visuals(
        &mut self,
        client: ClientId,
        host: &mut dyn HostServices,
    ) -> Result<()> {
        self.info_window.clear(client, host)?;
        self.scroll_bar = ScrollBar::default();
        self.scroll_event = None;
        Ok(())
    }

    pub fn info_text(&self) -> Option<&str> {
        self.info_window.text()
    }

    pub fn info_visible(&self) -> bool {
        self.info_window.visible()
    }

    /// One owner tick: timer expiry, then input consumption. Only loaded units
    /// react; the call is a no-op before boot.
    pub fn tick(
        &mut self,
        client: ClientId,
        input: InputFrame,
        now_ms: u64,
        host: &mut dyn HostServices,
    ) -> Result<()> {
        if self.loaded.contains(&Unit::ScrollBar) {
            if let Some(offset) = self.scroll_bar.tick(&input) {
                self.scroll_event = Some(offset);
            }
        }
        if self.loaded.contains(&Unit::ChInfoWindow) {
            self.info_window.tick(client, now_ms, host)?;
        }
        Ok(())
    }

    /// One entry call through the unit's entry table.
    pub fn call(
        &mut self,
        unit: Unit,
        entry: usize,
        args: &[Value],
        now_ms: u64,
        client: ClientId,
        host: &mut dyn HostServices,
    ) -> Result<Vec<Value>> {
        if !self.loaded.contains(&unit) {
            // `LoadExScript` always precedes an entry call; a call reaching an
            // unloaded unit is an adapter bug, not a script shape.
            bail!(
                "Bishop unit `{}` was called before `LoadExScript` registered it",
                unit.script_name()
            );
        }
        match unit {
            Unit::ScrollBar => {
                let result = scroll_bar::call(&mut self.scroll_bar, entry, args, host)?;
                if let Some(offset) = self.scroll_bar.take_event() {
                    self.scroll_event = Some(offset);
                }
                Ok(result)
            }
            Unit::ChInfoWindow => ch_info_window::call(
                &mut self.info_window,
                entry,
                args,
                now_ms,
                client,
                host,
            ),
            Unit::Territory => open_only(unit, entry),
            Unit::Training => open_only(unit, entry),
            Unit::DayResult => open_only(unit, entry),
            Unit::CheckAchievement => open_only(unit, entry),
        }
    }
}

/// A unit whose whole entry table is `Open`: validate the index, then refuse
/// by the entry's name and purpose.
fn open_only(unit: Unit, entry: usize) -> Result<Vec<Value>> {
    let declared = unit.entries();
    let Some(entry) = declared.get(entry) else {
        bail!(
            "Bishop unit `{}` has no entry {entry}; the minimal rewrite declares {}",
            unit.script_name(),
            declared
                .iter()
                .map(|entry| entry.name)
                .collect::<Vec<_>>()
                .join(", ")
        );
    };
    Err(open_entry(unit, entry))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unit_names_are_verbatim() {
        assert_eq!(
            UNITS.map(Unit::script_name),
            [
                "ScrollBar",
                "CHInfoWindow",
                "territory",
                "training",
                "day_result",
                "check_achievement"
            ]
        );
        assert_eq!(Unit::from_script_name("scrollbar"), None);
        assert_eq!(Unit::from_script_name("ScrollBar"), Some(Unit::ScrollBar));
    }
}
