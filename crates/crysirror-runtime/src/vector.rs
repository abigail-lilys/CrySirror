// Copyright (c) 2026 CrySirror contributors.
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. A copy is available at https://mozilla.org/MPL/2.0/.
//! Device-free vector authoring/bounds facade. Raster work is submitted through
//! ImageMetadata's shared image worker, never composed privately by a VM.
pub use crysirror_image::vector::{PathCommand, VectorPath};
pub use crysirror_image::vector_geometry::*;

/// Resolve EMF+ DrawString with the same client fonts and
/// layout service as normal drawing. Files never select a system font path.
pub fn load_recording(
    bytes: Vec<u8>,
    fonts: Option<&dyn crysirror_core::service::FontLibrary>,
    fallback: &str,
) -> anyhow::Result<crysirror_image::vector_record::Recording> {
    use anyhow::{Context, ensure};
    use crysirror_core::service::{ShapeDirection, ShapeRequest};
    use crysirror_image::vector_record::{MetafileOutlines, Recording};
    use crysirror_text::outline_layout::{self, Style, Wrap};

    Recording::load_with_layout(bytes, &|request| {
        let lib = fonts.context("font library required for metafile text")?;
        ensure!((1.0..=512.0).contains(&request.em), "metafile text size");
        let font = lib
            .resolve(&request.family)?
            .map(|info| info.alias)
            .unwrap_or_else(|| fallback.to_owned());
        let style = lib.face_style(&font)?;
        let italic = request.style & 2 != 0 && !style.as_ref().is_some_and(|s| s.italic);
        let bold = request.style & 1 != 0 && !style.as_ref().is_some_and(|s| s.weight >= 600);
        let [x, y, width, height] = request.bounds;
        let shear = if italic { 0.21 } else { 0. };
        let embolden = if bold { request.em / 24. } else { 0. };
        if let Some(driver) = request.driver {
            let mut pen = driver.positions[0];
            let mut commands = vec![];
            for (index, value) in driver.values.iter().copied().enumerate() {
                let id = if driver.cmap {
                    lib.glyph_id(
                        &font,
                        char::from_u32(u32::from(value)).context("driver string character")?,
                    )?
                } else {
                    u32::from(value)
                };
                if !driver.realized {
                    pen = driver.positions[index];
                }
                let mut glyph = lib.glyph_outline(&font, request.em, id, &[])?;
                ensure!(
                    commands.len() + glyph.len() <= 262144,
                    "driver string command limit"
                );
                map_commands(&mut glyph, |[x, y]| {
                    let p = transform_point(driver.matrix, [x - shear * y, y]);
                    [p[0] + pen[0], p[1] + pen[1]]
                });
                commands.extend(glyph);
                if driver.realized && index + 1 < driver.values.len() {
                    let advance = lib.glyph_advances(&font, request.em, id)?;
                    let axis = usize::from(request.vertical);
                    pen[axis] += advance[axis];
                }
            }
            return Ok(MetafileOutlines {
                commands,
                origin: [0.; 2],
                embolden,
            });
        }
        if request.vertical {
            return vertical_text(lib, font, request, shear, embolden);
        }
        let mut run = outline_layout::layout(
            lib,
            ShapeRequest {
                font,
                size: request.em,
                text: request.text,
                direction: if request.rtl {
                    ShapeDirection::RightToLeft
                } else {
                    ShapeDirection::LeftToRight
                },
                variations: vec![],
                features: vec![],
            },
            Style {
                wrap: if request.no_wrap || width <= 0. {
                    Wrap::None
                } else {
                    Wrap::Word
                },
                width,
                spacing: 1.,
                line_spacing: 1.,
                shear,
                underline: request.style & 4 != 0,
                strikeout: request.style & 8 != 0,
            },
        )?;
        let line_height = run.line_height * run.lines.len() as f32;
        let mut start = 0;
        for (&end, &advance) in run.ends.iter().zip(&run.lines) {
            let dx = align(
                request.alignment[0],
                width - advance - request.em / 3.,
                request.rtl,
            );
            map_commands(&mut run.commands[start..end], |[x, y]| [x + dx, y]);
            start = end;
        }
        Ok(MetafileOutlines {
            origin: [
                x + request.em / 6.,
                y + run.ascent + align(request.alignment[1], height - line_height, false),
            ],
            embolden,
            commands: run.commands,
        })
    })
}

