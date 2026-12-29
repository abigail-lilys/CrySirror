// SPDX-License-Identifier: MPL-2.0
//! What scripts of the older generation have on the screen. Backgrounds, characters and
//! slots are the ones of [`crate::stage`]; this adds how characters come and go one by one,
//! and what lies over everything.

use super::{
    HEIGHT, WIDTH,
    bends::{Drowning, Warp, Waves},
    chips::{Chips, Noise},
    stains::Stains,
};
use crate::{
    scene::{self, Asset, Backdrop, Blend, Filter, Frame, Layer, Paint, Sizes},
    stage::{
        Bitmap, Change, EVEN, Flash, Glide, Pose, Scene, Shake, TICKS_PER_SECOND, Way, progress,
    },
    weather::Weather,
};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Slots of these layers and higher ones stand in front of the characters, and of the
/// text.
const FRONT: i32 = 18;
const OVER_TEXT: i32 = 26;
pub const FRAME: Frame = Frame {
    screen: [WIDTH, HEIGHT],
    front: FRONT,
};
pub const WHOLE: [f32; 4] = [0.0, 0.0, WIDTH, HEIGHT];
/// The number of the animation that belongs to a background.
pub const SPRITE: i32 = -1;

/// A character on its way: numbers go from here to there, and at the end it may go.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Act {
    pub who: i32,
    pub start: u64,
    pub length: u64,
    /// Place, opacity and brightness.
    pub from: [f32; 3],
    pub to: [f32; 3],
    /// Fast at first.
    pub quick: bool,
    pub leaves: bool,
}

/// Which parts shaking moves.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Shaken {
    Picture,
    Text,
    Both,
}

/// Black or white that a pattern opens or closes.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Curtain {
    pub pattern: Way,
    pub white: bool,
    pub opens: bool,
    pub start: u64,
    pub length: u64,
}

/// Sunlight in the lens.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Flare {
    pub right: bool,
    pub back: bool,
    pub start: u64,
    pub length: u64,
}

/// Spots of light in a flare: image, size and tint. They lie on a line from the light into
/// the picture, large, small and middling ones mixed as in the original.
const SPOTS: [(usize, f32, [f32; 3]); 6] = [
    (0, 300.0, [0.9, 0.5, 0.9]),
    (1, 40.0, [0.2, 0.2, 0.6]),
    (1, 180.0, [0.3, 0.3, 0.6]),
    (1, 120.0, [0.6, 0.3, 0.3]),
    (0, 150.0, [0.5, 0.5, 0.3]),
    (2, 20.0, [0.2, 0.6, 0.2]),
];
/// The scene before a picture out of parts began: when that was, and what there was.
type Before = (u64, Scene, Option<Chips>);

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Stage {
    pub scene: Scene,
    pub change: Option<Change>,
    pub acts: Vec<Act>,
    pub slots: BTreeMap<i32, Bitmap>,
    /// Brightness of the picture per colour; 128 is as it is.
    pub light: Glide,
    /// How much of the background is left under text; the first number, 0 to 1.
    pub dim: Glide,
    pub flash: Option<Flash>,
    pub shake: Option<(Shake, Shaken)>,
    pub weather: Option<Weather>,
    pub curtain: Option<Curtain>,
    /// Strength of the noise; the first number, 0 to 256.
    pub grain: Glide,
    pub flare: Option<Flare>,
    /// What bends the background.
    #[serde(default)]
    pub waves: Option<Waves>,
    #[serde(default)]
    pub warp: Option<Warp>,
    #[serde(default)]
    pub drowning: Option<Drowning>,
    #[serde(default)]
    pub stains: Option<Stains>,
    /// A picture out of parts in the place of the background, and the one that a change
    /// comes from.
    #[serde(default)]
    pub chips: Option<Chips>,
    #[serde(default)]
    old_chips: Option<Chips>,
    #[serde(default)]
    before: Option<Box<Before>>,
    /// What is to be heard of it.
    #[serde(skip)]
    pub noises: Vec<Noise>,
}

