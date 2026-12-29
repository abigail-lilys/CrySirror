// SPDX-License-Identifier: MPL-2.0
//! A frame's list as layers in `crysirror_scene`'s notation, which
//! `HostServices::submit_engine` takes.
//!
//! Neighbors with the same picture become the triangles of one layer. Masked parts and
//! pictures of the screen are trees of such layers that the compositor keeps apart.

use crate::{
    bend::Bend,
    draw::{Draw, Mask, Paint, SCREEN, Texture, WHITE},
    geometry::{Affine, Rect, Vec2, rect, vec2},
};
use anyhow::Result;
use serde_json::{Value, json};
use std::sync::Arc;

/// Asset path and size of a picture.
pub type Uploaded = (String, Vec2);
/// Where to find pictures; one that is not there is left out.
pub type Pictures<'a> = &'a dyn Fn(&Texture) -> Option<Uploaded>;

/// The layers that were submitted last, to submit only those that change.
#[derive(Default)]
pub struct Layers {
    shown: Vec<(Vec<Draw>, Value)>,
}

#[derive(Clone, Copy)]
struct Corner {
    at: Vec2,
    source: Vec2,
    opacity: f32,
}

impl Layers {
    /// What to submit for a frame, if anything. Layers take ids from `first` on.
    pub fn update(
        &mut self,
        draws: &[Draw],
        first: u32,
        pictures: Pictures,
    ) -> Result<Option<Value>> {
        let mut operations = Vec::new();
        let mut count = 0;
        for run in runs(draws) {
            let old = self.shown.get(count);
            // The size of a movie may have become known.
            let fixed = !matches!(run[0].texture(), Some(Texture::Movie(_)));
            if fixed && old.is_some_and(|(old, _)| old == run) {
                count += 1;
                continue;
            }
            let Some(layer) = layer(run, vec2(0.0, 0.0), pictures) else {
                continue;
            };
            if old.is_none_or(|(_, old)| *old != layer) {
                let mut put = layer.clone();
                put["id"] = json!(first + count as u32);
                put["order"] = json!([count, 0]);
                operations.push(json!({"op": "put", "layer": put}));
            }
            let new = (run.to_vec(), layer);
            match self.shown.get_mut(count) {
                Some(old) => *old = new,
                None => self.shown.push(new),
            }
            count += 1;
        }
        for id in count..self.shown.len() {
            operations.push(json!({"op": "remove", "id": first + id as u32}));
        }
        self.shown.truncate(count);
        Ok((!operations.is_empty()).then(|| json!({"layers": operations})))
    }
}

/// Whether it takes a layer of its own.
fn alone(draw: &Draw) -> bool {
    draw.mask.is_some()
        || matches!(
            draw.texture(),
            Some(Texture::Movie(_) | Texture::Screen(_) | Texture::Bent(..))
        )
}

fn runs(draws: &[Draw]) -> impl Iterator<Item = &[Draw]> {
    draws.chunk_by(|a, b| !alone(a) && !alone(b) && a.texture() == b.texture())
}

/// A run as one layer, without id and order. `origin` is where the target starts.
fn layer(run: &[Draw], origin: Vec2, pictures: Pictures) -> Option<Value> {
    let first = &run[0];
    if let Some(mask) = &first.mask {
        return masked(first, mask, origin, pictures);
    }
    match first.texture() {
        Some(Texture::Movie(_)) => movie(first, origin, pictures),
        Some(Texture::Screen(draws)) => screen(first, draws, None, origin, pictures),
        Some(Texture::Bent(draws, bend)) => screen(first, draws, Some(bend), origin, pictures),
        texture => mesh(run, texture, origin, pictures),
    }
}

/// The parts of a tree that the compositor draws on its own.
fn tree(draws: &[Draw], size: Vec2, origin: Vec2, pictures: Pictures) -> Value {
    let [w, h] = [size.x.max(1.0) as u32, size.y.max(1.0) as u32];
    let mut layers = vec![json!({
        "id": 0, "rect": [0, 0, w, h], "paint": {"kind": "group"},
    })];
    for run in runs(draws) {
        if let Some(mut layer) = layer(run, origin, pictures) {
            let id = layers.len();
            layer["id"] = json!(id);
            layer["parent"] = json!(0);
            layer["order"] = json!([id, 0]);
            layers.push(layer);
        }
    }
    json!({"kind": "snapshot", "size": [w, h], "layers": layers})
}

