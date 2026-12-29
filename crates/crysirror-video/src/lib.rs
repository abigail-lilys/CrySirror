// SPDX-License-Identifier: MPL-2.0
//! Engine video service (ADR 0020): one frame API over the decoders vendored
//! with siglus_rs: Siglus OMV and plain Ogg/Theora, MPEG-1/2 program and
//! elementary streams, RIFF/AVI, ASF/WMV (WMV2, WMV3, VC-1), WebM/VP8/VP9, and FLV/Sorenson Spark. Frames are RGBA8 with
//! presentation times. The crate never opens a window, GPU or audio device;
//! renderers upload frames as textures and audio is handed to the mixer.
#![forbid(unsafe_code)]
pub mod amv;
pub mod avi;
pub mod avi_writer;
pub mod wmv_writer;
pub mod cmv;
pub mod mgv;
pub mod imoavi;
pub mod isobmff;
pub mod mpeg;
pub mod mpeg_probe;
pub mod omv;
pub mod asf;
pub mod theora;
pub mod webm;
pub mod flv;
mod i420;
use anyhow::{Context, Result, bail, ensure};
use std::io::{Cursor, Read, Seek, SeekFrom};

/// Upper bound on accepted encoded input (whole-file decoding).
pub const MAX_VIDEO_BYTES: usize = 1 << 30;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Container {
    /// Siglus OMV: header + embedded Ogg/Theora (optional alpha rows).
    Omv,
    Ogg,
    Mpeg,
    Asf,
    Mp4,
    /// KiriKiri AlphaMovie (AJPM): JPEG-like intra/delta frames with alpha.
    Amv,
    /// Video-for-Windows RIFF/AVI. The shared stream reader selects the video codec.
    Avi,
    /// IMOAVI100: indexed Motion-JPEG/raw pictures with native redirects.
    ImoAvi,
    /// Purple Software CMV3/5/6/7/8/9 movie container.
    Cmv,
    /// WebM with VP8 or VP9, including LUCA MVT-wrapped WebM.
    WebM,
    /// Flash Video (FLV v1, Sorenson Spark video).
    Flv,
}

#[derive(Clone, Debug, PartialEq)]
pub struct VideoInfo {
    pub container: Container,
    pub width: u32,
    pub height: u32,
    /// Frames per second when the stream declares it.
    pub fps: Option<f64>,
}

