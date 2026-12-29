//! The libraries of DALK Gaiden, whose names begin with `vm`: surfaces in
//! memory, sprites of their own, texts, numbers and gauges, files and arrays.
//! Everything they hold has a handle.
mod arrays;
mod demo;
mod stream;
#[cfg(test)]
mod tests;

use super::{
    Answer, Canvas, Desk, Outcome, Stop,
    canvas::{Mode, Rect},
    files,
    fonts::{Fonts, Style, Text, stamp},
    int,
    loaders::Loaders,
    nothing, planes, text, truth, word,
};
use crate::assets::Class;
use anyhow::{Context, Result};
use crysirror_core::image_processing::RgbaImage;
use std::{collections::BTreeMap, sync::Arc};
use stream::Stream;

const FIRST: i32 = 0x10_0000;
/// The surface that is the screen is always the first.
const SCREEN: i32 = FIRST;

/// Things with handles; the lowest free one is given first.
struct Pool<T>(Vec<Option<T>>);
impl<T> Default for Pool<T> {
    fn default() -> Self {
        Self(Vec::new())
    }
}
impl<T> Pool<T> {
    fn add(&mut self, thing: T) -> i32 {
        let at = self.0.iter().position(Option::is_none).unwrap_or_else(|| {
            self.0.push(None);
            self.0.len() - 1
        });
        self.0[at] = Some(thing);
        FIRST + at as i32
    }
    fn place(handle: i32) -> Option<usize> {
        usize::try_from(handle.checked_sub(FIRST)?).ok()
    }
    fn get(&self, handle: i32) -> Option<&T> {
        self.0.get(Self::place(handle)?)?.as_ref()
    }
    fn get_mut(&mut self, handle: i32) -> Option<&mut T> {
        self.0.get_mut(Self::place(handle)?)?.as_mut()
    }
    fn take(&mut self, handle: i32) -> Option<T> {
        self.0.get_mut(Self::place(handle)?)?.take()
    }
    fn all(&self) -> impl Iterator<Item = (i32, &T)> {
        (FIRST..)
            .zip(&self.0)
            .filter_map(|(handle, thing)| Some((handle, thing.as_ref()?)))
    }
    fn count(&self) -> i32 {
        self.0.iter().flatten().count() as i32
    }
}

#[derive(Clone, Debug)]
struct Surface {
    canvas: Arc<Canvas>,
    pixel: bool,
    alpha: bool,
}
impl Surface {
    fn new(size: [i32; 2], color: [u8; 4]) -> Result<Self> {
        let canvas = Canvas::new(size.map(|n| n.max(0) as u32), color)?;
        Ok(Self {
            canvas: Arc::new(canvas),
            pixel: true,
            alpha: true,
        })
    }
}
/// The parts of a picture that show one after the other.
#[derive(Clone, Debug)]
struct Turns {
    /// Runs while the sprite shows a part of this range.
    range: [i32; 2],
    times: Vec<i32>,
    at: i32,
    since: u64,
}
#[derive(Clone, Debug)]
struct Sprite {
    surface: i32,
    kind: i32,
    rect: Rect,
    layer: i32,
    shown: bool,
    part: i32,
    id: i32,
    find: i32,
    turns: Option<Turns>,
    /// Surfaces that are drawn over it: surface, kind and place.
    children: BTreeMap<i32, [i32; 4]>,
}
/// One copy of a picture onto the screen.
struct Layer {
    from: Arc<Canvas>,
    part: Rect,
    to: [i32; 2],
    mode: Mode,
}
fn lay(mut screen: Canvas, layers: &[Layer]) -> Canvas {
    for layer in layers {
        screen.copy(layer.to, &layer.from, layer.part, layer.mode);
    }
    screen
}
/// A text that is written piece by piece on three surfaces: shadow, edge, letters.
struct Writer {
    size: [i32; 2],
    surfaces: [i32; 3],
    text: Vec<u8>,
    at: [i32; 2],
    home: [i32; 2],
    look: Look,
    usual: Look,
}
#[derive(Clone, Copy, Debug)]
struct Look {
    style: Style,
    shadow: i32,
    shadow_color: [u8; 3],
    edge: i32,
    edge_color: [u8; 3],
}
/// What becomes of a text's surfaces.
enum Stroke {
    Clear,
    Write {
        layer: usize,
        at: [i32; 2],
        text: Text,
    },
}
struct Gauge {
    picture: Arc<Canvas>,
    surface: i32,
}
struct Digits {
    digits: Arc<Canvas>,
    sign: Option<Arc<Canvas>>,
    surface: i32,
    kind: i32,
    figures: usize,
    space: i32,
}
#[derive(Clone, Copy)]
struct Anime {
    picture: i32,
    length: i32,
    interval: i32,
    at: [i32; 2],
    channel: i32,
}
/// Something that goes on over several pictures.
struct Change {
    since: u64,
    old: Arc<Canvas>,
    new: Arc<Canvas>,
    frame: i32,
}
struct Log {
    /// The script's own array.
    page: i32,
    at: usize,
}

#[derive(Default)]
pub(super) struct Gaiden {
    surfaces: Pool<Surface>,
    sprites: Pool<Sprite>,
    writers: Pool<Writer>,
    gauges: Pool<Gauge>,
    digits: Pool<Digits>,
    animes: Pool<Anime>,
    timers: Pool<i64>,
    keys: Pool<Vec<[i32; 2]>>,
    logs: Pool<Log>,
    data: Pool<Stream>,
    files: Pool<stream::File>,
    map: Arc<Option<Vec<u8>>>,
    /// Sprites without a layer of their own stand on new ones.
    layers: i32,
    dirty: bool,
    changed: Option<Rect>,
    change: Option<Change>,
    polls: u32,
    until: Option<u64>,
    demo: demo::Demo,
}
fn united(a: Option<Rect>, b: Rect) -> Option<Rect> {
    if b[2] <= 0 || b[3] <= 0 {
        return a;
    }
    let Some(a) = a else {
        return Some(b);
    };
    let (left, top) = (a[0].min(b[0]), a[1].min(b[1]));
    let (right, low) = (
        (a[0] + a[2]).max(b[0] + b[2]),
        (a[1] + a[3]).max(b[1] + b[3]),
    );
    Some([left, top, right - left, low - top])
}
fn color([r, g, b]: [i32; 3]) -> [u8; 3] {
    [r as u8, g as u8, b as u8]
}
/// Shows the picture of the whole screen.
fn show(desk: &mut Desk<'_>, screen: &Canvas) -> Result<()> {
    let image = RgbaImage::new(desk.owner, screen.size, screen.pixels.clone().into())?;
    desk.cg
        .present_window_result(desk.owner, Arc::new(image), desk.bridge, desk.host)?;
    desk.shown = true;
    Ok(())
}
fn picture(desk: &mut Desk<'_>, number: i32) -> Outcome<Option<Canvas>> {
    let Some(file) = desk.numbered(Class::Cg, number)? else {
        log::warn!("System4: there is no picture {number}");
        return Ok(None);
    };
    desk.decode(&file)
}
/// A number in `figures` places, with wide digits or with those of a letter's width.
fn digits(desk: &Desk<'_>, value: i32, figures: i32, zero: bool, wide: bool) -> Vec<u8> {
    let figures = figures.clamp(0, 30) as usize;
    let digits = if zero {
        format!("{value:0figures$}")
    } else {
        format!("{value:figures$}")
    };
    if !wide {
        return digits.into_bytes();
    }
    let wide = digits.chars().map(|c| match c {
        '-' => '－',
        ' ' => '　',
        c => char::from_u32(u32::from(c) - 0x30 + 0xff10).unwrap_or(c),
    });
    desk.code_page()
        .encode(&wide.collect::<String>())
        .unwrap_or_default()
}
/// Where each character of a text begins, and its end.
fn characters(desk: &Desk<'_>, text: &[u8]) -> Vec<usize> {
    let (page, mut at, mut all) = (desk.code_page(), 0, vec![0]);
    while at < text.len() {
        at = (at + if page.is_lead(text[at]) { 2 } else { 1 }).min(text.len());
        all.push(at);
    }
    all
}

