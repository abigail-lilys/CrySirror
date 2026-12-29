// SPDX-License-Identifier: MPL-2.0
//! The off-screen surfaces and thread pictures that *Ever17*'s scripts draw with.
//!
//! Its program keeps up to 200 32-bit surfaces (`0x42bc70`) and draws every visible
//! thread each frame from one of them onto the screen (`0x4282e0`). The machine keeps
//! the surfaces' sizes and cells, which scripts test against; the player keeps their
//! pixels and applies [`SurfaceOp`]s in order.

use anyhow::{Result, ensure};

/// Surfaces scripts can name; 200 and up belong to the program.
pub const SURFACES: i32 = 200;
/// Surface 67 holds `mask.cps` and its kept copy; masked pictures go through it.
pub const MASK: i32 = 67;
/// Where [`SurfaceOp::KeepScreen`] puts the screen.
pub const KEPT_SCREEN: i32 = 62;

/// Thread variables of a picture.
pub mod field {
    /// Flags, as [`super::flag`] names them.
    pub const FLAGS: i32 = 0;
    /// Runs before larger ones in a tick.
    pub const PRIORITY: i32 = 4;
    /// The delay counter of `00-05`.
    pub const DELAY: i32 = 6;
    pub const RESULT: i32 = 7;
    /// The second program and its delay counter.
    pub const SECOND: i32 = 28;
    pub const SECOND_DELAY: i32 = 29;
    /// Position, 16.16.
    pub const X: i32 = 32;
    pub const Y: i32 = 33;
    /// Drawn after smaller ones.
    pub const ORDER: i32 = 34;
    /// Surface in the upper half, cell in the lower half; -1 is none.
    pub const PICTURE: i32 = 35;
    pub const PARAMETER: i32 = 36;
    pub const SECOND_PARAMETER: i32 = 37;
    /// The colour key when [`super::flag::KEYED`] is set: source words equal to it
    /// (alpha byte included) are left out.
    pub const KEY: i32 = 38;
    pub const THIRD_PARAMETER: i32 = 39;
}

/// Bits of [`field::FLAGS`] and of the ten group words.
pub mod flag {
    /// Of a thread: it is in conversation mode. Of a group word: none.
    pub const TALKING: u32 = 0x8000_0000;
    /// Paused.
    pub const PAUSED: u32 = 0x4000_0000;
    /// Shown.
    pub const VISIBLE: u32 = 0x2000_0000;
    /// The second program runs.
    pub const SECOND: u32 = 0x1000_0000;
    /// Freed at the start of the next tick.
    pub const FREED: u32 = 0x0800_0000;
    /// Of a group word: drawn in the second pass.
    pub const LATE: u32 = 0x0400_0000;
    /// Drawn over the whole screen width from the top.
    pub const SCREEN: u32 = 0x0080_0000;
    pub const DIRTY: u32 = 0x0040_0000;
    /// Mixed with the same rectangle of surface `field 39 >> 16` by field 36.
    pub const PAIRED: u32 = 0x0008_0000;
    /// Mixed toward the colour in field 37 by field 36.
    pub const TOWARD: u32 = 0x0004_0000;
    /// Field 38 is a colour key.
    pub const KEYED: u32 = 0x0002_0000;
    /// Mixed with the screen by field 36, 0 to 256.
    pub const BLEND: u32 = 0x0001_0000;
    /// Laid over by its own alpha.
    pub const ALPHA: u32 = 0x0000_8000;
    /// Laid over by its own alpha scaled by field 36.
    pub const FADED: u32 = 0x0000_4000;
    /// Through the mask of surface 67.
    pub const MASKED: u32 = 0x0000_2000;
    /// Row by row, faded by the row table of the mask routines.
    pub const ROWS: u32 = 0x0000_1000;
}

/// How a surface is cut into the cells that [`field::PICTURE`] counts.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Cells {
    /// Cells of a size, row by row; `columns` is the surface width over the cell width.
    Grid {
        width: i32,
        height: i32,
        columns: i32,
    },
    /// Rectangles `x, y, width, height` by number.
    Rects(Vec<[i32; 4]>),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Surface {
    pub width: i32,
    pub height: i32,
    pub cells: Cells,
}

