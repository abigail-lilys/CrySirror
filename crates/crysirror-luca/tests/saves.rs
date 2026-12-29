// SPDX-License-Identifier: MPL-2.0
mod common;
#[path = "common/system.rs"]
mod system;
use anyhow::Result;
use crysirror_core::{service::MemoryAssetReader, state::ClientId};
use crysirror_luca::{
    Harmonia,
    save::{SystemData, check_info, slot_location},
    vm::Location,
};
use crysirror_resource::DecodeContext;
use std::sync::Arc;

fn setup() -> Result<(Harmonia, DecodeContext, Vec<u8>)> {
    let cx = DecodeContext::new(ClientId(1));
    let (pak, system) = system::script(vec![4, 0, 0x1a, 0, 4, 0, 0x19, 0])?;
    let game = Harmonia::open(
        Arc::new(MemoryAssetReader(pak.into())),
        common::game_paks(b"x").1,
        &cx,
    )?;
    Ok((game, cx, system))
}

#[test]
fn rejects_invalid_system_sections_even_with_a_matching_checksum() -> Result<()> {
    let (game, cx, bytes) = setup()?;
    let parsed = SystemData::parse(&game, &cx, bytes.clone())?;
    assert!(!parsed.is_read(9, 0x8001)?);
    assert!(parsed.is_read(9, 0x8002).is_err());
    assert!(parsed.is_read(9, 0x4000).is_err());
    assert!(parsed.is_read(0, 0).is_err());
    assert!(parsed.variable(12014).is_err());
    assert!(parsed.music_unlocked(100000).is_err());
    let body = &bytes[17..];
    for i in [0, 4, 8, 10, 400, body.len() - 9, body.len() - 1] {
        assert!(SystemData::parse(&game, &cx, system::wrap(&body[..i])).is_err());
    }
    for i in [4, 22, 405, 407, body.len() - 1] {
        let mut broken = body.to_vec();
        broken[i] ^= 1;
        assert!(
            SystemData::parse(&game, &cx, system::wrap(&broken)).is_err(),
            "{i}"
        );
    }
    let mut broken = bytes;
    broken[25] ^= 1;
    assert!(SystemData::parse(&game, &cx, broken).is_err());
    Ok(())
}

#[test]
fn metadata_checks_title_date_and_hash() -> Result<()> {
    let mut info = system::info();
    check_info(&info)?;
    let mut parsed = crysirror_luca::save::SlotInfo::parse(&info)?;
    let fixed = parsed.encode()?;
    assert_eq!(fixed.len(), 3628);
    let roundtrip = crysirror_luca::save::SlotInfo::parse(&fixed)?;
    assert_eq!(roundtrip.time, parsed.time);
    assert_eq!(roundtrip.encode()?, fixed);
    parsed.time.millis = 1000;
    assert!(parsed.encode().is_err());
    for len in 0..info.len() {
        assert!(check_info(&info[..len]).is_err());
    }
    let end = info.len();
    for i in [16, end - 12] {
        info[i] ^= 64;
        assert!(check_info(&info).is_err());
        let hash = xxhash_rust::xxh64::xxh64(&info[14..], 0);
        info[..8].copy_from_slice(&hash.to_le_bytes());
        assert!(check_info(&info).is_err());
        info = system::info();
    }
    Ok(())
}

use system::slot;

#[test]
fn compressed_slot_checks_native_byte_pc_and_stack() -> Result<()> {
    let (game, cx, _) = setup()?;
    assert_eq!(
        slot_location(&game, &cx, &slot(4, 3))?,
        Location { chapter: 1, pc: 4 }
    );
    for pc in [1, 2, 8, 65540] {
        assert!(slot_location(&game, &cx, &slot(pc, 3)).is_err());
    }
    assert!(slot_location(&game, &cx, &slot(4, 2)).is_err());
    Ok(())
}

