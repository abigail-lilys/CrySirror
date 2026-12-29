//! `Gpx2Plus`, the drawing library of the first System 4 games: numbered
//! surfaces in memory, of which number 0 is the screen.
use super::{
    Answer, Canvas, Desk, Stop,
    canvas::Mode,
    fonts::{Fonts, Style, Text, stamp},
    int, nothing, planes, truth, word,
};
use crate::assets::Class;
use anyhow::{Context, Result};
use crysirror_core::image_processing::RgbaImage;
use std::sync::Arc;

#[derive(Clone)]
struct Surface {
    canvas: Arc<Canvas>,
    pixel: bool,
    alpha: bool,
}
#[derive(Default)]
pub(super) struct Gpx {
    surfaces: Vec<Option<Surface>>,
    style: Style,
    message: Vec<u8>,
    /// When the change of the screen in progress began.
    change: Option<u64>,
}

/// Whether an image file has colours, and whether it has an alpha plane.
pub(super) fn planes_of(file: &[u8], canvas: &Canvas) -> [bool; 2] {
    if file.starts_with(b"QNT\0") {
        let fields = if word(file, 4) == Some(0) { 8 } else { 12 };
        let has = |at: usize| word(file, fields + at).is_some_and(|n| n != 0);
        return [has(24), has(28)];
    }
    [
        true,
        canvas.pixels.iter().skip(3).step_by(4).any(|a| *a != 255),
    ]
}
fn color([r, g, b]: [i32; 3]) -> [u8; 3] {
    [r as u8, g as u8, b as u8]
}

impl Gpx {
    fn surface(&self, number: i32) -> Option<&Surface> {
        self.surfaces.get(usize::try_from(number).ok()?)?.as_ref()
    }
    fn canvas(&self, number: i32) -> Option<Arc<Canvas>> {
        self.surface(number).map(|s| s.canvas.clone())
    }
    fn canvas_mut(&mut self, number: i32) -> Option<&mut Canvas> {
        let surface = self
            .surfaces
            .get_mut(usize::try_from(number).ok()?)?
            .as_mut()?;
        Some(Arc::make_mut(&mut surface.canvas))
    }
    fn add(&mut self, surface: Surface) -> i32 {
        let at = self
            .surfaces
            .iter()
            .position(Option::is_none)
            .unwrap_or_else(|| {
                self.surfaces.push(None);
                self.surfaces.len() - 1
            });
        self.surfaces[at] = Some(surface);
        at as i32
    }
    /// A copy between surfaces, which may be the same one.
    fn copy(&mut self, v: [i32; 8], turn: [bool; 2], mode: Mode) {
        let [to, dx, dy, from, sx, sy, w, h] = v;
        if let (Some(from), Some(to)) = (self.canvas(from), self.canvas_mut(to)) {
            to.copy_turned([dx, dy], &from, [sx, sy, w, h], turn, mode);
        }
    }
    fn show(&self, desk: &mut Desk<'_>) -> Result<()> {
        let screen = self.canvas(0).context("Gpx2Plus was not initialized")?;
        let image = RgbaImage::new(desk.owner, screen.size, screen.pixels.clone().into())?;
        desk.cg
            .present_window_result(desk.owner, Arc::new(image), desk.bridge, desk.host)?;
        desk.shown = true;
        Ok(())
    }

