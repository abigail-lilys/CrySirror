// SPDX-License-Identifier: MPL-2.0
//! Runs a [`Player`] frame by frame on a host: uploads images, submits layers, plays
//! sound and movies. [`Host`] is what that takes; [`crate::adapter`] provides it with
//! CrySirror's services.

use crate::{
    layers::{self, Uploaded},
    player::{Asset, Draw, FONT, HEIGHT, Input, Library, Player, Request, Source, WIDTH},
    program::ProgramPlayer,
    waf::Sound,
};
use anyhow::{Context, Result};
use serde_json::json;
use std::collections::BTreeMap;

/// Sound channels, in the order other engine crates use.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Channel {
    Music = 0,
    /// Repeating sounds.
    Ambience = 1,
    Sound = 2,
    Voice = 4,
}

pub trait Host {
    /// Milliseconds from any start.
    fn now_ms(&self) -> u64;
    /// The font's ascent at a size.
    fn ascent(&mut self, font: &str, size: f32) -> Result<f32>;
    /// Uploads an image under a number of its own and returns its asset path.
    fn upload(&mut self, slot: u32, width: u32, height: u32, rgba: &[u8]) -> Result<String>;
    fn release(&mut self, path: &str) -> Result<()>;
    /// Layer operations as JSON.
    fn submit(&mut self, operations: &[u8]) -> Result<()>;
    /// Replaces what the channel plays.
    fn play(&mut self, channel: Channel, sound: &Sound, gain: f32, looping: bool) -> Result<()>;
    fn gain(&mut self, channel: Channel, gain: f32) -> Result<()>;
    fn stop(&mut self, channel: Channel) -> Result<()>;
    fn playing(&mut self, channel: Channel) -> Result<bool>;
    /// Starts a movie of the game folder; false when it is not there. The file is an
    /// MPEG-1 program stream whose first byte has to be read as 0.
    fn movie(&mut self, file: &str) -> Result<bool>;
    fn movie_playing(&mut self) -> Result<bool>;
    fn stop_movie(&mut self) -> Result<()>;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Frame {
    /// The scenario wants to go on at once.
    Busy,
    /// Nothing happens before the next input or frame.
    Waiting,
    /// The player chose to leave.
    Quit,
}

pub struct Session<L> {
    pub player: Player<L>,
    pub font: String,
    /// Layers and images take numbers from here on.
    first: u32,
    layers: u32,
    slot: u32,
    uploaded: BTreeMap<Asset, Uploaded>,
    ascent: Option<f32>,
    /// The last operations, to leave out frames that change nothing.
    submitted: Vec<u8>,
    output: Output,
    movie: bool,
    /// Sounds and movies that could not be played, for the log.
    pub missing: Vec<String>,
}

impl<L: Library> Session<L> {
    pub fn new(player: Player<L>, font: String, first: u32) -> Self {
        Self {
            player,
            font,
            first,
            layers: 0,
            slot: first,
            uploaded: BTreeMap::new(),
            ascent: None,
            submitted: Vec::new(),
            output: Output::default(),
            movie: false,
            missing: Vec::new(),
        }
    }

    pub fn frame(&mut self, host: &mut dyn Host, mut inputs: &[Input]) -> Result<Frame> {
        if self.movie {
            // A click ends a movie, and nothing else.
            let end = inputs
                .iter()
                .any(|input| matches!(input, Input::Confirm | Input::Click(_) | Input::Cancel));
            if end {
                host.stop_movie()?;
                inputs = &[];
            } else if host.movie_playing()? {
                return Ok(Frame::Waiting);
            }
            self.movie = false;
            self.player.movie_done();
        }
        self.player.voice_playing = host.playing(Channel::Voice)?;
        self.player.machine.playing[0] = host.playing(Channel::Sound)?;
        self.player.machine.playing[1] = self.player.voice_playing;
        self.player.update(host.now_ms(), inputs)?;
        for request in self.player.take_requests() {
            let go_on = self.request(host, request)?;
            self.missing.append(&mut self.output.missing);
            if !go_on {
                return Ok(Frame::Quit);
            }
        }
        self.show(host)?;
        Ok(if self.player.busy() {
            Frame::Busy
        } else {
            Frame::Waiting
        })
    }

