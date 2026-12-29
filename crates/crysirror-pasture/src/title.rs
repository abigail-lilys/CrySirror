// Copyright (c) 2026 CrySirror contributors. MIT; see LICENSE.
//! Title screen, its five-item menu and the DATA slot list (`0x44290`,
//! `0x443f00`–`0x4440dc`, `0x24270`).
//!
//! Evidence (static read of the installed binary; the program is never
//! executed). Code addresses below are quoted as the design freezes them:
//!
//! * `pic\title.tad` is the literal at RVA `0x76348` (`0x45161`/`0x45166` load
//!   it into the object at `0x4a4000`). The container carries 8 segments
//!   (`8 q371401 …`), decoded per segment by [`crate::image`]; the port never
//!   copies one into the repository.
//! * The title frame `0x44290` draws segment 0 across the NDC quad
//!   (`-1..1` both axes, `0x44321`), segment 1 at the quad
//!   `0x76808`/`0x769d8`/`0x76a2c`/`0x76878` = client
//!   `858..1196 x 84..190` (`0x443ac`), and one bar per item: segment `3 + i`
//!   (`push edi` at `0x44623`) at the quad `0x3ed1999a`/`0x3f4ccccd` = client
//!   `902..1152` x `238 + 85i +- 30` (`0x476d48`/`0x476b54`, the label's own
//!   250x60 extent and the pointer hit rectangle).
//! * A bar's centre is `238 + 85i` (`0x476d48`, `0x476c00`). The selected item
//!   draws the highlight ribbon first: segment 2 (`push 2` at `0x4458a`), a
//!   26-px strip centred at `254 + 85i` (`0x76d68`, half-height `0x76b18` = 13)
//!   across `0x76830`/`0x76a14` = client `882..1172`, and then its label over
//!   it: the selected arm `0x445d5` falls through into the label arm at
//!   `0x445e7`, so the ribbon keeps 20 px of open flank on each side. The
//!   1-based selection compare is `cmp [0xc4cf5a0], i+1` at `0x4451d`; a
//!   pointer hit stores `i+1` (`0x443f92`).
//! * The hit loop `0x43f30`–`0x4440dc` tests `x in [0x76fe8, 0x7707c]` =
//!   `[902, 1152]` and `y` within `+/-0x76b54` = `+/-30` of the bar centre,
//!   both bounds inclusive (`comiss`/`jb`).
//! * Click dispatch (`0x443fcf`–`0x4440fe`): item 0 starts through the
//!   controller `0x408100` (state 2 / target 1 / destination 0); item 1 opens
//!   the DATA list in load mode (`0xc4bde84 = 1`); item 2 enters the gallery
//!   (destination 2); item 3 the settings screen (menu state 4); item 4 calls
//!   `exit(0)` (`IAT 0x44c180`). The item labels are the bar textures, so no
//!   text is stored here: an item exists only by its index and effect.
//! * The DATA list `0x24270` shows the 21 `0xC18` records of `system\save.dat`
//!   (`0xFDF8 @ 0x40f56`): record `+8` is the day (`0x424e3d`), day `0` prints
//!   `-NO DATA-` (RVA `0x50924`, `0x25545`), a non-zero day prints `DAY   %d`
//!   (RVA `0x50910`, `0x424e81`). The label builder picks
//!   `DATA  %d  -AUTOSAVE-` (RVA `0x508d0`) when the slot number is `0` and
//!   `DATA  %d` (RVA `0x508fc`) otherwise (`0x424b95`–`0x424ba7`), so record 0
//!   is the autosave slot. The return button is `[80, 200] x [620, 670]`
//!   (`0x476bf0`/`0x476cec`/`0x476f0c`/`0x476f50`, `0x4441d8`); its click clears
//!   the menu state and the selection (`0x44424f`/`0x444256`).
//! * In load mode an empty record is not loadable (`cmp [0xc4bde84],1` /
//!   `jle 0x423b09` at `0x423a2d`–`0x423a38`). The list's geometry and the
//!   two-button confirmations are recovered by the shared [`DataScreen`]
//!   (design 08.16): five visible rows over `y = 193 + 80i +/- 40`, the top
//!   row clamped to `0..16`, the wheel/scrollbar/arrow stepping, the delete
//!   strip on occupied rows, and states 4–7 whose yes arms write, load or
//!   clear one record. The screen's container art is drawn from `sys.tad`
//!   (window, row bands, strip, confirmation buttons, scrollbar), `map.tad`
//!   (corner icon), `ward.tad` (row icons) and `item.tad` (action and close
//!   buttons); the two unnamed record fields and the six per-row icon slots
//!   stay the known differences of that leaf (README).

use anyhow::{bail, Context, Result};
use crysirror_core::{
    service::HostServices,
    state::{ClientId, Color, Rect},
};

use crate::{
    game::{ITEM_SITE, SITE as MAP_SITE},
    render::{NativeDraw, Scene, TextStyle, DATA_TEXT_COLOR},
    rules,
    save::{self, SaveBlob, Slot},
    text::TextTable,
};

/// RVA of the `pic\title.tad` literal the title screens load (`0x45161`).
pub const SITE: u32 = 0x76348;

/// Logical canvas: the native `RECT {0,0,1280,720}` (`0x776f0`).
pub const CANVAS: Rect = Rect {
    x: 0,
    y: 0,
    width: 1280,
    height: 720,
};

/// The background segment, drawn across [`CANVAS`] (`0x44321`).
pub const BACKGROUND_SEGMENT: usize = 0;
/// The logo segment (`0x443ac`), drawn at [`LOGO_BOX`].
pub const LOGO_SEGMENT: usize = 1;
/// The five menu bars, one per item: the label segments `3 + i`, pushed at
/// `0x44623` and drawn in the label arm `0x44684`.
pub const MENU_SEGMENTS: [usize; 5] = [3, 4, 5, 6, 7];
/// The ribbon the selected label sits on: segment 2 (`push 2` at `0x4458a`),
/// queued at [`strip`] and drawn in the selected arm `0x445d5`.
pub const MENU_HIGHLIGHT_SEGMENT: usize = 2;

/// Items in the title menu (`cmp edi, 5` at `0x4440d9`).
pub const MENU_ITEMS: usize = 5;
/// Left edge of the menu hit rectangle (`0x476fe8` = 902.0).
pub const MENU_HIT_LEFT: i32 = 902;
/// Right edge of the menu hit rectangle (`0x47707c` = 1152.0).
pub const MENU_HIT_RIGHT: i32 = 1152;
/// Centre of the first unselected bar (`0x476d48` = 238.0).
pub const MENU_Y: i32 = 238;
/// Centre of the selection ribbon (`0x476d68` = 254.0).
pub const MENU_SELECTED_Y: i32 = 254;
/// Distance between two bar centres (`0x476c00` = 85.0).
pub const MENU_STEP: i32 = 85;
/// Half-height of the hit rectangle and of a bar (`0x476b54` = 30.0).
pub const MENU_HALF_HEIGHT: i32 = 30;
/// Left edge of the selection ribbon's draw quad (`0x76830` = 0.378125 NDC =
/// 882 px). The labels use [`MENU_BAR_LEFT`].
pub const MENU_QUAD_LEFT: i32 = 882;
/// Right edge of the selection ribbon's draw quad (`0x76a14` = 0.83125 NDC =
/// 1172 px).
pub const MENU_QUAD_RIGHT: i32 = 1172;
/// Left edge of a label's draw quad (`0x3ed1999a` = 0.409375 NDC = 902 px) —
/// the pointer hit rectangle's own left edge (`0x476fe8`), so the label is
/// 250 px wide like its texture.
pub const MENU_BAR_LEFT: i32 = 902;
/// Right edge of a label's draw quad (`0x3f4ccccd` = 0.8 NDC = 1152 px,
/// `0x47707c`).
pub const MENU_BAR_RIGHT: i32 = 1152;
/// Half-height of the selection ribbon (`0x76b18` = 13.0).
pub const MENU_STRIP_HALF: i32 = 13;

/// Destination of the logo segment: the native quad `0x76808`/`0x769d8` x
/// `0x76a2c`/`0x76878` converted through the `1280x720` NDC mapping; it is
/// exactly the segment's own 338x106 extent.
pub const LOGO_BOX: Rect = Rect {
    x: 858,
    y: 84,
    width: 338,
    height: 106,
};

/// Straight-alpha white: the pixel shader's `color` factor for the title
/// segments (the recovered draws set no tint).
pub const TINT: Color = Color([255, 255, 255, 255]);

