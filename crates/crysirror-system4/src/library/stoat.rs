//! What the later sprite engines have beside the functions of `SACT2`: sprites
//! of single characters, sprites by type and number that move together, the
//! log of what was read, and the scenes it leads back to.
use super::{
    Answer, Canvas, Desk, Outcome,
    canvas::Mode,
    float,
    fonts::{Fonts, Style, stamp},
    int,
    layers::{Layer, Numbers as Ids},
    nothing, truth,
};
use crate::{
    assets::Class,
    vm::numbers::{Numbers, named, put_text},
};
use anyhow::{Context, Result, anyhow, bail};
use std::collections::{BTreeMap, VecDeque};

#[derive(Default)]
pub(super) struct Stoat {
    ids: Ids,
    /// The look of character sprites.
    style: Style,
    settings: BTreeMap<String, i32>,
    multi: BTreeMap<(i32, i32), Multi>,
    chars: Vec<Option<Character>>,
    /// Characters that were loaded and appear with `Rebuild`.
    loaded: Option<Vec<Option<Character>>>,
    log: Log,
    scenes: VecDeque<Vec<i32>>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Move {
    from: [i32; 3],
    to: [i32; 3],
    wait: i32,
    time: i32,
    acceleration: f32,
}
struct Multi {
    z: i32,
    at: [i32; 2],
    home: [i32; 2],
    origin: i32,
    alpha: i32,
    cg: i32,
    dirty: bool,
    moving: bool,
    path: Move,
    change: [i32; 2],
    linked: bool,
    style: Style,
    layer: Layer,
}
/// Sprites of this type show a text.
const TEXT: i32 = 5;
impl Multi {
    fn new(kind: i32, ids: &mut Ids) -> Self {
        Self {
            z: 1,
            at: [0, 0],
            home: [0, 0],
            origin: 1,
            alpha: 255,
            cg: 0,
            dirty: false,
            moving: false,
            path: Move::default(),
            change: [0, 0],
            linked: kind == 0,
            style: Style::default(),
            layer: ids.layer(),
        }
    }
    /// Where the picture stands: the place can be any of nine points of it.
    fn corner(&self) -> [i32; 2] {
        let [w, h] = self.layer.size.map(|n| n as i32);
        let (x, y) = match self.origin {
            n @ 1..=9 => (-w * ((n - 1) % 3) / 2, -h * ((n - 1) / 3) / 2),
            n => (n, 3 * h / 4),
        };
        [self.at[0].saturating_add(x), self.at[1].saturating_add(y)]
    }
    fn travel(&mut self, time: i32) {
        let Move {
            from,
            to,
            wait,
            time: total,
            ..
        } = self.path;
        let done = i64::from(time) - i64::from(wait);
        let place = |i: usize| match done {
            d if time == 0 || d <= 0 => from[i],
            d if d >= i64::from(total) => to[i],
            d => {
                from[i]
                    + ((f64::from(to[i]) - f64::from(from[i])) * d as f64 / f64::from(total)) as i32
            }
        };
        self.at = [place(0), place(1)];
        self.alpha = place(2);
    }
    fn write(&self, (kind, number): (i32, i32), out: &mut Vec<i32>) {
        let (p, s) = (&self.path, &self.style);
        out.extend([
            kind,
            number,
            self.z,
            self.at[0],
            self.at[1],
            self.home[0],
            self.home[1],
            self.origin,
        ]);
        out.extend([
            self.alpha,
            self.cg,
            self.moving.into(),
            p.from[0],
            p.from[1],
            p.to[0],
            p.to[1],
            p.from[2],
        ]);
        out.extend([
            p.to[2],
            p.wait,
            p.time,
            p.acceleration.to_bits() as i32,
            self.change[0],
            self.change[1],
        ]);
        out.push(self.linked.into());
        for color in [s.color, s.edge_color] {
            out.extend(color.map(i32::from));
            out.push(255);
        }
        let edge = s.edge as i32;
        out.extend([
            s.size as i32,
            s.weight,
            s.face,
            edge,
            edge,
            edge,
            edge,
            s.spacing as i32,
        ]);
    }
    fn read(r: &mut Numbers<'_>, ids: &mut Ids) -> Option<((i32, i32), Self)> {
        let key = (r.int()?, r.int()?);
        let mut m = Self::new(key.0, ids);
        m.z = r.int()?;
        m.at = [r.int()?, r.int()?];
        m.home = [r.int()?, r.int()?];
        (m.origin, m.alpha, m.cg) = (r.int()?, r.int()?, r.int()?);
        m.moving = r.int()? != 0;
        let from = [r.int()?, r.int()?];
        let to = [r.int()?, r.int()?];
        m.path.from = [from[0], from[1], r.int()?];
        m.path.to = [to[0], to[1], r.int()?];
        (m.path.wait, m.path.time, m.path.acceleration) = (r.int()?, r.int()?, r.float()?);
        m.change = [r.int()?, r.int()?];
        m.linked = r.int()? != 0;
        m.style.color = color(r)?;
        m.style.edge_color = color(r)?;
        (m.style.size, m.style.weight, m.style.face) = (r.int()? as f32, r.int()?, r.int()?);
        let edges = [r.int()?, r.int()?, r.int()?, r.int()?];
        m.style.edge = edges[0].clamp(0, 32) as f32;
        m.style.spacing = r.int()? as f32;
        m.dirty = true;
        Some((key, m))
    }
}
fn color(r: &mut Numbers<'_>) -> Option<[u8; 3]> {
    let out = [r.int()? as u8, r.int()? as u8, r.int()? as u8];
    r.int()?;
    Some(out)
}

struct Character {
    text: Vec<u8>,
    style: Style,
    layer: Layer,
}
/// The number a character's handle has in a saved row.
const SAVED_HANDLE: i32 = 2000;
fn write_characters(chars: &[Option<Character>]) -> Vec<i32> {
    let mut out = named("CSM");
    out.extend([0, chars.len() as i32]);
    for (i, c) in chars.iter().enumerate() {
        let Some(Character {
            text,
            style: s,
            layer: l,
        }) = c
        else {
            continue;
        };
        out.push(1);
        put_text(&mut out, text);
        out.extend([s.face, s.size as i32]);
        out.extend(s.color.map(i32::from));
        out.extend([255, 1f32.to_bits() as i32, s.edge.to_bits() as i32]);
        out.extend(s.edge_color.map(i32::from));
        out.extend([
            255,
            l.at[0],
            l.at[1],
            l.z,
            l.opacity.into(),
            l.visible.into(),
            SAVED_HANDLE + i as i32,
        ]);
    }
    out
}
fn read_characters(values: &[i32], ids: &mut Ids) -> Option<Vec<Option<Character>>> {
    let mut r = Numbers::named(values, "CSM")?;
    (r.int()? == 0).then_some(())?;
    let count = usize::try_from(r.int()?).ok().filter(|n| *n <= 100_000)?;
    let mut out: Vec<Option<Character>> = std::iter::repeat_with(|| None).take(count).collect();
    while !r.is_end() {
        r.int()?;
        let text = r.text()?;
        let mut style = Style {
            face: r.int()?,
            size: r.int()?.clamp(0, 512) as f32,
            ..Style::default()
        };
        style.color = color(&mut r)?;
        r.float()?;
        style.edge = r.float()?.clamp(0.0, 32.0);
        style.edge_color = color(&mut r)?;
        let mut layer = ids.layer();
        layer.at = [r.int()?, r.int()?];
        layer.z = r.int()?;
        layer.opacity = r.int()?.clamp(0, 255) as u8;
        layer.visible = r.int()? != 0;
        let place = usize::try_from(r.int()?.checked_sub(SAVED_HANDLE)?).ok()?;
        let place = out.get_mut(place).filter(|p| p.is_none())?;
        *place = Some(Character { text, style, layer });
    }
    Some(out)
}

/// One page of the log.
#[derive(Clone, Debug, Default, PartialEq)]
struct Page {
    lines: Vec<Vec<u8>>,
    voices: Vec<Voice>,
}
/// Later versions name a voice by a text.
#[derive(Clone, Debug, PartialEq)]
enum Voice {
    Number(i32),
    Name(Vec<u8>),
}
impl Page {
    fn new() -> Self {
        Self {
            lines: vec![Vec::new()],
            voices: Vec::new(),
        }
    }
}
struct Log {
    pages: VecDeque<Page>,
    enabled: bool,
    names: bool,
}
impl Default for Log {
    fn default() -> Self {
        Self {
            pages: VecDeque::from([Page::new()]),
            enabled: true,
            names: false,
        }
    }
}
impl Log {
    const PAGES: usize = 1000;
    fn write(&self) -> Vec<i32> {
        let mut out = named("ADL");
        out.extend([0, self.pages.len() as i32]);
        for page in &self.pages {
            out.push(page.lines.len() as i32);
            page.lines.iter().for_each(|line| put_text(&mut out, line));
            out.push(page.voices.len() as i32);
            for voice in &page.voices {
                match voice {
                    Voice::Number(n) => out.push(*n),
                    Voice::Name(name) => put_text(&mut out, name),
                }
            }
        }
        out.push(1);
        out
    }
    fn read(values: &[i32], names: bool) -> Option<VecDeque<Page>> {
        let mut r = Numbers::named(values, "ADL")?;
        (r.int()? == 0).then_some(())?;
        let mut pages = VecDeque::new();
        for _ in 0..r.count()? {
            let lines = (0..r.count()?)
                .map(|_| r.text())
                .collect::<Option<Vec<_>>>()?;
            let voice = |r: &mut Numbers<'_>| {
                Some(if names {
                    Voice::Name(r.text()?)
                } else {
                    Voice::Number(r.int()?)
                })
            };
            let voices = (0..r.count()?)
                .map(|_| voice(&mut r))
                .collect::<Option<Vec<_>>>()?;
            pages.push_back(Page {
                lines: if lines.is_empty() {
                    vec![Vec::new()]
                } else {
                    lines
                },
                voices,
            });
            if pages.len() > Self::PAGES {
                pages.pop_front();
            }
        }
        (r.int()? == 1).then_some(())?;
        if pages.is_empty() {
            pages.push_back(Page::new());
        }
        Some(pages)
    }
}

