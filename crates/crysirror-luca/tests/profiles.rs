// SPDX-License-Identifier: MPL-2.0
//! Small authored programs. The opcode bytes here are independent of the
//! dictionaries under test. No commercial scenarios are embedded.
mod common;
use anyhow::Result;
use crysirror_core::state::ClientId;
use crysirror_luca::{
    profile::{Dialect, ScriptConfig},
    vm::{Operation, Scenario},
};
use crysirror_resource::DecodeContext;

fn context() -> DecodeContext {
    DecodeContext::new(ClientId(1))
}
fn config(name: &str) -> ScriptConfig {
    serde_json::from_value(serde_json::json!({"dialect":name,"entry":"boot"})).unwrap()
}
fn start(name: &str, data: &[u8]) -> Result<Scenario> {
    Scenario::from_pak(
        common::pak(31, &["boot".into()], data),
        &config(name),
        &context(),
    )
}
fn record(op: u8, data: &[u8]) -> Vec<u8> {
    let mut code = vec![4 + data.len() as u8, 0, op, 0];
    code.extend(data);
    code.resize(code.len().next_multiple_of(2), 0);
    code
}
fn old(op: u8, data: &[u8]) -> Vec<u8> {
    let mut code = record(op, data);
    let words = code.len() / 2;
    code[..4].copy_from_slice(&[op, words as u8, 42, 0]);
    code
}
fn counted(s: &str) -> Vec<u8> {
    let mut bytes = vec![s.encode_utf16().count() as u8, 0];
    bytes.extend(s.encode_utf16().chain([0]).flat_map(u16::to_le_bytes));
    bytes
}
#[test]
fn waits_and_exits_use_each_dictionary() -> Result<()> {
    let cases = [
        ("air", 0x48, 0x19),
        ("kanon", 0x48, 0x19),
        ("lunaria", 0x48, 0x19),
        ("harmonia", 0x48, 0x19),
        ("planetariansg", 0x48, 0x19),
        ("summerpocketsrb", 0x48, 0x19),
        ("cartagrahd", 0x47, 0x19),
        ("butterflyspoisonbc", 0x47, 0x19),
        ("loopers", 0x47, 0x19),
        ("lb_en", 0x3d, 0x18),
        ("sp", 0x42, 0x19),
        ("flowers", 0x40, 0x19),
        ("cl", 0x40, 0x19),
        ("tawl", 0x44, 0x19),
        ("flowers4_psv", 0x3e, 0x18),
        ("island", 0x34, 0x11),
        ("flowers_psv", 0x18, 0x0f),
        ("flowers2_psv", 0x32, 0x11),
        ("flowers3_psv", 0x33, 0x11),
    ];
    assert_eq!(cases.len(), Dialect::names().count());
    for (name, wait, end) in cases {
        let halfwords = name == "island" || name.ends_with("_psv") && name != "flowers4_psv";
        let make = if halfwords { old } else { record };
        let mut vm = start(name, &[make(wait, &[7, 0]), make(end, &[])].concat())?;
        let event = vm.run(&context(), |_| unreachable!())?.unwrap();
        assert!(matches!(event.operation, Operation::Wait(7)), "{name}");
        assert_eq!(event.line, halfwords.then_some(42));
        assert!(vm.run(&context(), |_| unreachable!()).is_err());
        vm.complete(event)?;
        assert_eq!(vm.location().pc, 6);
        assert!(vm.run(&context(), |_| unreachable!())?.is_none(), "{name}");
    }
    Ok(())
}

#[test]
fn fixed_words_are_not_flag_bits_or_a_byte_count() -> Result<()> {
    let d = Dialect::named("LB_EN")?;
    let r = d.record(&[10, 0, 0x3d, 3, 8, 0, 9, 0, 22, 0], 0)?;
    assert_eq!(
        (r.line, r.point, r.operands),
        (Some(8), Some(9), [22, 0].as_slice())
    );
    let d = Dialect::named("flowers")?;
    assert!(d.record(&[6, 0, 0x19, 2, 8, 0], 0)?.operands.is_empty());
    assert!(d.record(&[6, 0, 0x19, 5, 8, 0], 0).is_err());
    assert!(
        d.record(&[10, 0, 0x26, 7, 1, 0, 2, 0, 3, 0], 0)?
            .operands
            .is_empty()
    );
    Ok(())
}

#[test]
fn dynamic_farcall_and_return_preserve_aligned_native_pc() -> Result<()> {
    let mut main = record(0x15, &[3, 0, b'a', b'b', 0, 0, 0, 0, 0]);
    let next = main.len();
    main.extend(record(0x3d, &[9, 0]));
    main.extend(record(0x18, &[]));
    let mut sub = record(0, &[0x41, 0x1f, b'2', b'+', b'3', 0]);
    sub.extend(record(0x1f, &[5, 0, 74, 0, 0, 0, 69, 0, 0, 0, 11]));
    sub.extend(record(0x16, &[]));
    let pak = common::pak_rows(70, &["ab".into(), "boot".into()], |n| {
        if n == 0 { &sub } else { &main }
    });
    let mut vm = Scenario::from_pak(pak, &config("lb_en"), &context())?;
    assert_eq!(vm.location().chapter, 71);
    let e = vm.run(&context(), |_| unreachable!())?.unwrap();
    assert_eq!(vm.assigned(8001), Some(5));
    assert_eq!((e.location.chapter, e.location.pc), (70, 10));
    let Operation::Text(t) = &e.operation else {
        panic!()
    };
    assert_eq!(t.text, ["J", "E", "J"]);
    assert_eq!(t.voice, 5);
    vm.complete(e)?;
    let e = vm.run(&context(), |_| unreachable!())?.unwrap();
    assert_eq!((e.location.chapter, e.location.pc), (71, next));
    assert!(matches!(e.operation, Operation::Wait(9)));
    Ok(())
}

#[test]
fn modern_message_columns_and_suffixes() -> Result<()> {
    for (name, op, n, expected) in [
        ("sp", 0x22, 1, ["日", "日", "日"]),
        ("cartagrahd", 0x24, 1, ["日", "日", "日"]),
        ("butterflyspoisonbc", 0x24, 2, ["日", "en", "日"]),
        ("loopers", 0x24, 3, ["日", "en", "三"]),
        ("air", 0x24, 3, ["日", "en", "三"]),
        ("planetariansg", 0x24, 5, ["日", "en", "中"]),
    ] {
        let mut data = vec![77, 0];
        for s in &["日", "en", "三", "中", "五"][..n] {
            data.extend(counted(s));
        }
        data.push(11);
        if n > 1 {
            data.extend(99u32.to_le_bytes());
        }
        let mut vm = start(name, &record(op, &data))?;
        let Operation::Text(t) = vm.run(&context(), |_| unreachable!())?.unwrap().operation else {
            panic!()
        };
        assert_eq!(t.text, expected);
        assert_eq!(t.value, Some(if n > 1 { 99 } else { 0 }));
        data.pop();
        assert!(
            start(name, &record(op, &data))?
                .run(&context(), |_| unreachable!())
                .is_err()
        );
    }
    Ok(())
}

