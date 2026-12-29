// SPDX-License-Identifier: MIT
//! The rewritten title menu (design §02.10.8, 02.10h).
//!
//! **rewritten title scene — not a restoration, and the delivery's documented
//! fallback.** The retail `title` body is measured (label 4, code 0xefa–0xf48:
//! the marker, `#museum_cg_rate`/`#museum_st_rate` reset to 0, `#day` reset to
//! -1, the `title` name stage and the `0x37`), and it carries no `0x33` select
//! option and no `0x1d` line, so the title menu is not script-provided. The
//! engine's title UI (`title` entry 0x417680) sits in the packed image and is
//! not readable (design §02.10.8), so nothing here is a reconstruction: what
//! the shipped data supports is the item set and the background, and the
//! adapter defines the rest. A copy whose `title`
//! body did carry a surface stops by name at the handoff instead of being
//! masked by this menu ([`crate::entry::SceneManager::on_handoff`]).
//!
//! What the shipped data does support:
//!
//! - the six menu items are the readable `Graphics.bsa` entries
//!   `system/title/title_menu_{start,load,config,museum,opening,quit}.bsg`
//!   (present in the retail index in that order; the item order below is the
//!   archive index order);
//! - the background is `system/title/title_base.bsg` (1,597,080 B,
//!   `BSS-Graphics` header ✅), decoded with [`decode_bsg`] (layer containers
//!   split by [`composition_parts`]) and drawn through the shared
//!   `Visual::Sprite` after `HostServices::publish_image_resource`;
//! - the menu captions are the adapter's own string table (开始/读取/设置/
//!   博物馆/开场/退出): the `bsxx.dat` text pool has zero exact matches for
//!   them, so the captions are not passed off as script text. They are plain
//!   adapter text through the shared `TextRun`/`SIMPLE_TEXT_LAYOUT` (the 09
//!   overlay seam), never a private renderer.
//! - pointer hit-testing (`title_hit.bsg`) is not established ⚠️, so the
//!   pointer is not consumed; the button bitmaps are evidence for the item
//!   set only and are not drawn.
//!
//! Input is the shared `InputFrame` with `buttons::{UP, DOWN, LEFT, RIGHT,
//! ENTER, ESCAPE, CTRL}`: UP/LEFT move the cursor to the previous item,
//! DOWN/RIGHT to the next (cyclically), confirm activates the item, and
//! ESCAPE/CTRL cancel (reset the cursor, clear the diagnostic and drop a
//! listed slot). The native key table beyond `boot.lua`'s four key constants
//! is unreadable, so this mapping is the adapter's own.
//!
//! ## All six items are served (07.4)
//!
//! The title body's measured absence of a script surface means no item could
//! `0x03` into an engine label, so every action is defined here and none is a
//! named dead item:
//!
//! - 开始 resumes the measured continuation (`SceneManager::start_game`);
//! - 读取 lists and loads the rewritten save store;
//! - 设置 opens the adapter's **declared** settings overlay over BGM/SE/voice
//!   gain and text speed ([`crate::config`]); the gain rows submit
//!   `Command::SetAudioGain` on the shared channels and the values persist in
//!   `bishop/config/settings.json`; the layout panel is parsed from
//!   `system_config_ex.layout` when the copy mounts `data/define.bsa`
//!   ([`crate::layout::publish_panel`]);
//! - 博物馆 shows the measured museum counters (`#museum_cg_rate`,
//!   `#museum_st_rate`, `@museum_state`) and the unlocked CG slot indices. No
//!   CG name catalog is decoded, so the entries are numbered, not named;
//! - 开场 enters the script's own `opening` label through the scene manager;
//!   `data/movie/op.mpg` itself stays the entry handoff's named skip;
//! - 退出 reports [`TitleEvent::Quit`] and the adapter halts the session.
//!
//! ## System SE (07.1, declared)
//!
//! The rewritten menu gives input feedback through the shipped `sesys.bsa`
//! system sounds (`check.ogg`/`done.ogg`/`cancel.ogg`) as shared
//! `Command::PlayAudio` on the SE channel. The four `sesys.bsa` entry names are
//! measured; which one the retail title UI used for which event is not (the
//! title UI is inside the packed image), so the move/confirm/cancel assignment
//! is the adapter's decision, labelled as such. A missing sound records one
//! decorative diagnostic and the menu continues.
//!
//! Failure stays visible: a missing background/menu asset is a decorative
//! diagnostic (the text menu continues, ⊘ silent empty panel), an unreadable
//! settings file/panel is a visible settings hint, and the scene changes only
//! on the item the player confirmed.

use crate::archive::{BsaArchive, composition_parts};
use crate::audio::{FULL_GAIN, SE_CHANNEL};
use crate::config;
use crate::image::{BSS_COMPOSITION_SIGNATURE, decode_bsg};
use crate::layout;
use crate::vm::{CANVAS, TEXT_FACE};
use anyhow::{Context, Result, ensure};
use crysirror_core::image_processing::RgbaImage;
use crysirror_core::path::{Mount, VfsPath};
use crysirror_core::service::{
    AssetReader, HostServices, InputFrame, MemoryAssetReader, SIMPLE_TEXT_LAYOUT, buttons,
};
use crysirror_core::state::{
    AudioVoice, ClientId, Color, Command, Rect, Sprite, TextRun, Visual, VisualNode,
};
use crysirror_resource::DecodeContext;
use std::collections::BTreeSet;
use std::sync::Arc;

