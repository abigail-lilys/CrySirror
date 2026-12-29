// SPDX-License-Identifier: MPL-2.0
//! Single-frame raster export options for adapters with configurable encoders.
use crate::{
    ImageSurface,
    bmp_encode::{self, BmpDepth},
};
use anyhow::{Result, ensure};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Transform {
    None,
    Rotate90,
    Rotate180,
    Rotate270,
    FlipHorizontal,
    FlipVertical,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Compression {
    None,
    Lzw,
    PackBits,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Palette {
    Mono,
    Windows16,
    Dither252,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    IndexedPng(Palette),
    IndexedTiff(Palette, Compression),
    Bmp(BmpDepth),
    Png {
        alpha: bool,
    },
    Jpeg {
        quality: u8,
        progressive: bool,
    },
    Gif {
        gif87: bool,
        interlaced: bool,
    },
    FaxTiff {
        group4: bool,
    },
    Tiff {
        alpha: bool,
        compression: Compression,
    },
}
pub fn encode(surface: ImageSurface, format: Format, transform: Transform) -> Result<Vec<u8>> {
    use image::imageops;
    surface.validate()?;
    let mut s = surface;
    if transform != Transform::None {
        let src = image::RgbaImage::from_raw(s.width, s.height, s.rgba)
            .ok_or_else(|| anyhow::anyhow!("invalid export image"))?;
        let dst = match transform {
            Transform::Rotate90 => imageops::rotate90(&src),
            Transform::Rotate180 => imageops::rotate180(&src),
            Transform::Rotate270 => imageops::rotate270(&src),
            Transform::FlipHorizontal => imageops::flip_horizontal(&src),
            Transform::FlipVertical => imageops::flip_vertical(&src),
            Transform::None => unreachable!(),
        };
        s = ImageSurface {
            width: dst.width(),
            height: dst.height(),
            rgba: dst.into_raw(),
        };
    }
    match format {
        Format::IndexedPng(palette) => indexed_png(&s, palette),
        Format::IndexedTiff(palette, compression) => indexed_tiff(&s, palette, compression),
        Format::FaxTiff { group4 } => write_fax(s, group4),
        Format::Bmp(depth) => bmp_encode::encode_bmp(s.width, s.height, &s.rgba, depth),
        Format::Png { alpha } => crate::encode_png_channels(
            &s,
            if alpha {
                crate::PngChannels::Rgba
            } else {
                crate::PngChannels::Rgb
            },
        ),
        Format::Jpeg {
            quality,
            progressive: false,
        } => crate::encode_jpeg(&s, quality),
        Format::Jpeg {
            quality,
            progressive: true,
        } => {
            let mut out = Vec::new();
            let mut encoder = jpeg_encoder::Encoder::new(&mut out, quality.max(1));
            encoder.set_progressive(true);
            encoder.encode(
                &s.rgba,
                s.width.try_into()?,
                s.height.try_into()?,
                jpeg_encoder::ColorType::Rgba,
            )?;
            Ok(out)
        }
        Format::Gif { gif87, interlaced } => write_gif(s, gif87, interlaced),
        Format::Tiff { alpha, compression } => write_tiff(s, alpha, compression),
    }
}

impl Palette {
    fn rgb(self) -> Vec<u8> {
        match self {
            Self::Mono => vec![0, 0, 0, 255, 255, 255],
            Self::Windows16 => bmp_encode::COLORS
                .into_iter()
                .flat_map(|c| {
                    let [b, g, r, _] = c.to_le_bytes();
                    [r, g, b]
                })
                .collect(),
            Self::Dither252 => bmp_encode::dither252_palette()
                .into_iter()
                .flat_map(|[b, g, r, _]| [r, g, b])
                .collect(),
        }
    }

    fn indexed(self, s: &ImageSurface) -> Result<(usize, Vec<u8>)> {
        let bits = match self {
            Self::Mono => 1,
            Self::Windows16 => 4,
            Self::Dither252 => 8,
        };
        let stride = (bits * s.width as usize).div_ceil(8);
        let mut indices = vec![0; stride * s.height as usize];
        for (y, (src, line)) in s
            .rgba
            .chunks_exact(s.width as usize * 4)
            .zip(indices.chunks_exact_mut(stride))
            .enumerate()
        {
            match self {
                Self::Mono => bmp_encode::pack_row(src, BmpDepth::Mono, line),
                Self::Windows16 => bmp_encode::pack_row(src, BmpDepth::Indexed16, line),
                Self::Dither252 => bmp_encode::dither252_row(src, y as u32, line)?,
            }
        }
        Ok((bits, indices))
    }
}

fn indexed_png(s: &ImageSurface, palette: Palette) -> Result<Vec<u8>> {
    let (bits, pixels) = palette.indexed(s)?;
    let mut out = Vec::new();
    let mut encoder = png::Encoder::new(&mut out, s.width, s.height);
    encoder.set_color(png::ColorType::Indexed);
    encoder.set_depth(match bits {
        1 => png::BitDepth::One,
        4 => png::BitDepth::Four,
        _ => png::BitDepth::Eight,
    });
    encoder.set_palette(palette.rgb());
    let mut writer = encoder.write_header()?;
    writer.write_image_data(&pixels)?;
    writer.finish()?;
    Ok(out)
}

fn indexed_tiff(s: &ImageSurface, palette: Palette, compression: Compression) -> Result<Vec<u8>> {
    use tiff::encoder::compression::{CompressionAlgorithm, Lzw, Packbits};
    let (bits, pixels) = palette.indexed(s)?;
    let mut stream = Vec::new();
    let code = match compression {
        Compression::None => {
            stream = pixels;
            1
        }
        Compression::Lzw => {
            Lzw.write_to(&mut stream, &pixels)?;
            5
        }
        Compression::PackBits => {
            for row in pixels.chunks_exact((bits * s.width as usize).div_ceil(8)) {
                Packbits.write_to(&mut stream, row)?;
            }
            32773
        }
    };
    let rgb = palette.rgb();
    let mut map = Vec::with_capacity(rgb.len());
    for channel in 0..3 {
        map.extend(rgb.chunks_exact(3).map(|p| u16::from(p[channel]) * 257));
    }
    single_strip(s, &stream, code, bits as u16, Some(&map))
}

fn write_gif(mut s: ImageSurface, gif87: bool, interlaced: bool) -> Result<Vec<u8>> {
    let w = u16::try_from(s.width)?;
    let h = u16::try_from(s.height)?;
    if gif87 {
        for p in s.rgba.chunks_exact_mut(4) {
            p[3] = 255;
        }
    }
    let mut frame = gif::Frame::from_rgba_speed(w, h, &mut s.rgba, 1);
    if interlaced {
        let mut indices = Vec::with_capacity(frame.buffer.len());
        for (start, step) in [(0, 8), (4, 8), (2, 4), (1, 2)] {
            for row in frame
                .buffer
                .chunks_exact(w as usize)
                .skip(start)
                .step_by(step)
            {
                indices.extend_from_slice(row);
            }
        }
        frame.buffer = indices.into();
        frame.interlaced = true;
    }
    let palette = frame
        .palette
        .take()
        .ok_or_else(|| anyhow::anyhow!("missing GIF palette"))?;
    let mut encoder = gif::Encoder::new(Vec::new(), w, h, &palette)?;
    encoder.write_frame(&frame)?;
    let mut bytes = encoder.into_inner()?;
    if gif87 {
        // gif 0.13 writes an unconditional 89a Graphic Control Extension.
        // Our opaque, single-frame 87a file must not carry it.
        let pos = 13 + (3usize << ((bytes[10] & 7) + 1));
        ensure!(
            bytes.get(pos..pos + 3) == Some(&[0x21, 0xf9, 4][..]) && bytes.get(pos + 7) == Some(&0),
            "invalid GIF control block"
        );
        bytes.drain(pos..pos + 8);
        bytes[..6].copy_from_slice(b"GIF87a");
    }
    Ok(bytes)
}

fn write_tiff(s: ImageSurface, alpha: bool, compression: Compression) -> Result<Vec<u8>> {
    use tiff::encoder::{
        TiffEncoder,
        colortype::{RGB8, RGBA8},
        compression::{Lzw, Packbits, Uncompressed},
    };
    let mut output = std::io::Cursor::new(Vec::new());
    let mut encoder = TiffEncoder::new(&mut output)?;
    macro_rules! write {
        ($color:ty, $bytes:expr) => {
            match compression {
                Compression::None => encoder.write_image_with_compression::<$color, _>(
                    s.width,
                    s.height,
                    Uncompressed,
                    $bytes,
                )?,
                Compression::Lzw => encoder
                    .write_image_with_compression::<$color, _>(s.width, s.height, Lzw, $bytes)?,
                Compression::PackBits => encoder.write_image_with_compression::<$color, _>(
                    s.width, s.height, Packbits, $bytes,
                )?,
            }
        };
    }
    if alpha {
        write!(RGBA8, &s.rgba);
    } else {
        let rgb: Vec<u8> = s
            .rgba
            .chunks_exact(4)
            .flat_map(|p| [p[0], p[1], p[2]])
            .collect();
        write!(RGB8, &rgb);
    }
    Ok(output.into_inner())
}

// The TIFF raster is a single WhiteIsZero strip. T.4 in one-dimensional
// mode starts each row with EOL and alternates runs starting with white.
fn write_fax(s: ImageSurface, group4: bool) -> Result<Vec<u8>> {
    use fax::{
        BitWriter, Color, VecWriter,
        maps::{EDFB_HALF, black, white},
    };

    fn run(out: &mut VecWriter, color: Color, mut n: usize) {
        let table = if color == Color::White {
            &white::ENTRIES
        } else {
            &black::ENTRIES
        };
        while n >= 64 {
            let blocks = (n / 64).min(40);
            out.write(table[63 + blocks].1).unwrap();
            n -= blocks * 64;
        }
        out.write(table[n].1).unwrap();
    }
    let rows = s.rgba.chunks_exact(s.width as usize * 4).map(|row| {
        row.chunks_exact(4).map(|p| {
            if 299 * u32::from(p[0]) + 587 * u32::from(p[1]) + 114 * u32::from(p[2]) >= 127500 {
                Color::White
            } else {
                Color::Black
            }
        })
    });
    let stream = if group4 {
        let mut encoder = fax::encoder::Encoder::new(VecWriter::new());
        let width = s.width.try_into()?;
        for row in rows {
            encoder.encode_line(row, width).unwrap();
        }
        encoder.finish().unwrap().finish()
    } else {
        let mut out = VecWriter::new();
        for row in rows {
            out.write(EDFB_HALF).unwrap();
            let mut color = Color::White;
            let mut count = 0;
            for pixel in row {
                if pixel != color {
                    run(&mut out, color, count);
                    color = pixel;
                    count = 0;
                }
                count += 1;
            }
            run(&mut out, color, count);
        }
        for _ in 0..6 {
            out.write(EDFB_HALF).unwrap();
        }
        out.finish()
    };
    single_strip(&s, &stream, if group4 { 4 } else { 3 }, 1, None)
}

fn single_strip(
    s: &ImageSurface,
    stream: &[u8],
    compression: u16,
    bits: u16,
    map: Option<&[u16]>,
) -> Result<Vec<u8>> {
    use tiff::{encoder::TiffEncoder, tags::Tag};
    let mut output = std::io::Cursor::new(Vec::new());
    let mut encoder = TiffEncoder::new(&mut output)?;
    let mut dir = encoder.new_directory()?;
    let offset = u32::try_from(dir.write_data(stream)?)?;
    if stream.len() % 2 != 0 {
        dir.write_data(0u8)?;
    }
    dir.write_tag(Tag::ImageWidth, s.width)?;
    dir.write_tag(Tag::ImageLength, s.height)?;
    dir.write_tag(Tag::BitsPerSample, bits)?;
    dir.write_tag(Tag::Compression, compression)?;
    dir.write_tag(
        Tag::PhotometricInterpretation,
        if map.is_some() { 3u16 } else { 0u16 },
    )?;
    if let Some(map) = map {
        dir.write_tag(Tag::ColorMap, map)?;
    }
    dir.write_tag(Tag::StripOffsets, offset)?;
    dir.write_tag(Tag::SamplesPerPixel, 1u16)?;
    dir.write_tag(Tag::RowsPerStrip, s.height)?;
    dir.write_tag(Tag::StripByteCounts, u32::try_from(stream.len())?)?;
    dir.finish()?;
    Ok(output.into_inner())
}

#[cfg(test)]
mod tests {
    use super::*;
    fn sample() -> ImageSurface {
        let rgba = (0..27)
            .flat_map(|i| {
                if i % 5 == 0 {
                    [0, 0, 0, 255]
                } else {
                    [255, 255, 255, 255]
                }
            })
            .collect();
        ImageSurface {
            width: 3,
            height: 9,
            rgba,
        }
    }
    #[test]
    fn ordered_rows_and_padding() {
        let s = sample();
        for format in [
            Format::Gif {
                gif87: true,
                interlaced: true,
            },
            Format::Gif {
                gif87: false,
                interlaced: true,
            },
            Format::Bmp(BmpDepth::Indexed16),
            Format::Bmp(BmpDepth::Mono),
            Format::IndexedPng(Palette::Mono),
            Format::IndexedPng(Palette::Windows16),
            Format::Tiff {
                alpha: false,
                compression: Compression::Lzw,
            },
            Format::Tiff {
                alpha: true,
                compression: Compression::PackBits,
            },
        ] {
            let bytes = encode(s.clone(), format, Transform::None).unwrap();
            if let Format::Gif { gif87, .. } = format {
                assert_eq!(&bytes[..6], if gif87 { b"GIF87a" } else { b"GIF89a" });
            }
            assert_eq!(
                image::load_from_memory(&bytes)
                    .unwrap()
                    .to_rgba8()
                    .into_raw(),
                s.rgba,
                "{format:?}"
            );
        }
    }
    #[test]
    fn progressive_rotated_and_bilevel_headers() {
        let bytes = encode(
            sample(),
            Format::Jpeg {
                quality: 85,
                progressive: true,
            },
            Transform::Rotate90,
        )
        .unwrap();
        assert!(bytes.windows(2).any(|b| b == [0xff, 0xc2]));
        assert_eq!(
            image::load_from_memory(&bytes)
                .unwrap()
                .to_rgba8()
                .dimensions(),
            (9, 3)
        );
        for group4 in [false, true] {
            let bytes = encode(sample(), Format::FaxTiff { group4 }, Transform::None).unwrap();
            let mut decoder = tiff::decoder::Decoder::new(std::io::Cursor::new(bytes)).unwrap();
            assert_eq!(decoder.dimensions().unwrap(), (3, 9));
            assert_eq!(
                decoder.get_tag_u32(tiff::tags::Tag::Compression).unwrap(),
                if group4 { 4 } else { 3 }
            );
        }
    }
}
