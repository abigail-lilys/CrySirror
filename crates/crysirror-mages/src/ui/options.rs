// SPDX-License-Identifier: MPL-2.0
//! The options on two pages. What the pictures say is not in the scripts, so the order
//! of the values follows the pictures' order in other games of the engine.

use super::{Fade, Slider};
use crate::{
    config::{Config, QuickSave},
    draw::{Canvas, Sprite, sprite, white},
    engine::Engine,
    geometry::{Rect, Vec2, rect, vec2},
    input::{Control, Input, pad},
    mo6tw::sheet,
    vars::*,
};

const fn on_sheet(x: f32, y: f32, w: f32, h: f32) -> Sprite {
    sprite(sheet::OPTIONS, x, y, w, h)
}

const BACK: Sprite = on_sheet(0.0, 0.0, 1280.0, 720.0);
const TRACK: Sprite = on_sheet(1.0, 921.0, 480.0, 8.0);
const FILLED: Sprite = on_sheet(1.0, 931.0, 480.0, 8.0);
const THUMB: Sprite = on_sheet(963.0, 807.0, 42.0, 42.0);
const BOX: Sprite = on_sheet(965.0, 855.0, 30.0, 30.0);
const TICK: Sprite = on_sheet(995.0, 855.0, 30.0, 30.0);
const HEADING: Sprite = on_sheet(1301.0, 1.0, 400.0, 32.0);
/// Between two headings, and to the ones that are chosen.
const HEADINGS: [f32; 2] = [34.0, 442.0];
const LABEL: Sprite = on_sheet(1735.0, 1.0, 200.0, 32.0);
const VOICE_OFF: Sprite = on_sheet(4.0, 753.0, 88.0, 48.0);
const VOICE_ON: Sprite = on_sheet(486.0, 753.0, 88.0, 48.0);
const VOICE_CHOSEN: Sprite = on_sheet(968.0, 753.0, 88.0, 48.0);
const VOICE_STEP: Vec2 = vec2(96.0, 56.0);
const VOICES: usize = 13;
const VOICES_PER_ROW: usize = 5;

const SLIDERS: usize = 4;
const SLIDER: Vec2 = vec2(94.0, 88.0);
const SLIDER_STEP: f32 = 96.0;
const PAGES: usize = 2;

/// A row of boxes of which one is ticked.
struct Picks {
    heading: f32,
    at: Vec2,
    /// Where each box is, from `at` on.
    steps: &'static [f32],
    labels: &'static [usize],
}

const ON_OFF: [usize; 2] = [7, 8];
/// The second page. The row between the last two sets the size of a TV picture.
const PICKS: [Picks; 7] = [
    Picks {
        heading: 5.0,
        at: vec2(90.0, 65.0),
        steps: &[0.0, 88.0, 176.0, 264.0],
        labels: &[0, 1, 2, 3],
    },
    Picks {
        heading: 6.0,
        at: vec2(122.0, 145.0),
        steps: &[0.0, 88.0, 176.0],
        labels: &[4, 5, 6],
    },
    Picks {
        heading: 7.0,
        at: vec2(154.0, 225.0),
        steps: &[0.0, 88.0],
        labels: &ON_OFF,
    },
    Picks {
        heading: 8.0,
        at: vec2(186.0, 305.0),
        steps: &[0.0, 88.0],
        labels: &ON_OFF,
    },
    Picks {
        heading: 9.0,
        at: vec2(90.0, 385.0),
        steps: &[0.0, 133.0],
        labels: &[9, 10],
    },
    Picks {
        heading: 10.0,
        at: vec2(122.0, 465.0),
        steps: &[0.0, 134.0, 268.0, 475.0],
        labels: &[11, 12, 13, 8],
    },
    Picks {
        heading: 12.0,
        at: vec2(186.0, 625.0),
        steps: &[0.0, 88.0],
        labels: &ON_OFF,
    },
];
const TV_SIZE: f32 = 11.0;
const TV_SLIDER: Vec2 = vec2(158.0, 551.0);

const QUICK_SAVES: [QuickSave; 4] = [
    QuickSave::Triggers,
    QuickSave::Scenes,
    QuickSave::Both,
    QuickSave::Never,
];

#[derive(Default)]
pub struct Options {
    pub fade: Fade,
    page: usize,
    row: usize,
    column: usize,
    sliders: [Slider; SLIDERS],
}

fn volume(config: &mut Config, slider: usize) -> &mut f32 {
    match slider {
        0 => &mut config.voice,
        1 => &mut config.music,
        2 => &mut config.sound,
        _ => &mut config.movie,
    }
}