    pub(super) fn call(&mut self, name: &str, desk: &mut Desk<'_>, fonts: &mut Fonts) -> Answer {
        match name {
            "Init" => {
                if self.surfaces.is_empty() {
                    let sact = desk
                        .bridge
                        .sact
                        .as_mut()
                        .context("the size of the screen is not known")?;
                    sact.init(desk.owner, desk.host)?;
                    let screen = Canvas::new(sact.canvas, [0, 0, 0, 255])?;
                    self.surfaces.push(Some(Surface {
                        canvas: Arc::new(screen),
                        pixel: true,
                        alpha: true,
                    }));
                }
                nothing()
            }
            "Create" | "CreatePixelOnly" => {
                let size: [i32; 2] = desk.ints(0)?;
                if size.iter().any(|n| *n <= 0) {
                    return int(-1);
                }
                let canvas = Canvas::new(size.map(|n| n as u32), [0, 0, 0, 255])?;
                int(self.add(Surface {
                    canvas: Arc::new(canvas),
                    pixel: true,
                    alpha: name == "Create",
                }))
            }
            "IsPixel" => truth(self.surface(desk.int(0)?).is_some_and(|s| s.pixel)),
            "IsAlpha" => truth(self.surface(desk.int(0)?).is_some_and(|s| s.alpha)),
            "GetWidth" => int(self.surface(desk.int(0)?).map_or(0, |s| s.canvas.width())),
            "GetHeight" => int(self.surface(desk.int(0)?).map_or(0, |s| s.canvas.height())),
            "GetPixsel" => {
                let [number, x, y] = desk.ints(0)?;
                let pixel = self.canvas(number).and_then(|c| c.pixel(x, y));
                int(pixel.map_or(0, |[r, g, b, _]| i32::from_be_bytes([0, r, g, b])))
            }
            "LoadCG" => {
                let number = desk.int(0)?;
                if number == 0 {
                    return int(-1);
                }
                let Some(file) = desk.numbered(Class::Cg, number)? else {
                    log::warn!("System4 Gpx2Plus: there is no picture {number}");
                    return int(-1);
                };
                let Some(canvas) = desk.decode(&file)? else {
                    return int(-1);
                };
                let [pixel, alpha] = planes_of(&file, &canvas);
                int(self.add(Surface {
                    canvas: Arc::new(canvas),
                    pixel,
                    alpha,
                }))
            }
            "Free" => {
                let number = desk.int(0)?;
                if number > 0
                    && let Some(surface) = self.surfaces.get_mut(number as usize)
                {
                    *surface = None;
                }
                nothing()
            }
            "FreeAll" => {
                self.surfaces.truncate(1);
                nothing()
            }
            "Copy"
            | "CopyBright"
            | "CopyAMap"
            | "CopySprite"
            | "Blend"
            | "BlendAMap"
            | "BlendAMapAlpha"
            | "BlendAMapColorAlpha"
            | "CopyReverseLR"
            | "CopyReverseUD"
            | "CopyReverseAMapLR" => {
                let mode = match name {
                    "CopyBright" => Mode::Bright(desk.int(8)?),
                    "CopyAMap" | "CopyReverseAMapLR" => Mode::Alpha,
                    "CopySprite" => Mode::Key(color(desk.ints(8)?)),
                    "Blend" => Mode::Blend(desk.int(8)?),
                    "BlendAMap" => Mode::BLEND_ALPHA,
                    "BlendAMapAlpha" => Mode::BlendAlpha {
                        rate: desk.int(8)?,
                        bright: 255,
                    },
                    "BlendAMapColorAlpha" => Mode::BlendColor {
                        color: color(desk.ints(8)?),
                        rate: desk.int(11)?,
                    },
                    _ => Mode::Color,
                };
                self.copy(
                    desk.ints(0)?,
                    [name.ends_with("LR"), name.ends_with("UD")],
                    mode,
                );
                nothing()
            }
            "CopyStretch"
            | "CopyStretchReduce"
            | "CopyStretchBlendAMap"
            | "CopyStretchReduceAMap" => {
                let [to, dx, dy, dw, dh, from, sx, sy, sw, sh] = desk.ints(0)?;
                let mode = if name.ends_with("AMap") {
                    Mode::Alpha
                } else {
                    Mode::Color
                };
                if let (Some(from), Some(to)) = (self.canvas(from), self.canvas_mut(to)) {
                    to.stretch([dx, dy, dw, dh], &from, [sx, sy, sw, sh], mode);
                }
                nothing()
            }
            "Fill" | "FillAlphaColor" | "FillAMap" => {
                let [number, x, y, w, h] = desk.ints(0)?;
                let (color, mode) = match name {
                    "FillAMap" => ([0, 0, 0, desk.int(5)? as u8], Mode::Alpha),
                    _ => {
                        let [r, g, b] = color(desk.ints(5)?);
                        let mode = if name == "Fill" {
                            Mode::Color
                        } else {
                            Mode::Blend(desk.int(8)?)
                        };
                        ([r, g, b, 255], mode)
                    }
                };
                if let Some(canvas) = self.canvas_mut(number) {
                    canvas.fill([x, y, w, h], color, mode);
                }
                nothing()
            }
            "Update" => {
                self.show(desk)?;
                nothing()
            }
            "EffectCopy" => self.effect(desk),
            "DrawText" | "DrawTextToAMap" => {
                let [number, x, y] = desk.ints(0)?;
                if self.surface(number).is_none() {
                    return nothing();
                }
                let text = fonts.draw(desk, self.style, &desk.text(3)?)?;
                let mode = if name == "DrawText" {
                    Mode::BLEND_ALPHA
                } else {
                    Mode::AlphaMax
                };
                if let Some(canvas) = self.canvas_mut(number) {
                    stamp(canvas, [x, y], &text, mode);
                }
                nothing()
            }
            "SetFontSize" => {
                self.style.size = desk.int(0)?.clamp(0, 512) as f32;
                nothing()
            }
            "SetFontName" => {
                match desk.unicode(0)?.as_str() {
                    "ＭＳ ゴシック" => self.style.face = 0,
                    "ＭＳ 明朝" => self.style.face = 1,
                    other => log::warn!("System4 Gpx2Plus: the font {other} is not known"),
                }
                nothing()
            }
            "SetFontWeight" => {
                self.style.weight = desk.int(0)?;
                nothing()
            }
            "SetFontUnderline" => {
                self.style.underline = desk.flag(0)?;
                nothing()
            }
            "SetFontStrikeOut" => {
                self.style.strikeout = desk.flag(0)?;
                nothing()
            }
            "SetFontSpace" => {
                self.style.spacing = desk.int(0)?.clamp(-4096, 4096) as f32;
                nothing()
            }
            "SetFontColor" => {
                self.style.color = color(desk.ints(0)?);
                nothing()
            }
            "GetFontSize" => int(self.style.size as i32),
            "GetFontWeight" => int(self.style.weight),
            "GetFontUnderline" => truth(self.style.underline),
            "GetFontStrikeOut" => truth(self.style.strikeout),
            "GetFontSpace" => int(self.style.spacing as i32),
            "GetFontColor" => {
                for (i, value) in self.style.color.into_iter().enumerate() {
                    desk.set(i, value.into())?;
                }
                nothing()
            }
            "MsgAddText" => {
                self.message.extend(desk.text(0)?);
                nothing()
            }
            "MsgClearText" => {
                self.message.clear();
                nothing()
            }
            "MsgDraw" => self.message(desk, fonts),
            _ => Ok(None),
        }
    }

