// SPDX-License-Identifier: MPL-2.0
//! The draw-side object graph and the per-frame `DrawList`.
//!
//! The title path reaches the screen through `root.getGraphicsManager()`
//! (`0x4265C0`), `root.queryTextUI` (`0x427320`) and `root.queryUI` (`0x4272D0`):
//! the scripts draw into a `GraphicsManager`, optionally redirect it into a
//! cache graphics object, and the native renderer presents whatever the frame
//! left behind. The port models the same objects as Boa objects whose native
//! methods write a **per-frame draw list** rather than calling the host per
//! draw; [`DrawState::commit`] then sends one `PutVisual`/`RemoveVisual` diff
//! through `host.submit`.
//!
//! What each call means here is the part of its native contract that is read:
//!
//! * text methods (`drawText`, `drawCharText`, `drawTextRange`) become
//!   [`Visual::Text`] with the target range as bounds and the font/layout from
//!   the caller; the commit resolves each font name against the host font
//!   library (`resolve_text_face`), substituting the host `default` face
//!   after a logged replacement when the name has no published alias;
//! * `createCacheGraphics` returns an op-list cache: drawing into it records
//!   the same operations, a cache `draw` replays them translated, and a cache
//!   `drawStretchParts` over a single picture record becomes one stretched
//!   [`Visual::Sprite`];
//! * `fill`/`fillRange` have no `Visual` variant of their own: the adapter
//!   uploads one self-owned 1×1 white PNG through
//!   `HostServices::upload_encoded_image` on the first fill of the session,
//!   keeps the returned asset path, and every call becomes a [`Visual::Sprite`]
//!   over the target rect whose `tint` is the call's colour — the shared tint
//!   multiply of an opaque white texel is the solid range, so the fill is a
//!   composition of shared capabilities and not a second renderer;
//! * `drawParts`, `setColor` and the other pixel effects of a cache belong to
//!   the unread pixel semantics (`docs/native-api/srpgstudio.md`), so they
//!   fail by name too.
//!
//! The objects are built per call and reach the shared state through a
//! thread-local lend, because a Boa native closure cannot capture an `Rc`. The
//! lend is exclusive and `!Send` exactly like the script host's host lend.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;
use std::sync::Arc;

#[path = "picture.rs"]
pub mod picture;

use anyhow::{Context as _, Result, anyhow, bail, ensure};
use boa_engine::{Context, JsError, JsNativeError, JsResult, JsString, JsValue, NativeFunction};
use boa_engine::object::FunctionObjectBuilder;
use boa_engine::object::JsObject;
use crysirror_core::{
    path::{Mount, VfsPath},
    service::{HostServices, SIMPLE_TEXT_LAYOUT, UNWRAPPED_TEXT_LAYOUT},
    state::{ClientId, Color, Command, Rect, Sprite, TextRun, Visual, VisualNode},
};

/// One drawing operation of the current frame.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Op {
    Text(TextRun),
    Sprite(Sprite),
    Fill(Fill),
    /// One source-clipped sheet cell (`0x4068B0`): the sheet is uploaded once
    /// per `(sheet, source)` pair by [`DrawState::commit`] and the placement is
    /// one sprite over the cell's screen rect.
    Chip {
        /// The sheet family's base id (`runtime.rts` pool record id; see
        /// [`ChipSheet::id`]).
        sheet: u32,
        /// The source cell inside the sheet, in pixels.
        source: Rect,
        /// The destination cell on screen, in pixels.
        bounds: Rect,
    },
    /// One unit char-chip cell (`0x404190` → `0x405FA0`): the unit's class
    /// selects a [`UnitChipSheet`], the unit-type colour index selects one of
    /// its frame divisions, and the 3×5 grid selects the cell.
    UnitChip {
        /// The unit chip sheet's id (the class record's `+0x14` low half).
        sheet: u32,
        /// The frame division (unit-type colour index `0..=3`).
        frame: usize,
        /// The source cell inside the frame, in pixels.
        source: Rect,
        /// The destination rect on screen (the 64-pixel chip centred on the
        /// 32-pixel map cell), in pixels.
        bounds: Rect,
    },
    /// One resolved picture placement (`draw`, `drawStretch`, `drawParts`,
    /// `drawStretchParts`): the encoded picture is uploaded once per
    /// `(source key, source rect)` and every placement is one sprite.
    Picture {
        /// The decoded picture the placement draws from.
        picture: Arc<picture::ResolvedPicture>,
        /// The source rect inside the picture, in pixels; `None` is the whole
        /// picture.
        source: Option<Rect>,
        /// The destination rect on screen, in pixels.
        bounds: Rect,
        /// `setAlpha` value, 0..=255.
        alpha: u8,
    },
}

/// One solid range: the call's target rect and colour.
///
/// Both `fill(x)` and `fillRange(x, y, width, height, color, alpha)` reduce to
/// one of these; [`DrawState::commit`] turns it into a sprite over the fill
/// asset.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Fill {
    bounds: Rect,
    color: Color,
}

impl Op {
    /// `(kind, name)` the stable object id is derived from.
    ///
    /// A fill's name is its rect, not its colour: a fade step over the same
    /// rect keeps its id and updates the node, while two fills at the same rect
    /// in one frame are told apart by the occurrence counter.
    fn named(&self) -> (&'static str, String) {
        match self {
            Op::Text(run) => ("text", run.text.clone()),
            Op::Sprite(sprite) => ("sprite", sprite.asset.relative().to_string()),
            Op::Fill(fill) => (
                "fill",
                format!(
                    "{},{},{},{}",
                    fill.bounds.x, fill.bounds.y, fill.bounds.width, fill.bounds.height
                ),
            ),
            Op::Chip {
                sheet,
                source,
                bounds,
            } => (
                "chip",
                format!(
                    "{sheet}:{},{},{},{}:{},{},{},{}",
                    source.x, source.y, source.width, source.height,
                    bounds.x, bounds.y, bounds.width, bounds.height
                ),
            ),
            Op::UnitChip {
                sheet,
                frame,
                source,
                bounds,
            } => (
                "unit-chip",
                format!(
                    "{sheet}:{frame}:{},{},{},{}:{},{},{},{}",
                    source.x, source.y, source.width, source.height,
                    bounds.x, bounds.y, bounds.width, bounds.height
                ),
            ),
            Op::Picture {
                picture,
                source,
                bounds,
                alpha,
            } => (
                "picture",
                format!(
                    "{}:{},{},{},{}:{},{},{},{}:{}",
                    picture.source_key,
                    source.map_or(0, |rect| rect.x),
                    source.map_or(0, |rect| rect.y),
                    source.map_or(0, |rect| rect.width),
                    source.map_or(0, |rect| rect.height),
                    bounds.x,
                    bounds.y,
                    bounds.width,
                    bounds.height,
                    alpha
                ),
            ),
        }
    }
}

/// One cache graphics object: width/height and the operations drawn into it.
#[derive(Debug)]
struct Cache {
    width: i32,
    height: i32,
    ops: Vec<Op>,
}

/// The frame's draw list and the last committed visual set.
#[derive(Debug)]
pub struct DrawState {
    /// The game area `fill(color)` covers; the value `Config::screen` declares
    /// and `root.getGameAreaWidth/Height` answer with.
    screen: [u32; 2],
    /// Screen operations of the frame being built.
    ops: Vec<Op>,
    /// Render-target stack: empty is the screen, the top cache id receives the
    /// next operation (`setRenderCache` / `resetRenderCache`).
    target: Vec<u32>,
    caches: BTreeMap<u32, Cache>,
    next_cache: u32,
    /// Visuals of the last committed frame, keyed by the stable object id.
    committed: BTreeMap<u32, VisualNode>,
    /// Frames committed with at least one command.
    commits: u64,
    /// The uploaded fill asset, once the first fill committed.
    fill_asset: Option<VfsPath>,
    /// The map chip sheets the session's `[+0x490]` list 0 answers
    /// (`runtime.rts` pool set A slot 0; see [`crate::map_chip`]). `None` until
    /// a caller installs them; `Some(empty)` is the native constructor-empty
    /// list state.
    chip_sheets: Option<Vec<ChipSheet>>,
    /// The map chip size (`session+0xF08`/`+0xF0C`, the project record's
    /// `+0x708`/`+0x70C`); zero until the adapter installs a size.
    map_chip_size: [u32; 2],
    /// Uploaded cell crops, keyed by `(sheet id, source rect)`.
    chip_assets: BTreeMap<(u32, [i32; 4]), VfsPath>,
    /// Upload slots handed to the host, from [`CHIP_IMAGE_BASE`] up.
    next_chip_image: u32,
    /// The unit char-chip sheets the unit chip set answers (the project's
    /// original char-chip block; see [`crate::unit_chip`]). `None` until a
    /// caller installs them; `Some(empty)` is the native constructor-empty
    /// list state.
    unit_chip_sheets: Option<Vec<UnitChipSheet>>,
    /// Uploaded unit chip crops, keyed by `(sheet id, frame, source rect)`.
    unit_chip_assets: BTreeMap<(u32, usize, [i32; 4]), VfsPath>,
    /// Upload slots handed to the host, from [`UNIT_CHIP_IMAGE_BASE`] up.
    next_unit_chip_image: u32,
    /// Uploaded pictures and crops, keyed by `(source key, source rect)`.
    picture_assets: BTreeMap<(String, [i32; 4]), VfsPath>,
    /// Upload slots handed to the host, from [`PICTURE_IMAGE_BASE`] up.
    next_picture_image: u32,
}

/// One decoded map chip sheet, straight from the pool division the native
/// draws from (`0x48E660` list 0 of the `+0x490` block).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChipSheet {
    /// The sheet family's base chip id: the record's own id word (the word at
    /// the end of the record name, `0x47E947`). It is the largest id the map
    /// cells reference for this sheet, not the record ordinal: the retail set
    /// carries `0`, `30`, `60`, `100`, `101`, `102`, `103`.
    pub id: u32,
    /// The record name (the map-chip sheet's own name in the pool).
    pub name: String,
    /// Decoded width in pixels.
    pub width: u32,
    /// Decoded height in pixels.
    pub height: u32,
    /// Straight RGBA pixels, row-major.
    pub rgba: Vec<u8>,
}

/// First upload slot for a chip cell crop; the fill slot is a separate one.
pub const CHIP_IMAGE_BASE: u32 = 0x5346_4C01;

/// First upload slot for a unit chip cell crop; distinct from the map chip
/// slots so the two sheet families never share a namespace.
pub const UNIT_CHIP_IMAGE_BASE: u32 = 0x5346_4C02;

/// First upload slot for a resolved picture (or one of its source crops).
pub const PICTURE_IMAGE_BASE: u32 = 0x5346_4C03;

/// One decoded unit char-chip sheet, straight from the project's original
/// char-chip block (see [`crate::unit_chip`]).
///
/// A sheet is a whole 3×5 grid of `64`-pixel char-chip cells per frame; the
/// four frame divisions are the unit-type colour variants the native frame
/// list answers (`0x48E660`'s `+0x18` slot). The divisions stay encoded: only
/// the frame a drawn unit selects is decoded, at its first upload.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnitChipSheet {
    /// The sheet id: the class record's `+0x14` low half.
    pub id: u32,
    /// The record name in the data section (the project's art name).
    pub name: String,
    /// Decoded width of every frame division, in pixels.
    pub width: u32,
    /// Decoded height of every frame division, in pixels.
    pub height: u32,
    /// PNG frame divisions in stored order; a zero-length division is `None`
    /// (the native frame list has no picture there).
    pub frames: Vec<Option<Vec<u8>>>,
}

/// One planned unit chip placement: the sheet frame cell and its screen rect.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnitChipPlacement {
    /// The sheet id (`UnitChipSheet::id`).
    pub sheet: u32,
    /// The frame division index (`0..=3`).
    pub frame: usize,
    /// The source cell inside the frame, in pixels.
    pub source: Rect,
    /// The destination rect on screen, in pixels.
    pub bounds: Rect,
}

/// One planned chip placement: the sheet cell and its screen rect.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChipPlacement {
    /// The sheet id (`ChipSheet::id`).
    pub sheet: u32,
    /// The source cell inside the sheet, in pixels.
    pub source: Rect,
    /// The destination cell on screen, in pixels.
    pub bounds: Rect,
}

/// What one `drawMapSet` pass planned, with the measured skip counts.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MapChipPlan {
    /// The placements, in the native order: pass 0 (`+0x220`) row-major first,
    /// then pass 1 (`+0x224`) row-major.
    pub placements: Vec<ChipPlacement>,
    /// Cells whose chip id has no installed sheet (set 0 is the map chip
    /// sheet list; selectors `0`/`1` search the unit chip block, which this
    /// port does not install yet, and an empty sheet list maps no family).
    pub missing_sheets: Vec<u16>,
    /// Cells whose source cell lies outside its sheet (the native reads the
    /// picture unchecked; the port skips rather than fabricating pixels).
    pub out_of_sheet: usize,
    /// Cells whose selector is `6..=15` (the native leaves the set word on the
    /// uninitialised stack byte at `0x48EDFF`; undefined there).
    pub undefined_selectors: usize,
    /// Cells the `+0x224` pass skipped because the selector's low bit is set
    /// (`0x4064F9`/`0x40677E`).
    pub second_pass_skipped: usize,
}

/// Visual styling for UI windows, message boxes, and menu frames.
///
/// When the loaded project carries a UI/text-UI record (`ProjectUi`), text
/// colours and skin preferences derive from it; synthetic projects without
/// decoded skin assets still render a clear layered nine-slice frame via the
/// shared `Op::Fill` sprite path instead of bare text on a black background.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WindowSkinStyle {
    pub bg_color: Color,
    pub outer_border_color: Color,
    pub inner_border_color: Color,
    pub corner_color: Color,
    pub text_color: Color,
    pub font_name: String,
    pub font_size: u16,
    pub skin_key: Option<String>,
}

impl Default for WindowSkinStyle {
    fn default() -> Self {
        Self {
            bg_color: Color([18, 28, 56, 228]),
            outer_border_color: Color([224, 232, 248, 255]),
            inner_border_color: Color([92, 118, 178, 255]),
            corner_color: Color([244, 212, 128, 255]),
            text_color: Color([255, 255, 255, 255]),
            font_name: "srpg-default".to_string(),
            font_size: 16,
            skin_key: None,
        }
    }
}

