// SPDX-License-Identifier: MPL-2.0
//! What the actors say about the game.

use super::{Buttons, Fade};
use crate::{
    draw::{Canvas, SCREEN, Sprite, Texture, sprite},
    engine::Engine,
    geometry::{rect, vec2},
    mo6tw::sheet,
    scene::background::Surface,
    vars::*,
};

const BACK: Sprite = sprite(sheet::VOICES_BACK, 0.0, 0.0, 1280.0, 720.0);
/// Locked and chosen; what is open is to the right, what is not chosen below.
const ENTRY: Sprite = sprite(sheet::VOICES, 1.0, 1.0, 774.0, 50.0);
const OPEN: f32 = 776.0;
const PLAIN: f32 = 448.0;
const COUNT: usize = 8;
/// The background buffer with the picture of the actor's character.
const CHARACTER: usize = 4;
/// Nobody speaks.
const NONE: i32 = 255;

pub struct Voices {
    pub fade: Fade,
    buttons: Buttons,
    open: [bool; COUNT],
}

impl Default for Voices {
    fn default() -> Self {
        let areas = (0..COUNT).map(|row| rect(256.0, 112.0 + 60.0 * row as f32, 774.0, 50.0));
        Self {
            fade: Fade::default(),
            buttons: Buttons::list(areas),
            open: [false; COUNT],
        }
    }
}

impl Voices {
    pub fn update(&mut self, engine: &mut Engine, focused: bool) {
        if self.fade.follow(engine.vars[SW_ACTORVOICE_ALPHA] >= 256) {
            self.open =
                std::array::from_fn(|index| engine.vars.flag(SF_ACTORSVOICE_UNLOCK1 + index));
            engine.vars[SW_ACTORVOICE_CUR] = NONE;
        }
        if !focused || !self.fade.shown() || engine.vars[SW_ACTORVOICE_CUR] != NONE {
            return;
        }
        let chosen = self.buttons.update(&engine.input, vec2(0.0, 0.0));
        if let Some(chosen) = chosen.filter(|chosen| self.open[*chosen]) {
            engine.vars[SW_ACTORVOICE_CUR] = chosen as i32;
        }
    }

    pub fn draw(&self, engine: &Engine, canvas: &mut Canvas) {
        let tint = self.fade.tint();
        if tint[3] == 0.0 {
            return;
        }
        canvas.sprite(BACK, vec2(0.0, 0.0), tint);
        for (row, area) in self.buttons.areas.iter().enumerate() {
            let x = if self.open[row] { OPEN } else { 0.0 };
            let entry = ENTRY.step(x, 56.0 * row as f32);
            canvas.sprite(entry.step(0.0, PLAIN), area.position(), tint);
            if self.buttons.focus == Some(row) {
                canvas.sprite(entry, area.position(), tint);
            }
        }
        if engine.vars[SW_ACTORVOICE_CUR] == NONE {
            return;
        }
        if let Surface::File(id, size) = engine.scene.backgrounds[CHARACTER] {
            let source = rect(0.0, 0.0, size.x, size.y);
            canvas.picture(Texture::Background(id), source, SCREEN, tint);
        }
    }
}
