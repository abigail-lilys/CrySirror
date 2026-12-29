// SPDX-License-Identifier: MPL-2.0
//! Runs the adapter on a small host of its own with the made-up game.

mod common;

use common::*;
use crysirror_core::{
    path::{Mount, VfsPath},
    service::{
        AssetReader, AudioBalanceInfo, AudioParameters, AudioPlaybackInfo, AudioPreparation,
        AudioPreparePhase, AudioRequest, CivilTime, CivilTimeQuery, CivilTimeState, ClientStorage,
        FileSystem, HostServices, InputFrame, MediaInfo, MediaPhase, MediaRequest,
        MediaSourceOptions, MemoryAssetReader, SessionSeedMaterial, SessionSeedQuery,
        SessionSeedSource, SessionSeedState, buttons as key,
    },
    state::{ClientId, Command},
    vm::{VmAdapter, VmYield},
};
use crysirror_mages::{
    adapter::{Config, MagesVm},
    archive::ARCHIVES,
    files,
    sound::channel,
};
use serde_json::Value;
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{Arc, Mutex},
};

type Outcome<T> = crysirror_core::Result<T>;

const CLIENT: ClientId = ClientId(3);
const PICTURE: &str = "__surface/movie";
const MOVIE: u32 = 2;
const TRACK: u32 = 4;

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
        let files = self.0.lock().unwrap();
        let files = files.keys().filter(|path| path.mount() == mount);
        let names = files.filter_map(|path| path.relative().strip_prefix(dir)?.strip_prefix('/'));
        let names: BTreeSet<_> = names.filter_map(|name| name.split('/').next()).collect();
        Ok(names.into_iter().map(str::to_owned).collect())
    }
    fn open_read(&self, path: &VfsPath) -> Outcome<Arc<dyn AssetReader>> {
        Ok(Arc::new(MemoryAssetReader(self.read(path)?.into())))
    }
    fn remove(&self, _: &VfsPath) -> Outcome<()> {
        unreachable!()
    }
}

/// Keeps layers and sounds the way a host would.
#[derive(Default)]
struct Computer {
    now: u64,
    storage: Arc<Storage>,
    images: BTreeSet<String>,
    layers: BTreeMap<u64, Value>,
    /// Operations so far.
    changes: usize,
    audio: BTreeMap<u32, AudioParameters>,
    /// The channels of sounds that are not prepared yet.
    tickets: BTreeMap<u64, u32>,
    last_ticket: u64,
    fail_channel: Option<u32>,
    delay_voice: bool,
    voice_started: Option<u64>,
    /// How often the movie was asked for.
    movie: Option<u64>,
}

struct Ready;

impl SessionSeedQuery for Ready {
    fn client(&self) -> ClientId {
        CLIENT
    }
    fn poll(&mut self) -> Outcome<SessionSeedState> {
        let (client, words) = (CLIENT, vec![0, 1]);
        Ok(SessionSeedState::Ready(SessionSeedMaterial {
            client,
            words,
        }))
    }
    fn cancel(&mut self) {}
}

impl CivilTimeQuery for Ready {
    fn client(&self) -> ClientId {
        CLIENT
    }
    fn poll(&mut self) -> Outcome<CivilTimeState> {
        let time = CivilTime::from_unix_ms(CLIENT, 1_800_000_000_000, 0);
        Ok(CivilTimeState::Ready(time.unwrap()))
    }
}

impl FileSystem for Computer {
    fn read(&mut self, _: ClientId, _: &VfsPath) -> Outcome<Vec<u8>> {
        unreachable!()
    }
    fn write_atomic(&mut self, _: ClientId, _: &VfsPath, _: &[u8]) -> Outcome<()> {
        unreachable!()
    }
}

