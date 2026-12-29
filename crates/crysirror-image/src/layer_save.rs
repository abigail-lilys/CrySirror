// Copyright (c) 2026 CrySirror contributors.
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. A copy is available at https://mozilla.org/MPL/2.0/.
//! Layer analyses and writers from wamsoft/layerExSave
//! b0939dc9 (utils.cpp, savepng.cpp, savetlg5.cpp, tlg5/slide.cpp), over
//! RGBA rows. The native reads 32-bit BGRA; channel-order quirks of the
//! native (`isBlank` tests only the blue byte, `getAverageColor` packs
//! B,G,R,A from the high byte down, fingerprints and shrink vectors read
//! B,G,R,A) are kept so results match.
//!
//! The TLG5 slide compressor is krkrz's (`tlg5/slide.cpp`, Kirikiri Z
//! licence, as the plugin's manifest notes), ported byte for byte so files
//! match the native writer.
use anyhow::{Result, bail, ensure};
use std::io::Write;

const R: usize = 0;
const G: usize = 1;
const B: usize = 2;
const A: usize = 3;

fn px(rgba: &[u8], width: u32, x: u32, y: u32) -> &[u8] {
    let i = (y as usize * width as usize + x as usize) * 4;
    &rgba[i..i + 4]
}

/// `getCropRect` (alpha only) / `getCropRectZero` (all four bytes): the
/// `[x, y, w, h]` left once fully transparent edges are cut, `None` when the
/// whole image is transparent.
pub fn crop_rect(rgba: &[u8], width: u32, height: u32, zero: bool) -> Option<[i64; 4]> {
    let solid = |p: &[u8]| if zero { p.iter().any(|&b| b != 0) } else { p[A] != 0 };
    let column = |x: u32| (0..height).any(|y| solid(px(rgba, width, x, y)));
    let x1 = (0..width).find(|&x| column(x))?;
    let x2 = (0..width).rev().find(|&x| column(x)).unwrap_or(x1);
    let row = |y: u32| (x1..=x2).any(|x| solid(px(rgba, width, x, y)));
    // The native scans rows within the found columns; an empty row band
    // cannot occur once a solid column exists.
    let y1 = (0..height).find(|&y| row(y)).unwrap_or(height);
    let y2 = (0..height).rev().find(|&y| row(y)).map_or(-1, i64::from);
    Some([x1.into(), y1.into(), i64::from(x2 - x1 + 1), y2 - i64::from(y1) + 1])
}

/// `IS_SAME_COLOR`: equal alpha, and equal colour unless both are transparent.
fn same(p: &[u8], q: &[u8]) -> bool {
    p[A] == q[A] && (p[A] == 0 || p[..3] == q[..3])
}

/// `getDiffRect`: the bounding rectangle of differing pixels, `None` when
/// the images match.
pub fn diff_rect(image: &[u8], base: &[u8], width: u32, height: u32) -> Option<[i64; 4]> {
    let differs = |x: u32, y: u32| !same(px(base, width, x, y), px(image, width, x, y));
    let column = |x: u32| (0..height).any(|y| differs(x, y));
    let x1 = (0..width).find(|&x| column(x))?;
    let x2 = (0..width).rev().find(|&x| column(x)).unwrap_or(x1);
    let row = |y: u32| (x1..=x2).any(|x| differs(x, y));
    let y1 = (0..height).find(|&y| row(y)).unwrap_or(height);
    let y2 = (0..height).rev().find(|&y| row(y)).map_or(-1, i64::from);
    Some([x1.into(), y1.into(), i64::from(x2 - x1 + 1), y2 - i64::from(y1) + 1])
}

fn argb_to_rgba(c: u32) -> [u8; 4] {
    [(c >> 16) as u8, (c >> 8) as u8, c as u8, (c >> 24) as u8]
}

/// `getDiffPixel`: fill matching and differing pixels of `image` with the
/// given 0xAARRGGBB colours; answers how many differ.
pub fn diff_pixel(image: &mut [u8], base: &[u8], same_fill: Option<u32>, diff_fill: Option<u32>) -> i64 {
    let mut count = 0;
    for (p, q) in image.chunks_exact_mut(4).zip(base.chunks_exact(4)) {
        if same(q, p) {
            if let Some(c) = same_fill {
                p.copy_from_slice(&argb_to_rgba(c));
            }
        } else {
            if let Some(c) = diff_fill {
                p.copy_from_slice(&argb_to_rgba(c));
            }
            count += 1;
        }
    }
    count
}