/// Text an empty DATA record shows (RVA `0x50924`).
pub const NO_DATA: &str = "-NO DATA-";

/// The DATA screen's return button (`[80, 200] x [620, 670]`).
pub const RETURN_BOX: Rect = Rect {
    x: 80,
    y: 620,
    width: 120,
    height: 50,
};

/// Rows of the DATA list: the 21 `0xC18` records of `save.dat`.
pub const SLOT_ROWS: usize = save::SAVE_DAT_SLOTS;
/// The record whose label is `DATA  %d  -AUTOSAVE-` (`0x424b95`: slot 0).
pub const AUTOSAVE_ROW: usize = 0;

/// One of the five title items, in native order.
///
/// The label is the segment texture ([`MENU_SEGMENTS`]); the variant names only
/// the effect the click dispatch carries out.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TitleItem {
    /// Item 0: start through the controller (`0x408100`, destination 0).
    Start,
    /// Item 1: the DATA list in load mode (`0x444004`).
    Data,
    /// Item 2: the gallery (destination 2; screen stays `Open`).
    Gallery,
    /// Item 3: the settings screen (menu state 4; stays `Open`).
    Settings,
    /// Item 4: `exit(0)` (`0x4440fe`).
    Quit,
}

impl TitleItem {
    /// Items in native order.
    pub const ALL: [TitleItem; MENU_ITEMS] =
        [TitleItem::Start, TitleItem::Data, TitleItem::Gallery, TitleItem::Settings, TitleItem::Quit];

    /// Native 0-based item index.
    pub const fn index(self) -> usize {
        match self {
            TitleItem::Start => 0,
            TitleItem::Data => 1,
            TitleItem::Gallery => 2,
            TitleItem::Settings => 3,
            TitleItem::Quit => 4,
        }
    }

    /// Resolve one dispatcher index; an index the loop never produces fails by
    /// name instead of mapping to an invented item.
    pub fn from_index(index: usize) -> Result<Self> {
        Self::ALL.get(index).copied().ok_or_else(|| {
            anyhow::anyhow!(
                "Pasture title menu item {index} has no dispatch: the loop at \
                 0x43f30..0x4440dc runs items 0..{MENU_ITEMS} and the 1-based \
                 selection compare at 0x4451d stores `i+1`"
            )
        })
    }
}

/// The title menu object (`0xc4cf5a0`): the 1-based selected index.
///
/// The native object is 16 bytes (`movups` clear at `0x4081ff`), but the only
/// field the title frame reads is `+0`, the selection; the port keeps just it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TitleScreen {
    selected: u32,
}

impl TitleScreen {
    /// Nothing selected: the state the title object is cleared to (`0x407190`,
    /// called at `0x408206`).
    pub const fn new() -> Self {
        Self { selected: 0 }
    }

    /// The 1-based selected index (`0xc4cf5a0`), 0 when nothing is selected.
    pub const fn selected(&self) -> u32 {
        self.selected
    }

    /// Clear the selection (`0x4081ff`/`0x408206`, `0x444256`).
    pub fn clear(&mut self) {
        self.selected = 0;
    }

    /// The item under a client point, 0-based; bounds are inclusive because the
    /// native loop compares with `comiss`/`jb` only.
    pub const fn hit(&self, x: i32, y: i32) -> Option<usize> {
        menu_hit(x, y)
    }

    /// The hover arm: a hit stores `i + 1` (`0x443f92`), a miss keeps the
    /// previous selection.
    pub fn hover(&mut self, x: i32, y: i32) -> Option<usize> {
        let index = self.hit(x, y)?;
        self.selected = index as u32 + 1;
        Some(index)
    }

    /// Move the selected bar by `step` items, wrapping at both ends.
    ///
    /// The cursor is the selection word the hover arm stores (`0xc4cf5a0`,
    /// cleared by `0x407190`), 0 meaning nothing is selected; a cold title
    /// enters the list in the step's direction, so forward selects the first
    /// bar and backward the last one. The native menu has no keyboard arm — the
    /// D-pad is the port's delivery binding (`input::DELIVERY_KEYS`) — and the
    /// wrap is that binding's rule: every press is a move on the visible
    /// selection instead of a silent clamp at either end.
    pub fn navigate(&mut self, step: i32) {
        if step == 0 {
            return;
        }
        let count = MENU_ITEMS as i32;
        let cursor = match self.selected {
            0 if step > 0 => -1,
            0 => 0,
            selected => selected as i32 - 1,
        };
        self.selected = (cursor + step).rem_euclid(count) as u32 + 1;
    }

    /// The click arm (`0x443f97`–`0x4440d0`): a hit dispatches its item, an
    /// outside click does nothing.
    pub fn click(&self, x: i32, y: i32) -> Result<Option<TitleItem>> {
        match self.hit(x, y) {
            Some(index) => Ok(Some(TitleItem::from_index(index)?)),
            None => Ok(None),
        }
    }

    /// Queue the title frame: segment 0 across the canvas, segment 1 at the
    /// logo box, then each label; the selected item queues the highlight
    /// ribbon (`0x445d5`, segment [`MENU_HIGHLIGHT_SEGMENT`]) at its `254 + 85i`
    /// strip before its own `238 + 85i` label (`0x44684`). The native order is
    /// that fall-through: the label covers the ribbon's middle and leaves its
    /// 20-px flanks on each side untouched, because the ribbon's quad is wider
    /// than the label's.
    pub fn draw(&self, scene: &mut Scene, host: &mut dyn HostServices) -> Result<()> {
        self.draw_background(scene, host)?;
        for index in 0..MENU_ITEMS {
            if self.selected == index as u32 + 1 {
                draw_segment(scene, host, MENU_HIGHLIGHT_SEGMENT, strip(index))?;
            }
            draw_segment(scene, host, MENU_SEGMENTS[index], bar(index))?;
        }
        Ok(())
    }

    /// Queue only the title art (segments 0 and 1). The DATA screen replaces
    /// the menu, so it keeps the background but not the clickable bars.
    pub fn draw_background(&self, scene: &mut Scene, host: &mut dyn HostServices) -> Result<()> {
        draw_segment(scene, host, BACKGROUND_SEGMENT, CANVAS)?;
        draw_segment(scene, host, LOGO_SEGMENT, LOGO_BOX)
    }
}

/// One menu label's destination: the native draw quad
/// `0x3ed1999a`/`0x3f4ccccd` = client `902..1152` (250 px, the label texture's
/// own width) centred at `238 + 85i` (`0x476d48`, `0x476c00`), 60 px tall
/// (`0x476b54`). It is the rectangle the hit loop tests.
pub fn bar(index: usize) -> Rect {
    let center = MENU_Y + MENU_STEP * index as i32;
    Rect {
        x: MENU_BAR_LEFT,
        y: center - MENU_HALF_HEIGHT,
        width: (MENU_BAR_RIGHT - MENU_BAR_LEFT) as u32,
        height: (MENU_HALF_HEIGHT * 2) as u32,
    }
}

/// The selected item's highlight ribbon: the `0x76830`/`0x76a14` quad (290 px,
/// 20 px wider than a label on each side), 26 px tall, centred at `254 + 85i`
/// (`0x76d68`, half-height `0x76b18`).
pub fn strip(index: usize) -> Rect {
    let center = MENU_SELECTED_Y + MENU_STEP * index as i32;
    Rect {
        x: MENU_QUAD_LEFT,
        y: center - MENU_STRIP_HALF,
        width: (MENU_QUAD_RIGHT - MENU_QUAD_LEFT) as u32,
        height: (MENU_STRIP_HALF * 2) as u32,
    }
}

/// The item index under a client point (`0x43f30`–`0x443f8c`), bounds
/// inclusive.
pub const fn menu_hit(x: i32, y: i32) -> Option<usize> {
    if x < MENU_HIT_LEFT || x > MENU_HIT_RIGHT {
        return None;
    }
    let mut index = 0;
    while index < MENU_ITEMS {
        let center = MENU_Y + MENU_STEP * index as i32;
        if y >= center - MENU_HALF_HEIGHT && y <= center + MENU_HALF_HEIGHT {
            return Some(index);
        }
        index += 1;
    }
    None
}

fn draw_segment(
    scene: &mut Scene,
    host: &mut dyn HostServices,
    segment: usize,
    dest: Rect,
) -> Result<()> {
    scene.draw(
        host,
        &NativeDraw::Frame {
            site: SITE,
            segment,
            dest,
            tint: TINT,
        },
    )
}

