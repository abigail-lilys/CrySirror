// SPDX-License-Identifier: MIT
//! Bishop BSG and GSA images.
//!
//! Format reference: GARbro `ArcFormats/Bishop/ImageBSG.cs` and
//! `ImageGSA.cs` at `b09ee4570ccb1daf6ac56710ee8934dc0b8baeb0` (MIT, morkt
//! 2015/2017); see `SOURCE.json`. Both formats store rows bottom-up; this
//! module flips them into the shared top-left `ImageSurface` contract.
//!
//! BSG stores three colour modes crossed with three compression modes: 0
//! BGRA32, 1 BGR32 in three bytes per pixel, and 2 indexed8 with a
//! 256-entry BGRX palette. Compression 0 is raw; 1 is a per-channel RLE; 2
//! is a per-channel LZ whose literal stream is delta-coded. GSA is a 2x2
//! block predictor over planes (alpha first for BGRA32), read through a
//! least-significant-bit-first stream.
//!
//! ## `eyecatch_*.txt` sparse keyframe timelines
//!
//! `define.bsa` carries 15 `eyecatch_*.txt` documents beside the 19
//! `*_anim_sc.txt` playlists. They share the `<layer …>` root but are a
//! different asset: they carry no `count`, a fractional `fps` and sparse
//! `opacity`/`pos` keyframes instead of a `layer` index per frame.
//! [`EyecatchTimeline`] decodes them and samples each channel through the
//! shared [`sample_integer_line`], so this adapter adds no second
//! interpolator; [`crate::layout`] keeps refusing the family because its
//! parser is the `*_anim_sc.txt` playlist grammar.
//!
//! The in-segment curve is a **declared mapping**, not an observed one: the
//! sample is static, so nothing in it shows how the engine interpolates
//! between two keyframes. What the corpus does fix is the keyframe set
//! itself — 15 documents, 38 keyframes, every document carrying `fps`,
//! `begin`, `end` and `continue` on the root and `no` on every frame, with
//! `opacity` and `pos` present or absent per keyframe.
use anyhow::{Context, Result, ensure};
use crysirror_image::{DecoderRegistry, ImageDecoder, ImageSurface, rgba_len};
use crysirror_scene::animation::sample_integer_line;
use std::sync::Arc;

/// Standalone image signature of one BSG frame.
pub const BSS_GRAPHICS_SIGNATURE: &[u8] = b"BSS-Graphics\0";
/// Layer container signature; `composition_parts` splits it into frames.
pub const BSS_COMPOSITION_SIGNATURE: &[u8] = b"BSS-Composition\0";

/// GARbro's `GsaFormat.Signature` constant `0x4D428E8C` is compared against a
/// little-endian u32, so the file starts with these bytes.
pub const GSA_SIGNATURE: [u8; 4] = [0x8C, 0x8E, 0x42, 0x4D];
const BSG_HEADER_LEN: usize = 0x40;
const GSA_HEADER_LEN: usize = 0xD8;
const BSG_COLOR_MODES: u8 = 3;
const BSG_COMPRESSION_MODES: u8 = 3;

/// Standalone `BSS-Graphics` image. A `BSS-Composition` container is not one
/// image; split it with [`crate::archive::composition_parts`] first.
pub fn decode_bsg(bytes: &[u8]) -> Result<ImageSurface> {
    if bytes.starts_with(BSS_COMPOSITION_SIGNATURE) {
        anyhow::bail!("BSS-Composition needs composition_parts layer split");
    }
    ensure!(
        bytes.len() >= BSG_HEADER_LEN,
        "BSG header is shorter than {BSG_HEADER_LEN} bytes"
    );
    ensure!(
        bytes.starts_with(BSS_GRAPHICS_SIGNATURE),
        "BSG signature mismatch"
    );
    let width = u32::from(u16::from_le_bytes(field(bytes, 0x16)?));
    let height = u32::from(u16::from_le_bytes(field(bytes, 0x18)?));
    rgba_len(width, height)?;
    let color = bytes[0x30];
    ensure!(
        color < BSG_COLOR_MODES,
        "unsupported BSG color mode {color}"
    );
    let compression = bytes[0x31];
    ensure!(
        compression < BSG_COMPRESSION_MODES,
        "unsupported BSG compression mode {compression}"
    );
    let stride = if color == 2 { 1usize } else { 4 };
    let plane_count = match color {
        0 => 4,
        1 => 3,
        _ => 1,
    };
    let pixels = (width as usize)
        .checked_mul(height as usize)
        .context("BSG pixel count overflow")?;
    let unpacked = i32::from_le_bytes(field(bytes, 0x12)?);
    ensure!(unpacked >= 0, "BSG unpacked size is negative");
    // The declared size bounds the plane buffer, it does not have to equal it:
    // the decoder allocates the exact pixel extent and every write is checked.
    ensure!(
        unpacked as usize >= pixels * stride,
        "BSG unpacked size {unpacked} cannot hold {width}x{height} color mode {color}"
    );
    let data_offset = i32::from_le_bytes(field(bytes, 0x32)?);
    let data_size = i32::from_le_bytes(field(bytes, 0x36)?);
    ensure!(
        data_offset >= 0 && data_size >= 0,
        "BSG data range is negative"
    );
    let data_start = data_offset as usize;
    let data_end = data_start
        .checked_add(data_size as usize)
        .context("BSG data range overflow")?;
    ensure!(
        data_end <= bytes.len(),
        "BSG data range {data_start}..{data_end} leaves the {}-byte source",
        bytes.len()
    );
    let data = &bytes[data_start..data_end];
    let palette_offset = i32::from_le_bytes(field(bytes, 0x3A)?);
    let palette = if color == 2 && palette_offset != 0 {
        ensure!(palette_offset > 0, "BSG palette offset is negative");
        let start = palette_offset as usize;
        let end = start
            .checked_add(256 * 4)
            .context("BSG palette range overflow")?;
        ensure!(
            end <= bytes.len(),
            "BSG palette range {start}..{end} leaves the {}-byte source",
            bytes.len()
        );
        Some(&bytes[start..end])
    } else {
        None
    };
    let mut planes = vec![0u8; pixels * stride];
    match compression {
        0 => unpack_bsg_raw(data, &mut planes, color, pixels)?,
        1 => {
            let mut stream = BsgStream { bytes: data, at: 0 };
            for plane in 0..plane_count {
                unpack_bsg_rle(&mut stream, &mut planes, plane, stride)?;
            }
            ensure!(
                stream.at == data.len(),
                "BSG RLE data carries {} trailing bytes",
                data.len() - stream.at
            );
        }
        _ => {
            let mut stream = BsgStream { bytes: data, at: 0 };
            for plane in 0..plane_count {
                unpack_bsg_lz(&mut stream, &mut planes, plane, stride)?;
            }
            ensure!(
                stream.at == data.len(),
                "BSG LZ data carries {} trailing bytes",
                data.len() - stream.at
            );
        }
    }
    let mut rgba = vec![0u8; pixels * 4];
    for row in 0..height as usize {
        let source = (height as usize - 1 - row) * width as usize * stride;
        let target = row * width as usize * 4;
        for column in 0..width as usize {
            let from = source + column * stride;
            let to = target + column * 4;
            match color {
                0 => {
                    rgba[to] = planes[from + 2];
                    rgba[to + 1] = planes[from + 1];
                    rgba[to + 2] = planes[from];
                    rgba[to + 3] = planes[from + 3];
                }
                1 => {
                    rgba[to] = planes[from + 2];
                    rgba[to + 1] = planes[from + 1];
                    rgba[to + 2] = planes[from];
                    rgba[to + 3] = 0xFF;
                }
                _ => {
                    let index = planes[from];
                    if let Some(palette) = palette {
                        let entry = usize::from(index) * 4;
                        rgba[to] = palette[entry + 2];
                        rgba[to + 1] = palette[entry + 1];
                        rgba[to + 2] = palette[entry];
                    } else {
                        // Observed hit masks store no palette; the byte is a
                        // coverage index, so it maps to its own grey level.
                        rgba[to] = index;
                        rgba[to + 1] = index;
                        rgba[to + 2] = index;
                    }
                    rgba[to + 3] = 0xFF;
                }
            }
        }
    }
    Ok(ImageSurface {
        width,
        height,
        rgba,
    })
}