/// `oozeColor(level, threshold, fillColor)`: pixels under the alpha
/// threshold take `fillColor`'s RGB, then `level` passes spread the mean
/// colour of processed 4-neighbours outward. Alpha is unchanged.
pub fn ooze_color(rgba: &mut [u8], width: u32, height: u32, level: i64, threshold: i64, fill: u32) -> Result<()> {
    ensure!(level > 0, "Invalid level count.");
    let threshold = (threshold as u8).max(1);
    let (w, h) = (width as usize, height as usize);
    let ow = w + 2;
    // -1 processed, 0 open, 1 processed this pass; a one-pixel open border.
    let mut map = vec![0i8; ow * (h + 2)];
    let at = |x: usize, y: usize| (y + 1) * ow + x + 1;
    for y in 0..h {
        for x in 0..w {
            let p = &mut rgba[(y * w + x) * 4..][..4];
            if p[A] >= threshold {
                map[at(x, y)] = -1;
            } else {
                p[R] = (fill >> 16) as u8;
                p[G] = (fill >> 8) as u8;
                p[B] = fill as u8;
            }
        }
    }
    for _ in 0..level {
        for y in 0..h {
            for x in 0..w {
                let o = at(x, y);
                if map[o] != 0 {
                    continue;
                }
                let neighbours = [
                    (map[o - ow] < 0, y.wrapping_sub(1), x),
                    (map[o + ow] < 0, y + 1, x),
                    (map[o - 1] < 0, y, x.wrapping_sub(1)),
                    (map[o + 1] < 0, y, x + 1),
                ];
                let (mut sum, mut count) = ([0u32; 3], 0u32);
                for (on, ny, nx) in neighbours {
                    if on {
                        let q = &rgba[(ny * w + nx) * 4..][..4];
                        sum[0] += u32::from(q[R]);
                        sum[1] += u32::from(q[G]);
                        sum[2] += u32::from(q[B]);
                        count += 1;
                    }
                }
                if count > 0 {
                    let p = &mut rgba[(y * w + x) * 4..][..4];
                    p[R] = (sum[0] / count) as u8;
                    p[G] = (sum[1] / count) as u8;
                    p[B] = (sum[2] / count) as u8;
                    map[o] = 1;
                }
            }
        }
        for v in &mut map {
            if *v > 0 {
                *v = -1;
            }
        }
    }
    Ok(())
}

/// `copyBlueToAlpha(src)`: the source's blue into the destination's alpha
/// over the common area.
pub fn copy_blue_to_alpha(dst: &mut [u8], dst_size: [u32; 2], src: &[u8], src_size: [u32; 2]) {
    let w = dst_size[0].min(src_size[0]);
    let h = dst_size[1].min(src_size[1]);
    for y in 0..h {
        for x in 0..w {
            let s = (y as usize * src_size[0] as usize + x as usize) * 4;
            let d = (y as usize * dst_size[0] as usize + x as usize) * 4;
            dst[d + A] = src[s + B];
        }
    }
}

/// Clip `[left, top, width, height]` to the image as the native does.
fn clip(size: [u32; 2], rect: [i64; 4]) -> [i64; 4] {
    let [mut l, mut t, mut w, mut h] = rect;
    if l < 0 {
        w += l;
        l = 0;
    }
    if t < 0 {
        h += t;
        t = 0;
    }
    let cut = l + w - i64::from(size[0]);
    if cut > 0 {
        w -= cut;
    }
    let cut = t + h - i64::from(size[1]);
    if cut > 0 {
        h -= cut;
    }
    [l, t, w, h]
}

/// `isBlank(x, y, w, h)`: true unless a pixel's first native byte (blue)
/// is non-zero inside the clipped rectangle.
pub fn is_blank(rgba: &[u8], size: [u32; 2], rect: [i64; 4]) -> bool {
    let [l, t, w, h] = clip(size, rect);
    if w < 0 || h < 0 {
        return true;
    }
    !(t..t + h).any(|y| (l..l + w).any(|x| px(rgba, size[0], x as u32, y as u32)[B] != 0))
}

