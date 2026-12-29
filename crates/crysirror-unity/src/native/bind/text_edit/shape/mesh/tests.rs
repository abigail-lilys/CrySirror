// SPDX-License-Identifier: MPL-2.0
use super::*;

pub(super) fn sample(text: &str, width: i64) -> Display {
    let mut d = measure::mono(text);
    for g in &mut d.glyphs {
        g.id = 64;
    }
    measure::test_rows(&mut d, width * 64);
    d
}
pub(super) fn style(width: i64) -> Style {
    Style {
        width: width * 64,
        height: 100 * 64,
        ascent: 15 * 64,
        line_height: 20 * 64,
        dx: 1,
        dy: 1,
        offset: 128,
        padding: 1.,
        color: 0xafffcbaau32.to_le_bytes(),
        ..Style::default()
    }
}
pub(super) fn metrics(_: u16) -> Option<GlyphMetrics> {
    Some(GlyphMetrics {
        bearing_x: 1.,
        bearing_y: 12.,
        width: 8.,
        height: 14.,
        advance: 10.,
    })
}

#[test]
fn textcore_mesh_geometry_and_clusters() -> R<()> {
    let mut d = sample("ab defg", 50);
    let mut s = style(50);
    let (data, b) = compose(&d, &s, 42, metrics)?;
    assert_eq!(data.size, [40 * 64, 43 * 64]);
    assert_eq!(b.len(), 6 * STRIDE);
    assert_eq!(data.glyphs[2].element, -1);
    assert_eq!(data.glyphs[3].line, 1);
    assert_eq!(data.glyphs[3].element, 2);
    assert_eq!(data.lines[1].baseline, 68.5);
    assert_eq!(data.lines[1].origin, 5.);
    let coord = |bytes: &[u8], i: usize| f32::from_le_bytes(bytes[i..i + 4].try_into().unwrap());
    assert_eq!(coord(&b, 4), 15.);
    assert_eq!(coord(&b, 8), 48.5);
    assert_eq!(&b[16..20], &s.color);
    s.flip = true;
    assert_eq!(coord(&compose(&d, &s, 42, metrics)?.1, 8), -48.5);
    d.glyphs.remove(1);
    d.glyphs.reverse();
    let (data, _) = compose(&d, &s, 42, metrics)?;
    assert_eq!(data.glyphs.last().unwrap().length, 2);
    assert_eq!(data.glyphs[0].start, 6);
    assert_eq!(d.row_index("GetFirstCharacterIndexOnLine", 4), 6);
    assert!(compose(&d, &s, 42, |_| None).is_err());
    Ok(())
}

