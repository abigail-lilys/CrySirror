// SPDX-License-Identifier: MPL-2.0
use super::*;
use crysirror_core::{image_processing::RgbaImage, state::ClientId};

// Independent EMF header and a single multi-record comment. The production
// writer instead uses the extended header and one comment per record.
fn fixture(ops: &[u32]) -> Vec<u8> {
    let comment = 16 + 28 + ops.len() as u32 * 4 + 12;
    let mut words = vec![
        1,
        88,
        0,
        0,
        31,
        15,
        0,
        0,
        847,
        423,
        0x464d4520,
        65536,
        88 + comment + 20,
        3,
        1,
        0,
        0,
        0,
        960,
        960,
        254,
        254,
        70,
        comment,
        comment - 12,
        0x2b464d45,
        0x4001,
        28,
        16,
        0xdbc01001,
        1,
        96,
        96,
    ];
    words.extend_from_slice(ops);
    words.extend([0x4002, 12, 0, 14, 20, 0, 16, 20]);
    words.into_iter().flat_map(u32::to_le_bytes).collect()
}

#[test]
fn compressed_rectangles_restore_container_and_keep_argb() {
    let data = fixture(&[
        0x4028,
        16,
        4,
        27,
        0x402d,
        20,
        8,
        3f32.to_bits(),
        5f32.to_bits(),
        0xc000400a,
        28,
        16,
        0x7f123456,
        1,
        0x00020001,
        0x00040003,
        0x4029,
        16,
        4,
        27,
        0xc000400a,
        28,
        16,
        0xff0000ff,
        1,
        0x00020001,
        0x00040003,
    ]);
    let rec = Recording::decode_emf_plus(&data).unwrap();
    assert_eq!(rec.intrinsic_size(), Some([32, 16]));
    let nodes = &rec.passes[0].nodes;
    let VectorNode::Path {
        commands,
        transform,
        fill: Some(Brush::Solid { color }),
        ..
    } = &nodes[0]
    else {
        panic!()
    };
    assert_eq!(*transform, [1., 0., 0., 1., 3., 5.]);
    assert_eq!(*color, [0x12, 0x34, 0x56, 0x7f]);
    assert!(matches!(commands.first(),Some(Cmd::Move{to}) if *to==[1.,2.]));
    assert!(matches!(&nodes[1],VectorNode::Path{transform,..} if *transform==IDENTITY));
}

#[test]
fn path_with_continuations_and_dashed_pen_roundtrips() {
    let mut commands = vec![
        Cmd::Move { to: [0., 0.] },
        Cmd::Quad {
            control: [1., 0.],
            to: [1., 1.],
        },
    ];
    commands.extend((0..2400).map(|n| Cmd::Line {
        to: [(n % 64) as f32, (n / 64) as f32],
    }));
    commands.push(Cmd::Close);
    let mut rec = Recording::default();
    rec.clear([8, 9, 10, 255]);
    rec.append(
        vec![VectorNode::Path {
            commands,
            transform: [1., 0., 0., 1., 2., 3.],
            anti_alias: true,
            even_odd: true,
            fill: Some(Brush::Hatch {
                style: crysirror_core::vector_scene::VectorHatch::Cross,
                fore: [255; 4],
                back: [0; 4],
            }),
            stroke: Some(Pen {
                brush: Brush::Solid {
                    color: [1, 2, 3, 255],
                },
                width: 2.,
                cap: Cap::Round,
                join: Join::Bevel,
                miter_limit: 5.,
                dash: vec![6., 2.],
                dash_offset: 1.,
                start_cap: Some(End::Triangle),
                end_cap: Some(End::Arrow {
                    width: 6.,
                    height: 8.,
                    middle_inset: 1.,
                    filled: true,
                }),
                inset: false,
                outset: false,
                side: 0,
                compound: vec![],
                min_device_width: 0.,
            }),
        }],
        None,
        IDENTITY,
    )
    .unwrap();
    let file = rec.encode_emf_plus([80, 60], &[]).unwrap();
    assert_eq!(&file[40..44], b" EMF");
    assert_eq!(&file[120..124], b"EMF+");
    assert_eq!(
        u32::from_le_bytes(file[48..52].try_into().unwrap()) as usize,
        file.len()
    );
    let result = Recording::load(file).unwrap();
    assert_eq!(result.color, rec.color);
    let nodes = &result.passes[0].nodes;
    assert_eq!(nodes.len(), 2);
    let VectorNode::Path {
        commands,
        stroke: Some(pen),
        ..
    } = &nodes[1]
    else {
        panic!()
    };
    assert!(matches!(commands[1], Cmd::Cubic { .. }));
    assert!(matches!(commands.last(), Some(Cmd::Close)));
    assert_eq!(pen.dash, [6., 2.]);
    assert_eq!(
        pen.end_cap,
        Some(End::Arrow {
            width: 6.,
            height: 8.,
            middle_inset: 1.,
            filled: true
        })
    );
}