/// Validated stream-header facts published before the first decoded picture.
/// No playback clock, VM state or device resource is held here.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct VideoMetadata {
    pub size: [u32; 2],
    /// Unknown duration stays None; packet/page hints are never frame counts.
    pub duration_ms: Option<u64>,
    pub frame_ms: Option<f64>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Frame {
    pub pts_ms: u64,
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

pub trait VideoStream: Send {
    fn info(&self) -> &VideoInfo;
    /// Next frame in presentation order, `None` at the end.
    fn next_frame(&mut self) -> Result<Option<Frame>>;
    /// Restart from the first frame.
    fn rewind(&mut self) -> Result<()>;
}

/// Identify the container from its leading bytes; unknown data fails.
pub fn sniff(bytes: &[u8]) -> Result<Container> {
    const ASF: [u8; 16] = [
        0x30, 0x26, 0xB2, 0x75, 0x8E, 0x66, 0xCF, 0x11, 0xA6, 0xD9, 0x00, 0xAA, 0x00, 0x62, 0xCE,
        0x6C,
    ];
    if bytes.starts_with(b"IMOAVI\0\0") {
        return Ok(Container::ImoAvi);
    }
    if webm::matches_header(bytes) {
        return Ok(Container::WebM);
    }
    if bytes.starts_with(b"FLV") {
        return Ok(Container::Flv);
    }
    if isobmff::is_mp4(bytes) {
        return Ok(Container::Mp4);
    }
    if matches!(bytes.get(..4), Some(b"CMV3" | b"CMV5" | b"CMV6" | b"CMV7" | b"CMV8" | b"CMV9")) {
        return Ok(Container::Cmv);
    }
    if bytes.starts_with(b"OggS") {
        return Ok(Container::Ogg);
    }
    if bytes.starts_with(b"AJPM") {
        return Ok(Container::Amv);
    }
    if avi::is_avi(bytes) {
        return Ok(Container::Avi);
    }
    if bytes.starts_with(&ASF) {
        return Ok(Container::Asf);
    }
    if bytes.len() >= 4 && bytes[..3] == [0, 0, 1] && matches!(bytes[3], 0xBA | 0xB3) {
        return Ok(Container::Mpeg);
    }
    // OMV: little-endian header size ≥ 0x58 followed later by an Ogg page.
    if bytes.len() >= 0x58 {
        let size = u32::from_le_bytes(bytes[..4].try_into().unwrap()) as usize;
        if (0x58..=0x10000).contains(&size) && bytes.get(size..size + 4) == Some(b"OggS") {
            return Ok(Container::Omv);
        }
    }
    bail!("unrecognized video container")
}

pub fn open(bytes: Vec<u8>) -> Result<Box<dyn VideoStream>> {
    ensure!(bytes.len() <= MAX_VIDEO_BYTES, "video exceeds 1 GiB");
    Ok(match sniff(&bytes)? {
        Container::Omv => Box::new(TheoraStream::omv(bytes)?),
        Container::Ogg => Box::new(TheoraStream::ogg(bytes)?),
        Container::Mpeg => Box::new(MpegStream::new(bytes)?),
        Container::Asf => Box::new(AsfStream::new(bytes)?),
        Container::Mp4 => Box::new(isobmff::Mp4Stream::new(Cursor::new(bytes))?),
        Container::Amv => Box::new(AmvStream::new(bytes)?),
        Container::Avi => Box::new(avi::stream::MemoryMovie::new(bytes)?),
        Container::ImoAvi => Box::new(imoavi::Movie::new(Cursor::new(bytes))?),
        Container::Cmv => Box::new(cmv::Movie::new(Cursor::new(bytes))?),
        Container::Flv => Box::new(flv::FlvStream::new(Cursor::new(bytes), || false)?),
        Container::WebM => Box::new(webm::WebmStream::new(bytes)?),
    })
}

/// AlphaMovie (AJPM) through the adopted amv_decoder: packets are decoded in
/// file order onto the previous frame (delta frames), timed by index at the
/// header's frame duration. Frames carry the movie's own alpha.
struct AmvStream {
    bytes: std::sync::Arc<[u8]>,
    file: amv_decoder::AmvFile<Cursor<std::sync::Arc<[u8]>>>,
    decoder: amv_decoder::AmvDecoder,
    info: VideoInfo,
    index: u64,
    frame_ms: f64,
}
impl AmvStream {
    fn new(bytes: Vec<u8>) -> Result<Self> {
        let bytes: std::sync::Arc<[u8]> = bytes.into();
        let (file, decoder) = Self::open(&bytes)?;
        let h = &file.header;
        ensure!(
            (1..=8192).contains(&h.width) && (1..=8192).contains(&h.height),
            "AlphaMovie dimensions"
        );
        // The header's `fps_num / fps_den` is the frame *duration* in seconds
        // (xp3-brute's AMV encoder writes 1/30 for 30 fps).
        let fps = (h.fps_num > 0 && h.fps_den > 0).then(|| f64::from(h.fps_den) / f64::from(h.fps_num));
        Ok(Self {
            info: VideoInfo {
                container: Container::Amv,
                width: u32::from(h.width),
                height: u32::from(h.height),
                fps,
            },
            frame_ms: 1000. / fps.unwrap_or(30.),
            bytes,
            file,
            decoder,
            index: 0,
        })
    }
    fn open(
        bytes: &std::sync::Arc<[u8]>,
    ) -> Result<(amv_decoder::AmvFile<Cursor<std::sync::Arc<[u8]>>>, amv_decoder::AmvDecoder)> {
        let file = amv_decoder::AmvFile::from_reader(Cursor::new(bytes.clone())).context("AlphaMovie header")?;
        let decoder = amv_decoder::AmvDecoder::new(file.header.clone(), file.mode, file.qtables.clone())?;
        Ok((file, decoder))
    }
}
impl VideoStream for AmvStream {
    fn info(&self) -> &VideoInfo {
        &self.info
    }
    fn next_frame(&mut self) -> Result<Option<Frame>> {
        if self.index >= u64::from(self.file.header.frame_count) {
            return Ok(None);
        }
        let Some(packet) = self.file.iter_frames().read_next()? else {
            return Ok(None);
        };
        let frame = self.decoder.decode_packet(&packet)?;
        ensure!(
            frame.rgba.len() == self.info.width as usize * self.info.height as usize * 4,
            "AlphaMovie frame size"
        );
        let pts_ms = (self.index as f64 * self.frame_ms).round() as u64;
        self.index += 1;
        Ok(Some(Frame {
            pts_ms,
            width: self.info.width,
            height: self.info.height,
            rgba: frame.rgba,
        }))
    }
    fn rewind(&mut self) -> Result<()> {
        (self.file, self.decoder) = Self::open(&self.bytes)?;
        self.index = 0;
        Ok(())
    }
}

struct TheoraStream {
    file: siglus_omv_decoder::TheoraFile,
    info: VideoInfo,
    theora_type: u32,
    vinfo: siglus_omv_decoder::VideoInfo,
    packed: Vec<u8>,
    index: u64,
    frame_ms: f64,
}
impl TheoraStream {
    fn omv(bytes: Vec<u8>) -> Result<Self> {
        use crate::omv;
        let header = omv::header(&bytes)?;
        let ogg = omv::embedded_ogg(&bytes)?;
        let fps = (header.frame_time_us != 0).then(|| 1_000_000.0 / header.frame_time_us as f64);
        Self::open(
            ogg,
            Container::Omv,
            Some((header.display_width, header.display_height)),
            header.theora_type,
            fps,
        )
    }
    fn ogg(bytes: Vec<u8>) -> Result<Self> {
        // Plain Theora is the YUV variant (2) at Theora's picture size.
        Self::open(bytes, Container::Ogg, None, 2, None)
    }
    fn open(
        ogg: Vec<u8>,
        container: Container,
        display: Option<(u32, u32)>,
        theora_type: u32,
        fps: Option<f64>,
    ) -> Result<Self> {
        let file = siglus_omv_decoder::TheoraFile::open_from_memory(ogg).context("open Theora")?;
        let vinfo = file.info();
        let (width, height) =
            display.unwrap_or((vinfo.width.max(1) as u32, vinfo.height.max(1) as u32));
        ensure!(
            (1..=8192).contains(&width) && (1..=8192).contains(&height),
            "video dimensions"
        );
        let fps = fps.or((vinfo.fps > 0.).then_some(vinfo.fps));
        let packed =
            vec![0; crate::omv::packed_len(vinfo.frame_width, vinfo.frame_height, vinfo.fmt)?];
        Ok(Self {
            file,
            info: VideoInfo {
                container,
                width,
                height,
                fps,
            },
            theora_type,
            vinfo,
            packed,
            index: 0,
            frame_ms: 1000. / fps.unwrap_or(30.),
        })
    }
}
impl VideoStream for TheoraStream {
    fn info(&self) -> &VideoInfo {
        &self.info
    }
    fn next_frame(&mut self) -> Result<Option<Frame>> {
        if !self.file.read_video_frame(&mut self.packed)? {
            return Ok(None);
        }
        let v = &self.vinfo;
        let rgba = crate::omv::to_rgba(
            &self.packed,
            v.frame_width,
            v.frame_height,
            v.fmt,
            self.info.width as i32,
            self.info.height as i32,
            self.theora_type,
        )?;
        let pts_ms = (self.index as f64 * self.frame_ms).round() as u64;
        self.index += 1;
        Ok(Some(Frame {
            pts_ms,
            width: self.info.width,
            height: self.info.height,
            rgba,
        }))
    }
    fn rewind(&mut self) -> Result<()> {
        self.file.reset();
        self.index = 0;
        Ok(())
    }
}

/// Open a seekable MPEG input without allocating a whole-file copy. Uses
/// the same decode pipeline, timing and EOF behavior as the in-memory path.
pub fn open_mpeg_seekable<R: Read + Seek + Send + 'static>(mut input: R) -> Result<Box<dyn VideoStream>> {
    let len = input.seek(SeekFrom::End(0)).context("MPEG encoded length")?;
    ensure!((4..=MAX_VIDEO_BYTES as u64).contains(&len), "MPEG encoded stream size");
    input.rewind().context("MPEG start")?;
    let mut header = vec![0; (1 << 20).min(len) as usize];
    input.read_exact(&mut header).context("MPEG sequence header")?;
    ensure!(sniff(&header)? == Container::Mpeg, "not an MPEG stream");
    let fps = MpegStream::frame_rate(&header);
    input.rewind().context("MPEG rewind after header")?;
    let source = MpegInput::Reader { source: Box::new(input), len: len as usize, chunk: vec![0; MPEG_CHUNK] };
    Ok(Box::new(MpegStream::from_input(source, fps)?))
}

