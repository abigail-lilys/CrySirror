// SPDX-License-Identifier: MPL-2.0
//! Small, independently constructed files with no author-saved preview.
use super::*;

fn sized(data: &[u8]) -> Vec<u8> {
    let mut block = (data.len() as u32).to_be_bytes().to_vec();
    block.extend(data);
    block
}
fn tag(key: &[u8; 4], data: &[u8]) -> Vec<u8> {
    let mut out = b"8BIM".to_vec();
    out.extend(key);
    out.extend(sized(data));
    out
}
fn single(layer_tag: Vec<u8>, resources: Vec<u8>) -> Result<Document> {
    let mut file = tests::fixture()[..30].to_vec();
    file.extend([0; 4]);
    let mut layer = vec![0, 1];
    layer.extend([0; 18]);
    layer.extend(b"8BIMnorm");
    layer.extend([255, 0, 0, 0]);
    let mut extra = vec![0; 12];
    extra.extend(layer_tag);
    layer.extend(sized(&extra));
    let mut section = sized(&layer);
    section.extend([0; 4]);
    section.extend(resources);
    file.extend(sized(&section));
    Document::parse(file)
}
fn obj(items: &[(&str, Vec<u8>)]) -> Vec<u8> {
    let mut out = vec![0; 8];
    out.extend(b"null");
    out.extend((items.len() as u32).to_be_bytes());
    for (key, value) in items {
        out.extend(sized(key.as_bytes()));
        out.extend(value);
    }
    out
}
fn typed(kind: &[u8; 4], data: impl AsRef<[u8]>) -> Vec<u8> {
    [kind.as_slice(), data.as_ref()].concat()
}
fn id() -> Vec<u8> {
    typed(b"TEXT", [0, 0, 0, 1, 0, b'X'])
}
fn long(x: i32) -> Vec<u8> {
    typed(b"long", x.to_be_bytes())
}
fn descriptor_body(items: &[(&str, Vec<u8>)]) -> Vec<u8> {
    typed(&16u32.to_be_bytes(), obj(items))
}

#[test]
fn embedded_object_reprojects_nested_psd_and_preserves_cached_pixels() -> Result<()> {
    let mut nested = tests::fixture();
    let at = nested.len() - 24;
    nested[at..at + 8].copy_from_slice(&[1, 2, 3, 4, 5, 6, 7, 8]);
    let mut link = b"liFD".to_vec();
    link.extend([0, 0, 0, 1, 1, b'X']);
    link.extend([0; 4]);
    link.extend(b"8BPS8BIM");
    link.extend((nested.len() as u64).to_be_bytes());
    link.push(0);
    link.extend(nested);
    let mut links = (link.len() as u64).to_be_bytes().to_vec();
    links.extend(link);
    let mut list = 8u32.to_be_bytes().to_vec();
    for n in [4f64, 0., 0., 0., 0., 2., 4., 2.] {
        list.extend(typed(b"doub", n.to_be_bytes()))
    }
    let mut body = b"soLD".to_vec();
    body.extend(5u32.to_be_bytes());
    body.extend(descriptor_body(&[
        ("Idnt", id()),
        ("Trnf", typed(b"VlLs", list)),
    ]));
    let doc = single(tag(b"SoLd", &body), tag(b"lnk2", &links))?;
    let all = doc.composite_region([0, 0, 4, 2])?.unwrap();
    assert_eq!(
        all.iter().step_by(4).copied().collect::<Vec<_>>(),
        [4, 3, 2, 1, 8, 7, 6, 5]
    );
    assert_eq!(doc.composite_region([1, 1, 2, 1])?.unwrap(), all[20..28]);
    let missing = single(tag(b"SoLd", &body), vec![])?;
    assert!(missing.layer_rgba(0, ImageMode::Image).is_err());
    let mut cached = Document::parse(tests::fixture())?;
    layer_info(&mut cached.layers[0], b"SoLd", &body)?;
    assert_eq!(cached.layer_rgba(0, ImageMode::Image)?.1[0], 10);
    Ok(())
}

