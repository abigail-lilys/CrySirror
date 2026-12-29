// SPDX-License-Identifier: MPL-2.0
use crate::{
    image::Image,
    value::Value,
    vm::{Effect, Vm},
};
use anyhow::Result;

fn word(b: &mut Vec<u8>, n: u32) {
    b.extend(n.to_le_bytes());
}
fn wide(b: &mut Vec<u8>, s: &str) {
    word(b, s.encode_utf16().count() as u32);
    b.extend(s.encode_utf16().flat_map(u16::to_le_bytes));
}
fn rec(b: &mut Vec<u8>, tag: &[u8; 8], data: &[u8]) {
    b.extend(tag);
    b.extend((data.len() as u64).to_le_bytes());
    b.extend(data);
}
fn csx(code: &[u8]) -> Vec<u8> {
    let mut b = b"Entis\x1a\0\0\xff\xff\xff\xff\0\0\0\0Cotopha Image file".to_vec();
    b.resize(64, 0);
    let mut header = vec![];
    for n in [1, 64, 0, 0, 4096, 4096, 0, u32::MAX, u32::MAX] {
        word(&mut header, n)
    }
    rec(&mut b, b"header  ", &header);
    rec(&mut b, b"image   ", code);
    b
}
pub(crate) fn vm(bytes: &[u8]) -> Result<Vm> {
    Vm::new(Image::parse(&csx(bytes))?)
}
fn call(b: &mut Vec<u8>, mode: u8, n: u32, name: &str) {
    b.extend([8, mode]);
    word(b, n);
    wide(b, name);
}
fn until_effect(vm: &mut Vm) -> Result<Effect> {
    for _ in 0..100 {
        let e = vm.step(23)?;
        if e != Effect::Next {
            return Ok(e);
        }
    }
    anyhow::bail!("test program did not yield")
}

#[test]
fn local_countdown_and_signed_conditional_branch() -> Result<()> {
    let mut b = vec![4];
    wide(&mut b, "main");
    word(&mut b, 0);
    b.extend([0, 1, 4]);
    wide(&mut b, "n");
    b.extend([2, 1, 6]);
    wide(&mut b, "n");
    b.extend([2, 0, 11, 3, 3, 255, 1]);
    let start = b.len();
    b.extend([2, 1, 4, 0, 0, 0, 0, 2, 0, 11, 1, 3, 1, 7, 1]);
    let delta = start as i32 - b.len() as i32 - 4;
    word(&mut b, delta as u32);
    b.extend([2, 1, 4, 0, 0, 0, 0, 9, 0]);
    let mut v = vm(&b)?;
    assert_eq!(until_effect(&mut v)?, Effect::Halt);
    assert_eq!(v.task.result, Some(Value::Int(0)));
    Ok(())
}

#[test]
fn constants_window_result_and_wait() -> Result<()> {
    let mut b = vec![2, 0, 11, 2, 2, 0, 6];
    wide(&mut b, "Choices");
    b.extend([2, 0, 6]);
    word(&mut b, 0x80000000);
    word(&mut b, 0);
    b.extend([2, 0, 0]);
    wide(&mut b, "Window");
    call(&mut b, 2, 4, "MessageBox");
    call(&mut b, 3, 1, "Sleep");
    b.push(1);
    call(&mut b, 3, 0, "GetCurrentTime");
    b.extend([9, 0]);
    let mut file = csx(&b);
    let mut table = vec![];
    word(&mut table, 1);
    wide(&mut table, "選択？");
    word(&mut table, 0);
    rec(&mut file, b"conststr", &table);
    let mut v = Vm::new(Image::parse(&file)?)?;
    assert_eq!(
        until_effect(&mut v)?,
        Effect::Message {
            message: "選択？".into(),
            caption: "Choices".into(),
            style: 2
        }
    );
    v.push(Value::Int(3))?;
    assert_eq!(until_effect(&mut v)?, Effect::Sleep(3));
    assert_eq!(until_effect(&mut v)?, Effect::Halt);
    assert_eq!(v.task.result, Some(Value::Int(23)));
    Ok(())
}

#[test]
fn named_call_uses_top_argument_first() -> Result<()> {
    let mut b = vec![2, 0, 11, 3, 2, 0, 11, 9];
    call(&mut b, 3, 2, "sub");
    b.extend([9, 0]);
    let mut functions = vec![0; 8];
    word(&mut functions, 1);
    word(&mut functions, b.len() as u32);
    wide(&mut functions, "sub");
    b.push(4);
    wide(&mut b, "sub");
    word(&mut b, 2);
    for s in ["a", "b"] {
        b.push(4);
        wide(&mut b, s)
    }
    for i in 0..2 {
        b.extend([2, 1, 4]);
        word(&mut b, i)
    }
    b.extend([12, 1, 9, 0]);
    let mut file = csx(&b);
    rec(&mut file, b"function", &functions);
    let mut v = Vm::new(Image::parse(&file)?)?;
    assert_eq!(until_effect(&mut v)?, Effect::Halt);
    assert_eq!(v.task.result, Some(Value::Int(6)));
    Ok(())
}

#[test]
fn comparison_and_extended_call_order() -> Result<()> {
    let mut b = vec![2, 0, 11, 42, 17];
    word(&mut b, 1);
    b.extend([0, 6]);
    wide(&mut b, "Trace");
    b.extend([1, 2, 0, 11, 255, 2, 0, 12, 255, 14, 2, 9, 0]);
    let mut v = vm(&b)?;
    assert_eq!(until_effect(&mut v)?, Effect::Trace("42".into()));
    assert_eq!(until_effect(&mut v)?, Effect::Halt);
    assert_eq!(v.task.result, Some(Value::Int(-1)));
    Ok(())
}

#[test]
fn rejects_bad_records_and_reports_instruction_pc() -> Result<()> {
    let mut bytes = csx(&[9, 1]);
    for end in 0..bytes.len() {
        assert!(Image::parse(&bytes[..end]).is_err())
    }
    rec(&mut bytes, b"image   ", &[9, 1]);
    assert!(Image::parse(&bytes).is_err());
    for code in [
        &[0x80][..],
        &[2, 0, 6, 0, 0, 4, 0],
        &[1],
        &[6, 0, 0, 0, 128],
        &[2, 0, 6, 0, 0, 0, 128, 255, 0, 0, 0],
    ] {
        let err = vm(code)?.step(0).unwrap_err();
        assert!(err.to_string().contains("PC 0x0"))
    }
    Ok(())
}

#[test]
fn legacy_headerless_init_and_main_share_globals() -> Result<()> {
    // Initialize assigns a global, main reads it back through a numeric selector.
    let mut code = vec![2, 3, 6];
    wide(&mut code, "counter");
    code.extend([2, 0, 11, 7, 3, 0, 1, 9, 1]);
    let start = code.len() as u32;
    code.extend([2, 3, 4, 0, 0, 0, 0, 9, 0]);
    let mut file = csx(&[])[..64].to_vec();
    rec(&mut file, b"image   ", &code);
    let mut table = vec![];
    word(&mut table, 1);
    wide(&mut table, "counter");
    word(&mut table, 4);
    word(&mut table, 2);
    rec(&mut file, b"global  ", &table);
    let mut functions = vec![0; 8];
    word(&mut functions, 2);
    word(&mut functions, 0);
    wide(&mut functions, "@Initialize");
    word(&mut functions, start);
    wide(&mut functions, "main");
    rec(&mut file, b"function", &functions);
    let mut vm = Vm::new(Image::parse(&file)?)?;
    assert_eq!(until_effect(&mut vm)?, Effect::Halt);
    assert_eq!(vm.task.result, Some(Value::Int(9)));
    Ok(())
}