/// The graphics volume the title assets live in (asset-root relative).
pub const GRAPHICS_ARCHIVE: &str = "data/Graphics.bsa";
/// The volume that carries the `.layout` documents and frame playlists.
pub const CONFIG_ARCHIVE: &str = "data/define.bsa";
/// The settings layout document (met by the settings overlay when mounted).
pub const CONFIG_LAYOUT_ASSET: &str = "system_config_ex.layout";
/// The settings overlay's declared sibling playlist. The retail `define.bsa`
/// carries no such entry, so the lookup is a declared naming rule and its
/// absence is a visible hint, not a guessed animation.
pub const CONFIG_ANIMATION_ASSET: &str = "system_config_ex_anim_sc.txt";
/// Stem of the declared settings animation layer images
/// (`<stem>_<layer>.bsg`).
pub const CONFIG_ANIMATION_STEM: &str = "system_config_ex_anim_sc";
/// The title background entry (1,597,080 B in the retail index).
pub const BACKGROUND_ASSET: &str = "system/title/title_base.bsg";
/// The shipped `sesys.bsa` system sound the menu uses for a cursor move.
///
/// The entry names are measured; the event assignment is the adapter's own
/// (see the module docs).
pub const TITLE_MOVE_SE: &str = "check.ogg";
/// The system sound the menu uses for a confirm.
pub const TITLE_CONFIRM_SE: &str = "done.ogg";
/// The system sound the menu uses for a cancel.
pub const TITLE_CANCEL_SE: &str = "cancel.ogg";

/// The shared visual slots the title menu occupies.
pub const BACKGROUND_VISUAL_BASE: u32 = 0x00D1_0000;
pub const MENU_VISUAL_BASE: u32 = 0x00D1_0100;
/// The one diagnostic line: the title menu's own message and, after the game
/// stops, the adapter's `Blocked` message.
pub const DIAGNOSTIC_VISUAL_ID: u32 = 0x00D1_0200;
/// First shared visual id of the settings overlay (header, rows, hint).
pub const CONFIG_VISUAL_BASE: u32 = 0x00D1_0400;
/// The settings overlay's hint line.
pub const CONFIG_HINT_VISUAL_ID: u32 = 0x00D1_0405;
/// The museum view's text layer.
pub const MUSEUM_VISUAL_ID: u32 = 0x00D1_0500;

const BACKGROUND_IMAGE_ID: u32 = 0x00D1_1000;
const MENU_Z: i32 = 0x2000;
const BACKGROUND_Z: i32 = 0x1000;
const DIAGNOSTIC_Z: i32 = 0x3000;
const CONFIG_Z: i32 = 0x3400;
const MUSEUM_Z: i32 = 0x3400;
const MENU_X: i32 = 512;
const MENU_Y: i32 = 430;
const MENU_STEP: i32 = 44;
const MENU_BOUNDS: Rect = Rect {
    x: MENU_X,
    y: MENU_Y,
    width: 320,
    height: 40,
};
const MENU_SIZE_PX: u16 = 32;
const DIAGNOSTIC_BOUNDS: Rect = Rect {
    x: 64,
    y: 640,
    width: 896,
    height: 60,
};
const DIAGNOSTIC_SIZE_PX: u16 = 24;
const CONFIG_HEADER_BOUNDS: Rect = Rect {
    x: 64,
    y: 64,
    width: 896,
    height: 48,
};
const CONFIG_ROW_BOUNDS: Rect = Rect {
    x: 96,
    y: 140,
    width: 832,
    height: 44,
};
const CONFIG_ROW_STEP: i32 = 52;
const CONFIG_HINT_BOUNDS: Rect = Rect {
    x: 64,
    y: 680,
    width: 896,
    height: 56,
};
const CONFIG_SIZE_PX: u16 = 28;
const MUSEUM_BOUNDS: Rect = Rect {
    x: 64,
    y: 64,
    width: 896,
    height: 620,
};
const MUSEUM_SIZE_PX: u16 = 26;
/// Largest number of unlocked CG slot indices the museum view lists.
const MUSEUM_MAX_CG_ROWS: i32 = 16;
const NORMAL_COLOR: Color = Color([0xFF, 0xFF, 0xFF, 0xFF]);
const HIGHLIGHT_COLOR: Color = Color([0xFF, 0xE0, 0x60, 0xFF]);
const DIAGNOSTIC_COLOR: Color = Color([0xFF, 0xA0, 0x50, 0xFF]);
const CONFIG_HINT_COLOR: Color = Color([0xFF, 0xC0, 0x80, 0xFF]);
const CURSOR: &str = "▶ ";
const NO_CURSOR: &str = "  ";

/// What one menu item does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MenuAction {
    Start,
    Load,
    Config,
    Museum,
    Opening,
    Quit,
}

/// One title menu item. `asset` is the readable `Graphics.bsa` entry that
/// names the item (evidence for the item set, not a drawn bitmap); `caption`
/// is the adapter's string table entry.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MenuItem {
    pub asset: &'static str,
    pub caption: &'static str,
    pub action: MenuAction,
}

/// The six items, in the retail `Graphics.bsa` index order.
pub const MENU: [MenuItem; 6] = [
    MenuItem {
        asset: "system/title/title_menu_start.bsg",
        caption: "开始",
        action: MenuAction::Start,
    },
    MenuItem {
        asset: "system/title/title_menu_load.bsg",
        caption: "读取",
        action: MenuAction::Load,
    },
    MenuItem {
        asset: "system/title/title_menu_config.bsg",
        caption: "设置",
        action: MenuAction::Config,
    },
    MenuItem {
        asset: "system/title/title_menu_museum.bsg",
        caption: "博物馆",
        action: MenuAction::Museum,
    },
    MenuItem {
        asset: "system/title/title_menu_opening.bsg",
        caption: "开场",
        action: MenuAction::Opening,
    },
    MenuItem {
        asset: "system/title/title_menu_quit.bsg",
        caption: "退出",
        action: MenuAction::Quit,
    },
];

