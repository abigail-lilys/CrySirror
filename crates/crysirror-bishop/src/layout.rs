// SPDX-License-Identifier: MIT
//! Bishop layout documents and frame animations, mapped onto the shared
//! layer/animation services.
//!
//! Two text formats arrive here, both UTF-8 (byte-verified in 02.1: the three
//! `.layout` files and all 19 `*_anim_sc.txt` files decode as UTF-8, unlike
//! `bsxx.ini`'s UTF-16LE and `bsxx.cfg`'s CP932):
//!
//! - **`.layout`** (`define.bsa`: `bgv_layout`, `museum_buex_layout`,
//!   `system_config_ex.layout`) — a brace/colon document with `;` comments,
//!   bare or quoted keys, optional commas between members, decimal and hex
//!   integers, strings, nested objects and arrays, and integer arithmetic in
//!   geometry (`pos:[20+204*0, 568]`, `pos:[16 + 184 * 2, 200]`). It is not
//!   JSON: neither `,` nor `:` spacing is consistent, and values carry
//!   expressions the engine evaluates before drawing.
//! - **`*_anim_sc.txt`** (19 in `define.bsa`) — one `<layer fps begin end
//!   continue count>` root with `<frame no layer/>` children. In every sample
//!   file the frame numbers run `begin..end` without gaps and the `layer`
//!   attribute is the frame's layer index, so the animation is a playlist over
//!   layer images, not an opacity/position track.
//!
//! A third text family sits in the same volume and is **not** mapped here:
//! `eyecatch_*.txt` (15 documents) carries sparse `opacity`/`pos` keyframes, a
//! fractional `fps` and no `count`, and the curve between its keyframes is not
//! observed. [`Animation::parse`] refuses those frames by name
//! rather than sampling them with an invented
//! interpolation.
//!
//! What the adapter keeps is the native policy: which document holds the base
//! image, which objects are buttons (`name` + `max_state` + `pos`), the hit
//! region, and the frame playlist. What it does not keep is a second clock or a
//! second coordinate model: playback steps on the shared
//! [`crysirror_scene::animation::FrameSequenceClock`], and rectangles are
//! published in the shared `[x, y, w, h]` pixels-from-top-left convention.
//!
//! Publishing these panels as shared layers needs each button image's decoded
//! extent (the `.bsg` sizes), which is not available before the graphics
//! volumes are mounted; the gap is registered as `layout`.

use crate::archive::{BsaArchive, composition_parts};
use crate::image::{BSS_COMPOSITION_SIGNATURE, decode_bsg};
use crate::vm::CANVAS;
use anyhow::{Context, Result, bail, ensure};
use crysirror_core::image_processing::RgbaImage;
use crysirror_core::path::VfsPath;
use crysirror_core::service::HostServices;
use crysirror_core::state::{ClientId, Color, Command, Rect, Sprite, Visual, VisualNode};
use crysirror_image::ImageSurface;
use crysirror_scene::animation::FrameSequenceClock;
use std::sync::Arc;

/// Largest accepted document. The three sample layouts total 51 KiB.
pub const MAX_BYTES: usize = 16 << 20;
/// Nesting limit of the layout grammar. The deepest sample object sits seven
/// levels down.
pub const MAX_DEPTH: usize = 32;
/// Total scalars, members, list items and objects accepted in one document.
pub const MAX_NODES: usize = 200_000;
/// Largest animation a [`FrameSequenceClock`] can own.
pub const MAX_FRAMES: u32 = 4096;
/// Shared z of a published layout panel (above the message window, below the
/// select menu).
pub const PANEL_Z: i32 = 0x1800;
/// Shared z of a published animation frame.
pub const ANIMATION_Z: i32 = 0x1900;
/// First shared visual id a published panel occupies.
pub const PANEL_VISUAL_BASE: u32 = 0x00D2_0000;
/// First shared image id a published panel publishes.
pub const PANEL_IMAGE_BASE: u32 = 0x00D2_1000;
/// Shared visual id a published animation frame occupies.
pub const ANIMATION_VISUAL_BASE: u32 = 0x00D3_0000;
/// First shared image id a published animation publishes.
pub const ANIMATION_IMAGE_BASE: u32 = 0x00D3_1000;

/// One layout value.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Value {
    /// A decimal or hex integer, or the result of an integer expression.
    Int(i64),
    /// A double-quoted string, unescaped.
    Str(String),
    /// An array; the grammar nests them.
    List(Vec<Value>),
    /// An object, members in document order (keys repeat across siblings, so a
    /// map would lose the layout's own order).
    Object(Vec<(String, Value)>),
}

impl Value {
    pub fn as_int(&self) -> Option<i64> {
        match self {
            Self::Int(value) => Some(*value),
            _ => None,
        }
    }

    pub fn as_str(&self) -> Option<&str> {
        match self {
            Self::Str(text) => Some(text),
            _ => None,
        }
    }

    pub fn as_list(&self) -> Option<&[Value]> {
        match self {
            Self::List(items) => Some(items),
            _ => None,
        }
    }

    pub fn as_object(&self) -> Option<&[(String, Value)]> {
        match self {
            Self::Object(members) => Some(members),
            _ => None,
        }
    }

