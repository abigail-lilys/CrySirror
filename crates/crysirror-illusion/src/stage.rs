// SPDX-License-Identifier: MPL-2.0
//! Worker-owned playback of caller-supplied scene resources. This is a scene
//! component. No title script, camera input context or model is fabricated.
//! The caller supplies the clock rate, selected tracks, bindings and input.
mod animation;
mod control;
pub(crate) mod route;
use crate::ai2::{TimeChange, walking_action};
use control::Target;
pub use control::{Controller, DayClock, Place};

use crate::ai2::{Behavior, Observations, Program, Status};
use crate::{CameraBank, CameraRecord, GroundMap, Model, ModelInstance, tracks::Tracks};
use anyhow::{Context, Result, ensure};
use crysirror_core::service::InputFrame;
use crysirror_image::ImageSurface;
use crysirror_puppet::cpu_snapshot::SnapshotTexture;
use crysirror_scene::primitive_scene::{Lens, Light, Material, Primitive, Scene, Transform};
use glam::Vec3;
use route::Walk;
use std::{sync::Arc, time::Duration};

#[derive(Clone)]
pub struct Actor {
    name: Arc<[u8]>,
    pub animation: ModelInstance,
    pub position: Vec3,
    /// Native +Z forward. Reflected at the same boundary as position.
    pub yaw: f32,
    /// Current pose for externally driven actors without a behavior.
    pub external_pose: u32,
    target: Option<Arc<[u8]>>,
    controller: Option<Controller>,
    pub texture: Option<SnapshotTexture>,
    pub manual_pattern: Option<u32>,
    pub color: [u8; 3],
    pub lit: bool,
    walk: Option<Walk>,
    behavior: Option<Behavior>,
    pub observations: Observations,
    pose_bindings: std::collections::BTreeMap<u32, (usize, bool, Option<u32>)>,
    applied_pose: Option<u32>,
    material: Option<usize>,
    atlas: Option<usize>,
}
impl Actor {
    /// Decode a caller-resolved loose image via the shared bounded decoder.
    pub fn load_texture(&mut self, bytes: &[u8]) -> Result<()> {
        let image = crysirror_image::decode_standard(bytes)?;
        self.texture = Some(SnapshotTexture {
            size: [image.width, image.height],
            rgba: image.rgba.into(),
        });
        Ok(())
    }
    pub fn walk(&mut self, map: Arc<GroundMap>, from: usize, to: usize, speed: f64) -> Result<()> {
        let walk = Walk::new(map.clone(), from, to, speed)?;
        if self.controller.take().is_some() {
            self.behavior = None;
            self.applied_pose = None;
        }
        self.position = map.nodes()[from].position;
        self.walk = Some(walk);
        Ok(())
    }
    pub fn start_behavior(&mut self, program: Program) {
        if self.controller.take().is_some() {
            self.walk = None;
        }
        self.behavior = Some(Behavior::new(program));
        self.applied_pose = None;
    }
    pub fn behavior(&self) -> Option<&Behavior> {
        self.behavior.as_ref()
    }

    /// Native pose IDs are not clip indices. Bind only resolved model clips.
    pub fn bind_pose(
        &mut self,
        pose: u32,
        clip: usize,
        looping: bool,
        rate: Option<u32>,
    ) -> Result<()> {
        self.animation.clone().select(clip, looping, rate)?;
        self.pose_bindings.insert(pose, (clip, looping, rate));
        if self.applied_pose == Some(pose) {
            self.applied_pose = None;
        }
        Ok(())
    }
    fn advance_behavior(
        &mut self,
        delta: Duration,
        had_walk: bool,
        time: TimeChange,
        target: Option<Target>,
        average: Duration,
    ) -> Result<()> {
        let mut observations = self.observe(time, target);
        observations.frame_average = Some(average);
        let Some(vm) = self.behavior.as_mut() else {
            return Ok(());
        };
        if vm.status() == Status::Finished {
            return Ok(());
        }

        if had_walk {
            observations.walking = Some(self.walk.is_some());
        }
        vm.step(delta, observations)?;
        let output = vm.motion();
        self.observations.release_approach = false;
        self.observations.transition_done = None;
        if let Some(c) = &mut self.controller {
            for _ in 0..output.samples_used {
                c.planner.sample(32768);
            }
            if let Some(mood) = output.mood {
                c.planner.mood = mood;
            }
            if output.reaction == Some(crate::ai2::Reaction::Interrupted) {
                c.planner.mood = if c.planner.mood < 2 { 2 } else { 4 };
            }
            if output.dining.reset_counter {
                c.planner.counters[2] = 0;
            }
            if vm.status() == Status::Finished
                && matches!(vm.program().selector(), Some(89 | 91))
                && output.location_event.is_none()
            {
                c.handle(crate::ai2::LocationEvent::EncounterFinished);
            }
            if let Some(event) = output.location_event {
                c.handle(event);
            }
        }
        if let Some(variant) = output.route_variant {
            self.observations.route_variants = Some((variant, variant));
        }
        if let Some(point) = output.placement {
            self.position = point.into();
            self.yaw = control::angle_delta(self.yaw + output.turn_radians, 0.);
        } else if self.controller.is_some() || target.is_some() {
            let turn = output.turn_radians * (average.as_secs_f32() * 3.).min(1.);
            self.yaw = control::angle_delta(self.yaw + turn, 0.);
        }
        if output.dining.move_to_table {
            self.place_at_table()?;
        }
        let pose = output.pose;
        if !self.pose_bindings.is_empty() && self.applied_pose != Some(pose) {
            let &(index, looping, rate) = self
                .pose_bindings
                .get(&pose)
                .context("unbound AI2 motion")?;
            self.animation.select(index, looping, rate)?;
            self.applied_pose = Some(pose);
        }
        Ok(())
    }
    pub fn walking(&self) -> bool {
        self.walk.is_some()
    }
}