fn pattern_record() -> Vec<u8> {
    let mut data = Vec::new();
    for n in [1u32, 3, 0, 0] {
        data.extend(n.to_be_bytes())
    }
    data.extend([1, b'X']);
    data.extend(3u32.to_be_bytes());
    let rect = [0u32, 0, 1, 2]
        .into_iter()
        .flat_map(u32::to_be_bytes)
        .collect::<Vec<_>>();
    let mut channels = rect.clone();
    channels.extend(3u32.to_be_bytes());
    for pixels in [[255, 0], [0, 0], [0, 255], [255, 128]] {
        channels.extend(1u32.to_be_bytes());
        let mut plane = 8u32.to_be_bytes().to_vec();
        plane.extend(&rect);
        plane.extend([0, 8, 0]);
        plane.extend(pixels);
        channels.extend(sized(&plane));
    }
    channels.extend([0; 4]);
    data.extend(sized(&channels));
    tag(b"Pat3", &sized(&data))
}

#[test]
fn tiled_pattern_fill_obeys_phase_alpha_and_crop() -> Result<()> {
    let body = descriptor_body(&[
        ("Ptrn", typed(b"Objc", obj(&[("Idnt", id())]))),
        ("phase", typed(b"Objc", obj(&[("Hrzn", long(1))]))),
    ]);
    let doc = single(tag(b"PtFl", &body), pattern_record())?;
    let row = doc.composite_region([0, 0, 4, 1])?.unwrap();
    assert_eq!(row, [0, 0, 255, 128, 255, 0, 0, 255].repeat(2));
    assert_eq!(doc.composite_region([1, 1, 2, 1])?.unwrap(), row[4..12]);
    assert!(
        single(tag(b"PtFl", &body), vec![])?
            .composite_region([0, 0, 1, 1])
            .is_err()
    );
    Ok(())
}

#[test]
fn overlay_and_bevel_retain_the_layer_mask() -> Result<()> {
    let mut doc = Document::parse(tests::fixture())?;
    doc.merged = None;
    let mut resources = doc.bytes.to_vec();
    let offset = resources.len();
    let pattern = pattern_record();
    resources.extend(&pattern[12..]);
    doc.bytes = resources.into();
    doc.embedded.index(b"Pat3", &pattern[12..], offset);
    let layer = &mut doc.layers[0];
    layer.opacity = 255;
    layer.blend_mode = BlendMode::Normal;
    let overlay = typed(
        b"Objc",
        obj(&[("Ptrn", typed(b"Objc", obj(&[("Idnt", id())])))]),
    );
    let body = typed(&[0; 4], descriptor_body(&[("patternFill", overlay)]));
    layer_info(layer, b"lfx2", &body)?;
    let row = doc.composite_region([0, 0, 4, 1])?.unwrap();
    assert_eq!(row[4..12], [255, 0, 0, 255, 0, 0, 0, 0]);

    let mut shades = vec![];
    for angle in [0, 180] {
        let bevel = typed(
            b"Objc",
            obj(&[
                ("blur", long(1)),
                ("uglg", typed(b"bool", [0])),
                ("lagl", long(angle)),
                ("Lald", long(0)),
            ]),
        );
        let fx = typed(&[0; 4], descriptor_body(&[("ebbl", bevel)]));
        layer_info(&mut doc.layers[0], b"lfx2", &fx)?;
        let row = doc.composite_region([0, 1, 4, 1])?.unwrap();
        assert_eq!(row[7], 128);
        assert_eq!(row[11], 64);
        assert_eq!(doc.composite_region([1, 1, 1, 1])?.unwrap(), row[4..8]);
        shades.push(row[4]);
    }
    assert!(shades[0] < 30 && shades[1] > 30, "{shades:?}");
    Ok(())
}

#[test]
fn descriptor_brightness_takes_precedence_over_legacy() -> Result<()> {
    let mut doc = Document::parse(tests::fixture())?;
    doc.merged = None;
    let mut adjustment = doc.layers[0].clone();
    adjustment.mask.present = false;
    adjustment.opacity = 255;
    adjustment.blend_mode = BlendMode::Normal;
    let body = descriptor_body(&[("Brgh", long(100)), ("Cntr", long(0))]);
    layer_info(&mut adjustment, b"CgEd", &body)?;
    layer_info(&mut adjustment, b"brit", &[0; 4])?;
    doc.layers.push(adjustment);
    let pixel = doc.composite_region([1, 0, 1, 1])?.unwrap();
    assert!(pixel[0] > 10 && pixel[1] > 50 && pixel[2] > 90);
    assert_eq!(pixel[3], 200);
    Ok(())
}

