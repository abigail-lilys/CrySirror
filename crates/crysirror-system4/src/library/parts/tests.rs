//! Whole calls of the parts libraries, up to the layers that they make.
use super::super::tests::{
    Arg::{self, Float, Int, Ref, Row, Text, TextRef},
    Bench, picture,
};
use crate::assets::{Class, tests::assets};
use serde_json::{Value, json};
use std::{collections::BTreeMap, sync::Arc};

const RED: [u8; 4] = [255, 0, 0, 255];
/// The left mouse button.
fn left() -> u64 {
    crysirror_core::service::buttons::windows_virtual_key(1).unwrap()
}

struct Stage {
    bench: Bench,
    library: &'static str,
    /// The layers of parts that are on the screen.
    layers: BTreeMap<u64, Value>,
}
impl Stage {
    fn new(library: &'static str) -> Self {
        let mut bench = Bench::new();
        let numbers = (0..12u8).map(|n| {
            (
                NAMES[usize::from(n)],
                20 + i32::from(n),
                picture([2, 3], [n, 0, 0, 255]),
            )
        });
        let cgs = vec![
            ("one.qnt", 1, picture([4, 2], RED)),
            ("two.qnt", 2, picture([8, 6], [0, 9, 0, 255])),
            ("hole.qnt", 3, picture([2, 2], [0, 0, 0, 128])),
        ];
        let classes = [
            (Class::Cg, cgs.into_iter().chain(numbers).collect()),
            (Class::Flat, vec![("walk.flat", 1, flat())]),
            (Class::Flash, vec![("spark.aff", 1, flash())]),
            (Class::Pact, vec![("menu.pactex", 1, activity())]),
        ];
        bench.bridge.assets = Some(Arc::new(assets(&classes)));
        Self {
            bench,
            library,
            layers: BTreeMap::new(),
        }
    }
    fn later() -> Self {
        let mut stage = Self::new("PartsEngine");
        stage.bench.declared = vec!["AddController"];
        stage
    }
    fn call(
        &mut self,
        name: &str,
        returns: i32,
        arguments: &[Arg<'_>],
    ) -> super::super::tests::Done {
        self.bench
            .call(self.library, name, returns, arguments)
            .unwrap_or_else(|e| panic!("{name}: {e:#}"))
    }
    fn run(&mut self, name: &str, arguments: &[Arg<'_>]) {
        self.call(name, 0, arguments);
    }
    fn ask(&mut self, name: &str, arguments: &[Arg<'_>]) -> i32 {
        self.call(name, 10, arguments).value.unwrap()
    }
    fn update(&mut self, passed: i32) {
        self.run("Update", &[Int(passed), Int(0), Int(1)]);
    }
    /// Shows the scene and gives the layers from the lowest to the highest.
    fn show(&mut self) -> Vec<Value> {
        let before = self.bench.host.layers.len();
        // The library only gets its scene ready; showing it is not done here.
        let done = self.bench.call("SACT2", "Update", 0, &[]);
        assert!(done.unwrap_err().to_string().contains("no such function"));
        for batch in &self.bench.host.layers[before..] {
            for step in batch["layers"].as_array().unwrap() {
                if step["op"] == json!("put") {
                    self.layers
                        .insert(step["layer"]["id"].as_u64().unwrap(), step["layer"].clone());
                } else {
                    assert!(self.layers.remove(&step["id"].as_u64().unwrap()).is_some());
                }
            }
        }
        let mut out = self.layers.values().cloned().collect::<Vec<_>>();
        let key = |l: &Value| {
            (
                l["order"][0].as_i64(),
                l["order"][1].as_i64(),
                l["tie_order"].as_u64(),
            )
        };
        out.sort_by_key(key);
        out
    }
    fn pointer(&mut self, at: [i32; 2], down: bool) {
        self.bench.host.pointer = Some((at, if down { left() } else { 0 }));
        self.bench.host.observed += 1;
        let seen = crysirror_core::service::HostServices::input_observation(
            &self.bench.host,
            crysirror_core::state::ClientId(1),
        );
        self.bench.bridge.input.observe(seen.unwrap());
        self.update(10);
    }
    /// The types of the messages that wait, and the part of each.
    fn messages(&mut self) -> Vec<(i32, i32)> {
        let mut out = Vec::new();
        loop {
            let kind = self.ask("GetMessageType", &[]);
            if kind == 0 {
                return out;
            }
            out.push((kind, self.ask("GetMessagePartsNumber", &[])));
            self.run("PopMessage", &[]);
        }
    }
}
const NAMES: [&str; 12] = [
    "n00.qnt", "n01.qnt", "n02.qnt", "n03.qnt", "n04.qnt", "n05.qnt", "n06.qnt", "n07.qnt",
    "n08.qnt", "n09.qnt", "n10.qnt", "n11.qnt",
];
fn rects(layers: &[Value]) -> Vec<Value> {
    layers.iter().map(|l| l["rect"].clone()).collect()
}

#[test]
fn pictures_stand_where_they_and_their_parents_are() {
    let mut s = Stage::new("PartsEngine");
    assert_eq!(
        s.ask("SetPartsCG", &[Int(5), Text("one"), Int(0), Int(1)]),
        1
    );
    assert_eq!(
        s.ask("SetPartsCG", &[Int(6), Text("two"), Int(0), Int(1)]),
        1
    );
    assert_eq!(
        s.ask("SetPartsCG", &[Int(9), Text("none"), Int(0), Int(1)]),
        0
    );
    s.run("SetPos", &[Int(5), Int(10), Int(20)]);
    s.run("SetPos", &[Int(6), Int(3), Int(4)]);
    s.run("SetAlpha", &[Int(5), Int(128)]);
    s.run("SetParentPartsNumber", &[Int(6), Int(5)]);
    s.run("SetPartsOriginPosMode", &[Int(6), Int(5)]);
    s.update(0);
    let layers = s.show();
    // The second stands on the first, by the middle of its picture.
    assert_eq!(
        rects(&layers),
        [json!([10.0, 20.0, 4.0, 2.0]), json!([9.0, 21.0, 8.0, 6.0])]
    );
    assert_eq!(
        (layers[0]["opacity"].clone(), layers[1]["opacity"].clone()),
        (json!(128), json!(128))
    );
    assert_eq!(s.ask("GetPartsUpperLeftPosX", &[Int(6), Int(1)]), 9);
    assert_eq!(
        (
            s.ask("GetPartsX", &[Int(6)]),
            s.ask("GetPartsWidth", &[Int(6), Int(1)])
        ),
        (3, 8)
    );
    // Nothing is sent again without a change.
    let sent = s.bench.host.layers.len();
    s.show();
    assert_eq!(s.bench.host.layers.len(), sent);
    s.run("SetShow", &[Int(5), Int(0)]);
    assert!(s.show().is_empty());
    s.run("SetShow", &[Int(5), Int(1)]);
    s.run("SetZ", &[Int(5), Int(9)]);
    let layers = s.show();
    assert_eq!(
        (layers[0]["order"][0].clone(), layers[1]["order"][0].clone()),
        (json!(9), json!(10))
    );
    s.run("ReleaseParts", &[Int(5)]);
    s.update(0);
    assert_eq!(rects(&s.show()), [json!([-1.0, 1.0, 8.0, 6.0])]);
    assert_eq!(s.ask("IsExistParts", &[Int(5)]), 0);
}

#[test]
fn turned_cut_and_coloured_pictures_keep_their_pixels() {
    let mut s = Stage::later();
    s.run("SetPartsCG", &[Int(1), Text("two"), Int(1), Int(1)]);
    s.run(
        "Parts_SetPartsCGSurfaceArea",
        &[Int(1), Int(2), Int(1), Int(4), Int(3), Int(1)],
    );
    s.run("SetComponentPos", &[Int(1), Float(100.0), Float(50.0)]);
    s.run("SetComponentRotateZ", &[Int(1), Float(90.0)]);
    s.run("SetComponentMagX", &[Int(1), Float(2.0)]);
    s.run(
        "SetComponentAddColor",
        &[Int(1), Int(255), Int(0), Int(300)],
    );
    s.run("SetComponentDrawFilter", &[Int(1), Int(1)]);
    s.update(0);
    let layer = s.show().remove(0);
    assert_eq!(layer["source_crop"], json!([2, 1, 4, 3]));
    assert_eq!(
        (layer["blend"].clone(), layer["filter"]["add"].clone()),
        (json!("add"), json!([1.0, 0.0, 1.0]))
    );
    let m = layer["transform"]["local_matrix"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_f64().unwrap().round())
        .collect::<Vec<_>>();
    // Mirrored, twice as wide, and turned: x of the picture goes up the screen.
    assert_eq!([m[0], m[1], m[4], m[5]], [0.0, -2.0, -1.0, 0.0]);
    // The upper left of the used rectangle is the part's place before it is mirrored.
    assert_eq!([m[12], m[13]], [101.0, 50.0 + 2.0 * (8.0 - 2.0)]);
    // From behind it cannot be seen.
    s.run("SetComponentRotateY", &[Int(1), Float(120.0)]);
    s.update(0);
    assert!(s.show().is_empty());
}

#[test]
fn a_part_shows_through_the_shape_of_another() {
    let mut s = Stage::later();
    s.run("SetPartsCG", &[Int(1), Text("two"), Int(0), Int(1)]);
    s.run("SetPartsCG", &[Int(2), Text("hole"), Int(0), Int(1)]);
    s.run("SetComponentPos", &[Int(2), Float(3.0), Float(1.0)]);
    s.run("SetComponentShow", &[Int(2), Int(0)]);
    s.run("SetComponentAlphaClipper", &[Int(1), Int(2)]);
    s.update(0);
    let layers = s.show();
    assert_eq!(layers.len(), 1);
    let stencil = &layers[0]["filter"]["stencil"];
    assert_eq!(
        (stencil["origin"].clone(), stencil["canvas"].clone()),
        (json!([3.0, 1.0]), json!([4, 2]))
    );
    let at = stencil["asset"]
        .as_str()
        .unwrap()
        .strip_prefix("image/")
        .unwrap()
        .parse::<usize>()
        .unwrap();
    assert_eq!(
        s.bench.host.images[at - 1].1.rgba()[..4],
        [128, 128, 128, 255]
    );
}

#[test]
fn a_click_is_a_press_and_a_release_on_one_part() {
    let mut s = Stage::later();
    s.run("SetPartsCG", &[Int(1001), Text("two"), Int(0), Int(1)]);
    s.run("SetPartsCG", &[Int(1001), Text("one"), Int(0), Int(3)]);
    s.run("Parts_SetClickable", &[Int(1001), Int(1)]);
    s.run("SetDelegateIndex", &[Int(1001), Int(77)]);
    s.run("BeginInput", &[]);
    s.pointer([50, 50], false);
    assert!(s.messages().is_empty());
    s.pointer([1, 1], false);
    assert_eq!(s.ask("GetMessageDelegateIndex", &[]), 77);
    let kinds = |m: Vec<(i32, i32)>| m.into_iter().map(|m| m.0).collect::<Vec<_>>();
    let seen = kinds(s.messages());
    assert!(seen.starts_with(&[1]), "{seen:?}");
    s.pointer([1, 1], true);
    assert_eq!(s.ask("Parts_GetInputState", &[Int(1001)]), 3);
    assert_eq!(rects(&s.show()), [json!([0.0, 0.0, 4.0, 2.0])]);
    assert!(!kinds(s.messages()).contains(&5));
    s.pointer([1, 1], false);
    assert!(s.messages().contains(&(5, 1001)));
    assert_eq!(s.ask("GetClickNumber", &[]), 1001);
    s.run("EndInput", &[]);
    assert_eq!(s.ask("GetClickNumber", &[]), 0);
}

#[test]
fn motions_go_from_value_to_value() {
    let mut s = Stage::new("GoatGUIEngine");
    s.run("SetPartsCG", &[Int(1), Int(1), Int(0), Int(1)]);
    s.run(
        "AddMotionPos",
        &[
            Int(1),
            Int(0),
            Int(10),
            Int(100),
            Int(20),
            Int(0),
            Int(1000),
        ],
    );
    s.run(
        "AddMotionAlpha",
        &[Int(1), Int(0), Int(200), Int(500), Int(1000)],
    );
    s.run("BeginMotion", &[]);
    assert_eq!(s.ask("GetMotionEndTime", &[]), 1000);
    assert_eq!(s.ask("IsMotion", &[]), 1);
    s.run("SetMotionTime", &[Int(750)]);
    let layers = s.show();
    assert_eq!(rects(&layers), [json!([75.0, 17.0, 4.0, 2.0])]);
    assert_eq!(layers[0]["opacity"], json!(100));
    s.run("SetMotionTime", &[Int(1000)]);
    assert_eq!(s.ask("IsMotion", &[]), 0);
    assert_eq!(
        (
            s.ask("GetPartsX", &[Int(1)]),
            s.ask("GetPartsAlpha", &[Int(1)])
        ),
        (100, 200)
    );
}

#[test]
fn numbers_are_set_from_pictures() {
    let mut s = Stage::new("PartsEngine");
    assert_eq!(s.ask("SetNumeralCG", &[Int(1), Text("n%02d"), Int(1)]), 1);
    s.run("SetNumeralShowComma", &[Int(1), Int(1), Int(1)]);
    s.run("SetNumeralSpace", &[Int(1), Int(1), Int(1)]);
    s.run("SetNumeralNumber", &[Int(1), Int(-1203), Int(1)]);
    s.update(0);
    let layers = s.show();
    // A sign, four digits and a comma, two wide with one between them.
    assert_eq!(rects(&layers), [json!([0.0, 0.0, 17.0, 3.0])]);
    let image = s.bench.host.images.last().unwrap().1.rgba();
    let first = (0..6).map(|n| image[n * 3 * 4]).collect::<Vec<_>>();
    assert_eq!(first, [10, 1, 11, 2, 0, 3]);
}

#[test]
fn texts_are_drawn_and_asked_for() {
    let mut s = Stage::later();
    s.bench
        .file("font.fnl", &crate::library::fonts::tests::font());
    s.run(
        "Parts_SetFont",
        &[
            Int(4),
            Int(256),
            Int(4),
            Int(1),
            Int(2),
            Int(3),
            Float(0.0),
            Int(0),
            Int(0),
            Int(0),
            Float(0.0),
            Int(1),
        ],
    );
    s.run("Parts_SetText", &[Int(4), Text("AA\nA"), Int(1)]);
    s.run("Parts_AddPartsText", &[Int(4), Text("A"), Int(1)]);
    s.update(0);
    assert_eq!(s.show().len(), 1);
    let rgba = s.bench.host.images.last().unwrap().1.rgba();
    assert!(rgba.chunks(4).any(|p| p == [1, 2, 3, 255]), "{rgba:?}");
    assert_eq!(s.ask("GetPartsHeight", &[Int(4), Int(1)]), 8);
}

#[test]
fn pictures_are_put_together_from_steps() {
    let mut s = Stage::new("PartsEngine");
    s.run(
        "AddCreateToPartsConstructionProcess",
        &[Int(3), Int(4), Int(2), Int(1)],
    );
    s.run(
        "AddFillToPartsConstructionProcess",
        &[
            Int(3),
            Int(0),
            Int(0),
            Int(4),
            Int(2),
            Int(5),
            Int(6),
            Int(7),
            Int(1),
        ],
    );
    s.run(
        "AddDrawCutCGToPartsConstructionProcess",
        &[
            Int(3),
            Text("one"),
            Int(2),
            Int(0),
            Int(0),
            Int(0),
            Int(2),
            Int(2),
            Int(1),
        ],
    );
    assert_eq!(s.ask("BuildPartsConstructionProcess", &[Int(3), Int(1)]), 1);
    s.update(0);
    assert_eq!(rects(&s.show()), [json!([0.0, 0.0, 4.0, 2.0])]);
    let image = s.bench.host.images.last().unwrap().1.rgba();
    assert_eq!((&image[..3], &image[8..12]), (&[5, 6, 7][..], &RED[..]));
}

#[test]
fn controllers_stand_on_each_other() {
    let mut s = Stage::later();
    s.run("SetPartsCG", &[Int(100), Text("one"), Int(0), Int(1)]);
    s.run("SetComponentPosZ", &[Int(100), Int(50)]);
    assert_eq!(s.ask("AddController", &[Int(-1)]), 1);
    s.run("SetPartsCG", &[Int(200), Text("two"), Int(0), Int(1)]);
    s.run("SetDelegateIndex", &[Int(200), Int(8)]);
    s.update(0);
    let layers = s.show();
    assert_eq!(
        (layers[0]["order"].clone(), layers[1]["order"].clone()),
        (json!([0, 50]), json!([1, 1]))
    );
    s.run("SetComponentShow", &[Int(1), Int(0)]);
    assert_eq!(s.show().len(), 1);
    s.run("SetComponentShow", &[Int(1), Int(1)]);
    assert_eq!(
        s.call("RemoveController", 0, &[Row(vec![5]), Int(-1)]).rows,
        [vec![5, 8]]
    );
    assert_eq!(rects(&s.show()), [json!([0.0, 0.0, 4.0, 2.0])]);
}

#[test]
fn saved_parts_come_back_as_they_were() {
    let mut s = Stage::later();
    s.bench
        .file("font.fnl", &crate::library::fonts::tests::font());
    s.run("SetPartsCG", &[Int(1), Text("one"), Int(0), Int(1)]);
    s.run(
        "SetLoopCG",
        &[Int(1), Text("n%02d"), Int(3), Int(4), Int(100), Int(2)],
    );
    s.run("SetComponentPos", &[Int(1), Float(7.0), Float(8.0)]);
    s.run("Parts_SetPartsFontType", &[Int(2), Int(256), Int(1)]);
    s.run("Parts_SetText", &[Int(2), Text("A"), Int(1)]);
    s.run("Parts_SetParentPartsNumber", &[Int(2), Int(1)]);
    s.run("SetNumeralCG", &[Int(3), Text("n%02d"), Int(1)]);
    s.run("SetNumeralNumber", &[Int(3), Int(12), Int(1)]);
    s.run("SetHGaugeCG", &[Int(4), Text("two"), Int(1)]);
    s.run("SetHGaugeRate", &[Int(4), Int(1), Int(2), Int(1)]);
    s.run(
        "AddCreateToPartsConstructionProcess",
        &[Int(5), Int(4), Int(2), Int(1)],
    );
    s.run(
        "AddGrayFilterToPartsConstructionProcess",
        &[Int(5), Int(0), Int(0), Int(1), Int(1), Int(1), Int(1)],
    );
    s.run("BuildPartsConstructionProcess", &[Int(5), Int(1)]);
    s.run("Parts_SetPartsFlat", &[Int(6), Text("walk"), Int(1)]);
    s.run("SetButtonSize", &[Int(7), Int(20), Int(10)]);
    s.run("CheckBoxChecked", &[Int(8), Int(1)]);
    s.run("SetVScrollbarScrollPos", &[Int(9), Int(30)]);
    s.run("SetLayoutBoxLayoutType", &[Int(10), Int(2)]);
    s.run(
        "AddComponentMotionAlpha",
        &[Int(1), Int(0), Int(200), Int(500), Int(1000), Text("")],
    );
    s.update(0);
    let before = s.show();
    assert!(before.len() >= 8, "{before:#?}");
    let bare = |layers: &[Value]| {
        let bare = |l: &Value| {
            [
                l["rect"].clone(),
                l["order"].clone(),
                l["opacity"].clone(),
                l["source_crop"].clone(),
            ]
        };
        layers.iter().map(bare).collect::<Vec<_>>()
    };
    let saved = s.call("Save", 10, &[Row(vec![])]).rows.remove(0);
    // A second save of the same scene is the same.
    assert_eq!(s.call("Save", 10, &[Row(vec![])]).rows[0], saved);
    s.run("ReleaseAll", &[]);
    assert!(s.show().is_empty());
    assert_eq!(s.ask("Load", &[Row(saved.clone())]), 1);
    s.update(0);
    assert_eq!(bare(&s.show()), bare(&before));
    assert_eq!(s.call("Save", 10, &[Row(vec![])]).rows[0], saved);
    assert_eq!(s.ask("GetVScrollbarScrollPos", &[Int(9)]), 30);
    assert_eq!(s.ask("IsCheckBoxChecked", &[Int(8)]), 1);
    assert_eq!(
        s.call("Parts_GetPartsCGName", 0, &[Int(1), TextRef(""), Int(1)])
            .texts,
        [b"one"]
    );
    // Broken rows change nothing.
    let mut cut = saved.clone();
    cut.truncate(saved.len() / 2);
    assert_eq!(s.ask("Load", &[Row(cut)]), 0);
    assert_eq!(s.ask("Load", &[Row(vec![1, 2, 3])]), 0);
    assert_eq!(s.ask("IsExist", &[Int(1)]), 1);
}

/// Little-endian numbers.
fn ints(numbers: &[i32]) -> Vec<u8> {
    numbers.iter().flat_map(|n| n.to_le_bytes()).collect()
}
fn pack(bytes: &[u8]) -> Vec<u8> {
    let mut packed = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::fast());
    std::io::Write::write_all(&mut packed, bytes).unwrap();
    packed.finish().unwrap()
}
/// A flat file with one picture that is somewhere else in each of its two frames.
fn flat() -> Vec<u8> {
    let real = |n: f32| n.to_bits() as i32;
    let name = |n: &str| {
        let mut out = ints(&[n.len() as i32]);
        out.extend(n.bytes());
        out.resize(out.len().next_multiple_of(4), 0);
        out
    };
    let part = |magic: &[u8], body: Vec<u8>| [magic, &ints(&[body.len() as i32]), &body].concat();
    let key = |x: f32, alpha: i32| {
        let one = real(1.0);
        ints(&[
            real(x),
            0,
            one,
            one,
            0,
            0,
            0,
            0,
            0,
            0,
            255,
            255,
            255,
            alpha,
            0,
            0,
            0,
            0,
            0,
            0,
            0,
            1,
            0,
            0,
        ])
    };
    let lines = [
        ints(&[1]),
        name("line"),
        name("cg"),
        ints(&[3, 0, 2]),
        key(5.0, 255),
        key(9.0, 51),
    ]
    .concat();
    let main = [ints(&[lines.len() as i32]), pack(&lines)].concat();
    let image = [ints(&[0]), picture([2, 2], RED)].concat();
    let size = image.len() as i32;
    let mut shelf = [ints(&[1]), name("cg"), ints(&[2, size]), image].concat();
    shelf.resize(shelf.len().next_multiple_of(4), 0);
    let head = ints(&[10, 640, 480, 0, 0, 30, 40, 8]);
    [
        part(b"FLAT", head),
        part(b"MTLC", main),
        part(b"LIBL", shelf),
    ]
    .concat()
}

#[test]
fn a_flat_goes_from_frame_to_frame() {
    let mut s = Stage::later();
    assert_eq!(
        s.ask("Parts_SetPartsFlat", &[Int(1), Text("walk"), Int(1)]),
        1
    );
    assert_eq!(
        s.ask("Parts_SetPartsFlat", &[Int(2), Text("run"), Int(1)]),
        0
    );
    s.run("SetComponentPos", &[Int(1), Float(100.0), Float(0.0)]);
    assert_eq!(s.ask("Parts_GetPartsWidth", &[Int(1), Int(1)]), 30);
    s.update(0);
    let layers = s.show();
    assert_eq!(
        (rects(&layers), layers[0]["opacity"].clone()),
        (vec![json!([105.0, 0.0, 2.0, 2.0])], json!(255))
    );
    s.update(100);
    let layers = s.show();
    assert_eq!(
        (rects(&layers), layers[0]["opacity"].clone()),
        (vec![json!([109.0, 0.0, 2.0, 2.0])], json!(51))
    );
    s.update(100);
    assert_eq!(s.ask("Parts_IsPartsFlatEnd", &[Int(1), Int(1)]), 1);
    s.run("Parts_GoFramePartsFlat", &[Int(1), Int(0), Int(1)]);
    s.update(0);
    assert_eq!(rects(&s.show()), [json!([105.0, 0.0, 2.0, 2.0])]);
    assert_eq!(
        s.ask(
            "Parts_ChangeFlatCG",
            &[Int(1), Text("cg"), Text("two"), Int(1)]
        ),
        1
    );
    assert_eq!(rects(&s.show()), [json!([105.0, 0.0, 8.0, 6.0])]);
}

#[test]
fn numbers_of_unknown_functions_are_refused() {
    let mut s = Stage::later();
    let error = s
        .bench
        .call("PartsEngine", "ListBoxOfNobody", 0, &[])
        .unwrap_err();
    assert!(error.to_string().contains("no such function"));
    assert_eq!(
        s.call("GetAddColor", 0, &[Int(1), Ref(9), Ref(9), Ref(9)])
            .numbers,
        [0, 0, 0]
    );
    // The third function in the first game that had them is the seventh of the others.
    let done = s.call(
        "PartsFunc",
        10,
        &[Int(4), Row(vec![1, 0]), Row(vec![]), Row(vec![])],
    );
    assert_eq!(done.value, Some(1));
    let done = s.call(
        "PartsFunc",
        10,
        &[Int(2), Row(vec![0]), Row(vec![]), Row(vec![])],
    );
    assert_eq!(done.rows[0], [10_000]);
    let done = s.call(
        "PartsFunc",
        10,
        &[Int(900), Row(vec![0]), Row(vec![]), Row(vec![])],
    );
    assert_eq!(done.value, Some(0));
}

/// A Flash film of three frames: a red square that moves by ten pixels and stops.
fn flash() -> Vec<u8> {
    /// Values of any width, the highest bit first, filled up to whole bytes.
    fn bits(values: &[(i32, u32)]) -> Vec<u8> {
        let row = values
            .iter()
            .flat_map(|&(v, n)| (0..n).rev().map(move |i| (v >> i & 1) as u8))
            .collect::<Vec<_>>();
        row.chunks(8)
            .map(|c| c.iter().enumerate().fold(0, |b, (i, v)| b | v << (7 - i)))
            .collect()
    }
    let tag = |kind: u16, body: Vec<u8>| {
        [
            &(kind << 6 | 0x3f).to_le_bytes()[..],
            &ints(&[body.len() as i32]),
            &body,
        ]
        .concat()
    };
    let rect = |w: i32, h: i32| bits(&[(16, 5), (0, 16), (w * 20, 16), (0, 16), (h * 20, 16)]);
    let same = || bits(&[(0, 1), (0, 1), (0, 5)]);
    let at = |x: i32| bits(&[(0, 1), (0, 1), (12, 5), (x * 20, 12), (0, 12)]);
    let bitmap = [
        &[1, 0, 5, 2, 0, 2, 0][..],
        &pack(&[255, 255, 0, 0].repeat(4)),
    ]
    .concat();
    let shape = [
        &[2, 0][..],
        &rect(4, 4),
        &[1, 0x41, 1, 0],
        &same(),
        &[0, 0x10],
        // A move to nowhere with the first fill, and the end.
        &bits(&[(0b00_0011, 6), (1, 5), (0, 1), (0, 1), (1, 1), (0, 6)]),
    ];
    let film = [
        rect(30, 20),
        [0u8, 10, 3, 0].to_vec(),
        tag(36, bitmap),
        tag(2, shape.concat()),
        tag(26, [&[0b110, 1, 0, 2, 0][..], &at(5)].concat()),
        tag(1, vec![]),
        // The same thing, somewhere else and half as visible.
        tag(
            26,
            [
                &[0b1101, 1, 0][..],
                &at(15),
                &bits(&[
                    (0, 1),
                    (1, 1),
                    (10, 4),
                    (256, 10),
                    (256, 10),
                    (256, 10),
                    (128, 10),
                ]),
            ]
            .concat(),
        ),
        tag(1, vec![]),
        tag(12, vec![7, 0]),
        tag(1, vec![]),
        tag(0, vec![]),
    ]
    .concat();
    let mut body = [
        &b"CWS\x06"[..],
        &ints(&[film.len() as i32 + 8]),
        &pack(&film),
    ]
    .concat();
    let cover = [
        0xc8, 0xbb, 0x8f, 0xb7, 0xed, 0x43, 0x99, 0x4a, 0xa2, 0x7e, 0x5b, 0xb0, 0x68, 0x18, 0xf8,
        0x88,
    ];
    body.iter_mut()
        .zip(cover.into_iter().cycle())
        .take(64)
        .for_each(|(b, c): (&mut u8, u8)| *b ^= c);
    [
        &b"AFF\0"[..],
        &ints(&[1, body.len() as i32 + 16, 0x4d2]),
        &body,
    ]
    .concat()
}

#[test]
fn a_flash_film_moves_its_bitmaps() {
    let mut s = Stage::new("PartsEngine");
    assert_eq!(s.ask("ExistsFlashFile", &[Text("spark")]), 1);
    assert_eq!(s.ask("SetPartsFlash", &[Int(1), Text("spark"), Int(1)]), 1);
    assert_eq!(s.ask("GetPartsWidth", &[Int(1), Int(1)]), 30);
    s.run("SetPos", &[Int(1), Int(100), Int(0)]);
    s.update(0);
    let place = |l: &Value| {
        let m = &l["transform"]["local_matrix"];
        ([m[0].clone(), m[12].clone()], l["opacity"].clone())
    };
    // Twice as large as the bitmap.
    assert_eq!(
        place(&s.show()[0]),
        ([json!(2.0), json!(105.0)], json!(255))
    );
    s.update(100);
    assert_eq!(
        place(&s.show()[0]),
        ([json!(2.0), json!(115.0)], json!(128))
    );
    assert_eq!(
        s.ask("GetPartsFlashCurrentFrameNumber", &[Int(1), Int(1)]),
        2
    );
    let image = s
        .bench
        .host
        .images
        .iter()
        .find(|i| i.1.size() == [2, 2])
        .unwrap()
        .1
        .rgba();
    assert_eq!(image[..4], RED);
}

/// An activity: a box in rows with a picture and a button in it.
fn activity() -> Vec<u8> {
    fn part(
        name: &str,
        children: &[&str],
        clipper: Option<&str>,
        at: f32,
        kind: Vec<u8>,
    ) -> Vec<u8> {
        let real = |v: f32| v.to_bits() as i32;
        let word = |t: &str| [t.as_bytes(), &[0]].concat();
        let words = |t: &[&str]| {
            [
                ints(&[t.len() as i32]),
                t.iter().flat_map(|t| word(t)).collect(),
            ]
            .concat()
        };
        let mut out = [word(name), words(children)].concat();
        out.extend(clipper.map_or(vec![0], |c| [vec![1], word(c)].concat()));
        out.extend([0; 5]);
        out.extend(ints(&[33]));
        out.extend([1, 0]);
        out.extend(ints(&[real(at), real(20.0), 2, 1]));
        out.extend([1, 0]);
        let one = real(1.0);
        out.extend(ints(&[
            255, 0, 0, 0, 255, 255, 255, 0, one, one, 0, 0, 0, 0, 0, 0, 0,
        ]));
        out.extend(ints(&[0; 7]));
        out.push(0);
        out.extend(ints(&[0; 3]));
        // Motions, of which there are none.
        for _ in 0..2 {
            out.extend(ints(&[0; 2 + 11 * MOTION_COUNTS]));
        }
        out.extend(ints(&[0; 2]));
        out.extend([1, 0, 0, 0, 0]);
        out.push(0);
        out.extend([0; 3]);
        out.extend(ints(&[0; 4]));
        out.extend(kind);
        out
    }
    let look = |name: &str| [&ints(&[11])[..], name.as_bytes(), &[0], &ints(&[0; 5])].concat();
    let picture = [ints(&[10]), vec![0], ints(&[2]), look(""), look("one")].concat();
    let layout = [
        ints(&[8, 2]),
        vec![0],
        ints(&[0]),
        vec![0],
        ints(&[1, 0, 0, 0, 0]),
    ]
    .concat();
    let color = [200; 3];
    let button = [
        ints(&[0, 30, 10]),
        vec![1],
        ints(&color),
        ints(&[0, 16, 0, 0, 0, 0, 0, 0, 0, 0]),
        vec![0; 3],
        ints(&[5, 0, 0]),
    ];
    let whole = [
        ints(&[6, 0, 3]),
        part("row", &["art", "ok"], None, 10.0, layout),
        part("art", &[], None, 0.0, picture),
        part("ok", &[], None, 0.0, button.concat()),
        ints(&[0]),
        ints(&[1]),
        b"ok\0".to_vec(),
        ints(&[1]),
        b"next\0".to_vec(),
        ints(&[4]),
        ints(&[1]),
        b"ok\0".to_vec(),
        ints(&[1, 1, 1]),
        b"click\0onOk\0".to_vec(),
        ints(&[2, 27, 13]),
    ]
    .concat();
    [ints(&[whole.len() as i32]), pack(&whole)].concat()
}
/// How many lists the motions of one kind have in an activity file.
const MOTION_COUNTS: usize = 2;

#[test]
fn an_activity_puts_its_parts_there() {
    let mut s = Stage::later();
    s.bench.declared.push("SaveBackScene");
    let func = |s: &mut Stage, id: i32, ints: Vec<i32>, texts: &[&str]| {
        let done = s.call(
            "PartsFunc",
            10,
            &[Int(id - 3), Row(ints), Row(vec![]), Arg::Texts(texts)],
        );
        assert_eq!(done.value, Some(1));
        (done.rows[0].clone(), done.texts)
    };
    assert_eq!(func(&mut s, 23, vec![0], &["menu"]).0, [1]);
    assert_eq!(func(&mut s, 21, vec![0], &["m", "menu"]).0, [1]);
    assert_eq!(func(&mut s, 21, vec![0], &["m", "menu"]).0, [0]);
    assert_eq!(func(&mut s, 15, vec![0], &["m"]).0, [3]);
    let ok = func(&mut s, 19, vec![0], &["m", "ok"]).0[0];
    let (found, name) = func(&mut s, 16, vec![2, 0, 0], &["m", ""]);
    assert_eq!((found, name[1].as_slice()), (vec![2, ok, 1], &b"ok"[..]));
    assert_eq!(func(&mut s, 28, vec![0], &["m", "ok", ""]).1[2], b"next");
    assert_eq!(
        func(&mut s, 31, vec![1], &["m", "ok", "click", ""]).1[3],
        b"onOk"
    );
    assert_eq!(
        (
            func(&mut s, 41, vec![0], &["m"]).0,
            func(&mut s, 42, vec![1, 0], &["m"]).0
        ),
        (vec![2], vec![1, 13])
    );
    s.update(0);
    // The picture is four wide, so the button follows it there.
    assert_eq!(
        rects(&s.show()),
        [
            json!([10.0, 20.0, 4.0, 2.0]),
            json!([14.0, 20.0, 30.0, 10.0])
        ]
    );

    // The scene as it is can be kept behind the next one.
    let kept = s.call("SaveBackScene", 10, &[Row(vec![])]).rows.remove(0);
    let closed = s.call("ReleaseActivity", 10, &[Text("m"), Row(vec![])]);
    assert_eq!((closed.value, closed.rows), (Some(1), vec![vec![33; 3]]));
    assert!(s.show().is_empty());
    assert_eq!(s.ask("LoadBackScene", &[Row(kept)]), 1);
    s.run("SetPartsCG", &[Int(1), Text("two"), Int(0), Int(1)]);
    s.run("SetAlphaForBackScene", &[Int(ok), Int(51)]);
    s.update(0);
    let layers = s.show();
    assert_eq!(rects(&layers).last().unwrap(), &json!([0.0, 0.0, 8.0, 6.0]));
    assert_eq!((layers.len(), layers[1]["opacity"].clone()), (3, json!(51)));
    assert!(layers[1]["order"][0].as_i64().unwrap() < 0);
    s.run("ClearBackScene", &[]);
    assert_eq!(s.show().len(), 1);
}

#[test]
fn a_film_stands_where_its_part_does() {
    let mut s = Stage::later();
    s.bench.file("op.mpg", b"film");
    let made = s.call(
        "PartsFunc",
        10,
        &[
            Int(162),
            Row(vec![1, 40, 30, 0, 0, 0, 1, 0]),
            Row(vec![]),
            Row(vec![]),
        ],
    );
    assert_eq!(made.rows[0][7], 1);
    let sprite = s
        .call(
            "PartsFunc",
            10,
            &[Int(163), Row(vec![1, 1, 0]), Row(vec![]), Row(vec![])],
        )
        .rows[0][2];
    s.run("SetComponentPos", &[Int(1), Float(5.0), Float(6.0)]);
    s.update(0);
    assert!(s.show().is_empty());
    for (name, arguments) in [
        ("Load", vec![Text("op.mpg")]),
        ("Run", vec![]),
        ("Draw", vec![Int(sprite)]),
    ] {
        assert_eq!(s.bench.int("DrawMovie", name, &arguments), 1, "{name}");
    }
    let layers = s.show();
    assert_eq!(
        (rects(&layers), layers[0]["paint"]["asset"].clone()),
        (vec![json!([5.0, 6.0, 40.0, 30.0])], json!("film/1"))
    );
    s.run("Release", &[Int(1)]);
    assert!(s.show().is_empty());
    assert!(
        s.bench
            .bridge
            .sact
            .as_ref()
            .unwrap()
            .sprites
            .as_ref()
            .unwrap()
            .get(sprite)
            .is_none()
    );
}

#[test]
fn a_part_shows_a_scene() {
    let mut stage = Stage::later();
    let room: [(&str, &[u8]); 2] = [
        ("room\\room.POL", &super::super::reign::tests::plate()),
        ("room\\skin.png", &picture([2, 2], RED)),
    ];
    stage
        .bench
        .file("Data/3DData.red", &super::super::aar::tests::archive(&room));
    assert_eq!(
        stage.ask("Parts_GetParts3DLayerPluginID", &[Int(5), Int(1)]),
        -1
    );
    assert_eq!(
        stage.ask("Parts_CreateParts3DLayerPluginID", &[Int(5), Int(1)]),
        1
    );
    assert_eq!(
        stage.ask("Parts_CreateParts3DLayerPluginID", &[Int(5), Int(1)]),
        0
    );
    let scene = stage.ask("Parts_GetParts3DLayerPluginID", &[Int(5), Int(1)]);
    let seal = |stage: &mut Stage, name: &str, more: Vec<Arg<'_>>| {
        let arguments = std::iter::once(Int(scene)).chain(more).collect::<Vec<_>>();
        stage
            .bench
            .call("SealEngine", name, 10, &arguments)
            .unwrap()
            .value
            .unwrap()
    };
    seal(
        &mut stage,
        "SetViewport",
        vec![Int(0), Int(0), Int(20), Int(10)],
    );
    seal(
        &mut stage,
        "SetProjection",
        vec![Float(20.), Float(10.), Float(0.1), Float(100.), Float(60.)],
    );
    assert_eq!(seal(&mut stage, "CreateInstance", vec![]), 0);
    seal(&mut stage, "SetInstanceType", vec![Int(0), Int(1)]);
    assert_eq!(
        seal(&mut stage, "LoadInstance", vec![Int(0), Text("room")]),
        1
    );
    seal(
        &mut stage,
        "SetInstancePos",
        vec![Int(0), Float(0.), Float(0.), Float(5.)],
    );
    stage.run("Parts_SetPos", &[Int(5), Int(3), Int(4)]);
    stage.update(0);
    let layers = stage.show();
    assert_eq!(rects(&layers), [json!([3.0, 4.0, 20.0, 10.0])]);
    let (_, image) = stage.bench.host.images.last().unwrap();
    let drawn = crate::library::Canvas::from_resource(image.as_ref()).unwrap();
    assert!(drawn.pixel(10, 5).unwrap()[0] > 60 && drawn.pixel(1, 5).unwrap()[0] == 0);
    // Nothing goes on, so nothing is drawn again.
    stage
        .bench
        .call("MarmotModelEngine", "Update", 0, &[])
        .unwrap();
    stage.show();
    let count = stage.bench.host.images.len();
    stage
        .bench
        .call("MarmotModelEngine", "Update", 0, &[])
        .unwrap();
    stage.show();
    assert_eq!(stage.bench.host.images.len(), count);
    seal(&mut stage, "Suspend", vec![]);
    assert!(stage.show().is_empty());
    seal(&mut stage, "Resume", vec![]);
    assert_eq!(stage.show().len(), 1);
    // The scene goes with its part.
    stage.run("Parts_ReleaseParts", &[Int(5)]);
    assert!(stage.show().is_empty());
    assert_eq!(seal(&mut stage, "IsExistPlugin", vec![]), 0);
}