#[test]
fn story_preview_checks_all_three_files_and_localizes_without_changing_pixels() -> Result<()> {
    use crysirror_luca::{
        Language,
        save::{StoryPreview, THUMBNAIL_LIMIT, THUMBNAIL_SIZE, decode_thumbnail, encode_thumbnail},
    };
    let (game, cx, _) = setup()?;
    let [width, height] = THUMBNAIL_SIZE;
    let mut seed = 7u32;
    let mut surface = crysirror_image::ImageSurface {
        width,
        height,
        rgba: (0..width * height * 4)
            .map(|_| {
                seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
                (seed >> 24) as u8
            })
            .collect(),
    };
    let png = encode_thumbnail(&surface)?;
    for px in surface.rgba.chunks_exact_mut(4) {
        px[3] = 255;
    }
    let info = system::info();
    let data = slot(4, 3);
    let preview = StoryPreview::parse(&game, &cx, &info, &data, &png)?;
    assert_eq!(preview.info.localized(Language::Japanese), ("設定", ""));
    assert_eq!(
        preview.info.localized(Language::SimplifiedChinese),
        ("系统", "")
    );
    assert_eq!(preview.info.localized(Language::English), ("System", ""));
    assert_eq!(preview.info.time.millis, 12);
    assert_eq!(preview.info.time.day, 29);
    assert_eq!(preview.location, Location { chapter: 1, pc: 4 });
    assert_eq!(preview.thumbnail, surface);
    assert!(StoryPreview::parse(&game, &cx, &info[..info.len() - 1], &data, &png).is_err());
    assert!(StoryPreview::parse(&game, &cx, &info, &slot(2, 3), &png).is_err());
    assert!(StoryPreview::parse(&game, &cx, &info, &data, &png[..png.len() - 1]).is_err());
    assert!(decode_thumbnail(&cx, &vec![0; THUMBNAIL_LIMIT + 1]).is_err());
    assert!(decode_thumbnail(&cx, &crysirror_image::encode_png(&surface)?).is_err());
    std::mem::swap(&mut surface.width, &mut surface.height);
    assert!(encode_thumbnail(&surface).is_err());
    assert!(
        decode_thumbnail(
            &cx,
            &crysirror_image::encode_png_channels(&surface, crysirror_image::PngChannels::Rgb)?
        )
        .is_err()
    );
    Ok(())
}

#[test]
fn repack_preserves_opaque_sections_and_checks_the_native_envelope() -> Result<()> {
    use crysirror_luca::save::StoryData;
    use crysirror_resource::luca_lzw;
    let (game, cx, _) = setup()?;
    let mut bytes = luca_lzw::file(&slot(4, 3)[17..], 1 << 20)?;
    bytes.extend_from_slice(b"opaque-task\0\x01\x02\xff");
    let n = bytes.len() as u32;
    let mut packed = b"LZW\0".to_vec();
    packed.extend([n, 1, n, n].into_iter().flat_map(u32::to_le_bytes));
    packed.extend(bytes.iter().flat_map(|&x| [x, 0]));
    let original = system::wrap(&packed);
    let parsed = StoryData::parse(&game, &cx, &original)?;
    let mut encoded = parsed.encode(&cx)?;
    assert!(encoded.len() < original.len());
    assert_eq!(luca_lzw::file(&encoded[17..], 1 << 20)?, bytes);
    assert_eq!(slot_location(&game, &cx, &encoded)?, parsed.location());
    *encoded.last_mut().unwrap() ^= 1;
    assert!(StoryData::parse(&game, &cx, &encoded).is_err());
    Ok(())
}

#[test]
#[ignore = "requires CRYSIRROR_TEST_HARMONIA_FHD pointing at a local installation"]
fn native_label_stream_matches_the_word_encoder_byte_for_byte() -> Result<()> {
    use crysirror_resource::{ArchiveFormat, luca_lzw, luca_pak::LucaPak, read_all};
    let root = std::path::PathBuf::from(std::env::var_os("CRYSIRROR_TEST_HARMONIA_FHD").unwrap());
    let cx = DecodeContext::new(ClientId(1));
    let file = std::fs::read(root.join("files/SCRIPT.PAK"))?;
    let bank = LucaPak.open(Arc::new(MemoryAssetReader(file.into())), &cx)?;
    let id = bank.resolve("_scr_label").unwrap();
    let original = read_all(bank.open(id, &cx)?.as_ref(), 1 << 20)?;
    let plain = luca_lzw::file(&original, 1 << 20)?;
    let encoded = luca_lzw::encode_file(&plain, 1 << 20, &|| cx.check_cancelled())?;
    assert!(
        original == encoded,
        "encoded label stream differs at {:?}, lengths {} and {}",
        original.iter().zip(&encoded).position(|(a, b)| a != b),
        original.len(),
        encoded.len()
    );
    Ok(())
}