/// Every asset path within a layer.
fn assets(value: &Value, found: &mut Vec<String>) {
    if let Some(list) = value.as_array() {
        list.iter().for_each(|value| assets(value, found));
    }
    if let Some(object) = value.as_object() {
        for (name, value) in object {
            match value.as_str() {
                Some(path) if name == "asset" || name == "texture" => found.push(path.into()),
                _ => assets(value, found),
            }
        }
    }
}

impl Computer {
    fn shown(&self) -> Vec<String> {
        let mut found = Vec::new();
        self.layers
            .values()
            .for_each(|layer| assets(layer, &mut found));
        found
    }
}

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
        Ok(Box::new(Ready))
    }
    fn begin_civil_time(&mut self, _: ClientId) -> Outcome<Box<dyn CivilTimeQuery>> {
        Ok(Box::new(Ready))
    }
    fn media_reader(
        &mut self,
        _: ClientId,
        _: u32,
        source: Arc<dyn AssetReader>,
        options: MediaSourceOptions,
    ) -> Outcome<VfsPath> {
        assert!(options.audio && !options.looping && source.len()? > 0);
        self.movie = Some(0);
        VfsPath::new(Mount::Asset, PICTURE)
    }
    fn media_info(&self, _: ClientId, _: u32) -> Outcome<MediaInfo> {
        let age = self.movie.ok_or(crysirror_core::Error::NotFound)?;
        let phase = match age {
            0 => MediaPhase::Loading,
            1..=5 => MediaPhase::Playing,
            _ => MediaPhase::Ended,
        };
        Ok(MediaInfo {
            phase,
            position_ms: 0,
            published_frames: age,
            paused: false,
            frame_ms: 0,
            size: (age > 0).then_some([320, 200]),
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
        assert!(
            !self.shown().iter().any(|shown| shown == path),
            "{path} is in use"
        );
        assert!(self.images.remove(path), "{path} was not uploaded");
        Ok(())
    }
    fn submit_engine(&mut self, _: ClientId, _: u32, data: &[u8]) -> Outcome<()> {
        let value: Value = serde_json::from_slice(data).unwrap();
        for operation in value["layers"].as_array().unwrap() {
            self.changes += 1;
            if operation["op"] == "remove" {
                let id = operation["id"].as_u64().unwrap();
                assert!(self.layers.remove(&id).is_some(), "no layer {id}");
            } else {
                let layer = operation["layer"].clone();
                self.layers.insert(layer["id"].as_u64().unwrap(), layer);
            }
        }
        for path in self.shown() {
            let known = self.images.contains(&path) || path == PICTURE && self.movie.is_some();
            assert!(known, "{path} is not uploaded");
        }
        Ok(())
    }
    fn begin_audio(&mut self, _: ClientId, request: AudioRequest) -> Outcome<u64> {
        let (channel, parameters) = match request {
            AudioRequest::Play {
                channel,
                source,
                intro: None,
                parameters,
            } => {
                assert_eq!(channel, channel::MUSIC as u32);
                assert_eq!(
                    &*source.bytes,
                    sound().as_slice(),
                    "ADX must reach the worker encoded"
                );
                (channel, parameters)
            }
            AudioRequest::PlayResident {
                channel,
                intro: None,
                parameters,
                ..
            } => {
                assert_ne!(channel, channel::MUSIC as u32);
                (channel, parameters)
            }
            _ => panic!("{request:?}"),
        };
        self.audio.insert(channel, parameters);
        self.last_ticket += 1;
        self.tickets.insert(self.last_ticket, channel);
        Ok(self.last_ticket)
    }
    fn submit_audio(&mut self, _: ClientId, request: AudioRequest) -> Outcome<()> {
        match request {
            AudioRequest::Stop { channel, .. } => {
                self.audio.remove(&channel);
            }
            AudioRequest::SetGain { .. } => {}
            request => panic!("{request:?}"),
        }
        Ok(())
    }
    fn audio_preparation(&mut self, _: ClientId, ticket: u64) -> Outcome<AudioPreparation> {
        let channel = self.tickets[&ticket];
        if channel == channel::VOICE as u32 {
            if self.delay_voice {
                return Ok(AudioPreparation {
                    channel,
                    phase: AudioPreparePhase::Pending,
                    error: None,
                });
            }
            self.voice_started = Some(self.now);
        }
        let failed = self.fail_channel == Some(channel);
        if failed {
            self.audio.remove(&channel);
        }
        Ok(AudioPreparation {
            channel,
            phase: if failed {
                AudioPreparePhase::Failed
            } else {
                AudioPreparePhase::Ready
            },
            error: failed.then(|| "missing decoder".to_owned()),
        })
    }
    fn release_audio(&mut self, _: ClientId, ticket: u64) -> Outcome<()> {
        assert!(self.tickets.remove(&ticket).is_some());
        Ok(())
    }
    fn audio_info(&self, _: ClientId, channel: u32) -> Outcome<Option<AudioPlaybackInfo>> {
        Ok(self.audio.get(&channel).map(|parameters| {
            let mut info = playing(parameters);
            if channel == channel::VOICE as u32 {
                let start = self
                    .voice_started
                    .expect("the preparation is still pending");
                // Keep the source live on its final frame until the test ends it.
                info.position_frames = ((self.now - start) * 22050 / 1000).min(22049);
            }
            info
        }))
    }
}

fn playing(parameters: &AudioParameters) -> AudioPlaybackInfo {
    AudioPlaybackInfo {
        source_peak: 0.0,
        source_taps: [0.0; 4],
        balance: AudioBalanceInfo::default(),
        source_playing: true,
        first_pass_complete: false,
        paused: false,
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
        source_rate: 22050,
        source_frames: Some(22050),
        output_rate: 48000,
        fade_out_frames: 0,
        resume_delay_frames: 0,
        gain: parameters.gain,
        gain_target: parameters.gain,
        gain_fade_frames: 0,
        gain_stop_after_fade: false,
    }
}

struct Machine {
    vm: MagesVm,
    host: Computer,
}

impl Machine {
    fn new() -> Self {
        let mut game = game();
        let story = story(|script| {
            script.put(0x00, 0x21, &[B(1), E(TRACK as i32)]);
            script.put(0x01, 0x27, &[B(0), B(0), E(MOVIE as i32), E(1)]);
            script.put(0x01, 0x28, &[B(0)]);
            script.put(0x10, 0x22, &[B(5)]);
        });
        game.files.insert((files::Mount::Script, STORY), story);
        game.files
            .insert((files::Mount::Movie, MOVIE), b"movie".to_vec());
        game.files.insert((files::Mount::Music, TRACK), sound());
        let host = Computer {
            storage: storage_for(&game),
            ..Default::default()
        };
        let root = "game".to_owned();
        let vm = MagesVm::new(CLIENT, Config { root }).unwrap();
        Self { vm, host }
    }

    fn step(&mut self, buttons: u64) -> VmYield {
        self.host.now += 17;
        self.host.movie = self.host.movie.map(|age| age + 1);
        let input = InputFrame {
            buttons_down: buttons,
            buttons_pressed: buttons,
            ..Default::default()
        };
        self.vm.step(&mut self.host, input, 0).unwrap()
    }

    fn until(&mut self, what: &str, holds: impl Fn(&Self) -> bool) {
        for _ in 0..1000 {
            if holds(self) {
                return;
            }
            assert_eq!(self.step(0), VmYield::WaitForInput, "{what} did not come");
        }
        panic!("{what} did not come");
    }

    fn plays(&self, channel: usize) -> bool {
        self.host.audio.contains_key(&(channel as u32))
    }
}

#[test]
fn the_player_gets_pictures_sound_and_a_movie() {
    let mut machine = Machine::new();
    machine.until("the movie", |machine| {
        machine.host.shown().iter().any(|path| path == PICTURE)
    });
    // As large as fits, in the middle.
    let movie = machine
        .host
        .layers
        .values()
        .find(|layer| layer["paint"]["asset"] == PICTURE);
    let rect: Vec<_> = (0..4)
        .map(|part| movie.unwrap()["rect"][part].as_f64().unwrap())
        .collect();
    assert_eq!(rect, [64.0, 0.0, 1152.0, 720.0]);
    let music = &machine.host.audio[&(channel::MUSIC as u32)];
    assert_eq!(
        (music.looping, music.loop_start, music.loop_end),
        (true, 32, Some(64))
    );

    machine.until("the voice", |machine| machine.plays(channel::VOICE));
    assert!(machine.host.movie.is_none(), "the movie was not put away");
    // Then only the icon that waits for the reader changes.
    (0..200).for_each(|_| assert_eq!(machine.step(0), VmYield::WaitForInput));
    let before = machine.host.changes;
    (0..200).for_each(|_| assert_eq!(machine.step(0), VmYield::WaitForInput));
    assert_eq!(machine.host.changes - before, 200);
    assert!(machine.plays(channel::VOICE), "the voice was cut off");

    machine.host.audio.remove(&(channel::VOICE as u32));
    machine.step(0);
    let mut ended = false;
    for frame in 0..2000 {
        let buttons = if frame % 40 == 0 {
            key::ENTER | key::DOWN
        } else {
            0
        };
        if machine.step(buttons) == VmYield::Halted {
            ended = true;
            break;
        }
    }
    assert!(ended, "the story did not end");
    assert!(machine.host.tickets.is_empty());
    assert!(machine.host.audio.is_empty());
    let problems: Vec<_> = machine.vm.problems().collect();
    assert_eq!(
        problems,
        ["these are not the scripts of Memories Off 6 ~T-Wave~"]
    );
}

#[test]
fn failed_music_is_reported_while_the_script_keeps_playing_voice() {
    let mut machine = Machine::new();
    machine.host.fail_channel = Some(channel::MUSIC as u32);
    machine.until("the voice", |machine| machine.plays(channel::VOICE));
    machine.step(0);
    assert!(!machine.plays(channel::MUSIC));
    assert!(machine.plays(channel::VOICE));
    assert!(machine.host.tickets.is_empty());
    assert!(machine.vm.problems().any(|p| p.contains("missing decoder")));
}

#[test]
fn decoder_delay_keeps_the_first_line_and_its_wait_icon_in_sync() {
    for fail in [false, true] {
        let mut machine = Machine::new();
        machine.host.delay_voice = true;
        machine.until("voice request", |m| m.plays(channel::VOICE));
        for _ in 0..180 {
            machine.step(0);
        }
        let before = machine.host.changes;
        for _ in 0..60 {
            machine.step(0);
        }
        assert_eq!(
            machine.host.changes, before,
            "wait icon started before decoding"
        );
        assert!(
            machine
                .host
                .tickets
                .values()
                .any(|&ch| ch == channel::VOICE as u32)
        );
        if fail {
            machine.host.fail_channel = Some(channel::VOICE as u32);
        }
        machine.host.delay_voice = false;
        for _ in 0..180 {
            machine.step(0);
        }
        assert!(machine.host.tickets.is_empty());
        assert_eq!(machine.plays(channel::VOICE), !fail);
        assert_eq!(
            machine.vm.problems().any(|p| p.contains("missing decoder")),
            fail
        );
        let before = machine.host.changes;
        for _ in 0..60 {
            machine.step(0);
        }
        assert_eq!(machine.host.changes - before, 60, "wait icon did not start");
    }
}

fn storage_for(game: &Game) -> Arc<Storage> {
    let storage = Arc::new(Storage::default());
    let mut files = storage.0.lock().unwrap();
    let mut put = |path: String, data| {
        files.insert(VfsPath::new(Mount::Asset, &path).unwrap(), data);
    };
    for (mount, stem) in ARCHIVES {
        let ids = game.files.keys().filter(|(other, _)| *other == mount);
        let count = ids.map(|(_, id)| id + 1).max().unwrap_or(0);
        let list: String = (0..count).map(|id| format!("{id}\r\n")).collect();
        // Case does not matter for the archives themselves.
        put(
            format!("game/{}.cls", stem.to_lowercase()),
            list.into_bytes(),
        );
        for ((other, id), data) in &game.files {
            if *other == mount {
                put(format!("game/{}/{id}", stem.to_lowercase()), data.clone());
            }
        }
    }
    drop(files);
    storage
}

#[cfg(feature = "runtime")]
#[test]
fn sc3_streams_adx_music_and_pauses_a_resident_effect_during_preparation() -> anyhow::Result<()> {
    use crysirror_runtime::{AdapterRegistry, Runtime};
    use std::time::{Duration, Instant};
    let mut game = game();
    let script = story(|script| {
        script.put(0, 0x21, &[B(1), E(TRACK as i32)]);
        script.put(0, 0x23, &[B(0), E(1), E(1)]);
        script.put(0, 0x3b, &[B(1)]);
        script.put(0, 0x05, &[E(60)]);
        script.put(0, 0x22, &[B(0)]);
        script.put(0, 0x40, &[]);
    });
    game.files.insert((files::Mount::Script, STORY), script);
    let mut adx = sound();
    adx[12..16].copy_from_slice(&16384u32.to_be_bytes());
    adx[40..44].copy_from_slice(&2049u32.to_be_bytes());
    adx[48..52].copy_from_slice(&4099u32.to_be_bytes());
    let block = adx[64..82].to_vec();
    adx.truncate(64);
    for _ in 0..512 {
        adx.extend(&block);
    }
    for entry in [
        (files::Mount::Music, TRACK),
        (files::Mount::Voice, VOICE),
        (files::Mount::Sound, 1),
    ] {
        game.files.insert(entry, adx.clone());
    }
    let mut registry = AdapterRegistry::default();
    crysirror_mages::adapter::register(&mut registry)?;
    let project = serde_json::from_value(serde_json::json!({
        "schema":2,"name":"SC3","content_revision":"1","assets":"game","canvas":[1280,720],
        "clients":[{"name":"game","game":"game","adapter":"mages","config":{"root":"game"}}]
    }))?;
    let storage: Arc<dyn ClientStorage> = storage_for(&game);
    let id = ClientId(1);
    let mut rt = Runtime::with_storage(project, storage.clone(), [(id, storage)].into(), registry)?;
    let deadline = Instant::now() + Duration::from_secs(10);
    let mut frozen = None;
    let mut wraps = 0;
    let mut last = 0;
    let mut fading = false;
    loop {
        anyhow::ensure!(
            Instant::now() < deadline,
            "SC3 did not resume after the music stopped"
        );
        rt.tick(8, InputFrame::default())?;
        let music = rt.host.audio_info(id, channel::MUSIC as u32)?;
        if let Some(info) = music {
            fading |= info.stopping;
            assert_eq!(info.source_rate, 22050);
            assert!(info.looping);
            if info.first_pass_complete {
                assert!((2049..=4099).contains(&info.position_frames), "{info:?}");
                if info.position_frames < last {
                    wraps += 1;
                }
                last = info.position_frames;
            }
        }
        if let Some(info) = rt.host.audio_info(id, channel::SOUND as u32)? {
            if let Some(position) = frozen {
                assert!(info.paused);
                assert_eq!(position, info.position_frames);
            } else if info.paused {
                frozen = Some(info.position_frames);
            }
        }
        if rt.host.audio_playing(id, channel::VOICE as u32)? {
            assert!(fading && frozen.is_some() && wraps >= 2);
            assert!(
                !music.is_some_and(|i| i.source_playing),
                "voice advanced through a live stop fade"
            );
            break;
        }
        std::thread::sleep(Duration::from_millis(1));
    }
    Ok(())
}
