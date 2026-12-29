//! System 3 engines on CrySirror's host services, in `adopt` mode.
//!
//! [`Vm`] serves every engine that talks through [`crate::io::Io`]; a
//! [`Title`] tells it how to begin. The engine composes its picture on the CPU as the original does. That picture is
//! one retained layer. Sound, live MIDI, glyphs, the pointer, text input and
//! saves are the host's. Nothing here opens a device or a file of its own.

use std::cell::RefCell;
use std::collections::HashMap;
use std::marker::PhantomData;
use std::rc::Rc;
use std::sync::Arc;

use anyhow::{Context, Result, bail, ensure};
use crysirror_core::Error;
use crysirror_core::path::{Mount, VfsPath};
use crysirror_core::service::{
    AudioParameters, AudioRequest, CivilTime, CivilTimeQuery, CivilTimeState, CivilTimeZoneProfile,
    CivilTimeZoneQuery, CivilTimeZoneState, ClientStorage, EncodedAudio, FontLibrary, HostServices,
    InputFrame, PcmBus, PreparedAudioChannels, SessionSeedQuery, SessionSeedSource,
    SessionSeedState, TextInputSessionHandle, TextInputSessionSpec, buttons,
};
use crysirror_core::state::ClientId;
use crysirror_core::vm::{VmAdapter, VmYield};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::io::{
    Civil, Cursor, CursorShape, Encoding, FontKey, GameFiles, GlyphBitmap, Play, SharedIo, Side,
    SoundCommand, SoundSource, Voice, VoiceState, vk,
};
use crate::services::{Assets, Saves, Shared, civil};
use crate::{ENGINE_ID, Engine, Quirk, Running, Stop};

const SCREEN: u32 = 1;
const SCREEN_SLOT: u32 = 0x5359_0000;

/// What a new game is given.
pub struct Launch {
    pub client: ClientId,
    pub storage: Arc<dyn ClientStorage>,
    pub io: SharedIo,
    /// Rules for local times, once the host has answered.
    pub zone: Rc<RefCell<Option<CivilTimeZoneProfile>>>,
    pub seed: u32,
}

/// Finds a loose file of the game folder.
pub type Loose = Rc<dyn Fn(&str) -> Option<Arc<[u8]>>>;

/// The configuration of an engine that runs on [`Vm`].
pub trait Title: serde::de::DeserializeOwned + 'static {
    const ID: &'static str;
    /// Name for messages.
    const LABEL: &'static str;
    fn validate(&self) -> Result<()>;
    /// Font aliases for the gothic and the mincho face.
    fn fonts(&self) -> &[String; 2];
    fn start(&self, launch: Launch) -> Result<(Running, Loose)>;
}
const CURSOR: u32 = 0x5359_4352;
const LOG_LINES: usize = 64;

fn auto() -> String {
    "auto".into()
}
fn fonts() -> [String; 2] {
    ["default".into(), "default".into()]
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    /// The game folder in the asset mount. Empty for its root.
    #[serde(default)]
    pub root: String,
    /// Font aliases for the gothic and the mincho face.
    #[serde(default = "fonts")]
    pub fonts: [String; 2],
    /// Encoding of the scenario text: `sjis`, `gbk`, `utf8`, or `auto` to
    /// judge by the scenario itself.
    #[serde(default = "auto")]
    pub encoding: String,
    /// `toushin2` for the one title whose name does not tell its quirk.
    #[serde(default)]
    pub quirk: Option<String>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            root: String::new(),
            fonts: fonts(),
            encoding: auto(),
            quirk: None,
        }
    }
}

impl Config {
    pub fn validate(&self) -> Result<()> {
        if !self.root.is_empty() {
            VfsPath::new(Mount::Asset, &self.root).context("System 3.5 game folder")?;
        }
        ensure!(
            self.fonts.iter().all(|f| !f.is_empty() && f.len() <= 256),
            "System 3.5 font alias"
        );
        self.text()?;
        self.known_quirk()?;
        Ok(())
    }
    /// The chosen encoding, or nothing when the game decides.
    pub fn text(&self) -> Result<Option<Encoding>> {
        Ok(match self.encoding.as_str() {
            "auto" => None,
            "sjis" => Some(Encoding::Sjis),
            "gbk" => Some(Encoding::Gbk),
            "utf8" => Some(Encoding::Utf8),
            other => bail!("System 3.5 text encoding {other}"),
        })
    }
    pub fn known_quirk(&self) -> Result<Quirk> {
        Ok(match self.quirk.as_deref() {
            None => Quirk::None,
            Some("toushin2") => Quirk::Toushin2,
            Some(other) => bail!("System 3.5 quirk {other}"),
        })
    }
}

