//! What stands in a scene: models, pictures, lights and effects, and how they
//! are loaded and moved.
use super::super::{
    Desk, Outcome,
    aar::Aar,
    solid::{Matrix, Texture, add, cross, dot, sub},
};
use super::{
    Kind, burst,
    effect::{self, Unit},
    format::{self, Lights, Motion},
    model::{Model, numbered, own_name},
};
use serde::{Deserialize, Serialize};
use std::{collections::HashMap, sync::Arc};

/// What an actor is, by its number.
pub(super) const STILL: i32 = 1;
pub(super) const MOVING: i32 = 2;
pub(super) const PICTURE: i32 = 3;
pub(super) const LIGHT: i32 = 4;
pub(super) const SHINE: i32 = 6;
pub(super) const EFFECT: i32 = 8;
const WAY: i32 = 9;

pub(super) const STOPPED: i32 = 0;
pub(super) const ONCE: i32 = 1;

/// Where a motion is.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub(super) struct Play {
    pub(super) state: i32,
    pub(super) frame: f32,
    pub(super) range: [f32; 2],
    pub(super) round: [f32; 2],
    /// Which of its pictures a model shows.
    pub(super) picture: u32,
}
impl Play {
    fn go(&mut self, frames: f32, pictures: &[u32]) {
        if self.state == STOPPED {
            return;
        }
        self.frame = (self.frame + frames).max(self.range[0]);
        if self.state == ONCE {
            if self.frame > self.range[1] {
                (self.frame, self.state) = (self.range[1], STOPPED);
            }
        } else {
            let [from, to] = self.round;
            if from == to {
                self.frame = from;
            } else if self.frame > to {
                self.frame = from + (self.frame - from) % (to - from);
            }
        }
        self.picture = pictures
            .get((self.frame - self.range[0]).max(0.) as usize)
            .copied()
            .unwrap_or(0);
    }
}

