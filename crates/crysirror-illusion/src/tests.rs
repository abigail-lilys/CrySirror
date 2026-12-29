// SPDX-License-Identifier: MPL-2.0
use super::*;
use crysirror_physics::{BodyKey, PhysicsWorld};

fn xyz(bytes: &mut Vec<u8>, point: Vec3) {
    for x in point.to_array() {
        bytes.extend(x.to_le_bytes());
    }
}

fn fixture(layer: usize, count: usize) -> Vec<u8> {
    let mut data = (count as u32).to_le_bytes().to_vec();
    for i in 0..20 {
        data.extend(if i % 10 == layer { 3u32 } else { 0 }.to_le_bytes());
    }
    let points = [Vec3::ZERO, Vec3::Z, Vec3::X];
    for v in points {
        xyz(&mut data, v);
    }
    for n in 0u32..3 {
        data.extend(n.to_le_bytes());
    }
    xyz(&mut data, Vec3::Y);
    xyz(&mut data, Vec3::Y);
    data.extend(0.0f32.to_le_bytes());
    for v in points {
        xyz(&mut data, v);
    }
    for i in 0..count {
        xyz(&mut data, Vec3::X * i as f32);
        xyz(&mut data, Vec3::ZERO);
        data.extend([0, 0, 0]);
    }
    let matrix = data.len();
    data.resize(matrix + count * count * 255, 255);
    data.resize(matrix + count * count * 256, 0);
    let offset = matrix + (count - 1) * 255;
    for id in 0..count {
        data[offset + id] = id as u8;
    }
    data[matrix + count * count * 255 + count - 1] = count as u8;
    data
}

#[test]
fn map_variants_keep_routes_and_use_shared_collision() -> Result<()> {
    for (part, count) in [(0, 2), (7, 5), (9, 16)] {
        let map = GroundMap::parse(&fixture(part, count))?;
        assert_eq!(map.meshes[0].part as usize, part);
        assert_eq!(map.route_count(), 1);
        assert_eq!(
            map.route(0, count - 1)?.unwrap(),
            (0..count as u8).collect::<Vec<_>>()
        );
        assert!(map.route(count - 1, 0)?.is_none());
        assert!(map.route(count, 0).is_err());
        let mut world = PhysicsWorld::new(3, Default::default())?;
        map.attach(
            &mut world,
            BodyKey {
                id: 20,
                generation: 1,
            },
        )?;
        let hit = world
            .raycast(Vec3::new(0.3, 1., 0.3), -Vec3::Y, 5., Default::default())?
            .context("no ground")?;
        assert!((hit.distance - 1.0).abs() < 1e-6);
    }
    Ok(())
}

#[test]
fn reject_truncation_overflow_corrupt_mesh_and_bad_paths() {
    let good = fixture(2, 3);
    for size in [0, 4, 83, 84, 167, good.len() - 1] {
        assert!(GroundMap::parse(&good[..size]).is_err());
    }
    for i in [
        0,
        12,
        52,
        84 + 36,
        84 + 36 + 12 + 28,
        84 + 36 + 12 + 64 + 81 + 2 * 255 + 1,
    ] {
        let mut bad = good.clone();
        bad[i..i + 4].fill(255);
        assert!(GroundMap::parse(&bad).is_err(), "invalid at {i}");
    }
}

#[test]
fn camera_bank_checks_count_and_values() -> Result<()> {
    for count in [1u32, 2, 3, 4, 11] {
        let mut bytes = count.to_le_bytes().to_vec();
        for x in 0..count * 7 {
            bytes.extend((x as f32).to_le_bytes());
        }
        assert_eq!(
            cameras(&bytes)?.last().unwrap().0[6],
            (count * 7 - 1) as f32
        );
        bytes[4..8].copy_from_slice(&f32::INFINITY.to_le_bytes());
        assert!(cameras(&bytes).is_err());
        bytes.pop();
        assert!(cameras(&bytes).is_err());
    }
    Ok(())
}

#[test]
fn index_rejects_invalid_slots() -> Result<()> {
    for slots in [
        [0, 0, 0],
        [20, 0, 160],
        [20, 20, 0],
        [20, 160, 140],
        [20, 300, 0],
    ] {
        let mut data = vec![0; Index128::BYTES];
        for (i, x) in slots.into_iter().enumerate() {
            data[i * 4..i * 4 + 4].copy_from_slice(&u32::to_le_bytes(x));
            if x != 0 {
                data[512 * (i + 1)] = 1;
            }
        }
        assert!(Index128::parse(&data, 300).is_err());
    }
    let mut data = vec![0; Index128::BYTES];
    data[0] = 20;
    assert!(Index128::parse(&data, 300).is_err());
    data[512] = 1;
    let ix = Index128::parse(&data, 300)?;
    assert_eq!(ix.slot(0).unwrap().0, 20);
    assert!(ix.slot(1).is_none());
    data[1024] = 1;
    assert!(Index128::parse(&data, 300).is_err());
    Ok(())
}

