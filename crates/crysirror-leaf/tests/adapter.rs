// SPDX-License-Identifier: MPL-2.0
//! Runs the adapter on a small host of its own with constructed files.
mod common;
#[path = "adapter/pc.rs"]
mod pc;

use common::{
    call, global, int, kcap, lac, op, ramp, script, scripts, set, text, texts as strings, tga,
    value,
};
use crysirror_core::{
    path::{Mount, VfsPath},
    service::{
        AssetReader, AudioBalanceInfo, AudioParameters, AudioPlaybackInfo, AudioPreparation,
        AudioPreparePhase, AudioRequest, ClientStorage, FileSystem, HostServices, InputFrame,
        MediaInfo, MediaPhase, MediaRequest, MediaSourceOptions, MemoryAssetReader,
        SessionSeedMaterial, SessionSeedQuery, SessionSeedSource, SessionSeedState, TextExtent,
        TextInputFontOutcome, TextInputSessionHandle, TextInputSessionInfo, TextInputSessionSpec,
        TextMeasurement, buttons,
    },
    state::{ClientId, Command},
    vm::{VmAdapter, VmYield},
};
use crysirror_leaf::{
    adapter::{Config, LeafVm},
    resources::Edition,
};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{Arc, Mutex},
};

type Outcome<T> = crysirror_core::Result<T>;

#[derive(Default)]
struct Storage(Mutex<BTreeMap<VfsPath, Vec<u8>>>);

impl ClientStorage for Storage {
    fn read(&self, path: &VfsPath) -> Outcome<Vec<u8>> {
        let files = self.0.lock().unwrap();
        files
            .get(path)
            .cloned()
            .ok_or(crysirror_core::Error::NotFound)
    }
    fn write_atomic(&self, path: &VfsPath, data: &[u8]) -> Outcome<()> {
        assert_eq!(path.mount(), Mount::Save, "the game folder is read-only");
        self.0.lock().unwrap().insert(path.clone(), data.into());
        Ok(())
    }
    fn list(&self, mount: Mount, dir: &str) -> Outcome<Vec<String>> {
        let prefix = if dir.is_empty() {
            String::new()
        } else {
            format!("{dir}/")
        };
        let files = self.0.lock().unwrap();
        let files = files.keys().filter(|path| path.mount() == mount);
        let names = files.filter_map(|path| path.relative().strip_prefix(&prefix));
        let names = names.filter_map(|name| name.split('/').next());
        let names: BTreeSet<_> = names.map(str::to_owned).collect();
        Ok(names.into_iter().collect())
    }
    fn open_read(&self, path: &VfsPath) -> Outcome<Arc<dyn AssetReader>> {
        let data = self.read(path)?;
        Ok(Arc::new(MemoryAssetReader(data.into())))
    }
    fn remove(&self, _: &VfsPath) -> Outcome<()> {
        unreachable!()
    }
}

struct Font;

impl TextMeasurement for Font {
    fn measure_simple(&self, font: &str, size: f32, text: &str) -> Outcome<TextExtent> {
        assert_eq!(font, "default");
        Ok(TextExtent {
            advance: if text == "P" { size } else { size / 2.0 },
            line_height: size,
            ascent: size * 0.8,
            descent: size * 0.2,
        })
    }
}

/// Parameters, sound and introduction.
type Playing = (AudioParameters, Vec<u8>, Option<Vec<u8>>);

/// Keeps layers and sounds the way a host would.
#[derive(Default)]
struct Computer {
    pc: pc::Presenter,
    now: u64,
    storage: Arc<Storage>,
    images: BTreeSet<String>,
    layers: BTreeMap<u64, serde_json::Value>,
    submitted: usize,
    /// What each channel plays.
    audio: BTreeMap<u32, Playing>,
    /// The channels of tickets, and which ticket each channel waits for.
    tickets: BTreeMap<u64, u32>,
    waiting: BTreeMap<u32, u64>,
    last_ticket: u64,
    broken: bool,
    poll_error: bool,
    /// Prepares nothing.
    slow: bool,
    /// The running movie and how often it was asked for.
    movie: Option<(Arc<dyn AssetReader>, u64)>,
    /// The same for movies in slots.
    films: BTreeMap<u32, u64>,
    /// What was typed, while something asks for it.
    typed: Option<String>,
}

const PICTURE: &str = "__surface/movie";
/// The first number of the movies in slots.
const FILMS: u32 = 16;

struct Seed;