/// `clearAlpha(threshold, fillColor)`: pixels with alpha at or under the
/// threshold become `fillColor & 0xffffff` with alpha 0.
pub fn clear_alpha(rgba: &mut [u8], threshold: i64, fill: u32) {
    let value = argb_to_rgba(fill & 0xff_ffff);
    for p in rgba.chunks_exact_mut(4) {
        if i64::from(p[A]) <= threshold {
            p.copy_from_slice(&value);
        }
    }
}

/// `getAverageColor(x, y, w, h)`: the native sums its bytes in B,G,R,A
/// order into variables it names a,r,g,b, so the packed answer is
/// `avgB << 24 | avgG << 16 | avgR << 8 | avgA`, as a signed 32-bit value.
pub fn average_color(rgba: &[u8], size: [u32; 2], rect: [i64; 4]) -> Result<i64> {
    let [l, t, w, h] = clip(size, rect);
    if w <= 0 || h <= 0 {
        bail!("invalid layer range");
    }
    let mut sum = [0f64; 4];
    for y in t..t + h {
        for x in l..l + w {
            let p = px(rgba, size[0], x as u32, y as u32);
            for (k, c) in [B, G, R, A].into_iter().enumerate() {
                sum[k] += f64::from(p[c]);
            }
        }
    }
    let n = (w * h) as f64;
    let v = sum.map(|s| ((s / n) as u32) & 0xff);
    Ok(i64::from((v[0] << 24 | v[1] << 16 | v[2] << 8 | v[3]) as i32))
}

/// `getFingerPrintValue(ignore_transparent)`: 64-bit FNV-1a over B,G,R,A
/// bytes (zeros for transparent pixels when ignoring them), then the size.
pub fn fingerprint(rgba: &[u8], width: u32, height: u32, ignore_transparent: bool) -> u64 {
    const BASIS: u64 = 0xCBF2_9CE4_8422_2325;
    const PRIME: u64 = 0x0000_0100_0000_01B3;
    let mut hash = BASIS;
    let mut feed = |b: u8| hash = (hash ^ u64::from(b)).wrapping_mul(PRIME);
    for p in rgba.chunks_exact(4) {
        if ignore_transparent && p[A] == 0 {
            (0..4).for_each(|_| feed(0));
        } else {
            [B, G, R, A].into_iter().for_each(|c| feed(p[c]));
        }
    }
    for i in (0..=24).rev().step_by(8) {
        feed((width >> i) as u8);
        feed((height >> i) as u8);
    }
    hash
}

/// `getShrinkVectorOctet(w, h)`: per block, the rounded mean of B,G,R,A
/// over opaque pixels divided by the block's pixel count, little-endian.
pub fn shrink_vector(rgba: &[u8], width: u32, height: u32, cols: u32, rows: u32) -> Result<Vec<u8>> {
    ensure!(cols > 0 && rows > 0, "invalid shrink vector size");
    let step_w = width.div_ceil(cols);
    let step_h = height.div_ceil(rows);
    let mut out = Vec::new();
    for y in (0..height).step_by(step_h as usize) {
        let bh = (height - y).min(step_h);
        for x in (0..width).step_by(step_w as usize) {
            let bw = (width - x).min(step_w);
            let (mut s, total) = ([0u32; 4], bw * bh);
            for by in y..y + bh {
                for bx in x..x + bw {
                    let p = px(rgba, width, bx, by);
                    if p[A] != 0 {
                        for (k, c) in [B, G, R, A].into_iter().enumerate() {
                            s[k] += u32::from(p[c]);
                        }
                    }
                }
            }
            let bias = total >> 1;
            out.extend(s.map(|v| ((v + bias) / total) as u8));
        }
    }
    Ok(out)
}

/// `Math.octetVectorSum(a, b)`: `[dot, squared distance, |a|^2, |b|^2,
/// sum a, sum b, differing bytes]`; with `b` absent the distance is |a|^2
/// and the sums over `b` are 0. `None` for mismatched lengths.
pub fn octet_vector_sum(a: &[u8], b: Option<&[u8]>) -> Option<[i64; 7]> {
    let mut w = [0i64; 7];
    match b {
        None => {
            for &v in a {
                let v = i64::from(v);
                w[1] += v * v;
                w[4] += v;
                w[6] += i64::from(v != 0);
            }
            w[2] = w[1];
        }
        Some(b) => {
            if a.len() != b.len() {
                return None;
            }
            for (&x, &y) in a.iter().zip(b) {
                let (x, y) = (i64::from(x), i64::from(y));
                w[0] += x * y;
                w[1] += (x - y) * (x - y);
                w[2] += x * x;
                w[3] += y * y;
                w[4] += x;
                w[5] += y;
                w[6] += i64::from(x != y);
            }
        }
    }
    Some(w)
}

