// SPDX-License-Identifier: MPL-2.0
//! What a frame shows, as a list from back to front in design pixels (1280×720).

use crate::{
    bend::Bend,
    geometry::{Affine, Rect, Vec2, rect},
};
use std::sync::Arc;

pub const WIDTH: f32 = 1280.0;
pub const HEIGHT: f32 = 720.0;
pub const SCREEN: Rect = rect(0.0, 0.0, WIDTH, HEIGHT);

/// Red, green, blue and opacity, which pictures are multiplied by.
pub type Color = [f32; 4];
pub const WHITE: Color = [1.0; 4];

pub const fn white(opacity: f32) -> Color {
    [1.0, 1.0, 1.0, opacity]
}

pub const fn black(opacity: f32) -> Color {
    [0.0, 0.0, 0.0, opacity]
}

pub fn rgb(color: u32) -> [f32; 3] {
    [16, 8, 0].map(|shift| (color >> shift & 0xFF) as f32 / 255.0)
}

pub fn with_opacity([r, g, b]: [f32; 3], opacity: f32) -> Color {
    [r, g, b, opacity]
}

/// A picture by where it comes from; the files never change.
#[derive(Clone, Debug, PartialEq)]
pub enum Texture {
    /// A file of `SYSTEM`.
    System(u32),
    Background(u32),
    /// A mask file as gray, for [`Mask`].
    Mask(u32),
    /// The opacity of a file of `SYSTEM` as gray, for [`Mask`].
    Alpha(u32),
    /// A file of `SYSTEM` without its opacity.
    Opaque(u32),
    /// One state of a character file, put together from its tiles.
    Character {
        file: u32,
        state: u32,
    },
    /// The movie of one of the two players.
    Movie(usize),
    /// What was on the screen before.
    Screen(Arc<Vec<Draw>>),
    /// The same with an effect.
    Bent(Arc<Vec<Draw>>, Bend),
}

/// Part of a picture.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Sprite {
    pub sheet: u32,
    pub bounds: Rect,
}

pub const fn sprite(sheet: u32, x: f32, y: f32, w: f32, h: f32) -> Sprite {
    Sprite {
        sheet,
        bounds: rect(x, y, w, h),
    }
}

impl Sprite {
    /// The sprite `x` columns and `y` rows further, at the given distances.
    pub fn step(self, x: f32, y: f32) -> Self {
        Self {
            bounds: self.bounds.moved(Vec2 { x, y }),
            ..self
        }
    }
}

/// Opacity from the red channel of a picture that covers `area` of the screen:
/// `red * scale + offset`, in 0..=1. Nothing shows outside of the area. A
/// [`Texture::Screen`] covers the screen and uncovers whatever is not black on it.
#[derive(Clone, Debug, PartialEq)]
pub struct Mask {
    pub texture: Texture,
    pub area: Rect,
    pub scale: f32,
    pub offset: f32,
}

impl Mask {
    /// A mask that uncovers a picture while `count` runs from 0 to 256 and the softness
    /// of its edge.
    pub fn new(texture: Texture, area: Rect, count: i32, softness: i32) -> Self {
        let softness = if softness == 0 { 16 } else { softness.max(1) };
        let count = count.clamp(0, softness.saturating_add(256));
        let scale = 256.0 / softness as f32;
        Self {
            texture,
            area,
            scale,
            offset: (count as f32 / 255.0 - 1.0) * scale,
        }
    }

    /// Shows what lies where another picture of the screen is not black.
    pub fn silhouette(screen: Arc<Vec<Draw>>) -> Self {
        Self {
            texture: Texture::Screen(screen),
            area: SCREEN,
            scale: 1.0,
            offset: 0.0,
        }
    }