impl Title for Config {
    const ID: &'static str = ENGINE_ID;
    const LABEL: &'static str = "System 3.5";
    fn validate(&self) -> Result<()> {
        Config::validate(self)
    }
    fn fonts(&self) -> &[String; 2] {
        &self.fonts
    }
    fn start(&self, launch: Launch) -> Result<(Running, Loose)> {
        let files = Rc::new(Assets::open(
            launch.storage.clone(),
            &self.root,
            launch.client,
        )?);
        let options = files.options(self.text()?, self.known_quirk()?, launch.seed);
        let symbols = files.symbols();
        let engine = Engine::new(
            launch.io,
            files.clone(),
            Rc::new(Saves {
                folder: ENGINE_ID,
                storage: launch.storage,
                client: launch.client,
                zone: launch.zone,
            }),
            Rc::new(Shared),
            symbols.as_deref(),
            options,
        )
        .map_err(|e| anyhow::anyhow!("System 3.5 start: {e:?}"))?;
        Ok((engine.start(), Rc::new(move |name| files.loose(name))))
    }
}

/// Buttons of the host with the key codes the scripts know.
const KEYS: &[(u64, usize)] = &[
    (buttons::MOUSE_LEFT, vk::MOUSE_LEFT),
    (buttons::MOUSE_RIGHT, vk::MOUSE_RIGHT),
    (buttons::MOUSE_MIDDLE, vk::MOUSE_MIDDLE),
    (buttons::BACKSPACE, vk::BACKSPACE),
    (buttons::TAB, vk::TAB),
    (buttons::ENTER, vk::RETURN),
    (buttons::SHIFT, vk::SHIFT),
    (buttons::CTRL, vk::CTRL),
    (buttons::ALT, 0x12),
    (buttons::ESCAPE, vk::ESCAPE),
    (buttons::SPACE, vk::SPACE),
    (buttons::PAGE_UP, vk::PAGE_UP),
    (buttons::PAGE_DOWN, vk::PAGE_DOWN),
    (buttons::END, vk::END),
    (buttons::HOME, vk::HOME),
    (buttons::LEFT, vk::LEFT),
    (buttons::UP, vk::UP),
    (buttons::RIGHT, vk::RIGHT),
    (buttons::DOWN, vk::DOWN),
    (buttons::INSERT, 0x2d),
    (buttons::DELETE, 0x2e),
    (buttons::KEY_0, b'0' as usize),
    (buttons::KEY_1, b'1' as usize),
    (buttons::KEY_2, b'2' as usize),
    (buttons::KEY_3, b'3' as usize),
    (buttons::KEY_4, b'4' as usize),
    (buttons::KEY_5, b'5' as usize),
    (buttons::KEY_6, b'6' as usize),
    (buttons::KEY_7, b'7' as usize),
    (buttons::KEY_8, b'8' as usize),
    (buttons::KEY_9, b'9' as usize),
    (buttons::KEY_A, b'A' as usize),
    (buttons::KEY_B, b'B' as usize),
    (buttons::KEY_C, b'C' as usize),
    (buttons::KEY_D, b'D' as usize),
    (buttons::KEY_E, b'E' as usize),
    (buttons::KEY_F, b'F' as usize),
    (buttons::KEY_H, b'H' as usize),
    (buttons::KEY_I, b'I' as usize),
    (buttons::KEY_J, b'J' as usize),
    (buttons::KEY_L, b'L' as usize),
    (buttons::KEY_M, b'M' as usize),
    (buttons::KEY_N, b'N' as usize),
    (buttons::KEY_Q, b'Q' as usize),
    (buttons::KEY_R, b'R' as usize),
    (buttons::KEY_S, b'S' as usize),
    (buttons::KEY_T, b'T' as usize),
    (buttons::KEY_V, b'V' as usize),
    (buttons::KEY_W, b'W' as usize),
    (buttons::KEY_Z, vk::KEY_Z),
    (buttons::F1, vk::F1),
    (buttons::F2, vk::F1 + 1),
    (buttons::F3, vk::F1 + 2),
    (buttons::F4, vk::F1 + 3),
    (buttons::F5, vk::F1 + 4),
    (buttons::F6, vk::F1 + 5),
    (buttons::F7, vk::F1 + 6),
    (buttons::F8, vk::F1 + 7),
    (buttons::F9, vk::F1 + 8),
    (buttons::F10, vk::F1 + 9),
    (buttons::F11, vk::F1 + 10),
    (buttons::F12, vk::F1 + 11),
];