impl SessionSeedQuery for Seed {
    fn client(&self) -> ClientId {
        CLIENT
    }
    fn poll(&mut self) -> Outcome<SessionSeedState> {
        let words = vec![0, 1];
        Ok(SessionSeedState::Ready(SessionSeedMaterial {
            client: CLIENT,
            words,
        }))
    }
    fn cancel(&mut self) {}
}

impl FileSystem for Computer {
    fn read(&mut self, _: ClientId, _: &VfsPath) -> Outcome<Vec<u8>> {
        unreachable!()
    }
    fn write_atomic(&mut self, _: ClientId, _: &VfsPath, _: &[u8]) -> Outcome<()> {
        unreachable!()
    }
}

const CLIENT: ClientId = ClientId(3);

const TEXT: TextInputSessionHandle = TextInputSessionHandle {
    owner: 1,
    client: CLIENT,
    serial: 1,
};

impl HostServices for Computer {
    fn begin_civil_time(
        &mut self,
        client: ClientId,
    ) -> Outcome<Box<dyn crysirror_core::service::CivilTimeQuery>> {
        self.pc.clock(client)
    }
    fn begin_detached_layers_image(
        &mut self,
        client: ClientId,
        size: [u32; 2],
        order: [i32; 2],
        commands: &[u8],
    ) -> Outcome<crysirror_core::image_processing::ImageJob> {
        self.pc.image(client, size, order, commands)
    }
    fn open_text_input_session(
        &mut self,
        _: ClientId,
        spec: TextInputSessionSpec,
    ) -> Outcome<TextInputSessionHandle> {
        spec.validate()?;
        assert!(spec.capture && self.typed.is_none());
        self.typed = Some(String::new());
        Ok(TEXT)
    }
    fn configure_text_input_session(
        &mut self,
        _: ClientId,
        _: TextInputSessionHandle,
        spec: TextInputSessionSpec,
    ) -> Outcome<()> {
        assert!(self.typed.is_some());
        spec.validate()
    }
    fn text_input_session_info(
        &self,
        _: ClientId,
        handle: TextInputSessionHandle,
    ) -> Outcome<TextInputSessionInfo> {
        Ok(TextInputSessionInfo {
            handle,
            spec: TextInputSessionSpec::default(),
            revision: 0,
            presented_revision: 0,
            committed: Arc::default(),
            preedit: Arc::default(),
            preedit_cursor: None,
            focused: true,
            platform_ime_enabled: None,
            font_outcome: TextInputFontOutcome::NotRequested,
        })
    }
    fn take_text_input_committed(
        &mut self,
        _: ClientId,
        _: TextInputSessionHandle,
    ) -> Outcome<Arc<String>> {
        let typed = self.typed.as_mut().map(std::mem::take);
        Ok(Arc::new(typed.unwrap_or_default()))
    }
    fn release_text_input_session(
        &mut self,
        _: ClientId,
        _: TextInputSessionHandle,
    ) -> Outcome<()> {
        assert!(self.typed.take().is_some());
        Ok(())
    }
    fn now_ms(&self) -> u64 {
        self.now
    }
    fn submit(&mut self, _: ClientId, _: &[Command]) -> Outcome<()> {
        unreachable!()
    }
    fn begin_session_seed(
        &mut self,
        _: ClientId,
        source: SessionSeedSource,
    ) -> Outcome<Box<dyn SessionSeedQuery>> {
        source.validate()?;
        Ok(Box::new(Seed))
    }
    fn media_reader(
        &mut self,
        _: ClientId,
        id: u32,
        source: Arc<dyn AssetReader>,
        options: MediaSourceOptions,
    ) -> Outcome<VfsPath> {
        if id >= FILMS {
            // Their sound is not part of what the scripts ask for.
            assert!(!options.audio);
            self.films.insert(id, 0);
            return VfsPath::new(Mount::Asset, &format!("__surface/{id}"));
        }
        assert!(options.audio && !options.looping);
        self.movie = Some((source, 0));
        VfsPath::new(Mount::Asset, PICTURE)
    }
    fn media_info(&self, _: ClientId, id: u32) -> Outcome<MediaInfo> {
        let movie = self.movie.as_ref().map(|(_, age)| age);
        let age = if id >= FILMS {
            self.films.get(&id)
        } else {
            movie
        };
        let age = age.ok_or(crysirror_core::Error::NotFound)?;
        let phase = match age {
            0 => MediaPhase::Loading,
            1..=5 => MediaPhase::Playing,
            _ => MediaPhase::Ended,
        };
        Ok(MediaInfo {
            phase,
            position_ms: 0,
            published_frames: *age,
            paused: false,
            frame_ms: 0,
            size: (*age > 0).then_some([320, 200]),
            duration_ms: None,
        })
    }
    fn media_request(&mut self, _: ClientId, request: MediaRequest) -> Outcome<VfsPath> {
        let MediaRequest::Remove { id } = request else {
            panic!("{request:?}")
        };
        if id >= FILMS {
            assert!(self.films.remove(&id).is_some());
            return VfsPath::new(Mount::Asset, &format!("__surface/{id}"));
        }
        assert!(self.movie.take().is_some());
        VfsPath::new(Mount::Asset, PICTURE)
    }
    fn storage(&mut self, client: ClientId) -> Outcome<Arc<dyn ClientStorage>> {
        assert_eq!(client, CLIENT);
        Ok(self.storage.clone())
    }
    fn text_measurement(&mut self, _: ClientId) -> Outcome<Arc<dyn TextMeasurement>> {
        Ok(Arc::new(Font))
    }
    fn upload_rgba(
        &mut self,
        _: ClientId,
        slot: u32,
        width: u32,
        height: u32,
        rgba: &[u8],
    ) -> Outcome<VfsPath> {
        assert_eq!(rgba.len(), (width * height * 4) as usize);
        let path = format!("upload/{slot:x}");
        assert!(self.images.insert(path.clone()), "{path} is used twice");
        VfsPath::new(Mount::Asset, &path)
    }
    fn release_image_resource(&mut self, _: ClientId, path: &str) -> Outcome<()> {
        let used = parts(self).any(|layer| assets(layer).any(|asset| asset == path));
        assert!(!used, "{path} is in use");
        assert!(self.images.remove(path), "{path} was not uploaded");
        Ok(())
    }
    fn submit_engine(&mut self, _: ClientId, _: u32, data: &[u8]) -> Outcome<()> {
        self.submitted += 1;
        let value: serde_json::Value = serde_json::from_slice(data).unwrap();
        for operation in value["layers"].as_array().unwrap() {
            if operation["op"] == "remove" {
                let id = operation["id"].as_u64().unwrap();
                assert!(self.layers.remove(&id).is_some(), "no layer {id}");
                self.layers.retain(|_, layer| layer["parent"] != id);
                continue;
            }
            let layer = &operation["layer"];
            self.layers
                .insert(layer["id"].as_u64().unwrap(), layer.clone());
        }
        for layer in self.layers.values() {
            // Such pictures change, which the inside of a snapshot must not.
            let inner = layer["paint"]["layers"].as_array().into_iter().flatten();
            for asset in inner.flat_map(assets) {
                assert!(!asset.starts_with("__surface/"), "{asset} in a snapshot");
            }
        }
        for layer in parts(self) {
            check(layer);
            for asset in assets(layer) {
                let film = asset.strip_prefix("__surface/");
                let film = film.and_then(|id| id.parse().ok());
                let known = self.images.contains(asset)
                    || asset == PICTURE && self.movie.is_some()
                    || film.is_some_and(|id| self.films.contains_key(&id));
                assert!(known, "{asset} is not uploaded");
            }
        }
        for layer in self.layers.values() {
            if let Some(parent) = layer["parent"].as_u64() {
                assert!(self.layers.contains_key(&parent), "no layer {parent}");
            }
        }
        Ok(())
    }
    fn begin_audio(&mut self, _: ClientId, request: AudioRequest) -> Outcome<u64> {
        let AudioRequest::PlayResident {
            channel,
            source,
            intro,
            parameters,
        } = request
        else {
            panic!("{request:?}")
        };
        let intro = intro.map(|intro| intro.bytes.to_vec());
        self.audio
            .insert(channel, (parameters, source.bytes.to_vec(), intro));
        self.last_ticket += 1;
        self.tickets.insert(self.last_ticket, channel);
        self.waiting.insert(channel, self.last_ticket);
        Ok(self.last_ticket)
    }
    fn submit_audio(&mut self, _: ClientId, request: AudioRequest) -> Outcome<()> {
        match request {
            AudioRequest::Stop { channel, .. } => {
                self.audio.remove(&channel);
                self.waiting.remove(&channel);
            }
            AudioRequest::SetGain { channel, gain, .. } => {
                if let Some((parameters, ..)) = self.audio.get_mut(&channel) {
                    parameters.gain = gain;
                }
            }
            request => panic!("{request:?}"),
        }
        Ok(())
    }
    fn audio_preparation(&mut self, _: ClientId, ticket: u64) -> Outcome<AudioPreparation> {
        if self.poll_error {
            return Err(crysirror_core::Error::Invalid("audio service unavailable"));
        }
        let channel = self.tickets[&ticket];
        // As the shared mixer does it: a sound that was replaced or stopped fails.
        let error = if self.broken {
            Some("no decoder")
        } else if self.waiting.get(&channel) != Some(&ticket) {
            Some("superseded or stopped")
        } else {
            None
        };
        // Every second one takes a frame longer.
        let phase = if error.is_some() {
            AudioPreparePhase::Failed
        } else if self.slow || ticket.is_multiple_of(2) && self.now.is_multiple_of(2) {
            AudioPreparePhase::Pending
        } else {
            AudioPreparePhase::Ready
        };
        Ok(AudioPreparation {
            channel,
            phase,
            error: error.map(str::to_owned),
        })
    }
    fn release_audio(&mut self, _: ClientId, ticket: u64) -> Outcome<()> {
        assert!(self.tickets.remove(&ticket).is_some());
        Ok(())
    }
    fn audio_info(&self, _: ClientId, channel: u32) -> Outcome<Option<AudioPlaybackInfo>> {
        Ok(self
            .audio
            .get(&channel)
            .map(|(parameters, ..)| playing(parameters)))
    }
}

