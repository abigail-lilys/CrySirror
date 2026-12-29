// SPDX-License-Identifier: MPL-2.0
//! Bounded RIFF movie reads for the shared Media workers.
mod odml;
use super::{
    CinepakRgba, audio,
    bitmap::{Bitmap, Encoding},
    is_avi,
    mpeg4::{Microsoft, MsVersion, Visual},
};
use crate::{VideoMetadata, mpeg::VideoFrame};
use anyhow::{Context, Result, ensure};
use crysirror_image::packed_yuv::{PackedYuv, packed_yuv_to_rgb};
use std::io::{Read, Seek, SeekFrom};

pub fn is_input(input: &mut (impl Read + Seek)) -> Result<bool> {
    let start = input.stream_position()?;
    let mut head = [0; 12];
    let result = input.read_exact(&mut head);
    input.seek(SeekFrom::Start(start))?;
    match result {
        Ok(()) => Ok(is_avi(&head)),
        Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => Ok(false),
        Err(e) => Err(e.into()),
    }
}

fn u32_at(bytes: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(bytes[at..at + 4].try_into().unwrap())
}

struct Chunk {
    kind: [u8; 4],
    start: u64,
    end: u64,
    next: u64,
}

impl Chunk {
    fn read(r: &mut (impl Read + Seek), pos: u64, limit: u64) -> Result<Self> {
        ensure!(
            pos <= limit && limit - pos >= 8,
            "truncated AVI chunk header"
        );
        r.seek(SeekFrom::Start(pos))?;
        let mut h = [0; 8];
        r.read_exact(&mut h)?;
        let size = u64::from(u32_at(&h, 4));
        let start = pos + 8;
        let next = start
            .checked_add(size + size % 2)
            .context("AVI chunk overflow")?;
        ensure!(next <= limit, "AVI chunk extends past list");
        Ok(Self {
            kind: h[..4].try_into()?,
            start,
            end: start + size,
            next,
        })
    }
    fn data(&self, r: &mut (impl Read + Seek), max: usize) -> Result<Vec<u8>> {
        let size = usize::try_from(self.end - self.start)?;
        ensure!(size <= max, "AVI chunk budget");
        r.seek(SeekFrom::Start(self.start))?;
        let mut data = vec![0; size];
        r.read_exact(&mut data)?;
        Ok(data)
    }
    fn list_type(&self, r: &mut (impl Read + Seek)) -> Result<[u8; 4]> {
        ensure!(self.end - self.start >= 4, "truncated AVI list type");
        r.seek(SeekFrom::Start(self.start))?;
        let mut value = [0; 4];
        r.read_exact(&mut value)?;
        Ok(value)
    }
}

// OpenDML continuation segments contain their own movi lists. Walk only
// top-level headers here. Do not decompress or index the packets at open.
// https://www.loc.gov/preservation/digital/formats/fdd/fdd000442.shtml
fn avix(
    r: &mut (impl Read + Seek),
    mut pos: u64,
    len: u64,
    budget: &mut usize,
) -> Result<Vec<(u64, u64)>> {
    let mut lists = Vec::new();
    while pos < len {
        *budget += 1;
        ensure!(*budget <= 4096, "AVI header chunk budget");
        // Some legacy AVI writers flush the last partial 512-byte sector
        // after the declared RIFF end. Its unused bytes can be nonzero.
        // Keep parsing real continuation and padding chunks, including
        // malformed headers that must still report truncation.
        if len.is_multiple_of(512) && len - pos < 512 {
            let mut tag = [0; 4];
            let n = (len - pos).min(4) as usize;
            r.seek(SeekFrom::Start(pos))?;
            r.read_exact(&mut tag[..n])?;
            if !b"RIFF".starts_with(&tag[..n]) && !b"JUNK".starts_with(&tag[..n]) {
                break;
            }
        }
        let segment = Chunk::read(r, pos, len)?;
        pos = segment.next;
        if segment.kind == *b"JUNK" {
            continue;
        }
        ensure!(
            segment.kind == *b"RIFF" && segment.list_type(r)? == *b"AVIX",
            "unexpected trailing AVI segment"
        );
        let before = lists.len();
        let mut at = segment.start + 4;
        while at < segment.end {
            *budget += 1;
            ensure!(*budget <= 4096, "AVI header chunk budget");
            let c = Chunk::read(r, at, segment.end)?;
            at = c.next;
            if c.kind == *b"LIST" && c.list_type(r)? == *b"movi" {
                lists.push((c.start + 4, c.end));
            }
        }
        ensure!(lists.len() > before, "AVIX movie list missing");
    }
    Ok(lists)
}

