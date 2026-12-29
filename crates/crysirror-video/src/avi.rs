// SPDX-License-Identifier: MPL-2.0
//! Video-for-Windows RIFF/AVI video and optional audio.
//!
// Adopted from siglus_rs 256c398 crates/avg32/src/movie.rs (MPL-2.0).
//! The shared [stream] reader serves both in-memory and seekable playback.
//! The AVG32 packet API below walks one linear play-through of a `movi` list (no seeking,
//! no OpenDML/index chunks; `rec ` lists are flattened) because the titles
//! that ship these files always play start to finish. Frames are decoded
//! with the pure-Rust `oxideav-cinepak` decoder into RGBA; audio is returned
//! as interleaved little-endian PCM for the engine mixer. Nothing here owns
//! a clock, a VM buffer or a device.
mod audio;
mod bitmap;
mod mpeg4;
pub mod stream;

use anyhow::{Result, bail, ensure};
use oxideav_cinepak::{CinepakDecoder, CinepakFrame, CinepakPixelFormat};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum StreamKind {
    Video,
    Audio,
    Other,
}

/// `(sample_rate, channels, bits_per_sample)` for a recognised PCM `auds` stream.
type AudioFormat = Option<(u32, u16, u16)>;
/// One `strl`: kind, PCM audio format, and the video compression FourCC.
type StreamInfo = (StreamKind, AudioFormat, Option<[u8; 4]>);

/// A demuxed AVI: raw per-frame video chunks plus, if present, the PCM audio
/// track (WAVE_FORMAT_PCM only; compressed audio stays silent rather than
/// being misdecoded).
#[derive(Debug, Clone, Default)]
pub struct AviMovie {
    /// Frame duration in microseconds (`avih.dwMicroSecPerFrame`).
    pub micro_sec_per_frame: u32,
    pub video_frames: Vec<Vec<u8>>,
    pub audio: Option<AviAudio>,
    /// BITMAPINFOHEADER compression of the video stream, when present.
    pub video_codec: Option<[u8; 4]>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AviAudio {
    pub sample_rate: u32,
    pub channels: u16,
    pub bits_per_sample: u16,
    pub pcm: Vec<u8>,
}

/// True for a RIFF/AVI file.
pub fn is_avi(bytes: &[u8]) -> bool {
    bytes.len() >= 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"AVI "
}

impl AviMovie {
    pub fn parse(bytes: &[u8]) -> Result<Self> {
        if !is_avi(bytes) {
            bail!("not a RIFF/AVI file");
        }
        let mut micro_sec_per_frame = 66_667u32; // ~15fps fallback.
        let mut streams: Vec<StreamInfo> = Vec::new();
        let mut video_frames = Vec::new();
        let mut audio_pcm = Vec::new();

        let mut pos = 12usize;
        while let Some((id, body, end)) = next_chunk(bytes, pos) {
            if id == b"LIST" && bytes.get(body..body + 4) == Some(b"hdrl") {
                let (rate, found) = parse_hdrl(&bytes[body + 4..end])?;
                micro_sec_per_frame = rate;
                streams = found;
            } else if id == b"LIST" && bytes.get(body..body + 4) == Some(b"movi") {
                parse_movi(
                    &bytes[body + 4..end],
                    &streams,
                    &mut video_frames,
                    &mut audio_pcm,
                )?;
            }
            pos = end + (end - body) % 2;
        }

        let audio = streams
            .iter()
            .find_map(|(kind, format, _)| {
                matches!(kind, StreamKind::Audio)
                    .then_some(*format)
                    .flatten()
            })
            .filter(|_| !audio_pcm.is_empty())
            .map(|(sample_rate, channels, bits_per_sample)| AviAudio {
                sample_rate,
                channels,
                bits_per_sample,
                pcm: audio_pcm,
            });
        let video_codec = streams
            .iter()
            .find(|(kind, _, _)| *kind == StreamKind::Video)
            .and_then(|(_, _, codec)| *codec);

        Ok(Self {
            micro_sec_per_frame: micro_sec_per_frame.max(1),
            video_frames,
            audio,
            video_codec,
        })
    }

    /// Frame duration in milliseconds.
    pub fn frame_ms(&self) -> f64 {
        f64::from(self.micro_sec_per_frame.max(1)) / 1000.
    }