fn track(slider: usize) -> Rect {
    TRACK
        .bounds
        .at(SLIDER + vec2(0.0, SLIDER_STEP * slider as f32))
}

fn voice_area(voice: usize) -> Rect {
    let [column, row] = [voice % VOICES_PER_ROW, voice / VOICES_PER_ROW];
    let by = vec2(VOICE_STEP.x * column as f32, VOICE_STEP.y * row as f32);
    VOICE_OFF.bounds.at(vec2(80.0, 465.0) + by)
}

impl Picks {
    fn area(&self, column: usize) -> Rect {
        BOX.bounds.at(self.at + vec2(self.steps[column], 0.0))
    }
}

fn picked(config: &Config, row: usize) -> usize {
    match row {
        0 => config.text_speed,
        1 => config.auto_speed,
        2 => usize::from(!config.sync_voice),
        3 => usize::from(!config.skip_voice),
        4 => usize::from(!config.skip_read),
        5 => QUICK_SAVES
            .iter()
            .position(|kind| *kind == config.quick_save)
            .unwrap_or(0),
        _ => usize::from(!config.announce_tips),
    }
}

fn pick(config: &mut Config, row: usize, column: usize) {
    match row {
        0 => config.text_speed = column,
        1 => config.auto_speed = column,
        2 => config.sync_voice = column == 0,
        3 => config.skip_voice = column == 0,
        4 => config.skip_read = column == 0,
        5 => config.quick_save = QUICK_SAVES[column],
        _ => config.announce_tips = column == 0,
    }
}

impl Options {
    pub fn update(&mut self, engine: &mut Engine, focused: bool) {
        let was_open = self.fade.open();
        if self.fade.follow(engine.vars[SW_OPTIONALPHA] >= 256) {
            (self.page, self.row, self.column) = (0, 0, 0);
        } else if was_open && !self.fade.open() {
            engine.write_config();
        }
        if !focused || !self.fade.shown() {
            return;
        }
        let input = &engine.input;
        if input.any(pad::B) || input.control(Control::Hide) {
            engine.vars.set_flag(SF_SUBMENUEXIT, true);
        }
        let turn = i32::from(input.pressed & (pad::R1 | pad::X) != 0)
            - i32::from(input.pressed & pad::L1 != 0)
            + input.wheel;
        if turn != 0 {
            self.page = (self.page as i32 + turn).rem_euclid(PAGES as i32) as usize;
            (self.row, self.column) = (0, 0);
        }
        if self.page == 0 {
            self.update_sounds(input, &mut engine.config);
        } else {
            self.update_picks(input, &mut engine.config);
        }
    }

    /// Rows are the volumes and then the voices.
    fn update_sounds(&mut self, input: &Input, config: &mut Config) {
        let rows = SLIDERS + VOICES.div_ceil(VOICES_PER_ROW);
        let [up, down, left, right] = [pad::UP, pad::DOWN, pad::LEFT, pad::RIGHT];
        if input.repeated & up != 0 {
            self.row = (self.row + rows - 1) % rows;
        } else if input.repeated & down != 0 {
            self.row = (self.row + 1) % rows;
        }
        for (index, slider) in self.sliders.iter_mut().enumerate() {
            let line = track(index);
            let area = rect(line.x, line.y - 17.0, line.w, line.h + 34.0);
            if let Some(part) = slider.drag(input, area, 0.0) {
                *volume(config, index) = part;
                self.row = index;
            }
        }
        if self.row < SLIDERS {
            let step = f32::from(u8::from(input.down & right != 0))
                - f32::from(u8::from(input.down & left != 0));
            let volume = volume(config, self.row);
            *volume = (*volume + step * 0.01).clamp(0.0, 1.0);
            self.column = 0;
        } else {
            let first = (self.row - SLIDERS) * VOICES_PER_ROW;
            let columns = VOICES_PER_ROW.min(VOICES - first);
            if input.repeated & right != 0 {
                self.column += 1;
            } else if input.repeated & left != 0 {
                self.column += columns - 1;
            }
            self.column %= columns;
        }
        let hovered = (0..VOICES).find(|voice| voice_area(*voice).contains(input.pointer));
        if let Some(voice) = hovered.filter(|_| input.pointer_moved || input.clicked()) {
            (self.row, self.column) = (SLIDERS + voice / VOICES_PER_ROW, voice % VOICES_PER_ROW);
        }
        let chosen = if input.clicked() {
            hovered
        } else {
            self.voice().filter(|_| input.pressed & pad::A != 0)
        };
        if let Some(voice) = chosen {
            config.muted[voice] ^= true;
        }
    }

