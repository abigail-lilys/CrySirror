// SPDX-License-Identifier: MPL-2.0
//! The engine on CrySirror's host services, in `adopt` mode.
//!
//! [`KidVm`] opens the game's archives through the client's storage and gives
//! [`Session`] the host: images go out as uploads and retained layers, sound as resident
//! audio, movies through the shared media path. Nothing here draws, mixes or decodes
//! video.

use crate::{
    host::{Channel, Frame, Host, ProgramSession, Session},
    player::{HEIGHT, Input, Player, Store, WIDTH},
    program::ProgramPlayer,
    resources::{Files, Game},
    text::Encoding,
    waf::Sound,
};
use anyhow::{Context, Result, bail, ensure};
use crysirror_core::{
    path::{Mount, VfsPath},
    service::{
        AssetReader, AudioParameters, AudioPreparePhase, AudioRequest, ClientStorage, EncodedAudio,
        HostServices, InputFrame, MediaPhase, MediaRequest, MediaSourceOptions, PcmBus,
        SessionSeedQuery, SessionSeedSource, SessionSeedState, buttons as key,
    },
    state::ClientId,
    vm::{VmAdapter, VmYield},
};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::{
    collections::{BTreeSet, HashMap},
    sync::Arc,
};

pub const ENGINE_ID: &str = "kid";
/// The size that the PC games draw in.
pub const CANVAS: [u32; 2] = [WIDTH as u32, HEIGHT as u32];
/// Layers and uploads of this engine take numbers from here on.
const FIRST: u32 = 0x4b49_0000;
/// Black behind a movie, and the movie.
const MOVIE_LAYERS: [u32; 2] = [FIRST - 2, FIRST - 1];
const MOVIE: u32 = 1;
/// Prefix of every file in the save mount.
const SAVES: &str = "kid";

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    /// The folder of the archives in the asset mount; empty for its root.
    pub root: String,
    /// Font alias of the host.
    pub font: String,
    /// `sjis`, `western` for the English releases, `gbk` or `big5`.
    #[serde(default)]
    pub encoding: Encoding,
    /// Goes on past instructions of unknown meaning, and logs each kind once.
    #[serde(default)]
    pub lenient: bool,
    /// Runs the program's own presentation ([`ProgramPlayer`]) for games whose program
    /// routines are read (*Ever17*). The environment variable `CRYSIRROR_KID_NATIVE=1`
    /// turns it on as well, while it does not yet cover the whole game.
    #[serde(default)]
    pub native: bool,
}

impl Config {
    pub fn validate(&self) -> Result<()> {
        if !self.root.is_empty() {
            VfsPath::new(Mount::Asset, &self.root).context("KID game folder")?;
        }
        ensure!(!self.font.is_empty(), "KID font alias");
        Ok(())
    }
}

fn join(parts: &[&str]) -> String {
    let parts = parts.iter().filter(|part| !part.is_empty());
    parts.copied().collect::<Vec<_>>().join("/")
}

/// The game's folder and the folders directly in it. Archives are read in parts.
#[derive(Clone)]
struct Assets(Arc<HashMap<String, Arc<dyn AssetReader>>>);

impl Assets {
    fn open(storage: &dyn ClientStorage, root: &str) -> Result<Self> {
        let list = |folder: &str| storage.list(Mount::Asset, &join(&[root, folder]));
        let names = list("").context("KID game folder")?;
        let mut readers = HashMap::new();
        let mut open = |folder: &str, name: &str| -> Result<()> {
            let path = VfsPath::new(Mount::Asset, &join(&[root, folder, name]))?;
            let reader = storage.open_read(&path).with_context(|| name.to_owned())?;
            readers.insert(join(&[folder, name]).to_ascii_lowercase(), reader);
            Ok(())
        };
        for name in &names {
            let lower = name.to_ascii_lowercase();
            if lower.ends_with(".dat") || lower == "ever17pc.exe" {
                open("", name)?;
            } else if lower == "append" {
                for entry in list(name)? {
                    if entry.to_ascii_lowercase().ends_with(".snr") {
                        open(name, &entry)?;
                    } else if !entry.contains('.') {
                        let folder = join(&[name, &entry]);
                        if let Ok(parts) = list(&folder) {
                            for file in parts {
                                if file.to_ascii_lowercase().ends_with(".snr") {
                                    open(&folder, &file)?;
                                }
                            }
                        }
                    }
                }
            } else if matches!(lower.as_str(), "movie" | "cdda") {
                for file in list(name)? {
                    if [".e17", ".avi", ".pcm"]
                        .iter()
                        .any(|ext| file.to_ascii_lowercase().ends_with(ext))
                    {
                        open(name, &file)?;
                    }
                }
            }
        }
        Ok(Self(Arc::new(readers)))
    }

