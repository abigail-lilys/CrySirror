use super::*;

#[test]
fn nested_calls_resume_the_inner_wait_then_restore_both_callers() -> Result<()> {
    let mut code = vec![];
    register(&mut code, 7, |b| {
        op(b, &[42, 8], 0x17);
        op(b, &[0], 0x06);
        op(b, &[4], 0x0c);
    });
    register(&mut code, 8, |b| {
        op(b, &[3, 22], 0x18);
        op(b, &[0], 0x06);
        op(b, &[5], 0x0c);
    });
    code.push(0);
    let library = Library::load(module(code))?;
    let mut main = vec![0x19, 0, 0, 0, 0];
    op(&mut main, &[99, 17, 7], 0x17);
    main.push(0);
    let mut bytes = vec![1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0];
    bytes.extend(main);
    let script = Module::parse("test", bytes)?;
    let mut vm = Machine::new(0);
    assert_eq!(vm.run(&script, &library, &mut 64)?, Event::System(22));
    assert_eq!(vm.frames.len(), 2);
    assert_eq!(vm.arguments(), [Value::Int(3)]);
    let mut vm: Machine = serde_json::from_slice(&serde_json::to_vec(&vm)?)?;
    assert_eq!(vm.validate_wait(&script, &library)?, 22);
    vm.complete(1, None)?;
    assert_eq!(vm.run(&script, &library, &mut 64)?, Event::End);
    assert!(vm.frames.is_empty());
    assert_eq!(vm.arguments(), [Value::Int(99)]);
    assert_eq!((vm.vars.byte(4), vm.vars.byte(5)), (17, 42));
    Ok(())
}

#[test]
fn random_bound_is_a_single_stack_operand_without_an_immediate() {
    let mut body = vec![];
    op(&mut body, &[42, 9], 0x39);
    body.push(0);
    let script = module(body);
    assert_eq!(script.fetch(10).unwrap().1, 11);
    assert_eq!(script.fetch(11).unwrap().0.op, 0);
    let mut vm = Machine::new(0);
    vm.random_seed = Some(5489);
    assert_eq!(vm.run(&script, &empty_lib(), &mut 4).unwrap(), Event::End);
    assert_eq!(vm.pc, 11);
    assert_eq!(vm.arguments(), &[Value::Int(42), Value::Int(2)]);
    for (args, reason) in [
        (vec![], "operand stack underflow"),
        (vec![0], "zero MES random bound"),
    ] {
        let mut code = vec![];
        op(&mut code, &args, 0x39);
        code.push(0);
        let mut vm = Machine::new(0);
        vm.random_seed = Some(5489);
        let script = module(code);
        let lib = empty_lib();
        let error = vm.run(&script, &lib, &mut 4).unwrap_err();
        assert!(format!("{error:#}").contains(reason));
    }
}

#[test]
fn scenario_transfer_enters_the_new_code_and_preserves_global_state() {
    let mut old = Vec::new();
    op(&mut old, &[4, 104], 0x0c);
    old.extend(b"\x33second.mes\0");
    op(&mut old, &[0, 21], 0x18);
    old.push(0);
    let mut body = Vec::new();
    op(&mut body, &[104], 0x02);
    body.push(0);
    let mut second = module(body);
    second.name = "SECOND.MES".into();
    let mut vm = Machine::new(0);
    assert_eq!(
        vm.run(&module(old), &empty_lib(), &mut 32).unwrap(),
        Event::System(21)
    );
    assert!(vm.transfer(&module(vec![0])).is_err());
    vm.transfer(&second).unwrap();
    assert_eq!((vm.pc, vm.label), (0, None));
    assert_eq!(vm.run(&second, &empty_lib(), &mut 32).unwrap(), Event::End);
    assert_eq!(vm.arguments(), &[Value::Int(4)]);
}