trait ReadSeekSend: Read + Seek + Send {}
impl<T: Read + Seek + Send> ReadSeekSend for T {}
enum MpegInput {
    Bytes(Vec<u8>),
    Reader { source: Box<dyn ReadSeekSend>, len: usize, chunk: Vec<u8> },
}
impl MpegInput {
    fn len(&self) -> usize {
        match self { Self::Bytes(bytes) => bytes.len(), Self::Reader { len, .. } => *len }
    }
    /// Sequential access only. Keep full-size storage reads even when a
    /// low bitrate stream packs dozens of pictures into a single read.
    fn remaining_chunk(&mut self, pos: usize) -> Result<&[u8]> {
        let offset = pos % MPEG_CHUNK;
        let base = pos - offset;
        let len = (self.len() - base).min(MPEG_CHUNK);
        match self {
            Self::Bytes(bytes) => Ok(&bytes[pos..base + len]),
            Self::Reader { source, chunk, .. } => {
                if offset == 0 {
                    source.read_exact(&mut chunk[..len]).context("MPEG encoded chunk")?;
                }
                Ok(&chunk[offset..len])
            }
        }
    }
    fn rewind(&mut self) -> Result<()> {
        if let Self::Reader { source, .. } = self {
            source.rewind().context("MPEG playback rewind")?;
        }
        Ok(())
    }
}

