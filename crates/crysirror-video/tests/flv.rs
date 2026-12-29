// SPDX-License-Identifier: MPL-2.0
use crysirror_video::{Container, VideoStream, flv::FlvStream};
use std::io::Cursor;

const FLV: &[u8] = include_bytes!("fixtures/flv1_mp3.flv");

#[test]
fn flv_spark_decodes_inter_pictures_and_rewinds() {
    let mut stream = crysirror_video::open(FLV.to_vec()).unwrap();
    assert_eq!(stream.info().container, Container::Flv);
    assert_eq!((stream.info().width, stream.info().height), (48, 32));
    let mut frames = Vec::new();
    while let Some(frame) = stream.next_frame().unwrap() {
        assert_eq!(frame.rgba.len(), 48 * 32 * 4);
        assert!(frame.rgba.chunks_exact(4).all(|p| p[3] == 255));
        frames.push(frame);
    }
    assert_eq!(frames.len(), 4);
    let first = &frames[0];
    for (index, frame) in frames.iter().enumerate() {
        assert_eq!(frame.pts_ms, first.pts_ms + index as u64 * 100);
    }
    assert_ne!(first.rgba, frames[3].rgba);
    stream.rewind().unwrap();
    assert_eq!(stream.next_frame().unwrap().as_ref(), Some(first));
}

#[test]
fn flv_cancellation_leaves_pending_picture_and_bad_tails_are_not_eof() {
    let mut stream = FlvStream::new(Cursor::new(FLV), || false).unwrap();
    assert!(stream.next_picture(|| true).unwrap().is_none());
    assert!(stream.next_frame().unwrap().is_some());

    let mut bytes = FLV.to_vec();
    bytes.pop();
    let mut stream = FlvStream::new(Cursor::new(bytes), || false).unwrap();
    loop {
        match stream.next_frame() {
            Ok(Some(_)) => continue,
            Ok(None) => panic!("truncated input presented as EOF"),
            Err(_) => break,
        }
    }
    assert!(stream.next_frame().is_err());
    stream.rewind().unwrap();
    assert!(stream.next_frame().unwrap().is_some());
}

#[test]
fn flv_rejects_invalid_header_offsets_and_unknown_codecs() {
    let mut bad = FLV.to_vec();
    bad[5..9].copy_from_slice(&u32::MAX.to_be_bytes());
    assert!(FlvStream::new(Cursor::new(bad), || false).is_err());
    let mut bad = FLV.to_vec();
    let mut at = 13;
    loop {
        if bad[at] == 9 {
            bad[at + 11] = 0x17; // AVC is not Sorenson Spark.
            break;
        }
        let size = u32::from_be_bytes([0, bad[at + 1], bad[at + 2], bad[at + 3]]);
        at += size as usize + 15;
    }
    assert!(matches!(
        FlvStream::new(Cursor::new(bad), || false),
        Err(err) if err.to_string().contains("unsupported FLV video codec 7")
    ));
}
