// SPDX-License-Identifier: MPL-2.0
//! Host button edges and script-generated virtual keys share one Ruffle mapping.
use super::{
    InlineSwf, KeyDescriptor, KeyLocation, LogicalKey, NamedKey, PhysicalKey, PlayerEvent, Result,
    buttons, ensure,
};

impl InlineSwf {
    /// Queue a virtual-key message without changing the host button snapshot.
    /// A repeated keydown is an event too, even when the key is already held.
    pub fn virtual_key(&mut self, vk: i64, down: bool) -> Result<bool> {
        let Some(key) = descriptor(vk) else {
            return Ok(false);
        };
        ensure!(self.events.len() < 4096, "Flash pending input budget");
        self.events.push(if down {
            PlayerEvent::KeyDown { key }
        } else {
            PlayerEvent::KeyUp { key }
        });
        Ok(true)
    }
}

// Script events are not restricted to the 64 bits available in InputFrame.
pub(super) const HOST_KEYS: &[(u64, i64)] = &[
    (buttons::ENTER, 13),
    (buttons::SPACE, 32),
    (buttons::LEFT, 37),
    (buttons::RIGHT, 39),
    (buttons::UP, 38),
    (buttons::DOWN, 40),
    (buttons::TAB, 9),
    (buttons::ESCAPE, 27),
    (buttons::BACKSPACE, 8),
    (buttons::SHIFT, 16),
    (buttons::CTRL, 17),
    (buttons::ALT, 18),
    (buttons::HOME, 36),
    (buttons::END, 35),
    (buttons::PAGE_UP, 33),
    (buttons::PAGE_DOWN, 34),
    (buttons::INSERT, 45),
    (buttons::DELETE, 46),
    (buttons::KEY_W, 87),
    (buttons::KEY_A, 65),
    (buttons::KEY_S, 83),
    (buttons::KEY_D, 68),
    (buttons::KEY_Z, 90),
    (buttons::KEY_0, 48),
    (buttons::KEY_1, 49),
    (buttons::KEY_2, 50),
    (buttons::KEY_3, 51),
    (buttons::KEY_4, 52),
    (buttons::KEY_5, 53),
    (buttons::KEY_6, 54),
    (buttons::KEY_7, 55),
    (buttons::KEY_8, 56),
    (buttons::KEY_9, 57),
    (buttons::KEY_E, 69),
    (buttons::KEY_Q, 81),
    (buttons::KEY_F, 70),
    (buttons::KEY_R, 82),
    (buttons::KEY_C, 67),
    (buttons::KEY_L, 76),
    (buttons::KEY_H, 72),
    (buttons::KEY_I, 73),
    (buttons::KEY_J, 74),
    (buttons::KEY_M, 77),
    (buttons::KEY_V, 86),
    (buttons::KEY_T, 84),
    (buttons::KEY_B, 66),
    (buttons::KEY_N, 78),
    (buttons::F1, 112),
    (buttons::F2, 113),
    (buttons::F3, 114),
    (buttons::F4, 115),
    (buttons::F5, 116),
    (buttons::F6, 117),
    (buttons::F7, 118),
    (buttons::F8, 119),
    (buttons::F9, 120),
    (buttons::F10, 121),
    (buttons::F11, 122),
    (buttons::F12, 123),
];