    fn reader(&self, name: &str) -> Option<&Arc<dyn AssetReader>> {
        self.0.get(&name.to_ascii_lowercase())
    }
}

impl Files for Assets {
    fn append_files(&self) -> Vec<String> {
        self.0
            .keys()
            .filter(|s| s.starts_with("append/") && s.ends_with(".snr"))
            .cloned()
            .collect()
    }
    fn size(&self, name: &str) -> Result<Option<u64>> {
        let reader = self.reader(name);
        Ok(reader.map(|reader| reader.len()).transpose()?)
    }

    fn read(&self, name: &str, offset: u64, length: usize) -> Result<Vec<u8>> {
        let reader = self
            .reader(name)
            .with_context(|| format!("{name} is missing"))?;
        let end = offset.checked_add(length as u64);
        ensure!(
            end.is_some_and(|end| reader.len().is_ok_and(|size| end <= size)),
            "{name} is cut off"
        );
        let mut data = vec![0; length];
        let mut done = 0;
        while done < length {
            let count = reader.read_at(offset + done as u64, &mut data[done..])?;
            ensure!(count > 0, "{name} is cut off");
            done += count;
        }
        Ok(data)
    }
}

/// A movie file with the first byte that an MPEG program stream has.
struct Movie(Arc<dyn AssetReader>);

impl AssetReader for Movie {
    fn len(&self) -> crysirror_core::Result<u64> {
        self.0.len()
    }

    fn read_at(&self, offset: u64, output: &mut [u8]) -> crysirror_core::Result<usize> {
        let count = self.0.read_at(offset, output)?;
        if offset == 0 && count > 0 {
            output[0] = 0;
        }
        Ok(count)
    }
}

struct Saves(Arc<dyn ClientStorage>);

impl Store for Saves {
    fn read(&self, name: &str) -> Result<Option<Vec<u8>>> {
        let path = VfsPath::new(Mount::Save, &join(&[SAVES, name]))?;
        match self.0.read(&path) {
            Ok(data) => Ok(Some(data)),
            Err(crysirror_core::Error::NotFound) => Ok(None),
            Err(error) => Err(error.into()),
        }
    }

    fn write(&self, name: &str, data: &[u8]) -> Result<()> {
        let path = VfsPath::new(Mount::Save, &join(&[SAVES, name]))?;
        Ok(self.0.write_atomic(&path, data)?)
    }
}

/// The host's side of a session, kept between frames.
#[derive(Default)]
struct Output {
    assets: Option<Assets>,
    /// Sounds that are still being prepared, one per channel at most.
    pending: Vec<(Channel, u64)>,
    /// The picture of the running movie, and whether its layers are up.
    movie: Option<(String, bool)>,
    /// Movies that broke off.
    broken: Vec<String>,
}

struct Services<'a> {
    host: &'a mut dyn HostServices,
    client: ClientId,
    output: &'a mut Output,
}

