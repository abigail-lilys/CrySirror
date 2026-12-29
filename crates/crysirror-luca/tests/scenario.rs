// SPDX-License-Identifier: MPL-2.0
use anyhow::Result;
use crysirror_core::state::ClientId;
use crysirror_luca::{
    Language,
    script::{Kind, Record},
    vm::{Operation, Scenario},
};
use crysirror_resource::DecodeContext;
mod common;
use common::{game, pak};

#[test]
fn holds_the_pc_and_rejects_another_scenarios_completion() -> Result<()> {
    let cx = DecodeContext::new(ClientId(3));
    let game = game(
        &[
            4, 0, 26, 0, 8, 0, 1, 0, 65, 31, 255, 255, 8, 0, 72, 1, 7, 0, 30, 0, 4, 0, 25, 0,
        ],
        &cx,
    )?;
    let mut vm = Scenario::start(&game, &cx)?;
    let mut other = Scenario::start(&game, &cx)?;
    let begin = vm.run(&cx, |_| unreachable!())?.unwrap();
    assert!(
        vm.complete(other.run(&cx, |_| unreachable!())?.unwrap())
            .is_err()
    );
    assert!(vm.run(&cx, |_| unreachable!()).is_err());
    vm.complete(begin)?;
    let wait = vm.run(&cx, |_| unreachable!())?.unwrap();
    assert_eq!(vm.assigned(8001), Some(-1));
    assert_eq!((wait.location.pc, wait.line), (12, Some(7)));
    assert!(matches!(wait.operation, Operation::Wait(30)));
    vm.complete(wait)?;
    assert!(vm.run(&cx, |_| unreachable!())?.is_none());
    Ok(())
}
#[test]
fn narrow_wide_and_empty_share_one_unaligned_record() -> Result<()> {
    let mut bytes = vec![
        28, 0, 36, 3, 255, 255, 1, 128, 7, 0, 1, 0, 0x2d, 0x4e, 0, 0, 254, 255, b'o', b'k', 0, 0,
        0, 11, 1, 0, 0, 0,
    ];
    let op = Record::at(&bytes, 0)?;
    assert_eq!((op.line, op.point), (Some(-1), Some(32769)));
    let line = op.dialogue()?.unwrap();
    assert_eq!(line.text, ["中", "ok", ""]);
    assert_eq!(
        (&line.kind, line.voice, line.control, line.value),
        (&Kind::Message, 7, 11, Some(1))
    );
    assert_eq!(line.localized(Language::SimplifiedChinese), "");
    assert_eq!(line.localized(Language::English), "ok");
    bytes[20] = 5;
    assert!(Record::at(&bytes, 0)?.dialogue().is_err());
    Ok(())
}
#[test]
fn jump_cannot_enter_an_operand_or_loop_forever() -> Result<()> {
    let cx = DecodeContext::new(ClientId(1));
    for target in [6, 4] {
        let game = game(&[4, 0, 26, 0, 8, 0, 15, 0, target, 0, 0, 0], &cx)?;
        let mut vm = Scenario::start(&game, &cx)?;
        let begin = vm.run(&cx, |_| unreachable!())?.unwrap();
        vm.complete(begin)?;
        let error = vm.run(&cx, |_| unreachable!()).unwrap_err().to_string();
        assert!(error.contains(if target == 6 { "target" } else { "budget" }));
    }
    Ok(())
}
#[test]
fn rejects_short_flags_bad_sizes_and_missing_padding() {
    for data in [
        &[4, 0, 1, 3][..],
        &[1, 0, 1, 0],
        &[5, 0, 1, 0, 0],
        &[0xff, 0xff, 1, 0],
    ] {
        assert!(Record::at(data, 0).is_err());
    }
}

#[test]
fn conditional_branch_uses_a_system_word_and_absolute_byte_offsets() -> Result<()> {
    // Both conditional targets are absolute byte PCs.
    for opcode in [0x12, 0x13] {
        let bytes = [
            4, 0, 26, 0, 15, 0, opcode, 0, 252, 255, b'(', b'#', b'7', b')', 0, 24, 0, 0, 0, 0, 4,
            0, 72, 0, 4, 0, 25, 0,
        ];
        let cx = DecodeContext::new(ClientId(1));
        let game = game(&bytes, &cx)?;
        for value in [0, 1] {
            let mut vm = Scenario::start(&game, &cx)?;
            let start = vm.run(&cx, |_| unreachable!())?.unwrap();
            vm.complete(start)?;
            let event = vm.run(&cx, |id| {
                assert_eq!(id, 7);
                Ok(value)
            })?;
            if (value == 0) == (opcode == 0x13) {
                assert!(event.is_none());
            } else {
                let wait = event.unwrap();
                assert!(matches!(wait.operation, Operation::Wait(-1)));
                vm.complete(wait)?;
                assert!(vm.run(&cx, |_| unreachable!())?.is_none());
            }
        }
    }
    Ok(())
}

