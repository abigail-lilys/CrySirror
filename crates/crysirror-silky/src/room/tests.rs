use super::*;
use crate::story::Scene;

pub(super) mod message_services;
mod apartment;
mod chapter_two;
mod chapter_end;
mod chapter_three;
mod chapter_four;

// Generate the opening label table and a single action wait, without game data.
fn action_script(group: i32, service: i32) -> Result<Module> {
    let last = crate::story::MESSAGES as u32;
    let mut bytes = (last + 1).to_le_bytes().to_vec();
    bytes.extend([0; 4]);
    for i in 0..=last {
        bytes.extend((i * 5).to_le_bytes());
    }
    for i in 0..=last {
        bytes.push(0x19);
        bytes.extend(i.to_be_bytes());
    }
    let mut emit = |args: &[i32], opcode| {
        for arg in args {
            bytes.push(0x32);
            bytes.extend(arg.to_be_bytes());
        }
        bytes.push(opcode);
    };
    emit(&[1, 0], 0x0c); // enable the first action
    emit(&[1, 10, group - 10], 0x34);
    emit(&[service], 0x18);
    bytes.push(0);
    Module::parse("01.MES", bytes)
}

fn action_fixture() -> Result<(Module, Library, Room)> {
    let script = action_script(42, 29)?;
    let library = Library::load(Module::parse("LIBLARY.LIB", vec![0; 9])?)?;
    let scene = Scene {
        background: "silky/layer/ROOM.AKB".into(),
        ..Scene::default()
    };
    let room = Room::enter(&script, &library, &scene)?;
    Ok((script, library, room))
}

#[test]
fn room_checkpoint_checks_the_suspended_call_before_replacing_a_live_choice() -> Result<()> {
    let (script, library, live) = action_fixture()?;
    let bytes = live.checkpoint()?;
    let mut copy = Room::decode_checkpoint(&bytes)?;
    copy.validate(&script, &library)?;
    assert_eq!(copy.wait, Wait::Action([true, false, false, false]));
    let mut broken = bytes.clone();
    *broken.last_mut().unwrap() ^= 1;
    assert!(Room::decode_checkpoint(&broken).is_err());
    copy.scenario = "01_02.MES".into();
    assert!(copy.validate(&script, &library).is_err());
    copy.scenario = script.name().into();
    copy.wait = Wait::Action([true, true, true, false]);
    assert!(copy.validate(&script, &library).is_err());
    assert_eq!(live.checkpoint()?, bytes);
    Ok(())
}

#[test]
fn sk02_preserves_optional_seed_and_checks_each_variable_bank() -> Result<()> {
    let (script, library, live) = action_fixture()?;
    let original = live.checkpoint()?;
    let mut saved = Room::decode_checkpoint(&original)?;
    assert_eq!(saved.vm.random_seed, None);
    assert!(
        serde_json::to_value(&saved.vm)?
            .get("random_seed")
            .is_none()
    );

    saved.vm.random_seed = Some(5489);
    let mut banks = serde_json::to_value(&saved.vm.vars)?;
    banks["extended_bytes"] = serde_json::json!({"16383": 1, "16384": 2, "65535": 255});
    banks["bytes"]["16383"] = 42.into();
    saved.vm.vars = serde_json::from_value(banks.clone())?;
    let data = saved.checkpoint()?;
    let copy = Room::decode_checkpoint(&data)?;
    copy.validate(&script, &library)?;
    assert_eq!(copy.vm.random_seed, Some(5489));
    assert_eq!(serde_json::to_value(&copy.vm.vars)?, banks);
    assert_eq!(copy.checkpoint()?, data);

    let mut negative = banks.clone();
    negative["extended_bytes"]["-1"] = 1.into();
    assert!(serde_json::from_value::<crate::mes::machine::Variables>(negative).is_err());
    for (bank, index) in [
        ("extended_bytes", "65536"),
        ("bytes", "16384"),
        ("words", "16384"),
    ] {
        let mut invalid = banks.clone();
        invalid[bank][index] = 1.into();
        saved.vm.vars = serde_json::from_value(invalid)?;
        let detached = Room::decode_checkpoint(&saved.checkpoint()?)?;
        assert!(detached.validate(&script, &library).is_err());
    }
    assert_eq!(live.checkpoint()?, original);
    Ok(())
}