// ---------------------------------------------------------------------------
// TLG5

const SLIDE_N: usize = 4096;
const SLIDE_M: usize = 18 + 255;

#[derive(Clone)]
struct Slide {
    // One byte past the native array: its GetMatch reads that slot only when
    // the bound check already ends the match.
    text: Vec<u8>,
    map: Vec<i32>,
    chains: Vec<(i32, i32)>,
    s: usize,
}

impl Slide {
    fn new() -> Self {
        let mut slide = Self {
            text: vec![0; SLIDE_N + SLIDE_M],
            map: vec![-1; 256 * 256],
            chains: vec![(-1, -1); SLIDE_N],
            s: 0,
        };
        for i in (0..SLIDE_N).rev() {
            slide.add_map(i);
        }
        slide
    }
    fn key(&self, p: usize) -> usize {
        usize::from(self.text[p]) + (usize::from(self.text[(p + 1) & (SLIDE_N - 1)]) << 8)
    }
    fn add_map(&mut self, p: usize) {
        let place = self.key(p);
        if self.map[place] == -1 {
            self.map[place] = p as i32;
        } else {
            let old = self.map[place] as usize;
            self.map[place] = p as i32;
            self.chains[old].0 = p as i32;
            self.chains[p].1 = old as i32;
            self.chains[p].0 = -1;
        }
    }
    fn delete_map(&mut self, p: usize) {
        let (prev, next) = self.chains[p];
        if next != -1 {
            self.chains[next as usize].0 = prev;
        }
        if prev != -1 {
            self.chains[prev as usize].1 = next;
        } else {
            let place = self.key(p);
            self.map[place] = next;
        }
        self.chains[p] = (-1, -1);
    }
    fn get_match(&self, cur: &[u8], s: usize) -> (usize, usize) {
        let mut curlen = cur.len();
        if curlen < 3 {
            return (0, 0);
        }
        let mut place = self.map[usize::from(cur[0]) + (usize::from(cur[1]) << 8)];
        let (mut maxlen, mut pos) = (0, 0);
        curlen -= 1;
        while place != -1 {
            let place_org = place as usize;
            place = self.chains[place_org].1;
            if s == place_org || s == ((place_org + 1) & (SLIDE_N - 1)) {
                continue;
            }
            let mut p = place_org + 2;
            let mut lim = SLIDE_M.min(curlen) + place_org;
            if lim >= SLIDE_N {
                if place_org <= s && s < SLIDE_N {
                    lim = s;
                } else if s < (lim & (SLIDE_N - 1)) {
                    lim = s + SLIDE_N;
                }
            } else if place_org <= s && s < lim {
                lim = s;
            }
            let mut c = 2;
            while self.text[p] == cur[c] && p < lim {
                p += 1;
                c += 1;
            }
            let len = p - place_org;
            if len > maxlen {
                pos = place_org;
                maxlen = len;
            }
            if len == SLIDE_M {
                return (maxlen, pos);
            }
        }
        (maxlen, pos)
    }
    fn push(&mut self, c: u8, s: &mut usize) {
        self.delete_map((*s + SLIDE_N - 1) & (SLIDE_N - 1));
        self.delete_map(*s);
        if *s < SLIDE_M - 1 {
            self.text[*s + SLIDE_N] = c;
        }
        self.text[*s] = c;
        self.add_map((*s + SLIDE_N - 1) & (SLIDE_N - 1));
        self.add_map(*s);
        *s = (*s + 1) & (SLIDE_N - 1);
    }
    fn encode(&mut self, input: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        if input.is_empty() {
            return out;
        }
        let mut code = [0u8; 40];
        let (mut codeptr, mut mask) = (1usize, 1u8);
        let mut s = self.s;
        let mut i = 0;
        while i < input.len() {
            let (len, pos) = self.get_match(&input[i..], s);
            if len >= 3 {
                code[0] |= mask;
                if len >= 18 {
                    code[codeptr] = pos as u8;
                    code[codeptr + 1] = ((pos & 0xf00) >> 8) as u8 | 0xf0;
                    code[codeptr + 2] = (len - 18) as u8;
                    codeptr += 3;
                } else {
                    code[codeptr] = pos as u8;
                    code[codeptr + 1] = ((pos & 0xf00) >> 8) as u8 | ((len - 3) << 4) as u8;
                    codeptr += 2;
                }
                for _ in 0..len {
                    self.push(input[i], &mut s);
                    i += 1;
                }
            } else {
                self.push(input[i], &mut s);
                code[codeptr] = input[i];
                codeptr += 1;
                i += 1;
            }
            mask = mask.wrapping_shl(1);
            if mask == 0 {
                out.extend_from_slice(&code[..codeptr]);
                mask = 1;
                codeptr = 1;
                code[0] = 0;
            }
        }
        if mask != 1 {
            out.extend_from_slice(&code[..codeptr]);
        }
        self.s = s;
        out
    }
}

