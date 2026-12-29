// SPDX-License-Identifier: MPL-2.0
//! The pictures the player has seen, by character.

use super::{Buttons, Corners, Fade, Scroll, draw_text, width};
use crate::{
    animation::Animation,
    draw::{Canvas, SCREEN, Sprite, Texture, black, sprite, white},
    engine::Engine,
    files::Mount,
    geometry::{Rect, Vec2, rect, vec2},
    input::{Input, pad},
    mo6tw::{ALBUM_FILES, ALBUM_FLAGS, sheet},
    picture,
    text::{self, Glyph},
    vars::*,
};
use std::ops::Range;

const fn on_sheet(x: f32, y: f32, w: f32, h: f32) -> Sprite {
    sprite(sheet::ALBUM, x, y, w, h)
}

const BACK: Sprite = on_sheet(0.0, 0.0, 1280.0, 720.0);
const GROUPS: usize = 6;
/// Two characters whose name is hidden at first.
const HIDDEN_BY_PICTURES: usize = 3;
const HIDDEN_BY_FLAG: usize = 4;
const HIDDEN_FLAG: usize = 830;
/// First picture of each character.
const FIRST: [usize; GROUPS + 1] = [0, 20, 37, 53, 65, 78, ALBUM_FLAGS.len()];
/// Left and width of the portraits; the last group has one in halves.
const PORTRAITS: [[f32; 2]; GROUPS - 1] = [
    [1.0, 383.0],
    [384.0, 413.0],
    [797.0, 484.0],
    [1636.0, 326.0],
    [1281.0, 355.0],
];
const OTHERS: [Sprite; 2] = [
    sprite(sheet::PORTRAITS, 409.0, 725.0, 406.0, 298.0),
    sprite(sheet::PORTRAITS, 1.0, 725.0, 406.0, 298.0),
];
const PORTRAIT_RIGHT: f32 = 1282.0;

const PICTURE: Vec2 = vec2(240.0, 135.0);
const LOCKED: Sprite = on_sheet(1698.0, 731.0, 240.0, 135.0);
const BORDER: Sprite = on_sheet(1425.0, 721.0, 262.0, 158.0);
const CORNERS: Corners = Corners::new(sheet::ALBUM, 1425.0, 881.0);
const VIEW: Rect = rect(127.0, 106.0, 810.0, 550.0);
const COLUMNS: usize = 3;
const STEP: Vec2 = vec2(262.0, 188.0);
const NUMBER_SIZE: f32 = 21.0;
const ARROWS: [(Sprite, Vec2); 2] = [
    (on_sheet(1473.0, 881.0, 34.0, 22.0), vec2(519.0, 84.0)),
    (on_sheet(1473.0, 905.0, 34.0, 22.0), vec2(519.0, 665.0)),
];

/// Pictures of a character.
struct Group {
    id: usize,
    pictures: Range<usize>,
    buttons: Buttons,
    scroll: Scroll,
    /// Seen versions of each picture, as text and as a number.
    numbers: Vec<Vec<Glyph>>,
    seen: Vec<bool>,
}

/// A picture over the whole screen.
struct Viewer {
    versions: Vec<Version>,
    at: usize,
    fade: Fade,
    change: Animation,
    scale: f32,
    /// The picture's middle from the screen's.
    middle: Vec2,
    /// How far the pointer moved since it was pressed.
    dragged: Option<f32>,
}

/// One version of a picture, from up to two files.
struct Version {
    files: Vec<(u32, Rect)>,
    size: Vec2,
}

pub struct Album {
    pub fade: Fade,
    characters: Buttons,
    hidden: [bool; GROUPS],
    group: Option<Group>,
    viewer: Option<Viewer>,
    glow: Animation,
    twitch: Animation,
    blink: Animation,
    pointer: Vec2,
}

impl Default for Album {
    fn default() -> Self {
        let areas = (0..GROUPS).map(|row| {
            let x = if row % 2 == 0 { 149.0 } else { 421.0 };
            rect(x, 115.0 + 90.0 * row as f32, 710.0, 86.0)
        });
        Self {
            fade: Fade::default(),
            characters: Buttons::list(areas),
            hidden: [false; GROUPS],
            group: None,
            viewer: None,
            glow: Animation::swinging(0.5),
            twitch: Animation::endless(0.5),
            blink: Animation::swinging(0.2),
            pointer: vec2(0.0, 0.0),
        }
    }
}

