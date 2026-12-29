// SPDX-License-Identifier: MPL-2.0
//! DIBs in EMF records use offsets into the enclosing record. Scan ranges
//! count from the first physical row, including for bottom-up DIBs.
use super::*;

pub(super) struct Dib<'a> {
    pub info: &'a [u8],
    pub bits: &'a [u8],
    pub width: u32,
    pub height: u32,
    pub bottom_up: bool,
    pub depth: u16,
    pub codec: u32,
    header: usize,
    palette_len: usize,
}

impl<'a> Dib<'a> {
    pub(super) fn read(data: &'a [u8], r: &mut Input) -> Result<Option<Self>> {
        let off = r.count(data.len())?;
        let len = r.count(data.len())?;
        let bits = r.count(data.len())?;
        let n = r.count(data.len())?;
        if len == 0 && n == 0 {
            return Ok(None);
        }
        let info = block(data, off, len)?;
        let bits = block(data, bits, n)?;
        let mut b = Input(info);
        let header = b.count(len)?;
        ensure!(header >= 40, "short GDI bitmap header");
        let width = b.dword()?;
        let h = b.dword()? as i32;
        let height = h.unsigned_abs();
        ensure!(
            width > 0
                && height > 0
                && crate::rgba_len(width, height)? <= MAX_BYTES
                && b.word()? == 1,
            "invalid GDI bitmap dimensions"
        );
        let depth = b.word()?;
        let codec = b.dword()?;
        b.take(12)?;
        let used = b.dword()? as usize;
        let palette_len = if (1..=8).contains(&depth) {
            if used == 0 {
                1 << depth
            } else {
                ensure!(used <= 1 << depth, "DIB palette size");
                used
            }
        } else {
            0
        };
        Ok(Some(Self {
            info,
            bits,
            width,
            height,
            bottom_up: h > 0,
            depth,
            codec,
            header,
            palette_len,
        }))
    }

    fn palette(&self, usage: u32, dc: &Dc) -> Result<Vec<Color>> {
        let mut r = Input(&self.info[self.header..]);
        (0..self.palette_len)
            .map(|i| {
                let idx = match usage {
                    0 => {
                        let [b, g, r, _] = r.dword()?.to_le_bytes();
                        return Ok([r, g, b, 255]);
                    }
                    1 => r.word()? as usize,
                    2 => i,
                    _ => bail!("invalid DIB palette mode"),
                };
                dc.palette
                    .get(idx)
                    .copied()
                    .context("missing logical palette entry")
            })
            .collect()
    }

