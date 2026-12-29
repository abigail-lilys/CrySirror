// SPDX-License-Identifier: MPL-2.0
//! The configuration screen of the late residents: action104 calls
//! RetouchSystem::config (late 0x194ac0), which picks the layout named by
//! the first `res/c/settings.proxy.rnf` entry whose condition holds (else
//! `res/c/settings.layout.rnf`), shows it as a RetouchSelectView and runs
//! its select loop, dispatching item actions through the action table.
//!
//! Layout text (0xfaba0/0xf97b0/0xf8750): `layers=`, `pages=` with
//! `page.N.layers/inputLayers/locate`, `layer.N.create` (1 image, 2
//! container, 4 text sample), `layer.N.draw.K=cond,image,lid,x,y`, and per
//! item `create/action/relate`. Item type 0 is a button (3 cells) or a
//! check button (6 cells, the second row for state 1); types 4/5/6 are
//! sliders (5 adds a text sample, 6 a linked test button). An item's value
//! source (flags >> 28 with an id, sub_101BFEE0) reads the setting it shows.
//!
//! Handled actions: 51 (return), 57 (page change, radio group with an
//! optional register; voice-set and test-voice forms keep only the group
//! state), 58 (flag toggles), 61/70 (auto and text speeds), 62/64/71
//! (music, effect and environment-voice volume and mute), 65 (voice master,
//! per-character volume and mute), 124 (window size, not available here),
//! 142 (full screen state), 250 (settings file reload), 254 (window
//! transparency value). Test play, the text-sample layer, popups' timing
//! and the voice-set sound selection are not reproduced.
use crate::{
    branch::Condition,
    native_numbers::integer2011,
    panel_animation::Kind,
    registers::{Registers, Value},
    script_view::{asset, fields, id_list},
    select_items::Panels,
};
use anyhow::{Context, Result, bail, ensure};
use crysirror_core::{
    service::{HostServices, InputFrame, buttons},
    state::ClientId,
};
use serde_json::{Value as Json, json};
use std::collections::{BTreeMap, BTreeSet};

pub(super) const PROXY: &str = "res/c/settings.proxy.rnf";
pub(super) const LAYOUT: &str = "res/c/settings.layout.rnf";
/// Engine ids of item parts: base + slot * 4096 + item * 16 + part.
const BASE: u32 = 0x4643_0000;
const POPUP: u32 = BASE + 0x0010_0000;
/// layers.show's fade time when the layout gives none.
const FADE_MS: u64 = 400;

fn part_id(slot: u8, item: u8, part: u32) -> u32 {
    BASE + u32::from(slot) * 4096 + u32::from(item) * 16 + part
}
/// Draw-list images take the ids below every item's parts (items are 1..),
/// so they sort under the items, as the native layer surface does.
fn draw_id(slot: u8, k: usize) -> u32 {
    BASE + u32::from(slot) * 4096 + (k as u32 & 15)
}

/// `key=value` lines; a `;` after white space starts a comment, and the
/// other lines of a `<-- ... -->` block continue the key before them.
pub(super) fn keys(raw: &[u8]) -> BTreeMap<String, Vec<u8>> {
    let mut out: BTreeMap<String, Vec<u8>> = BTreeMap::new();
    let mut last: Option<String> = None;
    let mut block = false;
    for line in raw.split(|b| *b == b'\n') {
        let cut = line
            .windows(2)
            .position(|w| w[1] == b';' && matches!(w[0], b' ' | b'\t'))
            .map_or(line, |i| &line[..i]);
        let line = if cut.first() == Some(&b';') { &[][..] } else { cut.trim_ascii() };
        if line.starts_with(b"<--") {
            block = true;
            continue;
        }
        if line.starts_with(b"-->") {
            block = false;
            continue;
        }
        if line.is_empty() {
            continue;
        }
        let keyed = line.first().is_some_and(u8::is_ascii_alphabetic) && line.contains(&b'=');
        if block && !keyed {
            if let Some(key) = &last {
                let value = out.entry(key.clone()).or_default();
                if !value.is_empty() {
                    value.push(b'\n');
                }
                value.extend_from_slice(line);
            }
            continue;
        }
        let Some(eq) = line.iter().position(|b| *b == b'=') else { continue };
        let key = String::from_utf8_lossy(line[..eq].trim_ascii()).to_ascii_lowercase();
        out.entry(key.clone()).or_insert_with(|| line[eq + 1..].trim_ascii().to_vec());
        last = Some(key);
    }
    out
}

/// The layout a proxy file selects (`proxy=N`, `proxy.K=condition,path`).
pub(super) fn proxy_layout(raw: &[u8], regs: &Registers) -> Result<Option<String>> {
    let k = keys(raw);
    let count = k.get("proxy").map_or(0, |v| integer2011(v));
    for i in 0..count.max(0) {
        let Some(entry) = k.get(&format!("proxy.{i}")) else { continue };
        let f = fields(entry, 2);
        ensure!(f.len() == 2, "short ExHibit settings proxy entry");
        if f[0].is_empty() || f[0] == b"*" || Condition::for_abi(f[0], 3)?.matches(regs)? {
            return Ok(Some(asset(f[1])?));
        }
    }
    Ok(None)
}

#[derive(Clone, Debug, PartialEq)]
enum Background {
    None,
    Image(String),
    Rect([i32; 2]),
    /// Type 4: the text sample (pa.* parameters); a container here.
    Text([i32; 2]),
}

/// An item's value source (this[42] >> 28 with this[22], sub_101BFEE0).
#[derive(Debug, PartialEq)]
struct Source {
    kind: u32,
    id: i32,
    condition: Option<Condition>,
}

#[derive(Debug, PartialEq)]
struct Number {
    atlas: String,
    cells: u32,
    at: [i32; 2],
    digits: u32,
}

#[derive(Debug, PartialEq)]
struct Slider {
    size: [i32; 2],
    /// Values at the track's start and end (this[25], this[23]).
    span: [i32; 2],
    track: [i32; 2],
    delta: [i32; 2],
    thumb: String,
    thumb_cells: u32,
    bar: String,
    flags: u32,
    source: Source,
    number: Option<Number>,
}

#[derive(Debug, PartialEq)]
enum ItemKind {
    Button { atlas: String, cells: u32, source: Option<Source> },
    Slider(Box<Slider>),
}

#[derive(Debug, PartialEq)]
struct Action {
    code: i32,
    args: [i32; 4],
    text: Vec<u8>,
}

