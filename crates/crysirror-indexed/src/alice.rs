//! Picture formats of System 1 to 3.0, decoded to palette indices.
//!
//! None of them has a signature, so the title decides how a picture is read.
//! Pictures of eight or sixteen colours are stored as bit planes, one plane
//! after the other in each line or column, and can refer to earlier planes and
//! lines. A picture that ends early keeps what was read.

/// Which layout a picture has.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    /// Lines of four planes.
    Gl3,
    /// Columns of four planes.
    Vsp,
    /// Columns of three planes, each line shown twice.
    Vsp200,
    /// One byte for a pixel.
    Pms,
}

#[derive(Clone, Debug)]
pub struct Picture {
    pub x: i32,
    pub y: i32,
    pub w: usize,
    pub h: usize,
    /// Sixteen colours, or 256 of a PMS. Empty when it has none.
    pub palette: Vec<[u8; 3]>,
    /// Bank of a VSP, or the mask of banks a PMS keeps to itself.
    pub bank: u16,
    pub pixels: Vec<u8>,
    /// The data ended before the picture did.
    pub cut: bool,
}

struct Data<'a>(&'a [u8], usize);

impl Data<'_> {
    fn next(&mut self) -> Option<u8> {
        let b = self.0.get(self.1).copied();
        self.1 += 1;
        b
    }
    fn count(&mut self) -> Option<usize> {
        self.next().map(usize::from)
    }
}

fn word(data: &[u8], at: usize) -> Option<i32> {
    let b = data.get(at..at + 2)?;
    Some(u16::from_le_bytes([b[0], b[1]]).into())
}

/// Colours are stored as blue, red and green, four bits each.
fn sixteen(data: &[u8]) -> Vec<[u8; 3]> {
    data.chunks_exact(3)
        .map(|c| [c[1], c[2], c[0]].map(|v| (v & 15) * 17))
        .collect()
}

/// Eight pixels from one byte of each plane.
fn merge(planes: &[u8], out: &mut [u8]) {
    for (i, o) in out.iter_mut().enumerate() {
        *o = planes
            .iter()
            .enumerate()
            .fold(0, |v, (p, b)| v | (b >> (7 - i) & 1) << p);
    }
}

/// Fill a run. False when the line is full.
fn run(line: &mut [u8], at: &mut usize, n: usize, f: impl Fn(usize) -> u8) {
    for _ in 0..n {
        if let Some(t) = line.get_mut(*at) {
            *t = f(*at);
        }
        *at += 1;
    }
}

fn gl3_line(d: &mut Data, planes: &mut [Vec<u8>; 4], older: &[Vec<u8>; 4]) -> Option<()> {
    for p in 0..4 {
        let mut line = std::mem::take(&mut planes[p]);
        // Runs from two lines above take the byte to the right.
        let above = |x: usize| older[p].get(x + 1).copied().unwrap_or(0);
        let mut x = 0;
        let mut read = || -> Option<()> {
            while x < line.len() {
                match d.next()? {
                    0 => match d.count()? {
                        n @ ..=0x7f => {
                            let v = d.next()?;
                            run(&mut line, &mut x, n, |_| v);
                        }
                        n => {
                            let v = above(x);
                            run(&mut line, &mut x, n - 0x80, |_| v);
                        }
                    },
                    1 => {
                        let v = d.next()?;
                        run(&mut line, &mut x, 1, |_| v);
                    }
                    n @ 2..=7 => {
                        let v = d.next()?;
                        run(&mut line, &mut x, n.into(), |_| v);
                    }
                    n @ 8..=13 => {
                        let v = above(x);
                        run(&mut line, &mut x, usize::from(n) - 6, |_| v);
                    }
                    code @ 14..=15 => {
                        let n = d.count()?;
                        let (from, n) = match (code, n) {
                            (14, n) => (2, n),
                            (_, n @ ..=0x7f) => (0, n),
                            (_, n) => (1, n - 0x80),
                        };
                        // A plane that refers to itself keeps the last line.
                        if from != p {
                            let other = planes[from].clone();
                            run(&mut line, &mut x, n, |x| other.get(x).copied().unwrap_or(0));
                        } else {
                            x += n;
                        }
                    }
                    v => run(&mut line, &mut x, 1, |_| v),
                }
            }
            Some(())
        };
        let done = read();
        planes[p] = line;
        done?;
    }
    Some(())
}

