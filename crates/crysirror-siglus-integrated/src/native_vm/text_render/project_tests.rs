// SPDX-License-Identifier: MPL-2.0
use super::*;
use crate::native_vm::runtime::{
    CommandContext, Value, VmCallMeta,
    forms::{codes::syscom_op::IS_FONT_EXIST, syscom},
};

fn is_font(ctx: &mut CommandContext, name: &str) -> bool {
    ctx.vm_call = Some(VmCallMeta {
        element: vec![63, IS_FONT_EXIST],
        ret_form: 10,
        ..Default::default()
    });
    assert!(syscom::dispatch(ctx, 63, &[Value::Str(name.into())]).unwrap());
    ctx.pop().unwrap().as_i64() == Some(1)
}

#[test]
fn script_font_query_matches_named_face_and_filename_without_fallback() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let dir = root.join("DaT");
    std::fs::create_dir(&dir).unwrap();
    std::fs::create_dir(root.join("font")).unwrap();
    std::fs::write(root.join("font/broken.ttf"), b"invalid").unwrap();
    let bytes = test_font_bytes();
    let path = dir.join("local.TTC");
    std::fs::write(&path, bytes).unwrap();
    let mut ctx = CommandContext::new(root.to_owned());
    let family = &font_face_names(bytes)[0][0];
    for name in ["@LOCAL", "local.ttc", family.as_str()] {
        assert!(is_font(&mut ctx, name), "{name}");
        assert!(ctx.font_cache.load_for_project_named(root, name));
        assert_eq!(
            ctx.font_cache
                .loaded_from()
                .unwrap()
                .canonicalize()
                .unwrap(),
            path.canonicalize().unwrap()
        );
    }
    for name in ["", "@", "broken", "broken.ttf", "not-a-present-font"] {
        assert!(!is_font(&mut ctx, name), "{name}");
    }
    assert_eq!(
        ctx.font_cache
            .loaded_from()
            .unwrap()
            .canonicalize()
            .unwrap(),
        path.canonicalize().unwrap()
    );
}

#[test]
#[ignore = "requires the three local Summer Pockets Steam fonts"]
fn steam_fonts_resolve_through_script_names_and_draw_from_the_selected_file() {
    let root = PathBuf::from(std::env::var_os("CRYSIRROR_TEST_SIGLUS_SAVES").unwrap());
    let mut ctx = CommandContext::new(root.clone());
    for (name, file, ch) in [
        ("@MotoyaLCedar", "font02.ttf", '夏'),
        ("font02.ttf", "font02.ttf", 'A'),
        ("MotoyaLMaru W3 mono", "font01.ttf", 'あ'),
        (
            "Noto Sans Mono CJK SC",
            "NotoSansMonoCJKsc-Regular.otf",
            '选',
        ),
    ] {
        assert!(is_font(&mut ctx, name), "{name}");
        assert!(ctx.font_cache.load_for_project_named(&root, name));
        let path = root.join("dat").join(file);
        assert_eq!(
            ctx.font_cache
                .loaded_from()
                .unwrap()
                .canonicalize()
                .unwrap(),
            path.canonicalize().unwrap()
        );
        let fonts = ctx.font_cache.resolved_fonts().unwrap();
        assert_ne!(fonts.primary.glyph_id(ch).0, 0);
        assert!(std::ptr::eq(fonts.primary, fonts.for_char(ch)));
        let glyph = rasterize_ab_glyph(fonts, ch, 36.0);
        assert!(glyph.bitmap.iter().any(|&x| x > 0), "{name} {ch}");
    }
    assert!(!is_font(&mut ctx, "MotoyaL"));
    let names = ctx.font_cache.project_families(&root);
    assert_eq!(names.len(), 3);
    for family in names {
        assert!(is_font(&mut ctx, &family));
    }
    // Japanese primary and Chinese fallback share the same project directory.
    assert!(ctx.font_cache.load_for_project_named(&root, "font02"));
    let fonts = ctx.font_cache.resolved_fonts().unwrap();
    assert_eq!(fonts.primary.glyph_id('选').0, 0);
    assert_ne!(fonts.for_char('选').glyph_id('选').0, 0);
    assert!(
        rasterize_ab_glyph(fonts, '选', 36.0)
            .bitmap
            .iter()
            .any(|&x| x > 0)
    );
}

#[test]
fn shared_outlines_retain_one_source_until_the_last_reader_leaves() {
    use crysirror_text::dynamic::OutlineSource;
    use std::sync::Arc;
    let mut bytes = test_font_bytes().to_vec();
    // Distinguish this backing from other tests using the same local font.
    bytes.extend_from_slice(b"Siglus lifetime test");
    let data: Arc<[u8]> = bytes.into();
    let weak = Arc::downgrade(&data);
    let source = OutlineSource::new(data).unwrap();
    let second = OutlineSource::new(Arc::from(source.face(0).unwrap().font_data())).unwrap();
    let font = source.face(0).unwrap();
    let other = second.face(0).unwrap();
    assert!(std::ptr::eq(font.font_data(), other.font_data()));
    drop((font, source, second));
    assert_ne!(other.glyph_id('A').0, 0);
    assert!(weak.upgrade().is_some());
    drop(other);
    assert!(weak.upgrade().is_none());
}

#[test]
fn invalid_sources_do_not_keep_a_face_slot_for_fallback() {
    assert!(font_face_names(b"invalid").is_empty());
    assert!(font_face_names(b"ttcf\x00\x01\x00\x00\x00\x00\x01\x01").is_empty());
    let dir = tempfile::tempdir().unwrap();
    let font = dir.path().join("broken.ttf");
    std::fs::write(&font, b"invalid").unwrap();
    let files = FontFiles::default();
    assert!(files.faces(&font, 0).is_empty());
    assert!(files.at_index(&font, 0).is_none());
}

#[test]
fn same_path_can_supply_another_font_in_a_new_session() {
    let dir = tempfile::tempdir().unwrap();
    let font = dir.path().join("active.ttf");
    std::fs::write(&font, test_font_bytes()).unwrap();
    let first = FontFiles::default();
    let (live, _) = first.face(&font, "", false).unwrap();
    std::fs::write(&font, b"unavailable").unwrap();
    let second = FontFiles::default();
    assert!(second.face(&font, "", false).is_none());
    assert_ne!(live.glyph_id('A').0, 0);
}
