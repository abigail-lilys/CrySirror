// SPDX-License-Identifier: MPL-2.0
//! Backgrounds: their display modes, fades, joins, the shatter and the waves.

use super::{OFFSET_STRIDE, STRIDE, Scene};
use crate::{
    animation::FRAME,
    bend::Bend,
    draw::{Canvas, Color, Draw, HEIGHT, Mask, Paint, SCREEN, Texture, Vertex, WIDTH, white},
    geometry::{Affine, Rect, Vec2, rect, vec2},
    vars::{Vars, *},
};
use std::sync::Arc;

/// What a background buffer holds.
#[derive(Clone, Debug, Default)]
pub enum Surface {
    #[default]
    Empty,
    /// A file and its size.
    File(u32, Vec2),
    Color([f32; 3]),
    Screen(Arc<Vec<Draw>>),
}

/// How a background is laid on the screen.
#[derive(Clone, Copy)]
struct Placement {
    /// The part of the picture that shows.
    source: Rect,
    transform: Affine,
}

impl Surface {
    fn size(&self) -> Vec2 {
        match self {
            Self::File(_, size) => *size,
            _ => vec2(WIDTH, HEIGHT),
        }
    }

    fn paint(&self, source: Rect) -> Option<(Paint, [f32; 3])> {
        let white = [1.0; 3];
        Some(match self {
            Self::Empty => return None,
            Self::File(id, _) => (Paint::Picture(Texture::Background(*id), source), white),
            Self::Color(color) => (Paint::Fill, *color),
            Self::Screen(draws) => (
                Paint::Picture(Texture::Screen(draws.clone()), source),
                white,
            ),
        })
    }
}

fn place(vars: &Vars, id: usize, size: Vec2) -> Option<Placement> {
    let sum = |word: usize, offset: usize| {
        (vars[word + STRIDE * id].wrapping_add(vars[offset + OFFSET_STRIDE * id])) as f32
    };
    let at = vec2(
        sum(SW_BG1POSX, SW_BG1POSX_OFS),
        sum(SW_BG1POSY, SW_BG1POSY_OFS),
    );
    let scale = sum(SW_BG1SIZE, SW_BG1SIZE_OFS) / 1000.0;
    let whole = rect(0.0, 0.0, size.x, size.y);
    let part = || {
        whole.intersection(rect(
            sum(SW_BG1SX, SW_BG1SX_OFS),
            sum(SW_BG1SY, SW_BG1SY_OFS),
            sum(SW_BG1LX, SW_BG1LX_OFS),
            sum(SW_BG1LY, SW_BG1LY_OFS),
        ))
    };
    let (source, transform) = match vars[SW_BG1DISPMODE + STRIDE * id] {
        0 => (whole, Affine::translate(-at)),
        1 => (part()?, Affine::IDENTITY),
        2 => {
            let corner = vec2(WIDTH, HEIGHT) * 0.5 - at * scale;
            (
                whole,
                Affine::translate(corner).after(Affine::scale(scale, scale)),
            )
        }
        3 => {
            let part = part()?;
            (part, Affine::scale(WIDTH / part.w, HEIGHT / part.h))
        }
        4 => (whole, Affine::translate(at * -0.001)),
        6 => {
            let center = size * 0.5;
            let turn = Affine::rotate(0, 0, vars[SW_BG1ROTZ + STRIDE * id]);
            let transform = Affine::about(center, vec2(scale, scale), center, turn, at - center);
            (whole, transform)
        }
        _ => return None,
    };
    Some(Placement { source, transform })
}

impl Scene {
    /// What a background shows: its buffer, or a picture of the screen.
    fn shown(&self, vars: &Vars, id: usize) -> Surface {
        for (capture, picture) in self.captures.iter().enumerate().rev() {
            if vars[SW_EFF_CAP_BUF + 2 * capture] == 1 << id
                && let Some(picture) = picture
            {
                return Surface::Screen(picture.clone());
            }
        }
        let surface = vars[SW_BG1SURF + id] as usize;
        self.backgrounds.get(surface).cloned().unwrap_or_default()
    }