fn seen(engine: &Engine, picture: usize) -> usize {
    let flags = ALBUM_FLAGS[picture].iter();
    flags
        .filter(|flag| engine.save.picture(usize::from(**flag)))
        .count()
}

impl Album {
    pub fn update(&mut self, engine: &mut Engine, focused: bool) {
        for animation in [&mut self.glow, &mut self.twitch, &mut self.blink] {
            animation.update();
        }
        if self.fade.follow(engine.vars[SW_ALBUM_ALPHA] >= 256) {
            (self.group, self.viewer) = (None, None);
            let range = FIRST[HIDDEN_BY_PICTURES]..FIRST[HIDDEN_BY_PICTURES + 1];
            self.hidden[HIDDEN_BY_PICTURES] = range.map(|id| seen(engine, id)).sum::<usize>() == 0;
            self.hidden[HIDDEN_BY_FLAG] = !engine.vars.flag(HIDDEN_FLAG);
        }
        if let Some(viewer) = &mut self.viewer {
            viewer.fade.update();
            viewer.change.update();
        }
        if self
            .viewer
            .as_ref()
            .is_some_and(|viewer| viewer.fade.hidden())
        {
            self.viewer = None;
        }
        let moved =
            engine.input.pointer - std::mem::replace(&mut self.pointer, engine.input.pointer);
        if !focused || !self.fade.shown() {
            return;
        }
        let back = engine.input.any(pad::B);
        if let Some(viewer) = &mut self.viewer {
            if back || viewer.update(&engine.input, moved) {
                viewer.fade.hide();
            }
            return;
        }
        let Some(group) = &mut self.group else {
            if back {
                engine.vars.set_flag(SF_ALBUMEND, true);
            }
            let chosen = self.characters.update(&engine.input, vec2(0.0, 0.0));
            // The name of the other one is only a picture.
            let closed = |id: usize| id == HIDDEN_BY_PICTURES && self.hidden[id];
            if let Some(id) = chosen.filter(|id| !closed(*id)) {
                self.group = Some(Group::new(engine, id));
            }
            return;
        };
        if back {
            self.group = None;
            return;
        }
        if let Some(picture) = group.update(&engine.input) {
            self.viewer = Viewer::open(engine, picture);
        }
    }

    pub fn draw(&self, canvas: &mut Canvas) {
        let tint = self.fade.tint();
        if tint[3] == 0.0 {
            return;
        }
        canvas.sprite(BACK, vec2(0.0, 0.0), tint);
        match &self.group {
            Some(group) => {
                group.draw(canvas, tint[3], self.twitch.progress);
                if self.blink.progress >= 0.5 {
                    group.draw_arrows(canvas, tint[3]);
                }
            }
            None => {
                for (id, area) in self.characters.areas.iter().enumerate() {
                    let [plain, lit] = character(id, self.hidden[id]);
                    canvas.sprite(plain, area.position(), tint);
                    if self.characters.focus == Some(id) {
                        let glow = white(tint[3] * self.glow.smooth());
                        canvas.sprite(lit, area.position(), glow);
                    }
                }
            }
        }
        if let Some(viewer) = &self.viewer {
            viewer.draw(canvas);
        }
    }
}

/// The name of a character, plain and chosen.
fn character(id: usize, hidden: bool) -> [Sprite; 2] {
    let name = |sheet, x, y| sprite(sheet, x, y, 710.0, 86.0);
    match (id, hidden) {
        (HIDDEN_BY_PICTURES, true) => [529.0, 617.0].map(|y| name(sheet::ALBUM, 1281.0, y)),
        (HIDDEN_BY_FLAG, true) => [813.0, 725.0].map(|y| name(sheet::PORTRAITS, 817.0, y)),
        _ => {
            let [column, row] = [(id / 3) as f32, (id % 3) as f32];
            [
                name(sheet::ALBUM, 1.0 + 712.0 * column, 761.0 + 88.0 * row),
                name(sheet::ALBUM, 1281.0, 1.0 + 88.0 * id as f32),
            ]
        }
    }
}

/// A small picture: blocks of 4 by 7, two to a sheet.
fn small(picture: usize) -> Sprite {
    let [block, place] = [picture / 28, picture % 28];
    let left = [1.0, 969.0][block % 2];
    sprite(
        sheet::ALBUM_PICTURES[block / 2],
        left + 242.0 * (place % 4) as f32,
        1.0 + 137.0 * (place / 4) as f32,
        PICTURE.x,
        PICTURE.y,
    )
}

