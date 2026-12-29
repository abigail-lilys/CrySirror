// SPDX-License-Identifier: MPL-2.0
//! Files, expressions, text and layers with constructed data.

mod common;

use anyhow::Result;
use common::*;
use crysirror_mages::{
    adx,
    draw::{Canvas, Draw, Mask, Paint, SCREEN, Texture, WHITE},
    geometry::{Affine, rect, vec2},
    layers::Layers,
    picture,
    scene::character::Layout,
    script,
    text::{self, Token},
};
use serde_json::Value;

#[test]
fn labels_cannot_target_their_own_table() -> Result<()> {
    let mut data = b"SC3\0".to_vec();
    for word in [24u32, 24, 20, 12, 20] {
        data.extend(word.to_le_bytes());
    }
    let mut script = script::Script::new(1, data)?;
    assert_eq!(script.label(0)?, 20);
    assert!(script.label(1).is_err());
    assert!(script.label(2).is_err());
    for first in [12u32, 19, 28, u32::MAX] {
        script.data[12..16].copy_from_slice(&first.to_le_bytes());
        assert!(script.label_count().is_err());
    }
    Ok(())
}

#[test]
fn strings_cannot_index_the_return_table() -> Result<()> {
    let mut data = b"SC3\0".to_vec();
    for word in [16u32, 20, 16, 24, 24, 0] {
        data.extend(word.to_le_bytes());
    }
    let mut script = script::Script::new(1, data)?;
    assert_eq!(script.string(0)?, 24);
    assert!(script.string(1).is_err());
    for end in [12u32, 19, 32, u32::MAX] {
        script.data[8..12].copy_from_slice(&end.to_le_bytes());
        assert!(script.string_count().is_err());
        assert!(script.string(0).is_err());
    }
    Ok(())
}

#[test]
fn an_adx_sound_decodes_with_its_repetition() -> Result<()> {
    let sound = adx::decode(&sound())?;
    assert_eq!((sound.pcm.rate, sound.pcm.samples.len()), (22050, 64));
    assert_eq!(sound.repeat, Some((32, 64)));
    assert_eq!(sound.pcm.samples[0], 100);
    // The filter lets it fade.
    assert!(sound.pcm.samples[1] > 0 && sound.pcm.samples[31] < 100);
    assert_eq!(sound.pcm.to_wav()?.len(), 44 + 128);
    Ok(())
}

#[test]
fn pictures_of_each_layout_decode() -> Result<()> {
    let color = [10, 20, 30, 40];
    let plain = picture::decode(&common::picture(3, 2, color))?;
    assert_eq!(
        (plain.width, plain.height, &plain.rgba[20..]),
        (3, 2, &color[..])
    );

    // A palette: blue, green, red, opacity.
    let mut data = [2, 0, 1, 0, 8, 0, 0, 0].to_vec();
    data.extend([0; 4]);
    data.extend([30, 20, 10, 40]);
    data.resize(8 + 1024, 0);
    data.extend([1, 0]);
    let indexed = picture::decode(&data)?;
    assert_eq!(indexed.rgba, [10, 20, 30, 40, 0, 0, 0, 0]);
    assert_eq!(picture::size(&data)?, [2, 1]);

    // A DDS file of 24 bits with masks for blue, green and red.
    let mut data = b"DDS ".to_vec();
    data.resize(128, 0);
    for (at, word) in [
        (12, 1u32),
        (16, 1),
        (88, 24),
        (92, 0xFF_0000),
        (96, 0xFF00),
        (100, 0xFF),
    ] {
        data[at..at + 4].copy_from_slice(&word.to_le_bytes());
    }
    data.extend([30, 20, 10]);
    assert_eq!(picture::decode(&data)?.rgba, [10, 20, 30, 255]);
    Ok(())
}

#[test]
fn a_character_is_put_together_from_its_tiles() -> Result<()> {
    let mut layout = Vec::new();
    for word in [1u32, 0, 7, 0, 2] {
        layout.extend(word.to_be_bytes());
    }
    // Two tiles above each other, from two places of the sheet.
    for value in [
        -15.0f32,
        0.0,
        0.0,
        0.0,
        -15.0,
        30.0,
        30.0 / 2048.0,
        30.0 / 1024.0,
    ] {
        layout.extend(value.to_be_bytes());
    }
    let layout = Layout::read(&layout)?;
    let mut sheet = picture::decode(&common::picture(60, 60, [1, 1, 1, 255]))?;
    let last = sheet.rgba.len() - 4;
    sheet.rgba[last..].copy_from_slice(&[9, 9, 9, 9]);
    let image = layout.compose(&sheet, 7)?;
    assert_eq!((image.width, image.height), (30, 60));
    assert_eq!((image.rgba[0], image.rgba[4 * 30 * 60 - 1]), (1, 9));
    assert!(layout.compose(&sheet, 8).is_err());
    Ok(())
}

