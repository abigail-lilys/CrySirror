// Copyright (c) 2026 CrySirror contributors.
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. A copy is available at https://mozilla.org/MPL/2.0/.
//! The sound track of a movie container: WebM/Matroska (Vorbis or Opus) and
//! MP4 (AAC), demuxed by Symphonia and decoded with the shared codec registry
//! ([`crate::opus::codecs`]). The first audio track is decoded in order;
//! each decoded packet is published at its presentation time (the track's
//! time base, Opus pre-skip removed) as interleaved f32 samples.
use crate::decoder::AssetMedia;
use anyhow::{Context, Result, bail, ensure};
use crysirror_core::service::AssetReader;
use std::sync::Arc;
use symphonia::core::{
    audio::SampleBuffer,
    codecs::{CODEC_TYPE_NULL, CODEC_TYPE_OPUS, DecoderOptions},
    errors::Error,
    formats::{FormatOptions, FormatReader},
    io::MediaSourceStream,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Container {
    /// WebM or Matroska (EBML).
    Matroska,
    /// ISO base media (MP4/MOV).
    Mp4,
}

/// One decoded packet of the sound track.
pub struct Chunk {
    pub pts_ms: i64,
    pub sample_rate: u32,
    pub channels: u16,
    /// Interleaved samples.
    pub samples: Vec<f32>,
}

fn open(reader: Arc<dyn AssetReader>, container: Container) -> Result<Box<dyn FormatReader>> {
    let stream = MediaSourceStream::new(Box::new(AssetMedia(crysirror_io::AssetIo::new(reader)?)), Default::default());
    let options = FormatOptions { enable_gapless: false, ..Default::default() };
    Ok(match container {
        Container::Matroska => Box::new(symphonia::default::formats::MkvReader::try_new(stream, &options).context("open Matroska audio demuxer")?),
        Container::Mp4 => Box::new(symphonia::default::formats::IsoMp4Reader::try_new(stream, &options).context("open MP4 audio demuxer")?),
    })
}

/// Whether the container has an audio track (one with a sample rate).
pub fn has_audio(reader: Arc<dyn AssetReader>, container: Container) -> Result<bool> {
    let format = open(reader, container)?;
    Ok(format.tracks().iter().any(|t| t.codec_params.codec != CODEC_TYPE_NULL && t.codec_params.sample_rate.is_some()))
}

/// Decode the first audio track. Returns false without publishing when the
/// container has none; an audio track whose codec is not supported is an
/// error. `publish` returning false stops decoding.
pub fn decode(
    reader: Arc<dyn AssetReader>,
    container: Container,
    mut cancelled: impl FnMut() -> bool,
    mut publish: impl FnMut(Chunk) -> Result<bool>,
) -> Result<bool> {
    let mut format = open(reader, container)?;
    let Some(track) = format
        .tracks()
        .iter()
        .find(|t| t.codec_params.codec != CODEC_TYPE_NULL && t.codec_params.sample_rate.is_some())
        .cloned()
    else {
        return Ok(false);
    };
    let params = &track.codec_params;
    let rate = params.sample_rate.context("movie audio sample rate")?;
    ensure!((8000..=192_000).contains(&rate), "movie audio sample rate {rate}");
    let mut decoder = crate::opus::codecs()
        .make(params, &DecoderOptions::default())
        .with_context(|| format!("movie audio codec {:?}", params.codec))?;
    // Opus starts with the encoder's pre-skip (OpusHead bytes 10..12, 48 kHz
    // samples), which players discard.
    let mut skip = match (params.codec == CODEC_TYPE_OPUS, params.extra_data.as_deref()) {
        (true, Some(head)) if head.len() >= 12 && &head[..8] == b"OpusHead" => u64::from(u16::from_le_bytes([head[10], head[11]])),
        _ => 0,
    };
    let time_base = params.time_base;
    let mut buffer: Option<SampleBuffer<f32>> = None;
    loop {
        if cancelled() {
            break;
        }
        let packet = match format.next_packet() {
            Ok(p) => p,
            Err(Error::IoError(e)) if e.kind() == std::io::ErrorKind::UnexpectedEof => break,
            Err(e) => return Err(e).context("read movie audio packet"),
        };
        if packet.track_id() != track.id {
            continue;
        }
        let decoded = match decoder.decode(&packet) {
            Ok(d) => d,
            Err(Error::DecodeError(e)) => bail!("decode movie audio packet at {}: {e}", packet.ts()),
            Err(e) => return Err(e).context("decode movie audio packet"),
        };
        let spec = *decoded.spec();
        let channels = spec.channels.count();
        ensure!((1..=8).contains(&channels), "movie audio channel count {channels}");
        let frames = decoded.frames();
        if frames == 0 {
            continue;
        }
        let buf = match &mut buffer {
            Some(b) if b.capacity() >= frames * channels => b,
            _ => buffer.insert(SampleBuffer::new(decoded.capacity() as u64, spec)),
        };
        buf.copy_interleaved_ref(decoded);
        let mut samples = buf.samples();
        let mut pts_ms = match time_base {
            Some(tb) => {
                let t = tb.calc_time(packet.ts());
                t.seconds as f64 * 1000. + t.frac * 1000.
            }
            None => packet.ts() as f64 * 1000. / f64::from(rate),
        };
        if skip > 0 {
            let drop = skip.min(frames as u64);
            skip -= drop;
            pts_ms += drop as f64 * 1000. / f64::from(spec.rate);
            samples = &samples[drop as usize * channels..];
            if samples.is_empty() {
                continue;
            }
        }
        let pts_ms = pts_ms as i64;
        if !publish(Chunk { pts_ms, sample_rate: spec.rate, channels: channels as u16, samples: samples.to_vec() })? {
            break;
        }
    }
    Ok(true)
}

/// Decode ordinary FLV v1 MP3 or AAC sound tags through the shared codec registry.
pub fn decode_flv(
    reader: impl std::io::Read + std::io::Seek,
    mut cancelled: impl FnMut() -> bool,
    mut publish: impl FnMut(Chunk) -> Result<bool>,
) -> Result<bool> {
    use symphonia::core::{
        codecs::{CODEC_TYPE_AAC, CODEC_TYPE_MP3, CodecParameters},
        formats::Packet,
    };
    let mut demux = crysirror_io::flv::Demux::new(reader)?;
    if !demux.has_audio { return Ok(false); }
    let mut decoder = None;
    let mut format = None;
    let mut config: Option<Vec<u8>> = None;
    let mut last = None;
    let mut found = false;
    while let Some(packet) = demux.next_audio(&mut cancelled)? {
        let tag = packet.data[0] >> 4;
        ensure!(format.is_none_or(|previous| previous == tag), "FLV audio codec changed");
        format = Some(tag);
        ensure!(last.is_none_or(|previous| previous <= packet.timestamp_ms), "FLV audio timestamps moved backwards");
        last = Some(packet.timestamp_ms);
        let bytes = match tag {
            2 | 14 => &packet.data[1..],
            10 => match packet.data.get(1) {
                Some(0) => {
                    let bytes = &packet.data[2..];
                    ensure!((2..=64).contains(&bytes.len()), "FLV AAC configuration size");
                    ensure!(config.as_deref().is_none_or(|previous| previous == bytes),
                        "FLV AAC configuration changed");
                    if config.is_none() { config = Some(bytes.to_vec()); }
                    continue;
                }
                Some(1) => {
                    ensure!(config.is_some(), "FLV AAC packet before configuration");
                    &packet.data[2..]
                }
                _ => bail!("invalid FLV AAC packet type"),
            },
            _ => bail!("unsupported FLV audio codec {tag}"),
        };
        ensure!((1..=64 * 1024).contains(&bytes.len()), "FLV audio packet size");
        if decoder.is_none() {
            let mut params = CodecParameters::new();
            params.for_codec(if tag == 10 { CODEC_TYPE_AAC } else { CODEC_TYPE_MP3 });
            if let Some(config) = &config {
                params.with_extra_data(config.clone().into_boxed_slice());
            }
            decoder = Some(crate::opus::codecs().make(&params, &DecoderOptions::default())
                .context("open FLV audio decoder")?);
        }
        let packet = Packet::new_from_slice(0, u64::from(packet.timestamp_ms), 0, bytes);
        let decoded = decoder.as_mut().unwrap().decode(&packet).context("decode FLV sound tag")?;
        let spec = *decoded.spec();
        let channels = spec.channels.count();
        ensure!((1..=8).contains(&channels) && (8000..=192_000).contains(&spec.rate),
            "invalid decoded FLV sound format");
        if decoded.frames() == 0 { continue; }
        let mut samples = SampleBuffer::<f32>::new(decoded.frames() as u64, spec);
        samples.copy_interleaved_ref(decoded);
        found = true;
        if !publish(Chunk {
            pts_ms: i64::try_from(packet.ts())?,
            sample_rate: spec.rate,
            channels: channels as u16,
            samples: samples.samples().to_vec(),
        })? { break; }
    }
    Ok(found)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crysirror_core::service::MemoryAssetReader;
    fn decode_all(bytes: &[u8], container: Container) -> (Vec<Chunk>, bool) {
        let mut chunks = Vec::new();
        let reader: Arc<dyn AssetReader> = Arc::new(MemoryAssetReader(bytes.to_vec().into()));
        let found = decode(reader, container, || false, |c| { chunks.push(c); Ok(true) }).unwrap();
        (chunks, found)
    }
    #[test]
    fn flv_sound_tracks_decode_the_authored_tone() {
        for bytes in [
            include_bytes!("../../crysirror-video/tests/fixtures/flv1_mp3.flv").as_slice(),
            include_bytes!("../../crysirror-video/tests/fixtures/flv1_aac.flv").as_slice(),
        ] {
            let mut chunks = Vec::new();
            let found = decode_flv(std::io::Cursor::new(bytes), || false, |chunk| {
                chunks.push(chunk);
                Ok(true)
            }).unwrap();
            assert!(found);
            assert!(chunks.len() > 10);
            assert!(chunks.windows(2).all(|p| p[0].pts_ms < p[1].pts_ms));
            assert!(chunks.iter().all(|c| c.sample_rate == 44100 && c.channels == 1));
            assert!((pitch(&chunks) - 660.).abs() < 15.);
        }
    }

    /// Zero crossings of the left channel over the middle half, in Hz.
    fn pitch(chunks: &[Chunk]) -> f64 {
        let all: Vec<f32> = chunks.iter().flat_map(|c| c.samples.chunks_exact(c.channels as usize).map(|f| f[0])).collect();
        let left = &all[all.len() / 4..all.len() * 3 / 4];
        let crossings = left.windows(2).filter(|w| (w[0] < 0.) != (w[1] < 0.)).count();
        crossings as f64 / 2. / (left.len() as f64 / f64::from(chunks[0].sample_rate))
    }
    #[test]
    fn webm_vorbis_opus_and_mp4_aac_sound_tracks_decode() {
        let fixtures = concat!(env!("CARGO_MANIFEST_DIR"), "/../crysirror-video/tests/fixtures/");
        for (file, container, rate, hz) in [
            ("webm_vorbis.webm", Container::Matroska, 44_100, Some(440.)),
            ("webm_opus.webm", Container::Matroska, 48_000, Some(440.)),
            ("h264_aac.mp4", Container::Mp4, 0, None),
        ] {
            let bytes = std::fs::read(format!("{fixtures}{file}")).unwrap();
            assert!(has_audio(Arc::new(MemoryAssetReader(bytes.clone().into())), container).unwrap(), "{file}");
            let (chunks, found) = decode_all(&bytes, container);
            assert!(found && !chunks.is_empty(), "{file}");
            assert!(chunks.windows(2).all(|w| w[0].pts_ms <= w[1].pts_ms), "{file} timestamps");
            if rate != 0 {
                assert_eq!(chunks[0].sample_rate, rate, "{file}");
                let frames: usize = chunks.iter().map(|c| c.samples.len() / c.channels as usize).sum();
                let ms = frames as f64 * 1000. / f64::from(rate);
                assert!((ms - 500.).abs() < 40., "{file}: {ms} ms");
            }
            if let Some(hz) = hz {
                let got = pitch(&chunks);
                assert!((got - hz).abs() < 10., "{file}: {got} Hz");
            }
        }
        let video_only = std::fs::read(format!("{fixtures}testsrc_vp8.webm")).unwrap();
        assert!(!has_audio(Arc::new(MemoryAssetReader(video_only.clone().into())), Container::Matroska).unwrap());
        assert!(!decode_all(&video_only, Container::Matroska).1);
    }
}