#[test]
fn room_label_must_own_the_suspended_instruction_even_with_a_valid_digest() -> Result<()> {
    let (script, library, mut room) = action_fixture()?;
    room.vm.label = Some(crate::story::MESSAGES as i32 - 1);
    let saved = Room::decode_checkpoint(&room.checkpoint()?)?;
    assert!(saved.validate(&script, &library).is_err());
    Ok(())
}

#[test]
fn room_wait_must_match_the_authored_service_and_selector_at_the_saved_pc() -> Result<()> {
    let (_, library, room) = action_fixture()?;
    for script in [action_script(42, 27)?, action_script(10, 29)?] {
        assert_eq!(script.fetch(room.vm.pc)?.0.op, 0x18);
        assert!(room.validate(&script, &library).is_err());
    }
    Ok(())
}

#[test]
fn detached_restore_rejects_absent_scene_assets_before_installation() -> Result<()> {
    use crysirror_core::{
        Error,
        path::{Mount, VfsPath},
    };

    struct Assets;
    impl ClientStorage for Assets {
        fn read(&self, path: &VfsPath) -> crysirror_core::Result<Vec<u8>> {
            assert_eq!(path.mount(), Mount::Asset);
            match path.relative() {
                "silky/layer/ROOM.AKB" => Ok(b"AKB \0\x05\xd0\x02".to_vec()),
                _ => Err(Error::NotFound),
            }
        }
        fn write_atomic(&self, _: &VfsPath, _: &[u8]) -> crysirror_core::Result<()> {
            panic!("restore must not write slots")
        }
        fn remove(&self, _: &VfsPath) -> crysirror_core::Result<()> {
            panic!("restore must not remove slots")
        }
        fn list(&self, _: Mount, _: &str) -> crysirror_core::Result<Vec<String>> {
            Err(Error::NotFound)
        }
    }

    let (_, _, live) = action_fixture()?;
    let bytes = live.checkpoint()?;
    let mut copy = Room::decode_checkpoint(&bytes)?;
    copy.restore_assets(&Assets)?;
    copy.scene.background = "silky/layer/LOST.AKB".into();
    assert!(copy.restore_assets(&Assets).is_err());
    let mut copy = Room::decode_checkpoint(&bytes)?;
    copy.scene.portrait = Some("silky/data/LOST.PSB".into());
    assert!(copy.restore_assets(&Assets).is_err());
    let mut copy = Room::decode_checkpoint(&bytes)?;
    copy.scene.music = Some(3);
    assert!(copy.restore_assets(&Assets).is_err());
    let mut copy = Room::decode_checkpoint(&bytes)?;
    copy.retained_lip_banks = Some(["silky/data/LOST.PSB".into(), "silky/data/OTHER.PSB".into()]);
    assert!(copy.restore_assets(&Assets).is_err());
    let mut copy = Room::decode_checkpoint(&bytes)?;
    copy.revealed_strips.push(("silky/layer/LOST.AKB".into(), [0, 0, 32, 32]));
    assert!(copy.restore_assets(&Assets).is_err());
    let mut copy = Room::decode_checkpoint(&bytes)?;
    // A canvas header alone is insufficient for a cut-in. Its crop must be present.
    copy.cut_in_surface = Some(copy.scene.background.clone());
    assert!(copy.restore_assets(&Assets).is_err());
    let mut copy = Room::decode_checkpoint(&bytes)?;
    copy.page = Some(crate::story::Page {
        scene: copy.scene.clone(),
        voice: Some("silky/voice/LOST.OGG".into()),
        lip_curve: None,
        mouth: Vec::new(),
        effect: None,
        stop_effect: false,
        pc: copy.vm.pc,
        text: "test".into(),
        speaker: None,
    });
    assert!(copy.restore_assets(&Assets).is_err());
    assert_eq!(live.checkpoint()?, bytes);
    Ok(())
}