    /// Fails for a video stream whose declared compression is not Cinepak.
    /// An undeclared codec is decoded as Cinepak, as the original players did.
    pub fn require_cinepak(&self) -> Result<()> {
        if let Some(codec) = self.video_codec {
            ensure!(
                codec.eq_ignore_ascii_case(b"cvid"),
                "AVI video codec {:?} is not Cinepak",
                String::from_utf8_lossy(&codec)
            );
        }
        Ok(())
    }
}

/// Reads one RIFF chunk header at `pos` and returns `(id, body_start, body_end)`.
fn next_chunk(bytes: &[u8], pos: usize) -> Option<(&[u8], usize, usize)> {
    if pos.checked_add(8)? > bytes.len() {
        return None;
    }
    let id = &bytes[pos..pos + 4];
    let size = u32::from_le_bytes(bytes[pos + 4..pos + 8].try_into().expect("four bytes")) as usize;
    let body = pos + 8;
    let end = body.saturating_add(size).min(bytes.len());
    Some((id, body, end))
}

fn parse_hdrl(data: &[u8]) -> Result<(u32, Vec<StreamInfo>)> {
    let mut micro_sec_per_frame = 66_667u32;
    let mut streams = Vec::new();
    let mut pos = 0usize;
    while let Some((id, body, end)) = next_chunk(data, pos) {
        if id == b"avih" && end - body >= 4 {
            micro_sec_per_frame =
                u32::from_le_bytes(data[body..body + 4].try_into().expect("four bytes"));
        } else if id == b"LIST" && data.get(body..body + 4) == Some(b"strl") {
            streams.push(parse_strl(&data[body + 4..end])?);
        }
        pos = end + (end - body) % 2;
    }
    Ok((micro_sec_per_frame, streams))
}

fn parse_strl(data: &[u8]) -> Result<StreamInfo> {
    let mut kind = StreamKind::Other;
    let mut audio_format = None;
    let mut codec = None;
    let mut pos = 0usize;
    while let Some((id, body, end)) = next_chunk(data, pos) {
        if id == b"strh" && end - body >= 4 {
            kind = match &data[body..body + 4] {
                b"vids" => StreamKind::Video,
                b"auds" => StreamKind::Audio,
                _ => StreamKind::Other,
            };
        } else if id == b"strf" && kind == StreamKind::Audio && end - body >= 16 {
            let format_tag =
                u16::from_le_bytes(data[body..body + 2].try_into().expect("two bytes"));
            let channels =
                u16::from_le_bytes(data[body + 2..body + 4].try_into().expect("two bytes"));
            let sample_rate =
                u32::from_le_bytes(data[body + 4..body + 8].try_into().expect("four bytes"));
            let bits_per_sample =
                u16::from_le_bytes(data[body + 14..body + 16].try_into().expect("two bytes"));
            if format_tag == 1 {
                audio_format = Some((sample_rate, channels, bits_per_sample));
            }
        } else if id == b"strf" && kind == StreamKind::Video && end - body >= 20 {
            let fourcc: [u8; 4] = data[body + 16..body + 20].try_into().expect("four bytes");
            codec = (fourcc != [0; 4]).then_some(fourcc);
        }
        pos = end + (end - body) % 2;
    }
    Ok((kind, audio_format, codec))
}

fn parse_movi(
    data: &[u8],
    streams: &[StreamInfo],
    video_frames: &mut Vec<Vec<u8>>,
    audio_pcm: &mut Vec<u8>,
) -> Result<()> {
    let mut pos = 0usize;
    while let Some((id, body, end)) = next_chunk(data, pos) {
        if id == b"LIST" && data.get(body..body + 4) == Some(b"rec ") {
            parse_movi(&data[body + 4..end], streams, video_frames, audio_pcm)?;
        } else if let Some(index) = stream_index(id) {
            match &id[2..4] {
                b"dc" | b"db" if matches!(streams.get(index), Some((StreamKind::Video, _, _))) => {
                    video_frames.push(data[body..end].to_vec());
                }
                b"wb" if matches!(streams.get(index), Some((StreamKind::Audio, _, _))) => {
                    audio_pcm.extend_from_slice(&data[body..end]);
                }
                _ => {}
            }
        }
        pos = end + (end - body) % 2;
    }
    Ok(())
}

/// AVI stream-data chunk IDs are `NNxx`: `NN` ASCII decimal stream index,
/// `xx` the payload kind (`dc`/`db` video, `wb` audio).
fn stream_index(id: &[u8]) -> Option<usize> {
    let tens = id[0].checked_sub(b'0').filter(|d| *d <= 9)?;
    let ones = id[1].checked_sub(b'0').filter(|d| *d <= 9)?;
    Some(usize::from(tens) * 10 + usize::from(ones))
}

/// Stateful Cinepak frame decoder producing straight opaque RGBA.
#[derive(Default)]
pub struct CinepakRgba {
    decoder: CinepakDecoder,
}

impl CinepakRgba {
    pub fn new() -> Self {
        Self::default()
    }