#[test]
fn bitmap_is_embedded_without_its_original_storage_name() {
    let mut rec = Recording::default();
    let pixels = vec![31, 37, 91, 255, 144, 99, 2, 128];
    let image = Arc::new(RgbaImage::new(ClientId(1), [2, 1], pixels.clone().into()).unwrap());
    let input = ImageInput::Asset {
        path: "private/path.png".into(),
        size: [2, 1],
        fingerprint: None,
    };
    rec.append(
        vec![VectorNode::Bitmap {
            id: 0,
            transform: IDENTITY,
            smoothing: true,
            opacity: 1.,
        }],
        Some((input, [2, 1])),
        IDENTITY,
    )
    .unwrap();
    assert!(rec.encode_emf_plus([2, 1], &[]).is_err());
    let file = rec.encode_emf_plus([2, 1], &[image]).unwrap();
    assert!(!file.windows(7).any(|s| s == b"private"));
    let loaded = Recording::load(file).unwrap();
    let Some(ImageInput::Encoded { bytes, .. }) = loaded.texture_inputs().next() else {
        panic!()
    };
    assert_eq!(crate::decode_standard(bytes).unwrap().rgba, pixels);
}

#[test]
fn invalid_frames_and_references_fail_without_partial_replay() {
    for ops in [
        vec![0x4015, 16, 4, 3],
        vec![0x4029, 16, 4, 1],
        vec![0x4009, 0, 0],
        vec![0x4009, 16, u32::MAX, 0],
        vec![0x83014008, 20, 8, 20, 0],
        vec![0xc000400a, 20, 8, 0xffffffff, u32::MAX],
    ] {
        assert!(Recording::decode_emf_plus(&fixture(&ops)).is_err());
    }
    let mut truncated = fixture(&[]);
    truncated.pop();
    assert!(Recording::decode_emf_plus(&truncated).is_err());
}

#[test]
fn frame_supplies_size_when_device_bounds_are_empty() {
    let mut data = fixture(&[]);
    data[16..24].fill(0xff);
    let rec = Recording::decode_emf_plus(&data).unwrap();
    assert_eq!(rec.as_image().unwrap().1, [32, 16]);
}

#[test]
fn relative_points_and_type_runs_are_independent() {
    for (flags, coords, types) in [
        (0x0800, vec![1, 2, 3, 0x7f], vec![0, 1]),
        (0x5000, vec![1, 0, 2, 0, 4, 0, 1, 0], vec![0x41, 0, 0x41, 1]),
        (0x1800, vec![1, 2, 3, 0x7f], vec![0x41, 0, 0x41, 1]),
    ] {
        let mut data: Vec<_> = [VERSION, 2, flags]
            .into_iter()
            .flat_map(u32::to_le_bytes)
            .collect();
        data.extend(coords);
        data.extend(types);
        let objects::Object::Path(commands, _) =
            objects::parse(3, &data, 0, &|_| unreachable!(), 96).unwrap()
        else {
            panic!()
        };
        assert!(matches!(&commands[1], Cmd::Line { to } if *to == [4., 1.]));
    }
}

#[test]
fn draw_string_requires_the_owners_layout_service() {
    let data = fixture(&[
        0x06004008,
        40,
        28,
        VERSION,
        12f32.to_bits(),
        2,
        1,
        0,
        1,
        65,
        0x8000401c,
        44,
        32,
        0xffff0000,
        u32::MAX,
        2,
        0,
        0,
        0,
        0,
        0x00690048,
    ]);
    assert!(Recording::decode_emf_plus(&data).is_err());
    let rec = Recording::load_with_layout(data, &|request| {
        assert_eq!(request.family, "A");
        assert_eq!(request.text, "Hi");
        assert_eq!(request.style, 1);
        Ok(MetafileOutlines {
            commands: geo::gdi_rectangle([0., 0., 3., 4.]),
            origin: [3., 5.],
            embolden: 0.,
        })
    })
    .unwrap();
    assert!(
        matches!(&rec.passes[0].nodes[0], VectorNode::Path {transform, ..} if transform[4..] == [3.,5.])
    );
}

fn clipped_pixels(rec: &Recording) -> Vec<u8> {
    let ImageInput::Process { effects, .. } = rec.replay([12, 6], IDENTITY).unwrap() else {
        panic!()
    };
    let mut ops: Vec<ImageEffect> = serde_json::from_slice(&effects).unwrap();
    let ImageEffect::VectorScene { nodes } = ops.pop().unwrap() else {
        panic!()
    };
    let spec = crysirror_core::vector_scene::VectorSceneSpec {
        size: [12, 6],
        clear: [0; 4],
        nodes,
        bitmaps: BTreeMap::new(),
    };
    crate::vector_scene::render(&spec, &|| Ok(())).unwrap().rgba
}

#[test]
fn region_boolean_operations_survive_resaving() {
    // Left and right rectangles cover [0,6) and [4,10) respectively.
    for (op, expected) in [
        (0, [false, true, true]),
        (1, [false, true, false]),
        (2, [true, true, true]),
        (3, [true, false, true]),
        (4, [true, false, false]),
        (5, [false, false, true]),
    ] {
        let six = 6f32.to_bits();
        let bytes = fixture(&[
            0x4032,
            28,
            16,
            0,
            0,
            six,
            six,
            0x4032 | (op << 24),
            28,
            16,
            4f32.to_bits(),
            0,
            six,
            six,
            0xc000400a,
            28,
            16,
            0xffffffff,
            1,
            0,
            0x0006000c,
        ]);
        let rec = Recording::load(bytes).unwrap();
        let rgba = clipped_pixels(&rec);
        assert_eq!(
            [1, 5, 8].map(|x: usize| rgba[(2 * 12 + x) * 4 + 3] > 127),
            expected
        );
        let again = Recording::load(rec.encode_emf_plus([12, 6], &[]).unwrap()).unwrap();
        assert_eq!(clipped_pixels(&again), rgba);
    }
}