impl Surface {
    /// A new surface is one cell (`0x42bc70`).
    pub fn new(width: i32, height: i32) -> Self {
        Self {
            width,
            height,
            cells: Cells::Grid {
                width,
                height,
                columns: 1,
            },
        }
    }

    /// The cell layout of `0x42d550`: kind 1 is a grid whose two `u16`s give the cell
    /// size (0 is the whole side), kind 2 a table of 16-byte rectangles. Other kinds
    /// keep the layout.
    pub fn set_cells(&mut self, kind: i32, data: &[u8]) -> Result<()> {
        match kind {
            1 => {
                ensure!(data.len() >= 4, "KID cell grid is too short");
                let side = |at: usize, whole: i32| {
                    let value = i32::from(u16::from_le_bytes([data[at], data[at + 1]]));
                    if value == 0 { whole } else { value }
                };
                let (width, height) = (side(0, self.width), side(2, self.height));
                self.cells = Cells::Grid {
                    width,
                    height,
                    columns: (self.width / width).max(1),
                };
            }
            2 => {
                let rects = data.chunks_exact(16).map(|raw| {
                    let at = |i: usize| i32::from_le_bytes(raw[i..i + 4].try_into().unwrap());
                    [at(0), at(4), at(8), at(12)]
                });
                self.cells = Cells::Rects(rects.collect());
            }
            _ => {}
        }
        Ok(())
    }

    /// The rectangle of a cell (`0x42d5e0`); a missing table entry is empty.
    pub fn cell(&self, cell: u16) -> [i32; 4] {
        let cell = i32::from(cell);
        match &self.cells {
            Cells::Grid {
                width,
                height,
                columns,
            } => [
                width * (cell % columns),
                height * (cell / columns),
                *width,
                *height,
            ],
            Cells::Rects(rects) => rects.get(cell as usize).copied().unwrap_or_default(),
        }
    }
}

/// Changes to surface pixels, in the order the scripts made them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SurfaceOp {
    MapLeader {
        id: i32,
        row: u8,
        index: u8,
    },
    /// Four spark cells for the particle threads.
    Sparks,
    /// Cleared to black with alpha 0.
    Create {
        id: i32,
        width: i32,
        height: i32,
    },
    Free(i32),
    /// `0xRRGGBB`; alpha becomes 0.
    Fill {
        id: i32,
        color: u32,
    },
    /// A picture from one of the program's archives, by its number there: 0 `chara`,
    /// 1 `bg`, 3 `system`.
    Load {
        id: i32,
        archive: i32,
        name: String,
    },
    Move {
        from: i32,
        to: i32,
    },
    /// The screen as it is now goes to [`KEPT_SCREEN`].
    KeepScreen,
    /// `0x42dfd0`: two sine waves over the mask.
    MaskWaves {
        phase: i32,
        wave: i32,
    },
    /// `0x42de30` after the kept mask is restored: values up to `from` become 0, from
    /// `to` on 255, a ramp between.
    MaskRamp {
        from: u32,
        to: u32,
    },
    /// `0x42e1a0` after the kept mask is restored. `randoms` are the 600 pairs of
    /// numbers below 100 and 1024 that kinds 2 and 3 take from the program's random
    /// numbers when `second` is `0xffff`, and empty otherwise.
    MaskStep {
        first: i32,
        second: i32,
        randoms: Vec<(u32, u32)>,
    },
    /// `0x42e5c0`
    MaskSweep(i32),
    /// `0x42d6c0` with a rectangle `x, y, width, height`: `0xRRGGBB`, alpha 0.
    FillRect {
        id: i32,
        rect: [i32; 4],
        color: u32,
    },
    /// `0x42ce40`: a character picture of archive 0 with a colour laid over it. `tint` is
    /// `0xWWRRGGBB`; every pixel whose alpha is not 0 becomes
    /// `(picture · W + colour · (256 − W)) >> 8` per channel and keeps its alpha.
    LoadTinted {
        id: i32,
        name: String,
        tint: u32,
    },
    /// `0x42c680`: a background picture (archive 1). Of a plain 24-bit one the
    /// rectangle `x, y, width, height` is stretched over an 800x600 surface; others
    /// load whole, as [`SurfaceOp::Load`] does.
    LoadPart {
        id: i32,
        name: String,
        rect: [i32; 4],
    },
    /// `0x42dc00`: the rectangle `x, y, width, height` of `from` is drawn over `to`
    /// at `at` by its alpha.
    Blend {
        from: i32,
        rect: [i32; 4],
        to: i32,
        at: [i32; 2],
    },
    /// `0x410e00`: the title of a music track, from the program's table at `0x4468e8`,
    /// in style `0x11` at the top left of the surface.
    TrackTitle {
        id: i32,
        track: i32,
    },
    /// `0x410e70`: the name of a scene, from the program's table at `0x44b0a4`, between
    /// the two halves of `byte_4495c4`, ending at x 750 on the second row, in `style`.
    SceneName {
        id: i32,
        scene: i32,
        style: i32,
    },
}