impl Gaiden {
    pub(super) fn cancel(&mut self) {
        (self.change, self.until) = (None, None);
        self.demo.cancel();
    }
    fn canvas(&self, surface: i32) -> Option<Arc<Canvas>> {
        self.surfaces.get(surface).map(|s| s.canvas.clone())
    }
    fn canvas_mut(&mut self, surface: i32) -> Option<&mut Canvas> {
        self.surfaces
            .get_mut(surface)
            .map(|s| Arc::make_mut(&mut s.canvas))
    }
    fn screen(&self) -> Result<Arc<Canvas>> {
        self.canvas(SCREEN)
            .context("the drawing library of DALK Gaiden was not started")
    }
    fn copy(&mut self, [to, dx, dy, from, sx, sy, w, h]: [i32; 8], mode: Mode) {
        if let (Some(from), Some(to)) = (self.canvas(from), self.canvas_mut(to)) {
            to.copy([dx, dy], &from, [sx, sy, w, h], mode);
        }
    }
    /// Lets `time` pass from the first start of a call on.
    fn pause(&mut self, desk: &Desk<'_>, time: u64) -> Outcome<()> {
        let now = desk.host.now_ms();
        if now < *self.until.get_or_insert(now.saturating_add(time)) {
            return Err(Stop::Wait);
        }
        self.until = None;
        Ok(())
    }
    /// Scripts ask in tight loops, without giving the player any time.
    fn poll(&mut self, desk: &Desk<'_>) -> Outcome<()> {
        if self.until.is_none() {
            self.polls += 1;
        }
        if self.polls >= 30 {
            self.pause(desk, 10)?;
            self.polls = 0;
        }
        Ok(())
    }

    pub(super) fn call(
        &mut self,
        library: &[u8],
        name: &str,
        desk: &mut Desk<'_>,
        fonts: &mut Fonts,
        loaders: &mut Loaders,
    ) -> Answer {
        match library {
            b"vmSurface" => self.surface(name, desk),
            b"vmCG" => self.pictures(name, desk),
            b"vmGraph" => self.graph(name, desk),
            b"vmGraphQuake" => match name {
                "SetMode" | "SetAmpX" | "SetAmpY" => {
                    log::warn!("System4 vmGraphQuake.{name}: the screen does not shake");
                    nothing()
                }
                _ => Ok(None),
            },
            b"vmSprite" => self.sprite(name, desk),
            b"vmAnime" => self.anime(name, desk),
            b"vmDrawMsg" => self.writer(name, desk, fonts),
            b"vmDrawGauge" => self.gauge(name, desk),
            b"vmDrawNumber" => self.number(name, desk),
            b"vmArray" => arrays::call(name, desk),
            b"vmData" => self.data(name, desk),
            b"vmFile" => self.file(name, desk),
            b"vmSound" => self.character(name, desk, loaders),
            b"vmChrLoader" => self.character(name, desk, loaders),
            b"vmMapLoader" => self.map(name, desk),
            b"vmDalkGaiden" => self.board(name, desk),
            b"DALKDemo" => self.demo.call(name, desk),
            _ => self.small(library, name, desk),
        }
    }