impl Services<'_> {
    fn poll(&mut self) -> Result<()> {
        for (channel, ticket) in std::mem::take(&mut self.output.pending) {
            let preparation = self.host.audio_preparation(self.client, ticket)?;
            match preparation.phase {
                AudioPreparePhase::Pending => self.output.pending.push((channel, ticket)),
                AudioPreparePhase::Ready => self.host.release_audio(self.client, ticket)?,
                AudioPreparePhase::Failed => {
                    self.host.release_audio(self.client, ticket)?;
                    bail!("KID {channel:?}: {}", preparation.error.unwrap_or_default())
                }
            }
        }
        Ok(())
    }

    /// Gives up a sound that the channel no longer waits for.
    fn supersede(&mut self, channel: Channel) -> Result<()> {
        let pending = &mut self.output.pending;
        if let Some(at) = pending.iter().position(|(other, _)| *other == channel) {
            let (_, ticket) = pending.swap_remove(at);
            self.host.release_audio(self.client, ticket)?;
        }
        Ok(())
    }

    fn layers(&mut self, operations: serde_json::Value) -> Result<()> {
        let data = serde_json::to_vec(&json!({"layers": operations}))?;
        Ok(self.host.submit_engine(self.client, 1, &data)?)
    }
}

impl Host for Services<'_> {
    fn now_ms(&self) -> u64 {
        self.host.now_ms()
    }

    fn ascent(&mut self, font: &str, size: f32) -> Result<f32> {
        let metrics = self.host.text_measurement(self.client)?;
        Ok(metrics.measure_simple(font, size, " ")?.ascent)
    }

    fn upload(&mut self, slot: u32, width: u32, height: u32, rgba: &[u8]) -> Result<String> {
        let path = self
            .host
            .upload_rgba(self.client, slot, width, height, rgba)?;
        Ok(path.relative().to_owned())
    }

    fn release(&mut self, path: &str) -> Result<()> {
        Ok(self.host.release_image_resource(self.client, path)?)
    }

    fn submit(&mut self, operations: &[u8]) -> Result<()> {
        Ok(self.host.submit_engine(self.client, 1, operations)?)
    }

    fn play(&mut self, channel: Channel, sound: &Sound, gain: f32, looping: bool) -> Result<()> {
        self.supersede(channel)?;
        let request = AudioRequest::PlayResident {
            channel: channel as u32,
            source: EncodedAudio {
                bytes: sound.wav()?.into(),
                frame_limit: None,
            },
            intro: None,
            parameters: AudioParameters {
                gain,
                looping,
                bus: match channel {
                    Channel::Music => PcmBus::Music,
                    Channel::Ambience => PcmBus::Ambient,
                    Channel::Sound => PcmBus::Sfx,
                    Channel::Voice => PcmBus::Voice,
                },
                ..Default::default()
            },
        };
        let ticket = self.host.begin_audio(self.client, request)?;
        self.output.pending.push((channel, ticket));
        Ok(())
    }

    fn gain(&mut self, channel: Channel, gain: f32) -> Result<()> {
        let request = AudioRequest::SetGain {
            channel: channel as u32,
            gain,
            fade_ms: 0.0,
        };
        Ok(self.host.submit_audio(self.client, request)?)
    }

    fn stop(&mut self, channel: Channel) -> Result<()> {
        self.supersede(channel)?;
        let request = AudioRequest::Stop {
            channel: channel as u32,
            fade_ms: 0.0,
        };
        Ok(self.host.submit_audio(self.client, request)?)
    }

    fn playing(&mut self, channel: Channel) -> Result<bool> {
        let info = self.host.audio_info(self.client, channel as u32)?;
        Ok(info.is_some_and(|info| info.source_playing && !info.paused)
            || (self.output.pending.iter()).any(|(other, _)| *other == channel))
    }

    fn movie(&mut self, file: &str) -> Result<bool> {
        let assets = self.output.assets.as_ref();
        let Some(reader) = assets.and_then(|assets| assets.reader(file)) else {
            return Ok(false);
        };
        let options = MediaSourceOptions {
            looping: false,
            audio: true,
            gain: 1.0,
        };
        let reader: Arc<dyn AssetReader> = if file.ends_with(".e17") {
            Arc::new(Movie(reader.clone()))
        } else {
            reader.clone()
        };
        let picture = self
            .host
            .media_reader(self.client, MOVIE, reader, options)?;
        self.output.movie = Some((picture.relative().to_owned(), false));
        Ok(true)
    }

    fn movie_playing(&mut self) -> Result<bool> {
        let Some((picture, shown)) = &mut self.output.movie else {
            return Ok(false);
        };
        let info = self.host.media_info(self.client, MOVIE)?;
        if matches!(info.phase, MediaPhase::Loading | MediaPhase::Playing) {
            if let (false, 1.., Some([width, height])) = (*shown, info.published_frames, info.size)
            {
                *shown = true;
                // As large as fits.
                let [w, h] = [width as f32, height as f32];
                let scale = (WIDTH / w).min(HEIGHT / h);
                let [w, h] = [w * scale, h * scale];
                let [black, movie] = MOVIE_LAYERS;
                let operations = json!([
                    {"op": "put", "layer": {
                        "id": black, "rect": [0, 0, WIDTH, HEIGHT], "order": [i32::MAX, 0],
                        "paint": {"kind": "solid", "color": [0, 0, 0, 255]},
                    }},
                    {"op": "put", "layer": {
                        "id": movie, "rect": [(WIDTH - w) / 2.0, (HEIGHT - h) / 2.0, w, h],
                        "order": [i32::MAX, 1], "paint": {"kind": "image", "asset": picture},
                    }},
                ]);
                self.layers(operations)?;
            }
            return Ok(true);
        }
        if info.phase == MediaPhase::Failed || info.published_frames == 0 {
            let broken = format!("a movie ended as {:?}", info.phase);
            self.output.broken.push(broken);
        }
        self.stop_movie()?;
        Ok(false)
    }

    fn stop_movie(&mut self) -> Result<()> {
        let Some((_, shown)) = self.output.movie.take() else {
            return Ok(());
        };
        if shown {
            let remove = MOVIE_LAYERS.map(|id| json!({"op": "remove", "id": id}));
            self.layers(json!(remove))?;
        }
        let request = MediaRequest::Remove { id: MOVIE };
        self.host.media_request(self.client, request)?;
        Ok(())
    }
}