#[derive(Debug, PartialEq)]
struct Item {
    id: u8,
    origin: [i32; 2],
    visible: Condition,
    disabled: Condition,
    kind: ItemKind,
    action: Action,
    /// relate type 0: an image shown on a layer while the item is focused.
    popup: Option<(i32, [i32; 2], String)>,
    /// relate type -1: images drawn with the item.
    marks: Vec<(i32, [i32; 2], String)>,
}

#[derive(Debug, PartialEq)]
struct Draw {
    when: Condition,
    image: String,
    lid: i32,
    at: [i32; 2],
}

#[derive(Debug, PartialEq)]
struct Layer {
    lid: i32,
    background: Background,
    origin: [i32; 2],
    level: u8,
    items: Vec<Item>,
    draws: Vec<Draw>,
}

#[derive(Debug, Default, PartialEq)]
struct Page {
    layers: Vec<i32>,
    input: Vec<i32>,
}

#[derive(Debug, Default, PartialEq)]
pub(super) struct Layout {
    layers: Vec<Layer>,
    pages: Vec<Page>,
    show_ms: u64,
}

fn number(raw: Option<&&[u8]>) -> i32 {
    raw.map_or(0, |v| integer2011(v))
}

fn condition(raw: &[u8]) -> Result<Condition> {
    Condition::for_abi(raw, 3)
}

fn relate(raw: &[u8], item: &mut Item) -> Result<()> {
    for line in raw.split(|b| *b == b'\n') {
        let f = fields(line, 8);
        if f.len() < 6 {
            continue;
        }
        let entry = (integer2011(f[1]), [integer2011(f[3]), integer2011(f[4])], asset(f[5])?);
        match integer2011(f[0]) {
            0 => item.popup = Some(entry),
            -1 => item.marks.push(entry),
            t => bail!("unsupported ExHibit view relate type {t}"),
        }
    }
    Ok(())
}

impl Layout {
    pub fn parse(raw: &[u8]) -> Result<Self> {
        let keys = keys(raw);
        let get = |k: &str| keys.get(k).map(Vec::as_slice);
        let lids = id_list(get("layers").context("ExHibit settings layout without layers")?)?;
        let show_ms = get("layers.show").map_or(FADE_MS, |v| integer2011(v).max(0) as u64);
        let mut pages = Vec::new();
        for p in 0..get("pages").map_or(0, integer2011).max(0) {
            pages.push(Page {
                layers: get(&format!("page.{p}.layers")).map_or(Ok(Vec::new()), id_list)?,
                input: get(&format!("page.{p}.inputlayers")).map_or(Ok(Vec::new()), id_list)?,
            });
        }
        let mut layers = Vec::new();
        for lid in lids {
            let create = get(&format!("layer.{lid}.create"))
                .with_context(|| format!("ExHibit settings layer {lid} has no create record"))?;
            let f = fields(create, 13);
            let n = |i: usize| number(f.get(i));
            let (background, origin, level) = match n(0) {
                -1 => (Background::None, [0, 0], 16),
                1 => (Background::Image(asset(f.get(3).context("short ExHibit settings image layer")?)?), [n(1), n(2)], n(4)),
                2 => (Background::Rect([n(3), n(4)]), [n(1), n(2)], n(7)),
                4 => (Background::Text([n(3), n(4)]), [n(1), n(2)], n(7)),
                t => bail!("unsupported ExHibit settings layer type {t}"),
            };
            let mut items = Vec::new();
            for id in get(&format!("layer.{lid}.items")).map_or(Ok(Vec::new()), id_list)? {
                let key = |s: &str| get(&format!("layer.{lid}.item.{id}.{s}"));
                let (Some(create), Some(action)) = (key("create"), key("action")) else { continue };
                let mut item = parse_item(create, action)?;
                if let Some(raw) = key("relate") {
                    relate(raw, &mut item)?;
                }
                items.push(item);
            }
            let mut draws = Vec::new();
            for k in get(&format!("layer.{lid}.draw")).map_or(Ok(Vec::new()), id_list)? {
                let Some(raw) = get(&format!("layer.{lid}.draw.{k}")) else { continue };
                let f = fields(raw, 6);
                ensure!(f.len() >= 5, "short ExHibit settings draw entry");
                draws.push(Draw { when: condition(f[0])?, image: asset(f[1])?, lid: integer2011(f[2]), at: [integer2011(f[3]), integer2011(f[4])] });
            }
            layers.push(Layer { lid, background, origin, level: level.clamp(0, 16) as u8, items, draws });
        }
        Ok(Self { layers, pages, show_ms })
    }
}

fn parse_item(create: &[u8], action: &[u8]) -> Result<Item> {
    let c = fields(create, 40);
    let n = |i: usize| number(c.get(i));
    let text = |i: usize| -> Result<&[u8]> { c.get(i).copied().context("short ExHibit settings item") };
    let id = u8::try_from(n(3)).ok().filter(|i| *i > 0).context("unsupported ExHibit settings item id")?;
    let a = fields(action, 6);
    ensure!(a.len() == 6, "short ExHibit settings item action");
    let action = Action {
        code: integer2011(a[0]),
        args: std::array::from_fn(|i| integer2011(a[i + 1])),
        text: if a[5] == b"NULL" { Vec::new() } else { a[5].to_vec() },
    };
    let kind = match n(0) {
        0 => {
            ensure!(c.len() >= 11, "short ExHibit settings button");
            let flags = n(8) as u32;
            let cells = match n(9) {
                1 => 3,
                2 => 6,
                k => bail!("unsupported ExHibit settings button cells {k}"),
            };
            ensure!((flags >> 16) & 3 == 0, "unsupported ExHibit settings indirect value source");
            let source = match flags >> 28 {
                0 => None,
                4 => Some(Source { kind: 4, id: 0, condition: Some(condition(text(10)?)?) }),
                kind => Some(Source { kind, id: n(10), condition: None }),
            };
            ItemKind::Button { atlas: asset(text(6)?)?, cells, source }
        }
        t @ 4..=6 => {
            ensure!(c.len() >= 32, "short ExHibit settings slider");
            let flags = n(23) as u32;
            ensure!((flags >> 16) & 3 == 0 && !matches!(flags >> 28, 0 | 4),
                "unsupported ExHibit settings slider value source {flags:#x}");
            let _ = t;
            let number = (n(29) > 0).then(|| -> Result<Number> {
                Ok(Number { atlas: asset(text(25)?)?, cells: n(26).max(1) as u32, at: [n(27), n(28)], digits: n(29) as u32 })
            }).transpose()?;
            ItemKind::Slider(Box::new(Slider {
                size: [n(6), n(7)],
                span: [n(8), n(9)],
                track: [n(12), n(13)],
                delta: [n(14), n(15)],
                thumb: asset(text(16)?)?,
                thumb_cells: n(17).max(1) as u32,
                bar: asset(text(20)?)?,
                flags,
                source: Source { kind: flags >> 28, id: n(11), condition: None },
                number,
            }))
        }
        t => bail!("unsupported ExHibit settings item type {t}"),
    };
    Ok(Item {
        id,
        origin: [n(4), n(5)],
        visible: condition(text(1)?)?,
        disabled: condition(text(2)?)?,
        kind,
        action,
        popup: None,
        marks: Vec::new(),
    })
}

