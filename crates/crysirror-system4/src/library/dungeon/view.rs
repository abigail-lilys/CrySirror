//! The picture of a dungeon from the player's place.
use super::super::{
    Canvas,
    solid::{Band, Cull, Matrix, Style, Texture, add, unit},
};
use super::{
    Kind,
    grid::{Cell, EAST, Grid, NORTH, SOUTH, WEST},
    textures::{CEILING, DOOR, FLOOR, Look, SHADE, SKY, STAIRS, WALL},
};
use anyhow::Result;
use std::{f32::consts::PI, sync::Arc};

/// A corner of a surface: its place and its place in the picture.
type Corner = [f32; 5];

/// What `SetDrawObjFlag` can leave out, by its number.
const DRAW_THINGS: u32 = 1;
const DRAW_FLOOR: u32 = 1 << 1;
const DRAW_WALL: u32 = 1 << 2;
const DRAW_DOOR: u32 = 1 << 3;
const DRAW_CEILING: u32 = 1 << 4;
const DRAW_STAIRS: u32 = 1 << 5;
pub(crate) const DRAW_ALL: u32 = 0b11_1111;

const QUAD: [Corner; 4] = [
    [-1., 1., 0., 0., 0.],
    [-1., -1., 0., 0., 1.],
    [1., 1., 0., 1., 0.],
    [1., -1., 0., 1., 1.],
];
/// The halves of an open door, each round its own hinge.
const DOOR_LEFT: [Corner; 4] = [
    [0., 1., 0., 0., 0.],
    [0., -1., 0., 0., 1.],
    [1., 1., 0., 0.5, 0.],
    [1., -1., 0., 0.5, 1.],
];
const DOOR_RIGHT: [Corner; 4] = [
    [-1., 1., 0., 0.5, 0.],
    [-1., -1., 0., 0.5, 1.],
    [0., 1., 0., 1., 0.],
    [0., -1., 0., 1., 1.],
];
const ROOF: [Corner; 4] = [
    [-1., 1., -1., 0., 0.],
    [-1., -1., 1., 0., 1.],
    [1., 1., -1., 1., 0.],
    [1., -1., 1., 1., 1.],
];
/// A sign that floats in the air has a picture on both sides.
const SIGN: [[Corner; 4]; 2] = [
    [
        [-0.9, 0.9, 0., 0., 0.],
        [-0.9, -0.9, 0., 0., 1.],
        [0.9, 0.9, 0., 1., 0.],
        [0.9, -0.9, 0., 1., 1.],
    ],
    [
        [0.9, 0.9, 0., 0., 0.],
        [0.9, -0.9, 0., 0., 1.],
        [-0.9, 0.9, 0., 1., 0.],
        [-0.9, -0.9, 0., 1., 1.],
    ],
];

/// The signs of an event: the first picture that floats, how many follow each
/// other (none: it turns), and the picture on the floor.
struct Sign {
    first: i32,
    count: i32,
    floor: i32,
}
fn sign(kind: Kind, level: i32, event: i32) -> Option<Sign> {
    let sign = |first, count, floor| {
        Some(Sign {
            first,
            count,
            floor,
        })
    };
    let boss = matches!(
        level,
        20 | 40 | 60 | 80 | 100 | 120 | 140 | 150 | 160 | 180 | 200 | 300 | 500
    );
    match (kind, event) {
        (Kind::First, 11) => sign(41, 3, 1),
        (Kind::First, 12) => sign(51, 7, 63),
        (Kind::First, 14) => sign(8, 5, 1),
        (Kind::First, 15) => sign(21, 10, 1),
        (Kind::First, 16) => sign(45, 5, 1),
        (Kind::First, 17) => sign(58, 5, 1),
        (Kind::First, 18) => sign(31, 10, 1),
        (Kind::First, 140) => sign(13, 5, 63),
        (Kind::Second, 11) => sign(43, 3, 42),
        (Kind::Second, 17) if boss => sign(20, 20, 41),
        (Kind::Second, 17) => sign(0, 20, 40),
        (Kind::Fourteenth, 11) => sign(1, 0, 0),
        (Kind::Fourteenth, 12) => sign(2, 0, 0),
        (Kind::Fourteenth, 14) => sign(3, 0, 0),
        (Kind::Fourteenth, 15) => sign(4, 0, 0),
        (Kind::Fourteenth, 17) => sign(5, 0, 0),
        (Kind::Fourteenth, 18) => sign(6, 0, 0),
        _ => None,
    }
}

