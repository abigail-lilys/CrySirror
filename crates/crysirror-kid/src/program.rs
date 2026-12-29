// SPDX-License-Identifier: MPL-2.0
//! *Ever17* as its own program presents it: the machine runs `startup.scr` with the
//! program's routines ([`Machine::program`]), a [`Compositor`] keeps the surfaces'
//! pixels, and every frame is the program's 800x600 back buffer.
//!
//! A frame follows `0x40de50`: the buttons go to the machine ([`Machine::input_frame`]),
//! the threads run one tick, and `0x4282e0` draws the thread pictures. Sound and movies
//! go out as the [`Request`]s of [`crate::player`].

use crate::{
    compose::Compositor,
    machine::{Event, Machine, Stop},
    player::{Draw, FONT, Layer, Library, Request, wrap},
    profile::Profile,
};
use anyhow::Result;

/// The program's frames per second.
const FRAMES_PER_SECOND: u64 = 60;
/// Instructions the thread in front may run in one go.
const BUDGET: usize = 10_000;

pub struct ProgramPlayer<L> {
    pub machine: Machine,
    pub library: L,
    compositor: Compositor,
    requests: Vec<Request>,
    /// Milliseconds of the last update, and the frames run up to then.
    now: u64,
    frames: u64,
    /// Ticks the thread in front still waits.
    wait: i32,
    movie: bool,
    ended: bool,
    /// Whether the picture changed since [`ProgramPlayer::take_picture`].
    changed: bool,
    reading: bool,
    selected: usize,
    captions: [Option<(i32, String)>; 2],
}

impl<L: Library> ProgramPlayer<L> {
    pub fn new(profile: &'static Profile, library: L, seed: u64) -> Result<Self> {
        let machine = Machine::program(profile, &library, seed)?;
        let mut compositor = Compositor::default();
        compositor.start(&library)?;
        Ok(Self {
            machine,
            library,
            compositor,
            requests: Vec::new(),
            now: 0,
            frames: 0,
            wait: 0,
            movie: false,
            ended: false,
            changed: true,
            reading: false,
            selected: 0,
            captions: [None, None],
        })
    }

    pub fn take_requests(&mut self) -> Vec<Request> {
        std::mem::take(&mut self.requests)
    }

    /// What the compositor could not draw so far.
    pub fn left_out(&self) -> &[String] {
        &self.compositor.left_out
    }

    pub fn movie_done(&mut self) {
        self.movie = false;
    }

    /// The screen as opaque RGBA when it changed since the last call.
    pub fn take_picture(&mut self) -> Option<Vec<u8>> {
        std::mem::take(&mut self.changed).then(|| self.compositor.rgba())
    }

    /// The screen as `0x00RRGGBB` words.
    pub fn screen(&self) -> &[u32] {
        self.compositor.screen()
    }

    /// Runs the frames due by `now` (milliseconds from any start); after a long gap at
    /// most a second of them. `keys` are the buttons held in the program's bits (see
    /// [`Machine::input_frame`]) and `mouse` the pointer on the 800x600 screen.
    pub fn update(&mut self, now: u64, keys: u32, mouse: Option<[i32; 2]>) -> Result<()> {
        let due = |now: u64| now * FRAMES_PER_SECOND / 1000;
        let passed = due(now.max(self.now)) - due(self.now);
        self.now = self.now.max(now);
        for _ in 0..passed.min(FRAMES_PER_SECOND) {
            if self.movie || self.ended {
                break;
            }
            self.frame(keys, mouse)?;
        }
        Ok(())
    }

