// SPDX-License-Identifier: MPL-2.0
//! Authored LUCA control records. Numeric operands and branch PCs are bytes
//! from the script, independent of any title data.
mod common;
use anyhow::Result;
use crysirror_core::state::ClientId;
use crysirror_luca::vm::{Operation, Scenario};
use crysirror_resource::DecodeContext;

fn emit(code: &mut Vec<u8>, op: u8, body: &[u8]) {
    code.extend(((4 + body.len()) as u16).to_le_bytes());
    code.extend([op, 0]);
    code.extend(body);
    code.resize(code.len().next_multiple_of(2), 0);
}
fn words(args: &[i16]) -> Vec<u8> {
    args.iter().flat_map(|n| n.to_le_bytes()).collect()
}
fn expr(s: &str) -> Vec<u8> {
    [words(&[-(s.len() as i16)]), s.as_bytes().to_vec(), vec![0]].concat()
}
fn calc(code: &mut Vec<u8>, op: u8, id: i16, text: &str) {
    emit(code, op, &[words(&[id]), expr(text)].concat());
}
fn setup(mut code: Vec<u8>) -> Result<(DecodeContext, Scenario)> {
    let cx = DecodeContext::new(ClientId(1));
    let mut script = vec![4, 0, 26, 0];
    script.append(&mut code);
    emit(&mut script, 0x48, &[1, 0]);
    emit(&mut script, 0x19, &[]);
    let mut vm = Scenario::start(&common::game(&script, &cx)?, &cx)?;
    let start = vm.run(&cx, |_| unreachable!())?.unwrap();
    vm.complete(start)?;
    Ok((cx, vm))
}
fn execute(code: Vec<u8>) -> Result<Scenario> {
    let (cx, mut vm) = setup(code)?;
    let wait = vm
        .run(&cx, |id| anyhow::bail!("unexpected lookup {id}"))?
        .unwrap();
    assert!(matches!(wait.operation, Operation::Wait(1)));
    vm.complete(wait)?;
    Ok(vm)
}

#[test]
fn numeric_banks_and_indexed_destinations() -> Result<()> {
    let mut code = vec![];
    for (id, n) in [
        (1, -1),
        (2001, 11),
        (4001, 11),
        (6001, -200),
        (8001, -10),
        (26001, 3),
        (28001, 800),
    ] {
        emit(&mut code, 1, &words(&[id, n]));
    }
    emit(
        &mut code,
        1,
        &[words(&[-8001]), expr("#1+2"), words(&[5, -1])].concat(),
    );
    emit(
        &mut code,
        0,
        &[
            words(&[-30001]),
            expr("#8002-5"),
            expr("0xffff"),
            words(&[1]),
        ]
        .concat(),
    );
    calc(&mut code, 0, 8003, "#30001[1] - 65536");
    let vm = execute(code)?;
    for (id, n) in [
        (1, 0),
        (2001, 3),
        (4001, 7),
        (6001, -128),
        (8001, -10),
        (8002, 5),
        (8003, -1),
        (26001, 1),
        (28001, 255),
        (30002, -1),
    ] {
        assert_eq!(vm.assigned(id), Some(n), "#{id}");
    }
    Ok(())
}

#[test]
fn arithmetic_and_native_operator_tiers() -> Result<()> {
    let mut code = vec![];
    for (op, text) in [
        (0, "3"),
        (3, "7"),
        (4, "21"),
        (5, "3"),
        (6, "2"),
        (7, "5"),
        (8, "0x0f"),
        (9, "16"),
    ] {
        calc(&mut code, op, 8001, text);
    }
    for (id, text) in [
        (8002, "0b11 + 4 * (5 - 2)"),
        (8003, "1 || 0 && 0"),
        (8004, "(8 >> 1) | 2"),
        (8005, "!0 && (-1 < 1)"),
        (8006, "5 == 4+1"),
        (8007, "1 | 2 & 2"),
        (8008, "(-17 % 4) * -3"),
        (8009, "1 << 4+1"),
    ] {
        calc(&mut code, 0, id, text);
    }
    for op in [6, 7] {
        calc(&mut code, op, 8010 + op as i16, "0");
    }
    emit(&mut code, 0, &words(&[8011, 3, 49, 43, 50, 0]));
    let vm = execute(code)?;
    for (i, n) in [31, 15, 0, 18, 1, 1, 2, 3, 32].into_iter().enumerate() {
        assert_eq!(vm.assigned(8001 + i as u16), Some(n));
    }
    assert_eq!(vm.assigned(8011), Some(3));
    for id in [8016, 8017] {
        assert_eq!(vm.assigned(id), Some(0));
    }
    Ok(())
}

#[test]
fn byte_run_and_inclusive_range_preserve_neighbors() -> Result<()> {
    let mut code = vec![];
    emit(
        &mut code,
        0x0d,
        &[words(&[-8001]), expr("1"), vec![255, 128, 1, 2]].concat(),
    );
    emit(&mut code, 0x0e, &words(&[8003, 8004, -2]));
    emit(&mut code, 0x0e, &words(&[8005, 8002]));
    emit(&mut code, 0x0e, &words(&[8006, 8006]));
    let vm = execute(code)?;
    assert_eq!(vm.assigned(8001), None);
    for (i, n) in [255, -2, -2, 2, 0].into_iter().enumerate() {
        assert_eq!(vm.assigned(8002 + i as u16), Some(n));
    }
    Ok(())
}