fn playing(parameters: &AudioParameters) -> AudioPlaybackInfo {
    AudioPlaybackInfo {
        source_peak: 0.0,
        source_taps: [0.0; 4],
        balance: AudioBalanceInfo::default(),
        source_playing: true,
        first_pass_complete: false,
        paused: parameters.paused,
        retain_on_finish: false,
        transport_active: true,
        looping: parameters.looping,
        loop_passes: None,
        swap_channels: false,
        age_frames: 0,
        transport_frames: 0,
        stopping: false,
        pausing: false,
        position_frames: 0,
        source_rate: 0,
        source_frames: None,
        output_rate: 0,
        fade_out_frames: 0,
        resume_delay_frames: 0,
        gain: parameters.gain,
        gain_target: parameters.gain,
        gain_fade_frames: 0,
        gain_stop_after_fade: false,
    }
}

/// All layers, also those within others.
fn parts(host: &Computer) -> impl Iterator<Item = &serde_json::Value> {
    host.layers.values().flat_map(|layer| {
        let inner = layer["paint"]["layers"].as_array();
        std::iter::once(layer).chain(inner.into_iter().flatten())
    })
}

/// The images that a layer itself is drawn with.
fn assets(layer: &serde_json::Value) -> impl Iterator<Item = &str> {
    let glyphs = layer["paint"]["glyphs"].as_array().into_iter().flatten();
    let own = [&layer["paint"]["asset"], &layer["filter"]["mask"]["asset"]];
    let all = own
        .into_iter()
        .chain(glyphs.map(|glyph| &glyph["image"]["asset"]));
    all.filter_map(|asset| asset.as_str())
}