#[test]
fn camera_commands_round_trip_and_cycle() -> Result<()> {
    let mut a = CameraBank::default();
    let mut b = CameraBank::default();
    let first = CameraRecord([0., 0., 1., 2., 3., 4., -2.]);
    let second = CameraRecord([0.5, 0.3, 4., 2., 1., 1., -5.]);
    assert_eq!(a.cycle(), None);
    assert!(!a.insert(second)?);
    assert!(a.append(first)?);
    assert!(!a.insert(second)?);
    assert_eq!(a.cycle(), Some(first));
    assert!(a.insert(second)?);
    assert_eq!(a.cycle(), Some(second));
    assert_eq!(a.remove(), Some(second));
    assert!(a.append(second)?);
    a.rewind();
    assert_eq!(a.cycle(), Some(first));
    assert_eq!(a.cycle(), Some(second));
    assert_eq!(a.remove(), Some(second));
    assert_eq!(a.cycle(), Some(first));
    assert_eq!(b.cycle(), None);
    let saved = a.encode();
    assert_eq!(CameraBank::load(&saved)?.encode(), saved);
    for _ in 0..CameraBank::CAPACITY {
        assert!(b.append(first)?);
    }
    assert!(!b.append(second)?);
    assert_eq!(b.records().len(), 20);
    assert!(a.append(CameraRecord([f32::NAN; 7])).is_err());
    Ok(())
}

#[test]
fn shared_scene_renders_a_synthetic_collision_surface() -> Result<()> {
    use crysirror_scene::primitive_scene::{Lens, Primitive, Scene};
    let map = GroundMap::parse(&fixture(1, 3))?;
    assert_eq!(map.route_distance(0, 2)?, Some(2.));
    assert_eq!(map.route_distance(2, 0)?, None);
    let cam = CameraRecord([0.8, 0., 0.25, 0., 0.25, 0., -1.5]);
    let camera = cam.view(
        Lens::Perspective {
            degrees: 60.,
            aspect: 1.,
        },
        0.1,
        50.,
    )?;
    let scene = Scene {
        camera,
        lights: vec![],
        objects: vec![Primitive {
            shape: map.meshes[0].collision_shape(),
            chain: vec![],
            color: [80, 160, 240],
            opacity: 1.,
            lit: false,
            texture: None,
        }],
        clear: [0, 0, 0, 255],
    };
    let img = scene.render([64, 64], &|| Ok(()))?;
    assert!(img.rgba.chunks_exact(4).any(|p| p[2] > 0));
    Ok(())
}

#[test]
fn shared_audio_reads_and_seeks_a_silent_pcm_fixture() -> Result<()> {
    let mut data = b"RIFF".to_vec();
    data.extend(52u32.to_le_bytes());
    data.extend(b"WAVEfmt ");
    data.extend(16u32.to_le_bytes());
    data.extend([1, 0, 1, 0]);
    data.extend(44100u32.to_le_bytes());
    data.extend(88200u32.to_le_bytes());
    data.extend([2, 0, 16, 0]);
    data.extend(b"data");
    data.extend(16u32.to_le_bytes());
    data.extend([0u8; 16]);
    let mut source = wave(data.into())?;
    assert_eq!(source.sample_rate(), 44100);
    let mut out = [[1.; 2]; 8];
    assert_eq!(source.read(&mut out)?, 8);
    assert_eq!(out, [[0.; 2]; 8]);
    source.seek(2)?;
    assert_eq!(source.read(&mut out)?, 6);
    Ok(())
}

#[test]
fn config_words_and_projected_point_groups() -> Result<()> {
    let bytes = [0xabu8; 48];
    let mut opts = Settings12::parse(&bytes)?;
    assert_eq!(opts.encode(), bytes);
    opts.words[9] = 0x12345678;
    assert_eq!(&opts.encode()[36..40], &[0x78, 0x56, 0x34, 0x12]);
    assert!(Settings12::parse(&bytes[..44]).is_err());
    let mut data = vec![0; PointGroups::BYTES];
    let mut v = Vec::new();
    xyz(&mut v, Vec3::new(2., 9., -7.));
    data[600..612].copy_from_slice(&v);
    data[3004] = 1;
    let points = PointGroups::parse(&data)?;
    assert_eq!(
        points.projected(1).unwrap().next(),
        Some(glam::Vec2::new(2., -7.))
    );
    assert_eq!(points.projected(2).unwrap().count(), 0);
    assert!(points.projected(5).is_none());
    data[3004] = 51;
    assert!(PointGroups::parse(&data).is_err());
    Ok(())
}

