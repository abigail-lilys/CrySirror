// SPDX-License-Identifier: MPL-2.0
use super::fixture;
use crate::{
    CameraRecord, GroundMap, Model,
    stage::{Frame, Stage},
    tracks::{TextureMode, Tracks},
};
use anyhow::Result;
use crysirror_core::service::{InputFrame, buttons};
use crysirror_puppet::cpu_snapshot::SnapshotTexture;
use crysirror_scene::primitive_scene::{Lens, Light};
use std::{sync::Arc, time::Duration};

const MARKER: &str = r#"xof 0302txt 0032
Frame root {
 Mesh triangle {
  3; -0.5;-0.5;0;,0.5;-0.5;0;,0;0.5;0;;
  1;3;0,1,2;;
  MeshTextureCoords {3;0;0;,1;0;,0.5;1;;}
 }
}
AnimTicksPerSecond {10;}
AnimationSet raise {Animation { {root}
 AnimationKey {2;2;0;3;0,0,0;;,10;3;0,0.25,0;;; }
} }
"#;
const MAT: &str = r#"MaterialAnimationSet paint {
 MaterialAnimation fade {
  {marker}
  MaterialAnimationKey {
   0;
   1;0;0;1;;
   4;
   0;0;0;;
   0;0;0;;
  }
  MaterialAnimationKey {
   10;
   0;0;1;1;;
   8;
   0;0;0;;
   0;0;0;;
  }
 }
}
"#;
const LAMP: &str = r#"LightAnimationSet day {
 LightAnimation {
  {sky}
  LightAnimationKey {
   0;
   0;1;0;;
   1;;
   1;2;;
  }
  LightAnimationKey {
   10;
   0;0;1;;
   1;;
   1;2;;
  }
 }
}
"#;
const TILE: &str = r#"TextureAnimationSet atlas {
 TextureAnimation {
  {marker}
  1;
  2;
  1;
  0;
  0;
  1;
  5;
  0;
  0;
  0;
 }
}
"#;
fn scene(text: &str) -> Result<Stage> {
    let doc = format!("{MARKER}{text}");
    let model = Arc::new(Model::load(doc.as_bytes(), None)?);
    let mut s = Stage::new(
        CameraRecord([0., 0., 0., 0., 0., 0., -2.]),
        Lens::Perspective {
            degrees: 60.,
            aspect: 1.,
        },
        [0.1, 100.],
        10,
    )?;
    let a = s.add_actor(b"marker", model)?;
    a.lit = true;
    if text.contains("TextureAnimationSet") {
        a.texture = Some(SnapshotTexture {
            size: [2, 1],
            rgba: vec![255, 0, 0, 255, 0, 255, 0, 255].into(),
        });
    }
    s.add_light(
        b"sky",
        Light {
            color: [255; 3],
            direction: None,
            intensity: 1.,
        },
    )?;
    s.bind(Tracks::read(doc.as_bytes())?)?;
    Ok(s)
}
fn pixel(frame: &Frame) -> Result<[u8; 4]> {
    let image = frame.render([64, 64], &|| Ok(()))?;
    let at = (32 * 64 + 32) * 4;
    Ok(image.rgba[at..at + 4].try_into()?)
}
fn snapshot(stage: &mut Stage, ms: u64) -> Result<[u8; 4]> {
    pixel(&stage.step(Duration::from_millis(ms), InputFrame::default())?)
}

