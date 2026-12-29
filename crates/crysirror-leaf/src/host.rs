// SPDX-License-Identifier: MPL-2.0
//! Runs a [`Story`] frame by frame on a host: uploads images, submits layers, plays
//! sound and movies. [`Host`] is what that takes; [`crate::adapter`] provides it with
//! CrySirror's services. Each generation of the engine has a player that is a [`Story`].

use crate::{
    engine::{Request, Tune, VOICES, Voice},
    image::Image,
    layers::{self, Tools, Uploaded},
    player::{Input, Order},
    resources::Sound,
    scene::{Asset, Layer, Paint, Sizes},
    stage::TICKS_PER_SECOND,
};
use anyhow::{Context, Result};
use std::collections::{BTreeMap, BTreeSet};

/// What a sound belongs to, for its volume.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Music = 0,
    Sound = 1,
    Voice = 2,
}

pub const MUSIC: u32 = 0;
/// Music next to the music has the channels after that, up to this one.
const STREAMS: u32 = 3;
/// The first of eight for voices.
pub const VOICE: u32 = 4;
/// The first channel of those that scripts number, and how many there are.
const NUMBERED: u32 = 16;
const NUMBERS: i32 = 32;
/// Channels for sounds that play next to each other.
const FREE: u32 = 64;
const FREE_COUNT: u32 = 8;

pub trait Host {
    /// Milliseconds from any start.
    fn now_ms(&self) -> u64;
    /// The font's ascent at a size.
    fn ascent(&mut self, font: &str, size: f32) -> Result<f32>;
    /// Advance of an outline glyph. Fixed half-width faces need no adjustment.
    fn advance(&mut self, _font: &str, size: f32, _character: char) -> Result<f32> {
        Ok(size / 2.)
    }
    /// Uploads an image under a number of its own and returns its asset path.
    fn upload(&mut self, slot: u32, width: u32, height: u32, rgba: &[u8]) -> Result<String>;
    fn release(&mut self, path: &str) -> Result<()>;
    /// Layer operations as JSON.
    fn submit(&mut self, operations: &[u8]) -> Result<()>;
    /// Replaces what the channel plays.
    fn play(&mut self, channel: u32, kind: Kind, sound: Sound, volume: Volume) -> Result<()>;
    fn gain(&mut self, channel: u32, gain: f32, fade_ms: f32) -> Result<()>;
    fn stop(&mut self, channel: u32, fade_ms: f32) -> Result<()>;
    fn pause(&mut self, channel: u32, paused: bool) -> Result<()>;
    /// Whether the channel has something left to play, held or not.
    fn playing(&mut self, channel: u32) -> Result<bool>;
    /// Starts a movie of the game folder, by its path there.
    fn movie(&mut self, path: &str) -> Result<()>;
    fn movie_playing(&mut self) -> Result<bool>;
    fn stop_movie(&mut self) -> Result<()>;
    /// Starts a silent movie as a picture, under a number of its own, and returns its
    /// asset path. The last picture stays until [`Host::end_film`].
    fn film(&mut self, number: u32, path: &str) -> Result<String>;
    fn film_state(&mut self, number: u32) -> Result<Film>;
    fn end_film(&mut self, number: u32) -> Result<()>;
    /// Start a client-local clock sample and detached thumbnail readback.
    fn begin_slot_capture(&mut self, _size: [u32; 2], _commands: &[u8]) -> Result<SlotCapture> {
        anyhow::bail!("Leaf save thumbnail capture unavailable")
    }
}

/// The two receipts belong to the same save request. Dropping them cancels
/// pending work without changing the live layers or publishing a slot.
pub struct SlotCapture {
    pub client: crysirror_core::state::ClientId,
    pub clock: Box<dyn crysirror_core::service::CivilTimeQuery>,
    pub image: crysirror_core::image_processing::ImageJob,
}

/// Render a story layer list at thumbnail size using the current asset bindings.
pub type CaptureSlot<'a> = &'a mut dyn FnMut([u32; 2], Vec<Layer>) -> Result<SlotCapture>;