    fn voice(&self) -> Option<usize> {
        let row = self.row.checked_sub(SLIDERS)?;
        Some(row * VOICES_PER_ROW + self.column)
    }

    fn update_picks(&mut self, input: &Input, config: &mut Config) {
        if input.repeated & pad::UP != 0 {
            self.row = (self.row + PICKS.len() - 1) % PICKS.len();
        } else if input.repeated & pad::DOWN != 0 {
            self.row = (self.row + 1) % PICKS.len();
        }
        let columns = PICKS[self.row].steps.len();
        if input.repeated & pad::RIGHT != 0 {
            self.column += 1;
        } else if input.repeated & pad::LEFT != 0 {
            self.column += columns - 1;
        }
        self.column = if input.repeated & (pad::LEFT | pad::RIGHT) != 0 {
            self.column % columns
        } else {
            self.column.min(columns - 1)
        };
        let mut hovered = None;
        for (row, picks) in PICKS.iter().enumerate() {
            for column in 0..picks.steps.len() {
                let area = picks.area(column);
                // The label belongs to the box.
                let area = rect(area.x, area.y, 84.0, area.h);
                if area.contains(input.pointer) {
                    hovered = Some((row, column));
                }
            }
        }
        if let Some(place) = hovered.filter(|_| input.pointer_moved || input.clicked()) {
            (self.row, self.column) = place;
        }
        let chosen = if input.clicked() {
            hovered
        } else {
            (input.pressed & pad::A != 0).then_some((self.row, self.column))
        };
        if let Some((row, column)) = chosen {
            pick(config, row, column);
        }
    }

    pub fn draw(&self, engine: &Engine, canvas: &mut Canvas) {
        let (tint, opacity) = (self.fade.tint(), self.fade.opacity());
        if opacity == 0.0 {
            return;
        }
        canvas.sprite(BACK, vec2(0.0, 0.0), tint);
        let heading = |canvas: &mut Canvas, row: f32, at: Vec2, chosen: bool| {
            let [step, lit] = HEADINGS;
            let sprite = HEADING.step(0.0, step * row + if chosen { lit } else { 0.0 });
            canvas.sprite(sprite, at, tint);
        };
        let slider = |canvas: &mut Canvas, at: Vec2, value: f32| {
            canvas.sprite(TRACK, at, tint);
            let mut filled = FILLED;
            filled.bounds.w *= value;
            canvas.sprite(filled, at, tint);
            let center = at + vec2(TRACK.bounds.w * value + 6.0, TRACK.bounds.h / 2.0 + 14.0);
            canvas.sprite(THUMB, center - vec2(21.0, 21.0), tint);
        };
        if self.page == 0 {
            let mut config = engine.config.clone();
            for index in 0..SLIDERS {
                let at = vec2(79.0, 47.0 + SLIDER_STEP * index as f32);
                heading(canvas, index as f32, at, self.row == index);
                let value = *volume(&mut config, index);
                slider(canvas, track(index).position(), value);
            }
            let at = vec2(79.0, 47.0 + SLIDER_STEP * SLIDERS as f32);
            heading(canvas, SLIDERS as f32, at, self.row >= SLIDERS);
            for voice in 0..VOICES {
                let area = voice_area(voice);
                let by = area.position() - voice_area(0).position();
                let sprite = if config.muted[voice] {
                    VOICE_OFF
                } else {
                    VOICE_ON
                };
                canvas.sprite(sprite.step(by.x, by.y), area.position(), tint);
                if self.voice() == Some(voice) {
                    canvas.sprite(VOICE_CHOSEN, area.position(), tint);
                }
            }
            return;
        }
        for (row, picks) in PICKS.iter().enumerate() {
            // The headings step to the right with the first rows of each half.
            let at = vec2(79.0 + picks.at.x - 90.0, picks.at.y - 34.0);
            let lit = self.row == row;
            heading(canvas, picks.heading, at, lit);
            for (column, label) in picks.labels.iter().enumerate() {
                let at = picks.area(column).position();
                canvas.sprite(BOX, at, tint);
                if picked(&engine.config, row) == column {
                    canvas.sprite(TICK, at, tint);
                }
                if lit && self.column == column {
                    canvas.sprite(TICK, at, white(opacity * 0.5));
                }
                let label = LABEL.step(0.0, 32.0 * *label as f32);
                canvas.sprite(label, at + vec2(24.0, 3.0), tint);
            }
        }
        heading(canvas, TV_SIZE, TV_SLIDER - vec2(15.0, 40.0), false);
        slider(canvas, TV_SLIDER, 1.0);
    }
}