#[test]
fn invalid_operands_leave_pc_and_bank_untouched() -> Result<()> {
    for bad in [
        "1/0",
        "1%0",
        "#8001[-8002]",
        "(4+2",
        "1+",
        "4 5",
        "@missing()",
        &"(".repeat(80),
    ] {
        let mut code = vec![];
        calc(&mut code, 0, 8001, bad);
        let (cx, mut vm) = setup(code)?;
        assert!(vm.run(&cx, |_| unreachable!()).is_err(), "{bad}");
        assert_eq!(vm.location().pc, 4);
        assert_eq!(vm.assigned(8001), None);
    }
    for (op, data, id) in [
        (0x0d, words(&[32767, 1]), 32767),
        (0x0e, words(&[23999, 24001, 7]), 23999),
    ] {
        let mut code = vec![];
        emit(&mut code, op, &data);
        let (cx, mut vm) = setup(code)?;
        assert!(vm.run(&cx, |_| unreachable!()).is_err());
        assert_eq!(vm.assigned(id), None);
    }
    Ok(())
}

#[test]
fn ongoto_selects_a_named_chapter_or_falls_through() -> Result<()> {
    for (selector, chapter) in [("0", 1), ("1", 2), ("-255", 2), ("2", 1)] {
        let mut code = vec![];
        let mut table = expr(selector);
        table.extend(words(&[0, -1, -1]));
        table.extend(expr("test_01章"));
        let target = 4 + (4 + table.len() + 4).next_multiple_of(2);
        table.extend((target as u32).to_le_bytes());
        emit(&mut code, 0x10, &table);
        let vm = execute(code)?;
        assert_eq!(vm.location().chapter, chapter);
    }
    Ok(())
}

#[test]
fn random_bounds_and_omitted_string_references() -> Result<()> {
    let mut code = vec![];
    emit(&mut code, 0x0b, &words(&[1, 0, 27]));
    for i in 0..32 {
        emit(
            &mut code,
            0x0a,
            &[
                words(&[30001 + i]),
                expr("12"),
                expr(if i == 0 { "12" } else { "9" }),
            ]
            .concat(),
        );
    }
    let vm = execute(code)?;
    assert_eq!(vm.string_ids(1), Some([27; 3]));
    assert_eq!(vm.assigned(30001), Some(12));
    let draws: std::collections::BTreeSet<_> =
        (30002..=30032).map(|id| vm.assigned(id).unwrap()).collect();
    assert_eq!(draws, std::collections::BTreeSet::from([9, 10, 11, 12]));
    Ok(())
}

#[test]
fn inert_win64_cases_fall_through_but_unknown_opcodes_yield() -> Result<()> {
    let mut code = Vec::new();
    for op in [0x5e, 0x5f] {
        emit(&mut code, op, &[1, 2, 255, 0, 3]);
    }
    for op in [0x6e, 0x6f, 0x80, 0x83, 0x84] {
        emit(&mut code, op, &[]);
    }
    emit(&mut code, 0x02, &[7, 8]);
    let (cx, mut vm) = setup(code)?;
    assert!(
        matches!(vm.run(&cx, |_| unreachable!())?.unwrap().operation, Operation::Native { opcode: 2, operands } if operands == [7,8])
    );
    Ok(())
}

#[test]
fn localized_references_and_bounded_dynamic_strings_feed_expressions() -> Result<()> {
    let mut code = Vec::new();
    emit(&mut code, 0x1d, &[words(&[201]), expr("ABC")].concat());
    emit(&mut code, 0x0b, &words(&[1, 0, 201, -1, -1]));
    emit(&mut code, 0x1e, &words(&[101, 5, 8, 8]));
    emit(&mut code, 0x0b, &words(&[101, 2, 1, 1, 1]));
    calc(&mut code, 0, 8001, "$101==$1");
    emit(&mut code, 0x0c, &words(&[101, 1, 68, 0, 69, 0, 70, 0]));
    calc(&mut code, 0, 8002, "$101.size");
    calc(&mut code, 0, 8003, "$101 == \"abcde\" && $1 != $101");
    emit(&mut code, 0x0b, &words(&[101, 1, 65, 0, 66, 0, 67, 0]));
    calc(&mut code, 0, 8004, "$101 == \"C\"");
    let vm = execute(code)?;
    for (id, value) in [(8001, 1), (8002, 5), (8003, 1), (8004, 1)] {
        assert_eq!(vm.assigned(id), Some(value));
    }
    Ok(())
}

#[test]
fn malformed_lists_strings_and_debug_records_never_advance() -> Result<()> {
    for (op, bytes) in [
        (0x21, words(&[-1])),
        (0x22, words(&[1000])),
        (0x23, words(&[1, 0])),
        (0x23, words(&[0, 1, 5, 6])),
        (0x1d, words(&[200, 0])),
        (0x1e, words(&[101, -1])),
        (0x0c, words(&[101, 1, 65, 0])),
        (0x7d, words(&[0, 37, 110, 0])),
        (0x7d, words(&[0, 37, 100])),
    ] {
        let mut code = vec![];
        emit(&mut code, op, &bytes);
        let (cx, mut vm) = setup(code)?;
        assert!(vm.run(&cx, |_| unreachable!()).is_err(), "{op:#04x}");
        assert_eq!(vm.location().pc, 4);
    }
    Ok(())
}

#[test]
fn bulk_range_loops_use_a_separate_write_budget() -> Result<()> {
    let mut code = vec![];
    emit(&mut code, 0x0e, &words(&[1, 11999, 1]));
    emit(&mut code, 0x0f, &4u32.to_le_bytes());
    let (cx, mut vm) = setup(code)?;
    let error = vm.run(&cx, |_| unreachable!()).unwrap_err();
    assert!(error.to_string().contains("bulk write limit"));
    assert_eq!(vm.location().pc, 4);
    Ok(())
}