/// What `crysirror_scene` asks of the layers that this engine uses.
fn check(layer: &serde_json::Value) {
    let numbers = |value: &serde_json::Value| -> Vec<f64> {
        let values = value.as_array().unwrap().iter();
        values.map(|value| value.as_f64().unwrap()).collect()
    };
    let filter = &layer["filter"];
    for (name, range) in [("multiply", 0.0..=1.0), ("add", -1.0..=1.0)] {
        let parts = filter[name].as_array().into_iter().flatten();
        for part in parts {
            assert!(range.contains(&part.as_f64().unwrap()), "{layer}");
        }
    }
    let rect = numbers(&layer["rect"]);
    let sizes = &rect[2..];
    assert!(sizes.iter().all(|size| *size > 0.0 && *size <= 16384.0));
    let transform = layer["transform"].as_object();
    for value in transform.into_iter().flat_map(|parts| parts.values()) {
        assert!(value.as_f64().unwrap().is_finite());
    }
    if !layer["uv"].is_null() {
        let uv = numbers(&layer["uv"]);
        assert!(uv.iter().all(|part| (0.0..=1.0).contains(part)));
        assert!(uv[0] < uv[2] && uv[1] < uv[3]);
    }
    for glyph in layer["paint"]["glyphs"].as_array().into_iter().flatten() {
        let character = glyph["character"].as_str().unwrap();
        assert!(!character.contains(char::is_control));
        let width = &glyph["cell_width"];
        assert!(width.is_null() || (1..=4096).contains(&width.as_u64().unwrap()));
        if !glyph["image"].is_null() {
            let uv = numbers(&glyph["image"]["uv"]);
            assert!(uv.iter().all(|part| (0.0..=1.0).contains(part)));
        }
    }
}