/// Lines of planes, as in the oldest titles.
pub fn gl3(data: &[u8]) -> Option<Picture> {
    let at = word(data, 0x30)? - 0x8000;
    let at = at.rem_euclid(0x1_0000);
    let (w, h) = (word(data, 0x32)? as usize, word(data, 0x34)? as usize);
    if w == 0 || w > 80 || h == 0 || h > 480 {
        return None;
    }
    let mut planes: [Vec<u8>; 4] = std::array::from_fn(|_| vec![0; w]);
    let mut older: [[Vec<u8>; 4]; 2] = std::array::from_fn(|_| planes.clone());
    let mut d = Data(data, 0x36);
    let mut pixels = vec![0; w * 8 * h];
    let mut cut = false;
    for line in pixels.chunks_exact_mut(w * 8) {
        if gl3_line(&mut d, &mut planes, &older[1]).is_none() {
            cut = true;
            break;
        }
        for (x, out) in line.chunks_exact_mut(8).enumerate() {
            merge(&[0, 1, 2, 3].map(|p| planes[p][x]), out);
        }
        older.swap(0, 1);
        older[0] = planes.clone();
    }
    Some(Picture {
        x: at % 80 * 8,
        y: at / 80,
        w: w * 8,
        h,
        palette: sixteen(&data[..48]),
        bank: 0,
        pixels,
        cut,
    })
}

/// Columns of planes. `PLANES` is four for 400 lines and three for 200.
fn columns<const PLANES: usize>(
    d: &mut Data,
    w: usize,
    h: usize,
    mut put: impl FnMut(usize, usize, [u8; 8]),
) -> Option<()> {
    let mut now = [const { [0u8; 480] }; PLANES];
    let mut last = now;
    let mut flip = 0;
    for x in 0..w {
        for p in 0..PLANES {
            let mut y = 0;
            while y < h {
                match d.next()? {
                    0 => {
                        let n = d.count()? + 1;
                        run(&mut now[p], &mut y, n, |y| last[p][y]);
                    }
                    1 => {
                        let n = d.count()? + 1;
                        let v = d.next()?;
                        run(&mut now[p], &mut y, n, |_| v);
                    }
                    2 => {
                        let n = d.count()? + 1;
                        let pair = [d.next()?, d.next()?];
                        let start = y;
                        run(&mut now[p], &mut y, n * 2, |y| pair[(y - start) & 1]);
                    }
                    code @ 3..=5 => {
                        let n = d.count()? + 1;
                        let other = now.get(usize::from(code) - 3).copied().unwrap_or([0; 480]);
                        run(&mut now[p], &mut y, n, |y| other[y] ^ flip);
                        flip = 0;
                    }
                    6 => flip = 0xff,
                    7 => {
                        let v = d.next()?;
                        run(&mut now[p], &mut y, 1, |_| v);
                    }
                    v => run(&mut now[p], &mut y, 1, |_| v),
                }
            }
        }
        for y in 0..h {
            let mut eight = [0; 8];
            merge(
                &std::array::from_fn::<u8, PLANES, _>(|p| now[p][y]),
                &mut eight,
            );
            put(x, y, eight);
        }
        last = now;
    }
    Some(())
}

