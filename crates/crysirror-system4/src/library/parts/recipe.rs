//! What a look is made of, without its pictures: this is what files of the game and
//! saved games hold, and what the looks are made from again.
use super::super::{
    Desk, Outcome,
    fonts::{Fonts, Setting},
};
use super::{
    Parts,
    build::{Build, Step},
    faces::{Body, Cg, Face, Gauge, Loop, Number, Solid, Source, Writing},
    scene::Rect,
};
use anyhow::Result;

#[derive(Clone, Debug, Default)]
pub(super) enum Recipe {
    #[default]
    None,
    Cg {
        number: i32,
        name: Vec<u8>,
    },
    Text(Setting),
    Row {
        name: Vec<u8>,
        first: i32,
        count: i32,
        span: i32,
        at: i32,
    },
    /// A number with where its digits come from.
    Number(Number, Option<Source>),
    Gauge {
        vertical: bool,
        number: i32,
        rate: Option<f32>,
    },
    /// The steps, and how many were taken.
    Build(Vec<Step>, usize),
    Flash {
        name: Vec<u8>,
        frame: i32,
        stopped: bool,
    },
    Flat {
        name: Vec<u8>,
        frame: i32,
        stopped: bool,
        speed: f32,
        changed: Vec<(i32, Vec<u8>)>,
    },
    Movie(i32),
    /// A scene of the 3D engine as a text.
    Solid(Vec<u8>),
    Box([i32; 2]),
}
/// A look and the part of it that is used.
#[derive(Clone, Debug, Default)]
pub(super) struct Look {
    pub(super) recipe: Recipe,
    pub(super) area: Rect,
}
impl Look {
    pub(super) fn of(face: &Face) -> Self {
        let recipe = match &face.body {
            Body::None | Body::Control(_) => Recipe::None,
            Body::Picture(cg) => Recipe::Cg {
                number: cg.number,
                name: cg.name.clone(),
            },
            Body::Text(text) => Recipe::Text(text.setting.clone()),
            Body::Loop(row) => Recipe::Row {
                name: row.name.clone(),
                first: row.first,
                count: row.frames.len() as i32,
                span: row.span,
                at: row.at as i32,
            },
            Body::Number(number) => {
                let source = number.digits.as_ref().map(|d| d.source.clone());
                Recipe::Number(
                    Number {
                        digits: None,
                        picture: None,
                        ..number.clone()
                    },
                    source,
                )
            }
            Body::Gauge(g) => Recipe::Gauge {
                vertical: g.vertical,
                number: g.number,
                rate: g.rate,
            },
            Body::Build(build) => Recipe::Build(build.steps.clone(), build.built),
            Body::Flash(film) => Recipe::Flash {
                name: film.name.clone(),
                frame: film.frame,
                stopped: film.stopped,
            },
            Body::Flat(flat) => Recipe::Flat {
                name: flat.name.clone(),
                frame: flat.frame(),
                stopped: flat.stopped,
                speed: flat.speed,
                changed: flat
                    .changed
                    .iter()
                    .map(|(i, (name, _))| (*i as i32, name.clone()))
                    .collect(),
            },
            Body::Movie(sprite) => Recipe::Movie(*sprite),
            Body::Solid(solid) => Recipe::Solid(solid.saved.clone()),
            Body::Box => Recipe::Box(face.size),
        };
        Self {
            recipe,
            area: face.area,
        }
    }
}