    /// Forget inter-frame state (codebooks and the previous picture).
    pub fn reset(&mut self) {
        self.decoder.reset();
    }

    /// Decode one chunk into `(width, height, rgba)`.
    pub fn decode(&mut self, chunk: &[u8]) -> Result<(u32, u32, Vec<u8>)> {
        // Validate before the decoder allocates its reference frame.
        let header = oxideav_cinepak::header::FrameHeader::parse(chunk)
            .map_err(|err| anyhow::anyhow!("Cinepak header: {err}"))?;
        crysirror_image::rgba_len(header.width.into(), header.height.into())?;
        let frame = self
            .decoder
            .decode_frame(chunk, None)
            .map_err(|err| anyhow::anyhow!("Cinepak frame: {err}"))?;
        crysirror_image::rgba_len(frame.width, frame.height)?;
        Ok((frame.width, frame.height, expand_to_rgba(&frame)?))
    }
}

fn expand_to_rgba(frame: &CinepakFrame) -> Result<Vec<u8>> {
    let pixels = frame.pixels();
    let stride = frame.stride();
    let (width, height) = (frame.width as usize, frame.height as usize);
    let bytes_per_pixel = match frame.pixel_format {
        CinepakPixelFormat::Rgb24 => 3,
        CinepakPixelFormat::Gray8 => 1,
    };
    ensure!(
        stride >= width * bytes_per_pixel
            && pixels.len() >= stride * height.saturating_sub(1) + width * bytes_per_pixel,
        "Cinepak plane size"
    );
    let mut rgba = Vec::with_capacity(width * height * 4);
    for y in 0..height {
        let row = &pixels[y * stride..y * stride + width * bytes_per_pixel];
        match frame.pixel_format {
            CinepakPixelFormat::Rgb24 => {
                for pixel in row.chunks_exact(3) {
                    rgba.extend_from_slice(&[pixel[0], pixel[1], pixel[2], 255]);
                }
            }
            CinepakPixelFormat::Gray8 => {
                for &luminance in row {
                    rgba.extend_from_slice(&[luminance, luminance, luminance, 255]);
                }
            }
        }
    }
    Ok(rgba)
}

#[cfg(test)]
mod tests {
    mod compressed;
    use super::*;

    fn chunk(id: &[u8; 4], body: Vec<u8>) -> Vec<u8> {
        let mut out = Vec::with_capacity(8 + body.len() + 1);
        out.extend_from_slice(id);
        out.extend_from_slice(&(body.len() as u32).to_le_bytes());
        out.extend_from_slice(&body);
        if body.len() % 2 == 1 {
            out.push(0);
        }
        out
    }

    fn list(list_type: &[u8; 4], body: Vec<u8>) -> Vec<u8> {
        let mut payload = list_type.to_vec();
        payload.extend_from_slice(&body);
        chunk(b"LIST", payload)
    }

    fn strl(fcc_type: &[u8; 4], strf: Vec<u8>) -> Vec<u8> {
        let mut head=vec![0;56];
        head[..4].copy_from_slice(fcc_type);
        head[20..24].copy_from_slice(&1u32.to_le_bytes());
        head[24..28].copy_from_slice(&15u32.to_le_bytes());
        head[32..36].copy_from_slice(&1u32.to_le_bytes());
        list(b"strl",[chunk(b"strh", head),chunk(b"strf",strf)].concat())
    }