#[test]
fn preserves_media_ids_and_omitted_sound_operands() -> Result<()> {
    use crysirror_luca::media::Media;
    assert_eq!(
        Record::at(&[4, 0, 0x71, 0], 0)?.media()?,
        Media::Effect {
            channel: -1,
            id: 0,
            options: vec![]
        }
    );
    assert_eq!(
        Record::at(&[10, 0, 0x6b, 0, 7, 0, 1, 0, 0xf0, 0xff], 0)?.media()?,
        Media::Music {
            id: 65543,
            fade: -16,
            options: vec![]
        }
    );
    assert_eq!(
        Record::at(&[8, 0, 0x37, 0, 3, 1, 255, 255], 0)?.media()?,
        Media::Image(crysirror_luca::media::ImageLoad {
            slot: 3,
            mode: 1,
            id: 65535,
            options: vec![]
        })
    );
    assert!(Record::at(&[6, 0, 0x71, 0, 0, 9], 0)?.media().is_err());
    Ok(())
}

#[test]
fn opening_needs_both_localized_pictures_in_native_order() -> Result<()> {
    use crysirror_luca::media::Media;
    use crysirror_resource::{ArchiveFormat, luca_pak::LucaPak};
    let cx = DecodeContext::new(ClientId(1));
    let names = ["EF_001010_01_zc", "EF_001010_01b_zc", "EF_001010_01b_en"].map(str::to_owned);
    let archive = LucaPak.open(pak(21, &names, b"x"), &cx)?;
    let game = game(&[4, 0, 26, 0, 6, 0, 0x87, 0, 1, 0, 4, 0, 25, 0], &cx)?;
    let mut vm = Scenario::start(&game, &cx)?;
    let start = vm.run(&cx, |_| unreachable!())?.unwrap();
    vm.complete(start)?;
    let event = vm.run(&cx, |_| unreachable!())?.unwrap();
    let Operation::Media(Media::Opening(pair)) = &event.operation else {
        panic!("expected opening")
    };
    assert!(pair.images(&*archive, Language::English).is_err());
    assert!(vm.run(&cx, |_| unreachable!()).is_err());
    let loads = pair.images(&*archive, Language::SimplifiedChinese)?;
    assert_eq!(
        loads.map(|i| (i.slot, i.mode, i.id)),
        [(3, 0, 22), (3, 1, 21)]
    );
    vm.complete(event)?;
    assert!(vm.run(&cx, |_| unreachable!())?.is_none());
    for index in [-1i16, 15] {
        let [lo, hi] = index.to_le_bytes();
        assert!(Record::at(&[6, 0, 0x87, 0, lo, hi], 0)?.media().is_err());
    }
    Ok(())
}

#[test]
fn farcall_switches_scripts_and_returns_to_the_next_instruction() -> Result<()> {
    use crysirror_luca::vm::Location;
    let cx = DecodeContext::new(ClientId(1));
    let mut code = vec![4, 0, 26, 0, 0, 0, 0x16, 0, 17, 0];
    let target = "test_01章";
    code.extend((target.encode_utf16().count() as u16).to_le_bytes());
    code.extend(target.encode_utf16().chain([0]).flat_map(u16::to_le_bytes));
    code.extend(0u32.to_le_bytes());
    code[4] = (code.len() - 4) as u8;
    let fallthrough = code.len();
    code.extend([6, 0, 0x48, 0, 10, 0, 4, 0, 0x14, 0]);
    let (pak, params) = common::game_paks(&code);
    let mut data = pak.0.to_vec();
    let offset = u32::from_le_bytes(data[52..56].try_into()?) as usize * 4;
    data[56..60].copy_from_slice(&14u32.to_le_bytes());
    data[offset..offset + 14].copy_from_slice(&[4, 0, 26, 0, 6, 0, 0x48, 0, 5, 0, 4, 0, 0x17, 0]);
    let game = crysirror_luca::Harmonia::open(
        std::sync::Arc::new(crysirror_core::service::MemoryAssetReader(data.into())),
        params,
        &cx,
    )?;
    let mut vm = Scenario::start(&game, &cx)?;
    for (chapter, pc) in [(1, 0), (2, 0), (2, 4), (1, fallthrough)] {
        let event = vm.run(&cx, |_| unreachable!())?.unwrap();
        assert_eq!(event.location, Location { chapter, pc });
        vm.complete(event)?;
    }
    assert!(vm.run(&cx, |_| unreachable!())?.is_none());
    Ok(())
}

#[test]
fn rejects_recursive_gosub_before_overwriting_the_oldest_return() -> Result<()> {
    let cx = DecodeContext::new(ClientId(1));
    let game = game(
        &[4, 0, 26, 0, 10, 0, 0x11, 0, 1, 0, 4, 0, 0, 0, 4, 0, 0x19, 0],
        &cx,
    )?;
    let mut vm = Scenario::start(&game, &cx)?;
    let event = vm.run(&cx, |_| unreachable!())?.unwrap();
    vm.complete(event)?;
    let err = vm.run(&cx, |_| unreachable!()).unwrap_err();
    assert!(err.to_string().contains("stack overflow"));
    Ok(())
}