/// MPEG-1/2 program or elementary streams, decoded on demand. Frames are
/// timed by index at the sequence header's rate.
struct MpegStream {
    input: MpegInput,
    pos: usize,
    picture_prefix: Option<u32>,
    flushed: bool,
    pipe: na_mpeg2_decoder::av::MpegAvPipeline,
    queue: std::collections::VecDeque<na_mpeg2_decoder::av::MpegRgbaFrame>,
    index: u64,
    frame_ms: f64,
    info: VideoInfo,
}
const MPEG_CHUNK: usize = 256 << 10;

/// Include the delimiter. The decoder keeps the header until its payload
/// arrives. Carry the prefix across reads, including a split 00 00 01 00.
fn picture_packet(bytes: &[u8], prefix: &mut u32) -> usize {
    let mut word = *prefix;
    for (i, &byte) in bytes.iter().enumerate() {
        word = (word << 8) | u32::from(byte);
        if word == 0x0000_0100 {
            *prefix = word;
            return i + 1;
        }
    }
    *prefix = word;
    bytes.len()
}

impl MpegStream {
    fn frame_rate(header: &[u8]) -> Option<f64> {
        crate::mpeg_probe::find_sequence_header(header)
            .and_then(|h| crate::mpeg_probe::fps_from_frame_rate_code(h.frame_rate_code))
            .map(f64::from)
    }
    fn new(bytes: Vec<u8>) -> Result<Self> {
        let fps = Self::frame_rate(&bytes[..bytes.len().min(1 << 20)]);
        Self::from_input(MpegInput::Bytes(bytes), fps)
    }
    fn from_input(input: MpegInput, fps: Option<f64>) -> Result<Self> {
        let mut s = Self {
            input,
            pos: 0,
            picture_prefix: None,
            flushed: false,
            pipe: na_mpeg2_decoder::av::MpegAvPipeline::new(),
            queue: Default::default(),
            index: 0,
            frame_ms: 1000. / fps.unwrap_or(30.),
            info: VideoInfo { container: Container::Mpeg, width: 0, height: 0, fps },
        };
        ensure!(s.fill()?, "MPEG stream has no video frames");
        let first = s.queue.front().expect("filled");
        s.info.width = first.width;
        s.info.height = first.height;
        ensure!(
            (1..=8192).contains(&s.info.width) && (1..=8192).contains(&s.info.height),
            "video dimensions"
        );
        Ok(s)
    }
    /// Decode until a frame is queued; false at the end of the stream.
    fn fill(&mut self) -> Result<bool> {
        while self.queue.is_empty() {
            let queue = &mut self.queue;
            let mut collect = |ev| {
                if let na_mpeg2_decoder::av::MpegAvEvent::Video(f) = ev {
                    queue.push_back(f);
                }
            };
            if self.pos < self.input.len() {
                let bytes = self.input.remaining_chunk(self.pos)?;
                // Only elementary video has unframed picture start codes.
                // Leave program/transport packets and their timestamps intact.
                if self.pos == 0 {
                    self.picture_prefix = bytes.starts_with(&[0, 0, 1, 0xb3]).then_some(u32::MAX);
                }
                let size = match &mut self.picture_prefix {
                    Some(prefix) => picture_packet(bytes, prefix),
                    None => bytes.len(),
                };
                self.pipe
                    .push_with(&bytes[..size], None, &mut collect)
                    .map_err(|e| anyhow::anyhow!("MPEG decode: {e}"))?;
                self.pos += size;
            } else if !self.flushed {
                self.pipe.flush_with(&mut collect).map_err(|e| anyhow::anyhow!("MPEG flush: {e}"))?;
                self.flushed = true;
            } else {
                return Ok(false);
            }
        }
        Ok(true)
    }
}
impl VideoStream for MpegStream {
    fn info(&self) -> &VideoInfo {
        &self.info
    }
    fn next_frame(&mut self) -> Result<Option<Frame>> {
        if !self.fill()? {
            return Ok(None);
        }
        let f = self.queue.pop_front().expect("filled");
        let pts_ms = (self.index as f64 * self.frame_ms).round() as u64;
        self.index += 1;
        Ok(Some(Frame { pts_ms, width: f.width, height: f.height, rgba: f.rgba }))
    }
    fn rewind(&mut self) -> Result<()> {
        self.input.rewind()?;
        self.pos = 0;
        self.flushed = false;
        self.pipe = na_mpeg2_decoder::av::MpegAvPipeline::new();
        self.queue.clear();
        self.index = 0;
        // Preserve the old first-frame availability/dimension check.
        ensure!(self.fill()?, "MPEG stream has no video frames");
        let first = self.queue.front().expect("filled");
        ensure!((first.width, first.height) == (self.info.width, self.info.height), "MPEG dimensions changed on rewind");
        Ok(())
    }
}

