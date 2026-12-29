//! Whole calls of the `vm` libraries on made-up data.
use super::{
    super::{
        fonts,
        tests::{
            Arg::{self, Int, Ref, Row, Text, TextRef},
            Bench, Done, picture,
        },
    },
    *,
};
use crysirror_core::state::ClientId;

fn bench(pictures: &[(i32, [u8; 2], [u8; 4])]) -> Bench {
    let mut bench = Bench::new();
    bench
        .bridge
        .sact
        .as_mut()
        .unwrap()
        .claim_for_tests(ClientId(1));
    let files = pictures
        .iter()
        .map(|(n, size, color)| (format!("{n}"), *n, picture(*size, *color)))
        .collect::<Vec<_>>();
    let files = files
        .iter()
        .map(|(name, n, file)| (name.as_str(), *n, file.clone()))
        .collect();
    let data = vec![(
        "5",
        5,
        [&[255u8, 2, 1, 0][..], b"one\0two\0", &[9, 0, 0, 0]].concat(),
    )];
    bench.bridge.assets = Some(Arc::new(crate::assets::tests::assets(&[
        (Class::Cg, files),
        (Class::Data, data),
    ])));
    bench.call("vmSurface", "New", 0, &[Int(0)]).unwrap();
    bench
}
fn go(bench: &mut Bench, library: &str, name: &str, numbers: &[i32]) -> i32 {
    bench.int(
        library,
        name,
        &numbers.iter().map(|n| Int(*n)).collect::<Vec<_>>(),
    )
}
fn full(bench: &mut Bench, library: &str, name: &str, arguments: &[Arg<'_>]) -> Done {
    bench.call(library, name, 10, arguments).unwrap()
}
fn reds(bench: &Bench) -> Vec<u8> {
    bench
        .host
        .images
        .last()
        .unwrap()
        .1
        .rgba()
        .chunks(4)
        .map(|p| p[0])
        .collect()
}

#[test]
fn sprites_stand_in_layers_and_move_their_parts() {
    let mut b = bench(&[(1, [4, 1], [10, 0, 0, 255])]);
    assert_eq!(go(&mut b, "vmSurface", "EnumHandle", &[]), 1);
    let strip = go(&mut b, "vmCG", "Load", &[1]);
    assert_eq!(
        [
            strip,
            go(&mut b, "vmCG", "Load", &[2]),
            go(&mut b, "vmCG", "Exist", &[1])
        ],
        [FIRST + 1, 0, 1]
    );
    // Three parts of 1 by 1: 10, 60, 90.
    go(
        &mut b,
        "vmGraph",
        "FillPixelMap",
        &[strip, 1, 0, 1, 1, 60, 0, 0],
    );
    go(
        &mut b,
        "vmGraph",
        "FillPixelMap",
        &[strip, 2, 0, 1, 1, 90, 0, 0],
    );
    let light = go(&mut b, "vmSurface", "CreatePixelMap", &[2, 2, 24]);
    go(
        &mut b,
        "vmGraph",
        "FillPixelMap",
        &[light, 0, 0, 2, 2, 100, 0, 0],
    );
    let low = go(&mut b, "vmSprite", "Open", &[strip, 0, 1, 1]);
    let high = go(&mut b, "vmSprite", "Open", &[light, 3, 2, 2]);
    go(&mut b, "vmSprite", "SetPos", &[low, 1, 0]);
    full(
        &mut b,
        "vmSprite",
        "SetShowArray1",
        &[Row(vec![low, high]), Int(1)],
    );
    go(&mut b, "vmSprite", "SetCurrent", &[low, 1]);
    go(&mut b, "vmSprite", "Draw", &[1]);
    // The upper one adds its light.
    assert_eq!(reds(&b), [100, 160, 0, 0, 100, 100, 0, 0]);
    let count = b.host.images.len();
    go(&mut b, "vmSprite", "Draw", &[1]);
    assert_eq!(b.host.images.len(), count);
    go(&mut b, "vmSprite", "SetFind", &[low, 1]);
    go(&mut b, "vmSprite", "SetFind", &[high, 2]);
    assert_eq!(
        [
            go(&mut b, "vmSprite", "FindPos", &[1, 0]),
            go(&mut b, "vmSprite", "FindPos", &[3, 0])
        ],
        [high, 0]
    );
    go(&mut b, "vmSprite", "SetLayer", &[low, 900_000]);
    assert_eq!(go(&mut b, "vmSprite", "FindPos", &[1, 0]), low);
    // Its parts change by themselves: the second shows for the longest time.
    full(
        &mut b,
        "vmSprite",
        "SetAnime",
        &[Int(low), Int(0), Int(1), Row(vec![1, 100_000])],
    );
    go(&mut b, "vmTimer", "Wait", &[2]);
    go(&mut b, "vmSprite", "Draw", &[1]);
    assert_eq!(reds(&b)[..2], [100, 90]);
    go(
        &mut b,
        "vmSprite",
        "SetChildSurface",
        &[low, 3, light, 0, 1, 1],
    );
    go(&mut b, "vmSprite", "Close", &[high]);
    go(&mut b, "vmSprite", "DrawEffect", &[1, 20]);
    assert_eq!(reds(&b), [0, 90, 0, 0, 0, 0, 100, 100]);
    go(&mut b, "vmSprite", "SetShow", &[low, 0]);
    go(&mut b, "vmSprite", "DrawEffect", &[22, 20]);
    assert_eq!(reds(&b), [0; 8]);
}
#[test]
fn numbers_gauges_and_pictures_in_a_row() {
    let mut b = bench(&[
        (7, [20, 1], [50, 0, 0, 255]),
        (8, [2, 1], [70, 0, 0, 255]),
        (9, [2, 1], [30, 0, 0, 255]),
    ]);
    let digits = go(&mut b, "vmDrawNumber", "Open", &[7, 2, 3, 0]);
    go(&mut b, "vmDrawNumber", "SetSign", &[digits, 8]);
    go(&mut b, "vmDrawNumber", "Draw", &[digits, -5]);
    let surface = go(&mut b, "vmDrawNumber", "GetSurface", &[digits]);
    go(
        &mut b,
        "vmGraph",
        "BlendAlphaMap",
        &[SCREEN, 0, 0, surface, 0, 0, 6, 1],
    );
    let gauge = go(&mut b, "vmDrawGauge", "Open", &[7, 0, 0]);
    go(&mut b, "vmDrawGauge", "Draw", &[gauge, 1, 20]);
    let surface = go(&mut b, "vmDrawGauge", "GetSurface", &[gauge]);
    go(
        &mut b,
        "vmGraph",
        "BlendAlphaMap",
        &[SCREEN, 0, 1, surface, 0, 0, 20, 1],
    );
    go(&mut b, "vmGraph", "Update", &[0, 0, 4, 2]);
    // To the right: an empty place, the sign, and the digit that is cut off here.
    assert_eq!(reds(&b), [0, 0, 70, 70, 50, 0, 0, 0]);
    let anime = go(&mut b, "vmAnime", "Open", &[8, 2, 0]);
    go(&mut b, "vmAnime", "SetInterval", &[anime, 5]);
    let count = b.host.images.len();
    go(&mut b, "vmAnime", "Draw", &[anime, 1]);
    let seen = b.host.images[count..]
        .iter()
        .map(|i| i.1.rgba()[0])
        .collect::<Vec<_>>();
    assert_eq!(seen, [70, 30, 0]);
}
#[test]
fn a_text_goes_on_three_surfaces() {
    let mut b = bench(&[]);
    b.file("game.FNL", &fonts::tests::font());
    let writer = go(&mut b, "vmDrawMsg", "Open", &[12, 8]);
    assert_eq!(go(&mut b, "vmDrawMsg", "GetNumofSurface", &[writer]), 3);
    let surfaces = [0, 1, 2].map(|i| go(&mut b, "vmDrawMsg", "GetSurface", &[writer, i]));
    let ask = |b: &mut Bench, surface: i32, y: i32| {
        go(b, "vmGraph", "Copy", &[SCREEN, 0, 0, surface, 0, y, 4, 2]);
        go(b, "vmGraph", "Update", &[0, 0, 4, 2]);
        b.host
            .images
            .last()
            .unwrap()
            .1
            .rgba()
            .chunks(4)
            .map(|p| p[3])
            .any(|a| a != 0)
    };
    // The game's own font of the test has another number than the texts can name.
    let made = b.libraries.state.gaiden.writers.get_mut(writer).unwrap();
    (made.look.style.face, made.usual.style.face) = (256, 256);
    for part in ["<@S4><@C9,8,7><K1>", "A"] {
        full(&mut b, "vmDrawMsg", "AddMsg", &[Int(writer), Text(part)]);
    }
    assert!(!ask(&mut b, surfaces[2], 2));
    full(&mut b, "vmDrawMsg", "Draw", &[Int(writer)]);
    let found = surfaces.map(|surface| ask(&mut b, surface, 2) || ask(&mut b, surface, 4));
    assert_eq!(found, [true, false, true]);
    full(&mut b, "vmDrawMsg", "AddMsg", &[Int(writer), Text("<WCR>")]);
    full(&mut b, "vmDrawMsg", "Draw", &[Int(writer)]);
    assert!(
        !surfaces
            .into_iter()
            .any(|surface| ask(&mut b, surface, 2) || ask(&mut b, surface, 4))
    );
    go(&mut b, "vmDrawMsg", "Close", &[writer]);
    assert_eq!(go(&mut b, "vmSurface", "EnumHandle", &[]), 1);
}
#[test]
fn files_are_locked_and_found_again() {
    let mut b = bench(&[]);
    let file = full(&mut b, "vmFile", "Open", &[Text("save01.dat"), Int(2)])
        .value
        .unwrap();
    full(
        &mut b,
        "vmFile",
        "WriteArrayInt",
        &[Int(file), Row((0..40).map(|n| n * 0x0123_4567).collect())],
    );
    full(
        &mut b,
        "vmFile",
        "WriteArrayChar",
        &[Int(file), Row(vec![-1, 2, 300, 4])],
    );
    go(&mut b, "vmFile", "Encode", &[file, 1234, 77]);
    go(&mut b, "vmFile", "Close", &[file]);
    let file = full(&mut b, "vmFile", "Open", &[Text("save01.dat"), Int(3)])
        .value
        .unwrap();
    assert_eq!(go(&mut b, "vmFile", "Decode", &[file, 1234]), 1);
    let read = full(
        &mut b,
        "vmFile",
        "ReadArrayInt",
        &[Int(file), Row(vec![0; 40])],
    );
    assert_eq!(
        read.rows[0],
        (0..40).map(|n| n * 0x0123_4567).collect::<Vec<_>>()
    );
    let read = full(
        &mut b,
        "vmFile",
        "ReadArrayChar",
        &[Int(file), Row(vec![0; 4])],
    );
    assert_eq!(read.rows[0], [-1, 2, 44, 4]);
    go(&mut b, "vmFile", "SeekInt", &[file, 0, 1]);
    assert_eq!(go(&mut b, "vmFile", "Decode", &[file, 99]), 0);
    let found = full(
        &mut b,
        "vmFile",
        "Find",
        &[Text("save*.DAT"), TextRef(""), Ref(0)],
    );
    assert_eq!(
        (found.value, &found.texts[0][..], &found.numbers[..]),
        (Some(1), &b"save01.dat"[..], &[0][..])
    );
    assert_eq!(
        full(
            &mut b,
            "vmFile",
            "Find",
            &[Text("save*.dat"), TextRef(""), Ref(1)]
        )
        .value,
        Some(0)
    );
    assert_eq!(
        full(&mut b, "vmFile", "Delete", &[Text("save01.dat")]).value,
        Some(1)
    );
    assert_eq!(
        full(&mut b, "vmFile", "Open", &[Text("save01.dat"), Int(1)]).value,
        Some(0)
    );

    let data = go(&mut b, "vmData", "Load", &[5]);
    assert_eq!(
        full(
            &mut b,
            "vmData",
            "ReadArrayChar",
            &[Int(data), Row(vec![0; 2])]
        )
        .rows[0],
        [-1, 2]
    );
    assert_eq!(
        full(
            &mut b,
            "vmData",
            "ReadArrayShort",
            &[Int(data), Row(vec![0])]
        )
        .rows[0],
        [1]
    );
    let texts = full(
        &mut b,
        "vmData",
        "ReadArrayString",
        &[
            Int(data),
            Arg::Value(super::super::plain::Plain::Array {
                kind: 16,
                structure: -1,
                items: Some(vec![super::super::plain::Plain::Text(vec![])]),
            }),
        ],
    );
    assert_eq!(
        format!("{:?}", texts.values[0])
            .matches("111, 110, 101")
            .count(),
        1
    );
    go(&mut b, "vmData", "SeekString", &[data, 1, 0]);
    assert_eq!(
        full(&mut b, "vmData", "ReadArrayInt", &[Int(data), Row(vec![0])]).rows[0],
        [9]
    );
}
#[test]
fn texts_arrays_and_the_board() {
    let mut b = bench(&[
        (1057, [4, 2], [40, 0, 0, 255]),
        (1058, [96, 27], [80, 0, 0, 255]),
    ]);
    let text = |b: &mut Bench, name: &str, numbers: &[i32]| {
        let done = b.call(
            "vmString",
            name,
            10,
            &numbers.iter().map(|n| Int(*n)).collect::<Vec<_>>(),
        );
        assert!(done.is_err(), "a text is no number");
    };
    text(&mut b, "IntToString", &[3]);
    assert_eq!(b.int("vmString", "StringToInt", &[Text(" -12 men")]), -12);
    assert_eq!(b.int("vmString", "GetLength", &[Text("abc")]), 3);
    let sums = full(
        &mut b,
        "vmArray",
        "AddNum",
        &[Row(vec![1, 2, i32::MAX]), Int(1), Int(5)],
    );
    assert_eq!(sums.rows[0], [1, 7, i32::MAX]);
    let found = full(
        &mut b,
        "vmArray",
        "GrepRangeNum",
        &[Row(vec![1, 8, 9, 4]), Int(-3), Int(5), Int(8), Ref(0)],
    );
    assert_eq!((found.value, found.numbers[0]), (Some(1), 1));
    let marks = full(
        &mut b,
        "vmArray",
        "SetHighNum",
        &[Row(vec![1, 8, 9, 4]), Int(0), Int(8), Row(vec![5; 4])],
    );
    assert_eq!(marks.rows[1], [0, 1, 1, 0]);
    let least = full(
        &mut b,
        "vmArray",
        "GrepLowOrder",
        &[Row(vec![3, 1, 1, 0]), Int(0), Row(vec![0, 0, 0, 1]), Ref(0)],
    );
    assert_eq!((least.numbers[0], &least.rows[1]), (1, &vec![0, 1, 0, 1]));
    let most = full(
        &mut b,
        "vmArray",
        "GrepHighOrder",
        &[Row(vec![3, 4, 4, 9]), Int(0), Row(vec![0, 0, 0, 1]), Ref(0)],
    );
    assert_eq!(most.numbers[0], 1);
    let turned = full(
        &mut b,
        "vmArray",
        "ConvertRectSide",
        &[
            Row(vec![0; 6]),
            Row((1..7).collect()),
            Int(3),
            Int(2),
            Int(1),
        ],
    );
    assert_eq!(turned.rows[0], [1, 4, 2, 5, 3, 6]);
    let fields = || Row(vec![-1; 45 * 45]);
    let board = go(&mut b, "vmSurface", "CreatePixelMap", &[500, 500, 24]);
    let hidden = Row((0..45 * 45).map(|i| i32::from(i == 0)).collect());
    full(
        &mut b,
        "vmDalkGaiden",
        "PutFullMap",
        &[Int(board), fields(), fields(), fields(), hidden],
    );
    go(
        &mut b,
        "vmGraph",
        "Copy",
        &[SCREEN, 0, 0, board, 13, 14, 4, 2],
    );
    go(&mut b, "vmGraph", "Update", &[0; 4]);
    assert_eq!(reds(&b), [0, 0, 0, 0, 0, 0, 80, 80]);
}
#[test]
fn a_character_and_a_map_from_their_files() {
    let mut own = vec![0u8; 400];
    own[4..8].copy_from_slice(b"Mine");
    let mut put = |at: usize, n: u32| own[at..at + 4].copy_from_slice(&n.to_le_bytes());
    put(8, 260);
    put(12 + 4, 300);
    put(28 + 4, 6);
    put(52 + 8, 390);
    put(260, 42);
    put(260 + 6 * 4, 11);
    own[300..306].copy_from_slice(&picture([1, 1], [33, 0, 0, 255]));
    own[380..382].copy_from_slice(b"Me");
    own[390..392].copy_from_slice(b"Hi");
    let lock = |mut file: Vec<u8>| {
        let magic = [file[0], file[1], file[2], file[3]];
        crysirror_resource::legacy_stream::mt19937_1998_xor(&mut file[4..], 12753);
        file[..4].copy_from_slice(&magic);
        file
    };
    own[..4].copy_from_slice(b"CHR\0");
    let mut b = bench(&[]);
    b.file("Chr/3.chr", &lock(own));
    assert_eq!(
        [
            go(&mut b, "vmChrLoader", "GetID", &[3]),
            go(&mut b, "vmChrLoader", "GetStatus", &[3, 0])
        ],
        [42, 11]
    );
    let face = go(&mut b, "vmChrLoader", "GetMemory", &[3, 1]);
    assert_eq!(
        go(
            &mut b,
            "vmChrLoader",
            "MemoryToSurface",
            &[face, 2, 1, SCREEN]
        ),
        1
    );
    go(&mut b, "vmGraph", "Update", &[0; 4]);
    assert_eq!(reds(&b), [0, 0, 0, 0, 0, 0, 33, 0]);

    let mut map = b"Map\0".to_vec();
    // Two pictures of the ground, 2 by 2 fields, one figure, four numbers.
    for n in [
        2u32,
        2,
        32,
        44,
        48,
        56,
        9,
        2,
        500,
        501,
        0x0001_0100,
        1,
        0x0007_0001,
        3,
        200,
        30,
        4,
    ] {
        map.extend(n.to_le_bytes());
    }
    b.file("Map/0012.map", &lock(map));
    assert_eq!(
        [
            go(&mut b, "vmMapLoader", "New", &[11]),
            go(&mut b, "vmMapLoader", "GetID", &[])
        ],
        [0, -1]
    );
    assert_eq!(go(&mut b, "vmMapLoader", "New", &[12]), 1);
    let mut ask = |name: &str, numbers: &[i32]| go(&mut b, "vmMapLoader", name, numbers);
    assert_eq!(
        [
            ask("GetBaseCG", &[1]),
            ask("GetBaseCG", &[2]),
            ask("GetID", &[])
        ],
        [501, -1, 9]
    );
    assert_eq!(
        [
            ask("IsMove", &[1, 0]),
            ask("IsMove", &[1, 1]),
            ask("IsMove", &[0, 2])
        ],
        [1, 0, 0]
    );
    assert_eq!(
        [ask("GetFigure", &[1, 0]), ask("GetFigure", &[0, 1])],
        [7, 0]
    );
    assert_eq!(
        [
            ask("GetItemNum", &[]),
            ask("GetGoldNum", &[]),
            ask("GetTurnNum", &[]),
            ask("GetLevel", &[])
        ],
        [3, 200, 30, 4]
    );
}

#[test]
fn dalk_init_uses_original_alk_ids_and_rejects_directory_overlaps() {
    // A spare picture after the required 24 must not fill a hole in the middle.
    let mut bytes = b"ALK0".to_vec();
    bytes.extend(25u32.to_le_bytes());
    let mut payload = Vec::new();
    for i in 0..25 {
        let encoded = picture([1, 1], [i, 0, 0, 255]);
        bytes.extend((208 + payload.len() as u32).to_le_bytes());
        bytes.extend((encoded.len() as u32).to_le_bytes());
        payload.extend(encoded);
    }
    bytes.extend(payload);
    let mut host = bench(&[]);
    host.file("daDemo.alk", &bytes);
    assert_eq!(host.int("DALKDemo", "Init", &[]), 1);
    host.call("DALKDemo", "Release", 0, &[]).unwrap();

    bytes[12 + 3 * 8..16 + 3 * 8].fill(0);
    host.file("daDemo.alk", &bytes);
    assert_eq!(host.int("DALKDemo", "Init", &[]), 0);

    bytes[8..12].copy_from_slice(&16u32.to_le_bytes());
    host.file("daDemo.alk", &bytes);
    let error = host
        .call("DALKDemo", "Init", 10, &[])
        .err()
        .expect("directory overlap");
    assert!(
        format!("{error:#}").contains("overlaps directory"),
        "{error:#}"
    );
}