pub(in crate::native::bind::text_edit::shape) fn verify(
    e: &Engine,
    vm: &mut Runtime,
    asm: usize,
    id: &Value,
    header: &Value,
    one: glam::Vec2,
    narrow: glam::Vec2,
) -> anyhow::Result<(usize, Option<usize>)> {
    use crysirror_dotnet::clr::value::ManagedByRef;
    let element = e.managed_type(vm, ELEMENT)?;
    assert_eq!(vm.unmanaged_size(&element)?, Some(STRIDE));
    let field = |vm: &Runtime, record: &Value, n: &str| get_field(vm, record, n)?.as_i32();
    let invoke =
        |vm: &mut Runtime, owner: &str, name: &str, i: Option<i32>| -> anyhow::Result<Value> {
            let mut args = vec![id.clone()];
            args.extend(i.map(Value::I32));
            let m = vm.find_method(asm, owner, name, args.len())?;
            Ok(vm.invoke(m, &args)?.unwrap())
        };
    if let Ok(w) = field(vm, header, "totalWidth") {
        assert_eq!(w, (narrow.x * 64.) as i32);
        assert_eq!(field(vm, header, "totalHeight")?, (narrow.y * 64.) as i32);
    }
    for (name, expected) in [
        ("GetLineNumber", 1),
        ("GetFirstCharacterIndexOnLine", 2),
        ("GetLastCharacterIndexOnLine", 2),
    ] {
        assert_eq!(invoke(vm, SELECT, name, Some(2))?.as_i32()?, expected);
    }
    if vm.find_method(asm, SELECT, "GetLineHeight", 2).is_ok() {
        assert_eq!(
            invoke(vm, SELECT, "GetLineHeight", Some(1))?.as_f32()?,
            one.y
        );
        eprintln!("TextCore selection height OK");
    }
    let position = invoke(vm, SELECT, "GetCursorPositionFromLogicalIndex", Some(2))?;
    let xy = e.layouts.vec2(vm, &position)?;
    let first = invoke(vm, SELECT, "GetCursorPositionFromLogicalIndex", Some(0))?;
    assert_eq!(xy.y - e.layouts.vec2(vm, &first)?.y, narrow.y - one.y);
    assert_eq!(
        invoke(vm, SELECT, "GetCharacterHeightFromIndex", Some(2))?.as_f32()?,
        one.y
    );
    let point = |vm: &mut Runtime,
                 method: &str,
                 pos: &Value,
                 shift: Option<bool>|
     -> anyhow::Result<Option<Value>> {
        let mut a = vec![id.clone(), pos.clone()];
        a.extend(shift.map(|s| Value::I32(i32::from(s))));
        let m = vm.find_method(asm, SELECT, method, a.len())?;
        Ok(vm.invoke(m, &a)?)
    };
    assert_eq!(
        point(vm, "GetCursorLogicalIndexFromPosition", &position, None)?
            .unwrap()
            .as_i32()?,
        2
    );
    eprintln!("TextCore cursor geometry OK");
    if vm
        .find_method(asm, INFO, "GetTextRenderingIndices", 2)
        .is_ok()
    {
        for (i, mesh, elem) in [(0, 0, 0), (1, -1, -1), (2, 0, 1)] {
            let indices = invoke(vm, INFO, "GetTextRenderingIndices", Some(i))?;
            assert_eq!(field(vm, &indices, "meshIndex")?, mesh);
            assert_eq!(field(vm, &indices, "textElementInfoIndex")?, elem);
        }
        eprintln!("TextCore render indices OK");
    }
    if !e.since(6000, 3) && vm.find_method(asm, INFO, "GetGlyphCount", 1).is_ok() {
        assert_eq!(invoke(vm, INFO, "GetGlyphCount", None)?.as_i32()?, 3);
        eprintln!("TextCore early glyph count OK");
    }
    let rects = vm.find_method(asm, SELECT, "GetHighlightRectangles", 3)?;
    for (a, b) in [(0, 3), (3, 0)] {
        let array = vm
            .invoke(rects.clone(), &[id.clone(), Value::I32(a), Value::I32(b)])?
            .unwrap()
            .as_object()?;
        let _root = vm.root(array)?;
        let mut ys = Vec::new();
        for index in 0..2 {
            let rect = vm.read_byref(&ManagedByRef::ArrayElement { array, index })?;
            let Value::Struct(s) = &rect else {
                anyhow::bail!("expected Rect")
            };
            let bytes = vm.native_value_image(&s.ty, &rect)?;
            let f = |at: usize| f32::from_le_bytes(bytes[at..at + 4].try_into().unwrap());
            assert!(f(8) > 0.);
            assert_eq!(f(12), one.y);
            ys.push(f(4));
        }
        assert_eq!(ys[1] - ys[0], narrow.y - one.y);
    }
    eprintln!("TextCore highlights OK");
    if vm.find_method(asm, SELECT, "Substring", 3).is_ok() {
        for (a, b, want) in [(0, 2, "x "), (1, 1, ""), (1, 3, " x")] {
            let m = vm.find_method(asm, SELECT, "Substring", 3)?;
            let s = vm
                .invoke(m, &[id.clone(), Value::I32(a), Value::I32(b)])?
                .unwrap();
            assert_eq!(String::from_utf16(&vm.string_value(&s)?)?, want);
        }
        eprintln!("TextCore substring OK");
    }
    if !e.since(6000, 3) {
        for (name, i, want) in [
            ("GetStartOfNextWord", 0, 2),
            ("GetEndOfPreviousWord", 3, 2),
            ("NextCodePointIndex", 0, 1),
            ("PreviousCodePointIndex", 2, 1),
        ] {
            assert_eq!(invoke(vm, SELECT, name, Some(i))?.as_i32()?, want, "{name}");
        }
        let ty = vm.builtin("System.Int32");
        let array = vm.new_array(ty, vec![Value::I32(0); 2])?;
        let _root = vm.root(array)?;
        let c = ManagedByRef::ArrayElement { array, index: 0 };
        let a = ManagedByRef::ArrayElement { array, index: 1 };
        for (name, want) in [
            ("SelectCurrentWord", (2, 3)),
            ("SelectCurrentParagraph", (3, 0)),
            ("SelectToEndOfParagraph", (3, 1)),
            ("SelectToStartOfParagraph", (0, 1)),
            ("SelectToNextParagraph", (3, 1)),
            ("SelectToPreviousParagraph", (0, 1)),
        ] {
            vm.write_byref(&c, Value::I32(1))?;
            vm.write_byref(&a, Value::I32(1))?;
            let mut args = vec![id.clone()];
            if name == "SelectCurrentWord" {
                args.push(Value::I32(2));
            }
            args.push(Value::ByRef(c.clone()));
            if name.starts_with("SelectCurrent") {
                args.push(Value::ByRef(a.clone()));
            }
            let m = vm.find_method(asm, SELECT, name, args.len())?;
            vm.invoke(m, &args)?;
            assert_eq!(
                (vm.read_byref(&c)?.as_i32()?, vm.read_byref(&a)?.as_i32()?),
                want,
                "{name}"
            );
        }
        eprintln!("TextCore early navigation OK");
    }
    if vm
        .find_method(asm, SELECT, "LineUpCharacterPosition", 2)
        .is_ok()
    {
        assert_eq!(
            invoke(vm, SELECT, "LineUpCharacterPosition", Some(2))?.as_i32()?,
            0
        );
        assert_eq!(
            invoke(vm, SELECT, "LineDownCharacterPosition", Some(0))?.as_i32()?,
            2
        );
        eprintln!("TextCore vertical queries OK");
    } else {
        super::super::super::tests::write_edit(vm, e, asm, id, "SetText_Injected", "x x")?;
        for name in [
            "MoveUp",
            "MoveDown",
            "SelectUp",
            "SelectDown",
            "MovePageUp",
            "MovePageDown",
            "SelectPageUp",
            "SelectPageDown",
        ] {
            let page = name.contains("Page");
            if page && !e.since(6000, 7) {
                continue;
            }
            let (i, j) = if name.ends_with("Up") { (2, 0) } else { (0, 2) };
            for setter in ["SetCursorIndex", "SetSelectIndex"] {
                invoke(vm, SELECT, setter, Some(i))?;
            }
            let mut args = vec![id.clone()];
            if page {
                args.push(Value::F32(1.));
            }
            let m = vm.find_method(asm, SELECT, name, args.len())?;
            let mask = vm.invoke(m, &args)?.unwrap().as_i32()?;
            let extend = name.starts_with("Select");
            assert_eq!(mask, if extend { 1 } else { 3 }, "{name}");
            assert_eq!(invoke(vm, SELECT, "GetCursorIndex", None)?.as_i32()?, j);
            assert_eq!(
                invoke(vm, SELECT, "GetSelectIndex", None)?.as_i32()?,
                if extend { i } else { j }
            );
        }
        for setter in ["SetCursorIndex", "SetSelectIndex"] {
            invoke(vm, SELECT, setter, Some(0))?;
        }
        for enabled in [1, 0] {
            let m = vm.find_method(asm, SELECT, "MouseDragSelectsWholeWords", 2)?;
            vm.invoke(m, &[id.clone(), Value::I32(enabled)])?;
            let mid = invoke(vm, SELECT, "GetCursorPositionFromLogicalIndex", Some(1))?;
            point(vm, "SelectToPosition", &mid, None)?;
            assert_eq!(
                invoke(vm, SELECT, "GetCursorIndex", None)?.as_i32()?,
                if enabled != 0 { 2 } else { 1 }
            );
        }
        eprintln!("TextCore vertical selection and drag OK");
    }
    let mut last = None;
    if let Ok(m) = vm.find_method(asm, INFO, "GetWordsBuffer", 2) {
        let ty = vm.builtin("System.Int32");
        let array = vm.new_array(ty, vec![Value::I32(0)])?;
        let _root = vm.root(array)?;
        let out = ManagedByRef::ArrayElement { array, index: 0 };
        for _ in 0..2 {
            let ptr = vm
                .invoke(m.clone(), &[id.clone(), Value::ByRef(out.clone())])?
                .unwrap()
                .as_native_int()? as usize;
            assert_eq!(vm.read_byref(&out)?.as_i32()?, 2);
            assert_eq!(
                vm.read_native(ptr, 16)?,
                [0i32, 1, 2, 1]
                    .into_iter()
                    .flat_map(i32::to_le_bytes)
                    .collect::<Vec<_>>()
            );
            assert_eq!(*last.get_or_insert(ptr), ptr);
        }
        eprintln!("TextCore words buffer OK");
    }

    if vm
        .find_method(asm, SELECT, "MoveCursorToPosition", 3)
        .is_ok()
    {
        invoke(vm, SELECT, "SetCursorIndex", Some(0))?;
        invoke(vm, SELECT, "SetSelectIndex", Some(0))?;
        assert_eq!(
            point(vm, "MoveCursorToPosition", &position, Some(false))?
                .unwrap()
                .as_i32()?,
            3
        );
        let actual = invoke(vm, SELECT, "GetCursorPositionFromCursorIndex", None)?;
        assert_eq!(e.layouts.vec2(vm, &actual)?, xy);
        assert_eq!(
            point(vm, "MoveCursorToPosition", &first, Some(true))?
                .unwrap()
                .as_i32()?,
            2
        );
        let mid = invoke(vm, SELECT, "GetCursorPositionFromLogicalIndex", Some(1))?;
        assert_eq!(
            point(vm, "IsOverSelection", &mid, None)?
                .unwrap()
                .as_i32()?,
            1
        );
        assert_eq!(
            point(vm, "IsOverSelection", &first, None)?
                .unwrap()
                .as_i32()?,
            0
        );
        point(vm, "MoveAltCursorToPosition", &mid, None)?;
        assert_eq!(invoke(vm, SELECT, "GetIAltCursorPos", None)?.as_i32()?, 1);
        eprintln!("TextCore pointer selection OK");
    }
    let (p, bytes) = if let Ok(array) = get_field(vm, header, "meshInfos") {
        let array = array.as_object()?;
        let _root = vm.root(array)?;
        let mesh = vm.read_byref(&ManagedByRef::ArrayElement { array, index: 0 })?;
        assert_eq!(field(vm, &mesh, "fontAssetId")?, 42);
        assert_eq!(field(vm, &mesh, "textElementCount")?, 2);
        let a = get_field(vm, &mesh, "textElementInfos")?.as_object()?;
        let mut b = Vec::new();
        for index in 0..2 {
            let elem = vm.read_byref(&ManagedByRef::ArrayElement { array: a, index })?;
            b.extend(vm.native_value_image(&element, &elem)?);
        }
        (0, b)
    } else {
        let base = get_field(vm, header, "m_MeshInfosPtr")?.as_native_int()? as usize;
        assert_ne!(base, 0);
        let saved = invoke(vm, INFO, "GetTextInfo", None)?;
        assert_eq!(
            get_field(vm, &saved, "m_MeshInfosPtr")?.as_native_int()? as usize,
            base
        );
        assert_eq!(field(vm, &saved, "meshInfoCount")?, 1);
        let mesh = e.managed_type(vm, MESH)?;
        let len = vm.unmanaged_size(&mesh)?.unwrap();
        assert_eq!(vm.domain_storage_length(base), Some(len + 2 * STRIDE));
        let b = vm.read_native(base, len)?;
        let value = vm.native_value_from_image(&mesh, &b)?;
        assert_eq!(field(vm, &value, "m_TextElementCount")?, 2);
        assert_eq!(
            get_field(vm, &value, "m_TextElementInfosPtr")?.as_native_int()? as usize,
            base + len
        );
        let entity = get_field(vm, &value, "textAssetId")?;
        match &entity {
            Value::Struct(s) => {
                let id = vm.native_value_image(&s.ty, &entity)?;
                assert_eq!(
                    id.as_slice(),
                    &0x123456780000002au64.to_le_bytes()[..id.len()]
                );
            }
            Value::I32(v) => assert_eq!(*v, 42),
            _ => panic!("unexpected text asset id"),
        }

        if vm.find_method(asm, INFO, "GetGlyphRenderInfo", 2).is_ok() {
            for (i, elem) in [(0, 0), (1, -1), (2, 1)] {
                let render = invoke(vm, INFO, "GetGlyphRenderInfo", Some(i))?;
                assert_eq!(field(vm, &render, "textElementInfoIndex")?, elem);
                assert_eq!(field(vm, &render, "textRangeStart")?, i);
                assert_eq!(field(vm, &render, "lineIndex")?, i / 2);
                assert_eq!(field(vm, &render, "textRangeLength")?, 1);
            }
            eprintln!("TextCore glyph info OK");
        }
        if vm.find_method(asm, INFO, "GetLineHeight", 2).is_ok() {
            let mut line =
                |name, i| -> anyhow::Result<f32> { Ok(invoke(vm, INFO, name, Some(i))?.as_f32()?) };
            assert_eq!(line("GetLineHeight", 0)?, one.y);
            assert_eq!(line("GetLineWidth", 1)?, one.x);
            assert_eq!(line("GetLineXOrigin", 1)?, 0.);
            let ascent = line("GetLineAscender", 0)?;
            assert!(ascent > 0.);
            assert_eq!(line("GetLineBaselineY", 1)?, ascent + narrow.y - one.y);
            eprintln!("TextCore line metrics OK");
        }
        if vm.find_method(asm, INFO, "GetLineStartIndex", 2).is_ok() {
            assert_eq!(invoke(vm, INFO, "GetLineStartIndex", Some(1))?.as_i32()?, 2);
            eprintln!("TextCore line start OK");
        }
        eprintln!("TextCore mesh view OK");
        let bytes = vm.read_native(base + len, 2 * STRIDE)?;
        vm.write_native(base + len + 20, &0.25f32.to_le_bytes())?;
        (base, bytes)
    };
    let f = |i| f32::from_le_bytes(bytes[i..i + 4].try_into().unwrap());
    assert_ne!(i32::from_le_bytes(bytes[0..4].try_into().unwrap()), 0);
    assert_eq!(bytes[..4], bytes[STRIDE..STRIDE + 4]);
    assert!(f(4) < f(68) && f(8) > f(40));
    assert_eq!([f(20), f(24), f(84), f(88)], [0., 0., 1., 1.]);
    assert_eq!(f(STRIDE + 8) - f(8), narrow.y - one.y);
    Ok((p, last))
}

