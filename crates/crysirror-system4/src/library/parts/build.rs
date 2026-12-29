//! Pictures that a script puts together from steps: fills, cut out pictures, texts.
use super::super::{
    Answer, Canvas, Desk, Outcome,
    canvas::Mode,
    fonts::{Fonts, Setting},
    truth,
};
use super::{
    Parts,
    faces::{font, look},
    scene::Rect,
    shelf::{Shown, find},
};
use crate::assets::Class;
use anyhow::{Context, Result};
use std::sync::Arc;

#[derive(Clone, Debug, Default)]
pub(super) struct Build {
    pub(super) steps: Vec<Step>,
    /// How many of them the picture has.
    pub(super) built: usize,
    pub(super) picture: Option<Arc<Shown>>,
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Fill {
    Color,
    /// Mixed with what is there.
    Mixed,
    Alpha,
    Both,
    Frame,
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Filter {
    Gray,
    Add,
    Multiply,
}
#[derive(Clone, Debug, PartialEq)]
pub(super) enum Step {
    Create([i32; 2]),
    Picture(Vec<u8>),
    Fill {
        how: Fill,
        rect: Rect,
        color: [u8; 4],
    },
    /// From the upper colour to the lower one.
    Shades {
        rect: Rect,
        top: [u8; 3],
        bottom: [u8; 3],
    },
    Line {
        from: [i32; 2],
        to: [i32; 2],
        color: [u8; 4],
    },
    Cut {
        name: Vec<u8>,
        to: Rect,
        from: Rect,
        scaled: bool,
        copy: bool,
    },
    Text {
        at: [i32; 2],
        setting: Setting,
        copy: bool,
    },
    /// The whole picture when there is no rectangle.
    Filter {
        how: Filter,
        rect: Option<Rect>,
        color: [u8; 3],
    },
}
fn rgb(desk: &Desk<'_>, at: usize) -> Result<[u8; 3]> {
    Ok(desk.ints(at)?.map(|n: i32| n as u8))
}

impl Parts {
    pub(super) fn builds(&mut self, name: &str, desk: &mut Desk<'_>, fonts: &mut Fonts) -> Answer {
        if name == "AddCreateCGToProcess" {
            let cg = desk.text(1)?;
            return self.add_picture(desk, 2, cg.clone(), Step::Picture(cg));
        }
        let Some(what) = name.strip_suffix("ToPartsConstructionProcess").or_else(|| {
            name.strip_suffix("ToPartsConstructionProcess2")
                .or_else(|| name.strip_suffix("PartsConstructionProcess"))
        }) else {
            return Ok(None);
        };
        let last = desk
            .count()
            .checked_sub(1)
            .context("a call without a part")?;
        let Some(look) = look(desk, last)? else {
            return truth(false);
        };
        let number = desk.int(0)?;
        let color = |at, alpha| -> Result<[u8; 4]> {
            let [r, g, b] = rgb(desk, at)?;
            Ok([r, g, b, alpha])
        };
        let step = match what {
            "Clear" => {
                let build = self.scene.part(number).build(look);
                (build.steps, build.built) = (Vec::new(), 0);
                return truth(true);
            }
            "Build" => return self.build(desk, fonts, number, look),
            // One without room for alpha is opaque here, which looks the same.
            "AddCreate" | "AddCreatePixelOnly" => Step::Create(desk.ints(1)?),
            "AddFill" => Step::Fill {
                how: Fill::Color,
                rect: desk.ints(1)?,
                color: color(5, 255)?,
            },
            "AddDrawRect" => Step::Fill {
                how: Fill::Frame,
                rect: desk.ints(1)?,
                color: color(5, 255)?,
            },
            "AddFillAlphaColor" => Step::Fill {
                how: Fill::Mixed,
                rect: desk.ints(1)?,
                color: color(5, desk.int(8)? as u8)?,
            },
            "AddFillWithAlpha" => Step::Fill {
                how: Fill::Both,
                rect: desk.ints(1)?,
                color: color(5, desk.int(8)? as u8)?,
            },
            "AddFillAMap" => Step::Fill {
                how: Fill::Alpha,
                rect: desk.ints(1)?,
                color: [0, 0, 0, desk.int(5)? as u8],
            },
            "AddFillGradationHorizon" => Step::Shades {
                rect: desk.ints(1)?,
                top: rgb(desk, 5)?,
                bottom: rgb(desk, 8)?,
            },
            "AddDrawLine" => {
                let [x0, y0, x1, y1] = desk.ints(1)?;
                Step::Line {
                    from: [x0, y0],
                    to: [x1, y1],
                    color: color(5, desk.int(8)? as u8)?,
                }
            }
            "AddGrayFilter" => Step::Filter {
                how: Filter::Gray,
                rect: (!desk.flag(5)?).then(|| desk.ints(1)).transpose()?,
                color: [0; 3],
            },
            "AddAddFilter" | "AddMulFilter" => Step::Filter {
                how: if what == "AddAddFilter" {
                    Filter::Add
                } else {
                    Filter::Multiply
                },
                rect: (!desk.flag(8)?).then(|| desk.ints(1)).transpose()?,
                color: rgb(desk, 5)?,
            },
            "AddDrawCutCG" | "AddCopyCutCG" => {
                let cg = desk.text(1)?;
                let [dx, dy] = desk.ints(2)?;
                let copy = what == "AddCopyCutCG";
                // Nine arguments give one size for both; twelve have two sizes and a way to scale.
                let step = if desk.count() >= 12 {
                    let [dw, dh, sx, sy, sw, sh] = desk.ints(4)?;
                    Step::Cut {
                        name: cg.clone(),
                        to: [dx, dy, dw, dh],
                        from: [sx, sy, sw, sh],
                        scaled: false,
                        copy,
                    }
                } else {
                    let [sx, sy, w, h] = desk.ints(4)?;
                    Step::Cut {
                        name: cg.clone(),
                        to: [dx, dy, w, h],
                        from: [sx, sy, w, h],
                        scaled: false,
                        copy,
                    }
                };
                return self.add_picture(desk, last, cg, step);
            }
            "AddDrawText" | "AddCopyText" => {
                let mut style = font(desk, 4)?;
                style.weight = 0;
                // The second form has fractions and draws characters closer together.
                let second = desk.count() > 18;
                style.spacing = desk.real(15)?;
                let mut setting = Setting::new(style, desk.text(3)?);
                if second {
                    setting.x_offset = desk.float(16)?;
                    setting.style.scale_x = desk.float(17)?;
                    setting.style.space_scale_x = desk.float(18)?;
                    setting.line_space = desk.int(19)?;
                    setting.room = false;
                } else {
                    setting.line_space = desk.int(16)?;
                }
                Step::Text {
                    at: desk.ints(1)?,
                    setting,
                    copy: what == "AddCopyText",
                }
            }
            _ => return Ok(None),
        };
        self.scene.part(number).build(look).steps.push(step);
        truth(true)
    }
    /// Adds a step that needs a picture, which must be there.
    fn add_picture(&mut self, desk: &mut Desk<'_>, at: usize, name: Vec<u8>, step: Step) -> Answer {
        let Some(look) = look(desk, at)? else {
            return truth(false);
        };
        if find(desk, Class::Cg, &name)?.is_none() {
            log::warn!(
                "System4 parts: there is no picture {}",
                desk.code_page().readable(&name)
            );
            return truth(false);
        }
        self.scene.part(desk.int(0)?).build(look).steps.push(step);
        truth(true)
    }
    /// A step as the numbers of one call that has them all.
    pub(super) fn add_step(
        &mut self,
        desk: &Desk<'_>,
        n: &[i32],
        floats: &[f32],
        text: Vec<u8>,
        cg: Vec<u8>,
    ) -> Result<()> {
        let color = |at: usize| [n[at] as u8, n[at + 1] as u8, n[at + 2] as u8];
        let [r, g, b] = color(14);
        let (alpha, rect, from) = (
            n[17] as u8,
            [n[8], n[9], n[12], n[13]],
            [n[4], n[5], n[6], n[7]],
        );
        let fill = |how, a| Step::Fill {
            how,
            rect,
            color: [r, g, b, a],
        };
        let whole = (n[31] == 0).then_some(rect);
        let step = match n[2] {
            0 | 1 => Step::Create([n[12], n[13]]),
            2 => Step::Picture(cg.clone()),
            3 => fill(Fill::Color, 255),
            4 => fill(Fill::Mixed, alpha),
            5 => fill(Fill::Alpha, alpha),
            6 => fill(Fill::Both, alpha),
            7 | 8 => {
                let style = super::super::fonts::Style {
                    face: n[23],
                    size: n[24] as f32,
                    weight: 0,
                    color: color(25),
                    edge_color: color(28),
                    bold: floats[0],
                    edge: floats[1],
                    spacing: n[21] as f32,
                    ..Default::default()
                };
                let mut setting = Setting::new(style, text);
                setting.line_space = n[22];
                Step::Text {
                    at: [n[8], n[9]],
                    setting,
                    copy: n[2] == 8,
                }
            }
            10 => fill(Fill::Frame, 255),
            11..=14 => Step::Cut {
                name: cg.clone(),
                to: rect,
                from,
                scaled: n[2] >= 13,
                copy: n[2] % 2 == 0,
            },
            15 => Step::Filter {
                how: Filter::Gray,
                rect: whole,
                color: [0; 3],
            },
            16 => Step::Filter {
                how: Filter::Add,
                rect: whole,
                color: [r, g, b],
            },
            17 => Step::Filter {
                how: Filter::Multiply,
                rect: whole,
                color: [r, g, b],
            },
            18 => Step::Line {
                from: [n[8], n[9]],
                to: [n[10], n[11]],
                color: [r, g, b, alpha],
            },
            other => {
                // The numbers of a fill from one colour to another are not known.
                log::warn!("System4 parts: no building step {other}");
                return Ok(());
            }
        };
        let look = n[1]
            .checked_sub(1)
            .and_then(|l| usize::try_from(l).ok())
            .filter(|l| *l < super::scene::LOOKS);
        let Some(look) = look else {
            return Ok(());
        };
        if matches!(step, Step::Picture(_) | Step::Cut { .. })
            && find(desk, Class::Cg, &cg)?.is_none()
        {
            log::warn!(
                "System4 parts: there is no picture {}",
                desk.code_page().readable(&cg)
            );
            return Ok(());
        }
        self.scene.part(n[0]).build(look).steps.push(step);
        Ok(())
    }
    /// Takes the steps that were added since the last time.
    fn build(
        &mut self,
        desk: &mut Desk<'_>,
        fonts: &mut Fonts,
        number: i32,
        look: usize,
    ) -> Answer {
        let build = self.scene.part(number).build(look).clone();
        let (picture, done) = self.built(desk, fonts, &build)?;
        self.set_built(desk, number, look, build.steps, picture, done)?;
        truth(done)
    }
    pub(super) fn set_built(
        &mut self,
        desk: &mut Desk<'_>,
        number: i32,
        look: usize,
        steps: Vec<Step>,
        picture: Option<Canvas>,
        done: bool,
    ) -> Result<()> {
        let size = picture.as_ref().map(|p| [p.width(), p.height()]);
        let shown = picture
            .map(|p| self.shelf.show_canvas(desk, p))
            .transpose()?;
        let part = self.scene.part(number);
        let built = if done { steps.len() } else { 0 };
        *part.build(look) = Build {
            steps,
            built,
            picture: shown,
        };
        if let Some(size) = size {
            part.resize(look, size);
        }
        Ok(())
    }
    /// The picture after all steps; `false` when one of them could not be taken.
    pub(super) fn built(
        &mut self,
        desk: &mut Desk<'_>,
        fonts: &mut Fonts,
        build: &Build,
    ) -> Outcome<(Option<Canvas>, bool)> {
        let mut canvas = build
            .picture
            .as_ref()
            .map(|p| p.canvas())
            .transpose()?
            .flatten();
        for step in build.steps.iter().skip(build.built) {
            match step {
                Step::Create(size) => {
                    if size.iter().any(|n| *n <= 0) {
                        return Ok((canvas, false));
                    }
                    canvas = Some(Canvas::new(size.map(|n| n as u32), [0, 0, 0, 255])?);
                    continue;
                }
                Step::Picture(name) => {
                    let number = find(desk, Class::Cg, name)?;
                    let Some(picture) = number
                        .map(|n| self.shelf.pixels(desk, n))
                        .transpose()?
                        .flatten()
                    else {
                        return Ok((canvas, false));
                    };
                    canvas = Some(picture.as_ref().clone());
                    continue;
                }
                _ => {}
            }
            let Some(canvas) = canvas.as_mut() else {
                return Ok((None, false));
            };
            match step {
                Step::Create(_) | Step::Picture(_) => {}
                Step::Fill { how, rect, color } => fill(canvas, *how, *rect, *color),
                Step::Shades { rect, top, bottom } => shades(canvas, *rect, *top, *bottom),
                Step::Line { from, to, color } => {
                    canvas.line(*from, *to, |p| p.copy_from_slice(color))
                }
                Step::Cut {
                    name,
                    to,
                    from,
                    scaled,
                    copy,
                } => {
                    let number = find(desk, Class::Cg, name)?;
                    let Some(picture) = number
                        .map(|n| self.shelf.pixels(desk, n))
                        .transpose()?
                        .flatten()
                    else {
                        return Ok((Some(canvas.clone()), false));
                    };
                    if !cut(canvas, &picture, *to, *from, *scaled, *copy) {
                        return Ok((Some(canvas.clone()), false));
                    }
                }
                Step::Text { at, setting, copy } => {
                    let mut y = at[1];
                    for line in setting.text.split(|b| *b == b'\n') {
                        let line = Setting {
                            text: line.to_vec(),
                            ..setting.clone()
                        };
                        let block = self.shelf.letters(desk, fonts, &line)?;
                        if *copy {
                            let s = &line.style;
                            let [r, g, b] = s.edge_color;
                            let size = [
                                (line.x_offset + block.size[0] as f32).ceil() as i32,
                                (s.size + s.edge * 2.0).ceil() as i32,
                            ];
                            canvas.fill([at[0], y, size[0], size[1]], [r, g, b, 0], Mode::Both);
                        }
                        if let Some(picture) = &block.picture {
                            let to = [at[0] + block.offset[0], y + block.offset[1]];
                            canvas.copy(
                                to,
                                picture,
                                picture.bounds(),
                                if *copy {
                                    Mode::Drawn
                                } else {
                                    Mode::BLEND_ALPHA
                                },
                            );
                        }
                        y = y
                            .saturating_add(line.height())
                            .saturating_add(line.line_space);
                    }
                }
                Step::Filter { how, rect, color } => {
                    filter(canvas, *how, rect.unwrap_or(canvas.bounds()), *color)
                }
            }
        }
        Ok((canvas, true))
    }
}
fn fill(canvas: &mut Canvas, how: Fill, rect: Rect, color: [u8; 4]) {
    let mode = match how {
        Fill::Color => Mode::Color,
        Fill::Mixed => Mode::BLEND_ALPHA,
        Fill::Alpha => Mode::Alpha,
        Fill::Both => Mode::Both,
        Fill::Frame => {
            let [x, y, w, h] = rect;
            if w != 0 && h != 0 {
                let (right, low) = (x.saturating_add(w - 1), y.saturating_add(h - 1));
                for (from, to) in [
                    ([x, y], [right, y]),
                    ([x, y], [x, low]),
                    ([right, y], [right, low]),
                    ([x, low], [right, low]),
                ] {
                    canvas.line(from, to, |p| p[..3].copy_from_slice(&color[..3]));
                }
            }
            return;
        }
    };
    canvas.fill(rect, color, mode);
}
fn shades(canvas: &mut Canvas, [x, y, w, h]: Rect, top: [u8; 3], bottom: [u8; 3]) {
    for row in 0..h.min(canvas.height().saturating_sub(y)) {
        let part = row as f32 / (h - 1).max(1) as f32;
        let [r, g, b] = [0, 1, 2].map(|i| {
            (f32::from(top[i]) + (f32::from(bottom[i]) - f32::from(top[i])) * part).round() as u8
        });
        canvas.fill([x, y + row, w, 1], [r, g, b, 255], Mode::Color);
    }
}
/// Copies a part of a picture. `false` when that part is not in the picture.
fn cut(
    canvas: &mut Canvas,
    picture: &Canvas,
    to: Rect,
    from: Rect,
    scaled: bool,
    copy: bool,
) -> bool {
    let [mut sx, mut sy, mut sw, mut sh] = from;
    if !scaled {
        (sw, sh) = (sw.max(to[2]), sh.max(to[3]));
    }
    let (right, low) = (
        sx.saturating_add(sw).min(picture.width()),
        sy.saturating_add(sh).min(picture.height()),
    );
    (sx, sy) = (sx.max(0), sy.max(0));
    (sw, sh) = (right - sx, low - sy);
    if sw <= 0 || sh <= 0 {
        return false;
    }
    let to = if scaled { to } else { [to[0], to[1], sw, sh] };
    canvas.stretch(
        to,
        picture,
        [sx, sy, sw, sh],
        if copy { Mode::Both } else { Mode::BLEND_ALPHA },
    );
    true
}
fn filter(canvas: &mut Canvas, how: Filter, [x, y, w, h]: Rect, color: [u8; 3]) {
    for y in y.max(0)..y.saturating_add(h).min(canvas.height()) {
        for x in x.max(0)..x.saturating_add(w).min(canvas.width()) {
            canvas.with(x, y, |p| match how {
                Filter::Gray => {
                    let from = [p[0], p[1], p[2], p[3]];
                    Mode::Gray { alpha: false }.apply(p, from);
                }
                Filter::Add => p
                    .iter_mut()
                    .zip(color)
                    .for_each(|(p, c)| *p = p.saturating_add(c)),
                Filter::Multiply => {
                    p.iter_mut()
                        .zip(color)
                        .for_each(|(p, c)| *p = ((u16::from(*p) * u16::from(c) + 127) / 255) as u8);
                }
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn steps_change_colour_and_alpha_as_named() {
        let mut c = Canvas::new([4, 3], [0, 0, 0, 255]).unwrap();
        fill(&mut c, Fill::Alpha, [0, 0, 4, 3], [9, 9, 9, 0]);
        fill(&mut c, Fill::Color, [0, 0, 1, 1], [10, 20, 30, 255]);
        assert_eq!(c.pixel(0, 0), Some([10, 20, 30, 0]));
        fill(&mut c, Fill::Both, [1, 0, 1, 1], [1, 2, 3, 4]);
        assert_eq!(c.pixel(1, 0), Some([1, 2, 3, 4]));
        fill(&mut c, Fill::Frame, [0, 0, 4, 3], [50, 50, 50, 255]);
        assert_eq!(
            [c.pixel(3, 2), c.pixel(1, 1)].map(|p| p.unwrap()[0]),
            [50, 0]
        );
        shades(&mut c, [0, 0, 1, 3], [0, 0, 0], [100, 0, 0]);
        assert_eq!([0, 1, 2].map(|y| c.pixel(0, y).unwrap()[0]), [0, 50, 100]);
        filter(&mut c, Filter::Add, [0, 2, 1, 1], [200, 5, 0]);
        assert_eq!(c.pixel(0, 2).unwrap()[..2], [255, 5]);
        filter(&mut c, Filter::Multiply, [0, 0, 4, 3], [0, 255, 255]);
        assert_eq!(c.pixel(0, 2).unwrap()[..2], [0, 5]);
    }
    #[test]
    fn a_cut_picture_keeps_to_its_own_edges() {
        let mut picture = Canvas::new([2, 2], [7, 7, 7, 255]).unwrap();
        picture.with(1, 0, |p| p[0] = 9);
        let mut c = Canvas::new([4, 2], [0, 0, 0, 255]).unwrap();
        // Without scaling the larger size counts, up to the edge of the picture.
        assert!(cut(
            &mut c,
            &picture,
            [1, 0, 1, 1],
            [1, 0, 9, 9],
            false,
            true
        ));
        assert_eq!([0, 1, 2].map(|x| c.pixel(x, 0).unwrap()[0]), [0, 9, 0]);
        assert!(cut(
            &mut c,
            &picture,
            [0, 0, 4, 2],
            [0, 0, 2, 2],
            true,
            true
        ));
        assert_eq!(
            [0, 1, 2, 3].map(|x| c.pixel(x, 0).unwrap()[0]),
            [7, 7, 9, 9]
        );
        assert!(!cut(
            &mut c,
            &picture,
            [0, 0, 4, 2],
            [5, 0, 2, 2],
            true,
            true
        ));
    }
}
