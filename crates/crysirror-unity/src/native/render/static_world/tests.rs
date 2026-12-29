// SPDX-License-Identifier: MPL-2.0
use super::*;
use crate::managed::{Fields, Value as Field};
use crate::native::gfx::Pixels;
use crate::world6::TexEnv;
use glam::{Quat, Vec4};

fn fields(rows: &[(&str, Field)]) -> Fields {
    Fields(
        rows.iter()
            .map(|(k, v)| (k.to_string(), v.clone()))
            .collect(),
    )
}
pub(super) fn serialized_triangle() -> Fields {
    let pos = [[-1f32, -1., 0.], [0., 1., 0.], [1., -1., 0.]];
    let bytes: Vec<_> = pos
        .into_iter()
        .flatten()
        .flat_map(f32::to_le_bytes)
        .collect();
    let channel = Field::Struct(fields(&[("dimension", Field::Int(3))]));
    let vd = Field::Struct(fields(&[
        ("m_VertexCount", Field::Int(3)),
        ("m_DataSize", Field::Bytes(bytes)),
        ("m_Channels", Field::Array(vec![channel])),
    ]));
    fields(&[
        ("m_VertexData", vd),
        ("m_IndexBuffer", Field::Bytes(vec![0, 0, 1, 0, 2, 0])),
        (
            "m_SubMeshes",
            Field::Array(vec![Field::Struct(fields(&[(
                "indexCount",
                Field::Int(3),
            )]))]),
        ),
    ])
}
pub(super) fn geometry() -> Geometry {
    let mut m = UnityMaterial {
        shader: "Unlit/Texture".into(),
        ..Default::default()
    };
    m.textures.insert(
        "_MainTex".into(),
        TexEnv {
            texture: crate::PPtr {
                file_id: 0,
                path_id: 21,
            },
            scale: [1.; 2],
            offset: [0.; 2],
        },
    );
    Geometry {
        mesh: 14,
        level: 0,
        atlas: None,
        revision: 1,
        batch: None,
        materials: vec![Some(m)],
        textures: vec![(21, Some(5))],
        residual: Mat4::IDENTITY,
        rig: None,
    }
}

#[test]
fn serialized_mesh_uses_its_material_and_lands_in_the_unity_camera() {
    let decoded = crate::unity6::mesh(&serialized_triangle(), &|_| None).unwrap();
    let data = mesh::from_mesh6(&decoded);
    let rgba = [240, 28, 64, 255];
    let glb = model::build("triangle", &data, &geometry(), None, |id| {
        assert_eq!(id, 21);
        Ok(Some(Pixels {
            revision: 5,
            width: 1,
            height: 1,
            rgba: rgba.to_vec().into(),
        }))
    }, &mut model::ModelImages::embedded(&mut Default::default()))
    .unwrap()
    .unwrap();
    let model = crysirror_asset::pbr::load_pbr(&glb, |_| unreachable!()).unwrap();
    let p = &model.meshes[0][0];
    assert_eq!(p.indices, [0, 2, 1]);
    let material = &model.materials[p.material];
    assert!(material.unlit);
    assert_eq!(
        model.images[material.base_color_texture.unwrap()].levels[0],
        rgba
    );
    let unity =
        Mat4::from_rotation_translation(Quat::from_rotation_z(0.3), Vec3::new(1.5, 0.5, 6.));
    let (entity, residual) = split_transform(unity).unwrap();
    assert_eq!(residual, Mat4::IDENTITY);
    let v = camera::View {
        world_to_camera: Mat4::from_scale(Vec3::new(1., 1., -1.)),
        projection: Mat4::perspective_rh_gl(1., 2., 0.2, 50.),
        pixel: [0., 0., 400., 200.],
    };
    let c = camera_data(&v).unwrap();
    let world_view = Mat4::look_at_rh(c.eye.into(), c.target.into(), c.up.into());
    for (source, vertex) in data.positions.iter().zip(&p.vertices) {
        let clip = c.projection(2.)
            * world_view
            * entity.matrix()
            * Vec3::from_array(vertex.position).extend(1.);
        assert!(clip.z > 0. && clip.z < clip.w);
        let seen = Vec2::new((1. + clip.x / clip.w) * 200., (1. + clip.y / clip.w) * 100.);
        let expected = v
            .world_to_screen(unity.transform_point3(*source))
            .truncate();
        assert!(seen.abs_diff_eq(expected, 1e-4), "{seen} != {expected}");
    }
}

