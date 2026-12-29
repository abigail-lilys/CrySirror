//! Text of the drawing libraries, as a picture.
//!
//! Two kinds of faces exist. Faces 0 and 1 are the system's gothic and mincho,
//! which the player's own fonts stand in for. Faces from 256 on are the bitmap
//! fonts of the game's `.fnl` file, with a width of their own for every
//! character. What such a font lacks comes from the gothic at three quarters
//! of the size.
use super::{
    Canvas, Desk, Outcome, Reader,
    canvas::{Mode, lay},
    inflate,
};
use crate::code_page::CodePage;
use anyhow::{Context, Result, ensure};
use crysirror_core::{
    image_processing::{
        GlyphImageBatchSpec, GlyphImageCell, GlyphImageOrigin, GlyphRasterOptions, GlyphSizeBasis,
    },
    path::{Mount, VfsPath},
    service::Glyph,
};
use std::sync::Arc;

/// How a text looks.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Style {
    pub(crate) face: i32,
    pub(crate) size: f32,
    /// As in Windows: above 550 is bold, and above 1000 bolder still.
    pub(crate) weight: i32,
    /// Extra thickness of the strokes, in pixels.
    pub(crate) bold: f32,
    pub(crate) edge: f32,
    pub(crate) color: [u8; 3],
    pub(crate) edge_color: [u8; 3],
    pub(crate) scale_x: f32,
    pub(crate) space_scale_x: f32,
    pub(crate) spacing: f32,
    pub(crate) underline: bool,
    pub(crate) strikeout: bool,
}
impl Default for Style {
    fn default() -> Self {
        Self {
            face: 0,
            size: 16.0,
            weight: 400,
            bold: 0.0,
            edge: 0.0,
            color: [255; 3],
            edge_color: [0; 3],
            scale_x: 1.0,
            space_scale_x: 1.0,
            spacing: 0.0,
            underline: false,
            strikeout: false,
        }
    }
}

/// A drawn text: its picture, where the picture stands from the place the text
/// begins, and how far the next character is.
#[derive(Clone, Debug)]
pub(crate) struct Text {
    pub(crate) picture: Option<Canvas>,
    pub(crate) offset: [i32; 2],
    pub(crate) advance: f32,
}