    /// The first member called `key`; later duplicates are the layout's own
    /// (comment-out) style and are not merged.
    pub fn get(&self, key: &str) -> Option<&Value> {
        self.as_object()?
            .iter()
            .find(|(name, _)| name == key)
            .map(|(_, value)| value)
    }

    /// Two integers as `[x, y]`.
    fn as_pair(&self) -> Option<[i32; 2]> {
        match self.as_list()? {
            [x, y] => Some([
                i32::try_from(x.as_int()?).ok()?,
                i32::try_from(y.as_int()?).ok()?,
            ]),
            _ => None,
        }
    }

    /// Four integers as the shared `[x, y, w, h]` rectangle.
    fn as_rect(&self) -> Option<[i32; 4]> {
        match self.as_list()? {
            [x, y, w, h] => Some([
                i32::try_from(x.as_int()?).ok()?,
                i32::try_from(y.as_int()?).ok()?,
                i32::try_from(w.as_int()?).ok()?,
                i32::try_from(h.as_int()?).ok()?,
            ]),
            _ => None,
        }
    }
}

/// One parsed `.layout` document.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Document {
    root: Value,
}

/// One button-like object of a layout: an object carrying `name`, `max_state`
/// and `pos`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Button {
    /// Dotted path of the object inside the document, for diagnostics.
    pub path: String,
    /// Image name the button draws (`name`).
    pub name: String,
    /// State count of the button image (`max_state`): the image is a vertical
    /// strip of this many frames.
    pub max_state: u32,
    /// Left-top position in canvas pixels (`pos`).
    pub pos: [i32; 2],
    /// Click rectangle (`hit_region`), when the object declares one.
    pub hit_region: Option<[i32; 4]>,
}

impl Document {
    /// Parses one `.layout` document.
    pub fn parse(bytes: &[u8]) -> Result<Self> {
        ensure!(
            bytes.len() <= MAX_BYTES,
            "Bishop layout is {} bytes, over the {MAX_BYTES}-byte limit",
            bytes.len()
        );
        let text = std::str::from_utf8(bytes).context("Bishop layout is not UTF-8")?;
        let mut parser = Parser {
            text,
            at: 0,
            depth: 0,
            nodes: 0,
        };
        let root = parser.document()?;
        ensure!(
            matches!(root, Value::Object(_)),
            "Bishop layout root is not an object"
        );
        Ok(Self { root })
    }

    pub fn root(&self) -> &Value {
        &self.root
    }

    /// A member by dotted path: `a.b[2].c`.
    pub fn get(&self, path: &str) -> Option<&Value> {
        let mut value = &self.root;
        for step in path.split('.') {
            let (name, mut rest) = match step.find('[') {
                Some(at) => (&step[..at], &step[at..]),
                None => (step, ""),
            };
            if !name.is_empty() {
                value = value.get(name)?;
            }
            while let Some(tail) = rest.strip_prefix('[') {
                let end = tail.find(']')?;
                let index: usize = tail[..end].parse().ok()?;
                value = value.as_list()?.get(index)?;
                rest = &tail[end + 1..];
            }
        }
        Some(value)
    }

    /// The first `base` image name in document order.
    ///
    /// `system_config_ex.layout` carries it at the root and `bgv_layout` inside
    /// `overlay_mode`, so the lookup follows the document rather than one path.
    pub fn base(&self) -> Option<&str> {
        fn walk(value: &Value) -> Option<&str> {
            let members = value.as_object()?;
            for (name, child) in members {
                if name == "base" {
                    if let Some(text) = child.as_str() {
                        return Some(text);
                    }
                }
            }
            for (_, child) in members {
                if let Some(found) = walk(child) {
                    return Some(found);
                }
            }
            None
        }
        walk(&self.root)
    }

    /// Every button-like object, in document order.
    ///
    /// The engine reads a button as "an image name, its state count and a
    /// position" — the shape `system_config_ex.layout` documents for
    /// `"category button"`, `"common button"` and the per-function controls.
    pub fn buttons(&self) -> Vec<Button> {
        let mut found = Vec::new();
        self.walk_buttons(&self.root, String::new(), &mut found);
        found
    }

    fn walk_buttons(&self, value: &Value, path: String, out: &mut Vec<Button>) {
        match value {
            Value::Object(members) => {
                if let Some(button) = button_of(members, &path) {
                    out.push(button);
                }
                for (name, child) in members {
                    let child_path = if path.is_empty() {
                        name.clone()
                    } else {
                        format!("{path}.{name}")
                    };
                    self.walk_buttons(child, child_path, out);
                }
            }
            Value::List(items) => {
                for (index, child) in items.iter().enumerate() {
                    self.walk_buttons(child, format!("{path}[{index}]"), out);
                }
            }
            _ => {}
        }
    }
}

fn button_of(members: &[(String, Value)], path: &str) -> Option<Button> {
    let mut name = None;
    let mut max_state = None;
    let mut pos = None;
    let mut hit_region = None;
    for (key, value) in members {
        match key.as_str() {
            "name" => name = value.as_str(),
            "max_state" => max_state = value.as_int(),
            "pos" => pos = value.as_pair(),
            "hit_region" => hit_region = value.as_rect(),
            _ => {}
        }
    }
    let max_state = u32::try_from(max_state?).ok()?;
    Some(Button {
        path: path.to_owned(),
        name: name?.to_owned(),
        max_state,
        pos: pos?,
        hit_region,
    })
}