impl Group {
    fn new(engine: &Engine, id: usize) -> Self {
        let pictures = FIRST[id]..FIRST[id + 1];
        let areas = (0..pictures.len()).map(|index| {
            let by = vec2(
                STEP.x * (index % COLUMNS) as f32,
                STEP.y * (index / COLUMNS) as f32,
            );
            rect(154.0 + by.x, 130.0 + by.y, PICTURE.x, PICTURE.y)
        });
        let buttons = Buttons {
            view: Some(VIEW),
            ..Buttons::new(COLUMNS, areas)
        };
        let mut group = Self {
            id,
            pictures: pictures.clone(),
            scroll: Scroll::default(),
            numbers: Vec::new(),
            seen: Vec::new(),
            buttons,
        };
        for (picture, area) in pictures.zip(&group.buttons.areas) {
            let seen = seen(engine, picture);
            let all = ALBUM_FLAGS[picture].len();
            let number = if seen > 0 {
                format!("{seen}/{all}")
            } else {
                "??/??".to_owned()
            };
            let mut line = text::own_line(&number, vec2(0.0, 0.0), NUMBER_SIZE, 0);
            let corner = vec2(area.right() - 6.0, area.bottom() - 6.0);
            let by = corner - vec2(width(&line), NUMBER_SIZE);
            text::shift(&mut line, by);
            group.numbers.push(line);
            group.seen.push(seen > 0);
        }
        let bottom = group.buttons.areas.last().map_or(0.0, |area| area.bottom());
        group.scroll.most = (bottom + 24.0 - VIEW.bottom()).max(0.0);
        group
    }

    fn update(&mut self, input: &Input) -> Option<usize> {
        let mut by = input.wheel as f32;
        if input.clicked() {
            for ((arrow, at), direction) in ARROWS.iter().zip([-1.0, 1.0]) {
                if arrow.bounds.at(*at).contains(input.pointer) {
                    by = direction;
                }
            }
        }
        self.scroll.by(by * STEP.y);
        let chosen = self.buttons.update(input, vec2(0.0, -self.scroll.at));
        let moved = input.repeated & (pad::UP | pad::DOWN | pad::LEFT | pad::RIGHT) != 0;
        if let Some(area) = self.buttons.focused().filter(|_| moved) {
            let frame = rect(area.x, area.y - 24.0, area.w, area.h + 48.0);
            self.scroll.reveal(frame, VIEW);
        }
        let chosen = chosen.filter(|chosen| self.seen[*chosen])?;
        Some(self.pictures.start + chosen)
    }

    fn draw(&self, canvas: &mut Canvas, opacity: f32, twitch: f32) {
        let tint = white(opacity);
        if let Some([x, w]) = PORTRAITS.get(self.id) {
            let portrait = sprite(sheet::PORTRAITS, *x, 1.0, *w, 640.0);
            canvas.sprite(portrait, vec2(PORTRAIT_RIGHT - w, 80.0), tint);
        } else {
            for (half, y) in OTHERS.iter().zip([124.0, 124.0 + 298.0]) {
                canvas.sprite(*half, vec2(PORTRAIT_RIGHT - half.bounds.w, y), tint);
            }
        }
        let by = vec2(0.0, -self.scroll.at);
        canvas.clipped(VIEW, |canvas| {
            for (index, area) in self.buttons.areas.iter().enumerate() {
                let area = area.moved(by);
                if area.intersection(VIEW).is_none() {
                    continue;
                }
                canvas.sprite(BORDER, area.position() + vec2(-8.0, -9.0), tint);
                let picture = if self.seen[index] {
                    small(self.pictures.start + index)
                } else {
                    LOCKED
                };
                canvas.sprite(picture, area.position(), tint);
                if self.buttons.focus == Some(index) {
                    CORNERS.draw(canvas, area, twitch, tint);
                }
                let mut number = self.numbers[index].clone();
                text::shift(&mut number, by);
                draw_text(canvas, &number, opacity);
            }
        });
    }

    fn draw_arrows(&self, canvas: &mut Canvas, opacity: f32) {
        let [up, down] = ARROWS;
        if self.scroll.at > 0.0 {
            canvas.sprite(up.0, up.1, white(opacity));
        }
        if self.scroll.at < self.scroll.most {
            canvas.sprite(down.0, down.1, white(opacity));
        }
    }
}