#[test]
fn legacy_outer_bevel_reaches_beyond_source_and_respects_crop() -> Result<()> {
    let mut doc = Document::parse(tests::fixture())?;
    doc.merged = None;
    let layer = &mut doc.layers[0];
    layer.opacity = 255;
    layer.blend_mode = BlendMode::Normal;
    let mut record = vec![0; 4];
    for n in [180i32, 100, 2] {
        record.extend((n << 16).to_be_bytes());
    }
    record.extend(b"8BIMscrn8BIMmul ");
    record.extend([0, 0, 255, 255, 255, 255, 255, 255, 0, 0]);
    record.extend([0; 10]);
    record.extend([1, 255, 255, 1, 0, 0]);
    let body = typed(&[0, 0, 0, 1], tag(b"bevl", &record));
    layer_info(layer, b"lrFX", &body)?;
    let row = doc.composite_region([0, 0, 4, 1])?.unwrap();
    assert!(row[3] > 0 && row[0] > 0);
    assert_eq!(doc.composite_region([0, 0, 1, 1])?.unwrap(), row[..4]);
    Ok(())
}

#[test]
fn gradient_fill_is_positioned_before_cropping() -> Result<()> {
    let mut stops = 2u32.to_be_bytes().to_vec();
    for (loc, v) in [(0, 0), (4096, 255)] {
        let rgb = obj(&[
            ("Rd  ", long(v)),
            ("Grn ", long(0)),
            ("Bl  ", long(255 - v)),
        ]);
        stops.extend(typed(
            b"Objc",
            obj(&[("Clr ", typed(b"Objc", rgb)), ("Lctn", long(loc))]),
        ));
    }
    let gradient = typed(b"Objc", obj(&[("Clrs", typed(b"VlLs", stops))]));
    let doc = single(
        tag(b"GdFl", &descriptor_body(&[("Grad", gradient.clone())])),
        vec![],
    )?;
    let row = doc.composite_region([0, 0, 4, 1])?.unwrap();
    assert_eq!(row[0..4], [32, 0, 223, 255]);
    let dither = single(
        tag(
            b"GdFl",
            &descriptor_body(&[("Grad", gradient), ("Dthr", typed(b"bool", [1]))]),
        ),
        vec![],
    )?;
    let whole = dither.composite_region([0, 0, 4, 2])?.unwrap();
    assert_ne!(whole[..16], row);
    assert_eq!(
        dither.composite_region([1, 1, 2, 1])?.unwrap(),
        whole[20..28]
    );
    assert_eq!(
        doc.composite_region([3, 1, 1, 1])?.unwrap(),
        [223, 0, 32, 255]
    );
    Ok(())
}

#[test]
fn embedded_icc_lookup_uses_profile_without_external_file() -> Result<()> {
    let icc = moxcms::ColorProfile::new_adobe_rgb().encode().unwrap();
    let mut bytes = 1u16.to_be_bytes().to_vec();
    bytes.extend(descriptor_body(&[("profile", typed(b"tdta", sized(&icc)))]));
    let op = adjust::Adjustment::parse(b"clrL", &bytes)?.unwrap();
    assert!(matches!(op, adjust::Adjustment::Lookup(_)));
    Ok(())
}

fn placed_external(name: &str, extras: Vec<(&str, Vec<u8>)>) -> Result<Document> {
    placed_with_tags(name, extras, vec![])
}