impl WindowSkinStyle {
    /// Build a window skin style derived from decoded project UI/text-UI tables
    /// when present, falling back to high-contrast default window colours.
    pub fn from_project_ui(ui: Option<&crate::project::ProjectUi>, text_key: &str) -> Self {
        let mut style = Self::default();
        if let Some(ui) = ui {
            if let Some(record) = ui
                .text_ui_record(text_key)
                .or_else(|| ui.text_ui_record("default"))
                .or_else(|| ui.text_ui.iter().find(|r| !r.key.is_empty()))
            {
                let rgb = record.color_rgb();
                style.text_color = Color([
                    ((rgb >> 16) & 0xFF) as u8,
                    ((rgb >> 8) & 0xFF) as u8,
                    (rgb & 0xFF) as u8,
                    255,
                ]);
            }
            if let Some(win) = ui
                .ui_record("message_window")
                .or_else(|| ui.ui_record("text_window"))
                .or_else(|| ui.ui_record("menu_window"))
            {
                style.skin_key = Some(win.key.clone());
            }
        }
        style
    }
}

impl DrawState {
    /// A draw state for a game area of `screen` pixels.
    pub fn new(screen: [u32; 2]) -> Self {
        Self {
            screen,
            ops: Vec::new(),
            target: Vec::new(),
            caches: BTreeMap::new(),
            next_cache: 0,
            committed: BTreeMap::new(),
            commits: 0,
            fill_asset: None,
            chip_sheets: None,
            map_chip_size: [0, 0],
            chip_assets: BTreeMap::new(),
            next_chip_image: 0,
            unit_chip_sheets: None,
            unit_chip_assets: BTreeMap::new(),
            next_unit_chip_image: 0,
            picture_assets: BTreeMap::new(),
            next_picture_image: 0,
        }
    }

    /// Game-area dimensions `[width, height]` in pixels.
    pub fn screen(&self) -> [u32; 2] {
        self.screen
    }

    /// Install the map chip sheets the pool carries (`runtime.rts` set A slot
    /// 0). One install per session; a second install replaces the set.
    /// `None` records that the sheets are not decoded at all, which a draw
    /// then refuses by name; `Some(empty)` is the native constructor-empty
    /// list state.
    pub fn install_chip_sheets(&mut self, sheets: Option<Vec<ChipSheet>>) {
        self.chip_sheets = sheets;
        self.chip_assets.clear();
    }

    /// Set the map chip size the session's `+0xF08`/`+0xF0C` hold.
    pub fn set_map_chip_size(&mut self, size: [u32; 2]) {
        self.map_chip_size = size;
    }

    /// Install the unit char-chip sheets the project's original block carries
    /// (`[0x503270]+0x490` list 1; see [`crate::unit_chip`]). One install per
    /// session; a second install replaces the set. `None` records that the
    /// sheets are not decoded at all, which a draw then refuses by name;
    /// `Some(empty)` is the native constructor-empty list state.
    pub fn install_unit_chip_sheets(&mut self, sheets: Option<Vec<UnitChipSheet>>) {
        self.unit_chip_sheets = sheets;
        self.unit_chip_assets.clear();
    }

    /// Whether the unit char-chip sheets were decoded.
    pub fn unit_chip_sheets_installed(&self) -> bool {
        self.unit_chip_sheets.is_some()
    }

    /// The installed unit chip sheets, in data-section order.
    pub fn unit_chip_sheets(&self) -> Option<&[UnitChipSheet]> {
        self.unit_chip_sheets.as_deref()
    }

    /// Whether the map chip sheets were decoded.
    pub fn chip_sheets_installed(&self) -> bool {
        self.chip_sheets.is_some()
    }

    /// The installed sheets, in pool order.
    pub fn chip_sheets(&self) -> Option<&[ChipSheet]> {
        self.chip_sheets.as_deref()
    }

    /// The sheet a chip id selects: the sheet whose base id is the largest one
    /// not above the chip.
    ///
    /// The measured cell words of all 169 retail map records carry only the
    /// bases `0`/`30`/`60`/`100`/`103` and the sub-family `0..=16`, and the
    /// found node's picture is sliced at the cell word's own column/row
    /// (`0x4068B0`), so the id names a sheet family and the low half names the
    /// cell inside it. The native's equality search (`0x48E660` compares
    /// `[node+8]`) runs over a per-chip list whose source this port has not
    /// decoded; the family-base rule is the port's declared mapping until that
    /// list is read.
    pub fn chip_sheet_for(&self, chip: u16) -> Option<&ChipSheet> {
        let sheets = self.chip_sheets.as_deref()?;
        let chip = u32::from(chip);
        sheets
            .iter()
            .filter(|sheet| sheet.id <= chip)
            .max_by_key(|sheet| sheet.id)
    }

    /// Start a frame: the previous frame's operations are not inherited.
    pub fn begin_frame(&mut self) {
        self.ops.clear();
        self.target.clear();
    }

    /// Committed frames so far.
    pub fn commits(&self) -> u64 {
        self.commits
    }

    /// The visuals the last commit left on screen.
    pub fn visuals(&self) -> &BTreeMap<u32, VisualNode> {
        &self.committed
    }

    /// Plan the visible map chips of one installed record the way the native
    /// draws them (`0x4062D0`).
    ///
    /// The visibility window is the first `screen / chip_size` columns and
    /// rows; the port does not model the scroll origin yet, so the window
    /// starts at cell `(0, 0)` (the native's `session+0x258`/`+0x25C` are
    /// zero on the battle-setup entry). Each cell word decodes as the blitter
    /// reads it: chip id `bits 16..28`, selector `bits 28..32`, source cell
    /// column in the low byte and row in the next byte. Selector `2`/`3`
    /// routes to the map chip set (`+0x490`), `0`/`1` to the unit chip set
    /// (`+0x4D0`, not installed here), `4`/`5` draw nothing and `6..=15` are
    /// the native's undefined stack byte. The cell's source rect is
    /// `(column * chip_width, row * chip_height, chip_width, chip_height)`
    /// (`0x4068B0`); a rect outside its sheet is counted and skipped because
    /// the native picture draw reads unchecked.
    pub fn plan_map_chips(&self, record: &crate::map_list::MapRecord) -> MapChipPlan {
        let mut plan = MapChipPlan::default();
        let [cell_w, cell_h] = self.map_chip_size;
        if cell_w == 0 || cell_h == 0 || record.cells.is_empty() {
            return plan;
        }
        let columns = (self.screen[0] / cell_w).min(record.width);
        let rows = (self.screen[1] / cell_h).min(record.height);
        for second in [false, true] {
            let cells = if second {
                &record.cells_second
            } else {
                &record.cells
            };
            for y in 0..rows {
                for x in 0..columns {
                    let index = match usize::try_from(y * record.width + x) {
                        Ok(index) => index,
                        Err(_) => continue,
                    };
                    let Some(word) = cells.get(index).copied() else {
                        continue;
                    };
                    let chip = ((word >> 16) & 0x0FFF) as u16;
                    let selector = ((word >> 28) & 0xF) as u8;
                    let (set, skip_second) = match selector {
                        0 => (Some(1u8), false),
                        1 => (Some(1), true),
                        2 => (Some(0), false),
                        3 => (Some(0), true),
                        4 | 5 => (None, false),
                        _ => {
                            plan.undefined_selectors += 1;
                            continue;
                        }
                    };
                    if second {
                        if skip_second {
                            plan.second_pass_skipped += 1;
                            continue;
                        }
                    }
                    if set != Some(0) {
                        // Selectors 0/1 search the `+0x4D0` unit chip block,
                        // which this port does not install; 4/5 draw nothing.
                        if set.is_some() {
                            if !plan.missing_sheets.contains(&chip) {
                                plan.missing_sheets.push(chip);
                            }
                        }
                        continue;
                    }
                    let Some(sheet) = self.chip_sheet_for(chip) else {
                        if !plan.missing_sheets.contains(&chip) {
                            plan.missing_sheets.push(chip);
                        }
                        continue;
                    };
                    let source = Rect {
                        x: i32::from((word & 0xFF) as u8) * cell_w as i32,
                        y: i32::from(((word >> 8) & 0xFF) as u8) * cell_h as i32,
                        width: cell_w,
                        height: cell_h,
                    };
                    if source.x < 0
                        || source.y < 0
                        || u64::from(source.x as u32) + u64::from(cell_w) > u64::from(sheet.width)
                        || u64::from(source.y as u32) + u64::from(cell_h) > u64::from(sheet.height)
                    {
                        plan.out_of_sheet += 1;
                        continue;
                    }
                    plan.placements.push(ChipPlacement {
                        sheet: sheet.id,
                        source,
                        bounds: Rect {
                            x: x as i32 * cell_w as i32,
                            y: y as i32 * cell_h as i32,
                            width: cell_w,
                            height: cell_h,
                        },
                    });
                }
            }
        }
        plan
    }

    /// Plan and push one `drawMapSet` pass set onto the frame.
    ///
    /// Refuses by name when the session has no chip size or no decoded sheet
    /// set: the native list state is not the empty state until the sheets are
    /// installed, and a silent empty map would hide the undecoded block.
    pub fn draw_map_chips(
        &mut self,
        record: &crate::map_list::MapRecord,
    ) -> Result<MapChipPlan> {
        if self.map_chip_size == [0, 0] {
            bail!(
                "srpgstudio draw: the map chip size (session+0xF08/+0xF0C, project \
                 +0x708/+0x70C) is not installed"
            );
        }
        if !self.chip_sheets_installed() {
            bail!(
                "srpgstudio draw: the map chip sheet set ([0x503270]+0x490 list 0) is not \
                 decoded"
            );
        }
        let plan = self.plan_map_chips(record);
        for placement in &plan.placements {
            self.ops.push(Op::Chip {
                sheet: placement.sheet,
                source: placement.source,
                bounds: placement.bounds,
            });
        }
        Ok(plan)
    }

    /// Push the cell-boundary grid `0x43DDD0` draws: one line per visible
    /// column and row, tinted with the call's colour/alpha.
    ///
    /// The native line slot draws `0x43DEF3`/`0x43DF4D`; a shared-draw frame
    /// has no line primitive, so each boundary is one `fillRange`-shaped solid
    /// range one pixel wide. The origin is the native battle-setup scroll
    /// (`session+0x258`/`+0x25C`, zero on this entry) and the extent is the
    /// visible map, `min(screen / cell, record size)`. A missing cell size is
    /// named, not silently skipped.
    pub fn draw_map_grid(
        &mut self,
        record: &crate::map_list::MapRecord,
        color: Color,
    ) -> Result<usize> {
        let [cell_w, cell_h] = self.map_chip_size;
        if cell_w == 0 || cell_h == 0 {
            bail!(
                "srpgstudio draw: the map cell size (session+0xF08/+0xF0C, project \
                 +0x708/+0x70C) is not installed, so drawMapGrid has no cell boundary"
            );
        }
        let columns = (self.screen[0] / cell_w).min(record.width);
        let rows = (self.screen[1] / cell_h).min(record.height);
        let width = columns * cell_w;
        let height = rows * cell_h;
        let mut lines = 0;
        for column in 0..=columns {
            let x = (column * cell_w) as i32;
            self.ops.push(Op::Fill(Fill {
                bounds: Rect {
                    x,
                    y: 0,
                    width: 1,
                    height,
                },
                color: color.clone(),
            }));
            lines += 1;
        }
        for row in 0..=rows {
            let y = (row * cell_h) as i32;
            self.ops.push(Op::Fill(Fill {
                bounds: Rect {
                    x: 0,
                    y,
                    width,
                    height: 1,
                },
                color: color.clone(),
            }));
            lines += 1;
        }
        Ok(lines)
    }

    /// Plan and push the unit chips of the installed map record the way
    /// `0x404190` draws them, resolving each unit's class through `graphics`.
    ///
    /// `graphics(class_id)` is the decoded class record's `+0x10`/`+0x14`
    /// pair (the native reads it from the class node it found through
    /// `0x42C4C0`; a miss falls back to the list's head node). The pair packs
    /// the 3×5 cell block in the first word (`low byte` column, next byte row)
    /// and `(set << 16) | id` in the second word. Set `0` is the project's
    /// original char-chip block this port decodes; set `1`
    /// (`[0x503270]+0x4D0`) has no loader in this image and fails by name.
    ///
    /// The 64-pixel chip is centred on the 32-pixel map cell the way
    /// `0x405FA0` does: `x - (cell - 32) / 2`, with the unit's slide and the
    /// scroll origin both zero (the port models neither). Row `4` is the
    /// constructor's `DirectionType.NULL` cell (`0x474E0C`) and column `0` is
    /// the `UnitCounter`'s first animation phase; both are named in
    /// `unit chip`.
    ///
    /// Every layout this port cannot slice — an undecoded sheet set, a class
    /// list that is not loaded, a class id with no sheet, set `1`, a division
    /// that is not a whole 3×5 grid, an empty frame or a cell outside the
    /// frame — fails by name instead of drawing a blank unit layer.
    pub fn draw_unit_chips(
        &mut self,
        record: &crate::map_list::MapRecord,
        graphics: impl Fn(u32) -> Option<(u32, u32)>,
    ) -> Result<Vec<UnitChipPlacement>> {
        let [cell_w, cell_h] = self.map_chip_size;
        if cell_w == 0 || cell_h == 0 {
            bail!(
                "srpgstudio draw: the map cell size (session+0xF08/+0xF0C) is not installed, so \
                 the unit chip placement has no origin"
            );
        }
        if !self.unit_chip_sheets_installed() {
            bail!(
                "srpgstudio draw: the unit char-chip sheets ([0x503270]+0x490 list 1) are not \
                 decoded ({})",
                crate::unit_chip::GAP_UNIT_CHIP
            );
        }
        let mut placements = Vec::new();
        for units in &record.place_units {
            for unit in units {
                let (block, pair) = graphics(unit.word_54).ok_or_else(|| {
                    anyhow!(
                        "srpgstudio draw: unit {:?} carries class id {}, which the base-data class \
                         list does not resolve; the native falls back to the head node, but the \
                         port has no class record to read the chip pair from ({})",
                        unit.name,
                        unit.word_54,
                        crate::class_list::GAP_CLASS_LIST
                    )
                })?;
                let selector = pair >> 16;
                if selector != 0 {
                    bail!(
                        "srpgstudio draw: unit {:?} class {} selects graphics set {selector} \
                         ([0x503270]+0x4D0 list 1); no loader in this image fills that array (the \
                         constructor 0x492020 clears it and only +0x490 is loaded) ({})",
                        unit.name,
                        unit.word_54,
                        crate::unit_chip::GAP_UNIT_CHIP
                    );
                }
                let chip_id = pair & 0xFFFF;
                let sheets = self.unit_chip_sheets.as_deref().unwrap_or_default();
                let sheet = sheets.iter().find(|sheet| sheet.id == chip_id).ok_or_else(|| {
                    anyhow!(
                        "srpgstudio draw: unit {:?} class {} selects char-chip record {chip_id}, \
                         which the decoded original block does not carry ({})",
                        unit.name,
                        unit.word_54,
                        crate::unit_chip::GAP_UNIT_CHIP
                    )
                })?;
                if sheet.width == 0 || sheet.height == 0 || sheet.width % 3 != 0 || sheet.height % 5 != 0
                {
                    bail!(
                        "srpgstudio draw: unit char-chip sheet {chip_id} ({:?}) is {}x{}, not a \
                         whole 3x5 grid of cells ({})",
                        sheet.name,
                        sheet.width,
                        sheet.height,
                        crate::unit_chip::GAP_UNIT_CHIP
                    );
                }
                let unit_cell_w = (sheet.width / 3) as i32;
                let unit_cell_h = (sheet.height / 5) as i32;
                // The native colour index (`0x43A6`): a waiting unit and unit
                // type 3 take frame 3; types 0 and 1 take frames 0 and 1; every
                // other type takes frame 2.
                let frame = if unit.wait != 0 || unit.unit_type == 3 {
                    3
                } else {
                    match unit.unit_type {
                        0 => 0,
                        1 => 1,
                        _ => 2,
                    }
                };
                if sheet.frames.get(frame).and_then(Option::as_ref).is_none() {
                    bail!(
                        "srpgstudio draw: unit char-chip sheet {chip_id} ({:?}) carries no \
                         division {frame} (the unit type {}/waiting {} frame) ({})",
                        sheet.name,
                        unit.unit_type,
                        unit.wait,
                        crate::unit_chip::GAP_UNIT_CHIP
                    );
                }
                let block_column = i32::from((block & 0xFF) as u8);
                let block_row = i32::from(((block >> 8) & 0xFF) as u8);
                // Direction `4` (`DirectionType.NULL`, the constructor value)
                // indexes the measured row table `[4, 1, 2, 3, 4]`, i.e. row 4.
                let direction_row = 4i32;
                let source = Rect {
                    x: (block_column * 3 + 0) * unit_cell_w,
                    y: (block_row * 5 + direction_row) * unit_cell_h,
                    width: unit_cell_w as u32,
                    height: unit_cell_h as u32,
                };
                if source.x < 0
                    || source.y < 0
                    || u64::from(source.x as u32) + u64::from(source.width) > u64::from(sheet.width)
                    || u64::from(source.y as u32) + u64::from(source.height) > u64::from(sheet.height)
                {
                    bail!(
                        "srpgstudio draw: unit {:?} class {} selects char-chip sheet {chip_id} \
                         cell ({}, {}) {}x{}, which lies outside the {}x{} frame ({})",
                        unit.name,
                        unit.word_54,
                        source.x,
                        source.y,
                        source.width,
                        source.height,
                        sheet.width,
                        sheet.height,
                        crate::unit_chip::GAP_UNIT_CHIP
                    );
                }
                let x = i64::from(unit.map_x) * i64::from(cell_w)
                    - (i64::from(unit_cell_w) - i64::from(cell_w)) / 2;
                let y = i64::from(unit.map_y) * i64::from(cell_h)
                    - (i64::from(unit_cell_h) - i64::from(cell_h)) / 2;
                let (Ok(x), Ok(y)) = (i32::try_from(x), i32::try_from(y)) else {
                    bail!(
                        "srpgstudio draw: unit {:?} placement ({x}, {y}) does not fit the screen \
                         rect",
                        unit.name
                    );
                };
                let placement = UnitChipPlacement {
                    sheet: chip_id,
                    frame,
                    source,
                    bounds: Rect {
                        x,
                        y,
                        width: unit_cell_w as u32,
                        height: unit_cell_h as u32,
                    },
                };
                self.ops.push(Op::UnitChip {
                    sheet: placement.sheet,
                    frame: placement.frame,
                    source: placement.source,
                    bounds: placement.bounds,
                });
                placements.push(placement);
            }
        }
        Ok(placements)
    }

