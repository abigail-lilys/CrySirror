// SPDX-License-Identifier: MPL-2.0
use super::{chunk, format, list, packets, strl};
use crate::avi::stream::Movie;
use anyhow::Result;
use std::io::Cursor;

#[test]
fn visual_packed_b_picture_dummy_and_delayed_anchor() -> Result<()> {
    use oxideav_mpeg4video::{
        FrameStore, Mpeg4VideoDecoder,
        bvop_encode::encode_b_vop,
        ivop_encode::{EncoderConfig, FrameView, encode_i_vop, write_configuration_headers},
    };
    let cfg = EncoderConfig::default()
        .with_width(16)
        .with_height(16)
        .with_b_vops(true)
        .with_time_increment_resolution(25);
    let headers = write_configuration_headers(&cfg);
    let mut parser = Mpeg4VideoDecoder::new();
    parser.decode(&headers)?;
    let vol = parser.vol().unwrap();
    fn plane(y: &[u8]) -> FrameView<'_> {
        FrameView {
            y,
            cb: &[128u8; 64],
            cr: &[128u8; 64],
            width: 16,
            height: 16,
        }
    }
    let (first, dark) = encode_i_vop(vol, &cfg, &plane(&[32; 256]), 0, 0, 4);
    let (last, light) = encode_i_vop(vol, &cfg, &plane(&[208; 256]), 0, 2, 4);
    let mut store = FrameStore::new();
    store.push_anchor(dark);
    store.push_anchor(light);
    let (middle, _, _) = encode_b_vop(vol, &cfg, &plane(&[120; 256]), &store, None, 1, 2, 0, 1, 4);
    // Uncoded P-VOP at t=2, with a five-bit time increment.
    let dummy = vec![0, 0, 1, 0xb6, 0x51, 0x40];
    for code in [*b"xvid", *b"DIVX", *b"DX50"] {
        let mut fmt = format(16, 16, 24, code);
        let mut first_packet = first.clone();
        if &code == b"DIVX" {
            fmt.extend_from_slice(&headers);
        } else {
            first_packet = [headers.clone(), first_packet].concat();
        }
        let data = [
            chunk(b"00dc", first_packet),
            chunk(b"00dc", [last.clone(), middle.clone()].concat()),
            chunk(b"00dc", dummy.clone()),
        ]
        .concat();
        let mut movie = crate::open(packets(fmt, data))?;
        for _ in 0..2 {
            let mut previous = None;
            for pts in [0, 67, 133] {
                let frame = movie.next_frame()?.unwrap();
                assert_eq!(frame.pts_ms, pts);
                assert_eq!(frame.rgba.len(), 16 * 16 * 4);
                assert!(previous.is_none_or(|v| frame.rgba[0] > v));
                previous = Some(frame.rgba[0]);
            }
            assert!(movie.next_frame()?.is_none());
            movie.rewind()?;
        }
    }
    let mut bad = format(32, 16, 24, *b"XVID");
    bad.extend(headers);
    assert!(crate::open(packets(bad, chunk(b"00dc", first))).is_err());
    Ok(())
}

#[test]
fn div3_reference_survives_empty_chunk_and_resets_on_rewind() -> Result<()> {
    use oxideav_msmpeg4::{
        enc::{EncoderConfig, encode_iframe_v3, encode_pframe_v3},
        header::PictureType,
        picture::{Picture, PictureDims},
    };
    let dims = PictureDims::new(16, 16)?;
    let mut frame = Picture::alloc(dims, PictureType::I);
    frame.y.fill(96);
    frame.cb.fill(128);
    frame.cr.fill(128);
    let cfg = EncoderConfig::default();
    let key = encode_iframe_v3(&frame, dims, &cfg)?;
    let predicted = encode_pframe_v3(&frame, &frame, dims, &cfg)?;
    let bytes = packets(
        format(16, 16, 24, *b"DIV3"),
        [
            chunk(b"00dc", key),
            chunk(b"00dc", Vec::new()),
            chunk(b"00dc", predicted),
        ]
        .concat(),
    );
    let mut movie = crate::open(bytes)?;
    for _ in 0..2 {
        let a = movie.next_frame()?.unwrap();
        let b = movie.next_frame()?.unwrap();
        assert_eq!((a.pts_ms, b.pts_ms), (0, 133));
        assert_eq!(a.rgba, b.rgba);
        assert!(movie.next_frame()?.is_none());
        movie.rewind()?;
    }
    Ok(())
}