/// One `*_anim_sc.txt` frame animation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Animation {
    /// Frames per second the header declares.
    pub fps: u16,
    /// First frame number (`begin`).
    pub begin: u32,
    /// Last frame number (`end`).
    pub end: u32,
    /// `continue="true"`: the playlist loops.
    pub continuing: bool,
    /// Native `count`, recorded as written. Every sample file carries `0`; what
    /// the engine does with a non-zero value is unobserved, so it is not
    /// interpreted.
    pub count: u32,
    /// Layer index per frame, in frame order.
    pub layers: Vec<u32>,
}

impl Animation {
    /// Parses one `*_anim_sc.txt` document.
    pub fn parse(bytes: &[u8]) -> Result<Self> {
        ensure!(
            bytes.len() <= MAX_BYTES,
            "Bishop animation is {} bytes, over the {MAX_BYTES}-byte limit",
            bytes.len()
        );
        let text = std::str::from_utf8(bytes).context("Bishop animation is not UTF-8")?;
        let mut parser = Parser {
            text,
            at: 0,
            depth: 0,
            nodes: 0,
        };
        parser.animation()
    }

    /// Frames in the playlist. `no` runs `begin..=end`, which every sample file
    /// does without gaps.
    pub fn frames(&self) -> u32 {
        self.layers.len() as u32
    }

    /// Frame interval in milliseconds.
    ///
    /// The header declares frames per second, and the native timer resolution is
    /// unobserved, so this is a declared mapping: `1000 / fps`, rounded to the
    /// nearest millisecond.
    pub fn interval_ms(&self) -> u64 {
        let fps = u64::from(self.fps.max(1));
        (1000 + fps / 2) / fps
    }

    /// The frame's layer index.
    pub fn layer(&self, frame: u32) -> Option<u32> {
        self.layers.get(usize::try_from(frame).ok()?).copied()
    }

    /// Playback clock. Stepping belongs to the shared service.
    pub fn clock(&self) -> Result<FrameSequenceClock> {
        FrameSequenceClock::new(
            self.frames(),
            self.interval_ms(),
            self.continuing,
            // A non-looping native animation ends after its last frame is shown.
            true,
        )
        .context("Bishop animation clock")
    }
}

/// One button object the panel could not draw, with the declared extent the
/// layout names (if any). A button whose `.bsg` is not mounted is never drawn
/// with a fabricated bitmap; the parser keeps its geometry as evidence.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UndrawnButton {
    /// Dotted path inside the document.
    pub path: String,
    /// The image name the button declares.
    pub name: String,
    /// The declared `hit_region` rectangle, when the layout carries one.
    pub declared: Option<[i32; 4]>,
    /// Why the button was not published.
    pub reason: String,
}

/// One published `.layout` panel: the shared visual ids to remove, and the
/// button geometry that could not become a layer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PublishedPanel {
    /// The document the panel came from.
    pub document: String,
    /// Shared visual ids the panel published, in draw order.
    pub visuals: Vec<u32>,
    /// Buttons that stayed text/geometry only, with their declared extents.
    pub undrawn: Vec<UndrawnButton>,
    /// Decorative notes (missing images, composition bases, …).
    pub diagnostics: Vec<String>,
}

impl PublishedPanel {
    /// Removes every published layer from the shared surface. A panel with no
    /// layers submits nothing.
    pub fn remove(&self, client: ClientId, host: &mut dyn HostServices) -> Result<()> {
        if self.visuals.is_empty() {
            return Ok(());
        }
        let commands: Vec<Command> = self
            .visuals
            .iter()
            .map(|id| Command::RemoveVisual { id: *id })
            .collect();
        host.submit(client, &commands)
            .context("Bishop layout panel removal")?;
        Ok(())
    }
}

