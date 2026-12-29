// SPDX-License-Identifier: MPL-2.0
//! WAVEFORMATEX and compressed audio packetization for AVI Media workers.
use anyhow::{Context, Result, bail, ensure};
use na_mpeg2_decoder::{Ac3AudioDecoder, MpaAudioDecoder};
use symphonia::core::{
    audio::{Channels, SampleBuffer},
    codecs::{
        CODEC_TYPE_AAC, CODEC_TYPE_ADPCM_IMA_WAV, CODEC_TYPE_ADPCM_MS, CODEC_TYPE_PCM_ALAW,
        CODEC_TYPE_PCM_MULAW, CODEC_TYPE_PCM_S16LE, CODEC_TYPE_PCM_U8, CodecParameters, Decoder,
        DecoderOptions,
    },
    formats::Packet,
};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Format {
    Pcm,
    Alaw,
    Mulaw,
    Ms,
    Ima,
    Mpa,
    Mp3,
    Ac3,
    Aac,
    Adts,
    Wma(u16),
}

fn word(b: &[u8], at: usize) -> u16 {
    u16::from_le_bytes([b[at], b[at + 1]])
}

impl Format {
    pub(super) fn parse(f: &[u8]) -> Result<Self> {
        ensure!(f.len() >= 16, "short AVI WAVEFORMAT");
        Ok(match word(f, 0) {
            1 => Self::Pcm,
            2 => Self::Ms,
            6 => Self::Alaw,
            7 => Self::Mulaw,
            0x11 => Self::Ima,
            0x50 => Self::Mpa,
            0x55 => Self::Mp3,
            0x2000 => Self::Ac3,
            0xff if f.len() < 18 || word(f, 16) == 0 => Self::Adts,
            0xff | 0x1601 => Self::Aac,
            tag @ 0x160..=0x163 => Self::Wma(tag),
            0x1600 => Self::Adts,
            tag => bail!("unsupported AVI audio format {tag:#06x}"),
        })
    }

    pub(super) fn name(self) -> &'static str {
        match self {
            Self::Pcm => "pcm",
            Self::Alaw => "pcm_alaw",
            Self::Mulaw => "pcm_mulaw",
            Self::Ms => "adpcm_ms",
            Self::Ima => "adpcm_ima_wav",
            Self::Mpa => "mpa",
            Self::Mp3 => "mp3",
            Self::Ac3 => "ac3",
            Self::Aac | Self::Adts => "aac",
            Self::Wma(0x160) => "wmav1",
            Self::Wma(0x161) => "wmav2",
            Self::Wma(0x162) => "wmapro",
            Self::Wma(_) => "wmalossless",
        }
    }
}

type Codec = Box<dyn Decoder>;

enum Engine {
    Mpa(Box<MpaAudioDecoder>),
    Ac3(Box<Ac3AudioDecoder>),
    Aac(Codec),
    Wma {
        decoder: wmv_decoder::api::WmaPacketDecoder,
        align: usize,
        pending: usize,
    },
    Adts {
        config: Option<([u8; 2], Codec)>,
    },
    Blocks {
        codec: Codec,
        bytes: usize,
        frames: usize,
    },
}

fn make(params: &CodecParameters) -> Result<Codec> {
    symphonia::default::get_codecs()
        .make(params, &DecoderOptions::default())
        .context("open AVI sound decoder")
}

fn aac(config: &[u8]) -> Result<Codec> {
    ensure!(
        (2..=64).contains(&config.len()),
        "AVI AAC configuration size"
    );
    make(
        CodecParameters::new()
            .for_codec(CODEC_TYPE_AAC)
            .with_extra_data(config.into()),
    )
}

