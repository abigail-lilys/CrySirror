//! The Artemis native VM: the `.iet`/`.asb` tag stream, the tag queue and the
//! Lua 5.1 framework, executed through shared `crysirror-lua`.
//!
//! Two layers run under one dispatcher, as the native engine does:
//!
//! * the native tag stream: labels, `[calllua]`, `[jump]`/`[call]`/`[return]`,
//!   `[stop]` and the capability tags; `[lua]` blocks and `[calllua]` run the
//!   game's own Lua 5.1 source unchanged on the shared VM;
//! * the tag queue: `e:tag`/`e:enqueueTag` push command tables from Lua through
//!   [`crate::bindings::Bindings`], the crate's one `CLua` host, and every
//!   queued tag is dispatched exactly like a stream tag.
//!
//! `[wt]` is the native wait: while the queue still holds work the step yields
//! `WaitUntil(now)` and the next step drains it before the stream resumes; a
//! `[wt]` with an empty queue is satisfied and the stream continues. The
//! framework builds that wait from `tags.wt` → `syswait()` → `wait{time=0}`
//! (`system/adv/func.lua`), whose observable effect at time 0 is one frame
//! boundary; whether the original drains the `eq` deferral before or after that
//! frame is still Open, so the queue-conditional yield is the frozen model here.
//! A `[wait]` tag that needs the player yields `WaitForInput`.
//!
//! Stream tags and queued tags dispatch differently, which is what settles the
//! six names both tables own. A **stream** tag whose name the framework hands
//! to its own `tags.<name>` handler runs that handler first: the game's
//! executor rewrites such a command into `calllua tags.<name>`
//! (`system/adv/mainloop.lua:186-191`) and the handlers return `1` to consume
//! the command or `0` to let the native handler continue
//! (`system/adv/system.lua:248-304`, `system/adv/func.lua:466`). A **queued**
//! tag (`e:tag`/`e:enqueueTag`) is a native request: `syswait` queues
//! `{"wait"}` from inside `tags.wait`, so routing the queue through the same
//! filter would re-enter the handler forever. [`crate::host_map::DUAL_PRECEDENCE`]
//! records the six names, their native handler entry and their Lua definition.
//!
//! Dispatched names carry their contract in [`crate::host_map`]: an entry that
//! is `Open` or deliberately `Unsupported` fails visibly with its source file,
//! label and item index, a name that is neither native nor a `tags.<name>`
//! function fails the same way, and a Handled row without an implementation is
//! a contract/dispatcher disagreement, never a silent success. The `tags.<name>`
//! side is read from the handler table the framework installs with
//! `e:setTagFilter` (`system/adv/var.lua:31-32` installs the table it then
//! fills); before that install the Lua side has no handlers, as it has none in
//! the original.

use crate::bindings::{Bindings, EventSlot, MagicPath, ScriptSource};
use crate::host_map::{self, Route, State};
use crate::pfs::Pack;
use crate::save;
use crate::script::{self, Item, ItemKind, Script};
use crate::snapshot;
use crate::video::{VIDEO_MEDIA_ID, VideoTask, VideoTick};
use anyhow::{bail, ensure, Context, Result};
use crysirror_core::image_processing::{ImageJob, ImageProcessState, ImageResource, RgbaImage};
use crysirror_core::path::{Mount, VfsPath};
use crysirror_core::service::{
    buttons, AudioParameters, AudioPreparePhase, AudioRequest, CivilTimeQuery, CivilTimeState,
    ClientStorage, EncodedAudio, FontJob, FontLoadSource, FontLoadSpec, HostServices, InputFrame,
    MediaSourceOptions, SIMPLE_TEXT_LAYOUT,
};
use crysirror_core::state::{ClientId, Color, Command, Rect, Sprite, TextRun, Visual, VisualNode};
use crysirror_core::vm::VmYield;
use crysirror_core::Error as CoreError;
use crysirror_lua::value::Key;
use crysirror_lua::{Dialect, Lua, Value};
use crysirror_resource::Archive;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

/// Music channel.
pub const BGM_CHANNEL: u32 = 0;
/// Sound-effect channel.
pub const SFX_CHANNEL: u32 = 1;
/// Voice channel.
pub const VOICE_CHANNEL: u32 = 2;

/// Reserved scene handle for fullscreen `video` playback (`z = i32::MAX`).
const VIDEO_VISUAL_ID: u32 = 0xFFFF_FFF0;
/// Reserved scene handle for the screen-transition overlay sprite.
const TRANSITION_VISUAL_ID: u32 = 0xFFFF_FFE0;
/// Overlay draw order above stage layers (`0..2000+`) and below fullscreen video (`i32::MAX`).
const TRANSITION_VISUAL_Z: i32 = i32::MAX - 1;
/// Base upload identifier for synthesized transition and cropped animation textures.
const ADAPTER_UPLOAD_BASE: u32 = 0x9000_0000;

/// Native per-mille amplitude → shared mixer voice gain.
///
/// `sound_gain` (`system/media/sound.lua:125-133`) answers 0..1000 for its
/// 0..100 percent input, 1000 = unity, and the shared mixer multiplies samples
/// by `AudioParameters.gain` directly, so the quotient is the linear amplitude.
fn sound_gain(gain: i64) -> f32 {
    gain as f32 / 1000.
}

/// Native -1000..1000 stereo position → shared `AudioParameters.pan` 0..1.
///
/// `sound_pan` (`system/media/sound.lua:99-122`) answers -1000 (left) .. 1000
/// (right) with 0 centred; the shared pan is 0..1 with 0.5 centred. The
/// native law beyond the endpoints is not established, so the mapping is the
/// linear one both documents describe.
fn sound_pan(pan: i64) -> f32 {
    (pan as f32 + 1000.) / 2000.
}

/// Boot configuration read from the pack's `system.ini`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Boot {
    /// `BOOT` start-up script, pack-relative.
    pub script: String,
    /// `WIDTH`/`HEIGHT` stage extent.
    pub canvas: [u32; 2],
    /// `FPS` start-up frame rate; 60 when the ini omits the key.
    pub fps: u32,
    /// `SAVEPATH` write scope.
    pub save_path: String,
}

impl Boot {
    /// Reads `system.ini` from the mounted pack.
    pub fn read(pack: &Pack) -> Result<Self> {
        let bytes = pack
            .open("system.ini")
            .context("pack has no `system.ini` start-up contract")?;
        let text = std::str::from_utf8(&bytes).context("system.ini is not UTF-8")?;
        let mut width = None;
        let mut height = None;
        let mut fps = None;
        let mut boot = None;
        let mut save_path = None;
        let mut section = String::new();
        for line in text.split('\n') {
            let line = line.strip_suffix('\r').unwrap_or(line).trim();
            if line.is_empty() || line.starts_with(';') || line.starts_with("//") {
                continue;
            }
            if let Some(name) = line.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
                section = name.trim().to_ascii_uppercase();
                continue;
            }
            // The `[ANDROID]` override section keeps its own stage and boot key;
            // this build is the desktop profile, so only the base section counts.
            if section == "ANDROID" {
                continue;
            }
            let Some((key, value)) = line.split_once('=') else {
                bail!("system.ini: line `{line}` is not `KEY = VALUE`");
            };
            let value = value.trim().trim_matches('"').to_string();
            match key.trim().to_ascii_uppercase().as_str() {
                "WIDTH" => width = Some(number(&value, "WIDTH")?),
                "HEIGHT" => height = Some(number(&value, "HEIGHT")?),
                "FPS" => fps = Some(number(&value, "FPS")?),
                "BOOT" => boot = Some(value),
                "SAVEPATH" => save_path = Some(value),
                _ => {}
            }
        }
        // The start-up contract is required in full: a missing stage or write
        // scope would otherwise be replaced by a value this adapter invented.
        let script = boot.context("system.ini has no `BOOT` entry")?;
        let width = width.context("system.ini has no `WIDTH` entry")?;
        let height = height.context("system.ini has no `HEIGHT` entry")?;
        let save_path = save_path.context("system.ini has no `SAVEPATH` entry")?;
        Ok(Self {
            script,
            canvas: [width, height],
            fps: fps.unwrap_or(60),
            save_path,
        })
    }
}

fn number(value: &str, key: &str) -> Result<u32> {
    value
        .parse()
        .with_context(|| format!("system.ini: `{key}` is not a number: `{value}`"))
}

/// One running tag-stream frame: the items, the label map and the cursor.
#[derive(Clone, Debug)]
struct Frame {
    items: Arc<Vec<Item>>,
    labels: BTreeMap<String, usize>,
    at: usize,
    source: String,
    label: String,
}

/// Name of the synthetic end-of-branch jump the native compiler installs.
///
/// The bytes are the native ones: the appender (RVA 0x1ac48e) builds a
/// five-byte command name from file 0x3d7060, `\x0bgoto`, which cannot collide
/// with the user-visible `goto` name in the tag table. The dispatcher consumes
/// it before name lookup; so does this machine.
const INTERNAL_GOTO: &str = "\u{b}goto";

/// Links `[if]`/`[elseif]`/`[else]`/`[/if]` into the form the native runtime
/// executes.
///
/// The native appender (RVA 0x1ac260) is called once per parsed command:
/// `[if]` pushes the item's future index on a stack; `[elseif]`/`[else]`
/// append a synthetic `\x0bgoto` at the end of the previous branch and write
/// the open condition's `index` attribute to the next condition item (for
/// `elseif`) or to the first `else` body item; `[/if]` writes the open
/// condition's `index` and every pending synthetic jump to the item after
/// itself. At run time no branch state remains: a false condition stores its
/// `index` into the script cursor (handler 0x17d3f0 keeps `atoi(estimate) ==
/// 0`), a taken branch ends on the synthetic jump (handler 0x157230), and a
/// false chain falls from one condition to the next. The native error strings
/// sit at 0x7df7d8..0x7df8b0.
///
/// The native appender keeps the `else` and `/if` items themselves, but no
/// handler reads them; this port drops them after resolving the indices they
/// anchor. `loop`/`/loop` stay untouched
/// and keep their Open route.
fn link_branches(name: &str, items: Vec<Item>) -> Result<Vec<Item>> {
    struct OpenIf {
        /// Index in `out` of the open `if`/`elseif` item.
        condition: usize,
        /// Indices in `out` of the synthetic jumps this chain installed.
        jumps: Vec<usize>,
        else_seen: bool,
    }
    let mut out: Vec<Item> = Vec::with_capacity(items.len());
    let mut stack: Vec<OpenIf> = Vec::new();
    for item in items {
        let (tag_name, line) = match &item.kind {
            ItemKind::Tag { name, .. } => (name.as_str(), item.line),
            _ => {
                out.push(item);
                continue;
            }
        };
        match tag_name {
            "if" => {
                stack.push(OpenIf {
                    condition: out.len(),
                    jumps: Vec::new(),
                    else_seen: false,
                });
                out.push(item);
            }
            "elseif" => {
                let Some(open) = stack.last_mut() else {
                    bail!(
                        "{name}:{line:?}: `elseif` without an open `if` \
                         (native error 0x7df7fc)"
                    );
                };
                ensure_not_after_else(name, line, open.else_seen, "elseif", 0x7df7d8)?;
                out.push(internal_goto(&item));
                open.jumps.push(out.len() - 1);
                let target = out.len();
                set_index(&mut out[open.condition], target);
                out.push(item);
                open.condition = out.len() - 1;
            }
            "else" => {
                let Some(open) = stack.last_mut() else {
                    bail!(
                        "{name}:{line:?}: `else` without an open `if` \
                         (native error 0x7df824)"
                    );
                };
                ensure_not_after_else(name, line, open.else_seen, "else", 0x7df858)?;
                out.push(internal_goto(&item));
                open.jumps.push(out.len() - 1);
                open.else_seen = true;
                let target = out.len();
                set_index(&mut out[open.condition], target);
            }
            "/if" => {
                let Some(open) = stack.pop() else {
                    bail!(
                        "{name}:{line:?}: `/if` without an open `if` \
                         (native error 0x7df880)"
                    );
                };
                let target = out.len();
                // The native appender writes the open condition's `index`
                // only before an `else` marker (0x1ac8b4 skips the write when
                // the slot holds the -1 else marker): after an `else` the
                // condition's false target is the else body, not the end.
                if !open.else_seen {
                    set_index(&mut out[open.condition], target);
                }
                for jump in open.jumps {
                    set_index(&mut out[jump], target);
                }
            }
            _ => out.push(item),
        }
    }
    if let Some(open) = stack.last() {
        bail!(
            "{name}: an `if` is not closed by `/if` before the stream ends \
             (open condition item {})",
            open.condition
        );
    }
    Ok(out)
}

fn ensure_not_after_else(
    name: &str,
    line: Option<u32>,
    else_seen: bool,
    tag: &str,
    native_error: u32,
) -> Result<()> {
    ensure!(
        !else_seen,
        "{name}:{line:?}: `{tag}` after `else` (native error 0x{native_error:06x})"
    );
    Ok(())
}

/// The synthetic end-of-branch jump the native appender installs; its `index`
/// is filled in when the matching `/if` is seen.
fn internal_goto(origin: &Item) -> Item {
    Item {
        line: origin.line,
        source: origin.source.clone(),
        kind: ItemKind::Tag {
            name: INTERNAL_GOTO.to_string(),
            attrs: vec![("index".to_string(), Some("0".to_string()))],
        },
    }
}

/// Rewrites one item's `index` attribute. The native appender overwrites any
/// value the script wrote (0x1ac557), so the link pass does the same.
fn set_index(item: &mut Item, index: usize) {
    let ItemKind::Tag { attrs, .. } = &mut item.kind else {
        return;
    };
    attrs.retain(|(name, _)| name != "index");
    attrs.push(("index".to_string(), Some(index.to_string())));
}

/// Source location of one script item, without its payload.
#[derive(Clone, Debug)]
struct Located {
    source: String,
    line: Option<u32>,
}

/// A tag on its way to the dispatcher, with its origin.
#[derive(Clone, Debug)]
struct Tag {
    name: String,
    /// Attribute values as the bytes the script passed. Values are not text:
    /// `var data=` carries Pluto streams, and the native handler reads the
    /// stored bytes back out unchanged.
    attrs: Vec<(String, Option<Vec<u8>>)>,
    source: String,
    line: Option<u32>,
    index: usize,
    label: String,
}

impl Tag {
    fn located(&self) -> String {
        match self.line {
            Some(line) => format!("{}:{line}", self.source),
            None => self.source.clone(),
        }
    }

    fn origin(&self) -> String {
        format!(
            "{} (label `{}`, item {})",
            self.located(),
            self.label,
            self.index
        )
    }

    /// Text view of one attribute; lossy only for names and literals that are
    /// known ASCII (`file`, `label`, `mode`, …). Byte-valued consumers use
    /// [`Tag::attr_bytes`].
    fn attr(&self, key: &str) -> Option<std::borrow::Cow<'_, str>> {
        self.attrs
            .iter()
            .find(|(name, _)| name == key)
            .and_then(|(_, value)| value.as_deref())
            .map(String::from_utf8_lossy)
    }

    fn attr_bytes(&self, key: &str) -> Option<&[u8]> {
        self.attrs
            .iter()
            .find(|(name, _)| name == key)
            .and_then(|(_, value)| value.as_deref())
    }

    fn int(&self, key: &str) -> Result<Option<i64>> {
        let Some(raw) = self.attr(key) else {
            return Ok(None);
        };
        let value = raw.parse::<i64>().with_context(|| {
            format!(
                "{}: tag `{}`: `{key}` is not an integer: `{raw}`",
                self.origin(),
                self.name
            )
        })?;
        Ok(Some(value))
    }

    fn required_attr(&self, key: &str) -> Result<std::borrow::Cow<'_, str>> {
        self.attr(key)
            .with_context(|| format!("{}: tag `{}` requires `{key}`", self.origin(), self.name))
    }

    /// Rejects every attribute outside the accepted vocabulary.
    ///
    /// A handled tag may not silently ignore a native field: an attribute this
    /// leaf has not established fails visibly instead of being dropped. Two
    /// keys are transport rather than handler fields, so both are exempt for
    /// every tag instead of per-tag. `eq` is the enqueue switch `tag()`
    /// consumes (`system/adv/func.lua:4-6`) and the retail wrappers forward
    /// into the tables they hand on (`system/adv/image.lua:430-434`,
    /// `system/extend/image_sys.lua:85`), and no native handler has a literal
    /// for it. A positional element is the other: the framework's helpers fold
    /// a positional value into the named field but leave the positional key in
    /// the table they enqueue, as `wait()` does with `p["0"]` while setting
    /// `p.time` (`system/adv/func.lua:450-453`), and the container records
    /// write that shape directly (`ui.asb` item 769 is `wait 0="2000"`).
    fn only(&self, allowed: &[&str]) -> Result<()> {
        for (name, value) in &self.attrs {
            let positional = !name.is_empty() && name.bytes().all(|byte| byte.is_ascii_digit());
            if allowed.contains(&name.as_str()) || name == "eq" || positional {
                continue;
            }
            let written = match value {
                Some(value) => format!("{name}=\"{}\"", String::from_utf8_lossy(value)),
                None => format!("`{name}`"),
            };
            bail!(
                "{}: tag `{}`: attribute {written} is outside the accepted vocabulary {allowed:?}",
                self.origin(),
                self.name
            );
        }
        Ok(())
    }
}

/// One retained layer node and the last property sheet it stored.
///
/// The native tree is keyed by the `id` string (`lyc` 0x166f90 copies the id
/// bytes into the tree call at vtable `+0xb4`; `lyprop` resolves the same key
/// through the walker behind vtable `+0xa0`), so the adapter keys nodes by
/// the exact string. `handle` is the shared scene handle the node publishes
/// under: an integer id keeps its two's-complement bits, a path id gets an
/// adapter-allocated handle (`Machine::layer_handle`).
#[derive(Clone, Debug)]
struct Layer {
    /// Shared scene handle (`PutVisual`/`RemoveVisual`).
    handle: u32,
    /// Native draw order: the leading integer of the id path when there is
    /// one (`1.80` → 1, `500.100` → 500), else an adapter order. The native
    /// tree's sibling order is not established.
    z: i32,
    /// The submitted node, kept so a property update can be re-published with
    /// `PutVisual`.
    node: Option<VisualNode>,
    properties: PropertySheet,
    /// Message text of a text container (`print`, `ruby`…`/ruby`).
    text: MessageText,
    source_file: Option<String>,
    natural_size: Option<[u32; 2]>,
    shown: bool,
}

/// One accumulated run of message text.
///
/// `print data=` appends to the open run; `ruby text=`…`/ruby` wraps the base
/// text printed between them with its ruby annotation (the native buffers
/// `[engine+0x3574]` and `[engine+0x358c]`, flag `[engine+0x3570]`). The
/// native fitting call (window vtable `+0xc8`/`+0xd0`) and its overflow
/// branches stay Open.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MessagePart {
    /// Base text drawn on the line.
    pub base: String,
    /// Ruby annotation; `None` for a plain run.
    pub ruby: Option<String>,
}

/// The text of one message container, in `print` order.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct MessageText {
    parts: Vec<MessagePart>,
}

impl MessageText {
    /// One part per plain run or ruby block, in print order.
    pub fn parts(&self) -> &[MessagePart] {
        &self.parts
    }

    /// The base text as the native text layer would draw it.
    pub fn text(&self) -> String {
        self.parts.iter().map(|part| part.base.as_str()).collect()
    }

    fn is_empty(&self) -> bool {
        self.parts.is_empty()
    }

    fn push_plain(&mut self, data: &str) {
        match self.parts.last_mut() {
            Some(last) if last.ruby.is_none() => last.base.push_str(data),
            _ => self.parts.push(MessagePart {
                base: data.to_string(),
                ruby: None,
            }),
        }
    }

    fn push_ruby(&mut self, base: String, ruby: String) {
        self.parts.push(MessagePart {
            base,
            ruby: Some(ruby),
        });
    }
}

/// An open `ruby text=` block: the native buffers `[engine+0x3574]` (base
/// text of the current print run) and `[engine+0x358c]` (ruby text).
#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct OpenRuby {
    base: String,
    ruby: String,
}

/// One raw property sheet: the `lyprop` layer sheet or the current message
/// container's `font` record.
///
/// Values stay the bytes the script passed; consumers parse only the fields
/// with a shared destination (`lyprop alpha` → sprite tint). The rest stay as
/// parsed state until a shared transform/text surface exists.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PropertySheet {
    values: BTreeMap<String, String>,
}

impl PropertySheet {
    pub fn get(&self, name: &str) -> Option<&str> {
        self.values.get(name).map(String::as_str)
    }

    pub fn values(&self) -> &BTreeMap<String, String> {
        &self.values
    }
}

/// One `seton*` registration record (handler 0x1708b0).
///
/// The native body dispatches on the tag name string, stores the callback's
/// `file`/`label` (at `[engine+0xab0]` and the script-call queue built by
/// `0x1510c0`) and per-event selectors (`key` for `push`, `id` for the
/// layer/tween events, `button` for the window buttons). The pump that fires a
/// record hands the *tag it was registered with* back to the script: the
/// framework's `setonpush` writer folds `handler="calllua"`,
/// `function="setonpush_calllua"`, `key`/`adv`/`ui`/`btn` into one table
/// (`system/adv/keyconfig.lua:382-391`), and `setonpush_calllua` reads those
/// fields off the parameter it receives (`keyconfig.lua:85-95`), so the record
/// keeps the whole attribute sheet.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CallbackRecord {
    /// `file` attribute: the script the native callback would queue.
    pub file: Option<String>,
    /// `label` attribute.
    pub label: Option<String>,
    /// `key` selector (`setonpush`).
    pub key: Option<i64>,
    /// `id` selector (layer/tween events).
    pub id: Option<i64>,
    /// `button` selector (`setonwindowbutton`).
    pub button: Option<i64>,
    /// `penetration` flag (click/rollover/rollout/drag family).
    pub penetration: bool,
    /// `keyrepeat` flag (`setonpush`).
    pub key_repeat: bool,
    /// The registered tag's attribute sheet, in script order.
    pub attrs: Vec<(String, Option<Vec<u8>>)>,
}

/// One `lyevent` registration: which Lua function one layer event names.
///
/// `lyevent` is the layer form of the `seton*` family: `csvbtn3`
/// (`system/ui/button.lua:100`) writes one per button layer with
/// `click`/`over`/`out` naming framework handlers, and the native handler
/// (RVA 0x16a460) maps `type` through the six names at RVA 0x3deb54..0x3deb80
/// — `click`, `rollover`, `rollout`, `dragin`, `drag`, `dragout` — exactly the
/// six [`host_map::NativeEvent`] layer variants. The handler publishes the
/// event on the layer object's vtable `+0x80` (0x16a9b7) with the tag copy as
/// its payload; the hit pump reads that copy back and redispatches it as the
/// `calllua` its `handler` field names (see [`Machine::pump_input`]), so the
/// record keeps the whole sheet.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LayerEvent {
    /// Value: the Lua function the event names.
    pub handler: String,
    /// `penetration` attribute: whether the layer also reports the event when
    /// a layer above it is hit.
    pub penetration: bool,
    /// The registered tag's attribute sheet, in script order.
    pub attrs: Vec<(String, Option<Vec<u8>>)>,
}

/// The six `lyevent` attribute names and the event each selects.
const LAYER_EVENT_ATTRIBUTES: [(&str, host_map::NativeEvent); 6] = [
    ("click", host_map::NativeEvent::Click),
    ("rollover", host_map::NativeEvent::Rollover),
    ("rollout", host_map::NativeEvent::Rollout),
    ("dragin", host_map::NativeEvent::DragIn),
    ("drag", host_map::NativeEvent::Drag),
    ("dragout", host_map::NativeEvent::DragOut),
];

/// The six layer properties a `lytween` animates (handler RVA 0x16c600).
///
/// The body compares `param`'s value against these six literals — `alpha`
/// 0x7d8060, `left` 0x7d8008, `top` 0x7d8010, `xscale` 0x7d8110, `yscale`
/// 0x7d8118 and `rotate` 0x7d8068 — and folds each into the same property
/// names `lyprop` writes, which is why the animation result is published
/// through the `lyprop` sheet (the completion synthesises one, literal
/// `lyprop` at 0x16e969).
const TWEEN_PARAMS: [&str; 6] = ["alpha", "left", "top", "xscale", "yscale", "rotate"];

/// The attributes a `lytween` record is dispatched with.
///
/// The handler reads one folded triple — `param` naming a [`TWEEN_PARAMS`]
/// property, `from` and `to` its endpoints — and this list is that triple plus
/// the keys the framework's own wrapper passes through. `tween_loop`
/// (`system/adv/image.lua:494-513`) copies the caller's table, writes
/// `param`/`from`/`to` into the copy and dispatches it, so the property the
/// caller wrote stays in the tag: the retail title's records are
/// `systween id="500.4.1" alpha="0,255" time="500"` (`ui.asb`, items 267-271)
/// and reach the handler as `alpha="0,255"` **and** `param="alpha"
/// from="0" to="255"`. The source key is accepted as transport, the same way
/// the `lyevent` row accepts the wrapper's sibling keys; `zoom` is the one
/// caller key with no [`TWEEN_PARAMS`] spelling — the wrapper turns it into two
/// tags, `xscale` then `yscale` (`system/adv/image.lua:486-488`).
///
/// `handler`, `file`, `label` and `function` are the completion callback the
/// native body captures: 0x16e828..0x16e8a6 checks whether any of `file`
/// (0x3d8a68), `label` (0x3de200) or `handler` (0x3de208) is present, stores
/// the answer in the flag byte `[ebp-0xb1]` (0 at 0x16e89b, 1 at 0x16e8a6)
/// and, when set, builds the deferred command object
/// (`0x589b10` → `0x589d10` → `0x57fad0` at 0x16e8eb..0x16e920). The
/// framework's wrapper spells them `handler='calllua'`,
/// `["function"]='notify_wait'`, `sys=true`
/// (`system/adv/system.lua:205,217`), and its `call_lua` helper is the same
/// tag shape (`system/adv/system.lua:221-226`), so the `handler` value is the
/// tag name the completion dispatches and the rest are that tag's own keys.
/// The native completion carries the tag's whole attribute map: the copy
/// constructor at 0x5510c0 copies `[tag+0x1c]` into the deferred command, and
/// the dispatcher resolves `handler` (0x7de208) as the tag name and hands the
/// map to the call. `no` is one such caller key, read only by the callback:
/// `sback_view` (`system/ui/sceneback.lua:162`) dispatches
/// `tween{ id=…, alpha="0,1", time=…, handler="calllua",
/// ["function"]="sback_delay", no=(no)}` and `sback_delay(e, p)` (`...:169-176`)
/// compares `tn(p.no)` with `flg.sback.line`.
const TWEEN_ATTRIBUTES: &[&str] = &[
    "id", "param", "from", "to", "time", "msec", "delay", "ease", "sys", "event", "x", "y",
    "alpha", "rotate", "xscale", "yscale", "zoom", "handler", "file", "label", "function", "no",
];

/// The easing curves a tween can select.
///
/// The handler reads `ease` (0x7de594) and compares its value against thirty
/// literals at 0x3de59c..0x3de76c (`easein_quad` … `easeinout_bounce`); an
/// absent `ease` takes the zero index, i.e. no shaping. Only the two curves
/// this build can state are modelled: no `ease`/`ease="none"` (linear) and
/// `easeout_quad`, which is what the framework's own wrapper substitutes when
/// the caller omits `ease` (`system/adv/image.lua:493-495`) and what
/// `title_windows`' `ease="out"` becomes there. The other twenty-eight names
/// fail by name.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) enum TweenEase {
    /// No shaping: the value moves linearly between `from` and `to`.
    Linear,
    /// `1 - (1 - t)^2`: the quadratic ease-out the framework names.
    OutQuad,
}

impl TweenEase {
    fn apply(self, progress: f64) -> f64 {
        match self {
            TweenEase::Linear => progress,
            TweenEase::OutQuad => 1. - (1. - progress) * (1. - progress),
        }
    }
}

/// One running `lytween` animation (handler RVA 0x16c600).
///
/// The native record sits on the layer node and is advanced by the frame
/// registration list the tick walks at `0x14f644`; `lytweendel` (0x16eb50)
/// removes the records of one layer id. `time`/`msec` are the duration in
/// milliseconds (`time` 0x7de434 is read first, `msec` 0x7de780 is the
/// alternative key of the same value), `delay` 0x7de778 postpones the start,
/// and `from` 0x7debd0 / `to` 0x7dea64 are read with `atof` (0x6c879f) while
/// `time` and `delay` go through `atoi` (0x6cbcef).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct Tween {
    /// Layer id the animation writes (`id`, 0x7de38c, resolved through the
    /// same tree walk `lyprop` uses).
    id: String,
    /// One of [`TWEEN_PARAMS`].
    param: String,
    /// Start value (`from`).
    from: f64,
    /// End value (`to`).
    to: f64,
    /// Engine clock when the tag ran.
    start: u64,
    /// Milliseconds to wait before the first step (`delay`).
    delay: u64,
    /// Milliseconds the interpolation spans (`time`/`msec`).
    time: u64,
    /// Shaping curve (`ease`).
    ease: TweenEase,
    /// The command the native completion dispatches, if the record carried a
    /// `handler` (see [`TWEEN_ATTRIBUTES`]).
    completion: Option<TweenCompletion>,
}

/// The deferred tag one `lytween` record dispatches when it finishes.
///
/// The native body captures a command object when any of `file`/`label`/
/// `handler` is present (0x16e828..0x16e920); the framework's wrapper fills it
/// with `handler='calllua'` and `["function"]=<body>`
/// (`system/adv/system.lua:205,217`). The adapter keeps the handler as the
/// dispatched tag name and the callback keys as its attributes, so the run
/// goes through the same dispatcher every other tag uses.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct TweenCompletion {
    /// The tag name (`handler`).
    handler: String,
    /// The keys that belong to the dispatched tag: `file`, `label`,
    /// `function`, `sys` and the callback's own `no` (see
    /// [`TWEEN_ATTRIBUTES`]).
    attrs: Vec<(String, Option<Vec<u8>>)>,
}

/// One `slider` widget record, bound to its layer node.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Slider {
    /// The layer key the widget binds to (`slider id=`).
    pub layer: String,
    /// Position in the native per-mille range `0..=1000`.
    pub value: i64,
}

/// One inline link span over a message container's text.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TextLink {
    /// The message container the span was opened in.
    pub container: String,
    /// The jump target the span names (`link label=`).
    pub label: String,
    /// Optional target script (`link file=`); `None` keeps the running frame.
    pub file: Option<String>,
    /// Character offset of the span start in the container's text.
    pub start: usize,
    /// Character offset one past the span end.
    pub end: usize,
    /// Whether the span answers a press (`linkenable`/`linkdisable`).
    pub enabled: bool,
}

/// One open `link` block.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct OpenLink {
    container: String,
    label: String,
    file: Option<String>,
    start: usize,
}

/// One dynamic tag registration (`macroadd`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MacroTag {
    /// The label the tag seeks to.
    pub label: String,
    /// Optional target script; `None` keeps the running frame.
    pub file: Option<String>,
}

impl Tween {
    /// The value the animation holds at `now`, and whether it finished.
    fn sample(&self, now: u64) -> (f64, bool) {
        let elapsed = now.saturating_sub(self.start);
        if elapsed < self.delay {
            return (self.from, false);
        }
        if self.time == 0 {
            return (self.to, true);
        }
        let progress = ((elapsed - self.delay) as f64 / self.time as f64).min(1.);
        let value = self.from + (self.to - self.from) * self.ease.apply(progress);
        (value, progress >= 1.)
    }

    /// The property text the tween publishes for one sampled value.
    ///
    /// `alpha` stays an integer inside 0..=255 because that is the range the
    /// retained `Sprite` tint consumes (`lyprop` divides by 255.0 at
    /// 0x85be00); the geometry fields keep three decimals, the sheet stores
    /// them verbatim until a shared transform exists.
    fn publish(&self, value: f64) -> String {
        match self.param.as_str() {
            "alpha" => format!("{}", value.round().clamp(0., 255.) as i64),
            "left" | "top" => format!("{}", value.round() as i64),
            _ => {
                let text = format!("{value:.3}");
                text.trim_end_matches('0').trim_end_matches('.').to_string()
            }
        }
    }
}

/// The shared input bits the pump reads directly.
///
/// A key press is looked up through [`host_map::KEY_BINDINGS`], the key
/// code ↔ shared button table established from `csv_windows.tbl`'s
/// `advkey.def`; the pointer press is the one bit with no `setonpush` record
/// behind it, because the layer family is dispatched by `lyevent` instead.
const POINTER_BUTTON: u64 = buttons::MOUSE_LEFT;

/// Boot-path flag state written by the native mode tags.
///
/// Each field names the engine cell the handler writes (`docs/native-api/
/// artemis.md`): `alreadyread` `[engine+0xaa8]`, `writebacklog`
/// `[engine+0x35c8]`, `backlog` `[engine+0x35c9]`/`+0x35ca`, `hide`
/// `[engine+0x35a4]`/`+0x35a8`, `skip` `[engine+0x3430]`, `rclick`
/// `[engine+0xb93]`/`+0xb94`, `keyconfig` `[engine+0x40]`. The consumers
/// (message text, backlog drawing, input pump) are not modelled; the tag
/// contracts store the fields.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct TagFlags {
    /// `alreadyread mode=` (`mode != "0"`).
    pub already_read: bool,
    /// `writebacklog mode=`.
    pub write_backlog: bool,
    /// `backlog` fields.
    pub backlog: BacklogOptions,
    /// `hide` fields.
    pub hide: HideOptions,
    /// `automode` fields.
    pub automode: AutomodeOptions,
    /// `skip` fields.
    pub skip: SkipOptions,
    /// `rclick` fields.
    pub rclick: RclickOptions,
    /// `mouse` fields.
    pub mouse: MouseOptions,
    /// `keyconfig` role → key codes (`role=` atoi, `keys=` comma list).
    pub key_config: BTreeMap<i64, Vec<i64>>,
    /// The native `autosave` mode cell `[engine+0xbb4]` (0/1/2).
    pub autosave_mode: i64,
}

/// `backlog` tag fields (handler 0x166030).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct BacklogOptions {
    pub allowed: bool,
    pub include_font: bool,
    /// `messagelayer` value.
    pub message_layer: Option<String>,
    /// `layer` value.
    pub layer: Option<String>,
    /// `hide` comma list.
    pub hide: Vec<String>,
    /// `clear` flag.
    pub clear: bool,
}

/// `hide` tag fields (handler 0x165cf0).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct HideOptions {
    pub allowed: bool,
    /// `window` comma list: the window buttons the script allows.
    pub window: Vec<String>,
}

/// `automode` tag fields (handler 0x165420).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct AutomodeOptions {
    pub allowed: bool,
    /// `exec command="automode"` runtime switch (`0x145d20`).
    pub engaged: bool,
    pub layer: Option<String>,
    pub stop_by_click: bool,
    pub stop_by_stop: bool,
    /// `syncse` comma list.
    pub sync_se: Vec<String>,
}

/// `skip` tag fields (handler 0x165a20).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct SkipOptions {
    pub allowed: bool,
    /// `exec command="skip"` runtime switch.
    pub engaged: bool,
    pub unread: bool,
}

/// `rclick` tag fields (handler 0x15a290).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct RclickOptions {
    pub allowed: bool,
    pub file: Option<String>,
}

/// `mouse` tag fields (handler 0x159db0).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct MouseOptions {
    /// Last `left`/`top` pair the native window vtable `+0x70` warped to.
    pub x: Option<i64>,
    pub y: Option<i64>,
    pub hide: bool,
    /// `autohide` timeout in the native unit (milliseconds).
    pub autohide: i64,
}

/// One message-container layout spec written by `prohibit`/`indent`/
/// `wordparts` (handlers 0x1605b0/0x160bf0/0x1615c0), keyed by the current
/// container id `[engine+0x3450]` like the `scetween` maps. The text-layer
/// consumer stays Open with the rest of the message layout.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct MessageLayoutSpec {
    /// `prohibit head=` (punctuation that may not start a line).
    pub prohibit_head: Option<String>,
    /// `prohibit foot=`.
    pub prohibit_foot: Option<String>,
    /// `indent pair=`.
    pub indent_pair: Option<String>,
    /// `indent nest=`.
    pub indent_nest: Option<String>,
    /// `indent logicalrange=`.
    pub indent_logical_range: Option<String>,
    /// `indent range=`.
    pub indent_range: Option<String>,
    /// `wordparts parts=`.
    pub word_parts: Option<String>,
}

/// `glyph` tag fields (handler RVA 0x164000), one record per message
/// container.
///
/// The native handler stores the record in the map at `[engine+0x35dc]`, keyed
/// by the current container selection `[engine+0x3450]` (the same string
/// `chgmsg` keeps), and reads exactly seven literals: `layer` (0x7de98c),
/// `left` (0x7d8008), `top` (0x7d8010), `rplayer` (0x7de994), `rpleft`
/// (0x7de99c), `rptop` (0x7de9a4) and `homing` (0x7de9ac). It draws nothing
/// itself: the record is the state a per-frame path reads to place the
/// pointer glyph and its rollover target. That tick is not established, so
/// the record is the whole contract here.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct GlyphRecord {
    /// `layer` was present on the last call (`[record+5]`); `glyph` without
    /// `layer` is the framework's `glyph_del` and clears it
    /// (`system/extend/adv_mw.lua:187,200`).
    pub enabled: bool,
    /// `layer` attribute copied into the record (`[record+8]`).
    pub layer: String,
    /// `left`/`top`: `atoi` (0x6cbcef) target of the pointer glyph.
    pub left: Option<i32>,
    pub top: Option<i32>,
    /// `rplayer`: the rollover layer the glyph homes to.
    pub rplayer: Option<String>,
    /// `rpleft`/`rptop`: that layer's `atoi` target.
    pub rpleft: Option<i32>,
    pub rptop: Option<i32>,
    /// `homing`: the native compares the string against the literal `"0"`
    /// (0x164952) and stores `value != "0"` (`[record+4]`); `init.glyph`'s
    /// third slot is `0` (`system/csv_windows.tbl:72`).
    pub homing: bool,
}

/// One frame of a native `anime` timeline.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AnimationFrame {
    /// `file` of the frame. The linked form of the framework wrapper
    /// (`system/adv/image.lua:106-127`) sends a different file per frame; the
    /// message-window form (`system/extend/adv_mw.lua:187-194`) repeats one.
    pub file: String,
    /// `time` in milliseconds, `atoi` (0x6cbcef). `init` contributes the
    /// frame at 0; `add` carries the caller's value.
    pub time_ms: u64,
    /// `mask` read by the same file block (`0x3dd65c`, `0x16f7f2`/`0x16f85d`)
    /// and handed to the texture builder, so it belongs to the frame.
    pub mask: Option<String>,
    /// `clip` sheet crop rectangle `[x, y, width, height]`.
    #[serde(default)]
    pub clip: Option<[i32; 4]>,
}

/// One `anime` timeline (handler RVA 0x16f560), keyed by `id`.
///
/// `mode="init"` starts the timeline at `start_ms` (`loop` counted, `mask` and
/// `clip` recorded), `mode="add"` appends a frame at `time`, and `mode="end"`
/// stores the total `time`. Each `step()` samples the elapsed timeline and
/// submits the active frame's `VisualNode` through shared `HostServices`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Animation {
    /// `file` of the `init` call.
    pub file: String,
    /// `loop` from `init` through `atoi`; absent is the empty string, i.e. 0.
    /// The framework sends `-1` for a looping animation.
    pub loop_count: i64,
    /// Frames in arrival order; the `init` frame is the one at 0 ms.
    pub frames: Vec<AnimationFrame>,
    /// `mode="end"`'s `time`, i.e. the timeline length; `None` until the end
    /// call arrives.
    pub finish_ms: Option<u64>,
    /// Host clock when `mode="init"` created the timeline.
    #[serde(default)]
    pub start_ms: u64,
    /// Draw order resolved from the `id` path at initialization.
    #[serde(default)]
    pub z: i32,
    /// Dedicated visual handle when no `lyc` layer shares `id`.
    #[serde(default)]
    pub visual_handle: Option<u32>,
    /// Last published frame index on the shared scene.
    #[serde(default)]
    pub last_frame_index: Option<usize>,
}

/// Worker preparation stage of one audio request.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Stage {
    Resource,
    Voice,
}

/// Where a dispatched tag came from.
///
/// The two streams answer the six dual names differently: a stream tag is the
/// game framework's own command and passes the `tags.<name>` filter first, a
/// queued tag is a native request the Lua side already decided to issue.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Origin {
    Stream,
    Queue,
}

#[derive(Clone, Debug)]
struct PendingAudio {
    channel: u32,
    ticket: u64,
    stage: Stage,
    parameters: AudioParameters,
    /// A `span` that arrived before this entry's voice was live: the shared
    /// `SetPan` is a no-op without a playing voice, so it is submitted once the
    /// publication is ready, matching the native play-then-pan order.
    deferred_pan: Option<(f32, f32)>,
    /// A `sfade`/`sefade` that arrived before this entry's play was live: the
    /// shared `FadeGain` needs a voice to ramp, so it is submitted once the
    /// publication lands, after the play.
    deferred_gain: Option<(f32, f32)>,
    /// The prepared resource the play was handed off from. The shared table
    /// admits 256 handles per client and keeps each until released; a live
    /// playback keeps its own lease after the handle goes, so the handle is
    /// dropped once the publication lands (the BGI precedent).
    resource: Option<crysirror_core::service::AudioResourceHandle>,
}

/// One font job still on the shared font worker.
///
/// `fontinit` starts a job and the message draw resolves its binding from
/// [`Machine::fonts`] once [`Machine::poll_fonts`] reads the receipt.
#[derive(Clone)]
struct PendingFont {
    job: FontJob,
    /// The binding name the job was started under: the `fontinit` tag's
    /// `name` (else its `file`), or the face path a message draw opened.
    alias: String,
    /// The job was started by a text draw from a container face that is a
    /// pack path, not by `fontinit`. A draw that outruns a `fontinit` binding
    /// keeps naming that binding as loading; a draw that outruns its own
    /// face job defers the publication instead.
    face: bool,
}

/// One message-text publication a draw left for the frame whose
/// `poll_fonts` can hand back the face.
struct DeferredText {
    /// The tag that drew the text, for the retry's error locations.
    tag: Tag,
    /// The message container the text belongs to.
    container: String,
}

/// One `var system="unixtime"` answer still on the host clock worker.
///
/// The native body (0x17a88f) reads the CRT clock and writes the decimal
/// seconds before it returns. The host serves civil time on a worker, so the
/// tag leaves this record behind and the stream is held until the answer
/// lands; [`Machine::poll_pending_variable`] writes it, so the value exists
/// before any later stream item runs.
struct PendingVariable {
    /// The `name` attribute the answer is stored under.
    name: String,
    /// The tag's source location, for a failed sample.
    origin: String,
    query: Box<dyn CivilTimeQuery>,
}

/// One `scetween` transition track (`mode="add"`).
///
/// The native handler parses the spec and stores it in the list selected by
/// `type`; the draw path that plays it is not established, so these parsed
/// fields are the whole contract ([`host_map::SCETWEEN_HANDLER`]).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SceneTween {
    /// `param` slot (handler comparisons at RVA 0x15e9b2..0x15ef87).
    pub param: SceneTweenParam,
    /// `entire` prefix of `param`: the whole message window instead of one
    /// layer (`entireleft` 0x7de574 .. `entirerotate` 0x7d8050).
    pub entire: bool,
    /// `ease` name in [`host_map::SCETWEEN_EASES`] order.
    pub ease: &'static str,
    /// `diff` (`atof` 0x6c879f) normalized as the handler does: `alpha`
    /// divides by 255.0, `xscale`/`yscale` by 100.0 (0x85be00/0x85bde4).
    pub diff: f32,
    /// `time` milliseconds, falling back to `msec` (`atoi` 0x6cbcef);
    /// absent parses 0.
    pub time: i32,
    /// `delay` milliseconds; absent parses 0.
    pub delay: i32,
    /// `randomdelay`: false when absent or `"0"`, true otherwise.
    pub random_delay: bool,
}

/// `param` slot of one [`SceneTween`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum SceneTweenParam {
    /// `param="left"` (0x7d8008).
    Left,
    /// `param="top"` (0x7d8010).
    Top,
    /// `param="alpha"` (0x7d8060).
    Alpha,
    /// `param="xscale"` (0x7d8110).
    XScale,
    /// `param="yscale"` (0x7d8118).
    YScale,
    /// `param="rotate"` (0x7d8068).
    Rotate,
    /// An unlisted `param` (or none): the handler keeps its default slot 6.
    Unknown,
}

/// Transition tracks of one message container: the native maps at
/// `[engine+0x3550]`..`[engine+0x3568]`, keyed by the container id.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct MessageTransitions {
    /// `type="in"` (`[engine+0x3550]`).
    pub enter: Vec<SceneTween>,
    /// `type="out"` (`[engine+0x3558]`).
    pub exit: Vec<SceneTween>,
    /// `type="show"` (`[engine+0x3560]`).
    pub show: Vec<SceneTween>,
    /// `type="hide"` (`[engine+0x3568]`).
    pub hide: Vec<SceneTween>,
}

/// Backlog transition tracks the handler keeps on the renderer
/// (`[[engine+0x6c]+0x2bc]`..`+0x2e0`), outside the per-container maps.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct BacklogTransitions {
    /// `type="backlog_down_in"`.
    pub down_in: Vec<SceneTween>,
    /// `type="backlog_down_out"`.
    pub down_out: Vec<SceneTween>,
    /// `type="backlog_up_in"`.
    pub up_in: Vec<SceneTween>,
    /// `type="backlog_up_out"`.
    pub up_out: Vec<SceneTween>,
}

/// The list one `scetween` tag selects by its `type` (`mode="init"` clears it,
/// `mode="add"` appends to it).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TransitionList {
    Enter,
    Exit,
    Show,
    Hide,
    DownIn,
    DownOut,
    UpIn,
    UpOut,
}

impl TransitionList {
    /// The eight `type` names the handler compares (0x15e3dc..0x15e878 for the
    /// container lists, 0x1600ce..0x1604f9 for the renderer lists).
    fn from_type(name: &str) -> Option<Self> {
        Some(match name {
            "in" => Self::Enter,
            "out" => Self::Exit,
            "show" => Self::Show,
            "hide" => Self::Hide,
            "backlog_down_in" => Self::DownIn,
            "backlog_down_out" => Self::DownOut,
            "backlog_up_in" => Self::UpIn,
            "backlog_up_out" => Self::UpOut,
            _ => return None,
        })
    }
}

/// Splits the `entire` prefix off one `param` and maps the base name
/// (`left` 0x7d8008 .. `rotate` 0x7d8068; `entireleft` 0x7de574 ..
/// `entirerotate` 0x7d8050).
fn scene_tween_param(raw: &str) -> (SceneTweenParam, bool) {
    const BASE: [&str; 6] = ["left", "top", "alpha", "xscale", "yscale", "rotate"];
    let (name, entire) = match raw.strip_prefix("entire") {
        Some(rest) if BASE.contains(&rest) => (rest, true),
        _ => (raw, false),
    };
    let param = match name {
        "left" => SceneTweenParam::Left,
        "top" => SceneTweenParam::Top,
        "alpha" => SceneTweenParam::Alpha,
        "xscale" => SceneTweenParam::XScale,
        "yscale" => SceneTweenParam::YScale,
        "rotate" => SceneTweenParam::Rotate,
        _ => SceneTweenParam::Unknown,
    };
    (param, entire)
}

/// `atoi` (0x6cbcef): leading whitespace and sign, then decimal digits; no
/// digits yields 0 and trailing bytes are ignored.
fn atoi(raw: &str) -> i32 {
    let raw = raw.trim_start();
    let (negative, digits) = match raw.as_bytes().first() {
        Some(b'-') => (true, &raw[1..]),
        Some(b'+') => (false, &raw[1..]),
        _ => (false, raw),
    };
    let end = digits
        .bytes()
        .position(|byte| !byte.is_ascii_digit())
        .unwrap_or(digits.len());
    let value = digits[..end].parse::<i64>().unwrap_or(0);
    let value = if negative { -value } else { value };
    value.clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32
}

/// The `lyprop` attribute vocabulary (handler RVA 0x168e50).
///
/// Three groups feed it: the literals the handler compares in its property
/// section (`shadertexture` 0x7dea94, `clickablethreshold` 0x7deaa4,
/// `draggable` 0x7deab8, `dragarea` 0x7deac4, `intermediate_render`
/// 0x7dead0, `intermediate_render_mask` 0x7deae4, `alpha` 0x7d8060,
/// `file` 0x7d8a68, `id` 0x7de38c); the layer/text property name table at
/// `0x7d698c`–`0x7d6d84` (the `,left,`…`,layermode,` patterns and their
/// bare names); and the names the Lua framework queues into the same sheet
/// although the binary has no literal for them — `x`/`y` (aliases `lyc2`
/// folds into `left`/`top`, `system/adv/image.lua:439-440`), `zoom`
/// (`image.lua:441-442` also folds it into `xscale`/`yscale`; the string
/// does not occur anywhere in the executable), `anchorx`/`anchory`
/// (`image.lua:61-62,131,183`); and `clip`, which sits in the layer name
/// block at VA 0x7df630–0x7df6b0 (`anchorx,anchory,reversex,reversey,clip,
/// grayscale,colormultiply,shader,…`) and which `csvbtn3`/`btn_over`/
/// `btn_out`/`setBtnStat` queue onto a button layer's sheet
/// (`system/ui/button.lua`, `clip=` on every state switch). `eq`, which every `lyc2` call also carries,
/// is exempted for every tag at the queue seam (`Tag::only`) because no
/// native handler has a literal for it. A name outside these groups still
/// fails by name: the adapter does not silently drop fields it has not
/// established, even though the native lookup would.
const LYPROP_ATTRIBUTES: &[&str] = &[
    "id",
    "file",
    "shadertexture",
    "clickablethreshold",
    "draggable",
    "dragarea",
    "intermediate_render",
    "intermediate_render_mask",
    "alpha",
    "negative",
    "grayscale",
    "colormultiply",
    "left",
    "top",
    "width",
    "height",
    "entirealpha",
    "entireanchorx",
    "entireanchory",
    "entirerotate",
    "rotate",
    "size",
    "shadow",
    "outline",
    "rubysize",
    "rubyshadow",
    "rubyoutline",
    "spacetop",
    "spacemiddle",
    "spacebottom",
    "kerning",
    "rubykerning",
    "overflow",
    "entirexscale",
    "entireyscale",
    "xscale",
    "yscale",
    "color",
    "shadowcolor",
    "outlinecolor",
    "face",
    "rubyface",
    "anchorcenter",
    "visible",
    "vertical",
    "hung",
    "layermode",
    "align",
    "style",
    "x",
    "y",
    "zoom",
    "anchorx",
    "anchory",
    "clip",
];

/// The leading integer of a native layer id path (`1.80.mw.adv` → 1,
/// `500.100` → 500, `-273` → -273), via the engine `atoi` (0x6cbcef) on the
/// first component. `None` when the first component is not integer-led
/// (`basefont.font01`, `znotify`), whose native draw order is not established.
fn leading_index(id: &str) -> Option<i32> {
    let head = id.split('.').next().unwrap_or_default();
    let first = head.as_bytes().first()?;
    if !(first.is_ascii_digit() || *first == b'-' || *first == b'+') {
        return None;
    }
    Some(atoi(head))
}

/// One record colour: the framework writes `color="0xRRGGBB"` in the
/// `system/csv_windows.tbl` font records (`system/init.lua` copies the record
/// into the `font` tag unchanged).
fn text_color(raw: &str) -> Option<[u8; 3]> {
    let raw = raw.trim();
    let hex = raw
        .strip_prefix("0x")
        .or_else(|| raw.strip_prefix("0X"))
        .unwrap_or(raw);
    if hex.len() != 6 {
        return None;
    }
    let value = u32::from_str_radix(hex, 16).ok()?;
    Some([(value >> 16) as u8, (value >> 8) as u8, value as u8])
}

/// `atof` (0x6c879f): the longest leading decimal prefix, else 0.
fn atof(raw: &str) -> f32 {
    let raw = raw.trim_start();
    let mut end = raw.len();
    while end > 0 {
        if raw.is_char_boundary(end)
            && let Ok(value) = raw[..end].parse::<f64>()
        {
            return value as f32;
        }
        end -= 1;
    }
    0.0
}

/// One engaged `wait` predicate (handler 0x15c480) whose completion the step
/// boundary models. The native tick (0x1507d4) clears the wait status once
/// the predicate holds; the adapter keeps the clock deadline the tick
/// compares (`[engine+0xacc]`). The `video` and `scenario` predicates engage
/// the same cell with a deadline of the dispatch moment: their substrates are
/// Unsupported/Open here, so the native completion test ("not playing", "no
/// tween") holds at the first tick.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct ClockWait {
    /// Absolute host clock the wait resumes at (`[engine+0xacc]`).
    deadline: u64,
}

/// One engaged `wait` `se` predicate (handler 0x15c480): the native SE cell
/// pair `[engine+0xad3]`/`[engine+0xad4]` keyed by the `seplay` id in the SE
/// table `[engine+0x3968]`, whose play state the tick tests until it reaches
/// 0. The shared mixer exposes one channel per kind, so the adapter records
/// which id each channel currently carries (`se_ids`) and holds the wait
/// while that id is the channel's live or still-preparing play.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct SeWait {
    id: String,
}

/// What kind of screen transition a `trans` request names.
///
/// The native handler (RVA 0x172830) reads `type` first and branches on three
/// literals: `"0"` (0x7d7f1c) takes the instant path, `"1"` (0x7d7f18) builds
/// the alpha fade from the `time` attribute, `"2"` (0x7de378) builds the rule
/// transition from `rule` (0x7dec68) and `vague` (0x7ded0c).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum TransitionKind {
    /// `type="0"`: the switch happens at the dispatch frame; the handler writes
    /// the deadline cell `[engine+0xacc]` from the dispatch clock (0x17295c).
    Instant,
    /// `type="1"`: the alpha fade lasting `time` milliseconds.
    Fade,
    /// `type="2"`: the rule sheet `GameDataPath\<rule>.png` (0x173380 loads it
    /// with `width`/`height` from the sheet) with the `vague` mode.
    Rule { rule: String, vague: String },
}

/// One native `trans` request, as the handler receives it.
///
/// The adapter keeps the request and yields the transition's own window; the
/// pixel transition itself needs a shared transition surface the workspace
/// does not have yet.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Transition {
    kind: TransitionKind,
    /// `time` attribute as the native `atoi` (0x2cbcef) answered it; 0 when the
    /// attribute is absent on the forms that never read it.
    time: i64,
    /// `input` attribute through `atoi`, for the record: the handler itself
    /// compares the text (`"0"` at 0x7d7f1c, `"2"` at 0x7de378) and never reads
    /// it as a number. 0 when absent.
    input: i64,
}

impl Transition {
    /// Which transition form the request names.
    pub fn kind(&self) -> &TransitionKind {
        &self.kind
    }

    /// The `time` attribute in milliseconds.
    pub fn time(&self) -> i64 {
        self.time
    }

    /// The `input` attribute.
    pub fn input(&self) -> i64 {
        self.input
    }
}

/// Serializable state of an active screen transition driven across frames.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ActiveTransition {
    pub kind: TransitionKind,
    pub started_at_ms: u64,
    pub duration_ms: u64,
    pub allow_skip: bool,
}

/// Non-serializable host handles and worker jobs for the running transition.
struct TransitionRuntime {
    capture_job: Option<ImageJob>,
    old_frame: Option<Arc<dyn ImageResource>>,
    old_asset: Option<VfsPath>,
    rule_job: Option<ImageJob>,
    rule_image: Option<Arc<dyn ImageResource>>,
    rule_miss: bool,
    last_published_path: Option<VfsPath>,
    last_progress_milli: Option<u32>,
    published_visual: bool,
}

/// Decoding / materialization state for one cropped or masked animation frame.
enum AnimationPrep {
    Decoding {
        file_entry: String,
        clip: Option<[i32; 4]>,
        mask_entry: Option<String>,
        file_job: Option<ImageJob>,
        file_img: Option<Arc<dyn ImageResource>>,
        mask_job: Option<ImageJob>,
        mask_img: Option<Arc<dyn ImageResource>>,
    },
    Ready {
        asset: VfsPath,
        size: [u32; 2],
    },
}

/// The native Artemis machine.
///
/// The Lua side is [`Bindings`], the crate's one `CLua` host: Lua host calls
/// never reach the device services directly; they read the step's input and
/// clock, or enqueue tags, and every capability effect happens here in `step`,
/// where the caller's `HostServices` is borrowed.
pub struct Machine {
    pack: Arc<Pack>,
    client: ClientId,
    boot: Boot,
    lua: Lua,
    bindings: Bindings,
    frames: Vec<Frame>,
    /// Native layer nodes keyed by the exact `id` string (the native tree
    /// key). `handle` on the node is the shared scene handle.
    layers: BTreeMap<String, Layer>,
    /// Second keys one node answers to (`lyrename`, handler RVA 0x168000):
    /// the native tree inserts the *same* node under `to` (0x1681fc, the insert
    /// `lyc` uses) and leaves its own `id` alone, so the alias key resolves to
    /// the node key recorded here.
    layer_aliases: BTreeMap<String, String>,
    /// Layer image names the pack does not hold, as `lyc` resolved them
    /// (`image/bg/white` for the retail `game_start` mask). The native
    /// handler builds the layer without testing the entry, so the node stays
    /// image-less; the names are kept for diagnostics instead of failing the
    /// script.
    image_misses: BTreeSet<String>,
    /// Next adapter-allocated scene handle for a path-keyed node. Integer ids
    /// keep their `atoi` bits; the allocator starts in the negative half so
    /// the sample's small positive ids cannot collide.
    next_layer_handle: u32,
    /// Next adapter draw order for a path id without a leading integer.
    next_layer_z: i32,
    /// The open `ruby text=` block, if any (native `[engine+0x3570]`).
    ruby: Option<OpenRuby>,
    /// `avoid`: the input pump reads no event while `now` is below this
    /// deadline. The window is the tag's `time` (milliseconds), one frame
    /// when absent.
    input_avoid_until: u64,
    /// `unison`: the frame deadline the stream waits for, computed from the
    /// running tweens and pending workers when the tag ran.
    unison_deadline: Option<u64>,
    /// `slider` widgets keyed by the layer id they bind to.
    sliders: BTreeMap<String, Slider>,
    /// The layer node the backlog surface draws into (`backloglayer`).
    backlog_layer: Option<String>,
    /// Per-container text sheets: `font` pushes the sheet it replaces and
    /// `/font` restores it, falling back to [`Machine::default_font`].
    font_stacks: BTreeMap<String, Vec<BTreeMap<String, String>>>,
    /// The sheet `fontdefault` installed as the stack's bottom.
    default_font: BTreeMap<String, String>,
    /// Inline link spans per message container (`link`…`/link`).
    links: BTreeMap<String, Vec<TextLink>>,
    /// The open `link` block, if any.
    open_link: Option<OpenLink>,
    /// Whether link spans answer presses (`linkenable`/`linkdisable`).
    links_enabled: bool,
    /// Dynamic tag registrations (`macroadd`/`macrodel`).
    macros: BTreeMap<String, MacroTag>,
    /// `loop` pass counters keyed by frame source and label.
    loop_counts: BTreeMap<(String, String), u64>,
    /// The current native message-container id (`[engine+0x3450]`) and the
    /// stack `chgmsg`/`/chgmsg` keep at `[engine+0x3468]`..`[engine+0x3478]`.
    /// The id is also published as the native variable
    /// `s.current_message_layer`; the two are separate in the original too,
    /// since a script can write the variable without moving the selection.
    message_layer: Option<String>,
    message_layers: Vec<String>,
    /// Per-container draw mode the native `layered` attribute adjusts
    /// (`0x5dca30`: `layered="0"` -> -1, any other value -> +1, absent -> 0).
    message_layer_modes: BTreeMap<String, i32>,
    /// `scetween` tracks per message-container id (`[engine+0x3550]`..`+0x3568`).
    message_transitions: BTreeMap<String, MessageTransitions>,
    /// Renderer backlog `scetween` tracks (`[[engine+0x6c]+0x2bc]`..`+0x2e0`).
    backlog_transitions: BacklogTransitions,
    /// Layout specs per message-container id (`prohibit`/`indent`/`wordparts`).
    message_layouts: BTreeMap<String, MessageLayoutSpec>,
    /// `glyph` records per message-container id (`[engine+0x35dc]` keyed by
    /// the selection `[engine+0x3450]`, handler RVA 0x164000).
    glyphs: BTreeMap<String, GlyphRecord>,
    /// `anime` timelines keyed by the tag's own `id` (handler RVA 0x16f560).
    animations: BTreeMap<String, Animation>,
    /// Boot-path flag state written by the native mode tags.
    flags: TagFlags,
    /// One record per `seton*` registration, keyed by event and its selector.
    callbacks: BTreeMap<(host_map::NativeEvent, i64), CallbackRecord>,
    /// One record per `lyevent` registration, keyed by event and the layer id
    /// the event names. The id is the layer tree key, not its leading integer:
    /// `csvbtn3` registers `500.bt.2`, `500.bt.3`, … which share a prefix.
    layer_events: BTreeMap<(host_map::NativeEvent, String), LayerEvent>,
    /// Property sheets `lyprop` received for an id the flat layer map holds no
    /// node for. The native tree keys a path, and a parent named by a child's
    /// path exists there — `lydel id="500"` erases the whole `500` subtree
    /// (`ui.asb` item 237), and `lyprop id="500" visible="0"` toggles it
    /// (item 281) — while this adapter keys nodes by the exact `lyc` string.
    /// `csvbtn3` places a button by tagging `lyprop` on the parent
    /// (`500.bt.2 left=339 top=628`, `system/ui/button.lua:63`) whose only
    /// child is the image (`500.bt.2.0`), so the sheet is kept here and read
    /// back as the ancestor origin of a hit rectangle.
    detached_sheets: BTreeMap<String, PropertySheet>,
    /// Message-container records that outlived their layer node.
    ///
    /// The native container records live in engine-level maps keyed by the
    /// current container id (`[engine+0x3550]..+0x3568`, key `[engine+0x3450]`)
    /// beside the layer tree; `lydel` (0x167e80) only walks the tree
    /// (0x1dc890). The framework depends on that split: `notify`
    /// (`system/adv/system.lua:189-216`) sets `znotify`'s font through
    /// `set_textfont`, which runs once per name/id (`system/init.lua:429-436`),
    /// and deletes the layer at the end of every notification — the next
    /// notification prints again with no `font` tag, so the record carrying
    /// `face`/`size`/… must still be there. The adapter stores the record on
    /// the layer, so `lydel` parks the sheet here and `ensure_layer` restores
    /// it; the text buffer belongs to the drawable node and starts empty.
    text_container_records: BTreeMap<String, PropertySheet>,
    /// Running layer animations (`lytween`), advanced once per frame.
    tweens: Vec<Tween>,
    /// The native tween set `[engine+0x3608]` is open (`tweenset`, handler
    /// 0x16f140 allocates it, `/tweenset` at 0x16f200 destroys it). While it
    /// is open `lytween` joins the set instead of starting on the node
    /// (0x16de96 and 0x16e629 both branch on the cell and skip the node's own
    /// start call), so the records wait here until the set closes.
    tween_set: bool,
    /// `lytween` records taken while the set was open; `/tweenset` starts them
    /// together, which is the shape the two retail sites need
    /// (`system/extend/image_fg.lua:296-300` runs two `yscale` tweens on one
    /// layer between the pair, `system/adv/image.lua:522-545` runs a
    /// `複数tween` chain).
    deferred_tweens: Vec<Tween>,
    /// The message view's blank-line suppression, the one argument `rt`
    /// passes to `[engine+0x10]+0x5c` vtable `+0xd4` (handler 0x15d3a0 reads
    /// `omitblankline`, compares it with `"0"` and passes the negation).
    /// Nothing in the shared text surface consumes it yet — the native
    /// fitting/draw path is Open — so it is named state, not a silent drop.
    omit_blank_line: bool,
    /// The registered layer the pointer was over on the previous step, for
    /// the `rollout`/`rollover` pair the native pump sends on a hover change.
    hover: Option<String>,
    /// Last `caption data=` title published through the engine log; the host
    /// has no window-title surface.
    caption: String,
    pending_audio: Vec<PendingAudio>,
    pending_fonts: Vec<PendingFont>,
    /// A `var system="unixtime"` answer the host civil clock has not produced
    /// yet (`host_map::SystemValue::UnixSeconds`).
    pending_variable: Option<PendingVariable>,
    /// `fontinit` binding name (the tag's `name`, else its `file`) → the
    /// canonical library alias the worker published for it. The message
    /// record's `face` is the binding name; the shared `TextRun` only knows
    /// the canonical alias. A container face that is a pack path instead of a
    /// binding is bound here under the path itself (`publish_message_text`).
    fonts: BTreeMap<String, String>,
    /// Message containers whose `TextRun` a draw had to leave for a later
    /// frame because its face was still on the font worker.
    deferred_text: BTreeMap<String, DeferredText>,
    /// `takess`/`savess` frame captures on the shared renderer. Their `Ready`
    /// product is a per-frame texture lease the renderer preserves while a
    /// reader holds it, so the job is polled and the product dropped as soon
    /// as it lands — abandoning the job (the old behaviour) accumulates one
    /// full-frame texture per capture until the 256 MiB cache cap trips.
    pending_captures: Vec<(&'static str, ImageJob)>,
    /// Next upload id minted for synthesized transition / cropped animation textures.
    next_upload_id: u32,
    /// Running fullscreen `video` playback over `HostServices::media_*`.
    active_video: Option<VideoTask>,
    /// Layer-bound `video id=…` clips (`movie_play` `id=2`, `ogv_play`'s
    /// `.m.a` node): non-blocking playback keyed by the layer id. A `lydel`
    /// of the layer or its parent subtree finishes the clip; `advance_video`
    /// polls its frames each step.
    layer_videos: BTreeMap<String, VideoTask>,
    /// Running screen transition (`trans` type 1 fade or type 2 rule+vague).
    active_transition: Option<ActiveTransition>,
    /// Non-serializable host resources for the running screen transition.
    transition_runtime: Option<TransitionRuntime>,
    /// Decoded/cropped texture cache for `anime` frames carrying `clip`/`mask`.
    animation_cache: BTreeMap<(String, Option<[i32; 4]>, Option<String>), AnimationPrep>,
    /// Sprite layers waiting for an async clipped image decode to complete.
    pending_clip_layers: BTreeSet<String>,
    /// Scene handles retired by an imported/loaded slot awaiting host removal.
    stale_visual_handles: Vec<u32>,
    /// True after a slot scene install when `HostServices` needs visual sync.
    pending_visual_resync: bool,
    /// Label of the executing item, used in failure locations.
    label: String,
    item_index: usize,
    /// Monotonic index of dispatched queued tags, for their failure locations.
    queued_index: usize,
    /// Host clock of the running step.
    now: u64,
    /// Frames advanced by this machine.
    frame: u64,
    /// Input of the running step.
    input: InputFrame,
    /// A click wait (`[wait]`/`[@]`) yielded `WaitForInput`; the next step
    /// leaves status 1 before the stream resumes.
    click_wait: bool,
    /// Per-step transient flag: true once this `step()`'s push edge has already
    /// consumed one `@` click wait (or was consumed by `pump_input()` opening/
    /// activating a handler), so a single tap cannot skip two `@` waits.
    click_consumed: bool,
    /// The previous step's physical press edge consumed one `@`; the framework
    /// (`system/adv/adv.lua:188` `adv_click` + `system/adv/vsync.lua:110-113`)
    /// turns that same press into `e:overrideKey{key=124, status=32}` on the
    /// next frame. This carries that echo across the step boundary.
    push_echo_pending: bool,
    /// The current step ignores a framework override push because it is the
    /// echo of the previous step's physical press (already consumed by `@`).
    push_echo_suppress: bool,
    /// The `keyconfig` role 14 control-skip key (`17,140`, CTRL) is held: the
    /// framework's `setoncontrolskipin/out` records fired and the click wait
    /// advances like skip mode.
    control_skip: bool,
    /// A `wait` predicate is engaged (`wait{time=…}` and its siblings); the
    /// next step resumes when the deadline has been reached and leaves the
    /// wait status 0 (the native tick 0x1507d4 clears it there).
    clock_wait: Option<ClockWait>,
    /// The `wait{se=…}` predicate: held until the named SE id is no longer
    /// the live play of its shared channel (`[engine+0xad3]`/`+0xad4`).
    se_wait: Option<SeWait>,
    /// The `seplay` id each shared audio channel (BGM, SFX, VOICE) currently
    /// carries; a `wait{se=…}` whose id is absent here has play state 0.
    se_ids: [Option<String>; 3],
    /// The last native `trans` request (`[engine+0x3604]` keeps its id).
    transition: Option<Transition>,
    /// The stream is not advancing: a `[stop]` parked it, the container ran
    /// out of items, the script stack emptied, or the engine exit ran.
    halted: bool,
    /// The native `exit` handler wrote status 14 (0x157f82). That is the one
    /// status the tick's jump table leaves the engine for (0x14f7c5); every
    /// other halt above parks the stream while the tick keeps running.
    exited: bool,
}

impl Machine {
    /// Boots from the pack's own `system.ini`.
    pub fn boot(client: ClientId, pack: Pack) -> Result<Self> {
        let boot = Boot::read(&pack)?;
        Self::boot_with(client, pack, boot)
    }

    /// Boots with an explicit configuration (the adapter's `Config`).
    ///
    /// Nothing runs here: the first [`Machine::step`] executes the stream, so
    /// two boots of the same pack yield the same first wait.
    pub fn boot_with(client: ClientId, pack: Pack, boot: Boot) -> Result<Self> {
        let bytes = pack
            .open(&boot.script)
            .with_context(|| format!("BOOT script `{}` is missing from the pack", boot.script))?;
        let frame = Self::frame(&boot.script, &bytes)?;
        let mut lua = Lua::with_dialect(Dialect::Lua51);
        let pack = Arc::new(pack);
        let source: Arc<dyn ScriptSource> = pack.clone();
        let mut bindings = Bindings::new(source)?;
        bindings.set_canvas(boot.canvas);
        // The engine seeds two identity variables of its own table: the
        // framework reads `s.engineversion` (`system/init.lua:507`) and never
        // writes it, and both appear as the first two records of the shipped
        // `savedata/system.dat` with the values the identity strings carry
        // (`Rev.3083`, container version 1003). `s.savepath` is seeded from
        // `boot.save_path` (`Mount::Save` relative scope) and preserved when
        // loading `system.dat`; `s.datapath` holds a host directory name in
        // the sample and is not seeded here.
        bindings.set_variable("s.engineversion", "3083");
        bindings.set_variable("s.savedataversion", "1003");
        bindings.set_variable("s.savepath", &boot.save_path);
        // The engine registers `pluto` as a static module next to the `CLua`
        // class (module table VA 0x89411c); the framework calls it from
        // `system/adv/fileio.lua` and boot stops at the first call without it.
        crate::pluto::install(&mut lua)?;
        Ok(Self {
            pack,
            client,
            boot,
            lua,
            bindings,
            frames: vec![frame],
            layers: BTreeMap::new(),
            layer_aliases: BTreeMap::new(),
            image_misses: BTreeSet::new(),
            next_layer_handle: 0x8000_0000,
            next_layer_z: 2_050_000_000,
            ruby: None,
            message_layer: None,
            message_layers: Vec::new(),
            message_layer_modes: BTreeMap::new(),
            message_transitions: BTreeMap::new(),
            backlog_transitions: BacklogTransitions::default(),
            message_layouts: BTreeMap::new(),
            glyphs: BTreeMap::new(),
            animations: BTreeMap::new(),
            flags: TagFlags::default(),
            callbacks: BTreeMap::new(),
            layer_events: BTreeMap::new(),
            detached_sheets: BTreeMap::new(),
            text_container_records: BTreeMap::new(),
            tweens: Vec::new(),
            tween_set: false,
            deferred_tweens: Vec::new(),
            omit_blank_line: false,
            hover: None,
            caption: String::new(),
            pending_audio: Vec::new(),
            pending_fonts: Vec::new(),
            pending_variable: None,
            fonts: BTreeMap::new(),
            deferred_text: BTreeMap::new(),
            pending_captures: Vec::new(),
            next_upload_id: ADAPTER_UPLOAD_BASE,
            active_video: None,
            layer_videos: BTreeMap::new(),
            active_transition: None,
            transition_runtime: None,
            animation_cache: BTreeMap::new(),
            pending_clip_layers: BTreeSet::new(),
            stale_visual_handles: Vec::new(),
            pending_visual_resync: false,
            input_avoid_until: 0,
            unison_deadline: None,
            sliders: BTreeMap::new(),
            backlog_layer: None,
            font_stacks: BTreeMap::new(),
            default_font: BTreeMap::new(),
            links: BTreeMap::new(),
            open_link: None,
            links_enabled: true,
            macros: BTreeMap::new(),
            loop_counts: BTreeMap::new(),
            label: "first".to_string(),
            item_index: 0,
            queued_index: 0,
            now: 0,
            frame: 0,
            input: InputFrame::default(),
            click_wait: false,
            click_consumed: false,
            push_echo_pending: false,
            push_echo_suppress: false,
            control_skip: false,
            clock_wait: None,
            se_wait: None,
            se_ids: [None, None, None],
            transition: None,
            halted: false,
            exited: false,
        })
    }

    fn frame(name: &str, bytes: &[u8]) -> Result<Frame> {
        let script = script::parse(name, bytes)?;
        let items = match script {
            Script::Tags(items) | Script::Asb(items) => items,
            Script::Lua { .. } => bail!("{name}: a tag stream is required, this is Lua source"),
        };
        let items = link_branches(name, items)?;
        let labels = items
            .iter()
            .enumerate()
            .filter_map(|(index, item)| match &item.kind {
                ItemKind::Label(name) => Some((name.clone(), index)),
                _ => None,
            })
            .collect();
        Ok(Frame {
            items: Arc::new(items),
            labels,
            at: 0,
            source: name.to_string(),
            label: String::new(),
        })
    }

    /// Stage extent from `system.ini`.
    pub fn canvas(&self) -> [u32; 2] {
        self.boot.canvas
    }

    /// Boot configuration in force.
    pub fn boot_config(&self) -> &Boot {
        &self.boot
    }

    /// The mounted pack, shared with the client asset provider the adapter
    /// mounts beside this machine.
    pub fn pack(&self) -> &Arc<Pack> {
        &self.pack
    }

    /// A Lua global of the running machine, for evidence and diagnostics.
    pub fn global(&self, name: &str) -> Value {
        self.lua.global(name)
    }

    /// The native variable table as the machine holds it (the `var` tag
    /// writes it, `reset` prunes it), published for evidence.
    pub fn variables(&self) -> &BTreeMap<String, Vec<u8>> {
        self.bindings.variables()
    }

    /// Serializes the adapter-owned session state behind the versioned
    /// snapshot envelope.
    ///
    /// A snapshot is taken only at a safepoint: no audio/font/image
    /// preparation and no civil-clock query may be live, because those are
    /// host tickets a file cannot name. The refusal is by name; it never
    /// writes a partial state that would look like a save.
    pub fn snapshot_bytes(&self) -> Result<Vec<u8>> {
        snapshot::encode(&self.session_snapshot()?)
    }

    /// Decodes and validates a whole snapshot, then replaces the live state in
    /// one commit.
    ///
    /// Every fallible step (envelope, schema, payload, frame re-parse, layer
    /// and transition conversion, binding validation) runs before the first
    /// assignment, so a corrupt or foreign snapshot leaves the running session
    /// exactly as it was.
    pub fn restore_bytes(&mut self, bytes: &[u8]) -> Result<()> {
        let session = snapshot::decode(bytes)?;
        self.restore_session(session)
    }

    /// Applies one decoded snapshot with the same validate-before-commit
    /// discipline as [`Machine::restore_bytes`].
    pub(crate) fn restore_session(&mut self, session: snapshot::Session) -> Result<()> {
        ensure!(
            session.boot == self.boot,
            "artemis snapshot was taken under `BOOT = {}` ({:?}, {} fps, SAVEPATH `{}`), this \
             machine runs `{}` ({:?}, {} fps, SAVEPATH `{}`)",
            session.boot.script,
            session.boot.canvas,
            session.boot.fps,
            session.boot.save_path,
            self.boot.script,
            self.boot.canvas,
            self.boot.fps,
            self.boot.save_path
        );
        ensure!(
            !session.frames.is_empty(),
            "artemis snapshot holds no script frame; the native stream always runs at least one"
        );
        let mut frames = Vec::with_capacity(session.frames.len());
        for saved in &session.frames {
            let bytes = self.pack.open(&saved.source).with_context(|| {
                format!(
                    "artemis snapshot frame `{}` is not in the mounted pack",
                    saved.source
                )
            })?;
            let mut frame = Self::frame(&saved.source, &bytes)
                .with_context(|| format!("artemis snapshot frame `{}`", saved.source))?;
            let at = usize::try_from(saved.at).context("artemis snapshot frame cursor")?;
            ensure!(
                at <= frame.items.len(),
                "artemis snapshot frame `{}` cursor {at} is outside its {} items",
                saved.source,
                frame.items.len()
            );
            frame.at = at;
            frame.label = frame.items[..at]
                .iter()
                .rev()
                .find_map(|item| match &item.kind {
                    ItemKind::Label(name) => Some(name.clone()),
                    _ => None,
                })
                .unwrap_or_default();
            frames.push(frame);
        }
        let layers = decode_layers_map(
            session
                .layers
                .into_iter()
                .map(|(key, layer)| (key, layer, None)),
            "artemis snapshot",
        )?;
        let message_transitions =
            decode_message_transitions_map(&session.message_transitions, "artemis snapshot")?;
        let backlog_transitions = backlog_transitions_from_save(&session.backlog_transitions)?;
        let mut callbacks = BTreeMap::new();
        for (event, selector, record) in session.callbacks {
            ensure!(
                callbacks.insert((event, selector), record).is_none(),
                "artemis snapshot carries callback ({event:?}, {selector}) twice"
            );
        }
        let layer_events = decode_layer_events_map(session.layer_events, "artemis snapshot")?;
        let mut loop_counts = BTreeMap::new();
        for (source, label, count) in session.loop_counts {
            ensure!(
                loop_counts
                    .insert((source.clone(), label.clone()), count)
                    .is_none(),
                "artemis snapshot carries loop counter (`{source}`, `{label}`) twice"
            );
        }
        // The binding store validates first too; only after this point is the
        // commit infallible.
        self.bindings.restore_state(session.bindings)?;
        self.frames = frames;
        self.layers = layers;
        self.layer_aliases = session.layer_aliases;
        self.image_misses = session.image_misses.into_iter().collect();
        self.next_layer_handle = session.next_layer_handle;
        self.next_layer_z = session.next_layer_z;
        self.ruby = session.ruby;
        self.input_avoid_until = session.input_avoid_until;
        self.unison_deadline = session.unison_deadline;
        self.sliders = session.sliders;
        self.backlog_layer = session.backlog_layer;
        self.font_stacks = session.font_stacks;
        self.default_font = session.default_font;
        self.links = session.links;
        self.open_link = session.open_link;
        self.links_enabled = session.links_enabled;
        self.macros = session.macros;
        self.loop_counts = loop_counts;
        self.message_layer = session.message_layer;
        self.message_layers = session.message_layers;
        self.message_layer_modes = session.message_layer_modes;
        self.message_transitions = message_transitions;
        self.backlog_transitions = backlog_transitions;
        self.message_layouts = session.message_layouts;
        self.glyphs = session.glyphs;
        self.animations = session.animations;
        self.flags = session.flags;
        self.callbacks = callbacks;
        self.layer_events = layer_events;
        self.detached_sheets = session.detached_sheets;
        self.text_container_records = session.text_container_records;
        self.tweens = session.tweens;
        self.tween_set = session.tween_set;
        self.deferred_tweens = session.deferred_tweens;
        self.omit_blank_line = session.omit_blank_line;
        self.hover = session.hover;
        self.caption = session.caption;
        self.fonts = session.fonts;
        self.active_video = None;
        self.layer_videos.clear();
        self.active_transition = session.active_transition;
        self.transition_runtime = None;
        self.animation_cache.clear();
        self.pending_clip_layers.clear();
        self.stale_visual_handles.clear();
        self.pending_visual_resync = false;
        self.label = session.label;
        self.item_index = usize::try_from(session.item_index)
            .context("artemis snapshot item index")?;
        self.queued_index = usize::try_from(session.queued_index)
            .context("artemis snapshot queued index")?;
        self.now = session.now;
        self.frame = session.frame;
        self.click_wait = session.click_wait;
        self.click_consumed = false;
        self.push_echo_pending = false;
        self.push_echo_suppress = false;
        self.control_skip = false;
        self.clock_wait = session.clock_wait;
        self.se_wait = session.se_wait;
        self.se_ids = session.se_ids;
        self.transition = session.transition;
        self.halted = session.halted;
        self.exited = session.exited;
        // Publish the restored cursors to the binding layer, which is what
        // `e:getScriptStack` reads before the next Lua call.
        self.sync_host_state();
        Ok(())
    }

    fn session_snapshot(&self) -> Result<snapshot::Session> {
        ensure!(
            self.pending_audio.is_empty(),
            "artemis snapshot: {} audio preparation ticket(s) are still live; a worker ticket \
             is a host resource a file cannot name, so the snapshot is refused at this point",
            self.pending_audio.len()
        );
        ensure!(
            self.pending_fonts.is_empty(),
            "artemis snapshot: {} font job(s) are still on the shared font worker",
            self.pending_fonts.len()
        );
        ensure!(
            self.pending_captures.is_empty(),
            "artemis snapshot: {} frame capture job(s) are still running",
            self.pending_captures.len()
        );
        ensure!(
            self.deferred_text.is_empty(),
            "artemis snapshot: {} message-text publication(s) are deferred on a font face",
            self.deferred_text.len()
        );
        ensure!(
            self.pending_variable.is_none(),
            "artemis snapshot: the civil-clock query of a `var system=\"unixtime\"` is still \
             outstanding"
        );
        ensure!(
            !self.bindings.has_pending_host_request(),
            "artemis snapshot: an e:setScriptStack/e:debugSkip request has not been applied yet"
        );
        ensure!(
            self.active_video.is_none() && self.layer_videos.is_empty(),
            "artemis snapshot: a `video` clip is still playing on the shared media slot"
        );
        let mut frames = Vec::with_capacity(self.frames.len());
        for frame in &self.frames {
            frames.push(snapshot::FrameSave {
                source: frame.source.clone(),
                at: u32::try_from(frame.at).context("artemis snapshot frame cursor")?,
            });
        }
        let layers = self.layer_saves()?;
        Ok(snapshot::Session {
            boot: self.boot.clone(),
            frames,
            bindings: self.bindings.save_state(),
            layers,
            layer_aliases: self.layer_aliases.clone(),
            image_misses: self.image_misses.iter().cloned().collect(),
            next_layer_handle: self.next_layer_handle,
            next_layer_z: self.next_layer_z,
            ruby: self.ruby.clone(),
            input_avoid_until: self.input_avoid_until,
            unison_deadline: self.unison_deadline,
            sliders: self.sliders.clone(),
            backlog_layer: self.backlog_layer.clone(),
            font_stacks: self.font_stacks.clone(),
            default_font: self.default_font.clone(),
            links: self.links.clone(),
            open_link: self.open_link.clone(),
            links_enabled: self.links_enabled,
            macros: self.macros.clone(),
            loop_counts: self
                .loop_counts
                .iter()
                .map(|((source, label), count)| (source.clone(), label.clone(), *count))
                .collect(),
            message_layer: self.message_layer.clone(),
            message_layers: self.message_layers.clone(),
            message_layer_modes: self.message_layer_modes.clone(),
            message_transitions: self.message_transitions_saves(),
            backlog_transitions: backlog_transitions_save(&self.backlog_transitions),
            message_layouts: self.message_layouts.clone(),
            glyphs: self.glyphs.clone(),
            animations: self.animations.clone(),
            flags: self.flags.clone(),
            callbacks: self
                .callbacks
                .iter()
                .map(|((event, selector), record)| (*event, *selector, record.clone()))
                .collect(),
            layer_events: self.layer_events_saves(),
            detached_sheets: self.detached_sheets.clone(),
            text_container_records: self.text_container_records.clone(),
            tweens: self.tweens.clone(),
            tween_set: self.tween_set,
            deferred_tweens: self.deferred_tweens.clone(),
            omit_blank_line: self.omit_blank_line,
            hover: self.hover.clone(),
            caption: self.caption.clone(),
            fonts: self.fonts.clone(),
            label: self.label.clone(),
            item_index: u64::try_from(self.item_index).context("artemis snapshot item index")?,
            queued_index: u64::try_from(self.queued_index)
                .context("artemis snapshot queued index")?,
            now: self.now,
            frame: self.frame,
            click_wait: self.click_wait,
            clock_wait: self.clock_wait,
            se_wait: self.se_wait.clone(),
            se_ids: self.se_ids.clone(),
            transition: self.transition.clone(),
            active_transition: self.active_transition.clone(),
            halted: self.halted,
            exited: self.exited,
        })
    }

    fn layer_saves(&self) -> Result<Vec<(String, snapshot::LayerSave)>> {
        let mut layers = Vec::with_capacity(self.layers.len());
        for (key, layer) in &self.layers {
            layers.push((key.clone(), layer_save(layer)?));
        }
        Ok(layers)
    }

    fn message_transitions_saves(&self) -> BTreeMap<String, snapshot::MessageTransitionsSave> {
        self.message_transitions
            .iter()
            .map(|(id, transitions)| (id.clone(), message_transitions_save(transitions)))
            .collect()
    }

    fn layer_events_saves(&self) -> Vec<(host_map::NativeEvent, String, LayerEvent)> {
        self.layer_events
            .iter()
            .map(|((event, id), record)| (*event, id.clone(), record.clone()))
            .collect()
    }

    fn slot_scene_state(&self) -> Result<snapshot::SlotSceneState> {
        let mut layers = Vec::with_capacity(self.layers.len());
        for (key, layer) in &self.layers {
            layers.push((
                key.clone(),
                snapshot::SlotLayerSave {
                    layer: layer_save(layer)?,
                    natural_size: layer.natural_size,
                },
            ));
        }
        Ok(snapshot::SlotSceneState {
            saved_now: self.now,
            layers,
            layer_aliases: self.layer_aliases.clone(),
            image_misses: self.image_misses.iter().cloned().collect(),
            next_layer_handle: self.next_layer_handle,
            next_layer_z: self.next_layer_z,
            ruby: self.ruby.clone(),
            sliders: self.sliders.clone(),
            backlog_layer: self.backlog_layer.clone(),
            font_stacks: self.font_stacks.clone(),
            default_font: self.default_font.clone(),
            links: self.links.clone(),
            open_link: self.open_link.clone(),
            links_enabled: self.links_enabled,
            message_layer: self.message_layer.clone(),
            message_layers: self.message_layers.clone(),
            message_layer_modes: self.message_layer_modes.clone(),
            message_transitions: self.message_transitions_saves(),
            backlog_transitions: backlog_transitions_save(&self.backlog_transitions),
            message_layouts: self.message_layouts.clone(),
            glyphs: self.glyphs.clone(),
            animations: self.animations.clone(),
            layer_events: self.layer_events_saves(),
            detached_sheets: self.detached_sheets.clone(),
            text_container_records: self.text_container_records.clone(),
            tweens: self.tweens.clone(),
            tween_set: self.tween_set,
            deferred_tweens: self.deferred_tweens.clone(),
            omit_blank_line: self.omit_blank_line,
        })
    }

    fn encode_slot_container(&self, records: &[(String, Vec<u8>)]) -> Result<Vec<u8>> {
        let slot_state = self.slot_scene_state()?;
        let trailing = snapshot::encode_slot_state(&slot_state)?;
        save::encode_full(save::Container::Slot, &[], records, &trailing)
    }

    fn prepare_slot_scene(&self, slot: snapshot::SlotSceneState) -> Result<PreparedSlotScene> {
        let mut layers = decode_layers_map(
            slot.layers
                .into_iter()
                .map(|(key, entry)| (key, entry.layer, entry.natural_size)),
            "artemis slot scene",
        )?;
        for layer in layers.values_mut() {
            layer.shown = false;
        }
        let message_transitions =
            decode_message_transitions_map(&slot.message_transitions, "artemis slot scene")?;
        let backlog_transitions = backlog_transitions_from_save(&slot.backlog_transitions)?;
        let layer_events = decode_layer_events_map(slot.layer_events, "artemis slot scene")?;
        let mut animations = slot.animations;
        for anim in animations.values_mut() {
            let elapsed = slot.saved_now.saturating_sub(anim.start_ms);
            anim.start_ms = self.now.saturating_sub(elapsed);
            anim.last_frame_index = None;
        }
        let mut tweens = slot.tweens;
        for tween in &mut tweens {
            let elapsed = slot.saved_now.saturating_sub(tween.start);
            tween.start = self.now.saturating_sub(elapsed);
        }
        let mut deferred_tweens = slot.deferred_tweens;
        for tween in &mut deferred_tweens {
            let elapsed = slot.saved_now.saturating_sub(tween.start);
            tween.start = self.now.saturating_sub(elapsed);
        }
        Ok(PreparedSlotScene {
            layers,
            layer_aliases: slot.layer_aliases,
            image_misses: slot.image_misses.into_iter().collect(),
            next_layer_handle: slot.next_layer_handle,
            next_layer_z: slot.next_layer_z,
            ruby: slot.ruby,
            sliders: slot.sliders,
            backlog_layer: slot.backlog_layer,
            font_stacks: slot.font_stacks,
            default_font: slot.default_font,
            links: slot.links,
            open_link: slot.open_link,
            links_enabled: slot.links_enabled,
            message_layer: slot.message_layer,
            message_layers: slot.message_layers,
            message_layer_modes: slot.message_layer_modes,
            message_transitions,
            backlog_transitions,
            message_layouts: slot.message_layouts,
            glyphs: slot.glyphs,
            animations,
            layer_events,
            detached_sheets: slot.detached_sheets,
            text_container_records: slot.text_container_records,
            tweens,
            tween_set: slot.tween_set,
            deferred_tweens,
            omit_blank_line: slot.omit_blank_line,
        })
    }

    fn commit_slot_scene(
        &mut self,
        prepared: PreparedSlotScene,
        host: Option<&mut dyn HostServices>,
        tag: Option<&Tag>,
    ) -> Result<()> {
        for layer in self.layers.values() {
            if layer.shown && !self.stale_visual_handles.contains(&layer.handle) {
                self.stale_visual_handles.push(layer.handle);
            }
        }
        for (id, anim) in &self.animations {
            if anim.last_frame_index.is_some()
                && !self.layers.contains_key(&self.node_key(id))
                && let Some(handle) = anim.visual_handle
                && !self.stale_visual_handles.contains(&handle)
            {
                self.stale_visual_handles.push(handle);
            }
        }
        self.layers = prepared.layers;
        self.layer_aliases = prepared.layer_aliases;
        self.image_misses = prepared.image_misses;
        self.next_layer_handle = prepared.next_layer_handle;
        self.next_layer_z = prepared.next_layer_z;
        self.ruby = prepared.ruby;
        self.sliders = prepared.sliders;
        self.backlog_layer = prepared.backlog_layer;
        self.font_stacks = prepared.font_stacks;
        self.default_font = prepared.default_font;
        self.links = prepared.links;
        self.open_link = prepared.open_link;
        self.links_enabled = prepared.links_enabled;
        self.message_layer = prepared.message_layer;
        self.message_layers = prepared.message_layers;
        self.message_layer_modes = prepared.message_layer_modes;
        self.message_transitions = prepared.message_transitions;
        self.backlog_transitions = prepared.backlog_transitions;
        self.message_layouts = prepared.message_layouts;
        self.glyphs = prepared.glyphs;
        self.animations = prepared.animations;
        self.layer_events = prepared.layer_events;
        self.detached_sheets = prepared.detached_sheets;
        self.text_container_records = prepared.text_container_records;
        self.tweens = prepared.tweens;
        self.tween_set = prepared.tween_set;
        self.deferred_tweens = prepared.deferred_tweens;
        self.omit_blank_line = prepared.omit_blank_line;
        self.hover = None;
        self.active_transition = None;
        self.transition_runtime = None;
        self.animation_cache.clear();
        self.pending_clip_layers.clear();
        self.deferred_text.clear();
        self.pending_visual_resync = true;
        if let Some(host) = host {
            self.flush_pending_visual_sync(host, tag)?;
        }
        Ok(())
    }

    fn flush_pending_visual_sync(
        &mut self,
        host: &mut dyn HostServices,
        tag: Option<&Tag>,
    ) -> Result<()> {
        if self.stale_visual_handles.is_empty() && !self.pending_visual_resync {
            return Ok(());
        }
        let stale = std::mem::take(&mut self.stale_visual_handles);
        if !stale.is_empty() {
            let removals: Vec<Command> = stale
                .into_iter()
                .map(|id| Command::RemoveVisual { id })
                .collect();
            host.submit(self.client, &removals)
                .context("artemis slot scene visual cleanup")?;
        }
        if std::mem::take(&mut self.pending_visual_resync) {
            let sync_tag = tag.cloned().unwrap_or_else(|| Tag {
                name: "load".to_string(),
                attrs: Vec::new(),
                source: "slot_restore".to_string(),
                line: None,
                index: self.queued_index,
                label: self.label.clone(),
            });
            let keys: Vec<String> = self
                .layers
                .iter()
                .filter(|(key, layer)| {
                    !self.layer_hidden(key) && (layer.source_file.is_some() || !layer.text.is_empty())
                })
                .map(|(key, _)| key.clone())
                .collect();
            for key in keys {
                self.sync_layer_visual(host, &sync_tag, &key)?;
            }
            self.advance_animations(host)?;
        }
        Ok(())
    }

    /// The native slot container (`BOWS`) of the data store, for
    /// `export_original_save`.
    ///
    /// The native save manager writes three files: the named slot (`BOWS`,
    /// this one) and the two profile stores `saveg.dat`/`system.dat`, which it
    /// refreshes on every save. The per-slot export is therefore the named
    /// file's content only; the profile stores stay host files the `save` and
    /// `load` tags manage.
    pub fn export_slot_container(&self) -> Result<Vec<u8>> {
        let records: Vec<(String, Vec<u8>)> = self
            .bindings
            .variables()
            .iter()
            .filter(|(name, _)| matches!(save::classify(name), save::Store::Data))
            .map(|(name, value)| (name.clone(), value.clone()))
            .collect();
        self.encode_slot_container(&records)
    }

    /// Imports one native container (`BOWS`, `BOWG` or `BOWX`) through the
    /// whole-parse-then-install path the `load` tag uses.
    ///
    /// The container is parsed and validated in full before the first variable
    /// or slot scene extension is committed, so a corrupt payload leaves the
    /// live state untouched. Script-position frames and unrecognized retail tail
    /// bytes are read and reported, never applied.
    pub fn import_container(&mut self, bytes: &[u8]) -> Result<()> {
        let parsed = save::parse(bytes)?;
        let prepared_slot = if parsed.container == save::Container::Slot {
            snapshot::decode_slot_state(&parsed.trailing)?
                .map(|slot| self.prepare_slot_scene(slot))
                .transpose()?
        } else {
            None
        };
        if !parsed.frames.is_empty() {
            log::debug!(
                target: "crysirror_artemis",
                "import: container {:?} carries {} script-position frame(s) ({}); the native \
                 cursor application is not established, the frames are read verbatim",
                parsed.container,
                parsed.frames.len(),
                parsed
                    .frames
                    .iter()
                    .map(|frame| frame.name.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            );
        }
        if !parsed.trailing.is_empty() && prepared_slot.is_none() {
            log::debug!(
                target: "crysirror_artemis",
                "import: container {:?} carries {} trailing byte(s); the native tail is not \
                 established and is not applied",
                parsed.container,
                parsed.trailing.len()
            );
        }
        for (name, value) in &parsed.records {
            self.bindings.set_variable(name, value);
        }
        if parsed.container == save::Container::System {
            self.bindings
                .set_variable("s.savepath", &self.boot.save_path);
        }
        if let Some(prepared) = prepared_slot {
            self.commit_slot_scene(prepared, None, None)?;
        }
        Ok(())
    }

    /// Wires the client storage capability into the Lua bindings so
    /// `e:isFileExists` can also probe files under `Mount::Save`.
    pub fn set_save_storage(&mut self, storage: Arc<dyn ClientStorage>) {
        self.bindings.set_save_storage(storage);
    }

    /// Preloads `saveg.dat` (`BOWG`) and `system.dat` (`BOWX`) from
    /// `Mount::Save` before the boot stream runs, while keeping `s.savepath`
    /// bound to `self.boot.save_path`.
    pub fn preload_profile_saves(&mut self, storage: &dyn ClientStorage) -> Result<()> {
        self.load_container_files(
            storage,
            &[
                (save::GLOBAL_FILE, save::Container::Global, false),
                (save::SYSTEM_FILE, save::Container::System, false),
            ],
            "artemis preload",
            None,
            None,
        )?;
        Ok(())
    }

    /// The handler registered for one `e:setEventHandler` slot, if any, for
    /// evidence and diagnostics.
    pub fn event_handler(&self, slot: EventSlot) -> Option<&str> {
        self.bindings.event_handler(slot)
    }

    /// The native script status cell (`[engine+0xb60]`).
    pub fn script_status(&self) -> i64 {
        self.bindings.script_status()
    }

    /// The previous status the native keeps at `[engine+0xb64]`, written beside
    /// every status write (0x1558a0, 0x157720, 0x172924, 0x1732a0).
    pub fn script_status_previous(&self) -> i64 {
        self.bindings.script_status_previous()
    }

    /// The last native `trans` request, for evidence and diagnostics.
    pub fn last_transition(&self) -> Option<&Transition> {
        self.transition.as_ref()
    }

    /// The currently running screen transition, if any.
    pub fn active_transition(&self) -> Option<&ActiveTransition> {
        self.active_transition.as_ref()
    }

    /// The currently playing fullscreen `video` task, if any.
    pub fn active_video(&self) -> Option<&VideoTask> {
        self.active_video.as_ref()
    }

    /// `scetween` tracks per message-container id, as the native maps at
    /// `[engine+0x3550]`..`[engine+0x3568]` hold them. The key is the
    /// container id current when the tag ran (`[engine+0x3450]`, empty before
    /// any `chgmsg`).
    pub fn message_transitions(&self) -> &BTreeMap<String, MessageTransitions> {
        &self.message_transitions
    }

    /// Renderer backlog `scetween` tracks (`[[engine+0x6c]+0x2bc]`..`+0x2e0`).
    pub fn backlog_transitions(&self) -> &BacklogTransitions {
        &self.backlog_transitions
    }

    /// Boot-path flag state written by the native mode tags.
    pub fn tag_flags(&self) -> &TagFlags {
        &self.flags
    }

    /// Layout specs per message-container id, written by
    /// `prohibit`/`indent`/`wordparts`.
    pub fn message_layouts(&self) -> &BTreeMap<String, MessageLayoutSpec> {
        &self.message_layouts
    }

    /// The `glyph` record of one message container, if a call wrote one.
    ///
    /// The key is the container selection `[engine+0x3450]` the `glyph` call
    /// ran under; an empty string is the no-container state.
    pub fn glyph(&self, container: &str) -> Option<&GlyphRecord> {
        self.glyphs.get(container)
    }

    /// Every `glyph` record, keyed by container selection.
    pub fn glyphs(&self) -> &BTreeMap<String, GlyphRecord> {
        &self.glyphs
    }

    /// One `anime` timeline by the tag's `id`.
    pub fn animation(&self, id: &str) -> Option<&Animation> {
        self.animations.get(id)
    }

    /// Every `anime` timeline, keyed by the tag's `id`.
    pub fn animations(&self) -> &BTreeMap<String, Animation> {
        &self.animations
    }

    /// Layer image names the pack does not hold, as `lyc` resolved them.
    ///
    /// The native layer node exists with an empty sheet for these names; the
    /// list is what keeps the miss visible without stopping the stream.
    pub fn image_misses(&self) -> &BTreeSet<String> {
        &self.image_misses
    }

    /// One `seton*` registration record by event and selector.
    ///
    /// The selector is the event's own key: `key` for `push`, `id` for the
    /// layer/tween events, `button` for the window buttons, `0` otherwise.
    pub fn event_callback(
        &self,
        event: host_map::NativeEvent,
        selector: i64,
    ) -> Option<&CallbackRecord> {
        self.callbacks.get(&(event, selector))
    }

    /// Every `lyevent` record, keyed by event and layer id.
    pub fn layer_events(
        &self,
    ) -> &BTreeMap<(host_map::NativeEvent, String), LayerEvent> {
        &self.layer_events
    }

    /// The last `caption data=` title (host has no window-title surface; the
    /// title is published through the engine log).
    pub fn caption(&self) -> &str {
        &self.caption
    }

    /// Surfaces bound through `e:bindSurface`/`e:bindSurfaceAsync`, as
    /// resolved pack entries.
    pub fn surfaces(&self) -> &BTreeSet<String> {
        self.bindings.surfaces()
    }

    /// The last property sheet a node stored (`lyprop`, and the message
    /// container's `font` record, which writes the same native record).
    pub fn layer_properties(&self, id: &str) -> Option<&PropertySheet> {
        self.layers
            .get(&self.node_key(id))
            .map(|layer| &layer.properties)
    }

    /// The sheet an id without a node was tagged with (`detached_sheets`).
    pub fn detached_sheet(&self, id: &str) -> Option<&PropertySheet> {
        self.detached_sheets.get(id)
    }

    /// How many `lytween` animations are still running.
    pub fn tween_count(&self) -> usize {
        self.tweens.len()
    }

    /// The message text a container accumulated through `print` and
    /// `ruby`…`/ruby`.
    pub fn layer_text(&self, id: &str) -> Option<&MessageText> {
        self.layers.get(&self.node_key(id)).map(|layer| &layer.text)
    }

    /// The open `ruby text=` block: `(base, ruby)`, as the native buffers
    /// `[engine+0x3574]`/`[engine+0x358c]` hold them.
    pub fn pending_ruby(&self) -> Option<(&str, &str)> {
        self.ruby
            .as_ref()
            .map(|ruby| (ruby.base.as_str(), ruby.ruby.as_str()))
    }

    /// The registered layer the pointer was last over, as `pump_input` left
    /// it, for evidence and diagnostics.
    pub fn hovered_layer(&self) -> Option<&str> {
        self.hover.as_deref()
    }

    /// True once the stream stopped advancing: a `[stop]` parked it, the
    /// container ran out of items, or the engine exit ran. Only the exit is
    /// terminal for the player; a park keeps the frame services and input
    /// running (the frame drive model in `docs/native-api/artemis.md`).
    pub fn halted(&self) -> bool {
        self.halted
    }

    /// Where the stream stands: the current label and the items consumed so
    /// far. A `[wt]` yield is reported at the position of that item.
    pub fn position(&self) -> (&str, usize) {
        (&self.label, self.item_index)
    }

    /// The running script stack, bottom-up as `(source, item cursor)` pairs.
    ///
    /// This is the frame list the native `e:getScriptStack` (body `0x1c1b20`)
    /// walks through `[engine+0xb78]`, without the reserved-command tables the
    /// adapter does not model (`docs/native-api/artemis.md`). The probes read
    /// it to tell the base frame from the frame a `call` or a Lua jump opened.
    pub fn script_stack(&self) -> Vec<(String, usize)> {
        self.frames
            .iter()
            .map(|frame| (frame.source.clone(), frame.at))
            .collect()
    }

    /// One Lua global by dotted table path, e.g. `scr.uifunc`.
    ///
    /// The framework keeps its UI state in the `scr`/`flg`/`gscr` tables
    /// (`system/adv/var.lua:30-36`), and the surface a button opened is named
    /// by `scr.uifunc` (`system/adv/adv.lua:60-102`); the gated retail probes
    /// read exactly those cells. A missing global or a non-table segment
    /// answers `Nil`.
    pub fn global_path(&self, path: &str) -> Value {
        let mut parts = path.split('.');
        let Some(first) = parts.next() else {
            return Value::Nil;
        };
        let mut value = self.lua.global(first);
        for part in parts {
            let Value::Table(table) = value else {
                return Value::Nil;
            };
            match self.lua.get_field(table, part) {
                Ok(next) => value = next,
                Err(_) => return Value::Nil,
            }
        }
        value
    }

    /// The yield a stream that is not advancing hands the host.
    ///
    /// The native tick (`0x14f510`) only leaves the engine on status 14
    /// (`0x14f7c5`); status 3, which `[stop]` writes at `0x157726`, parks the
    /// stream while the tick keeps walking the frame-update list, firing
    /// `onEnterFrame` and sampling input (the frame drive model in `docs/native-api/artemis.md`). `VmYield::Halted` is the adapter port's terminal yield — the
    /// runtime stops stepping a session that returns it — so a parked stream
    /// yields `WaitForInput` instead: the input pump keeps running and the
    /// `jump` a click enqueues takes the stream off the stop
    /// (`title_start`, `system/ui/title.lua:303-308`, §10.5).
    fn park_yield(&self) -> VmYield {
        if self.exited {
            VmYield::Halted
        } else {
            VmYield::WaitForInput
        }
    }

    /// Whether this frame carries an input push.
    ///
    /// The click wait `@` (handler 0x15c320) releases on a push, and a push
    /// reaches the engine two ways: the host's device edge, or a key the
    /// framework synthesised with `e:overrideKey{status=32}` — `vsync` turns
    /// `flg.exclick` into exactly that (`system/adv/vsync.lua:111-113`), and
    /// `adv_click` (`system/adv/adv.lua:188`) is what sets it from a wait.
    /// The override words live for the frame that wrote them
    /// ([`Bindings::override_push`]).
    ///
    /// The framework's `overrideKey{key=124, status=32}` is how a physical
    /// press reaches the wait one frame later, so a press that already
    /// consumed a `@` in this frame produces an echo on the next frame; the
    /// echo is suppressed there and cannot consume a second `@`.
    fn frame_push(&self) -> bool {
        self.input.buttons_pressed != 0
            || (!self.push_echo_suppress && self.bindings.override_push())
    }

    fn consume_click_push(&mut self) -> bool {
        if self.click_consumed || !self.frame_push() {
            return false;
        }
        self.click_consumed = true;
        if self.input.buttons_pressed != 0 {
            self.push_echo_pending = true;
        }
        true
    }

    fn release_click_wait(&mut self) -> Result<()> {
        self.click_wait = false;
        if let Some(top) = self.frames.last_mut() {
            if matches!(
                top.items.get(top.at),
                Some(Item { kind: ItemKind::Tag { name, .. }, .. }) if name == "@"
            ) {
                top.at += 1;
            }
        }
        self.set_script_status(0)
    }

    fn resume_click_wait(&mut self) -> Result<bool> {
        if !self.click_wait || !self.consume_click_push() {
            return Ok(false);
        }
        self.release_click_wait()?;
        // The delivery harness judges an in-scene advance press by the
        // click wait being consumed — the deterministic effect of the
        // press regardless of what the time-driven Motion content draws
        // next (2026-12-09 flow drift).
        log::info!(target: "crysirror_artemis", "P2AClick resumed");
        Ok(true)
    }

    /// Releases the click wait the framework's auto/skip mode drives.
    ///
    /// `exec command="automode" mode="1"` / `command="skip" mode="1"`
    /// (handler 0x166870 → 0x145d20) switch the engine's mode cells on; the
    /// native tick keeps releasing the `@` wait while a mode is on (the
    /// framework's `stopbyclick="1"` press stops auto first). The keyconfig
    /// role 14 control-skip key (`system/adv/autoskip.lua:20-21,38`) holds
    /// the same release while it is down. One wait per step via
    /// [`Machine::click_consumed`]; message/voice pacing is not modelled.
    fn advance_auto_modes(&mut self, host: &mut dyn HostServices) -> Result<bool> {
        if !self.click_wait || self.click_consumed {
            return Ok(false);
        }
        if self.flags.automode.engaged
            && self.flags.automode.stop_by_click
            && self.input.buttons_pressed != 0
        {
            self.flags.automode.engaged = false;
            self.fire_registered_event(host, host_map::NativeEvent::AutomodeOut, 0)?;
            return Ok(false);
        }
        let skip = self.flags.skip.engaged || self.control_skip;
        let auto = self.flags.automode.engaged;
        if !skip && !auto {
            return Ok(false);
        }
        self.click_consumed = true;
        self.release_click_wait()?;
        log::info!(
            target: "crysirror_artemis",
            "P2AClick resumed mode={}",
            if skip { "skip" } else { "auto" }
        );
        Ok(true)
    }

    /// Advances the tag stream and the tag queue.
    pub fn step(
        &mut self,
        host: &mut dyn HostServices,
        input: InputFrame,
        budget: u32,
    ) -> Result<VmYield> {
        self.input = input;
        self.click_consumed = false;
        self.push_echo_suppress = std::mem::take(&mut self.push_echo_pending);
        self.now = host.now_ms();
        self.frame = self.frame.wrapping_add(1);
        self.bindings.advance(input, self.now, self.frame);
        self.flush_pending_visual_sync(host, None)?;
        // The frame-update list the tick walks at 0x14f644 runs before
        // `onEnterFrame` (0x14f68c): the tween records live there, so an
        // animation keeps stepping while the stream is parked at a `[stop]`
        // or engaged in a clock wait — which is exactly the `title_windows`
        // shape, where `systween` tags are followed by `[wait]` and the
        // animation has to run during the wait (`ui.asb` items 181-197).
        if let Some(yielded) = self.advance_tweens(host)? {
            return Ok(yielded);
        }
        self.advance_animations(host)?;
        self.advance_layer_clips(host)?;
        self.advance_transition(host)?;
        // The engine's frame tick fires the registered `onEnterFrame`
        // callback once per tick (`0x14f68c`); `step` is that tick here, so
        // the fire sits between sampling the frame and driving the stream.
        self.fire_event(EventSlot::EnterFrame)?;
        self.drain_host_requests()?;
        self.poll_audio(host)?;
        self.poll_fonts(host)?;
        self.poll_captures()?;
        // A face a draw opened from a pack path binds here once the worker
        // publishes it; the container's text is then published with the
        // canonical alias the draw deferred.
        self.retry_deferred_text(host)?;
        self.poll_pending_variable()?;
        if let Some(yielded) = self.advance_video(host)? {
            return Ok(yielded);
        }
        // A `unison` barrier holds the stream until the animation/worker
        // deadline it named has been reached; the frame services above keep
        // running while the stream waits.
        if let Some(deadline) = self.unison_deadline {
            if self.now < deadline {
                return Ok(VmYield::WaitUntil(deadline));
            }
            self.unison_deadline = None;
        }
        // Input is pumped before the `halted` return for the same reason the
        // frame services are: status 3 parks the stream, not the engine, and a
        // registered `lyevent`/`setonpush` handler is what takes the stream off
        // a `[stop]` (the frame drive model in `docs/native-api/artemis.md`).
        //
        // The tags those handlers dispatch have to run before the frame ends.
        // The native `e:tag` is an immediate dispatch (0x1c0691 → 0x154e70);
        // the adapter queues it and runs the queue before the next stream item
        // (§8 records that deviation), but a machine parked at `[stop]` has no
        // next stream item, and the retail title's whole reaction is `e:tag`:
        // `btn_over` writes the button's lit slice (`system/ui/button.lua:211`)
        // and `btn_click` hands `exec` on through `call_lua`
        // (`...:192`, `system/adv/system.lua:221-226`). Without this drain the
        // pump reports a hit and nothing visible or scripted follows.
        let pending = self.bindings.queued().len();
        // Native `0x1cf561` dispatches input handlers in an empty reserved
        // frame (`file == ""`) above the running stream so `fn.push`'s
        // `jump` to `system/script.asb` preserves an underlying `script.asb`
        // frame and `ReturnStack()` (`ss[i].file == ""`) pops only the
        // handler frame.
        let pushed_pump_frame = if !self.frames.is_empty()
            && !self.frames.last().is_some_and(|frame| frame.source.is_empty())
        {
            self.frames.push(Frame {
                items: Arc::new(Vec::new()),
                labels: BTreeMap::new(),
                at: 0,
                source: String::new(),
                label: String::new(),
            });
            true
        } else {
            false
        };
        let had_click_wait = self.click_wait;
        let pump_outcome = (|| -> Result<Option<VmYield>> {
            if self.pump_input(host)? {
                self.click_consumed = true;
            }
            let outcome = self.run_pump_tags(host, pending, budget)?;
            if had_click_wait && !self.click_wait {
                self.click_consumed = true;
            }
            Ok(outcome)
        })();
        if pushed_pump_frame && self.frames.last().is_some_and(|frame| frame.source.is_empty()) {
            self.frames.pop();
        }
        let pumped = pump_outcome?;
        // `automode stopbyclick="1"` (`system/adv/autoskip.lua:235`) ends the
        // auto mode on a physical press before the press advances the wait.
        if self.flags.automode.engaged
            && self.flags.automode.stop_by_click
            && self.input.buttons_pressed != 0
        {
            self.flags.automode.engaged = false;
            self.fire_registered_event(host, host_map::NativeEvent::AutomodeOut, 0)?;
        }
        // A push that arrives in this frame releases the click wait in this
        // frame even when the pump's own dispatches yielded — the button the
        // press rang opens a screen whose first tag can be an `@` or a
        // `lyprop` hold. The native tick polls input before it dispatches the
        // script status, so the release belongs to the same frame as the
        // press (the frame drive model in `docs/native-api/artemis.md`).
        self.resume_click_wait()?;
        if let Some(yielded) = pumped {
            return Ok(yielded);
        }
        // A text publication a draw left for a later frame is waiting on the
        // face job it started; hold the frame the same way a pending `var`
        // sample does, so the text reaches the host before the next item (and
        // before a `[stop]`) runs. The hold sits in front of the `halted`
        // return because a parked machine's input handler can draw text too.
        if !self.deferred_text.is_empty() {
            return Ok(VmYield::WaitUntil(self.now));
        }
        // A capture the previous frame started settles before the stream
        // moves: the renderer preserves its frame texture while the job holds
        // the reader.
        if !self.pending_captures.is_empty() {
            return Ok(VmYield::WaitUntil(self.now));
        }
        // A script parked at `[stop]` (status 3) is not a stopped engine: the
        // native tick keeps sampling input, firing `onEnterFrame` and polling
        // the media services, which is how the title screen reacts to a button
        // (the frame drive model in `docs/native-api/artemis.md`). Only the
        // stream is parked, so the frame services above stay in front of this
        // return, and the yield is the park's `WaitForInput` — a `Halted` here
        // would end the host session instead (`park_yield`).
        if self.halted {
            return Ok(self.park_yield());
        }
        // A click wait that yielded `WaitForInput` on the previous step leaves
        // status 1 with the stream parked on the `@`; the native status writer
        // 0x1558a0 fires `onClickWaitOut` on the transition back out, and that
        // transition is what a press causes. The wait therefore holds until a
        // push arrives — the host's own press edge or a key the framework
        // synthesised through `e:overrideKey{status=32}`
        // (`system/adv/vsync.lua:111-113`, `adv_click`'s `flg.exclick`). The
        // retail shape leaves no other reading: `system/script.asb`'s `click2`
        // is `[@]` + `calllua clickEnd` and `system/adv/mainloop.lua:237-244`
        // sets `flg.click` for exactly the span the wait covers, so a wait
        // that resumed without a press would run the whole ADV at one line per
        // frame and no progress would ever depend on the player
        // (the frame drive model in `docs/native-api/artemis.md`).
        if !self.resume_click_wait()? && self.click_wait && !self.advance_auto_modes(host)? {
            return Ok(VmYield::WaitForInput);
        }
        // An engaged `wait` predicate resumes once its deadline cell has been
        // reached (tick 0x1507d4 expires it when the clock passes
        // [engine+0xacc]); the native tick then leaves the wait status 0
        // through 0x1558a0, which fires `onClickWaitOut` for a click status.
        if let Some(wait) = self.clock_wait {
            if self.now >= wait.deadline {
                self.clock_wait = None;
                self.set_script_status(0)?;
            } else {
                return Ok(VmYield::WaitUntil(wait.deadline));
            }
        }
        // The `wait{se=…}` predicate: the native tick clears the status when
        // the id-keyed SE play state reaches 0. The adapter tracks the id each
        // shared channel carries; a pending preparation on that channel has
        // not started yet, and once published the host's channel transport
        // answers whether it still plays.
        if let Some(wait) = self.se_wait.clone() {
            if self.se_wait_satisfied(&wait, host)? {
                self.se_wait = None;
                self.set_script_status(0)?;
            } else {
                return Ok(VmYield::WaitUntil(self.now + 16));
            }
        }
        // A host clock sample a `var system="unixtime"` tag started is still
        // on the worker: the native body writes the answer before the next
        // item runs, so the stream waits at this frame boundary instead of
        // reading a variable that has no value yet.
        if self.pending_variable.is_some() {
            return Ok(VmYield::WaitUntil(self.now));
        }
        let mut used = 0u32;
        loop {
            if self.halted {
                return Ok(self.park_yield());
            }
            // The native tick drains `engine+0xb0c` to empty *before* the
            // script stream advances: status 0 enters at 0x14f819, a non-empty
            // `_Mysize` (`+0xb1c`) sends it to the copy/destroy/pop_front
            // sequence at 0x14fb57, the tag runs through the same dispatcher
            // `e:tag` uses (0x154e70) from 0x14fbd7, and 0x14fbeb re-reads the
            // status and loops back to 0x14f7fa, so the queue empties first and
            // only then does the stream step. Status 3 (stopped) has no such
            // edge, which is why a `[stop]` parks the stream instead of
            // discarding pending work (the frame drive model in `docs/native-api/artemis.md`). `[wt]` is the one item that stands aside: it owns the
            // frame yield below.
            while !self.next_item_is_wait() && !self.bindings.queue_empty() {
                if used >= budget {
                    return Ok(VmYield::BudgetExhausted);
                }
                let tag = self.take_queued_tag()?;
                used += 1;
                if let Some(yielded) = self.run_tag(host, tag, Origin::Queue)? {
                    return Ok(yielded);
                }
            }
            if used >= budget {
                return Ok(VmYield::BudgetExhausted);
            }
            let Some(item) = self.next_item() else {
                // The container has no item left. The native cursor then
                // simply sits past the last item while the tick keeps
                // running — this is not the status-14 exit — so the stream
                // parks like a `[stop]` and the flag records it for the
                // probes and the diagnostics.
                self.halted = true;
                return Ok(VmYield::WaitForInput);
            };
            used += 1;
            match item.kind {
                ItemKind::Label(name) => {
                    self.label = name.clone();
                    if let Some(top) = self.frames.last_mut() {
                        top.label = name.clone();
                    }
                }
                ItemKind::Lua(bytes) => {
                    let located = Located {
                        source: item.source.clone(),
                        line: item.line,
                    };
                    self.run_lua_block(&located, &bytes)?;
                }
                ItemKind::Tag { name, attrs } => {
                    let tag = Tag {
                        name,
                        attrs: attrs
                            .into_iter()
                            .map(|(name, value)| (name, value.map(String::into_bytes)))
                            .collect(),
                        source: item.source.clone(),
                        line: item.line,
                        index: self.item_index,
                        label: self.label.clone(),
                    };
                    if tag.name == INTERNAL_GOTO {
                        // The compiler-emitted end-of-branch jump. The native
                        // `goto` handler (0x157230) reads `index` and stores
                        // it into the script cursor; the leading 0x0b keeps
                        // the marker distinct from the user-visible `goto`.
                        tag.only(&["index"])?;
                        let index: usize = tag
                            .required_attr("index")?
                            .parse()
                            .with_context(|| {
                                format!(
                                    "{}: synthetic branch jump: `index` is not an item \
                                     index",
                                    tag.origin()
                                )
                            })?;
                        self.seek_item(index, &tag)?;
                        continue;
                    }
                    if tag.name == "wt" {
                        tag.only(&[])?;
                        // `[wt]` is the framework's own yield for queued work
                        // (`system/first.iet:18-21`); the queue drain itself is
                        // the loop head's job, so this only spends the frame.
                        if !self.bindings.queue_empty() {
                            return Ok(VmYield::WaitUntil(self.now));
                        }
                        continue;
                    }
                    if let Some(yielded) = self.run_tag(host, tag, Origin::Stream)? {
                        return Ok(yielded);
                    }
                }
            }
        }
    }

    fn next_item(&mut self) -> Option<Item> {
        let frame = self.frames.last_mut()?;
        let item = frame.items.get(frame.at)?.clone();
        frame.at += 1;
        self.item_index += 1;
        Some(item)
    }

    /// Whether the stream's next item is the framework's `[wt]`.
    ///
    /// The retail idiom is `[calllua…][wt]` pairs whose purpose is "let the
    /// queued work run, then continue" (`system/first.iet:18-21`). The native
    /// `[wt]` is the `wait` handler with no predicate (status 4), so natively
    /// the queue drains before it like before any other item; here `[wt]` keeps
    /// the frame yield it has always owned (`VmYield::WaitUntil`) and the drain
    /// stands aside for it, which preserves the host's one-yield-per-frame
    /// pacing without changing where queued work runs relative to the stream.
    fn next_item_is_wait(&self) -> bool {
        self.frames
            .last()
            .and_then(|frame| frame.items.get(frame.at))
            .map(|item| matches!(&item.kind, ItemKind::Tag { name, .. } if name == "wt"))
            .unwrap_or(false)
    }

    /// Fires one registered event handler at its real engine seam.
    ///
    /// The native trigger looks the registered name up as a Lua global and
    /// calls it with `(e, argument table)` (`0x146940` builds the table via
    /// `0x1bc7a0`). `0x1bc7a0` returns `al = 0` (`xor al, al` at `0x1bd196`) on
    /// a successful call and `al = 1` on a missing function or Lua error; every
    /// trigger (`0x14f6aa` for `onEnterFrame`, `0x15593f`/`0x1559be` for click
    /// waits, `0x1cd4ec` for `onSave`, `0x1ce490` for `onLoad`, `0x150fa5` for
    /// `onDebugSkipOut`) executes `test al, al; je <skip_clear>`, so a
    /// successful call keeps the registration active across subsequent fires
    /// (`system/init.lua:219` registers all six handlers once at boot). A
    /// missing or failing handler fails the step visibly by name while keeping
    /// the slot for explicit diagnostics.
    ///
    /// Fires one registered event handler with an empty argument table.
    fn fire_event(&mut self, slot: EventSlot) -> Result<()> {
        self.fire_event_with(slot, None)
    }

    /// Fires one registered event handler with an optional `file` argument.
    ///
    /// The native triggers are connected per face: `onEnterFrame` at the step
    /// seam (`0x14f68c`), `onClickWaitIn`/`onClickWaitOut` on the script-status
    /// transitions into and out of 1 (`0x1558a0` cases, fired by this
    /// machine's wait paths), `onSave` before the `save` tag writes
    /// (`0x1cd42a`, `{file=…}`), `onLoad` after the `load` tag reads
    /// (`0x1ce3d9`, `{file=…}`) and `onDebugSkipOut` after a `debugSkip`
    /// fast-forward (`0x150f00`). `onInputEvent` has no trigger site in
    /// `.text`.
    fn fire_event_with(&mut self, slot: EventSlot, file: Option<&str>) -> Result<()> {
        let Some(name) = self.bindings.event_handler(slot).map(str::to_owned) else {
            return Ok(());
        };
        let function = self.lua_function(&name);
        ensure!(
            matches!(function, Value::Function(_)),
            "{}: the registered handler `{name}` is not a Lua function; the \
             native trigger reports the missing function (`0x1bc9a6`) and \
             keeps the slot for explicit diagnostics",
            slot.name()
        );
        let arguments = self.lua.new_table();
        if let Some(file) = file {
            self.lua
                .set_field(arguments, "file", Value::bytes(file.as_bytes()))?;
        }
        self.sync_host_state();
        self.lua
            .call(
                &function,
                vec![self.bindings.object(), Value::Table(arguments)],
                &mut self.bindings,
            )
            .with_context(|| format!("{}: registered handler `{name}` failed", slot.name()))?;
        Ok(())
    }

    /// Publishes the frame stack to the binding layer before a Lua call, so
    /// `e:getScriptStack` reports the same cursors the machine is using.
    fn sync_host_state(&mut self) {
        let stack: Vec<(String, usize)> = self
            .frames
            .iter()
            .map(|frame| (frame.source.clone(), frame.at))
            .collect();
        self.bindings.set_script_stack(stack);
    }

    /// Applies the requests a Lua call left behind: `e:setScriptStack` and
    /// `e:debugSkip` select machine state the host layer cannot edit itself.
    fn drain_host_requests(&mut self) -> Result<()> {
        for _ in 0..16 {
            let mut progress = false;
            if let Some((file, index)) = self.bindings.take_pending_stack_set() {
                self.apply_stack_set(file, index)?;
                progress = true;
            }
            if let Some((index, label)) = self.bindings.take_pending_debug_skip() {
                self.apply_debug_skip(index, label)?;
                progress = true;
            }
            if !progress {
                return Ok(());
            }
        }
        bail!("e:setScriptStack/e:debugSkip requests did not settle after 16 rounds")
    }

    /// Writes the script status and fires the click-wait transition event of
    /// the native status writer (0x1558a0).
    fn set_script_status(&mut self, value: i64) -> Result<()> {
        if let Some(slot) = self.bindings.set_script_status(value) {
            self.fire_event(slot)?;
            self.drain_host_requests()?;
        }
        Ok(())
    }

    /// `e:setScriptStack{entry, …}`: the body (0x5c23d0) writes the last
    /// entry's `file` into `[engine+0xab0]` and its `index` into
    /// `[engine+0xac8]`. The adapter's frame identity is the executing source,
    /// so a different file is refused by name instead of silently recorded.
    fn apply_stack_set(&mut self, file: Option<String>, index: Option<i64>) -> Result<()> {
        if file.is_none() && index.is_none() {
            return Ok(());
        }
        let frame = self
            .frames
            .last_mut()
            .context("e:setScriptStack: no script frame is running")?;
        if let Some(file) = file {
            ensure!(
                file == frame.source,
                "e:setScriptStack: `{file}` is not the running frame `{}`; the native body \
                 (0x5c23d0) only records the current file at +0xab0 and never loads a script",
                frame.source
            );
        }
        if let Some(index) = index {
            ensure!(
                index >= 0 && index as usize <= frame.items.len(),
                "e:setScriptStack: index {index} is outside the running frame ({} items)",
                frame.items.len()
            );
            frame.at = index as usize;
        }
        Ok(())
    }

    /// `e:debugSkip{index=…}` / `{label=…}`: the body (0x1bea40) resolves the
    /// target into `[engine+0x33d0]`; the interpreter skips to it and fires
    /// `onDebugSkipOut` when the skip completes (0x150f00). The adapter
    /// fast-forwards the running frame to the same cursor (a target past the
    /// frame end, like the framework's `index=99999`, lands on the frame end).
    fn apply_debug_skip(&mut self, index: Option<i64>, label: Option<String>) -> Result<()> {
        let frame = self
            .frames
            .last_mut()
            .context("e:debugSkip: no script frame is running")?;
        let target = if let Some(index) = index {
            ensure!(index >= 0, "e:debugSkip: index {index} is negative");
            (index as usize).min(frame.items.len())
        } else if let Some(label) = label {
            *frame.labels.get(&label).with_context(|| {
                format!(
                    "e:debugSkip: label `{label}` names no label in `{}` (native body \
                     0x1bea40 reports the missing label at file 0x7e1a60)",
                    frame.source
                )
            })?
        } else {
            return Ok(());
        };
        frame.at = target;
        self.fire_event(EventSlot::DebugSkipOut)?;
        self.drain_host_requests()
    }

    fn run_lua_block(&mut self, item: &Located, bytes: &[u8]) -> Result<()> {
        let chunk = match item.line {
            Some(line) => format!("{}:{line}", item.source),
            None => item.source.clone(),
        };
        let function = self
            .lua
            .compile(bytes, &chunk)
            .with_context(|| format!("{chunk}: shared Lua rejected the `[lua]` block"))?;
        self.sync_host_state();
        self.lua
            .call(&function, Vec::new(), &mut self.bindings)
            .with_context(|| format!("{chunk}: `[lua]` block failed"))?;
        self.drain_host_requests()?;
        Ok(())
    }

    /// Pops one queued tag and wraps it as the dispatcher's input.
    fn take_queued_tag(&mut self) -> Result<Tag> {
        let queued = self
            .bindings
            .take_tag()
            .context("the tag queue reported work but yielded nothing")?;
        Ok(self.tag_from_queued(queued))
    }

    /// Runs the tags the input pump queued, ahead of the stream's own queue.
    ///
    /// `pending` is the queue length before the pump ran. Only what the pump
    /// added is taken: a `[stop]` keeps the stream's queue, as status 3 does
    /// natively (the frame drive model in `docs/native-api/artemis.md`), so the
    /// two populations are told apart by arrival. A pumped handler can queue
    /// more in turn — `btn_click`'s `call_lua` queues the `calllua` that runs
    /// `title_click` — so the drain repeats until the pump's work is empty.
    fn run_pump_tags(
        &mut self,
        host: &mut dyn HostServices,
        pending: usize,
        budget: u32,
    ) -> Result<Option<VmYield>> {
        let mut used = 0u32;
        let mut deferred_yield = None;
        while let Some(queued) = self.bindings.take_one_queued_from(pending) {
            ensure!(
                used < budget,
                "the input pump's dispatches queued more than {budget} tags in one frame; \
                 the native `e:tag` dispatches each one immediately (0x1c0691) and cannot \
                 leave work for a later frame"
            );
            used += 1;
            let defer_frame_hold = matches!(
                queued.name.as_str(),
                "lyprop" | "rt" | "print" | "/ruby" | "lysave" | "takess" | "var"
            );
            let tag = self.tag_from_queued(queued);
            if let Some(yielded) = self.run_tag(host, tag, Origin::Queue)? {
                if defer_frame_hold && matches!(yielded, VmYield::WaitUntil(_)) {
                    deferred_yield = Some(yielded);
                    continue;
                }
                return Ok(Some(yielded));
            }
        }
        Ok(deferred_yield)
    }

    /// Wraps one already-popped queue entry as the dispatcher's input.
    fn tag_from_queued(&mut self, queued: crate::bindings::QueuedTag) -> Tag {
        let tag = Tag {
            name: queued.name,
            attrs: queued.attrs,
            source: "queued tag".to_string(),
            line: None,
            index: self.queued_index,
            label: self.label.clone(),
        };
        self.queued_index += 1;
        tag
    }

    fn run_tag(
        &mut self,
        host: &mut dyn HostServices,
        mut tag: Tag,
        origin: Origin,
    ) -> Result<Option<VmYield>> {
        // The dispatcher substitutes `$` values before it resolves a handler,
        // so the Lua-first arm and the native arm see the same answers.
        self.expand_attributes(&mut tag)?;
        // A stream name the framework routes through `tags.<name>` runs that
        // handler first; `0`/`false`/`nil` lets the native handler continue.
        // See the module note and `host_map::DUAL_PRECEDENCE`.
        if origin == Origin::Stream {
            if let Some(handler) = self.bindings.lua_tag(&self.lua, &tag.name) {
                if self.call_lua_tag(handler, &tag)? {
                    return Ok(None);
                }
                if let Some(entry) = host_map::native_tag(&tag.name) {
                    return self.run_native(host, tag, entry.route, origin);
                }
                // The framework's own handler declined a name with no native
                // row: the command is consumed with no capability effect.
                return Ok(None);
            }
        }
        if let Some(entry) = host_map::native_tag(&tag.name) {
            return self.run_native(host, tag, entry.route, origin);
        }
        // A `macroadd` registration is the third name space after the native
        // table and `tags.*`; it expands to the label target it stored.
        if let Some(macro_tag) = self.macros.get(&tag.name).cloned() {
            return self.expand_macro(host, tag, macro_tag);
        }
        self.run_lua_tag(tag)
    }

    fn run_native(
        &mut self,
        host: &mut dyn HostServices,
        tag: Tag,
        route: Route,
        origin: Origin,
    ) -> Result<Option<VmYield>> {
        match route.state() {
            State::Handled => {}
            State::Unsupported => bail!(
                "{}: native tag `{}` is unsupported: {}",
                tag.origin(),
                tag.name,
                route.reason().unwrap_or("no reason recorded")
            ),
            State::Open => bail!(
                "{}: native tag `{}` is Open: {}",
                tag.origin(),
                tag.name,
                route.reason().unwrap_or("no reason recorded")
            ),
        }
        match tag.name.as_str() {
            "video" => self.begin_video(host, &tag),
            "jump" => {
                // `tags.jump` (`system/adv/system.lua:61-70`) evaluates `cond`
                // and returns 0 when true so execution falls through to the
                // native handler with `cond` still attached.
                tag.only(&["label", "file", "cond"])?;
                let label = tag.required_attr("label")?.to_string();
                match tag.attr("file") {
                    Some(file) => {
                        let file = file.to_string();
                        let bytes = self.pack.open(&file).with_context(|| {
                            format!("{}: `jump` to missing script `{file}`", tag.origin())
                        })?;
                        let frame = Self::frame(&file, &bytes)
                            .with_context(|| format!("{}: `jump` target", tag.origin()))?;
                        // `jump` (0x1577a0) resolves the container and the label
                        // into the running frame (0x144a30) and never pushes a
                        // frame (`0x17eb20` is reached only from the `call`
                        // helper `0x144ba0` and from `0x1cf561`). A jump the
                        // stream itself runs therefore re-targets the running
                        // frame in place, exactly like a same-container jump.
                        //
                        // A jump the Lua dispatcher issued (the queue route,
                        // `0x1c0691`) to *another* container is the guest move
                        // `0x1cf561` covers: the dispatching frame's cursor has
                        // to survive it, because `[return]` pops back to it. The
                        // framework leans on that: `fn.push` jumps to
                        // `system/script.asb`'s `popfunc%02d`
                        // (`system/adv/system.lua:442-458`) and expects
                        // `fn.pop`'s `[return]` (`...:460-476`) to land back on
                        // the screen it was opened from, and `tags.reset2` pops
                        // `#getScriptStack() - 1` frames with `[return]` to get
                        // "back to `first.iet` `*top`"
                        // (`system/ui/title.lua:313-357`). The reserved frame the
                        // target runs in is the one `getScriptStack` reports with
                        // its dispatching command.
                        let reserved = origin == Origin::Queue
                            && self
                                .frames
                                .last()
                                .is_some_and(|top| !top.source.is_empty() && top.source != file);
                        if reserved {
                            self.frames.push(frame);
                        } else if let Some(top) = self.frames.last_mut() {
                            *top = frame;
                        } else {
                            self.frames.push(frame);
                        }
                        self.seek(&label, &tag)?;
                    }
                    None => {
                        if origin == Origin::Queue
                            && self.frames.len() > 1
                            && self.frames.last().is_some_and(|top| top.source.is_empty())
                        {
                            // A same-file queued jump (such as `title_start` ->
                            // `e:tag{"jump", label="game_start"}`) seeks the
                            // underlying stream rather than the temporary empty
                            // pump frame.
                            self.frames.pop();
                        }
                        self.seek(&label, &tag)?;
                    }
                }
                // A jump is a cursor move, and a cursor move is what takes a
                // script off `[stop]`: `stop` (0x157690) writes status 3 and
                // never clears it (the frame drive model in `docs/native-api/artemis.md`),
                // while `jump` (0x1577a0) moves the cursor to another label.
                // The writer that returns the status cell to 0 was not located
                // (§9 ❓1), so this resume is the adapter's model and is
                // registered as `script stop resume`: without it
                // the title could never leave its stop, which is the whole
                // point of `title_start`'s `jump` (`system/ui/title.lua:303-308`).
                if self.halted || self.click_wait {
                    self.halted = false;
                    self.click_wait = false;
                    self.set_script_status(0)?;
                }
                Ok(None)
            }
            "call" => {
                // The native handler (RVA 0x157ad0) reads `file` (0x7d8a68)
                // and `label` (0x7de200): a cross-file call loads the other
                // container and enters its label; without `file` the caller's
                // stream is reused. `system/first.iet:213-215` pre-caches the
                // three ASB scripts this way (`call file="system/ui.asb"
                // label="last"`), which is the real boot's item-469 path.
                // `tags.call` (`system/adv/system.lua:72-81`) evaluates `cond`
                // and returns 0 when true so execution falls through here with
                // `cond` still attached.
                tag.only(&["label", "file", "cond"])?;
                let label = tag.required_attr("label")?.to_string();
                let frame = match tag.attr("file") {
                    Some(file) => {
                        let file = self.resolve_pack_path(&tag, &file)?;
                        let bytes = self.pack.open(&file).with_context(|| {
                            format!(
                                "{}: tag `call`: the pack holds no `{file}`",
                                tag.origin()
                            )
                        })?;
                        Machine::frame(&file, &bytes)
                            .with_context(|| format!("{}: tag `call` file `{file}`", tag.origin()))?
                    }
                    None => {
                        // A subroutine call keeps the caller's position: the
                        // new frame shares the stream and label map, so
                        // `[return]` resumes after the `[call]` item.
                        let caller = self.frames.last().with_context(|| {
                            format!("{}: no script frame to call from", tag.origin())
                        })?;
                        Frame {
                            items: Arc::clone(&caller.items),
                            labels: caller.labels.clone(),
                            at: 0,
                            source: caller.source.clone(),
                            label: String::new(),
                        }
                    }
                };
                self.frames.push(frame);
                self.seek(&label, &tag)?;
                if self.click_wait {
                    self.click_wait = false;
                    self.set_script_status(0)?;
                }
                Ok(None)
            }
            "return" => {
                tag.only(&[])?;
                // The framework's own record of the group it closed: `fn.pop`
                // queues `[return eq=1]` when the function stack it just
                // emptied carries `stop` (`system/adv/system.lua:469-473`).
                // The native handler (0x157df0) pops one frame either way, so
                // the attribute is accepted and not interpreted.
                self.frames.pop();
                if let Some(top) = self.frames.last() {
                    if !top.label.is_empty() {
                        self.label = top.label.clone();
                    }
                }
                if self.frames.is_empty() {
                    // The pop helper (0x155c40) answers `[engine+0xb78] == 0`
                    // to an emptied stack and the handler takes its status-14
                    // exit arm (0x157e3f). Only frames the dispatcher opened
                    // (`call`, and the reserved frame a Lua jump opens) can be
                    // popped off the bottom, so reaching this is the engine's
                    // own exit and stays terminal.
                    self.halted = true;
                    return Ok(Some(VmYield::Halted));
                }
                Ok(None)
            }
            "if" | "elseif" => {
                // Shared handler 0x17d3f0 for both names (registered at
                // 0x14caa4/0x14caf1): read `estimate`, read the leading
                // integer of the substituted value, and when it is zero make
                // the script cursor the item index the compiler wrote into
                // `index` (0x17d4d5-0x17d4f1). The comparison itself lives in
                // the attribute value, already evaluated by the dispatcher's
                // `$` substitution before the handler runs (`expand_attributes`,
                // 0x155520).
                tag.only(&["estimate", "index"])?;
                let value = tag.required_attr("estimate")?.to_string();
                if crate::expr::atoi(&value) == 0 {
                    let index = tag.required_attr("index")?.to_string();
                    let index: usize = index.parse().with_context(|| {
                        format!(
                            "{}: tag `{}`: `index` is not an item index: `{index}`",
                            tag.origin(),
                            tag.name
                        )
                    })?;
                    self.seek_item(index, &tag)?;
                }
                Ok(None)
            }
            "stop" | "exit" | "EXIT" => {
                tag.only(&[])?;
                // The native handlers write their status through the same
                // cells: `stop` (0x157690) sets 3 at 0x157726, `exit`
                // (0x157f40) sets 14 at 0x157f82. Only 14 is the tick's exit
                // arm (0x14f7c5); status 3 parks the stream and the tick keeps
                // running (the frame drive model in `docs/native-api/artemis.md`),
                // so the park keeps the `halted` flag and hands the host the
                // park yield instead of a terminal one.
                let exiting = tag.name != "stop";
                if !exiting && origin == Origin::Stream {
                    if let Some(top) = self.frames.last_mut() {
                        top.at = top.at.saturating_sub(1);
                    }
                }
                self.set_script_status(if exiting { 14 } else { 3 })?;
                self.halted = true;
                self.exited = exiting;
                Ok(Some(self.park_yield()))
            }
            "calllua" => {
                // The handler reads `function` (0x7de284) from the tag map and
                // nothing else; the tag's map itself becomes the call's table
                // argument, which is how the caller's own keys reach its Lua
                // body — the queued `trans_clear` enqueue's `wait`/`skip`/`sys`
                // (`system/extend/image_sys.lua:91`) and the key path's
                // `key`/`name`/`group`/`btn` (`system/adv/keyconfig.lua:143-145`,
                // re-dispatched by `call_lua`, `system/adv/system.lua:221-226`).
                // See `host_map::CALLLUA_ATTRIBUTES`. A `tags.*` name is the
                // executor's AST re-dispatch (`host_map::AST_DISPATCH_PREFIX`):
                // its keys are the command's own table, so the closed list
                // only applies to the framework's own dispatches.
                let name = tag.required_attr("function")?.to_string();
                if !name.starts_with(host_map::AST_DISPATCH_PREFIX) {
                    tag.only(host_map::CALLLUA_ATTRIBUTES)?;
                }
                let function = self.lua_function(&name);
                ensure!(
                    matches!(function, Value::Function(_)),
                    "{}: `[calllua function=\"{name}\"]` is not a Lua function",
                    tag.origin()
                );
                let command = self.command_table(&tag)?;
                self.sync_host_state();
                self.lua
                    .call(
                        &function,
                        vec![self.bindings.object(), command],
                        &mut self.bindings,
                    )
                    .with_context(|| {
                        format!("{}: `[calllua function=\"{name}\"]` failed", tag.origin())
                    })?;
                self.drain_host_requests()?;
                Ok(None)
            }
            // The click wait `@` (handler 0x15c320): the status writer
            // 0x1558a0 enters status 1 and fires `onClickWaitIn`; leaving 1
            // fires `onClickWaitOut`. A bare `wait` is *not* a click wait:
            // handler 0x15c480 reads its predicates (below), and without
            // attributes it engages a zero-millisecond clock wait with
            // status 4.
            //
            // The native body also has one branch this adapter cannot follow:
            // after the click-wait events and the debug-skip gate (0x5434f0 →
            // RVA 0x1434f0) it calls `[engine+0x74]` — the save manager —
            // through 0x1cd3c0(0, 0, name) where `name` is `autosave.dat`
            // (narrow literal at 0x3d8c9c) when `[engine+0xbb4] == 2` and the
            // empty string (0x32ecea) otherwise (0x15c443..0x15c461). That is
            // the `autosave allow="2"` resume load; the shipped boot sets
            // `allow="1"` (`system_starting`, `system/init.lua`), so the
            // branch is not reached by this title's flow and stays named here
            // instead of being implemented off-screen.
            "@" => {
                tag.only(&[])?;
                self.halted = false;
                self.set_script_status(1)?;
                if !self.consume_click_push() {
                    if origin == Origin::Stream {
                        if let Some(top) = self.frames.last_mut() {
                            top.at = top.at.saturating_sub(1);
                        }
                    }
                    self.click_wait = true;
                    return Ok(Some(VmYield::WaitForInput));
                }
                self.set_script_status(0)?;
                // A press that arrives while `@` executes is consumed here
                // directly (no click_wait hold). The harness's press edges
                // read this line just like the resume one.
                log::info!(target: "crysirror_artemis", "P2AClick pressed");
                Ok(None)
            }
            "wait" => self.begin_wait(&tag),
            "trans" => self.begin_transition(host, &tag),
            "lyc" => {
                self.create_layer(host, &tag)?;
                Ok(None)
            }
            "lydel" => {
                self.remove_layer(host, &tag)?;
                Ok(None)
            }
            "lyprop" => Ok(self
                .apply_layer_properties(host, &tag)?
                .then_some(VmYield::WaitUntil(self.now))),
            // The rename (0x168000) gives one node a second tree key.
            "lyrename" => {
                self.rename_layer(&tag)?;
                Ok(None)
            }
            // The engine reset (0x15afe0) reads no attribute and makes three
            // calls in this order: the save manager's slot-table rebuild
            // (`[engine+0x74]` -> 0x1cd3c0(0, 1, "") at 0x15b013, the
            // 0x1cd5df branch that rebuilds `[engine+0xaa0]` and does *not*
            // fire the `onSave` slot — a discard, not a write), the `ini.Boot`
            // re-read (0x14dcb0(1) at 0x15b01c), and `[engine+0x64]` vtable
            // `+0x1c` (0x15b026) — the variable store (the `var` handler
            // reaches the same object at 0x17845e) clearing every name that
            // does not begin with `g.` (0x7d8304) or `s.` (0x7d8308), i.e. the
            // temporary `t.` class. The save slot table is rebuilt from the
            // Save mount on demand; here we reload
            // `self.boot.script` onto a fresh frame stack, clear transient
            // variables, queued tags and per-scene state while keeping Lua
            // globals (`systemreset`/`androidreset`), `g.*`/`s.*` variables and
            // loaded font library aliases (`self.fonts`).
            "reset" => {
                tag.only(&[])?;
                let bytes = self.pack.open(&self.boot.script).with_context(|| {
                    format!(
                        "{}: tag `reset`: BOOT script `{}` is missing from the pack",
                        tag.origin(),
                        self.boot.script
                    )
                })?;
                let boot_frame = Self::frame(&self.boot.script, &bytes).with_context(|| {
                    format!(
                        "{}: tag `reset`: BOOT script `{}`",
                        tag.origin(),
                        self.boot.script
                    )
                })?;
                self.frames = vec![boot_frame];
                self.label.clear();
                self.halted = false;
                self.click_wait = false;
                self.clock_wait = None;
                self.se_wait = None;
                self.se_ids = [None, None, None];
                self.transition = None;
                self.set_script_status(0)?;
                self.bindings.clear_queue();
                let cleared = self.bindings.clear_transient_variables();
                // Remove any active host visuals (needed when `reset` runs
                // without a preceding `alldelete`, e.g. quick title / `end`)
                // and clear per-scene state while preserving Lua globals,
                // persistent `g.*`/`s.*` variables and loaded font aliases.
                let mut removals: Vec<Command> = self
                    .stale_visual_handles
                    .drain(..)
                    .map(|id| Command::RemoveVisual { id })
                    .collect();
                for (_, layer) in std::mem::take(&mut self.layers) {
                    if layer.shown {
                        removals.push(Command::RemoveVisual { id: layer.handle });
                    }
                }
                for (_, anim) in std::mem::take(&mut self.animations) {
                    if anim.last_frame_index.is_some()
                        && let Some(handle) = anim.visual_handle
                        && !removals
                            .iter()
                            .any(|cmd| matches!(cmd, Command::RemoveVisual { id } if *id == handle))
                    {
                        removals.push(Command::RemoveVisual { id: handle });
                    }
                }
                if !removals.is_empty() {
                    host.submit(self.client, &removals)
                        .with_context(|| format!("{}: tag `reset` visual cleanup", tag.origin()))?;
                }
                self.layer_aliases.clear();
                self.detached_sheets.clear();
                self.text_container_records.clear();
                self.pending_clip_layers.clear();
                self.pending_visual_resync = false;
                self.callbacks.clear();
                self.layer_events.clear();
                self.tweens.clear();
                self.deferred_tweens.clear();
                self.tween_set = false;
                self.deferred_text.clear();
                self.hover = None;
                self.ruby = None;
                self.message_layer = None;
                self.message_layers.clear();
                self.pending_captures.clear();
                self.pending_variable = None;
                self.sliders.clear();
                self.backlog_layer = None;
                self.font_stacks.clear();
                self.default_font.clear();
                self.links.clear();
                self.open_link = None;
                self.links_enabled = true;
                self.macros.clear();
                self.loop_counts.clear();
                self.unison_deadline = None;
                self.input_avoid_until = 0;
                self.clear_transition(host)?;
                self.control_skip = false;
                self.push_echo_pending = false;
                self.push_echo_suppress = false;
                if let Some(video) = self.active_video.take() {
                    video.finish(host, self.client)?;
                }
                for (_, video) in std::mem::take(&mut self.layer_videos) {
                    video.finish(host, self.client)?;
                }
                self.clear_animation_cache(host);
                log::debug!(
                    target: "crysirror_artemis",
                    "{}: tag `reset`: reloaded `{}` and cleared {cleared} temporary variable(s); \
                     the save discard (0x1cd3c0(0,1,\"\")) rebuilds on demand from Save mount",
                    tag.origin(),
                    self.boot.script
                );
                Ok(None)
            }
            // The tween pair: `lytween` (0x16c600) starts one record and
            // `lytweendel` (0x16eb50) removes the records of one layer. The
            // frame list at 0x14f644 advances them (see `advance_tweens`).
            "lytween" => {
                self.begin_tween(&tag)?;
                Ok(None)
            }
            "lytweendel" => {
                self.end_tweens(&tag)?;
                Ok(None)
            }
            // The tween set: `tweenset` (0x16f140) opens the engine cell
            // `[engine+0x3608]`, `/tweenset` (0x16f200) closes it. While it is
            // open a `lytween` joins the set instead of starting on its node.
            "tweenset" => {
                self.open_tween_set(&tag)?;
                Ok(None)
            }
            "/tweenset" => {
                self.close_tween_set(&tag)?;
                Ok(None)
            }
            "rt" => Ok(self
                .break_text_line(host, &tag)?
                .then_some(VmYield::WaitUntil(self.now))),
            "lyevent" => {
                self.register_layer_event(&tag)?;
                Ok(None)
            }
            "lysave" => {
                tag.only(&["id"])?;
                let id = tag.required_attr("id")?.into_owned();
                let layer = self.layers.get(&self.node_key(&id)).with_context(|| {
                    format!("{}: tag `lysave`: no layer `{id}` exists", tag.origin())
                })?;
                // The prefix capture is a full-frame lease like `takess`; the
                // native bitmap's consumers are unmodelled,
                // so the job is polled by
                // `poll_captures` and its product dropped instead of being
                // abandoned (an animation calling `lysave` per frame otherwise
                // pins one frame texture per call).
                let job = host
                    .begin_layer_prefix_image(self.client, self.boot.canvas, [layer.z, layer.z + 1])
                    .with_context(|| format!("{}: tag `lysave` layer `{id}`", tag.origin()))?;
                self.pending_captures.push(("lysave", job));
                Ok(Some(VmYield::WaitUntil(self.now)))
            }
            "takess" => {
                tag.only(&[])?;
                // The native body freezes the composed stage; the shared
                // frame capture is that composite. Canvas 0 is never
                // allocated — every layer handle is its own surface id — so
                // the old literal id was a dangling reference. The job is
                // polled by `poll_captures` and its product dropped: the
                // renderer leases one full-frame texture per live reader, and
                // the native screenshot bitmap has no modelled consumer yet.
                let job = host
                    .begin_frame_capture(self.client)
                    .with_context(|| format!("{}: tag `takess`", tag.origin()))?;
                self.pending_captures.push(("takess", job));
                Ok(Some(VmYield::WaitUntil(self.now)))
            }
            "savess" => {
                tag.only(host_map::SAVESS_ATTRIBUTES)?;
                host.begin_frame_capture(self.client)
                    .with_context(|| format!("{}: tag `savess`", tag.origin()))?;
                Ok(None)
            }
            "splay" | "seplay" | "voice" | "sxfade" => {
                self.play_audio(host, &tag)?;
                Ok(None)
            }
            "sfadein" | "sefadein" => {
                self.fade_in_audio(host, &tag)?;
                Ok(None)
            }
            "sfadeout" | "sefadeout" => {
                self.fade_out_audio(host, &tag)?;
                Ok(None)
            }
            "sfade" | "sefade" => {
                self.fade_audio(host, &tag)?;
                Ok(None)
            }
            "span" | "sepan" => {
                self.pan_audio(host, &tag)?;
                Ok(None)
            }
            "sstop" => {
                tag.only(host_map::SSTOP_ATTRIBUTES)?;
                self.stop_audio(host, &tag)?;
                Ok(None)
            }
            "sestop" => {
                tag.only(host_map::SESTOP_ATTRIBUTES)?;
                self.stop_audio(host, &tag)?;
                Ok(None)
            }
            "/voice" => {
                tag.only(&[])?;
                self.stop_audio(host, &tag)?;
                Ok(None)
            }
            "fontinit" => {
                self.load_font(host, &tag)?;
                Ok(None)
            }
            "var" => {
                self.set_variable(host, &tag)?;
                // The native handler answers `system="unixtime"` inside the
                // call (0x17a88f); a host clock sample is a worker dependency,
                // so the tag holds the stream at a frame boundary until the
                // answer lands (poll_pending_variable).
                Ok(self
                    .pending_variable
                    .is_some()
                    .then_some(VmYield::WaitUntil(self.now)))
            }
            "chgmsg" | "/chgmsg" => {
                self.select_message_layer(&tag)?;
                Ok(None)
            }
            // The pointer-glyph record: seven literals, one per-container
            // record, no draw path in the handler (0x164000).
            "glyph" => {
                self.record_glyph(&tag)?;
                Ok(None)
            }
            // The animation pair (0x16f560 and the shared layer deleter).
            "anime" => {
                self.record_animation(&tag)?;
                self.advance_animations(host)?;
                Ok(None)
            }
            "animedel" => {
                self.delete_animation(host, &tag)?;
                Ok(None)
            }
            "caption" => {
                self.set_caption(host, &tag)?;
                Ok(None)
            }
            // The Windows build registers `statusbar` on the shared platform
            // stub at RVA 0xb7ee0, whose whole body is `ret 8`: the tag reads
            // no attribute and does nothing.
            "statusbar" => {
                tag.only(&[])?;
                Ok(None)
            }
            "alreadyread" | "writebacklog" | "backlog" | "hide" | "skip" | "automode"
            | "rclick" => {
                self.apply_flag_tag(&tag)?;
                Ok(None)
            }
            "keyconfig" => {
                self.set_key_config(&tag)?;
                Ok(None)
            }
            "mouse" => {
                self.move_mouse(host, &tag)?;
                Ok(None)
            }
            "autosave" => {
                self.set_autosave(&tag)?;
                Ok(None)
            }
            "exec" => {
                self.run_command(host, &tag)?;
                Ok(None)
            }
            "prohibit" | "indent" | "wordparts" => {
                self.set_message_layout(&tag)?;
                Ok(None)
            }
            "font" => {
                self.set_message_font(&tag)?;
                Ok(None)
            }
            // The message text family: `print` (0x15ccb0), `ruby` (0x1618d0)
            // and `/ruby` (0x161a60) append to the current container's text
            // and publish it through the shared `TextRun` surface.
            "print" => Ok(self
                .print_text(host, &tag)?
                .then_some(VmYield::WaitUntil(self.now))),
            "ruby" => {
                self.open_ruby(&tag)?;
                Ok(None)
            }
            "/ruby" => Ok(self
                .close_ruby(host, &tag)?
                .then_some(VmYield::WaitUntil(self.now))),
            "rp" => {
                self.run_backlog_annotation(&tag)?;
                Ok(None)
            }
            // The native `tag` hands a whole command from its own map to the
            // dispatcher; `loop`/`macro*` are the script-state pair.
            "tag" => {
                self.enqueue_native_tag(&tag)?;
                Ok(None)
            }
            "loop" => self.run_loop(&tag),
            "macroadd" => {
                self.add_macro(&tag)?;
                Ok(None)
            }
            "macrodel" => {
                self.delete_macro(&tag)?;
                Ok(None)
            }
            "avoid" => self.begin_avoid(&tag),
            "unison" => self.begin_unison(&tag),
            "slider" => {
                self.record_slider(&tag)?;
                Ok(None)
            }
            "uidel" => {
                self.delete_ui(host, &tag)?;
                Ok(None)
            }
            "backloglayer" => {
                self.bind_backlog_layer(&tag)?;
                Ok(None)
            }
            "fontdefault" => {
                self.set_default_font(&tag)?;
                Ok(None)
            }
            "/font" => {
                self.pop_font(&tag)?;
                Ok(None)
            }
            "link" => {
                self.open_link(&tag)?;
                Ok(None)
            }
            "/link" => {
                self.close_link(&tag)?;
                Ok(None)
            }
            "linkreset" => {
                tag.only(host_map::LINK_RESET_ATTRIBUTES)?;
                self.links.clear();
                self.open_link = None;
                Ok(None)
            }
            "linkenable" | "linkdisable" => {
                self.toggle_links(&tag)?;
                Ok(None)
            }
            other if host_map::callback_tag(other).is_some() => {
                self.update_callback(&tag)?;
                Ok(None)
            }
            "scetween" => {
                if let Some(kind) = tag.attr("type") {
                    if matches!(kind.as_ref(), "hide" | "show") {
                        // The delivery harness observes the ESC/BACK message
                        // hide/show edges through this named line: the animated
                        // scene's frame delta cannot separate the small alpha
                        // tween from its own motion (2026-12-09).
                        log::info!(
                            target: "crysirror_artemis",
                            "P2AScetween type={kind}"
                        );
                    }
                }
                self.update_scene_tween(&tag)?;
                Ok(None)
            }
            "save" => {
                self.write_save(host, &tag)?;
                Ok(None)
            }
            // The native `load` (handler RVA 0x15aa80) is the save manager's
            // read path; the container layer is implemented, the payload
            // layers below it are named in `load_save`.
            "load" => {
                self.load_save(host, &tag)?;
                Ok(None)
            }
            // The native `flip` (RVA 0x172810) tests the engine's stop flag and
            // calls the renderer's present; it reads no attribute at all. The
            // host presents one frame per step, so naming that boundary is the
            // whole contract -- attributes are ignored exactly as the native
            // body ignores its parameter.
            "flip" => Ok(None),
            other => bail!(
                "{}: native tag `{other}` is marked handled but has no dispatcher; \
                 the contract table and the dispatcher disagree",
                tag.origin()
            ),
        }
    }

    /// The native `tag` (handler 0x157300): a textual command carried in the
    /// tag's own map.
    ///
    /// The handler splits its text on `\` (0x3d5ff8) and `,` (0x3d7d60) and
    /// resolves the first field in the engine registry (`+0xa70`). The adapter
    /// reads that text from `data` or the positional key `0`, turns each
    /// `\`-separated command into a queued record — `key=value` fields by name,
    /// bare fields by their positional index — and hands it to the same queue
    /// `e:tag`/`e:enqueueTag` push into, which is the whole native `tag` vs
    /// `e:tag` relationship.
    fn enqueue_native_tag(&mut self, tag: &Tag) -> Result<()> {
        tag.only(&["data"])?;
        let text = match tag.attr("data").or_else(|| tag.attr("0")) {
            Some(text) => text.into_owned(),
            None => bail!(
                "{}: tag `tag` requires the command text in `data` or the positional key `0`",
                tag.origin()
            ),
        };
        for command in text.split('\\') {
            let command = command.trim();
            if command.is_empty() {
                continue;
            }
            let mut fields = command.split(',');
            let target = fields
                .next()
                .expect("split yields at least one field")
                .trim()
                .to_string();
            let attrs: Vec<(String, Option<Vec<u8>>)> = fields
                .enumerate()
                .map(|(index, field)| {
                    let field = field.trim();
                    match field.split_once('=') {
                        Some((key, value)) => (
                            key.trim().to_string(),
                            Some(value.trim().as_bytes().to_vec()),
                        ),
                        None => (index.to_string(), Some(field.as_bytes().to_vec())),
                    }
                })
                .collect();
            ensure!(
                host_map::native_tag(&target).is_some()
                    || self.bindings.lua_tag(&self.lua, &target).is_some()
                    || self.macros.contains_key(&target),
                "{}: tag `tag`: target `{target}` is not a native tag, a `tags.*` handler or a \
                 macro registration",
                tag.origin()
            );
            self.bindings.enqueue_named(target, attrs);
        }
        Ok(())
    }

    /// Expands one `macroadd` registration into its label target.
    fn expand_macro(
        &mut self,
        host: &mut dyn HostServices,
        tag: Tag,
        macro_tag: MacroTag,
    ) -> Result<Option<VmYield>> {
        let mut attrs = vec![(
            "label".to_string(),
            Some(macro_tag.label.into_bytes()),
        )];
        if let Some(file) = macro_tag.file {
            attrs.push(("file".to_string(), Some(file.into_bytes())));
        }
        let jump = Tag {
            name: "jump".to_string(),
            attrs,
            source: format!("macro `{}`", tag.name),
            line: tag.line,
            index: tag.index,
            label: tag.label.clone(),
        };
        self.run_native(host, jump, Route::Control, Origin::Queue)
    }

    /// `macroadd`: registers a dynamic tag name that expands to a label.
    fn add_macro(&mut self, tag: &Tag) -> Result<()> {
        tag.only(host_map::MACROADD_ATTRIBUTES)?;
        let name = tag.required_attr("name")?.into_owned();
        ensure!(
            !name.is_empty(),
            "{}: tag `macroadd`: `name` is empty",
            tag.origin()
        );
        ensure!(
            !self.macros.contains_key(&name),
            "{}: tag `macroadd`: `{name}` is already registered; run `macrodel` first",
            tag.origin()
        );
        let label = tag.required_attr("label")?.into_owned();
        let file = tag.attr("file").map(|file| file.into_owned());
        self.macros.insert(name, MacroTag { label, file });
        Ok(())
    }

    /// `macrodel`: removes one registration; an unknown name fails by name.
    fn delete_macro(&mut self, tag: &Tag) -> Result<()> {
        tag.only(host_map::MACRODEL_ATTRIBUTES)?;
        let name = tag.required_attr("name")?.into_owned();
        ensure!(
            self.macros.remove(&name).is_some(),
            "{}: tag `macrodel`: `{name}` is not registered",
            tag.origin()
        );
        Ok(())
    }

    /// `loop`: a counted seek back to a label.
    ///
    /// The counter is keyed by the running frame and the label, so the same
    /// label in two scripts keeps two counts. A pass that has not reached
    /// `count` seeks; the pass that reaches it clears the counter and lets the
    /// stream continue, so the body runs exactly `count` times.
    fn run_loop(&mut self, tag: &Tag) -> Result<Option<VmYield>> {
        tag.only(host_map::LOOP_ATTRIBUTES)?;
        let label = tag.required_attr("label")?.into_owned();
        let count = tag
            .int("count")?
            .with_context(|| format!("{}: tag `loop` requires `count`", tag.origin()))?;
        ensure!(
            count >= 1,
            "{}: tag `loop`: `count` {count} is not a positive pass count",
            tag.origin()
        );
        let source = self
            .frames
            .last()
            .with_context(|| format!("{}: tag `loop`: no script frame is running", tag.origin()))?
            .source
            .clone();
        let key = (source, label.clone());
        let pass = {
            let counter = self.loop_counts.entry(key.clone()).or_insert(0);
            *counter += 1;
            *counter
        };
        if pass < count as u64 {
            self.seek(&label, tag)?;
            return Ok(None);
        }
        self.loop_counts.remove(&key);
        Ok(None)
    }

    /// `avoid`: suppresses input for the tag's `time` window (one frame when
    /// absent) and holds the stream on the frame clock for a longer one.
    fn begin_avoid(&mut self, tag: &Tag) -> Result<Option<VmYield>> {
        tag.only(host_map::AVOID_ATTRIBUTES)?;
        let time = tag.int("time")?.unwrap_or(0);
        ensure!(
            time >= 0,
            "{}: tag `avoid`: `time` {time} is negative",
            tag.origin()
        );
        let until = self.now.saturating_add(time.max(1) as u64);
        self.input_avoid_until = self.input_avoid_until.max(until);
        if time > 0 {
            return Ok(Some(VmYield::WaitUntil(until)));
        }
        Ok(None)
    }

    /// `unison`: waits for the running tweens and the pending workers.
    ///
    /// The barrier is stored on the machine and re-checked each step, because
    /// a one-shot yield would let the stream outrun the animation it asked to
    /// synchronise with. The deadline is the last running tween's end (or one
    /// frame when only workers are pending).
    fn begin_unison(&mut self, tag: &Tag) -> Result<Option<VmYield>> {
        tag.only(host_map::UNISON_ATTRIBUTES)?;
        let pending = !self.pending_audio.is_empty()
            || !self.pending_fonts.is_empty()
            || !self.pending_captures.is_empty()
            || self.pending_variable.is_some();
        if self.tweens.is_empty() && !pending && self.unison_deadline.is_none() {
            return Ok(None);
        }
        let mut deadline = self.now.saturating_add(1);
        for tween in &self.tweens {
            deadline = deadline.max(
                tween
                    .start
                    .saturating_add(tween.delay)
                    .saturating_add(tween.time),
            );
        }
        deadline = deadline.max(self.now.saturating_add(1));
        self.unison_deadline = Some(deadline);
        Ok(Some(VmYield::WaitUntil(deadline)))
    }

    /// `slider`: binds a widget record to the layer node it names.
    fn record_slider(&mut self, tag: &Tag) -> Result<()> {
        tag.only(host_map::SLIDER_ATTRIBUTES)?;
        let id = tag.required_attr("id")?.into_owned();
        let value = tag.int("value")?.unwrap_or(0);
        ensure!(
            (0..=1000).contains(&value),
            "{}: tag `slider`: `value` {value} is outside 0..=1000",
            tag.origin()
        );
        self.ensure_layer(tag, &id)?;
        self.sliders.insert(
            id.clone(),
            Slider {
                layer: id,
                value,
            },
        );
        Ok(())
    }

    /// `uidel`: removes the widget's layer subtree through `lydel`'s path and
    /// drops every record bound to it.
    fn delete_ui(&mut self, host: &mut dyn HostServices, tag: &Tag) -> Result<()> {
        tag.only(host_map::UIDEL_ATTRIBUTES)?;
        let id = tag.required_attr("id")?.into_owned();
        let prefix = format!("{id}.");
        self.sliders
            .retain(|key, _| key != &id && !key.starts_with(&prefix));
        if self.backlog_layer.as_deref() == Some(id.as_str()) {
            self.backlog_layer = None;
        }
        self.remove_layer(host, tag)
    }

    /// `backloglayer`: binds the layer node the backlog surface draws into.
    fn bind_backlog_layer(&mut self, tag: &Tag) -> Result<()> {
        tag.only(host_map::BACKLOGLAYER_ATTRIBUTES)?;
        let id = tag.required_attr("id")?.into_owned();
        self.ensure_layer(tag, &id)?;
        self.backlog_layer = Some(id);
        Ok(())
    }

    /// `fontdefault`: writes the default text sheet and makes it the bottom of
    /// the container's face stack.
    fn set_default_font(&mut self, tag: &Tag) -> Result<()> {
        tag.only(host_map::FONTDEFAULT_ATTRIBUTES)?;
        for (name, value) in &tag.attrs {
            self.default_font.insert(
                name.clone(),
                value
                    .as_deref()
                    .map(|bytes| String::from_utf8_lossy(bytes).into_owned())
                    .unwrap_or_default(),
            );
        }
        if let Some(container) = self.message_layer.clone() {
            self.ensure_layer(tag, &container)?;
            let defaults = self.default_font.clone();
            let layer = self
                .layers
                .get_mut(&container)
                .expect("the container node was ensured above");
            for (name, value) in defaults {
                layer.properties.values.insert(name, value);
            }
            self.font_stacks.remove(&container);
        }
        Ok(())
    }

    /// `/font`: restores the sheet the matching `font` replaced, or the
    /// `fontdefault` sheet when the stack is empty.
    fn pop_font(&mut self, tag: &Tag) -> Result<()> {
        tag.only(host_map::FONT_POP_ATTRIBUTES)?;
        let container = self.message_layer.clone().unwrap_or_default();
        self.ensure_layer(tag, &container)?;
        let restored = match self
            .font_stacks
            .get_mut(&container)
            .and_then(|stack| stack.pop())
        {
            Some(sheet) => Some(sheet),
            None if !self.default_font.is_empty() => Some(self.default_font.clone()),
            None => None,
        };
        let Some(restored) = restored else {
            log::warn!(
                target: "crysirror_artemis",
                "{}: tag `/font`: no open font block and no `fontdefault`; the sheet is unchanged",
                tag.origin()
            );
            return Ok(());
        };
        let layer = self
            .layers
            .get_mut(&container)
            .expect("the container node was ensured above");
        layer.properties.values = restored;
        Ok(())
    }

    /// `link`: opens a span over the current message container's text.
    fn open_link(&mut self, tag: &Tag) -> Result<()> {
        tag.only(host_map::LINK_ATTRIBUTES)?;
        let label = tag.required_attr("label")?.into_owned();
        ensure!(
            self.open_link.is_none(),
            "{}: tag `link`: a span is already open; close it with `/link` first",
            tag.origin()
        );
        let container = self.current_container(tag)?;
        self.ensure_layer(tag, &container)?;
        let start = self
            .layers
            .get(&container)
            .map(|layer| layer.text.text().chars().count())
            .unwrap_or(0);
        let file = tag.attr("file").map(|file| file.into_owned());
        self.open_link = Some(OpenLink {
            container,
            label,
            file,
            start,
        });
        Ok(())
    }

    /// `/link`: closes the open span at the container's current text end.
    fn close_link(&mut self, tag: &Tag) -> Result<()> {
        tag.only(host_map::LINK_POP_ATTRIBUTES)?;
        let Some(open) = self.open_link.take() else {
            log::warn!(
                target: "crysirror_artemis",
                "{}: tag `/link`: no open span; nothing is recorded",
                tag.origin()
            );
            return Ok(());
        };
        let end = self
            .layers
            .get(&open.container)
            .map(|layer| layer.text.text().chars().count())
            .unwrap_or(open.start)
            .max(open.start);
        self.links
            .entry(open.container.clone())
            .or_default()
            .push(TextLink {
                container: open.container,
                label: open.label,
                file: open.file,
                start: open.start,
                end,
                enabled: true,
            });
        Ok(())
    }

    /// `linkenable`/`linkdisable`: toggles one span by label, or every span
    /// when `id` is absent.
    fn toggle_links(&mut self, tag: &Tag) -> Result<()> {
        tag.only(host_map::LINK_TOGGLE_ATTRIBUTES)?;
        let enable = tag.name == "linkenable";
        let id = tag.attr("id").map(|id| id.into_owned());
        self.links_enabled = enable;
        for links in self.links.values_mut() {
            for link in links {
                if id.as_deref().is_none_or(|id| link.label == id) {
                    link.enabled = enable;
                }
            }
        }
        Ok(())
    }

    /// The `slider` widgets, keyed by the layer id they bind to.
    pub fn sliders(&self) -> &BTreeMap<String, Slider> {
        &self.sliders
    }

    /// The layer node `backloglayer` bound, if any.
    pub fn backlog_layer(&self) -> Option<&str> {
        self.backlog_layer.as_deref()
    }

    /// The sheet `fontdefault` installed as the face stack's bottom.
    pub fn default_font(&self) -> &BTreeMap<String, String> {
        &self.default_font
    }

    /// The link spans recorded for one message container.
    pub fn links(&self, container: &str) -> Option<&[TextLink]> {
        self.links.get(container).map(Vec::as_slice)
    }

    /// Whether link spans answer presses.
    pub fn links_enabled(&self) -> bool {
        self.links_enabled
    }

    /// The open `link` block: its label and start offset.
    pub fn pending_link(&self) -> Option<(&str, usize)> {
        self.open_link
            .as_ref()
            .map(|link| (link.label.as_str(), link.start))
    }

    /// Every dynamic tag registration, keyed by the tag name.
    pub fn macros(&self) -> &BTreeMap<String, MacroTag> {
        &self.macros
    }

    fn seek(&mut self, label: &str, tag: &Tag) -> Result<()> {
        let frame = self
            .frames
            .last_mut()
            .with_context(|| format!("{}: no script frame to seek in", tag.origin()))?;
        let at = *frame.labels.get(label).with_context(|| {
            format!(
                "{}: `{}` names no label in `{}`",
                tag.origin(),
                label,
                frame.source
            )
        })?;
        frame.at = at;
        frame.label = label.to_string();
        self.label = label.to_string();
        Ok(())
    }

    /// Applies the dispatcher's `$` substitution to every attribute value.
    ///
    /// The native dispatcher walks the tag's whole attribute map before it
    /// resolves a handler — Lua tag filter or native body — and replaces each
    /// value whose leading bytes are `$` with the variable manager's
    /// expression answer (0x15550e..0x1556df iterates the map, 0x155531 counts
    /// the dollars, 0x155618 calls the accessor 0x13eaa0 and writes the answer
    /// back over the value at 0x155634). It is one pass per dispatch: a queued
    /// tag and an `e:tag` both arrive through 0x154e70, and the substitution
    /// runs once, not once per consumer (`system/ui.asb:333` is
    /// `uitrans 0="$t.time"`).
    ///
    /// A bare word of an `.iet` item is the positional argument at that slot
    /// (`[loading off logo]`), which is an attribute value in the native map,
    /// so it takes the same substitution. The surface itself is
    /// [`crate::expr`].
    fn expand_attributes(&self, tag: &mut Tag) -> Result<()> {
        // The error context borrows the tag, so the answers are collected
        // before the write-back touches it.
        let attrs = tag.attrs.clone();
        let mut answers: Vec<Option<String>> = Vec::with_capacity(attrs.len());
        for (name, value) in &attrs {
            let text = match value {
                Some(bytes) => bytes.as_slice(),
                None => name.as_bytes(),
            };
            if text.first() != Some(&b'$') {
                answers.push(None);
                continue;
            }
            let text = std::str::from_utf8(text).with_context(|| {
                format!(
                    "{}: tag `{}`: attribute value is not UTF-8 text, so the `$` \
                     expression reader cannot evaluate it",
                    tag.origin(),
                    tag.name
                )
            })?;
            answers.push(Some(self.eval_attribute(text, tag)?));
        }
        for ((name, value), answer) in tag.attrs.iter_mut().zip(answers) {
            let Some(answer) = answer else { continue };
            match value {
                Some(bytes) => *bytes = answer.into_bytes(),
                None => *name = answer,
            }
        }
        Ok(())
    }

    /// Applies the dispatcher's `$` substitution to one attribute value.
    ///
    /// The native dispatcher (0x155520..0x1555ed) counts the leading `$`
    /// bytes of every attribute value and replaces the value with the
    /// variable manager's expression answer before the handler runs; the
    /// expression surface is [`crate::expr`]. Values without a leading `$`
    /// pass through untouched.
    fn eval_attribute(&self, value: &str, tag: &Tag) -> Result<String> {
        crate::expr::substitute(value, self.bindings.variables()).with_context(|| {
            format!(
                "{}: tag `{}`: attribute expression `{value}`",
                tag.origin(),
                tag.name
            )
        })
    }

    /// Sets the running frame's item cursor; the native `if`/`goto` handlers
    /// write the same index into `[engine+0xac8]`, which the interpreter loop
    /// reads as the next item (0x14f845).
    fn seek_item(&mut self, index: usize, tag: &Tag) -> Result<()> {
        let frame = self
            .frames
            .last_mut()
            .with_context(|| format!("{}: no script frame to seek in", tag.origin()))?;
        ensure!(
            index <= frame.items.len(),
            "{}: branch target {index} is outside the running frame `{}` ({} items)",
            tag.origin(),
            frame.source,
            frame.items.len()
        );
        frame.at = index;
        Ok(())
    }

    /// Resolve one pack path through the `e:setMagicPath` table.
    ///
    /// The script layer writes `name→prefix` (`system/init.lua:530`) and
    /// addresses entries as `":name/rest"`; a name the table does not hold
    /// fails the consumer by name with both the key and the original path.
    fn resolve_pack_path(&self, tag: &Tag, file: &str) -> Result<String> {
        match self.bindings.resolve_magic_path(file) {
            MagicPath::Plain(plain) => Ok(plain),
            MagicPath::Resolved(resolved) => Ok(resolved),
            MagicPath::Unknown { name, path } => bail!(
                "{}: tag `{}`: magic path name `{name}` is not bound (path `{path}`); \
                 the script must call e:setMagicPath before the tag runs",
                tag.origin(),
                tag.name
            ),
        }
    }

    /// The names one layer image may carry under the native extension rule.
    ///
    /// The framework passes the image stem without an extension (`lyc
    /// file=":bg/bg99a"` resolves to `image/bg/bg99a`), and the native image
    /// manager appends the platform extension from `system/csv_windows.tbl`
    /// (`rule_ext` `.png`) — the same rule `e:bindSurface` applies. The pack
    /// stores the full name (`image/bg/bg99a.png`).
    fn layer_image_candidates(file: &str) -> Vec<String> {
        let mut candidates = vec![file.to_string()];
        if !file.contains('.') {
            candidates.push(format!("{file}.png"));
        }
        candidates
    }

    /// Resolves one layer image entry to the pack-relative name it carries.
    ///
    /// A miss is not a script error. The native handler (RVA 0x166f90) hands
    /// the name to the image manager and inserts the layer tree node
    /// (vtable `+0xb4`) without testing whether the entry exists; its only
    /// "file not found" report (`0x3dea24` pushed at 0x16759f) belongs to the
    /// arm with no `file` attribute (the solid-`color` layer). The retail
    /// `game_start` itself queues `lyc id="1" file=":bg/white"`
    /// (`system/ui.asb:357`) and no volume carries such an entry, so the
    /// retail build runs this miss and the stream continues. The caller keeps
    /// the node image-less and names the miss.
    fn open_layer_image(&self, file: &str) -> Result<Option<String>> {
        for candidate in Self::layer_image_candidates(file) {
            if self.pack.resolve(&candidate).is_some() {
                return Ok(Some(candidate));
            }
        }
        Ok(None)
    }

    fn create_layer(&mut self, host: &mut dyn HostServices, tag: &Tag) -> Result<()> {
        // The native handler (RVA 0x166f90) reads exactly six literals: `file`
        // (0x7d8a68), `width` (0x7d8014), `height` (0x7d801c), `color`
        // (0x7d8120), `mask` (0x7dea5c) and `id` (0x7de38c). `path` is not a
        // `lyc` field at all: the framework composes `path..file` in Lua
        // before it queues the tag (`system/adv/image.lua:29,41`), so it is
        // outside the native vocabulary like any other unknown attribute.
        tag.only(&["id", "file", "width", "height", "color", "mask"])?;
        for attribute in ["width", "height", "color", "mask"] {
            if let Some(value) = tag.attr(attribute) {
                bail!(
                    "{}: tag `lyc`: `{attribute}=\"{}\"` names a native field of the \
                     image-less layer path (handler 0x166f90); the adapter has no shared \
                     mapping for a solid-color or masked layer, so it refuses by name",
                    tag.origin(),
                    value
                );
            }
        }
        let id = tag.required_attr("id")?.into_owned();
        let existing = self
            .layers
            .get(&id)
            .map(|layer| (layer.handle, layer.shown));
        let (handle, was_shown) = match existing {
            Some(prev) => prev,
            None => (self.layer_handle(tag, &id)?, false),
        };
        let file = self.resolve_pack_path(tag, &tag.required_attr("file")?.into_owned())?;
        // The delivery harness reads content edges from named lines: the
        // framework's `bg` maps to `lyc` calls, so the scene crossing is the
        // `bg17a` sheet appearing here (the animated scene's frame delta
        // cannot judge it, 2026-12-09).
        log::info!(
            target: "crysirror_artemis",
            "P2ALyc id={id} file={file}"
        );
        let z = self.layer_z(&id);
        let Some(file) = self.open_layer_image(&file)? else {
            // The native node exists with an empty sheet: nothing is drawn,
            // and later `lyprop`/`lydel` still address the id. The miss keeps
            // its name in `image_misses` and in the engine log.
            self.image_misses.insert(file.clone());
            log::warn!(
                target: "crysirror_artemis",
                "{}: tag `lyc`: the pack holds no {}; the native handler (0x166f90) \
                 inserts the layer without testing the entry, so the node stays \
                 image-less. The framework's own white sheet is `system/csv_windows.tbl` \
                 [\"white\"] = \":bg/bg99b\" (`image/bg/bg99b.png` is in the pack); the \
                 retail ASB literal `:bg/white` is not rewritten by the scripts",
                tag.origin(),
                Self::layer_image_candidates(&file)
                    .iter()
                    .map(|candidate| format!("`{candidate}`"))
                    .collect::<Vec<_>>()
                    .join(" or ")
            );
            self.pending_clip_layers.remove(&id);
            if was_shown {
                host.submit(self.client, &[Command::RemoveVisual { id: handle }])
                    .with_context(|| {
                        format!("{}: tag `lyc` clear replaced visual `{id}`", tag.origin())
                    })?;
            }
            self.layer_aliases.remove(&id);
            let properties = self.detached_sheets.remove(&id).unwrap_or_default();
            self.layers.insert(
                id,
                Layer {
                    handle,
                    z,
                    node: None,
                    properties,
                    text: MessageText::default(),
                    source_file: None,
                    natural_size: None,
                    shown: false,
                },
            );
            return Ok(());
        };
        // The native layer draws the entry at its decoded extent. The sheet is
        // the pack entry the adapter mounted as the client asset provider, so
        // the sprite names that path and no per-frame copy exists.
        let [width, height] = host
            .image_metadata(self.client)
            .and_then(|metadata| metadata.size(&file))
            .with_context(|| format!("{}: tag `lyc` image `{file}`", tag.origin()))?;
        let asset = VfsPath::new(Mount::Asset, &file)
            .with_context(|| format!("{}: tag `lyc` image `{file}`", tag.origin()))?;
        let bounds = Rect {
            x: 0,
            y: 0,
            width,
            height,
        };
        let node = VisualNode {
            z,
            visual: Visual::Sprite(Sprite {
                asset,
                bounds,
                tint: Color([255, 255, 255, 255]),
            }),
        };
        self.layer_aliases.remove(&id);
        let properties = self.detached_sheets.remove(&id).unwrap_or_default();
        self.layers.insert(
            id.clone(),
            Layer {
                handle,
                z,
                node: Some(node),
                properties,
                text: MessageText::default(),
                source_file: Some(file),
                natural_size: Some([width, height]),
                shown: was_shown,
            },
        );
        self.sync_layer_visual(host, tag, &id)?;
        Ok(())
    }

    /// The shared scene handle of one native layer id.
    ///
    /// An integer id keeps its two's-complement `i32` bits (batch 3's
    /// mapping: the corpus passes `-273` and the shared handle is `u32`); a
    /// path id gets an adapter-allocated handle.
    /// Two distinct tree keys whose handles
    /// would coincide fail by name — the native tree keys them apart, and the
    /// flat scene handle cannot.
    fn layer_handle(&mut self, tag: &Tag, id: &str) -> Result<u32> {
        if let Ok(raw) = id.parse::<i64>() {
            if let Ok(value) = i32::try_from(raw) {
                let handle = value as u32;
                if let Some((other, _)) = self
                    .layers
                    .iter()
                    .find(|(key, layer)| layer.handle == handle && key.as_str() != id)
                {
                    bail!(
                        "{}: tag `{}`: `id=\"{id}\"` and the live node `{other}` both map to \
                         scene handle {handle}; the native tree keys them apart but the flat \
                         scene handle cannot",
                        tag.origin(),
                        tag.name
                    );
                }
                return Ok(handle);
            }
        }
        Ok(self.allocate_layer_handle())
    }

    fn allocate_layer_handle(&mut self) -> u32 {
        loop {
            let handle = self.next_layer_handle;
            self.next_layer_handle = handle.wrapping_add(1);
            if !self.layers.values().any(|layer| layer.handle == handle) {
                return handle;
            }
        }
    }

    /// Draw order of one node: the leading integer of the id path when there
    /// is one (`1.80.mw.adv` → 1, `500.100` → 500, `-273` → -273), otherwise
    /// the next adapter order. The native tree's sibling order is not
    /// established.
    fn layer_z(&mut self, id: &str) -> i32 {
        if let Some(s0) = leading_index(id) {
            let mut parts = id.split('.');
            let _ = parts.next();
            let Some(seg1) = parts.next() else {
                return s0;
            };
            if (-1_000..=1_000).contains(&s0) {
                let s1 = seg1
                    .parse::<i32>()
                    .map(|v| v.clamp(0, 199))
                    .unwrap_or(50);
                let s2 = match parts.next() {
                    None => 0,
                    Some("bg") => 10,
                    Some("fg") => 30,
                    Some(seg) => seg
                        .parse::<i32>()
                        .map(|v| v.clamp(0, 99))
                        .unwrap_or(50),
                };
                let mut extra = id
                    .rsplit('.')
                    .next()
                    .and_then(|s| s.parse::<i32>().ok())
                    .map(|v| v.clamp(0, 9))
                    .unwrap_or(0);
                if id.contains(".btn.") {
                    extra += 20;
                }
                if id.ends_with(".adv") || id.ends_with(".name") || id.contains(".adv.") {
                    extra += 40;
                }
                return s0 * 2_000_000 + s1 * 10_000 + s2 * 100 + extra;
            }
            return s0;
        }
        let z = self.next_layer_z;
        self.next_layer_z += 1;
        z
    }

    /// The node key one layer name addresses.
    ///
    /// `lyrename` (handler RVA 0x168000) inserts the node it walked to under a
    /// second key (`to`, 0x1681fc) and never rewrites the node's own `id`, so
    /// the native tree holds one node under two names. The adapter keeps the
    /// node once and records the second name here; every lookup resolves
    /// through it. Chains are followed for a bounded number of hops so a
    /// pathological rename cannot loop.
    fn node_key(&self, id: &str) -> String {
        let mut key = id;
        for _ in 0..16 {
            match self.layer_aliases.get(key) {
                Some(next) if next.as_str() != key => key = next,
                _ => break,
            }
        }
        key.to_string()
    }

    /// The native `lyrename` (handler RVA 0x168000).
    ///
    /// The body reads two literals — `id` (0x7de38c) and `to` (0x7dea64) —
    /// and walks `id` through the layer tree (window vtable `+0xa0`, walker
    /// 0x1dc890). A walk that collects nothing logs「指定されたレイヤーが見つかり
    /// ません。」(0x3dea68, the literal immediately before `to`) and returns
    /// without inserting, so a missing id is not a script failure. Otherwise it
    /// copies the node handle and calls the same insert `lyc` uses (vtable
    /// `+0xb4`, 0x1681fc) with `to`, which is why the node answers to both keys
    /// while its own id stays as it was. The adapter records the second name as
    /// an alias on the one node instead of copying the node: a copy would carry
    /// its own sheet and diverge from the original on the first `lyprop`.
    fn rename_layer(&mut self, tag: &Tag) -> Result<()> {
        tag.only(&["id", "to"])?;
        let id = tag.required_attr("id")?.into_owned();
        let to = tag.required_attr("to")?.into_owned();
        let from = self.node_key(&id);
        if !self.layers.contains_key(&from) {
            log::warn!(
                target: "crysirror_artemis",
                "{}: tag `lyrename`: no layer `{id}` exists; the native walk collects \
                 nothing and logs 0x3dea68, so nothing is renamed",
                tag.origin()
            );
            return Ok(());
        }
        let target = self.node_key(&to);
        if target == from {
            // The walk resolves `to` to the node `id` already names: the tree
            // insert is already satisfied.
            return Ok(());
        }
        self.layer_aliases.insert(to, from);
        Ok(())
    }

    /// Creates the node for one id on first use, like the native tree lookup
    /// that copies the default container record. Only what the tags write is
    /// stored; the default record itself is not established.
    fn ensure_layer(&mut self, tag: &Tag, id: &str) -> Result<()> {
        if !self.layers.contains_key(&self.node_key(id)) {
            let handle = self.layer_handle(tag, id)?;
            let z = self.layer_z(id);
            self.layer_aliases.remove(id);
            // A text container the framework reuses after `lydel` keeps its
            // record (face/size/area); see `text_container_records`.
            let properties = self.text_container_records.remove(id).unwrap_or_default();
            self.layers.insert(
                id.to_string(),
                Layer {
                    handle,
                    z,
                    node: None,
                    properties,
                    text: MessageText::default(),
                    source_file: None,
                    natural_size: None,
                    shown: false,
                },
            );
        }
        Ok(())
    }

    /// Applies one `lyprop` sheet (handler RVA 0x168e50).
    ///
    /// The handler resolves the `id` string through the layer-tree walk
    /// (window vtable `+0xa0`, walker 0x1dc890) and applies the property
    /// sheet to the nodes the walk collects; an unresolved id collects
    /// nothing and the handler returns when the node vector is empty (tested
    /// at 0x569067). Only `alpha` and the text-container fields have shared
    /// destinations today: the retained `Sprite` tint (the tween parser
    /// divides `alpha` by 255.0 at 0x85be00, so the sheet value is 0–255)
    /// and the `TextRun` fields the same sheet names (`left`/`top`/`size`/
    /// `color`/`alpha`/`face`). Everything else is stored verbatim on the
    /// node.
    fn apply_layer_properties(
        &mut self,
        host: &mut dyn HostServices,
        tag: &Tag,
    ) -> Result<bool> {
        tag.only(LYPROP_ATTRIBUTES)?;
        let Some(id) = tag.attr("id").map(|id| id.into_owned()) else {
            return Ok(false);
        };
        // Device-observable visibility edge, logged before any layer-existence
        // gate: the delivery harness judges in-scene key pulses (ESC hide /
        // BACK show) through this line, because an animated scene's frame
        // delta cannot separate a small window toggle from its own motion
        // (2026-12-09).
        if let Some(visible) = tag.attr("visible") {
            log::info!(
                target: "crysirror_artemis",
                "P2AVisibility id={id} visible={visible}"
            );
        }
        let mut alpha = None;
        if let Some(raw) = tag.attr("alpha") {
            // The handler parses the sheet through one shared reader, not per
            // field: `alpha` is looked up by name (push 0x7d8060 at 0x169de2,
            // map read 0x582730 at 0x169e0b), the value goes through `atof`
            // (0x6c879f, call 0x169e1f), the quotient is divided by the
            // 255.0 constant at 0x85bd48 (0x169e24) and stored as a float
            // (0x169e31). So the field is a float with `atof`'s tolerance,
            // not an integer: `mw_alpha` sends `alpha=(p)` where `p` is
            // `repercent(conf.mw_alpha, 255)` and can be `false`
            // (`system/extend/adv_mw.lua:85-91`), which `atof` reads as 0.
            let value = atof(&raw).round();
            ensure!(
                (0.0..=255.0).contains(&value),
                "{}: tag `lyprop`: `alpha={value}` is outside 0..=255 \
                 (the handler divides alpha by 255.0 at 0x85bd48 and the shared \
                 tint is one byte per channel)",
                tag.origin()
            );
            alpha = Some(value as u8);
        }
        let _ = alpha;
        let node_key = self.node_key(&id);
        if let Some(layer) = self.layers.get_mut(&node_key) {
            for (name, value) in &tag.attrs {
                layer.properties.values.insert(
                    name.clone(),
                    value
                        .as_deref()
                        .map(|bytes| String::from_utf8_lossy(bytes).into_owned())
                        .unwrap_or_default(),
                );
            }
        } else {
            let sheet = self.detached_sheets.entry(id.clone()).or_default();
            for (name, value) in &tag.attrs {
                sheet.values.insert(
                    name.clone(),
                    value
                        .as_deref()
                        .map(|bytes| String::from_utf8_lossy(bytes).into_owned())
                        .unwrap_or_default(),
                );
            }
        }
        const VISUAL_ATTRS: &[&str] = &[
            "visible", "left", "top", "clip", "alpha", "color", "size", "width", "height", "face",
        ];
        let touches_visual = tag
            .attrs
            .iter()
            .any(|(name, _)| VISUAL_ATTRS.contains(&name.as_str()));
        if !touches_visual {
            return Ok(false);
        }
        let id_prefix = format!("{id}.");
        let key_prefix = format!("{node_key}.");
        let affected: Vec<String> = self
            .layers
            .keys()
            .filter(|candidate| {
                *candidate == &node_key
                    || candidate.starts_with(&id_prefix)
                    || candidate.starts_with(&key_prefix)
            })
            .cloned()
            .collect();
        let mut deferred = false;
        for key in affected {
            if self.sync_layer_visual(host, tag, &key)? {
                deferred = true;
            }
        }
        Ok(deferred)
    }

    fn layer_origin(&self, id: &str) -> (i32, i32) {
        let mut x: i64 = 0;
        let mut y: i64 = 0;
        let mut current = id;
        loop {
            if let Some(sheet) = self.sheet(current) {
                if let Some(raw) = sheet.get("left").map(str::trim).filter(|s| !s.is_empty()) {
                    x += atof(raw).round() as i64;
                }
                if let Some(raw) = sheet.get("top").map(str::trim).filter(|s| !s.is_empty()) {
                    y += atof(raw).round() as i64;
                }
            }
            match current.rsplit_once('.') {
                Some((parent, _)) => current = parent,
                None => break,
            }
        }
        (x as i32, y as i32)
    }

    fn layer_effective_alpha(&self, id: &str) -> u8 {
        let mut acc: u32 = 255;
        let mut current = id;
        let mut is_self = true;
        loop {
            if let Some(raw) = self
                .sheet(current)
                .and_then(|sheet| sheet.get("alpha"))
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                if is_self || raw.parse::<f64>().is_ok() {
                    let a = atof(raw).round().clamp(0.0, 255.0) as u32;
                    acc = (acc * a + 127) / 255;
                }
            }
            is_self = false;
            match current.rsplit_once('.') {
                Some((parent, _)) => current = parent,
                None => break,
            }
        }
        acc as u8
    }

    fn parse_layer_clip(&self, id: &str) -> Option<[i32; 4]> {
        let raw = self
            .sheet(id)?
            .get("clip")
            .map(str::trim)
            .filter(|s| !s.is_empty())?;
        let parts: Vec<i32> = raw
            .split(',')
            .filter_map(|p| p.trim().parse::<i32>().ok())
            .collect();
        if parts.len() == 4 && parts[2] > 0 && parts[3] > 0 {
            Some([parts[0], parts[1], parts[2], parts[3]])
        } else {
            None
        }
    }

    fn sync_layer_visual(
        &mut self,
        host: &mut dyn HostServices,
        tag: &Tag,
        key: &str,
    ) -> Result<bool> {
        let Some(layer) = self.layers.get(key) else {
            return Ok(false);
        };
        let handle = layer.handle;
        let z = layer.z;
        let shown = layer.shown;
        let is_text = !layer.text.is_empty()
            || layer
                .node
                .as_ref()
                .is_some_and(|node| matches!(node.visual, Visual::Text(_)));
        let source_file = layer.source_file.clone();
        let natural_size = layer.natural_size;

        if self.layer_hidden(key) {
            self.pending_clip_layers.remove(key);
            if shown {
                host.submit(self.client, &[Command::RemoveVisual { id: handle }])
                    .with_context(|| format!("{}: hide layer `{key}`", tag.origin()))?;
                if let Some(layer) = self.layers.get_mut(key) {
                    layer.shown = false;
                }
            }
            return Ok(false);
        }

        if is_text {
            return self.publish_message_text(host, tag, key);
        }

        let (Some(source_file), Some([nat_w, nat_h])) = (source_file, natural_size) else {
            return Ok(false);
        };
        let (left, top) = self.layer_origin(key);
        let alpha = self.layer_effective_alpha(key);
        let clip = self.parse_layer_clip(key);
        let needs_crop = clip.is_some_and(|[cx, cy, cw, ch]| {
            !(cx == 0 && cy == 0 && cw as u32 == nat_w && ch as u32 == nat_h)
        });

        let (draw_asset, width, height) = if needs_crop {
            let clip_rect = clip.expect("checked");
            let cache_key = (source_file.clone(), Some(clip_rect), None);
            if !self.animation_cache.contains_key(&cache_key) {
                let file_bytes = self
                    .pack
                    .open(&source_file)
                    .with_context(|| format!("{}: clip layer `{key}` open `{source_file}`", tag.origin()))?;
                let meta = host
                    .image_metadata(self.client)
                    .with_context(|| format!("{}: clip layer `{key}` image metadata", tag.origin()))?;
                match meta.begin_encoded(&source_file, Arc::from(file_bytes)) {
                    Ok(file_job) => {
                        self.animation_cache.insert(
                            cache_key.clone(),
                            AnimationPrep::Decoding {
                                file_entry: source_file.clone(),
                                clip: Some(clip_rect),
                                mask_entry: None,
                                file_job: Some(file_job),
                                file_img: None,
                                mask_job: None,
                                mask_img: None,
                            },
                        );
                    }
                    Err(CoreError::Unsupported(_)) => {
                        let asset = VfsPath::new(Mount::Asset, &source_file)?;
                        self.animation_cache.insert(
                            cache_key.clone(),
                            AnimationPrep::Ready {
                                asset,
                                size: [clip_rect[2] as u32, clip_rect[3] as u32],
                            },
                        );
                    }
                    Err(error) => {
                        return Err(anyhow::Error::from(error)).with_context(|| {
                            format!("{}: clip layer `{key}` decode `{source_file}`", tag.origin())
                        });
                    }
                }
            }
            let prep = self.animation_cache.remove(&cache_key);
            let next_prep = match prep {
                Some(AnimationPrep::Decoding {
                    file_entry,
                    clip,
                    mask_entry,
                    mut file_job,
                    mut file_img,
                    mask_job,
                    mask_img,
                }) => {
                    if file_img.is_none() {
                        file_img = poll_image_job(&mut file_job, &format!("layer `{file_entry}`"))?;
                    }
                    if let Some(ref src) = file_img {
                        let src_rgba = src.rgba();
                        let ([dw, dh], pixels) =
                            materialize_animation_pixels(src.size(), &src_rgba, clip, None)?;
                        let asset = self.publish_rgba_surface(host, dw, dh, pixels)?;
                        AnimationPrep::Ready {
                            asset,
                            size: [dw, dh],
                        }
                    } else {
                        AnimationPrep::Decoding {
                            file_entry,
                            clip,
                            mask_entry,
                            file_job,
                            file_img,
                            mask_job,
                            mask_img,
                        }
                    }
                }
                Some(ready) => ready,
                None => return Ok(false),
            };
            let ready_out = match &next_prep {
                AnimationPrep::Ready { asset, size } => Some((asset.clone(), size[0], size[1])),
                AnimationPrep::Decoding { .. } => None,
            };
            self.animation_cache.insert(cache_key, next_prep);
            match ready_out {
                Some(out) => {
                    self.pending_clip_layers.remove(key);
                    out
                }
                None => {
                    self.pending_clip_layers.insert(key.to_string());
                    return Ok(false);
                }
            }
        } else {
            self.pending_clip_layers.remove(key);
            let asset = VfsPath::new(Mount::Asset, &source_file)
                .with_context(|| format!("{}: layer `{key}` image `{source_file}`", tag.origin()))?;
            (asset, nat_w, nat_h)
        };

        let bounds = Rect {
            x: left,
            y: top,
            width,
            height,
        };
        let tint = Color([255, 255, 255, alpha]);
        let submitted = VisualNode {
            z,
            visual: Visual::Sprite(Sprite {
                asset: draw_asset,
                bounds,
                tint,
            }),
        };
        let pack_asset = VfsPath::new(Mount::Asset, &source_file)
            .with_context(|| format!("{}: layer `{key}` image `{source_file}`", tag.origin()))?;
        if let Some(layer) = self.layers.get_mut(key) {
            layer.node = Some(VisualNode {
                z,
                visual: Visual::Sprite(Sprite {
                    asset: pack_asset,
                    bounds,
                    tint,
                }),
            });
            layer.shown = true;
        }
        host.submit(self.client, &[Command::PutVisual { id: handle, node: submitted }])
            .with_context(|| format!("{}: tag `{}` scene submission", tag.origin(), tag.name))?;
        Ok(false)
    }

    fn advance_layer_clips(&mut self, host: &mut dyn HostServices) -> Result<()> {
        if self.pending_clip_layers.is_empty() {
            return Ok(());
        }
        let pending: Vec<String> = self.pending_clip_layers.iter().cloned().collect();
        let synthetic = Tag {
            name: "lyprop".to_string(),
            attrs: Vec::new(),
            source: "clip_poll".to_string(),
            line: None,
            index: self.queued_index,
            label: self.label.clone(),
        };
        for key in pending {
            self.sync_layer_visual(host, &synthetic, &key)?;
        }
        Ok(())
    }

    /// Starts one `lytween` animation (handler RVA 0x16c600).
    ///
    /// The body reads exactly the literals listed in [`Tween`] plus the
    /// framework's own transport fields: `sys` (set by `systween`,
    /// `system/adv/image.lua:449-453`) and `event` (read by
    /// `get_tweentime`, `image.lua:502-506`) ride the tag because `tween`
    /// hands `tcopy(param)` on unchanged, and the native body has no literal
    /// for either. A field outside that set fails by name: the adapter does
    /// not drop an animation instruction it has not established; the loop
    /// family (`loop`/`repeat`/`yoyo`/`loopdelay`/`sync`/`delete`) stays
    /// refused until its timeline is modelled.
    fn begin_tween(&mut self, tag: &Tag) -> Result<()> {
        tag.only(TWEEN_ATTRIBUTES)?;
        let id = tag.required_attr("id")?.into_owned();
        let param = tag.required_attr("param")?.into_owned();
        ensure!(
            TWEEN_PARAMS.contains(&param.as_str()),
            "{}: tag `lytween`: `param=\"{param}\"` is none of {TWEEN_PARAMS:?}; the handler \
             folds exactly those six names into the `lyprop` sheet (0x7d8060/0x7d8008/0x7d8010/\
             0x7d8110/0x7d8118/0x7d8068)",
            tag.origin()
        );
        let from = self.tween_number(tag, "from")?;
        let to = self.tween_number(tag, "to")?;
        // `time` and `msec` are two keys of one duration: the body reads
        // `time` (0x7de434) and falls back to `msec` (0x7de780) when it is
        // absent, then parses the chosen key with `atoi` (0x6cbcef).
        let time = match (tag.int("time")?, tag.int("msec")?) {
            (Some(value), _) => value,
            (None, Some(value)) => value,
            (None, None) => 0,
        };
        ensure!(
            time >= 0,
            "{}: tag `lytween`: `time`/`msec` {time} is negative; the native reader parses an \
             unsigned millisecond count",
            tag.origin()
        );
        let delay = tag.int("delay")?.unwrap_or(0);
        ensure!(
            delay >= 0,
            "{}: tag `lytween`: `delay` {delay} is negative",
            tag.origin()
        );
        let ease = match tag.attr("ease").as_deref() {
            None | Some("none") => TweenEase::Linear,
            Some("easeout_quad") => TweenEase::OutQuad,
            Some(other) => bail!(
                "{}: tag `lytween`: `ease=\"{other}\"` is not modelled; the handler compares \
                 thirty curve names at 0x3de59c..0x3de76c and this build states only the \
                 linear shape and `easeout_quad`",
                tag.origin()
            ),
        };
        // The completion command is captured from the same record: the body
        // checks `file` (0x3d8a68), `label` (0x3de200) and `handler`
        // (0x3de208) at 0x16e828..0x16e8a6 and, when one is set, builds the
        // deferred tag at 0x16e8eb..0x16e920. The tag name is the wrapper's
        // `handler='calllua'` (`system/adv/system.lua:205,217`), so the
        // callback cannot dispatch without it. The native command carries the
        // tag's whole map (0x5510c0 copies `[tag+0x1c]`); the adapter keeps
        // the callback keys this build established, `no` being the
        // `sback_delay` caller key (`system/ui/sceneback.lua:162,169-176`).
        let completion = match tag.attr("handler") {
            Some(handler) => {
                ensure!(
                    !handler.is_empty(),
                    "{}: tag `lytween`: `handler` is empty; the native body stores the tag name \
                     the completion dispatches (0x3de208) and an empty one resolves no handler",
                    tag.origin()
                );
                let mut attrs = Vec::new();
                for key in ["file", "label", "function", "sys", "no"] {
                    if let Some(value) = tag.attr_bytes(key) {
                        attrs.push((key.to_string(), Some(value.to_vec())));
                    }
                }
                Some(TweenCompletion {
                    handler: handler.into_owned(),
                    attrs,
                })
            }
            None => {
                for key in ["file", "label", "function"] {
                    ensure!(
                        tag.attr(key).is_none(),
                        "{}: tag `lytween`: `{key}` names a completion callback but the record \
                         has no `handler` to dispatch it through; the native body captures the \
                         command when any of `file`/`label`/`handler` is present \
                         (0x16e828..0x16e8a6), and only the wrapper's `handler='calllua'` \
                         supplies the tag name",
                        tag.origin()
                    );
                }
                None
            }
        };
        let record = Tween {
            id,
            param,
            from,
            to,
            start: self.now,
            delay: delay as u64,
            time: time as u64,
            ease,
            completion,
        };
        // The native record is built and validated the same way on both
        // paths; only the destination differs. With the set open the record
        // joins `[engine+0x3608]` (0x16de96 links it into the set, 0x16e6b2
        // records its id in `[engine+0x360c]`) and the node's own start call
        // at vtable `+0x50` is skipped; otherwise it starts on the node.
        if self.tween_set {
            self.deferred_tweens.push(record);
        } else {
            self.tweens.push(record);
        }
        Ok(())
    }
    /// One `from`/`to` value of a tween, parsed the way the native body does.
    ///
    /// The handler calls `atof` (0x6c879f) on both literals, so a trailing
    /// fraction is accepted.
    fn tween_number(&self, tag: &Tag, key: &str) -> Result<f64> {
        let raw = tag.required_attr(key)?;
        raw.trim().parse::<f64>().with_context(|| {
            format!(
                "{}: tag `lytween`: `{key}=\"{raw}\"` is not a number (the handler reads it with \
                 atof at 0x6c879f)",
                tag.origin()
            )
        })
    }

    /// Removes the animations of one layer (`lytweendel`, handler 0x16eb50).
    fn end_tweens(&mut self, tag: &Tag) -> Result<()> {
        tag.only(&["id"])?;
        let id = tag.required_attr("id")?.into_owned();
        self.tweens.retain(|tween| tween.id != id);
        self.deferred_tweens.retain(|tween| tween.id != id);
        Ok(())
    }

    /// Opens the native tween set (handler 0x16f140, 0xc0 bytes, `ret 8`).
    ///
    /// The body reads no attribute: when `[engine+0x3608]` is null it
    /// allocates a 0x18-byte record (vtable 0x7d734c, an empty list sentinel
    /// at `+4`, the sentinel self-linked at 0x16f1de/0x16f1e0) and stores it.
    /// A second `tweenset` while it exists is the same state, so the call is
    /// idempotent. The framework uses the pair to run several tweens on one
    /// property at once (`system/extend/image_fg.lua:296-300`,
    /// `system/adv/image.lua:522-545`).
    fn open_tween_set(&mut self, tag: &Tag) -> Result<()> {
        tag.only(&[])?;
        self.tween_set = true;
        Ok(())
    }

    /// Closes the native tween set (handler 0x16f200).
    ///
    /// The body reads `[engine+0x3608]`; with the cell clear it returns at
    /// 0x16f238 without doing anything. Otherwise it destroys the record
    /// (`0x1356c0`), clears the cell (0x16f243) and walks the id list at
    /// `[engine+0x360c]`. The adapter keeps the same two cells: the close
    /// starts the records the set accumulated, all at the close's clock, so a
    /// batch animates together.
    fn close_tween_set(&mut self, tag: &Tag) -> Result<()> {
        tag.only(&[])?;
        if !self.tween_set {
            return Ok(());
        }
        self.tween_set = false;
        let now = self.now;
        for mut tween in std::mem::take(&mut self.deferred_tweens) {
            tween.start = now;
            self.tweens.push(tween);
        }
        Ok(())
    }

    /// The message-text line break (`rt`, handler 0x15d3a0, 0x200 bytes).
    ///
    /// It is `改行` in the framework (`system/adv/message.lua:166-168`
    /// `rt2()` tags `rt` with `omitblankline="1"`; `system/adv/adv.lua:487-489`
    /// prints a line and then breaks it). The handler reads one literal,
    /// `omitblankline` (0x7de4c4): when it is present and its text differs from
    /// `"0"` (0x4aa770 against 0x7d7f1c, negated at 0x15d457) it calls
    /// `[engine+0x10]+0x5c` through vtable `+0xd4` with `true`, and with
    /// `false` in every other case. It then appends a copy of its own tag to
    /// the current container's command vector
    /// (`[[engine+0x74]+4][[engine+0x3450]]`, 0x40-byte records built with
    /// vtable 0x7d7148), i.e. the break is a queued command for the container
    /// the adapter's `MessageText` already models.
    fn break_text_line(&mut self, host: &mut dyn HostServices, tag: &Tag) -> Result<bool> {
        tag.only(host_map::RT_ATTRIBUTES)?;
        self.omit_blank_line = match tag.attr("omitblankline") {
            Some(value) => value != "0",
            None => false,
        };
        let container = self.current_container(tag)?;
        self.ensure_layer(tag, &container)?;
        let key = self.node_key(&container);
        self.layers
            .get_mut(&key)
            .expect("the container node was ensured above")
            .text
            .push_plain("\n");
        self.publish_message_text(host, tag, &container)
    }

    /// Advances every running animation by the current frame.
    ///
    /// Each sampled value is published the way the animation's own completion
    /// does it: the native body synthesises a `lyprop` for the layer (the
    /// literal at 0x16e969) and dispatches it, so the sheet write, the sprite
    /// tint and the shared `PutVisual` all go through one path. A record that
    /// captured a completion command dispatches it once, on the frame the
    /// interpolation reaches its end (0x16e8eb..0x16e920).
    fn advance_tweens(&mut self, host: &mut dyn HostServices) -> Result<Option<VmYield>> {
        if self.tweens.is_empty() {
            return Ok(None);
        }
        let now = self.now;
        // The list is cloned before the writes: publishing a value is a
        // `&mut self` operation (it re-`PutVisual`s the node), so the running
        // records cannot be borrowed across it.
        let running: Vec<(usize, Tween)> = self.tweens.iter().cloned().enumerate().collect();
        let mut finished = Vec::new();
        for (index, tween) in running {
            let (value, done) = tween.sample(now);
            let tag = Tag {
                name: "lyprop".to_string(),
                attrs: vec![
                    ("id".to_string(), Some(tween.id.clone().into_bytes())),
                    (
                        tween.param.clone(),
                        Some(tween.publish(value).into_bytes()),
                    ),
                ],
                source: "lytween".to_string(),
                line: None,
                index: self.queued_index,
                label: self.label.clone(),
            };
            self.apply_layer_properties(host, &tag)?;
            if done {
                finished.push((index, tween));
            }
        }
        // The records retire before their completions dispatch, so a callback
        // that starts or deletes an animation sees the finished one gone.
        for (index, _) in finished.iter().rev() {
            self.tweens.remove(*index);
        }
        for (_, tween) in finished {
            let Some(completion) = tween.completion else {
                continue;
            };
            let tag = Tag {
                name: completion.handler,
                attrs: completion.attrs,
                source: format!("lytween `{}` completion", tween.param),
                line: None,
                index: self.queued_index,
                label: self.label.clone(),
            };
            if let Some(yielded) = self.run_tag(host, tag, Origin::Queue)? {
                return Ok(Some(yielded));
            }
        }
        Ok(None)
    }

    /// Runs the input pump: layer hits, then the `setonpush` records.
    ///
    /// Native shape: the tick samples input every frame and dispatches the
    /// registrations the script stored. A pointer move sends `rollout` to the
    /// layer it left and `rollover` to the layer it entered; a press sends
    /// `click` to the layer under it; a key press sends the `setonpush` record
    /// of that key code. The order matters and is what the framework's own
    /// guards encode: `btn_clickex` records the pressed button in
    /// `flg.btnclick` (`system/ui/button.lua:159-172`) and
    /// `setonpush_calllua` refuses a click key with no `flg.btnclick`
    /// (`system/adv/keyconfig.lua:147-151`), so the layer event has to run
    /// before the key push. The hit test itself is the pump's model:
    /// the native walk is not located, so a
    /// candidate layer contributes the rectangle its sheet states — `clip`'s
    /// width and height at the origin of its nearest ancestor with `left`/`top`.
    fn pump_input(&mut self, host: &mut dyn HostServices) -> Result<bool> {
        // `avoid`'s window reads no event: the native suppression form is the
        // tag's whole effect, so the pump is skipped rather than filtered.
        if self.now < self.input_avoid_until {
            return Ok(false);
        }
        if self.layer_events.is_empty() && self.callbacks.is_empty() && self.sliders.is_empty() {
            return Ok(false);
        }
        let mut consumed_press = false;
        if !self.sliders.is_empty()
            && self.input.buttons_pressed & POINTER_BUTTON != 0
        {
            // A press inside a widget's stage rectangle maps the pointer's x
            // across the rectangle to the native 0..=1000 position.
            if let Some(id) = self.hit_test(self.input.pointer_x, self.input.pointer_y)? {
                let key = self.node_key(&id);
                if self.sliders.contains_key(&key) {
                    if let Some((left, _, width, _)) = self.layer_rect(&id)? {
                        if width > 0 {
                            let offset = i64::from(self.input.pointer_x) - left;
                            let value = (offset.clamp(0, width - 1) * 1000) / (width - 1).max(1);
                            self.sliders
                                .get_mut(&key)
                                .expect("the key was just found")
                                .value = value;
                            consumed_press = true;
                        }
                    }
                }
            }
        }
        let hit = self.hit_test(self.input.pointer_x, self.input.pointer_y)?;
        if hit != self.hover {
            if let Some(left) = self.hover.clone() {
                self.fire_layer_event(host_map::NativeEvent::Rollout, &left)?;
            }
            if let Some(entered) = hit.clone() {
                self.fire_layer_event(host_map::NativeEvent::Rollover, &entered)?;
            }
            self.hover = hit.clone();
        }
        if self.input.buttons_pressed & POINTER_BUTTON != 0 {
            if let Some(pressed) = hit {
                if self.fire_layer_event(host_map::NativeEvent::Click, &pressed)? {
                    consumed_press = true;
                }
            }
        }
        // The key family fires the records of the keys pressed this step; a
        // record whose code has no shared button (`124`/`125`, the touch and
        // pad blocks) cannot be pressed through `InputFrame` and is skipped.
        let pressed = self.input.buttons_pressed;
        let codes: Vec<i64> = self
            .callbacks
            .keys()
            .filter(|(event, _)| *event == host_map::NativeEvent::Push)
            .map(|(_, code)| *code)
            .collect();
        for code in codes {
            // The canonical bit and any host surrogate press the code
            // (`host_map::SURROGATE_KEYS`: TAB→F7 SAVE, SHIFT→F8 LOAD).
            if host_map::key_press_mask(code).is_some_and(|bit| pressed & bit != 0)
                && self.fire_key_push(code)?
                && !self.click_wait
            {
                consumed_press = true;
            }
        }
        // `keyconfig role="14"` is the framework's control-skip key list
        // (`system/adv/autoskip.lua:12,38`: CTRL and the three-finger code);
        // the native input pump consumes the role table `[engine+0x40]` and
        // fires the framework's `setoncontrolskipin/out` records
        // (`skipctrl_start`/`skipctrl_stop`, `...:20-21,213-221`).
        if let Some(keys) = self.flags.key_config.get(&14).cloned() {
            let mut down = false;
            let mut up = false;
            let released = self.bindings.released_mask();
            for code in keys {
                if let Some(mask) = host_map::key_press_mask(code) {
                    if pressed & mask != 0 {
                        down = true;
                    }
                    if released & mask != 0 {
                        up = true;
                    }
                }
            }
            if up {
                self.control_skip = false;
                self.fire_registered_event(host, host_map::NativeEvent::ControlSkipOut, 0)?;
            }
            if down {
                self.control_skip = true;
                self.fire_registered_event(host, host_map::NativeEvent::ControlSkipIn, 0)?;
            }
        }
        Ok(consumed_press)
    }

    /// Fires one registered `seton*`/`delon*` callback record by event and
    /// selector; the record's `function` runs through the shared Lua VM, or
    /// its `file`/`label` dispatches a `call` tag (`0x14698f`).
    fn fire_registered_event(
        &mut self,
        host: &mut dyn HostServices,
        event: host_map::NativeEvent,
        selector: i64,
    ) -> Result<bool> {
        let Some(record) = self.callbacks.get(&(event, selector)).cloned() else {
            return Ok(false);
        };
        if let Some(function) = record
            .attrs
            .iter()
            .find(|(name, _)| name.as_str() == "function")
            .and_then(|(_, value)| value.as_deref())
            .map(|value| String::from_utf8_lossy(value).into_owned())
        {
            let tag = Tag {
                name: "calllua".to_string(),
                attrs: record.attrs,
                source: format!("seton{} selector {selector}", event.stem()),
                line: None,
                index: self.queued_index,
                label: self.label.clone(),
            };
            self.invoke_lua_handler(&function, &tag)?;
            return Ok(true);
        }
        if record.file.is_some() || record.label.is_some() {
            let mut attrs = Vec::new();
            if let Some(file) = record.file {
                attrs.push(("file".to_string(), Some(file.into_bytes())));
            }
            if let Some(label) = record.label {
                attrs.push(("label".to_string(), Some(label.into_bytes())));
            }
            let tag = Tag {
                name: "call".to_string(),
                attrs,
                source: format!("seton{} selector {selector}", event.stem()),
                line: None,
                index: self.queued_index,
                label: self.label.clone(),
            };
            let _ = self.run_tag(host, tag, Origin::Queue)?;
            return Ok(true);
        }
        Ok(false)
    }

    /// Dispatches one registered `lyevent` handler with the tag it stored.
    ///
    /// The native registration publishes the tag copy on the layer object
    /// (0x16a9b7); the pump hands that copy back to the dispatcher, whose
    /// `handler="calllua"` names the route. Calling the function directly is
    /// the same body: `calllua` reads one field, `function`, and passes the
    /// whole table (0x158080).
    fn fire_layer_event(
        &mut self,
        event: host_map::NativeEvent,
        id: &str,
    ) -> Result<bool> {
        let Some(record) = self.layer_events.get(&(event, id.to_string())).cloned() else {
            return Ok(false);
        };
        let tag = Tag {
            name: "calllua".to_string(),
            attrs: record.attrs,
            source: format!("lyevent `{}`", event.stem()),
            line: None,
            index: self.queued_index,
            label: self.label.clone(),
        };
        log::debug!(
            target: "crysirror_artemis",
            "lyevent `{}`: dispatching layer {id} to handler {}",
            event.stem(),
            record.handler
        );
        self.invoke_lua_handler(&record.handler, &tag)?;
        Ok(true)
    }

    /// Dispatches the `setonpush` record of one Artemis key code.
    fn fire_key_push(&mut self, code: i64) -> Result<bool> {
        let Some(record) = self
            .callbacks
            .get(&(host_map::NativeEvent::Push, code))
            .cloned()
        else {
            return Ok(false);
        };
        let Some(function) = record
            .attrs
            .iter()
            .find(|(name, _)| name.as_str() == "function")
            .and_then(|(_, value)| value.as_deref())
            .map(|value| String::from_utf8_lossy(value).into_owned())
        else {
            bail!(
                "setonpush key {code}: the record names no `function`; the native pump hands the \
                 stored tag to the dispatcher, whose `handler` field needs one"
            );
        };
        let tag = Tag {
            name: "calllua".to_string(),
            attrs: record.attrs,
            source: format!("setonpush key {code}"),
            line: None,
            index: self.queued_index,
            label: self.label.clone(),
        };
        self.invoke_lua_handler(&function, &tag)?;
        Ok(true)
    }

    /// One Lua function by the name a `function` attribute carries.
    ///
    /// A dotted name is a table path, not a global key. The scenario executor
    /// writes `["function"] = "tags."..p[1]`
    /// (`system/adv/mainloop.lua:186-190`) and `tags` is a plain Lua table
    /// (`system/extend/script.lua:80` `function tags.ex`), so `tags.ex` can
    /// only resolve by walking `tags` then `ex`. The engine resolves it that
    /// way: the shared name-to-function helper (RVA 0x1bc7a0) builds the
    /// one-character string `.` (literal 0x3d1f90, `push 1` / `push 0x7d1f90`
    /// at 0x1bc80e/0x1bc810) and hands the name to the split at 0x1bc84d; the
    /// `calllua` handler calls the same helper (0x1580f1) and the event
    /// trigger does too (0x14698f). An unresolvable path answers `Nil` and the
    /// caller reports it by name.
    fn lua_function(&self, name: &str) -> Value {
        let mut parts = name.split('.');
        let Some(first) = parts.next() else {
            return Value::Nil;
        };
        let mut value = self.lua.global(first);
        for part in parts {
            let Value::Table(table) = value else {
                return Value::Nil;
            };
            match self.lua.get_field(table, part) {
                Ok(next) => value = next,
                Err(_) => return Value::Nil,
            }
        }
        value
    }

    /// Calls one Lua function with the tag table, as the `calllua` handler
    /// does (RVA 0x158080): one attribute is read — `function` — and the tag's
    /// own map becomes the call's table argument.
    fn invoke_lua_handler(&mut self, name: &str, tag: &Tag) -> Result<()> {
        let function = self.lua_function(name);
        ensure!(
            matches!(function, Value::Function(_)),
            "{}: `handler` names `{name}`, which is not a Lua function",
            tag.origin()
        );
        let command = self.command_table(tag)?;
        self.sync_host_state();
        self.lua
            .call(
                &function,
                vec![self.bindings.object(), command],
                &mut self.bindings,
            )
            .with_context(|| format!("{}: handler `{name}` failed", tag.origin()))?;
        self.drain_host_requests()?;
        Ok(())
    }

    /// The registered layer under one stage point, if any.
    ///
    /// Candidates are the layers with a `lyevent` registration; the topmost is
    /// the one with the greatest draw order and, on a tie, the greatest id.
    /// The native sibling order of a path tree is not established,
    /// so a tie is broken by the key instead of
    /// guessed at.
    ///
    /// A layer the tree switched off is not a candidate. `title_page`
    /// (`system/ui/title.lua:96-107`) toggles `visible` on the two parents
    /// `500.bt`/`500.ex` only, while `csvbtn3` registers every row of
    /// `csv.ui_title` on its own child layer (`system/ui/button.lua:100`), so
    /// both pages stay registered and their rectangles overlap: `bt_load` is
    /// `497,628 200x67` and the other page's `bt_cg` is `512,628 168x67`
    /// (`system/csv_android.tbl:589`, `:596`). Without the inherited
    /// `visible`, a press meant for one page lands on the hidden page's
    /// button. The retail data fixes the inheritance: the parent is the only
    /// node the page switch writes.
    fn hit_test(&self, x: i32, y: i32) -> Result<Option<String>> {
        let mut ids: BTreeSet<&String> = BTreeSet::new();
        for (_, id) in self.layer_events.keys() {
            ids.insert(id);
        }
        // A slider widget answers presses even without a registered `lyevent`.
        for id in self.sliders.keys() {
            ids.insert(id);
        }
        let mut best: Option<(&String, i32)> = None;
        for id in ids {
            if self.layer_hidden(id) {
                continue;
            }
            let Some((left, top, width, height)) = self.layer_rect(id)? else {
                continue;
            };
            if i64::from(x) < left
                || i64::from(y) < top
                || i64::from(x) >= left + width
                || i64::from(y) >= top + height
            {
                continue;
            }
            let z = self
                .layers
                .get(&self.node_key(id))
                .map(|layer| layer.z)
                .unwrap_or(0);
            let better = match best {
                None => true,
                Some((chosen, chosen_z)) => (z, id.as_str()) > (chosen_z, chosen.as_str()),
            };
            if better {
                best = Some((id, z));
            }
        }
        Ok(best.map(|(id, _)| id.clone()))
    }

    /// Whether a layer or one of its ancestors states `visible="0"`.
    ///
    /// `lyprop visible` writes the parent a page switch toggles
    /// (`system/ui/title.lua:96-107`); a child inherits it, which is the only
    /// shape the retail page switch can mean.
    fn layer_hidden(&self, id: &str) -> bool {
        let hidden = |key: &str| {
            self.sheet(key)
                .and_then(|sheet| sheet.get("visible"))
                .is_some_and(|value| value.trim() == "0")
        };
        if hidden(id) {
            return true;
        }
        let mut current = id;
        while let Some((parent, _)) = current.rsplit_once('.') {
            if hidden(parent) {
                return true;
            }
            current = parent;
        }
        false
    }

    /// The property sheet of one id: a live layer's, or the one `lyprop`
    /// stored for an id that has no node (`detached_sheets`).
    fn sheet(&self, key: &str) -> Option<&PropertySheet> {
        self.layers
            .get(&self.node_key(key))
            .map(|layer| &layer.properties)
            .or_else(|| self.detached_sheets.get(key))
    }

    /// The stage rectangle of one layer.
    ///
    /// The origin is the layer's own `left`/`top` or, when it has none, the
    /// nearest ancestor path that states one: `csvbtn3` places a button by
    /// tagging the parent (`system/ui/button.lua:63`) while the image child
    /// (`500.bt.2.0`) carries only `clip`. The extent is the `clip` rectangle's
    /// width and height — the source-image crop the button image is drawn
    /// through (`clip="0,0,136,66"`, `csv_android.tbl:586`) — or the uploaded
    /// image size when no clip is stated.
    ///
    /// A layer with neither an origin nor an extent has no established hit
    /// area and is skipped, not silently treated as a point at the origin.
    fn layer_rect(&self, id: &str) -> Result<Option<(i64, i64, i64, i64)>> {
        let value = |key: &str, name: &str| -> Option<i64> {
            self.sheet(key)?
                .get(name)
                .and_then(|raw| raw.trim().parse::<i64>().ok())
        };
        let Some(left) = value(id, "left").or_else(|| self.ancestor_value(id, "left")) else {
            return Ok(None);
        };
        let Some(top) = value(id, "top").or_else(|| self.ancestor_value(id, "top")) else {
            return Ok(None);
        };
        let clip = self
            .sheet(id)
            .and_then(|sheet| sheet.get("clip"))
            .map(str::trim)
            .filter(|clip| !clip.is_empty());
        let (width, height) = match clip {
            Some(clip) => {
                let parts: Vec<i64> = clip
                    .split(',')
                    .filter_map(|part| part.trim().parse::<i64>().ok())
                    .collect();
                ensure!(
                    parts.len() == 4,
                    "layer `{id}`: `clip=\"{clip}\"` is not `x,y,width,height`; the hit area needs \
                     the crop's extent"
                );
                (parts[2], parts[3])
            }
            None => {
                let Some(node) = self
                    .layers
                    .get(&self.node_key(id))
                    .and_then(|layer| layer.node.as_ref())
                else {
                    return Ok(None);
                };
                match &node.visual {
                    Visual::Sprite(sprite) => {
                        (i64::from(sprite.bounds.width), i64::from(sprite.bounds.height))
                    }
                    _ => return Ok(None),
                }
            }
        };
        Ok((width > 0 && height > 0).then_some((left, top, width, height)))
    }

    /// The first `left`/`top` a dotted id's ancestors state.
    fn ancestor_value(&self, id: &str, name: &str) -> Option<i64> {
        let mut current = id;
        while let Some((parent, _)) = current.rsplit_once('.') {
            if let Some(value) = self
                .sheet(parent)
                .and_then(|sheet| sheet.get(name))
                .and_then(|raw| raw.trim().parse::<i64>().ok())
            {
                return Some(value);
            }
            current = parent;
        }
        None
    }

    fn remove_layer(&mut self, host: &mut dyn HostServices, tag: &Tag) -> Result<()> {
        tag.only(&["id"])?;
        let Some(id) = tag.attr("id").map(|id| id.into_owned()) else {
            return Ok(());
        };
        // The native `lydel` handler (RVA 0x167e80) does not parse `id` with
        // `atoi`: it hands the string to the layer-tree walker (0x1dc890),
        // which resolves the id path against the native layer tree and erases
        // the named node's subtree. The retail corpus measures that range:
        // `ui.asb` `game_start` (items 236-240) deletes `1`, `500`, `600`,
        // `ui` and `titlecache` to clear the whole per-name namespaces — the
        // title's `500.*` buttons/logo and the scene's `1.*` layers — before
        // `reset2` starts the game, and `title_page`
        // (`system/ui/title.lua:96-107`) toggles the parent layers `500.bt`/
        // `500.ex` that exist here only as dotted prefixes. A path that names
        // no node erases nothing. Whether the erase also spans *siblings* of
        // the named node (if the walker collects a chain) is still not
        // established.
        let key = self.node_key(&id);
        let prefix = format!("{key}.");
        let doomed: Vec<String> = self
            .layers
            .keys()
            .filter(|candidate| *candidate == &key || candidate.starts_with(&prefix))
            .cloned()
            .collect();
        for doomed_key in doomed {
            let layer = self
                .layers
                .remove(&doomed_key)
                .expect("the key was collected from the layer map");
            let layer_video = self.layer_videos.remove(&doomed_key);
            // The message-container record is not part of the layer tree. Its
            // face marks a text container (`font` writes it,
            // `system/init.lua:443`); park the sheet so a later `font`/`print`
            // on the same id reads the record the framework's one-time
            // `set_textfont` guard assumes is still there
            // (`system/adv/system.lua:189-216`).
            if layer.properties.values.contains_key("face") {
                self.text_container_records
                    .insert(doomed_key.clone(), layer.properties.clone());
            }
            // The node is gone, so every second key `lyrename` gave it names
            // nothing any more; the adapter keeps the store consistent instead
            // of leaving a dangling alias.
            self.layer_aliases.retain(|_, target| *target != doomed_key);
            self.pending_clip_layers.remove(&doomed_key);
            if let Some(video) = layer_video {
                // The clip's visual id is the layer handle; finish releases
                // the shared media slot and submits the matching removal.
                video.finish(host, self.client)?;
            } else {
                host.submit(self.client, &[Command::RemoveVisual { id: layer.handle }])
                    .with_context(|| format!("{}: tag `lydel` scene submission", tag.origin()))?;
            }
        }
        // The nodes carry their events and their parent property sheets; the
        // subtree erase takes those too (the sheets feed the hit test's
        // ancestor origins and `visible` inheritance).
        self.detached_sheets
            .retain(|candidate, _| candidate != &key && !candidate.starts_with(&prefix));
        self.layer_events
            .retain(|(_, candidate), _| candidate != &key && !candidate.starts_with(&prefix));
        Ok(())
    }

    /// Stores one `lyevent` registration.
    ///
    /// The native tag carries **one** event per tag: `type` names it and
    /// `function` names the Lua handler the engine would `calllua`. The retail
    /// writer is the framework wrapper `lyevent(param)`
    /// (`system/adv/keyconfig.lua:442-498`), which expands one call into a tag
    /// per present `click`/`over`/`out`/`drag` key with
    /// `handler="calllua"`, `mode = param.mode or "init"` and
    /// `["function"] = p.click`/`p.over`/`p.out` (bracket form: `function` is a
    /// Lua keyword). The handler body (RVA 0x16a460, registered for the name at
    /// 0x14ad41) pushes exactly four attribute names: `id` (0x3de38c), `type`
    /// (0x3de37c) matched against the six event names (0x3deb54..0x3deb80),
    /// `mode` (0x3de2b0) and `penetration` (0x3deb88); it copies the whole tag
    /// (`0x16aa71` reserves 0x40 bytes and `0x5510c0` takes the tag) before it
    /// publishes the event on the layer's vtable `+0x80` (0x16a9b7), so
    /// `function` and the framework's own `name`/`key`/`no` ride along in the
    /// record untouched.
    ///
    /// The wrapper hands on `local p = tcopy(param)` (`system/adv/func.lua:
    /// 211-217`), so a retail tag also carries the caller's sibling
    /// `click`/`over`/`out`/`dragin`/`drag`/`dragout` keys (`csvbtn3` sends
    /// all three event keys, `system/ui/button.lua:100`); they are the
    /// wrapper's input fields, never handler fields, and are accepted here for
    /// that reason. `mode` has four established values — `init` (0x3de518),
    /// `reset` (0x3d8538), `enable` (0x3deb94), `disable` (0x3deb9c) — and only
    /// the `init` registration is modelled; the other three fail by name.
    fn register_layer_event(&mut self, tag: &Tag) -> Result<()> {
        tag.only(&[
            "id",
            "type",
            "function",
            "handler",
            "mode",
            "penetration",
            "name",
            "key",
            "no",
            "click",
            "over",
            "out",
            "dragin",
            "drag",
            "dragout",
        ])?;
        let id = tag.required_attr("id")?.into_owned();
        let kind = tag.required_attr("type")?.into_owned();
        let event = LAYER_EVENT_ATTRIBUTES
            .iter()
            .find(|(name, _)| *name == kind)
            .map(|(_, event)| *event)
            .with_context(|| {
                format!(
                    "{}: tag `lyevent`: `type=\"{kind}\"` is none of {}",
                    tag.origin(),
                    LAYER_EVENT_ATTRIBUTES
                        .iter()
                        .map(|(name, _)| format!("`{name}`"))
                        .collect::<Vec<_>>()
                        .join(", ")
                )
            })?;
        let handler = tag.required_attr("function")?.into_owned();
        let mode = tag.attr("mode").map(|mode| mode.into_owned()).unwrap_or_default();
        ensure!(
            mode.is_empty() || mode == "init",
            "{}: tag `lyevent`: `mode=\"{mode}\"` is not the `init` registration shape \
             (`btnstat`'s enable/disable form is not established)",
            tag.origin()
        );
        let penetration = tag
            .attr("penetration")
            .map(|value| value != "0")
            .unwrap_or(false);
        self.layer_events.insert(
            (event, id),
            LayerEvent {
                handler,
                penetration,
                attrs: tag.attrs.clone(),
            },
        );
        Ok(())
    }

    /// The native sound records.
    ///
    /// `splay` (handler RVA 0x173bd0) reads `loop`, `buffer`, `file`, `gain`,
    /// `pan` and `time`. `loop` is compared as text with `"0"` (0x4aa770
    /// against the 0x7d7f1c literal), so an absent key and every text other
    /// than `"0"` loop; `gain` is the per-mille amplitude
    /// `system/media/sound.lua:125-133` produces (0..1000, 1000 = unity) and
    /// `pan` the -1000..1000 position `sound_pan` (`...:99-122`, 0 = centre).
    /// Both are installed on the sound object through 0x53d080 / 0x53d210 only
    /// when the key is present, so an absent key keeps the loader default
    /// (unity / centre). `time` is `atoi` (0x6cbcef) and reaches the play call
    /// 0x6146c0 as its fade; `buffer` is `atoi` and reaches the loader
    /// 0x614230 as its third argument, defaulting to 0.
    ///
    /// `seplay` (0x175280, shared by `voice` through the 0x176e17 call) reads
    /// the same `loop`/`buffer`/`file`/`gain` and adds `id`/`skippable`; it
    /// has no `pan` and no `time` literal, so `time` is wrapper transport
    /// there (`system/media/sound.lua:91`).
    ///
    /// `sxfade` (0x174490) is the same file/loop/gain/pan/time record as
    /// `splay` with the previous voice still live
    /// (`system/media/bgm.lua:36-38` picks it over `splay` while `scr.bgm.file`
    /// is set), so it runs here with the cross-fade reading as the `time`
    /// fade-in the shared `PlayResource` already carries.
    fn play_audio(&mut self, host: &mut dyn HostServices, tag: &Tag) -> Result<()> {
        let (channel, vocabulary) = match tag.name.as_str() {
            "splay" => (BGM_CHANNEL, host_map::SPLAY_ATTRIBUTES),
            "sfadein" => (BGM_CHANNEL, host_map::SFADEIN_ATTRIBUTES),
            "sxfade" => (BGM_CHANNEL, host_map::SXFADE_ATTRIBUTES),
            "seplay" => (SFX_CHANNEL, host_map::SEPLAY_ATTRIBUTES),
            "sefadein" => (SFX_CHANNEL, host_map::SEFADEIN_ATTRIBUTES),
            _ => (VOICE_CHANNEL, host_map::SEPLAY_ATTRIBUTES),
        };
        tag.only(vocabulary)?;
        if channel != BGM_CHANNEL {
            // The shared mixer has no id-keyed SE registry; record the id the
            // channel carries so `wait{se=…}` can tell whether that play is
            // still the channel's pending or live voice.
            self.se_ids[channel as usize] = tag.attr("id").map(|id| id.into_owned());
        }
        let file = tag.required_attr("file")?.into_owned();
        let file = self.resolve_pack_path(tag, &file)?;
        let bytes = self.pack.open(&file).with_context(|| {
            format!(
                "{}: tag `{}`: the pack holds no `{file}`",
                tag.origin(),
                tag.name
            )
        })?;
        let looping = tag.attr("loop").map(|value| value != "0").unwrap_or(true);
        let gain = tag.int("gain")?.unwrap_or(1000);
        ensure!(
            (0..=1000).contains(&gain),
            "{}: tag `{}`: `gain` {gain} is outside the native per-mille range 0..=1000 \
             (`system/media/sound.lua:125-133` answers 0..1000 with 1000 = unity)",
            tag.origin(),
            tag.name
        );
        let pan = tag.int("pan")?.unwrap_or(0);
        ensure!(
            (-1000..=1000).contains(&pan),
            "{}: tag `{}`: `pan` {pan} is outside the native range -1000..=1000 \
             (`system/media/sound.lua:99-122` answers -1000..1000 with 0 centred)",
            tag.origin(),
            tag.name
        );
        let time = tag.int("time")?.unwrap_or(0);
        ensure!(
            time >= 0,
            "{}: tag `{}`: `time` {time} is negative; the handler feeds it to the \
             play call as a millisecond fade",
            tag.origin(),
            tag.name
        );
        if let Some(buffer) = tag.int("buffer")? {
            // The handler hands `buffer` to the loader (0x614230); the shared
            // decoder has no streaming-buffer parameter, so the field is
            // accepted and recorded rather than silently dropped.
            log::debug!(
                target: "crysirror_artemis",
                "{}: tag `{}`: `buffer` {buffer} has no shared decoder counterpart; \
                 the resource decodes whole",
                tag.origin(),
                tag.name
            );
        }
        // `seplay`'s two registry fields: the handler reads `id` (0x7de38c) and
        // `skippable` (0x7ded6c) into the SE object it plays. The shared mixer
        // has no id-keyed SE registry and no skip-time gate, so the values are
        // accepted and recorded; refusing them
        // would fail every framework SE, whose own writer sends `id`
        // (`system/ui/button.lua:202` → `se_active()`).
        for field in ["id", "skippable"] {
            if let Some(value) = tag.attr(field) {
                log::debug!(
                    target: "crysirror_artemis",
                    "{}: tag `{}`: `{field}` \"{value}\" has no shared counterpart; \
                     the SE plays on the shared channel without it",
                    tag.origin(),
                    tag.name
                );
            }
        }
        let mut parameters = AudioParameters {
            gain: sound_gain(gain),
            pan: sound_pan(pan),
            looping,
            fade_ms: time as f32,
            ..AudioParameters::default()
        };
        if channel == VOICE_CHANNEL {
            parameters.bus = crysirror_core::service::PcmBus::Voice;
        } else if channel == BGM_CHANNEL {
            parameters.bus = crysirror_core::service::PcmBus::Music;
        }
        let playing = host
            .audio_playing(self.client, channel)
            .with_context(|| format!("{}: tag `{}` channel {channel}", tag.origin(), tag.name))?;
        if playing {
            let replaced = host
                .audio_info(self.client, channel)
                .with_context(|| format!("{}: tag `{}` channel {channel}", tag.origin(), tag.name))?;
            log::debug!(
                target: "crysirror_artemis",
                "channel {channel} replaced; previous transport observed: {}",
                replaced.is_some()
            );
        }
        let ticket = host
            .begin_encoded_audio_resource(
                self.client,
                &file,
                EncodedAudio {
                    bytes: bytes.into(),
                    frame_limit: None,
                },
                false,
            )
            .with_context(|| format!("{}: tag `{}` resource `{file}`", tag.origin(), tag.name))?;
        self.pending_audio.push(PendingAudio {
            channel,
            ticket,
            stage: Stage::Resource,
            parameters,
            deferred_pan: None,
            deferred_gain: None,
            resource: None,
        });
        Ok(())
    }

    /// The native stereo positions: `span` (RVA 0x174f30) on the BGM handle the
    /// last `splay` stored at `[engine+0x3958]`, and `sepan` (0x1768a0) on the
    /// SE record its `id` resolves.
    ///
    /// `span`'s body reads `time` (0x7de434) first and then `pan` (0x7ded68)
    /// into 0x53d210, the same setter `splay` uses, with `time` as the fade. It
    /// fetches `pan` without a presence test, so an absent key would parse as
    /// `atoi("") = 0` and hard-pan left; the adapter requires the key instead
    /// of reproducing that default. `sepan` reads `id`, `time` and `pan` in the
    /// same order and applies the position to the record it looked up; the
    /// shared mixer has no id-keyed SE registry, so `id` is recorded and the
    /// position targets the one SFX channel. The
    /// shared `SetPan` is a no-op on a channel with no playing voice, so a pan
    /// that arrives while the play is still preparing waits on that entry and
    /// is submitted once the voice is live (the native order is play-then-pan
    /// as well).
    fn pan_audio(&mut self, host: &mut dyn HostServices, tag: &Tag) -> Result<()> {
        let (channel, vocabulary) = match tag.name.as_str() {
            "span" => (BGM_CHANNEL, host_map::SPAN_ATTRIBUTES),
            _ => (SFX_CHANNEL, host_map::SEPAN_ATTRIBUTES),
        };
        tag.only(vocabulary)?;
        let pan = tag.int("pan")?.with_context(|| {
            format!(
                "{}: tag `{}` requires `pan`: the handler reads it without a presence \
                 test, so an absent key would parse as 0 and hard-pan left",
                tag.origin(),
                tag.name
            )
        })?;
        ensure!(
            (-1000..=1000).contains(&pan),
            "{}: tag `{}`: `pan` {pan} is outside the native range -1000..=1000 \
             (`system/media/sound.lua:99-122` answers -1000..1000 with 0 centred)",
            tag.origin(),
            tag.name
        );
        let time = tag.int("time")?.unwrap_or(0);
        ensure!(
            time >= 0,
            "{}: tag `{}`: `time` {time} is negative; the handler feeds it to the pan \
             setter as a millisecond fade",
            tag.origin(),
            tag.name
        );
        if channel == SFX_CHANNEL
            && let Some(id) = tag.attr("id")
        {
            log::debug!(
                target: "crysirror_artemis",
                "{}: tag `sepan`: `id` \"{id}\" has no shared SE registry; the pan targets \
                 the shared SFX channel",
                tag.origin()
            );
        }
        let pan = sound_pan(pan);
        let fade_ms = time as f32;
        if let Some(pending) = self
            .pending_audio
            .iter_mut()
            .find(|pending| pending.channel == channel)
        {
            pending.deferred_pan = Some((pan, fade_ms));
            return Ok(());
        }
        let playing = host
            .audio_playing(self.client, channel)
            .with_context(|| format!("{}: tag `{}` channel {channel}", tag.origin(), tag.name))?;
        if !playing {
            log::debug!(
                target: "crysirror_artemis",
                "{}: tag `{}`: channel {channel} has no live voice, so there is no shared \
                 pan target; the native handle exists but is silent",
                tag.origin(),
                tag.name
            );
            return Ok(());
        }
        // Channel controls are immediate requests, not prepared playback: the
        // shared `submit` path applies them to the live voice (the prepared
        // path only admits Play-family requests and rejects this one by name).
        host.submit_audio(
            self.client,
            AudioRequest::SetPan {
                channel,
                pan,
                fade_ms,
            },
        )
        .with_context(|| format!("{}: tag `{}` channel {channel}", tag.origin(), tag.name))?;
        Ok(())
    }

    /// The native gain fades: `sfade` (RVA 0x174be0) on the BGM handle and
    /// `sefade` (0x176360) on the SE record.
    ///
    /// Both read `gain` and `time` and nothing else (`pan` and `loop` sit in
    /// the neighbouring `span` body, not in `sfade`). `gain` is the same
    /// per-mille value `splay` installs through 0x53d080 and `time` the
    /// millisecond ramp both handlers hand to their fade call, so the shared
    /// `AudioRequest::FadeGain` carries the pair unchanged. The retail writers
    /// are `bgm_fade` (`system/media/bgm.lua:76-86`) and the SE/voice fades
    /// (`system/media/se.lua:68`, `sound.lua:151`, `voice.lua:58`).
    ///
    /// A fade that arrives while the channel's play is still preparing waits on
    /// that entry and is submitted once the voice is live, after the play — the
    /// native handle it ramps is the one the play creates.
    fn fade_audio(&mut self, host: &mut dyn HostServices, tag: &Tag) -> Result<()> {
        let (channel, vocabulary) = match tag.name.as_str() {
            "sfade" => (BGM_CHANNEL, host_map::SFADE_ATTRIBUTES),
            _ => (SFX_CHANNEL, host_map::SEFADE_ATTRIBUTES),
        };
        tag.only(vocabulary)?;
        let gain = tag.int("gain")?.with_context(|| {
            format!(
                "{}: tag `{}` requires `gain`: the handler reads it as the fade \
                 target, so an absent key would parse as 0 and fade to silence",
                tag.origin(),
                tag.name
            )
        })?;
        ensure!(
            (0..=1000).contains(&gain),
            "{}: tag `{}`: `gain` {gain} is outside the native per-mille range 0..=1000 \
             (`system/media/sound.lua:125-133` answers 0..1000 with 1000 = unity)",
            tag.origin(),
            tag.name
        );
        let time = tag.int("time")?.unwrap_or(0);
        ensure!(
            time >= 0,
            "{}: tag `{}`: `time` {time} is negative; the handler feeds it to the fade \
             as milliseconds",
            tag.origin(),
            tag.name
        );
        if channel == SFX_CHANNEL
            && let Some(id) = tag.attr("id")
        {
            log::debug!(
                target: "crysirror_artemis",
                "{}: tag `sefade`: `id` \"{id}\" has no shared SE registry; the fade targets \
                 the shared SFX channel",
                tag.origin()
            );
        }
        let gain = sound_gain(gain);
        self.ramp_gain(host, tag, channel, gain, time as f32)
    }

    /// Submits one channel amplitude ramp, or parks it on a play still
    /// preparing.
    ///
    /// The native handle a fade ramps is the one the play creates, so a ramp
    /// that arrives while the channel's play is at [`Stage::Resource`] or
    /// [`Stage::Voice`] waits on that entry and is submitted once the voice is
    /// live, after the play. The shared `FadeGain` is a no-op on a channel with
    /// no voice, and so is the native setter on a silent handle: the adapter
    /// logs the silence instead of inventing a target.
    fn ramp_gain(
        &mut self,
        host: &mut dyn HostServices,
        tag: &Tag,
        channel: u32,
        gain: f32,
        fade_ms: f32,
    ) -> Result<()> {
        if let Some(pending) = self.pending_audio.iter_mut().find(|pending| {
            pending.channel == channel && matches!(pending.stage, Stage::Resource | Stage::Voice)
        }) {
            pending.deferred_gain = Some((gain, fade_ms));
            return Ok(());
        }
        let playing = host
            .audio_playing(self.client, channel)
            .with_context(|| format!("{}: tag `{}` channel {channel}", tag.origin(), tag.name))?;
        if !playing {
            log::debug!(
                target: "crysirror_artemis",
                "{}: tag `{}`: channel {channel} has no live voice, so there is no shared \
                 amplitude to ramp",
                tag.origin(),
                tag.name
            );
            return Ok(());
        }
        // Immediate control, the same reason as `span` above.
        host.submit_audio(
            self.client,
            AudioRequest::FadeGain {
                channel,
                gain,
                fade_ms,
                stop_after: false,
            },
        )
        .with_context(|| format!("{}: tag `{}` channel {channel}", tag.origin(), tag.name))?;
        Ok(())
    }

    /// The native fade-in pair: `sfadein` (body RVA 0x174490) and `sefadein`.
    ///
    /// Both names carry two forms. With `file` the tag is the play record
    /// itself — `sfadein` is `splay`'s six fields and `sefadein` is `seplay`'s —
    /// so `time` reaches the play as its millisecond fade
    /// ([`AudioParameters::fade_ms`]) and the body is [`Machine::play_audio`].
    /// Without `file` there is no source to start: the tag names the live
    /// handle, and the record is `sfade`/`sefade`'s (`gain`, `time`, and the SE
    /// `id`), except that an absent `gain` keeps the loader default of unity
    /// instead of fading to silence. The play-only keys (`loop`, `buffer`,
    /// `pan`, `skippable`) fail by name in that form rather than passing
    /// unread, because no play reads them.
    fn fade_in_audio(&mut self, host: &mut dyn HostServices, tag: &Tag) -> Result<()> {
        let bgm = tag.name == "sfadein";
        if tag.attr("file").is_some() {
            return self.play_audio(host, tag);
        }
        let (channel, vocabulary) = if bgm {
            (BGM_CHANNEL, host_map::SFADE_ATTRIBUTES)
        } else {
            (SFX_CHANNEL, host_map::SEFADE_ATTRIBUTES)
        };
        tag.only(vocabulary)?;
        let gain = tag.int("gain")?.unwrap_or(1000);
        ensure!(
            (0..=1000).contains(&gain),
            "{}: tag `{}`: `gain` {gain} is outside the native per-mille range 0..=1000 \
             (`system/media/sound.lua:125-133` answers 0..1000 with 1000 = unity)",
            tag.origin(),
            tag.name
        );
        let time = tag.int("time")?.unwrap_or(0);
        ensure!(
            time >= 0,
            "{}: tag `{}`: `time` {time} is negative; the handler feeds it to the fade \
             as milliseconds",
            tag.origin(),
            tag.name
        );
        if !bgm
            && let Some(id) = tag.attr("id")
        {
            log::debug!(
                target: "crysirror_artemis",
                "{}: tag `{}`: `id` \"{id}\" has no shared SE registry; the fade targets \
                 the shared SFX channel",
                tag.origin(),
                tag.name
            );
        }
        self.ramp_gain(host, tag, channel, sound_gain(gain), time as f32)
    }

    /// The native fade-out pair: `sfadeout` and `sefadeout`.
    ///
    /// No body is isolated for either name, so the record is the stop family's
    /// ([`host_map::SSTOP_ATTRIBUTES`]/[`host_map::SESTOP_ATTRIBUTES`]): `time`
    /// is the millisecond ramp, and the SE form's `id` is the registry key the
    /// shared mixer cannot address. The shared `AudioRequest::Stop { fade_ms }`
    /// already means "ramp down over `fade_ms`, then retire the voice", which is
    /// the fade-out itself, so the pair submits that request through
    /// [`Machine::stop_audio`] instead of a second gain path.
    fn fade_out_audio(&mut self, host: &mut dyn HostServices, tag: &Tag) -> Result<()> {
        let vocabulary = match tag.name.as_str() {
            "sfadeout" => host_map::SFADEOUT_ATTRIBUTES,
            _ => host_map::SEFADEOUT_ATTRIBUTES,
        };
        tag.only(vocabulary)?;
        self.stop_audio(host, tag)
    }

    /// The native stop records: `sstop` (handler RVA 0x174320), `sestop`
    /// (0x175fb0) and `/voice` (0x176ec0).
    ///
    /// `sstop` reads `time` (0x7de434) through the same presence test `splay`
    /// uses (0x17437b), parses it with `atoi` (0x1743c1 → 0x6cbcef) and hands
    /// it to 0x53cbb0 with the BGM handle at `[engine+0x3958]`; it is a
    /// millisecond fade, the pair `splay` stores as `parameters.fade_ms`.
    /// `bgm_stop` is the retail writer (`system/media/bgm.lua:55-67`):
    /// `e:tag{"sstop", time=(time)}`, and the deferred
    /// `e:enqueueTag{"sstop", time="0"}` once the wait passes.
    ///
    /// `sestop` resolves `id` (0x7de38c) in two SE registries
    /// (`[engine+0x3968]` via 0x52bd10, then `[[engine+0x74]+0x3c]` via
    /// 0x57e250) and then reads `time` (0x7de434) as the fade. The shared
    /// mixer has no id-keyed SE registry, so the id is recorded, not mapped,
    /// and the stop targets the one SFX channel.
    ///
    /// `/voice` reads no attribute at all: its body (0x176ec0-0x176f89) copies
    /// the tag into the voice queue and returns.
    fn stop_audio(&mut self, host: &mut dyn HostServices, tag: &Tag) -> Result<()> {
        let channel = match tag.name.as_str() {
            "sstop" | "sfadeout" => BGM_CHANNEL,
            "sestop" | "sefadeout" => SFX_CHANNEL,
            _ => VOICE_CHANNEL,
        };
        // `only` has already refused every name outside the vocabulary, so a
        // present `time` is one the handler reads.
        let fade_ms = tag.int("time")?.unwrap_or(0);
        ensure!(
            fade_ms >= 0,
            "{}: tag `{}`: `time` {fade_ms} is negative; the handler feeds it to the \
             stop call (0x53cbb0) as a millisecond fade",
            tag.origin(),
            tag.name
        );
        if let Some(id) = tag.attr("id") {
            log::debug!(
                target: "crysirror_artemis",
                "{}: tag `{}`: `id` \"{id}\" has no shared SE registry; the stop targets \
                 the shared SFX channel instead",
                tag.origin(),
                tag.name
            );
        }
        if channel != BGM_CHANNEL {
            let slot = channel as usize;
            match tag.attr("id") {
                Some(id) => {
                    if self.se_ids[slot].as_deref() == Some(id.as_ref()) {
                        self.se_ids[slot] = None;
                    }
                }
                None => self.se_ids[slot] = None,
            }
        }
        let playing = host
            .audio_playing(self.client, channel)
            .with_context(|| format!("{}: tag `{}` channel {channel}", tag.origin(), tag.name))?;
        if !playing {
            return Ok(());
        }
        // Immediate control, the same reason as `span`.
        host.submit_audio(
            self.client,
            AudioRequest::Stop {
                channel,
                fade_ms: fade_ms as f32,
            },
        )
        .with_context(|| format!("{}: tag `{}` channel {channel}", tag.origin(), tag.name))?;
        Ok(())
    }

    /// The native `var` tag: writes one variable of the engine's own table.
    ///
    /// The handler at RVA 0x178380 reads `name`, `data` and `system`
    /// (`data`/`name`/`system` literals at 0x1784be/0x178514/0x178599; the
    /// `writelocal` and `var_exist` branches are not established). A `data`
    /// attribute stores its value; a `system` attribute stores the answer of
    /// one query listed in [`host_map::SYSTEM_QUERIES`], whose comparison and
    /// value come from the handler body. Any other query fails visibly with its
    /// key and the handler RVA instead of inventing a value. `unixtime` is the
    /// one query the host answers asynchronously: the sample starts here and
    /// [`Machine::poll_pending_variable`] writes it before the stream moves.
    fn set_variable(&mut self, host: &mut dyn HostServices, tag: &Tag) -> Result<()> {
        tag.only(&["name", "data", "system", "id"])?;
        let name = tag.required_attr("name")?.to_string();
        if let Some(data) = tag.attr_bytes("data") {
            self.bindings.set_variable(&name, data);
            return Ok(());
        }
        let Some(query) = tag.attr("system") else {
            bail!(
                "{}: tag `var`: one of `data` or `system` is required (handler {:#x})",
                tag.origin(),
                host_map::VAR_HANDLER
            )
        };
        let Some(entry) = host_map::system_query(&query) else {
            bail!(
                "{}: tag `var`: `system=\"{query}\"` is Open: only `os`, `screen_width`, \
                 `screen_height`, `fullscreen` and `unixtime` are established system queries \
                 (handler {:#x})",
                tag.origin(),
                host_map::VAR_HANDLER
            )
        };
        let value = match entry.value {
            host_map::SystemValue::UnixSeconds => {
                // The native branch (0x17a88f) reads the CRT clock and writes
                // the decimal seconds in the same call. The shared clock is a
                // host worker dependency, so the answer is pending: the tag
                // starts the sample and the stream is held until it lands.
                ensure!(
                    self.pending_variable.is_none(),
                    "{}: tag `var`: an earlier `system=\"unixtime\"` sample is still \
                     pending; the native handler reads the clock synchronously (0x21d160) \
                     and cannot overlap two answers",
                    tag.origin()
                );
                let clock = host.begin_civil_time(self.client).with_context(|| {
                    format!(
                        "{}: tag `var`: `system=\"unixtime\"` needs the host civil clock \
                         (handler {:#x})",
                        tag.origin(),
                        host_map::VAR_HANDLER
                    )
                })?;
                self.pending_variable = Some(PendingVariable {
                    name,
                    origin: tag.origin(),
                    query: clock,
                });
                return Ok(());
            }
            host_map::SystemValue::Text(text) => text.to_string(),
            host_map::SystemValue::Integer => match query.as_ref() {
                "screen_width" => self.boot.canvas[0].to_string(),
                "screen_height" => self.boot.canvas[1].to_string(),
                other => bail!(
                    "{}: tag `var`: `system=\"{other}\"` is recorded as an integer query but \
                     has no dispatcher (handler {:#x})",
                    tag.origin(),
                    host_map::VAR_HANDLER
                ),
            },
            host_map::SystemValue::Flag => match query.as_ref() {
                // The native branch reads the window's fullscreen flag (vtable
                // slot +0x54, `mov al, [ecx+0x5c]`). The host owns the window,
                // so its observation is the value; an unpublished observation
                // is a named failure, never an assumed windowed mode.
                "fullscreen" => match host.window_fullscreen(self.client).with_context(|| {
                    format!("{}: tag `var`: `system=\"fullscreen\"`", tag.origin())
                })? {
                    Some(true) => "1".to_string(),
                    Some(false) => "0".to_string(),
                    None => bail!(
                        "{}: tag `var`: `system=\"fullscreen\"` is Open: the host publishes no \
                         fullscreen observation (handler {:#x})",
                        tag.origin(),
                        host_map::VAR_HANDLER
                    ),
                },
                other => bail!(
                    "{}: tag `var`: `system=\"{other}\"` is recorded as a flag query but has \
                     no dispatcher (handler {:#x})",
                    tag.origin(),
                    host_map::VAR_HANDLER
                ),
            },
        };
        self.bindings.set_variable(&name, &value);
        Ok(())
    }

    /// The native `chgmsg` / `/chgmsg` pair (handlers RVA 0x162590 / 0x162ba0).
    ///
    /// `chgmsg` selects the engine's current message container: it pushes the
    /// previous id on the container stack unless `stack="0"`, then publishes
    /// the new id as `s.current_message_layer`. `/chgmsg` pops the stack and
    /// republishes the restored id; an empty stack is the native logged error,
    /// which leaves the selection unchanged and continues.
    ///
    /// The container record itself (position, size, face, text area) is not
    /// created here: the original copies its default record and the text tags
    /// inside the container write the layout, and those tags stay Open. The
    /// `layered` attribute stores the container's draw mode (-1/0/+1); the
    /// draw path that consumes it is part of the same Open layout contract.
    /// The `id`-less minting is not established and fails by name.
    fn select_message_layer(&mut self, tag: &Tag) -> Result<()> {
        if tag.name == "/chgmsg" {
            tag.only(&[])?;
            let Some(previous) = self.message_layers.pop() else {
                // The native handler logs the mismatched-tag message
                // (file 0x3de870) and returns without touching the selection.
                return Ok(());
            };
            self.message_layer = if previous.is_empty() {
                None
            } else {
                Some(previous.clone())
            };
            self.bindings
                .set_variable(host_map::MESSAGE_LAYER_VARIABLE, &previous);
            return Ok(());
        }
        tag.only(host_map::CHGMSG_ATTRIBUTES)?;
        let Some(id) = tag.attr("id") else {
            bail!(
                "{}: tag `chgmsg`: `id` is absent; the native handler mints an integer \
                 through the engine generator 0x57ed00 and copies the default container, \
                 which is not established (handler {:#x})",
                tag.origin(),
                host_map::CHGMSG_HANDLER
            )
        };
        if tag.attr("stack").as_deref() != Some("0") {
            self.message_layers
                .push(self.message_layer.clone().unwrap_or_default());
        }
        self.message_layer = Some(id.to_string());
        // Opening a container starts a fresh message: the framework prints
        // every line into the same container (`system/adv/message.lua`
        // `message_control` opens it, prints, and closes with `/chgmsg`), and
        // the native message layer draws the block's own text. Without this
        // clear the TextRun accumulates every previous line and only the
        // first line can ever match the translation table (2026-12-09 device
        // run: `#971` hit once, later runs were line1+line2+…).
        let key = self.node_key(&id);
        if let Some(layer) = self.layers.get_mut(&key) {
            layer.text = MessageText::default();
        }
        // The native helper `0x5dca30` adjusts the selected container
        // record's draw mode: `layered="0"` stores -1, any other value +1,
        // and an absent attribute leaves the record's mode at its default 0.
        if let Some(layered) = tag.attr("layered") {
            let mode = if layered == "0" { -1 } else { 1 };
            self.message_layer_modes.insert(id.to_string(), mode);
        }
        self.bindings
            .set_variable(host_map::MESSAGE_LAYER_VARIABLE, id.as_bytes());
        Ok(())
    }

    /// Records one `glyph` call on the current message container (handler RVA
    /// 0x164000).
    ///
    /// The native body reads seven literals and writes one record in the map
    /// at `[engine+0x35dc]` keyed by the container selection
    /// `[engine+0x3450]`: `layer` copies the name into the record and sets
    /// its enabled byte, while `left`/`top`/`rplayer`/`rpleft`/`rptop`/
    /// `homing` write the record's fields. A call without `layer` is the
    /// framework's `glyph_del` and only clears that byte
    /// (`system/extend/adv_mw.lua:199-201`). No draw path lives in the
    /// handler; the per-frame pointer placement that reads the record stays
    /// Open.
    fn record_glyph(&mut self, tag: &Tag) -> Result<()> {
        tag.only(&["layer", "left", "top", "rplayer", "rpleft", "rptop", "homing"])?;
        let key = self.message_layer.clone().unwrap_or_default();
        let record = self.glyphs.entry(key).or_default();
        record.enabled = tag.attr("layer").is_some();
        if let Some(layer) = tag.attr("layer") {
            record.layer = layer.to_string();
        }
        if let Some(left) = tag.attr("left") {
            record.left = Some(atoi(&left));
        }
        if let Some(top) = tag.attr("top") {
            record.top = Some(atoi(&top));
        }
        if let Some(rplayer) = tag.attr("rplayer") {
            record.rplayer = Some(rplayer.to_string());
        }
        if let Some(rpleft) = tag.attr("rpleft") {
            record.rpleft = Some(atoi(&rpleft));
        }
        if let Some(rptop) = tag.attr("rptop") {
            record.rptop = Some(atoi(&rptop));
        }
        if let Some(homing) = tag.attr("homing") {
            // 0x164952 compares the string against the literal `"0"`.
            record.homing = homing != "0";
        }
        Ok(())
    }

    /// The native `anime` handler (RVA 0x16f560).
    ///
    /// The mode word decides the branch: `init` (0x3dd118), `add` (0x3d6d98)
    /// or `end` (0x3dd804). `init` and `add` run the shared file block first,
    /// whose `file` lookup is the only existence test in the body — a null
    /// result logs `0x3dd624` and returns without touching a record — and
    /// which reads `mask`. The `end` branch never opens a file.
    ///
    /// The two logged misses are native no-ops, not failures: an `add`/`end`
    /// naming a timeline the map does not hold logs `0x3dd808`, and an
    /// unrecognised `mode` logs `0x3dd834`. Both leave the map untouched and
    /// are mirrored here as `log::warn!`, because the engine's own log is the
    /// only place the original reports them.
    fn record_animation(&mut self, tag: &Tag) -> Result<()> {
        tag.only(host_map::ANIME_ATTRIBUTES)?;
        let mode = tag.attr("mode").unwrap_or_default().into_owned();
        let id = tag.attr("id").unwrap_or_default().into_owned();
        match mode.as_str() {
            "init" | "add" => {
                let Some(raw_file) = tag.attr("file").map(|file| file.into_owned()) else {
                    log::warn!(
                        "{}: tag `anime`: `mode=\"{mode}\"` without `file`; the native body \
                         logs 0x3dd624 (file not found or unsupported) and creates no timeline",
                        tag.origin()
                    );
                    return Ok(());
                };
                let file = self.resolve_pack_path(tag, &raw_file)?;
                let mask = match tag.attr("mask") {
                    Some(raw_mask) => Some(self.resolve_pack_path(tag, &raw_mask)?),
                    None => None,
                };
                let clip = match tag.attr("clip") {
                    Some(raw_clip) => Some(Self::parse_animation_clip(tag, &raw_clip)?),
                    None => None,
                };
                if mode == "init" {
                    // The init frame sits at 0 ms: the body reads `time` only
                    // after the `add`/`end` lookup (0x17030b), never here.
                    let loop_count = tag.int("loop")?.unwrap_or(0);
                    ensure!(
                        loop_count >= -1,
                        "{}: tag `anime`: `loop={loop_count}` is below -1",
                        tag.origin()
                    );
                    let existing_handle = self
                        .animations
                        .get(&id)
                        .and_then(|existing| existing.visual_handle);
                    let z = self.layer_z(&id);
                    self.animations.insert(
                        id,
                        Animation {
                            file: file.clone(),
                            loop_count,
                            frames: vec![AnimationFrame {
                                file,
                                time_ms: 0,
                                mask,
                                clip,
                            }],
                            finish_ms: None,
                            start_ms: self.now,
                            z,
                            visual_handle: existing_handle,
                            last_frame_index: None,
                        },
                    );
                    return Ok(());
                }
                let frame = AnimationFrame {
                    file,
                    time_ms: self.animation_time(tag)?,
                    mask,
                    clip,
                };
                match self.animations.get_mut(&id) {
                    Some(record) => record.frames.push(frame),
                    None => log::warn!(
                        "{}: tag `anime`: `mode=\"add\"` names no timeline `{id}`; the native \
                         body logs 0x3dd808 and appends nothing",
                        tag.origin()
                    ),
                }
            }
            "end" => {
                let time_ms = self.animation_time(tag)?;
                match self.animations.get_mut(&id) {
                    Some(record) => record.finish_ms = Some(time_ms),
                    None => log::warn!(
                        "{}: tag `anime`: `mode=\"end\"` names no timeline `{id}`; the native \
                         body logs 0x3dd808 and closes nothing",
                        tag.origin()
                    ),
                }
            }
            _ => log::warn!(
                "{}: tag `anime`: `mode=\"{mode}\"` is none of \"init\"/\"add\"/\"end\"; the \
                 native body logs 0x3dd834 and returns",
                tag.origin()
            ),
        }
        Ok(())
    }

    fn parse_animation_clip(tag: &Tag, raw: &str) -> Result<[i32; 4]> {
        let mut parts = Vec::with_capacity(4);
        for segment in raw.split(',') {
            let parsed = segment.trim().parse::<i32>().with_context(|| {
                format!(
                    "{}: tag `anime`: invalid `clip=\"{raw}\"` component `{segment}`",
                    tag.origin()
                )
            })?;
            parts.push(parsed);
        }
        ensure!(
            parts.len() == 4,
            "{}: tag `anime`: `clip=\"{raw}\"` must have 4 comma-separated integers",
            tag.origin()
        );
        ensure!(
            parts[0] >= 0 && parts[1] >= 0 && parts[2] > 0 && parts[3] > 0,
            "{}: tag `anime`: `clip=\"{raw}\"` must have non-negative origin and positive extent",
            tag.origin()
        );
        Ok([parts[0], parts[1], parts[2], parts[3]])
    }

    /// One `anime` frame time: `time` through `atoi` (0x6cbcef), absent is the
    /// empty string. The native stores an unsigned millisecond count.
    fn animation_time(&self, tag: &Tag) -> Result<u64> {
        let time = tag.int("time")?.unwrap_or(0);
        ensure!(
            time >= 0,
            "{}: tag `anime`: `time` {time} is negative; the native reader parses an unsigned \
             millisecond count",
            tag.origin()
        );
        Ok(time as u64)
    }

    /// Samples all live `anime` timelines at `self.now` and submits `PutVisual`
    /// whenever a timeline switches frame or finishes decoding a clipped/masked sheet.
    fn advance_animations(&mut self, host: &mut dyn HostServices) -> Result<()> {
        if self.animations.is_empty() {
            return Ok(());
        }
        let now = self.now;
        let samples: Vec<(String, usize, AnimationFrame, Option<u32>, i32, Option<usize>)> = self
            .animations
            .iter()
            .filter_map(|(id, anim)| {
                let idx = sample_animation_frame(anim, now)?;
                let frame = anim.frames.get(idx)?.clone();
                Some((
                    id.clone(),
                    idx,
                    frame,
                    anim.visual_handle,
                    anim.z,
                    anim.last_frame_index,
                ))
            })
            .collect();

        for (id, frame_idx, frame, existing_handle, anim_z, last_frame_idx) in samples {
            if self.layer_hidden(&id) {
                if last_frame_idx.is_some() {
                    let node_key = self.node_key(&id);
                    let handle = self
                        .layers
                        .get(&node_key)
                        .map(|layer| layer.handle)
                        .or(existing_handle);
                    if let Some(handle) = handle {
                        host.submit(self.client, &[Command::RemoveVisual { id: handle }])
                            .with_context(|| format!("anime `{id}` hide removal"))?;
                    }
                    if let Some(anim) = self.animations.get_mut(&id) {
                        anim.last_frame_index = None;
                    }
                }
                continue;
            }
            let Some(resolved_file) = self.open_layer_image(&frame.file)? else {
                if self.image_misses.insert(frame.file.clone()) {
                    log::warn!(
                        target: "crysirror_artemis",
                        "anime `{id}` frame {frame_idx}: pack holds no `{}`",
                        frame.file
                    );
                }
                continue;
            };

            let node_key = self.node_key(&id);
            let (left, top) = self.layer_origin(&id);
            let alpha = self.layer_effective_alpha(&id);
            let (handle, z, left, top, alpha) =
                if let Some(layer) = self.layers.get(&node_key) {
                    (layer.handle, layer.z, left, top, alpha)
                } else {
                    let handle = match existing_handle {
                        Some(h) => h,
                        None => {
                            let h = self.next_layer_handle;
                            self.next_layer_handle = self.next_layer_handle.wrapping_add(1);
                            if let Some(anim) = self.animations.get_mut(&id) {
                                anim.visual_handle = Some(h);
                            }
                            h
                        }
                    };
                    (handle, anim_z, left, top, alpha)
                };

            let resolved_mask = match &frame.mask {
                Some(mask) => match self.open_layer_image(mask)? {
                    Some(entry) => Some(entry),
                    None => {
                        if self.image_misses.insert(mask.clone()) {
                            log::warn!(
                                target: "crysirror_artemis",
                                "anime `{id}` frame {frame_idx}: pack holds no mask `{mask}`"
                            );
                        }
                        None
                    }
                },
                None => None,
            };

            if frame.clip.is_none() && resolved_mask.is_none() {
                if last_frame_idx == Some(frame_idx) {
                    continue;
                }
                let [width, height] = host
                    .image_metadata(self.client)
                    .and_then(|metadata| metadata.size(&resolved_file))
                    .with_context(|| format!("anime `{id}` image `{resolved_file}`"))?;
                let asset = VfsPath::new(Mount::Asset, &resolved_file)
                    .with_context(|| format!("anime `{id}` image `{resolved_file}`"))?;
                let node = VisualNode {
                    z,
                    visual: Visual::Sprite(Sprite {
                        asset,
                        bounds: Rect {
                            x: left,
                            y: top,
                            width,
                            height,
                        },
                        tint: Color([255, 255, 255, alpha]),
                    }),
                };
                host.submit(self.client, &[Command::PutVisual { id: handle, node }])
                    .with_context(|| format!("anime `{id}` frame {frame_idx} submission"))?;
                if let Some(anim) = self.animations.get_mut(&id) {
                    anim.last_frame_index = Some(frame_idx);
                }
                continue;
            }

            let cache_key = (resolved_file.clone(), frame.clip, resolved_mask.clone());
            if !self.animation_cache.contains_key(&cache_key) {
                let file_bytes = self
                    .pack
                    .open(&resolved_file)
                    .with_context(|| format!("anime `{id}`: open `{resolved_file}`"))?;
                let meta = host
                    .image_metadata(self.client)
                    .with_context(|| format!("anime `{id}`: image metadata"))?;
                match meta.begin_encoded(&resolved_file, Arc::from(file_bytes)) {
                    Ok(file_job) => {
                        let mask_job = if let Some(ref mask_entry) = resolved_mask {
                            let mask_bytes = self
                                .pack
                                .open(mask_entry)
                                .with_context(|| format!("anime `{id}`: open mask `{mask_entry}`"))?;
                            Some(
                                meta.begin_encoded(mask_entry, Arc::from(mask_bytes))
                                    .with_context(|| {
                                        format!("anime `{id}`: decode mask `{mask_entry}`")
                                    })?,
                            )
                        } else {
                            None
                        };
                        self.animation_cache.insert(
                            cache_key.clone(),
                            AnimationPrep::Decoding {
                                file_entry: resolved_file.clone(),
                                clip: frame.clip,
                                mask_entry: resolved_mask.clone(),
                                file_job: Some(file_job),
                                file_img: None,
                                mask_job,
                                mask_img: None,
                            },
                        );
                    }
                    Err(CoreError::Unsupported(_)) if resolved_mask.is_none() => {
                        if let Some([_, _, cw, ch]) = frame.clip {
                            let asset = VfsPath::new(Mount::Asset, &resolved_file)?;
                            self.animation_cache.insert(
                                cache_key.clone(),
                                AnimationPrep::Ready {
                                    asset,
                                    size: [cw as u32, ch as u32],
                                },
                            );
                        } else {
                            continue;
                        }
                    }
                    Err(error) => {
                        return Err(anyhow::Error::from(error))
                            .with_context(|| format!("anime `{id}`: decode `{resolved_file}`"));
                    }
                }
            }

            let prep = self.animation_cache.remove(&cache_key);
            let next_prep = match prep {
                Some(AnimationPrep::Decoding {
                    file_entry,
                    clip,
                    mask_entry,
                    mut file_job,
                    mut file_img,
                    mut mask_job,
                    mut mask_img,
                }) => {
                    if file_img.is_none() {
                        file_img = poll_image_job(&mut file_job, &format!("anime `{file_entry}`"))?;
                    }
                    if mask_entry.is_some() && mask_img.is_none() {
                        let label = mask_entry.as_deref().unwrap_or("mask");
                        mask_img = poll_image_job(&mut mask_job, &format!("anime mask `{label}`"))?;
                    }
                    let mask_ready = mask_entry.is_none() || mask_img.is_some();
                    if let Some(ref src) = file_img
                        && mask_ready
                    {
                        let mask_rgba = mask_img.as_ref().map(|m| (m.size(), m.rgba()));
                        let mask_ref = mask_rgba
                            .as_ref()
                            .map(|(size, rgba)| (*size, rgba.as_ref()));
                        let src_rgba = src.rgba();
                        let ([dw, dh], pixels) =
                            materialize_animation_pixels(src.size(), &src_rgba, clip, mask_ref)?;
                        let asset = self.publish_rgba_surface(host, dw, dh, pixels)?;
                        AnimationPrep::Ready {
                            asset,
                            size: [dw, dh],
                        }
                    } else {
                        AnimationPrep::Decoding {
                            file_entry,
                            clip,
                            mask_entry,
                            file_job,
                            file_img,
                            mask_job,
                            mask_img,
                        }
                    }
                }
                Some(ready) => ready,
                None => continue,
            };

            let publish = match &next_prep {
                AnimationPrep::Ready { asset, size } => Some((asset.clone(), *size)),
                AnimationPrep::Decoding { .. } => None,
            };
            self.animation_cache.insert(cache_key, next_prep);

            if let Some((asset, [width, height])) = publish
                && last_frame_idx != Some(frame_idx)
            {
                let node = VisualNode {
                    z,
                    visual: Visual::Sprite(Sprite {
                        asset,
                        bounds: Rect {
                            x: left,
                            y: top,
                            width,
                            height,
                        },
                        tint: Color([255, 255, 255, alpha]),
                    }),
                };
                host.submit(self.client, &[Command::PutVisual { id: handle, node }])
                    .with_context(|| format!("anime `{id}` frame {frame_idx} submission"))?;
                if let Some(anim) = self.animations.get_mut(&id) {
                    anim.last_frame_index = Some(frame_idx);
                }
            }
        }
        Ok(())
    }

    /// The native `animedel` handler.
    ///
    /// `animedel` is registered on `0x567e80`, the body `lydel` uses: it hands
    /// the id string to the layer-tree walker and erases the named node. The
    /// timeline is reached through the same id, so the erase drops it with the
    /// node; that the native node owns the record is this adapter's model of
    /// the shared body, not a separately observed field.
    fn delete_animation(&mut self, host: &mut dyn HostServices, tag: &Tag) -> Result<()> {
        if let Some(id) = tag.attr("id").map(|id| id.into_owned())
            && let Some(removed) = self.animations.remove(&id)
        {
            let node_key = self.node_key(&id);
            if !self.layers.contains_key(&node_key)
                && let Some(handle) = removed.visual_handle
            {
                host.submit(self.client, &[Command::RemoveVisual { id: handle }])
                    .with_context(|| format!("{}: tag `animedel` scene removal", tag.origin()))?;
            }
        }
        self.remove_layer(host, tag)
    }

    /// The native `scetween` handler (RVA 0x15e2c0).
    ///
    /// `mode="init"` clears the transition list selected by `type`; `mode="add"`
    /// parses one track and appends it to the same list. The lists are the
    /// per-container maps at `[engine+0x3550]`..`[engine+0x3568]`, keyed by the
    /// current container id `[engine+0x3450]`, and the renderer backlog vectors
    /// at `[[engine+0x6c]+0x2bc]`..`+0x2e0`. Any other `mode` or `type` is the
    /// native epilogue at 0x16053d, i.e. a no-op. The draw path that plays the
    /// stored tracks is not established; only the parsed spec is state here.
    fn update_scene_tween(&mut self, tag: &Tag) -> Result<()> {
        tag.only(host_map::SCETWEEN_ATTRIBUTES)?;
        match tag.attr("mode").as_deref().unwrap_or_default() {
            "init" => self.init_scene_tween(tag),
            "add" => self.add_scene_tween(tag),
            _ => Ok(()),
        }
    }

    /// The transition record of the container selected by `[engine+0x3450]`,
    /// created on first use exactly like the native map `operator[]`.
    fn current_transitions(&mut self) -> &mut MessageTransitions {
        let container = self.message_layer.clone().unwrap_or_default();
        self.message_transitions.entry(container).or_default()
    }

    fn init_scene_tween(&mut self, tag: &Tag) -> Result<()> {
        let Some(kind) = tag.attr("type") else {
            return Ok(());
        };
        match TransitionList::from_type(&kind) {
            Some(TransitionList::Enter) => self.current_transitions().enter.clear(),
            Some(TransitionList::Exit) => self.current_transitions().exit.clear(),
            Some(TransitionList::Show) => self.current_transitions().show.clear(),
            Some(TransitionList::Hide) => self.current_transitions().hide.clear(),
            Some(TransitionList::DownIn) => self.backlog_transitions.down_in.clear(),
            Some(TransitionList::DownOut) => self.backlog_transitions.down_out.clear(),
            Some(TransitionList::UpIn) => self.backlog_transitions.up_in.clear(),
            Some(TransitionList::UpOut) => self.backlog_transitions.up_out.clear(),
            None => {}
        }
        Ok(())
    }

    fn add_scene_tween(&mut self, tag: &Tag) -> Result<()> {
        let Some(kind) = tag.attr("type") else {
            return Ok(());
        };
        let Some(list) = TransitionList::from_type(&kind) else {
            // The handler matches `type` again before appending; a value
            // outside the eight names falls to the epilogue at 0x16053d.
            return Ok(());
        };
        let (param, entire) =
            scene_tween_param(tag.attr("param").as_deref().unwrap_or_default());
        // Every native `ease` compare falls through to the same default when
        // none matches, and that slot is only ever written on a match: the
        // track would carry an uninitialized ordinal. Refuse the branch.
        let Some(ease) = host_map::SCETWEEN_EASES
            .iter()
            .copied()
            .find(|name| tag.attr("ease").as_deref() == Some(*name))
        else {
            bail!(
                "{}: tag `scetween`: `ease` is absent or not one of the 31 native names; an \
                 unmatched value leaves the handler's stored ordinal uninitialized \
                 (comparisons 0x15f030..0x15fd74, handler {:#x})",
                tag.origin(),
                host_map::SCETWEEN_HANDLER
            )
        };
        let mut diff = atof(tag.attr("diff").as_deref().unwrap_or_default());
        diff = match param {
            SceneTweenParam::Alpha => diff / 255.0,
            SceneTweenParam::XScale | SceneTweenParam::YScale => diff / 100.0,
            SceneTweenParam::Left | SceneTweenParam::Top | SceneTweenParam::Rotate | SceneTweenParam::Unknown => diff,
        };
        let tween = SceneTween {
            param,
            entire,
            ease,
            diff,
            time: atoi(
                tag.attr("time")
                    .or_else(|| tag.attr("msec"))
                    .as_deref()
                    .unwrap_or_default(),
            ),
            delay: atoi(tag.attr("delay").as_deref().unwrap_or_default()),
            random_delay: tag
                .attr("randomdelay")
                .is_some_and(|value| value.as_ref() != "0"),
        };
        match list {
            TransitionList::Enter => self.current_transitions().enter.push(tween),
            TransitionList::Exit => self.current_transitions().exit.push(tween),
            TransitionList::Show => self.current_transitions().show.push(tween),
            TransitionList::Hide => self.current_transitions().hide.push(tween),
            TransitionList::DownIn => self.backlog_transitions.down_in.push(tween),
            TransitionList::DownOut => self.backlog_transitions.down_out.push(tween),
            TransitionList::UpIn => self.backlog_transitions.up_in.push(tween),
            TransitionList::UpOut => self.backlog_transitions.up_out.push(tween),
        }
        Ok(())
    }

    /// The native `caption` handler (RVA 0x159700).
    ///
    /// It reads one attribute, `data` (literal file 0x3d7d6c), and writes it
    /// as the OS window title: `[engine+0x10]` → window object → vtable
    /// `+0x3c` (the HWND) → `USER32!SetWindowTextW` (IAT slot 0x7023b4). An
    /// absent `data` clears the title; `[engine+0xa70]` selects the engine's
    /// charset conversion before the wide call.
    ///
    /// `HostServices` publishes no window-title surface, so the adapter
    /// publishes the title through the canonical engine log as the temporary
    /// equivalent; the log line keeps the
    /// exact text so a host title surface can replace it without changing
    /// this dispatcher.
    fn set_caption(&mut self, host: &mut dyn HostServices, tag: &Tag) -> Result<()> {
        tag.only(host_map::CAPTION_ATTRIBUTES)?;
        let text = match tag.attr_bytes("data") {
            Some(bytes) => std::str::from_utf8(bytes)
                .with_context(|| {
                    format!(
                        "{}: tag `caption`: `data` is not UTF-8 ({} bytes); the native \
                         handler converts it with the engine charset flag [engine+0xa70] \
                         before USER32!SetWindowTextW",
                        tag.origin(),
                        bytes.len()
                    )
                })?
                .to_string(),
            None => String::new(),
        };
        host.append_log(self.client, &format!("window-caption: {text}"))
            .with_context(|| format!("{}: tag `caption` title `{text}`", tag.origin()))?;
        self.caption = text;
        Ok(())
    }

    /// The mode-flag tags: `alreadyread`/`writebacklog`/`backlog`/`hide`/
    /// `skip`/`automode`/`rclick`.
    ///
    /// Each reads the attribute set in [`host_map::FLAG_ATTRIBUTES`] and
    /// stores the engine cell. The mode/allow word is assigned on every call
    /// (the native body reads the attribute value without an existence test,
    /// so an absent value is the empty string and therefore not `"0"`);
    /// `writebacklog` is the one handler with an explicit existence test, so
    /// its absent case leaves the cell unchanged. Presence-tested fields keep
    /// their previous value when the attribute is absent.
    fn apply_flag_tag(&mut self, tag: &Tag) -> Result<()> {
        let attrs = host_map::FLAG_ATTRIBUTES
            .iter()
            .find(|(name, _)| *name == tag.name)
            .map(|(_, attrs)| *attrs)
            .with_context(|| {
                format!(
                    "{}: tag `{}` has no recorded attribute vocabulary",
                    tag.origin(),
                    tag.name
                )
            })?;
        tag.only(attrs)?;
        let flag = |key: &str| tag.attr(key).is_some_and(|value| value.as_ref() != "0");
        let list = |key: &str| {
            tag.attr(key).map(|value| {
                value
                    .split(',')
                    .filter(|item| !item.is_empty())
                    .map(str::to_string)
                    .collect::<Vec<_>>()
            })
        };
        match tag.name.as_str() {
            "alreadyread" => self.flags.already_read = tag.attr("mode").is_none_or(|v| v != "0"),
            "writebacklog" => {
                if let Some(mode) = tag.attr("mode") {
                    self.flags.write_backlog = mode != "0";
                }
            }
            "backlog" => {
                self.flags.backlog.allowed =
                    tag.attr("allow").is_none_or(|value| value != "0");
                if tag.attr("includefont").is_some() {
                    self.flags.backlog.include_font = flag("includefont");
                }
                if let Some(layer) = tag.attr("messagelayer") {
                    self.flags.backlog.message_layer = Some(layer.into_owned());
                }
                if let Some(layer) = tag.attr("layer") {
                    self.flags.backlog.layer = Some(layer.into_owned());
                }
                if let Some(hide) = list("hide") {
                    self.flags.backlog.hide = hide;
                }
                if tag.attr("clear").is_some() {
                    self.flags.backlog.clear = flag("clear");
                }
            }
            "hide" => {
                self.flags.hide.allowed = tag.attr("allow").is_none_or(|value| value != "0");
                if let Some(window) = list("window") {
                    self.flags.hide.window = window;
                }
            }
            "skip" => {
                self.flags.skip.allowed = tag.attr("allow").is_none_or(|value| value != "0");
                if tag.attr("unread").is_some() {
                    self.flags.skip.unread = flag("unread");
                }
            }
            "automode" => {
                self.flags.automode.allowed = tag.attr("allow").is_none_or(|value| value != "0");
                if let Some(layer) = tag.attr("layer") {
                    self.flags.automode.layer = Some(layer.into_owned());
                }
                if tag.attr("stopbyclick").is_some() {
                    self.flags.automode.stop_by_click = flag("stopbyclick");
                }
                if tag.attr("stopbystop").is_some() {
                    self.flags.automode.stop_by_stop = flag("stopbystop");
                }
                if let Some(sync) = list("syncse") {
                    self.flags.automode.sync_se = sync;
                }
            }
            "rclick" => {
                self.flags.rclick.allowed = tag.attr("allow").is_none_or(|value| value != "0");
                if let Some(file) = tag.attr("file") {
                    self.flags.rclick.file = Some(file.into_owned());
                }
            }
            other => bail!(
                "{}: tag `{other}` has a flag contract but no field mapping",
                tag.origin()
            ),
        }
        Ok(())
    }

    /// The native `keyconfig` handler (RVA 0x1599a0).
    ///
    /// `role` is required; an absent role is the native message
    /// 「roleの指定が存在しません」 (file 0x7de330). Both values are parsed
    /// with the engine's `atoi` (0x6cbcef): `role` to an integer and `keys` as
    /// a comma-separated integer list (`"124"`, `"1,13"`, or empty). The map
    /// lives at `[engine+0x40]` and is consumed by the input pump, which is
    /// not modelled.
    fn set_key_config(&mut self, tag: &Tag) -> Result<()> {
        tag.only(&["role", "keys"])?;
        let Some(role) = tag.attr("role") else {
            bail!(
                "{}: tag `keyconfig`: `role` is absent; the native handler logs \
                 「roleの指定が存在しません」 (file 0x7de330) and returns (handler 0x1599a0)",
                tag.origin()
            )
        };
        let role = i64::from(atoi(&role));
        if let Some(keys) = tag.attr("keys") {
            let codes = keys
                .split(',')
                .filter(|item| !item.trim().is_empty())
                .map(|item| i64::from(atoi(item)))
                .collect();
            self.flags.key_config.insert(role, codes);
        }
        Ok(())
    }

    /// The native `mouse` handler (RVA 0x159db0).
    ///
    /// `left` and `top` both present call window vtable `+0x70` (a pointer
    /// warp), which maps onto `HostServices::warp_pointer`. `hide` and
    /// `autohide` set the cursor policy; the host publishes no
    /// cursor-visibility surface, so those two are adapter state
    /// ([`input keys`]).
    fn move_mouse(&mut self, host: &mut dyn HostServices, tag: &Tag) -> Result<()> {
        tag.only(&["left", "top", "hide", "autohide"])?;
        if let (Some(left), Some(top)) = (tag.int("left")?, tag.int("top")?) {
            let x = i32::try_from(left)
                .with_context(|| format!("{}: tag `mouse`: `left` out of range", tag.origin()))?;
            let y = i32::try_from(top)
                .with_context(|| format!("{}: tag `mouse`: `top` out of range", tag.origin()))?;
            host.warp_pointer(self.client, x, y)
                .with_context(|| format!("{}: tag `mouse` warp to ({x}, {y})", tag.origin()))?;
            self.flags.mouse.x = Some(left);
            self.flags.mouse.y = Some(top);
        }
        if let Some(hide) = tag.attr("hide") {
            self.flags.mouse.hide = hide != "0";
        }
        if let Some(autohide) = tag.int("autohide")? {
            self.flags.mouse.autohide = autohide;
        }
        Ok(())
    }

    /// The native `autosave` handler (RVA 0x15a5d0).
    ///
    /// It reads one attribute, `allow`, and stores the mode cell
    /// `[engine+0xbb4]`: `"0"` → 0, `"1"` → 1, `"2"` → 2; any other value
    /// leaves the cell untouched (the handler compares exactly those three
    /// literals). It is a flag setter, not a save operation.
    fn set_autosave(&mut self, tag: &Tag) -> Result<()> {
        tag.only(&["allow"])?;
        if let Some(allow) = tag.attr("allow") {
            let mode = match allow.as_ref() {
                "0" => Some(0),
                "1" => Some(1),
                "2" => Some(2),
                _ => None,
            };
            if let Some(mode) = mode {
                self.flags.autosave_mode = mode;
            }
        }
        Ok(())
    }

    /// The native `exec` handler (RVA 0x166870).
    ///
    /// It reads `command` and dispatches: `automode`/`skip` take a `mode`
    /// attribute and call the engine switch 0x145d20 (`auto mode`/`skip mode`
    /// on or off; absent `mode` means on). The other commands in the body —
    /// `rclick`, `hide`, `backlog`, `fullscreen`, `minimize` — need a window
    /// request surface the host does not publish, so they fail by name with
    /// the command and handler RVA. `exec` starts no process.
    fn run_command(&mut self, host: &mut dyn HostServices, tag: &Tag) -> Result<()> {
        tag.only(host_map::EXEC_ATTRIBUTES)?;
        let command = tag.required_attr("command")?.into_owned();
        let enable = tag.attr("mode").is_none_or(|mode| mode != "0");
        match command.as_str() {
            "automode" => {
                let was = self.flags.automode.engaged;
                self.flags.automode.engaged = enable;
                if was != enable {
                    let event = if enable {
                        host_map::NativeEvent::AutomodeIn
                    } else {
                        host_map::NativeEvent::AutomodeOut
                    };
                    self.fire_registered_event(host, event, 0)?;
                }
            }
            "skip" => {
                let was = self.flags.skip.engaged;
                self.flags.skip.engaged = enable;
                if was != enable {
                    let event = if enable {
                        host_map::NativeEvent::CommandSkipIn
                    } else {
                        host_map::NativeEvent::CommandSkipOut
                    };
                    self.fire_registered_event(host, event, 0)?;
                }
            }
            other => bail!(
                "{}: tag `exec`: command `{other}` needs a window request surface \
                 (fullscreen/minimize), the message window (hide/backlog) or the \
                 right-click menu (rclick); the host publishes none of them \
                 (handler 0x166870)",
                tag.origin()
            ),
        }
        Ok(())
    }

    /// The message-layout spec tags `prohibit`/`indent`/`wordparts`
    /// (handlers 0x1605b0/0x160bf0/0x1615c0).
    ///
    /// Each reads its literal set ([`host_map::LAYOUT_ATTRIBUTES`]) and
    /// stores it on the message container selected by `[engine+0x3450]`.
    /// The text-layer consumer of these specs stays Open with the rest of the
    /// message layout; only the parsed spec is state here.
    fn set_message_layout(&mut self, tag: &Tag) -> Result<()> {
        let attrs = host_map::LAYOUT_ATTRIBUTES
            .iter()
            .find(|(name, _)| *name == tag.name)
            .map(|(_, attrs)| *attrs)
            .with_context(|| {
                format!(
                    "{}: tag `{}` has no recorded layout vocabulary",
                    tag.origin(),
                    tag.name
                )
            })?;
        tag.only(attrs)?;
        let container = self.message_layer.clone().unwrap_or_default();
        let layout = self.message_layouts.entry(container).or_default();
        match tag.name.as_str() {
            "prohibit" => {
                if let Some(head) = tag.attr("head") {
                    layout.prohibit_head = Some(head.into_owned());
                }
                if let Some(foot) = tag.attr("foot") {
                    layout.prohibit_foot = Some(foot.into_owned());
                }
            }
            "indent" => {
                if let Some(pair) = tag.attr("pair") {
                    layout.indent_pair = Some(pair.into_owned());
                }
                if let Some(nest) = tag.attr("nest") {
                    layout.indent_nest = Some(nest.into_owned());
                }
                if let Some(range) = tag.attr("logicalrange") {
                    layout.indent_logical_range = Some(range.into_owned());
                }
                if let Some(range) = tag.attr("range") {
                    layout.indent_range = Some(range.into_owned());
                }
            }
            "wordparts" => {
                if let Some(parts) = tag.attr("parts") {
                    layout.word_parts = Some(parts.into_owned());
                }
            }
            other => bail!(
                "{}: tag `{other}` has a layout contract but no field mapping",
                tag.origin()
            ),
        }
        Ok(())
    }

    /// The `font` handler (RVA 0x15dca0): stores the parsed font property
    /// sheet on the message container selected by `[engine+0x3450]`.
    ///
    /// The handler parses [`host_map::FONT_ATTRIBUTES`] into the container
    /// record, which is the same native record `lyprop` modifies; the adapter
    /// keeps that one sheet on the container's layer node. The face stack,
    /// glyph style and draw path stay Open.
    fn set_message_font(&mut self, tag: &Tag) -> Result<()> {
        tag.only(host_map::FONT_ATTRIBUTES)?;
        let container = self.message_layer.clone().unwrap_or_default();
        self.ensure_layer(tag, &container)?;
        // The sheet the call replaces is the stack frame `/font` restores; a
        // nested `font` block therefore returns to its outer style rather than
        // to whatever key the caller happened to name.
        let previous = self
            .layers
            .get(&container)
            .map(|layer| layer.properties.values.clone())
            .unwrap_or_default();
        self.font_stacks
            .entry(container.clone())
            .or_default()
            .push(previous);
        let layer = self
            .layers
            .get_mut(&container)
            .expect("the container node was ensured above");
        for (name, value) in &tag.attrs {
            layer.properties.values.insert(
                name.clone(),
                value
                    .as_deref()
                    .map(|bytes| String::from_utf8_lossy(bytes).into_owned())
                    .unwrap_or_default(),
            );
        }
        Ok(())
    }

    /// The message text family: `print` (handler RVA 0x15ccb0), `ruby`
    /// (0x1618d0) and `/ruby` (0x161a60).
    ///
    /// `print` reads exactly one attribute literal, `data` (file 0x3d7d6c).
    /// With an open `ruby` block (`[engine+0x3570]` set) the data joins the
    /// block's base buffer `[engine+0x3574]` and nothing draws yet; otherwise
    /// it belongs to the current message container's text and the native
    /// handler hands it to the window's fitting entry (vtable `+0xc8`). That
    /// fitting call has two branches — a block that does not fit one line
    /// (message 0x7de448) or a layer overflow (message 0x7de48c, which also
    /// writes `s.overflowed` and queues `@`/`rp`). Both depend on the native
    /// layout engine and are not modelled; the
    /// adapter appends the text and draws it through the shared `TextRun`
    /// surface instead of a private renderer.
    fn print_text(&mut self, host: &mut dyn HostServices, tag: &Tag) -> Result<bool> {
        tag.only(&["data"])?;
        let data = tag
            .attr("data")
            .map(|value| value.into_owned())
            .unwrap_or_default();
        if let Some(ruby) = self.ruby.as_mut() {
            ruby.base.push_str(&data);
            return Ok(false);
        }
        let container = self.current_container(tag)?;
        self.ensure_layer(tag, &container)?;
        let key = self.node_key(&container);
        self.layers
            .get_mut(&key)
            .expect("the container node was ensured above")
            .text
            .push_plain(&data);
        self.publish_message_text(host, tag, &container)
    }

    /// The native `ruby` handler (RVA 0x1618d0).
    ///
    /// It reads one attribute literal, `text` (0x7de7f4). A second `ruby`
    /// while one is open is the native logged error 「rubyタグは二重にできません。」
    /// (0x7de7d4) and the handler returns without touching the buffers; this
    /// adapter logs the ignored block and keeps the open one. Starting a block
    /// clears the base buffer `[engine+0x3574]` and stores the ruby text at
    /// `[engine+0x358c]`; the base+ruby draw happens at `/ruby`.
    fn open_ruby(&mut self, tag: &Tag) -> Result<()> {
        tag.only(&["text"])?;
        if self.ruby.is_some() {
            log::warn!(
                target: "crysirror_artemis",
                "{}: tag `ruby`: the native handler refuses a nested ruby block \
                 (message 0x7de7d4); the open block is kept",
                tag.origin()
            );
            return Ok(());
        }
        let ruby = tag
            .attr("text")
            .map(|value| value.into_owned())
            .unwrap_or_default();
        self.ruby = Some(OpenRuby {
            base: String::new(),
            ruby,
        });
        Ok(())
    }

    /// The native `/ruby` handler (RVA 0x161a60).
    ///
    /// It reads no attribute. Without an open block it is the native logged
    /// error 「対になるrubyタグが見つかりません。」(0x7de7fc) and a no-op.
    /// Otherwise it draws base+ruby through the window entry (vtable `+0xd0`)
    /// and clears `[engine+0x3570]`; the block joins the current container's
    /// text. The `-1`/`-2` fitting outcomes and the `@`/`rp` commands they
    /// queue on the script queue (`[engine+0xb0c]`) are unmodelled with the
    /// native layout.
    fn close_ruby(&mut self, host: &mut dyn HostServices, tag: &Tag) -> Result<bool> {
        tag.only(&[])?;
        let Some(open) = self.ruby.take() else {
            log::warn!(
                target: "crysirror_artemis",
                "{}: tag `/ruby`: the native handler reports a missing opener \
                 (message 0x7de7fc); nothing is drawn",
                tag.origin()
            );
            return Ok(false);
        };
        let container = self.current_container(tag)?;
        self.ensure_layer(tag, &container)?;
        let key = self.node_key(&container);
        self.layers
            .get_mut(&key)
            .expect("the container node was ensured above")
            .text
            .push_ruby(open.base, open.ruby);
        self.publish_message_text(host, tag, &container)
    }

    /// The selected message container (`[engine+0x3450]`).
    ///
    /// A text tag without a selection would write into the engine default
    /// record `[this+0x347c]`, whose text target is not established, so the
    /// adapter refuses by name instead of guessing a container.
    fn current_container(&self, tag: &Tag) -> Result<String> {
        self.message_layer.clone().with_context(|| {
            format!(
                "{}: tag `{}`: no message container is selected; run `chgmsg` first \
                 (the default record at [engine+0x347c] is not established)",
                tag.origin(),
                tag.name
            )
        })
    }

    /// Publishes one text container through the shared `TextRun` surface.
    ///
    /// The native draw path lays the text out itself (window vtable
    /// `+0xc8`/`+0xd0`); the shared `simple-horizontal-v1` profile is the
    /// closest shared policy, bounded by the record's `width`/`height`. The
    /// record fields are the same sheet `font`/`lyprop` write: `face`, `size`,
    /// `left`, `top`, `width` and `height` must be present (they arrive with
    /// the framework's `set_textfont` record). An absent `color` falls back to
    /// opaque white and an absent `alpha` to 255 — the engine's default
    /// container record `[this+0x347c]` is not established, so a record
    /// without those keys is a named boundary, not a silent style.
    ///
    /// The record's `face` names a `fontinit` binding (the tag's `name`, else
    /// its `file`) or, when no such binding exists, one pack face path. The
    /// retail framework resolves `csv.font`'s symbolic face through its `init`
    /// table before the tag (`system/init.lua:443` → `system/csv_windows.tbl:29`
    /// `font01 = "font/VL-Gothic-Regular.ttf"`), and the boot's first text
    /// draws into `basefont.font01` from `system/adv/cache.lua:290-304` with no
    /// `fontinit` anywhere in the corpus: the native `font` handler opens the
    /// path through its font cache. This adapter opens the same pack entry
    /// through the shared `font_library`; the run carries the canonical alias
    /// the worker published, never the raw record string, and a face the pack
    /// cannot open fails here by name instead of reaching the shared alias
    /// check.
    ///
    /// Returns true when the face is still on the worker and the publication
    /// moved to [`Machine::retry_deferred_text`] on a later frame.
    fn publish_message_text(
        &mut self,
        host: &mut dyn HostServices,
        tag: &Tag,
        id: &str,
    ) -> Result<bool> {
        let node_key = self.node_key(id);
        let Some(layer) = self.layers.get(&node_key) else {
            return Ok(false);
        };
        if self.layer_hidden(&node_key) {
            let handle = layer.handle;
            let shown = layer.shown;
            if shown {
                host.submit(self.client, &[Command::RemoveVisual { id: handle }])
                    .with_context(|| format!("{}: hide text container `{id}`", tag.origin()))?;
                if let Some(layer) = self.layers.get_mut(&node_key) {
                    layer.shown = false;
                }
            }
            return Ok(false);
        }
        if layer.text.is_empty() {
            return Ok(false);
        }
        if let Some(node) = &layer.node {
            ensure!(
                matches!(node.visual, Visual::Text(_)),
                "{}: tag `{}`: container `{id}` already publishes an image visual; \
                 text into an image layer is not established",
                tag.origin(),
                tag.name
            );
        }
        let text = layer.text.text();
        let sheet = layer.properties.clone();
        let handle = layer.handle;
        let z = layer.z;
        let field = |name: &str| -> String {
            sheet
                .get(name)
                .filter(|value| !value.is_empty())
                .unwrap_or_default()
                .to_string()
        };
        let face = field("face");
        ensure!(
            !face.is_empty(),
            "{}: tag `{}`: container `{id}` has no `face` in its record; the font \
             record must set it before the text draws (the default container record \
             at [engine+0x347c] is not established)",
            tag.origin(),
            tag.name
        );
        // The shared text layer resolves the canonical alias the worker
        // published (`__font/<client>/…`) and reports an unbound one as a bare
        // alias miss. A `fontinit` earlier in this queue drain has only queued
        // the worker job (the native handler loads the face synchronously), so
        // flush the receipt before the lookup and keep every unresolved face
        // here, by name.
        self.poll_fonts(host)?;
        let font = match self.fonts.get(&face) {
            Some(alias) => alias.clone(),
            None => {
                let loaded = self.loaded_faces();
                if self
                    .pending_fonts
                    .iter()
                    .find(|pending| pending.alias == face)
                    .is_some_and(|pending| pending.face)
                {
                    // This draw already started the face job; a second print
                    // before it lands reuses that job instead of queueing a
                    // duplicate.
                    self.defer_message_text(tag, id);
                    return Ok(true);
                }
                if self
                    .pending_fonts
                    .iter()
                    .any(|pending| pending.alias == face)
                {
                    bail!(
                        "{}: tag `{}`: container `{id}` face `{face}` is still loading: \
                         the font worker has not published it (loaded: {loaded})",
                        tag.origin(),
                        tag.name
                    );
                }
                // No binding and no job: the retail boot draws this very path
                // with no `fontinit` in the corpus, so the native opens it
                // itself through its font cache (engine strings `font_cache`,
                // `loadFontCache`, `index.dat`; RTTI `CRenderedFontFile`). Open
                // the same pack entry through the shared worker and bind it
                // under the path.
                let bytes = match self.pack.open(&face) {
                    Ok(bytes) => bytes,
                    Err(error) => bail!(
                        "{}: tag `{}`: container `{id}` face `{face}` was never loaded \
                         through `fontinit` (loaded: {loaded}) and the pack cannot open \
                         it as a face path: {error:#}",
                        tag.origin(),
                        tag.name
                    ),
                };
                let library = host.font_library(self.client).with_context(|| {
                    format!("{}: tag `{}` face `{face}`", tag.origin(), tag.name)
                })?;
                let job = library
                    .begin(FontLoadSpec {
                        name: face.clone(),
                        source: FontLoadSource::Bytes(bytes.into()),
                        face_index: 0,
                    })
                    .with_context(|| {
                        format!("{}: tag `{}` face `{face}`", tag.origin(), tag.name)
                    })?;
                self.pending_fonts.push(PendingFont {
                    job,
                    alias: face.clone(),
                    face: true,
                });
                self.defer_message_text(tag, id);
                return Ok(true);
            }
        };
        let size = field("size");
        ensure!(
            !size.is_empty(),
            "{}: tag `{}`: container `{id}` has no `size` in its record",
            tag.origin(),
            tag.name
        );
        let size_px = u16::try_from(atoi(&size)).with_context(|| {
            format!(
                "{}: tag `{}`: container `{id}` `size=\"{size}\"` is outside the \
                 shared 16-bit text size",
                tag.origin(),
                tag.name
            )
        })?;
        let (left, top) = self.layer_origin(&node_key);
        let width = u32::try_from(atoi(&field("width"))).with_context(|| {
            format!(
                "{}: tag `{}`: container `{id}` has no positive `width` in its record",
                tag.origin(),
                tag.name
            )
        })?;
        let height = u32::try_from(atoi(&field("height"))).with_context(|| {
            format!(
                "{}: tag `{}`: container `{id}` has no positive `height` in its record",
                tag.origin(),
                tag.name
            )
        })?;
        ensure!(
            width > 0 && height > 0,
            "{}: tag `{}`: container `{id}` text area is {width}x{height}",
            tag.origin(),
            tag.name
        );
        let color = match sheet.get("color").filter(|value| !value.is_empty()) {
            Some(raw) => {
                let [red, green, blue] = text_color(raw).with_context(|| {
                    format!(
                        "{}: tag `{}`: container `{id}` `color=\"{raw}\"` is not a \
                         `0xRRGGBB` record color",
                        tag.origin(),
                        tag.name
                    )
                })?;
                Color([red, green, blue, 255])
            }
            None => Color([255, 255, 255, 255]),
        };
        let alpha = self.layer_effective_alpha(&node_key);
        let run = TextRun {
            text,
            font,
            size_px,
            bounds: Rect {
                x: left,
                y: top,
                width,
                height,
            },
            color: Color([color.0[0], color.0[1], color.0[2], alpha]),
            layout_profile: SIMPLE_TEXT_LAYOUT.to_string(),
        };
        let node = VisualNode {
            z,
            visual: Visual::Text(run),
        };
        if let Some(layer) = self.layers.get_mut(&node_key) {
            layer.node = Some(node.clone());
            layer.shown = true;
        }
        host.submit(self.client, &[Command::PutVisual { id: handle, node }])
            .with_context(|| format!("{}: tag `{}` text submission", tag.origin(), tag.name))?;
        Ok(false)
    }

    /// The binding names the draw can resolve, for a named failure.
    fn loaded_faces(&self) -> String {
        if self.fonts.is_empty() {
            "none".to_string()
        } else {
            self.fonts.keys().cloned().collect::<Vec<_>>().join(", ")
        }
    }

    /// Leaves one container's publication for the next frame, when
    /// [`Machine::poll_fonts`] has read the face job the draw started.
    fn defer_message_text(&mut self, tag: &Tag, container: &str) {
        self.deferred_text.insert(
            self.node_key(container),
            DeferredText {
                tag: tag.clone(),
                container: container.to_string(),
            },
        );
    }

    /// Republishes the containers whose face the draw had to wait for.
    ///
    /// The frame's `poll_fonts` runs first: a face that landed binds here and
    /// the container's accumulated text reaches the host with the canonical
    /// alias. A face still on the worker re-inserts its own entry through
    /// [`Machine::publish_message_text`], so the frame boundary holds again.
    fn retry_deferred_text(&mut self, host: &mut dyn HostServices) -> Result<()> {
        if self.deferred_text.is_empty() {
            return Ok(());
        }
        let deferred = std::mem::take(&mut self.deferred_text);
        for pending in deferred.into_values() {
            let _ = self.publish_message_text(host, &pending.tag, &pending.container)?;
        }
        Ok(())
    }

    /// The native `trans` handler (RVA 0x172830) on its three forms.
    ///
    /// The body opens with the debug-skip cell `[engine+0x33d0]` (0x172867):
    /// a non-zero cell returns without a transition at all. Otherwise:
    /// - `type` is the first lookup (0x1728ab). `"0"` takes the instant path:
    ///   it writes status 4 unless the status cell already holds 13
    ///   (0x172915), stores the dispatch clock in the deadline cell
    ///   `[engine+0xacc]` (0x17295c) and jumps to the shared tail (0x172962),
    ///   whose timed-form byte is still 0, so it returns without reading
    ///   `input`.
    /// - `"1"` reads `time` with C `atoi` (0x172a5e), allocates the fade
    ///   object (0x90 bytes, 0x1729fe) and stores its id at `[engine+0x3604]`
    ///   (0x172ad0).
    /// - `"2"` reads `rule` (0x172c49) and `vague` (0x172e05) and builds the
    ///   rule transition from the rule sheet (0x173380); that branch reads
    ///   `time` too (0x172eab) for the duration.
    /// - Both timed forms reach the tail with the timed-form byte set and read
    ///   `input` last (0x173124). That step is a presence find (0x12bd10,
    ///   whose null answer is the absent key) followed by text compares, not an
    ///   integer read: an absent key takes 0x173287 and writes 2 (0x173296),
    ///   the text `"0"` (0x7d7f1c) writes 4 (0x1731f2..0x173205), the text
    ///   `"2"` (0x7de378) takes the same engine-byte gate as the `wait` tag
    ///   (0x1434f0 reads `[engine+0x24]..[engine+0x26]` and the debug-skip
    ///   cell) and writes 4 when the gate is clear or 2 when it holds, and
    ///   every other text writes 2. Both status writes store the old value at
    ///   `[engine+0xb64]` (0x1732a0, 0x172924) and skip a cell already holding
    ///   13 (0x173287, 0x1731f2).
    ///
    /// The adapter keeps the request and writes the same status. The pixel
    /// transition has no shared surface.
    /// The timed forms arm no native clock cell — the only `[engine+0xacc]`
    /// write in the body is the instant form's 0x17295c — so they return to
    /// the stream with the status they wrote and no VM wait: the visible
    /// duration is the retail framework's own queued `eqwait{time=p.wait or 1}`
    /// (`system/extend/image_sys.lua:90`) and the `trans_clear` window
    /// (`...:102`), not this handler's. The transition record stays for the
    /// renderer's pacing. `input=2` gates on engine bytes this machine does
    /// not keep, so that value fails by name like the `wait` tag's,
    /// and the status 13 skip is unreachable
    /// because the adapter never writes 13.
    fn begin_transition(&mut self, host: &mut dyn HostServices, tag: &Tag) -> Result<Option<VmYield>> {
        tag.only(host_map::TRANS_ATTRIBUTES)?;
        let Some(raw) = tag.attr("type") else {
            // A missing `type` answers the empty string, which matches none of
            // the three literals: the tail returns at 0x17311a with neither a
            // status nor a wait.
            return Ok(None);
        };
        let kind = match raw.as_ref() {
            "0" => TransitionKind::Instant,
            "1" => TransitionKind::Fade,
            "2" => {
                let rule = tag
                    .attr("rule")
                    .map(|rule| rule.into_owned())
                    .unwrap_or_default();
                let vague = tag
                    .attr("vague")
                    .map(|vague| vague.into_owned())
                    .unwrap_or_default();
                if !vague.trim().is_empty() {
                    let parsed = vague.trim().parse::<i64>().with_context(|| {
                        format!(
                            "{}: tag `trans`: `vague=\"{vague}\"` is not an integer",
                            tag.origin()
                        )
                    })?;
                    ensure!(
                        parsed >= 0,
                        "{}: tag `trans`: `vague={parsed}` must be non-negative",
                        tag.origin()
                    );
                }
                TransitionKind::Rule { rule, vague }
            }
            other => bail!(
                "{}: tag `trans`: `type=\"{other}\"` is none of the established \
                 literals `0`/`1`/`2` (handler {:#x})",
                tag.origin(),
                host_map::TRANS_HANDLER
            ),
        };
        let instant = matches!(kind, TransitionKind::Instant);
        // The instant form returns from the tail before the `time`/`input`
        // reads, so a value on those keys is not read there.
        let time = if instant {
            0
        } else {
            let parsed = tag
                .attr("time")
                .map(|raw| crate::expr::atoi(&raw))
                .unwrap_or(0);
            ensure!(
                parsed >= 0,
                "{}: tag `trans`: `time={parsed}` must be non-negative",
                tag.origin()
            );
            parsed
        };
        let input_text = if instant {
            None
        } else {
            tag.attr("input").map(|raw| raw.into_owned())
        };
        // The `"2"` text is the gate branch this machine cannot decide.
        ensure!(
            input_text.as_deref() != Some("2"),
            "{}: tag `trans`: the `input=2` text gates on engine bytes \
             [engine+0x24..0x26] and the debug-skip cell [engine+0x33d0], neither \
             of which the adapter keeps (handler {:#x}, 0x17327a, \
             wait predicates)",
            tag.origin(),
            host_map::TRANS_HANDLER
        );
        let input = input_text.as_deref().map(crate::expr::atoi).unwrap_or(0);
        // The tail's status write: `"0"` is the 4 branch (0x1731f2..0x173205),
        // an absent key or any other text is 2 (0x173287..0x173296), and the
        // instant form already wrote 4 at 0x17292a.
        let status = if instant || input_text.as_deref() == Some("0") {
            4
        } else {
            2
        };
        self.transition = Some(Transition {
            kind: kind.clone(),
            time,
            input,
        });
        self.set_script_status(status)?;
        self.clear_transition(host)?;
        if instant {
            // The instant form writes the dispatch clock into the deadline
            // cell (0x17295c), so its window is the zero-length native one.
            self.clock_wait = Some(ClockWait { deadline: self.now });
            return Ok(Some(VmYield::WaitUntil(self.now)));
        }
        let duration_ms = u64::try_from(time).unwrap_or(0);
        if duration_ms > 0 {
            let allow_skip = input_text.as_deref() != Some("0");
            self.active_transition = Some(ActiveTransition {
                kind: kind.clone(),
                started_at_ms: self.now,
                duration_ms,
                allow_skip,
            });
            let runtime = self.init_transition_runtime(host, Some(tag), &kind)?;
            self.transition_runtime = Some(runtime);
            self.present_transition_frame(host, 0.0)?;
        }
        Ok(None)
    }

    fn init_transition_runtime(
        &mut self,
        host: &mut dyn HostServices,
        tag: Option<&Tag>,
        kind: &TransitionKind,
    ) -> Result<TransitionRuntime> {
        let mut capture_job = None;
        let mut old_frame = None;
        match host.begin_frame_capture(self.client) {
            Ok(mut job) => match job.poll() {
                Ok(ImageProcessState::Ready(image)) => old_frame = Some(image),
                Ok(ImageProcessState::Pending) => capture_job = Some(job),
                Ok(ImageProcessState::Failed(error)) => {
                    log::warn!(
                        target: "crysirror_artemis",
                        "trans frame capture failed ({error}); using fallback black frame"
                    );
                    old_frame = Some(fallback_black_image(self.client)?);
                }
                Err(error) => {
                    log::warn!(
                        target: "crysirror_artemis",
                        "trans frame capture poll failed ({error:#}); using fallback black frame"
                    );
                    old_frame = Some(fallback_black_image(self.client)?);
                }
            },
            Err(CoreError::Unsupported(_)) => {
                old_frame = Some(fallback_black_image(self.client)?);
            }
            Err(error) => {
                return Err(anyhow::Error::from(error)).context("trans frame capture");
            }
        }

        let mut rule_job = None;
        let mut rule_image = None;
        let mut rule_miss = false;
        if let TransitionKind::Rule { rule, .. } = kind {
            let resolved = match tag {
                Some(tag) => self.resolve_pack_path(tag, rule)?,
                None => match self.bindings.resolve_magic_path(rule) {
                    MagicPath::Plain(plain) => plain,
                    MagicPath::Resolved(resolved) => resolved,
                    MagicPath::Unknown { name, path } => {
                        bail!("trans: magic path name `{name}` is not bound (`{path}`)")
                    }
                },
            };
            if resolved.is_empty() {
                rule_miss = true;
            } else if let Some(entry) = self.open_layer_image(&resolved)? {
                let bytes = self
                    .pack
                    .open(&entry)
                    .with_context(|| format!("trans rule `{entry}`: open from pack"))?;
                let meta = host
                    .image_metadata(self.client)
                    .context("trans rule: image metadata")?;
                match meta.begin_encoded(&entry, Arc::from(bytes)) {
                    Ok(mut job) => match job.poll() {
                        Ok(ImageProcessState::Ready(image)) => rule_image = Some(image),
                        Ok(ImageProcessState::Pending) => rule_job = Some(job),
                        Ok(ImageProcessState::Failed(error)) => {
                            bail!("trans rule `{entry}` decode failed: {error}");
                        }
                        Err(error) => {
                            return Err(anyhow::Error::from(error))
                                .with_context(|| format!("trans rule `{entry}` poll"));
                        }
                    },
                    Err(CoreError::Unsupported(_)) => {
                        rule_miss = true;
                    }
                    Err(error) => {
                        return Err(anyhow::Error::from(error))
                            .with_context(|| format!("trans rule `{entry}` decode"));
                    }
                }
            } else {
                if self.image_misses.insert(resolved.clone()) {
                    log::warn!(
                        target: "crysirror_artemis",
                        "trans rule `{resolved}` is missing from the pack; falling back to alpha fade"
                    );
                }
                rule_miss = true;
            }
        }

        Ok(TransitionRuntime {
            capture_job,
            old_frame,
            old_asset: None,
            rule_job,
            rule_image,
            rule_miss,
            last_published_path: None,
            last_progress_milli: None,
            published_visual: false,
        })
    }

    fn advance_transition(&mut self, host: &mut dyn HostServices) -> Result<()> {
        let Some(active) = self.active_transition.clone() else {
            return Ok(());
        };
        let elapsed = self.now.saturating_sub(active.started_at_ms);
        let mode_skip = self.flags.skip.engaged || self.control_skip;
        let skipped = active.allow_skip && (self.frame_push() || mode_skip);
        if skipped || active.duration_ms == 0 || elapsed >= active.duration_ms {
            self.clear_transition(host)?;
            return Ok(());
        }
        if self.transition_runtime.is_none() {
            let runtime = self.init_transition_runtime(host, None, &active.kind)?;
            self.transition_runtime = Some(runtime);
        }
        let progress = (elapsed as f64 / active.duration_ms as f64).clamp(0.0, 1.0);
        self.present_transition_frame(host, progress)
    }

    fn present_transition_frame(
        &mut self,
        host: &mut dyn HostServices,
        progress: f64,
    ) -> Result<()> {
        let Some(active) = self.active_transition.clone() else {
            return Ok(());
        };
        let Some(mut runtime) = self.transition_runtime.take() else {
            return Ok(());
        };

        let step_result = (|| -> Result<()> {
            if runtime.old_frame.is_none() {
                runtime.old_frame = poll_image_job(&mut runtime.capture_job, "trans capture")?;
            }
            if matches!(active.kind, TransitionKind::Rule { .. })
                && !runtime.rule_miss
                && runtime.rule_image.is_none()
            {
                runtime.rule_image = poll_image_job(&mut runtime.rule_job, "trans rule")?;
            }

            let canvas_rect = Rect {
                x: 0,
                y: 0,
                width: self.boot.canvas[0],
                height: self.boot.canvas[1],
            };

            match &active.kind {
                TransitionKind::Rule { vague, .. } if !runtime.rule_miss => {
                    let (Some(old_img), Some(rule_img)) =
                        (runtime.old_frame.as_ref(), runtime.rule_image.as_ref())
                    else {
                        return Ok(());
                    };
                    let pm = (progress * 1000.0).round() as u32;
                    if runtime.last_progress_milli == Some(pm) {
                        return Ok(());
                    }
                    let feather = parse_vague(vague);
                    let ([out_w, out_h], pixels) = composite_rule_frame(
                        old_img.as_ref(),
                        rule_img.as_ref(),
                        progress,
                        feather,
                    )?;
                    let new_path = self.publish_rgba_surface(host, out_w, out_h, pixels)?;
                    if let Some(prev) = runtime.last_published_path.replace(new_path.clone()) {
                        let _ = host.release_image_resource(self.client, prev.relative());
                    }
                    let node = VisualNode {
                        z: TRANSITION_VISUAL_Z,
                        visual: Visual::Sprite(Sprite {
                            asset: new_path,
                            bounds: canvas_rect,
                            tint: Color([255, 255, 255, 255]),
                        }),
                    };
                    host.submit(
                        self.client,
                        &[Command::PutVisual {
                            id: TRANSITION_VISUAL_ID,
                            node,
                        }],
                    )
                    .context("trans rule frame submission")?;
                    runtime.last_progress_milli = Some(pm);
                    runtime.published_visual = true;
                }
                TransitionKind::Fade | TransitionKind::Rule { .. } => {
                    let Some(old_img) = runtime.old_frame.as_ref() else {
                        return Ok(());
                    };
                    let alpha = ((1.0 - progress) * 255.0).round().clamp(0.0, 255.0) as u8;
                    if runtime.last_progress_milli == Some(u32::from(alpha)) {
                        return Ok(());
                    }
                    let asset = match runtime.old_asset.clone() {
                        Some(path) => path,
                        None => {
                            let [w, h] = old_img.size();
                            let path =
                                self.publish_rgba_surface(host, w, h, old_img.rgba().to_vec())?;
                            runtime.old_asset = Some(path.clone());
                            path
                        }
                    };
                    let node = VisualNode {
                        z: TRANSITION_VISUAL_Z,
                        visual: Visual::Sprite(Sprite {
                            asset,
                            bounds: canvas_rect,
                            tint: Color([255, 255, 255, alpha]),
                        }),
                    };
                    host.submit(
                        self.client,
                        &[Command::PutVisual {
                            id: TRANSITION_VISUAL_ID,
                            node,
                        }],
                    )
                    .context("trans fade frame submission")?;
                    runtime.last_progress_milli = Some(u32::from(alpha));
                    runtime.published_visual = true;
                }
                TransitionKind::Instant => {}
            }
            Ok(())
        })();

        self.transition_runtime = Some(runtime);
        step_result
    }

    fn clear_animation_cache(&mut self, host: &mut dyn HostServices) {
        for (_, prep) in std::mem::take(&mut self.animation_cache) {
            if let AnimationPrep::Ready { asset, .. } = prep {
                let _ = host.release_image_resource(self.client, asset.relative());
            }
        }
    }

    fn clear_transition(&mut self, host: &mut dyn HostServices) -> Result<()> {
        self.active_transition = None;
        if let Some(runtime) = self.transition_runtime.take() {
            if runtime.published_visual {
                host.submit(
                    self.client,
                    &[Command::RemoveVisual {
                        id: TRANSITION_VISUAL_ID,
                    }],
                )
                .context("trans overlay removal")?;
            }
            if let Some(path) = runtime.old_asset {
                let _ = host.release_image_resource(self.client, path.relative());
            }
            if let Some(path) = runtime.last_published_path {
                let _ = host.release_image_resource(self.client, path.relative());
            }
        }
        Ok(())
    }

    fn begin_video(&mut self, host: &mut dyn HostServices, tag: &Tag) -> Result<Option<VmYield>> {
        tag.only(host_map::VIDEO_ATTRIBUTES)?;
        let raw_file = tag.required_attr("file")?.into_owned();
        let file = self.resolve_pack_path(tag, &raw_file)?;
        let layer_id = tag.attr("id").map(|id| id.into_owned());

        let parse_flag = |key: &str| -> Result<Option<bool>> {
            let Some(raw) = tag.attr(key) else {
                return Ok(None);
            };
            ensure!(
                raw.as_ref() != "2",
                "{}: tag `video`: `{key}=2` debug-skip gate is not established",
                tag.origin()
            );
            let value = tag.int(key)?.expect("attribute is present");
            ensure!(
                value == 0 || value == 1,
                "{}: tag `video`: `{key}={value}` is outside 0..=1",
                tag.origin()
            );
            Ok(Some(value != 0))
        };

        let allow_skip = match (parse_flag("skip")?, parse_flag("input")?) {
            (Some(false), _) | (_, Some(false)) => false,
            _ => true,
        };
        let looping = parse_flag("loop")?.unwrap_or(false);
        let audio = parse_flag("audio")?.unwrap_or(true);
        let gain_milli = tag.int("gain")?.unwrap_or(1000);
        ensure!(
            (0..=1000).contains(&gain_milli),
            "{}: tag `video`: `gain={gain_milli}` is outside 0..=1000",
            tag.origin()
        );
        let options = MediaSourceOptions {
            looping,
            audio,
            gain: gain_milli as f32 / 1000.0,
        };

        if let Some(old) = self.active_video.take() {
            old.finish(host, self.client)?;
        }
        if let Some(id) = layer_id {
            // `id` binds the clip to a layer node (`movie_play` id=2, `ogv_play`
            // the background `.m.a`): the script continues while the clip plays
            // and the layer's `lyprop`/`lydel` drive its placement and removal.
            let key = self.node_key(&id);
            if let Some(old) = self.layer_videos.remove(&key) {
                old.finish(host, self.client)?;
            }
            self.ensure_layer(tag, &id)?;
            let handle = self
                .layers
                .get(&key)
                .map(|layer| layer.handle)
                .with_context(|| format!("{}: tag `video`: layer `{id}` has no handle", tag.origin()))?;
            let task = VideoTask::start(
                host,
                &self.pack,
                self.client,
                self.boot.canvas,
                &file,
                handle,
                allow_skip,
                options,
            )
            .with_context(|| format!("{}: tag `video`", tag.origin()))?;
            let size = host
                .media_info(self.client, VIDEO_MEDIA_ID)
                .ok()
                .and_then(|info| info.size)
                .unwrap_or(self.boot.canvas);
            if let Some(layer) = self.layers.get_mut(&key) {
                layer.source_file = Some(task.asset().to_string());
                layer.natural_size = Some(size);
                layer.shown = false;
            }
            self.sync_layer_visual(host, tag, &key)?;
            self.layer_videos.insert(key, task);
            return Ok(None);
        }
        let task = VideoTask::start(
            host,
            &self.pack,
            self.client,
            self.boot.canvas,
            &file,
            VIDEO_VISUAL_ID,
            allow_skip,
            options,
        )
        .with_context(|| format!("{}: tag `video`", tag.origin()))?;
        self.active_video = Some(task);
        Ok(Some(VmYield::WaitUntil(self.now)))
    }

    /// Advances the layer-bound `video id=…` clips without holding the stream:
    /// each step polls the shared media slot, follows the decoder's size and
    /// removes the node when the clip ends.
    fn advance_layer_videos(&mut self, host: &mut dyn HostServices) -> Result<()> {
        if self.layer_videos.is_empty() {
            return Ok(());
        }
        let keys: Vec<String> = self.layer_videos.keys().cloned().collect();
        let poll_tag = Tag {
            name: "video".to_string(),
            attrs: Vec::new(),
            source: "video layer poll".to_string(),
            line: None,
            index: self.queued_index,
            label: self.label.clone(),
        };
        for key in keys {
            let Some(mut task) = self.layer_videos.remove(&key) else {
                continue;
            };
            match task.tick(host, self.client, false) {
                Ok(VideoTick::Playing) => {
                    if let Some(size) = task.last_size() {
                        let changed = self
                            .layers
                            .get(&key)
                            .and_then(|layer| layer.natural_size)
                            != Some(size);
                        if changed {
                            if let Some(layer) = self.layers.get_mut(&key) {
                                layer.natural_size = Some(size);
                            }
                            self.sync_layer_visual(host, &poll_tag, &key)?;
                        }
                    }
                    self.layer_videos.insert(key, task);
                }
                Ok(VideoTick::Finished) => {
                    task.finish(host, self.client)?;
                    self.remove_video_layer(&key);
                    self.fire_video_finish(host)?;
                }
                Err(error) => {
                    let _ = task.finish(host, self.client);
                    self.remove_video_layer(&key);
                    return Err(error);
                }
            }
        }
        Ok(())
    }

    /// Drops the layer bookkeeping of a finished layer-bound video; the
    /// visual itself is removed by `VideoTask::finish`.
    fn remove_video_layer(&mut self, key: &str) {
        if self.layers.remove(key).is_some() {
            self.layer_aliases.retain(|_, target| *target != key);
            self.pending_clip_layers.remove(key);
        }
    }

    fn advance_video(&mut self, host: &mut dyn HostServices) -> Result<Option<VmYield>> {
        self.advance_layer_videos(host)?;
        let Some(mut task) = self.active_video.take() else {
            return Ok(None);
        };
        let skip_pressed = self.frame_push()
            || self.flags.skip.engaged
            || self.control_skip;
        let consumed_skip = task.allow_skip() && skip_pressed;
        match task.tick(host, self.client, skip_pressed) {
            Ok(VideoTick::Playing) => {
                self.active_video = Some(task);
                Ok(Some(VmYield::WaitUntil(self.now)))
            }
            Ok(VideoTick::Finished) => {
                task.finish(host, self.client)?;
                if consumed_skip {
                    self.input.buttons_pressed = 0;
                }
                self.fire_video_finish(host)?;
                Ok(None)
            }
            Err(error) => {
                let _ = task.finish(host, self.client);
                Err(error)
            }
        }
    }

    fn fire_video_finish(&mut self, host: &mut dyn HostServices) -> Result<()> {
        let Some(record) = self
            .callbacks
            .get(&(host_map::NativeEvent::VideoFinish, 0))
            .cloned()
        else {
            return Ok(());
        };
        if let Some(function) = record
            .attrs
            .iter()
            .find(|(name, _)| name.as_str() == "function")
            .and_then(|(_, value)| value.as_deref())
            .map(|value| String::from_utf8_lossy(value).into_owned())
        {
            let tag = Tag {
                name: "calllua".to_string(),
                attrs: record.attrs,
                source: "setonvideofinish".to_string(),
                line: None,
                index: self.queued_index,
                label: self.label.clone(),
            };
            return self.invoke_lua_handler(&function, &tag);
        }
        if record.file.is_some() || record.label.is_some() {
            let mut attrs = Vec::new();
            if let Some(file) = record.file {
                attrs.push(("file".to_string(), Some(file.into_bytes())));
            }
            if let Some(label) = record.label {
                attrs.push(("label".to_string(), Some(label.into_bytes())));
            }
            let tag = Tag {
                name: "call".to_string(),
                attrs,
                source: "setonvideofinish".to_string(),
                line: None,
                index: self.queued_index,
                label: self.label.clone(),
            };
            let _ = self.run_tag(host, tag, Origin::Queue)?;
        }
        Ok(())
    }

    fn publish_rgba_surface(
        &mut self,
        host: &mut dyn HostServices,
        width: u32,
        height: u32,
        rgba: Vec<u8>,
    ) -> Result<VfsPath> {
        let upload_id = self.next_upload_id;
        self.next_upload_id = self
            .next_upload_id
            .wrapping_add(1)
            .max(ADAPTER_UPLOAD_BASE);
        let image: Arc<dyn ImageResource> = Arc::new(
            RgbaImage::new(self.client, [width, height], Arc::from(rgba))
                .map_err(|error| anyhow::anyhow!("rgba surface {width}x{height}: {error}"))?,
        );
        match host.publish_image_resource(self.client, upload_id, image.clone()) {
            Ok(uploaded) => Ok(uploaded.path),
            Err(CoreError::Unsupported(_)) => host
                .upload_rgba(self.client, upload_id, width, height, &image.rgba())
                .map_err(anyhow::Error::from),
            Err(error) => Err(anyhow::Error::from(error)),
        }
    }

    /// The native `wait` handler (RVA 0x15c480).
    ///
    /// The handler reads exactly five attribute literals — `input`
    /// (0x7de428), `se` (0x7de430), `time` (0x7de434), `video` (0x7d8a44) and
    /// `scenario` (0x7de43c) — and engages one predicate cell, then writes
    /// the script status through 0x1558a0: `1` for `input=1` (the click-wait
    /// status), else `4`. The per-frame tick (0x1507d4) clears the status
    /// once the predicate holds, and `e:getScriptWaitReason` (body 0x1c1830)
    /// reports the cell as one of `time`/`textTween`/`textClearTween`/
    /// `sound`/`video`.
    ///
    /// Precedence and the branches this adapter establishes:
    /// - `input` 0 or 1 selects the status value only; `input=2` gates on
    ///   engine bytes `[engine+0x24..0x26]` and the debug-skip cell
    ///   `[engine+0x33d0]`, which the adapter does not keep, so it fails by
    ///   name.
    /// - `se` keys the engine SE table `[engine+0x3968]` by the `seplay`
    ///   `id` and waits for its play state to reach 0 (`[engine+0xad3]`/
    ///   `[engine+0xad4]`). The adapter records the id each shared channel
    ///   currently carries (`se_ids`); the wait is held while that id is the
    ///   channel's pending preparation or live play (`SeWait`).
    /// - `video` engages the video wait; the `video` tag itself is
    ///   Unsupported here, so the native completion ("not playing") holds at
    ///   the first tick.
    /// - `scenario` 1 is the `textTween` wait and 2 the `textClearTween`
    ///   wait; the adapter draws message text statically (no tween path), so
    ///   their completion test ("no active tween", window vtable
    ///   `+0xf0`/`+0xf4`) also holds at the first tick. Any other value falls
    ///   through to the clock wait, exactly as the handler's `scenario`
    ///   comparison does.
    /// - the clock wait stores `time + clock()` in `[engine+0xacc]`; the
    ///   tick expires it strictly after the deadline. The adapter keeps the
    ///   deadline and resumes at the host clock (`WaitUntil`). The tick's
    ///   pending-voice prolongation is gated on `[engine+0x1b]`, which is not
    ///   established, so it is not claimed here.
    /// - `eq` is not read natively: the framework's `tag()` routes `p.eq` to
    ///   `e:enqueueTag` (`system/adv/func.lua:4-9`), so the key is accepted
    ///   and changes nothing at the handler.
    fn begin_wait(&mut self, tag: &Tag) -> Result<Option<VmYield>> {
        tag.only(host_map::WAIT_ATTRIBUTES)?;
        let input = tag.int("input")?.unwrap_or(0);
        ensure!(
            (0..=1).contains(&input),
            "{}: tag `wait`: `input={input}` is outside the established 0..=1 modes; \
             the `input=2` branch gates on engine bytes [engine+0x24..0x26] and the \
             debug-skip cell [engine+0x33d0], neither of which the adapter keeps \
             (handler {:#x})",
            tag.origin(),
            host_map::WAIT_HANDLER
        );
        if let Some(se) = tag.attr("se") {
            let status = if input == 1 { 1 } else { 4 };
            self.set_script_status(status)?;
            self.se_wait = Some(SeWait {
                id: se.into_owned(),
            });
            return Ok(Some(VmYield::WaitUntil(self.now)));
        }
        let scenario = tag.int("scenario")?.unwrap_or(0);
        let time = tag.int("time")?.unwrap_or(0);
        // `video` and the two tween scenarios engage their cells with a
        // deadline of the dispatch moment: their completion test holds at the
        // first tick because no video pipeline or text tween exists here.
        let deadline = if tag.attr("video").is_some() || matches!(scenario, 1 | 2) {
            self.now
        } else if time <= 0 {
            // A zero (or negative) `time` still engages the clock cell: the
            // deadline is the dispatch clock, and the tick expires it at the
            // next frame (handler 0x15c480 sets [engine+0xacc] unconditionally
            // on this branch).
            self.now
        } else {
            self.now.saturating_add(time as u64)
        };
        let status = if input == 1 { 1 } else { 4 };
        self.set_script_status(status)?;
        self.clock_wait = Some(ClockWait { deadline });
        Ok(Some(VmYield::WaitUntil(deadline)))
    }

    /// Whether the `wait{se=…}` predicate holds: the named id is no longer
    /// the channel's pending preparation or live play.
    ///
    /// A channel with a pending play is still preparing; once published the
    /// host's channel transport answers whether its source still plays
    /// (`HostServices::audio_playing`, the shared `source_playing` query). An
    /// id no channel carries has play state 0, which is the native SE
    /// table's "no record" answer.
    fn se_wait_satisfied(&self, wait: &SeWait, host: &mut dyn HostServices) -> Result<bool> {
        let Some(channel) = self
            .se_ids
            .iter()
            .position(|slot| slot.as_deref() == Some(wait.id.as_str()))
        else {
            return Ok(true);
        };
        let channel = channel as u32;
        if self
            .pending_audio
            .iter()
            .any(|pending| pending.channel == channel)
        {
            return Ok(false);
        }
        let playing = host
            .audio_playing(self.client, channel)
            .with_context(|| format!("tag `wait`: SE id `{}` channel {channel}", wait.id))?;
        Ok(!playing)
    }

    /// The native `rp` handler (RVA 0x15d5a0) on its queue path.
    ///
    /// With no `backlog` attribute it uses the `writebacklog` flag
    /// `[engine+0x35c8]`; when that is clear the body returns without doing
    /// anything (the boot path reaches exactly this case: `writebacklog
    /// mode="0"` ran first). When the annotation path is active it renders
    /// `s.backlog.annotation` through the renderer entry 0x1b1e40, which is
    /// not modelled.
    fn run_backlog_annotation(&mut self, tag: &Tag) -> Result<()> {
        tag.only(&["backlog"])?;
        let active = tag
            .attr("backlog")
            .map(|value| value != "0")
            .unwrap_or(self.flags.write_backlog);
        if active {
            bail!(
                "{}: tag `rp`: the backlog annotation path renders \
                 `s.backlog.annotation` through 0x1b1e40, which is not modelled \
                 (handler 0x15d5a0)",
                tag.origin()
            );
        }
        Ok(())
    }

    /// One `seton*`/`delon*` registration (handlers 0x1708b0 / 0x171b00).
    ///
    /// The registration stores the callback's `file`/`label` and the event
    /// selector; the removal drops the record with the same selector. The
    /// attribute union is the handler's literal set
    /// ([`host_map::CALLBACK_SET_ATTRIBUTES`]); the framework's
    /// `handler`/`function`/`adv`/`ui`/`btn` keys are carried but never read
    /// by the native body. The event pump that would fire a record is not
    /// modelled.
    fn update_callback(&mut self, tag: &Tag) -> Result<()> {
        let Some((event, side)) = host_map::callback_tag(&tag.name) else {
            bail!(
                "{}: tag `{}` reached the callback dispatcher without an event mapping",
                tag.origin(),
                tag.name
            )
        };
        let flag = |key: &str| tag.attr(key).is_some_and(|value| value.as_ref() != "0");
        let selector = |tag: &Tag| -> Result<i64> {
            for key in ["key", "id", "button"] {
                if let Some(value) = tag.int(key)? {
                    return Ok(value);
                }
            }
            Ok(0)
        };
        match side {
            host_map::CallbackSide::Set => {
                tag.only(host_map::CALLBACK_SET_ATTRIBUTES)?;
                let selector = selector(tag)?;
                let record = CallbackRecord {
                    file: tag.attr("file").map(|value| value.into_owned()),
                    label: tag.attr("label").map(|value| value.into_owned()),
                    key: tag.int("key")?,
                    id: tag.int("id")?,
                    button: tag.int("button")?,
                    penetration: flag("penetration"),
                    key_repeat: flag("keyrepeat"),
                    attrs: tag.attrs.clone(),
                };
                self.callbacks.insert((event, selector), record);
            }
            host_map::CallbackSide::Del => {
                tag.only(host_map::CALLBACK_DEL_ATTRIBUTES)?;
                let selector = selector(tag)?;
                self.callbacks.remove(&(event, selector));
            }
        }
        Ok(())
    }

    /// The native `save` tag (handler RVA 0x15a800).
    ///
    /// The handler reads one attribute, `file` (literal 0x7d8a68). The
    /// variable manager it delegates to (RVA 0x1cd3c0) writes the named file
    /// under `SaveDataPath` as a `BOWS` container and then always refreshes
    /// `saveg.dat` (`BOWG`, the global store) and `system.dat` (`BOWX`, the
    /// system store) — `push 0x47`/`push 0x58` beside those two name literals
    /// at RVA 0x1cd77d..0x1cd82b. Without a name only the two default files
    /// are written. `eq` is not read by the native handler: it is the Lua
    /// `tag()` helper's queue selector (`system/adv/func.lua:4-7`) and travels
    /// inside the command table.
    ///
    /// Variables split by the two-character prefixes `g.`, `s.` and `t.`
    /// (adjacent literals at file 0x3d6f04): `g.*` go to the global store,
    /// `s.*` to the system store, `t.*` are temporary and never persisted, and
    /// every other name is slot ("data") store content. The writes go to the
    /// client Save capability under `SAVEPATH`, never to the game install.
    ///
    /// The record section is the established part of the payload; the native
    /// script-position section is read back by [`Self::load_save`] and left
    /// empty by this writer (the adapter has no established value for the
    /// eight words per frame, and [`save::encode_full`] writes a supplied
    /// section verbatim for a retail round trip), and the stream tail is not
    /// written for the same reason. Every write goes through the client's
    /// atomic storage entry (`write_atomic`), so a failed write cannot leave a
    /// half-written slot file.
    fn write_save(&mut self, host: &mut dyn HostServices, tag: &Tag) -> Result<()> {
        tag.only(host_map::SAVE_ATTRIBUTES)?;
        // The native save routine fires `onSave` from inside the variable
        // manager's save entry (0x1cd42a) with `{file=…}` before the
        // containers are written; the registration stays active on success. The retail
        // registration is `onSave = "store"` (`system/init.lua:219`), and
        // `store` runs `saveconv(true)`, whose `e:tag{"var"}` writes are what
        // the manager then reads. The native `e:tag` dispatches immediately
        // (0x1c0691), so those writes land in the store before the write; the
        // adapter's `e:tag` is a queue append, so the queue the handler just
        // filled is drained here, ahead of the store snapshot.
        let pending = self.bindings.queued().len();
        let file = tag.attr("file").map(|value| value.into_owned()).unwrap_or_default();
        self.fire_event_with(EventSlot::Save, Some(&file))?;
        self.drain_host_requests()?;
        if self.bindings.queued().len() > pending {
            ensure!(
                self.run_pump_tags(host, pending, 100_000)?.is_none(),
                "{}: tag `save`: the onSave handler parked on a wait; the native save entry \
                 (0x1cd3c0) cannot stall inside its own store call",
                tag.origin()
            );
        }
        let mut data = Vec::new();
        let mut global = Vec::new();
        let mut system = Vec::new();
        for (name, value) in self.bindings.variables() {
            let record = (name.clone(), value.clone());
            match save::classify(name) {
                save::Store::Global => global.push(record),
                save::Store::System => system.push(record),
                save::Store::Temp => {}
                save::Store::Data => data.push(record),
            }
        }
        let storage = host.storage(self.client).map_err(|error| {
            anyhow::anyhow!(
                "{}: tag `save`: the client Save capability is unavailable: {error}",
                tag.origin()
            )
        })?;
        if let Some(file) = tag.attr("file") {
            let file = save::file_name(&file)?;
            self.store_save(
                storage.as_ref(),
                tag,
                file,
                save::Container::Slot,
                &data,
            )?;
        }
        self.store_save(
            storage.as_ref(),
            tag,
            save::GLOBAL_FILE,
            save::Container::Global,
            &global,
        )?;
        self.store_save(
            storage.as_ref(),
            tag,
            save::SYSTEM_FILE,
            save::Container::System,
            &system,
        )?;
        Ok(())
    }

    /// Writes one container below `SAVEPATH` in the client Save mount.
    fn store_save(
        &self,
        storage: &dyn ClientStorage,
        tag: &Tag,
        file: &str,
        container: save::Container,
        records: &[(String, Vec<u8>)],
    ) -> Result<()> {
        let relative = format!("{}/{}", self.boot.save_path, file);
        let path = VfsPath::new(Mount::Save, &relative).map_err(|error| {
            anyhow::anyhow!(
                "{}: tag `save`: `{relative}` is not a client Save path: {error}",
                tag.origin()
            )
        })?;
        let bytes = match container {
            save::Container::Slot => self.encode_slot_container(records),
            save::Container::Global | save::Container::System => save::encode(container, records),
        }
        .with_context(|| format!("{}: tag `save`: `{relative}`", tag.origin()))?;
        storage.write_atomic(&path, &bytes).map_err(|error| {
            anyhow::anyhow!(
                "{}: tag `save`: writing `{relative}` to the client Save mount failed: {error}",
                tag.origin()
            )
        })?;
        log::debug!(
            target: "crysirror_artemis",
            "saved {relative}: {} records, {} bytes container {:?}",
            records.len(),
            bytes.len(),
            container
        );
        Ok(())
    }

    /// The native `load` tag (handler RVA 0x15aa80): the save manager's read
    /// path.
    ///
    /// The wrapper is `sv.loadstart` (`system/adv/fsave.lua`): the load screen
    /// (`ui.asb` label `load`, items 100-108) calls it and it queues
    /// `tag{"load", file=(file..".dat")}`. The manager fires `onLoad` with
    /// `{file=…}` right after the containers are read (`0x1ce3d9`; the retail
    /// registration is `onLoad = "restore"`, `system/init.lua:219`, which runs
    /// `loadconv(true)` and issues the jump to `ui.asb` label `load_next`).
    ///
    /// What this layer does: reads the named `BOWS` slot (when `file` is
    /// present) plus the manager's two defaults `saveg.dat` (`BOWG`) and
    /// `system.dat` (`BOWX`) through the client Save capability, parses the
    /// established envelope (`crate::save`) and any `ARTMSLOT` scene extension
    /// for **every** container first, and installs every record's raw bytes and
    /// slot scene state only after all of them validated — one corrupt
    /// container therefore leaves live variables and scene layers untouched
    /// instead of half-restored. It then fires `onLoad`. What it does not do,
    /// by name: apply the `saveg.dat` script-position frames (the eight words
    /// per frame are not established — the reader keeps them verbatim and this
    /// arm logs them), interpret unrecognized retail container tails (reported,
    /// not restored), and rewind the script stream (the retail `restore`
    /// continues through Lua `scriptLoad(scr.ip)`, so the adapter does not
    /// invent a cursor move). A duplicate name across containers takes the last
    /// read (named slot, then `saveg.dat`, then `system.dat` — the writer's own
    /// file order); the native read order is not established and no retail file
    /// carries a duplicate.
    fn load_container_files(
        &mut self,
        storage: &dyn ClientStorage,
        targets: &[(&str, save::Container, bool)],
        op: &str,
        host: Option<&mut dyn HostServices>,
        tag: Option<&Tag>,
    ) -> Result<usize> {
        // Phase 1: read and parse every target container. Nothing is installed
        // until all of them parsed, so one corrupt container cannot leave a
        // half-restored variable store behind (a partial install would be a
        // silent state that no later check could attribute).
        let mut staged: Vec<(String, save::Parsed, Option<PreparedSlotScene>)> =
            Vec::with_capacity(targets.len());
        for &(file, container, required) in targets {
            let relative = format!("{}/{}", self.boot.save_path, file);
            let path = VfsPath::new(Mount::Save, &relative)
                .map_err(|error| anyhow::anyhow!("{op}: `{relative}` is not a client Save path: {error}"))?;
            let bytes = match storage.read(&path) {
                Ok(bytes) => bytes,
                Err(crysirror_core::Error::NotFound) if !required => {
                    // The manager's two defaults need not exist on a fresh
                    // profile; a named slot the caller asked for must.
                    log::debug!(
                        target: "crysirror_artemis",
                        "{op}: `{relative}` is not present; skipped"
                    );
                    continue;
                }
                Err(error) => {
                    bail!(
                        "{op}: reading `{relative}` from the client Save mount failed: {error}"
                    );
                }
            };
            let parsed = save::parse(&bytes).with_context(|| format!("{op}: `{relative}`"))?;
            ensure!(
                parsed.container == container,
                "{op}: `{relative}` carries container {:?}, not {:?}",
                parsed.container,
                container
            );
            let prepared_slot = if parsed.container == save::Container::Slot {
                snapshot::decode_slot_state(&parsed.trailing)
                    .with_context(|| format!("{op}: `{relative}`"))?
                    .map(|slot| self.prepare_slot_scene(slot))
                    .transpose()
                    .with_context(|| format!("{op}: `{relative}`"))?
            } else {
                None
            };
            staged.push((relative, parsed, prepared_slot));
        }
        // Phase 2: install. Every container is valid here, so the install
        // loop has no fallible step; a duplicate name across containers takes
        // the last read (named slot, then `saveg.dat`, then `system.dat` — the
        // writer's own file order).
        let mut installed = 0usize;
        let mut slot_scene = None;
        for (relative, parsed, prepared_slot) in staged {
            if !parsed.frames.is_empty() {
                log::debug!(
                    target: "crysirror_artemis",
                    "{op}: `{relative}` carries {} script-position frame(s) ({}); the native \
                     cursor application is not established, the frames are read verbatim",
                    parsed.frames.len(),
                    parsed
                        .frames
                        .iter()
                        .map(|frame| frame.name.as_str())
                        .collect::<Vec<_>>()
                        .join(", ")
                );
            }
            if !parsed.trailing.is_empty() && prepared_slot.is_none() {
                log::debug!(
                    target: "crysirror_artemis",
                    "{op}: `{relative}` carries {} trailing byte(s); the native tail is not \
                     established and is not applied",
                    parsed.trailing.len()
                );
            }
            for (name, value) in &parsed.records {
                self.bindings.set_variable(name, value);
                installed += 1;
            }
            if let Some(prepared) = prepared_slot {
                slot_scene = Some(prepared);
            }
        }
        // A PC/retail `system.dat` carries a host-specific path in `s.savepath`;
        // keep it on `self.boot.save_path` so `Mount::Save` paths stay valid.
        self.bindings
            .set_variable("s.savepath", &self.boot.save_path);
        if let Some(prepared) = slot_scene {
            self.commit_slot_scene(prepared, host, tag)?;
        }
        Ok(installed)
    }

    fn load_save(&mut self, host: &mut dyn HostServices, tag: &Tag) -> Result<()> {
        tag.only(host_map::SAVE_ATTRIBUTES)?;
        let storage = host.storage(self.client).map_err(|error| {
            anyhow::anyhow!(
                "{}: tag `load`: the client Save capability is unavailable: {error}",
                tag.origin()
            )
        })?;
        let slot_file = tag
            .attr("file")
            .map(|file| save::file_name(&file).map(str::to_string))
            .transpose()?;
        let mut targets: Vec<(&str, save::Container, bool)> = Vec::with_capacity(3);
        if let Some(ref file) = slot_file {
            targets.push((file.as_str(), save::Container::Slot, true));
        }
        targets.push((save::GLOBAL_FILE, save::Container::Global, false));
        targets.push((save::SYSTEM_FILE, save::Container::System, false));
        let op = format!("{}: tag `load`", tag.origin());
        let installed = self.load_container_files(
            storage.as_ref(),
            &targets,
            &op,
            Some(host),
            Some(tag),
        )?;
        let file = tag.attr("file").map(|value| value.into_owned()).unwrap_or_default();
        // `onLoad` fires after the read (`0x1ce3d9`; `system/init.lua:219`
        // registers `restore`, whose comment reads ロード直後に呼ばれる).
        self.fire_event_with(EventSlot::Load, Some(&file))?;
        self.drain_host_requests()?;
        log::debug!(
            target: "crysirror_artemis",
            "loaded `{file}`: {installed} records"
        );
        Ok(())
    }

    fn load_font(&mut self, host: &mut dyn HostServices, tag: &Tag) -> Result<()> {
        tag.only(&["file", "name"])?;
        let file = tag.required_attr("file")?.to_string();
        let alias = tag
            .attr("name")
            .map(|value| value.into_owned())
            .unwrap_or_else(|| file.clone());
        let bytes = self.pack.open(&file).with_context(|| {
            format!(
                "{}: tag `fontinit`: the pack holds no `{file}`",
                tag.origin()
            )
        })?;
        let library = host
            .font_library(self.client)
            .with_context(|| format!("{}: tag `fontinit`", tag.origin()))?;
        let job = library
            .begin(FontLoadSpec {
                name: alias.clone(),
                source: FontLoadSource::Bytes(bytes.into()),
                face_index: 0,
            })
            .with_context(|| format!("{}: tag `fontinit` face `{alias}`", tag.origin()))?;
        self.pending_fonts.push(PendingFont {
            job,
            alias,
            face: false,
        });
        Ok(())
    }

    fn poll_audio(&mut self, host: &mut dyn HostServices) -> Result<()> {
        let mut index = 0;
        while index < self.pending_audio.len() {
            let pending = self.pending_audio[index].clone();
            let client = self.client;
            match pending.stage {
                Stage::Resource => {
                    let receipt = host.audio_resource_preparation(client, pending.ticket)?;
                    match receipt.phase {
                        AudioPreparePhase::Pending => {
                            index += 1;
                            continue;
                        }
                        AudioPreparePhase::Failed => {
                            let error = receipt
                                .error
                                .unwrap_or_else(|| "no error recorded".into());
                            // The cancelled receipt keeps its slot until
                            // released; a cancelled preparation needs no
                            // result.
                            host.release_audio_resource_preparation(client, pending.ticket)?;
                            // A later request on this channel replaced the
                            // play's preparation; the shared engine reports
                            // the replaced intent as this receipt
                            // (`channel_async.rs` "channel preparation
                            // superseded or stopped"). The native lets the
                            // newest request win and the replaced voice never
                            // starts, so the entry is dropped without an error.
                            if error.contains("superseded or stopped") {
                                log::debug!(
                                    target: "crysirror_artemis",
                                    "audio preparation on channel {} was superseded by a \
                                     later request; the replaced voice never starts",
                                    pending.channel
                                );
                                self.pending_audio.remove(index);
                                continue;
                            }
                            self.pending_audio.remove(index);
                            bail!(
                                "audio resource preparation failed on channel {}: {error}",
                                pending.channel
                            );
                        }
                        AudioPreparePhase::Ready => {
                            let Some(resource) = receipt.resource else {
                                // A later request on the same channel replaced
                                // this preparation; the shared engine reports
                                // the replaced voice as a Ready receipt with no
                                // handle. The native lets the newest request win
                                // and the replaced voice never starts.
                                let superseded = self
                                    .pending_audio
                                    .iter()
                                    .enumerate()
                                    .any(|(other, queued)| {
                                        other > index && queued.channel == pending.channel
                                    });
                                if superseded {
                                    log::debug!(
                                        target: "crysirror_artemis",
                                        "audio preparation on channel {} was replaced by a \
                                         later request; the stale receipt is dropped",
                                        pending.channel
                                    );
                                    self.pending_audio.remove(index);
                                    continue;
                                }
                                bail!(
                                    "audio resource ready without a handle on channel {}",
                                    pending.channel
                                );
                            };
                            host.release_audio_resource_preparation(client, pending.ticket)?;
                            let kept = resource;
                            let ticket = host.begin_audio(
                                client,
                                AudioRequest::PlayResource {
                                    channel: pending.channel,
                                    resource,
                                    parameters: pending.parameters.clone(),
                                },
                            )?;
                            self.pending_audio[index] = PendingAudio {
                                channel: pending.channel,
                                ticket,
                                stage: Stage::Voice,
                                parameters: pending.parameters,
                                deferred_pan: pending.deferred_pan,
                                deferred_gain: pending.deferred_gain,
                                resource: Some(kept),
                            };
                            index += 1;
                            continue;
                        }
                    }
                }
                Stage::Voice => {
                    let receipt = host.audio_preparation(client, pending.ticket)?;
                    match receipt.phase {
                        AudioPreparePhase::Pending => {
                            index += 1;
                            continue;
                        }
                        AudioPreparePhase::Failed => {
                            let error = receipt
                                .error
                                .unwrap_or_else(|| "no error recorded".into());
                            // The result is retained until released; release
                            // first so failed and dropped receipts do not eat
                            // the shared preparation capacity.
                            host.release_audio(client, pending.ticket)?;
                            if let Some(resource) = pending.resource {
                                host.release_audio_resource(client, resource)?;
                            }
                            // The same supersession receipt as the resource
                            // stage: the replaced play never starts.
                            if error.contains("superseded or stopped") {
                                log::debug!(
                                    target: "crysirror_artemis",
                                    "audio publication on channel {} was superseded by a \
                                     later request; the replaced voice never starts",
                                    pending.channel
                                );
                                self.pending_audio.remove(index);
                                continue;
                            }
                            self.pending_audio.remove(index);
                            bail!(
                                "audio publication failed on channel {}: {error}",
                                pending.channel
                            );
                        }
                        AudioPreparePhase::Ready => {
                            // A pan or fade that waited for this play applies
                            // to the voice the play just published, in the
                            // native order (play, then the control) — as the
                            // immediate control requests they are.
                            if let Some((pan, fade_ms)) = pending.deferred_pan {
                                host.submit_audio(
                                    client,
                                    AudioRequest::SetPan {
                                        channel: pending.channel,
                                        pan,
                                        fade_ms,
                                    },
                                )?;
                            }
                            // A fade that waited for this play ramps the voice
                            // the play just published, in the native order
                            // (play, then the amplitude ramp).
                            if let Some((gain, fade_ms)) = pending.deferred_gain {
                                host.submit_audio(
                                    client,
                                    AudioRequest::FadeGain {
                                        channel: pending.channel,
                                        gain,
                                        fade_ms,
                                        stop_after: false,
                                    },
                                )?;
                            }
                            // The published play's receipt is retained until
                            // released; release it here so repeated plays do
                            // not exhaust the shared preparation capacity
                            // (32 per owner). The prepared resource handle
                            // goes the same way: the live voice keeps its own
                            // lease, so the table (256 per client) only needs
                            // it until the publication lands.
                            host.release_audio(client, pending.ticket)?;
                            if let Some(resource) = pending.resource {
                                host.release_audio_resource(client, resource)?;
                            }
                            self.pending_audio.remove(index);
                        }
                    }
                }
            }
        }
        Ok(())
    }

    /// Polls the `takess`/`savess` captures and drops each ready product.
    ///
    /// The renderer keeps a capture's frame texture alive while a reader
    /// holds it; the native screenshot bitmap's consumers are not modelled,
    /// so the reader is released the moment
    /// the capture lands and the lease retires with the next frame.
    fn poll_captures(&mut self) -> Result<()> {
        let mut index = 0;
        while index < self.pending_captures.len() {
            let kind = self.pending_captures[index].0;
            match self.pending_captures[index].1.poll()? {
                ImageProcessState::Pending => index += 1,
                ImageProcessState::Failed(error) => {
                    self.pending_captures.remove(index);
                    bail!("{kind} capture failed: {error}");
                }
                ImageProcessState::Ready(image) => {
                    log::debug!(
                        target: "crysirror_artemis",
                        "{kind} capture ready ({}x{}); the native screenshot bitmap has no \
                         modelled consumer, so the frame lease is released",
                        image.size()[0],
                        image.size()[1]
                    );
                    self.pending_captures.remove(index);
                }
            }
        }
        Ok(())
    }

    fn poll_fonts(&mut self, host: &mut dyn HostServices) -> Result<()> {
        if self.pending_fonts.is_empty() {
            return Ok(());
        }
        let library = host.font_library(self.client)?;
        let mut index = 0;
        while index < self.pending_fonts.len() {
            let pending = self.pending_fonts[index].clone();
            match library.status(pending.job)? {
                crysirror_core::service::FontLoadState::Pending => index += 1,
                crysirror_core::service::FontLoadState::Ready(info) => {
                    self.fonts.insert(pending.alias, info.alias);
                    self.pending_fonts.remove(index);
                }
                crysirror_core::service::FontLoadState::Failed(error) => {
                    self.pending_fonts.remove(index);
                    bail!("font `{}` failed to load: {error}", pending.alias);
                }
            }
        }
        Ok(())
    }

    /// Applies a `var system="unixtime"` answer once the host clock worker
    /// produced it. The native body reads the clock synchronously
    /// (0x17a88f → 0x21d160) and writes the decimal seconds under `name`
    /// (`vtable+0x10` at 0x17a8a3); the shared sample is a worker dependency,
    /// so the write moves here and the step holds the stream until it lands.
    fn poll_pending_variable(&mut self) -> Result<()> {
        let Some(mut pending) = self.pending_variable.take() else {
            return Ok(());
        };
        match pending.query.poll()? {
            CivilTimeState::Pending => {
                self.pending_variable = Some(pending);
                Ok(())
            }
            CivilTimeState::Failed(error) => bail!(
                "{}: tag `var`: `system=\"unixtime\"` is unavailable: the host civil \
                 clock failed ({error})",
                pending.origin
            ),
            CivilTimeState::Ready(time) => {
                self.bindings
                    .set_variable(&pending.name, time.unix_ms.div_euclid(1000).to_string());
                Ok(())
            }
        }
    }

    /// The command table a `tags.<name>` handler receives.
    ///
    /// Element 1 is the tag name. A named attribute keeps its name; a bare
    /// word in `.iet` (`[loading off logo]`) is the positional argument at that
    /// slot, and the native readers key those `"0"`, `"1"`, … — `.asb` stores
    /// the same keys and `system/adv/func.lua` reads `p["0"]`/`p["1"]`.
    fn command_table(&mut self, tag: &Tag) -> Result<Value> {
        let command = self.lua.new_table();
        self.lua
            .table_mut(command)?
            .set_key(Key::Int(1), Value::str(&tag.name));
        let mut positional = 0usize;
        for (name, value) in &tag.attrs {
            match value {
                Some(value) => self.lua.set_field(command, name, Value::bytes(value))?,
                None => {
                    let key = positional.to_string();
                    positional += 1;
                    self.lua.set_field(command, &key, Value::str(name))?;
                }
            }
        }
        Ok(Value::Table(command))
    }

    fn run_lua_tag(&mut self, tag: Tag) -> Result<Option<VmYield>> {
        let Some(handler) = self.bindings.lua_tag(&self.lua, &tag.name) else {
            bail!(
                "{}: unknown tag `{}`: the native catalogue has no entry and the handler table \
                 installed by `e:setTagFilter` has no `{}` function",
                tag.origin(),
                tag.name,
                tag.name
            );
        };
        if !matches!(handler, Value::Function(_)) {
            bail!(
                "{}: unknown tag `{}`: the native catalogue has no entry and `tags.{}` is \
                 not a function",
                tag.origin(),
                tag.name,
                tag.name
            );
        }
        self.call_lua_tag(handler, &tag)?;
        Ok(None)
    }

    /// Calls one `tags.<name>` handler and reports whether it consumed the tag.
    ///
    /// The game's handlers are declared `function tags.<name>(e, param)`
    /// (`system/extend/script.lua`, 112 definitions) and return `1` for
    /// "handled" and `0` for "let the native handler run"
    /// (`system/adv/system.lua:248-304`: `tags.jump`/`tags.call` return 0
    /// unless `cond` suppresses the command, `tags.stop` returns 0 unless the
    /// skip must be cancelled). A handler that returns nothing (like
    /// `tags.wt`) counts as consumed: the script did its work.
    fn call_lua_tag(&mut self, handler: Value, tag: &Tag) -> Result<bool> {
        let command = self.command_table(tag)?;
        self.sync_host_state();
        let returned = self
            .lua
            .call(
                &handler,
                vec![self.bindings.object(), command],
                &mut self.bindings,
            )
            .with_context(|| {
                format!("{}: Lua handler `tags.{}` failed", tag.origin(), tag.name)
            })?;
        self.drain_host_requests()?;
        Ok(match returned.first() {
            Some(Value::Bool(value)) => *value,
            Some(Value::Int(value)) => *value != 0,
            Some(Value::Num(value)) => *value != 0.,
            _ => true,
        })
    }

    /// Bounded JSON diagnostics for the runtime's inspection surface.
    pub fn diagnostics(&self) -> Vec<u8> {
        let unlisted: serde_json::Map<String, serde_json::Value> = self
            .bindings
            .diagnostics()
            .iter()
            .map(|(name, count)| (name.clone(), serde_json::Value::from(*count)))
            .collect();
        let report = serde_json::json!({
            "engine": "artemis",
            "boot": self.boot.script,
            "canvas": self.boot.canvas,
            "fps": self.boot.fps,
            "labels": self.frames.last().map(|frame| frame.labels.keys().cloned().collect::<Vec<_>>()).unwrap_or_default(),
            "frame": self.frame,
            "queued": self.bindings.queued().len(),
            "layers": self.layers.keys().cloned().collect::<Vec<_>>(),
            "image_misses": self.image_misses.iter().cloned().collect::<Vec<_>>(),
            "active_video": self.active_video.as_ref().map(|video| video.entry()),
            "layer_videos": self.layer_videos.keys().cloned().collect::<Vec<_>>(),
            "active_transition": self.active_transition.is_some(),
            "pending_audio": self.pending_audio.len(),
            "fonts": self.fonts.keys().cloned().collect::<Vec<_>>(),
            "unlisted_methods": unlisted,
        });
        serde_json::to_vec(&report).unwrap_or_default()
    }
}

// ---- session snapshot conversions ------------------------------------------

/// Maps a shared mount to the snapshot's one-byte code.
fn mount_code(mount: Mount) -> u8 {
    match mount {
        Mount::Asset => 0,
        Mount::Save => 1,
        Mount::Cache => 2,
    }
}

fn mount_from_code(code: u8) -> Result<Mount> {
    Ok(match code {
        0 => Mount::Asset,
        1 => Mount::Save,
        2 => Mount::Cache,
        other => bail!("artemis snapshot carries mount code {other}, not 0..=2"),
    })
}

fn rect_save(rect: Rect) -> Result<[i32; 4]> {
    Ok([
        rect.x,
        rect.y,
        i32::try_from(rect.width).context("artemis snapshot rect width")?,
        i32::try_from(rect.height).context("artemis snapshot rect height")?,
    ])
}

fn rect_load(value: [i32; 4]) -> Result<Rect> {
    let [x, y, width, height] = value;
    ensure!(
        width >= 0 && height >= 0,
        "artemis snapshot rect {width}x{height} is negative"
    );
    Ok(Rect {
        x,
        y,
        width: width as u32,
        height: height as u32,
    })
}

fn visual_save(visual: &Visual) -> Result<snapshot::VisualSave> {
    Ok(match visual {
        Visual::Text(run) => snapshot::VisualSave::Text {
            text: run.text.clone(),
            font: run.font.clone(),
            size_px: run.size_px,
            bounds: rect_save(run.bounds)?,
            color: run.color.0,
            layout_profile: run.layout_profile.clone(),
        },
        Visual::Sprite(sprite) => snapshot::VisualSave::Sprite {
            mount: mount_code(sprite.asset.mount()),
            asset: sprite.asset.relative().to_string(),
            bounds: rect_save(sprite.bounds)?,
            tint: sprite.tint.0,
        },
    })
}

fn visual_load(saved: snapshot::VisualSave) -> Result<Visual> {
    Ok(match saved {
        snapshot::VisualSave::Text {
            text,
            font,
            size_px,
            bounds,
            color,
            layout_profile,
        } => Visual::Text(TextRun {
            text,
            font,
            size_px,
            bounds: rect_load(bounds)?,
            color: Color(color),
            layout_profile,
        }),
        snapshot::VisualSave::Sprite {
            mount,
            asset,
            bounds,
            tint,
        } => Visual::Sprite(Sprite {
            asset: VfsPath::new(mount_from_code(mount)?, &asset)?,
            bounds: rect_load(bounds)?,
            tint: Color(tint),
        }),
    })
}

struct PreparedSlotScene {
    layers: BTreeMap<String, Layer>,
    layer_aliases: BTreeMap<String, String>,
    image_misses: BTreeSet<String>,
    next_layer_handle: u32,
    next_layer_z: i32,
    ruby: Option<OpenRuby>,
    sliders: BTreeMap<String, Slider>,
    backlog_layer: Option<String>,
    font_stacks: BTreeMap<String, Vec<BTreeMap<String, String>>>,
    default_font: BTreeMap<String, String>,
    links: BTreeMap<String, Vec<TextLink>>,
    open_link: Option<OpenLink>,
    links_enabled: bool,
    message_layer: Option<String>,
    message_layers: Vec<String>,
    message_layer_modes: BTreeMap<String, i32>,
    message_transitions: BTreeMap<String, MessageTransitions>,
    backlog_transitions: BacklogTransitions,
    message_layouts: BTreeMap<String, MessageLayoutSpec>,
    glyphs: BTreeMap<String, GlyphRecord>,
    animations: BTreeMap<String, Animation>,
    layer_events: BTreeMap<(host_map::NativeEvent, String), LayerEvent>,
    detached_sheets: BTreeMap<String, PropertySheet>,
    text_container_records: BTreeMap<String, PropertySheet>,
    tweens: Vec<Tween>,
    tween_set: bool,
    deferred_tweens: Vec<Tween>,
    omit_blank_line: bool,
}

fn node_save(node: &VisualNode) -> Result<snapshot::NodeSave> {
    Ok(snapshot::NodeSave {
        z: node.z,
        visual: visual_save(&node.visual)?,
    })
}

fn layer_save(layer: &Layer) -> Result<snapshot::LayerSave> {
    Ok(snapshot::LayerSave {
        handle: layer.handle,
        z: layer.z,
        node: layer.node.as_ref().map(node_save).transpose()?,
        properties: layer.properties.clone(),
        text: layer.text.clone(),
    })
}

fn decode_layers_map(
    items: impl IntoIterator<Item = (String, snapshot::LayerSave, Option<[u32; 2]>)>,
    what: &str,
) -> Result<BTreeMap<String, Layer>> {
    let mut layers = BTreeMap::new();
    for (key, saved, natural_size) in items {
        let mut layer = layer_from_save(saved)?;
        if natural_size.is_some() {
            layer.natural_size = natural_size;
        }
        ensure!(
            layers.insert(key.clone(), layer).is_none(),
            "{what} carries layer `{key}` twice"
        );
    }
    Ok(layers)
}

fn decode_message_transitions_map(
    items: &BTreeMap<String, snapshot::MessageTransitionsSave>,
    what: &str,
) -> Result<BTreeMap<String, MessageTransitions>> {
    let mut message_transitions = BTreeMap::new();
    for (id, saved) in items {
        ensure!(
            message_transitions
                .insert(id.clone(), message_transitions_from_save(saved)?)
                .is_none(),
            "{what} carries message transitions for `{id}` twice"
        );
    }
    Ok(message_transitions)
}

fn decode_layer_events_map(
    items: impl IntoIterator<Item = (host_map::NativeEvent, String, LayerEvent)>,
    what: &str,
) -> Result<BTreeMap<(host_map::NativeEvent, String), LayerEvent>> {
    let mut layer_events = BTreeMap::new();
    for (event, id, record) in items {
        ensure!(
            layer_events
                .insert((event, id.clone()), record)
                .is_none(),
            "{what} carries layer event ({event:?}, `{id}`) twice"
        );
    }
    Ok(layer_events)
}

fn layer_from_save(saved: snapshot::LayerSave) -> Result<Layer> {
    let node = match saved.node {
        Some(node) => Some(VisualNode {
            z: node.z,
            visual: visual_load(node.visual)?,
        }),
        None => None,
    };
    let (source_file, natural_size) = match &node {
        Some(VisualNode {
            visual: Visual::Sprite(sprite),
            ..
        }) => (
            Some(sprite.asset.relative().to_string()),
            Some([sprite.bounds.width, sprite.bounds.height]),
        ),
        _ => (None, None),
    };
    Ok(Layer {
        handle: saved.handle,
        z: saved.z,
        shown: node.is_some(),
        node,
        properties: saved.properties,
        text: saved.text,
        source_file,
        natural_size,
    })
}

fn scene_tween_save(tween: &SceneTween) -> snapshot::SceneTweenSave {
    snapshot::SceneTweenSave {
        param: tween.param,
        entire: tween.entire,
        ease: tween.ease.to_string(),
        diff: tween.diff,
        time: tween.time,
        delay: tween.delay,
        random_delay: tween.random_delay,
    }
}

fn scene_tween_from_save(saved: &snapshot::SceneTweenSave) -> Result<SceneTween> {
    let mut ease = None;
    for name in host_map::SCETWEEN_EASES {
        if *name == saved.ease.as_str() {
            ease = Some(*name);
            break;
        }
    }
    let ease = ease.with_context(|| {
        format!(
            "artemis snapshot carries scetween ease `{}`; the handler's names are {:?}",
            saved.ease,
            host_map::SCETWEEN_EASES
        )
    })?;
    Ok(SceneTween {
        param: saved.param,
        entire: saved.entire,
        ease,
        diff: saved.diff,
        time: saved.time,
        delay: saved.delay,
        random_delay: saved.random_delay,
    })
}

fn message_transitions_save(transitions: &MessageTransitions) -> snapshot::MessageTransitionsSave {
    snapshot::MessageTransitionsSave {
        enter: transitions.enter.iter().map(scene_tween_save).collect(),
        exit: transitions.exit.iter().map(scene_tween_save).collect(),
        show: transitions.show.iter().map(scene_tween_save).collect(),
        hide: transitions.hide.iter().map(scene_tween_save).collect(),
    }
}

fn message_transitions_from_save(
    saved: &snapshot::MessageTransitionsSave,
) -> Result<MessageTransitions> {
    Ok(MessageTransitions {
        enter: saved
            .enter
            .iter()
            .map(scene_tween_from_save)
            .collect::<Result<Vec<_>>>()?,
        exit: saved
            .exit
            .iter()
            .map(scene_tween_from_save)
            .collect::<Result<Vec<_>>>()?,
        show: saved
            .show
            .iter()
            .map(scene_tween_from_save)
            .collect::<Result<Vec<_>>>()?,
        hide: saved
            .hide
            .iter()
            .map(scene_tween_from_save)
            .collect::<Result<Vec<_>>>()?,
    })
}

fn backlog_transitions_save(
    transitions: &BacklogTransitions,
) -> snapshot::BacklogTransitionsSave {
    snapshot::BacklogTransitionsSave {
        down_in: transitions.down_in.iter().map(scene_tween_save).collect(),
        down_out: transitions.down_out.iter().map(scene_tween_save).collect(),
        up_in: transitions.up_in.iter().map(scene_tween_save).collect(),
        up_out: transitions.up_out.iter().map(scene_tween_save).collect(),
    }
}

fn backlog_transitions_from_save(
    saved: &snapshot::BacklogTransitionsSave,
) -> Result<BacklogTransitions> {
    Ok(BacklogTransitions {
        down_in: saved
            .down_in
            .iter()
            .map(scene_tween_from_save)
            .collect::<Result<Vec<_>>>()?,
        down_out: saved
            .down_out
            .iter()
            .map(scene_tween_from_save)
            .collect::<Result<Vec<_>>>()?,
        up_in: saved
            .up_in
            .iter()
            .map(scene_tween_from_save)
            .collect::<Result<Vec<_>>>()?,
        up_out: saved
            .up_out
            .iter()
            .map(scene_tween_from_save)
            .collect::<Result<Vec<_>>>()?,
    })
}

fn sample_animation_frame(anim: &Animation, now: u64) -> Option<usize> {
    if anim.frames.is_empty() {
        return None;
    }
    let elapsed = now.saturating_sub(anim.start_ms);
    let total = anim
        .finish_ms
        .filter(|&end| end > 0)
        .unwrap_or_else(|| anim.frames.last().map(|frame| frame.time_ms).unwrap_or(0));
    let sample_ms = if total == 0 {
        0
    } else if anim.loop_count < 0 {
        elapsed % total
    } else if anim.loop_count == 0 {
        if elapsed >= total {
            return Some(anim.frames.len() - 1);
        }
        elapsed
    } else {
        let repeats = u64::try_from(anim.loop_count).unwrap_or(0).saturating_add(1);
        let span = total.saturating_mul(repeats);
        if elapsed >= span {
            return Some(anim.frames.len() - 1);
        }
        elapsed % total
    };
    let mut best_idx = 0usize;
    let mut best_time = 0u64;
    for (idx, frame) in anim.frames.iter().enumerate() {
        if frame.time_ms <= sample_ms && frame.time_ms >= best_time {
            best_idx = idx;
            best_time = frame.time_ms;
        }
    }
    Some(best_idx)
}

fn poll_image_job(
    job: &mut Option<ImageJob>,
    label: &str,
) -> Result<Option<Arc<dyn ImageResource>>> {
    let Some(running) = job.as_mut() else {
        return Ok(None);
    };
    match running.poll().with_context(|| format!("{label}: poll image job"))? {
        ImageProcessState::Pending => Ok(None),
        ImageProcessState::Ready(image) => {
            *job = None;
            Ok(Some(image))
        }
        ImageProcessState::Failed(error) => {
            *job = None;
            bail!("{label}: image worker failed: {error}");
        }
    }
}

fn fallback_black_image(client: ClientId) -> Result<Arc<dyn ImageResource>> {
    let rgba: Arc<[u8]> = Arc::from([0u8, 0, 0, 255]);
    let image = RgbaImage::new(client, [1, 1], rgba)
        .map_err(|error| anyhow::anyhow!("fallback black image: {error}"))?;
    Ok(Arc::new(image))
}

fn parse_vague(raw: &str) -> u32 {
    raw.trim().parse::<i64>().unwrap_or(0).clamp(0, 255) as u32
}

fn materialize_animation_pixels(
    src_size: [u32; 2],
    src_rgba: &[u8],
    clip: Option<[i32; 4]>,
    mask: Option<([u32; 2], &[u8])>,
) -> Result<([u32; 2], Vec<u8>)> {
    let [sw, sh] = src_size;
    ensure!(sw > 0 && sh > 0, "anime source image has zero extent");
    let expected_src = (sw as usize)
        .checked_mul(sh as usize)
        .and_then(|n| n.checked_mul(4))
        .context("anime source image size overflow")?;
    ensure!(
        src_rgba.len() == expected_src,
        "anime source RGBA length {} != expected {expected_src}",
        src_rgba.len()
    );

    let (dw, dh, mut out) = match clip {
        Some([cx, cy, cw, ch]) => {
            ensure!(cw > 0 && ch > 0, "anime clip extent must be positive");
            let dw = cw as u32;
            let dh = ch as u32;
            let len = (dw as usize)
                .checked_mul(dh as usize)
                .and_then(|n| n.checked_mul(4))
                .context("anime cropped RGBA size overflow")?;
            let mut buf = vec![0u8; len];
            for dy in 0..dh {
                let sy = cy + dy as i32;
                if sy < 0 || sy >= sh as i32 {
                    continue;
                }
                for dx in 0..dw {
                    let sx = cx + dx as i32;
                    if sx < 0 || sx >= sw as i32 {
                        continue;
                    }
                    let src_off = ((sy as usize) * (sw as usize) + (sx as usize)) * 4;
                    let dst_off = ((dy as usize) * (dw as usize) + (dx as usize)) * 4;
                    buf[dst_off..dst_off + 4].copy_from_slice(&src_rgba[src_off..src_off + 4]);
                }
            }
            (dw, dh, buf)
        }
        None => (sw, sh, src_rgba.to_vec()),
    };

    if let Some(([mw, mh], mask_rgba)) = mask {
        ensure!(mw > 0 && mh > 0, "anime mask image has zero extent");
        let expected_mask = (mw as usize)
            .checked_mul(mh as usize)
            .and_then(|n| n.checked_mul(4))
            .context("anime mask image size overflow")?;
        ensure!(
            mask_rgba.len() == expected_mask,
            "anime mask RGBA length {} != expected {expected_mask}",
            mask_rgba.len()
        );
        for dy in 0..dh {
            let my = ((u64::from(dy) * u64::from(mh)) / u64::from(dh)) as usize;
            for dx in 0..dw {
                let mx = ((u64::from(dx) * u64::from(mw)) / u64::from(dw)) as usize;
                let mp = &mask_rgba[(my * (mw as usize) + mx) * 4..];
                let lum = (77 * u16::from(mp[0]) + 150 * u16::from(mp[1]) + 29 * u16::from(mp[2]))
                    >> 8;
                let dst_off = ((dy as usize) * (dw as usize) + (dx as usize)) * 4;
                out[dst_off + 3] = ((u16::from(out[dst_off + 3]) * lum.min(255)) / 255) as u8;
            }
        }
    }

    Ok(([dw, dh], out))
}

fn composite_rule_frame(
    old_img: &dyn ImageResource,
    rule_img: &dyn ImageResource,
    progress: f64,
    feather: u32,
) -> Result<([u32; 2], Vec<u8>)> {
    let [ow, oh] = old_img.size();
    let [rw, rh] = rule_img.size();
    ensure!(
        ow > 0 && oh > 0 && rw > 0 && rh > 0,
        "trans rule composite requires non-zero frame and rule sizes"
    );
    let old_rgba = old_img.rgba();
    let rule_rgba = rule_img.rgba();
    let expected_old = (ow as usize)
        .checked_mul(oh as usize)
        .and_then(|n| n.checked_mul(4))
        .context("trans old frame size overflow")?;
    let expected_rule = (rw as usize)
        .checked_mul(rh as usize)
        .and_then(|n| n.checked_mul(4))
        .context("trans rule image size overflow")?;
    ensure!(
        old_rgba.len() == expected_old && rule_rgba.len() == expected_rule,
        "trans rule RGBA buffer mismatch"
    );

    let (out_w, out_h) = if ow == 1 && oh == 1 && (rw > 1 || rh > 1) {
        (rw, rh)
    } else {
        (ow, oh)
    };
    let out_len = (out_w as usize)
        .checked_mul(out_h as usize)
        .and_then(|n| n.checked_mul(4))
        .context("trans output buffer overflow")?;
    let mut out = vec![0u8; out_len];

    let v = f64::from(feather.min(255));
    let threshold = progress.clamp(0.0, 1.0) * (255.0 + v);

    for y in 0..out_h {
        let oy = ((u64::from(y) * u64::from(oh)) / u64::from(out_h)) as usize;
        let ry = ((u64::from(y) * u64::from(rh)) / u64::from(out_h)) as usize;
        for x in 0..out_w {
            let ox = ((u64::from(x) * u64::from(ow)) / u64::from(out_w)) as usize;
            let rx = ((u64::from(x) * u64::from(rw)) / u64::from(out_w)) as usize;
            let op = &old_rgba[(oy * (ow as usize) + ox) * 4..];
            let rp = &rule_rgba[(ry * (rw as usize) + rx) * 4..];
            let lum =
                ((77 * u16::from(rp[0]) + 150 * u16::from(rp[1]) + 29 * u16::from(rp[2])) >> 8)
                    .min(255) as f64;
            let mask_alpha = if v <= 0.0 {
                if lum < threshold && progress > 0.0 {
                    0u8
                } else {
                    255u8
                }
            } else if lum <= threshold - v {
                0u8
            } else if lum >= threshold {
                255u8
            } else {
                (((lum - (threshold - v)) / v) * 255.0)
                    .round()
                    .clamp(0.0, 255.0) as u8
            };
            let dst_off = ((y as usize) * (out_w as usize) + (x as usize)) * 4;
            out[dst_off] = op[0];
            out[dst_off + 1] = op[1];
            out[dst_off + 2] = op[2];
            out[dst_off + 3] = ((u16::from(op[3]) * u16::from(mask_alpha)) / 255) as u8;
        }
    }
    Ok(([out_w, out_h], out))
}

#[cfg(test)]
mod playable_loop_tests {
    use super::*;
    use crysirror_core::path::Mount;
    use crysirror_core::service::{
        buttons, ClientStorage, FileSystem, HostServices, InputFrame, MediaAudioClock, MediaFrame,
        MediaInfo, MediaPhase, MediaRequest, MediaSourceOptions, StorageMetadata,
    };
    use crysirror_core::state::ClientId;
    use crysirror_core::vm::VmYield;
    use std::sync::{Arc, Mutex};

    const CLIENT: ClientId = ClientId(9);

    const SYSTEM_INI: &str = "[WINDOWS]\nWIDTH = 1280\nHEIGHT = 720\nFPS = 60\n\
                              BOOT = system/first.iet\nSAVEPATH = savedata\n";

    fn build_volume(entries: &[(&str, &[u8])]) -> Vec<u8> {
        let count = entries.len();
        let records: usize = entries.iter().map(|(name, _)| 16 + name.len()).sum();
        let auxiliary = (count + 1) * 8 + 8;
        let index_size = 4 + records + auxiliary;
        let data_start = 7 + index_size;
        let mut offsets = Vec::with_capacity(count);
        let mut position = data_start;
        for (_, body) in entries {
            offsets.push(position);
            position += body.len();
        }
        let mut index = Vec::with_capacity(index_size);
        index.extend_from_slice(&(count as u32).to_le_bytes());
        for ((name, body), offset) in entries.iter().zip(&offsets) {
            index.extend_from_slice(&(name.len() as u32).to_le_bytes());
            index.extend_from_slice(name.as_bytes());
            index.extend_from_slice(&0u32.to_le_bytes());
            index.extend_from_slice(&(*offset as u32).to_le_bytes());
            index.extend_from_slice(&(body.len() as u32).to_le_bytes());
        }
        index.resize(index_size, 0);
        let pad = crate::pfs::derive_pad(&index);
        let mut volume = Vec::new();
        volume.extend_from_slice(b"pf8");
        volume.extend_from_slice(&(index_size as u32).to_le_bytes());
        volume.extend_from_slice(&index);
        for (_, body) in entries {
            for (position, byte) in body.iter().enumerate() {
                volume.push(byte ^ pad[position % 20]);
            }
        }
        volume
    }

    fn boot_script(script: &str, extra: &[(&str, &[u8])]) -> (tempfile::TempDir, Machine) {
        let dir = tempfile::tempdir().expect("tempdir");
        let mut owned: Vec<(&str, Vec<u8>)> = vec![
            ("system.ini", SYSTEM_INI.as_bytes().to_vec()),
            ("system/first.iet", script.as_bytes().to_vec()),
        ];
        for (name, body) in extra {
            owned.push((name, body.to_vec()));
        }
        let borrowed: Vec<(&str, &[u8])> = owned
            .iter()
            .map(|(name, body)| (*name, body.as_slice()))
            .collect();
        let volume = build_volume(&borrowed);
        std::fs::write(dir.path().join("root.pfs"), volume).expect("pf8 write");
        let pack = crate::pfs::mount(dir.path()).expect("synthetic pack mounts");
        let machine = Machine::boot(CLIENT, pack).expect("synthetic boot");
        (dir, machine)
    }

    #[derive(Default)]
    struct MemoryStorage {
        files: Mutex<Vec<(String, Vec<u8>)>>,
    }

    impl ClientStorage for MemoryStorage {
        fn metadata(
            &self,
            _: Mount,
            relative: &str,
        ) -> crysirror_core::Result<Option<StorageMetadata>> {
            let files = self.files.lock().unwrap();
            Ok(files
                .iter()
                .find(|(path, _)| path == relative)
                .map(|(_, bytes)| StorageMetadata {
                    is_directory: false,
                    size: Some(bytes.len() as u64),
                    created_ms: None,
                    modified_ms: None,
                    accessed_ms: None,
                }))
        }
        fn read(&self, path: &VfsPath) -> crysirror_core::Result<Vec<u8>> {
            let files = self.files.lock().unwrap();
            files
                .iter()
                .find(|(name, _)| name == path.relative())
                .map(|(_, bytes)| bytes.clone())
                .ok_or(crysirror_core::Error::NotFound)
        }
        fn write_atomic(&self, path: &VfsPath, data: &[u8]) -> crysirror_core::Result<()> {
            self.files
                .lock()
                .unwrap()
                .push((path.relative().to_string(), data.to_vec()));
            Ok(())
        }
        fn remove(&self, _: &VfsPath) -> crysirror_core::Result<()> {
            Err(crysirror_core::Error::ReadOnly)
        }
        fn list(&self, _: Mount, _: &str) -> crysirror_core::Result<Vec<String>> {
            Ok(Vec::new())
        }
    }

    #[derive(Default)]
    struct TestHost {
        clock: std::cell::Cell<u64>,
        step_ms: std::cell::Cell<u64>,
        visuals: Mutex<BTreeMap<u32, (i32, String, [i32; 4])>>,
        removed: Mutex<Vec<u32>>,
        media_options: Mutex<Option<MediaSourceOptions>>,
        media_removed: Mutex<bool>,
        media_playing: Mutex<bool>,
        media_size: Mutex<Option<[u32; 2]>>,
        storage: Arc<MemoryStorage>,
    }

    impl TestHost {
        fn new() -> Self {
            Self {
                media_playing: Mutex::new(true),
                ..Self::default()
            }
        }
    }

    impl FileSystem for TestHost {
        fn read(&mut self, _: ClientId, _: &VfsPath) -> crysirror_core::Result<Vec<u8>> {
            Err(crysirror_core::Error::Unsupported("test file read"))
        }
        fn write_atomic(
            &mut self,
            _: ClientId,
            _: &VfsPath,
            _: &[u8],
        ) -> crysirror_core::Result<()> {
            Err(crysirror_core::Error::ReadOnly)
        }
    }

    impl HostServices for TestHost {
        fn submit(
            &mut self,
            _: ClientId,
            commands: &[Command],
        ) -> crysirror_core::Result<()> {
            for command in commands {
                match command {
                    Command::PutVisual { id, node } => {
                        if let Visual::Sprite(sprite) = &node.visual {
                            self.visuals.lock().unwrap().insert(
                                *id,
                                (
                                    node.z,
                                    sprite.asset.relative().to_string(),
                                    [
                                        sprite.bounds.x,
                                        sprite.bounds.y,
                                        sprite.bounds.width as i32,
                                        sprite.bounds.height as i32,
                                    ],
                                ),
                            );
                        }
                    }
                    Command::RemoveVisual { id } => {
                        self.visuals.lock().unwrap().remove(id);
                        self.removed.lock().unwrap().push(*id);
                    }
                    _ => {}
                }
            }
            Ok(())
        }
        fn now_ms(&self) -> u64 {
            let now = self.clock.get();
            self.clock.set(now + self.step_ms.get());
            now
        }
        fn storage(&mut self, _: ClientId) -> crysirror_core::Result<Arc<dyn ClientStorage>> {
            Ok(self.storage.clone())
        }
        fn media_reader(
            &mut self,
            _: ClientId,
            id: u32,
            source: Arc<dyn crysirror_core::service::AssetReader>,
            options: MediaSourceOptions,
        ) -> crysirror_core::Result<VfsPath> {
            let _ = source.len()?;
            *self.media_options.lock().unwrap() = Some(options);
            VfsPath::new(Mount::Asset, &format!("__media/{id}"))
        }
        fn media_request(
            &mut self,
            _: ClientId,
            request: MediaRequest,
        ) -> crysirror_core::Result<VfsPath> {
            if let MediaRequest::Remove { .. } = request {
                *self.media_removed.lock().unwrap() = true;
            }
            VfsPath::new(Mount::Asset, "__media/0")
        }
        fn media_info(&self, _: ClientId, _: u32) -> crysirror_core::Result<MediaInfo> {
            let playing = *self.media_playing.lock().unwrap();
            Ok(MediaInfo {
                phase: if playing {
                    MediaPhase::Playing
                } else {
                    MediaPhase::Ended
                },
                position_ms: 0,
                published_frames: 0,
                paused: false,
                frame_ms: 0,
                size: *self.media_size.lock().unwrap(),
                duration_ms: None,
            })
        }
        fn media_frame(
            &self,
            _: ClientId,
            _: u32,
        ) -> crysirror_core::Result<Option<MediaFrame>> {
            Ok(None)
        }
        fn media_audio_clock(
            &self,
            _: ClientId,
            _: u32,
        ) -> crysirror_core::Result<MediaAudioClock> {
            Ok(MediaAudioClock::Inactive)
        }
    }

    fn flag(machine: &Machine, name: &str) -> bool {
        match machine.global(name) {
            crysirror_lua::Value::Bool(value) => value,
            crysirror_lua::Value::Int(value) => value != 0,
            crysirror_lua::Value::Num(value) => value != 0.,
            _ => false,
        }
    }

    fn counter(machine: &Machine, name: &str) -> i64 {
        match machine.global(name) {
            crysirror_lua::Value::Num(value) => value as i64,
            other => panic!("{name} is not a number: {other:?}"),
        }
    }

    const FRAMEWORK_CLICK: &str = "*top\n\
[lua]\n\
function boot(engine)\n\
\te = engine\n\
\tflg = {}\n\
\te:setEventHandler{ onEnterFrame = \"vsync\" }\n\
\te:tag{\"setonpush\", key=\"13\", handler=\"calllua\", [\"function\"]=\"on_click\"}\n\
end\n\
function on_click(e, p)\n\
\tflg.exclick = 124\n\
end\n\
function vsync()\n\
\tif flg.exclick then\n\
\t\te:overrideKey{ status=0 }\n\
\t\te:overrideKey{ key=124, status=32 }\n\
\t\tflg.exclick = nil\n\
\tend\n\
end\n\
first = 0\n\
second = 0\n\
[/lua]\n\
[calllua function=\"boot\"]\n\
[@]\n\
[lua]\nfirst = 1\n[/lua]\n\
[@]\n\
[lua]\nsecond = 1\n[/lua]\n\
[stop]\n";

    fn press(bit: u64) -> InputFrame {
        InputFrame {
            buttons_down: bit,
            buttons_pressed: bit,
            ..Default::default()
        }
    }

    /// One physical press (down edge + release on the following frame)
    /// advances exactly one `@` line, across the framework's next-frame
    /// `e:overrideKey{key=124, status=32}` echo.
    #[test]
    fn artemis_press_advances_exactly_one_line() {
        let (_dir, mut machine) = boot_script(FRAMEWORK_CLICK, &[]);
        let mut host = TestHost::new();

        assert_eq!(
            machine.step(&mut host, InputFrame::default(), 256).unwrap(),
            VmYield::WaitForInput
        );
        assert!(machine.click_wait, "boot did not park at the first @");
        assert_eq!(counter(&machine, "first"), 0);
        assert_eq!(counter(&machine, "second"), 0);

        let pressed = machine.step(&mut host, press(buttons::ENTER), 256).unwrap();
        assert_eq!(pressed, VmYield::WaitForInput);
        assert_eq!(counter(&machine, "first"), 1, "press did not advance the first line");
        assert_eq!(counter(&machine, "second"), 0, "one press advanced two lines");
        assert!(machine.click_wait, "the second @ is parked");

        // Release frame: `vsync` writes overrideKey{key=124, status=32} for the
        // press that already consumed line 1; it is an echo and must not
        // consume the next `@`.
        let release = machine.step(&mut host, InputFrame::default(), 256).unwrap();
        assert_eq!(release, VmYield::WaitForInput);
        assert_eq!(counter(&machine, "second"), 0, "the release frame advanced a second line");
        assert!(machine.click_wait, "the echo released the second @");

        // A second physical press advances the second line exactly once.
        let second_press = machine.step(&mut host, press(buttons::ENTER), 256).unwrap();
        assert_eq!(second_press, VmYield::WaitForInput);
        assert_eq!(counter(&machine, "second"), 1);
        assert!(machine.halted());
    }

    /// Negative anchor: the release frame after a consumed press advances
    /// nothing, and an override push with no physical press still releases
    /// exactly one wait (the suppression is the press echo, not all pushes).
    #[test]
    fn artemis_press_release_does_not_advance_a_second_line() {
        let (_dir, mut machine) = boot_script(FRAMEWORK_CLICK, &[]);
        let mut host = TestHost::new();
        machine.step(&mut host, InputFrame::default(), 256).unwrap();
        machine.step(&mut host, InputFrame::default(), 256).unwrap();
        assert!(machine.click_wait);
        machine.step(&mut host, press(buttons::ENTER), 256).unwrap();
        assert_eq!(counter(&machine, "first"), 1);
        assert_eq!(counter(&machine, "second"), 0);

        for _ in 0..4 {
            let idle = machine.step(&mut host, InputFrame::default(), 256).unwrap();
            assert_eq!(idle, VmYield::WaitForInput);
            assert_eq!(
                counter(&machine, "second"),
                0,
                "an idle/release frame advanced the line behind the echo"
            );
            assert!(machine.click_wait);
        }

        // Without a preceding physical press, a framework-synthesised push
        // releases one wait (the pure override path).
        const OVERRIDE_ONLY: &str = "*top\n\
[lua]\n\
function boot(engine)\n\
\te = engine\n\
\te:setEventHandler{ onEnterFrame = \"tick\" }\n\
end\n\
function tick()\n\
\te:overrideKey{ key=124, status=32 }\n\
end\n\
first = 0\n\
second = 0\n\
[/lua]\n\
[calllua function=\"boot\"]\n\
[@]\n\
[lua]\nfirst = 1\n[/lua]\n\
[@]\n\
[lua]\nsecond = 1\n[/lua]\n\
[stop]\n";
        let (_dir2, mut override_machine) = boot_script(OVERRIDE_ONLY, &[]);
        let mut override_host = TestHost::new();
        assert_eq!(
            override_machine
                .step(&mut override_host, InputFrame::default(), 256)
                .unwrap(),
            VmYield::WaitForInput
        );
        assert_eq!(counter(&override_machine, "first"), 0);
        assert!(override_machine.click_wait);
        // Step 2: onEnterFrame writes overrideKey{status=32}; one @ releases.
        assert_eq!(
            override_machine
                .step(&mut override_host, InputFrame::default(), 256)
                .unwrap(),
            VmYield::WaitForInput
        );
        assert_eq!(counter(&override_machine, "first"), 1, "override push did not release the first @");
        assert_eq!(counter(&override_machine, "second"), 0);
        // Step 3: the next frame's push releases the second @ to [stop].
        assert_eq!(
            override_machine
                .step(&mut override_host, InputFrame::default(), 256)
                .unwrap(),
            VmYield::WaitForInput
        );
        assert!(override_machine.halted());
        assert_eq!(counter(&override_machine, "second"), 1);
    }

    const NIGHT_VIDEO: &str = "*top\n\
[lua]\n\
function boot(engine) e = engine end\n\
removed = 0\n\
[/lua]\n\
[calllua function=\"boot\"]\n\
[video id=\"1.0.1.bg.1.m.a\" file=\"movie/mev46a.ogv\" loop=\"1\"]\n\
[lyprop id=\"1.0.1.bg.1.m\" left=\"-397\" top=\"-196\"]\n\
[@]\n\
[lydel id=\"1.0.1.bg.1\"]\n\
[lua]\nremoved = 1\n[/lua]\n\
[stop]\n";

    /// The night scene's `bg … movie="1"` path (`system/extend/image_bg.lua`
    /// `ogv_play` → `tag{"video", id=…}`) plays layer-bound without stalling
    /// the script and stops with its layer subtree.
    #[test]
    fn artemis_night_video_layer_plays_without_stalling() {
        let (_dir, mut machine) =
            boot_script(NIGHT_VIDEO, &[("movie/mev46a.ogv", b"OggS\x00\x02night")]);
        let mut host = TestHost::new();
        *host.media_size.lock().unwrap() = Some([2074, 1112]);

        assert_eq!(
            machine.step(&mut host, InputFrame::default(), 256).unwrap(),
            VmYield::WaitForInput,
            "the layer video held the stream instead of continuing to the @ wait"
        );
        assert_eq!(
            machine.layer_videos.keys().cloned().collect::<Vec<_>>(),
            vec!["1.0.1.bg.1.m.a".to_string()],
            "the video did not attach to the layer id"
        );
        assert!(flag(&machine, "removed") == false);
        assert!(machine.click_wait);
        assert!(machine.active_video().is_none(), "layer video became the blocking cutscene");
        let handle = machine.layers.get("1.0.1.bg.1.m.a").expect("video layer").handle;
        let visual = host
            .visuals
            .lock()
            .unwrap()
            .get(&handle)
            .cloned()
            .expect("layer video visual published");
        assert_eq!(visual.1, "__media/0");
        assert_eq!(visual.2, [-397, -196, 2074, 1112], "layer origin/size not applied");
        assert!(visual.0 < i32::MAX, "layer video drew above the whole scene");
        assert!(host
            .media_options
            .lock()
            .unwrap()
            .as_ref()
            .unwrap()
            .looping);

        // Poll frame while parked: the clip keeps playing in the background.
        assert_eq!(
            machine.step(&mut host, InputFrame::default(), 256).unwrap(),
            VmYield::WaitForInput
        );
        assert!(machine.layer_videos.contains_key("1.0.1.bg.1.m.a"));

        // Advancing continues the script; `lydel` of the parent subtree
        // finishes the clip and releases the media slot.
        assert_eq!(
            machine.step(&mut host, press(buttons::ENTER), 256).unwrap(),
            VmYield::WaitForInput
        );
        assert!(machine.halted());
        assert!(flag(&machine, "removed"));
        assert!(machine.layer_videos.is_empty(), "video kept playing after lydel");
        assert!(*host.media_removed.lock().unwrap(), "media slot not released");
        assert!(!host.visuals.lock().unwrap().contains_key(&handle));
        assert!(host.removed.lock().unwrap().contains(&handle));
    }

    /// The `id` attribute is accepted while an unknown attribute is still a
    /// visible refusal and a missing clip still fails by name.
    #[test]
    fn artemis_night_video_rejects_unknown_attribute() {
        for (tag, needle) in [
            (
                "[video id=\"1.0.1.bg.1.m.a\" file=\"movie/mev46a.ogv\" bogus=\"1\"]",
                "outside the accepted vocabulary",
            ),
            (
                "[video id=\"1.0.1.bg.1.m.a\" file=\"movie/missing.ogv\"]",
                "not found",
            ),
        ] {
            let script = format!("*top\n{tag}\n[stop]\n");
            let (_dir, mut machine) =
                boot_script(&script, &[("movie/mev46a.ogv", b"OggS\x00\x02night")]);
            let mut host = TestHost::new();
            let outcome = machine.step(&mut host, InputFrame::default(), 256);
            assert!(outcome.is_err(), "{tag}: expected error, got {outcome:?}");
            let text = format!("{:#}", outcome.unwrap_err());
            assert!(text.contains(needle), "{tag}: {text}");
            assert!(machine.layer_videos.is_empty());
        }
    }

    const MODES: &str = "*top\n\
[lua]\n\
function boot(engine)\n\
\te = engine\n\
\tauto_in = 0 auto_out = 0 skip_in = 0 skip_out = 0 lines = 0\n\
\te:tag{\"setonautomodein\", handler=\"calllua\", [\"function\"]=\"on_auto_in\"}\n\
\te:tag{\"setonautomodeout\", handler=\"calllua\", [\"function\"]=\"on_auto_out\"}\n\
\te:tag{\"setoncommandskipin\", handler=\"calllua\", [\"function\"]=\"on_skip_in\"}\n\
\te:tag{\"setoncommandskipout\", handler=\"calllua\", [\"function\"]=\"on_skip_out\"}\n\
end\n\
function on_auto_in() auto_in = auto_in + 1 end\n\
function on_auto_out() auto_out = auto_out + 1 end\n\
function on_skip_in() skip_in = skip_in + 1 end\n\
function on_skip_out() skip_out = skip_out + 1 end\n\
function auto_on()\n\
\te:tag{\"automode\", allow=\"1\", stopbyclick=\"1\"}\n\
\te:tag{\"exec\", command=\"automode\", mode=\"1\"}\n\
end\n\
function skip_on()\n\
\te:tag{\"skip\", allow=\"1\", unread=\"1\"}\n\
\te:tag{\"exec\", command=\"skip\", mode=\"1\"}\n\
end\n\
[/lua]\n\
[calllua function=\"boot\"]\n\
[calllua function=\"auto_on\"]\n\
[@]\n\
[lua]\nlines = lines + 1\n[/lua]\n\
[stop]\n";

    /// `exec command="automode"/"skip" mode="1"` engage the engine pumps: the
    /// callbacks fire on the toggle, the `@` click wait releases while the
    /// mode is on, and a stop-by-click press ends auto mode.
    #[test]
    fn artemis_automode_and_skip_release_the_click_wait() {
        let (_dir, mut machine) = boot_script(MODES, &[]);
        let mut host = TestHost::new();
        assert_eq!(
            machine.step(&mut host, InputFrame::default(), 256).unwrap(),
            VmYield::WaitForInput
        );
        assert_eq!(counter(&machine, "auto_in"), 1, "automodein callback did not fire");
        assert!(machine.click_wait);
        assert_eq!(counter(&machine, "lines"), 0);

        assert_eq!(
            machine.step(&mut host, InputFrame::default(), 256).unwrap(),
            VmYield::WaitForInput
        );
        assert_eq!(counter(&machine, "lines"), 1, "auto mode did not release the @ wait");
        assert!(machine.halted());

        // stopbyclick: a physical press while auto is engaged ends the mode
        // and fires AutomodeOut before the press consumes the wait.
        let (_dir2, mut stop_machine) = boot_script(MODES, &[]);
        let mut stop_host = TestHost::new();
        stop_machine
            .step(&mut stop_host, InputFrame::default(), 256)
            .unwrap();
        stop_machine
            .step(&mut stop_host, press(buttons::ENTER), 256)
            .unwrap();
        assert_eq!(counter(&stop_machine, "auto_out"), 1, "stopbyclick did not fire AutomodeOut");
        assert!(!stop_machine.flags.automode.engaged);
        assert_eq!(counter(&stop_machine, "lines"), 1);

        let skip_script = MODES.replace(
            "[calllua function=\"auto_on\"]",
            "[calllua function=\"skip_on\"]",
        );
        let (_dir3, mut skip_machine) = boot_script(&skip_script, &[]);
        let mut skip_host = TestHost::new();
        skip_machine
            .step(&mut skip_host, InputFrame::default(), 256)
            .unwrap();
        assert_eq!(counter(&skip_machine, "skip_in"), 1, "commandskipin callback did not fire");
        skip_machine
            .step(&mut skip_host, InputFrame::default(), 256)
            .unwrap();
        assert_eq!(counter(&skip_machine, "lines"), 1, "skip mode did not release the @ wait");
        assert!(skip_machine.halted());
    }

    /// The `keyconfig` role 14 control-skip key (CTRL) fires
    /// `setoncontrolskipin/out` and holds the engine skip release while down.
    #[test]
    fn artemis_control_skip_key_advances_and_releases() {
        const SCRIPT: &str = "*top\n\
[lua]\n\
function boot(engine)\n\
\te = engine\n\
\tskip_in = 0 skip_out = 0 lines = 0\n\
\te:tag{\"setoncontrolskipin\", handler=\"calllua\", [\"function\"]=\"on_in\"}\n\
\te:tag{\"setoncontrolskipout\", handler=\"calllua\", [\"function\"]=\"on_out\"}\n\
\te:tag{\"keyconfig\", role=\"14\", keys=\"17,140\"}\n\
end\n\
function on_in() skip_in = skip_in + 1 end\n\
function on_out() skip_out = skip_out + 1 end\n\
[/lua]\n\
[calllua function=\"boot\"]\n\
[@]\n\
[lua]\nlines = lines + 1\n[/lua]\n\
[@]\n\
[lua]\nlines = lines + 1\n[/lua]\n\
[stop]\n";
        let (_dir, mut machine) = boot_script(SCRIPT, &[]);
        let mut host = TestHost::new();
        assert_eq!(
            machine.step(&mut host, InputFrame::default(), 256).unwrap(),
            VmYield::WaitForInput
        );
        assert_eq!(counter(&machine, "skip_in"), 0);

        let held = InputFrame {
            buttons_down: buttons::CTRL,
            buttons_pressed: buttons::CTRL,
            ..Default::default()
        };
        machine.step(&mut host, held, 256).unwrap();
        assert_eq!(counter(&machine, "skip_in"), 1, "CTRL did not fire controlskipin");
        assert!(machine.control_skip);
        assert_eq!(counter(&machine, "lines"), 1);

        // Hold CTRL: the next @ releases without another press edge.
        machine.step(&mut host, held, 256).unwrap();
        assert_eq!(counter(&machine, "lines"), 2, "held CTRL did not advance the next @");
        assert!(machine.halted());

        // Release fires controlskipout and clears the held state.
        machine.step(&mut host, InputFrame::default(), 256).unwrap();
        assert_eq!(counter(&machine, "skip_out"), 1, "CTRL release did not fire controlskipout");
        assert!(!machine.control_skip);
    }

    /// The save tag writes the slot + global + system BOW? containers through
    /// the client Save capability (the quicksave/save menu path's sink).
    #[test]
    fn artemis_save_writes_client_mount_roundtrip_unit() {
        const SCRIPT: &str = "*top\n\
[lua]\n\
function boot(engine) e = engine end\n\
function go()\n\
\te:tag{\"var\", name=\"g.mark\", data=\"saved\"}\n\
\te:tag{\"save\", file=\"slot.dat\"}\n\
end\n\
[/lua]\n\
[calllua function=\"boot\"]\n\
[calllua function=\"go\"]\n\
[stop]\n";
        let (_dir, mut machine) = boot_script(SCRIPT, &[]);
        let mut host = TestHost::new();
        assert_eq!(
            machine.step(&mut host, InputFrame::default(), 256).unwrap(),
            VmYield::WaitForInput
        );
        assert!(machine.halted());
        let files = host.storage.files.lock().unwrap().clone();
        for name in ["savedata/slot.dat", "savedata/saveg.dat", "savedata/system.dat"] {
            let (_, bytes) = files
                .iter()
                .find(|(path, _)| path == name)
                .unwrap_or_else(|| panic!("save did not write {name}"));
            save::parse(bytes).unwrap_or_else(|error| panic!("{name}: {error:#}"));
        }
        let (_, global) = files
            .iter()
            .find(|(path, _)| path == "savedata/saveg.dat")
            .unwrap();
        let parsed = save::parse(global).unwrap();
        assert!(parsed
            .records
            .iter()
            .any(|(name, value)| name == "g.mark" && value.as_slice() == b"saved"));
    }

    /// M2 05.6: the 16 named Artemis delivery gaps are all terminal rows.
    #[test]
    fn artemis_playable_gaps_ledger_is_terminal() {
        let gaps = host_map::PLAYABLE_GAPS;
        host_map::validate_playable_gaps(gaps).expect("playable gap ledger has an open row");
        let expected = [
            "up",
            "down",
            "left",
            "right",
            "modal-overlay",
            "save",
            "load",
            "quicksave",
            "quickload",
            "backlog",
            "auto",
            "skip",
            "return_title",
            "choice",
            "page",
            "transition",
        ];
        assert_eq!(gaps.len(), expected.len(), "the 16 delivery gaps must all be listed");
        for sid in expected {
            let gap = gaps
                .iter()
                .find(|gap| gap.sid == sid)
                .unwrap_or_else(|| panic!("missing playable gap `{sid}`"));
            match gap.disposition {
                host_map::GapDisposition::Implemented(evidence) => {
                    assert!(!evidence.trim().is_empty(), "{sid}: empty evidence");
                }
                host_map::GapDisposition::Absent(reason) => {
                    assert!(!reason.trim().is_empty(), "{sid}: empty absent reason");
                }
                host_map::GapDisposition::Open(reason) => {
                    panic!("{sid} is still open: {reason}");
                }
            }
        }
        let absent: Vec<&str> = gaps
            .iter()
            .filter(|gap| matches!(gap.disposition, host_map::GapDisposition::Absent(_)))
            .map(|gap| gap.sid)
            .collect();
        assert_eq!(absent, vec!["page"], "only page has no original-game surface");
        assert!(host_map::VIDEO_ATTRIBUTES.contains(&"id"));
        let video = host_map::NATIVE_TAGS
            .iter()
            .find(|entry| entry.name == "video")
            .expect("video row in NATIVE_TAGS");
        assert_eq!(video.route, Route::Media);
    }

    /// Negative anchor: an open row (or duplicate/empty row) is rejected.
    #[test]
    fn artemis_playable_gaps_reject_open_row() {
        let mut rows = host_map::PLAYABLE_GAPS.to_vec();
        let idx = rows.iter().position(|gap| gap.sid == "backlog").unwrap();
        rows[idx].disposition = host_map::GapDisposition::Open("still unimplemented");
        let error = host_map::validate_playable_gaps(&rows).expect_err("open row accepted");
        assert!(error.contains("open playable gap `backlog`"), "{error}");

        let mut duplicate = host_map::PLAYABLE_GAPS.to_vec();
        duplicate.push(host_map::PlayableGap {
            sid: "up",
            disposition: host_map::GapDisposition::Implemented("duplicate"),
        });
        let error = host_map::validate_playable_gaps(&duplicate).expect_err("duplicate accepted");
        assert!(error.contains("duplicate playable gap `up`"), "{error}");

        let mut empty = host_map::PLAYABLE_GAPS.to_vec();
        let idx = empty.iter().position(|gap| gap.sid == "save").unwrap();
        empty[idx].disposition = host_map::GapDisposition::Implemented("   ");
        let error = host_map::validate_playable_gaps(&empty).expect_err("empty evidence accepted");
        assert!(error.contains("has no evidence"), "{error}");
    }

    /// The four in-game direction key codes are bound to the shared DPAD bits
    /// and reach their `setonpush` handlers (UP=SBACK, DOWN=CLICK,
    /// LEFT=QSAVE, RIGHT=QLOAD in csv_windows.tbl advkey.def).
    #[test]
    fn artemis_playable_direction_keys_deliver_pushes() {
        const SCRIPT: &str = "*top\n\
[lua]\n\
function boot(engine)\n\
\te = engine\n\
\tseen = \"\"\n\
\te:tag{\"setonpush\", key=\"37\", handler=\"calllua\", [\"function\"]=\"on_key\"}\n\
\te:tag{\"setonpush\", key=\"38\", handler=\"calllua\", [\"function\"]=\"on_key\"}\n\
\te:tag{\"setonpush\", key=\"39\", handler=\"calllua\", [\"function\"]=\"on_key\"}\n\
\te:tag{\"setonpush\", key=\"40\", handler=\"calllua\", [\"function\"]=\"on_key\"}\n\
end\n\
function on_key(e, p)\n\
\tseen = seen..tostring(tonumber(p.key))..\",\"\n\
end\n\
[/lua]\n\
[calllua function=\"boot\"]\n\
[stop]\n";
        let bindings = [
            (37, buttons::LEFT),
            (38, buttons::UP),
            (39, buttons::RIGHT),
            (40, buttons::DOWN),
        ];
        for (code, bit) in bindings {
            let binding = host_map::KEY_BINDINGS
                .iter()
                .find(|binding| binding.code == code)
                .unwrap_or_else(|| panic!("missing KEY_BINDINGS row {code}"));
            assert_eq!(binding.button, bit, "key {code} button mismatch");
        }
        let (_dir, mut machine) = boot_script(SCRIPT, &[]);
        let mut host = TestHost::new();
        machine
            .step(&mut host, InputFrame::default(), 256)
            .expect("boot to stop");
        for (_, bit) in bindings {
            machine
                .step(&mut host, press(bit), 256)
                .unwrap_or_else(|error| panic!("direction press failed: {error:#}"));
        }
        let seen = machine
            .global("seen")
            .as_bytes()
            .map(|bytes| bytes.to_vec())
            .unwrap_or_default();
        assert_eq!(String::from_utf8_lossy(&seen), "37,38,39,40,");
    }

    /// The `lytween` completion callback carries the caller's `no`
    /// (`system/ui/sceneback.lua:162,169-176`).
    ///
    /// `sback_view` tags `tween{ id=…, alpha="0,1", time=…,
    /// handler="calllua", ["function"]="sback_delay", no=(no)}`; the wrapper
    /// hands the table on unchanged, the native completion copies the whole
    /// attribute map (0x5510c0) and the dispatcher resolves `handler`
    /// (0x7de208) as the tag name, so `sback_delay(e, p)` reads `tn(p.no)`.
    #[test]
    fn artemis_lytween_completion_passes_the_caller_no_key() {
        const SCRIPT: &str = "*top\n\
[lua]\n\
function boot(engine) e = engine end\n\
seen = \"\"\n\
function done(e, p)\n\
\tseen = tostring(p[\"function\"])..\":\"..tostring(tonumber(p.no))\n\
end\n\
function go()\n\
\te:tag{\"lytween\", id=\"1\", alpha=\"0,1\", param=\"alpha\", from=\"0\", to=\"1\", \
time=\"10\", handler=\"calllua\", [\"function\"]=\"done\", no=\"7\"}\n\
end\n\
[/lua]\n\
[calllua function=\"boot\"]\n\
[calllua function=\"go\"]\n\
[stop]\n";
        let (_dir, mut machine) = boot_script(SCRIPT, &[]);
        let mut host = TestHost::new();
        host.step_ms.set(100);
        machine
            .step(&mut host, InputFrame::default(), 256)
            .expect("boot to stop");
        for _ in 0..3 {
            machine
                .step(&mut host, InputFrame::default(), 256)
                .expect("the tween completion step");
        }
        let seen = machine
            .global("seen")
            .as_bytes()
            .map(|bytes| bytes.to_vec())
            .unwrap_or_default();
        assert_eq!(String::from_utf8_lossy(&seen), "done:7");
    }
}
