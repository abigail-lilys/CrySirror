// SPDX-License-Identifier: MPL-2.0
//! *Ever17*'s surfaces with their pixels and its screen as the program draws it.
//!
//! [`Compositor`] applies the [`SurfaceOp`]s that the machine asks for and draws the
//! machine's thread pictures onto the 800x600 back buffer the way `0x4282e0` does.
//! The pixel kernels are the shared [`packed_lanes`] and [`byte_mask_patterns`]; what
//! stays here is which one each draw mode and routine picks, with its clipping.
//!
//! The program redraws only the 40x40 tiles that changed and draws the screen-wide
//! modes (`0x1000`, `0x2000`, `0x800000`) over the rest without clearing it first. Here
//! every frame clears and redraws all tiles, which is what the program shows whenever
//! the tiles under those modes changed too.

use crate::{
    machine::Scripts,
    prt,
    surface::{MASK, Sprite, SurfaceOp, flag},
};
use anyhow::{Context, Result, bail, ensure};
use crysirror_image::{
    byte_mask_patterns::{self, Plane, RowTable},
    packed_lanes::{self, ByteRows, Rows, RowsMut},
};
use std::collections::BTreeMap;

pub const WIDTH: usize = 800;
pub const HEIGHT: usize = 600;
/// [`SurfaceOp::KeepScreen`]'s surface.
const KEPT: i32 = 62;

#[derive(Clone, Debug, PartialEq, Eq)]
enum Pixels {
    /// 32-bit, `0xAARRGGBB`, `width` words a row.
    Words(Vec<u32>),
    /// 8-bit, rows `stride` bytes apart; only the mask is loaded this way (`0x42ccb0`).
    Bytes { stride: usize, bytes: Vec<u8> },
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Picture {
    width: usize,
    height: usize,
    pixels: Pixels,
    /// The copy `0x42dd90` keeps and `0x42de00` brings back.
    kept: Option<Pixels>,
}

impl Picture {
    fn words(width: usize, height: usize, pixels: Vec<u32>) -> Self {
        Self {
            width,
            height,
            pixels: Pixels::Words(pixels),
            kept: None,
        }
    }

    fn rows(&self) -> Result<Rows<'_>> {
        match &self.pixels {
            Pixels::Words(words) => Ok(Rows {
                words,
                stride: self.width,
            }),
            Pixels::Bytes { .. } => bail!("KID 8-bit surface drawn as a picture"),
        }
    }

    fn plane(&mut self) -> Result<Plane<'_>> {
        match &mut self.pixels {
            Pixels::Bytes { stride, bytes } => Ok(Plane {
                bytes,
                stride: *stride,
                width: self.width,
                height: self.height,
            }),
            Pixels::Words(_) => bail!("KID mask routine on a 32-bit surface"),
        }
    }
}

/// A rectangle `x, y, width, height` of a surface and where it goes on the screen,
/// cut to both.
fn cut(
    [mut sx, mut sy, mut w, mut h]: [i32; 4],
    [mut x, mut y]: [i32; 2],
    source: [usize; 2],
    target: [usize; 2],
) -> Option<([usize; 2], [usize; 2], [usize; 2])> {
    for (s, d, len, whole_source, whole_target) in [
        (&mut sx, &mut x, &mut w, source[0], target[0]),
        (&mut sy, &mut y, &mut h, source[1], target[1]),
    ] {
        let low = (-*s).max(-*d).max(0);
        *s += low;
        *d += low;
        *len -= low;
        *len = (*len)
            .min(whole_source as i32 - *s)
            .min(whole_target as i32 - *d);
    }
    (w > 0 && h > 0).then(|| {
        let at = |a: i32, b: i32| [a as usize, b as usize];
        (at(sx, sy), at(x, y), at(w, h))
    })
}

/// `0x42db40` and its kin: a weight below 0 is 0, above 256 is 256.
fn clamp(weight: i32) -> i32 {
    weight.clamp(0, 256)
}

pub struct Compositor {
    surfaces: BTreeMap<i32, Picture>,
    screen: Vec<u32>,
    /// `dword_45bc60` with its speeds: row opacities of [`flag::ROWS`], or the edges of
    /// mask steps 2 and 3.
    rows: RowTable,
    /// Routines that were asked for but draw text, which is not ported yet.
    pub left_out: Vec<String>,
}