fn blocks(
    format: Format,
    channels: u16,
    rate: u32,
    bits: u16,
    align: usize,
    extra: &[u8],
) -> Result<Engine> {
    let ch = usize::from(channels);
    let mut params = CodecParameters::new();
    params
        .with_sample_rate(rate)
        .with_channels(Channels::from_bits((1u32 << channels) - 1).context("AVI channel mask")?);
    let (bytes, frames) = if matches!(format, Format::Ms | Format::Ima) {
        let ima = format == Format::Ima;
        ensure!(
            ch <= 2 && bits == 4,
            "AVI ADPCM requires 4-bit mono or stereo"
        );
        let header = ch * if ima { 4 } else { 7 };
        ensure!(
            align >= header && (!ima || align % (4 * ch) == 0),
            "invalid AVI ADPCM block size"
        );
        let frames = (align - header) * 2 / ch + if ima { 1 } else { 2 };
        if !extra.is_empty() {
            ensure!(
                extra.len() >= 2 && usize::from(word(extra, 0)) == frames,
                "AVI ADPCM samples per block"
            );
            if !ima && extra.len() > 2 {
                // Symphonia uses Microsoft's seven standard coefficient pairs.
                const COEFF: [i16; 14] = [
                    256, 0, 512, -256, 0, 0, 192, 64, 240, 0, 460, -208, 392, -232,
                ];
                ensure!(
                    extra.len() >= 32
                        && word(extra, 2) == 7
                        && COEFF
                            .iter()
                            .enumerate()
                            .all(|(i, &v)| word(extra, 4 + 2 * i) as i16 == v),
                    "custom AVI MS ADPCM coefficients"
                );
            }
        }
        params.for_codec(if ima {
            CODEC_TYPE_ADPCM_IMA_WAV
        } else {
            CODEC_TYPE_ADPCM_MS
        });
        (align, frames)
    } else {
        let kind = match (format, bits) {
            (Format::Alaw, 8) => CODEC_TYPE_PCM_ALAW,
            (Format::Mulaw, 8) => CODEC_TYPE_PCM_MULAW,
            (Format::Pcm, 8) => CODEC_TYPE_PCM_U8,
            (Format::Pcm, 16) => CODEC_TYPE_PCM_S16LE,
            _ => bail!("unsupported AVI PCM bit depth {bits}"),
        };
        params.for_codec(kind).with_bits_per_sample(bits.into());
        let bytes = ch * usize::from(bits / 8);
        ensure!(align == 0 || align == bytes, "AVI PCM block size");
        (bytes, 1)
    };
    // Decode small blocks together, never allocate a buffer proportional to
    // the RIFF packet length or to the stream's declared duration.
    params
        .with_frames_per_block(frames as u64)
        .with_max_frames_per_packet((frames * (4096 / frames).max(1)) as u64);
    Ok(Engine::Blocks {
        codec: make(&params)?,
        bytes,
        frames,
    })
}

pub(super) struct Audio {
    engine: Engine,
    carry: Vec<u8>,
    signal: Option<(u32, u16)>,
    received: bool,
}

impl Audio {
    pub(super) fn new(f: &[u8]) -> Result<Self> {
        let format = Format::parse(f)?;
        let channels = word(f, 2);
        let rate = u32::from_le_bytes(f[4..8].try_into()?);
        ensure!(
            (1..=8).contains(&channels) && (8000..=192000).contains(&rate),
            "AVI audio parameters"
        );
        let extra = if f.len() == 16 {
            &[][..]
        } else {
            ensure!(f.len() >= 18, "short AVI WAVEFORMATEX");
            f.get(18..18 + usize::from(word(f, 16)))
                .context("short AVI WAVEFORMATEX extension")?
        };
        let engine = match format {
            Format::Mpa | Format::Mp3 => Engine::Mpa(Box::default()),
            Format::Ac3 => Engine::Ac3(Box::default()),
            Format::Aac => Engine::Aac(aac(extra)?),
            Format::Wma(format_tag) => {
                let block_align = word(f, 12);
                ensure!(block_align != 0, "zero AVI WMA block alignment");
                let info = wmv_decoder::asf::AudioStreamInfo {
                    stream_number: 0,
                    format_tag,
                    channels,
                    sample_rate: rate,
                    bit_rate: u32::from_le_bytes(f[8..12].try_into()?)
                        .checked_mul(8)
                        .context("AVI WMA bit rate overflow")?,
                    block_align,
                    bits_per_sample: word(f, 14),
                    extra_data: extra.to_vec(),
                    ds_span: 0,
                    ds_packet_size: 0,
                    ds_chunk_size: 0,
                };
                Engine::Wma {
                    decoder: wmv_decoder::api::WmaPacketDecoder::new(&info)?,
                    align: usize::from(block_align),
                    pending: 0,
                }
            }
            Format::Adts => Engine::Adts { config: None },
            _ => blocks(
                format,
                channels,
                rate,
                word(f, 14),
                usize::from(word(f, 12)),
                extra,
            )?,
        };
        Ok(Self {
            engine,
            carry: Vec::new(),
            signal: None,
            received: false,
        })
    }