#[test]
fn material_keys_interpolate_in_rendered_output_and_hold_last_key() -> Result<()> {
    let mut s = scene(MAT)?;
    let first = s.step(Duration::ZERO, InputFrame::default())?;
    assert_eq!(pixel(&first)?, [255, 0, 0, 255]);
    assert_eq!(snapshot(&mut s, 500)?, [128, 0, 128, 255]);
    assert_eq!(snapshot(&mut s, 1000)?, [0, 0, 255, 255]);
    assert_eq!(pixel(&first)?, [255, 0, 0, 255]);
    Ok(())
}
#[test]
fn light_color_reaches_the_shared_shading_pass() -> Result<()> {
    let mut s = scene(LAMP)?;
    assert_eq!(snapshot(&mut s, 0)?, [0, 255, 0, 255]);
    assert_eq!(snapshot(&mut s, 500)?, [0, 128, 128, 255]);
    assert_eq!(snapshot(&mut s, 500)?, [0, 0, 255, 255]);
    Ok(())
}
#[test]
fn atlas_changes_sampled_pixels_at_exact_intervals() -> Result<()> {
    let red = [255, 0, 0, 255];
    let green = [0, 255, 0, 255];
    let mut s = scene(TILE)?;
    assert_eq!(snapshot(&mut s, 499)?, red);
    assert_eq!(snapshot(&mut s, 1)?, green);
    assert_eq!(snapshot(&mut s, 500)?, red);
    let mut selected = Tracks::read(format!("{MARKER}{TILE}").as_bytes())?;
    selected.textures[0].data.mode = TextureMode::Once;
    s.bind(selected)?;
    assert_eq!(snapshot(&mut s, 2000)?, green);
    let mut manual = Tracks::read(format!("{MARKER}{TILE}").as_bytes())?;
    manual.textures[0].data.mode = TextureMode::Manual;
    s.bind(manual)?;
    s.actor_mut(b"marker").unwrap().manual_pattern = Some(1);
    assert_eq!(snapshot(&mut s, 0)?, green);
    s.actor_mut(b"marker").unwrap().manual_pattern = Some(0);
    assert_eq!(snapshot(&mut s, 0)?, red);
    Ok(())
}
#[test]
fn animation_route_camera_and_pause_share_one_frame_boundary() -> Result<()> {
    let mut s = scene(MAT)?;
    let map = Arc::new(GroundMap::parse(&fixture(4, 3))?);
    let actor = s.actor_mut(b"marker").unwrap();
    actor.animation.select(0, false, None)?;
    actor.walk(map.clone(), 0, 2, 1.)?;
    assert!(actor.walk(map, 2, 0, 1.).is_err());
    s.editing_camera = true;
    let alt = CameraRecord([0., 0., 0.5, 0., 0., 0., -2.]);
    s.presets.append(alt)?;
    let r = InputFrame {
        buttons_pressed: buttons::KEY_R,
        ..Default::default()
    };
    s.paused = true;
    assert_eq!(
        pixel(&s.step(Duration::from_secs(2), r)?)?,
        [255, 0, 0, 255]
    );
    assert_ne!(s.camera, alt);
    s.paused = false;
    let frame = s.step(Duration::from_millis(500), r)?;
    assert_eq!(s.camera, alt);
    assert_eq!(pixel(&frame)?, [128, 0, 128, 255]);
    let object = &frame.scene.objects[0];
    assert_eq!(object.chain[0].position, [0.5, 0., 0.]);
    let tri = object.shape.collision_triangles(&object.chain, false)?;
    assert_eq!(tri[0][0], [0., -0.375, 0.]);
    let actor = s.actor(b"marker").unwrap();
    assert!(actor.walking());
    let last = s.step(Duration::from_secs(4), Default::default())?;
    assert_eq!(last.scene.objects[0].chain[0].position, [2., 0., 0.]);
    assert!(!s.actor(b"marker").unwrap().walking());
    Ok(())
}
#[test]
fn failed_bind_and_failed_step_preserve_time_and_camera_input() -> Result<()> {
    let mut s = scene(TILE)?;
    let bad = Tracks::read(format!("{MARKER}{}", MAT.replace("{marker}", "{missing}")).as_bytes())?;
    assert!(s.bind(bad).is_err());
    let mut unsupported = Tracks::read(format!("{MARKER}{TILE}").as_bytes())?;
    unsupported.textures[0].data.mode = TextureMode::Random1;
    assert!(s.bind(unsupported).is_err());
    s.editing_camera = true;
    let saved = s.actor_mut(b"marker").unwrap().texture.take().unwrap();
    let store = InputFrame {
        buttons_pressed: buttons::KEY_S,
        ..Default::default()
    };
    assert!(s.step(Duration::from_millis(500), store).is_err());
    assert!(s.presets.records().is_empty());
    s.actor_mut(b"marker").unwrap().texture = Some(saved);
    assert_eq!(snapshot(&mut s, 0)?, [255, 0, 0, 255]);
    Ok(())
}

#[test]
fn caller_supplied_camera_model_and_texture_retry_cancelled_frames() -> Result<()> {
    let lens = Lens::Perspective {
        degrees: 60.,
        aspect: 1.,
    };
    let mut slots = crate::CameraBank::default();
    let first = CameraRecord([0., 0., 0., 0., 0., 0., -2.]);
    let second = CameraRecord([0., 0., 0., 0., 0., 0., -3.]);
    slots.append(first)?;
    slots.append(second)?;
    let bank = slots.encode();
    assert!(Stage::from_camera_bank(&bank, 2, lens, [0.1, 20.], 10).is_err());
    let mut s = Stage::from_camera_bank(&bank, 1, lens, [0.1, 20.], 10)?;
    s.editing_camera = true;
    let scene = format!("{MARKER}{TILE}");
    let actor = s.add_actor(b"marker", Arc::new(Model::load(scene.as_bytes(), None)?))?;
    let mut bmp = [0u8; 62];
    bmp[..2].copy_from_slice(b"BM");
    bmp[2] = 62;
    bmp[10] = 54;
    bmp[14] = 40;
    bmp[18] = 2;
    bmp[22] = 1;
    bmp[26] = 1;
    bmp[28] = 24;
    bmp[34] = 8;
    bmp[54..60].copy_from_slice(&[0, 0, 255, 0, 255, 0]);
    actor.load_texture(&bmp)?;
    assert!(actor.load_texture(&[0; 2]).is_err());
    s.bind(Tracks::read(scene.as_bytes())?)?;
    let r = InputFrame {
        buttons_pressed: buttons::KEY_R,
        ..Default::default()
    };
    let delta = Duration::from_millis(500);
    let cancelled = s.step_with(delta, r, |frame| {
        frame.render([64, 64], &|| anyhow::bail!("cancelled"))
    });
    assert_eq!(cancelled.err().unwrap().to_string(), "cancelled");
    assert_eq!(s.camera, second);
    assert_eq!(
        s.step_with(delta, r, |frame| pixel(&frame))?,
        [0, 255, 0, 255]
    );
    assert_eq!(s.camera, first);
    Ok(())
}