#[test]
fn shift_jis_talk_and_branch_targets() -> Result<()> {
    let mut code = old(9, b"1\0\x0c\0\0\0");
    code.extend(old(0x14, &[1, 0, 0x82, 0xa0, 0]));
    // PC 12 is an operand, not a record boundary.
    assert!(
        start("flowers_psv", &code)?
            .run(&context(), |_| unreachable!())
            .is_err()
    );
    code[6] = 10;
    let mut vm = start("flowers_psv", &code)?;
    let e = vm.run(&context(), |_| unreachable!())?.unwrap();
    let Operation::Text(t) = e.operation else {
        panic!()
    };
    assert_eq!(t.text, ["あ"; 3]);
    assert_eq!(t.voice, 0);
    assert_eq!(e.location.pc, 10);
    code[17] = 0;
    assert!(
        start("flowers_psv", &code)?
            .run(&context(), |_| unreachable!())
            .is_err()
    );
    Ok(())
}

#[test]
fn overrides_replace_the_dictionary_and_extensions_fail_by_name() -> Result<()> {
    let mut cfg = config("lb_en");
    cfg.opcodes = vec!["WAIT".into(), "END".into()];
    let mut vm = Scenario::from_pak(
        common::pak(11, &["boot".into()], &record(0, &[4, 0])),
        &cfg,
        &context(),
    )?;
    assert!(matches!(
        vm.run(&context(), |_| unreachable!())?.unwrap().operation,
        Operation::Wait(4)
    ));
    for (op, hint) in [(0x5c, "BATTLE"), (0xff, "0xff")] {
        let mut vm = start("lb_en", &record(op, &[]))?;
        let err = vm.run(&context(), |_| unreachable!()).unwrap_err();
        let detail = format!("{err:#}");
        assert!(
            detail.contains(hint) && detail.contains("lb_en") && detail.contains("PC 0"),
            "{detail}"
        );
        assert_eq!(vm.location().pc, 0);
    }
    assert!(start("unknown", &record(0, &[])).is_err());
    cfg.archive = "../bad".into();
    assert!(
        Scenario::from_pak(
            common::pak(31, &["boot".into()], &record(0, &[])),
            &cfg,
            &context()
        )
        .is_err()
    );
    Ok(())
}

#[test]
fn shifted_string_initializer_is_read_before_entry() -> Result<()> {
    let mut code = record(11, &[4, 0, 201, 0, 201, 0]);
    code.extend(record(0, b"\x41\x1f$4.size\0"));
    code.extend(record(0x18, &[]));
    let table = record(0x19, &[201, 0, 65, 0, 66, 0, 0, 0]);
    let pak = common::pak_rows(60, &["boot".into(), "_varstr".into()], |i| {
        if i == 0 { &code } else { &table }
    });
    let mut vm = Scenario::from_pak(pak, &config("lb_en"), &context())?;
    assert!(vm.run(&context(), |_| unreachable!())?.is_none());
    assert_eq!(vm.assigned(8001), Some(2));
    Ok(())
}

#[test]
fn multilingual_string_table_consumes_every_column() -> Result<()> {
    let mut table = counted("boot");
    table.extend(201u16.to_le_bytes());
    for s in ["AB", "EN", "FR", "一", "二"] {
        table.extend(counted(s));
    }
    let mut code = record(0x1d, &table);
    code.extend(record(11, &[4, 0, 0, 0, 201, 0]));
    let mut equ = 8001u16.to_le_bytes().to_vec();
    equ.extend(counted("$4.size"));
    code.extend(record(0, &equ));
    code.extend(record(0x19, &[]));
    let mut vm = start("planetariansg", &code)?;
    assert!(vm.run(&context(), |_| unreachable!())?.is_none());
    assert_eq!(vm.assigned(8001), Some(2));
    table.pop();
    assert!(
        start("planetariansg", &record(0x1d, &table))?
            .run(&context(), |_| unreachable!())
            .is_err()
    );
    Ok(())
}

#[test]
fn clear_calls_prevents_return_to_the_original_wait() -> Result<()> {
    let mut code = record(0x10, &[0, 0, 16, 0, 0, 0]);
    code.extend(record(0x3d, &[88, 0]));
    code.extend(record(0x64, &[1, 0]));
    code.extend(record(0x13, &[]));
    let mut vm = start("lb_en", &code)?;
    assert!(vm.run(&context(), |_| unreachable!())?.is_none());
    assert_eq!(vm.location().pc, 22);
    Ok(())
}

#[test]
fn one_and_two_language_choices_validate_the_trailer() -> Result<()> {
    for (name, opcode) in [("lb_en", 0x21), ("sp", 0x25)] {
        let mut data = vec![1, 0, 255, 255, 0, 0, 0, 0];
        if name == "sp" {
            data.extend(counted("A$dB"))
        } else {
            data.extend("A$dB\0C$dD\0".encode_utf16().flat_map(u16::to_le_bytes));
        }
        data.extend([0; 6]);
        let mut vm = start(name, &record(opcode, &data))?;
        let Operation::Native {
            opcode: 0x28,
            operands,
        } = vm.run(&context(), |_| unreachable!())?.unwrap().operation
        else {
            panic!()
        };
        assert_eq!(
            &operands[8..],
            &[
                counted("A$dB"),
                counted(if name == "sp" { "A$dB" } else { "C$dD" }),
                counted("A$dB")
            ]
            .concat()
        );
        if name == "lb_en" {
            let offset = data.len() - 6;
            data[offset..].copy_from_slice(&[1, 0, 10, 0, 0, 0]);
            let mut vm = start(name, &record(opcode, &data))?;
            let Operation::Native {
                opcode: 0x28,
                operands: special,
            } = vm.run(&context(), |_| unreachable!())?.unwrap().operation
            else {
                panic!()
            };
            assert_eq!(&special[..operands.len()], &operands);
            assert_eq!(&special[operands.len()..], &data[offset..]);
            for invalid in [[2, 0, 0, 0, 0, 0], [0, 0, 11, 0, 0, 0]] {
                data[offset..].copy_from_slice(&invalid);
                assert!(
                    start(name, &record(opcode, &data))?
                        .run(&context(), |_| unreachable!())
                        .is_err()
                );
            }
            data[offset..].fill(0);
        }
        *data.last_mut().unwrap() = 1;
        assert!(
            start(name, &record(opcode, &data))?
                .run(&context(), |_| unreachable!())
                .is_err()
        );
    }
    Ok(())
}