    /// One frame of `0x40de50`.
    pub fn frame(&mut self, keys: u32, mouse: Option<[i32; 2]>) -> Result<()> {
        self.frames += 1;
        self.machine.now = self.frames * 1000 / FRAMES_PER_SECOND;
        self.machine.input_frame(keys, mouse);
        if self.machine.tick(&self.library)? {
            self.wait = 0;
        }
        // Keep animation threads ticking while the reader sees the page.
        let confirm = self.machine.buttons & 0x110 != 0;
        if self.reading && (confirm || keys & 0x40 != 0) {
            self.machine.mark_read();
            self.reading = false;
            self.machine.buttons &= !0x110;
        }
        if let Some(choice) = self.machine.choice() {
            let visible: Vec<_> = choice
                .options
                .iter()
                .enumerate()
                .filter(|(_, o)| o.1)
                .map(|(i, _)| i)
                .collect();
            if !visible.is_empty() {
                let count = visible.len();
                self.selected %= count;
                if self.machine.buttons & 4 != 0 {
                    self.selected = (self.selected + count - 1) % count;
                } else if self.machine.buttons & 8 != 0 {
                    self.selected = (self.selected + 1) % count;
                } else if let [100..=699, y] = self.machine.pointer {
                    let row = y - (300 - 22 * count as i32);
                    if row >= 0 && (row / 44) < count as i32 {
                        self.selected = (row / 44) as usize;
                    }
                }
                if confirm {
                    self.machine.choose(visible[self.selected])?;
                    self.machine.buttons &= !0x110;
                    self.selected = 0;
                }
            }
        }
        self.wait = self.wait.saturating_sub(1);
        for _ in 0..100 {
            if self.wait > 0 || self.movie || self.reading || self.machine.choice().is_some() {
                break;
            }
            match self.machine.run(&self.library, BUDGET)? {
                Stop::Delay(ticks) => self.wait = ticks,
                Stop::Budget => self.wait = 1,
                Stop::Movie(name) => {
                    self.movie = true;
                    self.requests.push(Request::Movie(name));
                }
                Stop::End => {
                    self.ended = true;
                    self.requests.push(Request::Quit);
                    break;
                }
                Stop::Text => {
                    self.reading = true;
                    self.machine.checkpoint = Some(self.machine.save());
                    break;
                }
                Stop::Pause(ticks) => self.wait = ticks.max(1),
                Stop::Choice => break,
                Stop::Scene { .. } | Stop::Pan { .. } => {}
            }
        }
        // A load initiated by a background thread must not replace the
        // scheduler while the machine is walking its thread list.
        if let Some(slot) = self.machine.restore_slot.take() {
            self.machine.restore_checkpoint(slot, &self.library)?;
            self.wait = 0;
            self.reading = true;
            self.selected = 0;
            self.movie = false;
            self.compositor = Compositor::default();
            self.compositor.start(&self.library)?;
        }
        self.events()?;
        let sprites = self.machine.sprites(false);
        self.compositor.compose(&sprites)?;
        self.changed = true;
        Ok(())
    }

