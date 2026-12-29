// SPDX-License-Identifier: MPL-2.0
//! Shared text layout filters non-layout control characters before positioned
//! glyph submission while keeping layout breaks, tabs and single-line errors.
use crysirror_core::{
    service::{SIMPLE_TEXT_LAYOUT, TextService, UNWRAPPED_TEXT_LAYOUT},
    state::{ClientId, Color, Rect, TextRun},
};
use crysirror_text::{
    TextSystem,
    dynamic::PreparedFontFace,
    layout::LayoutOptions,
    rich::{RichText, TextStyle},
};
use std::sync::Arc;

fn push_be_u16(out: &mut Vec<u8>, value: u16) {
    out.extend_from_slice(&value.to_be_bytes());
}

fn push_be_i16(out: &mut Vec<u8>, value: i16) {
    out.extend_from_slice(&value.to_be_bytes());
}

fn push_be_u32(out: &mut Vec<u8>, value: u32) {
    out.extend_from_slice(&value.to_be_bytes());
}

fn minimal_outline_font() -> Vec<u8> {
    fn simple_glyph(pts: &[(i16, i16)]) -> Vec<u8> {
        let mut g = Vec::new();
        push_be_i16(&mut g, 1); // numberOfContours
        let x_min = pts.iter().map(|p| p.0).min().unwrap_or(0);
        let y_min = pts.iter().map(|p| p.1).min().unwrap_or(0);
        let x_max = pts.iter().map(|p| p.0).max().unwrap_or(0);
        let y_max = pts.iter().map(|p| p.1).max().unwrap_or(0);
        push_be_i16(&mut g, x_min);
        push_be_i16(&mut g, y_min);
        push_be_i16(&mut g, x_max);
        push_be_i16(&mut g, y_max);
        push_be_u16(&mut g, (pts.len() - 1) as u16); // endPtsOfContours
        push_be_u16(&mut g, 0); // instructionLength
        for _ in pts {
            g.push(1); // on-curve, 16-bit x and y
        }
        let mut prev_x = 0i16;
        for &(x, _) in pts {
            push_be_i16(&mut g, x - prev_x);
            prev_x = x;
        }
        let mut prev_y = 0i16;
        for &(_, y) in pts {
            push_be_i16(&mut g, y - prev_y);
            prev_y = y;
        }
        if g.len() % 2 != 0 {
            g.push(0);
        }
        g
    }

    // cmap: format 4 mapping U+0020 -> 1, U+0041 ('A') -> 2, U+0042 ('B') -> 3
    let mut subtable = Vec::new();
    push_be_u16(&mut subtable, 4); // format
    push_be_u16(&mut subtable, 0); // length patched below
    push_be_u16(&mut subtable, 0); // language
    let seg_count = 3u16; // [0x20..0x20], [0x41..0x42], [0xFFFF..0xFFFF]
    push_be_u16(&mut subtable, seg_count * 2); // segCountX2
    push_be_u16(&mut subtable, 4); // searchRange
    push_be_u16(&mut subtable, 1); // entrySelector
    push_be_u16(&mut subtable, 2); // rangeShift
    for end in [0x0020u16, 0x0042u16, 0xFFFFu16] {
        push_be_u16(&mut subtable, end);
    }
    push_be_u16(&mut subtable, 0); // reservedPad
    for start in [0x0020u16, 0x0041u16, 0xFFFFu16] {
        push_be_u16(&mut subtable, start);
    }
    // idDelta: 0x20 + (-31) = 1; 0x41 + (-63) = 2, 0x42 + (-63) = 3; 0xFFFF + 1 = 0
    for delta in [-31i16, -63i16, 1i16] {
        push_be_i16(&mut subtable, delta);
    }
    for _ in 0..seg_count {
        push_be_u16(&mut subtable, 0);
    }
    let sub_len = subtable.len() as u16;
    subtable[2..4].copy_from_slice(&sub_len.to_be_bytes());
    let mut cmap = Vec::new();
    push_be_u16(&mut cmap, 0); // version
    push_be_u16(&mut cmap, 1); // numTables
    push_be_u16(&mut cmap, 3); // platformID (Windows)
    push_be_u16(&mut cmap, 1); // encodingID (Unicode BMP)
    push_be_u32(&mut cmap, 12); // offset
    cmap.extend_from_slice(&subtable);

    // glyf & loca (glyph 0 = .notdef empty, 1 = ' ' empty, 2 = 'A', 3 = 'B')
    let g_a = simple_glyph(&[(50, 0), (300, 700), (550, 0)]);
    let g_b = simple_glyph(&[(50, 0), (50, 700), (500, 700), (500, 0)]);
    let mut glyf = Vec::new();
    let mut offsets = Vec::new();
    offsets.push(0u16); // 0: .notdef
    offsets.push(0u16); // 1: ' '
    offsets.push((glyf.len() / 2) as u16); // 2: 'A'
    glyf.extend_from_slice(&g_a);
    offsets.push((glyf.len() / 2) as u16); // 3: 'B'
    glyf.extend_from_slice(&g_b);
    offsets.push((glyf.len() / 2) as u16); // end
    let mut loca = Vec::new();
    for off in offsets {
        push_be_u16(&mut loca, off);
    }

    // head (54 bytes)
    let mut head = vec![0u8; 54];
    head[0..4].copy_from_slice(&0x00010000u32.to_be_bytes());
    head[4..8].copy_from_slice(&0x00010000u32.to_be_bytes());
    head[12..16].copy_from_slice(&0x5F0F3CF5u32.to_be_bytes()); // magicNumber
    head[18..20].copy_from_slice(&1000u16.to_be_bytes()); // unitsPerEm
    head[36..38].copy_from_slice(&50i16.to_be_bytes()); // xMin
    head[40..42].copy_from_slice(&550i16.to_be_bytes()); // xMax
    head[42..44].copy_from_slice(&700i16.to_be_bytes()); // yMax
    head[50..52].copy_from_slice(&0i16.to_be_bytes()); // indexToLocFormat = short

    // hhea (36 bytes)
    let mut hhea = vec![0u8; 36];
    hhea[0..4].copy_from_slice(&0x00010000u32.to_be_bytes());
    hhea[4..6].copy_from_slice(&800i16.to_be_bytes()); // ascent
    hhea[6..8].copy_from_slice(&(-200i16).to_be_bytes()); // descent
    hhea[10..12].copy_from_slice(&600u16.to_be_bytes()); // advanceWidthMax
    hhea[34..36].copy_from_slice(&4u16.to_be_bytes()); // numberOfHMetrics

    // hmtx: non-zero .notdef advance (500) catches unskipped control glyphs
    let mut hmtx = Vec::new();
    for (adv, lsb) in [(500u16, 0i16), (250, 0), (600, 50), (600, 50)] {
        push_be_u16(&mut hmtx, adv);
        push_be_i16(&mut hmtx, lsb);
    }

    // maxp (32 bytes)
    let mut maxp = vec![0u8; 32];
    maxp[0..4].copy_from_slice(&0x00010000u32.to_be_bytes());
    maxp[4..6].copy_from_slice(&4u16.to_be_bytes()); // numGlyphs

    // name: family "Fixture" in UTF-16BE
    let name_utf16: Vec<u8> = "Fixture"
        .encode_utf16()
        .flat_map(|u| u.to_be_bytes())
        .collect();
    let mut name = Vec::new();
    push_be_u16(&mut name, 0); // format
    push_be_u16(&mut name, 1); // count
    push_be_u16(&mut name, 6 + 12); // stringOffset
    push_be_u16(&mut name, 3); // platformID
    push_be_u16(&mut name, 1); // encodingID
    push_be_u16(&mut name, 0x0409); // languageID
    push_be_u16(&mut name, 1); // nameID = family
    push_be_u16(&mut name, name_utf16.len() as u16);
    push_be_u16(&mut name, 0); // offset
    name.extend_from_slice(&name_utf16);

    // OS/2 v0 (78 bytes) for strikeout metrics
    let mut os2 = vec![0u8; 78];
    os2[2..4].copy_from_slice(&600i16.to_be_bytes()); // xAvgCharWidth
    os2[4..6].copy_from_slice(&400u16.to_be_bytes()); // usWeightClass
    os2[6..8].copy_from_slice(&5u16.to_be_bytes()); // usWidthClass
    os2[26..28].copy_from_slice(&50i16.to_be_bytes()); // yStrikeoutSize
    os2[28..30].copy_from_slice(&250i16.to_be_bytes()); // yStrikeoutPosition

    // post v3.0 (32 bytes) with underline metrics
    let mut post = vec![0u8; 32];
    post[0..4].copy_from_slice(&0x00030000u32.to_be_bytes());
    post[8..10].copy_from_slice(&(-100i16).to_be_bytes()); // underlinePosition
    post[10..12].copy_from_slice(&50i16.to_be_bytes()); // underlineThickness

    let tables: [(&[u8; 4], Vec<u8>); 10] = [
        (b"OS/2", os2),
        (b"cmap", cmap),
        (b"glyf", glyf),
        (b"head", head),
        (b"hhea", hhea),
        (b"hmtx", hmtx),
        (b"loca", loca),
        (b"maxp", maxp),
        (b"name", name),
        (b"post", post),
    ];
    let num_tables = tables.len() as u16;
    let mut sfnt = Vec::new();
    push_be_u32(&mut sfnt, 0x00010000);
    push_be_u16(&mut sfnt, num_tables);
    push_be_u16(&mut sfnt, 128); // searchRange
    push_be_u16(&mut sfnt, 3); // entrySelector
    push_be_u16(&mut sfnt, num_tables * 16 - 128); // rangeShift

    let mut offset = 12 + tables.len() * 16;
    let mut padded_bodies = Vec::new();
    for (tag, mut body) in tables {
        let len = body.len() as u32;
        while body.len() % 4 != 0 {
            body.push(0);
        }
        sfnt.extend_from_slice(tag);
        push_be_u32(&mut sfnt, 0); // checksum
        push_be_u32(&mut sfnt, offset as u32);
        push_be_u32(&mut sfnt, len);
        offset += body.len();
        padded_bodies.push(body);
    }
    for body in padded_bodies {
        sfnt.extend_from_slice(&body);
    }
    sfnt
}