fn masked(draw: &Draw, mask: &Mask, origin: Vec2, pictures: Pictures) -> Option<Value> {
    let inner = Draw {
        mask: None,
        ..draw.clone()
    };
    if let Texture::Screen(screen) = &mask.texture {
        return silhouetted(inner, screen.clone(), origin, pictures);
    }
    let (asset, _) = pictures(&mask.texture)?;
    let (area, size) = (
        mask.area.moved(-origin),
        vec2(mask.area.w.ceil(), mask.area.h.ceil()),
    );
    let paint = tree(&[inner], size, mask.area.position(), pictures);
    Some(json!({
        "rect": [area.x, area.y, area.w, area.h], "paint": paint,
        "filter": {"mask": {
            "asset": asset, "channel": "red", "preserve_source_alpha": true,
            "scale": mask.scale, "offset": mask.offset * 255.0,
        }},
    }))
}

/// Keeps of a draw what lies under the parts of another picture that are not black.
fn silhouetted(
    draw: Draw,
    screen: Arc<Vec<Draw>>,
    origin: Vec2,
    pictures: Pictures,
) -> Option<Value> {
    let cover = Draw {
        paint: Paint::Picture(Texture::Bent(screen, Bend::Silhouette), SCREEN),
        target: SCREEN,
        transform: Affine::IDENTITY,
        color: WHITE,
        clip: None,
        mask: None,
    };
    let mut paint = tree(
        &[draw, cover],
        vec2(SCREEN.w, SCREEN.h),
        vec2(0.0, 0.0),
        pictures,
    );
    // The root, the draw and its cover, unless there is nothing to draw.
    let layer = paint["layers"].get_mut(2)?;
    layer["blend"] = json!("destination_in");
    Some(json!({
        "rect": [-origin.x, -origin.y, SCREEN.w, SCREEN.h], "paint": paint,
    }))
}

/// A movie, as large as fits.
fn movie(draw: &Draw, origin: Vec2, pictures: Pictures) -> Option<Value> {
    let (asset, size) = pictures(draw.texture()?)?;
    let target = draw.target;
    let scale = (target.w / size.x).min(target.h / size.y);
    let size = size * scale;
    let at = target.center() - size * 0.5 - origin;
    Some(json!({
        "rect": [at.x, at.y, size.x, size.y], "opacity": byte(draw.color[3]),
        "paint": {"kind": "image", "asset": asset},
    }))
}

/// What was on the screen before. Its triangles, which such a picture can not be cut
/// into, stay where they were.
fn screen(
    draw: &Draw,
    draws: &[Draw],
    bend: Option<&Bend>,
    origin: Vec2,
    pictures: Pictures,
) -> Option<Value> {
    let (source, target, opacity) = match &draw.paint {
        Paint::Picture(_, source) => (*source, draw.target, 1.0),
        Paint::Mesh(_, corners) => {
            let most = corners
                .iter()
                .map(|corner| corner.opacity)
                .fold(0.0, f32::max);
            (SCREEN, SCREEN, most)
        }
        Paint::Fill => return None,
    };
    let (source, target) = inside(source, target, SCREEN)?;
    let (target, transform) = match draw.clip {
        Some(clip) if draw.transform == Affine::IDENTITY => {
            let (target, source) = inside(target, source, clip)?;
            return screen_layer(
                draw,
                (draws, bend),
                (source, target),
                None,
                opacity,
                origin,
                pictures,
            );
        }
        _ => {
            let [a, b, c, d, ..] = draw.transform.0;
            let flat = draw.transform == Affine::IDENTITY;
            let at = draw.transform.apply(target.position());
            (target.at(at), (!flat).then_some([a, b, c, d]))
        }
    };
    screen_layer(
        draw,
        (draws, bend),
        (source, target),
        transform,
        opacity,
        origin,
        pictures,
    )
}

fn screen_layer(
    draw: &Draw,
    (draws, bend): (&[Draw], Option<&Bend>),
    (source, target): (Rect, Rect),
    transform: Option<[f32; 4]>,
    opacity: f32,
    origin: Vec2,
    pictures: Pictures,
) -> Option<Value> {
    let at = target.position() - origin;
    let [r, g, b, a] = draw.color;
    let paint = tree(draws, vec2(SCREEN.w, SCREEN.h), vec2(0.0, 0.0), pictures);
    let mut layer = json!({
        "rect": [at.x, at.y, target.w, target.h], "opacity": byte(a * opacity),
        "uv": [
            source.x / SCREEN.w, source.y / SCREEN.h,
            source.right() / SCREEN.w, source.bottom() / SCREEN.h,
        ],
        "paint": paint,
    });
    if let Some(bend) = bend {
        // A program takes the place of all other filters.
        layer["filter"] = json!({"program": bend.program()});
    } else if [r, g, b] != [1.0; 3] {
        layer["filter"] = json!({"multiply": [r, g, b]});
    }
    if let Some([a, b, c, d]) = transform {
        let matrix = [
            a, b, 0.0, 0.0, c, d, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0,
        ];
        layer["transform"] = json!({"local_matrix": matrix});
    }
    Some(layer)
}

fn byte(value: f32) -> u8 {
    (value.clamp(0.0, 1.0) * 255.0).round() as u8
}

