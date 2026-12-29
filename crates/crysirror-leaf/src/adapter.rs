// SPDX-License-Identifier: MPL-2.0
//! The engine on CrySirror's host services, in `adopt` mode.
//!
//! [`LeafVm`] opens the game's archives through the client's storage and gives
//! [`Session`] the host: images go out as uploads and retained layers, sound as resident
//! audio, movies through the shared media path. Nothing here draws, mixes or decodes
//! video.

use crate::{
    files::{FOLDERS, Files},
    host::{Film, Frame, Host, Kind, Session, SlotCapture, Story, Volume},
    lf,
    player::{Input, Player, Store},
    resources::{Edition, Game, Sound},
    stage::{HEIGHT, WIDTH},
};
use anyhow::{Context, Result, bail, ensure};
use crysirror_core::{
    path::{Mount, VfsPath},
    service::{
        AssetReader, AudioParameters, AudioRequest, ClientStorage, EncodedAudio, HostServices,
        InputFrame, MediaPhase, MediaRequest, MediaSourceOptions, PcmBus, PreparedAudioChannels,
        SessionSeedQuery, SessionSeedSource, SessionSeedState, TextInputSessionHandle,
        TextInputSessionSpec, buttons as key,
    },
    state::ClientId,
    vm::{VmAdapter, VmYield},
};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{Arc, Mutex},
};

pub const ENGINE_ID: &str = "leaf";
/// The size that games with `LSCR` scripts draw in.
pub const CANVAS: [u32; 2] = [WIDTH as u32, HEIGHT as u32];
/// The size that games with `LF` scripts draw in.
pub const OLDER_CANVAS: [u32; 2] = [lf::WIDTH as u32, lf::HEIGHT as u32];
/// Layers and uploads of this engine take numbers from here on.
const FIRST: u32 = 0x4c45_0000;
/// Black behind a movie, and the movie.
const MOVIE_LAYERS: [u32; 2] = [FIRST - 2, FIRST - 1];
const MOVIE: u32 = 1;
/// Movies in layers take numbers from here on.
const FILMS: u32 = 16;
/// Prefix of every file in the save mount.
const SAVES: &str = "leaf";

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    /// The game's folder in the asset mount; empty for its root.
    pub root: String,
    /// Font alias of the host, for the menus and for text without the game's own font.
    pub font: String,
    /// `sjis` for the Japanese text, `gbk` for the Chinese edition, or `auto`.
    #[serde(default)]
    pub encoding: Edition,
    /// Goes on past functions of unknown name, and logs each once.
    #[serde(default)]
    pub lenient: bool,
}

impl Config {
    pub fn validate(&self) -> Result<()> {
        if !self.root.is_empty() {
            VfsPath::new(Mount::Asset, &self.root).context("Leaf game folder")?;
        }
        ensure!(!self.font.is_empty(), "Leaf font alias");
        Ok(())
    }
}

fn join(parts: &[&str]) -> String {
    let parts = parts.iter().filter(|part| !part.is_empty());
    parts.copied().collect::<Vec<_>>().join("/")
}

type Readers = BTreeMap<String, Arc<dyn AssetReader>>;

/// The game's folder and its known folders. Files are opened when they are first needed
/// and read in parts.
#[derive(Clone)]
struct Assets {
    storage: Arc<dyn ClientStorage>,
    root: String,
    paths: Arc<[String]>,
    readers: Arc<Mutex<Readers>>,
}

impl Assets {
    fn open(storage: Arc<dyn ClientStorage>, root: &str) -> Result<Self> {
        let list = |folder: &str| storage.list(Mount::Asset, &join(&[root, folder]));
        let names = list("").context("Leaf game folder")?;
        let mut paths = Vec::new();
        for name in names {
            if FOLDERS.contains(&&*name.to_ascii_lowercase()) {
                let files = list(&name).with_context(|| name.clone())?;
                paths.extend(files.iter().map(|file| join(&[&name, file])));
            } else {
                paths.push(name);
            }
        }
        Ok(Self {
            root: root.to_owned(),
            paths: paths.into(),
            readers: Arc::default(),
            storage,
        })
    }

    fn reader(&self, path: &str) -> Result<Arc<dyn AssetReader>> {
        let mut readers = self.readers.lock().expect("no panic with the lock");
        if let Some(reader) = readers.get(path) {
            return Ok(reader.clone());
        }
        let place = VfsPath::new(Mount::Asset, &join(&[&self.root, path]))?;
        let reader = self
            .storage
            .open_read(&place)
            .with_context(|| path.to_owned())?;
        readers.insert(path.to_owned(), reader.clone());
        Ok(reader)
    }
}