struct Track {
    index: Option<(u64, u64)>,
    handler: [u8; 4],
    kind: [u8; 4],
    scale: u32,
    rate: u32,
    start: u32,
    length: u32,
    format: Vec<u8>,
}

impl Track {
    fn pts(&self, packet: u64) -> Result<i64> {
        let rate = u128::from(self.rate);
        Ok(i64::try_from(
            ((u128::from(packet) + u128::from(self.start)) * u128::from(self.scale) * 1000
                + rate / 2)
                / rate,
        )?)
    }
}

/// Sequential RIFF/AVI reader. Use independent readers for video and PCM
/// so that each worker controls its own position and cancellation.
pub struct Movie<R> {
    reader: R,
    tracks: Vec<Track>,
    video: usize,
    audio: Option<usize>,
    size: [u32; 2],
    codec: Codec,
    decoder: Option<Pictures>,
    continuations: Vec<(u64, u64)>,
    continuation: usize,
    limits: Vec<(u64, u64)>,
    movi: (u64, u64, u64, u64),
    pos: u64,
    packets: u64,
}

/// The byte-backed API uses the same demuxer and reference frames as Media.
pub(crate) struct MemoryMovie {
    movie: Movie<std::io::Cursor<Vec<u8>>>,
    info: crate::VideoInfo,
    list: (u64, u64),
    first: u64,
}

impl MemoryMovie {
    pub(crate) fn new(bytes: Vec<u8>) -> Result<Self> {
        let movie = Movie::open(std::io::Cursor::new(bytes))?;
        let t = &movie.tracks[movie.video];
        let info = crate::VideoInfo {
            container: crate::Container::Avi,
            width: movie.size[0],
            height: movie.size[1],
            fps: Some(f64::from(t.rate) / f64::from(t.scale)),
        };
        let first = movie.pos;
        let list = movie.limits[0];
        Ok(Self {
            movie,
            info,
            list,
            first,
        })
    }
}

