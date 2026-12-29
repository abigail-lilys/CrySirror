//! Puts the parts on the screen: every picture of a part is a layer of the scene
//! behind the presented one, and only layers that changed are sent.
use super::super::{Canvas, Desk};
use super::{
    faces::{Body, Face},
    scene::{Params, Part, Rect, Scene},
    shelf::{Shelf, Shown},
    space::{ADD, MULTIPLY, Matrix, NORMAL, SCREEN, Sheet},
};
use anyhow::Result;
use serde_json::{Value, json};
use std::{collections::BTreeMap, sync::Arc};

const LAYERS: u32 = 0x4600_0000;
/// Layers sent at once.
const BATCH: usize = 1000;
/// Above sprites of the same height, and below films.
const RANK: i32 = i32::MAX - 2;
/// Behind the front parts of all controllers.
const BEHIND: i32 = super::scene::OVERLAY + 1;

/// A film that runs: the sprite that it was drawn to, and where its pictures are.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Film<'a> {
    pub(crate) sprite: i32,
    pub(crate) path: &'a str,
}
/// A picture that cuts others out, and where its corner is.
type Matte = (Arc<Shown>, [f32; 2]);
#[derive(Debug, PartialEq)]
struct Layer {
    sheet: Sheet,
    order: [i32; 2],
    tie: u64,
    matte: Option<Matte>,
}
#[derive(Debug)]
struct Shape {
    of: Arc<Shown>,
    area: Rect,
    /// Both axes of its place.
    axes: [f32; 4],
    red: Arc<Shown>,
    from: [f32; 2],
    used: bool,
}
#[derive(Debug, Default)]
pub(super) struct Painter {
    layers: BTreeMap<(bool, i32, usize), (u32, Layer)>,
    free: Vec<u32>,
    count: u32,
    shapes: Vec<Shape>,
}