use crysirror_luca::save::{ChapterIdentity, StoryData};

const MOCK: ChapterIdentity = ChapterIdentity { build: 0, tag: 0 };

#[test]
fn story_preserves_the_scene_and_both_newest_first_rings() -> Result<()> {
    let (game, cx, _) = setup()?;
    let mut bytes = system::frame(4, 3, MOCK);
    assert_eq!(bytes.len(), 340);
    bytes[286] = 1;
    bytes[288] = 1;
    bytes[290..292].copy_from_slice(&24u16.to_le_bytes());
    bytes[295] = 2;
    let mut effects = vec![0; 9];
    effects.extend([0x56, 0x34, 0x02, 1, 0, 60, 2, 0, 56]);
    bytes.splice(296..296, effects);
    let mut picture = vec![2, 9];
    picture.extend([0x65; 140]);
    bytes.splice(290..290, picture);
    let mut plane = vec![31];
    plane.extend([0x42; 96]);
    bytes.splice(288..288, plane);
    system::resize_frame(&mut bytes);
    for count in [2u16, 1] {
        bytes.extend(count.to_le_bytes());
        for pc in [4, 0].into_iter().take(count as usize) {
            bytes.extend(system::frame(pc, 3, MOCK));
        }
    }
    bytes.extend(b"native extensions");
    let data = StoryData::parse(&game, &cx, &system::container(bytes))?;
    assert_eq!(data.extensions(), b"native extensions");
    assert_eq!(
        data.rollback()
            .iter()
            .map(|f| f.location.pc)
            .collect::<Vec<_>>(),
        [4, 0]
    );
    assert_eq!(data.backlog().len(), 1);
    let now = data.current();
    assert_eq!(now.planes(), &[(31, [0x42; 96])]);
    assert_eq!(now.images(), &[([2, 9], [0x65; 140])]);
    assert_eq!(now.audio.music, Some(100024));
    assert_eq!(now.audio.gain, 1.);
    assert_eq!(now.audio.effects[0].id, 0);
    assert_eq!(now.audio.effects[1].id, 0x023456);
    assert_eq!(now.audio.effects[1].secondary_gain, 0.5);
    assert_eq!(data.summary().effects, 1);
    use crysirror_luca::save::StoryAsset;
    assert_eq!(
        data.assets(),
        &std::collections::BTreeSet::from([
            StoryAsset::Image(0x6565),
            StoryAsset::Music(100024),
            StoryAsset::Effect(0x23456)
        ])
    );
    let second = StoryData::parse(&game, &cx, &data.encode(&cx)?)?;
    assert_eq!(data.summary(), second.summary());
    assert_eq!(second.extensions(), data.extensions());
    Ok(())
}

#[test]
fn story_rejects_truncated_records_mismatched_builds_and_invalid_history() -> Result<()> {
    let (game, cx, _) = setup()?;
    let bad = |bytes| StoryData::parse(&game, &cx, &system::container(bytes)).is_err();
    let frame = system::frame(4, 3, MOCK);
    for end in 2..frame.len() {
        let mut damaged = frame[..end].to_vec();
        system::resize_frame(&mut damaged);
        damaged.extend([0; 6]);
        assert!(bad(damaged), "truncated frame accepted at {end}");
    }
    for (offset, value) in [
        (131, 9),
        (284, 9),
        (286, 9),
        (287, 95),
        (288, 91),
        (289, 139),
        (294, 124),
        (295, 17),
        (299, 17),
        (307, 1),
        (311, 1),
        (322, 255),
        (337, 2),
    ] {
        let mut damaged = frame.clone();
        damaged[offset] = value;
        damaged.extend([0; 6]);
        assert!(bad(damaged), "invalid at {offset}");
    }
    for suffix in [
        &[0, 0, 0, 0, 0][..],
        &[31, 0],
        &[0, 0, 0, 0, 245, 1],
        &[0, 0, 0, 0, 1, 0, 1, 0],
        &[0, 0, 1, 0, 0, 0],
    ] {
        let mut damaged = frame.clone();
        damaged.extend(suffix);
        assert!(bad(damaged));
    }
    for pc in [1, 2, 8] {
        let mut damaged = frame.clone();
        damaged.extend([0, 0, 0, 0, 1, 0]);
        damaged.extend(system::frame(pc, 3, MOCK));
        assert!(bad(damaged));
    }
    Ok(())
}

