// SPDX-License-Identifier: MPL-2.0
//! The engine on CrySirror's host services, in `adopt` mode.
//!
//! [`MagesVm`] opens the game's archives through the client's storage and gives
//! [`Session`] the host: images go out as uploads and retained layers, sound as encoded
//! audio, movies through the shared media path. Nothing here draws, mixes or decodes
//! video.

use crate::{
    archive::{Archives, Folder, Reader},
    draw::{HEIGHT, WIDTH},
    engine::Engine,
    files::{Mount as Files, Store},
    geometry::vec2,
    host::{Host, MovieState, Playback, Session, Sound},
    input::Buttons,
    mo6tw,
    save::Time,
    sound::channel,
};
use anyhow::{Context, Result, bail};
use crysirror_core::{
    path::{Mount, VfsPath},
    service::{
        AudioParameters, AudioRequest, CivilTimeQuery, CivilTimeState, ClientStorage, EncodedAudio,
        HostServices, InputFrame, MediaPhase, MediaRequest, MediaSourceOptions, PcmBus,
        PreparedAudioChannels, SessionSeedQuery, SessionSeedSource, SessionSeedState,
    },
    state::ClientId,
    vm::{VmAdapter, VmYield},
};
use crysirror_image::ImageSurface;
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::{collections::BTreeSet, sync::Arc};

pub const ENGINE_ID: &str = "mages";
/// The size that the game draws in.
pub const CANVAS: [u32; 2] = [WIDTH as u32, HEIGHT as u32];
/// Layers and uploads of this engine take numbers from here on.
const FIRST: u32 = 0x4d47_0000;
/// Media numbers of the movie players start here.
const MOVIES: u32 = 1;
/// Prefix of every file in the save mount.
const SAVES: &str = "mages";
/// Milliseconds between two looks at the clock on the wall.
const CLOCK_MS: u64 = 1000;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    /// The folder of the archives in the asset mount; empty for its root.
    pub root: String,
}

impl Config {
    pub fn validate(&self) -> Result<()> {
        if !self.root.is_empty() {
            VfsPath::new(Mount::Asset, &self.root).context("MAGES. game folder")?;
        }
        Ok(())
    }
}

/// The game folder in the client's asset mount.
struct Assets {
    storage: Arc<dyn ClientStorage>,
    root: String,
}

impl Folder for Assets {
    fn names(&self) -> Result<Vec<String>> {
        Ok(self.storage.list(Mount::Asset, &self.root)?)
    }

    fn open(&self, path: &str) -> Result<Reader> {
        let path = if self.root.is_empty() {
            path.to_owned()
        } else {
            format!("{}/{path}", self.root)
        };
        let path = VfsPath::new(Mount::Asset, &path)?;
        Ok(self.storage.open_read(&path)?)
    }
}

struct Saves(Arc<dyn ClientStorage>);

impl Saves {
    fn path(name: &str) -> Result<VfsPath> {
        Ok(VfsPath::new(Mount::Save, &format!("{SAVES}/{name}"))?)
    }
}

impl Store for Saves {
    fn load(&self, name: &str) -> Result<Option<Vec<u8>>> {
        match self.0.read(&Self::path(name)?) {
            Ok(data) => Ok(Some(data)),
            Err(crysirror_core::Error::NotFound) => Ok(None),
            Err(error) => Err(error.into()),
        }
    }

    fn save(&mut self, name: &str, data: &[u8]) -> Result<()> {
        Ok(self.0.write_atomic(&Self::path(name)?, data)?)
    }
}

/// The host's side of a session, kept between frames.
struct Output {
    archives: Option<Arc<Archives>>,
    audio: PreparedAudioChannels,
    /// Asset paths of the movies' pictures.
    movies: [Option<String>; 2],
    clock: Option<Box<dyn CivilTimeQuery>>,
    /// When to look at the clock again.
    look: u64,
    /// Sounds and movies that broke off.
    broken: BTreeSet<String>,
}

struct Services<'a> {
    host: &'a mut dyn HostServices,
    client: ClientId,
    output: &'a mut Output,
}

