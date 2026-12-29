use crysirror_puppet::{FramePart, PartBlend, PuppetFrame};
fn triangle() -> FramePart {
    FramePart {
        id: "triangle".into(),
        texture: 0,
        positions: vec![[0., 0.], [1., 0.], [0., 1.]],
        uvs: vec![[0., 0.], [1., 0.], [0., 1.]],
        indices: vec![0, 1, 2],
        colors: vec![[1.; 4]; 3],
        blend: PartBlend::Normal,
        masks: vec![],
        screen: Vec::new(),
        alpha_transfer: None,
        invert_mask: false,
        visible: true,
    }
}
#[test]
fn canvas_placement_keeps_out_of_rest_vertices_and_their_masks_together() {
    let mut mask = triangle();
    mask.visible = false;
    mask.positions[0] = [-4., 3.];
    let mut paint = mask.clone();
    paint.visible = true;
    paint.masks.push(0);
    let frame = PuppetFrame {
        layers: Vec::new(),
        stored_rgb: true, coverage_masks: true, size: [1., 1.], parts: vec![mask, paint],
        textures: vec!["mask-and-paint.png".into()],
    };
    let result = frame.clone().into_canvas([100., 80.], [0., 2., -2., 0., 40., 30.]).unwrap();
    result.validate().unwrap();
    assert_eq!(result.size, [100., 80.]);
    for (i, part) in result.parts.iter().enumerate() {
        assert_eq!(part.positions, [[34., 22.], [40., 32.], [38., 30.]]);
        assert_eq!(part.uvs, frame.parts[i].uvs);
        assert_eq!(part.indices, frame.parts[i].indices);
        assert_eq!(part.masks, frame.parts[i].masks);
        assert_eq!(part.visible, frame.parts[i].visible);
    }
    assert!(result.stored_rgb);
    assert!(result.coverage_masks);
}
#[test]
fn frames_without_a_coverage_profile_keep_threshold_clipping() {
    let old_frame = r#"{"size":[16,16],"parts":[],"textures":[]}"#;
    let frame: PuppetFrame = serde_json::from_str(old_frame).unwrap();
    assert!(!frame.coverage_masks);
    assert!(serde_json::to_value(frame).unwrap().get("coverage_masks").is_none());
}
#[test]
fn worker_frames_reject_invalid_attributes_indices_and_mask_cycles() {
    let valid = PuppetFrame {
        layers: Vec::new(),
        stored_rgb: false,
        coverage_masks: false,
        size: [16., 16.],
        textures: vec!["texture.png".into()],
        parts: vec![triangle(), triangle()],
    };
    valid.validate().unwrap();
    let mut bad = valid.clone();
    bad.parts[0].uvs.pop();
    assert!(bad.validate().is_err());
    let mut bad = valid.clone();
    bad.parts[0].indices[0] = 3;
    assert!(bad.validate().is_err());
    let mut bad = valid.clone();
    bad.parts[0].positions[0][0] = f32::NAN;
    assert!(bad.validate().is_err());
    let mut bad = valid.clone();
    bad.parts[0].texture = 1;
    assert!(bad.validate().is_err());
    let mut bad = valid.clone();
    bad.parts[0].masks.push(1);
    bad.parts[1].masks.push(0);
    assert!(bad.validate().is_err());
    let mut bad = valid;
    bad.size[0] = 0.;
    assert!(bad.validate().is_err());
}
#[test]
fn layers_extend_the_texture_slots_and_share_the_frame_profile() {
    let layer = PuppetFrame { stored_rgb: true, size: [16., 16.], textures: vec!["t.png".into()], parts: vec![triangle()], ..Default::default() };
    let mut composite = triangle();
    composite.texture = 1;
    composite.blend = PartBlend::Cubism { color: 6, alpha: 1 };
    let frame = PuppetFrame { parts: vec![triangle(), composite], layers: vec![layer.clone()], ..layer.clone() };
    frame.validate().unwrap();
    let moved = frame.clone().into_canvas([32., 32.], [2., 0., 0., 2., 0., 0.]).unwrap();
    assert_eq!(moved.layers[0].size, [32., 32.]);
    assert_eq!(moved.layers[0].parts[0].positions, [[0., 0.], [2., 0.], [0., 2.]]);
    assert!(serde_json::to_value(&layer).unwrap().get("layers").is_none());
    let mut bad = frame.clone();
    bad.parts[1].texture = 2;
    assert!(bad.validate().is_err(), "past the layers");
    let mut bad = frame.clone();
    bad.layers[0].stored_rgb = false;
    assert!(bad.validate().is_err(), "channel profile differs");
    let mut bad = frame.clone();
    bad.layers[0].parts[0].texture = 1;
    assert!(bad.validate().is_err(), "a layer's own slots");
    for (color, alpha) in [(1, 0), (2, 0), (18, 0), (6, 5)] {
        let mut bad = frame.clone();
        bad.parts[1].blend = PartBlend::Cubism { color, alpha };
        assert!(bad.validate().is_err(), "Cubism blend {color}/{alpha}");
    }
    let mut screened = frame.clone();
    screened.parts[0].screen = vec![[0.5; 3]; 3];
    screened.validate().unwrap();
    screened.parts[0].screen.pop();
    assert!(screened.validate().is_err(), "screen colour per vertex");
    let mut deep = layer.clone();
    for _ in 0..=crysirror_puppet::MAX_LAYER_DEPTH {
        let mut next = layer.clone();
        next.parts[0].texture = 1;
        next.layers = vec![deep];
        deep = next;
    }
    assert!(deep.validate().is_err(), "nesting limit");
}
#[test]
fn mesh_clip_preserves_uv_and_color_interpolation() {
    let mut part = triangle();
    part.colors = vec![[0., 0., 0., 1.], [1., 0., 0., 1.], [0., 1., 0., 1.]];
    crysirror_puppet::clip_part_rect(&mut part, [0.25, 0.25, 0.75, 0.75]).unwrap();
    assert!(!part.indices.is_empty());
    for ((p, uv), color) in part.positions.iter().zip(&part.uvs).zip(&part.colors) {
        assert!(p[0] >= 0.25 && p[1] >= 0.25 && p[0] <= 0.75 && p[1] <= 0.75);
        for i in 0..2 {
            assert!((p[i] - uv[i]).abs() < 1e-6);
            assert!((p[i] - color[i]).abs() < 1e-6);
        }
    }
    crysirror_puppet::clip_part_rect(&mut part, [2., 2., 3., 3.]).unwrap();
    assert!(part.indices.is_empty());
}