#[derive(Clone, Debug, Default)]
pub(super) enum Content {
    #[default]
    None,
    Model(Arc<Model>),
    Pictures(Vec<Arc<Texture>>),
    Effect(effect::Effect),
    Burst(burst::Burst, Sound),
}
/// The sound of an effect: its file, its channel, and the frame it was at last.
#[derive(Clone, Debug, Default)]
pub(super) struct Sound {
    pub(super) file: Option<Arc<Vec<u8>>>,
    pub(super) channel: Option<i32>,
    pub(super) runs: bool,
    pub(super) frame: f32,
}
/// What belongs to an actor while the game runs and is not kept in a save.
#[derive(Clone, Debug, Default)]
pub(super) struct Stock {
    pub(super) content: Content,
    pub(super) motions: [Option<Arc<Motion>>; 2],
    pub(super) bones: Option<Arc<Vec<Matrix>>>,
    pub(super) sphere: Option<([f32; 3], f32)>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub(super) struct Actor {
    pub(super) kind: i32,
    pub(super) name: Vec<u8>,
    /// The motion and the one that is mixed in.
    pub(super) motions: [Option<Vec<u8>>; 2],
    pub(super) plays: [Option<Play>; 2],
    pub(super) mixes: bool,
    pub(super) mix: f32,
    pub(super) targets: [i32; 2],
    pub(super) at: [f32; 3],
    /// Up, to the side and round, in degrees.
    pub(super) turn: [f32; 3],
    pub(super) size: [f32; 3],
    pub(super) alpha: f32,
    pub(super) gray: f32,
    pub(super) shown: bool,
    pub(super) edge: bool,
    pub(super) shaded: bool,
    pub(super) casts: bool,
    pub(super) bumps: bool,
    pub(super) fast: bool,
    pub(super) shakes: bool,
    pub(super) debug: bool,
    pub(super) room: f32,
    pub(super) pace: f32,
    pub(super) diffuse: [f32; 3],
    pub(super) ambient: [f32; 3],
    pub(super) globe: [f32; 3],
    pub(super) way: [f32; 3],
    pub(super) column_at: [f32; 3],
    /// Height, radius and angle.
    pub(super) column: [f32; 3],
    pub(super) adds: bool,
    pub(super) corners: [([f32; 3], [f32; 2]); 4],
    pub(super) lights: Option<Vec<f32>>,
    pub(super) hidden: Vec<Vec<u8>>,
    pub(super) seed: u32,
    #[serde(skip)]
    pub(super) stock: Stock,
}
impl Actor {
    pub(super) fn new(kind: Kind, seed: u32) -> Self {
        Self {
            kind: 0,
            name: Vec::new(),
            motions: [None, None],
            plays: [None, None],
            mixes: false,
            mix: 0.,
            targets: [-1; 2],
            at: [0.; 3],
            turn: [0.; 3],
            size: [1.; 3],
            alpha: 1.,
            gray: 0.,
            shown: true,
            edge: kind == Kind::Tapir,
            shaded: false,
            casts: false,
            bumps: true,
            fast: true,
            shakes: true,
            debug: false,
            room: 0.1,
            pace: 30.,
            diffuse: [1.; 3],
            ambient: [0.; 3],
            globe: [0.; 3],
            way: [0.; 3],
            column_at: [0.; 3],
            column: [1., 1., 0.],
            adds: false,
            corners: [
                ([-1., 2., 0.], [0., 0.]),
                ([-1., 0., 0.], [0., 1.]),
                ([1., 2., 0.], [1., 0.]),
                ([1., 0., 0.], [1., 1.]),
            ],
            lights: None,
            hidden: Vec::new(),
            seed,
            stock: Stock::default(),
        }
    }
    pub(super) fn set_kind(&mut self, number: i32, kind: Kind) -> bool {
        if self.kind != 0 || !matches!(number, STILL..=LIGHT | SHINE | EFFECT | WAY) {
            log::warn!(
                "System4 3D: an actor of kind {} cannot become {number}",
                self.kind
            );
            return false;
        }
        if matches!(number, PICTURE | EFFECT) {
            self.plays[0] = Some(Play::default());
        }
        if number == LIGHT && kind == Kind::Seal {
            self.lights = Some(format::FIRST_LIGHTS.to_vec());
        }
        self.kind = number;
        true
    }
    pub(super) fn model(&self) -> Option<&Arc<Model>> {
        if let Content::Model(model) = &self.stock.content {
            Some(model)
        } else {
            None
        }
    }
    /// Lets go what was loaded.
    pub(super) fn unload(&mut self) {
        self.name.clear();
        self.motions = [None, None];
        self.plays[1] = None;
        if !matches!(self.kind, PICTURE | EFFECT) {
            self.plays[0] = None;
        }
        self.stock = Stock::default();
        self.hidden.clear();
    }
    pub(super) fn put(&mut self, name: Vec<u8>, load: Load, kind: Kind) {
        self.unload();
        self.name = name;
        let mut frames = None;
        self.stock.content = match load {
            Load::None => Content::None,
            Load::Model(model) => Content::Model(model),
            Load::Pictures(pictures) => Content::Pictures(pictures),
            Load::Effect(recipe) => {
                frames = Some(recipe.frames());
                let mut effect = effect::Effect::new(recipe, self.seed);
                effect.shakes = self.shakes;
                Content::Effect(effect)
            }
            Load::Burst(recipe, file) => {
                frames = Some(recipe.frames);
                Content::Burst(
                    burst::Burst::new(recipe),
                    Sound {
                        file,
                        ..Sound::default()
                    },
                )
            }
            Load::Lights(lights) => {
                debug_assert!(kind == Kind::Seal);
                self.lights = Some(lights.to_vec());
                Content::None
            }
        };
        if let (Some(range), Some(play)) = (frames, &mut self.plays[0]) {
            (play.range, play.round) = (range, range);
        }
    }
    pub(super) fn turned(&self) -> Matrix {
        let [x, y, z] = self.turn.map(f32::to_radians);
        Matrix::turned_x(x)
            .times(&Matrix::turned_y(y))
            .times(&Matrix::turned_z(z))
    }
    pub(super) fn place(&self) -> Matrix {
        Matrix::moved(self.at)
            .times(&self.turned())
            .times(&Matrix::sized(self.size))
    }
    /// Goes on by so many milliseconds. Says whether that changed anything.
    pub(super) fn go(&mut self, time: f32, speed: f32) -> bool {
        let before = self.plays;
        let frames = self.pace * time / 1000. * if self.fast { speed } else { 1. };
        for (play, motion) in self.plays.iter_mut().zip(&self.stock.motions) {
            if let Some(play) = play {
                play.go(frames, motion.as_ref().map_or(&[], |m| &m.pictures));
            }
        }
        if self.kind == MOVING {
            self.pose();
        }
        self.plays != before
    }
    /// Puts the bones where the motions have them.
    pub(super) fn pose(&mut self) {
        let (Content::Model(model), [Some(motion), next], [Some(play), next_play]) =
            (&self.stock.content, &self.stock.motions, &self.plays)
        else {
            return;
        };
        let at = |motion: &Motion, play: &Play, bone: usize| {
            let poses = &motion.bones[bone];
            let last = poses.last()?;
            let (now, next) = (play.frame as usize, play.frame.ceil() as usize);
            Some(
                poses
                    .get(next)
                    .map_or(*last, |next| poses[now].toward(next, play.frame.fract())),
            )
        };
        let next = next.as_ref().zip(next_play.as_ref()).filter(|_| self.mixes);
        let mut places: Vec<Matrix> = Vec::with_capacity(model.bones.len());
        let mut out = Vec::with_capacity(model.bones.len());
        let mut bounds = [[f32::INFINITY; 3], [f32::NEG_INFINITY; 3]];
        for (n, bone) in model.bones.iter().enumerate() {
            let Some(mut pose) = at(motion, play, n) else {
                return;
            };
            if let Some(other) = next.and_then(|(motion, play)| at(motion, play, n)) {
                pose = pose.toward(&other, self.mix);
            }
            let own = pose.matrix();
            let place = bone.parent.map_or(own, |parent| places[parent].times(&own));
            for i in 0..3 {
                bounds[0][i] = bounds[0][i].min(place.0[i][3]);
                bounds[1][i] = bounds[1][i].max(place.0[i][3]);
            }
            out.push(place.times(&bone.rest));
            places.push(place);
        }
        self.stock.bones = Some(Arc::new(out));
        self.stock.sphere = (!model.bones.is_empty()).then(|| {
            let middle = std::array::from_fn(|i| (bounds[0][i] + bounds[1][i]) / 2.);
            let half = sub(bounds[1], middle);
            (
                self.place().point(middle),
                dot(half, half).sqrt() * self.size[0] + self.room,
            )
        });
    }
    /// What is round it, when it casts a shadow.
    pub(super) fn sphere(&self) -> Option<([f32; 3], f32)> {
        let model = self.model().filter(|_| self.casts && self.shown)?;
        self.stock.sphere.or_else(|| {
            let half = sub(model.bounds[1], model.middle());
            let size = self.size.into_iter().fold(0., |a: f32, b| a.max(b.abs()));
            Some((
                self.place().point(model.middle()),
                dot(half, half).sqrt() * size,
            ))
        })
    }
    pub(super) fn bone(&self, name: &[u8]) -> Option<usize> {
        self.model()?.bones.iter().position(|b| b.name == name)
    }
    /// Where something is that moves with a bone.
    pub(super) fn at_bone(&self, bone: usize, offset: [f32; 3]) -> Option<[f32; 3]> {
        let bone = self.stock.bones.as_ref()?.get(bone)?;
        Some(self.place().point(bone.point(offset)))
    }
    pub(super) fn at_column(&self, offset: [f32; 3]) -> [f32; 3] {
        let [height, radius, angle] = self.column;
        let offset = Matrix::turned_y(-angle.to_radians()).point(offset);
        add(
            add(self.at, self.column_at),
            [offset[0] * radius, offset[1] * height, offset[2] * radius],
        )
    }
}
/// How surfaces have to turn when something is placed like this.
pub(super) fn normals(place: &Matrix) -> Matrix {
    let column = |i: usize| [place.0[0][i], place.0[1][i], place.0[2][i]];
    let [a, b, c] = [column(0), column(1), column(2)];
    let whole = dot(a, cross(b, c));
    let by = if whole != 0. { whole.recip() } else { 1. };
    Matrix::axes(
        [cross(b, c), cross(c, a), cross(a, b)].map(|v| v.map(|n| n * by)),
        [0.; 3],
    )
}

/// What was read for an actor.
#[derive(Clone)]
pub(super) enum Load {
    None,
    Model(Arc<Model>),
    Pictures(Vec<Arc<Texture>>),
    Effect(Arc<effect::Recipe>),
    Burst(Arc<burst::Recipe>, Option<Arc<Vec<u8>>>),
    Lights(Box<Lights>),
}
#[derive(Default)]
pub(super) struct Cache {
    pub(super) loads: HashMap<(i32, String), Load>,
    pub(super) motions: HashMap<(String, String), Option<Arc<Motion>>>,
}
/// The file and the pictures of an effect.
type Texts = Option<(String, Option<Arc<Vec<u8>>>)>;
impl Desk<'_> {
    /// Reads what an actor of a kind is to be. `None` when it cannot be read.
    pub(super) fn actor(
        &mut self,
        archive: &Arc<Option<Aar>>,
        kind: Kind,
        number: i32,
        name: &str,
    ) -> Outcome<Option<Load>> {
        Ok(match number {
            STILL | MOVING => self.model(archive, kind, name)?.map(Load::Model),
            EFFECT => self.effect(archive, kind, name)?,
            PICTURE if kind == Kind::Seal => {
                let first = format!("{name}\\{}.png", own_name(name));
                let (archive, start) = (archive.clone(), first.clone());
                let files = self.work(move |_| {
                    let Some(archive) = archive.as_ref() else {
                        return Ok(Vec::new());
                    };
                    let mut files = Vec::from_iter(archive.read(&start)?);
                    while let (false, Some(next)) =
                        (files.is_empty(), numbered(&start, files.len()))
                    {
                        let Some(file) = archive.read(&next)? else {
                            break;
                        };
                        files.push(file);
                    }
                    Ok(files)
                })?;
                if files.is_empty() {
                    log::warn!("System4 3D: there is no {first}");
                    return Ok(None);
                }
                let mut pictures = Vec::new();
                for file in files.iter() {
                    pictures.extend(self.texture(file)?);
                }
                (pictures.len() == files.len()).then_some(Load::Pictures(pictures))
            }
            LIGHT if kind == Kind::Seal => {
                let (archive, name) = (archive.clone(), name.to_owned());
                let found = self.work(move |_| {
                    let Some(file) = archive
                        .as_ref()
                        .as_ref()
                        .map(|a| a.read(&name))
                        .transpose()?
                        .flatten()
                    else {
                        log::warn!("System4 3D: there is no {name}");
                        return Ok(None);
                    };
                    let lights = format::lights(&file);
                    Ok(lights
                        .inspect_err(|error| log::warn!("System4 3D: {name}: {error:#}"))
                        .ok())
                })?;
                found.as_ref().map(|lights| Load::Lights(Box::new(lights)))
            }
            _ => {
                log::warn!("System4 3D: an actor of kind {number} loads nothing ({name})");
                None
            }
        })
    }
    fn effect(
        &mut self,
        archive: &Arc<Option<Aar>>,
        kind: Kind,
        path: &str,
    ) -> Outcome<Option<Load>> {
        let (from, page) = (archive.clone(), self.code_page());
        let own = format!("{path}\\{}", own_name(path));
        let text = self.work(move |_| -> anyhow::Result<Texts> {
            let Some(archive) = from.as_ref() else {
                return Ok(None);
            };
            let end = if kind == Kind::Seal { ".3de" } else { ".pae" };
            let Some(file) = archive.read(&format!("{own}{end}"))? else {
                log::warn!("System4 3D: there is no effect {own}");
                return Ok(None);
            };
            let sound = if kind == Kind::Seal {
                archive.read(&format!("{own}.wav"))?
            } else {
                None
            };
            Ok(Some((
                page.readable(&file).into_owned(),
                sound.map(Arc::new),
            )))
        })?;
        let Some((text, sound)) = text.as_ref() else {
            return Ok(None);
        };
        if kind == Kind::Seal {
            let Some(mut recipe) = burst::Recipe::parse(text) else {
                log::warn!("System4 3D: the effect {path} cannot be read");
                return Ok(None);
            };
            for piece in &mut recipe.pieces {
                if let Some(name) = piece
                    .picture_name
                    .as_ref()
                    .filter(|_| piece.kind == burst::PICTURE)
                {
                    piece.picture = self.effect_picture(archive, path, name, &[".png"])?;
                }
                if let Some(name) = piece
                    .model_name
                    .as_ref()
                    .filter(|_| piece.kind == burst::POLYGON)
                {
                    piece.model = self.model(archive, kind, &format!("{path}\\{name}"))?;
                }
            }
            return Ok(Some(Load::Burst(Arc::new(recipe), sound.clone())));
        }
        let Some(mut recipe) = effect::Recipe::parse(text, page) else {
            log::warn!("System4 3D: the effect {path} cannot be read");
            return Ok(None);
        };
        for piece in &mut recipe.pieces {
            if piece.kind == effect::PICTURE {
                for name in piece.fields.quoted("テクスチャ") {
                    piece.pictures.push(self.effect_picture(
                        archive,
                        path,
                        &name,
                        &[".bmp", ".tga"],
                    )?);
                }
            }
            if let (effect::POLYGON, Some(name)) =
                (piece.kind, piece.fields.quoted("ポリゴン").first())
            {
                piece.model = self.model(archive, kind, &format!("{path}\\{name}"))?;
            }
        }
        Ok(Some(Load::Effect(Arc::new(recipe))))
    }
    fn effect_picture(
        &mut self,
        archive: &Arc<Option<Aar>>,
        path: &str,
        name: &str,
        ends: &'static [&str],
    ) -> Outcome<Option<Arc<Texture>>> {
        let (archive, own) = (archive.clone(), format!("{path}\\{name}"));
        let file = self.work(move |_| {
            let Some(archive) = archive.as_ref() else {
                return Ok(None);
            };
            for end in ends {
                if let Some(file) = archive.read(&format!("{own}{end}"))? {
                    return Ok(Some(file));
                }
            }
            log::warn!("System4 3D: there is no picture {own}");
            Ok(None)
        })?;
        match file.as_ref() {
            Some(file) => self.texture(file),
            None => Ok(None),
        }
    }
}
/// Where a part of a place of an effect is.
pub(super) fn unit_place(unit: &Unit, targets: [i32; 2], actors: &[Option<Actor>]) -> [f32; 3] {
    let actor = |target: usize| {
        actors
            .get(usize::try_from(*targets.get(target)?).ok()?)?
            .as_ref()
    };
    match unit {
        Unit::Fixed(at) => *at,
        Unit::Bone {
            target,
            name,
            offset,
        } => actor(*target)
            .and_then(|a| a.at_bone(a.bone(name)?, *offset))
            .unwrap_or(*offset),
        Unit::Target { target, offset } => actor(*target).map_or([0.; 3], |a| a.at_column(*offset)),
        _ => [0.; 3],
    }
}
