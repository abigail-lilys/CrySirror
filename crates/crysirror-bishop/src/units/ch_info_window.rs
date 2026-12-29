// SPDX-License-Identifier: MIT
//! `CHInfoWindow`: the chapter info window (design §02.10.3 row 2).
//!
//! Responsibility: show and hide one static text window, optionally on a
//! timer. Input: `text` as the engine's UTF-16LE source bytes and a display
//! duration in milliseconds (`0` keeps it until `hide`). Output: a shared
//! text layer ([`crysirror_core::state::Command::PutVisual`] /
//! [`Command::RemoveVisual`]). Shared boundary: shared text and layer
//! commands only — the unit owns no glyph atlas, no panel and no clock.
//! Visible failure: an undecodable UTF-16LE body, an empty body or an unknown
//! parameter fails by name and the window is **not** shown (⊘ silent empty
//! window).
//!
//! ## Entry table (provisional ❓)
//!
//! `show(text, duration_ms)` and `hide` are the adapter's minimal contract,
//! guarded by `unit entries`. The window rectangle and type size
//! are adapter geometry policy; the font is the crate's host face
//! ([`crate::vm::TEXT_FACE`]: the engine's own face is not mounted, its
//! selection is unproven — `text face`) and the layout profile is
//! the shared `simple-horizontal-v1`, so no private text layout is attempted.

use super::{
    Entry, EntryStatus, Unit, bad_argument, expect_arguments, int_argument, text_argument,
    unknown_entry,
};
use crate::vm::TEXT_FACE;
use anyhow::{Context, Result, ensure};
use crysirror_core::service::{HostServices, SIMPLE_TEXT_LAYOUT};
use crysirror_core::state::{ClientId, Color, Command, Rect, TextRun, Visual, VisualNode};
use crysirror_lua::Value;

pub const ENTRIES: &[Entry] = &[
    Entry {
        name: "show",
        status: EntryStatus::Implemented,
        purpose: "shows the info window with UTF-16LE text for a duration (0 = until hide)",
        signature: "text: string (UTF-16LE bytes), duration_ms: integer",
    },
    Entry {
        name: "hide",
        status: EntryStatus::Implemented,
        purpose: "hides the info window and removes its text layer",
        signature: "(no arguments)",
    },
];

/// The shared visual slot the info window occupies (one window per client).
const VISUAL_ID: u32 = 0x00C1_0001;
/// Adapter geometry policy: the shared canvas is 1024x768 (`CANVAS`).
const BOUNDS: Rect = Rect {
    x: 64,
    y: 64,
    width: 896,
    height: 96,
};
const SIZE_PX: u16 = 32;
const COLOR: Color = Color([0xFF, 0xFF, 0xFF, 0xFF]);
const Z: i32 = 0x1000;

/// The live info-window state.
#[derive(Debug, Default)]
pub struct ChInfoWindow {
    text: Option<String>,
    visible_until: Option<u64>,
}

impl ChInfoWindow {
    pub fn text(&self) -> Option<&str> {
        self.text.as_deref()
    }

    pub fn visible(&self) -> bool {
        self.text.is_some()
    }

    /// Removes the window's layer and forgets its text (a scene change).
    pub fn clear(&mut self, client: ClientId, host: &mut dyn HostServices) -> Result<()> {
        if self.text.is_some() {
            host.submit(client, &[Command::RemoveVisual { id: VISUAL_ID }])
                .context("Bishop CHInfoWindow clears its text layer")?;
        }
        self.text = None;
        self.visible_until = None;
        Ok(())
    }

    /// One owner tick: a timed window hides once its deadline is reached.
    pub fn tick(&mut self, client: ClientId, now_ms: u64, host: &mut dyn HostServices) -> Result<()> {
        let Some(deadline) = self.visible_until else {
            return Ok(());
        };
        if now_ms < deadline {
            return Ok(());
        }
        host.submit(client, &[Command::RemoveVisual { id: VISUAL_ID }])
            .context("Bishop CHInfoWindow hides its timed window")?;
        self.text = None;
        self.visible_until = None;
        Ok(())
    }
}

/// One entry call; `entry` is the declared index (the host id carries it).
pub fn call(
    state: &mut ChInfoWindow,
    entry: usize,
    args: &[Value],
    now_ms: u64,
    client: ClientId,
    host: &mut dyn HostServices,
) -> Result<Vec<Value>> {
    let Some(declared) = ENTRIES.get(entry) else {
        return Err(unknown_entry(Unit::ChInfoWindow, &entry.to_string()));
    };
    match entry {
        0 => {
            expect_arguments(Unit::ChInfoWindow, declared, args, 2)?;
            let bytes = text_argument(Unit::ChInfoWindow, declared, args, 0, "text")?;
            let duration = int_argument(Unit::ChInfoWindow, declared, args, 1, "duration_ms")?;
            ensure!(
                duration >= 0,
                "{}",
                bad_argument(Unit::ChInfoWindow, declared, "duration_ms", args)
            );
            let text = decode_utf16le(declared, bytes)?;
            ensure!(
                !text.is_empty(),
                "Bishop unit `CHInfoWindow` entry `show` refuses an empty text: it would show a blank window"
            );
            host.submit(
                client,
                &[Command::PutVisual {
                    id: VISUAL_ID,
                    node: VisualNode {
                        z: Z,
                        visual: Visual::Text(TextRun {
                            text: text.clone(),
                            font: TEXT_FACE.to_owned(),
                            size_px: SIZE_PX,
                            bounds: BOUNDS,
                            color: COLOR,
                            layout_profile: SIMPLE_TEXT_LAYOUT.to_owned(),
                        }),
                    },
                }],
            )
            .context("Bishop CHInfoWindow shows its text layer")?;
            state.text = Some(text);
            state.visible_until = if duration == 0 {
                None
            } else {
                Some(now_ms.saturating_add(duration as u64))
            };
            Ok(Vec::new())
        }
        1 => {
            expect_arguments(Unit::ChInfoWindow, declared, args, 0)?;
            if state.text.is_some() {
                host.submit(client, &[Command::RemoveVisual { id: VISUAL_ID }])
                    .context("Bishop CHInfoWindow hides its text layer")?;
            }
            state.text = None;
            state.visible_until = None;
            Ok(Vec::new())
        }
        _ => Err(unknown_entry(Unit::ChInfoWindow, &entry.to_string())),
    }
}

/// The engine stores window text as UTF-16LE (`docs/native-api/bishop.md` text
/// pool); an odd byte count or an unpaired surrogate fails by name.
fn decode_utf16le(entry: &Entry, bytes: &[u8]) -> Result<String> {
    ensure!(
        bytes.len() % 2 == 0,
        "Bishop unit `CHInfoWindow` entry `show` got {} odd text bytes; the source encoding is UTF-16LE",
        bytes.len()
    );
    let units: Vec<u16> = bytes
        .chunks_exact(2)
        .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
        .collect();
    String::from_utf16(&units).map_err(|error| {
        anyhow::anyhow!(
            "Bishop unit `CHInfoWindow` entry `show` text is not valid UTF-16LE: {error} for entry `{}`",
            entry.name
        )
    })
}