#[test]
fn native_record_commands_snapshot_restore_and_erase_tagged_slots() {
    let mut code = Vec::new();
    code.extend(b"\x33resource\0");
    op(&mut code, &[7], 0x0f);
    op(&mut code, &[90, 8], 0x0f);
    op(&mut code, &[12, 5, 2, 7, 4, 27], 0x18);
    op(&mut code, &[12, 5, 20, 2, 27], 0x18);
    op(&mut code, &[12, 5, 5, 27], 0x18);
    op(&mut code, &[12, 5, 18, 2, 27], 0x18);
    op(&mut code, &[12, 5, 1, 8, 4, 27], 0x18);
    op(&mut code, &[5, 6, 27], 0x18);
    op(&mut code, &[12, 5, 18, 2, 27], 0x18);
    code.push(0);
    let mut vm = Machine::new(0);
    assert_eq!(
        vm.run(&module(code), &empty_lib(), &mut 100).unwrap(),
        Event::End
    );
    assert_eq!(
        vm.arguments(),
        [Value::Int(1), Value::Int(0), Value::Int(0)]
    );
    assert_eq!(vm.vars.values[1][&20], Value::Bytes(b"resource".to_vec()));
    assert_eq!(vm.vars.values[1][&21], Value::Int(90));
    assert!(vm.vars.records.is_empty());
}

fn module(code: Vec<u8>) -> Module {
    let mut bytes = vec![0; 8];
    bytes.extend(code);
    Module::parse("test", bytes).unwrap()
}
fn integer(code: &mut Vec<u8>, v: i32) {
    code.push(0x32);
    code.extend(v.to_be_bytes());
}
fn op(code: &mut Vec<u8>, values: &[i32], opcode: u8) {
    for &v in values {
        integer(code, v);
    }
    code.push(opcode);
}
fn empty_lib() -> Library {
    Library::load(module(vec![0])).unwrap()
}

fn register(lib: &mut Vec<u8>, id: i32, body: impl FnOnce(&mut Vec<u8>)) {
    integer(lib, 1);
    integer(lib, id);
    let skip = lib.len();
    lib.extend([0x16, 0, 0, 0, 0]);
    body(lib);
    lib.extend([0x01, 0, 0, 0, 0]);
    let end = lib.len() as u32;
    lib[skip + 1..skip + 5].copy_from_slice(&end.to_be_bytes());
}

#[test]
fn random_requires_an_explicit_seed_and_uses_unsigned_bounds() -> Result<()> {
    let lib = empty_lib();
    let mut code = Vec::new();
    op(&mut code, &[-1], 0x39);
    code.push(0);
    let script = module(code);
    let mut vm = Machine::new(0);
    let err = vm.run(&script, &lib, &mut 3).unwrap_err();
    assert!(format!("{err:#}").contains("missing MES session seed"));
    assert_eq!(vm.pc, 5);

    // The native divisor is the unsigned bit pattern, so -1 exposes the first word.
    for (seed, first) in [
        (0, 2_357_136_044u32),
        (1, 1_791_095_845),
        (5489, 3_499_211_612),
    ] {
        let mut vm = Machine::new(0);
        vm.random_seed = Some(seed);
        assert_eq!(vm.run(&script, &lib, &mut 3)?, Event::End);
        assert_eq!(vm.arguments(), [Value::Int(first as i32)]);
    }
    Ok(())
}

#[test]
fn random_reseeds_at_each_draw_including_after_a_saved_wait() -> Result<()> {
    let mut bytes = vec![1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0x19, 0, 0, 0, 0];
    for slot in 0..2 {
        op(&mut bytes, &[9], 0x39);
        op(&mut bytes, &[slot], 0x0c);
    }
    op(&mut bytes, &[3, 22], 0x18);
    op(&mut bytes, &[9], 0x39);
    bytes.push(0);
    let script = Module::parse("draw", bytes)?;
    let lib = empty_lib();
    let mut vm = Machine::new(0);
    vm.random_seed = Some(5489);
    assert_eq!(vm.run(&script, &lib, &mut 16)?, Event::System(22));
    assert_eq!((vm.vars.byte(0), vm.vars.byte(1)), (2, 2));
    let mut saved: Machine = serde_json::from_slice(&serde_json::to_vec(&vm)?)?;
    assert_eq!(saved.random_seed, Some(5489));
    assert_eq!(saved.validate_wait(&script, &lib)?, 22);
    for state in [&mut vm, &mut saved] {
        state.complete(1, None)?;
        assert_eq!(state.run(&script, &lib, &mut 3)?, Event::End);
        assert_eq!(state.arguments(), [Value::Int(2)]);
    }
    Ok(())
}

