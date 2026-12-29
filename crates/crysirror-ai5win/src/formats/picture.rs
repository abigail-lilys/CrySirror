//! Still pictures: GP4, GP8, GPX, G16, G24, G32, GPR, GCC, AKB and MMO.

use super::lzss::{Bits, unpack};
use super::{u16_at, u32_at};

/// Longest side of a picture that is read.
const SIDE: usize = 8192;
const AREA: usize = 16 * 1024 * 1024;

pub type Palette = [[u8; 3]; 256];

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Pixels {
    /// Palette indices.
    Indexed(Vec<u8>, Box<Palette>),
    /// Alpha in the top byte, then red, green and blue.
    Direct(Vec<u32>),
}

/// A decoded picture and the place it is drawn at.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Picture {
    pub x: i32,
    pub y: i32,
    pub w: usize,
    pub h: usize,
    pub pixels: Pixels,
    /// Whether the file has transparency of its own.
    pub alpha: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Gp4,
    Gp8,
    Gpx,
    G16,
    G24,
    G32,
    Gpr,
    Gcc,
    Akb,
    Mmo,
}

impl Kind {
    /// The first bytes tell some formats, the ending of the name the others.
    pub fn of(name: &str, data: &[u8]) -> Option<Self> {
        match data.get(..4)? {
            b"AKB " => return Some(Self::Akb),
            b"MMO " => return Some(Self::Mmo),
            b"R15n" | b"R15m" => return Some(Self::Gpr),
            b"G24n" | b"G24m" | b"R24n" | b"R24m" => return Some(Self::Gcc),
            _ => {}
        }
        let end = name.rsplit_once('.')?.1.to_ascii_lowercase();
        Some(match end.as_str() {
            "gp4" => Self::Gp4,
            "gp8" => Self::Gp8,
            "gpx" => Self::Gpx,
            "g16" => Self::G16,
            "g24" => Self::G24,
            "g32" => Self::G32,
            _ => return None,
        })
    }
}

/// Decode a picture. `upright` is for two titles whose G16 rows start at the
/// top.
pub fn decode(kind: Kind, data: &[u8], upright: bool) -> Result<Picture, String> {
    let made = match kind {
        Kind::Gp4 => gp4(data),
        Kind::Gp8 => gp8(data),
        Kind::Gpx => gpx(data),
        Kind::G16 => plain(data, 2, upright),
        Kind::G24 => plain(data, 3, false),
        Kind::G32 => plain(data, 4, false),
        Kind::Gpr => gpr(data),
        Kind::Gcc => gcc(data),
        Kind::Akb => akb(data),
        Kind::Mmo => mmo(data),
    };
    made.ok_or_else(|| format!("broken {kind:?} picture"))
}

fn sized(w: usize, h: usize) -> Option<(usize, usize)> {
    (w > 0 && h > 0 && w <= SIDE && h <= SIDE && w * h <= AREA).then_some((w, h))
}
fn rgb(r: u8, g: u8, b: u8) -> u32 {
    0xff00_0000 | u32::from(r) << 16 | u32::from(g) << 8 | u32::from(b)
}
/// A colour word of five bits per part. The low bits stay clear.
pub fn from555(c: u16) -> u32 {
    rgb((c >> 7 & 0xf8) as u8, (c >> 2 & 0xf8) as u8, (c << 3) as u8)
}

