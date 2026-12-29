// SPDX-License-Identifier: MPL-2.0
//! Runs the adapter on a small host of its own with constructed files.
mod common;

use common::{cat, cps, file, lnk, m, n, prt, script, waf};
use crysirror_core::{
    path::{Mount, VfsPath},
    service::{
        AssetReader, AudioBalanceInfo, AudioParameters, AudioPlaybackInfo, AudioPreparation,
        AudioPreparePhase, AudioRequest, ClientStorage, FileSystem, HostServices, InputFrame,
        MediaInfo, MediaPhase, MediaRequest, MediaSourceOptions, MemoryAssetReader,
        SessionSeedMaterial, SessionSeedQuery, SessionSeedSource, SessionSeedState, TextExtent,
        TextMeasurement, buttons,
    },
    state::{ClientId, Command},
    vm::{VmAdapter, VmYield},
};
use crysirror_kid::{
    adapter::{Config, KidVm, program_keys},
    text::Encoding,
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
    fn measure_simple(&self, font: &str, size: f32, _: &str) -> Outcome<TextExtent> {
        assert_eq!(font, "default");
        Ok(TextExtent {
            advance: size / 2.0,
            line_height: size,
            ascent: size * 0.8,
            descent: size * 0.2,
        })
    }
}

/// Keeps layers and sounds the way a host would.
#[derive(Default)]
struct Computer {
    now: u64,
    storage: Arc<Storage>,
    images: BTreeSet<String>,
    layers: BTreeMap<u64, serde_json::Value>,
    submitted: usize,
    /// Parameters and size of what each channel plays.
    audio: BTreeMap<u32, (AudioParameters, usize)>,
    /// The channels of tickets, and which ticket each channel waits for.
    tickets: BTreeMap<u64, u32>,
    waiting: BTreeMap<u32, u64>,
    last_ticket: u64,
    broken: bool,
    /// Prepares nothing.
    slow: bool,
    /// The running movie and how often it was asked for.
    movie: Option<(Arc<dyn AssetReader>, u64)>,
}

const PICTURE: &str = "__surface/movie";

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