/// The event one menu tick reports to the scene manager.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TitleEvent {
    Idle,
    /// 开始 confirmed: the caller enters the Game scene at `prologue`.
    Start,
    /// 读取 confirmed on a listed slot: the caller loads the rewritten save
    /// and hands the scene to `Game` (design §02.10.10).
    Load,
    /// 开场 confirmed: the caller enters the script's `opening` label.
    Opening,
    /// 退出 confirmed: the caller halts the session.
    Quit,
}

/// The measured museum counters the museum view shows.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct MuseumReading {
    pub cg_rate: Option<i32>,
    pub st_rate: Option<i32>,
    pub museum_state: Option<i32>,
}

/// Which shared mixer channels currently hold a voice. The settings overlay
/// submits `SetAudioGain` only on a live channel; the shared scene model
/// refuses a gain on an absent voice (`Error::NotFound`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ChannelLiveness {
    pub bgm: bool,
    pub se: bool,
    pub voice: bool,
}

impl ChannelLiveness {
    fn live(self, row: usize) -> bool {
        match row {
            config::ROW_BGM => self.bgm,
            config::ROW_SE => self.se,
            config::ROW_VOICE => self.voice,
            _ => false,
        }
    }
}

/// The title scene's modal overlay.
#[derive(Debug, Default)]
enum Overlay {
    #[default]
    None,
    Config(ConfigOverlay),
    Museum(MuseumView),
}

/// The title menu's live state.
#[derive(Debug, Default)]
pub struct TitleMenu {
    cursor: usize,
    prepared: bool,
    present: [bool; MENU.len()],
    background_layers: usize,
    diagnostic: Option<String>,
    /// The rewritten slot the 读取 item listed; a second confirm loads it.
    pending_load: Option<u32>,
    asset_diagnostics: Vec<String>,
    drawn_cursor: Option<usize>,
    drawn_diagnostic: Option<String>,
    /// The museum counters the adapter read from the script variables.
    museum: MuseumReading,
    /// The shared channels the adapter reports live this tick.
    live: ChannelLiveness,
    /// The settings or museum overlay, when open.
    overlay: Overlay,
    graphics_archive: Option<String>,
    config_archive: Option<String>,
}

impl TitleMenu {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn set_archives(&mut self, graphics: String, config: String) {
        self.graphics_archive = Some(graphics);
        self.config_archive = Some(config);
    }

    fn graphics_archive_path(&self) -> &str {
        self.graphics_archive.as_deref().unwrap_or(GRAPHICS_ARCHIVE)
    }

    fn config_archive_path(&self) -> &str {
        self.config_archive.as_deref().unwrap_or(CONFIG_ARCHIVE)
    }

    pub fn cursor(&self) -> usize {
        self.cursor
    }

    /// The visible named diagnostic (a refused load or asset reason), if any.
    pub fn diagnostic(&self) -> Option<&str> {
        self.diagnostic.as_deref()
    }

    /// Decorative asset diagnostics (missing/unreadable title assets): the
    /// text menu continues, the miss is recorded once.
    pub fn asset_diagnostics(&self) -> &[String] {
        &self.asset_diagnostics
    }

    /// Whether the item's `Graphics.bsa` entry was readable at prepare time.
    pub fn item_present(&self, index: usize) -> Option<bool> {
        self.present.get(index).copied()
    }

    /// The listed 读取 slot, if the item has listed one and awaits confirm.
    pub fn pending_load(&self) -> Option<u32> {
        self.pending_load
    }

    /// Takes the listed 读取 slot for the adapter's load (design §02.10.10).
    pub fn take_pending_load(&mut self) -> Option<u32> {
        self.pending_load.take()
    }

    /// Draws the adapter's own diagnostic (a load failure stays visible in the
    /// Title scene instead of killing the session).
    pub fn set_diagnostic(&mut self, message: String) {
        self.diagnostic = Some(message);
    }

    /// Restores the title selection a rewritten save carries.
    pub fn set_cursor(&mut self, cursor: usize) -> Result<()> {
        if cursor >= MENU.len() {
            anyhow::bail!(
                "Bishop rewritten save title selection {cursor} is outside the {}-item title \
                 menu",
                MENU.len()
            );
        }
        self.cursor = cursor;
        Ok(())
    }

    /// Installs the museum counters the adapter read this tick (the menu has
    /// no machine of its own).
    pub fn set_museum_reading(&mut self, reading: MuseumReading) {
        self.museum = reading;
    }

    /// Installs the shared-channel liveness the adapter observed this tick.
    pub fn set_channel_liveness(&mut self, live: ChannelLiveness) {
        self.live = live;
    }

