// SPDX-License-Identifier: MIT
//! `ScrollBar`: the message/dialogue scroll bar (design §02.10.3 row 1).
//!
//! Responsibility: keep the scroll range, position and paging of the message
//! window and consume pointer input into a scroll-offset event. Input: range
//! and position set by the script, plus an `InputFrame`. Output: a changed
//! offset the message window pages with ([`ScrollBar::take_event`]). Shared
//! boundary: shared text layout and the shared input frame; this module draws
//! nothing of its own (⊘ private scroll rendering). Visible failure: unknown
//! parameters and unimplemented methods fail by name; the message window stays
//! on its page.
//!
//! ## Entry table (provisional ❓)
//!
//! The retail body is gone, so the entry shape is the adapter's minimal
//! contract, guarded by `unit entries`: `show`, `place`,
//! `set_range`, `scroll` and `offset`. `show` only toggles the control; the
//! scroll bar itself has no visual of its own — its offset is what the message
//! window (a later binding) pages with.
//!
//! ## Input
//!
//! The shared `InputFrame` carries `buttons_down`/`buttons_pressed` and a
//! pointer, no wheel field, so a primary-button drag maps the pointer's height
//! ratio over the placed track onto the range. Wheel paging is registered as
//! `unit input` until the shared frame grows a wheel axis; the
//! unit never builds a private event loop.

use super::{
    Entry, EntryStatus, Unit, bad_argument, bool_argument, expect_arguments, int_argument, narrow,
    unknown_entry,
};
use anyhow::Result;
use crysirror_core::service::{HostServices, InputFrame, buttons};
use crysirror_lua::Value;

pub const ENTRIES: &[Entry] = &[
    Entry {
        name: "show",
        status: EntryStatus::Implemented,
        purpose: "toggles the control; visibility gates pointer consumption",
        signature: "visible: boolean",
    },
    Entry {
        name: "place",
        status: EntryStatus::Implemented,
        purpose: "places the track rectangle the pointer is hit-tested against",
        signature: "x: integer, y: integer, width: integer, height: integer",
    },
    Entry {
        name: "set_range",
        status: EntryStatus::Implemented,
        purpose: "sets the scroll range and the page step (the message-window extent)",
        signature: "low: integer, high: integer, page: integer",
    },
    Entry {
        name: "scroll",
        status: EntryStatus::Implemented,
        purpose: "steps the position by `delta` pages and returns the clamped offset",
        signature: "delta: integer",
    },
    Entry {
        name: "offset",
        status: EntryStatus::Implemented,
        purpose: "returns the current scroll offset",
        signature: "(no arguments)",
    },
];

/// The live scroll-bar state.
#[derive(Debug, Default)]
pub struct ScrollBar {
    visible: bool,
    bounds: Option<[i32; 4]>,
    low: i64,
    high: i64,
    page: i64,
    offset: i64,
    event: Option<i64>,
}

impl ScrollBar {
    pub fn offset(&self) -> i64 {
        self.offset
    }

    /// The last offset change, consumed once by the message window.
    pub fn take_event(&mut self) -> Option<i64> {
        self.event.take()
    }

    /// One owner tick: the wheel pages the range, a primary-button drag
    /// inside the placed track maps the pointer height onto the range.
    /// Returns the changed offset.
    ///
    /// The wheel is the shared `buttons::WHEEL_UP`/`WHEEL_DOWN` key pair: one
    /// notch moves one `page` step.
    pub fn tick(&mut self, input: &InputFrame) -> Option<i64> {
        if !self.visible {
            return None;
        }
        if input.buttons_pressed & (buttons::WHEEL_UP | buttons::WHEEL_DOWN) != 0 {
            let delta = if input.buttons_pressed & buttons::WHEEL_UP != 0 {
                -1
            } else {
                1
            };
            let offset = (self.offset + delta * self.page).clamp(self.low, self.high);
            return self.set(offset);
        }
        let [x, y, width, height] = self.bounds?;
        if input.buttons_down & 1 == 0 {
            return None;
        }
        let width = i64::from(width);
        let height = i64::from(height);
        let px = i64::from(input.pointer_x);
        let py = i64::from(input.pointer_y);
        let inside = px >= i64::from(x)
            && px < i64::from(x) + width
            && py >= i64::from(y)
            && py < i64::from(y) + height;
        if !inside {
            return None;
        }
        // Integer mapping: the pointer's height ratio over the track selects
        // one of the `high - low + 1` positions, low at the top.
        let steps = self.high - self.low + 1;
        let numerator = (py - i64::from(y)).clamp(0, height - 1) * (steps - 1);
        let index = if height > 1 { numerator / (height - 1) } else { 0 };
        let offset = (self.low + index).clamp(self.low, self.high);
        self.set(offset)
    }