fn minimal_precomputed_tft(size: u16) -> Arc<PreparedFontFace> {
    // Sorted BMP scalars: ' ' (0x20), 'A' (0x41), 'B' (0x42).
    let chars = [' ', 'A', 'B'];
    let count = chars.len() as u32;
    let characters_offset = 36u32;
    let records_offset = characters_offset + count * 2;
    let coverage_offset = records_offset + count * 20;
    let mut bytes = b"TVP pre-rendered font\x1a".to_vec();
    bytes.extend([1u8, 2u8]); // version 1, 2-byte Unicode
    bytes.extend(count.to_le_bytes());
    bytes.extend(characters_offset.to_le_bytes());
    bytes.extend(records_offset.to_le_bytes());
    for ch in chars {
        bytes.extend((ch as u16).to_le_bytes());
    }
    let mut cov_pos = coverage_offset;
    // ' ': 0x0 bitmap, advance 2; 'A' and 'B': 2x2 bitmap, advance 4
    let specs: [(u16, u16, i16, i16, i16, u8); 3] = [
        (0, 0, 0, 0, 2, 0),
        (2, 2, 0, 2, 4, 32),
        (2, 2, 0, 2, 4, 48),
    ];
    let mut cov_bytes = Vec::new();
    for (w, h, ox, oy, adv, alpha) in specs {
        bytes.extend(cov_pos.to_le_bytes());
        bytes.extend(w.to_le_bytes());
        bytes.extend(h.to_le_bytes());
        bytes.extend(ox.to_le_bytes());
        bytes.extend(oy.to_le_bytes());
        bytes.extend(adv.to_le_bytes()); // advance_x
        bytes.extend(0i16.to_le_bytes()); // advance_y
        bytes.extend(adv.to_le_bytes()); // logical_advance
        bytes.extend(0i16.to_le_bytes()); // reserved
        if w > 0 && h > 0 {
            cov_bytes.push(alpha);
            cov_bytes.push(0x43); // RLE repeat 3 times -> 4 total samples
            cov_pos += 2;
        }
    }
    bytes.extend(cov_bytes);
    Arc::new(PreparedFontFace::prepare_precomputed(bytes.into(), size, &|| Ok(())).unwrap())
}