    // Native scripts own the background and window sprites. The host owns
    // font selection and measurement, just as it does in the semantic player.
    pub(crate) fn overlays(&self) -> Vec<Layer> {
        let mut draws = Vec::new();
        for (row, caption) in self.captions.iter().enumerate() {
            let Some((id, text)) = caption else { continue };
            let y = 30 * row as i32;
            for sprite in self
                .machine
                .sprites(false)
                .iter()
                .filter(|sprite| sprite.surface == *id)
            {
                let [sx, sy, _, height] = sprite.source;
                if y < sy || y >= sy + height {
                    continue;
                }
                let x = if row == 0 {
                    0
                } else {
                    (750 - 30 * text.chars().count() as i32).max(0)
                };
                draws.push(Draw::Text {
                    at: [
                        (sprite.at[0] + x - sx) as f32,
                        (sprite.at[1] + y - sy) as f32,
                    ],
                    size: 24.,
                    color: [255; 4],
                    text: text.clone(),
                });
            }
        }
        for (x, y, text) in self.machine.screen_text() {
            draws.push(Draw::Text {
                at: [x as f32, y as f32],
                size: 20.,
                color: [255; 4],
                text,
            });
        }
        if let Some(first) = self.machine.review_start() {
            for (row, line) in self.machine.log.iter().skip(first).take(16).enumerate() {
                draws.push(Draw::Text {
                    at: [40., 62. + 32. * row as f32],
                    size: FONT,
                    color: [255; 4],
                    text: line.text.clone(),
                });
            }
        } else if let Some(choice) = self.machine.choice() {
            let visible = choice.options.iter().filter(|o| o.1).collect::<Vec<_>>();
            let top = 300. - 22. * visible.len() as f32;
            for (row, (label, _)) in visible.into_iter().enumerate() {
                let y = top + 44. * row as f32;
                draws.push(Draw::Fill {
                    rect: [100., y, 600., 42.],
                    color: if row == self.selected {
                        [37, 89, 151, 240]
                    } else {
                        [16, 24, 51, 215]
                    },
                });
                draws.push(Draw::Text {
                    at: [120., y + 6.],
                    size: FONT,
                    color: [255; 4],
                    text: label.clone(),
                });
            }
        } else if self.reading
            || self.wait > 0 && !self.machine.scene().box_hidden && self.machine.in_conversation()
        {
            let page = &self.machine.scene().page;
            let scale = if page.large { 2 } else { 1 };
            for (i, text) in wrap(&page.text, 54 / scale).into_iter().enumerate() {
                draws.push(Draw::Text {
                    at: [68., 445. + (i * scale) as f32 * 32.],
                    size: FONT * scale as f32,
                    color: self.machine.dialogue_color(),
                    text,
                });
            }
        }
        if draws.is_empty() {
            Vec::new()
        } else {
            vec![Layer { draws, opacity: 1. }]
        }
    }

    fn events(&mut self) -> Result<()> {
        for event in self.machine.take_events() {
            let gain = |volume: i32| volume.clamp(0, 100) as f32 / 100.0;
            self.requests.push(match event {
                Event::Surface(op) => {
                    use crate::surface::SurfaceOp;
                    match &op {
                        SurfaceOp::TrackTitle { id, track } => {
                            let text = self.library.caption(
                                false,
                                *track as usize,
                                self.machine.encoding,
                            )?;
                            self.captions[0] = Some((*id, text));
                        }
                        SurfaceOp::SceneName { id, scene, .. } => {
                            let text = self.library.caption(
                                true,
                                *scene as usize,
                                self.machine.encoding,
                            )?;
                            self.captions[1] = Some((*id, format!("「{text}」")));
                        }
                        _ => {
                            for (row, caption) in self.captions.iter_mut().enumerate() {
                                if let Some((surface, _)) = caption {
                                    let clear = match &op {
                                        SurfaceOp::Free(id)
                                        | SurfaceOp::Fill { id, .. }
                                        | SurfaceOp::Create { id, .. } => id == surface,
                                        SurfaceOp::FillRect { id, rect, .. } => {
                                            id == surface
                                                && rect[1] <= row as i32 * 30
                                                && rect[1].saturating_add(rect[3]) > row as i32 * 30
                                        }
                                        _ => false,
                                    };
                                    if clear {
                                        *caption = None;
                                    }
                                }
                            }
                            self.compositor.apply(&op, &self.library)?;
                        }
                    }
                    continue;
                }
                Event::Music { track, volume } => Request::Music {
                    track,
                    gain: gain(volume),
                },
                Event::MusicStop => Request::StopMusic,
                Event::Sound {
                    name,
                    volume,
                    looping,
                } => Request::Sound {
                    name,
                    gain: gain(volume),
                    looping,
                },
                Event::SoundStop => Request::StopSound,
                Event::Voice(name) => Request::Voice { name, gain: 1.0 },
                Event::VoiceStop => Request::StopVoice,
                // The program draws its effects through thread pictures, and its
                // wallpaper menu reads the unlocks itself.
                Event::MovieClose
                | Event::Score(_)
                | Event::Effect(_)
                | Event::EffectStop
                | Event::Wallpaper(_) => continue,
            });
        }
        Ok(())
    }
}