/// Settings of the engine and their first values. Drawing does not need them,
/// but a script asks what it has set.
const SETTINGS: [(&str, i32); 8] = [
    ("SYSTEM_%ConfigOverFrameRateSleep", 1),
    ("SYSTEM_%ConfigSleepByInactiveWindow", 0),
    ("SYSTEM_%ReadMessageSkipping", 0),
    ("SYSTEM_%ConfigFrameSkipWhileMessageSkip", 1),
    ("SYSTEM_%InvalidateFrameSkipWhileMessageSkip", 0),
    ("KeepPreviousView_%Mode", 1),
    ("FPS_%Show", 0),
    ("DX_%UsePower2Texture", 0),
];

impl Stoat {
    pub(super) fn paths(&self) -> Vec<String> {
        let chars = self.chars.iter().flatten().map(|c| &c.layer);
        self.multi
            .values()
            .map(|m| &m.layer)
            .chain(chars)
            .filter_map(Layer::path)
            .cloned()
            .collect()
    }
    pub(super) fn call(&mut self, name: &str, desk: &mut Desk<'_>, fonts: &mut Fonts) -> Answer {
        for (setting, first) in SETTINGS {
            let (left, right) = setting.split_once('%').unwrap_or_default();
            let action = name.strip_prefix(left).and_then(|n| n.strip_suffix(right));
            match action {
                Some("Set") => {
                    self.settings.insert(setting.into(), desk.flag(0)?.into());
                    return truth(true);
                }
                Some("Get") => return int(self.settings.get(setting).copied().unwrap_or(first)),
                _ => {}
            }
        }
        if let Some(name) = name.strip_prefix("MultiSprite_") {
            return self.multi(name, desk, fonts);
        }
        if name.starts_with("CharSprite") {
            return self.character(name, desk, fonts);
        }
        if name.starts_with("ADV") {
            return self.history(name, desk);
        }
        match name {
            "SP_GetMaxZ" if !self.multi.is_empty() || !self.chars.is_empty() => {
                let sprites = desk.bridge.sact.as_ref().and_then(|s| s.sprites.as_ref());
                let most = sprites.map_or(0, |s| s.max_z());
                int(self.multi.values().map(|m| m.layer.z).fold(most, i32::max))
            }
            "SP_SetTextSprite" => {
                let number = desk.int(0)?;
                let height = self.style.size as i32;
                let Some(canvas) = fonts.letter(desk, self.style, &desk.text(1)?, height)? else {
                    return truth(false);
                };
                desk.set_picture(number, canvas)?;
                truth(true)
            }
            "SP_SetDashTextSprite" => {
                let [number, w, h] = desk.ints(0)?;
                let canvas = dash([w.max(1), h.max(1)], &self.style)?;
                desk.set_picture(number, canvas)?;
                truth(true)
            }
            "SP_SetTextSpriteType" => {
                self.style.face = desk.int(0)?;
                nothing()
            }
            "SP_SetTextSpriteSize" => {
                self.style.size = desk.int(0)?.clamp(1, 512) as f32;
                nothing()
            }
            "SP_SetTextSpriteColor" => {
                self.style.color = desk.ints(0)?.map(|c| c as u8);
                nothing()
            }
            "SP_SetTextSpriteBoldWeight" => {
                self.style.bold = desk.float(0)?.clamp(0.0, 32.0);
                nothing()
            }
            "SP_SetTextSpriteEdgeWeight" => {
                self.style.edge = desk.float(0)?.clamp(0.0, 32.0);
                nothing()
            }
            "SP_SetTextSpriteEdgeColor" => {
                self.style.edge_color = desk.ints(0)?.map(|c| c as u8);
                nothing()
            }
            "SP_GetFontWidth" => {
                let width = fonts.width_with_edge(desk, self.style, &desk.text(0)?)?;
                desk.set(1, width.ceil() as i32)?;
                truth(true)
            }
            "SP_GetTextWidthFloat" => float(fonts.width(desk, self.style, &desk.text(0)?)?),
            "SYSTEM_IsResetOnce" => truth(desk.machine.reset_once),
            "FPS_Get" => float(60.0),
            "KEY_GetState" => int(desk.bridge.input.key(desk.int(0)?)?),
            _ => Ok(None),
        }
    }