#[test]
fn region_object_fill_and_offset_are_clipped_in_device_space() {
    let bytes = fixture(&[
        0x04004008,
        40,
        28,
        VERSION,
        0,
        0x10000000,
        0,
        0,
        4f32.to_bits(),
        4f32.to_bits(),
        0x4034,
        12,
        0,
        0x4035,
        20,
        8,
        2f32.to_bits(),
        0,
        0x80004013,
        16,
        4,
        0xffff0000,
    ]);
    let rgba = clipped_pixels(&Recording::load(bytes).unwrap());
    assert_eq!(
        [1, 2, 3, 4].map(|x: usize| rgba[(12 + x) * 4 + 3]),
        [0, 255, 255, 0]
    );
    let invalid = fixture(&[0x04004008, 24, 12, VERSION, 1, 0x10000003]);
    assert!(Recording::load(invalid).is_err());
}

#[test]
fn driver_string_preserves_raw_indices_and_explicit_positions() {
    let bytes = fixture(&[
        0x06004008,
        40,
        28,
        VERSION,
        12f32.to_bits(),
        2,
        0,
        0,
        1,
        65,
        0x80004036,
        48,
        36,
        0xffffffff,
        2,
        0,
        2,
        0x0004d801,
        2f32.to_bits(),
        3f32.to_bits(),
        2f32.to_bits(),
        15f32.to_bits(),
    ]);
    let called = std::cell::Cell::new(false);
    Recording::load_with_layout(bytes, &|request| {
        let run = request.driver.unwrap();
        assert!(request.vertical && !run.cmap && !run.realized);
        assert_eq!(run.values, [0xd801, 4]);
        assert_eq!(run.positions, [[2., 3.], [2., 15.]]);
        called.set(true);
        Ok(MetafileOutlines {
            commands: vec![],
            origin: [0.; 2],
            embolden: 0.,
        })
    })
    .unwrap();
    assert!(called.get());
}

#[test]
fn serialized_matrix_precedes_draw_image_points_and_keeps_alpha() {
    let mut ops = vec![
        0x05004008, 44, 32, VERSION, 1, 1, 1, 4, 0x26200a, 0, 0x80102030, 0x4038, 132, 120,
        0x718f2615, 0x40e37933, 0x685f11a5, 0x74dd14fe, 100,
    ];
    let mut m = [0f32; 25];
    for i in [2, 6, 10, 18, 24] {
        m[i] = 1.;
    }
    ops.extend(m.map(f32::to_bits));
    let one = 1f32.to_bits();
    ops.extend([
        0x2000401b,
        64,
        52,
        u32::MAX,
        2,
        0,
        0,
        one,
        one,
        3,
        0,
        0,
        one,
        0,
        0,
        one,
    ]);
    let rec = Recording::load(fixture(&ops)).unwrap();
    let Some(ImageInput::Process { input, effects }) = rec.texture_inputs().next() else {
        panic!()
    };
    let ImageInput::Encoded { bytes, .. } = input.as_ref() else {
        panic!()
    };
    let op: Vec<ImageEffect> = serde_json::from_slice(effects).unwrap();
    let pixels = crate::decode_standard(bytes)
        .unwrap()
        .apply_effect(&op[0])
        .unwrap();
    assert_eq!(pixels.rgba, [0x30, 0x20, 0x10, 0x80]);
    ops[14] ^= 1;
    assert!(Recording::load(fixture(&ops)).is_err());
}

#[test]
fn photo_adjustments_preserve_transparency_and_rectangles() {
    let s = crate::ImageSurface {
        width: 3,
        height: 1,
        rgba: vec![230, 30, 20, 255, 235, 20, 10, 255, 250, 0, 0, 0],
    };
    let r = s
        .apply_effect(&ImageEffect::RedEyeCorrection {
            areas: vec![[-5, 0, 1, 1], [2, 0, 3, 1]],
        })
        .unwrap();
    assert_eq!(r.rgba[0], 25);
    assert_eq!(r.rgba[4..], s.rgba[4..]);
    let sharpen = s
        .apply_effect(&ImageEffect::UnsharpMask {
            radius: 1.,
            amount: 1.,
        })
        .unwrap();
    assert_eq!(sharpen.rgba[11], 0);
    assert!(
        ImageEffect::UnsharpMask {
            radius: f32::NAN,
            amount: 1.
        }
        .validate()
        .is_err()
    );
}

#[test]
fn physical_pen_uses_recording_dpi() {
    let data: Vec<_> = [VERSION, 0, 0, 3, 9f32.to_bits(), VERSION, 0, 0xff010203]
        .into_iter()
        .flat_map(u32::to_le_bytes)
        .collect();
    let objects::Object::Stroke(pen, ..) =
        objects::parse(2, &data, 0, &|_| unreachable!(), 144).unwrap()
    else {
        panic!()
    };
    assert_eq!(pen.width, 18.);
}

