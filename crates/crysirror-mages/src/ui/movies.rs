// SPDX-License-Identifier: MPL-2.0
//! The movies the player has seen.

use super::{Buttons, Corners, Fade};
use crate::{
    animation::Animation,
    draw::{Canvas, Sprite, sprite},
    engine::Engine,
    geometry::{rect, vec2},
    mo6tw::sheet,
    vars::*,
};

const fn on_sheet(x: f32, y: f32) -> Sprite {
    sprite(sheet::MOVIES, x, y, 230.0, 190.0)
}

const BACK: Sprite = sprite(sheet::MOVIES, 0.0, 0.0, 1280.0, 720.0);
/// The two openings are always there; their pictures are in halves side by side.
const OPENINGS: [f32; 2] = [465.0, 1.0];
/// The others from the third on: seen and not yet seen.
const PICTURES: [[Sprite; 2]; 10] = [
    [on_sheet(1281.0, 1.0), on_sheet(1.0, 721.0)],
    [on_sheet(1512.0, 1.0), on_sheet(232.0, 721.0)],
    [on_sheet(1743.0, 1.0), on_sheet(463.0, 721.0)],
    [on_sheet(1281.0, 192.0), on_sheet(694.0, 721.0)],
    [on_sheet(1512.0, 192.0), on_sheet(925.0, 721.0)],
    [on_sheet(1743.0, 192.0), on_sheet(1513.0, 577.0)],
    [on_sheet(1512.0, 383.0), on_sheet(1281.0, 769.0)],
    [on_sheet(1281.0, 383.0), on_sheet(1744.0, 577.0)],
    [on_sheet(1743.0, 383.0), on_sheet(1512.0, 769.0)],
    [on_sheet(1281.0, 574.0), on_sheet(1743.0, 769.0)],
];
const CORNERS: Corners = Corners::new(sheet::MOVIES, 1161.0, 721.0);
const COUNT: usize = 12;
const COLUMNS: usize = 4;
/// Nothing is chosen.
const NONE: i32 = 255;

pub struct MovieMenu {
    pub fade: Fade,
    buttons: Buttons,
    seen: [bool; COUNT],
    twitch: Animation,
}

impl Default for MovieMenu {
    fn default() -> Self {
        let areas = (0..COUNT).map(|index| {
            let (row, column) = (index / COLUMNS, index % COLUMNS);
            let (x, y) = (151.0 + 250.0 * column as f32, 80.0 + 206.0 * row as f32);
            rect(x, y, 230.0, 190.0)
        });
        Self {
            fade: Fade::default(),
            buttons: Buttons::new(COLUMNS, areas),
            seen: [false; COUNT],
            twitch: Animation::endless(0.5),
        }
    }
}

impl MovieMenu {
    pub fn update(&mut self, engine: &mut Engine, focused: bool) {
        self.twitch.update();
        if self.fade.follow(engine.vars[SW_MOVIEMODE_ALPHA] >= 256) {
            self.seen = std::array::from_fn(|index| {
                index < OPENINGS.len() || engine.vars.flag(SF_MOVIE_UNLOCK1 + index)
            });
            engine.vars[SW_MOVIEMODE_CUR] = NONE;
        }
        if !focused || !self.fade.shown() {
            return;
        }
        let chosen = self.buttons.update(&engine.input, vec2(0.0, 0.0));
        if let Some(chosen) = chosen.filter(|chosen| self.seen[*chosen]) {
            engine.vars[SW_MOVIEMODE_CUR] = chosen as i32;
        }
    }

    pub fn draw(&self, canvas: &mut Canvas) {
        let tint = self.fade.tint();
        if tint[3] == 0.0 {
            return;
        }
        canvas.sprite(BACK, vec2(0.0, 0.0), tint);
        for (index, area) in self.buttons.areas.iter().enumerate() {
            let at = area.position();
            if let Some(x) = OPENINGS.get(index) {
                for half in [0.0, 1.0] {
                    let part = sprite(sheet::MOVIES, x + 232.0 * half, 913.0, 230.0, 95.0);
                    canvas.sprite(part, at + vec2(0.0, 95.0 * half), tint);
                }
            } else {
                let [seen, unseen] = PICTURES[index - OPENINGS.len()];
                canvas.sprite(if self.seen[index] { seen } else { unseen }, at, tint);
            }
        }
        if let Some(area) = self.buttons.focused() {
            CORNERS.draw(canvas, area, self.twitch.progress, tint);
        }
    }
}
