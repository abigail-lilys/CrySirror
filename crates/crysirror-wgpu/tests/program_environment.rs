// SPDX-License-Identifier: MPL-2.0
//! Synthetic sky and refractive surface. Test the shared program renderer
//! independently of any particular Unity material, game or script.
use crysirror_runtime::Runtime;
use crysirror_scene::{
    model::Geometry,
    program::{
        cube::{Compression, Cube},
        *,
    },
};
use crysirror_wgpu::{Gpu, Renderer};
use serde_json::json;
use std::{fs, path::Path, sync::Arc};

fn pass(assets: &Path, surface: bool) -> ProgramSpec {
    let mut bindings = vec![
        BindingLayout::Texture {
            group: 1,
            binding: 0,
            dim: TextureKind::Cube,
            sample: TextureSample::Float,
        },
        BindingLayout::Sampler {
            group: 1,
            binding: 1,
            comparison: false,
        },
    ];
    let mut textures = vec![TextureData {
        group: 1,
        binding: 0,
        image: Some("directions.glb".into()),
        srgb: false,
        scene: None,
        bottom_up: false,
        fallback: [0.; 4],
    }];
    let common = r#"
@group(1) @binding(0) var environment: texture_cube<f32>;
@group(1) @binding(1) var filtering: sampler;
"#;
    let (name, source, depth) = if surface {
        bindings.push(BindingLayout::Texture {
            group: 1,
            binding: 2,
            dim: TextureKind::D2,
            sample: TextureSample::Float,
        });
        textures.push(TextureData {
            group: 1,
            binding: 2,
            image: None,
            srgb: false,
            scene: Some(SceneTexture::Color),
            bottom_up: false,
            fallback: [0.; 4],
        });
        (
            "surface.glb",
            r#"
@group(1) @binding(2) var background: texture_2d<f32>;
@fragment fn fs_main(@builtin(position) p:vec4f)->@location(0) vec4f {
    if p.y < 32. { discard; }
    let through=textureLoad(background,vec2i(63-i32(p.x),i32(p.y)),0).rgb;
    let reflected=textureSampleLevel(environment,filtering,vec3f(0,1,0),1.).rgb;
    return vec4f(0.5*through+0.125*reflected,1.);
}"#,
            0.5f32,
        )
    } else {
        (
            "sky.glb",
            r#"
@fragment fn fs_main(@builtin(position) p:vec4f)->@location(0) vec4f {
    return textureSampleLevel(environment,filtering,vec3f(p.x-32.,0.,1.),0.);
}"#,
            1.0f32,
        )
    };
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
        queue: if surface { 3000 } else { 1000 },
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
fn sky_color_is_visible_to_refraction_and_hdr_reflection_keeps_its_mip() {
    let root = tempfile::tempdir().unwrap();
    let assets = root.path().join("assets");
    fs::create_dir(&assets).unwrap();
    let cube = Cube {
        edge: 2,
        levels: 2,
        format: Compression::Rgba16Float,
    };
    let mut bytes = Vec::new();
    for face in 0..6 {
        for texel in 0..5 {
            let rgb = match (face, texel) {
                (0, 0..4) => [1., 0., 0.],
                (1, 0..4) => [0., 0., 1.],
                (2, 4) => [0., 4., 0.],
                _ => [0.; 3],
            };
            for v in rgb.into_iter().chain([1.]) {
                bytes.extend(half::f16::from_f32(v).to_le_bytes());
            }
        }
    }
    fs::write(assets.join("directions.glb"), cube.encode(&bytes).unwrap()).unwrap();
    let project = json!({"schema":2,"name":"environment","content_revision":"1","canvas":[64,64],"assets":"assets",
    "clients":[{"name":"game","adapter":"crysirror-script-v1","game":"static","systems":{
        "environment":{"sun":null,"show_sky":false,"intensity":0,"bloom":0,"ambient_occlusion":0,"temporal_aa":false,"tonemap":"none","raster_quality":{"samples":1}},
        "entities":[{"id":1,"name":"sky","geometry":Geometry::Program(pass(&assets,false))},{"id":2,"name":"surface","geometry":Geometry::Program(pass(&assets,true))}]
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
        (8, 8, [0, 0, 255, 255]),
        (56, 8, [255, 0, 0, 255]),
        (8, 56, [188, 188, 0, 255]),
        (56, 56, [0, 188, 188, 255]),
    ] {
        let actual = image.get_pixel(x, y).0;
        eprintln!("({x}, {y}) {actual:?}");
        assert!(
            actual.iter().zip(expected).all(|(a, b)| a.abs_diff(b) <= 2),
            "{actual:?} vs {expected:?}"
        );
    }
}

#[test]
#[ignore = "requires offscreen GPU"]
fn material_sky_programs_write_only_their_own_camera_target() -> anyhow::Result<()> {
    let dir=tempfile::tempdir()?;
    let assets=dir.path().join("assets");
    fs::create_dir(&assets)?;
    let build=|name:&str,target:ProgramTarget,body:&str,samples_planar:bool|->anyhow::Result<ProgramSpec>{
        let depth=if samples_planar {0.5} else {1.};
        let vertices=[[-1.,-1.,depth,1.],[-1.,3.,depth,1.],[3.,-1.,depth,1.]];
        let mut bindings=Vec::new();
        let mut textures=Vec::new();
        if samples_planar {
            bindings.push(BindingLayout::Texture{group:1,binding:0,dim:TextureKind::D2,sample:TextureSample::Float});
            textures.push(TextureData{group:1,binding:0,image:None,srgb:false,
                scene:Some(SceneTexture::PlanarColor),fallback:[0.;4],bottom_up:false});
        }
        let package=ProgramPackage{
            vertex:"@vertex fn vs_main(@location(0) pos:vec4f)->@builtin(position) vec4f { return pos; }".into(),
            fragment:body.into(),bindings,
            streams:vec![VertexStream{stride:16,bytes:[0,48],attributes:vec![
                Attribute{location:0,format:AttributeFormat::Float32x4,offset:0}
            ]}],
            indices:None,vertex_count:3,skin:None,
        };
        fs::write(assets.join(name),encode_target_package(&package,bytemuck::cast_slice::<[f32;4],u8>(&vertices),target)?)?;
        Ok(ProgramSpec{package:name.into(),queue:if samples_planar{3000}else{1000},textures,
            uniforms:Vec::new(),samplers:Vec::new(),shared: Vec::new(), skin:None,state:ProgramState{blend:None,write_mask:15,
                depth_compare:Compare::LessEqual,depth_write:false,cull:Cull::None,depth_bias:0,depth_bias_slope:0.}})
    };
    let primary=build("main.glb",ProgramTarget::PrimarySky,
        "@fragment fn fs_main()->@location(0) vec4f{return vec4f(1.,0.,0.,1.);}",false)?;
    let mirror=build("mirror.glb",ProgramTarget::PlanarSky,
        "@fragment fn fs_main()->@location(0) vec4f{return vec4f(0.,1.,0.,1.);}",false)?;
    let receiver=build("receiver.glb",ProgramTarget::Scene,r#"
        @group(1) @binding(0) var mirror:texture_2d<f32>;
        @fragment fn fs_main(@builtin(position) p:vec4f)->@location(0) vec4f {
            if p.y < 32. {discard;}
            return textureLoad(mirror,vec2i(p.xy),0);
        }
    "#,true)?;
    let project=json!({"schema":2,"name":"separate camera materials","content_revision":"1","canvas":[64,64],"assets":"assets",
        "clients":[{"name":"game","adapter":"crysirror-script-v1","game":"static","systems":{
        "environment":{"sun":null,"show_sky":true,"intensity":0,"bloom":0,"ambient_occlusion":0,"temporal_aa":false,"tonemap":"none",
            "planar_reflection":[0.,1.,0.,0.],"raster_quality":{"samples":1}},
        "entities":[{"id":1,"name":"primary","geometry":Geometry::Program(primary)},
            {"id":2,"name":"planar","geometry":Geometry::Program(mirror)},
            {"id":3,"name":"receiver","geometry":Geometry::Program(receiver)}]
    }}]});
    let project_path=dir.path().join("project.json");
    fs::write(&project_path,serde_json::to_vec(&project)?)?;
    let mut rt=Runtime::load(&project_path,&dir.path().join("qa"))?;
    rt.tick(17,Default::default())?;
    let gpu=Arc::new(pollster::block_on(Gpu::request(&wgpu::Instance::default(),None))?);
    let mut renderer=Renderer::new(gpu,wgpu::TextureFormat::Rgba8UnormSrgb);
    renderer.set_pbr_scene(rt.render_pbr()?)?;
    let frame=renderer.capture(&rt.host.scene,&mut rt.assets,rt.project.canvas,rt.project.background)?;
    assert_eq!(frame.get_pixel(8,8).0,[255,0,0,255],"primary pass");
    assert_eq!(frame.get_pixel(8,56).0,[0,255,0,255],"planar target sampled by actual material draw");
    Ok(())
}

/// The native receiver must see this frame's real world-mesh casters and
/// lookup bank. No generic sun, background pixels, or standalone atlas test
/// can satisfy this end-to-end renderer check.
#[test]
#[ignore = "requires a real GPU adapter"]
fn native_sun_receiver_samples_real_mesh_and_drops_stale_atlas() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let assets = dir.path().join("assets");
    fs::create_dir(&assets)?;
    let vertices: [[f32; 4]; 3] = [[-1.,-1.,0.,1.],[-1.,3.,0.,1.],[3.,-1.,0.,1.]];
    let package = ProgramPackage {
        vertex: "@vertex fn vs_main(@location(0) p:vec4f)->@builtin(position) vec4f { return p; }".into(),
        fragment: r#"
            @group(1) @binding(0) var sun_depth:texture_depth_2d;
            @group(1) @binding(1) var compare_depth:sampler_comparison;
            @group(1) @binding(2) var sun_lookup:texture_2d<f32>;
            @fragment fn fs_main(@builtin(position) p:vec4f)->@location(0) vec4f {
                let tile = u32(p.x)/16u;
                let at = vec2f(f32(tile%2u),f32(tile/2u))*0.5 + vec2f(0.25);
                let vis = textureSampleCompareLevel(sun_depth,compare_depth,at,0.6);
                let value = textureLoad(sun_lookup,vec2i(i32(tile),0),0).x;
                return vec4f(vis,value,0.,1.);
            }
        "#.into(),
        bindings: vec![
            BindingLayout::Texture { group: 1, binding: 0, dim: TextureKind::D2, sample: TextureSample::Depth },
            BindingLayout::Sampler { group: 1, binding: 1, comparison: true },
            BindingLayout::Texture { group: 1, binding: 2, dim: TextureKind::D2, sample: TextureSample::Float },
        ],
        streams: vec![VertexStream { stride:16, bytes:[0,48], attributes:vec![
            Attribute { location:0, format: AttributeFormat::Float32x4, offset:0 }
        ]}],
        indices: None, vertex_count: 3, skin: None,
    };
    fs::write(assets.join("native-sun.glb"), encode_package(&package,bytemuck::cast_slice(&vertices))?)?;
    let spec = ProgramSpec {
        package: "native-sun.glb".into(),
        queue: 3000,
        uniforms: vec![],
        textures: [(0,SceneTexture::NativeSunAtlasDepth), (2,SceneTexture::NativeSunAtlasLookup)]
            .into_iter().map(|(binding,kind)| TextureData { group:1, binding,
                scene:Some(kind), image:None, fallback:[0.;4], srgb:false, bottom_up:false }).collect(),
        samplers: vec![SamplerSpec { group:1,binding:1,mag:Filter::Nearest,min:Filter::Nearest,mip:Filter::Nearest,
            address:[Address::Clamp;3],compare:Some(Compare::LessEqual),anisotropy:1 }],
        state: ProgramState { blend:None,write_mask:15,depth_compare:Compare::Always,depth_write:false,
            cull:Cull::None,depth_bias:0,depth_bias_slope:0. },
        shared: Vec::new(), skin: None,
    };
    let project = json!({"schema":2,"name":"real native sun casters","content_revision":"1","canvas":[64,64],"assets":"assets",
        "clients":[{"name":"game","adapter":"crysirror-script-v1","game":"static","systems":{
            "environment":{"sun":null,"show_sky":false,"intensity":0,"bloom":0,"ambient_occlusion":0,"temporal_aa":false,"tonemap":"none","raster_quality":{"samples":1}},
            "entities":[{"id":1,"name":"real caster","geometry":{"kind":"cube"},"shadow_casting":"only",
                "transform":{"translation":[0.,0.,0.5],"rotation_degrees":[0,0,0],"scale":[0.8,0.8,0.2]}},
                {"id":2,"name":"typed receiver","geometry":Geometry::Program(spec)}]
        }}]});
    let project_path = dir.path().join("project.json");
    fs::write(&project_path,serde_json::to_vec(&project)?)?;
    let mut rt = Runtime::load(&project_path,&dir.path().join("state"))?;
    rt.tick(17,Default::default())?;
    let mut scene = rt.render_pbr()?.expect("native PBR caster scene");
    let gpu = Arc::new(pollster::block_on(Gpu::request(&wgpu::Instance::default(),None))?);
    let mut renderer = Renderer::new(gpu,wgpu::TextureFormat::Rgba8UnormSrgb);
    let clip = |x, z| glam::Mat4::from_translation(glam::Vec3::new(x,0.,z)).to_cols_array_2d();
    scene.environment.native_sun_atlas = Some(crysirror_scene::view::NativeSunAtlas {
        camera: scene.camera.clone(),
        canvas: rt.project.canvas,
        view_proj_columns:[clip(0.,0.),clip(0.,0.3),clip(3.,0.),clip(0.,-0.1)],
        lookup:[[0.1,0.,0.,0.],[0.2,0.,0.,0.],[0.3,0.,0.,0.],[0.4,0.,0.,0.]],
    });
    renderer.set_pbr_scene(Some(scene.clone()))?;
    let lit = renderer.capture(&rt.host.scene,&mut rt.assets,rt.project.canvas,rt.project.background)?;
    let read = |frame:&image::RgbaImage| [8,24,40,56].map(|x| frame.get_pixel(x,32).0);
    let first = read(&lit);
    assert_eq!(first.map(|c| c[0]),[0,255,255,0],"{first:?}");
    assert!(first.windows(2).all(|c|c[0][1]<c[1][1]),"{first:?}");
    scene.environment.native_sun_atlas = None;
    renderer.set_pbr_scene(Some(scene))?;
    let off = renderer.capture(&rt.host.scene,&mut rt.assets,rt.project.canvas,rt.project.background)?;
    assert!(read(&off).iter().all(|p| p[1] == 0),"stale typed atlas sampled after packet removal");
    Ok(())
}