fn plain(records: &[(u32, &[u32])]) -> Vec<u8> {
    let mut file = fixture(&[])[..88].to_vec();
    for &(kind, args) in records {
        file.extend(kind.to_le_bytes());
        file.extend((8 + args.len() as u32 * 4).to_le_bytes());
        file.extend(args.iter().flat_map(|v| v.to_le_bytes()));
    }
    file.extend(
        [14u32, 20, 0, 16, 20]
            .into_iter()
            .flat_map(u32::to_le_bytes),
    );
    let len = file.len() as u32;
    file[48..52].copy_from_slice(&len.to_le_bytes());
    file[52..56].copy_from_slice(&(records.len() as u32 + 2).to_le_bytes());
    file
}

#[test]
fn gdi_objects_clip_restore_and_round_trip() -> Result<()> {
    let file = plain(&[
        (37, &[0x80000008]), // NULL_PEN
        (39, &[1, 0, 0x00332211, 0]),
        (37, &[1]),
        (33, &[]),
        (17, &[8]),
        (9, &[1, 1]),
        (11, &[2, 1]),
        (12, &[1, 0]),
        (30, &[1, 0, 3, 4]),
        (43, &[0, 0, 5, 6]),
        (34, &[u32::MAX]),
        (37, &[0x80000000]),
        (40, &[1]),
        (59, &[]),
        (27, &[8, 1]),
        (54, &[11, 1]),
        (54, &[11, 4]),
        (54, &[8, 4]),
        (61, &[]),
        (60, &[]),
        (62, &[8, 1, 11, 4]),
    ]);
    let rec = Recording::load(file)?;
    let pixels = clipped_pixels(&rec);
    let at = |x: usize| &pixels[(24 + x) * 4..(25 + x) * 4];
    assert_eq!(at(2), [0; 4]);
    assert_eq!(at(3), [0x11, 0x22, 0x33, 255]);
    assert_eq!(at(6), [0x11, 0x22, 0x33, 255]);
    assert_eq!(at(7), [0; 4]);
    assert_eq!(at(9), [255; 4]);
    let saved = rec.encode_emf_plus([12, 6], &[])?;
    assert_eq!(clipped_pixels(&Recording::load(saved)?), pixels);
    Ok(())
}

#[test]
fn gdi_dual_prefers_plus_and_invalid_handles_fail() -> Result<()> {
    let bad = plain(&[(37, &[7])]);
    assert!(Recording::load(bad.clone()).is_err());
    let mut dual = fixture(&[0xc000400a, 28, 16, 0xff0000ff, 1, 0, 0x00020002]);
    dual.splice(88..88, bad[88..100].iter().copied());
    let len = dual.len() as u32;
    dual[48..52].copy_from_slice(&len.to_le_bytes());
    dual[52..56].copy_from_slice(&4u32.to_le_bytes());
    assert_eq!(
        clipped_pixels(&Recording::load(dual)?)[..4],
        [0, 0, 255, 255]
    );
    assert!(Recording::load(plain(&[(34, &[u32::MAX])])).is_err());
    assert!(Recording::load(plain(&[(86, &[0, 0, 0, 0, u32::MAX])])).is_err());
    Ok(())
}

#[test]
fn source_copy_clears_transparent_pixels_and_survives_save_restore() -> Result<()> {
    let file = fixture(&[
        0xc000400a, 28, 16, 0xffff0000, 1, 0, 0x0006000c, 0x4025, 16, 4, 2, 0x00014023, 12, 0,
        0xc000400a, 28, 16, 0x800000ff, 1, 0x00010001, 0x00030004, 0xc000400a, 28, 16, 0, 1,
        0x00010002, 0x00020002, 0x4026, 16, 4, 2, 0xc000400a, 28, 16, 0, 1, 0x00010006, 0x00020002,
    ]);
    let rec = Recording::load(file)?;
    let pixels = clipped_pixels(&rec);
    assert_eq!(pixels[52..56], [0, 0, 255, 128]);
    assert_eq!(pixels[56..60], [0; 4]);
    assert_eq!(pixels[72..76], [255, 0, 0, 255]);
    let saved = rec.encode_emf_plus([12, 6], &[])?;
    assert_eq!(clipped_pixels(&Recording::load(saved)?), pixels);
    Ok(())
}

fn draw_line(pen: Vec<u32>) -> Vec<u8> {
    let len = pen.len() as u32 * 4;
    let mut records = vec![0x02004008, 12 + len, len];
    records.extend(pen);
    records.extend([0x4000400d, 24, 12, 2, 0x00020002, 0x00020008]);
    fixture(&records)
}

#[test]
fn translated_anisotropic_pen_keeps_the_centerline_and_scales_the_nib() -> Result<()> {
    let mut p = vec![VERSION, 0, 1, 2, 2f32.to_bits()];
    p.extend([1f32, 0., 0., 2., 1., 1.].map(f32::to_bits));
    p.extend([VERSION, 0, 0xff123456]);
    let rec = Recording::load(draw_line(p))?;
    let pixels = clipped_pixels(&rec);
    for y in 0..6 {
        for x in 0..12 {
            assert_eq!(
                pixels[(y * 12 + x) * 4 + 3] != 0,
                (1..5).contains(&y) && (3..9).contains(&x),
                "{x} {y}"
            );
        }
    }
    assert_eq!(
        clipped_pixels(&Recording::load(rec.encode_emf_plus([12, 6], &[])?)?),
        pixels
    );
    Ok(())
}