    /// The open overlay's name, for diagnostics.
    pub fn overlay_name(&self) -> &'static str {
        match &self.overlay {
            Overlay::None => "none",
            Overlay::Config(_) => "config",
            Overlay::Museum(_) => "museum",
        }
    }

    /// The settings the open overlay carries, for diagnostics.
    pub fn config_settings(&self) -> Option<config::Settings> {
        match &self.overlay {
            Overlay::Config(config) => Some(config.settings),
            _ => None,
        }
    }

    /// One owner tick: prepare once, route the input to the open overlay or
    /// the menu, activate the item, draw the changed layers.
    pub fn tick(
        &mut self,
        client: ClientId,
        input: InputFrame,
        host: &mut dyn HostServices,
    ) -> Result<TitleEvent> {
        if !self.prepared {
            self.prepare(client, host)?;
        }
        let now = host.now_ms();
        let pressed = input.buttons_pressed;

        // An open overlay eats the frame; the menu cursor and the machine stay
        // where they were.
        if !matches!(self.overlay, Overlay::None) {
            let live = self.live;
            let closed = match &mut self.overlay {
                Overlay::Config(config) => config.tick(client, input, host, live, now)?,
                Overlay::Museum(museum) => museum.tick(client, input, host)?,
                Overlay::None => false,
            };
            if closed {
                self.overlay = Overlay::None;
                self.play_title_se(client, host, TITLE_CANCEL_SE)?;
            }
            return Ok(TitleEvent::Idle);
        }

        let previous = pressed & (buttons::UP | buttons::LEFT) != 0;
        let next = pressed & (buttons::DOWN | buttons::RIGHT) != 0;
        if previous || next {
            // Moving the cursor abandons a listed slot: the next confirm lists
            // again from the save store.
            self.pending_load = None;
        }
        if previous {
            self.cursor = (self.cursor + MENU.len() - 1) % MENU.len();
        }
        if next {
            self.cursor = (self.cursor + 1) % MENU.len();
        }
        if previous || next {
            self.play_title_se(client, host, TITLE_MOVE_SE)?;
        }
        let mut event = TitleEvent::Idle;
        if pressed & buttons::ENTER != 0 {
            self.play_title_se(client, host, TITLE_CONFIRM_SE)?;
            let item = MENU[self.cursor];
            match item.action {
                MenuAction::Start => event = TitleEvent::Start,
                MenuAction::Load => {
                    if self.list_or_load(client, host)? {
                        event = TitleEvent::Load;
                    }
                }
                MenuAction::Config => {
                    self.diagnostic = None;
                    self.overlay = Overlay::Config(ConfigOverlay::open(
                        client,
                        host,
                        self.config_archive_path(),
                    )?);
                    if let Overlay::Config(config) = &mut self.overlay {
                        config.draw(client, host)?;
                    }
                }
                MenuAction::Museum => {
                    self.diagnostic = None;
                    self.overlay = Overlay::Museum(MuseumView::open(self.museum));
                    if let Overlay::Museum(museum) = &mut self.overlay {
                        museum.draw(client, host)?;
                    }
                }
                MenuAction::Opening => event = TitleEvent::Opening,
                MenuAction::Quit => event = TitleEvent::Quit,
            }
        }
        if pressed & (buttons::ESCAPE | buttons::CTRL) != 0 {
            self.play_title_se(client, host, TITLE_CANCEL_SE)?;
            self.cursor = 0;
            self.diagnostic = None;
            self.pending_load = None;
        }
        self.redraw(client, host)?;
        Ok(event)
    }

    /// Plays one shipped system sound on the shared SE channel.
    ///
    /// A sound the copy does not mount is a decorative miss: it is recorded
    /// once in [`asset_diagnostics`](Self::asset_diagnostics) and the menu
    /// keeps working. The four `sesys.bsa` names are measured; the event
    /// assignment is the adapter's declared choice.
    fn play_title_se(
        &mut self,
        client: ClientId,
        host: &mut dyn HostServices,
        name: &'static str,
    ) -> Result<()> {
        let asset = VfsPath::new(Mount::Asset, name)?;
        let exists = host.read(client, &asset).is_ok();
        if !exists {
            let note = format!(
                "title SE `{name}` is not in the mounted audio volumes (`data/sesys.bsa` carries \
                 achievement/cancel/check/done); the rewritten menu continues without it"
            );
            if !self.asset_diagnostics.iter().any(|known| known == &note) {
                self.asset_diagnostics.push(note);
            }
            return Ok(());
        }
        host.submit(
            client,
            &[Command::PlayAudio {
                channel: SE_CHANNEL,
                voice: AudioVoice {
                    asset,
                    looping: false,
                    gain_milli: FULL_GAIN,
                },
            }],
        )
        .context("Bishop title menu SE")?;
        Ok(())
    }

    /// The 读取 item: list the first rewritten save, or confirm the listed one.
    ///
    /// Returns true when the listed slot is confirmed and the adapter should
    /// load it. A missing save, an unreadable store or a corrupt slot stays a
    /// visible diagnostic in the Title scene; nothing is loaded silently and
    /// the session is not killed (design §02.10.10.3). The listing itself does
    /// not parse the slot, so a corrupt file is still listed and fails by name
    /// on load.
    fn list_or_load(&mut self, client: ClientId, host: &mut dyn HostServices) -> Result<bool> {
        if self.pending_load.is_some() {
            return Ok(true);
        }
        match crate::save::first_session_slot(host, client) {
            Ok(Some(slot)) => {
                self.pending_load = Some(slot);
                self.diagnostic = Some(format!(
                    "读取: rewritten save slot no{slot:03} listed; confirm to load, cancel to \
                     return"
                ));
                Ok(false)
            }
            Ok(None) => {
                self.diagnostic = Some(format!(
                    "读取: no rewritten save under `{}/` on the client Save mount; nothing to load",
                    crate::save::REWRITE_DIR
                ));
                Ok(false)
            }
            Err(error) => {
                self.diagnostic = Some(format!(
                    "读取: the rewritten save store cannot be read: {error:#}"
                ));
                Ok(false)
            }
        }
    }

    /// Removes the title layers (the scene left `Title`). The next
    /// [`TitleMenu::tick`] re-prepares from scratch. An open overlay is closed
    /// first, so its layers and settings commit are not leaked.
    pub fn hide(&mut self, client: ClientId, host: &mut dyn HostServices) -> Result<()> {
        self.close_overlay(client, host)?;
        let mut commands: Vec<Command> = (0..self.background_layers)
            .map(|layer| Command::RemoveVisual {
                id: BACKGROUND_VISUAL_BASE + layer as u32,
            })
            .collect();
        commands.extend((0..MENU.len()).map(|index| Command::RemoveVisual {
            id: MENU_VISUAL_BASE + index as u32,
        }));
        commands.push(Command::RemoveVisual {
            id: DIAGNOSTIC_VISUAL_ID,
        });
        host.submit(client, &commands)
            .context("Bishop title menu removes its layers")?;
        self.prepared = false;
        self.background_layers = 0;
        self.present = [false; MENU.len()];
        self.diagnostic = None;
        self.pending_load = None;
        self.drawn_cursor = None;
        self.drawn_diagnostic = None;
        Ok(())
    }

    /// Closes an open overlay, committing the settings it carries.
    fn close_overlay(&mut self, client: ClientId, host: &mut dyn HostServices) -> Result<()> {
        match std::mem::replace(&mut self.overlay, Overlay::None) {
            Overlay::None => Ok(()),
            Overlay::Config(mut config) => config.close(client, host),
            Overlay::Museum(mut museum) => museum.close(client, host),
        }
    }

    /// Reads `Graphics.bsa` once: the item set, and the decoded background
    /// layers published through the shared image surface.
    fn prepare(&mut self, client: ClientId, host: &mut dyn HostServices) -> Result<()> {
        self.prepared = true;
        let graphics_archive = self.graphics_archive_path().to_owned();
        let archive = match open_graphics(client, host, &graphics_archive) {
            Ok(archive) => archive,
            Err(error) => {
                self.asset_diagnostics.push(format!(
                    "title assets: `{graphics_archive}` cannot be read: {error:#}; the text menu \
                     continues"
                ));
                return Ok(());
            }
        };
        for (index, item) in MENU.iter().enumerate() {
            self.present[index] = archive.entry(item.asset).is_some();
            if !self.present[index] {
                self.asset_diagnostics.push(format!(
                    "title menu item `{}`: `{}` is not in the `{graphics_archive}` index; the \
                     text item stays (decorative)",
                    item.caption, item.asset
                ));
            }
        }
        let mut commands = Vec::new();
        match self.read_background(client, &archive, host) {
            Ok(mut layers) => {
                self.background_layers = layers.len();
                commands.append(&mut layers);
            }
            Err(error) => self.asset_diagnostics.push(format!(
                "title background `{BACKGROUND_ASSET}`: {error:#}; the text menu continues \
                 (decorative)"
            )),
        }
        if !commands.is_empty() {
            host.submit(client, &commands)
                .context("Bishop title menu shows its background")?;
        }
        Ok(())
    }

    /// Decodes the background (splitting a `BSS-Composition` container) and
    /// publishes each layer as a shared image resource.
    fn read_background(
        &self,
        client: ClientId,
        archive: &BsaArchive,
        host: &mut dyn HostServices,
    ) -> Result<Vec<Command>> {
        let bytes = archive
            .read(BACKGROUND_ASSET)
            .with_context(|| format!("cannot read `{BACKGROUND_ASSET}`"))?;
        let parts = if bytes.starts_with(BSS_COMPOSITION_SIGNATURE) {
            composition_parts(&bytes).context("title background composition layers")?
        } else {
            vec![0..bytes.len()]
        };
        let canvas = Rect {
            x: 0,
            y: 0,
            width: CANVAS[0],
            height: CANVAS[1],
        };
        let mut commands = Vec::with_capacity(parts.len());
        for (layer, range) in parts.iter().enumerate() {
            let surface = decode_bsg(&bytes[range.clone()])
                .with_context(|| format!("title background layer {layer}"))?;
            surface.validate()?;
            let image = RgbaImage::new(
                client,
                [surface.width, surface.height],
                Arc::from(surface.rgba),
            )?;
            let published = host
                .publish_image_resource(
                    client,
                    BACKGROUND_IMAGE_ID + layer as u32,
                    Arc::new(image),
                )
                .with_context(|| format!("title background layer {layer} publication"))?;
            commands.push(Command::PutVisual {
                id: BACKGROUND_VISUAL_BASE + layer as u32,
                node: VisualNode {
                    z: BACKGROUND_Z + layer as i32,
                    visual: Visual::Sprite(Sprite {
                        asset: published.path,
                        bounds: canvas,
                        tint: Color([0xFF, 0xFF, 0xFF, 0xFF]),
                    }),
                },
            });
        }
        Ok(commands)
    }

    /// Draws the six text items and the diagnostic line when they changed.
    fn redraw(&mut self, client: ClientId, host: &mut dyn HostServices) -> Result<()> {
        if self.drawn_cursor == Some(self.cursor) && self.drawn_diagnostic == self.diagnostic {
            return Ok(());
        }
        let mut commands = Vec::with_capacity(MENU.len() + 1);
        for (index, item) in MENU.iter().enumerate() {
            let selected = index == self.cursor;
            commands.push(Command::PutVisual {
                id: MENU_VISUAL_BASE + index as u32,
                node: VisualNode {
                    z: MENU_Z,
                    visual: Visual::Text(TextRun {
                        text: format!(
                            "{}{}",
                            if selected { CURSOR } else { NO_CURSOR },
                            item.caption
                        ),
                        font: TEXT_FACE.to_owned(),
                        size_px: MENU_SIZE_PX,
                        bounds: Rect {
                            y: MENU_BOUNDS.y + index as i32 * MENU_STEP,
                            ..MENU_BOUNDS
                        },
                        color: if selected {
                            HIGHLIGHT_COLOR
                        } else {
                            NORMAL_COLOR
                        },
                        layout_profile: SIMPLE_TEXT_LAYOUT.to_owned(),
                    }),
                },
            });
        }
        match &self.diagnostic {
            Some(message) => commands.push(Command::PutVisual {
                id: DIAGNOSTIC_VISUAL_ID,
                node: VisualNode {
                    z: DIAGNOSTIC_Z,
                    visual: Visual::Text(TextRun {
                        text: message.clone(),
                        font: TEXT_FACE.to_owned(),
                        size_px: DIAGNOSTIC_SIZE_PX,
                        bounds: DIAGNOSTIC_BOUNDS,
                        color: DIAGNOSTIC_COLOR,
                        layout_profile: SIMPLE_TEXT_LAYOUT.to_owned(),
                    }),
                },
            }),
            None if self.drawn_diagnostic.is_some() => commands.push(Command::RemoveVisual {
                id: DIAGNOSTIC_VISUAL_ID,
            }),
            None => {}
        }
        host.submit(client, &commands)
            .context("Bishop title menu draws its text layers")?;
        self.drawn_cursor = Some(self.cursor);
        self.drawn_diagnostic = self.diagnostic.clone();
        Ok(())
    }
}