impl Default for Compositor {
    fn default() -> Self {
        Self {
            surfaces: BTreeMap::new(),
            screen: vec![0; WIDTH * HEIGHT],
            rows: RowTable::new(HEIGHT),
            left_out: Vec::new(),
        }
    }
}

impl Compositor {
    /// `0x40da70`: `mask.cps` of `system.dat` into surface 67, and its kept copy.
    pub fn start(&mut self, scripts: &dyn Scripts) -> Result<()> {
        let data = scripts
            .picture_file(3, "mask.cps")
            .context("KID mask.cps")?;
        let (width, height, stride, bytes) = prt::plane(&data)?;
        let pixels = Pixels::Bytes { stride, bytes };
        self.surfaces.insert(
            MASK,
            Picture {
                width: width as usize,
                height: height as usize,
                kept: Some(pixels.clone()),
                pixels,
            },
        );
        Ok(())
    }

    /// The screen as `0xRRGGBB` words.
    pub fn screen(&self) -> &[u32] {
        &self.screen
    }

    /// The screen as opaque RGBA bytes.
    pub fn rgba(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(self.screen.len() * 4);
        for word in &self.screen {
            let [b, g, r, _] = word.to_le_bytes();
            out.extend([r, g, b, 255]);
        }
        out
    }

    /// `0x42bc70`: a surface of the same size is kept with its kept copy, any other is
    /// made new; either way it is cleared to 0.
    fn make(&mut self, id: i32, width: usize, height: usize) -> &mut Picture {
        let same = self.surfaces.get(&id).is_some_and(|old| {
            old.width == width && old.height == height && matches!(old.pixels, Pixels::Words(_))
        });
        if !same {
            self.surfaces
                .insert(id, Picture::words(width, height, Vec::new()));
        }
        let picture = self.surfaces.get_mut(&id).expect("made above");
        picture.pixels = Pixels::Words(vec![0; width * height]);
        picture
    }

    fn put(&mut self, id: i32, words: prt::Words) {
        let (width, height) = (words.width as usize, words.height as usize);
        self.make(id, width, height).pixels = Pixels::Words(words.pixels);
    }

    /// `0x42de00`: the kept copy back over the mask.
    fn restore_mask(&mut self) -> Result<&mut Picture> {
        let mask = self.surfaces.get_mut(&MASK).context("KID surface 67")?;
        mask.pixels = mask
            .kept
            .clone()
            .context("KID surface 67 has no kept copy")?;
        Ok(mask)
    }

