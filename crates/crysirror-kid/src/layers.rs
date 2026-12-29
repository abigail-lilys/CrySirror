// SPDX-License-Identifier: MPL-2.0
//! The player's picture as the layer operations that `HostServices::submit_engine`
//! takes, in `crysirror_scene`'s notation.

use crate::player::{Asset, Draw, FONT, HEIGHT, Layer, WIDTH, cells};
use anyhow::Result;
use serde_json::{Value, json};

/// An uploaded image: its asset path and its size.
pub type Uploaded = (String, [u32; 2]);

/// Replaces the layers of the last call, whose number was `previous`, and returns
/// how many there are now. Layers take ids from `first` on.
///
/// `ascent` is the font's ascent at [`crate::player::FONT`].
pub fn operations(
    layers: &[Layer],
    first: u32,
    previous: u32,
    font: &str,
    ascent: f32,
    uploaded: &dyn Fn(&Asset) -> Result<Uploaded>,
) -> Result<(Value, u32)> {
    let mut out = Vec::new();
    let mut id = first;
    for (order, layer) in layers.iter().enumerate() {
        let opacity = (layer.opacity * 255.0) as u8;
        let group = |id: u32, opacity: u8| {
            json!({
                "id": id, "rect": [0, 0, WIDTH, HEIGHT], "order": [order, 0],
                "opacity": opacity, "paint": {"kind": "group"},
            })
        };
        let content = |parent: u32| {
            let mut out = Vec::new();
            for draw in &layer.draws {
                if let Some(mut spec) = spec(draw, font, ascent, uploaded)? {
                    let count = out.len() as u32 + 1;
                    spec["id"] = json!(parent + count);
                    spec["parent"] = json!(parent);
                    spec["order"] = json!([count, 0]);
                    out.push(spec);
                }
            }
            anyhow::Ok(out)
        };
        if opacity < 255 && layer.draws.len() > 1 {
            // A group would show each part through the others.
            let mut parts = content(0)?;
            parts.insert(0, group(0, 255));
            let mut whole = group(id, opacity);
            whole["paint"] =
                json!({"kind": "snapshot", "size": [WIDTH as u32, HEIGHT as u32], "layers": parts});
            out.push(whole);
            id += 1;
        } else {
            let parts = content(id)?;
            out.push(group(id, opacity));
            id += 1 + parts.len() as u32;
            out.extend(parts);
        }
    }
    let count = id - first;
    let mut out: Vec<_> = (out.into_iter())
        .map(|layer| json!({"op": "put", "layer": layer}))
        .collect();
    // A removed group takes its parts along, so they go before it.
    let unused = (count..previous).rev();
    out.extend(unused.map(|unused| json!({"op": "remove", "id": first + unused})));
    Ok((json!({"layers": out}), count))
}

/// The rectangle and paint of a draw, or nothing when it covers nothing.
fn spec(
    draw: &Draw,
    font: &str,
    ascent: f32,
    uploaded: &dyn Fn(&Asset) -> Result<Uploaded>,
) -> Result<Option<Value>> {
    Ok(match draw {
        Draw::Fill { rect, .. } if rect[2] <= 0.0 || rect[3] <= 0.0 => None,
        Draw::Fill {
            rect,
            color: [r, g, b, a],
        } => Some(json!({
            "rect": rect, "opacity": a, "paint": {"kind": "solid", "color": [r, g, b, 255]},
        })),
        Draw::Image {
            asset,
            source,
            target,
        } => {
            let (path, size) = uploaded(asset)?;
            inside(*source, *target, size.map(|size| size as f32)).map(|(uv, rect)| {
                json!({"rect": rect, "uv": uv, "paint": {"kind": "image", "asset": path}})
            })
        }
        Draw::Text {
            at: [x, y],
            size,
            color,
            text,
        } => {
            let mut x = *x;
            let glyphs: Vec<_> = text
                .chars()
                .map(|character| {
                    let width = size / 2.0 * cells(character) as f32;
                    let glyph = json!({
                        "character": character.to_string(), "baseline": [x, y + ascent * size / FONT],
                        "size": size, "cell_width": width.round() as u16, "color": color,
                    });
                    x += width;
                    glyph
                })
                .collect();
            Some(json!({"rect": [0, 0, WIDTH, HEIGHT], "paint": {
                "kind": "glyph_run", "font": font, "size": size, "color": color, "glyphs": glyphs,
            }}))
        }
    })
}

/// Cuts off what lies outside of the image, and returns the rest in parts of its size
/// (`left, top, right, bottom`) and on the screen.
fn inside(source: [f32; 4], target: [f32; 4], size: [f32; 2]) -> Option<([f32; 4], [f32; 4])> {
    let (mut uv, mut rect) = ([0.0; 4], target);
    for axis in 0..2 {
        let (start, length) = (source[axis], source[axis + 2]);
        let from = start.clamp(0.0, size[axis]);
        let to = (start + length).clamp(0.0, size[axis]);
        if to <= from {
            return None;
        }
        let scale = target[axis + 2] / length;
        rect[axis] = target[axis] + (from - start) * scale;
        rect[axis + 2] = (to - from) * scale;
        (uv[axis], uv[axis + 2]) = (from / size[axis], to / size[axis]);
    }
    (rect[2] > 0.0 && rect[3] > 0.0).then_some((uv, rect))
}