#[test]
fn ai2_walk_wait_and_clip_share_the_scene_commit() -> Result<()> {
    use crate::ai2::{Program, Status};
    let mut stage = scene("")?;
    let actor = stage.actor_mut(b"marker").unwrap();
    actor.walk(Arc::new(GroundMap::parse(&fixture(4, 3))?), 0, 2, 10.)?;
    actor.start_behavior(Program::select(52, Default::default())?);
    actor.bind_pose(10, 0, false, None)?;
    actor.bind_pose(1, 0, false, None)?;
    let input = InputFrame::default();
    let dt = Duration::from_millis(50);
    stage.paused = true;
    stage.step(dt, input)?;
    assert_eq!(stage.actor(b"marker").unwrap().position.x, 0.);
    stage.paused = false;
    let result: Result<()> = stage.step_with(dt, input, |_| anyhow::bail!("busy"));
    assert!(result.is_err());
    let actor = stage.actor(b"marker").unwrap();
    assert_eq!(actor.position.x, 0.);
    assert_eq!(actor.behavior().unwrap().motion().pose, 0);
    for n in 1..=4 {
        let frame = stage.step(dt, input)?;
        let actor = stage.actor(b"marker").unwrap();
        assert_eq!(actor.position.x, 0.5 * n as f32);
        let object = &frame.scene.objects[0];
        let mesh = object.shape.collision_triangles(&object.chain, false)?;
        assert!((mesh[0][0][1] - (-0.5 + 0.0125 * n as f32)).abs() < 1e-6);
        assert_eq!(actor.behavior().unwrap().motion().pose, 10);
    }
    let vm = stage.actor(b"marker").unwrap().behavior().unwrap();
    assert_eq!((vm.status(), vm.pc()), (Status::Next, 1));
    let frame = stage.step(dt, input)?;
    let object = &frame.scene.objects[0];
    let mesh = object.shape.collision_triangles(&object.chain, false)?;
    assert!((mesh[0][0][1] + 0.4875).abs() < 1e-6);
    let vm = stage.actor(b"marker").unwrap().behavior().unwrap();
    assert_eq!(vm.motion().pose, 1);
    assert_eq!(vm.elapsed_seconds(), 0.05);
    for _ in 1..20 {
        stage.step(dt, input)?;
    }
    assert_eq!(
        stage.actor(b"marker").unwrap().behavior().unwrap().status(),
        Status::Finished
    );
    Ok(())
}

#[test]
fn ai2_scene_entry_rejects_a_partial_actor_frame() -> Result<()> {
    use crate::ai2::{
        Program,
        scene::{Director, Event, Mode},
    };
    use crysirror_core::service::{InputSourcesFrame, extended_keys};
    let mut stage = scene("")?;
    let actor = stage.actor_mut(b"marker").unwrap();
    actor.start_behavior(Program::select(11, Default::default())?);
    actor.bind_pose(10, 0, false, None)?;
    let mut director = Director::default();
    let dt = Duration::from_millis(64);
    let skip = InputSourcesFrame {
        extended_keys: extended_keys::KEY_X,
        ..Default::default()
    };
    director.step_with(dt, &skip, Event::None, Ok)?;
    for event in [Event::Menu(3), Event::Accept, Event::Accept] {
        director.step_with(dt, &Default::default(), event, Ok)?;
    }
    let mut present = |stage: &mut Stage| {
        director.step_with(dt, &Default::default(), Event::None, |tick| {
            assert_eq!(
                (tick.mode, tick.enter, tick.leave),
                (Mode::Game, true, Some(Mode::Setup))
            );
            stage.step_with(tick.elapsed, Default::default(), |frame| {
                frame.render([32, 32], &|| Ok(()))
            })
        })
    };
    assert!(present(&mut stage).is_err());
    let actor = stage.actor_mut(b"marker").unwrap();
    assert_eq!(actor.behavior().unwrap().elapsed_seconds(), 0.);
    actor.bind_pose(1, 0, false, None)?;
    let image = present(&mut stage)?;
    assert_eq!(image.width, 32);
    assert_eq!(
        stage
            .actor(b"marker")
            .unwrap()
            .behavior()
            .unwrap()
            .elapsed_seconds(),
        0.064
    );
    Ok(())
}

#[test]
#[ignore = "requires ILLUSION_GMAP_DIR with loose unprotected maps"]
fn ai2_behavior_traverses_supplied_map_routes() -> Result<()> {
    use crate::ai2::{Program, Status};
    use anyhow::Context;
    let root = std::env::var_os("ILLUSION_GMAP_DIR").context("ILLUSION_GMAP_DIR")?;
    let mut walked = 0;
    for file in std::fs::read_dir(root)? {
        let file = file?;
        let name = file.file_name().to_string_lossy().to_ascii_lowercase();
        if !file.file_type()?.is_file() || !name.starts_with("gmap") || !name.ends_with(".dat") {
            continue;
        }
        anyhow::ensure!(
            file.metadata()?.len() <= GroundMap::MAX_BYTES as u64,
            "oversize ground map"
        );
        let map = Arc::new(GroundMap::parse(&std::fs::read(file.path())?)?);
        'route: for from in 0..map.nodes().len() {
            for to in 0..map.nodes().len() {
                let Some(distance) = map.route_distance(from, to)? else {
                    continue;
                };
                if from == to || distance <= 0. {
                    continue;
                }
                let mut stage = scene("")?;
                let actor = stage.actor_mut(b"marker").unwrap();
                // Supply a synthetic actor and a speed of one route per second.
                actor.walk(map.clone(), from, to, distance.into())?;
                actor.start_behavior(Program::select(52, Default::default())?);
                let mut visited_wait = false;
                for _ in 0..45 {
                    stage.step(Duration::from_millis(50), InputFrame::default())?;
                    let actor = stage.actor(b"marker").unwrap();
                    let behavior = actor.behavior().unwrap();
                    if behavior.current() == Some(1) {
                        assert!(!actor.walking());
                        assert_eq!(actor.position, map.nodes()[to].position);
                        visited_wait = true;
                    }
                    if behavior.status() == Status::Finished {
                        break;
                    }
                }
                assert!(visited_wait);
                assert_eq!(
                    stage.actor(b"marker").unwrap().behavior().unwrap().status(),
                    Status::Finished
                );
                // Same topology, now let the native roaming request choose
                // the activity. The object transform is a test binding.
                let mut automatic = scene("")?;
                automatic
                    .actor_mut(b"marker")
                    .unwrap()
                    .set_controller(roam_control(map.clone(), from, to, distance.into(), 2)?);
                for _ in 0..150 {
                    automatic.step(Duration::from_millis(50), InputFrame::default())?;
                    if automatic
                        .actor(b"marker")
                        .unwrap()
                        .behavior()
                        .unwrap()
                        .status()
                        == Status::Finished
                    {
                        break;
                    }
                }
                let actor = automatic.actor(b"marker").unwrap();
                assert_eq!(actor.position, map.nodes()[to].position);
                assert_eq!(actor.behavior().unwrap().program().selector(), Some(55));
                assert_eq!(actor.behavior().unwrap().status(), Status::Finished);
                walked += 1;
                break 'route;
            }
        }
    }
    assert!(walked > 0);
    eprintln!("AI2 completed directed and planner-driven walks on {walked} supplied maps");
    Ok(())
}

