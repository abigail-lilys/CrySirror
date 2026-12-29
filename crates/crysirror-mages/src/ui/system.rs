// SPDX-License-Identifier: MPL-2.0
//! The menu over the story.

use super::{Buttons, Fade, draw_highlight};
use crate::{
    draw::{Canvas, Sprite, sprite},
    engine::Engine,
    geometry::{rect, vec2},
    mo6tw::sheet,
    vars::*,
};

const BACK: Sprite = sprite(sheet::DATA, 1765.0, 1.0, 282.0, 380.0);
const ENTRY: Sprite = sprite(sheet::DATA, 584.0, 0.0, 254.0, 30.0);
const ENTRIES: usize = 7;

pub struct SystemMenu {
    pub fade: Fade,
    /// An entry was chosen that the script has not heard of yet.
    pub chosen: bool,
    entries: Buttons,
}

impl Default for SystemMenu {
    fn default() -> Self {
        let areas = (0..ENTRIES).map(|row| rect(1001.0, 126.0 + 54.0 * row as f32, 254.0, 30.0));
        Self {
            fade: Fade::default(),
            chosen: false,
            entries: Buttons::list(areas),
        }
    }
}

impl SystemMenu {
    pub fn update(&mut self, engine: &mut Engine, focused: bool) {
        self.fade.follow(engine.vars[SW_SYSMENUALPHA] >= 256);
        if !focused || !self.fade.shown() {
            return;
        }
        if let Some(entry) = self.entries.update(&engine.input, vec2(0.0, 0.0)) {
            engine.vars[SW_SYSMENUCNO] = entry as i32;
            self.chosen = true;
        }
    }

    pub fn draw(&self, canvas: &mut Canvas) {
        let tint = self.fade.tint();
        canvas.sprite(BACK, vec2(993.0, 114.0), tint);
        if let Some(area) = self.entries.focused().filter(|_| self.fade.open()) {
            draw_highlight(canvas, area.position(), area.w, tint[3]);
        }
        for (row, area) in self.entries.areas.iter().enumerate() {
            let entry = ENTRY.step(0.0, 32.0 * row as f32);
            canvas.sprite(entry, area.position(), tint);
        }
    }
}