fn align(mode: u32, room: f32, reverse: bool) -> f32 {
    let factor = match mode {
        1 => 0.5,
        2 => 1.,
        _ => 0.,
    };
    room * if reverse { 1. - factor } else { factor }
}
fn map_commands(cmds: &mut [PathCommand], map: impl Fn([f32; 2]) -> [f32; 2]) {
    use PathCommand::*;
    for cmd in cmds {
        match cmd {
            Move { to } | Line { to } => *to = map(*to),
            Quad { control, to } => {
                *control = map(*control);
                *to = map(*to);
            }
            Cubic {
                control1,
                control2,
                to,
            } => {
                *control1 = map(*control1);
                *control2 = map(*control2);
                *to = map(*to);
            }
            Close => {}
        }
    }
}

fn vertical_text(
    lib: &dyn crysirror_core::service::FontLibrary,
    font: String,
    request: crysirror_image::vector_record::MetafileText,
    shear: f32,
    embolden: f32,
) -> anyhow::Result<crysirror_image::vector_record::MetafileOutlines> {
    use anyhow::ensure;
    use crysirror_core::service::{ShapeDirection, ShapeRequest};
    let [x, y, w, h] = request.bounds;
    let em = request.em;
    let mut shape = ShapeRequest {
        font,
        size: em,
        text: String::new(),
        direction: ShapeDirection::TopToBottom,
        variations: vec![],
        features: vec![(*b"vert", 1)],
    };
    let mut columns = Vec::new();
    for line in request.text.split('\n') {
        shape.text = line.trim_end_matches('\r').into();
        let glyphs = lib.shape(&shape)?;
        let mut advance = 0.;
        let mut start = 0;
        for (index, g) in glyphs.iter().enumerate() {
            let step = g.y_advance.abs();
            if !request.no_wrap
                && h > 0.
                && advance > 0.
                && advance + step > h
                && g.cluster as usize > start
            {
                let end = g.cluster as usize;
                ensure!(
                    end <= shape.text.len() && shape.text.is_char_boundary(end),
                    "vertical cluster"
                );
                columns.push(shape.text[start..end].to_owned());
                start = end;
                advance = 0.;
            }
            advance += step;
            ensure!(
                index < 262144 && columns.len() < 4096,
                "vertical layout budget"
            );
        }
        columns.push(shape.text[start..].to_owned());
        ensure!(columns.len() <= 4096, "vertical layout budget");
    }
    let mut commands = vec![];
    let count = columns.len();
    let x0 = x + align(request.alignment[1], w - em * count as f32, request.rtl);
    for (i, column) in columns.into_iter().enumerate() {
        shape.text = column;
        let glyphs = lib.shape(&shape)?;
        let advance = glyphs.iter().map(|g| g.y_advance.abs()).sum::<f32>();
        let index = if request.rtl { count - 1 - i } else { i };
        let dx = x0 + (index as f32 + 0.5) * em;
        let dy = y + align(request.alignment[0], h - advance, false);
        let mut pen = [dx, dy];
        for g in glyphs {
            let mut outline = lib.glyph_outline(&shape.font, em, g.glyph_id, &[])?;
            map_commands(&mut outline, |[x, y]| {
                [pen[0] + g.x_offset + x - shear * y, pen[1] - g.y_offset + y]
            });
            ensure!(
                commands.len() + outline.len() <= 262144,
                "vertical path budget"
            );
            commands.extend(outline);
            pen[0] += g.x_advance;
            pen[1] -= g.y_advance;
        }
        for (flag, offset) in [(4, 0.48), (8, 0.)] {
            if request.style & flag != 0 && advance > 0. {
                commands.extend(gdi_rectangle([
                    dx + offset * em,
                    dy,
                    (em / 16.).max(1.),
                    advance,
                ]));
            }
        }
        ensure!(commands.len() <= 262144, "vertical path budget");
    }
    Ok(crysirror_image::vector_record::MetafileOutlines {
        commands,
        origin: [0.; 2],
        embolden,
    })
}
