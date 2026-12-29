//! One scene of the 3D engine: its actors, camera and settings.
use super::super::{
    Canvas, Desk, Outcome,
    aar::Aar,
    solid::{Matrix, Texture, add, dot, sub, unit},
};
use super::{
    Kind,
    actor::{self, Actor, Cache, Content, Load, MOVING, PICTURE, unit_place},
    burst, effect,
    format::{self, Lights, Motion},
    ground::Ground,
    view::{Behind, Dress, Haze, Lamp, Scene, Setting, Thing, What},
};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, HashMap},
    sync::Arc,
};

/// Where the picture goes to.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub(super) enum Surface {
    #[default]
    None,
    Sprite(i32),
    /// A part of the interface shows it.
    Layer,
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub(super) struct Camera {
    pub(super) at: [f32; 3],
    /// Up, to the side and round, in degrees.
    pub(super) turn: [f32; 3],
    pub(super) shaken: [f32; 2],
    /// An effect that has taken the camera over.
    #[serde(skip)]
    pub(super) flight: Option<burst::Flight>,
}
impl Camera {
    pub(super) fn eye(&self) -> [f32; 3] {
        self.flight.map_or(self.at, |f| f.at)
    }
    fn turned(&self) -> Matrix {
        let [up, side] = self.shaken;
        let shaken = [self.turn[0] + up, self.turn[1] + side, self.turn[2]];
        let [x, y, z] = self.flight.map_or(shaken, |f| f.turn).map(f32::to_radians);
        Matrix::turned_y(y)
            .times(&Matrix::turned_x(x))
            .times(&Matrix::turned_z(z))
    }
    pub(super) fn front(&self) -> [f32; 3] {
        self.turned().way([0., 0., -1.])
    }
    fn view_with(&self, up: [f32; 3]) -> Matrix {
        Matrix::look(self.eye(), add(self.eye(), self.front()), up)
    }
    pub(super) fn view(&self) -> Matrix {
        self.view_with(self.turned().way([0., 1., 0.]))
    }
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub(super) struct Back {
    pub(super) name: Vec<u8>,
    pub(super) number: i32,
    pub(super) at: [f32; 2],
    pub(super) size: f32,
    pub(super) rate: f32,
    pub(super) shown: bool,
    #[serde(skip)]
    pub(super) picture: Option<Arc<Canvas>>,
}
impl Default for Back {
    fn default() -> Self {
        Self {
            name: Vec::new(),
            number: 0,
            at: [0.; 2],
            size: 1.,
            rate: 1.,
            shown: false,
            picture: None,
        }
    }
}
#[derive(Serialize, Deserialize)]
pub(crate) struct Engine {
    pub(super) kind: Kind,
    pub(super) surface: Surface,
    pub(super) size: [u32; 2],
    pub(super) actors: Vec<Option<Actor>>,
    pub(super) camera: Camera,
    /// Width, height, near, far, and the angle of the view in degrees.
    pub(super) lens: [f32; 5],
    pub(super) backs: BTreeMap<i32, Back>,
    /// Settings that are one whole number, by the name of their function.
    pub(super) modes: BTreeMap<String, i32>,
    /// Those that are numbers or colours.
    pub(super) levels: BTreeMap<String, [f32; 3]>,
    /// Whether models have lines round them, and whether there is light.
    pub(super) options: [i32; 2],
    pub(super) lights: Vec<f32>,
    pub(super) suspended: bool,
    pub(super) speed: i32,
    #[serde(skip)]
    pub(super) archive: Option<Arc<Option<Aar>>>,
    #[serde(skip)]
    pub(super) cache: Cache,
    /// Numbered pictures for actors that are pictures.
    #[serde(skip)]
    pub(super) numbered: HashMap<i32, Option<Arc<Texture>>>,
    #[serde(skip)]
    pub(super) way: Option<Vec<[f32; 3]>>,
    /// The ways that single actors know, by their number.
    #[serde(skip)]
    pub(super) ways: HashMap<usize, Vec<[f32; 3]>>,
    #[serde(skip)]
    pub(super) stale: bool,
    /// Something was set since the scene last went on.
    #[serde(skip)]
    pub(super) touched: bool,
    #[serde(skip)]
    pub(super) drawing: Option<Arc<Scene>>,
    #[serde(skip)]
    pub(super) picture: Option<Arc<Canvas>>,
    #[serde(skip)]
    pub(super) updated: Option<u64>,
    #[serde(skip)]
    seeds: u32,
    /// Actors and backgrounds of a save that are not all loaded yet, and how many are.
    #[serde(skip)]
    pub(super) wanted: Option<Arc<(Vec<Option<Actor>>, BTreeMap<i32, Back>)>>,
    #[serde(skip)]
    restored: usize,
}
impl Engine {
    pub(super) fn new(kind: Kind, archive: Arc<Option<Aar>>) -> Self {
        let level = |name: &str, value| (name.to_owned(), value);
        Self {
            kind,
            surface: Surface::None,
            size: [0; 2],
            actors: Vec::new(),
            camera: Camera::default(),
            lens: [1., 1., 1., 1000., 60.],
            backs: BTreeMap::new(),
            modes: BTreeMap::new(),
            levels: BTreeMap::from([
                level("FogNear", [1., 0., 0.]),
                level("FogFar", [10., 0., 0.]),
                level("FogColor", [1.; 3]),
                level("EdgeLength", [0.02, 0., 0.]),
            ]),
            options: [i32::from(kind == Kind::Tapir), 1],
            lights: format::FIRST_LIGHTS.to_vec(),
            suspended: false,
            speed: 1,
            archive: Some(archive),
            cache: Cache::default(),
            numbered: HashMap::new(),
            way: None,
            ways: HashMap::new(),
            stale: true,
            touched: true,
            drawing: None,
            picture: None,
            updated: None,
            seeds: 1,
            wanted: None,
            restored: 0,
        }
    }
    pub(super) fn mode(&self, name: &str) -> i32 {
        self.modes.get(name).copied().unwrap_or(0)
    }
    pub(super) fn level(&self, name: &str) -> [f32; 3] {
        self.levels.get(name).copied().unwrap_or_default()
    }
    pub(super) fn create(&mut self) -> usize {
        let number = self
            .actors
            .iter()
            .position(Option::is_none)
            .unwrap_or(self.actors.len());
        if number == self.actors.len() {
            self.actors.push(None);
        }
        self.seeds = self.seeds.wrapping_mul(0x343f_d5b7).wrapping_add(1);
        self.actors[number] = Some(Actor::new(self.kind, self.seeds));
        number
    }
    pub(super) fn actor(&self, number: i32) -> Option<&Actor> {
        self.actors.get(usize::try_from(number).ok()?)?.as_ref()
    }
    pub(super) fn actor_mut(&mut self, number: i32) -> Option<&mut Actor> {
        self.actors.get_mut(usize::try_from(number).ok()?)?.as_mut()
    }
    fn light(&self) -> Lights {
        std::array::from_fn(|i| self.lights.get(i).copied().unwrap_or(0.))
    }
    /// The lens; its angle is that of the width of the view.
    pub(super) fn lens(&self) -> Matrix {
        let [w, h, near, far, angle] = self.lens;
        let aspect = w / h;
        Matrix::sized([aspect, aspect, 1.]).times(&Matrix::lens(
            angle.to_radians(),
            aspect,
            near,
            far,
        ))
    }
    pub(super) fn matrix(&self) -> Matrix {
        self.lens().times(&self.camera.view())
    }
    pub(super) fn on_screen(&self, at: [f32; 3]) -> Option<[i32; 2]> {
        let [x, y, _, w] = self.matrix().apply(at);
        let [width, height] = self.size.map(|n| n as f32);
        (w != 0.).then(|| {
            [
                ((x / w + 1.) / 2. * width) as i32,
                ((1. - y / w) / 2. * height) as i32,
            ]
        })
    }
    /// Where the line of sight through a pixel begins and where it goes.
    pub(super) fn sight(&self, [x, y]: [i32; 2]) -> ([f32; 3], [f32; 3]) {
        let (view, lens) = (self.camera.view(), self.lens());
        let [width, height] = self.size.map(|n| n.max(1) as f32);
        let [x, y] = [2. * x as f32 / width - 1., 1. - 2. * y as f32 / height];
        let way = unit(
            view.turn_back()
                .way([x / lens.0[0][0], y / lens.0[1][1], -1.]),
        );
        (self.camera.eye(), way)
    }
    /// The floors that actors bring with them, and where.
    pub(super) fn grounds(&self) -> Vec<(&Ground, [f32; 3])> {
        self.actors
            .iter()
            .flatten()
            .filter_map(|a| Some((a.model()?.ground.as_deref()?, a.at)))
            .collect()
    }

