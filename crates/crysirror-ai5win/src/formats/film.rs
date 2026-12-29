//! Short films of 臭作 (`mdd`), made of runs that repeat earlier pixels.

use super::{u16_at, u32_at};
use crate::gfx::Surface;

/// Colours in the file. They begin at entry 10 of the palette.
const COLORS: usize = 236;
/// How far back in a row, and in the rows above, a run begins.
const BACK: [i32; 8] = [-1, -2, -4, -6, -8, -12, -16, -20];
const ABOVE: [i32; 16] = [-20, -16, -12, -8, -6, -4, -2, -1, 0, 1, 2, 4, 6, 8, 12, 16];

pub struct Film<'a> {
    pub w: i32,
    pub h: i32,
    pub colors: Vec<[u8; 3]>,
    pub frames: Vec<&'a [u8]>,
}

impl<'a> Film<'a> {
    pub fn read(data: &'a [u8]) -> Option<Self> {
        let count = u32_at(data, 0)? as usize;
        let (w, h) = (i32::from(u16_at(data, 4)?), i32::from(u16_at(data, 6)?));
        if !(1..=100).contains(&count) || w == 0 || h == 0 {
            return None;
        }
        let colors = 8 + count * 4;
        let body = data.get(colors + COLORS * 3..)?;
        let frame = |i: usize| body.get(u32_at(data, 8 + i * 4)? as usize..);
        Some(Self {
            w,
            h,
            colors: data[colors..]
                .chunks_exact(3)
                .take(COLORS)
                .map(|c| [c[0], c[1], c[2]])
                .collect(),
            frames: (0..count).map(frame).collect::<Option<_>>()?,
        })
    }
    /// Draw a frame over the one before it. False when it ends too early.
    pub fn draw(&self, i: usize, to: &mut Surface, (x, y): (i32, i32)) -> bool {
        let mut data = self.frames[i].iter();
        for row in 0..self.h {
            let mut col = 0;
            while col < self.w {
                let Some(&b) = data.next() else { return false };
                if b & 0x80 == 0 {
                    for _ in 0..b {
                        let Some(&c) = data.next() else { return false };
                        if col < self.w {
                            to.set(x + col, y + row, c.into());
                            col += 1;
                        }
                    }
                    continue;
                }
                let up = i32::from(b >> 4 & 7);
                let back = if up > 0 {
                    ABOVE[usize::from(b & 15)]
                } else {
                    BACK[usize::from(b & 7)]
                };
                let Some(&count) = data.next() else {
                    return false;
                };
                for _ in 0..i32::from(count) + 2 {
                    if col < self.w {
                        let c = to.at(x + col + back, y + row - up);
                        to.set(x + col, y + row, c);
                        col += 1;
                    }
                }
            }
        }
        true
    }
}
