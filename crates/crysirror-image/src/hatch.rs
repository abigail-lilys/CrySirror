// SPDX-License-Identifier: MPL-2.0
//! Device-aligned two-colour tiles, indexed by GDI+ HatchStyle.
use crysirror_core::vector_scene::VectorHatch;

/// Percentage styles distribute coverage with an ordered 8x8 threshold.
/// Decorative styles use a repeating eight-pixel motif.
pub fn hatch_style(index: i64) -> Option<VectorHatch> {
    use VectorHatch::*;
    let style = match index {
        0 => Horizontal,
        1 => Vertical,
        2 => ForwardDiagonal,
        3 => BackwardDiagonal,
        4 => Cross,
        5 => DiagonalCross,
        6..=17 => {
            let percent = [5, 10, 20, 25, 30, 40, 50, 60, 70, 75, 80, 90][index as usize - 6];
            let coverage = (percent * 64 + 50) / 100;
            tile(|x, y| {
                let mut threshold = 0;
                for bit in 0..3 {
                    threshold = threshold * 4 + (((x ^ y) >> bit) & 1) * 2 + ((y >> bit) & 1);
                }
                threshold < coverage
            })
        }
        18..=23 => tile(|x, y| {
            let phase = if index % 2 == 0 {
                (8 + x - y) % 8
            } else {
                (x + y) % 8
            };
            match index {
                18 | 19 => phase % 4 == 0,
                20 | 21 => phase % 4 < 2,
                _ => phase < 3,
            }
        }),
        24..=29 => tile(|x, y| {
            let v = if index % 2 == 0 { x } else { y };
            match index {
                24 | 25 => v % 4 == 0,
                26 | 27 => v % 2 == 0,
                _ => v % 4 != 0,
            }
        }),
        30 | 31 => tile(|x, y| {
            (x + if index == 30 { 8 - y } else { y }) % 4 == 0 && (x + y / 4 * 2) % 4 < 2
        }),
        32 => tile(|x, y| y % 4 == 0 && (x + y) % 8 < 4),
        33 => tile(|x, y| x % 4 == 0 && (x + y) % 8 < 4),
        34 => Pattern([0x80, 0x04, 0x20, 0x01, 0x10, 0x40, 0x02, 0x08]),
        35 => Pattern([0x03, 0x33, 0x30, 0, 0xc0, 0xcc, 0x0c, 0]),
        36 => tile(|x, y| y % 4 == x.min(8 - x) % 4),
        37 => Pattern([0x03, 0x84, 0x78, 0, 0x03, 0x84, 0x78, 0]),
        38 => tile(|x, y| (x + y) % 4 == 0 || (8 + x - y) % 8 == 0 && x < 4),
        39 => tile(|x, y| y % 4 == 0 || x == y / 4 * 4),
        40 => Pattern([0x11, 0x2a, 0x44, 0x8a, 0x11, 0xa8, 0x44, 0xa2]),
        41 => Pattern([0xaa, 0x55, 0xaa, 0x55, 0xf0, 0xf0, 0xf0, 0xf0]),
        42 => Pattern([0x80, 0x40, 0x80, 0, 0x02, 0x04, 0x02, 0]),
        43 => tile(|x, y| x % 4 == 0 && y % 2 == 0 || y % 4 == 0 && x % 2 == 0),
        44 => tile(|x, y| x % 2 == 0 && ((x + y) % 8 == 0 || x == y)),
        45 => Pattern([0x03, 0x04, 0x08, 0xf0, 0x30, 0x40, 0x80, 0x0f]),
        46 => tile(|x, y| (x + y) % 4 < 2 || (8 + x - y) % 4 == 0),
        47 => Pattern([0xee, 0x99, 0xbb, 0xee, 0xee, 0x99, 0xbb, 0xee]),
        48 => tile(|x, y| x % 4 == 0 || y % 4 == 0),
        49 => tile(|x, y| (x / 2 + y / 2) % 2 == 0),
        50 => tile(|x, y| (x / 4 + y / 4) % 2 == 0),
        51 => tile(|x, y| x.abs_diff(4) + y.abs_diff(4) == 4),
        52 => tile(|x, y| x.abs_diff(4) + y.abs_diff(4) <= 3),
        _ => return None,
    };
    Some(style)
}
fn tile(on: impl Fn(usize, usize) -> bool) -> VectorHatch {
    VectorHatch::Pattern(std::array::from_fn(|y| {
        (0..8).fold(0, |r, x| r | (u8::from(on(x, y)) << (7 - x)))
    }))
}

#[test]
fn density_and_style_range() {
    let mut last = 0;
    for i in 0..=52 {
        let count = hatch_style(i)
            .unwrap()
            .rows()
            .iter()
            .map(|v| v.count_ones())
            .sum::<u32>();
        assert!((1..64).contains(&count));
        if (6..=17).contains(&i) {
            assert!(count > last);
            last = count;
        }
    }
    assert!(hatch_style(53).is_none());
}