/// Someone who walks through a field: a sprite with several pictures side by side.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Figure {
    pub(crate) sprite: i32,
    pub(crate) at: [f32; 3],
    pub(crate) picture: i32,
    pub(crate) columns: i32,
    pub(crate) rows: i32,
    pub(crate) shown: bool,
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Camera {
    pub(crate) at: [f32; 3],
    /// To the side and up, in radians.
    pub(crate) turn: [f32; 2],
    /// Height of the view in radians, width to height, near, far.
    pub(crate) lens: [f32; 4],
}
impl Camera {
    pub(crate) fn view(&self, kind: Kind) -> Matrix {
        let ([side, up], reach) = (self.turn, 0.9);
        let front = [
            reach * side.sin() * up.cos(),
            reach * up.sin(),
            -reach * side.cos() * up.cos(),
        ];
        // In a dungeon the eye is behind the place that is looked at.
        let (eye, target) = match kind {
            Kind::Field => (self.at, add(self.at, front)),
            _ => (add(self.at, front.map(|n| -n)), self.at),
        };
        Matrix::look(eye, target, [0., 1., 0.])
    }
    pub(crate) fn lens(&self) -> Matrix {
        let [angle, aspect, near, far] = self.lens;
        Matrix::lens(angle, aspect, near, far)
    }
}

