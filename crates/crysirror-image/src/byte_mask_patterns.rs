// SPDX-License-Identifier: MPL-2.0
//! Procedural byte masks for wipes, drawn into a plane of bytes (0 shows the old
//! picture, 255 the new one), and the per-row table that some wipes keep.
//!
//! Every function follows one routine of *Ever17* PC (`Ever17PC.exe`) exactly, its
//! integer arithmetic included: `0x42de30` ([`threshold_ramp`]), `0x42dfd0` with
//! `0x42def0` and `0x42df60` ([`twin_waves`]), `0x42e1a0` ([`column_steps`],
//! [`RowTable::start_falling`], [`RowTable::fall`]) and `0x42e5c0`
//! ([`RowTable::sweep`]). That program's planes are 800 by 600; these take any size and
//! leave out what falls outside.

use anyhow::{Result, ensure};

/// A plane of bytes, rows top to bottom.
#[derive(Debug)]
pub struct Plane<'a> {
    pub bytes: &'a mut [u8],
    pub stride: usize,
    pub width: usize,
    pub height: usize,
}

impl Plane<'_> {
    fn check(&self) -> Result<()> {
        let need = self.height.checked_sub(1).map_or(Some(0), |rows| {
            rows.checked_mul(self.stride)?.checked_add(self.width)
        });
        ensure!(
            self.stride >= self.width && need.is_some_and(|need| need <= self.bytes.len()),
            "byte plane {}x{} with stride {} over {} bytes",
            self.width,
            self.height,
            self.stride,
            self.bytes.len()
        );
        Ok(())
    }

    fn row(&mut self, y: usize) -> &mut [u8] {
        &mut self.bytes[y * self.stride..][..self.width]
    }

    fn put(&mut self, x: i64, y: usize, value: u8) {
        if (0..self.width as i64).contains(&x) && y < self.height {
            self.row(y)[x as usize] = value;
        }
    }
}

/// Every byte `v` becomes 0 up to `from`, 255 from `to` on, and in between the running
/// sum of `255 / (to − from)` per step, at most 255. Comparisons and the division are
/// unsigned, as in the program.
pub fn threshold_ramp(mut plane: Plane, from: u32, to: u32) -> Result<()> {
    plane.check()?;
    let step = if to == from {
        255
    } else {
        255 / to.wrapping_sub(from)
    };
    let mut table = [0u8; 256];
    let mut sum = 0u32;
    for (value, out) in (0u32..).zip(&mut table) {
        *out = if value <= from {
            0
        } else if value >= to {
            255
        } else {
            sum = (sum + step).min(255);
            sum as u8
        };
    }
    for y in 0..plane.height {
        for byte in plane.row(y) {
            *byte = table[usize::from(*byte)];
        }
    }
    Ok(())
}

/// `0x42def0`: from `edge + 63` leftwards the bytes rise by 2, 4, … 254 over 127 places
/// (adding, at most 255); from there to the left edge they are 255.
fn left_band(row: &mut [u8], edge: i32) {
    let start = i64::from(edge) + 63;
    let width = row.len() as i64;
    let mut add = 2u32;
    for i in (1..=127i64).rev() {
        let at = i + start;
        if (0..width).contains(&at) {
            let byte = &mut row[at as usize];
            *byte = (u32::from(*byte) + add).min(255) as u8;
        }
        add += 2;
    }
    for at in (0..=start.min(width - 1)).rev() {
        row[at as usize] = 255;
    }
}

/// `0x42df60`: the mirror of [`left_band`], rising over 128 places from `edge − 64`
/// and 255 from there to the right edge.
fn right_band(row: &mut [u8], edge: i32) {
    let start = i64::from(edge) - 64;
    let width = row.len() as i64;
    let mut add = 2u32;
    for i in 0..128i64 {
        let at = i + start;
        if (0..width).contains(&at) {
            let byte = &mut row[at as usize];
            *byte = (u32::from(*byte) + add).min(255) as u8;
        }
        add += 2;
    }
    for at in (start + 128).max(0)..width {
        row[at as usize] = 255;
    }
}