/// Sixteen colours in columns of four pixels.
fn gp4(data: &[u8]) -> Option<Picture> {
    let be = |at: usize| Some(u16::from_be_bytes([*data.get(at)?, *data.get(at + 1)?]));
    let (w, h) = sized(usize::from(be(4)?) + 1, usize::from(be(6)?) + 1)?;
    let mut palette = Box::new([[0; 3]; 256]);
    for i in 0..16 {
        let c = be(8 + i * 2)?;
        palette[i] = [c >> 7, c >> 12, c >> 2].map(|v| (v & 15) as u8 * 17);
    }
    let mut px = vec![0u8; w * h];
    // One list of recent colours for each colour that came before.
    let mut lists: [[u8; 16]; 17] =
        std::array::from_fn(|i| std::array::from_fn(|j| (i + j & 15) as u8));
    let mut bits = Bits::new(data.get(40..)?);
    'columns: for left in (0..w / 4).map(|c| c * 4) {
        let mut before = 16;
        let mut y = 0;
        while y < h {
            let Some(copy) = bits.bit() else {
                break 'columns;
            };
            if !copy {
                for x in left..left + 4 {
                    let Some(at) = bits.run(true, 16) else {
                        break 'columns;
                    };
                    let list = &mut lists[before];
                    list[..=(at as usize).min(15)].rotate_right(1);
                    before = list[0].into();
                    px[y * w + x] = list[0];
                }
                y += 1;
                continue;
            }
            let Some((back, up, count)) = gp4_copy(&mut bits) else {
                break 'columns;
            };
            let from_x = left as i32 - back * 4;
            let from_y = y as i32 + up;
            for i in 0..count.min(h - y) {
                let row = from_y + i as i32;
                for x in 0..4 {
                    let inside = from_x >= 0 && (0..h as i32).contains(&row);
                    px[(y + i) * w + left + x] = if inside {
                        px[row as usize * w + from_x as usize + x]
                    } else {
                        0
                    };
                }
            }
            y += count.min(h - y);
        }
    }
    Some(Picture {
        x: be(0)?.into(),
        y: be(2)?.into(),
        w,
        h,
        pixels: Pixels::Indexed(px, palette),
        alpha: false,
    })
}
/// Columns to the left, rows down and rows to copy.
fn gp4_copy(b: &mut Bits) -> Option<(i32, i32, usize)> {
    let (back, up) = if !b.bit()? {
        (1, b.number(4)? as i32 - 8)
    } else if !b.bit()? {
        // The same column can only be read from above.
        let up = match b.number(3)? as i32 - 8 {
            -8 => -16,
            -7 => -8,
            up => up,
        };
        (0, up)
    } else {
        let more = b.run(true, 255)? as i32;
        (2 + more, b.number(4)? as i32 - 8)
    };
    let count = match b.run(true, 3)? {
        0 => 2 + b.number(1)?,
        1 => 4 + b.number(2)?,
        2 => 8 + b.number(3)?,
        _ => match b.number(6)? {
            63 => 79 + b.number(10)?,
            n => 16 + n,
        },
    };
    Some((back, up, count as usize))
}

/// Place and size at the start of most formats.
fn head(data: &[u8], at: usize) -> Option<(i32, i32, usize, usize)> {
    let v = |i: usize| u16_at(data, at + i * 2);
    let (w, h) = sized(v(2)?.into(), v(3)?.into())?;
    Some((v(0)?.into(), v(1)?.into(), w, h))
}

fn gp8(data: &[u8]) -> Option<Picture> {
    let (x, y, w, h) = head(data, 0)?;
    let mut palette = Box::new([[0; 3]; 256]);
    for (c, d) in palette.iter_mut().zip(data.get(8..0x408)?.chunks_exact(4)) {
        *c = [d[2], d[1], d[0]];
    }
    let stride = w.next_multiple_of(4);
    let (raw, _) = unpack(&data[0x408..], stride * h);
    if raw.len() < stride * h {
        return None;
    }
    let rows = raw.chunks_exact(stride).rev();
    let px = rows.flat_map(|r| &r[..w]).copied().collect();
    Some(Picture {
        x,
        y,
        w,
        h,
        pixels: Pixels::Indexed(px, palette),
        alpha: false,
    })
}