impl Default for Stage {
    fn default() -> Self {
        Self {
            scene: Scene {
                view: Glide::lens(WHOLE),
                ..Scene::default()
            },
            change: None,
            acts: Vec::new(),
            slots: BTreeMap::new(),
            light: Glide::at(EVEN),
            dim: Glide::at([1.0; 4]),
            flash: None,
            shake: None,
            weather: None,
            curtain: None,
            grain: Glide::at([0.0; 4]),
            flare: None,
            waves: None,
            warp: None,
            drowning: None,
            stains: None,
            chips: None,
            old_chips: None,
            before: None,
            noises: Vec::new(),
        }
    }
}

pub fn picture(folder: &str, name: String) -> Asset {
    Asset::Picture {
        folder: folder.to_owned(),
        name,
        curves: Vec::new(),
        key: None,
    }
}

fn flare_image(number: usize) -> Asset {
    picture("grp", format!("e000{number}.bmp"))
}

impl Stage {
    /// Changes the scene. Several changes of one tick become one, in the last one's way.
    pub fn change(
        &mut self,
        now: u64,
        way: Option<Way>,
        length: u64,
        edit: impl FnOnce(&mut Scene),
    ) {
        let mut from = match (self.before.take(), self.change.take()) {
            (Some(before), _) if before.0 == now => {
                let (_, scene, chips) = *before;
                self.old_chips = chips;
                scene
            }
            (_, Some(change)) if change.start == now => change.from,
            _ => {
                self.old_chips = self.chips.clone();
                self.scene.clone()
            }
        };
        edit(&mut self.scene);
        if self.drowning.take().is_some() {
            // Nothing is left of it.
            from.back = None;
            from.bitmaps.clear();
            self.old_chips = None;
        }
        if let Some(way) = way.filter(|_| length > 0) {
            self.change = Some(Change {
                from,
                way,
                start: now,
                length,
            });
        }
    }

    /// Puts a picture out of parts, of which there are none yet, in the place of the
    /// background. Showing it is a change that may follow.
    pub fn begin_chips(&mut self, now: u64, chips: Chips) {
        if self.drowning.take().is_some() {
            self.scene.back = None;
            self.scene.bitmaps.clear();
            self.chips = None;
        }
        let old = match self.change.take() {
            Some(change) if change.start == now => (now, change.from, self.old_chips.take()),
            _ => (now, self.scene.clone(), self.chips.take()),
        };
        self.before = Some(Box::new(old));
        self.scene.back = None;
        self.scene.bitmaps.clear();
        self.slots.clear();
        self.chips = Some(chips);
    }

    /// Whether characters are on their way: one, or all below 0.
    pub fn acting(&self, who: i32) -> bool {
        self.acts
            .iter()
            .any(|act| who < 0 || act.who == who || act.who == ghost(who))
    }

    /// Brings characters on their way to where they are at a tick.
    fn act(&mut self, now: u64) {
        for act in &self.acts {
            let t = progress(now, act.start, act.length);
            let t = if act.quick {
                1.0 - (1.0 - t).powi(3)
            } else {
                t
            };
            let value = |index: usize| act.from[index] + (act.to[index] - act.from[index]) * t;
            let characters = &mut self.scene.characters;
            if let Some(one) = characters.iter_mut().find(|one| one.who == act.who) {
                (one.x, one.alpha, one.light) = (value(0), value(1) as i32, value(2) as i32);
            }
        }
        let over = |act: &Act| progress(now, act.start, act.length) >= 1.0;
        let gone = self.acts.iter().filter(|act| act.leaves && over(act));
        let gone: Vec<_> = gone.map(|act| act.who).collect();
        self.scene.characters.retain(|one| !gone.contains(&one.who));
        self.acts.retain(|act| !over(act));
    }

