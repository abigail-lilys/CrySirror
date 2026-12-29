// SPDX-License-Identifier: MPL-2.0
use super::*;

fn named(id: i32, value: Value) -> Value {
    Value::NamedArg {
        id,
        value: Box::new(value),
    }
}

#[test]
fn capture_ranges_and_resize_reject_invalid_input_before_mutation() {
    let mut ctx = CommandContext::new(PathBuf::from("."));
    for (start, len) in [(-1, 1), (0, -1), (1, 65536), (i64::MAX, 1)] {
        let params = [
            named(2, Value::Element(vec![12])),
            named(4, Value::Int(1)),
            named(5, Value::Element(vec![13])),
            named(6, Value::Int(start)),
            named(7, Value::Int(len)),
        ];
        assert!(load_capture_flags_sidecar(&mut ctx, Path::new("absent.png"), &params).is_err());
        assert!(!ctx.globals.int_lists.contains_key(&12));
    }
    let mut pixel = RgbaImage {
        width: 1,
        height: 1,
        center_x: 0,
        center_y: 0,
        rgba: vec![1, 2, 3, 4],
    };
    for (w, h) in [(0, 1), (4097, 4096), (u32::MAX, u32::MAX)] {
        assert!(resize_rgba(&pixel, w, h).is_err());
    }
    assert_eq!(
        resize_rgba(&pixel, 3, 1).unwrap().rgba,
        [1, 2, 3, 4].repeat(3)
    );
    pixel.rgba.pop();
    assert!(resize_rgba(&pixel, 1, 1).is_err());
}

#[test]
fn capture_flags_restore_each_requested_range_independently() {
    for ints in [false, true] {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("test.png");
        let mut ctx = CommandContext::new(temp.path().into());
        let mut params = vec![
            named(5, Value::Element(vec![13])),
            named(6, Value::Int(1)),
            named(7, Value::Int(1)),
        ];
        if ints {
            params.extend([
                named(2, Value::Element(vec![12])),
                named(3, Value::Int(1)),
                named(4, Value::Int(1)),
            ]);
        }
        let text = "一=二\n三\\四";
        ctx.globals
            .str_lists
            .insert(13, vec!["first".into(), text.into()]);
        ctx.globals.int_lists.insert(12, vec![70, 71]);
        save_capture_flags_sidecar(&ctx, &path, &params).unwrap();
        ctx.globals.str_lists.insert(13, vec!["keep".into()]);
        ctx.globals.int_lists.insert(12, vec![99, 100]);
        assert!(!load_capture_flags_sidecar(&mut ctx, &path, &params).unwrap());
        assert_eq!(ctx.globals.int_lists[&12], [99, 100]);
        let img = RgbaImage {
            width: 1,
            height: 1,
            center_x: 0,
            center_y: 0,
            rgba: vec![1, 2, 3, 4],
        };
        write_capture(&path, &img).unwrap();
        assert!(load_capture_flags_sidecar(&mut ctx, &path, &params).unwrap());
        assert_eq!(ctx.globals.str_lists[&13], ["keep", text]);
        assert_eq!(
            ctx.globals.int_lists[&12],
            [99, if ints { 71 } else { 100 }]
        );
    }
}