#[test]
fn tagged_data_and_array_references() -> Result<()> {
    let mut code = vec![2, 4, 4, 0, 0, 0, 0, 10, 6];
    wide(&mut code, "items");
    code.extend([2, 0, 11, 1, 11, 9, 0]);
    let mut file = csx(&code);
    let mut data = vec![];
    word(&mut data, 1);
    wide(&mut data, "table");
    word(&mut data, 1);
    wide(&mut data, "items");
    word(&mut data, 2);
    word(&mut data, 2);
    for value in ["first", "second"] {
        word(&mut data, 6);
        wide(&mut data, value);
    }
    rec(&mut file, b"data    ", &data);
    let mut vm = Vm::new(Image::parse(&file)?)?;
    assert_eq!(until_effect(&mut vm)?, Effect::Halt);
    assert_eq!(vm.task.result, Some(Value::Str("second".into())));
    Ok(())
}

#[test]
fn string_members_count_utf16_code_units() -> Result<()> {
    let mut code = vec![2, 0, 6];
    wide(&mut code, "a𠮷b");
    call(&mut code, 2, 1, "GetLength");
    code.extend([9, 0]);
    let mut vm = vm(&code)?;
    assert_eq!(until_effect(&mut vm)?, Effect::Halt);
    assert_eq!(vm.task.result, Some(Value::Int(4)));
    Ok(())
}

#[test]
fn message_sprite_reveals_text_flushes_and_releases_layer() -> Result<()> {
    use crate::message::{Change, Messages};
    use Value::{Int, Str};
    let mut messages = Messages::default();
    let Value::Message(handle) = messages.create()? else {
        unreachable!()
    };
    let id = *handle;
    messages.call(id, "CreateMessage", &[Int(320), Int(100)], 0)?;
    messages.call(id, "MovePosition", &[Int(25), Int(80)], 0)?;
    messages.call(id, "SetDefaultMsgSpeed", &[Int(100), Int(0)], 0)?;
    let chars = messages.call(id, "OutputMessage", &[Str("abc".into())], 10)?;
    assert_eq!(chars, Int(3));
    assert_eq!(messages.call(id, "IsMessagePending", &[], 109)?, Int(-1));
    let mut frames = Vec::new();
    for t in [10, 109, 110] {
        assert!(messages.update(t, |c| {
            let Change::Show(layer, rect, s) = c else {
                panic!()
            };
            assert_eq!(layer, id);
            assert_eq!(rect, [25, 80, 320, 100]);
            frames.push(s.to_owned());
        }));
    }
    assert_eq!(frames, ["a", "ab"]);
    messages.call(id, "FlushMessage", &[], 120)?;
    assert_eq!(messages.call(id, "IsMessagePending", &[], 120)?, Int(0));
    assert!(!messages.update(120, |c| assert!(matches!(c, Change::Show(_, _, "abc")))));
    drop(handle);
    let mut removed = None;
    messages.update(121, |c| {
        if let Change::Remove(i) = c {
            removed = Some(i)
        }
    });
    assert_eq!(removed, Some(id));
    Ok(())
}

#[test]
fn sprite_owner_priority_and_parent_lifetime() -> Result<()> {
    use crate::sprite::{Paint, Scene};
    use Value::{Int, Str};
    let mut scene = Scene::default();
    let window = scene.create("Window")?;
    let a = scene.create("Sprite")?;
    let b = scene.create("Sprite")?;
    let label = scene.create("MessageSprite")?;
    let (root, first, second, text) = (
        **window.handle()?,
        **a.handle()?,
        **b.handle()?,
        **label.handle()?,
    );
    scene.call(root, "CreateDisplay", &[], 0)?;
    scene.call(first, "CreateSprite", &[Int(1), Int(60), Int(30)], 0)?;
    scene.call(first, "SetBackColor", &[Int(0x123456), Int(-1)], 0)?;
    scene.call(first, "SetSpriteID", &[Str("item".into())], 0)?;
    scene.call(text, "CreateMessage", &[Int(40), Int(15)], 0)?;
    scene.call(text, "OutputMessage", &[Str("abc".into())], 0)?;
    scene.call(root, "AddSprite", &[Int(5), a.clone()], 0)?;
    scene.call(root, "AddSprite", &[Int(1), b.clone()], 0)?;
    scene.call(first, "AddSprite", &[Int(0), label.clone()], 0)?;
    assert!(
        scene
            .call(text, "AddSprite", &[Int(0), a.clone()], 0)
            .is_err()
    );
    let (layers, _) = scene.layers(0);
    assert_eq!(
        layers.iter().map(|l| l.id).collect::<Vec<_>>(),
        [root, first, text, second]
    );
    assert_eq!(layers[1].paint, Paint::Solid([0x12, 0x34, 0x56, 255]));
    assert_eq!(layers[2].parent, Some(first));
    assert_eq!(
        layers[2].paint,
        Paint::Text("abc".into(), Default::default())
    );
    scene.call(root, "ChangePriority", &[Int(-2), Str("item".into())], 0)?;
    scene.call(first, "SetTransparency", &[Int(128)], 0)?;
    let (layers, _) = scene.layers(0);
    assert_eq!(layers[2].id, first);
    assert_eq!(layers[2].opacity, 128);
    scene.call(second, "AddSprite", &[Int(2), label.clone()], 0)?;
    scene.call(root, "DetachSprite", &[a.clone()], 0)?;
    assert_eq!(scene.layers(0).0.len(), 3);
    drop(b);
    assert_eq!(scene.layers(0).0.len(), 1);
    scene.call(root, "CloseDisplay", &[], 0)?;
    assert!(scene.layers(0).0.is_empty());
    Ok(())
}

#[test]
fn sprite_position_member_is_read_from_script() -> Result<()> {
    let mut b = vec![4];
    wide(&mut b, "main");
    word(&mut b, 0);
    b.extend([0, 1, 0]);
    wide(&mut b, "Sprite");
    wide(&mut b, "s");
    b.extend([2, 0, 11, 30, 2, 0, 11, 10, 2, 1, 4]);
    word(&mut b, 0);
    call(&mut b, 2, 3, "MovePosition");
    b.extend([1, 2, 1, 4]);
    word(&mut b, 0);
    call(&mut b, 2, 1, "GetPosition");
    b.extend([10, 6]);
    wide(&mut b, "y");
    b.extend([9, 0]);
    let mut machine = vm(&b)?;
    assert_eq!(until_effect(&mut machine)?, Effect::Halt);
    assert_eq!(machine.task.result, Some(Value::Int(30)));
    Ok(())
}

#[test]
fn image_request_keeps_owner_until_the_decoder_completes() -> Result<()> {
    use crate::sprite::{Paint, Scene};
    let mut scene = Scene::default();
    let root = scene.create("Window")?;
    let window = **root.handle()?;
    scene.call(window, "CreateDisplay", &[], 0)?;
    let picture = scene.create("Sprite")?;
    let id = **picture.handle()?;
    scene.call(window, "AddSprite", &[Value::Int(1), picture.clone()], 0)?;
    let (_, Effect::LoadImage(owner, asset)) =
        scene.call(id, "LoadImage", &[Value::Str("face.eri".into())], 0)?
    else {
        panic!()
    };
    drop(picture);
    scene.layers(0);
    scene.loaded(*owner, asset.clone(), [80, 60])?;
    let (layers, _) = scene.layers(0);
    assert_eq!(layers[1].paint, Paint::Image(asset));
    assert_eq!(layers[1].rect, [0, 0, 80, 60]);
    drop(owner);
    assert_eq!(scene.layers(0).0.len(), 1);
    Ok(())
}