#[test]
#[ignore = "requires installed Kimaten scripts"]
fn installed_module_boundary_dispatches_the_cafe_prelude_before_label_zero() -> Result<()> {
    let root = std::path::PathBuf::from(std::env::var_os("KIMATEN_SCENE_SCRIPTS").unwrap());
    let load = |name: &str| Module::parse(name, std::fs::read(root.join(name))?);
    let opening = load("01.MES")?;
    let library = Library::load(load("LIBLARY.LIB")?)?;
    let mut room = Room::enter(&opening, &library, &Scene::default())?;
    // A module-boundary diagnostic, independent of the normal New Game route.
    room.vm = Machine::new(0x32346);
    room.read_labels.insert(144);
    room.drive(&opening, &library)?;
    assert_eq!(room.wait, Wait::LoadModule("silky/script/01_02.MES".into()));
    assert_eq!(room.vm.pc, 0x3235b);
    room.module_loaded(&opening, &library, load("01_02.MES")?)?;
    assert_eq!(room.scenario, "01_02.MES");
    assert_eq!(room.vm.label, None);
    assert!(room.read_labels.is_empty());
    assert!(room.previous_reads["01.MES"].contains(&144));
    assert_eq!((room.vm.pc, &room.wait), (0x75, &Wait::Frame));
    Ok(())
}

#[test]
fn input_uses_authored_hit_rects_and_numbered_pixels_without_advancing_blank_cells() {
    let mut bytes = vec![0u8; (CANVAS[0] * CANVAS[1]) as usize];
    bytes[4 * 1280 + 7] = 3;
    bytes[4 * 1280 + 8] = 255;
    let masks = BTreeMap::from([("map".to_owned(), bytes)]);
    let actions = vec![
        Area {
            id: 0,
            rect: [10, 11, 20, 30],
        },
        Area {
            id: 1,
            rect: [40, 41, 10, 10],
        },
        Area {
            id: 256,
            rect: [1100, 680, 52, 38],
        },
    ];
    let hotspot_controls = vec![Area {
        id: 256,
        rect: [1090, 660, 78, 57],
    }];
    let maps = Maps {
        masks,
        actions,
        hotspot_controls,
        evidence_controls: vec![
            Area { id: 0, rect: [200, 10, 80, 80] },
            Area { id: 1, rect: [300, 10, 80, 80] },
            Area { id: 2, rect: [400, 10, 80, 80] },
            Area { id: 0xf07, rect: [500, 10, 80, 80] },
        ],
        navigation_controls: vec![
            Area { id: 0, rect: [100, 100, 80, 120] },
            Area { id: 5, rect: [500, 100, 80, 120] },
            Area { id: 256, rect: [900, 600, 80, 50] },
        ],
        notebook_controls: Vec::new(),
        highlights: Default::default(),
    };
    for cancel in [false, true] {
        let wait = Wait::Navigation { enabled: [false, false, false, false, false, true], marked: [false; 6], cancel };
        assert_eq!(maps.at(&wait, 100, 100), None);
        assert_eq!(maps.at(&wait, 500, 100), Some(6));
        assert_eq!(maps.at(&wait, 900, 600), cancel.then_some(100));
        assert_eq!(maps.at(&wait, 580, 100), None);
    }
    let compact = Wait::Action([false, true, false, false]);
    assert_eq!(maps.at(&compact, 10, 11), Some(2));
    assert_eq!(maps.at(&compact, 40, 41), None);
    let items = Wait::Evidence([false, true, false, false, true]);
    assert_eq!(maps.at(&items, 200, 10), Some(2));
    assert_eq!(maps.at(&items, 379, 89), Some(5));
    for (x, y) in [(280, 10), (379, 90), (400, 10), (500, 10), (10, 11)] {
        assert_eq!(maps.at(&items, x, y), None);
    }
    let wait = Wait::Action([true, false, false, false]);
    assert_eq!(maps.at(&wait, 10, 11), Some(1));
    for (x, y) in [(30, 11), (40, 41), (0, -1)] {
        assert_eq!(maps.at(&wait, x, y), None);
    }
    let wait = Wait::Hotspot {
        member: "map".into(),
        count: 4,
    };
    assert_eq!(maps.at(&wait, 7, 4), Some(3));
    assert_eq!(maps.at(&wait, 1101, 682), Some(100));
    assert_eq!(maps.at(&wait, 1091, 661), Some(100));
    for (x, y) in [(6, 4), (8, 4), (1280, 4), (0, 720), (-1, 0)] {
        assert_eq!(maps.at(&wait, x, y), None);
    }
}