#[test]
fn malformed_records_never_advance_past_the_buffer() -> Result<()> {
    for name in Dialect::names() {
        let dialect = Dialect::named(name)?;
        let mut scratch = Vec::new();
        for opcode in 0..=u8::MAX {
            let data = [4, 0, opcode, 0];
            for n in 0..=4 {
                let bytes = &data[..n];
                if let Ok(r) = dialect.decode(bytes, 0, &mut scratch) {
                    assert!((1..=n).contains(&r.next));
                }
                assert!(dialect.record(bytes, 1).is_err());
                assert!(dialect.record(bytes, usize::MAX - 1).is_err());
            }
        }
    }
    Ok(())
}

#[test]
fn lb_en_arguments_are_parallel_and_locals_follow_call_depth() -> Result<()> {
    let mut outer = record(1, &[0x2b, 0x4e, 7, 0]);
    outer.extend(record(0x15, b"\x01\0sub\0\0\0\0\0\x39\0#20011\0"));
    outer.extend(record(0x3d, &[1, 0]));
    let mut sub = record(0x10, &[2, 0, 14, 0, 0, 0]);
    sub.extend(record(0x16, &[]));
    sub.extend(record(1, &[0x2b, 0x4e, 11, 0]));
    sub.extend(record(0x64, &[1, 0]));
    sub.extend(record(0x3d, &[2, 0]));
    sub.extend(record(0x16, &[]));
    let pak = common::pak_rows(31, &["boot".into(), "sub".into()], |i| {
        if i == 0 { &outer } else { &sub }
    });
    let mut vm = Scenario::from_pak(pak, &config("lb_en"), &context())?;
    let e = vm.run(&context(), |_| unreachable!())?.unwrap();
    assert_eq!(e.location.chapter, 32);
    assert_eq!(vm.assigned(20011), Some(9));
    assert_eq!(vm.assigned(20012), Some(7));
    vm.complete(e)?;
    let e = vm.run(&context(), |_| unreachable!())?.unwrap();
    assert_eq!(e.location.chapter, 31);
    assert_eq!(vm.assigned(20011), Some(7));
    assert_eq!(vm.assigned(20012), None);
    Ok(())
}

#[test]
fn lb_en_task_failure_names_the_local_table_entry() -> Result<()> {
    let bytes = record(0x5a, &[2, 0, 0, 0]);
    let pak = common::pak_rows(31, &["boot".into(), "_TASK".into()], |i| {
        if i == 0 {
            &bytes
        } else {
            b"task::First\0task::Second\0"
        }
    });
    let mut vm = Scenario::from_pak(pak, &config("lb_en"), &context())?;
    let err = vm.run(&context(), |_| unreachable!()).err().unwrap();
    assert!(format!("{err:#}").contains("PC 0 TASK 2 (task::Second)"));
    assert_eq!(vm.location().pc, 0);
    Ok(())
}

#[test]
fn lb_en_ongoto_zero_falls_through() -> Result<()> {
    let mut code = record(0x0f, b"0\0\0\0\0\0");
    let end = code.len();
    code.extend(record(0x18, &[]));
    let mut vm = start("lb_en", &code)?;
    assert!(vm.run(&context(), |_| unreachable!())?.is_none());
    assert_eq!(vm.location().pc as usize, end);
    Ok(())
}

#[test]
fn lb_en_background_receipt_restores_unsigned_ids() -> Result<()> {
    let mut code = record(1, &[0x41, 0x1f, 0xe9, 0xfd]);
    code.extend(record(0x68, &[]));
    code.extend(record(0x67, &[]));
    let mut vm = start("lb_en", &code)?;
    for expected in [65001, 225] {
        let e = vm.run(&context(), |_| unreachable!())?.unwrap();
        let Operation::Media(crysirror_luca::media::Media::Image(load)) = &e.operation else {
            panic!()
        };
        assert_eq!((load.slot, load.mode, load.id), (0, 0, expected));
        assert_eq!(vm.assigned(8001).unwrap() as u16, 65001);
        vm.complete(e)?;
    }
    assert_eq!(vm.assigned(8001), Some(225));
    Ok(())
}

#[test]
fn lb_en_battle_hp_thresholds_and_fixed_deck() -> Result<()> {
    let mut code = vec![];
    for (id, n) in [
        (8188u16, 75u16),
        (8189, 72),
        (8190, 100),
        (8191, 200),
        (8152, 20),
        (8158, 10),
        (8153, 59),
        (6226, 1),
    ] {
        code.extend(record(1, &[id.to_le_bytes(), n.to_le_bytes()].concat()));
    }
    code.extend(record(0x5b, &[0, 0, 106, 0]));
    code.extend(record(0x5b, &[0, 0, 108, 0]));
    code.extend(record(0x18, &[]));
    let mut vm = start("lb_en", &code)?;
    assert!(vm.run(&context(), |_| unreachable!())?.is_none());
    assert_eq!(
        [6170, 6171, 6172, 6173, 6174, 6175].map(|id| vm.assigned(id).unwrap()),
        [0, 0, 1, 0, 2, 3]
    );
    assert_eq!(vm.assigned(6255), Some(6));
    assert_eq!(vm.assigned(6254), None);
    let mut deck = (22152..22158)
        .map(|i| vm.assigned(i).unwrap())
        .collect::<Vec<_>>();
    deck.sort_unstable();
    assert_eq!(deck, [115, 115, 116, 116, 117, 117]);
    Ok(())
}

#[test]
fn lb_en_invalid_battle_does_not_commit_or_enter_another_dialect() -> Result<()> {
    for (op, body) in [
        (0x5b, &[0, 0, 106, 0][..]),
        (0x5b, &[0, 0, 102, 0, 0, 0, 1, 0, 2, 0]),
        (0x5c, &[101, 0, 1, 0, 0, 0]),
        (0x5d, &[1, 0]),
        (0x5c, &[255, 127]),
    ] {
        let mut vm = start("lb_en", &record(op, body))?;
        assert!(vm.run(&context(), |_| Ok(0)).is_err());
        assert_eq!(vm.location().pc, 0);
        assert_eq!(vm.assigned(6170), None);
    }
    Ok(())
}