#[derive(Clone)]
struct Lamp {
    name: Arc<[u8]>,
    base: Light,
    track: Option<usize>,
}

#[derive(Clone)]
pub struct Stage {
    actors: Vec<Actor>,
    lights: Vec<Lamp>,
    tracks: Arc<Tracks>,
    rate: u32,
    elapsed: Duration,
    pub lens: Lens,
    pub depth: [f32; 2],
    pub camera: CameraRecord,
    pub presets: CameraBank,
    pub editing_camera: bool,
    pub clear: [u8; 4],
    pub paused: bool,
    pub day_clock: Option<DayClock>,
    pub visible_area: Option<u8>,
    table: Option<crate::ai2::Table>,
    recent_ms: [u32; 6],
    sample_count: usize,
}

pub struct Frame {
    /// Motion and effect requests produced on this tick only, available
    /// before publication so the host can reject the entire transaction.
    pub motions: Vec<(Arc<[u8]>, crate::ai2::Motion)>,
    pub scene: Scene,
    pub materials: Vec<Material>,
    pub elapsed: Duration,
}
impl Frame {
    pub fn render(&self, size: [u32; 2], check: &dyn Fn() -> Result<()>) -> Result<ImageSurface> {
        self.scene
            .render_with_materials(size, &self.materials, check)
    }
}

impl Stage {
    /// Start from an explicitly selected preset in a native camera file.
    pub fn from_camera_bank(
        bytes: &[u8],
        index: usize,
        lens: Lens,
        depth: [f32; 2],
        rate: u32,
    ) -> Result<Self> {
        let mut bank = CameraBank::load(bytes)?;
        let camera = bank
            .select(index)
            .context("ILLUSION camera preset out of range")?;
        let mut stage = Self::new(camera, lens, depth, rate)?;
        stage.presets = bank;
        Ok(stage)
    }
    pub fn new(camera: CameraRecord, lens: Lens, depth: [f32; 2], rate: u32) -> Result<Self> {
        ensure!(rate > 0, "missing ILLUSION scene tick rate");
        camera.view(lens, depth[0], depth[1])?;
        Ok(Self {
            actors: vec![],
            lights: vec![],
            tracks: Arc::default(),
            rate,
            elapsed: Duration::ZERO,
            lens,
            depth,
            camera,
            presets: CameraBank::default(),
            editing_camera: false,
            clear: [0; 4],
            paused: false,
            day_clock: None,
            visible_area: None,
            table: None,
            recent_ms: [0; 6],
            sample_count: 0,
        })
    }
    pub fn add_actor(&mut self, name: &[u8], model: Arc<Model>) -> Result<&mut Actor> {
        ensure!(
            !name.is_empty() && name.len() <= 1024 && self.actors.len() < 512,
            "invalid ILLUSION actor"
        );
        ensure!(
            !self.actors.iter().any(|a| a.name.as_ref() == name),
            "duplicate ILLUSION actor"
        );
        self.actors.push(Actor {
            name: name.into(),
            animation: ModelInstance::new(model),
            position: Vec3::ZERO,
            yaw: 0.,
            external_pose: 1,
            target: None,
            controller: None,
            texture: None,
            manual_pattern: None,
            color: [255; 3],
            lit: false,
            walk: None,
            behavior: None,
            observations: Observations::default(),
            pose_bindings: Default::default(),
            applied_pose: None,
            material: None,
            atlas: None,
        });
        Ok(self.actors.last_mut().unwrap())
    }
    pub fn actor(&self, name: &[u8]) -> Option<&Actor> {
        self.actors.iter().find(|a| a.name.as_ref() == name)
    }
    pub fn actor_mut(&mut self, name: &[u8]) -> Option<&mut Actor> {
        self.actors.iter_mut().find(|a| a.name.as_ref() == name)
    }
    pub fn add_light(&mut self, name: &[u8], base: Light) -> Result<()> {
        ensure!(
            !name.is_empty() && name.len() <= 1024 && self.lights.len() < 32,
            "invalid ILLUSION light"
        );
        ensure!(
            base.intensity.is_finite() && base.direction.is_none_or(|d| Vec3::from(d).is_finite()),
            "invalid light properties"
        );
        ensure!(
            !self.lights.iter().any(|a| a.name.as_ref() == name),
            "duplicate ILLUSION light"
        );
        self.lights.push(Lamp {
            name: name.into(),
            base,
            track: None,
        });
        Ok(())
    }

