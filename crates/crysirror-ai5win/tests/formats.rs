//! Pictures of every kind, written here.

mod common;

use common::pack;
use crysirror_ai5win::formats::picture::{Kind, Picture, Pixels, decode};

fn direct(p: &Picture) -> &[u32] {
    match &p.pixels {
        Pixels::Direct(px) => px,
        Pixels::Indexed(..) => panic!("no true colour"),
    }
}
fn read(name: &str, data: &[u8]) -> Picture {
    decode(Kind::of(name, data).expect("a known kind"), data, false).expect("a whole picture")
}
fn words(list: &[u16]) -> Vec<u8> {
    list.iter().flat_map(|v| v.to_le_bytes()).collect()
}
/// Bits as text, from the top of each byte or from the bottom.
fn bits(text: &str, low_first: bool) -> Vec<u8> {
    let all: Vec<u8> = text
        .bytes()
        .filter(|b| *b != b' ')
        .map(|b| b - b'0')
        .collect();
    let place = |i: usize| if low_first { i } else { 7 - i };
    let byte = |c: &[u8]| c.iter().enumerate().fold(0, |n, (i, b)| n | b << place(i));
    all.chunks(8).map(byte).collect()
}
/// Two rows of four pixels, from the bottom up: blue, green and red.
fn colors() -> Vec<u8> {
    (0..24u8).map(|i| i * 10).collect()
}
fn check_colors(p: &Picture, alpha: u32) {
    let px = direct(p);
    assert_eq!((p.w, p.h, px.len()), (4, 2, 8));
    assert_eq!(px[4], alpha << 24 | 0x14_0a00);
    assert_eq!(px[0], alpha << 24 | 0x8c_8278);
}

#[test]
fn packed_colors() {
    let mut data = b"G24n".to_vec();
    data.extend(words(&[3, 5, 4, 2, 0, 0, 0, 0]));
    data.extend(pack(&colors()));
    let p = read("a.gcc", &data);
    assert_eq!((p.x, p.y, p.alpha), (3, 5, false));
    check_colors(&p, 255);
}

#[test]
fn sorted_colors_with_runs() {
    // The last column of the sorted rotations, and the row of the text.
    let text = colors();
    let n = text.len();
    let mut rows: Vec<usize> = (0..n).collect();
    rows.sort_by_key(|&r| (0..n).map(|i| text[(r + i) % n]).collect::<Vec<_>>());
    let start = rows.iter().position(|&r| r == 0).unwrap() as u16;
    let mut chunk = start.to_le_bytes().to_vec();
    chunk.extend(rows.iter().map(|&r| text[(r + n - 1) % n]));
    // Every byte is new, so each is written out: three clear bits.
    let control = bits(&format!("1{}", "000".repeat(chunk.len())), true);
    let mut data = b"R24n".to_vec();
    data.extend(words(&[0, 0, 4, 2, 0, 0]));
    data.extend((control.len() as u32).to_le_bytes());
    data.extend(control);
    data.extend(chunk);
    check_colors(&read("a.gcc", &data), 255);

    // One pixel, then a run of seven: the count is 7, two zeros and then 111.
    let control = bits("0 0 1 00111", true);
    let mut data = b"R24n".to_vec();
    data.extend(words(&[0, 0, 4, 2, 0, 0]));
    data.extend((control.len() as u32).to_le_bytes());
    data.extend(control);
    data.extend([1, 2, 3, 9, 8, 7]);
    let p = read("a.gcc", &data);
    assert_eq!(direct(&p)[4..6], [0xff03_0201, 0xff07_0809]);
    assert!(direct(&p)[..4].iter().all(|&c| c == 0xff07_0809));
}

#[test]
fn a_mask_of_the_whole_screen() {
    // The picture stands at 1, 1 on a screen of 6 by 4.
    let color = pack(&colors());
    let mut data = b"G24m".to_vec();
    data.extend(words(&[1, 1, 4, 2]));
    data.extend((color.len() as u32).to_le_bytes());
    data.extend([0; 8]);
    data.extend(words(&[6, 4]));
    let control = [0u8; 3];
    data.extend((control.len() as u32).to_le_bytes());
    data.extend(color);
    data.extend(control);
    data.extend((0..24u8).map(|i| 100 + i));
    let p = read("a.gcc", &data);
    // Its first pixel is on the third row of the screen, counted from below.
    let alpha: Vec<u32> = direct(&p).iter().map(|c| c >> 24).collect();
    assert_eq!(alpha, [113, 114, 115, 116, 107, 108, 109, 110]);
    assert!(p.alpha);
}