fn roam_control(
    map: Arc<GroundMap>,
    from: usize,
    to: usize,
    speed: f64,
    seed: u32,
) -> Result<crate::stage::Controller> {
    use crate::{
        ai2::{Destination, Planner},
        stage::{Controller, Place},
    };
    let mut p = Planner::new(seed);
    p.stimuli.roam = true;
    let mut c = Controller::new(map, 1, from, speed, p)?;
    for kind in 0..3 {
        c.bind(
            Destination::Object {
                map: 1,
                group: 0,
                kind,
            },
            Place {
                node: to,
                yaw: 0.,
                motion: 99,
            },
        )?;
    }
    Ok(c)
}

#[test]
fn ai2_roam_commits_random_choices_walk_turn_and_pose_together() -> Result<()> {
    use crate::ai2::Status;
    let map = Arc::new(GroundMap::parse(&fixture(4, 3))?);
    let delta = Duration::from_millis(50);
    for (seed, id, pose) in [(2, 55, 1), (6, 56, 19), (1, 57, 29)] {
        let mut s = scene("")?;
        let a = s.actor_mut(b"marker").unwrap();
        a.set_controller(roam_control(map.clone(), 0, 2, 10., seed)?);
        a.bind_pose(10, 0, true, None)?;
        a.bind_pose(pose, 0, true, None)?;
        assert!(
            s.step_with(delta, InputFrame::default(), |_| -> Result<()> {
                anyhow::bail!("queue full")
            })
            .is_err()
        );
        assert!(s.actor(b"marker").unwrap().behavior().is_none());
        let first = s.step(delta, InputFrame::default())?;
        assert!(
            (first.scene.objects[0].chain[0].rotation[1] + std::f32::consts::FRAC_PI_2).abs()
                < 1e-5
        );
        let a = s.actor(b"marker").unwrap();
        assert_eq!(a.controller().unwrap().current().unwrap().selector, id);
        assert_eq!(a.position.x, 0.5);
        s.paused = true;
        s.step(delta, InputFrame::default())?;
        assert_eq!(s.actor(b"marker").unwrap().position.x, 0.5);
        s.paused = false;
        for _ in 0..340 {
            s.step(delta, InputFrame::default())?;
            if s.actor(b"marker").unwrap().behavior().unwrap().status() == Status::Finished {
                break;
            }
        }
        let a = s.actor(b"marker").unwrap();
        assert_eq!(a.position, map.nodes()[2].position);
        assert!(a.yaw.abs() <= 2_f32.to_radians());
        let vm = a.behavior().unwrap();
        assert_eq!(vm.status(), Status::Finished);
        assert_eq!(vm.motion().pose, pose);
        s.step(delta, InputFrame::default())?;
        assert_eq!(
            s.actor(b"marker").unwrap().behavior().unwrap().status(),
            Status::Next
        );
    }
    Ok(())
}

#[test]
fn ai2_rest_waits_for_five_game_hours_even_across_midnight() -> Result<()> {
    use crate::{
        ai2::{Destination, LocationEvent, Planner},
        stage::{Controller, DayClock, Place},
    };
    let mut s = scene("")?;
    let target = s.add_actor(b"player", Arc::new(Model::load(MARKER.as_bytes(), None)?))?;
    target.position.y = 40.;
    target.external_pose = 7;
    let mut p = Planner::new(1);
    p.counters[3] = 16;
    let mut c = Controller::new(Arc::new(GroundMap::parse(&fixture(4, 3))?), 1, 0, 10., p)?;
    c.bind(
        Destination::Fixed(19),
        Place {
            node: 2,
            yaw: 0.,
            motion: 0,
        },
    )?;
    let actor = s.actor_mut(b"marker").unwrap();
    actor.set_target(Some(b"player"))?;
    actor.set_controller(c);
    s.day_clock = Some(DayClock::new(
        Duration::from_secs(24),
        Duration::from_secs(22),
    )?);
    for _ in 0..99 {
        s.step(Duration::from_millis(50), InputFrame::default())?;
    }
    let actor = s.actor(b"marker").unwrap();
    assert_eq!(actor.controller().unwrap().current().unwrap().selector, 41);
    assert_eq!(actor.behavior().unwrap().current(), Some(33));
    assert_eq!(actor.behavior().unwrap().motion().pose, 31);
    assert_eq!(s.day_clock.unwrap().hour(), 2);
    let rejected: Result<()> =
        s.step_with(Duration::from_millis(50), InputFrame::default(), |_| {
            anyhow::bail!("reject")
        });
    assert!(rejected.is_err());
    assert_eq!(s.day_clock.unwrap().hour(), 2);
    s.step(Duration::from_millis(50), InputFrame::default())?;
    let actor = s.actor(b"marker").unwrap();
    assert_eq!(
        actor.behavior().unwrap().motion().location_event,
        Some(LocationEvent::Rested)
    );
    assert_eq!(actor.controller().unwrap().planner.counters, [0; 6]);
    assert!(actor.controller().unwrap().planner.rested);
    Ok(())
}