fn text_run(font: &str, text: &str, width: u32, height: u32, profile: &str) -> TextRun {
    TextRun {
        text: text.into(),
        font: font.into(),
        size_px: 24,
        bounds: Rect {
            x: 0,
            y: 0,
            width,
            height,
        },
        color: Color([255; 4]),
        layout_profile: profile.into(),
    }
}

#[test]
fn outline_layout_and_position_simple_filter_non_layout_control_chars() {
    let mut system = TextSystem::default();
    system.add_font("fixture", minimal_outline_font()).unwrap();

    let dirty = "A\u{0008}\u{0000}\u{0007}\u{001f}\u{007f}\u{0085}B";
    let clean = "AB";

    let dirty_placed = system.position_simple("fixture", 24, dirty).unwrap();
    let clean_placed = system.position_simple("fixture", 24, clean).unwrap();
    assert_eq!(dirty_placed, clean_placed);
    assert_eq!(
        dirty_placed.iter().map(|p| p.character).collect::<Vec<_>>(),
        vec!['A', 'B']
    );
    assert!(dirty_placed.iter().all(|p| !p.character.is_control()));

    assert_eq!(
        system.measure_simple("fixture", 24., dirty).unwrap(),
        system.measure_simple("fixture", 24., clean).unwrap()
    );

    // Tabs retain 4-space advance while other control characters are dropped.
    assert_eq!(
        system.position_simple("fixture", 24, "A\t\u{0008}B").unwrap(),
        system.position_simple("fixture", 24, "A\tB").unwrap()
    );
    assert_eq!(
        system.measure_simple("fixture", 24., "A\t\u{0008}B").unwrap(),
        system.measure_simple("fixture", 24., "A\tB").unwrap()
    );

    // Control-only input produces zero glyphs and zero advance without failing.
    assert!(system.position_simple("fixture", 24, "\u{0008}\u{0000}").unwrap().is_empty());
    assert_eq!(system.measure_simple("fixture", 24., "\u{0008}\u{0000}").unwrap().advance, 0.);
    assert_eq!(
        system.ink_bounds_simple("fixture", 24., "\u{0008}", false, true, true).unwrap(),
        [0; 4]
    );

    // Single-line rejection for \n and \r remains intact.
    assert!(system.position_simple("fixture", 24, "A\nB").is_err());
    assert!(system.measure_simple("fixture", 24., "A\rB").is_err());

    // layout_glyphs / TextService::layout and rasterize drop non-layout controls while preserving \n/\r/\t.
    let dirty_run = text_run("fixture", "A\u{0008}\n\u{0007}B\r", 256, 96, SIMPLE_TEXT_LAYOUT);
    let clean_run = text_run("fixture", "A\nB", 256, 96, SIMPLE_TEXT_LAYOUT);
    assert_eq!(
        system.layout_glyphs(&dirty_run).unwrap(),
        system.layout_glyphs(&clean_run).unwrap()
    );
    assert_eq!(
        TextService::layout(&mut system, &dirty_run).unwrap(),
        TextService::layout(&mut system, &clean_run).unwrap()
    );
    assert_eq!(
        system.rasterize(&dirty_run).unwrap(),
        system.rasterize(&clean_run).unwrap()
    );

    // Repeated layout calls stay deterministic and retain no control state.
    let again = system.position_simple("fixture", 24, dirty).unwrap();
    assert_eq!(again, clean_placed);
}