impl crate::VideoStream for MemoryMovie {
    fn info(&self) -> &crate::VideoInfo {
        &self.info
    }
    fn next_frame(&mut self) -> Result<Option<crate::Frame>> {
        self.movie
            .next_picture(|| false)?
            .map(|f| {
                Ok(crate::Frame {
                    pts_ms: u64::try_from(f.pts_ms)?,
                    width: f.width,
                    height: f.height,
                    rgba: f.rgba,
                })
            })
            .transpose()
    }
    fn rewind(&mut self) -> Result<()> {
        self.movie.pos = self.first;
        self.movie.limits.clear();
        self.movie.limits.push(self.list);
        self.movie.continuation = 0;
        self.movie.packets = 0;
        self.movie.decoder = None;
        Ok(())
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Codec {
    Dib,
    Rle4,
    Rle8,
    Mjpeg,
    Mpeg4,
    Microsoft(MsVersion),
    Video1,
    Packed(PackedYuv),
    I420,
    Yv12,
    Cinepak,
    Wmv2,
    Wmv3,
    Wvc1,
}
impl Codec {
    fn parse(t: &Track) -> Result<Self> {
        let f = &t.format;
        let code: [u8; 4] = f[16..20].try_into()?;
        let bits = u16::from_le_bytes(f[14..16].try_into()?);
        // BI_RGB is zero. Never route a typed, uncompressed DIB through
        // Cinepak merely because it has no compression FourCC.
        let code = if code == [0; 4] && (bits == 0 || t.handler.eq_ignore_ascii_case(b"cvid")) {
            t.handler
        } else {
            code
        };
        Ok(match &code.map(|v| v.to_ascii_uppercase()) {
            b"XVID" | b"DIVX" | b"DX50" | b"MP4V" | b"FMP4" | b"M4S2" | b"MP4S" | b"3IV2"
            | b"RMP4" | b"XVIX" => Self::Mpeg4,
            b"MP41" | b"MPG4" => Self::Microsoft(MsVersion::V1),
            b"MP42" => Self::Microsoft(MsVersion::V2),
            b"DIV3" | b"DIV4" | b"DIV5" | b"DIV6" | b"MP43" | b"MPG3" | b"DVX3" | b"AP41"
            | b"COL1" => Self::Microsoft(MsVersion::V3),
            b"WMV2" => Self::Wmv2,
            b"WMV3" => Self::Wmv3,
            b"WVC1" => Self::Wvc1,
            b"CVID" => Self::Cinepak,
            b"MSVC" | b"CRAM" | b"WHAM" => Self::Video1,
            b"YUY2" | b"YUYV" => Self::Packed(PackedYuv::Yuy2),
            b"UYVY" => Self::Packed(PackedYuv::Uyvy),
            b"I420" | b"IYUV" => Self::I420,
            b"YV12" => Self::Yv12,
            b"MJPG" | b"JPEG" | b"DMB1" => Self::Mjpeg,
            [0, 0, 0, 0] | [3, 0, 0, 0] | b"DIB " | b"RGB " => Self::Dib,
            [1, 0, 0, 0] | b"MRLE" if bits == 8 => Self::Rle8,
            [2, 0, 0, 0] | b"MRLE" if bits == 4 => Self::Rle4,
            _ => anyhow::bail!("unsupported AVI video codec {code:?}, {bits} bpp"),
        })
    }
    fn name(self) -> &'static str {
        match self {
            Self::Dib => "dib",
            Self::Rle4 => "rle4",
            Self::Rle8 => "rle8",
            Self::Mjpeg => "mjpeg",
            Self::Mpeg4 => "mpeg4",
            Self::Microsoft(MsVersion::V1) => "msmpeg4v1",
            Self::Microsoft(MsVersion::V2) => "msmpeg4v2",
            Self::Microsoft(MsVersion::V3) => "msmpeg4v3",
            Self::Video1 => "msvideo1",
            Self::Packed(PackedYuv::Yuy2) => "yuy2",
            Self::Packed(PackedYuv::Uyvy) => "uyvy",
            Self::I420 => "i420",
            Self::Yv12 => "yv12",
            Self::Cinepak => "cinepak",
            Self::Wmv2 => "wmv2",
            Self::Wmv3 => "wmv3",
            Self::Wvc1 => "wvc1",
        }
    }
}
enum Pictures {
    Bitmap(Bitmap),
    Packed(PackedYuv),
    Planar { v_first: bool },
    Mjpeg,
    Mpeg4(Box<Visual>),
    Microsoft(Box<Microsoft>),
    Wmv2(Box<wmv_decoder::Wmv2Decoder>),
    Wmv3(Box<wmv_decoder::Wmv3Decoder>),
    Wvc1(Box<wmv_decoder::Wvc1Decoder>),
    Cinepak(CinepakRgba),
}
impl Pictures {
    fn new(codec: Codec, f: &[u8], size: [u32; 2]) -> Result<Self> {
        let [w, h] = size;
        let extra = &f[40..];
        Ok(match codec {
            Codec::Dib => Self::Bitmap(Bitmap::new(f, size, Encoding::Dib)?),
            Codec::Video1 => Self::Bitmap(Bitmap::new(f, size, Encoding::Video1)?),
            Codec::Rle4 | Codec::Rle8 => Self::Bitmap(Bitmap::new(f, size, Encoding::Rle)?),
            Codec::Packed(order) => Self::Packed(order),
            Codec::I420 | Codec::Yv12 => Self::Planar {
                v_first: codec == Codec::Yv12,
            },
            Codec::Mjpeg => Self::Mjpeg,
            Codec::Microsoft(version) => Self::Microsoft(Box::new(Microsoft::new(version, size)?)),
            Codec::Mpeg4 => Self::Mpeg4(Box::new(Visual::new(extra, size)?)),
            Codec::Wmv2 => Self::Wmv2(Box::new(wmv_decoder::Wmv2Decoder::new(w, h, extra))),
            Codec::Wmv3 => Self::Wmv3(Box::new(wmv_decoder::Wmv3Decoder::new(w, h, extra)?)),
            Codec::Wvc1 => Self::Wvc1(Box::new(wmv_decoder::Wvc1Decoder::new(w, h, extra)?)),
            Codec::Cinepak => Self::Cinepak(CinepakRgba::new()),
        })
    }
    fn decode(&mut self, bytes: Vec<u8>, size: [u32; 2], pts: i64) -> Result<Option<Vec<u8>>> {
        let [w, h] = size;
        let frame = match self {
            Self::Bitmap(bitmap) => return Ok(Some(bitmap.decode(&bytes)?)),
            Self::Packed(order) => {
                let (width, height) = (w as usize, h as usize);
                let stride = width.div_ceil(2) * 4;
                ensure!(bytes.len() == height * stride, "AVI packed YUV packet size");
                let mut rgba = Vec::with_capacity(width * height * 4);
                for line in bytes.chunks_exact(stride) {
                    for color in packed_yuv_to_rgb(line, width, 1, stride, *order) {
                        let [_, r, g, b] = color.to_be_bytes();
                        rgba.extend_from_slice(&[r, g, b, 255]);
                    }
                }
                return Ok(Some(rgba));
            }
            Self::Planar { v_first } => {
                let (width, height) = (w as usize, h as usize);
                let y = width * height;
                let cw = width.div_ceil(2);
                let c = cw * height.div_ceil(2);
                ensure!(bytes.len() == y + 2 * c, "AVI planar YUV packet size");
                let (luma, uv) = bytes.split_at(y);
                let (a, b) = uv.split_at(c);
                let planes = if *v_first { [luma, b, a] } else { [luma, a, b] };
                return Ok(Some(crate::i420::rgba(w, h, planes, [width, cw])?));
            }
            Self::Microsoft(dec) => return Ok(Some(dec.decode(&bytes)?)),
            Self::Mpeg4(_) => unreachable!("MPEG-4 uses the display queue"),
            Self::Mjpeg => return Ok(Some(mjpeg(bytes, size)?)),
            Self::Cinepak(dec) => {
                let (width, height, pixels) = dec.decode(&bytes)?;
                ensure!(
                    [width, height] == size,
                    "AVI Cinepak frame dimensions changed"
                );
                return Ok(Some(pixels));
            }
            Self::Wmv2(dec) => dec.decode_frame_owned(&bytes, false)?,
            Self::Wmv3(dec) => dec.decode_frame_owned(&bytes, false, u32::try_from(pts)?)?,
            Self::Wvc1(dec) => dec.decode_frame_owned(&bytes, false, u32::try_from(pts)?)?,
        };
        Ok(frame.map(|f| wmv_decoder::yuv420p_to_rgba_scaled(&f, w, h)))
    }
}

// AVI MJPEG can omit the standard Huffman tables. The shared JPEG decoder
// supplies missing tables when it sees an AVI1 APP0 marker. Keep custom DHTs.
// Walk marker lengths, including APP thumbnails, and respect stuffed scan
// bytes and restart markers. AVI1 field 1 is top, field 2 is bottom.
fn jpeg_end(bytes: &[u8]) -> Result<(usize, u8)> {
    ensure!(bytes.starts_with(&[255, 216]), "missing AVI JPEG SOI");
    let mut pos = 2;
    let mut polarity = 0;
    let mut scan = false;
    loop {
        if scan {
            pos += bytes[pos..]
                .iter()
                .position(|&b| b == 255)
                .context("missing AVI JPEG EOI")?;
        }
        ensure!(bytes.get(pos) == Some(&255), "AVI JPEG marker");
        while bytes.get(pos) == Some(&255) {
            pos += 1;
        }
        let marker = *bytes.get(pos).context("short JPEG marker")?;
        pos += 1;
        match marker {
            0xd9 => return Ok((pos, polarity)),
            0x00 | 0xd0..=0xd7 if scan => continue,
            0x01 => continue,
            0xd8 | 0 => anyhow::bail!("invalid AVI JPEG marker"),
            _ => {}
        }
        let len = u16::from_be_bytes(
            bytes
                .get(pos..pos + 2)
                .context("short JPEG length")?
                .try_into()?,
        ) as usize;
        ensure!(
            len >= 2 && len <= bytes.len() - pos,
            "invalid AVI JPEG length"
        );
        if marker == 0xe0 && len >= 7 && &bytes[pos + 2..pos + 6] == b"AVI1" {
            polarity = bytes[pos + 6];
        }
        pos += len;
        scan = marker == 0xda;
    }
}

fn decode_field(mut bytes: Vec<u8>) -> Result<crysirror_image::ImageSurface> {
    // The abbreviated JPEG decoder expects the AVI1 default Huffman tables.
    if bytes.get(6..10) == Some(b"AVI1") {
        *bytes.get_mut(10).context("short AVI1")? = 0;
    } else {
        drop(bytes.splice(2..2, *b"\xff\xe0\x00\x07AVI1\0"));
    }
    crysirror_image::decode_standard(&bytes)
}

fn mjpeg(mut bytes: Vec<u8>, [w, h]: [u32; 2]) -> Result<Vec<u8>> {
    let (end, polarity) = jpeg_end(&bytes)?;
    let tail = bytes.split_off(end);
    let first = decode_field(bytes)?;
    if [first.width, first.height] == [w, h] {
        return Ok(first.rgba);
    }
    let bottom = polarity == 2;
    let rows = if bottom { h / 2 } else { h.div_ceil(2) };
    ensure!(
        first.width == w && first.height == rows,
        "AVI MJPEG first field size"
    );
    let start = tail
        .windows(2)
        .position(|s| s == [255, 216])
        .context("AVI MJPEG missing second field")?;
    let (end, other) = jpeg_end(&tail[start..])?;
    ensure!(
        other == 0 || polarity == 0 || other != polarity,
        "duplicate AVI JPEG field"
    );
    let second = decode_field(tail[start..start + end].to_vec())?;
    ensure!(
        second.width == w && second.height == h - rows,
        "AVI MJPEG second field size"
    );
    let stride = w as usize * 4;
    let mut rgba = Vec::with_capacity(crysirror_image::rgba_len(w, h)?);
    for y in 0..h as usize {
        let field = if y % 2 == usize::from(bottom) {
            &first
        } else {
            &second
        };
        let at = y / 2 * stride;
        rgba.extend_from_slice(&field.rgba[at..at + stride]);
    }
    Ok(rgba)
}

impl<R: Read + Seek> Movie<R> {
    pub fn open(mut reader: R) -> Result<Self> {
        let len = reader.seek(SeekFrom::End(0))?;
        let root = Chunk::read(&mut reader, 0, len)?;
        ensure!(
            root.kind == *b"RIFF" && root.list_type(&mut reader)? == *b"AVI ",
            "AVI signature"
        );
        let mut total_frames = None;
        let mut pos = 12;
        let mut tracks = Vec::new();
        let mut header_chunks = 0usize;
        while pos < root.end {
            header_chunks += 1;
            ensure!(header_chunks <= 4096, "AVI header chunk budget");
            let c = Chunk::read(&mut reader, pos, root.end)?;
            pos = c.next;
            if c.kind != *b"LIST" {
                continue;
            }
            match &c.list_type(&mut reader)? {
                b"hdrl" => {
                    ensure!(
                        tracks.is_empty() && c.end - c.start <= 4 << 20,
                        "AVI header list budget"
                    );
                    let mut i = c.start + 4;
                    while i < c.end {
                        header_chunks += 1;
                        ensure!(header_chunks <= 4096, "AVI header chunk budget");
                        let st = Chunk::read(&mut reader, i, c.end)?;
                        i = st.next;
                        if st.kind != *b"LIST" {
                            continue;
                        }
                        let kind = st.list_type(&mut reader)?;
                        if kind == *b"odml" {
                            let mut j = st.start + 4;
                            while j < st.end {
                                header_chunks += 1;
                                ensure!(header_chunks <= 4096, "AVI header chunk budget");
                                let item = Chunk::read(&mut reader, j, st.end)?;
                                j = item.next;
                                if item.kind == *b"dmlh" {
                                    ensure!(
                                        item.end - item.start >= 4,
                                        "short OpenDML frame count"
                                    );
                                    let mut n = [0; 4];
                                    reader.read_exact(&mut n)?;
                                    total_frames = Some(u32::from_le_bytes(n));
                                }
                            }
                        } else if kind == *b"strl" {
                            ensure!(tracks.len() < 100, "AVI stream count");
                            tracks.push(Self::track(&mut reader, &st, &mut header_chunks)?);
                        }
                    }
                }
                b"movi" => {
                    let video = tracks
                        .iter()
                        .position(|t| t.kind == *b"vids")
                        .context("AVI video stream")?;
                    let audio = tracks.iter().position(|t| t.kind == *b"auds");
                    let continuations = avix(&mut reader, root.next, len, &mut header_chunks)?;
                    if !continuations.is_empty() {
                        // strh can count only the first RIFF in OpenDML files.
                        tracks[video].length = total_frames.unwrap_or(0);
                    }
                    let t = &tracks[video];
                    ensure!(
                        t.format.len() >= 40 && t.rate != 0 && t.scale != 0,
                        "AVI video format"
                    );
                    let codec = Codec::parse(t)?;
                    let h = u32_at(&t.format, 8) as i32;
                    let size = [u32_at(&t.format, 4), h.unsigned_abs()];
                    let mut movie = Self {
                        size,
                        codec,
                        reader,
                        tracks,
                        video,
                        audio,
                        decoder: None,
                        continuations,
                        continuation: 0,
                        limits: vec![(c.end, c.next)],
                        movi: (c.start + 4, c.end, c.next, root.end),
                        pos: c.start + 4,
                        packets: 0,
                    };
                    // Old Cinepak files may omit the stream dimensions. Probe
                    // the first non-empty picture without consuming it.
                    if codec == Codec::Cinepak && size == [0, 0] {
                        let mut budget = 4096usize;
                        loop {
                            let chunk = movie
                                .packet(video, &[*b"dc", *b"db"], &mut || {
                                    budget = budget.saturating_sub(1);
                                    budget == 0
                                })?
                                .context("missing AVI Cinepak header within probe budget")?;
                            if chunk.start == chunk.end {
                                continue;
                            }
                            ensure!(chunk.end - chunk.start >= 10, "truncated AVI Cinepak frame");
                            let mut header = [0; 10];
                            movie.reader.seek(SeekFrom::Start(chunk.start))?;
                            movie.reader.read_exact(&mut header)?;
                            let frame = oxideav_cinepak::header::FrameHeader::parse(&header)
                                .map_err(|e| anyhow::anyhow!("AVI Cinepak header: {e}"))?;
                            movie.size = [frame.width.into(), frame.height.into()];
                            movie.continuation = 0;
                            movie.pos = c.start + 4;
                            movie.limits = vec![(c.end, c.next)];
                            break;
                        }
                    }
                    crysirror_image::rgba_len(movie.size[0], movie.size[1])?;
                    if matches!(
                        codec,
                        Codec::Dib
                            | Codec::Video1
                            | Codec::Rle4
                            | Codec::Rle8
                            | Codec::Mpeg4
                            | Codec::Microsoft(_)
                    ) {
                        movie.decoder = Some(Pictures::new(
                            codec,
                            &movie.tracks[video].format,
                            movie.size,
                        )?);
                    }
                    return Ok(movie);
                }
                _ => {}
            }
        }
        anyhow::bail!("AVI movie list missing")
    }