    /// Changes a part of the screen from one picture to another over a time.
    fn effect(&mut self, desk: &mut Desk<'_>) -> Answer {
        let [kind, wx, wy, old, dx, dy, new, sx, sy, w, h, total] = desk.ints(0)?;
        let (Some(old), Some(new)) = (self.canvas(old), self.canvas(new)) else {
            return truth(false);
        };
        let screen = self.canvas(0).context("Gpx2Plus was not initialized")?;
        let rect = [wx, wy, w, h];
        if kind == 0 || total <= 0 || w <= 0 || h <= 0 || w > 8192 || h > 8192 {
            if let Some(screen) = self.canvas_mut(0) {
                screen.copy([wx, wy], &new, [sx, sy, w, h], Mode::Color);
            }
            self.show(desk)?;
            return truth(true);
        }
        let now = desk.host.now_ms();
        let since = now.saturating_sub(*self.change.get_or_insert(now));
        let at = (since as f32 / total as f32).min(1.0);
        let frame = desk.work(move |_| {
            let part = |from: &Canvas, x, y| -> Result<Canvas> {
                let mut out = Canvas::new([w as u32, h as u32], [0, 0, 0, 255])?;
                out.copy([0, 0], from, [x, y, w, h], Mode::Color);
                Ok(out)
            };
            let changed = planes::transition(kind, &part(&old, dx, dy)?, &part(&new, sx, sy)?, at);
            let mut out = screen.as_ref().clone();
            out.copy([rect[0], rect[1]], &changed, changed.bounds(), Mode::Color);
            Ok((out, at))
        })?;
        // The surfaces stay as they are until the end: the old picture may be the
        // screen itself.
        let before = self.canvas(0);
        if let Some(screen) = self.canvas_mut(0) {
            *screen = frame.0.clone();
        }
        self.show(desk)?;
        if frame.1 < 1.0 {
            if let (Some(before), Some(Some(screen))) = (before, self.surfaces.first_mut()) {
                screen.canvas = before;
            }
            desk.over_again();
            return Err(Stop::Wait);
        }
        self.change = None;
        truth(true)
    }