#[test]
fn lb_en_battle_evaluates_channel_and_hit_before_suspension() -> Result<()> {
    let mut code = record(1, &[0x34, 0x4e, 15, 0]);
    let mut koep = (-20020i16).to_le_bytes().to_vec();
    koep.extend(200001i32.to_le_bytes());
    code.extend(record(0x5d, &koep));
    code.extend(record(0x5c, b"\x2c\x01#20020-14\0\x30\0"));
    code.extend(record(0x18, &[]));
    let mut vm = start("lb_en", &code)?;
    for expected in [
        vec![15, 0, 65, 13, 3, 0],
        vec![44, 1, 1, 0, 0, 0, 0, 0, 0, 0],
    ] {
        let event = vm.run(&context(), |_| unreachable!())?.unwrap();
        let Operation::Native { operands, .. } = &event.operation else {
            panic!()
        };
        assert_eq!(operands, &expected);
        assert!(vm.run(&context(), |_| unreachable!()).is_err());
        vm.complete(event)?;
    }
    assert!(vm.run(&context(), |_| unreachable!())?.is_none());
    Ok(())
}

#[test]
fn lb_en_task_ids_are_local_and_options_are_checked_before_waiting() -> Result<()> {
    for (name, option, valid) in [
        ("task::PtParameterUp", 2, true),
        ("task::PtParameterUp", 3, false),
        ("task::Popup", 7, false),
        ("task::Mission", 3, true),
        ("task::Mission", 4, false),
        ("task::Meigen", 6, true),
        ("task::Meigen", 7, false),
        ("task::InfoSelect", 0, true),
        ("task::InfoSelect", 3, true),
        ("task::InfoSelect", 4, true),
        ("task::InfoSelect", 5, false),
        ("task::MgNA", 0, true),
        ("task::MgNA", 1, true),
        ("task::MgNA", 2, false),
        ("task::BattleVS", 1, true),
        ("task::BattleVS", 2, false),
        ("task::Calender", 0, false),
    ] {
        let mut bytes = record(0x5a, &[1, 0, option, 0]);
        bytes.extend(record(0x18, &[]));
        let table = format!("{name}\0");
        let pak = common::pak_rows(31, &["boot".into(), "_TASK".into()], |i| {
            if i == 0 { &bytes } else { table.as_bytes() }
        });
        let mut vm = Scenario::from_pak(pak, &config("lb_en"), &context())?;
        let result = vm.run(&context(), |_| unreachable!());
        assert_eq!(vm.location().pc, 0);
        if valid {
            let event = result?.unwrap();
            vm.complete(event)?;
            assert!(vm.run(&context(), |_| unreachable!())?.is_none());
        } else {
            assert!(format!("{:#}", result.unwrap_err()).contains(name));
        }
    }
    Ok(())
}

#[test]
fn lb_en_battle_round_writes_both_damage_banks_and_boosts() -> Result<()> {
    let mut code = vec![];
    for (id, n) in [
        (6226u16, 1u16),
        (6227, 0),
        (6208, 1),
        (6209, 2),
        (6210, 2),
        (6211, 4),
        (6168, 0),
        (6169, 1),
        (4001, 1),
        (4002, 1),
        (22359, 20),
        (22361, 20),
        (22360, 10),
        (22362, 10),
        (8208, 59),
        (8209, 140),
    ] {
        code.extend(record(1, &[id.to_le_bytes(), n.to_le_bytes()].concat()));
    }
    code.extend(record(0x5b, &[0, 0, 104, 0]));
    let mut boosted = code.clone();
    boosted.extend(record(0x5b, &[0, 0, 105, 0]));
    code.extend(record(0x18, &[]));
    boosted.extend(record(0x18, &[]));
    let mut normal = start("lb_en", &code)?;
    let mut boosted = start("lb_en", &boosted)?;
    for vm in [&mut normal, &mut boosted] {
        assert!(vm.run(&context(), |_| unreachable!())?.is_none());
    }
    assert_eq!(
        [6271, 6272, 6273, 6274, 341, 342].map(|i| normal.assigned(i).unwrap()),
        [1, 2, 2, 3, 1, 0]
    );
    for id in (22011..22031).chain(22051..22071) {
        assert_eq!(normal.assigned(id), Some(1));
    }
    for (base, expected) in [(22031, 20), (22071, 30)] {
        for id in base..base + 20 {
            let damage = normal.assigned(id).unwrap();
            assert!((expected - 2..=expected + 2).contains(&damage));
            assert!((0..=1).contains(&(boosted.assigned(id).unwrap() - 5 * damage)));
        }
    }
    assert!((3..=5).contains(&boosted.assigned(6244).unwrap()));
    assert_eq!(boosted.assigned(6245), Some(1));
    for id in 317..=324 {
        assert!(matches!(normal.assigned(id), Some(0 | 1)));
    }
    Ok(())
}

#[test]
fn lb_en_battle_indexed_counters_and_numeric_substitution() -> Result<()> {
    let mut code = Vec::new();
    for (id, n) in [(6226u16, 1u16), (8189, 45), (20012, 7)] {
        code.extend(record(1, &[id.to_le_bytes(), n.to_le_bytes()].concat()));
    }
    let mut expected = Vec::new();
    for (selector, expr, values) in [
        (
            400u16,
            b"#6226\x002\x001\x00#20012\0".as_slice(),
            vec![1i32, 2, 1, 7],
        ),
        (410, b"#6226\0", vec![1]),
        (420, b"#6226\0#8188[#6226]+#20012\0", vec![1, 52]),
        (234, b"", vec![]),
    ] {
        let mut payload = selector.to_le_bytes().to_vec();
        code.extend(record(0x5c, &[payload.as_slice(), expr].concat()));
        payload.extend(values.into_iter().flat_map(i32::to_le_bytes));
        expected.push(payload);
    }
    let wide = |s: &str| {
        s.encode_utf16()
            .chain([0])
            .flat_map(u16::to_le_bytes)
            .collect::<Vec<_>>()
    };
    let mut line = vec![103, 0];
    line.extend(wide("a"));
    line.extend(wide("b"));
    line.extend(b"#20012+5\0");
    line.extend(wide("!"));
    line.extend(wide("?"));
    code.extend(record(0x5c, &line));
    let mut converted = vec![103, 0];
    converted.extend(counted("a１２!"));
    converted.extend(counted("b12?"));
    expected.push(converted);
    code.extend(record(0x18, &[]));
    let mut vm = start("lb_en", &code)?;
    for bytes in expected {
        let event = vm.run(&context(), |_| unreachable!())?.unwrap();
        let Operation::Native { operands, .. } = &event.operation else {
            panic!()
        };
        assert_eq!(operands, &bytes);
        vm.complete(event)?;
    }
    assert!(vm.run(&context(), |_| unreachable!())?.is_none());
    Ok(())
}

