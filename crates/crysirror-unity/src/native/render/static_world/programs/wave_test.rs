// SPDX-License-Identifier: MPL-2.0
//! Synthetic vertex displacement. The wave equation lives only in the test
//! material. Runtime draws continue to use the supplied vertex program.
use super::*;
use std::{fs, path::PathBuf, process::Command};

#[test]
#[ignore = "requires CRYSIRROR_WAVE_PLAYER, CRYSIRROR_WAVE_OUTPUT and a GPU"]
fn animated_array_drives_vertex_displacement() -> Result<()> {
    use crysirror_scene::model::Geometry;
    let root = PathBuf::from(std::env::var("CRYSIRROR_WAVE_OUTPUT")?);
    let player = std::env::var("CRYSIRROR_WAVE_PLAYER")?;
    fs::create_dir_all(root.join("assets"))?;
    let mut vertices = Vec::<f32>::new();
    for i in 0..64 {
        let left = i as f32 / 32. - 1.;
        let right = left + 1. / 32.;
        for (x, y) in [
            (left, -1.),
            (left, 0.),
            (right, 0.),
            (left, -1.),
            (right, 0.),
            (right, -1.),
        ] {
            vertices.extend([x, y, 0.5, 1.]);
        }
    }
    let bytes = vertices
        .iter()
        .flat_map(|v| v.to_le_bytes())
        .collect::<Vec<_>>();
    let pkg = ProgramPackage {
        vertex: r#"struct Params { time: vec4f, waves: array<vec4f,2> }
@group(0) @binding(0) var<uniform> u:Params;
@vertex fn vs_main(@location(0) p:vec4f)->@builtin(position) vec4f {
    var y=p.y;
    if y==0. {
        for(var i=0;i<2;i++){
            let w=u.waves[i];
            y+=w.x*sin(p.x*w.y+u.time.y*w.z+w.w);
        }
    }
    return vec4f(p.x,y,p.zw);
}"#
        .into(),
        fragment: "@fragment fn fs_main()->@location(0) vec4f{return vec4f(0.,0.6,1.,1.);}".into(),
        streams: vec![sp::VertexStream {
            stride: 16,
            attributes: vec![sp::Attribute {
                location: 0,
                format: sp::AttributeFormat::Float32x4,
                offset: 0,
            }],
            bytes: [0, bytes.len() as u32],
        }],
        vertex_count: (vertices.len() / 4) as u32,
        indices: None,
        skin: None,
        bindings: vec![BindingLayout::Uniform {
            group: 0,
            binding: 0,
            size: 3,
        }],
    };
    fs::write(
        root.join("assets/surface.glb"),
        sp::encode_package(&pkg, &bytes)?,
    )?;
    let mut masks = Vec::new();
    for (i, (time, amplitude)) in [(0., 0.2), (1., 0.2), (1., 0.), (0., 0.2)]
        .into_iter()
        .enumerate()
    {
        let frame = Frame {
            object_lights: Default::default(),
            wind: vec![],
            points: vec![],
            anisotropic: 1,
            soft_particles: false,
            scene: 0,
            view: Mat4::IDENTITY,
            projection: Mat4::IDENTITY,
            camera_projection: Mat4::IDENTITY,
            camera: Vec3::ZERO,
            near: 0.1,
            far: 100.,
            screen: [128., 64.],
            time,
            delta: 0.016,
            directionals: Default::default(),
            shadows: None,
            ambient: [Vec4::ZERO; 3],
            radiance: None,
            fog_color: Vec4::ZERO,
            fog_params: Vec4::ZERO,
            fog_keyword: None,
            linear: true,
            keywords: 0,
        };
        let mut words = vec![0; 12];
        let p = Param {
            name: "_Time".into(),
            offset: 0,
            array: 0,
            kind: ParamKind::Vector { dim: 4 },
            ty: 0,
        };
        write(
            &mut words,
            &p,
            &builtin(&p.name, &frame, None, Mat4::IDENTITY, &[Vec4::ZERO; 7]).unwrap(),
        );
        write_array(
            &mut words,
            &Param {
                name: "_Waves".into(),
                offset: 16,
                array: 2,
                ..p
            },
            &[0.12, 5., 1., 0., amplitude, 9., 2., 0.],
        );
        let spec = ProgramSpec {
            package: "surface.glb".into(),
            uniforms: vec![sp::UniformData {
                group: 0,
                binding: 0,
                words,
            }],
            textures: vec![],
            samplers: vec![],
            shared: Vec::new(), skin: None,
            queue: 2000,
            state: sp::ProgramState {
                blend: None,
                write_mask: 15,
                depth_compare: sp::Compare::LessEqual,
                depth_write: true,
                cull: sp::Cull::None,
                depth_bias: 0,
                depth_bias_slope: 0.,
            },
        };
        let project = serde_json::json!({"schema":2,"name":"wave","content_revision":"1","canvas":[128,64],"assets":"assets","background":[0,0,0,255],"clients":[{"name":"test","adapter":"crysirror-script-v1","game":"static","systems":{
           "entities":[{"id":1,"name":"surface","geometry":Geometry::Program(spec)}],
           "environment":{"show_sky":false,"sun":null,"bloom":0,"temporal_aa":false,"ambient_occlusion":0,"tonemap":"none","raster_quality":{"samples":1}}
        }}]});
        let input = root.join(format!("phase-{i}.json"));
        let output = root.join(format!("phase-{i}.png"));
        fs::write(&input, serde_json::to_vec(&project)?)?;
        let run = Command::new(&player)
            .arg("render")
            .arg(&input)
            .arg("--output")
            .arg(&output)
            .args(["--frames", "3", "--data-dir"])
            .arg(root.join("qa"))
            .output()?;
        ensure!(
            run.status.success(),
            "{}",
            String::from_utf8_lossy(&run.stderr)
        );
        let image = crysirror_image::decode_standard(&fs::read(output)?)?;
        let mask = image
            .rgba
            .chunks_exact(4)
            .map(|p| p[2] > 128)
            .collect::<Vec<_>>();
        ensure!(
            (3000..5000).contains(&mask.iter().filter(|x| **x).count()),
            "expected a half-covered frame"
        );
        masks.push(mask);
    }
    for i in 0..2 {
        let delta = masks[i]
            .iter()
            .zip(&masks[i + 1])
            .filter(|(a, b)| a != b)
            .count();
        eprintln!("wave change {i}: {delta} pixels");
        ensure!(delta > 200, "missing vertex response");
    }
    assert_eq!(masks[0], masks[3]);
    Ok(())
}