fn channel(voice: Voice) -> u32 {
    match voice {
        Voice::Music => 0,
        Voice::Midi => 1,
        Voice::Wave(n) => 2 + u32::from(n) * 2,
        Voice::WaveRight(n) => 3 + u32::from(n) * 2,
    }
}

/// The host's clock on the wall, sampled now and then.
#[derive(Default)]
struct Clock {
    query: Option<Box<dyn CivilTimeQuery>>,
    /// Time of the last sample on the wall and on the VM's clock.
    sample: Option<(CivilTime, u64)>,
    next: u64,
    zone: Option<Box<dyn CivilTimeZoneQuery>>,
    asked_zone: bool,
}

const CLOCK_MS: u64 = 60_000;

impl Clock {
    fn poll(
        &mut self,
        host: &mut dyn HostServices,
        client: ClientId,
        profile: &RefCell<Option<CivilTimeZoneProfile>>,
    ) -> Option<Civil> {
        let now = host.now_ms();
        if !std::mem::replace(&mut self.asked_zone, true) {
            self.zone = host.begin_civil_timezone(client).ok();
        }
        match self.zone.as_mut().map(|z| z.poll()) {
            Some(Ok(CivilTimeZoneState::Pending)) | None => {}
            Some(Ok(CivilTimeZoneState::Ready(p))) => {
                *profile.borrow_mut() = Some(p);
                self.zone = None;
            }
            Some(_) => self.zone = None,
        }
        match self.query.as_mut().map(|q| q.poll()) {
            Some(Ok(CivilTimeState::Pending)) => {}
            Some(Ok(CivilTimeState::Ready(t))) => {
                self.sample = Some((t, now));
                self.query = None;
            }
            Some(_) => self.query = None,
            None if now >= self.next => {
                self.next = now + CLOCK_MS;
                self.query = host.begin_civil_time(client).ok();
            }
            None => {}
        }
        let (t, then) = self.sample.as_ref()?;
        let ms = t.unix_ms + now.saturating_sub(*then) as i64;
        CivilTime::from_unix_ms(client, ms, t.utc_offset_seconds).map(|t| civil(&t))
    }
}

/// A game that has started.
struct Session {
    running: Running,
    io: SharedIo,
    loose: Loose,
    zone: Rc<RefCell<Option<CivilTimeZoneProfile>>>,
}

pub struct Vm<T> {
    client: ClientId,
    config: T,
    seed: Option<Box<dyn SessionSeedQuery>>,
    session: Option<Session>,
    clock: Clock,
    size: [u32; 2],
    text_input: Option<(TextInputSessionHandle, [i32; 4])>,
    audio: PreparedAudioChannels,
    /// Time in ms of the initial fade-in for each active native voice.
    voices: HashMap<Voice, u32>,
    fonts: Option<Arc<dyn FontLibrary>>,
    aliases: [Option<String>; 2],
    last_buttons: u64,
    last_pointer: (i32, i32),
    movie: Option<(String, bool)>,
    halted: bool,
    log: Vec<String>,
    error: Option<String>,
}

pub type System35Vm = Vm<Config>;

impl<T: Title> Vm<T> {
    /// Nothing is opened before the first step.
    pub fn new(client: ClientId, config: T) -> Result<Self> {
        config.validate()?;
        Ok(Self {
            client,
            config,
            seed: None,
            session: None,
            clock: Clock::default(),
            size: [0, 0],
            text_input: None,
            audio: PreparedAudioChannels::new(client),
            voices: HashMap::new(),
            fonts: None,
            aliases: [None, None],
            last_buttons: 0,
            last_pointer: (0, 0),
            movie: None,
            halted: false,
            log: Vec::new(),
            error: None,
        })
    }