fn field<const N: usize>(bytes: &[u8], at: usize) -> Result<[u8; N]> {
    bytes
        .get(at..at + N)
        .with_context(|| format!("BSG field at {at} is truncated"))?
        .try_into()
        .map_err(|_| anyhow::anyhow!("BSG field at {at} is truncated"))
}

fn unpack_bsg_raw(data: &[u8], planes: &mut [u8], color: u8, pixels: usize) -> Result<()> {
    if color == 1 {
        ensure!(
            data.len() == pixels * 3,
            "BSG raw BGR32 data is {} bytes, expected {}",
            data.len(),
            pixels * 3
        );
        for (pixel, source) in data.chunks_exact(3).enumerate() {
            let target = pixel * 4;
            planes[target..target + 3].copy_from_slice(source);
        }
    } else {
        ensure!(
            data.len() == planes.len(),
            "BSG raw data is {} bytes, expected {}",
            data.len(),
            planes.len()
        );
        planes.copy_from_slice(data);
    }
    Ok(())
}

struct BsgStream<'a> {
    bytes: &'a [u8],
    at: usize,
}

impl BsgStream<'_> {
    fn u8(&mut self) -> Result<u8> {
        let byte = *self
            .bytes
            .get(self.at)
            .with_context(|| format!("BSG stream is truncated at {}", self.at))?;
        self.at += 1;
        Ok(byte)
    }

    fn i32(&mut self) -> Result<i32> {
        Ok(i32::from_le_bytes(self.field()?))
    }

    fn field<const N: usize>(&mut self) -> Result<[u8; N]> {
        let end = self
            .at
            .checked_add(N)
            .context("BSG stream offset overflow")?;
        let bytes = self
            .bytes
            .get(self.at..end)
            .with_context(|| format!("BSG stream is truncated at {}", self.at))?;
        self.at = end;
        Ok(bytes.try_into()?)
    }
}

fn unpack_bsg_rle(stream: &mut BsgStream, planes: &mut [u8], plane: usize, stride: usize) -> Result<()> {
    let remaining = stream.i32()?;
    ensure!(remaining >= 0, "BSG RLE plane declares {remaining} bytes");
    let mut remaining = remaining as usize;
    let mut target = plane;
    while remaining > 0 {
        let count = stream.u8()? as i8;
        remaining -= 1;
        if count >= 0 {
            for _ in 0..=count {
                ensure!(
                    remaining > 0,
                    "BSG RLE literal run exceeds the {remaining} declared bytes"
                );
                let value = stream.u8()?;
                remaining -= 1;
                *planes
                    .get_mut(target)
                    .context("BSG RLE output overruns the image")? = value;
                target += stride;
            }
        } else {
            ensure!(
                remaining > 0,
                "BSG RLE repeat run misses its value byte"
            );
            let value = stream.u8()?;
            remaining -= 1;
            for _ in 0..1 - i16::from(count) {
                *planes
                    .get_mut(target)
                    .context("BSG RLE output overruns the image")? = value;
                target += stride;
            }
        }
    }
    Ok(())
}

