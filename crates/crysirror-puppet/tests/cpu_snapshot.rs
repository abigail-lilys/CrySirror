//! Public engine capture APIs, without a VM, renderer, font, window or device.
use crysirror_puppet::{
    cpu_snapshot::{MeshSnapshot, SnapshotTexture},
    FramePart, PartBlend, PuppetFrame,
};
use std::sync::Arc;
fn quad(color: [f32; 4], blend: PartBlend) -> FramePart {
    FramePart {
        id: "authored".into(),
        texture: 0,
        positions: vec![[0., 0.], [4., 0.], [0., 2.], [4., 2.]],
        uvs: vec![[0., 0.], [1., 0.], [0., 1.], [1., 1.]],
        indices: vec![0, 1, 2, 2, 1, 3],
        colors: vec![color; 4],
        blend,
        masks: vec![],
        screen: Vec::new(),
        alpha_transfer: None,
        invert_mask: false,
        visible: true,
    }
}
fn frame(parts: Vec<FramePart>) -> PuppetFrame {
    PuppetFrame {
        layers: Vec::new(),
        stored_rgb: false,
        coverage_masks: false,
        size: [4., 2.],
        parts,
        textures: vec!["authored".into()],
    }
}
#[test]
fn stored_rgb_filters_texels_and_blends_translucent_layers_in_byte_space() {
    let mut mesh = frame(vec![
        quad([1.; 4], PartBlend::Normal),
        quad([0., 0., 0., 0.5], PartBlend::Normal),
    ]);
    mesh.stored_rgb = true;
    for part in &mut mesh.parts {
        part.uvs.fill([0.5, 0.5]);
    }
    let texture = SnapshotTexture { size: [2, 1], rgba: Arc::from([0, 0, 0, 255, 255, 255, 255, 255]) };
    let image = MeshSnapshot::new(mesh, vec![texture]).unwrap().render([4, 2], &|| Ok(())).unwrap();
    assert!(image.rgba.chunks_exact(4).all(|pixel| pixel == [64, 64, 64, 255]));
}

#[test]
fn stored_source_over_saturates_the_color_stage_before_opacity() {
    let mut mesh = frame(vec![
        quad([0., 0., 0., 1.], PartBlend::Normal),
        quad([2., 1., 0., 0.5], PartBlend::Normal),
    ]);
    mesh.stored_rgb = true;
    let tex = SnapshotTexture { size: [1, 1], rgba: Arc::from([255; 4]) };
    for vertex_red in [2., 1.75] {
        // Unequal vertex colours force the triangle path instead of the
        // rectangular fast path. Both are saturated at every covered pixel.
        mesh.parts[1].colors[0][0] = vertex_red;
        let image = MeshSnapshot::new(mesh.clone(), vec![tex.clone()]).unwrap().render([4, 2], &|| Ok(())).unwrap();
        for pixel in image.rgba.chunks_exact(4) {
            assert_eq!(pixel, [128,128,0,255]);
        }
    }
}

#[test]
fn bilinear_srgb_sampling_and_resource_replacement_do_not_change_old_captures() {
    let mut pixels: Arc<[u8]> = Arc::from([255, 0, 0, 255, 0, 255, 0, 255]);
    let declaration = frame(vec![quad([1.; 4], PartBlend::Normal)]);
    let old = MeshSnapshot::new(
        declaration.clone(),
        vec![SnapshotTexture {
            size: [2, 1],
            rgba: pixels.clone(),
        }],
    )
    .unwrap();
    Arc::make_mut(&mut pixels)[..4].copy_from_slice(&[0, 0, 255, 255]);
    let old_image = old.render([4, 2], &|| Ok(())).unwrap();
    assert_eq!(
        old_image.rgba,
        [255, 0, 0, 255, 225, 137, 0, 255, 137, 225, 0, 255, 0, 255, 0, 255].repeat(2)
    );
    let new = MeshSnapshot::new(
        declaration,
        vec![SnapshotTexture {
            size: [2, 1],
            rgba: pixels,
        }],
    )
    .unwrap();
    assert_eq!(
        &new.render([4, 2], &|| Ok(())).unwrap().rgba[..4],
        &[0, 0, 255, 255]
    );
}
#[test]
fn hdr_blend_modes_keep_destination_coverage_and_use_premultiplied_linear_rgb() {
    for (blend, expected) in [
        (PartBlend::Add, [207, 225, 240]),
        (PartBlend::Subtract, [165, 137, 99]),
        (PartBlend::Multiply, [152, 165, 177]),
        (PartBlend::Screen, [198, 207, 216]),
        (PartBlend::Darken, [165, 188, 188]),
    ] {
        let snapshot = MeshSnapshot::new(
            frame(vec![
                quad([0.5, 0.5, 0.5, 1.], PartBlend::Normal),
                quad([0.25, 0.5, 0.75, 0.5], blend),
            ]),
            vec![SnapshotTexture {
                size: [1, 1],
                rgba: Arc::from([255; 4]),
            }],
        )
        .unwrap();
        for pixel in snapshot
            .render([4, 2], &|| Ok(()))
            .unwrap()
            .rgba
            .chunks_exact(4)
        {
            assert_eq!(pixel[3], 255);
            for i in 0..3 {
                assert!(
                    (i16::from(pixel[i]) - expected[i]).abs() <= 1,
                    "{blend:?}: {pixel:?}"
                );
            }
        }
    }
}

#[test]
fn alpha_transfer_precedes_clipping_and_applies_to_mask_writers() {
    let mut writer = quad([1., 1., 1., 0.25], PartBlend::Normal);
    writer.visible = false;
    writer.alpha_transfer = Some([4., -0.25]);
    let mut draw = quad([1., 1., 1., 0.5], PartBlend::Normal);
    draw.alpha_transfer = Some([2., -0.5]);
    draw.masks = vec![0];
    let mut mesh = frame(vec![writer, draw]);
    mesh.coverage_masks = true;
    for (texture_alpha, expected) in [(255, 96), (128, 0)] {
        let texture = SnapshotTexture {
            size: [1, 1],
            rgba: Arc::from([255, 255, 255, texture_alpha]),
        };
        let image = MeshSnapshot::new(mesh.clone(), vec![texture]).unwrap()
            .render([4, 2], &|| Ok(())).unwrap();
        assert!(image.rgba.chunks_exact(4).all(|pixel| pixel[3] == expected));
    }
    mesh.parts[0].alpha_transfer = Some([f32::NAN, 0.]);
    assert!(mesh.validate().is_err());
}