/// Publishes one parsed `.layout` panel as shared layers (07.5).
///
/// The base image and every button image are decoded through
/// [`decode_bsg`] when the graphics archive carries them; a button's drawn
/// extent is the decoded image's width and `height / max_state` (the image is
/// a vertical state strip), at the layout's `pos`. A `BSS-Composition` base is
/// split by [`composition_parts`] and every part is drawn on the canvas; a
/// composed button publishes its first part (the multi-part button state is
/// adapter debt under `layout`).
///
/// A button whose image is not mounted is **not** drawn with a fabricated
/// bitmap: its declared `hit_region` (when present) and the missing entry are
/// kept in [`PublishedPanel::undrawn`]. `archive` is `None` when the volume is
/// not mounted; the base and buttons then stay undrawn with the same visible
/// geometry record. Every published resource goes through
/// `HostServices::publish_image_resource` and every layer through
/// `Command::PutVisual`.
pub fn publish_panel(
    client: ClientId,
    host: &mut dyn HostServices,
    document_name: &str,
    document: &Document,
    archive: Option<&BsaArchive>,
    visual_base: u32,
    image_base: u32,
) -> Result<PublishedPanel> {
    let mut panel = PublishedPanel {
        document: document_name.to_owned(),
        visuals: Vec::new(),
        undrawn: Vec::new(),
        diagnostics: Vec::new(),
    };
    let mut next_visual = visual_base;
    let mut next_image = image_base;
    let canvas = Rect {
        x: 0,
        y: 0,
        width: CANVAS[0],
        height: CANVAS[1],
    };
    let mut commands = Vec::new();

    if let Some(base) = document.base() {
        let asset = bsg_asset_name(base);
        match archive.map(|archive| read_surfaces(archive, &asset)).transpose() {
            Ok(Some(surfaces)) => {
                for (layer, surface) in surfaces.iter().enumerate() {
                    surface.validate()?;
                    let image = RgbaImage::new(
                        client,
                        [surface.width, surface.height],
                        Arc::from(surface.rgba.clone()),
                    )?;
                    let published = host.publish_image_resource(
                        client,
                        next_image,
                        Arc::new(image),
                    )?;
                    commands.push(Command::PutVisual {
                        id: next_visual,
                        node: VisualNode {
                            z: PANEL_Z + layer as i32,
                            visual: Visual::Sprite(Sprite {
                                asset: published.path,
                                bounds: canvas,
                                tint: Color([0xFF, 0xFF, 0xFF, 0xFF]),
                            }),
                        },
                    });
                    panel.visuals.push(next_visual);
                    next_visual += 1;
                    next_image += 1;
                }
            }
            Ok(None) => panel.diagnostics.push(format!(
                "layout `{document_name}` base `{base}` (`{asset}`) is not in the mounted \
                 graphics archive; the base layer stays undrawn"
            )),
            Err(error) => panel.diagnostics.push(format!(
                "layout `{document_name}` base `{base}` (`{asset}`) cannot be decoded: {error:#}; \
                 the base layer stays undrawn"
            )),
        }
    }

    for button in document.buttons() {
        let asset = bsg_asset_name(&button.name);
        let surfaces = match archive.map(|archive| read_surfaces(archive, &asset)).transpose() {
            Ok(surfaces) => surfaces,
            Err(error) => {
                panel.undrawn.push(UndrawnButton {
                    path: button.path.clone(),
                    name: button.name.clone(),
                    declared: button.hit_region,
                    reason: format!("`{asset}` cannot be decoded: {error:#}"),
                });
                continue;
            }
        };
        let Some(surface) = surfaces.as_ref().and_then(|surfaces| surfaces.first()) else {
            panel.undrawn.push(UndrawnButton {
                path: button.path.clone(),
                name: button.name.clone(),
                declared: button.hit_region,
                reason: format!("`{asset}` is not in the mounted graphics archive"),
            });
            continue;
        };
        let part_count = surfaces.as_ref().map_or(0, Vec::len);
        if part_count > 1 {
            panel.diagnostics.push(format!(
                "layout `{document_name}` button `{}` (`{asset}`) is a composition with \
                 {part_count} part(s); only the first part is drawn",
                button.path
            ));
        }
        surface.validate()?;
        let width = surface.width;
        let state_height = (surface.height / button.max_state.max(1)).max(1);
        let image = RgbaImage::new(
            client,
            [width, surface.height],
            Arc::from(surface.rgba.clone()),
        )?;
        let published = host.publish_image_resource(client, next_image, Arc::new(image))?;
        commands.push(Command::PutVisual {
            id: next_visual,
            node: VisualNode {
                z: PANEL_Z + panel.visuals.len() as i32,
                visual: Visual::Sprite(Sprite {
                    asset: published.path,
                    bounds: Rect {
                        x: button.pos[0],
                        y: button.pos[1],
                        width,
                        height: state_height,
                    },
                    tint: Color([0xFF, 0xFF, 0xFF, 0xFF]),
                }),
            },
        });
        panel.visuals.push(next_visual);
        next_visual += 1;
        next_image += 1;
    }

    if !commands.is_empty() {
        host.submit(client, &commands)
            .context("Bishop layout panel layers")?;
    }
    Ok(panel)
}

/// The `.bsg` entry name for a layout image name. The layout documents name
/// images without an extension; a name that already carries `.bsg` is kept
/// verbatim.
fn bsg_asset_name(name: &str) -> String {
    if name.to_ascii_lowercase().ends_with(".bsg") {
        name.to_owned()
    } else {
        format!("{name}.bsg")
    }
}

/// Reads one image entry and splits a `BSS-Composition` into its parts.
fn read_surfaces(archive: &BsaArchive, asset: &str) -> Result<Vec<ImageSurface>> {
    let bytes = archive
        .read(asset)
        .with_context(|| format!("layout image `{asset}`"))?;
    if bytes.starts_with(BSS_COMPOSITION_SIGNATURE) {
        let parts = composition_parts(&bytes)
            .with_context(|| format!("layout image `{asset}` composition"))?;
        let mut surfaces = Vec::with_capacity(parts.len());
        for range in parts {
            surfaces.push(
                decode_bsg(&bytes[range])
                    .with_context(|| format!("layout image `{asset}` composition part"))?,
            );
        }
        Ok(surfaces)
    } else {
        Ok(vec![decode_bsg(&bytes)
            .with_context(|| format!("layout image `{asset}`"))?])
    }
}

/// One published animation frame: the host-minted image path and its extent.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PublishedFrame {
    pub path: VfsPath,
    pub size: [u32; 2],
}

