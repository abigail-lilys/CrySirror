// SPDX-License-Identifier: MPL-2.0
//! The music the player has heard.

use super::{Buttons, Fade, Scroll, draw_highlight};
use crate::{
    draw::{Canvas, Sprite, sprite},
    engine::Engine,
    files::Mount,
    geometry::{Rect, Vec2, rect, vec2},
    input::pad,
    mo6tw::sheet,
    sound::channel,
    vars::*,
};

const fn on_sheet(x: f32, y: f32, w: f32, h: f32) -> Sprite {
    sprite(sheet::MUSIC, x, y, w, h)
}

const BACK: Sprite = on_sheet(0.0, 0.0, 1280.0, 720.0);
const WINDOW: Sprite = on_sheet(1281.0, 1.0, 480.0, 454.0);
const WINDOW_AT: Vec2 = vec2(685.0, 233.0);
const PLAYER: Sprite = on_sheet(1.0, 721.0, 954.0, 114.0);
const PLAYER_AT: Vec2 = vec2(217.0, 98.0);
const MODE: Sprite = on_sheet(957.0, 720.0, 94.0, 24.0);
const MODE_AT: Vec2 = vec2(886.0, 178.0);
const NAME_AT: Vec2 = vec2(337.0, 143.0);
const LOCKED: Sprite = on_sheet(1281.0, 912.0, 358.0, 22.0);
const BAR: Sprite = on_sheet(1780.0, 0.0, 9.0, 427.0);
const THUMB: Sprite = on_sheet(1.0, 837.0, 34.0, 46.0);
const BAR_AT: Vec2 = vec2(1134.0, 244.0);
const VIEW: Rect = rect(702.0, 242.0, 420.0, 428.0);
const LIST: Vec2 = vec2(723.0, 252.0);
const STEP: f32 = 26.0;
/// Digits and the colon.
const TIMER: Sprite = on_sheet(1053.0, 721.0, 15.0, 24.0);
const TIMER_AT: Vec2 = vec2(825.0, 141.0);
const COVER_AT: Vec2 = vec2(221.0, 297.0);

/// Music files in the order of the list.
const TRACKS: [i32; 39] = [
    30, 0, 1, 2, 3, 4, 5, 6, 7, 10, 11, 8, 9, 25, 12, 13, 14, 15, 16, 17, 18, 19, 26, 27, 28, 29,
    20, 24, 22, 31, 32, 33, 34, 35, 37, 39, 40, 36, 41,
];

/// How it goes on after a track, in the order of the labels.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Mode {
    #[default]
    One,
    List,
    RepeatOne,
    RepeatList,
}

const MODES: [Mode; 4] = [Mode::One, Mode::List, Mode::RepeatOne, Mode::RepeatList];

pub struct Music {
    pub fade: Fade,
    buttons: Buttons,
    scroll: Scroll,
    heard: [bool; TRACKS.len()],
    mode: Mode,
    track: Option<usize>,
    seconds: f32,
}

impl Default for Music {
    fn default() -> Self {
        let areas = (0..TRACKS.len())
            .map(|row| rect(LIST.x, LIST.y + STEP * row as f32, 358.0, LOCKED.bounds.h));
        Self {
            fade: Fade::default(),
            buttons: Buttons {
                view: Some(VIEW),
                ..Buttons::list(areas)
            },
            scroll: Scroll {
                most: LIST.y + STEP * TRACKS.len() as f32 - VIEW.bottom(),
                ..Default::default()
            },
            heard: [false; TRACKS.len()],
            mode: Mode::One,
            track: None,
            seconds: 0.0,
        }
    }
}

