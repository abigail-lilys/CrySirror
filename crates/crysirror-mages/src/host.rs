// SPDX-License-Identifier: MPL-2.0
//! Runs an [`Engine`] on a host: pictures, layers, sound and movies. [`Host`] is what
//! that takes; [`crate::adapter`] provides it with CrySirror's services.

use crate::{
    adx,
    draw::{Draw, Texture},
    engine::Engine,
    files::Mount,
    geometry::vec2,
    input::Buttons,
    layers::{Layers, Uploaded},
    movie, picture,
    save::Time,
    scene::character::Layout,
    sound::{self, channel},
};
use anyhow::{Context, Result};
use crysirror_image::ImageSurface;

/// Scripts run this often a second.
const RATE: u64 = 60;
/// Frames to catch up at most after a pause; the rest is lost time.
const MOST_FRAMES: u64 = 4;
/// Bytes of pictures that stay uploaded without being on the screen.
const SPARE: usize = 128 << 20;
/// Characters whose tiles stay decoded, for their next face.
const SHEETS: usize = 3;

/// A sound for the host to play.
pub struct Sound {
    /// An encoded file.
    pub data: Vec<u8>,
    pub gain: f32,
    pub looping: bool,
    /// First frame and end of what repeats, if not all.
    pub repeat: Option<(u64, u64)>,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Playback {
    /// The decoder has not yet published this source. An active stream
    /// can have an unknown duration without being pending.
    pub pending: bool,
    /// Seconds.
    pub position: f32,
    pub duration: Option<f32>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum MovieState {
    /// Runs, with its picture once there is one.
    Playing(Option<Uploaded>),
    Ended,
}

pub trait Host {
    /// Milliseconds from any start.
    fn now_ms(&self) -> u64;
    /// The clock on the wall, when a new reading has come.
    fn time(&mut self) -> Result<Option<Time>>;
    /// Uploads an image under a number of its own and returns its asset path.
    fn upload(&mut self, slot: u32, image: &ImageSurface) -> Result<String>;
    fn release(&mut self, path: &str) -> Result<()>;
    /// Layer operations.
    fn submit(&mut self, operations: serde_json::Value) -> Result<()>;
    /// Replaces what the channel plays.
    fn play(&mut self, channel: usize, sound: Sound) -> Result<()>;
    fn gain(&mut self, channel: usize, gain: f32) -> Result<()>;
    fn pause(&mut self, channel: usize, paused: bool) -> Result<()>;
    fn stop(&mut self, channel: usize, fade_ms: f32) -> Result<()>;
    /// `None` once a sound has ended.
    fn playing(&mut self, channel: usize) -> Result<Option<Playback>>;
    /// Starts a movie file.
    fn movie(&mut self, player: usize, id: u32, looping: bool, gain: f32) -> Result<()>;
    fn movie_state(&mut self, player: usize) -> Result<MovieState>;
    fn pause_movie(&mut self, player: usize, paused: bool) -> Result<()>;
    fn stop_movie(&mut self, player: usize) -> Result<()>;
}

struct Picture {
    texture: Texture,
    /// Nothing if the file is damaged or missing.
    uploaded: Option<Uploaded>,
    bytes: usize,
    used: u64,
}

pub struct Session {
    pub engine: Engine,
    /// Layers and images take numbers from here on.
    first: u32,
    slot: u32,
    pictures: Vec<Picture>,
    sheets: Vec<(u32, Layout, ImageSurface)>,
    layers: Layers,
    /// When the first frame ran, and how many have since.
    start: Option<u64>,
    frames: u64,
    /// Buttons pressed since the last frame.
    pressed: u64,
    gains: [f32; channel::COUNT],
    movies: [Option<MovieState>; 2],
}

impl Session {
    pub fn new(engine: Engine, first: u32) -> Self {
        Self {
            engine,
            first,
            slot: first,
            pictures: Vec::new(),
            sheets: Vec::new(),
            layers: Layers::default(),
            start: None,
            frames: 0,
            pressed: 0,
            gains: [0.0; channel::COUNT],
            movies: [None, None],
        }
    }

    /// Runs the frames that are due. False when the game wants to end.
    pub fn step(&mut self, host: &mut dyn Host, mut buttons: Buttons) -> Result<bool> {
        let now = host.now_ms();
        let start = *self.start.get_or_insert(now);
        let due = now.saturating_sub(start) * RATE / 1000 + 1;
        self.pressed |= buttons.pressed;
        if due <= self.frames {
            return Ok(true);
        }
        self.frames = self.frames.max(due - (due - self.frames).min(MOST_FRAMES));
        if let Some(time) = host.time()? {
            self.engine.now = time;
        }
        let mut canvas = None;
        while self.frames < due && !self.engine.quit {
            self.frames += 1;
            self.listen(host)?;
            buttons.pressed = std::mem::take(&mut self.pressed);
            canvas = Some(self.engine.update(buttons)?);
            self.sounds(host)?;
            self.movies(host)?;
        }
        if let Some(canvas) = canvas {
            self.show(host, &canvas.draws)?;
        }
        Ok(!self.engine.quit)
    }

    /// Tells the engine what has ended and how far the rest is.
    fn listen(&mut self, host: &mut dyn Host) -> Result<()> {
        for channel in 0..channel::COUNT {
            let Some(playing) = &mut self.engine.sounds.playing[channel] else {
                continue;
            };
            match host.playing(channel)? {
                Some(playback) => {
                    playing.pending = playback.pending;
                    playing.position = playback.position;
                    playing.duration = playback.duration;
                }
                None => self.engine.sounds.playing[channel] = None,
            }
        }
        for player in 0..self.movies.len() {
            if matches!(self.movies[player], Some(MovieState::Playing(_))) {
                let state = host.movie_state(player)?;
                if state == MovieState::Ended {
                    host.stop_movie(player)?;
                    self.engine.movie_ended(player);
                }
                self.movies[player] = Some(state);
            }
        }
        Ok(())
    }

    fn sounds(&mut self, host: &mut dyn Host) -> Result<()> {
        // The VM already holds the last play on each channel. An earlier
        // decode error in this batch must not erase its replacement.
        let mut failed = [false; channel::COUNT];
        for request in std::mem::take(&mut self.engine.sounds.requests) {
            match request {
                sound::Request::Play {
                    channel,
                    mount,
                    id,
                    looping,
                } => failed[channel] = !self.play(host, channel, (mount, id), looping)?,
                sound::Request::Stop { channel, fade_ms } => host.stop(channel, fade_ms)?,
                sound::Request::Pause { channel, paused } => {
                    if !failed[channel] {
                        host.pause(channel, paused)?;
                    }
                }
            }
        }
        for (channel, failed) in failed.into_iter().enumerate() {
            if failed {
                self.engine.sounds.playing[channel] = None;
                continue;
            }
            let gain = self.engine.gain(channel);
            if self.gains[channel] != gain
                && self.engine.sounds.playing[channel].is_some_and(|p| !p.stopping)
            {
                self.gains[channel] = gain;
                host.gain(channel, gain)?;
            }
        }
        Ok(())
    }

    fn play(
        &mut self,
        host: &mut dyn Host,
        channel: usize,
        (mount, id): (Mount, u32),
        looping: bool,
    ) -> Result<bool> {
        let gain = self.engine.gain(channel);
        let load = || -> Result<Sound> {
            let data = self.engine.files.read(mount, id)?;
            let repeat = if adx::is(&data) {
                adx::loop_points(&data)?
            } else {
                None
            };
            Ok(Sound {
                data,
                gain,
                looping,
                repeat,
            })
        };
        match load() {
            Ok(sound) => {
                self.gains[channel] = gain;
                host.play(channel, sound)?;
                Ok(true)
            }
            Err(error) => {
                self.engine.note(format!("{error:#}"));
                host.stop(channel, 0.0)?;
                Ok(false)
            }
        }
    }

    fn movies(&mut self, host: &mut dyn Host) -> Result<()> {
        for request in std::mem::take(&mut self.engine.movies.requests) {
            match request {
                movie::Request::Play {
                    player,
                    id,
                    looping,
                } => {
                    if self.movies[player].take().is_some() {
                        host.stop_movie(player)?;
                    }
                    let gain = self.engine.config.movie;
                    match host.movie(player, id, looping, gain) {
                        Ok(()) => self.movies[player] = Some(MovieState::Playing(None)),
                        Err(error) => {
                            self.engine.note(format!("movie {id}: {error:#}"));
                            self.engine.movie_ended(player);
                        }
                    }
                }
                movie::Request::Pause { player, paused } => {
                    if let Some(MovieState::Playing(_)) = self.movies[player] {
                        host.pause_movie(player, paused)?;
                    }
                }
                movie::Request::Stop { player } => {
                    if let Some(MovieState::Playing(_)) = self.movies[player].take() {
                        host.stop_movie(player)?;
                    }
                }
            }
        }
        Ok(())
    }

    fn show(&mut self, host: &mut dyn Host, draws: &[Draw]) -> Result<()> {
        self.prepare(host, draws)?;
        let (pictures, movies) = (&self.pictures, &self.movies);
        let find = |texture: &Texture| match texture {
            Texture::Movie(player) => match &movies[*player] {
                Some(MovieState::Playing(uploaded)) => uploaded.clone(),
                _ => None,
            },
            _ => pictures
                .iter()
                .find(|picture| picture.texture == *texture)
                .and_then(|picture| picture.uploaded.clone()),
        };
        if let Some(operations) = self.layers.update(draws, self.first, &find)? {
            host.submit(operations)?;
        }
        self.clean_up(host)
    }

    /// Uploads what a frame needs.
    fn prepare(&mut self, host: &mut dyn Host, draws: &[Draw]) -> Result<()> {
        for draw in draws {
            let mask = draw.mask.as_ref().map(|mask| &mask.texture);
            for texture in draw.texture().into_iter().chain(mask) {
                match texture {
                    Texture::Movie(_) => {}
                    Texture::Screen(draws) | Texture::Bent(draws, _) => {
                        self.prepare(host, draws)?
                    }
                    texture => self.upload(host, texture)?,
                }
            }
        }
        Ok(())
    }

    fn upload(&mut self, host: &mut dyn Host, texture: &Texture) -> Result<()> {
        let known = self.pictures.iter_mut();
        if let Some(picture) = known
            .into_iter()
            .find(|picture| picture.texture == *texture)
        {
            picture.used = self.frames;
            return Ok(());
        }
        let (uploaded, bytes) = match self.image(texture) {
            Ok(image) => {
                let path = host.upload(self.slot, &image)?;
                self.slot = self.slot.checked_add(1).unwrap_or(self.first);
                let size = vec2(image.width as f32, image.height as f32);
                (Some((path, size)), image.rgba.len())
            }
            Err(error) => {
                self.engine.note(format!("{error:#}"));
                (None, 0)
            }
        };
        self.pictures.push(Picture {
            texture: texture.clone(),
            uploaded,
            bytes,
            used: self.frames,
        });
        Ok(())
    }

    fn image(&mut self, texture: &Texture) -> Result<ImageSurface> {
        let load = |mount, id: u32| {
            let data = self.engine.files.read(mount, id)?;
            picture::decode(&data).with_context(|| format!("{mount:?} file {id}"))
        };
        match *texture {
            Texture::System(id) => load(Mount::System, id),
            Texture::Background(id) => load(Mount::Background, id),
            Texture::Mask(id) => Ok(picture::mask(load(Mount::Mask, id)?)),
            Texture::Alpha(id) => Ok(picture::mask(load(Mount::System, id)?)),
            Texture::Opaque(id) => {
                let mut image = load(Mount::System, id)?;
                for pixel in image.rgba.as_chunks_mut::<4>().0 {
                    pixel[3] = 255;
                }
                Ok(image)
            }
            Texture::Character { file, state } => {
                if !self.sheets.iter().any(|(id, ..)| *id == file) {
                    let layout = self
                        .engine
                        .files
                        .read(Mount::Character, file.saturating_add(1))?;
                    let sheet = (file, Layout::read(&layout)?, load(Mount::Character, file)?);
                    self.sheets.truncate(SHEETS - 1);
                    self.sheets.insert(0, sheet);
                }
                let mut sheets = self.sheets.iter();
                let (_, layout, sheet) = sheets
                    .find(|(id, ..)| *id == file)
                    .context("character sheet")?;
                layout
                    .compose(sheet, state)
                    .with_context(|| format!("state {state:#x} of character {file}"))
            }
            Texture::Movie(_) | Texture::Screen(_) | Texture::Bent(..) => {
                anyhow::bail!("not a file")
            }
        }
    }

    /// Releases the pictures that were not shown for the longest time.
    fn clean_up(&mut self, host: &mut dyn Host) -> Result<()> {
        let now = self.frames;
        let spare = |picture: &&Picture| picture.used != now;
        let mut bytes: usize = self.pictures.iter().filter(spare).map(|p| p.bytes).sum();
        while bytes > SPARE {
            let pictures = self.pictures.iter().enumerate();
            let oldest = pictures.min_by_key(|(_, picture)| picture.used);
            let Some((index, _)) = oldest else {
                break;
            };
            let picture = self.pictures.swap_remove(index);
            bytes -= picture.bytes;
            if let Some((path, _)) = picture.uploaded {
                host.release(&path)?;
            }
        }
        Ok(())
    }
}
