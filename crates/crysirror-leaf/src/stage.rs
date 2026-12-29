// SPDX-License-Identifier: MPL-2.0
//! What scripts have put on the screen, and how it is changing. Times are ticks of a
//! sixtieth of a second, which scripts count in.

use crate::{animation::Playing, reel::Reel, weather::Weather};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    f32::consts::{FRAC_PI_2, TAU},
};

pub const WIDTH: f32 = 1280.0;
pub const HEIGHT: f32 = 720.0;
pub const TICKS_PER_SECOND: u64 = 60;

/// How far something is, from 0 to 1.
pub fn progress(now: u64, start: u64, length: u64) -> f32 {
    if length == 0 {
        return 1.0;
    }
    (now.saturating_sub(start) as f32 / length as f32).min(1.0)
}

/// Numbers on their way from one set to another.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Glide {
    from: [f32; 4],
    pub to: [f32; 4],
    start: u64,
    length: u64,
    /// 0 even, 1 slow at first, 2 slow at last.
    ease: i32,
    /// The numbers are the part of a picture that fills the screen, and what grows
    /// evenly on the way is the picture.
    lens: bool,
}

impl Glide {
    pub fn at(to: [f32; 4]) -> Self {
        Self {
            from: to,
            to,
            start: 0,
            length: 0,
            ease: 0,
            lens: false,
        }
    }

    pub fn lens(part: [f32; 4]) -> Self {
        Self {
            lens: true,
            ..Self::at(part)
        }
    }

    pub fn end(&self) -> u64 {
        self.start + self.length
    }

    pub fn value(&self, now: u64) -> [f32; 4] {
        let t = progress(now, self.start, self.length);
        let t = match self.ease {
            1 => t * t,
            2 => 1.0 - (1.0 - t) * (1.0 - t),
            _ => t,
        };
        let between = |from: f32, to: f32| from + (to - from) * t;
        if !self.lens || t >= 1.0 {
            return std::array::from_fn(|i| between(self.from[i], self.to[i]));
        }
        let mut out = [0.0; 4];
        for (axis, screen) in [WIDTH, HEIGHT].into_iter().enumerate() {
            let scale = |part: &[f32; 4]| screen / part[axis + 2].max(1.0);
            let (first, last) = (scale(&self.from), scale(&self.to));
            let now = between(first, last);
            out[axis] = between(self.from[axis] * first, self.to[axis] * last) / now;
            out[axis + 2] = screen / now;
        }
        out
    }

    pub fn go(&mut self, to: [f32; 4], now: u64, length: u64, ease: i32) {
        *self = Self {
            from: self.value(now),
            to,
            start: now,
            length,
            ease,
            lens: self.lens,
        };
    }

    pub fn finish(&mut self) {
        *self = Self {
            lens: self.lens,
            ..Self::at(self.to)
        };
    }
}

/// An image with its colours changed: the curves in their order, and how much of its
/// colour it keeps, from 0 to 1.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Picture {
    pub folder: String,
    pub name: String,
    pub curves: Vec<String>,
    pub chroma: f32,
    /// A colour that is not there.
    #[serde(default)]
    pub key: Option<[u8; 3]>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Character {
    pub who: i32,
    pub picture: Picture,
    /// Middle of the character.
    pub x: f32,
    /// 1 is the size of the image.
    pub scale: f32,
    /// 128 leaves it as it is.
    pub light: i32,
    /// Characters with a higher one stand in front.
    pub layer: i32,
    /// 255 is all there.
    #[serde(default = "opaque")]
    pub alpha: i32,
}

fn opaque() -> i32 {
    255
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Bitmap {
    pub picture: Picture,
    /// What moves, if the picture is an animation.
    pub playing: Option<Playing>,
    /// The number of the movie, if the picture is one.
    #[serde(default)]
    pub movie: Option<u64>,
    /// How far a film of the engine's own format is, if the picture is one.
    #[serde(default)]
    pub reel: Option<Reel>,
    pub layer: i32,
    pub shown: bool,
    /// One of the blend numbers; see [`crate::scene::blend`].
    pub blend: i32,
    pub alpha: i32,
    pub light: [i32; 3],
    pub at: [f32; 2],
    /// Size on the screen, if not that of the part.
    pub size: Option<[f32; 2]>,
    /// The part of the image, if not all.
    pub part: Option<[f32; 4]>,
    /// A point that stays while the rest grows around it, and how much.
    pub zoom: ([f32; 2], f32),
    /// A point that the rest turns around against the clock, and by how many degrees.
    pub turn: ([f32; 2], f32),
    /// Left for right, and top for bottom.
    pub mirror: [bool; 2],
}

/// Slots of a lower layer than this lie between the background and the characters.
pub const IN_FRONT: i32 = 5;

/// What a change goes from and to.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Scene {
    pub back: Option<Picture>,
    /// The part of a background or event picture that fills the screen.
    pub view: Glide,
    /// In the order of drawing.
    pub characters: Vec<Character>,
    pub bitmaps: BTreeMap<i32, Bitmap>,
}