/// The game's bitmap fonts.
#[derive(Debug, Default)]
pub(crate) struct BitmapFonts {
    file: Vec<u8>,
    fonts: Vec<Vec<Face>>,
}
#[derive(Debug)]
struct Face {
    height: u32,
    glyphs: Vec<BitmapGlyph>,
}
#[derive(Clone, Copy, Debug)]
struct BitmapGlyph {
    width: u16,
    at: usize,
    packed: usize,
}
/// One face at one of its twelve sizes, each a whole fraction of the full size.
#[derive(Clone, Copy)]
struct Sized<'a> {
    face: &'a Face,
    part: u32,
}
impl Sized<'_> {
    fn size(self) -> f32 {
        self.face.height as f32 / self.part as f32
    }
}
/// The place of a character: all Shift-JIS codes in order, from the space on.
fn glyph_index(code: u16) -> usize {
    let (lead, trail) = ((code >> 8) as usize, (code & 0xff) as usize);
    match code {
        0x20..=0x7e => return code as usize - 0x20,
        0xa1..=0xdf => return code as usize - 0x42,
        _ => {}
    }
    if !(0x40..=0xfc).contains(&trail) || trail == 0x7f {
        return 0;
    }
    let row = match lead {
        0x81..=0x9f => lead - 0x81,
        0xe0..=0xfc => lead - 0xe0 + 31,
        _ => return 0,
    };
    158 + row * 188 + trail - 0x40 - usize::from(trail > 0x7f)
}
impl BitmapFonts {
    pub(crate) fn read(file: Vec<u8>) -> Option<Self> {
        let mut r = Reader::new(&file);
        r.magic(b"FNA\0")?;
        r.take(8)?;
        let size = usize::try_from(r.int()?).ok()?;
        let mut r = Reader::new(r.take(size)?);
        let mut fonts = Vec::new();
        for _ in 0..r.items(4)? {
            let mut faces = Vec::new();
            for _ in 0..r.items(12)? {
                let height = u32::try_from(r.int()?)
                    .ok()
                    .filter(|h| (1..=1024).contains(h))?;
                r.int()?;
                let mut glyphs = Vec::new();
                for _ in 0..r.items(10)? {
                    let width = u16::from_le_bytes(r.take(2)?.try_into().ok()?);
                    let (at, packed) = (r.int()? as u32 as usize, r.int()? as u32 as usize);
                    glyphs.push(BitmapGlyph { width, at, packed });
                }
                faces.push(Face { height, glyphs });
            }
            if faces.is_empty() {
                return None;
            }
            fonts.push(faces);
        }
        Some(Self { file, fonts })
    }
    fn sizes(&self, face: i32) -> Option<impl Iterator<Item = Sized<'_>>> {
        let font = self.fonts.get(usize::try_from(face - 256).ok()?)?;
        Some(
            font.iter()
                .flat_map(|face| (1..=12).map(move |part| Sized { face, part })),
        )
    }
    /// The nearest size a face has.
    fn nearest(&self, face: i32, size: f32) -> Option<Sized<'_>> {
        self.sizes(face)?
            .min_by(|a, b| (a.size() - size).abs().total_cmp(&(b.size() - size).abs()))
    }
    pub(crate) fn actual_size(&self, face: i32, size: f32, down: bool) -> Option<f32> {
        if down {
            let below = self
                .sizes(face)?
                .map(Sized::size)
                .filter(|s| *s <= size)
                .max_by(f32::total_cmp);
            if below.is_some() {
                return below;
            }
        }
        self.nearest(face, size).map(Sized::size)
    }
}
impl Sized<'_> {
    fn glyph(&self, code: u16) -> Option<BitmapGlyph> {
        self.face
            .glyphs
            .get(glyph_index(code))
            .copied()
            .filter(|g| g.at != 0)
    }
    fn advance(&self, code: u16) -> Option<f32> {
        Some(f32::from(self.glyph(code)?.width) / self.part as f32)
    }
    fn mask(&self, file: &[u8], code: u16) -> Option<Mask> {
        let glyph = self.glyph(code)?;
        let stride = usize::from(glyph.width).div_ceil(32) * 4;
        let height = self.face.height as usize;
        let bits = inflate(
            file.get(glyph.at..glyph.at.checked_add(glyph.packed)?)?,
            stride * height,
        )?;
        let part = self.part as usize;
        let (w, h) = (usize::from(glyph.width).div_ceil(part), height / part);
        let mut pixels = vec![0; w * h];
        for (i, out) in pixels.iter_mut().enumerate() {
            let on = (0..part * part)
                .filter(|n| {
                    let x = i % w * part + n % part;
                    // Rows are stored from the bottom.
                    let y = height - 1 - (i / w * part + n / part);
                    x < glyph.width.into() && bits[y * stride + x / 8] >> (7 - x % 8) & 1 != 0
                })
                .count();
            *out = (on * 255 / (part * part)) as u8;
        }
        Some(Mask {
            size: [w, h],
            pixels,
            advance: self.advance(code)?,
            down: 0,
        })
    }
}