/// Optional test on a local directory of user-supplied unprotected ground
/// maps. No asset, screenshot or gameplay data is emitted.
#[test]
#[ignore = "requires ILLUSION_GMAP_DIR with loose unprotected maps"]
fn supplied_ground_maps_use_shared_queries() -> Result<()> {
    let dir = std::env::var_os("ILLUSION_GMAP_DIR").context("ILLUSION_GMAP_DIR")?;
    let mut maps = 0;
    let mut paths = 0;
    for file in std::fs::read_dir(dir)? {
        let file = file?;
        let name = file.file_name().to_string_lossy().to_ascii_lowercase();
        if !file.file_type()?.is_file() || !name.starts_with("gmap") || !name.ends_with(".dat") {
            continue;
        }
        ensure!(
            file.metadata()?.len() <= GroundMap::MAX_BYTES as u64,
            "oversize test fixture"
        );
        let map = GroundMap::parse(&std::fs::read(file.path())?)?;
        let mut world = PhysicsWorld::new(1, Default::default())?;
        map.attach(
            &mut world,
            BodyKey {
                id: 1,
                generation: 1,
            },
        )?;
        let mut hit = false;
        'meshes: for mesh in &map.meshes {
            for tri in mesh.triangles() {
                let [a, b, c] = tri.map(|i| mesh.vertices()[i as usize]);
                let Some(n) = (b - a).cross(c - a).try_normalize() else {
                    continue;
                };
                let start = (a + b + c) / 3. + n;
                if world.raycast(start, -n, 2., Default::default())?.is_some() {
                    hit = true;
                    break 'meshes;
                }
            }
        }
        assert!(hit, "no collision surface");
        let mut count = 0;
        for src in 0..map.nodes().len() {
            for dst in 0..map.nodes().len() {
                if let Some(distance) = map.route_distance(src, dst)? {
                    assert!(distance.is_finite() && distance >= 0.);
                    count += 1;
                }
            }
        }
        assert_eq!(count, map.route_count());
        paths += count;
        maps += 1;
    }
    assert!(maps > 0);
    eprintln!("collision-tested {maps} ground maps, evaluated {paths} recorded routes");
    Ok(())
}

#[test]
fn map_variants_keep_collapsed_faces_out_of_physics() -> Result<()> {
    let mut bytes = fixture(0, 2);
    let tri = 84 + 36;
    // Duplicate the first triangle, collapsing one corner in its copy.
    let indices = bytes[tri..tri + 12].to_owned();
    let plane = bytes[tri + 12..tri + 76].to_owned();
    bytes[4] = 6;
    bytes.splice(tri..tri, indices);
    bytes.splice(tri + 24..tri + 24, plane);
    bytes[tri + 8..tri + 12].fill(0);
    bytes[tri + 24 + 52..tri + 24 + 64].fill(0);
    let map = GroundMap::parse(&bytes)?;
    assert_eq!(map.meshes[0].triangles().len(), 2);
    let mut world = PhysicsWorld::new(1, Default::default())?;
    let key = BodyKey {
        id: 9,
        generation: 1,
    };
    map.attach(&mut world, key)?;
    assert_eq!(map.meshes[0].triangles().len(), 2);
    bytes[tri + 20..tri + 24].fill(0);
    bytes[tri + 24 + 64 + 52..tri + 24 + 64 + 64].fill(0);
    assert!(GroundMap::parse(&bytes)?.attach(&mut world, key).is_err());
    assert!(
        world
            .raycast(Vec3::new(0.3, 1., 0.3), -Vec3::Y, 5., Default::default())?
            .is_some()
    );
    Ok(())
}

#[test]
fn camera_input_edges_are_scoped_to_the_active_bank() -> Result<()> {
    use crysirror_core::service::{InputFrame, buttons::*};
    let mut bank = CameraBank::default();
    let first = CameraRecord([0., 0., 0., 0., 0., 0., -1.]);
    let second = CameraRecord([0., 0., 0., 0., 0., 0., -2.]);
    let edge = |buttons_pressed| InputFrame {
        buttons_pressed,
        ..Default::default()
    };
    let held = InputFrame {
        buttons_down: KEY_S,
        ..Default::default()
    };
    assert_eq!(bank.handle_input(edge(KEY_S | KEY_R), first)?, Some(first));
    assert_eq!(bank.handle_input(held, second)?, None);
    assert_eq!(bank.records().len(), 1);
    assert_eq!(
        bank.handle_input(edge(KEY_F | KEY_R), second)?,
        Some(second)
    );
    assert_eq!(bank.handle_input(edge(KEY_D | KEY_W), second)?, None);
    assert_eq!(bank.records(), &[first]);
    assert_eq!(bank.handle_input(edge(KEY_R), second)?, Some(first));
    Ok(())
}

mod stage;
