// SPDX-License-Identifier: MPL-2.0
//! CrySirror replay of scene inputs at their original simulation intervals.
//! Never dispatch recorded data as host, save or menu commands.
use super::checkpoint::Checkpoint;
use anyhow::{Result, ensure};
use crysirror_core::service::{InputFrame, buttons as k};
use std::time::Duration;
const MASK: u64 = k::LEFT
    | k::RIGHT
    | k::UP
    | k::DOWN
    | k::MOUSE_LEFT
    | k::MOUSE_RIGHT
    | k::ENTER
    | k::SPACE
    | k::KEY_C
    | k::KEY_R
    | k::KEY_Z
    | k::KEY_T
    | k::PAGE_DOWN
    | k::PAGE_UP
    | k::TAB;
const LIMIT: usize = 108000;
const STRIDE: usize = 25;
pub struct Tape {
    pub initial: Checkpoint,
    frames: Vec<(InputFrame, Duration)>,
}
impl Tape {
    pub const MAX_BYTES: usize = LIMIT * STRIDE + 72;
    pub fn new(initial: Checkpoint) -> Self {
        Self {
            initial,
            frames: Vec::new(),
        }
    }
    pub fn record(&mut self, mut input: InputFrame, dt: Duration) -> bool {
        if self.frames.len() >= LIMIT {
            return false;
        }
        input.buttons_down &= MASK;
        input.buttons_pressed &= MASK;
        self.frames.push((input, dt.min(Duration::from_millis(99))));
        true
    }
    pub fn frame(&self, index: usize) -> Option<(InputFrame, Duration)> {
        self.frames.get(index).copied()
    }
    pub fn count(&self) -> usize {
        self.frames.len()
    }
    pub fn encode(&self) -> Vec<u8> {
        let mut data = b"CSREP\x01".to_vec();
        let start = self.initial.encode();
        data.push(start.len() as u8);
        data.extend(start);
        data.extend((self.frames.len() as u32).to_le_bytes());
        for (i, dt) in &self.frames {
            data.push(dt.as_millis() as u8);
            data.extend(i.buttons_down.to_le_bytes());
            data.extend(i.buttons_pressed.to_le_bytes());
            data.extend(i.pointer_x.to_le_bytes());
            data.extend(i.pointer_y.to_le_bytes());
        }
        data
    }
    pub fn decode(bytes: &[u8]) -> Result<Self> {
        let mut src = crate::Reader(bytes);
        ensure!(src.take(6)? == b"CSREP\x01", "unsupported replay format");
        let len = src.take(1)?[0] as usize;
        let mut tape = Self::new(Checkpoint::decode(src.take(len)?)?);
        let count = src.word()? as usize;
        ensure!(
            (1..=LIMIT).contains(&count) && src.0.len() == count * STRIDE,
            "invalid replay size"
        );
        for _ in 0..count {
            let ms = src.take(1)?[0];
            let input = InputFrame {
                buttons_down: u64::from_le_bytes(src.take(8)?.try_into()?),
                buttons_pressed: u64::from_le_bytes(src.take(8)?.try_into()?),
                pointer_x: src.word()? as i32,
                pointer_y: src.word()? as i32,
            };
            ensure!(
                ms <= 99 && (input.buttons_pressed | input.buttons_down) & !MASK == 0,
                "invalid replay event"
            );
            tape.record(input, Duration::from_millis(ms.into()));
        }
        Ok(tape)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn restricted_scene_inputs() -> Result<()> {
        use crate::ai2::{opening::Profile, player::PartnerState};
        let start = Checkpoint {
            profile: Profile {
                names: [vec![0], vec![1]],
                ..Default::default()
            },
            area: 1,
            node: 0,
            yaw: 0.2,
            partner: Some(PartnerState {
                node: 5,
                yaw: 1.,
                escort: true,
                bond: 18,
            }),
        };
        let mut t = Tape::new(start.clone());
        t.record(
            InputFrame {
                buttons_down: k::F5 | k::LEFT,
                buttons_pressed: k::ESCAPE | k::KEY_C,
                pointer_x: -2,
                pointer_y: 200,
            },
            Duration::from_secs(1),
        );
        let mut bytes = t.encode();
        let decoded = Tape::decode(&bytes)?;
        assert_eq!(decoded.initial, start);
        let (i, dt) = decoded.frame(0).unwrap();
        assert_eq!(
            (
                i.buttons_down,
                i.buttons_pressed,
                i.pointer_x,
                dt.as_millis()
            ),
            (k::LEFT, k::KEY_C, -2, 99)
        );
        let at = bytes.len() - STRIDE + 1;
        bytes[at..at + 8].copy_from_slice(&k::F5.to_le_bytes());
        assert!(Tape::decode(&bytes).is_err());
        for n in 0..bytes.len() {
            assert!(Tape::decode(&bytes[..n]).is_err());
        }
        Ok(())
    }
}
