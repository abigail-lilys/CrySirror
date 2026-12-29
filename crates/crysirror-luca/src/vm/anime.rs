// SPDX-License-Identifier: MPL-2.0
//! LB_EN 0x5CE450. Frame holds use milliseconds. Zoom uses ticks,
//! rotation is in tenths of a degree and the alpha track is byte-packed.
use super::*;

#[derive(Debug)]
pub(crate) enum Op {
    Load {
        xy: [i16; 2],
        frames: Vec<Frame>,
    },
    Zoom {
        percent: u16,
        center: [i16; 2],
        ticks: u16,
        curve: u16,
    },
    Rotate(i16),
    Alpha(Vec<(u8, u16)>),
    Start,
    Wait,
}
#[derive(Debug)]
pub(crate) struct Frame {
    pub id: u16,
    pub alpha: u8,
    pub ms: u16,
}
impl Op {
    pub(super) fn parse(mut data: &[u8]) -> Result<Self> {
        let op = match word(&mut data)? {
            0 => Self::Start,
            1 => {
                let xy = [word(&mut data)? as i16, word(&mut data)? as i16];
                let mut frames = Vec::new();
                while !data.is_empty() {
                    let id = word(&mut data)?;
                    let alpha = u8::try_from(word(&mut data)?)?;
                    let ms = word(&mut data)?;
                    ensure!(
                        (25001..26001).contains(&id) && ms > 0,
                        "invalid Anime frame"
                    );
                    frames.push(Frame { id, alpha, ms });
                }
                ensure!(!frames.is_empty(), "empty Anime sequence");
                Self::Load { xy, frames }
            }
            2 => {
                let percent = word(&mut data)?;
                let center = [word(&mut data)? as i16, word(&mut data)? as i16];
                let ticks = word(&mut data)?;
                let curve = word(&mut data)?;
                ensure!(percent > 0 && curve <= 3, "unsupported Anime zoom");
                Self::Zoom {
                    percent,
                    center,
                    ticks,
                    curve,
                }
            }
            3 => Self::Rotate(word(&mut data)? as i16),
            4 => {
                let mut steps = vec![];
                while !data.is_empty() {
                    let alpha = data.split_off_first().context("short Anime alpha")?;
                    let ms = word(&mut data)?;
                    ensure!(ms > 0, "zero Anime alpha duration");
                    steps.push((*alpha, ms));
                }
                ensure!(!steps.is_empty(), "empty Anime alpha track");
                Self::Alpha(steps)
            }
            u16::MAX => Self::Wait,
            mode => bail!("unsupported Anime mode {mode}"),
        };
        ensure!(data.is_empty(), "trailing Anime operands");
        Ok(op)
    }
}

// 0x5527C0. Slot 2 adds a second line without clearing the first.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Moji {
    pub ms: u16,
    pub index: u8,
    pub mode: u8,
    pub second: bool,
    pub shade: i16,
}
impl Moji {
    pub(super) fn parse(mut data: &[u8]) -> Result<Self> {
        let ms = word(&mut data)?;
        let index = *data.split_off_first().context("missing Moji index")?;
        let mode = data.split_off_first().copied().unwrap_or(0);
        let slot = data.split_off_first().copied().unwrap_or(0);
        let shade = if data.is_empty() {
            0
        } else {
            word(&mut data)? as i16
        };
        ensure!(
            data.is_empty()
                && ms > 0
                && matches!(index,0..=15|35..=96)
                && mode <= 4
                && matches!(slot, 0 | 2)
                && shade.unsigned_abs() <= 255,
            "unsupported Moji operands"
        );
        if index == 0 {
            ensure!(
                matches!(mode, 0 | 2) && slot == 0 && shade == 0,
                "unsupported Moji clear"
            );
        }
        Ok(Self {
            ms,
            index,
            mode,
            second: slot == 2,
            shade,
        })
    }
}