fn placed_with_tags(
    name: &str,
    extras: Vec<(&str, Vec<u8>)>,
    mut tags: Vec<u8>,
) -> Result<Document> {
    let mut link = b"liFE".to_vec();
    link.extend([0, 0, 0, 3, 1, b'X']);
    link.extend((name.encode_utf16().count() as u32).to_be_bytes());
    link.extend(name.encode_utf16().flat_map(u16::to_be_bytes));
    link.extend(b"PNG 8BIM");
    link.extend([0; 9]);
    link.extend(descriptor_body(&[]));
    link.extend([0; 8]);
    let mut data = (link.len() as u64).to_be_bytes().to_vec();
    data.extend(link);
    let mut corners = 8u32.to_be_bytes().to_vec();
    for n in [0f64, 0., 4., 0., 4., 2., 0., 2.] {
        corners.extend(typed(b"doub", n.to_be_bytes()));
    }
    let mut fields = vec![("Idnt", id()), ("Trnf", typed(b"VlLs", corners))];
    fields.extend(extras);
    let mut body = b"soLD".to_vec();
    body.extend(5u32.to_be_bytes());
    body.extend(descriptor_body(&fields));
    tags.extend(tag(b"SoLd", &body));
    single(tags, tag(b"lnkE", &data))
}
#[test]
fn linked_filters_are_scoped_and_cropped_after_processing() -> Result<()> {
    for bad in [
        "../image.png",
        "/Users/name/img.png",
        "file://bad",
        "C:\\bad",
        "x/../bad",
    ] {
        let mut doc = placed_external(bad, vec![])?;
        doc.bind_linked_assets(|_, _| panic!("resolved unsafe link"));
        assert!(doc.layer_rgba(0, ImageMode::Image).is_err());
    }
    let mut list = 2u32.to_be_bytes().to_vec();
    list.extend(typed(
        b"Objc",
        obj(&[("filterID", long(-1)), ("enab", typed(b"bool", [0]))]),
    ));
    list.extend(typed(
        b"Objc",
        obj(&[
            ("filterID", long(1299407648)),
            ("Fltr", typed(b"Objc", obj(&[("ClSz", long(2))]))),
        ]),
    ));
    let fx = typed(b"Objc", obj(&[("filterFXList", typed(b"VlLs", list))]));
    let mut doc = placed_external("art/tile.png", vec![("filterFX", fx)])?;
    let pixels = [
        255, 0, 0, 255, 0, 0, 255, 255, 0, 255, 0, 255, 0, 255, 0, 255,
    ]
    .repeat(2);
    doc.bind_linked_assets(|name, _| {
        assert_eq!(name, "art/tile.png");
        Some(crate::encode_png_pixels(4, 2, &pixels).unwrap())
    });
    let row = doc.composite_region([1, 1, 2, 1])?.unwrap();
    assert_eq!(row, [128, 0, 128, 255, 0, 255, 0, 255]);
    Ok(())
}
#[test]
fn smart_object_mesh_decodes_object_arrays_and_moves_pixels() -> Result<()> {
    let axis = |horizontal: bool| {
        let mut data = b"#Pxl".to_vec();
        data.extend(16u32.to_be_bytes());
        for i in 0..16 {
            let v = if horizontal {
                4. * (i % 4) as f64 / 3. + 1.
            } else {
                2. * (i / 4) as f64 / 3.
            };
            data.extend(v.to_be_bytes())
        }
        typed(b"UnFl", data)
    };
    let mesh = typed(
        b"ObAr",
        descriptor_body(&[("Hrzn", axis(true)), ("Vrtc", axis(false))]),
    );
    let env = typed(b"Objc", obj(&[("meshPoints", mesh)]));
    let bounds = typed(
        b"Objc",
        obj(&[
            ("Left", long(0)),
            ("Top ", long(0)),
            ("Rght", long(4)),
            ("Btom", long(2)),
        ]),
    );
    let warp = typed(
        b"Objc",
        obj(&[("bounds", bounds), ("customEnvelopeWarp", env)]),
    );
    let mut doc = placed_external("tile.png", vec![("warp", warp)])?;
    doc.bind_linked_assets(|_, _| {
        Some(crate::encode_png_pixels(4, 2, &[1, 2, 3, 255].repeat(8)).unwrap())
    });
    assert_eq!(
        doc.composite_region([0, 0, 2, 1])?.unwrap(),
        [0, 0, 0, 0, 1, 2, 3, 255]
    );
    Ok(())
}