#[test]
fn custom_cap_fill_and_outline_follow_end_tangent() -> Result<()> {
    let f = 1f32.to_bits();
    let mut cap = vec![VERSION, 0, 3, 0, f, 0, 0, 0, 10f32.to_bits(), f, 0, 0, 0, 0];
    // Cap extends two units forward in local +Y.
    cap.extend([
        32, VERSION, 4, 0x4000, 0x0000ffff, 1, 0x00020001, 0x0002ffff, 0x81010100,
    ]);
    cap.extend([24, VERSION, 2, 0x4000, 0x0000fffe, 2, 0x0100]);
    let mut p = vec![VERSION, 0, 4096, 2, f, cap.len() as u32 * 4];
    p.extend(cap);
    p.extend([VERSION, 0, 0xff00ff00]);
    let rec = Recording::load(draw_line(p.clone()))?;
    assert_eq!(rec.passes[0].nodes.len(), 3);
    let pixels = clipped_pixels(&rec);
    assert_eq!(pixels[(2 * 12 + 9) * 4 + 1], 255);
    assert_eq!(pixels[(2 * 12 + 11) * 4 + 3], 0);
    let saved = rec.encode_emf_plus([12, 6], &[])?;
    assert_eq!(clipped_pixels(&Recording::load(saved)?), pixels);
    p[5] = u32::MAX;
    assert!(Recording::load(draw_line(p)).is_err());
    Ok(())
}

#[test]
fn gdi_dib_and_scoped_font_layout() -> Result<()> {
    let mut dib = vec![
        0, 0, 2, 1, 0, 0, 0, 0, 2, 1, 80, 40, 120, 8, 0, 0x00cc0020, 2, 1,
    ];
    dib.extend([
        40, 2, 1, 0x00180001, 0, 8, 0, 0, 0, 0, 0x00ff0000, 0x000000ff,
    ]);
    let rec = Recording::load(plain(&[(81, &dib)]))?;
    let Some(ImageInput::Encoded { bytes, .. }) = rec.texture_inputs().next() else {
        panic!()
    };
    assert_eq!(
        crate::decode_standard(bytes)?.rgba,
        [255, 0, 0, 255, 0, 255, 0, 255]
    );
    dib[12] = u32::MAX;
    assert!(Recording::load(plain(&[(81, &dib)])).is_err());
    let words = [
        0, 0, 10, 4, 1, 0, 0, 2, 1, 2, 76, 0, 0, 0, 0, 0, 0, 0x00420041,
    ];
    let file = plain(&[(18, &[1]), (84, &words)]);
    assert!(Recording::load(file.clone()).is_err());
    let rec = Recording::load_with_layout(file, &|t| {
        assert_eq!(t.text, "AB");
        Ok(MetafileOutlines {
            origin: [0., 0.],
            embolden: 0.,
            commands: geo::gdi_rectangle([0., 0., 4., 2.]),
        })
    })?;
    assert_eq!(clipped_pixels(&rec)[56..60], [0, 0, 0, 255]);
    Ok(())
}

#[test]
fn gdi_poly_draw_and_angle_arc_update_the_current_point() -> Result<()> {
    let mut mixed = [
        0, 0, 10, 6, 5, 0x10001, 0x10006, 0x40006, 0x40001, 0x10001, 0x04040206, 5,
    ];
    let rec = Recording::load(plain(&[
        (92, &mixed),
        (41, &[6, 3, 2, 0, 450f32.to_bits()]),
        (54, &[11, 1]),
    ]))?;
    let nodes = &rec.passes[0].nodes;
    let VectorNode::Path { commands, .. } = &nodes[0] else {
        panic!()
    };
    assert!(matches!(commands.last(), Some(Cmd::Close)));
    for (index, expected) in [(1, [1., 1.]), (2, [6., 1.])] {
        let VectorNode::Path { commands, .. } = &nodes[index] else {
            panic!()
        };
        assert!(matches!(commands[0], Cmd::Move { to } if to == expected));
    }
    let saved = rec.encode_emf_plus([12, 6], &[])?;
    assert_eq!(
        clipped_pixels(&Recording::load(saved)?),
        clipped_pixels(&rec)
    );
    mixed[11] = 2;
    assert!(Recording::load(plain(&[(92, &mixed)])).is_err());
    Ok(())
}

#[test]
fn gdi_transparent_blt_uses_colorref_key() -> Result<()> {
    let f = 1f32.to_bits();
    let dib = [
        0, 0, 2, 1, 0, 0, 2, 1, 0xff, 0, 0, f, 0, 0, f, 0, 0, 0, 0, 108, 40, 148, 8, 2, 1, 40, 2,
        1, 0x00180001, 0, 8, 0, 0, 0, 0, 0x00ff0000, 0x000000ff,
    ];
    let rec = Recording::load(plain(&[(116, &dib)]))?;
    let Some(ImageInput::Encoded { bytes, .. }) = rec.texture_inputs().next() else {
        panic!()
    };
    let rgba = crate::decode_standard(bytes)?.rgba;
    assert_eq!(rgba[3], 0);
    assert_eq!(&rgba[4..], &[0, 255, 0, 255]);
    Ok(())
}