    /// Lets one tick pass for what moves by itself, and forgets what is over.
    pub fn tick(&mut self, now: u64) {
        let over = |start: u64, length: u64| progress(now, start, length) >= 1.0;
        self.act(now);
        self.change
            .take_if(|change| over(change.start, change.length));
        if self.change.is_none() {
            self.old_chips = None;
        }
        self.before.take_if(|before| before.0 != now);
        self.warp.take_if(|warp| warp.over(now));
        self.stains.take_if(|stains| stains.over(now));
        // Any number will do that is another one in each tick.
        let random = (now as u32).wrapping_mul(0x9e37_79b9) >> 16;
        let noises = self.chips.as_mut().map(|chips| chips.tick(random));
        self.noises.extend(noises.unwrap_or_default());
        self.flash
            .take_if(|flash| over(flash.start, flash.rise + flash.fall));
        self.shake
            .take_if(|(shake, _)| shake.length > 0 && over(shake.start, shake.length));
        // A closed curtain stays closed.
        self.curtain
            .take_if(|curtain| curtain.opens && over(curtain.start, curtain.length));
        self.flare.take_if(|flare| over(flare.start, flare.length));
        let animated = self
            .scene
            .bitmaps
            .values_mut()
            .chain(self.slots.values_mut());
        for slot in animated {
            if let Some(playing) = &mut slot.playing {
                playing.tick(TICKS_PER_SECOND as u32);
                playing.take_events();
            }
            if let Some(reel) = &mut slot.reel {
                reel.tick(TICKS_PER_SECOND as u32);
            }
        }
        if let Some(weather) = &mut self.weather {
            weather.tick();
        }
        self.weather.take_if(|weather| weather.over());
    }

    /// Brings everything that moves to its end.
    pub fn finish(&mut self) {
        for glide in [
            &mut self.light,
            &mut self.scene.view,
            &mut self.grain,
            &mut self.dim,
        ] {
            glide.finish();
        }
        self.act(u64::MAX);
        (self.change, self.flash, self.flare) = (None, None, None);
        (self.old_chips, self.stains) = (None, None);
        if let Some(waves) = &mut self.waves {
            waves.strength.finish();
        }
        self.warp.take_if(|warp| warp.times > 0);
        if let Some(drowning) = &mut self.drowning {
            drowning.start = 0;
        }
        if let Some(chips) = &mut self.chips {
            chips.finish();
        }
        for reel in self
            .slots
            .values_mut()
            .filter_map(|slot| slot.reel.as_mut())
        {
            reel.finish();
        }
        self.shake.take_if(|(shake, _)| shake.length > 0);
        self.weather.take_if(|weather| weather.ending());
        self.curtain.take_if(|curtain| curtain.opens);
        if let Some(curtain) = &mut self.curtain {
            curtain.start = 0;
        }
    }

    /// Where shaking has a part of the screen now.
    pub fn pose(&self, now: u64, text: bool) -> Pose {
        match &self.shake {
            Some((shake, Shaken::Both)) => shake.pose(now),
            Some((shake, Shaken::Picture)) if !text => shake.pose(now),
            Some((shake, Shaken::Text)) if text => shake.pose(now),
            _ => Pose::default(),
        }
    }

    /// The stage as a small picture in a list of saves, which movies cannot be in.
    pub fn still(&self) -> Self {
        let mut out = self.clone();
        out.dim = Glide::at([1.0; 4]);
        out.slots.retain(|_, slot| slot.movie.is_none());
        (out.shake, out.noises) = (None, Vec::new());
        out
    }

    /// The images that the stage needs.
    pub fn wanted(&self) -> Vec<Asset> {
        let mut out = Vec::new();
        scene::needs(&self.scene, self.change.as_ref(), &mut out);
        for slot in self.slots.values() {
            scene::slot_needs(slot, &mut out);
        }
        for chips in [&self.chips, &self.old_chips].into_iter().flatten() {
            chips.wanted(&mut out);
        }
        if let Some(stains) = &self.stains {
            stains.wanted(&mut out);
        }
        out.extend(
            self.curtain
                .iter()
                .filter_map(|curtain| pattern(&curtain.pattern)),
        );
        if self.grain.to[0] > 0.0 || self.grain.end() > 0 {
            out.push(Asset::Grain);
        }
        if self.flare.is_some() {
            out.extend((0..3).map(flare_image));
        }
        out
    }