pub fn vsp(data: &[u8], pixel_origin: bool) -> Option<Picture> {
    let [x, y, right, bottom] = [0, 2, 4, 6].map(|i| word(data, i));
    let (x, y) = (x?, y?);
    let (w, h) = (right? - x, bottom? - y);
    if !(1..=80).contains(&w) || !(1..=480).contains(&h) || data.len() < 0x3a {
        return None;
    }
    let (w, h) = (w as usize, h as usize);
    let mut pixels = vec![0; w * 8 * h];
    let done = columns::<4>(&mut Data(data, 0x3a), w, h, |x, y, eight| {
        pixels[(y * w + x) * 8..][..8].copy_from_slice(&eight);
    });
    Some(Picture {
        x: if pixel_origin { x } else { x * 8 },
        y,
        w: w * 8,
        h,
        palette: sixteen(&data[0x0a..0x3a]),
        bank: (data[9] & 15).into(),
        pixels,
        cut: done.is_none(),
    })
}

pub fn vsp200(data: &[u8]) -> Option<Picture> {
    let [x, y, right, bottom] = [0, 2, 4, 6].map(|i| word(data, i));
    let (x, y) = (x?, y?);
    let (w, h) = (right? - x, bottom? - y);
    if !(1..=80).contains(&w) || !(1..=200).contains(&h) {
        return None;
    }
    let (w, h) = (w as usize, h as usize);
    let mut pixels = vec![0; w * 8 * h * 2];
    let done = columns::<3>(&mut Data(data, 0x1a), w, h, |x, y, eight| {
        for y in [y * 2, y * 2 + 1] {
            pixels[(y * w + x) * 8..][..8].copy_from_slice(&eight);
        }
    });
    Some(Picture {
        x: x * 8,
        y: y * 2,
        w: w * 8,
        h: h * 2,
        palette: Vec::new(),
        bank: 0,
        pixels,
        cut: done.is_none(),
    })
}

fn pms_rows(d: &mut Data, w: usize, pixels: &mut [u8]) -> Option<()> {
    for y in 0..pixels.len() / w {
        let (done, rest) = pixels.split_at_mut(y * w);
        let line = &mut rest[..w];
        // Lines above the first one are empty.
        let above = |back: usize, x: usize| {
            if y >= back {
                done[(y - back) * w + x]
            } else {
                0
            }
        };
        let mut x = 0;
        while x < w {
            match d.next()? {
                code @ 0xfe.. => {
                    let n = d.count()? + 3;
                    let back = if code == 0xff { 1 } else { 2 };
                    run(line, &mut x, n, |x| above(back, x));
                }
                0xfd => {
                    let n = d.count()? + 4;
                    let v = d.next()?;
                    run(line, &mut x, n, |_| v);
                }
                0xfc => {
                    let n = d.count()? + 3;
                    let pair = [d.next()?, d.next()?];
                    let start = x;
                    run(line, &mut x, n * 2, |x| pair[(x - start) & 1]);
                }
                0xf8..=0xfb => {
                    let v = d.next()?;
                    run(line, &mut x, 1, |_| v);
                }
                v => run(line, &mut x, 1, |_| v),
            }
        }
    }
    Some(())
}

/// The first picture format with a byte for each pixel, without a tag.
pub fn pms(data: &[u8]) -> Option<Picture> {
    let [x, y, right, bottom] = [0, 2, 4, 6].map(|i| word(data, i));
    let (x, y) = (x?, y?);
    let (w, h) = (right? - x + 1, bottom? - y + 1);
    if !(1..=1024).contains(&w) || !(1..=1024).contains(&h) || data.len() < 0x320 {
        return None;
    }
    let (w, h) = (w as usize, h as usize);
    let mut pixels = vec![0; w * h];
    let done = pms_rows(&mut Data(data, 0x320), w, &mut pixels);
    Some(Picture {
        x,
        y,
        w,
        h,
        palette: data[0x20..0x320]
            .chunks_exact(3)
            .map(|c| [c[0], c[1], c[2]])
            .collect(),
        bank: word(data, 10)? as u16,
        pixels,
        cut: done.is_none(),
    })
}