/// One thread's picture as `0x4282e0` draws it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Sprite {
    pub surface: i32,
    /// `x, y, width, height` in the surface.
    pub source: [i32; 4],
    /// Top left corner on the screen.
    pub at: [i32; 2],
    /// [`field::FLAGS`].
    pub flags: u32,
    /// [`field::KEY`]
    pub key: i32,
    pub parameter: i32,
    pub second_parameter: i32,
    pub third_parameter: i32,
}

/// The program's quarter-wave table: `sin(i·π/2048)` in 16.16, truncated, and 0 after
/// it. Checked against all 1024 entries of *Ever17*'s table at `0x43b170`.
fn table(index: u32) -> i32 {
    if index >= 1024 {
        return 0;
    }
    ((f64::from(index) * std::f64::consts::PI / 2048.0).sin() * 65536.0) as i32
}

/// `0x402440`: sine of a 16-bit turn, 16.16.
pub fn sin(angle: i32) -> i32 {
    let at = ((angle.wrapping_add(8) as u32) >> 4) & 0xfff;
    match at & 0xc00 {
        0 => table(at),
        0x400 if 2048 - at >= 0x400 => 0x10000,
        0x400 => table(2048 - at),
        0x800 => -table(at - 2048),
        _ if 4096 - at >= 0x400 => -0x10000,
        _ => -table(4096 - at),
    }
}

/// `0x4024e0`: cosine of a 16-bit turn, 16.16.
pub fn cos(angle: i32) -> i32 {
    let at = ((angle.wrapping_add(8) as u32) >> 4) & 0xfff;
    match at & 0xc00 {
        0 if at == 0 => 0x10000,
        0 => table(1024 - at),
        0x400 => -table(at - 1024),
        0x800 if 3072 - at >= 0x400 => -0x10000,
        0x800 => -table(3072 - at),
        _ => table(at - 3072),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn waves_match_the_program() {
        assert_eq!(sin(0), 0);
        assert_eq!(sin(0x4000), 0x10000);
        assert_eq!(cos(0), 0x10000);
        assert_eq!(cos(0x8000), -0x10000);
        assert_eq!(sin(16), 100);
        assert_eq!(sin(0x8000 + 16), -100);
    }

    #[test]
    fn cells_follow_the_layouts() {
        let mut surface = Surface::new(300, 100);
        surface.set_cells(1, &[100, 0, 50, 0]).unwrap();
        assert_eq!(surface.cell(4), [100, 50, 100, 50]);
        surface
            .set_cells(2, &[1, 0, 0, 0, 2, 0, 0, 0, 3, 0, 0, 0, 4, 0, 0, 0])
            .unwrap();
        assert_eq!(surface.cell(0), [1, 2, 3, 4]);
        assert_eq!(surface.cell(1), [0; 4]);
    }
}