pub(super) fn descriptor(vk: i64) -> Option<KeyDescriptor> {
    use LogicalKey::{Character as C, Named as N};
    use NamedKey as K;
    use PhysicalKey as P;
    let (physical_key, logical_key) = match vk {
        0x08 => (P::Backspace, N(K::Backspace)),
        0x09 => (P::Tab, N(K::Tab)),
        0x0d => (P::Enter, N(K::Enter)),
        0x10 => (P::ShiftLeft, N(K::Shift)),
        0x11 => (P::ControlLeft, N(K::Control)),
        0x12 => (P::AltLeft, N(K::Alt)),
        0x13 => (P::Pause, N(K::Pause)),
        0x14 => (P::CapsLock, N(K::CapsLock)),
        0x1b => (P::Escape, N(K::Escape)),
        0x20 => (P::Space, C(' ')),
        0x21 => (P::PageUp, N(K::PageUp)),
        0x22 => (P::PageDown, N(K::PageDown)),
        0x23 => (P::End, N(K::End)),
        0x24 => (P::Home, N(K::Home)),
        0x25 => (P::ArrowLeft, N(K::ArrowLeft)),
        0x26 => (P::ArrowUp, N(K::ArrowUp)),
        0x27 => (P::ArrowRight, N(K::ArrowRight)),
        0x28 => (P::ArrowDown, N(K::ArrowDown)),
        0x2d => (P::Insert, N(K::Insert)),
        0x2e => (P::Delete, N(K::Delete)),
        0x30 => (P::Digit0, C('0')),
        0x31 => (P::Digit1, C('1')),
        0x32 => (P::Digit2, C('2')),
        0x33 => (P::Digit3, C('3')),
        0x34 => (P::Digit4, C('4')),
        0x35 => (P::Digit5, C('5')),
        0x36 => (P::Digit6, C('6')),
        0x37 => (P::Digit7, C('7')),
        0x38 => (P::Digit8, C('8')),
        0x39 => (P::Digit9, C('9')),
        0x41 => (P::KeyA, C('a')),
        0x42 => (P::KeyB, C('b')),
        0x43 => (P::KeyC, C('c')),
        0x44 => (P::KeyD, C('d')),
        0x45 => (P::KeyE, C('e')),
        0x46 => (P::KeyF, C('f')),
        0x47 => (P::KeyG, C('g')),
        0x48 => (P::KeyH, C('h')),
        0x49 => (P::KeyI, C('i')),
        0x4a => (P::KeyJ, C('j')),
        0x4b => (P::KeyK, C('k')),
        0x4c => (P::KeyL, C('l')),
        0x4d => (P::KeyM, C('m')),
        0x4e => (P::KeyN, C('n')),
        0x4f => (P::KeyO, C('o')),
        0x50 => (P::KeyP, C('p')),
        0x51 => (P::KeyQ, C('q')),
        0x52 => (P::KeyR, C('r')),
        0x53 => (P::KeyS, C('s')),
        0x54 => (P::KeyT, C('t')),
        0x55 => (P::KeyU, C('u')),
        0x56 => (P::KeyV, C('v')),
        0x57 => (P::KeyW, C('w')),
        0x58 => (P::KeyX, C('x')),
        0x59 => (P::KeyY, C('y')),
        0x5a => (P::KeyZ, C('z')),
        0x60 => (P::Numpad0, C('0')),
        0x61 => (P::Numpad1, C('1')),
        0x62 => (P::Numpad2, C('2')),
        0x63 => (P::Numpad3, C('3')),
        0x64 => (P::Numpad4, C('4')),
        0x65 => (P::Numpad5, C('5')),
        0x66 => (P::Numpad6, C('6')),
        0x67 => (P::Numpad7, C('7')),
        0x68 => (P::Numpad8, C('8')),
        0x69 => (P::Numpad9, C('9')),
        0x6a => (P::NumpadMultiply, C('*')),
        0x6b => (P::NumpadAdd, C('+')),
        0x6c => (P::NumpadComma, C(',')),
        0x6d => (P::NumpadSubtract, C('-')),
        0x6e => (P::NumpadDecimal, C('.')),
        0x6f => (P::NumpadDivide, C('/')),
        0x70 => (P::F1, N(K::F1)),
        0x71 => (P::F2, N(K::F2)),
        0x72 => (P::F3, N(K::F3)),
        0x73 => (P::F4, N(K::F4)),
        0x74 => (P::F5, N(K::F5)),
        0x75 => (P::F6, N(K::F6)),
        0x76 => (P::F7, N(K::F7)),
        0x77 => (P::F8, N(K::F8)),
        0x78 => (P::F9, N(K::F9)),
        0x79 => (P::F10, N(K::F10)),
        0x7a => (P::F11, N(K::F11)),
        0x7b => (P::F12, N(K::F12)),
        0x7c => (P::F13, N(K::F13)),
        0x7d => (P::F14, N(K::F14)),
        0x7e => (P::F15, N(K::F15)),
        0x7f => (P::F16, N(K::F16)),
        0x80 => (P::F17, N(K::F17)),
        0x81 => (P::F18, N(K::F18)),
        0x82 => (P::F19, N(K::F19)),
        0x83 => (P::F20, N(K::F20)),
        0x84 => (P::F21, N(K::F21)),
        0x85 => (P::F22, N(K::F22)),
        0x86 => (P::F23, N(K::F23)),
        0x87 => (P::F24, N(K::F24)),
        0x90 => (P::NumLock, N(K::NumLock)),
        0x91 => (P::ScrollLock, N(K::ScrollLock)),
        0xa0 => (P::ShiftLeft, N(K::Shift)),
        0xa1 => (P::ShiftRight, N(K::Shift)),
        0xa2 => (P::ControlLeft, N(K::Control)),
        0xa3 => (P::ControlRight, N(K::Control)),
        0xa4 => (P::AltLeft, N(K::Alt)),
        0xa5 => (P::AltRight, N(K::Alt)),
        0xba => (P::Semicolon, C(';')),
        0xbb => (P::Equal, C('=')),
        0xbc => (P::Comma, C(',')),
        0xbd => (P::Minus, C('-')),
        0xbe => (P::Period, C('.')),
        0xbf => (P::Slash, C('/')),
        0xc0 => (P::Backquote, C('`')),
        0xdb => (P::BracketLeft, C('[')),
        0xdc => (P::Backslash, C('\\')),
        0xdd => (P::BracketRight, C(']')),
        0xde => (P::Quote, C('\'')),
        0xe2 => (P::IntlBackslash, C('\\')),
        _ => return None,
    };
    let key_location = match vk {
        0x60..=0x6f => KeyLocation::Numpad,
        0xa0 | 0xa2 | 0xa4 => KeyLocation::Left,
        0xa1 | 0xa3 | 0xa5 => KeyLocation::Right,
        _ => KeyLocation::Standard,
    };
    Some(KeyDescriptor {
        physical_key,
        logical_key,
        key_location,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn host_and_script_keys_have_matching_edges() {
        use crysirror_core::service::InputFrame;
        let up = InputFrame::default();
        for &(mask, vk) in HOST_KEYS {
            let down = InputFrame {
                buttons_down: mask,
                ..up
            };
            let expected = descriptor(vk).unwrap();
            assert!(
                matches!(crate::input_events(&up, &down)[0], PlayerEvent::KeyDown{key} if key == expected)
            );
            assert!(
                matches!(crate::input_events(&down, &up)[0], PlayerEvent::KeyUp{key} if key == expected)
            );
        }
        for vk in (65..=90).chain(48..=57).chain(96..=135) {
            assert!(descriptor(vk).is_some(), "{vk}");
        }
        assert_eq!(
            descriptor(0x58).unwrap().logical_key,
            LogicalKey::Character('x')
        );
        assert_eq!(descriptor(0x62).unwrap().key_location, KeyLocation::Numpad);
        assert_eq!(descriptor(0xa3).unwrap().key_location, KeyLocation::Right);
        assert!(descriptor(0x141).is_none());
    }
}