    fn track(r: &mut R, list: &Chunk, header_chunks: &mut usize) -> Result<Track> {
        let mut pos = list.start + 4;
        let mut head = Vec::new();
        let mut format = Vec::new();
        let mut index = None;
        while pos < list.end {
            *header_chunks += 1;
            ensure!(*header_chunks <= 4096, "AVI header chunk budget");
            let c = Chunk::read(r, pos, list.end)?;
            pos = c.next;
            match &c.kind {
                b"indx" => index = Some((c.start, c.end - c.start)),
                b"strh" => head = c.data(r, 4096)?,
                b"strf" => format = c.data(r, 65536)?,
                _ => {}
            }
        }
        ensure!(head.len() >= 36, "AVI stream header");
        Ok(Track {
            index,
            kind: head[..4].try_into()?,
            handler: head[4..8].try_into()?,
            scale: u32_at(&head, 20),
            rate: u32_at(&head, 24),
            start: u32_at(&head, 28),
            length: u32_at(&head, 32),
            format,
        })
    }
    pub fn metadata(&self) -> VideoMetadata {
        let t = &self.tracks[self.video];
        let frame_ms = 1000. * f64::from(t.scale) / f64::from(t.rate);
        VideoMetadata {
            size: self.size,
            duration_ms: (t.length != 0)
                .then(|| (frame_ms * (f64::from(t.start) + f64::from(t.length))).round() as u64),
            frame_ms: Some(frame_ms),
        }
    }
    pub fn audio_streams(&self) -> usize {
        self.tracks.iter().filter(|t| t.kind == *b"auds").count()
    }