#[test]
#[ignore = "needs original Kimaten MES and LIB files"]
fn installed_menu_cancel_and_positive_click_follow_the_real_script() {
    let d = std::path::PathBuf::from(std::env::var_os("KIMATEN_SCENE_SCRIPTS").unwrap());
    let load = |n: &str| Module::parse(n, std::fs::read(d.join(n)).unwrap()).unwrap();
    let script = load("01.MES");
    let library = Library::load(load("LIBLARY.LIB")).unwrap();
    let scene = Scene {
        background: "silky/layer/BG009_03.AKB".into(),
        ..Scene::default()
    };
    let mut room = Room::enter(&script, &library, &scene).unwrap();
    let settle = |room: &mut Room| {
        for _ in 0..32 {
            if room.wait != Wait::Frame {
                return;
            }
            room.reply(&script, &library, None).unwrap();
        }
        panic!("room did not reach an input wait");
    };
    let action = Wait::Action([true, false, false, false]);
    settle(&mut room);
    let roundtrip = |room: &Room| {
        let bytes = room.checkpoint().unwrap();
        let restored = Room::decode_checkpoint(&bytes).unwrap();
        restored.validate(&script, &library).unwrap();
        assert_eq!(restored.checkpoint().unwrap(), bytes);
        let mut damaged = bytes;
        *damaged.last_mut().unwrap() ^= 1;
        assert!(Room::decode_checkpoint(&damaged).is_err());
        restored
    };
    room = roundtrip(&room);
    assert_eq!(room.wait, action);
    assert_eq!((room.vm.pc, room.scene.music), (0xa3c8, Some(1)));
    assert!(room.reply(&script, &library, Some(2)).is_err());
    for answer in [100, 4] {
        room.reply(&script, &library, Some(1)).unwrap();
        settle(&mut room);
        assert_eq!((room.vm.pc, room.vm.label), (0xa4b4, Some(145)));
        assert_eq!(
            room.wait,
            Wait::Hotspot {
                member: "BG009_03_A.CAREA".into(),
                count: 4
            }
        );
        room = roundtrip(&room);
        room.reply(&script, &library, Some(answer)).unwrap();
        settle(&mut room);
        if answer == 100 {
            assert_eq!(room.wait, action);
            assert_eq!(room.vm.vars.byte(106), 0);
        }
    }
    let page = room.page.as_ref().unwrap();
    assert_eq!(room.vm.label, Some(149));
    assert!(page.text.chars().count() > 4);
    assert_eq!(page.voice.as_deref(), Some("silky/voice/KT_A0024.OGG"));
    assert_eq!(page.lip_curve.as_deref(), Some("silky/data/KT_A0024.CSV"));
    assert_eq!(page.scene.pose, Some(147));
    assert_eq!(page.scene.standing_x(), 400.0);
    assert_eq!(
        page.scene.portrait.as_deref(),
        Some("silky/data/TB00_H0007.PSB")
    );
    room = roundtrip(&room);
    room.reply(&script, &library, None).unwrap();
    assert_eq!(room.vm.label, Some(150));
    for _ in 0..96 {
        if matches!(room.wait, Wait::Action(_)) {
            break;
        }
        assert!(matches!(room.wait, Wait::Message | Wait::Frame));
        room.reply(&script, &library, None).unwrap();
    }
    assert_eq!(room.wait, Wait::Action([true, true, false, false]));
    assert_eq!(room.vm.vars.byte(106), 1);
    assert_eq!(room.scene.background, "silky/layer/BG009_04.AKB");
    let mut restored = roundtrip(&room);
    restored.vm.pc += 1;
    assert!(restored.validate(&script, &library).is_err());
}