/// Settings the registers do not hold.
#[derive(Debug)]
pub(super) struct State {
    pub fullscreen: bool,
    /// isMuteEffect(16) and (80).
    pub effect_mute: [bool; 2],
    pub voice_mute: BTreeSet<i32>,
    pub window_fade: i32,
    pub movie_volume: i32,
    pub option_67: bool,
}
impl Default for State {
    fn default() -> Self {
        Self { fullscreen: false, effect_mute: [false; 2], voice_mute: BTreeSet::new(),
            window_fade: 0, movie_volume: 256, option_67: false }
    }
}

fn sreg(regs: &Registers, i: i32) -> Result<i32> {
    regs.read(Value::System(i))
}

/// defaultSkipMode: 2 (unread too) while sreg 10's high nibble is set
/// (action145, action057 0x40000).
fn skip_mode(regs: &Registers) -> Result<i32> {
    Ok(if sreg(regs, 10)? & 0xf0 != 0 { 2 } else { 1 })
}
fn set_skip_mode(regs: &mut Registers, mode: i32) -> Result<()> {
    let old = sreg(regs, 10)?;
    regs.set_system(10, (old & !0xf0) | if mode == 2 { 0x10 } else { 0 })
}

/// sub_101BFEE0.
fn source_value(src: &Source, regs: &Registers, st: &State) -> Result<i32> {
    let v = src.id;
    let invert = (v >> 8) & 1 != 0;
    let b = |x: bool| i32::from(x != invert);
    Ok(match src.kind {
        1 => if (0..32).contains(&v) { regs.read(Value::Flag(v))? } else { 0 },
        2 => if v < 0 { 0 } else { regs.read(Value::RelativeSystem(v.wrapping_add(1_000_000)))? },
        3 => match v & 0xff {
            1 => sreg(regs, 12)?,
            2 => sreg(regs, 13)?,
            3 => b((sreg(regs, 30)? >> 16) & 1 != 0),
            4 => ((sreg(regs, 31)? as u32) >> 16) as i32,
            5 => b(st.effect_mute[0]),
            6 => ((sreg(regs, 33)? as u32) >> 16) as i32,
            7 => b((sreg(regs, 30)? >> 18) & 1 != 0),
            8 => ((sreg(regs, 32)? as u32) >> 16) as i32,
            9 => regs.read(Value::RelativeSystem(1_000_005))?,
            10 => i32::from(st.fullscreen == invert),
            11 => b(st.fullscreen),
            12 => b(skip_mode(regs)? == 1),
            13 => b(skip_mode(regs)? == 2),
            14 => b(regs.read(Value::SystemFlag(3))? != 0),
            15 => b((sreg(regs, 30)? >> 20) & 1 != 0),
            16 => ((sreg(regs, 35)? as u32) >> 16) as i32,
            17 => ((sreg(regs, 36)? as u32) >> 16) as i32,
            18 => st.movie_volume,
            19 => st.window_fade,
            20 => b(st.effect_mute[1]),
            21 => ((sreg(regs, 37)? as u32) >> 16) as i32,
            22 => b(sreg(regs, 10)? & 0xf != 0),
            23 => b(sreg(regs, 11)? != 0),
            24 => b(st.option_67),
            25 => {
                let master = sreg(regs, 9)?;
                if master & 0x8000 != 0 { master & 0x7fff } else { 256 }
            }
            26 => 256,
            _ => 0,
        },
        4 => i32::from(src.condition.as_ref().map_or(Ok(false), |c| c.matches(regs))?),
        5 => voice_volume(regs, v)?,
        6 => b(st.voice_mute.contains(&(v & 0xff))),
        7 => regs.read(Value::SystemFlag(v))?,
        8 => regs.read(Value::Local(v))?,
        _ => 0,
    })
}

fn voice_volume(regs: &Registers, id: i32) -> Result<i32> {
    Ok(if sreg(regs, 30)? & 1 != 0 { sreg(regs, 44 + 2 * id)? } else { ((sreg(regs, 34)? as u32) >> 16) as i32 })
}

/// sub_1022DA00: a percentage of `range`, rounded half up.
fn convert(p: i32, range: i32, invert: bool) -> i32 {
    let v = range.wrapping_mul(if invert { 100 - p } else { p });
    v / 100 + i32::from(v % 100 >= 50)
}
fn unconvert(raw: i32, range: i32, invert: bool) -> i32 {
    if range == 0 {
        return 0;
    }
    let p = (raw.wrapping_mul(100) + range / 2) / range;
    if invert { 100 - p } else { p }
}

struct Live {
    layer: usize,
    item: usize,
    visible: bool,
    enable: bool,
    state: i32,
    /// Slider percentage.
    value: i32,
}

/// What the screen asks of the VM.
pub(super) enum Outcome {
    Waiting,
    /// Load this settings file, then call `refresh`.
    LoadSettings(String),
    Closed,
}

pub(super) struct Screen {
    layout: Layout,
    late: bool,
    slots: Vec<u8>,
    live: Vec<Live>,
    page: usize,
    hover: Option<usize>,
    pressed: Option<usize>,
    dragging: Option<usize>,
    popup: bool,
    fade: Option<(u64, bool)>,
    /// Host ids of the parts on screen.
    present: BTreeSet<u32>,
}