    /// The picture, and what stands in front of text.
    pub fn layers(&self, now: u64, sizes: Sizes) -> [Vec<Layer>; 2] {
        // Text lies on a darker background; characters stay as they are.
        let dark = 1.0 - self.dim.value(now)[0];
        let shade = (dark > 0.0).then(|| Layer::fill(WHOLE, [0; 3], dark));
        let mut bends = Vec::new();
        // The original has one place for the numbers of these.
        match (&self.warp, &self.waves) {
            (Some(warp), _) => bends.push(warp.bend(now)),
            (_, Some(waves)) => bends.push(waves.bend(now)),
            _ => {}
        }
        let drowned = self.drowning.map(|drowning| drowning.look(now));
        let put = |scene: &Scene, chips: Option<&Chips>, drowned| {
            let mut bends = bends.clone();
            let mut over = chips.map(|chips| chips.layers(sizes)).unwrap_or_default();
            over.extend(self.stains.iter().flat_map(|one| one.layers(now, sizes)));
            if let Some((bend, dark)) = drowned {
                bends.push(bend);
                over.push(Layer::fill(WHOLE, [0; 3], dark));
            }
            let mut scene = scene.clone();
            let behind = self.slots.iter().filter(|(_, slot)| slot.layer < FRONT);
            let behind = behind.map(|(number, slot)| (*number, slot.clone()));
            scene.bitmaps.extend(behind);
            let backdrop = Backdrop {
                bends: &bends,
                layers: over,
                behind: shade.as_ref(),
            };
            let parts = scene::parts(FRAME, &scene, now, sizes, backdrop);
            Layer::new(WHOLE, Paint::Scene(parts))
        };
        let new = put(&self.scene, self.chips.as_ref(), drowned);
        let mut scenes = match &self.change {
            Some(change) => {
                let old = put(&change.from, self.old_chips.as_ref(), None);
                scene::change(FRAME, change, [old, new], now, sizes)
            }
            None => vec![new],
        };
        let light = Filter::light(self.brightness(now));
        let pose = self.pose(now, false);
        let middle = [WIDTH / 2.0, HEIGHT / 2.0];
        for scene in &mut scenes {
            (scene.filter.multiply, scene.filter.add) = (light.multiply, light.add);
            for (axis, middle) in middle.iter().enumerate() {
                let far = scene.rect[axis] - middle;
                scene.rect[axis] = middle + far * pose.scale + pose.offset[axis];
                scene.rect[axis + 2] *= pose.scale;
            }
            if scene.turn.1 == 0.0 {
                scene.turn = (middle, pose.turn);
            }
        }
        let mut out = vec![Layer::fill(WHOLE, [0; 3], 1.0)];
        scenes.retain(|scene| scene.opacity > 0.0);
        out.extend(scene::free_movies(FRAME, scenes));
        let slots = |from: i32, to: i32| {
            let mut slots: Vec<_> = self.slots.values().collect();
            slots.retain(|slot| (from..to).contains(&slot.layer));
            slots.sort_by_key(|slot| slot.layer);
            slots
                .into_iter()
                .flat_map(|slot| scene::bitmap(slot, sizes))
        };
        out.extend(slots(FRONT, OVER_TEXT));
        out.extend(
            self.weather
                .as_ref()
                .map(|weather| Layer::new(WHOLE, Paint::Flakes(weather.dots()))),
        );
        out.extend(self.sun(now, sizes));
        out.extend(self.noise(now, sizes));
        out.extend(self.drape(now, sizes));
        [out, slots(OVER_TEXT, i32::MAX).collect()]
    }