    pub fn inverted(self) -> Self {
        Self {
            scale: -self.scale,
            offset: self.offset + self.scale,
            ..self
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Paint {
    Fill,
    /// This part, in pixels, of a picture.
    Picture(Texture, Rect),
    /// Triangles, of a picture or filled; the target does not matter.
    Mesh(Option<Texture>, Arc<[Vertex]>),
}

/// A corner of a triangle.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Vertex {
    pub at: Vec2,
    /// On the picture, in pixels.
    pub source: Vec2,
    pub opacity: f32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Draw {
    pub paint: Paint,
    pub target: Rect,
    /// Applied to the target.
    pub transform: Affine,
    pub color: Color,
    pub clip: Option<Rect>,
    pub mask: Option<Mask>,
}

/// How deep the compositor lets pictures nest.
pub const DEPTH: usize = 8;

/// How deep pictures of the screen and masked parts nest.
pub fn depth(draws: &[Draw]) -> usize {
    let inside = |texture: Option<&Texture>| match texture {
        Some(Texture::Screen(inner) | Texture::Bent(inner, _)) => 1 + depth(inner),
        _ => 0,
    };
    let depths = draws.iter().map(|draw| {
        let own = inside(draw.texture());
        match &draw.mask {
            Some(mask) => 1 + own.max(inside(Some(&mask.texture))),
            None => own,
        }
    });
    depths.max().unwrap_or(0)
}

impl Draw {
    pub fn texture(&self) -> Option<&Texture> {
        match &self.paint {
            Paint::Fill => None,
            Paint::Picture(texture, _) => Some(texture),
            Paint::Mesh(texture, _) => texture.as_ref(),
        }
    }
}

#[derive(Default)]
pub struct Canvas {
    pub draws: Vec<Draw>,
}

impl Canvas {
    pub fn push(&mut self, draw: Draw) {
        if draw.color[3] > 0.0 && draw.target.w > 0.0 && draw.target.h > 0.0 {
            self.draws.push(draw);
        }
    }

    pub fn fill(&mut self, target: Rect, color: Color) {
        self.push(Draw {
            paint: Paint::Fill,
            target,
            transform: Affine::IDENTITY,
            color,
            clip: None,
            mask: None,
        });
    }

    pub fn picture(&mut self, texture: Texture, source: Rect, target: Rect, color: Color) {
        self.push(Draw {
            paint: Paint::Picture(texture, source),
            target,
            transform: Affine::IDENTITY,
            color,
            clip: None,
            mask: None,
        });
    }

    pub fn sprite(&mut self, sprite: Sprite, at: Vec2, color: Color) {
        self.sprite_to(sprite, sprite.bounds.at(at), color);
    }

    pub fn sprite_to(&mut self, sprite: Sprite, target: Rect, color: Color) {
        self.picture(Texture::System(sprite.sheet), sprite.bounds, target, color);
    }

    /// The same, uncovered by a mask.
    pub fn masked(&mut self, texture: Texture, source: Rect, target: Rect, mask: Mask) {
        self.push(Draw {
            paint: Paint::Picture(texture, source),
            target,
            transform: Affine::IDENTITY,
            color: WHITE,
            clip: None,
            mask: Some(mask),
        });
    }

    /// Changes everything that is there so far.
    pub fn bend(&mut self, bend: Bend) {
        if depth(&self.draws) < DEPTH - 1 {
            let screen = Arc::new(std::mem::take(&mut self.draws));
            self.picture(Texture::Bent(screen, bend), SCREEN, SCREEN, WHITE);
        }
    }

    /// A picture of it, unless pictures already nest too deep.
    pub fn capture(&self) -> Option<Arc<Vec<Draw>>> {
        (depth(&self.draws) < DEPTH - 2).then(|| Arc::new(self.draws.clone()))
    }

    /// Keeps what `draw` adds within a rectangle.
    pub fn clipped(&mut self, clip: Rect, draw: impl FnOnce(&mut Self)) {
        let start = self.draws.len();
        draw(self);
        for draw in &mut self.draws[start..] {
            draw.clip = Some(clip);
        }
    }
}