#[test]
fn high_colors_with_copies() {
    let mut data = b"R15m".to_vec();
    data.extend(words(&[2, 0, 8, 2, 0]));
    // Red, the left neighbour, then a copy of six from one to the left. The
    // second row copies the row above as a whole.
    let row = "0 111110000000000 10 000000 11 10 000 011 01";
    let line = format!("{row} 11 11 1000 0 1 1 0 0 0 0");
    let color = bits(&line, false);
    data.extend((18 + color.len() as u32).to_le_bytes());
    data.extend(color);
    // All of the mask is a literal 8, which is a quarter of 32.
    data.extend(bits(&"1 00001000".repeat(16), false));
    let p = read("a.gpr", &data);
    assert_eq!((p.x, p.w, p.h), (2, 8, 2));
    assert!(
        direct(&p)[..8].iter().all(|&c| c == 0xbff8_0000),
        "{:x?}",
        direct(&p)
    );
}

#[test]
fn separate_places_for_color_and_mask() {
    let mut data = b"MMO ".to_vec();
    let put = |d: &mut Vec<u8>, v: &[u32]| v.iter().for_each(|v| d.extend(v.to_le_bytes()));
    // A colour area of 2 by 1 at 10, 10, and a mask of 1 by 2 at 11, 9.
    put(&mut data, &[10, 10, 12, 11, 11, 9, 12, 11]);
    let color = pack(&[1, 2, 3, 1, 1, 1]);
    put(&mut data, &[color.len() as u32]);
    data.extend(color);
    data.extend(pack(&[80, 90]));
    let p = read("a.mmo", &data);
    assert_eq!((p.x, p.y, p.w, p.h), (10, 9, 2, 2));
    // Without a mask a pixel is clear, and differences add up to the right.
    assert_eq!(direct(&p), [0, 90 << 24, 0x03_0201, 80 << 24 | 0x04_0302]);
}

#[test]
fn differences_from_the_top_row_down() {
    let mut data = b"AKB ".to_vec();
    data.extend([0; 12]);
    data.extend([0u8; 8]);
    data.extend([2, 0, 0, 0, 2, 0, 0, 0]);
    // The last row comes first in the file.
    data.extend(pack(&[1, 1, 1, 0, 1, 1, 1, 0, 10, 20, 30, 255, 1, 1, 1, 0]));
    let p = read("a.akb", &data);
    assert_eq!(
        direct(&p),
        [0xff1e_140a, 0xff1f_150b, 0xff1f_150b, 0xff20_160c]
    );
    assert!(p.alpha);
}

#[test]
fn broken_pictures_are_refused() {
    for name in ["a.gp4", "a.gp8", "a.gpx", "a.g16", "a.g24", "a.g32"] {
        for size in [4, 9, 40, 1100] {
            let data = vec![0x7f; size];
            let kind = Kind::of(name, &data).unwrap();
            assert!(decode(kind, &data, false).is_err(), "{name} {size}");
        }
    }
    for magic in [b"R24m", b"G24m", b"R15m", b"R15n", b"AKB ", b"MMO "] {
        for fill in [0, 1, 0xff] {
            let data = [magic.to_vec(), vec![fill; 90]].concat();
            let kind = Kind::of("a", &data).unwrap();
            let _ = decode(kind, &data, false);
        }
    }
}

#[test]
fn akb_header_only_fills_the_canvas_and_checks_dimensions() {
    let mut data = [0u8; 32];
    data[..8].copy_from_slice(b"AKB \x02\x00\x01\x00");
    data[12..16].copy_from_slice(&[1, 2, 3, 4]);
    assert_eq!(direct(&read("solid.akb", &data)), [0x04030201; 2]);
    data[11] = 0x40;
    assert_eq!(direct(&read("solid.akb", &data)), [0xff030201; 2]);
    data[4] = 0;
    assert!(decode(Kind::Akb, &data, false).is_err());
}