    fn sprite(&mut self, desk: &Desk<'_>) -> Result<Option<&mut Multi>> {
        let [kind, number] = desk.ints(0)?;
        if !(0..64).contains(&kind) || number < 0 {
            return Ok(None);
        }
        let ids = &mut self.ids;
        Ok(Some(
            self.multi
                .entry((kind, number))
                .or_insert_with(|| Multi::new(kind, ids)),
        ))
    }
    fn multi(&mut self, name: &str, desk: &mut Desk<'_>, fonts: &mut Fonts) -> Answer {
        match name {
            "ResetAllDefaultPos" => {
                let kind = desk.int(0)?;
                self.multi
                    .iter_mut()
                    .filter(|(k, _)| k.0 == kind)
                    .for_each(|(_, m)| m.at = m.home);
                return truth(true);
            }
            "ResetAllCG" => {
                self.multi
                    .values_mut()
                    .for_each(|m| (m.cg, m.dirty) = (0, true));
                return nothing();
            }
            "SetAllShowMessageFrame" => {
                let show = desk.flag(0)?;
                for m in self
                    .multi
                    .values_mut()
                    .filter(|m| m.linked && m.layer.visible != show)
                {
                    m.layer.visible = show;
                    m.layer.put(desk)?;
                }
                return nothing();
            }
            "GetMaxMoveTotalTime" => {
                let moving = self.multi.values().filter(|m| m.moving);
                return int(moving
                    .map(|m| m.path.time.saturating_add(m.path.wait))
                    .max()
                    .unwrap_or(0)
                    .max(0));
            }
            "SetAllMoveCurrentTime" => {
                let time = desk.int(0)?;
                self.multi
                    .values_mut()
                    .filter(|m| m.moving)
                    .for_each(|m| m.travel(time));
                return nothing();
            }
            "EndAllMove" => {
                for m in self.multi.values_mut().filter(|m| m.moving) {
                    m.at = [m.path.to[0], m.path.to[1]];
                    m.alpha = m.path.to[2];
                    m.moving = false;
                }
                return nothing();
            }
            "UpdateView" => {
                self.update(desk)?;
                return truth(true);
            }
            // Everything is drawn again with `UpdateView`.
            "Rebuild" => return nothing(),
            "Encode" => {
                let mut out = named("MSP");
                out.push(self.multi.len() as i32);
                self.multi
                    .iter()
                    .for_each(|(key, m)| m.write(*key, &mut out));
                desk.set_numbers(0, out)?;
                return truth(true);
            }
            "Decode" => {
                let values = desk.array(0)?;
                let ids = &mut self.ids;
                let read = |ids: &mut Ids| {
                    let mut r = Numbers::named(&values, "MSP")?;
                    (0..r.count()?)
                        .map(|_| Multi::read(&mut r, ids))
                        .collect::<Option<BTreeMap<_, _>>>()
                };
                let Some(new) = read(ids) else {
                    log::warn!("System4: saved sprites cannot be read");
                    return truth(false);
                };
                for m in std::mem::replace(&mut self.multi, new).into_values() {
                    m.layer.remove(desk)?;
                }
                return truth(true);
            }
            _ => {}
        }
        let kind = desk.int(0)?;
        let style =
            name.starts_with("CharSpriteProperty") || matches!(name, "SetText" | "SetCharSpace");
        if style && kind != TEXT {
            return truth(true);
        }
        if name == "SetText" {
            let text = desk.text(2)?;
            let Some(m) = self.sprite(desk)? else {
                return truth(false);
            };
            let style = Style {
                size: m.style.size.max(1.0),
                ..m.style
            };
            let drawn = fonts.draw(desk, style, &text)?;
            // The width goes by the bytes of the text.
            let size = [
                text.len().max(1) as f32 * (style.size / 2.0).floor().max(1.0),
                style.size,
            ];
            let mut canvas = Canvas::new(size.map(|n| n as u32), [0; 4])?;
            stamp(&mut canvas, [0, 0], &drawn, Mode::Lay);
            m.cg = 1;
            m.layer.at = m.corner();
            m.layer.paint(desk, Some(canvas))?;
            return truth(true);
        }
        if name == "SetCG" {
            let cg = desk.int(2)?;
            let assets = desk
                .bridge
                .assets
                .as_ref()
                .context("the game's archives are not open")?;
            if cg != 0 && assets.path(Class::Cg, cg)?.is_none() {
                log::warn!("System4: there is no picture {cg}");
                return truth(false);
            }
            if kind != TEXT
                && let Some(m) = self.sprite(desk)?
            {
                (m.cg, m.dirty) = (cg, true);
            }
            return truth(true);
        }
        let Some(m) = self.sprite(desk)? else {
            return truth(false);
        };
        match name {
            "SetPos" => m.at = desk.ints(2)?,
            "SetDefaultPos" => m.home = desk.ints(2)?,
            "SetZ" => m.z = desk.int(2)?,
            "SetAlpha" => m.alpha = desk.int(2)?,
            "SetTransitionInfo" => m.change = desk.ints(2)?,
            "SetLinkedMessageFrame" => m.linked = desk.flag(2)?,
            "SetParentMessageFrameNum" => {}
            "SetOriginPosMode" => m.origin = desk.int(2)?,
            "SetCharSpace" => m.style.spacing = desk.int(2)?.clamp(-4096, 4096) as f32,
            "CharSpriteProperty_SetType" => m.style.face = desk.int(2)?,
            "CharSpriteProperty_SetSize" => m.style.size = desk.int(2)?.clamp(1, 512) as f32,
            "CharSpriteProperty_SetColor" => m.style.color = desk.ints(2)?.map(|c| c as u8),
            "CharSpriteProperty_SetBoldWeight" => m.style.weight = (desk.float(2)? * 1000.0) as i32,
            "CharSpriteProperty_SetEdgeWeight" => m.style.edge = desk.float(2)?.clamp(0.0, 32.0),
            "CharSpriteProperty_SetEdgeColor" => {
                m.style.edge_color = desk.ints(2)?.map(|c| c as u8)
            }
            "GetTransitionInfo" => {
                desk.set(2, m.change[0])?;
                desk.set(3, m.change[1])?;
            }
            "GetCG" => return int(m.cg),
            "GetPos" => {
                desk.set(2, m.at[0])?;
                desk.set(3, m.at[1])?;
            }
            "GetAlpha" => desk.set(2, m.alpha)?,
            "ResetDefaultPos" => m.at = m.home,
            "BeginMove" => {
                let [x0, y0, x1, y1, time, wait] = desk.ints(2)?;
                let acceleration = desk.float(8)?;
                m.path = Move {
                    from: [x0, y0, m.alpha],
                    to: [x1, y1, m.alpha],
                    wait,
                    time,
                    acceleration,
                };
                m.moving = true;
            }
            "BeginMoveWithAlpha" => {
                let [x0, y0, a0, x1, y1, a1, time, wait] = desk.ints(2)?;
                m.path = Move {
                    from: [x0, y0, a0],
                    to: [x1, y1, a1],
                    wait,
                    time,
                    acceleration: desk.float(10)?,
                };
                m.moving = true;
            }
            _ => return Ok(None),
        }
        truth(true)
    }
    /// Brings what was set to the scene.
    fn update(&mut self, desk: &mut Desk<'_>) -> Outcome<()> {
        let mut pictures = Vec::new();
        for (key, m) in self
            .multi
            .iter()
            .filter(|(k, m)| m.dirty && !(k.0 == TEXT && m.cg != 0))
        {
            let mut picture = None;
            if m.cg != 0
                && let Some(file) = desk.numbered(Class::Cg, m.cg)?
            {
                picture = desk.decode(&file)?;
            }
            pictures.push((*key, picture));
        }
        for (key, picture) in pictures {
            if let Some(m) = self.multi.get_mut(&key) {
                m.layer.paint(desk, picture)?;
            }
        }
        for m in self.multi.values_mut() {
            m.dirty = false;
            let new = (m.corner(), m.z, m.alpha.clamp(0, 255) as u8);
            if new != (m.layer.at, m.layer.z, m.layer.opacity) {
                (m.layer.at, m.layer.z, m.layer.opacity) = new;
                m.layer.put(desk)?;
            }
        }
        Ok(())
    }