#[test]
#[ignore = "requires installed Kimaten scenario and library"]
fn installed_alternate_room_orders_update_only_their_own_hotspot_flags() {
    let root = std::path::PathBuf::from(std::env::var_os("KIMATEN_SCENE_SCRIPTS").unwrap());
    let load = |name: &str| Module::parse(name, std::fs::read(root.join(name)).unwrap()).unwrap();
    let script = load("01.MES");
    let library = Library::load(load("LIBLARY.LIB")).unwrap();
    let scene = Scene {
        background: "silky/layer/BG009_03.AKB".into(),
        ..Default::default()
    };
    let settle = |room: &mut Room| {
        let mut pages = Vec::new();
        for _ in 0..256 {
            match room.wait {
                Wait::Message => pages.push(room.label().unwrap()),
                Wait::Frame => {}
                _ => return pages,
            }
            room.reply(&script, &library, None).unwrap();
        }
        panic!("investigation did not reach a choice");
    };
    // All three labels actually present in the initial map. Label 3 only exists later.
    for (initial, first, order) in [
        (1, 146, [1, 4, 3, 2]),
        (2, 149, [2, 3, 4, 1]),
        (4, 149, [4, 1, 2, 3]),
    ] {
        let mut room = Room::enter(&script, &library, &scene).unwrap();
        settle(&mut room);
        room.reply(&script, &library, Some(1)).unwrap();
        settle(&mut room);
        room.reply(&script, &library, Some(initial)).unwrap();
        assert_eq!(settle(&mut room).first(), Some(&first));
        assert_eq!(room.wait, Wait::Action([true, true, false, false]));
        room.reply(&script, &library, Some(1)).unwrap();
        settle(&mut room);
        for id in order {
            let flag = [103, 100, 101, 102][id as usize - 1];
            let mut first_visit = Vec::new();
            for visit in 1..=2 {
                let before = (100..104)
                    .map(|slot| room.vm.vars.byte(slot))
                    .collect::<Vec<_>>();
                room.reply(&script, &library, Some(id)).unwrap();
                let pages = settle(&mut room);
                assert!(!pages.is_empty());
                if visit == 1 {
                    first_visit = pages;
                } else {
                    assert_ne!(pages, first_visit);
                }
                assert!(matches!(room.wait, Wait::Hotspot { .. }));
                for slot in 100..104 {
                    assert_eq!(
                        room.vm.vars.byte(slot),
                        if slot == flag {
                            visit
                        } else {
                            before[slot - 100]
                        }
                    );
                }
            }
        }
        room.reply(&script, &library, Some(100)).unwrap();
        settle(&mut room);
        assert_eq!(room.wait, Wait::Action([true, true, false, false]));
        assert_eq!(room.vm.vars.byte(104), 0);
        assert_eq!(room.vm.vars.byte(105), 0);
    }
}

