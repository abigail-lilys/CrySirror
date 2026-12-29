// SPDX-License-Identifier: MPL-2.0
//! Pictures that scripts put together from parts, with small people who walk on them.
//! They come from the time of 640 pixels a line, and still take only that much of the
//! screen, with black bars above and below.

use super::{HEIGHT, WIDTH};
use crate::{
    animation::Playing,
    scene::{self, Asset, Layer, Sizes},
    stage::{Bitmap, TICKS_PER_SECOND},
};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// The part of the screen that shows them.
const VIEW: [f32; 4] = [0.0, 32.0, 640.0, 352.0];
/// There is no room for more.
const TILES: usize = 50;
const PEOPLE: usize = 8;
/// Parts with this layer or a higher one stand in front of people.
const FRONT: i32 = 4;
/// Sounds of one event.
const SOUNDS: usize = 4;

/// Two numbers on their way.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
struct Way {
    from: [f32; 2],
    to: [f32; 2],
    time: u64,
    length: u64,
    /// 0 even, 1 slow at first, 2 slow at last.
    ease: i32,
}

impl Way {
    /// Lets a tick pass. Gives the numbers, and whether that was all.
    fn tick(&mut self) -> ([f32; 2], bool) {
        self.time += 1;
        if self.time >= self.length {
            return (self.to, true);
        }
        let t = self.time as f32 / self.length as f32;
        let t = match self.ease {
            1 => t * t,
            2 => 1.0 - (1.0 - t) * (1.0 - t),
            _ => t,
        };
        let between = |axis: usize| self.from[axis] + (self.to[axis] - self.from[axis]) * t;
        ([between(0), between(1)], false)
    }
}

/// A place that goes somewhere, or on and on.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Mover {
    pub at: [f32; 2],
    going: Option<Way>,
    /// Pixels in a tick.
    pub speed: [f32; 2],
    speeding: Option<Way>,
}

impl Mover {
    fn new(at: [f32; 2]) -> Self {
        Self {
            at,
            ..Self::default()
        }
    }

    pub fn go(&mut self, to: [f32; 2], length: u64, ease: i32) {
        self.going = (length > 0).then_some(Way {
            from: self.at,
            to,
            time: 0,
            length,
            ease,
        });
        if length == 0 {
            (self.at, self.speed, self.speeding) = (to, [0.0; 2], None);
        }
    }

    /// Gets to a speed within so many ticks, and keeps it.
    pub fn speed_up(&mut self, to: [f32; 2], length: u64) {
        self.speeding = (length > 0).then_some(Way {
            from: self.speed,
            to,
            time: 0,
            length,
            ease: 0,
        });
        if length == 0 {
            self.speed = to;
            if to == [0.0; 2] {
                self.going = None;
            }
        }
    }

    pub fn moving(&self) -> bool {
        self.going.is_some() || self.speeding.is_some() || self.speed != [0.0; 2]
    }

    pub fn changing_speed(&self) -> bool {
        self.speeding.is_some()
    }

    fn tick(&mut self) {
        if let Some(way) = &mut self.going {
            let (at, over) = way.tick();
            self.at = at;
            self.going.take_if(|_| over);
        }
        if let Some(way) = &mut self.speeding {
            let (speed, over) = way.tick();
            self.speed = speed;
            self.speeding.take_if(|_| over);
        }
        for (at, speed) in self.at.iter_mut().zip(self.speed) {
            *at += speed;
        }
    }