impl Screen {
    pub fn open(layout: Layout, late: bool, h: &mut dyn HostServices, c: ClientId, panels: &mut Panels,
        regs: &Registers, st: &State) -> Result<Self> {
        let mut slots = Vec::new();
        for layer in &layout.layers {
            let alias = if late {
                crate::view_definitions::layer_late(layer.lid)?
            } else {
                crate::view_definitions::layer2011(layer.lid)?
            };
            let slot = u8::try_from(alias).ok().filter(|s| *s < 0xe9).context("unsupported ExHibit settings layer")?;
            match &layer.background {
                Background::Image(path) => {
                    let size = h.image_size(c, path)?;
                    panels.define_asset(h, c, slot, layer.origin, size, 0, path)?;
                }
                Background::Rect([w, height]) | Background::Text([w, height]) => {
                    panels.define_group(h, c, slot, layer.origin, [*w as u32, *height as u32], 0)?;
                }
                Background::None => panels.define_group(h, c, slot, layer.origin, [0, 0], 0)?,
            }
            slots.push(slot);
        }
        let mut live = Vec::new();
        for (li, layer) in layout.layers.iter().enumerate() {
            for (ii, _) in layer.items.iter().enumerate() {
                live.push(Live { layer: li, item: ii, visible: true, enable: true, state: 0, value: 0 });
            }
        }
        let mut screen = Self { layout, late, slots, live, page: 0, hover: None, pressed: None, dragging: None, popup: false,
            fade: Some((h.now_ms(), true)), present: BTreeSet::new() };
        // Visibility and enable come from the item conditions at creation;
        // actions then change them (the select-view counters).
        for l in &mut screen.live {
            let item = &screen.layout.layers[l.layer].items[l.item];
            l.visible = item.visible.matches(regs)?;
            l.enable = !item.disabled.matches(regs)?;
        }
        screen.refresh(h, c, regs, st)?;
        screen.set_page(h, c, panels, 0)?;
        Ok(screen)
    }

    fn slot_of(&self, lid: i32) -> Option<u8> {
        self.layout.layers.iter().position(|l| l.lid == lid).map(|i| self.slots[i])
    }

    fn on_page(&self, layer: usize) -> bool {
        let lid = self.layout.layers[layer].lid;
        let paged = self.layout.pages.iter().any(|p| p.layers.contains(&lid));
        !paged || self.layout.pages.get(self.page).is_some_and(|p| p.layers.contains(&lid))
    }

    fn accepts_input(&self, layer: usize) -> bool {
        let lid = self.layout.layers[layer].lid;
        match self.layout.pages.get(self.page) {
            Some(p) if !p.input.is_empty() => p.input.contains(&lid),
            _ => self.on_page(layer),
        }
    }

    fn set_page(&mut self, h: &mut dyn HostServices, c: ClientId, panels: &mut Panels, page: usize) -> Result<()> {
        self.page = page.min(self.layout.pages.len().saturating_sub(1));
        self.clear_popup(h, c)?;
        if self.fade.is_none() {
            for (i, layer) in self.layout.layers.iter().enumerate() {
                let level = if self.on_page(i) { i32::from(layer.level) } else { 0 };
                panels.set_values(h, c, self.slots[i], Kind::Fade, [level, 0])?;
            }
        }
        Ok(())
    }

    /// Re-read every item's state and value and redraw.
    pub fn refresh(&mut self, h: &mut dyn HostServices, c: ClientId, regs: &Registers, st: &State) -> Result<()> {
        for i in 0..self.live.len() {
            let (li, ii) = (self.live[i].layer, self.live[i].item);
            let item = &self.layout.layers[li].items[ii];
            let (state, value) = match &item.kind {
                ItemKind::Button { source, .. } => {
                    (source.as_ref().map_or(Ok(0), |s| source_value(s, regs, st))?, 0)
                }
                ItemKind::Slider(s) => (0, slider_percent(s, &item.action, regs, st)?),
            };
            let l = &mut self.live[i];
            (l.state, l.value) = (i32::from(state != 0), value);
            self.draw_item(h, c, i)?;
        }
        self.draw_lists(h, c, regs)
    }

    fn draw_lists(&mut self, h: &mut dyn HostServices, c: ClientId, regs: &Registers) -> Result<()> {
        let mut ops = Vec::new();
        for (li, layer) in self.layout.layers.iter().enumerate() {
            for (k, d) in layer.draws.iter().enumerate() {
                let slot = self.slot_of(d.lid).unwrap_or(self.slots[li]);
                let id = draw_id(self.slots[li], k);
                if d.when.matches(regs)? {
                    let size = h.image_size(c, &d.image)?;
                    ops.push(json!({"op":"put","layer":{"id":id,"parent":256 + u32::from(slot),"order":[2,slot],
                        "rect":[d.at[0],d.at[1],size[0],size[1]],"paint":{"kind":"image","asset":d.image}}}));
                } else {
                    ops.push(json!({"op":"remove_if_present","id":id}));
                }
            }
        }
        self.submit(h, c, ops)
    }

