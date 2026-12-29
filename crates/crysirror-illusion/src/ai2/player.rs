// SPDX-License-Identifier: MPL-2.0
//! Direct scene playback. The observer drives a route actor with the original
//! walk/wait program. This entry does not synthesize a title or character.
use super::{Behavior, Observations, Program, Status, points::Points, roam::Roam};
use crate::{GroundMap, objm::Pack, stage::route::Walk};
use anyhow::{Context, Result, ensure};
use crysirror_core::service::{InputFrame, buttons as key};
use crysirror_image::ImageSurface;
use crysirror_physics::{BodyKey, PhysicsWorld};
use crysirror_scene::primitive_scene::{Camera, Lens, Scene, Transform};
use glam::{Vec3, Vec3Swizzles};
use std::{sync::Arc, time::Duration};

/// Original AI2 design pixels, shared by launch, scene projection and input.
pub const SIZE: [u32; 2] = [1280, 960];
mod partner;
pub use partner::PartnerState;
pub struct Player {
    partner: Option<partner::Partner>,
    pack: Pack,
    area: Area,
    points: Option<Points>,
    roam: Option<Roam>,
    following: bool,
}
struct Area {
    id: u8,
    map: Arc<GroundMap>,
    scene: Scene,
    node: usize,
    position: Vec3,
    yaw: f32,
    travel: Option<(Walk, usize)>,
    action: Option<Behavior>,
    dirty: bool,
    exits: Vec<(u8, usize)>,
    destination: Option<u8>,
    ground: Option<PhysicsWorld>,
    follow_path: bool,
}

impl Area {
    fn open(pack: &Pack, id: u8, map: GroundMap, origin: Option<u8>) -> Result<Self> {
        ensure!(id < 10, "unsupported AI2 area");
        let scenery = pack.scenery(id)?;
        let nodes = map.nodes();
        let center = nodes.iter().map(|n| n.position).sum::<Vec3>() / nodes.len() as f32;
        let connected: Vec<_> = (0..nodes.len())
            .filter(|&i| {
                (0..nodes.len()).any(|j| {
                    i != j
                        && map
                            .route(i, j)
                            .is_ok_and(|p| p.is_some_and(|r| r.len() == 2))
                })
            })
            .collect();
        let &first = connected.first().context("no connected AI2 waypoint")?;
        let mut exits = vec![];
        for (target, point) in scenery.portals {
            let nearest = connected
                .iter()
                .copied()
                .min_by(|&a, &b| {
                    let dist = |i: usize| nodes[i].position.distance_squared(point);
                    dist(a).total_cmp(&dist(b))
                })
                .unwrap_or(first);
            exits.push((target, nearest));
        }
        let node = exits
            .iter()
            .find(|(to, _)| Some(*to) == origin)
            .map_or(first, |&(_, node)| node);
        let position = nodes[node].position;
        let facing = center - position;
        let scene = Scene {
            camera: Camera {
                lens: Lens::Perspective {
                    degrees: 65.,
                    aspect: SIZE[0] as f32 / SIZE[1] as f32,
                },
                transform: Transform {
                    position: [0.; 3],
                    rotation: [0.; 3],
                    scale: [1.; 3],
                },
                target: None,
                near: 0.25,
                far: 6000.,
            },
            clear: [136, 193, 235, 255],
            lights: vec![],
            objects: scenery.objects,
        };
        Ok(Self {
            id,
            map: Arc::new(map),
            scene,
            node,
            position,
            yaw: facing.x.atan2(facing.z),
            travel: None,
            action: None,
            dirty: true,
            exits,
            destination: None,
            ground: None,
            follow_path: false,
        })
    }