#[test]
#[ignore = "requires installed Kimaten scripts and their Data.arc VO members"]
fn installed_first_talk_natural_and_early_advance_reach_the_same_authored_gate() -> Result<()> {
    let root = std::path::PathBuf::from(std::env::var_os("KIMATEN_SCENE_SCRIPTS").unwrap());
    let assets = std::path::PathBuf::from(std::env::var_os("KIMATEN_ROOM_CUES").unwrap());
    let load = |name: &str| Module::parse(name, std::fs::read(root.join(name))?);
    let script = load("01.MES")?;
    let library = Library::load(load("LIBLARY.LIB")?)?;
    let load_cue = |room: &mut Room, name: String| -> Result<()> {
        let bytes = std::fs::read(assets.join(name.rsplit('/').next().unwrap()))?;
        room.voice_loaded(&script, &library, VoiceTrack::from_bytes(name, &bytes)?)
    };
    for early in [true, false] {
        let mut room = Room::enter(
            &script,
            &library,
            &Scene {
                background: "silky/layer/BG009_03.AKB".into(),
                ..Default::default()
            },
        )?;
        let mut answers = [1, 4, 2].into_iter();
        let mut seen = false;
        let mut reached = false;
        for _ in 0..512 {
            match &room.wait {
                Wait::LoadVoice(member) => {
                    let name = member.clone();
                    load_cue(&mut room, name)?;
                    continue;
                }
                Wait::Message if room.label() == Some(345) => {
                    seen = true;
                    let before = room.scene.clone();
                    assert!(!room.tick_voice_track(50)?);
                    if !early {
                        assert!(!room.tick_voice_track(4820)?);
                        assert_eq!(room.scene, before);
                        assert!(room.tick_voice_track(4821)?);
                        assert_eq!(
                            room.scene.portrait.as_deref(),
                            Some("silky/data/TA00_H0813.PSB")
                        );
                        assert_eq!((room.scene.face, room.scene.pose), (Some(1), Some(147)));
                        let saved = room.checkpoint()?;
                        room = Room::decode_checkpoint(&saved)?;
                        room.validate(&script, &library)?;
                        let track = room.voice_track.as_mut().unwrap();
                        let member = track.member().to_owned();
                        let bytes = std::fs::read(assets.join(member.rsplit('/').next().unwrap()))?;
                        track.bind_source(VoiceTrack::from_bytes(member, &bytes)?)?;
                        assert!(!room.tick_voice_track(50_000)?);
                        assert!(!room.tick_voice_track(51_474)?);
                        assert!(room.tick_voice_track(51_475)?);
                    }
                    room.reply(&script, &library, None)?;
                    assert_eq!(room.label(), Some(346));
                    assert_eq!(
                        room.scene.portrait.as_deref(),
                        Some("silky/data/TA00_H0007.PSB")
                    );
                    assert_eq!((room.scene.face, room.scene.idle), (Some(0), Some(168)));
                    continue;
                }
                Wait::Action(_) | Wait::Hotspot { .. } => {
                    if let Some(choice) = answers.next() {
                        room.reply(&script, &library, Some(choice))?;
                    } else {
                        assert_eq!(room.wait, Wait::Action([true, true, false, false]));
                        assert_eq!(
                            (100..=106)
                                .map(|i| room.vm.vars.byte(i))
                                .collect::<Vec<_>>(),
                            [0, 0, 0, 0, 1, 0, 1]
                        );
                        reached = true;
                        break;
                    }
                    continue;
                }
                _ => {}
            }
            room.reply(&script, &library, None)?;
        }
        assert!(
            seen && reached,
            "first Talk did not return to original slot 037's gate"
        );
    }
    Ok(())
}
#[test]
#[ignore = "requires installed Kimaten MES, LIB and voice cues"]
fn installed_move_requires_the_wall_and_four_talks_then_transfers_to_the_cafe() -> Result<()> {
    run_installed_investigation(false)
}

#[test]
#[ignore = "requires installed Kimaten scripts and their Data.arc VO members"]
fn installed_repeated_inspection_selects_the_other_authored_story_branch() -> Result<()> {
    run_installed_investigation(true)
}