#[test]
fn precomputed_advances_use_native_pixels_and_enforce_the_face_size() {
    let text = TextSystem::default();
    let alias = "__font/1/pre";
    text.publish_font(ClientId(1), alias, minimal_precomputed_tft(24))
        .unwrap();
    let view = text.for_client(ClientId(1));
    assert_eq!(view.glyph_advances(alias, 24., 1).unwrap(), [2., 0.]);
    assert_eq!(view.glyph_advances(alias, 24., 2).unwrap(), [4., 0.]);
    assert!(view.glyph_advances(alias, 24., 0).is_err());
    assert!(view.glyph_advances(alias, 25., 2).is_err());
}

#[test]
fn precomputed_font_layout_and_position_simple_filter_control_chars() {
    let text = TextSystem::default();
    let alias = "__font/1/pre";
    text.publish_font(ClientId(1), alias, minimal_precomputed_tft(24))
        .unwrap();
    let view = text.for_client(ClientId(1));

    let dirty = "A\u{0008}\u{0000}\u{001b}\u{007f}B";
    let clean = "AB";

    assert_eq!(
        view.position_simple(alias, 24, dirty).unwrap(),
        view.position_simple(alias, 24, clean).unwrap()
    );
    assert_eq!(
        view.measure_simple(alias, 24., dirty).unwrap(),
        view.measure_simple(alias, 24., clean).unwrap()
    );
    assert!(view.position_simple(alias, 24, "\u{0008}").unwrap().is_empty());
    assert!(view.position_simple(alias, 24, "A\nB").is_err());

    let dirty_run = text_run(alias, "A\u{0008}\n\u{0007}B", 64, 64, UNWRAPPED_TEXT_LAYOUT);
    let clean_run = text_run(alias, "A\nB", 64, 64, UNWRAPPED_TEXT_LAYOUT);
    assert_eq!(
        view.layout_glyphs(&dirty_run).unwrap(),
        view.layout_glyphs(&clean_run).unwrap()
    );
    assert_eq!(
        view.rasterize(&dirty_run).unwrap(),
        view.rasterize(&clean_run).unwrap()
    );
}

