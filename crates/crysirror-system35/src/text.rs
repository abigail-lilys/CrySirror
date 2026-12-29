//! Text cells and decorations.
//!
//! The original draws with a fixed-pitch system font: a full-width character
//! takes `size` pixels and a half-width one takes half of that. Glyph shapes
//! come from the shared font service; the cells here keep the layout the
//! scripts were written for.

use std::rc::Rc;

use crysirror_indexed::Coverage;
pub use crysirror_indexed::nearest;

use crate::engine::{Engine, Quirk, R};
use crate::io::{FontKey, GlyphBitmap, Io};
use crate::raster::{Image, Rect, from565, mix, rgb, to565};

pub(crate) struct Text {
    pub mincho: bool,
    pub bold: bool,
    pub antialias: bool,
    pub decoration: i32,
    pub decoration_color: i32,
}

impl Text {
    pub fn new(antialias: bool) -> Self {
        Self {
            mincho: false,
            bold: true,
            antialias,
            decoration: 0,
            decoration_color: 0,
        }
    }
}

/// Coverage of a line of text.
#[derive(Clone, Default)]
pub struct Line {
    pub w: i32,
    pub h: i32,
    pub coverage: Vec<u8>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Style {
    pub font: FontKey,
    pub bold: bool,
    pub antialias: bool,
}

/// Half-width characters take half a cell.
pub fn is_half(c: char) -> bool {
    matches!(c as u32, 0..=0xff | 0xff61..=0xff9f)
        && !matches!(c, '×' | '÷' | '±' | '§' | '¶' | '°' | '´' | '¨')
}

pub(crate) fn advance_of(c: char, size: i32) -> i32 {
    if is_half(c) { (size + 1) / 2 } else { size }
}

pub fn width_of(text: &str, size: i32) -> i32 {
    text.chars()
        .map(|c| if is_half(c) { size } else { size * 2 })
        .sum::<i32>()
        .div_euclid(2)
}

/// Ask the host for the shapes of `text`. False while some are not here.
pub fn request(io: &mut Io, font: FontKey, text: &str) -> bool {
    let mut ready = true;
    for c in text
        .chars()
        .filter(|c| !c.is_whitespace() && !c.is_control())
    {
        if !io.glyphs.contains_key(&(font, c)) {
            ready = false;
            if io.glyph_asked.insert((font, c)) {
                io.glyph_wants.push((font, c));
            }
        }
    }
    ready
}

/// Put the shapes of `text` on one line, as far as they are here.
pub fn compose(io: &Io, text: &str, style: Style) -> Line {
    let size = i32::from(style.font.size);
    let (w, h) = (width_of(text, size).max(1), size);
    let base = (size * 43 + 25) / 50;
    let mut line = Line {
        w,
        h,
        coverage: vec![0; (w * h) as usize],
    };
    let mut half = 0;
    for c in text.chars() {
        let x = half * size / 2;
        half += if is_half(c) { 1 } else { 2 };
        if let Some(Some(g)) = io.glyphs.get(&(style.font, c)) {
            stamp(&mut line, g, x, base, style.bold, size);
        }
    }
    if !style.antialias {
        line.coverage
            .iter_mut()
            .for_each(|c| *c = if *c >= 128 { 255 } else { 0 });
    }
    line
}

impl Engine {
    pub(crate) fn style(&self, size: i32) -> Style {
        Style {
            font: FontKey {
                mincho: self.text.mincho,
                size: size.clamp(1, 512) as u16,
            },
            bold: self.text.bold,
            antialias: self.text.antialias,
        }
    }

    pub(crate) async fn render_line(&mut self, text: &str, style: Style) -> R<Line> {
        while !request(&mut self.io.borrow_mut(), style.font, text) {
            self.frame().await?;
        }
        Ok(compose(&self.io.borrow(), text, style))
    }