    fn message(&mut self, desk: &mut Desk<'_>, fonts: &mut Fonts) -> Answer {
        let [number, x, y] = desk.ints(0)?;
        if self.surface(number).is_none() {
            return nothing();
        }
        let mut drawn: Vec<([i32; 2], Text)> = Vec::new();
        let mut at = x as f32;
        let mut line = 0;
        for piece in pieces(&self.message) {
            if piece.line != line {
                line = piece.line;
                at = x as f32;
            }
            let place = |x: f32| [x as i32, y + piece.down];
            if let Some(edge) = piece.edge {
                let edge = fonts.draw(
                    desk,
                    Style {
                        color: edge,
                        ..piece.style
                    },
                    piece.text,
                )?;
                for shift in [
                    [1, 0],
                    [0, 1],
                    [1, 1],
                    [2, 0],
                    [0, 2],
                    [2, 1],
                    [1, 2],
                    [2, 2],
                ] {
                    let place = place(at);
                    drawn.push(([place[0] + shift[0], place[1] + shift[1]], edge.clone()));
                }
            }
            let text = fonts.draw(desk, piece.style, piece.text)?;
            let advance = text.advance;
            drawn.push((place(at), text));
            at += advance;
        }
        if let Some(canvas) = self.canvas_mut(number) {
            for (place, text) in &drawn {
                stamp(canvas, *place, text, Mode::BLEND_ALPHA);
            }
        }
        nothing()
    }
}