pub const WHOLE: [f32; 4] = [0.0, 0.0, WIDTH, HEIGHT];

impl Default for Scene {
    fn default() -> Self {
        Self {
            back: None,
            view: Glide::lens(WHOLE),
            characters: Vec::new(),
            bitmaps: BTreeMap::new(),
        }
    }
}

/// How one scene becomes the next.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Way {
    Fade,
    /// Fades out to black, and then in.
    Black,
    /// The old picture shuts like that of an old television.
    Close,
    /// The old picture turns away.
    Roll,
    /// By a pattern that this crate makes, with an edge so soft: from the bottom to the
    /// top, down, to the right, to the left, to the middle, from the middle, and three
    /// sizes of diamonds.
    Wipe(u8, f32),
    /// Fades while the new or old picture grows or shrinks.
    Zoom(u8),
    /// Two copies of the old picture part to the sides, as when a page is turned.
    Page,
    /// The old picture falls apart into lines while it fades.
    Lines,
    /// The new picture comes in specks.
    Specks,
    /// Rings run over the old picture while it fades.
    Rings,
    /// The new one pushes the old one away, from above, below, the right or the left.
    Slide(u8),
    /// By the brightness of a pattern, dark parts first.
    Pattern {
        name: String,
        bright_first: bool,
        flip: [bool; 2],
        /// A curve that the pattern goes through first.
        #[serde(default)]
        curves: Option<String>,
        /// How much of the pattern's brightness the edge between both covers.
        soft: f32,
    },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Change {
    pub from: Scene,
    pub way: Way,
    pub start: u64,
    pub length: u64,
}

/// Kinds of shaking, by number.
pub const WAVE: i32 = 0;
pub const JUMP: i32 = 1;
pub const PULSE: i32 = 2;
pub const ANYWHERE: i32 = 3;
pub const TURN: i32 = 4;
pub const TURN_WAVE: i32 = 5;
pub const TURN_JUMP: i32 = 6;

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Shake {
    pub kind: i32,
    pub size: f32,
    pub start: u64,
    /// 0 goes on until it is stopped.
    pub length: u64,
    pub direction: i32,
    pub speed: i32,
}

/// Where a shake has the picture: moved, enlarged and turned around its middle.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Pose {
    pub offset: [f32; 2],
    pub scale: f32,
    /// Degrees against the clock.
    pub turn: f32,
}

impl Default for Pose {
    fn default() -> Self {
        Self {
            offset: [0.0; 2],
            scale: 1.0,
            turn: 0.0,
        }
    }
}

