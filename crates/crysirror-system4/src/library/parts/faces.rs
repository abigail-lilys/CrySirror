//! What a look of a part shows, and the calls that say so: pictures, picture
//! rows, gauges and numbers.
use super::super::{
    Answer, Canvas, Desk, Outcome,
    canvas::Mode,
    fonts::{Fonts, Setting, Style},
    int, nothing, text, truth,
};
use super::{
    Parts,
    build::Build,
    flash::Flash,
    flat::Flat,
    scene::{Part, Rect, align},
    shelf::{Drawn, Shown, exists, find},
};
use crate::assets::Class;
use anyhow::Result;
use std::sync::Arc;

#[derive(Debug, Default)]
pub(super) struct Face {
    pub(super) body: Body,
    pub(super) size: [i32; 2],
    /// From the part's place to the upper left corner of the picture.
    pub(super) offset: [i32; 2],
    pub(super) hitbox: Rect,
    /// The rectangle of the picture that is used; one without a size is all of it.
    pub(super) area: Rect,
}
#[derive(Debug, Default)]
pub(super) enum Body {
    #[default]
    None,
    Picture(Cg),
    Text(Box<Writing>),
    Loop(Loop),
    Number(Number),
    Gauge(Gauge),
    Build(Build),
    Flash(Box<Flash>),
    Flat(Box<Flat>),
    /// The sprite that a film is drawn to.
    Movie(i32),
    /// A scene of the 3D engine.
    Solid(Solid),
    /// Only a place for the pointer.
    Box,
    /// The look of a button, a check box or a scroll bar.
    Control(Option<Arc<Shown>>),
}
#[derive(Clone, Debug, Default)]
pub(super) struct Solid {
    /// Its number in the 3D engine.
    pub(super) scene: Option<i32>,
    pub(super) picture: Option<Arc<Shown>>,
    pub(super) paused: bool,
    /// The scene as a text: for a save that is being written, or out of one.
    pub(super) saved: Vec<u8>,
}
#[derive(Clone, Debug, Default)]
pub(super) struct Cg {
    pub(super) number: i32,
    pub(super) name: Vec<u8>,
    pub(super) picture: Option<Arc<Shown>>,
}
#[derive(Clone, Debug)]
pub(super) struct Writing {
    pub(super) setting: Setting,
    pub(super) drawn: Drawn,
}
impl Default for Writing {
    fn default() -> Self {
        Self {
            setting: Setting::new(Style::default(), Vec::new()),
            drawn: Drawn::default(),
        }
    }
}
/// Pictures that follow each other.
#[derive(Clone, Debug, Default)]
pub(super) struct Loop {
    /// The name with a place for the number, or nothing when numbers were given.
    pub(super) name: Vec<u8>,
    pub(super) first: i32,
    pub(super) span: i32,
    pub(super) elapsed: i32,
    pub(super) at: usize,
    pub(super) frames: Vec<Arc<Shown>>,
}
impl Loop {
    pub(super) fn size(&self) -> [i32; 2] {
        [0, 1].map(|axis| {
            self.frames
                .iter()
                .map(|f| f.size[axis] as i32)
                .max()
                .unwrap_or(0)
        })
    }
    pub(super) fn step(&mut self, passed: i32) -> bool {
        if passed <= 0 || self.frames.is_empty() {
            return false;
        }
        let (span, elapsed) = (self.span.max(1), self.elapsed.saturating_add(passed));
        self.elapsed = elapsed % span;
        self.at = (self.at + (elapsed / span) as usize) % self.frames.len();
        elapsed >= span
    }
}
#[derive(Clone, Debug, Default)]
pub(super) struct Gauge {
    pub(super) vertical: bool,
    pub(super) number: i32,
    /// How much of it shows; all of it before a script has said so.
    pub(super) rate: Option<f32>,
    pub(super) picture: Option<Arc<Shown>>,
}
impl Gauge {
    /// The rectangle that shows.
    pub(super) fn area(&self) -> Option<Rect> {
        let [w, h] = self.picture.as_ref()?.size.map(|n| n as i32);
        let Some(rate) = self.rate else {
            return Some([0, 0, w, h]);
        };
        let part = |n: i32| ((rate * n as f32) as i32).clamp(0, n);
        // The upright one goes down from the top.
        Some(if self.vertical {
            [0, part(h), w, h - part(h)]
        } else {
            [0, 0, part(w), h]
        })
    }
}
#[derive(Clone, Debug)]
pub(super) struct Number {
    pub(super) value: Option<i32>,
    pub(super) space: i32,
    pub(super) comma: bool,
    pub(super) length: i32,
    pub(super) digits: Option<Arc<Digits>>,
    pub(super) wide: bool,
    pub(super) picture: Option<Arc<Shown>>,
}
impl Default for Number {
    fn default() -> Self {
        Self {
            value: None,
            space: 0,
            comma: false,
            length: 1,
            digits: None,
            wide: false,
            picture: None,
        }
    }
}
/// Where the pictures of ten digits, the minus sign and the comma come from.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum Source {
    /// Twelve pictures; 0 is one that is missing.
    Pictures([i32; 12]),
    /// One picture with this width for each.
    Strip(i32, [i32; 12]),
    Font(Style, bool),
}
#[derive(Debug)]
pub(super) struct Digits {
    pub(super) source: Source,
    glyphs: [Option<Arc<Canvas>>; 12],
}
const MINUS: usize = 10;
const COMMA: usize = 11;
impl Digits {
    /// Sets a number. `None` when nothing of it can be seen.
    pub(super) fn set(&self, number: &Number) -> Result<Option<Canvas>> {
        let Some(value) = number.value else {
            return Ok(None);
        };
        let mut signs = Vec::new();
        let mut rest = value.unsigned_abs();
        while rest != 0 {
            if number.comma
                && !signs.is_empty()
                && signs.iter().filter(|s| **s != COMMA).count() % 3 == 0
            {
                signs.push(COMMA);
            }
            signs.push((rest % 10) as usize);
            rest /= 10;
        }
        let digits = signs.iter().filter(|s| **s != COMMA).count();
        signs.extend(std::iter::repeat_n(
            0,
            (number.length.clamp(1, 32) as usize).saturating_sub(digits),
        ));
        if value < 0 {
            signs.push(MINUS);
        }
        signs.reverse();
        let glyphs = signs
            .iter()
            .filter_map(|s| self.glyphs[*s].as_ref())
            .collect::<Vec<_>>();
        let width: i32 =
            glyphs.iter().map(|g| g.width()).sum::<i32>() + (signs.len() as i32 - 1) * number.space;
        let height = glyphs.iter().map(|g| g.height()).max().unwrap_or(0);
        if width <= 0 || height <= 0 {
            return Ok(None);
        }
        let mut out = Canvas::new([width as u32, height as u32], [0; 4])?;
        let mut x = 0;
        for glyph in glyphs {
            out.copy([x, 0], glyph, glyph.bounds(), Mode::Drawn);
            x += glyph.width() + number.space;
        }
        Ok(Some(out))
    }
}