    fn stamp_line(&mut self, line: &Line, x: i32, y: i32, color: i32) {
        let key = self.gfx.key(color);
        let depth = self.gfx.depth();
        let c = self.gfx.unpack(key);
        let mut coverage = Coverage::new(&self.gfx.active, key as u8);
        let raw = &mut self.gfx.surface.raw;
        let r = Rect::new(x, y, line.w, line.h).clip(raw.bounds());
        for ty in r.y..r.bottom() {
            let from = &line.coverage[((ty - y) * line.w + r.x - x) as usize..][..r.w as usize];
            for (t, &a) in raw.span(r.x, ty, r.w).iter_mut().zip(from) {
                let a = u32::from(a);
                if a == 0 {
                    continue;
                }
                *t = match depth {
                    _ if a == 255 => key,
                    16 => to565(mix(c, from565(*t), a)),
                    8 => u32::from(coverage.blend(*t as u8, a as u8)),
                    _ => mix(c, *t, a),
                };
            }
        }
    }

    /// Draw a string with the chosen decoration. Gives its advance and extent.
    pub(crate) async fn draw_text(
        &mut self,
        x: i32,
        y: i32,
        text: &str,
        color: i32,
        size: i32,
    ) -> R<(i32, Rect)> {
        let Some((x, y)) = self.gfx.clip_point(x, y) else {
            return Ok((0, Rect::new(x, y, 0, 0)));
        };
        if text.is_empty() {
            return Ok((0, Rect::default()));
        }
        let mut style = self.style(size);
        if matches!(self.quirk, Quirk::Rance3 | Quirk::Rance3Eng) && color == 32 {
            style.antialias = false;
        }
        let line = self.render_line(text, style).await?;
        const OUTLINE: [(i32, i32); 4] = [(-1, 0), (1, 0), (0, -1), (0, 1)];
        let (offsets, own, grow): (&[(i32, i32)], bool, [i32; 4]) = match self.text.decoration {
            1 => (&[(0, 1)], false, [0, 0, 0, 1]),
            2 => (&[(1, 0)], false, [0, 0, 1, 0]),
            3 => (&[(1, 1)], false, [0, 0, 1, 1]),
            4 => (&OUTLINE, false, [-1, -1, 2, 2]),
            6 => (&[(1, 0)], true, [0, 0, 1, 0]),
            7 => (&[(0, 1)], true, [0, 0, 0, 1]),
            8 => (&[(1, 1)], true, [0, 0, 1, 1]),
            10 => (
                &[(-1, 0), (1, 0), (0, -1), (0, 1), (2, 2)],
                false,
                [-1, -1, 3, 3],
            ),
            _ => (&[], false, [0; 4]),
        };
        let under = if own {
            color
        } else {
            self.text.decoration_color
        };
        for &(dx, dy) in offsets {
            self.stamp_line(&line, x + dx, y + dy, under);
        }
        self.stamp_line(&line, x, y, color);
        Ok((
            line.w,
            Rect::new(x + grow[0], y + grow[1], line.w + grow[2], line.h + grow[3]),
        ))
    }

    /// Text on a transparent picture, for the sprite modules.
    pub(crate) async fn text_image(
        &mut self,
        text: &str,
        color: [u8; 3],
        style: Style,
    ) -> R<Image> {
        let line = self.render_line(text, style).await?;
        let c = rgb(color[0], color[1], color[2]);
        let mut image = Image::new(line.w, line.h, 0);
        for (t, &a) in image.px.iter_mut().zip(&line.coverage) {
            *t = u32::from(a) << 24 | c;
        }
        Ok(image)
    }
}

fn stamp(line: &mut Line, g: &Rc<GlyphBitmap>, x: i32, base: i32, bold: bool, size: i32) {
    let (gw, gh) = (g.width as i32, g.height as i32);
    if g.coverage.len() < (gw * gh) as usize {
        return;
    }
    // The original thickens its default weight by half a pixel, or by a whole
    // one at large sizes.
    let spread = u32::from(bold) * if size <= 22 { 128 } else { 255 };
    for gy in 0..gh {
        let y = base - g.top + gy;
        if !(0..line.h).contains(&y) {
            continue;
        }
        let row = &g.coverage[(gy * gw) as usize..][..gw as usize];
        for gx in 0..gw + i32::from(bold) {
            let tx = x + g.left + gx;
            if !(0..line.w).contains(&tx) {
                continue;
            }
            let at = |i: i32| {
                if (0..gw).contains(&i) {
                    u32::from(row[i as usize])
                } else {
                    0
                }
            };
            let a = (at(gx) + at(gx - 1) * spread / 255).min(255) as u8;
            let t = &mut line.coverage[(y * line.w + tx) as usize];
            *t = (*t).max(a);
        }
    }
}