#[test]
fn lb_en_rejects_truncated_or_excess_battle_operands_at_original_pc() -> Result<()> {
    for (selector, tail) in [
        (214u16, &[1u8][..]),
        (240, &[0, 0]),
        (400, b"0\x001\x000\0"),
        (410, b"1\x000\0"),
        (420, b"0\0"),
        (510, &[1, 0]),
    ] {
        let mut data = selector.to_le_bytes().to_vec();
        data.extend(tail);
        let mut vm = start("lb_en", &record(0x5c, &data))?;
        assert!(vm.run(&context(), |_| unreachable!()).is_err());
        assert_eq!(vm.location().pc, 0);
    }
    Ok(())
}

fn lb_table(selector: u8) -> Vec<u8> {
    let mut bytes = vec![0, 0, 0x5b, 1, 1, 0, 0, 0, selector, 0];
    for i in 0..if selector == 0 { 142 } else { 746 } {
        if selector == 0 {
            bytes.extend([1, i as u8 % 100, 11]);
        }
        bytes.extend([0x41, 0x30, 0, 0, 65, 0, 0, 0]);
    }
    bytes
}

#[test]
fn lb_en_battle_tables_end_before_the_next_opcode() -> Result<()> {
    for selector in [0, 1] {
        let mut bytes = lb_table(selector);
        let pc = bytes.len();
        assert!(start("lb_en", &bytes[..pc - 2]).is_err());
        assert!(start("sp", &bytes).is_err());
        bytes.extend(record(0x3d, &[9, 0]));
        let mut vm = start("lb_en", &bytes)?;
        let event = vm.run(&context(), |_| unreachable!())?.unwrap();
        assert_eq!(event.location.pc, pc);
        assert!(matches!(event.operation, Operation::Wait(9)));
    }
    let mut wrong = lb_table(0);
    wrong[8] = 101;
    assert!(start("lb_en", &wrong).is_err());
    Ok(())
}

#[test]
fn lb_en_equipment_lookup_loads_by_name_and_checks_index() -> Result<()> {
    let table = lb_table(0);
    for i in [141u16, 142] {
        let mut code = record(1, &[8001u16.to_le_bytes(), i.to_le_bytes()].concat());
        let pc = code.len();
        code.extend(record(0x5b, &[0, 0, 101, 0, 0x41, 0x1f]));
        code.extend(record(0x18, &[]));
        let pak = common::pak_rows(31, &["boot".into(), "SEEN8500".into()], |j| {
            if j == 0 { &code } else { &table }
        });
        let mut vm = Scenario::from_pak(pak, &config("lb_en"), &context())?;
        let result = vm.run(&context(), |_| unreachable!());
        if i == 141 {
            assert!(result?.is_none());
            assert_eq!(vm.assigned(6182), Some(41));
            assert_eq!(vm.assigned(6183), Some(11));
        } else {
            assert!(result.is_err());
            assert_eq!(vm.location().pc, pc);
            assert_eq!(vm.assigned(6182), None);
        }
    }
    Ok(())
}

#[test]
#[ignore = "requires CRYSIRROR_TEST_LB_EN"]
fn lb_en_installation_battle_tables() -> Result<()> {
    use crysirror_core::service::MemoryAssetReader;
    use std::sync::Arc;
    let root = std::path::PathBuf::from(std::env::var("CRYSIRROR_TEST_LB_EN")?);
    let pak = Arc::new(MemoryAssetReader(
        std::fs::read(root.join("files/SCRIPT.PAK"))?.into(),
    ));
    for (name, end) in [("SEEN8500", 7954), ("SEEN8501", 52716)] {
        let mut cfg = config("lb_en");
        cfg.entry = name.into();
        let mut vm = Scenario::from_pak(pak.clone(), &cfg, &context())?;
        assert!(vm.run(&context(), |_| unreachable!())?.is_none());
        assert_eq!(vm.location().pc, end);
    }
    Ok(())
}

#[test]
fn lb_en_quakes_reject_invalid_targets_axes_and_partial_stops() -> Result<()> {
    let mut signed = start(
        "lb_en",
        &record(0x4d, &[255, 0, 1, 12, 0, 56, 255, 0, 1, 1]),
    )?;
    assert!(signed.run(&context(), |_| unreachable!())?.is_some());
    for args in [
        [255, 8, 1, 10, 0, 50, 0, 0, 1, 0],
        [255, 0, 1, 10, 0, 50, 0, 3, 1, 0],
        [255, 9, 1, 0, 0, 50, 0, 0, 0, 0],
        [1, 10, 1, 10, 0, 50, 0, 0, 1, 0],
    ] {
        let mut vm = start("lb_en", &record(0x4d, &args))?;
        assert!(vm.run(&context(), |_| unreachable!()).is_err());
        assert_eq!(vm.location().pc, 0);
    }
    Ok(())
}

#[test]
fn lb_en_game_calls_evaluate_once_and_keep_the_native_pc() -> Result<()> {
    let dialect = Dialect::named("lb_en")?;
    let code = [record(0x61, b"#6003\x000\x0010\0"), record(0x18, &[])].concat();
    let expected = [15i32, 0, 10]
        .into_iter()
        .flat_map(i32::to_le_bytes)
        .collect::<Vec<_>>();
    let mut scratch = vec![];
    let decoded = dialect.decode(&code, 0, &mut scratch)?;
    dialect.check_native_binding(&decoded, None)?;
    let mut vm = start("lb_en", &code)?;
    let mut calls = 0;
    let event = vm
        .run(&context(), |id| {
            assert_eq!(id, 6003);
            calls += 1;
            Ok(15)
        })?
        .unwrap();
    assert_eq!(calls, 1);
    assert_eq!(event.location.pc, 0);
    assert!(matches!(&event.operation, Operation::Native { operands,.. } if operands == &expected));
    assert!(vm.run(&context(), |_| unreachable!()).is_err());
    assert_eq!(vm.location().pc, 0);
    vm.complete(event)?;
    assert_eq!(vm.location().pc, decoded.next);
    assert!(vm.run(&context(), |_| unreachable!())?.is_none());
    Ok(())
}

#[test]
fn lb_en_rejects_unverified_selectors_and_truncated_expressions() -> Result<()> {
    for (op, body) in [
        (0x61, &b"1\x002\x003"[..]),
        (0x61, b"1\x002\0\0"),
        (0x61, b"1\x002\x003\x004\0"),
        (0x60, b"\x01\x001\x002\x003\0"),
        (0x60, b"\0\x001\x002\x00+\0"),
        (0x62, b"d\x001\0"),
        (0x62, &[26, 0, 1, 0]),
        (0x66, &[7, 0]),
    ] {
        let mut vm = start("lb_en", &record(op, body))?;
        assert!(vm.run(&context(), |_| unreachable!()).is_err());
        assert_eq!(vm.location().pc, 0);
    }
    Ok(())
}