/// G16, G24 and G32: packed rows from the bottom up.
fn plain(data: &[u8], bytes: usize, upright: bool) -> Option<Picture> {
    let (x, y, w, h) = head(data, 0)?;
    let stride = (w * bytes).next_multiple_of(4);
    let packed = w * h * bytes;
    let (mut raw, _) = unpack(data.get(8..)?, (stride * h).max(packed));
    if raw.len() < packed {
        return None;
    }
    raw.resize(stride * h, 0);
    let mut px = Vec::with_capacity(w * h);
    for i in 0..h {
        let row = if upright { i } else { h - 1 - i };
        px.extend(
            raw[row * stride..][..w * bytes]
                .chunks_exact(bytes)
                .map(|c| match *c {
                    [lo, hi] => from555(u16::from_le_bytes([lo, hi])),
                    [b, g, r] => rgb(r, g, b),
                    [b, g, r, a] => rgb(r, g, b) & 0xff_ffff | u32::from(a) << 24,
                    _ => 0,
                }),
        );
    }
    Some(Picture {
        x,
        y,
        w,
        h,
        pixels: Pixels::Direct(px),
        alpha: false,
    })
}

// GPX and GPR: a dictionary code over the plane of the picture, along rows or
// along columns.

/// Samples of a plane that is written along `run`.
struct Plane<T> {
    px: Vec<T>,
    w: usize,
    h: usize,
    /// Written along columns.
    turned: bool,
}

impl<T: Copy + Default> Plane<T> {
    fn new(w: usize, h: usize, turned: bool) -> Self {
        let px = vec![T::default(); w * h];
        Self { px, w, h, turned }
    }
    /// Lines, and samples in each.
    fn lines(&self) -> (usize, usize) {
        if self.turned {
            (self.w, self.h)
        } else {
            (self.h, self.w)
        }
    }
    /// Index of a sample. A place left or right of its line falls into a
    /// neighbour line, as in the original.
    fn at(&self, line: i32, place: i32) -> Option<usize> {
        let (x, y) = if self.turned {
            (line, place)
        } else {
            (place, line)
        };
        let i = y as i64 * self.w as i64 + x as i64;
        usize::try_from(i).ok().filter(|&i| i < self.px.len())
    }
    /// Copy earlier samples and give the place after them.
    fn copy(&mut self, line: usize, place: usize, bits: &mut Bits) -> Option<usize> {
        let (along, across) = offset(bits)?;
        let count = length(bits)?;
        for i in 0..count {
            let to = self.at(line as i32, (place + i) as i32);
            let from = self.at(line as i32 + across, (place + i) as i32 + along);
            let Some(to) = to else { break };
            self.px[to] = from.map_or(T::default(), |f| self.px[f]);
        }
        Some(place + count)
    }
    /// Literal samples of eight bits mixed with copies.
    fn read_bytes(&mut self, data: &[u8], value: impl Fn(u8) -> T) {
        let mut bits = Bits::new(data);
        let (lines, long) = self.lines();
        for line in 0..lines {
            let mut place = 0;
            while place < long {
                let Some(literal) = bits.bit() else { return };
                if literal {
                    let Some(b) = bits.number(8) else { return };
                    if let Some(i) = self.at(line as i32, place as i32) {
                        self.px[i] = value(b as u8);
                    }
                    place += 1;
                } else {
                    let Some(next) = self.copy(line, place, &mut bits) else {
                        return;
                    };
                    place = next;
                }
            }
        }
    }
}