/// Which direction the 08.14 row-click model routes a click.
///
/// The title entry opens the load direction (`0xc4bde84 = 1` at `0x44400e`);
/// the game-side entry (`0x42a2b8`, save direction 0) is recovered by the
/// shared [`DataScreen`], which supersedes this per-row route (design 08.16;
/// the old leaf line is registered pending adjudication).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ListMode {
    /// Read a record back (`0x423ad0`).
    Load,
    /// Write the live state into a record.
    Save,
}

/// What one DATA-list click does: read or write one client-scoped slot.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SlotCommand {
    /// Read this slot and resume it.
    Load(Slot),
    /// Write the live state into this slot.
    Save(Slot),
}

/// One displayed DATA row.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SlotRow {
    /// Native record index, 0-based (`0..21`).
    pub index: usize,
    /// The client Save slot this row addresses.
    pub slot: Slot,
    /// Day word of the record (`+8`); `None` when the record is empty.
    pub day: Option<u32>,
    /// `DATA  %d  -AUTOSAVE-` for record 0, `DATA  %d` otherwise.
    pub label: String,
    /// `DAY   %d` for an occupied record, [`NO_DATA`] for an empty one.
    pub day_text: String,
}

impl SlotRow {
    /// Whether the row carries a loadable record.
    pub const fn occupied(&self) -> bool {
        self.day.is_some()
    }
}

/// The DATA list over the 21 native records.
///
/// The port cannot read the native `save.dat` records back as state (their
/// unnamed spans are the `Open` of `save import`), so a row is
/// occupied when the client Save slot exists and its machine snapshot carries a
/// non-zero day; that is the same day word the native list prints (`+8`).
#[derive(Clone, Debug)]
pub struct SlotList {
    rows: Vec<SlotRow>,
}

impl SlotList {
    /// Read every row from the client Save namespace. A missing slot is an
    /// empty record; a corrupt one fails by name instead of showing a
    /// plausible day.
    pub fn scan(host: &mut dyn HostServices, client: ClientId) -> Result<Self> {
        let mut rows = Vec::with_capacity(SLOT_ROWS);
        for index in 0..SLOT_ROWS {
            let slot = row_slot(index);
            let day = match save::read_slot(host, client, slot)? {
                Some(blob) => saved_day(&blob)?,
                None => 0,
            };
            let occupied = (day > 0).then_some(day);
            rows.push(SlotRow {
                index,
                slot,
                day: occupied,
                label: rules::slot_label(index as u32, index == AUTOSAVE_ROW),
                day_text: match occupied {
                    Some(day) => rules::day_label(day),
                    None => NO_DATA.to_owned(),
                },
            });
        }
        Ok(Self { rows })
    }

    /// The rows in native record order.
    pub fn rows(&self) -> &[SlotRow] {
        &self.rows
    }

    /// One row by index; an index outside the 21 records fails by name.
    pub fn row(&self, index: usize) -> Result<&SlotRow> {
        self.rows.get(index).ok_or_else(|| {
            anyhow::anyhow!(
                "Pasture DATA row {index} outside 0..{SLOT_ROWS} (21 x 0xC18 @ 0xc4beca8)"
            )
        })
    }

    /// Route one click on a row: the 08.14 row-click model.
    ///
    /// In load mode an empty record is not loadable and the click is ignored
    /// (`0x423a36`); in save mode an empty record is the write destination.
    /// This route has no confirmation step, so a save over an occupied record
    /// fails by name; [`DataScreen`] carries the recovered action-button and
    /// confirmation flow (`0x423ad0`, `0x423e31`) instead and is what the
    /// adapter's screens run (design 08.16, old line registered pending
    /// adjudication).
    pub fn click(&self, index: usize, mode: ListMode) -> Result<Option<SlotCommand>> {
        let row = self.row(index)?;
        match (mode, row.occupied()) {
            (ListMode::Load, true) => Ok(Some(SlotCommand::Load(row.slot))),
            (ListMode::Load, false) => Ok(None),
            (ListMode::Save, false) => Ok(Some(SlotCommand::Save(row.slot))),
            (ListMode::Save, true) => bail!(
                "Open: the DATA overwrite confirmation for row {index} is not recovered \
                 (0x423a9c..0x423ae8); refusing to write over an occupied record"
            ),
        }
    }

    /// Whether a client point is on the return button (`[80,200] x [620,670]`).
    pub const fn return_hit(x: i32, y: i32) -> bool {
        x >= RETURN_BOX.x
            && x <= RETURN_BOX.x + RETURN_BOX.width as i32
            && y >= RETURN_BOX.y
            && y <= RETURN_BOX.y + RETURN_BOX.height as i32
    }
}

/// The slot one record row addresses: record 0 is the autosave
/// (`0x424b95` chooses the `-AUTOSAVE-` label for slot number 0).
pub const fn row_slot(index: usize) -> Slot {
    if index == AUTOSAVE_ROW {
        Slot::Autosave
    } else {
        Slot::Numbered(index as u32)
    }
}

/// The day word of one saved slot.
///
/// A DATA slot carries the same versioned blob the day path writes
/// (`SaveBlob` with the rules port section), so the day is that section's first
/// word; `rules::port_day` applies the section's own length check.
fn saved_day(blob: &SaveBlob) -> Result<u32> {
    rules::port_day(&blob.port)
}

// ---------------------------------------------------------------------------
// The shared DATA screen (design 08.16)
// ---------------------------------------------------------------------------

/// Direction word (`0xc4bde84`): 1 = load (title entry, store @ `0x44400e`),
/// 0 = save (game entry, store @ `0x42a2c2`). The title and the game share one
/// screen object; only this word differs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DataDirection {
    /// Game entry: the screen writes records.
    Save,
    /// Title entry: the screen reads records back.
    Load,
}

impl DataDirection {
    /// The word the native direction field holds.
    pub const fn native(self) -> u32 {
        match self {
            DataDirection::Save => 0,
            DataDirection::Load => 1,
        }
    }
}

/// The dialog state word (`0xc4bde88`): 0 none, 4 empty-slot save, 5 overwrite
/// save, 6 load, 7 delete (`0x42399e`, `0x423e31`–`0x423f63`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum DataDialog {
    /// 0: no confirmation on screen.
    #[default]
    None,
    /// 4: "save this empty record?" (`0x4239c9`).
    SaveEmpty,
    /// 5: "overwrite this record?" (`0x423f07`).
    SaveOverwrite,
    /// 6: "load this record?" (`0x423f10`).
    Load,
    /// 7: "delete this record?" (`0x4239b7`).
    Delete,
}

impl DataDialog {
    /// The word the native dialog field holds (also the prompt's label id).
    pub const fn native(self) -> u32 {
        match self {
            DataDialog::None => 0,
            DataDialog::SaveEmpty => 4,
            DataDialog::SaveOverwrite => 5,
            DataDialog::Load => 6,
            DataDialog::Delete => 7,
        }
    }
}

/// What a confirmed DATA action hands to the adapter.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DataOutcome {
    /// State 4/5 confirmed: write the live state into this record
    /// (`0x430a90`, `0x423fd6`).
    Save(Slot),
    /// State 6 confirmed: load the record back over the live block
    /// (controller target 2, `0x423f3c`–`0x423f56`; `0x40856a`).
    Load(Slot),
    /// State 7 confirmed: clear the record (`0x430b60`, `0x423f9c`).
    Delete(Slot),
    /// The close button or a right click with nothing selected: leave the
    /// screen (title side clears the title object `0x424232`; game side stores
    /// screen state 0 and clears the bar hover `0x42424d`).
    Close,
}

/// One update tick's result.
///
/// `left_hit` says the left press landed on a screen rectangle; the adapter
/// consumes such a press before the dialogue advance, while a press that
/// misses every rectangle falls through to the script page (the delivery
/// bridge's input priority, design 08.16 section 4).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DataUpdate {
    /// The confirmed action, if this tick completed one.
    pub outcome: Option<DataOutcome>,
    /// Whether the left press hit a screen rectangle.
    pub left_hit: bool,
}

/// One tick's input, reduced to what the DATA update body reads.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DataPointer {
    /// Client-space pointer.
    pub x: i32,
    /// Client-space pointer.
    pub y: i32,
    /// The left button is held now (scrollbar drag continue/release).
    pub left_down: bool,
    /// The left button's press edge (`0x4a3ff1` read sites).
    pub left_pressed: bool,
    /// The right button's press edge (`0x4a3ff2`; close or clear selection).
    ///
    /// The port's ESC key feeds the same edge (`input::back_pressed`): the
    /// native program has no ESC poll site, and these bodies have no second
    /// cancel state to reach.
    pub right_pressed: bool,
    /// `WM_MOUSEWHEEL` up (`0x4a3ff7`).
    pub wheel_up: bool,
    /// `WM_MOUSEWHEEL` down (`0x4a3ff8`).
    pub wheel_down: bool,
}