/// The settings overlay (07.4): four rows over the adapter's declared
/// settings, a parsed `system_config_ex.layout` panel when the copy mounts
/// `data/define.bsa`, and the declared settings playlist when a copy carries
/// one.
#[derive(Debug)]
struct ConfigOverlay {
    settings: config::Settings,
    row: usize,
    panel: Option<layout::PublishedPanel>,
    animation: Option<layout::AnimationPlayer>,
    hint: Option<String>,
    last_tick_ms: u64,
    drawn: Option<(usize, config::Settings, Option<String>)>,
}

impl ConfigOverlay {
    fn open(client: ClientId, host: &mut dyn HostServices, config_archive: &str) -> Result<Self> {
        let now = host.now_ms();
        let mut notes: Vec<String> = Vec::new();
        let settings = match config::load(host, client) {
            Ok(settings) => settings,
            Err(error) => {
                notes.push(format!(
                    "设置: the saved settings cannot be read: {error:#}; defaults are in force"
                ));
                config::Settings::default()
            }
        };
        let mut panel = None;
        let mut animation = None;
        match open_define(client, host, config_archive) {
            Ok(Some(archive)) => {
                match archive.read(CONFIG_LAYOUT_ASSET) {
                    Ok(bytes) => match layout::Document::parse(&bytes) {
                        Ok(document) => match layout::publish_panel(
                            client,
                            host,
                            CONFIG_LAYOUT_ASSET,
                            &document,
                            Some(&archive),
                            layout::PANEL_VISUAL_BASE,
                            layout::PANEL_IMAGE_BASE,
                        ) {
                            Ok(published) => {
                                notes.extend(published.diagnostics.iter().cloned());
                                panel = Some(published);
                            }
                            Err(error) => notes.push(format!(
                                "设置: `{CONFIG_LAYOUT_ASSET}` cannot be published: {error:#}; \
                                 the text rows stay interactive"
                            )),
                        },
                        Err(error) => notes.push(format!(
                            "设置: `{CONFIG_LAYOUT_ASSET}` cannot be parsed: {error:#}; the text \
                             rows stay interactive"
                        )),
                    },
                    Err(error) => notes.push(format!(
                        "设置: `{config_archive}` carries no `{CONFIG_LAYOUT_ASSET}` ({error:#}); \
                         the text rows stay interactive"
                    )),
                }
                if let Ok(bytes) = archive.read(CONFIG_ANIMATION_ASSET) {
                    match start_config_animation(client, host, &archive, &bytes) {
                        Ok(player) => animation = Some(player),
                        Err(error) => notes.push(format!(
                            "设置: `{CONFIG_ANIMATION_ASSET}` cannot be played: {error:#}"
                        )),
                    }
                }
            }
            Ok(None) => notes.push(format!(
                "设置: `{config_archive}` is not mounted; the overlay uses its own text rows"
            )),
            Err(error) => notes.push(format!(
                "设置: `{config_archive}` cannot be read: {error:#}; the overlay uses its own text \
                 rows"
            )),
        }
        Ok(Self {
            settings,
            row: 0,
            panel,
            animation,
            hint: if notes.is_empty() {
                None
            } else {
                Some(notes.join("\n"))
            },
            last_tick_ms: now,
            drawn: None,
        })
    }