#[test]
fn sheared_parent_chain_and_layer_masks_are_preserved() {
    let matrix = Mat4::from_scale(Vec3::new(2., 1., 1.)) * Mat4::from_rotation_z(0.5);
    let (entity, residual) = split_transform(matrix).unwrap();
    let p = Vec3::new(1., 2., 3.);
    let mapped = entity
        .matrix()
        .transform_point3(x_mirror(residual.transform_point3(p)).into());
    assert!(mapped.abs_diff_eq(x_mirror(matrix.transform_point3(p)).into(), 1e-5));
    assert!(layer_matches(1 << 31, 31));
    assert!(!layer_matches(1 << 31, 0));
    assert!(!layer_matches(u32::MAX, -1));
}

#[test]
fn orthographic_camera_preserves_extents_and_rejects_oblique_projection() {
    let mut v = camera::View {
        world_to_camera: Mat4::IDENTITY,
        projection: Mat4::orthographic_rh_gl(-4., 8., -3., 5., 0.5, 250.),
        pixel: [0., 0., 320., 240.],
    };
    let c = camera_data(&v).unwrap();
    assert!(
        Vec4::from_array(c.orthographic.unwrap()).abs_diff_eq(Vec4::new(-4., 8., 5., -3.), 1e-5)
    );
    assert!((c.near - 0.5).abs() < 1e-4 && (c.far - 250.).abs() < 1e-3);
    v.projection.x_axis.z = 0.2;
    assert!(camera_data(&v).is_none());
}

#[test]
fn static_batch_range_and_absent_materials_do_not_publish_other_geometry() {
    let d = mesh::from_mesh6(&crate::unity6::mesh(&serialized_triangle(), &|_| None).unwrap());
    let mut g = geometry();
    g.materials = vec![Some(UnityMaterial {
        shader: "Standard".into(),
        ..Default::default()
    })];
    g.batch = Some((1, 1));
    assert!(model::build("bad-range", &d, &g, None, |_| unreachable!(), &mut model::ModelImages::embedded(&mut Default::default())).is_err());
    g.batch = Some((0, 1));
    g.materials.clear();
    assert!(
        model::build("empty", &d, &g, None, |_| unreachable!(), &mut model::ModelImages::embedded(&mut Default::default()))
            .unwrap()
            .is_none()
    );
}

pub(super) fn textured_triangle(
    data: &crate::native::gfx::MeshData,
    g: &Geometry,
    pose: Option<&AnimationState>,
) -> anyhow::Result<Vec<u8>> {
    model::build("triangle", data, g, pose, |_| {
        Ok(Some(Pixels {
            width: 1,
            height: 1,
            rgba: vec![255, 0, 0, 255].into(),
            revision: 1,
        }))
    }, &mut model::ModelImages::embedded(&mut Default::default()))?
    .context("triangle mesh was not emitted")
}

