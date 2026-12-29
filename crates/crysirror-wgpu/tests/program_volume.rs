// SPDX-License-Identifier: MPL-2.0
//! Check slice order and mip addressing on the shared renderer.
use crysirror_runtime::Runtime;
use crysirror_scene::{
    model::Geometry,
    program::{volume::Volume, *},
};
use crysirror_wgpu::{Gpu, Renderer};
use serde_json::json;
use std::{fs, path::Path, sync::Arc};

fn pass(assets: &Path) -> ProgramSpec {
    let bindings = vec![
        BindingLayout::Texture {
            group: 1,
            binding: 0,
            dim: TextureKind::D3,
            sample: TextureSample::Float,
        },
        BindingLayout::Sampler {
            group: 1,
            binding: 1,
            comparison: false,
        },
    ];
    let textures = vec![TextureData {
        group: 1,
        binding: 0,
        image: Some("voxels.glb".into()),
        srgb: false,
        scene: None,
        bottom_up: false,
        fallback: [0.; 4],
    }];
    let common = r#"
@group(1) @binding(0) var environment: texture_3d<f32>;
@group(1) @binding(1) var filtering: sampler;
"#;
    let name = "volume.glb";
    let depth = 0.5f32;
    let source = r#"
@fragment fn fs_main(@builtin(position) p: vec4f) -> @location(0) vec4f {
    let z=select(0.25,0.75,p.x>32.);
    let mip=select(0.,1.,p.y>32.);
    return textureSampleLevel(environment,filtering,vec3f(0.5,0.5,z),mip);
}"#;
    let vertices = [
        [-1., -1., depth, 1.],
        [-1., 3., depth, 1.],
        [3., -1., depth, 1.],
    ];
    let package = ProgramPackage {
        vertex: "@vertex fn vs_main(@location(0) p:vec4f)->@builtin(position) vec4f {return p;}"
            .into(),
        fragment: format!("{common}{source}"),
        bindings,
        streams: vec![VertexStream {
            stride: 16,
            attributes: vec![Attribute {
                location: 0,
                format: AttributeFormat::Float32x4,
                offset: 0,
            }],
            bytes: [0, 48],
        }],
        indices: None,
        vertex_count: 3,
        skin: None,
    };
    fs::write(
        assets.join(name),
        encode_package(&package, bytemuck::cast_slice(&vertices)).unwrap(),
    )
    .unwrap();
    ProgramSpec {
        package: name.into(),
        uniforms: vec![],
        textures,
        queue: 1000,
        samplers: vec![SamplerSpec {
            group: 1,
            binding: 1,
            mag: Filter::Nearest,
            min: Filter::Nearest,
            mip: Filter::Nearest,
            address: [Address::Clamp; 3],
            compare: None,
            anisotropy: 1,
        }],
        state: ProgramState {
            blend: None,
            write_mask: 15,
            depth_compare: Compare::LessEqual,
            depth_write: false,
            cull: Cull::Back,
            depth_bias: 0,
            depth_bias_slope: 0.,
        },
        shared: Vec::new(), skin: None,
    }
}

#[test]
#[ignore = "requires offscreen GPU"]
fn volume_mip_and_slices_reach_the_fragment_shader() {
    let root = tempfile::tempdir().unwrap();
    let assets = root.path().join("assets");
    fs::create_dir(&assets).unwrap();
    let volume = Volume {
        extent: [4, 2, 2],
        levels: 2,
    };
    // Two base slices plus one 2x1x1 mip with an independent color.
    let mut bytes = vec![];
    for color in [[255u8, 0, 0, 255], [0, 255, 0, 255]] {
        bytes.extend(color.repeat(8));
    }
    bytes.extend([0, 0, 255, 255].repeat(2));
    fs::write(assets.join("voxels.glb"), volume.encode(&bytes).unwrap()).unwrap();
    let project = json!({"schema":2,"name":"environment","content_revision":"1","canvas":[64,64],"assets":"assets",
    "clients":[{"name":"game","adapter":"crysirror-script-v1","game":"static","systems":{
        "environment":{"sun":null,"show_sky":false,"intensity":0,"bloom":0,"ambient_occlusion":0,"temporal_aa":false,"tonemap":"none","raster_quality":{"samples":1}},
        "entities":[{"id":1,"name":"volume","geometry":Geometry::Program(pass(&assets))}]
    }}]});
    let input = root.path().join("project.json");
    fs::write(&input, serde_json::to_vec(&project).unwrap()).unwrap();
    let mut rt = Runtime::load(&input, &root.path().join("qa")).unwrap();
    rt.tick(17, Default::default()).unwrap();
    let gpu = Arc::new(pollster::block_on(Gpu::request(&wgpu::Instance::default(), None)).unwrap());
    let mut renderer = Renderer::new(gpu, wgpu::TextureFormat::Rgba8UnormSrgb);
    renderer.set_pbr_scene(rt.render_pbr().unwrap()).unwrap();
    let image = renderer
        .capture(
            &rt.host.scene,
            &mut rt.assets,
            rt.project.canvas,
            rt.project.background,
        )
        .unwrap();
    for (x, y, expected) in [
        (8, 8, [255, 0, 0, 255]),
        (56, 8, [0, 255, 0, 255]),
        (8, 56, [0, 0, 255, 255]),
        (56, 56, [0, 0, 255, 255]),
    ] {
        assert_eq!(image.get_pixel(x, y).0, expected, "pixel ({x}, {y})");
    }
}