#[test]
fn ai2_actor_effects_are_published_once_with_their_frame() -> Result<()> {
    use crate::{
        ai2::{Destination, LocationEvent, Planner, Reaction},
        stage::{Controller, Place},
    };
    let mut s = scene("")?;
    let target = s.add_actor(b"player", Arc::new(Model::load(MARKER.as_bytes(), None)?))?;
    target.position.x = 40.;
    let mut planner = Planner::new(1);
    planner.counters[1] = 6;
    let mut c = Controller::new(
        Arc::new(GroundMap::parse(&fixture(4, 3))?),
        1,
        0,
        10.,
        planner,
    )?;
    c.bind(
        Destination::Object {
            map: 1,
            group: 0,
            kind: 5,
        },
        Place {
            node: 2,
            yaw: std::f32::consts::FRAC_PI_2,
            motion: 1,
        },
    )?;
    let a = s.actor_mut(b"marker").unwrap();
    a.set_target(Some(b"player"))?;
    a.set_controller(c);
    let mut sounds = 0;
    let mut continued = 0;
    let mut end = 0;
    let delta = Duration::from_millis(50);
    for _ in 0..230 {
        let frame = s.step(delta, InputFrame::default())?;
        let (name, m) = &frame.motions[0];
        assert_eq!(&**name, b"marker");
        if m.play_e00 {
            sounds += 1;
            s.paused = true;
            assert!(s.step(delta, InputFrame::default())?.motions.is_empty());
            s.paused = false;
        }
        continued += usize::from(m.reaction == Some(Reaction::Continue));
        if m.location_event == Some(LocationEvent::Activity42Finished) {
            assert!(m.play_e0218);
            end += 1;
            break;
        }
    }
    assert_eq!((sounds, continued, end), (1, 1, 1));
    assert_eq!(
        s.actor(b"marker")
            .unwrap()
            .controller()
            .unwrap()
            .planner
            .counters[1],
        0
    );
    Ok(())
}

#[test]
fn ai2_target_snapshot_drives_turns_and_missing_target_rolls_back() -> Result<()> {
    use crate::ai2::Program;
    let mut s = scene("")?;
    let a = s.actor_mut(b"marker").unwrap();
    a.set_target(Some(b"leader"))?;
    a.start_behavior(Program::select(34, Default::default())?);
    let step = Duration::from_millis(50);
    assert!(s.step(step, InputFrame::default()).is_err());
    let target = s.add_actor(b"leader", Arc::new(Model::load(MARKER.as_bytes(), None)?))?;
    let map = Arc::new(GroundMap::parse(&fixture(4, 3))?);
    target.walk(map, 0, 2, 10.)?;
    let first = s.step(step, InputFrame::default())?;
    assert_eq!(first.elapsed, step);
    assert_eq!(s.actor(b"marker").unwrap().yaw, 0.);
    let second = s.step(step, InputFrame::default())?;
    assert!(second.scene.objects[0].chain[0].rotation[1] < 0.);
    for _ in 0..24 {
        s.step(step, InputFrame::default())?;
    }
    let a = s.actor(b"marker").unwrap();
    assert!(a.yaw > 1.39);
    assert!(a.behavior().unwrap().elapsed_seconds() > 0.);
    Ok(())
}

#[test]
fn ai2_outbound_and_return_walk_keep_the_program_cursor() -> Result<()> {
    use crate::{
        ai2::{Destination, LocationEvent, Planner, Status},
        stage::{Controller, Place},
    };
    let mut bytes = fixture(4, 3);
    let matrix = bytes.len() - 9 * 256;
    let offset = matrix + 6 * 255;
    bytes[offset..offset + 3].copy_from_slice(&[2, 1, 0]);
    bytes[matrix + 9 * 255 + 6] = 3;
    let map = Arc::new(GroundMap::parse(&bytes)?);
    let mut p = Planner::new(1);
    p.counters[4] = 15;
    let mut control = Controller::new(map, 2, 0, 10., p)?;
    control.bind(
        Destination::Fixed(39),
        Place {
            node: 0,
            yaw: 0.,
            motion: 1,
        },
    )?;
    control.bind(
        Destination::Fixed(41),
        Place {
            node: 2,
            yaw: 0.,
            motion: 21,
        },
    )?;
    let mut s = scene("")?;
    s.actor_mut(b"marker").unwrap().set_controller(control);
    let mut visited = Vec::new();
    let mut cues = 0;
    let mut fades = vec![];
    let mut events = vec![];
    for _ in 0..700 {
        let frame = s.step(Duration::from_millis(50), InputFrame::default())?;
        let m = frame.motions[0].1;
        cues += usize::from(m.activity_cue);
        if let Some(alpha) = m.fade {
            fades.push(alpha);
        }
        if let Some(e) = m.location_event {
            events.push(e);
        }
        let a = s.actor(b"marker").unwrap();
        let vm = a.behavior().unwrap();
        if visited.last() != Some(&vm.pc()) {
            visited.push(vm.pc());
        }
        if vm.current() == Some(37) {
            assert_eq!(a.position.x, 2.);
        }
        if vm.status() == Status::Finished {
            break;
        }
    }
    assert_eq!(
        events,
        [
            LocationEvent::Outbound,
            LocationEvent::Return,
            LocationEvent::Activity38Finished
        ]
    );
    assert_eq!(visited, (1..=8).collect::<Vec<_>>());
    assert_eq!(cues, 2);
    assert_eq!(fades.first(), Some(&0.));
    assert_eq!(fades.last(), Some(&1.));
    assert!(fades.windows(2).all(|pair| pair[1] > pair[0]));
    let a = s.actor(b"marker").unwrap();
    assert_eq!(a.position.x, 0.);
    assert_eq!(a.controller().unwrap().planner.counters, [0; 6]);
    Ok(())
}