    fn draw_item(&mut self, h: &mut dyn HostServices, c: ClientId, i: usize) -> Result<()> {
        let l = &self.live[i];
        let item = &self.layout.layers[l.layer].items[l.item];
        let slot = self.slots[l.layer];
        let parent = 256 + u32::from(slot);
        let focused = self.hover == Some(i) || self.dragging == Some(i);
        let mut ops = Vec::new();
        for (k, (lid, at, image)) in item.marks.iter().enumerate() {
            let id = part_id(slot, item.id, 15 - k as u32);
            if l.visible {
                let size = h.image_size(c, image)?;
                let owner = self.slot_of(*lid).unwrap_or(slot);
                ops.push(json!({"op":"put","layer":{"id":id,"parent":256 + u32::from(owner),"order":[2,owner],
                    "rect":[at[0],at[1],size[0],size[1]],"paint":{"kind":"image","asset":image}}}));
            } else {
                ops.push(json!({"op":"remove_if_present","id":id}));
            }
        }
        if !l.visible {
            for part in 0..12 {
                ops.push(json!({"op":"remove_if_present","id":part_id(slot, item.id, part)}));
            }
            return self.submit(h, c, ops);
        }
        match &item.kind {
            ItemKind::Button { atlas, cells, .. } => {
                // One row of cells: idle, focused, disabled, then the same
                // three for state 1 in a six-cell atlas.
                let size = h.image_size(c, atlas)?;
                let cell = if !l.enable { 2 } else { u32::from(focused) } + if *cells == 6 && l.state != 0 { 3 } else { 0 };
                ops.push(json!({"op":"put","layer":{"id":part_id(slot, item.id, 0),"parent":parent,"order":[2,slot],
                    "rect":[item.origin[0],item.origin[1],size[0] / cells,size[1]],
                    "uv":uv(cell, 0, *cells, 1),"paint":{"kind":"image","asset":atlas}}}));
            }
            ItemKind::Slider(s) => {
                let [x, y] = item.origin;
                let start = [x + s.track[0], y + s.track[1]];
                let t = position(s, l.value);
                let at = [start[0] + (s.delta[0] as f32 * t) as i32, start[1] + (s.delta[1] as f32 * t) as i32];
                // The bar's first rows (idle, focused, disabled) fill the
                // track up to the thumb.
                let bar = h.image_size(c, &s.bar)?;
                let vertical = s.delta[0] == 0;
                let row = if !l.enable { 2 } else { u32::from(focused) };
                let fill = if vertical { (at[1] - start[1]).abs() } else { at[0] - start[0] };
                if fill > 0 {
                    let (rect, uv) = if vertical {
                        let cw = bar[0] as f32 / 4.;
                        let top = at[1].min(start[1]);
                        ([x, top, cw as i32, fill], [row as f32 / 4., (top - y) as f32 / bar[1] as f32, (row + 1) as f32 / 4., (top - y + fill) as f32 / bar[1] as f32])
                    } else {
                        let rh = bar[1] as f32 / 4.;
                        ([start[0], y, fill, rh as i32], [(start[0] - x) as f32 / bar[0] as f32, row as f32 / 4., (start[0] - x + fill) as f32 / bar[0] as f32, (row + 1) as f32 / 4.])
                    };
                    ops.push(json!({"op":"put","layer":{"id":part_id(slot, item.id, 0),"parent":parent,"order":[2,slot],
                        "rect":rect,"uv":uv,"paint":{"kind":"image","asset":s.bar}}}));
                } else {
                    ops.push(json!({"op":"remove_if_present","id":part_id(slot, item.id, 0)}));
                }
                let thumb = h.image_size(c, &s.thumb)?;
                let (w, height) = (thumb[0] / s.thumb_cells, thumb[1]);
                let center = if vertical { [x + s.size[0] / 2, at[1]] } else { [at[0], y + s.size[1] / 2] };
                ops.push(json!({"op":"put","layer":{"id":part_id(slot, item.id, 1),"parent":parent,"order":[2,slot],
                    "rect":[center[0] - w as i32 / 2, center[1] - height as i32 / 2, w, height],
                    "uv":uv(u32::from(focused).min(s.thumb_cells - 1), 0, s.thumb_cells, 1),"paint":{"kind":"image","asset":s.thumb}}}));
                if let Some(n) = &s.number {
                    let size = h.image_size(c, &n.atlas)?;
                    let cw = size[0] / n.cells;
                    let text = l.value.max(0).to_string();
                    let digits = text.len().min(n.digits as usize);
                    for d in 0..n.digits as usize {
                        let id = part_id(slot, item.id, 2 + d as u32);
                        // Right aligned; leading places stay empty.
                        let Some(k) = d.checked_sub(n.digits as usize - digits) else {
                            ops.push(json!({"op":"remove_if_present","id":id}));
                            continue;
                        };
                        let digit = u32::from(text.as_bytes()[text.len() - digits + k] - b'0');
                        ops.push(json!({"op":"put","layer":{"id":id,"parent":parent,"order":[2,slot],
                            "rect":[n.at[0] + (d as u32 * cw) as i32, n.at[1], cw, size[1]],
                            "uv":uv(digit, 0, n.cells, 1),"paint":{"kind":"image","asset":n.atlas}}}));
                    }
                }
            }
        }
        self.submit(h, c, ops)
    }

    /// Submit part ops; `remove_if_present` only removes a part on screen.
    fn submit(&mut self, h: &mut dyn HostServices, c: ClientId, ops: Vec<Json>) -> Result<()> {
        let mut out = Vec::with_capacity(ops.len());
        for mut op in ops {
            match op["op"].as_str() {
                Some("put") => {
                    if let Some(id) = op["layer"]["id"].as_u64() {
                        self.present.insert(id as u32);
                    }
                }
                Some("remove_if_present") => {
                    if !op["id"].as_u64().is_some_and(|id| self.present.remove(&(id as u32))) {
                        continue;
                    }
                    op["op"] = json!("remove");
                }
                Some("remove") => {
                    if let Some(id) = op["id"].as_u64() {
                        self.present.remove(&(id as u32));
                    }
                }
                _ => {}
            }
            out.push(op);
        }
        submit(h, c, out)
    }

    fn clear_popup(&mut self, h: &mut dyn HostServices, c: ClientId) -> Result<()> {
        if std::mem::take(&mut self.popup) {
            submit(h, c, vec![json!({"op":"remove","id":POPUP})])?;
        }
        Ok(())
    }

    fn show_popup(&mut self, h: &mut dyn HostServices, c: ClientId, i: usize) -> Result<()> {
        self.clear_popup(h, c)?;
        let l = &self.live[i];
        let Some((lid, at, image)) = &self.layout.layers[l.layer].items[l.item].popup else { return Ok(()) };
        let Some(slot) = self.slot_of(*lid) else { return Ok(()) };
        let size = h.image_size(c, image)?;
        submit(h, c, vec![json!({"op":"put","layer":{"id":POPUP,"parent":256 + u32::from(slot),"order":[2,slot],
            "rect":[at[0],at[1],size[0],size[1]],"paint":{"kind":"image","asset":image}}})])?;
        self.popup = true;
        Ok(())
    }

    fn hit(&self, panels: &Panels, [px, py]: [i32; 2], h: &mut dyn HostServices, c: ClientId) -> Result<Option<usize>> {
        for (i, l) in self.live.iter().enumerate().rev() {
            if !l.visible || !l.enable || !self.accepts_input(l.layer) {
                continue;
            }
            let item = &self.layout.layers[l.layer].items[l.item];
            let (origin, _) = panels.rect(self.slots[l.layer]).unwrap_or(([0, 0], [0, 0]));
            let size = match &item.kind {
                ItemKind::Button { atlas, cells, .. } => {
                    let s = h.image_size(c, atlas)?;
                    [(s[0] / cells) as i32, s[1] as i32]
                }
                ItemKind::Slider(s) => s.size,
            };
            let [x, y] = [origin[0] + item.origin[0], origin[1] + item.origin[1]];
            if px >= x && px < x + size[0] && py >= y && py < y + size[1] {
                return Ok(Some(i));
            }
        }
        Ok(None)
    }