/// How far a movie in a layer is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Film {
    /// Whether more pictures are to come.
    pub playing: bool,
    /// Known once there is a picture.
    pub size: Option<[u32; 2]>,
    pub failed: bool,
}

/// What is playing.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Sounding {
    pub music: bool,
    /// Channels of voices that do not repeat.
    pub voices: BTreeSet<i32>,
    /// Channels that scripts number.
    pub sounds: BTreeSet<i32>,
    /// Movies in layers.
    pub movies: BTreeSet<u64>,
}

/// Sound that was looked for, with what the log calls it.
pub type Found = (String, Result<Option<Sound>>);

/// A game on its way, as the host sees it.
pub trait Story {
    /// The size that it draws in.
    fn canvas(&self) -> [f32; 2];
    /// Advances to `now`, in milliseconds from any start, after handling input.
    fn update(&mut self, now: u64, inputs: &[Input]) -> Result<()>;
    fn take_orders(&mut self) -> Vec<Order>;
    /// A movie over the whole screen is over, or could not start.
    fn movie_done(&mut self);
    fn hear(&mut self, playing: Sounding);
    fn skipping(&self) -> bool;
    /// The reader's volume of a [`Kind`], 0 to 1.
    fn gain(&self, kind: Kind) -> f32;
    /// The images of the next [`Story::layers`], but for the letters.
    fn assets(&self) -> Vec<Asset>;
    /// Everything on the screen, from back to front.
    fn layers(&mut self, sizes: Sizes) -> Result<Vec<Layer>>;
    /// Called once the assets of this frame are bound, before retiring any.
    fn prepare_slot(&mut self, _sizes: Sizes, _capture: CaptureSlot) {}
    /// Nothing when a file is not there.
    fn image(&self, asset: &Asset) -> Result<Option<Image>>;
    fn music(&self, piece: i32) -> Found;
    fn sound(&self, sound: i32) -> Found;
    fn voice(&self, voice: Voice) -> Found;
    /// The path of a movie in the game folder.
    fn movie(&self, name: &str) -> Option<String>;
    /// What was left out or is not certain, for the log.
    fn problems(&self) -> Vec<String>;
    /// Where text is typed, if the reader is to type any.
    fn typing(&self) -> Option<[f32; 4]> {
        None
    }
    /// Where it is, for diagnostics.
    fn report(&self) -> serde_json::Value;
}

impl Story for Box<dyn Story> {
    fn canvas(&self) -> [f32; 2] {
        (**self).canvas()
    }

    fn update(&mut self, now: u64, inputs: &[Input]) -> Result<()> {
        (**self).update(now, inputs)
    }

    fn take_orders(&mut self) -> Vec<Order> {
        (**self).take_orders()
    }

    fn movie_done(&mut self) {
        (**self).movie_done();
    }

    fn hear(&mut self, playing: Sounding) {
        (**self).hear(playing);
    }

    fn skipping(&self) -> bool {
        (**self).skipping()
    }

    fn gain(&self, kind: Kind) -> f32 {
        (**self).gain(kind)
    }

    fn assets(&self) -> Vec<Asset> {
        (**self).assets()
    }

    fn layers(&mut self, sizes: Sizes) -> Result<Vec<Layer>> {
        (**self).layers(sizes)
    }

    fn prepare_slot(&mut self, sizes: Sizes, capture: CaptureSlot) {
        (**self).prepare_slot(sizes, capture);
    }

    fn image(&self, asset: &Asset) -> Result<Option<Image>> {
        (**self).image(asset)
    }

    fn music(&self, piece: i32) -> Found {
        (**self).music(piece)
    }

    fn sound(&self, sound: i32) -> Found {
        (**self).sound(sound)
    }

    fn voice(&self, voice: Voice) -> Found {
        (**self).voice(voice)
    }

    fn movie(&self, name: &str) -> Option<String> {
        (**self).movie(name)
    }

    fn problems(&self) -> Vec<String> {
        (**self).problems()
    }

    fn typing(&self) -> Option<[f32; 4]> {
        (**self).typing()
    }

