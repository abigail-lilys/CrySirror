//! `PartsFunc`: the functions that were added later, each with a number, whose
//! arguments and results stand in three arrays.
use super::super::{
    Answer, Canvas, Desk, Outcome,
    fonts::{Fonts, Style},
    int,
};
use super::{
    Parts,
    faces::{Body, Source},
    scene::{LOOKS, OVERLAY},
    shelf::find,
    writing,
};
use crate::assets::Class;
use anyhow::{Context, Result, ensure};
use std::sync::Arc;

/// The three arrays.
#[derive(Default)]
struct Sheet {
    ints: Vec<i32>,
    floats: Vec<f32>,
    /// Numbers of texts.
    texts: Vec<i32>,
}
impl Sheet {
    fn read(desk: &Desk<'_>) -> Result<Self> {
        let floats = desk
            .array(2)?
            .into_iter()
            .map(|n| f32::from_bits(n as u32))
            .collect();
        Ok(Self {
            ints: desk.array(1)?,
            floats,
            texts: desk.array(3)?,
        })
    }
    fn write(&self, desk: &mut Desk<'_>) -> Result<()> {
        for (i, values) in [
            (1, self.ints.clone()),
            (2, self.floats.iter().map(|f| f.to_bits() as i32).collect()),
        ] {
            let slot = desk.page(i)?;
            if !values.is_empty() {
                desk.machine.heap.page_mut(slot)?.values = values;
            }
        }
        Ok(())
    }
    fn text(&self, desk: &Desk<'_>, i: usize) -> Result<Vec<u8>> {
        let bytes = desk
            .machine
            .heap
            .string(*self.texts.get(i).context("a text is missing")?)?;
        Ok(bytes.split(|b| *b == 0).next().unwrap_or(&[]).to_vec())
    }
    fn set_text(&self, desk: &mut Desk<'_>, i: usize, text: Vec<u8>) -> Result<()> {
        desk.machine.heap.set_string(
            *self.texts.get(i).context("a text is missing")?,
            Arc::new(text),
        )
    }
}
/// How many numbers, fractions and texts a function has at least.
fn needs(function: i32) -> [usize; 3] {
    match function {
        0..=2 | 5 | 6 => [1, 0, 0],
        3 | 4 | 7 | 45 | 46 | 48 | 60 | 95..=98 => [2, 0, 0],
        9 => [2, 0, 1],
        10 | 15 | 23 | 41 => [1, 0, 1],
        16 => [3, 0, 2],
        18 | 42 => [2, 0, 1],
        17 | 19 | 20 | 21 | 26 | 27 | 29 => [1, 0, 2],
        28 => [1, 0, 3],
        31 => [1, 0, 4],
        43 | 44 => [1, 1, 0],
        94 => [5, 0, 0],
        106 => [6, 0, 0],
        112 => [2, 0, 1],
        114 | 127 => [10, 2, 0],
        115 | 116 | 129 | 166 => [3, 0, 0],
        158 => [2, 1, 0],
        162 => [32, 2, 2],
        165 => [8, 0, 0],
        _ => [0; 3],
    }
}
fn look(number: i32) -> Option<usize> {
    number
        .checked_sub(1)
        .and_then(|n| usize::try_from(n).ok())
        .filter(|n| *n < LOOKS)
}

