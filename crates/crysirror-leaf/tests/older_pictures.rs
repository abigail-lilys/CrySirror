// SPDX-License-Identifier: MPL-2.0
//! What the older generation does to its pictures: waves, lenses, films of its own, and
//! pictures out of parts.
mod common;

use common::{
    Folder,
    older::{A, A::N, A::R, S, bmp, drawn, engine, f, flat, kcap, names, open, pass, say, sdt},
};
use crysirror_leaf::{
    bend::Bend,
    engine::Request,
    lf::{
        Game,
        engine::{Engine, Wait},
    },
    lzss,
    scene::{Asset, Layer, Paint},
};
use std::sync::Arc;

/// Four pictures of 4 by 2 pixels, 30 in a second; only the first one stands alone.
fn film() -> Vec<u8> {
    let mut out = vec![0, 0, 0, 0, 8, 30, 1, 0, 4, 0, 0, 0, 2, 0, 0, 0];
    for frame in 0..4u8 {
        let mut picture = vec![0; 1024];
        picture[4..7].copy_from_slice(&[10, 20, 30]);
        let mut pixels = [if frame == 0 { 1 } else { 0xff }; 8];
        pixels[usize::from(frame)] = 0;
        picture.extend(pixels);
        let packed = lzss::pack(&picture);
        out.extend((packed.len() as u32 + 8).to_le_bytes());
        out.extend(u32::from(frame == 0).to_le_bytes());
        out.extend(packed);
    }
    out
}

/// The common animation, which says 7 when its first picture comes.
fn walker() -> Vec<u8> {
    let mut out = common::animation("tc.tga");
    let step = [1u8, 0, 0, 0, 2, 0, 0, 0];
    let at = out.windows(8).position(|part| part == step).unwrap();
    out[at + 6] = 7;
    out
}

fn pictures(code: &[Vec<S>]) -> Arc<Game> {
    let game = |scripts| Folder::default().with("sdt.pak", scripts);
    let script = sdt(code);
    let scripts = kcap(&[("EV_0301MORNING.sdt", &script, true)]);
    let (red, tile) = (bmp([800, 600], [200, 0, 0]), bmp([64, 64], [0, 0, 200]));
    let image = common::tga([8, 4], 32, [0, 200, 0, 255]);
    let (walker, film) = (walker(), film());
    open(
        game(scripts)
            .with("bak.pak", kcap(&[("b010000.bmp", &red, true)]))
            .with(
                "grp.pak",
                kcap(&[
                    ("tb03000.bmp", &tile, true),
                    ("tb03001.ani", &walker, true),
                    ("tc0100002.ani", &walker, true),
                    ("tc.tga", &image, true),
                ]),
            )
            .with("mov.pak", kcap(&[("small.ani", &film, false)])),
    )
}

/// Until a page of text. Says how many ticks it took, and looks at every picture.
fn run(engine: &mut Engine, game: &Game, mut look: impl FnMut(&[Layer])) -> usize {
    for ticks in 0..2000 {
        if engine.wait() == Some(&Wait::Page) {
            return ticks;
        }
        look(&drawn(engine, game));
        pass(engine, game, 1);
    }
    panic!("still waiting for {:?}", engine.wait());
}

fn bends(layers: &[Layer]) -> Vec<Bend> {
    let all = flat(layers);
    all.iter().filter_map(|layer| layer.filter.bend).collect()
}

fn page(engine: &mut Engine, game: &Game) {
    engine.go_on();
    engine.go_on();
    pass(engine, game, 1);
}