fn length(b: &mut Bits) -> Option<usize> {
    const STEPS: [(u32, u32); 6] = [
        (0x2, 1),
        (0x4, 2),
        (0x8, 3),
        (0x10, 6),
        (0x50, 8),
        (0x150, 10),
    ];
    let (base, bits) = STEPS[b.run(false, 5)? as usize];
    Some((base + b.number(bits)?) as usize)
}
/// How far back along the line and across the lines a copy begins.
fn offset(b: &mut Bits) -> Option<(i32, i32)> {
    const SAME: [i32; 8] = [-1, -2, -4, -6, -8, -12, -16, -20];
    const ABOVE: [i32; 16] = [-20, -16, -12, -8, -6, -4, -2, -1, 0, 1, 2, 4, 6, 8, 12, 16];
    let across = match (b.bit()?, b.bit()?) {
        (false, false) => -4 - b.number(2)? as i32,
        (false, true) => -2 - b.number(1)? as i32,
        (true, true) => -1,
        (true, false) => 0,
    };
    let along = if across == 0 {
        SAME[b.number(3)? as usize]
    } else {
        ABOVE[b.number(4)? as usize]
    };
    Some((along, across))
}

fn gpx(data: &[u8]) -> Option<Picture> {
    let (x, y, w, h) = head(data, 0)?;
    let turned = u16_at(data, 8)? != 0;
    let mut palette = Box::new([[0; 3]; 256]);
    // The first ten colours belong to the system.
    for (c, d) in palette[10..]
        .iter_mut()
        .zip(data.get(10..0x2ce)?.chunks_exact(3))
    {
        *c = [d[0], d[1], d[2]];
    }
    let mut plane = Plane::new(w, h, turned);
    plane.read_bytes(&data[0x2ce..], |b| b);
    Some(Picture {
        x,
        y,
        w,
        h,
        pixels: Pixels::Indexed(plane.px, palette),
        alpha: false,
    })
}

/// Neighbour that the short code number `n` names.
fn neighbour(n: i32, turned: bool) -> Option<(i32, i32)> {
    Some(match n {
        0..4 => (-1 - n, 0),
        4..58 => (4 - (n - 4) % 9, -1 - (n - 4) / 9),
        58..64 if turned => (59 - n, -7),
        58..64 => (n - 59, -7),
        _ => return None,
    })
}

fn gpr(data: &[u8]) -> Option<Picture> {
    let masked = data.get(3)? == &b'm';
    let (x, y, w, h) = head(data, 4)?;
    let turned = u16_at(data, 12)?;
    let start = if masked { 18 } else { 14 };
    let mut plane = Plane::<u32>::new(w, h, turned & 1 != 0);
    gpr_colors(&mut plane, data.get(start..)?);
    if masked {
        let mask = data.get(u32_at(data, 14)? as usize..)?;
        let mut alpha = Plane::<u8>::new(w, h, turned & 2 != 0);
        // Steps of transparency, 0 to 32.
        alpha.read_bytes(mask, |b| 255 - b.saturating_mul(8));
        for (p, a) in plane.px.iter_mut().zip(alpha.px) {
            *p = *p & 0xff_ffff | u32::from(a) << 24;
        }
    }
    Some(Picture {
        x,
        y,
        w,
        h,
        pixels: Pixels::Direct(plane.px),
        alpha: masked,
    })
}
fn gpr_colors(plane: &mut Plane<u32>, data: &[u8]) -> Option<()> {
    let mut bits = Bits::new(data);
    let (lines, long) = plane.lines();
    for line in 0..lines {
        let mut place = 0;
        while place < long {
            match bits.run(true, 2)? {
                0 => {
                    let c = from555(bits.number(15)? as u16);
                    if let Some(i) = plane.at(line as i32, place as i32) {
                        plane.px[i] = c;
                    }
                    place += 1;
                }
                1 => {
                    let near = neighbour(bits.number(6)? as i32, plane.turned);
                    let from = near.and_then(|(along, across)| {
                        plane.at(line as i32 + across, place as i32 + along)
                    });
                    if let (Some(f), Some(t)) = (from, plane.at(line as i32, place as i32)) {
                        plane.px[t] = plane.px[f];
                    }
                    place += 1;
                }
                _ => place = plane.copy(line, place, &mut bits)?,
            }
        }
    }
    Some(())
}

// GCC: true colour with an optional mask of the whole screen.

