// SPDX-License-Identifier: MPL-2.0
use crysirror_image::{ImageSurface, pixel_edit::filters::*};

fn strip() -> ImageSurface {
    ImageSurface {
        width: 4,
        height: 1,
        rgba: vec![255, 0, 0, 9, 255, 0, 0, 9, 0, 0, 255, 255, 255, 0, 0, 9],
    }
}

#[test]
fn alpha_fill_stops_at_disconnected_regions() {
    let mut s = strip();
    flood_alpha(&mut s, [1, 0], [255, 0, 0, 9], 0, false, 0.).unwrap();
    assert_eq!(
        s.rgba.chunks_exact(4).map(|p| p[3]).collect::<Vec<_>>(),
        [0, 0, 255, 9]
    );
    assert!(flood_alpha(&mut s, [4, 0], [0; 4], 0, false, 0.).is_err());
}

#[test]
fn palette_mapping_preserves_coverage() {
    let mut s = strip();
    let pal = quantize(&mut s, 2).unwrap();
    assert_eq!(pal.len(), 2);
    assert_eq!(s.rgba, strip().rgba);
    map_colors(&mut s, &[[255, 0, 0, 255]], &[[25, 45, 65, 255]]);
    assert_eq!(&s.rgba[..4], &[25, 45, 65, 9]);
    assert!(remap_palette(&mut s, &[]).is_err());
}

#[test]
fn filter_limits_and_color_roundtrip() {
    for rgb in [[38, 154, 122], [255, 0, 0], [0, 0, 0], [255, 255, 255]] {
        for (a, b) in rgb.into_iter().zip(from_yuv(yuv(rgb))) {
            assert!(a.abs_diff(b) <= 1)
        }
    }
    assert!(local(&strip(), [u32::MAX; 2], Local::Median).is_err());
    assert!(distort(&strip(), Distort::Wave(2., 0.), [0; 4]).is_err());
    assert!(extent(&strip(), [u32::MAX; 2], [0, 0], [0; 4]).is_err());
}

#[test]
fn profile_roundtrip_and_watermark() -> anyhow::Result<()> {
    use crysirror_image::pixel_edit::profiles::Profiles;
    let mut s = strip();
    let mut profiles = Profiles {
        icc: vec![41; 71_000],
        exif: b"II\x2a\0\x08\0\0\0\0\0\0\0\0\0".to_vec(),
        iptc: vec![],
    };
    assert_eq!(Profiles::read(&profiles.png(&s)?)?, profiles);
    profiles.iptc = b"Photoshop 3.0\0".to_vec();
    assert_eq!(Profiles::read(&profiles.jpeg(&s, 95)?)?, profiles);
    let mark = ImageSurface {
        width: 1,
        height: 1,
        rgba: vec![255; 4],
    };
    watermark(&mut s, &mark)?;
    assert_eq!(s.rgba[5], 1);
    assert_eq!(s.rgba[3], 9);
    Ok(())
}