#[test]
fn lb_en_binding_check_uses_the_mounted_task_table_and_function_selectors() -> Result<()> {
    let dialect = Dialect::named("lb_en")?;
    let mut scratch = vec![];
    let code = record(0x5a, &[2, 0, 1, 0]);
    let r = dialect.decode(&code, 0, &mut scratch)?;
    dialect.check_native_binding(&r, Some(b"task::Popup\0task::InfoSelect\0"))?;
    for table in [
        None,
        Some(&b"task::InfoSelect\0task::Popup\0"[..]),
        Some(b"task::InfoSelect\0"),
    ] {
        assert!(dialect.check_native_binding(&r, table).is_err());
    }
    for (selector, length, accepted) in [
        (0u16, 6, false),
        (1, 6, false),
        (201, 6, true),
        (201, 4, false),
        (201, 8, false),
        (104, 0, true),
        (104, 2, false),
        (102, 6, true),
    ] {
        let mut data = [0u16.to_le_bytes(), selector.to_le_bytes()].concat();
        data.resize(4 + length, 0);
        let code = record(0x5b, &data);
        let r = dialect.decode(&code, 0, &mut scratch)?;
        assert_eq!(dialect.check_native_binding(&r, None).is_ok(), accepted);
    }
    Ok(())
}

fn lb_script(values: &[(u16, i16)], ops: &[(u8, &[u8])]) -> Result<Scenario> {
    let mut code = vec![];
    for &(id, n) in values {
        code.extend(record(1, &[id.to_le_bytes(), n.to_le_bytes()].concat()));
    }
    for &(op, args) in ops {
        code.extend(record(op, args));
    }
    code.extend(record(0x18, &[]));
    let mut vm = start("lb_en", &code)?;
    assert!(vm.run(&context(), |_| unreachable!())?.is_none());
    Ok(vm)
}

#[test]
fn lb_training_distinguishes_direct_and_deferred_growth() -> Result<()> {
    let vm = lb_script(&[(8047, 80)], &[(0x60, b"\0\x0015\x000\x000\0")])?;
    for (actor, points) in [(0, 20), (1, 30), (9, 18)] {
        let mut total = 0;
        for stat in 0..7 {
            let offset = stat * 15 + actor;
            let delta = vm.assigned(6076 + offset).unwrap();
            total += delta;
            assert!((0..=9).contains(&delta));
            assert_eq!(
                vm.assigned(8047 + offset),
                Some(delta + if offset == 0 { 80 } else { 0 })
            );
        }
        assert_eq!(total, points);
    }
    let vm = lb_script(&[(8047, 80)], &[(0x61, b"20\x000\x006\0")])?;
    assert_eq!(vm.assigned(8047), Some(80));
    assert_eq!(vm.assigned(8062), None);
    assert_eq!(
        (0..7)
            .map(|s| vm.assigned(6076 + s * 15).unwrap())
            .sum::<i16>(),
        20
    );
    Ok(())
}

#[test]
fn lb_game_searches_both_orders_and_classifies_once() -> Result<()> {
    for (side, offset) in [("0", 0), ("1", 9)] {
        let args = format!("d\0{side}\x002\0");
        let vm = lb_script(
            &[
                (6101, 7),
                (6124 + offset + 4, 7),
                (6142 + offset + 1, 7),
                (6217, 4),
                (6218, 19),
                (6221, 3),
            ],
            &[
                (0x62, args.as_bytes()),
                (0x62, &[30, 0]),
                (1, &[0x4a, 0x18, 0, 0]),
                (0x62, &[30, 0]),
            ],
        )?;
        assert_eq!(vm.assigned(6116), Some(4));
        assert_eq!(vm.assigned(6121), Some(1));
        assert_eq!(vm.assigned(6220), Some(4));
        assert_eq!(vm.assigned(372), Some(1));
    }
    let vm = lb_script(&[(6099, 127), (6114, 5)], &[(0x62, b"d\x000\x000\0")])?;
    assert_eq!(vm.assigned(6114), Some(5));
    Ok(())
}

#[test]
fn lb_flags_route_limits_and_reset_ranges() -> Result<()> {
    for (selector, id) in [(0, 367), (4, 627)] {
        for (prior, result) in [(0, 1), (1, 0)] {
            let vm = lb_script(&[(6335, 3), (id + 259, prior)], &[(0x66, &[selector, 0])])?;
            assert_eq!(vm.assigned(20001), Some(result));
        }
    }
    let vm = lb_script(
        &[(6387, 1), (6347, 1), (6354, 35), (359, 1)],
        &[
            (0x66, &[1, 0]),
            (0x66, &[2, 0]),
            (0x66, &[3, 0]),
            (0x66, &[6, 0]),
        ],
    )?;
    for (id, n) in [
        (20001, 1),
        (6346, 1),
        (6348, 1),
        (6354, 36),
        (360, 1),
        (6076, 0),
        (6345, 0),
    ] {
        assert_eq!(vm.assigned(id), Some(n), "variable {id}");
    }
    Ok(())
}

#[test]
fn lb_deferred_results_consume_the_deltas_only_once() -> Result<()> {
    for day in [15, 20] {
        let mut code = record(1, &[6003u16.to_le_bytes(), u16::to_le_bytes(day)].concat());
        if day == 20 {
            code.extend(record(0x61, b"20\x000\x008\0"));
        }
        for (id, value) in [
            (8047u16, 32i16),
            (8053, 35),
            (6076, 5),
            (6082, 4),
            (6097, -1),
            (8068, 24),
        ] {
            code.extend(record(1, &[id.to_le_bytes(), value.to_le_bytes()].concat()));
        }
        for _ in 0..2 {
            code.extend(record(0x5a, &[1, 0, 0, 0]));
        }
        code.extend(record(0x18, &[]));
        let pak = common::pak_rows(31, &["boot".into(), "_TASK".into()], |i| {
            if i == 0 {
                &code
            } else {
                b"task::PtParameterUp\0"
            }
        });
        let mut vm = Scenario::from_pak(pak, &config("lb_en"), &context())?;
        for _ in 0..2 {
            let event = vm.run(&context(), |_| unreachable!())?.unwrap();
            vm.complete(event)?;
            assert_eq!(vm.assigned(8047), Some(if day == 20 { 32 } else { 37 }));
            assert_eq!(vm.assigned(8053), Some(39));
            assert_eq!(vm.assigned(8068), Some(24));
            assert_eq!(vm.assigned(6082), Some(0));
            assert_eq!(vm.assigned(6097), Some(0));
        }
    }
    Ok(())
}