/// A number that is written as its count of bits and then the bits.
fn gamma(b: &mut Bits) -> Option<u32> {
    let mut width = 0;
    while !b.bit()? {
        width += 1;
        if width >= 30 {
            return None;
        }
    }
    (0..width).try_fold(1, |n, _| Some(n << 1 | u32::from(b.bit()?)))
}

/// Bytes seen last, the newest first.
struct Recent([u8; 16]);

impl Recent {
    fn new() -> Self {
        Self(std::array::from_fn(|i| i as u8))
    }
    /// Move a byte to the front. One that is not there drops the last.
    fn touch(&mut self, b: u8) {
        let at = self.0.iter().position(|&v| v == b).unwrap_or(15);
        self.0[..=at].rotate_right(1);
        self.0[0] = b;
    }
}

/// One sorted block: move-to-front symbols, then the sort is undone.
fn sorted_block(
    control: &mut Bits,
    literals: &mut std::slice::Iter<u8>,
    size: usize,
    out: &mut Vec<u8>,
) -> Option<()> {
    let mut chunk = Vec::with_capacity(size + 2);
    let (mut runs, mut all) = (Recent::new(), Recent::new());
    let mut last = 0xffu8;
    let mut fresh = |control: &mut Bits, last: u8| {
        if !control.bit()? {
            return Some(*literals.next().unwrap_or(&0));
        }
        let by = gamma(control)? as u8;
        Some(if control.bit()? {
            last.wrapping_sub(by)
        } else {
            last.wrapping_add(by)
        })
    };
    while chunk.len() < size + 2 {
        let (b, count) = if !control.bit()? {
            let b = if control.bit()? {
                all.0[gamma(control)? as usize & 15]
            } else {
                fresh(control, last)?
            };
            (b, 1)
        } else {
            let count = gamma(control)? as usize;
            let b = if control.bit()? {
                runs.0[0]
            } else if control.bit()? {
                runs.0[gamma(control)? as usize & 15]
            } else {
                fresh(control, last)?
            };
            runs.touch(b);
            (b, count)
        };
        all.touch(b);
        last = b;
        chunk.extend(std::iter::repeat_n(b, count.min(size + 2 - chunk.len())));
    }
    let start = usize::from(u16_at(&chunk, 0)?);
    let text = &chunk[2..];
    // Places of the bytes in sorted order lead from each byte to the next.
    let mut first = [0usize; 257];
    text.iter().for_each(|&b| first[usize::from(b) + 1] += 1);
    (0..256).for_each(|i| first[i + 1] += first[i]);
    let mut next = vec![0u16; size];
    for (i, &b) in text.iter().enumerate() {
        let slot = &mut first[usize::from(b)];
        next[*slot] = i as u16;
        *slot += 1;
    }
    let mut at = usize::from(*next.get(start)?);
    for _ in 0..size {
        out.push(text[at]);
        at = next[at].into();
    }
    Some(())
}

/// Colours of the R24 kinds. Short data leaves the rest black.
fn sorted_colors(data: &[u8], at: usize, size: usize) -> Option<Vec<u8>> {
    const BLOCK: usize = 0xffff;
    let mut control = Bits::low_first(data.get(at..)?);
    let mut literals = data.get(at + u32_at(data, 0x10)? as usize..)?.iter();
    let mut out = Vec::with_capacity(size);
    while out.len() < size {
        let want = (size - out.len()).min(BLOCK);
        let end = out.len() + want;
        match control.bit() {
            None => break,
            Some(true) => {
                if sorted_block(&mut control, &mut literals, want, &mut out).is_none() {
                    break;
                }
            }
            Some(false) => {
                while out.len() < end {
                    let count = match control.bit() {
                        Some(true) => gamma(&mut control),
                        Some(false) => Some(1),
                        None => None,
                    };
                    let color = [literals.next(), literals.next(), literals.next()];
                    let (Some(count), [Some(b), Some(g), Some(r)]) = (count, color) else {
                        out.resize(size, 0);
                        return Some(out);
                    };
                    for _ in 0..(count as usize).min((end - out.len()).div_ceil(3)) {
                        out.extend([b, g, r]);
                    }
                }
            }
        }
    }
    out.resize(size, 0);
    Some(out)
}

