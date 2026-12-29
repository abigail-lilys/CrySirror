// SPDX-License-Identifier: MPL-2.0
//! WindZone + Tree.m_SpeedTreeWindAsset -> Unity SpeedTree constant buffer.
//! Vertex weights, geometry categories and deformation stay in the shipped VS.
use super::{Engine, Frame, HashMap, Mat4, MaterialData, Value, Vec3, Vec4};
use crate::{
    managed::Fields,
    native::{assets::Source, loader::ASSET_SCENE, world::Kind},
};
use anyhow::{Context, Result};

pub(super) struct Zone {
    origin: Vec3,
    direction: Vec3,
    radius: Option<f32>,
    main: f32,
    pulse: f32,
    frequency: f32,
    turbulence: f32,
}
fn scalar(f: &Fields, name: &str) -> f32 {
    f.float(name).unwrap_or_default() as f32
}
impl Zone {
    fn read(f: &Fields, m: Mat4) -> Self {
        Self {
            origin: m.w_axis.truncate(),
            direction: m.z_axis.truncate().normalize_or_zero(),
            radius: (f.int("m_Mode") == Some(1)).then(|| scalar(f, "m_Radius")),
            main: scalar(f, "m_WindMain"),
            pulse: scalar(f, "m_WindPulseMagnitude"),
            frequency: scalar(f, "m_WindPulseFrequency"),
            turbulence: scalar(f, "m_WindTurbulence"),
        }
    }
    fn at(&self, p: Vec3, time: f32) -> Vec3 {
        let dir = match self.radius {
            Some(r) if r > 0. => {
                let d = p - self.origin;
                d.normalize_or_zero() * (1. - d.length() / r).max(0.)
            }
            Some(_) => Vec3::ZERO,
            None => self.direction,
        };
        // Continuous periodic envelope. Do not jump the animation phase
        // when a script changes main strength or a tree enters a sphere.
        let pulse = (time * self.frequency * std::f32::consts::TAU).sin() * self.pulse;
        dir * self.main * (1. + pulse).max(0.)
    }
}
pub(super) fn zones(e: &Engine) -> Result<Vec<Zone>> {
    let w = e.world()?;
    let mut zones = Vec::new();
    for &id in w.component_ids(182) {
        let Kind::Component(c) = &w.obj(id)?.kind else {
            continue;
        };
        if c.enabled && w.active_in_hierarchy(c.go) && w.go(c.go)?.scene != ASSET_SCENE {
            zones.push(Zone::read(
                &c.fields,
                w.world_matrix(w.transform_of(c.go)?)?,
            ));
        }
    }
    Ok(zones)
}