    // Packed strips start at local row zero. A whole stream can also be
    // supplied, so track the rows actually described before selecting a strip.
    fn rle(&self, palette: &[Color], start: u32, lines: u32) -> Result<crate::ImageSurface> {
        let four = self.codec == 2;
        ensure!(
            self.depth == if four { 4 } else { 8 },
            "RLE bit depth mismatch"
        );
        let mut r = Input(self.bits);
        let (w, h) = (self.width as usize, self.height as usize);
        let (mut x, mut y, mut extent) = (0usize, 0usize, 0usize);
        let mut indices = vec![0u8; w * h];
        loop {
            let (n, v) = (r.byte()? as usize, r.byte()?);
            match (n, v) {
                (0, 0) => {
                    x = 0;
                    y += 1;
                    ensure!(y <= h, "DIB RLE excess rows");
                    extent = y;
                }
                (0, 1) => break,
                (0, 2) => {
                    x += r.byte()? as usize;
                    y += r.byte()? as usize;
                    ensure!(x <= w && y < h, "DIB RLE delta");
                    extent = y + 1;
                }
                _ => {
                    let count = if n == 0 { v as usize } else { n };
                    ensure!(y < h && count <= w - x, "DIB RLE row overflow");
                    let bytes = if four { count.div_ceil(2) } else { count };
                    let literal = if n == 0 {
                        r.take(bytes.next_multiple_of(2))?
                    } else {
                        &[]
                    };
                    for i in 0..count {
                        let b = if n != 0 {
                            v
                        } else if four {
                            literal[i / 2]
                        } else {
                            literal[i]
                        };
                        let index = if !four {
                            b
                        } else if i % 2 == 0 {
                            b >> 4
                        } else {
                            b & 15
                        };
                        ensure!((index as usize) < palette.len(), "DIB RLE palette index");
                        indices[y * w + x + i] = index;
                    }
                    x += count;
                    extent = y + 1;
                }
            }
        }
        let base = if extent > lines as usize {
            start as usize
        } else {
            0
        };
        let mut out = crate::ImageSurface::filled(self.width, lines, [0; 4])?;
        for (i, row) in out.rgba.chunks_exact_mut(w * 4).enumerate() {
            let y = base
                + if self.bottom_up {
                    lines as usize - 1 - i
                } else {
                    i
                };
            for (p, &idx) in row.chunks_exact_mut(4).zip(&indices[y * w..][..w]) {
                p.copy_from_slice(&palette[idx as usize]);
            }
        }
        Ok(out)
    }
    pub(super) fn decode(
        &self,
        dc: &Dc,
        usage: u32,
        start: u32,
        lines: u32,
    ) -> Result<crate::ImageSurface> {
        ensure!(
            lines > 0 && start <= self.height && lines <= self.height - start,
            "DIB scan range"
        );
        if matches!(self.codec, 1 | 2) {
            return self.rle(&self.palette(usage, dc)?, start, lines);
        }
        if matches!(self.codec, 4 | 5) {
            let size =
                crate::encoded_dimensions_hint(self.bits).context("DIB encoded dimensions")?;
            ensure!(
                size[0] == self.width && (size[1] == self.height || size[1] == lines),
                "embedded DIB dimensions"
            );
            let mut image = crate::decode_standard(self.bits)?;
            ensure!(
                [image.width, image.height] == size,
                "embedded DIB size mismatch"
            );
            if size[1] != lines {
                let top = if self.bottom_up {
                    self.height - start - lines
                } else {
                    start
                };
                let pitch = self.width as usize * 4;
                let n = pitch * lines as usize;
                image
                    .rgba
                    .copy_within(top as usize * pitch..top as usize * pitch + n, 0);
                image.rgba.truncate(n);
                image.height = lines;
            }
            return Ok(image);
        }
        ensure!(
            matches!(self.codec, 0 | 3 | 6) && matches!(self.depth, 1 | 4 | 8 | 16 | 24 | 32),
            "DIB pixel format"
        );
        let pitch =
            usize::try_from((u64::from(self.width) * u64::from(self.depth)).div_ceil(32) * 4)?;
        let full = pitch
            .checked_mul(self.height as usize)
            .context("DIB pitch")?;
        let offset = if self.bits.len() >= full {
            start as usize * pitch
        } else {
            0
        };
        let rows = block(self.bits, offset, lines as usize * pitch)?;
        let mut info = self.info.to_vec();
        let signed = if self.bottom_up {
            lines as i32
        } else {
            -(lines as i32)
        };
        info[8..12].copy_from_slice(&signed.to_le_bytes());
        info[20..24].copy_from_slice(&(rows.len() as u32).to_le_bytes());
        if self.codec == 6 {
            ensure!(self.info.len() >= 56, "short DIB alpha masks");
            info[16..20].copy_from_slice(&3u32.to_le_bytes());
        }
        if usage != 0 && self.palette_len > 0 {
            info.truncate(self.header);
            for [r, g, b, _] in self.palette(usage, dc)? {
                info.extend([b, g, r, 0]);
            }
        }
        let mut file = b"BM".to_vec();
        for value in [14 + info.len() + rows.len(), 0, 14 + info.len()] {
            file.extend((value as u32).to_le_bytes());
        }
        file.extend(info);
        file.extend(rows);
        let image = crate::decode_standard(&file)?;
        ensure!(
            [self.width, lines] == [image.width, image.height],
            "GDI bitmap header mismatch"
        );
        Ok(image)
    }
    pub(super) fn mask(&self, x: i64, y: i64) -> Result<bool> {
        ensure!(
            self.depth == 1 && self.codec == 0,
            "GDI mask must be monochrome"
        );
        let x = x.rem_euclid(self.width as i64) as usize;
        let y = y.rem_euclid(self.height as i64) as usize;
        let row = if self.bottom_up {
            self.height as usize - 1 - y
        } else {
            y
        };
        let pitch = (self.width as usize).div_ceil(32) * 4;
        let v = self
            .bits
            .get(row * pitch + x / 8)
            .context("short GDI mask")?;
        Ok(v & (128 >> (x % 8)) != 0)
    }
}

// Clip the transformed source polygon in bitmap space. Applying the inverse
// only after clipping keeps out-of-bounds source pixels from smearing.
pub(super) fn crop(src: Point, span: Point, t: Affine2, size: [u32; 2]) -> Result<Vec<Cmd>> {
    let [x, y] = src;
    let [w, h] = span;
    let mut p = [[x, y], [x + w, y], [x + w, y + h], [x, y + h]]
        .map(|v| geo::transform_point(t, v))
        .to_vec();
    for axis in 0..2 {
        for (bound, sign) in [(0., 1.), (size[axis] as f32, -1.)] {
            let old = std::mem::take(&mut p);
            let Some(mut a) = old.last().copied() else {
                return Ok(vec![]);
            };
            for b in old {
                let inside = |q: Point| (q[axis] - bound) * sign >= 0.;
                if inside(a) != inside(b) {
                    let t = (bound - a[axis]) / (b[axis] - a[axis]);
                    let mut q = a;
                    q[axis] = bound;
                    q[1 - axis] += (b[1 - axis] - a[1 - axis]) * t;
                    p.push(q);
                }
                if inside(b) {
                    p.push(b)
                }
                a = b;
            }
        }
    }
    if p.len() < 3 {
        return Ok(vec![]);
    }
    geo::polygon(&p, true)
}