struct AsfStream {
    bytes: std::sync::Arc<Vec<u8>>,
    dec: wmv_decoder::AsfWmv2Decoder<Cursor<SharedBytes>>,
    info: VideoInfo,
}
#[derive(Clone)]
struct SharedBytes(std::sync::Arc<Vec<u8>>);
impl AsRef<[u8]> for SharedBytes {
    fn as_ref(&self) -> &[u8] {
        &self.0
    }
}
impl AsfStream {
    fn new(bytes: Vec<u8>) -> Result<Self> {
        let bytes = std::sync::Arc::new(bytes);
        let dec = wmv_decoder::AsfWmv2Decoder::open(Cursor::new(SharedBytes(bytes.clone())))
            .map_err(|e| anyhow::anyhow!("open ASF: {e}"))?;
        let v = dec.video_stream_info();
        let info = VideoInfo {
            container: Container::Asf,
            width: v.width,
            height: v.height,
            fps: None,
        };
        ensure!(
            (1..=8192).contains(&info.width) && (1..=8192).contains(&info.height),
            "video dimensions"
        );
        Ok(Self { bytes, dec, info })
    }
}
impl VideoStream for AsfStream {
    fn info(&self) -> &VideoInfo {
        &self.info
    }
    fn next_frame(&mut self) -> Result<Option<Frame>> {
        let Some(f) = self
            .dec
            .next_frame()
            .map_err(|e| anyhow::anyhow!("WMV decode: {e}"))?
        else {
            return Ok(None);
        };
        let (w, h) = (f.frame.width, f.frame.height);
        Ok(Some(Frame {
            pts_ms: f.pts_ms as u64,
            width: w,
            height: h,
            rgba: wmv_decoder::yuv420p_to_rgba_scaled(&f.frame, w, h),
        }))
    }
    fn rewind(&mut self) -> Result<()> {
        *self = Self::new(self.bytes.as_ref().clone())?;
        Ok(())
    }
}