#[test]
fn staged_scenario_restores_all_story_banks_and_issues_fresh_receipts() -> Result<()> {
    use crysirror_luca::vm::Operation;
    let cx = DecodeContext::new(ClientId(1));
    let (pak, _) = system::script(vec![
        4, 0, 0x1a, 0, 15, 0, 19, 0, 252, 255, b'(', b'#', b'1', b')', 0, 28, 0, 0, 0, 0, 8, 0,
        0x48, 1, 42, 0, 12, 0, 4, 0, 0x19, 0,
    ])?;
    let game = Harmonia::open(
        Arc::new(MemoryAssetReader(pak.into())),
        common::game_paks(b"x").1,
        &cx,
    )?;
    let mut b = system::frame(4, 3, MOCK);
    b[7..11].copy_from_slice(&[255, 255, 0x80, 0x7f]);
    b[19] = 1;
    b[26] = 16;
    b[29] = 1;
    b[32] = 213;
    b[35..37].copy_from_slice(&1280u16.to_le_bytes());
    b[97..99].copy_from_slice(&65534u16.to_le_bytes());
    b[101..107].copy_from_slice(&[201, 0, 202, 0, 203, 0]);
    b[126..128].copy_from_slice(&35u16.to_le_bytes());
    b.extend([0; 6]);
    let data = StoryData::parse(&game, &cx, &system::container(b.clone()))?;
    assert!(
        data.prepare_scenario(&DecodeContext::new(ClientId(2)))
            .is_err()
    );
    let mut vm = data.prepare_scenario(&cx)?;
    assert_eq!(vm.assigned(8001), Some(-1));
    assert_eq!(vm.assigned(8002), Some(0x7f80));
    assert_eq!(vm.assigned(26021), Some(1));
    assert_eq!(vm.assigned(26041), Some(1));
    assert_eq!(vm.assigned(28001), Some(213));
    assert_eq!(vm.assigned(30001), Some(1280));
    assert_eq!(vm.assigned(30032), Some(-2));
    assert_eq!(vm.assigned(12001), None);
    assert_eq!(vm.string_ids(1), Some([201, 202, 203]));
    let wait = vm.run(&cx, |_| unreachable!())?.unwrap();
    assert!(matches!(wait.operation, Operation::Wait(12)));
    assert_eq!(
        (wait.location.pc, wait.line, wait.point),
        (20, Some(42), Some(35))
    );
    let mut other = data.prepare_scenario(&cx)?;
    assert!(
        vm.complete(other.run(&cx, |_| unreachable!())?.unwrap())
            .is_err()
    );
    assert!(vm.run(&cx, |_| unreachable!()).is_err());
    vm.complete(wait)?;
    assert!(vm.run(&cx, |_| unreachable!())?.is_none());
    b[284] = 1;
    assert!(StoryData::parse(&game, &cx, &system::container(b)).is_err());
    Ok(())
}