#[test]
fn lb_accessories_preserve_slot_indices_and_evaluate_the_incoming_item_once() -> Result<()> {
    let table = lb_table(0);
    for (mode, tail, reads) in [(0, &b"#6293\0"[..], 1), (1, b"Cancel\0", 0)] {
        let mut data = vec![0x71, 0x17, 0x41, 4, 0, 0, mode, 0];
        data.extend(tail);
        let mut code = vec![];
        for (id, n) in [(6411u16, 1u16), (6426, 141), (6441, 2)] {
            code.extend(record(1, &[id.to_le_bytes(), n.to_le_bytes()].concat()));
        }
        let pc = code.len();
        code.extend(record(0x5e, &data));
        code.extend(record(0x18, &[]));
        let pak = common::pak_rows(31, &["boot".into(), "SEEN8500".into()], |i| {
            if i == 0 { &code } else { &table }
        });
        let mut vm = Scenario::from_pak(pak, &config("lb_en"), &context())?;
        let mut count = 0;
        let event = vm
            .run(&context(), |id| {
                assert_eq!(id, 6293);
                count += 1;
                Ok(3)
            })?
            .unwrap();
        assert_eq!(count, reads);
        assert_eq!(event.location.pc, pc);
        let Operation::Native { operands, .. } = &event.operation else {
            panic!()
        };
        assert_eq!(&operands[0..2], &6001u16.to_le_bytes());
        assert_eq!(vm.assigned(6426), Some(141));
        assert_eq!(&operands[14..18], &[0; 4]);
        assert_eq!(operands.len(), if mode == 0 { 42 } else { 62 });
        vm.complete(event)?;
        assert!(vm.run(&context(), |_| unreachable!())?.is_none());
    }
    Ok(())
}

#[test]
fn lb_popup_pairs_and_battle_scenes_keep_record_boundaries() -> Result<()> {
    let dialect = Dialect::named("lb_en")?;
    let mut scratch = vec![];
    let valid = [1, 0, 0, 0, 3, 0, 65, 0, 0, 0, 66, 0, 0, 0];
    for n in 2..=valid.len() {
        let bytes = record(0x5a, &valid[..n]);
        let r = dialect.decode(&bytes, 0, &mut scratch)?;
        assert_eq!(
            dialect
                .check_native_binding(&r, Some(b"task::Popup\0"))
                .is_ok(),
            n == valid.len()
        );
    }
    for selector in [10u16, 500] {
        let bytes = [record(0x5c, &selector.to_le_bytes()), record(0x18, &[])].concat();
        let mut vm = start("lb_en", &bytes)?;
        let event = vm.run(&context(), |_| unreachable!())?.unwrap();
        assert_eq!(vm.location().pc, 0);
        vm.complete(event)?;
        assert_eq!(vm.location().pc, 6);
    }
    Ok(())
}

#[test]
fn lb_en_accessory_bytes_keep_high_indices_and_the_empty_sentinel() -> Result<()> {
    let vm = lb_script(
        &[
            (6404, 141),
            (6405, 141),
            (6449, 255),
            (6450, 140),
            (6451, 140),
        ],
        &[],
    )?;
    for (id, n) in [
        (6404, -115),
        (6405, 141),
        (6449, -1),
        (6450, 140),
        (6451, -116),
    ] {
        assert_eq!(vm.assigned(id), Some(n));
    }
    Ok(())
}

#[test]
fn lb_titles_read_variable_operands_and_write_recipient_slots() -> Result<()> {
    let args = [0u16, 201, 20002, 20003, 20001]
        .map(u16::to_le_bytes)
        .concat();
    for (mood, turn, expected) in [
        (0, 2, 711),
        (1, 0, 712),
        (2, 1, 713),
        (3, 12, 714),
        (3, 11, 715),
        (4, 12, 716),
        (4, 1, 717),
        (5, 12, 718),
        (5, 2, 719),
        (5, 1, 720),
        (6, 0, 0),
    ] {
        let vm = lb_script(
            &[
                (20002, 10),
                (20003, 6),
                (20001, 0),
                (6151, 1),
                (6175, mood),
                (6167, turn),
                (8023, expected),
                (8038, 23),
            ],
            &[(0x5b, &args)],
        )?;
        assert_eq!(vm.assigned(8023), Some(expected));
        assert_eq!(vm.assigned(8038), Some(0));
        assert_eq!(vm.assigned(20001), Some(0));
    }
    let mut vm = start("lb_en", &record(0x5b, &args))?;
    let mut calls = vec![];
    assert!(
        vm.run(&context(), |id| {
            calls.push(id);
            Ok(if id == 20003 { 15 } else { 0 })
        })
        .is_err()
    );
    assert_eq!(calls, [20002, 20003, 20001]);
    assert_eq!(vm.location().pc, 0);
    assert_eq!(vm.assigned(8032), None);
    Ok(())
}

#[test]
fn lb_anime_rejects_partial_tracks_and_unknown_modes() -> Result<()> {
    let dialect = Dialect::named("lb_en")?;
    for args in [
        &[0, 0, 0][..],
        &[1, 0, 0, 0, 0, 0],
        &[1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 0],
        &[2, 0, 100, 0],
        &[3, 0, 1],
        &[4, 0, 255, 1],
        &[5, 0],
        &[255, 255, 0, 0],
    ] {
        let code = record(0x5a, &[&[1, 0], args].concat());
        let mut scratch = vec![];
        let decoded = dialect.decode(&code, 0, &mut scratch)?;
        assert!(
            dialect
                .check_native_binding(&decoded, Some(b"task::Anime\0"))
                .is_err()
        );
    }
    Ok(())
}

#[test]
fn lb_anime_densen_only_accepts_known_triplets() -> Result<()> {
    let dialect = Dialect::named("lb_en")?;
    for args in [
        &[][..],
        &[0x81],
        &[0x82, 0x65],
        &[0x84, 0x65, 0],
        &[0x81, 0x65],
        &[0x84, 0x65],
    ] {
        let code = record(0x5a, &[&[1, 0], args].concat());
        let mut scratch = vec![];
        let decoded = dialect.decode(&code, 0, &mut scratch)?;
        assert_eq!(
            dialect
                .check_native_binding(&decoded, Some(b"task::Densen\0"))
                .is_ok(),
            matches!(args, [0x81 | 0x84, 0x65])
        );
    }
    Ok(())
}

#[test]
fn lb_anime_moji_rejects_partial_operands_and_invalid_slots() -> Result<()> {
    let dialect = Dialect::named("lb_en")?;
    for args in [
        &[1, 0][..],
        &[1, 0, 97],
        &[1, 0, 1, 3, 1],
        &[1, 0, 1, 2, 0, 255],
        &[1, 0, 0, 3],
        &[1, 0, 1, 2, 0, 0, 1],
    ] {
        let code = record(0x5a, &[&[1, 0], args].concat());
        let mut scratch = vec![];
        let decoded = dialect.decode(&code, 0, &mut scratch)?;
        assert!(
            dialect
                .check_native_binding(&decoded, Some(b"task::Moji\0"))
                .is_err()
        );
    }
    Ok(())
}

