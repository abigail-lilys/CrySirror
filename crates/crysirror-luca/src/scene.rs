// SPDX-License-Identifier: MPL-2.0
//! Harmonia FHD x64 scene dispatch at RVA 0x189E40. All times here are
//! native frame counts. Special groups and options survive decoding.
use crate::script::Record;
use anyhow::{Result, bail, ensure};

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Scene {
    Init {
        group: i8,
        index: i8,
    },
    Fade {
        group: i8,
        index: i8,
        opacity: u8,
        frames: u16,
        flags: [u8; 2],
        delay: i16,
        reset: bool,
    },
    Move {
        group: i8,
        index: i8,
        axis: i8,
        mode: i8,
        frames: u16,
        position: [f32; 2],
    },
    Scale {
        group: i8,
        index: i8,
        frames: u16,
        scale: [f32; 2],
        force_duration: bool,
        ease_out: bool,
    },
    Draw {
        frames: u16,
        effect: i16,
        option: i16,
    },
}

impl Record<'_> {
    pub fn scene(&self) -> Result<Scene> {
        let d = self.operands;
        let word = |at: usize, default: u16| {
            d.get(at..at + 2)
                .map_or(default, |b| u16::from_le_bytes([b[0], b[1]]))
        };
        let pair = |at: usize| -> Result<[f32; 2]> {
            let pair = [
                f32::from_le_bytes(d[at..at + 4].try_into()?),
                f32::from_le_bytes(d[at + 4..at + 8].try_into()?),
            ];
            ensure!(pair.iter().all(|v| v.is_finite()), "invalid LUCA position");
            Ok(pair)
        };
        match self.opcode {
            0x3a => {
                ensure!(d.len() == 14, "unsupported LUCA MOVE layout");
                Ok(Scene::Move {
                    group: d[0] as i8,
                    index: d[1] as i8,
                    axis: d[2] as i8,
                    mode: d[3] as i8,
                    frames: word(4, 0),
                    position: pair(6)?,
                })
            }
            0x3f => {
                ensure!(
                    matches!(d.len(), 2 | 4 | 12)
                        || matches!(d.get(12..), Some([0, 1] | [0, 1, 0, 0, 0, 0, 0, 0, 2])),
                    "unsupported LUCA SCALE layout"
                );
                Ok(Scene::Scale {
                    group: d[0] as i8,
                    index: d[1] as i8,
                    frames: word(2, 0),
                    force_duration: d.len() >= 14,
                    ease_out: d.len() == 21,
                    scale: if d.len() >= 12 { pair(4)? } else { [1., 1.] },
                })
            }
            0x35 => {
                ensure!(d.len() == 2, "unsupported LUCA INIT layout");
                Ok(Scene::Init {
                    group: d[0] as i8,
                    index: d[1] as i8,
                })
            }
            0x3e => {
                ensure!(
                    matches!(d.len(), 3 | 5 | 6 | 9 | 10),
                    "unsupported LUCA FADE layout"
                );
                let reset = d.get(9).copied().unwrap_or(0);
                ensure!(reset <= 1, "unsupported LUCA FADE reset flag");
                Ok(Scene::Fade {
                    group: d[0] as i8,
                    index: d[1] as i8,
                    opacity: d[2],
                    frames: word(3, 0),
                    flags: [
                        d.get(5).copied().unwrap_or(0),
                        d.get(6).copied().unwrap_or(0),
                    ],
                    delay: word(7, 0) as i16,
                    reset: reset != 0,
                })
            }
            0x4a => {
                ensure!(
                    matches!(d.len(), 0 | 2 | 6) && word(0, 0) != u16::MAX,
                    "unsupported LUCA DRAW layout"
                );
                Ok(Scene::Draw {
                    frames: word(0, 0),
                    effect: word(2, u16::MAX) as i16,
                    option: word(4, 0) as i16,
                })
            }
            _ => bail!("not a LUCA scene command at {}", self.pc),
        }
    }
}