    pub(super) fn draw_background(
        &mut self,
        canvas: &mut Canvas,
        vars: &mut Vars,
        id: usize,
        layer: i32,
    ) {
        let word = |index: usize| vars[index + STRIDE * id];
        if !vars.flag(SF_BG1DISP + id) || layer != word(SW_BG1PRI) {
            return;
        }
        let surface = self.shown(vars, id);
        let Some(placement) = place(vars, id, surface.size()) else {
            return;
        };
        let count = word(SW_BG1FADECT);
        let opacity = word(SW_BG1ALPHA).wrapping_add(vars[SW_BG1ALPHA_OFS + OFFSET_STRIDE * id]);
        let mut opacity = opacity as f32 / 256.0;
        let mut masked = None;
        match word(SW_BG1FADETYPE) {
            1 => opacity *= count as f32 / 256.0,
            2 if count >= 0 => {
                self.draw_shards(canvas, vars, &surface, placement, count);
                return;
            }
            2 => return,
            14 | 28 => {
                self.waves
                    .draw(canvas, &surface, opacity * count as f32 / 256.0);
                return;
            }
            kind @ (15 | 16) => {
                let softness = word(SW_BG1MASKFADERANGE);
                let file = u32::try_from(word(SW_BG1MASKNO)).unwrap_or(0);
                let mask = Mask::new(Texture::Mask(file), SCREEN, count, softness);
                masked = Some(if kind == 16 { mask.inverted() } else { mask });
            }
            23 => {
                let Some(screen) = &self.silhouette else {
                    return;
                };
                masked = Some(Mask::silhouette(screen.clone()));
            }
            _ => {}
        }
        let opacity = opacity.clamp(0.0, 1.0);
        let mut put = |surface: &Surface, source: Rect, transform| {
            let Some((paint, [r, g, b])) = surface.paint(source) else {
                return;
            };
            canvas.push(Draw {
                paint,
                target: rect(0.0, 0.0, source.w, source.h),
                transform,
                color: [r, g, b, opacity],
                clip: None,
                mask: masked.clone(),
            });
        };
        put(&surface, placement.source, placement.transform);
        for link in [SW_BGLINK, SW_BGLINK2] {
            let code = vars[link];
            let [direction, parent, child] = [16, 8, 0].map(|shift| code >> shift & 0xFF);
            if child == 0 || super::slot(parent) != id {
                continue;
            }
            let child = self.shown(vars, super::slot(child));
            // Joined pictures overlap by two pixels.
            let [w, h] = [placement.source.w, placement.source.h];
            let by = match direction {
                1 => vec2(0.0, 2.0 - h),
                2 => vec2(0.0, h - 2.0),
                3 => vec2(2.0 - w, 0.0),
                4 => vec2(w - 2.0, 0.0),
                5 => vec2(0.0, -h),
                6 => vec2(0.0, h),
                _ => continue,
            };
            let size = child.size();
            put(
                &child,
                rect(0.0, 0.0, size.x, size.y),
                placement.transform.after(Affine::translate(by)),
            );
        }
    }
}

const SHARD_COLUMNS: usize = 64;
const SHARD_ROWS: usize = 36;

/// A triangle of a shattering background.
pub struct Shard {
    /// Corners on the picture, in design pixels.
    corners: [Vec2; 3],
    center: Vec2,
    speed: Vec2,
    /// Turn per step: a quaternion, `w` first.
    turn: [f32; 4],
    /// When it starts to fade.
    fade: f32,
}