    /// The caller chooses which sets are active. Reject ambiguous names and
    /// missing targets before replacing any live binding or resetting time.
    pub fn bind(&mut self, selected: Tracks) -> Result<()> {
        let mut staged = self.clone();
        for actor in &mut staged.actors {
            actor.material = None;
            actor.atlas = None;
        }
        for lamp in &mut staged.lights {
            lamp.track = None;
        }
        for (i, t) in selected.materials.iter().enumerate() {
            animation::ordered(&t.data, |k| k.time)?;
            let actor = staged
                .actor_mut(&t.target)
                .context("unknown material target")?;
            ensure!(
                actor.material.replace(i).is_none(),
                "multiple active material tracks"
            );
        }
        for (i, t) in selected.textures.iter().enumerate() {
            let actor = staged
                .actor_mut(&t.target)
                .context("unknown texture target")?;
            let texture = actor.texture.as_ref().context("missing texture atlas")?;
            texture.validate()?;
            t.data.pattern(0, actor.manual_pattern)?;
            ensure!(
                actor.atlas.replace(i).is_none(),
                "multiple active texture tracks"
            );
        }
        for (i, t) in selected.lights.iter().enumerate() {
            animation::ordered(&t.data, |k| k.time)?;
            let lamp = staged
                .lights
                .iter_mut()
                .find(|a| a.name.as_ref() == t.target.as_slice())
                .context("unknown light target")?;
            ensure!(
                lamp.track.replace(i).is_none(),
                "multiple active light tracks"
            );
        }
        staged.tracks = Arc::new(selected);
        staged.elapsed = Duration::ZERO;
        *self = staged;
        Ok(())
    }

    /// Advance atomically. The returned scene is independent of subsequent
    /// playback. A failure never consumes time, camera input or a waypoint.
    pub fn step(&mut self, delta: Duration, input: InputFrame) -> Result<Frame> {
        self.step_with(delta, input, Ok)
    }

    /// Commit only after the host accepts the frame. A cancelled render or
    /// a full output queue can retry the same input and elapsed time.
    pub fn step_with<T>(
        &mut self,
        delta: Duration,
        input: InputFrame,
        accept: impl FnOnce(Frame) -> Result<T>,
    ) -> Result<T> {
        let mut pending = self.clone();
        let result = accept(pending.advance(delta, input)?)?;
        *self = pending;
        Ok(result)
    }