impl Parts {
    /// Makes looks from what they are made of. Those that are done stay done when the
    /// call has to wait and begins again.
    pub(super) fn cook(
        &mut self,
        desk: &mut Desk<'_>,
        fonts: &mut Fonts,
        looks: &[Look],
    ) -> Outcome<Vec<Face>> {
        while let Some(look) = looks.get(self.cooked.len()) {
            let mut face = self.cook_one(desk, fonts, &look.recipe)?;
            face.area = look.area;
            self.cooked.push(face);
            self.shelf.forget_pixels();
        }
        Ok(std::mem::take(&mut self.cooked))
    }
    fn cook_one(
        &mut self,
        desk: &mut Desk<'_>,
        fonts: &mut Fonts,
        recipe: &Recipe,
    ) -> Outcome<Face> {
        let pixels = |size: [u32; 2]| size.map(|n| n as i32);
        let (body, size) = match recipe {
            Recipe::None => (Body::None, [0, 0]),
            Recipe::Cg { number, name } => {
                let found = if !name.is_empty() {
                    self.cg_called(desk, name.clone())?
                } else if *number != 0 {
                    let picture = self.shelf.cg(desk, *number)?;
                    Some(Cg {
                        number: *number,
                        name: Vec::new(),
                        picture,
                    })
                } else {
                    None
                };
                let cg = found.unwrap_or_else(|| Cg {
                    number: *number,
                    name: name.clone(),
                    picture: None,
                });
                let size = cg.picture.as_ref().map_or([0, 0], |p| pixels(p.size));
                (Body::Picture(cg), size)
            }
            Recipe::Text(setting) => {
                let drawn = self.shelf.text(desk, fonts, setting)?;
                let size = drawn.size;
                (
                    Body::Text(Box::new(Writing {
                        setting: setting.clone(),
                        drawn,
                    })),
                    size,
                )
            }
            Recipe::Row {
                name,
                first,
                count,
                span,
                at,
            } => {
                let row = if *count > 0 {
                    self.load_row(desk, name.clone(), *first, *count, *span)?
                } else {
                    None
                };
                let mut row = row.unwrap_or_else(|| Loop {
                    name: name.clone(),
                    first: *first,
                    span: *span,
                    ..Default::default()
                });
                row.at = usize::try_from(*at)
                    .unwrap_or(0)
                    .min(row.frames.len().saturating_sub(1));
                let size = row.size();
                (Body::Loop(row), size)
            }
            Recipe::Number(number, source) => {
                let mut number = number.clone();
                if let Some(source) = source {
                    number.digits = Some(self.digits(desk, fonts, source.clone())?);
                }
                let size = self.draw_number(desk, &mut number)?.unwrap_or([0, 0]);
                (Body::Number(number), size)
            }
            Recipe::Gauge {
                vertical,
                number,
                rate,
            } => {
                let picture = if *number > 0 {
                    self.shelf.cg(desk, *number)?
                } else {
                    None
                };
                let size = picture.as_ref().map_or([0, 0], |p| pixels(p.size));
                (
                    Body::Gauge(Gauge {
                        vertical: *vertical,
                        number: *number,
                        rate: *rate,
                        picture,
                    }),
                    size,
                )
            }
            Recipe::Build(steps, built) => {
                let steps_done = steps.iter().take(*built).cloned().collect();
                let (canvas, done) = self.built(
                    desk,
                    fonts,
                    &Build {
                        steps: steps_done,
                        built: 0,
                        picture: None,
                    },
                )?;
                let size = canvas.as_ref().map_or([0, 0], |c| [c.width(), c.height()]);
                let picture = canvas
                    .map(|c| self.shelf.show_canvas(desk, c))
                    .transpose()?;
                let built = if done { (*built).min(steps.len()) } else { 0 };
                (
                    Body::Build(Build {
                        steps: steps.clone(),
                        built,
                        picture,
                    }),
                    size,
                )
            }
            Recipe::Flash {
                name,
                frame,
                stopped,
            } => {
                let mut film = self.flash_called(desk, name)?.unwrap_or_default();
                film.name.clone_from(name);
                // Sounds on the way to the frame were heard already.
                film.go(*frame, &mut Vec::new());
                film.stopped = *stopped;
                let size = film.size();
                (Body::Flash(Box::new(film)), size)
            }
            Recipe::Flat {
                name,
                frame,
                stopped,
                speed,
                changed,
            } => {
                let mut flat = self.flat_called(desk, name)?.unwrap_or_default();
                for (library, name) in changed {
                    if let Some(picture) = self
                        .cg_called(desk, name.clone())?
                        .and_then(|cg| cg.picture)
                    {
                        flat.changed.insert(
                            usize::try_from(*library).unwrap_or(0),
                            (name.clone(), picture),
                        );
                    }
                }
                flat.name.clone_from(name);
                flat.begin();
                flat.go(*frame);
                (flat.stopped, flat.speed) = (*stopped, *speed);
                let size = flat.size();
                (Body::Flat(Box::new(flat)), size)
            }
            Recipe::Movie(sprite) => (Body::Movie(*sprite), [0, 0]),
            Recipe::Solid(saved) => (
                Body::Solid(Solid {
                    saved: saved.clone(),
                    ..Default::default()
                }),
                [0, 0],
            ),
            Recipe::Box(size) => (Body::Box, *size),
        };
        Ok(Face {
            body,
            size,
            ..Default::default()
        })
    }
    /// Sets a number from its digits, and gives the size of its picture.
    pub(super) fn draw_number(
        &mut self,
        desk: &mut Desk<'_>,
        number: &mut Number,
    ) -> Result<Option<[i32; 2]>> {
        let digits = number.digits.clone();
        let picture = digits.map(|d| d.set(number)).transpose()?.flatten();
        let size = picture.as_ref().map(|p| [p.width(), p.height()]);
        if let Some(picture) = picture {
            number.picture = Some(self.shelf.show_canvas(desk, picture)?);
        }
        Ok(size)
    }
}