impl Services<'_> {
    fn poll(&mut self) -> Result<()> {
        for failure in self.output.audio.poll(self.host)? {
            // A failed replacement may leave the previous mixer source live.
            self.output.audio.stop(self.host, failure.channel, 0.)?;
            let error = failure.error.unwrap_or_default();
            self.output
                .broken
                .insert(format!("sound channel {}: {error}", failure.channel));
        }
        Ok(())
    }
}

impl Host for Services<'_> {
    fn now_ms(&self) -> u64 {
        self.host.now_ms()
    }

    fn time(&mut self) -> Result<Option<Time>> {
        let now = self.host.now_ms();
        let Some(query) = &mut self.output.clock else {
            if now >= self.output.look {
                self.output.look = now + CLOCK_MS;
                // Without a clock the saves keep the engine's first date.
                self.output.clock = self.host.begin_civil_time(self.client).ok();
            }
            return Ok(None);
        };
        let time = match query.poll()? {
            CivilTimeState::Pending => return Ok(None),
            CivilTimeState::Ready(time) => Some([
                time.year,
                time.month.into(),
                time.day.into(),
                time.hour.into(),
                time.minute.into(),
                time.second.into(),
                time.weekday().unwrap_or_default().into(),
            ]),
            CivilTimeState::Failed(error) => {
                self.output.broken.insert(format!("clock: {error}"));
                None
            }
        };
        self.output.clock = None;
        Ok(time)
    }

    fn upload(&mut self, slot: u32, image: &ImageSurface) -> Result<String> {
        let ImageSurface {
            width,
            height,
            rgba,
        } = image;
        let path = self
            .host
            .upload_rgba(self.client, slot, *width, *height, rgba)?;
        Ok(path.relative().to_owned())
    }

    fn release(&mut self, path: &str) -> Result<()> {
        Ok(self.host.release_image_resource(self.client, path)?)
    }

    fn submit(&mut self, operations: serde_json::Value) -> Result<()> {
        let data = serde_json::to_vec(&operations)?;
        Ok(self.host.submit_engine(self.client, 1, &data)?)
    }

    fn play(&mut self, channel: usize, sound: Sound) -> Result<()> {
        let (loop_start, loop_end) = match sound.repeat {
            Some((from, to)) if sound.looping => (from, Some(to)),
            _ => (0, None),
        };
        let source = EncodedAudio {
            bytes: sound.data.into(),
            frame_limit: None,
        };
        let parameters = AudioParameters {
            gain: sound.gain,
            looping: sound.looping,
            loop_start,
            loop_end,
            bus: match channel {
                channel::SOUND..channel::VOICE => PcmBus::Sfx,
                channel::MUSIC => PcmBus::Music,
                _ => PcmBus::Voice,
            },
            ..Default::default()
        };
        let request = if channel == channel::MUSIC {
            AudioRequest::Play {
                channel: channel as u32,
                source,
                intro: None,
                parameters,
            }
        } else {
            AudioRequest::PlayResident {
                channel: channel as u32,
                source,
                intro: None,
                parameters,
            }
        };
        self.output.audio.begin(self.host, request)?;
        Ok(())
    }

    fn gain(&mut self, channel: usize, gain: f32) -> Result<()> {
        Ok(self
            .output
            .audio
            .gain(self.host, channel as u32, gain, 0.)?)
    }

    fn pause(&mut self, channel: usize, paused: bool) -> Result<()> {
        Ok(self
            .output
            .audio
            .pause(self.host, channel as u32, paused, 0.)?)
    }

    fn stop(&mut self, channel: usize, fade_ms: f32) -> Result<()> {
        self.output.audio.stop(self.host, channel as u32, fade_ms)?;
        Ok(())
    }

    fn playing(&mut self, channel: usize) -> Result<Option<Playback>> {
        if self.output.audio.is_pending(channel as u32) {
            return Ok(Some(Playback {
                pending: true,
                ..Default::default()
            }));
        }
        let info = self.host.audio_info(self.client, channel as u32)?;
        Ok(info.filter(|info| info.source_playing).map(|info| {
            let seconds = |frames: u64| frames as f32 / info.source_rate.max(1) as f32;
            Playback {
                pending: false,
                position: seconds(info.position_frames),
                duration: info.source_frames.map(seconds),
            }
        }))
    }

    fn movie(&mut self, player: usize, id: u32, looping: bool, gain: f32) -> Result<()> {
        let archives = self.output.archives.as_ref().context("game archives")?;
        let reader = archives.reader(Files::Movie, id)?;
        let options = MediaSourceOptions {
            looping,
            audio: true,
            gain,
        };
        let media = MOVIES + player as u32;
        let picture = self
            .host
            .media_reader(self.client, media, reader, options)?;
        self.output.movies[player] = Some(picture.relative().to_owned());
        Ok(())
    }

    fn movie_state(&mut self, player: usize) -> Result<MovieState> {
        let info = self.host.media_info(self.client, MOVIES + player as u32)?;
        if matches!(info.phase, MediaPhase::Loading | MediaPhase::Playing) {
            let picture = info.size.filter(|_| info.published_frames > 0);
            let picture = picture.zip(self.output.movies[player].clone());
            return Ok(MovieState::Playing(
                picture.map(|([w, h], path)| (path, vec2(w as f32, h as f32))),
            ));
        }
        if info.phase == MediaPhase::Failed || info.published_frames == 0 {
            let broken = format!("a movie ended as {:?}", info.phase);
            self.output.broken.insert(broken);
        }
        Ok(MovieState::Ended)
    }

    fn pause_movie(&mut self, player: usize, paused: bool) -> Result<()> {
        let id = MOVIES + player as u32;
        let request = if paused {
            MediaRequest::Pause { id }
        } else {
            MediaRequest::Resume { id }
        };
        self.host.media_request(self.client, request)?;
        Ok(())
    }

    fn stop_movie(&mut self, player: usize) -> Result<()> {
        self.output.movies[player] = None;
        let request = MediaRequest::Remove {
            id: MOVIES + player as u32,
        };
        self.host.media_request(self.client, request)?;
        Ok(())
    }
}