/// Clears the plane and draws two wavy edges closing in from left and right; `phase`
/// moves both toward the middle and `wave` shifts their ripples. `sin` and `cos` take a
/// 16-bit turn and give 16.16 values (the program's own table functions).
pub fn twin_waves(
    mut plane: Plane,
    phase: i32,
    wave: i32,
    sin: &dyn Fn(i32) -> i32,
    cos: &dyn Fn(i32) -> i32,
) -> Result<()> {
    plane.check()?;
    for y in 0..plane.height {
        plane.row(y).fill(0);
    }
    let mut ripple = wave;
    let (mut slow, mut fast) = (36864i32, 0i32);
    for y in 0..plane.height {
        let centre = (phase.wrapping_add(306) << 16).wrapping_add(800i32.wrapping_mul(sin(slow)));
        slow = slow.wrapping_add(41);
        let size =
            (20i32.wrapping_mul(cos(ripple).wrapping_add(0x40000)) >> 16).wrapping_mul(cos(fast));
        ripple = ripple.wrapping_add(768);
        fast = fast.wrapping_add(1024);
        left_band(plane.row(y), centre.wrapping_add(size) >> 16);
    }
    let (mut slow, mut fast) = (6144i32, 0i32);
    for y in 0..plane.height {
        let centre =
            (356i32.wrapping_sub(phase) << 16).wrapping_add(800i32.wrapping_mul(sin(slow)));
        slow = slow.wrapping_add(41);
        let size =
            (20i32.wrapping_mul(sin(ripple).wrapping_add(0x40000)) >> 16).wrapping_mul(sin(fast));
        ripple = ripple.wrapping_add(768);
        fast = fast.wrapping_add(1024);
        right_band(plane.row(y), centre.wrapping_add(size) >> 16);
    }
    Ok(())
}

/// Clears the plane and fills whole columns in bands of 32 that open one column per
/// step for `count` steps: the last ten steps fade from 255 down, earlier ones are 255.
/// `mirrored` counts columns from the right edge.
pub fn column_steps(mut plane: Plane, mirrored: bool, count: i32) -> Result<()> {
    plane.check()?;
    for y in 0..plane.height {
        plane.row(y).fill(0);
    }
    let width = plane.width as i64;
    for step in 0..count.max(0) {
        let value = if count - 10 <= step {
            (255 * (count - step) / 10) as u8
        } else {
            255
        };
        let (mut band, mut column) = (0i64, i64::from(step));
        while band < width {
            if band <= column && column <= band + 31 {
                let x = if mirrored { width - 1 - column } else { column };
                for y in 0..plane.height {
                    plane.put(x, y, value);
                }
            }
            band += 32;
            column += 31;
        }
    }
    Ok(())
}

/// One 16.16 number per row, which [`RowTable::sweep`] uses as an opacity and
/// [`RowTable::fall`] as an edge, with the edges' speed and its growth.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RowTable {
    pub rows: Vec<i32>,
    speed: Vec<i32>,
    growth: Vec<i32>,
}

impl RowTable {
    pub fn new(rows: usize) -> Self {
        Self {
            rows: vec![0; rows],
            speed: vec![0; rows],
            growth: vec![0; rows],
        }
    }

    /// Opacities that open in bands of 20 rows, one row per step for `count` steps;
    /// the last twenty steps fade from 255 down.
    pub fn sweep(&mut self, count: i32) {
        self.rows.fill(0);
        let len = self.rows.len() as i64;
        for step in 0..count.max(0) {
            let value = if count - 20 <= step {
                255 * (count - step) / 20
            } else {
                255
            };
            let (mut band, mut row) = (0i64, i64::from(step));
            while band < len {
                if band <= row && row <= band + 19 && row < len {
                    self.rows[row as usize] = value;
                }
                band += 20;
                row += 19;
            }
        }
    }

    /// Edges that start past the right side, `(lag, growth)` per row from random numbers
    /// below 100 and 1024: the edge is at `width + lag`, moves by `(100 − lag) / 10` and
    /// speeds up by `growth / 256 + (150 − lag) / 10` columns each step.
    pub fn start_falling(&mut self, width: i32, randoms: &[(u32, u32)]) -> Result<()> {
        ensure!(
            randoms.len() == self.rows.len(),
            "falling rows need {} random pairs, not {}",
            self.rows.len(),
            randoms.len()
        );
        for (at, &(lag, growth)) in randoms.iter().enumerate() {
            let lag = lag as i32;
            self.rows[at] = width.wrapping_add(lag) << 16;
            self.speed[at] = ((100 - lag) << 16) / 10;
            self.growth[at] = ((growth as i32) << 8).wrapping_add(((150 - lag) << 16) / 10);
        }
        Ok(())
    }