    fn advance(&mut self, delta: Duration, input: InputFrame) -> Result<Frame> {
        let delta = if self.paused { Duration::ZERO } else { delta };
        self.elapsed = self
            .elapsed
            .checked_add(delta)
            .context("ILLUSION scene time overflow")?;
        let nanos = self.elapsed.as_nanos() * u128::from(self.rate);
        let tick = u64::try_from(nanos / 1_000_000_000)?;
        let at = nanos as f64 / 1_000_000_000.;
        if self.editing_camera
            && !self.paused
            && let Some(cam) = self.presets.handle_input(input, self.camera)?
        {
            self.camera = cam;
        }
        let camera = self.camera.view(self.lens, self.depth[0], self.depth[1])?;
        let lights = self
            .lights
            .iter()
            .map(|lamp| {
                lamp.track.map_or(lamp.base, |i| {
                    animation::light(&self.tracks.lights[i].data, at, lamp.base)
                })
            })
            .collect();
        let mut motions = Vec::new();
        let mut objects = Vec::with_capacity(self.actors.len());
        let mut materials = Vec::with_capacity(self.actors.len());
        let time = if !self.paused
            && let Some(clock) = self.day_clock.as_mut()
        {
            Some(clock.advance(delta)?)
        } else {
            None
        };
        // 0x43cf30 shares one smoothed step across all actors.
        let average = if self.paused {
            Duration::ZERO
        } else {
            self.recent_ms.rotate_right(1);
            self.recent_ms[0] = delta.as_millis().min(99) as u32;
            self.sample_count = (self.sample_count + 1).min(6);
            Duration::from_nanos(
                self.recent_ms.iter().sum::<u32>() as u64 * 1_000_000 / self.sample_count as u64,
            )
        };
        // Snapshot all targets before advancing any actor. Actor order cannot
        // affect pursuit, height tests or simultaneous turns.
        let targets: Vec<_> = self
            .actors
            .iter()
            .map(|actor| {
                actor
                    .target
                    .as_ref()
                    .map(|name| {
                        let other = self.actor(name).context("missing AI2 scene target")?;
                        Ok::<_, anyhow::Error>(Target {
                            position: other.position,
                            yaw: other.yaw,
                            area: other.area(),
                            pose: other
                                .behavior()
                                .map_or(other.external_pose, |vm| vm.motion().pose),
                        })
                    })
                    .transpose()
            })
            .collect::<Result<_>>()?;
        for (actor, target) in self.actors.iter_mut().zip(targets) {
            let change = time.unwrap_or(actor.observations.time);
            if !self.paused {
                actor.plan(delta, change, target)?;
                actor.observations.time = TimeChange::default();
            }
            let had_walk = actor.walk.is_some();
            let active = actor.behavior().and_then(Behavior::current);
            let actor_delta = if active.is_some() {
                delta.min(Duration::from_millis(99))
            } else {
                delta
            };
            if !self.paused
                && (active.is_none_or(walking_action) || matches!(active, Some(35 | 118)))
                && !(active == Some(7)
                    && (!actor.observations.use_selected_timeout
                        || actor
                            .observations
                            .target_displacement
                            .is_some_and(|d| d >= 20.)))
                && !(active == Some(137) && target.is_none() && !actor.observations.same_map)
                && !(active == Some(106) && actor.observations.dining.engaged)
                && !(active == Some(108) && !actor.observations.dining.engaged)
                && let Some(walk) = actor.walk.as_mut()
            {
                let (pos, done) = walk.advance(actor_delta)?;
                if actor.controller.is_some() {
                    let d = pos - actor.position;
                    if d.x != 0. || d.z != 0. {
                        actor.yaw = d.x.atan2(d.z);
                    }
                }
                actor.position = pos;
                if done {
                    actor.walk = None;
                    actor.arrived();
                }
            }
            if !self.paused {
                actor.advance_behavior(actor_delta, had_walk, change, target, average)?;
                if active.is_some()
                    && let Some(vm) = actor.behavior()
                {
                    motions.push((actor.name.clone(), vm.motion()));
                }
            }
            ensure!(
                actor.position.is_finite() && actor.yaw.is_finite(),
                "invalid ILLUSION position"
            );
            let pos = actor.position;
            let mut object = Primitive {
                shape: actor.animation.step(actor_delta)?,
                chain: vec![Transform {
                    position: [pos.x, pos.y, -pos.z],
                    rotation: [0., -actor.yaw, 0.],
                    scale: [1.; 3],
                }],
                texture: actor.texture.clone(),
                color: actor.color,
                opacity: 1.,
                lit: actor.lit,
            };
            let material = actor.material.map_or_else(Material::default, |i| {
                animation::material(&self.tracks.materials[i].data, at, &mut object)
            });
            if let Some(i) = actor.atlas {
                self.tracks.textures[i]
                    .data
                    .apply(&mut object, tick, actor.manual_pattern)?;
            }
            if let (Some(visible), Some(area)) = (self.visible_area, actor.area())
                && visible != area
            {
                object.opacity = 0.;
            }
            objects.push(object);
            materials.push(material);
        }
        // Apply table state after all actors have advanced, independent of
        // whether a prop occurs before or after its owner in the actor list.
        let mut tables = self
            .actors
            .iter()
            .filter_map(|a| a.behavior().and_then(Behavior::table));
        if let Some(table) = tables.next() {
            ensure!(tables.next().is_none(), "multiple AI2 table owners");
            self.table = Some(table);
        }
        if let Some(table) = self.table {
            for (actor, object) in self.actors.iter().zip(&mut objects) {
                if let Some(alpha) = table.opacity(&actor.name) {
                    object.opacity *= alpha;
                }
            }
        }
        Ok(Frame {
            motions,
            scene: Scene {
                camera,
                objects,
                lights,
                clear: self.clear,
            },
            materials,
            elapsed: self.elapsed,
        })
    }
}
