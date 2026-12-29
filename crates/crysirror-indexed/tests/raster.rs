// SPDX-License-Identifier: GPL-2.0-or-later
use crysirror_indexed::raster::{Image, Rect, clip_copy, from565, mosaic, smear, to565, veil};

#[test]
fn overlapping_copies_match_a_frozen_source_in_every_direction() {
    let mut original = Image::new(5, 4, 0);
    for (i, p) in original.px.iter_mut().enumerate() {
        *p = if i % 3 == 1 { 0x10000 } else { i as u32 };
    }
    for key in [None, Some(0x10000)] {
        for r in [
            original.bounds(),
            Rect::new(1, 1, 3, 2),
            Rect::new(-1, -2, 7, 7),
        ] {
            for dx in -6..=6 {
                for dy in -5..=5 {
                    let mut expected = original.clone();
                    for y in 0..r.h {
                        for x in 0..r.w {
                            if original.bounds().contains(r.x + x, r.y + y)
                                && original.bounds().contains(dx + x, dy + y)
                            {
                                let p = original.get(r.x + x, r.y + y);
                                if Some(p) != key {
                                    expected.px[((dy + y) * original.w + dx + x) as usize] = p;
                                }
                            }
                        }
                    }
                    let mut moved = original.clone();
                    moved.copy_within(r, dx, dy, key);
                    assert_eq!(moved.px, expected.px, "{key:?} {r:?} -> {dx},{dy}");
                }
            }
        }
    }
}

#[test]
fn clipping_never_wraps_distant_coordinates() {
    let b = Rect::new(0, 0, 3, 2);
    for x in [i32::MIN, i32::MAX] {
        let far = Rect::new(x, x, i32::MAX, i32::MAX);
        assert!(far.clip(b).is_empty());
        assert_eq!(clip_copy(far, 0, 0, b, b), None);
        assert_eq!(clip_copy(b, x, x, b, b), None);
    }
    let mut image = Image::new(3, 2, 1);
    image.fill_disc(-i32::MAX, -i32::MAX, i32::MAX, 7);
    assert_eq!(image.px, [7; 6]);
}

#[test]
fn disc_matches_the_half_column_sample_grid_through_clipping() {
    for radius in 1..=32 {
        let mut image = Image::new(19, 17, 0);
        let (left, top) = (7 - radius, 11 - radius);
        image.fill_disc(left, top, radius, 4);
        for y in 0..image.h {
            for x in 0..image.w {
                let dx = 2 * (x - 7) + 1;
                let dy = 2 * (y - 11);
                let inside = dx * dx + dy * dy <= 4 * radius * radius;
                assert_eq!(image.get(x, y) == 4, inside, "r={radius} ({x},{y})");
            }
        }
    }
}

#[test]
fn raw_flood_keeps_separated_components_and_reports_the_bounds() {
    let mut image = Image::new(6, 5, 34);
    image.line(2, 4, 2, 0, 35);
    assert_eq!(image.flood(0, 1, 9), Rect::new(0, 0, 2, 5));
    assert!(image.flood(-1, 1, 4).is_empty());
    assert!(image.flood(1, 1, 9).is_empty());
    for y in 0..image.h {
        assert_eq!(image.row(y), [9, 9, 35, 34, 34, 34]);
    }
}

#[test]
fn rgb_conversion_and_blending_preserve_native_precision() {
    for word in 0..=65535 {
        assert_eq!(to565(from565(word)), word);
    }
    let mut dst = Image::new(2, 1, 0xff00_00ff);
    let src = Image::new(1, 1, 0x80ff_0000);
    dst.blend(&src, src.bounds(), 0, 0, 255);
    assert_eq!(dst.get(0, 0), 0xff80_007f);
    dst.add(&src, src.bounds(), 1, 0, u32::MAX);
    assert_eq!(dst.get(1, 0), 0xffff_00ff);
    veil(&mut dst, Rect::new(-1, 0, 2, 1), 0, 255);
    assert_eq!(dst.px, [0xff00_0000, 0xffff_00ff]);
}

#[test]
fn mosaic_keeps_sample_phase_when_clipped_and_smear_clamps_to_edges() {
    let mut src = Image::new(6, 4, 0);
    for (i, p) in src.px.iter_mut().enumerate() {
        *p = 0xff00_0000 + i as u32 * 2;
    }
    let mut full = Image::new(6, 4, 0);
    let mut cropped = Image::new(4, 3, 0);
    mosaic(&mut full, &src, src.bounds(), 2., 255);
    mosaic(&mut cropped, &src, Rect::new(-2, -1, 6, 4), 2., 255);
    assert_eq!(cropped.px, full.part(Rect::new(2, 1, 4, 3)).px);
    // Centring the 2x2 grid over a six-column source leaves a half
    // block at each horizontal edge, with full blocks vertically.
    assert_eq!(full.get(0, 0), src.get(0, 1));
    assert_eq!(full.get(1, 0), src.get(2, 1));
    let horizontal = smear(&src, 2, false);
    let vertical = smear(&src, 2, true);
    assert_eq!(horizontal.get(0, 0), 0xff00_0001);
    assert_eq!(vertical.get(0, 0), 0xff00_0006);
    assert_eq!(vertical.get(5, 3), 0xff00_0028);
}

#[test]
fn shadow_plane_copy_ignores_an_incomplete_row() {
    use crysirror_indexed::raster::copy_plane_within;
    let mut alpha = [1u8, 2, 3, 4, 5, 6, 7, 8, 9, 10];
    copy_plane_within(&mut alpha, 3, Rect::new(0, 0, 3, 3), 0, 1, None);
    assert_eq!(alpha, [1, 2, 3, 1, 2, 3, 4, 5, 6, 10]);
    copy_plane_within(&mut alpha, 3, Rect::new(0, 1, 2, 2), 1, 0, Some(2));
    assert_eq!(alpha, [1, 1, 3, 1, 4, 5, 4, 5, 6, 10]);
}