/// Colors multiply encoded values in the game and linear ones in the compositor.
fn linear(value: f32) -> f32 {
    if value <= 0.04045 {
        value / 12.92
    } else {
        ((value + 0.055) / 1.055).powf(2.4)
    }
}

fn mesh(
    run: &[Draw],
    texture: Option<&Texture>,
    origin: Vec2,
    pictures: Pictures,
) -> Option<Value> {
    let picture = match texture {
        Some(texture) => Some(pictures(texture)?),
        None => None,
    };
    let size = picture.as_ref().map_or(vec2(1.0, 1.0), |(_, size)| *size);
    let (mut vertices, mut indices) = (Vec::new(), Vec::new());
    for draw in run {
        let [r, g, b, a] = draw.color;
        let color = [linear(r), linear(g), linear(b)];
        polygons(draw, size, |mut polygon| {
            if let Some(clip) = draw.clip {
                polygon = clipped(polygon, clip);
            }
            let start = vertices.len();
            for index in 2..polygon.len() {
                indices.extend([start, start + index - 1, start + index]);
            }
            vertices.extend(polygon.iter().map(|corner| {
                let at = corner.at - origin;
                json!({
                    "position": [at.x, at.y, 0.0, 1.0],
                    "uv": [corner.source.x / size.x, corner.source.y / size.y],
                    "color": [color[0], color[1], color[2], a * corner.opacity],
                })
            }));
        });
    }
    if indices.is_empty() {
        return None;
    }
    let part = json!({
        "vertices": vertices, "indices": indices, "texture": picture.map(|(path, _)| path),
    });
    let plane = [SCREEN.w, SCREEN.h];
    Some(json!({
        "rect": [0, 0, plane[0], plane[1]],
        "paint": {"kind": "projected_mesh", "frame": {"size": plane, "parts": [part]}},
    }))
}

/// Hands out the outlines of a draw, which bulge nowhere inward.
fn polygons(draw: &Draw, size: Vec2, mut polygon: impl FnMut(Vec<Corner>)) {
    let whole = rect(0.0, 0.0, size.x, size.y);
    let (source, target) = match &draw.paint {
        Paint::Fill => (whole, draw.target),
        Paint::Picture(_, source) => match inside(*source, draw.target, whole) {
            Some(cut) => cut,
            None => return,
        },
        Paint::Mesh(_, corners) => {
            for triangle in corners.as_chunks::<3>().0 {
                let corners = triangle.iter().map(|corner| Corner {
                    at: draw.transform.apply(corner.at),
                    source: corner.source,
                    opacity: corner.opacity,
                });
                polygon(corners.collect());
            }
            return;
        }
    };
    let corners = |of: Rect| {
        [
            of.position(),
            vec2(of.right(), of.y),
            vec2(of.right(), of.bottom()),
            vec2(of.x, of.bottom()),
        ]
    };
    let corners = corners(target).into_iter().zip(corners(source));
    let corners = corners.map(|(at, source)| Corner {
        at: draw.transform.apply(at),
        source,
        opacity: 1.0,
    });
    polygon(corners.collect());
}

/// Cuts off what of `source` lies outside of `bounds`, and the same part of `target`.
fn inside(source: Rect, target: Rect, bounds: Rect) -> Option<(Rect, Rect)> {
    let cut = source.intersection(bounds)?;
    if cut == source {
        return Some((source, target));
    }
    let (x, y) = (target.w / source.w, target.h / source.h);
    let target = rect(
        target.x + (cut.x - source.x) * x,
        target.y + (cut.y - source.y) * y,
        cut.w * x,
        cut.h * y,
    );
    Some((cut, target))
}

/// The part of a polygon within a rectangle.
fn clipped(mut polygon: Vec<Corner>, clip: Rect) -> Vec<Corner> {
    let edges: [&dyn Fn(Vec2) -> f32; 4] = [
        &|at| at.x - clip.x,
        &|at| clip.right() - at.x,
        &|at| at.y - clip.y,
        &|at| clip.bottom() - at.y,
    ];
    for distance in edges {
        let mut kept = Vec::with_capacity(polygon.len() + 1);
        for (index, corner) in polygon.iter().enumerate() {
            let before = polygon[(index + polygon.len() - 1) % polygon.len()];
            let (from, to) = (distance(before.at), distance(corner.at));
            if (from < 0.0) != (to < 0.0) {
                let part = from / (from - to);
                kept.push(Corner {
                    at: before.at + (corner.at - before.at) * part,
                    source: before.source + (corner.source - before.source) * part,
                    opacity: before.opacity + (corner.opacity - before.opacity) * part,
                });
            }
            if to >= 0.0 {
                kept.push(*corner);
            }
        }
        polygon = kept;
    }
    polygon
}