impl Files for Assets {
    fn paths(&self) -> &[String] {
        &self.paths
    }

    fn size(&self, path: &str) -> Result<Option<u64>> {
        if !self.paths.iter().any(|other| other == path) {
            return Ok(None);
        }
        Ok(Some(self.reader(path)?.len()?))
    }

    fn read(&self, path: &str, offset: u64, length: usize) -> Result<Vec<u8>> {
        let reader = self.reader(path)?;
        let end = offset.checked_add(length as u64);
        ensure!(
            end.is_some_and(|end| reader.len().is_ok_and(|size| end <= size)),
            "{path} is cut off"
        );
        let mut data = vec![0; length];
        let mut done = 0;
        while done < length {
            let count = reader.read_at(offset + done as u64, &mut data[done..])?;
            ensure!(count > 0, "{path} is cut off");
            done += count;
        }
        Ok(data)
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
struct Output {
    assets: Option<Assets>,
    audio: PreparedAudioChannels,
    /// The picture of the running movie, and whether its layers are up.
    movie: Option<(String, bool)>,
    /// Movies that broke off.
    broken: Vec<String>,
}

struct Services<'a> {
    /// The size that the game draws in.
    canvas: [f32; 2],
    host: &'a mut dyn HostServices,
    client: ClientId,
    output: &'a mut Output,
}

impl Services<'_> {
    fn poll(&mut self) -> Result<()> {
        if let Some(failure) = self.output.audio.poll(self.host)?.first() {
            bail!(
                "Leaf sound channel {}: {}",
                failure.channel,
                failure.error.as_deref().unwrap_or_default()
            );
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

    fn advance(&mut self, font: &str, size: f32, character: char) -> Result<f32> {
        let metrics = self.host.text_measurement(self.client)?;
        Ok(metrics
            .measure_simple(font, size, character.encode_utf8(&mut [0; 4]))?
            .advance)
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

    fn play(&mut self, channel: u32, kind: Kind, sound: Sound, volume: Volume) -> Result<()> {
        let encoded = |bytes: Vec<u8>| EncodedAudio {
            bytes: bytes.into(),
            frame_limit: None,
        };
        let request = AudioRequest::PlayResident {
            channel,
            source: encoded(sound.data),
            intro: sound.intro.map(encoded),
            parameters: AudioParameters {
                gain: volume.gain,
                fade_ms: volume.fade_ms,
                looping: volume.looping,
                pan: volume.pan,
                bus: match kind {
                    Kind::Music => PcmBus::Music,
                    Kind::Sound => PcmBus::Sfx,
                    Kind::Voice => PcmBus::Voice,
                },
                ..Default::default()
            },
        };
        self.output.audio.begin(self.host, request)?;
        Ok(())
    }

    fn gain(&mut self, channel: u32, gain: f32, fade_ms: f32) -> Result<()> {
        Ok(self.output.audio.gain(self.host, channel, gain, fade_ms)?)
    }

    fn stop(&mut self, channel: u32, fade_ms: f32) -> Result<()> {
        self.output.audio.stop(self.host, channel, fade_ms)?;
        Ok(())
    }

    fn pause(&mut self, channel: u32, paused: bool) -> Result<()> {
        Ok(self.output.audio.pause(self.host, channel, paused, 0.0)?)
    }

    fn playing(&mut self, channel: u32) -> Result<bool> {
        Ok(self.output.audio.is_pending(channel)
            || self
                .host
                .audio_info(self.client, channel)?
                .is_some_and(|info| info.source_playing))
    }

    fn movie(&mut self, path: &str) -> Result<()> {
        let assets = self.output.assets.as_ref().context("Leaf game folder")?;
        let reader = assets.reader(path)?;
        let options = MediaSourceOptions {
            looping: false,
            audio: true,
            gain: 1.0,
        };
        let picture = self
            .host
            .media_reader(self.client, MOVIE, reader, options)?;
        self.output.movie = Some((picture.relative().to_owned(), false));
        Ok(())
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
                let [across, down] = self.canvas;
                let scale = (across / w).min(down / h);
                let [w, h] = [w * scale, h * scale];
                let [black, movie] = MOVIE_LAYERS;
                let operations = json!([
                    {"op": "put", "layer": {
                        "id": black, "rect": [0, 0, across, down], "order": [i32::MAX, 0],
                        "paint": {"kind": "solid", "color": [0, 0, 0, 255]},
                    }},
                    {"op": "put", "layer": {
                        "id": movie, "rect": [(across - w) / 2.0, (down - h) / 2.0, w, h],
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

    fn film(&mut self, number: u32, path: &str) -> Result<String> {
        let assets = self.output.assets.as_ref().context("Leaf game folder")?;
        let reader = assets.reader(path)?;
        let options = MediaSourceOptions {
            looping: false,
            audio: false,
            gain: 1.0,
        };
        let id = FILMS + number;
        let picture = self.host.media_reader(self.client, id, reader, options)?;
        Ok(picture.relative().to_owned())
    }

    fn film_state(&mut self, number: u32) -> Result<Film> {
        let info = self.host.media_info(self.client, FILMS + number)?;
        Ok(Film {
            playing: matches!(info.phase, MediaPhase::Loading | MediaPhase::Playing),
            size: info.size.filter(|_| info.published_frames > 0),
            failed: info.phase == MediaPhase::Failed,
        })
    }

    fn begin_slot_capture(&mut self, size: [u32; 2], commands: &[u8]) -> Result<SlotCapture> {
        let client = self.client;
        let clock = self.host.begin_civil_time(client)?;
        ensure!(clock.client() == client, "foreign Leaf save clock");
        let image = self
            .host
            .begin_detached_layers_image(client, size, [i32::MAX; 2], commands)?;
        Ok(SlotCapture {
            client,
            clock,
            image,
        })
    }

    fn end_film(&mut self, number: u32) -> Result<()> {
        let request = MediaRequest::Remove { id: FILMS + number };
        self.host.media_request(self.client, request)?;
        Ok(())
    }
}

/// Text that the reader types, while the story asks for some.
#[derive(Default)]
struct Keyboard {
    open: Option<(TextInputSessionHandle, [i32; 4])>,
    /// The host has none, and is not asked again.
    refused: bool,
}

impl Keyboard {
    /// Opens it where text is typed, and closes it afterwards.
    fn follow(
        &mut self,
        host: &mut dyn HostServices,
        client: ClientId,
        area: Option<[f32; 4]>,
    ) -> Result<()> {
        let area = area.map(|area| area.map(|value| value as i32));
        let spec = |area| TextInputSessionSpec {
            capture: true,
            cursor_area: Some(area),
            ..TextInputSessionSpec::default()
        };
        match (area, self.open) {
            (Some(area), None) if !self.refused => {
                match host.open_text_input_session(client, spec(area)) {
                    Ok(handle) => self.open = Some((handle, area)),
                    Err(error) => {
                        log::warn!("Leaf: nothing can be typed: {error}");
                        self.refused = true;
                    }
                }
            }
            (Some(area), Some((handle, old))) if area != old => {
                host.configure_text_input_session(client, handle, spec(area))?;
                self.open = Some((handle, area));
            }
            (None, Some((handle, _))) => {
                self.open = None;
                host.release_text_input_session(client, handle)?;
            }
            _ => {}
        }
        Ok(())
    }

    /// What was typed, and whether a character is still being put together. Keys belong to
    /// the input method then.
    fn read(&self, host: &mut dyn HostServices, client: ClientId) -> Result<(String, bool)> {
        let Some((handle, _)) = self.open else {
            return Ok(Default::default());
        };
        let text = host.take_text_input_committed(client, handle)?;
        let info = host.text_input_session_info(client, handle)?;
        let busy = !text.is_empty() || !info.preedit.is_empty();
        Ok((String::clone(&text), busy))
    }
}

pub struct LeafVm {
    client: ClientId,
    config: Config,
    /// For the scripts' random numbers.
    seed: Option<Box<dyn SessionSeedQuery>>,
    session: Option<Session<Box<dyn Story>>>,
    output: Output,
    pointer: Option<[i32; 2]>,
    /// Whether the key for skipping is down.
    skip_key: bool,
    keyboard: Keyboard,
    /// The player chose to leave.
    halted: bool,
    logged: BTreeSet<String>,
    error: Option<String>,
}

impl LeafVm {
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
                assets: None,
                movie: None,
                broken: Vec::new(),
            },
            pointer: None,
            skip_key: false,
            keyboard: Keyboard::default(),
            halted: false,
            logged: BTreeSet::new(),
            error: None,
        })
    }

    /// Nothing while the seed is not ready.
    fn boot(&mut self, host: &mut dyn HostServices) -> Result<Option<Session<Box<dyn Story>>>> {
        if self.seed.is_none() {
            let source = SessionSeedSource::Os { words: 2 };
            self.seed = Some(host.begin_session_seed(self.client, source)?);
        }
        let query = self.seed.as_mut().context("Leaf seed")?;
        let seed = match query.poll()? {
            SessionSeedState::Pending => return Ok(None),
            SessionSeedState::Ready(seed) => seed.words,
            SessionSeedState::Failed(error) => bail!("Leaf seed: {error}"),
            SessionSeedState::Cancelled => bail!("Leaf seed: cancelled"),
        };
        self.seed = None;
        let seed = seed
            .iter()
            .fold(0, |seed, word| seed << 32 | u64::from(*word));
        let storage = host.storage(self.client)?;
        let assets = Assets::open(storage.clone(), &self.config.root)?;
        self.output.assets = Some(assets.clone());
        let saves = Box::new(Saves(storage));
        let files = Box::new(assets);
        let lenient = self.config.lenient;
        let player: Box<dyn Story> = if let Some(game) = lf::Game::open(files.clone())? {
            Box::new(lf::Player::new(Arc::new(game), saves, seed, lenient)?)
        } else {
            let game = Game::open(files, self.config.encoding)?;
            Box::new(Player::new(Arc::new(game), saves, seed, lenient)?)
        };
        let font = self.config.font.clone();
        Ok(Some(Session::new(player, font, FIRST)))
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
            (key::F2, Input::HideText),
            (key::F5, Input::QuickSave),
            (key::F9, Input::QuickLoad),
        ] {
            if pressed(button) {
                out.push(input);
            }
        }
        // Skips while the key is down, but not past where skipping stopped by itself.
        let down = input.buttons_down & key::CTRL != 0;
        if std::mem::replace(&mut self.skip_key, down) != down && skipping != down {
            out.push(Input::Skip(down));
        }
        out
    }

    /// Turns keys into text where the story asks for some.
    fn write(
        &mut self,
        host: &mut dyn HostServices,
        input: &InputFrame,
        area: Option<[f32; 4]>,
        inputs: &mut Vec<Input>,
    ) -> Result<()> {
        self.keyboard.follow(host, self.client, area)?;
        if self.keyboard.open.is_none() {
            return Ok(());
        }
        let (text, busy) = self.keyboard.read(host, self.client)?;
        let pressed = |button: u64| input.buttons_pressed & button != 0;
        // Some of these keys write.
        inputs.retain(|one| match one {
            Input::Confirm => !busy && pressed(key::ENTER),
            Input::Point(_) | Input::Click(_) => true,
            Input::Up | Input::Down | Input::Cancel => !busy,
            _ => false,
        });
        if !busy && pressed(key::BACKSPACE) {
            inputs.push(Input::Erase);
        }
        inputs.extend(text.chars().map(Input::Type));
        Ok(())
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
        let mut inputs = self.inputs(&input, session.player.skipping());
        if let Err(error) = self.write(host, &input, session.player.typing(), &mut inputs) {
            self.session = Some(session);
            return Err(error);
        }
        let mut services = Services {
            canvas: session.player.canvas(),
            host,
            client: self.client,
            output: &mut self.output,
        };
        let frame = services
            .poll()
            .and_then(|()| session.frame(&mut services, &inputs));
        self.session = Some(session);
        self.log();
        Ok(match frame? {
            Frame::Running => VmYield::WaitForInput,
            Frame::Quit => {
                self.halted = true;
                VmYield::Halted
            }
        })
    }

    /// What could not be shown or played, or is not certain, so far.
    pub fn problems(&self) -> impl Iterator<Item = String> {
        let session = self.session.iter();
        let missing = session.clone().flat_map(|session| &session.missing);
        let left_out = session.flat_map(|session| session.player.problems());
        let known = missing.chain(&self.output.broken).cloned();
        known.chain(left_out)
    }

    /// Logs each problem once.
    fn log(&mut self) {
        let new = self.problems().filter(|new| !self.logged.contains(new));
        let new: BTreeSet<_> = new.collect();
        for problem in &new {
            log::warn!("Leaf: {problem}");
        }
        self.logged.extend(new);
    }
}

impl VmAdapter for LeafVm {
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
            "Leaf framework snapshot",
        ))
    }

    fn restore(&mut self, _: &[u8]) -> crysirror_core::Result<()> {
        Err(crysirror_core::Error::Unsupported(
            "Leaf framework snapshot",
        ))
    }

    fn diagnostics(&self) -> Vec<u8> {
        let player = self.session.as_ref().map(|session| session.player.report());
        let value = json!({
            "adapter": ENGINE_ID,
            "mode": "adopt",
            "game": player,
            "lenient": self.config.lenient,
            "problems": self.logged,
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
            "Leaf runs the game's own scripts, not data VM actions"
        );
        let config = serde_json::from_value(spec.config.clone()).context("Leaf config")?;
        Ok(Box::new(LeafVm::new(client, config)?))
    }
}

#[cfg(feature = "runtime")]
pub fn register(registry: &mut crysirror_runtime::AdapterRegistry) -> Result<()> {
    registry.register(ENGINE_ID, Arc::new(Factory))
}
