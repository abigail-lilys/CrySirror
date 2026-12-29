// SPDX-License-Identifier: MPL-2.0
//! The console pad that scripts and menus ask for, from the host's buttons.

use crate::geometry::Vec2;
use crysirror_core::service::buttons as key;

pub mod pad {
    pub const START: u32 = 0x10;
    pub const SELECT: u32 = 0x20;
    pub const L3: u32 = 0x40;
    pub const R3: u32 = 0x80;
    pub const L1: u32 = 0x100;
    pub const R1: u32 = 0x200;
    pub const L2: u32 = 0x400;
    pub const R2: u32 = 0x800;
    pub const A: u32 = 0x1000;
    pub const B: u32 = 0x2000;
    pub const X: u32 = 0x4000;
    pub const Y: u32 = 0x8000;
    pub const UP: u32 = 0x1_0000;
    pub const DOWN: u32 = 0x2_0000;
    pub const LEFT: u32 = 0x4_0000;
    pub const RIGHT: u32 = 0x8_0000;
}

const ALL_DIRECTIONS: u32 = pad::UP | pad::DOWN | pad::LEFT | pad::RIGHT;

const KEYS: [(u64, u32); 16] = [
    (key::ENTER | key::SPACE, pad::A),
    (key::BACKSPACE | key::ESCAPE, pad::B),
    (key::F3, pad::X),
    (key::F2, pad::Y),
    (key::F4, pad::SELECT),
    (key::KEY_1, pad::START),
    (key::UP, pad::UP),
    (key::DOWN, pad::DOWN),
    (key::LEFT, pad::LEFT),
    (key::RIGHT, pad::RIGHT),
    (key::KEY_Q, pad::L1),
    (key::KEY_E | key::CTRL, pad::R1),
    (key::KEY_Z, pad::L2),
    (key::KEY_C, pad::R2),
    (key::KEY_3, pad::L3),
    (key::F8, pad::R3),
];
const MOUSE: [(u64, u32); 2] = [
    (key::MOUSE_LEFT, pad::A),
    // The button of the menu; the reference has the one of the skip mode here.
    (key::MOUSE_RIGHT, pad::B | pad::X),
];

/// The game's own button assignment, by the number scripts use.
const CUSTOM: [u32; 41] = [
    pad::UP,
    pad::DOWN,
    pad::LEFT,
    pad::RIGHT,
    pad::A | pad::START,
    pad::A,
    pad::B,
    pad::R1,
    pad::START,
    pad::SELECT,
    pad::X,
    0,
    pad::L2,
    pad::R3,
    pad::A | pad::B | pad::START,
    pad::A,
    pad::B,
    pad::X,
    pad::Y,
    pad::R1,
    pad::R2,
    pad::L1,
    pad::Y,
    ALL_DIRECTIONS | pad::A,
    pad::R1,
    pad::L1,
    pad::A,
    pad::B,
    // The left stick, for which the arrow keys stand in.
    pad::UP,
    pad::DOWN,
    pad::LEFT,
    pad::RIGHT,
    // The right stick and three more that no host button stands for.
    0,
    0,
    0,
    0,
    0,
    0,
    0,
    0,
    0,
];

/// The assignment that opens the backlog.
const BACKLOG: i32 = 12;

/// What the player wants, as an index into [`CUSTOM`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Control {
    Next = 23,
    ForceSkip = 7,
    SkipMode = 8,
    AutoMode = 9,
    CancelMovie = 14,
    Hide = 6,
}

/// The host's side of one frame.
#[derive(Clone, Copy, Debug, Default)]
pub struct Buttons {
    pub down: u64,
    pub pressed: u64,
    pub pointer: Vec2,
}

#[derive(Default)]
pub struct Input {
    pub down: u32,
    pub pressed: u32,
    /// Pressed, and again every few frames while held.
    pub repeated: u32,
    /// The same, but faster after a while.
    pub accelerated: u32,
    pub mouse_down: u32,
    pub mouse_pressed: u32,
    pub pointer: Vec2,
    pub pointer_moved: bool,
    /// Lines to scroll, down is positive.
    pub wheel: i32,
    held: [u32; 32],
    frame: u32,
}

impl Input {
    pub fn update(&mut self, buttons: Buttons) {
        let pads = |table: &[(u64, u32)], keys: u64| {
            table
                .iter()
                .filter(|(key, _)| keys & key != 0)
                .fold(0, |pads, (_, pad)| pads | pad)
        };
        // A key that went up again within the frame still counts.
        self.down = pads(&KEYS, buttons.down | buttons.pressed);
        self.pressed = pads(&KEYS, buttons.pressed);
        self.mouse_down = pads(&MOUSE, buttons.down | buttons.pressed);
        self.mouse_pressed = pads(&MOUSE, buttons.pressed);
        self.pointer_moved = self.pointer != buttons.pointer;
        self.pointer = buttons.pointer;
        self.wheel = i32::from(buttons.pressed & key::WHEEL_DOWN != 0)
            - i32::from(buttons.pressed & key::WHEEL_UP != 0);

        self.frame = self.frame.wrapping_add(1);
        (self.repeated, self.accelerated) = (0, 0);
        for (bit, held) in self.held.iter_mut().enumerate() {
            let pad = 1 << bit;
            if self.down & pad == 0 {
                *held = 0;
                continue;
            }
            *held += 1;
            let slow = *held == 1 || *held >= 30 && self.frame.is_multiple_of(4);
            let fast = *held >= 90 && self.frame.is_multiple_of(2);
            if slow {
                self.repeated |= pad;
            }
            if fast || slow && *held < 90 {
                self.accelerated |= pad;
            }
        }
    }

    /// Whether a script's button test holds: `kind` with bit 1 names an assignment
    /// instead of buttons, `state` is 0 held, 1 pressed, 2 repeated, 3 accelerated.
    pub fn test(&self, kind: u8, buttons: i32, state: i32) -> bool {
        let wanted = if kind & 2 == 0 {
            buttons as u32
        } else {
            usize::try_from(buttons)
                .ok()
                .and_then(|index| CUSTOM.get(index).copied())
                .unwrap_or(0)
        };
        let now = match state {
            0 => self.down | self.mouse_down,
            1 => self.pressed | self.mouse_pressed,
            2 => self.repeated,
            3 => self.accelerated,
            _ => 0,
        };
        // Scrolling back stands for the button that opens the backlog.
        let back = kind & 2 != 0 && buttons == BACKLOG && state == 1 && self.wheel < 0;
        back || wanted & now != 0
    }

    pub fn control(&self, control: Control) -> bool {
        let wanted = CUSTOM[control as usize];
        match control {
            // The right mouse button opens the menu instead.
            Control::Hide => self.pressed & wanted != 0,
            _ => self.any(wanted),
        }
    }

    pub fn holds(&self, control: Control) -> bool {
        (self.down | self.mouse_down) & CUSTOM[control as usize] != 0
    }

    /// Pressed on the keyboard or the mouse.
    pub fn any(&self, buttons: u32) -> bool {
        (self.pressed | self.mouse_pressed) & buttons != 0
    }

    pub fn clicked(&self) -> bool {
        self.mouse_pressed & pad::A != 0
    }
}