#[test]
fn textcore_mesh_selection_and_words() -> R<()> {
    let mut d = sample("abcd e fghi jkl", 50);
    let (data, _) = compose(&d, &style(50), 42, metrics)?;
    assert_eq!(d.ranges(), [[0, 4], [5, 1], [7, 4], [12, 3]]);
    assert_eq!(sample("a1 .!?,_+@#\t\n*%", 200).ranges(), [[0, 2], [7, 1]]);
    assert!(data.highlights(3, 3).is_empty());
    assert_eq!(
        data.highlights(6, 3)
            .into_iter()
            .map(|x| f32::from_bits(x as u32))
            .collect::<Vec<_>>(),
        [35., 7.5, 20., 20., 20., 30.5, 10., 20.]
    );
    d.generated = Some(data);
    let mut ed = Editor {
        display: d,
        cursor: 11,
        anchor: 0,
        ..Default::default()
    };
    assert_eq!(ed.vertical("MoveUp", 0, 0.), 3);
    assert_eq!(ed.endpoints(), (6, 6));
    assert_eq!(ed.vertical("SelectPageDown", 0, 46.), 1);
    assert_eq!(ed.endpoints(), (14, 6));
    ed.begin_drag(true);
    ed.drag_to(7);
    assert_eq!(ed.endpoints(), (6, 14));
    ed.drag_to(0);
    assert_eq!(ed.endpoints(), (0, 14));
    Ok(())
}

#[test]
fn hyperlinks_keep_vertex_tint_and_join_touching_rectangles() -> R<()> {
    let parsed = rich::parse(
        &"<link=x>a</link><a href=uri>b</a>c<link=z>d</link>"
            .encode_utf16()
            .collect::<Vec<_>>(),
    )?;
    let mut d = sample("abcd", 50);
    d.links = parsed.links;
    let s = style(50);
    let (data, b) = compose(&d, &s, 42, metrics)?;
    assert_eq!(
        data.glyphs.iter().map(|g| g.link).collect::<Vec<_>>(),
        [0, 1, -1, 2]
    );
    assert_eq!(&b[16..20], &s.color);
    for v in 0..4 {
        let at = STRIDE + 16 + 32 * v;
        assert_eq!(&b[at..at + 4], &[0x4c, 0x7e, 0xff, 0xff]);
    }
    let mut want = data.highlights(0, 2);
    want.extend(data.highlights(3, 4));
    d.generated = Some(data);
    assert_eq!(d.hyperlink_rects(), want);
    Ok(())
}