/// A run of text in one look; `down` is its distance from the first line.
#[derive(Debug, PartialEq)]
struct Piece<'a> {
    text: &'a [u8],
    style: Style,
    edge: Option<[u8; 3]>,
    line: usize,
    down: i32,
}
/// A command between `<` and `>`, and its length with both. A second byte of a
/// character is never one of the two in Shift-JIS.
fn tag(text: &[u8]) -> Option<(&[u8], usize)> {
    let end = text.strip_prefix(b"<")?.iter().position(|b| *b == b'>')?;
    Some((&text[1..=end], end + 2))
}
fn numbers<const N: usize>(command: &[u8], name: &str) -> Option<[i32; N]> {
    let rest = std::str::from_utf8(command).ok()?.strip_prefix(name)?;
    let values = rest
        .split(',')
        .map(|n| n.trim().parse().ok())
        .collect::<Option<Vec<i32>>>()?;
    values.try_into().ok()
}
/// The height of the line that begins here: its largest text.
fn line_height(size: i32, mut text: &[u8]) -> i32 {
    let (mut now, mut most) = (size, 0);
    while let Some(first) = text.first() {
        if *first != b'<' {
            most = most.max(now);
            let Some(next) = text.iter().position(|b| *b == b'<') else {
                break;
            };
            text = &text[next..];
        }
        let Some((command, length)) = tag(text) else {
            break;
        };
        if command == b"R" {
            break;
        }
        if let Some([size]) = numbers(command, "S") {
            now = size;
        }
        text = &text[length..];
    }
    if most > 0 { most } else { now }
}
fn pieces(message: &[u8]) -> Vec<Piece<'_>> {
    let mut style = Style {
        color: [0; 3],
        ..Style::default()
    };
    let (mut edge_color, mut edge) = ([0; 3], false);
    let (mut old_size, mut old_face, mut space, mut down) = (16, 0, 0, 0);
    let (mut size, mut line) = (16, 0);
    let mut height = line_height(size, message);
    let mut out = Vec::new();
    let mut at = 0;
    while let Some(first) = message.get(at) {
        let rest = &message[at..];
        if *first != b'<' {
            let length = rest.iter().position(|b| *b == b'<').unwrap_or(rest.len());
            style.size = size.clamp(0, 512) as f32;
            // Texts of one line stand on the same ground.
            let down = down + height - size;
            out.push(Piece {
                text: &rest[..length],
                style,
                edge: edge.then_some(edge_color),
                line,
                down,
            });
            at += length;
            continue;
        }
        let Some((command, length)) = tag(rest) else {
            log::warn!("System4 Gpx2Plus: a command in a message has no end");
            break;
        };
        at += length;
        match command {
            b"/F" => style.face = old_face,
            b"/S" => size = old_size,
            b"K" => edge = true,
            b"/K" => edge = false,
            b"R" => {
                line += 1;
                down += height + space;
                height = line_height(size, &message[at..]);
            }
            _ => {
                if let Some([n]) = numbers(command, "SPW") {
                    style.spacing = n.clamp(-4096, 4096) as f32;
                } else if let Some([n]) = numbers(command, "SPH") {
                    space = n;
                } else if let Some(c) = numbers(command, "KC") {
                    edge_color = color(c);
                } else if let Some(c) = numbers(command, "C") {
                    style.color = color(c);
                } else if let Some([n]) = numbers(command, "F") {
                    old_face = std::mem::replace(&mut style.face, n);
                } else if let Some([n]) = numbers(command, "S") {
                    old_size = std::mem::replace(&mut size, n);
                } else {
                    log::warn!(
                        "System4 Gpx2Plus: {} in a message is not known",
                        String::from_utf8_lossy(command)
                    );
                }
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn messages_have_commands() {
        let found = pieces(b"ab<S32>c</S><C1,2,3><K><KC4,5,6>d<SPH3><R><F1>e<X>f</K></F>g");
        let short = found
            .iter()
            .map(|p| (p.text, p.style.size, p.down, p.style.face, p.edge))
            .collect::<Vec<_>>();
        let edge = Some([4, 5, 6]);
        assert_eq!(
            short,
            [
                (&b"ab"[..], 16.0, 16, 0, None),
                (b"c", 32.0, 0, 0, None),
                (b"d", 16.0, 16, 0, edge),
                (b"e", 16.0, 35, 1, edge),
                (b"f", 16.0, 35, 1, edge),
                (b"g", 16.0, 35, 0, None),
            ]
        );
        assert_eq!(found[2].style.color, [1, 2, 3]);
        assert_eq!(
            found.iter().map(|p| p.line).collect::<Vec<_>>(),
            [0, 0, 0, 1, 1, 1]
        );
        assert_eq!(pieces(b"a<S3"), pieces(b"a"));
    }
    #[test]
    fn surfaces_are_numbered_and_copied_onto_themselves() {
        let mut gpx = Gpx::default();
        let canvas = |c: u8| Arc::new(Canvas::new([2, 1], [c, 0, 0, 255]).unwrap());
        let surface = |c| Surface {
            canvas: canvas(c),
            pixel: true,
            alpha: true,
        };
        assert_eq!(
            [
                gpx.add(surface(1)),
                gpx.add(surface(2)),
                gpx.add(surface(3))
            ],
            [0, 1, 2]
        );
        gpx.surfaces[1] = None;
        assert_eq!(gpx.add(surface(4)), 1);
        gpx.copy([2, 1, 0, 1, 0, 0, 1, 1], [false; 2], Mode::Color);
        gpx.copy([2, 0, 0, 2, 0, 0, 2, 1], [true, false], Mode::Color);
        assert_eq!(
            [0, 1].map(|x| gpx.canvas(2).unwrap().pixel(x, 0).unwrap()[0]),
            [4, 3]
        );
        gpx.copy([2, 0, 0, 9, 0, 0, 2, 1], [false; 2], Mode::Color);
    }
    #[test]
    fn a_qnt_says_which_planes_it_has() {
        let mut file = b"QNT\0".to_vec();
        for v in [1u32, 52, 0, 0, 2, 2, 24, 1, 77, 0] {
            file.extend(v.to_le_bytes());
        }
        let canvas = Canvas::new([1, 1], [0; 4]).unwrap();
        assert_eq!(planes_of(&file, &canvas), [true, false]);
        assert_eq!(planes_of(b"QNT\0", &canvas), [false, false]);
        assert_eq!(planes_of(b"AJP\0", &canvas), [true, true]);
    }
}