    fn synthetic_avi(video_strf: Vec<u8>) -> Vec<u8> {
        let audio_strf = {
            let mut bytes = vec![0u8; 16];
            bytes[0..2].copy_from_slice(&1u16.to_le_bytes()); // WAVE_FORMAT_PCM
            bytes[2..4].copy_from_slice(&2u16.to_le_bytes()); // stereo
            bytes[4..8].copy_from_slice(&22_050u32.to_le_bytes());
            bytes[14..16].copy_from_slice(&16u16.to_le_bytes());
            bytes
        };
        let hdrl = list(
            b"hdrl",
            [
                chunk(b"avih", 66_667u32.to_le_bytes().to_vec()),
                strl(b"vids", video_strf),
                strl(b"auds", audio_strf),
            ]
            .concat(),
        );
        let movi = list(
            b"movi",
            [
                chunk(b"00dc", vec![1, 2, 3, 4]),
                list(b"rec ", chunk(b"01wb", vec![5, 6, 7, 8])),
            ]
            .concat(),
        );
        let mut body = b"AVI ".to_vec();
        body.extend_from_slice(&hdrl);
        body.extend_from_slice(&movi);
        chunk(b"RIFF", body)
    }

    fn format(w: u32, h: i32, bits: u16, codec: [u8; 4]) -> Vec<u8> {
        let mut b = vec![0u8; 40];
        b[..4].copy_from_slice(&40u32.to_le_bytes());
        b[4..8].copy_from_slice(&w.to_le_bytes());
        b[8..12].copy_from_slice(&h.to_le_bytes());
        b[12..14].copy_from_slice(&1u16.to_le_bytes());
        b[14..16].copy_from_slice(&bits.to_le_bytes());
        b[16..20].copy_from_slice(&codec);
        if bits <= 8 {
            b[32..36].copy_from_slice(&3u32.to_le_bytes());
            b.extend_from_slice(&[0, 0, 0, 0, 0, 0, 255, 0, 255, 0, 0, 0]);
        }
        b
    }

    fn packets(format: Vec<u8>, data: Vec<u8>) -> Vec<u8> {
        let mut file = synthetic_avi(format);
        let at = file.windows(4).position(|s| s == b"movi").unwrap();
        file.truncate(at - 8);
        file.extend(list(b"movi", data));
        let len = (file.len() - 8) as u32;
        file[4..8].copy_from_slice(&len.to_le_bytes());
        file
    }

    #[test]
    fn dib_recording_roundtrips_through_media_and_byte_api() -> Result<()> {
        let mut writer = crate::avi_writer::DibAviWriter::new(1, 2, 25, None)?;
        writer.push(0, vec![255, 0, 0, 0, 0, 0, 255, 255])?;
        writer.push(2, vec![0, 0, 0, 0, 0, 255, 0, 0])?;
        let bytes = writer.finish();
        let mut reader = stream::Movie::open(std::io::Cursor::new(&bytes))?;
        assert_eq!(reader.codec()?, "dib");
        assert_eq!(reader.metadata().duration_ms, Some(120));
        assert!(reader.next_picture(|| true)?.is_none());
        let mut file = crate::open(bytes.clone())?;
        for pts in [0, 80] {
            let frame = file.next_frame()?.unwrap();
            let other = reader.next_picture(|| false)?.unwrap();
            assert_eq!(frame.pts_ms, pts);
            assert_eq!(other.pts_ms, pts as i64);
            assert_eq!(frame.rgba, other.rgba);
            if pts == 0 {
                assert_eq!(frame.rgba, [255, 0, 0, 255, 0, 0, 255, 255]);
            }
        }
        assert!(file.next_frame()?.is_none());
        file.rewind()?;
        assert_eq!(file.next_frame()?.unwrap().pts_ms, 0);
        Ok(())
    }

    #[test]
    fn avix_preserves_reference_pixels_and_pts_across_segments() -> Result<()> {
        let mut file = packets(format(2, 1, 8, 1u32.to_le_bytes()), chunk(b"00dc", vec![2, 1, 0, 1]));
        let delta = chunk(b"00dc", vec![0, 2, 1, 0, 1, 2, 0, 1]);
        let continuation = list(b"movi", list(b"rec ", delta));
        file.extend(chunk(b"RIFF", [b"AVIX".to_vec(), continuation].concat()));
        let mut movie = crate::open(file)?;
        for _ in 0..2 {
            assert_eq!(movie.next_frame()?.unwrap().rgba, [255, 0, 0, 255].repeat(2));
            let next = movie.next_frame()?.unwrap();
            assert_eq!(next.pts_ms, 67);
            assert_eq!(next.rgba, [255, 0, 0, 255, 0, 0, 255, 255]);
            assert!(movie.next_frame()?.is_none());
            movie.rewind()?;
        }
        Ok(())
    }