    /// Nothing while the seed is not ready.
    fn boot(&mut self, host: &mut dyn HostServices) -> Result<bool> {
        if self.seed.is_none() {
            self.seed =
                Some(host.begin_session_seed(self.client, SessionSeedSource::Os { words: 1 })?);
        }
        let query = self.seed.as_mut().context("seed")?;
        let seed = match query.poll()? {
            SessionSeedState::Pending => return Ok(false),
            SessionSeedState::Ready(seed) => seed.words.first().copied().unwrap_or(1),
            SessionSeedState::Failed(e) => bail!("{} seed: {e}", T::LABEL),
            SessionSeedState::Cancelled => bail!("{} seed: cancelled", T::LABEL),
        };
        self.seed = None;
        let zone = Rc::new(RefCell::new(None));
        let io = SharedIo::default();
        if let Some(d) = host.display_info() {
            io.borrow_mut().desktop =
                (d.screen[0].min(65535) as u16, d.screen[1].min(65535) as u16);
        }
        let (running, loose) = self.config.start(Launch {
            client: self.client,
            storage: host.storage(self.client)?,
            io: io.clone(),
            zone: zone.clone(),
            seed: seed as u32,
        })?;
        self.session = Some(Session {
            running,
            io,
            loose,
            zone,
        });
        Ok(true)
    }

    fn submit(&self, host: &mut dyn HostServices, batch: &Value) -> Result<()> {
        Ok(host.submit_engine(self.client, 1, &serde_json::to_vec(batch)?)?)
    }

    fn input(&mut self, io: &SharedIo, input: InputFrame) {
        let held = input.buttons_down | input.buttons_pressed;
        let mut io = io.borrow_mut();
        for &(bit, code) in KEYS {
            io.keys.0[code] = held & bit != 0;
        }
        let wheel = [buttons::WHEEL_UP, buttons::WHEEL_DOWN]
            .map(|b| u32::from(input.buttons_pressed & b != 0));
        io.wheel_up += wheel[0];
        io.wheel_down += wheel[1];
        io.pointer = (input.pointer_x, input.pointer_y);
        io.input_changed |=
            held != self.last_buttons || io.pointer != self.last_pointer || wheel != [0, 0];
        self.last_buttons = held;
        self.last_pointer = io.pointer;
    }

    fn note(&mut self, line: String) {
        log::warn!("{}: {line}", T::LABEL);
        if self.log.len() == LOG_LINES {
            self.log.remove(0);
        }
        self.log.push(line);
    }

    // Sound.