    fn brightness(&self, now: u64) -> [f32; 3] {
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

    fn drape(&self, now: u64, sizes: Sizes) -> Option<Layer> {
        let curtain = self.curtain.as_ref()?;
        let t = progress(now, curtain.start, curtain.length);
        let color = [if curtain.white { 255 } else { 0 }; 3];
        let mut layer = Layer::fill(WHOLE, color, 1.0);
        // What opens is a curtain that closes, backwards.
        let closed = if curtain.opens { 1.0 - t } else { t };
        let soft = match &curtain.pattern {
            Way::Pattern { soft, .. } | Way::Wipe(_, soft) => *soft,
            _ => 0.5,
        };
        let pattern = pattern(&curtain.pattern).filter(|pattern| sizes(pattern).is_some());
        match pattern {
            _ if closed >= 1.0 => {}
            Some(pattern) => {
                layer = Layer::new(WHOLE, Paint::Scene(vec![layer]));
                layer.filter.pattern = Some((pattern, closed, soft));
            }
            None => layer.opacity = closed,
        }
        (closed > 0.0).then_some(layer)
    }

    fn noise(&self, now: u64, sizes: Sizes) -> Option<Layer> {
        let strength = self.grain.value(now)[0];
        let [width, height] = sizes(&Asset::Grain).filter(|_| strength > 0.0)?;
        // Another part of it every other tick.
        let place = (now / 2).wrapping_mul(0x9e37_79b9_7f4a_7c15);
        let [w, h] = [width * 0.75, height * 0.75];
        let across = (place >> 56) as f32 / 256.0 * (width - w);
        let down = (place >> 48 & 0xff) as f32 / 256.0 * (height - h);
        let paint = Paint::Image {
            asset: Asset::Grain,
            part: [across, down, w, h],
        };
        let mut layer = Layer::new(WHOLE, paint);
        layer.opacity = (strength / 256.0).min(1.0);
        Some(layer)
    }

    fn sun(&self, now: u64, sizes: Sizes) -> Vec<Layer> {
        let Some(flare) = self.flare else {
            return Vec::new();
        };
        let t = progress(now, flare.start, flare.length);
        let t = if flare.back { 1.0 - t } else { t };
        // It flickers.
        if (now - flare.start) % 4 >= 2 {
            return Vec::new();
        }
        let turn = (135.0 * t - 22.5 + if flare.right { 90.0 } else { 0.0 }).to_radians();
        let middle = [if flare.right { WIDTH } else { 0.0 }, -100.0];
        let far = [turn.sin() * 4096.0, turn.cos() * 4096.0 / 3.0];
        let show = |(index, (image, size, tint)): (usize, &(usize, f32, [f32; 3]))| {
            let asset = flare_image(*image);
            let [width, height] = sizes(&asset)?;
            // The last one is close to the light.
            let near = if index < 5 { 4.0 + index as f32 } else { 12.0 };
            let at: [f32; 2] = std::array::from_fn(|i| middle[i] + far[i] / near - size / 2.0);
            let part = [0.0, 0.0, width, height];
            let rect = [at[0], at[1], *size, *size];
            let mut layer = Layer::new(rect, Paint::Image { asset, part });
            layer.blend = Blend::Add;
            layer.filter.multiply = *tint;
            Some(layer)
        };
        SPOTS.iter().enumerate().filter_map(show).collect()
    }
}

/// The number of a character's last pose while the next one comes in.
pub fn ghost(who: i32) -> i32 {
    -1000 - who
}

fn pattern(way: &Way) -> Option<Asset> {
    match way {
        Way::Pattern {
            name,
            bright_first,
            flip,
            curves,
            ..
        } => Some(Asset::Pattern {
            name: name.clone(),
            bright_first: *bright_first,
            flip: *flip,
            curves: curves.clone(),
        }),
        Way::Wipe(kind, _) => Some(Asset::Wipe(*kind)),
        _ => None,
    }
}