impl Music {
    pub fn update(&mut self, engine: &mut Engine, focused: bool) {
        if self.fade.follow(engine.vars[SW_MUSICMODE_ALPHA] >= 256) {
            self.heard = TRACKS.map(|track| engine.save.track(track as usize));
            self.track = None;
        }
        if !self.fade.open() {
            return;
        }
        match engine.sounds.playing[channel::MUSIC] {
            Some(playing) => self.seconds = playing.position,
            None if self.track.is_some() => {
                let next = self.next();
                self.play(engine, next);
            }
            None => {}
        }
        if !focused || !self.fade.shown() {
            return;
        }
        let input = &engine.input;
        self.scroll
            .update(input, VIEW, BAR.bounds.at(BAR_AT), STEP * 3.0);
        let chosen = self.buttons.update(input, vec2(0.0, -self.scroll.at));
        let moved = input.repeated & (pad::UP | pad::DOWN) != 0;
        if let Some(area) = self.buttons.focused().filter(|_| moved) {
            self.scroll.reveal(area, VIEW);
        }
        let (change, stop) = (input.pressed & pad::Y != 0, input.pressed & pad::X != 0);
        if change {
            let at = MODES.iter().position(|mode| *mode == self.mode);
            self.mode = MODES[(at.unwrap_or(0) + 1) % MODES.len()];
        }
        if stop {
            self.play(engine, None);
        } else if let Some(track) = chosen.filter(|track| self.heard[*track]) {
            self.play(engine, Some(track));
        }
    }

    /// What follows the track that has ended.
    fn next(&self) -> Option<usize> {
        let track = self.track?;
        let mut later = track + 1..TRACKS.len();
        match self.mode {
            Mode::One => None,
            Mode::RepeatOne => Some(track),
            Mode::List => later.find(|track| self.heard[*track]),
            Mode::RepeatList => later.chain(0..=track).find(|track| self.heard[*track]),
        }
    }

    fn play(&mut self, engine: &mut Engine, track: Option<usize>) {
        self.track = track.filter(|track| engine.has(Mount::Music, TRACKS[*track]));
        self.seconds = 0.0;
        match self.track {
            Some(track) => engine
                .sounds
                .play(channel::MUSIC, Mount::Music, TRACKS[track], false),
            None => engine.sounds.stop(channel::MUSIC, 500.0),
        }
        // The story's music has to start again afterwards.
        engine.vars[SW_BGMREQNO] = 0xFFFF;
    }

    pub fn draw(&self, canvas: &mut Canvas) {
        let tint = self.fade.tint();
        if tint[3] == 0.0 {
            return;
        }
        canvas.sprite(BACK, vec2(0.0, 0.0), tint);
        canvas.sprite(WINDOW, WINDOW_AT, tint);
        canvas.sprite(PLAYER, PLAYER_AT, tint);
        if let Some(track) = self.track {
            canvas.sprite(cover(track), COVER_AT, tint);
            canvas.sprite(name(track), NAME_AT, tint);
            let time = self.seconds as u32;
            let [hours, minutes, seconds] = [time / 3600, time / 60 % 60, time % 60];
            for (index, value) in [
                hours / 10,
                hours % 10,
                10,
                minutes / 10,
                minutes % 10,
                10,
                seconds / 10,
                seconds % 10,
            ]
            .into_iter()
            .enumerate()
            {
                let digit = TIMER.step(17.0 * value as f32, 0.0);
                canvas.sprite(digit, TIMER_AT + vec2(15.0 * index as f32, 0.0), tint);
            }
        }
        canvas.sprite(MODE.step(0.0, 26.0 * self.mode as u8 as f32), MODE_AT, tint);
        self.scroll.draw(canvas, BAR, THUMB, BAR_AT, tint);
        let by = vec2(0.0, -self.scroll.at);
        canvas.clipped(VIEW, |canvas| {
            if let Some(area) = self.buttons.focused() {
                let at = area.moved(by).position() + vec2(0.0, -4.0);
                draw_highlight(canvas, at, area.w, tint[3]);
            }
            for (track, area) in self.buttons.areas.iter().enumerate() {
                let sprite = if self.heard[track] {
                    name(track)
                } else {
                    LOCKED
                };
                canvas.sprite(sprite, area.moved(by).position(), tint);
            }
        });
    }
}

/// The name in the list. The last row of the first column says that a track is locked.
fn name(track: usize) -> Sprite {
    let at = if track < 19 { track } else { track + 1 };
    let [column, row] = [at / 20, at % 20];
    on_sheet(
        1281.0 + 359.0 * column as f32,
        456.0 + 24.0 * row as f32,
        358.0,
        22.0,
    )
}

fn cover(track: usize) -> Sprite {
    let place = track % 10;
    sprite(
        sheet::MUSIC_PICTURES[track / 10],
        1.0 + 402.0 * (place % 5) as f32,
        1.0 + 402.0 * (place / 5) as f32,
        400.0,
        400.0,
    )
}