/// How much of every pixel a character covers.
#[derive(Clone, Debug, Default)]
struct Mask {
    size: [usize; 2],
    pixels: Vec<u8>,
    advance: f32,
    /// Lowers the character, in pixels.
    down: i32,
}
impl Mask {
    /// Thickens the strokes by a circle; a part of a pixel counts by its share.
    fn thick(&self, width: f32) -> (Self, i32) {
        if width < 0.01 {
            return (self.clone(), 0);
        }
        let border = width.ceil() as i32;
        let (whole, part) = (width.floor(), width.fract() / 4.0);
        let mut dots = Vec::new();
        for y in -border..=border {
            for x in -border..=border {
                let d = ((x * x + y * y) as f32).sqrt();
                if d <= border as f32 {
                    dots.push((x, y, if d > whole { part } else { 1.0 }));
                }
            }
        }
        let [w, h] = [
            self.size[0] + 2 * border as usize,
            self.size[1] + 2 * border as usize,
        ];
        let mut sums = vec![0f32; w * h];
        for (i, value) in self.pixels.iter().enumerate().filter(|(_, v)| **v != 0) {
            let (x, y) = (
                (i % self.size[0]) as i32 + border,
                (i / self.size[0]) as i32 + border,
            );
            for (dx, dy, share) in &dots {
                sums[(y + dy) as usize * w + (x + dx) as usize] += f32::from(*value) * share;
            }
        }
        let pixels = sums.into_iter().map(|v| v.min(255.0) as u8).collect();
        (
            Self {
                size: [w, h],
                pixels,
                ..*self
            },
            border,
        )
    }
}
/// A character of a text: its code, its bytes as a letter, and its width class.
#[derive(Clone, Copy)]
struct Letter {
    code: u16,
    letter: char,
    double: bool,
}
fn letters(page: CodePage, text: &[u8]) -> Vec<Letter> {
    let mut out = Vec::new();
    let mut at = 0;
    while let Some(&lead) = text.get(at) {
        let double = page.is_lead(lead) && text.get(at + 1).is_some();
        let bytes = &text[at..at + 1 + usize::from(double)];
        let code = if double {
            u16::from_be_bytes([bytes[0], bytes[1]])
        } else {
            lead.into()
        };
        let letter = page.readable(bytes).chars().next().unwrap_or(' ');
        out.push(Letter {
            code,
            letter,
            double,
        });
        at += bytes.len();
    }
    out
}

/// Paints characters at their places, edges first.
fn paint(style: Style, placed: &[([i32; 2], &Mask)]) -> Result<(Option<Canvas>, [i32; 2])> {
    let border = style.edge.max(style.bold).max(0.0).ceil() as i32;
    let end = |axis: usize, size: &dyn Fn(&Mask) -> i32| {
        placed
            .iter()
            .map(|(at, m)| at[axis] + size(m))
            .max()
            .unwrap_or(0)
    };
    let right = end(0, &|m| (m.size[0] as f32 * style.scale_x).ceil() as i32);
    let bottom = end(1, &|m| m.size[1] as i32 + m.down.max(0));
    let left = placed.iter().map(|(at, _)| at[0]).min().unwrap_or(0).min(0);
    let empty = placed.iter().all(|(_, m)| m.pixels.iter().all(|p| *p == 0));
    if empty || right <= left || bottom <= 0 {
        return Ok((None, [0, 0]));
    }
    let size = [
        (right - left + 2 * border) as u32,
        (bottom + 2 * border) as u32,
    ];
    let mut picture = Canvas::new(size, [style.color[0], style.color[1], style.color[2], 0])?;
    let passes = [
        (style.edge, style.edge_color, style.edge > 0.01),
        (style.bold, style.color, true),
    ];
    for (width, color, _) in passes.into_iter().filter(|p| p.2) {
        for ([x, y], mask) in placed {
            let (mask, grown) = mask.thick(width);
            let wide = ((mask.size[0] as f32) * style.scale_x).ceil() as i32;
            for py in 0..mask.size[1] as i32 {
                for px in 0..wide {
                    let from = ((px as f32 + 0.5) / style.scale_x) as usize;
                    let a = mask.pixels[py as usize * mask.size[0] + from.min(mask.size[0] - 1)];
                    if a != 0 {
                        let at = [
                            x - left + border - grown + px,
                            y + border - grown + mask.down + py,
                        ];
                        picture.with(at[0], at[1], |p| lay(p, color, a.into()));
                    }
                }
            }
        }
    }
    Ok((Some(picture), [left - border, -border]))
}
fn compose(style: Style, letters: &[(Letter, Mask)]) -> Result<Text> {
    let mut x = 0.0f32;
    let mut placed = Vec::new();
    for (letter, mask) in letters {
        placed.push(([x.round() as i32, 0], mask));
        x += step(&style, letter, mask);
    }
    let (picture, offset) = paint(style, &placed)?;
    Ok(Text {
        picture,
        offset,
        advance: x,
    })
}
/// How far the next character is, without room for edges.
fn step(style: &Style, letter: &Letter, mask: &Mask) -> f32 {
    let scale = if letter.code == 0x20 {
        style.space_scale_x
    } else {
        style.scale_x
    };
    (mask.advance * scale + style.spacing).round()
}
/// A text of several lines, as the interface libraries set it.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Setting {
    pub(crate) text: Vec<u8>,
    pub(crate) style: Style,
    pub(crate) line_space: i32,
    /// The height of a line, when it is not that of the style.
    pub(crate) line_height: Option<i32>,
    pub(crate) x_offset: f32,
    /// Leaves room for the edge on both sides of every character.
    pub(crate) room: bool,
    /// Leaves out that room and the spacing again where the next character stands.
    pub(crate) tight: bool,
}
impl Setting {
    pub(crate) fn new(style: Style, text: Vec<u8>) -> Self {
        Self {
            text,
            style,
            line_space: 0,
            line_height: None,
            x_offset: 0.0,
            room: true,
            tight: false,
        }
    }
    pub(crate) fn height(&self) -> i32 {
        let s = &self.style;
        self.line_height
            .unwrap_or((s.size + s.bold.ceil() * 2.0 + s.edge * 2.0) as i32)
    }
}
/// A [`Setting`] as a picture, where it stands, and the size that counts for the layout.
#[derive(Clone, Debug)]
pub(crate) struct Block {
    pub(crate) picture: Option<Canvas>,
    pub(crate) offset: [i32; 2],
    pub(crate) size: [i32; 2],
}
fn compose_lines(setting: &Setting, lines: &[Vec<(Letter, Mask)>]) -> Result<Block> {
    let style = setting.style;
    let expand = if setting.room {
        style.edge.max(style.bold).max(0.0).ceil()
    } else {
        0.0
    };
    let mut placed = Vec::new();
    let (mut width, mut y) = (0, 0i32);
    for (n, line) in lines.iter().enumerate() {
        let mut x = 0i32;
        for (letter, mask) in line {
            placed.push((
                [(setting.x_offset + x as f32 + expand).round() as i32, y],
                mask,
            ));
            let mut advance = (step(&style, letter, mask) + 2.0 * expand).ceil();
            if setting.tight {
                advance -= style.spacing + 2.0 * expand;
            }
            x = x.saturating_add(advance as i32);
        }
        width = width.max(x);
        // A first line with nothing in it has no height.
        y += if n == 0 && line.is_empty() {
            0
        } else {
            setting.height()
        };
        y += if n + 1 < lines.len() {
            setting.line_space
        } else {
            0
        };
    }
    let (picture, offset) = paint(style, &placed)?;
    Ok(Block {
        picture,
        offset,
        size: [width, y],
    })
}