/// The shared-layer consumer of one `*_anim_sc.txt` playlist (07.5).
///
/// The playlist's `layer` attribute indexes the caller's published frame
/// images. [`AnimationPlayer::advance`] steps the shared
/// [`FrameSequenceClock`] by the owner tick's `delta_ms` and publishes the
/// active layer's [`crysirror_core::state::Sprite`] (image handle plus the
/// decoded extent) whenever the frame changed — so advancing frames measurably
/// replaces the shared visual layer. Image resources belong to the caller
/// (`HostServices::publish_image_resource`); this type owns no decoder and no
/// clock of its own.
#[derive(Debug)]
pub struct AnimationPlayer {
    animation: Animation,
    clock: FrameSequenceClock,
    visual_id: u32,
    frames: Vec<PublishedFrame>,
    drawn: Option<u32>,
}

impl AnimationPlayer {
    /// Binds one playlist to its published frame images.
    ///
    /// Every layer index the playlist names must have an image; a playlist
    /// whose frames name a layer outside `frames` fails by name instead of
    /// drawing a guessed image.
    pub fn start(
        animation: Animation,
        frames: Vec<PublishedFrame>,
        visual_id: u32,
    ) -> Result<Self> {
        ensure!(
            !frames.is_empty(),
            "Bishop animation `{}` has no published frame images",
            animation.frames()
        );
        ensure!(
            animation.frames() > 0,
            "Bishop animation has no frames to play"
        );
        for frame in 0..animation.frames() {
            let layer = animation.layer(frame).with_context(|| {
                format!("Bishop animation frame {frame} carries no layer attribute")
            })?;
            ensure!(
                (layer as usize) < frames.len(),
                "Bishop animation frame {frame} names layer {layer}, outside the {} published \
                 frame image(s)",
                frames.len()
            );
        }
        let clock = animation.clock()?;
        Ok(Self {
            animation,
            clock,
            visual_id,
            frames,
            drawn: None,
        })
    }

    /// The frame index the clock holds.
    pub fn frame(&self) -> u32 {
        self.clock.index
    }

    /// The layer index of the active frame.
    pub fn layer(&self) -> Option<u32> {
        self.animation.layer(self.clock.index)
    }

    /// Whether a non-looping playlist reached its last frame.
    pub fn complete(&self) -> bool {
        self.clock.complete
    }

    /// Advances the shared clock and publishes the active frame when it
    /// changed (the first call publishes frame 0). Returns whether a visual
    /// was submitted.
    pub fn advance(
        &mut self,
        client: ClientId,
        host: &mut dyn HostServices,
        delta_ms: u64,
    ) -> Result<bool> {
        self.clock.advance(delta_ms)?;
        let frame = self.clock.index;
        if self.drawn == Some(frame) {
            return Ok(false);
        }
        let layer = self
            .animation
            .layer(frame)
            .with_context(|| format!("Bishop animation frame {frame} carries no layer"))?;
        let image = self.frames.get(layer as usize).with_context(|| {
            format!("Bishop animation frame {frame} names unpublished layer {layer}")
        })?;
        let node = VisualNode {
            z: ANIMATION_Z,
            visual: Visual::Sprite(Sprite {
                asset: image.path.clone(),
                bounds: Rect {
                    x: 0,
                    y: 0,
                    width: image.size[0],
                    height: image.size[1],
                },
                tint: Color([0xFF, 0xFF, 0xFF, 0xFF]),
            }),
        };
        host.submit(
            client,
            &[Command::PutVisual {
                id: self.visual_id,
                node,
            }],
        )
        .context("Bishop animation frame layer")?;
        self.drawn = Some(frame);
        Ok(true)
    }

    /// Stops the clock and removes the published layer.
    pub fn stop(&mut self, client: ClientId, host: &mut dyn HostServices) -> Result<()> {
        self.clock.stop();
        if self.drawn.take().is_some() {
            host.submit(
                client,
                &[Command::RemoveVisual {
                    id: self.visual_id,
                }],
            )
            .context("Bishop animation layer removal")?;
        }
        Ok(())
    }
}

// ---- scanner ---------------------------------------------------------------

struct Parser<'a> {
    text: &'a str,
    at: usize,
    depth: usize,
    nodes: usize,
}

impl<'a> Parser<'a> {
    fn document(&mut self) -> Result<Value> {
        let value = self.value()?;
        self.skip();
        ensure!(
            self.eof(),
            "Bishop layout: trailing bytes at offset {}",
            self.at
        );
        Ok(value)
    }