/// Row band: centre of the first visible row (`0x476cd8` = 193.0).
pub const ROW_Y: i32 = 193;
/// Distance between row centres (`0x476bf0` = 80.0).
pub const ROW_STEP: i32 = 80;
/// Half-height of a row band (`0x476b74` = 40.0).
pub const ROW_HALF: i32 = 40;
/// Left edge of the clickable row band (`0x476cf4` = 204.0).
pub const ROW_LEFT: i32 = 204;
/// Right edge of the clickable row band (`0x477050` = 1076.0).
pub const ROW_RIGHT: i32 = 1076;
/// Left edge of an occupied row's delete strip (`0x47702c` = 1043.0).
pub const DELETE_LEFT: i32 = 1043;
/// Right edge of an occupied row's delete strip (`0x477054` = 1077.0).
pub const DELETE_RIGHT: i32 = 1077;
/// Visible rows (`cmp esi,5` @ `0x423b12`).
pub const VISIBLE_ROWS: usize = 5;
/// The largest top row (`cmpl $0x10` @ `0x423bd6`, `0x423c98`).
pub const TOP_MAX: u32 = 16;
/// Scrollbar band (`0x47705c`/`0x477074`, `0x476c6c`/`0x476ee8`).
pub const SCROLLBAR_BOX: Rect = Rect {
    x: 1097,
    y: 132,
    width: 34,
    height: 448,
};
/// One scroll step for the drag mapping: `448 / 17` (`0x476b48` =
/// 26.3529415, the `.rdata` dword `0x41d2d2d3`).
pub const SCROLL_STEP: f32 = 26.352_941;
/// Thumb centre at top 0 (`leal 0x114(...)` @ `0x423bf6`).
pub const THUMB_BASE: i32 = 276;
/// Thumb travel per top row (`+ 10 * top` @ `0x423bf6`).
pub const THUMB_STEP: i32 = 10;
/// Thumb half-height (`0x476c7c` = 138.0).
pub const THUMB_HALF: i32 = 138;
/// Scroll-arrow x band (`0x477060`/`0x477070` = 1098/1130).
pub const ARROW_LEFT: i32 = 1098;
/// Scroll-arrow x band right edge.
pub const ARROW_RIGHT: i32 = 1130;
/// First scroll-arrow centre (`0x476c48` = 113.0).
pub const ARROW_Y: i32 = 113;
/// Distance between the up and down arrows (`0x476e80` = 486.0).
pub const ARROW_STEP: i32 = 486;
/// Arrow half-height (`0x476b20` = 16.0).
pub const ARROW_HALF: i32 = 16;
/// First action button centre (`0x476ecc` = 563.0). The design prose writes
/// 573; the cited constant measures 563.
pub const ACTION_X: i32 = 563;
/// Distance between action button centres (`0x476cf8` = 205.0).
pub const ACTION_STEP: i32 = 205;
/// Action button half-width (`0x476c24` = 96.0).
pub const ACTION_HALF: i32 = 96;
/// Action button band top (`0x476ed8` = 570.0).
pub const ACTION_TOP: i32 = 570;
/// Action button band bottom (`0x476f30` = 640.0).
pub const ACTION_BOTTOM: i32 = 640;
/// First confirm button centre (`0x476fe0` = 880.0).
pub const CONFIRM_X: i32 = 880;
/// Distance between confirm button centres (`0x476c3c` = 105.0).
pub const CONFIRM_STEP: i32 = 105;
/// Confirm button half-width (`0x476b80` = 43.0).
pub const CONFIRM_HALF: i32 = 43;
/// Confirm button half-height around the selected row (`0x476b2c` = 19.0).
pub const CONFIRM_HALF_HEIGHT: i32 = 19;
/// Close button (`0x477018`/`0x47704c`, `0x476c34`/`0x476c80`).
///
/// The design prose writes the bottom edge as 132; the cited constant measures
/// 140 (`0x476c80`), and the hit test compares against it at `0x4241e0`.
pub const CLOSE_BOX: Rect = Rect {
    x: 1029,
    y: 102,
    width: 38,
    height: 38,
};

// -- the DATA window's container art (body `0x424270`) ------------------------
//
// Each art draw of the body is a quad pushed into the loaded container and
// handed to `0x406690` with the segment index; the quad corners are two x and
// two y literals converted as `x = (1 + ndc) * 640`, `y = (1 - ndc) * 360`.
// Every destination below is that conversion at the literal the body loads.

/// RVA of the `pic\menu\sys.tad` literal the window object `0x4a8e18` is loaded
/// from (`0x4451f7`). The body draws the frame, the row bands, the strip, the
/// confirmation buttons and the scrollbar out of it.
pub const DATA_SITE: u32 = 0x76498;
/// RVA of the `pic\menu\ward.tad` literal (object `0x4a5b90`, `0x4451d9`): the
/// two icons an occupied row carries.
pub const WARD_SITE: u32 = 0x76450;