/// Faces that were loaded once.
#[derive(Default)]
pub(crate) struct Fonts {
    bitmaps: Option<Arc<BitmapFonts>>,
}
impl Fonts {
    /// Loads the game's bitmap fonts, if it has any.
    pub(crate) fn bitmaps(&mut self, desk: &mut Desk<'_>) -> Outcome<Arc<BitmapFonts>> {
        let storage = desk.host.storage(desk.owner)?;
        let found = desk.work_once(self.bitmaps.clone(), move |_| {
            let mut names = storage.list(Mount::Asset, "")?;
            names.sort();
            let Some(name) = names
                .into_iter()
                .find(|n| n.to_lowercase().ends_with(".fnl"))
            else {
                return Ok(BitmapFonts::default());
            };
            let reader = storage.open_asset(&VfsPath::new(Mount::Asset, &name)?)?;
            let file = crysirror_resource::read_all(reader.as_ref(), super::FILE_LIMIT)?;
            Ok(BitmapFonts::read(file).unwrap_or_else(|| {
                log::warn!(
                    "System4: the fonts in {name} cannot be read; the player's own are used"
                );
                BitmapFonts::default()
            }))
        })?;
        self.bitmaps = Some(found.clone());
        Ok(found)
    }
    /// The width of a text, without its edge.
    pub(crate) fn width(&mut self, desk: &mut Desk<'_>, style: Style, text: &[u8]) -> Outcome<f32> {
        let bitmaps = self.bitmaps(desk)?;
        let size = bitmaps.nearest(style.face, style.size);
        let sum: f32 = letters(desk.code_page(), text)
            .iter()
            .map(|l| advance(size, style.size, *l).round())
            .sum();
        Ok(sum * style.scale_x)
    }
    /// The width of a text. The games that have bitmap fonts leave room for the
    /// edge of every character.
    pub(crate) fn width_with_edge(
        &mut self,
        desk: &mut Desk<'_>,
        style: Style,
        text: &[u8],
    ) -> Outcome<f32> {
        let room = self.room(desk, &style)? * letters(desk.code_page(), text).len() as f32;
        Ok(self.width(desk, style, text)? + room * style.scale_x)
    }
    fn room(&mut self, desk: &mut Desk<'_>, style: &Style) -> Outcome<f32> {
        let has = !self.bitmaps(desk)?.fonts.is_empty();
        Ok(if has {
            2.0 * style.edge.max(style.bold)
        } else {
            0.0
        })
    }
    /// The first character of a text as a picture of its own.
    pub(crate) fn letter(
        &mut self,
        desk: &mut Desk<'_>,
        style: Style,
        text: &[u8],
        height: i32,
    ) -> Outcome<Option<Canvas>> {
        let Some(first) = letters(desk.code_page(), text).first().copied() else {
            return Ok(None);
        };
        let text = &text[..1 + usize::from(first.double)];
        let room = self.room(desk, &style)?;
        let drawn = self.draw(desk, style, text)?;
        let most = drawn
            .picture
            .as_ref()
            .map_or(0, |p| p.width() + 2 * drawn.offset[0].min(0));
        let width = ((drawn.advance + room).ceil() as i32).max(most);
        let mut canvas = Canvas::new([width, height].map(|n| n.max(1) as u32), [0; 4])?;
        stamp(
            &mut canvas,
            [(room / 2.0).ceil() as i32, 0],
            &drawn,
            Mode::Lay,
        );
        Ok(Some(canvas))
    }
    /// Draws a text in one line.
    pub(crate) fn draw(&mut self, desk: &mut Desk<'_>, style: Style, text: &[u8]) -> Outcome<Text> {
        let drawn = self.gather(desk, style, letters(desk.code_page(), text))?;
        let text = desk.work(move |_| compose(style, &drawn.masks()?))?;
        Ok(text.as_ref().clone())
    }
    /// Draws a text of several lines.
    pub(crate) fn block(&mut self, desk: &mut Desk<'_>, setting: Setting) -> Outcome<Block> {
        let page = desk.code_page();
        let rows = setting
            .text
            .split(|b| *b == b'\n')
            .map(|row| letters(page, row))
            .collect::<Vec<_>>();
        let lengths = rows.iter().map(Vec::len).collect::<Vec<_>>();
        let drawn = self.gather(desk, setting.style, rows.concat())?;
        let block = desk.work(move |_| {
            let mut drawn = drawn.masks()?.into_iter();
            let lines = lengths
                .into_iter()
                .map(|n| drawn.by_ref().take(n).collect())
                .collect::<Vec<_>>();
            compose_lines(&setting, &lines)
        })?;
        Ok(block.as_ref().clone())
    }
    fn gather(
        &mut self,
        desk: &mut Desk<'_>,
        style: Style,
        letters: Vec<Letter>,
    ) -> Outcome<Gathered> {
        ensure_style(&style)?;
        let fonts = self.bitmaps(desk)?;
        let size = fonts.nearest(style.face, style.size);
        // The player's fonts draw what the bitmap font does not have.
        let outline_size = if size.is_some() {
            style.size * 0.75
        } else {
            style.size
        };
        let pixels = outline_size.round().clamp(1.0, 256.0) as u16;
        let missing = letters
            .iter()
            .filter(|l| size.is_none_or(|s| s.glyph(l.code).is_none()));
        let missing = missing.copied().collect::<Vec<_>>();
        let outlines = if missing.is_empty() {
            Vec::new()
        } else {
            outlines(desk, &style, pixels, &missing)?
        };
        Ok(Gathered {
            fonts,
            style,
            letters,
            outlines,
            outline_size,
        })
    }
}
/// The characters of a text, those from the player's fonts drawn already.
struct Gathered {
    fonts: Arc<BitmapFonts>,
    style: Style,
    letters: Vec<Letter>,
    outlines: Vec<Mask>,
    outline_size: f32,
}
impl Gathered {
    fn masks(self) -> Result<Vec<(Letter, Mask)>> {
        let size = self.fonts.nearest(self.style.face, self.style.size);
        let down = if size.is_some() {
            ((self.style.size - self.outline_size) * 0.65).round() as i32
        } else {
            0
        };
        let mut outlines = self.outlines.into_iter();
        let mut drawn = Vec::with_capacity(self.letters.len());
        for letter in self.letters {
            let mask = match size.and_then(|s| s.glyph(letter.code).map(|_| s)) {
                Some(size) => size.mask(&self.fonts.file, letter.code).unwrap_or_default(),
                None => {
                    let mut mask = outlines.next().context("a character was not drawn")?;
                    mask.advance = advance(None, self.outline_size, letter);
                    mask.down = down;
                    mask
                }
            };
            drawn.push((letter, mask));
        }
        Ok(drawn)
    }
}
fn ensure_style(style: &Style) -> Result<()> {
    let sane = |v: f32, most: f32| v.is_finite() && (0.0..=most).contains(&v);
    ensure!(
        sane(style.size, 512.0)
            && sane(style.bold, 32.0)
            && sane(style.edge, 32.0)
            && sane(style.scale_x, 16.0)
            && style.scale_x > 0.0
            && style.spacing.abs() <= 4096.0,
        "a text style that cannot be drawn: {style:?}"
    );
    Ok(())
}
fn advance(size: Option<Sized<'_>>, pixels: f32, letter: Letter) -> f32 {
    let own = size.and_then(|s| s.advance(letter.code));
    let outline = if size.is_some() {
        pixels * 0.75
    } else {
        pixels
    };
    own.unwrap_or(if letter.double {
        outline
    } else {
        outline / 2.0
    })
}
/// Characters drawn with the player's own fonts.
fn outlines(
    desk: &mut Desk<'_>,
    style: &Style,
    size: u16,
    letters: &[Letter],
) -> Outcome<Vec<Mask>> {
    let owner = desk.owner;
    let bold = style.weight % 1000 > 550 || style.weight > 1000;
    let options = GlyphRasterOptions {
        size_basis: GlyphSizeBasis::Em,
        origin: GlyphImageOrigin::Top,
        embolden_radius: if bold {
            (f32::from(size) * 0.025).ceil() as u8
        } else {
            0
        },
        downsample_nearest: false,
        underline: style.underline,
        strikeout: style.strikeout,
        ..Default::default()
    };
    let mincho = style.face == 1;
    let letters = letters.to_vec();
    let images = desk.glyphs(move |desk| {
        let aliases = &desk
            .bridge
            .sact
            .as_ref()
            .context("no text before the screen is ready")?
            .font_aliases;
        let alias = aliases[usize::from(mincho)].clone();
        let fonts = desk.host.font_library(owner)?;
        let font = fonts
            .resolve_alias(&alias)?
            .context("the player has no font for this text")?;
        let mut cells = Vec::new();
        for l in &letters {
            let width = if l.double {
                u32::from(size)
            } else {
                u32::from(size).div_ceil(2)
            };
            let glyph = Glyph {
                glyph_id: fonts.glyph_id(&font, l.letter)?,
                x_26_6: 0,
                y_26_6: 0,
                advance_26_6: width as i32 * 64,
            };
            cells.push(GlyphImageCell {
                canvas: [width.max(1), size.into()],
                glyphs: vec![glyph],
            });
        }
        let spec = GlyphImageBatchSpec {
            font,
            size,
            cells,
            raster: options,
        };
        Ok(desk
            .host
            .image_metadata(owner)?
            .begin_glyph_image_batch(spec)?)
    })?;
    Ok(images
        .images()
        .iter()
        .map(|image| {
            let [w, h] = image.size();
            let pixels = image.rgba().chunks_exact(4).map(|p| p[3]).collect();
            Mask {
                size: [w as usize, h as usize],
                pixels,
                advance: 0.0,
                down: 0,
            }
        })
        .collect())
}
/// Lays a text over a picture. `alpha` writes into the alpha plane alone.
pub(crate) fn stamp(to: &mut Canvas, at: [i32; 2], text: &Text, mode: Mode) {
    if let Some(picture) = &text.picture {
        to.copy(
            [at[0] + text.offset[0], at[1] + text.offset[1]],
            picture,
            picture.bounds(),
            mode,
        );
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use std::io::Write;

    /// A font with one face of 4 pixels that has only the letter `A`, a box.
    pub(crate) fn font() -> Vec<u8> {
        let rows = [0xC0u8, 0, 0, 0]
            .repeat(2)
            .into_iter()
            .chain([0; 8])
            .collect::<Vec<_>>();
        let mut z = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
        z.write_all(&rows).unwrap();
        let packed = z.finish().unwrap();
        let count = 0x41 - 0x20 + 1;
        let index = 4 + 4 + 12 + count * 10;
        let mut out = b"FNA\0\0\0\0\0\0\0\0\0".to_vec();
        out.extend((index as u32).to_le_bytes());
        for v in [1u32, 1, 4, 0, count as u32] {
            out.extend(v.to_le_bytes());
        }
        for i in 0..count {
            let last = i == count - 1;
            out.extend(if last { 3u16 } else { 0 }.to_le_bytes());
            out.extend(if last { 16 + index as u32 } else { 0 }.to_le_bytes());
            out.extend(if last { packed.len() as u32 } else { 0 }.to_le_bytes());
        }
        out.extend(packed);
        out
    }
    #[test]
    fn characters_are_counted_as_in_shift_jis() {
        assert_eq!(glyph_index(0x20), 0);
        assert_eq!(glyph_index(0x7e), 94);
        assert_eq!(glyph_index(0xa1), 95);
        assert_eq!(glyph_index(0xdf), 157);
        assert_eq!(glyph_index(0x8140), 158);
        assert_eq!(glyph_index(0x8180), 158 + 63);
        assert_eq!(glyph_index(0xe040), 158 + 31 * 188);
        assert_eq!(glyph_index(0x817f), 0);
    }
    #[test]
    fn bitmap_fonts_have_sizes_widths_and_bits() {
        let fonts = BitmapFonts::read(font()).unwrap();
        assert_eq!(fonts.actual_size(256, 3.8, false), Some(4.0));
        assert_eq!(fonts.actual_size(256, 3.8, true), Some(2.0));
        assert!(fonts.nearest(257, 4.0).is_none());
        let full = fonts.nearest(256, 4.0).unwrap();
        assert_eq!(full.advance(0x41), Some(3.0));
        assert_eq!(full.advance(0x42), None);
        let mask = full.mask(&fonts.file, 0x41).unwrap();
        assert_eq!(mask.size, [3, 4]);
        // The two stored rows are the lower half.
        assert_eq!(mask.pixels[..3], [0, 0, 0]);
        assert_eq!(mask.pixels[9..], [255, 255, 0]);
        let half = fonts
            .nearest(256, 2.0)
            .unwrap()
            .mask(&fonts.file, 0x41)
            .unwrap();
        assert_eq!(half.pixels[2..], [255, 0]);
        for end in 0..200 {
            assert!(BitmapFonts::read(font()[..end].to_vec()).is_none());
        }
    }
    #[test]
    fn a_text_is_laid_out_with_edge_and_spacing() {
        let letter = Letter {
            code: 0x41,
            letter: 'A',
            double: false,
        };
        let mask = Mask {
            size: [2, 2],
            pixels: vec![255; 4],
            advance: 3.0,
            down: 0,
        };
        let style = Style {
            edge: 1.0,
            spacing: 1.0,
            color: [9, 9, 9],
            ..Default::default()
        };
        let text = compose(style, &[(letter, mask.clone()), (letter, mask)]).unwrap();
        assert_eq!(text.advance, 8.0);
        assert_eq!(text.offset, [-1, -1]);
        let picture = text.picture.unwrap();
        assert_eq!(picture.size, [8, 4]);
        assert_eq!(picture.pixel(1, 1), Some([9, 9, 9, 255]));
        assert_eq!(picture.pixel(0, 1), Some([0, 0, 0, 255]));
        assert_eq!(picture.pixel(4, 1), Some([0, 0, 0, 255]));
        assert_eq!(picture.pixel(5, 1), Some([9, 9, 9, 255]));
    }
}