/// The semantic player or the program's own presentation.
enum Running {
    Player(Session<Game>),
    Program(ProgramSession<Game>),
}

impl Running {
    fn missing(&self) -> &[String] {
        match self {
            Self::Player(session) => &session.missing,
            Self::Program(session) => &session.missing,
        }
    }

    fn left_out(&self) -> Box<dyn Iterator<Item = &String> + '_> {
        match self {
            Self::Player(session) => Box::new(session.player.machine.left_out.keys()),
            Self::Program(session) => {
                Box::new((session.player.machine.left_out.keys()).chain(session.player.left_out()))
            }
        }
    }

    fn profile(&self) -> &'static str {
        match self {
            Self::Player(session) => session.player.machine.profile.name,
            Self::Program(session) => session.player.machine.profile.name,
        }
    }
}

/// The program's button bits (`0x42eec0` with the tables at `0x453c40` and `0x453d40`)
/// from the host's buttons. Keys the host does not report (X, the numeric pad, F6 to
/// F8 as menu keys aside) leave their bits to the others of the same entry.
pub fn program_keys(down: u64) -> u32 {
    const TABLE: [(u32, u64); 26] = [
        (0, key::LEFT),
        (1, key::RIGHT),
        (2, key::UP),
        (3, key::DOWN),
        (4, key::ENTER | key::MOUSE_LEFT | key::KEY_Z),
        (5, key::SPACE | key::MOUSE_RIGHT | key::ESCAPE),
        (6, key::CTRL),
        (7, key::MOUSE_LEFT),
        (8, key::MOUSE_LEFT | key::ENTER | key::KEY_Z),
        (9, key::MOUSE_RIGHT | key::SPACE | key::ESCAPE),
        (10, key::F2),
        (11, key::F3),
        (12, key::PAGE_UP | key::WHEEL_UP),
        (13, key::PAGE_DOWN | key::WHEEL_DOWN),
        (14, key::HOME),
        (15, key::END),
        (16, key::MOUSE_MIDDLE | key::PAGE_UP | key::PAGE_DOWN),
        (17, key::MOUSE_MIDDLE),
        (18, key::MOUSE_RIGHT | key::SPACE),
        (19, key::F6),
        (20, key::F7),
        (21, key::F8),
        (22, key::ENTER | key::SPACE | key::KEY_Z),
        (23, key::ESCAPE),
        (24, key::SPACE | key::KEY_Z),
        (26, key::KEY_C),
    ];
    let mut bits = 0;
    for (bit, buttons) in TABLE {
        if down & buttons != 0 {
            bits |= 1 << bit;
        }
    }
    for (bit, buttons) in [
        (28, key::SHIFT | key::WHEEL_UP),
        (29, key::WHEEL_DOWN),
        (30, key::KEY_N),
        (31, key::KEY_B),
    ] {
        if down & buttons != 0 {
            bits |= 1 << bit;
        }
    }
    bits
}

