// SPDX-License-Identifier: MPL-2.0
//! The keyboard and mouse the standalone player reports to
//! `NativeInputSystem`, as RawInput devices with `KEYS` and `MOUS` state
//! events and `TEXT` events for typed characters.
use super::super::InputState;
use glam::Vec2;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Kind {
    Keyboard,
    Mouse,
}

pub(super) const KINDS: [Kind; 2] = [Kind::Keyboard, Kind::Mouse];
/// Windows reports 120 units per wheel notch.
const WHEEL: f32 = 120.;
/// One bit per `Key`, `None` through `OEM5`.
const KEY_BYTES: usize = 14;

impl Kind {
    pub(super) fn descriptor(self) -> serde_json::Value {
        let ty = match self {
            Self::Keyboard => "Keyboard",
            Self::Mouse => "Mouse",
        };
        serde_json::json!({"interface": "RawInput", "type": ty, "product": ty, "manufacturer": "", "serial": "", "version": "", "capabilities": ""})
    }
}

/// `UnityEngine.InputSystem.Key` of a legacy `KeyCode`.
fn key(code: i32) -> Option<usize> {
    const NAMED: &[(i32, usize)] = &[
        (8, 65), (9, 3), (13, 2), (19, 76), (27, 60), (32, 1), (39, 5), (44, 7), (45, 13), (46, 8), (47, 9), (48, 50),
        (59, 6), (61, 14), (91, 11), (92, 10), (93, 12), (96, 4), (127, 71), (266, 82), (267, 78), (268, 79), (269, 81),
        (270, 80), (271, 77), (272, 83), (273, 63), (274, 64), (275, 62), (276, 61), (277, 70), (278, 68), (279, 69),
        (280, 67), (281, 66), (300, 73), (301, 72), (302, 75), (303, 52), (304, 51), (305, 56), (306, 55), (307, 54),
        (308, 53), (316, 74),
    ];
    match code {
        49..=57 => Some(code as usize - 49 + 41),
        97..=122 => Some(code as usize - 97 + 15),
        256..=265 => Some(code as usize - 256 + 84),
        282..=293 => Some(code as usize - 282 + 94),
        _ => NAMED.iter().find(|(c, _)| *c == code).map(|(_, k)| *k),
    }
}

/// The last states sent, and the frame whose motion was.
#[derive(Clone, Debug, Default)]
pub(super) struct Sent {
    keys: Option<[u8; KEY_BYTES]>,
    mouse: Option<(Vec2, u16)>,
    moving: bool,
    frame: Option<u64>,
    /// Unity 6 may report wheel notches as one unit each.
    pub(super) normalized: bool,
}

impl Sent {
    pub(super) fn wheel(&self) -> f32 {
        if self.normalized { 1. } else { WHEEL }
    }

    pub(super) fn forget(&mut self, kind: Kind) {
        match kind {
            Kind::Keyboard => self.keys = None,
            Kind::Mouse => self.mouse = None,
        }
    }

    /// Whether this frame's input is still to be sent.
    pub(super) fn enter(&mut self, frame: u64) -> bool {
        self.frame.replace(frame) != Some(frame)
    }

    /// Event type and data after the header for each change of a device.
    pub(super) fn changes(&mut self, kind: Kind, input: &InputState) -> Vec<(u32, Vec<u8>)> {
        let mut out = Vec::new();
        match kind {
            Kind::Keyboard => {
                let state = |held: &mut dyn Iterator<Item = i32>| {
                    let mut bits = [0u8; KEY_BYTES];
                    for k in held.filter_map(key) {
                        bits[k / 8] |= 1 << (k % 8);
                    }
                    bits
                };
                let now = state(&mut input.keys.iter().copied());
                // A key pressed and released within the frame still has an
                // event with it down.
                let tapped = state(&mut input.keys.iter().chain(&input.keys_down).copied());
                for bits in [tapped, now] {
                    if self.keys != Some(bits) {
                        self.keys = Some(bits);
                        out.push((super::legacy19::STATE, [b"SYEK".as_slice(), &bits].concat()));
                    }
                }
                for c in input.text.chars() {
                    out.push((u32::from_be_bytes(*b"TEXT"), (c as u32).to_le_bytes().to_vec()));
                }
            }
            Kind::Mouse => {
                let bits = |b: [bool; 3]| b.iter().enumerate().fold(0u16, |n, (i, down)| n | u16::from(*down) << i);
                let tapped = bits(std::array::from_fn(|i| input.buttons[i] || input.pressed[i]));
                let now = bits(input.buttons);
                let motion = (input.mouse_delta, input.scroll * self.wheel());
                let moving = motion != (Vec2::ZERO, Vec2::ZERO);
                for (i, buttons) in [tapped, now].into_iter().enumerate() {
                    let first = i == 0 && (moving || self.moving);
                    if !first && self.mouse == Some((input.mouse, buttons)) {
                        continue;
                    }
                    self.mouse = Some((input.mouse, buttons));
                    let (delta, scroll) = if i == 0 { motion } else { Default::default() };
                    let mut data = b"SUOM".to_vec();
                    for v in [input.mouse, delta, scroll] {
                        data.extend(v.x.to_le_bytes());
                        data.extend(v.y.to_le_bytes());
                    }
                    // Buttons, display index and click count.
                    for v in [buttons, 0, u16::from(buttons != 0)] {
                        data.extend(v.to_le_bytes());
                    }
                    out.push((super::legacy19::STATE, data));
                }
                self.moving = moving;
            }
        }
        out
    }
}

#[test]
fn keyboard_and_mouse_changes_carry_taps_and_motion() {
    let mut input = InputState::default();
    let mut sent = Sent::default();
    assert!(sent.enter(3) && !sent.enter(3));
    input.keys_down.insert(97);
    let packets = sent.changes(Kind::Keyboard, &input);
    assert_eq!(packets.len(), 2, "press and release");
    assert_eq!(packets[0].1[4 + 1], 1 << 7, "A is key 15");
    assert_eq!(packets[1].1[4..], [0; KEY_BYTES]);
    input.keys_down.clear();
    assert!(sent.changes(Kind::Keyboard, &input).is_empty());

    input.mouse = Vec2::new(8., 9.);
    input.mouse_delta = Vec2::new(2., 0.);
    input.buttons[1] = true;
    let packets = sent.changes(Kind::Mouse, &input);
    assert_eq!(packets.len(), 1);
    assert_eq!(packets[0].1.len(), 34);
    assert_eq!(packets[0].1[28], 2);
    input.mouse_delta = Vec2::ZERO;
    assert_eq!(sent.changes(Kind::Mouse, &input).len(), 1, "motion returns to zero");
    assert!(sent.changes(Kind::Mouse, &input).is_empty());
}