impl Face {
    pub(super) fn new(body: Body) -> Self {
        Self {
            body,
            ..Default::default()
        }
    }
    /// Works out offset and hitbox, after a change of size, area or origin.
    pub(super) fn measure(&mut self, origin: i32) {
        let [ax, ay, aw, ah] = self.area;
        if aw != 0 || ah != 0 {
            let shift = align([aw, ah], origin);
            self.offset = [-shift[0] - ax, -shift[1] - ay];
            let (right, bottom) = (
                ax.saturating_add(aw).min(self.size[0]),
                ay.saturating_add(ah).min(self.size[1]),
            );
            let size = [(right - ax.max(0)).max(0), (bottom - ay.max(0)).max(0)];
            self.hitbox = [
                ax.max(0) + self.offset[0],
                ay.max(0) + self.offset[1],
                size[0],
                size[1],
            ];
        } else {
            let shift = align(self.size, origin);
            self.offset = [-shift[0], -shift[1]];
            self.hitbox = [self.offset[0], self.offset[1], self.size[0], self.size[1]];
        }
    }
    /// The size that counts in a layout: for a flat, that of its stage.
    pub(super) fn layout_size(&self) -> [i32; 2] {
        match &self.body {
            Body::Flat(flat) if flat.is_open() => flat.size(),
            _ => self.size,
        }
    }
    /// The picture that shows now, when the look is one picture.
    pub(super) fn picture(&self) -> Option<&Arc<Shown>> {
        match &self.body {
            Body::Picture(cg) => cg.picture.as_ref(),
            Body::Text(text) => text.drawn.picture.as_ref(),
            Body::Loop(row) => row.frames.get(row.at),
            Body::Number(number) => number.picture.as_ref(),
            Body::Gauge(gauge) => gauge.picture.as_ref(),
            Body::Build(build) => build.picture.as_ref(),
            Body::Control(picture) => picture.as_ref(),
            Body::Solid(solid) => solid.picture.as_ref().filter(|_| !solid.paused),
            Body::None | Body::Flash(_) | Body::Flat(_) | Body::Movie(_) | Body::Box => None,
        }
    }
    /// What scripts call this kind of look.
    pub(super) fn code(&self) -> Option<i32> {
        Some(match &self.body {
            Body::None | Body::Picture(_) => 11,
            Body::Loop(_) => 12,
            Body::Text(_) => 13,
            Body::Gauge(g) => 14 + i32::from(g.vertical),
            Body::Number(_) => 16,
            Body::Box => 17,
            Body::Build(_) => 18,
            Body::Flat(_) => 20,
            Body::Solid(_) => 21,
            Body::Movie(_) => 22,
            Body::Flash(_) | Body::Control(_) => return None,
        })
    }
}
impl Body {
    pub(super) fn of_code(code: i32) -> Option<Self> {
        Some(match code {
            11 => Self::Picture(Cg::default()),
            12 => Self::Loop(Loop::default()),
            13 => Self::Text(Box::default()),
            14 | 15 => Self::Gauge(Gauge {
                vertical: code == 15,
                ..Default::default()
            }),
            16 => Self::Number(Number::default()),
            17 => Self::Box,
            18 => Self::Build(Build::default()),
            20 => Self::Flat(Box::default()),
            21 => Self::Solid(Solid::default()),
            22 => Self::Movie(-1),
            _ => return None,
        })
    }
}
/// The parts of a look of one kind; a look of another kind is replaced.
macro_rules! bodies {
    ($($name:ident, $kind:ident, $of:ty;)*) => {
        impl Part {
            $(pub(super) fn $name(&mut self, look: usize) -> &mut $of {
                let face = self.face(look);
                if !matches!(face.body, Body::$kind(_)) {
                    *face = Face::new(Body::$kind(Default::default()));
                }
                match &mut face.body {
                    Body::$kind(body) => body,
                    _ => unreachable!("just put there"),
                }
            })*
        }
    };
}
bodies! {
    cg, Picture, Cg;
    writing, Text, Writing;
    row, Loop, Loop;
    number, Number, Number;
    build, Build, Build;
    flash, Flash, Flash;
    flat, Flat, Flat;
    solid, Solid, Solid;
}
impl Part {
    pub(super) fn gauge(&mut self, look: usize, vertical: bool) -> &mut Gauge {
        let face = self.face(look);
        if !matches!(&face.body, Body::Gauge(g) if g.vertical == vertical) {
            *face = Face::new(Body::Gauge(Gauge {
                vertical,
                ..Default::default()
            }));
        }
        match &mut face.body {
            Body::Gauge(gauge) => gauge,
            _ => unreachable!("just put there"),
        }
    }
    /// Shows a picture, or none.
    pub(super) fn set_cg(&mut self, look: usize, cg: Cg) {
        let size = cg.picture.as_ref().map(|p| p.size.map(|n| n as i32));
        *self.cg(look) = cg;
        self.resize(look, size.unwrap_or([0, 0]));
    }
    fn set_gauge(&mut self, look: usize, vertical: bool, number: i32, picture: Arc<Shown>) {
        let size = picture.size.map(|n| n as i32);
        let gauge = self.gauge(look, vertical);
        (gauge.number, gauge.picture, gauge.rate) = (number, Some(picture), None);
        self.resize(look, size);
    }
}
/// The number of a look in a script, which counts from one.
pub(super) fn look(desk: &Desk<'_>, i: usize) -> Result<Option<usize>> {
    Ok(desk
        .int(i)?
        .checked_sub(1)
        .and_then(|n| usize::try_from(n).ok())
        .filter(|n| *n < super::scene::LOOKS))
}
/// Puts a number where a name has `%d` or `%02d`.
pub(super) fn numbered_name(name: &[u8], number: i32) -> Vec<u8> {
    let Some(at) = name.iter().position(|b| *b == b'%') else {
        return name.to_vec();
    };
    let digits = name[at + 1..]
        .iter()
        .take_while(|b| b.is_ascii_digit())
        .count();
    let width = std::str::from_utf8(&name[at + 1..at + 1 + digits]).unwrap_or("");
    let (zero, width) = (
        width.starts_with('0'),
        width.parse::<usize>().unwrap_or(0).min(16),
    );
    let end = at
        + 1
        + digits
        + usize::from(
            name.get(at + 1 + digits)
                .is_some_and(|b| matches!(b, b'd' | b'D')),
        );
    let number = if zero {
        format!("{number:0width$}")
    } else {
        format!("{number:width$}")
    };
    [&name[..at], number.as_bytes(), &name[end..]].concat()
}