    fn surface(&mut self, name: &str, desk: &mut Desk<'_>) -> Answer {
        let get = |s: &Self, desk: &Desk<'_>| {
            Ok::<_, anyhow::Error>(s.surfaces.get(desk.int(0)?).cloned())
        };
        match name {
            "New" => {
                if self.surfaces.0.is_empty() {
                    let sact = desk
                        .bridge
                        .sact
                        .as_mut()
                        .context("the size of the screen is not known")?;
                    sact.init(desk.owner, desk.host)?;
                    self.surfaces
                        .add(Surface::new(sact.canvas.map(|n| n as i32), [0, 0, 0, 255])?);
                }
                nothing()
            }
            "Release" => {
                self.surfaces = Pool::default();
                int(1)
            }
            "EnumHandle" => int(self.surfaces.count()),
            "Create" | "CreatePixelMap" | "CreateAlphaMap" => {
                let mut surface = Surface::new(
                    desk.ints(0)?,
                    [0, 0, 0, if name == "Create" { 0 } else { 255 }],
                )?;
                (surface.pixel, surface.alpha) =
                    (name != "CreateAlphaMap", name != "CreatePixelMap");
                int(self.surfaces.add(surface))
            }
            "Delete" => {
                self.surfaces.take(desk.int(0)?);
                nothing()
            }
            "GetWidth" => int(get(self, desk)?.map_or(0, |s| s.canvas.width())),
            "GetHeight" => int(get(self, desk)?.map_or(0, |s| s.canvas.height())),
            "ExistPixel" => truth(get(self, desk)?.is_some_and(|s| s.pixel)),
            "ExistAlpha" => truth(get(self, desk)?.is_some_and(|s| s.alpha)),
            _ => Ok(None),
        }
    }
    fn pictures(&mut self, name: &str, desk: &mut Desk<'_>) -> Answer {
        match name {
            "New" | "SetType" => nothing(),
            "Exist" => {
                let found = desk.numbered(Class::Cg, desk.int(0)?)?.is_some();
                truth(found)
            }
            "Load" => {
                let number = desk.int(0)?;
                let Some(file) = desk.numbered(Class::Cg, number)? else {
                    log::warn!("System4 vmCG: there is no picture {number}");
                    return int(0);
                };
                let Some(canvas) = desk.decode(&file)? else {
                    return int(0);
                };
                let [pixel, alpha] = super::gpx::planes_of(&file, &canvas);
                int(self.surfaces.add(Surface {
                    canvas: Arc::new(canvas),
                    pixel,
                    alpha,
                }))
            }
            "Unload" => {
                self.surfaces.take(desk.int(0)?);
                nothing()
            }
            "Trans" => {
                let [surface, x, y, number] = desk.ints(0)?;
                let Some(alpha) = self.surfaces.get(surface).map(|s| s.alpha) else {
                    return int(0);
                };
                let Some(from) = picture(desk, number)? else {
                    return int(0);
                };
                if let Some(to) = self.canvas_mut(surface) {
                    to.copy(
                        [x, y],
                        &from,
                        from.bounds(),
                        if alpha { Mode::Both } else { Mode::BLEND_ALPHA },
                    );
                }
                int(1)
            }
            _ => Ok(None),
        }
    }
    fn graph(&mut self, name: &str, desk: &mut Desk<'_>) -> Answer {
        let mode = match name {
            "Copy" => Mode::Both,
            "CopyPixelMap" => Mode::Color,
            "CopyAlphaMap" => Mode::Alpha,
            "CopySprite" => Mode::Key(color(desk.ints(8)?)),
            "BlendAddSatur" => Mode::Add,
            "BlendAlphaMap" => Mode::BLEND_ALPHA,
            "BlendScreen" => Mode::Screen,
            "AddDA_DAxSA" => Mode::AlphaAdd,
            "SubDA_DAxSA" => Mode::AlphaSub,
            "Fill" | "FillPixelMap" | "FillAlphaMap" | "FillAlphaColor" => {
                let [to, x, y, w, h] = desk.ints(0)?;
                let (color, mode) = match name {
                    "FillAlphaMap" => ([0, 0, 0, desk.int(5)? as u8], Mode::Alpha),
                    _ => {
                        let [r, g, b] = color(desk.ints(5)?);
                        match name {
                            "Fill" => ([r, g, b, desk.int(8)? as u8], Mode::Both),
                            "FillPixelMap" => ([r, g, b, 255], Mode::Color),
                            _ => ([r, g, b, 255], Mode::Blend(desk.int(8)?)),
                        }
                    }
                };
                if let Some(to) = self.canvas_mut(to) {
                    to.fill([x, y, w, h], color, mode);
                }
                return nothing();
            }
            "CopyStretch" => {
                let [to, dx, dy, dw, dh, from] = desk.ints(0)?;
                let mut part = [0; 4];
                for (i, n) in part.iter_mut().enumerate() {
                    *n = desk.real(6 + i)? as i32;
                }
                if let (Some(from), Some(to)) = (self.canvas(from), self.canvas_mut(to)) {
                    to.stretch([dx, dy, dw, dh], &from, part, Mode::Color);
                }
                return nothing();
            }
            "Init" | "SetClickCancel" => return nothing(),
            "GetMainSurface" => return int(SCREEN),
            "Update" => {
                show(desk, self.screen()?.as_ref())?;
                return nothing();
            }
            "EffectCopy" => {
                let [dx, dy, from, sx, sy, w, h, kind, time] = desk.ints(0)?;
                if self.change.is_none() {
                    let mut new = self.screen()?.as_ref().clone();
                    if let Some(from) = self.canvas(from) {
                        new.copy([dx, dy], &from, [sx, sy, w, h], Mode::Both);
                    }
                    self.begin(desk, new)?;
                }
                self.go_on(desk, time, move |old, new, at| {
                    planes::transition(kind, old, new, at)
                })?;
                return int(1);
            }
            _ => return Ok(None),
        };
        self.copy(desk.ints(0)?, mode);
        nothing()
    }
    fn begin(&mut self, desk: &Desk<'_>, new: Canvas) -> Result<()> {
        let (since, old) = (desk.host.now_ms(), self.screen()?);
        self.change = Some(Change {
            since,
            old,
            new: Arc::new(new),
            frame: 0,
        });
        Ok(())
    }
    /// Shows the pictures of the change that was begun until its time is over.
    fn go_on(
        &mut self,
        desk: &mut Desk<'_>,
        time: i32,
        draw: impl Fn(&Canvas, &Canvas, f32) -> Canvas + Send + 'static,
    ) -> Outcome<()> {
        let change = self
            .change
            .as_ref()
            .context("no change of the screen was begun")?;
        let (old, new, since) = (change.old.clone(), change.new.clone(), change.since);
        let now = desk.host.now_ms();
        let done = desk.work(move |_| {
            let at = now.saturating_sub(since) as f32 / time.max(1) as f32;
            Ok((at < 1.).then(|| draw(&old, &new, at)))
        })?;
        if let Some(frame) = done.as_ref() {
            show(desk, frame)?;
            desk.over_again();
            return Err(Stop::Wait);
        }
        let change = self
            .change
            .take()
            .context("no change of the screen was begun")?;
        if let Some(screen) = self.surfaces.get_mut(SCREEN) {
            screen.canvas = change.new.clone();
        }
        show(desk, &change.new)?;
        Ok(())
    }

    /// The sprites from the lowest layer up.
    fn scene(&self) -> Vec<Layer> {
        let mut sprites = self
            .sprites
            .all()
            .filter(|(_, s)| s.shown)
            .collect::<Vec<_>>();
        sprites.sort_by_key(|(handle, s)| (s.layer, *handle));
        let mut layers = Vec::new();
        for (_, sprite) in sprites {
            let mut add =
                |surface: i32, kind: i32, part: i32, to: [i32; 2], size: Option<[i32; 2]>| {
                    let Some(from) = self.canvas(surface) else {
                        return;
                    };
                    let [w, h] = size.unwrap_or([from.width(), from.height()]);
                    let columns = from.width().checked_div(w).unwrap_or(0).max(1);
                    let part = [part % columns * w, part / columns * h, w, h];
                    let mode = match kind {
                        0 => Mode::Color,
                        1 => Mode::BLEND_ALPHA,
                        2 => Mode::Key([255, 0, 255]),
                        3 => Mode::Add,
                        _ => {
                            log::warn!("System4 vmSprite: the kind {kind} is not known");
                            return;
                        }
                    };
                    layers.push(Layer {
                        from,
                        part,
                        to,
                        mode,
                    });
                };
            let [x, y, w, h] = sprite.rect;
            if sprite.part >= 0 {
                let turn = sprite.turns.as_ref().map_or(0, |t| t.at);
                add(
                    sprite.surface,
                    sprite.kind,
                    sprite.part + turn,
                    [x, y],
                    Some([w, h]),
                );
            }
            for [surface, kind, dx, dy] in sprite.children.values() {
                add(*surface, *kind, 0, [x + dx, y + dy], None);
            }
        }
        layers
    }
    fn touch(&mut self, handle: i32) {
        if let Some(sprite) = self.sprites.get(handle) {
            self.dirty = true;
            self.changed = united(self.changed, sprite.rect);
        }
    }
    fn turn_parts(&mut self, now: u64) {
        let mut turned = Vec::new();
        for (handle, sprite) in (FIRST..).zip(&mut self.sprites.0) {
            let Some((part, turns)) = sprite
                .as_mut()
                .and_then(|s| Some((s.part, s.turns.as_mut()?)))
            else {
                continue;
            };
            let total: i64 = turns.times.iter().map(|t| i64::from((*t).max(0))).sum();
            if part < turns.range[0] || part > turns.range[1] || total == 0 {
                turns.at = 0;
                continue;
            }
            let mut time = now.saturating_sub(turns.since) as i64 % total;
            let at = turns.times.iter().position(|t| {
                time -= i64::from((*t).max(0));
                time < 0
            });
            let at = at.unwrap_or(0) as i32;
            if std::mem::replace(&mut turns.at, at) != at {
                turned.push(handle);
            }
        }
        turned.into_iter().for_each(|handle| self.touch(handle));
    }
    fn draw_scene(&mut self, desk: &mut Desk<'_>) -> Outcome<Arc<Canvas>> {
        let (size, layers) = (self.screen()?.size, self.scene());
        desk.work(move |_| Ok(lay(Canvas::new(size, [0, 0, 0, 255])?, &layers)))
    }
    fn set_part(&mut self, handle: i32, part: i32, now: u64) {
        if let Some(sprite) = self.sprites.get_mut(handle).filter(|s| s.part != part) {
            sprite.part = part;
            if let Some(turns) = &mut sprite.turns {
                turns.since = now;
            }
            self.touch(handle);
        }
    }
    fn set_shown(&mut self, handle: i32, shown: bool) {
        if let Some(sprite) = self.sprites.get_mut(handle) {
            sprite.shown = shown;
            self.touch(handle);
        }
    }
    fn sprite(&mut self, name: &str, desk: &mut Desk<'_>) -> Answer {
        let now = desk.host.now_ms();
        match name {
            "New" => return nothing(),
            "Release" => {
                self.dirty |= self.sprites.count() > 0;
                self.sprites = Pool::default();
                return int(1);
            }
            "EnumHandle" => return int(self.sprites.count()),
            "Open" => {
                let [surface, kind, w, h] = desk.ints(0)?;
                self.layers += 1;
                return int(self.sprites.add(Sprite {
                    surface,
                    kind,
                    rect: [0, 0, w, h],
                    layer: 200_000 + self.layers,
                    shown: false,
                    part: 0,
                    id: -1,
                    find: 0,
                    turns: None,
                    children: BTreeMap::new(),
                }));
            }
            "SetCurrentArray1" | "SetShowArray1" | "SetCurrentArray2" | "SetShowArray2" => {
                let sprites = desk.array(0)?;
                let values = if name.ends_with('1') {
                    vec![desk.int(1)?; sprites.len()]
                } else {
                    desk.array(1)?
                };
                if sprites.len() != values.len() {
                    return int(0);
                }
                for (sprite, value) in sprites.into_iter().zip(values) {
                    if name.starts_with("SetShow") {
                        self.set_shown(sprite, value != 0);
                    } else {
                        self.set_part(sprite, value, now);
                    }
                }
                return int(1);
            }
            "Draw" => {
                let update = desk.flag(0)?;
                self.turn_parts(now);
                if self.dirty {
                    let screen = self.draw_scene(desk)?;
                    self.finish(screen.clone());
                    if update {
                        show(desk, &screen)?;
                    }
                }
                return nothing();
            }
            "DrawEffect" => {
                let [kind, time] = desk.ints(0)?;
                let changed = self.changed;
                if kind == 22 && changed.is_none() {
                    return nothing();
                }
                if self.change.is_none() {
                    let new = self.draw_scene(desk)?;
                    self.begin(desk, new.as_ref().clone())?;
                    desk.over_again();
                }
                match changed.filter(|_| kind == 22) {
                    Some(rect) => {
                        self.go_on(desk, time, move |old, new, at| whirl(old, new, rect, at))?
                    }
                    None => self.go_on(desk, time, move |old, new, at| {
                        planes::transition(kind, old, new, at)
                    })?,
                }
                (self.dirty, self.changed) = (false, None);
                return nothing();
            }
            "AddRect" => {
                self.changed = united(self.changed, desk.ints(0)?);
                self.dirty = true;
                return int(1);
            }
            "FindPos" => {
                let [x, y] = desk.ints(0)?;
                let hit = |s: &Sprite| {
                    let [left, top, w, h] = s.rect;
                    let seen = s.find != 0 && (s.find != 1 || s.shown);
                    seen && (left..left + w).contains(&x) && (top..top + h).contains(&y)
                };
                let found = self
                    .sprites
                    .all()
                    .filter(|(_, s)| hit(s))
                    .max_by_key(|(handle, s)| (s.layer, *handle));
                return int(found.map_or(0, |(handle, _)| handle));
            }
            _ => {}
        }
        let handle = desk.int(0)?;
        let exists = self.sprites.get(handle).is_some();
        if name.starts_with("Get") {
            let sprite = self.sprites.get(handle);
            let value = |f: fn(&Sprite) -> i32| int(sprite.map_or(0, f));
            return match name {
                "GetSurface" => value(|s| s.surface),
                "GetType" => value(|s| s.kind),
                "GetWidth" => value(|s| s.rect[2]),
                "GetHeight" => value(|s| s.rect[3]),
                "GetLayer" => value(|s| s.layer),
                "GetX" => value(|s| s.rect[0]),
                "GetY" => value(|s| s.rect[1]),
                "GetCurrent" => value(|s| s.part),
                "GetShow" => value(|s| s.shown.into()),
                "GetFind" => value(|s| s.find),
                "GetID" => int(sprite.map_or(-1, |s| s.id)),
                _ => Ok(None),
            };
        }
        match name {
            "Close" => {
                self.touch(handle);
                self.sprites.take(handle);
                return nothing();
            }
            "SetCurrent" => self.set_part(handle, desk.int(1)?, now),
            "SetShow" => self.set_shown(handle, desk.flag(1)?),
            "SetRenewal" => self.touch(handle),
            "SetPos" => {
                let at: [i32; 2] = desk.ints(1)?;
                self.touch(handle);
                if let Some(sprite) = self.sprites.get_mut(handle) {
                    sprite.rect[..2].copy_from_slice(&at);
                }
                self.touch(handle);
            }
            "Reopen" => {
                let [surface, kind, w, h] = desk.ints(1)?;
                if let Some(sprite) = self.sprites.get_mut(handle) {
                    (sprite.surface, sprite.kind, sprite.rect[2], sprite.rect[3]) =
                        (surface, kind, w, h);
                }
                return int(if exists { handle } else { 0 });
            }
            "SetLayer" | "SetFind" | "SetID" | "SetAnime" | "ResetAnime" | "SetChildSurface"
            | "ResetChildSurface" => {
                let value = if name == "ResetAnime" {
                    0
                } else {
                    desk.int(1)?
                };
                let turns = match name {
                    "SetAnime" => Some(Turns {
                        range: desk.ints(1)?,
                        times: desk.array(3)?,
                        at: 0,
                        since: now,
                    }),
                    _ => None,
                };
                let child = if name == "SetChildSurface" {
                    desk.ints(2)?
                } else {
                    [0; 4]
                };
                if let Some(sprite) = self.sprites.get_mut(handle) {
                    match name {
                        "SetLayer" => sprite.layer = value,
                        "SetFind" => sprite.find = value,
                        "SetID" => sprite.id = value,
                        "SetChildSurface" => drop(sprite.children.insert(value, child)),
                        "ResetChildSurface" => drop(sprite.children.remove(&value)),
                        _ => sprite.turns = turns,
                    }
                    self.dirty |= name == "SetLayer";
                }
            }
            _ => return Ok(None),
        }
        truth(exists)
    }
    /// The screen shows all that was changed.
    fn finish(&mut self, screen: Arc<Canvas>) {
        if let Some(surface) = self.surfaces.get_mut(SCREEN) {
            surface.canvas = screen;
        }
        (self.dirty, self.changed) = (false, None);
    }

    fn anime(&mut self, name: &str, desk: &mut Desk<'_>) -> Answer {
        match name {
            "New" => return nothing(),
            "Release" => {
                self.animes = Pool::default();
                return int(1);
            }
            "EnumHandle" => return int(self.animes.count()),
            "Open" => {
                let [picture, length] = desk.ints(0)?;
                return int(self.animes.add(Anime {
                    picture,
                    length,
                    interval: 0,
                    at: [0; 2],
                    channel: 0,
                }));
            }
            "Close" => {
                self.animes.take(desk.int(0)?);
                return nothing();
            }
            "Draw" => {
                if let Some(anime) = self.animes.get(desk.int(0)?).copied() {
                    self.play(desk, anime, desk.flag(1)?)?;
                }
                return nothing();
            }
            "SetInterval" | "SetPos" | "SetWave" => {}
            _ => return Ok(None),
        }
        let (value, more) = (
            desk.int(1)?,
            if name == "SetPos" { desk.int(2)? } else { 0 },
        );
        if let Some(anime) = self.animes.get_mut(desk.int(0)?) {
            match name {
                "SetInterval" => anime.interval = value,
                "SetPos" => anime.at = [value, more],
                _ => anime.channel = value,
            }
        }
        nothing()
    }
    /// Plays pictures in a row over the screen, adding their light.
    fn play(&mut self, desk: &mut Desk<'_>, anime: Anime, back: bool) -> Outcome<()> {
        if self.change.is_none() {
            if anime.channel != 0 {
                desk.sound("Sound_Stop", &[anime.channel])?;
                desk.sound("Sound_Play", &[anime.channel])?;
            }
            let screen = self.screen()?;
            self.begin(desk, screen.as_ref().clone())?;
            desk.over_again();
        }
        let change = self.change.as_ref().context("no pictures are played")?;
        let (old, frame) = (change.old.clone(), change.frame);
        if desk.host.now_ms() < change.since + frame.max(0) as u64 * anime.interval.max(0) as u64 {
            return Err(Stop::Wait);
        }
        if frame < anime.length {
            let from = picture(desk, anime.picture.saturating_add(frame))?;
            let drawn = desk.work(move |_| {
                let mut out = old.as_ref().clone();
                if let Some(from) = from {
                    out.copy(anime.at, &from, from.bounds(), Mode::Add);
                }
                Ok(Arc::new(out))
            })?;
            show(desk, &drawn)?;
            if let Some(change) = &mut self.change {
                (change.frame, change.new) = (frame + 1, drawn.as_ref().clone());
            }
            desk.over_again();
            return Err(Stop::Wait);
        }
        if let Some(change) = self.change.take() {
            let last = if back { change.old } else { change.new };
            show(desk, &last)?;
            if let Some(screen) = self.surfaces.get_mut(SCREEN) {
                screen.canvas = last;
            }
        }
        Ok(())
    }

    fn writer(&mut self, name: &str, desk: &mut Desk<'_>, fonts: &mut Fonts) -> Answer {
        match name {
            "New" => return nothing(),
            "Release" => {
                let all = self
                    .writers
                    .all()
                    .map(|(handle, _)| handle)
                    .collect::<Vec<_>>();
                all.into_iter().for_each(|handle| self.close_writer(handle));
                self.writers = Pool::default();
                return int(1);
            }
            "EnumHandle" => return int(self.writers.count()),
            "Open" => {
                let size = desk.ints(0)?;
                let mut surfaces = [0; 3];
                for surface in &mut surfaces {
                    *surface = self.surfaces.add(Surface::new(size, [0; 4])?);
                }
                let style = Style {
                    size: 24.,
                    weight: 700,
                    ..Style::default()
                };
                let look = Look {
                    style,
                    shadow: 0,
                    shadow_color: [0; 3],
                    edge: 0,
                    edge_color: [0; 3],
                };
                let writer = Writer {
                    size,
                    surfaces,
                    text: Vec::new(),
                    at: [0; 2],
                    home: [0; 2],
                    look,
                    usual: look,
                };
                return int(self.writers.add(writer));
            }
            "Close" => {
                self.close_writer(desk.int(0)?);
                return nothing();
            }
            _ => {}
        }
        let handle = desk.int(0)?;
        let Some(writer) = self.writers.get_mut(handle) else {
            return int(0);
        };
        match name {
            "GetNumofSurface" => int(3),
            "GetSurface" => {
                let index = usize::try_from(desk.int(1)?).ok();
                int(index
                    .and_then(|i| writer.surfaces.get(i))
                    .copied()
                    .unwrap_or(0))
            }
            "AddMsg" => {
                writer.text.extend(desk.text(1)?);
                int(1)
            }
            "RenewalRect" => {
                for (i, n) in [0, 0, writer.size[0], writer.size[1]]
                    .into_iter()
                    .enumerate()
                {
                    desk.set(1 + i, n)?;
                }
                int(1)
            }
            "Draw" => {
                let mut written = Writer {
                    text: Vec::new(),
                    ..*writer
                };
                let strokes = written.write(&writer.text, desk, fonts)?;
                *writer = written;
                let surfaces = writer.surfaces;
                for stroke in strokes {
                    match stroke {
                        Stroke::Clear => {
                            for surface in surfaces {
                                if let Some(canvas) = self.canvas_mut(surface) {
                                    canvas.fill(canvas.bounds(), [0; 4], Mode::Alpha);
                                }
                            }
                        }
                        Stroke::Write { layer, at, text } => {
                            if let Some(canvas) = self.canvas_mut(surfaces[layer]) {
                                stamp(canvas, at, &text, Mode::Lay);
                            }
                        }
                    }
                }
                int(0)
            }
            _ => Ok(None),
        }
    }
    fn close_writer(&mut self, handle: i32) {
        if let Some(writer) = self.writers.take(handle) {
            writer
                .surfaces
                .into_iter()
                .for_each(|surface| drop(self.surfaces.take(surface)));
        }
    }

    fn gauge(&mut self, name: &str, desk: &mut Desk<'_>) -> Answer {
        match name {
            "New" => nothing(),
            "Release" => {
                for gauge in std::mem::take(&mut self.gauges).0.into_iter().flatten() {
                    self.surfaces.take(gauge.surface);
                }
                int(1)
            }
            "EnumHandle" => int(self.gauges.count()),
            "Open" => {
                let Some(picture) = picture(desk, desk.int(0)?)? else {
                    return int(0);
                };
                let surface = self
                    .surfaces
                    .add(Surface::new([picture.width(), picture.height()], [0; 4])?);
                int(self.gauges.add(Gauge {
                    picture: Arc::new(picture),
                    surface,
                }))
            }
            "Close" => {
                if let Some(gauge) = self.gauges.take(desk.int(0)?) {
                    self.surfaces.take(gauge.surface);
                }
                nothing()
            }
            "GetSurface" => int(self.gauges.get(desk.int(0)?).map_or(0, |g| g.surface)),
            "Draw" => {
                let [handle, now, most] = desk.ints(0)?;
                let Some(gauge) = self.gauges.get(handle) else {
                    return nothing();
                };
                let (surface, picture) = (gauge.surface, gauge.picture.clone());
                if let Some(canvas) = self.canvas_mut(surface) {
                    canvas.fill(canvas.bounds(), [255, 0, 255, 0], Mode::Both);
                    if most > 0 {
                        let width = i64::from(picture.width()) * i64::from(now) / i64::from(most);
                        canvas.copy(
                            [0, 0],
                            &picture,
                            [0, 0, width as i32, picture.height()],
                            Mode::Both,
                        );
                    }
                }
                nothing()
            }
            _ => Ok(None),
        }
    }
    fn number(&mut self, name: &str, desk: &mut Desk<'_>) -> Answer {
        match name {
            "New" => nothing(),
            "Release" => {
                for number in std::mem::take(&mut self.digits).0.into_iter().flatten() {
                    self.surfaces.take(number.surface);
                }
                int(1)
            }
            "EnumHandle" => int(self.digits.count()),
            "Open" => {
                let [number, kind, figures, space] = desk.ints(0)?;
                let Some(digits) = picture(desk, number)? else {
                    return int(0);
                };
                let size = [
                    (digits.width() / 10 + space).saturating_mul(figures),
                    digits.height(),
                ];
                let surface = self.surfaces.add(Surface::new(size, [0; 4])?);
                let digits = Arc::new(digits);
                int(self.digits.add(Digits {
                    digits,
                    sign: None,
                    surface,
                    kind,
                    figures: figures.max(0) as usize,
                    space,
                }))
            }
            "Close" => {
                if let Some(number) = self.digits.take(desk.int(0)?) {
                    self.surfaces.take(number.surface);
                }
                nothing()
            }
            "GetSurface" => int(self.digits.get(desk.int(0)?).map_or(0, |n| n.surface)),
            "SetSign" => {
                let handle = desk.int(0)?;
                if self.digits.get(handle).is_none() {
                    return int(0);
                }
                let sign = picture(desk, desk.int(1)?)?;
                let found = sign.is_some();
                if let (Some(number), Some(sign)) = (self.digits.get_mut(handle), sign) {
                    number.sign = Some(Arc::new(sign));
                }
                truth(found)
            }
            "Draw" => {
                let [handle, value] = desk.ints(0)?;
                let Some(number) = self.digits.get(handle) else {
                    return nothing();
                };
                let (pictures, sign, figures) =
                    (number.digits.clone(), number.sign.clone(), number.figures);
                let mut text = if number.kind == 1 {
                    format!("{value:0figures$}")
                } else {
                    value.to_string()
                };
                text.truncate(figures.min(15));
                let (width, height) = (pictures.width() / 10, pictures.height());
                let step = width + number.space;
                let (kind, whole) = (number.kind, step * text.len() as i32);
                let surface = number.surface;
                if let Some(canvas) = self.canvas_mut(surface) {
                    let room = canvas.width() - whole;
                    let left = match kind {
                        2 => room,
                        4 => room / 2,
                        _ => 0,
                    };
                    canvas.fill(canvas.bounds(), [0; 4], Mode::Alpha);
                    for (i, digit) in text.bytes().enumerate() {
                        let to = [left + i as i32 * step, 0];
                        match (digit, &sign) {
                            (b'-', Some(sign)) => {
                                canvas.copy(to, sign, [0, 0, width, height], Mode::Both)
                            }
                            (b'0'..=b'9', _) => {
                                let part = [i32::from(digit - b'0') * width, 0, width, height];
                                canvas.copy(to, &pictures, part, Mode::Both);
                            }
                            _ => {}
                        }
                    }
                }
                nothing()
            }
            _ => Ok(None),
        }
    }

    fn character(&mut self, name: &str, desk: &mut Desk<'_>, loaders: &mut Loaders) -> Answer {
        if matches!(name, "Init" | "ReleaseMemory") {
            return nothing();
        }
        let [channel, first] = if name == "LoadMemory" {
            desk.ints(0)?
        } else {
            [0, desk.int(0)?]
        };
        // A part of a character's file goes by the character and the part.
        let id = if matches!(name, "MemoryToSurface" | "LoadMemory") {
            first >> 3
        } else {
            first
        };
        let file = loaders.character(desk, id)?;
        let Some(file) = file.as_deref() else {
            return if matches!(name, "GetMsg" | "GetName") {
                text(Vec::new())
            } else {
                int(0)
            };
        };
        let enemy = file.get(4..8) == Some(b"Enmy");
        let info = word(file, 8).unwrap_or(u32::MAX) as usize;
        match name {
            "Exist" => int(1),
            "GetID" => int(word(file, info).unwrap_or(0) as i32),
            "GetStatus" | "GetMsg" | "GetName" => {
                super::loaders::character_question(name, file, desk)
            }
            "GetMemory" => {
                let part = desk.int(1)?;
                int(if (0..=4).contains(&part) {
                    (id << 3) + part + 1
                } else {
                    0
                })
            }
            "LoadMemory" => {
                let part = (first & 7) - 1;
                // The voice of a character is its last part.
                let (from, size) = match (part, enemy) {
                    (0..=3, _) => (12 + part * 4, if enemy { 24 } else { 28 } + part * 4),
                    (4, true) => (36, 40),
                    (4, false) => (44, 48),
                    _ => return int(0),
                };
                let Some(voice) = super::loaders::part(file, from as usize, size as usize) else {
                    return int(0);
                };
                let voice = crate::native_audio::Loose {
                    bytes: voice.into(),
                    group: 1,
                    times: 1,
                    range: None,
                };
                int(desk.loose_sound(channel, voice)?)
            }
            "MemoryToSurface" => {
                let [_, x, y, surface] = desk.ints(0)?;
                let part = (first & 7) - 1;
                let (from, size) = match (part, enemy) {
                    (0..=3, true) => (12 + part * 4, 24 + part * 4),
                    (0..=3, false) => (12 + part * 4, 28 + part * 4),
                    _ => return int(0),
                };
                let Some(image) = super::loaders::part(file, from as usize, size as usize) else {
                    return int(0);
                };
                let (Some(image), Some(to)) = (desk.decode(image)?, self.canvas_mut(surface))
                else {
                    return int(0);
                };
                to.copy([x, y], &image, image.bounds(), Mode::Color);
                int(1)
            }
            _ => Ok(None),
        }
    }
    fn map(&mut self, name: &str, desk: &mut Desk<'_>) -> Answer {
        match name {
            "Init" => return nothing(),
            "Release" => {
                self.map = Arc::default();
                return nothing();
            }
            "New" | "Exist" => {
                let file = format!("Map/{:04}.map", desk.int(0)?);
                if name == "Exist" {
                    let found = desk.asset_file(&file)?.is_some();
                    return truth(found);
                }
                self.map = super::loaders::encrypted(desk, None, file, b"Map\0")?;
                return truth(self.map.is_some());
            }
            _ => {}
        }
        let Some(map) = self.map.as_ref() else {
            return int(if name == "GetFigure" { 0 } else { -1 });
        };
        let at = |place: usize| word(map, place).map_or(-1, |n| n as i32);
        let table = |place: usize, add: usize| {
            word(map, place)
                .map_or(usize::MAX - 64, |n| n as usize)
                .saturating_add(add)
        };
        match name {
            "GetWidth" => int(at(4)),
            "GetHeight" => int(at(8)),
            "GetNumofBaseCG" => int(at(32)),
            "GetBaseCG" => {
                let index = desk.int(0)?;
                int(if (0..at(32)).contains(&index) {
                    at(36 + index as usize * 4)
                } else {
                    -1
                })
            }
            "IsMove" => {
                let ([x, y], w, h) = (desk.ints(0)?, at(4), at(8));
                if !(0..w).contains(&x) || !(0..h).contains(&y) {
                    return int(0);
                }
                let place = table(16, y as usize * w as usize + x as usize);
                int(map.get(place).map_or(0, |n| i32::from(*n)))
            }
            "GetFigure" => {
                let wanted: [i32; 2] = desk.ints(0)?;
                let start = table(20, 0);
                let figures = map
                    .get(start.saturating_add(4)..)
                    .unwrap_or(&[])
                    .chunks_exact(4);
                let mut figures = figures.take(at(start).max(0) as usize);
                let found = figures.find(|f| [f[0], f[1]].map(i32::from) == wanted);
                int(found.map_or(0, |f| i32::from(u16::from_le_bytes([f[2], f[3]]))))
            }
            "GetItemNum" => int(at(table(24, 0))),
            "GetGoldNum" => int(at(table(24, 4))),
            "GetTurnNum" => int(at(table(24, 8))),
            "GetLevel" => int(at(table(24, 12))),
            "GetID" => int(at(28)),
            _ => Ok(None),
        }
    }
    /// The board of hexagons that the armies stand on.
    fn board(&mut self, name: &str, desk: &mut Desk<'_>) -> Answer {
        const SIZE: i32 = 45;
        match name {
            "Init" => nothing(),
            "GrepEnemyIndex" => {
                let place = desk.int(0)?;
                let units = desk.array(1)?;
                let heap = &desk.machine.heap;
                let found = units
                    .iter()
                    .position(|unit| place >= 0 && heap.get(*unit, 1).is_ok_and(|at| at == place));
                if let Some(at) = found {
                    desk.set(2, at as i32)?;
                }
                truth(found.is_some())
            }
            "PutFullMap" => {
                let surface = desk.int(0)?;
                let (Some(ground), Some(signs)) = (picture(desk, 1057)?, picture(desk, 1058)?)
                else {
                    return nothing();
                };
                let [land, roads, armies, hidden] = [
                    desk.array(1)?,
                    desk.array(2)?,
                    desk.array(3)?,
                    desk.array(4)?,
                ];
                let Some(to) = self.canvas_mut(surface) else {
                    return nothing();
                };
                to.copy([0, 0], &ground, ground.bounds(), Mode::BLEND_ALPHA);
                for (i, [x, y]) in (0..SIZE * SIZE).map(|i| (i as usize, [i % SIZE, i / SIZE])) {
                    if y == SIZE - 1 && x % 2 == 1 {
                        continue;
                    }
                    let at = |values: &[i32], none: i32| values.get(i).copied().unwrap_or(none);
                    let army = at(&armies, -1);
                    let over = match army {
                        _ if at(&hidden, 0) != 0 => None,
                        0..8 => Some(4),
                        8..16 => Some(3),
                        16..32 => Some((army - 16) / 2 + 8),
                        32.. => Some(6),
                        _ if at(&roads, -1) >= 0 => Some(5),
                        _ => None,
                    };
                    let below = if at(&hidden, 0) != 0 {
                        0
                    } else {
                        2 - i32::from(at(&land, -1) < 0)
                    };
                    for sign in [Some(below), over].into_iter().flatten() {
                        let part = [sign % 8 * 12, sign / 8 * 9, 12, 9];
                        to.copy(
                            [15 + 10 * x, 15 + 10 * y + x % 2 * 5],
                            &signs,
                            part,
                            Mode::BLEND_ALPHA,
                        );
                    }
                }
                nothing()
            }
            _ => Ok(None),
        }
    }

    fn data(&mut self, name: &str, desk: &mut Desk<'_>) -> Answer {
        match name {
            "New" | "SetType" => return nothing(),
            "Release" => {
                self.data = Pool::default();
                return int(1);
            }
            "EnumHandle" => return int(self.data.count()),
            "Exist" | "Load" => {
                let file = desk.numbered(Class::Data, desk.int(0)?)?;
                return match file {
                    Some(file) if name == "Load" => int(self.data.add(Stream::new(file.to_vec()))),
                    file => truth(file.is_some()),
                };
            }
            "Unload" => {
                self.data.take(desk.int(0)?);
                return nothing();
            }
            _ => {}
        }
        match self.data.get_mut(desk.int(0)?) {
            Some(data) => data.call(name, desk),
            None => int(0),
        }
    }
    fn file(&mut self, name: &str, desk: &mut Desk<'_>) -> Answer {
        match name {
            "EnumHandle" => return int(self.files.count()),
            "Open" => {
                let (file, kind) = (desk.text(0)?, desk.int(1)?);
                let stream = match kind {
                    // Scripts open files for both only to read them.
                    1 | 3 => match stream::saved_file(desk, &file)? {
                        Some(bytes) => Stream::new(bytes.to_vec()),
                        None => return int(0),
                    },
                    2 => Stream::new(Vec::new()),
                    _ => return int(0),
                };
                return int(self.files.add(stream::File {
                    stream,
                    name: (kind == 2).then_some(file),
                }));
            }
            "Close" => {
                let handle = desk.int(0)?;
                if let Some(stream::File {
                    stream,
                    name: Some(name),
                }) = self.files.get(handle)
                {
                    let bytes = stream.bytes[..stream.at.min(stream.bytes.len())].to_vec();
                    if !desk.write_file(name, bytes)? {
                        log::warn!(
                            "System4 vmFile: {} could not be written",
                            desk.code_page().readable(name)
                        );
                    }
                }
                self.files.take(handle);
                return nothing();
            }
            "Delete" => return files::operation("DeleteFile", desk),
            "MakeDirectory" => return files::operation("CreateFolder", desk),
            "Find" => return stream::find(desk),
            _ => {}
        }
        match self.files.get_mut(desk.int(0)?) {
            Some(file) => file.stream.call(name, desk),
            None => int(0),
        }
    }

    fn small(&mut self, library: &[u8], name: &str, desk: &mut Desk<'_>) -> Answer {
        match (library, name) {
            (
                b"vmTimer" | b"vmMsgLog" | b"vmKey" | b"vmDialog" | b"vmCursor" | b"vmSystem",
                "Init",
            ) => nothing(),

            (b"vmTimer", "EnumHandle") => int(self.timers.count()),
            (b"vmTimer", "Open") => int(self.timers.add(0)),
            (b"vmTimer", "Close") => {
                self.timers.take(desk.int(0)?);
                nothing()
            }
            (b"vmTimer", "Set") => {
                let [handle, time] = desk.ints(0)?;
                if let Some(timer) = self.timers.get_mut(handle) {
                    *timer = desk.host.now_ms() as i64 - i64::from(time);
                }
                nothing()
            }
            (b"vmTimer", "Get") => {
                let now = desk.host.now_ms() as i64;
                int(self
                    .timers
                    .get(desk.int(0)?)
                    .map_or(0, |since| (now - since) as i32))
            }
            (b"vmTimer", "Wait") => {
                self.pause(desk, desk.int(0)?.max(0) as u64)?;
                nothing()
            }
            (b"vmTimer", "Pass") => {
                let [handle, time] = desk.ints(0)?;
                let since = self.timers.get(handle).map(|since| since + i64::from(time));
                if since.is_some_and(|end| desk.host.now_ms() as i64 <= end - 1) {
                    return Err(Stop::Wait);
                }
                nothing()
            }

            (b"vmMsgLog", "EnumHandle") => int(self.logs.count()),
            (b"vmMsgLog", "Open") => int(self.logs.add(Log {
                page: desk.page(0)?,
                at: 0,
            })),
            (b"vmMsgLog", "Close") => {
                self.logs.take(desk.int(0)?);
                nothing()
            }
            (b"vmMsgLog", "Set" | "Get") => {
                let [handle, value] = desk.ints(0)?;
                let lost = if name == "Get" { -1 } else { 0 };
                let Some(log) = self.logs.get_mut(handle) else {
                    return int(lost);
                };
                let heap = &mut desk.machine.heap;
                let length = heap
                    .page_opt(log.page)
                    .ok()
                    .flatten()
                    .map_or(0, |p| p.values.len());
                if length == 0 {
                    return int(lost);
                }
                if name == "Get" {
                    let at = (i64::from(value) + log.at as i64).rem_euclid(length as i64);
                    return int(heap.get(log.page, at as i32)?);
                }
                log.at = log.at.checked_sub(1).unwrap_or(length - 1).min(length - 1);
                heap.set(log.page, log.at as i32, value)?;
                int(1)
            }
            (b"vmMsgLog", "MsgNumToString") => {
                let number = usize::try_from(desk.int(0)?).ok();
                text(
                    number
                        .and_then(|n| desk.machine.program.messages.get(n))
                        .cloned()
                        .unwrap_or_default(),
                )
            }

            (b"vmKey", "EnumHandle") => int(self.keys.count()),
            (b"vmKey", "Open") => int(self.keys.add(Vec::new())),
            (b"vmKey", "Close") => {
                self.keys.take(desk.int(0)?);
                nothing()
            }
            (b"vmKey", "Set") => {
                let [handle, key, bits] = desk.ints(0)?;
                let keys = self.keys.get_mut(handle);
                truth(keys.map(|keys| keys.push([key, bits])).is_some())
            }
            (b"vmKey", "Get") => {
                self.poll(desk)?;
                let keys = self.keys.get(desk.int(0)?).map_or(&[][..], |k| k);
                let down = keys
                    .iter()
                    .filter(|[key, _]| desk.bridge.input.key(*key).is_ok_and(|v| v != 0));
                int(down.fold(0, |all, [_, bits]| all | bits))
            }
            (b"vmKey", "GetWheelCount") => {
                self.poll(desk)?;
                let [forward, back] = desk.bridge.input.wheel();
                desk.bridge.input.clear_wheel();
                int(back - forward)
            }
            // The player does not move the pointer for a script.
            (b"vmCursor", "SetPos") => nothing(),
            (b"vmCursor", "GetPos") => {
                let observation = desk.host.input_observation(desk.owner)?;
                crate::input::Input::validate_scope(observation, desk.owner)?;
                let (at, focused) = crate::input::Input::pointer(observation)?;
                desk.set(0, at[0])?;
                desk.set(1, at[1])?;
                int(focused)
            }

            (b"vmDialog", "MsgBox") => {
                log::info!(
                    "System4 vmDialog: {}: {}",
                    desk.unicode(0)?,
                    desk.unicode(1)?
                );
                int(1)
            }
            (b"vmSystem", "CurrentTime") => {
                let [year, month, weekday, day, hour, minute, second, _] = desk.civil_time()?;
                let page = desk.page(0)?;
                for (i, n) in (0..).zip([year, month, day, hour, minute, second, weekday]) {
                    desk.machine.heap.set(page, i, n)?;
                }
                nothing()
            }
            (b"vmSystem", "Shutdown") => {
                desk.machine.leave(0);
                nothing()
            }
            // The player opens no pages and has no menu of them.
            (b"vmSystem", "OpenWeb" | "AddURLMenu") => int(0),

            (b"vmString", "GetLength") => int(characters(desk, &desk.text(0)?).len() as i32 - 1),
            (b"vmString", "GetLengthA") => int(desk.text(0)?.len() as i32),
            (b"vmString", "IntToString" | "IntToStringA") => {
                text(digits(desk, desk.int(0)?, 0, false, name == "IntToString"))
            }
            (b"vmString", "IntToStringEx" | "IntToStringExA") => {
                let [value, figures, zero] = desk.ints(0)?;
                text(digits(
                    desk,
                    value,
                    figures,
                    zero != 0,
                    name == "IntToStringEx",
                ))
            }
            (b"vmString", "StringToInt") => {
                let all = desk.text(0)?;
                let all = String::from_utf8_lossy(&all).trim_start().to_owned();
                let end = all
                    .char_indices()
                    .find(|(i, c)| !(c.is_ascii_digit() || *i == 0 && matches!(c, '-' | '+')));
                let number = all[..end.map_or(all.len(), |(i, _)| i)]
                    .parse::<i64>()
                    .unwrap_or(0);
                int(number.clamp(i32::MIN.into(), i32::MAX.into()) as i32)
            }
            (b"vmString", "GetString") => {
                let (all, [from, count]) = (desk.text(0)?, desk.ints(1)?);
                let places = characters(desk, &all);
                let place = |n: i32| places[(n.max(0) as usize).min(places.len() - 1)];
                text(all[place(from)..place(from.max(0).saturating_add(count.max(0)))].to_vec())
            }
            _ => Ok(None),
        }
    }
}
/// The old picture of a rectangle turns away and gets smaller over the new one.
fn whirl(old: &Canvas, new: &Canvas, [x, y, w, h]: Rect, at: f32) -> Canvas {
    let (mut out, turn, size) = (new.clone(), at * std::f32::consts::TAU, 1. - at);
    let half = [w as f32 / 2., h as f32 / 2.];
    let corner = |sx: f32, sy: f32| {
        let [px, py] = [half[0] * sx * size, half[1] * sy * size];
        [
            x as f32 + half[0] + px * turn.cos() - py * turn.sin(),
            y as f32 + half[1] + px * turn.sin() + py * turn.cos(),
            x as f32 + half[0] * (1. + sx),
            y as f32 + half[1] * (1. + sy),
        ]
    };
    out.corners(
        old,
        [
            corner(-1., -1.),
            corner(1., -1.),
            corner(1., 1.),
            corner(-1., 1.),
        ],
        Mode::Both,
    );
    out
}