    fn play(&mut self, host: &mut dyn HostServices, loose: &Loose, play: Play) -> Result<()> {
        let music = play.voice == Voice::Music || matches!(play.source, SoundSource::Music(_));
        let bytes = match play.source {
            SoundSource::Encoded(d) | SoundSource::Music(d) => d,
            SoundSource::File(name) => match loose(&name) {
                Some(d) => d,
                None => {
                    self.note(format!("music file {name} is missing"));
                    self.audio.stop(host, channel(play.voice), 0.)?;
                    // Retire the optimistic VM state on the next observation.
                    self.voices.insert(play.voice, 0);
                    return Ok(());
                }
            },
        };
        let channel = channel(play.voice);
        let looping = play.passes != Some(1);
        let mut window = if looping {
            (play.loop_start, play.loop_end)
        } else {
            (0, None)
        };
        // System 3.5's music backend honors sampler points embedded in the
        // track. The last frame in RIFF is inclusive, the mixer uses an
        // exclusive boundary. Script and BGI pass counts still apply.
        if T::ID == ENGINE_ID && music && looping && bytes.starts_with(b"RIFF") {
            let reader = crysirror_core::service::MemoryAssetReader(bytes.clone());
            match crysirror_resource::wave_forward_loop(&reader) {
                Ok(Some(mark)) => window = (u64::from(mark.start), Some(u64::from(mark.end) + 1)),
                Ok(None) => {}
                Err(err) => self.note(format!("invalid music loop metadata: {err}")),
            }
        }
        let parameters = AudioParameters {
            gain: play.gain,
            pan: match play.side {
                Side::Both => 0.5,
                Side::Left => 0.,
                Side::Right => 1.,
            },
            looping,
            loop_passes: play.passes.filter(|&n| n > 1),
            swap_channels: play.swap_channels,
            loop_start: window.0,
            loop_end: window.1,
            start_ms: play.start_ms.into(),
            clamp_range: true,
            fade_ms: play.fade_in_ms as f32,
            restart: true,
            bus: if music { PcmBus::Music } else { PcmBus::Sfx },
            ..AudioParameters::default()
        };
        let source = EncodedAudio {
            bytes,
            frame_limit: None,
        };
        // Music streams, effects are decoded at once.
        let request = if music {
            AudioRequest::Play {
                channel,
                source,
                intro: None,
                parameters,
            }
        } else {
            AudioRequest::PlayResident {
                channel,
                source,
                intro: None,
                parameters,
            }
        };
        self.audio.begin(host, request)?;
        self.voices.insert(play.voice, play.fade_in_ms);
        Ok(())
    }
    fn sound(
        &mut self,
        host: &mut dyn HostServices,
        loose: &Loose,
        command: SoundCommand,
    ) -> Result<()> {
        match command {
            SoundCommand::Play(p) => return self.play(host, loose, p),
            SoundCommand::Stop { voice, fade_ms } => {
                self.audio.stop(host, channel(voice), fade_ms as f32)?;
                // A published voice remains observable until the fade ends.
                if fade_ms == 0 {
                    self.voices.remove(&voice);
                }
            }
            SoundCommand::Gain {
                voice,
                gain,
                over_ms,
            } => {
                self.audio
                    .gain(host, channel(voice), gain, over_ms as f32)?;
            }
            SoundCommand::Pause { voice, paused } => {
                self.audio.pause(host, channel(voice), paused, 0.)?;
            }
            SoundCommand::MidiOpen { gain } => {
                self.audio.begin(
                    host,
                    AudioRequest::PlayMidiStream {
                        channel: channel(Voice::Midi),
                        parameters: AudioParameters {
                            gain,
                            bus: PcmBus::Music,
                            ..AudioParameters::default()
                        },
                    },
                )?;
                self.voices.insert(Voice::Midi, 0);
            }
            SoundCommand::MidiSend(messages) => {
                // The live synth accepts events during preparation.
                if self.voices.contains_key(&Voice::Midi) {
                    host.submit_audio(
                        self.client,
                        AudioRequest::MidiMessages {
                            channel: channel(Voice::Midi),
                            messages,
                        },
                    )?;
                }
            }
        }
        Ok(())
    }
    /// Tell the VM which voices still play.
    fn hear(&mut self, host: &mut dyn HostServices, io: &SharedIo) -> Result<()> {
        for failure in self.audio.poll(host)? {
            let Some(voice) = self
                .voices
                .keys()
                .copied()
                .find(|&v| channel(v) == failure.channel)
            else {
                bail!("unexpected System3 audio channel {}", failure.channel);
            };
            self.note(format!(
                "{voice:?} cannot play: {}",
                failure.error.unwrap_or_default()
            ));
            self.audio.stop(host, failure.channel, 0.)?;
            self.voices.remove(&voice);
            if voice != Voice::Midi {
                io.borrow_mut().voices.remove(&voice);
            }
        }
        for voice in self.voices.keys().copied().collect::<Vec<_>>() {
            if self.audio.is_pending(channel(voice)) {
                continue;
            }
            let mut state = VoiceState::default();
            match host.audio_info(self.client, channel(voice))? {
                Some(info) if info.source_playing || voice == Voice::Midi => {
                    let ms = |frames: u64| {
                        (frames.saturating_mul(1000) / u64::from(info.source_rate.max(1)))
                            .min(u32::MAX.into()) as u32
                    };
                    state.playing = true;
                    state.position_ms = ms(info.position_frames);
                    state.length_ms = info.source_frames.map_or(0, ms);
                    state.elapsed_ms = info.transport_frames.saturating_mul(1000)
                        / u64::from(info.output_rate.max(1));
                    state.first_pass_complete = info.first_pass_complete;
                    state.fading = info.gain_fade_frames > 0
                        || info.stopping
                        || match host.audio_fade_in_frames(self.client, channel(voice))? {
                            Some(frames) => frames > 0,
                            None => state.elapsed_ms < u64::from(self.voices[&voice]),
                        };
                }
                _ => {
                    self.audio.finished(channel(voice));
                    self.voices.remove(&voice);
                }
            }
            // The VM plays its own tunes, so it knows when they end.
            if voice != Voice::Midi {
                io.borrow_mut().voices.insert(voice, state);
            }
        }
        Ok(())
    }

    // Glyphs.