/// Encode a TLG5 image (`CompressTLG5::main`), with the `TLG0.0 sds`
/// wrapper and `tags` chunk when tags are given. Tags are already narrow
/// strings. `progress(percent)` returning true cancels (`None`).
pub fn encode_tlg5(
    rgba: &[u8],
    width: u32,
    height: u32,
    tags: &[(Vec<u8>, Vec<u8>)],
    mut progress: impl FnMut(i64) -> bool,
) -> Option<Vec<u8>> {
    const BLOCK: u32 = 4;
    let mut tag_text = Vec::new();
    for (k, v) in tags {
        tag_text.extend_from_slice(format!("{}:", k.len()).as_bytes());
        tag_text.extend_from_slice(k);
        tag_text.extend_from_slice(format!("={}:", v.len()).as_bytes());
        tag_text.extend_from_slice(v);
        tag_text.push(b',');
    }
    let mut body = Vec::new();
    body.extend_from_slice(b"TLG5.0\0raw\x1a");
    body.push(4);
    for v in [width, height, BLOCK] {
        body.extend_from_slice(&v.to_le_bytes());
    }
    let blocks = if height == 0 { 0 } else { (height - 1) / BLOCK + 1 };
    let table = body.len();
    body.resize(table + blocks as usize * 4, 0);
    let mut slide = Slide::new();
    let w = width as usize;
    let mut sizes = Vec::new();
    for blk_y in (0..height).step_by(BLOCK as usize) {
        if progress(i64::from(blk_y) * 100 / i64::from(height)) {
            // The native still reports completion after breaking out.
            progress(100);
            return None;
        }
        let ylim = (blk_y + BLOCK).min(height);
        let mut planes: [Vec<u8>; 4] = Default::default();
        for y in blk_y..ylim {
            let mut prev = [0i32; 4];
            for x in 0..w {
                let cur = px(rgba, width, x as u32, y);
                let up = (y > 0).then(|| px(rgba, width, x as u32, y - 1));
                let mut val = [0i32; 4];
                for (k, c) in [B, G, R, A].into_iter().enumerate() {
                    let cl = i32::from(cur[c]) - up.map_or(0, |u| i32::from(u[c]));
                    val[k] = cl - prev[k];
                    prev[k] = cl;
                }
                planes[0].push((val[0] - val[1]) as u8);
                planes[1].push(val[1] as u8);
                planes[2].push((val[2] - val[1]) as u8);
                planes[3].push(val[3] as u8);
            }
        }
        let mut size = 0;
        for plane in &planes {
            let saved = slide.clone();
            let packed = slide.encode(plane);
            if packed.len() < plane.len() {
                body.push(0);
                body.extend_from_slice(&(packed.len() as u32).to_le_bytes());
                body.extend_from_slice(&packed);
                size += packed.len() + 5;
            } else {
                slide = saved;
                body.push(1);
                body.extend_from_slice(&(plane.len() as u32).to_le_bytes());
                body.extend_from_slice(plane);
                size += plane.len() + 5;
            }
        }
        sizes.push(size as u32);
    }
    for (i, size) in sizes.iter().enumerate() {
        body[table + i * 4..table + i * 4 + 4].copy_from_slice(&size.to_le_bytes());
    }
    progress(100);
    if tag_text.is_empty() {
        return Some(body);
    }
    let mut out = Vec::with_capacity(body.len() + tag_text.len() + 27);
    out.extend_from_slice(b"TLG0.0\0sds\x1a");
    out.extend_from_slice(&(body.len() as u32).to_le_bytes());
    out.extend_from_slice(&body);
    out.extend_from_slice(b"tags");
    out.extend_from_slice(&(tag_text.len() as u32).to_le_bytes());
    out.extend_from_slice(&tag_text);
    Some(out)
}