/// The texts on the screen, line by line.
fn texts(host: &Computer) -> Vec<String> {
    let runs = parts(host).filter_map(|layer| layer["paint"]["glyphs"].as_array());
    let runs = runs.filter(|run| run.iter().all(|glyph| glyph["image"].is_null()));
    let line = |run: &Vec<serde_json::Value>| {
        run.iter()
            .map(|glyph| glyph["character"].as_str().unwrap())
            .collect()
    };
    runs.map(line)
        .filter(|line: &String| !line.is_empty())
        .collect()
}

fn game() -> Computer {
    let code = [
        call("VI", &[int(0), int(1001)]),
        call("SetMovie", &[text(3)]),
        call("SetMovie", &[text(4)]),
        call("B", &[int(1), int(1), int(0), int(10)]),
        call("M", &[int(4), int(30), int(1), int(128)]),
        call("SEP", &[int(2), int(7), int(0), int(1), int(255)]),
        call("SEP", &[int(3), int(99)]),
        call("WN", &[text(1)]),
        call("VV", &[int(1), int(256), int(0), int(0), int(3)]),
        call("SetMessageE", &[text(0), int(0), int(1)]),
        call("EndMessage", &[]),
        call("WR", &[]),
        call("SetWeather", &[int(4), int(0), int(0), int(0), int(50)]),
        call("C", &[int(1), int(1), int(1)]),
        call("CR", &[int(1)]),
        call("BC", &[int(0x80 + 5), int(2), int(0), int(30)]),
        call("NB", &[]),
        call("SetShake", &[int(1), int(4), int(20), int(8), int(8)]),
        call("FB", &[int(20), int(160), int(128), int(60)]),
        call("MS", &[int(10)]),
        call("SES", &[int(2)]),
        call("SetSelectMess", &[text(5)]),
        call("SetSelectMess", &[text(6)]),
        set(global(1), value("SetSelect", &[])),
        call("SetMessageE", &[text(2), int(2), int(1)]),
        call("EndMessage", &[]),
        vec![],
        [global(1), int(1), op(8), common::end()].concat(),
    ];
    let names = &["ああ", "人の名", "いい", "mv01", "mv02", "はい", "いいえ"];
    let same: Vec<u8> = (0..=255).collect();
    let sheet = {
        let mut sheet = tga([3200, 200], 32, [255, 255, 255, 0]);
        for pixel in sheet[18..].chunks_mut(4).step_by(3) {
            pixel[3] = 255;
        }
        sheet
    };
    let picture = |color: [u8; 4]| tga([1280, 720], 24, color);
    let (red, green) = (picture([255, 0, 0, 255]), picture([0, 255, 0, 255]));
    let (body, pattern) = (tga([512, 720], 0, [0, 0, 255, 255]), ramp(1280, 720));
    let files = [("1001.bnr", script(&code)), ("1001.txt", strings(names))];
    let files: Vec<(&str, Vec<u8>)> = vec![
        ("Script.PAK", scripts(&files)),
        (
            "bak.pak",
            kcap(&[("B000100.tga", &red, true), ("B000200.tga", &green, true)]),
        ),
        ("char.pak", kcap(&[("kaz000001.tga", &body, true)])),
        (
            "grp.pak",
            kcap(&[("f0005.bmp", &pattern, true), ("sepia.AMP", &same, false)]),
        ),
        (
            "fnt.pak",
            kcap(&[("本体80.tga", &sheet, true), ("袋影80.tga", &sheet, true)]),
        ),
        (
            "IC/bgm.pak",
            lac(&[
                ("BGM_004_A.OGG", b"OggS start"),
                ("BGM_004_B.OGG", b"OggS rest"),
            ]),
        ),
        ("SE.PAK", lac(&[("SE_0007.WAV", b"RIFF")])),
        ("VOICE.PAK", lac(&[("1001_0003_01.OGG", b"OggS voice")])),
        (
            "mv010.pak",
            b"\x30\x26\xb2\x75 a movie of some bytes".to_vec(),
        ),
    ];
    installed(files)
}

/// A computer with these files in the game's folder.
fn installed(files: Vec<(&str, Vec<u8>)>) -> Computer {
    let computer = Computer::default();
    {
        let mut storage = computer.storage.0.lock().unwrap();
        for (name, data) in files {
            storage.insert(
                VfsPath::new(Mount::Asset, &format!("WA2/{name}")).unwrap(),
                data,
            );
        }
    }
    computer
}

