// SPDX-License-Identifier: MPL-2.0
//! Archives, images, text and function tables from constructed data.
mod common;

use common::{Folder, animation, fnc, kcap, lac, ramp, tga};
use crysirror_leaf::{
    animation::{Animation, Playing},
    archive,
    files::{Place, Store, index},
    font::{self, Sheets},
    functions,
    image::{self, Curves, Image},
    layout, lzss,
    text::{self, Item},
    vm::Value,
};

#[test]
fn lzss_round_trips_and_checks_its_size() {
    let mut data: Vec<u8> = (0..20_000u32).map(|i| ((i * i) >> 7) as u8).collect();
    data.extend([0; 9000]);
    data.extend(b"abcabcabcabc".repeat(50));
    let packed = lzss::pack(&data);
    assert!(packed.len() < data.len());
    assert_eq!(lzss::unpack(&packed, data.len(), 0).unwrap(), data);
    // Data ends where the size says, even inside of a repeat.
    assert_eq!(lzss::unpack(&packed, 25_001, 0).unwrap(), data[..25_001]);
    assert!(lzss::unpack(&packed[..packed.len() / 2], data.len(), 0).is_err());
    assert!(
        lzss::unpack(&packed, usize::MAX, 0).is_err(),
        "no huge allocation"
    );
}

#[test]
fn lzss_starts_in_a_ring_of_zeros() {
    // A copy from a place that nothing was written to, then a literal, then a copy of it.
    let packed = [0b010, 0x00, 0x00, 7, 0xf1, 0xf1];
    assert_eq!(
        lzss::unpack(&packed, 8, 0).unwrap(),
        [0, 0, 0, 7, 7, 7, 7, 7]
    );
}

#[test]
fn archives_list_and_unpack() {
    let long = b"repeat repeat repeat repeat".repeat(9);
    let files = Folder::default()
        .with(
            "grp.pak",
            kcap(&[("A.tga", b"plain", false), ("本体.tga", &long, true)]),
        )
        .with(
            "IC/grp.pak",
            kcap(&[("a.TGA", b"older", false), ("b.tga", b"ic", false)]),
        )
        .with("patch.pak", kcap(&[("c.tga", b"patched", false)]))
        .with("SE.PAK", lac(&[("SE_0001.WAV", b"RIFF")]))
        .with("Grp/D.tga", b"loose".to_vec())
        .with(
            "mv010.pak",
            b"\x30\x26\xb2\x75 a movie of more than sixteen bytes".to_vec(),
        );
    let store = Store::open(Box::new(files)).unwrap();
    let read = |folder: &str, name: &str| store.read(folder, name).unwrap();
    assert_eq!(
        read("grp", "a.tga").unwrap(),
        b"plain",
        "the main archive comes first"
    );
    assert_eq!(read("GRP", "B.TGA").unwrap(), b"ic");
    assert_eq!(read("grp", "本体.tga").unwrap(), long);
    assert_eq!(read("grp", "c.tga").unwrap(), b"patched");
    assert_eq!(read("grp", "d.tga").unwrap(), b"loose");
    assert_eq!(read("se", "se_0001.wav").unwrap(), b"RIFF");
    assert_eq!(read("grp", "none.tga"), None);
    assert!(matches!(
        store.find("grp", "d.tga"),
        Some(Place::Loose("Grp/D.tga"))
    ));
    assert_eq!(store.path("mv010.pak"), Some("mv010.pak"));
    assert_eq!(store.names("grp").len(), 5);
}

#[test]
fn broken_archives_are_errors() {
    let good = kcap(&[("a", b"1234", false)]);
    for cut in [13, 17, 60] {
        let files = Folder::default().with("grp.pak", good[..cut].to_vec());
        assert!(index(&files, "grp.pak").is_err(), "{cut}");
    }
    // The index is whole, but the file is not.
    let files = Folder::default().with("grp.pak", good[..good.len() - 1].to_vec());
    assert!(
        Store::open(Box::new(files))
            .unwrap()
            .read("grp", "a")
            .is_err()
    );
    let mut many = good;
    many[12..16].copy_from_slice(&[0xff; 4]);
    assert!(archive::head(&many).is_err());
    assert_eq!(archive::head(b"RIFF").unwrap(), None);
}