/// Use the player's real WorldView compositor and an isolated data directory.
pub(super) fn gpu_frame(
    glb: &[u8],
    transform: Transform,
    animation: Option<&AnimationState>,
) -> anyhow::Result<crysirror_image::ImageSurface> {
    use std::{
        fs,
        process::Command,
        time::{SystemTime, UNIX_EPOCH},
    };
    let player = std::env::var_os("CRYSIRROR_UNITY_TEST_PLAYER")
        .context("set CRYSIRROR_UNITY_TEST_PLAYER")?;
    let root = std::env::temp_dir().join(format!(
        "crysirror-mono-mesh-{}-{}",
        std::process::id(),
        SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos()
    ));
    let assets = root.join("assets");
    fs::create_dir_all(&assets)?;
    fs::write(assets.join("triangle.glb"), glb)?;
    let view = camera::View {
        world_to_camera: Mat4::from_scale(Vec3::new(1., 1., -1.)),
        projection: Mat4::perspective_rh_gl(1., 1., 0.2, 20.),
        pixel: [0., 0., 128., 128.],
    };
    let project = json!({"schema":2,"name":"Unity static mesh test","content_revision":"test-1","canvas":[128,128],"background":[0,0,0,255],"assets":"assets","scene3d":{"camera":camera_data(&view).unwrap(),"meshes":[]},"clients":[{"name":"game","adapter":"crysirror-script-v1","game":"static","systems":{
        "entities":[{"id":1,"name":"triangle","transform":transform,"animation":animation,"geometry":{"kind":"scene","asset":"triangle.glb"}}],
        "environment":{"show_sky":false,"bloom":0,"sun":null,"tonemap":"none","temporal_aa":false,"ambient_occlusion":0},
        "layers":[{"id":1,"order":[-10000,0],"rect":[0,0,128,128],"paint":{"kind":"solid","color":[0,0,255,255]}},
        {"id":2,"order":[-10000,1],"rect":[0,0,128,128],"paint":{"kind":"world_view"}}]
    }}]});
    let spec = root.join("project.json");
    fs::write(&spec, serde_json::to_vec(&project)?)?;
    let frame = root.join("frame.png");
    let out = Command::new(player)
        .arg("render")
        .arg(&spec)
        .arg("--output")
        .arg(&frame)
        .args(["--frames", "3"])
        .arg("--data-dir")
        .arg(root.join("data"))
        .output()?;
    anyhow::ensure!(
        out.status.success(),
        "GPU render failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    eprintln!("GPU frame {}", frame.display());
    Ok(crysirror_image::decode_standard(&fs::read(&frame)?)?)
}

pub(super) fn pixel(image: &crysirror_image::ImageSurface, x: usize, y: usize) -> [u8; 4] {
    let off = (y * image.width as usize + x) * 4;
    image.rgba[off..off + 4].try_into().unwrap()
}

#[test]
#[ignore = "requires CRYSIRROR_UNITY_TEST_PLAYER and a working graphics device"]
fn desktop_gpu_rasterizes_static_mesh_over_the_camera_clear() -> anyhow::Result<()> {
    let d = mesh::from_mesh6(&crate::unity6::mesh(&serialized_triangle(), &|_| None)?);
    let glb = textured_triangle(&d, &geometry(), None)?;
    let image = gpu_frame(
        &glb,
        split_transform(Mat4::from_translation(Vec3::Z * 4.))
            .unwrap()
            .0,
        None,
    )?;
    assert_eq!(pixel(&image, 64, 64), [255, 0, 0, 255]);
    assert_eq!(pixel(&image, 2, 2), [0, 0, 255, 255]);
    Ok(())
}

#[test]
fn serialized_2017_mesh_preserves_uv0_and_color_in_their_original_slots() {
    let mut channels = Vec::new();
    for (offset, format, dimension) in [(0, 0, 3), (0, 0, 0), (12, 2, 4), (16, 0, 2)] {
        channels.push(Field::Struct(fields(&[
            ("offset", Field::Int(offset)),
            ("format", Field::Int(format)),
            ("dimension", Field::Int(dimension)),
        ])));
    }
    let mut data = vec![0u8; 12];
    data.extend([255, 0, 0, 255]);
    data.extend(0.125f32.to_le_bytes());
    data.extend(0.75f32.to_le_bytes());
    let f = fields(&[(
        "m_VertexData",
        Field::Struct(fields(&[
            ("m_VertexCount", Field::Int(1)),
            ("m_Channels", Field::Array(channels)),
            ("m_DataSize", Field::Bytes(data)),
        ])),
    )]);
    let (m, uv) = crate::unity6::mesh_for_version(&f, &|_| None, "2017.4.24f1").unwrap();
    assert_eq!(uv[0], [glam::Vec4::new(0.125, 0.75, 0., 0.)]);
    assert_eq!(m.colors, [[1., 0., 0., 1.]]);
    assert!(m.tangents.is_empty());
}

#[test]
fn model_texture_conversion_is_lazy_per_usage_and_observes_pixel_revisions() -> anyhow::Result<()> {
    use std::cell::Cell;
    let data = mesh::from_mesh6(&crate::unity6::mesh(&serialized_triangle(), &|_| None)?);
    let geometry = geometry();
    let mut encoded = model::EncodedImages::new();
    let decodes = Cell::new(0);
    let revision = Cell::new(0);
    let lookup = |_| Ok(revision.get());
    let mut images = model::ModelImages { encoded: &mut encoded, revision: Some(&lookup), publish: None };
    let mut build = || {
        model::build("texture", &data, &geometry, None, |_| {
            decodes.set(decodes.get() + 1);
            Ok(Some(Pixels { width: 1, height: 1, revision: revision.get(),
                rgba: vec![revision.get() as u8, 0, 0, 255].into() }))
        }, &mut images)
    };
    let first = build()?.unwrap();
    let first_decodes = decodes.get();
    assert!(first_decodes > 0);
    assert_eq!(first, build()?.unwrap());
    assert_eq!(decodes.get(), first_decodes);
    revision.set(250);
    assert_ne!(first, build()?.unwrap());
    assert_eq!(decodes.get(), first_decodes * 2);
    Ok(())
}

#[test]
fn world_sun_uses_project_color_and_quality_before_upload() {
    let light = fields(&[
        ("m_Color", Field::Floats(vec![0.5, 0.25, 1., 0.])),
        ("m_Shadows", Field::Struct(fields(&[
            ("m_Type", Field::Int(2)),
            ("m_Strength", Field::Float(0.75)),
        ]))),
    ]);
    let sun = DirectionalLight::read(1, &light, Vec3::X, 2., true, true, true);
    let legacy = DirectionalLight::read(1, &light, Vec3::X, 2., true, true, false);
    assert_eq!(legacy.color.x * legacy.intensity, 1.);
    assert!((legacy.color.y * legacy.intensity - 0.214041).abs() < 1e-5);
    let value = sun.world_sun();
    assert_eq!(value["direction"], json!([-1., 0., 0.]));
    assert!((value["color"][0].as_f64().unwrap() - 0.214041).abs() < 1e-5);
    assert_eq!(value["intensity"], 2.);
    assert_eq!(value["shadows"], true);
    assert_eq!(value["shadow_strength"], 0.75);
    let gamma = DirectionalLight::read(1, &light, Vec3::X, 2., false, false, false);
    assert_eq!(gamma.world_sun()["color"], json!([0.5, 0.25, 1.]));
    assert_eq!(gamma.world_sun()["shadows"], false);
    assert_eq!(gamma.shadow, None);
}

#[test]
fn atlas_uses_secondary_uv_and_keeps_diffuse_and_direction_separate() -> Result<()> {
    let mut data = mesh::from_mesh6(&crate::unity6::mesh(&serialized_triangle(), &|_| None)?);
    data.uv[0] = vec![Vec4::new(0.1,0.8,0.,0.);3];
    data.uv[1] = vec![Vec4::new(0.75,0.25,0.,0.);3];
    let mut g = geometry();
    g.materials[0].as_mut().unwrap().shader = "Standard".into();
    let mut cache = Default::default();
    for (dir,version) in [(Some(23),1),(Some(23),2),(None,3)] {
        g.atlas=Some(atlas::Receiver{color:22,direction:dir,st:[0.5,0.25,0.125,0.25]});
        let rev = |id| Ok(if id==22 {version} else {1});
        let mut images=model::ModelImages{encoded:&mut cache,revision:Some(&rev),publish:None};
        let glb=model::build("receiver",&data,&g,None,|id| {
            let rgba=match id {
                21=>[200,100,25,255],22=>[version as u8,32,64,255],23=>[80,110,190,128],_=>unreachable!()
            };
            Ok(Some(Pixels{width:1,height:1,revision:rev(id)?,rgba:rgba.to_vec().into()}))
        },&mut images)?.unwrap();
        let model=crysirror_asset::pbr::load_pbr(&glb, |_|unreachable!())?;
        let p=&model.meshes[0][0];
        let m=&model.materials[p.material];
        assert_eq!(p.aux.as_ref().unwrap()[0],[0.75,0.75,0.,0.]);
        let crate::world6::ShaderEffect::IrradianceAtlas{scale,offset,directional}=m.effect.as_ref().unwrap() else {panic!("missing atlas")};
        assert_eq!(*scale,[0.5,0.25]);
        assert_eq!(*offset,[0.125,0.5]);
        assert_eq!(*directional,dir.is_some());
        assert_eq!(model.images[m.occlusion_texture.unwrap()].levels[0],[version as u8,32,64,255]);
        if dir.is_some() {
            assert_eq!(model.images[m.metallic_roughness_texture.unwrap()].levels[0],[80,110,65,128]);
        }
    }
    Ok(())
}

#[test]
fn camera_probe_preserves_horizon_poles_and_handedness() {
    let mut f=fields(&[("m_AmbientMode", Field::Int(1)),
        ("m_AmbientSkyColor",Field::Floats(vec![1.,0.,0.,1.])),
        ("m_AmbientEquatorColor",Field::Floats(vec![0.,1.,0.,1.])),
        ("m_AmbientGroundColor",Field::Floats(vec![0.,0.,1.,1.]))]);
    let sh=volumes::ambient_coefficients(&f,true).unwrap();
    for (n,expected) in [(Vec3::Y,Vec3::X),(-Vec3::Y,Vec3::Z),(Vec3::X,Vec3::Y),(Vec3::Z,Vec3::Y)] {
        let result=crate::native::bind::sh::evaluate(&sh,n);
        assert!(Vec3::from_array(result).distance(expected)<1e-5);
    }
    f.0[0].1=Field::Int(0);
    f.0.push(("m_AmbientProbe".into(),Field::Struct(Fields((0..27).map(|i|
        (format!("sh[{i:2}]"),Field::Float(i as f64))).collect()))));
    let terms=volumes::irradiance(&f,true).unwrap();
    assert_eq!(terms[2][1],-11.*std::f32::consts::PI);
    assert_eq!(terms[4][0],4.*std::f32::consts::PI);
}

#[test]
#[ignore = "requires CRYSIRROR_UNITY_TEST_PLAYER and a working graphics device"]
fn desktop_secondary_uv_selects_the_lightmap_texel() -> Result<()> {
    let mut data = mesh::from_mesh6(&crate::unity6::mesh(&serialized_triangle(), &|_| None)?);
    data.uv[0] = vec![Vec4::new(0.25, 0.5, 0., 0.); 3];
    data.uv[1] = vec![Vec4::new(0.75, 0.5, 0., 0.); 3];
    let mut g = geometry();
    g.materials[0].as_mut().unwrap().shader = "Standard".into();
    g.atlas = Some(atlas::Receiver { color: 22, direction: None, st: [1., 1., 0., 0.] });
    let glb = model::build(
        "receiver", &data, &g, None,
        |id| {
            let rgba = match id {
                21 => vec![255; 8],
                22 => vec![192, 0, 0, 255, 0, 192, 0, 255],
                _ => unreachable!(),
            };
            Ok(Some(Pixels { width: 2, height: 1, revision: 1, rgba: rgba.into() }))
        },
        &mut model::ModelImages::embedded(&mut Default::default()),
    )?.context("missing receiver")?;
    let frame = gpu_frame(&glb, split_transform(Mat4::from_translation(Vec3::Z * 4.)).unwrap().0, None)?;
    let [r, green, b, _] = pixel(&frame, 64, 64);
    eprintln!("secondary UV center {r} {green} {b}");
    assert!(green > 140 && r < 60 && b < 60);
    assert_eq!(pixel(&frame, 2, 2), [0, 0, 255, 255]);
    Ok(())
}

#[test]
fn animated_world_batch_preserves_order_and_uniform_bit_patterns() -> Result<()> {
    use crysirror_scene::program::{Compare, Cull, ProgramSpec, ProgramState, UniformData};
    let spec = ProgramSpec {
        package: "test.glb".into(),
        uniforms: vec![UniformData {
            group: 0, binding: 1,
            words: (0..512u32).map(|i| i.wrapping_mul(0x9e3779b9)).collect(),
        }],
        textures: vec![], samplers: vec![], shared: Vec::new(), skin: None, queue: 2000,
        state: ProgramState {
            blend: None, write_mask: 15, depth_compare: Compare::Less, depth_write: true,
            cull: Cull::Back, depth_bias: 0, depth_bias_slope: 0.,
        },
    };
    let frame = |direct| -> Result<Vec<u8>> {
        let mut b = WorldBatch::default();
        let mut old = Vec::new();
        for id in 1..=150 {
            if id == 75 {
                let op = json!({"op":"despawn","id":200});
                if direct { b.push(op); } else { old.push(op); }
            }
            if direct { b.update(id, &spec); }
            else { old.push(json!({"op":"set_program","id":id,"program":spec})); }
        }
        Ok(if direct { serde_json::to_vec(&b)? } else { serde_json::to_vec(&json!({"world":old}))? })
    };
    let baseline = frame(false)?;
    let direct = frame(true)?;
    assert_eq!(serde_json::from_slice::<Value>(&baseline)?, serde_json::from_slice::<Value>(&direct)?);
    let _: crysirror_scene::ServiceBatch = serde_json::from_slice(&direct)?;
    for fast in [false, true] {
        let mut times = Vec::new();
        for _ in 0..15 {
            let start = std::time::Instant::now();
            std::hint::black_box(frame(fast)?);
            times.push(start.elapsed());
        }
        times.sort();
        eprintln!("150 draws x 512 words, direct={fast}, median {:?}", times[7]);
    }
    Ok(())
}

#[test]
fn published_texture_identity_expires_with_last_model_lease() -> anyhow::Result<()> {
    use std::cell::Cell;
    let data = mesh::from_mesh6(&crate::unity6::mesh(&serialized_triangle(), &|_| None)?);
    let geom = geometry();
    let mut encoded = model::EncodedImages::new();
    let mut uris = std::collections::HashMap::new();
    let count = Cell::new(0);
    let mut register = |_: &[u8]| {
        count.set(count.get() + 1);
        Ok(format!("texture-{}.png", count.get()))
    };
    let mut leases = Vec::new();
    let mut run = |revision, retire| {
        assert!(encoded.is_empty());
        if retire {
            leases.clear();
        }
        let lookup = |_| Ok(revision);
        let mut images = model::ModelImages {
            encoded: &mut encoded,
            revision: Some(&lookup),
            publish: Some(model::Publication { uris: &mut uris, leases: &mut leases, register: &mut register }),
        };
        model::build("surface", &data, &geom, None, |_| {
            Ok(Some(Pixels { width: 1, height: 1, revision, rgba: vec![255; 4].into() }))
        }, &mut images)
    };
    let first = run(1, true)?.unwrap();
    let n = count.get();
    assert!(n > 0);
    assert_eq!(first, run(1, false)?.unwrap());
    assert_eq!(count.get(), n);
    assert_ne!(first, run(2, false)?.unwrap());
    assert_eq!(count.get(), n * 2);
    run(2, true)?;
    assert_eq!(count.get(), n * 3);
    Ok(())
}

#[test]
fn directional_masks_separate_forward_receivers_and_shadow_map() {
    let sun = DirectionalLight {
        id: 1, forward: Vec3::X, intensity: 1.1, color: Vec3::ONE, shadow: Some(0.8),
    };
    let spot = DirectionalLight { id: 2, forward: Vec3::Y, intensity: 9., ..sun };
    for reverse in [false, true] {
        let mut lights = Directionals::default();
        let mask = (1 << 31) | (1 << 8);
        if reverse {
            lights.insert(u32::MAX, sun);
        }
        lights.insert(mask, spot);
        if !reverse {
            assert!(lights.for_layer(11).is_none());
            lights.insert(u32::MAX, sun);
        }
        lights.insert(0, DirectionalLight { intensity: 20., ..spot });
        assert_eq!(lights.scene.unwrap().id, 1);
        assert_eq!(lights.for_layer(11).unwrap().intensity, 1.1);
        assert_eq!(lights.for_layer(11).unwrap().shadow, Some(0.8));
        assert_eq!(lights.for_layer(8).unwrap().forward, Vec3::Y);
        assert_eq!(lights.for_layer(31).unwrap().shadow, None);
        assert!(lights.for_layer(-1).is_none());
        assert!(lights.for_layer(32).is_none());
    }
}

#[test]
fn directional_masks_select_shared_shadow_from_camera_receivers() {
    let mut lights = Directionals::default();
    let sun = DirectionalLight {
        id: 5, forward: Vec3::X, color: Vec3::ONE, intensity: 1., shadow: Some(0.5),
    };
    lights.insert((1 << 6) | (1 << 7), sun);
    lights.insert(1 << 8, DirectionalLight { id: 6, intensity: 8., ..sun });
    let renderers = [(10, 6), (11, 7), (12, 8)];
    lights.choose_shared(u32::MAX, &renderers);
    assert_eq!(lights.scene.unwrap().id, 5);
    assert_eq!(lights.for_layer(8).unwrap().shadow, None);
    lights.choose_shared(1 << 8, &renderers);
    assert_eq!(lights.scene.unwrap().id, 6);
    lights.choose_shared(1 << 9, &renderers);
    assert!(lights.scene.is_none());
}

#[test]
fn large_frames_are_encoded_as_several_batches_in_order() {
    let mut b = WorldBatch::default();
    assert!(b.encode().unwrap().is_empty());
    for i in 0..5000 {
        b.push(json!({"op": "set_visible", "id": i, "visible": true}));
    }
    b.world.push(WorldOp::Block { op: "set_program_block", block: 7, words: Some(std::sync::Arc::new(vec![u32::MAX; 300_000])) });
    let batches = b.encode().unwrap();
    assert!(batches.len() == 3 && batches[..2].iter().all(|b| b.len() <= BATCH_BYTES));
    let ops: Vec<Value> = batches.iter().flat_map(|b| serde_json::from_slice::<Value>(b).unwrap()["world"].as_array().unwrap().clone()).collect();
    assert_eq!(ops.len(), 5001);
    assert!(ops[..5000].iter().enumerate().all(|(i, op)| op["id"] == i));
    assert_eq!(ops[5000]["words"].as_array().unwrap().len(), 300_000);
}

#[test]
#[ignore = "requires CRYSIRROR_UNITY_TEST_PLAYER and a working graphics device"]
fn desktop_gpu_selects_one_procedural_mesh_level_per_renderer() -> anyhow::Result<()> {
    use crate::native::gfx::MeshLods;
    let mut d = mesh::from_mesh6(&crate::unity6::mesh(&serialized_triangle(), &|_| None)?);
    let source = d.positions.clone();
    d.positions = [-1.0, 1.0].into_iter().flat_map(|x| {
        source.iter().map(move |p| *p * 0.7 + Vec3::X * x)
    }).collect();
    d.submeshes[0].indices = vec![0, 1, 2, 3, 4, 5];
    d.lods = Some(Box::new(MeshLods {
        count: 2,
        ranges: vec![vec![[0, 3], [3, 3]]],
    }));
    d.recalculate_bounds();
    let mut g = geometry();
    for (level, red, clear) in [(0, 35, 93), (1, 93, 35)] {
        let f = fields(&[("m_ForceMeshLod", Field::Int(level))]);
        g.level = mesh_level(&f, d.lod_count());
        let glb = textured_triangle(&d, &g, None)?;
        let image = gpu_frame(
            &glb, split_transform(Mat4::from_translation(Vec3::Z * 4.)).unwrap().0, None,
        )?;
        assert_eq!(pixel(&image, red, 64), [255, 0, 0, 255]);
        assert_eq!(pixel(&image, clear, 64), [0, 0, 255, 255]);
    }
    Ok(())
}