#[test]
#[ignore = "requires CRYSIRROR_TEST_HARMONIA_FHD pointing at a local installation"]
fn installed_chapter_builds_and_saved_captions_bind_to_the_original_instructions() -> Result<()> {
    use crysirror_luca::save::{StoryPreview, THUMBNAIL_SIZE, encode_thumbnail};
    use crysirror_luca::{CHAPTERS, Language, script::Record, vm::Operation};
    let root = std::path::PathBuf::from(std::env::var_os("CRYSIRROR_TEST_HARMONIA_FHD").unwrap());
    let cx = DecodeContext::new(ClientId(1));
    let read = |name: &str| -> Result<_> {
        Ok(Arc::new(MemoryAssetReader(
            std::fs::read(root.join("files").join(name))?.into(),
        )))
    };
    let game = Harmonia::open(read("SCRIPT.PAK")?, read("PARAM.PAK")?, &cx)?;
    let [width, height] = THUMBNAIL_SIZE;
    let thm = encode_thumbnail(&crysirror_image::ImageSurface {
        width,
        height,
        rgba: vec![0; (width * height * 4) as usize],
    })?;
    let mut previous = vec![];
    let mut high_pc = false;
    for chapter in CHAPTERS {
        let identity = ChapterIdentity::read(&game, &cx, chapter)?;
        let code = game.chapter(chapter, &cx)?;
        let mut at = 0;
        let mut chosen = None;
        while at < code.len() {
            let op = Record::at(&code, at)?;
            at = op.next;
            if op.opcode == 0x24 && op.dialogue()?.unwrap().text.iter().all(|s| !s.is_empty()) {
                chosen = Some(op);
            }
        }
        let op = chosen.unwrap();
        let line = op.dialogue()?.unwrap();
        high_pc |= op.pc > 65535;
        let mut frame = system::frame(op.pc as u32, 3, identity);
        frame[121..123].copy_from_slice(&(chapter as u16).to_le_bytes());
        // MESSAGE stores the first localized string after the voice
        // word, its length, and the variable-length instruction header.
        let offset = op.pc + 8 + 2 * ((op.flags & 3).count_ones() as usize);
        frame[299] = 1;
        frame.splice(
            300..300,
            (offset as u32).to_le_bytes()[..3]
                .iter()
                .copied()
                .chain(op.point.unwrap_or(0xffff).to_le_bytes()),
        );
        system::resize_frame(&mut frame);
        let mut bytes = frame.clone();
        bytes.extend([0; 4]);
        bytes.extend(((chapter - 1) as u16).to_le_bytes());
        bytes.extend(&previous);
        let data = system::container(bytes.clone());
        let preview = StoryPreview::parse(&game, &cx, &system::info(), &data, &thm)?;
        assert_eq!(preview.summary.backlog, chapter as usize - 1);
        if line.voice != 0 {
            assert!(
                preview
                    .assets
                    .contains(&crysirror_luca::save::StoryAsset::Voice(line.voice))
            );
        }
        for lang in [
            Language::Japanese,
            Language::English,
            Language::SimplifiedChinese,
        ] {
            assert!(preview.captions[0].localized(lang) == line.localized(lang));
        }
        let story = StoryData::parse(&game, &cx, &data)?;
        assert!(
            story
                .backlog()
                .iter()
                .map(|f| f.location.chapter)
                .eq((1..chapter).rev())
        );
        let mut candidate = story.prepare_scenario(&cx)?;
        let event = candidate.run(&cx, |_| unreachable!())?.unwrap();
        assert_eq!(event.location, preview.location);
        assert!(matches!(&event.operation,Operation::Text(found) if *found==line));
        let mut wrong = bytes.clone();
        wrong[300..303].copy_from_slice(&(op.pc as u32).to_le_bytes()[..3]);
        assert!(StoryData::parse(&game, &cx, &system::container(wrong)).is_err());
        if chapter > 1 {
            let first_history = frame.len() + 6;
            bytes[first_history + 312] ^= 1;
            assert!(StoryData::parse(&game, &cx, &system::container(bytes)).is_err());
        }
        frame.extend(previous);
        previous = frame;
    }
    assert!(high_pc);
    Ok(())
}