impl Parts {
    /// The picture that an argument names, by number or by name.
    pub(super) fn named_cg(&mut self, desk: &mut Desk<'_>, i: usize) -> Outcome<Option<Cg>> {
        if !desk.is_text(i) {
            let number = desk.int(i)?;
            let picture = self.shelf.cg(desk, number)?;
            return Ok(picture.map(|p| Cg {
                number,
                name: Vec::new(),
                picture: Some(p),
            }));
        }
        let name = desk.text(i)?;
        self.cg_called(desk, name)
    }
    pub(super) fn cg_called(&mut self, desk: &mut Desk<'_>, name: Vec<u8>) -> Outcome<Option<Cg>> {
        if let Some(file) = name.strip_prefix(b"<save>") {
            let folder = b"SaveData\\";
            let file = file.strip_prefix(folder).unwrap_or(file).to_vec();
            let picture = self.shelf.saved(desk, &file)?;
            return Ok(picture.map(|p| Cg {
                number: 0,
                name,
                picture: Some(p),
            }));
        }
        let Some(number) = find(desk, Class::Cg, &name)? else {
            log::warn!(
                "System4 parts: there is no picture {}",
                desk.code_page().readable(&name)
            );
            return Ok(None);
        };
        let picture = self.shelf.cg(desk, number)?;
        Ok(picture.map(|p| Cg {
            number,
            name,
            picture: Some(p),
        }))
    }

