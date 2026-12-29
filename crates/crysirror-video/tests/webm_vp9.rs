// SPDX-License-Identifier: MPL-2.0
//! Synthetic lossless WebM. No game assets.
//! ffmpeg -f lavfi -i "color=red:s=64x32:r=10:d=0.5,drawbox=x=0:y=0:w=16:h=32:color=black:t=fill,drawbox=x=16:y=0:w=16:h=32:color=white:t=fill" -c:v libvpx-vp9 -lossless 1 -threads 1 -bitexact -f webm matte_vp9.webm
use anyhow::Result;
use crysirror_video::{open, webm};
use std::io::Cursor;

const CLIP: &[u8] = include_bytes!("fixtures/matte_vp9.webm");

fn wrapped() -> Vec<u8> {
    let mut out = b"MVT\0".to_vec();
    for word in [32u16, 32, 1920, 1080, 0, 0, 0, 0, 15, 257, 0, 0, 0] {
        out.extend(word.to_le_bytes());
    }
    out.extend((CLIP.len() as u32).to_le_bytes());
    out.extend(CLIP);
    out
}

#[test]
fn vp9_standalone_rewinds_and_preserves_all_timestamps() -> Result<()> {
    let info = webm::info(Cursor::new(CLIP))?;
    assert_eq!(info.codec, "V_VP9");
    let mut stream = open(CLIP.to_vec())?;
    let first = stream.next_frame()?.unwrap();
    assert_eq!([first.width, first.height], [64, 32]);
    assert_eq!(&first.rgba[..4], &[0, 0, 0, 255]);
    assert_eq!(first.pts_ms, 0);
    for i in 1..5 {
        assert_eq!(stream.next_frame()?.unwrap().pts_ms, 100 * i);
    }
    assert!(stream.next_frame()?.is_none());
    stream.rewind()?;
    assert_eq!(stream.next_frame()?.unwrap(), first);
    Ok(())
}

#[test]
fn mvt_uses_left_red_as_alpha_and_right_color_without_scaling() -> Result<()> {
    let clip = wrapped();
    let mvt = webm::Demuxer::new(Cursor::new(&clip))?.mvt().unwrap();
    assert_eq!(mvt.display, [1920, 1080]);
    assert!(mvt.side_by_side_alpha());
    let mut stream = open(clip.clone())?;
    let mut n = 0;
    let stats = webm::decode_video_with_metadata(
        Cursor::new(&clip),
        || false,
        |meta| {
            assert_eq!(meta.size, [32, 32]);
            assert_eq!(meta.duration_ms, Some(500));
            Ok(())
        },
        |frame| {
            assert_eq!([frame.width, frame.height], [32, 32]);
            assert_eq!(frame.pts_ms, n * 100);
            assert_eq!(frame.rgba.len(), 32 * 32 * 4);
            // BT.709 on the fixture's studio-range red (81,90,240).
            for (x, px) in frame.rgba.chunks_exact(4).enumerate() {
                assert_eq!(&px[..3], &[255, 24, 0]);
                if x % 32 < 16 {
                    assert!(px[3] <= 1);
                } else {
                    assert_eq!(px[3], 255);
                }
            }
            assert_eq!(frame.rgba, stream.next_frame()?.unwrap().rgba);
            n += 1;
            Ok(true)
        },
    )?;
    assert_eq!((stats.outputs, n, stats.cancelled), (5, 5, false));
    assert!(stream.next_frame()?.is_none());
    stream.rewind()?;
    assert_eq!(stream.next_frame()?.unwrap().width, 32);
    Ok(())
}

#[test]
fn unsupported_layouts_and_truncation_fail_before_publication() {
    let data = wrapped();
    for (at, value) in [(4, 33), (8, 0), (12, 1), (23, 2), (26, 1), (30, 0), (34, 0)] {
        let mut bad = data.clone();
        bad[at] = value;
        if at == 8 {
            bad[9] = 0;
        }
        assert!(open(bad).is_err(), "bad MVT at {at}");
    }
    for len in [4, 28, 34, data.len() - 1] {
        assert!(open(data[..len].to_vec()).is_err());
    }
}

#[test]
fn vp9_cancel_does_not_publish_later_frames() -> Result<()> {
    let stats = webm::decode_video_with_metadata(
        Cursor::new(wrapped()),
        || false,
        |_| Ok(()),
        |_| Ok(false),
    )?;
    assert_eq!((stats.outputs, stats.cancelled), (1, true));
    Ok(())
}