    /// Append one operation to the current render target.
    fn push(&mut self, op: Op) -> Result<()> {
        match self.target.last() {
            None => self.ops.push(op),
            Some(id) => {
                let cache = self
                    .caches
                    .get_mut(id)
                    .ok_or_else(|| anyhow!("srpgstudio draw: cache {id} is not open"))?;
                if op.bounds_fits(cache.width, cache.height) {
                    cache.ops.push(op);
                } else {
                    // The native renderer clips; the op list has no clipping
                    // plane yet, so an out-of-cache draw is a named failure
                    // instead of silently leaving the cache.
                    bail!(
                        "srpgstudio draw: an operation outside the {0}x{1} cache is not clipped by \
                         this port yet",
                        cache.width,
                        cache.height
                    );
                }
            }
        }
        Ok(())
    }

    /// Commit the frame as one visual diff.
    ///
    /// Returns whether a submit carried commands. A frame with no operations
    /// removes the previous frame's visuals: a scene that draws nothing leaves
    /// an empty screen instead of the old frame's residue.
    ///
    /// Text faces are resolved here, once per distinct name: a host that does
    /// not publish the engine name draws with its `default` face after a
    /// logged substitution. A host without a font library fails by name, and
    /// nothing is submitted.
    pub fn commit(
        &mut self,
        host: &mut dyn HostServices,
        client: ClientId,
    ) -> Result<bool> {
        // One upload per session, before the ops borrow the state: the fill
        // asset is adapter-owned (a 1×1 white PNG built here, not game data).
        let fill_asset = if self.ops.iter().any(|op| matches!(op, Op::Fill(_))) {
            Some(self.ensure_fill_asset(host, client)?)
        } else {
            None
        };
        // Chip cell crops are uploaded before the ops loop: one upload per
        // distinct `(sheet, source)` pair this frame uses, so the loop itself
        // only reads the cache.
        let mut chip_keys: Vec<(u32, [i32; 4])> = Vec::new();
        for op in &self.ops {
            if let Op::Chip { sheet, source, .. } = op {
                let key = (
                    *sheet,
                    [
                        source.x,
                        source.y,
                        source.width as i32,
                        source.height as i32,
                    ],
                );
                if !chip_keys.contains(&key) {
                    chip_keys.push(key);
                }
            }
        }
        for key in chip_keys {
            self.ensure_chip_asset(host, client, key)?;
        }
        // Unit chip crops, same rule: one upload per distinct
        // `(sheet, frame, source)` pair this frame uses.
        let mut unit_chip_keys: Vec<(u32, usize, [i32; 4])> = Vec::new();
        for op in &self.ops {
            if let Op::UnitChip {
                sheet,
                frame,
                source,
                ..
            } = op
            {
                let key = (
                    *sheet,
                    *frame,
                    [
                        source.x,
                        source.y,
                        source.width as i32,
                        source.height as i32,
                    ],
                );
                if !unit_chip_keys.contains(&key) {
                    unit_chip_keys.push(key);
                }
            }
        }
        for key in unit_chip_keys {
            self.ensure_unit_chip_asset(host, client, key)?;
        }
        // Picture placements, same rule: one upload per distinct
        // `(source key, source rect)` pair this frame uses.
        let mut picture_keys: Vec<((String, [i32; 4]), Arc<picture::ResolvedPicture>)> =
            Vec::new();
        for op in &self.ops {
            if let Op::Picture {
                picture, source, ..
            } = op
            {
                let key = (
                    picture.source_key.clone(),
                    source.map_or([0, 0, 0, 0], |rect| {
                        [rect.x, rect.y, rect.width as i32, rect.height as i32]
                    }),
                );
                if !picture_keys.iter().any(|(seen, _)| *seen == key) {
                    picture_keys.push((key, Arc::clone(picture)));
                }
            }
        }
        for (key, picture) in picture_keys {
            self.ensure_picture_asset(host, client, key, &picture)?;
        }
        let mut next = BTreeMap::new();
        let mut occurrences: BTreeMap<(String, &'static str), u32> = BTreeMap::new();
        let mut faces: BTreeMap<String, String> = BTreeMap::new();
        for (order, op) in self.ops.iter().enumerate() {
            let (kind, name) = op.named();
            let occurrence = occurrences.entry((name.clone(), kind)).or_insert(0);
            let id = stable_id(kind, &name, *occurrence);
            *occurrence += 1;
            let visual = match op {
                Op::Text(run) => {
                    let face = match faces.get(&run.font) {
                        Some(face) => face.clone(),
                        None => {
                            let face = resolve_text_face(host, client, &run.font)?;
                            faces.insert(run.font.clone(), face.clone());
                            face
                        }
                    };
                    let mut run = run.clone();
                    run.font = face;
                    Visual::Text(run)
                }
                Op::Sprite(sprite) => Visual::Sprite(sprite.clone()),
                Op::Fill(fill) => Visual::Sprite(Sprite {
                    asset: fill_asset
                        .clone()
                        .expect("a fill op resolved its asset before the walk"),
                    bounds: fill.bounds,
                    tint: fill.color,
                }),
                Op::Chip {
                    sheet,
                    source,
                    bounds,
                } => {
                    let key = (
                        *sheet,
                        [
                            source.x,
                            source.y,
                            source.width as i32,
                            source.height as i32,
                        ],
                    );
                    let asset = self
                        .chip_assets
                        .get(&key)
                        .cloned()
                        .ok_or_else(|| {
                            anyhow!(
                                "srpgstudio draw: chip sheet {sheet} cell {key:?} has no uploaded \
                                 asset after the pre-pass"
                            )
                        })?;
                    Visual::Sprite(Sprite {
                        asset,
                        bounds: *bounds,
                        tint: Color([255; 4]),
                    })
                }
                Op::UnitChip {
                    sheet,
                    frame,
                    source,
                    bounds,
                } => {
                    let key = (
                        *sheet,
                        *frame,
                        [
                            source.x,
                            source.y,
                            source.width as i32,
                            source.height as i32,
                        ],
                    );
                    let asset = self
                        .unit_chip_assets
                        .get(&key)
                        .cloned()
                        .ok_or_else(|| {
                            anyhow!(
                                "srpgstudio draw: unit chip sheet {sheet} frame {frame} cell \
                                 {key:?} has no uploaded asset after the pre-pass"
                            )
                        })?;
                    Visual::Sprite(Sprite {
                        asset,
                        bounds: *bounds,
                        tint: Color([255; 4]),
                    })
                }
                Op::Picture {
                    picture,
                    source,
                    bounds,
                    alpha,
                } => {
                    let key = (
                        picture.source_key.clone(),
                        source.map_or([0, 0, 0, 0], |rect| {
                            [rect.x, rect.y, rect.width as i32, rect.height as i32]
                        }),
                    );
                    let asset = self
                        .picture_assets
                        .get(&key)
                        .cloned()
                        .ok_or_else(|| {
                            anyhow!(
                                "srpgstudio draw: picture {} placement {key:?} has no uploaded \
                                 asset after the pre-pass",
                                picture.source_key
                            )
                        })?;
                    Visual::Sprite(Sprite {
                        asset,
                        bounds: *bounds,
                        tint: Color([255, 255, 255, *alpha]),
                    })
                }
            };
            next.insert(id, VisualNode {
                z: order as i32,
                visual,
            });
        }
        let mut commands = Vec::new();
        for (id, node) in &next {
            if self.committed.get(id) != Some(node) {
                commands.push(Command::PutVisual {
                    id: *id,
                    node: node.clone(),
                });
            }
        }
        for id in self.committed.keys() {
            if !next.contains_key(id) {
                commands.push(Command::RemoveVisual { id: *id });
            }
        }
        let changed = !commands.is_empty();
        if changed {
            host.submit(client, &commands)?;
            self.commits = self.commits.saturating_add(1);
        }
        self.committed = next;
        Ok(changed)
    }

    /// Upload the fill asset once and answer its path for every later frame.
    ///
    /// The asset is the port's own 1×1 opaque white PNG ([`FILL_PNG`]), not a
    /// game resource: `Visual::Sprite` stretches it over the target rect and
    /// the sprite `tint` multiplies the white texel into the call's colour, so
    /// a solid `fill`/`fillRange` needs no new scene variant or renderer. The
    /// decoder answers the size and opacity, and a constant that is not the
    /// claimed 1×1 opaque white fails by name here instead of tinting a
    /// different texel than the mechanism assumes.
    fn ensure_fill_asset(
        &mut self,
        host: &mut dyn HostServices,
        client: ClientId,
    ) -> Result<VfsPath> {
        if let Some(path) = &self.fill_asset {
            return Ok(path.clone());
        }
        let uploaded = host
            .upload_encoded_image(client, FILL_IMAGE_ID, FILL_IMAGE_NAME, &FILL_PNG)
            .context("srpgstudio draw: the fill asset upload")?;
        ensure!(
            uploaded.size == [1, 1] && uploaded.opaque,
            "srpgstudio draw: the fill asset decoded as {}x{} opaque={}, not the 1x1 opaque \
             white texel the tint mechanism assumes",
            uploaded.size[0],
            uploaded.size[1],
            uploaded.opaque
        );
        self.fill_asset = Some(uploaded.path.clone());
        Ok(uploaded.path)
    }

    /// Upload one chip sheet cell as its own encoded image and answer the
    /// asset path.
    ///
    /// The shared `Visual::Sprite` has no source rectangle, so the measured
    /// source cell is cropped out of the decoded sheet, encoded through the
    /// shared PNG encoder and uploaded once; every later frame over the same
    /// `(sheet, source)` reuses the path. The crop is bounded by the sheet so
    /// an out-of-picture cell is a named error here instead of a fabricated
    /// pixel run (the native picture draw reads unchecked).
    fn ensure_chip_asset(
        &mut self,
        host: &mut dyn HostServices,
        client: ClientId,
        key: (u32, [i32; 4]),
    ) -> Result<VfsPath> {
        if let Some(path) = self.chip_assets.get(&key) {
            return Ok(path.clone());
        }
        let (id, [x, y, width, height]) = key;
        let sheet = self
            .chip_sheets
            .as_deref()
            .unwrap_or_default()
            .iter()
            .find(|sheet| sheet.id == id)
            .ok_or_else(|| anyhow!("srpgstudio draw: chip sheet {id} is not installed"))?;
        let uw = u32::try_from(width).context("srpgstudio draw: a chip cell width")?;
        let uh = u32::try_from(height).context("srpgstudio draw: a chip cell height")?;
        ensure!(
            x >= 0 && y >= 0 && uw > 0 && uh > 0,
            "srpgstudio draw: chip sheet {id} cell ({x}, {y}, {uw}, {uh}) is empty"
        );
        let (ux, uy) = (x as u32, y as u32);
        ensure!(
            u64::from(ux) + u64::from(uw) <= u64::from(sheet.width)
                && u64::from(uy) + u64::from(uh) <= u64::from(sheet.height),
            "srpgstudio draw: chip sheet {id} ({:?} {}x{}) does not carry the cell at ({ux}, {uy}) \
             {uw}x{uh}",
            sheet.name,
            sheet.width,
            sheet.height
        );
        let slot = CHIP_IMAGE_BASE + self.next_chip_image;
        let name = format!("chip-{id}-{ux}-{uy}-{uw}x{uh}.png");
        let path = upload_cell(
            host,
            client,
            slot,
            &name,
            &format!("chip sheet {id}"),
            sheet.width,
            sheet.height,
            &sheet.rgba,
            [x, y, width, height],
        )?;
        self.next_chip_image += 1;
        self.chip_assets.insert(key, path.clone());
        Ok(path)
    }

    /// Upload one unit char-chip cell as its own encoded image and answer the
    /// asset path.
    ///
    /// The sheet's divisions stay encoded until first use: the selected frame
    /// decodes through the shared picture decoder, the measured source cell is
    /// cropped out and encoded as one PNG ([`upload_cell`]), and every later
    /// frame over the same `(sheet, frame, source)` reuses the path.
    fn ensure_unit_chip_asset(
        &mut self,
        host: &mut dyn HostServices,
        client: ClientId,
        key: (u32, usize, [i32; 4]),
    ) -> Result<VfsPath> {
        if let Some(path) = self.unit_chip_assets.get(&key) {
            return Ok(path.clone());
        }
        let (id, frame, [x, y, width, height]) = key;
        let sheet = self
            .unit_chip_sheets
            .as_deref()
            .unwrap_or_default()
            .iter()
            .find(|sheet| sheet.id == id)
            .ok_or_else(|| anyhow!("srpgstudio draw: unit chip sheet {id} is not installed"))?;
        let bytes = sheet
            .frames
            .get(frame)
            .and_then(Option::as_ref)
            .ok_or_else(|| {
                anyhow!(
                    "srpgstudio draw: unit chip sheet {id} ({:?}) carries no division {frame}",
                    sheet.name
                )
            })?;
        let surface = crysirror_image::decode_standard(bytes).with_context(|| {
            format!(
                "srpgstudio draw: unit chip sheet {id} ({:?}) division {frame} does not decode",
                sheet.name
            )
        })?;
        ensure!(
            surface.width == sheet.width && surface.height == sheet.height,
            "srpgstudio draw: unit chip sheet {id} division {frame} decoded as {}x{}, the sheet \
             declares {}x{}",
            surface.width,
            surface.height,
            sheet.width,
            sheet.height
        );
        let slot = UNIT_CHIP_IMAGE_BASE + self.next_unit_chip_image;
        let name = format!("unit-chip-{id}-{frame}-{x}-{y}-{width}x{height}.png");
        let path = upload_cell(
            host,
            client,
            slot,
            &name,
            &format!("unit chip sheet {id} frame {frame}"),
            sheet.width,
            sheet.height,
            &surface.rgba,
            [x, y, width, height],
        )?;
        self.next_unit_chip_image += 1;
        self.unit_chip_assets.insert(key, path.clone());
        Ok(path)
    }

    /// Upload one resolved picture, or one cropped source rect of it, and
    /// answer the asset path.
    ///
    /// A placement with no source rect uploads the original encoded payload
    /// (PNG or JPEG) once per session; a placement with a source rect crops the
    /// decoded pixels through [`upload_cell`] and encodes one PNG, so the
    /// shared sprite path stretches or places the exact cut. Every later frame
    /// over the same `(source key, source rect)` reuses the cached path.
    fn ensure_picture_asset(
        &mut self,
        host: &mut dyn HostServices,
        client: ClientId,
        key: (String, [i32; 4]),
        picture: &picture::ResolvedPicture,
    ) -> Result<VfsPath> {
        if let Some(path) = self.picture_assets.get(&key) {
            return Ok(path.clone());
        }
        let (source_key, rect) = &key;
        let [x, y, width, height] = *rect;
        let slot = PICTURE_IMAGE_BASE + self.next_picture_image;
        let token = upload_token(source_key);
        let path = if [x, y, width, height] == [0, 0, 0, 0] {
            let name = format!(
                "picture-{}-{token}.{}",
                self.next_picture_image,
                picture.kind.label()
            );
            let uploaded = host
                .upload_encoded_image(client, slot, &name, &picture.encoded)
                .with_context(|| format!("srpgstudio draw: picture {source_key} upload"))?;
            ensure!(
                uploaded.size == [picture.width, picture.height],
                "srpgstudio draw: picture {source_key} uploaded as {}x{}, decoded {}x{}",
                uploaded.size[0],
                uploaded.size[1],
                picture.width,
                picture.height
            );
            uploaded.path
        } else {
            let name = format!(
                "picture-{}-{token}-{x}-{y}-{width}x{height}.png",
                self.next_picture_image
            );
            upload_cell(
                host,
                client,
                slot,
                &name,
                &format!("picture {source_key}"),
                picture.width,
                picture.height,
                &picture.rgba,
                [x, y, width, height],
            )?
        };
        self.next_picture_image += 1;
        self.picture_assets.insert(key, path.clone());
        Ok(path)
    }

    /// The event layer's message line: one `MessageShow` text in the game
    /// area's bottom band.
    ///
    /// The native view places its window from `root.getDefaultMessageLayout`
    /// (`0x4275E0`, the project message-layout list at `+0x6CC`) and takes its
    /// face, size and colour from the layout's text-UI record; the port decodes
    /// neither.
    /// It therefore draws the record's own text in the bottom band with the
    /// documented default the `TextUI.getFont` answer already uses
    /// (`srpg-default`, 16 px, resolved through the host font library at
    /// commit), white, wrapped by the shared simple layout. Only the placement
    /// is a placeholder; the text is verbatim, which is the value a translation
    /// face binds to.
    pub fn draw_message_text(&mut self, text: &str) -> Result<()> {
        let size: u16 = 16;
        let height = u32::from(size) * 4;
        let bounds = Rect {
            x: 0,
            y: self.screen[1].saturating_sub(height) as i32,
            width: self.screen[0],
            height,
        };
        let run = TextRun {
            text: text.to_string(),
            font: "srpg-default".to_string(),
            size_px: size,
            bounds,
            color: Color([0xFF, 0xFF, 0xFF, 0xFF]),
            layout_profile: SIMPLE_TEXT_LAYOUT.to_string(),
        };
        self.push(Op::Text(run))
    }

    /// Draw a layered nine-slice-style UI window frame (background fill, outer
    /// border, inner bevel line, and four corner accents) over `bounds` using
    /// the shared fill-sprite composition path.
    pub fn draw_window_frame(&mut self, bounds: Rect, style: &WindowSkinStyle) -> Result<()> {
        ensure!(
            bounds.width > 0 && bounds.height > 0,
            "srpgstudio draw: window frame requires positive bounds ({bounds:?})"
        );
        self.push(Op::Fill(Fill {
            bounds,
            color: style.bg_color,
        }))?;
        if bounds.width >= 4 && bounds.height >= 4 {
            let x = bounds.x;
            let y = bounds.y;
            let w = bounds.width;
            let h = bounds.height;
            let outer = style.outer_border_color;
            // Top & bottom outer borders
            self.push(Op::Fill(Fill {
                bounds: Rect { x, y, width: w, height: 2 },
                color: outer,
            }))?;
            self.push(Op::Fill(Fill {
                bounds: Rect {
                    x,
                    y: y + h as i32 - 2,
                    width: w,
                    height: 2,
                },
                color: outer,
            }))?;
            let side_h = h.saturating_sub(4);
            if side_h > 0 {
                self.push(Op::Fill(Fill {
                    bounds: Rect {
                        x,
                        y: y + 2,
                        width: 2,
                        height: side_h,
                    },
                    color: outer,
                }))?;
                self.push(Op::Fill(Fill {
                    bounds: Rect {
                        x: x + w as i32 - 2,
                        y: y + 2,
                        width: 2,
                        height: side_h,
                    },
                    color: outer,
                }))?;
            }
        }
        if bounds.width >= 10 && bounds.height >= 10 {
            let x = bounds.x;
            let y = bounds.y;
            let w = bounds.width;
            let h = bounds.height;
            let inner = style.inner_border_color;
            self.push(Op::Fill(Fill {
                bounds: Rect {
                    x: x + 3,
                    y: y + 3,
                    width: w - 6,
                    height: 1,
                },
                color: inner,
            }))?;
            self.push(Op::Fill(Fill {
                bounds: Rect {
                    x: x + 3,
                    y: y + h as i32 - 4,
                    width: w - 6,
                    height: 1,
                },
                color: inner,
            }))?;
            let inner_h = h.saturating_sub(8);
            if inner_h > 0 {
                self.push(Op::Fill(Fill {
                    bounds: Rect {
                        x: x + 3,
                        y: y + 4,
                        width: 1,
                        height: inner_h,
                    },
                    color: inner,
                }))?;
                self.push(Op::Fill(Fill {
                    bounds: Rect {
                        x: x + w as i32 - 4,
                        y: y + 4,
                        width: 1,
                        height: inner_h,
                    },
                    color: inner,
                }))?;
            }
            let corner = style.corner_color;
            for (cx, cy) in [
                (x, y),
                (x + w as i32 - 4, y),
                (x, y + h as i32 - 4),
                (x + w as i32 - 4, y + h as i32 - 4),
            ] {
                self.push(Op::Fill(Fill {
                    bounds: Rect {
                        x: cx,
                        y: cy,
                        width: 4,
                        height: 4,
                    },
                    color: corner,
                }))?;
            }
        }
        Ok(())
    }

    /// Draw a framed message dialogue box (window skin + padded text run) in
    /// the lower band of the game area.
    pub fn draw_message_window(
        &mut self,
        text: &str,
        style: Option<&WindowSkinStyle>,
    ) -> Result<()> {
        let default_style = WindowSkinStyle::default();
        let style = style.unwrap_or(&default_style);
        let margin_x = if self.screen[0] >= 64 { 16 } else { 4 };
        let margin_bottom = if self.screen[1] >= 64 { 12 } else { 2 };
        let win_w = self.screen[0].saturating_sub(margin_x * 2).max(16);
        let win_h = (self.screen[1] / 5).clamp(64, 112).min(self.screen[1].max(16));
        let win_x = margin_x as i32;
        let win_y = self.screen[1].saturating_sub(win_h + margin_bottom) as i32;
        let window_bounds = Rect {
            x: win_x,
            y: win_y,
            width: win_w,
            height: win_h,
        };
        self.draw_window_frame(window_bounds, style)?;
        let pad_x = if win_w > 32 { 14 } else { 4 };
        let pad_y = if win_h > 24 { 10 } else { 4 };
        let text_bounds = Rect {
            x: win_x + pad_x as i32,
            y: win_y + pad_y as i32,
            width: win_w.saturating_sub(pad_x * 2).max(8),
            height: win_h.saturating_sub(pad_y * 2).max(8),
        };
        self.push(Op::Text(TextRun {
            text: text.to_string(),
            font: style.font_name.clone(),
            size_px: style.font_size,
            bounds: text_bounds,
            color: style.text_color,
            layout_profile: SIMPLE_TEXT_LAYOUT.to_string(),
        }))
    }

    /// Draw a framed menu or settings panel window over `bounds`.
    pub fn draw_menu_window(
        &mut self,
        bounds: Rect,
        style: Option<&WindowSkinStyle>,
    ) -> Result<()> {
        let default_style = WindowSkinStyle::default();
        self.draw_window_frame(bounds, style.unwrap_or(&default_style))
    }

    /// Draw fallback terrain cells and grid for `root.drawMapAll` when no
    /// decoded runtime chip sheet is installed.
    pub fn draw_map_all_fallback(&mut self, cols: u32, rows: u32) -> Result<()> {
        let [cell_w, cell_h] = if self.map_chip_size == [0, 0] {
            [32, 32]
        } else {
            self.map_chip_size
        };
        let visible_cols = (self.screen[0] / cell_w).max(1).min(cols.max(1));
        let visible_rows = (self.screen[1] / cell_h).max(1).min(rows.max(1));
        let width = visible_cols * cell_w;
        let height = visible_rows * cell_h;
        self.push(Op::Fill(Fill {
            bounds: Rect {
                x: 0,
                y: 0,
                width,
                height,
            },
            color: Color([28, 44, 38, 255]),
        }))?;
        let grid_color = Color([64, 96, 84, 160]);
        for col in 0..=visible_cols {
            self.push(Op::Fill(Fill {
                bounds: Rect {
                    x: (col * cell_w) as i32,
                    y: 0,
                    width: 1,
                    height,
                },
                color: grid_color,
            }))?;
        }
        for row in 0..=visible_rows {
            self.push(Op::Fill(Fill {
                bounds: Rect {
                    x: 0,
                    y: (row * cell_h) as i32,
                    width,
                    height: 1,
                },
                color: grid_color,
            }))?;
        }
        Ok(())
    }

    /// Draw tinted map-panel cells for `root.drawFadeLight`.
    pub fn draw_fade_light_cells(
        &mut self,
        indices: &[i32],
        map_cols: u32,
        color: Color,
    ) -> Result<()> {
        let [cell_w, cell_h] = if self.map_chip_size == [0, 0] {
            [32, 32]
        } else {
            self.map_chip_size
        };
        let cols = map_cols.max(1) as i32;
        for &idx in indices {
            if idx < 0 {
                continue;
            }
            let x = (idx % cols) * cell_w as i32;
            let y = (idx / cols) * cell_h as i32;
            self.push(Op::Fill(Fill {
                bounds: Rect {
                    x,
                    y,
                    width: cell_w,
                    height: cell_h,
                },
                color,
            }))?;
        }
        Ok(())
    }

    /// Draw animated wave-panel cells for `root.drawWavePanel`.
    pub fn draw_wave_panel_cells(
        &mut self,
        indices: &[i32],
        map_cols: u32,
        scroll_count: i32,
    ) -> Result<()> {
        let alpha = 96_u8.saturating_add((scroll_count.unsigned_abs() % 48) as u8);
        self.draw_fade_light_cells(indices, map_cols, Color([72, 136, 232, alpha]))
    }

    /// Draw a unit HP gauge at `(x, y)` for `root.drawCharChipHpGauge`.
    pub fn draw_char_chip_hp_gauge(&mut self, x: i32, y: i32, hp: i32, mhp: i32) -> Result<()> {
        let cell_w = if self.map_chip_size[0] > 0 {
            self.map_chip_size[0]
        } else {
            32
        };
        let cell_h = if self.map_chip_size[1] > 0 {
            self.map_chip_size[1]
        } else {
            32
        };
        let gauge_w = cell_w.saturating_sub(4).max(8);
        let gauge_x = x + 2;
        let gauge_y = y + cell_h as i32 - 6;
        self.push(Op::Fill(Fill {
            bounds: Rect {
                x: gauge_x,
                y: gauge_y,
                width: gauge_w,
                height: 4,
            },
            color: Color([32, 32, 40, 224]),
        }))?;
        let ratio_w = if mhp > 0 && hp > 0 {
            ((u64::from(gauge_w) * (hp as u64)).min(u64::from(gauge_w) * (mhp as u64))
                / (mhp as u64)) as u32
        } else {
            0
        };
        if ratio_w > 0 {
            let fill_color = if mhp > 0 && hp * 4 <= mhp {
                Color([232, 72, 64, 255])
            } else if mhp > 0 && hp * 2 <= mhp {
                Color([236, 196, 64, 255])
            } else {
                Color([72, 216, 104, 255])
            };
            self.push(Op::Fill(Fill {
                bounds: Rect {
                    x: gauge_x,
                    y: gauge_y + 1,
                    width: ratio_w,
                    height: 2,
                },
                color: fill_color,
            }))?;
        }
        Ok(())
    }

    /// Draw turn-state icon badges at `(x, y)` for `root.drawCharChipStateIcon`.
    pub fn draw_char_chip_state_icon(&mut self, x: i32, y: i32, count: usize) -> Result<()> {
        if count == 0 {
            return Ok(());
        }
        let cell_w = if self.map_chip_size[0] > 0 {
            self.map_chip_size[0]
        } else {
            32
        };
        self.push(Op::Fill(Fill {
            bounds: Rect {
                x: x + cell_w as i32 - 8,
                y: y + 2,
                width: 6,
                height: 6,
            },
            color: Color([208, 128, 240, 255]),
        }))
    }

    /// Draw a unit affiliation symbol at `(x, y)` for `root.drawCharChipSymbol`.
    pub fn draw_char_chip_symbol(&mut self, x: i32, y: i32, unit_type: i32) -> Result<()> {
        let color = match unit_type {
            0 => Color([64, 152, 248, 255]),
            1 => Color([236, 68, 68, 255]),
            2 => Color([76, 208, 96, 255]),
            _ => Color([220, 220, 220, 255]),
        };
        self.push(Op::Fill(Fill {
            bounds: Rect {
                x: x + 2,
                y: y + 2,
                width: 6,
                height: 6,
            },
            color,
        }))
    }
}

/// Logical-name token for an uploaded picture asset.
fn upload_token(source_key: &str) -> String {
    source_key
        .chars()
        .map(|ch| if ch.is_ascii_alphanumeric() { ch } else { '_' })
        .collect()
}

/// Crop one cell out of a decoded sheet, encode it as a PNG and upload it.
///
/// Both chip families use this: the map chip sheet's straight RGBA and a unit
/// chip sheet's decoded frame division. The crop is bounded by the sheet so an
/// out-of-picture cell is a named error instead of a fabricated pixel run (the
/// native picture draw reads unchecked).
fn upload_cell(
    host: &mut dyn HostServices,
    client: ClientId,
    slot: u32,
    name: &str,
    what: &str,
    width: u32,
    height: u32,
    rgba: &[u8],
    rect: [i32; 4],
) -> Result<VfsPath> {
    let [x, y, cell_w, cell_h] = rect;
    ensure!(
        x >= 0 && y >= 0 && cell_w > 0 && cell_h > 0,
        "srpgstudio draw: {what} cell ({x}, {y}, {cell_w}, {cell_h}) is empty"
    );
    let (x, y) = (x as u32, y as u32);
    let (cell_w, cell_h) = (cell_w as u32, cell_h as u32);
    ensure!(
        u64::from(x) + u64::from(cell_w) <= u64::from(width)
            && u64::from(y) + u64::from(cell_h) <= u64::from(height),
        "srpgstudio draw: {what} ({width}x{height}) does not carry the cell at ({x}, {y}) \
         {cell_w}x{cell_h}"
    );
    ensure!(
        rgba.len() == (width as usize) * (height as usize) * 4,
        "srpgstudio draw: {what} carries {} byte(s), not the {width}x{height} RGBA surface",
        rgba.len()
    );
    let mut pixels = Vec::with_capacity((cell_w * cell_h * 4) as usize);
    for row in 0..cell_h {
        let start = (((y + row) * width + x) * 4) as usize;
        let row_len = (cell_w * 4) as usize;
        pixels.extend_from_slice(&rgba[start..start + row_len]);
    }
    let surface = crysirror_image::ImageSurface {
        width: cell_w,
        height: cell_h,
        rgba: pixels,
    };
    let png = crysirror_image::encode_png(&surface)
        .with_context(|| format!("srpgstudio draw: {what} crop encode"))?;
    let uploaded = host
        .upload_encoded_image(client, slot, name, &png)
        .with_context(|| format!("srpgstudio draw: {what} upload"))?;
    ensure!(
        uploaded.size == [cell_w, cell_h],
        "srpgstudio draw: {what} cell decoded as {}x{}, not the {cell_w}x{cell_h} crop",
        uploaded.size[0],
        uploaded.size[1]
    );
    Ok(uploaded.path)
}

/// Slot id of the fill asset in the host's generated-image namespace.
///
/// The host mints the path from this id, the size and the content hash, so an
/// identical upload of the same slot resolves to the same logical path.
const FILL_IMAGE_ID: u32 = 0x5346_4C00;
/// Logical name of the fill asset; the suffix selects the shared PNG decoder.
const FILL_IMAGE_NAME: &str = "srpgstudio-fill.png";

/// The port's fill texel: one opaque white 8-bit RGBA pixel.
///
/// A `Visual::Sprite` samples the whole texture across its bounds, so this
/// single texel stretched over a range carries no structure and the tint
/// decides every visible value. 8-bit grey (colour type 0) and RGB/RGBA
/// (types 2 and 6) are all the shared decoder accepts; RGBA makes the
/// intended "white, opaque" explicit in the bytes themselves.
const FILL_PNG: [u8; 68] = [
    0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44, 0x52,
    0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1F, 0x15, 0xC4,
    0x89, 0x00, 0x00, 0x00, 0x0B, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9C, 0x63, 0xF8, 0x0F, 0x04, 0x00,
    0x09, 0xFB, 0x03, 0xFD, 0xFB, 0x5E, 0x6B, 0x2B, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4E, 0x44,
    0xAE, 0x42, 0x60, 0x82,
];

/// Resolve one drawn face against the host font library, the same rule Aoi
/// applies to its message face (`resolve_message_face` in
/// `crysirror-aoi/src/native.rs`).
///
/// The host publishes its own face aliases (the Android host has the system
/// CJK face `default`), not the engine's names, so an unbound name — the
/// `textUI.getFont` default `srpg-default` among them — draws with the host
/// `default` face after a logged substitution. Only the face changes: the
/// target bounds, size and shared layout profile stay the caller's, so every
/// advance still comes from the shared layout. A host without a font library
/// fails by name instead of inventing a face.
fn resolve_text_face(
    host: &mut dyn HostServices,
    client: ClientId,
    requested: &str,
) -> Result<String> {
    let library = host.font_library(client)?;
    if let Some(alias) = library.resolve_alias(requested)? {
        return Ok(alias);
    }
    host.append_log(
        client,
        &format!(
            "srpgstudio face {requested} has no published alias; text draws with the host \
             default face"
        ),
    )?;
    Ok("default".to_string())
}

impl Op {
    /// Whether the operation's bounds lie inside a `width` x `height` cache.
    fn bounds_fits(&self, width: i32, height: i32) -> bool {
        let rect = match self {
            Op::Text(run) => run.bounds,
            Op::Sprite(sprite) => sprite.bounds,
            Op::Fill(fill) => fill.bounds,
            Op::Chip { bounds, .. } => *bounds,
            Op::UnitChip { bounds, .. } => *bounds,
            Op::Picture { bounds, .. } => *bounds,
        };
        rect.x >= 0
            && rect.y >= 0
            && i64::from(rect.x) + i64::from(rect.width) <= i64::from(width)
            && i64::from(rect.y) + i64::from(rect.height) <= i64::from(height)
    }
}

/// FNV-1a over `(kind, name, occurrence)`: a stable id for equal frames.
fn stable_id(kind: &str, name: &str, occurrence: u32) -> u32 {
    let mut hash: u32 = 0x811C_9DC5;
    for byte in kind.bytes().chain([0]).chain(name.bytes()).chain([0]) {
        hash ^= u32::from(byte);
        hash = hash.wrapping_mul(0x0100_0193);
    }
    for byte in occurrence.to_le_bytes() {
        hash ^= u32::from(byte);
        hash = hash.wrapping_mul(0x0100_0193);
    }
    hash
}

thread_local! {
    /// The draw state lent for the script call on this thread.
    static DRAW: RefCell<Option<Rc<RefCell<DrawState>>>> = const { RefCell::new(None) };
}

/// Lends one draw state to the evaluator until dropped; restores the previous.
pub struct DrawScope {
    previous: Option<Rc<RefCell<DrawState>>>,
}

/// Lend `state` for the following script calls on this thread.
pub fn lend(state: Rc<RefCell<DrawState>>) -> DrawScope {
    let previous = DRAW.with(|slot| slot.replace(Some(state)));
    DrawScope { previous }
}

impl Drop for DrawScope {
    fn drop(&mut self) {
        let previous = self.previous.take();
        DRAW.with(|slot| *slot.borrow_mut() = previous);
    }
}

pub(crate) fn with_state<R>(f: impl FnOnce(&mut DrawState) -> Result<R>) -> Result<R> {
    let Some(state) = DRAW.with(|slot| slot.borrow().clone()) else {
        bail!("srpgstudio draw: a drawing call ran with no draw state lent");
    };
    f(&mut state.borrow_mut())
}

pub(crate) fn try_with_state<R>(f: impl FnOnce(&mut DrawState) -> Result<R>) -> Result<Option<R>> {
    let Some(state) = DRAW.with(|slot| slot.borrow().clone()) else {
        return Ok(None);
    };
    f(&mut state.borrow_mut()).map(Some)
}

fn named(message: impl Into<String>) -> JsValue {
    JsValue::from(JsString::from(message.into()))
}

fn throw(message: impl Into<String>) -> JsError {
    JsNativeError::error().with_message(message.into()).into()
}

fn number_arg(
    args: &[JsValue],
    index: usize,
    method: &str,
    ctx: &mut Context,
) -> JsResult<f64> {
    let value = args.get(index).cloned().unwrap_or_default();
    match value.to_number(ctx) {
        Ok(number) if number.is_finite() => Ok(number),
        _ => Err(throw(format!(
            "srpgstudio draw: {method} argument {} is not a finite number",
            index + 1
        ))),
    }
}

fn int_arg(args: &[JsValue], index: usize, method: &str, ctx: &mut Context) -> JsResult<i32> {
    Ok(number_arg(args, index, method, ctx)? as i32)
}

fn text_arg(
    args: &[JsValue],
    index: usize,
    method: &str,
    ctx: &mut Context,
) -> JsResult<String> {
    let value = args.get(index).cloned().unwrap_or_default();
    value
        .to_string(ctx)
        .map(|text| text.to_std_string_escaped())
        .map_err(|_| throw(format!("srpgstudio draw: {method} argument {} is not a string", index + 1)))
}

/// The font argument: an object with the name and pixel size the TextUI record
/// carries. A bare value has no size, and a zero size cannot be a `Visual::Text`.
fn font_arg(
    args: &[JsValue],
    index: usize,
    method: &str,
    ctx: &mut Context,
) -> JsResult<(String, u16)> {
    let value = args.get(index).cloned().unwrap_or_default();
    let Some(object) = value.as_object() else {
        return Err(throw(format!(
            "srpgstudio draw: {method} takes a font object at argument {} (a TextUI record's \
             font), got a non-object",
            index + 1
        )));
    };
    let name = object
        .get(JsString::from("name"), ctx)
        .and_then(|name| name.to_string(ctx))
        .map(|name| name.to_std_string_escaped())
        .map_err(|_| throw(format!("srpgstudio draw: {method} font has no readable name")))?;
    let size = object
        .get(JsString::from("size"), ctx)
        .ok()
        .and_then(|size| size.to_number(ctx).ok())
        .unwrap_or(0.0);
    if name.is_empty() || !(1.0..=512.0).contains(&size) {
        return Err(throw(format!(
            "srpgstudio draw: {method} font must carry a name and a size in 1..=512, got \
             {name:?} / {size}"
        )));
    }
    Ok((name, size as u16))
}

fn color_arg(args: &[JsValue], index: usize, method: &str, ctx: &mut Context) -> JsResult<Color> {
    let value = int_arg(args, index, method, ctx)? as u32;
    let alpha = if args.len() > index + 1 {
        int_arg(args, index + 1, method, ctx)?.clamp(0, 255) as u8
    } else {
        255
    };
    Ok(Color([
        ((value >> 16) & 0xFF) as u8,
        ((value >> 8) & 0xFF) as u8,
        (value & 0xFF) as u8,
        alpha,
    ]))
}

/// One text run; `width`/`height` are the target range.
fn text_run(
    text: String,
    bounds: Rect,
    color: Color,
    font: (String, u16),
    layout: &str,
) -> JsResult<TextRun> {
    if bounds.width == 0 || bounds.height == 0 {
        return Err(throw(
            "srpgstudio draw: a text range with a zero extent has no Visual shape",
        ));
    }
    Ok(TextRun {
        text,
        font: font.0,
        size_px: font.1,
        bounds,
        color,
        layout_profile: layout.to_string(),
    })
}

/// Build the `root.getGraphicsManager()` object.
///
/// Only the members the title path reaches are established; each one writes the
/// per-frame draw list. The members with no shared shape fail by name.
pub fn graphics_manager(ctx: &mut Context) -> Result<JsValue> {
    let object = JsObject::with_object_proto(ctx.intrinsics());
    let methods: [(&str, NativeFunction); 9] = [
        ("drawText", NativeFunction::from_copy_closure(draw_text)),
        ("drawCharText", NativeFunction::from_copy_closure(draw_char_text)),
        ("drawTextRange", NativeFunction::from_copy_closure(draw_text_range)),
        ("fill", NativeFunction::from_copy_closure(fill)),
        ("fillRange", NativeFunction::from_copy_closure(fill_range)),
        (
            "drawWindowFrame",
            NativeFunction::from_copy_closure(draw_window_frame_js),
        ),
        (
            "createCacheGraphics",
            NativeFunction::from_copy_closure(create_cache_graphics),
        ),
        ("setRenderCache", NativeFunction::from_copy_closure(set_render_cache)),
        (
            "resetRenderCache",
            NativeFunction::from_copy_closure(reset_render_cache),
        ),
    ];
    for (name, function) in methods {
        object
            .set(
                JsString::from(name),
                FunctionObjectBuilder::new(ctx.realm(), function)
                    .name(JsString::from(name))
                    .length(0)
                    .build(),
                false,
                ctx,
            )
            .map_err(|error| anyhow!("srpgstudio draw: GraphicsManager.{name}: {error}"))?;
    }
    Ok(object.into())
}

thread_local! {
    /// The requested full-screen fade `(alpha, range)`.
    ///
    /// `setAlpha`/`setRange` are the only observed calls; the fade itself has
    /// no `Visual` variant and `drawAsyncEventData` does not reach
    /// the port, so the request is stored and nothing is drawn.
    static SCREEN_EFFECT: RefCell<(f64, f64, f64)> = const { RefCell::new((1.0, 0.0, 0.0)) };
}

/// `root.getScreenEffect()`: the state object of the screen fade.
pub fn screen_effect(ctx: &mut Context) -> Result<JsValue> {
    let object = JsObject::with_object_proto(ctx.intrinsics());
    let methods: [(&str, NativeFunction); 4] = [
        ("setAlpha", NativeFunction::from_copy_closure(screen_set_alpha)),
        ("setRange", NativeFunction::from_copy_closure(screen_set_range)),
        ("getAlpha", NativeFunction::from_copy_closure(screen_get_alpha)),
        ("setColor", NativeFunction::from_copy_closure(screen_set_color)),
    ];
    for (name, function) in methods {
        object
            .set(
                JsString::from(name),
                FunctionObjectBuilder::new(ctx.realm(), function)
                    .name(JsString::from(name))
                    .length(0)
                    .build(),
                false,
                ctx,
            )
            .map_err(|error| anyhow!("srpgstudio draw: ScreenEffect.{name}: {error}"))?;
    }
    Ok(object.into())
}

fn screen_set_alpha(_this: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let alpha = number_arg(args, 0, "ScreenEffect.setAlpha", ctx)?;
    SCREEN_EFFECT.with(|slot| slot.borrow_mut().0 = alpha);
    Ok(JsValue::undefined())
}

fn screen_set_range(_this: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let range = number_arg(args, 0, "ScreenEffect.setRange", ctx)?;
    SCREEN_EFFECT.with(|slot| slot.borrow_mut().1 = range);
    Ok(JsValue::undefined())
}

/// `SceneManager.isScreenFilled` compares the answer with 255.
fn screen_get_alpha(_this: &JsValue, _args: &[JsValue], _ctx: &mut Context) -> JsResult<JsValue> {
    Ok(JsValue::from(SCREEN_EFFECT.with(|slot| slot.borrow().0)))
}

/// `SystemTransition.initialize` requests the fade colour (`0x4265xx`).
fn screen_set_color(_this: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let color = number_arg(args, 0, "ScreenEffect.setColor", ctx)?;
    SCREEN_EFFECT.with(|slot| slot.borrow_mut().2 = color);
    Ok(JsValue::undefined())
}

/// `drawText(x, y, text, length, color, alpha, font)`.
fn draw_text(_this: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let method = "GraphicsManager.drawText";
    let x = int_arg(args, 0, method, ctx)?;
    let y = int_arg(args, 1, method, ctx)?;
    let text = text_arg(args, 2, method, ctx)?;
    let length = int_arg(args, 3, method, ctx)?;
    let color = color_arg(args, 4, method, ctx)?;
    let (font_name, size) = font_arg(args, 6, method, ctx)?;
    let chars = text.chars().count() as i32;
    let count = if (0..chars).contains(&length) { length } else { chars };
    let width = (count * i32::from(size)).max(1) as u32;
    let run = text_run(
        text,
        Rect {
            x,
            y,
            width,
            height: u32::from(size),
        },
        color,
        (font_name, size),
        UNWRAPPED_TEXT_LAYOUT,
    )?;
    with_state(|state| state.push(Op::Text(run)))
        .map_err(|error| throw(format!("srpgstudio draw: {error:#}")))?;
    Ok(JsValue::undefined())
}

/// `drawCharText(x, y, text, count, color, alpha, font)`.
fn draw_char_text(_this: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let method = "GraphicsManager.drawCharText";
    let x = int_arg(args, 0, method, ctx)?;
    let y = int_arg(args, 1, method, ctx)?;
    let text = text_arg(args, 2, method, ctx)?;
    let count = int_arg(args, 3, method, ctx)?;
    let color = color_arg(args, 4, method, ctx)?;
    let (font_name, size) = font_arg(args, 6, method, ctx)?;
    let chars: String = text.chars().take(count.max(0) as usize).collect();
    let width = (chars.chars().count() as i32 * i32::from(size)).max(1) as u32;
    let run = text_run(
        chars,
        Rect {
            x,
            y,
            width,
            height: u32::from(size),
        },
        color,
        (font_name, size),
        UNWRAPPED_TEXT_LAYOUT,
    )?;
    with_state(|state| state.push(Op::Text(run)))
        .map_err(|error| throw(format!("srpgstudio draw: {error:#}")))?;
    Ok(JsValue::undefined())
}

/// `drawTextRange(x, y, width, height, format, text, length, color, alpha, font)`.
fn draw_text_range(_this: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let method = "GraphicsManager.drawTextRange";
    let x = int_arg(args, 0, method, ctx)?;
    let y = int_arg(args, 1, method, ctx)?;
    let width = int_arg(args, 2, method, ctx)?;
    let height = int_arg(args, 3, method, ctx)?;
    let _format = int_arg(args, 4, method, ctx)?;
    let text = text_arg(args, 5, method, ctx)?;
    let color = color_arg(args, 7, method, ctx)?;
    let (font_name, size) = font_arg(args, 9, method, ctx)?;
    let run = text_run(
        text,
        Rect {
            x,
            y,
            width: u32::try_from(width)
                .map_err(|_| throw(format!("srpgstudio draw: {method} width {width} is negative")))?,
            height: u32::try_from(height).map_err(|_| {
                throw(format!("srpgstudio draw: {method} height {height} is negative"))
            })?,
        },
        color,
        (font_name, size),
        SIMPLE_TEXT_LAYOUT,
    )?;
    with_state(|state| state.push(Op::Text(run)))
        .map_err(|error| throw(format!("srpgstudio draw: {error:#}")))?;
    Ok(JsValue::undefined())
}

/// `fill(color)`: the whole game area in `color` at full alpha.
///
/// The observed call sites are the map layer's no-map background
/// (`singleton-currentmap.js`: `fill(0x0)`) and the title's flow-entry windows;
/// the covered extent is the game area `Config::screen` declares, the same value
/// `root.getGameAreaWidth`/`getGameAreaHeight` answer. Like every manager call
/// the operation lands on the current render target, so a target smaller than
/// the game area fails through the cache clip rule instead of spilling.
fn fill(_this: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let method = "GraphicsManager.fill";
    let color = color_arg(args, 0, method, ctx)?;
    with_state(|state| {
        let bounds = Rect {
            x: 0,
            y: 0,
            width: state.screen[0],
            height: state.screen[1],
        };
        state.push(Op::Fill(Fill { bounds, color }))
    })
    .map_err(|error| throw(format!("srpgstudio draw: {error:#}")))?;
    Ok(JsValue::undefined())
}

/// `fillRange(x, y, width, height, color, alpha)`: one solid range.
///
/// The shape is the retail call surface (`utility-object.js`'s transition
/// `fillRange(0, 0, root.getGameAreaWidth(), root.getGameAreaHeight(), color,
/// alpha)`, `utility-panel.js`'s map-chip fade, and the battle map cache's
/// full-area shade). A zero extent has no `Visual` shape and fails by name,
/// the same rule the text ranges apply.
fn fill_range(_this: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let method = "GraphicsManager.fillRange";
    let x = int_arg(args, 0, method, ctx)?;
    let y = int_arg(args, 1, method, ctx)?;
    let width = int_arg(args, 2, method, ctx)?;
    let height = int_arg(args, 3, method, ctx)?;
    let color = color_arg(args, 4, method, ctx)?;
    let bounds = Rect {
        x,
        y,
        width: u32::try_from(width)
            .map_err(|_| throw(format!("srpgstudio draw: {method} width {width} is negative")))?,
        height: u32::try_from(height)
            .map_err(|_| throw(format!("srpgstudio draw: {method} height {height} is negative")))?,
    };
    if bounds.width == 0 || bounds.height == 0 {
        return Err(throw(
            "srpgstudio draw: a fill range with a zero extent has no Visual shape",
        ));
    }
    with_state(|state| state.push(Op::Fill(Fill { bounds, color })))
        .map_err(|error| throw(format!("srpgstudio draw: {error:#}")))?;
    Ok(JsValue::undefined())
}

/// `drawWindowFrame(x, y, width, height)`: draw a layered UI window frame.
fn draw_window_frame_js(_this: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let method = "GraphicsManager.drawWindowFrame";
    let x = int_arg(args, 0, method, ctx)?;
    let y = int_arg(args, 1, method, ctx)?;
    let width = int_arg(args, 2, method, ctx)?;
    let height = int_arg(args, 3, method, ctx)?;
    if width <= 0 || height <= 0 {
        return Err(throw(format!(
            "srpgstudio draw: {method} takes a positive target size, got {width}x{height}"
        )));
    }
    let bounds = Rect {
        x,
        y,
        width: width as u32,
        height: height as u32,
    };
    with_state(|state| state.draw_window_frame(bounds, &WindowSkinStyle::default()))
        .map_err(|error| throw(format!("srpgstudio draw: {error:#}")))?;
    Ok(JsValue::undefined())
}

/// The two `drawMapGrid` arguments as the line colour (`0x43DDD0` pops the
/// device's colour/alpha pair): the word and the alpha beside it.
pub fn map_grid_color(args: &[JsValue], ctx: &mut Context) -> Result<Color> {
    color_arg(args, 0, "game session.drawMapGrid", ctx)
        .map_err(|error| anyhow::anyhow!("{error}"))
}

/// `createCacheGraphics(width, height)`.
fn create_cache_graphics(
    _this: &JsValue,
    args: &[JsValue],
    ctx: &mut Context,
) -> JsResult<JsValue> {
    let method = "GraphicsManager.createCacheGraphics";
    let width = int_arg(args, 0, method, ctx)?;
    let height = int_arg(args, 1, method, ctx)?;
    if width <= 0 || height <= 0 || width > 8192 || height > 8192 {
        return Err(throw(format!(
            "srpgstudio draw: {method} takes a positive size up to 8192, got {width}x{height}"
        )));
    }
    let id = with_state(|state| {
        let id = state.next_cache;
        state.next_cache += 1;
        state.caches.insert(
            id,
            Cache {
                width,
                height,
                ops: Vec::new(),
            },
        );
        Ok(id)
    })
    .map_err(|error| throw(format!("srpgstudio draw: {error:#}")))?;
    cache_object(ctx, id)
}

/// `setRenderCache(cache)`.
fn set_render_cache(_this: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let method = "GraphicsManager.setRenderCache";
    let id = cache_arg(args, 0, method, ctx)?;
    with_state(|state| {
        if !state.caches.contains_key(&id) {
            bail!("the cache {id} is not open");
        }
        state.target.push(id);
        Ok(())
    })
    .map_err(|error| throw(format!("srpgstudio draw: {error:#}")))?;
    Ok(JsValue::undefined())
}

/// `resetRenderCache()`.
fn reset_render_cache(_this: &JsValue, _args: &[JsValue], _ctx: &mut Context) -> JsResult<JsValue> {
    with_state(|state| {
        state.target.clear();
        Ok(())
    })
    .map_err(|error| throw(format!("srpgstudio draw: {error:#}")))?;
    Ok(JsValue::undefined())
}

/// The cache id a cache object carries under `__cache`.
fn cache_arg(args: &[JsValue], index: usize, method: &str, ctx: &mut Context) -> JsResult<u32> {
    let value = args.get(index).cloned().unwrap_or_default();
    let Some(object) = value.as_object() else {
        return Err(throw(format!(
            "srpgstudio draw: {method} takes a cache graphics object at argument {}, got a \
             non-object",
            index + 1
        )));
    };
    let id = object
        .get(JsString::from("__cache"), ctx)
        .ok()
        .and_then(|value| value.to_number(ctx).ok())
        .unwrap_or(-1.0);
    if !(0.0..=u32::MAX as f64).contains(&id) {
        return Err(throw(format!(
            "srpgstudio draw: {method} takes a cache graphics object at argument {}, got an \
             object without a cache id",
            index + 1
        )));
    }
    Ok(id as u32)
}

/// Build one cache graphics object for cache `id`.
pub fn cache_object(ctx: &mut Context, id: u32) -> JsResult<JsValue> {
    let object = JsObject::with_object_proto(ctx.intrinsics());
    let methods: [(&str, NativeFunction); 6] = [
        ("draw", NativeFunction::from_copy_closure(cache_draw)),
        (
            "drawStretchParts",
            NativeFunction::from_copy_closure(cache_draw_stretch_parts),
        ),
        (
            "isCacheAvailable",
            NativeFunction::from_copy_closure(cache_is_available),
        ),
        ("setColor", NativeFunction::from_copy_closure(cache_set_color)),
        ("drawParts", NativeFunction::from_copy_closure(cache_draw_parts)),
        (
            "getName",
            NativeFunction::from_copy_closure(cache_name),
        ),
    ];
    for (name, function) in methods {
        object
            .set(
                JsString::from(name),
                FunctionObjectBuilder::new(ctx.realm(), function)
                    .name(JsString::from(name))
                    .length(0)
                    .build(),
                false,
                ctx,
            )
            .map_err(|error| throw(format!("srpgstudio draw: cache graphics .{name}: {error}")))?;
    }
    object
        .define_property_or_throw(
            JsString::from("__cache"),
            boa_engine::property::PropertyDescriptor::builder()
                .value(JsValue::from(f64::from(id)))
                .writable(false)
                .enumerable(false)
                .configurable(false),
            ctx,
        )
        .map_err(|error| throw(format!("srpgstudio draw: cache graphics id: {error}")))?;
    Ok(object.into())
}

/// `cache.draw(x, y)`.
fn cache_draw(this: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let method = "cache.draw";
    let x = int_arg(args, 0, method, ctx)?;
    let y = int_arg(args, 1, method, ctx)?;
    let id = receiver_cache(this, ctx)?;
    let ops = with_state(|state| {
        let Some(cache) = state.caches.get(&id) else {
            bail!("the cache {id} is not open");
        };
        Ok(cache.ops.clone())
    })
    .map_err(|error| throw(format!("srpgstudio draw: {error:#}")))?;
    with_state(|state| {
        for op in ops {
            let shifted = match op {
                Op::Text(mut run) => {
                    run.bounds.x += x;
                    run.bounds.y += y;
                    Op::Text(run)
                }
                Op::Sprite(mut sprite) => {
                    sprite.bounds.x += x;
                    sprite.bounds.y += y;
                    Op::Sprite(sprite)
                }
                Op::Fill(mut fill) => {
                    fill.bounds.x += x;
                    fill.bounds.y += y;
                    Op::Fill(fill)
                }
                Op::Chip {
                    sheet,
                    source,
                    mut bounds,
                } => {
                    bounds.x += x;
                    bounds.y += y;
                    Op::Chip {
                        sheet,
                        source,
                        bounds,
                    }
                }
                Op::UnitChip {
                    sheet,
                    frame,
                    source,
                    mut bounds,
                } => {
                    bounds.x += x;
                    bounds.y += y;
                    Op::UnitChip {
                        sheet,
                        frame,
                        source,
                        bounds,
                    }
                }
                Op::Picture {
                    picture,
                    source,
                    mut bounds,
                    alpha,
                } => {
                    bounds.x += x;
                    bounds.y += y;
                    Op::Picture {
                        picture,
                        source,
                        bounds,
                        alpha,
                    }
                }
            };
            state.push(shifted)?;
        }
        Ok(())
    })
    .map_err(|error| throw(format!("srpgstudio draw: {error:#}")))?;
    Ok(JsValue::undefined())
}

/// `cache.drawStretchParts(x, y, width, height, sx, sy, sw, sh)`.
fn cache_draw_stretch_parts(
    _this: &JsValue,
    args: &[JsValue],
    ctx: &mut Context,
) -> JsResult<JsValue> {
    let method = "cache.drawStretchParts";
    let x = int_arg(args, 0, method, ctx)?;
    let y = int_arg(args, 1, method, ctx)?;
    let width = int_arg(args, 2, method, ctx)?;
    let height = int_arg(args, 3, method, ctx)?;
    if width <= 0 || height <= 0 {
        return Err(throw(format!(
            "srpgstudio draw: {method} takes a positive target size, got {width}x{height}"
        )));
    }
    let source_rect = (
        int_arg(args, 4, method, ctx)?,
        int_arg(args, 5, method, ctx)?,
        int_arg(args, 6, method, ctx)?,
        int_arg(args, 7, method, ctx)?,
    );
    let id = receiver_cache(_this, ctx)?;
    let ops = with_state(|state| {
        let Some(cache) = state.caches.get(&id) else {
            bail!("the cache {id} is not open");
        };
        Ok(cache.ops.clone())
    })
    .map_err(|error| throw(format!("srpgstudio draw: {error:#}")))?;
    with_state(|state| {
        match ops.as_slice() {
            [Op::Sprite(sprite)] => {
                let stretched = Sprite {
                    asset: sprite.asset.clone(),
                    bounds: Rect {
                        x,
                        y,
                        width: width as u32,
                        height: height as u32,
                    },
                    tint: sprite.tint,
                };
                state.push(Op::Sprite(stretched))
            }
            [Op::Picture {
                picture,
                source: original,
                bounds: placed,
                alpha,
            }] => {
                let (sx, sy, sw, sh) = source_rect;
                if sw <= 0 || sh <= 0 {
                    bail!(
                        "srpgstudio draw: {method} takes a positive source size, got {sw}x{sh}"
                    );
                }
                let outside = sx < placed.x
                    || sy < placed.y
                    || i64::from(sx) + i64::from(sw)
                        > i64::from(placed.x) + i64::from(placed.width)
                    || i64::from(sy) + i64::from(sh)
                        > i64::from(placed.y) + i64::from(placed.height);
                if outside {
                    bail!(
                        "srpgstudio draw: {method} source ({sx}, {sy}, {sw}, {sh}) lies outside \
                         the cached picture placement ({}, {}, {}, {})",
                        placed.x,
                        placed.y,
                        placed.width,
                        placed.height
                    );
                }
                let (ox, oy, ow, oh) = original.map_or(
                    (
                        0i64,
                        0i64,
                        i64::from(picture.width),
                        i64::from(picture.height),
                    ),
                    |rect| {
                        (
                            i64::from(rect.x),
                            i64::from(rect.y),
                            i64::from(rect.width),
                            i64::from(rect.height),
                        )
                    },
                );
                let pw = i64::from(placed.width).max(1);
                let ph = i64::from(placed.height).max(1);
                let px = ox + (i64::from(sx) - i64::from(placed.x)) * ow / pw;
                let py = oy + (i64::from(sy) - i64::from(placed.y)) * oh / ph;
                let part_w = i64::from(sw) * ow / pw;
                let part_h = i64::from(sh) * oh / ph;
                if part_w <= 0 || part_h <= 0 {
                    bail!(
                        "srpgstudio draw: {method} source ({sx}, {sy}, {sw}, {sh}) maps to an \
                         empty picture rect"
                    );
                }
                let inside = px >= 0
                    && py >= 0
                    && px + part_w <= i64::from(picture.width)
                    && py + part_h <= i64::from(picture.height);
                if !inside {
                    bail!(
                        "srpgstudio draw: {method} source ({sx}, {sy}, {sw}, {sh}) maps to \
                         ({px}, {py}, {part_w}, {part_h}), outside the {}x{} picture",
                        picture.width,
                        picture.height
                    );
                }
                state.push(Op::Picture {
                    picture: Arc::clone(picture),
                    source: Some(Rect {
                        x: px as i32,
                        y: py as i32,
                        width: part_w as u32,
                        height: part_h as u32,
                    }),
                    bounds: Rect {
                        x,
                        y,
                        width: width as u32,
                        height: height as u32,
                    },
                    alpha: *alpha,
                })
            }
            ops if ops.iter().all(|op| matches!(op, Op::Text(_))) => {
                for op in ops {
                    if let Op::Text(run) = op {
                        let mut shifted = run.clone();
                        shifted.bounds.x += x;
                        shifted.bounds.y += y;
                        state.push(Op::Text(shifted))?;
                    }
                }
                Ok(())
            }
            _ => bail!(
                "srpgstudio draw: {method} over a cache with mixed picture and text content \
                 has no established visual shape"
            ),
        }
    })
    .map_err(|error| throw(format!("srpgstudio draw: {error:#}")))?;
    Ok(JsValue::undefined())
}

/// The cache id of the current receiver.
///
/// Boa's native functions receive the receiver as `this`; a cache method is
/// always called as `cache.method(...)`, so `this` carries the id. The value is
/// stored under `__cache` when the cache object is built.
fn receiver_cache(this: &JsValue, ctx: &mut Context) -> JsResult<u32> {
    receiver_cache_value(this, ctx)
}

/// `cache.isCacheAvailable()`.
fn cache_is_available(_this: &JsValue, _args: &[JsValue], _ctx: &mut Context) -> JsResult<JsValue> {
    let id = receiver_cache_value(_this, _ctx)?;
    let available = with_state(|state| {
        Ok(state
            .caches
            .get(&id)
            .map(|cache| !cache.ops.is_empty())
            .unwrap_or(false))
    })
    .map_err(|error| throw(format!("srpgstudio draw: {error:#}")))?;
    Ok(JsValue::from(available))
}

/// The cache id from the receiver object.
fn receiver_cache_value(this: &JsValue, ctx: &mut Context) -> JsResult<u32> {
    let Some(object) = this.as_object() else {
        return Err(throw(
            "srpgstudio draw: a cache method was invoked without a cache receiver",
        ));
    };
    let id = object
        .get(JsString::from("__cache"), ctx)
        .ok()
        .and_then(|value| value.to_number(ctx).ok())
        .unwrap_or(-1.0);
    if !(0.0..=u32::MAX as f64).contains(&id) {
        return Err(throw(
            "srpgstudio draw: a cache method was invoked without a cache receiver",
        ));
    }
    Ok(id as u32)
}

/// `cache.setColor(...)`: pixel effect, not read.
fn cache_set_color(_this: &JsValue, _args: &[JsValue], _ctx: &mut Context) -> JsResult<JsValue> {
    Err(throw(
        "srpgstudio draw: cache graphics setColor is a pixel effect whose semantics are not read",
    ))
}

/// `cache.drawParts(...)`: atlas slicing is not read.
fn cache_draw_parts(_this: &JsValue, _args: &[JsValue], _ctx: &mut Context) -> JsResult<JsValue> {
    Err(throw(
        "srpgstudio draw: cache graphics drawParts slices an atlas whose pixel semantics are \
         not read",
    ))
}

/// `cache.getName()`.
fn cache_name(_this: &JsValue, _args: &[JsValue], _ctx: &mut Context) -> JsResult<JsValue> {
    Ok(named("cache"))
}

/// Build a `Picture` object for a picture the port can name and measure.
///
/// A picture's `draw` and `drawStretchParts` append sprite operations; a picture
/// without a resource path cannot be one, so the caller must construct it only
/// from an established record (stage C's UI table).
pub fn picture_object(
    ctx: &mut Context,
    asset: VfsPath,
    width: u32,
    height: u32,
    name: String,
) -> Result<JsValue> {
    let object = JsObject::with_object_proto(ctx.intrinsics());
    let asset_text = asset.relative().to_string();
    let methods: [(&str, NativeFunction); 6] = [
        ("draw", NativeFunction::from_copy_closure(picture_draw)),
        (
            "drawStretch",
            NativeFunction::from_copy_closure(picture_draw_stretch),
        ),
        ("getName", NativeFunction::from_copy_closure(picture_name)),
        ("getWidth", NativeFunction::from_copy_closure(picture_width)),
        ("getHeight", NativeFunction::from_copy_closure(picture_height)),
        ("setAlpha", NativeFunction::from_copy_closure(picture_set_alpha)),
    ];
    for (name, function) in methods {
        object
            .set(
                JsString::from(name),
                FunctionObjectBuilder::new(ctx.realm(), function)
                    .name(JsString::from(name))
                    .length(0)
                    .build(),
                false,
                ctx,
            )
            .map_err(|error| anyhow!("srpgstudio draw: Picture.{name}: {error}"))?;
    }
    for (key, value) in [
        ("__asset", JsValue::from(JsString::from(asset_text))),
        ("__width", JsValue::from(f64::from(width))),
        ("__height", JsValue::from(f64::from(height))),
        ("__name", JsValue::from(JsString::from(name))),
    ] {
        object
            .define_property_or_throw(
                JsString::from(key),
                boa_engine::property::PropertyDescriptor::builder()
                    .value(value)
                    .writable(false)
                    .enumerable(false)
                    .configurable(false),
                ctx,
            )
            .map_err(|error| anyhow!("srpgstudio draw: Picture.{key}: {error}"))?;
    }
    Ok(object.into())
}

fn picture_field(this: &JsValue, key: &str, ctx: &mut Context) -> JsResult<JsValue> {
    let Some(object) = this.as_object() else {
        return Err(throw(
            "srpgstudio draw: a Picture method was invoked without its receiver",
        ));
    };
    object
        .get(JsString::from(key), ctx)
        .map_err(|_| throw("srpgstudio draw: a Picture method lost its record"))
}

fn picture_asset(this: &JsValue, ctx: &mut Context) -> JsResult<VfsPath> {
    let value = picture_field(this, "__asset", ctx)?;
    let text = value
        .to_string(ctx)
        .map(|text| text.to_std_string_escaped())
        .map_err(|_| throw("srpgstudio draw: a Picture has no readable asset"))?;
    VfsPath::new(Mount::Asset, &text)
        .map_err(|error| throw(format!("srpgstudio draw: Picture asset: {error}")))
}

fn picture_draw(this: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let x = int_arg(args, 0, "Picture.draw", ctx)?;
    let y = int_arg(args, 1, "Picture.draw", ctx)?;
    let asset = picture_asset(this, ctx)?;
    let width = picture_field(this, "__width", ctx)?.to_number(ctx).unwrap_or(0.0);
    let height = picture_field(this, "__height", ctx)?.to_number(ctx).unwrap_or(0.0);
    if width < 1.0 || height < 1.0 {
        return Err(throw(
            "srpgstudio draw: a Picture without a positive size has no Visual shape",
        ));
    }
    let sprite = Sprite {
        asset,
        bounds: Rect {
            x,
            y,
            width: width as u32,
            height: height as u32,
        },
        tint: Color([255; 4]),
    };
    with_state(|state| state.push(Op::Sprite(sprite)))
        .map_err(|error| throw(format!("srpgstudio draw: {error:#}")))?;
    Ok(JsValue::undefined())
}

fn picture_draw_stretch(this: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let x = int_arg(args, 0, "Picture.drawStretch", ctx)?;
    let y = int_arg(args, 1, "Picture.drawStretch", ctx)?;
    let width = int_arg(args, 2, "Picture.drawStretch", ctx)?;
    let height = int_arg(args, 3, "Picture.drawStretch", ctx)?;
    if width <= 0 || height <= 0 {
        return Err(throw(
            "srpgstudio draw: Picture.drawStretch takes a positive target size",
        ));
    }
    let asset = picture_asset(this, ctx)?;
    let sprite = Sprite {
        asset,
        bounds: Rect {
            x,
            y,
            width: width as u32,
            height: height as u32,
        },
        tint: Color([255; 4]),
    };
    with_state(|state| state.push(Op::Sprite(sprite)))
        .map_err(|error| throw(format!("srpgstudio draw: {error:#}")))?;
    Ok(JsValue::undefined())
}

fn picture_name(this: &JsValue, _args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    picture_field(this, "__name", ctx)
}

fn picture_width(this: &JsValue, _args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    picture_field(this, "__width", ctx)
}

fn picture_height(this: &JsValue, _args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    picture_field(this, "__height", ctx)
}

fn picture_set_alpha(_this: &JsValue, _args: &[JsValue], _ctx: &mut Context) -> JsResult<JsValue> {
    Err(throw(
        "srpgstudio draw: Picture.setAlpha is a pixel effect whose semantics are not read",
    ))
}

/// Build the `root.queryTextUI(key)` object from one decoded record.
///
/// The native object is the interface at record `+0x2C`, declared by the type
/// library as `IScriptInteropTextUI` with `getFont`, `getColor` and
/// `getUIImage`. `getColor` answers the colour the record load (`0x4816C0`)
/// byte-swapped into `+0x18`; `getFont` answers the default font descriptor;
/// `getUIImage` (`0x446DA8` -> `0x423CB0` -> `0x48E740`) resolves `(record.image,
/// record.option)` against the project graphics lists and answers the matching
/// `Picture` or `null` when unmatched.
pub fn text_ui_object(
    record: &crate::project::TextUiRecord,
    ui_picture: Option<&crate::project::GraphicsRecord>,
    ctx: &mut Context,
) -> Result<JsValue> {
    let object = JsObject::with_object_proto(ctx.intrinsics());
    let methods: [(&str, NativeFunction); 3] = [
        ("getColor", NativeFunction::from_copy_closure(text_ui_color)),
        ("getFont", NativeFunction::from_copy_closure(text_ui_font)),
        ("getUIImage", NativeFunction::from_copy_closure(text_ui_image)),
    ];
    for (name, function) in methods {
        object
            .set(
                JsString::from(name),
                FunctionObjectBuilder::new(ctx.realm(), function)
                    .name(JsString::from(name))
                    .length(0)
                    .build(),
                false,
                ctx,
            )
            .map_err(|error| anyhow!("srpgstudio draw: TextUI.{name}: {error}"))?;
    }
    let ui_image = match ui_picture {
        Some(picture) => graphics_picture(ctx, picture)?,
        None => JsValue::null(),
    };
    for (key, value) in [
        ("__color", JsValue::from(f64::from(record.color_rgb()))),
        ("__ui_image", ui_image),
    ] {
        object
            .define_property_or_throw(
                JsString::from(key),
                boa_engine::property::PropertyDescriptor::builder()
                    .value(value)
                    .writable(false)
                    .enumerable(false)
                    .configurable(false),
                ctx,
            )
            .map_err(|error| anyhow!("srpgstudio draw: TextUI {key}: {error}"))?;
    }
    Ok(object.into())
}

fn text_ui_field(this: &JsValue, key: &str, ctx: &mut Context) -> JsResult<JsValue> {
    let Some(object) = this.as_object() else {
        return Err(throw(
            "srpgstudio draw: a TextUI method was invoked without its receiver",
        ));
    };
    object
        .get(JsString::from(key), ctx)
        .map_err(|_| throw("srpgstudio draw: a TextUI method lost its record"))
}

/// `textui.getColor()`: the loader-swapped record colour.
fn text_ui_color(this: &JsValue, _args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    text_ui_field(this, "__color", ctx)
}

/// `textui.getFont()`: the project font record is unread, so the port answers a
/// documented default font object instead of a decoded one.
///
/// The native handler is the interface at TextUI record `+0x2C`
/// (`IScriptInteropTextUI.getFont`); its record field (`+0x14`) and the project
/// font list are unread. The frame only needs a font with a face and a pixel
/// size to build a `Visual::Text`, so the port uses the engine's default text
/// size (16 px) and a fixed face label; the gap is registered under
/// `project UI`. The label is not a host face: the draw commit
/// resolves it through the host font library and draws with the host `default`
/// after a logged substitution when it is unpublished (`resolve_text_face`).
fn text_ui_font(_this: &JsValue, _args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let object = JsObject::with_object_proto(ctx.intrinsics());
    object
        .set(
            JsString::from("name"),
            JsValue::from(JsString::from("srpg-default")),
            false,
            ctx,
        )
        .map_err(|error| throw(format!("srpgstudio draw: TextUI.getFont: {error}")))?;
    object
        .set(
            JsString::from("size"),
            JsValue::from(16.0),
            false,
            ctx,
        )
        .map_err(|error| throw(format!("srpgstudio draw: TextUI.getFont: {error}")))?;
    let get_name = FunctionObjectBuilder::new(
        ctx.realm(),
        NativeFunction::from_copy_closure(|_this, _args, _ctx| {
            Ok(JsValue::from(JsString::from("srpg-default")))
        }),
    )
    .name(JsString::from("getName"))
    .length(0)
    .build();
    let get_size = FunctionObjectBuilder::new(
        ctx.realm(),
        NativeFunction::from_copy_closure(|_this, _args, _ctx| Ok(JsValue::from(16.0))),
    )
    .name(JsString::from("getSize"))
    .length(0)
    .build();
    let _ = object.set(JsString::from("getName"), get_name, false, ctx);
    let _ = object.set(JsString::from("getSize"), get_size, false, ctx);
    Ok(object.into())
}

/// `textui.getUIImage()`: answers the resolved `Picture` when `ProjectGraphics`
/// carries the record referenced by `(record.image, record.option)`, or `null`
/// when unmatched.
fn text_ui_image(this: &JsValue, _args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    text_ui_field(this, "__ui_image", ctx)
}

/// Build the picture object `root.queryUI`/`getUIImage` answer from a graphics
/// record.
///
/// The record resolves against the installed picture provider
/// ([`picture::resolve_graphics_record`]); a resolved picture builds
/// [`resolved_picture_object`] with its real decoded size and payload. A
/// record no source backs keeps the record name and answers zero size,
/// drawing nothing (or refusing by name when a provider is installed) instead
/// of the old 160x160 window-skin placeholder.
pub fn graphics_picture(
    ctx: &mut Context,
    record: &crate::project::GraphicsRecord,
) -> Result<JsValue> {
    match picture::resolve_graphics_record(record)? {
        Some(resolved) => resolved_picture_object(ctx, resolved),
        None => picture_shell_object(ctx, record.name.clone(), None),
    }
}

/// Build the drawable `Picture` object of one resolved picture.
///
/// The picture is registered under a token so the JavaScript methods can
/// answer `getName`/`getWidth`/`getHeight` and append `Op::Picture` without
/// capturing an `Rc`; the real decoded size is exposed to the script.
pub fn resolved_picture_object(
    ctx: &mut Context,
    resolved: Arc<picture::ResolvedPicture>,
) -> Result<JsValue> {
    let token = picture::register_picture(Arc::clone(&resolved));
    picture_shell_object(
        ctx,
        resolved.name.clone(),
        Some((token, resolved.width, resolved.height)),
    )
}

/// Build one Picture shell: the shared methods plus the hidden fields the
/// native methods read.
fn picture_shell_object(
    ctx: &mut Context,
    name: String,
    resolved: Option<(u32, u32, u32)>,
) -> Result<JsValue> {
    let object = JsObject::with_object_proto(ctx.intrinsics());
    let methods: [(&str, NativeFunction); 8] = [
        ("getName", NativeFunction::from_copy_closure(picture_js_name)),
        ("getWidth", NativeFunction::from_copy_closure(picture_js_width)),
        ("getHeight", NativeFunction::from_copy_closure(picture_js_height)),
        ("draw", NativeFunction::from_copy_closure(picture_js_draw)),
        (
            "drawStretch",
            NativeFunction::from_copy_closure(picture_js_draw_stretch),
        ),
        (
            "drawParts",
            NativeFunction::from_copy_closure(picture_js_draw_parts),
        ),
        (
            "drawStretchParts",
            NativeFunction::from_copy_closure(picture_js_draw_stretch_parts),
        ),
        (
            "setAlpha",
            NativeFunction::from_copy_closure(picture_js_set_alpha),
        ),
    ];
    for (method, function) in methods {
        object
            .set(
                JsString::from(method),
                FunctionObjectBuilder::new(ctx.realm(), function)
                    .name(JsString::from(method))
                    .length(0)
                    .build(),
                false,
                ctx,
            )
            .map_err(|error| anyhow!("srpgstudio draw: Picture.{method}: {error}"))?;
    }
    let (token, width, height) = match resolved {
        Some((token, width, height)) => {
            (f64::from(token), f64::from(width), f64::from(height))
        }
        None => (-1.0, 0.0, 0.0),
    };
    for (key, value) in [
        ("__name", JsValue::from(JsString::from(name))),
        ("__width", JsValue::from(width)),
        ("__height", JsValue::from(height)),
        ("__picture", JsValue::from(token)),
    ] {
        object
            .define_property_or_throw(
                JsString::from(key),
                boa_engine::property::PropertyDescriptor::builder()
                    .value(value)
                    .writable(false)
                    .enumerable(false)
                    .configurable(false),
                ctx,
            )
            .map_err(|error| anyhow!("srpgstudio draw: Picture.{key}: {error}"))?;
    }
    object
        .define_property_or_throw(
            JsString::from("__alpha"),
            boa_engine::property::PropertyDescriptor::builder()
                .value(JsValue::from(255.0))
                .writable(true)
                .enumerable(false)
                .configurable(false),
            ctx,
        )
        .map_err(|error| anyhow!("srpgstudio draw: Picture.__alpha: {error}"))?;
    Ok(object.into())
}

fn picture_js_field(this: &JsValue, key: &str, ctx: &mut Context) -> JsResult<JsValue> {
    let Some(object) = this.as_object() else {
        return Err(throw(
            "srpgstudio draw: a Picture method was invoked without its receiver",
        ));
    };
    object
        .get(JsString::from(key), ctx)
        .map_err(|_| throw("srpgstudio draw: a Picture method lost its record"))
}

/// `Picture.getName()`: the resolved record name (or the graphics record's
/// name when the record is unbacked).
fn picture_js_name(this: &JsValue, _args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    picture_js_field(this, "__name", ctx)
}

fn picture_js_width(this: &JsValue, _args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    picture_js_field(this, "__width", ctx)
}

fn picture_js_height(this: &JsValue, _args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    picture_js_field(this, "__height", ctx)
}

fn picture_js_alpha(this: &JsValue, ctx: &mut Context) -> JsResult<u8> {
    let value = picture_js_field(this, "__alpha", ctx)?
        .to_number(ctx)
        .unwrap_or(255.0);
    Ok(value.clamp(0.0, 255.0) as u8)
}

/// The resolved picture behind one Picture object.
fn picture_js_resolved(
    this: &JsValue,
    ctx: &mut Context,
) -> JsResult<Option<Arc<picture::ResolvedPicture>>> {
    let token = picture_js_field(this, "__picture", ctx)?
        .to_number(ctx)
        .unwrap_or(-1.0);
    if (0.0..=u32::MAX as f64).contains(&token) {
        if let Some(picture) = picture::lookup_picture(token as u32) {
            return Ok(Some(picture));
        }
    }
    if picture::provider_installed() {
        return Err(throw(
            "srpgstudio draw: a Picture has no resolved picture source for this graphics record",
        ));
    }
    Ok(None)
}

fn picture_js_push(
    picture: Arc<picture::ResolvedPicture>,
    source: Option<Rect>,
    bounds: Rect,
    alpha: u8,
) -> JsResult<()> {
    with_state(|state| {
        state.push(Op::Picture {
            picture,
            source,
            bounds,
            alpha,
        })
    })
    .map_err(|error| throw(format!("srpgstudio draw: {error:#}")))
}

/// Check one source rect inside the picture and build it.
fn picture_source_rect(
    method: &str,
    picture: &picture::ResolvedPicture,
    sx: i32,
    sy: i32,
    sw: i32,
    sh: i32,
) -> JsResult<Rect> {
    if sw <= 0 || sh <= 0 {
        return Err(throw(format!(
            "srpgstudio draw: {method} takes a positive source size, got {sw}x{sh}"
        )));
    }
    let inside = sx >= 0
        && sy >= 0
        && i64::from(sx) + i64::from(sw) <= i64::from(picture.width)
        && i64::from(sy) + i64::from(sh) <= i64::from(picture.height);
    if !inside {
        return Err(throw(format!(
            "srpgstudio draw: {method} source ({sx}, {sy}, {sw}, {sh}) lies outside the \
             {}x{} picture",
            picture.width, picture.height
        )));
    }
    Ok(Rect {
        x: sx,
        y: sy,
        width: sw as u32,
        height: sh as u32,
    })
}

fn picture_js_draw(this: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let method = "Picture.draw";
    let x = int_arg(args, 0, method, ctx)?;
    let y = int_arg(args, 1, method, ctx)?;
    let Some(picture) = picture_js_resolved(this, ctx)? else {
        return Ok(JsValue::undefined());
    };
    if picture.width == 0 || picture.height == 0 {
        return Err(throw(format!(
            "srpgstudio draw: {method} has a picture without a positive size"
        )));
    }
    let alpha = picture_js_alpha(this, ctx)?;
    let bounds = Rect {
        x,
        y,
        width: picture.width,
        height: picture.height,
    };
    picture_js_push(picture, None, bounds, alpha)?;
    Ok(JsValue::undefined())
}

fn picture_js_draw_stretch(
    this: &JsValue,
    args: &[JsValue],
    ctx: &mut Context,
) -> JsResult<JsValue> {
    let method = "Picture.drawStretch";
    let x = int_arg(args, 0, method, ctx)?;
    let y = int_arg(args, 1, method, ctx)?;
    let width = int_arg(args, 2, method, ctx)?;
    let height = int_arg(args, 3, method, ctx)?;
    if width <= 0 || height <= 0 {
        return Err(throw(format!(
            "srpgstudio draw: {method} takes a positive target size, got {width}x{height}"
        )));
    }
    let Some(picture) = picture_js_resolved(this, ctx)? else {
        return Ok(JsValue::undefined());
    };
    let alpha = picture_js_alpha(this, ctx)?;
    let bounds = Rect {
        x,
        y,
        width: width as u32,
        height: height as u32,
    };
    picture_js_push(picture, None, bounds, alpha)?;
    Ok(JsValue::undefined())
}

fn picture_js_draw_parts(
    this: &JsValue,
    args: &[JsValue],
    ctx: &mut Context,
) -> JsResult<JsValue> {
    let method = "Picture.drawParts";
    let x = int_arg(args, 0, method, ctx)?;
    let y = int_arg(args, 1, method, ctx)?;
    let sx = int_arg(args, 2, method, ctx)?;
    let sy = int_arg(args, 3, method, ctx)?;
    let sw = int_arg(args, 4, method, ctx)?;
    let sh = int_arg(args, 5, method, ctx)?;
    let Some(picture) = picture_js_resolved(this, ctx)? else {
        return Ok(JsValue::undefined());
    };
    let source = picture_source_rect(method, &picture, sx, sy, sw, sh)?;
    let alpha = picture_js_alpha(this, ctx)?;
    let bounds = Rect {
        x,
        y,
        width: source.width,
        height: source.height,
    };
    picture_js_push(picture, Some(source), bounds, alpha)?;
    Ok(JsValue::undefined())
}

fn picture_js_draw_stretch_parts(
    this: &JsValue,
    args: &[JsValue],
    ctx: &mut Context,
) -> JsResult<JsValue> {
    let method = "Picture.drawStretchParts";
    let x = int_arg(args, 0, method, ctx)?;
    let y = int_arg(args, 1, method, ctx)?;
    let width = int_arg(args, 2, method, ctx)?;
    let height = int_arg(args, 3, method, ctx)?;
    if width <= 0 || height <= 0 {
        return Err(throw(format!(
            "srpgstudio draw: {method} takes a positive target size, got {width}x{height}"
        )));
    }
    let sx = int_arg(args, 4, method, ctx)?;
    let sy = int_arg(args, 5, method, ctx)?;
    let sw = int_arg(args, 6, method, ctx)?;
    let sh = int_arg(args, 7, method, ctx)?;
    let Some(picture) = picture_js_resolved(this, ctx)? else {
        return Ok(JsValue::undefined());
    };
    let source = picture_source_rect(method, &picture, sx, sy, sw, sh)?;
    let alpha = picture_js_alpha(this, ctx)?;
    let bounds = Rect {
        x,
        y,
        width: width as u32,
        height: height as u32,
    };
    picture_js_push(picture, Some(source), bounds, alpha)?;
    Ok(JsValue::undefined())
}

fn picture_js_set_alpha(
    this: &JsValue,
    args: &[JsValue],
    ctx: &mut Context,
) -> JsResult<JsValue> {
    let alpha = number_arg(args, 0, "Picture.setAlpha", ctx)?;
    let Some(object) = this.as_object() else {
        return Err(throw(
            "srpgstudio draw: Picture.setAlpha was invoked without its receiver",
        ));
    };
    object
        .set(
            JsString::from("__alpha"),
            JsValue::from(alpha.clamp(0.0, 255.0)),
            false,
            ctx,
        )
        .map_err(|error| throw(format!("srpgstudio draw: Picture.setAlpha: {error}")))?;
    Ok(JsValue::undefined())
}