    /// One overlay tick: the declared playlist advances on the owner clock,
    /// directions move the row and step it, cancel closes and commits.
    fn tick(
        &mut self,
        client: ClientId,
        input: InputFrame,
        host: &mut dyn HostServices,
        live: ChannelLiveness,
        now: u64,
    ) -> Result<bool> {
        if let Some(animation) = &mut self.animation {
            let delta = now.saturating_sub(self.last_tick_ms);
            animation.advance(client, host, delta)?;
        }
        self.last_tick_ms = now;
        let pressed = input.buttons_pressed;
        if pressed & buttons::ESCAPE != 0 {
            self.close(client, host)?;
            return Ok(true);
        }
        let mut changed = false;
        if pressed & buttons::UP != 0 {
            self.row = (self.row + config::ROWS - 1) % config::ROWS;
            changed = true;
        }
        if pressed & buttons::DOWN != 0 {
            self.row = (self.row + 1) % config::ROWS;
            changed = true;
        }
        if pressed & buttons::LEFT != 0 {
            self.adjust(client, host, live, -1)?;
            changed = true;
        }
        if pressed & buttons::RIGHT != 0 {
            self.adjust(client, host, live, 1)?;
            changed = true;
        }
        if changed {
            self.draw(client, host)?;
        }
        Ok(false)
    }

    /// Steps the selected row and, for a gain row, applies the value to the
    /// shared channel when that channel is live. A channel with no voice
    /// keeps the saved value for its next start.
    fn adjust(
        &mut self,
        client: ClientId,
        host: &mut dyn HostServices,
        live: ChannelLiveness,
        direction: i32,
    ) -> Result<()> {
        let Some(current) = self.settings.value(self.row) else {
            return Ok(());
        };
        let step = i32::from(config::Settings::step(self.row));
        let next = (i32::from(current) + direction * step).clamp(0, 100) as u8;
        if next == current {
            return Ok(());
        }
        self.settings.set_value(self.row, next)?;
        match config::row_channel(self.row) {
            Some(channel) if live.live(self.row) => {
                host.submit(
                    client,
                    &[Command::SetAudioGain {
                        channel,
                        gain_milli: config::Settings::gain_milli(next),
                    }],
                )
                .with_context(|| format!("Bishop settings gain on channel {channel}"))?;
                self.hint = Some(format!(
                    "{}: {next} → shared channel {channel}",
                    config::row_caption(self.row)
                ));
            }
            Some(channel) => {
                self.hint = Some(format!(
                    "{}: {next}; channel {channel} has no live voice, the value is saved for its \
                     next start",
                    config::row_caption(self.row)
                ));
            }
            None => {
                self.hint = Some(format!(
                    "{}: {next} (declared adapter setting)",
                    config::row_caption(self.row)
                ));
            }
        }
        Ok(())
    }