    #[test]
    fn top_down_dib_padding_bitfields_and_truncated_rows() -> Result<()> {
        let dib = format(1, -2, 24, [0; 4]);
        let mut movie = crate::open(packets(
            dib.clone(),
            chunk(b"00db", vec![3, 2, 1, 0, 6, 5, 4, 0]),
        ))?;
        assert_eq!(movie.info().height, 2);
        assert_eq!(
            movie.next_frame()?.unwrap().rgba,
            [1, 2, 3, 255, 4, 5, 6, 255]
        );
        let mut cut = crate::open(packets(dib, chunk(b"00db", vec![0; 7])))?;
        assert!(cut.next_frame().is_err());
        let mut masks = format(1, 1, 16, 3u32.to_le_bytes());
        for mask in [0xf800u32, 0x07e0, 0x001f] {
            masks.extend(mask.to_le_bytes());
        }
        let mut rgb = crate::open(packets(masks, chunk(b"00db", vec![0xe0, 0x07, 0, 0])))?;
        assert_eq!(rgb.next_frame()?.unwrap().rgba, [0, 255, 0, 255]);
        Ok(())
    }

    #[test]
    fn rle_delta_palette_change_and_rewind_keep_indices_and_timing() -> Result<()> {
        let input = packets(
            format(3, 1, 8, 1u32.to_le_bytes()),
            [
                chunk(b"00dc", vec![3, 1, 0, 1]),
                chunk(b"00pc", vec![1, 1, 0, 0, 0, 255, 0, 0]),
                chunk(b"00dc", vec![0, 2, 1, 0, 1, 2, 0, 1]),
            ]
            .concat(),
        );
        let mut movie = crate::open(input)?;
        let first = movie.next_frame()?.unwrap();
        assert_eq!(first.rgba, [255, 0, 0, 255].repeat(3));
        let second = movie.next_frame()?.unwrap();
        assert_eq!(second.pts_ms, 67);
        assert_eq!(
            second.rgba,
            [0, 255, 0, 255, 0, 0, 255, 255, 0, 255, 0, 255]
        );
        movie.rewind()?;
        assert_eq!(movie.next_frame()?.unwrap().rgba, first.rgba);
        let rle4 = format(5, 1, 4, 2u32.to_le_bytes());
        let mut movie = crate::open(packets(
            rle4.clone(),
            chunk(b"00dc", vec![0, 5, 0x12, 0x12, 0x10, 0, 0, 1]),
        ))?;
        let out = movie.next_frame()?.unwrap();
        assert_eq!(&out.rgba[..8], &[255, 0, 0, 255, 0, 0, 255, 255]);
        for bad in [vec![6, 1, 0, 1], vec![0, 5, 0x12], vec![0, 2, 0, 2, 0, 1]] {
            let mut movie = crate::open(packets(rle4.clone(), chunk(b"00dc", bad)))?;
            assert!(movie.next_frame().is_err());
        }
        Ok(())
    }

    #[test]
    fn video1_solid_blocks_and_interframe_skip() -> Result<()> {
        let input = packets(
            format(8, 4, 16, *b"MSVC"),
            [
                chunk(b"00dc", vec![0, 0xfc, 0x1f, 0x80, 0, 0]),
                chunk(b"00dc", vec![1, 0x84, 0xe0, 0x83, 0, 0]),
            ]
            .concat(),
        );
        let mut movie = crate::open(input)?;
        let first = movie.next_frame()?.unwrap();
        assert_eq!(&first.rgba[..4], &[255, 0, 0, 255]);
        assert_eq!(&first.rgba[16..20], &[0, 0, 255, 255]);
        let second = movie.next_frame()?.unwrap();
        assert_eq!(&second.rgba[..4], &first.rgba[..4]);
        assert_eq!(&second.rgba[16..20], &[0, 255, 0, 255]);
        let input = packets(format(4, 4, 8, *b"CRAM"), chunk(b"00dc", vec![1, 0, 1, 2]));
        let frame = crate::open(input)?.next_frame()?.unwrap();
        assert_eq!(&frame.rgba[..4], &[0, 0, 255, 255]);
        assert_eq!(&frame.rgba[48..52], &[255, 0, 0, 255]);
        Ok(())
    }