    pub fn apply(&mut self, op: &SurfaceOp, scripts: &dyn Scripts) -> Result<()> {
        match op {
            SurfaceOp::Create { id, width, height } => {
                self.make(*id, *width as usize, *height as usize);
            }
            SurfaceOp::Free(id) => {
                self.surfaces.remove(id);
            }
            SurfaceOp::Fill { id, color } => {
                let picture = self.surfaces.get_mut(id).context("KID fill")?;
                let [width, height] = [picture.width as i32, picture.height as i32];
                self.fill(*id, [0, 0, width, height], *color)?;
            }
            SurfaceOp::FillRect { id, rect, color } => self.fill(*id, *rect, *color)?,
            SurfaceOp::MapLeader { id, row, index } => {
                let line = crate::map::leader(*row, *index)?;
                let surface = self.surfaces.get_mut(id).context("KID map background")?;
                let Pixels::Words(out) = &mut surface.pixels else {
                    bail!("KID map on an 8-bit surface")
                };
                for (y, pixels) in line
                    .rgba
                    .chunks_exact(3200)
                    .take(surface.height)
                    .enumerate()
                {
                    for (x, pixel) in pixels.chunks_exact(4).take(surface.width).enumerate() {
                        if pixel[3] != 0 {
                            out[y * surface.width + x] = 0xc8c8c8;
                        }
                    }
                }
            }
            SurfaceOp::Sparks => {
                // 0x425e80 draws eight rays per cell. The levels at multiples
                // of four pixels are deliberately absent.
                let mut words = vec![0; 128 * 32];
                for cell in 0..4 {
                    let range = 4 * (cell + 1);
                    for r in 0..range {
                        if r != 0 && r % 4 == 0 {
                            continue;
                        }
                        let alpha = 255 * (range - r) / range;
                        for dx in [-r, 0, r] {
                            for dy in [-r, 0, r] {
                                if r != 0 && dx == 0 && dy == 0 {
                                    continue;
                                }
                                let offset = (16 + dy) * 128 + 32 * cell + 16 + dx;
                                words[offset as usize] = (alpha as u32) << 24 | 0xffffff;
                            }
                        }
                    }
                }
                self.make(68, 128, 32).pixels = Pixels::Words(words);
            }
            SurfaceOp::Load { id, archive, name } => {
                let data = scripts.picture_file(*archive, name)?;
                let words = prt::words(&data, true).with_context(|| name.clone())?;
                self.put(*id, words);
            }
            SurfaceOp::Move { from, to } => {
                // `0x42bf50`
                if let Some(picture) = self.surfaces.remove(from) {
                    self.surfaces.insert(*to, picture);
                }
            }
            SurfaceOp::KeepScreen => {
                // `0x41d0b0`
                let screen = self.screen.clone();
                self.make(KEPT, WIDTH, HEIGHT).pixels = Pixels::Words(screen);
            }
            SurfaceOp::MaskWaves { phase, wave } => {
                let mask = self.surfaces.get_mut(&MASK).context("KID surface 67")?;
                byte_mask_patterns::twin_waves(
                    mask.plane()?,
                    *phase,
                    *wave,
                    &crate::surface::sin,
                    &crate::surface::cos,
                )?;
            }
            SurfaceOp::MaskRamp { from, to } => {
                byte_mask_patterns::threshold_ramp(self.restore_mask()?.plane()?, *from, *to)?;
            }
            SurfaceOp::MaskStep {
                first,
                second,
                randoms,
            } => self.mask_step(*first, *second, randoms)?,
            SurfaceOp::MaskSweep(count) => self.rows.sweep(*count),
            SurfaceOp::LoadTinted { id, name, tint } => {
                // `0x42ce40`: decoded into surface 202, then tinted into a cleared one.
                let picture = prt::words(&scripts.picture_file(0, name)?, false)?;
                let (width, height) = (picture.width as usize, picture.height as usize);
                let mut out = vec![0; width * height];
                packed_lanes::tint(
                    Rows {
                        words: &picture.pixels,
                        stride: width,
                    },
                    RowsMut {
                        words: &mut out,
                        stride: width,
                    },
                    [width, height],
                    tint >> 24,
                    tint & 0xff_ffff,
                )?;
                self.make(*id, width, height).pixels = Pixels::Words(out);
            }
            SurfaceOp::LoadPart { id, name, rect } => self.load_part(*id, name, *rect, scripts)?,
            SurfaceOp::Blend { from, rect, to, at } => {
                let source = self.surfaces.get(from).context("KID blend source")?;
                let size = [source.width, source.height];
                let words = source.rows()?.words.to_vec();
                let target = self.surfaces.get_mut(to).context("KID blend target")?;
                let Some(([sx, sy], [x, y], area)) =
                    cut(*rect, *at, size, [target.width, target.height])
                else {
                    return Ok(());
                };
                let stride = target.width;
                let Pixels::Words(out) = &mut target.pixels else {
                    bail!("KID blend into an 8-bit surface")
                };
                packed_lanes::over(
                    Rows {
                        words: &words[sy * size[0] + sx..],
                        stride: size[0],
                    },
                    RowsMut {
                        words: &mut out[y * stride + x..],
                        stride,
                    },
                    area,
                    None,
                )?;
            }
            SurfaceOp::TrackTitle { .. } | SurfaceOp::SceneName { .. } => {
                // `0x410e00` and `0x410e70` draw with the program's fonts.
                let what = match op {
                    SurfaceOp::TrackTitle { .. } => "KID text of 0x410e00 (music titles)",
                    _ => "KID text of 0x410e70 (scene names)",
                };
                self.left_out.push(what.into());
            }
        }
        Ok(())
    }

    /// `0x42d6c0`: GDI's `Rectangle` with pen and brush of one colour covers
    /// `x .. x + width`, `y .. y + height`; GDI writes alpha 0.
    fn fill(&mut self, id: i32, [x, y, w, h]: [i32; 4], color: u32) -> Result<()> {
        let picture = self.surfaces.get_mut(&id).context("KID fill")?;
        let stride = picture.width;
        let rows = picture.height;
        let Pixels::Words(words) = &mut picture.pixels else {
            bail!("KID fill of an 8-bit surface")
        };
        let xs = x.max(0) as usize..(x.saturating_add(w)).clamp(0, stride as i32) as usize;
        let ys = y.max(0) as usize..(y.saturating_add(h)).clamp(0, rows as i32) as usize;
        for row in ys {
            if !xs.is_empty() {
                words[row * stride..][xs.clone()].fill(color & 0xff_ffff);
            }
        }
        Ok(())
    }