#[test]
fn only_extended_byte_stores_accept_the_larger_slot_range() -> Result<()> {
    let lib = empty_lib();
    for index in [-1, 0, 16_383, 16_384, 24_963, 65_535, 65_536] {
        for opcode in (0x02..=0x05).chain(0x0c..=0x0f).chain([0x11]) {
            let mut code = Vec::new();
            if opcode >= 0x0c {
                integer(&mut code, 0x123);
            }
            op(&mut code, &[index], opcode);
            code.push(0);
            let script = module(code);
            let mut vm = Machine::new(0);
            let result = vm.run(&script, &lib, &mut 4);
            let limit = if opcode == 0x11 { 65_536 } else { 16_384 };
            if (0..limit).contains(&index) {
                assert_eq!(result?, Event::End);
                if opcode == 0x11 {
                    assert_eq!(vm.vars.extended_bytes[&(index as usize)], 0x23);
                    assert_eq!(vm.vars.byte(index as usize), 0);
                }
            } else {
                assert!(result.is_err(), "opcode {opcode:#x}, slot {index}");
                assert!(vm.vars.extended_bytes.is_empty());
            }
        }
    }
    Ok(())
}

#[test]
fn locals_still_stop_at_the_registered_argument_count() -> Result<()> {
    for opcode in [0x06, 0x10] {
        let mut code = Vec::new();
        let mut main = Vec::new();
        // A one-argument function cannot access local 1, even with space on the stack.
        register(&mut code, 7, |body| op(body, &[99, 1], opcode));
        code.push(0);
        op(&mut main, &[33, 42, 7], 0x17);
        main.push(0);
        let lib = Library::load(module(code))?;
        let mut vm = Machine::new(0);
        let script = module(main);
        let error = vm.run(&script, &lib, &mut 16).unwrap_err();
        assert!(format!("{error:#}").contains("outside call arguments"));
        assert_eq!(vm.frames[0].locals, [Value::Int(42)]);
    }
    Ok(())
}

#[test]
fn registered_call_reads_and_rewrites_only_its_own_arguments() {
    let mut lib = Vec::new();
    integer(&mut lib, 2);
    integer(&mut lib, 4);
    let registration = lib.len();
    lib.extend([0x16, 0, 0, 0, 0]);
    // Local zero is the last supplied argument. Subtraction checks the order.
    op(&mut lib, &[0], 0x06);
    op(&mut lib, &[1], 0x06);
    lib.push(0x35);
    op(&mut lib, &[1], 0x10);
    op(&mut lib, &[1], 0x06);
    op(&mut lib, &[7], 0x0f);
    lib.extend([0x01, 0, 0, 0, 0]);
    let end = lib.len() as u32;
    lib[registration + 1..registration + 5].copy_from_slice(&end.to_be_bytes());
    lib.push(0);
    let library = Library::load(module(lib)).unwrap();

    let mut code = Vec::new();
    op(&mut code, &[77, 3, 8, 4], 0x17);
    op(&mut code, &[7], 0x05);
    code.push(0x00);
    let mut vm = Machine::new(0);
    assert_eq!(
        vm.run(&module(code), &library, &mut 64).unwrap(),
        Event::End
    );
    assert_eq!(vm.arguments(), [Value::Int(77), Value::Int(5)]);
    assert!(vm.frames.is_empty());
}