pub struct MagesVm {
    client: ClientId,
    config: Config,
    /// For the scripts' random numbers.
    seed: Option<Box<dyn SessionSeedQuery>>,
    session: Option<Session>,
    output: Output,
    halted: bool,
    logged: BTreeSet<String>,
    error: Option<String>,
}

impl MagesVm {
    /// Nothing is opened before the first step.
    pub fn new(client: ClientId, config: Config) -> Result<Self> {
        config.validate()?;
        Ok(Self {
            client,
            config,
            seed: None,
            session: None,
            output: Output {
                audio: PreparedAudioChannels::new(client),
                archives: None,
                movies: [None, None],
                clock: None,
                look: 0,
                broken: BTreeSet::new(),
            },
            halted: false,
            logged: BTreeSet::new(),
            error: None,
        })
    }

    /// Nothing while the seed is not ready.
    fn boot(&mut self, host: &mut dyn HostServices) -> Result<Option<Session>> {
        if self.seed.is_none() {
            let source = SessionSeedSource::Os { words: 2 };
            self.seed = Some(host.begin_session_seed(self.client, source)?);
        }
        let query = self.seed.as_mut().context("MAGES. seed")?;
        let seed = match query.poll()? {
            SessionSeedState::Pending => return Ok(None),
            SessionSeedState::Ready(seed) => seed.words,
            SessionSeedState::Failed(error) => bail!("MAGES. seed: {error}"),
            SessionSeedState::Cancelled => bail!("MAGES. seed: cancelled"),
        };
        self.seed = None;
        let storage = host.storage(self.client)?;
        let folder = Assets {
            storage: storage.clone(),
            root: self.config.root.clone(),
        };
        let archives = Arc::new(Archives::open(Box::new(folder), self.client)?);
        self.output.archives = Some(archives.clone());
        let seed = seed.iter().fold(0, |seed, word| seed ^ word);
        let known = mo6tw::has_scripts(&archives);
        let mut engine = Engine::new(Box::new(archives), Box::new(Saves(storage)), seed)?;
        if !known {
            engine.note("these are not the scripts of Memories Off 6 ~T-Wave~");
        }
        Ok(Some(Session::new(engine, FIRST)))
    }

