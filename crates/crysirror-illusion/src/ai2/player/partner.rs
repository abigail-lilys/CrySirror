// SPDX-License-Identifier: MPL-2.0
//! CrySirror companion controls over the installed waypoint graph and B01 rig.
use super::*;
use crate::ai2::{EncounterSound, Planner, WorldReaction};
use crate::{ai2::opening::Character, objm::wardrobe::Clip};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PartnerState {
    pub node: u8,
    pub yaw: f32,
    pub bond: u8,
    pub escort: bool,
}

pub(super) struct Partner {
    character: Character,
    reaction: Option<Behavior>,
    approaching: bool,
    call_sound: bool,
    clicked: bool,
    state: PartnerState,
    pub position: Vec3,
    route: Option<Walk>,
    pub(super) roaming: Option<Roam>,
    wait: Duration,
    greet: Duration,
    clock: Duration,
    phase: u64,
    clip: Clip,
    next: usize,
    pub tracking: bool,
}

impl Partner {
    fn face(&mut self, a: &Area) {
        let d = a.position - self.position;
        if d.xz().length_squared() > 0.001 {
            self.state.yaw = d.x.atan2(d.z);
        }
    }
    fn focus(&self, a: &mut Area) {
        let d = self.position - a.position;
        if d.xz().length_squared() > 0.001 {
            a.yaw = d.x.atan2(d.z);
        }
    }
    pub fn enter(&mut self, a: &mut Area, save: Option<PartnerState>) -> Result<()> {
        self.route = None;
        self.reaction = None;
        self.approaching = false;
        self.call_sound = false;
        self.clicked = false;
        self.roaming = None;
        self.wait = Duration::from_secs(4);
        self.greet = Duration::ZERO;
        self.clock = Duration::ZERO;
        self.phase = 0;
        self.clip = Clip::Idle;
        self.tracking = false;
        self.next = 0;
        if let Some(state) = save {
            ensure!(
                state.yaw.is_finite() && state.bond <= 100,
                "invalid companion"
            );
            self.position = a
                .map
                .nodes()
                .get(state.node as usize)
                .context("companion waypoint outside map")?
                .position;
            self.state = state;
        } else {
            let mut best = None;
            for (i, n) in a.map.nodes().iter().enumerate() {
                if i == a.node {
                    continue;
                }
                let Some(path) = a.map.route(a.node, i)? else {
                    continue;
                };
                let d = n.position - a.position;
                let score = (d.xz().length() - 39.).abs()
                    + d.y.abs() * 2.
                    + (path.len().saturating_sub(2) as f32) * 20.;
                if best.is_none_or(|(s, _)| score < s) {
                    best = Some((score, i));
                }
            }
            let (_, i) = best.context("no connected partner waypoint")?;
            self.state.node = i.try_into()?;
            self.position = a.map.nodes()[i].position;
            self.face(a);
            self.focus(a);
        }
        a.dirty = true;
        Ok(())
    }
    // Test the projected torso against the last frame's camera. Keep the
    // press captured until release so holding a greeting cannot walk forward.
    pub fn input(&mut self, a: &Area, mut input: InputFrame) -> Result<InputFrame> {
        if input.buttons_pressed & key::MOUSE_LEFT != 0 && a.scene.camera.target.is_some() {
            let vp = a.scene.camera.matrix()?;
            let center = Vec3::new(self.position.x, self.position.y + 11., -self.position.z);
            let clip = vp * center.extend(1.);
            if clip.w > 0. {
                let projected = clip.truncate() / clip.w;
                let half = (vp.project_point3(center + Vec3::Y * 11.).y - projected.y).abs();
                let dx = (input.pointer_x as f32 - (projected.x + 1.) * SIZE[0] as f32 / 2.).abs();
                let dy = (input.pointer_y as f32 - (1. - projected.y) * SIZE[1] as f32 / 2.).abs();
                if dx < half * SIZE[1] as f32 * 0.14 && dy < half * SIZE[1] as f32 * 0.5 {
                    self.clicked = true;
                    input.buttons_pressed |= if self.position.distance(a.position) <= 52. {
                        key::KEY_Z
                    } else {
                        key::KEY_C
                    };
                }
            }
        }
        if self.clicked {
            self.clicked = input.buttons_down & key::MOUSE_LEFT != 0;
            input.buttons_down &= !key::MOUSE_LEFT;
            input.buttons_pressed &= !key::MOUSE_LEFT;
        }
        Ok(input)
    }
    // The player supplies the approach stimulus. The AI2 program selects the
    // turn, wait, response and completion using live distance and heading.
    fn approach(&mut self, a: &Area, called: bool) -> Result<()> {
        let from = a.map.nearest(self.position)?;
        let to = a.map.nearest(a.position)?;
        if from != to && a.map.route(from, to)?.is_none() {
            return Ok(());
        }
        self.roaming = None;
        self.route = Some(Walk::from_position(
            a.map.clone(),
            from,
            to,
            24.,
            self.position,
        )?);
        self.approaching = true;
        if called {
            let mut planner = Planner::new(1);
            planner.stimuli.reaction = Some(WorldReaction::Approach);
            let decision = planner
                .tick(a.id, 0, Default::default(), 0)?
                .context("missing AI2 approach")?;
            self.reaction = Some(Behavior::new(Program::select(
                decision.selector,
                Default::default(),
            )?));
        }
        Ok(())
    }
    fn respond(&mut self, a: &Area, dt: Duration, answered: bool) -> Result<bool> {
        let Some(behavior) = &mut self.reaction else {
            return Ok(false);
        };
        let d = a.position - self.position;
        let error = d.x.atan2(d.z) - self.state.yaw;
        let status = behavior.step(
            dt,
            Observations {
                same_map: true,
                area: Some(a.id),
                walking: Some(self.route.is_some()),
                distance: Some(d.length()),
                facing_error: Some(error.sin().atan2(error.cos())),
                signal_answered: answered,
                ..Default::default()
            },
        )?;
        self.state.yaw += behavior.motion().turn_radians;
        self.call_sound |= behavior.motion().encounter_sound == Some(EncounterSound::Call);
        let gesture = matches!(behavior.motion().pose, 34 | 37);
        if status == Status::Finished {
            self.reaction = None;
            self.wait = Duration::from_secs(2);
        }
        Ok(gesture)
    }
    pub fn advance(
        &mut self,
        a: &mut Area,
        points: Option<&Points>,
        input: InputFrame,
        dt: Duration,
    ) -> Result<()> {
        let before = self.position;
        let tick = self.tick();
        self.clock += dt;
        let press = input.buttons_pressed;
        self.call_sound = press & key::KEY_C != 0;
        self.wait = self.wait.saturating_sub(dt);
        self.greet = self.greet.saturating_sub(dt);
        if press & key::KEY_R != 0 {
            self.tracking = !self.tracking;
        }
        if (press | input.buttons_down) & (key::LEFT | key::RIGHT) != 0 {
            self.tracking = false;
        }
        let distance = self.position.distance(a.position);
        if press & key::KEY_T != 0 {
            self.state.escort = !self.state.escort;
        }
        // CrySirror's bond meter shortens the preferred following distance.
        let spacing = 26. - self.state.bond as f32 * 0.08;
        if self.call_sound
            || self.state.escort
                && distance > spacing + 21.
                && self.route.is_none()
                && self.greet.is_zero()
        {
            self.approach(a, self.call_sound)?;
            self.wait = Duration::from_secs(3);
        }
        if press & key::KEY_Z != 0 && distance <= 52. && self.greet.is_zero() {
            self.state.bond = (self.state.bond + 1).min(100);
            self.greet = Duration::from_millis(1640);
            self.wait = Duration::from_secs(3);
            self.face(a);
        }
        if !self.greet.is_zero() {
            self.face(a);
        } else if let Some(walk) = &mut self.route {
            let (point, done) = walk.advance(dt)?;
            self.position = point;
            let d = point - before;
            if d.xz().length_squared() > 0.0001 {
                self.state.yaw = d.x.atan2(d.z);
            }
            if done || self.approaching && self.position.distance(a.position) <= spacing {
                self.approaching = false;
                self.route = None;
                self.face(a);
                self.wait = Duration::from_secs(3);
            }
        } else if self.state.escort || self.reaction.is_some() {
            self.face(a);
        } else if self.wait.is_zero() {
            let from = self.state.node as usize;
            if a.id == 1
                && let Some(points) = points
            {
                if self.roaming.is_none() {
                    let mut actor = Roam::new(points, a.map.clone(), from, self.state.yaw)?;
                    actor.position = self.position;
                    self.roaming = Some(actor);
                }
                let actor = self.roaming.as_mut().context("missing roam controller")?;
                actor.advance(dt)?;
                self.position = actor.position;
                self.state.yaw = actor.yaw;
            } else {
                let count = a.map.nodes().len();
                for offset in 0..count {
                    let i = (self.next + offset) % count;
                    if i != from
                        && i != a.node
                        && a.map.route(from, i)?.is_some_and(|p| p.len() == 2)
                    {
                        self.route = Some(Walk::from_position(
                            a.map.clone(),
                            from,
                            i,
                            24.,
                            self.position,
                        )?);
                        self.next = (i + 1) % count;
                        break;
                    }
                }
                self.wait = Duration::from_secs(2);
            }
        }
        self.state.node = a.map.nearest(self.position)?.try_into()?;
        let gesture = self.respond(a, dt, press & key::KEY_Z != 0)?;
        let clip = if !self.greet.is_zero() || gesture {
            Clip::Greet
        } else if self.position.distance_squared(before) > 1e-8 {
            Clip::Walk
        } else {
            Clip::Idle
        };
        if self.clip != clip {
            self.clip = clip;
            self.phase = self.tick();
            a.dirty = true;
        }
        if self.tracking || press & key::KEY_C != 0 {
            self.focus(a);
        }
        a.dirty |= tick != self.tick() || press & (key::KEY_C | key::KEY_Z | key::KEY_R) != 0;
        Ok(())
    }
    fn tick(&self) -> u64 {
        (self.clock.as_millis() / 40) as u64
    }
    pub fn draw(&mut self, scene: &mut Scene) -> Result<()> {
        let tick = self.tick();
        scene.objects.extend(self.character.pose(
            self.position,
            self.state.yaw,
            tick,
            self.clip,
            tick - self.phase,
        )?);
        Ok(())
    }
}
impl Player {
    pub fn attach(&mut self, character: Character, save: Option<PartnerState>) -> Result<()> {
        let mut partner = Partner {
            character,
            reaction: None,
            call_sound: false,
            approaching: false,
            clicked: false,
            state: PartnerState {
                node: 0,
                yaw: 0.,
                bond: 0,
                escort: false,
            },
            position: Vec3::ZERO,
            route: None,
            roaming: None,
            wait: Duration::ZERO,
            greet: Duration::ZERO,
            clock: Duration::ZERO,
            phase: 0,
            clip: Clip::Idle,
            next: 0,
            tracking: false,
        };
        partner.enter(&mut self.area, save)?;
        self.partner = Some(partner);
        self.roam = None;
        self.following = false;
        Ok(())
    }
    pub fn call_sound(&self) -> bool {
        self.partner.as_ref().is_some_and(|p| p.call_sound)
    }
    pub fn reaction(&self) -> Option<(u32, u32)> {
        let vm = self.partner.as_ref()?.reaction.as_ref()?;
        Some((vm.program().selector()?, vm.current()?))
    }
    pub fn companion(&self) -> Option<PartnerState> {
        self.partner.as_ref().map(|p| p.state)
    }
    pub fn companion_pose(&self) -> Option<([f32; 3], &'static str)> {
        self.partner.as_ref().map(|p| {
            (
                p.position.to_array(),
                match p.clip {
                    Clip::Idle => "idle",
                    Clip::Walk => "walk",
                    Clip::Greet => "greet",
                },
            )
        })
    }
}