fn unpack_bsg_lz(stream: &mut BsgStream, planes: &mut [u8], plane: usize, stride: usize) -> Result<()> {
    let control = stream.u8()?;
    let declared = stream.i32()?;
    ensure!(
        declared >= 5,
        "BSG LZ plane declares {declared} bytes, shorter than its five-byte header"
    );
    let mut remaining = (declared - 5) as usize;
    let mut target = plane;
    while remaining > 0 {
        let byte = stream.u8()?;
        remaining -= 1;
        if byte == control {
            ensure!(remaining > 0, "BSG LZ escape is truncated");
            let mut distance = stream.u8()?;
            remaining -= 1;
            if distance != control {
                ensure!(remaining > 0, "BSG LZ match is truncated");
                let count = stream.u8()?;
                remaining -= 1;
                if distance > control {
                    distance -= 1;
                }
                let distance = usize::from(distance) * stride;
                ensure!(distance > 0, "BSG LZ match has zero distance");
                ensure!(
                    target >= distance,
                    "BSG LZ match at {target} reaches before the plane start"
                );
                for _ in 0..count {
                    let source = *planes
                        .get(target - distance)
                        .context("BSG LZ match reads outside the image")?;
                    *planes
                        .get_mut(target)
                        .context("BSG LZ output overruns the image")? = source;
                    target += stride;
                }
                continue;
            }
        }
        *planes
            .get_mut(target)
            .context("BSG LZ literal overruns the image")? = byte;
        target += stride;
    }
    let mut at = plane + stride;
    while at < planes.len() {
        planes[at] = planes[at].wrapping_add(planes[at - stride]);
        at += stride;
    }
    Ok(())
}

/// GSA image (`g01`-`g12`, `gs1`-`gs9`, `.gsa`). Types 3 and 0x83 decode to
/// BGR24; every other type decodes to BGRA32 with the alpha plane first. The
/// high bit selects 5-6-5 to 8-8-8 expansion.
pub fn decode_gsa(bytes: &[u8]) -> Result<ImageSurface> {
    ensure!(
        bytes.len() >= GSA_HEADER_LEN,
        "GSA header is shorter than {GSA_HEADER_LEN} bytes"
    );
    ensure!(bytes[..4] == GSA_SIGNATURE, "GSA signature mismatch");
    let kind = i32::from_le_bytes(field(bytes, 0xC0).context("GSA type field")?);
    let width = u32::from_le_bytes(field::<4>(bytes, 0xC4).context("GSA width field")?);
    let height = u32::from_le_bytes(field::<4>(bytes, 0xC8).context("GSA height field")?);
    rgba_len(width, height)?;
    ensure!(
        width.is_multiple_of(2),
        "GSA width {width} is not a multiple of the 2x2 block"
    );
    let bgr24 = kind == 3 || kind == 0x83;
    let pixel = if bgr24 { 3usize } else { 4 };
    let stride = if bgr24 {
        (width as usize * 3 + 3) & !3
    } else {
        width as usize * 4
    };
    let rows = (height as usize + 1) & !1;
    let mut planes = vec![
        0u8;
        stride
            .checked_mul(rows)
            .context("GSA pixel byte count overflow")?
    ];
    let mut bits = LsbBits {
        bytes: &bytes[GSA_HEADER_LEN..],
        at: 0,
    };
    if bgr24 {
        for plane in 0..3 {
            unpack_gsa_plane(&mut bits, &mut planes, plane, width as usize, height as usize, stride, pixel)?;
        }
    } else {
        for plane in [3usize, 0, 1, 2] {
            unpack_gsa_plane(&mut bits, &mut planes, plane, width as usize, height as usize, stride, pixel)?;
        }
    }
    if kind & 0x80 != 0 {
        for row in 0..height as usize {
            let mut at = row * stride;
            for _ in 0..width as usize {
                planes[at] <<= 3;
                planes[at + 1] <<= 2;
                planes[at + 2] <<= 2;
                at += pixel;
            }
        }
    }
    let mut rgba = vec![0u8; width as usize * height as usize * 4];
    for row in 0..height as usize {
        let source = (height as usize - 1 - row) * stride;
        let target = row * width as usize * 4;
        for column in 0..width as usize {
            let from = source + column * pixel;
            let to = target + column * 4;
            rgba[to] = planes[from + 2];
            rgba[to + 1] = planes[from + 1];
            rgba[to + 2] = planes[from];
            rgba[to + 3] = if bgr24 { 0xFF } else { planes[from + 3] };
        }
    }
    Ok(ImageSurface {
        width,
        height,
        rgba,
    })
}

struct LsbBits<'a> {
    bytes: &'a [u8],
    at: usize,
}

impl LsbBits<'_> {
    fn get(&mut self, count: u32) -> Result<u32> {
        let mut value = 0u32;
        for bit in 0..count {
            let index = self.at / 8;
            let byte = *self
                .bytes
                .get(index)
                .with_context(|| format!("GSA bit stream is truncated at bit {}", self.at))?;
            value |= u32::from((byte >> (self.at % 8)) & 1) << bit;
            self.at += 1;
        }
        Ok(value)
    }
}

fn unpack_gsa_plane(
    bits: &mut LsbBits,
    planes: &mut [u8],
    plane: usize,
    width: usize,
    height: usize,
    stride: usize,
    pixel: usize,
) -> Result<()> {
    let mut row = plane;
    let mut y = 0;
    while y < height {
        let mut at = row;
        let mut x = 0;
        while x < width {
            match bits.get(3)? {
                0 => gsa_copy_block(planes, at, stride, pixel)?,
                1 => gsa_delta_block(bits, planes, at, stride, pixel, 1, 0x00, false)?,
                2 => gsa_delta_block(bits, planes, at, stride, pixel, 2, 0xFF, false)?,
                3 => gsa_delta_block(bits, planes, at, stride, pixel, 3, 0xFD, false)?,
                4 => gsa_delta_block(bits, planes, at, stride, pixel, 4, 0xF9, true)?,
                5 => gsa_direct_block(bits, planes, at, stride, pixel, 6)?,
                6 => gsa_direct_block(bits, planes, at, stride, pixel, 7)?,
                _ => gsa_direct_block(bits, planes, at, stride, pixel, 8)?,
            }
            at += pixel * 2;
            x += 2;
        }
        row += 2 * stride;
        y += 2;
    }
    Ok(())
}

fn gsa_read(planes: &[u8], at: isize) -> Result<u8> {
    ensure!(
        at >= 0 && (at as usize) < planes.len(),
        "GSA block predictor reads outside the pixel buffer"
    );
    Ok(planes[at as usize])
}