fn connected_map() -> Result<Arc<GroundMap>> {
    // Four nodes with all directed point pairs. Use distances large enough
    // for a player to be outside the 32-unit dining trigger.
    let mut bytes = fixture(4, 4);
    let matrix = bytes.len() - 16 * 256;
    for i in 0..4 {
        let x = matrix - (4 - i) * 27;
        bytes[x..x + 4].copy_from_slice(&(i as f32 * 20.).to_le_bytes());
        for j in 0..4 {
            if i == j {
                continue;
            }
            let index = i * 4 + j;
            let offset = matrix + index * 255;
            bytes[offset..offset + 255].fill(255);
            bytes[offset..offset + 2].copy_from_slice(&[i as u8, j as u8]);
            bytes[matrix + 16 * 255 + index] = 2;
        }
    }
    Ok(Arc::new(GroundMap::parse(&bytes)?))
}

fn dining_stage() -> Result<Stage> {
    use crate::{
        ai2::{Destination, Planner},
        stage::{Controller, Place},
    };
    let map = connected_map()?;
    let mut planner = Planner::new(123);
    planner.counters[2] = 8;
    let mut control = Controller::new(map, 1, 0, 200., planner)?;
    for node in 0..3 {
        control.bind(
            Destination::Fixed(51 + node as u8),
            Place {
                node,
                yaw: 0.,
                motion: 1,
            },
        )?;
    }
    let mut s = scene("")?;
    let a = s.actor_mut(b"marker").unwrap();
    a.set_controller(control);
    a.observations.dining.player_area = Some(2);
    let model = Arc::new(Model::load(MARKER.as_bytes(), None)?);
    s.add_actor(b"Dining_chawan", model.clone())?;
    s.add_actor(b"Dining_rice", model.clone())?;
    s.add_actor(b"Dining_Wine", model.clone())?;
    s.add_actor(b"player", model)?;
    Ok(s)
}

#[test]
fn dining_routes_table_and_interaction_follow_live_intents() -> Result<()> {
    use crate::ai2::{KitchenSound, LocationEvent, Status};
    for (area, x, height, visible, tail) in [
        (1, 20., 20., true, &[53, 49, 50, 47, 48, 55][..]),
        (
            1,
            60.,
            0.,
            true,
            &[106, 107, 108, 112, 53, 49, 50, 47, 48, 55],
        ),
        (1, 60., 21., false, &[113, 53, 49, 50, 47, 48, 55]),
        (2, 60., 0., false, &[113, 53, 49, 50, 47, 48, 55]),
    ] {
        let mut s = dining_stage()?;
        s.actor_mut(b"player").unwrap().position = glam::Vec3::new(x, height, 0.);
        if area == 1 {
            let a = s.actor_mut(b"marker").unwrap();
            a.set_target(Some(b"player"))?;
            a.observations.target_visible = visible;
        }
        let step = Duration::from_millis(50);
        let mut seen = vec![];
        let mut fade_midpoint = false;
        let mut half_visible = false;
        let mut sounds = [0; 2];
        let mut acknowledged = false;
        let mut rejected = false;
        for _ in 0..1200 {
            let a = s.actor_mut(b"marker").unwrap();
            let op = a.behavior().and_then(|vm| vm.current());
            if op == Some(106) && a.position.x >= 51. {
                a.observations.dining.engaged = true;
            }
            if op == Some(107) && !acknowledged {
                let wait = s.step(step, InputFrame::default())?;
                assert!(wait.motions[0].1.dining.request_interaction);
                let a = s.actor_mut(b"marker").unwrap();
                assert_eq!(a.behavior().unwrap().current(), Some(107));
                a.observations.dining.acknowledged = true;
                acknowledged = true;
            }
            if op == Some(54) && !rejected && visible && x == 20. {
                let reject: Result<()> =
                    s.step_with(step, InputFrame::default(), |_| anyhow::bail!("cancel"));
                assert!(reject.is_err());
                assert_eq!(
                    s.actor(b"marker")
                        .unwrap()
                        .behavior()
                        .unwrap()
                        .program()
                        .slots()
                        .len(),
                    17
                );
                rejected = true;
            }
            let frame = s.step(step, InputFrame::default())?;
            let a = s.actor(b"marker").unwrap();
            let vm = a.behavior().unwrap();
            let m = frame.motions[0].1;
            let alpha = frame.scene.objects[1].opacity;
            half_visible |= alpha > 0. && alpha < 1.;
            if m.dining.move_to_table {
                assert_eq!(m.fade, Some(1.));
                assert_eq!(a.position.x, 20.);
                assert_eq!(frame.scene.objects[2].opacity, 0.);
                fade_midpoint = true;
            }
            match m.dining.sound {
                Some(KitchenSound::Start(_)) => sounds[0] += 1,
                Some(KitchenSound::Stop) => sounds[1] += 1,
                _ => {}
            }
            if vm.current() == Some(54) {
                assert_eq!(frame.scene.objects[3].opacity, 1.);
                assert_eq!(a.position.x, 20.);
            }
            if matches!(vm.current(), Some(106 | 107 | 108 | 112)) {
                assert_eq!(vm.intent(), Some(28));
            }
            if vm.pc() >= 17 && vm.current().is_some() && seen.last() != vm.current().as_ref() {
                seen.push(vm.current().unwrap());
            }
            if vm.status() == Status::Finished {
                assert_eq!(m.location_event, Some(LocationEvent::DiningFinished));
                assert_eq!(alpha, 0.);
                assert_eq!(a.position.x, 0.);
                break;
            }
        }
        assert_eq!(seen, tail);
        assert!(half_visible);
        assert_eq!(acknowledged, tail.contains(&107));
        assert_eq!(fade_midpoint, area == 1);
        assert_eq!(sounds, if area == 1 { [4, 4] } else { [0, 0] });
        let a = s.actor(b"marker").unwrap();
        assert_eq!(a.behavior().unwrap().status(), Status::Finished);
        assert_eq!(a.controller().unwrap().planner.counters[2], 0);
        assert!(!a.controller().unwrap().planner.locked);
    }
    Ok(())
}