    #[test]
    fn mjpeg_with_and_without_huffman_tables() -> Result<()> {
        let surface = crysirror_image::ImageSurface {
            width: 8,
            height: 8,
            rgba: [225, 8, 10, 255].repeat(64),
        };
        let jpeg = crysirror_image::encode_jpeg(&surface, 95)?;
        let mut short = jpeg[..2].to_vec();
        let mut p = 2;
        while jpeg[p + 1] != 0xda {
            let len = u16::from_be_bytes(jpeg[p + 2..p + 4].try_into()?) as usize + 2;
            if jpeg[p + 1] != 0xc4 {
                short.extend_from_slice(&jpeg[p..p + len]);
            }
            p += len;
        }
        short.extend_from_slice(&jpeg[p..]);
        assert!(short.len() < jpeg.len());
        let mut movie = crate::open(packets(
            format(8, 8, 24, *b"MJPG"),
            [chunk(b"00dc", jpeg), chunk(b"00dc", short)].concat(),
        ))?;
        let first = movie.next_frame()?.unwrap();
        assert!(first.rgba[0] > 200 && first.rgba[1] < 25);
        assert_eq!(movie.next_frame()?.unwrap().rgba, first.rgba);
        Ok(())
    }

    #[test]
    fn interlaced_jpeg_honors_bottom_first_and_embedded_thumbnail() -> Result<()> {
        let mut data = Vec::new();
        for (field, color) in [(2, [10, 10, 230, 255]), (1, [230, 10, 10, 255])] {
            let jpeg = crysirror_image::encode_jpeg(&crysirror_image::ImageSurface {
                width: 8, height: 4, rgba: color.repeat(32),
            }, 95)?;
            data.extend_from_slice(b"\xff\xd8\xff\xe0\0\x07AVI1");
            data.push(field);
            data.extend_from_slice(b"\xff\xe1\0\x06\xff\xd8\xff\xd9");
            data.extend_from_slice(&jpeg[2..]);
            data.extend([0, 0]);
        }
        let mut movie = crate::open(packets(format(8, 8, 24, *b"MJPG"), chunk(b"00dc", data)))?;
        let f = movie.next_frame()?.unwrap();
        for (i, row) in f.rgba.chunks_exact(32).enumerate() {
            assert!(row[(i % 2) * 2] > 200);
        }
        Ok(())
    }

    #[test]
    fn open_dml_seek_checks_avix_offsets_before_changing_cursor() -> Result<()> {
        check_segment_seek(false)?;
        check_segment_seek(true)
    }

    fn check_segment_seek(fields: bool) -> Result<()> {
        let mut stream_list = strl(b"vids", format(1, 1, 24, [0; 4]));
        let mut index = vec![0; 56];
        index[..12].copy_from_slice(b"\x04\0\0\0\x02\0\0\x0000db");
        index[2] = u8::from(fields);
        stream_list.extend(chunk(b"indx", index));
        let size = (stream_list.len() - 8) as u32;
        stream_list[4..8].copy_from_slice(&size.to_le_bytes());
        let header = list(b"hdrl", stream_list);
        let mut file = Vec::new();
        let mut offsets = Vec::new();
        for i in 0..2u8 {
            let mut riff = if i == 0 {
                [b"AVI ".to_vec(), header.clone()].concat()
            } else {
                b"AVIX".to_vec()
            };
            let base = file.len() + 8 + riff.len() + 12;
            riff.extend(list(b"movi", chunk(b"00db", vec![i, 0, 0, 0])));
            let mut table = vec![0; 32];
            table[..12].copy_from_slice(b"\x02\0\0\x01\x01\0\0\x0000db");
            table[12..20].copy_from_slice(&(base as u64).to_le_bytes());
            table[24..28].copy_from_slice(&8u32.to_le_bytes());
            table[28..32].copy_from_slice(&4u32.to_le_bytes());
            if fields {
                table[0] = 3;
                table[2] = 1;
                table.extend(10u32.to_le_bytes());
            }
            offsets.push(file.len() + 8 + riff.len());
            riff.extend(chunk(b"ix00", table));
            file.extend(chunk(b"RIFF", riff));
        }
        let at = file.windows(4).position(|b| b == b"indx").unwrap() + 32;
        for (i, &offset) in offsets.iter().enumerate() {
            let slot = at + i * 16;
            file[slot..slot + 8].copy_from_slice(&(offset as u64).to_le_bytes());
            file[slot + 8..slot + 12].copy_from_slice(&(if fields { 44u32 } else { 40 }).to_le_bytes());
            file[slot + 12..slot + 16].copy_from_slice(&1u32.to_le_bytes());
        }
        if !fields {
            // A nonzero high byte makes wLongsPerEntry 260, not a field index.
            let mut invalid = file.clone();
            invalid[at - 23] = 1;
            let mut m = stream::Movie::open(std::io::Cursor::new(&invalid))?;
            assert_eq!(m.next_picture(|| false)?.unwrap().pts_ms, 0);
            assert!(!m.skip_to_keyframe(70, || false)?);
            assert_eq!(m.next_picture(|| false)?.unwrap().pts_ms, 67);
        }
        for valid in [true, false] {
            if !valid {
                if fields {
                    file[offsets[1] + 40] = 12; // first byte past the payload
                } else {
                    file[offsets[1] + 32] = 7;
                }
            }
            let mut m = stream::Movie::open(std::io::Cursor::new(&file))?;
            assert_eq!(m.next_picture(|| false)?.unwrap().pts_ms, 0);
            assert_eq!(m.skip_to_keyframe(70, || false)?, valid);
            let picture = m.next_picture(|| false)?.unwrap();
            assert_eq!(picture.pts_ms, 67);
            assert_eq!(picture.rgba, [0, 0, 1, 255]);
            assert!(m.next_picture(|| false)?.is_none());
        }
        Ok(())
    }