fn wave(tag: u16, channels: u16, rate: u32, align: u16, bits: u16, extra: &[u8]) -> Vec<u8> {
    let mut f = Vec::new();
    f.extend(tag.to_le_bytes());
    f.extend(channels.to_le_bytes());
    f.extend(rate.to_le_bytes());
    f.extend(0u32.to_le_bytes());
    f.extend(align.to_le_bytes());
    f.extend(bits.to_le_bytes());
    f.extend((extra.len() as u16).to_le_bytes());
    f.extend(extra);
    f
}

fn audio(f: Vec<u8>, data: Vec<Vec<u8>>) -> Result<Movie<Cursor<Vec<u8>>>> {
    let hdrl = list(
        b"hdrl",
        [strl(b"vids", format(1, 1, 24, [0; 4])), strl(b"auds", f)].concat(),
    );
    let movi = list(
        b"movi",
        data.into_iter().flat_map(|d| chunk(b"01wb", d)).collect(),
    );
    Movie::open(Cursor::new(chunk(
        b"RIFF",
        [b"AVI ".to_vec(), hdrl, movi].concat(),
    )))
}

fn collect(mut movie: Movie<Cursor<Vec<u8>>>) -> Result<Vec<i16>> {
    let mut out = Vec::new();
    movie.pcm(
        || false,
        |pts, rate, ch, pcm| {
            assert_eq!(
                pts,
                (out.len() as i64 / i64::from(ch)) * 1000 / i64::from(rate)
            );
            out.extend(pcm);
            Ok(true)
        },
    )?;
    Ok(out)
}

#[test]
fn adpcm_and_g711_split_blocks_and_invalid_formats() -> Result<()> {
    let ima = wave(0x11, 1, 8000, 8, 4, &[9, 0]);
    let movie = audio(ima.clone(), vec![vec![1, 0, 0], vec![0; 5]])?;
    assert_eq!(movie.audio_codec(), Some("adpcm_ima_wav"));
    assert_eq!(collect(movie)?, [1; 9]);
    assert!(collect(audio(ima, vec![vec![0; 7]])?).is_err());
    assert!(collect(audio(wave(0x11, 2, 8000, 9, 4, &[]), vec![vec![0; 9]])?).is_err());
    let ms = wave(2, 1, 8000, 8, 4, &[4, 0]);
    assert_eq!(
        collect(audio(ms, vec![vec![0, 16, 0, 2, 0, 1, 0, 0]])?)?,
        [1, 2, 2, 2]
    );
    for (tag, code, sample) in [(6, 0xd5, 8), (7, 0xff, 0)] {
        let f = wave(tag, 1, 8000, 1, 8, &[]);
        assert_eq!(collect(audio(f, vec![vec![code; 3]])?)?, [sample; 3]);
    }
    assert!(collect(audio(wave(0xffff, 1, 8000, 1, 8, &[]), vec![vec![0]])?).is_err());
    Ok(())
}