    /// `0x42e1a0` after `0x42de00`.
    fn mask_step(&mut self, kind: i32, count: i32, randoms: &[(u32, u32)]) -> Result<()> {
        self.restore_mask()?.plane()?.bytes.fill(0);
        if count == 0xffff {
            if matches!(kind, 2 | 3) {
                self.rows.start_falling(WIDTH as i32, randoms)?;
            }
            return Ok(());
        }
        let mask = self.surfaces.get_mut(&MASK).context("KID surface 67")?;
        match kind {
            0 | 1 => byte_mask_patterns::column_steps(mask.plane()?, kind == 0, count),
            2 | 3 => self.rows.fall(mask.plane()?, kind == 3),
            _ => Ok(()),
        }
    }

    /// `0x42c680`: plain 24-bit backgrounds stretch the rectangle over 800x600 with
    /// `StretchBlt`, others load whole.
    fn load_part(
        &mut self,
        id: i32,
        name: &str,
        [sx, sy, sw, sh]: [i32; 4],
        scripts: &dyn Scripts,
    ) -> Result<()> {
        let data = scripts.picture_file(1, name)?;
        let header = prt::header(&data)?;
        let picture = prt::words(&data, true)?;
        if header.bits == 8 || header.placed.is_some() {
            self.put(id, picture);
            return Ok(());
        }
        // The alpha plane would be read from where 800x600 puts it.
        ensure!(
            !header.has_alpha,
            "KID {name}: a stretched picture with alpha"
        );
        ensure!(sw > 0 && sh > 0, "KID {name}: stretch of {sw}x{sh}");
        let width = picture.width as i64;
        let mut out = vec![0; WIDTH * HEIGHT];
        // `StretchBlt` with the default stretch mode, taken as nearest sampling; GDI's
        // exact sample positions are not confirmed.
        for (y, row) in out.chunks_exact_mut(WIDTH).enumerate() {
            let from_y = i64::from(sy) + y as i64 * i64::from(sh) / HEIGHT as i64;
            for (x, out) in row.iter_mut().enumerate() {
                let from_x = i64::from(sx) + x as i64 * i64::from(sw) / WIDTH as i64;
                if (0..width).contains(&from_x) && (0..i64::from(picture.height)).contains(&from_y)
                {
                    *out = picture.pixels[(from_y * width + from_x) as usize];
                }
            }
        }
        self.make(id, WIDTH, HEIGHT).pixels = Pixels::Words(out);
        Ok(())
    }

    /// `0x4282e0`: the screen cleared to `dword_457808` (black) and every sprite drawn
    /// in order.
    pub fn compose(&mut self, sprites: &[Sprite]) -> Result<()> {
        self.screen.fill(0);
        for sprite in sprites {
            self.sprite(sprite)?;
        }
        Ok(())
    }

    fn sprite(&mut self, sprite: &Sprite) -> Result<()> {
        // `0x42d5e0` has no cells for surfaces from 200 on or missing ones.
        if !(0..200).contains(&sprite.surface) || !self.surfaces.contains_key(&sprite.surface) {
            return Ok(());
        }
        let [x, y] = sprite.at;
        let fits = x <= WIDTH as i32 && y <= HEIGHT as i32;
        if sprite.flags & flag::ROWS != 0 {
            if fits {
                self.rows_draw(sprite)?;
            }
        } else if sprite.flags & flag::MASKED != 0 {
            if fits {
                self.masked(sprite)?;
            }
        } else if sprite.flags & flag::SCREEN != 0 {
            self.draw(sprite, [0, y, WIDTH as i32, HEIGHT as i32], [0, 0])?;
        } else if fits {
            // `0x428660`
            self.draw(sprite, sprite.source, sprite.at)?;
        }
        Ok(())
    }