struct Session {
    host: Computer,
    vm: LeafVm,
}

impl Session {
    fn new(host: Computer) -> Self {
        let config = Config {
            root: "WA2".into(),
            font: "default".into(),
            encoding: Edition::Auto,
            lenient: false,
        };
        let vm = LeafVm::new(CLIENT, config).unwrap();
        Self { host, vm }
    }

    fn frame(&mut self, pressed: u64) -> VmYield {
        self.try_frame(pressed).unwrap()
    }

    fn try_frame(&mut self, pressed: u64) -> Outcome<VmYield> {
        self.host.now += 17;
        if let Some((_, age)) = &mut self.host.movie {
            *age += 1;
        }
        for age in self.host.films.values_mut() {
            *age += 1;
        }
        let input = InputFrame {
            buttons_pressed: pressed,
            buttons_down: pressed,
            ..Default::default()
        };
        self.vm.step(&mut self.host, input, 1000)
    }

    fn rest(&mut self, frames: usize) {
        for _ in 0..frames {
            self.frame(0);
        }
    }

    fn until(&mut self, what: &str, test: impl Fn(&Computer) -> bool) {
        for _ in 0..600 {
            if test(&self.host) {
                return;
            }
            self.frame(0);
        }
        panic!(
            "no {what}: {}",
            String::from_utf8_lossy(&self.vm.diagnostics())
        );
    }

    fn start(&mut self) {
        self.rest(3);
        assert!(
            texts(&self.host)
                .iter()
                .any(|line| line.contains("INTRODUCTORY"))
        );
        self.frame(buttons::ENTER);
    }
}

/// Characters that are drawn from the game's font.
fn letters(host: &Computer) -> usize {
    let glyphs = parts(host).filter_map(|layer| layer["paint"]["glyphs"].as_array());
    // Snowflakes are whole images.
    let own = |glyph: &&serde_json::Value| {
        let image = &glyph["image"];
        image["tint"][0] == 255 && image["uv"] != serde_json::json!([0.0, 0.0, 1.0, 1.0])
    };
    glyphs.flatten().filter(own).count()
}

#[test]
fn a_scene_from_start_to_end() {
    let mut session = Session::new(game());
    session.start();
    session.until("movie", |host| host.layers.contains_key(&0x4c44_ffff));
    session.until("end of the movie", |host| host.movie.is_none());
    session.until("music", |host| host.audio.contains_key(&0));
    let (parameters, rest, intro) = &session.host.audio[&0];
    assert_eq!(
        (&rest[..], intro.as_deref()),
        (&b"OggS rest"[..], Some(&b"OggS start"[..]))
    );
    assert!(parameters.looping && parameters.fade_ms == 500.0);
    assert!((parameters.gain / session.host.audio[&18].0.gain - 128.0 / 255.0).abs() < 0.01);
    session.rest(60);
    let shown = letters(&session.host);
    assert!(shown >= 2, "{shown}");
    assert_eq!(session.host.audio[&4].1, b"OggS voice");
    // Nothing moves, so nothing is sent.
    let submitted = session.host.submitted;
    session.rest(20);
    assert_eq!(session.host.submitted, submitted);

    session.frame(buttons::SPACE);
    let mask = |layer: &serde_json::Value| layer["filter"]["mask"]["asset"].is_string();
    session.until("pattern", |host| parts(host).any(mask));
    session.until("choices", |host| letters(host) >= 5);
    assert!(!session.host.audio.contains_key(&0) && !session.host.audio.contains_key(&18));
    assert!(!parts(&session.host).any(mask));
    session.frame(buttons::DOWN);
    session.frame(buttons::ENTER);
    session.rest(60);
    session.frame(buttons::ENTER);
    session.rest(5);
    assert!(
        texts(&session.host)
            .iter()
            .any(|line| line.contains("INTRODUCTORY"))
    );
    let diagnostics: serde_json::Value = serde_json::from_slice(&session.vm.diagnostics()).unwrap();
    let problems: Vec<_> = session.vm.problems().collect();
    assert_eq!(diagnostics["game"]["profile"], "WHITE ALBUM2");
    for wanted in ["movie mv02", "sound 99"] {
        assert!(
            problems.iter().any(|problem| problem == wanted),
            "{problems:?}"
        );
    }
    // Title: the last entry leaves.
    session.frame(buttons::UP);
    assert_eq!(session.frame(buttons::ENTER), VmYield::Halted);
    assert_eq!(session.frame(0), VmYield::Halted);
    assert!(session.host.tickets.is_empty());
    assert!(session.host.audio.is_empty());
}