impl Writer {
    /// Goes through a text with its commands and draws the pieces.
    fn write(
        &mut self,
        message: &[u8],
        desk: &mut Desk<'_>,
        fonts: &mut Fonts,
    ) -> Outcome<Vec<Stroke>> {
        let mut out = Vec::new();
        let mut rest = message;
        while !rest.is_empty() {
            let end = rest.iter().position(|b| *b == b'<').unwrap_or(rest.len());
            if end > 0 {
                let (piece, look, [x, y]) = (&rest[..end], self.look, self.at);
                if look.shadow != 0 {
                    let style = Style {
                        color: look.shadow_color,
                        ..look.style
                    };
                    let at = [x + look.shadow, y + look.shadow];
                    out.push(Stroke::Write {
                        layer: 0,
                        at,
                        text: fonts.draw(desk, style, piece)?,
                    });
                }
                if look.edge != 0 {
                    let style = Style {
                        color: look.edge_color,
                        bold: look.edge.clamp(0, 32) as f32,
                        ..look.style
                    };
                    out.push(Stroke::Write {
                        layer: 1,
                        at: [x, y],
                        text: fonts.draw(desk, style, piece)?,
                    });
                }
                let text = fonts.draw(desk, look.style, piece)?;
                self.at[0] += text.advance.round() as i32;
                out.push(Stroke::Write {
                    layer: 2,
                    at: [x, y],
                    text,
                });
                rest = &rest[end..];
                continue;
            }
            let Some(length) = rest.iter().position(|b| *b == b'>') else {
                log::warn!("System4 vmDrawMsg: a command in a text has no end");
                break;
            };
            self.obey(&rest[1..length], &mut out);
            rest = &rest[length + 1..];
        }
        Ok(out)
    }
    fn obey(&mut self, command: &[u8], out: &mut Vec<Stroke>) {
        match command {
            b"/C" => self.look.style.color = self.usual.style.color,
            b"WCR" => {
                self.at = self.home;
                out.push(Stroke::Clear);
            }
            b"CR" => (self.at, self.look) = (self.home, self.usual),
            b"R" => self.at = [self.home[0], self.at[1] + self.look.style.size as i32 + 2],
            b"WA1" => {}
            _ => {
                // With an @ a command changes what later texts begin with, too.
                let whole = std::str::from_utf8(command).unwrap_or("");
                let (lasting, command) = whole
                    .strip_prefix('@')
                    .map_or((false, whole), |c| (true, c));
                let start = command
                    .find(|c: char| c.is_ascii_digit() || c == '-')
                    .unwrap_or(command.len());
                let numbers = command[start..]
                    .split(',')
                    .map(|n| n.trim().parse::<i32>().ok())
                    .collect::<Option<Vec<_>>>();
                let look = &mut self.look;
                let set: fn(&mut Look, &Look) = match (&command[..start], numbers.as_deref()) {
                    ("C", Some([r, g, b])) => {
                        look.style.color = color([*r, *g, *b]);
                        |to, from| to.style.color = from.style.color
                    }
                    // Two colours, from above to below: the one between them.
                    ("C", Some([a, b, c, d, e, f])) if lasting => {
                        look.style.color = color([(a + d) / 2, (b + e) / 2, (c + f) / 2]);
                        |to, from| to.style.color = from.style.color
                    }
                    ("B", Some([n])) if !lasting => {
                        look.style.weight = if *n != 0 { 900 } else { 700 };
                        |_, _| {}
                    }
                    ("F", Some([n])) if !lasting => {
                        look.style.face = i32::from(*n != 0);
                        |_, _| {}
                    }
                    ("E", Some([n])) => {
                        look.edge = *n;
                        |to, from| to.edge = from.edge
                    }
                    ("EC", Some([r, g, b])) => {
                        look.edge_color = color([*r, *g, *b]);
                        |to, from| to.edge_color = from.edge_color
                    }
                    ("K", Some([n])) => {
                        look.shadow = *n;
                        |to, from| to.shadow = from.shadow
                    }
                    ("KC", Some([r, g, b])) => {
                        look.shadow_color = color([*r, *g, *b]);
                        |to, from| to.shadow_color = from.shadow_color
                    }
                    ("S", Some([n])) => {
                        look.style.size = (*n).clamp(0, 512) as f32;
                        |to, from| to.style.size = from.style.size
                    }
                    ("P", Some([x, y])) => {
                        self.at = [*x, *y];
                        if lasting {
                            self.home = self.at;
                        }
                        return;
                    }
                    _ => {
                        log::warn!("System4 vmDrawMsg: the command {whole} is not known");
                        return;
                    }
                };
                if lasting {
                    set(&mut self.usual, &self.look);
                }
            }
        }
    }
}