#[test]
fn linked_svg_uses_document_viewbox() -> Result<()> {
    let mut doc = placed_external("tile.svg", vec![])?;
    doc.bind_linked_assets(|_,_|Some(br##"<svg viewBox="10 0 8 4"><rect x="10" y="0" width="4" height="4" fill="#ff0000"/></svg>"##.to_vec()));
    assert_eq!(
        doc.composite_region([1, 0, 2, 1])?.unwrap(),
        [255, 0, 0, 255, 0, 0, 0, 0]
    );
    Ok(())
}

#[test]
fn pdf_compatible_illustrator_selects_page_and_keeps_transparency() -> Result<()> {
    use std::fmt::Write;
    let mut pdf = String::from("%PDF-1.4\n");
    let mut table = String::from("xref\n0 6\n0000000000 65535 f \n");
    let ops = "1 0 0 rg 0 0 20 20 re f\n";
    let stream = format!("/Length {} >>\nstream\n{ops}endstream", ops.len());
    for (i, body) in [
        "/Type /Catalog /Pages 2 0 R >>",
        "/Type /Pages /Count 2 /Kids [3 0 R 4 0 R] /MediaBox [0 0 40 20] /Resources << >> >>",
        "/Type /Page /Parent 2 0 R >>",
        "/Type /Page /Parent 2 0 R /Contents 5 0 R >>",
        &stream,
    ]
    .iter()
    .enumerate()
    {
        writeln!(table, "{:010} 00000 n ", pdf.len())?;
        writeln!(pdf, "{} 0 obj\n<< {body}\nendobj", i + 1)?;
    }
    let offset = pdf.len();
    writeln!(
        pdf,
        "{table}trailer\n<< /Root 1 0 R /Size 6 >>\nstartxref\n{offset}\n%%EOF"
    )?;
    let mut doc = placed_external("shape.ai", vec![("PgNm", long(2))])?;
    doc.bind_linked_assets(|_, _| Some(pdf.clone().into_bytes()));
    assert_eq!(
        doc.layer_rgba(0, ImageMode::Image)?.1,
        [255, 0, 0, 255, 255, 0, 0, 255, 0, 0, 0, 0, 0, 0, 0, 0].repeat(2)
    );
    assert!(smart::artwork::pdf(pdf.as_bytes(), 2, [4, 2], &mut 100).is_err());
    Ok(())
}

#[test]
fn smart_filter_coverage_clips_extra_and_honors_disable() -> Result<()> {
    let mut body = [0u32, 0, 2, 4, 8, 3, 0, 0, 0, 0, 0]
        .into_iter()
        .flat_map(u32::to_be_bytes)
        .collect::<Vec<_>>();
    let mut record = vec![1, b'X', 0, 0, 0, 1];
    record.extend((body.len() as u64).to_be_bytes());
    record.append(&mut body);
    record.push(1);
    // A single PackBits row at document (1,0) with partial coverage.
    record.extend([0u32, 1, 1, 3].into_iter().flat_map(u32::to_be_bytes));
    record.extend(7u64.to_be_bytes());
    record.extend([0, 1, 0, 3, 1, 255, 128]);
    let mut bytes = 3u32.to_be_bytes().to_vec();
    bytes.extend((record.len() as u64).to_be_bytes());
    bytes.extend(record);
    bytes.resize(bytes.len().next_multiple_of(4), 0);
    let pixels = [
        0, 0, 0, 255, 255, 255, 255, 255, 0, 0, 0, 255, 255, 255, 255, 255,
    ]
    .repeat(2);
    for (enabled, white, expected) in [
        (1, 0, [0, 128, 64, 255, 0, 255, 0, 255]),
        (1, 1, [128, 128, 64, 128, 128, 128, 128, 128]),
        (0, 0, [128; 8]),
    ] {
        let mut list = 1u32.to_be_bytes().to_vec();
        list.extend(typed(b"Objc", obj(&[("filterID", long(1098281575))])));
        let fx = typed(
            b"Objc",
            obj(&[
                ("filterFXList", typed(b"VlLs", list)),
                ("filterMaskEnable", typed(b"bool", [enabled])),
                ("filterMaskExtendWithWhite", typed(b"bool", [white])),
            ]),
        );
        let mut doc = placed_with_tags("s.png", vec![("filterFX", fx)], tag(b"FEid", &bytes))?;
        doc.bind_linked_assets(|_, _| Some(crate::encode_png_pixels(4, 2, &pixels).unwrap()));
        let result = doc.layer_rgba(0, ImageMode::Image)?.1;
        assert_eq!(
            result.iter().step_by(4).copied().collect::<Vec<_>>(),
            expected
        );
    }
    Ok(())
}

#[test]
fn legacy_ai_paths_flip_y_and_skip_prolog() -> Result<()> {
    let mut doc = placed_external("drawing.ai", vec![])?;
    let ai=b"%!PS-Adobe-3.0 EPSF-3.0\r%%BoundingBox: 10 10 50 30\r%%BeginProlog\r10 10 40 20 rectfill\r%%EndProlog\r0 1 1 0 k\r10 20 m 30 20 l 30 30 L 10 30 l f\r0 0 1 Xa 30 10 20 10 rectfill\r";
    doc.bind_linked_assets(|_, _| Some(ai.to_vec()));
    assert_eq!(
        doc.layer_rgba(0, ImageMode::Image)?.1,
        [
            255, 0, 0, 255, 255, 0, 0, 255, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
            255, 255, 0, 0, 255, 255
        ]
    );
    assert!(
        smart::artwork::illustrator(
            b"%!PS\n%%BoundingBox: 0 0 2 2\n(unbound) run",
            [4, 2],
            &mut 100
        )
        .is_err()
    );
    Ok(())
}