    pub(super) fn pictures(
        &mut self,
        name: &str,
        desk: &mut Desk<'_>,
        fonts: &mut Fonts,
    ) -> Answer {
        match name {
            "SetPartsCG" => {
                let Some(look) = look(desk, 3)? else {
                    return truth(false);
                };
                let none = if desk.is_text(1) {
                    desk.text(1)?.is_empty()
                } else {
                    desk.int(1)? == 0
                };
                let found = if none { None } else { self.named_cg(desk, 1)? };
                let part = self.scene.part(desk.int(0)?);
                part.deform = desk.int(2)?;
                part.cg(look);
                let done = none || found.is_some();
                if done {
                    part.set_cg(look, found.unwrap_or_default());
                }
                truth(done)
            }
            "GetPartsCGName" => {
                let Some(look) = look(desk, 2)? else {
                    return nothing();
                };
                let name = self.scene.part(desk.int(0)?).cg(look).name.clone();
                if !name.is_empty() {
                    desk.set_text(1, name)?;
                }
                nothing()
            }
            "GetPartsCGNumber" => {
                let look = look(desk, 1)?;
                int(look.map_or(0, |look| {
                    self.scene
                        .get(desk.int(0).unwrap_or(0))
                        .map_or(0, |p| p.faces[look].cg_number())
                }))
            }
            "SetLoopCG" => {
                // Pictures by a name and numbers, or by numbers alone.
                let by_name = desk.is_text(1);
                let from = 1 + usize::from(by_name);
                let [first, count, span] = desk.ints(from)?;
                let Some(look) = look(desk, from + 3)? else {
                    return truth(false);
                };
                if !(1..=10_000).contains(&count) {
                    return truth(false);
                }
                let name = if by_name { desk.text(1)? } else { Vec::new() };
                let row = self.load_row(desk, name, first, count, span)?;
                let part = self.scene.part(desk.int(0)?);
                part.row(look);
                let Some(row) = row else {
                    return truth(false);
                };
                part.set_row(look, row);
                truth(true)
            }
            "SetHGaugeCG" | "SetVGaugeCG" => {
                let Some(look) = look(desk, 2)? else {
                    return truth(false);
                };
                let found = self.named_cg(desk, 1)?;
                let part = self.scene.part(desk.int(0)?);
                part.gauge(look, name.contains('V'));
                let done = found.is_some();
                if let Some(Cg {
                    number,
                    picture: Some(picture),
                    ..
                }) = found
                {
                    part.set_gauge(look, name.contains('V'), number, picture);
                }
                truth(done)
            }
            "SetHGaugeRate" | "SetVGaugeRate" => {
                let Some(look) = look(desk, 3)? else {
                    return truth(false);
                };
                let rate = desk.real(1)? / desk.real(2)?;
                self.scene
                    .part(desk.int(0)?)
                    .gauge(look, name.contains('V'))
                    .set_rate(rate);
                truth(true)
            }
            "SetPartsCGSurfaceArea"
            | "SetLoopCGSurfaceArea"
            | "SetPartsTextSurfaceArea"
            | "SetHGaugeSurfaceArea"
            | "SetVGaugeSurfaceArea"
            | "SetNumeralSurfaceArea"
            | "SetPartsRectangleDetectionSurfaceArea"
            | "SetPartsCGDetectionSurfaceArea"
            | "SetPartsFlashSurfaceArea"
            | "SetPartsFlatSurfaceArea"
            | "SetPartsConstructionSurfaceArea" => {
                let Some(look) = look(desk, 5)? else {
                    return truth(false);
                };
                let part = self.scene.part(desk.int(0)?);
                match name {
                    "SetPartsCGSurfaceArea" => _ = part.cg(look),
                    "SetLoopCGSurfaceArea" => _ = part.row(look),
                    "SetPartsTextSurfaceArea" => _ = part.writing(look),
                    "SetNumeralSurfaceArea" => _ = part.number(look),
                    "SetPartsFlashSurfaceArea" => _ = part.flash(look),
                    "SetPartsFlatSurfaceArea" => _ = part.flat(look),
                    "SetPartsConstructionSurfaceArea" => _ = part.build(look),
                    "SetHGaugeSurfaceArea" | "SetVGaugeSurfaceArea" => {
                        _ = part.gauge(look, name.contains('V'))
                    }
                    _ => {}
                }
                part.cut(look, desk.ints(1)?);
                truth(true)
            }
            "GetPartsCGSurfaceArea" => {
                if let Some(look) = look(desk, 5)? {
                    let area = self.scene.part(desk.int(0)?).faces[look].area;
                    for (i, n) in area.into_iter().enumerate() {
                        desk.set(i + 1, n)?;
                    }
                }
                nothing()
            }
            "SetPartsRectangleDetectionSize" => {
                let look = look(desk, 3)?;
                let (Some(look), Some(part)) = (look, self.scene.get_mut(desk.int(0)?)) else {
                    return truth(false);
                };
                let face = part.face(look);
                if !matches!(face.body, Body::Box) {
                    *face = Face::new(Body::Box);
                }
                part.resize(look, desk.ints(1)?);
                truth(true)
            }
            // A place for the pointer with the size of a picture that does not show.
            "SetPartsCGDetectionSize" => {
                let Some(look) = look(desk, 2)? else {
                    return truth(false);
                };
                let Some(Cg {
                    picture: Some(picture),
                    ..
                }) = self.named_cg(desk, 1)?
                else {
                    return truth(false);
                };
                let part = self.scene.part(desk.int(0)?);
                *part.face(look) = Face::new(Body::Box);
                part.resize(look, picture.size.map(|n| n as i32));
                truth(true)
            }
            _ => self.numbers(name, desk, fonts),
        }
    }
    pub(super) fn load_row(
        &mut self,
        desk: &mut Desk<'_>,
        name: Vec<u8>,
        first: i32,
        count: i32,
        span: i32,
    ) -> Outcome<Option<Loop>> {
        let mut frames = Vec::new();
        for n in 0..count {
            let number = first.saturating_add(n);
            let number = if name.is_empty() {
                Some(number)
            } else {
                find(desk, Class::Cg, &numbered_name(&name, number))?
            };
            let Some(number) = number else {
                return Ok(None);
            };
            let Some(picture) = self.shelf.cg(desk, number)? else {
                return Ok(None);
            };
            frames.push(picture);
        }
        Ok(Some(Loop {
            name,
            first,
            span,
            frames,
            ..Default::default()
        }))
    }