    fn character(&mut self, name: &str, desk: &mut Desk<'_>, fonts: &mut Fonts) -> Answer {
        match name {
            "CharSpriteManager_CreateHandle" => {
                let at = self
                    .chars
                    .iter()
                    .position(Option::is_none)
                    .unwrap_or_else(|| {
                        self.chars.push(None);
                        self.chars.len() - 1
                    });
                let layer = self.ids.layer();
                self.chars[at] = Some(Character {
                    text: Vec::new(),
                    style: Style::default(),
                    layer,
                });
                return int(at as i32);
            }
            "CharSpriteManager_ReleaseHandle" => {
                let place = usize::try_from(desk.int(0)?)
                    .ok()
                    .and_then(|i| self.chars.get_mut(i));
                let Some(old) = place.and_then(Option::take) else {
                    return truth(false);
                };
                if old.layer.path().is_some() {
                    old.layer.remove(desk)?;
                }
                return truth(true);
            }
            "CharSpriteManager_Clear" => {
                for old in self
                    .chars
                    .drain(..)
                    .flatten()
                    .filter(|c| c.layer.path().is_some())
                {
                    old.layer.remove(desk)?;
                }
                return nothing();
            }
            "CharSpriteManager_Rebuild" => {
                let mut pictures = Vec::new();
                for c in self.loaded.iter().flatten().flatten() {
                    pictures.push(render(&c.text, c.style, desk, fonts)?);
                }
                if let Some(new) = self.loaded.take() {
                    for old in std::mem::replace(&mut self.chars, new)
                        .into_iter()
                        .flatten()
                    {
                        if old.layer.path().is_some() {
                            old.layer.remove(desk)?;
                        }
                    }
                    for (c, picture) in self.chars.iter_mut().flatten().zip(pictures) {
                        c.layer.paint(desk, picture)?;
                    }
                }
                return nothing();
            }
            "CharSpriteManager_Save" => {
                desk.set_numbers(0, write_characters(&self.chars))?;
                return truth(true);
            }
            "CharSpriteManager_Load" => {
                let Some(new) = read_characters(&desk.array(0)?, &mut self.ids) else {
                    log::warn!("System4: saved characters cannot be read");
                    return truth(false);
                };
                self.loaded = Some(new);
                return truth(true);
            }
            _ => {}
        }
        let handle = desk.int(0)?;
        let place = usize::try_from(handle)
            .ok()
            .and_then(|i| self.chars.get_mut(i));
        let c = place
            .and_then(Option::as_mut)
            .with_context(|| format!("there is no character sprite {handle}"))?;
        match name {
            "CharSprite_SetChar" => {
                let text = desk.text(1)?;
                let style = character_style(desk)?;
                let picture = render(&text, style, desk, fonts)?;
                (c.text, c.style) = (text, style);
                c.layer.paint(desk, picture)?;
                nothing()
            }
            "CharSprite_GetChar" => {
                desk.set_text(1, c.text.clone())?;
                nothing()
            }
            "CharSprite_GetAlphaRate" => int(c.layer.opacity.into()),
            _ => {
                match name {
                    "CharSprite_SetPos" => c.layer.at = desk.ints(1)?,
                    "CharSprite_SetZ" => c.layer.z = desk.int(1)?,
                    "CharSprite_SetAlphaRate" => c.layer.opacity = desk.int(1)?.clamp(0, 255) as u8,
                    "CharSprite_SetShow" => c.layer.visible = desk.flag(1)?,
                    "CharSprite_Release" => {
                        c.text.clear();
                        c.layer.paint(desk, None)?;
                    }
                    _ => return Ok(None),
                }
                c.layer.put(desk)?;
                nothing()
            }
        }
    }