fn gsa_write(planes: &mut [u8], at: usize, value: u8) -> Result<()> {
    *planes
        .get_mut(at)
        .context("GSA block write leaves the pixel buffer")? = value;
    Ok(())
}

fn gsa_copy_block(planes: &mut [u8], at: usize, stride: usize, pixel: usize) -> Result<()> {
    let at = at as isize;
    let pixel = pixel as isize;
    let stride = stride as isize;
    let quad = [
        gsa_read(planes, at - 2 * pixel)?,
        gsa_read(planes, at - pixel)?,
        gsa_read(planes, at + stride - 2 * pixel)?,
        gsa_read(planes, at + stride - pixel)?,
    ];
    let base = at as usize;
    gsa_write(planes, base, quad[0])?;
    gsa_write(planes, base + pixel as usize, quad[1])?;
    gsa_write(planes, base + stride as usize, quad[2])?;
    gsa_write(planes, base + stride as usize + pixel as usize, quad[3])?;
    Ok(())
}

fn gsa_delta_block(
    bits: &mut LsbBits,
    planes: &mut [u8],
    at: usize,
    stride: usize,
    pixel: usize,
    count: u32,
    bias: u8,
    two_rows: bool,
) -> Result<()> {
    let base = at as isize;
    let bpp = pixel as isize;
    let stride = stride as isize;
    let sources = if two_rows {
        [
            base - 2 * stride,
            base - 2 * stride + bpp,
            base - stride,
            base - stride + bpp,
        ]
    } else {
        [
            base - 2 * bpp,
            base - bpp,
            base + stride - 2 * bpp,
            base + stride - bpp,
        ]
    };
    let targets = [0isize, bpp, stride, stride + bpp];
    for index in 0..4 {
        let predictor = gsa_read(planes, sources[index])?;
        let delta = bits.get(count)? as u8;
        let value = bias.wrapping_add(delta).wrapping_add(predictor);
        gsa_write(planes, (base + targets[index]) as usize, value)?;
    }
    Ok(())
}

fn gsa_direct_block(
    bits: &mut LsbBits,
    planes: &mut [u8],
    at: usize,
    stride: usize,
    pixel: usize,
    count: u32,
) -> Result<()> {
    for offset in [0, pixel, stride, stride + pixel] {
        let value = bits.get(count)? as u8;
        gsa_write(planes, at + offset, value)?;
    }
    Ok(())
}

/// `bsg` decoder adapter for the shared registry.
pub struct BsgDecoder;

impl ImageDecoder for BsgDecoder {
    fn decode(&self, bytes: &[u8]) -> Result<ImageSurface> {
        decode_bsg(bytes)
    }
}

/// `gsa`, `g01`-`g12` and `gs1`-`gs9` decoder adapter for the shared registry.
pub struct GsaDecoder;

impl ImageDecoder for GsaDecoder {
    fn decode(&self, bytes: &[u8]) -> Result<ImageSurface> {
        decode_gsa(bytes)
    }
}

/// Register every Bishop image extension. The shared registry owns duplicate
/// detection, so a second call returns its `duplicate image decoder` error.
pub fn register_decoders(registry: &mut DecoderRegistry) -> Result<()> {
    registry.register("bsg", Arc::new(BsgDecoder))?;
    let gsa: Arc<dyn ImageDecoder> = Arc::new(GsaDecoder);
    registry.register("gsa", gsa.clone())?;
    for number in 1..=12 {
        registry.register(&format!("g{number:02}"), gsa.clone())?;
    }
    for number in 1..=9 {
        registry.register(&format!("gs{number}"), gsa.clone())?;
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Game-scene background objects (`0x1e` `bg*` names, `Graphics.bsa`)
// ---------------------------------------------------------------------------

/// `bsxx.cfg` `bg signature`: the object names of the Game-scene backgrounds.
/// The 3.3 sample uses 9-byte `bg<5 digits><a|b><letter>` (`bg01001ab`,
/// `bg04001ab`, `bg01001bb`, …; `bg signature = bg0[0-3][0-9]{3}a[a-z]`),
/// while older 3.1 installs use 7-byte `bg<4 digits><letter>` (`bg0100b`,
/// `bg0302b`, …; `bg signature = bg0[0-9][0-9]{2}[a-z]`). Both map to
/// `Graphics.bsa` `bg/<name>.bsg`.
pub fn is_background_object(name: &str) -> bool {
    let bytes = name.as_bytes();
    let five_digit = bytes.len() == 9
        && &bytes[..2] == b"bg"
        && bytes[2..7].iter().all(u8::is_ascii_digit)
        && matches!(bytes[7], b'a' | b'b')
        && bytes[8].is_ascii_lowercase();
    let four_digit = bytes.len() == 7
        && &bytes[..2] == b"bg"
        && bytes[2..6].iter().all(u8::is_ascii_digit)
        && bytes[6].is_ascii_lowercase();
    five_digit || four_digit
}

/// The `Graphics.bsa` entry path of one background object: `bg/<name>.bsg`.
pub fn background_asset(name: &str) -> String {
    format!("bg/{name}.bsg")
}

/// `bsxx.cfg` `sfx bg = (bg[0-9]{5})a([a-z]),$1b$2`: the substitute entry the
/// config declares for a background whose exact name is absent. The rule
/// rewrites the `a` after the five digits to `b` (`bg01004ac` →
/// `bg01004bc`), which is why the retail index carries `bgXXXXXa?` and
/// `bgXXXXXb?` pairs.
pub fn background_fallback_asset(name: &str) -> Option<String> {
    let bytes = name.as_bytes();
    if bytes.len() == 9
        && &bytes[..2] == b"bg"
        && bytes[2..7].iter().all(u8::is_ascii_digit)
        && bytes[7] == b'a'
        && bytes[8].is_ascii_lowercase()
    {
        let mut fallback = name.to_owned();
        fallback.replace_range(7..8, "b");
        return Some(format!("bg/{fallback}.bsg"));
    }
    None
}

/// Decodes one Game-scene background payload: a flat `BSS-Graphics` frame or
/// the layers of a `BSS-Composition` container, in layer order.
pub fn decode_background(bytes: &[u8]) -> Result<Vec<ImageSurface>> {
    let ranges = if bytes.starts_with(BSS_COMPOSITION_SIGNATURE) {
        crate::archive::composition_parts(bytes).context("background composition layers")?
    } else {
        vec![0..bytes.len()]
    };
    let mut surfaces = Vec::with_capacity(ranges.len());
    for (layer, range) in ranges.iter().enumerate() {
        let surface = decode_bsg(&bytes[range.clone()])
            .with_context(|| format!("background layer {layer}"))?;
        surface.validate()?;
        surfaces.push(surface);
    }
    Ok(surfaces)
}

// ---------------------------------------------------------------------------
// `eyecatch_*.txt` sparse keyframe timelines
// ---------------------------------------------------------------------------

/// Largest `eyecatch_*.txt` document this decoder accepts. The largest sample
/// document is `eyecatch_0daynew.txt` at 203 bytes.
pub const EYECATCH_MAX_BYTES: usize = 64 << 10;

/// Largest keyframe count of one timeline; the largest sample document has 5.
pub const EYECATCH_MAX_FRAMES: usize = 4096;

/// One keyframe exactly as the document writes it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EyecatchKeyframe {
    /// `no`: the frame this keyframe sits on.
    pub no: u32,
    /// `opacity`, when this keyframe carries it.
    pub opacity: Option<i64>,
    /// `pos`, when this keyframe carries it.
    pub pos: Option<(i64, i64)>,
}

/// One decoded `eyecatch_*.txt` sparse keyframe timeline.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EyecatchTimeline {
    /// `fps` in thousandths, so the sample's fractional `29.97` stays exact
    /// (29_970) and `30` is 30_000.
    pub fps_milli: u32,
    /// `begin`: the document's first frame number.
    pub begin: u32,
    /// `end`: the document's last frame number.
    pub end: u32,
    /// `continue`, recorded as written. Every sample document carries `true`;
    /// what the engine does with it is not decoded, so nothing here loops.
    pub continuing: bool,
    /// Keyframes in document order; `no` is strictly increasing.
    pub frames: Vec<EyecatchKeyframe>,
}