/// One picture to draw. All of it is shared, so that workers can draw a band each.
#[derive(Clone, Debug)]
pub(crate) struct Scene {
    pub(crate) kind: Kind,
    pub(crate) level: i32,
    pub(crate) size: [u32; 2],
    pub(crate) grid: Arc<Grid>,
    pub(crate) look: Arc<Look>,
    pub(crate) camera: Camera,
    pub(crate) player: [i32; 3],
    pub(crate) figures: Arc<Vec<(Figure, Texture)>>,
    /// `DRAW_…`
    pub(crate) objects: u32,
    pub(crate) signs: bool,
    pub(crate) shades: bool,
    /// In milliseconds, for what moves by itself.
    pub(crate) time: u64,
}
struct Drawing<'a> {
    scene: &'a Scene,
    band: Band,
    view: Matrix,
    lens: Matrix,
    /// Whether opaque or see-through surfaces have their turn.
    opaque: bool,
}
impl Scene {
    /// Whether the picture changes without the script doing anything.
    pub(crate) fn moves(&self) -> bool {
        self.signs
            && self
                .grid
                .cells
                .iter()
                .any(|c| c.event != 0 && sign(self.kind, self.level, c.event).is_some())
    }
    pub(crate) fn band(&self, share: [u32; 2]) -> Result<Band> {
        let [r, g, b] = self.grid.back_color.map(|n| n.clamp(0, 255) as u8);
        let mut drawing = Drawing {
            scene: self,
            band: Band::new(self.size, share, [r, g, b, 255])?,
            view: self.camera.view(self.kind),
            lens: self.camera.lens(),
            opaque: true,
        };
        let from = if self.kind == Kind::Field {
            [0, self.grid.size[1] - 1, 0]
        } else {
            self.player
        };
        let cells = self.grid.seen_from(from);
        for place in &cells {
            drawing.cell(*place);
        }
        if matches!(self.kind, Kind::First | Kind::Fourteenth) {
            drawing.sky();
        }
        drawing.opaque = false;
        drawing.figures();
        for place in cells.iter().rev() {
            drawing.cell(*place);
        }
        Ok(drawing.band)
    }
}
impl Drawing<'_> {
    /// The strip of triangles that four corners make.
    fn strip(
        &mut self,
        corners: &[Corner; 4],
        texture: &Texture,
        place: &Matrix,
        shade: Option<&Texture>,
        style: Style,
        rate: f32,
    ) {
        self.triangles(
            &[[0, 1, 2], [2, 1, 3]].map(|t| t.map(|i: usize| corners[i])),
            texture,
            place,
            shade,
            style,
            rate,
        );
    }
    fn triangles(
        &mut self,
        triangles: &[[Corner; 3]],
        texture: &Texture,
        place: &Matrix,
        shade: Option<&Texture>,
        style: Style,
        rate: f32,
    ) {
        let fog = self.scene.kind != Kind::Field;
        let place = self.view.times(place);
        for triangle in triangles {
            let corners = triangle.map(|[x, y, z, u, v]| {
                let at = place.point([x, y, z]);
                (self.lens.apply(at), [u, v, at[2].abs()])
            });
            self.band.triangle(corners, style, |[u, v, far], dx, dy| {
                let spread = [[dx[0], dx[1]], [dy[0], dy[1]]];
                let [r, g, b, a] = texture.at([u, v], spread, false);
                if !fog && a < 2.55 {
                    return None;
                }
                let light = shade.map_or(1., |shade| shade.at([u, v], spread, false)[3] / 255.);
                let light = if fog {
                    light * ((12. - far) / 12.).clamp(0.3, 1.)
                } else {
                    light
                };
                Some([r * light, g * light, b * light, a * rate])
            });
        }
    }
    fn style(&self) -> Style {
        if self.opaque {
            Style::COVER
        } else {
            Style::BLEND
        }
    }
    fn cell(&mut self, place: usize) {
        let scene = self.scene;
        let cell = &scene.grid.cells[place];
        let [x, y, z] = scene.grid.at(place).map(|n| 2. * n as f32);
        let center = [x, y, -z];
        let look = &*scene.look;
        let (opaque, style) = (self.opaque, self.style());
        let on = |flag: u32| scene.objects & flag != 0;
        let picture =
            |kind: usize, number: i32| look.surface(kind, number).filter(|t| t.opaque == opaque);
        let shade = |number: i32| scene.shades.then(|| look.surface(SHADE, number)).flatten();
        // Right, up and towards the viewer for something that faces a side.
        let up = [0., 1., 0.];
        let faces = |side: usize| match side {
            NORTH => [[1., 0., 0.], up, [0., 0., 1.]],
            SOUTH => [[-1., 0., 0.], up, [0., 0., -1.]],
            EAST => [[0., 0., 1.], up, [-1., 0., 0.]],
            _ => [[0., 0., -1.], up, [1., 0., 0.]],
        };
        let beyond = |side: usize| {
            let [dx, dz] = [[0., -1.], [-1., 0.], [0., 1.], [1., 0.]][side];
            [x + dx, y, -z + dz]
        };

        if let Some(texture) = picture(FLOOR, cell.floor).filter(|_| on(DRAW_FLOOR)) {
            let place = Matrix::axes([[1., 0., 0.], [0., 0., -1.], up], [x, y - 1., -z]);
            self.strip(&QUAD, texture, &place, shade(cell.floor_shade), style, 1.);
        }
        if let Some(texture) = picture(CEILING, cell.ceiling).filter(|_| on(DRAW_CEILING)) {
            if scene.kind == Kind::Field {
                // Plants and the like, which always face the viewer.
                let place = self.to_viewer(center).times(&Matrix::sized([1.7; 3]));
                self.strip(&QUAD, texture, &place, None, style, 1.);
            } else {
                let place = Matrix::axes(
                    [[-1., 0., 0.], [0., 0., -1.], [0., -1., 0.]],
                    [x, y + 1., -z],
                );
                self.strip(&QUAD, texture, &place, shade(cell.ceiling_shade), style, 1.);
            }
        }
        for side in [NORTH, SOUTH, EAST, WEST] {
            if let Some(texture) = picture(WALL, cell.wall[side]).filter(|_| on(DRAW_WALL)) {
                let place = Matrix::axes(faces(side), beyond(side));
                self.strip(
                    &QUAD,
                    texture,
                    &place,
                    shade(cell.wall_shade[side]),
                    style,
                    1.,
                );
            }
        }
        for side in [NORTH, SOUTH, EAST, WEST] {
            let Some(texture) = picture(DOOR, cell.door[side]).filter(|_| on(DRAW_DOOR)) else {
                continue;
            };
            let (axes, at, angle) = (faces(side), beyond(side), cell.door_turn[side].to_radians());
            if angle == 0. {
                self.strip(&QUAD, texture, &Matrix::axes(axes, at), None, style, 1.);
                continue;
            }
            for (half, sign) in [(&DOOR_LEFT, -1.), (&DOOR_RIGHT, 1.)] {
                let hinge = add(at, axes[0].map(|n| n * sign));
                let place = Matrix::axes(axes, hinge).times(&Matrix::turned_y(-sign * angle));
                self.strip(half, texture, &place, None, style, 1.);
            }
        }
        if let Some(texture) = picture(STAIRS, cell.stairs).filter(|_| on(DRAW_STAIRS)) {
            let place = turned(center, cell.stairs_turn);
            self.triangles(
                &stairs(),
                texture,
                &place,
                None,
                Style {
                    cull: Cull::None,
                    ..style
                },
                1.,
            );
        }
        for (number, cull) in [
            (cell.roof, Cull::Clockwise),
            (cell.roof_under, Cull::CounterClockwise),
        ] {
            if let Some(texture) = picture(STAIRS, number) {
                self.strip(
                    &ROOF,
                    texture,
                    &turned(center, cell.roof_turn),
                    None,
                    Style { cull, ..style },
                    1.,
                );
            }
        }
        if on(DRAW_THINGS) {
            self.thing(cell, center);
        }
        if scene.signs && !opaque && cell.event != 0 {
            self.sign(cell, center);
        }
    }
    fn thing(&mut self, cell: &Cell, center: [f32; 3]) {
        let scene = self.scene;
        let look = &*scene.look;
        let Some(Some(model)) = usize::try_from(cell.object.number)
            .ok()
            .and_then(|n| look.models.get(n))
        else {
            return;
        };
        let [x, y, z] = cell.object.at;
        let place = Matrix::moved(add(center, [x, y - 1., -z]))
            .times(&Matrix::turned_y(cell.object.turn.to_radians()))
            .times(&Matrix::sized([cell.object.size; 3]));
        for (picture, triangles) in &model.parts {
            if let Some(texture) = look.things[*picture]
                .as_ref()
                .filter(|t| t.opaque == self.opaque)
            {
                self.triangles(triangles, texture, &place, None, self.style(), 1.);
            }
        }
    }
    fn sign(&mut self, cell: &Cell, center: [f32; 3]) {
        let scene = self.scene;
        let Some(sign) = sign(scene.kind, scene.level, cell.event) else {
            return;
        };
        let texture = |n: i32| scene.look.signs.get(n as usize).and_then(Option::as_ref);
        // The clock is cut before it becomes a small number of turns.
        let time = (scene.time % 100_000_000) as f64;
        if let Some(texture) = texture(sign.floor) {
            let turn = (time / 400. % (2. * std::f64::consts::PI)) as f32;
            let place = Matrix::axes(
                [[1., 0., 0.], [0., 0., -1.], [0., 1., 0.]],
                add(center, [0., -1., 0.]),
            )
            .times(&Matrix::turned_z(turn))
            .times(&Matrix::sized([0.75; 3]));
            self.strip(
                &QUAD,
                texture,
                &place,
                None,
                Style {
                    nudge: 1e-4,
                    ..Style::BLEND
                },
                1.,
            );
        }
        let (number, place) = if sign.count > 0 {
            (
                sign.first + (time as i64 / 100 % i64::from(sign.count)) as i32,
                self.to_viewer(center),
            )
        } else {
            let turn = (time / (f64::from(PI) * 100.) % (2. * std::f64::consts::PI)) as f32;
            (
                sign.first,
                Matrix::moved(center).times(&Matrix::turned_y(-turn)),
            )
        };
        if let Some(texture) = texture(number) {
            for side in &SIGN {
                self.strip(
                    side,
                    texture,
                    &place,
                    None,
                    Style::BLEND,
                    cell.rate.clamp(0, 255) as f32 / 255.,
                );
            }
        }
    }
    /// A place that is turned to the viewer.
    fn to_viewer(&self, at: [f32; 3]) -> Matrix {
        Matrix::moved(at).times(&self.view.turn_back())
    }
    fn figures(&mut self) {
        let scene = self.scene;
        let mut figures = scene.figures.iter().collect::<Vec<_>>();
        let far = |figure: &Figure| self.view.point(figure.at)[2];
        figures.sort_by(|a, b| far(&a.0).total_cmp(&far(&b.0)));
        for (figure, texture) in figures {
            let (columns, rows) = (figure.columns.max(1), figure.rows.max(1));
            let [w, h] = [columns, rows].map(|n| (n as f32).recip());
            let (left, top) = (
                (figure.picture % columns) as f32 * w,
                (figure.picture / columns) as f32 * h,
            );
            let corners = QUAD.map(|[x, y, z, u, v]| [x, y, z, left + u * w, top + v * h]);
            self.strip(
                &corners,
                texture,
                &self.to_viewer(figure.at),
                None,
                Style::BLEND,
                1.,
            );
        }
    }
    /// Six pictures round the whole dungeon.
    fn sky(&mut self) {
        let scene = self.scene;
        let [across, height] = [self.lens.0[0][0], self.lens.0[1][1]];
        let back = self.view.turn_back();
        self.band.backdrop(|[x, y]| {
            let [x, y, z] = unit(back.way([x / across, y / height, -1.]));
            let (picture, [u, v], far) = if y.abs() >= x.abs() && y.abs() >= z.abs() {
                // Below and above.
                if y > 0. {
                    (5, [x, -z], y)
                } else {
                    (4, [x, z], -y)
                }
            } else if x.abs() >= z.abs() {
                if x > 0. {
                    (3, [z, -y], x)
                } else {
                    (1, [-z, -y], -x)
                }
            } else if z < 0. {
                (0, [x, -y], -z)
            } else {
                (2, [-x, -y], z)
            };
            let place = [u, v].map(|n| (n / far + 1.) / 2.);
            scene
                .look
                .surface(SKY, picture)
                .map_or([0.; 4], |sky| sky.at(place, [[0.; 2]; 2], false))
        });
    }
}
fn turned(at: [f32; 3], turn: i32) -> Matrix {
    let (s, c) = match turn.rem_euclid(4) {
        0 => (0., 1.),
        1 => (1., 0.),
        2 => (0., -1.),
        _ => (-1., 0.),
    };
    Matrix::axes([[c, 0., -s], [0., 1., 0.], [s, 0., c]], at)
}
/// Six steps from the front at the bottom to the back at the top.
fn stairs() -> Vec<[Corner; 3]> {
    let row = |i: i32| {
        let (rise, run) = ((i / 2) as f32, ((i + 1) / 2) as f32);
        let (y, z) = (1. - rise / 3., -1. + run / 3.);
        [
            [1., y, z, 1., i as f32 / 12.],
            [-1., y, z, 0., i as f32 / 12.],
        ]
    };
    let step = |i: i32| {
        let ([a, b], [c, d]) = (row(i), row(i + 1));
        [[a, b, c], [c, b, d]]
    };
    (0..12).flat_map(step).collect()
}