    fn glyphs(&mut self, host: &mut dyn HostServices, io: &SharedIo) -> Result<()> {
        let wants = std::mem::take(&mut io.borrow_mut().glyph_wants);
        if wants.is_empty() {
            return Ok(());
        }
        let library = match &self.fonts {
            Some(f) => f.clone(),
            None => self.fonts.insert(host.font_library(self.client)?).clone(),
        };
        for (key, c) in wants {
            let glyph = match self.glyph(library.as_ref(), key, c) {
                Ok(g) => Some(Rc::new(g)),
                Err(e) => {
                    self.note(format!("glyph U+{:04X}: {e:#}", c as u32));
                    None
                }
            };
            io.borrow_mut().glyphs.insert((key, c), glyph);
        }
        Ok(())
    }
    fn glyph(&mut self, library: &dyn FontLibrary, key: FontKey, c: char) -> Result<GlyphBitmap> {
        let face = usize::from(key.mincho);
        let alias = match &self.aliases[face] {
            Some(a) => a.clone(),
            None => {
                let name = &self.config.fonts()[face];
                let real = library.resolve_alias(name)?.unwrap_or_else(|| name.clone());
                self.aliases[face].insert(real).clone()
            }
        };
        let em = f32::from(key.size.max(1));
        let size = library.line_height_for_em(&alias, em).unwrap_or(em);
        let cell = library.glyph_cell(&alias, size, library.glyph_id(&alias, c)?)?;
        Ok(GlyphBitmap {
            left: cell.origin[0],
            top: -cell.origin[1],
            width: cell.width,
            height: cell.height,
            coverage: cell
                .coverage
                .iter()
                .map(|v| (v.clamp(0., 1.) * 255.).round() as u8)
                .collect(),
        })
    }

    // Window.

    fn text_field(&mut self, host: &mut dyn HostServices, io: &SharedIo) -> Result<()> {
        let wanted = io.borrow().text_field;
        match (wanted, self.text_input) {
            (Some(area), None) => {
                let spec = TextInputSessionSpec {
                    capture: true,
                    cursor_area: Some(area),
                    ..Default::default()
                };
                match host.open_text_input_session(self.client, spec) {
                    Ok(handle) => self.text_input = Some((handle, area)),
                    // Digits still arrive as keys. The box can be closed.
                    Err(Error::Unsupported(_)) => {}
                    Err(e) => return Err(e.into()),
                }
            }
            (Some(area), Some((handle, old))) if area != old => {
                let spec = TextInputSessionSpec {
                    capture: true,
                    cursor_area: Some(area),
                    ..Default::default()
                };
                host.configure_text_input_session(self.client, handle, spec)?;
                self.text_input = Some((handle, area));
            }
            (None, Some((handle, _))) => {
                host.release_text_input_session(self.client, handle)?;
                self.text_input = None;
            }
            _ => {}
        }
        if let Some((handle, _)) = self.text_input {
            let typed = host.take_text_input_committed(self.client, handle)?;
            let composing = host
                .text_input_session_info(self.client, handle)
                .is_ok_and(|i| !i.preedit.is_empty());
            let mut io = io.borrow_mut();
            io.typed.push_str(&typed);
            io.composing = composing;
        }
        Ok(())
    }

    fn cursor(cursor: &Cursor) -> Value {
        let ops = match cursor {
            Cursor::Shape(CursorShape::Hidden) => {
                vec![json!({"op":"set_cursor_visible","visible":false})]
            }
            Cursor::Shape(shape) => {
                let name = match shape {
                    CursorShape::Wait => "wait",
                    CursorShape::Beam => "text",
                    CursorShape::Cross => "crosshair",
                    CursorShape::Hand => "pointer",
                    CursorShape::Move => "move",
                    CursorShape::No => "not_allowed",
                    CursorShape::Arrow | CursorShape::Hidden => "default",
                };
                vec![
                    json!({"op":"set_cursor","cursor":{"kind":"standard","shape":name}}),
                    json!({"op":"set_cursor_visible","visible":true}),
                ]
            }
            Cursor::Image(i) => {
                let frame = json!({
                    "width": i.width, "height": i.height,
                    "hotspot": [i.hot_x.max(0), i.hot_y.max(0)], "rgba": i.rgba,
                });
                vec![
                    json!({"op":"define_cursor","id":CURSOR,"cursor":{"frames":[frame],"steps":[[0, 0]]}}),
                    json!({"op":"set_cursor","cursor":{"kind":"custom","id":CURSOR}}),
                    json!({"op":"set_cursor_visible","visible":true}),
                ]
            }
        };
        json!({ "ui": ops })
    }

    fn close_movie(&mut self, host: &mut dyn HostServices) -> Result<()> {
        if let Some((_, visible)) = self.movie.take() {
            let remove = host.media_request(
                self.client,
                crysirror_core::service::MediaRequest::Remove { id: 0 },
            );
            if visible {
                self.submit(host, &json!({"layers":[{"op":"remove","id":2}]}))?;
            }
            remove?;
        }
        Ok(())
    }