    pub(super) fn push(
        &mut self,
        bytes: &[u8],
        cancelled: &mut impl FnMut() -> bool,
        publish: &mut impl FnMut(u32, u16, Vec<i16>) -> Result<bool>,
    ) -> Result<bool> {
        if bytes.is_empty() {
            return Ok(true);
        }
        self.received = true;
        let mut emit = |rate: u32, channels: u16, pcm: Vec<i16>| {
            if cancelled() {
                return Ok(false);
            }
            ensure!(
                (8000..=192000).contains(&rate)
                    && (1..=8).contains(&channels)
                    && pcm.len() % usize::from(channels) == 0,
                "invalid decoded AVI audio"
            );
            if pcm.is_empty() {
                return Ok(true);
            }
            ensure!(
                self.signal.is_none_or(|s| s == (rate, channels)),
                "AVI audio format changed"
            );
            self.signal = Some((rate, channels));
            publish(rate, channels, pcm)
        };
        // Raw AAC uses exactly one access unit per AVI chunk.
        if let Engine::Aac(codec) = &mut self.engine {
            ensure!(bytes.len() <= 65536, "AVI AAC packet budget");
            return decode(codec, bytes, 1024, &mut emit);
        }
        for part in bytes.chunks(8192) {
            match &mut self.engine {
                Engine::Wma {
                    decoder,
                    align,
                    pending,
                } => {
                    // WMA maintains its own bit reservoir across container chunks.
                    for block in part.chunks(*align) {
                        *pending = (*pending + block.len()) % *align;
                        if let Some(c) = decoder.decode_packet(block, 0)? {
                            let pcm = crate::mpeg::chunk(0, c.sample_rate, c.channels, &c.samples)?;
                            if !emit(c.sample_rate, c.channels, pcm.samples)? {
                                return Ok(false);
                            }
                        }
                    }
                }
                Engine::Mpa(_) | Engine::Ac3(_) => {
                    let mut status = Ok(true);
                    let mut output = |rate, channels, samples: &[f32]| {
                        if matches!(status, Ok(true)) {
                            status = crate::mpeg::chunk(0, rate, channels, samples)
                                .and_then(|chunk| emit(rate, channels, chunk.samples));
                        }
                    };
                    match &mut self.engine {
                        Engine::Mpa(dec) => dec.push_with(part, None, |c| {
                            output(c.sample_rate, c.channels, &c.samples)
                        })?,
                        Engine::Ac3(dec) => dec.push_with(part, None, |c| {
                            output(c.sample_rate, c.channels, &c.samples)
                        })?,
                        _ => unreachable!(),
                    }
                    if !status? {
                        return Ok(false);
                    }
                }
                Engine::Blocks {
                    codec,
                    bytes,
                    frames,
                } => {
                    self.carry.extend_from_slice(part);
                    let mut offset = 0;
                    while self.carry.len() - offset >= *bytes {
                        let count =
                            ((self.carry.len() - offset) / *bytes).min((4096 / *frames).max(1));
                        let end = offset + count * *bytes;
                        if !decode(codec, &self.carry[offset..end], count * *frames, &mut emit)? {
                            return Ok(false);
                        }
                        offset = end;
                    }
                    self.carry.drain(..offset);
                }
                Engine::Adts { config } => {
                    self.carry.extend_from_slice(part);
                    let mut offset = 0;
                    while self.carry.len() - offset >= 7 {
                        let b = &self.carry[offset..];
                        ensure!(
                            b[0] == 0xff && b[1] & 0xf6 == 0xf0 && b[6] & 3 == 0,
                            "invalid or multi-block AVI ADTS header"
                        );
                        let header = if b[1] & 1 == 0 { 9 } else { 7 };
                        let len = (usize::from(b[3] & 3) << 11)
                            | (usize::from(b[4]) << 3)
                            | usize::from(b[5] >> 5);
                        ensure!(len > header, "invalid AVI ADTS length");
                        if b.len() < len {
                            break;
                        }
                        let profile = (b[2] >> 6) + 1;
                        let freq = (b[2] >> 2) & 15;
                        let ch = ((b[2] & 1) << 2) | (b[3] >> 6);
                        ensure!(
                            profile == 2 && freq <= 12 && ch != 0,
                            "unsupported AVI ADTS configuration"
                        );
                        let asc = [(profile << 3) | (freq >> 1), ((freq & 1) << 7) | (ch << 3)];
                        if config.is_none() {
                            *config = Some((asc, aac(&asc)?));
                        }
                        let (prior, codec) = config.as_mut().unwrap();
                        ensure!(*prior == asc, "AVI ADTS configuration changed");
                        if !decode(codec, &b[header..len], 1024, &mut emit)? {
                            return Ok(false);
                        }
                        offset += len;
                    }
                    self.carry.drain(..offset);
                }
                Engine::Aac(_) => unreachable!(),
            }
        }
        Ok(true)
    }