impl HostServices for Computer {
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
        _: u32,
        source: Arc<dyn AssetReader>,
        options: MediaSourceOptions,
    ) -> Outcome<VfsPath> {
        assert!(options.audio && !options.looping);
        self.movie = Some((source, 0));
        VfsPath::new(Mount::Asset, PICTURE)
    }
    fn media_info(&self, _: ClientId, _: u32) -> Outcome<MediaInfo> {
        let (_, age) = self.movie.as_ref().ok_or(crysirror_core::Error::NotFound)?;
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
        assert!(matches!(request, MediaRequest::Remove { .. }));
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
        let used = parts(self).any(|layer| layer["paint"]["asset"] == path);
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
        for layer in parts(self) {
            check(layer);
            if let Some(asset) = layer["paint"]["asset"].as_str() {
                let known = self.images.contains(asset) || asset == PICTURE && self.movie.is_some();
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
            intro: None,
            parameters,
        } = request
        else {
            panic!("{request:?}")
        };
        assert!(source.bytes.starts_with(b"RIFF"));
        self.audio.insert(channel, (parameters, source.bytes.len()));
        self.last_ticket += 1;
        self.tickets.insert(self.last_ticket, channel);
        self.waiting.insert(channel, self.last_ticket);
        Ok(self.last_ticket)
    }
    fn submit_audio(&mut self, _: ClientId, request: AudioRequest) -> Outcome<()> {
        match request {
            AudioRequest::Stop { channel, fade_ms } => {
                assert_eq!(fade_ms, 0.0);
                self.audio.remove(&channel);
                self.waiting.remove(&channel);
            }
            AudioRequest::SetGain { channel, gain, .. } => {
                if let Some((parameters, _)) = self.audio.get_mut(&channel) {
                    parameters.gain = gain;
                }
            }
            request => panic!("{request:?}"),
        }
        Ok(())
    }
    fn audio_preparation(&mut self, _: ClientId, ticket: u64) -> Outcome<AudioPreparation> {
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
            .map(|(parameters, _)| playing(parameters)))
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

/// What `crysirror_scene` asks of the layers that this engine uses.
fn check(layer: &serde_json::Value) {
    let numbers = |value: &serde_json::Value| -> Vec<f64> {
        let values = value.as_array().unwrap().iter();
        values.map(|value| value.as_f64().unwrap()).collect()
    };
    let rect = numbers(&layer["rect"]);
    let sizes = &rect[2..];
    assert!(sizes.iter().all(|size| *size > 0.0 && *size <= 16384.0));
    if !layer["uv"].is_null() {
        let uv = numbers(&layer["uv"]);
        assert!(uv.iter().all(|part| (0.0..=1.0).contains(part)));
        assert!(uv[0] < uv[2] && uv[1] < uv[3]);
    }
    for glyph in layer["paint"]["glyphs"].as_array().into_iter().flatten() {
        let character = glyph["character"].as_str().unwrap();
        assert!(!character.contains(char::is_control));
        assert!((1..=4096).contains(&glyph["cell_width"].as_u64().unwrap()));
    }
}

/// The texts on the screen, line by line.
fn texts(host: &Computer) -> Vec<String> {
    let runs = parts(host).filter_map(|layer| layer["paint"]["glyphs"].as_array());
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
    let sound = |name: &[u8], channel: u8| cat(&[&[0x10, 0x05], name, &[0], &n(channel), &m(50)]);
    let event = cat(&[
        &[0x10, 0x0c],
        &file(0),
        &n(0),
        &n(1),
        &[0x10, 0x03],
        &n(2),
        &m(80),
        &sound(b"rainL", 0),
        &sound(b"bell", 1),
        &[0x10, 0x19, 0xff, 0, 0],
        &[0x10, 0x29], // extras overlay disabled by default
        &[0x10, 0x39],
        b"OPMOV\0",
        &[0x10, 0x0c],
        &file(1),
        &n(0),
        &n(1),
        &[0x10, 0x05],
        b"gone\0",
        &n(1),
        &m(50),
        &[0x10, 0x04],
        &[0x10, 0x19, 0xff, 1, 0],
        &[0, 6],
    ]);
    let talks = [
        cat(&[&[0x0d], b"V1\0", b"Hello", &[2, 3]]),
        cat(&[b"Bye", &[2, 3]]),
    ];
    let start = script(&[event], &talks, &["BG1", "BG2"]);
    let image = cps(&prt(0x65, 24, [1, 1], &[1, 2, 3, 0], false), 1, 0x10);
    let waf = waf();
    let host = Computer::default();
    let files = [
        ("Game/SCRIPT.DAT", lnk(&[("op00.scr", &start, true)])),
        (
            "Game/bg.dat",
            lnk(&[("bg1.cps", &image, false), ("bg2.cps", &image, false)]),
        ),
        ("Game/chara.dat", lnk(&[])),
        ("Game/voice.dat", lnk(&[("v1.waf", &waf, false)])),
        (
            "Game/se.dat",
            lnk(&[("rainl.waf", &waf, false), ("bell.waf", &waf, false)]),
        ),
        ("Game/bgm.dat", lnk(&[("bgm02.waf", &waf, false)])),
    ];
    for (path, data) in files {
        let path = VfsPath::new(Mount::Asset, path).unwrap();
        host.storage.0.lock().unwrap().insert(path, data);
    }
    host
}

struct Desk {
    host: Computer,
    vm: KidVm,
}

impl Desk {
    fn new(host: Computer) -> Self {
        let config = Config {
            root: "Game".into(),
            font: "default".into(),
            encoding: Encoding::Japanese,
            lenient: true,
            native: false,
        };
        let vm = KidVm::new(CLIENT, config).unwrap();
        Self { host, vm }
    }

    /// A frame later, with these buttons pressed.
    fn press(&mut self, pressed: u64) -> Outcome<VmYield> {
        self.host.now += 17;
        if let Some((_, age)) = &mut self.host.movie {
            *age += 1;
        }
        let input = InputFrame {
            buttons_down: pressed,
            buttons_pressed: pressed,
            pointer_x: 5,
            pointer_y: 5,
        };
        self.vm.step(&mut self.host, input, 1)
    }

    fn frames(&mut self, count: usize) {
        for _ in 0..count {
            assert_eq!(self.press(0).unwrap(), VmYield::WaitForInput);
        }
    }
}

#[test]
fn a_game_runs_from_title_to_title() {
    let mut desk = Desk::new(game());
    desk.frames(2);
    assert!(texts(&desk.host).contains(&"はじめから".to_owned()));
    let submitted = desk.host.submitted;
    desk.frames(5);
    assert_eq!(desk.host.submitted, submitted, "nothing changed");

    desk.press(buttons::ENTER).unwrap();
    desk.frames(20);
    assert_eq!(texts(&desk.host), ["Hello"]);
    assert_eq!(desk.host.images.len(), 1);
    let playing: Vec<_> = desk
        .host
        .audio
        .iter()
        .map(|(channel, (parameters, _))| (*channel, parameters.gain, parameters.looping))
        .collect();
    let expected = [
        (0, 0.8, true),
        (1, 0.5, true),
        (2, 0.5, false),
        (4, 1.0, false),
    ];
    assert_eq!(playing, expected);
    assert!(
        desk.host.tickets.is_empty(),
        "every sound is ready and released"
    );

    // Save in the first slot and go back.
    for button in [
        buttons::MOUSE_RIGHT,
        buttons::WHEEL_DOWN,
        buttons::ENTER,
        buttons::ENTER,
        buttons::ESCAPE,
        buttons::ESCAPE,
    ] {
        desk.press(button).unwrap();
    }
    assert_eq!(texts(&desk.host), ["Hello"]);

    // The movie is not there, so the story goes on behind it.
    desk.press(buttons::MOUSE_LEFT).unwrap();
    desk.frames(20);
    assert_eq!(texts(&desk.host), ["Bye"]);
    assert_eq!(desk.host.images.len(), 1, "the first image is released");
    let channels: Vec<_> = desk.host.audio.keys().copied().collect();
    assert_eq!(channels, [1], "music, voice and a missing sound are silent");
    let problems: Vec<_> = desk.vm.problems().collect();
    assert_eq!(problems.len(), 2, "{problems:?}");
    assert!(problems[0].contains("OPMOV"));

    // A new session finds the save.
    let host = Computer {
        storage: desk.host.storage,
        ..Default::default()
    };
    let mut desk = Desk::new(host);
    desk.frames(1);
    for button in [buttons::DOWN, buttons::ENTER, buttons::ENTER] {
        desk.press(button).unwrap();
    }
    assert_eq!(texts(&desk.host), ["Hello"]);

    // Holding the key skips, but stops before text that was not read.
    let read_before = desk.vm.problems().count();
    for _ in 0..30 {
        desk.host.now += 17;
        let input = InputFrame {
            buttons_down: buttons::CTRL,
            pointer_x: 5,
            pointer_y: 5,
            ..Default::default()
        };
        desk.vm.step(&mut desk.host, input, 1).unwrap();
    }
    assert!(desk.vm.problems().count() > read_before);
    assert_eq!(texts(&desk.host), ["Bye"]);

    // Out through the menu and the title.
    let mut last = VmYield::WaitForInput;
    for button in [
        buttons::ESCAPE,
        buttons::UP,
        buttons::ENTER,
        buttons::UP,
        buttons::ENTER,
    ] {
        last = desk.press(button).unwrap();
    }
    assert_eq!(last, VmYield::Halted);
    assert_eq!(desk.press(0).unwrap(), VmYield::Halted);
}

#[test]
fn a_movie_covers_the_story_until_it_ends_or_is_clicked() {
    for clicked in [false, true] {
        let host = game();
        let path = VfsPath::new(Mount::Asset, "Game/Movie/OPMOV.E17").unwrap();
        let data = vec![0xff, 0, 1, 0xba, 9];
        host.storage.0.lock().unwrap().insert(path, data);
        let mut desk = Desk::new(host);
        desk.frames(1);
        desk.press(buttons::ENTER).unwrap();
        desk.frames(20);
        desk.press(buttons::MOUSE_LEFT).unwrap();
        while desk.host.movie.is_none() {
            desk.press(0).unwrap();
        }
        let mut head = [1; 5];
        desk.host
            .movie
            .as_ref()
            .unwrap()
            .0
            .read_at(0, &mut head)
            .unwrap();
        assert_eq!(head, [0, 0, 1, 0xba, 9]);
        desk.frames(3);
        let top = desk.host.layers.values().max_by_key(|layer| {
            let order = |i: usize| layer["order"][i].as_i64();
            [order(0), order(1)]
        });
        let top = top.unwrap();
        assert_eq!(top["paint"]["asset"], PICTURE);
        assert_eq!(top["rect"], serde_json::json!([0.0, 50.0, 800.0, 500.0]));
        if clicked {
            desk.press(buttons::MOUSE_LEFT).unwrap();
            assert!(desk.host.movie.is_none());
        }
        desk.frames(20);
        assert!(desk.host.movie.is_none());
        assert_eq!(texts(&desk.host), ["Bye"]);
        assert!(!desk.vm.problems().any(|problem| problem.contains("movie")));
    }
}

/// Text may be skipped faster than the host prepares its sounds.
#[test]
fn a_sound_may_be_stopped_before_it_is_ready() {
    let mut desk = Desk::new(game());
    desk.host.slow = true;
    desk.frames(1);
    desk.press(buttons::ENTER).unwrap();
    desk.frames(20);
    let waiting = |desk: &Desk| desk.host.tickets.values().copied().collect::<BTreeSet<_>>();
    assert_eq!(waiting(&desk), BTreeSet::from([0, 1, 2, 4]));
    desk.press(buttons::MOUSE_LEFT).unwrap();
    desk.frames(20);
    assert_eq!(texts(&desk.host), ["Bye"]);
    assert_eq!(waiting(&desk), BTreeSet::from([1]));
}

#[test]
fn a_sound_that_the_host_cannot_prepare_is_an_error() {
    let mut desk = Desk::new(game());
    desk.host.broken = true;
    desk.frames(1);
    desk.press(buttons::ENTER).unwrap();
    let error = desk.press(0).unwrap_err().to_string();
    assert!(error.contains("no decoder"), "{error}");
}

#[test]
fn a_folder_without_the_game_is_an_error() {
    let mut desk = Desk::new(Computer::default());
    assert!(desk.press(0).is_err());
}

#[test]
fn buttons_take_the_program_bits() {
    assert_eq!(program_keys(0), 0);
    // Enter is in the entries of bits 4, 8 and 22, the left button in 4, 7 and 8.
    assert_eq!(program_keys(buttons::ENTER), 1 << 4 | 1 << 8 | 1 << 22);
    assert_eq!(program_keys(buttons::MOUSE_LEFT), 1 << 4 | 1 << 7 | 1 << 8);
    assert_eq!(program_keys(buttons::UP | buttons::CTRL), 1 << 2 | 1 << 6);
    // The wheel adds `0x10001000` and `0x20002000`.
    assert_eq!(program_keys(buttons::WHEEL_UP), 0x1000_1000);
    assert_eq!(program_keys(buttons::WHEEL_DOWN), 0x2000_2000);
}
