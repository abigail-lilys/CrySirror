// SPDX-License-Identifier: MPL-2.0
use super::*;
use crate::CameraRecord;
use crysirror_scene::primitive_scene::{Lens, Primitive, Scene};

// Neutral, authored geometry. The joint's bind translation and the skin's
// inverse offset cancel. The second take must not inherit the first's motion.
const MESH: &str = r#"xof 0302txt 0032
Frame root {
  Frame hinge {
    FrameTransformMatrix {1,0,0,0, 0,1,0,0, 0,0,1,0, 1,0,0,1;;}
  }
  Mesh marker {
    3; -0.6;-0.3;0;, -0.2;-0.3;0;, -0.4;0.3;0;;
    1;3;0,1,2;;
    MeshTextureCoords {3;0;0;,1;0;,0.5;1;;}
    SkinWeights { "hinge";3;0,1,2;1,1,1;
      1,0,0,0, 0,1,0,0, 0,0,1,0, -1,0,0,1;; }
  }
}
"#;
const CLIPS: &str = r#"
AnimationSet slide { Animation { {hinge}
    AnimationKey {2;2;0;3;1,0,0;;,20;3;1.8,0,0;;; }
} }
AnimationSet lift { Animation { {root}
    AnimationKey {2;2;0;3;0,0,0;;,10;3;0,1,0;;; }
} }
AnimTicksPerSecond {20;}
"#;

fn first(shape: Shape) -> [f32; 3] {
    let Shape::Mesh(tris) = shape else {
        panic!("expected mesh")
    };
    assert_eq!(tris.len(), 1);
    assert_eq!(tris[0][1].1, [0.5, 1.]);
    tris[0][0].0
}

fn near(actual: [f32; 3], expected: [f32; 3]) {
    assert!(
        glam::Vec3::from(actual).abs_diff_eq(expected.into(), 1e-5),
        "{actual:?} != {expected:?}"
    );
}

#[test]
fn independent_takes_loop_and_clamp_with_host_time() -> Result<()> {
    let model = Arc::new(Model::load(format!("{MESH}{CLIPS}").as_bytes(), None)?);
    assert_eq!(model.joints(), 2);
    assert_eq!(model.clips().len(), 2);
    assert_eq!(model.clips()[0].name, "slide");
    assert_eq!(model.clips()[1].last_tick, 10);
    let mut a = ModelInstance::new(model.clone());
    let mut b = ModelInstance::new(model);
    a.select(0, true, Some(1))?;
    b.select(1, false, None)?;
    near(first(a.step(Duration::from_millis(500))?), [-0.2, -0.3, 0.]);
    near(first(b.step(Duration::from_millis(250))?), [-0.6, 0.2, 0.]);
    assert!(a.select(3, true, None).is_err());
    near(first(a.step(Duration::from_millis(500))?), [-0.6, -0.3, 0.]);
    near(first(b.step(Duration::from_secs(5))?), [-0.6, 0.7, 0.]);
    b.reset();
    near(first(b.step(Duration::ZERO)?), [-0.6, -0.3, 0.]);
    Ok(())
}

#[test]
fn external_motion_uses_a_declared_rate_and_valid_target() -> Result<()> {
    let track = format!(
        "xof 0303txt 0064{}",
        CLIPS.replace("AnimTicksPerSecond {20;}", "")
    );
    let model = Arc::new(Model::load(MESH.as_bytes(), Some(track.as_bytes()))?);
    let mut actor = ModelInstance::new(model);
    assert!(actor.select(0, false, None).is_err());
    assert!(actor.select(0, false, Some(0)).is_err());
    actor.select(0, false, Some(40))?;
    near(
        first(actor.step(Duration::from_millis(250))?),
        [-0.2, -0.3, 0.],
    );
    for bad in [
        track.replace("hinge", "unbound"),
        format!("{track}AnimTicksPerSecond {{0;}}"),
        track.replace("20;3;", "20;4;"),
    ] {
        assert!(Model::load(MESH.as_bytes(), Some(bad.as_bytes())).is_err());
    }
    assert!(Model::load(MESH.as_bytes(), Some(MESH.as_bytes())).is_err());
    assert!(Model::load(b"xof 0302txt 0032 Frame Missing {", None).is_err());
    Ok(())
}

#[test]
fn rigid_mesh_matrix_keys_preserve_parent_and_axis_conversion() -> Result<()> {
    let bytes = br#"xof 0302txt 0032
    Frame parent {
      FrameTransformMatrix {1,0,0,0,0,1,0,0,0,0,1,0,2,0,0,1;;}
      Frame arm { Mesh {3;0;0;1;,1;0;1;,0;1;1;;1;3;0,1,2;;} }
    }
    AnimationSet move {Animation {{arm}
      AnimationKey {4;2;
        0;16;1,0,0,0,0,1,0,0,0,0,1,0,0,0,0,1;;,
        4;16;1,0,0,0,0,1,0,0,0,0,1,0,0,2,2,1;;;}
    }}"#;
    let model = Model::load(bytes, None)?;
    let Shape::Mesh(tri) = model.sample(Some(0), 2.)? else {
        unreachable!()
    };
    near(tri[0][0].0, [2., 1., -2.]);
    Ok(())
}