#[test]
fn partial_setdib_selects_physical_scans_in_both_orders() -> Result<()> {
    for (height, top) in [(3, 2.), ((-3i32) as u32, 0.)] {
        let mut dib = vec![0, 0, 1, 3, 0, 0, 0, 0, 1, 3, 76, 40, 116, 4, 0, 0, 1];
        dib.extend([40, 1, height, 0x00180001, 0, 4, 0, 0, 0, 0, 0x00ff0000]);
        let rec = Recording::load(plain(&[(80, &dib)]))?;
        let Some(ImageInput::Encoded { bytes, size, .. }) = rec.texture_inputs().next() else {
            panic!()
        };
        assert_eq!(*size, [1, 1]);
        assert_eq!(crate::decode_standard(bytes)?.rgba, [255, 0, 0, 255]);
        let VectorNode::Path { transform, .. } = &rec.passes[0].nodes[0] else {
            panic!()
        };
        assert_eq!(transform[5], top);
        dib[15] = 3;
        assert!(Recording::load(plain(&[(80, &dib)])).is_err());
    }
    Ok(())
}

#[test]
fn xor_reads_the_previous_dib_and_survives_export() -> Result<()> {
    let dib = |op, pixel| {
        let mut data = vec![0, 0, 1, 1, 0, 0, 0, 0, 1, 1, 80, 40, 120, 4, 0, op, 1, 1];
        data.extend([40, 1, 1, 0x00180001, 0, 4, 0, 0, 0, 0, pixel]);
        data
    };
    let rec = Recording::load(plain(&[
        (81, &dib(0xcc0020, 0xff0000)),
        (81, &dib(0x660046, 0x00ff00)),
    ]))?;
    let textures: Vec<Arc<dyn crysirror_core::image_processing::ImageResource>> = rec
        .texture_inputs()
        .map(|input| {
            let ImageInput::Encoded { bytes, size, .. } = input else {
                panic!()
            };
            let rgba = crate::decode_standard(bytes).unwrap().rgba;
            Arc::new(RgbaImage::new(ClientId(1), *size, rgba.into()).unwrap())
                as Arc<dyn crysirror_core::image_processing::ImageResource>
        })
        .collect();
    let saved = Recording::load(rec.encode_emf_plus([1, 1], &textures)?)?;
    let Some(ImageInput::Encoded { bytes, .. }) = saved.texture_inputs().next() else {
        panic!()
    };
    assert_eq!(crate::decode_standard(bytes)?.rgba, [255, 255, 0, 255]);
    Ok(())
}

fn replay_rgba(rec: &Recording, w: u32, h: u32) -> Result<Vec<u8>> {
    let mut result = crate::ImageSurface::filled(w, h, rec.color)?;
    for pass in &rec.passes {
        let mut textures = BTreeMap::new();
        let surface;
        if let Some(ImageInput::Encoded { bytes, .. }) = &pass.source {
            surface = crate::decode_standard(bytes)?;
            textures.insert(0, &surface);
        }
        result =
            crate::vector_scene::draw_onto(&result, &pass.replay_nodes()?, &textures, &|| Ok(()))?;
    }
    Ok(result.rgba)
}

#[test]
fn partial_rle_dibs_use_scan_order_and_reject_damage() -> Result<()> {
    for (codec, bpp, red, green) in [(1, 8, 1, 2), (2, 4, 0x11, 0x22)] {
        for packed in [false, true] {
            let runs = if packed {
                vec![0x01000002 | (green << 8)]
            } else {
                vec![2 | (red << 8), 2 | (green << 8), 0x01000002 | (red << 8)]
            };
            let n = runs.len() as u32 * 4;
            let mut d = vec![0, 0, 2, 3, 0, 0, 0, 0, 2, 3, 76, 52, 128, n, 0, 1, 1];
            d.extend([
                40,
                2,
                3,
                (bpp << 16) | 1,
                codec,
                n,
                0,
                0,
                3,
                0,
                0,
                0xff0000,
                0xff00,
            ]);
            d.extend(runs);
            let rec = Recording::load(plain(&[(80, &d)]))?;
            let out = replay_rgba(&rec, 2, 3)?;
            assert_eq!(&out[8..16], &[0, 255, 0, 255, 0, 255, 0, 255]);
            assert!(out[..8].iter().chain(&out[16..]).all(|&v| v == 0));
            d[30] |= 4;
            assert!(Recording::load(plain(&[(80, &d)])).is_err());
        }
    }
    Ok(())
}

#[test]
fn transformed_source_dc_clips_and_reverses_pixels() -> Result<()> {
    let f = 1f32.to_bits();
    let mut data = [
        0,
        0,
        2,
        1,
        0,
        0,
        2,
        1,
        0xcc0020,
        0,
        0,
        (-1f32).to_bits(),
        0,
        0,
        f,
        2f32.to_bits(),
        0,
        0,
        0,
        108,
        40,
        148,
        8,
        2,
        1,
        40,
        2,
        1,
        0x00200001,
        0,
        8,
        0,
        0,
        0,
        0,
        0xff0000,
        0x00ff00,
    ];
    let rec = Recording::load(plain(&[(77, &data)]))?;
    assert_eq!(replay_rgba(&rec, 2, 1)?, [0, 255, 0, 255, 255, 0, 0, 255]);
    data[15] = f;
    assert_eq!(
        replay_rgba(&Recording::load(plain(&[(77, &data)]))?, 2, 1)?,
        [255, 0, 0, 255, 0, 0, 0, 0]
    );
    data[11] = 0;
    assert!(Recording::load(plain(&[(77, &data)])).is_err());
    Ok(())
}