#[test]
fn backgrounds_bend() {
    let game = pictures(&[
        f("B", &[N(-2), N(10), N(0), N(0)]),
        f("WE", &[N(100), N(10), N(1)]),
        say("水", 1),
        f("WE", &[N(50), N(0)]),
        say("波", 2),
        f("WER", &[]),
        f("SetWarp", &[N(1), N(255), N(10), N(2)]),
        say("終", 3),
        f("SetRipple", &[N(10), N(10), N(100)]),
        f("WaitRipple", &[]),
        f("SetRippleLost", &[]),
        say("沈", 4),
        f("B", &[N(20), N(10), N(0), N(20)]),
        f("B", &[N(15), N(10), N(0), N(20)]),
        f("B", &[N(21), N(10), N(0), N(20)]),
        f("B", &[N(22), N(10), N(0), N(20)]),
        say("替", 5),
    ]);
    let mut engine = engine(&game);
    let mut most: f32 = 0.0;
    let time = run(&mut engine, &game, |layers| {
        for bend in bends(layers) {
            let Bend::Water { much, .. } = bend else {
                panic!("{bend:?}");
            };
            most = most.max(much);
        }
    });
    assert!((20..24).contains(&time), "{time}");
    assert!((most - 100.0 / 256.0).abs() < 0.03, "{most}");
    page(&mut engine, &game);
    run(&mut engine, &game, |_| ());
    let layers = drawn(&engine, &game);
    let all = bends(&layers);
    assert!(
        matches!(all[..], [Bend::Waves { height, .. }] if height == 5.0),
        "{all:?}"
    );
    page(&mut engine, &game);
    let mut lenses = Vec::new();
    let time = run(&mut engine, &game, |layers| lenses.extend(bends(layers)));
    assert!((38..42).contains(&time), "{time}");
    let pull = |bend: &Bend| match bend {
        Bend::Lens {
            pull, round: true, ..
        } => *pull,
        other => panic!("{other:?}"),
    };
    let pulls: Vec<_> = lenses.iter().map(pull).collect();
    let far = pulls.iter().fold(0f32, |far, pull| far.max(pull.abs()));
    assert_eq!(far, 64.0);
    assert!(pulls.iter().any(|pull| *pull < -60.0));
    assert!(bends(&drawn(&engine, &game)).is_empty());
    page(&mut engine, &game);
    // A ring of 100 grows by two in a tick; then the picture sinks.
    let time = run(&mut engine, &game, |_| ());
    assert!((172..182).contains(&time), "{time}");
    page(&mut engine, &game);
    let mut kinds = Vec::new();
    run(&mut engine, &game, |layers| {
        for bend in bends(layers) {
            let kind = std::mem::discriminant(&bend);
            if kinds.last() != Some(&kind) {
                kinds.push(kind);
            }
        }
    });
    let expected = [
        Bend::Lines {
            width: 0.0,
            turn: 0.0,
        },
        Bend::Apart(0.0),
        Bend::Specks { much: 0.0, seed: 0 },
        Bend::Rings(0.0),
    ];
    assert_eq!(kinds, expected.map(|bend| std::mem::discriminant(&bend)));
}

#[test]
fn films_of_the_engine_play_in_slots() {
    let game = pictures(&[
        f("SetBmpAnime", &[N(2), A::S("small.ani"), N(20), N(0), N(2)]),
        f("WaitBmpAnime", &[N(2)]),
        say("終", 1),
    ]);
    let mut engine = engine(&game);
    let mut frames = Vec::new();
    let time = run(&mut engine, &game, |layers| {
        for layer in flat(layers) {
            if let Paint::Image { asset, .. } = &layer.paint {
                let Asset::Reel { frame, key, .. } = asset else {
                    panic!("{asset:?}");
                };
                assert_eq!(*key, Some([0; 3]));
                if frames.last() != Some(frame) {
                    frames.push(*frame);
                }
                let image = game.image(asset).unwrap().unwrap();
                let gone = image.rgba.chunks(4).filter(|pixel| pixel[3] == 0);
                assert_eq!(gone.count(), *frame as usize + 1);
            }
        }
    });
    assert_eq!(frames, [0, 1, 2, 3, 0, 1, 2, 3]);
    assert!((15..19).contains(&time), "{time}");
}