    fn numbers(&mut self, name: &str, desk: &mut Desk<'_>, fonts: &mut Fonts) -> Answer {
        if !name.starts_with("SetNumeral") {
            return Ok(None);
        }
        let Some(last) = desk.count().checked_sub(1) else {
            return Ok(None);
        };
        let Some(look) = look(desk, last)? else {
            return truth(false);
        };
        let part = desk.int(0)?;
        // Works on a copy, since a font may have to be loaded first.
        let mut new = self.number_of(part, look);
        match name {
            "SetNumeralCG" if desk.is_text(1) => {
                let name = desk.text(1)?;
                let mut numbers = [0; 12];
                for (i, n) in numbers.iter_mut().enumerate() {
                    *n = find(desk, Class::Cg, &numbered_name(&name, i as i32))?.unwrap_or(0);
                }
                new.digits = Some(self.digits(desk, fonts, Source::Pictures(numbers))?);
            }
            "SetNumeralCG" => {
                let first = desk.int(1)?;
                let numbers = std::array::from_fn(|i| first.saturating_add(i as i32));
                new.digits = Some(self.digits(desk, fonts, Source::Pictures(numbers))?);
            }
            "SetNumeralLinkedCGNumberWidthWidthList" => {
                let number = if desk.is_text(1) {
                    find(desk, Class::Cg, &desk.text(1)?)?
                } else {
                    exists(desk, Class::Cg, desk.int(1)?)?
                };
                let Some(number) = number else {
                    return truth(false);
                };
                new.digits =
                    Some(self.digits(desk, fonts, Source::Strip(number, desk.ints(2)?))?);
            }
            "SetNumeralFont" => {
                let style = font(desk, 1)?;
                new.digits = Some(self.digits(desk, fonts, Source::Font(style, new.wide))?);
            }
            "SetNumeralFullPitch" => {
                new.wide = desk.flag(1)?;
                if let Some(Source::Font(style, _)) = new.digits.as_ref().map(|d| d.source.clone())
                {
                    new.digits = Some(self.digits(desk, fonts, Source::Font(style, new.wide))?);
                }
            }
            "SetNumeralNumber" => new.value = Some(desk.int(1)?),
            "SetNumeralShowComma" => new.comma = desk.flag(1)?,
            "SetNumeralSpace" => new.space = desk.int(1)?,
            "SetNumeralLength" => {
                new.length = desk.int(1)?.max(1);
                new.value = Some(new.value.unwrap_or(0));
            }
            _ => return Ok(None),
        }
        self.set_number(desk, part, look, new)?;
        truth(true)
    }
    pub(super) fn number_of(&self, part: i32, look: usize) -> Number {
        match self.scene.get(part).map(|p| &p.faces[look].body) {
            Some(Body::Number(number)) => number.clone(),
            _ => Number::default(),
        }
    }
    /// Shows a number and what it is made of.
    pub(super) fn set_number(
        &mut self,
        desk: &mut Desk<'_>,
        part: i32,
        look: usize,
        mut number: Number,
    ) -> Result<()> {
        let size = self.draw_number(desk, &mut number)?;
        let part = self.scene.part(part);
        *part.number(look) = number;
        if let Some(size) = size {
            part.resize(look, size);
        }
        Ok(())
    }
    /// Loads digits, or finds those that were loaded.
    pub(super) fn digits(
        &mut self,
        desk: &mut Desk<'_>,
        fonts: &mut Fonts,
        source: Source,
    ) -> Outcome<Arc<Digits>> {
        if let Some(known) = self.digits.iter().find(|d| d.source == source) {
            return Ok(known.clone());
        }
        let mut glyphs: [Option<Arc<Canvas>>; 12] = Default::default();
        match &source {
            Source::Pictures(numbers) => {
                for (glyph, number) in glyphs.iter_mut().zip(numbers).filter(|(_, n)| **n > 0) {
                    *glyph = self.shelf.pixels(desk, *number)?;
                }
            }
            Source::Strip(number, widths) => {
                if let Some(strip) = self.shelf.pixels(desk, *number)? {
                    let mut x = 0;
                    for (glyph, w) in glyphs
                        .iter_mut()
                        .zip(widths)
                        .filter(|(_, w)| (1..=8192).contains(*w))
                    {
                        let mut one = Canvas::new([*w as u32, strip.size[1]], [0; 4])?;
                        one.copy([0, 0], &strip, [x, 0, *w, strip.height()], Mode::Both);
                        *glyph = Some(Arc::new(one));
                        x += *w;
                    }
                }
            }
            Source::Font(style, wide) => {
                const NARROW: [&[u8]; 12] = [
                    b"0", b"1", b"2", b"3", b"4", b"5", b"6", b"7", b"8", b"9", b"-", b",",
                ];
                const WIDE: [&[u8]; 12] = [
                    b"\x82\x4f",
                    b"\x82\x50",
                    b"\x82\x51",
                    b"\x82\x52",
                    b"\x82\x53",
                    b"\x82\x54",
                    b"\x82\x55",
                    b"\x82\x56",
                    b"\x82\x57",
                    b"\x82\x58",
                    b"\x81\x7c",
                    b"\x81\x43",
                ];
                for (glyph, sign) in glyphs.iter_mut().zip(if *wide { WIDE } else { NARROW }) {
                    let setting = Setting::new(*style, sign.to_vec());
                    let block = self.shelf.letters(desk, fonts, &setting)?;
                    let mut one = Canvas::new(
                        [block.size[0].max(1) as u32, block.size[1].max(1) as u32],
                        [0; 4],
                    )?;
                    if let Some(picture) = &block.picture {
                        one.copy(block.offset, picture, picture.bounds(), Mode::Both);
                    }
                    *glyph = Some(Arc::new(one));
                }
            }
        }
        let digits = Arc::new(Digits { source, glyphs });
        self.digits.push(digits.clone());
        Ok(digits)
    }
}
impl Gauge {
    pub(super) fn set_rate(&mut self, rate: f32) {
        if self.picture.is_none() {
            log::warn!("System4 parts: a gauge has no picture yet");
        } else if rate.is_finite() {
            self.rate = Some(rate);
        }
    }
}
impl Face {
    fn cg_number(&self) -> i32 {
        if let Body::Picture(cg) = &self.body {
            cg.number
        } else {
            0
        }
    }
}
impl Part {
    pub(super) fn set_row(&mut self, look: usize, row: Loop) {
        let size = row.size();
        *self.row(look) = row;
        self.resize(look, size);
    }
}
/// Eleven arguments that describe a font: face, size, colour, boldness, colour and
/// width of the edge.
pub(super) fn font(desk: &Desk<'_>, from: usize) -> Result<Style> {
    let color = |i: usize| -> Result<[u8; 3]> {
        Ok(desk.ints(from + i)?.map(|n: i32| n.clamp(0, 255) as u8))
    };
    let bold = desk.float(from + 5)?;
    Ok(Style {
        face: desk.int(from)?,
        size: desk.int(from + 1)? as f32,
        color: color(2)?,
        weight: (bold * 1000.0) as i32,
        bold,
        edge_color: color(6)?,
        edge: desk.float(from + 9)?,
        ..Default::default()
    })
}
/// A text that a part has, with a name for it.
pub(super) fn answer_text(value: &[u8]) -> Answer {
    text(value.to_vec())
}