    fn poll_movie(&mut self, host: &mut dyn HostServices, io: &SharedIo) -> Result<()> {
        use crysirror_core::service::MediaPhase;
        if let Some((path, shown)) = self.movie.as_mut() {
            let info = host.media_info(self.client, 0)?;
            if info.phase == MediaPhase::Failed {
                bail!("movie decoder failed");
            }
            {
                let mut io = io.borrow_mut();
                if let Some([start, end]) = io.movie_range.filter(|_| info.frame_ms > 0) {
                    let from = u64::from(start).saturating_mul(info.frame_ms);
                    let until = (u64::from(end) + 1).saturating_mul(info.frame_ms);
                    let finished = info.position_ms >= until || info.phase == MediaPhase::Ended;
                    if io.movie_seek || (finished && io.movie_repeat) {
                        io.movie_seek = false;
                        if info.position_ms.abs_diff(from) >= info.frame_ms || finished {
                            host.media_request(
                                self.client,
                                crysirror_core::service::MediaRequest::Seek {
                                    id: 0,
                                    position_ms: from,
                                },
                            )?;
                            return Ok(());
                        }
                    } else if finished {
                        io.movie_playing = false;
                    }
                }
            }
            match info.phase {
                MediaPhase::Ended | MediaPhase::Stopped => io.borrow_mut().movie_playing = false,
                _ if info.published_frames > 0 && !*shown => {
                    let layer = json!({"id":2,"rect":[0,0,self.size[0],self.size[1]],"order":[1,0],
                        "paint":{"kind":"image","asset":path}});
                    *shown = true;
                    self.submit(host, &json!({"layers":[{"op":"put","layer":layer}]}))?;
                }
                _ => {}
            }
        }
        Ok(())
    }

    fn publish(&mut self, host: &mut dyn HostServices, io: &SharedIo) -> Result<()> {
        let (frame, title, cursor, warp, log) = {
            let mut io = io.borrow_mut();
            (
                io.frame.take(),
                io.title.take(),
                io.cursor.take(),
                io.warp.take(),
                std::mem::take(&mut io.log),
            )
        };
        log.into_iter().for_each(|l| self.note(l));
        if let Some(f) = frame.filter(|f| f.width > 0 && f.height > 0) {
            let size = [f.width, f.height];
            if size != self.size {
                match host.request_canvas_size(self.client, size) {
                    Ok(()) | Err(Error::Unsupported(_)) => self.size = size,
                    Err(e) => return Err(e.into()),
                }
            }
            let path =
                host.present_surface(self.client, SCREEN_SLOT, f.width, f.height, &f.rgba)?;
            let layer = json!({
                "id": SCREEN, "rect": [0, 0, f.width, f.height], "order": [0, 0],
                "paint": {"kind": "image", "asset": path.relative()},
            });
            self.submit(host, &json!({"layers":[{"op":"put","layer":layer}]}))?;
        }
        let movie = io.borrow_mut().movie.take();
        if self.movie.is_some() && (!io.borrow().movie_playing || movie.is_some()) {
            self.close_movie(host)?;
        }
        if let Some(reader) = movie.filter(|_| io.borrow().movie_playing) {
            let path = host.media_reader(
                self.client,
                0,
                reader,
                crysirror_core::service::MediaSourceOptions {
                    looping: io.borrow().movie_repeat && io.borrow().movie_range.is_none(),
                    audio: true,
                    gain: 1.0,
                },
            )?;
            self.movie = Some((path.relative().to_owned(), false));
        }
        if let Some(title) = title {
            self.submit(host, &json!({"ui":[{"op":"set_title","text":title}]}))?;
        }
        if let Some(cursor) = cursor {
            let batch = Self::cursor(&cursor);
            self.submit(host, &batch)?;
        }
        if let Some((x, y)) = warp {
            match host.warp_pointer(self.client, x, y) {
                Ok(()) | Err(Error::Unsupported(_)) => {}
                Err(e) => return Err(e.into()),
            }
        }
        Ok(())
    }