/// Where the picture of a part stands that is neither a flat nor a Flash film.
fn place(own: &Params, all: &Params) -> Option<Matrix> {
    let (x, y) = (-all.turn[0], all.turn[1]);
    // What shows its back is not drawn.
    if x.to_radians().cos() * y.to_radians().cos() <= 0.000_001 {
        return None;
    }
    let at = Matrix::ONE.moved(all.at[0] as f32, all.at[1] as f32);
    Some(
        at.turned(0, x)
            .turned(1, y)
            .turned(2, own.turn[2])
            .scaled(all.scale[0], all.scale[1]),
    )
}
fn floats(color: [u8; 3]) -> [f32; 3] {
    color.map(|c| f32::from(c) / 255.0)
}
/// What a part shows, from the lowest to the highest picture.
pub(super) fn sheets(part: &Part, film: Option<Film<'_>>) -> Vec<Sheet> {
    let (all, face) = (&part.all, &part.faces[part.look]);
    let [x, y] = face.offset.map(|n| n as f32);
    let alpha = f32::from(all.alpha) / 255.0;
    let flat = || {
        let at = Matrix::ONE.moved(all.at[0] as f32, all.at[1] as f32);
        at.turned(2, part.own.turn[2])
            .scaled(all.scale[0], all.scale[1])
    };
    let sheet = |picture: &Arc<Shown>, crop: Rect, place: [f32; 6], filter: i32| Sheet {
        picture: picture.clone(),
        crop,
        place,
        alpha,
        add: floats(all.add),
        multiply: floats(all.multiply),
        filter,
    };
    let whole = |p: &Arc<Shown>| [0, 0, p.size[0] as i32, p.size[1] as i32];
    let picture = match &face.body {
        Body::None | Body::Box => return Vec::new(),
        Body::Flat(flat_body) => return flat_body.sheets(flat(), alpha),
        Body::Flash(film) => return film.sheets(flat().moved(x, y), alpha, all.add, all.multiply),
        Body::Text(text) => {
            let Some(picture) = &text.drawn.picture else {
                return Vec::new();
            };
            let at = [0, 1].map(|i| (all.at[i] + face.offset[i] + text.drawn.offset[i]) as f32);
            return vec![sheet(
                picture,
                whole(picture),
                [1.0, 0.0, 0.0, 1.0, at[0], at[1]],
                NORMAL,
            )];
        }
        Body::Movie(sprite) => {
            let Some(film) = film.filter(|f| f.sprite == *sprite) else {
                return Vec::new();
            };
            &Arc::new(Shown {
                path: film.path.to_owned(),
                size: face.size.map(|n| n.max(1) as u32),
                image: None,
            })
        }
        _ => match face.picture() {
            Some(picture) => picture,
            None => return Vec::new(),
        },
    };
    let Some(matrix) = place(&part.own, all) else {
        return Vec::new();
    };
    let size @ [_, _, w, h] = whole(picture);
    let crop = match &face.body {
        Body::Gauge(gauge) => gauge.area().unwrap_or(size),
        _ if face.area[2] != 0 || face.area[3] != 0 => face.area,
        _ => size,
    };
    let (cx, cy) = (crop[0].max(0), crop[1].max(0));
    let crop = [
        cx,
        cy,
        crop[0].saturating_add(crop[2]).min(w).saturating_sub(cx),
        crop[1].saturating_add(crop[3]).min(h).saturating_sub(cy),
    ];
    if crop[2] <= 0 || crop[3] <= 0 {
        return Vec::new();
    }
    let matrix = matrix.moved(x, y);
    let matrix = match part.deform {
        1 => matrix.moved(w as f32, 0.0).scaled(-1.0, 1.0),
        2 => matrix.moved(0.0, h as f32).scaled(1.0, -1.0),
        _ => matrix,
    };
    vec![sheet(picture, crop, matrix.flat(), part.filter)]
}
/// The alpha of a picture in red, after its place has turned and scaled it, and
/// where its corner comes to be from the place of the picture's own corner.
fn cut_out(picture: &Canvas, area: Rect, [a, b, c, d]: [f32; 4]) -> Result<(Canvas, [f32; 2])> {
    let (w, h) = (picture.width() as f32, picture.height() as f32);
    let corners = [
        [0.0, 0.0],
        [a * w, b * w],
        [c * h, d * h],
        [a * w + c * h, b * w + d * h],
    ];
    let edge = |axis: usize, max: bool| {
        let values = corners.iter().map(|p| p[axis]);
        if max {
            values.fold(f32::MIN, f32::max).ceil()
        } else {
            values.fold(f32::MAX, f32::min).floor()
        }
    };
    let (left, top) = (edge(0, false), edge(1, false));
    let size = [edge(0, true) - left, edge(1, true) - top];
    let det = a * d - b * c;
    if det.abs() < 1e-6 || size.iter().any(|n| !(1.0..=8192.0).contains(n)) {
        return Ok((Canvas::new([1, 1], [0, 0, 0, 255])?, [0.0, 0.0]));
    }
    let mut out = Canvas::new(size.map(|n| n as u32), [0, 0, 0, 255])?;
    let [ax, ay, aw, ah] = area;
    for y in 0..out.height() {
        for x in 0..out.width() {
            let (px, py) = (x as f32 + 0.5 + left, y as f32 + 0.5 + top);
            let from = [(d * px - c * py) / det, (a * py - b * px) / det].map(|n| n.floor() as i32);
            let inside = aw == 0 && ah == 0
                || (ax..ax.saturating_add(aw)).contains(&from[0])
                    && (ay..ay.saturating_add(ah)).contains(&from[1]);
            if let Some([_, _, _, alpha]) = picture
                .pixel(from[0], from[1])
                .filter(|p| inside && p[3] > 0)
            {
                out.with(x, y, |p| p[..3].fill(alpha));
            }
        }
    }
    Ok((out, [left, top]))
}
fn blend(filter: i32) -> &'static str {
    match filter {
        ADD => "add",
        MULTIPLY => "multiply",
        SCREEN => "screen",
        _ => "normal",
    }
}
impl Layer {
    fn put(&self, id: u32, screen: [u32; 2]) -> Value {
        let sheet = &self.sheet;
        let [w, h] = sheet.picture.size;
        let [a, b, c, d, x, y] = sheet.place;
        let plain = [a, b, c, d] == [1.0, 0.0, 0.0, 1.0];
        // The original adds before it multiplies.
        let multiply = sheet.multiply.map(|n| n.clamp(0.0, 1.0));
        let add: [f32; 3] = std::array::from_fn(|i| (sheet.add[i] * multiply[i]).clamp(-1.0, 1.0));
        let mut filter = json!({"multiply":multiply,"add":add});
        if let Some((matte, origin)) = &self.matte {
            filter["stencil"] = json!({"asset":matte.path,"canvas":screen,"origin":origin,"nearest":true,"outside_zero":true});
        }
        let mut layer = json!({
            "id":id,"parent":crate::sact::BACK_SCENE,
            "rect":if plain { [x, y, w as f32, h as f32] } else { [0.0, 0.0, w as f32, h as f32] },
            "paint":{"kind":"image","asset":sheet.picture.path},
            "order":self.order,"tie_order":self.tie,"visible":true,
            "opacity":(sheet.alpha * 255.0).round().clamp(0.0, 255.0) as u8,
            "blend":blend(sheet.filter),"filter":filter,
        });
        if sheet.crop != [0, 0, w as i32, h as i32] {
            layer["source_crop"] = json!(sheet.crop);
        }
        if !plain {
            layer["transform"] = json!({"local_matrix":
                [a, b, 0.0, 0.0, c, d, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, x, y, 0.0, 1.0]});
        }
        json!({"op":"put","layer":layer})
    }
}
impl Painter {
    /// The matte of a part that cuts others out; `None` when it has no picture.
    fn matte(
        &mut self,
        desk: &mut Desk<'_>,
        shelf: &mut Shelf,
        part: &Part,
    ) -> Result<Option<Matte>> {
        let face: &Face = &part.faces[part.look];
        let Some(picture) = face.picture() else {
            return Ok(None);
        };
        let all = &part.all;
        let at = Matrix::ONE.moved(all.at[0] as f32, all.at[1] as f32);
        let at = at
            .turned(2, part.own.turn[2])
            .scaled(all.scale[0], all.scale[1]);
        let [a, b, c, d, x, y] = at
            .moved(face.offset[0] as f32, face.offset[1] as f32)
            .flat();
        let axes = [a, b, c, d];
        let known = |s: &Shape| s.of == *picture && s.area == face.area && s.axes == axes;
        if !self.shapes.iter().any(known) {
            let Some(canvas) = picture.canvas()? else {
                return Ok(None);
            };
            let (red, from) = cut_out(&canvas, face.area, axes)?;
            let red = shelf.show_canvas(desk, red)?;
            self.shapes.push(Shape {
                of: picture.clone(),
                area: face.area,
                axes,
                red,
                from,
                used: true,
            });
        }
        let shape = self
            .shapes
            .iter_mut()
            .find(|s| known(s))
            .expect("just put there");
        shape.used = true;
        Ok(Some((
            shape.red.clone(),
            [x + shape.from[0], y + shape.from[1]],
        )))
    }
    pub(super) fn paint(
        &mut self,
        desk: &mut Desk<'_>,
        shelf: &mut Shelf,
        [front, back]: [&Scene; 2],
        windows: bool,
        film: Option<Film<'_>>,
    ) -> Result<()> {
        if front.len() + back.len() + self.layers.len() == 0 {
            return Ok(());
        }
        let Some(screen) = desk.bridge.sact.as_ref().map(|s| s.canvas) else {
            return Ok(());
        };
        self.shapes.iter_mut().for_each(|s| s.used = false);
        let mut wanted = Vec::new();
        for (behind, scene) in [(true, back), (false, front)] {
            for &number in &scene.order {
                let Some(part) = scene.get(number).filter(|_| scene.visible(number, windows))
                else {
                    continue;
                };
                if part
                    .linked_to
                    .is_some_and(|n| n >= 0 && !scene.get(n).is_some_and(|p| p.hovered))
                {
                    continue;
                }
                let sheets = sheets(part, film);
                let clipper = scene
                    .get(part.all.clipper)
                    .filter(|_| part.all.clipper != 0 && !sheets.is_empty());
                let matte = clipper
                    .map(|c| self.matte(desk, shelf, c))
                    .transpose()?
                    .flatten();
                let order = match (behind, scene.stacked) {
                    (true, _) => [part.controller.saturating_sub(BEHIND), part.all.z],
                    (false, true) => [part.controller, part.all.z],
                    (false, false) => [part.all.z, RANK],
                };
                for (i, sheet) in sheets.into_iter().enumerate() {
                    let tie = u64::from(part.turn) << 20 | i as u64;
                    wanted.push((
                        (behind, number, i),
                        Layer {
                            sheet,
                            order,
                            tie,
                            matte: matte.clone(),
                        },
                    ));
                }
            }
        }
        let mut old = std::mem::take(&mut self.layers);
        let (mut steps, mut fresh) = (Vec::new(), Vec::new());
        for (key, layer) in wanted {
            let known = old.remove(&key);
            if let Some((id, before)) = &known
                && *before == layer
            {
                self.layers.insert(key, (*id, layer));
                continue;
            }
            let id = known
                .map(|(id, _)| id)
                .or_else(|| self.free.pop())
                .unwrap_or_else(|| {
                    self.count += 1;
                    LAYERS + self.count
                });
            fresh.push(layer.put(id, screen));
            self.layers.insert(key, (id, layer));
        }
        // Whatever goes makes room first.
        steps.extend(old.values().map(|(id, _)| json!({"op":"remove","id":id})));
        steps.append(&mut fresh);
        for steps in steps.chunks(BATCH) {
            desk.host.submit_engine(
                desk.owner,
                1,
                &serde_json::to_vec(&json!({"layers":steps}))?,
            )?;
        }
        self.free.extend(old.into_values().map(|(id, _)| id));
        self.shapes.retain(|s| s.used);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_shape_is_cut_out_where_its_place_puts_it() {
        let mut picture = Canvas::new([2, 1], [9, 9, 9, 0]).unwrap();
        picture.with(1, 0, |p| p[3] = 200);
        let red = |c: &Canvas| {
            (0..c.height())
                .map(|y| (0..c.width()).map(|x| c.pixel(x, y).unwrap()[0]).collect())
                .collect()
        };
        let (same, from) = cut_out(&picture, [0; 4], [1.0, 0.0, 0.0, 1.0]).unwrap();
        let rows: Vec<Vec<u8>> = red(&same);
        assert_eq!((rows, from), (vec![vec![0, 200]], [0.0, 0.0]));
        let (large, _) = cut_out(&picture, [0; 4], [2.0, 0.0, 0.0, 2.0]).unwrap();
        let rows: Vec<Vec<u8>> = red(&large);
        assert_eq!(rows, vec![vec![0, 0, 200, 200]; 2]);
        // A quarter turn puts the right end below and moves the corner to the left.
        let (turned, from) = cut_out(&picture, [0; 4], [0.0, 1.0, -1.0, 0.0]).unwrap();
        let rows: Vec<Vec<u8>> = red(&turned);
        assert_eq!((rows, from), (vec![vec![0], vec![200]], [-1.0, 0.0]));
        let (cut, _) = cut_out(&picture, [0, 0, 1, 1], [1.0, 0.0, 0.0, 1.0]).unwrap();
        let rows: Vec<Vec<u8>> = red(&cut);
        assert_eq!(rows, vec![vec![0, 0]]);
    }
}