#[test]
fn maskblt_uses_distinct_foreground_and_background_ops() -> Result<()> {
    let f = 1f32.to_bits();
    let mut d = vec![
        0, 0, 2, 1, 0, 0, 2, 1, 0x33cc0020, 0, 0, f, 0, 0, f, 0, 0, 0, 0, 128, 40, 168, 8, 0, 0, 0,
        176, 48, 224, 4,
    ];
    d.extend([40, 2, 1, 0x00200001, 0, 8, 0, 0, 0, 0, 0xff0000, 0x00ff00]);
    d.extend([40, 2, 1, 0x00010001, 0, 4, 0, 0, 0, 0, 0, 0xffffff, 0x80]);
    let rec = Recording::load(plain(&[(78, &d)]))?;
    assert_eq!(replay_rgba(&rec, 2, 1)?, [255, 0, 0, 255, 255, 0, 255, 255]);
    Ok(())
}

#[test]
fn gdi_regions_gradients_and_binary_raster_ops() -> Result<()> {
    let region = [0, 0, 2, 1, 48, 32, 1, 1, 16, 0, 0, 1, 1, 0, 0, 1, 1];
    let rec = Recording::load(plain(&[
        (37, &[0x80000008]),
        (43, &[0, 0, 2, 1]),
        (73, &region),
        (20, &[7]),
        (43, &[1, 0, 2, 1]),
    ]))?;
    assert_eq!(replay_rgba(&rec, 2, 1)?, [0, 0, 0, 255, 0, 0, 0, 255]);
    let rect = [0, 0, 4, 1, 2, 1, 0, 0, 0, 0xffff, 0, 4, 1, 0, 0xffff, 0, 1];
    let out = replay_rgba(&Recording::load(plain(&[(118, &rect)]))?, 4, 1)?;
    assert!(out[0] > out[12] && out[2] < out[14]);
    Ok(())
}

#[test]
fn dual_file_replays_only_the_requested_gdi_span() -> Result<()> {
    let mut file = fixture(&[0x4004, 12, 0]);
    file.truncate(file.len() - 32);
    let end = file.len() as u32;
    file[92..96].copy_from_slice(&(end - 88).to_le_bytes());
    file[96..100].copy_from_slice(&(end - 100).to_le_bytes());
    file.extend(
        [
            15u32, 20, 0, 0, 255, 70, 28, 16, PLUS, 0x4002, 12, 0, 15, 20, 0, 0, 0xff00, 14, 20, 0,
            16, 20,
        ]
        .into_iter()
        .flat_map(u32::to_le_bytes),
    );
    let len = file.len() as u32;
    file[48..52].copy_from_slice(&len.to_le_bytes());
    file[52..56].copy_from_slice(&6u32.to_le_bytes());
    assert_eq!(
        replay_rgba(&Recording::load(file)?, 1, 1)?,
        [255, 0, 0, 255]
    );
    Ok(())
}

#[test]
fn raw_emf_plus_bitmaps_cover_indexed_packed_and_deep_samples() -> Result<()> {
    let cases: &[(u32, &[u32], [u8; 4])] = &[
        (
            1,
            &[1, 2, 0xff000000, 0xff123456, 0x80],
            [0x12, 0x34, 0x56, 255],
        ),
        (
            2,
            &[1, 2, 0xff000000, 0xff123456, 0x10],
            [0x12, 0x34, 0x56, 255],
        ),
        (
            3,
            &[1, 2, 0xff000000, 0xff123456, 1],
            [0x12, 0x34, 0x56, 255],
        ),
        (4, &[0xabab], [171, 171, 171, 255]),
        (5, &[0x7c00], [255, 0, 0, 255]),
        (6, &[0x7e0], [0, 255, 0, 255]),
        (7, &[0x801f], [0, 0, 255, 255]),
        (12, &[0xffff, 0xffff], [255, 0, 255, 255]),
        (13, &[0xffff0000, 0x80800000], [0, 255, 0, 128]),
        (14, &[0x40400000, 0x80800000], [0, 128, 0, 128]),
        (15, &[0x00ffff00], [255, 0, 0, 255]),
    ];
    for &(id, pixels, want) in cases {
        let mut data = vec![
            VERSION,
            1,
            1,
            1,
            if (12..=14).contains(&id) { 8 } else { 4 },
            id,
            0,
        ];
        data.extend(pixels);
        let bytes: Vec<_> = data.into_iter().flat_map(u32::to_le_bytes).collect();
        let objects::Object::Image((ImageInput::Encoded { bytes, .. }, _)) =
            objects::parse(5, &bytes, 0, &|_| unreachable!(), 96)?
        else {
            panic!()
        };
        assert_eq!(crate::decode_standard(&bytes)?.rgba, want, "format {id}");
    }
    Ok(())
}

#[test]
fn flood_stops_at_border_and_honours_device_clip() -> Result<()> {
    let file = plain(&[
        (37, &[0x80000008]),
        (43, &[0, 0, 6, 2]),
        (37, &[0x80000004]),
        (43, &[2, 0, 3, 2]),
        (39, &[1, 0, 255, 0]),
        (37, &[1]),
        (30, &[0, 0, 6, 1]),
        (53, &[0, 0, 0, 0]),
    ]);
    let pixels = replay_rgba(&Recording::load(file)?, 6, 2)?;
    assert_eq!(&pixels[..4], &[255, 0, 0, 255]);
    assert_eq!(&pixels[8..12], &[0, 0, 0, 255]);
    assert_eq!(&pixels[12..16], &[255; 4]);
    assert_eq!(&pixels[24..28], &[255; 4]);
    Ok(())
}