    /// Goes on by so many milliseconds.
    pub(super) fn go(&mut self, time: f32) {
        // A scene in which nothing goes on is not drawn again.
        let mut goes = std::mem::take(&mut self.touched);
        (self.camera.shaken, self.camera.flight) = ([0.; 2], None);
        let speed = if self.kind == Kind::Seal {
            self.speed as f32
        } else {
            1.
        };
        for actor in self.actors.iter_mut().flatten() {
            goes |= actor.go(time, speed);
        }
        self.stale |= goes;
        for n in 0..self.actors.len() {
            let Some(Actor {
                stock,
                targets,
                plays: [Some(play), _],
                turn,
                ..
            }) = &mut self.actors[n]
            else {
                continue;
            };
            let (targets, frame) = (*targets, play.frame);
            match &mut stock.content {
                Content::Effect(effect) => {
                    let mut effect = effect.clone();
                    let shaken =
                        effect.update(frame, |unit| unit_place(unit, targets, &self.actors));
                    self.camera.shaken = shaken.unwrap_or(self.camera.shaken);
                    if let Some(actor) = &mut self.actors[n] {
                        actor.stock.content = Content::Effect(effect);
                    }
                }
                Content::Burst(burst, _) => {
                    burst.update(frame);
                    let (flight, turn) = (burst.flight(frame), *turn);
                    if let (Some(flight), Some(actor)) = (flight, &self.actors[n]) {
                        let [x, y, z]: [f32; 3] = std::array::from_fn(|i| turn[i] + flight.turn[i]);
                        self.camera.flight = Some(burst::Flight {
                            at: actor.place().point(flight.at),
                            turn: [x, y, -z],
                        });
                    }
                }
                _ => {}
            }
        }
    }

