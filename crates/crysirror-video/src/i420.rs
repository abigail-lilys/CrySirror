// SPDX-License-Identifier: MPL-2.0
//! BT.601 studio-range planar 4:2:0 to RGBA8.
use anyhow::{Result, ensure};

pub(crate) fn rgba(
    width: u32,
    height: u32,
    planes: [&[u8]; 3],
    strides: [usize; 2],
) -> Result<Vec<u8>> {
    let (w, h) = (width as usize, height as usize);
    let mut out = vec![0u8; crysirror_image::rgba_len(width, height)?];
    let (cw, ch) = (w.div_ceil(2), h.div_ceil(2));
    ensure!(strides[0] >= w && strides[1] >= cw, "short I420 stride");
    for (plane, stride, rows, cols) in [
        (planes[0], strides[0], h, w),
        (planes[1], strides[1], ch, cw),
        (planes[2], strides[1], ch, cw),
    ] {
        ensure!(
            rows.checked_sub(1)
                .and_then(|n| n.checked_mul(stride))
                .and_then(|n| n.checked_add(cols))
                .is_some_and(|n| n <= plane.len()),
            "short I420 plane"
        );
    }
    for y in 0..h {
        let yr = &planes[0][y * strides[0]..];
        let ur = &planes[1][(y / 2) * strides[1]..];
        let vr = &planes[2][(y / 2) * strides[1]..];
        let row = &mut out[y * w * 4..(y + 1) * w * 4];
        for x in 0..w {
            let c = (i32::from(yr[x]) - 16) * 298;
            let d = i32::from(ur[x / 2]) - 128;
            let e = i32::from(vr[x / 2]) - 128;
            let px = &mut row[x * 4..x * 4 + 4];
            px[0] = ((c + 409 * e + 128) >> 8).clamp(0, 255) as u8;
            px[1] = ((c - 100 * d - 208 * e + 128) >> 8).clamp(0, 255) as u8;
            px[2] = ((c + 516 * d + 128) >> 8).clamp(0, 255) as u8;
            px[3] = 255;
        }
    }
    Ok(out)
}