#[test]
fn a_movie_in_a_slot_is_a_picture_of_the_host() {
    let code = [
        call("SetBmpAvi", &[int(3), text(0), int(9)]),
        call("BC", &[int(5 + 0x80), int(1), int(0), int(20)]),
        call("WaitBmpAvi", &[int(3)]),
        call("SetBmpAvi", &[int(4), text(0), int(9)]),
        call("ReleaseBmp", &[int(4)]),
        call("SetMessageE", &[text(1), int(0), int(1)]),
        call("EndMessage", &[]),
    ];
    let names = strings(&["mv01", "行"]);
    let files = [("1001.bnr", script(&code)), ("1001.txt", names)];
    let files = vec![
        ("Script.PAK", scripts(&files)),
        ("mv010.pak", b"a movie".to_vec()),
    ];
    let mut session = Session::new(installed(files));
    session.start();
    session.until("film", |host| !host.films.is_empty());
    let picture = |host: &Computer| {
        parts(host).any(|layer| assets(layer).any(|asset| asset.starts_with("__surface/")))
    };
    session.until("picture of it", picture);
    assert!(session.host.movie.is_none() && !session.host.layers.contains_key(&0x4c44_ffff));
    session.until("a line", |host| {
        !texts(host).is_empty() || letters(host) > 0
    });
    session.rest(5);
    // The slot keeps the last picture; the other one was let go.
    assert_eq!(session.host.films.len(), 1);
}

#[test]
fn an_older_game_runs_in_its_own_size() {
    use common::older::{A, f, game as folder, say, sdt};
    let code = [
        f("SetMovie", &[A::N(2)]),
        f("M", &[A::N(5)]),
        f("PlayBgmEx", &[A::N(1), A::N(10)]),
        f("WaitFrame", &[A::N(5)]),
        f("StopBgmEx", &[A::N(1)]),
        f("B", &[A::N(1), A::N(10), A::N(0), A::N(20)]),
        f("C", &[A::N(1), A::N(1), A::N(1)]),
        f("V", &[A::N(128 + 5), A::N(1), A::N(0), A::N(20)]),
        f("C", &[A::N(1), A::N(1), A::N(1)]),
        f("VV", &[A::N(2), A::N(-1), A::N(-1), A::N(1)]),
        say("ある日。", 1),
        f(
            "SetAvi",
            &[A::N(0), A::N(4), A::N(400), A::N(300), A::S("small.avi")],
        ),
        f("WaitAvi", &[]),
        f("ResetAvi", &[]),
        f("GameEnd", &[]),
    ];
    let folder = folder(&[("EV_0301MORNING", sdt(&code))]);
    let folder = folder
        .with("mov/TH2_TR_800.avi", b"a movie".to_vec())
        .with("mov/TH2_TR_640.avi", b"small".to_vec())
        .with("mov/small.avi", b"in a slot".to_vec());
    let files = folder
        .names
        .iter()
        .map(|name| (&**name, folder.data[name].clone()));
    let mut session = Session::new(installed(files.collect()));
    session.rest(3);
    let shown = |host: &Computer, text: &str| texts(host).iter().any(|line| line.contains(text));
    assert!(shown(&session.host, "ToHeart2"));
    session.frame(buttons::ENTER);
    session.rest(1);
    assert!(session.host.typed.is_none(), "no name is selected");
    session.frame(buttons::UP);
    session.rest(1);
    session.host.typed.as_mut().unwrap().push_str("青x");
    // A space writes, and does not go on.
    session.frame(buttons::SPACE);
    session.rest(1);
    assert!(shown(&session.host, "タカ青ｘ"));
    session.frame(buttons::BACKSPACE);
    session.rest(1);
    assert!(shown(&session.host, "タカ青＿"));
    session.frame(buttons::DOWN);
    session.rest(1);
    assert!(session.host.typed.is_none());
    session.frame(buttons::ENTER);
    session.until("movie", |host| host.layers.contains_key(&0x4c44_ffff));
    let (movie, _) = session.host.movie.as_ref().unwrap();
    assert_eq!(movie.len().unwrap(), 7, "the largest one");
    let black = &session.host.layers[&(0x4c44_ffff - 1)]["rect"];
    assert_eq!(black[2].as_f64(), Some(800.0));
    session.until("end of the movie", |host| host.movie.is_none());
    session.until("music", |host| host.audio.contains_key(&0));
    assert_eq!(session.host.audio[&0].1, b"OggS rest");
    session.until("the other stream", |host| {
        host.audio.values().any(|(_, data, _)| data == b"OggS map")
    });
    session.until("end of the stream", |host| {
        !host.audio.values().any(|(_, data, _)| data == b"OggS map")
    });
    let mask = |layer: &serde_json::Value| layer["filter"]["mask"]["asset"].is_string();
    session.until("pattern", |host| parts(host).any(mask));
    session.until("line", |host| shown(host, "ある日。"));
    let voice = |host: &Computer| {
        host.audio
            .values()
            .any(|(_, data, _)| data == b"OggS voice")
    };
    assert!(voice(&session.host));
    session.rest(60);
    let submitted = session.host.submitted;
    session.frame(buttons::F5);
    session.rest(200);
    assert!(session.host.submitted > submitted);
    let saved: Vec<_> = {
        let files = session.host.storage.0.lock().unwrap();
        let saves = files.keys().filter(|path| path.mount() == Mount::Save);
        saves.map(|path| path.relative().to_owned()).collect()
    };
    assert_eq!(saved.len(), 3, "{saved:?}");
    assert!(saved.iter().any(|p| p == "leaf/Sys.sav"));
    session.frame(buttons::ENTER);
    session.until("film", |host| !host.films.is_empty());
    session.until("title", |host| shown(host, "ToHeart2"));
    assert!(session.host.films.is_empty());
    let diagnostics: serde_json::Value = serde_json::from_slice(&session.vm.diagnostics()).unwrap();
    assert_eq!(diagnostics["game"]["profile"], "ToHeart2");
}