#[test]
fn logical_palette_and_parallelogram_transfer() -> Result<()> {
    let mut indexed = vec![
        0, 0, 2, 1, 0, 0, 0, 0, 2, 1, 80, 44, 124, 4, 1, 0xcc0020, 2, 1,
    ];
    indexed.extend([40, 2, 1, 0x80001, 0, 4, 0, 0, 2, 0, 0x10000, 0x100]);
    let rec = Recording::load(plain(&[
        (49, &[1, 0x20300, 255, 0xff00]),
        (48, &[1]),
        (50, &[1, 1, 1, 0xff0000]),
        (81, &indexed),
    ]))?;
    assert_eq!(replay_rgba(&rec, 2, 1)?, [255, 0, 0, 255, 0, 0, 255, 255]);
    let f = 1f32.to_bits();
    let mut para = vec![
        0, 0, 1, 2, 1, 0, 1, 2, 0, 0, 0, 0, 2, 1, f, 0, 0, f, 0, 0, 0, 0, 140, 40, 180, 8, 0, 0, 0,
        0, 0, 0, 0,
    ];
    para.extend([40, 2, 1, 0x00200001, 0, 8, 0, 0, 0, 0, 0xff0000, 0xff00]);
    assert_eq!(
        replay_rgba(&Recording::load(plain(&[(79, &para)]))?, 1, 2)?,
        [255, 0, 0, 255, 0, 255, 0, 255]
    );
    Ok(())
}

#[test]
fn terminal_clip_and_translated_hatch_survive_a_saved_state() -> Result<()> {
    let rec = Recording::load(fixture(&[
        0x8001403a,
        16,
        4,
        0x81828181,
        0x8000400a,
        36,
        24,
        0xff00ff00,
        1,
        0,
        0,
        4f32.to_bits(),
        4f32.to_bits(),
    ]))?;
    let pixels = replay_rgba(&rec, 4, 4)?;
    assert_eq!(&pixels[20..24], &[0, 255, 0, 255]);
    assert_eq!(pixels.iter().filter(|&&v| v != 0).count(), 2);
    let draw = |x| {
        Recording::load(plain(&[
            (37, &[0x80000008]),
            (39, &[1, 2, 255, 1]),
            (37, &[1]),
            (13, &[x, 0]),
            (43, &[0, 0, 8, 8]),
        ]))
    };
    let a = replay_rgba(&draw(0)?, 8, 8)?;
    let b = replay_rgba(&draw(1)?, 8, 8)?;
    assert_ne!(a, b);
    assert_eq!(&a[..28], &b[4..32]);
    Ok(())
}

#[test]
fn implicit_stroke_fill_uses_current_objects_and_closes_each_figure() -> Result<()> {
    let f = 1f32.to_bits();
    let file = fixture(&[
        0x01014008, 24, 12, VERSION, 0, 0xff00ff00, 0x02024008, 44, 32, VERSION, 0, 0, 2, f,
        VERSION, 0, 0xffff0000, 0x03034008, 44, 32, VERSION, 4, 0x4000, 0x00010001, 0x00010007,
        0x00070007, 0x00070001, 0x01010100, 0x00034037, 12, 0,
    ]);
    let rec = Recording::load(file)?;
    let pixels = replay_rgba(&rec, 8, 8)?;
    assert_eq!(&pixels[108..112], &[0, 255, 0, 255]);
    assert!(pixels.chunks_exact(4).any(|c| c == [255, 0, 0, 255]));
    Ok(())
}

#[test]
fn compact_text_and_widened_paths_replay_without_host_gdi() -> Result<()> {
    let compact = [0, 0, 2, 0x300, 1, 0, 0, 0xe941];
    let file = plain(&[(108, &compact)]);
    Recording::load_with_layout(file, &|text| {
        assert_eq!(&text.text, "Aé");
        Ok(MetafileOutlines {
            commands: geo::gdi_rectangle([0., 0., 2., 1.]),
            origin: [0.; 2],
            embolden: 0.,
        })
    })?;
    let file = plain(&[
        (59, &[]),
        (27, &[1, 2]),
        (54, &[6, 2]),
        (60, &[]),
        (65, &[]),
        (66, &[]),
        (62, &[0, 0, 8, 4]),
    ]);
    let pixels = replay_rgba(&Recording::load(file)?, 8, 4)?;
    assert!(pixels.chunks_exact(4).any(|c| c[3] != 0));
    Ok(())
}

#[test]
fn pattern_only_blit_preserves_brush_and_needs_no_source_pixels() -> Result<()> {
    let no_src = [0, 0, 2, 1, 0, 0, 0, 0, 2, 1, 0, 0, 0, 0, 0, 0xf00021, 2, 1];
    let file = plain(&[(39, &[1, 0, 255, 0]), (37, &[1]), (81, &no_src)]);
    assert_eq!(
        replay_rgba(&Recording::load(file)?, 2, 1)?,
        [255, 0, 0, 255, 255, 0, 0, 255]
    );
    let mut missing = no_src;
    missing[15] = 0xcc0020;
    assert!(Recording::load(plain(&[(81, &missing)])).is_err());
    Ok(())
}