#[test]
fn strings_become_tokens() -> Result<()> {
    let mut script = Script::default();
    let main = script.label();
    script.bind(main);
    let ruby = [
        &[0x04, 5, 0x09][..],
        &text("Ab"),
        &[0x0A],
        &text("c"),
        &[0x0B, 0x08, 0xFF],
    ];
    script.string(ruby.concat());
    let script = script::Script::new(0, script.build())?;
    let glyph = |character| Token::Glyph(crysirror_mages::mo6tw::code(character));
    let expected = [
        Token::Color(5),
        Token::RubyBase,
        glyph('A'),
        glyph('b'),
        Token::RubyText,
        glyph('c'),
        Token::RubyEnd,
        Token::End(text::Advance::WaitAndClear),
    ];
    assert_eq!(text::tokens(&script, script.string(0)?)?, expected);
    Ok(())
}

fn numbers(value: &Value) -> Vec<f64> {
    let list = value.as_array().into_iter().flatten();
    list.map(|value| value.as_f64().unwrap()).collect()
}

#[test]
fn layers_cut_mask_and_change_only_what_changed() -> Result<()> {
    let pictures = |texture: &Texture| match texture {
        Texture::System(sheet) => Some((format!("sheet/{sheet}"), vec2(100.0, 50.0))),
        Texture::Mask(_) => Some(("mask".into(), vec2(1280.0, 720.0))),
        _ => None,
    };
    let mut canvas = Canvas::default();
    let sheet = Texture::System(1);
    let whole = rect(0.0, 0.0, 100.0, 50.0);
    canvas.clipped(rect(0.0, 0.0, 50.0, 720.0), |canvas| {
        canvas.picture(sheet.clone(), whole, whole, WHITE);
    });
    // The same picture joins the layer.
    canvas.picture(sheet.clone(), whole, whole.moved(vec2(0.0, 100.0)), WHITE);
    let area = rect(200.0, 100.0, 100.0, 50.0);
    let mask = Mask::new(Texture::Mask(0), area, 128, 16);
    canvas.masked(sheet, whole, area, mask);
    // One without a file is left out.
    canvas.picture(Texture::Background(0), SCREEN, SCREEN, WHITE);

    let mut layers = Layers::default();
    let first = layers
        .update(&canvas.draws, 10, &pictures)?
        .expect("two layers");
    let operations = first["layers"].as_array().unwrap();
    assert_eq!(operations.len(), 2);
    let part = &operations[0]["layer"]["paint"]["frame"]["parts"][0];
    assert_eq!(part["texture"].as_str(), Some("sheet/1"));
    let vertices = part["vertices"].as_array().unwrap();
    assert_eq!((vertices.len(), numbers(&part["indices"]).len()), (8, 12));
    let right = vertices[..4]
        .iter()
        .map(|vertex| (numbers(&vertex["position"])[0], numbers(&vertex["uv"])[0]));
    assert!(
        right
            .into_iter()
            .all(|(x, u)| (x, u) == (0.0, 0.0) || (x, u) == (50.0, 0.5))
    );

    let masked = &operations[1]["layer"];
    assert_eq!(numbers(&masked["rect"]), [200.0, 100.0, 100.0, 50.0]);
    assert_eq!(masked["filter"]["mask"]["asset"].as_str(), Some("mask"));
    assert_eq!(numbers(&masked["paint"]["size"]), [100.0, 50.0]);
    let inner = &masked["paint"]["layers"][1]["paint"]["frame"]["parts"][0]["vertices"][0];
    assert_eq!(numbers(&inner["position"]), [0.0, 0.0, 0.0, 1.0]);

    assert!(layers.update(&canvas.draws, 10, &pictures)?.is_none());
    canvas.draws[0].color[3] = 0.5;
    canvas.draws.truncate(2);
    let second = layers
        .update(&canvas.draws, 10, &pictures)?
        .expect("a change");
    let operations = second["layers"].as_array().unwrap();
    let kinds: Vec<_> = operations
        .iter()
        .map(|operation| operation["op"].as_str())
        .collect();
    assert_eq!(kinds, [Some("put"), Some("remove")]);
    assert_eq!(operations[1]["id"].as_f64(), Some(11.0));
    Ok(())
}

#[test]
fn a_turned_picture_of_the_screen_keeps_its_place() -> Result<()> {
    let inner = Draw {
        paint: Paint::Fill,
        target: SCREEN,
        transform: Affine::IDENTITY,
        color: WHITE,
        clip: None,
        mask: None,
    };
    let quarter = Affine::translate(vec2(500.0, 100.0)).after(Affine::rotate(0, 0, 0x4000));
    let draw = Draw {
        paint: Paint::Picture(Texture::Screen(vec![inner.clone()].into()), SCREEN),
        transform: quarter,
        ..inner
    };
    let layer = Layers::default()
        .update(&[draw], 0, &|_| None)?
        .expect("a layer");
    let layer = &layer["layers"][0]["layer"];
    assert_eq!(numbers(&layer["rect"]), [500.0, 100.0, 1280.0, 720.0]);
    let matrix = numbers(&layer["transform"]["local_matrix"]);
    let near = |index: usize, value: f64| (matrix[index] - value).abs() < 1e-6;
    assert!(near(0, 0.0) && near(1, 1.0) && near(4, -1.0) && near(5, 0.0));
    Ok(())
}