#[test]
fn pictures_with_and_without_a_pixel_size() {
    let color = [10, 20, 30, 40];
    for bits in [0, 32] {
        let image = image::tga(&tga([2, 3], bits, color)).unwrap();
        assert_eq!((image.width, image.height), (2, 3));
        assert!(image.rgba.chunks(4).all(|pixel| pixel == color));
    }
    let image = image::tga(&tga([1, 1], 24, color)).unwrap();
    assert_eq!(image.rgba, [10, 20, 30, 255]);
    assert!(image::tga(&tga([2, 2], 32, color)[..30]).is_err());
    assert!(image::tga(&tga([0, 2], 32, color)).is_err());
}

#[test]
fn pictures_are_turned_and_unpacked() {
    // Two by two, bottom row first, from the right; a run of two and two single pixels.
    let mut file = vec![0, 0, 11, 0, 0, 0, 0, 0, 0, 0, 0, 0, 2, 0, 2, 0, 8, 0x10];
    file.extend([0x81, 5, 1, 7, 9]);
    let grey: Vec<_> = image::tga(&file)
        .unwrap()
        .rgba
        .chunks(4)
        .map(|p| p[0])
        .collect();
    assert_eq!(grey, [9, 7, 5, 5]);
    // A palette with alpha, as the font has it.
    let mut file = vec![0, 1, 1, 0, 0, 2, 0, 32, 0, 0, 0, 0, 2, 0, 1, 0, 8, 0x20];
    file.extend([255, 255, 255, 0, 255, 255, 255, 200, 1, 0]);
    let image = image::tga(&file).unwrap();
    assert_eq!(image.rgba, [255, 255, 255, 200, 255, 255, 255, 0]);
}

#[test]
fn patterns_plain_and_packed() {
    let image = image::bmp(&ramp(5, 2)).unwrap();
    let row: Vec<_> = image.rgba.chunks(4).take(5).map(|p| p[0]).collect();
    assert_eq!(row, [0, 63, 127, 191, 255]);
    let mut packed = ramp(5, 2);
    packed.truncate(54 + 1024);
    packed[30] = 1;
    // The lower row is a run and single values, the upper one starts after a step.
    packed.extend([2, 8, 0, 3, 1, 2, 3, 0, 0, 0, 0, 2, 1, 0, 3, 9, 0, 1]);
    let image = image::bmp(&packed).unwrap();
    let grey: Vec<_> = image.rgba.chunks(4).map(|p| p[0]).collect();
    assert_eq!(grey, [0, 9, 9, 9, 0, 8, 8, 1, 2, 3]);
    packed.truncate(54 + 1024 + 5);
    assert!(image::bmp(&packed).is_err());
}

#[test]
fn curves_follow_each_other() {
    let raise: Vec<u8> = (0..=255u8).map(|value| value.saturating_add(1)).collect();
    let invert: Vec<u8> = (0..=255u8).rev().collect();
    let same: Vec<u8> = (0..=255).collect();
    let all = [&invert[..], &raise, &same, &same, &same].concat();
    let mut image = Image {
        width: 3,
        height: 1,
        rgba: vec![10, 10, 10, 255, 10, 10, 10, 0, 100, 0, 0, 128],
    };
    image.grade(&Curves::parse(&all).unwrap());
    assert_eq!(image.rgba[..8], [244, 245, 245, 255, 10, 10, 10, 0]);
    // Half of the new colour and half of the old one.
    assert_eq!(image.rgba[8], ((154 * 128 + 100 * 127) >> 8) as u8);
    assert!(Curves::parse(&[0; 300]).is_err());
}