/// A forward cursor over one timeline document's tag text.
struct Tags<'a> {
    text: &'a str,
    at: usize,
}

impl<'a> Tags<'a> {
    fn new(text: &'a str) -> Self {
        Self { text, at: 0 }
    }

    fn rest(&self) -> &'a str {
        &self.text[self.at..]
    }

    fn skip_space(&mut self) {
        while let Some(ch) = self.rest().chars().next() {
            if !ch.is_whitespace() {
                break;
            }
            self.at += ch.len_utf8();
        }
    }

    fn advance(&mut self, token: &str) {
        self.at += token.len();
    }

    fn expect(&mut self, token: &str) -> Result<()> {
        ensure!(
            self.rest().starts_with(token),
            "Bishop eyecatch timeline: expected `{token}` at byte {}, found `{}`",
            self.at,
            self.rest().chars().take(16).collect::<String>()
        );
        self.advance(token);
        Ok(())
    }

    fn ident(&mut self) -> Result<String> {
        let len = self
            .rest()
            .find(|ch: char| !(ch.is_ascii_alphanumeric() || ch == '_'))
            .unwrap_or(self.rest().len());
        ensure!(
            len > 0,
            "Bishop eyecatch timeline: expected an attribute name at byte {}",
            self.at
        );
        let name = self.rest()[..len].to_string();
        self.at += len;
        Ok(name)
    }

    /// Reads `name="value"` pairs up to the tag's `>` or `/>`.
    fn attributes(&mut self) -> Result<Vec<(String, String)>> {
        let mut pairs = Vec::new();
        loop {
            self.skip_space();
            if self.rest().starts_with("/>") {
                self.advance("/>");
                return Ok(pairs);
            }
            if self.rest().starts_with('>') {
                self.advance(">");
                return Ok(pairs);
            }
            let name = self.ident()?;
            self.skip_space();
            self.expect("=")?;
            self.skip_space();
            self.expect("\"")?;
            let Some(end) = self.rest().find('"') else {
                anyhow::bail!(
                    "Bishop eyecatch timeline: attribute `{name}` has no closing quote at byte {}",
                    self.at
                );
            };
            let value = self.rest()[..end].to_string();
            self.at += end + 1;
            pairs.push((name, value));
        }
    }
}

/// One required attribute's value.
fn attribute<'a>(pairs: &'a [(String, String)], name: &str, tag: &str) -> Result<&'a str> {
    pairs
        .iter()
        .find(|(key, _)| key == name)
        .map(|(_, value)| value.as_str())
        .with_context(|| format!("Bishop eyecatch timeline <{tag}> has no `{name}` attribute"))
}

/// Refuses an attribute the keyframe form does not carry.
fn only_known(pairs: &[(String, String)], known: &[&str], tag: &str) -> Result<()> {
    for (name, _) in pairs {
        ensure!(
            known.contains(&name.as_str()),
            "Bishop eyecatch timeline <{tag}> attribute `{name}` is not part of the keyframe form"
        );
    }
    Ok(())
}

fn parse_u32(value: &str, name: &str, tag: &str) -> Result<u32> {
    value.parse::<u32>().with_context(|| {
        format!("Bishop eyecatch timeline <{tag}> `{name}` is not a u32: `{value}`")
    })
}

fn parse_i64(value: &str, name: &str, tag: &str) -> Result<i64> {
    value.parse::<i64>().with_context(|| {
        format!("Bishop eyecatch timeline <{tag}> `{name}` is not an integer: `{value}`")
    })
}

fn parse_bool(value: &str) -> Result<bool> {
    match value {
        "true" => Ok(true),
        "false" => Ok(false),
        other => anyhow::bail!(
            "Bishop eyecatch timeline <layer> `continue` is `{other}`, not `true` or `false`"
        ),
    }
}