#[test]
fn branches_suspend_on_each_authored_text_or_newline() {
    let library = empty_lib();
    for condition in [0, 1] {
        let mut code = Vec::new();
        integer(&mut code, condition);
        let branch = code.len();
        code.extend([0x14, 0, 0, 0, 0]);
        code.extend([0x0a, 0x21, 0, 0x1c, 0]);
        let jump = code.len();
        code.extend([0x15, 0, 0, 0, 0]);
        let otherwise = code.len() as u32;
        code.extend([0x0b, b'x', 0]);
        let end = code.len() as u32;
        code.push(0);
        code[branch + 1..branch + 5].copy_from_slice(&otherwise.to_be_bytes());
        code[jump + 1..jump + 5].copy_from_slice(&end.to_be_bytes());
        let scenario = module(code);
        let mut vm = Machine::new(0);
        let mut budget = 32;
        let event = vm.run(&scenario, &library, &mut budget).unwrap();
        if condition == 0 {
            assert_eq!(
                event,
                Event::Text {
                    compact: false,
                    bytes: b"x"
                }
            );
        } else {
            assert_eq!(
                event,
                Event::Text {
                    compact: true,
                    bytes: &[0x21]
                }
            );
            assert_eq!(
                vm.run(&scenario, &library, &mut budget).unwrap(),
                Event::Newline(0)
            );
        }
        assert_eq!(
            vm.run(&scenario, &library, &mut budget).unwrap(),
            Event::End
        );
    }
}

#[test]
fn decode_operators_stores_and_zero_extension() {
    let mut code = Vec::new();
    op(&mut code, &[-1, 3], 0x0c);
    op(&mut code, &[3], 2);
    op(&mut code, &[2], 0x36);
    op(&mut code, &[1], 0x3d);
    op(&mut code, &[7], 0x0e);
    op(&mut code, &[-2, 3], 0x0d);
    op(&mut code, &[3], 3);
    op(&mut code, &[7], 0x04);
    op(&mut code, &[12, 3], 0x11);
    code.push(0);
    let mut vm = Machine::new(0);
    assert_eq!(
        vm.run(&module(code), &empty_lib(), &mut 100).unwrap(),
        Event::End
    );
    assert_eq!(vm.arguments(), &[Value::Int(65534), Value::Int(511)]);
    assert_eq!(vm.vars.byte(3), 255);
    assert_eq!(vm.vars.extended_bytes[&3], 12);
    for (op, expected) in [
        (0x34, 8),
        (0x35, 4),
        (0x36, 12),
        (0x3a, 0),
        (0x3b, 0),
        (0x3c, 2),
        (0x3d, 6),
        (0x3e, 0),
        (0x41, 1),
        (0x42, 0),
        (0x43, 1),
    ] {
        assert_eq!(
            Value::binary(Value::Int(6), Value::Int(2), op).unwrap(),
            Value::Int(expected)
        );
    }
}

#[test]
fn signed_less_or_equal_consumes_two_operands_in_script_order() {
    for (left, right, expected) in [
        (i32::MIN, i32::MAX, 1),
        (i32::MAX, i32::MIN, 0),
        (-1, -1, 1),
        (2, 2, 1),
        (4, 3, 0),
    ] {
        let mut code = Vec::new();
        op(&mut code, &[left, right], 0x40);
        code.push(0);
        let mut vm = Machine::new(0);
        assert_eq!(vm.run(&module(code), &empty_lib(), &mut 10).unwrap(), Event::End);
        assert_eq!(vm.stack, [Value::Int(expected)]);
    }
}

#[test]
fn native_logical_operators_use_exactly_one() {
    for a in [-1, 0, 1, 2] {
        for b in [-1, 0, 1, 2] {
            for (operator, expected) in [(0x3a, a == 1 && b == 1), (0x3b, a == 1 || b == 1)] {
                let mut code = Vec::new();
                op(&mut code, &[a, b], operator);
                code.push(0);
                let mut vm = Machine::new(0);
                assert_eq!(vm.run(&module(code), &empty_lib(), &mut 10).unwrap(), Event::End);
                assert_eq!(vm.stack, [Value::Int(i32::from(expected))]);
            }
        }
    }
}

#[test]
fn waiting_does_not_advance_and_only_consumes_declared_arguments() {
    let mut code = Vec::new();
    op(&mut code, &[23, 7, 42, 29], 0x18);
    op(&mut code, &[18], 0x0e);
    code.push(0);
    let script = module(code);
    let mut vm = Machine::new(0);
    let library = empty_lib();
    for _ in 0..2 {
        assert_eq!(
            vm.run(&script, &library, &mut 10).unwrap(),
            Event::System(29)
        );
    }
    assert_eq!(vm.pc, 20);
    assert!(vm.complete(4, None).is_err());
    assert_eq!(
        vm.arguments(),
        [Value::Int(23), Value::Int(7), Value::Int(42)]
    );
    vm.complete(2, Some(Value::Int(11))).unwrap();
    assert!(vm.complete(0, None).is_err());
    assert_eq!(vm.run(&script, &library, &mut 10).unwrap(), Event::End);
    assert_eq!(vm.vars.values[0][&18], Value::Int(11));
    assert_eq!(vm.arguments(), [Value::Int(23)]);
}