    fn slider_value_at(&self, panels: &Panels, i: usize, [px, py]: [i32; 2]) -> Option<i32> {
        let l = &self.live[i];
        let item = &self.layout.layers[l.layer].items[l.item];
        let ItemKind::Slider(s) = &item.kind else { return None };
        let (origin, _) = panels.rect(self.slots[l.layer])?;
        let start = [origin[0] + item.origin[0] + s.track[0], origin[1] + item.origin[1] + s.track[1]];
        let (along, length) = if s.delta[0] != 0 { (px - start[0], s.delta[0]) } else { (py - start[1], s.delta[1]) };
        let t = (along as f32 / length as f32).clamp(0., 1.);
        Some(s.span[0] + ((s.span[1] - s.span[0]) as f32 * t).round() as i32)
    }

    /// One pass of the select loop.
    #[allow(clippy::too_many_arguments)]
    pub fn poll(&mut self, h: &mut dyn HostServices, c: ClientId, panels: &mut Panels, regs: &mut Registers,
        st: &mut State, input: InputFrame, pointer: Option<[i32; 2]>) -> Result<Outcome> {
        let now = h.now_ms();
        if let Some((start, showing)) = self.fade {
            let ms = self.layout.show_ms.max(1);
            let age = now.saturating_sub(start).min(ms);
            for (i, layer) in self.layout.layers.iter().enumerate() {
                let target = if showing && !self.on_page(i) { 0 } else { u64::from(layer.level) };
                let reached = target * age / ms;
                let level = if showing { reached } else { target - reached };
                panels.set_values(h, c, self.slots[i], Kind::Fade, [level as i32, 0])?;
            }
            if age < ms {
                return Ok(Outcome::Waiting);
            }
            self.fade = None;
            if !showing {
                self.remove(h, c, panels)?;
                return Ok(Outcome::Closed);
            }
        }
        let hit = match pointer {
            Some(p) => self.hit(panels, p, h, c)?,
            None => None,
        };
        if let (Some(i), Some(p)) = (self.dragging, pointer) {
            if input.buttons_down & buttons::MOUSE_LEFT == 0 {
                self.dragging = None;
                self.draw_item(h, c, i)?;
            } else if let Some(v) = self.slider_value_at(panels, i, p) && v != self.live[i].value {
                self.live[i].value = v;
                self.draw_item(h, c, i)?;
                if let Some(out) = self.act(h, c, panels, regs, st, i)? {
                    return Ok(out);
                }
            }
        }
        if hit != self.hover && self.dragging.is_none() {
            let old = std::mem::replace(&mut self.hover, hit);
            if let Some(i) = old {
                self.draw_item(h, c, i)?;
            }
            match hit {
                Some(i) => {
                    self.draw_item(h, c, i)?;
                    self.show_popup(h, c, i)?;
                }
                None => self.clear_popup(h, c)?,
            }
        }
        if input.buttons_pressed & buttons::MOUSE_LEFT != 0 {
            self.pressed = hit;
            if let (Some(i), Some(p)) = (hit, pointer) {
                let l = &self.live[i];
                if let ItemKind::Slider(_) = self.layout.layers[l.layer].items[l.item].kind {
                    self.dragging = Some(i);
                    if let Some(v) = self.slider_value_at(panels, i, p) {
                        self.live[i].value = v;
                        self.draw_item(h, c, i)?;
                        if let Some(out) = self.act(h, c, panels, regs, st, i)? {
                            return Ok(out);
                        }
                    }
                }
            }
        } else if input.buttons_down & buttons::MOUSE_LEFT == 0 && let Some(i) = self.pressed.take() {
            let l = &self.live[i];
            let is_button = matches!(self.layout.layers[l.layer].items[l.item].kind, ItemKind::Button { .. });
            if is_button && Some(i) == hit {
                if let ItemKind::Button { cells: 6, source: Some(_), .. } = self.layout.layers[l.layer].items[l.item].kind {
                    self.live[i].state ^= 1;
                }
                if let Some(out) = self.act(h, c, panels, regs, st, i)? {
                    return Ok(out);
                }
            }
        }
        // The right button and Escape leave the screen (0x20000 class 27).
        if input.buttons_pressed & (buttons::MOUSE_RIGHT | buttons::ESCAPE) != 0 {
            self.close(h);
        }
        Ok(Outcome::Waiting)
    }

    fn close(&mut self, h: &mut dyn HostServices) {
        if self.fade.is_none() {
            self.fade = Some((h.now_ms(), false));
        }
    }

    fn remove(&mut self, h: &mut dyn HostServices, c: ClientId, panels: &mut Panels) -> Result<()> {
        self.clear_popup(h, c)?;
        for slot in &self.slots {
            panels.remove(h, c, *slot)?;
        }
        Ok(())
    }

    /// RetouchSystem::action for item `i`'s action.
    #[allow(clippy::too_many_arguments)]
    fn act(&mut self, h: &mut dyn HostServices, c: ClientId, panels: &mut Panels, regs: &mut Registers,
        st: &mut State, i: usize) -> Result<Option<Outcome>> {
        let l = &self.live[i];
        let a = &self.layout.layers[l.layer].items[l.item].action;
        let (code, args, text) = (a.code, a.args, a.text.clone());
        self.run_action(h, c, panels, regs, st, i, code, args, text)
    }