/// The mask of a GCC picture from the bottom row up, and its width and height.
fn gcc_mask(data: &[u8]) -> Option<(Vec<u8>, usize, usize)> {
    let (w, h) = sized(u16_at(data, 0x18)?.into(), u16_at(data, 0x1a)?.into())?;
    let at = 0x20 + u32_at(data, 0x0c)? as usize;
    let mut control = Bits::low_first(data.get(at..)?);
    let literals = data.get(at + u32_at(data, 0x1c)? as usize..)?;
    let mut out = Vec::with_capacity(w * h);
    for &b in literals {
        if out.len() >= w * h {
            break;
        }
        let count = match control.bit() {
            Some(true) => gamma(&mut control),
            Some(false) => Some(1),
            None => None,
        };
        let Some(count) = count else { break };
        out.extend(std::iter::repeat_n(
            b,
            (count as usize).min(w * h - out.len()),
        ));
    }
    out.resize(w * h, 0);
    Some((out, w, h))
}

fn gcc(data: &[u8]) -> Option<Picture> {
    let (x, y, w, h) = head(data, 4)?;
    let (sorted, masked) = (data[0] == b'R', data[3] == b'm');
    let (at, size) = (if masked { 0x20 } else { 0x14 }, w * h * 3);
    let mut raw = if sorted {
        sorted_colors(data, at, size)?
    } else {
        unpack(data.get(at..)?, size).0
    };
    raw.resize(size, 0);
    let mask = masked.then(|| gcc_mask(data)).flatten();
    // The mask covers the screen. One that is too small is no use.
    let mask = mask.filter(|m| x as usize + w <= m.1 && y as usize + h <= m.2);
    let mut px = Vec::with_capacity(w * h);
    for (row, line) in raw.chunks_exact(w * 3).enumerate().rev() {
        for (col, c) in line.chunks_exact(3).enumerate() {
            let a = mask.as_ref().map_or(255, |(m, wide, high)| {
                let below = high - h - y as usize;
                m[(below + row) * wide + x as usize + col]
            });
            px.push(rgb(c[2], c[1], c[0]) & 0xff_ffff | u32::from(a) << 24);
        }
    }
    Some(Picture {
        x,
        y,
        w,
        h,
        pixels: Pixels::Direct(px),
        alpha: masked,
    })
}

/// Differences to the left in the first row and to the row before in the
/// others, for each byte.
fn undo_differences(raw: &mut [u8], stride: usize, bytes: usize) {
    for i in bytes..stride.min(raw.len()) {
        raw[i] = raw[i].wrapping_add(raw[i - bytes]);
    }
    for i in stride..raw.len() {
        raw[i] = raw[i].wrapping_add(raw[i - stride]);
    }
}

