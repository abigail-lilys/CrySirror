// SPDX-License-Identifier: MPL-2.0
//! The picture as the layer operations that `HostServices::submit_engine` takes, in
//! `crysirror_scene`'s notation.

use crate::{
    resources::Game,
    scene::{Asset, Blend, Filter, Layer, Paint},
};
use anyhow::Result;
use serde_json::{Value, json};

/// An uploaded image: its asset path and its size.
pub type Uploaded = (String, [u32; 2]);

/// What the layers are drawn with.
pub struct Tools<'a> {
    /// The size that the picture is drawn in.
    pub canvas: [f32; 2],
    pub font: &'a str,
    /// The font's ascent for characters of one pixel.
    pub ascent: f32,
    /// The images that are there.
    pub uploaded: &'a dyn Fn(&Asset) -> Option<Uploaded>,
    /// The letters' image, with its cells in order.
    pub letters: Option<(&'a Uploaded, &'a [u16])>,
}

/// Replaces the layers of the last call, whose number was `previous`, and returns how
/// many there are now. Layers take ids from `first` on.
pub fn operations(
    layers: &[Layer],
    first: u32,
    previous: u32,
    tools: &Tools,
) -> Result<(Value, u32)> {
    fitted_operations(layers, first, previous, tools, &[None; 128])
}

pub(crate) fn fitted_operations(
    layers: &[Layer],
    first: u32,
    previous: u32,
    tools: &Tools,
    advances: &[Option<f32>; 128],
) -> Result<(Value, u32)> {
    let specs = specs(layers, first, tools, advances);
    let count = specs.len() as u32;
    let mut out: Vec<_> = specs
        .into_iter()
        .map(|layer| json!({"op": "put", "layer": layer}))
        .collect();
    let unused = first + count..first + previous.max(count);
    out.extend(unused.map(|id| json!({"op": "remove", "id": id})));
    Ok((json!({"layers": out}), count))
}

/// Layers without parents, numbered from `first`.
fn specs(layers: &[Layer], first: u32, tools: &Tools, advances: &[Option<f32>; 128]) -> Vec<Value> {
    let mut out: Vec<Value> = Vec::new();
    for layer in layers {
        if let Some(mut spec) = spec(layer, tools, advances) {
            let count = out.len() as u32;
            spec["id"] = json!(first + count);
            spec["order"] = json!([count, 0]);
            out.push(spec);
        }
    }
    out
}

/// A layer whose picture is bent has nothing else done to it. The rest happens to what is
/// in it.
fn bent(layer: &Layer, tools: &Tools) -> Layer {
    let [width, height] = tools.canvas;
    let mut inside = Layer::new([0.0, 0.0, width, height], layer.paint.clone());
    inside.filter = Filter {
        bend: None,
        ..layer.filter.clone()
    };
    Layer {
        paint: Paint::Scene(vec![inside]),
        filter: Filter {
            bend: layer.filter.bend,
            ..Filter::default()
        },
        ..layer.clone()
    }
}