/// The window background: `sys.tad` segment 0 (`push 0` @ `0x42430c`) across the
/// quad `0x477334`/`0x4769b4` .. `0x476974`/`0x477350`, i.e. client
/// `187..1093 x 91..621`. The item box quotes the same four literals for its
/// panel; its `game::PANEL` rounds them to `186,90,908,533`.
pub const DATA_PANEL: Rect = Rect {
    x: 187,
    y: 91,
    width: 906,
    height: 530,
};
/// `sys.tad` segment 0: the window background.
pub const PANEL_SEGMENT: usize = 0;
/// `sys.tad` segment 1 (`push 1` @ `0x42447b`): one separator band per visible
/// row, `207..1073` wide and four pixels tall at `row + 38` (`0x3f2d3333` /
/// `0xbf2d3333` = `+/-0.676471` across, `0x476d3c` = 233 and `0x476ae0` = 2.0
/// around the row centre `193 + 80i`). The click band is the wider
/// `ROW_LEFT..ROW_RIGHT`.
pub const ROW_SEPARATOR_SEGMENT: usize = 1;
/// Separator band top from the row centre: `40 - 2`.
pub const ROW_SEPARATOR_OFFSET: i32 = 38;
/// Separator band height (`0x476ae0` = 2.0 half-height).
pub const ROW_SEPARATOR_HEIGHT: u32 = 4;
/// Separator band inset from `ROW_LEFT`/`ROW_RIGHT` (`+/-0.676471 * 640`).
pub const ROW_SEPARATOR_LEFT: i32 = 207;
/// Separator band right edge.
pub const ROW_SEPARATOR_RIGHT: i32 = 1073;
/// `sys.tad` segment 2 (`push 2` @ `0x4245c2`): the hovered row's band, the full
/// click rectangle `ROW_LEFT..ROW_RIGHT x row +/- ROW_HALF` (`0x47730c` /
/// `0x47695c` = `+/-0.68125`).
pub const ROW_HOVER_SEGMENT: usize = 2;
/// `sys.tad` segment 3 (`push 3` @ `0x4246c7`): the selected row's marker, `16`
/// pixels wide at `212..228` (`0x4772f8` / `0x4772d4`) and `row +/- 15`
/// (`0x476b1c`).
pub const ROW_SELECTED_SEGMENT: usize = 3;
/// Selected marker box.
pub const ROW_MARK: Rect = Rect {
    x: 212,
    y: -15,
    width: 16,
    height: 30,
};
/// `sys.tad` segment 4 (`push 4` @ `0x424ca7`, `0x424da4`): the delete strip of
/// an occupied row, `DELETE_LEFT..DELETE_RIGHT` (`0x476904` / `0x476944` =
/// `0.629688` / `0.670313`) by `row +/- 36` (`0x476b68`). The body swaps the
/// quad's texture coordinates between the hover and the resting state
/// (`0x477760` against the ambient `0x4777b0`); the port draws the segment at
/// the same destination for both, so the strip's hover look stays open.
pub const DELETE_STRIP_SEGMENT: usize = 4;
/// Delete strip half-height (`0x476b68` = 36.0).
pub const DELETE_STRIP_HALF: i32 = 36;
/// `sys.tad` segments 5/6/7 (`0x4248ca`/`0x4249e6`/`0x424a59`): a confirmation
/// button's resting, hovered and frame layers. The body draws 5 for both
/// buttons, 6 over the hovered one and 7 last over each; 7 is the wider
/// `centre +/- 45` x `row +/- 21` layer of 5/6's `centre +/- 43` x `row +/- 19`.
pub const CONFIRM_SEGMENT: usize = 5;
/// The hovered confirmation button.
pub const CONFIRM_HOVER_SEGMENT: usize = 6;
/// The layer the body draws over every confirmation button.
pub const CONFIRM_FRAME_SEGMENT: usize = 7;
/// Frame layer half-width (`0x476b84` = 45.0).
pub const CONFIRM_FRAME_HALF: i32 = 45;
/// Frame layer half-height (`0x476b34` = 21.0).
pub const CONFIRM_FRAME_HALF_HEIGHT: i32 = 21;
/// `sys.tad` segment 8 (`push 8` @ `0x4257a4`): the scrollbar track, the same
/// [`SCROLLBAR_BOX`] the drag test uses.
pub const SCROLLBAR_SEGMENT: usize = 8;
/// `sys.tad` segment 9 (`push 9` @ `0x425986`): the thumb, `1103..1125`
/// (`0x476998` / `0x4769c8`) at `THUMB_BASE + THUMB_STEP * top +/- THUMB_HALF`.
pub const THUMB_SEGMENT: usize = 9;
/// Thumb width (`0.723438` / `0.757813` across).
pub const THUMB_WIDTH: u32 = 22;
/// Thumb left edge.
pub const THUMB_LEFT: i32 = 1103;
/// `sys.tad` segment `0xa` (`push 0xa` @ `0x42584c`): the up arrow,
/// `ARROW_LEFT..ARROW_RIGHT x ARROW_Y +/- ARROW_HALF`.
pub const ARROW_UP_SEGMENT: usize = 0xA;
/// `sys.tad` segment `0xb` (`push 0xb` @ `0x4258e6`): the down arrow, one
/// [`ARROW_STEP`] lower.
pub const ARROW_DOWN_SEGMENT: usize = 0xB;
/// `ward.tad` segment 1 (`push 1` @ `0x424f50`): an occupied row's left icon,
/// `487..527` (`0x47716c` / `0x477138`) by `row - 20 .. row + 20`.
pub const ROW_ICON_SEGMENT: usize = 1;
/// `ward.tad` segment 3 (`push 3` @ `0x4250ee`): the second row icon,
/// `681..721` (`0x476714` / `0x476744`).
pub const ROW_ICON_ALT_SEGMENT: usize = 3;
/// Left row icon box (`487` = `0x47716c`; half-size `0x476b30` = 20.0).
pub const ROW_ICON: Rect = Rect {
    x: 487,
    y: -20,
    width: 40,
    height: 40,
};
/// Second row icon box (`681` = `0x476714`).
pub const ROW_ICON_ALT: Rect = Rect {
    x: 681,
    y: -20,
    width: 40,
    height: 40,
};
/// `item.tad` segment 8 (`0x42564f` pushes `8 + hover`): an action button; the
/// hovered one is segment 9. The box is `ACTION_X + ACTION_STEP * i +/-
/// ACTION_HALF` across `ACTION_TOP..ACTION_BOTTOM`.
pub const ACTION_SEGMENT: usize = 8;
/// The hovered action button (`9`); the body adds the hover word to `8`
/// (`sete` + `addl $0x8` @ `0x425645`).
pub const ACTION_HOVER_SEGMENT: usize = 9;
/// `item.tad` segment `0xf` (`push 0xf` @ `0x425af6`): the close button; the
/// hovered one is segment `0xe` (`push 0xe` @ `0x425a6c`). Both cover
/// [`CLOSE_BOX`] (`0x4768e0`/`0x476940` by `0x476984`/`0x4768e8`).
pub const CLOSE_SEGMENT: usize = 0xF;
/// The hovered close button (`0xe`).
pub const CLOSE_HOVER_SEGMENT: usize = 0xE;
/// `map.tad` segment `0xb` (`push 0xb` @ `0x4243a6`): the window's corner icon,
/// `197..247` (`0x47731c` / `0x4772a4`) by `97..147` (`0x4769a0` / `0x4768d0`).
pub const WINDOW_ICON_SEGMENT: usize = 0xB;
/// Corner icon box.
pub const WINDOW_ICON: Rect = Rect {
    x: 197,
    y: 97,
    width: 50,
    height: 50,
};

/// The DATA window title's box (`0x477820` = 258,102,200,40) and face size
/// (`0x41c00000` = 24.0), drawn from the label id [`LABEL_WINDOW`].
pub const TITLE_BOX: Rect = Rect {
    x: 258,
    y: 102,
    width: 200,
    height: 40,
};
/// Face size of the window title (`0x41c00000` = 24.0).
pub const TITLE_SIZE_PX: u16 = 24;
/// Row label box x (`0x43700000` = 240.0); y is `row - 36`.
pub const ROW_LABEL_X: i32 = 240;
/// Row label box (`240, row-36, 400, 40`, face `0x41a00000` = 20.0).
pub const ROW_LABEL_TOP: i32 = 36;
/// Day label box y offset (`row - 4`; the same 240/400/40 box).
pub const DAY_LABEL_TOP: i32 = 4;
/// Empty-record marker box x (`0x43f28000` = 485.0); y is `row - 20`.
pub const NO_DATA_X: i32 = 485;
/// Empty-record marker box y offset (`row - 20`).
pub const NO_DATA_TOP: i32 = 20;
/// Face size of the empty-record marker (`0x41e00000` = 28.0).
pub const NO_DATA_SIZE_PX: u16 = 28;
/// Row label face size (`0x41a00000` = 20.0).
pub const ROW_LABEL_SIZE_PX: u16 = 20;
/// Dialog prompt box x (`0x43dc0000` = 440.0); y is `row - 20`.
pub const PROMPT_X: i32 = 440;
/// Dialog prompt face size (`0x41b00000` = 22.0).
pub const PROMPT_SIZE_PX: u16 = 22;
/// Action label box y (`0x44110000` = 580.0).
pub const ACTION_LABEL_Y: i32 = 580;
/// Action label face size (`0x41c00000` = 24.0).
pub const ACTION_LABEL_SIZE_PX: u16 = 24;
/// Confirm label box half-width (`0x476b98`); x is `centre - 50`.
pub const CONFIRM_LABEL_HALF: i32 = 50;
/// Confirm label face size (`0x41a00000` = 20.0).
pub const CONFIRM_LABEL_SIZE_PX: u16 = 20;

/// The label table (`0x4a2eac`, 8 bytes per entry: the text pointer and a
/// chained next id the draw never reads).
///
/// The ids are 1-based and the pointer is addressed as `base + id * 8`
/// (`0x4a2eac(,%edx,8)` @ `0x4247d8`, `0x4a2eac(,%eax,8)` @ `0x425708`); a
/// pool id is the pointer VA minus the image base. The port keeps the
/// `(id, pointer)` pairs only, references the segments by id and never embeds
/// the text.
pub const LABEL_TABLE: [(u32, u32); 9] = [
    (1, 0x7_6028),
    (2, 0x7_6030),
    (3, 0x5_9580),
    (4, 0x7_6038),
    (5, 0x7_6054),
    (6, 0x7_6070),
    (7, 0x7_608c),
    (8, 0x7_5208),
    (9, 0x7_60a4),
];

/// The window title's pool id: the command bar's slot-4 label pointer
/// (`0x4a34ac` -> VA `0x475190`).
pub const LABEL_WINDOW: u32 = 0x7_5190;

/// The label id of a confirmation prompt: the dialog state word itself
/// (`0x4247d8` indexes the table with the state).
pub fn prompt_label(dialog: DataDialog) -> u32 {
    dialog.native()
}

/// The pool id behind one label-table id; an id the table does not carry fails
/// by name.
pub fn label_id(id: u32) -> Result<u32> {
    LABEL_TABLE
        .iter()
        .find(|(label, _)| *label == id)
        .map(|(_, pointer)| *pointer)
        .ok_or_else(|| {
            anyhow::anyhow!(
                "Pasture DATA label id {id} is outside the 1..9 table at 0x4a2eac"
            )
        })
}