    fn report(&self) -> serde_json::Value {
        (**self).report()
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Volume {
    pub gain: f32,
    pub fade_ms: f32,
    pub looping: bool,
    /// 0 left, 1 right.
    pub pan: f32,
}

/// Neither left nor right.
const MIDDLE: f32 = 0.5;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Frame {
    Running,
    /// The player chose to leave.
    Quit,
}

/// How a script wants a sound: its volume up to 255, and ticks to get there.
#[derive(Clone, Copy)]
struct Level {
    volume: i32,
    fade: u64,
    looping: bool,
}

/// What a channel plays: its kind, and its volume without the reader's setting.
struct Channel {
    kind: Kind,
    gain: f32,
}

pub struct Session<S> {
    pub player: S,
    font: String,
    /// Layers and images take numbers from here on.
    first: u32,
    layers: u32,
    slot: u32,
    uploaded: BTreeMap<Asset, Uploaded>,
    /// Images that are not there, so they are not looked for in every frame.
    lost: BTreeSet<Asset>,
    /// Movies that are shown in layers: their asset paths, and whether they play.
    films: BTreeMap<Asset, (String, bool)>,
    ascent: Option<f32>,
    /// Half-width ASCII outline advances relative to the font size.
    advances: [Option<f32>; 128],
    /// The last operations, to leave out frames that change nothing.
    submitted: Vec<u8>,
    channels: BTreeMap<u32, Channel>,
    piece: Option<i32>,
    next_free: u32,
    /// Where the sound that starts comes from.
    pan: f32,
    /// Channels whose sound repeats.
    repeating: BTreeSet<u32>,
    movie: bool,
    /// Images, sounds and movies that could not be shown or played, for the log.
    pub missing: BTreeSet<String>,
}

fn milliseconds(ticks: u64) -> f32 {
    ticks as f32 * 1000.0 / TICKS_PER_SECOND as f32
}

/// A script's volume, 0 to 255.
fn part(volume: i32) -> f32 {
    volume.clamp(0, 255) as f32 / 255.0
}

fn spoken(channel: i32) -> u32 {
    VOICE + channel.clamp(0, VOICES - 1) as u32
}

fn numbered(channel: i32) -> u32 {
    NUMBERED + channel.clamp(0, NUMBERS - 1) as u32
}

impl<S: Story> Session<S> {
    pub fn new(player: S, font: String, first: u32) -> Self {
        Self {
            player,
            font,
            first,
            layers: 0,
            slot: first,
            uploaded: BTreeMap::new(),
            lost: BTreeSet::new(),
            films: BTreeMap::new(),
            ascent: None,
            advances: [None; 128],
            submitted: Vec::new(),
            channels: BTreeMap::new(),
            piece: None,
            next_free: 0,
            pan: MIDDLE,
            repeating: BTreeSet::new(),
            movie: false,
            missing: BTreeSet::new(),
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
                return Ok(Frame::Running);
            }
            self.movie = false;
            self.player.movie_done();
        }
        self.listen(host)?;
        self.player.update(host.now_ms(), inputs)?;
        for order in self.player.take_orders() {
            if !self.obey(host, order)? {
                return Ok(Frame::Quit);
            }
        }
        self.show(host)?;
        Ok(Frame::Running)
    }

    /// Tells the engine what is playing.
    fn listen(&mut self, host: &mut dyn Host) -> Result<()> {
        let mut playing = BTreeSet::new();
        for channel in self.channels.keys() {
            if host.playing(*channel)? {
                playing.insert(*channel);
            }
        }
        self.channels.retain(|channel, _| playing.contains(channel));
        self.watch(host)?;
        let voices = (0..VOICES).filter(|number| {
            let channel = spoken(*number);
            playing.contains(&channel) && !self.repeating.contains(&channel)
        });
        let numbers = (0..NUMBERS).filter(|number| playing.contains(&numbered(*number)));
        let films = self.films.iter().filter(|(_, (_, playing))| *playing);
        self.player.hear(Sounding {
            music: playing.contains(&MUSIC),
            voices: voices.collect(),
            sounds: numbers.collect(),
            movies: films.filter_map(|(asset, _)| film(asset)).collect(),
        });
        Ok(())
    }

    /// Looks how far the movies in layers are.
    fn watch(&mut self, host: &mut dyn Host) -> Result<()> {
        let mut broken = Vec::new();
        for (asset, (path, playing)) in &mut self.films {
            let state = host.film_state(channel(asset))?;
            *playing = state.playing;
            if let Some(size) = state.size {
                self.uploaded.insert(asset.clone(), (path.clone(), size));
            }
            if state.failed {
                broken.push(asset.clone());
            }
        }
        for asset in broken {
            self.missing.insert(format!("{} broke off", title(&asset)));
        }
        Ok(())
    }

    /// Starts a movie in a layer. It shows once its first picture is there.
    fn start(&mut self, host: &mut dyn Host, asset: &Asset, name: &str) -> Result<()> {
        if self.films.contains_key(asset) {
            return Ok(());
        }
        let Some(path) = self.player.movie(name) else {
            self.missing.insert(title(asset));
            self.lost.insert(asset.clone());
            return Ok(());
        };
        let path = host.film(channel(asset), &path)?;
        self.films.insert(asset.clone(), (path, true));
        Ok(())
    }

    /// False to leave.
    fn obey(&mut self, host: &mut dyn Host, order: Order) -> Result<bool> {
        match order {
            Order::Quit => return Ok(false),
            Order::Silence => {
                self.piece = None;
                for channel in std::mem::take(&mut self.channels).into_keys() {
                    host.stop(channel, 0.0)?;
                }
            }
            Order::Volumes => {
                for (number, channel) in &self.channels {
                    let gain = channel.gain * self.player.gain(channel.kind);
                    host.gain(*number, gain, 0.0)?;
                }
            }
            Order::Play(request) => self.request(host, request)?,
        }
        Ok(true)
    }

    fn request(&mut self, host: &mut dyn Host, request: Request) -> Result<()> {
        match request {
            Request::Music {
                piece,
                volume,
                fade,
                looping,
            } => {
                let on = self.piece == Some(piece) && self.channels.contains_key(&MUSIC);
                if on {
                    return self.gain(host, MUSIC, volume, fade);
                }
                self.piece = Some(piece);
                let level = Level {
                    volume,
                    fade,
                    looping,
                };
                let sound = self.player.music(piece);
                self.play(host, MUSIC, Kind::Music, sound, level)?;
            }
            Request::MusicVolume { volume, fade } => self.gain(host, MUSIC, volume, fade)?,
            Request::MusicPause(paused) => {
                if self.channels.contains_key(&MUSIC) {
                    host.pause(MUSIC, paused)?;
                }
            }
            Request::MusicStop { fade } => {
                self.piece = None;
                self.stop(host, MUSIC, fade)?;
            }
            Request::Stream(stream, tune) => {
                let channel = MUSIC + stream.clamp(1, STREAMS);
                match tune {
                    Tune::Play {
                        piece,
                        volume,
                        fade,
                        looping,
                    } => {
                        let level = Level {
                            volume,
                            fade,
                            looping,
                        };
                        let sound = self.player.music(piece);
                        self.play(host, channel, Kind::Music, sound, level)?;
                    }
                    Tune::Volume { volume, fade } => self.gain(host, channel, volume, fade)?,
                    Tune::Stop { fade } => self.stop(host, channel, fade)?,
                }
            }
            Request::Sound {
                channel,
                sound,
                volume,
                fade,
                looping,
            } => {
                let channel = match channel {
                    Some(channel) => numbered(channel),
                    None => self.free(),
                };
                let sound = self.player.sound(sound);
                let level = Level {
                    volume,
                    fade,
                    looping,
                };
                self.play(host, channel, Kind::Sound, sound, level)?;
            }
            Request::Noise {
                sound,
                volume,
                side,
            } => {
                let channel = self.free();
                let sound = self.player.sound(sound);
                let level = Level {
                    volume,
                    fade: 0,
                    looping: false,
                };
                self.pan = (side.clamp(-100, 100) + 100) as f32 / 200.0;
                self.play(host, channel, Kind::Sound, sound, level)?;
                self.pan = MIDDLE;
            }
            Request::SoundVolume {
                channel,
                volume,
                fade,
            } => self.gain(host, numbered(channel), volume, fade)?,
            Request::SoundStop { channel, fade } => self.stop(host, numbered(channel), fade)?,
            Request::Voice(speech) => {
                let sound = self.player.voice(speech.voice);
                let level = Level {
                    volume: speech.volume,
                    fade: 0,
                    looping: speech.looping,
                };
                let channel = spoken(speech.channel);
                self.play(host, channel, Kind::Voice, sound, level)?;
            }
            Request::VoiceVolume {
                channel,
                volume,
                fade,
            } => self.gain(host, spoken(channel), volume, fade)?,
            Request::VoiceStop { channel, fade } => self.stop(host, spoken(channel), fade)?,
            Request::Movie(name) => match self.player.movie(&name) {
                Some(path) => {
                    host.movie(&path)?;
                    self.movie = true;
                }
                None => {
                    self.missing.insert(format!("movie {name}"));
                    self.player.movie_done();
                }
            },
        }
        Ok(())
    }

    /// The next channel for a sound that nothing stops.
    fn free(&mut self) -> u32 {
        self.next_free = (self.next_free + 1) % FREE_COUNT;
        FREE + self.next_free
    }

    fn play(
        &mut self,
        host: &mut dyn Host,
        channel: u32,
        kind: Kind,
        (name, sound): Found,
        level: Level,
    ) -> Result<()> {
        // A sound that is not there must not end the story.
        let sound = match sound {
            Ok(Some(sound)) => sound,
            Ok(None) => {
                self.missing.insert(name);
                return self.stop(host, channel, 0);
            }
            Err(error) => {
                self.missing.insert(format!("{name}: {error:#}"));
                return self.stop(host, channel, 0);
            }
        };
        let gain = part(level.volume);
        let volume = Volume {
            gain: gain * self.player.gain(kind),
            fade_ms: milliseconds(level.fade),
            looping: level.looping,
            pan: self.pan,
        };
        if level.looping {
            self.repeating.insert(channel);
        } else {
            self.repeating.remove(&channel);
        }
        self.channels.insert(channel, Channel { kind, gain });
        host.play(channel, kind, sound, volume)
    }

    fn gain(&mut self, host: &mut dyn Host, channel: u32, volume: i32, fade: u64) -> Result<()> {
        let Some(on) = self.channels.get_mut(&channel) else {
            return Ok(());
        };
        on.gain = part(volume);
        let gain = on.gain * self.player.gain(on.kind);
        host.gain(channel, gain, milliseconds(fade))
    }

    fn stop(&mut self, host: &mut dyn Host, channel: u32, fade: u64) -> Result<()> {
        if self.channels.remove(&channel).is_some() {
            host.stop(channel, milliseconds(fade))?;
        }
        Ok(())
    }

    /// Loads an image once.
    fn upload(&mut self, host: &mut dyn Host, asset: &Asset) -> Result<()> {
        if self.uploaded.contains_key(asset) || self.lost.contains(asset) {
            return Ok(());
        }
        if let Asset::Movie { name, .. } = asset {
            return self.start(host, asset, name);
        }
        let image = match self.player.image(asset) {
            Ok(Some(image)) => image,
            // What is missing leaves a hole, and the story goes on.
            result => {
                let error = result
                    .err()
                    .map_or(String::new(), |error| format!(": {error:#}"));
                self.missing.insert(format!("{}{error}", title(asset)));
                self.lost.insert(asset.clone());
                return Ok(());
            }
        };
        let path = host.upload(self.slot, image.width, image.height, &image.rgba)?;
        self.slot = self.slot.checked_add(1).unwrap_or(self.first);
        let size = [image.width, image.height];
        self.uploaded.insert(asset.clone(), (path, size));
        Ok(())
    }

    fn show(&mut self, host: &mut dyn Host) -> Result<()> {
        let mut used = self.player.assets();
        for asset in &used {
            self.upload(host, asset)?;
        }
        let size_of = |images: &BTreeMap<Asset, Uploaded>, asset: &Asset| {
            let (_, size) = images.get(asset)?;
            Some(size.map(|size| size as f32))
        };
        let layers = self
            .player
            .layers(&|asset| size_of(&self.uploaded, asset))?;
        for layer in &layers {
            if let Paint::Text(glyphs) = &layer.paint {
                for glyph in glyphs.iter().filter(|g| g.character.is_ascii_graphic()) {
                    let advance = &mut self.advances[glyph.character as usize];
                    if advance.is_none() {
                        let width = host.advance(&self.font, 100., glyph.character)?;
                        anyhow::ensure!(width.is_finite() && width >= 0., "invalid Leaf advance");
                        *advance = Some(width / 100.);
                    }
                }
            }
        }
        let mut cells = BTreeSet::new();
        for letter in layers.iter().flat_map(letters) {
            cells.insert(letter);
        }
        let cells: Vec<_> = cells.into_iter().collect();
        let sheet = Asset::Letters(cells.clone());
        if !cells.is_empty() {
            self.upload(host, &sheet)?;
            used.push(sheet.clone());
        }
        let ascent = match self.ascent {
            Some(ascent) => ascent,
            None => *self.ascent.insert(host.ascent(&self.font, 100.0)? / 100.0),
        };
        let tools = Tools {
            canvas: self.player.canvas(),
            font: &self.font,
            ascent,
            uploaded: &|asset| self.uploaded.get(asset).cloned(),
            letters: self
                .uploaded
                .get(&sheet)
                .map(|uploaded| (uploaded, &cells[..])),
        };
        self.player.prepare_slot(
            &|asset| size_of(&self.uploaded, asset),
            &mut |size, story| {
                let rect = [0., 0., size[0] as f32, size[1] as f32];
                let thumbnail = Layer::new(rect, Paint::Scene(story));
                let (ops, _) = layers::operations(&[thumbnail], self.first, 0, &tools)?;
                host.begin_slot_capture(size, &serde_json::to_vec(&ops["layers"])?)
            },
        );
        let (operations, count) =
            layers::fitted_operations(&layers, self.first, self.layers, &tools, &self.advances)?;
        let operations = serde_json::to_vec(&operations)?;
        if operations != self.submitted {
            host.submit(&operations)?;
            (self.layers, self.submitted) = (count, operations);
        }
        // The new layers no longer show these.
        let unused: Vec<_> = self
            .uploaded
            .keys()
            .filter(|asset| !used.contains(asset))
            .cloned()
            .collect();
        for asset in unused {
            let (path, _) = self.uploaded.remove(&asset).context("Leaf image")?;
            if !self.films.contains_key(&asset) {
                host.release(&path)?;
            }
        }
        let over = self.films.keys().filter(|asset| !used.contains(asset));
        let over: Vec<_> = over.cloned().collect();
        for asset in over {
            self.films.remove(&asset);
            host.end_film(channel(&asset))?;
        }
        self.lost.retain(|asset| used.contains(asset));
        Ok(())
    }
}

/// What the log calls an image.
fn title(asset: &Asset) -> String {
    match asset {
        Asset::Picture { folder, name, .. } => format!("{folder}/{name}"),
        Asset::Pattern { name, .. } => format!("grp/{name}"),
        Asset::Letters(_) => "the font".to_owned(),
        Asset::Flake => "a flake".to_owned(),
        Asset::Wipe(kind) => format!("wipe {kind}"),
        Asset::Grain => "noise".to_owned(),
        Asset::Movie { name, .. } => format!("movie {name}"),
        Asset::Reel { name, .. } => format!("film {name}"),
        Asset::Saved(slot) => format!("the picture of save {slot}"),
    }
}

fn film(asset: &Asset) -> Option<u64> {
    match asset {
        Asset::Movie { number, .. } => Some(*number),
        _ => None,
    }
}

/// The number that a movie in a layer plays under.
fn channel(asset: &Asset) -> u32 {
    (film(asset).unwrap_or(0) % 0x10_0000) as u32
}

/// The cells of all letters in a layer and those inside of it.
fn letters(layer: &Layer) -> Vec<u16> {
    match &layer.paint {
        Paint::Letters(letters) => letters.iter().map(|letter| letter.cell).collect(),
        Paint::Scene(layers) => layers.iter().flat_map(letters).collect(),
        _ => Vec::new(),
    }
}