// ---------------------------------------------------------------------------
// PNG

/// The pHYs/oFFs/vpAg values a tag dictionary can give.
#[derive(Clone, Debug, Default)]
pub struct PngTags {
    /// `(chunk type, x, y, unit byte)` in native order.
    pub chunks: Vec<([u8; 4], i32, i32, u8)>,
}

fn crc_chunk(out: &mut Vec<u8>, kind: &[u8; 4], data: &[u8]) {
    out.extend_from_slice(&(data.len() as u32).to_be_bytes());
    let start = out.len();
    out.extend_from_slice(kind);
    out.extend_from_slice(data);
    let crc = crc32fast::hash(&out[start..]);
    out.extend_from_slice(&crc.to_be_bytes());
}

/// The asynchronous writer (`CompressPNG::compress`): RGBA8 always, filter
/// byte 0 on every row, one zlib stream at `level` (-1 is zlib's default),
/// tag chunks between IHDR and IDAT. `progress` returning true cancels.
pub fn encode_png_stream(
    rgba: &[u8],
    width: u32,
    height: u32,
    tags: &PngTags,
    level: i32,
    mut progress: impl FnMut(i64) -> bool,
) -> Result<Option<Vec<u8>>> {
    ensure!((-1..=9).contains(&level), "deflate initialize");
    let mut out = b"\x89PNG\r\n\x1a\n".to_vec();
    let mut ihdr = Vec::new();
    ihdr.extend_from_slice(&width.to_be_bytes());
    ihdr.extend_from_slice(&height.to_be_bytes());
    ihdr.extend_from_slice(&[8, 6, 0, 0, 0]);
    crc_chunk(&mut out, b"IHDR", &ihdr);
    for (kind, x, y, unit) in &tags.chunks {
        let mut data = Vec::new();
        data.extend_from_slice(&x.to_be_bytes());
        data.extend_from_slice(&y.to_be_bytes());
        data.push(*unit);
        crc_chunk(&mut out, kind, &data);
    }
    let mut raw = Vec::with_capacity((width as usize * 4 + 1) * height as usize);
    for row in rgba.chunks_exact(width.max(1) as usize * 4).take(height as usize) {
        raw.push(0);
        raw.extend_from_slice(row);
    }
    let level = if level < 0 { 6 } else { level as u32 };
    let mut z = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::new(level));
    let total = raw.len().max(1);
    for (i, chunk) in raw.chunks(4096).enumerate() {
        z.write_all(chunk)?;
        let done = ((i * 4096 + chunk.len()) * 100 / total) as i64;
        if progress(done) {
            return Ok(None);
        }
    }
    let idat = z.finish()?;
    progress(100);
    crc_chunk(&mut out, b"IDAT", &idat);
    crc_chunk(&mut out, b"IEND", &[]);
    Ok(Some(out))
}

/// The synchronous writer (LodePNG path): RGB when every pixel is opaque,
/// else RGBA; tag chunks after IHDR; `level` None keeps the encoder's
/// default, Some(0) stores with no filtering, 1-9 sets the zlib level.
pub fn encode_png_sync(rgba: &[u8], width: u32, height: u32, tags: &PngTags, level: Option<i32>) -> Result<Vec<u8>> {
    if let Some(level) = level {
        ensure!((0..=9).contains(&level), "deflate initialize");
    }
    let alpha = rgba.chunks_exact(4).any(|p| p[A] != 255);
    let mut out = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut out, width, height);
        encoder.set_color(if alpha { png::ColorType::Rgba } else { png::ColorType::Rgb });
        encoder.set_depth(png::BitDepth::Eight);
        match level {
            None => {}
            Some(0) => {
                encoder.set_deflate_compression(png::DeflateCompression::NoCompression);
                encoder.set_filter(png::Filter::NoFilter);
            }
            Some(n) => encoder.set_deflate_compression(png::DeflateCompression::Level(n as u8)),
        }
        let mut writer = encoder.write_header()?;
        for (kind, x, y, unit) in &tags.chunks {
            let mut data = Vec::new();
            data.extend_from_slice(&x.to_be_bytes());
            data.extend_from_slice(&y.to_be_bytes());
            data.push(*unit);
            writer.write_chunk(png::chunk::ChunkType(*kind), &data)?;
        }
        if alpha {
            writer.write_image_data(rgba)?;
        } else {
            let rgb: Vec<u8> = rgba.chunks_exact(4).flat_map(|p| [p[R], p[G], p[B]]).collect();
            writer.write_image_data(&rgb)?;
        }
    }
    Ok(out)
}