#[test]
fn search_filters_map_level_excluded_transforms_and_commits_area_atomically() -> Result<()> {
    use crate::{
        ai2::{Destination, Planner},
        stage::{Controller, Place},
    };
    let map = connected_map()?;
    let mut p = Planner::new(7);
    p.counters[1] = 8;
    let mut c = Controller::new(map.clone(), 2, 0, 200., p)?;
    for area in [0, 1, 3] {
        c.bind_area(area, map.clone(), 0)?;
        c.bind(
            Destination::Object {
                map: area,
                group: 0,
                kind: 3,
            },
            Place {
                node: 2,
                yaw: 0.,
                motion: 21,
            },
        )?;
    }
    c.bind(
        Destination::Object {
            map: 1,
            group: 0,
            kind: 3,
        },
        Place {
            node: 1,
            yaw: 0.,
            motion: 21,
        },
    )?;
    // Map 3 is above map 2's search level. Reject the interior of the
    // rectangle on maps 0 and 1, preserving map 1's point on the edge.
    for area in [0, 1] {
        c.exclude_rect(area, [20., -1., 41., 1.])?;
    }
    let mut s = scene("")?;
    s.visible_area = Some(2);
    s.actor_mut(b"marker").unwrap().set_controller(c);
    let step = Duration::from_millis(50);
    let reject: Result<()> = s.step_with(step, InputFrame::default(), |_| anyhow::bail!("cancel"));
    assert!(reject.is_err());
    assert_eq!(s.actor(b"marker").unwrap().area(), Some(2));
    let frame = s.step(step, InputFrame::default())?;
    assert_eq!(frame.scene.objects[0].opacity, 0.);
    assert_eq!(s.actor(b"marker").unwrap().area(), Some(1));
    s.visible_area = Some(1);
    let frame = s.step(step, InputFrame::default())?;
    assert_eq!(frame.scene.objects[0].opacity, 1.);
    let a = s.actor(b"marker").unwrap();
    assert_eq!(a.position.x, 20.);
    assert_eq!(a.behavior().unwrap().current(), Some(45));
    Ok(())
}

#[test]
fn encounter_uses_farthest_forward_transform_and_can_yield_to_other_needs() -> Result<()> {
    use crate::{
        ai2::{Destination, LocationEvent, Planner},
        stage::{Controller, Place},
    };
    for interrupt in [false, true] {
        let mut s = scene("")?;
        let mut c = Controller::new(connected_map()?, 0, 1, 200., Planner::new(4))?;
        c.bind(
            Destination::Fixed(1),
            Place {
                node: 1,
                yaw: 0.,
                motion: 19,
            },
        )?;
        for node in [0, 2, 3] {
            c.bind(
                Destination::Object {
                    map: 0,
                    group: 0,
                    kind: 2,
                },
                Place {
                    node,
                    yaw: 0.,
                    motion: 19,
                },
            )?;
        }
        let a = s.actor_mut(b"marker").unwrap();
        a.set_controller(c);
        a.set_target(Some(b"player"))?;
        let target = s.add_actor(b"player", Arc::new(Model::load(MARKER.as_bytes(), None)?))?;
        target.position = glam::Vec3::new(10., 40., 0.);
        target.yaw = std::f32::consts::FRAC_PI_2;
        let step = Duration::from_millis(50);
        for _ in 0..3 {
            s.step(step, InputFrame::default())?;
        }
        let a = s.actor_mut(b"marker").unwrap();
        assert_eq!(a.behavior().unwrap().current(), Some(117));
        if interrupt {
            a.planner_mut().unwrap().counters[2] = 8;
            let frame = s.step(step, InputFrame::default())?;
            assert_eq!(
                frame.motions[0].1.location_event,
                Some(LocationEvent::EncounterFinished)
            );
            assert!(
                !s.actor(b"marker")
                    .unwrap()
                    .controller()
                    .unwrap()
                    .planner
                    .locked
            );
            continue;
        }
        s.actor_mut(b"player").unwrap().position = glam::Vec3::new(20., 0., 0.);
        for _ in 0..2 {
            s.step(step, InputFrame::default())?;
        }
        let vm = s.actor(b"marker").unwrap().behavior().unwrap();
        assert_eq!(vm.program().slots(), [94, 114, 117, 118, 137, 138]);
        for _ in 0..4 {
            s.step(step, InputFrame::default())?;
        }
        let a = s.actor(b"marker").unwrap();
        assert_eq!(a.position.x, 60.);
        assert_eq!(a.behavior().unwrap().current(), Some(138));
        let frame = s.step(step, InputFrame::default())?;
        assert_eq!(
            frame.motions[0].1.location_event,
            Some(LocationEvent::EncounterFinished)
        );
    }
    Ok(())
}