impl Parts {
    pub(super) fn numbered_function(&mut self, desk: &mut Desk<'_>, fonts: &mut Fonts) -> Answer {
        let mut sheet = Sheet::read(desk)?;
        let mut function = desk.int(0)?;
        if self.rules.early_numbers && function > 2 {
            function += 3;
        }
        let has = [sheet.ints.len(), sheet.floats.len(), sheet.texts.len()];
        let fits = needs(function)
            .iter()
            .zip(has)
            .all(|(needs, has)| *needs <= has);
        if !fits {
            Err(anyhow::anyhow!(
                "PartsFunc {function} with too few values: {has:?}"
            ))?;
        }
        let known = self.numbered(function, &mut sheet, desk, fonts)?;
        sheet.write(desk)?;
        if !known {
            log::warn!("System4 parts: PartsFunc has no function {function}");
        }
        int(known.into())
    }
    fn numbered(
        &mut self,
        function: i32,
        sheet: &mut Sheet,
        desk: &mut Desk<'_>,
        fonts: &mut Fonts,
    ) -> Outcome<bool> {
        let n = |i: usize| sheet.ints.get(i).copied().unwrap_or(0);
        let number = n(0);
        match function {
            0 => {
                let layers = self.scene.controllers.hidden.len();
                let is = number == OVERLAY || usize::try_from(number).is_ok_and(|n| n < layers);
                if !is {
                    Err(anyhow::anyhow!("there is no layer {number}"))?;
                }
                self.scene.controllers.active = number;
            }
            1 => sheet.ints[0] = self.scene.controllers.active,
            2 => sheet.ints[0] = OVERLAY,
            // Layers are numbered as they stand.
            3 | 4 => sheet.ints[1] = number,
            5 => sheet.ints[0] = self.scene.controllers.hidden.len() as i32,
            6 => self.pause_motion(number != 0),
            7 => self.scene.part(number).want_save = n(1) != 0,
            9 => {
                let name = sheet.text(desk, 0)?;
                sheet.ints[1] = thumbnail(desk, &name, number)?.into();
            }
            21 => {
                let (name, file) = (sheet.text(desk, 0)?, sheet.text(desk, 1)?);
                sheet.ints[0] = self.open_activity(desk, fonts, name, &file)?.into();
            }
            23 => {
                sheet.ints[0] = find(desk, Class::Pact, &sheet.text(desk, 0)?)?
                    .is_some()
                    .into()
            }
            10 | 15..=20 | 26..=29 | 31 | 41 | 42 => {
                let count = needs(function)[2] - usize::from(matches!(function, 16 | 20 | 28 | 31));
                let texts = (0..count)
                    .map(|i| sheet.text(desk, i))
                    .collect::<Result<Vec<_>>>()?;
                let (value, name) = self.ask_activity(function, &texts, number);
                match function {
                    16 => {
                        (sheet.ints[1], sheet.ints[2]) = (value, i32::from(value != 0));
                        if value != 0 {
                            sheet.set_text(desk, count, name)?;
                        }
                    }
                    20 | 28 | 31 => sheet.set_text(desk, count, name)?,
                    18 | 42 => sheet.ints[1] = value,
                    _ => sheet.ints[0] = value,
                }
            }
            43 | 44 => {
                let at = self
                    .scene
                    .get(number)
                    .map_or(0, |p| p.all.at[function as usize - 43]);
                sheet.floats[0] = at as f32;
            }
            45 => sheet.ints[1] = self.scene.get(number).map_or(0, |p| p.all.z),
            46 => sheet.ints[1] = self.highest(number),
            48 => self.scene.part(number).locked = n(1) != 0,
            60 => {
                self.scene.part(n(1)).wants = Some(number);
                self.scene.touch(n(1));
            }
            94 => {
                let mut layout = self.layout(number);
                layout.padding = [n(1), n(2), n(3), n(4)];
                self.set_layout(number, layout);
            }
            95..=98 => sheet.ints[1] = self.layout(number).padding[function as usize - 95],
            106 => {
                if let Some(look) = look(n(5)) {
                    sheet.ints[1..5].copy_from_slice(&self.scene.part(number).faces[look].area);
                }
            }
            112 | 114 | 115 | 116 => {
                let at = if function == 114 { 9 } else { 1 };
                let Some(look) = look(n(at)) else {
                    return Ok(true);
                };
                let text = writing::setting(&self.scene, number, look);
                let style = text.style;
                match function {
                    112 => sheet.set_text(desk, 0, text.text)?,
                    114 => {
                        let [r, g, b] = style.color.map(i32::from);
                        let [er, eg, eb] = style.edge_color.map(i32::from);
                        sheet.ints[1..9].copy_from_slice(&[
                            style.face,
                            style.size as i32,
                            r,
                            g,
                            b,
                            er,
                            eg,
                            eb,
                        ]);
                        sheet.floats[..2].copy_from_slice(&[style.bold, style.edge]);
                    }
                    115 => sheet.ints[2] = style.spacing as i32,
                    _ => sheet.ints[2] = text.line_space,
                }
            }
            127 | 129 => {
                let Some(look) = look(n(if function == 127 { 9 } else { 2 })) else {
                    return Ok(true);
                };
                let mut shown = self.number_of(number, look);
                let mut font = shown.digits.as_ref().and_then(|d| match &d.source {
                    Source::Font(style, _) => Some(*style),
                    _ => None,
                });
                if function == 127 {
                    let color = |at: usize| [n(at), n(at + 1), n(at + 2)].map(super::byte);
                    font = Some(Style {
                        face: n(1),
                        size: n(2) as f32,
                        weight: (sheet.floats[0] * 1000.0) as i32,
                        bold: sheet.floats[0],
                        edge: sheet.floats[1],
                        color: color(3),
                        edge_color: color(6),
                        ..Default::default()
                    });
                } else {
                    shown.wide = n(1) != 0;
                }
                if let Some(style) = font {
                    shown.digits =
                        Some(self.digits(desk, fonts, Source::Font(style, shown.wide))?);
                }
                self.set_number(desk, number, look, shown)?;
            }
            158 => {
                if let Some(look) = look(n(1)) {
                    self.scene.part(number).flat(look).speed = sheet.floats[0];
                }
            }
            162 => {
                let (text, cg) = (sheet.text(desk, 0)?, sheet.text(desk, 1)?);
                self.add_step(desk, &sheet.ints, &sheet.floats, text, cg)?;
            }
            165 => sheet.ints[7] = self.begin_film(desk, &sheet.ints)?.into(),
            166 => {
                let face = self
                    .scene
                    .get(number)
                    .zip(look(n(1)))
                    .map(|(p, look)| &p.faces[look].body);
                sheet.ints[2] = if let Some(Body::Movie(sprite)) = face {
                    *sprite
                } else {
                    -1
                };
            }
            _ => return Ok(false),
        }
        Ok(true)
    }
    /// The height of the highest of a part and all that belong to it.
    fn highest(&self, number: i32) -> i32 {
        let Some(part) = self.scene.get(number) else {
            return 0;
        };
        let (mut top, mut open) = (part.all.z, part.children.clone());
        while let Some(part) = open.pop().and_then(|n| self.scene.get(n)) {
            top = top.max(part.all.z);
            open.extend(&part.children);
        }
        top
    }
    /// Gives a part a hidden sprite that a film can be drawn to.
    fn begin_film(&mut self, desk: &mut Desk<'_>, n: &[i32]) -> Result<bool> {
        let (number, size) = (n[0], [n[1], n[2]]);
        let Some(look) = look(n[6]) else {
            return Ok(false);
        };
        if size.iter().any(|n| !(1..=8192).contains(n)) {
            return Ok(false);
        }
        let sprites = desk
            .bridge
            .sact
            .as_mut()
            .and_then(|s| s.sprites.as_mut())
            .context("sprites are not ready")?;
        let sprite = sprites.unused(0)?;
        sprites.create(
            desk.owner,
            sprite,
            size.map(|n| n as u32),
            [n[3], n[4], n[5], 255],
            desk.host,
        )?;
        sprites.update(desk.owner, sprite, desk.host, |s| {
            s.visible = false;
            Ok(())
        })?;
        self.films.push((number, sprite));
        let part = self.scene.part(number);
        *part.face(look) = super::Face::new(Body::Movie(sprite));
        part.resize(look, size);
        Ok(true)
    }
}
/// Writes a smaller picture of what the window shows.
fn thumbnail(desk: &mut Desk<'_>, name: &[u8], factor: i32) -> Outcome<bool> {
    let Some(window) = desk.sprite(-1)? else {
        return Ok(false);
    };
    let (owner, factor) = (desk.owner, factor.clamp(1, 64));
    let bytes = desk.work(move |cancel| {
        let small = shrink(&window, factor)?;
        let cx = crysirror_resource::DecodeContext::new(owner).with_cancellation(cancel.clone());
        let options = crysirror_formats_arc::qnt::QntEncodeOptions {
            version: 2,
            origin: [0, 0],
            color_plane: true,
            alpha_plane: false,
        };
        Ok(crysirror_formats_arc::qnt::encode_rgba_with(
            small.size,
            &small.pixels,
            options,
            &cx,
        )?)
    })?;
    desk.write_file(name, bytes.as_ref().clone())
}
/// Every pixel is the mean of a square.
fn shrink(from: &Canvas, factor: i32) -> Result<Canvas> {
    let (w, h) = (from.width() / factor, from.height() / factor);
    ensure!(w > 0 && h > 0, "a picture of the screen without a size");
    let mut out = Canvas::new([w as u32, h as u32], [0, 0, 0, 255])?;
    let area = (factor * factor) as u32;
    for y in 0..h {
        for x in 0..w {
            let mut sum = [0u32; 3];
            for at in 0..factor * factor {
                if let Some(p) = from.pixel(x * factor + at % factor, y * factor + at / factor) {
                    for (sum, v) in sum.iter_mut().zip(p) {
                        *sum += u32::from(v);
                    }
                }
            }
            out.with(x, y, |p| {
                p[..3].copy_from_slice(&sum.map(|v| (v / area) as u8))
            });
        }
    }
    Ok(out)
}