pub struct KidVm {
    client: ClientId,
    config: Config,
    /// For the scripts' random numbers.
    seed: Option<Box<dyn SessionSeedQuery>>,
    session: Option<Running>,
    output: Output,
    pointer: Option<[i32; 2]>,
    /// Whether the key for skipping is down.
    skip_key: bool,
    /// The player chose to leave.
    halted: bool,
    logged: BTreeSet<String>,
    /// Problems so far, repeated ones too.
    problems: usize,
    error: Option<String>,
}

impl KidVm {
    /// Nothing is opened before the first step.
    pub fn new(client: ClientId, config: Config) -> Result<Self> {
        config.validate()?;
        Ok(Self {
            client,
            config,
            seed: None,
            session: None,
            output: Output::default(),
            pointer: None,
            skip_key: false,
            halted: false,
            logged: BTreeSet::new(),
            problems: 0,
            error: None,
        })
    }

    /// Nothing while the seed is not ready.
    fn boot(&mut self, host: &mut dyn HostServices) -> Result<Option<Running>> {
        if self.seed.is_none() {
            let source = SessionSeedSource::Os { words: 2 };
            self.seed = Some(host.begin_session_seed(self.client, source)?);
        }
        let query = self.seed.as_mut().context("KID seed")?;
        let seed = match query.poll()? {
            SessionSeedState::Pending => return Ok(None),
            SessionSeedState::Ready(seed) => seed.words,
            SessionSeedState::Failed(error) => bail!("KID seed: {error}"),
            SessionSeedState::Cancelled => bail!("KID seed: cancelled"),
        };
        self.seed = None;
        let seed = seed
            .iter()
            .fold(0, |seed, word| seed << 32 | u64::from(*word));
        let storage = host.storage(self.client)?;
        let assets = Assets::open(&*storage, &self.config.root)?;
        let game = Game::open(Box::new(assets.clone()))?;
        self.output.assets = Some(assets);
        let profile = game.profile;
        let native = self.config.native
            || std::env::var_os("CRYSIRROR_KID_NATIVE").is_some_and(|value| value == "1");
        if native && !profile.program.is_empty() {
            let mut player = ProgramPlayer::new(profile, game, seed)?;
            player.machine.native_store = Some(Arc::new(Saves(storage)));
            player.machine.encoding = self.config.encoding;
            let mut session = ProgramSession::new(player, FIRST);
            session.font = self.config.font.clone();
            return Ok(Some(Running::Program(session)));
        }
        let mut player = Player::new(profile, game, Box::new(Saves(storage)), seed)?;
        player.machine.encoding = self.config.encoding;
        player.machine.lenient = self.config.lenient;
        let font = self.config.font.clone();
        Ok(Some(Running::Player(Session::new(player, font, FIRST))))
    }