    // Pick on the last presented camera. Cast in the original left-handed
    // map, then let the recorded route decide how to reach the ground hit.
    fn pick(&mut self, x: i32, y: i32) -> Result<Option<usize>> {
        let [w, h] = SIZE;
        if !(0..w as i32).contains(&x)
            || !(0..h as i32).contains(&y)
            || self.scene.camera.target.is_none()
        {
            return Ok(None);
        }
        if self.ground.is_none() {
            let mut world = PhysicsWorld::new(1, Default::default())?;
            self.map.attach(
                &mut world,
                BodyKey {
                    id: 1,
                    generation: 1,
                },
            )?;
            self.ground = Some(world);
        }
        let camera = &self.scene.camera;
        let ndc = Vec3::new(
            (x as f32 + 0.5) * 2. / w as f32 - 1.,
            1. - (y as f32 + 0.5) * 2. / h as f32,
            0.,
        );
        let from = Vec3::from(camera.transform.position);
        let direction = camera.matrix()?.inverse().project_point3(ndc) - from;
        let flip = Vec3::new(1., 1., -1.);
        let Some(hit) = self
            .ground
            .as_mut()
            .context("missing AI2 collision world")?
            .raycast(
                from * flip,
                direction * flip,
                camera.far,
                Default::default(),
            )?
        else {
            return Ok(None);
        };
        if hit.normal.y.abs() < 0.4 {
            return Ok(None);
        }
        let node = self.map.nearest(hit.point)?;
        if node == self.node || self.map.route(self.node, node)?.is_none() {
            return Ok(None);
        }
        Ok(Some(node))
    }
    fn head_to_exit(&mut self) -> Result<()> {
        let mut best = None;
        for &(target, node) in &self.exits {
            let distance = if node == self.node {
                0.
            } else {
                let Some(distance) = self.map.route_distance(self.node, node)? else {
                    continue;
                };
                distance
            };
            if best.is_none_or(|(d, _, _)| distance < d) {
                best = Some((distance, target, node));
            }
        }
        if let Some((_, target, node)) = best {
            if node != self.node {
                self.walk_to(node)?;
            }
            self.follow_path = true;
            self.destination = Some(target);
        }
        Ok(())
    }

    fn walk_to(&mut self, node: usize) -> Result<()> {
        let walk = Walk::new(self.map.clone(), self.node, node, 24.)?;
        self.action = Some(Behavior::new(Program::select(52, Default::default())?));
        self.travel = Some((walk, node));
        Ok(())
    }

    fn start(&mut self, dir: f32) -> Result<()> {
        let forward = Vec3::new(self.yaw.sin(), 0., self.yaw.cos()) * dir;
        let mut best = None;
        for (id, node) in self.map.nodes().iter().enumerate() {
            let Some(path) = self.map.route(self.node, id)? else {
                continue;
            };
            if path.len() != 2 {
                continue;
            }
            let delta = (node.position - self.position).xz();
            let distance = delta.length();
            if distance < 0.01 {
                continue;
            }
            let score = delta.dot(forward.xz()) / distance;
            if best.is_none_or(|(s, _, _)| score > s) {
                best = Some((score, id, delta));
            }
        }
        if let Some((score, id, delta)) = best {
            if score <= 0. {
                self.yaw = (delta.x * dir).atan2(delta.y * dir);
            }
            self.walk_to(id)?;
        }
        Ok(())
    }