/// Time-driven playback: `advance` decodes up to the frame due at the current
/// time and keeps it as the presented frame.
pub struct Player {
    stream: Box<dyn VideoStream>,
    pub looping: bool,
    time_ms: f64,
    current: Option<Frame>,
    ordinal: Option<u64>,
    next: Option<Frame>,
    ended: bool,
    /// Bumped whenever the presented frame changes (texture upload key).
    pub revision: u64,
}
impl Player {
    pub fn new(stream: Box<dyn VideoStream>, looping: bool) -> Result<Self> {
        let mut p = Self {
            stream,
            looping,
            time_ms: 0.,
            current: None,
            ordinal: None,
            next: None,
            ended: false,
            revision: 0,
        };
        p.next = p.stream.next_frame()?;
        ensure!(p.next.is_some(), "video has no frames");
        p.advance(0.)?;
        Ok(p)
    }
    pub fn info(&self) -> &VideoInfo {
        self.stream.info()
    }
    pub fn time_ms(&self) -> f64 {
        self.time_ms
    }
    pub fn ended(&self) -> bool {
        self.ended
    }
    pub fn frame(&self) -> Option<&Frame> {
        self.current.as_ref()
    }
    /// Zero-based ordinal of the presented picture, even without nominal FPS.
    pub fn frame_index(&self) -> Option<u64> {
        self.ordinal
    }

    fn restart(&mut self) -> Result<()> {
        self.stream.rewind()?;
        let first = self.stream.next_frame()?.context("video empty after rewind")?;
        self.next = Some(first);
        self.current = None;
        self.ordinal = None;
        self.time_ms = 0.;
        self.ended = false;
        self.revision = self.revision.wrapping_add(1);
        Ok(())
    }

    /// Decode to a picture ordinal without approximating VFR timestamps.
    /// An index beyond EOF stops on the last available picture.
    pub fn seek_frame(&mut self, target: u64) -> Result<()> {
        if self.ordinal.is_some_and(|i| i > target) {
            self.restart()?;
        }
        while self.ordinal.is_none_or(|i| i < target) {
            let Some(frame) = self.next.take() else {
                self.ended = !self.looping;
                break;
            };
            self.time_ms = frame.pts_ms as f64;
            self.present(frame)?;
        }
        if self.ordinal == Some(target) {
            self.time_ms = self.current.as_ref().unwrap().pts_ms as f64;
            self.ended = false;
        }
        Ok(())
    }

    fn present(&mut self, frame: Frame) -> Result<()> {
        self.ordinal = Some(self.ordinal.map_or(0, |i| i + 1));
        self.current = Some(frame);
        self.revision = self.revision.wrapping_add(1);
        self.next = self.stream.next_frame()?;
        Ok(())
    }