    fn animation(&mut self) -> Result<Animation> {
        self.expect("<layer")?;
        let header = self.attributes()?;
        self.expect(">")?;
        let mut frames: Vec<Vec<(String, String)>> = Vec::new();
        loop {
            self.skip();
            if self.consume("</layer>") {
                break;
            }
            self.expect("<frame")?;
            frames.push(self.attributes()?);
            self.expect("/>")?;
            ensure!(
                frames.len() <= MAX_FRAMES as usize,
                "Bishop animation has more than {MAX_FRAMES} frames"
            );
        }
        self.skip();
        ensure!(
            self.eof(),
            "Bishop animation: trailing bytes at offset {}",
            self.at
        );
        // The second text family in `define.bsa` — `eyecatch_*.txt`, 15
        // documents — keys sparse frames by `opacity`/`pos` and declares a
        // fractional `fps`. The curve between its keyframes is not observed, so
        // it is refused by name instead of sampled with an invented
        // interpolation.
        if frames
            .iter()
            .any(|frame| frame.iter().any(|(name, _)| name == "opacity" || name == "pos"))
        {
            bail!(
                "Bishop animation carries `opacity`/`pos` keyframes: the sparse keyframe \
                 family is not mapped"
            );
        }
        for (name, _) in &header {
            ensure!(
                matches!(name.as_str(), "fps" | "begin" | "end" | "continue" | "count"),
                "Bishop animation <layer> attribute `{name}` is not part of the playlist form"
            );
        }
        for frame in &frames {
            for (name, _) in frame {
                ensure!(
                    matches!(name.as_str(), "no" | "layer"),
                    "Bishop animation <frame> attribute `{name}` is not part of the playlist form"
                );
            }
        }
        let fps = header_int(&header, "fps", "layer")?;
        ensure!(
            (1..=1000).contains(&fps),
            "Bishop animation fps {fps} is outside 1..=1000"
        );
        let begin = header_int(&header, "begin", "layer")?;
        let end = header_int(&header, "end", "layer")?;
        ensure!(
            end >= begin,
            "Bishop animation range {begin}..={end} is empty"
        );
        let continuing = header_bool(&header, "continue", "layer")?;
        let count = header_int(&header, "count", "layer")?;
        ensure!(
            frames.len() as u32 == end - begin + 1,
            "Bishop animation carries {} frames for the declared range {begin}..={end}",
            frames.len()
        );
        let mut layers = Vec::with_capacity(frames.len());
        for (index, frame) in frames.iter().enumerate() {
            let no = header_int(frame, "no", "frame")?;
            let expected = begin + index as u32;
            ensure!(
                no == expected,
                "Bishop animation frame {no} is out of order: frame {expected} expected"
            );
            layers.push(header_int(frame, "layer", "frame")?);
        }
        Ok(Animation {
            fps: u16::try_from(fps)?,
            begin,
            end,
            continuing,
            count,
            layers,
        })
    }

    fn attributes(&mut self) -> Result<Vec<(String, String)>> {
        let mut attributes = Vec::new();
        loop {
            self.skip_xml_space();
            if self.peek() == Some(b'>') || self.rest().starts_with("/>") {
                return Ok(attributes);
            }
            let name = self.name()?;
            self.expect("=\"")?;
            let value = self.quoted_body()?;
            self.expect("\"")?;
            ensure!(
                !attributes.iter().any(|(existing, _)| *existing == name),
                "Bishop animation attribute `{name}` is repeated"
            );
            attributes.push((name, value));
            ensure!(
                attributes.len() <= 8,
                "Bishop animation carries more than 8 attributes"
            );
        }
    }

    fn value(&mut self) -> Result<Value> {
        self.skip();
        match self.peek() {
            Some(b'{') => self.object(),
            Some(b'[') => self.list(),
            Some(b'"') => {
                self.at += 1;
                let text = self.quoted_body()?;
                self.expect("\"")?;
                Ok(Value::Str(text))
            }
            Some(_) => Ok(Value::Int(self.expression()?)),
            None => bail!("Bishop layout: value expected at offset {}", self.at),
        }
    }

    fn object(&mut self) -> Result<Value> {
        self.enter('{')?;
        let mut members = Vec::new();
        loop {
            self.skip();
            match self.peek() {
                Some(b'}') => {
                    self.at += 1;
                    self.depth -= 1;
                    return Ok(Value::Object(members));
                }
                None => bail!("Bishop layout: unterminated object at offset {}", self.at),
                _ => {
                    let key = self.key()?;
                    self.skip();
                    self.expect(":")?;
                    let value = self.value()?;
                    self.count_node()?;
                    members.push((key, value));
                }
            }
        }
    }

    fn list(&mut self) -> Result<Value> {
        self.enter('[')?;
        let mut items = Vec::new();
        loop {
            self.skip();
            match self.peek() {
                Some(b']') => {
                    self.at += 1;
                    self.depth -= 1;
                    return Ok(Value::List(items));
                }
                None => bail!("Bishop layout: unterminated list at offset {}", self.at),
                _ => {
                    items.push(self.value()?);
                    self.count_node()?;
                }
            }
        }
    }

    fn key(&mut self) -> Result<String> {
        match self.peek() {
            Some(b'"') => {
                self.at += 1;
                let text = self.quoted_body()?;
                self.expect("\"")?;
                ensure!(
                    !text.is_empty(),
                    "Bishop layout: empty key at offset {}",
                    self.at
                );
                Ok(text)
            }
            Some(_) => self.name(),
            None => bail!("Bishop layout: key expected at offset {}", self.at),
        }
    }

    /// A bare identifier: `[A-Za-z_][A-Za-z0-9_]*`.
    fn name(&mut self) -> Result<String> {
        let start = self.at;
        let rest = self.rest();
        let mut end = 0usize;
        for (offset, byte) in rest.bytes().enumerate() {
            let ok = if offset == 0 {
                byte.is_ascii_alphabetic() || byte == b'_'
            } else {
                byte.is_ascii_alphanumeric() || byte == b'_'
            };
            if !ok {
                break;
            }
            end = offset + 1;
        }
        ensure!(
            end > 0,
            "Bishop layout: name expected at offset {start}, found {:?}",
            self.rest().chars().next()
        );
        self.at += end;
        Ok(rest[..end].to_owned())
    }