#[test]
fn pictures_are_put_together_from_parts() {
    let game = pictures(&[
        f("B", &[N(-2), N(10), N(0), N(0)]),
        f("SetChipBack", &[N(3), N(100), N(0), N(640), N(352)]),
        f(
            "SetChipParts",
            &[
                N(0),
                N(0),
                N(8),
                N(64),
                N(64),
                N(64),
                N(20),
                N(50),
                N(-1),
                N(0),
                N(0),
            ],
        ),
        f(
            "SetChipParts",
            &[
                N(1),
                N(300),
                N(0),
                N(8),
                N(4),
                N(0),
                N(1),
                N(100),
                N(-1),
                N(4),
                N(0),
            ],
        ),
        f("SetChipChar", &[N(1), N(2), N(200), N(50), N(0), N(0)]),
        f("SetSoundEvent", &[N(1), N(7), N(40), N(-1), N(-1), N(-1)]),
        f("SetSoundEventVolume", &[N(1), N(7), N(-1), N(99)]),
        f("ShowChipBack", &[N(1), N(20)]),
        f("SetChipCharRev", &[N(1), N(1)]),
        f("SetChipCharMove2", &[N(1), N(20), N(0), N(10)]),
        f("WaitChipCharMove", &[N(1)]),
        f("SetChipScroll", &[N(140), N(0), N(10), N(1)]),
        f("WaitChipScroll", &[]),
        f("GetChipCharMove", &[N(1), R(1), R(2)]),
        f("SetFlag", &[N(60), R(1)]),
        f("WaitChipCharRepeat", &[N(1)]),
        f("WaitChipCharAni", &[N(1)]),
        say("地図", 1),
        f("B", &[N(1), N(10), N(0), N(20)]),
        say("終", 2),
    ]);
    let mut engine = engine(&game);
    let mut both = 0;
    let mut heard = Vec::new();
    for _ in 0..600 {
        if engine.wait() == Some(&Wait::Page) {
            break;
        }
        let layers = drawn(&engine, &game);
        let names = names(&flat(&layers));
        let old = names.iter().any(|name| name == "b010000.bmp");
        both += usize::from(old && names.iter().any(|name| name == "tb03000.bmp"));
        pass(&mut engine, &game, 1);
        heard.extend(engine.take_requests());
    }
    assert_eq!(engine.wait(), Some(&Wait::Page));
    // 20 thirtieths of a second, without the first and the last picture.
    assert!((38..=40).contains(&both), "{both}");
    let noise = |request: &Request| match request {
        Request::Noise { sound, volume, .. } => Some((*sound, *volume)),
        _ => None,
    };
    let noises: Vec<_> = heard.iter().filter_map(noise).collect();
    assert!(noises.len() > 5 && noises.iter().all(|noise| *noise == (40, 99)));
    assert_eq!(engine.progress.flag(60), 220);
    let layers = drawn(&engine, &game);
    let all = flat(&layers);
    let place = |name: &str| -> Vec<[f32; 4]> {
        let named = all.iter().filter(|layer| names(&[**layer]) == [name]);
        named.map(|layer| layer.rect).collect()
    };
    // The view is at 140, and this part goes half as far.
    let tiles = place("tb03000.bmp");
    assert_eq!(tiles.first(), Some(&[-6.0, 40.0, 64.0, 64.0]), "{tiles:?}");
    assert_eq!(tiles.len(), 11);
    let small = place("tc.tga");
    assert_eq!(small.len(), 2, "a part and the figure: {small:?}");
    // The figure is behind the part; mirrored, its piece lies left of its place.
    assert_eq!(
        small[0],
        [220.0 - 140.0 - 3.0 - 4.0, 50.0 + 32.0 + 5.0, 4.0, 4.0]
    );
    assert_eq!(small[1][..2], [300.0 - 140.0 + 3.0, 37.0]);
    page(&mut engine, &game);
    run(&mut engine, &game, |_| ());
    let layers = drawn(&engine, &game);
    assert_eq!(names(&flat(&layers)), ["b010000.bmp"]);
}

#[test]
fn a_story_goes_on_in_a_picture_out_of_parts() {
    let game = pictures(&[
        f("SetChipBack", &[N(3), N(0), N(0), N(640), N(352)]),
        f("SetChipChar", &[N(1), N(2), N(200), N(50), N(0), N(0)]),
        f("SetChipCharMoveSpeed", &[N(1), N(150), N(0), N(0)]),
        f("SetPotaPota", &[N(0), N(5), N(10)]),
        f("ShowChipBack", &[N(-1)]),
        say("歩", 1),
        say("次", 2),
    ]);
    let mut engine = engine(&game);
    run(&mut engine, &game, |_| ());
    let saved = engine.save().unwrap();
    let mut again = Engine::load(&saved, &game, engine.progress.clone()).unwrap();
    let at = |engine: &Engine| engine.stage().chips.as_ref().unwrap().people[0].way.at[0];
    let before = at(&again);
    assert_eq!(before, at(&engine));
    pass(&mut again, &game, 10);
    assert_eq!(at(&again), before + 15.0);
}

#[test]
fn nothing_of_a_picture_that_sank_comes_back() {
    let game = pictures(&[
        f("B", &[N(-2), N(10), N(0), N(0)]),
        f("SetRippleLost", &[]),
        f("SetChipBack", &[N(3), N(0), N(0), N(640), N(352)]),
        f("ShowChipBack", &[N(1), N(20)]),
        say("終", 1),
    ]);
    let mut engine = engine(&game);
    let mut after = 0;
    for _ in 0..400 {
        if engine.wait() == Some(&Wait::Page) {
            break;
        }
        if engine.stage().chips.is_some() {
            let layers = drawn(&engine, &game);
            assert!(!names(&flat(&layers)).contains(&"b010000.bmp".to_owned()));
            after += 1;
        }
        pass(&mut engine, &game, 1);
    }
    assert!(after > 10 && engine.wait() == Some(&Wait::Page));
}