/// `fps` in thousandths. A fraction longer than three digits would not survive
/// the conversion, so it is refused instead of rounded.
fn parse_fps_milli(value: &str) -> Result<u32> {
    let (whole, fraction) = match value.split_once('.') {
        Some((whole, fraction)) => (whole, fraction),
        None => (value, ""),
    };
    ensure!(
        !whole.is_empty() && whole.bytes().all(|byte| byte.is_ascii_digit()),
        "Bishop eyecatch timeline <layer> `fps` whole part is not a decimal integer: `{value}`"
    );
    ensure!(
        fraction.len() <= 3 && fraction.bytes().all(|byte| byte.is_ascii_digit()),
        "Bishop eyecatch timeline <layer> `fps` fraction is not 0-3 decimal digits: `{value}`"
    );
    let whole: u32 = whole
        .parse()
        .with_context(|| format!("Bishop eyecatch timeline <layer> `fps` whole part: `{value}`"))?;
    let mut digits = fraction.to_string();
    while digits.len() < 3 {
        digits.push('0');
    }
    let milli = whole
        .checked_mul(1000)
        .and_then(|scaled| scaled.checked_add(digits.parse::<u32>().ok()?))
        .with_context(|| format!("Bishop eyecatch timeline <layer> `fps` overflows: `{value}`"))?;
    ensure!(
        milli > 0,
        "Bishop eyecatch timeline <layer> `fps` must be positive, found `{value}`"
    );
    Ok(milli)
}

fn parse_pos(value: &str, no: u32) -> Result<(i64, i64)> {
    let mut parts = value.split_whitespace();
    let x = parts.next().with_context(|| {
        format!("Bishop eyecatch timeline frame {no} `pos` has no x coordinate: `{value}`")
    })?;
    let y = parts.next().with_context(|| {
        format!("Bishop eyecatch timeline frame {no} `pos` has no y coordinate: `{value}`")
    })?;
    ensure!(
        parts.next().is_none(),
        "Bishop eyecatch timeline frame {no} `pos` is not an `x y` pair: `{value}`"
    );
    Ok((
        parse_i64(x, "pos x", "frame").with_context(|| format!("frame {no}"))?,
        parse_i64(y, "pos y", "frame").with_context(|| format!("frame {no}"))?,
    ))
}

/// One channel's value at frame `no`.
///
/// A channel is keyed only by the keyframes that carry it: `eyecatch_black.txt`
/// writes `pos` on frame 0 alone, and `eyecatch_bg1_sc.txt` writes it on frames
/// 0 and 80 while frame 20 carries `opacity` only. Before the first and after
/// the last key of a channel the value is that key's; between two keys the
/// shared [`sample_integer_line`] draws the segment. The in-segment curve is
/// the declared mapping named in the module docs.
fn sample_channel(no: u32, keys: impl Iterator<Item = (u32, i64)>) -> Option<i64> {
    let mut lower: Option<(u32, i64)> = None;
    for key in keys {
        match lower {
            None if key.0 > no => return Some(key.1),
            Some((start_at, start)) if key.0 > no => {
                return Some(sample_integer_line(
                    i64::from(no),
                    i64::from(start_at),
                    start,
                    i64::from(key.0),
                    key.1,
                ));
            }
            _ => lower = Some(key),
        }
    }
    lower.map(|(_, value)| value)
}

impl EyecatchTimeline {
    /// Parses one `eyecatch_*.txt` document.
    ///
    /// The root must carry `fps`, `begin`, `end` and `continue` (15/15 sample
    /// documents do) and every frame must carry `no`; any other attribute is
    /// refused by name, so a shape the sample never shows cannot pass as one
    /// the engine would read.
    pub fn parse(bytes: &[u8]) -> Result<Self> {
        ensure!(
            bytes.len() <= EYECATCH_MAX_BYTES,
            "Bishop eyecatch timeline is {} bytes, over the {EYECATCH_MAX_BYTES}-byte limit",
            bytes.len()
        );
        let text = std::str::from_utf8(bytes).context("Bishop eyecatch timeline is not UTF-8")?;
        let mut tags = Tags::new(text);
        tags.expect("<layer")?;
        let header = tags.attributes()?;
        only_known(&header, &["fps", "begin", "end", "continue"], "layer")?;
        let fps_milli = parse_fps_milli(attribute(&header, "fps", "layer")?)?;
        let begin = parse_u32(attribute(&header, "begin", "layer")?, "begin", "layer")?;
        let end = parse_u32(attribute(&header, "end", "layer")?, "end", "layer")?;
        ensure!(
            begin <= end,
            "Bishop eyecatch timeline range {begin}..={end} is empty"
        );
        let continuing = parse_bool(attribute(&header, "continue", "layer")?)?;

        let mut frames: Vec<EyecatchKeyframe> = Vec::new();
        loop {
            tags.skip_space();
            if tags.rest().starts_with("</layer>") {
                tags.advance("</layer>");
                break;
            }
            ensure!(
                frames.len() < EYECATCH_MAX_FRAMES,
                "Bishop eyecatch timeline has more than {EYECATCH_MAX_FRAMES} frames"
            );
            tags.expect("<frame")?;
            let pairs = tags.attributes()?;
            only_known(&pairs, &["no", "opacity", "pos"], "frame")?;
            let no = parse_u32(attribute(&pairs, "no", "frame")?, "no", "frame")?;
            if let Some(previous) = frames.last() {
                ensure!(
                    previous.no < no,
                    "Bishop eyecatch timeline frame `no` {no} does not follow the previous keyframe's {}",
                    previous.no
                );
            }
            let opacity = match pairs.iter().find(|(key, _)| key == "opacity") {
                Some((_, value)) => Some(parse_i64(value, "opacity", "frame")?),
                None => None,
            };
            let pos = match pairs.iter().find(|(key, _)| key == "pos") {
                Some((_, value)) => Some(parse_pos(value, no)?),
                None => None,
            };
            frames.push(EyecatchKeyframe { no, opacity, pos });
        }
        tags.skip_space();
        ensure!(
            tags.rest().is_empty(),
            "Bishop eyecatch timeline: trailing bytes at offset {}",
            tags.at
        );
        Ok(Self {
            fps_milli,
            begin,
            end,
            continuing,
            frames,
        })
    }