    pub(super) fn finish(
        &mut self,
        publish: &mut impl FnMut(u32, u16, Vec<i16>) -> Result<bool>,
    ) -> Result<()> {
        let pending = match &self.engine {
            Engine::Mpa(dec) => dec.pending_bytes(),
            Engine::Ac3(dec) => dec.pending_bytes(),
            Engine::Wma { pending, .. } => *pending,
            _ => self.carry.len(),
        };
        ensure!(pending == 0, "incomplete AVI audio block ({pending} bytes)");
        if self.received
            && let Engine::Wma { decoder, .. } = &mut self.engine
            && let Some(c) = decoder.decode_packet(&[], 0)?
        {
            let pcm = crate::mpeg::chunk(0, c.sample_rate, c.channels, &c.samples)?;
            if !pcm.samples.is_empty() {
                ensure!(
                    self.signal.is_none_or(|s| s == (c.sample_rate, c.channels)),
                    "AVI audio format changed"
                );
                self.signal = Some((c.sample_rate, c.channels));
                publish(c.sample_rate, c.channels, pcm.samples)?;
            }
        }
        ensure!(
            !self.received || self.signal.is_some(),
            "AVI audio contained no decodable frames"
        );
        Ok(())
    }
}

fn decode(
    codec: &mut Codec,
    bytes: &[u8],
    frames: usize,
    emit: &mut impl FnMut(u32, u16, Vec<i16>) -> Result<bool>,
) -> Result<bool> {
    let packet = Packet::new_from_slice(0, 0, frames as u64, bytes);
    let decoded = codec.decode(&packet).context("decode AVI audio")?;
    let spec = *decoded.spec();
    ensure!(
        decoded.frames() == frames,
        "unexpected AVI audio block duration"
    );
    let mut buffer = SampleBuffer::<i16>::new(frames as u64, spec);
    buffer.copy_interleaved_ref(decoded);
    emit(
        spec.rate,
        u16::try_from(spec.channels.count())?,
        buffer.samples().to_vec(),
    )
}