    /// Publishes the header, the four rows and the hint when they changed.
    fn draw(&mut self, client: ClientId, host: &mut dyn HostServices) -> Result<()> {
        let key = (self.row, self.settings, self.hint.clone());
        if self.drawn.as_ref() == Some(&key) {
            return Ok(());
        }
        let mut commands = vec![Command::PutVisual {
            id: CONFIG_VISUAL_BASE,
            node: VisualNode {
                z: CONFIG_Z,
                visual: Visual::Text(TextRun {
                    text: "设置\n↑↓ 选择   ←→ 调整   ESC 返回".to_owned(),
                    font: TEXT_FACE.to_owned(),
                    size_px: CONFIG_SIZE_PX,
                    bounds: CONFIG_HEADER_BOUNDS,
                    color: NORMAL_COLOR,
                    layout_profile: SIMPLE_TEXT_LAYOUT.to_owned(),
                }),
            },
        }];
        for row in 0..config::ROWS {
            let selected = row == self.row;
            let value = self.settings.value(row).unwrap_or_default();
            commands.push(Command::PutVisual {
                id: CONFIG_VISUAL_BASE + 1 + row as u32,
                node: VisualNode {
                    z: CONFIG_Z,
                    visual: Visual::Text(TextRun {
                        text: format!(
                            "{}{}: {value}",
                            if selected { CURSOR } else { NO_CURSOR },
                            config::row_caption(row)
                        ),
                        font: TEXT_FACE.to_owned(),
                        size_px: CONFIG_SIZE_PX,
                        bounds: Rect {
                            y: CONFIG_ROW_BOUNDS.y + row as i32 * CONFIG_ROW_STEP,
                            ..CONFIG_ROW_BOUNDS
                        },
                        color: if selected { HIGHLIGHT_COLOR } else { NORMAL_COLOR },
                        layout_profile: SIMPLE_TEXT_LAYOUT.to_owned(),
                    }),
                },
            });
        }
        match &self.hint {
            Some(hint) => commands.push(Command::PutVisual {
                id: CONFIG_HINT_VISUAL_ID,
                node: VisualNode {
                    z: CONFIG_Z,
                    visual: Visual::Text(TextRun {
                        text: hint.clone(),
                        font: TEXT_FACE.to_owned(),
                        size_px: DIAGNOSTIC_SIZE_PX,
                        bounds: CONFIG_HINT_BOUNDS,
                        color: CONFIG_HINT_COLOR,
                        layout_profile: SIMPLE_TEXT_LAYOUT.to_owned(),
                    }),
                },
            }),
            None => commands.push(Command::RemoveVisual {
                id: CONFIG_HINT_VISUAL_ID,
            }),
        }
        host.submit(client, &commands)
            .context("Bishop settings overlay draws its rows")?;
        self.drawn = Some(key);
        Ok(())
    }

    /// Removes the overlay's layers and commits the settings.
    fn close(&mut self, client: ClientId, host: &mut dyn HostServices) -> Result<()> {
        if let Some(panel) = self.panel.take() {
            panel.remove(client, host)?;
        }
        if let Some(mut animation) = self.animation.take() {
            animation.stop(client, host)?;
        }
        let mut commands: Vec<Command> = (0..=config::ROWS as u32)
            .map(|offset| Command::RemoveVisual {
                id: CONFIG_VISUAL_BASE + offset,
            })
            .collect();
        commands.push(Command::RemoveVisual {
            id: CONFIG_HINT_VISUAL_ID,
        });
        host.submit(client, &commands)
            .context("Bishop settings overlay removes its rows")?;
        config::store(host, client, &self.settings)?;
        self.drawn = None;
        Ok(())
    }
}

/// The museum view (07.4): the measured counters and the unlocked CG slot
/// indices. No CG name catalog is decoded, so entries are numbered.
#[derive(Debug)]
struct MuseumView {
    reading: MuseumReading,
    drawn: bool,
}

impl MuseumView {
    fn open(reading: MuseumReading) -> Self {
        Self {
            reading,
            drawn: false,
        }
    }

    fn tick(
        &mut self,
        client: ClientId,
        input: InputFrame,
        host: &mut dyn HostServices,
    ) -> Result<bool> {
        if input.buttons_pressed & (buttons::ESCAPE | buttons::ENTER) != 0 {
            self.close(client, host)?;
            return Ok(true);
        }
        Ok(false)
    }

    fn draw(&mut self, client: ClientId, host: &mut dyn HostServices) -> Result<()> {
        if self.drawn {
            return Ok(());
        }
        host.submit(
            client,
            &[Command::PutVisual {
                id: MUSEUM_VISUAL_ID,
                node: VisualNode {
                    z: MUSEUM_Z,
                    visual: Visual::Text(TextRun {
                        text: museum_text(self.reading),
                        font: TEXT_FACE.to_owned(),
                        size_px: MUSEUM_SIZE_PX,
                        bounds: MUSEUM_BOUNDS,
                        color: NORMAL_COLOR,
                        layout_profile: SIMPLE_TEXT_LAYOUT.to_owned(),
                    }),
                },
            }],
        )
        .context("Bishop museum view draws its panel")?;
        self.drawn = true;
        Ok(())
    }

    fn close(&mut self, client: ClientId, host: &mut dyn HostServices) -> Result<()> {
        if self.drawn {
            host.submit(
                client,
                &[Command::RemoveVisual {
                    id: MUSEUM_VISUAL_ID,
                }],
            )
            .context("Bishop museum view removes its panel")?;
            self.drawn = false;
        }
        Ok(())
    }
}