#[test]
fn saves_stay_in_the_save_mount() {
    let mut session = Session::new(game());
    session.start();
    session.until("movie", |host| host.movie.is_some());
    session.frame(buttons::MOUSE_LEFT);
    assert!(session.host.movie.is_none(), "a click ends a movie");
    session.until("a line", |host| letters(host) >= 2);
    session.rest(60);
    session.frame(buttons::F5);
    session.rest(3);
    let saved = |session: &Session| {
        let files = session.host.storage.0.lock().unwrap();
        let saves = files.keys().filter(|path| path.mount() == Mount::Save);
        saves
            .map(|path| path.relative().to_owned())
            .collect::<Vec<_>>()
    };
    assert_eq!(saved(&session), ["leaf/save00.json", "leaf/system.json"]);
    session.frame(buttons::ENTER);
    session.rest(20);
    session.frame(buttons::F9);
    session.rest(60);
    assert!(letters(&session.host) >= 2);
    assert!(session.host.audio.contains_key(&0), "music comes back");

    let host = Computer {
        storage: session.host.storage.clone(),
        ..Default::default()
    };
    let mut session = Session::new(host);
    session.rest(2);
    session.frame(buttons::DOWN);
    session.frame(buttons::ENTER);
    session.rest(2);
    session.frame(buttons::ENTER);
    session.rest(60);
    assert!(letters(&session.host) >= 2);
}

#[test]
fn a_sound_that_cannot_be_decoded_is_an_error() {
    let mut session = Session::new(game());
    session.start();
    session.until("music", |host| host.audio.contains_key(&0));
    session.host.broken = true;
    let error = (0..5).find_map(|_| session.try_frame(0).err());
    assert!(error.unwrap().to_string().contains("no decoder"));
    assert!(session.host.tickets.is_empty());
    assert!(session.host.audio.is_empty());
    assert_eq!(session.frame(0), VmYield::Halted);
}

#[test]
fn a_service_error_releases_even_the_unpolled_effects() {
    let mut session = Session::new(game());
    session.start();
    session.host.slow = true;
    session.until("music and effect", |h| h.tickets.len() >= 2);
    session.host.poll_error = true;
    let error = session.try_frame(0).unwrap_err();
    assert!(error.to_string().contains("audio service unavailable"));
    assert!(session.host.tickets.is_empty());
    assert!(session.host.waiting.is_empty());
    assert!(session.host.audio.is_empty());
    assert_eq!(session.frame(0), VmYield::Halted);
}

#[test]
fn other_folders_are_refused() {
    let mut session = Session::new(Computer::default());
    let error = session.try_frame(0).unwrap_err().to_string();
    assert!(error.contains("Leaf"), "{error}");
}