    /// One action with item `i` as its value and state source.
    #[allow(clippy::too_many_arguments)]
    fn run_action(&mut self, h: &mut dyn HostServices, c: ClientId, panels: &mut Panels, regs: &mut Registers,
        st: &mut State, i: usize, code: i32, args: [i32; 4], text: Vec<u8>) -> Result<Option<Outcome>> {
        let (state, value) = (self.live[i].state, self.live[i].value);
        let flags = args[1] as u32;
        let scaled = |range: i32| if flags & 0xc0 != 0 { convert(value, range, flags & 0xc0 == 0x80) } else { value };
        let packed = |v: i32| (v << 16) | (v & 0xffff);
        match code {
            51 => {
                self.close(h);
                return Ok(None);
            }
            57 => {
                // Group: lid, item ranges (`a-b` or `a;b;...`), register, sound list.
                let f = fields(&text, 4);
                if flags & 1 != 0 && f.len() >= 2 {
                    let lid = integer2011(f[0]);
                    let mut ids = Vec::new();
                    for part in f[1].split(|b| *b == b';') {
                        ids.extend(id_list(part)?);
                    }
                    for (k, other) in self.live.iter_mut().enumerate() {
                        let it = &self.layout.layers[other.layer].items[other.item];
                        if self.layout.layers[other.layer].lid == lid && ids.contains(&i32::from(it.id)) {
                            other.enable = k != i;
                        }
                    }
                }
                if let Some(reg) = f.get(2).filter(|r| !r.is_empty() && *r != b"-1") {
                    regs.assign(Value::expression(reg)?, args[2])?;
                }
                if flags & 0x20000 != 0 {
                    st.fullscreen = args[2] != 0;
                }
                if flags & 0x40000 != 0 {
                    set_skip_mode(regs, if args[2] != 0 { 2 } else { 1 })?;
                }
                if flags & 0x10_0000 != 0 {
                    self.set_page(h, c, panels, args[2].max(0) as usize)?;
                }
            }
            58 => {
                let on = if args[2] & 1 != 0 { state == 0 } else { state != 0 };
                let target = args[1];
                match [0, 1, 2, 3, 5, 5, 5, 5, 5, 5, 5, 5, 5, 5, 5, 4][((args[2] >> 8) & 0xf) as usize] {
                    0 => regs.change(crate::registers::action2011(format!("340,-1,{target},{},0,0,*", i32::from(on)).as_bytes())?)?,
                    1 => regs.change(crate::registers::action2011(format!("341,-1,{target},{},0,0,*", i32::from(on)).as_bytes())?)?,
                    2 => regs.set_normal(target, state)?,
                    3 => {
                        regs.assign(Value::RelativeSystem(target.wrapping_add(1_000_000)), state)?;
                        if target == 0 {
                            set_skip_mode(regs, if on { 2 } else { 1 })?;
                        }
                    }
                    4 if target == 0 => set_skip_mode(regs, if on { 2 } else { 1 })?,
                    _ => {}
                }
            }
            61 | 70 => {
                let v = if args[1] != 0 { convert(value, args[2], args[1] == 2) } else { value };
                if code == 61 {
                    regs.set_system(12, v)?;
                } else {
                    regs.assign(Value::RelativeSystem(1_000_005), v)?;
                }
            }
            62 | 64 | 71 => {
                let invert = flags & 0x1000_0000 != 0;
                let muted = (state != 0) != invert;
                if flags & 1 != 0 {
                    let v = scaled(256).clamp(0, 256);
                    match code {
                        62 => regs.set_system(31, packed(v))?,
                        64 => regs.set_system(if flags & 0x100 != 0 { 37 } else { 33 }, packed(v))?,
                        _ => regs.set_system(35, packed(v))?,
                    }
                } else if code == 71 && flags & 8 != 0 {
                    regs.set_system(36, packed(scaled(256).clamp(0, 256)))?;
                } else if flags & 2 != 0 {
                    match code {
                        62 => set_bit(regs, 30, 0x10000, muted)?,
                        64 => st.effect_mute[usize::from(flags & 0x100 != 0)] = muted,
                        _ => set_bit(regs, 30, 0x10_0000, muted)?,
                    }
                }
            }
            65 => {
                let ids: Vec<i32> = text.split(|b| matches!(*b, b'.' | b'-' | b';')).map(|t| integer2011(t.trim_ascii())).collect();
                if flags & 1 != 0 {
                    let v = scaled(256).clamp(0, 256);
                    if sreg(regs, 30)? & 1 != 0 {
                        for id in &ids {
                            regs.set_system(44 + 2 * id, v)?;
                        }
                    } else {
                        regs.set_system(34, packed(v))?;
                    }
                } else if flags & 8 != 0 {
                    regs.set_system(9, 0x8000 | scaled(256).clamp(0, 256))?;
                } else if flags & 2 != 0 {
                    let muted = (state != 0) != (flags & 0x1000_0000 != 0);
                    for id in ids {
                        if muted { st.voice_mute.insert(id); } else { st.voice_mute.remove(&id); }
                    }
                }
            }
            // action251 (2011 0xea640): step item `args[1]` of layer
            // `args[0]` by `args[2]`, then run the action in the text with it.
            251 => {
                let target = self.live.iter().position(|l| {
                    let layer = &self.layout.layers[l.layer];
                    layer.lid == args[0] && i32::from(layer.items[l.item].id) == args[1]
                });
                if let Some(j) = target {
                    let l = &self.live[j];
                    if let ItemKind::Slider(s) = &self.layout.layers[l.layer].items[l.item].kind {
                        let (lo, hi) = (s.span[0].min(s.span[1]), s.span[0].max(s.span[1]));
                        self.live[j].value = (self.live[j].value + args[2]).clamp(lo, hi);
                    }
                    self.draw_item(h, c, j)?;
                    let a = fields(&text, 6);
                    if a.len() == 6 && a[0] != b"NULL" && a[0] != b"*" {
                        let inner = std::array::from_fn(|k| integer2011(a[k + 1]));
                        let rest = if a[5] == b"NULL" { Vec::new() } else { a[5].to_vec() };
                        return self.run_action(h, c, panels, regs, st, j, integer2011(a[0]), inner, rest);
                    }
                }
            }
            // action063 (2011 0x111190): environment volume (sreg 32) and mute
            // (sreg 30 bit 18); action072 (0x105960): movie volume in sreg 24's
            // low 12 bits.
            63 => {
                if flags & 1 != 0 {
                    regs.set_system(32, packed(scaled(256).clamp(0, 256)))?;
                } else if flags & 2 != 0 {
                    set_bit(regs, 30, 0x4_0000, (state != 0) != (flags & 0x1000_0000 != 0))?;
                }
            }
            72 => {
                if flags & 1 != 0 {
                    let old = sreg(regs, 24)?;
                    regs.set_system(24, (old & !0xfff) | (scaled(256) & 0xfff))?;
                }
            }
            145 => set_skip_mode(regs, if skip_mode(regs)? == 2 { 1 } else { 2 })?,
            341 => {
                let on = if args[1] == -1 { regs.read(Value::SystemFlag(args[0]))? == 0 } else { args[1] != 0 };
                regs.change(crate::registers::action2011(format!("341,-1,{},{},0,0,*", args[0], i32::from(on)).as_bytes())?)?;
            }
            // Font overrides (action252) and the window dialogs (123/124)
            // belong to the host.
            123 | 124 | 252 => {}
            142 => st.fullscreen = !st.fullscreen,
            250 => {
                ensure!(!text.is_empty(), "ExHibit settings reload without a file");
                return Ok(Some(Outcome::LoadSettings(asset(&text)?)));
            }
            254 => st.window_fade = value,
            other => bail!("unsupported ExHibit settings action {other}"),
        }
        self.refresh(h, c, regs, st)?;
        Ok(None)
    }
}

fn set_bit(regs: &mut Registers, index: i32, bit: i32, on: bool) -> Result<()> {
    let old = sreg(regs, index)?;
    regs.set_system(index, if on { old | bit } else { old & !bit })
}