#[test]
fn codes_have_the_cells_of_the_original_table() {
    let known = [
        (0x20, 0),
        (0x7d, 93),
        (0xb1, 94),
        (0xffdd, 138),
        (0x8140, 139),
        (0x8141, 140),
        (0x824f, 298),
        (0x829f, 360),
        (0x8740, 677),
        (0x889f, 748),
        (0x897f, 905),
        (0x8bc2, 1350),
        (0x9872, 3727),
        (0x989f, 3728),
        (0xe040, 5145),
        (0xeaa4, 7135),
        (0xf07f, 7199),
        (0xfa40, 7265),
        (0xfc4b, 7654),
    ];
    for (code, cell) in known {
        assert_eq!(font::cell(code), Some(cell), "{code:#x}");
    }
    for code in [0x09, 0x1e, 0x7e, 0x7f, 0x81ad, 0xfc4c] {
        assert_eq!(font::cell(code), None, "{code:#x}");
    }
    // The Chinese edition is off by one near its end.
    let code = |cell: u16| {
        (0x8140..0xfc50)
            .find(|code| font::cell(*code) == Some(cell))
            .unwrap()
    };
    assert_eq!(font::chinese_cell(code(4319)), Some(4319));
    assert_eq!(font::chinese_cell(code(4320)), Some(4308));
    assert_eq!(font::chinese_cell(code(4350)), Some(4349));
    assert_eq!(font::chinese_cell(code(4351)), Some(4351));
}

#[test]
fn letters_are_white_with_dark_edges() {
    let (width, height) = (80 * font::CELL, font::CELL);
    let sheet = |inside: std::ops::Range<u32>| {
        let pixel = |i: u32| {
            let (x, y) = (i % width % font::CELL, i / width);
            [
                255,
                255,
                255,
                if inside.contains(&x) && inside.contains(&y) {
                    255
                } else {
                    0
                },
            ]
        };
        Image {
            width,
            height,
            rgba: (0..width * height).flat_map(pixel).collect(),
        }
    };
    let sheets = Sheets::new(&sheet(10..20), Some(&sheet(8..22))).unwrap();
    let image = sheets.collect(&[3, 5, 7], 2);
    assert_eq!((image.width, image.height), (80, 80));
    let pixel = |x: usize, y: usize| &image.rgba[(y * 80 + x) * 4..][..4];
    assert_eq!(pixel(15, 15), [255, 255, 255, 255]);
    assert_eq!(pixel(8, 15), [0, 0, 0, 255]);
    assert_eq!(pixel(2, 2)[3], 0);
    assert_eq!(pixel(15, 55), [255; 4]);
    assert_eq!(pixel(55, 55)[3], 0, "there is no fourth letter");
    let small = Image {
        width: 10,
        height: 10,
        rgba: vec![0; 400],
    };
    assert!(Sheets::new(&small, None).is_err());
}

fn sjis(text: &str) -> Vec<u8> {
    encoding_rs::SHIFT_JIS.encode(text).0.into_owned()
}

#[test]
fn markup_is_read_between_characters_only() {
    // The second bytes of these characters are a backslash and a bar.
    let items = text::parse(&sjis("ソ表ポ\\nA\\\\k<R空港|ここ><W30><F14小<R声|こえ>>大"));
    let glyphs = items
        .iter()
        .filter(|item| matches!(item, Item::Glyph(_)))
        .count();
    assert_eq!(glyphs, 6);
    assert_eq!(items[3], Item::Line);
    assert_eq!(items[5], Item::Page);
    assert!(
        matches!(&items[6], Item::Ruby { base, reading } if base.len() == 2 && reading.len() == 2)
    );
    assert_eq!(items[7], Item::Pace(b'W', 30));
    assert!(matches!(items[8], Item::Glyph(glyph) if glyph.small));
    assert!(matches!(&items[9], Item::Ruby { base, .. } if base[0].small));
    assert!(matches!(items[10], Item::Glyph(glyph) if !glyph.small));
    assert_eq!(text::plain(&sjis("sepia<R空|そ>.AMP\\n")), "sepia空.AMP");
    // Broken ends do not hang or panic.
    for broken in ["<", "\\", "<R", "<R空|", "<W", "<F14"] {
        text::parse(&sjis(broken));
    }
    text::parse(&[0x81]);
}