    #[test]
    fn indexed_seek_and_audio_ordinals() -> Result<()> {
        use std::io::Cursor;
        let mut writer = crate::avi_writer::AviWriter::new(2, 2, 25, None)?;
        for i in [0, 1, 3, 7] { writer.push(i, vec![i as u8; 16])?; }
        let mut m = stream::Movie::open(Cursor::new(writer.finish()))?;
        m.next_picture(|| false)?;
        assert!(!m.skip_to_keyframe(200, || true)?);
        assert!(m.skip_to_keyframe(200, || false)?);
        assert_eq!(m.next_picture(|| false)?.unwrap().pts_ms, 120);
        let pcm = vec![1,0,1,0,0x40,0x1f,0,0,0x80,0x3e,0,0,2,0,16,0];
        let hdrl = list(b"hdrl", [strl(b"auds", pcm.clone()), strl(b"vids", format(2, 2, 32, [0;4])), strl(b"auds", pcm)].concat());
        let movi = list(b"movi", [chunk(b"00wb", vec![1,0]), chunk(b"02wb", vec![2,0])].concat());
        let mut m = stream::Movie::open(Cursor::new(chunk(b"RIFF", [b"AVI ".to_vec(), hdrl, movi].concat())))?;
        assert_eq!(m.audio_streams(), 2);
        assert!(m.select_audio(2).is_err());
        for index in [1, 0] {
            m.select_audio(index)?;
            let mut samples = vec![];
            m.pcm(|| false, |_, _, _, s| { samples.extend(s); Ok(true) })?;
            assert_eq!(samples, [index as i16 + 1]);
        }
        Ok(())
    }

    #[test]
    fn yuv_orders_are_equivalent_and_unknown_codecs_are_rejected() -> Result<()> {
        for (codec, bytes) in [
            (*b"YUY2", vec![81, 90, 81, 240]),
            (*b"UYVY", vec![90, 81, 240, 81]),
            (*b"I420", vec![81, 81, 90, 240]),
            (*b"YV12", vec![81, 81, 240, 90]),
        ] {
            let mut movie = crate::open(packets(format(2, 1, 16, codec), chunk(b"00db", bytes)))?;
            assert_eq!(
                movie.next_frame()?.unwrap().rgba,
                [255, 0, 0, 255].repeat(2)
            );
        }
        assert!(crate::open(synthetic_avi(format(8, 8, 24, *b"XXXX"))).is_err());
        Ok(())
    }

