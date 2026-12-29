//! ReignEngine (闘神都市III), TapirEngine (Rance Quest) and SealEngine (Rance IX):
//! scenes of models, pictures and effects. Everything is drawn in memory, by
//! several workers, and becomes the picture of a sprite or of the interface.
mod actor;
mod burst;
mod calls;
mod effect;
mod format;
mod ground;
mod model;
mod scene;
mod script;
#[cfg(test)]
pub(super) mod tests;
mod view;

use super::{Answer, Canvas, Desk, Outcome, aar::Aar, solid, truth};
use crate::native_audio::Loose;
use actor::{Content, STOPPED};
use anyhow::Context;
use crysirror_core::image_processing::{ImageResource, RgbaImage};
pub(crate) use scene::Engine;
use scene::Surface;
use serde::{Deserialize, Serialize};
use std::sync::Arc;

/// The version of the engine, by the library that belongs to it.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) enum Kind {
    Reign,
    Tapir,
    Seal,
}
impl Kind {
    fn file(self) -> &'static str {
        if self == Self::Seal {
            "Data/3DData.red"
        } else {
            "Data/ReignData.red"
        }
    }
}
/// More scenes at once than any game makes.
const SCENES: usize = 16;

#[derive(Default)]
pub(crate) struct Reign {
    engines: Vec<Option<Engine>>,
    archives: [Option<Arc<Option<Aar>>>; 2],
    /// Smoothing and waiting for the screen, which are only remembered.
    options: [i32; 2],
    /// What the call in progress gives back, once only sounds are left to do.
    answer: Option<super::HllReturn>,
    /// Channels whose effects are gone.
    silent: Vec<i32>,
}
impl Reign {
    pub(crate) const LIBRARIES: [&'static [u8]; 4] = [
        b"ReignEngine",
        b"TapirEngine",
        b"SealEngine",
        b"MarmotModelEngine",
    ];

    fn engine(&self, number: i32) -> Option<&Engine> {
        self.engines.get(usize::try_from(number).ok()?)?.as_ref()
    }
    fn channels(&self) -> Vec<i32> {
        let actors = self
            .engines
            .iter()
            .flatten()
            .flat_map(|e| e.actors.iter().flatten());
        actors
            .filter_map(|a| {
                if let Content::Burst(_, sound) = &a.stock.content {
                    sound.channel
                } else {
                    None
                }
            })
            .collect()
    }
    /// Makes a scene. -1 when there is nothing to show in it.
    fn create(&mut self, desk: &mut Desk<'_>, kind: Kind) -> Outcome<i32> {
        let kept = &mut self.archives[usize::from(kind == Kind::Seal)];
        let archive = desk.red(kept.clone(), kind.file())?;
        *kept = Some(archive.clone());
        if archive.is_none() {
            return Ok(-1);
        }
        Ok(self.add(Engine::new(kind, archive)))
    }
    fn add(&mut self, engine: Engine) -> i32 {
        let number = self
            .engines
            .iter()
            .position(Option::is_none)
            .unwrap_or(self.engines.len());
        if number == SCENES {
            log::warn!("System4 3D: too many scenes");
            return -1;
        }
        if number == self.engines.len() {
            self.engines.push(None);
        }
        self.engines[number] = Some(engine);
        number as i32
    }
    pub(crate) fn call(&mut self, library: &[u8], name: &str, desk: &mut Desk<'_>) -> Answer {
        if self.answer.is_none() {
            self.restore(desk)?;
            let kind = match library {
                b"ReignEngine" => Kind::Reign,
                b"TapirEngine" => Kind::Tapir,
                _ => Kind::Seal,
            };
            let before = self.channels();
            let Some(answer) = self.function(kind, name, desk)? else {
                return Ok(None);
            };
            let after = self.channels();
            self.silent
                .extend(before.into_iter().filter(|c| !after.contains(c)));
            self.answer = Some(answer);
            desk.over_again();
        }
        self.sounds(desk)?;
        Ok(self.answer.take())
    }
    fn restore(&mut self, desk: &mut Desk<'_>) -> Outcome<()> {
        for engine in self.engines.iter_mut().flatten() {
            engine.restore(desk)?;
        }
        Ok(())
    }
    /// The models of the interface's scenes go on with the clock.
    fn update(&mut self, desk: &Desk<'_>) -> Answer {
        let now = desk.host.now_ms();
        for engine in self
            .engines
            .iter_mut()
            .flatten()
            .filter(|e| e.surface != Surface::None && !e.suspended)
        {
            let past = now.saturating_sub(engine.updated.unwrap_or(now));
            engine.updated = Some(now);
            engine.go(past as f32);
        }
        truth(true)
    }
    fn hush(&mut self, desk: &mut Desk<'_>) -> Outcome<()> {
        while let Some(channel) = self.silent.last().copied() {
            desk.sound("Sound_Stop", &[channel])?;
            desk.sound("Sound_Unprepare", &[channel])?;
            desk.over_again();
            self.silent.pop();
        }
        Ok(())
    }
    /// Lets the sounds of effects begin and end with them. Each step is kept, so
    /// that a call that waits goes on after it.
    fn sounds(&mut self, desk: &mut Desk<'_>) -> Outcome<()> {
        self.hush(desk)?;
        for actor in self
            .engines
            .iter_mut()
            .flatten()
            .flat_map(|e| e.actors.iter_mut().flatten())
        {
            let (Content::Burst(_, sound), Some(play)) = (&mut actor.stock.content, actor.plays[0])
            else {
                continue;
            };
            let Some(file) = sound.file.clone() else {
                continue;
            };
            let runs = play.state != STOPPED;
            if sound.channel.is_none() && runs {
                let channel = desk.sound("Sound_GetUnuseChannel", &[])?;
                let ready = channel >= 0
                    && desk.loose_sound(
                        channel,
                        Loose {
                            bytes: file.as_slice().into(),
                            group: 2,
                            times: 1,
                            range: None,
                        },
                    )? != 0;
                desk.over_again();
                (sound.channel, sound.file) = (
                    ready.then_some(channel),
                    sound.file.take().filter(|_| ready),
                );
            }
            let Some(channel) = sound.channel else {
                continue;
            };
            if sound.runs && (!runs || play.frame + 0.5 < sound.frame) {
                desk.sound("Sound_Stop", &[channel])?;
                desk.over_again();
                sound.runs = false;
            }
            if !sound.runs && runs {
                let past = (play.frame * 1000. / 30.) as i32;
                if past > 0 {
                    desk.sound("Sound_Seek", &[channel, past])?;
                }
                desk.sound("Sound_Play", &[channel])?;
                desk.over_again();
                sound.runs = true;
            }
            sound.frame = play.frame;
        }
        Ok(())
    }