    fn inputs(&mut self, input: &InputFrame, skipping: bool) -> Vec<Input> {
        let pressed = |button: u64| input.buttons_pressed & button != 0;
        let pointer = [input.pointer_x, input.pointer_y];
        let point = pointer.map(|value| value as f32);
        let mut out = Vec::new();
        // A resting pointer must not fight the arrow keys.
        if self.pointer.replace(pointer) != Some(pointer) {
            out.push(Input::Point(point));
        }
        for (button, input) in [
            (key::MOUSE_LEFT, Input::Click(point)),
            (key::ENTER | key::SPACE, Input::Confirm),
            (key::MOUSE_RIGHT | key::ESCAPE, Input::Cancel),
            (key::UP | key::WHEEL_UP, Input::Up),
            (key::DOWN | key::WHEEL_DOWN, Input::Down),
            (key::LEFT, Input::Left),
            (key::RIGHT, Input::Right),
            (key::F1, Input::Auto),
            (key::F2, Input::HideBox),
        ] {
            if pressed(button) {
                out.push(input);
            }
        }
        // Skips while the key is down, but not past where skipping stopped by itself.
        let down = input.buttons_down & key::CTRL != 0;
        if std::mem::replace(&mut self.skip_key, down) != down && skipping != down {
            out.push(Input::Skip);
        }
        out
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
        let inputs = match &session {
            Running::Player(session) => self.inputs(&input, session.player.skip),
            Running::Program(_) => Vec::new(),
        };
        let mut services = Services {
            host,
            client: self.client,
            output: &mut self.output,
        };
        let frame = match &mut session {
            Running::Player(session) => services
                .poll()
                .and_then(|()| session.frame(&mut services, &inputs)),
            Running::Program(session) => {
                let keys = program_keys(input.buttons_down | input.buttons_pressed);
                let mouse = [input.pointer_x, input.pointer_y];
                services
                    .poll()
                    .and_then(|()| session.frame(&mut services, keys, Some(mouse)))
            }
        };
        self.session = Some(session);
        self.log();
        Ok(match frame? {
            Frame::Busy => VmYield::BudgetExhausted,
            Frame::Waiting => VmYield::WaitForInput,
            Frame::Quit => {
                self.halted = true;
                VmYield::Halted
            }
        })
    }

    /// What could not be played or was not understood so far.
    pub fn problems(&self) -> impl Iterator<Item = &String> {
        let session = self.session.iter();
        let missing = session.clone().flat_map(|session| session.missing());
        let left_out = session.flat_map(|session| session.left_out());
        missing.chain(&self.output.broken).chain(left_out)
    }

    /// Logs each problem once.
    fn log(&mut self) {
        let count = self.problems().count();
        if std::mem::replace(&mut self.problems, count) == count {
            return;
        }
        let new = self.problems().filter(|new| !self.logged.contains(*new));
        let new: BTreeSet<_> = new.cloned().collect();
        for problem in &new {
            log::warn!("KID: {problem}");
        }
        self.logged.extend(new);
    }
}

impl VmAdapter for KidVm {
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
        self.run(host, input).map_err(|error| {
            let error = format!("{error:#}");
            self.error = Some(error.clone());
            crysirror_core::Error::Io(error)
        })
    }

    fn snapshot(&self) -> crysirror_core::Result<Vec<u8>> {
        Err(crysirror_core::Error::Unsupported("KID framework snapshot"))
    }

    fn restore(&mut self, _: &[u8]) -> crysirror_core::Result<()> {
        Err(crysirror_core::Error::Unsupported("KID framework snapshot"))
    }

    fn diagnostics(&self) -> Vec<u8> {
        let value = json!({
            "adapter": ENGINE_ID,
            "mode": "adopt",
            "profile": self.session.as_ref().map(Running::profile),
            "lenient": self.config.lenient,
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
        ensure!(
            spec.program.is_empty(),
            "KID runs the game's own scripts, not data VM actions"
        );
        let config = serde_json::from_value(spec.config.clone()).context("KID config")?;
        Ok(Box::new(KidVm::new(client, config)?))
    }
}

#[cfg(feature = "runtime")]
pub fn register(registry: &mut crysirror_runtime::AdapterRegistry) -> Result<()> {
    registry.register(ENGINE_ID, Arc::new(Factory))
}