    /// The modes of `0x428870` and of the screen-wide branch of `0x4282e0`.
    fn draw(&mut self, sprite: &Sprite, rect: [i32; 4], at: [i32; 2]) -> Result<()> {
        let picture = &self.surfaces[&sprite.surface];
        let Some(([sx, sy], [x, y], area)) =
            cut(rect, at, [picture.width, picture.height], [WIDTH, HEIGHT])
        else {
            return Ok(());
        };
        let source = picture.rows()?;
        let source = Rows {
            words: &source.words[sy * source.stride + sx..],
            stride: source.stride,
        };
        let target = RowsMut {
            words: &mut self.screen[y * WIDTH + x..],
            stride: WIDTH,
        };
        let flags = sprite.flags;
        let key = if flags & flag::KEYED != 0 {
            sprite.key
        } else {
            -1
        };
        let optional = (key != -1).then_some(key as u32);
        let weight = sprite.parameter;
        if flags & flag::TOWARD != 0 {
            // `0x42ea00`: the weight is not clamped.
            packed_lanes::mix_toward(
                source,
                target,
                area,
                weight,
                key as u32,
                sprite.second_parameter as u32,
            )
        } else if flags & flag::PAIRED != 0 {
            // `0x42dc90`: the same rectangle of the other surface.
            let id = (sprite.third_parameter as u32 >> 16) as i32;
            let Some(other) = self.surfaces.get(&id).filter(|_| id < 200) else {
                return Ok(());
            };
            ensure!(
                other.width >= sx + area[0] && other.height >= sy + area[1],
                "KID surface {id} is smaller than surface {}",
                sprite.surface
            );
            let second = other.rows()?;
            let second = Rows {
                words: &second.words[sy * second.stride + sx..],
                stride: second.stride,
            };
            packed_lanes::mix_pair(source, second, target, area, clamp(weight), key as u32)
        } else if flags & flag::BLEND != 0 {
            // `0x42da50`
            packed_lanes::mix_constant(source, target, area, clamp(weight), optional)
        } else if flags & flag::KEYED != 0 {
            // `0x42d910`
            packed_lanes::copy(source, target, area, optional)
        } else if flags & flag::FADED != 0 {
            // `0x42db40`
            packed_lanes::over(source, target, area, Some(clamp(weight) as u32))
        } else if flags & flag::ALPHA != 0 {
            // `0x42dc00`
            packed_lanes::over(source, target, area, None)
        } else {
            // `0x42d910` without a key: `BitBlt`.
            packed_lanes::copy(source, target, area, None)
        }
    }

    /// The program's clipping of the row and mask modes in `0x4282e0`.
    fn clipped(sprite: &Sprite) -> Option<([i32; 4], [i32; 2])> {
        let [mut sx, mut sy, mut w, mut h] = sprite.source;
        let [mut x, mut y] = sprite.at;
        if x < 0 {
            w += x;
            sx -= x;
            x = 0;
        }
        if y < 0 {
            h += y;
            sy -= y;
            y = 0;
        }
        w = w.min(WIDTH as i32 - x);
        h = h.min(HEIGHT as i32 - y);
        (w > 0 && h > 0).then_some(([sx, sy, w, h], [x, y]))
    }

    /// `0x42e4c0` and `0x42e540`: row `599 − i` of the surface (whatever the cell's
    /// top) over the same screen row, by `0x42db40` with the row table's entry `i`, or
    /// with 255 minus it when field 37 is not 0.
    fn rows_draw(&mut self, sprite: &Sprite) -> Result<()> {
        let Some(([sx, _, w, _], [x, _])) = Self::clipped(sprite) else {
            return Ok(());
        };
        for i in 0..HEIGHT {
            let entry = self.rows.rows[i];
            let row = (HEIGHT - 1 - i) as i32;
            let mut weight = if sprite.second_parameter == 0 {
                if entry == 0 {
                    continue;
                }
                entry as u32
            } else {
                if entry == 255 {
                    continue;
                }
                255u32.wrapping_sub(entry as u32)
            };
            if weight > 0x7f {
                weight = weight.wrapping_add(1);
            }
            let weight = weight as i32;
            let weight = if weight < 0 { 0 } else { weight.min(256) };
            let picture = &self.surfaces[&sprite.surface];
            let Some(([sx, sy], [tx, ty], area)) = cut(
                [sx, row, w, 1],
                [x, row],
                [picture.width, picture.height],
                [WIDTH, HEIGHT],
            ) else {
                continue;
            };
            let source = picture.rows()?;
            packed_lanes::over(
                Rows {
                    words: &source.words[sy * source.stride + sx..],
                    stride: source.stride,
                },
                RowsMut {
                    words: &mut self.screen[ty * WIDTH + tx..],
                    stride: WIDTH,
                },
                area,
                Some(weight as u32),
            )?;
        }
        Ok(())
    }