    fn set(&mut self, offset: i64) -> Option<i64> {
        if offset == self.offset {
            return None;
        }
        self.offset = offset;
        self.event = Some(offset);
        Some(offset)
    }
}

/// One entry call; `entry` is the declared index (the host id carries it).
pub fn call(
    state: &mut ScrollBar,
    entry: usize,
    args: &[Value],
    host: &mut dyn HostServices,
) -> Result<Vec<Value>> {
    // The scroll bar itself submits no command: it is a control, and its
    // offset is the event the shared message window consumes.
    let _ = host;
    let Some(declared) = ENTRIES.get(entry) else {
        return Err(unknown_entry(Unit::ScrollBar, &entry.to_string()));
    };
    match entry {
        0 => {
            expect_arguments(Unit::ScrollBar, declared, args, 1)?;
            state.visible = bool_argument(Unit::ScrollBar, declared, args, 0, "visible")?;
            Ok(Vec::new())
        }
        1 => {
            expect_arguments(Unit::ScrollBar, declared, args, 4)?;
            let x = narrow(
                Unit::ScrollBar,
                declared,
                args,
                "x",
                int_argument(Unit::ScrollBar, declared, args, 0, "x")?,
            )?;
            let y = narrow(
                Unit::ScrollBar,
                declared,
                args,
                "y",
                int_argument(Unit::ScrollBar, declared, args, 1, "y")?,
            )?;
            let width = narrow(
                Unit::ScrollBar,
                declared,
                args,
                "width",
                int_argument(Unit::ScrollBar, declared, args, 2, "width")?,
            )?;
            let height = narrow(
                Unit::ScrollBar,
                declared,
                args,
                "height",
                int_argument(Unit::ScrollBar, declared, args, 3, "height")?,
            )?;
            if width <= 0 || height <= 0 {
                return Err(bad_argument(Unit::ScrollBar, declared, "width/height", args));
            }
            state.bounds = Some([x, y, width, height]);
            Ok(Vec::new())
        }
        2 => {
            expect_arguments(Unit::ScrollBar, declared, args, 3)?;
            let low = int_argument(Unit::ScrollBar, declared, args, 0, "low")?;
            let high = int_argument(Unit::ScrollBar, declared, args, 1, "high")?;
            let page = int_argument(Unit::ScrollBar, declared, args, 2, "page")?;
            if high < low || page < 1 {
                return Err(bad_argument(Unit::ScrollBar, declared, "range/page", args));
            }
            state.low = low;
            state.high = high;
            state.page = page;
            state.offset = state.offset.clamp(low, high);
            Ok(Vec::new())
        }
        3 => {
            expect_arguments(Unit::ScrollBar, declared, args, 1)?;
            let delta = int_argument(Unit::ScrollBar, declared, args, 0, "delta")?;
            let offset = (state.offset + delta.saturating_mul(state.page))
                .clamp(state.low, state.high);
            state.set(offset);
            Ok(vec![Value::Int(offset)])
        }
        4 => {
            expect_arguments(Unit::ScrollBar, declared, args, 0)?;
            Ok(vec![Value::Int(state.offset)])
        }
        _ => Err(unknown_entry(Unit::ScrollBar, &entry.to_string())),
    }
}