fn akb(data: &[u8]) -> Option<Picture> {
    let opaque = u32_at(data, 8)? & 0x4000_0000 != 0;
    let (x, y) = (u32_at(data, 16)? as usize, u32_at(data, 20)? as usize);
    // A header-only AKB with an empty rectangle is a solid canvas.
    // The background is BGRA, with implicit full alpha for RGB images.
    if data.len() == 32 && data[16..].iter().all(|&v| v == 0) {
        let (w, h) = sized(u16_at(data, 4)?.into(), u16_at(data, 6)?.into())?;
        let bg = u32_at(data, 12)?;
        let fill = if opaque { bg | 0xff00_0000 } else { bg };
        return Some(Picture {
            x: 0,
            y: 0,
            w,
            h,
            pixels: Pixels::Direct(vec![fill; w * h]),
            alpha: !opaque,
        });
    }
    let (right, bottom) = (u16_at(data, 24)?, u16_at(data, 28)?);
    let (w, h) = sized(
        usize::from(right).checked_sub(x)?,
        usize::from(bottom).checked_sub(y)?,
    )?;
    let bytes = if opaque { 3 } else { 4 };
    let stride = w * bytes;
    let (raw, _) = unpack(data.get(32..)?, stride * h);
    if raw.len() < stride * h {
        return None;
    }
    // The differences run from the top row down.
    let mut rows: Vec<u8> = raw.chunks_exact(stride).rev().flatten().copied().collect();
    undo_differences(&mut rows, stride, bytes);
    let px = rows.chunks_exact(bytes).map(|c| {
        let a = c.get(3).copied().unwrap_or(255);
        rgb(c[2], c[1], c[0]) & 0xff_ffff | u32::from(a) << 24
    });
    Some(Picture {
        x: x as i32,
        y: y as i32,
        w,
        h,
        pixels: Pixels::Direct(px.collect()),
        alpha: !opaque,
    })
}

/// Colour and mask each have a rectangle of their own.
fn mmo(data: &[u8]) -> Option<Picture> {
    let rect = |at: usize| {
        let v = |i: usize| Some(u32_at(data, at + i * 4)? as usize);
        let [x, y, right, bottom] = [v(0)?, v(1)?, v(2)?, v(3)?];
        let (w, h) = (right.checked_sub(x)?, bottom.checked_sub(y)?);
        (w <= SIDE && h <= SIDE && w * h <= AREA).then_some([x, y, right, bottom])
    };
    let mask_at = u32_at(data, 0x24)? as usize;
    let color = rect(0x04)?;
    let empty = |r: &[usize; 4]| r[0] == r[2] || r[1] == r[3];
    let mask = if mask_at != 0 {
        Some(rect(0x14)?).filter(|r| !empty(r))
    } else {
        None
    };
    let whole = match mask {
        None => color,
        Some(m) if empty(&color) => m,
        Some(m) => [
            color[0].min(m[0]),
            color[1].min(m[1]),
            color[2].max(m[2]),
            color[3].max(m[3]),
        ],
    };
    let (w, h) = sized(whole[2] - whole[0], whole[3] - whole[1])?;
    let mut px = vec![0u32; w * h];
    if !empty(&color) {
        let stride = (color[2] - color[0]) * 3;
        let size = stride * (color[3] - color[1]);
        let (mut raw, _) = unpack(data.get(0x28..)?, size);
        if raw.len() < size {
            return None;
        }
        // Here the differences run from the bottom row up.
        undo_differences(&mut raw, stride, 3);
        let base = if mask_at != 0 { 0xff_ffff } else { u32::MAX };
        for (row, line) in raw.chunks_exact(stride).rev().enumerate() {
            let to = (color[1] - whole[1] + row) * w + color[0] - whole[0];
            for (p, c) in px[to..].iter_mut().zip(line.chunks_exact(3)) {
                *p = rgb(c[2], c[1], c[0]) & base;
            }
        }
    }
    if let Some(m) = mask {
        let long = m[2] - m[0];
        let size = long * (m[3] - m[1]);
        let (raw, _) = unpack(data.get(0x28 + mask_at..)?, size);
        if raw.len() < size {
            return None;
        }
        for (row, line) in raw.chunks_exact(long).rev().enumerate() {
            let to = (m[1] - whole[1] + row) * w + m[0] - whole[0];
            for (p, &a) in px[to..].iter_mut().zip(line) {
                *p = *p & 0xff_ffff | u32::from(a) << 24;
            }
        }
    }
    Some(Picture {
        x: whole[0] as i32,
        y: whole[1] as i32,
        w,
        h,
        pixels: Pixels::Direct(px),
        alpha: mask_at != 0,
    })
}