/// The shared DATA screen over the 21 native records (design 08.16).
///
/// The native object `0xc4bde84` carries the direction word, the dialog state,
/// the three row actions, the clicked/selected row, the hover words and the
/// top row; this type keeps the same facts and performs no host work itself.
/// The adapter carries the returned [`DataOutcome`] through `HostServices`,
/// exactly as the screen's click arms call `0x430a90`/`0x430b60`/the controller.
#[derive(Clone, Debug)]
pub struct DataScreen {
    list: SlotList,
    direction: DataDirection,
    dialog: DataDialog,
    /// Row action values (`0xc4bde8c/90/94`): 1 save, 2 load, 3 close, 0 none.
    actions: [u32; 3],
    /// Row-body hover, absolute 1-based (`0xc4bde98`).
    clicked_row: u32,
    /// Selected row, absolute 1-based (`0xc4bde9c`).
    selected: u32,
    /// Confirm-button hover, 1-based (`0xc4bdea8`).
    confirm_hover: u32,
    /// Action-button hover, 1-based (`0xc4bdea0`).
    action_hover: u32,
    /// Close-button hover (`0xc4bdeac`).
    close_hover: bool,
    /// Delete-strip hover, viewport 1-based (`0xc4bdeb0`).
    row_hover: u32,
    /// Top visible row (`0xc4bdeb4`, 0..=16).
    top: u32,
    /// Scroll-arrow hover, 1-based (`0xc4bdeb8`).
    arrow_hover: u32,
    /// Scrollbar drag flag (`0xc4bdebc`).
    drag: bool,
}

impl DataScreen {
    /// A screen over `list` in `direction`, with every native field cleared:
    /// the state both entries store before opening (`0x42a2c2`–`0x42a324`,
    /// `0x444004`–`0x444076`).
    pub fn new(list: SlotList, direction: DataDirection) -> Self {
        Self {
            list,
            direction,
            dialog: DataDialog::None,
            actions: [0; 3],
            clicked_row: 0,
            selected: 0,
            confirm_hover: 0,
            action_hover: 0,
            close_hover: false,
            row_hover: 0,
            top: 0,
            arrow_hover: 0,
            drag: false,
        }
    }

    /// The direction word.
    pub const fn direction(&self) -> DataDirection {
        self.direction
    }

    /// The rows in native record order.
    pub fn rows(&self) -> &[SlotRow] {
        self.list.rows()
    }

    /// The top visible row (`0xc4bdeb4`).
    pub const fn top(&self) -> u32 {
        self.top
    }

    /// The selected row, absolute 1-based; 0 when nothing is selected.
    pub const fn selected(&self) -> u32 {
        self.selected
    }

    /// The dialog state word.
    pub const fn dialog(&self) -> DataDialog {
        self.dialog
    }

    /// The row action values (1 save, 2 load, 3 close).
    pub const fn actions(&self) -> [u32; 3] {
        self.actions
    }

    /// The row action hover, 1-based (0 = none).
    pub const fn action_hover(&self) -> u32 {
        self.action_hover
    }

    /// The confirm-button hover, 1-based (0 = none).
    pub const fn confirm_hover(&self) -> u32 {
        self.confirm_hover
    }

    /// The delete-strip hover, viewport 1-based (0 = none).
    pub const fn row_hover(&self) -> u32 {
        self.row_hover
    }

    /// The scroll-arrow hover, 1-based (0 = none).
    pub const fn arrow_hover(&self) -> u32 {
        self.arrow_hover
    }

    /// Whether the close button is hovered.
    pub const fn close_hover(&self) -> bool {
        self.close_hover
    }

    /// Whether a scrollbar drag is in progress.
    pub const fn dragging(&self) -> bool {
        self.drag
    }

    /// Re-read every row, keeping the screen state: the native list reads the
    /// live record array, so a write or delete shows on the next frame.
    pub fn refresh(&mut self, host: &mut dyn HostServices, client: ClientId) -> Result<()> {
        self.list = SlotList::scan(host, client)?;
        Ok(())
    }

    /// One update tick in the native order (`0x423890`): rows, wheel,
    /// scrollbar, arrows, right-click, then — with a selection — the dialog
    /// buttons and the action buttons, then the close button.
    pub fn update(&mut self, input: &DataPointer) -> Result<DataUpdate> {
        // The body clears the row hover and the close hover before its tests
        // (`0x4238c8`, `0x4241aa`).
        self.row_hover = 0;
        self.close_hover = false;

        if self.selected == 0 {
            for index in 0..VISIBLE_ROWS {
                let absolute = self.top as usize + index;
                let row = self.list.row(absolute)?;
                let y = row_y(index);
                // Occupied rows carry the delete strip at their right end;
                // a hit selects the row and opens the delete confirmation
                // directly (`0x4239c1`–`0x4239bc`).
                if row.occupied()
                    && in_band(input.x, DELETE_LEFT, DELETE_RIGHT)
                    && in_band(input.y, y - ROW_HALF, y + ROW_HALF)
                {
                    self.row_hover = index as u32 + 1;
                    if input.left_pressed {
                        self.selected = absolute as u32 + 1;
                        self.clicked_row = 0;
                        self.dialog = DataDialog::Delete;
                        self.action_hover = 0;
                        self.confirm_hover = 0;
                        return Ok(DataUpdate {
                            outcome: None,
                            left_hit: true,
                        });
                    }
                }
                if in_band(input.x, ROW_LEFT, ROW_RIGHT)
                    && in_band(input.y, y - ROW_HALF, y + ROW_HALF)
                {
                    self.clicked_row = absolute as u32 + 1;
                    if input.left_pressed {
                        // In load direction an empty record is not loadable
                        // (`0x423a2d`–`0x423a38`).
                        if self.direction == DataDirection::Load && !row.occupied() {
                            continue;
                        }
                        self.selected = absolute as u32 + 1;
                        self.actions = [0; 3];
                        if row.occupied() {
                            // The save action exists only in the game (mode 2)
                            // and never on the autosave row (`0x423ade`).
                            if absolute != AUTOSAVE_ROW && self.direction == DataDirection::Save {
                                self.actions[0] = 1;
                            }
                            self.actions[1] = 2;
                            self.actions[2] = 3;
                        } else {
                            self.actions[2] = 3;
                            // The autosave row's empty record opens only the
                            // close action (`0x423ab6`).
                            if absolute != AUTOSAVE_ROW {
                                self.dialog = DataDialog::SaveEmpty;
                            }
                        }
                        return Ok(DataUpdate {
                            outcome: None,
                            left_hit: true,
                        });
                    }
                }
            }

            // Wheel bytes step the top row and clamp it (`0x423b1b`/`0x423b41`).
            if input.wheel_up {
                self.top = self.top.saturating_sub(1);
            }
            if input.wheel_down {
                self.top = (self.top + 1).min(TOP_MAX);
            }

            // Scrollbar: a click maps the pointer into the top row and a hit
            // on the thumb starts dragging (`0x423b56`–`0x423c17`).
            if in_band(input.x, SCROLLBAR_BOX.x, SCROLLBAR_BOX.x + SCROLLBAR_BOX.width as i32)
                && in_band(input.y, SCROLLBAR_BOX.y, SCROLLBAR_BOX.y + SCROLLBAR_BOX.height as i32)
            {
                if input.left_pressed {
                    let top = scroll_top_for(input.y);
                    self.top = top;
                    if thumb_hit(top, input.y) {
                        self.drag = true;
                    }
                }
            }
            if self.drag {
                if input.left_down {
                    self.top = scroll_top_for(input.y);
                } else {
                    self.drag = false;
                }
            }

            // Scroll arrows above and below the bar (`0x423cd0`–`0x423da0`).
            if !self.drag {
                for index in 0..2 {
                    let centre = ARROW_Y + ARROW_STEP * index as i32;
                    if in_band(input.x, ARROW_LEFT, ARROW_RIGHT)
                        && in_band(input.y, centre - ARROW_HALF, centre + ARROW_HALF)
                    {
                        self.arrow_hover = index as u32 + 1;
                        if input.left_pressed {
                            if index == 0 {
                                self.top = self.top.saturating_sub(1);
                            } else {
                                self.top = (self.top + 1).min(TOP_MAX);
                            }
                        }
                    }
                }
            }

            // A right click with nothing selected leaves the screen
            // (`0x423db2`–`0x423e26`).
            if input.right_pressed {
                return Ok(DataUpdate {
                    outcome: Some(DataOutcome::Close),
                    left_hit: false,
                });
            }
        } else {
            let row_index = self.selected as usize - 1;
            let row_y = row_y(row_index.saturating_sub(self.top as usize));

            // Confirmation buttons land on the selected row (`0x423e60`).
            if self.dialog != DataDialog::None {
                for index in 0..2 {
                    let centre = CONFIRM_X + CONFIRM_STEP * index as i32;
                    if in_band(input.x, centre - CONFIRM_HALF, centre + CONFIRM_HALF)
                        && in_band(
                            input.y,
                            row_y - CONFIRM_HALF_HEIGHT,
                            row_y + CONFIRM_HALF_HEIGHT,
                        )
                    {
                        self.confirm_hover = index as u32 + 1;
                        if input.left_pressed {
                            let outcome = if index == 0 { self.confirm()? } else { None };
                            self.clear_selection();
                            return Ok(DataUpdate {
                                outcome,
                                left_hit: true,
                            });
                        }
                    }
                }
            }

            // Row action buttons: enable flags first, then the click's route
            // (`0x424060`–`0x42417e`).
            for index in 0..3 {
                if self.actions[index] == 0 {
                    continue;
                }
                let centre = ACTION_X + ACTION_STEP * index as i32;
                if in_band(input.x, centre - ACTION_HALF, centre + ACTION_HALF)
                    && in_band(input.y, ACTION_TOP, ACTION_BOTTOM)
                {
                    self.action_hover = index as u32 + 1;
                    if input.left_pressed {
                        match self.actions[index] {
                            1 => {
                                let row = self.list.row(row_index)?;
                                self.dialog = if row.occupied() {
                                    DataDialog::SaveOverwrite
                                } else {
                                    DataDialog::SaveEmpty
                                };
                                self.clicked_row = 0;
                            }
                            2 => {
                                self.dialog = DataDialog::Load;
                                self.clicked_row = 0;
                            }
                            _ => {
                                // Action id 3 (close) clears the selection.
                                self.clear_selection();
                                return Ok(DataUpdate {
                                    outcome: None,
                                    left_hit: true,
                                });
                            }
                        }
                    }
                }
            }

            // A right click with a selection clears it (`0x42417e`).
            if input.right_pressed {
                self.clear_selection();
            }
        }

        // Close button, in both states (`0x42419b`–`0x424263`).
        if in_band(
            input.x,
            CLOSE_BOX.x,
            CLOSE_BOX.x + CLOSE_BOX.width as i32,
        ) && in_band(
            input.y,
            CLOSE_BOX.y,
            CLOSE_BOX.y + CLOSE_BOX.height as i32,
        ) {
            self.close_hover = true;
            if input.left_pressed {
                return Ok(DataUpdate {
                    outcome: Some(DataOutcome::Close),
                    left_hit: true,
                });
            }
        }
        Ok(DataUpdate {
            outcome: None,
            left_hit: false,
        })
    }