#[test]
fn nested_native_returns_recover_the_caller_and_reject_invalid_active_rows() -> Result<()> {
    use crysirror_luca::vm::{Operation, Scenario};
    let cx = DecodeContext::new(ClientId(1));
    let (pak, _) = system::script(vec![
        4, 0, 0x1a, 0, // START
        10, 0, 0x11, 0, 21, 0, 24, 0, 0, 0, // 4: GOSUB 24
        6, 0, 0x48, 0, 1, 0, // 14: WAIT 1
        4, 0, 0x19, 0, // 20: END
        10, 0, 0x11, 0, 22, 0, 38, 0, 0, 0, // 24: GOSUB 38
        4, 0, 0x14, 0, // 34: RETURN
        6, 0, 0x48, 0, 2, 0, // 38: WAIT 2
        4, 0, 0x17, 0, // 44: FARRETURN
    ])?;
    let game = Harmonia::open(
        Arc::new(MemoryAssetReader(pak.into())),
        common::game_paks(b"x").1,
        &cx,
    )?;
    let mut bytes = system::frame(38, 3, MOCK);
    bytes[284] = 2;
    bytes[132..139].copy_from_slice(&[1, 0, 21, 0, 14, 0, 0]);
    bytes[151..158].copy_from_slice(&[1, 0, 22, 0, 34, 0, 0]);
    bytes[170..189].fill(0xff); // Inactive row ignored.
    bytes.extend([0; 6]);
    let saved = StoryData::parse(&game, &cx, &system::container(bytes.clone()))?;
    let mut live = Scenario::start(&game, &cx)?;
    let start = live.run(&cx, |_| unreachable!())?.unwrap();
    live.complete(start)?;
    for mut vm in [live, saved.prepare_scenario(&cx)?] {
        for (pc, n) in [(38, 2), (14, 1)] {
            let event = vm.run(&cx, |_| unreachable!())?.unwrap();
            assert_eq!(event.location.pc, pc);
            assert!(matches!(event.operation,Operation::Wait(t) if t==n));
            vm.complete(event)?;
        }
        assert!(vm.run(&cx, |_| unreachable!())?.is_none());
    }
    for offset in [132, 136, 139, 143, 155, 158, 162] {
        let mut bad = bytes.clone();
        bad[offset] ^= 1;
        assert!(
            StoryData::parse(&game, &cx, &system::container(bad)).is_err(),
            "stack byte {offset}"
        );
    }
    bytes[134..136].copy_from_slice(&(-1i16).to_le_bytes());
    let callback = StoryData::parse(&game, &cx, &system::container(bytes))?;
    assert!(callback.prepare_scenario(&cx).is_err());
    Ok(())
}

#[test]
fn rejects_duplicate_or_out_of_range_saved_scene_slots() -> Result<()> {
    let (game, cx, _) = setup()?;
    for (bank, keys) in [
        (286, vec![vec![32]]),
        (286, vec![vec![1], vec![1]]),
        (288, vec![vec![9, 0]]),
        (288, vec![vec![1, 10]]),
        (288, vec![vec![1, 0], vec![1, 0]]),
    ] {
        let mut b = system::frame(0, 3, MOCK);
        let width = usize::from(b[bank + 1]);
        b[bank] = keys.len() as u8;
        let mut rows = vec![];
        for key in keys {
            rows.extend(key);
            rows.resize(rows.len() + width, 0);
        }
        b.splice(bank + 2..bank + 2, rows);
        system::resize_frame(&mut b);
        b.extend([0; 6]);
        assert!(StoryData::parse(&game, &cx, &system::container(b)).is_err());
    }
    Ok(())
}

#[test]
fn maximum_history_uses_bounded_counts_and_keeps_the_last_record() -> Result<()> {
    let (game, cx, _) = setup()?;
    let mut bytes = system::frame(4, 3, MOCK);
    for count in [30u16, 500] {
        bytes.extend(count.to_le_bytes());
        for i in 0..count {
            let mut frame = system::frame(4, 3, MOCK);
            frame[7..9].copy_from_slice(&i.to_le_bytes());
            bytes.extend(frame);
        }
    }
    let story = StoryData::parse(&game, &cx, &system::container(bytes))?;
    assert_eq!(story.rollback()[29].variable(8001), Some(29));
    assert_eq!(story.backlog()[499].variable(8001), Some(499));
    let repacked = StoryData::parse(&game, &cx, &story.encode(&cx)?)?;
    assert_eq!(repacked.summary(), story.summary());
    assert_eq!(repacked.backlog()[499].variable(8001), Some(499));
    Ok(())
}