    /// The declared per-frame interval in milliseconds: `1000 / fps`, rounded
    /// to the nearest millisecond. Declared, not observed — the sample is
    /// static, so no tick the engine actually uses is visible.
    pub fn interval_ms(&self) -> u64 {
        let fps = u64::from(self.fps_milli.max(1));
        (1_000_000 + fps / 2) / fps
    }

    /// The `opacity` channel at frame `no`, or `None` when no keyframe carries
    /// an opacity.
    pub fn opacity_at(&self, no: u32) -> Option<i64> {
        sample_channel(
            no,
            self.frames
                .iter()
                .filter_map(|frame| frame.opacity.map(|value| (frame.no, value))),
        )
    }

    /// The `pos` channel at frame `no`, or `None` when no keyframe carries a
    /// position. `x` and `y` share one key set: a keyframe writes both or
    /// neither.
    pub fn pos_at(&self, no: u32) -> Option<(i64, i64)> {
        let x = sample_channel(
            no,
            self.frames
                .iter()
                .filter_map(|frame| frame.pos.map(|(x, _)| (frame.no, x))),
        )?;
        let y = sample_channel(
            no,
            self.frames
                .iter()
                .filter_map(|frame| frame.pos.map(|(_, y)| (frame.no, y))),
        )?;
        Some((x, y))
    }
}

#[cfg(test)]
mod eyecatch_tests {
    use super::*;

    /// `define.bsa`'s `eyecatch_black.txt` (177 bytes), verbatim.
    const BLACK: &str = concat!(
        "<layer fps=\"29.97\" begin=\"0\" end=\"150\" continue=\"true\">\n",
        "\t<frame no=\"0\" opacity=\"0\" pos=\"512 384\"/>\n",
        "\t<frame no=\"135\" opacity=\"0\"/>\n",
        "\t<frame no=\"150\" opacity=\"100\"/>\n",
        "</layer>\n"
    );

    /// `define.bsa`'s `eyecatch_bg1_sc.txt` (191 bytes), verbatim: frame 20
    /// carries `opacity` only, so it is not a position key.
    const BG1: &str = concat!(
        "<layer fps=\"29.97\" begin=\"0\" end=\"150\" continue=\"true\">\n",
        "\t<frame no=\"0\" opacity=\"0\" pos=\"512 384\"/>\n",
        "\t<frame no=\"20\" opacity=\"100\"/>\n",
        "\t<frame no=\"80\" opacity=\"100\" pos=\"512 195\"/>\n",
        "</layer>\n"
    );

    /// `define.bsa`'s `eyecatch_bar_sc.txt` (158 bytes), verbatim.
    const BAR: &str = concat!(
        "<layer fps=\"30\" begin=\"1\" end=\"120\" continue=\"true\">\n",
        "\t<frame no=\"1\" opacity=\"0\" pos=\"1536 384\"/>\n",
        "\t<frame no=\"40\" opacity=\"100\" pos=\"512 384\"/>\n",
        "</layer>\n"
    );

    fn parse(text: &str) -> EyecatchTimeline {
        EyecatchTimeline::parse(text.as_bytes()).expect("the sample document parses")
    }

    #[test]
    fn black_document_keeps_its_written_keyframes() {
        let timeline = parse(BLACK);
        assert_eq!(timeline.fps_milli, 29_970, "29.97 stays exact");
        assert_eq!(timeline.begin, 0);
        assert_eq!(timeline.end, 150);
        assert!(timeline.continuing);
        assert_eq!(
            timeline.frames,
            vec![
                EyecatchKeyframe {
                    no: 0,
                    opacity: Some(0),
                    pos: Some((512, 384)),
                },
                EyecatchKeyframe {
                    no: 135,
                    opacity: Some(0),
                    pos: None,
                },
                EyecatchKeyframe {
                    no: 150,
                    opacity: Some(100),
                    pos: None,
                },
            ]
        );
    }

    #[test]
    fn black_opacity_holds_at_zero_then_reaches_100_on_frame_150() {
        let timeline = parse(BLACK);
        assert_eq!(timeline.opacity_at(0), Some(0));
        assert_eq!(timeline.opacity_at(100), Some(0));
        assert_eq!(timeline.opacity_at(135), Some(0));
        assert_eq!(timeline.opacity_at(140), Some(33));
        assert_eq!(timeline.opacity_at(142), Some(46));
        assert_eq!(timeline.opacity_at(143), Some(53));
        assert_eq!(timeline.opacity_at(149), Some(93));
        assert_eq!(timeline.opacity_at(150), Some(100));
        assert_eq!(timeline.opacity_at(200), Some(100), "clamped after the last key");
        // One position key only: the channel holds it over the whole document.
        for no in [0, 135, 150, 200] {
            assert_eq!(timeline.pos_at(no), Some((512, 384)), "frame {no}");
        }
    }

    #[test]
    fn a_channel_is_keyed_only_by_the_keyframes_that_carry_it() {
        let timeline = parse(BG1);
        // Frame 20 carries opacity only; the position segment is 0 -> 80.
        assert_eq!(timeline.opacity_at(10), Some(50));
        assert_eq!(timeline.opacity_at(20), Some(100));
        assert_eq!(timeline.opacity_at(50), Some(100));
        assert_eq!(timeline.pos_at(0), Some((512, 384)));
        assert_eq!(timeline.pos_at(10), Some((512, 361)));
        assert_eq!(timeline.pos_at(20), Some((512, 337)));
        assert_eq!(timeline.pos_at(50), Some((512, 266)));
        assert_eq!(timeline.pos_at(80), Some((512, 195)));
        assert_eq!(timeline.pos_at(120), Some((512, 195)));
    }