    /// Each row of the plane, from its edge to the right side, rises by 2 per column
    /// from what its distance past the left side gives, at most 255; then the edges move.
    /// `mirrored` counts columns from the right.
    pub fn fall(&mut self, mut plane: Plane, mirrored: bool) -> Result<()> {
        plane.check()?;
        let width = plane.width as i64;
        for at in 0..self.rows.len() {
            let start = i64::from(self.rows[at] >> 16);
            // Columns left of the screen count up by one each.
            let mut value = (-start).max(0);
            for column in start.max(0)..width {
                value = value.min(255);
                let x = if mirrored { width - 1 - column } else { column };
                plane.put(x, at, value as u8);
                value += 2;
            }
            let speed = self.speed[at];
            self.rows[at] = self.rows[at].wrapping_sub(speed);
            self.speed[at] = speed.wrapping_add(self.growth[at]);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plane(bytes: &mut [u8], width: usize) -> Plane<'_> {
        let height = bytes.len() / width;
        Plane {
            bytes,
            stride: width,
            width,
            height,
        }
    }

    #[test]
    fn ramp_maps_through_its_table() {
        let mut bytes: Vec<u8> = (0..=255).collect();
        threshold_ramp(plane(&mut bytes, 256), 10, 15).unwrap();
        assert_eq!(&bytes[9..17], &[0, 0, 51, 102, 153, 204, 255, 255]);
        let mut bytes = [0, 5, 200];
        threshold_ramp(plane(&mut bytes, 3), 20, 10).unwrap();
        assert_eq!(bytes, [0, 0, 255]);
    }

    #[test]
    fn bands_rise_toward_their_filled_side() {
        let mut row = [0u8; 300];
        left_band(&mut row, 0);
        assert_eq!(row[63], 255);
        assert_eq!(row[64], 254);
        assert_eq!(row[190], 2);
        assert_eq!(row[191], 0);
        let mut row = [0u8; 300];
        right_band(&mut row, 100);
        assert_eq!(row[35], 0);
        assert_eq!(row[36], 2);
        assert_eq!(row[163], 256u32.min(255) as u8);
        assert_eq!(row[164], 255);
        assert_eq!(row[299], 255);
    }

    #[test]
    fn steps_open_columns_in_bands() {
        let mut bytes = [9u8; 64 * 2];
        column_steps(plane(&mut bytes, 64), false, 2).unwrap();
        // Step 0 opens column 0, step 1 columns 1 and 32; both are in the last ten.
        assert_eq!(&bytes[..3], &[51, 25, 0]);
        assert_eq!(&bytes[31..34], &[0, 25, 0]);
        assert_eq!(bytes[64], 51);
        let mut bytes = [0u8; 64];
        column_steps(plane(&mut bytes, 64), true, 1).unwrap();
        assert_eq!(bytes[63], 25);
    }

    #[test]
    fn rows_sweep_and_fall() {
        let mut table = RowTable::new(40);
        table.sweep(1);
        assert_eq!(table.rows[0], 12);
        assert_eq!(table.rows[19], 0);
        assert_eq!(table.rows[20], 0);
        table.sweep(21);
        assert_eq!(table.rows[0], 255);
        assert_eq!(table.rows[20], 255);
        assert_eq!(table.rows[39], 12);

        let mut table = RowTable::new(1);
        table.start_falling(10, &[(0, 0)]).unwrap();
        assert_eq!(table.rows[0], 10 << 16);
        let mut bytes = [0u8; 10];
        table.fall(plane(&mut bytes, 10), false).unwrap();
        assert_eq!(bytes, [0; 10]);
        assert_eq!(table.rows[0], (10 << 16) - (100 << 16) / 10);
        table.rows[0] = -2 << 16;
        table.fall(plane(&mut bytes, 10), false).unwrap();
        assert_eq!(&bytes[..3], &[2, 4, 6]);
        assert!(table.start_falling(10, &[]).is_err());
    }
}