    fn run(&mut self, host: &mut dyn HostServices, input: InputFrame) -> Result<VmYield> {
        if self.halted {
            return Ok(VmYield::Halted);
        }
        let mut session = match self.session.take() {
            Some(session) => session,
            None => match self.boot(host)? {
                Some(session) => session,
                None => return Ok(VmYield::WaitForInput),
            },
        };
        let mut services = Services {
            host,
            client: self.client,
            output: &mut self.output,
        };
        let buttons = Buttons {
            down: input.buttons_down,
            pressed: input.buttons_pressed,
            pointer: vec2(input.pointer_x as f32, input.pointer_y as f32),
        };
        let going = services
            .poll()
            .and_then(|()| session.step(&mut services, buttons));
        self.session = Some(session);
        self.log();
        self.halted = !going?;
        Ok(if self.halted {
            VmYield::Halted
        } else {
            VmYield::WaitForInput
        })
    }

    /// What could not be played or was not understood so far.
    pub fn problems(&self) -> impl Iterator<Item = &String> {
        let engine = self.session.iter();
        engine
            .flat_map(|session| &session.engine.problems)
            .chain(&self.output.broken)
    }

    /// Logs each problem once.
    fn log(&mut self) {
        if self.problems().count() == self.logged.len() {
            return;
        }
        let new = self.problems().filter(|new| !self.logged.contains(*new));
        let new: BTreeSet<_> = new.cloned().collect();
        for problem in &new {
            log::warn!("MAGES.: {problem}");
        }
        self.logged.extend(new);
    }
}

impl VmAdapter for MagesVm {
    fn engine_id(&self) -> &'static str {
        ENGINE_ID
    }

    fn snapshot_schema(&self) -> u32 {
        1
    }

    fn step(
        &mut self,
        host: &mut dyn HostServices,
        input: InputFrame,
        _budget: u32,
    ) -> crysirror_core::Result<VmYield> {
        let result = self.run(host, input);
        let result = if matches!(result, Ok(VmYield::Halted) | Err(_)) {
            self.halted = true;
            let cleanup = self.output.audio.shutdown(host);
            result.and_then(|state| {
                cleanup?;
                Ok(state)
            })
        } else {
            result
        };
        result.map_err(|error| {
            let error = format!("{error:#}");
            self.error = Some(error.clone());
            crysirror_core::Error::Io(error)
        })
    }

    fn snapshot(&self) -> crysirror_core::Result<Vec<u8>> {
        Err(crysirror_core::Error::Unsupported(
            "MAGES. framework snapshot",
        ))
    }

    fn restore(&mut self, _: &[u8]) -> crysirror_core::Result<()> {
        Err(crysirror_core::Error::Unsupported(
            "MAGES. framework snapshot",
        ))
    }

    fn diagnostics(&self) -> Vec<u8> {
        let value = json!({
            "adapter": ENGINE_ID,
            "mode": "adopt",
            "profile": "Memories Off 6 ~T-Wave~",
            "problems": self.problems().collect::<Vec<_>>(),
            "error": self.error,
        });
        serde_json::to_vec(&value).unwrap_or_default()
    }
}

#[cfg(feature = "runtime")]
struct Factory;

#[cfg(feature = "runtime")]
impl crysirror_runtime::runtime::VmFactory for Factory {
    fn create(
        &self,
        client: ClientId,
        spec: &crysirror_runtime::model::ClientSpec,
    ) -> Result<Box<dyn VmAdapter>> {
        anyhow::ensure!(
            spec.program.is_empty(),
            "MAGES. runs the game's own scripts, not data VM actions"
        );
        let config = serde_json::from_value(spec.config.clone()).context("MAGES. config")?;
        Ok(Box::new(MagesVm::new(client, config)?))
    }
}

#[cfg(feature = "runtime")]
pub fn register(registry: &mut crysirror_runtime::AdapterRegistry) -> Result<()> {
    registry.register(ENGINE_ID, Arc::new(Factory))
}