const LARGEST: f32 = 2.0;
/// Pixels that a click may move without being a drag.
const CLICK: f32 = 6.0;

impl Viewer {
    /// Only the versions that the player has seen.
    fn open(engine: &mut Engine, picture: usize) -> Option<Self> {
        let mut versions = Vec::new();
        for (flag, files) in ALBUM_FLAGS[picture].iter().zip(ALBUM_FILES[picture]) {
            if !engine.save.picture(usize::from(*flag)) {
                continue;
            }
            match Version::read(engine, files) {
                Ok(version) => versions.push(version),
                Err(error) => engine.note(format!("album picture {picture}: {error:#}")),
            }
        }
        let scale = versions.first()?.smallest();
        let mut viewer = Self {
            versions,
            at: 0,
            fade: Fade::new(0.5),
            change: Animation::new(0.5, 0.5),
            scale,
            middle: vec2(0.0, 0.0),
            dragged: None,
        };
        viewer.change.finish_in();
        viewer.fade.show();
        Some(viewer)
    }

    /// Returns true after the last version.
    fn update(&mut self, input: &Input, moved: Vec2) -> bool {
        let part = |pad: u32| f32::from(u8::from(input.down & pad != 0));
        let mut by = vec2(
            part(pad::RIGHT) - part(pad::LEFT),
            part(pad::DOWN) - part(pad::UP),
        ) * 10.0;
        let mut next = input.pressed & pad::A != 0;
        if input.clicked() {
            self.dragged = Some(0.0);
        } else if let Some(dragged) = &mut self.dragged {
            if input.mouse_down & pad::A != 0 {
                *dragged += moved.x.abs() + moved.y.abs();
                by = by + moved;
            } else {
                next |= *dragged < CLICK;
                self.dragged = None;
            }
        }
        let version = &self.versions[self.at];
        let grow = part(pad::Y) - part(pad::X) - 10.0 * input.wheel as f32;
        let scale = (self.scale + 0.01 * grow).clamp(version.smallest(), LARGEST);
        self.middle = (self.middle + by) * (scale / self.scale);
        self.scale = scale;
        // No further than the edges of the picture.
        let room = |size: f32, screen: f32| ((size * scale - screen) / 2.0).max(0.0);
        let [x, y] = [
            room(version.size.x, SCREEN.w),
            room(version.size.y, SCREEN.h),
        ];
        self.middle = vec2(self.middle.x.clamp(-x, x), self.middle.y.clamp(-y, y));
        if !next {
            return false;
        }
        if self.at + 1 == self.versions.len() {
            return true;
        }
        self.at += 1;
        self.scale = self.scale.max(self.versions[self.at].smallest());
        self.change.restart();
        false
    }

    fn draw(&self, canvas: &mut Canvas) {
        let opacity = self.fade.opacity();
        canvas.fill(SCREEN, black(opacity));
        if self.at > 0 && self.change.playing {
            self.draw_version(canvas, self.at - 1, opacity);
        }
        self.draw_version(canvas, self.at, opacity * self.change.smooth());
    }

    fn draw_version(&self, canvas: &mut Canvas, at: usize, opacity: f32) {
        let version = &self.versions[at];
        let corner = SCREEN.center() + self.middle - version.size * (self.scale / 2.0);
        for (file, area) in &version.files {
            let target = corner + area.position() * self.scale;
            let (w, h) = (area.w * self.scale, area.h * self.scale);
            let source = rect(0.0, 0.0, area.w, area.h);
            let target = rect(target.x, target.y, w, h);
            canvas.picture(Texture::Background(*file), source, target, white(opacity));
        }
    }
}

impl Version {
    /// The files lie below each other, and overlap by two pixels.
    fn read(engine: &mut Engine, files: &[u16]) -> anyhow::Result<Self> {
        let mut version = Self {
            files: Vec::new(),
            size: vec2(0.0, 0.0),
        };
        for file in files {
            let file = u32::from(*file);
            let [w, h] = picture::size(&engine.files.read(Mount::Background, file)?)?;
            let top = match version.files.is_empty() {
                true => 0.0,
                false => version.size.y - 2.0,
            };
            let area = rect(0.0, top, w as f32, h as f32);
            version.files.push((file, area));
            version.size = vec2(version.size.x.max(area.w), area.bottom());
        }
        Ok(version)
    }

    /// The scale at which the whole height shows.
    fn smallest(&self) -> f32 {
        (SCREEN.h / self.size.y.max(1.0)).min(1.0)
    }
}