    /// The body of a quoted string, up to the closing quote (not consumed).
    fn quoted_body(&mut self) -> Result<String> {
        let mut out = String::new();
        loop {
            let Some(byte) = self.peek() else {
                bail!("Bishop layout: unterminated string at offset {}", self.at);
            };
            match byte {
                b'"' => return Ok(out),
                b'\\' => {
                    let escape = self.text.as_bytes().get(self.at + 1).copied();
                    let decoded = match escape {
                        Some(b'n') => '\n',
                        Some(b't') => '\t',
                        Some(b'\\') => '\\',
                        Some(b'"') => '"',
                        other => bail!(
                            "Bishop layout: unsupported escape `\\{}` at offset {}",
                            other.map_or("".into(), |b| (b as char).to_string()),
                            self.at
                        ),
                    };
                    out.push(decoded);
                    self.at += 2;
                }
                _ => {
                    let ch = self.rest().chars().next().expect("a character");
                    out.push(ch);
                    self.at += ch.len_utf8();
                }
            }
        }
    }

    /// Integer expression: `+ - * /` with parentheses, evaluated with checked
    /// 64-bit arithmetic.
    fn expression(&mut self) -> Result<i64> {
        let mut value = self.term()?;
        loop {
            self.skip();
            match self.peek() {
                Some(b'+') => {
                    self.at += 1;
                    value = value
                        .checked_add(self.term()?)
                        .context("Bishop layout: expression overflow")?;
                }
                Some(b'-') => {
                    self.at += 1;
                    value = value
                        .checked_sub(self.term()?)
                        .context("Bishop layout: expression underflow")?;
                }
                _ => return Ok(value),
            }
        }
    }

    fn term(&mut self) -> Result<i64> {
        let mut value = self.factor()?;
        loop {
            self.skip();
            match self.peek() {
                Some(b'*') => {
                    self.at += 1;
                    value = value
                        .checked_mul(self.factor()?)
                        .context("Bishop layout: expression overflow")?;
                }
                Some(b'/') => {
                    self.at += 1;
                    let divisor = self.factor()?;
                    ensure!(
                        divisor != 0,
                        "Bishop layout: division by zero at offset {}",
                        self.at
                    );
                    value = value
                        .checked_div(divisor)
                        .context("Bishop layout: expression overflow")?;
                }
                _ => return Ok(value),
            }
        }
    }

    fn factor(&mut self) -> Result<i64> {
        self.skip();
        match self.peek() {
            Some(b'-') => {
                self.at += 1;
                Ok(self
                    .factor()?
                    .checked_neg()
                    .context("Bishop layout: expression overflow")?)
            }
            Some(b'+') => {
                self.at += 1;
                self.factor()
            }
            Some(b'(') => {
                self.at += 1;
                let value = self.expression()?;
                self.skip();
                self.expect(")")?;
                Ok(value)
            }
            Some(byte) if byte.is_ascii_digit() => self.number(),
            _ => bail!(
                "Bishop layout: number expected at offset {}, found {:?}",
                self.at,
                self.rest().chars().next()
            ),
        }
    }

    fn number(&mut self) -> Result<i64> {
        let rest = self.rest();
        let (radix, digits_at) = if rest.starts_with("0x") || rest.starts_with("0X") {
            (16, 2)
        } else {
            (10, 0)
        };
        let mut end = digits_at;
        for (offset, byte) in rest.bytes().enumerate().skip(digits_at) {
            if (radix == 16 && byte.is_ascii_hexdigit()) || (radix == 10 && byte.is_ascii_digit()) {
                end = offset + 1;
            } else {
                break;
            }
        }
        ensure!(
            end > digits_at,
            "Bishop layout: malformed number at offset {}",
            self.at
        );
        let value = i64::from_str_radix(&rest[digits_at..end], radix).with_context(|| {
            format!("Bishop layout: number {:?} is out of range", &rest[..end])
        })?;
        self.at += end;
        Ok(value)
    }

    fn enter(&mut self, opening: char) -> Result<()> {
        ensure!(
            self.peek() == Some(opening as u8),
            "Bishop layout: `{opening}` expected at offset {}",
            self.at
        );
        self.depth += 1;
        ensure!(
            self.depth <= MAX_DEPTH,
            "Bishop layout nests deeper than {MAX_DEPTH} levels"
        );
        self.at += 1;
        self.count_node()
    }

    fn count_node(&mut self) -> Result<()> {
        self.nodes += 1;
        ensure!(
            self.nodes <= MAX_NODES,
            "Bishop layout carries more than {MAX_NODES} values"
        );
        Ok(())
    }

    /// Skips whitespace, `;` comments and the optional member separator `,`.
    fn skip(&mut self) {
        loop {
            let rest = self.rest();
            let Some(byte) = rest.as_bytes().first().copied() else {
                return;
            };
            match byte {
                b' ' | b'\t' | b'\r' | b'\n' | b',' => self.at += 1,
                b';' => {
                    self.at += rest.find('\n').unwrap_or(rest.len());
                }
                _ => return,
            }
        }
    }