/// A distance towards one of eight directions, which count clockwise from below.
fn towards(direction: i32, distance: f32) -> [f32; 2] {
    let x = match direction {
        1..=3 => -distance,
        5..=7 => distance,
        _ => 0.0,
    };
    let y = match direction {
        3..=5 => -distance,
        2 | 6 => 0.0,
        _ => distance,
    };
    [x, y]
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Flash {
    pub color: [i32; 3],
    pub start: u64,
    pub rise: u64,
    pub fall: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Calendar {
    pub date: [i32; 3],
    pub start: u64,
    pub length: u64,
}

/// Brightness that changes nothing.
pub const EVEN: [f32; 4] = [128.0; 4];

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Stage {
    pub scene: Scene,
    pub change: Option<Change>,
    /// Brightness of the whole picture per colour; the fourth number is not used.
    pub light: Glide,
    pub flash: Option<Flash>,
    pub shake: Option<Shake>,
    pub weather: Option<Weather>,
    pub calendar: Option<Calendar>,
    /// 0 day, 1 evening, 2 night, 3 indoors.
    pub time: i32,
    /// Curves of characters that come with the background.
    pub tone: Option<String>,
    /// Curves that a script chose, for backgrounds and characters.
    pub tones: [Option<String>; 2],
    /// How much colour backgrounds and characters keep; 255 is all.
    pub chroma: [i32; 2],
}

impl Default for Stage {
    fn default() -> Self {
        Self {
            scene: Scene::default(),
            change: None,
            light: Glide::at(EVEN),
            flash: None,
            shake: None,
            weather: None,
            calendar: None,
            time: 0,
            tone: None,
            tones: [None, None],
            chroma: [255; 2],
        }
    }
}

/// A picture on a stage: backgrounds and event pictures, or characters.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Role {
    Back,
    Character,
}

impl Stage {
    /// A picture with the colours that its role has now.
    pub fn picture(&self, role: Role, folder: &str, name: String) -> Picture {
        let own = match role {
            Role::Back => None,
            Role::Character => self.tone.clone(),
        };
        let chosen = self.tones[role as usize].clone();
        Picture {
            folder: folder.to_owned(),
            name,
            curves: own.into_iter().chain(chosen).collect(),
            chroma: self.chroma[role as usize].clamp(0, 255) as f32 / 255.0,
            key: None,
        }
    }

    /// Changes the scene. Several changes of one tick become one, in the last one's way.
    pub fn change(
        &mut self,
        now: u64,
        way: Option<Way>,
        length: u64,
        edit: impl FnOnce(&mut Scene),
    ) {
        let from = match self.change.take() {
            Some(change) if change.start == now => change.from,
            _ => self.scene.clone(),
        };
        edit(&mut self.scene);
        if let Some(way) = way.filter(|_| length > 0) {
            self.change = Some(Change {
                from,
                way,
                start: now,
                length,
            });
        }
    }

    /// Lets one tick pass for what moves by itself, and forgets what is over.
    pub fn tick(&mut self, now: u64) {
        let over = |start: u64, length: u64| progress(now, start, length) >= 1.0;
        self.change
            .take_if(|change| over(change.start, change.length));
        self.flash
            .take_if(|flash| over(flash.start, flash.rise + flash.fall));
        self.shake
            .take_if(|shake| shake.length > 0 && over(shake.start, shake.length));
        self.calendar.take_if(|card| over(card.start, card.length));
        for bitmap in self.scene.bitmaps.values_mut() {
            if let Some(playing) = &mut bitmap.playing {
                playing.tick(TICKS_PER_SECOND as u32);
            }
        }
        if let Some(weather) = &mut self.weather {
            weather.tick();
        }
        self.weather.take_if(|weather| weather.over());
    }

    /// Brings everything that moves to its end.
    pub fn finish(&mut self) {
        self.light.finish();
        self.scene.view.finish();
        (self.change, self.flash, self.calendar) = (None, None, None);
        self.shake.take_if(|shake| shake.length > 0);
        self.weather.take_if(|weather| weather.ending());
    }

    /// Brightness of the whole picture, with a flash.
    pub fn light(&self, now: u64) -> [f32; 3] {
        let [red, green, blue, _] = self.light.value(now);
        let light = [red, green, blue];
        let Some(flash) = self.flash else {
            return light;
        };
        let up = progress(now, flash.start, flash.rise);
        let down = progress(now, flash.start + flash.rise, flash.fall);
        let much = if up < 1.0 { up } else { 1.0 - down };
        std::array::from_fn(|i| light[i] + (flash.color[i] as f32 - light[i]) * much)
    }

    /// What shaking does to the picture now.
    pub fn pose(&self, now: u64) -> Pose {
        self.shake
            .map_or_else(Pose::default, |shake| shake.pose(now))
    }
}

impl Shake {
    /// Where it has the picture now.
    pub fn pose(&self, now: u64) -> Pose {
        let mut pose = Pose::default();
        let shake = self;
        let time = now.saturating_sub(shake.start);
        let done = if shake.length == 0 {
            0.0
        } else {
            progress(now, shake.start, shake.length)
        };
        let size = shake.size;
        // A speed of 256 swings to and fro in eight ticks. Waves die away.
        let wave = (time as f32 * shake.speed as f32 / 2048.0 * TAU).sin() * (1.0 - done);
        match shake.kind {
            WAVE => pose.offset = towards(shake.direction, size * wave),
            JUMP => {
                let side = if (time / 4).is_multiple_of(2) {
                    -1.0
                } else {
                    1.0
                };
                pose.offset = towards(shake.direction, size * side);
            }
            PULSE => {
                // Up to twice the size and back.
                let size = size.abs().max(1.0);
                let at = (time * 2) as f32 % (size * 2.0);
                let near = 1.0 - (at / size - 1.0).abs();
                pose.scale = 1.0 + near * near;
            }
            ANYWHERE => {
                // The same each time, so that every host shows the same.
                let mixed = (time / 2 + 1).wrapping_mul(0x9e37_79b9_7f4a_7c15);
                pose.offset = towards((mixed >> 61) as i32, size);
            }
            TURN => {
                let turned = if shake.length == 0 {
                    pose.scale = shake.speed.clamp(1, 65_536) as f32 / 4096.0;
                    time as f32 * size / 100.0
                } else {
                    // Half turns, slower towards the end.
                    (1.0 - (1.0 - done) * (1.0 - done)) * size * 180.0
                };
                let back = shake.direction % 2 == 0;
                pose.turn = if back { -turned } else { turned } % 360.0;
            }
            TURN_WAVE => pose.turn = -size * wave,
            TURN_JUMP => {
                let quarter = (time / 2 % 4) as f32;
                pose.turn = -size * (quarter * FRAC_PI_2).cos().round();
            }
            _ => {}
        }
        pose
    }
}
