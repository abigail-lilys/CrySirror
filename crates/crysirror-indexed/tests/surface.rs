use crysirror_indexed::{Area, Coverage, Sheet};

#[test]
fn clipped_copies_preserve_destination_and_snapshot_overlaps() {
    let source = Sheet::indexed(0, 0, 3, 1, vec![1, 2, 3], Some(2)).unwrap();
    let mut dest = Sheet::new(0, 0, 5, 1);
    dest.fill(dest.whole(), 9);
    dest.draw(&source, Area::new(-1, 0, 3, 0), 0, 0);
    assert_eq!(dest.px, [9, 1, 9, 3, 9]);
    dest.copy_within(Area::new(-1, 0, 4, 0), 0, 0, None);
    assert_eq!(dest.px, [9, 9, 1, 9, 3]);
    dest.draw_but(&source, source.whole(), -1, 0, None);
    assert_eq!(dest.px, [2, 3, 1, 9, 3]);
    dest.copy_within(Area::new(i32::MIN, 0, i32::MAX, 0), i32::MAX, 0, None);
    assert_eq!(dest.px, [2, 3, 1, 9, 3]);
}

#[test]
fn direct_pixels_survive_copy_and_fade_until_overwritten() {
    let mut pal = [[0; 3]; 256];
    pal[0] = [21, 22, 23];
    let mut s = Sheet::rgb(3, 1, &[1, 2, 3, 4, 5, 6, 7, 8, 9]).unwrap();
    s.copy_within(Area::sized(0, 0, 2, 1), 1, 0, Some(0));
    s.set(0, 0, 0);
    let pixels = |s: &Sheet, fade| s.rgba(&pal, (3, 3), 1, 0, 255, fade).unwrap();
    assert_eq!(pixels(&s, 255), [255; 12]);
    assert_eq!(pixels(&s, 0), [21, 22, 23, 255, 1, 2, 3, 255, 4, 5, 6, 255]);
    s.paint(1, 0, 0, 3);
    assert_eq!(
        pixels(&s, 0),
        [21, 22, 23, 255, 21, 22, 23, 255, 4, 5, 6, 255]
    );
    s.fill(s.whole(), 0);
    assert_eq!(pixels(&s, 0), [21, 22, 23, 255].repeat(3));
}

#[test]
fn coverage_quantizes_indices_and_blends_rgb_without_remapping_the_background() {
    let mut pal = [[0; 3]; 256];
    pal[1] = [210, 140, 70];
    pal[2] = [90, 60, 30];
    let mut run = Coverage::new(&pal, 1);
    for _ in 0..2 {
        assert_eq!(run.blend(0, 31), 0);
        assert_eq!(run.blend(0, 96), 2);
        assert_eq!(run.blend(0, 224), 1);
    }
    let mut s = Sheet::rgb(3, 1, &[7; 9]).unwrap();
    s.coverage(&pal, 1, (-1, 0), (4, 1), &[255, 0, 96, 255]);
    pal[1] = [255; 3];
    assert_eq!(
        s.rgba(&pal, (3, 3), 1, 0, 0, 0).unwrap(),
        [7, 7, 7, 255, 94, 64, 34, 255, 255, 255, 255, 255]
    );
}

#[test]
fn malformed_dimensions_are_rejected_before_allocation() {
    assert!(Sheet::rgb(4097, 1, &[]).is_none());
    assert!(Sheet::rgb(1, 1, &[1, 2]).is_none());
    assert!(Sheet::indexed(0, 0, 1, 1, vec![1, 2], None).is_none());
    let s = Sheet::new(0, 0, 1, 1);
    assert!(s.rgba(&[[0; 3]; 256], (1, i32::MAX), 1, 0, 0, 0).is_none());
}

#[test]
fn every_edge_and_overlap_matches_a_read_only_source() {
    let original = Sheet::indexed(0, 0, 4, 3, (0..12).collect(), None).unwrap();
    for (width, height) in [(1, 1), (3, 2), (8, 7)] {
        for sy in -2..=3 {
            for sx in -2..=4 {
                let area = Area::sized(sx, sy, width, height);
                for dy in -2..=3 {
                    for dx in -2..=4 {
                        for key in [None, Some(5)] {
                            let mut expected = original.clone();
                            for y in 0..height {
                                for x in 0..width {
                                    let (u, v) = (sx + x, sy + y);
                                    let index = original.get(u, v);
                                    if original.whole().has(u, v) && key != Some(index) {
                                        expected.set(dx + x, dy + y, index);
                                    }
                                }
                            }
                            let mut plane = original.clone();
                            plane.copy_within(area, dx, dy, key);
                            assert_eq!(plane, expected, "{area:?} to {dx}, {dy}, key {key:?}");
                        }
                    }
                }
            }
        }
    }
}

#[test]
fn checkerboard_and_bitmap_keep_their_phase_when_clipped() {
    let mut plane = Sheet::new(0, 0, 4, 3);
    plane.checkerboard(Area::new(-1, 0, 3, 1), 4);
    assert_eq!(plane.px, [0, 4, 0, 4, 4, 0, 4, 0, 0, 0, 0, 0]);
    let mut glyph = [0; 32];
    glyph[3] = 0x80;
    plane.bitmap16(&glyph, -6, 1, 16, 7);
    assert_eq!(plane.px, [0, 4, 0, 4, 4, 0, 4, 0, 0, 0, 7, 0]);
}