#[test]
fn rich_layout_and_simple_layout_skip_control_chars_consistently() {
    let mut system = TextSystem::default();
    system.add_font("fixture", minimal_outline_font()).unwrap();

    let dirty = system
        .layout_rich(
            &RichText::plain("A\u{0008}\u{0000}B", TextStyle::new("fixture", 24.)),
            &LayoutOptions::default(),
        )
        .unwrap();
    let clean = system
        .layout_rich(
            &RichText::plain("AB", TextStyle::new("fixture", 24.)),
            &LayoutOptions::default(),
        )
        .unwrap();
    assert_eq!(dirty.glyphs.len(), 2);
    assert_eq!(dirty.glyphs.len(), clean.glyphs.len());
    assert_eq!(
        dirty.glyphs.iter().map(|g| g.position).collect::<Vec<_>>(),
        clean.glyphs.iter().map(|g| g.position).collect::<Vec<_>>()
    );
}

fn check_wrapped_placements(view: &TextSystem, font: &str) {
    use crysirror_core::service::TextMeasurement;
    let text = "A\tB\u{0008}\nAB";
    for [width, height] in [[256, 128], [4, 128], [256, 24]] {
        let run = text_run(font, text, width, height, SIMPLE_TEXT_LAYOUT);
        let glyphs = view.layout_glyphs(&run).unwrap();
        let placements = view
            .position_wrapped(font, 24, text, [width, height])
            .unwrap();
        assert_eq!(placements.len(), glyphs.len());
        let chars: String = placements.iter().map(|p| p.character).collect();
        assert_eq!(chars, if height == 24 { "AB" } else { "ABAB" });
        for (p, g) in placements.iter().zip(&glyphs) {
            assert_eq!(
                p.baseline.map(|v| (v * 64.).round() as i32),
                [g.x_26_6, g.y_26_6]
            );
        }
        assert_eq!(
            placements[1].baseline[1] > placements[0].baseline[1],
            width == 4
        );
    }
    assert!(view.position_wrapped(font, 24, text, [0, 24]).is_err());
}

#[test]
fn outline_wrapped_placements_follow_simple_layout() {
    let mut system = TextSystem::default();
    system.add_font("fixture", minimal_outline_font()).unwrap();
    check_wrapped_placements(&system, "fixture");
}

#[test]
fn precomputed_wrapped_placements_follow_simple_layout() {
    let text = TextSystem::default();
    let alias = "__font/1/pre";
    text.publish_font(ClientId(1), alias, minimal_precomputed_tft(24))
        .unwrap();
    check_wrapped_placements(&text.for_client(ClientId(1)), alias);
}