    /// `0x42e960`: through surface 67, whose byte for screen pixel `x, y` the program
    /// reads at `y · stride + 4 · x` (the address of a 32-bit pixel) and then one byte
    /// further per pixel.
    fn masked(&mut self, sprite: &Sprite) -> Result<()> {
        let Some((rect, at)) = Self::clipped(sprite) else {
            return Ok(());
        };
        let picture = &self.surfaces[&sprite.surface];
        let Some(([sx, sy], [x, y], area)) =
            cut(rect, at, [picture.width, picture.height], [WIDTH, HEIGHT])
        else {
            return Ok(());
        };
        let mask = self.surfaces.get(&MASK).context("KID surface 67")?;
        let bytes: Vec<u8>;
        let (bytes, stride) = match &mask.pixels {
            Pixels::Bytes { stride, bytes } => (bytes.as_slice(), *stride),
            Pixels::Words(words) => {
                bytes = words.iter().flat_map(|word| word.to_le_bytes()).collect();
                (bytes.as_slice(), mask.width * 4)
            }
        };
        let start = y * stride + 4 * x;
        let bytes = bytes
            .get(start..)
            .context("KID masked picture reads past surface 67")?;
        let source = picture.rows()?;
        packed_lanes::mask(
            Rows {
                words: &source.words[sy * source.stride + sx..],
                stride: source.stride,
            },
            RowsMut {
                words: &mut self.screen[y * WIDTH + x..],
                stride: WIDTH,
            },
            area,
            ByteRows { bytes, stride },
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sprite(surface: i32, flags: u32) -> Sprite {
        Sprite {
            surface,
            source: [0, 0, 2, 2],
            at: [0, 0],
            flags,
            key: 0,
            parameter: 0,
            second_parameter: 0,
            third_parameter: 0,
        }
    }

    #[test]
    fn cutting_keeps_both_rectangles_inside() {
        assert_eq!(
            cut([10, 10, 50, 50], [-5, 590], [40, 100], [800, 600]),
            Some(([15, 10], [0, 590], [25, 10]))
        );
        assert_eq!(cut([0, 0, 5, 5], [800, 0], [5, 5], [800, 600]), None);
    }

    #[test]
    fn modes_pick_their_kernels() {
        let mut compositor = Compositor::default();
        compositor.surfaces.insert(
            1,
            Picture::words(2, 2, vec![0xff11_2233, 0x0044_5566, 0x8077_8899, 7]),
        );
        let mut opaque = sprite(1, flag::VISIBLE);
        compositor.compose(&[opaque.clone()]).unwrap();
        assert_eq!(&compositor.screen[..2], &[0xff11_2233, 0x0044_5566]);
        assert_eq!(compositor.screen[WIDTH + 1], 7);
        opaque.flags |= flag::KEYED;
        opaque.key = 7;
        compositor.compose(&[opaque]).unwrap();
        assert_eq!(compositor.screen[WIDTH + 1], 0);
        let alpha = sprite(1, flag::VISIBLE | flag::ALPHA);
        compositor.compose(&[alpha]).unwrap();
        assert_eq!(compositor.screen[0], 0xff11_2233);
        assert_eq!(compositor.screen[1], 0);
        let mut screen = sprite(1, flag::VISIBLE | flag::SCREEN);
        screen.at = [300, 1];
        compositor.compose(&[screen]).unwrap();
        assert_eq!(compositor.screen[0], 0x8077_8899);
    }

    #[test]
    fn row_table_fades_rows_from_the_bottom() {
        let mut compositor = Compositor::default();
        compositor
            .surfaces
            .insert(1, Picture::words(1, HEIGHT, vec![0xff00_00ff; HEIGHT]));
        compositor.rows.rows[0] = 255;
        let mut rows = sprite(1, flag::VISIBLE | flag::ROWS);
        rows.source = [0, 0, 1, HEIGHT as i32];
        // 255 becomes 256, which scales alpha 255 to 255: `(0xff · 255) >> 8`.
        compositor.compose(&[rows.clone()]).unwrap();
        assert_eq!(compositor.screen[(HEIGHT - 1) * WIDTH] & 0xff, 0xfe);
        assert_eq!(compositor.screen[0], 0);
        rows.second_parameter = 1;
        compositor.compose(&[rows]).unwrap();
        assert_eq!(compositor.screen[(HEIGHT - 1) * WIDTH], 0);
        assert_eq!(compositor.screen[0] & 0xff, 0xfe);
    }
}