#[test]
fn typed_global_keeps_mask_on_store_and_compound_assignment() -> Result<()> {
    for (ty, op, operand, expected) in [
        (10, 255, -2, -1),
        (10, 255, 1, 0),
        (11, 255, -129, -1),
        (12, 0, 1, 0),
        (13, 255, 0x8001, 1),
        (14, 255, -1, 65535),
        (15, 255, -2, -2),
        (16, 255, -1, 4294967295i64),
    ] {
        let mut code = vec![2, 3, 4];
        word(&mut code, 0);
        code.extend([2, 0, 4]);
        word(&mut code, operand as u32);
        code.extend([3, op, 9, 0]);
        let mut bytes = csx(&code);
        let mut globals = vec![];
        word(&mut globals, 1);
        wide(&mut globals, "flag");
        word(&mut globals, ty);
        globals.extend(255i64.to_le_bytes());
        rec(&mut bytes, b"global  ", &globals);
        let mut machine = Vm::new(Image::parse(&bytes)?)?;
        assert_eq!(until_effect(&mut machine)?, Effect::Halt);
        assert_eq!(machine.task.result, Some(Value::Int(expected)), "type {ty}");
        assert!(matches!(machine.variables.slots[0], Value::Masked(_, _)));
    }
    Ok(())
}
#[test]
fn typed_locals_keep_width_and_signed_immediates_keep_their_value() -> Result<()> {
    let mut code = vec![4];
    wide(&mut code, "main");
    word(&mut code, 0);
    code.extend([0, 1, 12]);
    wide(&mut code, "byte");
    code.extend([2, 1, 4]);
    word(&mut code, 0);
    code.extend([2, 0, 10, 255, 3, 255, 9, 0]);
    let mut machine = vm(&code)?;
    assert_eq!(until_effect(&mut machine)?, Effect::Halt);
    assert_eq!(machine.task.result, Some(Value::Int(255)));
    Ok(())
}

#[test]
fn forward_classes_allocate_distinct_typed_arrays() -> Result<()> {
    let mut classes = Vec::new();
    word(&mut classes, 1);
    wide(&mut classes, "Box");
    word(&mut classes, 0);
    wide(&mut classes, "Box");
    wide(&mut classes, "Box");
    for n in [0, 0, 1] {
        word(&mut classes, n);
    }
    wide(&mut classes, "items");
    for n in [0, 17, 4, 42, 0, 1, 3, 0, 0, 0] {
        word(&mut classes, n);
    }
    let mut file = csx(&[2, 0, 9, 0, 0, 0, 0, 9, 0]);
    rec(&mut file, b"classinf", &classes);
    let mut v = Vm::new(Image::parse(&file)?)?;
    assert_eq!(until_effect(&mut v)?, Effect::Halt);
    let Some(Value::Table(a)) = v.task.result else {
        panic!()
    };
    let Value::Table(b) = v.variables.create(&"Box".into(), 0)? else {
        panic!()
    };
    for id in [a, b] {
        let slot = v.variables.lookup(id, Value::Str("items".into()))?;
        let Value::Table(table) = v.variables.slots[slot] else {
            panic!()
        };
        let i = v.variables.lookup(table, Value::Int(2))?;
        assert_eq!(v.variables.slots[i], Value::Int(42));
        v.variables.slots[i] = Value::Int(7);
        assert!(v.variables.lookup(table, Value::Int(3)).is_err());
    }
    Ok(())
}

#[test]
fn initializer_writes_are_guest_relative() -> Result<()> {
    let mut segments = crate::sakura::Segments {
        globals: vec![0; 6],
        ..Default::default()
    };
    let mut code = vec![0x9b, 0];
    code.extend((4u64 << 56).to_le_bytes());
    code.extend([0x9b, 1]);
    code.extend(0x12345678u64.to_le_bytes());
    code.extend([0xdc, 1, 0xdd, 2, 0x85, 1, 2, 2, 0, 0, 0, 0xd8]);
    segments.initialize(&code, &[0], 1)?;
    assert_eq!(segments.globals, [0, 0, 0x78, 0x56, 0x34, 0x12]);
    assert!(segments.initialize(&code, &[0], 0).is_err());
    code[27] = 3;
    assert!(segments.initialize(&code, &[0], 1).is_err());
    code[27] = 2;
    code[9] = 5;
    assert!(segments.initialize(&code, &[0], 1).is_err());
    Ok(())
}

#[test]
fn scoped_exception_hands_arguments_to_handler() -> Result<()> {
    let mut b = vec![4];
    wide(&mut b, "@TRY");
    word(&mut b, u32::MAX);
    b.push(0);
    let offset = b.len();
    word(&mut b, 0);
    b.extend([2, 0, 11, 55]);
    call(&mut b, 3, 1, "throw");
    b.extend([9, 3]);
    let delta = (b.len() - offset - 4) as u32;
    b[offset..offset + 4].copy_from_slice(&delta.to_le_bytes());
    b.push(4);
    wide(&mut b, "catch");
    word(&mut b, 1);
    b.push(4);
    wide(&mut b, "code");
    b.extend([2, 1, 4, 0, 0, 0, 0, 9, 0]);
    let mut v = vm(&b)?;
    assert_eq!(until_effect(&mut v)?, Effect::Halt);
    assert_eq!(v.task.result, Some(Value::Int(55)));
    Ok(())
}

#[test]
fn imported_calls_use_the_image_name_table() -> Result<()> {
    let mut names = vec![];
    word(&mut names, 2);
    wide(&mut names, "GetCurrentTime");
    wide(&mut names, "Sleep");
    word(&mut names, 0);
    let mut imports = vec![];
    rec(&mut imports, b"nativfnc", &names);
    let mut file = csx(&[
        2, 0, 11, 17, 29, 1, 0, 0, 0, 1, 0, 0, 0, 1, 29, 0, 0, 0, 0, 0, 0, 0, 0, 9, 0,
    ]);
    rec(&mut file, b"impnativ", &imports);
    let mut v = Vm::new(Image::parse(&file)?)?;
    assert_eq!(until_effect(&mut v)?, Effect::Sleep(17));
    assert_eq!(until_effect(&mut v)?, Effect::Halt);
    assert_eq!(v.task.result, Some(Value::Int(23)));
    Ok(())
}

#[test]
fn window_commands_have_stable_priority_overwrite_and_selective_flush() -> Result<()> {
    let mut scene = crate::sprite::Scene::default();
    let window = scene.create("Window")?;
    let id = **window.handle()?;
    for (name, priority, replace) in [
        ("a", 2, 0),
        ("b", 2, 0),
        ("c", 3, 0),
        ("a", 4, 1),
        ("d", 3, 0),
    ] {
        scene.call(
            id,
            "QueueCommand",
            &[
                Value::Str(name.into()),
                Value::Int(0),
                Value::Int(0),
                Value::Int(priority),
                Value::Int(replace),
            ],
            0,
        )?;
    }
    scene.call(id, "FlushCommandQueue", &[Value::Int(-1), Value::Int(2)], 0)?;
    assert_eq!(scene.command(id, false)?.unwrap().id.as_ref(), "a");
    for name in ["a", "c", "d"] {
        assert_eq!(scene.command(id, true)?.unwrap().id.as_ref(), name);
    }
    assert!(scene.command(id, true)?.is_none());
    Ok(())
}