#[test]
fn two_offscreen_frames_move_geometry_in_the_shared_renderer() -> Result<()> {
    fn center(shape: Shape) -> Result<f32> {
        let view = CameraRecord([0., 0., 0., 0., 0., 0., -2.]);
        let camera = view.view(
            Lens::Perspective {
                degrees: 60.,
                aspect: 1.,
            },
            0.1,
            10.,
        )?;
        let scene = Scene {
            camera,
            lights: vec![],
            objects: vec![Primitive {
                shape,
                chain: vec![],
                color: [230, 180, 60],
                opacity: 1.,
                lit: false,
                texture: None,
            }],
            clear: [0, 0, 0, 255],
        };
        let image = scene.render([96, 96], &|| Ok(()))?;
        let mut x = 0;
        let mut count = 0;
        for (i, pixel) in image.rgba.chunks_exact(4).enumerate() {
            if pixel[0] > 0 {
                x += i % 96;
                count += 1;
            }
        }
        ensure!(count > 30, "mesh was not drawn");
        Ok(x as f32 / count as f32)
    }
    let model = Arc::new(Model::load(format!("{MESH}{CLIPS}").as_bytes(), None)?);
    let mut actor = ModelInstance::new(model);
    actor.select(0, false, None)?;
    let a = center(actor.step(Duration::ZERO)?)?;
    let b = center(actor.step(Duration::from_secs(1))?)?;
    assert!(b - a > 25., "expected horizontal motion, got {a} -> {b}");
    Ok(())
}

#[test]
fn binary_motion_binds_to_a_text_mesh() -> Result<()> {
    fn token(b: &mut Vec<u8>, t: u16) {
        b.extend(t.to_le_bytes());
    }
    fn name(b: &mut Vec<u8>, s: &str) {
        token(b, 1);
        b.extend((s.len() as u32).to_le_bytes());
        b.extend(s.as_bytes());
    }
    fn int(b: &mut Vec<u8>, n: u32) {
        token(b, 3);
        b.extend(n.to_le_bytes());
    }
    let mut b = b"xof 0303bin 0032".to_vec();
    name(&mut b, "AnimationSet");
    name(&mut b, "single");
    token(&mut b, 10);
    name(&mut b, "Animation");
    token(&mut b, 10);
    token(&mut b, 10);
    name(&mut b, "root");
    token(&mut b, 11);
    name(&mut b, "AnimationKey");
    token(&mut b, 10);
    for v in [2, 1, 0, 3] {
        int(&mut b, v);
    }
    token(&mut b, 7);
    b.extend(3u32.to_le_bytes());
    for v in [0.5f32, 0., 1.] {
        b.extend(v.to_le_bytes());
    }
    for _ in 0..3 {
        token(&mut b, 11);
    }
    let model = Model::load(MESH.as_bytes(), Some(&b))?;
    assert_eq!(model.clips()[0].name, "single");
    near(first(model.sample(Some(0), 0.)?), [-0.1, -0.3, -1.]);
    b.pop();
    assert!(Model::load(MESH.as_bytes(), Some(&b)).is_err());
    Ok(())
}

#[test]
fn rotation_and_scale_keys_do_not_replace_translation() -> Result<()> {
    let motion = br#"xof 0302txt 0032
        AnimationSet turn {Animation {{hinge}
        AnimationKey {0;2;0;4;1,0,0,0;;,10;4;0,0,0,1;;;}
        AnimationKey {1;2;0;3;1,1,1;;,10;3;2,3,1;;;}
        }}"#;
    let model = Model::load(MESH.as_bytes(), Some(motion))?;
    near(first(model.sample(Some(0), 10.)?), [4.2, 0.9, 0.]);
    near(first(model.sample(None, 0.)?), [-0.6, -0.3, 0.]);
    Ok(())
}

#[test]
fn legacy_native_extension_records_preserve_target_names_and_parameters() -> Result<()> {
    use crate::tracks::{TextureMode, Tracks};
    let native = br#"xof 0302txt 0032
MaterialAnimationSet warm {
 MaterialAnimation paint {
  {panel}
  MaterialAnimationKey {
   8;
   1.;0.;0.5;1.;;
   12.;
   0.;0.;0.;;
   0.;0.1;0.;;
  }
 }
}
TextureAnimationSet tiles {
 TextureAnimation {
  {panel}
  2; // mode
  4;
  2;
  -1;
  1;
  7;
  3;
  0;
  -5;
  1;
 }
}
LightAnimationSet lamp {
 LightAnimation {
  {point}
  LightAnimationKey {
   11;
   0.1;0.5;1.;;
   0.25;;
   1.;5.;;
  }
 }
}
"#;
    let tracks = Tracks::read(native)?;
    assert_eq!(tracks.materials[0].target, b"panel");
    assert_eq!(tracks.materials[0].set, b"warm");
    assert_eq!(tracks.materials[0].name, b"paint");
    assert_eq!(tracks.materials[0].data[0].time, 8);
    assert_eq!(tracks.materials[0].data[0].diffuse, [1., 0., 0.5, 1.]);
    assert_eq!(tracks.textures[0].data.mode, TextureMode::Once);
    assert_eq!(tracks.textures[0].data.patterns, [4, 2]);
    assert_eq!(tracks.textures[0].data.parameters, [-5, 1]);
    assert_eq!(tracks.lights[0].data[0].pair, [1., 5.]);
    assert_eq!(tracks.lights[0].target, b"point");
    let text = std::str::from_utf8(native)?;
    for bad in [
        text.replace("2; // mode", "9;"),
        text.replace("12.;", "NaN;"),
        text.replace("{point}", "{}"),
        text.trim_end_matches('\n')
            .trim_end_matches('}')
            .to_string(),
    ] {
        assert!(Tracks::read(bad.as_bytes()).is_err());
    }
    Ok(())
}
