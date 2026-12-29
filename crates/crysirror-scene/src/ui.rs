// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. A copy is available at https://mozilla.org/MPL/2.0/.
//! Retained widgets/layout/focus/input and rendering. Button capture/release and
//! letterbox mapping are ported from RFVP exit_confirm_ui.rs (see SOURCE_NOTES.md).
pub mod color_picker;
pub mod cursor;
pub mod dialog;
mod edit;
pub mod hit_mask;
pub mod menu;
pub mod navigation;
pub mod linear_slider;
pub mod pointer_motion;
pub mod snapshot;
pub mod theme;
pub mod tooltip;
pub mod window_requests;
use crate::layer::motion::{MotionProperty, MotionStatus, MotionTrackSpec, MotionTracks};
use crate::{
    input::{InputState, VmKey, VmMouseButton},
    layer::{Paint, Primitive, intersect, rect_valid, rectangle},
    world::WorldCommand,
};
use anyhow::{Context, Result, ensure};
use crysirror_core::{service::InputFrame, state::ClientId};
pub use hit_mask::WidgetHitMask;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
fn yes() -> bool {
    true
}
fn color() -> [u8; 4] {
    [52, 66, 88, 255]
}
fn text_color() -> [u8; 4] {
    [245, 245, 245, 255]
}
fn text_inset() -> [u16; 2] {
    [6, 4]
}
fn max_length() -> u32 {
    1024
}
fn size() -> u16 {
    18
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WidgetKind {
    /// Container with a fill.
    #[default]
    Panel,
    /// Text, not focusable.
    Label,
    /// Activates on Enter or a matching pointer release.
    Button,
    /// Button that flips `value` between 0 and 1.
    Toggle,
    /// Horizontal 0..1 value; Left/Right or drag.
    Slider,
    /// Engine-owned single-line Unicode text, edited at the end.
    TextField,
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Flow {
    /// Children use their own rects.
    #[default]
    Absolute,
    /// Children laid out left to right.
    Row,
    /// Children laid out top to bottom.
    Column,
}
#[derive(Clone,Copy,Debug,Default,PartialEq,Eq,Serialize,Deserialize)]
#[serde(rename_all="snake_case")]
pub enum SliderAxis {#[default] Horizontal,Vertical}
/// Edge delivered to an eligible widget's retained event queue.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WidgetKeyEdge {
    #[default]
    Press,
    Release,
    Held,
}
/// Engine-owned key delivery. Buttons use the shared InputFrame bit namespace;
/// a release belongs only to a widget that owned that key while it was held.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WidgetKeyEvent {
    pub buttons: u64,
    #[serde(default)]
    pub edge: WidgetKeyEdge,
    pub event: String,
    /// Held emits each eligible input tick after this engine-clock delay.
    #[serde(default)]
    pub delay_ms:u32,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WidgetSpec {
    /// Image content in the widget box, clipped along with the control.
    #[serde(default, skip_serializing_if="Option::is_none")]
    pub bitmap: Option<menu::MenuBitmap>,
    /// Optional retained key events. Only the topmost eligible binding widget
    /// receives them, within the current modal subtree and client owner.
    #[serde(default)]
    pub key_events: Vec<WidgetKeyEvent>,
    ///Keep key-edge ownership on this ancestor as focus moves within it.
    #[serde(default)]
    pub key_event_scope:bool,
    /// Slider pointer/value axis; other widgets retain the horizontal default.
    #[serde(default)]
    pub slider_axis:SliderAxis,
    /// Leading/trailing thumb-center insets along the slider axis. Pointer
    /// capture still covers the whole widget, including endpoint thumb halves.
    #[serde(default)]
    pub slider_inset:[f32;2],
    /// Enable built-in arrow stepping. Retained key bindings can instead
    /// provide a native policy while shared UI keeps pointer capture/focus.
    #[serde(default = "yes")]
    pub slider_keyboard:bool,
    /// Built-in focus traversal may be replaced by retained owner key events.
    #[serde(default = "yes")]
    pub keyboard_navigation:bool,
    /// Built-in Enter/Space activation; pointer activation is independent.
    #[serde(default = "yes")]
    pub keyboard_activation:bool,
    /// Client-local widget id.
    pub id: u32,
    /// Parent widget id.
    #[serde(default)]
    pub parent: Option<u32>,
    /// Rectangle [x, y, w, h], relative to the parent content box.
    pub rect: [f32; 4],
    /// Panel, label, button, toggle or slider.
    #[serde(default)]
    pub kind: WidgetKind,
    /// Layout of children: absolute, row or column.
    #[serde(default)]
    pub flow: Flow,
    /// Inner padding (px).
    #[serde(default)]
    pub padding: u16,
    /// Spacing between flowed children (px).
    #[serde(default)]
    pub gap: u16,
    /// Draw order among siblings.
    #[serde(default)]
    pub z: i32,
    /// Optional immutable local pointer coverage; ordinary rectangular input is the default.
    #[serde(default)]
    pub hit_mask: Option<WidgetHitMask>,
    /// Inherited visibility.
    #[serde(default = "yes")]
    pub visible: bool,
    /// Accepts focus and input.
    #[serde(default = "yes")]
    pub enabled: bool,
    /// Receives pointer input without emitting widget paint primitives. Image
    /// layers or other engine resources can supply the visual independently.
    #[serde(default)]
    pub interaction_only: bool,
    /// Participates in keyboard focus/navigation and takes focus on pointer
    /// press. Pointer hover/press/activation still works when false.
    #[serde(default = "yes")]
    pub keyboard_focusable: bool,
    /// Pointer movement hands keyboard focus to the hovered widget. Leaving
    /// this policy's widgets clears that focus until navigation or another hit.
    #[serde(default)]
    pub focus_follows_pointer:bool,
    /// Clip children to this widget.
    #[serde(default)]
    pub clip_children: bool,
    /// While visible, the topmost modal subtree receives all input.
    #[serde(default)]
    pub modal: bool,
    /// RGBA8 fill color.
    #[serde(default = "color")]
    pub color: [u8; 4],
    /// Label or button text.
    #[serde(default)]
    pub text: String,
    /// Maximum Unicode scalar count for TextField committed text.
    #[serde(default = "max_length")]
    pub max_length: u32,
    /// Permit newline/tab in a text field; Enter inserts a newline.
    #[serde(default)]
    pub multiline:bool,
    /// Display committed text without accepting edits.
    #[serde(default)]
    pub read_only:bool,
    /// Paint one bullet per grapheme and keep the original edit buffer.
    #[serde(default)]
    pub password:bool,
    /// Disable automatic line wrapping while retaining explicit newlines.
    #[serde(default)]
    pub no_wrap:bool,
    /// First explicit text line displayed in a multiline editor.
    #[serde(default)]
    pub scroll_lines:u32,
    /// A Button activates on pointer press instead of matching release.
    /// Keyboard activation keeps its normal semantics; other kinds reject it.
    #[serde(default)]
    pub activate_on_press: bool,
    /// Explicit licensed project font alias.
    #[serde(default)]
    pub font: Option<String>,
    /// RGBA8 text paint, independent of the control fill.
    #[serde(default = "text_color")]
    pub text_color: [u8; 4],
    /// Horizontal and vertical text inset in canvas pixels.
    #[serde(default = "text_inset")]
    pub text_inset: [u16; 2],
    /// Text pixel size.
    #[serde(default = "size")]
    pub text_size: u16,
    /// World commands run when activated (checked typed data, not script).
    #[serde(default)]
    pub on_activate: Vec<WorldCommand>,
    /// Slider value 0..1, or toggle state (on above 0.5).
    #[serde(default)]
    pub value: f32,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Widget {
    #[serde(skip)]
    editor: Option<Box<edit::Editor>>,
    spec: WidgetSpec,
    value: f32,
    checked: bool,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WidgetId {
    pub owner: u32,
    pub id: u32,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UiEvent {
    pub widget: WidgetId,
    pub kind: String,
    pub value: f32,
    /// Menu-bar namespace for a menu_activate event; absent on ordinary widgets.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub menu_bar: Option<u32>,
}
/// Transient engine-owned widget interaction, independent of rendering or a VM.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WidgetInteraction {
    /// Current canvas pointer for this widget's UI input owner. Absent when
    /// another client or a separate modal service owns the input tick.
    #[serde(default)]
    pub pointer:Option<[i32;2]>,
    /// Mouse buttons admitted to this UI owner in the current input tick.
    /// These are zero when `pointer` is absent and never survive restoration.
    #[serde(default)]
    pub pointer_buttons_down:u64,
    /// Mouse press edges for this UI owner, including inferred down transitions.
    #[serde(default)]
    pub pointer_buttons_pressed:u64,
    /// The engine's topmost eligible pointer hit is this widget.
    pub hovered: bool,
    /// Keyboard/controller navigation currently focuses this widget.
    pub focused: bool,
    /// A pointer-down gesture began on this widget and has not been released.
    pub pressed: bool,
    /// Activated (or changed value) during the current engine input tick.
    /// This edge clears on the next tick and is never replayed by a save.
    #[serde(default)]
    pub activated: bool,
    /// Nonzero identifier for this tick's activation; repeated observations
    /// return the same value. Zero means no activation in this tick.
    #[serde(default)]
    pub activation_serial: u32,
}
/// Last text-control action, retained for observation without draining events.
/// This delivery is transient and is discarded by snapshot restoration.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WidgetTextAction {
    pub kind: WidgetTextActionKind,
    pub serial: u32,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WidgetTextActionKind {
    Submit,
    Cancel,
    Tab,
}
/// Requested desktop decorations and resizing, owned by the submitting client.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WindowPolicy {
    pub decorated: bool,
    pub resizable: bool,
}
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UiSystem {
    /// Passive delayed text; independent of widgets and never consumes input.
    #[serde(default, skip_serializing_if = "tooltip::TooltipSystem::is_empty")]
    pub tooltips: tooltip::TooltipSystem,
    #[serde(default, skip_serializing_if = "menu::MenuSystem::is_empty")]
    pub menus: menu::MenuSystem,
    /// Open modal message dialogs (engine-drawn on every platform).
    #[serde(default, skip_serializing_if = "dialog::DialogSystem::is_empty")]
    pub dialogs: dialog::DialogSystem,
    #[serde(default)]
    pub cursor: Option<(u32, bool)>,
    /// Pointer shape selection and client cursor images.
    #[serde(default, skip_serializing_if = "cursor::CursorSystem::is_empty")]
    pub cursors: cursor::CursorSystem,
    /// One-shot request to move the OS pointer to a canvas position
    /// (KiriKiri `setCursorPos`); a presenting host takes and applies it.
    #[serde(skip)]
    pub pointer_warp: Option<(u32, [i32; 2])>,
    #[serde(skip)]
    pointer_motion: Option<(u32, pointer_motion::PointerMotion, bool)>,
    #[serde(skip)]
    pointer_elapsed: u64,
    /// Live presentation observations set by the window owner.
    #[serde(skip)]
    pub pointer_surface: [u32; 2],
    #[serde(skip)]
    pub pointer_window_focused: Option<bool>,
    #[serde(skip)]
    pointer_raw: Option<[i32; 2]>,
    #[serde(skip)]
    pointer_override: Option<[i32; 2]>,
    #[serde(skip)]
    pub window_requests: window_requests::WindowRequests,
    #[serde(default)]
    pub title: Option<(u32, String)>,
    #[serde(default)]
    pub window_policy: Option<(u32, WindowPolicy)>,
    #[serde(default)]
    pub fullscreen: Option<(u32, bool)>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub capture_scale: Option<(u32, u32)>,
    #[serde(default)]
    pub presentation_scale: Option<(u32, crysirror_core::service::PresentationScale)>,
    clients: BTreeMap<u32, BTreeMap<u32, Widget>>,
    #[serde(default)]
    motions: MotionTracks,
    pub focus: Option<WidgetId>,
    pub events: Vec<UiEvent>,
    #[serde(skip)]
    ignore_held: bool,
    #[serde(skip)]
    unfocused_buttons: u64,
    #[serde(skip)]
    input: InputState,
    #[serde(skip)]
    key_event_down: BTreeMap<(u32,u32),u64>,
    #[serde(skip)]
    key_previous_down:u64,
    #[serde(skip)]
    widget_pointer:Option<(u32,[i32;2])>,
    #[serde(skip)]
    widget_pointer_buttons:(u64,u64),
    #[serde(skip)]
    key_event_clock:u64,
    #[serde(skip)]
    key_held_since:BTreeMap<(u32,u32,u8),u64>,
    #[serde(skip)]
    hover: Option<WidgetId>,
    #[serde(skip)]
    pressed: Option<WidgetId>,
    #[serde(skip)]
    activated: Option<WidgetId>,
    #[serde(default)]
    activation_serial: u32,
    #[serde(skip)]
    text_actions: BTreeMap<(u32, u32), WidgetTextAction>,
    #[serde(skip)]
    text_action_serial: u32,
    #[serde(skip)]
    focus_suppressed: BTreeSet<(u32, u32)>,
}
struct Layout {
    id: WidgetId,
    rect: [f32; 4],
    clip: [f32; 4],
    z: i32,
    enabled: bool,
    ancestry: Vec<u32>,
    modal: bool,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum UiCommand {
    PutTooltip {
        tooltip: tooltip::TooltipSpec,
    },
    RemoveTooltip {
        id: u32,
    },
    ShowTooltip {
        id: u32,
        position: [f32; 2],
    },
    HideTooltip {
        #[serde(default)]
        id: Option<u32>,
    },
    /// Start or replace a local X/Y rectangle track on an owned widget.
    BeginMotion {
        id: u32,
        track: MotionTrackSpec,
    },
    /// Advance one external widget track in caller-declared units.
    SetMotionElapsed {
        id: u32,
        property: MotionProperty,
        elapsed: u64,
    },
    /// Cancel selected/all tracks, optionally applying their final positions.
    EndMotion {
        id: u32,
        #[serde(default)]
        property: Option<MotionProperty>,
        #[serde(default)]
        finish: bool,
    },
    SetMenu {
        menu: menu::MenuSpec,
    },
    /// Open a modal message dialog; its choice arrives as `dialog_result`.
    OpenDialog {
        dialog: dialog::DialogSpec,
        /// Optional non-closing button, also activated by F1.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        help: Option<u32>,
    },
    /// Close an open dialog without a result.
    CloseDialog {
        id: u32,
    },
    RemoveMenu {
        id: u32,
    },
    OpenMenu {
        id: u32,
        #[serde(default)]
        item: Option<u32>,
        #[serde(default)]
        position: Option<[f32; 2]>,
    },
    CloseMenu {
        id: u32,
    },
    SetMenuChecked {
        id: u32,
        item: u32,
        checked: bool,
    },
    /// Enable/disable an owned menu item and close invalid open branches.
    SetMenuEnabled {
        id: u32,
        item: u32,
        enabled: bool,
    },
    /// Append committed Unicode text to this client's focused TextField.
    InsertText {
        text: String,
    },
    /// Remove the last Unicode scalar from a client-local TextField.
    Backspace {
        id: u32,
    },
    Focus {
        id: u32,
    },
    /// Release explicit focus until navigation or a pointer gesture selects it again.
    Blur {
        id: u32,
    },
    SetCursorVisible {
        visible: bool,
    },
    /// Define (or replace) a client cursor image for `SetCursor`.
    DefineCursor {
        id: u32,
        cursor: cursor::CursorSpec,
    },
    /// Select the pointer shape shown over the canvas.
    SetCursor {
        cursor: cursor::CursorSelect,
    },
    /// Move the OS pointer to a canvas position.
    WarpPointer {
        position: [i32; 2],
    },
    MovePointer {
        motion: pointer_motion::PointerMotionSpec,
        #[serde(default)]
        aspect_fit: bool,
    },
    ///Start an owner-scoped f32 motion driven only by explicit external ticks.
    MovePointerStepped { motion: pointer_motion::SteppedPointerMotionSpec },
    AdvancePointerMotion { ticks: u32 },
    SetTitle {
        text: String,
    },
    /// Physical client size, applied by the host after presentation-mode changes.
    SetWindowSize {
        size: [u32; 2],
    },
    /// Enter the presenting host's native pointer-driven window move loop.
    BeginWindowDrag {},
    /// Restore the ordinary opaque rectangular native window shape.
    ResetWindowShape {},
    /// IME candidate origin/extent in logical canvas pixels.
    SetImeCursorArea { rect:[i32;4] },
    SetPresentationScale {
        mode: crysirror_core::service::PresentationScale,
    },
    /// Outer frame coordinates in the host display space.
    SetWindowPosition {
        position: [i32; 2],
    },
    SetWindowVisible {
        visible: bool,
    },
    SetWindowMinimized {
        minimized: bool,
    },
    SetWindowPolicy {
        decorated: bool,
        resizable: bool,
    },
    /// Render presentation captures at a multiple of the logical canvas.
    SetCaptureScale { scale: u32 },
    SetFullscreen {
        enabled: bool,
    },
    Put {
        widget: WidgetSpec,
    },
    Remove {
        id: u32,
    },
    /// Replace or clear one owned widget's pointer coverage without repainting it.
    SetHitMask {
        id: u32,
        mask: Option<WidgetHitMask>,
    },
    /// Change only the mapping and union geometry of already owned coverage
    /// planes, preserving pixel resources, thresholds and the active gesture.
    SetHitMaskGeometry { id:u32, geometry:hit_mask::WidgetMaskGeometry },
    /// Update owned widget geometry, retaining its input and motion state.
    SetRect {
        id: u32,
        rect: [f32; 4],
    },
    SetVisible {
        id: u32,
        visible: bool,
    },
    SetEnabled {
        id: u32,
        enabled: bool,
    },
    SetValue {
        id: u32,
        value: f32,
    },
    SetBitmap { id:u32, bitmap:Option<menu::MenuBitmap> },
    SetText {
        id: u32,
        text: String,
        font: Option<String>,
    },
    /// Enable caret editing and set the selection in UTF-16 code units.
    /// An end of -1 selects to the end. A start of -1 deselects.
    SetTextSelection { id: u32, start: i64, end: i64 },
}
impl UiSystem {
    /// Enumerate logical font references without layout, metric lookup or
    /// cloning a widget/menu/glyph buffer.
    pub fn visit_font_dependencies(&self, visitor: &mut dyn FnMut(ClientId, &str)) {
        for (owner, widgets) in &self.clients {
            for widget in widgets.values() {
                if let Some(font) = &widget.spec.font {
                    visitor(ClientId(*owner), font);
                }
            }
        }
        self.menus
            .visit_font_dependencies(&mut |owner, font| visitor(ClientId(owner), font));
        self.tooltips
            .visit_font_dependencies(&mut |owner, font| visitor(ClientId(owner), font));
        for owner in self.dialogs.client_ids() {
            if let Some(dialog) = self.dialogs.get(owner) {
                visitor(ClientId(owner), &dialog.font);
            }
        }
    }
    pub(crate) fn input_routing_compatible(&self) -> bool {
        // Menus/dialogs temporarily own input through EngineSystems before
        // native routing admission. Ordinary interactive widgets still need
        // an explicit ownership integration instead of competing with routes.
        !self
                .clients
                .values()
                .flat_map(|owner| owner.values())
                .any(|w| {
                    w.spec.visible
                        && w.spec.enabled
                        && matches!(
                            w.spec.kind,
                            WidgetKind::Button
                                | WidgetKind::Toggle
                                | WidgetKind::Slider
                                | WidgetKind::TextField
                        )
                })
    }

    /// Owner-scoped widget motion state; an unknown widget is an error.
    /// Logical pointer generated by engine operations, until a real movement
    /// supersedes it. Offscreen hosts need no operating-system warp callback.
    pub fn pointer_override(&self) -> Option<[i32; 2]> {
        self.pointer_override
    }
    pub fn motion_status(&self, client: ClientId, id: u32) -> Result<MotionStatus> {
        ensure!(self.get(client.0, id).is_some(), "motion widget missing");
        Ok(self.motions.status(client.0, id))
    }
    /// Advance only automatic widget tracks before input layout is evaluated.
    pub fn advance_motions(&mut self, delta_ms: u64) {
        self.pointer_elapsed = self.pointer_elapsed.saturating_add(delta_ms);
        self.tooltips.advance(delta_ms);
        for (owner, id, property, value) in self.motions.tick(delta_ms) {
            if let Some(widget) = self.clients.get_mut(&owner).and_then(|o| o.get_mut(&id)) {
                property.set_rect(&mut widget.spec.rect, value);
            }
        }
    }

    pub fn apply_batch(&mut self, client: ClientId, commands: &[UiCommand]) -> Result<()> {
        ensure!(commands.len() <= 4096, "UI command limit");
        let mut staged = self.clone();
        let owner = staged.clients.entry(client.0).or_default();
        for command in commands {
            match command {
                UiCommand::PutTooltip { tooltip } => {
                    staged.tooltips.put(client.0, tooltip.clone())?
                }
                UiCommand::RemoveTooltip { id } => staged.tooltips.remove(client.0, *id)?,
                UiCommand::ShowTooltip { id, position } => {
                    staged.tooltips.show(client.0, *id, *position)?
                }
                UiCommand::HideTooltip { id } => staged.tooltips.hide(client.0, *id),
                UiCommand::SetHitMask { id, mask } => {
                    let widget = owner.get_mut(id).context("hit mask widget missing")?;
                    if let Some(mask) = mask {
                        mask.validate(widget.spec.rect)?;
                    }
                    widget.spec.hit_mask = mask.clone();
                }
                UiCommand::SetHitMaskGeometry {id,geometry} => {
                    let widget=owner.get_mut(id).context("hit geometry widget missing")?;
                    widget.spec.hit_mask.as_mut().context("hit geometry requires retained coverage")?
                        .set_geometry(geometry,widget.spec.rect)?;
                }
                UiCommand::BeginMotion { id, track } => {
                    let widget = owner.get_mut(id).context("motion widget missing")?;
                    let current = track.property.rect_value(widget.spec.rect)?;
                    let value = staged.motions.begin(client.0, *id, track, current, false)?;
                    track.property.set_rect(&mut widget.spec.rect, value);
                }
                UiCommand::SetMotionElapsed {
                    id,
                    property,
                    elapsed,
                } => {
                    let widget = owner.get_mut(id).context("motion widget missing")?;
                    property.rect_value(widget.spec.rect)?;
                    let value = staged.motions.advance(client.0, *id, *property, *elapsed)?;
                    property.set_rect(&mut widget.spec.rect, value);
                }
                UiCommand::EndMotion {
                    id,
                    property,
                    finish,
                } => {
                    let widget = owner.get_mut(id).context("motion widget missing")?;
                    for (p, value) in staged.motions.end(client.0, *id, *property, *finish)? {
                        p.set_rect(&mut widget.spec.rect, value);
                    }
                }
                UiCommand::SetMenu { menu } => staged.menus.put(client.0, menu.clone())?,
                UiCommand::OpenDialog { dialog, help } => {
                    staged.dialogs.open_with_help(client.0, dialog.clone(), *help)?
                }
                UiCommand::CloseDialog { id } => staged.dialogs.close(client.0, *id)?,
                UiCommand::RemoveMenu { id } => staged.menus.remove(client.0, *id)?,
                UiCommand::OpenMenu { id, item, position } => {
                    staged.menus.open(client.0, *id, *item, *position)?
                }
                UiCommand::CloseMenu { id } => staged.menus.close(client.0, *id)?,
                UiCommand::SetMenuChecked { id, item, checked } => {
                    staged.menus.checked(client.0, *id, *item, *checked)?
                }
                UiCommand::SetMenuEnabled { id, item, enabled } => {
                    staged.menus.enabled(client.0, *id, *item, *enabled)?
                }
                UiCommand::InsertText { text } => {
                    let id = staged.focus.context("no focused text field")?;
                    ensure!(
                        id.owner == client.0,
                        "focused text field belongs to another client"
                    );
                    ensure!(editable(owner, id.id), "focused text field is not editable");
                    let w = owner.get_mut(&id.id).unwrap();
                    ensure!(text.len()<=1024*1024&&!text.chars().any(|c|c.is_control()&&!(w.spec.multiline&&matches!(c,'\n'|'\r'|'\t'))),"invalid committed text for field mode");
                    if let Some(editor) = &mut w.editor {
                        editor.replace(&mut w.spec, text);
                        continue;
                    }
                    let available =
                        (w.spec.max_length as usize).saturating_sub(w.spec.text.chars().count());
                    w.spec.text.extend(text.chars().take(available));
                }
                UiCommand::SetTextSelection { id, start, end } => {
                    ensure!(editable(owner, *id), "text field is not editable");
                    let w = owner.get_mut(id).unwrap();
                    w.editor.get_or_insert_with(Default::default).select(&w.spec.text, *start, *end);
                }
                UiCommand::Backspace { id } => {
                    let w = owner.get_mut(id).context("widget missing")?;
                    ensure!(
                        w.spec.kind == WidgetKind::TextField&&!w.spec.read_only,
                        "widget is not a text field"
                    );
                    if let Some(editor) = &mut w.editor {
                        editor.erase(&mut w.spec, true);
                    } else { w.spec.text.pop(); }
                }
                UiCommand::Focus { id } => {
                    ensure!(keyboard_target(owner, *id), "widget cannot receive focus");
                    staged.focus_suppressed.remove(&(client.0, *id));
                    staged.focus = Some(WidgetId {
                        owner: client.0,
                        id: *id,
                    });
                }
                UiCommand::Blur { id } => {
                    ensure!(owner.contains_key(id), "widget missing");
                    let widget = WidgetId {
                        owner: client.0,
                        id: *id,
                    };
                    if staged.focus == Some(widget) {
                        staged.focus = None;
                    }
                    staged.focus_suppressed.insert((client.0, *id));
                }
                UiCommand::SetCursorVisible { visible } => {
                    staged.cursor = Some((client.0, *visible))
                }
                UiCommand::DefineCursor { id, cursor } => {
                    staged.cursors.define(client.0, *id, cursor.clone())?
                }
                UiCommand::SetCursor { cursor } => staged.cursors.select(client.0, *cursor)?,
                UiCommand::MovePointer { motion, aspect_fit } => {
                    ensure!(
                        motion
                            .start
                            .iter()
                            .chain(motion.target.iter())
                            .all(|n| n.unsigned_abs() <= 65536),
                        "pointer motion position range"
                    );
                    staged.pointer_motion = Some((
                        client.0,
                        pointer_motion::PointerMotion::new(*motion),
                        *aspect_fit,
                    ));
                    staged.pointer_elapsed = 0;
                }
                UiCommand::MovePointerStepped { motion } => {
                    ensure!(motion.start.iter().chain(motion.target.iter()).all(|n|n.unsigned_abs()<=65536),"pointer motion position range");
                    staged.pointer_motion=Some((client.0,pointer_motion::PointerMotion::new_stepped(*motion)?,false));
                }
                UiCommand::AdvancePointerMotion { ticks } => {
                    ensure!(*ticks<=100_000,"pointer motion tick budget");
                    if let Some((owner,motion,_))=&mut staged.pointer_motion {
                        ensure!(*owner==client.0,"foreign pointer motion owner");
                        if staged.pointer_window_focused!=Some(false) {
                            if let Some(point)=motion.advance_ticks(*ticks) {
                                staged.pointer_warp=Some((client.0,point));
                                staged.pointer_override=Some(point);
                            }
                        }
                        if motion.finished(){staged.pointer_motion=None;}
                    }
                }
                UiCommand::WarpPointer { position } => {
                    ensure!(
                        position.iter().all(|v| v.abs() <= 65536),
                        "pointer warp range"
                    );
                    staged.pointer_warp = Some((client.0, *position));
                    staged.pointer_override = Some(*position);
                }
                UiCommand::SetCaptureScale { scale } => {
                    ensure!(matches!(scale, 1 | 2 | 4), "capture scale");
                    staged.capture_scale = Some((client.0, *scale));
                }
                UiCommand::SetFullscreen { enabled } => {
                    staged.fullscreen = Some((client.0, *enabled));
                }
                UiCommand::SetWindowPolicy {
                    decorated,
                    resizable,
                } => {
                    staged.window_policy = Some((
                        client.0,
                        WindowPolicy {
                            decorated: *decorated,
                            resizable: *resizable,
                        },
                    ));
                }
                UiCommand::SetPresentationScale { mode } => {
                    staged.presentation_scale = Some((client.0, *mode))
                }
                UiCommand::SetWindowSize { size } => {
                    staged.window_requests.set_size(client.0, *size)?
                }
                UiCommand::BeginWindowDrag {} => {staged.window_requests.drag=Some(client.0);}
                UiCommand::ResetWindowShape {} => {staged.window_requests.reset_shape=Some(client.0);}
                UiCommand::SetImeCursorArea {rect} => {
                    ensure!(rect.iter().all(|v|v.unsigned_abs()<=1_000_000)&&rect[2]>0&&rect[3]>0,"IME cursor rectangle");
                    staged.window_requests.ime_cursor_area=Some((client.0,*rect));
                }
                UiCommand::SetWindowPosition { position } => {
                    staged.window_requests.set_position(client.0, *position)?
                }
                UiCommand::SetWindowVisible { visible } => {
                    staged.window_requests.visible = Some((client.0, *visible))
                }
                UiCommand::SetWindowMinimized { minimized } => {
                    staged.window_requests.minimized = Some((client.0, *minimized))
                }
                UiCommand::SetTitle { text } => {
                    ensure!(
                        text.len() <= 1024 && !text.chars().any(char::is_control),
                        "UI title"
                    );
                    staged.title = Some((client.0, text.clone()));
                }
                UiCommand::Put { widget } => {
                    if owner.get(&widget.id).is_none_or(|old|old.spec.key_events!=widget.key_events) {
                        staged.key_event_down.remove(&(client.0,widget.id));
                        staged.key_held_since.retain(|(owner,id,_),_|*owner!=client.0||*id!=widget.id);
                    }
                    staged.motions.cancel(client.0, widget.id);
                    owner.insert(
                        widget.id,
                        Widget {
                            editor: None,
                            spec: widget.clone(),
                            value: widget.value,
                            checked: widget.value > 0.5,
                        },
                    );
                }
                UiCommand::Remove { id } => {
                    ensure!(owner.contains_key(id), "widget missing");
                    let mut remove = BTreeSet::from([*id]);
                    loop {
                        let n = remove.len();
                        for (id, w) in owner.iter() {
                            if w.spec.parent.is_some_and(|p| remove.contains(&p)) {
                                remove.insert(*id);
                            }
                        }
                        if n == remove.len() {
                            break;
                        }
                    }
                    for id in &remove {
                        staged.motions.cancel(client.0, *id);
                    }
                    owner.retain(|id, _| !remove.contains(id));
                    staged
                        .text_actions
                        .retain(|(owner, id), _| *owner != client.0 || !remove.contains(id));
                    staged
                        .focus_suppressed
                        .retain(|(owner, id)| *owner != client.0 || !remove.contains(id));
                }
                other => {
                    let id = match other {
                        UiCommand::SetRect { id, .. }
                        | UiCommand::SetVisible { id, .. }
                        | UiCommand::SetEnabled { id, .. }
                        | UiCommand::SetValue { id, .. }
                        | UiCommand::SetBitmap { id, .. }
                        | UiCommand::SetText { id, .. } => id,
                        _ => unreachable!(),
                    };
                    let w = owner.get_mut(id).context("widget missing")?;
                    match other {
                        UiCommand::SetRect { rect, .. } => {
                            w.spec.rect = *rect;
                            if let Some(editor) = &mut w.editor { editor.invalidate_layout(); }
                        }
                        UiCommand::SetVisible { visible, .. } => w.spec.visible = *visible,
                        UiCommand::SetEnabled { enabled, .. } => w.spec.enabled = *enabled,
                        UiCommand::SetValue { value, .. } => {
                            w.value = *value;
                            w.checked = *value > 0.5;
                        }
                        UiCommand::SetBitmap { bitmap, .. } => w.spec.bitmap=bitmap.clone(),
                        UiCommand::SetText { text, font, .. } => {
                            w.spec.text = text.clone();
                            if let Some(editor) = &mut w.editor { editor.reset(text); }
                            if let Some(font) = font {
                                w.spec.font = Some(font.clone());
                            }
                        }
                        _ => unreachable!(),
                    }
                }
            }
        }
        let exists = |id: WidgetId| {
            staged
                .clients
                .get(&id.owner)
                .is_some_and(|c| c.contains_key(&id.id))
        };
        staged.focus = staged.focus.filter(|id| exists(*id));
        staged.pressed = staged.pressed.filter(|id| exists(*id));
        staged.hover = staged.hover.filter(|id| exists(*id));
        staged.activated = staged.activated.filter(|id| exists(*id));
        staged.validate()?;
        staged.tooltips.clear_prepared();
        *self = staged;
        Ok(())
    }
    /// Inspect engine-owned state using a client-local handle.
    /// Inspect interaction only for a widget belonging to this client.
    pub fn input_eligible(&self, client: u32, id: u32, canvas: [u32; 2]) -> Result<Option<bool>> {
        let Some(widget) = self.clients.get(&client).and_then(|owner| owner.get(&id)) else {
            return Ok(None);
        };
        let layouts = self.layout(canvas)?;
        let modal = layouts
            .iter()
            .rev()
            .find(|l| self.clients[&l.id.owner][&l.id.id].spec.modal)
            .map(|l| l.id);
        Ok(Some(
            layouts
                .iter()
                .find(|l| l.id == WidgetId { owner: client, id })
                .is_some_and(|l| {
                    l.enabled
                        && matches!(
                            widget.spec.kind,
                            WidgetKind::Button
                                | WidgetKind::Toggle
                                | WidgetKind::Slider
                                | WidgetKind::TextField
                        )
                        && modal.is_none_or(|m| m.owner == l.id.owner && l.ancestry.contains(&m.id))
                }),
        ))
    }
    pub fn text_action(&self, client: u32, id: u32) -> Option<WidgetTextAction> {
        self.clients.get(&client)?.get(&id)?;
        self.text_actions.get(&(client, id)).copied()
    }
    fn record_text_action(&mut self, id: WidgetId, kind: WidgetTextActionKind) -> Result<()> {
        self.text_action_serial = self
            .text_action_serial
            .checked_add(1)
            .context("UI text action serial exhausted")?;
        self.text_actions.insert(
            (id.owner, id.id),
            WidgetTextAction {
                kind,
                serial: self.text_action_serial,
            },
        );
        Ok(())
    }
    pub fn interaction(&self, client: u32, id: u32) -> Option<WidgetInteraction> {
        self.clients.get(&client)?.get(&id)?;
        let widget = WidgetId { owner: client, id };
        Some(WidgetInteraction {
            pointer:self.widget_pointer.filter(|(owner,_)|*owner==client).map(|(_,point)|point),
            pointer_buttons_down:if self.widget_pointer.is_some_and(|(owner,_)|owner==client){self.widget_pointer_buttons.0}else{0},
            pointer_buttons_pressed:if self.widget_pointer.is_some_and(|(owner,_)|owner==client){self.widget_pointer_buttons.1}else{0},
            hovered: self.hover == Some(widget),
            focused: self.focus == Some(widget),
            pressed: self.pressed == Some(widget),
            activated: self.activated == Some(widget),
            activation_serial: if self.activated == Some(widget) {
                self.activation_serial
            } else {
                0
            },
        })
    }
    pub fn get(&self, client: u32, id: u32) -> Option<&WidgetSpec> {
        Some(&self.clients.get(&client)?.get(&id)?.spec)
    }
    pub fn focused_text_field(&self) -> bool {
        self.focus.is_some_and(|id| {
            self.clients
                .get(&id.owner)
                .is_some_and(|owner| editable(owner, id.id))
        })
    }
    pub fn focused_multiline_field(&self)->bool{self.focus.is_some_and(|id|self.get(id.owner,id.id).is_some_and(|w|w.multiline&&!w.read_only))}
    pub fn reset_input_after_restore(&mut self) {
        self.unfocused_buttons = 0;
        self.widget_pointer=None;
        self.text_actions.clear();
        self.menus.reset_input();
        self.dialogs.reset_input();
        self.tooltips.reset_input();
        self.input = InputState::default();
        self.key_event_down.clear();
        self.key_previous_down=0;
        self.key_held_since.clear();
        self.pressed = None;
        self.hover = None;
        self.ignore_held = true;
    }
    /// Native client restore forgets only its old deliveries/capture/focus.
    /// The current physical input state and every peer's capture remain live;
    /// this is not a framework snapshot's global input reset.
    pub fn reset_client_input_after_restore(&mut self, owner: ClientId) {
        self.key_event_down.retain(|(client,_),_| *client != owner.0);
        self.key_held_since.retain(|(client,_,_),_|*client!=owner.0);
        self.text_actions
            .retain(|(client, _), _| *client != owner.0);
        self.events.retain(|event| event.widget.owner != owner.0);
        if self.focus.is_some_and(|value| value.owner == owner.0) {
            self.focus = None;
        }
        if self.pressed.is_some_and(|value| value.owner == owner.0) {
            self.pressed = None;
        }
        if self.hover.is_some_and(|value| value.owner == owner.0) {
            self.hover = None;
        }
        if self.activated.is_some_and(|value| value.owner == owner.0) {
            self.activated = None;
        }
        self.menus.reset_client_input_after_restore(owner.0);
        self.dialogs.reset_client_input_after_restore(owner.0);
        self.tooltips.reset_client_input_after_restore(owner.0);
    }

    pub fn client_ids(&self) -> impl Iterator<Item = u32> + '_ {
        self.clients
            .keys()
            .copied()
            .chain(self.cursor.map(|v| v.0))
            .chain(self.pointer_motion.as_ref().map(|v| v.0))
            .chain(self.title.as_ref().map(|v| v.0))
            .chain(self.window_policy.as_ref().map(|v| v.0))
            .chain(self.fullscreen.as_ref().map(|v| v.0))
            .chain(self.capture_scale.map(|v| v.0))
            .chain(self.presentation_scale.as_ref().map(|v| v.0))
            .chain(self.window_requests.size.as_ref().map(|v| v.0))
            .chain(self.window_requests.position.as_ref().map(|v| v.0))
            .chain(self.window_requests.visible.as_ref().map(|v| v.0))
            .chain(self.window_requests.minimized.as_ref().map(|v| v.0))
            .chain(self.window_requests.icon.as_ref().map(|v| v.0))
            .chain(self.window_requests.drag)
            .chain(self.window_requests.reset_shape)
            .chain(self.window_requests.ime_cursor_area.as_ref().map(|v|v.0))
            .chain(self.menus.client_ids())
            .chain(self.dialogs.client_ids())
            .chain(self.tooltips.client_ids())
            .chain(self.focus.map(|v| v.owner))
            .chain(self.events.iter().map(|v| v.widget.owner))
    }
    /// Consume only this client's retained UI events. Native menu adapters
    /// can select menu events without stealing ordinary widget events.
    /// Take `owner`'s queued events, all of them or only those of `kind`.
    pub fn drain_events(&mut self, owner: u32, kind: Option<&str>) -> Vec<UiEvent> {
        let mut selected = Vec::new();
        self.events.retain(|event| {
            if event.widget.owner == owner && kind.is_none_or(|k| event.kind == k) {
                selected.push(event.clone());
                false
            } else {
                true
            }
        });
        selected
    }
    /// Consume only a client's widget subtree. Events for a different modal
    /// worker remain queued until that worker acknowledges its own subtree.
    pub fn drain_subtree_events(&mut self, owner: u32, root: u32) -> Vec<UiEvent> {
        let belongs = |id:u32| {
            let mut current=Some(id);
            for _ in 0..4096 {
                let Some(id)=current else {return false};
                if id==root {return true;}
                current=self.clients.get(&owner).and_then(|widgets|widgets.get(&id)).and_then(|widget|widget.spec.parent);
            }
            false
        };
        let selected=self.events.iter().filter(|event|event.widget.owner==owner&&belongs(event.widget.id)).cloned().collect::<Vec<_>>();
        let ids=selected.iter().map(|event|event.widget.id).collect::<BTreeSet<_>>();
        self.events.retain(|event|event.widget.owner!=owner||!ids.contains(&event.widget.id));
        selected
    }
    pub fn install(&mut self, client: ClientId, specs: &[WidgetSpec]) -> Result<()> {
        let mut staged = self.clone();
        let owner = staged.clients.entry(client.0).or_default();
        for spec in specs {
            ensure!(!owner.contains_key(&spec.id), "duplicate widget id");
            owner.insert(
                spec.id,
                Widget {
                    editor: None,
                    spec: spec.clone(),
                    value: spec.value,
                    checked: spec.value > 0.5,
                },
            );
        }
        staged.validate()?;
        *self = staged;
        Ok(())
    }
    pub fn validate(&self) -> Result<()> {
        ensure!(self.capture_scale.is_none_or(|(_, scale)| matches!(scale, 1 | 2 | 4)), "capture scale");
        self.motions.validate(false, |owner, id| {
            self.clients
                .get(&owner)
                .is_some_and(|o| o.contains_key(&id))
        })?;
        self.menus.validate()?;
        self.dialogs.validate()?;
        self.tooltips.validate()?;
        ensure!(
            self.clients.len() <= 64
                && self.clients.values().map(BTreeMap::len).sum::<usize>() <= 4096
                && self.events.len() <= 256,
            "UI size limit"
        );
        let total_mask_bytes = self
            .clients
            .values()
            .flat_map(|o| o.values())
            .filter_map(|w| w.spec.hit_mask.as_ref())
            .map(|m| m.coverage.len() as u64)
            .sum::<u64>();
        ensure!(
            total_mask_bytes <= 128 * 1024 * 1024,
            "UI total hit coverage limit"
        );
        for owner in self.clients.values() {
            let mask_bytes = owner
                .values()
                .filter_map(|w| w.spec.hit_mask.as_ref())
                .map(|m| m.coverage.len() as u64)
                .sum::<u64>();
            ensure!(
                mask_bytes <= 64 * 1024 * 1024,
                "UI owner hit coverage limit"
            );
            for (id, widget) in owner {
                let s = &widget.spec;
                match &s.bitmap {
                    Some(menu::MenuBitmap::Pixels(p))=>ensure!(p.len()==menu::MenuBitmap::SIDE.pow(2),"invalid control bitmap"),
                    Some(menu::MenuBitmap::Asset(a))=>ensure!(!a.is_empty() && a.len()<=4096,"invalid control asset"),
                    None=>{}
                }
                // A retained viewport can bind press/release/held separately
                // for every control in the engine's 64-bit input namespace.
                ensure!(s.key_events.len()<=3*64 && s.key_events.iter().all(|event|event.buttons!=0&&!event.event.is_empty()&&event.event.len()<=128),"invalid widget key events");
                if let Some(mask) = &s.hit_mask {
                    mask.validate(s.rect)?;
                }
                ensure!(
                    !s.activate_on_press || s.kind == WidgetKind::Button,
                    "press activation requires a Button"
                );
                ensure!(s.kind==WidgetKind::Slider||s.slider_axis==SliderAxis::Horizontal,"slider axis requires a Slider widget");
                let slider_dimension = if s.slider_axis==SliderAxis::Vertical {s.rect[3]}else{s.rect[2]};
                ensure!(s.slider_inset.iter().all(|n|n.is_finite()&&*n>=0.) && (s.slider_inset==[0.,0.] || s.kind==WidgetKind::Slider && s.slider_inset.iter().sum::<f32>()<slider_dimension),"invalid slider thumb insets");
                ensure!(
                    *id == s.id
                        && rect_valid(s.rect)
                        && s.padding <= 8192
                        && s.gap <= 8192
                        && s.text_inset.iter().all(|&n| n <= 8192)
                        && s.text.len() <= 1024 * 1024
                        && (1..=512).contains(&s.text_size),
                    "invalid widget/bounds/text"
                );
                ensure!(
                    widget.value.is_finite()
                        && (0.0..=1.0).contains(&widget.value)
                        && s.value.is_finite()
                        && (0.0..=1.0).contains(&s.value),
                    "invalid UI value"
                );
                ensure!(
                    s.text.is_empty() || s.font.as_ref().is_some_and(|f| !f.is_empty()),
                    "text widget requires font alias"
                );
                if s.kind == WidgetKind::TextField {
                    ensure!(
                        s.max_length <= 65536
                            && s.text.chars().count() <= s.max_length as usize
                            && !s.text.chars().any(|c|c.is_control()&&!(s.multiline&&matches!(c,'\n'|'\r'|'\t'))),
                        "invalid text field length or committed text"
                    );
                }
                ensure!(s.on_activate.len() <= 128, "UI action count");
                let mut seen = BTreeSet::from([*id]);
                let mut p = s.parent;
                while let Some(id) = p {
                    ensure!(seen.len() <= 64 && seen.insert(id), "UI parent cycle/depth");
                    p = owner.get(&id).context("UI parent missing")?.spec.parent;
                }
            }
        }
        if let Some(f) = self.focus {
            ensure!(
                self.clients
                    .get(&f.owner)
                    .is_some_and(|c| c.contains_key(&f.id)),
                "saved UI focus missing"
            );
        }
        Ok(())
    }
    fn layout(&self, canvas: [u32; 2]) -> Result<Vec<Layout>> {
        self.validate()?;
        ensure!(
            canvas.iter().all(|v| *v > 0 && *v <= 8192),
            "UI canvas bounds"
        );
        fn resolve(
            id: u32,
            owner: &BTreeMap<u32, Widget>,
            cache: &mut BTreeMap<u32, Option<([f32; 4], [f32; 4], i32, bool, Vec<u32>, bool)>>,
            canvas: [u32; 2],
        ) -> Result<Option<([f32; 4], [f32; 4], i32, bool, Vec<u32>, bool)>> {
            if let Some(x) = cache.get(&id) {
                return Ok(x.clone());
            }
            let s = &owner.get(&id).context("UI widget missing")?.spec;
            if !s.visible {
                cache.insert(id, None);
                return Ok(None);
            }
            let (mut rect, mut clip, mut z, mut enabled, mut ancestry, mut modal) = (
                s.rect,
                [0., 0., canvas[0] as f32, canvas[1] as f32],
                s.z,
                s.enabled,
                vec![id],
                s.modal,
            );
            if let Some(p) = s.parent {
                let Some((pr, pc, pz, pe, pa, pm)) = resolve(p, owner, cache, canvas)? else {
                    cache.insert(id, None);
                    return Ok(None);
                };
                let ps = &owner[&p].spec;
                let pad = f32::from(ps.padding);
                rect[0] += pr[0] + pad;
                rect[1] += pr[1] + pad;
                if ps.flow != Flow::Absolute {
                    let offset: f32 = owner
                        .values()
                        .filter(|w| w.spec.parent == Some(p) && w.spec.id < id && w.spec.visible)
                        .map(|w| {
                            if ps.flow == Flow::Row {
                                w.spec.rect[2] + f32::from(ps.gap)
                            } else {
                                w.spec.rect[3] + f32::from(ps.gap)
                            }
                        })
                        .sum();
                    if ps.flow == Flow::Row {
                        rect[0] += offset;
                    } else {
                        rect[1] += offset;
                    }
                }
                let clipped = if ps.clip_children {
                    intersect(pc, pr)
                } else {
                    Some(pc)
                };
                let Some(c) = clipped else {
                    cache.insert(id, None);
                    return Ok(None);
                };
                clip = c;
                z = z.saturating_add(pz);
                enabled &= pe;
                ancestry.extend(pa);
                modal |= pm;
            }
            ensure!(rect_valid(rect), "UI layout overflow");
            let result = Some((rect, clip, z, enabled, ancestry, modal));
            cache.insert(id, result.clone());
            Ok(result)
        }
        let mut out = Vec::new();
        for (client, owner) in &self.clients {
            let mut cache = BTreeMap::new();
            for id in owner.keys() {
                if let Some((rect, clip, z, enabled, ancestry, modal)) =
                    resolve(*id, owner, &mut cache, canvas)?
                {
                    out.push(Layout {
                        id: WidgetId {
                            owner: *client,
                            id: *id,
                        },
                        rect,
                        clip,
                        z,
                        enabled,
                        ancestry,
                        modal,
                    });
                }
            }
        }
        out.sort_by_key(|l| (l.modal, l.z, l.id.owner, l.id.id));
        Ok(out)
    }
    pub fn tick(
        &mut self,
        mut frame: InputFrame,
        canvas: [u32; 2],
    ) -> Result<(Vec<(u32, Vec<WorldCommand>)>, bool)> {
        self.activated = None;
        self.widget_pointer=None;
        let raw = [frame.pointer_x, frame.pointer_y];
        if self.pointer_raw.is_some_and(|previous| previous != raw) {
            self.pointer_override = None;
        }
        self.pointer_raw = Some(raw);
        if let Some(point) = self.pointer_override {
            frame.pointer_x = point[0];
            frame.pointer_y = point[1];
        }
        let elapsed = std::mem::take(&mut self.pointer_elapsed).min(u32::MAX as u64) as u32;
        self.key_event_clock=self.key_event_clock.saturating_add(u64::from(elapsed));
        if let Some((owner, mut motion, aspect_fit)) = self.pointer_motion.take() {
            let surface = self.pointer_surface;
            let tolerance = if canvas.contains(&0) || surface.contains(&0) {
                [1, 1]
            } else if aspect_fit {
                let fixed = ((f64::from(surface[0]) / f64::from(canvas[0]))
                    .min(f64::from(surface[1]) / f64::from(canvas[1]))
                    * 65536.0) as u32;
                [fixed.wrapping_add(65535) >> 16; 2]
            } else {
                std::array::from_fn(|axis| {
                    let (a, b) = (canvas[axis], surface[axis]);
                    let fixed = if b > a {
                        b.wrapping_shl(16) / a
                    } else {
                        a.wrapping_shl(16) / b
                    };
                    fixed.wrapping_add(65535) >> 16
                })
            };
            if let Some(point) = motion.advance(
                elapsed,
                Some([frame.pointer_x, frame.pointer_y]),
                tolerance,
                self.pointer_window_focused.unwrap_or(true),
            ) {
                frame.pointer_x = point[0];
                frame.pointer_y = point[1];
                self.pointer_warp = Some((owner, point));
                self.pointer_override = Some(point);
            }
            if !motion.finished() {
                self.pointer_motion = Some((owner, motion, aspect_fit));
            }
        }
        if self.pointer_window_focused == Some(false) {
            // The host can zero its button snapshot on deactivation. Drop
            // capture before any release handler sees that snapshot, keeping
            // the current dialog, menu branch and keyboard focus intact.
            self.unfocused_buttons |= self.key_previous_down | frame.buttons_down;
            self.input.clear_all();
            self.pressed = None;
            self.key_event_down.clear();
            self.key_held_since.clear();
            self.key_previous_down = 0;
            self.dialogs.reset_input();
            self.menus.cancel_press();
            frame.buttons_pressed = 0;
            frame.buttons_down = 0;
        } else {
            self.unfocused_buttons &= frame.buttons_down & !frame.buttons_pressed;
            frame.buttons_down &= !self.unfocused_buttons;
        }
        if self.ignore_held {
            if frame.buttons_down == 0 {
                self.ignore_held = false;
            } else {
                frame.buttons_down = 0;
                frame.buttons_pressed = 0;
            }
        }
        // A modal dialog takes all input before menus and widgets.
        let (dialog_events, dialog_consumed) = self.dialogs.tick(frame, canvas)?;
        self.push_menu_events(dialog_events);
        if dialog_consumed {
            self.pressed = None;
            self.key_event_down.clear();
            self.key_previous_down=frame.buttons_down;
            self.key_held_since.clear();
            self.menus.reset_input();
            return Ok((vec![], true));
        }
        let (menu_events, menu_consumed) = self.menus.tick(frame, canvas)?;
        self.push_menu_events(menu_events);
        if menu_consumed {
            self.pressed = None;
            self.key_event_down.clear();
            self.key_previous_down=frame.buttons_down;
            self.key_held_since.clear();
            return Ok((vec![], true));
        }
        self.tick_widgets(frame, canvas)
    }
    fn push_menu_events(&mut self, menu_events: Vec<UiEvent>) {
        for event in menu_events {
            // Same retained-last-256 policy as ordinary widget events.
            if self.events.len() == 256 {
                self.events.remove(0);
            }
            self.events.push(event);
        }
    }
    /// A native menu (host presentation) chose `item` of `owner`'s menu
    /// `bar`: the same event a pointer activation would queue.
    pub fn activate_menu_item(&mut self, owner: u32, bar: u32, item: u32) -> Result<()> {
        let event = self.menus.activate_item(owner, bar, item)?;
        self.push_menu_events(vec![event]);
        Ok(())
    }
    fn tick_widgets(
        &mut self,
        frame: InputFrame,
        canvas: [u32; 2],
    ) -> Result<(Vec<(u32, Vec<WorldCommand>)>, bool)> {
        let layouts = self.layout(canvas)?;
        let pointer_moved=self.input.mouse_x!=frame.pointer_x||self.input.mouse_y!=frame.pointer_y;
        self.input.next_frame();
        self.input.on_mouse_move(frame.pointer_x, frame.pointer_y);
        let mouse = 1 << 16;
        let down = frame.buttons_down & mouse != 0;
        if (frame.buttons_pressed & mouse != 0)
            || (down && !self.input.is_mouse_down(VmMouseButton::Left))
        {
            self.input.on_mouse_down(VmMouseButton::Left);
        }
        if !down && self.input.is_mouse_down(VmMouseButton::Left) {
            self.input.on_mouse_up(VmMouseButton::Left);
        }
        for (bit, key) in [
            (1, VmKey::Enter),
            (2, VmKey::Space),
            (4, VmKey::ArrowLeft),
            (8, VmKey::ArrowRight),
            (16, VmKey::ArrowUp),
            (32, VmKey::ArrowDown),
            (64, VmKey::Tab),
            (crysirror_core::service::buttons::ESCAPE, VmKey::Escape),
            (
                crysirror_core::service::buttons::BACKSPACE,
                VmKey::Backspace,
            ),
        ] {
            if frame.buttons_pressed & bit != 0
                || (frame.buttons_down & bit != 0 && !self.input.is_key_down(key))
            {
                self.input.on_key_down(key);
            }
            if frame.buttons_down & bit == 0 && self.input.is_key_down(key) {
                self.input.on_key_up(key);
            }
        }
        let modal = layouts
            .iter()
            .rev()
            .find(|l| self.clients[&l.id.owner][&l.id.id].spec.modal)
            .map(|l| l.id);
        let allowed =
            |l: &Layout| modal.is_none_or(|m| m.owner == l.id.owner && l.ancestry.contains(&m.id));
        let interactive = |l: &Layout| {
            l.enabled
                && matches!(
                    self.clients[&l.id.owner][&l.id.id].spec.kind,
                    WidgetKind::Button
                        | WidgetKind::Toggle
                        | WidgetKind::Slider
                        | WidgetKind::TextField
                )
                && allowed(l)
        };
        let focusable = layouts
            .iter()
            .filter(|l| {
                interactive(l) && self.clients[&l.id.owner][&l.id.id].spec.keyboard_focusable
            })
            .map(|l| l.id)
            .collect::<Vec<_>>();
        if self.focus.is_none_or(|f| !focusable.contains(&f)) {
            self.focus = focusable
                .iter()
                .find(|id| !self.focus_suppressed.contains(&(id.owner, id.id)))
                .copied();
        }
        let text_tab = self
            .focus
            .filter(|_| self.input.vk_down_stock(0x09) && self.focused_text_field()&&!self.focused_multiline_field());
        let axis = self.focus.and_then(|id| {
            let spec = &self.clients[&id.owner][&id.id].spec;
            (spec.kind == WidgetKind::Slider).then_some(spec.slider_axis)
        });
        let text_field = self.focused_text_field();
        let range_editor = self.focus.is_some_and(|id| self.clients[&id.owner][&id.id].editor.is_some());
        let forward = self.input.vk_down_stock(0x09)&&!self.focused_multiline_field()
            || !range_editor && self.input.vk_down_stock(0x28) && axis != Some(SliderAxis::Vertical)
            || self.input.vk_down_stock(0x27) && axis.is_none() && !text_field;
        let backward = !range_editor && self.input.vk_down_stock(0x26) && axis != Some(SliderAxis::Vertical)
            || self.input.vk_down_stock(0x25) && axis.is_none() && !text_field;
        let navigation_owner=modal.map(|id|id.owner).or(self.pressed.map(|id|id.owner)).or(self.focus.map(|id|id.owner)).or_else(||layouts.last().map(|layout|layout.id.owner));
        let navigation_allowed=self.focus.map(|id|self.clients[&id.owner][&id.id].spec.keyboard_navigation)
            .or_else(||layouts.iter().rev().find(|layout|layout.enabled&&allowed(layout)&&Some(layout.id.owner)==navigation_owner&&!self.clients[&layout.id.owner][&layout.id.id].spec.key_events.is_empty()).map(|layout|self.clients[&layout.id.owner][&layout.id.id].spec.keyboard_navigation)).unwrap_or(true);
        if navigation_allowed && (forward || backward) && !focusable.is_empty() {
            let next = self.focus.and_then(|f| focusable.iter().position(|x| *x == f))
                .map(|n| if forward {(n + 1) % focusable.len()} else {(n + focusable.len() - 1) % focusable.len()})
                .unwrap_or(if forward {0} else {focusable.len() - 1});
            self.focus = Some(focusable[next]);
            self.focus_suppressed.remove(&(focusable[next].owner, focusable[next].id));
        }
        self.hover = layouts
            .iter()
            .rev()
            .find(|l| {
                interactive(l)
                    && self.clients[&l.id.owner][&l.id.id]
                        .spec
                        .hit_mask
                        .as_ref()
                        .map_or_else(
                            || hit(frame.pointer_x, frame.pointer_y, l.rect),
                            |m| m.hit(frame.pointer_x, frame.pointer_y, l.rect),
                        )
                    && hit(frame.pointer_x, frame.pointer_y, l.clip)
            })
            .map(|l| l.id);
        let pointer_owner=modal.map(|id|id.owner).or(self.pressed.map(|id|id.owner)).or(self.hover.map(|id|id.owner)).or(self.focus.map(|id|id.owner));
        self.widget_pointer=pointer_owner.map(|owner|(owner,[frame.pointer_x,frame.pointer_y]));
        let mouse_mask=crysirror_core::service::buttons::MOUSE_LEFT|crysirror_core::service::buttons::MOUSE_RIGHT|crysirror_core::service::buttons::MOUSE_MIDDLE;
        self.widget_pointer_buttons=(frame.buttons_down&mouse_mask,(frame.buttons_pressed|(frame.buttons_down&!self.key_previous_down))&mouse_mask);
        if pointer_moved {
            for id in &focusable {if self.clients[&id.owner][&id.id].spec.focus_follows_pointer {self.focus_suppressed.insert((id.owner,id.id));}}
            let pointer_focus=self.hover.filter(|id|self.clients[&id.owner][&id.id].spec.focus_follows_pointer&&self.clients[&id.owner][&id.id].spec.keyboard_focusable);
            if pointer_focus.is_some()||self.focus.is_some_and(|id|self.clients[&id.owner][&id.id].spec.focus_follows_pointer) {
                self.focus=pointer_focus;
                if let Some(id)=self.focus {self.focus_suppressed.remove(&(id.owner,id.id));}
            }
        }
        let hit_ui = layouts.iter().rev().any(|l| {
            allowed(l)
                && self.clients[&l.id.owner][&l.id.id]
                    .spec
                    .hit_mask
                    .as_ref()
                    .map_or_else(
                        || hit(frame.pointer_x, frame.pointer_y, l.rect),
                        |m| m.hit(frame.pointer_x, frame.pointer_y, l.rect),
                    )
                && hit(frame.pointer_x, frame.pointer_y, l.clip)
        });
        if let Some(id) = text_tab {
            self.record_text_action(id, WidgetTextActionKind::Tab)?;
        }
        let mut activate = None;
        if self.input.vk_down_stock(0x01) {
            self.pressed = self.hover;
            if self
                .hover
                .is_some_and(|id| self.clients[&id.owner][&id.id].spec.keyboard_focusable)
            {
                self.focus = self.hover;
                if let Some(id) = self.focus {
                    self.focus_suppressed.remove(&(id.owner, id.id));
                }
            }
            if let Some(id) = self
                .hover
                .filter(|id| self.clients[&id.owner][&id.id].spec.activate_on_press)
            {
                activate = Some(id);
            }
        }
        // Custom key delivery is engine-owned: native adapters receive a
        // retained event even though modal UI consumes the raw InputFrame.
        let key_owner=modal.map(|id|id.owner).or(self.pressed.map(|id|id.owner)).or(self.focus.map(|id|id.owner)).or_else(||layouts.last().map(|layout|layout.id.owner));
        let binding=|l:&&Layout|l.enabled&&allowed(l)&&Some(l.id.owner)==key_owner&&!self.clients[&l.id.owner][&l.id.id].spec.key_events.is_empty();
        let key_target=self.pressed.or(self.focus).and_then(|focused|layouts.iter().find(|layout|layout.id==focused&&binding(layout)).map(|layout|layout.id)).or_else(||layouts.iter().rev().find(binding).map(|l|l.id));
        let key_target=key_target.map(|target|{
            layouts.iter().find(|layout|layout.id==target).and_then(|layout|layout.ancestry.iter().find_map(|ancestor|{
                let id=WidgetId{owner:target.owner,id:*ancestor};
                let candidate=layouts.iter().find(|layout|layout.id==id)?;
                let spec=&self.clients[&id.owner][&id.id].spec;
                (candidate.enabled&&allowed(candidate)&&spec.key_event_scope&&!spec.key_events.is_empty()).then_some(id)
            })).unwrap_or(target)
        });
        let pressed_edges=frame.buttons_pressed|(frame.buttons_down&!self.key_previous_down);
        if let Some(id) = self.pressed {
            let w = self.clients.get_mut(&id.owner).and_then(|m| m.get_mut(&id.id));
            if let Some(w) = w {
                if let (Some(editor), Some(layout)) = (&mut w.editor, layouts.iter().find(|l|l.id==id)) {
                    let extend = pressed_edges & crysirror_core::service::buttons::MOUSE_LEFT == 0
                        || frame.buttons_down & crysirror_core::service::buttons::SHIFT != 0;
                    editor.point(frame.pointer_x as f32-layout.rect[0]-f32::from(w.spec.text_inset[0]),
                        frame.pointer_y as f32-layout.rect[1]-f32::from(w.spec.text_inset[1]), extend);
                }
            }
        }
        self.key_previous_down=frame.buttons_down;
        let mut key_events=Vec::new();
        if let Some(id)=key_target.filter(|_|self.pointer_window_focused!=Some(false)) {
            let previous=self.key_event_down.get(&(id.owner,id.id)).copied().unwrap_or(0);
            let pressed=pressed_edges;
            let released=previous&!frame.buttons_down;
            self.key_held_since.retain(|(owner,widget,bit),_|*owner==id.owner&&*widget==id.id&&frame.buttons_down&(1u64<<bit)!=0);
            for bit in 0..64u8 {if frame.buttons_down&(1u64<<bit)!=0 {self.key_held_since.entry((id.owner,id.id,bit)).or_insert(self.key_event_clock);}}
            for binding in &self.clients[&id.owner][&id.id].spec.key_events {
                let triggered=match binding.edge {
                    WidgetKeyEdge::Press=>binding.buttons&pressed!=0,
                    WidgetKeyEdge::Release=>binding.buttons&released!=0,
                    WidgetKeyEdge::Held=>self.key_held_since.iter().any(|((_,_,bit),start)|binding.buttons&(1u64<<bit)!=0&&self.key_event_clock.saturating_sub(*start)>u64::from(binding.delay_ms)),
                };
                if triggered {key_events.push(UiEvent{widget:id,kind:binding.event.clone(),value:1.,menu_bar:None});}
            }
            self.key_event_down.clear();
            self.key_event_down.insert((id.owner,id.id),frame.buttons_down);
        } else {self.key_event_down.clear();self.key_held_since.clear();}
        if self.input.vk_up_stock(0x01) {
            let pressed = self.pressed.take();
            if pressed.is_some()
                && pressed == self.hover
                && !pressed.is_some_and(|id| self.clients[&id.owner][&id.id].spec.activate_on_press)
            {
                activate = pressed;
            }
        }
        if (self.input.vk_down_stock(0x0d) || self.input.vk_down_stock(0x20)) && self.focus.is_some_and(|id|self.clients[&id.owner][&id.id].spec.keyboard_activation) {
            activate = self.focus;
        }
        let key_consumed=!key_events.is_empty();
        self.push_menu_events(key_events);
        let mut actions = Vec::new();
        if let Some(id) = self.focus.filter(|_| self.focused_text_field()) {
            let backspace = self.input.vk_down_stock(0x08);
            let mut submit = self.input.vk_down_stock(0x0d);
            let multiline=self.clients[&id.owner][&id.id].spec.multiline;
            let newline=submit&&multiline;
            let tab=self.input.vk_down_stock(0x09)&&multiline;
            if multiline{submit=false;}
            let cancel = self.input.vk_down_stock(0x1b);
            if submit || cancel {
                self.record_text_action(
                    id,
                    if cancel {
                        WidgetTextActionKind::Cancel
                    } else {
                        WidgetTextActionKind::Submit
                    },
                )?;
            }
            let w = self
                .clients
                .get_mut(&id.owner)
                .unwrap()
                .get_mut(&id.id)
                .unwrap();
            if let Some(editor) = &mut w.editor {
                editor.key(&mut w.spec, frame, pressed_edges);
                if backspace { editor.erase(&mut w.spec,true); }
                if newline { editor.replace(&mut w.spec,"\n"); }
                if tab { editor.replace(&mut w.spec,"\t"); }
            } else {
                if backspace { w.spec.text.pop(); }
                if newline&&w.spec.text.chars().count()<(w.spec.max_length as usize){w.spec.text.push('\n');}
                if tab&&w.spec.text.chars().count()<(w.spec.max_length as usize){w.spec.text.push('\t');}
            }
            if submit && !w.spec.text.is_empty() || cancel {
                if self.events.len() == 256 {
                    self.events.remove(0);
                }
                self.events.push(UiEvent {
                    menu_bar: None,
                    widget: id,
                    kind: if cancel { "cancel" } else { "submit" }.into(),
                    value: w.value,
                });
                if submit && !cancel {
                    if let Some(next) =
                        focusable
                            .iter()
                            .skip_while(|f| **f != id)
                            .skip(1)
                            .find(|f| {
                                self.clients[&f.owner][&f.id].spec.kind == WidgetKind::TextField
                                    && f.owner == id.owner
                            })
                    {
                        self.focus = Some(*next);
                    }
                }
            }
        }
        // Text fields focus on pointer release; only Enter submits them.
        if activate
            .is_some_and(|id| self.clients[&id.owner][&id.id].spec.kind == WidgetKind::TextField)
        {
            activate = None;
        }

        if let Some(id) = self.pressed.or(self.focus) {
            if let Some(l) = layouts.iter().find(|l| l.id == id) {
                let vertical=self.clients[&id.owner][&id.id].spec.slider_axis==SliderAxis::Vertical;
                let decrease=self.input.vk_down_stock(if vertical{0x26}else{0x25});
                let increase=self.input.vk_down_stock(if vertical{0x28}else{0x27});
                if self.clients[&id.owner][&id.id].spec.kind == WidgetKind::Slider
                    && ((self.pressed == Some(id) && down)
                        || self.clients[&id.owner][&id.id].spec.slider_keyboard && (decrease || increase))
                {
                    let w = self
                        .clients
                        .get_mut(&id.owner)
                        .unwrap()
                        .get_mut(&id.id)
                        .unwrap();
                    w.value = if self.pressed == Some(id) && down {
                        {
                            let origin=if vertical {l.rect[1]}else{l.rect[0]};
                            let extent=if vertical {l.rect[3]}else{l.rect[2]};
                            let pointer=if vertical {frame.pointer_y}else{frame.pointer_x} as f32;
                            ((pointer-origin-w.spec.slider_inset[0])/(extent-w.spec.slider_inset[0]-w.spec.slider_inset[1])).clamp(0.,1.)
                        }
                    } else {
                        (w.value
                            + if increase {
                                0.05
                            } else {
                                -0.05
                            })
                        .clamp(0., 1.)
                    };
                    activate = Some(id);
                }
            }
        }
        if let Some(id) = activate {
            self.activation_serial = self
                .activation_serial
                .checked_add(1)
                .context("UI activation serial exhausted")?;
            self.activated = Some(id);
            let w = self
                .clients
                .get_mut(&id.owner)
                .unwrap()
                .get_mut(&id.id)
                .unwrap();
            if w.spec.kind == WidgetKind::Toggle {
                w.checked = !w.checked;
                w.value = if w.checked { 1. } else { 0. };
            }
            actions.push((id.owner, w.spec.on_activate.clone()));
            if self.events.len() == 256 {
                self.events.remove(0);
            }
            self.events.push(UiEvent {
                menu_bar: None,
                widget: id,
                kind: if w.spec.kind == WidgetKind::Button {
                    "activate"
                } else {
                    "change"
                }
                .into(),
                value: w.value,
            });
        }
        let keyboard = (frame.buttons_pressed
            & (127
                | crysirror_core::service::buttons::ESCAPE
                | crysirror_core::service::buttons::BACKSPACE)
            != 0)
            && self.focus.is_some();
        Ok((
            actions,
            modal.is_some() || hit_ui || self.pressed.is_some() || keyboard || key_consumed,
        ))
    }
    fn frame_widgets(&self, canvas: [u32; 2], owner: Option<u32>) -> Result<Vec<Primitive>> {
        let mut out = Vec::new();
        for l in self.layout(canvas)? {
            if owner.is_some_and(|owner| l.id.owner != owner) {
                continue;
            }
            let w = &self.clients[&l.id.owner][&l.id.id];
            let s = &w.spec;
            if s.interaction_only {
                continue;
            }
            let order = [2_000_000_000 + i32::from(l.modal), l.z];
            let mut color = s.color;
            if !l.enabled {
                for c in &mut color[..3] {
                    *c /= 2;
                }
            } else if self.pressed == Some(l.id) {
                for c in &mut color[..3] {
                    *c = c.saturating_sub(25);
                }
            } else if self.hover == Some(l.id) || self.focus == Some(l.id) {
                for c in &mut color[..3] {
                    *c = c.saturating_add(24);
                }
            }
            if s.kind != WidgetKind::Label {
                out.push(rectangle(
                    l.id.owner,
                    l.id.id,
                    0,
                    l.rect,
                    Paint::Solid { color },
                    Some(l.clip),
                    order,
                ));
            }
            if let Some(bitmap)=&s.bitmap {
                bitmap.draw(&mut out,l.id.owner,l.id.id,l.rect,l.clip,order);
            }
            if s.kind == WidgetKind::Toggle && w.checked {
                let mut r = l.rect;
                r[0] += 5.;
                r[1] += 5.;
                r[2] = (r[2] - 10.).max(1.);
                r[3] = (r[3] - 10.).max(1.);
                out.push(rectangle(
                    l.id.owner,
                    l.id.id,
                    1,
                    r,
                    Paint::Solid {
                        color: [64, 210, 120, 255],
                    },
                    Some(l.clip),
                    order,
                ));
            }
            if s.kind == WidgetKind::Slider {
                let mut r = l.rect;
                let dimension=if s.slider_axis==SliderAxis::Vertical{3}else{2};
                r[dimension] = (r[dimension] * w.value).max(1.);
                out.push(rectangle(
                    l.id.owner,
                    l.id.id,
                    1,
                    r,
                    Paint::Solid {
                        color: [70, 170, 225, 255],
                    },
                    Some(l.clip),
                    order,
                ));
            }
            if let Some(editor) = &w.editor {
                if editor.paint(&l, s, self.focus == Some(l.id), &mut out, order) { continue; }
            }
            if !s.text.is_empty() {
                let mut r = l.rect;
                r[0] += f32::from(s.text_inset[0]);
                r[1] += f32::from(s.text_inset[1]);
                r[2] = (r[2] - 2. * f32::from(s.text_inset[0])).max(1.);
                r[3] = (r[3] - 2. * f32::from(s.text_inset[1])).max(1.);
                let text = if s.kind == WidgetKind::TextField {
                    if s.password {edit::masked(&s.text)}else if s.multiline{s.text.split('\n').skip(s.scroll_lines as usize).collect::<Vec<_>>().join("\n")}else{s.text.clone()}
                } else {
                    s.text.replace("{value}", &format!("{:.2}", w.value))
                };
                out.push(rectangle(
                    l.id.owner,
                    l.id.id,
                    2,
                    r,
                    Paint::Text {
                        text,
                        font: s.font.clone().context("UI font missing")?,
                        size: s.text_size,
                        color: s.text_color,
                        layout: if s.no_wrap{crysirror_core::service::UNWRAPPED_TEXT_LAYOUT}else{crysirror_core::service::SIMPLE_TEXT_LAYOUT}.into(),
                    },
                    Some(if s.kind == WidgetKind::TextField {
                        intersect(l.clip, l.rect).unwrap_or([0.; 4])
                    } else {
                        l.clip
                    }),
                    order,
                ));
            }
        }
        Ok(out)
    }
    pub fn frame(&self, canvas: [u32; 2]) -> Result<Vec<Primitive>> {
        let mut out = self.frame_widgets(canvas, None)?;
        out.extend(self.menus.frame(canvas)?);
        out.extend(self.tooltips.frame(canvas)?);
        out.extend(self.dialogs.frame(canvas)?);
        Ok(out)
    }
}
fn editable(owner: &BTreeMap<u32, Widget>, id: u32) -> bool {
    let Some(w) = owner.get(&id) else {
        return false;
    };
    w.spec.kind == WidgetKind::TextField && !w.spec.read_only && keyboard_target(owner,id)
}
fn keyboard_target(owner:&BTreeMap<u32,Widget>,id:u32)->bool {
    if !owner.get(&id).is_some_and(|w| w.spec.keyboard_focusable && w.spec.kind!=WidgetKind::Label &&
        !(w.spec.kind==WidgetKind::TextField && w.spec.read_only)) {
        return false;
    }
    let mut current = Some(id);
    let mut visited = BTreeSet::new();
    while let Some(id) = current {
        if !visited.insert(id) {
            return false;
        }
        let Some(w) = owner.get(&id) else {
            return false;
        };
        if !w.spec.visible || !w.spec.enabled {
            return false;
        }
        current = w.spec.parent;
    }
    true
}
fn hit(x: i32, y: i32, r: [f32; 4]) -> bool {
    inside_rect(
        x,
        y,
        (
            r[0].floor() as i32,
            r[1].floor() as i32,
            r[2].ceil() as i32,
            r[3].ceil() as i32,
        ),
    )
}

// The following coordinate mapping implementation is ported from RFVP.
pub struct UiSurfaceTransform {
    scale: f32,
    off_x: f32,
    off_y: f32,
    content_x: i32,
    content_y: i32,
    content_w: i32,
    content_h: i32,
}

impl UiSurfaceTransform {
    pub fn content_rect(&self) -> (i32, i32, i32, i32) {
        (
            self.content_x,
            self.content_y,
            self.content_w,
            self.content_h,
        )
    }
    pub fn new(virtual_size: (u32, u32), surface_size: (u32, u32)) -> Self {
        let vw = virtual_size.0.max(1) as f32;
        let vh = virtual_size.1.max(1) as f32;
        let sw = surface_size.0.max(1) as f32;
        let sh = surface_size.1.max(1) as f32;
        let scale = (sw / vw).min(sh / vh);
        let dst_w = vw * scale;
        let dst_h = vh * scale;
        let off_x = (sw - dst_w) * 0.5;
        let off_y = (sh - dst_h) * 0.5;
        Self {
            scale,
            off_x,
            off_y,
            content_x: off_x.round() as i32,
            content_y: off_y.round() as i32,
            content_w: dst_w.round() as i32,
            content_h: dst_h.round() as i32,
        }
    }
    pub fn map_x(&self, x: i32) -> i32 {
        (self.off_x + x as f32 * self.scale).round() as i32
    }
    pub fn map_y(&self, y: i32) -> i32 {
        (self.off_y + y as f32 * self.scale).round() as i32
    }
    pub fn map_w(&self, w: i32) -> i32 {
        ((w as f32 * self.scale).round() as i32).max(if w > 0 { 1 } else { 0 })
    }
    pub fn map_h(&self, h: i32) -> i32 {
        ((h as f32 * self.scale).round() as i32).max(if h > 0 { 1 } else { 0 })
    }
    pub fn map_rect(&self, x: i32, y: i32, w: i32, h: i32) -> (i32, i32, i32, i32) {
        (self.map_x(x), self.map_y(y), self.map_w(w), self.map_h(h))
    }
    pub fn scale_font(&self, size: f32) -> f32 {
        (size * self.scale).max(1.0)
    }
}

fn inside_rect(x: i32, y: i32, rect: (i32, i32, i32, i32)) -> bool {
    let (rx, ry, rw, rh) = rect;
    x >= rx && x < rx + rw && y >= ry && y < ry + rh
}

pub fn map_window_to_virtual(
    px: f64,
    py: f64,
    surface_size: (u32, u32),
    virtual_size: (u32, u32),
) -> Option<(i32, i32)> {
    let (sw_u, sh_u) = surface_size;
    let (vw_u, vh_u) = virtual_size;
    let sw = sw_u.max(1) as f64;
    let sh = sh_u.max(1) as f64;
    let vw = vw_u.max(1) as f64;
    let vh = vh_u.max(1) as f64;
    let scale = (sw / vw).min(sh / vh);
    let dst_w = vw * scale;
    let dst_h = vh * scale;
    let off_x = (sw - dst_w) * 0.5;
    let off_y = (sh - dst_h) * 0.5;
    if px < off_x || px >= off_x + dst_w || py < off_y || py >= off_y + dst_h {
        return None;
    }
    let vx = ((px - off_x) / scale) as i32;
    let vy = ((py - off_y) / scale) as i32;
    Some((vx.clamp(0, vw as i32 - 1), vy.clamp(0, vh as i32 - 1)))
}

impl UiSystem {
    fn checkpoint_widget_ids(&self,client:u32,roots:&[u32])->Result<BTreeSet<u32>> {
        let mut ids=BTreeSet::new();
        let Some(owner)=self.clients.get(&client)else{return Ok(ids)};
        ids.extend(roots.iter().filter(|id|owner.contains_key(id)).copied());
        for _ in 0..=64 {
            let count=ids.len();
            for (&id,widget) in owner{if widget.spec.parent.is_some_and(|parent|ids.contains(&parent)){ids.insert(id);}}
            if ids.len()==count{return Ok(ids)}
        }
        anyhow::bail!("checkpoint widget hierarchy depth")
    }
    pub(crate) fn checkpoint_scope(&self,client:u32,roots:&[u32])->Result<Self> {
        let ids=self.checkpoint_widget_ids(client,roots)?;
        let mut state=Self::default();
        if let Some(owner)=self.clients.get(&client){state.clients.insert(client,owner.iter().filter(|(id,_)|ids.contains(id)).map(|(id,w)|(*id,w.clone())).collect());}
        if let Some(owner)=state.clients.get(&client){ensure!(owner.values().all(|widget|widget.spec.parent.is_none_or(|id|owner.contains_key(&id))),"checkpoint widget roots require complete parent hierarchy");}
        state.motions=self.motions.clone();
        state.motions.retain_checkpoint_scope(client,&ids);
        state.focus=self.focus.filter(|id|id.owner==client&&ids.contains(&id.id));
        state.activation_serial=self.activation_serial;
        state.validate()?;
        Ok(state)
    }
    pub(crate) fn restore_checkpoint_scope(&mut self,client:u32,roots:&[u32],saved:&Self)->Result<()> {
        let mut ids=self.checkpoint_widget_ids(client,roots)?;
        if let Some(owner)=saved.clients.get(&client){ids.extend(owner.keys());}
        if let Some(owner)=self.clients.get_mut(&client){owner.retain(|id,_|!ids.contains(id));}
        if let Some(owner)=saved.clients.get(&client){self.clients.entry(client).or_default().extend(owner.clone());}
        self.motions.restore_checkpoint_scope(client,&ids,&saved.motions)?;
        // Host pointer/key observations and other scopes' focus survive.
        // Old delivered actions/captures never become fresh native input.
        self.events.retain(|e|e.widget.owner!=client||!ids.contains(&e.widget.id));
        if self.focus.is_some_and(|id|id.owner==client&&ids.contains(&id.id)){self.focus=saved.focus;}
        self.hover=self.hover.filter(|id|id.owner!=client||!ids.contains(&id.id));
        self.pressed=self.pressed.filter(|id|id.owner!=client||!ids.contains(&id.id));
        self.activated=self.activated.filter(|id|id.owner!=client||!ids.contains(&id.id));
        self.text_actions.retain(|(owner,id),_|*owner!=client||!ids.contains(id));
        self.key_event_down.retain(|(owner,id),_|*owner!=client||!ids.contains(id));
        self.key_held_since.retain(|(owner,id,_),_|*owner!=client||!ids.contains(id));
        self.focus_suppressed.retain(|(owner,id)|*owner!=client||!ids.contains(id));
        self.activation_serial=self.activation_serial.max(saved.activation_serial);
        self.validate()
    }
}