    fn finish(&mut self) {
        if let Some(way) = self.going.take() {
            self.at = way.to;
        }
        if let Some(way) = self.speeding.take() {
            self.speed = way.to;
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Tile {
    pub slot: Bitmap,
    /// Its place in the whole picture is that of the slot.
    pub size: [f32; 2],
    /// How far it is to the next copy, and how many there are.
    pub step: f32,
    pub times: i32,
    /// Hundredths of the way that it goes with the view.
    pub depth: f32,
    pub layer: i32,
}

/// Sounds for an event in an animation.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Sounds {
    /// Nothing plays the number of the event itself, and an empty list nothing at all.
    pub sounds: Vec<i32>,
    pub volumes: [i32; SOUNDS],
}

impl Default for Sounds {
    fn default() -> Self {
        Self {
            sounds: vec![0],
            volumes: [255; SOUNDS],
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Person {
    pub number: i32,
    pub slot: Bitmap,
    pub way: Mover,
    pub mirrored: bool,
    pub layer: i32,
    pub events: BTreeMap<u16, Sounds>,
    /// By chance, or in turn.
    pub any: bool,
    turn: usize,
}

impl Person {
    pub fn new(number: i32, slot: Bitmap, at: [f32; 2], layer: i32) -> Self {
        Self {
            number,
            slot,
            way: Mover::new(at),
            mirrored: false,
            layer,
            events: BTreeMap::new(),
            any: false,
            turn: 0,
        }
    }

    pub fn playing(&mut self) -> Option<&mut Playing> {
        self.slot.playing.as_mut()
    }
}

/// A sound of someone: its number, volume, and how far to the right it is, -1 to 1.
pub type Noise = (i32, i32, f32);

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Chips {
    pub number: i32,
    pub view: Mover,
    pub tiles: Vec<Tile>,
    pub people: Vec<Person>,
    /// Nothing moves and nothing shows.
    pub held: bool,
}

/// Whether there was room.
type Fits = bool;

impl Chips {
    pub fn new(number: i32, view: [f32; 2]) -> Self {
        Self {
            number,
            view: Mover::new(view),
            tiles: Vec::new(),
            people: Vec::new(),
            held: false,
        }
    }

    pub fn put(&mut self, tile: Tile) -> Fits {
        let fits = self.tiles.len() < TILES;
        if fits {
            self.tiles.push(tile);
        }
        fits
    }

    pub fn come(&mut self, person: Person) -> Fits {
        self.people.retain(|one| one.number != person.number);
        let fits = self.people.len() < PEOPLE;
        if fits {
            self.people.push(person);
        }
        fits
    }

    pub fn person(&mut self, number: i32) -> Option<&mut Person> {
        self.people.iter_mut().find(|one| one.number == number)
    }

    /// Lets a tick pass, and gives what is to be heard. `random` is a number for this
    /// tick.
    pub fn tick(&mut self, random: u32) -> Vec<Noise> {
        let mut out = Vec::new();
        if self.held {
            return out;
        }
        self.view.tick();
        for tile in &mut self.tiles {
            if let Some(playing) = &mut tile.slot.playing {
                playing.tick(TICKS_PER_SECOND as u32);
                playing.take_events();
            }
        }
        for one in &mut self.people {
            one.way.tick();
            let Some(playing) = &mut one.slot.playing else {
                continue;
            };
            playing.tick(TICKS_PER_SECOND as u32);
            for event in playing.take_events() {
                let usual = Sounds::default();
                let sounds = one.events.get(&event).unwrap_or(&usual);
                if sounds.sounds.is_empty() {
                    continue;
                }
                one.turn = match one.any {
                    true => random as usize,
                    false => one.turn + 1,
                } % sounds.sounds.len();
                let sound = match sounds.sounds[one.turn] {
                    0 => i32::from(event),
                    sound => sound,
                };
                let across = one.way.at[0] - self.view.at[0] - VIEW[2] / 2.0;
                let side = (across / (VIEW[2] / 2.0)).clamp(-1.0, 1.0);
                out.push((sound, sounds.volumes[one.turn], side));
            }
        }
        out
    }

    /// Brings all that moves and ends to its end.
    pub fn finish(&mut self) {
        self.view.finish();
        for one in &mut self.people {
            one.way.finish();
            if let Some(playing) = &mut one.slot.playing {
                playing.finish();
            }
        }
    }

    pub fn wanted(&self, out: &mut Vec<Asset>) {
        let slots = self.tiles.iter().map(|tile| &tile.slot);
        for slot in slots.chain(self.people.iter().map(|one| &one.slot)) {
            scene::slot_needs(slot, out);
        }
    }

    pub fn layers(&self, sizes: Sizes) -> Vec<Layer> {
        let mut out = Vec::new();
        if !self.held {
            let mut tiles: Vec<_> = self.tiles.iter().collect();
            tiles.sort_by_key(|tile| tile.layer);
            let front = tiles.partition_point(|tile| tile.layer < FRONT);
            let mut people: Vec<_> = self.people.iter().collect();
            people.sort_by_key(|one| one.layer);
            let (behind, front) = tiles.split_at(front);
            out.extend(behind.iter().flat_map(|tile| self.tile(tile, sizes)));
            out.extend(people.iter().flat_map(|one| self.someone(one, sizes)));
            out.extend(front.iter().flat_map(|tile| self.tile(tile, sizes)));
        }
        // What sticks out of the view is covered.
        let [x, y, w, h] = VIEW;
        let around = [
            [0.0, 0.0, WIDTH, y],
            [0.0, y + h, WIDTH, HEIGHT - y - h],
            [x + w, y, WIDTH - x - w, h],
        ];
        out.extend(around.map(|rect| Layer::fill(rect, [0; 3], 1.0)));
        out
    }

    fn tile(&self, tile: &Tile, sizes: Sizes) -> Vec<Layer> {
        let [x, y] = tile.slot.at;
        let left = x - (self.view.at[0] * tile.depth / 100.0).trunc();
        let top = y - self.view.at[1].trunc() + VIEW[1];
        let copy = |index: i32| {
            let at = left + index as f32 * tile.step;
            let shows = at + tile.size[0] > 0.0 && at < VIEW[0] + VIEW[2];
            shows.then(|| {
                let mut slot = tile.slot.clone();
                slot.at = [at, top];
                scene::bitmap(&slot, sizes)
            })
        };
        // More than a screen full of them never shows.
        (0..tile.times.min(4096))
            .filter_map(copy)
            .take(VIEW[2] as usize)
            .flatten()
            .collect()
    }

    fn someone(&self, one: &Person, sizes: Sizes) -> Vec<Layer> {
        let mut slot = one.slot.clone();
        let place = |axis: usize| (one.way.at[axis] - self.view.at[axis]).trunc();
        slot.at = [place(0), place(1) + VIEW[1]];
        let mut layers = scene::bitmap(&slot, sizes);
        if one.mirrored {
            for layer in &mut layers {
                layer.rect[0] = 2.0 * slot.at[0] - layer.rect[0] - layer.rect[2];
                layer.mirror[0] ^= true;
            }
        }
        layers
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn places_change_with_time() {
        let mut way = Mover::new([10.0, 0.0]);
        way.go([30.0, 8.0], 4, 1);
        way.tick();
        assert_eq!(way.at, [11.25, 0.5]);
        (0..3).for_each(|_| way.tick());
        assert_eq!((way.at, way.moving()), ([30.0, 8.0], false));
        way.speed_up([2.0, 0.0], 2);
        way.tick();
        assert_eq!((way.at[0], way.changing_speed()), (31.0, true));
        way.tick();
        assert!(way.moving() && !way.changing_speed());
        way.tick();
        assert_eq!(way.at[0], 35.0);
        way.speed_up([0.0; 2], 0);
        assert!(!way.moving());
    }
}