#[test]
fn ac3_spans_chunks_and_stops_on_backpressure() -> Result<()> {
    let bytes = include_bytes!("../../../tests/fixtures/tone.ac3");
    let f = wave(0x2000, 2, 48000, 1, 0, &[]);
    let parts = bytes.chunks(503).map(<[u8]>::to_vec).collect();
    let samples = collect(audio(f.clone(), parts)?)?;
    assert_eq!(samples.len(), 5 * 1536 * 2);
    assert!(samples.iter().any(|&s| s != 0));
    let mut count = 0;
    audio(f, vec![bytes.to_vec()])?.pcm(
        || false,
        |_, _, _, _| {
            count += 1;
            Ok(false)
        },
    )?;
    assert_eq!(count, 1);
    Ok(())
}

#[test]
fn mp3_and_aac_from_shared_fixtures() -> Result<()> {
    for (tag, bytes) in [
        (
            0x55,
            include_bytes!("../../../tests/fixtures/flv1_mp3.flv").as_slice(),
        ),
        (
            0xff,
            include_bytes!("../../../tests/fixtures/flv1_aac.flv").as_slice(),
        ),
    ] {
        let mut demux = crysirror_io::flv::Demux::new(Cursor::new(bytes))?;
        let mut config = Vec::new();
        let mut packets = Vec::new();
        while let Some(p) = demux.next_audio(|| false)? {
            if tag == 0x55 {
                packets.push(p.data[1..].to_vec());
            } else if p.data[1] == 0 {
                config = p.data[2..].to_vec();
            } else {
                packets.push(p.data[2..].to_vec());
            }
        }
        let f = wave(tag, 1, 44100, 1, 0, &config);
        let samples = collect(audio(f.clone(), packets.clone())?)?;
        assert!(samples.iter().any(|&s| s != 0));
        let (f, stream) = if tag == 0x55 {
            (f, packets.concat())
        } else {
            let mut adts = Vec::new();
            let freq = ((config[0] & 7) << 1) | (config[1] >> 7);
            let ch = (config[1] >> 3) & 15;
            for p in packets {
                let n = p.len() + 7;
                adts.extend([
                    0xff,
                    0xf1,
                    0x40 | (freq << 2) | (ch >> 2),
                    (ch << 6) | ((n >> 11) as u8),
                    (n >> 3) as u8,
                    ((n as u8) << 5) | 31,
                    0xfc,
                ]);
                adts.extend(p);
            }
            (wave(0x1600, 1, 44100, 1, 0, &[]), adts)
        };
        let split = stream.chunks(83).map(<[u8]>::to_vec).collect();
        assert_eq!(collect(audio(f, split)?)?, samples);
    }
    Ok(())
}

#[test]
fn wma_blocks_and_final_overlap_match_asf() -> Result<()> {
    let source = include_bytes!("../../../tests/fixtures/wmv_wma.asf").as_slice();
    let mut original = wmv_decoder::AsfWmaDecoder::open(Cursor::new(source))?;
    let mut expected = Vec::new();
    while let Some(decoded) = original.next_frame()? {
        let c = decoded.frame;
        expected.extend(crate::mpeg::chunk(0, c.sample_rate, c.channels, &c.samples)?.samples);
    }
    assert!(!expected.is_empty());

    let mut reader = Cursor::new(source);
    let mut asf = wmv_decoder::asf::AsfFile::open(&mut reader)?;
    let t = asf.audio_streams[0].clone();
    let mut f = wave(
        t.format_tag,
        t.channels,
        t.sample_rate,
        t.block_align,
        t.bits_per_sample,
        &t.extra_data,
    );
    f[8..12].copy_from_slice(&(t.bit_rate / 8).to_le_bytes());
    reader.set_position(asf.data_offset);
    let mut compressed = Vec::new();
    for _ in 0..asf.packet_count {
        for payload in asf.read_packet(&mut reader)? {
            if payload.stream_number == t.stream_number {
                compressed.extend(payload.data);
            }
        }
    }
    let chunks = compressed.chunks(211).map(<[u8]>::to_vec).collect();
    let movie = audio(f, chunks)?;
    assert_eq!(movie.audio_codec(), Some("wmav2"));
    assert_eq!(collect(movie)?, expected);
    Ok(())
}