    /// Queue the screen's art and texts: the window background and its corner
    /// icon, the five row bands, the selected row's action bar, the
    /// confirmation dialog, the scrollbar and the close button, then the
    /// measured texts.
    ///
    /// The two unnamed record fields (`+0` at x 225, `+0x18` at x 370) stay the
    /// open differences of this leaf (README).
    ///
    /// Open gap: the six per-row icon slots (`0x4251bc`–`0x4254b0`) key on the
    /// six record words at `0xc4bee78 + 0x30i` that the port does not carry —
    /// `pic\unit\<i + 1>.tad` segment 0 at `828 + 25i` across `row +/- 30`, or
    /// `sys.tad` segment `0x15 + i` when the word is `-1`.
    pub fn draw(
        &self,
        scene: &mut Scene,
        host: &mut dyn HostServices,
        table: &TextTable,
    ) -> Result<()> {
        draw_frame(scene, host, DATA_SITE, PANEL_SEGMENT, DATA_PANEL)?;
        draw_frame(scene, host, MAP_SITE, WINDOW_ICON_SEGMENT, WINDOW_ICON)?;
        for index in 0..VISIBLE_ROWS {
            draw_frame(
                scene,
                host,
                DATA_SITE,
                ROW_SEPARATOR_SEGMENT,
                row_separator(index),
            )?;
        }
        draw_segment_text(
            scene,
            host,
            table,
            0x424404,
            LABEL_WINDOW,
            TITLE_BOX,
            TITLE_SIZE_PX,
        )?;
        for index in 0..VISIBLE_ROWS {
            let absolute = self.top as usize + index;
            let row = self.list.row(absolute)?;
            let y = row_y(index);
            if self.clicked_row as usize == absolute + 1 {
                draw_frame(scene, host, DATA_SITE, ROW_HOVER_SEGMENT, row_hover(index))?;
            }
            if self.selected as usize == absolute + 1 {
                draw_frame(
                    scene,
                    host,
                    DATA_SITE,
                    ROW_SELECTED_SEGMENT,
                    row_mark(index),
                )?;
            }
            if row.occupied() && self.selected == 0 {
                draw_frame(
                    scene,
                    host,
                    DATA_SITE,
                    DELETE_STRIP_SEGMENT,
                    delete_strip(index),
                )?;
            }
            let site = if absolute == AUTOSAVE_ROW {
                0x424b9a
            } else {
                0x424ba2
            };
            draw_text(
                scene,
                host,
                site,
                &row.label,
                Rect {
                    x: ROW_LABEL_X,
                    y: y - ROW_LABEL_TOP,
                    width: 400,
                    height: 40,
                },
                ROW_LABEL_SIZE_PX,
            )?;
            if row.occupied() {
                draw_text(
                    scene,
                    host,
                    0x424e81,
                    &row.day_text,
                    Rect {
                        x: ROW_LABEL_X,
                        y: y - DAY_LABEL_TOP,
                        width: 400,
                        height: 40,
                    },
                    ROW_LABEL_SIZE_PX,
                )?;
            } else {
                draw_text(
                    scene,
                    host,
                    0x425545,
                    NO_DATA,
                    Rect {
                        x: NO_DATA_X,
                        y: y - NO_DATA_TOP,
                        width: 400,
                        height: 40,
                    },
                    NO_DATA_SIZE_PX,
                )?;
            }
            if row.occupied() {
                draw_frame(
                    scene,
                    host,
                    WARD_SITE,
                    ROW_ICON_SEGMENT,
                    row_icon(index, ROW_ICON),
                )?;
                draw_frame(
                    scene,
                    host,
                    WARD_SITE,
                    ROW_ICON_ALT_SEGMENT,
                    row_icon(index, ROW_ICON_ALT),
                )?;
            }
        }

        if self.selected != 0 {
            let row_index = self.selected as usize - 1;
            let y = row_y(row_index.saturating_sub(self.top as usize));
            for index in 0..3 {
                if self.actions[index] == 0 {
                    continue;
                }
                let segment = if self.action_hover as usize == index + 1 {
                    ACTION_HOVER_SEGMENT
                } else {
                    ACTION_SEGMENT
                };
                draw_frame(scene, host, ITEM_SITE, segment, action_button(index))?;
            }
            for index in 0..3 {
                let action = self.actions[index];
                if action == 0 {
                    continue;
                }
                let centre = ACTION_X + ACTION_STEP * index as i32;
                draw_label(
                    scene,
                    host,
                    table,
                    0x425708,
                    action,
                    Rect {
                        x: centre - ACTION_HALF,
                        y: ACTION_LABEL_Y,
                        width: (ACTION_HALF * 2) as u32,
                        height: 40,
                    },
                    ACTION_LABEL_SIZE_PX,
                )?;
            }
            if self.dialog != DataDialog::None {
                for index in 0..2 {
                    draw_frame(
                        scene,
                        host,
                        DATA_SITE,
                        CONFIRM_SEGMENT,
                        confirm_button(index, y),
                    )?;
                    if self.confirm_hover as usize == index + 1 {
                        draw_frame(
                            scene,
                            host,
                            DATA_SITE,
                            CONFIRM_HOVER_SEGMENT,
                            confirm_button(index, y),
                        )?;
                    }
                    draw_frame(
                        scene,
                        host,
                        DATA_SITE,
                        CONFIRM_FRAME_SEGMENT,
                        confirm_frame(index, y),
                    )?;
                }
                draw_label(
                    scene,
                    host,
                    table,
                    0x4247d8,
                    prompt_label(self.dialog),
                    Rect {
                        x: PROMPT_X,
                        y: y - NO_DATA_TOP,
                        width: 400,
                        height: 40,
                    },
                    PROMPT_SIZE_PX,
                )?;
                for index in 0..2 {
                    let centre = CONFIRM_X + CONFIRM_STEP * index as i32;
                    draw_label(
                        scene,
                        host,
                        table,
                        0x424b1b,
                        8 + index as u32,
                        Rect {
                            x: centre - CONFIRM_LABEL_HALF,
                            y: y - CONFIRM_HALF_HEIGHT,
                            width: (CONFIRM_LABEL_HALF * 2) as u32,
                            height: 40,
                        },
                        CONFIRM_LABEL_SIZE_PX,
                    )?;
                }
            }
        }
        draw_frame(scene, host, DATA_SITE, SCROLLBAR_SEGMENT, SCROLLBAR_BOX)?;
        draw_frame(scene, host, DATA_SITE, ARROW_UP_SEGMENT, scroll_arrow(0))?;
        draw_frame(scene, host, DATA_SITE, ARROW_DOWN_SEGMENT, scroll_arrow(1))?;
        draw_frame(scene, host, DATA_SITE, THUMB_SEGMENT, scroll_thumb(self.top))?;
        let close = if self.close_hover {
            CLOSE_HOVER_SEGMENT
        } else {
            CLOSE_SEGMENT
        };
        draw_frame(scene, host, ITEM_SITE, close, CLOSE_BOX)?;
        Ok(())
    }

