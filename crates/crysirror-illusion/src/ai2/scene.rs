// SPDX-License-Identifier: MPL-2.0
//! AI2 native flow. Host callbacks supply the selected resources and the
//! outcomes of UI routines. No assets are synthesized for unavailable modes.
use super::{add_seconds, clock};
use anyhow::{Result, bail};
use crysirror_core::service::{InputSourcesFrame, buttons, extended_keys};
use std::time::Duration;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Mode {
    Title = 0,
    Game = 1,
    Setup = 2,
    Load = 3,
    Options = 4,
    Replay = 8,
    Exit = 9,
    Logo = 17,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Event {
    None,
    /// Completed menu selection returned by 0x56b680.
    Menu(u8),
    /// First or second setup phase completed (0x550a60).
    Accept,
    Cancel,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Phase {
    In,
    Hold,
    Out,
}

#[derive(Clone, Copy, Debug)]
pub struct SceneTick {
    pub mode: Mode,
    pub enter: bool,
    pub leave: Option<Mode>,
    pub next: Mode,
    pub logo_alpha: f32,
    pub start_logo_sound: bool,
    pub elapsed: Duration,
}

/// One per session. A rejected frame keeps the pending transition and clock.
#[derive(Clone)]
pub struct Director {
    current: Option<Mode>,
    requested: Mode,
    phase: Phase,
    alpha: f32,
    hold: f32,
    setup_second: bool,
    history: [f32; 6],
    samples: usize,
    fraction_ns: u32,
}
impl Default for Director {
    fn default() -> Self {
        Self {
            current: None,
            requested: Mode::Logo,
            phase: Phase::In,
            alpha: 0.,
            hold: 0.,
            setup_second: false,
            history: [0.; 6],
            samples: 0,
            fraction_ns: 0,
        }
    }
}
impl Director {
    pub fn requested(&self) -> Mode {
        self.requested
    }
    pub fn step_with<T>(
        &mut self,
        delta: Duration,
        input: &InputSourcesFrame,
        event: Event,
        publish: impl FnOnce(SceneTick) -> Result<T>,
    ) -> Result<T> {
        let mut pending = self.clone();
        let tick = pending.advance(delta, input, event)?;
        let output = publish(tick)?;
        *self = pending;
        Ok(output)
    }
    fn advance(
        &mut self,
        delta: Duration,
        input: &InputSourcesFrame,
        event: Event,
    ) -> Result<SceneTick> {
        let mode = self.requested;
        let enter = self.current != Some(mode);
        let leave = self.current.filter(|&old| old != mode);
        self.current = Some(mode);
        let ms = clock(delta, &mut self.fraction_ns);
        // 0x43cf30 maintains a rolling six-frame average in 10 ms units.
        self.history.rotate_right(1);
        self.history[0] = ms as f32 * 0.01;
        self.samples = (self.samples + 1).min(6);
        let fade = self.history.iter().sum::<f32>() / self.samples as f32 * 0.04;
        let mut start_logo_sound = false;
        match (mode, event) {
            (Mode::Logo, Event::None) => {
                // 0x43e760 tests the endpoints before applying this frame's fade.
                let skip = buttons::MOUSE_LEFT
                    | buttons::MOUSE_RIGHT
                    | buttons::MOUSE_MIDDLE
                    | buttons::KEY_Z
                    | buttons::ESCAPE;
                let keys = &input.keyboard_pointer;
                if (keys.buttons_down | keys.buttons_pressed) & skip != 0
                    || input.extended_keys & extended_keys::KEY_X != 0
                {
                    self.alpha = 0.;
                    self.requested = Mode::Title;
                } else {
                    match self.phase {
                        Phase::In => {
                            if self.alpha == 1. {
                                self.phase = Phase::Hold;
                                start_logo_sound = true;
                            }
                            self.alpha = (self.alpha + fade).min(1.);
                        }
                        Phase::Hold => {
                            self.hold = add_seconds(self.hold, ms);
                            if self.hold >= 4. {
                                self.phase = Phase::Out;
                                self.hold = 0.;
                            }
                        }
                        Phase::Out => {
                            if self.alpha == 0. {
                                self.requested = Mode::Title;
                            }
                            self.alpha = (self.alpha - fade).max(0.);
                        }
                    }
                }
            }
            (Mode::Title, Event::Menu(choice)) => {
                self.requested = match choice {
                    3 => {
                        self.setup_second = false;
                        Mode::Setup
                    }
                    4 => Mode::Load,
                    5 => Mode::Exit,
                    7 => Mode::Replay,
                    _ => bail!("unsupported AI2 menu choice {choice}"),
                }
            }
            (Mode::Setup, Event::Cancel) => self.requested = Mode::Title,
            (Mode::Setup, Event::Accept) => {
                if self.setup_second {
                    self.requested = Mode::Game;
                } else {
                    self.setup_second = true;
                }
            }
            (Mode::Load | Mode::Replay, Event::Cancel) => self.requested = Mode::Title,
            (Mode::Load | Mode::Replay, Event::Accept) => self.requested = Mode::Game,
            (Mode::Title | Mode::Setup | Mode::Game | Mode::Load | Mode::Replay, Event::None) => {}
            (Mode::Options | Mode::Exit, _) => {
                bail!("AI2 mode {mode:?} requires host handoff")
            }
            _ => bail!("invalid AI2 event {event:?} in {mode:?}"),
        }
        Ok(SceneTick {
            mode,
            enter,
            leave,
            next: self.requested,
            logo_alpha: self.alpha,
            start_logo_sound,
            elapsed: Duration::from_millis(ms.into()),
        })
    }
}