    /// Seek to an absolute presentation time. Streams without a native
    /// index decode forward from the start for a backward seek. Do not
    /// replay a looping stream indefinitely when seeking beyond its end.
    pub fn seek_ms(&mut self, target: f64) -> Result<()> {
        ensure!(target.is_finite() && target >= 0., "invalid video seek");
        if target < self.time_ms || self.ended {
            self.restart()?;
        }
        let looping = std::mem::replace(&mut self.looping, false);
        let advanced = self.advance(target - self.time_ms);
        self.looping = looping;
        if looping && self.ended {
            self.time_ms = self.current.as_ref().map_or(0., |f| f.pts_ms as f64);
            self.ended = false;
        }
        advanced
    }
    pub fn advance(&mut self, dt_ms: f64) -> Result<()> {
        ensure!(dt_ms.is_finite() && dt_ms >= 0., "invalid video time step");
        if self.ended {
            return Ok(());
        }
        self.time_ms += dt_ms;
        loop {
            match self.next.take() {
                Some(f) if (f.pts_ms as f64) <= self.time_ms => {
                    self.present(f)?;
                }
                Some(f) => {
                    self.next = Some(f);
                    return Ok(());
                }
                None if self.looping => {
                    let duration = self.current.as_ref().map_or(0., |c| c.pts_ms as f64) + 1.;
                    self.stream.rewind()?;
                    self.ordinal = None;
                    self.time_ms = (self.time_ms - duration).max(0.);
                    self.next = self.stream.next_frame()?;
                    if self.next.is_none() {
                        self.ended = true;
                        return Ok(());
                    }
                }
                None => {
                    self.ended = true;
                    return Ok(());
                }
            }
        }
    }
}

#[cfg(test)]
mod streaming_mpeg_tests {
    use super::*;
    use std::io;
    use std::sync::{Arc, Mutex};

    #[test]
    fn seekable_mpeg_refuses_wrong_container_or_size_before_decode() {
        assert!(open_mpeg_seekable(Cursor::new(b"OggSnot-mpeg")).is_err());
        assert!(open_mpeg_seekable(Cursor::new([])).is_err());
        struct Oversize;
        impl Read for Oversize {
            fn read(&mut self, _: &mut [u8]) -> io::Result<usize> { panic!("oversize source was read") }
        }
        impl Seek for Oversize {
            fn seek(&mut self, _: SeekFrom) -> io::Result<u64> { Ok(MAX_VIDEO_BYTES as u64 + 1) }
        }
        assert!(open_mpeg_seekable(Oversize).is_err());
    }

    #[test]
    fn mpeg_matrix_follows_the_picture_across_sequence_changes() -> Result<()> {
        // Synthetic 16x16 DC-only MPEG-2 picture, YCbCr (62, 102, 239).
        // The first I picture is held until the second sequence arrives.
        let picture = [
            0,0,1,0xb3,1,0,0x10,0x13,0xff,0xff,0xe0,0x18,
            0,0,1,0xb5,0x14,0x8a,0,1,0,0,
            0,0,1,0xb5,0x2b,2,2,1,0,0x42,0,0x80,
            0,0,1,0xb8,0,8,0,0x40,0,0,1,0,0,0x0f,0xff,0xf8,
            0,0,1,0xb5,0x8f,0xff,0xf3,0x41,0x80,
            0,0,1,1,0x13,0xf9,0xed,0x29,0x4b,0xc5,0xbf,0x6f,0x80,
        ];
        let mut bytes = picture.to_vec();
        bytes.extend_from_slice(&picture[..22]);
        bytes.extend_from_slice(&picture[34..]); // no colour description
        let mut explicit_601 = picture;
        explicit_601[29] = 6;
        bytes.extend_from_slice(&explicit_601);
        bytes.extend_from_slice(&[0, 0, 1, 0xb7]);
        let mut stream = MpegStream::new(bytes)?;
        let first = stream.next_frame()?.context("709")?;
        let second = stream.next_frame()?.context("unspecified")?;
        let third = stream.next_frame()?.context("601")?;
        assert_eq!(&first.rgba[..4], &[253, 0, 0, 255]);
        assert_eq!(&second.rgba[..4], &[231, 0, 1, 255]);
        assert_eq!(second.rgba, third.rgba);
        stream.rewind()?;
        assert_eq!(stream.next_frame()?, Some(first));
        Ok(())
    }