/// The museum panel's text: measured counters plus numbered unlocked slots.
fn museum_text(reading: MuseumReading) -> String {
    let counter = |value: Option<i32>| {
        value.map_or_else(|| "未设置".to_owned(), |value| value.to_string())
    };
    let mut text = format!(
        "博物馆\nCG 解锁计数 (#museum_cg_rate): {}\n剧情解锁计数 (#museum_st_rate): {}\n\
         @museum_state: {}\n",
        counter(reading.cg_rate),
        counter(reading.st_rate),
        counter(reading.museum_state),
    );
    match reading.cg_rate {
        Some(count) if count > 0 => {
            text.push_str("已解锁 CG: ");
            for slot in 1..=count.min(MUSEUM_MAX_CG_ROWS) {
                text.push_str(&format!("No.{slot:03} "));
            }
            if count > MUSEUM_MAX_CG_ROWS {
                text.push_str(&format!("… (+{} 条)", count - MUSEUM_MAX_CG_ROWS));
            }
            text.push('\n');
        }
        _ => text.push_str("已解锁 CG: 无\n"),
    }
    text.push_str("ESC 返回");
    text
}

/// Opens the settings layout volume (`data/define.bsa` or flat-root
/// `define.bsa`) when mounted. An absent volume is `None` (the overlay keeps
/// its text rows); an unreadable one fails by name.
fn open_define(
    client: ClientId,
    host: &mut dyn HostServices,
    config_archive: &str,
) -> Result<Option<BsaArchive>> {
    let path = VfsPath::new(Mount::Asset, config_archive)?;
    let bytes = match host.read(client, &path) {
        Ok(bytes) => bytes,
        Err(crysirror_core::Error::NotFound) => return Ok(None),
        Err(error) => {
            return Err(anyhow::Error::from(error))
                .with_context(|| format!("Bishop asset `{config_archive}`"));
        }
    };
    let source: Arc<dyn AssetReader> = Arc::new(MemoryAssetReader(Arc::from(bytes)));
    let context = DecodeContext::new(client);
    let archive = BsaArchive::open(source, &context)
        .with_context(|| format!("Bishop `{config_archive}` index"))?;
    Ok(Some(archive))
}

/// Starts the declared settings playlist: every layer index the playlist names
/// must carry a mounted `<stem>_<layer>.bsg` image. The retail `define.bsa`
/// carries no such playlist, so a copy without one simply has no animation.
fn start_config_animation(
    client: ClientId,
    host: &mut dyn HostServices,
    archive: &BsaArchive,
    bytes: &[u8],
) -> Result<layout::AnimationPlayer> {
    let animation = layout::Animation::parse(bytes)
        .with_context(|| format!("Bishop settings animation `{CONFIG_ANIMATION_ASSET}`"))?;
    ensure!(
        animation.frames() > 0,
        "Bishop settings animation `{CONFIG_ANIMATION_ASSET}` carries no frames"
    );
    let mut layers = BTreeSet::new();
    for frame in 0..animation.frames() {
        let layer = animation.layer(frame).with_context(|| {
            format!("Bishop settings animation frame {frame} carries no layer attribute")
        })?;
        layers.insert(layer);
    }
    let max_layer = layers.iter().copied().max().unwrap_or(0);
    let mut frames: Vec<Option<layout::PublishedFrame>> =
        (0..=max_layer).map(|_| None).collect();
    for layer in layers {
        let asset = format!("{CONFIG_ANIMATION_STEM}_{layer}.bsg");
        let bytes = archive
            .read(&asset)
            .with_context(|| format!("Bishop settings animation layer `{asset}`"))?;
        ensure!(
            !bytes.starts_with(BSS_COMPOSITION_SIGNATURE),
            "Bishop settings animation layer `{asset}` is a composition; the declared settings \
             playlist maps one flat image per layer"
        );
        let surface = decode_bsg(&bytes)
            .with_context(|| format!("Bishop settings animation layer `{asset}`"))?;
        surface.validate()?;
        let image = RgbaImage::new(
            client,
            [surface.width, surface.height],
            Arc::from(surface.rgba),
        )?;
        let published = host.publish_image_resource(
            client,
            layout::ANIMATION_IMAGE_BASE + layer,
            Arc::new(image),
        )?;
        frames[layer as usize] = Some(layout::PublishedFrame {
            path: published.path,
            size: published.size,
        });
    }
    let frames: Vec<layout::PublishedFrame> = frames
        .into_iter()
        .enumerate()
        .map(|(layer, frame)| {
            frame.with_context(|| {
                format!(
                    "Bishop settings animation layer {layer} (`{CONFIG_ANIMATION_STEM}_{layer}.bsg`) \
                     is not mounted"
                )
            })
        })
        .collect::<Result<Vec<_>>>()?;
    let visual = layout::AnimationPlayer::start(
        animation,
        frames,
        layout::ANIMATION_VISUAL_BASE,
    )?;
    Ok(visual)
}

/// Opens `Graphics.bsa` through the bishops own index reader (`FileSystem`
/// exposes whole-file reads only; the volume is read once per prepare).
fn open_graphics(
    client: ClientId,
    host: &mut dyn HostServices,
    graphics_archive: &str,
) -> Result<BsaArchive> {
    let path = VfsPath::new(Mount::Asset, graphics_archive)?;
    let bytes = host
        .read(client, &path)
        .with_context(|| format!("Bishop asset `{graphics_archive}`"))?;
    let source: Arc<dyn AssetReader> = Arc::new(MemoryAssetReader(Arc::from(bytes)));
    let context = DecodeContext::new(client);
    BsaArchive::open(source, &context)
        .with_context(|| format!("Bishop `{graphics_archive}` index"))
}