    fn run(&mut self, host: &mut dyn HostServices, input: InputFrame) -> Result<VmYield> {
        let later = VmYield::WaitUntil(host.now_ms().saturating_add(1));
        if self.halted {
            return Ok(VmYield::Halted);
        }
        if self.session.is_none() && !self.boot(host)? {
            return Ok(later);
        }
        let mut s = self.session.take().context("session")?;
        let end = self.advance(host, &mut s, input);
        let io = s.io.clone();
        self.session = Some(s);
        let end = end?;
        self.publish(host, &io)?;
        match end {
            None => Ok(later),
            Some(Stop::Fault(e)) => bail!("{e}"),
            Some(_) => {
                self.finish(host)?;
                Ok(VmYield::Halted)
            }
        }
    }
    /// Release pending preparations and stop published voices even on script faults.
    fn finish(&mut self, host: &mut dyn HostServices) -> Result<()> {
        self.halted = true;
        self.voices.clear();
        let mut result = self.audio.shutdown(host);
        if let Some((handle, _)) = self.text_input.take() {
            result = result.and(host.release_text_input_session(self.client, handle));
        }
        let movie = self.close_movie(host);
        result?;
        movie
    }
    fn advance(
        &mut self,
        host: &mut dyn HostServices,
        s: &mut Session,
        input: InputFrame,
    ) -> Result<Option<Stop>> {
        let civil = self.clock.poll(host, self.client, &s.zone);
        s.io.borrow_mut().now_ms = host.now_ms();
        s.io.borrow_mut().civil = civil;
        self.text_field(host, &s.io)?;
        self.input(&s.io, input);
        self.hear(host, &s.io)?;
        self.poll_movie(host, &s.io)?;
        let mut end = s.running.step();
        // Glyphs are made at once, so text needs no step of its own for them.
        while end.is_none() && !s.io.borrow().glyph_wants.is_empty() {
            self.glyphs(host, &s.io)?;
            end = s.running.step();
        }
        let sounds = std::mem::take(&mut s.io.borrow_mut().sound);
        for command in sounds {
            self.sound(host, &s.loose, command)?;
        }
        Ok(end)
    }
}

impl<T: Title> VmAdapter for Vm<T> {
    fn engine_id(&self) -> &'static str {
        T::ID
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
        self.run(host, input).map_err(|e| {
            if let Err(cleanup) = self.finish(host) {
                self.note(format!("shutdown: {cleanup:#}"));
            }
            let e = format!("{e:#}");
            self.error = Some(e.clone());
            Error::Io(e)
        })
    }
    fn snapshot(&self) -> crysirror_core::Result<Vec<u8>> {
        Err(Error::Unsupported(
            "the engine keeps the game's own save files",
        ))
    }
    fn restore(&mut self, _: &[u8]) -> crysirror_core::Result<()> {
        Err(Error::Unsupported(
            "the engine keeps the game's own save files",
        ))
    }
    /// Counts only. No text of the game leaves the VM here.
    fn diagnostics(&self) -> Vec<u8> {
        let report = self.session.as_ref().map(|s| {
            let io = s.io.borrow();
            json!({
                "page": io.place.0 + 1,
                "offset": io.place.1,
                "commands": io.report.commands,
                "missing_commands": io.report.missing_commands,
                "missing_functions": io.report.missing_functions,
                "warnings": io.report.warnings,
                "modules": io.report.modules.keys().collect::<Vec<_>>(),
            })
        });
        let value = json!({
            "adapter": T::ID,
            "mode": "adopt",
            "script": report,
            "log": self.log,
            "error": self.error,
        });
        serde_json::to_vec(&value).unwrap_or_default()
    }
}

struct Factory<T>(PhantomData<fn() -> T>);

impl<T: Title> crysirror_runtime::runtime::VmFactory for Factory<T> {
    fn create(
        &self,
        client: ClientId,
        spec: &crysirror_runtime::model::ClientSpec,
    ) -> Result<Box<dyn VmAdapter>> {
        ensure!(
            spec.program.is_empty(),
            "{} runs the game's own scenario",
            T::LABEL
        );
        let config: T = serde_json::from_value(spec.config.clone())
            .with_context(|| format!("{} config", T::LABEL))?;
        Ok(Box::new(Vm::new(client, config)?))
    }
}

/// Make an engine known under its own name.
pub fn register_title<T: Title>(registry: &mut crysirror_runtime::AdapterRegistry) -> Result<()> {
    registry.register(T::ID, Arc::new(Factory::<T>(PhantomData)))
}

pub fn register(registry: &mut crysirror_runtime::AdapterRegistry) -> Result<()> {
    register_title::<Config>(registry)
}