#[test]
fn function_boundaries_and_loop_limit_fail_at_the_offending_pc() {
    let looping = module(vec![0x15, 0, 0, 0, 0, 0]);
    let mut vm = Machine::new(0);
    assert!(
        vm.run(&looping, &empty_lib(), &mut 20)
            .unwrap_err()
            .to_string()
            .contains("test:0x0: execution budget")
    );
    for (code, msg) in [
        (vec![0x02, 0], "stack underflow"),
        (
            vec![0x32, 255, 255, 255, 255, 0x02, 0],
            "negative variable slot",
        ),
        (vec![0x01, 0, 0, 0, 0, 0], "return outside"),
    ] {
        assert!(
            format!(
                "{:#}",
                Machine::new(0)
                    .run(&module(code), &empty_lib(), &mut 20)
                    .unwrap_err()
            )
            .contains(msg)
        );
    }
    let mut lib = Vec::new();
    integer(&mut lib, 0);
    integer(&mut lib, 7);
    lib.push(0x16);
    lib.extend(26i32.to_be_bytes());
    op(&mut lib, &[7], 0x17);
    lib.extend([1, 0, 0, 0, 0, 0]);
    let mut main = vec![];
    op(&mut main, &[7], 0x17);
    main.push(0);
    let l = Library::load(module(lib)).unwrap();
    assert!(
        format!(
            "{:#}",
            Machine::new(0)
                .run(&module(main), &l, &mut 1000)
                .unwrap_err()
        )
        .contains("depth limit")
    );
}

#[test]
#[ignore = "requires the installed private Kimaten story and library"]
fn native_library_and_story_suspend_and_return_on_the_original_branches() {
    let dir = std::path::PathBuf::from(std::env::var_os("KIMATEN_SCENE_SCRIPTS").unwrap());
    let load = |name: &str| Module::parse(name, std::fs::read(dir.join(name)).unwrap()).unwrap();
    let lib = Library::load(load("LIBLARY.LIB")).unwrap();
    assert_eq!(lib.functions.len(), 52);
    for (side, suffix) in [(0, b"_h0007"), (1, b"_h0813")] {
        let mut plain = Vec::new();
        integer(&mut plain, side);
        plain.extend(b"\x33model\0");
        op(&mut plain, &[7], 0x17);
        plain.push(0);
        let mut vm = Machine::new(0);
        assert_eq!(vm.run(&module(plain), &lib, &mut 120).unwrap(), Event::End);
        assert_eq!(
            vm.vars.values[0][&8],
            Value::Bytes([b"model".as_slice(), suffix].concat())
        );
        assert!(vm.frames.is_empty());
    }
    let main = load("01.MES");
    let mut vm = Machine::new(main.label(144).unwrap());
    assert_eq!(vm.run(&main, &lib, &mut 150).unwrap(), Event::System(29));
    assert_eq!((vm.pc, vm.label), (0xa3c8, Some(144)));
    assert_eq!(vm.arguments(), [Value::Int(1), Value::Int(42)]);
    assert_eq!(
        (0..4).map(|i| vm.vars.byte(i)).collect::<Vec<_>>(),
        [1, 0, 0, 0]
    );
    vm.complete(2, Some(Value::Int(1))).unwrap();
    assert_eq!(vm.run(&main, &lib, &mut 150).unwrap(), Event::System(25));
    assert_eq!(vm.frames.last().unwrap().id, 13);
    assert_eq!(vm.vars.values[0][&18], Value::Int(1));
    assert_eq!(
        vm.arguments(),
        [
            Value::Int(0),
            Value::Bytes(b"/Config/SceneSkip".to_vec()),
            Value::Int(0)
        ]
    );
}