    /// `ADVLogList` and `ADVSceneKeeper`.
    pub(super) fn history(&mut self, name: &str, desk: &mut Desk<'_>) -> Answer {
        let log = &mut self.log;
        let last = log
            .pages
            .back_mut()
            .ok_or_else(|| anyhow!("a log has no page"))?;
        let page = |log: &VecDeque<Page>, number: i32| {
            let page = usize::try_from(number)
                .ok()
                .and_then(|n| log.get(n))
                .cloned();
            page.with_context(|| format!("the log has no page {number}"))
        };
        match name {
            "ADVLogList_Clear" => log.pages = VecDeque::from([Page::new()]),
            "ADVLogList_AddText" if log.enabled => {
                let text = desk.text(0)?;
                last.lines
                    .last_mut()
                    .context("a page has no line")?
                    .extend(text);
            }
            "ADVLogList_AddNewLine" if log.enabled => last.lines.push(Vec::new()),
            "ADVLogList_AddNewPage" if log.enabled => {
                log.pages.push_back(Page::new());
                if log.pages.len() >= Log::PAGES {
                    log.pages.pop_front();
                }
            }
            "ADVLogList_AddVoice" if log.enabled => {
                log.names = desk.is_text(0);
                let voice = if log.names {
                    Voice::Name(desk.text(0)?)
                } else {
                    Voice::Number(desk.int(0)?)
                };
                last.voices.push(voice);
            }
            "ADVLogList_AddText"
            | "ADVLogList_AddNewLine"
            | "ADVLogList_AddNewPage"
            | "ADVLogList_AddVoice" => {}
            "ADVLogList_SetEnable" => log.enabled = desk.flag(0)?,
            "ADVLogList_IsEnable" => return truth(log.enabled),
            "ADVLogList_GetNumofADVLog" => return int(log.pages.len() as i32),
            "ADVLogList_GetNumofADVLogText" => {
                return int(page(&log.pages, desk.int(0)?)?.lines.len() as i32);
            }
            "ADVLogList_GetADVLogText" => {
                let line = usize::try_from(desk.int(1)?).ok();
                let found = page(&log.pages, desk.int(0)?)?;
                let text = line
                    .and_then(|n| found.lines.get(n))
                    .context("a page of the log has no such line")?;
                desk.set_text(2, text.clone())?;
            }
            "ADVLogList_GetNumofADVLogVoice" => {
                return int(page(&log.pages, desk.int(0)?)?.voices.len() as i32);
            }
            "ADVLogList_GetADVLogVoice" => {
                let voices = page(&log.pages, desk.int(0)?)?.voices;
                if desk.count() == 1 {
                    return int(voices
                        .last()
                        .map_or(0, |v| if let Voice::Number(n) = v { *n } else { 0 }));
                }
                let voice = usize::try_from(desk.int(1)?)
                    .ok()
                    .and_then(|n| voices.get(n));
                match voice.context("a page of the log has no such voice")? {
                    Voice::Number(n) => return int(*n),
                    Voice::Name(name) => desk.set_text(2, name.clone())?,
                }
            }
            "ADVLogList_Save" => {
                desk.set_numbers(0, log.write())?;
                return truth(true);
            }
            "ADVLogList_Load" => {
                let names = log.names
                    || desk.machine.program.libraries.iter().any(|l| {
                        let voice = |f: &crate::ain::HllFunction| {
                            f.name == b"ADVLogList_AddVoice"
                                && f.arguments.iter().any(|a| a.1 == 12)
                        };
                        l.functions.iter().any(voice)
                    });
                let read = Log::read(&desk.array(0)?, names);
                let ok = read.is_some();
                log.pages = read.unwrap_or_else(|| VecDeque::from([Page::new()]));
                return truth(ok);
            }
            "ADVSceneKeeper_AddADVScene" => {
                let mut out = named("SCN");
                desk.machine.put_structure(desk.page(0)?, false, &mut out)?;
                self.scenes.push_back(out);
                if self.scenes.len() > 500 {
                    self.scenes.pop_front();
                }
                return truth(true);
            }
            "ADVSceneKeeper_GetNumofADVScene" => return int(self.scenes.len() as i32),
            "ADVSceneKeeper_GetADVScene" => {
                let scene = usize::try_from(desk.int(0)?)
                    .ok()
                    .and_then(|n| self.scenes.get(n));
                let Some(mut r) = scene.and_then(|s| Numbers::named(s, "SCN")) else {
                    return truth(false);
                };
                let slot = desk.page(1)?;
                return truth(desk.machine.take_structure(slot, false, &mut r)?);
            }
            "ADVSceneKeeper_Clear" => self.scenes.clear(),
            "ADVSceneKeeper_Save" => {
                let mut out = named("SCS");
                out.extend([0, self.scenes.len() as i32]);
                for scene in &self.scenes {
                    out.push(scene.len() as i32);
                    out.extend(scene);
                }
                desk.set_numbers(0, out)?;
                return truth(true);
            }
            "ADVSceneKeeper_Load" => {
                let values = desk.array(0)?;
                let read = || {
                    let mut r = Numbers::named(&values, "SCS")?;
                    (r.int()? == 0).then_some(())?;
                    let scene = |r: &mut Numbers<'_>| {
                        (0..r.count()?).map(|_| r.int()).collect::<Option<Vec<_>>>()
                    };
                    (0..r.count()?)
                        .map(|_| scene(&mut r))
                        .collect::<Option<VecDeque<_>>>()
                };
                let scenes = read();
                let ok = scenes.is_some();
                self.scenes = scenes.unwrap_or_default();
                return truth(ok);
            }
            _ => return Ok(None),
        }
        nothing()
    }
}