/// `saveProvinceImage`: an 8-bit palette PNG with the native default
/// palette (3-3-2 bit ramps, index 0 transparent).
pub fn encode_province_png(labels: &[u8], width: u32, height: u32) -> Result<Vec<u8>> {
    const T2: [u8; 4] = [0, 128, 192, 255];
    const T3: [u8; 8] = [0, 64, 96, 128, 160, 192, 224, 255];
    let mut palette = Vec::with_capacity(768);
    let mut trns = Vec::with_capacity(256);
    for i in 0..256usize {
        palette.extend_from_slice(&[T3[(i >> 2) & 7], T3[(i >> 5) & 7], T2[i & 3]]);
        trns.push(if i == 0 { 0 } else { 255 });
    }
    let mut out = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut out, width, height);
        encoder.set_color(png::ColorType::Indexed);
        encoder.set_depth(png::BitDepth::Eight);
        encoder.set_palette(palette);
        encoder.set_trns(trns);
        encoder.write_header()?.write_image_data(labels)?;
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn image(w: u32, h: u32, f: impl Fn(u32, u32) -> [u8; 4]) -> Vec<u8> {
        let f = &f;
        (0..h).flat_map(|y| (0..w).flat_map(move |x| f(x, y))).collect()
    }

    #[test]
    fn crop_diff_and_fills_follow_the_native_rules() {
        let img = image(5, 4, |x, y| if (1..=3).contains(&x) && y == 2 { [9, 9, 9, 255] } else { [7, 7, 7, 0] });
        assert_eq!(crop_rect(&img, 5, 4, false), Some([1, 2, 3, 1]));
        assert_eq!(crop_rect(&img, 5, 4, true), Some([0, 0, 5, 4]));
        assert_eq!(crop_rect(&image(2, 2, |_, _| [1, 2, 3, 0]), 2, 2, false), None);
        let mut other = img.clone();
        other[(3 * 5 + 4) * 4 + 3] = 1;
        assert_eq!(diff_rect(&other, &img, 5, 4), Some([4, 3, 1, 1]));
        assert_eq!(diff_rect(&img, &img, 5, 4), None);
        let mut filled = other.clone();
        assert_eq!(diff_pixel(&mut filled, &img, None, Some(0xff00_ff00)), 1);
        assert_eq!(&filled[(3 * 5 + 4) * 4..][..4], &[0, 255, 0, 255]);
        let mut cleared = img.clone();
        clear_alpha(&mut cleared, 0, 0x123456);
        assert_eq!(&cleared[..4], &[0x12, 0x34, 0x56, 0]);
        assert!(!is_blank(&img, [5, 4], [0, 0, 5, 4]));
        assert!(is_blank(&image(2, 2, |_, _| [5, 5, 0, 255]), [2, 2], [0, 0, 2, 2]));
        assert_eq!(average_color(&image(1, 1, |_, _| [1, 2, 3, 4]), [1, 1], [0, 0, 1, 1]).unwrap(), 0x0302_0104);
    }

    #[test]
    fn ooze_spreads_neighbour_colour_into_transparent_pixels() {
        let mut img = image(3, 1, |x, _| if x == 0 { [200, 100, 50, 255] } else { [1, 1, 1, 0] });
        ooze_color(&mut img, 3, 1, 1, 1, 0).unwrap();
        assert_eq!(&img[4..8], &[200, 100, 50, 0]);
        assert_eq!(&img[8..12], &[0, 0, 0, 0]);
        ooze_color(&mut img, 3, 1, 2, 1, 0).unwrap();
        assert_eq!(&img[8..12], &[200, 100, 50, 0]);
    }

    /// The krkrz TLG5 reader's slide decoder and colour reconstruction.
    fn decode_tlg5(data: &[u8]) -> (u32, u32, Vec<u8>) {
        let le = |at: usize| u32::from_le_bytes(data[at..at + 4].try_into().unwrap());
        let (w, h, bh) = (le(12), le(16), le(20));
        let blocks = (h - 1) / bh + 1;
        let mut at = 24 + blocks as usize * 4;
        let mut text = vec![0u8; 4096];
        let mut r = 0usize;
        let mut out = vec![0u8; (w * h * 4) as usize];
        for blk in 0..blocks {
            let rows = bh.min(h - blk * bh);
            let mut planes = Vec::new();
            for _ in 0..4 {
                let flag = data[at];
                let size = le(at + 1) as usize;
                let body = &data[at + 5..at + 5 + size];
                at += 5 + size;
                if flag == 1 {
                    planes.push(body.to_vec());
                    continue;
                }
                let mut plane = Vec::new();
                let (mut i, mut flags) = (0, 0u32);
                while i < body.len() {
                    flags >>= 1;
                    if flags & 0x100 == 0 {
                        flags = u32::from(body[i]) | 0xff00;
                        i += 1;
                    }
                    if flags & 1 != 0 {
                        let (lo, hi) = (usize::from(body[i]), usize::from(body[i + 1]));
                        i += 2;
                        let mut pos = lo | ((hi & 0xf) << 8);
                        let mut len = (hi >> 4) + 3;
                        if len == 18 {
                            len += usize::from(body[i]);
                            i += 1;
                        }
                        for _ in 0..len {
                            let c = text[pos];
                            plane.push(c);
                            text[r] = c;
                            r = (r + 1) & 4095;
                            pos = (pos + 1) & 4095;
                        }
                    } else {
                        let c = body[i];
                        i += 1;
                        plane.push(c);
                        text[r] = c;
                        r = (r + 1) & 4095;
                    }
                }
                planes.push(plane);
            }
            for row in 0..rows {
                let y = blk * bh + row;
                let mut pr = [0u8; 4];
                for x in 0..w {
                    let i = (row * w + x) as usize;
                    let g = planes[1][i];
                    let d = [planes[0][i].wrapping_add(g), g, planes[2][i].wrapping_add(g), planes[3][i]];
                    let o = ((y * w + x) * 4) as usize;
                    for c in 0..4 {
                        pr[c] = pr[c].wrapping_add(d[c]);
                        let up = if y > 0 { out[o - (w * 4) as usize + [2, 1, 0, 3][c]] } else { 0 };
                        out[o + [2, 1, 0, 3][c]] = pr[c].wrapping_add(up);
                    }
                }
            }
        }
        (w, h, out)
    }

    #[test]
    fn tlg5_output_round_trips_through_the_reference_decoder() {
        let img = image(7, 9, |x, y| [(x * 30) as u8, (y * 40) as u8, 128, if x % 2 == 0 { 255 } else { 90 }]);
        let tlg = encode_tlg5(&img, 7, 9, &[], |_| false).unwrap();
        assert_eq!(&tlg[..11], b"TLG5.0\0raw\x1a");
        assert_eq!(decode_tlg5(&tlg), (7, 9, img.clone()));
        // A long repeating image exercises matches and the raw fallback.
        let big = image(64, 40, |x, y| [((x / 8) * 20) as u8, (y % 5) as u8, 3, 255]);
        let tlg = encode_tlg5(&big, 64, 40, &[], |_| false).unwrap();
        assert_eq!(decode_tlg5(&tlg).2, big);
        let tagged = encode_tlg5(&img, 7, 9, &[(b"mode".to_vec(), b"alpha".to_vec())], |_| false).unwrap();
        assert!(tagged.starts_with(b"TLG0.0\0sds\x1a"));
        assert!(tagged.ends_with(b"4:mode=5:alpha,"));
        assert!(encode_tlg5(&img, 7, 9, &[], |p| p > 0).is_none());
    }

    #[test]
    fn png_writers_round_trip() {
        let img = image(3, 2, |x, y| [x as u8 * 50, y as u8 * 90, 7, 255]);
        let tags = PngTags { chunks: vec![(*b"oFFs", 3, -4, 0)] };
        for bytes in [
            encode_png_sync(&img, 3, 2, &tags, None).unwrap(),
            encode_png_sync(&img, 3, 2, &tags, Some(0)).unwrap(),
            encode_png_stream(&img, 3, 2, &tags, -1, |_| false).unwrap().unwrap(),
        ] {
            let decoded = crate::decode_standard(&bytes).unwrap();
            assert_eq!(decoded.rgba, img);
            assert!(bytes.windows(4).any(|w| w == b"oFFs"));
        }
        let province = encode_province_png(&[0, 1, 2, 3, 4, 5], 3, 2).unwrap();
        assert!(crate::decode_standard(&province).is_ok());
    }
}