impl Scene {
    /// Breaks up a background (`1017`, or count -1 of its fade).
    pub fn shatter(&mut self, vars: &Vars, id: usize, mut random: impl FnMut(i32) -> i32) {
        let surface = self.shown(vars, id);
        let Some(Placement { source, .. }) = place(vars, id, surface.size()) else {
            return;
        };
        let cell = vec2(
            source.w / SHARD_COLUMNS as f32,
            source.h / SHARD_ROWS as f32,
        );
        let mut spread = |cell: f32, index: usize, last: usize, end: f32| {
            let jitter = random((cell + 0.5) as i32 * 10) as f32 / 10.0;
            match index {
                0 => 0.0,
                _ if index == last => end,
                _ => (cell * (index as f32 - 0.5) + jitter).clamp(0.0, end),
            }
        };
        let mut grid = Vec::new();
        for row in 0..=SHARD_ROWS {
            for column in 0..=SHARD_COLUMNS {
                let x = spread(cell.x, column, SHARD_COLUMNS, source.w);
                let y = spread(cell.y, row, SHARD_ROWS, source.h);
                grid.push(vec2(x, y));
            }
        }
        let point = |column: usize, row: usize| grid[row * (SHARD_COLUMNS + 1) + column];
        self.shards.clear();
        for row in 0..SHARD_ROWS {
            for column in 0..SHARD_COLUMNS {
                let [a, b, c, d] = [
                    point(column, row),
                    point(column + 1, row),
                    point(column, row + 1),
                    point(column + 1, row + 1),
                ];
                for corners in [[a, b, c], [b, c, d]] {
                    let xs = corners.map(|corner| corner.x);
                    let ys = corners.map(|corner| corner.y);
                    let middle = |values: [f32; 3]| {
                        (values.into_iter().fold(f32::MAX, f32::min)
                            + values.into_iter().fold(f32::MIN, f32::max))
                            / 2.0
                    };
                    let mut speed = || random(1200) as f32 / 100.0 - 6.0;
                    let speed = vec2(speed(), speed());
                    let mut angle =
                        || (random(0x400) - 0x200) as f32 * std::f32::consts::PI / 65536.0;
                    self.shards.push(Shard {
                        corners,
                        center: vec2(middle(xs), middle(ys)),
                        speed,
                        turn: quaternion([angle(), angle(), angle()]),
                        fade: (random(20) + 10) as f32,
                    });
                }
            }
        }
    }

    fn draw_shards(
        &self,
        canvas: &mut Canvas,
        vars: &mut Vars,
        surface: &Surface,
        placement: Placement,
        count: i32,
    ) {
        let count = count as f32;
        let mut vertices = Vec::with_capacity(self.shards.len() * 3);
        for shard in &self.shards {
            let opacity = (1.0 - (count - shard.fade) / 32.0).clamp(0.0, 1.0);
            if opacity == 0.0 {
                continue;
            }
            let turn = turned(shard.turn, count);
            let at = shard.center + shard.speed * count;
            for corner in shard.corners {
                vertices.push(Vertex {
                    at: at + turn.apply(corner - shard.center),
                    source: corner + placement.source.position(),
                    opacity,
                });
            }
        }
        vars.set_flag(SF_BGEXPLOSIONVISIBLE, !vertices.is_empty());
        put_mesh(canvas, surface, vertices, 1.0);
    }
}

fn put_mesh(canvas: &mut Canvas, surface: &Surface, vertices: Vec<Vertex>, opacity: f32) {
    let texture = match surface {
        Surface::File(id, _) => Some(Texture::Background(*id)),
        Surface::Screen(draws) => Some(Texture::Screen(draws.clone())),
        Surface::Color(_) => None,
        Surface::Empty => return,
    };
    let color: Color = match surface {
        Surface::Color([r, g, b]) => [*r, *g, *b, opacity],
        _ => white(opacity),
    };
    if !vertices.is_empty() {
        canvas.push(Draw {
            paint: Paint::Mesh(texture, vertices.into()),
            target: SCREEN,
            transform: Affine::IDENTITY,
            color,
            clip: None,
            mask: None,
        });
    }
}