#[derive(Default)]
pub(super) struct Cache {
    profiles: HashMap<Source, Profile>,
    phases: HashMap<i32, Phase>,
}
#[derive(Default)]
struct Phase {
    last: f32,
    angles: [f32; 10],
    used: bool,
}
impl Cache {
    pub(super) fn begin_frame(&mut self) {
        self.phases.retain(|_, p| std::mem::take(&mut p.used));
    }
    pub(super) fn sample(
        &mut self,
        e: &Engine,
        id: i32,
        m: &MaterialData,
        object: Mat4,
        frame: &Frame,
    ) -> Result<Sample> {
        if frame.wind.is_empty()
            || m.floats.get("_WindQuality") == Some(&0.)
            || m.floats.get("_WindEnabled") == Some(&0.)
        {
            return Ok(Sample::default());
        }
        let source = {
            let w = e.world()?;
            w.go(w.owner(id)?)?.components.iter().find_map(|&c| {
                let o = w.objects.get(&c)?;
                if o.class != 193 {
                    return None;
                }
                let Kind::Component(tree) = &o.kind else {
                    return None;
                };
                let ptr = tree.fields.pptr("m_SpeedTreeWindAsset")?;
                (!ptr.is_null()).then_some((tree.file?, ptr))
            })
        };
        let Some((file, ptr)) = source else {
            return Ok(Sample::default());
        };
        let mut files = e.files()?;
        let src = Source {
            file: files
                .resolve(file, ptr.file_id)?
                .context("SpeedTree wind file")?,
            path_id: ptr.path_id,
        };
        if !self.profiles.contains_key(&src) {
            if self.profiles.len() >= 256 {
                self.profiles.clear();
            }
            let profile = Profile::read(&files.decode(src)?)?;
            self.profiles.insert(src, profile);
        }
        drop(files);
        Ok(self.profiles[&src].evaluate(
            &frame.wind,
            object.w_axis.truncate(),
            frame.time,
            self.phases.entry(id).or_default(),
        ))
    }
}
type Curve = [f32; 10];
fn curve(f: &Fields, name: &str) -> Curve {
    std::array::from_fn(|i| scalar(f, &format!("{name}_{i}")))
}
fn lookup(c: &Curve, x: f32) -> f32 {
    let f = x.clamp(0., 1.) * 9.;
    let i = (f as usize).min(8);
    c[i] + (c[i + 1] - c[i]) * (f - i as f32)
}
struct Profile {
    frequencies: [Curve; 10],
    global: Curve,
    adherence: Curve,
    height: f32,
    exponent: f32,
    branch: [Curve; 2],
    direction: [Curve; 2],
    whip: [Curve; 2],
    twitch: Vec4,
    turbulence: Vec4,
    anchor: Vec4,
    ripple: [Curve; 2],
    flip: [Curve; 2],
    twist: [Curve; 2],
    tumble: [Curve; 2],
    throw: [Curve; 2],
    sharp: [f32; 2],
    frond: Curve,
    tile: f32,
    lighting: f32,
}
impl Profile {
    fn read(f: &Fields) -> Result<Self> {
        let w = f.fields("m_Wind").context("SpeedTree m_Wind")?;
        let p = w.fields("m_sParams").context("SpeedTree m_sParams")?;
        let b = [
            p.fields("BranchLevel1").context("branch 1")?,
            p.fields("BranchLevel2").context("branch 2")?,
        ];
        let l = [
            p.fields("LeafGroup1").context("leaf 1")?,
            p.fields("LeafGroup2").context("leaf 2")?,
        ];
        let branches = |name| b.map(|g| curve(g, name));
        let leaves = |name| l.map(|g| curve(g, name));
        Ok(Self {
            frequencies: std::array::from_fn(|i| curve(p, &format!("Oscillation{i}"))),
            global: curve(p, "m_afGlobalDistance"),
            adherence: curve(p, "m_afGlobalDirectionAdherence"),
            height: scalar(p, "m_fGlobalHeight").max(0.0001),
            exponent: scalar(p, "m_fGlobalHeightExponent"),
            branch: branches("m_afDistance"),
            direction: branches("m_afDirectionAdherence"),
            whip: branches("m_afWhip"),
            twitch: Vec4::new(
                scalar(b[0], "m_fTwitch"),
                scalar(b[0], "m_fTwitchFreqScale"),
                scalar(b[1], "m_fTwitch"),
                scalar(b[1], "m_fTwitchFreqScale"),
            ),
            turbulence: Vec4::new(
                scalar(b[0], "m_fTurbulence"),
                scalar(b[1], "m_fTurbulence"),
                0.,
                0.,
            ),
            anchor: Vec4::new(
                scalar(w, "BranchWindAnchor0"),
                scalar(w, "BranchWindAnchor1"),
                scalar(w, "BranchWindAnchor2"),
                scalar(w, "m_fMaxBranchLevel1Length"),
            ),
            ripple: leaves("m_afRippleDistance"),
            flip: leaves("m_afTumbleFlip"),
            twist: leaves("m_afTumbleTwist"),
            tumble: leaves("m_afTumbleDirectionAdherence"),
            throw: leaves("m_afTwitchThrow"),
            sharp: l.map(|g| scalar(g, "m_fTwitchSharpness")),
            frond: curve(p, "m_afFrondRippleDistance"),
            tile: scalar(p, "m_fFrondRippleTile"),
            lighting: scalar(p, "m_fFrondRippleLightingScalar"),
        })
    }
    fn evaluate(&self, zones: &[Zone], position: Vec3, time: f32, phase: &mut Phase) -> Sample {
        let mut wind = Vec3::ZERO;
        let mut turbulence = 0.;
        for z in zones {
            let local = z.at(position, time);
            wind += local;
            turbulence += local.length() * z.turbulence;
        }
        let strength = wind.length().min(1.);
        let dt = (time - phase.last).max(0.);
        phase.last = time;
        phase.used = true;
        if strength <= 1e-6 {
            return Sample::default();
        }
        let s = |c: &Curve| lookup(c, strength);
        for (a, c) in phase.angles.iter_mut().zip(&self.frequencies) {
            *a += dt * s(c);
        }
        let a = phase.angles;
        Sample([
            wind.normalize().extend(strength),
            Vec4::new(a[0], s(&self.global), self.height.recip(), self.exponent),
            Vec4::new(a[1], s(&self.branch[0]), a[2], s(&self.branch[1])),
            self.twitch,
            Vec4::new(s(&self.whip[0]), s(&self.whip[1]), 0., 0.),
            self.anchor,
            Vec4::new(
                s(&self.adherence),
                s(&self.direction[0]),
                s(&self.direction[1]),
                0.,
            ),
            self.turbulence * (1. + turbulence),
            Vec4::new(a[3], s(&self.ripple[0]), 0., 0.),
            Vec4::new(
                a[5],
                s(&self.flip[0]),
                s(&self.twist[0]),
                s(&self.tumble[0]),
            ),
            Vec4::new(s(&self.throw[0]), self.sharp[0], a[7], 0.),
            Vec4::new(a[4], s(&self.ripple[1]), 0., 0.),
            Vec4::new(
                a[6],
                s(&self.flip[1]),
                s(&self.twist[1]),
                s(&self.tumble[1]),
            ),
            Vec4::new(s(&self.throw[1]), self.sharp[1], a[8], 0.),
            Vec4::new(a[9], s(&self.frond), self.tile, self.lighting),
            Vec4::new(time, 0., 0., 0.),
        ])
    }
}
#[derive(Default)]
pub(super) struct Sample([Vec4; 16]);
impl Sample {
    pub(super) fn uniform(&self, name: &str) -> Option<Value> {
        if name == "_WindEnabled" {
            return Some(Value::V(if self.0[0].w > 0. {
                Vec4::ONE
            } else {
                Vec4::ZERO
            }));
        }
        let index = match name.strip_prefix("_ST_Wind")? {
            "Vector" => 0,
            "Global" => 1,
            "Branch" => 2,
            "BranchTwitch" => 3,
            "BranchWhip" => 4,
            "BranchAnchor" => 5,
            "BranchAdherences" => 6,
            "Turbulences" => 7,
            "Leaf1Ripple" => 8,
            "Leaf1Tumble" => 9,
            "Leaf1Twitch" => 10,
            "Leaf2Ripple" => 11,
            "Leaf2Tumble" => 12,
            "Leaf2Twitch" => 13,
            "FrondRipple" => 14,
            "Animation" => 15,
            _ => return None,
        };
        Some(Value::V(self.0[index]))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn curve_and_spherical_wind_limits() {
        let table = std::array::from_fn(|i| i as f32);
        assert_eq!(lookup(&table, 0.5), 4.5);
        assert_eq!(lookup(&table, 1.5), 9.);
        let zone = Zone {
            origin: Vec3::ZERO,
            direction: Vec3::Y,
            radius: Some(4.),
            main: 1.,
            frequency: 1.,
            pulse: 0.5,
            turbulence: 0.,
        };
        assert_eq!(zone.at(Vec3::X * 5., 1.), Vec3::ZERO);
        assert_eq!(zone.at(Vec3::X * 2., 0.25), Vec3::X * 0.75);
    }
    #[test]
    #[ignore = "requires the original 2018.2 player files (read-only)"]
    fn serialized_grass_wind_2018() -> Result<()> {
        use crate::native::session;
        use crysirror_core::{
            path::{Mount, VfsPath},
            state::ClientId,
        };
        let modules = std::path::PathBuf::from(
            std::env::var_os("UNITY_MODULES_2018").context("UNITY_MODULES_2018")?,
        );
        let e = session::empty_engine("2018.2.21f1", [640, 480]);
        session::mount_test_assets(&e, &modules, "wind-profile")?;
        let mut files = e.files()?;
        let file = files.player_file("level3")?;
        let zone = Zone::read(
            &files.decode(Source { file, path_id: 112 })?,
            Mat4::IDENTITY,
        );
        assert_eq!(zone.main, 0.2);
        let path = VfsPath::new(Mount::Asset, "abdata/map/scene/map_title.unity3d")?;
        let qa = std::env::temp_dir().join(format!("crysirror-wind-{}", std::process::id()));
        let mut vfs =
            crysirror_runtime::vfs::DiskVfs::new(modules.parent().unwrap().parent().unwrap(), &qa)?;
        vfs.register(ClientId(1), "unity", "wind")?;
        let bundle = crate::bundle::Bundle::open(vfs.storage(ClientId(1))?.open_asset(&path)?)?;
        let idx = files.open_bundle(&path, bundle)?;
        let file = files.bundles[idx].files[1];
        let tree = files.decode(Source {
            file,
            path_id: 2146,
        })?;
        let renderer = files.decode(Source {
            file,
            path_id: 1227,
        })?;
        assert_eq!(tree.pptr("m_GameObject"), renderer.pptr("m_GameObject"));
        let ptr = tree.pptr("m_SpeedTreeWindAsset").context("tree profile")?;
        let source = Source {
            file: files.resolve(file, ptr.file_id)?.context("shared file")?,
            path_id: ptr.path_id,
        };
        let profile = Profile::read(&files.decode(source)?)?;
        let file = source.file;
        let grass = files.decode(Source { file, path_id: 458 })?;
        let (mesh, uv) = crate::unity6::mesh_for_version(&grass, &|_| None, "2018.2.21f1")?;
        assert_eq!(mesh.positions.len(), 200);
        for set in &uv[..3] {
            assert_eq!(set.len(), mesh.positions.len());
            eprintln!(
                "UV nonzero Z/W {}",
                set.iter().filter(|v| v.z != 0. || v.w != 0.).count()
            );
        }
        assert!(uv[0].iter().any(|v| v.z != 0. || v.w != 0.));
        let material = files.decode(Source { file, path_id: 57 })?;
        let mat = crate::native::gfx::material_from_fields(&material, &mut |_| None);
        assert_eq!(mat.floats["_WindQuality"], 5.);
        let shader = files.decode(Source {
            file,
            path_id: material.pptr("m_Shader").unwrap().path_id,
        })?;
        let info = crate::shader::ShaderInfo::decode(&shader)?;
        let blob = crate::shader::d3d11_blob(&shader)?;
        assert_eq!(info.name, "Nature/SpeedTree");
        let mut programs = super::super::Programs::default();
        e.gfx()?.parsed_shaders.insert(1, std::sync::Arc::new(info));
        programs.blobs.insert(1, blob);
        let mut keywords = mat
            .keywords
            .iter()
            .cloned()
            .collect::<std::collections::BTreeSet<_>>();
        keywords.extend([
            "DIRECTIONAL".to_string(),
            "LIGHTPROBE_SH".to_string(),
            "SHADOWS_SCREEN".to_string(),
        ]);
        keywords.insert("VERTEXLIGHT_ON".to_string());
        let translated = programs
            .translate(&e, 1, &keywords, super::super::PassChoice::Forward)
            .context("SpeedTree ForwardBase translation")?;
        let names: Vec<_> = translated
            .vs
            .buffers
            .iter()
            .flat_map(|b| b.params.iter())
            .map(|p| p.name.as_str())
            .filter(|s| s.contains("Wind"))
            .collect();
        let lighting: Vec<_> = translated
            .vs
            .buffers
            .iter()
            .flat_map(|b| b.params.iter())
            .map(|p| p.name.as_str())
            .filter(|s| s.contains("Light"))
            .collect();
        eprintln!(
            "SpeedTree {:?} {:?} {:?}",
            translated.vs.keywords, names, lighting
        );
        assert!(translated.vs.keywords.contains("VERTEXLIGHT_ON"));
        assert!(lighting.contains(&"unity_4LightAtten0") && lighting.contains(&"unity_LightColor"));
        assert!(names.contains(&"_ST_WindBranch") && names.contains(&"_ST_WindFrondRipple"));
        assert!(translated.vs.keywords.contains("GEOM_TYPE_FROND"));
        let mut phase = Phase::default();
        let zones = [zone];
        let mut sample = |z: &[Zone], time| profile.evaluate(z, Vec3::ZERO, time, &mut phase);
        let a = sample(&zones, 1.);
        let b = sample(&zones, 2.);
        let calm = sample(&[], 3.);
        eprintln!(
            "grass wind {:?} branch {:?} -> {:?}, frond {:?}",
            a.0[0], a.0[2], b.0[2], a.0[14]
        );
        assert!(a.0.iter().all(|x| x.is_finite()));
        assert!(a.0[2].y > 0. && b.0[2].x > a.0[2].x);
        assert_eq!(calm.0, [Vec4::ZERO; 16]);
        if let Some(player) = std::env::var_os("CRYSIRROR_UNITY_WIND_RENDER") {
            drop(files);
            let mut data = crate::native::bind::mesh::from_mesh6(&mesh);
            data.uv = uv;
            render_silhouette(&e, &mut programs, mat, &data, [&calm, &a, &b], &player)?;
        }
        Ok(())
    }

    // A single isolated mesh. Leave texture properties unbound to measure
    // vertex displacement independently of alpha masks and lighting changes.
    fn render_silhouette(
        e: &Engine,
        programs: &mut super::super::Programs,
        mut mat: MaterialData,
        data: &crate::native::gfx::MeshData,
        samples: [&Sample; 3],
        player: &std::ffi::OsStr,
    ) -> Result<()> {
        use super::super::{constants, d3d_projection, lights, resolve};
        use crysirror_core::{
            Result as CoreResult,
            path::{Mount, VfsPath},
            service::{FileSystem, HostServices},
            state::{ClientId, Command},
        };
        use serde_json::json;
        use std::{fs, process::Command as Process, sync::Arc};
        struct Capture(Vec<u8>);
        impl FileSystem for Capture {
            fn read(&mut self, _: ClientId, _: &VfsPath) -> CoreResult<Vec<u8>> {
                unreachable!()
            }
            fn write_atomic(&mut self, _: ClientId, _: &VfsPath, _: &[u8]) -> CoreResult<()> {
                unreachable!()
            }
        }
        impl HostServices for Capture {
            fn submit(&mut self, _: ClientId, _: &[Command]) -> CoreResult<()> {
                unreachable!()
            }
            fn now_ms(&self) -> u64 {
                0
            }
            fn upload_model(&mut self, _: ClientId, _: u32, bytes: &[u8]) -> CoreResult<VfsPath> {
                self.0 = bytes.to_vec();
                VfsPath::new(Mount::Asset, "test.glb")
            }
        }
        let mut host = Capture(Vec::new());
        let camera = Vec3::new(0., 7., 16.);
        let frame = Frame {
            object_lights: Default::default(),
            wind: Vec::new(),
            points: vec![lights::test_light()],
            anisotropic: 1,
            soft_particles: false,
            scene: 0,
            screen: [384., 384.],
            time: 0.,
            delta: 0.,
            camera,
            near: 0.1,
            far: 100.,
            view: Mat4::look_at_rh(camera, Vec3::Y * 4., Vec3::Y),
            projection: d3d_projection(Mat4::orthographic_rh_gl(-7., 7., -7., 7., 0.1, 100.)),
            camera_projection: d3d_projection(Mat4::orthographic_rh_gl(-7., 7., -7., 7., 0.1, 100.)),
            directionals: {
                let mut lights = super::super::super::Directionals::default();
                lights.insert(u32::MAX, super::super::super::DirectionalLight {
                    id: 1, forward: -Vec3::Y, color: Vec3::ONE, intensity: 1., shadow: None,
                });
                lights
            },
            shadows: None,
            // Leave headroom for additive illumination on the white test texture.
            ambient: [Vec4::W * 0.1; 3],
            radiance: None,
            fog_color: Vec4::ZERO,
            fog_params: Vec4::ZERO,
            fog_keyword: None,
            linear: true,
            keywords: 0,
        };
        mat.shader = Some(1);
        let m = Arc::new(mat);
        programs.begin_frame();
        let r = resolve(
            programs,
            e,
            &mut host,
            ClientId(1),
            &frame,
            &m,
            data,
            1,
            (0, 0),
            false,
            false,
            super::super::PassChoice::Forward,
            Default::default(),
        )?
        .context("wind test package")?;
        let root = std::env::temp_dir().join(format!(
            "crysirror-wind-probe-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)?
                .as_nanos()
        ));
        fs::create_dir(&root)?;
        let result = (|| -> Result<()> {
            fs::create_dir(root.join("assets"))?;
            fs::write(root.join("assets/test.glb"), &host.0)?;
            let mut masks = Vec::new();
            let packed = lights::Packed::new(&frame.points, 0, Vec3::ZERO, Vec3::ONE);
            let mut base = Vec::new();
            for (index, sample) in samples.into_iter().chain([samples[0]]).enumerate() {
                let spec = crysirror_scene::program::ProgramSpec {
                    package: r.package.clone(),
                    uniforms: constants(
                        e,
                        &r.translated,
                        &frame,
                        Mat4::IDENTITY,
                        &m,
                        None,
                        Some(sample),
                        (index == 3).then_some(&packed),
                        Default::default(),
                    )?,
                    textures: r.textures.clone(),
                    samplers: r.samplers.clone(),
                    state: r.state.clone(),
                    queue: r.queue,
                    shared: Vec::new(), skin: None,
                };
                let project = json!({"schema":2,"name":"wind","content_revision":"1","canvas":[384,384],"assets":"assets","background":[0,0,0,255],
                "clients":[{"name":"test","adapter":"crysirror-script-v1","game":"static","systems":{
                    "entities":[{"id":1,"name":"plant","geometry":crysirror_scene::model::Geometry::Program(spec)}],
                    "environment":{"show_sky":false,"sun":null,"bloom":0,"temporal_aa":false,"ambient_occlusion":0,"tonemap":"none","raster_quality":{"samples":1}}
                }}]});
                let input = root.join("project.json");
                let output = root.join(format!("{}.png", masks.len()));
                fs::write(&input, serde_json::to_vec(&project)?)?;
                let cmd = Process::new(player)
                    .arg("render")
                    .arg(&input)
                    .arg("--output")
                    .arg(&output)
                    .args(["--frames", "3", "--data-dir"])
                    .arg(root.join("qa"))
                    .output()?;
                anyhow::ensure!(
                    cmd.status.success(),
                    "{}",
                    String::from_utf8_lossy(&cmd.stderr)
                );
                let image = crysirror_image::decode_standard(&fs::read(output)?)?;
                let bg = &image.rgba[..3];
                let mask: Vec<_> = image.rgba.chunks_exact(4).map(|p| &p[..3] != bg).collect();
                let covered = mask.iter().filter(|&&v| v).count();
                eprintln!("grass silhouette {covered}");
                anyhow::ensure!(
                    covered > 100,
                    "no silhouette: {}",
                    String::from_utf8_lossy(&cmd.stderr)
                );
                if index == 3 {
                    assert_eq!(mask, masks[0], "light changed geometry");
                    let brighter = image
                        .rgba
                        .chunks_exact(4)
                        .zip(base.chunks_exact(4))
                        .filter(|(new, old)| new[0] > old[0] && new[1..3] == old[1..3])
                        .count();
                    eprintln!("vertex-light brighter red pixels {brighter}");
                    anyhow::ensure!(
                        brighter > 100,
                        "point light did not affect the original shader"
                    );
                } else {
                    if index == 0 {
                        base = image.rgba;
                    }
                    masks.push(mask);
                }
            }
            for pair in masks.windows(2) {
                let changed = pair[0].iter().zip(&pair[1]).filter(|(a, b)| a != b).count();
                eprintln!("grass silhouette changed {changed}");
                anyhow::ensure!(changed > 20, "stationary grass");
            }
            Ok(())
        })();
        fs::remove_dir_all(root)?;
        result
    }
}
