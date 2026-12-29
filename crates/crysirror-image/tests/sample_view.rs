// SPDX-License-Identifier: MPL-2.0
use crysirror_image::ImageSurface;

#[test]
fn normalized_view_preserves_rgba_and_clips_edges() {
    let source = ImageSurface {
        width: 2,
        height: 1,
        rgba: vec![1, 2, 3, 4, 5, 6, 7, 8],
    };
    use crysirror_image::overlap_resample::sample_view;
    let result = sample_view(&source, [2, 1], [0.5, 0.0, 0.5, 1.0]).unwrap();
    assert_eq!(result.rgba, [5, 6, 7, 8, 5, 6, 7, 8]);
    let result = sample_view(&source, [2, 1], [-0.5, 0.0, 1.0, 1.0]).unwrap();
    assert_eq!(result.rgba, [0, 0, 0, 0, 1, 2, 3, 4]);
    assert!(sample_view(&source, [2, 1], [0., 0., f64::NAN, 1.]).is_err());
}