/// From half angles about X, Y and Z, turned in that order.
fn quaternion([x, y, z]: [f32; 3]) -> [f32; 4] {
    let ((sx, cx), (sy, cy), (sz, cz)) = (x.sin_cos(), y.sin_cos(), z.sin_cos());
    [
        cx * cy * cz + sx * sy * sz,
        sx * cy * cz - cx * sy * sz,
        cx * sy * cz + sx * cy * sz,
        cx * cy * sz - sx * sy * cz,
    ]
}

/// The turn repeated `count` times, seen from straight ahead.
fn turned([w, x, y, z]: [f32; 4], count: f32) -> Affine {
    let length = (x * x + y * y + z * z).sqrt();
    if length < 1e-6 {
        return Affine::IDENTITY;
    }
    let (sin, cos) = (length.atan2(w) * count).sin_cos();
    let [x, y, z] = [x, y, z].map(|part| part / length * sin);
    Affine([
        1.0 - 2.0 * (y * y + z * z),
        2.0 * (x * y + z * cos),
        2.0 * (x * y - z * cos),
        1.0 - 2.0 * (x * x + z * z),
        0.0,
        0.0,
    ])
}

use crysirror_scene::layer::filters::{EdgeWave, WaveGrid};
pub(crate) const WAVE_GRID: WaveGrid = WaveGrid {
    columns: 160,
    rows: 90,
};
const WAVE_STEP: u16 = 2;
pub const WAVES: usize = 20;

impl Wave {
    pub(crate) fn sample(&self) -> EdgeWave {
        EdgeWave {
            edges: (self.edges & 15) as u8,
            amplitude: self.amplitude as f32,
            phase: self.phase as u16,
            frequency: self.frequency as u16,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Wave {
    /// Edges that move: 1 left, 2 right, 4 top, 8 bottom.
    pub edges: i32,
    pub amplitude: i32,
    pub phase: i32,
    pub speed: i32,
    pub frequency: i32,
}

#[derive(Default)]
pub struct Waves(Vec<Wave>);

impl Waves {
    pub fn bend(&self) -> Option<Bend> {
        (!self.0.is_empty()).then(|| Bend::Waves(self.0.clone().into()))
    }

    pub fn clear(&mut self) {
        self.0.clear();
    }

    pub fn add(&mut self, wave: Wave) {
        if self.0.len() < WAVES {
            self.0.push(wave);
        }
    }

    /// Changes the values that are not negative.
    pub fn set(&mut self, index: usize, new: Wave) {
        let Some(wave) = self.0.get_mut(index) else {
            return;
        };
        for (old, new) in [
            (&mut wave.edges, new.edges),
            (&mut wave.amplitude, new.amplitude),
            (&mut wave.phase, new.phase),
            (&mut wave.speed, new.speed),
            (&mut wave.frequency, new.frequency),
        ] {
            if new >= 0 {
                *old = new;
            }
        }
    }

    pub fn update(&mut self) {
        for wave in &mut self.0 {
            wave.phase = wave
                .phase
                .wrapping_add((wave.speed as f32 * FRAME * 60.0) as i32);
        }
    }

    fn draw(&self, canvas: &mut Canvas, surface: &Surface, opacity: f32) {
        let opacity = opacity.clamp(0.0, 1.0);
        if let (Surface::Screen(draws), Some(bend)) = (surface, self.bend()) {
            let texture = Texture::Bent(draws.clone(), bend);
            canvas.picture(texture, SCREEN, SCREEN, white(opacity));
            return;
        }
        let size = surface.size();
        let mut vertices = Vec::new();
        WAVE_GRID.triangles(
            [WIDTH, HEIGHT],
            WAVE_STEP,
            self.0.iter().map(Wave::sample),
            |[x, y], [u, v]| {
                vertices.push(Vertex {
                    at: vec2(x, y),
                    source: vec2(u * size.x, v * size.y),
                    opacity: 1.0,
                });
            },
        );
        put_mesh(canvas, surface, vertices, opacity);
    }
}