#[test]
fn lb_en_gmfunc_match_scratch_and_verdict_banks() -> Result<()> {
    for selector in (1u16..=4).chain(8..=29) {
        let args = selector.to_le_bytes();
        let vm = lb_script(
            &[
                (351, 1),
                (352, 0),
                (6142, 3),
                (6133, 4),
                (6079, 7),
                (6080, 8),
                (22185, 99),
                (22225, 10),
                (6186, 1),
                (6190, 0),
                (6191, 0),
                (6192, 0),
                (365, 1),
                (364, 1),
                (363, 1),
            ],
            &[(0x62, &args)],
        )?;
        if (8..=24).contains(&selector) {
            assert_eq!(vm.assigned(6099), Some(7));
            assert_eq!(vm.assigned(6100), Some(8));
            assert_eq!(vm.assigned(22322), Some(114));
            assert!(matches!(vm.assigned(6222), Some(0..=6)));
        }
        if selector == 26 || selector == 27 {
            assert_eq!(vm.assigned(6227), Some(1));
            assert_eq!(vm.assigned(6231), Some(0));
        }
    }
    let vm = lb_script(
        &[(6208, 4), (6209, 1), (6190, 0), (6191, -1), (6192, 2)],
        &[(0x62, &[2, 0])],
    )?;
    assert_eq!(
        [358, 359, 360, 361].map(|id| vm.assigned(id)),
        [Some(1), Some(1), None, Some(1)]
    );
    Ok(())
}

#[test]
fn lb_en_room_variables_use_the_sparse_map() -> Result<()> {
    let vm = lb_script(
        &[(6073, 4), (6074, 0), (6077, 7)],
        &[(0, b"\x41\x1f#24005\0"), (0, b"\x42\x1f#24006\0")],
    )?;
    assert_eq!(vm.assigned(8001), Some(1));
    assert_eq!(vm.assigned(8002), Some(7));
    Ok(())
}

#[test]
fn lb_en_message_uses_current_name_pair_and_pitch_count() -> Result<()> {
    let wide = |s: &str| {
        s.encode_utf16()
            .chain([0])
            .flat_map(u16::to_le_bytes)
            .collect::<Vec<_>>()
    };
    let mut code = record(0x19, &[vec![1, 0], wide("青")].concat());
    code.extend(record(0x19, &[vec![2, 0], wide("Blue")].concat()));
    code.extend(record(0x0b, &[6, 0, 1, 0, 2, 0]));
    code.extend(record(1, &[0x60, 0x18, 11, 0]));
    code.extend(record(
        0x1f,
        &[
            vec![5, 0],
            wide("$(6,0)$d$V(#6240+1)"),
            wide("$(6,1)\n$v(#6240+1)"),
            vec![5],
        ]
        .concat(),
    ));
    code.extend(record(0x18, &[]));
    let mut vm = start("lb_en", &code)?;
    let event = vm.run(&context(), |_| unreachable!())?.unwrap();
    let Operation::Text(line) = &event.operation else {
        panic!("expected LB message")
    };
    assert_eq!(line.text, ["青\n１２", "Blue\n12", "青\n１２"]);
    Ok(())
}

#[test]
fn lb_en_spoken_caption_keeps_the_name_and_literal_at_signs() -> Result<()> {
    let mut data = vec![0, 0];
    for line in ["`声@「テスト」", "`Guest@❝Meet @ noon❞"] {
        data.extend(line.encode_utf16().chain([0]).flat_map(u16::to_le_bytes));
    }
    data.push(5);
    let mut vm = start("lb_en", &record(0x1f, &data))?;
    let event = vm.run(&context(), |_| unreachable!())?.unwrap();
    let Operation::Text(line) = &event.operation else {
        panic!("expected LB message")
    };
    assert_eq!(line.text[0], "声  「テスト」");
    assert_eq!(line.text[1], "Guest  “Meet @ noon”");
    Ok(())
}

#[test]
fn lb_en_all_native_entries_resolve_without_a_catch_all() -> Result<()> {
    let dialect = Dialect::named("lb_en")?;
    assert_eq!(dialect.unmapped().collect::<Vec<_>>(), vec![]);
    let mut code = vec![];
    for op in [2, 0x40, 0x41, 0x57, 0x63, 0x6a] {
        code.extend(record(op, &[]));
    }
    code.extend(record(0x57, &[255, 255]));
    code.extend(record(0x1a, &[1, 0, 65, 0, 0, 0]));
    code.extend(record(0x69, &[1, 0, 65, 0, 0, 0, 66, 0, 0, 0]));
    code.extend(record(0x23, &[42, 0, 74, 0, 0, 0, 69, 0, 0, 0]));
    code.extend(record(0x25, &[]));
    code.extend(record(0x18, &[]));
    let mut vm = start("lb_en", &code)?;
    let ev = vm.run(&context(), |_| unreachable!())?.unwrap();
    let Operation::Text(line) = &ev.operation else {
        panic!("expected LOG")
    };
    assert_eq!(line.text, ["J", "E", "J"]);
    assert_eq!((line.voice, line.control), (42, 16));
    vm.complete(ev)?;
    let ev = vm.run(&context(), |_| unreachable!())?.unwrap();
    assert!(matches!(
        ev.operation,
        Operation::LogEnd {
            mode: 0,
            timing_ms: [0, 0, 0]
        }
    ));
    vm.complete(ev)?;
    assert!(vm.run(&context(), |_| unreachable!())?.is_none());

    for (op, body) in [
        (0x02, &[1][..]),
        (0x1a, &[0, 128, 0, 0]),
        (0x23, &[0; 4]),
        (0x25, &[0]),
        (0x30, &[0; 6]),
        (0x42, &[0]),
        (0x57, &[0; 3]),
        (0x5f, &[0]),
        (0x69, &[144, 1, 0, 0, 0, 0]),
        (0x69, &[0; 4]),
        (0x6a, &[0]),
        (0x6b, &[]),
        (0xff, &[]),
    ] {
        assert!(
            dialect.decode(&record(op, body), 0, &mut vec![]).is_err(),
            "accepted {op:02x}"
        );
    }
    let mut cfg = config("lb_en");
    cfg.opcodes = vec!["UNKNOWN".into(); 107];
    assert!(
        cfg.compile()?
            .decode(&record(0x6a, &[]), 0, &mut vec![])
            .is_err()
    );
    Ok(())
}