    fn skip_xml_space(&mut self) {
        while self
            .peek()
            .is_some_and(|byte| matches!(byte, b' ' | b'\t' | b'\r' | b'\n'))
        {
            self.at += 1;
        }
    }

    fn consume(&mut self, text: &str) -> bool {
        if self.rest().starts_with(text) {
            self.at += text.len();
            return true;
        }
        false
    }

    fn expect(&mut self, text: &str) -> Result<()> {
        ensure!(
            self.consume(text),
            "Bishop animation: `{text}` expected at offset {}",
            self.at
        );
        Ok(())
    }

    fn peek(&self) -> Option<u8> {
        self.text.as_bytes().get(self.at).copied()
    }

    fn rest(&self) -> &'a str {
        &self.text[self.at..]
    }

    fn eof(&self) -> bool {
        self.at >= self.text.len()
    }
}

fn header_int(attributes: &[(String, String)], key: &str, element: &str) -> Result<u32> {
    let value = attributes
        .iter()
        .find(|(name, _)| name == key)
        .map(|(_, value)| value)
        .with_context(|| format!("Bishop animation <{element}> has no `{key}` attribute"))?;
    value
        .parse::<u32>()
        .with_context(|| format!("Bishop animation <{element}> `{key}`={value:?} is not a number"))
}

fn header_bool(attributes: &[(String, String)], key: &str, element: &str) -> Result<bool> {
    let value = attributes
        .iter()
        .find(|(name, _)| name == key)
        .map(|(_, value)| value.as_str())
        .with_context(|| format!("Bishop animation <{element}> has no `{key}` attribute"))?;
    match value {
        "true" => Ok(true),
        "false" => Ok(false),
        other => bail!("Bishop animation <{element}> `{key}`={other:?} is not true/false"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LAYOUT: &str = r#"{
	; the base image the panel draws over
	base: "cfgx_base"
	"description font":{
		size: 14
		fontface: "ＭＳ 明朝"
		color: 0xffffffff
	}
	"category button":[
		{ layout:"screen", image:{name:"cfgx_category_screen", max_state:4, pos:[  77, 127]} }
		{ layout:"text", image:{name:"cfgx_category_text", max_state:4, pos:[77+145*1, 127]} }
	]
	meter:{ name:"vol", max_state:1, pos:[412, 720], hit_region: [412, 716, 200, 24] }
}"#;

    #[test]
    fn layout_parses_comments_expressions_and_quoted_keys() {
        let document = Document::parse(LAYOUT.as_bytes()).expect("the sample shape parses");
        assert_eq!(document.base(), Some("cfgx_base"));
        assert_eq!(
            document.get("description font.size").and_then(Value::as_int),
            Some(14)
        );
        assert_eq!(
            document.get("description font.color").and_then(Value::as_int),
            Some(0xffff_ffff)
        );
        assert_eq!(
            document
                .get("category button[1].image.pos")
                .and_then(Value::as_pair),
            Some([222, 127])
        );
        let buttons = document.buttons();
        assert_eq!(buttons.len(), 3);
        assert_eq!(buttons[0].name, "cfgx_category_screen");
        assert_eq!(buttons[2].hit_region, Some([412, 716, 200, 24]));
    }

    #[test]
    fn layout_rejects_what_it_cannot_read() {
        let error = |bytes: &[u8]| format!("{:#}", Document::parse(bytes).expect_err("must fail"));
        assert!(error(b"{ a: \"x").contains("unterminated"));
        assert!(error(b"{ a: b }").contains("number expected"));
        assert!(error(b"{ a: 1/0 }").contains("division by zero"));
        assert!(error(b"{ a: 1 ").contains("unterminated object"));
        assert!(error(&[0xff, 0xfe]).contains("UTF-8"));
    }

    const ANIMATION: &str = r#"<layer fps="50" begin="0" end="2" continue="true" count="0">
	<frame no="0" layer="0"/>
	<frame no="1" layer="1"/>
	<frame no="2" layer="2"/>
</layer>"#;

    #[test]
    fn animation_builds_the_shared_clock() {
        let animation = Animation::parse(ANIMATION.as_bytes()).expect("the sample shape parses");
        assert_eq!(animation.frames(), 3);
        assert_eq!(animation.interval_ms(), 20);
        assert_eq!(animation.layer(1), Some(1));
        let clock = animation.clock().expect("a shared clock");
        assert_eq!((clock.frames, clock.interval_ms, clock.looping), (3, 20, true));
    }

    #[test]
    fn animation_rejects_a_broken_playlist() {
        let error = |text: &str| format!("{:#}", Animation::parse(text.as_bytes()).expect_err("must fail"));
        assert!(error(r#"<layer fps="0" begin="0" end="0" continue="true" count="0"><frame no="0" layer="0"/></layer>"#).contains("outside 1..=1000"));
        assert!(error(r#"<layer fps="30" begin="0" end="1" continue="true" count="0"><frame no="0" layer="0"/></layer>"#).contains("1 frames"));
        assert!(error(r#"<layer fps="30" begin="0" end="1" continue="maybe" count="0"><frame no="0" layer="0"/><frame no="1" layer="1"/></layer>"#).contains("not true/false"));
        assert!(error(r#"<layer fps="30" begin="0" end="1" continue="true"><frame no="0" layer="0"/><frame no="1" layer="1"/></layer>"#).contains("no `count`"));
    }
}