fn run_installed_investigation(repeat: bool) -> Result<()> {
    let root = std::path::PathBuf::from(std::env::var_os("KIMATEN_SCENE_SCRIPTS").unwrap());
    let cues = std::path::PathBuf::from(std::env::var_os("KIMATEN_ROOM_CUES").unwrap());
    let load = |name: &str| Module::parse(name, std::fs::read(root.join(name))?);
    let script = load("01.MES")?;
    let library = Library::load(load("LIBLARY.LIB")?)?;
    let scene = Scene {
        background: "silky/layer/BG009_03.AKB".into(),
        ..Default::default()
    };
    let mut room = Room::enter(&script, &library, &scene)?;
    let route: &[i32] = if repeat {
        &[1, 4, 1, 3, 3, 3, 100, 2, 2, 2, 2, 1, 4, 3]
    } else {
        &[1, 4, 2, 2, 2, 2, 1, 4, 3]
    };
    let mut answers = route.iter().copied().peekable();
    let mut changes = Vec::new();
    let mut saw_move_dialogue = false;
    let mut saw_wipe = false;
    let mut cafe_labels = Vec::new();
    let mut notice_batches = Vec::new();
    let mut hint_seen = false;
    for _ in 0..8192 {
        if let Some(change) = &mut room.standing_change {
            let old = change.source.portrait.clone().unwrap();
            let new = room.scene.portrait.clone().unwrap();
            assert_eq!((change.step, change.steps), (0, 16));
            change.step = 8;
            assert_eq!(
                (change.channel(128, 255), change.channel(255, 128)),
                (191, 192)
            );
            assert_eq!((change.channel(255, 0), change.channel(0, 255)), (128, 127));
            changes.push((change.pc, old, new));
            let saved = Room::decode_checkpoint(&room.checkpoint()?)?;
            saved.validate(&script, &library)?;
            assert_eq!(saved.standing_change.unwrap().step, 8);
            room.standing_change = None;
        }
        match &room.wait {
            Wait::CutIn { entering, step } => {
                assert_eq!(*step, 0);
                room.wait = Wait::CutIn { entering: *entering, step: 8 };
                room.reply(&script, &library, None)?;
            }
            Wait::MessageFaceFade { steps, .. } => {
                let len = *steps;
                let Wait::MessageFaceFade { step, .. } = &mut room.wait else { unreachable!() };
                *step = len;
                room.reply(&script, &library, None)?;
            }
            Wait::ShowNotices => {
                assert!(room.notebook_acquired());
                assert_eq!(room.scenario, "01_02.MES");
                notice_batches.push(room.notices.clone());
                room.reply(&script, &library, None)?;
            }
            Wait::NotebookHint => {
                assert_eq!(notice_batches.len(), 1);
                hint_seen = true;
                room.reply(&script, &library, None)?;
            }
            Wait::AutoRead => room.reply(&script, &library, Some(0))?,
            Wait::Surface => {
                let (destination, tween) = room.surface_tween().unwrap();
                assert_eq!(room.scene.background, "silky/layer/BG002_02.AKB");
                assert_eq!(destination, "silky/layer/BG002_01.AKB");
                assert_eq!(tween.rule, Some(19));
                assert!(room.reply(&script, &library, None).is_err());
                for _ in 0..16 {
                    room.advance_surface(false)?;
                }
                saw_wipe = true;
                room.reply(&script, &library, None)?;
            }
            Wait::LoadModule(path) => {
                assert!(saw_move_dialogue && saw_wipe);
                assert_eq!(path, "silky/script/01_02.MES");
                room.module_loaded(&script, &library, load("01_02.MES")?)?;
            }
            Wait::Cover { .. } => {
                let Wait::Cover { step, steps, .. } = &mut room.wait else {
                    unreachable!()
                };
                *step = *steps;
                room.reply(&script, &library, None)?;
            }
            Wait::Action(_) | Wait::Hotspot { .. } => {
                if answers.len() == 3 {
                    assert_eq!(room.wait, Wait::Action([true, true, false, false]));
                    assert_eq!(room.vm.vars.byte(104), 4);
                    assert_eq!(changes.len(), 2);
                    assert_eq!(changes[0].0, 0x2884d);
                    assert_eq!(changes[1].0, 0x298b0);
                    assert!(changes[0].1.contains("TA00_") && changes[0].2.contains("TB01_"));
                    assert!(changes[1].1.contains("TB01_") && changes[1].2.contains("TB00_"));
                } else if answers.len() == 1 && answers.peek() == Some(&3) {
                    assert_eq!(room.wait, Wait::Action([true, true, true, false]));
                    assert_eq!(
                        (100..=106)
                            .map(|i| room.vm.vars.byte(i))
                            .collect::<Vec<_>>(),
                        [0, if repeat { 3 } else { 0 }, 1, 0, 4, 1, 1]
                    );
                }
                room.reply(
                    &script,
                    &library,
                    Some(answers.next().context("unexpected room choice")?),
                )?;
            }
            Wait::Message => {
                let active = room.loaded_module.as_deref().unwrap_or(&script);
                assert_eq!(room.vm.validate_wait(active, &library)?, 22);
                if room.scenario == "01.MES" && room.label() == Some(445) {
                    assert_eq!(answers.len(), 0);
                    saw_move_dialogue = true;
                }
                if room.scenario == "01_02.MES" {
                    cafe_labels.push(room.label());
                    if room.label() == Some(85) {
                        assert!(cafe_labels.ends_with(&[Some(83), Some(84), Some(85)]));
                        assert!(!room.notebook_acquired());
                    }
                    if room.label() == Some(184) {
                        assert!(hint_seen);
                        assert_eq!(
                            notice_batches.iter().map(Vec::len).collect::<Vec<_>>(),
                            [1, 6]
                        );
                        assert!(notice_batches[0][0].contains("捜査手帳"));
                        assert_eq!(
                            (0..7).map(|row| room.entry_status(row)).collect::<Vec<_>>(),
                            [2, 2, 2, 2, 2, 2, 0]
                        );
                        let mut book = notebook::Notebook::default();
                        book.select(&mut room, 0)?;
                        book.select(&mut room, 6)?;
                        assert_eq!(book.selected, Some(0));
                        assert_eq!(book.body(), Some((991, 276)));
                        book.select(&mut room, 1)?;
                        book.body_scroll(5000);
                        assert_eq!(book.scroll, 117);
                        let mut saved = Room::decode_checkpoint(&room.checkpoint()?)?;
                        saved.loaded_module = room.loaded_module.clone();
                        saved.validate(&script, &library)?;
                        assert_eq!(
                            (0..7)
                                .map(|row| saved.entry_status(row))
                                .collect::<Vec<_>>(),
                            [1, 1, 2, 2, 2, 2, 0]
                        );
                        room = saved;
                    }
                    let label = room.label().unwrap();
                    if label == 215 && repeat {
                        let before = room.message_face.as_ref().unwrap().scene.clone();
                        assert!(!room.tick_voice_track(1_000)?);
                        assert!(!room.tick_voice_track(4_749)?);
                        assert_eq!(room.message_face.as_ref().unwrap().scene, before);
                        let mut restored = Room::decode_checkpoint(&room.checkpoint()?)?;
                        restored.loaded_module = room.loaded_module.clone();
                        restored.validate(&script, &library)?;
                        let track = restored.voice_track.as_mut().unwrap();
                        let name = track.member().to_owned();
                        let bytes = std::fs::read(cues.join(name.rsplit('/').next().unwrap()))?;
                        track.bind_source(VoiceTrack::from_bytes(name, &bytes)?)?;
                        assert!(!restored.tick_voice_track(50_000)?);
                        assert!(restored.tick_voice_track(50_001)?);
                        let face = &restored.message_face.as_ref().unwrap().scene;
                        assert_eq!(face.idle, Some(172));
                        assert!(!restored.tick_voice_track(50_002)?);
                        room = restored;
                    }
                    if matches!(label, 204 | 205 | 206 | 224 | 237 | 238) {
                        match label {
                            204 | 206 | 238 => assert!(room.message_face.is_none()),
                            205 | 237 => {
                                let face = room.message_face.as_ref().unwrap();
                                assert!(face.visible);
                                assert_eq!(face.scene.face, Some(if label == 205 { 0 } else { 5 }));
                                assert_eq!(face.scene.pose, Some(if label == 205 { 110 } else { 183 }));
                            }
                            224 => assert!(room.scene.portrait.is_some()),
                            _ => unreachable!(),
                        }
                        let mut restored = Room::decode_checkpoint(&room.checkpoint()?)?;
                        restored.loaded_module = room.loaded_module.clone();
                        restored.validate(&script, &library)?;
                        room = restored;
                    }
                    if label == 238 {
                        assert_eq!(room.scene.background, "silky/layer/BG009_00B.AKB");
                        assert_eq!(room.cut_in_layer.as_deref(), Some("silky/layer/HG020400_01.AKB"));
                        assert!(!repeat);
                        assert!(cafe_labels.ends_with(&[Some(234), Some(237), Some(238)]), "scenario waits: {cafe_labels:?}");
                        assert_eq!((0..6).map(|row| room.entry_status(row)).collect::<Vec<_>>(), [1,1,2,2,2,2]);
                    }
                    if label == 242 {
                        assert!(room.cut_in_layer.is_none());
                        let branch: Vec<_> = cafe_labels.iter().flatten().copied().filter(|v| (234..=242).contains(v)).collect();
                        assert_eq!(branch, if repeat {
                            vec![234, 235, 236, 242]
                        } else {
                            vec![234, 237, 238, 239, 240, 241, 242]
                        });
                        return Ok(());
                    }
                }
                room.reply(&script, &library, None)?;
            }
            Wait::LoadVoice(path) => {
                let bytes = std::fs::read(cues.join(path.rsplit('/').next().unwrap()))?;
                let track = VoiceTrack::from_bytes(path.clone(), &bytes)?;
                room.voice_loaded(&script, &library, track)?;
            }
            _ => room.reply(&script, &library, None)?,
        }
    }
    anyhow::bail!("room movement did not reach the original café checkpoint")
}
mod voice_sequence;
mod main_cg;
mod scenario_progress;