    #[test]
    fn picture_boundaries_survive_all_read_splits() {
        let bytes = [0, 0, 1, 0xb3, 7, 0, 0, 1, 0, 5, 0, 0, 1, 1, 42, 0, 0, 1, 0, 9];
        for split in 1..bytes.len() {
            let mut prefix = u32::MAX;
            let mut ends = vec![];
            let mut pos = 0;
            for mut block in bytes.chunks(split) {
                while !block.is_empty() {
                    let n = picture_packet(block, &mut prefix);
                    pos += n;
                    if prefix == 0x100 { ends.push(pos); }
                    block = &block[n..];
                }
            }
            assert_eq!(ends, [9, 19]);
        }
    }

    #[test]
    #[ignore = "requires a short local MPEG elementary stream"]
    fn elementary_picture_pacing_matches_bulk_decode() -> Result<()> {
        let path = std::env::var("CRYSIRROR_SHORT_M2V")?;
        let bytes = std::fs::read(path)?;
        let mut bulk = na_mpeg2_decoder::av::MpegAvPipeline::new();
        let mut streamed = MpegStream::new(bytes.clone())?;
        let mut count = 0;
        let mut check = |event| {
            if let na_mpeg2_decoder::av::MpegAvEvent::Video(expected) = event {
                let f = streamed.next_frame().unwrap().unwrap();
                assert_eq!(f.pts_ms, (count as f64 * streamed.frame_ms).round() as u64);
                assert_eq!((f.width, f.height), (expected.width, expected.height));
                assert!(f.rgba == expected.rgba, "different pixels at frame {count}");
                assert!(streamed.queue.len() <= 2);
                count += 1;
            }
        };
        for chunk in bytes.chunks(MPEG_CHUNK) {
            bulk.push_with(chunk, None, &mut check).map_err(|e| anyhow::anyhow!("{e}"))?;
        }
        bulk.flush_with(&mut check).map_err(|e| anyhow::anyhow!("{e}"))?;
        assert!(streamed.next_frame()?.is_none());
        assert!(count > 1);
        eprintln!("matched {count} pictures");
        Ok(())
    }

    struct Counted<R>(R, Arc<Mutex<(usize, usize)>>);
    impl<R: Read> Read for Counted<R> {
        fn read(&mut self, into: &mut [u8]) -> io::Result<usize> {
            let n = self.0.read(into)?;
            let mut counter = self.1.lock().unwrap();
            counter.0 += n;
            counter.1 = counter.1.max(into.len());
            Ok(n)
        }
    }
    impl<R: Seek> Seek for Counted<R> {
        fn seek(&mut self, to: SeekFrom) -> io::Result<u64> { self.0.seek(to) }
    }

    #[test]
    #[ignore = "requires an explicitly authorized local retail fixture"]
    fn installed_large_story_movie_matches_first_frames_timing_and_rewind() -> Result<()> {
        let path = std::env::var_os("CRYSIRROR_SWITCH_M2V").context("owner-provided M2V path")?;
        let file = std::fs::File::open(&path)?;
        let len = file.metadata()?.len();
        ensure!(len > 64 << 20 && len < MAX_VIDEO_BYTES as u64, "expected console oversized story M2V");
        let counter = Arc::new(Mutex::new((0, 0)));
        let mut streamed = open_mpeg_seekable(Counted(file, counter.clone()))?;
        let mut old_memory = open(std::fs::read(path)?)?;
        assert_eq!(streamed.info(), old_memory.info());
        let initial = old_memory.next_frame()?.context("first picture")?;
        assert_eq!(streamed.next_frame()?.context("streamed first picture")?, initial);
        for _ in 1..12 {
            assert_eq!(streamed.next_frame()?, old_memory.next_frame()?);
        }
        streamed.rewind()?;
        assert_eq!(streamed.next_frame()?.context("rewound first picture")?, initial);
        let (bytes, biggest) = *counter.lock().unwrap();
        assert!(bytes < 8 << 20 && biggest == 1 << 20, "{bytes} cumulative, {biggest} largest read");
        eprintln!("installed M2V: {len} encoded bytes, frames 0–11 exact, rewind exact, {bytes} bytes read total, {biggest}-byte largest read, {}x{}", initial.width, initial.height);
        Ok(())
    }
}