fn slider_percent(s: &Slider, action: &Action, regs: &Registers, st: &State) -> Result<i32> {
    let raw = source_value(&s.source, regs, st)?;
    let p = if s.flags & 0xc0 != 0 {
        unconvert(raw, 256, s.flags & 0xc0 == 0x80)
    } else if matches!(action.code, 61 | 70) && action.args[1] != 0 {
        unconvert(raw, action.args[2], action.args[1] == 2)
    } else if matches!(action.code, 62 | 64 | 65 | 71) && action.args[1] & 0xc0 != 0 {
        unconvert(raw, 256, action.args[1] & 0xc0 == 0x80)
    } else {
        raw
    };
    Ok(p.clamp(s.span[0].min(s.span[1]), s.span[0].max(s.span[1])))
}

fn position(s: &Slider, value: i32) -> f32 {
    let range = s.span[1] - s.span[0];
    if range == 0 { 0. } else { ((value - s.span[0]) as f32 / range as f32).clamp(0., 1.) }
}

fn uv(cell: u32, row: u32, columns: u32, rows: u32) -> [f32; 4] {
    let (cw, ch) = (1. / columns as f32, 1. / rows as f32);
    [cell as f32 * cw, row as f32 * ch, (cell + 1) as f32 * cw, (row + 1) as f32 * ch]
}

fn submit(h: &mut dyn HostServices, c: ClientId, ops: Vec<Json>) -> Result<()> {
    if ops.is_empty() {
        return Ok(());
    }
    h.submit_engine(c, 1, &serde_json::to_vec(&json!({"layers":ops}))?)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const LAYOUT: &[u8] = b"preset=config\r\n\
layers.show=400,2,0x01,NULL\r\n\
layers=850-852\r\n\
pages=2\t\t; pages\r\n\
page.0.layers=851-851\r\n\
page.0.inputLayers=850-851\r\n\
page.1.layers=852-852\r\n\
layer.850.create=2,716,0,1192,100,0,0,16,-2,0x20000002,0\r\n\
layer.851.create=1, 0, 160,res\\g\\sy\\01\\a.gyu,16,-2,0x20000000,0,0,0,0,0\r\n\
layer.852.create=4,328,648,1240,80,0,0xFFFFFF,16,0,0x10000000,0,pa.speed\r\n\
layer.850.items=10-11\r\n\
layer.850.item.10.create=0,true,true, 10,   0,0,res\\g\\sy\\01\\t.gyu,-2,0x0,1,0,-1,-1,-1\t; system\r\n\
layer.850.item.11.create=0,true,false,11, 240,0,res\\g\\sy\\01\\t.gyu,-2,0x0,1,0,-1,-1,-1\r\n\
layer.850.item.10.action=57, 10, 0x00100001, 0, 0, 850,10-11,-1,*\r\n\
layer.850.item.11.action=57, 11, 0x00100001, 1, 0, 850,10-11,-1,*\r\n\
layer.850.item.10.relate=0, 852, 0, 0, 0, res\\g\\sy\\01\\p.gyu, -12345, -12345\r\n\
layer.851.items=30,47\r\n\
layer.851.item.30.create=0,true,false,30,504,296,res\\g\\sy\\01\\c.gyu,-2,0x40000000,2,C2\x81\x811,-1,-1,*\r\n\
layer.851.item.30.action=58, 30, 2, 0x100, 0, NULL\r\n\
layer.851.item.47.create=6,true,false,47,338,127,404,36,0,100,50,4,0,0,404,0,res\\g\\sy\\01\\k.gyu,2,0x1000010,-1,res\\g\\sy\\01\\b.gyu,-2,10,0x30004040,-1,res\\g\\sy\\01\\n.gyu,11,770,132,3,10,-2,1,854.45.1.0,-1,*\r\n\
layer.851.item.47.action=62,47,0x41,45,0,NULL\r\n\
<-- 0x02\r\n\
layer.851.item.47.relate=\r\n\
\t0, 852, 0, 0, 0, res\\g\\sy\\01\\q.gyu, -12345, -12345\t\t; popup\r\n\
\t-1,851, 0x0, 824, 132, res\\g\\sy\\01\\s.gyu, 0, 0, -1, -1, true\t; %\r\n\
-->\r\n";

    #[test]
    fn layout_reads_pages_buttons_sliders_and_relate_blocks() -> Result<()> {
        let layout = Layout::parse(LAYOUT)?;
        assert_eq!(layout.show_ms, 400);
        assert_eq!(layout.pages.len(), 2);
        assert_eq!(layout.pages[0].input, [850, 851]);
        assert_eq!(layout.layers[2].background, Background::Text([1240, 80]));
        let tabs = &layout.layers[0].items;
        assert_eq!(tabs[0].action.text, b"850,10-11,-1,*");
        assert_eq!(tabs[0].popup.as_ref().map(|p| p.2.as_str()), Some("res/g/sy/01/p.gyu"));
        let check = &layout.layers[1].items[0];
        assert!(matches!(&check.kind, ItemKind::Button { cells: 6, source: Some(Source { kind: 4, .. }), .. }));
        let ItemKind::Slider(s) = &layout.layers[1].items[1].kind else { panic!() };
        assert_eq!((s.span, s.delta, s.source.kind, s.source.id), ([0, 100], [404, 0], 3, 4));
        assert_eq!(s.number.as_ref().map(|n| (n.cells, n.at, n.digits)), Some((11, [770, 132], 3)));
        let slider = &layout.layers[1].items[1];
        assert!(slider.popup.is_some());
        assert_eq!(slider.marks[0].1, [824, 132]);
        Ok(())
    }

    #[test]
    fn conversions_round_like_the_native_helper() {
        assert_eq!(convert(50, 256, false), 128);
        assert_eq!(convert(30, 70, true), 49);
        assert_eq!(unconvert(128, 256, false), 50);
        assert_eq!(unconvert(49, 70, true), 30);
    }

    #[test]
    fn proxy_picks_the_first_matching_entry() -> Result<()> {
        let mut regs = crate::native_state_tests::fresh(3)?;
        let base = regs.read(Value::System(15))?;
        regs.set_system(base + 1, 0)?;
        let raw = b"proxy=2\r\nproxy.0=L1\x81\x811,res\\c\\a.rnf\r\nproxy.1=L1\x81\x810,res\\c\\settings.layout.1st.rnf\r\n";
        assert_eq!(proxy_layout(raw, &regs)?.as_deref(), Some("res/c/settings.layout.1st.rnf"));
        Ok(())
    }
}