fn render(
    text: &[u8],
    style: Style,
    desk: &mut Desk<'_>,
    fonts: &mut Fonts,
) -> Outcome<Option<Canvas>> {
    if text.is_empty() {
        return Ok(None);
    }
    fonts.letter(desk, style, text, (style.size * 1.5) as i32)
}
/// The look of a character, from the structure that describes it: face, size,
/// colour, weight, edge, colour of the edge.
fn character_style(desk: &Desk<'_>) -> Result<Style> {
    let heap = &desk.machine.heap;
    let [face, size, color, _, edge, edge_color] = heap.page(desk.page(2)?)?.values[..] else {
        bail!("a character's look has other members than expected");
    };
    let rgb = |slot: i32| -> Result<[u8; 3]> {
        let [r, g, b, _] = heap.page(slot)?.values[..] else {
            bail!("a colour has other members than expected");
        };
        Ok([r, g, b].map(|c| c as u8))
    };
    Ok(Style {
        face,
        size: size.clamp(1, 512) as f32,
        edge: f32::from_bits(edge as u32).clamp(0.0, 32.0),
        color: rgb(color)?,
        edge_color: rgb(edge_color)?,
        ..Style::default()
    })
}
/// A long dash in the look of a text.
fn dash([w, h]: [i32; 2], style: &Style) -> Result<Canvas> {
    let mut out = Canvas::new([w as u32, h as u32], [0; 4])?;
    let left = (style.size * 0.12).round() as i32;
    let thick = ((style.size * 0.06).round() as i32).max(1);
    let top = (style.size as i32 - thick) / 2;
    let edge = style.edge.ceil() as i32;
    for (grown, [r, g, b]) in [
        (edge, style.edge_color),
        (style.bold.ceil() as i32, style.color),
    ] {
        if grown > 0 || [r, g, b] == style.color {
            let rect = [
                left - grown,
                top - grown,
                w - 2 * left + 2 * grown,
                thick + 2 * grown,
            ];
            out.fill(rect, [r, g, b, 255], Mode::Both);
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sprites_stand_and_move() {
        let mut m = Multi::new(1, &mut Ids::default());
        m.layer.size = [10, 20];
        m.at = [100, 100];
        let corners = [1, 2, 3, 5, 9].map(|n| {
            m.origin = n;
            m.corner()
        });
        assert_eq!(
            corners,
            [[100, 100], [95, 100], [90, 100], [95, 90], [90, 80]]
        );
        m.path = Move {
            from: [0, 0, 255],
            to: [100, -50, 55],
            wait: 10,
            time: 100,
            acceleration: 0.0,
        };
        let places = [0, 10, 60, 110, 500].map(|t| {
            m.travel(t);
            [m.at[0], m.at[1], m.alpha]
        });
        assert_eq!(
            places,
            [
                [0, 0, 255],
                [0, 0, 255],
                [50, -25, 155],
                [100, -50, 55],
                [100, -50, 55]
            ]
        );
    }
    #[test]
    fn sprites_and_characters_survive_as_numbers() {
        let mut ids = Ids::default();
        let mut m = Multi::new(0, &mut ids);
        (m.z, m.at, m.home, m.cg, m.moving, m.change) = (4, [1, 2], [3, 4], 77, true, [5, 6]);
        m.style.color = [1, 2, 3];
        m.style.spacing = -2.0;
        let mut row = Vec::new();
        m.write((0, 9), &mut row);
        assert_eq!(row.len(), 39);
        let (key, again) = Multi::read(&mut Numbers::new(&row), &mut ids).unwrap();
        let mut second = Vec::new();
        again.write(key, &mut second);
        assert_eq!((key, second), ((0, 9), row));

        let mut layer = ids.layer();
        (layer.at, layer.z, layer.visible) = ([7, 8], 9, false);
        let style = Style {
            edge: 1.5,
            size: 20.0,
            ..Style::default()
        };
        let chars = [
            None,
            Some(Character {
                text: b"\x82\xa0".to_vec(),
                style,
                layer,
            }),
        ];
        let row = write_characters(&chars);
        let again = read_characters(&row, &mut ids).unwrap();
        assert!(again[0].is_none());
        assert_eq!(write_characters(&again), row);
        assert!(read_characters(&row[..row.len() - 1], &mut ids).is_none());
    }
    #[test]
    fn the_log_survives_as_numbers() {
        let mut log = Log::default();
        log.pages[0].lines[0] = b"one".to_vec();
        log.pages[0].voices.push(Voice::Number(5));
        log.pages.push_back(Page {
            lines: vec![b"two".to_vec(), Vec::new()],
            voices: Vec::new(),
        });
        let row = log.write();
        assert_eq!(Log::read(&row, false).unwrap(), log.pages);
        assert!(Log::read(&row[..row.len() - 1], false).is_none());
        assert!(Log::read(&[1, 2], false).is_none());
        log.pages[0].voices[0] = Voice::Name(b"v1".to_vec());
        assert_eq!(Log::read(&log.write(), true).unwrap(), log.pages);
    }
}