    fn setting(&self, time: u64) -> Setting {
        let kind = self.kind;
        let on = |name: &str| self.mode(name) != 0;
        let haze = match (on("FogMode"), self.mode("FogType"), kind) {
            (true, 1, Kind::Reign) => Haze::Even {
                near: self.level("FogNear")[0],
                far: self.level("FogFar")[0],
                color: self.level("FogColor"),
            },
            (true, 1, Kind::Seal) => {
                let n = |at: usize| self.lights.get(at).copied().unwrap_or(0.);
                let three = |at: usize| [n(at), n(at + 1), n(at + 2)];
                let [x, y, z] = three(format::HAZE_WAY);
                let amounts = [0, 1, 2, 3].map(|i| n(format::HAZE + i));
                Haze::Air {
                    amounts,
                    way: [x, y, -z],
                    light: three(format::HAZE_LIGHT),
                    sun: three(format::HAZE_SUN),
                }
            }
            (true, 2, Kind::Reign) => Haze::Air {
                amounts: ["LSBetaR", "LSBetaM", "LSG", "LSDistance"].map(|n| self.level(n)[0]),
                way: self.level("LSLightDir"),
                light: self.level("LSLightColor"),
                sun: self.level("LSSunColor"),
            },
            _ => Haze::None,
        };
        let actors = || self.actors.iter().flatten();
        let lamps = actors().filter(|a| a.kind == actor::LIGHT).take(3);
        let shine = actors()
            .rfind(|a| a.kind == actor::SHINE)
            .map_or([0.; 3], |a| a.way);
        let ball = actors().filter_map(Actor::sphere).reduce(|(a, r), (b, s)| {
            let way = sub(b, a);
            let far = dot(way, way).sqrt();
            if far + s <= r {
                (a, r)
            } else if far + r <= s {
                (b, s)
            } else {
                let whole = (far + r + s) / 2.;
                (add(a, way.map(|n| n * (whole - r) / far)), whole)
            }
        });
        let shadow = ball.filter(|_| on("ShadowMode")).map(|ball| {
            (
                self.level("ShadowMapLightDir"),
                ball,
                self.level("ShadowBias")[0],
            )
        });
        let edge = (self.options[0] != 0 && kind != Kind::Reign).then(|| {
            let width = self.level("EdgeLength")[0] * (1. - self.level("EdgeReductionRate")[0]);
            (
                (kind == Kind::Seal).then_some(width),
                self.level("EdgeColor"),
            )
        });
        Setting {
            kind,
            size: self.size,
            view: self.camera.view(),
            lens: self.lens(),
            eye: self.camera.eye(),
            haze,
            lamps: lamps
                .map(|a| Lamp {
                    way: a.way,
                    diffuse: a.diffuse,
                    globe: a.globe,
                })
                .collect(),
            shine,
            ambient: self.level("GlobalAmbient"),
            lights: self.light(),
            unlit: self.options[1] <= 0,
            glosses: on("SpecularMode"),
            light_maps: on("LightMapMode"),
            bumps: on("BumpMode"),
            shadow,
            edge,
            time: (time % 3_600_000) as f32 / 1000.,
        }
    }
    /// What an actor adds to the scene.
    fn things(&self, actor: &Actor) -> Vec<Thing> {
        const PLATE: [([f32; 3], [f32; 2]); 4] = [
            ([-1., 1., 0.], [0., 0.]),
            ([-1., -1., 0.], [0., 1.]),
            ([1., 1., 0.], [1., 0.]),
            ([1., -1., 0.], [1., 1.]),
        ];
        let own = actor.place();
        let thing = |what: What, place: Matrix| Thing {
            what,
            place,
            alpha: actor.alpha,
            ambient: actor.ambient,
            diffuse: actor.diffuse,
            adds: actor.adds,
            gray: actor.gray,
            hazy: true,
        };
        let plate = |picture, both_sides| What::Picture {
            picture,
            corners: PLATE,
            lit: false,
            both_sides,
            thin: true,
        };
        let simple = |model: &Arc<super::model::Model>| Dress {
            model: model.clone(),
            bones: None,
            hidden: Vec::new(),
            tracks: None,
            picture: 0,
            shaded: false,
            casts: false,
            bumps: false,
            edge: false,
            simple: true,
            thin: true,
        };
        let frame = actor.plays[0].map_or(0., |p| p.frame);
        let camera = self.camera.view().turn_back();
        match &actor.stock.content {
            Content::Model(model) if actor.shown => {
                let motion = actor.stock.motions[0]
                    .clone()
                    .filter(|m| m.tracks != format::Tracks::default());
                let dress = Dress {
                    bones: actor.stock.bones.clone().filter(|_| actor.kind == MOVING),
                    hidden: actor.hidden.clone(),
                    tracks: motion.map(|m: Arc<Motion>| (m, frame)),
                    picture: actor.plays[0].map_or(0, |p| p.picture),
                    shaded: actor.shaded,
                    casts: actor.casts,
                    bumps: actor.bumps,
                    edge: actor.edge,
                    simple: false,
                    thin: self.kind == Kind::Seal && actor.kind == actor::STILL,
                    ..simple(model)
                };
                vec![thing(What::Model(dress), own)]
            }
            Content::Effect(effect) => {
                let camera = |up| self.camera.view_with(up).turn_back();
                effect
                    .shown(frame, camera)
                    .into_iter()
                    .filter_map(|s| {
                        let piece = &effect.recipe.pieces[s.piece];
                        let picture = piece.kind == effect::PICTURE;
                        let what = if picture {
                            plate(piece.pictures.get(s.picture)?.clone()?, false)
                        } else {
                            What::Model(simple(piece.model.as_ref()?))
                        };
                        Some(Thing {
                            alpha: s.alpha,
                            diffuse: [1.; 3],
                            adds: piece.adds,
                            hazy: !picture,
                            ..thing(what, s.place)
                        })
                    })
                    .collect()
            }
            Content::Burst(burst, _) if actor.shown => {
                let stage = burst::Stage {
                    place: own,
                    turn: actor.turned(),
                    size: actor.size[0],
                    camera: [0, 1, 2].map(|i| [camera.0[0][i], camera.0[1][i], camera.0[2][i]]),
                    eye: self.camera.eye(),
                };
                let far = burst.far(&stage);
                let mut order = (0..far.len()).collect::<Vec<_>>();
                order.sort_by(|a, b| far[*b].total_cmp(&far[*a]));
                let shown = order
                    .into_iter()
                    .flat_map(|n| burst.shown(n, frame, &stage));
                shown
                    .filter_map(|s| {
                        let (piece, source) =
                            (&burst.recipe.pieces[s.piece], &burst.sources[s.piece]);
                        let picture = piece.kind == burst::PICTURE;
                        let what = if picture {
                            plate(piece.picture.clone()?, true)
                        } else {
                            What::Model(simple(piece.model.as_ref()?))
                        };
                        let ambient = add(actor.ambient, source.added);
                        let adds = piece.adds && picture;
                        Some(Thing {
                            alpha: s.alpha,
                            ambient,
                            diffuse: source.multiplied,
                            adds,
                            hazy: false,
                            ..thing(what, s.place)
                        })
                    })
                    .collect()
            }
            _ if actor.kind == PICTURE && actor.shown => {
                let number = frame as i32;
                let picture = match &actor.stock.content {
                    Content::Pictures(all) => usize::try_from(number)
                        .ok()
                        .and_then(|n| all.get(n))
                        .cloned(),
                    _ => self.numbered.get(&number).cloned().flatten(),
                };
                let place = Matrix::moved(actor.at)
                    .times(&camera)
                    .times(&Matrix::sized(actor.size));
                let corners = actor.corners;
                let look = |picture| What::Picture {
                    picture,
                    corners,
                    lit: true,
                    both_sides: false,
                    thin: false,
                };
                picture
                    .map(|p| Thing {
                        diffuse: [1.; 3],
                        ..thing(look(p), place)
                    })
                    .into_iter()
                    .collect()
            }
            _ => Vec::new(),
        }
    }
    /// Everything that the picture shows at this moment.
    pub(super) fn scene(&self, time: u64) -> Scene {
        let setting = self.setting(time);
        let mut actors = self
            .actors
            .iter()
            .flatten()
            .map(|a| {
                let middle = a.model().map_or(a.at, |m| a.place().point(m.middle()));
                (setting.view.point(middle)[2], a)
            })
            .collect::<Vec<_>>();
        actors.sort_by(|a, b| a.0.total_cmp(&b.0));
        let (mut things, mut late) = (Vec::new(), Vec::new());
        for (_, actor) in actors {
            let last = matches!(actor.stock.content, Content::Burst(..));
            if last { &mut late } else { &mut things }.extend(self.things(actor));
        }
        let behind = self.backs.values().filter(|b| b.shown).filter_map(|b| {
            Some(Behind {
                picture: b.picture.clone()?,
                at: b.at,
                size: b.size,
                rate: b.rate,
            })
        });
        Scene {
            behind: behind.collect(),
            setting,
            things,
            late,
        }
    }
}

/// Loading, which can wait. Nothing is changed before all of it is there.
impl Engine {
    pub(super) fn open(&mut self, desk: &mut Desk<'_>) -> Outcome<Arc<Option<Aar>>> {
        if let Some(archive) = &self.archive {
            return Ok(archive.clone());
        }
        desk.red(None, self.kind.file())
    }
    pub(super) fn load(&mut self, desk: &mut Desk<'_>, number: i32, name: &[u8]) -> Outcome<bool> {
        let (kind, readable) = (self.kind, desk.code_page().readable(name).into_owned());
        let Some(what) = self.actor(number).map(|a| a.kind) else {
            return Ok(false);
        };
        if name.is_empty() {
            self.actor_mut(number).into_iter().for_each(Actor::unload);
            return Ok(true);
        }
        let archive = self.open(desk)?;
        let key = (
            if what == MOVING { actor::STILL } else { what },
            readable.to_lowercase(),
        );
        let load = match self.cache.loads.get(&key) {
            Some(load) => Some(load.clone()),
            None => desk.actor(&archive, kind, what, &readable)?,
        };
        self.archive = Some(archive);
        let load = load.unwrap_or(Load::None);
        let done = !matches!(load, Load::None);
        self.cache.loads.insert(key, load.clone());
        if let Some(actor) = self.actor_mut(number) {
            actor.put(name.to_vec(), load, kind);
        }
        Ok(done)
    }
    pub(super) fn load_motion(
        &mut self,
        desk: &mut Desk<'_>,
        number: i32,
        name: &[u8],
        next: usize,
    ) -> Outcome<bool> {
        let readable = desk.code_page().readable(name).into_owned();
        let archive = self.open(desk)?;
        let Some(model) = self
            .actor(number)
            .and_then(Actor::model)
            .cloned()
            .filter(|m| !m.bones.is_empty())
        else {
            return Ok(false);
        };
        let key = (model.path.to_lowercase(), readable.to_lowercase());
        let motion = match self.cache.motions.get(&key) {
            Some(motion) => motion.clone(),
            None => desk.motion(&archive, self.kind, &model, &readable)?,
        };
        self.cache.motions.insert(key, motion.clone());
        let done = motion.is_some();
        if let Some(actor) = self.actor_mut(number) {
            actor.motions[next] = done.then(|| name.to_vec());
            actor.plays[next] = done.then(actor::Play::default);
            actor.stock.motions[next] = motion;
        }
        Ok(done)
    }
    /// Pictures of the game by their numbers, for an actor that is a picture.
    pub(super) fn load_numbers(
        &mut self,
        desk: &mut Desk<'_>,
        [from, to]: [f32; 2],
    ) -> Outcome<bool> {
        let mut found = Vec::new();
        for number in from as i32..(to.ceil() as i32).min((from as i32).saturating_add(1000)) {
            let picture = match self.numbered.get(&number) {
                Some(known) => known.clone(),
                None => match desk.numbered(crate::assets::Class::Cg, number)? {
                    Some(file) => desk.texture(&file)?,
                    None => None,
                },
            };
            found.push((number, picture));
        }
        let all = found.iter().all(|(_, p)| p.is_some());
        self.numbered.extend(found);
        Ok(all)
    }
    pub(super) fn load_back(
        &mut self,
        desk: &mut Desk<'_>,
        slot: i32,
        number: i32,
        name: &[u8],
    ) -> Outcome<bool> {
        let archive = self.open(desk)?;
        let mut picture = None;
        let wanted = number != 0 || !name.is_empty();
        if !name.is_empty() {
            let path = format!("{}.bmp", desk.code_page().readable(name));
            let file = desk.work(move |_| {
                archive
                    .as_ref()
                    .as_ref()
                    .map_or(Ok(None), |a| a.read(&path))
            })?;
            if let Some(file) = file.as_ref() {
                picture = desk.decode(file)?;
            }
        } else if number != 0 {
            if let Some(file) = desk.numbered(crate::assets::Class::Cg, number)? {
                picture = desk.decode(&file)?;
            }
        }
        let done = picture.is_some() || !wanted;
        if !done {
            log::warn!(
                "System4 3D: there is no background {number} {}",
                desk.code_page().readable(name)
            );
        }
        let back = self.backs.entry(slot).or_default();
        (back.number, back.name, back.picture) = (number, name.to_vec(), picture.map(Arc::new));
        Ok(done)
    }
    /// Loads again what a save only names. What is loaded is kept in the cache,
    /// so that a new start of the call finds it.
    pub(super) fn restore(&mut self, desk: &mut Desk<'_>) -> Outcome<()> {
        let Some(wanted) = self.wanted.clone() else {
            return Ok(());
        };
        for (n, saved) in wanted.0.iter().enumerate().skip(self.restored) {
            if let Some(saved) = saved {
                let number = n as i32;
                self.load(desk, number, &saved.name)?;
                desk.over_again();
                for (next, name) in saved.motions.iter().enumerate() {
                    if let Some(name) = name {
                        self.load_motion(desk, number, name, next)?;
                        desk.over_again();
                    }
                }
                if let (Some(play), PICTURE, true) =
                    (saved.plays[0], saved.kind, self.kind != Kind::Seal)
                {
                    for range in [play.range, play.round] {
                        self.load_numbers(desk, range)?;
                        desk.over_again();
                    }
                }
                if let Some(actor) = &mut self.actors[n] {
                    let stock = std::mem::take(&mut actor.stock);
                    *actor = Actor {
                        stock,
                        ..saved.clone()
                    };
                    actor.pose();
                }
            }
            self.restored = n + 1;
        }
        for (n, (slot, back)) in wanted
            .1
            .iter()
            .enumerate()
            .skip(self.restored - wanted.0.len())
        {
            self.load_back(desk, *slot, back.number, &back.name)?;
            desk.over_again();
            self.restored = wanted.0.len() + n + 1;
        }
        self.wanted = None;
        (self.stale, self.touched) = (true, true);
        self.go(0.);
        Ok(())
    }
    pub(crate) fn save(&self) -> anyhow::Result<String> {
        Ok(serde_json::to_string(self)?)
    }
    pub(crate) fn saved(text: &str) -> anyhow::Result<Self> {
        let engine: Self = serde_json::from_str(text)?;
        anyhow::ensure!(
            engine.size.iter().all(|n| *n <= 8192),
            "a scene of an impossible size"
        );
        Ok(engine.woken())
    }
    /// Asks for everything that a save only names.
    pub(super) fn woken(mut self) -> Self {
        self.wanted = Some(Arc::new((self.actors.clone(), self.backs.clone())));
        self
    }
}