pub fn decode(format: Format, data: &[u8], pixel_origin: bool) -> Option<Picture> {
    match format {
        Format::Gl3 => gl3(data),
        Format::Vsp => vsp(data, pixel_origin),
        Format::Vsp200 => vsp200(data),
        Format::Pms => pms(data),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gl3_lines_refer_to_planes_and_older_lines() {
        let mut d = vec![0; 0x30];
        // Colour 1 is blue 1, red 2, green 3.
        d[3..6].copy_from_slice(&[1, 2, 3]);
        // At column 1 of line 2, two bytes wide, three lines.
        for v in [0x8000u16 + 80 * 2 + 1, 2, 3] {
            d.extend(v.to_le_bytes());
        }
        d.extend([0x80, 1, 1]); // plane 0
        d.extend([15, 2]); // plane 1 is plane 0
        d.extend([15, 0x82]); // plane 2 is plane 1
        d.extend([0, 2, 0xff]); // plane 3 is full
        d.extend([2, 0, 2, 0, 2, 0, 2, 0]);
        d.extend([8, 2, 0, 14, 2, 2, 0]);
        let p = gl3(&d).unwrap();
        assert_eq!((p.x, p.y, p.w, p.h, p.cut), (8, 2, 16, 3, false));
        assert_eq!(p.palette[1], [0x22, 0x33, 0x11]);
        assert_eq!(p.pixels[..2], [15, 8]);
        assert_eq!((p.pixels[8], p.pixels[15]), (8, 15));
        assert!(p.pixels[16..32].iter().all(|&v| v == 0));
        // Two bytes from two lines above, taken one byte to the right.
        assert_eq!(p.pixels[32..40], [0, 0, 0, 0, 0, 0, 0, 1]);
        assert!(gl3(&d[..0x38]).unwrap().cut);
    }

    #[test]
    fn columns_can_flip_another_plane() {
        let mut d: Vec<u8> = [1u16, 4, 2, 6]
            .iter()
            .flat_map(|v| v.to_le_bytes())
            .collect();
        d.extend([0, 3]);
        d.resize(0x3a, 0);
        d.extend([2, 0, 0xf0, 0x0f, 6, 3, 1, 1, 1, 0, 4, 1]);
        let p = vsp(&d, false).unwrap();
        assert_eq!((p.x, p.y, p.w, p.h, p.bank, p.cut), (8, 4, 8, 2, 3, false));
        assert_eq!(p.pixels[..8], [1, 1, 1, 1, 10, 10, 10, 10]);
        assert_eq!(p.pixels[8..], [10, 10, 10, 10, 1, 1, 1, 1]);
        assert_eq!(vsp(&d, true).unwrap().x, 1);
        let mut low = d[..8].to_vec();
        low.resize(0x1a, 0);
        low.extend([1, 1, 0x80, 1, 1, 0, 3, 1]);
        let p = vsp200(&low).unwrap();
        assert_eq!((p.y, p.h, p.pixels[24], p.pixels[25]), (8, 4, 5, 0));
    }

    #[test]
    fn pms_lines_copy_from_above() {
        let mut d: Vec<u8> = [3u16, 5, 6, 7]
            .iter()
            .flat_map(|v| v.to_le_bytes())
            .collect();
        d.extend([1, 0, 0xfe, 0xff]);
        d.resize(0x20, 0);
        d.extend((0..=255u8).flat_map(|i| [i, 0, 255 - i]));
        d.extend([9, 0xf8, 0xfd, 1, 2, 0xff, 1, 0xfe, 0, 7]);
        let p = pms(&d).unwrap();
        assert_eq!((p.x, p.y, p.w, p.h, p.bank), (3, 5, 4, 3, 0xfffe));
        assert_eq!(p.pixels, [9, 0xfd, 1, 2, 9, 0xfd, 1, 2, 9, 0xfd, 1, 7]);
        assert_eq!(p.palette[2], [2, 0, 253]);
    }
}