    /// False to leave.
    fn request(&mut self, host: &mut dyn Host, request: Request) -> Result<bool> {
        match self.output.request(host, &self.player.library, request)? {
            Handled::Done => {}
            Handled::Movie(started) => {
                self.movie = started;
                if !started {
                    self.player.movie_done();
                }
            }
            Handled::Quit => return Ok(false),
        }
        Ok(true)
    }

    fn show(&mut self, host: &mut dyn Host) -> Result<()> {
        let layers = self.player.layers();
        let mut used = Vec::new();
        for draw in layers.iter().flat_map(|layer| &layer.draws) {
            let Draw::Image { asset, .. } = draw else {
                continue;
            };
            used.push(asset);
            if self.uploaded.contains_key(asset) {
                continue;
            }
            let image = self.player.image(asset).context("KID image")?;
            let path = host.upload(self.slot, image.width, image.height, &image.rgba)?;
            self.slot = self.slot.checked_add(1).unwrap_or(self.first);
            let size = [image.width, image.height];
            self.uploaded.insert(asset.clone(), (path, size));
        }
        let ascent = match self.ascent {
            Some(ascent) => ascent,
            None => *self.ascent.insert(host.ascent(&self.font, FONT)?),
        };
        let uploaded = |asset: &Asset| self.uploaded.get(asset).cloned().context("KID image");
        let (operations, count) = layers::operations(
            &layers,
            self.first,
            self.layers,
            &self.font,
            ascent,
            &uploaded,
        )?;
        let operations = serde_json::to_vec(&operations)?;
        if operations != self.submitted {
            host.submit(&operations)?;
            (self.layers, self.submitted) = (count, operations);
        }
        // The new layers no longer show these.
        let mut unused = Vec::new();
        self.uploaded.retain(|asset, (path, _)| {
            let keep = used.contains(&asset);
            if !keep {
                unused.push(std::mem::take(path));
            }
            keep
        });
        unused.iter().try_for_each(|path| host.release(path))
    }
}

/// What a request came to.
enum Handled {
    Done,
    /// Whether the movie started.
    Movie(bool),
    Quit,
}

/// Sound and movie requests on a host.
#[derive(Default)]
struct Output {
    track: Option<i32>,
    missing: Vec<String>,
}

impl Output {
    fn request(
        &mut self,
        host: &mut dyn Host,
        library: &impl Library,
        request: Request,
    ) -> Result<Handled> {
        match request {
            Request::Music { track, gain } if self.track == Some(track) => {
                host.gain(Channel::Music, gain)?;
            }
            Request::Music { track, gain } => {
                self.track = Some(track);
                self.play(
                    host,
                    library,
                    Channel::Music,
                    Source::Music(track),
                    gain,
                    true,
                )?;
            }
            Request::StopMusic => {
                self.track = None;
                host.stop(Channel::Music)?;
            }
            Request::Sound {
                name,
                gain,
                looping,
            } => {
                let channel = if looping {
                    Channel::Ambience
                } else {
                    Channel::Sound
                };
                self.play(host, library, channel, Source::Sound(name), gain, looping)?;
            }
            Request::StopSound => {
                host.stop(Channel::Sound)?;
                host.stop(Channel::Ambience)?;
            }
            Request::Voice { name, gain } => {
                self.play(
                    host,
                    library,
                    Channel::Voice,
                    Source::Voice(name),
                    gain,
                    false,
                )?;
            }
            Request::StopVoice => host.stop(Channel::Voice)?,
            Request::Movie(name) => {
                let started = match library.movie(&name)? {
                    Some(file) => host.movie(&file)?,
                    None => false,
                };
                if !started {
                    self.missing.push(format!("movie {name}"));
                }
                return Ok(Handled::Movie(started));
            }
            Request::MovieClose => host.stop_movie()?,
            Request::Quit => return Ok(Handled::Quit),
        }
        Ok(Handled::Done)
    }

