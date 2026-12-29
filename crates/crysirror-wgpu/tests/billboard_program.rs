// SPDX-License-Identifier: MPL-2.0
//! Synthetic CPU emitter and transparent pass, without any installed game.
use crysirror_core::service::InputFrame;
use crysirror_runtime::Runtime;
use crysirror_scene::{model::Geometry, program::*};
use crysirror_vfx::*;
use crysirror_wgpu::{Gpu, Renderer};
use serde_json::json;
use std::{fs, sync::Arc};

#[test]
#[ignore = "requires an offscreen GPU adapter"]
fn billboard_samples_scene_and_carries_color_sheet_and_live_geometry() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path();
    fs::create_dir(dir.join("assets")).unwrap();
    let package=ProgramPackage{
        vertex:r#"
struct Out { @builtin(position) pos:vec4f, @location(0) data:vec4f, }
@vertex fn vs_main(@location(0) p:vec4f,@location(1) color:vec4f,@location(2) uv:vec4f,@location(3) next:vec4f)->Out {
    return Out(vec4f(-p.x,p.y,0.2,1.),vec4f(color.r,uv.x,next.z,1.));
}"#.into(),
        fragment:r#"
@group(1) @binding(0) var opaque:texture_2d<f32>;
@group(1) @binding(1) var reversed:texture_2d<f32>;
@fragment fn fs_main(@builtin(position) p:vec4f,@location(0) data:vec4f)->@location(0) vec4f {
    let other=textureLoad(opaque,vec2i(8,i32(p.y)),0);
    let wall=textureLoad(reversed,vec2i(8,32),0).r;
    let sky=textureLoad(reversed,vec2i(56,32),0).r;
    return vec4f(data.r,select(0.,other.g,wall>sky),data.g*data.b,1.);
}"#.into(),
        bindings:(0..2).map(|binding|BindingLayout::Texture{group:1,binding,dim:TextureKind::D2,sample:TextureSample::Float}).collect(),
        streams:(0..4).map(|i|VertexStream{stride:16,attributes:vec![Attribute{location:i,format:AttributeFormat::Float32x4,offset:0}],bytes:[i*48,(i+1)*48]}).collect(),
        indices:None,vertex_count:3,skin:None,
    };
    fs::write(
        dir.join("assets/bill.glb"),
        encode_package(&package, &[0; 192]).unwrap(),
    )
    .unwrap();
    let program = ProgramSpec {
        package: "bill.glb".into(),
        uniforms: vec![],
        samplers: vec![],
        queue: 3000,
        textures: [SceneTexture::Color, SceneTexture::ReversedDepth]
            .into_iter()
            .enumerate()
            .map(|(binding, scene)| TextureData {
                group: 1,
                binding: binding as u32,
                image: None,
                srgb: false,
                scene: Some(scene),
                bottom_up: false,
                fallback: [0.; 4],
            })
            .collect(),
        state: ProgramState {
            blend: None,
            write_mask: 15,
            depth_compare: Compare::Always,
            depth_write: false,
            cull: Cull::Back,
            depth_bias: 0,
            depth_bias_slope: 0.,
        },
        shared: Vec::new(), skin: None,
    };
    let curve = |x| MotionRange {
        first: MotionTrack::Constant(x),
        second: None,
    };
    let anim = AnimatedSprite {
        seed: 1,
        sheet: Some(SpriteSheet {
            start: curve(0.),
            phase: curve(0.75),
            cycles: 1.,
            row: None,
            flip: [0.; 2],
        }),
        program: Some(BillboardProgram {
            entity: 3,
            channels: vec![
                BillboardChannel::Position,
                BillboardChannel::Color,
                BillboardChannel::Uv,
                BillboardChannel::NextUvBlend,
            ],
            mirror_x: true,
            velocity_stretch: Some([1., 0.25]),
        }),
    };
    let emitter = EmitterSpec {
        render: RenderSpec::Sprite {
            texture: None,
            columns: 2,
            rows: 1,
            frames: 2,
            fps: 0.,
            soft_distance: 0.,
            triplanar_coverage: Some(SpriteCoverage::Animated(Box::new(anim))),
            blend: BlendMode::Alpha,
            facing: FacingMode::Camera,
        },
        explicit: Some(vec![Particle {
            id: 1,
            position: [0.5, 0., 0.],
            previous_position: [0.; 3],
            velocity: [0.; 3],
            age: 0.25,
            lifetime: 1.,
            size: [0.5, 0.5],
            color: [0.25, 0., 0., 1.],
            rotation: 0.,
            ribbon_id: 0,
        }]),
        ..Default::default()
    };
    let mut system = SystemSpec {
        emitters: vec![emitter],
        ..Default::default()
    };
    let project = json!({"schema":2,"name":"particles","content_revision":"1","canvas":[64,64],"assets":"assets",
    "clients":[{"name":"game","adapter":"crysirror-script-v1","game":"static","systems":{
        "environment":{"sun":null,"show_sky":false,"intensity":0,"bloom":0,"ambient_occlusion":0,"temporal_aa":false,"tonemap":"none","raster_quality":{"samples":1}},
        "entities":[
          {"id":1,"name":"green","geometry":{"kind":"cube"},"transform":{"translation":[-0.5,0,0],"scale":[1,2,0.1]},"material":{"unlit":true,"base_color_factor":[0,1,0,1]}},
          {"id":2,"name":"emitter","vfx":system},
          {"id":3,"name":"pass","geometry":Geometry::Program(program)}
        ]}}]});
    let input = dir.join("project.json");
    fs::write(&input, serde_json::to_vec(&project).unwrap()).unwrap();
    let mut rt = Runtime::load(&input, &dir.join("qa")).unwrap();
    let camera: crysirror_scene::ServiceBatch = serde_json::from_value(json!({"world":[
        {"op":"set_camera","camera":{"eye":[0,0,5],"target":[0,0,0],"up":[0,1,0],"near":0.1,"far":100,"fov_y_degrees":60,"orthographic":[-1,1,1,-1]}}
    ]})).unwrap();
    rt.host
        .engine
        .submit(rt.client_id("game").unwrap(), &camera)
        .unwrap();
    let gpu = Arc::new(pollster::block_on(Gpu::request(&wgpu::Instance::default(), None)).unwrap());
    let mut renderer = Renderer::new(gpu, wgpu::TextureFormat::Rgba8UnormSrgb);
    for frame in 0..4 {
        if frame > 0 {
            let particles = system.emitters[0].explicit.as_mut().unwrap();
            if frame == 1 {
                particles[0].position[0] = 0.125;
            } else if frame == 2 {
                particles[0].position[0] = 0.5;
                particles[0].velocity = [2., 0., 0.];
                particles[0].size = [0.125, 0.125];
                let RenderSpec::Sprite { facing, .. } = &mut system.emitters[0].render else {
                    unreachable!()
                };
                *facing = FacingMode::Velocity;
            } else {
                particles.clear();
            }
            let batch: crysirror_scene::ServiceBatch =
                serde_json::from_value(json!({"world":[{"op":"set_vfx","id":2,"vfx":system}]}))
                    .unwrap();
            rt.host
                .engine
                .submit(rt.client_id("game").unwrap(), &batch)
                .unwrap();
        }
        rt.tick(17, InputFrame::default()).unwrap();
        rt.finish_vfx_offline().unwrap();
        let scene = rt.render_pbr().unwrap().unwrap();
        renderer.set_pbr_scene(Some(scene)).unwrap();
        let image = renderer
            .capture(
                &rt.host.scene,
                &mut rt.assets,
                rt.project.canvas,
                rt.project.background,
            )
            .unwrap();
        let first = image.get_pixel(48, 32).0;
        let second = image.get_pixel(36, 32).0;
        eprintln!(
            "frame {frame} left {:?} first {first:?} second {second:?}",
            image.get_pixel(8, 32).0
        );
        let lit =
            |p: [u8; 4]| (130..146).contains(&p[0]) && p[1] > 245 && (155..175).contains(&p[2]);
        if frame == 2 {
            // The long axis follows X. A camera-facing card would light the
            // second probe and miss the first. Blue varies with the UV.
            assert!(image.get_pixel(55, 32).0[1] > 245);
            assert_eq!(image.get_pixel(48, 39).0, [0, 0, 0, 255]);
            continue;
        }
        assert_eq!(lit(first), frame == 0);
        assert_eq!(lit(second), frame == 1);
        if frame != 0 {
            assert_eq!(first, [0, 0, 0, 255]);
        }
        if frame != 1 {
            assert_eq!(second, [0, 0, 0, 255]);
        }
    }
}