    /// Draws every scene that has changed.
    pub(crate) fn paint(&mut self, desk: &mut Desk<'_>) -> Outcome<()> {
        self.hush(desk)?;
        self.restore(desk)?;
        for engine in self.engines.iter_mut().flatten() {
            let there = match engine.surface {
                Surface::None => false,
                Surface::Sprite(sprite) => desk.has_sprite(sprite),
                Surface::Layer => true,
            };
            if !there
                || engine.suspended
                || engine.size.contains(&0)
                || (!engine.stale && engine.drawing.is_none())
            {
                continue;
            }
            let scene = engine
                .drawing
                .clone()
                .unwrap_or_else(|| Arc::new(engine.scene(desk.host.now_ms())));
            engine.drawing = Some(scene.clone());
            engine.stale = scene.moves();
            let prepared = desk.work_shared(1, |_| {
                let scene = scene.clone();
                move |_: &_| scene.prepare()
            })?;
            let ready = prepared.first().context("a scene is not ready")?;
            let bands = desk.work_shared(engine.size[1], |share| {
                let ready = ready.clone();
                move |_: &_| ready.band(share)
            })?;
            let picture = desk.work(move |_| {
                solid::join(&bands).context("the bands of a scene do not fit together")
            })?;
            engine.drawing = None;
            match engine.surface {
                Surface::Sprite(sprite) => desk.set_sprite(sprite, picture.as_ref().clone())?,
                _ => engine.picture = Some(picture),
            }
            desk.over_again();
        }
        Ok(())
    }
    /// The call in progress is given up.
    pub(crate) fn cancel(&mut self) {
        self.answer = None;
        for engine in self.engines.iter_mut().flatten() {
            engine.stale |= engine.drawing.take().is_some();
        }
    }

    /// Makes a scene for the interface.
    pub(crate) fn layer(&mut self, desk: &mut Desk<'_>) -> Outcome<i32> {
        let number = self.create(desk, Kind::Seal)?;
        if let Some(engine) = usize::try_from(number)
            .ok()
            .and_then(|n| self.engines[n].as_mut())
        {
            (engine.surface, engine.size) = (Surface::Layer, [1, 1]);
        }
        Ok(number)
    }
    /// Takes a scene out of a save; its models are loaded when it is needed.
    pub(crate) fn wake(&mut self, mut engine: Engine) -> i32 {
        engine.surface = Surface::Layer;
        self.add(engine)
    }
    pub(crate) fn is_paused(&self, number: i32) -> bool {
        self.engine(number).is_none_or(|e| e.suspended)
    }
    /// Lets go the scenes of the interface that no part has any more.
    pub(crate) fn keep_layers(&mut self, used: &[i32]) {
        let before = self.channels();
        for (number, engine) in self.engines.iter_mut().enumerate() {
            if engine.as_ref().is_some_and(|e| e.surface == Surface::Layer)
                && !used.contains(&(number as i32))
            {
                *engine = None;
            }
        }
        let after = self.channels();
        self.silent
            .extend(before.into_iter().filter(|c| !after.contains(c)));
    }
    /// The newest picture of a scene, once.
    pub(crate) fn take_picture(
        &mut self,
        desk: &Desk<'_>,
        number: i32,
    ) -> anyhow::Result<Option<Arc<dyn ImageResource>>> {
        let engine = usize::try_from(number)
            .ok()
            .and_then(|n| self.engines.get_mut(n))
            .and_then(Option::as_mut);
        let Some(picture) = engine.and_then(|e| e.picture.take()) else {
            return Ok(None);
        };
        let Canvas { size, pixels } = picture.as_ref().clone();
        Ok(Some(Arc::new(RgbaImage::new(
            desk.owner,
            size,
            pixels.into(),
        )?)))
    }
    pub(crate) fn saved(&self, number: i32) -> Option<String> {
        self.engine(number)?
            .save()
            .inspect_err(|error| log::warn!("System4 3D: {error:#}"))
            .ok()
    }
}