#[test]
fn keyboard_fifo_maps_host_presses_and_discards_oldest() -> Result<()> {
    use crate::filter::{Event, Filter};
    let mut f = Filter::default();
    f.load(br#"<filter><key_assign><input device="keyboard" key="code:13"/><output device="command" command="accept"/></key_assign></filter>"#)?;
    f.active = true;
    f.flush(2)?;
    for key in [37, 39, 13] {
        f.press(&Event::press(0, key));
    }
    assert_eq!(f.pop(), Some(Event::press(0, 39)));
    assert_eq!(f.pop().unwrap().command.as_ref(), "accept");
    f.set(Event::press(0, 13), None)?;
    f.press(&Event::press(0, 13));
    assert_eq!(f.pop(), Some(Event::press(0, 13)));
    assert!(f.load(b"<filter><key_assign/></filter>").is_err());
    Ok(())
}

#[test]
fn packed_index_resolves_native_resource_by_image_order() -> Result<()> {
    let mut classes = vec![];
    word(&mut classes, 1);
    wide(&mut classes, "Resource");
    word(&mut classes, 1 << 31);
    wide(&mut classes, "Resource");
    wide(&mut classes, "Resource");
    for n in [0, 0, 0, 2] {
        word(&mut classes, n);
    }
    for name in ["SetTotalVolume", "GetTotalVolume"] {
        word(&mut classes, 0);
        wide(&mut classes, name);
        wide(&mut classes, "");
        for n in [0, u32::MAX, 0] {
            word(&mut classes, n);
        }
        wide(&mut classes, "Resource");
        classes.extend([0; 40]);
    }
    word(&mut classes, 0);
    let mut b = Vec::new();
    for i in [0, 1] {
        b.extend([2, 0, 9, 0, 0, 0, 0, 2, 0, 11, 1]);
        if i == 0 {
            b.extend([2, 0, 5]);
            b.extend(0.25f64.to_le_bytes());
        }
        b.push(20);
        for n in [3 - i, 0, i] {
            word(&mut b, n);
        }
        if i == 0 {
            b.push(1);
        }
    }
    b.extend([9, 0]);
    let mut bytes = csx(&b);
    rec(&mut bytes, b"classinf", &classes);
    let mut v = Vm::new(Image::parse(&bytes)?)?;
    assert_eq!(until_effect(&mut v)?, Effect::Halt);
    assert_eq!(v.task.result, Some(Value::Real(0.25)));
    Ok(())
}

#[test]
fn form_page_connects_named_buttons_to_window_commands() -> Result<()> {
    let skin=crate::form::parse(br#"<skin><resource><image id="sheet" src="buttons.png"/></resource>
    <declare_style><style id="button"><normal image="sheet:RECT(0,0,60,24)"/><focus image="sheet:RECT(0,24,60,24)"/></style></declare_style>
    <page id="test" x="70" y="36" width="640" height="480"><button id="next" x="100" y="40" width="60" height="24" style="button"/><button id="back" x="220" y="40" width="60" height="24" style="button"/></page></skin>"#,"ui")?;
    let mut scene = crate::sprite::Scene::default();
    let window = scene.create("Window")?;
    let sprite = scene.create("Sprite")?;
    let win = **window.handle()?;
    let root = **sprite.handle()?;
    scene.call(win, "CreateDisplay", &[], 0)?;
    scene.call(win, "EnableCommandQueue", &[], 0)?;
    scene.call(win, "AddSprite", &[Value::Int(1), sprite.clone()], 0)?;
    scene.form(root, skin.pages["test"].as_ref().unwrap())?;
    scene.interact(1, true, [0, 0], false)?;
    assert_eq!(scene.command(win, true)?.unwrap().id.as_ref(), "back");
    let (layers, _) = scene.layers(0);
    assert_eq!(layers.len(), 4);
    let crate::sprite::Paint::Form(f) = &layers[2].paint else {
        panic!()
    };
    assert_eq!(f.rect, Some([0, 24, 60, 24]));
    // Map (200, 88) in the 640 x 480 window to the 800 x 600 host canvas.
    scene.interact(0, false, [250, 110], true)?;
    assert_eq!(scene.command(win, true)?.unwrap().id.as_ref(), "next");
    scene.call(root, "SetTransparency", &[Value::Int(256)], 0)?;
    scene.call(root, "SetBlendingEnvelope", &[Value::Int(0)], 0)?;
    scene.call(root, "BeginActivation", &[Value::Int(200)], 0)?;
    assert_eq!(scene.layers(100).0[1].opacity, 128);
    assert_eq!(scene.layers(200).0[1].opacity, 255);
    Ok(())
}

#[test]
fn integer_format_cast_and_null_comparison() -> Result<()> {
    for (n, base, width, expected) in [
        (13, 10, 4, "0013"),
        (-42, -16, 4, "-02A"),
        (2049, 16, 2, "01"),
        (-1, 16, 0, "FFFFFFFFFFFFFFFF"),
    ] {
        assert_eq!(
            Value::integer_call(n, "Format", &[Value::Int(base), Value::Int(width)])?,
            Value::Str(expected.into())
        );
    }
    let mut b = vec![2, 0, 1, 16, 4];
    b.extend([0; 12]);
    b.extend([2, 0, 1, 14, 7, 9, 0]);
    let mut v = vm(&b)?;
    assert_eq!(until_effect(&mut v)?, Effect::Halt);
    assert_eq!(v.task.result, Some(Value::Int(-1)));
    b[5] = 1;
    assert!(until_effect(&mut vm(&b)?).is_err());
    Ok(())
}

#[test]
fn mapped_pad_counts_survive_release_and_do_not_require_a_fifo() -> Result<()> {
    use crate::filter::{Event, Filter};
    let mut filter = Filter::default();
    filter.active = true;
    let key = Event::press(0, 13);
    filter.set(key.clone(), Some(Event::press(2, 4)))?;
    filter.press(&key);
    assert_eq!(filter.joy(0, 4, true), -1);
    filter.release(0, 13);
    assert_eq!(filter.joy(0, 4, true), 0);
    filter.press(&key);
    assert_eq!(filter.joy(0, 4, false), 2);
    filter.reset_joy(0, -1, false);
    assert_eq!(filter.joy(0, 4, false), 0);
    assert_eq!(filter.joy(0, 4, true), -1);
    Ok(())
}

#[test]
fn worker_yields_and_joins_without_blocking_the_primary_clock() -> Result<()> {
    let mut classes = vec![];
    word(&mut classes, 2);
    for name in ["Thread", "ThreadEvent"] {
        wide(&mut classes, name);
    }
    for name in ["Thread", "ThreadEvent"] {
        word(&mut classes, 1 << 31);
        wide(&mut classes, name);
        wide(&mut classes, name);
        classes.extend([0; 20]);
    }
    let local = |b: &mut Vec<u8>, i| b.extend([2, 1, 4, i, 0, 0, 0]);
    let mut b = vec![4];
    wide(&mut b, "main");
    word(&mut b, 0);
    for i in 0..=1 {
        b.extend([0, 1, 9, i, 0, 0, 0]);
        wide(&mut b, if i == 0 { "thread" } else { "event" });
    }
    local(&mut b, 1);
    call(&mut b, 2, 1, "Create");
    b.push(1);
    local(&mut b, 1);
    b.extend([2, 0, 6]);
    wide(&mut b, "worker");
    local(&mut b, 0);
    call(&mut b, 2, 3, "BeginThread");
    b.push(1);
    local(&mut b, 1);
    call(&mut b, 2, 1, "Wait");
    b.push(1);
    local(&mut b, 0);
    call(&mut b, 2, 1, "GetThreadResult");
    b.extend([9, 0]);
    let mut table = vec![0; 8];
    word(&mut table, 1);
    word(&mut table, b.len() as u32);
    wide(&mut table, "worker");
    b.push(4);
    wide(&mut b, "worker");
    word(&mut b, 1);
    b.push(1);
    wide(&mut b, "event");
    b.extend([2, 0, 11, 7]);
    call(&mut b, 3, 1, "Sleep");
    b.push(1);
    for method in ["Set", "Reset"] {
        local(&mut b, 0);
        call(&mut b, 2, 1, method);
        b.push(1);
    }
    b.extend([2, 0, 11, 55, 9, 0]);
    let mut file = csx(&b);
    rec(&mut file, b"classinf", &classes);
    rec(&mut file, b"function", &table);
    let mut v = Vm::new(Image::parse(&file)?)?;
    assert_eq!(until_effect(&mut v)?, Effect::Sleep(7));
    assert_eq!(v.step(29)?, Effect::Sleep(1));
    for _ in 0..50 {
        if v.step(30)? == Effect::Halt {
            break;
        }
    }
    assert!(v.task.halted);
    assert_eq!(v.task.result, Some(Value::Int(55)));
    Ok(())
}

#[test]
fn scroll_range_pointer_and_curve_publish_shared_layers() -> Result<()> {
    let skin=crate::form::parse(br#"<skin><resource><image id="sheet" src="ui.png"/></resource>
        <declare_style><style id="bar"><arrange type="horz"/><normal column="sheet:RECT(0,0,110,10)" bar="sheet:RECT(0,10,10,10)"/></style></declare_style>
        <page id="a" width="640" height="480"><scroll_bar style="bar" id="speed" width="110"/></page>
        <page id="b" width="640" height="480"><other id="missing"/></page></skin>"#,"root")?;
    assert!(skin.pages["b"].is_err());
    let mut scene = crate::sprite::Scene::default();
    let w = scene.create("Window")?;
    let s = scene.create("Sprite")?;
    let win = **w.handle()?;
    let root = **s.handle()?;
    scene.call(win, "CreateDisplay", &[], 0)?;
    scene.call(win, "EnableCommandQueue", &[], 0)?;
    scene.call(win, "AddSprite", &[Value::Int(0), s.clone()], 0)?;
    scene.form(root, skin.pages["a"].as_ref().unwrap())?;
    let key = Value::Str("speed".into());
    scene.call(
        root,
        "SetHorzScrollRange",
        &[Value::Int(100), key.clone()],
        0,
    )?;
    scene.interact(0, false, [69, 6], true)?;
    assert_eq!(
        scene.call(root, "GetHorzScrollPos", &[key], 0)?.0,
        Value::Int(50)
    );
    assert_eq!(scene.command(win, true)?.unwrap().parameter, 50);
    assert_eq!(scene.layers(0).0.last().unwrap().rect, [50, 0, 10, 10]);
    for (command, wheel) in [
        (r#"<input key="false" wheel="false"/>"#, false),
        (r#"<input wheel="true"/>"#, true),
    ] {
        scene.call(
            root,
            "SendCommand",
            &[Value::Str("speed".into()), Value::Str(command.into())],
            0,
        )?;
        scene.interact(0, true, [69, 6], false)?;
        assert!(scene.command(win, true)?.is_none());
        scene.interact_wheel(0, false, [69, 6], false, 1)?;
        assert_eq!(
            scene.command(win, true)?.map(|c| c.parameter),
            wheel.then_some(51)
        );
    }
    scene.scale_curve(
        root,
        Some(vec![crysirror_scene::animation::CubicBezierPath {
            control: [[0., 0., 0.], [0., 1., 0.], [1., 1., 0.], [1., 1., 0.]],
        }]),
    )?;
    scene.call(root, "BeginActivation", &[Value::Int(200)], 0)?;
    assert_eq!(scene.layers(100).0[1].scale, [0.5, 0.875]);
    scene.call(root, "FlushActivation", &[], 100)?;
    assert_eq!(scene.layers(100).0[1].scale, [1., 1.]);
    Ok(())
}

#[test]
fn mouse_cast_uses_declared_virtual_offset_and_restores_the_caller() -> Result<()> {
    let mut code = vec![4];
    wide(&mut code, "main");
    word(&mut code, 0);
    for (class, name) in [("Window", "window"), ("SpriteMouseInterface", "hook")] {
        code.extend([0, 1, 0]);
        wide(&mut code, class);
        wide(&mut code, name);
    }
    let local = |code: &mut Vec<u8>, index: u8| code.extend([2, 1, 4, index, 0, 0, 0]);
    local(&mut code, 0);
    call(&mut code, 2, 1, "CreateDisplay");
    code.push(1);
    local(&mut code, 1);
    code.extend([16, 4]);
    for n in [0, 0, 2] {
        word(&mut code, n);
    }
    local(&mut code, 0);
    call(&mut code, 2, 2, "SetMouseInterface");
    code.push(1);
    code.extend([2, 0, 11, 1]);
    call(&mut code, 3, 1, "Sleep");
    code.extend([1, 2, 0, 11, 42, 9, 0]);
    let pc = code.len() as u32;
    code.push(4);
    wide(&mut code, "click");
    word(&mut code, 4);
    for (ty, name) in [(1, "this"), (1, "window"), (4, "x"), (4, "y")] {
        code.push(ty);
        wide(&mut code, name);
    }
    local(&mut code, 2);
    call(&mut code, 3, 1, "Trace");
    code.extend([1, 2, 0, 11, 1, 9, 0]);
    let mut table = vec![];
    let class = "SpriteMouseInterface";
    word(&mut table, 1);
    wide(&mut table, class);
    word(&mut table, 0);
    wide(&mut table, class);
    wide(&mut table, class);
    word(&mut table, 0);
    word(&mut table, 1);
    wide(&mut table, class);
    for n in [0, 0, 0, 2, 0, 0, 6] {
        word(&mut table, n);
    }
    for method in [
        "Run",
        "Stop",
        "OnMouseMove",
        "OnMouseLeave",
        "OnMouseWheel",
        "OnLButtonDown",
    ] {
        word(&mut table, 0);
        wide(&mut table, method);
        wide(&mut table, "");
        for n in [0, u32::MAX, 0] {
            word(&mut table, n);
        }
        wide(&mut table, class);
        word(&mut table, 1);
        table.extend([0; 20]);
        word(
            &mut table,
            if method == "OnLButtonDown" {
                pc
            } else {
                u32::MAX
            },
        );
        table.extend([0; 12]);
    }
    word(&mut table, 0);
    let mut file = csx(&code);
    rec(&mut file, b"classinf", &table);
    let mut v = Vm::new(Image::parse(&file)?)?;
    v.pointer([400, 300], [false; 2], [false; 2])?;
    assert_eq!(until_effect(&mut v)?, Effect::Sleep(1));
    assert!(v.pointer([400, 300], [true, false], [true, false])?);
    assert_eq!(until_effect(&mut v)?, Effect::Trace("320".into()));
    assert_eq!(until_effect(&mut v)?, Effect::Halt);
    assert_eq!(v.task.result, Some(Value::Int(42)));
    Ok(())
}

#[test]
fn fixed_point_sprite_follows_camera_depth_and_keeps_intrinsic_size() -> Result<()> {
    let mut scene = crate::sprite::Scene::default();
    let w = scene.create("Window")?;
    let s = scene.create("Sprite")?;
    let id = **s.handle()?;
    let win = **w.handle()?;
    scene.call(win, "CreateDisplay", &[], 0)?;
    scene.call(win, "AddSprite", &[Value::Int(1), s.clone()], 0)?;
    scene.call(
        win,
        "SetScreenPosition",
        &[Value::Int(320), Value::Int(240), Value::Int(1000)],
        0,
    )?;
    scene.camera(win, [0., 0., 0.], [0., 0., 1.], 0.)?;
    scene.set_position_alpha(id, [420 << 16, 240 << 16], 0)?;
    scene.set_draw_flags(id, 0x8040)?;
    scene.set_projection(id, [2., 2., 2000., 1000.])?;
    scene.call(
        id,
        "CreateSprite",
        &[Value::Int(1), Value::Int(200), Value::Int(100)],
        0,
    )?;
    let item = &scene.layers(0).0[1];
    assert_eq!(item.rect, [370, 240, 200, 100]);
    assert_eq!(item.scale, [1., 1.]);
    scene.camera(win, [0., 0., 1998.], [0., 0., 3000.], 0.)?;
    let clipped = &scene.layers(1).0[1];
    assert!(!clipped.visible);
    assert_eq!(clipped.rect, [0, 0, 200, 100]);
    scene.camera(win, [0., 0., 2001.], [0., 0., 3000.], 0.)?;
    assert!(!scene.layers(1).0[1].visible);
    Ok(())
}

#[test]
fn chained_motion_shares_its_midpoint_and_keeps_the_final_position() -> Result<()> {
    use crysirror_scene::animation::CubicBezierPath;
    let mut scene = crate::sprite::Scene::default();
    let window = scene.create("Window")?;
    let sprite = scene.create("Sprite")?;
    let win = **window.handle()?;
    let id = **sprite.handle()?;
    scene.call(win, "CreateDisplay", &[], 0)?;
    scene.call(win, "AddSprite", &[Value::Int(1), sprite.clone()], 0)?;
    scene.call(
        id,
        "CreateSprite",
        &[Value::Int(1), Value::Int(20), Value::Int(10)],
        0,
    )?;
    let segment = |a: f32, b: f32| CubicBezierPath {
        control: [[a, 0., 0.], [a, 0., 0.], [b, 0., 0.], [b, 0., 0.]],
    };
    scene.motion_curve(id, Some(vec![segment(0., 40.), segment(40., 60.)]))?;
    scene.call(id, "BeginActivation", &[Value::Int(200)], 0)?;
    for (ms, x) in [(50, 20), (100, 40), (150, 50), (200, 60), (210, 60)] {
        assert_eq!(scene.layers(ms).0[1].rect[0], x);
    }
    Ok(())
}

#[test]
fn prefix_cast_preserves_receiver_and_checks_its_extent() -> Result<()> {
    for width in [1, 2, 3] {
        let mut b = vec![16, 4];
        for n in [0, width, 0] {
            word(&mut b, n);
        }
        b.extend([9, 0]);
        let mut v = vm(&b)?;
        let Value::Table(t) = v.variables.new_array()? else {
            unreachable!()
        };
        for n in [1, 2] {
            v.variables.array_call(t, "Push", &[Value::Int(n)])?;
        }
        v.push(Value::Table(t))?;
        if width > 2 {
            assert!(until_effect(&mut v).is_err());
        } else {
            assert_eq!(until_effect(&mut v)?, Effect::Halt);
            assert_eq!(v.task.result, Some(Value::Table(t)));
        }
    }
    Ok(())
}

#[test]
fn string_reference_in_direct_call_updates_the_original_cursor() -> Result<()> {
    let mut b = vec![4];
    wide(&mut b, "main");
    word(&mut b, 0);
    b.extend([0, 1, 6]);
    wide(&mut b, "line");
    b.extend([2, 0, 6]);
    wide(&mut b, "one two");
    b.extend([3, 255]);
    let local = [2, 1, 4, 0, 0, 0, 0];
    b.extend(local);
    b.extend([17, 1, 0, 0, 0, 0, 4]);
    let dest = b.len();
    word(&mut b, 0);
    b.push(1);
    b.extend(local);
    call(&mut b, 2, 1, "NextString");
    b.extend([9, 0]);
    let address = b.len() as u32;
    b[dest..dest + 4].copy_from_slice(&address.to_le_bytes());
    b.push(4);
    wide(&mut b, "consume");
    word(&mut b, 1);
    b.push(1);
    wide(&mut b, "arg");
    b.extend(local);
    call(&mut b, 2, 1, "NextString");
    b.extend([9, 0]);
    let mut v = vm(&b)?;
    assert_eq!(until_effect(&mut v)?, Effect::Halt);
    assert_eq!(v.task.result, Some(Value::Str("two".into())));
    Ok(())
}

#[test]
fn file_line_and_binary_reads_share_a_byte_position() -> Result<()> {
    use crate::vm::{read_binary, read_line};
    let mut input = std::io::Cursor::new("abc\r\nあ\nXYZ".as_bytes().to_vec());
    assert_eq!(&*read_line(&mut input, encoding_rs::UTF_8)?, "abc");
    assert_eq!(input.position(), 5);
    let mut out = Value::Str("".into());
    assert_eq!(read_binary(&mut input, &mut out, 3, encoding_rs::UTF_8)?, 3);
    assert_eq!(out, Value::Str("あ".into()));
    assert_eq!(&*read_line(&mut input, encoding_rs::UTF_8)?, "");
    let mut n = Value::Int(0);
    assert_eq!(read_binary(&mut input, &mut n, 4, encoding_rs::UTF_8)?, 3);
    assert_eq!(n, Value::Int(0x5a5958));
    assert_eq!(&*read_line(&mut input, encoding_rs::UTF_8)?, "");
    Ok(())
}

#[test]
fn indexed_image_info_and_implicit_camera_dimensions() -> Result<()> {
    let mut scene = crate::sprite::Scene::default();
    let w = scene.create("Window")?;
    let win = **w.handle()?;
    let root = scene.create("Sprite")?;
    let id = **root.handle()?;
    scene.call(win, "CreateDisplay", &[], 0)?;
    scene.call(
        id,
        "CreateSprite",
        &[Value::Int(1), Value::Int(800), Value::Int(450)],
        0,
    )?;
    let (Value::Fields(_, fields), _) = scene.call(id, "GetImageInfo", &[], 0)? else {
        unreachable!()
    };
    assert_eq!(fields[1], ("nImageWidth", 800));
    assert_eq!(fields[2], ("nImageHeight", 450));
    scene.call(
        id,
        "SetScreenPosition",
        &[Value::Int(400), Value::Int(225), Value::Int(500)],
        0,
    )?;
    scene.call(win, "AddSprite", &[Value::Int(0), root.clone()], 0)?;
    assert_eq!(scene.layers(0).0[0].rect, [0, 0, 800, 450]);
    scene.call(
        win,
        "ChangeDisplaySize",
        &[Value::Int(640), Value::Int(360)],
        0,
    )?;
    scene.call(
        id,
        "SetScreenPosition",
        &[Value::Int(400), Value::Int(225), Value::Int(500)],
        0,
    )?;
    assert_eq!(scene.layers(0).0[0].rect, [0, 0, 640, 360]);
    Ok(())
}

#[test]
fn signed_origin_transfers_to_a_derived_sprite() -> Result<()> {
    let mut scene = crate::sprite::Scene::default();
    let window = scene.create("Window")?;
    let win = **window.handle()?;
    let sprite = scene.create("SuperSprite")?;
    let id = **sprite.handle()?;
    assert!(scene.instance_of(id, "Sprite")?);
    let image = scene.create("Resource")?;
    let source = **image.handle()?;
    scene.loaded(source, "dot.eri".into(), [20, 10])?;
    scene.set_origin(source, [-13, 7])?;
    scene.call(win, "CreateDisplay", &[], 0)?;
    scene.call(win, "AddSprite", &[Value::Int(0), sprite.clone()], 0)?;
    scene.call(id, "AttachImage", &[image], 0)?;
    scene.call(id, "MovePosition", &[Value::Int(40), Value::Int(50)], 0)?;
    assert_eq!(scene.layers(0).0[1].rect, [53, 43, 20, 10]);
    scene.set_center(id, [10 << 16, 5 << 16])?;
    scene.set_draw_flags(id, 0x40)?;
    scene.set_position_alpha(id, [40 << 16, 50 << 16], 0)?;
    scene.set_projection(id, [2., 2., 0., 0.])?;
    assert_eq!(scene.layers(0).0[1].rect, [20, 40, 20, 10]);
    Ok(())
}

#[test]
fn constant_evaluation_and_utf16_scanning() -> Result<()> {
    use crate::value::{calculate, scan};
    let lookup = |name: &str| {
        if name == "width" {
            Ok(Value::Int(16))
        } else {
            anyhow::bail!("unknown")
        }
    };
    assert_eq!(calculate("width - (3 + 2) * 2", lookup)?, Value::Int(6));
    assert!(calculate("include \"asset\"", lookup).is_err());
    assert!(calculate("1 / 0", lookup).is_err());
    let s = "  𝄞 begin";
    let (word, pos) = scan(s, 0, "NextString", &[])?;
    assert_eq!(word, Value::Str("𝄞".into()));
    assert_eq!(scan(s, pos, "GetIndex", &[])?.0, Value::Int(4));
    assert_eq!(
        Value::string_call(s, "Find", &[Value::Str("begin".into()), Value::Int(2)])?,
        Value::Int(5)
    );
    assert_eq!(
        Value::string_call(s, "Middle", &[Value::Int(5), Value::Int(-1)])?,
        Value::Str("begin".into())
    );
    Ok(())
}

#[test]
fn sprite_server_applies_mask_degree_to_child_images_and_resets_filter() -> Result<()> {
    let mut s = crate::sprite::Scene::default();
    let window = s.create("Window")?;
    let win = **window.handle()?;
    let parent = s.create("SuperSprite")?;
    let id = **parent.handle()?;
    let child = s.create("Sprite")?;
    let mask = s.create("Resource")?;
    s.loaded(**mask.handle()?, "rule.eri".into(), [128, 64])?;
    s.loaded(**child.handle()?, "image.eri".into(), [128, 64])?;
    s.call(win, "CreateDisplay", &[], 0)?;
    s.call(win, "AddSprite", &[Value::Int(1), parent.clone()], 0)?;
    s.call(id, "AddSprite", &[Value::Int(0), child.clone()], 0)?;
    s.call(id, "SetAlphaImage", &[mask.clone(), Value::Int(3)], 0)?;
    s.call(id, "SetBlendingEnvelope", &[Value::Int(256)], 0)?;
    s.call(id, "BeginActivation", &[Value::Int(100)], 0)?;
    let layer = &s.layers(50).0[2];
    assert_eq!(layer.mask, Some(("rule.eri".into(), 3, 128)));
    assert_eq!(layer.opacity, 255);
    s.call(id, "FlushActivation", &[], 50)?;
    s.call(id, "SetAlphaImage", &[mask, Value::Int(256)], 100)?;
    s.set_color_effect(id, "FilterBlack", 0)?;
    s.call(id, "SetBlendDegree", &[Value::Int(64)], 100)?;
    assert_eq!(s.layers(100).0[2].color_filter, Some((false, 64)));
    s.set_color_effect(id, "Nothing", 0)?;
    let layer = &s.layers(100).0[2];
    assert!(layer.color_filter.is_none() && layer.mask.is_none());
    Ok(())
}

#[test]
fn document_index_keeps_guest_units_and_resets_on_replacement() -> Result<()> {
    use crate::value::TextIndex;
    let mut offsets = TextIndex::default();
    let t: crate::image::Text = "A𝄞終".into();
    offsets.use_text(&t);
    assert_eq!(offsets.index(5), 3);
    assert_eq!(offsets.seek(3)?, (Value::Int(3), 5));
    assert!(offsets.seek(2).is_err());
    offsets.use_text(&"new".into());
    assert_eq!(offsets.seek(99)?, (Value::Int(3), 3));
    Ok(())
}

#[test]
fn message_escape_sequences_change_style_and_do_not_count_as_glyphs() -> Result<()> {
    let mut s = crate::sprite::Scene::default();
    let msg = s.create("MessageSprite")?;
    let id = **msg.handle()?;
    s.call(id, "CreateMessage", &[Value::Int(400), Value::Int(200)], 0)?;
    let text = r"\h:\f;default:\s;22:\c;ff8844:\v;10;0:AB\n:C";
    s.call(id, "OutputMessage", &[Value::Str(text.into())], 0)?;
    assert_eq!(s.call(id, "GetCharacterCount", &[], 0)?.0, Value::Int(3));
    let (layers, _) = s.layers(80);
    let crate::sprite::Paint::Text(actual, style) = &layers[0].paint else {
        unreachable!()
    };
    assert_eq!(actual.as_ref(), "AB\nC");
    assert_eq!(style.size, 22);
    assert_eq!(style.color, [255, 136, 68, 255]);
    Ok(())
}

#[test]
fn hash_has_per_key_defaults_and_does_not_create_absent_lookups() -> Result<()> {
    let mut v = vm(&[9, 1])?;
    let Value::Table(t) = v.variables.new_hash()? else {
        unreachable!()
    };
    v.variables.dimension(t, &[], Value::Str("init".into()))?;
    let k = Value::Str("id".into());
    assert!(v.variables.missing(t, &k)?);
    assert_eq!(v.variables.length(t)?, 0);
    let slot = v.variables.lookup(t, k.clone())?;
    assert_eq!(v.variables.slots[slot], Value::Str("init".into()));
    v.variables.remove_hash(t, "id")?;
    assert!(v.variables.missing(t, &k)?);
    Ok(())
}

#[test]
fn collection_preserves_an_escaped_slot_and_reclaims_unreachable_cycles() -> Result<()> {
    let mut v = vm(&[9, 1])?;
    let Value::Table(t) = v.variables.new_array()? else {
        unreachable!()
    };
    let object = v.variables.scene.create("Sprite")?;
    let handle = std::sync::Arc::downgrade(object.handle()?);
    v.variables.array_call(t, "Push", &[object])?;
    v.variables.array_call(t, "Push", &[Value::Table(t)])?;
    let slot = v.variables.lookup(t, Value::Int(0))?;
    let live = v
        .variables
        .collect(vec![Value::Slot(slot)], &Default::default());
    assert!(!live[t]);
    assert!(handle.upgrade().is_some());
    v.variables.collect(vec![], &Default::default());
    assert!(handle.upgrade().is_none());
    assert_eq!(v.variables.new_array()?, Value::Table(t));
    Ok(())
}

#[test]
fn animated_strip_uses_sequence_and_rewinds_then_holds_last_frame() -> Result<()> {
    let mut s = crate::sprite::Scene::default();
    let w = s.create("Window")?;
    let root = **w.handle()?;
    s.call(root, "CreateDisplay", &[], 0)?;
    let p = s.create("Sprite")?;
    let id = **p.handle()?;
    s.call(root, "AddSprite", &[Value::Int(1), p.clone()], 0)?;
    let image = s.create("Resource")?;
    let source = **image.handle()?;
    s.loaded(source, "test.eri".into(), [64, 64])?;
    s.set_frames(source, crate::frames::Frames::new(4, 400, vec![3, 2, 1, 0]))?;
    s.call(id, "AttachImage", &[image.clone()], 0)?;
    s.call(id, "BeginAnimation", &[2, 0, -1, 1, -1].map(Value::Int), 10)?;
    for (t, frame) in [(10, 3), (110, 2), (409, 0), (410, 2), (510, 1), (710, 0)] {
        assert_eq!(s.layers(t).0[1].band, Some([frame, 4]));
        assert_eq!(
            s.call(id, "IsDuringAnimation", &[], t)?.0,
            Value::boolean(t < 710)
        );
    }
    s.call(id, "BeginAnimation", &[Value::Int(-1)], 800)?;
    s.call(id, "EndAnimation", &[], 1010)?;
    assert_eq!(s.layers(2000).0[1].band, Some([1, 4]));
    s.call(id, "AttachImage", &[image, Value::Int(3)], 2010)?;
    assert_eq!(s.layers(2020).0[1].band, Some([3, 4]));
    let before = s.layers(2020).0;
    s.call(root, "Refresh", &[], 2030)?;
    assert_ne!(before, s.layers(2030).0);
    assert_eq!(
        s.call(root, "SyncTimePaint", &[Value::Int(16)], 2040)?.1,
        Effect::Sleep(0)
    );
    Ok(())
}

#[test]
fn dialogue_toolbar_does_not_steal_advance_and_reports_window_coordinates() -> Result<()> {
    let skin=crate::form::parse(br#"<skin><resource><image id="sheet" src="buttons.png"/></resource>
    <declare_style><style id="button"><normal image="sheet:RECT(0,0,60,24)"/></style></declare_style>
    <page id="dialogue" x="16" y="320" width="600" height="150"><button id="close" x="520" y="10" width="60" height="24" style="button"/></page></skin>"#,"ui")?;
    let mut scene = crate::sprite::Scene::default();
    let window = scene.create("Window")?;
    let root = **window.handle()?;
    let page = scene.create("Sprite")?;
    let id = **page.handle()?;
    let dialogue = scene.create("MessageSprite")?;
    scene.call(root, "CreateDisplay", &[], 0)?;
    scene.call(root, "EnableCommandQueue", &[], 0)?;
    scene.call(root, "AddSprite", &[Value::Int(0), page.clone()], 0)?;
    scene.form(id, skin.pages["dialogue"].as_ref().unwrap())?;
    scene.call(id, "AddSprite", &[Value::Int(1), dialogue.clone()], 0)?;
    let (Value::Fields("Rect", bounds), _) =
        scene.call(id, "GetRectangle", &[Value::Str("close".into())], 0)?
    else {
        panic!()
    };
    assert_eq!(
        &*bounds,
        &[("left", 536), ("top", 330), ("right", 595), ("bottom", 353)]
    );
    scene.interact(0, true, [0, 0], false)?;
    assert!(scene.command(root, true)?.is_none());
    scene.interact(1, false, [0, 0], false)?;
    scene.interact(0, true, [0, 0], false)?;
    assert_eq!(scene.command(root, true)?.unwrap().id.as_ref(), "close");
    Ok(())
}

#[test]
fn execute_updates_typed_global_and_rejects_failed_assignment() -> Result<()> {
    let mut code = vec![2, 0, 6];
    wide(&mut code, "flag += 2");
    call(&mut code, 2, 1, "Execute");
    code.extend([9, 0]);
    let mut image = csx(&code);
    let mut global = vec![];
    word(&mut global, 1);
    wide(&mut global, "flag");
    word(&mut global, 12);
    global.extend(255i64.to_le_bytes());
    rec(&mut image, b"global  ", &global);
    let mut machine = Vm::new(Image::parse(&image)?)?;
    assert_eq!(until_effect(&mut machine)?, Effect::Halt);
    assert_eq!(machine.task.result, Some(Value::Int(1)));
    assert!(
        machine
            .variables
            .execute_expression("flag = missing + 1")
            .is_err()
    );
    assert_eq!(machine.variables.global_constant("flag")?, Value::Int(1));
    assert_eq!(
        machine.variables.execute_expression("flag == 1")?,
        Value::boolean(true)
    );
    Ok(())
}

#[test]
fn absent_skin_decoration_has_empty_bounds_and_preserves_parent() -> Result<()> {
    let mut scene = crate::sprite::Scene::default();
    let target = scene.create("Sprite")?;
    let id = **target.handle()?;
    let key = Value::Str("missing".into());
    scene.call(id, "ChangePriority", &[Value::Int(9)], 0)?;
    scene.call(id, "ChangePriority", &[Value::Int(33), key.clone()], 0)?;
    scene.call(
        id,
        "SendCommand",
        &[key.clone(), Value::Str("<input key='false'/>".into())],
        0,
    )?;
    assert_eq!(scene.call(id, "GetPriority", &[], 0)?.0, Value::Int(9));
    for name in ["IsButtonChecked", "GetTransparency", "GetPriority"] {
        assert_eq!(
            scene.call(id, name, std::slice::from_ref(&key), 0)?.0,
            Value::Int(0)
        );
    }
    let Value::Fields("Rect", bounds) = scene.call(id, "GetRectangle", &[key], 0)?.0 else {
        panic!()
    };
    assert_eq!(
        &*bounds,
        &[("left", 0), ("top", 0), ("right", -1), ("bottom", -1)]
    );
    Ok(())
}

#[test]
fn message_cursor_preserves_previous_run_and_resets_on_clear() -> Result<()> {
    use Value::{Fields, Int, Str};
    let mut s = crate::sprite::Scene::default();
    let msg = s.create("MessageSprite")?;
    let id = **msg.handle()?;
    s.call(id, "CreateMessage", &[Int(400), Int(200)], 0)?;
    s.call(id, "OutputMessage", &[Str("A".into())], 0)?;
    s.call(id, "MoveCursorPos", &[Int(41), Int(50)], 0)?;
    s.call(id, "OutputMessage", &[Str("字".into())], 0)?;
    assert_eq!(
        s.call(id, "GetCursorPos", &[], 0)?.0,
        Fields("Point", vec![("x", 65), ("y", 50)].into())
    );
    assert_eq!(
        s.call(id, "GetMessageRect", &[], 0)?.0,
        Fields(
            "Rect",
            vec![("left", 0), ("top", 0), ("right", 64), ("bottom", 73)].into()
        )
    );
    let (layers, _) = s.layers(0);
    assert_eq!(layers.len(), 2);
    assert_ne!(layers[0].id, layers[1].id);
    assert_eq!(&layers[0].rect[..2], &[0, 0]);
    assert_eq!(&layers[1].rect[..2], &[41, 50]);
    s.call(id, "ClearMessage", &[], 0)?;
    assert!(s.layers(0).0.is_empty());
    assert_eq!(
        s.call(id, "GetCursorPos", &[], 0)?.0,
        Fields("Point", vec![("x", 0), ("y", 0)].into())
    );
    Ok(())
}

#[test]
fn implicit_window_uses_full_page_extent_and_maps_the_rightmost_button() -> Result<()> {
    let skin = crate::form::parse(br#"<skin><resource><image id="atlas" src="menu.png"/></resource>
    <declare_style><style id="button"><normal image="atlas:RECT(0,0,60,24)"/></style></declare_style>
    <page id="main" width="1280" height="720"><button id="right" x="1050" y="414" width="60" height="24" style="button"/><image id="bg" rsrc="atlas"/></page>
    <page id="popup" width="300" height="180"><image id="content" rsrc="atlas"/></page></skin>"#,"ui")?;
    for attach_first in [true, false] {
        let mut scene = crate::sprite::Scene::default();
        let window = scene.create("Window")?;
        let win = **window.handle()?;
        let page = scene.create("Sprite")?;
        let id = **page.handle()?;
        scene.call(win, "CreateDisplay", &[], 0)?;
        scene.call(win, "EnableCommandQueue", &[], 0)?;
        if attach_first {
            scene.call(win, "AddSprite", &[Value::Int(1), page.clone()], 0)?;
        }
        scene.form(id, skin.pages["main"].as_ref().unwrap())?;
        if !attach_first {
            scene.call(win, "AddSprite", &[Value::Int(1), page.clone()], 0)?;
        }
        assert_eq!(scene.display_size(), Some([1280, 720]));
        scene.canvas = scene.display_size();
        assert_eq!(scene.window_point(win, [1080, 426])?, [1080, 426]);
        scene.interact(0, false, [1080, 426], true)?;
        assert_eq!(scene.command(win, true)?.unwrap().id.as_ref(), "right");
        scene.form(id, skin.pages["popup"].as_ref().unwrap())?;
        assert_eq!(scene.display_size(), Some([1280, 720]));
        scene.call(
            win,
            "ChangeDisplaySize",
            &[Value::Int(960), Value::Int(540)],
            0,
        )?;
        scene.form(id, skin.pages["main"].as_ref().unwrap())?;
        assert_eq!(scene.display_size(), Some([960, 540]));
        scene.call(win, "CloseDisplay", &[], 0)?;
        assert_eq!(scene.display_size(), None);
    }
    Ok(())
}

#[test]
fn frontmost_form_button_is_drawn_and_hit_first_without_reversing_tab_order() -> Result<()> {
    let skin = crate::form::parse(
        br#"<skin><resource><image id="sheet" src="buttons.png"/></resource>
    <declare_style><style id="normal"><normal image="sheet"/></style></declare_style>
    <page id="menu" width="640" height="480">
        <button id="front" x="100" y="20" width="80" height="40" style="normal"/>
        <button id="back" x="120" y="30" width="80" height="40" style="normal"/>
        <image id="backdrop" rsrc="sheet"/>
    </page></skin>"#,
        "ui",
    )?;
    let mut scene = crate::sprite::Scene::default();
    let window = scene.create("Window")?;
    let page = scene.create("Sprite")?;
    let win = **window.handle()?;
    scene.call(win, "CreateDisplay", &[], 0)?;
    scene.call(win, "EnableCommandQueue", &[], 0)?;
    scene.call(win, "AddSprite", &[Value::Int(0), page.clone()], 0)?;
    scene.form(**page.handle()?, skin.pages["menu"].as_ref().unwrap())?;
    scene.canvas = scene.display_size();
    let (layers, _) = scene.layers(0);
    assert_eq!(layers[2].rect, [0, 0, 640, 480]);
    assert_eq!(layers[3].rect, [120, 30, 80, 40]);
    assert_eq!(layers[4].rect, [100, 20, 80, 40]);
    scene.interact(0, false, [130, 40], true)?;
    assert_eq!(scene.command(win, true)?.unwrap().id.as_ref(), "front");
    scene.interact(1, true, [130, 40], false)?;
    assert_eq!(scene.command(win, true)?.unwrap().id.as_ref(), "back");
    Ok(())
}