#[test]
fn lines_break_where_they_are_full() {
    let set = |text: &str, columns: usize| {
        layout::block(&text::parse(&sjis(text)), 10.0, columns as f32 * 10.0)
    };
    let rows = |block: &layout::Block| {
        let mut rows = vec![0; block.lines];
        for placed in &block.placed {
            rows[(placed.at[1] / 15.0) as usize] += 1;
        }
        rows
    };
    assert_eq!(rows(&set("あいうえおか", 4)), [4, 2]);
    assert_eq!(rows(&set("あいうえ。お", 4)), [5, 1], "a full stop hangs");
    assert_eq!(rows(&set("あい\\nう", 4)), [2, 1]);
    assert_eq!(
        rows(&set("あいう abcd", 4)),
        [4, 4],
        "a word stays together"
    );
    let block = set("あ<R空港|くうこう>い\\kう\\k", 9);
    assert_eq!((block.count, &block.stops[..]), (5, &[4][..]));
    let reading: Vec<_> = block.placed.iter().filter(|p| p.size < 10.0).collect();
    assert_eq!(reading.len(), 4);
    assert!(reading.iter().all(|p| p.order == 1 && p.at[1] == 0.0));
    let middle = (reading[0].at[0] + reading[3].at[0] + reading[3].size) / 2.0;
    assert!((middle - 20.0).abs() < 0.01, "{middle}");
}

#[test]
fn function_tables() {
    let data = fnc(130, common::FUNCTIONS);
    let functions = functions::parse(&data).unwrap();
    assert_eq!(functions.len(), common::FUNCTIONS.len());
    let back = &functions[&136];
    assert_eq!(back.name, "B");
    assert_eq!(back.arguments[1], Some(Value::Int(-2)));
    assert_eq!(back.arguments[7], Some(Value::Float(1280.0)));
    assert_eq!(functions[&130].arguments, [None, None, None]);
    // With gaps of other lengths between the records.
    let mut loose = data[..4].to_vec();
    for (index, record) in data[4..].chunks(120).enumerate() {
        loose.extend(record);
        loose.extend(vec![0; index % 7]);
    }
    assert_eq!(functions::parse(&loose).unwrap(), functions);
    assert!(functions::parse(&data[..40]).is_err());
    assert!(functions::parse(b"").is_err());
}

#[test]
fn every_known_function_has_one_meaning() {
    let mut names: Vec<_> = functions::CALLS
        .iter()
        .flat_map(|(names, ..)| *names)
        .collect();
    let count = names.len();
    names.sort();
    names.dedup();
    assert_eq!(names.len(), count);
}

#[test]
fn animations_show_their_parts_in_time() {
    let data = animation("pict.tga");
    let read = Animation::parse(&data).unwrap();
    assert_eq!(
        (read.rate, &read.images[..]),
        (30, &["pict.tga".to_owned()][..])
    );
    let part = read.chips[1].parts[0];
    assert_eq!((part.from, part.size, part.at), ([4, 0], [4, 4], [3, 5]));
    assert_eq!(part.mirror, [true, false]);

    // Two ticks are a frame.
    let run = |mut playing: Playing| {
        let mut out = Vec::new();
        for _ in 0..30 {
            playing.tick(60);
            let left = |chip: &crysirror_leaf::animation::Chip| chip.parts[0].from[0];
            out.push(playing.chip().map(left));
        }
        (out, playing.running())
    };
    let (shown, running) = run(Playing::new(read.clone(), 0, 1, false));
    let round = [vec![Some(0); 4], vec![Some(4); 6]].concat();
    let mut twice = [round.clone(), round].concat();
    // The first frame starts with the second tick.
    twice.insert(0, Some(0));
    assert_eq!(shown[..21], twice[..]);
    assert_eq!((shown[29], running), (None, false));
    let (shown, _) = run(Playing::new(read.clone(), 0, 1, true));
    assert_eq!(shown[29], Some(4), "the last one stays");
    let (_, running) = run(Playing::new(read.clone(), 0, 0, true));
    assert!(running);
    let endless = Playing::new(read.clone(), 1, 1, true);
    assert!(endless.endless() && run(endless).1);
    assert!(!Playing::new(read, 7, 1, true).running());

    for length in 0..data.len() {
        assert!(Animation::parse(&data[..length]).is_err(), "{length}");
    }
    let mut broken = data;
    broken[16 + 20 + 24 + 4] = 9;
    assert!(Animation::parse(&broken).is_err(), "there is no image 9");
}