/// A layer, or nothing when it would show nothing.
fn spec(layer: &Layer, tools: &Tools, advances: &[Option<f32>; 128]) -> Option<Value> {
    let changed = Filter {
        bend: layer.filter.bend,
        ..Filter::default()
    };
    if layer.filter.bend.is_some() && layer.filter != changed {
        return spec(&bent(layer, tools), tools, advances);
    }
    let opacity = (layer.opacity.clamp(0.0, 1.0) * 255.0).round() as u8;
    let empty = layer.rect[2] <= 0.0 || layer.rect[3] <= 0.0;
    if opacity == 0 || empty {
        return None;
    }
    let mut spec = json!({"rect": layer.rect, "opacity": opacity});
    match &layer.paint {
        Paint::Fill([r, g, b]) => {
            spec["paint"] = json!({"kind": "solid", "color": [r, g, b, 255]});
        }
        Paint::Image { asset, part } => {
            let (path, size) = (tools.uploaded)(asset)?;
            let size = size.map(|size| size as f32);
            let (uv, rect) = inside(*part, layer.rect, layer.mirror, size)?;
            spec["rect"] = json!(rect);
            spec["uv"] = json!(uv);
            spec["paint"] = json!({"kind": "image", "asset": path});
        }
        Paint::Letters(letters) => {
            let (uploaded, cells) = tools.letters?;
            let size = uploaded.1.map(|size| size as f32);
            let glyphs = letters.iter().filter_map(|letter| {
                let index = cells.binary_search(&letter.cell).ok()?;
                let uv = Game::letter_part(index, size);
                Some(picture(&uploaded.0, letter.rect, uv, letter.color))
            });
            spec["paint"] = run(tools.font, glyphs.collect())?;
        }
        Paint::Flakes(flakes) => {
            let (path, _) = (tools.uploaded)(&Asset::Flake)?;
            let glyph = |([x, y, across, down], color): &crate::weather::Dot| {
                let rect = [x - across, y - down, across * 2.0, down * 2.0];
                picture(&path, rect, [0.0, 0.0, 1.0, 1.0], *color)
            };
            spec["paint"] = run(tools.font, flakes.iter().map(glyph).collect())?;
        }
        Paint::Text(glyphs) => {
            let glyph = |glyph: &crate::scene::Glyph| {
                let [x, y] = glyph.at;
                let mut cell = json!({
                    "character": glyph.character.to_string(),
                    "baseline": [x, y + tools.ascent * glyph.size],
                    "size": glyph.size, "color": glyph.color,
                    "cell_width": glyph.width.round().max(1.0) as u16,
                });
                // Fit wide outline glyphs without moving the script's
                // half-cell pen, line breaks or reveal boundaries.
                if let Some(Some(unit)) = advances.get(glyph.character as usize) {
                    let natural = unit * glyph.size;
                    if natural > glyph.width && glyph.width > 0. {
                        cell["horizontal_scale"] = json!(glyph.width / natural);
                    }
                }
                cell
            };
            spec["paint"] = run(tools.font, glyphs.iter().map(glyph).collect())?;
        }
        Paint::Scene(layers) => {
            // One group holds all, as a snapshot asks for.
            let mut parts = specs(layers, 1, tools, advances);
            for part in &mut parts {
                part["parent"] = json!(0);
            }
            let size = tools.canvas.map(|side| side as u32);
            let whole = json!([0, 0, size[0], size[1]]);
            parts.insert(
                0,
                json!({"id": 0, "rect": whole, "paint": {"kind": "group"}}),
            );
            spec["paint"] = json!({"kind": "snapshot", "size": size, "layers": parts});
        }
    }
    // The host takes only some of its blends inside of a snapshot, and these are of them.
    let kernel = |mode: &str| json!({"stored_byte": {"mode": mode}});
    let blend = match layer.blend {
        Blend::Normal => None,
        Blend::Add => Some(json!("add")),
        Blend::Screen => Some(json!("screen")),
        Blend::Multiply => Some(kernel("multiply")),
        Blend::Subtract => Some(kernel("subtract")),
        Blend::Difference => Some(kernel("difference")),
        Blend::Overlay => Some(kernel("overlay")),
        Blend::Exclude => Some(kernel("exclusion")),
    };
    if let Some(blend) = blend {
        spec["blend"] = blend;
    }
    let filter = &layer.filter;
    let mut change = serde_json::Map::new();
    if filter.multiply != [1.0; 3] {
        change.insert("multiply".into(), json!(filter.multiply));
    }
    if filter.add != [0.0; 3] {
        change.insert("add".into(), json!(filter.add));
    }
    if filter.grey > 0.0 {
        change.insert("mono".into(), json!(filter.grey.min(1.0)));
    }
    if filter.negative {
        change.insert("invert".into(), json!(1.0));
    }
    if let Some((pattern, progress, soft)) = &filter.pattern {
        let (path, _) = (tools.uploaded)(pattern)?;
        let mask = json!({
            "asset": path, "channel": "red",
            "coverage": {"progress": progress, "feather": soft},
        });
        change.insert("mask".into(), mask);
    }
    if let Some(bend) = filter.bend {
        change.insert("program".into(), bend.program(tools.canvas));
    }
    if !change.is_empty() {
        spec["filter"] = Value::Object(change);
    }
    if layer.turn.1 != 0.0 || layer.mirror != [false; 2] {
        place(&mut spec, layer)?;
    }
    Some(spec)
}

/// Turns and mirrors a layer. The host does both around one point and turns with the
/// clock.
fn place(spec: &mut Value, layer: &Layer) -> Option<()> {
    let mut rect: [f32; 4] = serde_json::from_value(spec["rect"].clone()).ok()?;
    let (mut point, degrees) = layer.turn;
    let mut scale = [1.0, 1.0];
    for axis in 0..2 {
        if degrees == 0.0 {
            point[axis] = rect[axis] + rect[axis + 2] / 2.0;
        }
        if layer.mirror[axis] {
            // From the other side of the point it lands where it was.
            rect[axis] = 2.0 * point[axis] - rect[axis] - rect[axis + 2];
            scale[axis] = -1.0;
        }
    }
    spec["rect"] = json!(rect);
    spec["transform"] = json!({
        "rotate": -degrees.to_radians(), "scale_x": scale[0], "scale_y": scale[1],
        "pivot_x": point[0] - rect[0], "pivot_y": point[1] - rect[1],
    });
    Some(())
}

/// A picture in the place of a character.
fn picture(path: &str, rect: [f32; 4], uv: [f32; 4], color: [u8; 4]) -> Value {
    json!({
        "character": " ", "baseline": [rect[0], rect[1] + rect[3]],
        "image": {"asset": path, "rect": rect, "uv": uv, "tint": color},
    })
}

fn run(font: &str, glyphs: Vec<Value>) -> Option<Value> {
    let run = json!({"kind": "glyph_run", "font": font, "size": 24, "glyphs": glyphs});
    (!glyphs.is_empty()).then_some(run)
}

/// Cuts off what lies outside of the image, and returns the rest in parts of its size
/// (`left, top, right, bottom`) and on the screen, where a mirrored one has its other side.
fn inside(
    source: [f32; 4],
    target: [f32; 4],
    mirror: [bool; 2],
    size: [f32; 2],
) -> Option<([f32; 4], [f32; 4])> {
    let (mut uv, mut rect) = ([0.0; 4], target);
    for axis in 0..2 {
        let (start, length) = (source[axis], source[axis + 2]);
        if length <= 0.0 {
            return None;
        }
        let from = start.clamp(0.0, size[axis]);
        let to = (start + length).clamp(0.0, size[axis]);
        if to <= from {
            return None;
        }
        let scale = target[axis + 2] / length;
        let before = if mirror[axis] {
            start + length - to
        } else {
            from - start
        };
        rect[axis] = target[axis] + before * scale;
        rect[axis + 2] = (to - from) * scale;
        (uv[axis], uv[axis + 2]) = (from / size[axis], to / size[axis]);
    }
    (rect[2] > 0.0 && rect[3] > 0.0).then_some((uv, rect))
}
