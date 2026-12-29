// SPDX-License-Identifier: MPL-2.0
//! Ever17's map in 0x4266d0, 0x426930 and system.scr blocks 783–810.
use crate::prt::Image;
use anyhow::{Context, Result};
use crysirror_image::{ImageSurface, integer_lines::IntegerLine};

// 0x44d280. Point 19 in the first row has a caption but no leader.
const LOCATIONS: [[i32; 2]; 20] = [
    [465, 368],
    [376, 511],
    [456, 402],
    [517, 247],
    [665, 316],
    [626, 403],
    [461, 542],
    [648, 263],
    [547, 318],
    [377, 375],
    [467, 503],
    [547, 490],
    [370, 512],
    [353, 402],
    [646, 228],
    [552, 503],
    [485, 375],
    [551, 457],
    [245, 460],
    [541, 91],
];

pub(crate) fn location(index: i32) -> Result<[i32; 2]> {
    LOCATIONS
        .get(index as usize)
        .copied()
        .with_context(|| format!("KID map location {index}"))
}

pub(crate) fn rows(memory: &[i32]) -> impl Iterator<Item = (u8, u8)> + '_ {
    [583, 587].into_iter().enumerate().filter_map(|(row, at)| {
        let index = memory.get(at)?.checked_sub(0x440000)?;
        location(index).ok().map(|_| (row as u8, index as u8))
    })
}

pub(crate) fn leader(row: u8, index: u8) -> Result<Image> {
    let y = 168 + 56 * i32::from(row);
    let end = location(index.into())?;
    let mut lines = Vec::new();
    // 0x42d7b0 selects a two-pixel pen.
    for shift in [-1, 0] {
        let [x1, y1] = end;
        let [dx, dy] = if (y1 - y).abs() > (x1 - 364).abs() {
            [shift, 0]
        } else {
            [0, shift]
        };
        for (from, to) in [
            ([64, y + shift], [364, y + shift]),
            ([364 + dx, y + dy], [x1 + dx, y1 + dy]),
        ] {
            lines.push(IntegerLine {
                from,
                to,
                color: [200, 200, 200, 255],
            });
        }
    }
    let canvas = ImageSurface {
        width: 800,
        height: 600,
        rgba: vec![0; 800 * 600 * 4],
    };
    let image = canvas.integer_lines(&lines, &|| Ok(()))?;
    Ok(Image {
        width: 800,
        height: 600,
        offset: [0; 2],
        base_width: 800,
        has_alpha: true,
        rgba: image.rgba,
    })
}