    fn play(
        &mut self,
        host: &mut dyn Host,
        library: &impl Library,
        channel: Channel,
        source: Source,
        gain: f32,
        looping: bool,
    ) -> Result<()> {
        // A sound that is not there must not end the story.
        match library.sound(&source) {
            Ok(Some(sound)) => host.play(channel, &sound, gain, looping),
            Ok(None) => {
                self.missing.push(format!("{source:?}"));
                host.stop(channel)
            }
            Err(error) => {
                self.missing.push(format!("{source:?}: {error:#}"));
                host.stop(channel)
            }
        }
    }
}

/// Runs a [`ProgramPlayer`] frame by frame: its screen goes out as one uploaded
/// picture in one layer, sound and movies as [`Session`] plays them.
pub struct ProgramSession<L> {
    pub player: ProgramPlayer<L>,
    /// The layer and the two upload numbers that take turns.
    first: u32,
    shown: Option<(u32, String)>,
    pub(crate) font: String,
    overlays: u32,
    output: Output,
    movie: bool,
    pub missing: Vec<String>,
}

impl<L: Library> ProgramSession<L> {
    pub fn new(player: ProgramPlayer<L>, first: u32) -> Self {
        Self {
            player,
            first,
            shown: None,
            font: "default".into(),
            overlays: 0,
            output: Output::default(),
            movie: false,
            missing: Vec::new(),
        }
    }

    /// `keys` are the held buttons in the program's bits, `mouse` the pointer.
    pub fn frame(
        &mut self,
        host: &mut dyn Host,
        keys: u32,
        mouse: Option<[i32; 2]>,
    ) -> Result<Frame> {
        if self.movie {
            // Which buttons end a movie belongs to the program's movie routines, which
            // are not ported; the confirm and cancel bits end it, as in [`Session`].
            if keys & 0x330 != 0 {
                host.stop_movie()?;
            } else if host.movie_playing()? {
                return Ok(Frame::Waiting);
            }
            self.movie = false;
            self.player.movie_done();
        }
        self.player.machine.playing = [
            host.playing(Channel::Sound)?,
            host.playing(Channel::Voice)?,
            host.playing(Channel::Music)?,
        ];
        self.player.update(host.now_ms(), keys, mouse)?;
        for request in self.player.take_requests() {
            let handled = self.output.request(host, &self.player.library, request)?;
            self.missing.append(&mut self.output.missing);
            match handled {
                Handled::Done => {}
                Handled::Movie(started) => {
                    self.movie = started;
                    if !started {
                        self.player.movie_done();
                    }
                }
                Handled::Quit => return Ok(Frame::Quit),
            }
        }
        if let Some(rgba) = self.player.take_picture() {
            self.show(host, &rgba)?;
        }
        Ok(Frame::Waiting)
    }

    fn show(&mut self, host: &mut dyn Host, rgba: &[u8]) -> Result<()> {
        let slot = match &self.shown {
            Some((slot, _)) if *slot == self.first + 1 => self.first + 2,
            _ => self.first + 1,
        };
        let path = host.upload(slot, WIDTH as u32, HEIGHT as u32, rgba)?;
        let draws = self.player.overlays();
        let ascent = if draws.is_empty() {
            0.
        } else {
            host.ascent(&self.font, FONT)?
        };
        let (mut layer, count) = layers::operations(
            &draws,
            self.first + 1,
            self.overlays,
            &self.font,
            ascent,
            &|_| anyhow::bail!("unexpected KID overlay image"),
        )?;
        layer["layers"]
            .as_array_mut()
            .context("KID frame layers")?
            .insert(
                0,
                json!({"op":"put","layer":{
                    "id":self.first,"rect":[0,0,WIDTH,HEIGHT],"order":[-1,0],
                    "paint":{"kind":"image","asset":path}
                }}),
            );
        host.submit(&serde_json::to_vec(&layer)?)?;
        self.overlays = count;
        if let Some((_, old)) = self.shown.replace((slot, path)) {
            host.release(&old)?;
        }
        Ok(())
    }
}