    /// The outcome a confirmed dialog hands out, before the state is cleared.
    fn confirm(&mut self) -> Result<Option<DataOutcome>> {
        let index = self.selected as usize - 1;
        let row = self.list.row(index)?;
        let outcome = match self.dialog {
            DataDialog::SaveEmpty | DataDialog::SaveOverwrite => DataOutcome::Save(row.slot),
            DataDialog::Load => DataOutcome::Load(row.slot),
            DataDialog::Delete => DataOutcome::Delete(row.slot),
            DataDialog::None => return Ok(None),
        };
        Ok(Some(outcome))
    }

    /// The native clear at `0x424018`: dialog, hover words and selection; the
    /// row action values stay until the next row press, exactly as the native
    /// body leaves them.
    fn clear_selection(&mut self) {
        self.dialog = DataDialog::None;
        self.confirm_hover = 0;
        self.action_hover = 0;
        self.selected = 0;
    }

}

/// The centre of one visible row (`193 + 80i`).
pub const fn row_y(index: usize) -> i32 {
    ROW_Y + ROW_STEP * index as i32
}

/// One row's separator band (`row + 38`, `207..1073`, four pixels tall).
pub const fn row_separator(index: usize) -> Rect {
    Rect {
        x: ROW_SEPARATOR_LEFT,
        y: row_y(index) + ROW_SEPARATOR_OFFSET,
        width: (ROW_SEPARATOR_RIGHT - ROW_SEPARATOR_LEFT) as u32,
        height: ROW_SEPARATOR_HEIGHT,
    }
}

/// One row's hover band: the full click rectangle.
pub const fn row_hover(index: usize) -> Rect {
    Rect {
        x: ROW_LEFT,
        y: row_y(index) - ROW_HALF,
        width: (ROW_RIGHT - ROW_LEFT) as u32,
        height: (ROW_HALF * 2) as u32,
    }
}

/// One row's selected marker.
pub const fn row_mark(index: usize) -> Rect {
    Rect {
        x: ROW_MARK.x,
        y: row_y(index) + ROW_MARK.y,
        width: ROW_MARK.width,
        height: ROW_MARK.height,
    }
}

/// One occupied row's delete strip.
pub const fn delete_strip(index: usize) -> Rect {
    Rect {
        x: DELETE_LEFT,
        y: row_y(index) - DELETE_STRIP_HALF,
        width: (DELETE_RIGHT - DELETE_LEFT) as u32,
        height: (DELETE_STRIP_HALF * 2) as u32,
    }
}

/// One row icon at `template`'s x, centred on the row.
pub const fn row_icon(index: usize, template: Rect) -> Rect {
    Rect {
        x: template.x,
        y: row_y(index) + template.y,
        width: template.width,
        height: template.height,
    }
}

/// One action button's box.
pub const fn action_button(index: usize) -> Rect {
    Rect {
        x: ACTION_X + ACTION_STEP * index as i32 - ACTION_HALF,
        y: ACTION_TOP,
        width: (ACTION_HALF * 2) as u32,
        height: (ACTION_BOTTOM - ACTION_TOP) as u32,
    }
}

/// One confirmation button's box, centred on `row`.
pub const fn confirm_button(index: usize, row: i32) -> Rect {
    Rect {
        x: CONFIRM_X + CONFIRM_STEP * index as i32 - CONFIRM_HALF,
        y: row - CONFIRM_HALF_HEIGHT,
        width: (CONFIRM_HALF * 2) as u32,
        height: (CONFIRM_HALF_HEIGHT * 2) as u32,
    }
}

/// The frame layer the body draws over every confirmation button.
pub const fn confirm_frame(index: usize, row: i32) -> Rect {
    Rect {
        x: CONFIRM_X + CONFIRM_STEP * index as i32 - CONFIRM_FRAME_HALF,
        y: row - CONFIRM_FRAME_HALF_HEIGHT,
        width: (CONFIRM_FRAME_HALF * 2) as u32,
        height: (CONFIRM_FRAME_HALF_HEIGHT * 2) as u32,
    }
}

/// One scroll arrow's box; `0` is the up arrow, `1` the down one.
pub const fn scroll_arrow(index: usize) -> Rect {
    Rect {
        x: ARROW_LEFT,
        y: ARROW_Y + ARROW_STEP * index as i32 - ARROW_HALF,
        width: (ARROW_RIGHT - ARROW_LEFT) as u32,
        height: (ARROW_HALF * 2) as u32,
    }
}

/// The scrollbar thumb at `top`.
pub const fn scroll_thumb(top: u32) -> Rect {
    Rect {
        x: THUMB_LEFT,
        y: THUMB_BASE + THUMB_STEP * top as i32 - THUMB_HALF,
        width: THUMB_WIDTH,
        height: (THUMB_HALF * 2) as u32,
    }
}

/// The top row a scrollbar click at `y` maps to: `(y - 132) / (448/17)`,
/// truncated and clamped to `0..=16` (`0x423bb3`–`0x423be1`).
pub fn scroll_top_for(y: i32) -> u32 {
    let raw = ((y - SCROLLBAR_BOX.y) as f32 / SCROLL_STEP).trunc();
    if raw < 0.0 {
        return 0;
    }
    if raw > TOP_MAX as f32 {
        return TOP_MAX;
    }
    raw as u32
}

/// Whether `y` is on the scrollbar thumb at `top` (`276 + 10 * top +/- 138`,
/// `0x423be3`–`0x423c17`).
pub fn thumb_hit(top: u32, y: i32) -> bool {
    let centre = THUMB_BASE + THUMB_STEP * top as i32;
    in_band(y, centre - THUMB_HALF, centre + THUMB_HALF)
}

/// Inclusive band test: the native hit loops compare with `comiss`/`jb` only,
/// so both edges are inside.
pub const fn in_band(value: i32, low: i32, high: i32) -> bool {
    value >= low && value <= high
}

/// Queue one segment of a loaded container at `dest`.
fn draw_frame(
    scene: &mut Scene,
    host: &mut dyn HostServices,
    site: u32,
    segment: usize,
    dest: Rect,
) -> Result<()> {
    scene.draw(
        host,
        &NativeDraw::Frame {
            site,
            segment,
            dest,
            tint: TINT,
        },
    )
}

fn draw_text(
    scene: &mut Scene,
    host: &mut dyn HostServices,
    site: u32,
    text: &str,
    bounds: Rect,
    size_px: u16,
) -> Result<()> {
    let color = if scene.has_site(ITEM_SITE) {
        Color([238, 242, 246, 255])
    } else {
        DATA_TEXT_COLOR
    };
    scene.draw(
        host,
        &NativeDraw::DataText {
            site,
            text,
            style: &TextStyle {
                bounds,
                size_px,
                color,
            },
        },
    )
}

/// Draw one label-table entry: the pool segment is resolved by id and never
/// embedded.
fn draw_label(
    scene: &mut Scene,
    host: &mut dyn HostServices,
    table: &TextTable,
    site: u32,
    label: u32,
    bounds: Rect,
    size_px: u16,
) -> Result<()> {
    draw_segment_text(scene, host, table, site, label_id(label)?, bounds, size_px)
}

/// Draw one pool segment resolved by id.
fn draw_segment_text(
    scene: &mut Scene,
    host: &mut dyn HostServices,
    table: &TextTable,
    site: u32,
    id: u32,
    bounds: Rect,
    size_px: u16,
) -> Result<()> {
    let segment = table
        .get(id)
        .with_context(|| format!("DATA text segment {id:#010x} is not in the rebuilt pool"))?;
    draw_text(scene, host, site, segment.text(), bounds, size_px)
}