    fn step(&mut self, input: InputFrame, dt: Duration) -> Result<()> {
        let active = input.buttons_down | input.buttons_pressed;
        let pressed = |mask| i32::from(active & mask != 0) as f32;
        let turn = pressed(key::RIGHT) - pressed(key::LEFT);
        if turn != 0. {
            self.yaw = (self.yaw + turn * dt.as_secs_f32() * 2.).rem_euclid(std::f32::consts::TAU);
            self.dirty = true;
        }
        let dir = pressed(key::UP | key::ENTER | key::MOUSE_LEFT) - pressed(key::DOWN);
        if input.buttons_pressed & key::SPACE != 0 && self.travel.is_none() {
            self.head_to_exit()?;
        } else if self.travel.is_none() && input.buttons_pressed & key::MOUSE_RIGHT != 0 {
            if let Some(node) = self.pick(input.pointer_x, input.pointer_y)? {
                self.walk_to(node)?;
                self.follow_path = true;
            }
        } else if dir != 0. && self.travel.is_none() {
            self.start(dir)?;
        }
        if let Some((walk, dest)) = &mut self.travel {
            let (point, done) = walk.advance(dt)?;
            if self.follow_path && turn == 0. {
                let movement = point - self.position;
                if movement.xz().length_squared() > 0.0001 {
                    self.yaw = movement.x.atan2(movement.z);
                }
            }
            self.position = point;
            if done {
                self.follow_path = false;
                self.node = *dest;
                self.travel = None;
            }
            self.dirty = true;
        }
        if let Some(action) = &mut self.action {
            let obs = Observations {
                walking: Some(self.travel.is_some()),
                ..Default::default()
            };
            if action.step(dt, obs)? == Status::Finished {
                self.action = None;
            }
        }
        Ok(())
    }
}
impl Player {
    pub fn open(data: Vec<u8>, id: u8, map: GroundMap) -> Result<Self> {
        let pack = Pack::parse(data)?;
        let area = Area::open(&pack, id, map, None)?;
        Ok(Self {
            partner: None,
            pack,
            area,
            points: None,
            roam: None,
            following: false,
        })
    }
    #[cfg(test)]
    pub(super) fn background(&self) -> Result<ImageSurface> {
        self.area.scene.render_repeating(SIZE, &|| Ok(()))
    }
    pub fn set_points(&mut self, points: Points) {
        self.points = Some(points);
        self.roam = None;
        self.following = false;
        self.area.dirty = true;
    }
    pub fn roam(&self) -> Option<([f32; 3], Option<u32>, Option<u32>, bool)> {
        let (actor, tracking) = if let Some(partner) = &self.partner {
            (partner.roaming.as_ref()?, partner.tracking)
        } else {
            (self.roam.as_ref()?, self.following)
        };
        let behavior = actor.behavior();
        Some((
            actor.position.to_array(),
            behavior.and_then(|b| b.program().selector()),
            behavior.and_then(Behavior::current),
            tracking,
        ))
    }
    pub fn switch(&mut self, id: u8, map: GroundMap) -> Result<()> {
        let mut area = Area::open(&self.pack, id, map, Some(self.area.id))?;
        if let Some(partner) = &mut self.partner {
            partner.enter(&mut area, None)?;
        }
        self.area = area;
        self.following = false;
        Ok(())
    }
    pub fn reached_exit(&self) -> Option<u8> {
        if self.area.travel.is_none() {
            self.area.destination
        } else {
            None
        }
    }
    pub fn area(&self) -> u8 {
        self.area.id
    }
    pub fn position(&self) -> [f32; 3] {
        self.area.position.to_array()
    }
    pub fn node(&self) -> usize {
        self.area.node
    }
    pub fn yaw(&self) -> f32 {
        self.area.yaw
    }
    pub fn restore_waypoint(&mut self, node: usize, yaw: f32) -> Result<()> {
        let a = &mut self.area;
        ensure!(yaw.is_finite(), "invalid AI2 checkpoint orientation");
        let pose = a
            .map
            .nodes()
            .get(node)
            .context("AI2 checkpoint node outside map")?;
        a.node = node;
        a.position = pose.position;
        a.yaw = yaw;
        a.travel = None;
        a.action = None;
        a.destination = None;
        a.follow_path = false;
        a.dirty = true;
        Ok(())
    }
    pub fn action(&self) -> Option<u32> {
        self.area.action.as_ref().and_then(Behavior::current)
    }
    pub fn step(&mut self, input: InputFrame, dt: Duration) -> Result<Option<ImageSurface>> {
        let dt = dt.min(Duration::from_millis(99));
        let a = &mut self.area;
        let input = if let Some(actor) = &mut self.partner {
            actor.input(a, input)?
        } else {
            input
        };
        if self.partner.is_none()
            && a.id == 1
            && input.buttons_pressed & key::KEY_R != 0
            && let Some(points) = &self.points
        {
            if self.roam.is_none() {
                self.roam = Some(Roam::new(points, a.map.clone(), a.node, a.yaw)?);
            }
            self.following = !self.following;
            a.dirty = true;
        }
        if self.following
            && (input.buttons_pressed | input.buttons_down)
                & (key::LEFT
                    | key::RIGHT
                    | key::UP
                    | key::DOWN
                    | key::SPACE
                    | key::MOUSE_LEFT
                    | key::ENTER)
                != 0
        {
            self.following = false;
            a.dirty = true;
        }
        if let Some(actor) = &mut self.roam {
            let moved = actor.advance(dt)?;
            a.dirty |= self.following && moved;
        }
        if !self.following {
            a.step(input, dt)?;
        }
        if let Some(partner) = &mut self.partner {
            partner.advance(a, self.points.as_ref(), input, dt)?;
        }
        if !a.dirty {
            return Ok(None);
        }
        let (position, yaw) = self
            .roam
            .as_ref()
            .filter(|_| self.following)
            .map_or((a.position, a.yaw), |actor| (actor.position, actor.yaw));
        let eye = Vec3::new(position.x, position.y + 14., -position.z);
        a.scene.camera.transform.position = eye.to_array();
        a.scene.camera.target = Some((eye + Vec3::new(yaw.sin(), -0.12, -yaw.cos())).to_array());
        let static_count = a.scene.objects.len();
        if let Some(partner) = &mut self.partner {
            partner.draw(&mut a.scene)?;
        }
        let result = a.scene.render_repeating(SIZE, &|| Ok(()));
        a.scene.objects.truncate(static_count);
        let image = result?;
        a.dirty = false;
        Ok(Some(image))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    #[ignore = "requires installed AI2 navigation, point pack and scenery"]
    fn installed_roam() -> Result<()> {
        use std::{collections::BTreeSet, fs::read};
        let dir = std::path::PathBuf::from(std::env::var_os("ILLUSION_GMAP_DIR").unwrap());
        let map = GroundMap::parse(&read(dir.join("gmap01.dat"))?)?;
        let mut player = Player::open(read(dir.join("AI2_01.pp"))?, 1, map)?;
        player.set_points(Points::parse(&read(dir.join("AI2_08_02.pp"))?)?);
        let dt = Duration::from_millis(90);
        let first = player.step(InputFrame::default(), dt)?.unwrap();
        let toggle = InputFrame {
            buttons_pressed: key::KEY_R,
            ..Default::default()
        };
        player.step(toggle, dt)?;
        let actor = player.roam.as_mut().unwrap();
        let mut completed = BTreeSet::new();
        let mut visited = BTreeSet::new();
        for _ in 0..12000 {
            let selector = actor.behavior().and_then(|b| b.program().selector());
            actor.advance(dt)?;
            if actor.behavior().is_none() {
                completed.insert(selector.unwrap());
                if completed.len() == 3 {
                    break;
                }
            } else if let Some(action) = actor.behavior().and_then(Behavior::current) {
                visited.insert(action);
            }
        }
        assert_eq!(completed, BTreeSet::from([55, 56, 57]));
        assert_eq!(visited, BTreeSet::from([35, 94, 97, 114]));
        assert!(player.roam().unwrap().3);
        assert_eq!(player.step(toggle, dt)?.unwrap().rgba, first.rgba);
        assert!(!player.roam().unwrap().3);
        Ok(())
    }
    #[test]
    #[ignore = "requires local AI2 scenes and navigation maps"]
    fn installed_walk() -> Result<()> {
        let dir = std::path::PathBuf::from(std::env::var_os("ILLUSION_GMAP_DIR").unwrap());
        let map = |id| GroundMap::parse(&std::fs::read(dir.join(format!("gmap{id:02}.dat")))?);
        let mut player = Player::open(std::fs::read(dir.join("AI2_01.pp"))?, 0, map(0)?)?;
        let dt = Duration::from_millis(50);
        let mut selected = 0;
        for id in 0..10 {
            if id != 0 {
                player.switch(id, map(id)?)?;
            }
            if id == 1 {
                assert!(
                    player.position()[1] < 5.,
                    "house entry must be on ground floor"
                );
            }
            let p = player.position();
            let start = player.node();
            let frame = player.step(InputFrame::default(), dt)?.unwrap();
            let coverage = frame
                .rgba
                .chunks_exact(4)
                .filter(|c| *c != player.area.scene.clear)
                .count();
            eprintln!("area {id}: {coverage} shaded pixels");
            assert_eq!([frame.width, frame.height], SIZE);
            assert!(coverage > (SIZE[0] * SIZE[1] / 10) as usize);
            assert!(player.step(InputFrame::default(), dt)?.is_none());
            assert_eq!(player.area.pick(-1, 200)?, None);
            let mut choice = None;
            'pick: for y in (500..SIZE[1] as i32).step_by(80) {
                for x in (60..SIZE[0] as i32).step_by(120) {
                    if let Some(node) = player.area.pick(x, y)? {
                        choice = Some((x, y, node));
                        break 'pick;
                    }
                }
            }
            if let Some((x, y, node)) = choice {
                selected += 1;
                eprintln!("area {id}: pick {x} {y} -> {node}");
                let yaw = player.yaw();
                player.area.step(
                    InputFrame {
                        pointer_x: x,
                        pointer_y: y,
                        buttons_pressed: key::MOUSE_RIGHT,
                        ..Default::default()
                    },
                    dt,
                )?;
                for _ in 0..1200 {
                    if player.area.travel.is_none() {
                        break;
                    }
                    player.area.step(InputFrame::default(), dt)?;
                }
                assert_eq!(player.node(), node);
                player.restore_waypoint(start, yaw)?;
            }
            let turn = player
                .step(
                    InputFrame {
                        buttons_pressed: key::RIGHT,
                        ..Default::default()
                    },
                    dt,
                )?
                .unwrap();
            assert!(frame.rgba != turn.rgba);
            let moved = player.step(
                InputFrame {
                    buttons_pressed: key::UP,
                    ..Default::default()
                },
                dt,
            )?;
            assert!(moved.is_some() && p != player.position(), "area {id}");
            for _ in 0..500 {
                if player.area.travel.is_none() {
                    break;
                }
                player.area.step(InputFrame::default(), dt)?;
            }
            assert!(player.area.travel.is_none() && player.node() != start);
            player.area.head_to_exit()?;
            for _ in 0..1200 {
                if player.reached_exit().is_some() {
                    break;
                }
                player.area.step(InputFrame::default(), dt)?;
            }
            assert!(player.reached_exit().is_some(), "no exit on map {id}");
        }
        assert!(selected > 0);
        Ok(())
    }
}