/// Waves that run down a picture, for `SetRasterScroll`.
pub(crate) fn wave(canvas: &Canvas, height: f32, time: u64) -> Canvas {
    let mut out = canvas.clone();
    let [w, h] = canvas.size.map(|n| n as f32);
    let time = (time % 8000) as f32 / 8000.;
    for y in 0..canvas.height() {
        let v = (y as f32 + 0.5) / h;
        let wave = height * ((v + time) * 16. * PI).cos();
        let shifts =
            [(6. * v + 1.5) * 2. * PI, (4. * v + 2.) * 2. * PI].map(|turn| turn.cos() * wave);
        for x in 0..canvas.width() {
            let near = shifts.map(|shift| {
                let at = x as f32 + shift;
                let pixel = |x: f32| {
                    canvas
                        .pixel((x as i32).clamp(0, w as i32 - 1), y)
                        .unwrap_or_default()
                        .map(f32::from)
                };
                let (a, b, part) = (pixel(at.floor()), pixel(at.floor() + 1.), at - at.floor());
                <[f32; 4]>::from(std::array::from_fn(|i| a[i] + (b[i] - a[i]) * part))
            });
            out.with(x, y, |to| {
                for (i, to) in to.iter_mut().enumerate() {
                    *to = ((near[0][i] + near[1][i]) / 2. + 0.5) as u8;
                }
            });
        }
    }
    out
}