    /// Audio ordinals count only auds streams, regardless of stream order.
    pub fn select_audio(&mut self, ordinal: usize) -> Result<()> {
        let (index, t) = self
            .tracks
            .iter()
            .enumerate()
            .filter(|(_, t)| t.kind == *b"auds")
            .nth(ordinal)
            .context("AVI audio stream index")?;
        audio::Format::parse(&t.format)?;
        self.audio = Some(index);
        self.reset_cursor();
        Ok(())
    }

    fn reset_cursor(&mut self) {
        self.pos = self.movi.0;
        self.limits.clear();
        self.limits.push((self.movi.1, self.movi.2));
        self.continuation = 0;
        self.decoder = None;
        self.packets = 0;
    }

    /// Skip from the first decoded picture to a keyframe at or before the
    /// requested relative time. Leave the sequential cursor intact for
    /// missing/broken indexes, palette history and reordered or packed VOPs.
    pub fn skip_to_keyframe(
        &mut self,
        ms: u64,
        mut cancelled: impl FnMut() -> bool,
    ) -> Result<bool> {
        if ms == 0
            || self.continuation != 0
            || self.packets != 1
            || matches!(
                self.codec,
                Codec::Mpeg4 | Codec::Cinepak | Codec::Wvc1 | Codec::Rle4 | Codec::Rle8
            )
        {
            return Ok(false);
        }
        let t = &self.tracks[self.video];
        let target = (u128::from(ms) * u128::from(t.rate) / (1000 * u128::from(t.scale)))
            .min(u128::from(u32::MAX)) as u32;
        if target == 0 {
            return Ok(false);
        }
        let (first, end, mut pos, limit) = self.movi;
        let stream = [
            (self.video / 10) as u8 + b'0',
            (self.video % 10) as u8 + b'0',
        ];
        if matches!(self.codec, Codec::Dib | Codec::Video1)
            && u16::from_le_bytes(t.format[14..16].try_into()?) <= 8
        {
            return Ok(false);
        }
        if let Some(index) = t.index {
            if cancelled() {
                return Ok(false);
            }
            // Index errors do not invalidate the underlying media. Both
            // fallback paths issue absolute reads at their logical cursor.
            if self.seek_odml(index, target, stream, &mut cancelled).unwrap_or(false) {
                return Ok(true);
            }
        }
        for _ in 0..256 {
            if pos >= limit || cancelled() {
                return Ok(false);
            }
            let Ok(c) = Chunk::read(&mut self.reader, pos, limit) else {
                return Ok(false);
            };
            pos = c.next;
            if c.kind != *b"idx1" {
                continue;
            }
            let length = c.end - c.start;
            if length % 16 != 0 || length > 64 << 20 {
                return Ok(false);
            }
            let mut selected = None;
            let mut n = 0;
            let mut left = length;
            let mut buf = [0u8; 16384];
            'pages: while left != 0 {
                if cancelled() {
                    return Ok(false);
                }
                let page = left.min(buf.len() as u64) as usize;
                self.reader.read_exact(&mut buf[..page])?;
                left -= page as u64;
                for e in buf[..page].chunks_exact(16) {
                    if &e[..4] == b"rec " {
                        return Ok(false);
                    }
                    if e[..2] != stream {
                        continue;
                    }
                    if &e[2..4] == b"pc" {
                        return Ok(false);
                    }
                    if !matches!(&e[2..4], b"dc" | b"db") {
                        continue;
                    }
                    let size = u32_at(e, 12);
                    if size != 0
                        && (u32_at(e, 4) & 16 != 0
                            || matches!(
                                self.codec,
                                Codec::Dib
                                    | Codec::Mjpeg
                                    | Codec::Packed(_)
                                    | Codec::I420
                                    | Codec::Yv12
                            ))
                    {
                        selected = Some((n, u64::from(u32_at(e, 8)), size, [e[2], e[3]]));
                    }
                    if n == target {
                        break 'pages;
                    }
                    n += 1;
                }
            }
            let Some((slot, offset, size, kind)) = selected else {
                return Ok(false);
            };
            if slot == 0 {
                return Ok(false);
            }
            for base in [first - 4, 0, first] {
                let Some(at) = base
                    .checked_add(offset)
                    .filter(|&p| p >= self.pos && p < end)
                else {
                    continue;
                };
                if let Ok(actual) = Chunk::read(&mut self.reader, at, end)
                    && actual.kind[..2] == stream
                    && actual.kind[2..] == kind
                    && actual.end - actual.start == u64::from(size)
                {
                    self.reset_cursor();
                    self.pos = at;
                    self.packets = slot.into();
                    return Ok(true);
                }
            }
            return Ok(false);
        }
        Ok(false)
    }
    pub fn has_audio(&self) -> bool {
        self.audio.is_some()
    }
    /// WAVE format of the first audio track, if supported.
    pub fn audio_codec(&self) -> Option<&'static str> {
        audio::Format::parse(&self.tracks[self.audio?].format)
            .ok()
            .map(|f| f.name())
    }
    /// Video decoder selected from the AVI stream format at open.
    pub fn codec(&self) -> Result<&'static str> {
        Ok(self.codec.name())
    }
    fn packet(
        &mut self,
        stream: usize,
        suffixes: &[[u8; 2]],
        cancelled: &mut impl FnMut() -> bool,
    ) -> Result<Option<Chunk>> {
        loop {
            if self.limits.is_empty() {
                let Some(&(start, end)) = self.continuations.get(self.continuation) else {
                    return Ok(None);
                };
                self.continuation += 1;
                self.pos = start;
                self.limits.push((end, end));
            }
            let &(end, next) = self.limits.last().unwrap();
            if cancelled() {
                return Ok(None);
            }
            if self.pos == end {
                self.limits.pop();
                self.pos = next;
                continue;
            }
            let c = Chunk::read(&mut self.reader, self.pos, end)?;
            self.pos = c.next;
            if c.kind == *b"LIST" && c.list_type(&mut self.reader)? == *b"rec " {
                ensure!(self.limits.len() < 8, "AVI record nesting");
                self.limits.push((c.end, c.next));
                self.pos = c.start + 4;
                continue;
            }
            if c.kind[..2] == [(stream / 10) as u8 + b'0', (stream % 10) as u8 + b'0']
                && suffixes.iter().any(|s| c.kind[2..] == *s)
            {
                return Ok(Some(c));
            }
        }
    }

    pub fn next_picture(
        &mut self,
        mut cancelled: impl FnMut() -> bool,
    ) -> Result<Option<VideoFrame>> {
        if cancelled() {
            return Ok(None);
        }
        if self.decoder.is_none() {
            self.decoder = Some(Pictures::new(
                self.codec,
                &self.tracks[self.video].format,
                self.size,
            )?);
        }
        let [width, height] = self.size;
        while !cancelled() {
            if let Some(Pictures::Mpeg4(decoder)) = &mut self.decoder
                && let Some((slot, rgba)) = decoder.take()?
            {
                return Ok(Some(VideoFrame {
                    pts_ms: self.tracks[self.video].pts(slot)?,
                    width,
                    height,
                    rgba,
                }));
            }
            let Some(c) = self.packet(self.video, &[*b"dc", *b"db", *b"pc"], &mut cancelled)?
            else {
                if !cancelled()
                    && let Some(Pictures::Mpeg4(decoder)) = &mut self.decoder
                    && decoder.finish()?
                {
                    continue;
                }
                break;
            };
            let decoder = self.decoder.as_mut().unwrap();
            if &c.kind[2..] == b"pc" {
                let Pictures::Bitmap(bitmap) = decoder else {
                    anyhow::bail!("palette change on non-bitmap AVI")
                };
                bitmap.palette_change(&c.data(&mut self.reader, 1028)?)?;
                continue;
            }
            let bytes = c.data(&mut self.reader, 64 << 20)?;
            if let Pictures::Mpeg4(visual) = decoder {
                if visual.push(&bytes, self.packets)? {
                    self.packets += 1;
                }
                continue;
            }
            let pts_ms = self.tracks[self.video].pts(self.packets)?;
            self.packets += 1;
            if !bytes.is_empty()
                && let Some(rgba) = decoder.decode(bytes, self.size, pts_ms)?
            {
                return Ok(Some(VideoFrame {
                    pts_ms,
                    width,
                    height,
                    rgba,
                }));
            }
        }
        Ok(None)
    }

    pub fn pcm(
        &mut self,
        mut cancelled: impl FnMut() -> bool,
        mut publish: impl FnMut(i64, u32, u16, Vec<i16>) -> Result<bool>,
    ) -> Result<()> {
        let Some(index) = self.audio else {
            return Ok(());
        };
        let t = &self.tracks[index];
        let mut decoder = audio::Audio::new(&t.format)?;
        let start = if t.rate == 0 {
            0
        } else {
            u128::from(t.start) * u128::from(t.scale) * 1000 / u128::from(t.rate)
        };
        let mut samples = 0u128;
        let mut emit = |rate, channels, pcm: Vec<i16>| {
            let pts = i64::try_from(start + samples * 1000 / u128::from(rate))?;
            samples += (pcm.len() / usize::from(channels)) as u128;
            publish(pts, rate, channels, pcm)
        };
        while let Some(chunk) = self.packet(index, &[*b"wb"], &mut cancelled)? {
            let bytes = chunk.data(&mut self.reader, 32 << 20)?;
            if !decoder.push(&bytes, &mut cancelled, &mut emit)? {
                return Ok(());
            }
        }
        if !cancelled() {
            decoder.finish(&mut emit)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod sector_tests {
    use super::avix;
    use std::io::Cursor;

    #[test]
    fn padding_is_limited_to_the_final_partial_sector() {
        let mut file = Cursor::new(vec![0xab; 1024]);
        assert!(avix(&mut file, 524, 1024, &mut 0).unwrap().is_empty());
        assert!(avix(&mut file, 524, 1023, &mut 0).is_err());
        assert!(avix(&mut file, 512, 1024, &mut 0).is_err());
        file.get_mut()[524..528].copy_from_slice(b"RIFF");
        assert!(avix(&mut file, 524, 1024, &mut 0).is_err());
    }

    #[test]
    fn real_avix_inside_the_last_sector_still_contributes_a_list() {
        let mut file = Cursor::new(vec![0; 512]);
        file.get_mut()[128..152]
            .copy_from_slice(b"RIFF\x10\0\0\0AVIXLIST\x04\0\0\0movi");
        assert_eq!(avix(&mut file, 128, 512, &mut 0).unwrap(), [(152, 152)]);
    }
}