#[test]
fn signal_and_approach_append_routes_once_and_release_the_planner() -> Result<()> {
    use crate::{
        ai2::{Destination, EncounterSound, Planner, Status, WorldReaction},
        stage::{Controller, Place},
    };
    for reaction in [WorldReaction::Signal, WorldReaction::Approach] {
        let mut planner = Planner::new(3);
        planner.stimuli.reaction = Some(reaction);
        let mut control = Controller::new(connected_map()?, 5, 0, 200., planner)?;
        for node in 0..4 {
            let place = Place {
                node,
                yaw: 0.,
                motion: 1,
            };
            control.bind(Destination::Approach, place)?;
            if node == 0 || node == 3 {
                control.bind(
                    Destination::Object {
                        map: 5,
                        group: 0,
                        kind: if node == 0 { 0 } else { 2 },
                    },
                    place,
                )?;
            }
        }
        let mut s = scene("")?;
        let actor = s.actor_mut(b"marker").unwrap();
        actor.set_controller(control);
        actor.set_target(Some(b"player"))?;
        actor.observations.target_visible = true;
        let player = s.add_actor(b"player", Arc::new(Model::load(MARKER.as_bytes(), None)?))?;
        player.yaw = std::f32::consts::FRAC_PI_2;
        player.position.x = if reaction == WorldReaction::Signal {
            6.
        } else {
            21.
        };
        let mut contact = 0;
        let mut near_point = false;
        for _ in 0..200 {
            let frame = s.step(Duration::from_millis(50), InputFrame::default())?;
            let actor = s.actor(b"marker").unwrap();
            let vm = actor.behavior().unwrap();
            contact +=
                usize::from(frame.motions[0].1.encounter_sound == Some(EncounterSound::Contact0));
            near_point |= vm.current() == Some(120) && actor.position.x == 20.;
            if vm.status() == Status::Finished {
                break;
            }
        }
        let actor = s.actor(b"marker").unwrap();
        let vm = actor.behavior().unwrap();
        assert_eq!(vm.status(), Status::Finished);
        assert_eq!(actor.position.x, 60.);
        assert_eq!(contact, usize::from(reaction == WorldReaction::Signal));
        assert_eq!(near_point, reaction == WorldReaction::Approach);
        if reaction == WorldReaction::Signal {
            assert_eq!(vm.program().slots(), [131, 132, 133, 134, 136, 137, 138]);
        }
        assert!(!actor.controller().unwrap().planner.locked);
        assert!(actor.controller().unwrap().current().is_none());
    }
    Ok(())
}

#[test]
fn dining_prop_opacity_reaches_shared_renderer_and_persists_after_cleanup() -> Result<()> {
    use crate::ai2::{Program, Status};
    let mut s = dining_stage()?;
    s.clear = [0, 0, 0, 255];
    for name in [b"Dining_rice".as_slice(), b"Dining_Wine", b"player"] {
        s.actor_mut(name).unwrap().position.x = 80.;
    }
    let bowl = s.actor_mut(b"Dining_chawan").unwrap();
    bowl.color = [255, 0, 0];
    bowl.lit = false;
    let step = Duration::from_millis(50);
    let mut hidden = false;
    let mut faded = false;
    let mut shown = false;
    for _ in 0..1200 {
        let frame = s.step(step, InputFrame::default())?;
        let a = s.actor(b"marker").unwrap();
        let alpha = frame.scene.objects[1].opacity;
        if a.position.x > 5. {
            if alpha == 0. && !hidden {
                assert_eq!(pixel(&frame)?, [0, 0, 0, 255]);
                hidden = true;
            }
            if (0.4..0.6).contains(&alpha) && !faded {
                let rgba = pixel(&frame)?;
                assert!((90..=165).contains(&rgba[0]), "{rgba:?}");
                faded = true;
            }
            if alpha == 1. && !shown {
                assert_eq!(pixel(&frame)?, [255, 0, 0, 255]);
                shown = true;
            }
        }
        if a.behavior().unwrap().status() == Status::Finished {
            break;
        }
    }
    assert!(hidden && faded && shown);
    let actor = s.actor_mut(b"marker").unwrap();
    actor.start_behavior(Program::select(11, Default::default())?);
    actor.position.x = 80.;
    assert_eq!(snapshot(&mut s, 50)?, [0, 0, 0, 255]);
    Ok(())
}

#[test]
fn ai2_placement_tracks_target_height_and_releases_on_pose_change() -> Result<()> {
    use crate::ai2::{Program, Status};
    let mut s = scene("")?;
    let actor = s.actor_mut(b"marker").unwrap();
    actor.set_target(Some(b"leader"))?;
    actor.start_behavior(Program::select(94, Default::default())?);
    let target = s.add_actor(b"leader", Arc::new(Model::load(MARKER.as_bytes(), None)?))?;
    target.position = glam::Vec3::new(1., 40., 1.);
    target.external_pose = 7;
    let dt = Duration::from_millis(30);
    let first = s.step(dt, InputFrame::default())?;
    assert_eq!(first.scene.objects[0].chain[0].position, [17., 45.5, 66.94]);
    assert_eq!(first.motions[0].1.pose, 1);
    let target = s.actor_mut(b"leader").unwrap();
    target.position.y = 10.;
    target.external_pose = 1;
    let last = s.step(dt, InputFrame::default())?;
    assert_eq!(last.scene.objects[0].chain[0].position, [40.57, 0., 29.69]);
    assert_eq!(last.motions[0].1.pose, 19);
    assert!(last.motions[0].1.release_scene);
    assert_eq!(
        s.actor(b"marker").unwrap().behavior().unwrap().status(),
        Status::Finished
    );
    Ok(())
}