    #[test]
    fn bar_position_track_runs_between_its_two_keys() {
        let timeline = parse(BAR);
        assert_eq!(timeline.fps_milli, 30_000);
        for (no, x) in [
            (1u32, 1536i64),
            (2, 1510),
            (20, 1038),
            (21, 1011),
            (39, 539),
            (40, 512),
            (60, 512),
        ] {
            assert_eq!(timeline.pos_at(no), Some((x, 384)), "frame {no}");
        }
    }

    #[test]
    fn absent_channels_and_before_the_first_key_follow_the_clamp() {
        // Position keys only: the opacity channel is absent everywhere.
        let position_only = parse(
            "<layer fps=\"29.97\" begin=\"10\" end=\"20\" continue=\"true\"><frame no=\"12\" pos=\"1 2\"/><frame no=\"18\" pos=\"3 4\"/></layer>",
        );
        for no in [0, 10, 12, 18, 20] {
            assert_eq!(position_only.opacity_at(no), None, "frame {no}");
        }
        assert_eq!(position_only.pos_at(9), Some((1, 2)), "before `begin`");
        // Before the first key the value is that key's, and so after the last.
        assert_eq!(position_only.pos_at(0), Some((1, 2)));
        assert_eq!(position_only.pos_at(10), Some((1, 2)));
        assert_eq!(position_only.pos_at(12), Some((1, 2)));
        assert_eq!(position_only.pos_at(20), Some((3, 4)));
        assert_eq!(position_only.pos_at(99), Some((3, 4)));

        // One key on one channel holds over the whole document.
        let single = parse(
            "<layer fps=\"30\" begin=\"0\" end=\"4\" continue=\"false\"><frame no=\"2\" opacity=\"40\"/></layer>",
        );
        for no in [0, 2, 4] {
            assert_eq!(single.opacity_at(no), Some(40), "frame {no}");
            assert_eq!(single.pos_at(no), None, "frame {no}");
        }
        assert!(!single.continuing, "`continue` is recorded, not acted on");
        assert_eq!(single.frames.len(), 1);
    }

    #[test]
    fn interval_is_the_declared_rounded_mapping() {
        assert_eq!(parse(BLACK).interval_ms(), 33);
        assert_eq!(parse(BAR).interval_ms(), 33);
        // 1000/13 = 76.92 ms rounds up to 77; 1000 fps is exactly 1 ms.
        let thirteen = parse(
            "<layer fps=\"13\" begin=\"0\" end=\"1\" continue=\"true\"><frame no=\"0\"/></layer>",
        );
        assert_eq!(thirteen.fps_milli, 13_000);
        assert_eq!(thirteen.interval_ms(), 77);
        let thousand = parse(
            "<layer fps=\"1000\" begin=\"0\" end=\"1\" continue=\"true\"><frame no=\"0\"/></layer>",
        );
        assert_eq!(thousand.interval_ms(), 1);
    }

    fn refusal(text: &str) -> String {
        format!(
            "{:#}",
            EyecatchTimeline::parse(text.as_bytes()).expect_err("the shape is refused")
        )
    }

    #[test]
    fn shapes_the_sample_never_shows_are_refused_by_name() {
        assert!(refusal("<layer fps=\"30\" begin=\"0\" end=\"1\" continue=\"true\" count=\"0\"><frame no=\"0\"/></layer>")
            .contains("`count` is not part of the keyframe form"));
        assert!(refusal("<layer fps=\"30\" begin=\"0\" end=\"1\" continue=\"true\"><frame no=\"0\" layer=\"3\"/></layer>")
            .contains("`layer` is not part of the keyframe form"));
        assert!(refusal("<layer fps=\"30\" begin=\"0\" end=\"1\" continue=\"true\"><frame opacity=\"0\"/></layer>")
            .contains("has no `no` attribute"));
        assert!(refusal("<layer fps=\"30\" begin=\"0\" end=\"1\" continue=\"true\"><frame no=\"5\"/><frame no=\"5\"/></layer>")
            .contains("does not follow the previous keyframe's 5"));
        assert!(refusal("<layer fps=\"30\" begin=\"0\" end=\"1\" continue=\"true\"><frame no=\"5\"/><frame no=\"4\"/></layer>")
            .contains("does not follow the previous keyframe's 5"));
        assert!(refusal("<layer fps=\"30\" begin=\"0\" end=\"1\" continue=\"true\"><frame no=\"0\" pos=\"512\"/></layer>")
            .contains("has no y coordinate"));
        assert!(refusal("<layer fps=\"30\" begin=\"0\" end=\"1\" continue=\"true\"><frame no=\"0\" pos=\"1 2 3\"/></layer>")
            .contains("is not an `x y` pair"));
        assert!(refusal("<layer fps=\"30.9700\" begin=\"0\" end=\"1\" continue=\"true\"><frame no=\"0\"/></layer>")
            .contains("fraction is not 0-3 decimal digits"));
        assert!(refusal("<layer fps=\"0\" begin=\"0\" end=\"1\" continue=\"true\"><frame no=\"0\"/></layer>")
            .contains("must be positive"));
        assert!(refusal("<layer fps=\"30\" begin=\"0\" end=\"1\" continue=\"yes\"><frame no=\"0\"/></layer>")
            .contains("not `true` or `false`"));
        assert!(refusal("<layer fps=\"30\" begin=\"2\" end=\"1\" continue=\"true\"><frame no=\"0\"/></layer>")
            .contains("range 2..=1 is empty"));
        assert!(refusal("<layer fps=\"30\" begin=\"0\" end=\"1\" continue=\"true\"><frame no=\"0\"/></layer>trailing")
            .contains("trailing bytes"));
        assert!(
            format!(
                "{:#}",
                EyecatchTimeline::parse(&[0xFF, 0xFE, 0x00]).expect_err("not UTF-8")
            )
            .contains("not UTF-8")
        );
        assert!(
            format!(
                "{:#}",
                EyecatchTimeline::parse(&vec![b' '; EYECATCH_MAX_BYTES + 1])
                    .expect_err("over the size limit")
            )
            .contains("over the 65536-byte limit")
        );
    }
}