    #[test]
    fn streaming_avi_reads_native_codec_parameters_and_pcm_separately() {
        let mut format = vec![0; 46];
        format[..4].copy_from_slice(&46u32.to_le_bytes());
        format[4..8].copy_from_slice(&768u32.to_le_bytes());
        format[8..12].copy_from_slice(&478u32.to_le_bytes());
        format[16..20].copy_from_slice(b"WMV3");
        let source = std::io::Cursor::new(synthetic_avi(format));
        let mut movie = stream::Movie::open(source).unwrap();
        assert_eq!(movie.codec().unwrap(), "wmv3");
        assert_eq!(movie.metadata().size, [768,478]);
        assert!(movie.has_audio());
        let mut packets=0;
        movie.pcm(||false,|pts,rate,channels,samples|{
            assert_eq!((pts,rate,channels),(0,22050,2));
            assert_eq!(samples.len(),2);
            packets+=1;
            Ok(true)
        }).unwrap();
        assert_eq!(packets,1);
    }

    #[test]
    fn demuxes_synthetic_container() {
        let movie = AviMovie::parse(&synthetic_avi(vec![0; 4])).unwrap();
        assert_eq!(movie.micro_sec_per_frame, 66_667);
        assert_eq!(movie.video_frames, vec![vec![1, 2, 3, 4]]);
        assert_eq!(movie.video_codec, None);
        let audio = movie.audio.expect("synthetic container carries PCM audio");
        assert_eq!(audio.sample_rate, 22_050);
        assert_eq!(audio.channels, 2);
        assert_eq!(audio.bits_per_sample, 16);
        assert_eq!(audio.pcm, vec![5, 6, 7, 8]);
    }

    #[test]
    fn rejects_non_riff_and_non_cinepak() {
        assert!(AviMovie::parse(b"not a riff file").is_err());
        let mut strf = vec![0u8; 40];
        strf[16..20].copy_from_slice(b"MJPG");
        let movie = AviMovie::parse(&synthetic_avi(strf.clone())).unwrap();
        assert!(movie.require_cinepak().is_err());
        strf[16..20].copy_from_slice(b"cvid");
        let movie = AviMovie::parse(&synthetic_avi(strf)).unwrap();
        movie.require_cinepak().unwrap();
        assert!(crate::sniff(&synthetic_avi(vec![0; 4])).unwrap() == crate::Container::Avi);
    }

    #[test]
    fn decodes_real_cinepak_frames_through_the_stream() {
        let (w, h) = (16u32, 8u32);
        let rgb: Vec<u8> = (0..w * h).flat_map(|i| if i % w < 8 { [200, 30, 30] } else { [20, 40, 220] }).collect();
        let frame = oxideav_cinepak::encode_rgb24(&rgb, w, h, oxideav_cinepak::EncoderOptions::default()).unwrap();
        let mut strf = vec![0u8; 40];
        strf[16..20].copy_from_slice(b"cvid");
        let mut avi = synthetic_avi(strf);
        // Replace the placeholder video payload with two real frames.
        let movi_at = avi.windows(4).position(|w| w == b"movi").unwrap();
        avi.truncate(movi_at - 8);
        let movi = list(b"movi", [chunk(b"00dc", frame.clone()), chunk(b"00dc", frame)].concat());
        avi.extend_from_slice(&movi);
        let size = (avi.len() - 8) as u32;
        avi[4..8].copy_from_slice(&size.to_le_bytes());
        let mut stream = crate::open(avi).unwrap();
        assert_eq!(stream.info().container, crate::Container::Avi);
        assert_eq!((stream.info().width, stream.info().height), (w, h));
        let first = stream.next_frame().unwrap().unwrap();
        assert_eq!(first.rgba.len(), (w * h * 4) as usize);
        let left = &first.rgba[0..4];
        let right = &first.rgba[(12 * 4) as usize..(12 * 4 + 4) as usize];
        assert!(left[0] > 150 && left[2] < 90, "{left:?}");
        assert!(right[2] > 150 && right[0] < 90, "{right:?}");
        let second = stream.next_frame().unwrap().unwrap();
        assert_eq!(second.pts_ms, 67);
        assert!(stream.next_frame().unwrap().is_none());
        stream.rewind().unwrap();
        assert_eq!(stream.next_frame().unwrap().unwrap().rgba, first.rgba);
    }

    #[test]
    fn malformed_cinepak_chunk_fails_visibly() {
        assert!(CinepakRgba::new().decode(&[1, 2, 3, 4]).is_err());
    }
}
